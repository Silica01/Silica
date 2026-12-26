// SILICA_METAL_FRAME_TIMES=<file> (diagnostics, off when unset): who waits for whom from frame to frame. A line for each
// step, all times in microseconds of the clock now_ns() reads:
//   enter <when a submission of the title reached the bridge> <when it had the submit lock>
//   drawable <when a present asked for its drawables> <when it had them>
//   <a command buffer's name, _ for a space> <commit> <start on the GPU> <end on the GPU> <when the processor heard of it>
#ifndef SILICA_FRAME_TIMES_H
#define SILICA_FRAME_TIMES_H

static FILE *ft_file;
static int ft_on(void)
{
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        const char *e = getenv("SILICA_METAL_FRAME_TIMES");
        if (!e || !*e) return;
        ft_file = fopen(e, "w");
        if (ft_file) setvbuf(ft_file, NULL, _IOFBF, 1 << 20);
        fprintf(stderr, "silica_metal: the steps from frame to frame are written to %s\n", ft_file ? "the file asked for" : "nothing, the file would not open");
    });
    return ft_file != NULL;
}
static void ft_span(const char *what, u64 from_ns, u64 to_ns)
{
    if (ft_on()) fprintf(ft_file, "%s %.1f %.1f\n", what, from_ns / 1e3, to_ns / 1e3);
}
static void ft_buffer(const char *what, u64 commit_ns, double start_s, double end_s)
{
    if (!ft_on()) return;
    char name[64];
    snprintf(name, sizeof name, "%s", what);
    for (char *c = name; *c; c++) if (*c == ' ') *c = '_';
    fprintf(ft_file, "%s %.1f %.1f %.1f %.1f\n", name, commit_ns / 1e3, start_s * 1e6, end_s * 1e6, now_ns() / 1e3);
}

#endif
