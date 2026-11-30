#!/usr/bin/env python3
"""Writes colr-nested.ttf, a font whose one colour glyph would paint 255 to
the fifth power times: each of five levels lists 255 layers that paint the
level below (#531). Folio's copy of ttf-parser stops a glyph after 10,000
paints; `cargo test -p folio-pdf --test third_party` sets the glyph in SVG
text and fails if that does not finish.

Run `python3 colr-nested.py` in this directory to write it again. It needs
fontTools (4.55.0 wrote the committed file).

Folio's own work, under Folio's licence (Apache-2.0, `LICENSE` at the
repository root).
"""

from pathlib import Path

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib.tables import otTables as ot

OUT = Path(__file__).resolve().parent / "colr-nested.ttf"
DATE = 3850070400
LEVELS = 5


def square():
    pen = TTGlyphPen(None)
    pen.moveTo((100, 100))
    pen.lineTo((100, 600))
    pen.lineTo((600, 600))
    pen.lineTo((600, 100))
    pen.closePath()
    return pen.glyph()


def main():
    levels = [f"level{i}" for i in range(LEVELS)]
    order = [".notdef", "B", "square"] + levels
    fb = FontBuilder(1000, isTTF=True)
    fb.setupGlyphOrder(order)
    fb.setupCharacterMap({ord("B"): "B"})
    fb.setupGlyf({name: square() for name in order})
    fb.setupHorizontalMetrics({name: (700, 0) for name in order})
    fb.setupHorizontalHeader(ascent=800, descent=-200)
    fb.setupNameTable(
        {
            "familyName": "Folio Nested",
            "styleName": "Regular",
            "uniqueFontIdentifier": "FolioNested-Regular",
            "fullName": "Folio Nested Regular",
            "psName": "FolioNested-Regular",
            "version": "Version 1.000",
        }
    )
    fb.setupOS2(sTypoAscender=800, sTypoDescender=-200, usWinAscent=800, usWinDescent=200, fsType=0)
    fb.setupPost()
    fb.setupHead(unitsPerEm=1000, created=DATE, modified=DATE)
    fb.setupCPAL([[(0.8, 0.1, 0.1, 1.0)]])
    solid = {"Format": ot.PaintFormat.PaintSolid, "PaletteIndex": 0, "Alpha": 1.0}
    glyphs = {
        # The last level paints the square.
        levels[-1]: {"Format": ot.PaintFormat.PaintGlyph, "Glyph": "square", "Paint": solid},
    }
    for i in reversed(range(LEVELS - 1)):
        # 255 layers, each painting the next level through a translation
        # by its own offset, so that no two layers are the same paint.
        glyphs[levels[i]] = {
            "Format": ot.PaintFormat.PaintColrLayers,
            "Layers": [
                {
                    "Format": ot.PaintFormat.PaintTranslate,
                    "dx": k,
                    "dy": 0,
                    "Paint": {"Format": ot.PaintFormat.PaintColrGlyph, "Glyph": levels[i + 1]},
                }
                for k in range(255)
            ],
        }
    glyphs["B"] = {
        "Format": ot.PaintFormat.PaintColrLayers,
        "Layers": [
            {
                "Format": ot.PaintFormat.PaintTranslate,
                "dx": k,
                "dy": 0,
                "Paint": {"Format": ot.PaintFormat.PaintColrGlyph, "Glyph": levels[0]},
            }
            for k in range(255)
        ],
    }
    fb.setupCOLR(glyphs, version=1)
    fb.font.recalcTimestamp = False
    fb.save(str(OUT))
    print(f"wrote {OUT}")


if __name__ == "__main__":
    main()
