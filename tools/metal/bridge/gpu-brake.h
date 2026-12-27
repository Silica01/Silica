// SILICA_GPU_BRAKE_HINT (on unless 0): says so when macOS slows the GPU down for the heat of the processor's fast cores.
//
// A hot chip has to give way somewhere. On an M5 it was the fast cores after some starts of the Mac (GPU at 1520 to
// 1620 MHz, 40.6 ms a frame) and the GPU after others (1080 to 1240 MHz, 48.5 ms); only a restart of the Mac was seen to
// change it. macOS names what holds the GPU's clock in its power controller's states: FAST_DIE is the second case.
//
// Every 5 s the time in each state is read on a queue of its own (0.4 ms, no rights needed; the library is Apple's own
// and not documented, so it is looked up while running and nothing happens without it). When the GPU was busy and
// FAST_DIE held it for a minute, a notice shows for 20 s, once a run. The log has a line whenever the minute's holder
// changes. SILICA_GPU_BRAKE_HINT=test shows the notice after the first reading, whatever holds the GPU.
//
// The upper part is used by test-gpu-brake.m too.
#include <dlfcn.h>
#include <dispatch/dispatch.h>

enum { GB_EVERY_S = 5, GB_READINGS = 12, GB_NEEDED = 11, GB_NAME = 16, GB_W = 470, GB_H = 72 };

// One reading: the part of the time the GPU was busy, and what held its clock for most of the busy time.
struct gb_reading { double busy, held; char by[GB_NAME]; };
// The last minute's readings.
struct gb_minute { struct gb_reading r[GB_READINGS]; unsigned n; };

static void gb_add(struct gb_minute *m, const struct gb_reading *r) { m->r[m->n++ % GB_READINGS] = *r; }

// What held the clock in most of the minute's busy readings; empty while there is no full minute, or no load in it.
static const char *gb_holder(const struct gb_minute *m)
{
    if (m->n < GB_READINGS) return "";
    const char *best = "";
    int most = 0, busy = 0;
    for (int i = 0; i < GB_READINGS; i++) {
        if (m->r[i].busy < 0.6) continue;
        busy++;
        int same = 0;
        for (int j = 0; j < GB_READINGS; j++) same += m->r[j].busy >= 0.6 && !strcmp(m->r[i].by, m->r[j].by);
        if (same > most) most = same, best = m->r[i].by;
    }
    return busy >= GB_NEEDED ? best : "";
}

// Whether the heat of the fast cores held the busy GPU for the whole minute (one reading may differ).
static int gb_braked(const struct gb_minute *m)
{
    int held = 0;
    if (m->n < GB_READINGS) return 0;
    for (int i = 0; i < GB_READINGS; i++) held += m->r[i].busy >= 0.6 && m->r[i].held >= 0.5 && !strcmp(m->r[i].by, "FAST_DIE");
    return held >= GB_NEEDED;
}

// The notice as commands for panel-draw.h, GB_W by GB_H points. `lang`: en, de or fr (the launcher's SILICA_LANG).
static NSString *gb_commands(const char *lang)
{
    NSString *head = @"macOS is slowing the GPU down because of heat", *body = @"The game runs slower than it could. Restarting the Mac can help.";
    if (lang && !strcmp(lang, "de"))
        head = @"macOS bremst gerade die GPU wegen Hitze", body = @"Das Spiel läuft langsamer, als es könnte. Ein Neustart des Macs kann helfen.";
    else if (lang && !strcmp(lang, "fr"))
        head = @"macOS ralentit le GPU à cause de la chaleur", body = @"Le jeu est plus lent qu’il ne pourrait l’être. Redémarrer le Mac peut aider.";
    return [NSString stringWithFormat:@"C 0 0 %d %d 9\nR 0 0 %d %d 0 1B032DEC 1B032DEC\nR 0 0 4 %d 0 FF4F8FFF FFB040FF\nU\n"
                                       "T 20 30 %d 16 1 0 FFF4EAFF|%@\nT 20 53 %d 12 0 0 C7B0E3FF|%@\n",
                                      GB_W, GB_H, GB_W, GB_H, GB_H, GB_W - 36, head, GB_W - 36, body];
}

// Apple's reader of the chip's counters.
static struct {
    void *subscription;
    CFMutableDictionaryRef channels;
    CFDictionaryRef last;
    CFDictionaryRef (*sample)(void *, CFMutableDictionaryRef, CFTypeRef);
    CFDictionaryRef (*delta)(CFDictionaryRef, CFDictionaryRef, CFTypeRef);
    CFStringRef (*channel)(CFDictionaryRef), (*state)(CFDictionaryRef, int32_t);
    int32_t (*states)(CFDictionaryRef);
    int64_t (*residency)(CFDictionaryRef, int32_t);
} gb;

static int gb_open(void)
{
    void *lib = dlopen("/usr/lib/libIOReport.dylib", RTLD_LAZY);
    if (!lib) return 0;
    CFDictionaryRef (*group)(CFStringRef, CFStringRef, uint64_t, uint64_t, uint64_t) = dlsym(lib, "IOReportCopyChannelsInGroup");
    void *(*subscribe)(void *, CFMutableDictionaryRef, CFMutableDictionaryRef *, uint64_t, CFTypeRef) = dlsym(lib, "IOReportCreateSubscription");
    gb.sample = dlsym(lib, "IOReportCreateSamples");
    gb.delta = dlsym(lib, "IOReportCreateSamplesDelta");
    gb.channel = dlsym(lib, "IOReportChannelGetChannelName");
    gb.state = dlsym(lib, "IOReportStateGetNameForIndex");
    gb.states = dlsym(lib, "IOReportStateGetCount");
    gb.residency = dlsym(lib, "IOReportStateGetResidency");
    if (!group || !subscribe || !gb.sample || !gb.delta || !gb.channel || !gb.state || !gb.states || !gb.residency) return 0;
    CFDictionaryRef found = group(CFSTR("GPU Stats"), NULL, 0, 0, 0);
    if (!found) return 0;
    NSMutableDictionary *want = CFBridgingRelease(CFDictionaryCreateMutableCopy(NULL, 0, found));
    CFRelease(found);
    NSMutableArray *keep = [NSMutableArray array];
    for (id c in want[@"IOReportChannels"])
        if ([(__bridge NSString *)gb.channel((__bridge CFDictionaryRef)c) isEqual:@"PWRCTRL"]) [keep addObject:c];
    if (!keep.count) return 0;
    want[@"IOReportChannels"] = keep;
    gb.subscription = subscribe(NULL, (__bridge CFMutableDictionaryRef)want, &gb.channels, 0, NULL);
    if (gb.subscription) gb.last = gb.sample(gb.subscription, gb.channels, NULL);
    return gb.last != NULL;
}

// What happened since the last call. 0: nothing to be read.
static int gb_read(struct gb_reading *out)
{
    CFDictionaryRef now = gb.sample(gb.subscription, gb.channels, NULL);
    if (!now) return 0;
    NSDictionary *d = CFBridgingRelease(gb.delta(gb.last, now, NULL));
    CFRelease(gb.last);
    gb.last = now;
    *out = (struct gb_reading){ 0 };
    int64_t all = 0, off = 0, most = 0;
    for (id o in d[@"IOReportChannels"]) {
        CFDictionaryRef c = (__bridge CFDictionaryRef)o;
        for (int32_t i = 0, n = gb.states(c); i < n; i++) {
            int64_t t = gb.residency(c, i);
            NSString *name = (__bridge NSString *)gb.state(c, i);
            all += t;
            if ([name hasPrefix:@"IDLE"] || [name isEqual:@"STANDBY"]) { off += t; continue; }
            if (t > most) most = t, strlcpy(out->by, name.UTF8String ?: "?", GB_NAME);
        }
    }
    if (all <= 0) return 0;
    out->busy = (double)(all - off) / (double)all;
    out->held = all > off ? (double)most / (double)(all - off) : 0;
    return 1;
}

#ifndef GPU_BRAKE_TEST
static _Atomic u64 gb_until;        // the notice shows until then; 0: none
static _Atomic unsigned gb_target_h; // the last drawable's height
static os_unfair_lock gb_lock = OS_UNFAIR_LOCK_INIT;
static NSMutableData *gb_ready;
static size_t gb_ready_w, gb_ready_h;

static void gb_show(void)
{
    double scale = MAX(atomic_load_explicit(&gb_target_h, memory_order_relaxed) / 1080.0, 0.85);
    size_t w = (size_t)lround(GB_W * scale), h = (size_t)lround(GB_H * scale);
    NSData *text = [gb_commands(getenv("SILICA_LANG")) dataUsingEncoding:NSUTF8StringEncoding];
    NSMutableData *drawn = panel_draw(text.bytes, text.length, w, h, scale);
    if (!drawn) return;
    os_unfair_lock_lock(&gb_lock);
    gb_ready = drawn;
    gb_ready_w = w;
    gb_ready_h = h;
    os_unfair_lock_unlock(&gb_lock);
    atomic_store_explicit(&gb_until, now_ns() + 20000000000ull, memory_order_release);
}

static void gb_start(void)
{
    const char *e = getenv("SILICA_GPU_BRAKE_HINT");
    if (e && !strcmp(e, "0")) return;
    int test = e && !strcmp(e, "test");
    dispatch_queue_t queue = dispatch_queue_create("silica.gpu-brake", dispatch_queue_attr_make_with_qos_class(DISPATCH_QUEUE_SERIAL, QOS_CLASS_UTILITY, 0));
    static dispatch_source_t timer;
    timer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0, 0, queue);
    dispatch_source_set_timer(timer, dispatch_time(DISPATCH_TIME_NOW, 0), GB_EVERY_S * NSEC_PER_SEC, NSEC_PER_SEC / 2);
    dispatch_source_set_event_handler(timer, ^{
        static int state; // 0: not opened, 1: reads
        static int shown;
        static struct gb_minute minute;
        static char said[GB_NAME];
        @autoreleasepool {
            if (!state) {
                if (gb_open()) { state = 1; return; }
                fprintf(stderr, "silica_metal: what holds the GPU's clock cannot be read here (SILICA_GPU_BRAKE_HINT)\n");
                dispatch_source_cancel(timer);
                return;
            }
            struct gb_reading r;
            if (!gb_read(&r)) return;
            gb_add(&minute, &r);
            const char *by = gb_holder(&minute);
            if (*by && strcmp(by, said)) {
                strlcpy(said, by, sizeof said);
                fprintf(stderr, "silica_metal: the GPU's clock was held by %s over the last minute (SILICA_GPU_BRAKE_HINT)\n", by);
            }
            if (!shown && (test || gb_braked(&minute))) {
                shown = 1;
                fprintf(stderr, "silica_metal: notice shown: %s (SILICA_GPU_BRAKE_HINT)\n",
                        test ? "a test" : "macOS slows the GPU down for the heat of the fast cores; a restart of the Mac can help");
                gb_show();
            }
        }
    });
    dispatch_resume(timer);
}

// Called for every picture shown, on the presenting thread: the notice, in the middle of the top.
static void gb_draw(id<MTLRenderCommandEncoder> encoder, id<MTLTexture> target)
{
    static dispatch_once_t once;
    static id<MTLTexture> tex;
    dispatch_once(&once, ^{ gb_start(); });
    atomic_store_explicit(&gb_target_h, (unsigned)target.height, memory_order_relaxed);
    u64 until = atomic_load_explicit(&gb_until, memory_order_acquire);
    if (!until) return;
    os_unfair_lock_lock(&gb_lock);
    NSMutableData *ready = gb_ready;
    size_t w = gb_ready_w, h = gb_ready_h;
    gb_ready = nil;
    os_unfair_lock_unlock(&gb_lock);
    if (ready) {
        MTLTextureDescriptor *d = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatBGRA8Unorm width:w height:h mipmapped:NO];
        d.usage = MTLTextureUsageShaderRead;
        d.storageMode = MTLStorageModeShared;
        tex = [device newTextureWithDescriptor:d];
        [tex replaceRegion:MTLRegionMake2D(0, 0, w, h) mipmapLevel:0 withBytes:ready.bytes bytesPerRow:w * 4];
        if (tex && mtl4_present_on()) make_resident(tex);
    }
    if (now_ns() >= until) {
        if (tex) defer_unresident(tex);
        tex = nil;
        atomic_store_explicit(&gb_until, 0, memory_order_relaxed);
        return;
    }
    if (tex) draw_panel(encoder, target, panel_pipeline, tex, floorf(((float)target.width - (float)tex.width) * 0.5f), roundf(12.0f * (float)tex.height / GB_H));
}
#endif
