#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
test "$(uname -m)" = aarch64 || { echo "Build this profile on a Linux ARM64 host" >&2; exit 1; }
pkg-config --exists rockchip_mpp librga
# Official Linux Flutter shell loads the Rust cdylib. Its 1.5.3 bridge is a generated build input.
expected=a2594fa3a08bfcc72fd4ba8a32989ef7bd884a9a40fe805c620a7ec729bd8b22
actual=$(sed 's/\r$//' src/flutter_ffi.rs | sha256sum | cut -d' ' -f1)
test "$actual" = "$expected" || { echo "FFI source differs from the packaged 1.5.3 bridge" >&2; exit 1; }
tar -xJf res/rkmpp/flutter-bridge-1.5.3.tar.xz -C src
if ! pkg-config --exists libyuv; then
    # Ubuntu noble's libyuv-dev ships headers and libraries without a .pc file.
    test -r /usr/include/libyuv.h
    pcdir="$(mktemp -d)"
    trap 'rm -f "$pcdir/libyuv.pc"; rmdir "$pcdir"' EXIT
    cat >"$pcdir/libyuv.pc" <<'EOF'
Name: libyuv
Description: Ubuntu system libyuv
Version: 0
Libs: -lyuv
Cflags: -I/usr/include
EOF
    export PKG_CONFIG_PATH="$pcdir${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
fi
export OPENSSL_NO_VENDOR=1 SODIUM_USE_PKG_CONFIG=1
export CARGO_PROFILE_RELEASE_LTO=false CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16
export CARGO_PROFILE_RELEASE_OPT_LEVEL=2 CARGO_PROFILE_RELEASE_DEBUG=0
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-5}"
cargo rustc --locked --release --lib \
    --features flutter,linux-pkg-config,rkrga,unix-file-copy-paste,drm,drm-wake --crate-type cdylib
