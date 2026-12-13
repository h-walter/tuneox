"""Startup timing for V02: launch an app, capture its biggest window every
~150 ms and save a frame at each change, so you can see when the track list
first shows. Quit the app first.

  uv run --with pyobjc-framework-Quartz python scripts/time_startup.py TuneOx /tmp/t.png [open args, e.g. --env TUNEOX_LIBRARY=...]
  uv run --with pyobjc-framework-Quartz python scripts/time_startup.py rekordbox /tmp/r.png

Needs Screen Recording permission for the terminal."""
import subprocess, sys, time, Quartz
app, out = sys.argv[1], sys.argv[2]
QUIET = 3.0  # seconds without change = settled

def window():
    ws = Quartz.CGWindowListCopyWindowInfo(Quartz.kCGWindowListOptionAll, Quartz.kCGNullWindowID)
    ws = [w for w in ws if w.get("kCGWindowOwnerName", "").lower() == app.lower() and w.get("kCGWindowLayer") == 0 and w["kCGWindowBounds"]["Height"] > 300]
    return max(ws, key=lambda w: w["kCGWindowBounds"]["Width"] * w["kCGWindowBounds"]["Height"], default=None)

def grab(wid):
    return Quartz.CGWindowListCreateImage(Quartz.CGRectNull, Quartz.kCGWindowListOptionIncludingWindow, wid,
                                          Quartz.kCGWindowImageBoundsIgnoreFraming | Quartz.kCGWindowImageNominalResolution)

def thumb(img, W=96, H=60):
    cs = Quartz.CGColorSpaceCreateDeviceGray()
    ctx = Quartz.CGBitmapContextCreate(None, W, H, 8, W, cs, Quartz.kCGImageAlphaNone)
    Quartz.CGContextDrawImage(ctx, Quartz.CGRectMake(0, 0, W, H), img)
    return bytes(Quartz.CGBitmapContextGetData(ctx).as_buffer(W * H))

changes = []
def save(img, out):
    url = Quartz.CFURLCreateWithFileSystemPath(None, out, Quartz.kCFURLPOSIXPathStyle, False)
    d = Quartz.CGImageDestinationCreateWithURL(url, 'public.png', 1, None)
    Quartz.CGImageDestinationAddImage(d, img, None); Quartz.CGImageDestinationFinalize(d)
t0 = time.monotonic()
subprocess.run(["open", *sys.argv[3:], "-a", app], check=True)
first_win = last_change = None; prev = None; last_img = None; size = None
while time.monotonic() - t0 < 90:
    w = window()
    now = time.monotonic() - t0
    if w:
        b = w["kCGWindowBounds"]; s = (w["kCGWindowNumber"], b["Width"], b["Height"])
        img = grab(w["kCGWindowNumber"])
        if img is not None:
            th = thumb(img)
            if first_win is None: first_win = now
            if prev is None or s != size or sum(abs(a - c) for a, c in zip(th, prev)) / len(th) > 0.5:
                last_change = now; prev = th; size = s; changes.append(now); save(img, f"{out[:-4]}_{len(changes):02d}_{now:05.2f}.png")
            last_img = img
            if now - last_change >= QUIET: break
    time.sleep(0.1)
url = Quartz.CFURLCreateWithFileSystemPath(None, out, Quartz.kCFURLPOSIXPathStyle, False)
d = Quartz.CGImageDestinationCreateWithURL(url, "public.png", 1, None)
Quartz.CGImageDestinationAddImage(d, last_img, None); Quartz.CGImageDestinationFinalize(d)
print(" ".join(f"{c:.2f}" for c in changes)); print(f"{app}: window at {first_win:.2f}s, settled at {last_change:.2f}s, window {size[1]:.0f}x{size[2]:.0f}")
