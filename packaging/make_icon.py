"""Draw Riff's app icon: a green guitar pick with an equalizer cut-out on a
dark macOS-style squircle. Rendered at 4x and downsampled for clean edges."""
import math, sys
from PIL import Image, ImageDraw, ImageFilter, ImageChops

S = 4096                      # supersampled canvas (final 1024)
k = S / 1024

def squircle_mask(size, inset, radius):
    m = Image.new("L", (size, size), 0)
    ImageDraw.Draw(m).rounded_rectangle([inset, inset, size - inset, size - inset], radius=radius, fill=255)
    return m

def vgrad(size, top, bottom):
    g = Image.new("RGB", (1, 256))
    for y in range(256):
        t = y / 255
        g.putpixel((0, y), tuple(int(top[i] + (bottom[i] - top[i]) * t) for i in range(3)))
    return g.resize((size, size), Image.BICUBIC)

def pick_points(cx, cy, w, h, n=400):
    """Rounded guitar-pick outline: wide rounded top tapering to a soft point."""
    pts = []
    for i in range(n):
        a = 2 * math.pi * i / n
        x = math.sin(a)
        y = -math.cos(a)
        # widen the top, pinch the bottom into a soft point
        if y > 0:
            x *= (1 - 0.55 * y ** 1.6)
            y *= 1.08
        else:
            x *= 1.0 + 0.06 * (-y)
        pts.append((cx + x * w / 2, cy + y * h / 2))
    return pts

canvas = Image.new("RGBA", (S, S), (0, 0, 0, 0))

# Squircle background (Apple grid: 824/1024 body, ~185 radius)
inset, radius = int(100 * k), int(185 * k)
bg = vgrad(S, (36, 36, 40), (8, 8, 10)).convert("RGBA")
glow = Image.new("L", (S, S), 0)
ImageDraw.Draw(glow).ellipse([S * 0.18, S * 0.12, S * 0.82, S * 0.76], fill=110)
glow = glow.filter(ImageFilter.GaussianBlur(S * 0.09))
green_layer = Image.new("RGBA", (S, S), (30, 215, 96, 255))
bg = Image.composite(green_layer, bg, glow.point(lambda v: int(v * 0.55)))
body = squircle_mask(S, inset, radius)
# soft drop shadow under the squircle
shadow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
sh = squircle_mask(S, inset, radius).filter(ImageFilter.GaussianBlur(28 * k))
shadow.putalpha(sh.point(lambda v: int(v * 0.45)))
canvas.alpha_composite(shadow, (0, int(12 * k)))
canvas.paste(bg, (0, 0), body)

# Thin inner highlight on the top edge
hl = Image.new("L", (S, S), 0)
ImageDraw.Draw(hl).rounded_rectangle([inset, inset, S - inset, S - inset], radius=radius, outline=255, width=int(3 * k))
hl = ImageChops.multiply(hl, vgrad(S, (90, 90, 90), (0, 0, 0)).convert("L"))
canvas.paste(Image.new("RGBA", (S, S), (255, 255, 255, 255)), (0, 0), hl)

# Guitar pick
cx, cy, pw, ph = S / 2, S * 0.505, 520 * k, 560 * k
pick_mask = Image.new("L", (S, S), 0)
ImageDraw.Draw(pick_mask).polygon(pick_points(cx, cy, pw, ph), fill=255)
pick_mask = pick_mask.filter(ImageFilter.GaussianBlur(1.5 * k))
# pick shadow
ps = pick_mask.filter(ImageFilter.GaussianBlur(22 * k)).point(lambda v: int(v * 0.5))
psl = Image.new("RGBA", (S, S), (0, 0, 0, 0)); psl.putalpha(ps)
canvas.alpha_composite(psl, (0, int(18 * k)))
pick_fill = vgrad(S, (62, 236, 128), (16, 160, 74)).convert("RGBA")

# Equalizer cut-out: five rounded bars
bars = Image.new("L", (S, S), 0)
d = ImageDraw.Draw(bars)
heights = [0.34, 0.62, 0.86, 0.56, 0.30]
bw, gap = 48 * k, 30 * k
total = 5 * bw + 4 * gap
x0 = cx - total / 2
base_h = 300 * k
mid = cy - 40 * k
for i, hf in enumerate(heights):
    h = base_h * hf
    x = x0 + i * (bw + gap)
    d.rounded_rectangle([x, mid - h / 2, x + bw, mid + h / 2], radius=bw / 2, fill=255)
cut = ImageChops.subtract(pick_mask, bars)
canvas.paste(pick_fill, (0, 0), cut)
# glossy top sheen on the pick
sheen = vgrad(S, (255, 255, 255), (0, 0, 0)).convert("L").point(lambda v: int(v * 0.18))
sheen = ImageChops.multiply(sheen, cut)
canvas.paste(Image.new("RGBA", (S, S), (255, 255, 255, 255)), (0, 0), sheen)

out = canvas.resize((1024, 1024), Image.LANCZOS)
out.save(sys.argv[1])
