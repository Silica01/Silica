// SILICA_MTL4_PRESENT=1 (with the Metal 4 command path): the frame between, its corrections and both pictures shown
// are made on the Metal 4 queue itself. Otherwise they go on a Metal 3 queue, the two queues waiting for each other
// by an event at each frame's end.
//
// Two orders, by fences. `mtl4_fence` is the title's: only the copies of its output and its overlay are in it, so the
// next frame waits for them and for nothing after them. `p4_fence` is this file's: the copies, the interpolator, the
// corrections and the drawable passes, one after the other; the next present's copies wait for its end, before they
// write what those read. The depth and motion copies are written by the title's own submissions, ahead of the next
// present's copies: there are two of each, taken in turn, so the interpolator never reads one being written.
//
// SILICA_MTL4_PRESENT_QUEUE=1: only the copies are made on the title's queue, all that follows them on a queue of its
// own (`p4_own`). The GPU has three places for a queue's compute encoders and fills them in turn, so on one queue every
// third encoder of the next frame stood behind the interpolator, and by the fences all after that one with it. In
// place of `p4_fence` two events order the queues: `p4_copied` (the copies are done) and `p4_shown` (what read them
// is). Only the processor waits for them, never a queue: `p4_own` used to wait on the GPU for the copies, and on 26 Dec
// that wait held up the title's work ahead of them, so both stood until macOS gave the wait up after four seconds. A
// thread now sends the rest to `p4_own` once it has heard of the copies, 0.1 ms after them. A signal can get lost: the
// processor gives it as well, when Metal reports the work ahead of it done.
//
// SILICA_METALFX_FG_FRAMES=2: two frames between every two real ones, where Silica's own programs make them (fg-own.h) and
// the present thread waits for the drawables (present-late.h). The layer has three drawables: the thread shows the two
// between, and gets the one for the real picture once the first of them is on the display. Their times follow the
// display's refreshes, p4_pace. SILICA_METALFX_FG_TIMES=1 logs when the pictures were shown.
//
// Included after mtl4-fx.h; `present` calls `mtl4_present` under submit_lock.

#if SILICA_HAVE_MTL4 && SILICA_HAVE_MTL4FX
#include "fg-own.h"

enum { P4_RING = 6, P4_BYTES = 4096 };
static __strong id p4_queue; // the queue `p4_fence` and the layer's residency set belong to
static id<MTLFence> p4_fence;
static int p4_fence_armed;
enum { P4_BUFFERS = 4 }; // the frame between, the pictures shown, the copies (with a queue of its own), the real one after two between
static __strong id p4_alloc[P4_RING][P4_BUFFERS], p4_cb[P4_RING][P4_BUFFERS];
static __strong id p4_own;
static id<MTLSharedEvent> p4_copied, p4_shown;
static u64 p4_turn; // the last present on `p4_own`, the value both events are given
static dispatch_semaphore_t p4_sem[P4_RING];
static id<MTLBuffer> p4_buf[P4_RING];
static u64 p4_next;
static __strong id p4_at_c, p4_at_v, p4_at_f;
static id<MTLTexture> p4_depth, p4_motion; // the pair the title does not write at the moment
static id<MTLTexture> p4_sun; // SILICA_SUN_MASK: the same of its mask
static u64 p4_sw, p4_sh, p4_sfmt, p4_susage;
static id<MTLTexture> p4_wire; // SILICA_WIRE_OVERLAY: the same of its wires
static u64 p4_ww, p4_wh, p4_wfmt, p4_wusage;
static u64 p4_dw, p4_dh, p4_dfmt, p4_dusage, p4_mw, p4_mh, p4_mfmt, p4_musage;

static int mtl4_present_on(void)
{
    static int asked = -1, said;
    if (asked < 0) {
        const char *e = getenv("SILICA_MTL4_PRESENT");
        asked = e && !strcmp(e, "1");
    }
    if (!asked || !mtl4_cmd_is_active || !mtl4_fx_is_ready) return 0;
    if (!said) {
        said = 1;
        fprintf(stderr, "silica_metal: SILICA_MTL4_PRESENT=1: the frame between and the pictures shown are made on the Metal 4 queue\n");
    }
    return 1;
}

static int p4_apart(void)
{
    static int asked = -1;
    if (asked < 0) {
        const char *e = getenv("SILICA_MTL4_PRESENT_QUEUE");
        asked = e && !strcmp(e, "1");
    }
    return asked;
}
static id<MTLTexture> fg_interp_out2; // the second of two between
static u64 fg_out2_w, fg_out2_h, fg_out2_fmt, fg_out2_usage;
static int fg_waited; // frames made alone while two were asked for
static int fg_frames(void)
{
    static int n;
    if (!n) {
        const char *e = getenv("SILICA_METALFX_FG_FRAMES");
        n = e && !strcmp(e, "2") ? 2 : 1;
    }
    return n;
}

// Two frames between: how many refreshes each of them stays on the display, and what time of the way from one real frame
// to the next each shows. A display shows a picture for whole refreshes: at 27 fps and 120 Hz a real frame lasts 4.4 of
// them. The last real one keeps what the two leave over, so what varies in the title's frame time falls there and the
// display does not get behind. 0: under three refreshes a frame, there is no room for two.
struct p4_pace { int stay[2]; float t[2]; double refresh; };
static int p4_pace(double frame_s, int hz, struct p4_pace *p)
{
    if (hz < 24) return 0;
    double lasts = frame_s * hz;
    int n = (int)(lasts + 0.2);
    if (n < 3) return 0;
    p->stay[0] = (n + 1) / 3;
    p->stay[1] = (2 * n + 1) / 3 - p->stay[0];
    p->refresh = 1.0 / hz;
    if (lasts < n) lasts = n;
    p->t[0] = (float)((lasts - p->stay[0] - p->stay[1]) / lasts);
    p->t[1] = (float)((lasts - p->stay[1]) / lasts);
    return 1;
}
// A quarter of a refresh less than the picture shall stay: the next one is then due at the refresh meant.
static double p4_stay(const struct p4_pace *p, int which) { return (p->stay[which] - 0.25) * p->refresh; }

// SILICA_METALFX_FG_TIMES=1: how long the pictures of each kind stayed on the display, every 300 real ones. `kind` 0 the
// real one, 1 and 2 those between.
static void p4_time(id<CAMetalDrawable> d, int kind)
{
    static int on = -1;
    if (on < 0) {
        const char *e = getenv("SILICA_METALFX_FG_TIMES");
        on = e && !strcmp(e, "1");
    }
    if (!on || !d) return;
    [d addPresentedHandler:^(id<MTLDrawable> shown) {
        static os_unfair_lock lock = OS_UNFAIR_LOCK_INIT;
        static double last, sum[3], square[3];
        static int before = -1, count[3], real, never;
        double at = shown.presentedTime;
        os_unfair_lock_lock(&lock);
        if (at <= 0) never++;
        else {
            double ms = (at - last) * 1e3;
            if (before >= 0 && ms >= 0 && ms < 200) { sum[before] += ms; square[before] += ms * ms; count[before]++; }
            last = at;
            before = kind;
        }
        if (!kind && ++real == 300) {
            double mean[3], off[3];
            for (int i = 0; i < 3; i++) {
                mean[i] = count[i] ? sum[i] / count[i] : 0;
                off[i] = count[i] ? sqrt(fmax(square[i] / count[i] - mean[i] * mean[i], 0)) : 0;
            }
            fprintf(stderr, "silica_metal: shown for ms (spread): real %.2f (%.2f) x%d, first between %.2f (%.2f) x%d, second %.2f (%.2f) x%d; %d never shown; display %d Hz\n",
                    mean[0], off[0], count[0], mean[1], off[1], count[1], mean[2], off[2], count[2], never, atomic_load(&screen_hz));
            memset(sum, 0, sizeof sum); memset(square, 0, sizeof square); memset(count, 0, sizeof count);
            real = never = 0;
        }
        os_unfair_lock_unlock(&lock);
    }];
}
// Events only go up: a value given late takes nothing back.
static void p4_give(id<MTLSharedEvent> ev, u64 value)
{
    if (ev && ev.signaledValue < value) ev.signaledValue = value;
}
// 0: the signal did not come within SILICA_MTL4_WAIT_SECS, the GPU was given up, or the title's queue is no longer the
// one of `gen`: work left on that may never end, and the drawables held for it are the ones the next present asks for.
static int p4_wait(id<MTLSharedEvent> ev, u64 value, uint32_t gen)
{
    for (int ms = 0; ms < mtl4_wait_secs() * 1000; ms += 100) {
        if ([ev waitUntilSignaledValue:value timeoutMS:100]) return 1;
        if (atomic_load(&mtl4_gpu_halted) || atomic_load(&mtl4_queue_gen) != gen) return 0;
    }
    return 0;
}

// The thread that sends `p4_own` its work: one block a present, in their order. It ranks with the submit thread, above
// the title's own: with the processor busy, a feedback handler or an event listener heard of the copies up to 18 ms late,
// this thread after 0.1 ms.
static dispatch_semaphore_t p4_rest_left;
static os_unfair_lock p4_rest_lock = OS_UNFAIR_LOCK_INIT;
static NSMutableArray<dispatch_block_t> *p4_rest;
static void *p4_rest_worker(void *unused)
{
    (void)unused;
    pthread_setname_np("silica-present");
    thread_precedence_policy_data_t rank = { 31 };
    thread_policy_set(pthread_mach_thread_np(pthread_self()), THREAD_PRECEDENCE_POLICY, (thread_policy_t)&rank, THREAD_PRECEDENCE_POLICY_COUNT);
    for (;;) @autoreleasepool {
        dispatch_semaphore_wait(p4_rest_left, DISPATCH_TIME_FOREVER);
        os_unfair_lock_lock(&p4_rest_lock);
        dispatch_block_t send = p4_rest.firstObject;
        if (send) [p4_rest removeObjectAtIndex:0];
        os_unfair_lock_unlock(&p4_rest_lock);
        if (send) send();
    }
    return NULL;
}
static int p4_rest_ready(void)
{
    static int made; // 1 the thread runs, -1 failed
    if (!made) {
        p4_rest_left = dispatch_semaphore_create(0);
        p4_rest = [NSMutableArray new];
        pthread_t th;
        made = p4_rest_left && !pthread_create(&th, NULL, p4_rest_worker, NULL) ? 1 : -1;
        if (made > 0) pthread_detach(th);
    }
    return made > 0;
}
static void p4_send_later(dispatch_block_t send)
{
    os_unfair_lock_lock(&p4_rest_lock);
    [p4_rest addObject:send];
    os_unfair_lock_unlock(&p4_rest_lock);
    dispatch_semaphore_signal(p4_rest_left);
}

API_AVAILABLE(macos(26.0))
static int p4_ready(id<MTL4CommandQueue> q4)
{
    static int made; // 1 all there, -1 failed
    if (!made) {
        made = -1;
        for (int i = 0; i < P4_RING; i++) {
            for (int k = 0; k < P4_BUFFERS; k++) {
                p4_alloc[i][k] = [device newCommandAllocator];
                p4_cb[i][k] = [device newCommandBuffer];
                if (!p4_alloc[i][k] || !p4_cb[i][k]) return 0;
            }
            p4_sem[i] = dispatch_semaphore_create(1);
            p4_buf[i] = [device newBufferWithLength:P4_BYTES options:MTLResourceStorageModeShared | MTLResourceHazardTrackingModeUntracked];
            if (!p4_sem[i] || !p4_buf[i]) return 0;
            make_resident(p4_buf[i]);
        }
        p4_at_c = mtl4_make_arg_table(2, 5, 0, NO);
        p4_at_v = mtl4_make_arg_table(1, 0, 0, NO);
        p4_at_f = mtl4_make_arg_table(0, 2, 0, NO);
        if (!p4_at_c || !p4_at_v || !p4_at_f) return 0;
        made = 1;
    }
    if (made < 0) return 0;
    if (p4_queue != (id)q4) {
        // The first present, or a queue made anew after a fault: nothing on it has updated the fence.
        id<MTLFence> f = [device newFence];
        if (!f) return 0;
        id<MTL4CommandQueue> own = p4_apart() && p4_rest_ready() ? [device newMTL4CommandQueue] : nil;
        if (own && !p4_copied) {
            p4_copied = [device newSharedEvent];
            p4_shown = [device newSharedEvent];
            if (!p4_copied || !p4_shown) { p4_copied = nil; p4_shown = nil; own = nil; }
        }
        if (own) {
            if (residency) [own addResidencySet:residency];
            [own addResidencySet:layer.residencySet];
        }
        // What the queue before still had to do may never end: nobody waits for it.
        p4_give(p4_copied, p4_turn);
        p4_give(p4_shown, p4_turn);
        if (p4_own && mtl4_retired_queues) [mtl4_retired_queues addObject:p4_own];
        p4_own = own;
        if (p4_apart())
            fprintf(stderr, "silica_metal: SILICA_MTL4_PRESENT_QUEUE=1: the frame between and the pictures shown %s\n",
                    own ? "have a Metal 4 queue of their own, sent by the processor once the copies are done"
                        : "stay on the title's queue, no second one could be made");
        [q4 addResidencySet:layer.residencySet];
        p4_fence = f;
        p4_fence_armed = 0;
        p4_queue = q4;
    }
    return 1;
}

API_AVAILABLE(macos(26.0))
static id<MTL4FXFrameInterpolator> p4_interpolator(MTLPixelFormat color, MTLPixelFormat motion,
                                                   NSUInteger in_w, NSUInteger in_h, NSUInteger out_w, NSUInteger out_h)
{
    static __strong id made;
    static u64 key[6];
    u64 want[6] = { color, motion, in_w, in_h, out_w, out_h };
    if (key[0] && !memcmp(key, want, sizeof key)) return made;
    MTLFXFrameInterpolatorDescriptor *d = [MTLFXFrameInterpolatorDescriptor new];
    d.colorTextureFormat = color;
    d.outputTextureFormat = color;
    d.depthTextureFormat = MTLPixelFormatR32Float;
    d.motionTextureFormat = motion;
    d.inputWidth = in_w;
    d.inputHeight = in_h;
    d.outputWidth = out_w;
    d.outputHeight = out_h;
    u64 t = now_ns();
    // One replaced may still be at work: its last command buffer holds it.
    made = [MTLFXFrameInterpolatorDescriptor supportsMetal4FX:device]
        ? [d newFrameInterpolatorWithDevice:device compiler:(id<MTL4Compiler>)mtl4_fx_compiler] : nil;
    memcpy(key, want, sizeof key);
    fprintf(stderr, "silica_metal: MetalFX 4 frame interpolator %lux%lu -> %lux%lu %s in %.0f ms\n", (unsigned long)in_w, (unsigned long)in_h,
            (unsigned long)out_w, (unsigned long)out_h, made ? "made" : "failed", (now_ns() - t) / 1e6);
    return made;
}

// SILICA_METAL_PRESENT_FILTER=metalfx: `picture` scaled to the drawable's size by Apple's spatial scaler, as fx_prepare's.
// The scaler waits for a fence here, so it reads the picture itself and no copy of it. An output each, `which` 0 for the
// frame between, 1 for the real one and 2 for a second one between, so all are scaled ahead of the drawable passes. `picture` where it does not fit.
API_AVAILABLE(macos(26.0))
static id<MTLTexture> p4_scale(id<MTL4CommandBuffer> cb, id<MTLTexture> picture, NSUInteger tw, NSUInteger th, MTLPixelFormat tf, int which)
{
    static __strong id made;
    static id<MTLTexture> out[3];
    static u64 key[6];
    if (picture.width > tw || picture.height > th) return nil;
    u64 want[6] = { picture.pixelFormat, picture.width, picture.height, tf, tw, th };
    if (!key[0] || memcmp(key, want, sizeof key)) {
        memcpy(key, want, sizeof key);
        MTLFXSpatialScalerDescriptor *d = [MTLFXSpatialScalerDescriptor new];
        d.inputWidth = picture.width;
        d.inputHeight = picture.height;
        d.outputWidth = tw;
        d.outputHeight = th;
        d.colorTextureFormat = picture.pixelFormat;
        d.outputTextureFormat = tf;
        d.colorProcessingMode = MTLFXSpatialScalerColorProcessingModePerceptual;
        id<MTL4FXSpatialScaler> n = [MTLFXSpatialScalerDescriptor supportsMetal4FX:device]
            ? [d newSpatialScalerWithDevice:device compiler:(id<MTL4Compiler>)mtl4_fx_compiler] : nil;
        for (int i = 0; i < 3; i++) {
            if (out[i]) defer_unresident(out[i]);
            out[i] = nil;
            if (!n || i > fg_frames()) continue;
            MTLTextureDescriptor *t = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:tf width:tw height:th mipmapped:NO];
            t.storageMode = MTLStorageModePrivate;
            t.hazardTrackingMode = MTLHazardTrackingModeUntracked;
            t.usage = n.outputTextureUsage | MTLTextureUsageShaderRead;
            out[i] = [device newTextureWithDescriptor:t];
            if (out[i]) make_resident(out[i]);
        }
        made = out[0] && out[1] ? n : nil;
        fprintf(stderr, "silica_metal: MetalFX 4 spatial scaler %lux%lu -> %lux%lu %s\n", (unsigned long)picture.width, (unsigned long)picture.height,
                (unsigned long)tw, (unsigned long)th, made ? "made" : "failed");
    }
    id<MTL4FXSpatialScaler> s = made;
    if (!s || !out[which] || (picture.usage & s.colorTextureUsage) != s.colorTextureUsage) return nil;
    s.colorTexture = picture;
    s.outputTexture = out[which];
    s.inputContentWidth = picture.width;
    s.inputContentHeight = picture.height;
    s.fence = p4_fence;
    [s encodeToCommandBuffer:cb];
    return out[which];
}

// The passes over the drawable: the picture with the title's overlay, then the counter and the panels.
API_AVAILABLE(macos(26.0))
static void p4_show(id<MTL4CommandBuffer> cb, id<MTLTexture> target, id<MTLTexture> picture, id<MTLTexture> over,
                    id<MTLRenderPipelineState> plain, int filter, int slot, size_t *used, int real, NSMutableArray *held)
{
    MTL4RenderPassDescriptor *d = [MTL4RenderPassDescriptor new];
    d.colorAttachments[0].texture = target;
    d.colorAttachments[0].loadAction = MTLLoadActionDontCare;
    d.colorAttachments[0].storeAction = MTLStoreActionStore;
    id<MTL4RenderCommandEncoder> r = [cb renderCommandEncoderWithDescriptor:d];
    id<MTL4ArgumentTable> av = (id<MTL4ArgumentTable>)p4_at_v, af = (id<MTL4ArgumentTable>)p4_at_f;
    [r waitForFence:p4_fence beforeEncoderStages:MTLStageFragment];
    [r setArgumentTable:av atStages:MTLRenderStageVertex];
    [r setArgumentTable:af atStages:MTLRenderStageFragment];
    int linear = filter == 1 && present_linear_pipeline, merge = over && present_overlay_pipeline && !linear;
    [r setRenderPipelineState:merge ? present_overlay_pipeline : linear ? present_linear_pipeline : plain];
    [af setTexture:picture.gpuResourceID atIndex:0];
    if (merge) [af setTexture:over.gpuResourceID atIndex:1];
    [r drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:3];
    if (!merge && over && overlay_pipeline) {
        [r setRenderPipelineState:overlay_pipeline];
        [af setTexture:over.gpuResourceID atIndex:0];
        [r drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:3];
    }
    id<MTLBuffer> buf = p4_buf[slot];
    panel_via = ^(id<MTLRenderPipelineState> with, const struct panel_rect *u, id<MTLTexture> t) {
        if (*used + sizeof *u > P4_BYTES) return;
        memcpy((uint8_t *)buf.contents + *used, u, sizeof *u);
        // Replaced by the next one while this one is still read.
        [held addObject:t];
        [r setRenderPipelineState:with];
        [av setAddress:buf.gpuAddress + *used atIndex:0];
        [af setTexture:t.gpuResourceID atIndex:0];
        [r drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:6];
        *used += (sizeof *u + 15) & ~(size_t)15;
    };
    if (fps_overlay_enabled()) {
        if (real) hud_frame((float)target.height, mfx_fg_enabled && mfx_fg_ok);
        draw_hud(nil, target);
    }
    draw_panels(nil, target);
    panel_via = nil;
    [r updateFence:p4_fence afterEncoderStages:MTLStageFragment];
    [r endEncoding];
}

// 1: presented. 0: not taken on (nothing encoded), the caller presents as before. `late`: without drawables, they are
// asked for by the thread that sends the rest (present-late.h); `want_fg`: a frame between may be made.
API_AVAILABLE(macos(26.0))
static int mtl4_present_impl(struct present_args *a, id<CAMetalDrawable> between, id<CAMetalDrawable> real,
                             id<MTLRenderPipelineState> plain, int filter, int late, int want_fg)
{
    id<MTL4CommandQueue> q4 = (id<MTL4CommandQueue>)mtl4_queue;
    if (!q4 || atomic_load(&mtl4_gpu_halted) || !p4_ready(q4)) return 0;
    if (late && !p4_own) return 0;
    id<MTLTexture> src = OBJ(a->texture), title_over = a->overlay ? OBJ(a->overlay) : nil;
    NSUInteger tw = late ? (NSUInteger)layer.drawableSize.width : real.texture.width;
    NSUInteger th = late ? (NSUInteger)layer.drawableSize.height : real.texture.height;
    MTLPixelFormat tf = late ? layer.pixelFormat : real.texture.pixelFormat;
    if (src.textureType != MTLTextureType2D || src.sampleCount != 1) return 0;
    id<MTLRenderPipelineState> take = title_over ? pd_take_pipeline(title_over, tw, th) : nil;
    id<MTLTexture> over = !title_over ? nil : take ? pd_take_tex(title_over, tw, th, &pd_overlay)
                                                   : pd_copy_tex(title_over, &pd_overlay);
    if (title_over && !over) return 0;

    // What this frame is: with one made in between, the first of a history (kept for the next), or neither.
    NSMutableArray *held = [NSMutableArray new];
    NSUInteger out_w = src.width, out_h = src.height, in_w = fg_snap_w, in_h = fg_snap_h;
    id<MTL4FXFrameInterpolator> fg = nil; // stays nil where ours stands alone (fo_alone)
    int alone = 0;
    id<MTLTexture> picture = nil, made = nil, edge = nil, made2 = nil;
    __block struct p4_pace pace = {0};
    if (mfx_fg_enabled && mfx_fg_ok) {
        int snap = atomic_exchange_explicit(&fg_snap_valid, 0, memory_order_acq_rel) && fg_depth_r32f && fg_motion_snap;
        fg_snap_w = 0;
        fg_snap_h = 0;
        alone = snap && fo_alone();
        if (snap && !alone) fg = p4_interpolator(src.pixelFormat, fg_motion_snap.pixelFormat, in_w, in_h, out_w, out_h);
        if (fg && ((fg_depth_r32f.usage & fg.depthTextureUsage) != fg.depthTextureUsage
                   || (fg_motion_snap.usage & fg.motionTextureUsage) != fg.motionTextureUsage)) fg = nil;
        if (!fg && !alone) {
            // No depth and motion of this frame (a menu): the history ends.
            atomic_store_explicit(&fg_prev_ready, 0, memory_order_release);
            fg_need_reset = 1;
        } else {
            MTLTextureUsage col_u = MTLTextureUsageShaderRead | fg.colorTextureUsage;
            MTLTextureUsage out_u = MTLTextureUsageShaderRead | MTLTextureUsageRenderTarget | MTLTextureUsageShaderWrite | fg.outputTextureUsage;
            int follows = atomic_load_explicit(&fg_prev_ready, memory_order_acquire) && fg_prev_color
                && fg_prev_w == (u64)out_w && fg_prev_h == (u64)out_h && fg_prev_fmt == (u64)src.pixelFormat
                && (fg_prev_usage & (u64)col_u) == (u64)col_u;
            if (follows && want_fg) {
                picture = mfx_ensure_private_tex(&fg_curr_color, &fg_curr_w, &fg_curr_h, &fg_curr_fmt, &fg_curr_usage,
                                                 out_w, out_h, src.pixelFormat, col_u, held);
                made = mfx_ensure_private_tex(&fg_interp_out, &fg_out_w, &fg_out_h, &fg_out_fmt, &fg_out_usage,
                                              out_w, out_h, src.pixelFormat, out_u, held);
                if (picture && made && !alone && fg_edge_pipeline())
                    edge = mfx_ensure_private_tex(&fg_edge_out, &fg_edge_w, &fg_edge_h, &fg_edge_fmt, &fg_edge_usage,
                                                  out_w, out_h, src.pixelFormat, out_u, held);
                if (!picture || !made) { picture = nil; made = nil; }
                if (made && late && alone && fg_frames() == 2 && p4_pace(fg_ema_dt, atomic_load_explicit(&screen_hz, memory_order_relaxed), &pace))
                    made2 = mfx_ensure_private_tex(&fg_interp_out2, &fg_out2_w, &fg_out2_h, &fg_out2_fmt, &fg_out2_usage,
                                                   out_w, out_h, src.pixelFormat, out_u, held);
                static int found_resident;
                if (edge && !found_resident) { make_resident(fg_ride_found); found_resident = 1; }
            } else {
                picture = mfx_ensure_private_tex(&fg_prev_color, &fg_prev_w, &fg_prev_h, &fg_prev_fmt, &fg_prev_usage,
                                                 out_w, out_h, src.pixelFormat, col_u, held);
                atomic_store_explicit(&fg_prev_ready, picture ? 1 : 0, memory_order_release);
                fg_need_reset = 1;
                fg_prev_time_ns = now_ns();
            }
        }
    }
    if (!picture) picture = pd_copy_tex(src, &pd_plane);
    if (!picture) return 0;
    // The copies write what the last pictures were made from. This present has its drawables, so those are as good as done.
    uint32_t gen = atomic_load_explicit(&mtl4_queue_gen, memory_order_relaxed);
    if (p4_own && p4_turn && !p4_wait(p4_shown, p4_turn, gen)) return 0;
    int slot = (int)(p4_next % P4_RING);
    if (!mtl4_wait_sem(p4_sem[slot], "present")) return 0;
    p4_next++;
    size_t used = 0;
    id<MTLBuffer> buf = p4_buf[slot];
    id<MTL4CommandBuffer> one = (id<MTL4CommandBuffer>)p4_cb[slot][0], two = (id<MTL4CommandBuffer>)p4_cb[slot][1];
    for (int k = 0; k < P4_BUFFERS; k++) [(id<MTL4CommandAllocator>)p4_alloc[slot][k] reset];
    id<MTL4CommandQueue> own = (id<MTL4CommandQueue>)p4_own, on = own ?: q4;
    id<MTL4CommandBuffer> first = own ? (id<MTL4CommandBuffer>)p4_cb[slot][2] : one;

    // First what the next frame waits for: the title's output and its overlay, taken over.
    [first beginCommandBufferWithAllocator:(id<MTL4CommandAllocator>)p4_alloc[slot][own ? 2 : 0]];
    id<MTL4ComputeCommandEncoder> c = [first computeCommandEncoder];
    [c waitForFence:mtl4_fence beforeEncoderStages:MTLStageBlit];
    if (mtl4_rfence_armed) [c waitForFence:mtl4_rfence beforeEncoderStages:MTLStageBlit];
    if (p4_fence_armed && !own) [c waitForFence:p4_fence beforeEncoderStages:MTLStageBlit];
    if (mtl4_need_queue_bar || atomic_exchange(&mtl4_post_fault_bar, 0)) {
        [c barrierAfterQueueStages:MTLStageAll beforeStages:MTLStageBlit
                 visibilityOptions:MTL4VisibilityOptionDevice | MTL4VisibilityOptionResourceAlias];
        mtl4_need_queue_bar = 0;
    }
    [c copyFromTexture:src sourceSlice:0 sourceLevel:0 sourceOrigin:MTLOriginMake(0, 0, 0) sourceSize:MTLSizeMake(out_w, out_h, 1)
             toTexture:picture destinationSlice:0 destinationLevel:0 destinationOrigin:MTLOriginMake(0, 0, 0)];
    if (over && !take) [c copyFromTexture:title_over toTexture:over];
    [c updateFence:rl_next(&mtl4_fence, 0) afterEncoderStages:MTLStageBlit];
    if (!own) [c updateFence:p4_fence afterEncoderStages:MTLStageBlit];
    [c endEncoding];
    p4_fence_armed = 1;
    if (over && take) {
        MTL4RenderPassDescriptor *d = [MTL4RenderPassDescriptor new];
        d.colorAttachments[0].texture = over;
        d.colorAttachments[0].loadAction = MTLLoadActionDontCare;
        d.colorAttachments[0].storeAction = MTLStoreActionStore;
        id<MTL4RenderCommandEncoder> r = [first renderCommandEncoderWithDescriptor:d];
        [r waitForFence:mtl4_fence beforeEncoderStages:MTLStageFragment];
        if (!own) [r waitForFence:p4_fence beforeEncoderStages:MTLStageFragment];
        [r setArgumentTable:(id<MTL4ArgumentTable>)p4_at_v atStages:MTLRenderStageVertex];
        [r setArgumentTable:(id<MTL4ArgumentTable>)p4_at_f atStages:MTLRenderStageFragment];
        [(id<MTL4ArgumentTable>)p4_at_f setTexture:title_over.gpuResourceID atIndex:0];
        [r setRenderPipelineState:take];
        [r drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:3];
        [r updateFence:rl_next(&mtl4_fence, 0) afterEncoderStages:MTLStageFragment];
        if (!own) [r updateFence:p4_fence afterEncoderStages:MTLStageFragment];
        [r endEncoding];
    }
    if (own) {
        [first endCommandBuffer];
        [one beginCommandBufferWithAllocator:(id<MTL4CommandAllocator>)p4_alloc[slot][0]];
    }
    // The title's next encoder waits for `mtl4_fence` alone: the copies waited for both.
    mtl4_rfence_armed = 0;
    mtl4_last_was_render = 0;
    rl_adjacent = 0; // rt-lane.h

    double half_dt = 0.0;
    int ours = 0;
    dispatch_block_t save = nil;
    if (made) {
        u64 now_fg = now_ns();
        double elapsed_s = (fg_prev_time_ns > 0 && now_fg > fg_prev_time_ns) ? (double)(now_fg - fg_prev_time_ns) * 1e-9 : (1.0 / 30.0);
        fg_prev_time_ns = now_fg;
        if (elapsed_s > 0.25) {
            fg_need_reset = 1;
            fg_ema_dt = 1.0 / 30.0;
        } else {
            fg_ema_dt = 0.85 * fg_ema_dt + 0.15 * (elapsed_s < 0.008 ? 0.008 : elapsed_s > 0.125 ? 0.125 : elapsed_s);
        }
        int clean = fg_clean();
        float dt = (clean && fg_snap_dt > 0.0f && isfinite(fg_snap_dt)) ? fg_snap_dt : (float)elapsed_s;
        dt = dt < 0.004f ? 0.004f : dt > 0.25f ? 0.25f : dt;
        half_dt = fg_ema_dt * 0.35;
        half_dt = half_dt < 0.004 ? 0.004 : half_dt > 0.014 ? 0.014 : half_dt;
        float mv_sx = fg_mv_scale_custom ? fg_mv_sx : fg_snap_mv_sx, mv_sy = fg_mv_scale_custom ? fg_mv_sy : fg_snap_mv_sy;
        float near_p = (clean && isfinite(fg_snap_near) && fg_snap_near > 0.0f) ? fg_snap_near : 0.1f;
        float far_p = (clean && isfinite(fg_snap_far) && fg_snap_far > near_p) ? fg_snap_far : 1000.0f;
        float fov_d = (clean && isfinite(fg_snap_fov) && fg_snap_fov > 0.0f && fg_snap_fov < 180.0f) ? fg_snap_fov : 60.0f;
        fg.colorTexture = picture;
        fg.prevColorTexture = fg_prev_color;
        fg.depthTexture = fg_depth_r32f;
        fg.motionTexture = fg_motion_snap;
        fg.uiTexture = nil;
        fg.uiTextureComposited = NO;
        fg.outputTexture = made;
        fg.motionVectorScaleX = mv_sx;
        fg.motionVectorScaleY = mv_sy;
        fg.jitterOffsetX = 0.0f;
        fg.jitterOffsetY = 0.0f;
        fg.deltaTime = dt;
        fg.nearPlane = near_p;
        fg.farPlane = far_p;
        fg.fieldOfView = fov_d;
        fg.aspectRatio = (float)out_w / (float)out_h;
        fg.shouldResetHistory = (fg_need_reset || fg_snap_reset || fo_took_over) ? YES : NO;
        fg.depthReversed = fg_snap_depth_rev ? YES : NO;
        fg.fence = p4_fence;
        struct fg_edge_args ea = { (float)in_w, (float)in_h, mv_sx, mv_sy, (uint32_t)fg_edge_on, (uint32_t)fg_ride_on };
        // How wide the camera sees, for the turn of what goes with the player (fo_car); 0 where the title did not say.
        float eye = clean && isfinite(fg_snap_fov) && fg_snap_fov > 0.0f && fg_snap_fov < 180.0f ? 2.0f * tanf(fg_snap_fov * (float)M_PI / 360.0f) : 0.0f;
        struct fo_args when[2] = { { ea, made2 ? pace.t[0] : 0.5f, eye }, { ea, pace.t[1], eye } };
        memcpy((uint8_t *)buf.contents + used, when, sizeof when);
        // SILICA_METALFX_FG_OWN: our own programs make it where they can (fg-own.h), or else MetalFX and the corrections.
        int cut = fg_need_reset || fg_snap_reset || !fg_snap_depth_rev;
        ours = fo_encode(one, p4_fence, buf.gpuAddress + used, in_w, in_h, cut, fg_depth_r32f, fg_motion_snap, fg_prev_color, picture, made, made2,
                         fg_sun_fresh ? fg_sun_mask : nil, fg_wire_fresh ? fg_wire_depth : nil, held);
        if (!ours) made2 = nil;
        save = fo_save(one, p4_fence, in_w, in_h, &ea.mv_sx, cut, fg_depth_r32f, fg_motion_snap, picture, fg_sun_mask);
        fg_sun_fresh = fg_wire_fresh = 0; // the next frame has its own, or none
        if (!ours) [fg encodeToCommandBuffer:one];
        fo_took_over = ours || !fg;
        if (edge && !ours && !fg_need_reset && !fg_snap_reset) {
            id<MTL4ArgumentTable> at = (id<MTL4ArgumentTable>)p4_at_c;
            id<MTLTexture> et[5] = { made, fg_prev_color, picture, fg_motion_snap, edge };
            for (NSUInteger i = 0; i < 5; i++) [at setTexture:et[i].gpuResourceID atIndex:i];
            [at setAddress:buf.gpuAddress + used atIndex:0];
            [at setAddress:fg_ride_found.gpuAddress atIndex:1];
            id<MTL4ComputeCommandEncoder> e = [one computeCommandEncoder];
            [e waitForFence:p4_fence beforeEncoderStages:MTLStageDispatch];
            [e setArgumentTable:at];
            if (fg_ride_on) {
                [e setComputePipelineState:fg_ride_pso];
                for (NSUInteger m = 0; m < 3; m++) [e setThreadgroupMemoryLength:FG_RIDE_THREADS * 4 atIndex:m];
                [e setThreadgroupMemoryLength:48 atIndex:3];
                [e dispatchThreadgroups:MTLSizeMake(1, 1, 1) threadsPerThreadgroup:MTLSizeMake(FG_RIDE_THREADS, 1, 1)];
                [e barrierAfterEncoderStages:MTLStageDispatch beforeEncoderStages:MTLStageDispatch visibilityOptions:MTL4VisibilityOptionDevice];
            }
            [e setComputePipelineState:fg_edge_pipeline()];
            [e dispatchThreads:MTLSizeMake(out_w, out_h, 1) threadsPerThreadgroup:MTLSizeMake(8, 8, 1)];
            [e updateFence:p4_fence afterEncoderStages:MTLStageDispatch];
            [e endEncoding];
            made = edge;
        }
        used += (sizeof when + 15) & ~(size_t)15;
        fg_need_reset = 0;
        static int told;
        if (fg_frames() == 2 && ours && !told && (made2 || ++fg_waited == 300)) {
            told = 1;
            fprintf(stderr, made2 ? "silica_metal: SILICA_METALFX_FG_FRAMES=2: two frames between every two real ones, shown for %d and %d refreshes of %d Hz\n"
                                  : "silica_metal: SILICA_METALFX_FG_FRAMES=2: one frame between for now; two need SILICA_METAL_PRESENT_LATER=1, SILICA_METALFX_FG_ALONE=1 and three refreshes a real frame (%d, %d, display %d Hz)\n",
                    made2 ? pace.stay[0] : late, made2 ? pace.stay[1] : alone, atomic_load(&screen_hz));
        }
        if (++fg_interp_count == 1)
            fprintf(stderr, "silica_metal: MetalFX Frame Generation active on the Metal 4 queue (world=%lux%lu fmt=%lu, mv/depth=%lux%lu, mv_scale=%.2f,%.2f, near=%.3f far=%.1f fov=%.1f dt=%.4f, drawable=%lux%lu)\n",
                    (unsigned long)out_w, (unsigned long)out_h, (unsigned long)src.pixelFormat, (unsigned long)in_w, (unsigned long)in_h,
                    mv_sx, mv_sy, near_p, far_p, fov_d, dt, (unsigned long)tw, (unsigned long)th);
    }
    // The picture is the next one's before, whether or not one is shown in between.
    int follows_on = made != nil;
    if (made && !ours && !fg) made = nil;
    // Both pictures at the display's size, where the spatial scaler is asked for.
    id<MTLTexture> show_made = made, show_made2 = made2, show = picture;
    if (filter == 2) {
        if (made2) show_made2 = p4_scale(one, made2, tw, th, tf, 2) ?: made2;
        if (made) show_made = p4_scale(one, made, tw, th, tf, 0) ?: made;
        show = p4_scale(one, picture, tw, th, tf, 1) ?: picture;
    }
    [one endCommandBuffer];

    __block size_t at = used;
    // The last thing encoded before a command buffer with drawable passes goes: what those made may be new to Metal.
    void (^settle)(void) = ^{
        os_unfair_lock_lock(&residency_lock);
        drain_pending_residency();
        if (residency_dirty) {
            pace_residency(residency);
            if (keep_ms() || detach_on()) keep_resident();
            residency_dirty = 0;
        }
        os_unfair_lock_unlock(&residency_lock);
    };
    // Two pictures at most; `second` shows the second frame between where there is one.
    void (^draw)(id<CAMetalDrawable>, id<CAMetalDrawable>, id<CAMetalDrawable>) =
        ^(id<CAMetalDrawable> to_between, id<CAMetalDrawable> to_second, id<CAMetalDrawable> to_real) {
        [two beginCommandBufferWithAllocator:(id<MTL4CommandAllocator>)p4_alloc[slot][1]];
        // The counter over the frame between is the last real frame's.
        if (made && to_between) p4_show(two, to_between.texture, show_made, over, plain, filter, slot, &at, 0, held);
        if (made2 && to_second) p4_show(two, to_second.texture, show_made2, over, plain, filter, slot, &at, 0, held);
        if (to_real) p4_show(two, to_real.texture, show, over, plain, filter, slot, &at, 1, held);
        [two endCommandBuffer];
        settle();
    };
    if (!late) draw(between, nil, real);
    else settle(); // the copies' own textures may be new

    // What the two command buffers read is held until the second is done.
    for (id t in @[ src, picture, show ]) [held addObject:t];
    if (real) [held addObject:real.texture];
    if (title_over) { [held addObject:title_over]; [held addObject:over]; }
    if (made) {
        for (id t in @[ made, show_made, fg ?: (id)made, fg_prev_color, fg_depth_r32f, fg_motion_snap ]) [held addObject:t];
        if (between) [held addObject:between];
    }
    if (made2) for (id t in @[ made2, show_made2 ]) [held addObject:t];
    NSMutableArray<id<MTLAllocation>> *gone = defer_unresident_take();
    dispatch_semaphore_t sem = p4_sem[slot];
    u64 serial = last_serial, commit_ns = now_ns();
    int counted = made != nil, pair = made2 != nil;
    id<MTL4CommandBuffer> three = pair ? (id<MTL4CommandBuffer>)p4_cb[slot][3] : nil;
    u64 turn = own ? ++p4_turn : 0;
    if (own) {
        MTL4CommitOptions *opts = [MTL4CommitOptions new];
        [opts addFeedbackHandler:^(id<MTL4CommitFeedback> fb) {
            mtl4_slow_note("copies on the Metal 4 queue", commit_ns, 0, 0, fb.GPUStartTime, fb.GPUEndTime);
            if (fb.error) {
                if (error_word) atomic_fetch_add(error_word, 1);
                mtl4_note_fault_gen("present copies", serial, gen, fb.error);
            }
            p4_give(p4_copied, turn);
        }];
        [q4 commit:&first count:1 options:opts];
        [q4 signalEvent:p4_copied value:turn];
    }
    dispatch_block_t send = ^{
        id<CAMetalDrawable> first_shown = counted ? between : nil, second_shown = nil, then_shown = real;
        if (late) {
            u64 asked = now_ns();
            if (counted) first_shown = [layer nextDrawable];
            // With two between the one for the real picture comes after them: the display still has the third drawable.
            if (pair) second_shown = [layer nextDrawable];
            else then_shown = [layer nextDrawable];
            if (!pair && !then_shown) first_shown = nil;
            u64 got = now_ns();
            ft_span("drawable", asked, got);
            late_tell(&late_taken, got - asked);
            if (first_shown) [held addObject:first_shown];
            if (second_shown) [held addObject:second_shown];
            draw(first_shown, second_shown, then_shown);
        }
        if (turn) p4_wait(p4_copied, turn, gen);
        u64 sent_ns = now_ns();
        int last = pair ? 2 : 1;
        void (^commit)(int, id<MTL4CommandBuffer>) = ^(int k, id<MTL4CommandBuffer> cb) {
            MTL4CommitOptions *opts = [MTL4CommitOptions new];
            [opts addFeedbackHandler:^(id<MTL4CommitFeedback> fb) {
                mtl4_slow_note(k ? "pictures on the Metal 4 queue" : "frame between on the Metal 4 queue", sent_ns, 0, 0, fb.GPUStartTime, fb.GPUEndTime);
                if (fb.error) {
                    if (error_word) atomic_fetch_add(error_word, 1);
                    mtl4_note_fault_gen("present", serial, gen, fb.error);
                } else if (fb.GPUEndTime > fb.GPUStartTime && fb.GPUEndTime - fb.GPUStartTime < 60.0) {
                    if (qt_on()) qt_note(k ? 10 : 9, fb.GPUStartTime, fb.GPUEndTime);
                    if (!k && counted) fo_note(ours, fb.GPUEndTime - fb.GPUStartTime);
                    if (!k && counted && gpu_word) atomic_fetch_add(gpu_word, (u64)((fb.GPUEndTime - fb.GPUStartTime) * 1e9));
                }
                if (!k && save && !fb.error) save();
                if (k == last) {
                    if (turn) p4_give(p4_shown, turn);
                    defer_unresident_drain(gone);
                    (void)held;
                    dispatch_semaphore_signal(sem);
                }
            }];
            [on commit:&cb count:1 options:opts];
        };
        commit(0, one);
        // The wait for the display's own reads stands after the frame between, so it costs only what is left of it.
        if (first_shown) [on waitForDrawable:first_shown];
        if (second_shown) [on waitForDrawable:second_shown];
        if (then_shown) [on waitForDrawable:then_shown];
        commit(1, two);
        if (turn && !pair) [on signalEvent:p4_shown value:turn];
        if (first_shown) {
            p4_time(first_shown, 1);
            [on signalDrawable:first_shown];
            [first_shown present];
        }
        if (pair) {
            if (second_shown) {
                p4_time(second_shown, 2);
                [on signalDrawable:second_shown];
                if (first_shown) [second_shown presentAfterMinimumDuration:p4_stay(&pace, 0)];
                else [second_shown present];
            }
            // Here once the first of the two is on the display, and the real picture before it no longer is.
            u64 asked = now_ns();
            then_shown = [layer nextDrawable];
            ft_span("drawable", asked, now_ns());
            [three beginCommandBufferWithAllocator:(id<MTL4CommandAllocator>)p4_alloc[slot][3]];
            if (then_shown) {
                [held addObject:then_shown];
                p4_show(three, then_shown.texture, show, over, plain, filter, slot, &at, 1, held);
            }
            [three endCommandBuffer];
            settle();
            if (then_shown) [on waitForDrawable:then_shown];
            commit(2, three);
            if (turn) [on signalEvent:p4_shown value:turn];
        }
        p4_time(then_shown, 0);
        if (then_shown) [on signalDrawable:then_shown];
        // With a frame made in between, the real one follows it by half a frame's time.
        if (pair && second_shown) [then_shown presentAfterMinimumDuration:p4_stay(&pace, 1)];
        else if (first_shown) [then_shown presentAfterMinimumDuration:half_dt];
        else [then_shown present];
        if (turn) ft_span("rest", sent_ns, now_ns());
        if (late) late_tell(&late_done, 0);
    };
    if (late) late_begin();
    if (own) p4_send_later(send);
    else send();
    mtl4_last_on_m3 = 0;

    if (counted) fg_note_shown();
    if (pair) fg_note_shown();
    if (follows_on) {
        id<MTLTexture> t = fg_prev_color; fg_prev_color = fg_curr_color; fg_curr_color = t;
#define P4_SWAP(x, y) do { u64 _t = x; x = y; y = _t; } while (0)
        P4_SWAP(fg_prev_w, fg_curr_w); P4_SWAP(fg_prev_h, fg_curr_h);
        P4_SWAP(fg_prev_fmt, fg_curr_fmt); P4_SWAP(fg_prev_usage, fg_curr_usage);
        t = fg_depth_r32f; fg_depth_r32f = p4_depth; p4_depth = t;
        P4_SWAP(fg_depth_w, p4_dw); P4_SWAP(fg_depth_h, p4_dh); P4_SWAP(fg_depth_fmt, p4_dfmt); P4_SWAP(fg_depth_usage, p4_dusage);
        t = fg_motion_snap; fg_motion_snap = p4_motion; p4_motion = t;
        P4_SWAP(fg_mv_w, p4_mw); P4_SWAP(fg_mv_h, p4_mh); P4_SWAP(fg_mv_fmt, p4_mfmt); P4_SWAP(fg_mv_usage, p4_musage);
        t = fg_sun_mask; fg_sun_mask = p4_sun; p4_sun = t;
        P4_SWAP(fg_sun_w, p4_sw); P4_SWAP(fg_sun_h, p4_sh); P4_SWAP(fg_sun_fmt, p4_sfmt); P4_SWAP(fg_sun_usage, p4_susage);
        t = fg_wire_depth; fg_wire_depth = p4_wire; p4_wire = t;
        P4_SWAP(fg_wire_w, p4_ww); P4_SWAP(fg_wire_h, p4_wh); P4_SWAP(fg_wire_fmt, p4_wfmt); P4_SWAP(fg_wire_usage, p4_wusage);
#undef P4_SWAP
    }
#ifdef SILICA_HAVE_FSR4
    // As the Metal 3 present counts them: an upscale that does not follow the last by one present starts its history again.
    if (fsr4_requested() && atomic_fetch_add(&fsr4_presents, 1) == 1799 && !atomic_load(&fsr4_encoded))
        fprintf(stderr, "silica_metal: FSR 4 requested but no neural frame encoded in 1800 presents; check the temporal input path\n");
#endif
    return 1;
}

static int mtl4_present(struct present_args *a, id<CAMetalDrawable> between, id<CAMetalDrawable> real,
                        id<MTLRenderPipelineState> plain, int filter)
{
    if (@available(macOS 26.0, *)) {
        if (mtl4_present_impl(a, between, real, plain, filter, 0, between != nil)) return 1;
        fo_have = 0; // the caller presents this frame: ours do not follow each other
    }
    return 0;
}
// The same without drawables. 0: nothing encoded, the caller asks for them and presents.
static int mtl4_present_late(struct present_args *a, int want_fg, id<MTLRenderPipelineState> plain, int filter)
{
#ifndef SILICA_HOST_BUILD
    if (@available(macOS 26.0, *)) return mtl4_present_impl(a, nil, nil, plain, filter, 1, want_fg);
#endif
    (void)a; (void)want_fg; (void)plain; (void)filter;
    return 0;
}

#else

static void fo_frame(u64 busy_ns) { (void)busy_ns; }
static int mtl4_present_on(void) { return 0; }
static int mtl4_present(struct present_args *a, id<CAMetalDrawable> between, id<CAMetalDrawable> real,
                        id<MTLRenderPipelineState> plain, int filter)
{
    (void)a; (void)between; (void)real; (void)plain; (void)filter;
    return 0;
}
static int mtl4_present_late(struct present_args *a, int want_fg, id<MTLRenderPipelineState> plain, int filter)
{
    (void)a; (void)want_fg; (void)plain; (void)filter;
    return 0;
}

#endif
