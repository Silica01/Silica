#!/bin/sh
# Run the planner anywhere. Add --metal on a Mac to check the shader too.
set -eu
root="$(cd "$(dirname "$0")/../../.." && pwd)"
tmp="$(mktemp -d "${TMPDIR:-/tmp}/silica-index.XXXXXX")"
trap 'rm -f "$tmp/check.c" "$tmp/check.m" "$tmp/check"; rmdir "$tmp"' EXIT
cat > "$tmp/check.c" <<'C'
#include <assert.h>
#include "rt-index-batch.h"

static RTIndexBuffer buffer(uint64_t h)
{
    return (RTIndexBuffer){h << 24, 1u << 20};
}

int main(void)
{
    assert(rt_index_batch_requested(NULL));
    assert(rt_index_batch_requested("1"));
    assert(!rt_index_batch_requested("0"));
    assert(!rt_index_batch_requested(""));
    assert(!rt_index_batch_requested("10"));

    uint64_t w[65][10] = {0};
    RTIndexTile tiles[RT_INDEX_JOBS];
    RTIndexBuffer dst = buffer(3);
#define PLAN(words) rt_index_plan(&w[0][0], words, dst, tiles, buffer)
    for (unsigned pass = 2; pass <= 3; ++pass) {
        for (unsigned i = 0; i < 65; ++i) {
            w[i][0] = 32u | 10u << 16;
            w[i][1] = pass;
            w[i][2] = 1 + i % 2;
            w[i][3] = pass == 2 ? 2 : 4;
            w[i][4] = 3;
            w[i][5] = 8192 * i;
            w[i][6] = 512;
            w[i][9] = 4;
        }
        RTIndexPlan p = PLAN(650);
        assert(p.jobs == 64 && p.groups == 64);
        assert(p.width == 256); // A narrow thread still covers two triangles.
        assert(tiles[1].address == buffer(2).base + w[1][3] && tiles[1].upper == UINT32_MAX);
        assert(PLAN(29).jobs == 2 && !PLAN(19).jobs);

        // Widen the group to finish the longest geometry in at most four rounds.
        for (unsigned i = 0; i < 64; ++i) w[i][6] = 1;
        w[0][6] = 513;
        p = PLAN(640);
        assert(p.jobs == 64 && p.width == (pass == 2 ? 96 : 160));
        w[0][6] = 1024;
        w[1][5] = 12288;
        assert(PLAN(640).width == (pass == 2 ? 128 : 256));
        // The rounded mean wins when the jobs have similar sizes.
        w[0][6] = w[1][6] = pass == 2 ? 65 : 33;
        assert(PLAN(20).width == 64);
        w[2][6] = 1025;
        assert(PLAN(30).jobs == 2);

        w[0][6] = 3;
        w[1][5] = pass == 2 ? 24 : 36;
        w[1][6] = 1;
        assert(PLAN(20).end == w[1][5] + 12);
        w[1][5] -= 4;
        assert(!PLAN(20).jobs);
        w[1][5] += 4;
#define REJECT(i, value) do { uint64_t x = w[1][i]; w[1][i] = (value); \
    assert(!PLAN(30).jobs); w[1][i] = x; } while (0)
        REJECT(0, w[0][0] | 1ull << 32);
        REJECT(0, 2u | 1u << 16);
        REJECT(1, 5 - pass);
        REJECT(1, 0);
        REJECT(2, 3);
        REJECT(2, 4);
        REJECT(3, 1);
        REJECT(3, UINT64_MAX);
        REJECT(3, (1u << 20) - 4);
        REJECT(4, 2);
        REJECT(5, UINT32_MAX - 3);
        REJECT(6, 0);
        REJECT(6, 1025);
        REJECT(7, 1);
        REJECT(8, 1ull << 32);
    }
}
C
cc -std=c11 -O2 -Wall -Wextra -Werror -I"$root/tools/metal/bridge" "$tmp/check.c" -o "$tmp/check"
"$tmp/check"
echo "RT index planner checks passed"
[ "${1:-}" = --metal ] || exit 0
cat > "$tmp/check.m" <<'OBJC'
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#include <assert.h>
#include "rt-index-batch.h"

int main(void) {
    @autoreleasepool {
        id<MTLDevice> gpu = MTLCreateSystemDefaultDevice();
        id<MTLCommandQueue> queue = [gpu newCommandQueue];
        assert(queue);
        for (unsigned wide = 0; wide < 2; ++wide) {
            id<MTLComputePipelineState> ps = rt_index_pipeline(gpu, wide);
            assert(ps);
            id<MTLBuffer> src = [gpu newBufferWithLength:8192 options:MTLResourceStorageModeShared];
            id<MTLBuffer> out = [gpu newBufferWithLength:8192 options:MTLResourceStorageModeShared];
            id<MTLBuffer> diag = [gpu newBufferWithLength:8 options:MTLResourceStorageModeShared];
            unsigned stride = wide ? 4 : 2, bias = stride;
            uint8_t expected[8192];
            memset(expected, 0xa5, sizeof expected);
            memset(out.contents, 0xa5, out.length);
            memset(diag.contents, 0, 8);
            // Two odd jobs. Only the first rejects a triangle at the vertex limit.
            RTIndexTile t[] = {{src.gpuAddress + bias, 0, 513, 8, 0},
                               {src.gpuAddress + bias, 7168, 1, UINT32_MAX, 0}};
            for (unsigned i = 0; i < 513 * 3; ++i) {
                uint32_t v = i == 1 ? 9 : 1 + i % 8, at = i * stride;
                memcpy((uint8_t *)src.contents + bias + at, &v, stride);
                if (i < 3) memcpy(expected + 7168 + at, &v, stride);
                if (i < 3) v = 0;
                memcpy(expected + at, &v, stride);
            }
            if (!wide) {
                memset(expected + 513 * 6, 0, 6);
                memset(expected + 7168 + 6, 0, 6);
            }
            id<MTLCommandBuffer> cb = [queue commandBuffer];
            id<MTLComputeCommandEncoder> ce = [cb computeCommandEncoder];
            [ce setComputePipelineState:ps];
            [ce useResource:src usage:MTLResourceUsageRead];
            [ce setBuffer:out offset:0 atIndex:1];
            [ce setBytes:t length:sizeof(t) atIndex:2];
            [ce setBuffer:diag offset:0 atIndex:3];
            [ce dispatchThreadgroups:MTLSizeMake(2, 1, 1) threadsPerThreadgroup:MTLSizeMake(160, 1, 1)];
            [ce endEncoding];
            [cb commit];
            [cb waitUntilCompleted];
            assert(!cb.error && !memcmp(out.contents, expected, sizeof expected));
            uint32_t *counts = diag.contents;
            assert(counts[wide] == 1 && !counts[1 - wide]);
        }
    }
}
OBJC
clang -fobjc-arc -O2 -Wall -Wextra -Werror -I"$root/tools/metal/bridge" "$tmp/check.m" \
    -framework Foundation -framework Metal -o "$tmp/check"
"$tmp/check"
echo "RT index Metal checks passed"
