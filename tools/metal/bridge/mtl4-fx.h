// Inline Metal 4 FX: `MTL4FXTemporalScaler` and `MTL4FXSpatialScaler` encoded into the Metal 4 command buffer
// itself (SILICA_MTL4_FX, on unless 0), in place of a hop to a Metal 3 command buffer synced by shared events.
//
// From the original project's mtl4-fx.h (9f4adbb), cut for this fork: upstream's frame interpolator on Metal 4 and its
// native Metal 4 presentation (present_mtl4_body, with its frame generation projection and frame pacing) are not
// taken; this fork presents and generates frames on Metal 3 as before. The temporal scaler's descriptor is this
// bridge's own (temporal_descriptor).
//
// Included by tools/macos/metal-bridge.sh between mtl4-cmd-state.h and mtl4-cmd-submit.h.

#if SILICA_HAVE_MTL4 && __has_include(<MetalFX/MTL4FXTemporalScaler.h>) && __has_include(<MetalFX/MTL4FXFrameInterpolator.h>)
#define SILICA_HAVE_MTL4FX 1
#else
#define SILICA_HAVE_MTL4FX 0
#endif

#if SILICA_HAVE_MTL4FX
#ifndef GT_MFX_TEMPORAL
#define GT_MFX_TEMPORAL 0x4F7000ull
#define GT_MFX_SPATIAL  0x4F7100ull
#define GT_MFX_FG       0x4F7200ull
#define GT_PRESENT      0x4F7300ull
#endif

static int mtl4_fx_is_ready = 0;
static __strong id mtl4_fx_compiler;

static __strong id mfx4_temporal;
static struct mfx_temporal_key mfx4_temporal_k;

static __strong id mfx4_spatial;
static struct mfx_spatial_key mfx4_spatial_k;

static __strong id fx4_scaler;
static id<MTLTexture> fx4_in, fx4_out;
static NSUInteger fx4_iw, fx4_ih, fx4_ow, fx4_oh;
static MTLPixelFormat fx4_ifmt, fx4_ofmt;
static int fx4_failed = 0;


static int mtl4_fx_enabled(void)
{
    static int on = -1;
    if (on < 0) {
        const char *e = getenv("SILICA_MTL4_FX");
        on = (e && !strcmp(e, "0")) ? 0 : 1;
    }
    return on && mtl4_fx_is_ready;
}

// SILICA_METALFX_PREMAKE on the Metal 4 path: the last run's temporal scaler made again at the start, on a thread of
// its own, from the same metalfx-temporal.key. Not while FSR 4 upscales: it takes no scaler here.
static __strong id mfx4_pre;
static struct mfx_temporal_key mfx4_pre_k;
static _Atomic int mfx4_pre_state; // 0 none, 1 being made, 2 made (or failed: mfx4_pre nil)

static void mtl4_premake_temporal(void) API_AVAILABLE(macos(26.0))
{
    const char *e = getenv("SILICA_METALFX_PREMAKE");
    if (e && !strcmp(e, "0")) return;
#ifdef SILICA_HAVE_FSR4
    if (fsr4_requested()) return;
#endif
    if (![MTLFXTemporalScalerDescriptor supportsMetal4FX:device]) return;
    NSString *path = mfx_key_path();
    NSData *d = path ? [NSData dataWithContentsOfFile:path] : nil;
    if (d.length != sizeof mfx4_pre_k) return;
    memcpy(&mfx4_pre_k, d.bytes, sizeof mfx4_pre_k);
    atomic_store(&mfx4_pre_state, 1);
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_UTILITY, 0), ^{
        u64 t = now_ns();
        @autoreleasepool {
            mfx4_pre = [temporal_descriptor(&mfx4_pre_k) newTemporalScalerWithDevice:device
                                                                            compiler:(id<MTL4Compiler>)mtl4_fx_compiler];
        }
        int made = mfx4_pre != nil;
        atomic_store(&mfx4_pre_state, 2);
        fprintf(stderr, "silica_metal: MetalFX 4 temporal scaler made ahead %lux%lu -> %lux%lu in %.0f ms (SILICA_METALFX_PREMAKE)%s\n",
                (unsigned long)mfx4_pre_k.in_w, (unsigned long)mfx4_pre_k.in_h,
                (unsigned long)mfx4_pre_k.out_w, (unsigned long)mfx4_pre_k.out_h, (now_ns() - t) / 1e6, made ? "" : ": failed");
    });
}

// The scaler made ahead if it is for `want` (waited for, at most 3 s, while still being made), else nil.
static id mtl4_take_premade(const struct mfx_temporal_key *want)
{
    if (!atomic_load(&mfx4_pre_state) || memcmp(&mfx4_pre_k, want, sizeof *want) != 0) return nil;
    for (int i = 0; i < 3000 && atomic_load(&mfx4_pre_state) == 1; i++) usleep(1000);
    if (atomic_load(&mfx4_pre_state) != 2) return nil;
    id got = mfx4_pre;
    mfx4_pre = nil;
    atomic_store(&mfx4_pre_state, 0);
    return got;
}

static void mtl4_fx_init(void)
{
    if (!device) return;
    const char *e = getenv("SILICA_MTL4_FX");
    if (e && !strcmp(e, "0")) return;
    if (@available(macOS 26.0, *)) {
        NSError *err = nil;
        MTL4CompilerDescriptor *cd = [MTL4CompilerDescriptor new];
        id<MTL4Compiler> comp = [device newCompilerWithDescriptor:cd error:&err];
        if (!comp) {
            fprintf(stderr, "silica_metal: mtl4 fx compiler creation failed: %s\n",
                    err.localizedDescription.UTF8String ?: "?");
            return;
        }
        mtl4_fx_compiler = comp;
        mtl4_fx_is_ready = 1;
        mtl4_premake_temporal();
    }
}

static id mtl4_get_temporal_scaler(
    struct mfx_temporal_key want, NSMutableArray **cb_retain, int *just_created) API_AVAILABLE(macos(26.0))
{
    if (!mtl4_fx_is_ready || !mtl4_fx_compiler) return nil;
    if (![MTLFXTemporalScalerDescriptor supportsMetal4FX:device]) return nil;
    if (mfx4_temporal && memcmp(&mfx4_temporal_k, &want, sizeof(want)) == 0) {
        if (just_created) *just_created = 0;
        return mfx4_temporal;
    }
    if (mfx4_temporal) {
        if (!*cb_retain) *cb_retain = [NSMutableArray new];
        [*cb_retain addObject:mfx4_temporal];
        mfx4_temporal = nil;
    }
    id<MTL4FXTemporalScaler> s4 = (id<MTL4FXTemporalScaler>)mtl4_take_premade(&want);
    if (s4) {
        fprintf(stderr, "silica_metal: MetalFX 4 temporal scaler taken from the one made ahead\n");
    } else {
        s4 = [temporal_descriptor(&want) newTemporalScalerWithDevice:device compiler:(id<MTL4Compiler>)mtl4_fx_compiler];
        // Kept for the next start, as take_temporal_scaler does.
        NSString *path = mfx_key_path();
        if (s4 && path) [[NSData dataWithBytes:&want length:sizeof want] writeToFile:path atomically:YES];
    }
    if (s4) {
        mfx4_temporal = s4;
        mfx4_temporal_k = want;
        if (just_created) *just_created = 1;
        fprintf(stderr, "silica_metal: MetalFX 4 temporal scaler created %lux%lu -> %lux%lu (cfmt=%lu dfmt=%lu mfmt=%lu rfmt=%lu)\n",
                (unsigned long)want.in_w, (unsigned long)want.in_h,
                (unsigned long)want.out_w, (unsigned long)want.out_h,
                (unsigned long)want.color_fmt, (unsigned long)want.depth_fmt,
                (unsigned long)want.motion_fmt, (unsigned long)want.reactive_fmt);
    } else {
        fprintf(stderr, "silica_metal: MetalFX 4 temporal scaler unsupported for %lux%lu -> %lux%lu; falling back\n",
                (unsigned long)want.in_w, (unsigned long)want.in_h,
                (unsigned long)want.out_w, (unsigned long)want.out_h);
    }
    return s4;
}

static id mtl4_get_spatial_scaler(
    struct mfx_spatial_key want, NSMutableArray **cb_retain) API_AVAILABLE(macos(26.0))
{
    if (!mtl4_fx_is_ready || !mtl4_fx_compiler) return nil;
    if (![MTLFXSpatialScalerDescriptor supportsMetal4FX:device]) return nil;
    if (mfx4_spatial && memcmp(&mfx4_spatial_k, &want, sizeof(want)) == 0) return mfx4_spatial;
    if (mfx4_spatial) {
        if (!*cb_retain) *cb_retain = [NSMutableArray new];
        [*cb_retain addObject:mfx4_spatial];
        mfx4_spatial = nil;
    }
    MTLFXSpatialScalerDescriptor *sd = [MTLFXSpatialScalerDescriptor new];
    sd.colorTextureFormat = want.color_fmt;
    sd.outputTextureFormat = MTLPixelFormatRGBA16Float;
    sd.inputWidth = want.in_w;
    sd.inputHeight = want.in_h;
    sd.outputWidth = want.out_w;
    sd.outputHeight = want.out_h;
    sd.colorProcessingMode = want.mode;
    id<MTL4FXSpatialScaler> s4 = [sd newSpatialScalerWithDevice:device compiler:(id<MTL4Compiler>)mtl4_fx_compiler];
    if (s4) {
        mfx4_spatial = s4;
        mfx4_spatial_k = want;
        fprintf(stderr, "silica_metal: MetalFX 4 spatial scaler created %lux%lu -> %lux%lu\n",
                (unsigned long)want.in_w, (unsigned long)want.in_h,
                (unsigned long)want.out_w, (unsigned long)want.out_h);
    }
    return s4;
}

static id<MTLTexture> mtl4_fx4_prepare(
    id<MTLTexture> plane, MTLPixelFormat format, NSUInteger width, NSUInteger height,
    NSMutableArray **cb_retain) API_AVAILABLE(macos(26.0))
{
    if (fx4_failed || !mtl4_fx_is_ready || !mtl4_fx_compiler || plane.width > width || plane.height > height) return nil;
    if (fx4_scaler && fx4_iw == plane.width && fx4_ih == plane.height && fx4_ow == width && fx4_oh == height
        && fx4_ifmt == plane.pixelFormat && fx4_ofmt == format)
        return fx4_out;
    if (fx4_scaler || fx4_in || fx4_out) {
        if (!*cb_retain) *cb_retain = [NSMutableArray new];
        if (fx4_scaler) [*cb_retain addObject:fx4_scaler];
        if (fx4_in) { defer_unresident(fx4_in); [*cb_retain addObject:fx4_in]; }
        if (fx4_out) { defer_unresident(fx4_out); [*cb_retain addObject:fx4_out]; }
        fx4_scaler = nil; fx4_in = nil; fx4_out = nil;
    }
    if (![MTLFXSpatialScalerDescriptor supportsMetal4FX:device]) { fx4_failed = 1; return nil; }
    MTLFXSpatialScalerDescriptor *d = [MTLFXSpatialScalerDescriptor new];
    d.inputWidth = plane.width; d.inputHeight = plane.height;
    d.outputWidth = width; d.outputHeight = height;
    d.colorTextureFormat = plane.pixelFormat; d.outputTextureFormat = format;
    d.colorProcessingMode = MTLFXSpatialScalerColorProcessingModePerceptual;
    id<MTL4FXSpatialScaler> s = [d newSpatialScalerWithDevice:device compiler:(id<MTL4Compiler>)mtl4_fx_compiler];
    if (!s) { fx4_failed = 1; return nil; }
    MTLTextureDescriptor *ti = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:plane.pixelFormat
                                                                                  width:plane.width height:plane.height mipmapped:NO];
    ti.storageMode = MTLStorageModePrivate;
    ti.hazardTrackingMode = MTLHazardTrackingModeUntracked;
    ti.usage = s.colorTextureUsage | MTLTextureUsageShaderRead;
    MTLTextureDescriptor *to = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:format
                                                                                  width:width height:height mipmapped:NO];
    to.storageMode = MTLStorageModePrivate;
    to.hazardTrackingMode = MTLHazardTrackingModeUntracked;
    to.usage = s.outputTextureUsage | MTLTextureUsageShaderRead;
    fx4_in = [device newTextureWithDescriptor:ti];
    fx4_out = [device newTextureWithDescriptor:to];
    if (!fx4_in || !fx4_out) { fx4_failed = 1; fx4_in = nil; fx4_out = nil; return nil; }
    make_resident(fx4_in);
    make_resident(fx4_out);
    fx4_scaler = s;
    fx4_iw = plane.width; fx4_ih = plane.height;
    fx4_ow = width; fx4_oh = height;
    fx4_ifmt = plane.pixelFormat; fx4_ofmt = format;
    return fx4_out;
}


#else

static int mtl4_fx_enabled(void) { return 0; }
static void mtl4_fx_init(void) {}

#endif
