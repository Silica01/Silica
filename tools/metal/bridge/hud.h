// The frame-rate counter as commands for panel-draw.h, in the launcher's look: small labels over their values. Used by
// the bridge and by test-panel-draw.m.
struct hud_values {
    double fps, ms;        // the title's rate and frame time; below 0 not known yet
    double shown;          // the rate with frame generation's pictures; below 0 none were made
    double cpu, ram_gb;    // below 0 not known yet
    int thermal;           // macOS's pressure level, 0 to 4; below 0 not known
    int fg_armed;          // frame generation is on, whether or not it makes pictures
    int compiling;         // the shader queue's row shows
    uint64_t left, done, spent;
    double eta;            // seconds; below 0 not known
};

enum { HUD_W = 404, HUD_H = 54, HUD_SHADERS_H = 86 };

#define HUD_PAPER 0xFFF4EAFFu
#define HUD_LILAC 0xC7B0E3FFu
#define HUD_SUN 0xFFB040FFu
#define HUD_PINK 0xFF4F8FFFu

static NSString *hud_time(double seconds)
{
    if (seconds < 0) return @"--:--";
    unsigned long long s = (unsigned long long)seconds;
    return s >= 3600 ? [NSString stringWithFormat:@"%llu:%02llu:%02llu", s / 3600, s / 60 % 60, s % 60]
                     : [NSString stringWithFormat:@"%llu:%02llu", s / 60, s % 60];
}

// HUD_W wide; HUD_H tall, or HUD_SHADERS_H while pipelines are being made.
static NSString *hud_commands(const struct hud_values *v)
{
    static const char *const heat[5] = { "Nominal", "Moderate", "Heavy", "Trapping", "Sleeping" };
    int tall = v->compiling ? HUD_SHADERS_H : HUD_H;
    NSMutableString *c = [NSMutableString stringWithFormat:@"C 0 0 %d %d 9\nR 0 0 %d %d 0 1B032DDC 1B032DDC\nR 0 0 4 %d 0 FF4F8FFF FFB040FF\nU\n",
                                                           HUD_W, tall, HUD_W, tall, tall];
    void (^cell)(int, int, const char *, NSString *, double, unsigned) = ^(int x, int w, const char *label, NSString *value, double size, unsigned colour) {
        [c appendFormat:@"L %d 19 11 0 %08X|%s\nT %d 42 %d %g 2 0 %08X|%@\n", x, HUD_LILAC, label, x, w, size, colour, value];
    };
    NSString *(^number)(double, NSString *) = ^(double n, NSString *form) {
        return n < 0 ? @"--" : [NSString stringWithFormat:form, n];
    };
    cell(250, 68, "Memory", number(v->ram_gb, @"%.1f GB"), 18, HUD_PAPER);
    cell(200, 46, "CPU", number(v->cpu, @"%.0f%%"), 18, HUD_PAPER);
    cell(116, 78, "Frame time", number(MIN(v->ms, 999.9), @"%.1f ms"), 18, HUD_PAPER);
    cell(322, 76, "Heat", v->thermal < 0 ? @"--" : @(heat[MIN(v->thermal, 4)]), 18,
         v->thermal >= 2 ? HUD_PINK : v->thermal == 1 ? HUD_SUN : HUD_PAPER);
    // The colour says how the title's own rate is, also when the number is the one with frame generation's pictures.
    unsigned rate = v->fps < 0 || v->fps >= 28 ? HUD_PAPER : v->fps >= 20 ? HUD_SUN : HUD_PINK;
    cell(18, 92, "FPS", number(MIN(v->shown >= 0 ? v->shown : v->fps, 999.9), @"%.1f"), 24, rate);
    if (v->shown >= 0) [c appendFormat:@"K -6 8 14 10 1 %08X 1B032DFF|FG\n", HUD_SUN];
    else if (v->fg_armed) [c appendFormat:@"K -6 8 14 10 0 4A2868FF %08X|FG idle\n", HUD_LILAC];
    if (v->compiling) {
        double all = (double)(v->left + v->done), part = all > 0 ? v->done / all : 1;
        [c appendFormat:@"T 18 68 200 12 1 0 %08X|Shaders: %llu left, %llu done\n", HUD_PAPER, (unsigned long long)v->left, (unsigned long long)v->done];
        [c appendFormat:@"T 224 68 %d 12 0 2 %08X|%@ so far, %@ to go\n", HUD_W - 224 - 14, HUD_LILAC, hud_time((double)v->spent), hud_time(v->eta)];
        [c appendFormat:@"R 18 75 %d 3 1.5 4A2868FF 4A2868FF\nR 18 75 %.1f 3 1.5 FFB040FF FFB040FF\n", HUD_W - 32, MAX(3.0, (HUD_W - 32) * part)];
    }
    return c;
}
