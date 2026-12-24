"""Draws Keymaster's icon: crates/app/assets/Keymaster.ico, icon.png and docs/images/logo.png.

The same mark as `logo` in crates/app/src/panels.rs: a block lifted off the one its peg fits into.
"""
from pathlib import Path
from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
DARK, AMBER, PALE = (20, 24, 33, 255), (245, 183, 40, 255), (230, 235, 245, 255)


def draw(size):
    s = size * 4
    u = s / 32
    im = Image.new("RGBA", (s, s))
    d = ImageDraw.Draw(im)

    def box(x, y, w, h, r, c):
        d.rounded_rectangle((x * u, y * u, (x + w) * u - 1, (y + h) * u - 1), r * u, fill=c)

    box(0, 0, 32, 32, 7, DARK)
    box(7, 6, 18, 7, 1.6, AMBER)
    box(13, 11.5, 6, 6, 1, AMBER)
    box(7, 16, 4.6, 10, 1.4, PALE)
    box(20.4, 16, 4.6, 10, 1.4, PALE)
    box(7, 20, 18, 6, 1.6, PALE)
    return im.resize((size, size), Image.LANCZOS)


sizes = [16, 24, 32, 48, 64, 128, 256]
assets = ROOT / "crates/app/assets"
big = draw(256)
big.save(assets / "icon.png")
big.save(assets / "Keymaster.ico", sizes=[(s, s) for s in sizes], append_images=[draw(s) for s in sizes[:-1]])
(ROOT / "docs/images").mkdir(parents=True, exist_ok=True)
big.save(ROOT / "docs/images/logo.png")
