// SILICA_METALFX_FG_OWN (Metal 4 queue's present only): the frame between two made by programs of our own, in place of
// MetalFX's interpolator and the corrections behind it (fg-edge.h). On an M5 1.4 ms a frame at 1920x1080, 2.0 ms
// at 290 km/h, against 3.2 ms, and closer to the true frame between in a test scene that has one (eight kinds of motion).
//
// From the two real frames, their depth and their motion (the vectors lie on the later frame's grid and point to the
// earlier one, in pixels of the input; depth is reversed):
//   fo_prep   each place takes the motion of the nearest thing about it; kept for the two presents after this one
//   fo_close  a wire is thinner than a place of the depth: closes the gaps between two pieces of one
//   fo_shift  how far the camera went ahead, how long this step was against the one before it, and by how much its turn
//             and its height changed
//   fo_rim    what lies fast on the screen: the darkened or reddened border, so that it does not travel with the world
//   fo_splat  what lies where at half time: the later frame's places moved back, the earlier one's moved on, nearest wins
//   fo_field  the motion at half time and which of the frames shows the place; holes from what is about them
//   fo_tidy   single places that differ from all about them
//   fo_make   the picture: both frames read along the motion, or the one that shows the place
//
// It needs three frames that follow each other. Until it has them, after a cut and wherever something is missing,
// MetalFX makes the frame as before.
//
// 1: on. 0 or unset: MetalFX's. ab: changes over every SILICA_METALFX_FG_OWN_MS (2000) milliseconds and logs what a
// frame took each way, for a clean comparison in one run.
#ifndef SILICA_FG_OWN_H
#define SILICA_FG_OWN_H

static NSString *const fg_own_src =
    @"#include <metal_stdlib>\n"
    @"using namespace metal;\n"
    @"struct Args { float2 in_size; float2 mv_scale; uint edge; uint ride; };\n"
    @"// What fo_prep makes of a frame: xy its motion, z log2 of the distance (in near planes). A: the next frame, B: the one\n"
    @"// before, C: the one before that.\n"
    @"#define SEEN \\\n"
    @"    texture2d<float, access::read> A [[texture(3)]], \\\n"
    @"    texture2d<float, access::read> B [[texture(6)]], \\\n"
    @"    texture2d<float, access::read> C [[texture(7)]]\n"
    @"constant uint IDX = (1u << 20) - 1;\n"
    @"constant float SKY = 19.5f;\n"
    @"// 1 the sky, 4095 at the camera.\n"
    @"static uint key_of(float lz) { return uint(clamp((20 - lz) * (4094.0f / 20), 0.0f, 4094.0f)) + 1; }\n"
    @"static bool in(float2 p, constant Args &a) { return all(p >= 0) && all(p < a.in_size); }\n"
    @"\n"
    @"// Every place takes the motion of the nearest thing about it: its rim carries that thing's colour, and thin things stay whole.\n"
    @"kernel void fo_prep(\n"
    @"    texture2d<float, access::read> mv [[texture(3)]],\n"
    @"    texture2d<float, access::read> depth [[texture(4)]],\n"
    @"    texture2d<float, access::write> A [[texture(8)]],\n"
    @"    constant Args &a [[buffer(0)]],\n"
    @"    uint2 g [[thread_position_in_grid]])\n"
    @"{\n"
    @"    int2 top = int2(a.in_size) - 1, at = int2(g);\n"
    @"    float best = depth.read(g).x;\n"
    @"    for (int y = -1; y <= 1; y++) for (int x = -1; x <= 1; x++) {\n"
    @"        int2 q = clamp(int2(g) + int2(x, y), int2(0), top);\n"
    @"        float d = depth.read(uint2(q)).x;\n"
    @"        if (d > best * 1.02f) { best = d; at = q; }\n"
    @"    }\n"
    @"    float2 v = mv.read(uint2(at)).xy * a.mv_scale;\n"
    @"    if (!all(isfinite(v)) || any(fabs(v) >= a.in_size)) v = 0;\n"
    @"    A.write(float4(v, min(-log2(max(best, 1e-6f)), 20.0f), 0), g);\n"
    @"}\n"
    @"\n"
    @"// A wire is thinner than a place of the depth and has gaps there. What lies far behind between two pieces of one thing in a\n"
    @"// row or a column belongs to it.\n"
    @"kernel void fo_close(\n"
    @"    texture2d<float, access::read> raw [[texture(5)]],\n"
    @"    texture2d<float, access::write> A [[texture(8)]],\n"
    @"    uint2 at [[thread_position_in_grid]])\n"
    @"{\n"
    @"    int2 g = int2(at), top = int2(raw.get_width(), raw.get_height()) - 1;\n"
    @"    float4 v = raw.read(at);\n"
    @"    int reach = v.z > SKY ? 10 : 0;\n"
    @"    for (int k = 0; k < 2; k++) {\n"
    @"        float4 two[2];\n"
    @"        int off[2] = { 0, 0 };\n"
    @"        for (int e = 0; e < 2; e++) for (int s = 1; s <= reach && !off[e]; s++) {\n"
    @"            int2 q = g;\n"
    @"            q[k] += e ? s : -s;\n"
    @"            if (q[k] < 0 || q[k] > top[k]) break;\n"
    @"            two[e] = raw.read(uint2(q));\n"
    @"            if (two[e].z < v.z - 1.5f) off[e] = s;\n"
    @"        }\n"
    @"        if (off[0] && off[1] && fabs(two[0].z - two[1].z) < 0.3f) { v = mix(two[0], two[1], float(off[0]) / (off[0] + off[1])); break; }\n"
    @"    }\n"
    @"    A.write(v, at);\n"
    @"}\n"
    @"\n"
    @"// Half the time is not half the way on the picture: what comes nearer covers more of it late. In space the place is in\n"
    @"// the middle, so on the picture it is the mean of both places weighed by their distances. The same way a place of the\n"
    @"// frame before is moved on to half time and to the next frame. `turn`: the camera's turn grows or fades, all is off by xy;\n"
    @"// it rises, falls or sways, what is near is off by more, zw over the distance. `shift`: x how far the camera went ahead,\n"
    @"// y this step against the one before it: the title's frames do not follow each other evenly.\n"
    @"struct On { float2 mid, next; float z; bool in_n; };\n"
    @"static On on(texture2d<float, access::read> B, texture2d<float, access::read> C, constant Args &a, float2 shift, float4 turn, uint2 g)\n"
    @"{\n"
    @"    float4 v = B.read(g);\n"
    @"    float2 m = v.xy, at = float2(g) + 0.5f, o = at + m;\n"
    @"    float z = exp2(v.z), zo = z + shift.x / shift.y;\n"
    @"    if (in(o, a)) {\n"
    @"        float k = exp2(C.read(uint2(o)).z);\n"
    @"        if (k > 0.6f * z + 1.5f * min(zo - z, 0.0f) && k < 1.8f * z + 1.5f * max(zo - z, 0.0f)) zo = k;\n"
    @"    }\n"
    @"    if (v.z > SKY) zo = z;\n"
    @"    On r;\n"
    @"    r.z = z;\n"
    @"    float half_z = z + 0.5f * shift.y * (z - zo), e = z + shift.y * (z - zo);\n"
    @"    r.mid = at - m * 0.5f * shift.y * zo / max(half_z, 0.15f * z);\n"
    @"    r.next = at - m * shift.y * zo / max(e, 0.1f * z);\n"
    @"    if (dot(m, m) > 2) {\n"
    @"        r.mid += 0.5f * (turn.xy + turn.zw / max(half_z, 0.3f * z));\n"
    @"        r.next += turn.xy + turn.zw / max(e, 0.3f * z);\n"
    @"    }\n"
    @"    r.in_n = e > 1 && in(r.next, a);\n"
    @"    return r;\n"
    @"}\n"
    @"// A place of the next frame: its vector, the part of it up to half time, and whether the frame before shows it.\n"
    @"struct Way { float2 m; float h; bool seen; };\n"
    @"static Way way(texture2d<float, access::read> A, texture2d<float, access::read> B, texture2d<float, access::read> C,\n"
    @"               constant Args &a, float2 shift, float4 turn, uint2 g)\n"
    @"{\n"
    @"    float4 v = A.read(g);\n"
    @"    Way r;\n"
    @"    r.m = v.xy;\n"
    @"    r.seen = false;\n"
    @"    float2 at = float2(g) + 0.5f, b = at + r.m;\n"
    @"    float z = exp2(v.z), zb = max(z + shift.x, 0.3f * z);\n"
    @"    if (in(b, a)) {\n"
    @"        int2 top = int2(a.in_size) - 1;\n"
    @"        const int2 by[5] = { int2(0, 0), int2(1, 0), int2(-1, 0), int2(0, 1), int2(0, -1) };\n"
    @"        float most = 2 + 0.06f * length(r.m);\n"
    @"        for (int k = 0; k < 5 && !r.seen; k++) {\n"
    @"            On o = on(B, C, a, shift, turn, uint2(clamp(int2(b) + by[k], int2(0), top)));\n"
    @"            if (length(o.next - at - float2(by[k])) < most) { r.seen = true; zb = o.z; }\n"
    @"        }\n"
    @"    }\n"
    @"    r.h = v.z > SKY ? 0.5f : zb / (z + zb);\n"
    @"    return r;\n"
    @"}\n"
    @"\n"
    @"// How far the camera goes ahead in a frame, and how its turn changes: the middle ones of 256 places seen in both frames.\n"
    @"static float middle(threadgroup float *x, threadgroup float *res, int slot, int t, float v)\n"
    @"{\n"
    @"    threadgroup_barrier(mem_flags::mem_threadgroup);\n"
    @"    int before = 0, valid = 0;\n"
    @"    for (int k = 0; k < 256; k++) { before += x[k] < v || (x[k] == v && k < t); valid += x[k] < 1e8f; }\n"
    @"    if (!t) res[slot] = 0;\n"
    @"    threadgroup_barrier(mem_flags::mem_threadgroup);\n"
    @"    if (valid > 8 && before == valid / 2) res[slot] = v;\n"
    @"    threadgroup_barrier(mem_flags::mem_threadgroup);\n"
    @"    return res[slot];\n"
    @"}\n"
    @"kernel void fo_shift(\n"
    @"    SEEN,\n"
    @"    constant Args &a [[buffer(0)]],\n"
    @"    device float2 *found [[buffer(1)]],\n"
    @"    uint me [[thread_index_in_threadgroup]],\n"
    @"    threadgroup float *x [[threadgroup(0)]], threadgroup float *ex [[threadgroup(1)]], threadgroup float *ey [[threadgroup(2)]],\n"
    @"    threadgroup float *res [[threadgroup(3)]])\n"
    @"{\n"
    @"    int t = me;\n"
    @"    uint2 g = uint2((float2(t % 16, t / 16) + 0.5f) / 16 * a.in_size);\n"
    @"    float4 v = A.read(g);\n"
    @"    float2 b = float2(g) + 0.5f + v.xy;\n"
    @"    float z = exp2(v.z), s = 1e9f;\n"
    @"    bool good = length(v.xy) > 1.5f && in(b, a);\n"
    @"    float4 u = 0;\n"
    @"    x[t] = 1e9f;\n"
    @"    if (good) {\n"
    @"        u = B.read(uint2(b));\n"
    @"        float2 o = b + u.xy;\n"
    @"        // At an even speed the same place moved by as much more now as the step is longer and as it came nearer.\n"
    @"        if (length(u.xy) > 1.5f && in(o, a)) s = dot(v.xy, u.xy) * z / (dot(u.xy, u.xy) * exp2(C.read(uint2(o)).z));\n"
    @"        if (s > 0.1f && s < 8) x[t] = s;\n"
    @"    }\n"
    @"    float pace = middle(x, res, 5, t, x[t]);\n"
    @"    // Where the places do not agree it is what moves by itself that was counted, not the time between the frames.\n"
    @"    int votes = 0, same = 0;\n"
    @"    for (int k = 0; k < 256; k++) { votes += x[k] < 1e8f; same += fabs(x[k] - pace) < 0.1f * pace; }\n"
    @"    threadgroup_barrier(mem_flags::mem_threadgroup); // all have counted before the first writes its place anew\n"
    @"    pace = pace > 0 ? mix(1.0f, clamp(pace, 0.25f, 4.0f), smoothstep(0.3f, 0.5f, float(same) / max(votes, 1))) : 1;\n"
    @"    s = 1e9f;\n"
    @"    if (good) {\n"
    @"        u.xy *= pace;\n"
    @"        float zb = exp2(u.z);\n"
    @"        // The same thing a frame earlier was farther off and moved less on the picture: between as much as now (a turn) and\n"
    @"        // as much as its distance then allows (a way ahead).\n"
    @"        float2 less = v.xy * (1 - z / max(2 * zb - z, 0.5f * z));\n"
    @"        float part = dot(less, less) > 1e-3f ? saturate(dot(v.xy - u.xy, less) / dot(less, less)) : 0;\n"
    @"        good = length(u.xy - v.xy + part * less) < 12 + 0.35f * length(v.xy) && zb > 0.6f * z && zb < 1.8f * z + 40;\n"
    @"        if (good && z < 1000) s = zb - z;\n"
    @"    }\n"
    @"    x[t] = s;\n"
    @"    float ahead = middle(x, res, 0, t, s);\n"
    @"    float2 shift = float2(ahead, pace);\n"
    @"    float2 e = 1e9f;\n"
    @"    if (good) {\n"
    @"        On o = on(B, C, a, shift, float4(0), uint2(b));\n"
    @"        e = float2(g) + 1 - fract(b) - o.next;\n"
    @"        if (!all(fabs(e) < 200)) e = 1e9f;\n"
    @"    }\n"
    @"    // Two places each, one near and one far, tell the part that grows with nearness; what is left over is the turn.\n"
    @"    float near = 1 / z;\n"
    @"    x[t] = near;\n"
    @"    ex[t] = e.x;\n"
    @"    ey[t] = e.y;\n"
    @"    threadgroup_barrier(mem_flags::mem_threadgroup);\n"
    @"    int o = (t + 128) % 256;\n"
    @"    float d = near - x[o];\n"
    @"    float2 l = e.x < 1e8f && ex[o] < 1e8f && fabs(d) > 0.006f ? (e - float2(ex[o], ey[o])) / d : float2(1e9f);\n"
    @"    threadgroup_barrier(mem_flags::mem_threadgroup);\n"
    @"    x[t] = l.x;\n"
    @"    float2 lift;\n"
    @"    lift.x = middle(x, res, 1, t, l.x);\n"
    @"    x[t] = l.y;\n"
    @"    lift.y = middle(x, res, 2, t, l.y);\n"
    @"    if (e.x < 1e8f) e -= lift * near;\n"
    @"    x[t] = e.x;\n"
    @"    float tx = middle(x, res, 3, t, e.x);\n"
    @"    x[t] = e.y;\n"
    @"    float ty = middle(x, res, 4, t, e.y);\n"
    @"    if (!t) { found[2] = shift; found[3] = float2(tx, ty); found[4] = lift; }\n"
    @"}\n"
    @"\n"
    @"// Two maps of the input size, what lies where at half time, the nearest wins: of the next frame, and of the one before\n"
    @"// what the next one does not show.\n"
    @"kernel void fo_clear(texture2d<float, access::read> A [[texture(3)]], device uint *mid [[buffer(2)]], uint2 g [[thread_position_in_grid]])\n"
    @"{\n"
    @"    uint w = A.get_width(), i = g.y * w + g.x;\n"
    @"    mid[i] = 0;\n"
    @"    mid[i + w * A.get_height()] = 0;\n"
    @"}\n"
    @"kernel void fo_splat(\n"
    @"    SEEN,\n"
    @"    constant Args &a [[buffer(0)]],\n"
    @"    constant float2 *found [[buffer(1)]],\n"
    @"    device atomic_uint *mid [[buffer(2)]],\n"
    @"    uint2 g [[thread_position_in_grid]])\n"
    @"{\n"
    @"    uint w = A.get_width(), n = w * A.get_height(), i = g.y * w + g.x;\n"
    @"    int2 top = int2(a.in_size) - 1;\n"
    @"    float2 shift = found[2];\n"
    @"    float2 at = float2(g) + 0.5f;\n"
    @"    Way r = way(A, B, C, a, shift, float4(found[3], found[4]), g);\n"
    @"    float2 h = at + r.h * r.m;\n"
    @"    if (in(h, a)) atomic_fetch_max_explicit(&mid[uint(h.y) * w + uint(h.x)], key_of(A.read(g).z) << 20 | i, memory_order_relaxed);\n"
    @"    On o = on(B, C, a, shift, float4(found[3], found[4]), g);\n"
    @"    if (!in(o.mid, a)) return;\n"
    @"    bool still = false;\n"
    @"    if (o.in_n) {\n"
    @"        const int2 by[5] = { int2(0, 0), int2(2, 0), int2(-2, 0), int2(0, 2), int2(0, -2) };\n"
    @"        for (int k = 0; k < 5 && !still; k++) {\n"
    @"            uint2 q = uint2(clamp(int2(o.next) + by[k], int2(0), top));\n"
    @"            float2 m = A.read(q).xy;\n"
    @"            still = length(float2(q) + 0.5f + m - at - (float2(q) + 0.5f - o.next)) < 2 + 0.06f * length(m);\n"
    @"        }\n"
    @"    }\n"
    @"    if (!still) atomic_fetch_max_explicit(&mid[n + uint(o.mid.y) * w + uint(o.mid.x)], key_of(B.read(g).z) << 20 | i, memory_order_relaxed);\n"
    @"}\n"
    @"\n"
    @"// The motion at half time: xy the vector, z its part up to there, w who shows the place: 1 both, 2 the next frame\n"
    @"// alone, 3 the one before alone, 4 neither.\n"
    @"kernel void fo_field(\n"
    @"    SEEN,\n"
    @"    texture2d<float, access::write> field [[texture(5)]],\n"
    @"    constant Args &a [[buffer(0)]],\n"
    @"    constant float2 *found [[buffer(1)]],\n"
    @"    device const uint *mid [[buffer(2)]],\n"
    @"    uint2 g [[thread_position_in_grid]])\n"
    @"{\n"
    @"    int w = A.get_width(), hgt = A.get_height();\n"
    @"    uint n = w * hgt, key = mid[g.y * w + g.x], old = mid[n + g.y * w + g.x];\n"
    @"    int2 top = int2(w, hgt) - 1;\n"
    @"    float2 shift = found[2];\n"
    @"    float4 turn = float4(found[3], found[4]);\n"
    @"    const int2 dir[8] = { int2(1, 0), int2(-1, 0), int2(0, 1), int2(0, -1), int2(1, 1), int2(-1, -1), int2(1, -1), int2(-1, 1) };\n"
    @"    if (!old) for (int k = 0; k < 4; k++) {\n"
    @"        int2 q = int2(g) + dir[k];\n"
    @"        if (all(q >= 0) && all(q <= top)) old = max(old, mid[n + q.y * w + q.x]);\n"
    @"    }\n"
    @"    // Where the frame before spreads a lot, near the lower border at high speed, whole rows stay open between its places.\n"
    @"    if (!old && !key) for (int k = 0; k < 4 && !old; k += 2) {\n"
    @"        uint two[2] = { 0, 0 };\n"
    @"        bool edge[2] = { false, false };\n"
    @"        for (int e = 0; e < 2; e++) for (int s = 2; s <= 10 && !two[e]; s++) {\n"
    @"            int2 q = int2(g) + dir[k + e] * s;\n"
    @"            if (any(q < 0) || any(q > top)) { edge[e] = true; break; }\n"
    @"            two[e] = mid[n + q.y * w + q.x];\n"
    @"        }\n"
    @"        if ((two[0] || edge[0]) && (two[1] || edge[1])) old = max(two[0], two[1]);\n"
    @"    }\n"
    @"    // What the frame before has here counts where it was nearer and has left the picture since.\n"
    @"    if (key && old) {\n"
    @"        uint i = old & IDX;\n"
    @"        if ((old >> 20) <= (key >> 20) + 36 || on(B, C, a, shift, turn, uint2(i % w, i / w)).in_n) old = 0;\n"
    @"    }\n"
    @"    if (key && !old) {\n"
    @"        uint i = key & IDX;\n"
    @"        uint2 p = uint2(i % w, i / w);\n"
    @"        Way r = way(A, B, C, a, shift, turn, p);\n"
    @"        // The vector for this cell's middle, not for where that place fell: on the road it changes from cell to cell.\n"
    @"        float2 off = float2(g) - float2(p) - r.h * r.m;\n"
    @"        float z = A.read(p).z;\n"
    @"        for (int k = 0; k < 2; k++) {\n"
    @"            int2 q = int2(p); q[k] += off[k] > 0 ? 1 : -1;\n"
    @"            if (any(q < 0) || any(q > top)) continue;\n"
    @"            float4 v = A.read(uint2(q));\n"
    @"            float grows = (v[k] - r.m[k]) * (off[k] > 0 ? 1 : -1);\n"
    @"            if (fabs(v.z - z) < 0.06f && fabs(grows) < 1.5f) r.m[k] += grows * clamp(off[k] / max(1 + r.h * grows, 0.4f), -1.5f, 1.5f);\n"
    @"        }\n"
    @"        field.write(float4(r.m, r.h, !r.seen ? 2 : z > SKY ? 1.25f : 1), g);\n"
    @"        return;\n"
    @"    }\n"
    @"    // Nothing of the next frame here: what is about it, the farthest of that.\n"
    @"    uint got[8];\n"
    @"    int away[2] = { 1, 1 };\n"
    @"    for (int k = 0; k < 8; k++) {\n"
    @"        int2 q = int2(g) + dir[k];\n"
    @"        got[k] = all(q >= 0) && all(q <= top) ? mid[q.y * w + q.x] : 0;\n"
    @"    }\n"
    @"    bool crack = !key && ((got[0] && got[1]) || (got[2] && got[3]) || (got[4] && got[5]) || (got[6] && got[7]));\n"
    @"    if (!crack) for (int k = 0; k < 8; k++) for (int s = 2; s <= 128 && !got[k]; s += max(1, s / 2)) {\n"
    @"        int2 q = int2(g) + dir[k] * s;\n"
    @"        if (any(q < 0) || any(q > top)) break;\n"
    @"        got[k] = mid[q.y * w + q.x];\n"
    @"        if (k < 2) away[k] = s;\n"
    @"    }\n"
    @"    uint best = ~0u;\n"
    @"    for (int k = 0; k < 8; k++) if (got[k] && got[k] < best) best = got[k];\n"
    @"    int side = 0; // how far off in the row the place taken stands\n"
    @"    if (got[0] || got[1]) {\n"
    @"        int k = !got[0] ? 1 : !got[1] ? 0 : got[0] <= got[1] ? 0 : 1;\n"
    @"        best = got[k];\n"
    @"        side = k ? -away[1] : away[0];\n"
    @"    }\n"
    @"    if (best == ~0u && !old) { field.write(float4(0, 0, 0.5f, 1), g); return; }\n"
    @"    Way r = { 0, 0.5f, false };\n"
    @"    float2 y = 0;\n"
    @"    if (best != ~0u) {\n"
    @"        uint i = best & IDX;\n"
    @"        uint2 p = uint2(i % w, i / w);\n"
    @"        y = float2(p) + 0.5f;\n"
    @"        r = way(A, B, C, a, shift, turn, p);\n"
    @"    }\n"
    @"    if (crack) { field.write(float4(r.m, r.h, r.seen ? 1 : 2), g); return; }\n"
    @"    if (old) {\n"
    @"        // Moved on from the frame before. What is foretold wrongly for the thing beside it is wrong here by as much.\n"
    @"        uint i = old & IDX;\n"
    @"        uint2 p = uint2(i % w, i / w);\n"
    @"        On o = on(B, C, a, shift, turn, p);\n"
    @"        uint like = ~0u, lz = old >> 20;\n"
    @"        for (int k = 0; k < 8; k++)\n"
    @"            if (got[k] && (like == ~0u || absdiff(got[k] >> 20, lz) < absdiff(like >> 20, lz))) like = got[k];\n"
    @"        if (like != ~0u) {\n"
    @"            uint j = like & IDX;\n"
    @"            uint2 t = uint2(j % w, j / w);\n"
    @"            y = float2(t) + 0.5f;\n"
    @"            r.m = A.read(t).xy;\n"
    @"        }\n"
    @"        float2 e = 0, b = y + r.m;\n"
    @"        if (best != ~0u && in(b, a)) {\n"
    @"            float4 u = B.read(uint2(b));\n"
    @"            if (fabs(B.read(p).z - u.z) < 0.7f && length(u.xy - r.m) < 2 + 0.4f * max(length(u.xy), length(r.m))) {\n"
    @"                e = y + 0.5f - fract(b) - on(B, C, a, shift, turn, uint2(b)).next;\n"
    @"                if (length(e) > 20) e = 0;\n"
    @"            }\n"
    @"        }\n"
    @"        // The road spreads as it comes nearer: from this cell's middle back to where it was in the frame before.\n"
    @"        float2 off = float2(g) + 0.5f - o.mid - 0.5f * e, by = select(float2(-1), float2(1), off > 0) * 2, from = float2(p) + 0.5f;\n"
    @"        float2 wide = 1; // how much wider it stands now\n"
    @"        for (int k = 0; k < 2; k++) {\n"
    @"            float2 at = from; at[k] += by[k];\n"
    @"            if (!in(at, a)) { by[k] = -by[k]; at = from; at[k] += by[k]; }\n"
    @"            On t = on(B, C, a, shift, turn, uint2(at));\n"
    @"            if (fabs(t.z - o.z) < 0.1f * o.z) wide[k] = clamp((t.mid[k] - o.mid[k]) / by[k], 0.5f, 6.0f);\n"
    @"        }\n"
    @"        from += clamp(off / wide, -2.0f, 2.0f);\n"
    @"        field.write(float4(2 * (from - float2(g) - 0.5f), 0.5f, 3), g);\n"
    @"        return;\n"
    @"    }\n"
    @"    float2 p = float2(g) + 0.5f + (1 - r.h) * r.m, q = p - r.m;\n"
    @"    bool there = in(p, a) && length(on(B, C, a, shift, turn, uint2(p)).next - q) < 2.5f + 0.08f * length(r.m);\n"
    @"    // Neither shows it: the ground beside it is drawn over, but only where the next frame has something nearer in its place.\n"
    @"    bool hidden = in(q, a) && A.read(uint2(q)).z < A.read(uint2(y)).z - 0.12f;\n"
    @"    if (there) field.write(float4(r.m, r.h, 3), g);\n"
    @"    else field.write(hidden ? float4(2 * (float2(g) + 0.5f - y - float2(side, 0)), 0.5f, 4) : float4(r.m, r.h, 4), g);\n"
    @"}\n"
    @"\n"
    @"// A place whose motion few about it share takes that of the neighbour most of them share.\n"
    @"#define AS(X, Y) (length(X.xy - Y.xy) < 1.5f && (X.w > 1.5f) == (Y.w > 1.5f))\n"
    @"static int sharing(texture2d<float, access::read> field, int2 g, int2 top, float4 v)\n"
    @"{\n"
    @"    int n = 0;\n"
    @"    for (int y = -2; y < 3; y++) for (int x = -2; x < 3; x++) {\n"
    @"        float4 o = field.read(uint2(clamp(g + int2(x, y), int2(0), top)));\n"
    @"        n += AS(o, v);\n"
    @"    }\n"
    @"    return n;\n"
    @"}\n"
    @"kernel void fo_tidy(\n"
    @"    texture2d<float, access::read> field [[texture(5)]],\n"
    @"    texture2d<float, access::write> clean [[texture(9)]],\n"
    @"    uint2 at [[thread_position_in_grid]])\n"
    @"{\n"
    @"    int2 top = int2(field.get_width(), field.get_height()) - 1, g = int2(at);\n"
    @"    float4 c = field.read(at);\n"
    @"    int corners = 0;\n"
    @"    for (int k = 0; k < 4; k++) {\n"
    @"        float4 o = field.read(uint2(clamp(g + int2(k & 1 ? 1 : -1, k & 2 ? 1 : -1), int2(0), top)));\n"
    @"        corners += AS(o, c);\n"
    @"    }\n"
    @"    if (corners < 3) {\n"
    @"        int with = sharing(field, g, top, c);\n"
    @"        if (with < 10) {\n"
    @"            int best = with + 2;\n"
    @"            for (int k = 0; k < 8; k++) {\n"
    @"                int2 d = k < 4 ? int2(k == 1 ? -1 : k == 2 ? 1 : 0, k == 0 ? -1 : k == 3 ? 1 : 0) : int2(k & 1 ? 1 : -1, k > 5 ? 1 : -1);\n"
    @"                float4 v = field.read(uint2(clamp(g + d, int2(0), top)));\n"
    @"                int n = sharing(field, g, top, v);\n"
    @"                if (n > best) { best = n; c = v; }\n"
    @"            }\n"
    @"        }\n"
    @"    }\n"
    @"    clean.write(c, at);\n"
    @"}\n"
    @"\n"
    @"constexpr sampler S(filter::linear, address::clamp_to_edge);\n"
    @"// What lies fast on the screen and not on the world: the title darkens its picture toward the border, and reddens it while\n"
    @"// the player is hurt. As a gain and as a colour added, each over x^2 and y^2 from the middle.\n"
    @"static float2 rim_at(float2 uv) { float2 u = 2 * uv - 1, s = u * u; return s; }\n"
    @"// A colour read at `at` as it is at `uv`.\n"
    @"static float3 to_here(float3 c, float2 at, float2 uv, constant float4 *rim)\n"
    @"{\n"
    @"    float2 d = rim_at(uv) - rim_at(at);\n"
    @"    float3 gain = d.x * rim[0].xyz + d.y * rim[1].xyz;\n"
    @"    float3 more = d.x * rim[2].xyz + d.y * rim[3].xyz;\n"
    @"    return saturate(c + clamp(c * gain + more, -0.4f, 0.4f));\n"
    @"}\n"
    @"// One of the unknowns' terms at a place seen in both frames: a gain's, an added colour's (`g` 0), or the whole picture\n"
    @"// brighter or darker (`k` 1).\n"
    @"struct Term { float2 of; float k; float3 g; };\n"
    @"static Term term(int i) { Term t; t.of = 0; if (i < 4) t.of[i % 2] = 1; t.k = i >= 4; t.g = i < 2 || i == 4 ? 1 : 0; return t; }\n"
    @"static float3 at_place(Term t, float2 moved, float3 mean) { return (dot(moved, t.of) + t.k) * mix(float3(1), mean, t.g); }\n"
    @"// Finds it from 256 places: the same ground at two places of the screen differs by just that. Least squares, 4 times,\n"
    @"// places that do not fit (a shadow, a wrong motion) count less each time.\n"
    @"kernel void fo_rim(\n"
    @"    texture2d<float, access::sample> before [[texture(1)]],\n"
    @"    texture2d<float, access::sample> next [[texture(2)]],\n"
    @"    texture2d<float, access::read> A [[texture(3)]],\n"
    @"    constant Args &a [[buffer(0)]],\n"
    @"    device float4 *found [[buffer(1)]],\n"
    @"    uint t [[thread_index_in_threadgroup]])\n"
    @"{\n"
    @"    enum { N = 6, TERMS = N * (N + 1) / 2 + N, PARTS = 256 / TERMS, EACH = 256 / PARTS };\n"
    @"    threadgroup float3 mean[256], differ[256], part[256], sum[256], k[N];\n"
    @"    threadgroup float2 moved[256];\n"
    @"    float2 px = 1 / float2(next.get_width(), next.get_height());\n"
    @"    uint2 g = uint2((float2(t % 16, t / 16) + 0.5f) / 16 * a.in_size);\n"
    @"    float2 q = (float2(g) + 0.5f) / a.in_size, p = q + A.read(g).xy / a.in_size;\n"
    @"    float3 b = 0, n = 0;\n"
    @"    for (int i = 0; i < 16; i++) {\n"
    @"        float2 o = (float2(i % 4, i / 4) - 1.5f) * 3 * px;\n"
    @"        b += before.sample(S, p + o).xyz / 16;\n"
    @"        n += next.sample(S, q + o).xyz / 16;\n"
    @"    }\n"
    @"    float3 m = 0.5f * (b + n), e = b - n, w = all(p > 0.01f) && all(p < 0.99f) ? 1 : 0;\n"
    @"    float2 d = rim_at(p) - rim_at(q);\n"
    @"    mean[t] = m;\n"
    @"    differ[t] = e;\n"
    @"    moved[t] = d;\n"
    @"    // Each thread adds up one product of two terms over some of the places.\n"
    @"    int row = 0, col = t % TERMS, from = t / TERMS * EACH, to = t < TERMS * PARTS ? from + EACH : from;\n"
    @"    while (row < N && col >= N + 1 - row) col -= N + 1 - row++;\n"
    @"    col += row;\n"
    @"    Term x = term(row), y = term(min(col, N - 1));\n"
    @"    bool last = col == N;\n"
    @"    for (int turn = 0; turn < 4; turn++) {\n"
    @"        float3 fits = w;\n"
    @"        if (turn) {\n"
    @"            float3 off = e;\n"
    @"            for (int i = 0; i < N; i++) off -= at_place(term(i), d, m) * k[i];\n"
    @"            fits /= 1 + off * off * 2500;\n"
    @"        }\n"
    @"        part[t] = fits;\n"
    @"        threadgroup_barrier(mem_flags::mem_threadgroup);\n"
    @"        float3 total = 0;\n"
    @"        for (int s = from; s < to; s++)\n"
    @"            total += part[s] * at_place(x, moved[s], mean[s]) * (last ? differ[s] : at_place(y, moved[s], mean[s]));\n"
    @"        sum[t] = total;\n"
    @"        threadgroup_barrier(mem_flags::mem_threadgroup);\n"
    @"        if (!t) {\n"
    @"            float3 m[N][N + 1];\n"
    @"            for (int i = 0, at = 0; i < N; i++) for (int j = i; j <= N; j++, at++) {\n"
    @"                float3 v = 0;\n"
    @"                for (int l = 0; l < PARTS; l++) v += sum[at + l * TERMS];\n"
    @"                m[i][j] = v;\n"
    @"                if (j < N) m[j][i] = v;\n"
    @"            }\n"
    @"            // On ground of one brightness darker and coloured look the same: in doubt it is darker, or what lies in the\n"
    @"            // shade there takes on a colour.\n"
    @"            // And the same for all colours, but where the places tell them apart (the reddened border).\n"
    @"            for (int i = 0; i < N; i++) {\n"
    @"                bool gain = i < 2 || i == 4;\n"
    @"                float pull = gain ? turn ? 0.1f : 0.0026f : 0.4f;\n"
    @"                m[i][i] += pull;\n"
    @"                if (gain && turn) m[i][N] += pull * dot(k[i], float3(1.0f / 3));\n"
    @"            }\n"
    @"            for (int i = 0; i < N; i++) for (int r = i + 1; r < N; r++) {\n"
    @"                float3 f = m[r][i] / m[i][i];\n"
    @"                for (int j = i; j <= N; j++) m[r][j] -= f * m[i][j];\n"
    @"            }\n"
    @"            for (int i = N - 1; i >= 0; i--) {\n"
    @"                float3 v = m[i][N];\n"
    @"                for (int j = i + 1; j < N; j++) v -= m[i][j] * k[j];\n"
    @"                k[i] = v / m[i][i];\n"
    @"            }\n"
    @"        }\n"
    @"        threadgroup_barrier(mem_flags::mem_threadgroup);\n"
    @"    }\n"
    @"    if (t < 4) found[4 + t] = float4(k[t], 0);\n"
    @"}\n"
    @"static float gone(float2 uv, float2 move)\n"
    @"{\n"
    @"    float2 inside = min(uv, 1 - uv), band = min(fabs(move) * 2, 0.12f);\n"
    @"    float2 g = select(float2(0), 1 - smoothstep(float2(0), max(band, 1e-6f), inside), band > 5e-4f);\n"
    @"    return max(g.x, g.y);\n"
    @"}\n"
    @"// How far apart the two frames are around their places `p` and `q`.\n"
    @"static float apart_at(texture2d<float, access::sample> before, texture2d<float, access::sample> next, float2 p, float2 q, float2 px,\n"
    @"                      float2 uv, constant float4 *rim)\n"
    @"{\n"
    @"    float3 b = 0, n = 0;\n"
    @"    const float2 at[4] = { float2(-1, -1), float2(1, -1), float2(-1, 1), float2(1, 1) };\n"
    @"    for (int i = 0; i < 4; i++) {\n"
    @"        b += before.sample(S, p + at[i] * px).xyz * 0.25f;\n"
    @"        n += next.sample(S, q + at[i] * px).xyz * 0.25f;\n"
    @"    }\n"
    @"    float3 d = fabs(to_here(b, p, uv, rim) - to_here(n, q, uv, rim));\n"
    @"    return max3(d.x, d.y, d.z);\n"
    @"}\n"
    @"// Catmull-Rom in five reads: keeps the picture as sharp as the two it is made from.\n"
    @"static float3 sharp(texture2d<float, access::sample> t, float2 uv, float2 size)\n"
    @"{\n"
    @"    float2 p = uv * size, c = floor(p - 0.5f) + 0.5f, f = p - c;\n"
    @"    float2 w0 = f * (-0.5f + f * (1 - 0.5f * f)), w1 = 1 + f * f * (-2.5f + 1.5f * f);\n"
    @"    float2 w2 = f * (0.5f + f * (2 - 1.5f * f)), w3 = f * f * (-0.5f + 0.5f * f), w12 = w1 + w2;\n"
    @"    float2 a = (c - 1) / size, m = (c + w2 / w12) / size, e = (c + 2) / size;\n"
    @"    float3 s = t.sample(S, m).xyz * w12.x * w12.y\n"
    @"        + t.sample(S, float2(a.x, m.y)).xyz * w0.x * w12.y + t.sample(S, float2(e.x, m.y)).xyz * w3.x * w12.y\n"
    @"        + t.sample(S, float2(m.x, a.y)).xyz * w12.x * w0.y + t.sample(S, float2(m.x, e.y)).xyz * w12.x * w3.y;\n"
    @"    return saturate(s / (w12.x * w12.y + (w0.x + w3.x) * w12.y + w12.x * (w0.y + w3.y)));\n"
    @"}\n"
    @"static bool inside(float2 u) { return all(u >= 0) && all(u <= 1); }\n"
    @"// Light or shade on the same ground: all colours by about the same part. Not a wheel or a car in its place.\n"
    @"static bool shade(float3 a, float3 b)\n"
    @"{\n"
    @"    float3 r = (a + 0.02f) / (b + 0.02f);\n"
    @"    float lo = min3(r.x, r.y, r.z), hi = max3(r.x, r.y, r.z);\n"
    @"    return hi < 1.8f * lo && lo > 0.12f && hi < 1 / 0.12f;\n"
    @"}\n"
    @"// One frame alone shows the ground here. About the player's car its shadow rides along: both frames agree there, and not\n"
    @"// with what the ground had.\n"
    @"static float3 ridden(texture2d<float, access::sample> before, texture2d<float, access::sample> next, constant float2 *found,\n"
    @"                     float2 uv, float2 size, float3 c, float2 sure)\n"
    @"{\n"
    @"    constant float4 *rim = (constant float4 *)(found + 8);\n"
    @"    float2 car = found[0], reach = found[1], px = 1 / size;\n"
    @"    float wide = reach.x + reach.y, off = uv.x - 0.5f;\n"
    @"    float aside = max(-off - reach.x, off - reach.y), near = reach.x < 0 || uv.y < 0.5f ? 0 : 1 - smoothstep(0.7f * wide, wide, aside);\n"
    @"    float2 p = uv + 0.5f * car, q = uv - 0.5f * car;\n"
    @"    if (near <= 0 || !inside(p) || !inside(q)) return c;\n"
    @"    float3 rides = 0.5f * (sharp(before, p, size) + sharp(next, q, size)), d = fabs(rides - c);\n"
    @"    float differ = max3(d.x, d.y, d.z);\n"
    @"    if (differ < 0.08f || (aside > 0.25f * wide && !shade(rides, c))) return c;\n"
    @"    return mix(c, rides, near * smoothstep(0.08f, 0.2f, differ) * (1 - smoothstep(sure.x, sure.y, apart_at(before, next, p, q, 2 * px, uv, rim) / differ)));\n"
    @"}\n"
    @"kernel void fo_make(\n"
    @"    texture2d<float, access::write> out [[texture(0)]],\n"
    @"    texture2d<float, access::sample> before [[texture(1)]],\n"
    @"    texture2d<float, access::sample> next [[texture(2)]],\n"
    @"    texture2d<float, access::read> field [[texture(9)]],\n"
    @"    constant Args &a [[buffer(0)]],\n"
    @"    constant float2 *found [[buffer(1)]],\n"
    @"    uint2 g [[thread_position_in_grid]])\n"
    @"{\n"
    @"    float2 size = float2(out.get_width(), out.get_height()), px = 1 / size, uv = (float2(g) + 0.5f) * px, to = 1 / a.in_size;\n"
    @"    float2 f = uv * a.in_size - 0.5f;\n"
    @"    constant float4 *rim = (constant float4 *)(found + 8);\n"
    @"    int2 i = int2(floor(f)), top = int2(a.in_size) - 1;\n"
    @"    float2 k = f - float2(i);\n"
    @"    float4 v[4];\n"
    @"    for (int t = 0; t < 4; t++) v[t] = field.read(uint2(clamp(i + int2(t & 1, t >> 1), int2(0), top)));\n"
    @"    float4 mine = v[(k.x > 0.5f ? 1 : 0) + (k.y > 0.5f ? 2 : 0)], other = mine;\n"
    @"    float unlike = 0;\n"
    @"    for (int t = 0; t < 4; t++) {\n"
    @"        float2 e = v[t].xy - mine.xy;\n"
    @"        float l = dot(e, e);\n"
    @"        if (l > unlike) { unlike = l; other = v[t]; }\n"
    @"    }\n"
    @"    float one = max(1.0f, 4e-4f * dot(mine.xy, mine.xy));\n"
    @"    if (unlike < one) mine.xyz = mix(mix(v[0], v[1], k.x), mix(v[2], v[3], k.x), k.y).xyz;\n"
    @"    float who = floor(mine.w);\n"
    @"    bool sky = mine.w != who;\n"
    @"    float2 p = uv + (1 - mine.z) * mine.xy * to, q = uv - mine.z * mine.xy * to;\n"
    @"    if (unlike >= one) {\n"
    @"        // Two things meet here: the motion under which both frames agree.\n"
    @"        float2 p2 = uv + (1 - other.z) * other.xy * to, q2 = uv - other.z * other.xy * to;\n"
    @"        if (inside(p2) && inside(q2) && apart_at(before, next, p2, q2, px, uv, rim) < 0.7f * apart_at(before, next, p, q, px, uv, rim)) {\n"
    @"            p = p2;\n"
    @"            q = q2;\n"
    @"            who = floor(other.w);\n"
    @"            sky = other.w != who;\n"
    @"        }\n"
    @"    }\n"
    @"    float3 c;\n"
    @"    if (inside(p) && inside(q)) {\n"
    @"        float3 b = to_here(sharp(before, p, size), p, uv, rim), n = to_here(sharp(next, q, size), q, uv, rim), e = fabs(b - n);\n"
    @"        c = who == 1 ? 0.5f * (b + n) : who == 3 ? b : n;\n"
    @"        float rode = 0; // how far this place follows another motion than its own\n"
    @"        if (who != 1) c = ridden(before, next, found, uv, size, c, float2(0.35f, 0.7f));\n"
    @"        else if (sky && max3(e.x, e.y, e.z) > 0.03f) {\n"
    @"            // Something thin before the sky in one of them alone, a wire that has moved on: the other shows the sky.\n"
    @"            float3 bb = 0, nn = 0;\n"
    @"            for (int t = 0; t < 4; t++) {\n"
    @"                float2 o = float2(t & 1 ? 1 : -1, t & 2 ? 1 : -1) * 5 * px;\n"
    @"                bb += to_here(before.sample(S, p + o).xyz, p, uv, rim) * 0.25f;\n"
    @"                nn += to_here(next.sample(S, q + o).xyz, q, uv, rim) * 0.25f;\n"
    @"            }\n"
    @"            float3 db = fabs(b - 0.5f * (bb + nn)), dn = fabs(n - 0.5f * (bb + nn));\n"
    @"            float mb = max3(db.x, db.y, db.z), mn = max3(dn.x, dn.y, dn.z);\n"
    @"            c = mix(b, n, smoothstep(0.35f, 0.65f, mb / (mb + mn + 1e-4f)));\n"
    @"        } else if (max3(e.x, e.y, e.z) > 0.05f) {\n"
    @"            // Both show the place and yet differ: a shadow or a gleam that moves with something else near by. The ground\n"
    @"            // about the player's car: its shadow rides with it (fg_ride).\n"
    @"            float2 car = found[0], reach = found[1];\n"
    @"            float wide = reach.x + reach.y, off = uv.x - 0.5f;\n"
    @"            bool by_car = reach.x >= 0 && uv.y >= 0.5f && max(-off - reach.x, off - reach.y) < wide;\n"
    @"            float road = apart_at(before, next, p, q, 3 * px, uv, rim), best = 0.6f * road;\n"
    @"            float2 p2 = p, q2 = q;\n"
    @"            bool found_one = false, rides = false;\n"
    @"            if (road > 0.12f) for (int t = 0; t < 9; t++) {\n"
    @"                float4 o = float4(car * a.in_size, 0.5f, 1);\n"
    @"                if (t == 8 && !by_car) break;\n"
    @"                int r = t < 4 ? 20 : 60;\n"
    @"                if (t < 8) o = field.read(uint2(clamp(int2(f) + int2(t & 1 ? r : -r, t & 2 ? r : -r), int2(0), top)));\n"
    @"                float2 p3 = uv + (1 - o.z) * o.xy * to, q3 = uv - o.z * o.xy * to;\n"
    @"                if (length((p3 - p) * size) < 1 || !inside(p3) || !inside(q3)) continue;\n"
    @"                float d = apart_at(before, next, p3, q3, 3 * px, uv, rim);\n"
    @"                if (d < best) { best = d; p2 = p3; q2 = q3; found_one = true; rides = t == 8; }\n"
    @"            }\n"
    @"            if (found_one) {\n"
    @"                float3 o = 0.5f * (to_here(sharp(before, p2, size), p2, uv, rim) + to_here(sharp(next, q2, size), q2, uv, rim));\n"
    @"                if (!rides || max(-off - reach.x, off - reach.y) < 0.25f * wide || shade(o, c)) {\n"
    @"                    rode = smoothstep(0.12f, 0.24f, road) * (1 - smoothstep(0.24f, 0.6f, best / road));\n"
    @"                    c = mix(c, o, rode);\n"
    @"                }\n"
    @"            }\n"
    @"        }\n"
    @"        // Where one of the frames ends the other takes over bit by bit: the title darkens its picture toward the border.\n"
    @"        float2 half_way = 0.5f * (p - q);\n"
    @"        float to_before = gone(q, half_way), to_next = gone(p, half_way);\n"
    @"        if (to_before > to_next && who != 2) c = mix(c, b, (to_before - to_next) * (1 - rode));\n"
    @"        else if (to_next > to_before && who != 3) c = mix(c, n, (to_next - to_before) * (1 - rode));\n"
    @"    } else {\n"
    @"        float2 at = clamp(inside(q) || who == 4 ? q : p, px, 1 - px);\n"
    @"        c = to_here(inside(q) || who == 4 ? sharp(next, at, size) : sharp(before, at, size), at, uv, rim);\n"
    @"        c = ridden(before, next, found, uv, size, c, float2(0.2f, 0.45f));\n"
    @"    }\n"
    @"    out.write(float4(c, 1), g);\n"
    @"}\n";

enum { FO_PREP, FO_CLOSE, FO_CLEAR, FO_SHIFT, FO_RIM, FO_SPLAT, FO_FIELD, FO_TIDY, FO_MAKE, FO_KERNELS };
// Under submit_lock, but for the sums.
static id<MTLComputePipelineState> fo_pso[FO_KERNELS];
static id<MTLTexture> fo_seen[3], fo_field[2]; // the last three frames as fo_prep leaves them; the field and the tidied one
static id<MTLBuffer> fo_mid, fo_found;
static __strong id fo_at;
static NSUInteger fo_w, fo_h;
static u64 fo_turn;               // the frame prepared last, `fo_seen[fo_turn % 3]`
static int fo_have;               // how many that follow each other are prepared
static int fo_took_over;          // MetalFX's own history has a gap since
static _Atomic int fo_way;        // the way frames are made now (ab): 1 ours
static _Atomic u64 fo_gpu_ns[2], fo_gpu_n[2]; // the frame between on the GPU, by who made it: 0 MetalFX, 1 ours

static int fo_mode(void)
{
    static int mode = -1;
    if (mode < 0) {
        const char *e = getenv("SILICA_METALFX_FG_OWN");
        mode = !e || !*e || !strcmp(e, "0") ? 0 : !strcmp(e, "ab") ? 2 : 1;
        if (mode) fprintf(stderr, "silica_metal: the frame between is made by Silica's own programs (SILICA_METALFX_FG_OWN=%s)\n", e);
    }
    return mode;
}
static int fo_on(void)
{
    int m = fo_mode();
    return m == 2 ? atomic_load_explicit(&fo_way, memory_order_relaxed) : m;
}

// SILICA_METALFX_FG_ALONE=1 with SILICA_METALFX_FG_OWN=1: MetalFX's interpolator (52 MiB at 1080p, 90 at 1440p) and the
// texture of its corrections are not made. The two frames after a cut, for which ours has no history yet, are shown
// without one in between. If ours cannot be set up, MetalFX's is made after all.
static int fo_broken;

static int fo_alone(void)
{
    static int on = -1;
    if (on < 0) {
        const char *v = getenv("SILICA_METALFX_FG_ALONE");
        on = v && *v && strcmp(v, "0") && fo_mode() == 1;
        if (on) fprintf(stderr, "silica_metal: SILICA_METALFX_FG_ALONE=1: MetalFX's frame interpolator is made only if ours fails\n");
    }
    return on && !fo_broken;
}

static void fo_note(int ours, double seconds)
{
    if (!fo_mode()) return;
    atomic_fetch_add(&fo_gpu_ns[ours], (u64)(seconds * 1e9));
    atomic_fetch_add(&fo_gpu_n[ours], 1);
}

static int fo_by_size(const void *a, const void *b)
{
    float x = *(const float *)a, y = *(const float *)b;
    return x < y ? -1 : x > y;
}

// Once a presented frame, on the thread that presents, as eg_frame (early-geo.h). The first 300 ms after a change are left out.
static void fo_frame(u64 busy_ns)
{
    if (fo_mode() != 2) return;
    static u64 period, since, counted, last, busy0, gpu0, n0, blocks;
    static float ms[1024];
    static int frames;
    if (!period) {
        const char *e = getenv("SILICA_METALFX_FG_OWN_MS");
        int v = e ? atoi(e) : 0;
        period = (u64)(v >= 1000 ? v : 2000) * 1000000ull;
    }
    u64 now = now_ns();
    int way = fo_on();
    if (!since) { since = now; return; }
    if (!counted) {
        if (now - since < 300000000ull) return;
        counted = last = now; frames = 0; busy0 = busy_ns;
        gpu0 = atomic_load(&fo_gpu_ns[way]); n0 = atomic_load(&fo_gpu_n[way]);
        return;
    }
    if (frames < 1024) ms[frames] = (float)(now - last) / 1e6f;
    frames++; last = now;
    if (now - since < period) return;
    int kept = frames < 1024 ? frames : 1024;
    u64 made = atomic_load(&fo_gpu_n[way]) - n0;
    qsort(ms, (size_t)kept, sizeof ms[0], fo_by_size);
    fprintf(stderr, "silica_metal: fg own block %llu %s: %d frames, %.3f ms a frame, median %.3f, gpu busy %.3f ms; the frame between %.3f ms, %llu made\n",
            blocks++, way ? "on" : "off", frames, (double)(now - counted) / 1e6 / frames, ms[kept / 2], (double)(busy_ns - busy0) / 1e6 / frames,
            made ? (double)(atomic_load(&fo_gpu_ns[way]) - gpu0) / 1e6 / (double)made : 0.0, made);
    since = now; counted = 0;
    atomic_store(&fo_way, !way);
}

API_AVAILABLE(macos(26.0))
static int fo_ready(NSUInteger in_w, NSUInteger in_h, NSMutableArray *held)
{
    static int made; // 1 the programs are there, -1 failed
    if (!made) {
        made = -1;
        NSString *names[FO_KERNELS] = { @"fo_prep", @"fo_close", @"fo_clear", @"fo_shift", @"fo_rim", @"fo_splat", @"fo_field", @"fo_tidy", @"fo_make" };
        NSError *err = nil;
        u64 t = now_ns();
        id<MTLLibrary> lib = [device newLibraryWithSource:fg_own_src options:nil error:&err];
        int n = 0;
        for (; lib && n < FO_KERNELS; n++) {
            id<MTLFunction> fn = [lib newFunctionWithName:names[n]];
            fo_pso[n] = fn ? [device newComputePipelineStateWithFunction:fn error:&err] : nil;
            if (!fo_pso[n]) break;
        }
        // fg_ride finds the player's car for both ways.
        int car = fg_edge_pipeline() && fg_ride_on;
        fo_found = [device newBufferWithLength:256 options:MTLResourceStorageModePrivate | MTLResourceHazardTrackingModeUntracked];
        fo_at = mtl4_make_arg_table(3, 10, 0, NO);
        if (n == FO_KERNELS && car && fo_found && fo_at && fo_pso[FO_SHIFT].maxTotalThreadsPerThreadgroup >= FG_RIDE_THREADS &&
            fo_pso[FO_RIM].maxTotalThreadsPerThreadgroup >= FG_RIDE_THREADS) {
            make_resident(fo_found);
            made = 1;
        }
        fprintf(stderr, "silica_metal: Silica's own frame between: %s (%.0f ms)\n",
                made > 0 ? "programs made" : err ? err.localizedDescription.UTF8String : car ? "failed" : "needs SILICA_METALFX_FG_RIDE", (now_ns() - t) / 1e6);
    }
    if (made < 0) return 0;
    if (fo_w == in_w && fo_h == in_h) return 1;
    // Another input size: all of it anew. What the last present still reads is held by it.
    fo_w = fo_h = 0;
    fo_have = 0;
    id<MTLTexture> t[5];
    for (int i = 0; i < 5; i++) {
        u64 w = 0, h = 0, fmt = 0, usage = 0;
        t[i] = nil;
        id<MTLTexture> fresh = mfx_ensure_private_tex(&t[i], &w, &h, &fmt, &usage, in_w, in_h, MTLPixelFormatRGBA16Float,
                                                      MTLTextureUsageShaderRead | MTLTextureUsageShaderWrite, held);
        if (!fresh) { for (int k = 0; k < i; k++) defer_unresident(t[k]); return 0; }
    }
    id<MTLBuffer> mid = [device newBufferWithLength:in_w * in_h * 8 options:MTLResourceStorageModePrivate | MTLResourceHazardTrackingModeUntracked];
    if (!mid) { for (int k = 0; k < 5; k++) defer_unresident(t[k]); return 0; }
    make_resident(mid);
    for (int i = 0; i < 5; i++) {
        id<MTLTexture> __strong *slot = i < 3 ? &fo_seen[i] : &fo_field[i - 3];
        if (*slot) { [held addObject:*slot]; defer_unresident(*slot); }
        *slot = t[i];
    }
    if (fo_mid) { [held addObject:fo_mid]; defer_unresident(fo_mid); }
    fo_mid = mid;
    fo_w = in_w;
    fo_h = in_h;
    return 1;
}

// The frame between `before` and `next` into `out`, all in one encoder between two of `fence`. 1: made. 0: this frame is
// kept for the next ones at most, and MetalFX has to make it. `args` lies at `args_at` in GPU memory.
API_AVAILABLE(macos(26.0))
static int fo_encode(id<MTL4CommandBuffer> cb, id<MTLFence> fence, u64 args_at, NSUInteger in_w, NSUInteger in_h, int cut,
                     id<MTLTexture> depth, id<MTLTexture> motion, id<MTLTexture> before, id<MTLTexture> next, id<MTLTexture> out,
                     NSMutableArray *held)
{
    if (!fo_on()) { fo_have = 0; return 0; }
    if (!fo_ready(in_w, in_h, held)) { fo_have = 0; fo_broken = 1; return 0; }
    if (cut) fo_have = 0;
    fo_turn++;
    if (fo_have < 3) fo_have++;
    int whole = fo_have == 3;
    id<MTLTexture> a = fo_seen[fo_turn % 3], b = fo_seen[(fo_turn + 2) % 3], c = fo_seen[(fo_turn + 1) % 3];
    MTLSize group = MTLSizeMake(8, 8, 1), in = MTLSizeMake(in_w, in_h, 1);
    id<MTL4ArgumentTable> at = (id<MTL4ArgumentTable>)fo_at;
    [at setAddress:args_at atIndex:0];
    [at setAddress:fo_found.gpuAddress atIndex:1];
    [at setAddress:fo_mid.gpuAddress atIndex:2];
    [at setTexture:motion.gpuResourceID atIndex:3];
    [at setTexture:depth.gpuResourceID atIndex:4];
    [at setTexture:fo_field[0].gpuResourceID atIndex:8]; // free until fo_field: what fo_prep makes on its way to fo_close
    id<MTL4ComputeCommandEncoder> e = [cb computeCommandEncoder];
    [e waitForFence:fence beforeEncoderStages:MTLStageDispatch];
    [e setArgumentTable:at];
    [e setComputePipelineState:fo_pso[FO_PREP]];
    [e dispatchThreads:in threadsPerThreadgroup:group];
    void (^then)(void) = ^{
        [e barrierAfterEncoderStages:MTLStageDispatch beforeEncoderStages:MTLStageDispatch visibilityOptions:MTL4VisibilityOptionDevice];
    };
    then();
    [at setTexture:fo_field[0].gpuResourceID atIndex:5];
    [at setTexture:a.gpuResourceID atIndex:8];
    [e setComputePipelineState:fo_pso[FO_CLOSE]];
    [e dispatchThreads:in threadsPerThreadgroup:group];
    if (whole) {
        for (NSUInteger m = 0; m < 3; m++) [e setThreadgroupMemoryLength:FG_RIDE_THREADS * 4 atIndex:m];
        [e setThreadgroupMemoryLength:48 atIndex:3];
        MTLSize one = MTLSizeMake(1, 1, 1), all = MTLSizeMake(FG_RIDE_THREADS, 1, 1);
        [e setComputePipelineState:fg_ride_pso];
        [e dispatchThreadgroups:one threadsPerThreadgroup:all];
        // From here on place 3 is the prepared frame, no longer the title's motion.
        [at setTexture:a.gpuResourceID atIndex:3];
        [at setTexture:b.gpuResourceID atIndex:6];
        [at setTexture:c.gpuResourceID atIndex:7];
        [at setTexture:fo_field[1].gpuResourceID atIndex:9];
        [at setTexture:out.gpuResourceID atIndex:0];
        [at setTexture:before.gpuResourceID atIndex:1];
        [at setTexture:next.gpuResourceID atIndex:2];
        [e setComputePipelineState:fo_pso[FO_CLEAR]];
        [e dispatchThreads:in threadsPerThreadgroup:group];
        then();
        for (int k = FO_SHIFT; k <= FO_RIM; k++) {
            [e setComputePipelineState:fo_pso[k]];
            [e dispatchThreadgroups:one threadsPerThreadgroup:all];
        }
        for (int k = FO_SPLAT; k <= FO_MAKE; k++) {
            then();
            [e setComputePipelineState:fo_pso[k]];
            [e dispatchThreads:k == FO_MAKE ? MTLSizeMake(out.width, out.height, 1) : in threadsPerThreadgroup:group];
        }
    }
    [e updateFence:fence afterEncoderStages:MTLStageDispatch];
    [e endEncoding];
    for (id t in @[ a, b, c, fo_field[0], fo_field[1], fo_mid ]) [held addObject:t];
    return whole;
}

// SILICA_METALFX_FG_OWN_SAVE=<folder>: every 1200 frames the picture, the depth and the motion of five that follow each
// other, as raw files, to compare both ways offline on what the title draws. For diagnosis only: these are pictures of
// the title.
// SILICA_METALFX_FG_OWN_SAVE_EVERY=<frames>, from 60 on, in place of the 1200; FO_SETS times at most (3 GB at 1080p).
enum { FO_SAVED = 5, FO_SETS = 40 };
API_AVAILABLE(macos(26.0))
static dispatch_block_t fo_save(id<MTL4CommandBuffer> cb, id<MTLFence> fence, NSUInteger in_w, NSUInteger in_h, const float *scale, int cut,
                                id<MTLTexture> depth, id<MTLTexture> motion, id<MTLTexture> picture)
{
    static int asked = -1;
    static const char *folder;
    static u64 seen, every = 1200;
    static id<MTLBuffer> room[FO_SAVED];
    if (asked < 0) {
        folder = getenv("SILICA_METALFX_FG_OWN_SAVE");
        asked = folder && *folder;
        const char *v = getenv("SILICA_METALFX_FG_OWN_SAVE_EVERY");
        if (v && atoi(v) >= 60) every = (u64)atoi(v);
    }
    if (!asked) return nil;
    u64 n = seen++, set = n / every, at = n % every;
    if (!set || set > FO_SETS || at >= FO_SAVED || depth.pixelFormat != MTLPixelFormatR32Float || motion.pixelFormat != MTLPixelFormatRG16Float) return nil;
    NSUInteger w = picture.width, h = picture.height, part = in_w * in_h * 4, bytes = w * h * 4 + 2 * part;
    if (room[at].length < bytes) {
        if (room[at]) return nil;
        room[at] = [device newBufferWithLength:bytes options:MTLResourceStorageModeShared | MTLResourceHazardTrackingModeUntracked];
        if (!room[at]) return nil;
        make_resident(room[at]);
    }
    id<MTLBuffer> to = room[at];
    id<MTL4ComputeCommandEncoder> e = [cb computeCommandEncoder];
    [e waitForFence:fence beforeEncoderStages:MTLStageBlit];
    id<MTLTexture> t[3] = { picture, depth, motion };
    for (int i = 0; i < 3; i++) {
        MTLSize size = i ? MTLSizeMake(in_w, in_h, 1) : MTLSizeMake(w, h, 1);
        [e copyFromTexture:t[i] sourceSlice:0 sourceLevel:0 sourceOrigin:MTLOriginMake(0, 0, 0) sourceSize:size
                  toBuffer:to destinationOffset:i ? w * h * 4 + (NSUInteger)(i - 1) * part : 0
            destinationBytesPerRow:size.width * 4 destinationBytesPerImage:size.width * size.height * 4];
    }
    [e updateFence:fence afterEncoderStages:MTLStageBlit];
    [e endEncoding];
    NSString *name = [NSString stringWithFormat:@"%s/set%llu-%llu_%lux%lu_%lux%lu_%g_%g_%d.raw", folder, set, at, (unsigned long)w, (unsigned long)h,
                      (unsigned long)in_w, (unsigned long)in_h, scale[0], scale[1], cut];
    return ^{
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
            [[NSData dataWithBytesNoCopy:to.contents length:bytes freeWhenDone:NO] writeToFile:name atomically:NO];
        });
    };
}
#endif
