#!/usr/bin/env python3
"""Writes ../fonts/FolioColour.ttf, a small COLR v1 font, in which
`assets/label.svg` sets its text (SPEC §11.1, §2.4, #531).

A COLR v1 glyph is drawn by `ttf-parser` and `usvg`, which turn its layers
with sines, cosines and tangents. The font's glyphs rotate and skew their
layers by angles that are not round, around their centres and around the
origin, and fill them with linear and radial gradients and solid colours,
so that a sine or tangent one unit in the last place off shows in the
outlines the PDF writer and the page images draw. The determinism test
compares those with digests recorded on another machine.

It has five glyphs besides `.notdef`: `C`, `O`, `L` and `R` in colour, and
the space. Their outlines are squares, bars and diamonds.

Run `python3 colour-font.py` in this directory to write it again. It needs
fontTools (4.55.0 wrote the committed file); the head table's dates are
fixed, so the same fontTools writes the same bytes.

Folio's own work, under Folio's licence (Apache-2.0, `LICENSE` at the
repository root).
"""

from pathlib import Path

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib.tables import otTables as ot

FAMILY = "Folio Colour"
OUT = Path(__file__).resolve().parent.parent / "fonts" / "FolioColour.ttf"
# 1 January 2026, in seconds since 1904, the epoch of the head table.
DATE = 3850070400


def polygon(points):
    pen = TTGlyphPen(None)
    pen.moveTo(points[0])
    for point in points[1:]:
        pen.lineTo(point)
    pen.closePath()
    return pen.glyph()


def empty():
    return TTGlyphPen(None).glyph()


def rect(x0, y0, x1, y1):
    return polygon([(x0, y0), (x0, y1), (x1, y1), (x1, y0)])


def glyph(name, paint):
    return {"Format": ot.PaintFormat.PaintGlyph, "Glyph": name, "Paint": paint}


def solid(index, alpha=1.0):
    return {"Format": ot.PaintFormat.PaintSolid, "PaletteIndex": index, "Alpha": alpha}


def stops(*entries):
    return {
        "Extend": ot.ExtendMode.PAD,
        "ColorStop": [
            {"StopOffset": offset, "PaletteIndex": index, "Alpha": 1.0}
            for offset, index in entries
        ],
    }


def main():
    outlines = {
        ".notdef": rect(100, 0, 500, 700),
        "space": empty(),
        "square": rect(100, 100, 600, 600),
        "bar": rect(120, 0, 260, 700),
        "foot": rect(120, 0, 560, 140),
        "diamond": polygon([(350, 20), (680, 350), (350, 680), (20, 350)]),
        "C": rect(100, 100, 600, 600),
        "O": polygon([(350, 20), (680, 350), (350, 680), (20, 350)]),
        "L": rect(120, 0, 560, 700),
        "R": rect(100, 0, 600, 700),
    }
    order = [".notdef", "space", "C", "O", "L", "R", "square", "bar", "foot", "diamond"]
    fb = FontBuilder(1000, isTTF=True)
    fb.setupGlyphOrder(order)
    fb.setupCharacterMap({0x20: "space", ord("C"): "C", ord("O"): "O", ord("L"): "L", ord("R"): "R"})
    fb.setupGlyf(outlines)
    fb.setupHorizontalMetrics({name: (700, 0) for name in order})
    fb.setupHorizontalHeader(ascent=800, descent=-200)
    fb.setupNameTable(
        {
            "familyName": FAMILY,
            "styleName": "Regular",
            "uniqueFontIdentifier": "FolioColour-Regular",
            "fullName": "Folio Colour Regular",
            "psName": "FolioColour-Regular",
            "version": "Version 1.000",
        }
    )
    fb.setupOS2(sTypoAscender=800, sTypoDescender=-200, usWinAscent=800, usWinDescent=200, fsType=0)
    fb.setupPost()
    fb.setupHead(unitsPerEm=1000, created=DATE, modified=DATE)
    # Red, blue, gold, green and black.
    fb.setupCPAL(
        [[(0.8, 0.1, 0.1, 1.0), (0.1, 0.2, 0.8, 1.0), (0.9, 0.7, 0.1, 1.0), (0.1, 0.6, 0.3, 1.0), (0, 0, 0, 1.0)]]
    )
    linear = {
        "Format": ot.PaintFormat.PaintLinearGradient,
        "ColorLine": stops((0.0, 0), (1.0, 1)),
        "x0": 100, "y0": 100, "x1": 600, "y1": 600, "x2": 600, "y2": 100,
    }
    radial = {
        "Format": ot.PaintFormat.PaintRadialGradient,
        "ColorLine": stops((0.0, 2), (0.6, 3), (1.0, 1)),
        "x0": 300, "y0": 380, "r0": 20, "x1": 350, "y1": 350, "r1": 330,
    }
    fb.setupCOLR(
        {
            # A square in a linear gradient, turned 23.3° about its centre.
            "C": {
                "Format": ot.PaintFormat.PaintRotateAroundCenter,
                "angle": 23.3,
                "centerX": 350,
                "centerY": 350,
                "Paint": glyph("square", linear),
            },
            # A diamond in a radial gradient, skewed about its centre.
            "O": {
                "Format": ot.PaintFormat.PaintSkewAroundCenter,
                "xSkewAngle": 11.7,
                "ySkewAngle": -7.3,
                "centerX": 350,
                "centerY": 350,
                "Paint": glyph("diamond", radial),
            },
            # A bar and a foot in solid colours, the foot turned about the
            # origin and skewed.
            "L": {
                "Format": ot.PaintFormat.PaintColrLayers,
                "Layers": [
                    glyph("bar", solid(4)),
                    {
                        "Format": ot.PaintFormat.PaintRotate,
                        "angle": 4.9,
                        "Paint": {
                            "Format": ot.PaintFormat.PaintSkew,
                            "xSkewAngle": -13.1,
                            "ySkewAngle": 0.0,
                            "Paint": glyph("foot", solid(0, 0.8)),
                        },
                    },
                ],
            },
            # A square turned by a small angle over a bar.
            "R": {
                "Format": ot.PaintFormat.PaintColrLayers,
                "Layers": [
                    glyph("bar", solid(1)),
                    {
                        "Format": ot.PaintFormat.PaintRotateAroundCenter,
                        "angle": -37.9,
                        "centerX": 400,
                        "centerY": 450,
                        "Paint": glyph("diamond", solid(3, 0.7)),
                    },
                ],
            },
        },
        version=1,
    )
    fb.font.recalcTimestamp = False
    OUT.parent.mkdir(exist_ok=True)
    fb.save(str(OUT))
    print(f"wrote {OUT}")


if __name__ == "__main__":
    main()
