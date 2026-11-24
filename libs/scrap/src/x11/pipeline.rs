use super::{ffi::*, Rect, Server};
use hbb_common::{libc, log};
use std::{
    io, ptr,
    sync::mpsc::{channel, Receiver, Sender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

type Request = (usize, Instant);

pub(super) struct Pipeline {
    requests: Option<Sender<Request>>,
    replies: Receiver<io::Result<Instant>>,
    worker: Option<JoinHandle<()>>,
    next_slot: usize,
    have_previous: bool,
    pending: bool,
}

fn stopped() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "X11 capture worker stopped")
}

impl Pipeline {
    pub fn new(root: u32, rect: Rect, size: usize, shmid: i32) -> io::Result<Self> {
        let (requests, jobs) = channel();
        let (results, replies) = channel();
        let worker = thread::Builder::new()
            .name("rd-x11-capture".into())
            .spawn(move || {
                if let Err(e) = capture_loop(root, rect, size, shmid, jobs, &results) {
                    let _ = results.send(Err(e));
                }
            })?;
        Ok(Self {
            requests: Some(requests),
            replies,
            worker: Some(worker),
            next_slot: 0,
            have_previous: false,
            pending: false,
        })
    }

    fn request(&self, start: Instant) -> io::Result<()> {
        self.requests
            .as_ref()
            .ok_or_else(stopped)?
            .send((self.next_slot, start))
            .map_err(|_| stopped())
    }

    pub fn next(
        &mut self,
        interval: Duration,
        equal: impl FnOnce(usize, usize) -> bool,
    ) -> io::Result<usize> {
        let prefetched = self.pending;
        if !prefetched {
            self.request(Instant::now())?;
        }
        self.pending = false;
        let mut started = self.replies.recv().map_err(|_| stopped())??;
        // Do not deliver a frame captured before a slow viewer or a paused consumer resumed.
        if prefetched && started.elapsed() > Duration::from_millis(50) {
            self.request(Instant::now())?;
            started = self.replies.recv().map_err(|_| stopped())??;
        }
        let current = self.next_slot;
        self.next_slot ^= 1;
        let duplicate = self.have_previous && equal(current, self.next_slot);
        self.have_previous = true;
        if interval <= Duration::from_millis(50) {
            self.request(started + interval)?;
            self.pending = true;
        }
        if duplicate {
            Err(io::ErrorKind::WouldBlock.into())
        } else {
            Ok(current)
        }
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        self.requests.take();
        if let Some(worker) = self.worker.take() {
            if worker.join().is_err() {
                log::warn!("X11 capture worker panicked");
            }
        }
    }
}

fn capture_loop(
    root: u32,
    rect: Rect,
    size: usize,
    shmid: i32,
    jobs: Receiver<Request>,
    results: &Sender<io::Result<Instant>>,
) -> io::Result<()> {
    // This connection belongs exclusively to this thread; disconnect releases its SHM attachment.
    let server = Server::default().map_err(|_| io::ErrorKind::ConnectionRefused)?;
    let conn = server.raw();
    let seg = unsafe { xcb_generate_id(conn) };
    unsafe {
        let error = xcb_request_check(conn, xcb_shm_attach_checked(conn, seg, shmid as u32, 0));
        if !error.is_null() {
            let code = (*error).error_code;
            libc::free(error.cast());
            return Err(io::Error::new(
                io::ErrorKind::Other,
                format!("X11 SHM attach error {code}"),
            ));
        }
    }
    log::info!(
        "MPP X11 capture pipeline ready: {}x{}, two SHM slots",
        rect.w,
        rect.h
    );
    for (slot, due) in jobs {
        if let Some(wait) = due.checked_duration_since(Instant::now()) {
            thread::sleep(wait);
        }
        let start = Instant::now();
        unsafe {
            let req = xcb_shm_get_image_unchecked(
                conn,
                root,
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                !0,
                XCB_IMAGE_FORMAT_Z_PIXMAP,
                seg,
                (slot * size) as u32,
            );
            let reply = xcb_shm_get_image_reply(conn, req, ptr::null_mut());
            if reply.is_null() {
                return Err(io::Error::new(
                    io::ErrorKind::Other,
                    "X11 SHM readback failed",
                ));
            }
            let len = (*reply).size as usize;
            libc::free(reply.cast());
            if len != size {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "X11 SHM frame size changed",
                ));
            }
        }
        if results.send(Ok(start)).is_err() {
            break;
        }
    }
    Ok(())
}
