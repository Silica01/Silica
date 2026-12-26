// The frame between two (MetalFX frame interpolation), its edges mended.
//
// While the camera moves ahead the picture grows outward. What the frame between shows near its border has left the
// next frame already and comes from the frame before alone; further in both are mixed. The title darkens its picture
// toward the border, so the two differ in brightness, and where the next frame's border lies in the frame between a
// hard frame shows. Here the mix goes over to the one frame that has the place gradually, over a band inside that
// line. The same the other way round where the frame before ends (going back, turning).
// SILICA_METALFX_FG_EDGE=0 turns it off.
//
// What rides with the camera on something that does not: the shadow under the player's car lies on the road, and the
// title's motion there is the road's. Moved along it the shadow stands in the frame between twice, and the road just
// behind the car takes the car's colours. Where the two frames differ along the road's motion but are alike where the
// car's own motion puts them, the place rides with the car and is taken from there. The car's motion is the middle one
// of the small motions ahead of the camera, and only the ground about it counts (fg_ride). SILICA_METALFX_FG_RIDE=0 turns it off.
#define FG_RIDE_THREADS 256 // N * N of fg_ride
struct fg_edge_args { float in_w, in_h, mv_sx, mv_sy; uint32_t edge, ride; };

static NSString *const fg_edge_src =
    @"#include <metal_stdlib>\n"
    @"using namespace metal;\n"
    @"struct Args { float2 in_size; float2 mv_scale; uint edge; uint ride; };\n"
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
    // The motion of what the camera follows: of a grid of vectors ahead of it the smaller half, and of those the
    // middle one along each axis. Zero when there is none. 256 threads, one a vector: a value's place in the order is
    // the number of values before it (one thread that sorted them took 0.4 to 2 ms, all else waiting for it).
    @"kernel void fg_ride(\n"
    @"    texture2d<float, access::read> mv [[texture(3)]],\n"
    @"    constant Args &a [[buffer(0)]],\n"
    @"    device float2 *out [[buffer(1)]],\n"
    @"    uint me [[thread_index_in_threadgroup]],\n"
    @"    threadgroup float *x [[threadgroup(0)]], threadgroup float *y [[threadgroup(1)]], threadgroup float *l [[threadgroup(2)]],\n"
    @"    threadgroup float4 *shared [[threadgroup(3)]])\n"
    @"{\n"
    @"    constexpr int N = 16, n = N * N;\n"
    @"    int t = int(me), i = t % N, j = t / N;\n"
    @"    float2 v = motion(mv, float2(0.40f + 0.20f * (i + 0.5f) / N, 0.50f + 0.24f * (j + 0.5f) / N), a);\n"
    @"    x[t] = v.x; y[t] = v.y; l[t] = length(v);\n"
    @"    threadgroup_barrier(mem_flags::mem_threadgroup);\n"
    @"    float mine = l[t]; int before = 0;\n"
    @"    for (int k = 0; k < n; k++) before += l[k] < mine || (l[k] == mine && k < t);\n"
    @"    if (before == n / 2) shared[0].x = mine;\n"
    @"    threadgroup_barrier(mem_flags::mem_threadgroup);\n"
    @"    float most = shared[0].x; int kept = 0, bx = 0, by = 0;\n"
    @"    for (int k = 0; k < n; k++) if (l[k] <= most) {\n"
    @"        kept++;\n"
    @"        bx += x[k] < v.x || (x[k] == v.x && k < t);\n"
    @"        by += y[k] < v.y || (y[k] == v.y && k < t);\n"
    @"    }\n"
    @"    if (mine <= most && bx == kept / 2) shared[1].x = v.x;\n"
    @"    if (mine <= most && by == kept / 2) shared[2].x = v.y;\n"
    @"    threadgroup_barrier(mem_flags::mem_threadgroup);\n"
    @"    float2 car = float2(shared[1].x, shared[2].x);\n"
    // How far it reaches to each side of the picture's middle: per row the vectors like its own from there outward,
    // of the rows that have some the middle one. The road far ahead moves as little, but few rows show it. From here
    // on x[row] and y[row] hold it, to the left and to the right.
    @"    if (t < 2 * N) {\n"
    @"        int row = t % N, k = t / N; float at = 0.55f + 0.30f * (row + 0.5f) / N, reach = 0.0f;\n"
    @"        for (int s = 0; s < 32; s++) {\n"
    @"            float u = (s + 0.5f) / 64.0f;\n"
    @"            if (length((motion(mv, float2(k ? 0.5f + u : 0.5f - u, at), a) - car) * a.in_size) > 1.5f) break;\n"
    @"            reach = u;\n"
    @"        }\n"
    @"        if (k) y[row] = reach; else x[row] = reach;\n"
    @"    }\n"
    @"    threadgroup_barrier(mem_flags::mem_threadgroup);\n"
    @"    if (t != 0) return;\n"
    @"    float side[2][N]; int rows = 0;\n"
    @"    for (int r = 0; r < N; r++) {\n"
    @"        float reach[2] = { x[r], y[r] };\n"
    @"        if (reach[0] + reach[1] <= 0.0f) continue;\n"
    @"        for (int k = 0; k < 2; k++) { int p = rows; for (; p > 0 && side[k][p - 1] > reach[k]; p--) side[k][p] = side[k][p - 1]; side[k][p] = reach[k]; }\n"
    @"        rows++;\n"
    @"    }\n"
    @"    out[0] = car;\n"
    @"    out[1] = rows ? float2(side[0][rows / 2], side[1][rows / 2]) : float2(-1.0f);\n"
    @"}\n"
    // The two frames around their places `p` and `q`: their mean colours and how far apart those are.
    @"struct Pair { float3 a, b; float apart; };\n"
    @"static Pair pair(texture2d<float, access::sample> before, texture2d<float, access::sample> next, sampler s, float2 p, float2 q, float2 step) {\n"
    @"    Pair r = { float3(0.0f), float3(0.0f), 0.0f };\n"
    @"    const float2 at[4] = { float2(-1, -1), float2(1, -1), float2(-1, 1), float2(1, 1) };\n"
    @"    for (int i = 0; i < 4; i++) {\n"
    @"        r.a += before.sample(s, p + at[i] * step).xyz * 0.25f;\n"
    @"        r.b += next.sample(s, q + at[i] * step).xyz * 0.25f;\n"
    @"    }\n"
    @"    float3 d = fabs(r.a - r.b);\n"
    @"    r.apart = max3(d.x, d.y, d.z);\n"
    @"    return r;\n"
    @"}\n"
    @"kernel void fg_edge(\n"
    @"    texture2d<float, access::read> made [[texture(0)]],\n"
    @"    texture2d<float, access::sample> before [[texture(1)]],\n"
    @"    texture2d<float, access::sample> next [[texture(2)]],\n"
    @"    texture2d<float, access::read> mv [[texture(3)]],\n"
    @"    texture2d<float, access::write> out [[texture(4)]],\n"
    @"    constant Args &a [[buffer(0)]],\n"
    @"    constant float2 *found [[buffer(1)]],\n"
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
    @"    float kept = 1.0f;\n"
    // Its shadow lies on the ground, at most about its own width to each side.
    @"    float2 car = found[0], reach = found[1];\n"
    @"    float wide = reach.x + reach.y, off = uv.x - 0.5f;\n"
    @"    float near = reach.x < 0.0f || uv.y < 0.5f ? 0.0f : 1.0f - smoothstep(0.7f * wide, wide, max(-off - reach.x, off - reach.y));\n"
    @"    bool has_before = all(in_before >= 0.0f) && all(in_before <= 1.0f);\n"
    @"    bool has_next = all(in_next >= 0.0f) && all(in_next <= 1.0f);\n"
    @"    if (a.ride != 0u && near > 0.0f && length((m - car) * size) > 2.0f && (has_before || has_next)) {\n"
    @"        float2 step = 2.0f / size;\n"
    @"        Pair road = pair(before, next, s, in_before, in_next, step);\n"
    @"        float2 p = uv + 0.5f * car, q = uv - 0.5f * car;\n"
    @"        float apart = road.apart;\n"
    @"        bool both = has_before && has_next, look = both && apart > 0.02f;\n"
    @"        Pair ride = { float3(0.0f), float3(0.0f), 1.0f };\n"
    @"        if (look || !both) ride = pair(before, next, s, p, q, step);\n"
    // One frame alone has the place on the road: what it shows there is the car, or darker than what rides, a shadow.
    // A lighter place is a mark on the road that comes into the picture.
    @"        if (!both) {\n"
    @"            float3 one = has_before ? road.a : road.b, rides = 0.5f * (ride.a + ride.b);\n"
    @"            float2 there = has_before ? in_before : in_next;\n"
    @"            float3 d = rides - one;\n"
    @"            bool on_car = length((motion(mv, there, a) - car) * size) < 2.0f;\n"
    @"            apart = on_car ? max(max3(fabs(d.x), fabs(d.y), fabs(d.z)), 0.08f) : max3(d.x, d.y, d.z);\n"
    @"        }\n"
    @"        float2 alike = both ? float2(0.35f, 0.7f) : float2(0.9f, 1.6f);\n"
    @"        float w = near * smoothstep(0.02f, 0.06f, apart) * (1.0f - smoothstep(alike.x, alike.y, ride.apart / max(apart, 1e-4f)));\n"
    @"        if (w > 0.0f) {\n"
    @"            c.xyz = mix(c.xyz, 0.5f * (before.sample(s, p).xyz + next.sample(s, q).xyz), w);\n"
    @"            kept = 1.0f - w;\n"
    @"        }\n"
    @"    }\n"
    @"    if (a.edge == 0u) { out.write(c, gid); return; }\n"
    @"    float to_before = gone(in_next, 0.5f * m), to_next = gone(in_before, 0.5f * m);\n"
    @"    if (to_before > to_next && has_before) c = mix(c, before.sample(s, in_before), (to_before - to_next) * kept);\n"
    @"    else if (to_next > to_before && has_next) c = mix(c, next.sample(s, in_next), (to_next - to_before) * kept);\n"
    @"    out.write(c, gid);\n"
    @"}\n";
