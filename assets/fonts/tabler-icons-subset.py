# /// script
# requires-python = ">=3.11"
# dependencies = ["fonttools==4.60.1"]
# ///
"""Make tabler-icons-subset.ttf: uv run tabler-icons-subset.py FONTS OUT.ttf

FONTS is dist/fonts of @tabler/icons-webfont 3.60.0.
"""

import sys
from pathlib import Path

from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.subset import Options, Subsetter
from fontTools.ttLib import TTFont

# As in crates/benchside/src/window/symbols.rs.
ICONS = [
    0xEBD6, 0xEEA0, 0xEAF9, 0xF163, 0xF22F, 0xEAE2, 0xEB51, 0xEB4F, 0xF1C3,
    0xED30, 0xEA95, 0xEAEA, 0xEAF1, 0xEA5F, 0xEAD9,
    0xEA27, 0xEA54, 0xEA6F, 0xEB55,
]  # fmt: skip
# These fill only half of their square. From the thinner weight, so that their
# lines are as thick as the others once they are larger.
SIZES = [0xEF41, 0xEF43, 0xEF44]
LARGER = 26 / 18

fonts, out = Path(sys.argv[1]), sys.argv[2]
font = TTFont(fonts / "tabler-icons-outline.ttf")
thin = TTFont(fonts / "tabler-icons-300-outline.ttf")
assert font["head"].unitsPerEm == thin["head"].unitsPerEm

middle = (font["hhea"].ascent + font["hhea"].descent) / 2
for code in SIZES:
    name = font.getBestCmap()[code]
    width, _ = font["hmtx"][name]
    pen = TTGlyphPen(None)
    shift = (width / 2 * (1 - LARGER), middle * (1 - LARGER))
    glyph = thin.getGlyphSet()[thin.getBestCmap()[code]]
    glyph.draw(TransformPen(pen, (LARGER, 0, 0, LARGER, *shift)))
    font["glyf"][name] = pen.glyph()

# The font says that every icon starts at 0, which draws it at the left of its
# square.
for name in font.getGlyphOrder():
    glyph = font["glyf"][name]
    if glyph.numberOfContours:
        glyph.recalcBounds(font["glyf"])
        font["hmtx"][name] = (font["hmtx"][name][0], glyph.xMin)

options = Options(layout_features=[], name_IDs=["*"], notdef_outline=True)
subsetter = Subsetter(options)
subsetter.populate(unicodes=ICONS + SIZES)
subsetter.subset(font)
font.save(out)
