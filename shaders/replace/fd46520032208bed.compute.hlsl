// SPDX-License-Identifier: GPL-3.0-or-later
// fd46520032208bed, compute: how bright the picture is, by place and by brightness.
//
// A group stands for 64x64 pixels and writes one column of 32 steps of brightness: for each step the pixels that
// belong to it and the sum of their logarithms. A pixel counts in the two steps nearest to it, by its distance.
//
// One wave of 32 threads does it. Each thread takes 128 pixels into 32 counters of its own, two pixels at a time so
// their reads overlap; when all are through, each adds up one step over the 32 threads. The tint of the picture is a
// product of one colour by the row and one by the column, both made from three stops that are the same all over.
//
// The translation adds up without waiting for the threads of the other wave, so counts are missing at random.
#include "view_heap_layout.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };
SamplerState linear_clamp : register(s0, space0);

static const uint STEPS = 32, THREADS = 32, AT_ONCE = 2;
static const float TINY = 1e-8f;

// By thread, then step: 512ths of a pixel in the low half, 512ths of its brightness in the high one.
groupshared uint counted[THREADS * STEPS];

uint view_slot(uint table, uint at) { return min((table + at) >> 5, NULL_SLOT); }

struct Stops { float3 low, middle, high; float rise, start, slope, cut; };

// A tint along one axis: from the low stop over the middle one to the high one.
float3 tint(Stops s, float at, float spread)
{
#ifdef NO_DARK_EDGES
    return 1;
#endif
    const float up = saturate(s.rise + saturate(spread * at));
    const float down = saturate(saturate(s.slope * saturate(at - s.start)) - s.cut);
    return lerp(lerp(s.low, s.middle, up), lerp(s.middle, s.high, down), at);
}

[numthreads(8, 4, 1)]
void main(uint3 group : SV_GroupID, uint3 local : SV_GroupThreadID)
{
    Texture2D<float4> state = ResourceDescriptorHeap[view_slot(ud[1].y, 0)];
    Texture2D<float4> picture = ResourceDescriptorHeap[view_slot(ud[1].y, 32)];
    Texture2D<float4> veil = ResourceDescriptorHeap[view_slot(ud[1].y, 64)];
    RWTexture3D<float4> grid = ResourceDescriptorHeap[view_slot(ud[1].y, 96)];
    ByteAddressBuffer set = ResourceDescriptorHeap[view_slot(ud[1].y, 128)];
    ByteAddressBuffer exposure = ResourceDescriptorHeap[view_slot(ud[1].x, 128)];

    const uint own = (local.y + local.x * 4) * STEPS;
    [unroll] for (uint c = 0; c < STEPS; c++) counted[own + c] = 0;

    const float2 range = state.Load(int3(4, 0, 0)).yz;
    const float dark = log2(range.x + TINY);
    const float span = max(TINY, log2(range.y + TINY) - dark);

    const float3 by_row = state.Load(int3(2, 0, 0)).xyz, by_column = state.Load(int3(3, 0, 0)).xyz;
    const float least = asfloat(set.Load(224));
    const float3 row_gain = asfloat(set.Load3(136)), column_gain = asfloat(set.Load3(204));
    const float2 even = asfloat(set.Load2(216));
    Stops rows, columns;
    rows.low = max(least, row_gain.x * by_row.x + asfloat(set.Load3(80)));
    rows.high = max(least, row_gain.z * by_row.z + asfloat(set.Load3(112)));
    rows.middle = max(least, row_gain.y * by_row.y + asfloat(set.Load3(96)));
    rows.middle = lerp(rows.middle, (rows.low + rows.high) * 0.5f, even.x);
    rows.rise = asfloat(set.Load(92));
    rows.start = asfloat(set.Load(108));
    rows.cut = asfloat(set.Load(124));
    rows.slope = asfloat(set.Load(128));
    columns.low = max(least, column_gain.x * by_column.x + asfloat(set.Load3(148)));
    columns.high = max(least, column_gain.z * by_column.z + asfloat(set.Load3(180)));
    columns.middle = max(least, column_gain.y * by_column.y + asfloat(set.Load3(164)));
    columns.middle = lerp(columns.middle, (columns.low + columns.high) * 0.5f, even.y);
    columns.rise = asfloat(set.Load(160));
    columns.start = asfloat(set.Load(176));
    columns.cut = asfloat(set.Load(192));
    columns.slope = asfloat(set.Load(196));
    const float row_spread = asfloat(set.Load(132)), column_spread = asfloat(set.Load(200));

    const float2 veiled = asfloat(set.Load2(0)); // its share at the least, and what the edge of the picture adds
    const float edge = asfloat(set.Load(44));
    const float2 centre = asfloat(set.Load2(16)), stretch = asfloat(set.Load2(24));
    const float4 turn = asfloat(set.Load4(48));
    const float inner = asfloat(set.Load(64)), falloff = asfloat(set.Load(76));
    const float2 texel = asfloat(set.Load2(240));
    const uint2 size = set.Load2(248);
    const float3 weights = asfloat(exposure.Load(0)) * float3(0.2125f, 0.7154f, 0.0721f);

    const uint2 first = group.xy * 64 + local.xy;
    for (uint x = 0; x < 64; x += 8) {
        const uint px = first.x + x;
        if (px >= size.x) break;
        const float u = texel.x * (float(px) + 0.5f);
        const float3 column = tint(columns, u, column_spread) * weights;
        [loop] for (uint y = 0; y < 64; y += 4 * AT_ONCE) {
            float3 seen[AT_ONCE], hidden[AT_ONCE];
            [unroll] for (uint k = 0; k < AT_ONCE; k++) {
                const float2 uv = float2(u, texel.y * (float(first.y + y + k * 4) + 0.5f));
                seen[k] = picture.SampleLevel(linear_clamp, uv, 0).xyz;
                hidden[k] = veiled.x != 0 ? veil.SampleLevel(linear_clamp, uv, 0).xyz : 0;
            }
            [unroll] for (uint m = 0; m < AT_ONCE; m++) {
                const uint py = first.y + y + m * 4;
                const float v = texel.y * (float(py) + 0.5f);
                float bright = dot(seen[m], tint(rows, v, row_spread) * column);
                if (veiled.x != 0) {
                    float far = 0;
                    if (edge != 0) {
                        const float2 from = float2(u, v) - centre;
                        const float2 turned = stretch * float2(dot(turn.xy, from), dot(turn.zw, from));
                        const float out_by = max(0, falloff * (dot(turned, turned) - inner));
                        const float beyond = out_by > 1 ? exp2((out_by - 2) * 10) : 0;
                        far = edge * (out_by < 1 ? 1 - exp2(out_by * -10) : 0.998049974f + beyond);
                    }
                    const float share = saturate(saturate(far) * veiled.y + veiled.x);
                    bright = lerp(bright, dot(hidden[m], weights), share);
                }
                const float at = (log2(clamp(bright, range.x, range.y) + TINY) - dark) / span;
                const float step_at = saturate(at) * (STEPS - 1);
                const uint step = min(uint(step_at), STEPS - 1);
                const float above = frac(step_at), below = 1 - above;
                // 128 whole pixels in one step are one more than a half of a counter holds: the first counts 511.
                const uint most = m == 0 && (x | y) == 0 ? 511 : 512;
                const uint2 here = min(uint2(512 * below, 512 * at * below), most);
                const uint2 next = min(uint2(512 * above, 512 * at * above), most);
                if (py < size.y) {
                    counted[own + step] += here.y << 16 | here.x;
                    counted[own + min(step + 1, STEPS - 1)] += next.y << 16 | next.x;
                }
            }
        }
    }
    GroupMemoryBarrierWithGroupSync();

    const uint step = local.y * 8 + local.x;
    uint2 sum = 0;
    for (uint t = step; t < THREADS * STEPS; t += STEPS) {
        const uint n = counted[t];
        sum += uint2(n & 0xffff, n >> 16);
    }
    const float2 all_in = float2(sum) / 512;
    const float value = all_in.x * dark + all_in.y * span;
    grid[uint3(group.xy, step)] = float4(value, all_in.x, value, value);
}
