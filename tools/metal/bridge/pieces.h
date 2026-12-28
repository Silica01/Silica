// SILICA_METAL_PIECES=<file> (diagnostics, off when unset, Metal 4 path): which programs the title's work on the GPU is
// and how long each takes where it stands. For 200 ms every 5 s (SILICA_METAL_PIECES_EVERY=<ms>) the time stamps are
// written, in turn
//   1  at the ends of each encoder, as it runs anyway;
//   2  also inside a compute encoder, ahead of each barrier: what runs side by side stays together;
//   3  also where the program changes without a barrier.
// 2 and 3 cost time themselves; 1 tells how much. With SILICA_METAL_GPU_TIMES=0 set too, the log names the programs
// (`compute pipeline made`). A line for each timed stretch, ticks of the device's time stamp clock:
//   <how> <submission> <index> <c|r> <1 where an encoder starts> <start> <end> <dispatches or draws>
//   <groups x,y,z or the pass's w,h,0> <threads x,y,z> <programs> <the first eight>
// A render pass has in place of the threads: the indirect draws in it, the first colour target's format and
//   <colour targets> + 256 * <a bit for each loaded> + 65536 * <the depth's format> + 2^28 if that is loaded,
// and in the second way, at the end of the line, v<when its geometry was done>.
#ifndef SILICA_PIECES_H
#define SILICA_PIECES_H

static FILE *pc_file;
static int pc_on(void)
{
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        const char *e = getenv("SILICA_METAL_PIECES");
        if (!e || !*e) return;
        pc_file = fopen(e, "w");
        if (pc_file) setvbuf(pc_file, NULL, _IOFBF, 1 << 20);
        fprintf(stderr, "silica_metal: pieces of the GPU's work are written to %s\n", pc_file ? "the file asked for" : "nothing, the file would not open");
    });
    return pc_file != NULL;
}
// SILICA_METAL_WORK_ORDER (the recording side, metal/work_order.rs): bits 40-63 of a command's header number it, bits
// 36-37 say how it is timed, in place of the clock. A line then ends in i<first number>-<last number in it>.
static __thread int pc_asked;
static int pc_numbered(void)
{
    static int on = -1;
    if (on < 0) { const char *e = getenv("SILICA_METAL_WORK_ORDER"); on = e && *e; }
    return on;
}
static void pc_look(const u64 *w, u64 words)
{
    if (!pc_numbered()) return;
    pc_asked = 0;
    for (u64 i = 0; i < words; i += w[i] >> 16 & 0xffff) {
        if (w[i] >> 40) { pc_asked = (int)(w[i] >> 36 & 3); return; }
        if (!(w[i] >> 16 & 0xffff)) return;
    }
}
static inline void pc_number(struct gt_rec *r, u64 n)
{
    if (!r || !n) return;
    if (!r->id0) r->id0 = (uint32_t)n;
    r->id1 = (uint32_t)n;
}
// How this moment is timed: 0 not at all.
static int pc_how(void)
{
    if (pc_numbered()) return pc_asked;
    static u64 every;
    if (!every) { const char *e = getenv("SILICA_METAL_PIECES_EVERY"); every = e && atoi(e) >= 200 ? (u64)atoi(e) : 5000; }
    const u64 ms = now_ns() / 1000000ull;
    return ms % every < 200 ? 1 + (int)(ms / every % 3) : 0;
}
// Keeps the first eight programs of a stretch.
static inline void pc_note(struct gt_rec *r, u64 pipe)
{
    if (r->calls && r->last_pipe == pipe) return;
    if (r->nrp < 8) r->rp[r->nrp] = pipe;
    r->nrp++;
}
// A render pass's programs in the order bound, and what it draws to (`o`: the pass's command).
static inline void pc_bind(struct gt_rec *r, u64 pipe)
{
    if (r->nrp && r->last_pipe == pipe) return;
    r->last_pipe = pipe;
    if (r->nrp < 8) r->rp[r->nrp] = pipe;
    r->nrp++;
}
static void pc_targets(struct gt_rec *r, const u64 *o)
{
    for (int i = 0; i < 8; i++) {
        const u64 *c = o + 5 * i;
        if (!c[0]) continue;
        if (!r->ty) r->ty = (uint32_t)((__bridge id<MTLTexture>)(void *)(uintptr_t)c[0]).pixelFormat;
        r->tz += 1;
        if ((c[2] & 0xff) % 3 == 0) r->tz |= 256u << i;
    }
    if (o[40]) r->tz |= (uint32_t)((__bridge id<MTLTexture>)(void *)(uintptr_t)o[40]).pixelFormat << 16 | ((o[42] & 0xff) % 3 == 0 ? 1u << 28 : 0);
}
// The stamps after the passes' geometry, for the call of `pc_write` that follows on this thread.
static __thread const uint64_t *pc_geometry;
static void pc_write(const uint64_t *t, const struct gt_rec *rec, int n)
{
    static _Atomic u64 subs;
    const u64 sub = atomic_fetch_add(&subs, 1);
    static os_unfair_lock lock = OS_UNFAIR_LOCK_INIT;
    os_unfair_lock_lock(&lock);
    if (@available(macOS 26.0, *)) if (!sub) fprintf(pc_file, "ticks a second %llu\n", (u64)[device queryTimestampFrequency]);
    for (int i = 0; i < n; i++) {
        const struct gt_rec *r = &rec[i];
        // A stretch inside an encoder starts where the one ahead ended.
        const uint64_t from = r->head || !i ? t[2 * i] : t[2 * i - 1], to = t[2 * i + 1];
        if (r->kind == 0)
            fprintf(pc_file, "%d %llu %d c %d %llu %llu %u %u,%u,%u %u,%u,%u %u", r->how, sub, i, r->head, (u64)from, (u64)to,
                    r->calls, r->gx, r->gy, r->gz, r->tx, r->ty, r->tz, r->nrp);
        else
            fprintf(pc_file, "%d %llu %d r %d %llu %llu %u %u,%u,0 %u,%u,%u %u", r->how, sub, i, r->head & 1, (u64)from, (u64)to,
                    r->calls, r->w, r->h, r->tx, r->ty, r->tz, r->nrp);
        for (uint32_t k = 0; k < r->nrp && k < 8; k++) fprintf(pc_file, " %llx", r->rp[k]);
        if (r->head & 2 && pc_geometry) fprintf(pc_file, " v%llu", (u64)pc_geometry[i]);
        if (r->id0) fprintf(pc_file, " i%u-%u", r->id0, r->id1);
        fputc('\n', pc_file);
    }
    static u64 flushed;
    if (now_ns() - flushed > 2000000000ull) { flushed = now_ns(); fflush(pc_file); }
    os_unfair_lock_unlock(&lock);
}
#endif
