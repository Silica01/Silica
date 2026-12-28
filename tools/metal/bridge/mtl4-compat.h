// What the original project's Metal 4 command path (mtl4-cmd-state.h, mtl4-cmd-submit.h, from its 9f4adbb) takes from
// its own bridge and this bridge does not have. Included right before those files.
//
// Copied from upstream's metal-bridge.sh: the argument binding cache, the indirect fence choice and the clamp sizing.
// Stubbed: upstream's frame generation pass capture, projection and UI split (this bridge's frame generation works
// from the temporal upscale alone), its frame pacing, its ambient depth cache and its GPU timestamps on the Metal 4
// queue (SILICA_METAL_GPU_TIMES stays a Metal 3 tool here).

#ifndef K_RESOLVE
#define K_RESOLVE 43    // upstream only: this bridge's library never sends it
#endif
#ifndef K_CLEAR_RECT
#define K_CLEAR_RECT 44 // upstream only, as above
#endif

static int ct_on(void);
static int mtl4_fx_enabled(void); // mtl4-fx.h, after mtl4-cmd-state.h, which asks it first


// --- Binding cache (upstream SILICA_BIND_REUSE) ---

static int bindings_enabled(void)
{
    static dispatch_once_t once;
    static int enabled;
    dispatch_once(&once, ^{
        const char *setting = getenv("SILICA_BIND_REUSE");
        enabled = setting && !strcmp(setting, "1");
    });
    return enabled;
}

struct bound_args {
    const uint8_t *bytes;
    u64 length;
};

static inline bool same_args(struct bound_args bound, const void *bytes, u64 length, u64 limit)
{
    return length && length <= limit && bound.length == length && !memcmp(bound.bytes, bytes, length);
}

// --- Indirect arguments ---

// Keep the sizing pass and the encoder on the same direct path. The input starts at the first operand after the
// K_INDIRECT header.
static inline int direct_dispatch(const u64 *o, int mode)
{
    return mode > 0 && o[0] == 2 && o[1] && o[4] == 1 && !o[5];
}

enum indirect_fence { IND_NONE, IND_BARRIER, IND_SWITCH };
static inline enum indirect_fence indirect_fence_for(int mode, int barrier, int changed, u64 previous, u64 buffer)
{
    if (mode != 2 && mode != 3 && mode != 4) return IND_NONE;
    if (barrier) return IND_BARRIER;
    if (changed && (mode == 2 || (mode == 4 && previous != buffer))) return IND_SWITCH;
    return IND_NONE;
}
static _Atomic u64 ind_switch_splits;

static inline u64 clamp_bytes(const u64 *o, int mode)
{
    if (direct_dispatch(o, mode)) return 0;
    u64 stride = o[0] >= 4 ? 32 : 20;
    return ((o[4] * stride + 15) & ~15ull) + sizeof(struct clamp_job);
}

// --- Commits ---

static inline void pace_residency(id<MTLResidencySet> set) { [set commit]; }
static inline void commit_timed(id<MTLCommandBuffer> cb) { [cb commit]; }

// --- GPU timestamps on the Metal 4 queue (SILICA_METAL_GPU_TIMES=1..4, as on Metal 3) ---

#include "pieces.h"
#include "stand-watch.h"
static inline int gt_env_level(void)
{
    if (pc_on()) return pc_how() ? 1 : 0;
    static int level = -1;
    if (level < 0) {
        const char *e = getenv("SILICA_METAL_GPU_TIMES");
        level = e ? atoi(e) : 0;
        if (level < 0) level = 0;
    }
    if (!level && sw_ms()) return 1; // for stand-watch.h alone: no summary
    return level;
}
// The counter heap's resolved entries, two per encoder, are ticks of the device's timestamp clock
// (queryTimestampFrequency), not the Metal 3 sample buffer's clock: with raw_ticks they are scaled by that
// frequency (the calibrated scale gave times ~40x too small). The bridge's accounting (gt_account_ticks) prints
// the 5 s summary.
static inline void gt_account_timestamps(const uint64_t *t, const struct gt_rec *rec, int n, int raw_ticks)
{
    if (pc_on()) { pc_write(t, rec, n); return; }
    if (sw_ms()) { const char *e = getenv("SILICA_METAL_GPU_TIMES"); if (!e || atoi(e) <= 0) return; }
    static double tick_ns = -1;
    if (tick_ns < 0) {
        uint64_t hz = 0;
        if (@available(macOS 26.0, *)) hz = [device queryTimestampFrequency];
        tick_ns = hz ? 1e9 / (double)hz : 0;
    }
    gt_account_ticks(t, rec, n, raw_ticks ? tick_ns : 0);
}

// --- Ambient: no depth cache (this bridge's ambient pass has none) ---

static id<MTLBuffer> ambient_depth;
static id<MTLComputePipelineState> cached_gather, cached_raise;
static MTLSize cached_raise_threads;
static const int ambient_unroll_ao = 0;

// --- Resolve and rectangle clears: never sent here ---

static inline id<MTLRenderPipelineState> clear_rect_pipeline(MTLPixelFormat format, NSUInteger samples, u64 type)
{
    (void)format; (void)samples; (void)type;
    return nil;
}

// --- Upstream frame generation pass capture, projection and UI split: off ---

#define FG_DEPTH_WRITE 0x100u
struct fg_pass_targets { id<MTLTexture> depth, motion; NSUInteger width, height; int depth_reversed; };
static char fg_color_writes_key, fg_depth_compare_key, fg_composite_tag;
static id<MTLTexture> fg_composite_target;
static id<MTLComputePipelineState> fg_risk_pso;
static const int fg_project_enabled = 0, fg_project_failed = 1, fg_ui_split_enabled = 0;
static int fg_temporal_seen, fg_snap_from_pass;
static _Atomic int fg_pass_ready;
static const MTLTextureUsage fg_ui_color_extra_usage = 0;
static inline int fg_pass_capture_enabled(void) { return 0; }
static inline void fg_pass_note_m4_pass(MTL4RenderPassDescriptor *d, NSUInteger w, NSUInteger h, NSUInteger arr,
                                        unsigned writes, int rev_z) API_AVAILABLE(macos(26.0))
{
    (void)d; (void)w; (void)h; (void)arr; (void)writes; (void)rev_z;
}
static inline int fg_pass_will_overwrite(const u64 *o, struct fg_pass_targets **slot) { (void)o; *slot = NULL; return 0; }
static inline int fg_pass_reverse_z_override(void) { return -1; }
static inline int fg_pass_reverse_for_compare(NSUInteger compare) { (void)compare; return -1; }
static inline void fg_pass_populate_snap_meta(struct fg_pass_targets *slot, int rev) { (void)slot; (void)rev; }
static inline void fg_pass_log_once(const char *what, id<MTLTexture> d, id<MTLTexture> m, int rev, float sx, float sy)
{
    (void)what; (void)d; (void)m; (void)rev; (void)sx; (void)sy;
}
static inline void fg_motion_result(BOOL bad) { (void)bad; }
static inline u64 fg_composite_pipeline(const u64 *o, const u64 *w, u64 at, u64 words)
{
    (void)o; (void)w; (void)at; (void)words;
    return 0;
}
static inline int fg_tail_target_write_op(id<MTLTexture> t, const u64 *w, u64 from, u64 words)
{
    (void)t; (void)w; (void)from; (void)words;
    return 0;
}
