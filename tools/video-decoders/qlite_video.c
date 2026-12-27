// AV1 (dav1d) and VP9 (libvpx) behind a few calls, for Windows without its own decoders for
// them (src/win/own_decoder.rs). Frames come out as 8-bit NV12, whatever the file holds.
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>
#include <dav1d/dav1d.h>
#include <vpx/vpx_decoder.h>
#include <vpx/vp8dx.h>

// No frame larger than 8K: a damaged or hostile header can't ask for more memory.
#define MAX_PIXELS (8192u * 4352u)

typedef struct {
    int av1, held, dry, draining;
    int64_t pts;
    Dav1dContext *d;
    Dav1dData pend;
    Dav1dPicture pic;
    vpx_codec_ctx_t v;
    vpx_image_t *img;
} Qv;

void qv_close(Qv *q);

Qv *qv_open(int av1, int threads) {
    Qv *q = calloc(1, sizeof *q);
    if (!q) return NULL;
    q->av1 = av1;
    q->dry = 1;
    if (av1) {
        Dav1dSettings s;
        dav1d_default_settings(&s);
        s.n_threads = threads;
        // Two frames at once at most: more only costs memory.
        s.max_frame_delay = threads > 1 ? 2 : 1;
        s.frame_size_limit = MAX_PIXELS;
        s.logger.callback = NULL;
        if (dav1d_open(&q->d, &s) == 0) return q;
    } else {
        vpx_codec_dec_cfg_t cfg = { .threads = (unsigned)threads };
        if (vpx_codec_dec_init(&q->v, vpx_codec_vp9_dx(), &cfg, 0) == VPX_CODEC_OK) {
            vpx_codec_control(&q->v, VP9D_SET_ROW_MT, 1);
            return q;
        }
    }
    free(q);
    return NULL;
}

static void drop(Qv *q) {
    if (q->held && q->av1) dav1d_picture_unref(&q->pic);
    q->held = 0;
}

// One packet. 0: taken (or damaged and skipped); 1: take the waiting frame first.
int qv_send(Qv *q, const uint8_t *data, size_t len, int64_t pts) {
    if (q->held || (q->av1 && q->pend.sz)) return 1;
    if (!len) return 0;
    q->draining = 0;
    if (q->av1) {
        uint8_t *to = dav1d_data_create(&q->pend, len);
        if (!to) return -1;
        memcpy(to, data, len);
        q->pend.m.timestamp = pts;
        q->dry = 0;
        return 0;
    }
    vpx_codec_stream_info_t si = { .sz = sizeof si };
    if (vpx_codec_peek_stream_info(vpx_codec_vp9_dx(), data, (unsigned)len, &si) == VPX_CODEC_OK && (uint64_t)si.w * si.h > MAX_PIXELS) return -1;
    q->pts = pts;
    q->dry = vpx_codec_decode(&q->v, data, (unsigned)len, NULL, 0) != VPX_CODEC_OK;
    return 0;
}

// The next frame, held until qv_copy. 1: there is one, with its size and time; 0: send more.
int qv_next(Qv *q, int *w, int *h, int64_t *pts) {
    if (!q->held && !q->dry) {
        if (q->av1) {
            for (;;) {
                if (q->pend.sz) {
                    int r = dav1d_send_data(q->d, &q->pend);
                    if (r < 0 && r != DAV1D_ERR(EAGAIN)) dav1d_data_unref(&q->pend);
                }
                memset(&q->pic, 0, sizeof q->pic);
                int r = dav1d_get_picture(q->d, &q->pic);
                if (r == 0) { q->held = 1; q->dry = !q->pend.sz && !q->draining; break; }
                // A damaged frame is skipped.
                if (q->pend.sz || (r != DAV1D_ERR(EAGAIN) && q->draining)) continue;
                q->dry = 1;
                break;
            }
        } else {
            vpx_codec_iter_t it = NULL;
            q->img = vpx_codec_get_frame(&q->v, &it);
            q->held = q->img != NULL;
            q->dry = 1;
        }
    }
    if (!q->held) return 0;
    *w = q->av1 ? q->pic.p.w : (int)q->img->d_w;
    *h = q->av1 ? q->pic.p.h : (int)q->img->d_h;
    *pts = q->av1 ? q->pic.m.timestamp : q->pts;
    return 1;
}

// `shift`: how far 16-bit samples go down to 8 bits; -1 for samples of one byte.
static inline uint8_t at(const uint8_t *row, int x, int shift) {
    return shift < 0 ? row[x] : (uint8_t)(((const uint16_t *)row)[x] >> shift);
}

// Copies the held frame into NV12 of w x h (both even; cropped or padded to fit) and lets it go.
void qv_copy(Qv *q, uint8_t *out, int w, int h) {
    if (!q->held) return;
    const uint8_t *y, *u, *v;
    ptrdiff_t ys, us, vs;
    int fw, fh, shift, sx, sy, grey = 0;
    if (q->av1) {
        const Dav1dPicture *p = &q->pic;
        y = p->data[0]; u = p->data[1]; v = p->data[2];
        ys = p->stride[0]; us = vs = p->stride[1];
        fw = p->p.w; fh = p->p.h; shift = p->p.bpc > 8 ? p->p.bpc - 8 : -1;
        grey = p->p.layout == DAV1D_PIXEL_LAYOUT_I400;
        sx = p->p.layout != DAV1D_PIXEL_LAYOUT_I444;
        sy = p->p.layout == DAV1D_PIXEL_LAYOUT_I420;
    } else {
        const vpx_image_t *p = q->img;
        y = p->planes[0]; u = p->planes[1]; v = p->planes[2];
        ys = p->stride[0]; us = p->stride[1]; vs = p->stride[2];
        fw = (int)p->d_w; fh = (int)p->d_h;
        shift = (p->fmt & VPX_IMG_FMT_HIGHBITDEPTH) ? (int)p->bit_depth - 8 : -1;
        sx = p->x_chroma_shift; sy = p->y_chroma_shift;
    }
    const int cw = fw < w ? fw : w, ch = fh < h ? fh : h;
    // Black and no colour where the frame doesn't reach.
    if (cw < w || ch < h) memset(out, 16, (size_t)w * h);
    if (cw < w || ch < h || grey) memset(out + (size_t)w * h, 128, (size_t)w * h / 2);
    for (int r = 0; r < ch; r++) {
        const uint8_t *s = y + r * ys;
        uint8_t *d = out + (size_t)r * w;
        if (shift < 0) memcpy(d, s, cw);
        else for (int x = 0; x < cw; x++) d[x] = at(s, x, shift);
    }
    if (!grey) for (int r = 0; r < (ch + 1) / 2; r++) {
        const uint8_t *a = u + (sy ? r : r * 2) * us, *b = v + (sy ? r : r * 2) * vs;
        uint8_t *d = out + (size_t)w * h + (size_t)r * w;
        const int n = (cw + 1) / 2;
        if (shift < 0 && sx) for (int x = 0; x < n; x++) { d[2 * x] = a[x]; d[2 * x + 1] = b[x]; }
        else for (int x = 0; x < n; x++) {
            const int from = sx ? x : 2 * x;
            d[2 * x] = at(a, from, shift);
            d[2 * x + 1] = at(b, from, shift);
        }
    }
    drop(q);
}

// No more packets: qv_next gives what is left.
void qv_drain(Qv *q) {
    q->draining = 1;
    if (q->av1) q->dry = 0;
}

// Forgets everything sent (a jump).
void qv_flush(Qv *q) {
    drop(q);
    q->dry = 1;
    q->draining = 0;
    if (q->av1) {
        if (q->pend.sz) dav1d_data_unref(&q->pend);
        dav1d_flush(q->d);
    } else {
        vpx_codec_iter_t it = NULL;
        while (vpx_codec_get_frame(&q->v, &it)) {}
    }
}

void qv_close(Qv *q) {
    if (!q) return;
    drop(q);
    if (q->av1) {
        if (q->pend.sz) dav1d_data_unref(&q->pend);
        dav1d_close(&q->d);
    } else vpx_codec_destroy(&q->v);
    free(q);
}
