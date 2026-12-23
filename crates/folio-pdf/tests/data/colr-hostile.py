#!/usr/bin/env python3
"""Writes colr-hostile.ttf, a font of colour glyphs that no font maker
would draw (#166). Folio's copy of krilla draws each as its outline:

- `A` is 60 outlines, each filled with the next, which skrifa visits twice
  at every level.
- `B` names a colour that its palette does not have.
- `C` is a fill outside every outline.
- `D` fills one outline of 20,000 points 200 times.
- `E` names that outline 200 times and fills nothing.
- `F` has no colours.

Its PostScript name is too long for a PDF, and the place it is cut is inside
a character.

`cargo test -p folio --test it images::` sets each in text.

Run `python3 colr-hostile.py` in this directory to write it again. It needs
fontTools (4.55.0 or later).

Folio's own work, under Folio's licence (Apache-2.0, `LICENSE` at the
repository root).
"""

from pathlib import Path

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib.tables import otTables as ot

OUT = Path(__file__).resolve().parent / "colr-hostile.ttf"
DATE = 3850070400


def outline(teeth=1):
    """A square whose upper edge has as many teeth."""
    pen = TTGlyphPen(None)
    pen.moveTo((600, 100))
    pen.lineTo((100, 100))
    for i in range(teeth):
        pen.lineTo((100 + i % 500, 600 + i % 2))
    pen.lineTo((600, 600))
    pen.closePath()
    return pen.glyph()


def main():
    order = [".notdef", "A", "B", "C", "D", "E", "F", "square", "teeth"]
    fb = FontBuilder(1000, isTTF=True)
    fb.setupGlyphOrder(order)
    fb.setupCharacterMap({ord(c): c for c in "ABCDEF"})
    glyphs = {name: outline() for name in order}
    glyphs["teeth"] = outline(20000)
    fb.setupGlyf(glyphs)
    fb.setupHorizontalMetrics({name: (700, 0) for name in order})
    fb.setupHorizontalHeader(ascent=800, descent=-200)
    fb.setupNameTable(
        {
            "familyName": "Folio Hostile",
            "styleName": "Regular",
            "uniqueFontIdentifier": "FolioHostile-Regular",
            "fullName": "Folio Hostile Regular",
            "psName": "FF" + "\u017c" * 100,
            "version": "Version 1.000",
        }
    )
    fb.setupOS2(sTypoAscender=800, sTypoDescender=-200, usWinAscent=800, usWinDescent=200, fsType=0)
    fb.setupPost()
    fb.setupHead(unitsPerEm=1000, created=DATE, modified=DATE)
    fb.setupCPAL([[(0.8, 0.1, 0.1, 1.0)]])

    def solid(index=0):
        return {"Format": ot.PaintFormat.PaintSolid, "PaletteIndex": index, "Alpha": 1.0}

    def glyph(name, paint):
        return {"Format": ot.PaintFormat.PaintGlyph, "Glyph": name, "Paint": paint}

    nested = solid()
    for _ in range(60):
        nested = glyph("square", nested)
    fills = [
        {"Format": ot.PaintFormat.PaintTranslate, "dx": k, "dy": 0, "Paint": glyph("square", solid())}
        for k in range(200)
    ]
    # A list of no layers: skrifa reads the outline and paints nothing.
    none = {"Format": ot.PaintFormat.PaintColrLayers, "Layers": []}
    empty = [
        {"Format": ot.PaintFormat.PaintTranslate, "dx": k, "dy": 0, "Paint": glyph("teeth", none)}
        for k in range(200)
    ]
    layers = {"Format": ot.PaintFormat.PaintColrLayers, "Layers": fills}
    fb.setupCOLR(
        {
            "A": nested,
            "B": glyph("square", solid(500)),
            "C": solid(),
            "D": glyph("teeth", layers),
            "E": {"Format": ot.PaintFormat.PaintColrLayers, "Layers": empty},
        },
        version=1,
    )
    fb.font.recalcTimestamp = False
    fb.save(str(OUT))
    print(f"wrote {OUT}")


if __name__ == "__main__":
    main()
