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


# A floating dock in the middle, a matching pill for status on the right.
ICONS = [657 + 55 * i for i in range(12)]
# The icon under the pointer grows, and its neighbours grow a little.
grow = {3: 1.15, 4: 1.45, 5: 1.15}
widths = [round(62 * grow.get(i, 1)) for i in range(12)]
left = (W - sum(widths)) // 2
foot = H - 8
panel((left - 14, foot - 70, left + sum(widths) + 14, foot), 24, (34, 30, 46, 175))
over((left - 14, foot - 70, left + sum(widths) + 14, foot), 24, outline=(255, 255, 255, 60))
x = left
for i, source in enumerate(ICONS):
    cx, size = x + widths[i] // 2, round(48 * grow.get(i, 1))
    picture = icon(source, 190).resize((size, size), Image.LANCZOS)
    put(picture, cx, foot - 14 - size // 2)
    if i in (2, 4, 5, 11):
        over((cx - 3, foot - 9, cx + 2, foot - 4), 3, fill=(235, 235, 245, 230))
    if i == 4:
        name = "Microsoft Edge"
        half = int(text.getlength(name)) // 2 + 14
        tip = (cx - half, foot - 116, cx + half, foot - 86)
        panel(tip, 9, (34, 30, 46, 220))
        over(tip, 9, outline=(255, 255, 255, 50))
        ImageDraw.Draw(screen).text((cx, foot - 101), name, font=text, anchor="mm", fill=(255, 255, 255, 240))
    x += widths[i]
def write(xy, value, font, anchor="mm"):
    ImageDraw.Draw(screen).text(xy, value, font=font, anchor=anchor, fill=(255, 255, 255, 240))


pill = (1500, foot - 52, W - 8, foot)
panel(pill, 22, (34, 30, 46, 175))
over(pill, 22, outline=(255, 255, 255, 60))
mid = foot - 26
write((1528, mid), "\uE70D", glyph)
write((1570, mid), "\uE701", glyph)
write((1604, mid), "\uE767", glyph)
write((1638, mid), "\uE83F", glyph)
write((1654, mid), "100%", text, "lm")
write((W - 26, mid), "Mon 14 Dec  10:23 PM", text, "rm")
box = (1560, foot - 184, 1820, foot - 64)
panel(box, 18, (34, 30, 46, 215))
over(box, 18, outline=(255, 255, 255, 60))
for n in range(10):
    put(icon(685 + 50 * (n + 2), 135, 16), box[0] + 30 + 50 * (n % 5), box[1] + 35 + 50 * (n // 5))

screen.crop((0, H - TALL, W, H)).convert("RGB").save(out)
