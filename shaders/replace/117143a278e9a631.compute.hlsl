// SPDX-License-Identifier: GPL-3.0-or-later
// 117143a278e9a631, compute: how much of the sky each pixel sees, and from which side, on a checkerboard.
//
// Two slices through the pixel, a quarter turn apart; in each, two places on either side say how high the surface
// around it rises. The open part of the slice gives a direction and a share. The pixel's empty neighbour on the
// board is then filled from the four around it, and for each 4x8 of them it is said how far the last frame's shade
// can be kept.
//
// The two slices share one sine and one cosine, and in a slice every angle is the normal's plus a sum of the
// horizon's, so sine and cosine of those follow from three angles' by addition: 6 calls in place of 18. The turn
// from the view's direction to the normal's is linear, so it is done once for both slices. The tile holds one entry
// for each pixel and no index needs a bound.
#include "view_heap_layout.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };
ByteAddressBuffer t_strides : register(t255, space1);
SamplerState near_clamp : register(s0, space0);
SamplerState far_clamp : register(s1, space0);

static const float HALF_PI = 1.570796371f, TURN = 6.283185482f;

groupshared float4 tile[64];   // direction times share, and depth, by x then y
groupshared uint kept[2];      // for the left and the right half of the group: 255 a pixel from bit 16, and the sum

uint view_slot(uint table, uint at) { return min((table + at) >> 5, NULL_SLOT); }

// The console's quick inverse square root, without the step that would make it exact.
float quick_rsqrt(float x) { return asfloat(0x5f3759df - (asint(x) >> 1)); }
float middle(float x, float a, float b) { return max(min(x, a), min(max(x, a), b)); }
float quick_acos(float x) { return (-0.698131025f * x * x - 0.872663975f) * x + HALF_PI; }

struct Pixel {
    float3 place, view;       // in view space, and the direction to the eye
    float2 at;                // the middle of the pixel
    float4 from_depth;        // xy: scale, zw: shift, from a place in the picture to a direction
    float2 texel;
    float depth_scale, depth_shift, fade;
};

// How high the surface at `offset` from the pixel stands over the slice, as a cosine. Far ones sink to `low`.
float height(Texture2D<float4> depth, Pixel p, float2 offset, float low)
{
    const float2 uv = p.texel * (offset + p.at);
    const float z = p.depth_scale / (p.depth_shift - depth.SampleLevel(near_clamp, uv, 0).x);
    const float3 to = float3(mad(p.from_depth.xy, uv, p.from_depth.zw) * z, z) - p.place;
    const float over = dot(to, p.view) * quick_rsqrt(dot(to, to));
    const float gone = abs(to.z) * p.fade;
    return mad(low - over, saturate(gone * gone), over);
}

struct Open { float across, along, share; };

Open slice(Texture2D<float4> depth, Pixel p, float3 normal, float2 way, float2 reach)
{
    // The normal seen in the slice, and its angle to the view.
    const float3 axis = float3(way * p.view.z, way.x * p.view.y - way.y * p.view.x);
    const float off = dot(normal, axis);
    const float3 flat = normal - axis * (off * quick_rsqrt(dot(axis, axis)));
    const float size2 = dot(flat, flat);
    const float along_view = dot(way, p.view.xy);
    const float c = saturate(dot(flat, float3(-p.view.y, p.view.x, p.view.z)) * rsqrt(size2));
    const float side = dot(flat, float3(p.view.y * along_view - way.y, p.view.x * -along_view + way.x, along_view * -p.view.z));
    const float acos_c = sqrt(1 - c) * (((-0.018729299f * c + 0.074261002f) * c - 0.212114394f) * c + 1.570728779f);
    const float n = side != 0 ? asfloat((asuint(side) & 0x80000000) | asuint(acos_c)) : 0;
    float s, cn;
    sincos(n, s, cn);           // of the angle as it was estimated: where a slice is shut, that error is all there is

    const float2 near = round(reach.x * way), wide = round(reach.y * way);
    const float ahead = max(max(height(depth, p, near, -s), -1), height(depth, p, wide, -s));
    const float behind = max(max(height(depth, p, -near, s), -1), height(depth, p, -wide, s));

    // The two horizons from the normal, and sines and cosines of the sums the integral asks for.
    const float2 a = float2(max(-HALF_PI, -quick_acos(behind) - n), min(HALF_PI, quick_acos(ahead) - n));
    float2 sa, ca;
    sincos(a, sa, ca);
    const float2 sh = s * ca + cn * sa, ch = cn * ca - s * sa;           // horizon
    const float2 s1 = sh * cn + ch * s, c1 = ch * cn - sh * s;           // horizon + normal
    const float2 s2 = sh * ca + ch * sa, c2 = ch * ca - sh * sa;         // 2 horizon - normal
    const float2 s3 = sh * c2 + ch * s2, c3 = ch * c2 - sh * s2;         // 3 horizon - normal
    const float weight = lerp(sqrt(size2), 1, 0.15f);

    Open o;
    o.across = weight * (6 * (sa.x + sa.y) - 3 * (s1.x + s1.y) + 16 * s - s3.x - s3.y) * 0.083333336f;
    o.along = weight * (-3 * (c1.x + c1.y) + 8 * c - c3.x - c3.y) * -0.083333336f;
    o.share = weight * ((2 * n + a.x + a.y) * 2 * s + 2 * c - c2.x - c2.y);
    return o;
}

float linear_depth(Texture2D<float4> depth, ByteAddressBuffer camera, float2 texel, float2 at)
{
    const float2 scale = asfloat(camera.Load2(68));
    const float2 planes = asfloat(camera.Load2(8));
    return planes.x / (planes.y + 1 - abs(depth.Load(int3(uint2(scale * (texel * at)), 0)).x));
}

[numthreads(8, 8, 1)]
void main(uint3 group : SV_GroupID, uint3 local : SV_GroupThreadID)
{
    Texture2D<float4> depth = ResourceDescriptorHeap[view_slot(ud[1].x, 94 * 32)];
    Texture2D<float4> sky_only = ResourceDescriptorHeap[view_slot(ud[1].x, 56 * 32)];
    Texture2D<float4> motion = ResourceDescriptorHeap[view_slot(ud[1].x, 65 * 32)];
    ByteAddressBuffer frame = ResourceDescriptorHeap[view_slot(ud[1].x, 123 * 32)];
    ByteAddressBuffer camera = ResourceDescriptorHeap[view_slot(ud[1].y, 32)];
    Texture2D<float4> depth_before = ResourceDescriptorHeap[view_slot(ud[1].y, 64)];
    Texture2D<float4> normals = ResourceDescriptorHeap[view_slot(ud[1].y, 96)];
    Texture2D<float4> shade_before = ResourceDescriptorHeap[view_slot(ud[1].y, 128)];
    Texture2D<float4> depth_small = ResourceDescriptorHeap[view_slot(ud[1].y, 160)];
    RWTexture2D<float4> keep_out = ResourceDescriptorHeap[view_slot(ud[1].y, 192)];
    RWTexture2D<float4> open_out = ResourceDescriptorHeap[view_slot(ud[1].y, 224)];
    ByteAddressBuffer view = ResourceDescriptorHeap[view_slot(ud[1].y, 256)];
    ByteAddressBuffer set = ResourceDescriptorHeap[view_slot(ud[1].y, 288)];

    const uint2 board = (group.xy << 3) + local.xy;
    const uint2 pixel = uint2((board.y & 1) | (board.x << 1), board.y);
    const uint own = local.x * 8 + local.y;
    const uint half_at = local.x >> 2;
    const bool leads = ((board.x << 1 | board.y) & 7) == 0;
    if (leads) kept[half_at] = 0;

    const float2 texel = asfloat(set.Load2(24));
    const float2 planes = asfloat(camera.Load2(8));
    const uint2 at_depth = uint2(asfloat(camera.Load2(68)) * (texel * float2(pixel)));
    const float raw = abs(depth.Load(int3(at_depth, 0)).x);
    const float z = planes.x / (planes.y + 1 - raw);
    bool skip = raw == 0;
    if (!skip && all(frame.Load2(2520) != 0)) skip = asuint(sky_only.Load(int3(at_depth >> 4, 0)).x) != 0;

    float3 open = 0;
    if (!skip) {
        const uint noise_at = (pixel.x & 127) | ((pixel.y << 7) & 16256) | ((set.Load(40) << 14) & 114688);
        const uint noise_slot = view_slot(ud[1].x, 48 * 32);
        uint noise;
        if (t_strides.Load(noise_slot * 4) >> 31) {
            Buffer<int4> values = ResourceDescriptorHeap[noise_slot];
            noise = values[noise_at].x;
        } else {
            Buffer<float4> values = ResourceDescriptorHeap[noise_slot];
            noise = asuint(values[noise_at].x);
        }
        const float angle = TURN / 1024 * (float(noise & 255) + 0.5f);
        const float far_by = (float(noise >> 8 & 255) + 0.5f) / 256;

        const float4 packed = normals.Load(int3(pixel, 0));
        const uint3 b = uint3(packed.xyz * 255);
        const uint low = b.y << 8 | b.x;
        const float2 oct = 0.000488400517f * float2(low & 4095, (b.z << 16 | low) >> 12 & 4095) - 1;
        float3 normal = float3(oct, 1 - abs(oct.x) - abs(oct.y));
        const float under = saturate(-normal.z);
        normal.xy += select(oct >= 0, -under, under);
        normal *= rsqrt(dot(normal, normal));

        const float4 sizes = asfloat(set.Load4(196)); // reach, its factor for two kinds of surface, the least
        const float wide = sizes.x * ((uint(packed.w * 255) >> 7 & 1) ? sizes.z : sizes.y);
        const float least = isnan(sizes.w) ? min(min(wide, 1), sizes.w) : middle(wide, 1, sizes.w);
        const float2 grow = float2(exp2(1.442695022f * min(10, z * 0.02f)), exp2(-1.442695022f * min(10, z * 0.02f)));
        const float t = saturate((grow.x - grow.y) / (grow.x + grow.y));
        const float reach = t * t * (wide - least) + least;

        Pixel p;
        p.at = float2(pixel) + 0.5f;
        p.texel = texel;
        const float2 lens = 1 / float2(asfloat(view.Load(64)), asfloat(view.Load(84)));
        p.from_depth = float4(2 * lens, -lens);
        p.depth_scale = planes.x;
        p.depth_shift = planes.y + 1;
        p.fade = asfloat(set.Load(252)) / z;
        p.place = float3(mad(p.from_depth.xy, texel * p.at, p.from_depth.zw) * z, z);
        p.view = -p.place * rsqrt(dot(p.place, p.place));

        const float3 seen = float3(dot(asfloat(view.Load3(144)), normal), dot(asfloat(view.Load3(128)), normal), -dot(asfloat(view.Load3(160)), normal));
        float2 way;
        sincos(angle, way.y, way.x);
        const float2 r = float2(far_by, far_by + 1) * 0.5f;
        const float2 steps = r * r * reach + 1.3f;
        const float2 cross_way = float2(-way.y, way.x);
        const Open first = slice(depth_small, p, seen, cross_way, steps);
        const Open second = slice(depth_small, p, seen, way, steps);

        // From the slices to the view: a turn that takes the eye's axis to the direction of view.
        const float2 flat = cross_way * first.across + way * second.across;
        const float deep = first.along + second.along;
        const float3 v = p.view;
        const float bend = 1 / (1 - v.z);
        const float3 turned = float3(
            deep * -v.x + flat.y * (-v.x * v.y * bend) + flat.x * (v.y * v.y * bend - v.z),
            deep * -v.y + flat.y * (v.x * v.x * bend - v.z) + flat.x * (-v.x * v.y * bend),
            deep * min(-v.z, 1) + flat.y * v.y + flat.x * v.x);
        const float3 world = float3(dot(asfloat(view.Load3(0)), turned * float3(1, -1, -1)),
                                    dot(asfloat(view.Load3(16)), turned * float3(1, -1, -1)),
                                    dot(asfloat(view.Load3(32)), turned * float3(1, -1, -1)));
        open = world * (max(0.01f, (first.share + second.share) * 0.125f) * rsqrt(dot(world, world)));
    }
    tile[own] = float4(open, z);
    GroupMemoryBarrierWithGroupSync();

    float3 filled = open;
    float2 bounds = 0;
    const float limit = asfloat(camera.Load(56));
    if (!skip) {
        const float there = linear_depth(depth, camera, texel, float2(pixel.x ^ 1, pixel.y));
        const uint over = uint(clamp(int(local.x) + ((board.y & 1) ? -1 : 1), 0, 7)) * 8 + local.y;
        const uint4 around = uint4(own, over, local.x * 8 + min(local.y, 6) + 1, local.x * 8 + max(local.y, 1) - 1);
        bounds = sqrt(dot(open, open));
        float4 sum = 0;
        float shares = 0;
        [unroll] for (uint k = 0; k < 4; k++) {
            const float4 one = tile[around[k]];
            if (limit > one.w) {
                const float like = saturate(6.666666508f * (-abs(one.w - there) / max(1e-5f, one.w)) + 1);
                const float size2 = dot(one.xyz, one.xyz), size = sqrt(size2);
                bounds = float2(min(bounds.x, size), max(bounds.y, size));
                sum += float4(like * one.xyz * rsqrt(size2), like);
                shares += size * like;
            }
        }
        if (sum.w > 0) {
            const float3 mean = sum.xyz / sum.w;
            filled = shares / sum.w * mean * rsqrt(dot(mean, mean));
        }
    }
    open_out[pixel] = float4(open * 0.5f + 0.5f, 0);
    open_out[uint2(pixel.x ^ 1, pixel.y)] = float4(filled * 0.5f + 0.5f, 0);

    float keep = 1;
    if (!skip && set.Load(32) != 0) {
        const float2 before = float2(pixel) + 0.5f + motion.Load(int3(pixel, 0)).xy;
        const int2 b = int2(before);
        if ((b.x | b.y) >= 0 && all(float2(b) < asfloat(set.Load2(16)))) {
            const float4 old = abs(depth_before.GatherRed(far_clamp, asfloat(camera.Load2(76)) * before));
            const float4 gap = old - z, moved = abs(asfloat(set.Load(268)) + gap);
            const float most = min(max(max(abs(gap.x), abs(gap.y)), max(abs(gap.z), abs(gap.w))), max(max(moved.x, moved.y), max(moved.z, moved.w)));
            if (most / max(1e-5f, z) < 0.125f && all(limit > old)) {
                const float2 ends = asfloat(set.Load2(184));
                float slope = WaveReadLaneFirst(1 / (ends.x - ends.y));
                if (isinf(slope)) slope = abs(slope);
                const float shade = float(asuint(shade_before.Load(int3(b, 0)).x) >> 4 & 3) * 0.333333343f;
                keep = saturate((abs(shade - middle(shade, bounds.x, bounds.y)) - ends.y) * slope);
            }
        }
    }
    if (!skip && keep >= 0) InterlockedAdd(kept[half_at], 0xff0000 | uint(255 * keep));
    GroupMemoryBarrierWithGroupSync();

    if (leads) {
        if (!skip) {
            const uint all_kept = kept[half_at];
            const float count = float(all_kept >> 16);
            keep = count > 0 ? float(all_kept & 65535) / count : 1;
        }
        keep_out[uint2(board.x >> 2, board.y >> 3)] = float4(saturate(keep), z, 0, 0);
    }
}
