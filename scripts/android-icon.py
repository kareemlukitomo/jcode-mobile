#!/usr/bin/env python3
"""Generate the Android launcher icon resources from the official jcode art.

The art is `ios-res/Icons.xcassets/AppIcon.appiconset/AppIcon.png`, the official
Jcode Mobile app icon, committed by the upstream jcode maintainer. This script
only scales, crops and places that art. It never redraws the mark.

Outputs, relative to `android/app/src/main/res`:

  values/ic_launcher_background.xml   the background colour of the art
  drawable-xxxhdpi/ic_launcher_foreground.png   108dp layer, art at 72dp
  drawable-xxxhdpi/ic_launcher_monochrome.png   108dp layer, alpha from luminance
  mipmap-anydpi-v26/ic_launcher{,_round}.xml    adaptive icon descriptions
  mipmap-{m,h,xh,xxh,xxxh}dpi/ic_launcher{,_round}.png   legacy sizes

Pass --preview PATH to also write a mask comparison sheet.
"""
import argparse
from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parents[1]
ART = ROOT / "ios-res/Icons.xcassets/AppIcon.appiconset/AppIcon.png"
RES = ROOT / "android/app/src/main/res"

# Android keeps the icon itself inside a 66dp safe zone of a 108dp layer and
# shows the centre 72dp. The art already has a 15% margin, so a 72dp art square
# shows the donut at the same share of the icon as the iOS app icon.
CANVAS_DP = 108
ART_DP = 72
VISIBLE_DP = 72
FOREGROUND_PX = CANVAS_DP * 4
ART_PX = ART_DP * 4

DENSITIES = {
    "mdpi": 1.0,
    "hdpi": 1.5,
    "xhdpi": 2.0,
    "xxhdpi": 3.0,
    "xxxhdpi": 4.0,
}
LEGACY_DP = 48

# The monochrome layer is tinted by the launcher, so its shape must be the
# alpha channel. The art is a halftone, so the curve lifts the dark middle of
# the donut enough to keep the ring visible at 48 px.
MONOCHROME_GAMMA = 0.5

ADAPTIVE = """<?xml version="1.0" encoding="utf-8"?>
<adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
    <background android:drawable="@color/ic_launcher_background" />
    <foreground android:drawable="@drawable/ic_launcher_foreground" />
    <monochrome android:drawable="@drawable/ic_launcher_monochrome" />
</adaptive-icon>
"""


def load_art():
    art = Image.open(ART)
    if art.mode != "RGB":
        raise SystemExit("Unexpected art mode: " + art.mode)
    return art


def background_colour(art):
    red, green, blue = art.getpixel((0, 0))
    if abs(red - green) > 2 or abs(green - blue) > 2:
        raise SystemExit("The art corner is not a flat background")
    return (red, green, blue)


def circle_mask(size, supersample=8):
    big = Image.new("L", (size * supersample, size * supersample), 0)
    ImageDraw.Draw(big).ellipse((0, 0, big.width - 1, big.height - 1), fill=255)
    return big.resize((size, size), Image.LANCZOS)


def round_icon(square):
    out = square.convert("RGBA")
    out.putalpha(circle_mask(square.width))
    return out


def foreground_layer(art):
    """Opaque art square on a transparent 108dp canvas."""
    canvas = Image.new("RGBA", (FOREGROUND_PX, FOREGROUND_PX), (0, 0, 0, 0))
    square = art.resize((ART_PX, ART_PX), Image.LANCZOS).convert("RGBA")
    offset = (FOREGROUND_PX - ART_PX) // 2
    canvas.paste(square, (offset, offset))
    return canvas


def monochrome_layer(art):
    """Tintable alpha copy of the same art at the same placement."""
    red, green, blue = background_colour(art)
    # Match the ITU-R 601 luma that PIL uses for the grayscale conversion.
    floor = (0.299 * red + 0.587 * green + 0.114 * blue) / 255.0
    span = 1.0 - floor
    curve = []
    for value in range(256):
        level = min(1.0, max(0.0, (value / 255.0 - floor) / span))
        curve.append(round(255 * level ** MONOCHROME_GAMMA))
    alpha = art.convert("L").point(curve)
    tile = Image.merge("RGBA", (Image.new("L", art.size, 255),) * 3 + (alpha,))
    canvas = Image.new("RGBA", (FOREGROUND_PX, FOREGROUND_PX), (0, 0, 0, 0))
    offset = (FOREGROUND_PX - ART_PX) // 2
    canvas.paste(tile.resize((ART_PX, ART_PX), Image.LANCZOS), (offset, offset))
    return canvas


def visible_area(layer, size):
    """Draw a 108dp layer the way a launcher does and keep the shown 72dp."""
    full = round(size * CANVAS_DP / VISIBLE_DP)
    scaled = layer.resize((full, full), Image.LANCZOS)
    offset = (full - size) // 2
    return scaled.crop((offset, offset, offset + size, offset + size))


def shape_mask(size, shape):
    mask = Image.new("L", (size * 8, size * 8), 0)
    draw = ImageDraw.Draw(mask)
    box = (0, 0, mask.width - 1, mask.height - 1)
    if shape == "circle":
        draw.ellipse(box, fill=255)
    elif shape == "square":
        draw.rectangle(box, fill=255)
    else:  # squircle: a rounded square, as most launchers draw it
        draw.rounded_rectangle(box, radius=int(mask.width * 0.30), fill=255)
    return mask.resize((size, size), Image.LANCZOS)


def masked(layer, background, shape, size):
    """Render an adaptive icon with one launcher mask, at `size` pixels."""
    out = Image.new("RGBA", (size, size), background)
    out.alpha_composite(visible_area(layer, size))
    out.putalpha(shape_mask(size, shape))
    return out


def themed(layer, colour, background, size):
    """Render the themed icon: the monochrome alpha on a wallpaper tint."""
    out = Image.new("RGBA", (size, size), background)
    tint = Image.new("RGBA", (size, size), colour + (255,))
    tint.putalpha(visible_area(layer, size).getchannel("A"))
    out.alpha_composite(tint)
    out.putalpha(shape_mask(size, "circle"))
    return out


def write_preview(path, foreground, monochrome, background, legacy):
    band = 232
    tiles = []
    for shape in ("circle", "squircle", "square"):
        tiles.append(masked(foreground, background, shape, band))
    tiles.append(themed(monochrome, (208, 188, 255), (74, 68, 88), band))
    small = masked(foreground, background, "circle", 48)
    round48 = legacy["mdpi"]["round"].resize((48, 48), Image.LANCZOS)
    square48 = legacy["mdpi"]["square"]
    sheet = Image.new("RGB", (band * len(tiles) + 8 * (len(tiles) + 1), band + 96),
                      (24, 24, 24))
    for index, tile in enumerate(tiles):
        x = 8 + index * (band + 8)
        sheet.paste(tile, (x, 8), tile)
    x = 8
    for tile in (small, round48, square48):
        sheet.paste(tile, (x, band + 24), tile.convert("RGBA"))
        x += 48 + 16
    sheet.save(path)
    return path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--preview", type=Path)
    args = parser.parse_args()

    art = load_art()
    colour = background_colour(art)
    hex_colour = "#%02X%02X%02X" % colour

    values = RES / "values"
    values.mkdir(parents=True, exist_ok=True)
    (values / "ic_launcher_background.xml").write_text(
        '<?xml version="1.0" encoding="utf-8"?>\n'
        "<!-- Background colour of the official jcode app icon art. -->\n"
        "<resources>\n"
        f'    <color name="ic_launcher_background">{hex_colour}</color>\n'
        "</resources>\n",
        encoding="utf-8",
    )

    adaptive = RES / "mipmap-anydpi-v26"
    adaptive.mkdir(parents=True, exist_ok=True)
    (adaptive / "ic_launcher.xml").write_text(ADAPTIVE, encoding="utf-8")
    (adaptive / "ic_launcher_round.xml").write_text(ADAPTIVE, encoding="utf-8")

    drawable = RES / "drawable-xxxhdpi"
    drawable.mkdir(parents=True, exist_ok=True)
    foreground = foreground_layer(art)
    foreground.save(drawable / "ic_launcher_foreground.png", optimize=True)
    monochrome = monochrome_layer(art)
    monochrome.save(drawable / "ic_launcher_monochrome.png", optimize=True)

    legacy = {}
    for name, scale in DENSITIES.items():
        size = round(LEGACY_DP * scale)
        folder = RES / f"mipmap-{name}"
        folder.mkdir(parents=True, exist_ok=True)
        square = art.resize((size, size), Image.LANCZOS)
        square.save(folder / "ic_launcher.png", optimize=True)
        circle = round_icon(square)
        circle.save(folder / "ic_launcher_round.png", optimize=True)
        legacy[name] = {"square": square, "round": circle}

    print(f"art {ART.relative_to(ROOT)} -> {hex_colour} background, "
          f"{FOREGROUND_PX}px layers, legacy {sorted(s.width for s in [legacy['mdpi']['square'], legacy['xxxhdpi']['square']])}")

    if args.preview:
        args.preview.parent.mkdir(parents=True, exist_ok=True)
        print("preview", write_preview(args.preview, foreground, monochrome,
                                       colour + (255,), legacy))


if __name__ == "__main__":
    main()
