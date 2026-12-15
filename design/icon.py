"""Writes assets/tern.ico: the same drawing as the window icon in tern-ui."""

import pathlib
import sys

root = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(root / "target" / "pylib"))
from PIL import Image, ImageDraw

SCALE = 16  # Drawn large on the 64 unit grid, then shrunk smoothly.
TEAL, STRIPE = (0x4F, 0xC9, 0xB8, 255), (0x16, 0x18, 0x1D, 255)

art = Image.new("RGBA", (64 * SCALE, 64 * SCALE))
draw = ImageDraw.Draw(art)
for left, top, right, bottom, colour in [
    (6, 10, 30, 20, TEAL),
    (6, 18, 58, 54, TEAL),
    (6, 25, 58, 29, STRIPE),
]:
    draw.rectangle([left * SCALE, top * SCALE, right * SCALE - 1, bottom * SCALE - 1], colour)

sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
frames = [art.resize((s, s), Image.LANCZOS) for s in sizes]
frames[-1].save(root / "assets" / "tern.ico", sizes=[(s, s) for s in sizes], append_images=frames[:-1])
