// SILICA_METAL_HITCH_MEMORY (on unless 0; needs SILICA_METAL_HITCH_MS): how short of memory the whole Mac was in a long
// frame. A line for every frame past the limit, and one every 5 s to compare it with. "Read back" is what macOS had
// compressed or swapped out and had to bring back in that time; a shortage of memory shows there, not in Metal's numbers.
//
// Called at every present, on the presenting thread only.
#include <mach/mach_host.h>
#include <sys/sysctl.h>

struct hitch_memory {
    u64 at, decompressed, compressed, swapped_in, swapped_out, paged_in, own_decompressed; // since the start, in pages
    u64 free, cached, compressor, footprint; // now: pages, and bytes for the game's footprint
};

static int hitch_memory_ms(void)
{
    static int ms = -1;
    if (ms < 0) {
        const char *off = getenv("SILICA_METAL_HITCH_MEMORY"), *e = getenv("SILICA_METAL_HITCH_MS");
        ms = (off && !strcmp(off, "0")) || !e || atoi(e) <= 0 ? 0 : atoi(e);
    }
    return ms;
}

static int hitch_memory_read(struct hitch_memory *m)
{
    static mach_port_t host;
    if (!host) host = mach_host_self();
    vm_statistics64_data_t v;
    mach_msg_type_number_t n = HOST_VM_INFO64_COUNT;
    if (host_statistics64(host, HOST_VM_INFO64, (host_info64_t)&v, &n) != KERN_SUCCESS) return 0;
    task_vm_info_data_t t;
    memset(&t, 0, sizeof t);
    n = TASK_VM_INFO_COUNT;
    if (task_info(mach_task_self(), TASK_VM_INFO, (task_info_t)&t, &n) != KERN_SUCCESS) memset(&t, 0, sizeof t);
    *m = (struct hitch_memory){
        .at = clock_gettime_nsec_np(CLOCK_UPTIME_RAW),
        .decompressed = v.decompressions, .compressed = v.compressions, .swapped_in = v.swapins, .swapped_out = v.swapouts,
        .paged_in = v.pageins, .own_decompressed = (u64)t.decompressions,
        .free = v.free_count, .cached = v.external_page_count, .compressor = v.compressor_page_count,
        .footprint = t.phys_footprint,
    };
    return 1;
}

static void hitch_memory_say(const char *what, const struct hitch_memory *was, const struct hitch_memory *now)
{
    const double mib = (double)vm_kernel_page_size / 1048576.0;
    int pressure = 0, level = 0;
    size_t size = sizeof pressure;
    if (sysctlbyname("kern.memorystatus_vm_pressure_level", &pressure, &size, NULL, 0) != 0) pressure = 0;
    size = sizeof level;
    if (sysctlbyname("kern.memorystatus_level", &level, &size, NULL, 0) != 0) level = -1;
    struct xsw_usage swap;
    size = sizeof swap;
    if (sysctlbyname("vm.swapusage", &swap, &size, NULL, 0) != 0) memset(&swap, 0, sizeof swap);
    fprintf(stderr, "silica_metal: system memory, %s %.0f ms: pressure %s, %d%% available, free %.0f MiB, files %.0f MiB, compressor %.0f MiB, "
                    "swap used %.0f MiB, game %.2f GiB; read back %.1f MiB (the game's own %.1f), compressed %.1f, "
                    "swapped in %.1f, out %.1f, files read %.1f MiB (SILICA_METAL_HITCH_MEMORY)\n",
            what, (double)(now->at - was->at) / 1e6,
            pressure == 1 ? "normal" : pressure == 2 ? "WARNING" : pressure == 4 ? "CRITICAL" : "?", level,
            (double)now->free * mib, (double)now->cached * mib, (double)now->compressor * mib,
            (double)swap.xsu_used / 1048576.0, (double)now->footprint / 1073741824.0,
            (double)(now->decompressed - was->decompressed) * mib, (double)(now->own_decompressed - was->own_decompressed) * mib,
            (double)(now->compressed - was->compressed) * mib, (double)(now->swapped_in - was->swapped_in) * mib,
            (double)(now->swapped_out - was->swapped_out) * mib, (double)(now->paged_in - was->paged_in) * mib);
}

static void hitch_memory_present(void)
{
    const int limit = hitch_memory_ms();
    if (!limit) return;
    static struct hitch_memory last, window;
    struct hitch_memory now;
    if (!hitch_memory_read(&now)) return;
    if (!last.at) window = now;
    else if (now.at - last.at >= (u64)limit * 1000000ull) hitch_memory_say("a long frame of", &last, &now);
    if (now.at - window.at >= 5000000000ull) {
        hitch_memory_say("the last", &window, &now);
        window = now;
    }
    last = now;
}
