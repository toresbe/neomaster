/* presenttest: full-screen window, two pixmaps, PresentPixmap each frame; reports whether Present
 * flipped or copied, the msc/ust pacing, and a moving bar to look at.  Usage: presenttest [frames] */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <xcb/xcb.h>
#include <xcb/present.h>
int main(int argc, char **argv) {
    int frames = argc > 1 ? atoi(argv[1]) : 300;
    xcb_connection_t *c = xcb_connect(NULL, NULL);
    xcb_screen_t *s = xcb_setup_roots_iterator(xcb_get_setup(c)).data;
    int W = s->width_in_pixels, H = s->height_in_pixels;
    xcb_window_t w = xcb_generate_id(c);
    uint32_t vals[] = { s->black_pixel, 1 };
    xcb_create_window(c, s->root_depth, w, s->root, 0, 0, W, H, 0, XCB_WINDOW_CLASS_INPUT_OUTPUT, s->root_visual,
                      XCB_CW_BACK_PIXEL | XCB_CW_OVERRIDE_REDIRECT, vals);
    xcb_map_window(c, w);
    xcb_present_query_version_reply_t *v = xcb_present_query_version_reply(c, xcb_present_query_version(c, 1, 2), NULL);
    if (!v) { fprintf(stderr, "no Present\n"); return 1; }
    uint32_t eid = xcb_generate_id(c);
    xcb_present_select_input(c, eid, w, XCB_PRESENT_EVENT_MASK_COMPLETE_NOTIFY | XCB_PRESENT_EVENT_MASK_IDLE_NOTIFY);
    xcb_pixmap_t pix[2]; xcb_gcontext_t gc = xcb_generate_id(c);
    xcb_create_gc(c, gc, w, 0, NULL);
    for (int i = 0; i < 2; i++) { pix[i] = xcb_generate_id(c); xcb_create_pixmap(c, s->root_depth, pix[i], w, W, H); }
    int flips = 0, copies = 0, skipped = 0; uint64_t msc0 = 0, ust0 = 0, lastmsc = 0, lastust = 0;
    for (int f = 0; f < frames; f++) {
        xcb_pixmap_t p = pix[f & 1];
        uint32_t bg = 0x101828; xcb_change_gc(c, gc, XCB_GC_FOREGROUND, &bg);
        xcb_rectangle_t all = { 0, 0, W, H }; xcb_poly_fill_rectangle(c, p, gc, 1, &all);
        uint32_t fg = 0xffffff; xcb_change_gc(c, gc, XCB_GC_FOREGROUND, &fg);
        xcb_rectangle_t bar = { (int16_t)((f * 16) % W), 0, 24, H }; xcb_poly_fill_rectangle(c, p, gc, 1, &bar);
        xcb_present_pixmap(c, w, p, f, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, NULL);
        xcb_flush(c);
        for (;;) {
            xcb_generic_event_t *e = xcb_wait_for_event(c);
            if (!e) return 1;
            if ((e->response_type & 0x7f) == XCB_GE_GENERIC) {
                xcb_present_generic_event_t *g = (void *)e;
                if (g->evtype == XCB_PRESENT_EVENT_COMPLETE_NOTIFY) {
                    xcb_present_complete_notify_event_t *cn = (void *)e;
                    if (cn->mode == XCB_PRESENT_COMPLETE_MODE_FLIP) flips++;
                    else if (cn->mode == XCB_PRESENT_COMPLETE_MODE_COPY) copies++;
                    else skipped++;
                    if (!f) { msc0 = cn->msc; ust0 = cn->ust; }
                    if (f && cn->msc != lastmsc + 1 && f < 20) printf("frame %d: msc %llu after %llu\n", f, (unsigned long long)cn->msc, (unsigned long long)lastmsc);
                    lastmsc = cn->msc; lastust = cn->ust;
                    free(e); break;
                }
            }
            free(e);
        }
    }
    printf("%d frames: %d flips, %d copies, %d skipped; msc %llu..%llu (%llu frames), %.2f Hz by ust\n", frames, flips, copies, skipped,
           (unsigned long long)msc0, (unsigned long long)lastmsc, (unsigned long long)(lastmsc - msc0),
           lastust > ust0 ? (lastmsc - msc0) * 1e6 / (double)(lastust - ust0) : 0.0);
    return 0;
}
