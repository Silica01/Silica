// SPDX-License-Identifier: GPL-3.0-or-later
// 8cb27ccf2d50c606, compute: the light each probe of the picture sees, smoothed over time and over its neighbours.
//
// A group is one probe, a thread one of its 8x8 directions. Four probes of the last frame and up to 25 of this one
// lend it their light, each by its distance, its depth, and how far its own hit lies in the same direction.
//
// Where a neighbour stands, which way it faces and what it weighs is the same for all 64 directions, so each thread
// works out one neighbour, once, and all read the list. A direction is turned into a neighbour's frame by way of the
// one product the three axes share. The light of the probe itself is kept in the group's memory for its 3x3 mean.
#include "view_heap_layout.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };
ByteAddressBuffer t_strides : register(t255, space1);
SamplerState linear_clamp : register(s0, space0);

static const uint MOST_LAYERS = 8, BEFORE = 4 * MOST_LAYERS, AROUND = 24 + MOST_LAYERS;
static const uint LIVE = 1u << 31;
static const float TINY = 1e-5f;

struct Near {
    float3 normal; float like;  // the way it faces, and its likeness in depth
    float3 to; float far2;      // from this probe to it, and the square of the distance on the grid
    uint index;                 // which probe, and LIVE
};
groupshared Near before[BEFORE];    // of the last frame: `like` is the whole weight
groupshared float4 before_sum[BEFORE][2];
groupshared Near around[AROUND];
groupshared float4 around_light[AROUND];
groupshared float3 glow[64];
groupshared uint fresh;

uint view_slot(uint table, uint at) { return min((table + at) >> 5, NULL_SLOT); }

// The first number of a typed view's element, whole or not, as its bits.
uint typed_x(uint slot, uint at)
{
    if (t_strides.Load(slot * 4) >> 31) { Buffer<int4> whole = ResourceDescriptorHeap[slot]; return whole[at].x; }
    Buffer<float4> real = ResourceDescriptorHeap[slot];
    return asuint(real[at].x);
}
uint4 typed_rw(uint slot, uint at)
{
    if (t_strides.Load(slot * 4) >> 31) { RWBuffer<int4> whole = ResourceDescriptorHeap[slot]; return whole[at]; }
    RWBuffer<float4> real = ResourceDescriptorHeap[slot];
    return asuint(real[at]);
}
void typed_write(uint slot, uint at, uint4 value)
{
    if (t_strides.Load(slot * 4) >> 31) { RWBuffer<int4> whole = ResourceDescriptorHeap[slot]; whole[at] = value; }
    else { RWBuffer<float4> real = ResourceDescriptorHeap[slot]; real[at] = asfloat(value); }
}

float luma(float3 c) { return 0.0720999986f * c.z + (0.212500006f * c.x + c.y * 0.715399981f); }
float3 middle(float3 x, float3 a, float3 b) { return max(min(x, a), min(max(x, a), b)); }
float3 root_above_one(float3 x) { return select(x > 1, sqrt(x), x); }

float3 facing(uint word)
{
    const float3 n = 0.00784313772f * float3(word & 255, word >> 8 & 255, word >> 16 & 255) - 1;
    return n * rsqrt(dot(n, n));
}

// Three numbers of 9 bits and an exponent they share, and back.
float3 unpack_light(uint p) { return exp2(float(int(p >> 27) - 24)) * float3(p & 511, p >> 9 & 511, p >> 18 & 511); }
uint pack_light(float3 c)
{
    c = clamp(c, 0, 65408);
    const uint e = (asuint(max(max(max(1.52587891e-05f, c.x), c.y), c.z)) + 125845504) & 2139095040;
    const uint3 m = asuint(c + asfloat(e));
    return m.z << 18 | ((e << 4) + 268435456) | m.y << 9 | (m.x & 511);
}

// A direction in the frame that stands on `n`.
float3 turn(float3 dir, float3 n)
{
    const float side = n.z >= 0 ? 1 : -1;
    const float flat = dot(n.xy, dir.xy);
    const float q = flat / (n.z + side) + dir.z;
    return float3(side * n.x * q - dir.x, n.y * q - side * dir.y, flat + n.z * dir.z);
}
float3 turn_back(float3 l, float3 n)
{
    const float side = n.z >= 0 ? 1 : -1, a = 1 / (n.z + side);
    const float3 t = float3(side * a * n.x * n.x - 1, side * a * n.x * n.y, side * n.x);
    const float3 b = float3(a * n.x * n.y, a * n.y * n.y - side, n.y);
    return t * l.x + b * l.y + n * l.z;
}

// Where on a probe's 8x8 square a direction in its frame lies.
float2 on_square(float3 l)
{
    const float2 s = abs(l.xy);
    const float m = min(s.x, s.y) / (max(s.x, s.y) + 5.42101086e-20f);
    const float p = ((((-0.0251390971f * m + 0.0419038832f) * m + 0.08817707f) * m - 0.247333735f) * m + 0.00615720171f) * m + 0.636226535f;
    const float turned = s.x < s.y ? 0.999995947f - p * m : p * m + 4.06758545e-06f;
    const float out_by = sqrt(1 - abs(l.z));
    float2 at = float2(out_by - turned * out_by, turned * out_by);
    if (l.z < 0) at = 1 - at.yx;
    at = asfloat(asuint(at) ^ (asuint(l.xy) & 0x80000000));
    return float2(at.y + at.x, at.x - at.y) * 4 + 4;
}
uint2 square_of(uint index) { return uint2(index << 3 & 2040, index >> 5 & 134217720); }

[numthreads(8, 8, 1)]
void main(uint3 group : SV_GroupID, uint3 local : SV_GroupThreadID)
{
    const uint table = ud[1].y, common = ud[1].x, own = group.x;
    ByteAddressBuffer probes = ResourceDescriptorHeap[view_slot(common, 1120)];
    const uint3 words = probes.Load3(own * 12);
    const float depth = asfloat(words.y);
    if (depth < 0) return;

    ByteAddressBuffer camera = ResourceDescriptorHeap[view_slot(table, 96)];
    ByteAddressBuffer grid = ResourceDescriptorHeap[view_slot(common, 896)];
    ByteAddressBuffer set = ResourceDescriptorHeap[view_slot(table, 512)];
    ByteAddressBuffer exposure = ResourceDescriptorHeap[view_slot(common, 736)];
    ByteAddressBuffer exposure_before = ResourceDescriptorHeap[view_slot(common, 1216)];
    Texture2D<float4> light = ResourceDescriptorHeap[view_slot(table, 256)];
    Texture2D<float4> reach = ResourceDescriptorHeap[view_slot(table, 192)];
    Texture2D<float4> brightness = ResourceDescriptorHeap[view_slot(common, 2560)];

    const uint thread = local.y * 8 + local.x;
    const uint2 cells = grid.Load2(1796);
    const float2 cells_f = float2(cells);
    const uint spacing = grid.Load(1804);
    const int layers_set = int(set.Load(500));
    const uint layers = uint(clamp(layers_set, 0, int(MOST_LAYERS)));
    const float2 texel = asfloat(camera.Load2(76));
    const float4 right = asfloat(camera.Load4(16)), up = asfloat(camera.Load4(32));  // 16..44, by dwords
    const float last = asfloat(camera.Load(48));
    const float3 way_x = right.xyz, way_y = float3(right.w, up.xy), way_z = float3(up.zw, last);

    const uint2 pixel = uint2(words.x, words.x >> 13) & 8191;
    const float2 centre = float2(pixel) + 0.5f, uv = texel * centre;
    const float2 seen_at = uv * float2(2, -2) + float2(-1, 1);
    const float3 stand = depth * float3(dot(way_x.xy, seen_at) + way_x.z, dot(way_y.xy, seen_at) + way_y.z, dot(way_z.xy, seen_at) + way_z.z);
    const float3 normal = facing(words.z);
    const uint2 home = square_of(own), at = home + local.xy;

    // --- each thread: its own light, one probe of the last frame, one of this frame
    const float2 levels = asfloat(exposure.Load2(0));
    const float3 mine = levels.x * light.Load(int3(at, 0)).xyz;
    glow[thread] = mine;
    if (thread == 0) fresh = 0;
    const float bright = asfloat(set.Load(84)) * brightness.Load(int3(0, 0, 0)).x;

    const uint before_n = 4 * layers;
    if (thread < before_n) {
        const uint cell = thread / layers, layer = thread - cell * layers;
        Texture2D<float4> motion = ResourceDescriptorHeap[view_slot(common, 2080)];
        ByteAddressBuffer probes_before = ResourceDescriptorHeap[view_slot(table, 128)];
        const int2 from = int2(cells_f * (texel * (motion.Load(int3(pixel, 0)).xy + centre)) - 0.5f) + int2(cell >> 1, cell & 1);
        before[thread].index = 0;
        if (all(from >= 0) && all(uint2(from) < cells)) {
            const uint first = cells.x * from.y + from.x, step = cells.x * cells.y;
            bool live = true;
            for (uint l = 0; l < layer && live; l++) {
                const uint2 w = probes_before.Load2((first + l * step) * 12);
                live = asfloat(w.y) >= 0 && w.x >> 31;
            }
            const uint index = first + layer * step;
            const uint3 w = probes_before.Load3(index * 12);
            const float d = asfloat(w.y);
            if (live && d >= 0) {
                const float moved = asfloat(set.Load(268)) + d;
                const float2 p = texel * (float2(w.x & 8191, w.x >> 13 & 8191) + 0.5f);
                const float2 off = (uv - p) * cells_f;
                const float like = saturate(1 - 4 * min(abs(d - depth), abs(moved - depth)) / max(TINY, depth));
                const float weight = like / (0.25f * dot(off, off) + 1);
                const float3 n = facing(w.z);
                const float align = max(0, dot(normal, n));
                const float2 s = p * float2(2, -2) + float2(-1, 1);
                const float3 x = asfloat(set.Load3(336)), y = asfloat(set.Load3(352)), z = asfloat(set.Load3(368));
                before[thread].normal = n;
                before[thread].like = weight;
                before[thread].to = float3(dot(x.xy, s) + x.z, dot(y.xy, s) + y.z, dot(z.xy, s) + z.z) * moved - stand;
                before[thread].far2 = 0;
                before[thread].index = index | LIVE;
                float4 lent = 0;
                if (layer == 0 && (w.x & 67108864)) lent = float4(unpack_light(typed_x(view_slot(table, 0), index)), 1) * (weight * align);
                before_sum[thread][0] = lent;
                before_sum[thread][1] = float4(like, like * float(typed_x(view_slot(table, 64), index)),
                                               align * like, align * like * float(typed_x(view_slot(table, 32), index)));
            }
        }
    }

    const bool is_first_layer = own < cells.x * cells.y;
    const uint side = is_first_layer ? 5 : 3, around_n = layers_set == 0 ? 0 : side * side + max(layers, 1) - 1;
    if (thread < around_n) {
        const bool deeper = thread >= side * side;
        const uint layer = deeper ? thread - side * side + 1 : 0;
        const int2 off = deeper ? int2(0, 0) : int2(thread / side, thread % side) - int(side >> 1);
        const int2 cell = int2(pixel / spacing) + off;
        around[thread].index = 0;
        around_light[thread] = 0;
        if (all(cell >= 0) && all(uint2(cell) < cells) && (!deeper || words.x >> 31)) {
            const uint first = cells.x * cell.y + cell.x, step = cells.x * cells.y;
            bool live = true;
            for (uint l = 0; l < layer && live; l++) live = asfloat(probes.Load((first + l * step) * 12 + 4)) >= 0;
            const uint index = first + layer * step;
            const uint3 w = probes.Load3(index * 12);
            const float d = asfloat(w.y);
            if (live && d >= 0) {
                const float2 p = texel * (float2(w.x & 8191, w.x >> 13 & 8191) + 0.5f);
                const float2 grid_off = (p - uv) * cells_f;
                const float3 n = facing(w.z);
                const float2 s = p * float2(2, -2) + float2(-1, 1);
                around[thread].normal = n;
                around[thread].like = saturate(1 - 4 * abs(d - depth) / max(TINY, depth));
                around[thread].to = d * float3(dot(way_x.xy, s) + way_x.z, dot(way_y.xy, s) + way_y.z, dot(way_z.xy, s) + way_z.z) - stand;
                around[thread].far2 = dot(grid_off, grid_off);
                around[thread].index = index | LIVE;
                if (layer == 0 && (words.x & w.x & 67108864)) {
                    const float3 c = levels.x * unpack_light(typed_x(view_slot(table, 160), index));
                    around_light[thread] = float4(c / (luma(c) * bright + 1), saturate(dot(normal, n)));
                }
            }
        }
    }
    GroupMemoryBarrierWithGroupSync();

    // --- the direction this thread looks in
    const float2 on = 0.25f * (float2(local.xy) + 0.5f) - 1;
    const float2 square = float2(on.x + on.y, on.x - on.y) * 0.5f, square_abs = abs(square);
    const float r = square_abs.x + square_abs.y;
    const float2 spin = r != 0 ? ((square_abs.y - square_abs.x) / r + 1) * 0.785398185f : 0;
    const float out_by = sqrt(2 - r * r) * r;
    const float3 local_dir = float3(out_by * (square.x < 0 ? -cos(spin.x) : cos(spin.x)), out_by * (square.y < 0 ? -sin(spin.x) : sin(spin.x)), 1 - r * r);
    const float3 dir = turn_back(local_dir, normal);
    const float hit = reach.Load(int3(at, 0)).x;

    // --- the last frame's light
    float4 old = 0, old_flat = 0, ages = 0;
    {
        Texture2D<float4> light_before = ResourceDescriptorHeap[view_slot(table, 224)];
        Texture2D<float4> reach_before = ResourceDescriptorHeap[view_slot(table, 288)];
        const float cone = asfloat(set.Load(112));
        float slope = 1 / (1 - cone);
        if (isinf(slope)) slope = abs(slope);
        for (uint k = 0; k < before_n; k++) {
            const uint tag = before[k].index;
            if (!(tag & LIVE)) continue;
            old_flat += before_sum[k][0];
            ages += before_sum[k][1];
            const float3 l = turn(dir, before[k].normal);
            const uint2 there = square_of(tag & ~LIVE) + min(uint2(on_square(l)), 7);
            const float3 sees = dir * min(hit, reach_before.Load(int3(there, 0)).x) + before[k].to;
            const float cosine = dot(sees, dir) * rsqrt(dot(sees, sees));
            const float w = l.z > 0 ? before[k].like * saturate((cosine - cone) * slope) : 0;
            old += float4(w * light_before.Load(int3(there, 0)).xyz, w);
        }
    }
    const float level_before = asfloat(exposure_before.Load(0));
    const float3 lasting = old.w > 0 ? level_before * (old.xyz / old.w) : 0;
    const uint age = ages.z > 0 ? uint(ages.w / ages.z + 0.5f) : 0;

    // --- this frame's: the neighbours' light, by its brightness, and the spread around the probe
    float4 sum = float4(mine, 1) / (luma(mine) * bright + 1);
    float count = 1;
    float3 mean = mine, squares = mine * mine;
    const float shrink = age == 0 ? 0.0625f : 0.5f;
    {
        const float2 square_size = asfloat(grid.Load2(1812));
        for (uint k = 0; k < around_n; k++) {
            const uint tag = around[k].index, index = tag & ~LIVE;
            if (!(tag & LIVE) || index == own) continue;
            const float3 l = turn(dir, around[k].normal);
            const float like = around[k].like;
            if (!(l.z > 0) || like <= 0) continue;
            const float2 there = on_square(l);
            const float2 base = float2(square_of(index));
            const float3 c = levels.x * light.SampleLevel(linear_clamp, square_size * (clamp(there, 0.5f, 7.5f) + base), 0).xyz;
            const float3 sees = dir * min(hit, reach.Load(int3(square_of(index) + uint2(min(7, there)), 0)).x) + around[k].to;
            const float cosine = dot(sees, dir) * rsqrt(dot(sees, sees));
            const float w = saturate((cosine - 0.949999988f) * 19.9999962f) * (like / (shrink * shrink * around[k].far2 + 1));
            sum += float4(c, 1) * (w / (luma(c) * bright + 1));
            count += like;
            mean += like * c;
            squares += like * c * c;
        }
    }
    float3 shown = sum.xyz / sum.w;

    [unroll] for (int dx = -1; dx <= 1; dx++) {
        [unroll] for (int dy = -1; dy <= 1; dy++) {
            const int2 n = int2(local.xy) + int2(dx, dy);
            if (all(n >= 0) && all(n < 8) && any(n != 0)) {
                const float3 c = glow[n.y * 8 + n.x];
                count += 1;
                mean += c;
                squares += c * c;
            }
        }
    }

    // --- over time
    uint steps = 1;
    float keep = 0;
    bool strange = false;
    if (set.Load(32) != 0) {
        steps = min(set.Load(456), age + 1);
        keep = min(asfloat(set.Load(56)), 1 - 1 / float(int(steps)));
        if (old.w > 0) {
            const float3 m = mean / count, spread = sqrt(abs(squares / count - m * m));
            const float3 k = asfloat(set.Load3(528));
            const float scale = k.x * brightness.Load(int3(0, 0, 0)).x + k.y;
            const float3 l = root_above_one(float3(luma(scale * lasting), luma(scale * m), max(0.00999999978f, luma(scale * spread))));
            strange = abs(l.x - l.y) - k.z * l.z > 0;
            const float3 held = strange ? middle(lasting, m - spread, m + spread) : lasting;
            const float3 now = root_above_one(shown);
            const float3 mixed = lerp(now, root_above_one(held), keep);
            shown = select(mixed > 1, mixed * mixed, mixed);
        }
    }
    if (strange) InterlockedAdd(fresh, 1);
    GroupMemoryBarrierWithGroupSync();

    shown *= levels.y;
    const bool packed = set.Load(44) != 0;
    RWTexture2D<float4> light_out = ResourceDescriptorHeap[view_slot(table, packed ? 448 : 416)];
    light_out[at] = packed ? asfloat(pack_light(shown)).xxxx : float4(shown, 0);
    if (thread != 0) return;

    // --- one thread: the light of the probe as a whole, and how long it has lasted
    float4 flat = 0;
    float3 flat_squares = 0;
    for (uint k = 0; k < around_n; k++) {
        const uint tag = around[k].index;
        const float4 c = around_light[k];
        if (!(tag & LIVE) || c.w <= 0) continue;
        const float w = around[k].like / (shrink * shrink * around[k].far2 + 1) * c.w;
        flat += float4(w * c.xyz, w);
        flat_squares += w * c.xyz * c.xyz;
    }
    float3 whole = flat.w > 0 ? flat.xyz / flat.w : flat.xyz;

    const float share = saturate((saturate(asfloat(set.Load(468)) * float(fresh) / 64) - 0.100000001f) * 1.11111116f);
    const float changed = fresh != 0 ? exp2(log2(share) * 0.150000006f) : 0;
    const uint note_slot = view_slot(table, 320);
    const uint4 note = typed_rw(note_slot, own);
    float drift = 0;
    if (ages.x > 0 && (words.z & 0x3000000) != 0x1000000 && (words.z & 0x7000000) != 0x2000000)
        drift = saturate(asfloat(set.Load(484)) * (abs(float(note.x) - ages.y / ages.x) * 0.00392156886f));
    if (old_flat.w > 0) {
        float3 last_flat = level_before * (old_flat.xyz / old_flat.w);
        last_flat /= luma(last_flat) * bright + 1;
        const float3 m = flat.xyz / count, spread = sqrt(abs(flat_squares / flat.w - m * m));
        if (flat.w > 0) last_flat = middle(last_flat, m - spread, m + spread);
        whole = lerp(whole, last_flat, exp2(asfloat(set.Load(128)) * log2(1 - changed)) * keep);
        whole /= 1 - luma(whole) * bright;
    }
    typed_write(note_slot, own, uint4(note.x, uint(drift * 15) << 4 | uint(changed * 15), note.zw));
    typed_write(view_slot(table, 352), own, pack_light(levels.y * whole).xxxx);
    typed_write(view_slot(table, 384), own, uint(max(int((1 - max(changed, drift)) * float(int(steps))), 1)).xxxx);
}
