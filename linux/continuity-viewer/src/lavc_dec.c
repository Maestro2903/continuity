#include <libavcodec/avcodec.h>
#include <libavutil/hwcontext.h>
#include <libavutil/hwcontext_drm.h>
#include <libavutil/hwcontext_vaapi.h>
#include <va/va.h>
#include <libavutil/imgutils.h>
#include <libswscale/swscale.h>
#include <pthread.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

static pthread_mutex_t g_vaapi_mu = PTHREAD_MUTEX_INITIALIZER;
static AVBufferRef *g_vaapi_ctx = NULL;
static int g_vaapi_probed = 0;

static AVBufferRef *get_shared_vaapi_ctx(void) {
    pthread_mutex_lock(&g_vaapi_mu);
    if (!g_vaapi_probed) {
        g_vaapi_probed = 1;
        av_hwdevice_ctx_create(&g_vaapi_ctx, AV_HWDEVICE_TYPE_VAAPI, NULL, NULL, 0);
    }
    AVBufferRef *ref = g_vaapi_ctx ? av_buffer_ref(g_vaapi_ctx) : NULL;
    pthread_mutex_unlock(&g_vaapi_mu);
    return ref;
}

typedef struct LavcDec {
    AVCodecContext *ctx;
    AVBufferRef *hw_ctx;
    enum AVPixelFormat hw_pix_fmt;
    AVFrame *frame;
    AVFrame *sw_frame;
    AVPacket *pkt;
    struct SwsContext *sws;
    int sws_w;
    int sws_h;
    int sws_fmt;
    int is_hw;
} LavcDec;

static enum AVPixelFormat get_hw_format(AVCodecContext *ctx, const enum AVPixelFormat *pix_fmts) {
    LavcDec *d = (LavcDec *)ctx->opaque;
    for (const enum AVPixelFormat *p = pix_fmts; *p != AV_PIX_FMT_NONE; p++) {
        if (*p == d->hw_pix_fmt) {
            return *p;
        }
    }
    return pix_fmts[0];
}

static enum AVCodecID mime_to_codec_id(const char *mime) {
    if (!mime) return AV_CODEC_ID_NONE;
    if (strcmp(mime, "video/hevc") == 0) return AV_CODEC_ID_HEVC;
    if (strcmp(mime, "video/avc") == 0) return AV_CODEC_ID_H264;
    if (strcmp(mime, "video/av01") == 0) return AV_CODEC_ID_AV1;
    if (strcmp(mime, "video/x-vnd.on2.vp9") == 0) return AV_CODEC_ID_VP9;
    return AV_CODEC_ID_NONE;
}

/* VA-API profiles that can carry a stream of this type (any one with a VLD entrypoint will do). */
static int va_profiles_for(enum AVCodecID cid, VAProfile *out, int max) {
    int n = 0;
#define ADD(p) do { if (n < max) out[n++] = (p); } while (0)
    switch (cid) {
    case AV_CODEC_ID_H264:
        ADD(VAProfileH264High); ADD(VAProfileH264Main); ADD(VAProfileH264ConstrainedBaseline);
        break;
    case AV_CODEC_ID_HEVC: ADD(VAProfileHEVCMain); break;
    case AV_CODEC_ID_AV1: ADD(VAProfileAV1Profile0); break;
    case AV_CODEC_ID_VP9: ADD(VAProfileVP9Profile0); break;
    case AV_CODEC_ID_VP8: ADD(VAProfileVP8Version0_3); break;
    default: break;
    }
#undef ADD
    return n;
}

/* Ask the VA-API driver itself whether the GPU can decode this codec. FFmpeg advertising a
 * VAAPI hwaccel only means FFmpeg could use one; older GPUs (e.g. Haswell) lack HEVC/AV1. */
static int va_driver_decodes(AVBufferRef *hw, enum AVCodecID cid) {
    AVHWDeviceContext *dc = (AVHWDeviceContext *)hw->data;
    AVVAAPIDeviceContext *va = (AVVAAPIDeviceContext *)dc->hwctx;
    VAProfile wanted[4];
    int nwanted = va_profiles_for(cid, wanted, 4);
    if (nwanted == 0) return 0;
    int max = vaMaxNumProfiles(va->display);
    if (max <= 0) return 0;
    VAProfile *profiles = calloc((size_t)max, sizeof(VAProfile));
    if (!profiles) return 0;
    int nprof = 0, ok = 0;
    if (vaQueryConfigProfiles(va->display, profiles, &nprof) == VA_STATUS_SUCCESS) {
        for (int i = 0; i < nprof && !ok; i++) {
            for (int w = 0; w < nwanted && !ok; w++) {
                if (profiles[i] != wanted[w]) continue;
                int maxep = vaMaxNumEntrypoints(va->display);
                VAEntrypoint *eps = calloc((size_t)(maxep > 0 ? maxep : 1), sizeof(VAEntrypoint));
                int nep = 0;
                if (eps && vaQueryConfigEntrypoints(va->display, profiles[i], eps, &nep) == VA_STATUS_SUCCESS) {
                    for (int e = 0; e < nep; e++) {
                        if (eps[e] == VAEntrypointVLD) { ok = 1; break; }
                    }
                }
                free(eps);
            }
        }
    }
    free(profiles);
    return ok;
}

int lavc_probe_hw(const char *mime) {
    enum AVCodecID cid = mime_to_codec_id(mime);
    if (cid == AV_CODEC_ID_NONE) return 0;
    const AVCodec *codec = avcodec_find_decoder(cid);
    if (!codec) return 0;
    int has_vaapi = 0;
    for (int i = 0;; i++) {
        const AVCodecHWConfig *cfg = avcodec_get_hw_config(codec, i);
        if (!cfg) break;
        if ((cfg->methods & AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX) &&
            cfg->device_type == AV_HWDEVICE_TYPE_VAAPI) {
            has_vaapi = 1;
            break;
        }
    }
    if (!has_vaapi) return 0;
    AVBufferRef *hw = get_shared_vaapi_ctx();
    if (!hw) {
        return 0;
    }
    int ok = va_driver_decodes(hw, cid);
    av_buffer_unref(&hw);
    return ok;
}

LavcDec *lavc_dec_create(const char *mime, int prefer_hw) {
    enum AVCodecID cid = mime_to_codec_id(mime);
    if (cid == AV_CODEC_ID_NONE) return NULL;
    const AVCodec *codec = avcodec_find_decoder(cid);
    if (!codec) return NULL;

    LavcDec *d = (LavcDec *)calloc(1, sizeof(LavcDec));
    if (!d) return NULL;
    d->hw_pix_fmt = AV_PIX_FMT_NONE;
    d->sws_fmt = AV_PIX_FMT_NONE;

    d->ctx = avcodec_alloc_context3(codec);
    if (!d->ctx) {
        free(d);
        return NULL;
    }
    d->ctx->flags |= AV_CODEC_FLAG_LOW_DELAY;
    d->ctx->flags2 |= AV_CODEC_FLAG2_FAST;
    d->ctx->thread_count = 1;
    d->ctx->opaque = d;

    if (prefer_hw) {
        for (int i = 0;; i++) {
            const AVCodecHWConfig *cfg = avcodec_get_hw_config(codec, i);
            if (!cfg) break;
            if ((cfg->methods & AV_CODEC_HW_CONFIG_METHOD_HW_DEVICE_CTX) &&
                cfg->device_type == AV_HWDEVICE_TYPE_VAAPI) {
                d->hw_ctx = get_shared_vaapi_ctx();
                if (d->hw_ctx) {
                    d->hw_pix_fmt = cfg->pix_fmt;
                    d->ctx->hw_device_ctx = av_buffer_ref(d->hw_ctx);
                    d->ctx->get_format = get_hw_format;
                    /* Android encoders emit plain H.264 Baseline (profile 66), which VA-API only
                     * exposes as Constrained Baseline. Android never uses the Baseline-only tools
                     * (FMO/ASO/redundant slices), so decoding it as Constrained Baseline is safe. */
                    d->ctx->hwaccel_flags |= AV_HWACCEL_FLAG_ALLOW_PROFILE_MISMATCH;
                    d->is_hw = 1;
                }
                break;
            }
        }
    }

    if (avcodec_open2(d->ctx, codec, NULL) < 0) {
        if (d->hw_ctx) av_buffer_unref(&d->hw_ctx);
        avcodec_free_context(&d->ctx);
        free(d);
        return NULL;
    }

    d->frame = av_frame_alloc();
    d->sw_frame = av_frame_alloc();
    d->pkt = av_packet_alloc();
    if (!d->frame || !d->sw_frame || !d->pkt) {
        if (d->frame) av_frame_free(&d->frame);
        if (d->sw_frame) av_frame_free(&d->sw_frame);
        if (d->pkt) av_packet_free(&d->pkt);
        if (d->hw_ctx) av_buffer_unref(&d->hw_ctx);
        avcodec_free_context(&d->ctx);
        free(d);
        return NULL;
    }
    return d;
}

int lavc_dec_is_hw(LavcDec *d) {
    return d ? d->is_hw : 0;
}

int lavc_dec_decode(LavcDec *d, const uint8_t *data, int len,
                    uint32_t **out_pixels, int *out_cap,
                    int *out_w, int *out_h) {
    if (!d || !data || len <= 0) return -1;
    d->pkt->data = (uint8_t *)data;
    d->pkt->size = len;
    int ret = avcodec_send_packet(d->ctx, d->pkt);
    if (ret < 0) return -1;

    int got = 0;
    while (avcodec_receive_frame(d->ctx, d->frame) == 0) {
        AVFrame *src = d->frame;
        if (d->frame->format == d->hw_pix_fmt) {
            if (av_hwframe_transfer_data(d->sw_frame, d->frame, 0) < 0) {
                av_frame_unref(d->frame);
                continue;
            }
            src = d->sw_frame;
        }
        int w = src->width;
        int h = src->height;
        if (w <= 0 || h <= 0) {
            av_frame_unref(d->sw_frame);
            av_frame_unref(d->frame);
            continue;
        }
        int needed = w * h;
        if (*out_cap < needed) {
            uint32_t *nb = (uint32_t *)realloc(*out_pixels, (size_t)needed * sizeof(uint32_t));
            if (!nb) {
                av_frame_unref(d->sw_frame);
                av_frame_unref(d->frame);
                return -1;
            }
            *out_pixels = nb;
            *out_cap = needed;
        }
        if (!d->sws || d->sws_w != w || d->sws_h != h || d->sws_fmt != src->format) {
            if (d->sws) sws_freeContext(d->sws);
            d->sws = sws_getContext(w, h, (enum AVPixelFormat)src->format,
                                    w, h, AV_PIX_FMT_BGR0,
                                    SWS_POINT, NULL, NULL, NULL);
            d->sws_w = w;
            d->sws_h = h;
            d->sws_fmt = src->format;
        }
        if (d->sws) {
            uint8_t *dst_planes[4] = {(uint8_t *)(*out_pixels), NULL, NULL, NULL};
            int dst_stride[4] = {w * 4, 0, 0, 0};
            sws_scale(d->sws, (const uint8_t *const *)src->data, src->linesize,
                      0, h, dst_planes, dst_stride);
            *out_w = w;
            *out_h = h;
            got = 1;
        }
        av_frame_unref(d->sw_frame);
        av_frame_unref(d->frame);
    }
    return got;
}

void lavc_drm_frame_free(AVFrame *drm_frame) {
    if (drm_frame) {
        av_frame_free(&drm_frame);
    }
}

AVFrame *lavc_dec_decode_dmabuf(LavcDec *d, const uint8_t *data, int len, int *out_w, int *out_h) {
    if (!d || !data || len <= 0 || !d->is_hw) return NULL;
    d->pkt->data = (uint8_t *)data;
    d->pkt->size = len;
    if (avcodec_send_packet(d->ctx, d->pkt) < 0) return NULL;

    AVFrame *result = NULL;
    while (avcodec_receive_frame(d->ctx, d->frame) == 0) {
        if (d->frame->format == d->hw_pix_fmt && d->frame->width > 0 && d->frame->height > 0) {
            AVFrame *drm = av_frame_alloc();
            if (drm) {
                drm->format = AV_PIX_FMT_DRM_PRIME;
                if (av_hwframe_map(drm, d->frame, AV_HWFRAME_MAP_READ) >= 0) {
                    if (result) av_frame_free(&result);
                    result = drm;
                    if (out_w) *out_w = d->frame->width;
                    if (out_h) *out_h = d->frame->height;
                } else {
                    av_frame_free(&drm);
                }
            }
        }
        av_frame_unref(d->frame);
    }
    return result;
}

void lavc_dec_destroy(LavcDec *d) {
    if (!d) return;
    if (d->sws) sws_freeContext(d->sws);
    if (d->frame) av_frame_free(&d->frame);
    if (d->sw_frame) av_frame_free(&d->sw_frame);
    if (d->pkt) av_packet_free(&d->pkt);
    if (d->hw_ctx) av_buffer_unref(&d->hw_ctx);
    if (d->ctx) avcodec_free_context(&d->ctx);
    free(d);
}
