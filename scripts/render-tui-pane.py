#!/usr/bin/env python3
"""Render a tmux ANSI pane capture into a PNG that matches a dark terminal theme."""

import math
import re
import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

FONT_CANDIDATES = (
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    "/usr/share/fonts/truetype/noto/NotoSansMono-Regular.ttf",
)
BOLD_FONT_CANDIDATES = (
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationMono-Bold.ttf",
)
DEFAULT_FG = (205, 214, 244)
DEFAULT_BG = (30, 30, 46)
PALETTE = {
    0: (17, 17, 27),
    1: (243, 139, 168),
    2: (166, 227, 161),
    3: (249, 226, 175),
    4: (137, 180, 250),
    5: (203, 166, 247),
    6: (137, 221, 255),
    7: (205, 214, 244),
    8: (88, 91, 112),
    9: (243, 139, 168),
    10: (166, 227, 161),
    11: (249, 226, 175),
    12: (137, 180, 250),
    13: (203, 166, 247),
    14: (137, 221, 255),
    15: (240, 240, 255),
}
SGR = re.compile(r"\x1b\[([0-9;]*)m")


def first_existing(candidates):
    for candidate in candidates:
        if Path(candidate).is_file():
            return candidate
    raise SystemExit("no monospace font found; tried: " + ", ".join(candidates))


def parse_lines(source):
    lines = []
    for raw in source.splitlines():
        fg, bg, bold = DEFAULT_FG, DEFAULT_BG, False
        cells = []
        position = 0
        while position < len(raw):
            match = SGR.match(raw, position)
            if match:
                params = [int(value) for value in match.group(1).split(";") if value]
                index = 0
                while index < len(params):
                    code = params[index]
                    if code == 0:
                        fg, bg, bold = DEFAULT_FG, DEFAULT_BG, False
                    elif code == 1:
                        bold = True
                    elif code == 22:
                        bold = False
                    elif code == 39:
                        fg = DEFAULT_FG
                    elif code == 49:
                        bg = DEFAULT_BG
                    elif (
                        code in (38, 48)
                        and index + 2 < len(params)
                        and params[index + 1] == 5
                    ):
                        color = PALETTE.get(params[index + 2], DEFAULT_FG)
                        if code == 38:
                            fg = color
                        else:
                            bg = color
                        index += 2
                    elif (
                        code in (38, 48)
                        and index + 4 < len(params)
                        and params[index + 1] == 2
                    ):
                        color = (
                            params[index + 2],
                            params[index + 3],
                            params[index + 4],
                        )
                        if code == 38:
                            fg = color
                        else:
                            bg = color
                        index += 4
                    index += 1
                position = match.end()
                continue
            cells.append((raw[position], fg, bg, bold))
            position += 1
        lines.append(cells)
    return lines


def render(lines, destination, font_size=18):
    regular = ImageFont.truetype(first_existing(FONT_CANDIDATES), font_size)
    bold = ImageFont.truetype(first_existing(BOLD_FONT_CANDIDATES), font_size)
    columns = max((len(line) for line in lines), default=0)
    cell_width = math.ceil(regular.getlength("M")) + 2
    cell_height = font_size + 7
    margin = 12
    image = Image.new(
        "RGB",
        (
            columns * cell_width + margin * 2,
            len(lines) * cell_height + margin * 2,
        ),
        DEFAULT_BG,
    )
    draw = ImageDraw.Draw(image)
    for row, line in enumerate(lines):
        for column, (char, fg, bg, is_bold) in enumerate(line):
            x = margin + column * cell_width
            y = margin + row * cell_height
            draw.rectangle((x, y, x + cell_width, y + cell_height), fill=bg)
            if char != " ":
                draw.text((x, y + 3), char, font=bold if is_bold else regular, fill=fg)
    image.save(destination)
    return image.size


def main():
    if len(sys.argv) != 3:
        raise SystemExit("usage: render-tui-pane.py PANE.ansi OUTPUT.png")
    source = Path(sys.argv[1]).read_text()
    size = render(parse_lines(source), Path(sys.argv[2]))
    print(f"Saved {sys.argv[2]} ({size[0]}x{size[1]})")


if __name__ == "__main__":
    main()
