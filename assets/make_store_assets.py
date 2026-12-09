"""Draws the MSIX package's logos (Start menu, taskbar, Store) from the same design as the
icon and writes them to packaging/msix/Assets/.

    python3 assets/make_store_assets.py          (needs Pillow)

Each logo is the icon tile on a transparent background, centred with the margins Windows
expects for that slot, at 100% and 200% scale. The Square44x44 logo also gets the exact
"targetsize" pixel sizes Explorer and the taskbar ask for, plated and unplated.
"""
from pathlib import Path

from PIL import Image

from make_icon import draw

OUT = Path(__file__).resolve().parent.parent / "packaging" / "msix" / "Assets"


def logo(w, h, icon):
    """The tile, `icon` px square, centred on a transparent w x h canvas."""
    img = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    tile = draw(icon)
    img.paste(tile, ((w - icon) // 2, (h - icon) // 2), tile)
    return img


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    files = {}
    for scale in (100, 200):
        k = scale / 100
        # App list / taskbar: the tile fills the box (Windows adds no plate for desktop apps).
        files[f"Square44x44Logo.scale-{scale}.png"] = logo(round(44 * k), round(44 * k), round(44 * k))
        # Start tile: the tile at about two thirds, centred.
        files[f"Square150x150Logo.scale-{scale}.png"] = logo(round(150 * k), round(150 * k), round(100 * k))
        files[f"Wide310x150Logo.scale-{scale}.png"] = logo(round(310 * k), round(150 * k), round(100 * k))
        files[f"StoreLogo.scale-{scale}.png"] = logo(round(50 * k), round(50 * k), round(50 * k))
        files[f"SplashScreen.scale-{scale}.png"] = logo(round(620 * k), round(300 * k), round(200 * k))
    for size in (16, 20, 24, 32, 40, 48, 64, 256):
        files[f"Square44x44Logo.targetsize-{size}.png"] = draw(size)
        files[f"Square44x44Logo.targetsize-{size}_altform-unplated.png"] = draw(size)
        files[f"Square44x44Logo.targetsize-{size}_altform-lightunplated.png"] = draw(size)
    for name, img in files.items():
        img.save(OUT / name, "PNG", optimize=True)
    total = sum((OUT / n).stat().st_size for n in files)
    print(f"{OUT}: {len(files)} files, {total} bytes")


if __name__ == "__main__":
    main()
