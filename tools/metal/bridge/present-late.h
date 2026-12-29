// SILICA_METAL_PRESENT_LATER (crates/silica-gpu/src/metal/present_later.rs): the submit thread does not wait for the
// display's next drawables (20 ms a frame, with the next frame's finished work behind it). It copies the title's picture
// and sends all but the drawable passes; `silica-present` (mtl4-present.h) asks for the drawables, draws and shows them.
//
// One such present at a time: the next one, and any other way to present, first waits until that thread is through
// (`late_settle`), so the counter, the panels and the argument tables have one user. The title is let go once the
// drawables are there (`present_taken`), as before: it gets no further ahead of the display.

struct present_taken_args { u64 waited_ns; };
static pthread_mutex_t late_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t late_told = PTHREAD_COND_INITIALIZER;
static u64 late_asked, late_taken, late_done, late_waited_ns;

static void late_begin(void)
{
    pthread_mutex_lock(&late_lock);
    late_asked++;
    pthread_mutex_unlock(&late_lock);
}
static void late_tell(u64 *what, u64 waited)
{
    pthread_mutex_lock(&late_lock);
    ++*what;
    late_waited_ns += waited;
    pthread_cond_broadcast(&late_told);
    pthread_mutex_unlock(&late_lock);
}
static void late_settle(void)
{
    pthread_mutex_lock(&late_lock);
    while (late_done < late_asked) pthread_cond_wait(&late_told, &late_lock);
    pthread_mutex_unlock(&late_lock);
}
// What the presents since the last call waited for drawables.
static u64 late_take_waited(void)
{
    pthread_mutex_lock(&late_lock);
    u64 ns = late_waited_ns;
    late_waited_ns = 0;
    pthread_mutex_unlock(&late_lock);
    return ns;
}
// Entry 30: returns once every present sent so far has its drawables.
static NTSTATUS present_taken(void *p)
{
    struct present_taken_args *a = p;
    u64 from = now_ns();
    pthread_mutex_lock(&late_lock);
    while (late_taken < late_asked) pthread_cond_wait(&late_told, &late_lock);
    pthread_mutex_unlock(&late_lock);
    a->waited_ns = now_ns() - from;
    return 0;
}
