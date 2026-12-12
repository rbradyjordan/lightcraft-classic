#!/usr/bin/python3
"""LightCraft Classic: the disk image's window. Writes, beside this file,

  classic-background.tiff   the 660x400 window background at 1x and 2x: one of the launch photographs blurred until
                            only its colours are left (the launch window's backdrop), with a light glass card in
                            the middle that holds the two icons and their labels (Finder draws labels in black on
                            a picture background, so the ground under them must be light) and an arrow between
  classic-layout.DS_Store   Finder's view: no toolbar or sidebar, 128-point icons, the app at (190, 186) and the
                            Applications link at (470, 186), both centred on the card, and the background

`classic.sh` copies both into the image. Needs Pillow and numpy, `tiffutil` (macOS) and
`pip install ds_store mac_alias` (as `generate.py` here, whose alias and view code this reuses).

usage: classic-dmg.py [photo.jpg]   (default: ../splash/photos/005.jpg)
"""
import math, os, sys
from PIL import Image, ImageDraw, ImageEnhance, ImageFilter
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
W, H = 1320, 800  # 2x of the 660x400 window
photo = sys.argv[1] if len(sys.argv) > 1 else os.path.join(HERE, "../splash/photos/005.jpg")

src = Image.open(photo).convert("RGB")
# cover the window, then blur to colour only
s = max(W / src.width, H / src.height)
src = src.resize((math.ceil(src.width * s), math.ceil(src.height * s)), Image.LANCZOS)
src = src.crop(((src.width - W) // 2, (src.height - H) // 2, (src.width - W) // 2 + W, (src.height - H) // 2 + H))
small = src.resize((W // 8, H // 8), Image.BOX).filter(ImageFilter.GaussianBlur(13))
back = ImageEnhance.Color(small.resize((W, H), Image.BICUBIC).filter(ImageFilter.GaussianBlur(24))).enhance(1.55)
a = np.asarray(back).astype(np.float32) / 255.0
# to a steady depth, like the launch window: mean luma about 0.24
luma = (a * [0.2126, 0.7152, 0.0722]).sum(-1).mean()
a = np.clip(a * (0.24 / max(luma, 0.02)) ** 0.8, 0, 1)
# a soft fall to the edges and the foot, so the labels read
y, x = np.mgrid[0:H, 0:W].astype(np.float32)
r = np.hypot((x - W / 2) / (W / 2), (y - H * 0.46) / (H / 2))
a *= (1.0 - 0.42 * np.clip(r - 0.35, 0, 1) ** 1.5)[..., None]
a *= (1.0 - 0.30 * np.clip((y - H * 0.70) / (H * 0.30), 0, 1))[..., None]
# fine grain against banding
rng = np.random.default_rng(7)
a = np.clip(a + rng.normal(0, 0.006, a.shape[:2])[..., None], 0, 1)
img = Image.fromarray((a * 255 + 0.5).astype(np.uint8)).convert("RGBA")

# the glass card: a light rounded panel, centred, with a soft shadow and a hairline rim
k = 2
card = (70 * k, 78 * k, 590 * k, 312 * k)
shadow = Image.new("RGBA", (W, H), (0, 0, 0, 0))
ImageDraw.Draw(shadow).rounded_rectangle((card[0], card[1] + 10 * k, card[2], card[3] + 14 * k), 30 * k, fill=(0, 0, 0, 120))
img.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(18 * k)))
# (the backdrop shows through, lightened: frosted, not flat white)
frost = ImageEnhance.Color(img.convert("RGB").filter(ImageFilter.GaussianBlur(20 * k))).enhance(0.9).convert("RGBA")
frost = Image.blend(frost, Image.new("RGBA", (W, H), (255, 255, 255, 255)), 0.80)
mask = Image.new("L", (W * 2, H * 2), 0)
ImageDraw.Draw(mask).rounded_rectangle(tuple(v * 2 for v in card), 26 * k * 2, fill=255)
mask = mask.resize((W, H), Image.LANCZOS)
img.paste(frost, (0, 0), mask)
rim = Image.new("RGBA", (W * 2, H * 2), (0, 0, 0, 0))
ImageDraw.Draw(rim).rounded_rectangle(tuple(v * 2 for v in card), 26 * k * 2, outline=(255, 255, 255, 200), width=3)
img.alpha_composite(rim.resize((W, H), Image.LANCZOS))

# the arrow between the two icons
over = Image.new("RGBA", (W * 2, H * 2), (0, 0, 0, 0))
d = ImageDraw.Draw(over)
k = 4  # drawn at 4x of a point, then reduced
cx, cy = 330 * k, 186 * k
ink = (40, 44, 60, 170)
d.line([(cx - 26 * k, cy), (cx + 24 * k, cy)], fill=ink, width=int(2.4 * k))
d.line([(cx + 13 * k, cy - 11 * k), (cx + 25 * k, cy), (cx + 13 * k, cy + 11 * k)], fill=ink, width=int(2.4 * k), joint="curve")
img.alpha_composite(over.resize((W, H), Image.LANCZOS))
img = img.convert("RGB")
import subprocess, tempfile

with tempfile.TemporaryDirectory() as tmp:
    one, two = os.path.join(tmp, "background.png"), os.path.join(tmp, "background@2x.png")
    img.save(two, dpi=(144, 144))
    img.resize((W // 2, H // 2), Image.LANCZOS).save(one, dpi=(72, 72))
    subprocess.run(["tiffutil", "-cathidpicheck", one, two, "-out", os.path.join(HERE, "classic-background.tiff")], check=True)

# Finder's view, written as generate.py writes LightCraft's
sys.path.insert(0, HERE)
import generate

generate.VOLUME = "LightCraft Classic"
generate.ICONS = {"LightCraft Classic.app": (190, 186), "Applications": (470, 186)}
generate.write_ds_store(os.path.join(HERE, "classic-layout.DS_Store"))
img.resize((W // 2, H // 2), Image.LANCZOS).save("/private/tmp/claude-501/s/625767711087/scratchpad/dmgbg.png") if os.path.isdir("/private/tmp/claude-501/s/625767711087/scratchpad") else None
print("written", HERE)
