/* Rockchip MPP owns the DMA input buffer and the returned Annex B access unit. */
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <rockchip/rk_mpi.h>
#include <rockchip/rk_venc_cfg.h>
#ifdef RD_RGA
#include <im2d.h>
#include <unistd.h>
#endif

struct rd_mpp {
    MppCtx ctx;
    MppApi *api;
    MppEncCfg cfg;
    MppBufferGroup group;
    MppBuffer input;
    MppPacket output;
    int width, height, stride, rows;
#ifdef RD_RGA
    rga_buffer_handle_t rga_dst;
    int rga_ready;
#endif
};

void rd_mpp_free(struct rd_mpp *s)
{
    if (!s) return;
    if (s->output) mpp_packet_deinit(&s->output);
    if (s->ctx) mpp_destroy(s->ctx);
    if (s->cfg) mpp_enc_cfg_deinit(s->cfg);
#ifdef RD_RGA
    if (s->rga_dst) releasebuffer_handle(s->rga_dst);
#endif
    if (s->input) mpp_buffer_put(s->input);
    if (s->group) mpp_buffer_group_put(s->group);
    free(s);
}

static MPP_RET set_rate(MppEncCfg cfg, int kbps)
{
    int rate = kbps * 1000;
    MPP_RET ret = mpp_enc_cfg_set_s32(cfg, "rc:bps_target", rate);
    if (!ret) ret = mpp_enc_cfg_set_s32(cfg, "rc:bps_max", rate + rate / 4);
    if (!ret) ret = mpp_enc_cfg_set_s32(cfg, "rc:bps_min", rate / 2);
    return ret;
}

int rd_mpp_set_rate(struct rd_mpp *s, int kbps)
{
    if (!s || kbps < 100 || kbps > 100000) return -1;
    MPP_RET ret = set_rate(s->cfg, kbps);
    if (!ret) ret = s->api->control(s->ctx, MPP_ENC_SET_CFG, s->cfg);
    return ret;
}

int rd_mpp_open(int width, int height, int kbps, int gop, struct rd_mpp **out)
{
    if (!out || width < 16 || height < 16 || width > 4096 || height > 4096 ||
        (width & 1) || (height & 1) || width * height > 4096 * 2304 ||
        kbps < 100 || kbps > 100000 || gop <= 0) return -1;
    *out = NULL;
    struct rd_mpp *s = calloc(1, sizeof(*s));
    if (!s) return -1;
    s->width = width;
    s->height = height;
    s->stride = (width + 15) & ~15;
    s->rows = (height + 15) & ~15;
    RK_S64 timeout = 300;
    MppEncHeaderMode header = MPP_ENC_HEADER_MODE_EACH_IDR;
    MPP_RET ret;
#define CHECK(expr) do { ret = (expr); if (ret != MPP_OK) goto fail; } while (0)
#define SET(key, val) CHECK(mpp_enc_cfg_set_s32(s->cfg, key, val))
    CHECK(mpp_create(&s->ctx, &s->api));
    CHECK(s->api->control(s->ctx, MPP_SET_INPUT_TIMEOUT, &timeout));
    CHECK(s->api->control(s->ctx, MPP_SET_OUTPUT_TIMEOUT, &timeout));
    CHECK(mpp_init(s->ctx, MPP_CTX_ENC, MPP_VIDEO_CodingAVC));
    CHECK(mpp_enc_cfg_init(&s->cfg));
    CHECK(s->api->control(s->ctx, MPP_ENC_GET_CFG, s->cfg));
    SET("prep:width", width);
    SET("prep:height", height);
    SET("prep:hor_stride", s->stride);
    SET("prep:ver_stride", s->rows);
    SET("prep:format", MPP_FMT_YUV420SP);
    SET("rc:mode", MPP_ENC_RC_MODE_CBR);
    SET("rc:fps_in_flex", 0);  SET("rc:fps_out_flex", 0);
    SET("rc:fps_in_num", 30);  SET("rc:fps_out_num", 30);
    SET("rc:fps_in_denorm", 1); SET("rc:fps_out_denorm", 1);
    SET("rc:drop_mode", MPP_ENC_RC_DROP_FRM_DISABLED);
    SET("rc:gop", gop);
    SET("rc:qp_init", -1);
    SET("rc:qp_min", 12); SET("rc:qp_max", 46);
    SET("rc:qp_min_i", 12); SET("rc:qp_max_i", 46);
    CHECK(set_rate(s->cfg, kbps));
    SET("codec:type", MPP_VIDEO_CodingAVC);
    SET("h264:profile", 66);
    SET("h264:level", s->stride * s->rows > 1920 * 1088 ? 52 : 42);
    SET("h264:cabac_en", 0); SET("h264:trans8x8", 0);
    SET("split:mode", 0);
    CHECK(s->api->control(s->ctx, MPP_ENC_SET_CFG, s->cfg));
    CHECK(s->api->control(s->ctx, MPP_ENC_SET_HEADER_MODE, &header));
    CHECK(mpp_buffer_group_get_internal(&s->group, MPP_BUFFER_TYPE_DRM | MPP_BUFFER_FLAGS_CACHABLE));
    CHECK(mpp_buffer_get(s->group, &s->input, (size_t)s->stride * s->rows * 3 / 2));
    *out = s;
    return 0;
fail:
    rd_mpp_free(s);
    return ret;
#undef SET
#undef CHECK
}

/* Returned memory is valid until the next encode or close. */
static int submit_input(struct rd_mpp *s, int64_t pts, const uint8_t **data, size_t *bytes)
{
    if (s->output) mpp_packet_deinit(&s->output);
    MPP_RET ret;
    MppFrame frame = NULL;
    if ((ret = mpp_frame_init(&frame))) return ret;
    mpp_frame_set_width(frame, s->width);
    mpp_frame_set_height(frame, s->height);
    mpp_frame_set_hor_stride(frame, s->stride);
    mpp_frame_set_ver_stride(frame, s->rows);
    mpp_frame_set_fmt(frame, MPP_FMT_YUV420SP);
    mpp_frame_set_pts(frame, pts);
    mpp_frame_set_buffer(frame, s->input);
    ret = s->api->encode_put_frame(s->ctx, frame);
    mpp_frame_deinit(&frame);
    if (ret) return ret;
    ret = s->api->encode_get_packet(s->ctx, &s->output);
    if (ret) return ret;
    if (!s->output || mpp_packet_get_pts(s->output) != pts ||
        (mpp_packet_is_partition(s->output) && !mpp_packet_is_eoi(s->output))) return -1;
    *data = mpp_packet_get_pos(s->output);
    *bytes = mpp_packet_get_length(s->output);
    return (*data && *bytes) ? 0 : -1;
}

int rd_mpp_encode(struct rd_mpp *s, const uint8_t *nv12, size_t len,
                  int64_t pts, const uint8_t **data, size_t *bytes)
{
    if (!s || !nv12 || !data || !bytes) return -1;
    size_t size = (size_t)s->stride * s->rows * 3 / 2;
    if (len < size) return -1;
#ifdef RD_RGA
    s->rga_ready = 0;
#endif
    void *dst = mpp_buffer_get_ptr(s->input);
    if (!dst) return -1;
    MPP_RET ret = mpp_buffer_sync_begin(s->input);
    if (ret) return ret;
    memcpy(dst, nv12, size);
    if ((ret = mpp_buffer_sync_end(s->input))) return ret;
    return submit_input(s, pts, data, bytes);
}

#ifdef RD_RGA
/* Import only complete, tightly packed X11 BGRA slots. The capturer owns their mappings. */
unsigned rd_rga_import(const uint8_t *pixels, size_t len, unsigned w, unsigned h)
{
    if (!pixels || !w || !h || w > 4096 || h > 4096 || len != (size_t)w*h*4) return 0;
    long page = sysconf(_SC_PAGESIZE);
    if (page <= 0) return 0;
    /* Install PTEs in this read-only view before rga pins the SysV pages. */
    const volatile uint8_t *view = pixels;
    for (size_t i = 0; i < len; i += (size_t)page) (void)view[i];
    (void)view[len - 1];
    im_handle_param_t layout = {w, h, RK_FORMAT_BGRA_8888};
    return importbuffer_virtualaddr((void *)pixels, &layout);
}

void rd_rga_release(unsigned handle)
{
    releasebuffer_handle(handle);
}

int rd_mpp_prepare_rga(struct rd_mpp *s, unsigned handle)
{
    if (!s || !handle) return -1;
    s->rga_ready = 0;
    if (!s->rga_dst) {
        im_handle_param_t layout = {s->stride, s->rows, RK_FORMAT_YCbCr_420_SP};
        s->rga_dst = importbuffer_fd(mpp_buffer_get_fd(s->input), &layout);
        if (!s->rga_dst) return -1;
    }
    rga_buffer_t src = wrapbuffer_handle_t(handle, s->width, s->height,
                                           s->width, s->height, RK_FORMAT_BGRA_8888);
    rga_buffer_t dst = wrapbuffer_handle_t(s->rga_dst, s->width, s->height,
                                           s->stride, s->rows, RK_FORMAT_YCbCr_420_SP);
    IM_STATUS ret = imcvtcolor_t(src, dst, src.format, dst.format, IM_RGB_TO_YUV_BT601_LIMIT, 1);
    if (ret != IM_STATUS_SUCCESS) return ret < 0 ? ret : -1;
    s->rga_ready = 1;
    return 0;
}

int rd_mpp_encode_prepared(struct rd_mpp *s, int64_t pts, const uint8_t **data, size_t *bytes)
{
    if (!s || !s->rga_ready || !data || !bytes) return -1;
    return submit_input(s, pts, data, bytes);
}
#endif
