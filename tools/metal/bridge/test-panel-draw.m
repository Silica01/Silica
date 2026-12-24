// Draws a panel's commands (panel-draw.h) into a PNG, over a flat colour in the place of the game's picture:
//   clang -fobjc-arc -framework AppKit -framework CoreText tools/metal/bridge/test-panel-draw.m -o /tmp/panel
//   /tmp/panel <commands> <png> <width> <height> <scale>        (width and height in points)
//   /tmp/panel hud | hud-fg | hud-shaders <png> 0 0 <scale>     the frame-rate counter with sample values
#import <AppKit/AppKit.h>
#include "panel-draw.h"
#include "hud.h"

int main(int argc, char **argv)
{
    @autoreleasepool {
        if (argc != 6) return 2;
        NSData *in = [NSData dataWithContentsOfFile:@(argv[1])];
        double scale = atof(argv[5]);
        double wide = atof(argv[3]), high = atof(argv[4]);
        if (!strncmp(argv[1], "hud", 3)) {
            struct hud_values v = { .fps = 24.6, .ms = 40.7, .shown = -1, .cpu = 81, .ram_gb = 11.8, .eta = -1 };
            if (!strcmp(argv[1], "hud-fg")) v.fps = 29.4, v.ms = 34.0, v.shown = 58.8, v.thermal = 1, v.fg_armed = 1;
            if (!strcmp(argv[1], "hud-shaders")) {
                v.fps = 9.8, v.ms = 102.0, v.cpu = 100, v.thermal = 2, v.fg_armed = v.compiling = 1;
                v.left = 12840, v.done = 14210, v.spent = 182, v.eta = 164;
            }
            in = [hud_commands(&v) dataUsingEncoding:NSUTF8StringEncoding];
            wide = HUD_W, high = v.compiling ? HUD_SHADERS_H : HUD_H;
        }
        size_t w = (size_t)lround(wide * scale), h = (size_t)lround(high * scale);
        CFAbsoluteTime t = CFAbsoluteTimeGetCurrent();
        NSMutableData *px = panel_draw(in.bytes, in.length, w, h, scale);
        printf("%zu x %zu in %.1f ms\n", w, h, (CFAbsoluteTimeGetCurrent() - t) * 1e3);
        if (!px) return 1;
        uint8_t *p = px.mutableBytes;
        for (size_t i = 0; i < w * h; i++, p += 4) {
            static const uint8_t under[3] = { 150, 130, 95 };
            for (int c = 0; c < 3; c++) p[c] = (uint8_t)(p[c] + under[c] * (255 - p[3]) / 255);
            uint8_t b = p[0];
            p[0] = p[2], p[2] = b, p[3] = 255;
        }
        uint8_t *plane = px.mutableBytes;
        NSBitmapImageRep *rep = [[NSBitmapImageRep alloc] initWithBitmapDataPlanes:&plane pixelsWide:w pixelsHigh:h bitsPerSample:8
            samplesPerPixel:4 hasAlpha:YES isPlanar:NO colorSpaceName:NSDeviceRGBColorSpace bytesPerRow:w * 4 bitsPerPixel:32];
        return ![[rep representationUsingType:NSBitmapImageFileTypePNG properties:@{}] writeToFile:@(argv[2]) atomically:YES];
    }
}
