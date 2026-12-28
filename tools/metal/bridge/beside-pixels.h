// SILICA_MTL4_BESIDE_PIXELS (Metal 4 command path): the title's compute work starts while pixels of the passes before it
// are still being drawn, where nothing says that it has to wait.
//
// Every compute encoder waited for all render passes before it. The title states what depends on what: a compute program
// that reads a target, or writes what a pixel program read, has a barrier between the two. Without one the console starts
// it at once. Here it waits for the pixels when
// - a barrier with drawing before it and compute, copies or structures after it stands in the stream (or a full one),
// - an `ExecuteCommandLists` begins (everything before is done then),
// - a pass wrote to anything but its targets (program_uses.rs; a pass that says nothing counts as one that writes),
// - the work is not the title's own dispatch: copies, upscalers, generated frames and whatever else this layer adds.
// It waits for all compute work before it as ever, and so do later passes for it. A reason that comes up while such an
// encoder is open ends it, and the next one waits. (A queue barrier in the open one held all of it back, what was
// encoded before the barrier too: own test on an M5, 28 Dec.)
//
// 1: on. 0 or unset: as before. ab: changes over every SILICA_MTL4_BESIDE_PIXELS_MS (3000) milliseconds in the order off,
// on, on, off and logs the time a frame took each way, for a clean comparison in one run.
#ifndef SILICA_BESIDE_PIXELS_H
#define SILICA_BESIDE_PIXELS_H

// Under `submit_lock`.
static int bp_due = 1;  // the next compute encoder waits for the pixels before it
static int bp_open;     // the open compute encoder has not waited for them
static int bp_title;    // what is being encoded is the title's own dispatch
static int bp_both;     // compute work ran beside pixels: who waits for one fence alone would miss one of the two
// Compute encoders that did not wait, those that waited after all, those that waited from the start.
static _Atomic u64 bp_n[3];
#define BP_N(i) atomic_fetch_add_explicit(&bp_n[i], 1, memory_order_relaxed)

static int bp_mode(void)
{
    static int mode = -1;
    if (mode < 0) {
        const char *e = getenv("SILICA_MTL4_BESIDE_PIXELS");
        mode = !e || !*e || !strcmp(e, "0") ? 0 : !strcmp(e, "ab") ? 2 : 1;
        if (mode) fprintf(stderr, "silica_metal: compute work runs beside the pixels before it (SILICA_MTL4_BESIDE_PIXELS=%s)\n", e);
    }
    return mode;
}

static _Atomic int bp_now;        // the way submissions are encoded now (ab)
static int bp_on(void)
{
    int m = bp_mode();
    return m == 2 ? atomic_load_explicit(&bp_now, memory_order_relaxed) : m;
}

// A barrier as recorded (bits as Stream::barrier_scoped): is it about work after drawing?
static int bp_asks(u64 f, int all) { return all || (f >> 11 & 1) || ((f & 8ULL) && (f & (16ULL | 32ULL | 64ULL))); }

static int bp_by_size(const void *a, const void *b)
{
    float x = *(const float *)a, y = *(const float *)b;
    return x < y ? -1 : x > y;
}

// Once a presented frame, on the thread that presents; `busy_ns`: the GPU's busy time so far. The first 300 ms after a
// change are left out.
static void bp_frame(u64 busy_ns)
{
    int m = bp_mode();
    if (!m) return;
    static u64 period, since, counted, last, busy0, n0[3], blocks;
    static float ms[1024];
    static int frames;
    if (!period) {
        const char *e = getenv("SILICA_MTL4_BESIDE_PIXELS_MS");
        int v = e ? atoi(e) : 0;
        period = (u64)(v >= 600 ? v : 3000) * 1000000ull;
    }
    u64 now = now_ns();
    if (!since) { since = now; return; }
    if (!counted) {
        if (now - since < 300000000ull) return;
        counted = last = now; frames = 0; busy0 = busy_ns;
        for (int i = 0; i < 3; i++) n0[i] = atomic_load(&bp_n[i]);
        return;
    }
    if (frames < 1024) ms[frames] = (float)(now - last) / 1e6f;
    frames++; last = now;
    if (now - since < period) return;
    int kept = frames < 1024 ? frames : 1024;
    double f = (double)frames, mean = (double)(now - counted) / 1e6 / f;
    qsort(ms, (size_t)kept, sizeof ms[0], bp_by_size);
    fprintf(stderr, "silica_metal: beside pixels block %llu on=%d frames=%d frame_ms=%.3f median_ms=%.3f busy_ms=%.3f free=%.2f late=%.2f waited=%.2f\n",
            blocks, bp_on(), frames, mean, ms[kept / 2], (double)(busy_ns - busy0) / 1e6 / f,
            (double)(atomic_load(&bp_n[0]) - n0[0]) / f, (double)(atomic_load(&bp_n[1]) - n0[1]) / f, (double)(atomic_load(&bp_n[2]) - n0[2]) / f);
    since = now; counted = 0; blocks++;
    if (m == 2) atomic_store(&bp_now, (blocks & 3) == 1 || (blocks & 3) == 2);
}
#endif
