use crate::{
    codec::{base_bitrate, enable_hwcodec_option, EncoderApi, EncoderCfg, ENCODE_NEED_SWITCH},
    EncodeInput, EncodeYuvFormat, Pixfmt,
};
use base::message_proto::{EncodedVideoFrame, EncodedVideoFrames, VideoFrame};
use hbb_common::{anyhow::anyhow, bail, bytes::Bytes, log, ResultType};
use std::{
    convert::TryInto,
    ffi::c_void,
    ptr::{self, NonNull},
    slice,
    sync::{
        atomic::{AtomicBool, Ordering},
        OnceLock,
    },
    time::Instant,
};

extern "C" {
    fn rd_mpp_open(w: i32, h: i32, kbps: i32, gop: i32, ctx: *mut *mut c_void) -> i32;
    fn rd_mpp_free(ctx: *mut c_void);
    fn rd_mpp_set_rate(ctx: *mut c_void, kbps: i32) -> i32;
    fn rd_mpp_encode(
        ctx: *mut c_void,
        yuv: *const u8,
        len: usize,
        pts: i64,
        data: *mut *const u8,
        size: *mut usize,
    ) -> i32;
}

#[cfg(feature = "rkrga")]
extern "C" {
    fn rd_rga_import(pixels: *const u8, len: usize, w: u32, h: u32) -> u32;
    fn rd_rga_release(handle: u32);
    fn rd_mpp_prepare_rga(ctx: *mut c_void, handle: u32) -> i32;
    fn rd_mpp_encode_prepared(
        ctx: *mut c_void,
        pts: i64,
        data: *mut *const u8,
        size: *mut usize,
    ) -> i32;
}

#[cfg(feature = "rkrga")]
pub(crate) struct RgaSource(u32);

#[cfg(feature = "rkrga")]
impl RgaSource {
    /// The SHM mapping must remain valid until this handle is dropped.
    pub(crate) unsafe fn import(pixels: &[u8], width: usize, height: usize) -> Option<Self> {
        let handle = rd_rga_import(
            pixels.as_ptr(),
            pixels.len(),
            width.try_into().ok()?,
            height.try_into().ok()?,
        );
        if handle == 0 {
            log::warn!("RGA source import failed for {width}x{height}; using libyuv");
            None
        } else {
            Some(Self(handle))
        }
    }
}

#[cfg(feature = "rkrga")]
impl Drop for RgaSource {
    fn drop(&mut self) {
        unsafe { rd_rga_release(self.0) };
    }
}

#[derive(Debug, Clone)]
pub struct MppConfig {
    pub width: usize,
    pub height: usize,
    pub quality: f32,
    pub gop: u32,
}

struct Context(NonNull<c_void>);

impl Context {
    fn open(width: usize, height: usize, kbps: u32, gop: u32) -> ResultType<Self> {
        let mut raw = ptr::null_mut();
        let ret = unsafe {
            rd_mpp_open(
                width.try_into()?,
                height.try_into()?,
                kbps.try_into()?,
                gop.try_into()?,
                &mut raw,
            )
        };
        if ret != 0 {
            bail!("MPP H.264 init {width}x{height}: {ret}");
        }
        Ok(Self(
            NonNull::new(raw).ok_or_else(|| anyhow!("empty MPP context"))?,
        ))
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        unsafe {
            rd_mpp_free(self.0.as_ptr());
        }
    }
}

static PROBED: OnceLock<bool> = OnceLock::new();
static FAILED: AtomicBool = AtomicBool::new(false);

pub fn disable() {
    FAILED.store(true, Ordering::Relaxed);
}

pub fn available() -> bool {
    enable_hwcodec_option()
        && !FAILED.load(Ordering::Relaxed)
        && *PROBED.get_or_init(|| match Context::open(128, 128, 500, 30) {
            Ok(_) => true,
            Err(err) => {
                log::warn!("Rockchip H.264 probe: {err}");
                false
            }
        })
}

pub struct MppEncoder {
    ctx: Context,
    cfg: MppConfig,
    rate: u32,
    frames: u64,
    encode_us: u64,
    #[cfg(feature = "rkrga")]
    rga_failed: bool,
}

fn bitrate(cfg: &MppConfig, ratio: f32) -> u32 {
    (base_bitrate(cfg.width as u32, cfg.height as u32) as f32 * 2.0 * ratio).clamp(100., 100000.)
        as u32
}

fn contains_idr(data: &[u8]) -> bool {
    data.windows(4)
        .any(|n| n[..3] == [0, 0, 1] && n[3] & 0x1f == 5)
}

impl EncoderApi for MppEncoder {
    fn new(config: EncoderCfg, _i444: bool) -> ResultType<Self> {
        let EncoderCfg::Rockchip(cfg) = config else {
            bail!("expected Rockchip H.264 configuration");
        };
        let rate = bitrate(&cfg, cfg.quality);
        let ctx = Context::open(cfg.width, cfg.height, rate, cfg.gop)?;
        log::info!(
            "Rockchip MPP H.264 opened {}x{} at {} kbps",
            cfg.width,
            cfg.height,
            rate
        );
        Ok(Self {
            ctx,
            cfg,
            rate,
            frames: 0,
            encode_us: 0,
            #[cfg(feature = "rkrga")]
            rga_failed: false,
        })
    }

    #[cfg(feature = "rkrga")]
    fn prepare_rga(&mut self, frame: &crate::Frame) -> bool {
        use crate::TraitPixelBuffer;
        let crate::Frame::PixelBuffer(pixels) = frame else {
            return false;
        };
        let Some(source) = pixels.rga_source else {
            return false;
        };
        if self.rga_failed || pixels.width() != self.cfg.width || pixels.height() != self.cfg.height
        {
            return false;
        }
        let ret = unsafe { rd_mpp_prepare_rga(self.ctx.0.as_ptr(), source.0) };
        if ret != 0 {
            self.rga_failed = true;
            log::warn!("RGA conversion failed ({ret}); using libyuv for this encoder");
            return false;
        }
        true
    }

    fn encode_to_message(&mut self, input: EncodeInput, ms: i64) -> ResultType<VideoFrame> {
        let (mut ptr, mut len) = (ptr::null(), 0);
        let start = Instant::now();
        let ret = match input {
            #[cfg(feature = "rkrga")]
            EncodeInput::MppBuffer => unsafe {
                let ret = rd_mpp_encode_prepared(self.ctx.0.as_ptr(), ms, &mut ptr, &mut len);
                if self.frames == 0 && ret == 0 {
                    log::info!("RGA BGRA to shared MPP NV12 input active");
                }
                ret
            },
            _ => {
                let yuv = input.yuv()?;
                unsafe {
                    rd_mpp_encode(
                        self.ctx.0.as_ptr(),
                        yuv.as_ptr(),
                        yuv.len(),
                        ms,
                        &mut ptr,
                        &mut len,
                    )
                }
            }
        };
        if ret != 0 || ptr.is_null() || len == 0 || len > isize::MAX as usize {
            log::error!(
                "Rockchip MPP frame failed: {ret} ({}x{})",
                self.cfg.width,
                self.cfg.height
            );
            disable();
            bail!(ENCODE_NEED_SWITCH);
        }
        // MPP retains the packet until the next encode. The message outlives that call.
        let data = Bytes::copy_from_slice(unsafe { slice::from_raw_parts(ptr, len) });
        let key = contains_idr(&data);
        self.frames += 1;
        self.encode_us += start.elapsed().as_micros() as u64;
        if self.frames == 1 {
            log::info!("Rockchip MPP first access unit: bytes={len} idr={key}");
        }
        let frame = EncodedVideoFrame {
            data,
            key,
            pts: ms,
            ..Default::default()
        };
        let mut video = VideoFrame::new();
        video.set_h264s(EncodedVideoFrames {
            frames: vec![frame],
            ..Default::default()
        });
        Ok(video)
    }

    fn yuvfmt(&self) -> EncodeYuvFormat {
        let stride = (self.cfg.width + 15) & !15;
        let rows = (self.cfg.height + 15) & !15;
        EncodeYuvFormat {
            pixfmt: Pixfmt::NV12,
            w: self.cfg.width,
            h: self.cfg.height,
            stride: vec![stride, stride],
            u: stride * rows,
            v: 0,
        }
    }

    #[cfg(feature = "vram")]
    fn input_texture(&self) -> bool {
        false
    }
    fn set_quality(&mut self, ratio: f32) -> ResultType<()> {
        let rate = bitrate(&self.cfg, ratio);
        if rate != self.rate {
            let ret = unsafe { rd_mpp_set_rate(self.ctx.0.as_ptr(), rate as i32) };
            if ret != 0 {
                bail!("MPP bitrate update to {rate} kbps: {ret}");
            }
            self.rate = rate;
        }
        Ok(())
    }
    fn bitrate(&self) -> u32 {
        self.rate
    }
    fn support_changing_quality(&self) -> bool {
        true
    }
    fn latency_free(&self) -> bool {
        true
    }
    fn is_hardware(&self) -> bool {
        true
    }
    fn disable(&self) {
        disable();
    }
}

impl Drop for MppEncoder {
    fn drop(&mut self) {
        if self.frames > 0 {
            log::info!(
                "Rockchip MPP {} frames, mean encode {} us",
                self.frames,
                self.encode_us / self.frames
            );
        }
    }
}
