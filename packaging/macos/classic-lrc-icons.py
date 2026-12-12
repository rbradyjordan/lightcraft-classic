#!/usr/bin/python3
"""LightCraft Classic, personal builds: make Lightroom Classic's own control images available to the app.

usage: classic-lrc-icons.py <folder of Lightroom's PNG resources> [<output folder>]

Reads the PNGs under the folder you extracted from your own copy of Lightroom Classic and writes each as a plain
RGBA file (`<name>.lrci`: "LRCI", width, height, scale as little-endian u32, then the pixels) into
~/Library/Application Support/LightCraft Classic/Lightroom Icons, where the Classic shell looks for them
(`crates/ui-egui/src/classic/lrc.rs`). The images are Adobe's: they stay on this Mac and are never part of the
repository or of a packaged app. Without the folder the shell draws its own shapes.

The Develop tool strip (Edit, Crop, Remove, Red Eye, Masking) is not among Lightroom's PNG resources: for those the
shell reads `tool_edit.lrci`, `tool_crop.lrci`, `tool_remove.lrci`, `tool_redeye.lrci` and `tool_masking.lrci` from
the same folder (white glyphs, 96 px for a 24-point square, scale 4), made from images the user supplies.
"""
import os, struct, sys
from PIL import Image

def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    src = sys.argv[1]
    out = sys.argv[2] if len(sys.argv) > 2 else os.path.expanduser("~/Library/Application Support/LightCraft Classic/Lightroom Icons")
    os.makedirs(out, exist_ok=True)
    found = {}
    for root, _, files in os.walk(src):
        for f in sorted(files):
            if not f.lower().endswith(".png"):
                continue
            name, scale = (f[:-7], 2) if f.endswith("@2x.png") else (f[:-4], 1)
            # the 2x image wins over the 1x one of the same name
            if name not in found or scale > found[name][1]:
                found[name] = (os.path.join(root, f), scale)
    n = 0
    for name, (path, scale) in found.items():
        try:
            im = Image.open(path).convert("RGBA")
        except Exception:
            continue
        if im.width > 1024 or im.height > 1024:
            continue
        with open(os.path.join(out, name + ".lrci"), "wb") as o:
            o.write(b"LRCI" + struct.pack("<III", im.width, im.height, scale) + im.tobytes())
        n += 1
    print(f"{n} images written to {out}")

if __name__ == "__main__":
    main()
