"""Draws a picture of the planned taskbar. Arguments: screenshot with the icons, wallpaper, output."""
import sys

from PIL import Image, ImageChops, ImageDraw, ImageFilter, ImageFont

shot, wallpaper, out = sys.argv[1:]
shot = Image.open(shot).convert("RGB")
W, H, BAR, TALL = 1920, 1080, 60, 330
FONTS = "C:/Windows/Fonts/"
text = ImageFont.truetype(FONTS + "segoeui.ttf", 15)
glyph = ImageFont.truetype(FONTS + "SegoeIcons.ttf", 20)

paper = Image.open(wallpaper).convert("RGB")
scale = max(W / paper.width, H / paper.height)
paper = paper.resize((round(paper.width * scale), round(paper.height * scale)), Image.LANCZOS)
x, y = (paper.width - W) // 2, (paper.height - H) // 2
screen = paper.crop((x, y, x + W, y + H)).convert("RGBA")


def icon(cx, cy, half=19):
    """Cuts an icon out of the screenshot, making the flat colour behind it clear."""
    piece = shot.crop((cx - half, cy - half, cx + half, cy + half))
    behind = Image.new("RGB", piece.size, piece.getpixel((0, 0)))
    r, g, b = ImageChops.difference(piece, behind).split()
    mask = ImageChops.lighter(ImageChops.lighter(r, g), b).point(lambda v: min(255, max(0, v - 6) * 12))
    piece = piece.convert("RGBA")
    piece.putalpha(mask)
    return piece


def put(picture, cx, cy):
    screen.alpha_composite(picture, (cx - picture.width // 2, cy - picture.height // 2))


def panel(box, radius, tint):
    """A rounded, see-through dark surface that blurs what is behind it."""
    blurred = screen.crop(box).filter(ImageFilter.GaussianBlur(18))
    blurred = Image.alpha_composite(blurred, Image.new("RGBA", blurred.size, tint))
    mask = Image.new("L", blurred.size, 0)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, blurred.width - 1, blurred.height - 1), radius, fill=255)
    screen.paste(blurred, box[:2], mask)


def over(box, radius, fill=None, outline=None):
    layer = Image.new("RGBA", screen.size, (0, 0, 0, 0))
    ImageDraw.Draw(layer).rounded_rectangle(box, radius, fill=fill, outline=outline)
    screen.alpha_composite(layer)


top, mid = H - BAR, H - BAR // 2
panel((0, top, W, H), 0, (24, 22, 32, 205))
over((0, top, W, top), 0, fill=(255, 255, 255, 28))
draw = ImageDraw.Draw(screen)

# Apps: centred, no labels. A short line marks a running one, a long blue one the active one.
running, active = {2, 4, 5, 11}, 11
apps = [657 + 55 * i for i in range(12)]
left = (W - 55 * len(apps)) // 2
for i, source in enumerate(apps):
    cx = left + 55 * i + 27
    if i == active:
        over((cx - 24, top + 6, cx + 24, H - 6), 6, fill=(255, 255, 255, 24))
    put(icon(source, 190), cx, mid - 2)
    if i in running:
        half = 9 if i == active else 4
        colour = (96, 205, 255, 255) if i == active else (170, 170, 180, 255)
        draw.rounded_rectangle((cx - half, H - 11, cx + half, H - 8), 2, fill=colour)


def write(xy, value, font, anchor="mm"):
    ImageDraw.Draw(screen).text(xy, value, font=font, anchor=anchor, fill=(255, 255, 255, 240))


# Clock.
write((W - 18, mid - 9), "10:23 PM", text, "rm")
write((W - 18, mid + 11), "14-Dec-26", text, "rm")
# Network, volume and battery as one button.
over((1651, top + 8, 1812, H - 8), 6, fill=(255, 255, 255, 14))
write((1672, mid), "\uE701", glyph)
write((1706, mid), "\uE767", glyph)
write((1740, mid), "\uE83F", glyph)
write((1758, mid), "100%", text, "lm")
# The button that opens the tray panel, shown open.
over((1601, top + 8, 1641, H - 8), 6, fill=(255, 255, 255, 30))
write((1621, mid), "\uE70D", glyph)

# Tray panel: your apps' icons, five to a row.
box = (1491, top - 130, 1751, top - 12)
panel(box, 10, (32, 30, 42, 225))
over(box, 10, outline=(255, 255, 255, 36))
for n in range(10):
    put(icon(685 + 50 * (n + 2), 135, 16), box[0] + 30 + 50 * (n % 5), box[1] + 34 + 50 * (n // 5))

screen.crop((0, H - TALL, W, H)).convert("RGB").save(out)
