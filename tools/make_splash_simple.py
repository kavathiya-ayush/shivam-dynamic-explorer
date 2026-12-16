"""Writes the DS Explorer splash animation: crates/rf-app/assets/splash.webp (1040 x 600, 108 frames at 30 per second, what the
update window plays) and splash.gif (520 x 300, 54 frames, what Setup.exe shows). The wordmark (assets/dsexplorer-wordmark.svg)
rises and fades in over a dark dotted field while a blue light sweeps across. Rendering of the SVG uses headless Chrome or Edge;
the frames are drawn with Pillow.

    python tools/make_splash_simple.py
"""
import math
import os
import shutil
import subprocess
import tempfile

from PIL import Image, ImageChops, ImageDraw, ImageFilter

HERE = os.path.dirname(os.path.abspath(__file__))
ASSETS = os.path.join(HERE, "..", "crates", "rf-app", "assets")
W, H = 1040, 600
FRAMES = 108
BG = (11, 13, 22)
BLUE = (56, 189, 248)


def browser():
    for p in (
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
    ):
        if os.path.exists(p):
            return p
    raise SystemExit("Chrome or Edge is needed to render the SVG")


def wordmark(width):
    """The wordmark at `width` pixels, transparent."""
    work = tempfile.mkdtemp(prefix="ds-splash-")
    try:
        svg = open(os.path.join(ASSETS, "dsexplorer-wordmark.svg"), encoding="utf-8").read()
        vb = svg.split('viewBox="0 0 ', 1)[1].split('"', 1)[0].split()
        height = round(width * float(vb[1]) / float(vb[0]))
        svg = svg.replace("<svg xmlns", f'<svg width="{width}" height="{height}" xmlns', 1)
        page = os.path.join(work, "w.html")
        open(page, "w", encoding="utf-8").write(f"<!doctype html><html><body style='margin:0;background:transparent'>{svg}</body></html>")
        out = os.path.join(work, "w.png")
        subprocess.run(
            [browser(), "--headless=new", "--disable-gpu", "--hide-scrollbars", "--force-device-scale-factor=1",
             f"--user-data-dir={os.path.join(work, 'profile')}", "--default-background-color=00000000",
             f"--window-size={width},{height}", f"--screenshot={out}", "file:///" + page.replace("\\", "/")],
            check=True, capture_output=True,
        )
        return Image.open(out).convert("RGBA").crop((0, 0, width, height))
    finally:
        shutil.rmtree(work, ignore_errors=True)


def ease(t):
    t = max(0.0, min(1.0, t))
    return 1 - (1 - t) ** 3


def background():
    img = Image.new("RGBA", (W, H), BG + (255,))
    d = ImageDraw.Draw(img)
    for y in range(20, H, 40):
        for x in range(20, W, 40):
            d.ellipse((x - 1.5, y - 1.5, x + 1.5, y + 1.5), fill=(40, 46, 66, 255))
    return img


def sweep(t):
    """A glowing curve whose bright head travels from left to right."""
    layer = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    pts = [(x, H * 0.72 - 120 * math.sin((x / W) * math.pi * 1.1) + 30 * math.sin(x / 90)) for x in range(-20, W + 21, 8)]
    # starts on screen so that no two frames are the same: libwebp merges equal frames into one long one
    head = 0.02 + 1.2 * t
    for (x0, y0), (x1, y1) in zip(pts, pts[1:]):
        u = x0 / W
        a = max(0.0, 1 - abs(u - head) / 0.35) if u <= head + 0.02 else 0.0
        if a > 0:
            d.line((x0, y0, x1, y1), fill=BLUE + (int(255 * a),), width=4)
    glow = layer.filter(ImageFilter.GaussianBlur(10))
    return Image.alpha_composite(glow, layer)


def main():
    mark = wordmark(820)
    bg = background()
    frames = []
    for i in range(FRAMES):
        t = i / (FRAMES - 1)
        f = bg.copy()
        f = Image.alpha_composite(f, sweep(t))
        k = ease(0.02 + t / 0.45)
        m = mark.copy()
        alpha = m.getchannel("A").point(lambda v, k=k: int(v * k))
        m.putalpha(alpha)
        x = (W - m.width) // 2
        y = (H - m.height) // 2 + int(40 * (1 - k)) - 10
        f.alpha_composite(m, (x, y))
        frames.append(f.convert("RGB"))
    webp = os.path.join(ASSETS, "splash.webp")
    frames[0].save(webp, save_all=True, append_images=frames[1:], duration=33, loop=0, quality=82, method=6)
    small = [fr.resize((W // 2, H // 2), Image.LANCZOS) for fr in frames[::2]]
    pal = [s.quantize(colors=128, method=Image.MEDIANCUT, dither=Image.FLOYDSTEINBERG) for s in small]
    gif = os.path.join(ASSETS, "splash.gif")
    pal[0].save(gif, save_all=True, append_images=pal[1:], duration=66, loop=0, optimize=True)
    print(webp, os.path.getsize(webp), "bytes;", gif, os.path.getsize(gif), "bytes")


if __name__ == "__main__":
    main()
