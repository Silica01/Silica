// SILICA_MTL4_RT_LANE (Metal 4 command path): the ray tracing structures are built beside the drawing that follows them.
//
// The builds, updates and copies of structures stood in the one order all encoders keep. So every pass after them waited,
// though the first program that traces a ray comes several milliseconds later (M5, driving: about 1.4 ms of a frame with
// one thread place in twelve filled, 6 ms ahead of the first ray). Of the title's memory only the decode and position
// passes ahead of the builds read, and they keep their place. What comes after them in a structure call touches memory of
// this layer alone. The stream marks it (K_RT_LANE), and it runs in an encoder of its own: that one waits for all before
// it like any other, but updates `rl_fence` in place of `mtl4_fence`, so the next encoder does not wait for it. These do:
// a dispatch that is given a structure (bit 32 of its header: a command ahead of it would part the indirect dispatches
// that are clamped together), whatever K_RT_JOIN stands ahead of, the next encoder of this kind, and structure work that
// is not marked.
//
// The marked parts of calls that follow each other go into one encoder, after the passes of all of them.
//
// 2: more goes beside, and what follows gets past it. The passes ahead of the builds go too, which do read the title's
// memory: what the title copies over it waits (metal/rt.rs), and the first submission after a present waits for work of
// the frame before (`rl_due`), as a new frame's skinning writes there. So do the title's transforms of distant stand-ins,
// which programs that trace read and no other. The title's fix-up of instance rotations, which stands between them and
// has nothing to do with them, goes ahead (bit 34 of a dispatch's header), or it would part the encoder in two.
// Getting past it takes two things (M5, macOS 27, tried in a program of its own):
// - A fence of its own for each encoder of the one order. Where a long encoder waited for a fence, the third update of
//   that same fence after it stood until it was done, whoever waited for it.
// - A queue has three places for compute encoders, filled in turn, and what comes to the long one's place stands behind
//   it. So an empty encoder is put there, one that nothing waits for. A compute encoder right behind another of the one
//   order goes with it and takes no place. An encoder with nothing in it at all is dropped: it updates a fence.
//
// 1: the builds alone, and nothing for getting past. 0 or unset: in their place, as before; the stream has no marks then.
// ab, ab2: changes over between 0 and 1, or 1 and 2, every SILICA_MTL4_RT_LANE_MS (2000) milliseconds and logs the time a
// frame took each way, for a clean comparison in one run.
#ifndef SILICA_RT_LANE_H
#define SILICA_RT_LANE_H

enum { RL_PARTS = 32 };           // marked parts kept for one encoder
// Under `submit_lock`.
static id<MTLFence> rl_fence;
static uint32_t rl_gen;           // the queue's generation it belongs to
static int rl_armed;              // updated by an encoder that nothing in the one order has waited for yet
static id<MTLFence> rl_empty;     // of the empty encoders; nothing waits for it
static uint32_t rl_places;        // compute places taken since the encoder that runs beside
static int rl_adjacent;           // the queue's last encoder is a compute encoder of the one order
static _Atomic int rl_due;        // a frame was presented: what comes waits for work of the frame before that still runs
enum { RL_FENCES = 256 };
static id<MTLFence> rl_ring[2][RL_FENCES]; // the one order's fences, those of render passes that wait in their pixels alone
static uint32_t rl_at[2];
// Encoders of structure work, marked parts in them, waits for one, empty encoders.
static _Atomic u64 rl_n[4];
#define RL_N(i) atomic_fetch_add_explicit(&rl_n[i], 1, memory_order_relaxed)

static int rl_mode(void)
{
    static int mode = -1;
    if (mode < 0) {
        const char *e = getenv("SILICA_MTL4_RT_LANE");
        mode = !e || !*e || !strcmp(e, "0") ? 0 : !strcmp(e, "ab") ? 3 : !strcmp(e, "ab2") ? 4 : !strcmp(e, "2") ? 2 : 1;
        if (mode) fprintf(stderr, "silica_metal: ray tracing structures are built beside the drawing (SILICA_MTL4_RT_LANE=%s)\n", e);
    }
    return mode;
}

static _Atomic int rl_now;        // the way submissions are encoded now (ab, ab2)
static int rl_on(void)
{
    int m = rl_mode();
    return m > 2 ? atomic_load_explicit(&rl_now, memory_order_relaxed) + (m == 4) : m;
}

// The fence an encoder of the one order updates; from then on the one to wait for. `which`: `rl_ring`'s.
static id<MTLFence> rl_next(id<MTLFence> __strong *fence, int which)
{
    if (rl_on() != 2) return *fence;
    uint32_t i = rl_at[which]++ % RL_FENCES;
    if (!rl_ring[which][i]) rl_ring[which][i] = [device newFence];
    if (rl_ring[which][i]) *fence = rl_ring[which][i];
    return *fence;
}

static int rl_by_size(const void *a, const void *b)
{
    float x = *(const float *)a, y = *(const float *)b;
    return x < y ? -1 : x > y;
}

// Once a presented frame, on the thread that presents; `busy_ns`: the GPU's busy time so far. The first 300 ms after a
// change are left out.
static void rl_frame(u64 busy_ns)
{
    int m = rl_mode();
    if (!m) return;
    atomic_store(&rl_due, 1);
    static u64 period, since, counted, last, busy0, n0[4], blocks;
    static float ms[1024];
    static int frames;
    if (!period) {
        const char *e = getenv("SILICA_MTL4_RT_LANE_MS");
        int v = e ? atoi(e) : 0;
        period = (u64)(v >= 600 ? v : 2000) * 1000000ull;
    }
    u64 now = now_ns();
    if (!since) { since = now; return; }
    if (!counted) {
        if (now - since < 300000000ull) return;
        counted = last = now; frames = 0; busy0 = busy_ns;
        for (int i = 0; i < 4; i++) n0[i] = atomic_load(&rl_n[i]);
        return;
    }
    if (frames < 1024) ms[frames] = (float)(now - last) / 1e6f;
    frames++; last = now;
    if (now - since < period) return;
    int way = rl_on(), kept = frames < 1024 ? frames : 1024;
    double f = (double)frames, mean = (double)(now - counted) / 1e6 / f;
    qsort(ms, (size_t)kept, sizeof ms[0], rl_by_size);
    fprintf(stderr, "silica_metal: rt lane block %llu %s: %d frames, %.3f ms a frame, median %.3f, gpu busy %.3f ms; a frame: %.2f encoders beside, "
            "%.2f parts in them, %.2f waits, %.2f empty ones\n", blocks++, way == 2 ? "wide" : way ? "on" : "off", frames, mean, ms[kept / 2], (double)(busy_ns - busy0) / 1e6 / f,
            (double)(atomic_load(&rl_n[0]) - n0[0]) / f, (double)(atomic_load(&rl_n[1]) - n0[1]) / f, (double)(atomic_load(&rl_n[2]) - n0[2]) / f,
            (double)(atomic_load(&rl_n[3]) - n0[3]) / f);
    since = now; counted = 0;
    if (m > 2) atomic_store(&rl_now, !atomic_load(&rl_now));
}
#endif
