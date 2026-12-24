// Draws a panel's commands (panel-draw.h) into a PNG, over a flat colour in the place of the game's picture:
//   clang -fobjc-arc -framework AppKit -framework CoreText tools/metal/bridge/test-panel-draw.m -o /tmp/panel
//   /tmp/panel <commands> <png> <width> <height> <scale>        (width and height in points)
#import <AppKit/AppKit.h>
#include "panel-draw.h"

int main(int argc, char **argv)
{
    @autoreleasepool {
        if (argc != 6) return 2;
        NSData *in = [NSData dataWithContentsOfFile:@(argv[1])];
        double scale = atof(argv[5]);
        size_t w = (size_t)lround(atof(argv[3]) * scale), h = (size_t)lround(atof(argv[4]) * scale);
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
