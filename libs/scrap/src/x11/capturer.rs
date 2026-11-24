use super::ffi::*;
use super::Display;
use hbb_common::libc;
use std::{io, ptr, slice};
#[cfg(feature = "rkmpp")]
use {super::pipeline::Pipeline, std::time::Duration};

pub struct Capturer {
    display: Display,
    shmid: i32,
    xcbid: u32,
    buffer: *const u8,

    size: usize,
    saved_raw_data: Vec<u8>, // for faster compare and copy
    #[cfg(feature = "rkmpp")]
    pipeline: Option<Pipeline>,
}

impl Capturer {
    pub fn new(display: Display) -> io::Result<Capturer> {
        // Calculate dimensions.

        let pixel_width = display.pixfmt().bytes_per_pixel();
        let rect = display.rect();
        let size = (rect.w as usize) * (rect.h as usize) * pixel_width;
        #[cfg(feature = "rkmpp")]
        let pipelined = pixel_width == 4
            && crate::codec::Encoder::negotiated_codec() == crate::CodecFormat::H264
            && crate::rkmpp::available()
            && size > 0
            && size <= u32::MAX as usize / 2;
        #[cfg(feature = "rkmpp")]
        let (allocation, mode) = if pipelined {
            (2 * size, 0o600)
        } else {
            (size, 0o777)
        };
        #[cfg(not(feature = "rkmpp"))]
        let (allocation, mode) = (size, 0o777);

        // Create a shared memory segment.

        let shmid = unsafe { libc::shmget(libc::IPC_PRIVATE, allocation, libc::IPC_CREAT | mode) };

        if shmid == -1 {
            return Err(io::Error::last_os_error());
        }

        // Attach the segment to a readable address.

        let buffer = unsafe { libc::shmat(shmid, ptr::null(), libc::SHM_RDONLY) } as *mut u8;

        if buffer as isize == -1 {
            let err = io::Error::last_os_error();
            unsafe {
                libc::shmctl(shmid, libc::IPC_RMID, ptr::null_mut());
            }
            return Err(err);
        }

        // Attach the segment to XCB.

        let server = display.server().raw();
        let xcbid = unsafe { xcb_generate_id(server) };
        unsafe {
            xcb_shm_attach(
                server,
                xcbid,
                shmid as u32,
                0, // False, i.e. not read-only.
            );
        }

        #[cfg(feature = "rkmpp")]
        let pipeline = if pipelined {
            match Pipeline::new(display.root(), rect, size, shmid) {
                Ok(p) => Some(p),
                Err(e) => {
                    hbb_common::log::warn!("MPP capture worker unavailable: {e}");
                    None
                }
            }
        } else {
            None
        };
        let c = Capturer {
            display,
            shmid,
            xcbid,
            buffer,
            size,
            saved_raw_data: Vec::new(),
            #[cfg(feature = "rkmpp")]
            pipeline,
        };
        Ok(c)
    }

    pub fn display(&self) -> &Display {
        &self.display
    }

    fn get_image(&self) {
        let rect = self.display.rect();
        unsafe {
            let request = xcb_shm_get_image_unchecked(
                self.display.server().raw(),
                self.display.root(),
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                !0,
                XCB_IMAGE_FORMAT_Z_PIXMAP,
                self.xcbid,
                0,
            );
            let response =
                xcb_shm_get_image_reply(self.display.server().raw(), request, ptr::null_mut());
            libc::free(response as *mut _);
        }
    }

    pub fn frame<'b>(&'b mut self) -> std::io::Result<&'b [u8]> {
        #[cfg(feature = "rkmpp")]
        if self.pipeline.is_some() {
            return self.frame_at_interval(Duration::from_millis(16));
        }
        self.serial_frame()
    }

    #[cfg(feature = "rkmpp")]
    pub fn frame_at_interval(&mut self, interval: Duration) -> io::Result<&[u8]> {
        self.indexed_frame(interval).map(|(pixels, _)| pixels)
    }

    #[cfg(feature = "rkmpp")]
    pub(crate) fn indexed_frame(
        &mut self,
        interval: Duration,
    ) -> io::Result<(&[u8], Option<usize>)> {
        if let Some(pipeline) = self.pipeline.as_mut() {
            let (addr, size) = (self.buffer, self.size);
            // Only compare after readback completes, before either slot is released for reuse.
            let slot = |i: usize| unsafe { slice::from_raw_parts(addr.add(i * size), size) };
            match pipeline.next(interval, |a, b| slot(a) == slot(b)) {
                Ok(i) => return Ok((slot(i), Some(i))),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Err(e),
                Err(e) => {
                    hbb_common::log::warn!("MPP capture worker failed: {e}; using serial X11")
                }
            }
            self.pipeline.take();
        }
        self.serial_frame().map(|pixels| (pixels, None))
    }

    fn serial_frame(&mut self) -> io::Result<&[u8]> {
        self.get_image();
        let result = unsafe { slice::from_raw_parts(self.buffer, self.size) };
        crate::would_block_if_equal(&mut self.saved_raw_data, result)?;
        Ok(result)
    }
}

impl Drop for Capturer {
    fn drop(&mut self) {
        #[cfg(feature = "rkmpp")]
        self.pipeline.take();
        unsafe {
            // Detach segment from XCB.
            xcb_shm_detach(self.display.server().raw(), self.xcbid);
            // Detach segment from our space.
            libc::shmdt(self.buffer as *mut _);
            // Destroy the shared memory segment.
            libc::shmctl(self.shmid, libc::IPC_RMID, ptr::null_mut());
        }
    }
}
