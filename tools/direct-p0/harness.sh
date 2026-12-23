#!/bin/sh
# Phase 0 harness of docs/metal/DIRECT_BACKEND_PLAN.md: runs one translated compute program two ways
# on the same synthetic inputs and compares outputs and GPU time:
#   - "conv":   its container (with the root signature the Metal backend gives it, `translate`'s
#               TRANSLATE_HOST=1 output) through D3DMetal's libmetalirconverter, configured as the bridge
#               configures it (metal-bridge.sh `configure`, launcher defaults: SILICA_METAL_FAST_IR=1);
#   - "direct": the MSL that tools/direct-p0/ll2msl.py made from the same module.
# Both bind the same way (the converter's ABI: heap at buffer 0, top-level arguments at buffer 2), so
# only the code differs.
#
#   tools/direct-p0/harness.sh OUT               builds the harness (x86_64: the converter D3DMetal
#                                                ships is x86_64 only; Metal runs the same under Rosetta)
#   OUT <c.rs.dxil> <d.metal | d.rs.dxil> <slots.jsonl> <fields.jsonl> [key=value ...]
#       samplers=<jsonl> (samplers.py of the program's .host.txt; required when it samples), tg=XxY[xZ] (its
#       thread group, default 8x4), tg2=XxYxZ (the second program's, when it differs: paired waves halve
#       it), zero=UD:OFF (that raw buffer all zero), tile=WxH (pixels a tile-list entry covers, one group each; default
#       the group size), set=UD:OFF:DWORD=FLOAT (a raw-buffer dword), grid=WxH (pixels, default 1120x624), reps=N (timed rounds, default 15), batch=N (dispatches per
#       command buffer, default 8), int=N (value of integer fields, default 0), seed=N, msc=<dylib>,
#       fast=0|1 (direct MSL compiled with fast math; default 0), only=conv|direct|same (same: conv twice,
#       for determinism), flat=1 (each input texture one random colour: sampler state cannot matter),
#       flatkind=K (only textures of DXIL kind K flat), dump=PATH (outputs to PATH.conv / PATH.direct, half
#       texels in slot order), conv=<metallib> (that library in place of the converter's: a probed copy of
#       its AIR, `metal-opt -S` / `metal-as` / `metallib`).
# Inputs are synthetic: textures random halves in [0, 1), raw buffers random floats with the integer
# fields fields.py finds set to int=N, a tile list covering the grid in every typed buffer, the static samplers
# (samplers=). Outputs of a program that races (8bbcbda6's 3D
# writes) can differ between two runs of the same pipeline: check with only=same.
set -e
out="$1"
[ -n "$out" ] || { echo "usage: $0 OUTPUT" >&2; exit 2; }
/usr/bin/clang -arch x86_64 -fobjc-arc -O2 -x objective-c -o "$out" - -framework Metal -framework Foundation <<'OBJC'
#import <Metal/Metal.h>
#import <Foundation/Foundation.h>
#include <dlfcn.h>
#include <stdlib.h>

typedef struct { uint64_t va, tex, meta; } Entry;
typedef struct IRCompiler IRCompiler;
typedef struct IRObject IRObject;
typedef struct IRError IRError;
typedef struct IRMetalLibBinary IRMetalLibBinary;

static id<MTLDevice> dev;
static int family;

static NSData *convert(NSData *dxil, const char *lib)
{
    void *h = dlopen(lib, RTLD_NOW | RTLD_LOCAL);
    if (!h) { fprintf(stderr, "dlopen %s: %s\n", lib, dlerror()); exit(1); }
#define S(name) dlsym(h, name)
    IRCompiler *(*create)(void) = S("IRCompilerCreate");
    IRObject *(*from)(const uint8_t *, size_t, int) = S("IRObjectCreateFromDXIL");
    IRObject *(*link)(IRCompiler *, const char *, const IRObject *, IRError **) = S("IRCompilerAllocCompileAndLink");
    int (*stage)(const IRObject *) = S("IRObjectGetMetalIRShaderStage");
    IRMetalLibBinary *(*libc)(void) = S("IRMetalLibBinaryCreate");
    bool (*getlib)(const IRObject *, int, IRMetalLibBinary *) = S("IRObjectGetMetalLibBinary");
    size_t (*size)(const IRMetalLibBinary *) = S("IRMetalLibGetBytecodeSize");
    size_t (*bytes)(const IRMetalLibBinary *, uint8_t *) = S("IRMetalLibGetBytecode");
    uint32_t (*code)(const IRError *) = S("IRErrorGetCode");
    void (*flags)(IRCompiler *, uint64_t) = S("IRCompilerSetCompatibilityFlags");
    void (*minfam)(IRCompiler *, int) = S("IRCompilerSetMinimumGPUFamily");
    void (*yield)(IRCompiler *, bool, int, uint16_t, uint16_t) = S("_Z21IRCompilerEnableYieldP10IRCompilerb17DXIL2AIRYieldModett");
    void (*coherent)(IRCompiler *, bool) = S("_Z33IRCompilerSupportGloballyCoherentP10IRCompilerb");
    void (*fp64)(IRCompiler *, bool) = S("_Z29IRCompilerEnableFP64EmulationP10IRCompilerb");
    void (*unorm)(IRCompiler *, bool) = S("_Z27IRCompilerPatchFloatToUnormP10IRCompilerb");
    void (*payload)(IRCompiler *, bool) = S("_Z32IRCompilerEnableGOSPayloadReadWAP10IRCompilerb");
    void (*detect)(IRCompiler *, bool) = S("_Z31IRCompilerEnableShaderDetectionP10IRCompilerb");
#undef S
    IRCompiler *c = create();
    // metal-bridge.sh `configure` and `ir_compat_flags` with SILICA_METAL_FAST_IR=1 (launcher default).
    uint64_t f = 1 | 2 | 4 | 16 | 0x80 | 0x600;
    if (family < 1010) f |= 8 | 32;
    f &= ~(uint64_t)(1 | 32);
    if (flags) flags(c, f);
    if (minfam) minfam(c, family);
    if (yield) yield(c, 0, 0, 0, 0);
    if (coherent) coherent(c, 1);
    if (fp64) fp64(c, 1);
    if (unorm) unorm(c, 1);
    if (payload) payload(c, 1);
    if (detect) detect(c, family >= 1008);
    IRObject *in = from(dxil.bytes, dxil.length, 0);
    IRError *e = NULL;
    IRObject *o = link(c, NULL, in, &e);
    if (!o) { fprintf(stderr, "converter refused it (%u)\n", e ? code(e) : 0); exit(1); }
    IRMetalLibBinary *l = libc();
    getlib(o, stage(o), l);
    NSMutableData *m = [NSMutableData dataWithLength:size(l)];
    bytes(l, m.mutableBytes);
    return m;
}

static id<MTLComputePipelineState> pipeline(id<MTLLibrary> lib, NSString *name)
{
    NSError *err = nil;
    id<MTLFunction> fn = [lib newFunctionWithName:name];
    if (!fn) { fprintf(stderr, "no function %s\n", name.UTF8String); exit(1); }
    MTLComputePipelineDescriptor *d = [MTLComputePipelineDescriptor new];
    d.computeFunction = fn;
    id<MTLComputePipelineState> p = [dev newComputePipelineStateWithDescriptor:d options:0 reflection:nil error:&err];
    if (!p) { fprintf(stderr, "pipeline: %s\n", err.localizedDescription.UTF8String); exit(1); }
    return p;
}

static uint32_t rng = 12345;
static int flat, flatkind, curkind;
static uint32_t next(void) { rng ^= rng << 13; rng ^= rng >> 17; rng ^= rng << 5; return rng; }
static float unit(void) { return (next() >> 8) * (1.0f / 16777216.0f); }

static NSArray *lines(const char *path)
{
    NSString *s = [NSString stringWithContentsOfFile:@(path) encoding:NSUTF8StringEncoding error:nil];
    NSMutableArray *a = [NSMutableArray array];
    for (NSString *l in [s componentsSeparatedByString:@"\n"]) {
        if (!l.length) continue;
        [a addObject:[NSJSONSerialization JSONObjectWithData:[l dataUsingEncoding:NSUTF8StringEncoding] options:0 error:nil]];
    }
    return a;
}

static id<MTLTexture> texture(MTLTextureType type, MTLPixelFormat fmt, int w, int h, int d, bool write)
{
    MTLTextureDescriptor *t = [MTLTextureDescriptor new];
    t.textureType = type;
    t.pixelFormat = fmt;
    t.width = w; t.height = h;
    if (type == MTLTextureType3D) t.depth = d;
    if (type == MTLTextureType2DArray) t.arrayLength = d;
    t.usage = MTLTextureUsageShaderRead | (write ? MTLTextureUsageShaderWrite : 0);
    t.storageMode = MTLStorageModeShared;
    if (fmt == MTLPixelFormatDepth32Float) t.storageMode = MTLStorageModePrivate;
    id<MTLTexture> x = [dev newTextureWithDescriptor:t];
    if (fmt == MTLPixelFormatDepth32Float) return x;
    // Random half texels in [0, 1).
    size_t texels = (size_t)w * h * (type == MTLTextureType3D || type == MTLTextureType2DArray ? d : 1);
    __fp16 *buf = malloc(texels * 8);
    float c[4] = {unit(), unit(), unit(), unit()};
    for (size_t i = 0; i < texels * 4; i++) buf[i] = (__fp16)(flat || curkind == flatkind ? c[i % 4] : unit());
    int slices = type == MTLTextureType2DArray ? d : 1;
    int depth = type == MTLTextureType3D ? d : 1;
    for (int s = 0; s < slices; s++)
        [x replaceRegion:MTLRegionMake3D(0, 0, 0, w, h, depth) mipmapLevel:0 slice:s withBytes:buf + (size_t)s * w * h * 4
             bytesPerRow:w * 8 bytesPerImage:(size_t)w * h * 8];
    free(buf);
    return x;
}

int main(int argc, char **argv)
{
    @autoreleasepool {
        if (argc < 5) { fprintf(stderr, "usage: harness c.rs.dxil d.metal slots.jsonl fields.jsonl [key=value]\n"); return 2; }
        int gw = 1120, gh = 624, reps = 15, batch = 8, intval = 0, fast = 0, tx = 8, ty = 4, tz = 1, kx = 0, ky = 0, tx2 = 0, ty2 = 0, tz2 = 0;
        const char *msc = NULL, *only = "", *samplers_path = NULL;
        for (int i = 5; i < argc; i++) {
            if (!strncmp(argv[i], "grid=", 5)) sscanf(argv[i] + 5, "%dx%d", &gw, &gh);
            else if (!strncmp(argv[i], "reps=", 5)) reps = atoi(argv[i] + 5);
            else if (!strncmp(argv[i], "batch=", 6)) batch = atoi(argv[i] + 6);
            else if (!strncmp(argv[i], "int=", 4)) intval = atoi(argv[i] + 4);
            else if (!strncmp(argv[i], "seed=", 5)) rng = (uint32_t)atoi(argv[i] + 5) | 1;
            else if (!strncmp(argv[i], "msc=", 4)) msc = argv[i] + 4;
            else if (!strncmp(argv[i], "fast=", 5)) fast = atoi(argv[i] + 5);
            else if (!strncmp(argv[i], "only=", 5)) only = argv[i] + 5;
            else if (!strncmp(argv[i], "flat=", 5)) flat = atoi(argv[i] + 5);
            else if (!strncmp(argv[i], "flatkind=", 9)) flatkind = atoi(argv[i] + 9);
            else if (!strncmp(argv[i], "samplers=", 9)) samplers_path = argv[i] + 9;
            else if (!strncmp(argv[i], "tg=", 3)) sscanf(argv[i] + 3, "%dx%dx%d", &tx, &ty, &tz);
            else if (!strncmp(argv[i], "tg2=", 4)) sscanf(argv[i] + 4, "%dx%dx%d", &tx2, &ty2, &tz2);
            else if (!strncmp(argv[i], "tile=", 5)) sscanf(argv[i] + 5, "%dx%d", &kx, &ky);
        }
        if (!kx) { kx = tx; ky = ty; }  // a tile is one thread group unless tile= says otherwise
        dev = MTLCreateSystemDefaultDevice();
        for (family = 1010; family > 1001 && ![dev supportsFamily:(MTLGPUFamily)family]; family--) {}
        printf("device %s, family %d\n", dev.name.UTF8String, family);
        if (!msc) {
            static char p[1024];
            snprintf(p, sizeof p, "%s/Developer/Silica/target/wine-cx/lib/external/D3DMetal.framework/Versions/A/Resources/libmetalirconverter.dylib", getenv("HOME"));
            msc = p;
        }

        // Both programs.
        NSError *err = nil;
        // conv=<metallib>: that library in place of the converter's output (a probed copy of its AIR).
        const char *convlib_path = NULL;
        for (int i = 5; i < argc; i++)
            if (!strncmp(argv[i], "conv=", 5)) convlib_path = argv[i] + 5;
        NSData *ml = convlib_path ? [NSData dataWithContentsOfFile:@(convlib_path)] : convert([NSData dataWithContentsOfFile:@(argv[1])], msc);
        if (!convlib_path) [ml writeToFile:[@(argv[2]) stringByAppendingString:@".conv.metallib"] atomically:NO];
        dispatch_data_t dd = dispatch_data_create(ml.bytes, ml.length, NULL, DISPATCH_DATA_DESTRUCTOR_DEFAULT);
        id<MTLLibrary> convlib = [dev newLibraryWithData:dd error:&err];
        if (!convlib) { fprintf(stderr, "conv library: %s\n", err.localizedDescription.UTF8String); return 1; }
        // A second container (.dxil) in place of MSL: both through the converter (a translator change A/B).
        bool two = [@(argv[2]) hasSuffix:@".dxil"];
        NSString *entry2 = two ? @"main" : @"main0";
        NSDate *t0 = [NSDate date];
        id<MTLLibrary> dirlib;
        if (two) {
            NSData *ml2 = convert([NSData dataWithContentsOfFile:@(argv[2])], msc);
            dispatch_data_t d2 = dispatch_data_create(ml2.bytes, ml2.length, NULL, DISPATCH_DATA_DESTRUCTOR_DEFAULT);
            dirlib = [dev newLibraryWithData:d2 error:&err];
        } else {
            NSString *src = [NSString stringWithContentsOfFile:@(argv[2]) encoding:NSUTF8StringEncoding error:nil];
            MTLCompileOptions *co = [MTLCompileOptions new];
            co.mathMode = fast ? MTLMathModeFast : MTLMathModeSafe;
            co.languageVersion = MTLLanguageVersion3_2;
            dirlib = [dev newLibraryWithSource:src options:co error:&err];
        }
        if (!dirlib) { fprintf(stderr, "direct library: %s\n", err.localizedDescription.UTF8String); return 1; }
        printf("libraries made\n"); fflush(stdout);
        id<MTLComputePipelineState> pc = pipeline(convlib, @"main");
        printf("conv pipeline made\n"); fflush(stdout);
        id<MTLComputePipelineState> pd = pipeline(dirlib, entry2);
        printf("MSL compile + pipeline %.2f s\n", -t0.timeIntervalSinceNow);

        // Inputs: each user-data dword the program takes a descriptor table from puts it at the next 256 heap slots.
        NSArray *slotlist = lines(argv[3]);
        uint32_t ud[8] = {0};
        int tables = 0;
        {
            int seen[8] = {0};
            for (NSDictionary *s in slotlist) {
                int u = [s[@"ud"] intValue];
                if (u < 8 && !seen[u]) { seen[u] = 1; ud[u] = (uint32_t)tables++ * 256 * 32; }
            }
        }
        // The whole heap (indices are clamped below 2^21): slots a program computes from data get a default
        // entry, a random 2D texture and a 1 MiB buffer of random floats.
        const int HEAP = 1 << 21;
        id<MTLBuffer> heap = [dev newBufferWithLength:HEAP * sizeof(Entry) options:MTLResourceStorageModeShared];
        id<MTLBuffer> strides = [dev newBufferWithLength:HEAP * 4 options:MTLResourceStorageModeShared];
        Entry *e = heap.contents;
        id<MTLTexture> deftex = texture(MTLTextureType2D, MTLPixelFormatRGBA16Float, 256, 256, 1, false);
        id<MTLBuffer> defbuf = [dev newBufferWithLength:1 << 20 options:MTLResourceStorageModeShared];
        for (size_t i = 0; i < (1 << 18); i++) ((float *)defbuf.contents)[i] = unit();
        for (int i = 0; i < HEAP; i++) e[i] = (Entry){defbuf.gpuAddress, deftex.gpuResourceID._impl, 1 << 20};
        NSMutableArray *keep = [NSMutableArray arrayWithObjects:deftex, defbuf, nil];
        NSMutableArray<id<MTLTexture>> *outs = [NSMutableArray array];
        NSMutableArray<id<MTLBuffer>> *outbufs = [NSMutableArray array];
        NSMutableArray *outinit = [NSMutableArray array];  // writable typed buffers: start as a tile list
        NSArray *fields = lines(argv[4]);
        for (NSDictionary *s in slotlist) {
            int udw = [s[@"ud"] intValue], off = [s[@"off"] intValue], kind = [s[@"kind"] intValue];
            int slot = (ud[udw] + off) >> 5;
            Entry *x = &e[slot];
            if (kind == 11 || kind == 12) {  // raw and structured buffers
                const size_t bytes = 1 << 20;
                id<MTLBuffer> b = [dev newBufferWithLength:bytes options:MTLResourceStorageModeShared];
                float *f = b.contents;
                for (size_t i = 0; i < bytes / 4; i++) f[i] = unit();
                for (NSDictionary *fd in fields)
                    if ([fd[@"ud"] intValue] == udw && [fd[@"off"] intValue] == off && [fd[@"int"] boolValue])
                        ((uint32_t *)f)[[fd[@"dword"] intValue]] = (uint32_t)intval;
                // set=UD:OFF:DWORD=FLOAT, as often as needed: a constant the synthetic data must not leave random
                // (a size a bounds check compares with).
                for (int i = 5; i < argc; i++) {
                    int zu, zo;
                    if (sscanf(argv[i], "zero=%d:%d", &zu, &zo) == 2 && zu == udw && zo == off) memset(f, 0, bytes);
                }
                for (int i = 5; i < argc; i++) {
                    int su, so, sd;
                    float sv;
                    if (sscanf(argv[i], "set=%d:%d:%d=%f", &su, &so, &sd, &sv) == 4 && su == udw && so == off) f[sd] = sv;
                }
                x->va = b.gpuAddress;
                x->meta = bytes & 0xffffffff;
                [keep addObject:b];
            } else if (kind == 0x100B || kind == 0x100C) {
                // A writable raw or structured buffer: an output, zero at the start of each run.
                const size_t bytes = 4 << 20;
                id<MTLBuffer> b = [dev newBufferWithLength:bytes options:MTLResourceStorageModeShared];
                x->va = b.gpuAddress;
                x->meta = bytes & 0xffffffff;
                [outbufs addObject:b];
            } else if (kind == 0x100A) {
                // A writable typed buffer (integer view, as the program's stride entry says): an output, compared
                // after the textures.
                const int n = 1 << 20;
                id<MTLBuffer> b = [dev newBufferWithLength:(size_t)n * 16 options:MTLResourceStorageModeShared];
                MTLTextureDescriptor *td = [MTLTextureDescriptor textureBufferDescriptorWithPixelFormat:MTLPixelFormatRGBA32Uint
                    width:n resourceOptions:MTLResourceStorageModeShared usage:MTLTextureUsageShaderRead | MTLTextureUsageShaderWrite];
                id<MTLTexture> t = [b newTextureWithDescriptor:td offset:0 bytesPerRow:(size_t)n * 16];
                x->va = b.gpuAddress;
                x->tex = t.gpuResourceID._impl;
                x->meta = ((uint64_t)n * 16 & 0xffffffff) | (uint64_t)1 << 63;
                ((uint32_t *)strides.contents)[slot] = 16u | 1u << 31;
                [outbufs addObject:b];
                [keep addObject:t];
                [outinit addObject:@[b, @(gw / kx), @(gh / ky)]];
            } else if (kind == 10) {
                // The tile list: tile i of the grid (x | y << 8), kx x ky pixels each, as integers.
                int tw = gw / kx, th = gh / ky, n = tw * th;
                id<MTLBuffer> b = [dev newBufferWithLength:(size_t)n * 16 options:MTLResourceStorageModeShared];
                uint32_t *u = b.contents;
                for (int i = 0; i < n; i++) u[i * 4] = (uint32_t)(i % tw) | (uint32_t)(i / tw) << 8;
                MTLTextureDescriptor *td = [MTLTextureDescriptor textureBufferDescriptorWithPixelFormat:MTLPixelFormatRGBA32Uint
                                                                                                 width:n resourceOptions:MTLResourceStorageModeShared usage:MTLTextureUsageShaderRead];
                id<MTLTexture> t = [b newTextureWithDescriptor:td offset:0 bytesPerRow:(size_t)n * 16];
                x->va = b.gpuAddress;
                x->tex = t.gpuResourceID._impl;
                x->meta = ((uint64_t)n * 16 & 0xffffffff) | (uint64_t)1 << 63;
                ((uint32_t *)strides.contents)[slot] = 16u | 1u << 31;  // VIEW_INTEGER
                [keep addObject:b];
                [keep addObject:t];
            } else {
                id<MTLTexture> t;
                bool cmp = [s[@"cmp"] boolValue];
                curkind = kind;
                switch (kind) {
                case 1: t = texture(MTLTextureType2D, MTLPixelFormatRGBA16Float, 256, 1, 1, false); break;  // 1D: one row, as the converter reads it
                case 2: t = cmp ? texture(MTLTextureType2D, MTLPixelFormatDepth32Float, 2048, 2048, 1, false)
                                : texture(MTLTextureType2D, MTLPixelFormatRGBA16Float, gw, gh, 1, false); break;
                case 4: t = texture(MTLTextureType3D, MTLPixelFormatRGBA16Float, 64, 64, 64, false); break;
                case 7: t = texture(MTLTextureType2DArray, MTLPixelFormatRGBA16Float, 512, 512, 4, false); break;
                case 0x1002: t = texture(MTLTextureType2D, MTLPixelFormatRGBA16Float, gw, gh, 1, true); [outs addObject:t]; break;
                case 0x1004: t = texture(MTLTextureType3D, MTLPixelFormatRGBA16Float, 64, 64, 64, true); [outs addObject:t]; break;
                default: fprintf(stderr, "kind %d\n", kind); return 1;
                }
                x->tex = t.gpuResourceID._impl;
                [keep addObject:t];
            }
        }
        // The top-level argument buffer: root constants (8 dwords), the view-stride table's address, the static
        // samplers' table's address. The samplers as the bridge makes them (samplers.py from translate's .host.txt).
        NSArray *smps = samplers_path ? lines(samplers_path) : @[];
        id<MTLBuffer> stable = [dev newBufferWithLength:(smps.count + 1) * sizeof(Entry) options:MTLResourceStorageModeShared];
        NSMutableArray *sstates = [NSMutableArray array];
        for (NSUInteger i = 0; i < smps.count; i++) {
            NSDictionary *m = smps[i];
            MTLSamplerDescriptor *d = [MTLSamplerDescriptor new];
            d.minFilter = [m[@"min"] intValue]; d.magFilter = [m[@"mag"] intValue]; d.mipFilter = [m[@"mip"] intValue];
            d.sAddressMode = [m[@"s"] intValue]; d.tAddressMode = [m[@"t"] intValue]; d.rAddressMode = [m[@"r"] intValue];
            d.compareFunction = [m[@"compare"] intValue];
            d.maxAnisotropy = [m[@"aniso"] intValue];
            d.lodMinClamp = [m[@"lod_min"] floatValue]; d.lodMaxClamp = [m[@"lod_max"] floatValue];
            d.borderColor = [m[@"border"] intValue];
            d.supportArgumentBuffers = YES;
            id<MTLSamplerState> st = [dev newSamplerStateWithDescriptor:d];
            [sstates addObject:st];
            ((Entry *)stable.contents)[i] = (Entry){st.gpuResourceID._impl, 0, 0};
        }
        id<MTLBuffer> tlab = [dev newBufferWithLength:64 options:MTLResourceStorageModeShared];
        memcpy(tlab.contents, ud, 32);
        *(uint64_t *)((char *)tlab.contents + 32) = strides.gpuAddress;
        *(uint64_t *)((char *)tlab.contents + 40) = stable.gpuAddress;
        [keep addObject:stable];
        id<MTLBuffer> samplers = [dev newBufferWithLength:64 options:MTLResourceStorageModeShared];

        id<MTLCommandQueue> q = [dev newCommandQueue];
        NSUInteger groups = (NSUInteger)(gw / kx) * (gh / ky);  // one group a tile
        void (^encode)(id<MTLCommandBuffer>, id<MTLComputePipelineState>, int) = ^(id<MTLCommandBuffer> cb, id<MTLComputePipelineState> p, int n) {
            id<MTLComputeCommandEncoder> enc = [cb computeCommandEncoder];
            [enc setComputePipelineState:p];
            [enc setBuffer:heap offset:0 atIndex:0];
            [enc setBuffer:samplers offset:0 atIndex:1];
            [enc setBuffer:tlab offset:0 atIndex:2];
            for (id r in keep) {
                if ([r conformsToProtocol:@protocol(MTLBuffer)]) [enc useResource:r usage:MTLResourceUsageRead];
                else [enc useResource:r usage:MTLResourceUsageRead];
            }
            [enc useResource:strides usage:MTLResourceUsageRead];
            for (id<MTLBuffer> b in outbufs) [enc useResource:b usage:MTLResourceUsageRead | MTLResourceUsageWrite];
            for (id<MTLTexture> t in outs) [enc useResource:t usage:MTLResourceUsageRead | MTLResourceUsageWrite];
            for (int i = 0; i < n; i++) [enc dispatchThreadgroups:MTLSizeMake(groups, 1, 1) threadsPerThreadgroup:(p == pd && tx2 ? MTLSizeMake(tx2, ty2 ? ty2 : 1, tz2 ? tz2 : 1) : MTLSizeMake(tx, ty, tz))];
            [enc endEncoding];
        };
        // Outputs of one run, every RW texture's bytes.
        NSData *(^snapshot)(id<MTLComputePipelineState>) = ^NSData *(id<MTLComputePipelineState> p) {
            NSMutableData *all = [NSMutableData data];
            for (id<MTLTexture> t in outs) {
                size_t n = t.width * t.height * t.depth * 8;
                void *z = calloc(1, n);
                [t replaceRegion:MTLRegionMake3D(0, 0, 0, t.width, t.height, t.depth) mipmapLevel:0 slice:0 withBytes:z
                     bytesPerRow:t.width * 8 bytesPerImage:t.width * t.height * 8];
                free(z);
            }
            for (id<MTLBuffer> b in outbufs) memset(b.contents, 0, b.length);
            for (NSArray *oi in outinit) {
                id<MTLBuffer> b = oi[0];
                int tw = [oi[1] intValue], th = [oi[2] intValue];
                memset(b.contents, 0, b.length);
                uint32_t *u = b.contents;
                for (int i = 0; i < tw * th; i++) u[i * 4] = (uint32_t)(i % tw) | (uint32_t)(i / tw) << 8;
            }
            id<MTLCommandBuffer> cb = [q commandBuffer];
            encode(cb, p, 1);
            [cb commit];
            [cb waitUntilCompleted];
            if (cb.error) { fprintf(stderr, "GPU error: %s\n", cb.error.localizedDescription.UTF8String); exit(1); }
            for (id<MTLTexture> t in outs) {
                size_t n = t.width * t.height * t.depth * 8;
                void *buf = malloc(n);
                [t getBytes:buf bytesPerRow:t.width * 8 bytesPerImage:t.width * t.height * 8
                 fromRegion:MTLRegionMake3D(0, 0, 0, t.width, t.height, t.depth) mipmapLevel:0 slice:0];
                [all appendBytes:buf length:n];
                free(buf);
            }
            for (id<MTLBuffer> b in outbufs) [all appendBytes:b.contents length:b.length];
            return all;
        };
        NSData *a = snapshot(pc), *b = snapshot(!strcmp(only, "same") ? pc : pd);
        for (int i = 5; i < argc; i++)
            if (!strncmp(argv[i], "dump=", 5)) {
                [a writeToFile:[NSString stringWithFormat:@"%s.conv", argv[i] + 5] atomically:NO];
                [b writeToFile:[NSString stringWithFormat:@"%s.direct", argv[i] + 5] atomically:NO];
            }
        const uint16_t *ha = a.bytes, *hb = b.bytes;
        size_t n = a.length / 2, diff = 0, nonzero = 0, maxulp = 0;
        for (size_t i = 0; i < n; i++) {
            if (ha[i]) nonzero++;
            if (ha[i] != hb[i]) {
                diff++;
                size_t u = ha[i] > hb[i] ? ha[i] - hb[i] : hb[i] - ha[i];
                if (u > maxulp) maxulp = u;
            }
        }
        printf("outputs: %zu halfs, %zu non-zero in conv, %zu differ (max %zu ulp)\n", n, nonzero, diff, maxulp);
        {
            size_t at = 0;
            for (id<MTLTexture> t in outs) {
                size_t m = t.width * t.height * t.depth * 4, dd = 0, nz = 0, h[4] = {0, 0, 0, 0};
                for (size_t i = 0; i < m; i++) {
                    nz += ha[at + i] != 0;
                    if (ha[at + i] == hb[at + i]) continue;
                    dd++;
                    int u = abs((int)ha[at + i] - (int)hb[at + i]);
                    h[u <= 1 ? 0 : u <= 4 ? 1 : u <= 64 ? 2 : 3]++;
                }
                printf("  texture %zu (%lux%lux%lu): %zu of %zu differ (1 ulp %zu, 2-4 %zu, 5-64 %zu, more %zu), %zu non-zero\n",
                       [outs indexOfObject:t], (unsigned long)t.width, (unsigned long)t.height, (unsigned long)t.depth, dd, m,
                       h[0], h[1], h[2], h[3], nz);
                at += m;
            }
        }
        if (diff) {
            size_t shown = 0, at = 0;
            for (id<MTLTexture> t in outs) {
                size_t m = t.width * t.height * t.depth * 4;
                for (size_t i = 0; i < m && shown < 6; i++)
                    if (ha[at + i] != hb[at + i]) {
                        printf("  texture %zu texel %zu ch %zu: conv %.6g direct %.6g\n", [outs indexOfObject:t], i / 4, i % 4,
                               (float)((__fp16 *)ha)[at + i], (float)((__fp16 *)hb)[at + i]);
                        shown++;
                    }
                at += m;
            }
        }

        // Timing: alternate, `batch` dispatches per command buffer, GPU start to end.
        NSMutableArray *tc = [NSMutableArray array], *tdl = [NSMutableArray array];
        for (int r = 0; r < reps + 2; r++) {
            for (int k = 0; k < 2; k++) {
                if ((k == 0 && !strcmp(only, "direct")) || (k == 1 && !strcmp(only, "conv"))) continue;
                id<MTLCommandBuffer> cb = [q commandBuffer];
                encode(cb, k ? pd : pc, batch);
                [cb commit];
                [cb waitUntilCompleted];
                double ms = (cb.GPUEndTime - cb.GPUStartTime) * 1000.0 / batch;
                if (r >= 2) [(k ? tdl : tc) addObject:@(ms)];
            }
        }
        NSArray *sc = [tc sortedArrayUsingSelector:@selector(compare:)], *sd = [tdl sortedArrayUsingSelector:@selector(compare:)];
        double mc = sc.count ? [sc[sc.count / 2] doubleValue] : 0, md = sd.count ? [sd[sd.count / 2] doubleValue] : 0;
        printf("GPU ms per dispatch (median of %d): conv %.3f  direct %.3f  (direct/conv %.3f, %+.1f %%)\n", reps, mc, md,
               mc ? md / mc : 0, mc ? (mc - md) / mc * 100 : 0);
        printf("registers: conv maxThreads %lu, direct maxThreads %lu\n", (unsigned long)pc.maxTotalThreadsPerThreadgroup,
               (unsigned long)pd.maxTotalThreadsPerThreadgroup);
    }
    return 0;
}
OBJC
