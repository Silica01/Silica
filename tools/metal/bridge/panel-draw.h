// Draws a panel the PE side describes (crates/silica-gpu/src/overlay/canvas.rs) with CoreGraphics and the Mac's own type,
// as the launcher has it. Used by the bridge (entry 18, op 3) and by test-panel-draw.m, which writes a PNG.
//
// One command a line, numbers in points from the panel's top left corner, colours RRGGBBAA, text after a '|':
//   O x y                              the origin of all that follows
//   H x y w h r c wide                 a shadow round a rounded rectangle, `wide` points out
//   C x y w h r                        clips what follows to a rounded rectangle; `U` ends it
//   R x y w h r c1 c2                  a rounded rectangle, c1 at its top to c2 at its bottom
//   P c1 c2 n x1 y1 ... xn yn          a polygon, the same way (at most 12 corners)
//   T x y w size face align c|text     one line, its baseline at y, cut to w with an ellipsis; align 0 left of x to
//                                      x + w, 1 centred in it, 2 against its right end
//   W x y w size face lead lines c|text  text wrapped to w, its first baseline at y, lines `lead` apart, `lines` at most
//   K x y h size face c1 c2|text       a chip of colour c1 as wide as its text; a negative x: that far right of the last
//                                      chip or label
//   L x y size face c|text             a label placed the same way, baseline at y
// Faces: 0 regular, 1 semibold, 2 the poster face (heavy, condensed). An unknown line is passed over.
#include <CoreText/CoreText.h>

// `end`: where the last chip or label ended.
struct pd_state { CGContextRef cg; CGFloat scale, end; };

static CTFontRef pd_font(int face, CGFloat size)
{
    NSFont *f = face == 2 ? [NSFont systemFontOfSize:size weight:NSFontWeightHeavy width:NSFontWidthCondensed]
                          : [NSFont systemFontOfSize:size weight:face == 1 ? NSFontWeightSemibold : NSFontWeightRegular];
    return (CTFontRef)CFBridgingRetain(f);
}

static CGColorRef pd_colour(unsigned c)
{
    CGColorSpaceRef s = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGFloat v[4] = { (c >> 24) / 255.0, (c >> 16 & 255) / 255.0, (c >> 8 & 255) / 255.0, (c & 255) / 255.0 };
    CGColorRef r = CGColorCreate(s, v);
    CGColorSpaceRelease(s);
    return r;
}

static CTLineRef pd_line(NSString *text, int face, CGFloat size, unsigned colour)
{
    CTFontRef font = pd_font(face, size);
    CGColorRef c = pd_colour(colour);
    NSDictionary *a = @{ (id)kCTFontAttributeName: (__bridge id)font, (id)kCTForegroundColorAttributeName: (__bridge id)c };
    CTLineRef line = CTLineCreateWithAttributedString((CFAttributedStringRef)[[NSAttributedString alloc] initWithString:text attributes:a]);
    CFRelease(font);
    CGColorRelease(c);
    return line;
}

static void pd_put(struct pd_state *s, CTLineRef line, CGFloat x, CGFloat y)
{
    // The context runs downwards; the glyphs do not.
    CGContextSetTextMatrix(s->cg, CGAffineTransformMakeScale(1, -1));
    CGContextSetTextPosition(s->cg, x, y);
    CTLineDraw(line, s->cg);
}

static CGPathRef pd_round(CGRect r, CGFloat radius)
{
    radius = MIN(radius, MIN(r.size.width, r.size.height) / 2);
    return CGPathCreateWithRoundedRect(r, radius, radius, NULL);
}

static void pd_fill(struct pd_state *s, CGPathRef path, unsigned c1, unsigned c2)
{
    CGColorRef a = pd_colour(c1), b = pd_colour(c2);
    CGContextSaveGState(s->cg);
    CGContextAddPath(s->cg, path);
    if (c1 == c2) {
        CGContextSetFillColorWithColor(s->cg, a);
        CGContextFillPath(s->cg);
    } else {
        CGRect box = CGPathGetBoundingBox(path);
        CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        CGGradientRef g = CGGradientCreateWithColors(space, (__bridge CFArrayRef)@[ (__bridge id)a, (__bridge id)b ], NULL);
        CGContextClip(s->cg);
        CGContextDrawLinearGradient(s->cg, g, CGPointMake(0, CGRectGetMinY(box)), CGPointMake(0, CGRectGetMaxY(box)), 0);
        CGGradientRelease(g);
        CGColorSpaceRelease(space);
    }
    CGContextRestoreGState(s->cg);
    CGColorRelease(a);
    CGColorRelease(b);
}

static void pd_command(struct pd_state *s, const char *l, NSString *text)
{
    double x, y, w, h, r, z;
    int face, n;
    unsigned c1, c2;
    CGContextRef cg = s->cg;
    switch (l[0]) {
    case 'O':
        if (sscanf(l + 1, "%lf %lf", &x, &y) == 2) CGContextTranslateCTM(cg, x, y);
        break;
    case 'H':
        if (sscanf(l + 1, "%lf %lf %lf %lf %lf %x %lf", &x, &y, &w, &h, &r, &c1, &z) == 7) {
            // Rings that fade outwards: CoreGraphics' own blur took 10 of the 14 ms of a panel at 1440p.
            CGContextSaveGState(cg);
            CGContextSetLineWidth(cg, 2.0);
            for (int i = 0; i < (int)z; i += 2) {
                double left = 1.0 - i / z, out = i + 1.0;
                CGColorRef c = pd_colour((c1 & ~255u) | (unsigned)((c1 & 255) * left * left));
                CGPathRef p = pd_round(CGRectMake(x - out, y - out, w + 2 * out, h + 2 * out), r + out);
                CGContextSetStrokeColorWithColor(cg, c);
                CGContextAddPath(cg, p);
                CGContextStrokePath(cg);
                CGPathRelease(p);
                CGColorRelease(c);
            }
            CGContextRestoreGState(cg);
        }
        break;
    case 'C':
        if (sscanf(l + 1, "%lf %lf %lf %lf %lf", &x, &y, &w, &h, &r) == 5) {
            CGPathRef p = pd_round(CGRectMake(x, y, w, h), r);
            CGContextSaveGState(cg);
            CGContextAddPath(cg, p);
            CGContextClip(cg);
            CGPathRelease(p);
        }
        break;
    case 'U':
        CGContextRestoreGState(cg);
        break;
    case 'R':
        if (sscanf(l + 1, "%lf %lf %lf %lf %lf %x %x", &x, &y, &w, &h, &r, &c1, &c2) == 7) {
            CGPathRef p = pd_round(CGRectMake(x, y, w, h), r);
            pd_fill(s, p, c1, c2);
            CGPathRelease(p);
        }
        break;
    case 'P': {
        int used = 0;
        if (sscanf(l + 1, "%x %x %d%n", &c1, &c2, &n, &used) != 3 || n < 3 || n > 12) break;
        const char *at = l + 1 + used;
        CGMutablePathRef p = CGPathCreateMutable();
        for (int i = 0; i < n; i++) {
            if (sscanf(at, "%lf %lf%n", &x, &y, &used) != 2) break;
            at += used;
            if (i) CGPathAddLineToPoint(p, NULL, x, y); else CGPathMoveToPoint(p, NULL, x, y);
        }
        CGPathCloseSubpath(p);
        pd_fill(s, p, c1, c2);
        CGPathRelease(p);
        break;
    }
    case 'T':
        if (sscanf(l + 1, "%lf %lf %lf %lf %d %d %x", &x, &y, &w, &z, &face, &n, &c1) == 7) {
            CTLineRef line = pd_line(text, face, z, c1);
            CGFloat wide = CTLineGetTypographicBounds(line, NULL, NULL, NULL);
            if (wide > w) {
                CTLineRef dots = pd_line(@"…", face, z, c1), cut = CTLineCreateTruncatedLine(line, w, kCTLineTruncationEnd, dots);
                CFRelease(dots);
                if (cut) { CFRelease(line); line = cut; wide = CTLineGetTypographicBounds(line, NULL, NULL, NULL); }
            }
            pd_put(s, line, n == 2 ? x + w - wide : n == 1 ? x + (w - wide) / 2 : x, y);
            CFRelease(line);
        }
        break;
    case 'W':
        if (sscanf(l + 1, "%lf %lf %lf %lf %d %lf %d %x", &x, &y, &w, &z, &face, &h, &n, &c1) == 8) {
            CTFontRef font = pd_font(face, z);
            CGColorRef c = pd_colour(c1);
            NSDictionary *a = @{ (id)kCTFontAttributeName: (__bridge id)font, (id)kCTForegroundColorAttributeName: (__bridge id)c };
            CTTypesetterRef setter = CTTypesetterCreateWithAttributedString((CFAttributedStringRef)[[NSAttributedString alloc] initWithString:text attributes:a]);
            CFIndex at = 0, length = (CFIndex)text.length;
            for (int i = 0; i < n && at < length; i++) {
                CFIndex take = CTTypesetterSuggestLineBreak(setter, at, w);
                if (take <= 0) break;
                CTLineRef line = CTTypesetterCreateLine(setter, CFRangeMake(at, i == n - 1 ? length - at : take));
                if (i == n - 1 && at + take < length) {
                    CTLineRef dots = pd_line(@"…", face, z, c1), cut = CTLineCreateTruncatedLine(line, w, kCTLineTruncationEnd, dots);
                    CFRelease(dots);
                    if (cut) { CFRelease(line); line = cut; }
                }
                pd_put(s, line, x, y + i * h);
                CFRelease(line);
                at += take;
            }
            CFRelease(setter);
            CFRelease(font);
            CGColorRelease(c);
        }
        break;
    case 'K':
        if (sscanf(l + 1, "%lf %lf %lf %lf %d %x %x", &x, &y, &h, &z, &face, &c1, &c2) == 7) {
            CTLineRef line = pd_line(text, face, z, c2);
            CTFontRef font = pd_font(face, z);
            CGFloat wide = CTLineGetTypographicBounds(line, NULL, NULL, NULL), box = MAX(wide + 14, h);
            if (x < 0) x = s->end - x;
            CGPathRef p = pd_round(CGRectMake(x, y, box, h), 5);
            pd_fill(s, p, c1, c1);
            pd_put(s, line, x + (box - wide) / 2, y + (h + CTFontGetCapHeight(font)) / 2);
            s->end = x + box;
            CGPathRelease(p);
            CFRelease(font);
            CFRelease(line);
        }
        break;
    case 'L':
        if (sscanf(l + 1, "%lf %lf %lf %d %x", &x, &y, &z, &face, &c1) == 5) {
            CTLineRef line = pd_line(text, face, z, c1);
            if (x < 0) x = s->end - x;
            pd_put(s, line, x, y);
            s->end = x + CTLineGetTypographicBounds(line, NULL, NULL, NULL);
            CFRelease(line);
        }
        break;
    }
}

// Draws the commands in `bytes` into `width` x `height` pixels of BGRA8 (premultiplied), `scale` pixels to a point. The
// rows are 4 * `width` bytes apart. NULL when there is no memory for them.
static NSMutableData *panel_draw(const void *bytes, size_t length, size_t width, size_t height, double scale)
{
    if (!width || !height || width > 8192 || height > 8192 || !(scale > 0)) return nil;
    NSMutableData *pixels = [NSMutableData dataWithLength:width * height * 4];
    NSString *all = [[NSString alloc] initWithBytes:bytes length:length encoding:NSUTF8StringEncoding];
    if (!pixels || !all) return nil;
    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef cg = CGBitmapContextCreate(pixels.mutableBytes, width, height, 8, width * 4, space,
                                            (CGBitmapInfo)kCGImageAlphaPremultipliedFirst | kCGBitmapByteOrder32Little);
    CGColorSpaceRelease(space);
    if (!cg) return nil;
    CGContextTranslateCTM(cg, 0, height);
    CGContextScaleCTM(cg, scale, -scale);
    // Grey edges: the picture under the panel is not known.
    CGContextSetShouldSmoothFonts(cg, false);
    struct pd_state s = { cg, scale, 0 };
    for (NSString *line in [all componentsSeparatedByString:@"\n"]) {
        if (!line.length) continue;
        NSRange bar = [line rangeOfString:@"|"];
        NSString *head = bar.location == NSNotFound ? line : [line substringToIndex:bar.location];
        pd_command(&s, head.UTF8String, bar.location == NSNotFound ? @"" : [line substringFromIndex:bar.location + 1]);
    }
    CGContextRelease(cg);
    return pixels;
}
