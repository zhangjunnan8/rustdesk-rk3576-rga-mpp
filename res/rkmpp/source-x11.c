/* Numbered 1080p X11 animation with an absolute clock for the Windows observer. */
#define _POSIX_C_SOURCE 200809L
#include <X11/Xlib.h>
#include <errno.h>
#include <poll.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

enum { W = 1920, H = 1080, CELL = 20 };
static const unsigned long colors[] = {0x4995be, 0xe8b66e, 0x84c7a3, 0xcf786e, 0xa1a4d7, 0xe6dcc7};

static int64_t ns(clockid_t clock)
{
    struct timespec t;
    clock_gettime(clock, &t);
    return (int64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}

static void draw(Display *d, Window w, Pixmap back, GC gc, unsigned n, int phase)
{
    XSetForeground(d, gc, 0x152431);
    XFillRectangle(d, back, gc, 0, 0, W, H);
    for (int row = 0; row < 18; row++) {
        XRectangle tiles[13];
        for (int col = 0; col < 13; col++) {
            int x = (col * 164 + phase * (2 + row % 4)) % (W + 160) - 128;
            tiles[col] = (XRectangle){x, row * 60 + 6, 128, 45};
        }
        XSetForeground(d, gc, colors[row % 6]);
        XFillRectangles(d, back, gc, tiles, 13);
    }
    int x = (W - 28*CELL)/2, y = H/2;
    XSetForeground(d, gc, 0x00ffff);
    XFillRectangle(d, back, gc, x, y, 2*CELL, 32);
    for (int i = 0; i < 24; i++) {
        int bit = ((n >> (i % 12)) & 1) ^ (i / 12);
        XSetForeground(d, gc, bit ? 0xffffff : 0);
        XFillRectangle(d, back, gc, x+(i+2)*CELL, y, CELL, 32);
    }
    XSetForeground(d, gc, 0xff00ff);
    XFillRectangle(d, back, gc, x+26*CELL, y, 2*CELL, 32);
    XCopyArea(d, back, w, gc, 0, 0, W, H, 0, 0);
    XSync(d, False);
}

int main(int argc, char **argv)
{
    if (argc != 6 || strcmp(argv[1],"--source") || strcmp(argv[2],"--duration") ||
        strcmp(argv[4],"--rate")) return 2;
    int duration = atoi(argv[3]), rate = atoi(argv[5]);
    if (duration < 6 || duration > 40 || (rate != 30 && rate != 60)) return 2;
    Display *d = XOpenDisplay(NULL);
    if (!d) return 2;
    int scr = DefaultScreen(d);
    if (DisplayWidth(d,scr) != W || DisplayHeight(d,scr) != H) return 2;
    XSetWindowAttributes attrs = {.override_redirect = True};
    Window w = XCreateWindow(d, RootWindow(d,scr), 0, 0, W, H, 0, CopyFromParent,
                             InputOutput, CopyFromParent, CWOverrideRedirect, &attrs);
    XStoreName(d,w,"K7 1080p display measurement");
    GC gc = XCreateGC(d, w, 0, NULL);
    Pixmap back = XCreatePixmap(d, w, W, H, DefaultDepth(d,scr));
    XMapRaised(d,w);
    draw(d,w,back,gc,0,0);
    puts("READY"); fflush(stdout);
    char line[32];
    struct pollfd input = {.fd = 0, .events = POLLIN};
    int warmup = 0;
    for (;;) {
        /* Keep the marker visible to observers that subscribe after the first presentation. */
        int ready = poll(&input, 1, 120);
        if (!ready) { draw(d,w,back,gc,0,++warmup); continue; }
        if (ready < 0) { if (errno == EINTR) continue; return 2; }
        if (!fgets(line,sizeof(line),stdin)) { XCloseDisplay(d); return 0; }
        line[strcspn(line,"\r\n")] = '\0';
        if (!strcmp(line,"START")) break;
        if (strcmp(line,"CLOCK")) return 2;
        printf("%lld\n",(long long)ns(CLOCK_REALTIME)); fflush(stdout);
    }
    int64_t stamps[2400], start = ns(CLOCK_MONOTONIC);
    int n = 0, tick = 0;
    while (tick < duration*rate && n < 2400) {
        int64_t due = start + (int64_t)tick*1000000000/rate;
        struct timespec deadline = {due / 1000000000, due % 1000000000};
        while (clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &deadline, NULL) == EINTR) {}
        if (ns(CLOCK_MONOTONIC) - start >= (int64_t)duration*1000000000) break;
        stamps[n++] = ns(CLOCK_REALTIME);
        draw(d,w,back,gc,n,tick);
        tick = (int)((ns(CLOCK_MONOTONIC)-start)*rate/1000000000) + 1;
    }
    XCloseDisplay(d);
    putchar('[');
    for (int i = 0; i < n; i++) printf("%s%lld", i ? "," : "", (long long)stamps[i]);
    puts("]");
    return 0;
}
