#include <opus/opus.h>
#include <pulse/error.h>
#include <pulse/simple.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

#define MAX_OPUS_FRAMES 5760

typedef struct {
    pa_simple *pa;
    OpusDecoder *dec;
    int channels;
    int is_opus;
    int16_t *pcm_buf;
} AudioOut;

void *audio_out_create(int is_opus, int sample_rate, int channels) {
    if (sample_rate <= 0 || channels <= 0 || channels > 2) return NULL;

    pa_sample_spec ss;
    ss.format = PA_SAMPLE_S16LE;
    ss.rate = (uint32_t)sample_rate;
    ss.channels = (uint8_t)channels;

    uint32_t bytes_per_sec = (uint32_t)(sample_rate * channels * 2);
    pa_buffer_attr attr;
    attr.maxlength = (uint32_t)-1;
    attr.tlength = (bytes_per_sec * 40) / 1000;
    attr.prebuf = (bytes_per_sec * 15) / 1000;
    attr.minreq = (bytes_per_sec * 10) / 1000;
    attr.fragsize = (uint32_t)-1;

    int err = 0;
    pa_simple *pa = pa_simple_new(
        NULL,
        "ProjectContinuity",
        PA_STREAM_PLAYBACK,
        NULL,
        "App Cast Audio",
        &ss,
        NULL,
        &attr,
        &err
    );
    if (!pa) {
        fprintf(stderr, "audio_out: pa_simple_new failed: %s\n", pa_strerror(err));
        return NULL;
    }

    OpusDecoder *dec = NULL;
    int16_t *pcm_buf = NULL;
    if (is_opus) {
        int opus_err = 0;
        dec = opus_decoder_create(sample_rate, channels, &opus_err);
        if (!dec || opus_err != OPUS_OK) {
            fprintf(stderr, "audio_out: opus_decoder_create failed: %s\n", opus_strerror(opus_err));
            pa_simple_free(pa);
            return NULL;
        }
        pcm_buf = (int16_t *)malloc((size_t)(MAX_OPUS_FRAMES * channels) * sizeof(int16_t));
        if (!pcm_buf) {
            opus_decoder_destroy(dec);
            pa_simple_free(pa);
            return NULL;
        }
    }

    AudioOut *ctx = (AudioOut *)calloc(1, sizeof(AudioOut));
    if (!ctx) {
        if (pcm_buf) free(pcm_buf);
        if (dec) opus_decoder_destroy(dec);
        pa_simple_free(pa);
        return NULL;
    }
    ctx->pa = pa;
    ctx->dec = dec;
    ctx->channels = channels;
    ctx->is_opus = is_opus;
    ctx->pcm_buf = pcm_buf;
    return ctx;
}

int audio_out_write(void *ptr, const uint8_t *data, int len) {
    AudioOut *ctx = (AudioOut *)ptr;
    if (!ctx || !data || len <= 0) return -1;

    int err = 0;
    if (ctx->is_opus) {
        static int logged = 0;
        static int logged_loud = 0;
        int frames = opus_decode(ctx->dec, data, (opus_int32)len, ctx->pcm_buf, MAX_OPUS_FRAMES, 0);
        if (frames < 0) {
            if (logged < 5) {
                fprintf(stderr, "audio_out: opus_decode(len=%d) error: %s\n", len, opus_strerror(frames));
                logged++;
            }
            return 0;
        }
        if (logged == 0) {
            fprintf(stderr, "audio_out: first opus frame decoded: len=%d -> %d samples\n", len, frames);
            logged = 1;
        }
        if (!logged_loud && len > 10) {
            fprintf(stderr, "audio_out: first non-silent opus frame: len=%d -> %d samples\n", len, frames);
            logged_loud = 1;
        }
        if (frames > 0) {
            size_t bytes = (size_t)(frames * ctx->channels * 2);
            if (pa_simple_write(ctx->pa, ctx->pcm_buf, bytes, &err) < 0) {
                return -1;
            }
        }
        return 0;
    }

    if (pa_simple_write(ctx->pa, data, (size_t)len, &err) < 0) {
        return -1;
    }
    return 0;
}

void audio_out_destroy(void *ptr) {
    AudioOut *ctx = (AudioOut *)ptr;
    if (!ctx) return;
    if (ctx->pa) pa_simple_free(ctx->pa);
    if (ctx->dec) opus_decoder_destroy(ctx->dec);
    if (ctx->pcm_buf) free(ctx->pcm_buf);
    free(ctx);
}
