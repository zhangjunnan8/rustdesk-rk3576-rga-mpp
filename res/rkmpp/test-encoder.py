"""Exercise the actual MPP shim on an RK3576 board. Requires cc, pkg-config and ffprobe."""
import argparse
import ctypes as c
import json
import mmap
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
U8P = c.POINTER(c.c_uint8)


def venc_interrupts():
    lines = Path("/proc/interrupts").read_text().splitlines()
    return sum(int(count) for line in lines if "rkvenc" in line.lower()
               for count in line.split()[1:1 + len(lines[0].split())])


def exercise(lib, directory, width, height):
    ctx = c.c_void_p()
    assert lib.rd_mpp_open(width, height, 4000, 8, c.byref(ctx)) == 0
    stride, rows = (width + 15) & ~15, (height + 15) & ~15
    frame = (c.c_uint8 * (stride * rows * 3 // 2))()
    c.memset(frame, 128, len(frame))
    output = U8P()
    size = c.c_size_t()
    before = venc_interrupts()
    target = directory / "sample.h264"
    try:
        assert lib.rd_mpp_encode(ctx, frame, 1, 0, c.byref(output), c.byref(size)) != 0
        with target.open("wb") as handle:
            for i in range(32):
                c.memset(frame, 32 + 5 * i, stride * height)
                if i == 16:
                    assert lib.rd_mpp_set_rate(ctx, 2500) == 0
                assert lib.rd_mpp_encode(ctx, frame, len(frame), i * 33, c.byref(output), c.byref(size)) == 0
                handle.write(c.string_at(output, size.value))
        after = venc_interrupts()
    finally:
        lib.rd_mpp_free(ctx)
    info = json.loads(subprocess.check_output([
        "ffprobe", "-v", "error", "-show_frames", "-show_streams", "-of", "json", str(target)
    ]))
    stream = info["streams"][0]
    frames = info["frames"]
    assert stream["codec_name"] == "h264" and (stream["width"], stream["height"]) == (width, height)
    assert len(frames) == 32 and frames[0]["key_frame"] and sum(f["key_frame"] for f in frames) >= 2
    assert after - before >= len(frames)
    print(f"{width}x{height}: {len(frames)} H.264 frames, {after-before} RKVENC interrupts")


def exercise_rga(lib, directory):
    w, h = 1920, 1080
    ctx, packet, size = c.c_void_p(), U8P(), c.c_size_t()
    lib.rd_rga_import.argtypes = [U8P, c.c_size_t, c.c_uint, c.c_uint]
    lib.rd_rga_import.restype = c.c_uint
    lib.rd_rga_release.argtypes = [c.c_uint]
    lib.rd_rga_release.restype = None
    lib.rd_mpp_prepare_rga.argtypes = [c.c_void_p, c.c_uint]
    lib.rd_mpp_encode_prepared.argtypes = [c.c_void_p, c.c_int64, c.POINTER(U8P), c.POINTER(c.c_size_t)]
    pattern = [b"\x00\x00\xff\xff", b"\xff\x00\x00\xff"]
    target = directory / "rga.h264"
    assert lib.rd_mpp_open(w, h, 4146, 120, c.byref(ctx)) == 0
    try:
        with mmap.mmap(-1, w*h*4) as mapping, target.open("wb") as out:
            pixels = (c.c_uint8 * len(mapping)).from_buffer(mapping)
            handle = lib.rd_rga_import(pixels, len(mapping), w, h)
            del pixels
            assert handle
            try:
                assert lib.rd_mpp_encode_prepared(ctx, 0, c.byref(packet), c.byref(size)) != 0
                for i in range(9):
                    if i < 8:
                        mapping[:] = pattern[i % 2] * (w*h)
                        assert lib.rd_mpp_prepare_rga(ctx, handle) == 0
                    assert lib.rd_mpp_encode_prepared(ctx, i*17, c.byref(packet), c.byref(size)) == 0
                    out.write(c.string_at(packet, size.value))
            finally:
                lib.rd_rga_release(handle)
    finally:
        lib.rd_mpp_free(ctx)
    raw = subprocess.check_output(["ffmpeg", "-loglevel", "error", "-i", str(target),
                                   "-pix_fmt", "yuv420p", "-f", "rawvideo", "-"])
    plane = w*h
    assert len(raw) == 9*plane*3//2
    for i in range(9):
        u = raw[i*plane*3//2 + plane + plane//8]
        v = raw[i*plane*3//2 + plane + plane//4 + plane//8]
        assert (v-u > 60 if min(i, 7) % 2 == 0 else u-v > 60), (i, u, v)
    print("RGA to MPP: 8 alternating 1080p frames and 1 repeated frame decoded with correct colors")


if __name__ == "__main__":
    cli = argparse.ArgumentParser()
    cli.add_argument("--rga", action="store_true")
    args = cli.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        directory = Path(tmp)
        library = directory / "encoder.so"
        packages = ["rockchip_mpp", "librga"] if args.rga else ["rockchip_mpp"]
        flags = subprocess.check_output(["pkg-config", "--cflags", "--libs", *packages], text=True).split()
        if args.rga:
            flags.append("-DRD_RGA")
        subprocess.run(["cc", "-Wall", "-Wextra", "-Werror", "-fPIC", "-shared", "-O2",
                        str(ROOT / "libs/scrap/src/common/rkmpp.c"), *flags, "-o", str(library)], check=True)
        lib = c.CDLL(str(library))
        lib.rd_mpp_open.argtypes = [c.c_int] * 4 + [c.POINTER(c.c_void_p)]
        lib.rd_mpp_encode.argtypes = [c.c_void_p, U8P, c.c_size_t, c.c_int64, c.POINTER(U8P), c.POINTER(c.c_size_t)]
        lib.rd_mpp_set_rate.argtypes = [c.c_void_p, c.c_int]
        lib.rd_mpp_free.argtypes = [c.c_void_p]
        lib.rd_mpp_free.restype = None
        assert lib.rd_mpp_open(0, 32, 4000, 8, c.byref(c.c_void_p())) != 0
        for geometry in [(1920, 1080), (1366, 768)]:
            exercise(lib, directory, *geometry)
        if args.rga:
            exercise_rga(lib, directory)
