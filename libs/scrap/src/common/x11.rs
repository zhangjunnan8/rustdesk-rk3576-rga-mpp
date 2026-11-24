use crate::{common::TraitCapturer, x11, Frame, Pixfmt, TraitPixelBuffer};
use std::{io, time::Duration};

pub struct Capturer {
    // Drop RGA imports before the inner capturer unmaps its two SHM slots.
    #[cfg(feature = "rkrga")]
    sources: [std::cell::OnceCell<Option<crate::rkmpp::RgaSource>>; 2],
    inner: x11::Capturer,
}

pub const IS_CURSOR_EMBEDDED: bool = false;

impl Capturer {
    pub fn new(display: Display) -> io::Result<Capturer> {
        Ok(Capturer {
            #[cfg(feature = "rkrga")]
            sources: Default::default(),
            inner: x11::Capturer::new(display.0)?,
        })
    }

    pub fn width(&self) -> usize {
        self.inner.display().rect().w as usize
    }

    pub fn height(&self) -> usize {
        self.inner.display().rect().h as usize
    }
}

impl TraitCapturer for Capturer {
    fn frame<'a>(&'a mut self, _timeout: Duration) -> io::Result<Frame<'a>> {
        let width = self.width();
        let height = self.height();
        let pixfmt = self.inner.display().pixfmt();
        #[cfg(feature = "rkrga")]
        {
            let (pixels, slot) = self.inner.indexed_frame(_timeout)?;
            let mut frame = PixelBuffer::new(pixels, pixfmt, width, height);
            if let Some(i) = slot.filter(|_| pixfmt == Pixfmt::BGRA) {
                frame.rga_source = self.sources[i]
                    .get_or_init(|| {
                        // Both slots belong to inner and stay mapped until after sources drop.
                        unsafe { crate::rkmpp::RgaSource::import(pixels, width, height) }
                    })
                    .as_ref();
            }
            return Ok(Frame::PixelBuffer(frame));
        }
        #[cfg(not(feature = "rkrga"))]
        {
            #[cfg(feature = "rkmpp")]
            let pixels = self.inner.frame_at_interval(_timeout)?;
            #[cfg(not(feature = "rkmpp"))]
            let pixels = self.inner.frame()?;
            Ok(Frame::PixelBuffer(PixelBuffer::new(
                pixels, pixfmt, width, height,
            )))
        }
    }
}

pub struct PixelBuffer<'a> {
    #[cfg(feature = "rkrga")]
    pub(crate) rga_source: Option<&'a crate::rkmpp::RgaSource>,
    data: &'a [u8],
    pixfmt: Pixfmt,
    width: usize,
    height: usize,
    stride: Vec<usize>,
}

impl<'a> PixelBuffer<'a> {
    pub fn new(data: &'a [u8], pixfmt: Pixfmt, width: usize, height: usize) -> Self {
        let stride0 = data.len() / height;
        let mut stride = Vec::new();
        stride.push(stride0);
        Self {
            #[cfg(feature = "rkrga")]
            rga_source: None,
            data,
            pixfmt,
            width,
            height,
            stride,
        }
    }
}

impl<'a> TraitPixelBuffer for PixelBuffer<'a> {
    fn data(&self) -> &[u8] {
        self.data
    }

    fn width(&self) -> usize {
        self.width
    }

    fn height(&self) -> usize {
        self.height
    }

    fn stride(&self) -> Vec<usize> {
        self.stride.clone()
    }

    fn pixfmt(&self) -> crate::Pixfmt {
        self.pixfmt
    }
}

pub struct Display(x11::Display);

impl Display {
    pub fn primary() -> io::Result<Display> {
        let server = match x11::Server::default() {
            Ok(server) => server,
            Err(_) => return Err(io::ErrorKind::ConnectionRefused.into()),
        };

        let mut displays = x11::Server::displays(server);
        let mut best = displays.next();
        if best.as_ref().map(|x| x.is_default()) == Some(false) {
            best = displays.find(|x| x.is_default()).or(best);
        }

        match best {
            Some(best) => Ok(Display(best)),
            None => Err(io::ErrorKind::NotFound.into()),
        }
    }

    pub fn all() -> io::Result<Vec<Display>> {
        let server = match x11::Server::default() {
            Ok(server) => server,
            Err(_) => return Err(io::ErrorKind::ConnectionRefused.into()),
        };

        Ok(x11::Server::displays(server).map(Display).collect())
    }

    pub fn width(&self) -> usize {
        self.0.rect().w as usize
    }

    pub fn height(&self) -> usize {
        self.0.rect().h as usize
    }

    pub fn origin(&self) -> (i32, i32) {
        let r = self.0.rect();
        (r.x as _, r.y as _)
    }

    pub fn is_online(&self) -> bool {
        true
    }

    pub fn is_primary(&self) -> bool {
        self.0.is_default()
    }

    pub fn name(&self) -> String {
        self.0.name()
    }

    pub fn get_shm_status(&self) -> Result<(), x11::Error> {
        self.0.server().get_shm_status()
    }
}
