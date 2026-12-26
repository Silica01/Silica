// SILICA_METAL_LARGE_MB=<n> (diagnostics, off when unset): a line for each buffer, heap and texture of n MiB and more
// made on the device, by anyone in the process (Metal's own libraries too), with its address and who asked for it. The
// device's methods are replaced by ones that call them and look at the size.
#ifndef SILICA_LARGE_BLOCKS_H
#define SILICA_LARGE_BLOCKS_H
#include <dlfcn.h>
#include <execinfo.h>
#include <objc/runtime.h>

static size_t large_from;
static void large_say(const char *what, size_t bytes, const void *at, NSUInteger options)
{
    if (bytes < large_from) return;
    void *frames[16];
    int n = backtrace(frames, 16);
    char who[900];
    size_t used = 0;
    who[0] = 0;
    // 0 is this function and 1 the replaced method.
    for (int i = 2; i < n && used < sizeof who - 1; i++) {
        Dl_info d;
        int known = dladdr(frames[i], &d) && d.dli_fname;
        const char *file = known ? strrchr(d.dli_fname, '/') : NULL;
        int k = snprintf(who + used, sizeof who - used, "%s%s:%s", i == 2 ? "" : " < ", file ? file + 1 : "?", known && d.dli_sname ? d.dli_sname : "?");
        if (k < 0) break;
        used += (size_t)k;
    }
    fprintf(stderr, "silica_metal: large block: %s of %.1f MiB at %p, options 0x%lx, by %s\n", what, bytes / 1048576.0, at, (unsigned long)options, who);
}

typedef id (*large_buffer_fn)(id, SEL, NSUInteger, MTLResourceOptions) NS_RETURNS_RETAINED;
typedef id (*large_made_fn)(id, SEL, id) NS_RETURNS_RETAINED;
static large_buffer_fn large_buffer_was;
static large_made_fn large_heap_was, large_texture_was;
static id large_buffer(id self, SEL name, NSUInteger length, MTLResourceOptions options) NS_RETURNS_RETAINED;
static id large_buffer(id self, SEL name, NSUInteger length, MTLResourceOptions options)
{
    id<MTLBuffer> b = large_buffer_was(self, name, length, options);
    if (length >= large_from) large_say("buffer", length, b && b.storageMode != MTLStorageModePrivate ? b.contents : NULL, options);
    return b;
}
static id large_heap(id self, SEL name, id d) NS_RETURNS_RETAINED;
static id large_heap(id self, SEL name, id d)
{
    id<MTLHeap> h = large_heap_was(self, name, d);
    if (h && h.size >= large_from) large_say("heap", h.size, NULL, h.resourceOptions);
    return h;
}
static id large_texture(id self, SEL name, id d) NS_RETURNS_RETAINED;
static id large_texture(id self, SEL name, id d)
{
    id<MTLTexture> t = large_texture_was(self, name, d);
    if (t && t.allocatedSize >= large_from) large_say("texture", t.allocatedSize, NULL, t.resourceOptions);
    return t;
}
static void large_blocks_begin(id<MTLDevice> on)
{
    const char *e = getenv("SILICA_METAL_LARGE_MB");
    int mb = e ? atoi(e) : 0;
    if (mb <= 0 || large_from) return;
    large_from = (size_t)mb << 20;
    Class c = object_getClass(on);
    Method buffer = class_getInstanceMethod(c, @selector(newBufferWithLength:options:));
    Method heap = class_getInstanceMethod(c, @selector(newHeapWithDescriptor:));
    Method texture = class_getInstanceMethod(c, @selector(newTextureWithDescriptor:));
    if (buffer) { large_buffer_was = (large_buffer_fn)method_getImplementation(buffer); method_setImplementation(buffer, (IMP)large_buffer); }
    if (heap) { large_heap_was = (large_made_fn)method_getImplementation(heap); method_setImplementation(heap, (IMP)large_heap); }
    if (texture) { large_texture_was = (large_made_fn)method_getImplementation(texture); method_setImplementation(texture, (IMP)large_texture); }
    fprintf(stderr, "silica_metal: large blocks: from %d MiB on each is named with who made it (%s)\n", mb, class_getName(c));
}
#endif
