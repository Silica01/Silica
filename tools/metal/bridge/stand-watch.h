// SILICA_METAL_STAND_MS=<ms> (diagnostics, off when unset, Metal 4 path): what the GPU stands in. When the oldest
// submission of the title has not come back <ms> after the one ahead of it did, the log gets its encoders from the last
// done one on: what the GPU's time stamps say of each, and all its programs by handle, in the order encoded. The macOS
// error for such a stop may never come, and names no program. Set, it takes the stamps at the ends of the encoders;
// SILICA_METAL_GPU_TIMES=0 beside it has the log name the programs (`compute pipeline made`). A minute into the run one
// submission that runs well is written, to show that it works; one that macOS ends is written too. A program is told as
// <handle>@<its size in groups>, an indirect one with the size that stands in its buffer at that moment.
// SILICA_METAL_STAND_EACH=1 times every program by itself, which names the one the GPU stands in but keeps programs
// from running side by side.
// SILICA_METAL_STAND_LONG_MS=<ms> beside both: a line for each program that took that long and a quarter longer than it
// ever did before.
#ifndef SILICA_STAND_WATCH_H
#define SILICA_STAND_WATCH_H

enum { SW_SLOTS = 64, SW_PROGRAMS = 8192, SW_REPORTS = 40 };
struct sw_prog { u64 pipe; uint32_t enc, runs, x, y, z; u64 from, at; }; // `from`: the buffer an indirect size is read from
struct sw_sub { u64 order, serial, sent_ns; __strong id heap; const struct gt_rec *rec; struct sw_prog *prog; int n, progs; };
static struct sw_sub sw_sub[SW_SLOTS];
static os_unfair_lock sw_lock = OS_UNFAIR_LOCK_INIT;
static u64 sw_order, sw_back_ns;
static struct sw_prog sw_now[SW_PROGRAMS]; // of what is being encoded, under the submission lock
static int sw_now_n, sw_reports;

static int sw_ms(void)
{
    static int ms = -1;
    if (ms < 0) { const char *e = getenv("SILICA_METAL_STAND_MS"); ms = e && atoi(e) > 0 ? atoi(e) : 0; }
    return ms;
}
static int sw_each(void)
{
    static int on = -1;
    if (on < 0) { const char *e = getenv("SILICA_METAL_STAND_EACH"); on = sw_ms() && e && atoi(e) > 0; }
    return on;
}
// A program bound or run in the encoder (or stretch of one) at place `enc` of the submission.
static inline void sw_note(int enc, u64 pipe, u64 x, u64 y, u64 z, u64 from, u64 at)
{
    if (!sw_ms()) return;
    struct sw_prog *l = sw_now_n ? &sw_now[sw_now_n - 1] : NULL;
    if (l && l->enc == (uint32_t)enc && l->pipe == pipe && l->x == (uint32_t)x && l->y == (uint32_t)y && l->from == from && l->at == at) { l->runs++; return; }
    if (sw_now_n < SW_PROGRAMS)
        sw_now[sw_now_n++] = (struct sw_prog){ pipe, (uint32_t)enc, 1, (uint32_t)x, (uint32_t)y, (uint32_t)z, from, at };
}
// Ahead of the commit: the answer may come before the commit returns. `rec` stays until `sw_back`.
static void sw_sent(int slot, u64 serial, id heap, const struct gt_rec *rec, int n)
{
    if (!sw_ms() || slot < 0 || slot >= SW_SLOTS) return;
    struct sw_prog *p = sw_now_n ? malloc((size_t)sw_now_n * sizeof *p) : NULL;
    if (p) memcpy(p, sw_now, (size_t)sw_now_n * sizeof *p);
    os_unfair_lock_lock(&sw_lock);
    free(sw_sub[slot].prog);
    sw_sub[slot] = (struct sw_sub){ .order = ++sw_order, .serial = serial, .sent_ns = now_ns(), .heap = heap, .rec = rec,
                                    .prog = p, .n = rec ? n : 0, .progs = p ? sw_now_n : 0 };
    os_unfair_lock_unlock(&sw_lock);
    sw_now_n = 0;
}
static void sw_long(const struct sw_sub *s);
// The answer is here: ahead of the time stamps' heap and the records going back.
static void sw_back(int slot)
{
    if (!sw_ms() || slot < 0 || slot >= SW_SLOTS) return;
    os_unfair_lock_lock(&sw_lock);
    sw_long(&sw_sub[slot]);
    free(sw_sub[slot].prog);
    sw_sub[slot] = (struct sw_sub){0};
    sw_back_ns = now_ns();
    os_unfair_lock_unlock(&sw_lock);
}
static void sw_programs(const struct sw_sub *s, int enc)
{
    int on_line = 0, told = 0;
    for (int i = 0; i < s->progs; i++) {
        if ((int)s->prog[i].enc != enc) continue;
        if (++told > 600) { fprintf(stderr, " and more"); break; }
        if (on_line++ % 16 == 0) fprintf(stderr, "%ssilica_metal: stand:     programs", told > 1 ? "\n" : "");
        const struct sw_prog *p = &s->prog[i];
        fprintf(stderr, " 0x%llx", p->pipe);
        if (p->from) {
            // Alive: the submission that reads it is not back yet.
            id<MTLBuffer> b = (__bridge id<MTLBuffer>)(void *)(uintptr_t)p->from;
            const uint32_t *v = b.storageMode == MTLStorageModeShared && b.contents && p->at + 12 <= b.length ? (const uint32_t *)((const char *)b.contents + p->at) : NULL;
            if (v) fprintf(stderr, "@[%u,%u,%u]", v[0], v[1], v[2]); else fprintf(stderr, "@[?]");
        } else if (p->x) fprintf(stderr, "@%u,%u,%u", p->x, p->y, p->z);
        if (p->runs > 1) fprintf(stderr, "*%u", p->runs);
    }
    if (told) fputc('\n', stderr);
}
static void sw_long(const struct sw_sub *s)
{
    static double from = -1, tick_ms;
    static struct { u64 pipe; double ms; } most[1024];
    if (from < 0) { const char *e = getenv("SILICA_METAL_STAND_LONG_MS"); from = e && sw_each() ? atof(e) : 0; }
    if (from <= 0 || !s->heap || s->n <= 0 || !s->progs) return;
    if (@available(macOS 26.0, *)) @autoreleasepool {
        if (!tick_ms) tick_ms = 1e3 / (double)[device queryTimestampFrequency];
        NSData *d = [(id<MTL4CounterHeap>)s->heap resolveCounterRange:NSMakeRange(0, (NSUInteger)(2 * s->n))];
        if (d.length < (NSUInteger)(16 * s->n)) return;
        const uint64_t *t = d.bytes;
        for (int i = 0, p = 0; i < s->n; i++) {
            const uint64_t begun = t[i && !s->rec[i].head ? 2 * i - 1 : 2 * i], done = t[2 * i + 1];
            while (p < s->progs && s->prog[p].enc < (uint32_t)i) p++;
            if (!begun || done <= begun || p == s->progs || s->prog[p].enc != (uint32_t)i) continue;
            const double ms = (double)(done - begun) * tick_ms;
            if (ms < from) continue;
            const u64 pipe = s->prog[p].pipe;
            unsigned k = (unsigned)((pipe * 0x9e3779b97f4a7c15ull) >> 54), tries = 0;
            while (most[k].pipe && most[k].pipe != pipe && ++tries < 1024) k = (k + 1) & 1023;
            if (tries == 1024 || ms < 1.25 * most[k].ms) continue;
            most[k].pipe = pipe; most[k].ms = ms;
            fprintf(stderr, "silica_metal: stand: took %.1f ms, encoder %d of submission %llu (serial %llu)\n", ms, i, s->order, s->serial);
            sw_programs(s, i);
        }
    }
}
static void sw_tell(const struct sw_sub *s, const char *why, u64 now, u64 from, int behind) API_AVAILABLE(macos(26.0))
{
    NSData *d = s->heap && s->n > 0 ? [(id<MTL4CounterHeap>)s->heap resolveCounterRange:NSMakeRange(0, (NSUInteger)(2 * s->n))] : nil;
    const uint64_t *t = d.length >= (NSUInteger)(16 * s->n) ? d.bytes : NULL;
    int done = 0, runs = 0, last = -1, next = 0;
    // A stretch inside an encoder starts where the one ahead ended (pieces.h).
#define SW_BEGUN(i) (t[(i) && !s->rec[i].head ? 2 * (i) - 1 : 2 * (i)])
    for (int i = 0; t && i < s->n; i++) {
        if (t[2 * i + 1]) { done++; last = i; } else if (SW_BEGUN(i)) runs++;
    }
    if (!behind && !runs) return; // ended for another's sake
    fprintf(stderr, "silica_metal: stand: %s: submission %llu (serial %llu), %.0f ms since the one ahead of it, %d sent behind it; %d encoders, %d done, %d begun%s\n",
            why, s->order, s->serial, (double)(now - from) / 1e6, behind < 0 ? 0 : behind, s->n, done, runs, t ? "" : "; no time stamps, all its programs");
    if (!t) { for (int e = 0; e <= (s->progs ? (int)s->prog[s->progs - 1].enc : -1); e++) sw_programs(s, e); return; }
    for (int i = 0; i < s->n; i++) {
        const struct gt_rec *r = &s->rec[i];
        const char *state = t[2 * i + 1] ? "done" : SW_BEGUN(i) ? "BEGUN, NOT DONE" : "not begun";
        if (t[2 * i + 1] ? i != last : !SW_BEGUN(i) && next++ >= 2) continue;
        if (r->kind) fprintf(stderr, "silica_metal: stand:   encoder %d, %s: pass %ux%u, %u draws\n", i, state, r->w, r->h, r->calls);
        else fprintf(stderr, "silica_metal: stand:   encoder %d, %s: compute, %u runs, %u copies ahead\n", i, state, r->calls, r->pre_copies);
        sw_programs(s, i);
    }
#undef SW_BEGUN
}
// macOS ended it: what ran at that moment. Ahead of `sw_back`.
static void sw_failed(int slot, long code)
{
    if (!sw_ms() || slot < 0 || slot >= SW_SLOTS || code == 4) return; // 4: ignored after an earlier one's fault
    if (@available(macOS 26.0, *)) @autoreleasepool {
        char why[64];
        snprintf(why, sizeof why, "macOS ended it (%ld)", code);
        os_unfair_lock_lock(&sw_lock);
        const struct sw_sub *s = &sw_sub[slot];
        const u64 now = now_ns(), from = s->sent_ns > sw_back_ns ? s->sent_ns : sw_back_ns;
        if (s->order && sw_reports++ < SW_REPORTS) sw_tell(s, why, now, from, 0);
        os_unfair_lock_unlock(&sw_lock);
    }
}
static void *sw_watch(void *arg)
{
    (void)arg;
    pthread_setname_np("silica stand watch");
    const u64 limit = (u64)sw_ms() * 1000000ull, began = now_ns();
    u64 told = 0;
    int times = 0, shown = 0;
    for (;;) {
        usleep(shown ? 100000 : 7000);
        if (@available(macOS 26.0, *)) @autoreleasepool {
            os_unfair_lock_lock(&sw_lock);
            const struct sw_sub *s = NULL;
            int behind = -1;
            for (int i = 0; i < SW_SLOTS; i++) {
                if (!sw_sub[i].order) continue;
                behind++;
                if (!s || sw_sub[i].order < s->order) s = &sw_sub[i];
            }
            if (s) {
                const u64 now = now_ns(), from = s->sent_ns > sw_back_ns ? s->sent_ns : sw_back_ns;
                if (s->order != told) times = 0;
                if (sw_reports < SW_REPORTS && times < 3 && now - from >= limit * (times == 0 ? 1 : times == 1 ? 3 : 10)) {
                    sw_tell(s, times ? "it still stands" : "the GPU stands", now, from, behind ? behind : -1);
                    told = s->order; times++; sw_reports++;
                } else if (!shown && now - began > 60000000000ull && s->n > 8 && now - from > 6000000ull) {
                    sw_tell(s, "a look at one that runs well", now, from, behind ? behind : -1);
                    shown = 1;
                }
            }
            os_unfair_lock_unlock(&sw_lock);
        }
    }
    return NULL;
}
static void sw_start(void)
{
    if (!sw_ms()) return;
    pthread_t t;
    if (pthread_create(&t, NULL, sw_watch, NULL)) return;
    pthread_detach(t);
    fprintf(stderr, "silica_metal: stand: a submission that does not come back within %d ms is taken apart in the log (SILICA_METAL_STAND_MS)\n", sw_ms());
}
#endif
