// The frame between two (MetalFX frame interpolation), its edges mended.
//
// While the camera moves ahead the picture grows outward. What the frame between shows near its border has left the
// next frame already and comes from the frame before alone; further in both are mixed. The title darkens its picture
// toward the border, so the two differ in brightness, and where the next frame's border lies in the frame between a
// hard frame shows. Here the mix goes over to the one frame that has the place gradually, over a band inside that
// line. The same the other way round where the frame before ends (going back, turning).
// SILICA_METALFX_FG_EDGE=0 turns it off.
struct fg_edge_args { float in_w, in_h, mv_sx, mv_sy; };

static NSString *const fg_edge_src =
    @"#include <metal_stdlib>\n"
    @"using namespace metal;\n"
    @"struct Args { float2 in_size; float2 mv_scale; };\n"
    @"static float2 motion(texture2d<float, access::read> m, float2 uv, constant Args &a) {\n"
    @"    float2 at = clamp(uv * a.in_size, float2(0.0f), a.in_size - 1.0f);\n"
    @"    float2 v = m.read(uint2(at)).xy * a.mv_scale / a.in_size;\n"
    @"    return all(isfinite(v)) && all(fabs(v) < 1.0f) ? v : float2(0.0f);\n"
    @"}\n"
    // How far `uv` has gone over to the other frame: 0 well inside, 1 at the border and beyond. The band is as wide
    // as the place moves, so a picture at rest stays as it is.
    @"static float gone(float2 uv, float2 move) {\n"
    @"    float2 inside = min(uv, 1.0f - uv);\n"
    @"    float2 band = min(fabs(move) * 2.0f, 0.12f);\n"
    @"    float2 g = select(float2(0.0f), 1.0f - smoothstep(float2(0.0f), max(band, 1e-6f), inside), band > 5e-4f);\n"
    @"    return max(g.x, g.y);\n"
    @"}\n"
    @"kernel void fg_edge(\n"
    @"    texture2d<float, access::read> made [[texture(0)]],\n"
    @"    texture2d<float, access::sample> before [[texture(1)]],\n"
    @"    texture2d<float, access::sample> next [[texture(2)]],\n"
    @"    texture2d<float, access::read> mv [[texture(3)]],\n"
    @"    texture2d<float, access::write> out [[texture(4)]],\n"
    @"    constant Args &a [[buffer(0)]],\n"
    @"    uint2 gid [[thread_position_in_grid]])\n"
    @"{\n"
    @"    constexpr sampler s(filter::linear, address::clamp_to_edge);\n"
    @"    float2 size = float2(out.get_width(), out.get_height());\n"
    @"    float2 uv = (float2(gid) + 0.5f) / size;\n"
    @"    float4 c = made.read(gid);\n"
    // The vectors point from the next frame to the one before and lie on the next frame's grid.
    @"    float2 m = motion(mv, uv, a);\n"
    @"    m = motion(mv, uv - 0.5f * m, a);\n"
    @"    float2 in_next = uv - 0.5f * m, in_before = uv + 0.5f * m;\n"
    @"    float to_before = gone(in_next, 0.5f * m), to_next = gone(in_before, 0.5f * m);\n"
    @"    bool has_before = all(in_before >= 0.0f) && all(in_before <= 1.0f);\n"
    @"    bool has_next = all(in_next >= 0.0f) && all(in_next <= 1.0f);\n"
    @"    if (to_before > to_next && has_before) c = mix(c, before.sample(s, in_before), to_before - to_next);\n"
    @"    else if (to_next > to_before && has_next) c = mix(c, next.sample(s, in_next), to_next - to_before);\n"
    @"    out.write(c, gid);\n"
    @"}\n";
