"""Builds the README hero images from the shots dist/readme-shots.ps1 took.

    python3 tools/readme-shots/compose.py <shots dir> <out dir>

Writes hero-light.webp and hero-dark.webp: the report, budget, email and picture in a 2x2 grid
on a transparent background, corners rounded so no desktop shows through.
"""
import sys
from pathlib import Path
from PIL import Image, ImageDraw, ImageFilter

SHOTS = ["quarterly-report-pdf", "household-budget-xlsx", "team-day-at-the-lake-eml", "lake-at-dusk-jpg"]
CELL_W, GAP, PAD, RADIUS = 800, 28, 24, 8


def window(path):
    im = Image.open(path).convert("RGBA")
    im = im.crop((1, 1, im.width - 1, im.height - 1))  # desktop pixels at the edges
    im = im.resize((CELL_W, round(im.height * CELL_W / im.width)), Image.LANCZOS)
    mask = Image.new("L", im.size, 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, im.width - 1, im.height - 1), RADIUS, fill=255)
    im.putalpha(mask)
    return im


def hero(shots, theme):
    wins = [window(shots / f"{theme}-{n}.png") for n in SHOTS]
    cell_h = max(w.height for w in wins)
    W = PAD * 2 + CELL_W * 2 + GAP
    H = PAD * 2 + cell_h * 2 + GAP
    canvas = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    shadow = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    for i, w in enumerate(wins):
        x, y = PAD + (i % 2) * (CELL_W + GAP), PAD + (i // 2) * (cell_h + GAP)
        s = Image.new("RGBA", w.size, (0, 0, 0, 90))
        s.putalpha(w.getchannel("A").point(lambda a: a * 90 // 255))
        shadow.alpha_composite(s, (x, y + 6))
        canvas.alpha_composite(w, (x, y))
    shadow = shadow.filter(ImageFilter.GaussianBlur(10))
    shadow.alpha_composite(canvas)
    return shadow


if __name__ == "__main__":
    shots, out = Path(sys.argv[1]), Path(sys.argv[2])
    out.mkdir(parents=True, exist_ok=True)
    for theme in ("light", "dark"):
        p = out / f"hero-{theme}.webp"
        hero(shots, theme).save(p, "WEBP", quality=88, method=6)
        print(p, p.stat().st_size // 1024, "KB")
