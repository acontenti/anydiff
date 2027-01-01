"""Writes anydiff.svg, anydiff.png and anydiff.ico in this folder, and macos/anydiff.icns and
macos/anydiff.png.

Usage: python make_icons.py

Needs resvg on the PATH (cargo install resvg) and Pillow.
Each size of the icon is drawn on its own pixel grid, so the edges stay sharp.
"""

import io
import pathlib
import subprocess

from PIL import Image

HERE = pathlib.Path(__file__).parent
ICO_SIZES = [16, 20, 24, 32, 40, 48, 64, 256]
ICNS_SIZES = [16, 32, 64, 128, 256, 512, 1024]

# Colors of Palette in crates/anydiff-app/src/colors.rs
COLORS = {
    "background_top": "#4b729a",
    "background_bottom": "#385570",
    "column": "#f0f0f0",
    "band": "#e8b33c",
}


def svg(n: int, colors: dict[str, str] = COLORS) -> str:
    margin = round(n * 0.125)
    panel = (n - 3 * margin) // 2
    gap = n - 2 * margin - 2 * panel
    left_start, left_end = margin, margin + panel
    right_start, right_end = left_end + gap, n - margin
    band = round(n * 0.1875)
    left_top, right_top = round(n * 0.25), round(n * 0.5)
    # The curve of the band starts and ends a little inside the columns
    curve_start, curve_end = left_end - n * 0.02, right_start + n * 0.02
    middle = (curve_start + curve_end) / 2

    def f(value: float) -> str:
        return f"{round(value, 2):g}"

    path = (
        f"M{left_start} {left_top} H{f(curve_start)} "
        f"C{f(middle)} {left_top} {f(middle)} {right_top} {f(curve_end)} {right_top} "
        f"H{right_end} V{right_top + band} H{f(curve_end)} "
        f"C{f(middle)} {right_top + band} {f(middle)} {left_top + band} "
        f"{f(curve_start)} {left_top + band} H{left_start} Z"
    )
    column = f'width="{panel}" height="{n - 2 * margin}" rx="{f(n * 0.07)}" fill="{colors["column"]}"'
    return f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {n} {n}" width="{n}" height="{n}">
  <defs>
    <linearGradient id="background" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="{colors['background_top']}"/>
      <stop offset="1" stop-color="{colors['background_bottom']}"/>
    </linearGradient>
  </defs>
  <rect width="{n}" height="{n}" rx="{f(n * 0.22)}" fill="url(#background)"/>
  <rect x="{left_start}" y="{margin}" {column}/>
  <rect x="{right_start}" y="{margin}" {column}/>
  <path d="{path}" fill="{colors['band']}"/>
</svg>
"""


def render(n: int) -> Image.Image:
    result = subprocess.run(
        ["resvg", "-", "-c"], input=svg(n).encode(), capture_output=True, check=True
    )
    return Image.open(io.BytesIO(result.stdout)).convert("RGBA")


def render_macos(n: int) -> Image.Image:
    """The icon on the grid of Apple: a square of 824 pixels in the middle of 1024."""
    inner = 2 * round(n * 412 / 1024)
    image = Image.new("RGBA", (n, n))
    image.paste(render(inner), ((n - inner) // 2, (n - inner) // 2))
    return image


def main() -> None:
    (HERE / "anydiff.svg").write_text(svg(256), encoding="utf-8", newline="\n")
    images = [render(n) for n in ICO_SIZES]
    images[-1].save(HERE / "anydiff.png", optimize=True)
    images[-1].save(
        HERE / "anydiff.ico",
        sizes=[(n, n) for n in ICO_SIZES],
        append_images=images[:-1],
    )
    images = [render_macos(n) for n in ICNS_SIZES]
    images[-1].save(HERE / "macos/anydiff.icns", append_images=images[:-1])
    images[ICNS_SIZES.index(256)].save(HERE / "macos/anydiff.png", optimize=True)


if __name__ == "__main__":
    main()
