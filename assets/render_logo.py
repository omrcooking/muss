"""Render flat geometric Muss brand logo PNGs using 4x supersampling."""

from pathlib import Path
from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
SCALE = 4
SIZE = 512 * SCALE

BG_TILE = (0x15, 0x17, 0x1C, 255)      # Cast-Iron Graphite
BORDER = (0x28, 0x2C, 0x36, 255)       # Steel hairline
ALABASTER = (0xF4, 0xF1, 0xEA, 255)    # Warm Alabaster
VERMILION = (0xE8, 0x45, 0x2C, 255)    # Signal Vermilion
AMBER = (0xF5, 0xA6, 0x23, 255)        # Forge Amber


def scale_pts(pts):
    return [(x * SCALE, y * SCALE) for x, y in pts]


def inset_octagon(margin):
    c = 56
    a = margin
    b = 512 - margin
    return [
        (a + c, a),
        (b - c, a),
        (b, a + c),
        (b, b - c),
        (b - c, b),
        (a + c, b),
        (a, b - c),
        (a, a + c),
    ]


def render_badge():
    img = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    draw = ImageDraw.Draw(img)

    # Outer border octagon & inner cast-iron tile
    draw.polygon(scale_pts(inset_octagon(20)), fill=BORDER)
    draw.polygon(scale_pts(inset_octagon(28)), fill=BG_TILE)

    # Symmetrical architectural M monogram
    m_pts = [
        (92, 148),
        (132, 108),
        (184, 108),
        (256, 212),
        (328, 108),
        (380, 108),
        (420, 148),
        (420, 404),
        (356, 404),
        (356, 218),
        (256, 304),
        (156, 218),
        (156, 404),
        (92, 404),
    ]
    draw.polygon(scale_pts(m_pts), fill=ALABASTER)

    # Overboost upward chevron
    chevron_pts = [
        (194, 404),
        (256, 336),
        (318, 404),
        (282, 404),
        (256, 374),
        (230, 404),
    ]
    draw.polygon(scale_pts(chevron_pts), fill=VERMILION)

    # Forge amber micro-core triangle
    core_pts = [
        (242, 404),
        (256, 388),
        (270, 404),
    ]
    draw.polygon(scale_pts(core_pts), fill=AMBER)

    return img


def main():
    hi = render_badge()

    logo_512 = hi.resize((512, 512), Image.Resampling.LANCZOS)
    out_512 = ROOT / "assets" / "muss-logo.png"
    logo_512.save(out_512)

    icon_128 = hi.resize((128, 128), Image.Resampling.LANCZOS)
    out_128 = ROOT / "vscode-muss" / "images" / "icon.png"
    out_128.parent.mkdir(parents=True, exist_ok=True)
    icon_128.save(out_128)

    print(f"Rendered: {out_512} (512x512)")
    print(f"Rendered: {out_128} (128x128)")


if __name__ == "__main__":
    main()
