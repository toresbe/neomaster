/* opbench: time X Render operations like neomaster's on the real server.
 * Each test runs N ops into an offscreen depth-24 pixmap, then reads back a pixel they all
 * cover (EXA then waits for the engines); prints microseconds per op.
 * Build: gcc -O2 -o opbench opbench.c -lX11 -lXrender -lm
 * Usage: DISPLAY=:0 ./opbench [N=200] */
#include <X11/Xlib.h>
#include <X11/extensions/Xrender.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static Display *dpy; static Window root;
static double now(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC, &t); return t.tv_sec + t.tv_nsec * 1e-9; }

static Picture argb_image(int w, int h) {
    XRenderPictFormat *f = XRenderFindStandardFormat(dpy, PictStandardARGB32);
    Pixmap pm = XCreatePixmap(dpy, root, w, h, 32);
    XImage *im = XCreateImage(dpy, DefaultVisual(dpy, 0), 32, ZPixmap, 0, malloc(w * h * 4), w, h, 32, 0);
    for (int y = 0; y < h; y++) for (int x = 0; x < w; x++) {
        unsigned a = (x * 255 / w + y * 255 / h) / 2;
        unsigned c = a * ((x ^ y) & 255) / 255;
        ((unsigned *)im->data)[y * w + x] = a << 24 | c << 16 | (a / 2) << 8 | (a - c / 2);
    }
    GC gc = XCreateGC(dpy, pm, 0, 0);
    XPutImage(dpy, pm, gc, im, 0, 0, 0, 0, w, h);
    XFreeGC(dpy, gc); XDestroyImage(im);
    Picture p = XRenderCreatePicture(dpy, pm, f, 0, 0);
    XRenderSetPictureFilter(dpy, p, "bilinear", 0, 0);
    return p;
}
static Picture solid(int a) {
    XRenderColor c = { 0x8000, 0x4000, 0xffff, a };
    return XRenderCreateSolidFill(dpy, &c);
}
static XTransform xf(double s, double ang) {
    double c = cos(ang) / s, sn = sin(ang) / s;
    XTransform t = {{{ XDoubleToFixed(c), XDoubleToFixed(-sn), XDoubleToFixed(20) },
                     { XDoubleToFixed(sn), XDoubleToFixed(c), XDoubleToFixed(-30) },
                     { 0, 0, XDoubleToFixed(1) }}};
    return t;
}
/* Wait for the GPU: reading a pixel back makes EXA wait for the engines. */
static void finish(Pixmap pm) {
    XImage *im = XGetImage(dpy, pm, 105, 105, 1, 1, AllPlanes, ZPixmap);
    if (im) XDestroyImage(im);
}
static XTransform ident = {{{ 65536, 0, 0 }, { 0, 65536, 0 }, { 0, 0, 65536 }}};

int main(int argc, char **argv) {
    int n = argc > 1 ? atoi(argv[1]) : 200;
    dpy = XOpenDisplay(0); if (!dpy) return 1; root = DefaultRootWindow(dpy);
    Pixmap dpm = XCreatePixmap(dpy, root, 1024, 768, 24), spm = XCreatePixmap(dpy, root, 1024, 768, 24);
    XRenderPictFormat *f24 = XRenderFindStandardFormat(dpy, PictStandardRGB24);
    Picture dst = XRenderCreatePicture(dpy, dpm, f24, 0, 0), scr = XRenderCreatePicture(dpy, spm, f24, 0, 0);
    Picture cover = argb_image(177, 177), small = argb_image(16, 16), beam = argb_image(601, 101);
    Picture fade = solid(0x8000), tint = solid(0xc000);
    XRenderColor bg = { 0x1000, 0x1000, 0x2000, 0xffff };
    XRenderFillRectangle(dpy, PictOpSrc, dst, &bg, 0, 0, 1024, 768);
    XRenderFillRectangle(dpy, PictOpSrc, scr, &bg, 0, 0, 1024, 768);
    XSync(dpy, 0);
    double t0, dt;
#define BENCH(label, body) do { \
        for (int i = 0; i < 5; i++) { body; } finish(dpm); \
        t0 = now(); for (int i = 0; i < n; i++) { body; } finish(dpm); dt = now() - t0; \
        printf("%-44s %8.1f us/op\n", label, dt * 1e6 / n); fflush(stdout); } while (0)
    BENCH("sync round trip", XSync(dpy, 0));
    BENCH("fill SRC 16x16", XRenderFillRectangle(dpy, PictOpSrc, dst, &bg, 100, 100, 16, 16));
    BENCH("fill SRC 300x150", XRenderFillRectangle(dpy, PictOpSrc, dst, &bg, 100, 100, 300, 150));
    BENCH("fill OVER(a=.5) 300x150", { XRenderColor c = bg; c.alpha = 0x8000; XRenderFillRectangle(dpy, PictOpOver, dst, &c, 100, 100, 300, 150); });
    BENCH("copy SRC 1024x768", XRenderComposite(dpy, PictOpSrc, scr, 0, dst, 0, 0, 0, 0, 0, 0, 1024, 768));
    BENCH("copy SRC 300x150", XRenderComposite(dpy, PictOpSrc, scr, 0, dst, 0, 0, 0, 0, 100, 100, 300, 150));
    XRenderSetPictureTransform(dpy, small, &ident);
    BENCH("OVER argb 16x16", XRenderComposite(dpy, PictOpOver, small, 0, dst, 0, 0, 0, 0, 100, 100, 16, 16));
    XRenderSetPictureTransform(dpy, cover, &ident);
    BENCH("OVER argb 177x177", XRenderComposite(dpy, PictOpOver, cover, 0, dst, 0, 0, 0, 0, 100, 100, 177, 177));
    BENCH("ADD argb 177x177", XRenderComposite(dpy, PictOpAdd, cover, 0, dst, 0, 0, 0, 0, 100, 100, 177, 177));
    BENCH("OVER argb 177x177 faded", XRenderComposite(dpy, PictOpOver, cover, fade, dst, 0, 0, 0, 0, 100, 100, 177, 177));
    { XTransform s = xf(96.0 / 177, 0); XRenderSetPictureTransform(dpy, cover, &s); }
    BENCH("OVER argb 177->96 scaled", XRenderComposite(dpy, PictOpOver, cover, 0, dst, 0, 0, 0, 0, 100, 100, 96, 96));
    BENCH("ADD argb 177->96 scaled faded", XRenderComposite(dpy, PictOpAdd, cover, fade, dst, 0, 0, 0, 0, 100, 100, 96, 96));
    { XTransform s = xf(1, 0.35); XRenderSetPictureTransform(dpy, beam, &s); }
    BENCH("ADD tint x beam 601x101 rotated (box 620x300)", XRenderComposite(dpy, PictOpAdd, tint, beam, dst, 0, 0, 0, 0, 100, 100, 620, 300));
    BENCH("ADD tint x beam rotated (box 64x64)", XRenderComposite(dpy, PictOpAdd, tint, beam, dst, 0, 0, 0, 0, 100, 100, 64, 64));
    XRenderSetPictureTransform(dpy, beam, &ident);
    BENCH("ADD tint x beam 601x101 identity", XRenderComposite(dpy, PictOpAdd, tint, beam, dst, 0, 0, 0, 0, 100, 100, 601, 101));
    BENCH("OVER argb 601x101 identity", XRenderComposite(dpy, PictOpOver, beam, 0, dst, 0, 0, 0, 0, 100, 100, 601, 101));
    XRenderSetPictureFilter(dpy, cover, "nearest", 0, 0);
    XRenderSetPictureTransform(dpy, cover, &ident);
    BENCH("OVER argb 177x177 NEAREST", XRenderComposite(dpy, PictOpOver, cover, 0, dst, 0, 0, 0, 0, 100, 100, 177, 177));
    BENCH("OVER argb 177x177 faded NEAREST", XRenderComposite(dpy, PictOpOver, cover, fade, dst, 0, 0, 0, 0, 100, 100, 177, 177));
    return 0;
}
