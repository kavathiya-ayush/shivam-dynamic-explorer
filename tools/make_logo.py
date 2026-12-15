"""Writes the DS Explorer logo: crates/rf-app/assets/dsexplorer.svg (32 px and up) and dsexplorer-small.svg (16-24 px, no
gloss, bigger letters). A folder tile in the Shivam Dynamic blue-violet with "DS" on it, the letters drawn as outlines from
Bricolage Grotesque 96pt SemiBold (assets/fonts, SIL OFL 1.1), so the SVG needs no font.

    python tools/make_logo.py        (needs fonttools)
    python tools/make_icon.py        (then: the .ico and .png from these SVGs)
    python tools/make_wordmark.py    (and the wordmark beside the name)
"""
from pathlib import Path

from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "crates" / "rf-app" / "assets"
FONT = ASSETS / "fonts" / "BricolageGrotesque96pt-SemiBold.otf"
TOP, BOTTOM = "#38bdf8", "#6d28d9"  # sky to violet: the brand gradient
TAB = "#1e3a8a"

# the folder, in a 1000 x 1000 square: a tab at the top left, the body below it
BODY = "M80 230 h840 a80 80 0 0 1 80 80 v560 a80 80 0 0 1 -80 80 h-840 a80 80 0 0 1 -80 -80 v-560 a80 80 0 0 1 80 -80 z"
BACK = "M80 120 h250 a60 60 0 0 1 48 24 l40 52 a60 60 0 0 0 48 24 h454 a80 80 0 0 1 80 80 v100 h-1000 v-200 a80 80 0 0 1 80 -80 z"


def letters(text, height, cx, cy):
    """`text` as one outline path, its cap height `height`, centred on (cx, cy)."""
    tt = TTFont(FONT)
    glyphs = tt.getGlyphSet()
    cmap = tt.getBestCmap()
    hmtx = tt["hmtx"]
    scale = height / tt["OS/2"].sCapHeight
    names = [cmap[ord(c)] for c in text]
    tracking = -0.02 * tt["head"].unitsPerEm
    width = sum(hmtx[n][0] for n in names) + tracking * (len(names) - 1)
    # the ink's own box, so the letters sit in the optical middle rather than by their advances
    bp = BoundsPen(glyphs)
    x = 0.0
    for n in names:
        glyphs[n].draw(TransformPen(bp, (1, 0, 0, 1, x, 0)))
        x += hmtx[n][0] + tracking
    x0, y0, x1, y1 = bp.bounds
    ox = cx - (x0 + x1) / 2 * scale
    oy = cy + (y0 + y1) / 2 * scale
    pen = SVGPathPen(glyphs)
    x = 0.0
    for n in names:
        glyphs[n].draw(TransformPen(pen, (scale, 0, 0, -scale, ox + x * scale, oy)))
        x += hmtx[n][0] + tracking
    return pen.getCommands(), width * scale


def svg(small):
    d, _ = letters("DS", 430 if small else 360, 500, 570)
    gloss = "" if small else (
        '<path d="' + BODY + '" fill="url(#gloss)"/>\n'
        '  <path d="' + BODY + '" fill="none" stroke="#fff" stroke-opacity="0.22" stroke-width="8"/>\n  '
    )
    return (
        f"<!-- DS Explorer logo{' (16-24 px)' if small else ''}: made by tools/make_logo.py. Letters: Bricolage Grotesque, SIL OFL 1.1. -->\n"
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1000 1000">\n'
        "  <defs>\n"
        f'    <linearGradient id="body" x1="0" y1="0" x2="0.35" y2="1"><stop offset="0" stop-color="{TOP}"/><stop offset="1" stop-color="{BOTTOM}"/></linearGradient>\n'
        '    <linearGradient id="gloss" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#fff" stop-opacity="0.25"/><stop offset="0.5" stop-color="#fff" stop-opacity="0"/></linearGradient>\n'
        "  </defs>\n"
        f'  <path d="{BACK}" fill="{TAB}"/>\n'
        f'  <path d="{BODY}" fill="url(#body)"/>\n'
        f"  {gloss}"
        f'<path d="{d}" fill="#ffffff"/>\n'
        "</svg>\n"
    )


def main():
    for name, small in (("dsexplorer.svg", False), ("dsexplorer-small.svg", True)):
        (ASSETS / name).write_text(svg(small), encoding="utf-8", newline="\n")
        print(ASSETS / name)


if __name__ == "__main__":
    main()
