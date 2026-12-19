#!/usr/bin/env python3
"""Writes FolioCarets.ttf, a small font whose ligatures carry caret
positions in their GDEF table (OpenType's ligature caret list), for the
caret tests of `tests/it/caret.rs` (SPEC §12.4, #143).

Its ligatures and their carets, in font units of a 1,000-unit em:

- `f_i` (fi), 700 wide, a caret at 500 (an even split would put it at 350);
- `f_f_i` (ffi), 1,100 wide, carets at 400 and 850 (even: 367 and 733);
- `f_l` (fl), 700 wide, a caret by contour point, which Folio does not
  read, so it splits the ligature evenly;
- `alef_lamed_mem`, a right-to-left ligature of three Hebrew letters,
  1,200 wide, carets at 300 and 850: the boundary after alef, read first,
  is the caret at 850, and after lamed the one at 300.

The other glyphs are `f`, `i`, `l`, `o`, `x`, alef, lamed, mem and the
space. Their outlines are rectangles.

Run `python3 caret-font.py` in this directory to write it again. It needs
fontTools (4.69.1 wrote the committed file); the head table's dates are
fixed, so the same fontTools writes the same bytes.

Folio's own work, under Folio's licence (Apache-2.0, `LICENSE` at the
repository root).
"""

from io import StringIO
from pathlib import Path

from fontTools.feaLib.builder import addOpenTypeFeaturesFromString
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.ttGlyphPen import TTGlyphPen

FAMILY = "Folio Carets"
OUT = Path(__file__).resolve().parent / "FolioCarets.ttf"
# 1 January 2026, in seconds since 1904, the epoch of the head table.
DATE = 3850070400

ADVANCES = {
    ".notdef": 500,
    "space": 300,
    "f": 400,
    "i": 300,
    "l": 300,
    "o": 500,
    "x": 500,
    "f_i": 700,
    "f_f_i": 1100,
    "f_l": 700,
    "alef": 500,
    "lamed": 400,
    "mem": 500,
    "alef_lamed_mem": 1200,
}

FEATURES = """
languagesystem DFLT dflt;
languagesystem latn dflt;
languagesystem hebr dflt;

feature liga {
    sub f f i by f_f_i;
    sub f i by f_i;
    sub f l by f_l;
    sub alef lamed mem by alef_lamed_mem;
} liga;

table GDEF {
    GlyphClassDef [space f i l o x alef lamed mem], [f_i f_f_i f_l alef_lamed_mem], , ;
    LigatureCaretByPos f_i 500;
    LigatureCaretByPos f_f_i 400 850;
    LigatureCaretByIndex f_l 3;
    LigatureCaretByPos alef_lamed_mem 300 850;
} GDEF;
"""


def rect(x0, y0, x1, y1):
    pen = TTGlyphPen(None)
    pen.moveTo((x0, y0))
    pen.lineTo((x0, y1))
    pen.lineTo((x1, y1))
    pen.lineTo((x1, y0))
    pen.closePath()
    return pen.glyph()


def main():
    order = list(ADVANCES)
    outlines = {
        name: (TTGlyphPen(None).glyph() if name == "space" else rect(40, 0, ADVANCES[name] - 40, 700))
        for name in order
    }
    fb = FontBuilder(1000, isTTF=True)
    fb.setupGlyphOrder(order)
    fb.setupCharacterMap(
        {
            0x20: "space",
            ord("f"): "f",
            ord("i"): "i",
            ord("l"): "l",
            ord("o"): "o",
            ord("x"): "x",
            0x05D0: "alef",
            0x05DC: "lamed",
            0x05DE: "mem",
        }
    )
    fb.setupGlyf(outlines)
    fb.setupHorizontalMetrics({name: (ADVANCES[name], 40) for name in order})
    fb.setupHorizontalHeader(ascent=800, descent=-200)
    fb.setupNameTable(
        {
            "familyName": FAMILY,
            "styleName": "Regular",
            "uniqueFontIdentifier": "FolioCarets-Regular",
            "fullName": "Folio Carets Regular",
            "psName": "FolioCarets-Regular",
            "version": "Version 1.000",
        }
    )
    fb.setupOS2(sTypoAscender=800, sTypoDescender=-200, usWinAscent=800, usWinDescent=200, fsType=0)
    fb.setupPost()
    fb.setupHead(unitsPerEm=1000, created=DATE, modified=DATE)
    addOpenTypeFeaturesFromString(fb.font, FEATURES)
    fb.font.recalcTimestamp = False
    fb.save(str(OUT))
    print(f"wrote {OUT}")


if __name__ == "__main__":
    main()
