"""Timestamp a moving X11 scene and read its frame markers from a real Windows RustDesk window."""
import argparse
import ctypes
import json
import shlex
import statistics
import subprocess
import sys
import time
import threading


def source(duration, rate):
    import tkinter as tk

    app = tk.Tk()
    app.title("K7 RustDesk display measurement")
    app.overrideredirect(True)
    app.attributes("-topmost", True)
    w, h = 1280, 720
    app.geometry(f"{w}x{h}+{(app.winfo_screenwidth()-w)//2}+{(app.winfo_screenheight()-h)//2}")
    canvas = tk.Canvas(app, background="#152431", highlightthickness=0)
    canvas.pack(fill="both", expand=True)
    colors = ("#4995be", "#e8b66e", "#84c7a3", "#cf786e", "#a1a4d7", "#e6dcc7")
    tiles = [(canvas.create_rectangle(0, 0, 0, 0, fill=colors[(r+c) % 6], outline=""), r, c)
             for r in range(12) for c in range(12)]
    canvas.create_rectangle(200, 315, 1080, 403, fill="#131313", outline="")
    canvas.create_text(640, 336, text="K7   /   RustDesk display measurement",
                       fill="white", font=("Sans", 16))
    x, y, cell = 360, 355, 20
    canvas.create_rectangle(x, y, x+2*cell, y+32, fill="#00ffff", outline="")
    bits = [canvas.create_rectangle(x+(2+i)*cell, y, x+(3+i)*cell, y+32,
                                    fill="black" if i < 12 else "white", outline="") for i in range(24)]
    canvas.create_rectangle(x+26*cell, y, x+28*cell, y+32, fill="#ff00ff", outline="")
    app.update()
    print("READY", flush=True)
    for line in sys.stdin:
        if line.strip() == "CLOCK":
            print(time.time_ns(), flush=True)
        elif line.strip() == "START":
            break
        else:
            return
    else:
        app.destroy()
        return
    start = time.monotonic()
    stamps = []
    def draw():
        t = time.monotonic() - start
        if t >= duration:
            app.destroy()
            return
        n = len(stamps) + 1
        stamp = time.time_ns()
        for item, row, col in tiles:
            pos = (col*119 + int(t * (140 + row*25))) % (w+120) - 100
            canvas.coords(item, pos, row*60+6, pos+96, row*60+51)
        for i, item in enumerate(bits):
            value = ((n >> (i % 12)) & 1) ^ (i // 12)
            canvas.itemconfigure(item, fill="white" if value else "black")
        app.update_idletasks()
        stamps.append(stamp)
        # Keep the requested source cadence without building up stale draws.
        delay = (int((time.monotonic()-start)*rate) + 1)/rate - (time.monotonic()-start)
        app.after(max(1, round(delay*1000)), draw)
    app.after(1, draw)
    app.mainloop()
    print(json.dumps(stamps), flush=True)


def window_handle(title):
    from ctypes import wintypes
    ui = ctypes.windll.user32
    ui.FindWindowW.argtypes = [wintypes.LPCWSTR, wintypes.LPCWSTR]
    ui.FindWindowW.restype = wintypes.HWND
    hwnd = ui.FindWindowW(None, title)
    if not hwnd:
        raise RuntimeError(f"Open the RustDesk session first: {title}")
    return hwnd


def locate(bgra, np):
    for y in range(4, len(bgra)-4, 4):
        b, g, r = bgra[y, :, :3].astype(int).T
        left = (b > 150) & (g > 150) & (r < 110)
        right = (r > 150) & (b > 150) & (g < 110)
        def runs(mask):
            return list(zip(np.where(np.diff(np.r_[False, mask, False].astype(int)) == 1)[0],
                            np.where(np.diff(np.r_[False, mask, False].astype(int)) == -1)[0]))
        for lo, hi in runs(left):
            if hi-lo < 12:
                continue
            for end, finish in runs(right):
                cell = (end-lo)/26
                if cell < 6 or abs((hi-lo)-2*cell)>max(3,cell*.3) or abs((finish-end)-2*cell)>max(3,cell*.3):
                    continue
                return y, [int(lo+(2+i+.5)*cell) for i in range(24)]
    return None


def observe(args):
    from windows_capture import WindowsCapture
    import numpy as np

    hwnd = window_handle(args.title)
    renderer = shlex.quote(args.remote_executable) if args.remote_executable else "python3 -u " + shlex.quote(args.remote_script)
    cmd = ["ssh", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes", args.host,
           f"DISPLAY=:0 {renderer} --source --duration {args.duration} --rate {args.rate}"]
    with subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
                          encoding="utf-8", bufsize=1) as proc:
        def send(line):
            proc.stdin.write(line+"\n")
            proc.stdin.flush()
        if proc.stdout.readline().strip() != "READY":
            raise RuntimeError("X11 benchmark did not start")
        synch = []
        for _ in range(24):
            t1 = time.perf_counter_ns()
            send("CLOCK")
            remote = int(proc.stdout.readline())
            t2 = time.perf_counter_ns()
            synch.append((t2-t1, (t1+t2)//2 - remote))
        rtt, offset = min(synch)
        capture = WindowsCapture(window_hwnd=hwnd, cursor_capture=False,
                                 minimum_update_interval=4, draw_border=False)
        located = threading.Event()
        closed = threading.Event()
        marker = None
        seen = {}
        presented = []
        samples = 0

        @capture.event
        def on_frame_arrived(frame, control):
            nonlocal marker, samples
            at = time.perf_counter_ns()
            pixels = frame.frame_buffer
            if marker is None:
                marker = locate(pixels, np)
                if marker is None: return
                located.set()
            y, xs = marker
            values = pixels[y+2, xs, :3].mean(axis=1)
            binary = values > 128
            if (abs(values-128)>40).all() and (binary[:12] != binary[12:]).all():
                n = int(sum(1 << int(i) for i in np.flatnonzero(binary[:12])))
                if n:
                    seen.setdefault(n, at)
                    if not presented or presented[-1] != n:
                        presented.append(n)
            samples += 1

        @capture.event
        def on_closed():
            closed.set()

        controller = capture.start_free_threaded()
        try:
            if not located.wait(10):
                proc.stdin.close()
                raise RuntimeError("Frame marker not visible in the RustDesk window")
            send("START")
            if closed.wait(args.duration + .4):
                raise RuntimeError("RustDesk window closed during measurement")
        finally:
            controller.stop()
        stamps = json.loads(proc.stdout.readline())
        if proc.wait(timeout=8): raise RuntimeError("Source exited with error")
    # Drop warm-up and the last redraw, which can be replaced as the window closes.
    chosen = [(n,t) for n,t in sorted(seen.items())
              if n <= len(stamps) and stamps[0]+2e9 <= stamps[n-1] <= stamps[-1]-1e9]
    if len(chosen)<3: raise RuntimeError(f"Too few decoded markers: {len(chosen)}")
    elapsed = (chosen[-1][1]-chosen[0][1])/1e9
    lag = [(t-(stamps[n-1]+offset))/1e6 for n,t in chosen]
    intervals = [(b[1]-a[1])/1e6 for a,b in zip(chosen, chosen[1:])]
    valid = {n for n, _ in chosen}
    order = [n for n in presented if n in valid]
    times = sorted(t for _, t in chosen)
    seconds = int(elapsed)
    buckets = [sum(times[0] + i*10**9 <= t < times[0] + (i+1)*10**9 for t in times) for i in range(seconds)]
    report = dict(displayed_per_full_second=buckets, out_of_order=sum(b < a for a, b in zip(order, order[1:])),
                  source_rate_setting=args.rate, source_frames=len(stamps),
                  source_fps=round((len(stamps)-1)*1e9/(stamps[-1]-stamps[0]),2),
                  measured_seconds=round(elapsed,2), distinct_frames=len(chosen),
                  displayed_fps=round((len(chosen)-1)/elapsed,2),
                  draw_to_client_ms_p50=round(statistics.median(lag),2),
                  draw_to_client_ms_p95=round(float(np.percentile(lag,95)),2),
                  frame_interval_ms_p95=round(float(np.percentile(intervals,95)),2),
                  ssh_min_rtt_ms=round(rtt/1e6,2), observer_samples_per_second=round(samples/(args.duration+.4),1))
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    cli = argparse.ArgumentParser()
    cli.add_argument("--source", action="store_true")
    cli.add_argument("--host")
    cli.add_argument("--remote-executable", help="Run a native renderer with the same timestamp protocol")
    cli.add_argument("--remote-script")
    cli.add_argument("--title")
    cli.add_argument("--duration", type=int, default=18, choices=range(6, 41))
    cli.add_argument("--rate", type=int, default=60, choices=(30, 60))
    options = cli.parse_args()
    if options.source:
        source(options.duration, options.rate)
    else:
        if not options.host or not options.title:
            cli.error("observation requires --host and the exact RustDesk window --title")
        if not options.remote_executable and not options.remote_script:
            cli.error("specify --remote-script or --remote-executable on the board")
        observe(options)
