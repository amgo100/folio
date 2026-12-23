#!/usr/bin/env python3
"""Writes bitmap-large.ttf, a font of bitmap glyphs (#166):

- `A` has a strike of 8 by 8 pixels, which the PDF writer draws.
- `B` has one of 4,000 by 4,000 pixels in a PNG of 2 KB. Folio's copy of
  krilla draws the glyph's outline instead, since such a strike could
  take gigabytes decoded.
- `C` has one that says 60,000 by 60,000 pixels and holds none, which takes
  gigabytes where it is decoded before its size is looked at.
- The 40 characters from U+4E00 have one of 2,048 by 2,048 pixels each, of
  which the writer draws the first 32 a document sets.

`cargo test -p folio --test it images::` sets them in text.

Run `python3 bitmap-large.py` in this directory to write it again. It needs
fontTools (4.55.0 or later).

Folio's own work, under Folio's licence (Apache-2.0, `LICENSE` at the
repository root).
"""

import struct
import zlib
from pathlib import Path

from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import newTable
from fontTools.ttLib.tables.sbixGlyph import Glyph
from fontTools.ttLib.tables.sbixStrike import Strike

OUT = Path(__file__).resolve().parent / "bitmap-large.ttf"
DATE = 3850070400


def square():
    pen = TTGlyphPen(None)
    pen.moveTo((100, 100))
    pen.lineTo((100, 600))
    pen.lineTo((600, 600))
    pen.lineTo((600, 100))
    pen.closePath()
    return pen.glyph()


def png(side, name=""):
    """A black square of one bit a pixel. The name makes its bytes its own."""

    def chunk(kind, data):
        crc = zlib.crc32(kind + data)
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", crc)

    rows = (b"\0" + b"\0" * ((side + 7) // 8)) * (side if side < 60000 else 0)
    header = struct.pack(">IIBBBBB", side, side, 1, 0, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"tEXt", b"Title\0" + name.encode())
        + chunk(b"IDAT", zlib.compress(rows, 9))
        + chunk(b"IEND", b"")
    )


def main():
    many = {0x4E00 + k: f"many{k}" for k in range(40)}
    order = [".notdef", "A", "B", "C", *many.values()]
    fb = FontBuilder(1000, isTTF=True)
    fb.setupGlyphOrder(order)
    fb.setupCharacterMap({**{ord(c): c for c in "ABC"}, **many})
    fb.setupGlyf({name: square() for name in order})
    fb.setupHorizontalMetrics({name: (700, 0) for name in order})
    fb.setupHorizontalHeader(ascent=800, descent=-200)
    fb.setupNameTable(
        {
            "familyName": "Folio Bitmap",
            "styleName": "Regular",
            "uniqueFontIdentifier": "FolioBitmap-Regular",
            "fullName": "Folio Bitmap Regular",
            "psName": "FolioBitmap-Regular",
            "version": "Version 1.000",
        }
    )
    fb.setupOS2(sTypoAscender=800, sTypoDescender=-200, usWinAscent=800, usWinDescent=200, fsType=0)
    fb.setupPost()
    fb.setupHead(unitsPerEm=1000, created=DATE, modified=DATE)
    strike = Strike(ppem=100, resolution=72)
    images = {".notdef": None, "A": png(8), "B": png(4000), "C": png(60000)}
    images |= {name: png(2048, name) for name in many.values()}
    for name, data in images.items():
        strike.glyphs[name] = Glyph(
            glyphName=name, graphicType="png " if data else None, imageData=data
        )
    sbix = newTable("sbix")
    sbix.version = 1
    sbix.flags = 1
    sbix.strikes = {100: strike}
    fb.font["sbix"] = sbix
    fb.font.recalcTimestamp = False
    fb.save(str(OUT))
    print(f"wrote {OUT}")


if __name__ == "__main__":
    main()
