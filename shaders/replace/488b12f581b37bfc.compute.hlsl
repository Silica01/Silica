// SPDX-License-Identifier: GPL-3.0-or-later
// 488b12f581b37bfc, compute: which pixels were hidden a frame ago.
//
// For each pixel: the motion of the nearest surface among it and its eight neighbours leads to where it was; of the
// four pixels around that place those count that show another kind of surface, or whose old depth fits. Written: the
// kinds of surface among the nine, and the share that counts.
//
// The nine depths and kinds come from a tile of 10x10 the group reads once. A place outside the picture holds a depth
// nothing is behind of, so the search asks for no bounds, and the tile is complete before the one stop there is.
#include "view_heap_layout.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };

static const float NOTHING = -3.402823466e+38f;
static const uint SIDE = 10, PLACES = 100;

groupshared uint2 tile[PLACES];

uint view_slot(uint at) { return min((ud[1].y + at) >> 5, NULL_SLOT); }

[numthreads(8, 8, 1)]
void main(uint3 group : SV_GroupID, uint3 local : SV_GroupThreadID)
{
    Texture2D<float4> depth_now = ResourceDescriptorHeap[view_slot(32)];
    Texture2D<float4> stencil_now = ResourceDescriptorHeap[view_slot(64)];
    Texture2D<float4> kinds_before = ResourceDescriptorHeap[view_slot(96)];
    Texture2D<float4> motion = ResourceDescriptorHeap[view_slot(128)];
    Texture2D<float4> depth_before = ResourceDescriptorHeap[view_slot(160)];
    RWTexture2D<float4> kinds_out = ResourceDescriptorHeap[view_slot(192)];
    RWTexture2D<float4> share_out = ResourceDescriptorHeap[view_slot(224)];
    ByteAddressBuffer camera = ResourceDescriptorHeap[view_slot(0)];
    ByteAddressBuffer picture = ResourceDescriptorHeap[view_slot(256)];
    const float4 size = asfloat(picture.Load4(0)); // width, height, and one over each

    const int2 corner = int2(group.xy << 3) - 1;
    for (uint i = local.y * 8 + local.x; i < PLACES; i += 64) {
        const uint y = (i * 205) >> 11; // i / 10, for i below 1024
        const int2 at = corner + int2(i - y * SIDE, y);
        const bool inside = all(at >= 0) && all(float2(at) < size.xy);
        const uint s = asuint(stencil_now.Load(int3(at, 0)).y);
        tile[i] = uint2(asuint(inside ? depth_now.Load(int3(at, 0)).x : NOTHING), (s & 7) == 2 ? 4 : (s & 3) == 1 ? 1 : 8);
    }
    GroupMemoryBarrierWithGroupSync();

    const uint first = local.y * SIDE + local.x;
    float nearest = NOTHING;
    uint where = 0, kinds = 0;
    [unroll] for (uint dx = 0; dx < 3; dx++) {
        [unroll] for (uint dy = 0; dy < 3; dy++) {
            const uint at = first + dy * SIDE + dx;
            const uint2 both = tile[at];
            const float d = asfloat(both.x);
            kinds |= both.y;
            if (nearest < d) { nearest = d; where = dy * 4 + dx; }
        }
    }
    const int2 pixel = corner + 1 + int2(local.xy);
    const int2 from = nearest > NOTHING ? pixel - 1 + int2(where & 3, where >> 2) : int2(0, 0);

    float2 moved = motion.Load(int3(from, 0)).xy;
    if (!any(abs(moved) > 0.01f)) moved = 0;
    const float2 before = mad(mad(size.zw, moved, size.zw * (float2(pixel) + 0.5f)), size.xy, -0.5f);
    const int2 b = int2(floor(before));
    const float2 f = frac(before);

    static const int2 around[4] = { int2(0, 0), int2(1, 0), int2(0, 1), int2(1, 1) };
    uint4 kind = 0;
    float4 old = 0;
    [unroll] for (uint k = 0; k < 4; k++) {
        kind[k] = asuint(kinds_before.Load(int3(b + around[k], 0)).x);
        old[k] = depth_before.Load(int3(b + around[k], 0)).x;
    }
    const float2 planes = asfloat(camera.Load2(8));
    const float far = planes.y + 1.0f;
    const float4 gap = saturate(mad(-planes.x, 1.0f / (far - old), planes.x / (far - nearest)));
    const float4 counts = select(or((kind & kinds) == 0, asfloat(picture.Load(20)) < gap), 1.0f, 0.0f);
    const float4 share = float4((1 - f.y) * (1 - f.x), (1 - f.y) * f.x, f.y * (1 - f.x), f.y * f.x);

    kinds_out[pixel] = asfloat(kinds);
    share_out[pixel] = dot(counts, share) / (share.x + share.y + share.z + share.w);
}
