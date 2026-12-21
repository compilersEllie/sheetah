#!/usr/bin/env python3
"""Render Sheetah's brand art from the settled Rising Bars geometry.

Regenerates, from the exact coordinates in docs/branding.md and the canonical
packaging/icons/sheetah.svg master (256-unit tile, 24-unit bars with 12-unit
gaps at x = 44/80/116/152/188, bottoms y=184, baseline rule y=196):

  assets/branding/icon.png  - 1024x1024 flat hero render of the mark (4x)
  site/social-preview.png   - 1200x630 og:image / social header

Run from the repository root:

    python3 scripts/render-brand.py

The bar colours are the settled palette (left to right): #8A7663, #B99B78,
#D8BE96, #ED8F2F, #F07F24, on the full-bleed #17120F tile. Text is typeset
with the first available font of the chain IBM Plex Sans -> Noto Sans ->
DejaVu Sans (IBM Plex Sans is the brand intent per docs/branding.md; the
fallbacks keep the render reproducible on stock runners).
"""

from __future__ import annotations

import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent.parent

# --- Settled brand constants (docs/branding.md) -------------------------------

TILE = (0x17, 0x12, 0x0F)  # dark chocolate-brown full-bleed tile
SAND = (0xD8, 0xBE, 0x96)  # axis rule, tagline
PARCHMENT = (0xEF, 0xE9, 0xDF)  # warm off-white wordmark
MUTED = (0x8A, 0x76, 0x63)  # quiet corner text

# (x, y, w, h, colour) in the 256-unit master; bars bottom out at y=184.
BARS = [
    (44, 152, 24, 32, (0x8A, 0x76, 0x63)),
    (80, 132, 24, 52, (0xB9, 0x9B, 0x78)),
    (116, 106, 24, 78, (0xD8, 0xBE, 0x96)),
    (152, 76, 24, 108, (0xED, 0x8F, 0x2F)),
    (188, 42, 24, 142, (0xF0, 0x7F, 0x24)),
]
BASELINE = (36, 196, 184, 8, SAND)

WORDMARK = "sheetah"
TAGLINE = "A fast, local-first sheet for notes and data."
SITE = "mimir.systems"

FONT_CHAIN = {
    "bold": [
        "/usr/share/fonts/truetype/ibm-plex/IBMPlexSans-Bold.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    ],
    "regular": [
        "/usr/share/fonts/truetype/ibm-plex/IBMPlexSans-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ],
}


def load_font(style: str, size: int) -> ImageFont.FreeTypeFont:
    for path in FONT_CHAIN[style]:
        if Path(path).exists():
            return ImageFont.truetype(path, size)
    sys.exit(f"no usable font found for style {style!r}: tried {FONT_CHAIN[style]}")


def draw_mark(draw: ImageDraw.ImageDraw, scale: int) -> None:
    """Draw the Rising Bars mark at `scale` (master units * scale)."""
    for x, y, w, h, colour in BARS:
        draw.rectangle(
            (x * scale, y * scale, (x + w) * scale - 1, (y + h) * scale - 1),
            fill=colour,
        )
    x, y, w, h, colour = BASELINE
    draw.rectangle(
        (x * scale, y * scale, (x + w) * scale - 1, (y + h) * scale - 1),
        fill=colour,
    )


def blend(base: tuple, over: tuple, amount: float) -> tuple:
    return tuple(round(b + (o - b) * amount) for b, o in zip(base, over))


def render_icon(path: Path) -> None:
    scale = 4  # 256 -> 1024
    image = Image.new("RGB", (256 * scale, 256 * scale), TILE)
    draw_mark(ImageDraw.Draw(image), scale)
    image.save(path)


def render_social(path: Path) -> None:
    W, H = 1200, 630
    image = Image.new("RGB", (W, H), TILE)
    draw = ImageDraw.Draw(image)

    # Faint spreadsheet-cell wash over the whole card: the grid the product
    # lives in, barely there.
    grid = blend(TILE, SAND, 0.05)
    for x in range(0, W, 48):
        draw.line((x, 0, x, H), fill=grid)
    for y in range(0, H, 48):
        draw.line((0, y, W, y), fill=grid)

    # The mark, at exact master coordinates (256px), left-centred.
    mark = Image.new("RGB", (256, 256), TILE)
    draw_mark(ImageDraw.Draw(mark), 1)
    image.paste(mark, (110, (H - 256) // 2))

    # Wordmark and settled tagline, left-aligned beside the mark.
    text_x = 110 + 256 + 80
    draw.text((text_x, 190), WORDMARK, font=load_font("bold", 120), fill=PARCHMENT)
    draw.text((text_x + 4, 350), TAGLINE, font=load_font("regular", 36), fill=SAND)

    # Quiet site pointer, bottom-right.
    draw.text(
        (W - 40, H - 40), SITE, font=load_font("regular", 26), fill=MUTED, anchor="rb"
    )

    image.save(path)


def main() -> None:
    outputs = [
        (ROOT / "assets" / "branding" / "icon.png", render_icon),
        (ROOT / "site" / "social-preview.png", render_social),
    ]
    for path, render in outputs:
        path.parent.mkdir(parents=True, exist_ok=True)
        render(path)
        print(f"rendered {path.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
