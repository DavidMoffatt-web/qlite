"""Draws qlite's icon at every size the .ico carries and writes assets/qlite.ico.

    python3 assets/make_icon.py          (needs Pillow)

The design sits on a 16-unit grid. Up to 32 px each edge is snapped to whole pixels, so the
tray icon stays sharp at 100-200% scaling; larger sizes keep the exact geometry. Every size
is stored PNG-compressed, which keeps the .ico (and the exe) small.
"""
import io
import struct
import sys
from pathlib import Path

from PIL import Image, ImageDraw

SIZES = [16, 20, 24, 32, 40, 48, 64, 256]
SS = 16  # supersampling factor

TILE_TOP = (74, 137, 247)
TILE_BOTTOM = (29, 78, 216)
TILE_EDGE = (23, 56, 160)
PAGE = (255, 255, 255)
FOLD = (191, 210, 252)
LINES = (147, 178, 245)
BOLT = (252, 191, 36)

BOLT_SHAPE = [(12.2, 3.6), (8.4, 9.4), (10.9, 9.4), (9.8, 14.0), (14.2, 7.6), (11.9, 7.6), (13.9, 3.6)]
# (left, top, rows) of hand-placed bolt pixels for the smallest sizes.
PIXEL_BOLTS = {
    16: (10, 4, ["..###", "..##.", ".###.", ".##..", "#####", "..##.", ".##..", ".#...", "##...", "#...."]),
    20: (12, 4, ["...###", "..###.", "..##..", ".###..", ".##...", "######", "..###.", "..##..", ".##...", ".#....", "##....", "#....."]),
}


def draw(s):
    k = s / 16
    snap = s <= 32
    big = s * SS

    def px(c):
        v = round(c * k) if snap else c * k
        return v * SS

    img = Image.new("RGBA", (big, big), (0, 0, 0, 0))

    # Tile: vertical gradient inside a rounded square.
    m = 0 if s < 48 else 0.5
    grad = Image.new("RGBA", (big, big))
    gd = ImageDraw.Draw(grad)
    for y in range(big):
        t = y / (big - 1)
        gd.line([(0, y), (big, y)], fill=tuple(round(a + (b - a) * t) for a, b in zip(TILE_TOP, TILE_BOTTOM)) + (255,))
    mask = Image.new("L", (big, big), 0)
    md = ImageDraw.Draw(mask)
    r = px(3)
    md.rounded_rectangle([px(m), px(m), px(16 - m) - 1, px(16 - m) - 1], radius=r, fill=255)
    # (the gradient is reused below to cut the gap around the bolt)
    if s >= 32:  # a thin darker rim so the tile holds its edge on light backgrounds
        edge = Image.new("RGBA", (big, big), TILE_EDGE + (255,))
        img.paste(edge, (0, 0), mask)
        inner = Image.new("L", (big, big), 0)
        ImageDraw.Draw(inner).rounded_rectangle(
            [px(m) + s * SS // 64, px(m) + s * SS // 64, px(16 - m) - 1 - s * SS // 64, px(16 - m) - 1 - s * SS // 64],
            radius=r - s * SS // 64, fill=255)
        img.paste(grad, (0, 0), inner)
    else:
        img.paste(grad, (0, 0), mask)

    d = ImageDraw.Draw(img)
    # Page with a folded top-right corner, left of centre to leave room for the bolt.
    x0, y0, x1, y1, f = 2, 2, 10, 14, 3
    if s >= 24:
        x0, y0, x1, y1, f = 2.5, 2.5, 10.5, 13.5, 3
    d.polygon([(px(x0), px(y0)), (px(x1 - f), px(y0)), (px(x1), px(y0 + f)), (px(x1), px(y1)), (px(x0), px(y1))], fill=PAGE)
    d.polygon([(px(x1 - f), px(y0)), (px(x1 - f), px(y0 + f)), (px(x1), px(y0 + f))], fill=FOLD)

    # Text lines on the page.
    if s < 24:
        lh, rows = 1, [(6, 5), (9, 4)] if s < 20 else [(6, 5), (8, 6), (10, 4)]
    else:
        lh, rows = 0.75, [(6, 5), (8.25, 6), (10.5, 4)]
    for y, w in rows:
        top = px(y)
        d.rectangle([px(x0 + 1), top, px(x0 + 1 + w) - 1, top + (SS if snap else lh * k * SS) - 1], fill=LINES)

    # Lightning bolt, right of the page and overlapping its edge. A gap in the tile's colour
    # separates it from the page. Hand-placed pixels at 16 and 20 px; a polygon above that.
    bolt = Image.new("L", (big, big), 0)
    gap = Image.new("L", (big, big), 0)
    if s in PIXEL_BOLTS:
        ox, oy, rows = PIXEL_BOLTS[s]
        bd, gd2 = ImageDraw.Draw(bolt), ImageDraw.Draw(gap)
        for j, row in enumerate(rows):
            for i, c in enumerate(row):
                if c == "#":
                    x, y = (ox + i) * SS, (oy + j) * SS
                    bd.rectangle([x, y, x + SS - 1, y + SS - 1], fill=255)
                    gd2.rectangle([x - SS, y, x + 2 * SS - 1, y + SS - 1], fill=255)
    else:
        pts = [(px(x), px(y)) for x, y in BOLT_SHAPE]
        ImageDraw.Draw(bolt).polygon(pts, fill=255)
        g = ImageDraw.Draw(gap)
        g.polygon(pts, fill=255)
        g.line(pts + [pts[0]], fill=255, width=round(0.9 * k * SS), joint="curve")
    img.paste(grad, (0, 0), gap)
    img.paste(Image.new("RGBA", (big, big), BOLT + (255,)), (0, 0), bolt)
    return img.resize((s, s), Image.BOX)


def ico(images):
    head = struct.pack("<HHH", 0, 1, len(images))
    entries, blobs = b"", b""
    offset = 6 + 16 * len(images)
    for im in images:
        buf = io.BytesIO()
        im.save(buf, "PNG", optimize=True)
        data = buf.getvalue()
        w = im.width if im.width < 256 else 0
        entries += struct.pack("<BBBBHHII", w, w, 0, 0, 1, 32, len(data), offset)
        blobs += data
        offset += len(data)
    return head + entries + blobs


if __name__ == "__main__":
    here = Path(__file__).parent
    images = [draw(s) for s in SIZES]
    out = here / "qlite.ico"
    out.write_bytes(ico(images))
    print(f"{out}: {out.stat().st_size} bytes")
    if len(sys.argv) > 1:  # optional preview sheet
        sheet = Image.new("RGBA", (sum(SIZES) + 10 * len(SIZES), 260), (240, 240, 240, 255))
        x = 5
        for im in images:
            sheet.paste(im, (x, 2), im)
            x += im.width + 10
        sheet.save(sys.argv[1])
