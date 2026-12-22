"""Word documents that measure where Word sets the text boxes and slices of
rounded blocks (#1727, SPEC §11.2), written with the standard library.

    python tests/office/probe-1727/generate.py <folder>

`boxes-<scheme>.docx`: text boxes with text above and below them
(`wrapTopAndBottom`), each in a paragraph of its own a point high, placed
by one scheme per document. `slices-table.docx` and `slices-body.docx`: one
paragraph of numbered lines, exactly 14pt each, broken across pages, in a
one-cell table and in the body, with bars behind the text anchored in the
middle of the paragraph, one bar for each thing Word can place it from.
Every shape has a colour of its own, by which its place is read from the
exported page.
"""

import sys
import zipfile
from pathlib import Path

EMU = 12700
NS = (
    'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
    'xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" '
    'xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
    'xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" '
    'xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"'
)
count = 0


def shape(name, colour, width, height, text=None, position=None, dist=(0, 0), wrap="wrapNone",
          behind=0):
    """A rectangle, a text box where it has `text`: inline without a
    `position`, else anchored `(from, x, from, y)` in points."""
    global count
    count += 1
    cx, cy = int(width * EMU), int(height * EMU)
    box = ""
    if text is not None:
        box = f"<wps:txbx><w:txbxContent>{paragraph(text)}</w:txbxContent></wps:txbx>"
    fit = "<a:spAutoFit/>" if text is not None else ""
    graphic = (
        f'<wp:docPr id="{count}" name="{name}"/><wp:cNvGraphicFramePr/><a:graphic><a:graphicData '
        'uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp>'
        f'<wps:cNvSpPr{" txBox=" + chr(34) + "1" + chr(34) if box else ""}/><wps:spPr><a:xfrm>'
        f'<a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect">'
        f'<a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="{colour}"/></a:solidFill></wps:spPr>'
        f'{box}<wps:bodyPr lIns="63500" tIns="63500" rIns="63500" bIns="63500">{fit}</wps:bodyPr>'
        "</wps:wsp></a:graphicData></a:graphic>"
    )
    extent = f'<wp:extent cx="{cx}" cy="{cy}"/>'
    if position is None:
        drawing = f'<wp:inline distT="0" distB="0" distL="0" distR="0">{extent}{graphic}</wp:inline>'
    else:
        h, x, v, y = position
        top, bottom = (int(d * EMU) for d in dist)
        drawing = (
            f'<wp:anchor distT="{top}" distB="{bottom}" distL="0" distR="0" simplePos="0" '
            f'relativeHeight="{251658240 + count}" behindDoc="{behind}" locked="0" '
            'layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/>'
            f'<wp:positionH relativeFrom="{h}"><wp:posOffset>{int(x * EMU)}</wp:posOffset>'
            f'</wp:positionH><wp:positionV relativeFrom="{v}"><wp:posOffset>{int(y * EMU)}'
            f'</wp:posOffset></wp:positionV>{extent}<wp:effectExtent l="0" t="0" r="0" b="0"/>'
            f"<wp:{wrap}/>{graphic}</wp:anchor>"
        )
    return (
        '<w:r><mc:AlternateContent><mc:Choice Requires="wps"><w:drawing>'
        f"{drawing}</w:drawing></mc:Choice></mc:AlternateContent></w:r>"
    )


def run(text):
    return f'<w:r><w:t xml:space="preserve">{text}</w:t></w:r>'


def paragraph(text, before=0, after=0):
    return (
        f'<w:p><w:pPr><w:spacing w:before="{before * 20}" w:after="{after * 20}" w:line="280" '
        f'w:lineRule="exact"/></w:pPr>{run(text)}</w:p>'
    )


def low(content, before=0, after=0, exact=True):
    line = 'w:line="20" w:lineRule="exact"' if exact else 'w:line="240" w:lineRule="auto"'
    return (
        f'<w:p><w:pPr><w:spacing w:before="{before * 20}" w:after="{after * 20}" {line}/></w:pPr>'
        f"{content}</w:p>"
    )


def table(content, top=0):
    return (
        '<w:tbl><w:tblPr><w:tblW w:w="6690" w:type="dxa"/><w:tblLayout w:type="fixed"/>'
        f'<w:tblCellMar><w:top w:w="{top}" w:type="dxa"/><w:left w:w="200" w:type="dxa"/>'
        f'<w:bottom w:w="{top}" w:type="dxa"/><w:right w:w="200" w:type="dxa"/></w:tblCellMar>'
        '</w:tblPr><w:tblGrid><w:gridCol w:w="6690"/></w:tblGrid><w:tr><w:tc><w:tcPr>'
        f'<w:tcW w:w="6690" w:type="dxa"/></w:tcPr>{content}</w:tc></w:tr></w:tbl>'
    )


def write(folder, name, body):
    """An A5 document, 42.5pt margins, Word 2013's layout as Folio's."""
    types = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types '
        'xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default '
        'Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
        '<Default Extension="xml" ContentType="application/xml"/><Override PartName='
        '"/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.'
        'wordprocessingml.document.main+xml"/><Override PartName="/word/settings.xml" ContentType='
        '"application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/></Types>'
    )
    rels = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns='
        '"http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" '
        'Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/{}" '
        'Target="{}"/></Relationships>'
    )
    settings = (
        '<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w='
        '"http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:compat><w:compatSetting '
        'w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/>'
        "</w:compat></w:settings>"
    )
    document = (
        f'<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {NS}><w:body>{body}'
        '<w:sectPr><w:pgSz w:w="8391" w:h="11906"/><w:pgMar w:top="850" w:right="850" '
        'w:bottom="850" w:left="850" w:header="300" w:footer="300" w:gutter="0"/></w:sectPr>'
        "</w:body></w:document>"
    )
    with zipfile.ZipFile(folder / name, "w", zipfile.ZIP_DEFLATED) as out:
        out.writestr("[Content_Types].xml", types)
        out.writestr("_rels/.rels", rels.format("officeDocument", "word/document.xml"))
        out.writestr("word/_rels/document.xml.rels", rels.format("settings", "settings.xml"))
        out.writestr("word/document.xml", document)
        out.writestr("word/settings.xml", settings)


def boxes(folder, scheme):
    """Six-point spaces around every box, by `scheme`:
    `para0` and `para6` from the paragraph's top, at it and the space below
    it, the spaces the shape's distances; `space0` and `space6` the same
    with the spaces the paragraph's; `line` from its line; `inline` in it."""

    def box(name, colour, text, tab=None):
        content = ""
        height = 38
        if scheme == "inline":
            content += shape(name, colour, 334, height, text)
        else:
            v = "line" if scheme == "line" else "paragraph"
            y = 6 if scheme in ("para6", "space6") else 0
            dist = (6, 6) if scheme.startswith("para") else (0, 0)
            content += shape(name, colour, 334, height, text, ("margin", 0, v, y), dist,
                             "wrapTopAndBottom")
            if tab:
                content += shape("tab", tab, 80, 12, None, ("margin", 200, v, y + 5))
        if tab and scheme == "inline":
            content += shape("tab", tab, 80, 12, None, ("margin", 200, "paragraph", 5))
        spaces = 0 if scheme.startswith("para") else 6
        return low(content, spaces, spaces, scheme != "inline")

    body = paragraph("Text above A")
    body += box("A", "FF0000", "In box A")
    body += table(paragraph("Table after A"))
    body += box("B", "00FF00", "In box B, two boxes that meet")
    body += box("C", "0000FF", "In box C")
    body += paragraph("Text after C", 0, 0)
    body += box("D", "FFFF00", "In box D, with a tab", tab="FF00FF")
    body += paragraph("Text after D")
    body += "".join(paragraph(f"Filler {n}") for n in range(1, 26))
    body += box("E", "00FFFF", "In box E, which the page has no room for")
    body += paragraph("Text after E")
    write(folder, f"boxes-{scheme}.docx", body)


BARS = [
    ("paragraph", 0, "FF0000"),
    ("line", 0, "00FF00"),
    ("margin", 0, "0000FF"),
    ("page", 0, "FFFF00"),
    ("line", -56, "FF00FF"),
    ("paragraph", -56, "00FFFF"),
    ("topMargin", 0, "FF8000"),
    ("page", 42.5, "8000FF"),
]


def slices(folder, name, in_table):
    """100 numbered lines, 36 a page in the body: bars anchored in the
    lines 45 and 85, and a second paragraph's from its start at line 101,
    reaching up to what goes on from the page before."""

    def bars(shift=0):
        return "".join(
            shape(f"{v} {y}", colour, 10, 28, None, ("column", 100 + 16 * i, v, y + shift), behind=1)
            for i, (v, y, colour) in enumerate(BARS)
        )

    content = ""
    for n in range(1, 101):
        content += (bars() if n in (45, 85) else "") + run(f"line {n}")
        content += "<w:r><w:br/></w:r>" if n < 100 else ""
    line = '<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="280" w:lineRule="exact"/></w:pPr>'
    long = f"{line}{content}</w:p>"
    # Its bar reaches up over the lines carried onto its page, past them.
    tall = shape("over the lines before", "808080", 10, 420, None,
                 ("column", 260, "paragraph", -400), behind=1)
    second = f"{line}{tall}{run('second paragraph')}</w:p>"
    body = long + second
    write(folder, name, paragraph("Text above") + (table(body, 200) if in_table else body)
          + paragraph("Text below"))


def main():
    folder = Path(sys.argv[1])
    folder.mkdir(parents=True, exist_ok=True)
    for scheme in ("para0", "para6", "space0", "space6", "line", "inline"):
        boxes(folder, scheme)
    slices(folder, "slices-table.docx", True)
    slices(folder, "slices-body.docx", False)


main()
