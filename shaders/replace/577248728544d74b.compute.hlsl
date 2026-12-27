// SPDX-License-Identifier: GPL-3.0-or-later
// 577248728544d74b, compute: lays the light and the haze worked out at half the size over the picture.
//
// A pixel takes the four half-size texels around a place shaken by noise, as far as they lie at its own depth; if none
// does, the first four of nine around it that do; if none again, the coarse volumes over the picture.
//
// All of it is read as single texels of the one size there is, so no slopes between neighbouring pixels are needed.
// The pixels in front and those the mask holds back go the same way and differ only in what lets them in.
#include "view_heap_layout.hlsli"

cbuffer UserData : register(b0, space0) { uint4 ud[2]; };
SamplerState smooth : register(s0, space0);
SamplerState single : register(s1, space0);

uint view_slot(uint table, uint at) { return min((table + at) >> 5, NULL_SLOT); }

static const float2 AROUND[9] = {
    float2(-1, 1), float2(1, 1), float2(1, -1), float2(-1, -1), float2(-1, 0), float2(0, 1), float2(1, 0), float2(0, -1), float2(0, 0)
};

// How far along the view ray the sky's shell of haze lies.
float shell(float2 uv, float height, float eye, ByteAddressBuffer camera)
{
    const float2 at = float2(uv.x * 2 - 1, uv.y * -2 + 1);
    const float4 a = asfloat(camera.Load4(16)), b = asfloat(camera.Load4(32));
    const float c = asfloat(camera.Load(48));
    const float3 way = float3(a.x * at.x + (at.y * a.y + a.z), a.w * at.x + (at.y * b.x + b.y), b.z * at.x + (at.y * b.w + c));
    const float up = height + 1 + max(eye, 0) - eye, reach = height + height;
    const float half_b = up * way.z + up * way.z, square = way.z * way.z + (way.x * way.x + way.y * way.y);
    const float under = half_b * half_b + square * -4 * (up * up + height * -height);
    if (square == 0 || !(under >= 0)) return reach;
    const float each = 1 / (square + square), root = sqrt(under);
    const float far = (root - half_b) * each, near = each * -(half_b + root);
    return far < 0 && near < 0 ? reach : min(min(reach, near), far);
}

[numthreads(8, 8, 1)]
void main(uint2 pixel : SV_DispatchThreadID)
{
    const uint common = ud[1].x, table = ud[1].y;
    ByteAddressBuffer frame = ResourceDescriptorHeap[view_slot(common, 288)];
    ByteAddressBuffer set = ResourceDescriptorHeap[view_slot(common, 3232)];
    ByteAddressBuffer camera = ResourceDescriptorHeap[view_slot(table, 0)];
    Texture2D<float4> depths = ResourceDescriptorHeap[view_slot(table, 32)];
    Texture2D<float4> held_back = ResourceDescriptorHeap[view_slot(common, 2272)];

    const float depth = depths.Load(int3(pixel, 0)).x;
    const float2 planes = asfloat(set.Load2(424));
    const float away = planes.x / (planes.y + 1 - depth);
    const uint2 mask_at = min(asuint(asint(frame.Load2(900)) - 1), uint2(pixel.x, pixel.y >> 4));
    const uint mask_bit = 1u << (pixel.y & 15);
    const bool held = (asuint(held_back.Load(int3(mask_at, 0)).x) & mask_bit) != 0;
    if (held) {
        Texture2D<float4> front = ResourceDescriptorHeap[view_slot(table, 160)];
        const float2 p = asfloat(camera.Load2(8));
        if (!(p.x / (p.y + 1 - front.Load(int3(pixel, 0)).x) <= away)) return;
    }

    Texture2D<float4> light = ResourceDescriptorHeap[view_slot(table, 64)];
    Texture2D<float4> haze = ResourceDescriptorHeap[view_slot(table, 96)];
    Texture2D<float4> depths_half = ResourceDescriptorHeap[view_slot(table, 128)];
    Texture2DArray<float4> noise = ResourceDescriptorHeap[view_slot(common, 2400)];

    // --- where to look: further about in thin haze
    const float2 uv = asfloat(camera.Load2(76)) * (float2(pixel) + 0.5f), texel = asfloat(set.Load2(432));
    const float4 thick = 3 * haze.GatherAlpha(smooth, uv) + 1;
    const float2 wide = asfloat(set.Load2(1264));
    const float3 by_depth = asfloat(set.Load3(1280));
    const float most = max(max(max(thick.x, thick.y), thick.z), thick.w) - 1;
    const float spread = ((by_depth.x - wide.y) * saturate(away * by_depth.y + by_depth.z) + (wide.y - wide.x)) * (-0.333333343f * min(3, most) + 1) + wide.x;
    const uint2 tile = pixel & 63;
    const float turn = 0.618034005f * float(frame.Load(1520) & 15);
    const float2 shake = texel * (frac(turn + float2(noise.Load(int4(tile, 0, 0)).x, noise.Load(int4(tile.yx, 0, 0)).x)) * spread);

    float ref = away;
    if (depth <= 0) {
        ByteAddressBuffer eye = ResourceDescriptorHeap[view_slot(table, 224)];
        ref = shell(uv, asfloat(set.Load(2332)), asfloat(eye.Load(200)), camera);
    }

    // --- the four shaken ones
    const float4 x = uv.x + shake.x * float4(-0.5f, 0.5f, 0.5f, -0.5f), y = uv.y + shake.y * float4(0.5f, 0.5f, -0.5f, -0.5f);
    float4 d;
    [unroll] for (uint i = 0; i < 4; i++) d[i] = depths_half.SampleLevel(single, float2(x[i], y[i]), 0).x;
    const float limit = asfloat(camera.Load(56));
    const float4 apart = select(or(limit.xxxx >= ref.xxxx, limit.xxxx >= d), abs(d - ref), 0);
    const bool4 fits = apart / max(1e-05f, d) < 0.25f;
    float3 glow = 0, through = 0;
    float n = 0;
    float3 g[4], t[4];
    [unroll] for (uint m = 0; m < 4; m++) { g[m] = light.SampleLevel(single, float2(x[m], y[m]), 0).xyz; t[m] = haze.SampleLevel(single, float2(x[m], y[m]), 0).xyz; }
    [unroll] for (uint j = 0; j < 4; j++) { const float w = fits[j] ? 1 : 0; glow += select(fits[j], g[j], 0); through += select(fits[j], t[j], 0); n += w; }
    if (n == 0) {
        for (uint k = 0; k < 9 && n < 4; k++) {
            const float2 at = texel * AROUND[k] + uv;
            const float dk = depths_half.SampleLevel(single, at, 0).x;
            if (abs(dk - ref) / max(1e-05f, dk) < 0.25f) {
                glow += light.SampleLevel(single, at, 0).xyz;
                through += haze.SampleLevel(single, at, 0).xyz;
                n += 1;
            }
        }
    }
    ByteAddressBuffer level = ResourceDescriptorHeap[view_slot(common, 192)];
    const float2 levels = asfloat(level.Load2(0));
    if (n > 0) {
        glow *= 1 / n;
        through *= 1 / n;
    } else {
        ByteAddressBuffer volume = ResourceDescriptorHeap[view_slot(common, 256)];
        Texture3D<float4> light_volume = ResourceDescriptorHeap[view_slot(common, 2496)];
        Texture3D<float4> haze_volume = ResourceDescriptorHeap[view_slot(common, 1216)];
        const float2 slices = asfloat(volume.Load2(592));
        const float3 at = float3(uv, slices.x * log2(saturate(ref / asfloat(volume.Load(576))) * slices.y + 1));
        glow = levels.y * light_volume.SampleLevel(single, at, 0).xyz;
        through = haze_volume.SampleLevel(single, at, 0).xyz;
    }
    glow = levels.y * (levels.x * glow);

    // --- some surfaces let less of it over them
    const float4 less = asfloat(set.Load4(2944));
    if (depth > 0 && less.x > 0) {
        Texture2D<float4> surface = ResourceDescriptorHeap[view_slot(common, 2208)];
        const float2 name = surface.Load(int3(pixel, 0)).zw;
        const uint id = uint(name.y * 255) << 8 | uint(name.x * 255);
        if (id != 65535) {
            ByteAddressBuffer things = ResourceDescriptorHeap[view_slot(common, 512)];
            ByteAddressBuffer kinds = ResourceDescriptorHeap[view_slot(common, 32)];
            if ((kinds.Load((things.Load(id * 48 + 12) >> 16) * 32 + 4) & 32772) == 4) {
                Texture2D<float4> second = ResourceDescriptorHeap[view_slot(common, 736)];
                if (((asuint(second.Load(int3(mask_at, 0)).x) & mask_bit) != 0) == held) {
                    const float k = less.x * ((less.y - 1) * saturate((away - less.z) / max(0.0001f, less.w - less.z)) + 1);
                    through = k * (1 - through) + through;
                    glow *= 1 - k;
                }
            }
        }
    }

    RWTexture2D<float4> picture = ResourceDescriptorHeap[view_slot(table, 192)];
    const float4 was = picture[pixel];
    picture[pixel] = float4(was.xyz * through + glow, was.w * max(max(through.x, through.y), through.z)
                            + (0.0720999986f * glow.z + (0.212500006f * glow.x + glow.y * 0.715399981f)));
}
