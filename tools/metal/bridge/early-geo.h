// SILICA_MTL4_EARLY_GEO (Metal 4 command path): the geometry of a render pass starts while earlier passes still run.
//
// Every encoder used to wait for everything before it, with all of its stages. The pixels and the compute work still
// do: they stay in the recorded order. But a pass's vertex, object and mesh stages only fill the tiler; what they
// read is written by earlier compute or copies, and the title says so with a barrier that names those stages. So they
// wait only when such a barrier (or work of our own they read) is due, by a queue barrier, which holds for every later
// pass too. On the M5 this lets small depth passes run beside the pixels and compute before them.
//
// 1: on. 0 or unset: as before. ab: changes over every SILICA_MTL4_EARLY_GEO_SECS (10) seconds and logs the time a
// frame took each way, for a clean comparison in one run.
//
// Which passes wait: a title barrier names buffers (bit 9) or textures (bit 10). One about textures holds up only the
// geometry of a pass whose vertex, object or mesh programs read a texture at all, and in one about buffers the pixels
// count only when a pass since wrote to anything but its targets: both stand in the pass's header (program_uses.rs).
// The small dispatches that cut a pass's indirect draws to their real number run in an encoder of their own, which
// waits only for what a barrier says those arguments come from; the geometry waits for that encoder by `eg_args_fence`.
//
// `eg_did`: stages that ran since geometry last waited for them. `eg_due`: those of them the next pass's geometry has
// to wait for, `eg_due_tex` if it reads textures, `eg_due_args` the next arguments. All are kept with the switch off
// as well, so that it can change over in a run. Under `submit_lock`.
static NSUInteger eg_did, eg_due, eg_due_tex, eg_due_args; // MTLStages
static int eg_wrote = 3;          // a pass wrote buffers since geometry (1), since arguments (2) last waited for passes
static int eg_pass_tex = 1, eg_pass_writes = 1; // the open pass
static int eg_why;                // what `eg_due` is from: 1 buffers named by the title, 2 a submission's start,
                                  // 4 a barrier about everything, 8 our own work
static int eg_was;
static id<MTLFence> eg_args_fence;
static int eg_args_armed;
static uint32_t eg_args_gen;
// Counted alone, for what could overlap next: whether the title's compute waits for the pixels before it by a
// barrier of the title's, and a pass's pixels for the compute before them.
static int eg_px_ran, eg_px_asked, eg_co_ran, eg_co_asked, eg_co_open;

static int eg_mode(void)
{
    static int mode = -1;
    if (mode < 0) {
        const char *e = getenv("SILICA_MTL4_EARLY_GEO");
        mode = !e || !*e || !strcmp(e, "0") ? 0 : !strcmp(e, "ab") ? 2 : 1;
        if (mode) fprintf(stderr, "silica_metal: a pass's geometry starts early (SILICA_MTL4_EARLY_GEO=%s)\n", e);
    }
    return mode;
}

static u64 eg_period_ns(void)
{
    static u64 ns;
    if (!ns) {
        const char *e = getenv("SILICA_MTL4_EARLY_GEO_SECS");
        int s = e ? atoi(e) : 0;
        ns = (u64)(s > 2 ? s : 10) * 1000000000ull;
    }
    return ns;
}

static _Atomic int eg_now = -1;           // the way frames are encoded now (ab)
static _Atomic u64 eg_busy_ns;            // GPU time of the title's submissions, overlaps counted once
// Passes: all, geometry free, after compute, after pixels, after both; argument encoders of their own. Then compute
// encoders with work of the title after pixels, those with no barrier between; passes after such compute, those with no
// barrier between. Then the passes that wait: for buffers the title named, for textures, for a barrier about everything,
// for our own work; those the pass's programs let go; and those at a submission's start.
#define EG_COUNTS 16
static _Atomic u64 eg_n[EG_COUNTS];
#define EG_N(i) atomic_fetch_add_explicit(&eg_n[i], 1, memory_order_relaxed)

static int eg_on(void)
{
    int m = eg_mode();
    return m == 2 ? atomic_load_explicit(&eg_now, memory_order_relaxed) == 1 : m;
}

// One submission's GPU time, on the feedback handler's thread.
static void eg_gpu(double from, double to)
{
    if (!(eg_mode() || rl_mode()) || !(to > from) || to - from > 60.0) return; // rt-lane.h compares by it too
    static os_unfair_lock lock = OS_UNFAIR_LOCK_INIT;
    static double seen;
    os_unfair_lock_lock(&lock);
    double start = from > seen ? from : seen;
    if (to > start) { atomic_fetch_add(&eg_busy_ns, (u64)((to - start) * 1e9)); seen = to; }
    os_unfair_lock_unlock(&lock);
}

// Once a presented frame, on the thread that presents. The first two seconds after a change are left out.
static void eg_frame(void)
{
    int m = eg_mode();
    if (!m) return;
    static u64 since, counted, frames, busy0;
    static double sum_ms[2], sum_busy[2];
    static u64 sum_n[2], n0[EG_COUNTS];
    u64 now = now_ns();
    int way = eg_on() ? 1 : 0;
    if (!since) {
        since = now;
        if (m == 2) atomic_store(&eg_now, 0);
        return;
    }
    if (!counted) {
        if (now - since < 2000000000ull) return;
        counted = now; frames = 0; busy0 = atomic_load(&eg_busy_ns);
        for (int i = 0; i < EG_COUNTS; i++) n0[i] = atomic_load(&eg_n[i]);
        return;
    }
    frames++;
    if (now - since < eg_period_ns()) return;
    double ms = (double)(now - counted) / 1e6, busy = (double)(atomic_load(&eg_busy_ns) - busy0) / 1e6;
    sum_ms[way] += ms; sum_busy[way] += busy; sum_n[way] += frames;
    double f = (double)frames;
#define EG_F(i) ((double)(atomic_load(&eg_n[i]) - n0[i]) / f)
    fprintf(stderr, "silica_metal: early geometry %s: %llu frames, %.2f ms a frame, gpu busy %.2f ms; a frame's passes %.0f, "
            "geometry free %.0f, after compute %.0f, after pixels %.0f, after both %.0f; waits for named buffers %.0f, "
            "textures %.0f, everything %.0f, a submission's start %.0f, our own work %.0f; let go by its programs %.0f; own argument encoders %.0f; "
            "compute after pixels %.0f, %.0f of them unasked; pixels after compute %.0f, %.0f of them unasked",
            way ? "on" : "off", frames, ms / f, busy / f, EG_F(0), EG_F(1), EG_F(2), EG_F(3), EG_F(4), EG_F(10), EG_F(11),
            EG_F(12), EG_F(15), EG_F(13), EG_F(14), EG_F(5), EG_F(6), EG_F(7), EG_F(8), EG_F(9));
#undef EG_F
    if (m == 2 && sum_n[0] && sum_n[1])
        fprintf(stderr, "; so far off %.2f / %.2f ms, on %.2f / %.2f ms", sum_ms[0] / sum_n[0], sum_busy[0] / sum_n[0],
                sum_ms[1] / sum_n[1], sum_busy[1] / sum_n[1]);
    fprintf(stderr, "\n");
    since = now; counted = 0;
    if (m == 2) atomic_store(&eg_now, !way);
}
