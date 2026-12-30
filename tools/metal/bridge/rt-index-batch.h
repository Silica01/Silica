#ifndef RT_INDEX_BATCH_H
#define RT_INDEX_BATCH_H
#include <stdint.h>
#include <string.h>

static inline int rt_index_batch_requested(const char *value)
{
    return !value || !strcmp(value, "1");
}

// A thread writes 12 bytes, either one 32-bit triangle or two 16-bit ones.
// Keep one descriptor per geometry, even when a group needs several rounds.
enum { RT_INDEX_JOBS = 64, RT_INDEX_TRIANGLES = 1024 };
typedef struct { uint64_t base, bytes; } RTIndexBuffer;
typedef struct { uint64_t address; uint32_t dst, count, upper, pad; } RTIndexTile;
_Static_assert(sizeof(RTIndexTile) == 24, "Metal index tile stride");
typedef struct { unsigned jobs, groups, width; uint64_t end; } RTIndexPlan;

static inline RTIndexPlan rt_index_plan(const uint64_t *w, uint64_t words, RTIndexBuffer dst,
    RTIndexTile *tiles, RTIndexBuffer (*resolve)(uint64_t))
{
    RTIndexPlan p = {0};
    if (words < 20 || (w[1] != 2 && w[1] != 3) || !w[4] || !dst.base ||
        (dst.base & 3) || dst.bytes > UINT64_MAX - dst.base) return p;
    const uint64_t *first = w;
    const unsigned pair = w[1] == 2;
    uint64_t handle = 0;
    RTIndexBuffer src = {0};
    unsigned sum = 0, peak = 0;
    while (words >= 10 && p.jobs < RT_INDEX_JOBS) {
        if (w[0] != (32u | 10u << 16) || w[1] != first[1] || w[4] != first[4] ||
            !w[2] || w[2] == w[4] || w[2] == w[9] || w[4] == w[9] || w[7] ||
            !w[6] || w[6] > RT_INDEX_TRIANGLES || w[8] > UINT32_MAX || w[3] > UINT32_MAX ||
            w[5] > UINT32_MAX || w[3] % (4u >> pair) || w[5] % 4 || w[5] < p.end) break;
        unsigned n = (unsigned)w[6], units = (n + pair) >> pair;
        if (handle != w[2]) {
            handle = w[2];
            src = resolve(handle);
            if (!src.base || (src.base & 3) || src.bytes > UINT64_MAX - src.base ||
                (src.base < dst.base + dst.bytes && dst.base < src.base + src.bytes)) break;
        }
        // Match the scalar decoder's whole-word reads and padded final pair.
        uint64_t read = (w[3] + (12u >> pair) * n + 3) & ~3ull;
        uint64_t end = w[5] + 12u * units;
        if (read > src.bytes || read > UINT32_MAX || end > dst.bytes || end > UINT32_MAX) break;
        // An inclusive upper bound also handles most == 0 (no clamp).
        tiles[p.jobs++] = (RTIndexTile){src.base + w[3], (uint32_t)w[5], n, (uint32_t)w[8] - 1u, 0};
        p.end = end;
        sum += units;
        if (units > peak) peak = units;
        w += 10;
        words -= 10;
    }
    if (p.jobs < 2) return (RTIndexPlan){0};

    p.groups = p.jobs;
    // Round the mean work up to a SIMD group. A single long geometry
    // may need several rounds without widening every short one to its size.
    unsigned target = 1 + (sum - 1) / p.jobs;
    if (target < (peak + 3) / 4) target = (peak + 3) / 4;
    unsigned width = (target + 31) & ~31u;
    p.width = width > 256 ? 256 : width;
    return p;
}

#ifdef __OBJC__
static id<MTLComputePipelineState> rt_index_pipeline(id<MTLDevice> gpu, unsigned wide)
{
    static dispatch_once_t once[2];
    static id<MTLComputePipelineState> made[2];
    dispatch_once(&once[wide], ^{
        // Only the missing second triangle of this geometry is padded.
        NSString *source =
            @"#include <metal_stdlib>\n"
            @"using namespace metal;\n"
            @"struct Tile { ulong address; uint dst, count, upper, pad; };\n"
            @"kernel void rt_index_batch(device uchar *out [[buffer(1)]], constant Tile *tiles [[buffer(2)]],\n"
            @"    device atomic_uint *diag [[buffer(3)]], uint j [[threadgroup_position_in_grid]],\n"
            @"    uint t [[thread_index_in_threadgroup]], uint width [[threads_per_threadgroup]]) {\n"
            @"    Tile a = tiles[j];\n"
            @"    device packed_uint3 *dst = (device packed_uint3 *)(out + a.dst);\n"
            @"#if WIDE\n"
            @"    for (; t < a.count; t += width) {\n"
            @"        uint3 v = uint3(((const device packed_uint3 *)a.address)[t]);\n"
            @"        if (any(v > uint3(a.upper))) {\n"
            @"            atomic_fetch_add_explicit(diag+1, 1u, memory_order_relaxed); v = 0;\n"
            @"        }\n"
            @"        dst[t] = packed_uint3(v);\n"
            @"    }\n"
            @"#else\n"
            @"    for (; 2*t < a.count; t += width) {\n"
            @"        const device packed_ushort3 *src = (const device packed_ushort3 *)a.address;\n"
            @"        uint3 x = uint3(src[2*t]), y = 0;\n"
            @"        if (2*t+1 < a.count) y = uint3(src[2*t+1]);\n"
            @"        bool badX = any(x > uint3(a.upper)), badY = any(y > uint3(a.upper));\n"
            @"        if (badX || badY) {\n"
            @"            atomic_fetch_add_explicit(diag, uint(badX)+uint(badY), memory_order_relaxed);\n"
            @"            if (badX) x = 0;\n"
            @"            if (badY) y = 0;\n"
            @"        }\n"
            @"        dst[t] = packed_uint3(x.x | x.y << 16, x.z | y.x << 16, y.y | y.z << 16);\n"
            @"    }\n"
            @"#endif\n"
            @"}\n";
        NSError *error = nil;
        MTLCompileOptions *opts = [MTLCompileOptions new];
        opts.preprocessorMacros = @{@"WIDE": @(wide)};
        id<MTLLibrary> lib = [gpu newLibraryWithSource:source options:opts error:&error];
        id<MTLFunction> fn = [lib newFunctionWithName:@"rt_index_batch"];
        id<MTLComputePipelineState> p = fn ? [gpu newComputePipelineStateWithFunction:fn error:&error] : nil;
        if (p && p.threadExecutionWidth == 32 && p.maxTotalThreadsPerThreadgroup >= 256) made[wide] = p;
        else fprintf(stderr, "silica_metal: index batching unavailable: %s\n",
                     error.localizedDescription.UTF8String ?: "unsupported group size");
    });
    return made[wide];
}

#ifdef SILICA_HAVE_RT_DIAG
_Static_assert(K_RT_DECODE == 32, "RT index batch opcode");

static int rt_index_enabled(void)
{
    static int enabled;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        const char *v = getenv("SILICA_METAL_RT_INDEX_BATCH");
        enabled = rt_index_batch_requested(v) && device.hasUnifiedMemory && device.supportsRaytracing &&
            !getenv("SILICA_METAL_ENCODER_TRACE") && !getenv("SILICA_METAL_ENCODER_SPLIT") &&
            !getenv("SILICA_METAL_CAPTURE") && !getenv("MTL_CAPTURE_ENABLED");
    });
    return enabled;
}

static inline RTIndexBuffer rt_index_buffer(uint64_t handle)
{
    __unsafe_unretained id<MTLBuffer> b = OBJ(handle);
    __unsafe_unretained id<MTLHeap> heap = b.heap;
    // The bridge's automatic heap may hold several independent live buffers.
    if (heap && (heap.type != MTLHeapTypeAutomatic || b.isAliasable)) return (RTIndexBuffer){0};
    return (RTIndexBuffer){b.gpuAddress, b.length};
}

static __attribute__((noinline)) RTIndexPlan rt_index_batch(const uint64_t *w, uint64_t words,
    uint8_t *ptr, uint64_t gpu, size_t cap, size_t *used, uint64_t *table, id<MTLComputePipelineState> *pipeline,
    unsigned *blocked)
{
    RTIndexTile tiles[RT_INDEX_JOBS];
    if (!ptr || !gpu || cap > UINT64_MAX - gpu || *used > cap || cap - *used < 48)
        return (RTIndexPlan){0};
    RTIndexPlan p = rt_index_plan(w, words, rt_index_buffer(w[4]), tiles, rt_index_buffer);
    size_t bytes = p.groups * sizeof(*tiles);
    // Stay in this submission's upload buffer. Never allocate a spill for batching.
    if (!p.jobs) return p;
    // Do not rescan the suffix at every command after a failed preflight.
    if (((bytes + 15) & ~(size_t)15) > cap - *used) {
        *blocked |= 1u << w[1];
        return (RTIndexPlan){0};
    }
    id<MTLComputePipelineState> ps = rt_index_pipeline(device, (unsigned)w[1] - 2);
    if (!ps) {
        *blocked |= 1u << w[1];
        return (RTIndexPlan){0};
    }
    *table = mtl4_tlab_push(ptr, gpu, cap, used, tiles, bytes, NULL, NULL);
    *pipeline = ps;
    return p;
}
#endif
#endif
#endif
