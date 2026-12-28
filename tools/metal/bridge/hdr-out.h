// SILICA_HDR=1 (off unless set): the title is told that the display takes HDR (silica-hle's modules/display.rs), makes its
// picture in ten bits, PQ coded over the BT.2020 colours, and the layer hands it to macOS as that.
//
// macOS shows 100 nits of such a layer as the display's ordinary white. A console title puts its ordinary white at about
// 200, so the last pass scales the light: SILICA_HDR_PAPER (nits, 203) of the title's are shown as ordinary white, and
// what is brighter goes up from there as far as the display can. The layer has no HDR10 metadata: with it macOS darkens
// the whole picture to make room for the brightest light (100 nits came out as 149 to 166 of 255, without it as 255).
// SILICA_HDR_NITS (1000) is the brightest the title is told of. The title's overlay, a picture still in eight bits, the
// counter and the panels are coded for sRGB: their white is the ordinary white.
//
// Between the title's picture and the last pass (frame between, spatial scaler) the picture stays as the title coded it.

static int hdr_on(void)
{
    static int on = -1;
    if (on < 0) {
        const char *e = getenv("SILICA_HDR");
        on = e && *e && strcmp(e, "0") != 0;
    }
    return on;
}
static float hdr_number(const char *name, float usual, float least, float most)
{
    const char *e = getenv(name);
    float v = e && *e ? strtof(e, NULL) : usual;
    return isfinite(v) && v >= least && v <= most ? v : usual;
}
static float hdr_paper(void) { return hdr_number("SILICA_HDR_PAPER", 203, 50, 1000); }
static float hdr_nits(void) { return hdr_number("SILICA_HDR_NITS", 1000, 200, 10000); }
static MTLPixelFormat shown_format(void) { return hdr_on() ? MTLPixelFormatBGR10A2Unorm : MTLPixelFormatBGRA8Unorm; }
// Whether a picture of the title's is PQ coded: with HDR on, its ten-bit ones are.
static int hdr_coded(MTLPixelFormat f) { return hdr_on() && (f == MTLPixelFormatRGB10A2Unorm || f == MTLPixelFormatBGR10A2Unorm); }

// On the main thread, before the first drawable.
static void hdr_layer(CAMetalLayer *l)
{
    l.pixelFormat = shown_format();
    if (!hdr_on()) return;
    CGColorSpaceRef s = CGColorSpaceCreateWithName(kCGColorSpaceITUR_2100_PQ);
    l.colorspace = s;
    CGColorSpaceRelease(s);
    l.wantsExtendedDynamicRangeContent = YES;
    NSScreen *screen = NSScreen.mainScreen;
    fprintf(stderr, "silica_metal: SILICA_HDR=1: ten bits, PQ; %.0f nits of the title's are ordinary white, up to %.0f; the display can go to %.1f times "
            "its white (%.1f now)\n", hdr_paper(), hdr_nits(), screen.maximumPotentialExtendedDynamicRangeColorComponentValue,
            screen.maximumExtendedDynamicRangeColorComponentValue);
}

// PLANE(c): the title's picture as the layer takes it; SRGB(c): a colour coded for sRGB. Both leave c alone without HDR_OUT.
static NSString *const HDR_SOURCE = @
    "#include <metal_stdlib>\n"
    "using namespace metal;\n"
    "#ifdef HDR_OUT\n"
    "static float3 to_pq(float3 l) {\n" // l: 1 is 10000 nits
    "    float3 y = pow(saturate(l), 0.1593017578125f);\n"
    "    return pow((0.8359375f + 18.8515625f * y) / (1 + 18.6875f * y), 78.84375f);\n"
    "}\n"
    "static float3 from_pq(float3 c) {\n"
    "    float3 y = pow(saturate(c), 1 / 78.84375f);\n"
    "    return pow(max(y - 0.8359375f, 0.0f) / (18.8515625f - 18.6875f * y), 1 / 0.1593017578125f);\n"
    "}\n"
    "static float3 SRGB(float3 c) {\n"
    "    c = saturate(c);\n"
    "    float3 l = select(pow((c + 0.055f) / 1.055f, 2.4f), c / 12.92f, c <= 0.04045f);\n"
    "    return to_pq(float3x3(float3(0.6274f, 0.0691f, 0.0164f), float3(0.3293f, 0.9195f, 0.0880f), float3(0.0433f, 0.0114f, 0.8956f)) * l * 0.01f);\n"
    "}\n"
    "#ifdef PLANE_PQ\n"
    "static float3 PLANE(float3 c) { return to_pq(from_pq(c) * float(LIGHT)); }\n"
    "#else\n"
    "static float3 PLANE(float3 c) { return SRGB(c); }\n"
    "#endif\n"
    "#else\n"
    "static float3 SRGB(float3 c) { return c; }\n"
    "static float3 PLANE(float3 c) { return c; }\n"
    "#endif\n";

// What the present passes are compiled with, for a title's picture that is PQ coded or not. nil: as without HDR.
static MTLCompileOptions *hdr_options(int coded)
{
    if (!hdr_on()) return nil;
    MTLCompileOptions *o = [MTLCompileOptions new];
    NSMutableDictionary *m = [@{ @"HDR_OUT": @"1", @"LIGHT": [NSString stringWithFormat:@"%.6f", 100 / hdr_paper()] } mutableCopy];
    if (coded) m[@"PLANE_PQ"] = @"1";
    o.preprocessorMacros = m;
    return o;
}
