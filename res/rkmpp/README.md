# RustDesk 1.5.3 on KICKPI K7

The optional `rkmpp` feature implements the controlled-side H.264 encoder against Rockchip's MPP C API. The official Windows client can decode its standard RustDesk H.264 messages. The encoder negotiates H.264 with compatible peers, accepts NV12 from RustDesk's screen converter, uploads one frame at a time, and emits complete Annex B access units with IDR flags. The configuration supports bitrate changes during a session. Failed hardware initialization falls back to the upstream codec selection.

## Build on ARM64

Check out this tree with its pinned `libs/hbb_common` submodule. This build uses the distribution development libraries for GTK3, GStreamer, X11/XCB, PulseAudio, UDev, OpenSSL, sodium, Opus, VPX, AOM and libyuv, the vendor's `librockchip-mpp-dev`, the vendor's `librga-dev` for the K7 RGA profile, a C/C++ compiler, CMake, pkg-config and libclang. The K7 build uses Rust 1.98.0, Ubuntu 24.04 arm64 and the board's MPP 1.5.0-1 package.

```sh
git submodule update --init --recursive
bash res/rkmpp/build.sh
python3 res/rkmpp/test-encoder.py --rga
```

Bindgen needs the Clang resource headers (on Ubuntu noble, `libclang-common-18-dev`) as well as libclang. For an isolated unpack of that package, set `BINDGEN_EXTRA_CLANG_ARGS=-resource-dir=/absolute/path/to/usr/lib/llvm-18/lib/clang/18`.

The build produces `target/release/liblibrustdesk.so`. The Flutter executable, Dart assets and plugins come from the matching official 1.5.3 aarch64 Debian package. A systemd service-only read-only bind mount can supply the custom library at `/usr/share/rustdesk/lib/librustdesk.so` while keeping the package files available for rollback. This profile is for the controlled endpoint. The service build uses the native MPP encoder and the upstream bundled software codecs. Other local invocations can continue using the stock library.

The build archive contains two generated Rust source files. It derives from upstream CI bridge artifact `14877050753` (archive SHA-256 `1abbb5689ab84c31ff56be71ae4e1adf417233fa23dee2ffb04e29c63fa692c0`, flutter_rust_bridge 1.80.1). Upstream had removed the zero-argument `is_selinux_enforcing` wrapper since tag 1.5.3. The archived sources restore that wrapper with the same sync-boolean call convention as the other generated functions and call the original implementation from this tag. The 318 exported `wire_*` names are checked against the installed official library. The build script also checks the 1.5.3 Flutter FFI source digest before unpacking the bridge.

## Display and measurement

When the X11 capturer negotiates H.264 on a board with MPP, a dedicated thread reads the next 32-bit desktop image into a second shared-memory slot. The video thread compares completed images, converts changed frames to NV12 and submits them to MPP. The two threads alternate slots, with at most one read outstanding. The capturer refreshes stale prefetched images after a pause and falls back to the serial X11 path if the worker fails.

The K7 build enables `rkrga`, which includes `rkmpp`. It imports each completed X11 BGRA slot once, and converts directly into the encoder's existing NV12 DMA buffer. RGA finishes writing before MPP submits the frame. Static refresh can resubmit that buffer. Failed source imports or conversion use libyuv and the ordinary MPP upload. A build with `rkmpp` alone retains the CPU conversion path. The `--rga` encoder test decodes alternating color frames and checks resubmission of the last input.

The hardware integration test `x11_mpp_pipeline` exercises frame ownership, duplicate suppression, resumption after idle and resource cleanup across three capture sessions. Give it a private, authenticated Xvfb on display `:172` at 1920×1080×24, started with `-noreset -nolisten tcp`. With its `XAUTHORITY`, `DISPLAY=:172` and `XDG_SESSION_TYPE=x11`, run `cargo test -p scrap --features rkmpp,linux-pkg-config --test x11_mpp_pipeline -- --ignored`.

On this headless board the Xfce automatic vblank setting can hold the X11 root surface for about a second. `headless-vblank.sh` applies the Xfwm command-line option `--vblank=off` only to the local X11 display on the K7 when every reported output is disconnected. It can run from an XFCE XDG autostart entry. Existing XRDP sessions have a different display number.

`test-encoder.py` exercises both 1920×1080 and 1366×768, changes bitrate, checks that short input is rejected, decodes the output, and verifies RKVENC interrupts. The second width checks stride padding.

`measure-display.py` renders a moving 1280×720 pattern with numbered markers on the K7 desktop. The Windows observer reads back distinct markers from the actual RustDesk window via Windows Graphics Capture. Source timestamps are taken immediately before Tk submits the draw. Receiver timestamps are taken on frame arrival. The clocks are aligned using the shortest of 24 SSH round trips. The test discards startup and shutdown frames. The resulting delay includes drawing, capture, encoding, WLAN transport, decoding and window presentation. Network ping and physical monitor scanout are separate quantities.

With the official Windows client connected, run:

```powershell
python res/rkmpp/measure-display.py --host 'user@board.example' --title '<exact RustDesk window title>' --remote-script '/absolute/path/to/res/rkmpp/measure-display.py' --rate 60 --duration 18
```

To test a full-screen 1080p animated input with an independent 60 Hz clock, compile `cc -O2 res/rkmpp/source-x11.c -o /tmp/k7-source-x11 -lX11` on K7 and add `--remote-executable /tmp/k7-source-x11 --rate 60 --duration 32` to the Windows observer command. The renderer waits for the X server after each draw, skips missed deadlines and reports its actual submission rate. The observer also reports the number of distinct frames in each complete second.

The Windows observer requires Python, NumPy, windows-capture and its OpenCV dependency. The K7 renderer requires Python and Tk. Pass `--host` and the exact `--title` for the connected window. Supply either the board's `--remote-script` or its `--remote-executable`. Credentials are not needed by the benchmark when SSH key access and the RustDesk session are already established.

See the [K7 LAN validation report](validation-k7.md) for the measured frame rates, latency, deployed library checksums and rollback commands.
