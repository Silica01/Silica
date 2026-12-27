// Tests gpu-brake.h without the game:
//   clang -fobjc-arc -framework Foundation tools/metal/bridge/test-gpu-brake.m -o /tmp/brake
//   /tmp/brake                      the judgement on made-up minutes
//   /tmp/brake replay <recording>   on a recording, one reading of 5 s a line: time, MHz, busy in %, holder
//   /tmp/brake live <readings>      what holds this Mac's GPU now, a reading a second
//   /tmp/brake say en|de|fr         the notice's commands, for test-panel-draw.m (470 by 72 points)
#import <Foundation/Foundation.h>
#include <unistd.h>
#define GPU_BRAKE_TEST
#include "gpu-brake.h"

static int failed;
// A minute of `n` readings held by `by`, then `odd` readings of `other` at `busy`.
static void expect(const char *what, int n, const char *by, double held, int odd, const char *other, double busy, int braked, const char *holder)
{
    struct gb_minute m = { 0 };
    for (int i = 0; i < n + odd; i++) {
        struct gb_reading r = { .busy = i < n ? 0.98 : busy, .held = held };
        strlcpy(r.by, i < n ? by : other, GB_NAME);
        gb_add(&m, &r);
    }
    int ok = gb_braked(&m) == braked && !strcmp(gb_holder(&m), holder);
    printf("%s  %s\n", ok ? "ok    " : "FAILED", what);
    failed += !ok;
}

int main(int argc, char **argv)
{
    @autoreleasepool {
        if (argc == 3 && !strcmp(argv[1], "say")) return fputs(gb_commands(argv[2]).UTF8String, stdout) < 0;
        if (argc == 3 && !strcmp(argv[1], "live")) {
            if (!gb_open()) return printf("cannot be read here\n"), 1;
            for (int i = atoi(argv[2]); i > 0; i--) {
                sleep(1);
                uint64_t t = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
                struct gb_reading r;
                if (gb_read(&r)) printf("busy %3.0f%%  held by %-10s %3.0f%% of it  (%.2f ms)\n", 100 * r.busy, r.by, 100 * r.held, (clock_gettime_nsec_np(CLOCK_UPTIME_RAW) - t) / 1e6);
            }
            return 0;
        }
        if (argc == 3 && !strcmp(argv[1], "replay")) {
            FILE *f = fopen(argv[2], "r");
            char line[512], at[16], by[GB_NAME];
            struct gb_minute m = { 0 };
            double mhz, busy;
            if (!f) return 1;
            while (fgets(line, sizeof line, f)) {
                if (sscanf(line, "%15[0-9:] %lf %lf%% %15s", at, &mhz, &busy, by) != 4) continue;
                struct gb_reading r = { .busy = busy / 100, .held = 1 };
                strlcpy(r.by, by, GB_NAME);
                gb_add(&m, &r);
                if (gb_braked(&m)) return printf("notice at %s, after %u readings\n", at, m.n), 0;
            }
            return printf("no notice in %u readings\n", m.n), 0;
        }
        expect("a minute of FAST_DIE", 12, "FAST_DIE", 0.97, 0, "", 0, 1, "FAST_DIE");
        expect("one other reading in it", 11, "FAST_DIE", 0.9, 1, "PERF", 0.98, 1, "FAST_DIE");
        expect("two other readings in it", 10, "FAST_DIE", 0.9, 2, "PERF", 0.98, 0, "FAST_DIE");
        expect("FAST_DIE for less than half of the time", 12, "FAST_DIE", 0.4, 0, "", 0, 0, "FAST_DIE");
        expect("the good state", 3, "PERF", 0.9, 9, "PWR_ZONE", 0.98, 0, "PWR_ZONE");
        expect("less than a minute", 11, "FAST_DIE", 0.97, 0, "", 0, 0, "");
        expect("a menu in it: too little load", 10, "FAST_DIE", 0.97, 2, "FAST_DIE", 0.2, 0, "");
        expect("nothing to do", 0, "", 0, 12, "FAST_DIE", 0.1, 0, "");
        expect("the good state, later the bad one", 20, "PERF", 0.97, 12, "FAST_DIE", 0.98, 1, "FAST_DIE");
        return failed != 0;
    }
}
