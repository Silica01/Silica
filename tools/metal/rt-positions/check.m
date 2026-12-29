// Offscreen check for the positions pool. The runner takes the shader directly from metal-bridge.sh.
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CHECK(x) do { if (!(x)) { fprintf(stderr, "positions check failed at line %d: %s\n", __LINE__, #x); exit(1); } } while (0)
static id<MTLDevice> device;
#include "positions.h"

typedef struct rt_positions_args Args;
static id<MTLCommandQueue> queue;
static id<MTLBuffer> vb, ib, tf, result, counts;
static id<MTLComputePipelineState> plain, shared, probe;

static id<MTLComputePipelineState> pipeline(NSString *source) {
    MTLCompileOptions *options = [MTLCompileOptions new];
    options.mathMode = MTLMathModeSafe;
    NSError *error = nil;
    id<MTLLibrary> lib = [device newLibraryWithSource:source options:options error:&error];
    id<MTLFunction> fn = [lib newFunctionWithName:@"rt_positions"];
    id<MTLComputePipelineState> ps = fn ? [device newComputePipelineStateWithFunction:fn error:&error] : nil;
    if (!ps) fprintf(stderr, "%s\n", error.localizedDescription.UTF8String ?: "pipeline unavailable");
    CHECK(ps && ps.threadExecutionWidth == 32 && ps.maxTotalThreadsPerThreadgroup >= 64);
    return ps;
}

static void prepare(void) {
    device = MTLCreateSystemDefaultDevice();
    CHECK(device && device.hasUnifiedMemory);
    NSString *source = [NSString stringWithUTF8String:RT_POSITIONS_SOURCE];
    plain = pipeline(source);
    NSString *on = [@"#define SHARE_VERTICES 1\n" stringByAppendingString:source];
    shared = pipeline(on); // Fail the check if this shader did not compile, even if the bridge can fall back.
    NSString *mark = @"if (hi-lo < 32u) {";
    CHECK([on containsString:mark]);
    probe = pipeline([on stringByReplacingOccurrencesOfString:mark withString:
        [mark stringByAppendingString:@" if (!lane) atomic_fetch_add_explicit(diag+7,1u,memory_order_relaxed);"]]);
    CHECK(setenv("SILICA_METAL_RT_SHARE_VERTICES", "1", 1) == 0);
    CHECK(rt_positions_pipeline());
}

static id<MTLBuffer> buffer(NSUInteger size) {
    id<MTLBuffer> b = [device newBufferWithLength:size options:MTLResourceStorageModeShared];
    CHECK(b);
    return b;
}

static void buffers(NSUInteger n) {
    queue = [device newCommandQueue];
    CHECK(queue);
    vb = buffer(16*n+256);
    ib = buffer(12*n+256);
    tf = buffer(256);
    result = buffer(36*n+512);
    counts = buffer(256);
    float matrix[] = {1,0,0,4, 0,1,0,-5, 0,0,1,6};
    memcpy(tf.contents, matrix, sizeof matrix);
}

static double run(id<MTLComputePipelineState> ps, Args a, unsigned repeats) {
    @autoreleasepool {
        id<MTLCommandBuffer> cb = [queue commandBuffer];
        id<MTLComputeCommandEncoder> enc = [cb computeCommandEncoderWithDispatchType:MTLDispatchTypeSerial];
        CHECK(enc);
        [enc setComputePipelineState:ps];
        [enc setBuffer:vb offset:0 atIndex:0];
        [enc setBuffer:ib offset:0 atIndex:1];
        [enc setBuffer:tf offset:0 atIndex:2];
        [enc setBuffer:result offset:0 atIndex:3];
        [enc setBytes:&a length:sizeof a atIndex:4];
        [enc setBuffer:counts offset:0 atIndex:5];
        for (unsigned i = 0; i < repeats; ++i) {
            [enc dispatchThreadgroups:MTLSizeMake((a.triangles+63)/64,1,1) threadsPerThreadgroup:MTLSizeMake(64,1,1)];
        }
        [enc endEncoding];
        [cb commit];
        [cb waitUntilCompleted];
        CHECK(cb.status == MTLCommandBufferStatusCompleted);
        return (cb.GPUEndTime-cb.GPUStartTime)*1e6/repeats;
    }
}

// Independent bitwise check of untransformed float3s. A partial final index word reads as zero.
static void check_float3(Args a) {
    const uint8_t *indices = ib.contents, *bytes = result.contents;
    const uint32_t *vertices = vb.contents, *words = result.contents;
    unsigned start = a.area + 36*a.first, errors = 0;
    for (unsigned j = 0; j < start; ++j) CHECK(bytes[j] == 0xa5);
    for (unsigned j = start+36*a.triangles; j < result.length; ++j) CHECK(bytes[j] == 0xa5);
    for (unsigned c = 0; c < 3*a.triangles; ++c) {
        unsigned index = c;
        if (a.index_size) {
            unsigned byte = a.ibias+c*a.index_size;
            index = 0;
            if (byte/4 < a.ilimit) memcpy(&index,indices+byte,a.index_size);
        }
        if (index >= a.vertices) index = a.vertices-1;
        unsigned first = (a.vbias+index*a.stride)/4, bad = 0;
        for (unsigned j = 0; j < 3; ++j) {
            uint32_t v = first+j < a.vlimit ? vertices[first+j] : 0;
            CHECK(words[start/4 + 3*c + j] == v);
            uint32_t magnitude = v & 0x7fffffffu;
            bad |= magnitude > 0x47c35000u && magnitude <= 0x7f800000u;
        }
        errors += bad;
    }
    CHECK(((uint32_t *)counts.contents)[5] == errors);
}

static void verify(unsigned n, unsigned k, unsigned seed) {
    Args a = {n, 3, 20, 30, seed & 1 ? 16 : 12, 128, 4*((seed>>1)%4), 0,
              seed & 2 ? 4 : 2, seed & 2 ? 4 : 2, 0, 0};
    a.vlimit = (a.vbias+(a.vertices-1)*a.stride+12)/4;
    a.ilimit = (a.ibias+3*n*a.index_size+3)/4;
    // Widths of 32 and 33, holes, clamping, zero or partial bindings, and the generic path.
    if (k == 4) a.vlimit--;
    if (k == 5) a.ilimit--; // Missing index words must read as zero.
    if (k == 6) a.vlimit = a.ilimit = 0;
    if (k == 7) a.transform = 1;
    if (k == 8) a.index_size = 0;
    if (k == 9) a.format = 27;
    const uint32_t bits[] = {0,0x80000000,0x7fc01234,0xff800000,0x7f800000,0x47c35000,0xc7c35001,1,0x3f800000};
    uint32_t *v = vb.contents;
    for (unsigned j = 0; j < vb.length/4; ++j) v[j] = bits[(j+seed)%9];
    if (k == 4) v[a.vlimit] = 0x7f800000; // Out-of-range z would also affect diagnostics.
    for (unsigned c = 0; c < 3*n; ++c) {
        uint32_t index = (k == 5 ? 0 : 40)+(c*7+seed)%32;
        if (k == 1) index = c%3 ? 32 : 0;
        if (k == 2) index = c%2 ? 65535 : 127;
        if (k == 3) index = c%3 ? 31 : 0;
        if (k == 4) index = 127;
        memcpy((uint8_t *)ib.contents+a.ibias+c*a.index_size, &index, a.index_size);
    }
    uint8_t expected[8192];
    uint32_t diag[64];
    CHECK(result.length <= sizeof expected && sizeof diag == counts.length);
    for (id<MTLComputePipelineState> ps in @[plain,shared,rt_positions_pipeline(),probe]) {
        memset(result.contents, 0xa5, result.length);
        memset(counts.contents, 0, counts.length);
        run(ps,a,1);
        if (ps == plain) {
            if (a.format == 30 && !a.transform) check_float3(a);
            memcpy(expected, result.contents, result.length);
            memcpy(diag, counts.contents, counts.length);
            if (k == 4) CHECK(((uint32_t *)result.contents)[a.area/4 + 9*a.first + 2] == 0);
        } else {
            if (ps == probe && (k == 0 || k == 2 || k == 3 || k == 5)) diag[7] = n/32;
            CHECK(!memcmp(expected,result.contents,result.length));
            CHECK(!memcmp(diag,counts.contents,counts.length));
        }
    }
}

#ifndef POSITIONS_LAB
int main(int argc, const char **argv) {
    @autoreleasepool {
        prepare();
        if (argc == 2 && !strcmp(argv[1],"prepare")) return 0;
        buffers(160);
        unsigned sizes[] = {1,31,32,33,63,64,65,95,96,127,128,129};
        for (unsigned i = 0; i < sizeof sizes/sizeof *sizes; ++i)
            for (unsigned k = 0; k < 10; ++k) verify(sizes[i], k, 241337+i+k);
        puts("PASS positions: 120 cases, full output, diagnostic counts and sharing hits");
    }
}
#endif
