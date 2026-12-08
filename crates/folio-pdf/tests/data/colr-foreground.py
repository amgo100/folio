#!/usr/bin/env python3
"""Writes colr-foreground.ttf, a font whose colour glyphs paint in the
text's foreground colour (#730): `F`, a COLR v1 glyph whose square is
filled with the foreground (palette index 0xFFFF), and `V`, a COLR v0 glyph
whose one layer is. `cargo test -p folio-pdf --test it third_party::` sets them
in SVG text of several fills and checks the squares' colours.

Run `python3 colr-foreground.py` in this directory to write it again. It
needs fontTools (4.55.0 wrote the committed file).

Folio's own work, under Folio's licence (Apache-2.0, `LICENSE` at the
repository root).
"""

from pathlib import Path

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib.tables import otTables as ot

OUT = Path(__file__).resolve().parent / "colr-foreground.ttf"
DATE = 3850070400
FOREGROUND = 0xFFFF


def square():
    pen = TTGlyphPen(None)
    pen.moveTo((100, 100))
    pen.lineTo((100, 600))
    pen.lineTo((600, 600))
    pen.lineTo((600, 100))
    pen.closePath()
    return pen.glyph()


def main():
    order = [".notdef", "F", "V", "square"]
    fb = FontBuilder(1000, isTTF=True)
    fb.setupGlyphOrder(order)
    fb.setupCharacterMap({ord("F"): "F", ord("V"): "V"})
    fb.setupGlyf({name: square() for name in order})
    fb.setupHorizontalMetrics({name: (700, 0) for name in order})
    fb.setupHorizontalHeader(ascent=800, descent=-200)
    fb.setupNameTable(
        {
            "familyName": "Folio Foreground",
            "styleName": "Regular",
            "uniqueFontIdentifier": "FolioForeground-Regular",
            "fullName": "Folio Foreground Regular",
            "psName": "FolioForeground-Regular",
            "version": "Version 1.000",
        }
    )
    fb.setupOS2(sTypoAscender=800, sTypoDescender=-200, usWinAscent=800, usWinDescent=200, fsType=0)
    fb.setupPost()
    fb.setupHead(unitsPerEm=1000, created=DATE, modified=DATE)
    # A palette colour no foreground in the test uses.
    fb.setupCPAL([[(0.1, 0.6, 0.3, 1.0)]])
    fb.setupCOLR(
        {
            "F": {
                "Format": ot.PaintFormat.PaintGlyph,
                "Glyph": "square",
                "Paint": {"Format": ot.PaintFormat.PaintSolid, "PaletteIndex": FOREGROUND, "Alpha": 1.0},
            },
            # A list of (glyph, palette index) layers is a v0 glyph.
            "V": [("square", FOREGROUND)],
        },
    )
    fb.font.recalcTimestamp = False
    fb.save(str(OUT))
    print(f"wrote {OUT}")


if __name__ == "__main__":
    main()
