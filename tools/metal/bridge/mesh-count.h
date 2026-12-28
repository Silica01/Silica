// SILICA_METAL_MESH_COUNT=1 (diagnostics, off when unset, Metal 4 path): how many mesh groups the title's draws hold. The
// group counts of indirect draws are known to the GPU alone; the pass that checks them leaves them in shared memory, and
// they are read there once the submission is done. Every 10 s a line for each kind of pass: the world (five colour targets
// or more), depth alone, the rest.
#ifndef SILICA_MESH_COUNT_H
#define SILICA_MESH_COUNT_H

enum { MC_KINDS = 3, MC_WORDS = 11 };
// Indirect records, groups in them, records with 0, 1, 2-4, 5-16, 17-64 and more groups; direct draws, their groups; passes.
static _Atomic u64 mc_n[MC_KINDS][MC_WORDS];
static _Atomic u64 mc_missed; // records whose submission failed, or that read as no count
static int mc_kind;

static int mc_on(void)
{
    static int on = -1;
    if (on < 0) { const char *e = getenv("SILICA_METAL_MESH_COUNT"); on = e && *e == '1'; }
    return on;
}

// The kind of the pass with operands `o` (K_PASS).
static int mc_pass(const u64 *o)
{
    int colours = 0;
    for (int i = 0; i < 8; i++) colours += o[5 * i] != 0;
    return colours >= 5 ? 0 : !colours && o[40] ? 1 : 2;
}

// The records `jobs` (struct clamp_job, whose last word holds the kind) had written into `bytes`, once they are.
static void mc_read(const uint8_t *bytes, u64 size, u64 jobs, u64 count)
{
    for (u64 j = 0; j < count; j++) {
        const uint32_t *job = (const uint32_t *)(bytes + jobs + 48 * j); // out_off, kind, stride, records from word 4 on
        const uint32_t out = job[4], records = job[7], kind = job[11];
        if (job[5] != 3 || kind >= MC_KINDS) continue;
        if (records > 1 << 16 || (u64)out + records * 20ull > size) { atomic_fetch_add(&mc_missed, 1); continue; }
        for (uint32_t r = 0; r < records; r++) {
            const uint32_t *d = (const uint32_t *)(bytes + out + 20 * r);
            const u64 g = (u64)d[0] * d[1] * d[2];
            if (g > 65535) { atomic_fetch_add(&mc_missed, 1); continue; }
            atomic_fetch_add_explicit(&mc_n[kind][0], 1, memory_order_relaxed);
            atomic_fetch_add_explicit(&mc_n[kind][1], g, memory_order_relaxed);
            atomic_fetch_add_explicit(&mc_n[kind][!g ? 2 : g == 1 ? 3 : g <= 4 ? 4 : g <= 16 ? 5 : g <= 64 ? 6 : 7], 1, memory_order_relaxed);
        }
    }
}

static void mc_direct(u64 groups)
{
    atomic_fetch_add_explicit(&mc_n[mc_kind][8], 1, memory_order_relaxed);
    atomic_fetch_add_explicit(&mc_n[mc_kind][9], groups, memory_order_relaxed);
}

// Once a frame.
static void mc_frame(void)
{
    static u64 frames, since;
    if (!mc_on()) return;
    const u64 now = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    if (!since) since = now;
    frames++;
    if (now - since < 10000000000ull) return;
    static const char *names[MC_KINDS] = {"the world", "depth alone", "the rest"};
    for (int k = 0; k < MC_KINDS; k++) {
        double n[MC_WORDS];
        for (int i = 0; i < MC_WORDS; i++) n[i] = (double)atomic_exchange(&mc_n[k][i], 0) / frames;
        fprintf(stderr, "silica_metal: mesh count, a frame, %s: %.1f passes; %.0f indirect draws of %.0f groups, with 0: %.0f, 1: %.0f, 2-4: %.0f, "
            "5-16: %.0f, 17-64: %.0f, more: %.0f; %.0f direct draws of %.0f groups\n", names[k], n[10], n[0], n[1], n[2], n[3], n[4], n[5], n[6], n[7], n[8], n[9]);
    }
    fprintf(stderr, "silica_metal: mesh count: %llu frames, %llu records not read\n", frames, (u64)atomic_exchange(&mc_missed, 0));
    frames = 0; since = now;
}
#endif
