#![cfg(all(target_os = "linux", feature = "rkmpp"))]

use base::message_proto::{supported_decoding::PreferCodec, SupportedDecoding};
use scrap::{
    codec::{Encoder, EncodingUpdate},
    Capturer, CodecFormat, Display, Frame, TraitCapturer, TraitPixelBuffer,
};
use std::{env, fs, io, process, thread, time::Duration};

fn paint(color: &str) {
    // This check changes the root window color. Only run it on the disposable test display.
    assert_eq!(env::var("DISPLAY").as_deref(), Ok(":172"));
    assert!(process::Command::new("xsetroot")
        .args(["-solid", color])
        .status()
        .unwrap()
        .success());
}

fn gray(frame: &Frame) -> u8 {
    let Frame::PixelBuffer(buffer) = frame else {
        panic!("expected pixels")
    };
    let bytes = buffer.data();
    assert_eq!(bytes.len(), 1920 * 1080 * 4);
    for offset in [0, 4 * 1920 * 540, bytes.len() - 4] {
        assert_eq!(bytes[offset], bytes[0]);
    }
    bytes[0]
}

fn worker_alive() -> bool {
    fs::read_dir("/proc/self/task")
        .unwrap()
        .flatten()
        .any(|task| {
            fs::read_to_string(task.path().join("comm"))
                .unwrap_or_default()
                .trim()
                == "rd-x11-capture"
        })
}

fn own_segments() -> usize {
    fs::read_to_string("/proc/sysvipc/shm")
        .unwrap()
        .lines()
        .filter(|row| {
            row.split_whitespace()
                .nth(4)
                .and_then(|pid| pid.parse::<u32>().ok())
                == Some(process::id())
        })
        .count()
}

#[test]
#[ignore = "requires a Rockchip MPP board and isolated 1920x1080x24 Xvfb on :172"]
fn prefetch_preserves_frame_ownership_and_releases_resources() {
    assert_eq!(env::var("DISPLAY").as_deref(), Ok(":172"));
    let interval = Duration::from_millis(16);
    Encoder::update(EncodingUpdate::Update(
        1001,
        SupportedDecoding {
            prefer: PreferCodec::H264.into(),
            ability_h264: 1,
            ..Default::default()
        },
    ));
    assert_eq!(Encoder::negotiated_codec(), CodecFormat::H264);
    let before = own_segments();
    for _ in 0..3 {
        paint("#222222");
        let mut capturer = Capturer::new(Display::primary().unwrap()).unwrap();
        let held = capturer.frame(interval).unwrap();
        assert!(worker_alive());
        assert_eq!(gray(&held), 0x22);
        paint("#777777");
        thread::sleep(Duration::from_millis(35));
        assert_eq!(gray(&held), 0x22);
        drop(held);

        let mut changed = false;
        for _ in 0..4 {
            match capturer.frame(interval) {
                Ok(frame) if gray(&frame) == 0x77 => {
                    changed = true;
                    break;
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
                _ => panic!("unexpected frame"),
            }
        }
        assert!(changed);
        assert!(
            matches!(capturer.frame(interval), Err(err) if err.kind() == io::ErrorKind::WouldBlock)
        );
        thread::sleep(Duration::from_millis(90));
        paint("#333333");
        assert_eq!(gray(&capturer.frame(interval).unwrap()), 0x33);
        drop(capturer);
        assert!(!worker_alive());
    }
    // Xorg can process the detach after the Rust worker has already exited.
    for _ in 0..100 {
        if own_segments() == before {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(own_segments(), before);
}
