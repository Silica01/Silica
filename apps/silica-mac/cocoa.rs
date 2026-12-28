// The Objective-C side of silica-mac's window, input, pads, audio and
// display sleep. The build scripts of apps/silica-mac and of arm64/run
// compile it with clang (the repository allows no .m files). A small C API,
// `vm_*`, that src/native.rs calls:
//
// - vm_app_run: AppKit on the main thread, the launcher's work on another;
//   the name and the picture the Dock shows.
// - vm_window_open: an NSWindow whose content view the Metal bridge draws
//   into, through the table winemac.drv gives it under Wine
//   (`macdrv_functions`, exported for the bridge's dlsym).
// - vm_input_read: keyboard (macOS key codes), mouse and scroll state, from a
//   local event monitor; vm_post_*: synthetic events into the app's queue.
// - vm_pads: GameController's extended gamepads, polled.
// - vm_audio_*: an AudioUnit on the default output, float samples from a
//   callback.
// - vm_display_awake: an IOPM assertion against display sleep.

/// Compiles [`SOURCE`] for `arch` and links it with its frameworks, and gives the crate the Metal bridge's ABI number as
/// `SILICA_BRIDGE_ABI`. `root` is the way to the checkout, `product` the kind of program that exports the window's table.
fn link_cocoa(root: &str, arch: &str, product: &str) {
    println!("cargo:rerun-if-changed={root}/apps/silica-mac/cocoa.rs");
    println!("cargo:rerun-if-changed={root}/tools/macos/metal-bridge.sh");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let src = out.join("vm_cocoa.m");
    std::fs::write(&src, SOURCE).unwrap();
    let obj = out.join("vm_cocoa.o");
    let ok = std::process::Command::new("clang")
        .args(["-arch", arch, "-mmacosx-version-min=15.0", "-O2", "-fobjc-arc", "-Wall", "-c"])
        .arg(&src)
        .arg("-o")
        .arg(&obj)
        .status()
        .expect("clang");
    assert!(ok.success(), "compiling the Cocoa side failed");
    let lib = out.join("libvm_cocoa.a");
    let _ = std::fs::remove_file(&lib);
    let ok = std::process::Command::new("ar").arg("rcs").arg(&lib).arg(&obj).status().expect("ar");
    assert!(ok.success(), "archiving the Cocoa side failed");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=vm_cocoa");
    for f in ["Cocoa", "QuartzCore", "Metal", "GameController", "AudioToolbox", "CoreAudio", "IOKit", "CoreFoundation"] {
        println!("cargo:rustc-link-lib=framework={f}");
    }
    // The bridge finds the window table with dlsym(RTLD_DEFAULT, "macdrv_functions").
    println!("cargo:rustc-link-arg-{product}=-Wl,-exported_symbol,_macdrv_functions");

    let bridge = std::fs::read_to_string(format!("{root}/tools/macos/metal-bridge.sh")).unwrap_or_default();
    let abi = bridge
        .lines()
        .find_map(|l| l.strip_prefix("#define ABI ").map(|v| v.trim().to_string()))
        .unwrap_or_else(|| "0".into());
    println!("cargo:rustc-env=SILICA_BRIDGE_ABI={abi}");
}

pub const SOURCE: &str = r#####"
#import <Cocoa/Cocoa.h>
#import <QuartzCore/CAMetalLayer.h>
#import <Metal/Metal.h>
#import <GameController/GameController.h>
#import <AudioToolbox/AudioToolbox.h>
#import <IOKit/pwr_mgt/IOPMLib.h>
#include <dlfcn.h>
#include <os/lock.h>
#include <stdatomic.h>

typedef struct {
    uint8_t keys[256];
    double mouse_x, mouse_y;
    uint32_t buttons;
    uint32_t modifiers;
    double scroll_x, scroll_y;
    uint64_t events;
    int32_t focused;
    int32_t closed;
} vm_input;

static vm_input input;
static os_unfair_lock input_lock = OS_UNFAIR_LOCK_INIT;
static NSWindow *window;
static char win_data[64]; /* client_cocoa_view at offset 24, as winemac's */
/* The window's frame (left, top, right, bottom) as Windows and the pointer's place count it, down from the first
   screen's top (Cocoa counts up from its bottom), kept as it moves and resizes. */
static _Atomic int win_rect[4];
static void keep_rect(void) {
    NSRect f = window.frame;
    CGFloat screen = NSScreen.screens.count ? NSScreen.screens[0].frame.size.height : 0;
    int top = (int)(screen - f.origin.y - f.size.height);
    atomic_store(&win_rect[0], (int)f.origin.x);
    atomic_store(&win_rect[1], top);
    atomic_store(&win_rect[2], (int)(f.origin.x + f.size.width));
    atomic_store(&win_rect[3], top + (int)f.size.height);
}

static void on_main(dispatch_block_t b) {
    if ([NSThread isMainThread]) b(); else dispatch_sync(dispatch_get_main_queue(), b);
}

static void record(NSEvent *e) {
    os_unfair_lock_lock(&input_lock);
    input.events++;
    switch (e.type) {
    case NSEventTypeKeyDown: input.keys[e.keyCode & 255] = 1; break;
    case NSEventTypeKeyUp: input.keys[e.keyCode & 255] = 0; break;
    case NSEventTypeFlagsChanged: {
        /* Modifiers send no key events: each side's own bit (IOKit's NX_DEVICE*KEYMASK). */
        static const struct { uint8_t key; uint32_t bit; } sides[] = {
            {0x38, 0x02}, {0x3C, 0x04}, {0x3B, 0x01}, {0x3E, 0x2000},
            {0x3A, 0x20}, {0x3D, 0x40}, {0x37, 0x08}, {0x36, 0x10},
        };
        int command = input.keys[0x37] | input.keys[0x36];
        for (size_t i = 0; i < sizeof sides / sizeof *sides; i++)
            input.keys[sides[i].key] = (e.modifierFlags & sides[i].bit) != 0;
        /* macOS drops the releases of keys let go while Command is held. */
        if (command && !(input.keys[0x37] | input.keys[0x36]))
            for (int k = 0; k < 256; k++)
                if (k < 0x36 || k > 0x3E) input.keys[k] = 0;
        input.modifiers = (uint32_t)(e.modifierFlags >> 16);
        break;
    }
    case NSEventTypeMouseMoved:
    case NSEventTypeLeftMouseDragged:
    case NSEventTypeRightMouseDragged:
    case NSEventTypeOtherMouseDragged: {
        NSPoint p = e.locationInWindow;
        input.mouse_x = p.x;
        input.mouse_y = window ? window.contentView.bounds.size.height - p.y : p.y;
        break;
    }
    case NSEventTypeLeftMouseDown: input.buttons |= 1; break;
    case NSEventTypeLeftMouseUp: input.buttons &= ~1u; break;
    case NSEventTypeRightMouseDown: input.buttons |= 2; break;
    case NSEventTypeRightMouseUp: input.buttons &= ~2u; break;
    case NSEventTypeOtherMouseDown: input.buttons |= 4; break;
    case NSEventTypeOtherMouseUp: input.buttons &= ~4u; break;
    case NSEventTypeScrollWheel: input.scroll_x += e.scrollingDeltaX; input.scroll_y += e.scrollingDeltaY; break;
    default: break;
    }
    os_unfair_lock_unlock(&input_lock);
}

/* The name and the picture of this program in the Dock, the menu bar and the app switcher. Without them they are its
   bundle's (the signed loader's, whose Info.plist is part of the signature) or, without a bundle, its file's name and
   a blank page. There is no public call for a running program's name; where this one is gone the old name stays. */
static void show_as(const char *name, const void *png, size_t size) {
    CFTypeRef (*self)(void) = dlsym(RTLD_DEFAULT, "_LSGetCurrentApplicationASN");
    OSStatus (*set)(int, CFTypeRef, CFStringRef, CFTypeRef, CFDictionaryRef *) =
        dlsym(RTLD_DEFAULT, "_LSSetApplicationInformationItem");
    CFStringRef *key = dlsym(RTLD_DEFAULT, "_kLSDisplayNameKey");
    CFTypeRef asn = self ? self() : NULL;
    if (asn && set && key)
        set(-2 /* this login session */, asn, *key, (__bridge CFStringRef)[NSString stringWithUTF8String:name], NULL);
    NSImage *picture = [[NSImage alloc] initWithData:[NSData dataWithBytes:png length:size]];
    if (picture) NSApp.applicationIconImage = picture;
}

/* Takes the keys: macOS beeps at each one no view wants. */
@interface SilicaView : NSView
@end
@implementation SilicaView
- (BOOL)acceptsFirstResponder { return YES; }
- (void)keyDown:(NSEvent *)e { (void)e; }
@end

void vm_app_run(void (*body)(void *), void *ctx, const char *name, const void *png, size_t size) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
        [NSApp finishLaunching];
        show_as(name, png, size);
        [NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskAny handler:^NSEvent *(NSEvent *e) {
            record(e);
            /* Keys too: the Metal bridge's own monitor comes after this one and gives the mouse back at F8. */
            return e;
        }];
        [GCController startWirelessControllerDiscoveryWithCompletionHandler:nil];
        [NSThread detachNewThreadWithBlock:^{ body(ctx); }];
        [NSApp run];
    }
}

void *vm_window_open(int w, int h, const char *title) {
    __block void *view = NULL;
    on_main(^{
        window = [[NSWindow alloc] initWithContentRect:NSMakeRect(120, 120, w, h)
                                             styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable |
                                                       NSWindowStyleMaskMiniaturizable | NSWindowStyleMaskResizable
                                               backing:NSBackingStoreBuffered
                                                 defer:NO];
        window.title = [NSString stringWithUTF8String:title];
        window.contentView = [[SilicaView alloc] initWithFrame:NSMakeRect(0, 0, w, h)];
        window.contentView.wantsLayer = YES;
        [window makeFirstResponder:window.contentView];
        window.acceptsMouseMovedEvents = YES;
        window.releasedWhenClosed = NO;
        *(void **)(win_data + 24) = (__bridge void *)window.contentView;
        [[NSNotificationCenter defaultCenter] addObserverForName:NSWindowWillCloseNotification object:window queue:nil
                                                      usingBlock:^(NSNotification *n) { (void)n; input.closed = 1; }];
        [[NSNotificationCenter defaultCenter] addObserverForName:NSWindowDidBecomeKeyNotification object:window queue:nil
                                                      usingBlock:^(NSNotification *n) { (void)n; input.focused = 1; }];
        [[NSNotificationCenter defaultCenter] addObserverForName:NSWindowDidResignKeyNotification object:window queue:nil
                                                      usingBlock:^(NSNotification *n) {
            (void)n;
            /* Releases in another app never reach us: nothing stays held. */
            os_unfair_lock_lock(&input_lock);
            input.focused = 0;
            memset(input.keys, 0, sizeof input.keys);
            os_unfair_lock_unlock(&input_lock);
        }];
        [[NSNotificationCenter defaultCenter] addObserverForName:NSWindowDidMoveNotification object:window queue:nil
                                                      usingBlock:^(NSNotification *n) { (void)n; keep_rect(); }];
        [[NSNotificationCenter defaultCenter] addObserverForName:NSWindowDidResizeNotification object:window queue:nil
                                                      usingBlock:^(NSNotification *n) { (void)n; keep_rect(); }];
        [window makeKeyAndOrderFront:nil];
        keep_rect();
        [NSApp activateIgnoringOtherApps:YES];
        view = (__bridge void *)window.contentView;
    });
    return view;
}

int vm_window_rect(int *out) {
    for (int i = 0; i < 4; i++) out[i] = atomic_load(&win_rect[i]);
    return window != nil;
}

long vm_window_number(void) {
    __block long n = 0;
    on_main(^{ n = window.windowNumber; });
    return n;
}

void vm_input_read(vm_input *out) {
    os_unfair_lock_lock(&input_lock);
    *out = input;
    input.scroll_x = input.scroll_y = 0;
    os_unfair_lock_unlock(&input_lock);
}

int vm_focused(void) {
    os_unfair_lock_lock(&input_lock);
    int f = input.focused;
    os_unfair_lock_unlock(&input_lock);
    return f;
}

int vm_key_down(int keycode) {
    os_unfair_lock_lock(&input_lock);
    int d = input.keys[keycode & 255];
    os_unfair_lock_unlock(&input_lock);
    return d;
}

/* Synthetic events into the app's own queue: they take the path real ones take. */
void vm_post_key(int keycode, int down) {
    on_main(^{
        NSEvent *e = [NSEvent keyEventWithType:down ? NSEventTypeKeyDown : NSEventTypeKeyUp location:NSZeroPoint
                                 modifierFlags:0 timestamp:NSProcessInfo.processInfo.systemUptime
                                  windowNumber:window.windowNumber context:nil characters:@"a"
                   charactersIgnoringModifiers:@"a" isARepeat:NO keyCode:(unsigned short)keycode];
        [NSApp postEvent:e atStart:NO];
    });
}
void vm_post_mouse(double x, double y, int kind) {
    on_main(^{
        NSEventType t = kind == 1 ? NSEventTypeLeftMouseDown : kind == 2 ? NSEventTypeLeftMouseUp : NSEventTypeMouseMoved;
        NSPoint p = NSMakePoint(x, window.contentView.bounds.size.height - y);
        NSEvent *e = [NSEvent mouseEventWithType:t location:p modifierFlags:0
                                       timestamp:NSProcessInfo.processInfo.systemUptime
                                    windowNumber:window.windowNumber context:nil eventNumber:0 clickCount:1 pressure:1];
        [NSApp postEvent:e atStart:NO];
    });
}

/* The table winemac.drv exports for D3DMetal; the bridge reads its first ten entries. */
struct macdrv_functions {
    void (*init_display_devices)(int);
    void *(*get_win_data)(void *hwnd);
    void (*release_win_data)(void *data);
    void *(*get_cocoa_window)(void *hwnd, int require_on_screen);
    void *(*create_metal_device)(void);
    void (*release_metal_device)(void *device);
    void *(*view_create_metal_view)(void *view, void *device);
    void *(*view_get_metal_layer)(void *metal_view);
    void (*view_release_metal_view)(void *metal_view);
    void (*on_main_thread)(dispatch_block_t block);
};
static void *get_win_data(void *hwnd) { (void)hwnd; return win_data; }
static void release_win_data(void *d) { (void)d; }
static void *create_metal_view(void *view, void *device) {
    __block CAMetalLayer *l = nil;
    on_main(^{
        NSView *v = (__bridge NSView *)view;
        l = [CAMetalLayer layer];
        l.device = (__bridge id<MTLDevice>)device;
        l.frame = v.bounds;
        l.contentsScale = window.backingScaleFactor;
        l.drawableSize = CGSizeMake(v.bounds.size.width * l.contentsScale, v.bounds.size.height * l.contentsScale);
        l.autoresizingMask = kCALayerWidthSizable | kCALayerHeightSizable;
        [v.layer addSublayer:l];
    });
    return (__bridge_retained void *)l;
}
static void *get_metal_layer(void *mv) { return mv; }
static void release_metal_view(void *mv) { (void)mv; }
__attribute__((visibility("default"), used)) struct macdrv_functions macdrv_functions = {
    NULL, get_win_data, release_win_data, NULL, NULL, NULL, create_metal_view, get_metal_layer, release_metal_view,
    on_main};

/* Pads. */
typedef struct {
    char name[64];
    float lx, ly, rx, ry, lt, rt;
    uint32_t buttons; /* A B X Y LB RB menu options, up down left right, L3 R3 */
} vm_pad;
int vm_pads(vm_pad *out, int max) {
    __block int n = 0;
    on_main(^{
        for (GCController *c in GCController.controllers) {
            GCExtendedGamepad *g = c.extendedGamepad;
            if (!g || n >= max) continue;
            vm_pad *p = &out[n++];
            memset(p, 0, sizeof *p);
            snprintf(p->name, sizeof p->name, "%s", c.vendorName.UTF8String ?: "pad");
            p->lx = g.leftThumbstick.xAxis.value;
            p->ly = g.leftThumbstick.yAxis.value;
            p->rx = g.rightThumbstick.xAxis.value;
            p->ry = g.rightThumbstick.yAxis.value;
            p->lt = g.leftTrigger.value;
            p->rt = g.rightTrigger.value;
            GCControllerButtonInput *b[] = {g.buttonA, g.buttonB, g.buttonX, g.buttonY, g.leftShoulder, g.rightShoulder,
                                            g.buttonMenu, g.buttonOptions, g.dpad.up, g.dpad.down, g.dpad.left,
                                            g.dpad.right, g.leftThumbstickButton, g.rightThumbstickButton};
            for (int i = 0; i < 14; i++)
                if (b[i] && b[i].pressed) p->buttons |= 1u << i;
        }
    });
    return n;
}

/* Audio: float samples, interleaved, from the caller's callback. */
typedef void (*vm_fill)(void *ctx, float *out, uint32_t frames, uint32_t channels);
static AudioComponentInstance unit;
static vm_fill fill;
static void *fill_ctx;
static uint32_t channels_out;
static _Atomic uint64_t rendered;
static OSStatus render(void *ref, AudioUnitRenderActionFlags *flags, const AudioTimeStamp *ts, UInt32 bus,
                       UInt32 frames, AudioBufferList *io) {
    (void)ref; (void)flags; (void)ts; (void)bus;
    fill(fill_ctx, (float *)io->mBuffers[0].mData, frames, channels_out);
    atomic_fetch_add(&rendered, frames);
    return noErr;
}
int vm_audio_start(uint32_t rate, uint32_t channels, vm_fill f, void *ctx) {
    fill = f;
    fill_ctx = ctx;
    channels_out = channels;
    AudioComponentDescription d = {kAudioUnitType_Output, kAudioUnitSubType_DefaultOutput, kAudioUnitManufacturer_Apple, 0, 0};
    AudioComponent comp = AudioComponentFindNext(NULL, &d);
    if (!comp) return -1;
    OSStatus s = AudioComponentInstanceNew(comp, &unit);
    if (s) return (int)s;
    AudioStreamBasicDescription fmt = {0};
    fmt.mSampleRate = rate;
    fmt.mFormatID = kAudioFormatLinearPCM;
    fmt.mFormatFlags = kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked;
    fmt.mBytesPerPacket = 4 * channels;
    fmt.mFramesPerPacket = 1;
    fmt.mBytesPerFrame = 4 * channels;
    fmt.mChannelsPerFrame = channels;
    fmt.mBitsPerChannel = 32;
    s = AudioUnitSetProperty(unit, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input, 0, &fmt, sizeof fmt);
    if (s) return (int)s;
    AURenderCallbackStruct cb = {render, NULL};
    s = AudioUnitSetProperty(unit, kAudioUnitProperty_SetRenderCallback, kAudioUnitScope_Input, 0, &cb, sizeof cb);
    if (s) return (int)s;
    s = AudioUnitInitialize(unit);
    if (s) return (int)s;
    return (int)AudioOutputUnitStart(unit);
}
uint64_t vm_audio_frames(void) { return atomic_load(&rendered); }
void vm_audio_stop(void) {
    if (unit) {
        AudioOutputUnitStop(unit);
        AudioUnitUninitialize(unit);
        AudioComponentInstanceDispose(unit);
        unit = NULL;
    }
}

/* Display sleep. */
static IOPMAssertionID awake;
int vm_display_awake(int on) {
    if (on && !awake)
        return IOPMAssertionCreateWithName(kIOPMAssertionTypeNoDisplaySleep, kIOPMAssertionLevelOn, CFSTR("silica-mac"),
                                           &awake);
    if (!on && awake) {
        IOPMAssertionRelease(awake);
        awake = 0;
    }
    return 0;
}
"#####;
