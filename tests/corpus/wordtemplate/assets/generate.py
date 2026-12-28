#!/usr/bin/env python3
"""Writes `school.dotx` and `pictures.dotx`, the Word templates of the
`wordtemplate` corpus project (SPEC §11.2, `docx-template`, issue #111).

A hand-made template of a made-up school, in the form Word writes one: its
own styles (some named as the project's export names are, in another case
and under other ids), a theme, a bulleted list, Letter pages with a header,
a first-page header with a small picture, and a footer with the page
number. `pictures.dotx` is the same template with a picture for the bullet
of its list and pictures in its theme's fills (issue #1855), which its
numbering and theme parts name. Standard library only; the zip entries are stored, with fixed
timestamps and order, so running the script again gives the same bytes:

    python3 tests/corpus/wordtemplate/assets/generate.py
"""

from __future__ import annotations

import struct
import zipfile
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent

DECL = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
A = "http://schemas.openxmlformats.org/drawingml/2006/main"
WP = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
PIC = "http://schemas.openxmlformats.org/drawingml/2006/picture"
PKG = "http://schemas.openxmlformats.org/package/2006/relationships"
CT = "application/vnd.openxmlformats-officedocument"


def png(width: int, height: int, rgb: tuple[int, int, int]) -> bytes:
    """A plain PNG of one colour, its data stored without compression."""

    def chunk(kind: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(kind + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", crc)

    row = b"\x00" + bytes(rgb) * width
    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", header)
        + chunk(b"IDAT", zlib.compress(row * height, 0))
        + chunk(b"IEND", b"")
    )


def rels(entries: list[tuple[str, str, str]]) -> str:
    body = "".join(
        f'<Relationship Id="{rid}" Type="{kind}" Target="{target}"/>'
        for rid, kind, target in entries
    )
    return f'{DECL}<Relationships xmlns="{PKG}">{body}</Relationships>'


CONTENT_TYPES = (
    f"{DECL}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">"
    '<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
    '<Default Extension="xml" ContentType="application/xml"/>'
    '<Default Extension="png" ContentType="image/png"/>'
    f'<Override PartName="/word/document.xml" ContentType="{CT}.wordprocessingml.template.main+xml"/>'
    f'<Override PartName="/word/styles.xml" ContentType="{CT}.wordprocessingml.styles+xml"/>'
    f'<Override PartName="/word/numbering.xml" ContentType="{CT}.wordprocessingml.numbering+xml"/>'
    f'<Override PartName="/word/theme/theme1.xml" ContentType="{CT}.theme+xml"/>'
    f'<Override PartName="/word/header1.xml" ContentType="{CT}.wordprocessingml.header+xml"/>'
    f'<Override PartName="/word/header2.xml" ContentType="{CT}.wordprocessingml.header+xml"/>'
    f'<Override PartName="/word/footer1.xml" ContentType="{CT}.wordprocessingml.footer+xml"/>'
    "</Types>"
)

DOCUMENT = (
    f'{DECL}<w:document xmlns:w="{W}" xmlns:r="{R}"><w:body>'
    '<w:p><w:pPr><w:pStyle w:val="Titel"/></w:pPr><w:r><w:t>Worksheet title</w:t></w:r></w:p>'
    "<w:p><w:r><w:t>The template's own text, which a document written on it leaves out.</w:t></w:r></w:p>"
    "<w:sectPr>"
    '<w:headerReference w:type="default" r:id="rId10"/>'
    '<w:headerReference w:type="first" r:id="rId11"/>'
    '<w:footerReference w:type="default" r:id="rId12"/>'
    '<w:pgSz w:w="12240" w:h="15840"/>'
    '<w:pgMar w:top="1080" w:right="1080" w:bottom="1080" w:left="1080" w:header="567" w:footer="567" w:gutter="0"/>'
    "<w:titlePg/>"
    "</w:sectPr></w:body></w:document>"
)

DOCUMENT_RELS = rels(
    [
        ("rId1", f"{R}/styles", "styles.xml"),
        ("rId2", f"{R}/numbering", "numbering.xml"),
        ("rId3", f"{R}/theme", "theme/theme1.xml"),
        ("rId10", f"{R}/header", "header1.xml"),
        ("rId11", f"{R}/header", "header2.xml"),
        ("rId12", f"{R}/footer", "footer1.xml"),
    ]
)


def style(kind: str, sid: str, name: str, body: str, default: bool = False) -> str:
    flag = ' w:default="1"' if default else ""
    return f'<w:style w:type="{kind}"{flag} w:styleId="{sid}"><w:name w:val="{name}"/>{body}</w:style>'


STYLES = (
    f'{DECL}<w:styles xmlns:w="{W}">'
    "<w:docDefaults><w:rPrDefault><w:rPr>"
    '<w:rFonts w:asciiTheme="minorHAnsi" w:hAnsiTheme="minorHAnsi" w:eastAsiaTheme="minorEastAsia" w:cstheme="minorBidi"/>'
    '<w:sz w:val="22"/><w:szCs w:val="22"/><w:lang w:val="en-US" w:eastAsia="en-US" w:bidi="ar-SA"/>'
    "</w:rPr></w:rPrDefault>"
    '<w:pPrDefault><w:pPr><w:spacing w:after="120" w:line="264" w:lineRule="auto"/></w:pPr></w:pPrDefault>'
    "</w:docDefaults>"
    + style("paragraph", "Normal", "Normal", "<w:qFormat/>", default=True)
    + style(
        "character",
        "DefaultParagraphFont",
        "Default Paragraph Font",
        '<w:uiPriority w:val="1"/><w:semiHidden/><w:unhideWhenUsed/>',
        default=True,
    )
    + style(
        "table",
        "TableNormal",
        "Normal Table",
        '<w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/>'
        '<w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/>'
        '<w:bottom w:w="0" w:type="dxa"/><w:right w:w="108" w:type="dxa"/></w:tblCellMar></w:tblPr>',
        default=True,
    )
    + style(
        "paragraph",
        "Kop1",
        "heading 1",
        '<w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/>'
        '<w:pPr><w:keepNext/><w:spacing w:before="360" w:after="120"/><w:outlineLvl w:val="0"/></w:pPr>'
        '<w:rPr><w:rFonts w:asciiTheme="majorHAnsi" w:hAnsiTheme="majorHAnsi"/><w:b/><w:color w:val="1F3864"/>'
        '<w:sz w:val="32"/><w:szCs w:val="32"/></w:rPr>',
    )
    + style(
        "paragraph",
        "Titel",
        "Title",
        '<w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/>'
        '<w:pPr><w:spacing w:after="240"/></w:pPr>'
        '<w:rPr><w:rFonts w:asciiTheme="majorHAnsi" w:hAnsiTheme="majorHAnsi"/><w:color w:val="1F3864"/>'
        '<w:sz w:val="48"/><w:szCs w:val="48"/></w:rPr>',
    )
    + style(
        "paragraph",
        "SchoolQuestion",
        "question",
        '<w:basedOn w:val="Normal"/><w:qFormat/>'
        '<w:pPr><w:pBdr><w:left w:val="single" w:sz="12" w:space="6" w:color="1F3864"/></w:pBdr>'
        '<w:spacing w:before="120" w:after="120"/><w:ind w:left="170"/></w:pPr>',
    )
    + style(
        "character",
        "SchoolTerm",
        "KEY TERM",
        '<w:basedOn w:val="DefaultParagraphFont"/><w:qFormat/>'
        '<w:rPr><w:b/><w:color w:val="C00000"/></w:rPr>',
    )
    + style(
        "paragraph",
        "ListBullet",
        "List Bullet",
        '<w:basedOn w:val="Normal"/><w:qFormat/><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr>',
    )
    + style(
        "paragraph",
        "Header",
        "header",
        '<w:basedOn w:val="Normal"/><w:pPr><w:tabs><w:tab w:val="center" w:pos="5040"/>'
        '<w:tab w:val="right" w:pos="10080"/></w:tabs><w:spacing w:after="0"/></w:pPr>'
        '<w:rPr><w:color w:val="595959"/><w:sz w:val="18"/></w:rPr>',
    )
    + style(
        "paragraph",
        "Footer",
        "footer",
        '<w:basedOn w:val="Normal"/><w:pPr><w:spacing w:after="0"/><w:jc w:val="center"/></w:pPr>'
        '<w:rPr><w:sz w:val="18"/></w:rPr>',
    )
    + "</w:styles>"
)

NUMBERING = (
    f'{DECL}<w:numbering xmlns:w="{W}">'
    '<w:abstractNum w:abstractNumId="0"><w:multiLevelType w:val="hybridMultilevel"/>'
    '<w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/>'
    '<w:lvlJc w:val="left"/><w:pPr><w:ind w:left="360" w:hanging="360"/></w:pPr></w:lvl>'
    "</w:abstractNum>"
    '<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>'
    "</w:numbering>"
)

COLORS = [
    ("dk1", "000000"),
    ("lt1", "FFFFFF"),
    ("dk2", "1F3864"),
    ("lt2", "E7E6E6"),
    ("accent1", "2E75B6"),
    ("accent2", "C00000"),
    ("accent3", "548235"),
    ("accent4", "BF9000"),
    ("accent5", "7030A0"),
    ("accent6", "ED7D31"),
    ("hlink", "0563C1"),
    ("folHlink", "954F72"),
]

FILL = '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
THEME = (
    f'{DECL}<a:theme xmlns:a="{A}" name="Example School">'
    '<a:themeElements><a:clrScheme name="Example School">'
    + "".join(f'<a:{n}><a:srgbClr val="{v}"/></a:{n}>' for n, v in COLORS)
    + '</a:clrScheme><a:fontScheme name="Example School">'
    '<a:majorFont><a:latin typeface="Georgia"/><a:ea typeface=""/><a:cs typeface=""/></a:majorFont>'
    '<a:minorFont><a:latin typeface="Arial"/><a:ea typeface=""/><a:cs typeface=""/></a:minorFont>'
    '</a:fontScheme><a:fmtScheme name="Example School">'
    f"<a:fillStyleLst>{FILL * 3}</a:fillStyleLst><a:lnStyleLst>"
    + "".join(f'<a:ln w="{w}">{FILL}</a:ln>' for w in (6350, 12700, 19050))
    + "</a:lnStyleLst><a:effectStyleLst>"
    + "<a:effectStyle><a:effectLst/></a:effectStyle>" * 3
    + f"</a:effectStyleLst><a:bgFillStyleLst>{FILL * 3}</a:bgFillStyleLst>"
    "</a:fmtScheme></a:themeElements></a:theme>"
)


def header(body: str) -> str:
    return (
        f'{DECL}<w:hdr xmlns:w="{W}" xmlns:r="{R}" xmlns:wp="{WP}" xmlns:a="{A}" xmlns:pic="{PIC}">'
        f"{body}</w:hdr>"
    )


HEADER = header(
    '<w:p><w:pPr><w:pStyle w:val="Header"/></w:pPr>'
    "<w:r><w:t>Example School</w:t></w:r><w:r><w:tab/></w:r><w:r><w:tab/></w:r>"
    "<w:r><w:t>Physics department</w:t></w:r></w:p>"
)

# A small square, as a school's crest would stand, beside its name.
EMU = 360000
LOGO = (
    '<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0">'
    f'<wp:extent cx="{EMU}" cy="{EMU}"/><wp:effectExtent l="0" t="0" r="0" b="0"/>'
    '<wp:docPr id="1" name="Crest" descr="The school crest"/>'
    '<wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect="1"/></wp:cNvGraphicFramePr>'
    f'<a:graphic><a:graphicData uri="{PIC}"><pic:pic>'
    '<pic:nvPicPr><pic:cNvPr id="1" name="Crest"/><pic:cNvPicPr/></pic:nvPicPr>'
    '<pic:blipFill><a:blip r:embed="rId1"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>'
    f'<pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{EMU}" cy="{EMU}"/></a:xfrm>'
    '<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr>'
    "</pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"
)

FIRST_HEADER = header(
    '<w:p><w:pPr><w:pStyle w:val="Header"/></w:pPr>'
    f'{LOGO}<w:r><w:t xml:space="preserve"> Example School</w:t></w:r></w:p>'
)

FOOTER = (
    f'{DECL}<w:ftr xmlns:w="{W}" xmlns:r="{R}">'
    '<w:p><w:pPr><w:pStyle w:val="Footer"/></w:pPr>'
    '<w:r><w:t xml:space="preserve">Page </w:t></w:r>'
    '<w:fldSimple w:instr=" PAGE "><w:r><w:t>1</w:t></w:r></w:fldSimple></w:p>'
    "</w:ftr>"
)

PARTS: dict[str, str | bytes] = {
    "[Content_Types].xml": CONTENT_TYPES,
    "_rels/.rels": rels([("rId1", f"{R}/officeDocument", "word/document.xml")]),
    "word/document.xml": DOCUMENT,
    "word/_rels/document.xml.rels": DOCUMENT_RELS,
    "word/styles.xml": STYLES,
    "word/numbering.xml": NUMBERING,
    "word/theme/theme1.xml": THEME,
    "word/header1.xml": HEADER,
    "word/header2.xml": FIRST_HEADER,
    "word/_rels/header2.xml.rels": rels([("rId1", f"{R}/image", "media/crest.png")]),
    "word/footer1.xml": FOOTER,
    "word/media/crest.png": png(8, 8, (0x1F, 0x38, 0x64)),
}

VML = "urn:schemas-microsoft-com:vml"
OFFICE = "urn:schemas-microsoft-com:office:office"
# Two picture bullets, as Word writes one, in VML, and as a drawing, which
# the schema allows too. The list's first level shows the first and its
# second level the other.
BULLETS = (
    '<w:numPicBullet w:numPicBulletId="0"><w:pict>'
    '<v:shape id="_x0000_i1025" style="width:9pt;height:9pt" o:bullet="t">'
    '<v:imagedata r:id="rId1" o:title="tick"/></v:shape></w:pict></w:numPicBullet>'
    '<w:numPicBullet w:numPicBulletId="1">'
    + LOGO.removeprefix("<w:r>").removesuffix("</w:r>").replace("rId1", "rId2")
    + "</w:numPicBullet>"
)
PICTURE_NUMBERING = (
    f'{DECL}<w:numbering xmlns:w="{W}" xmlns:r="{R}" xmlns:v="{VML}" xmlns:o="{OFFICE}"'
    f' xmlns:wp="{WP}" xmlns:a="{A}" xmlns:pic="{PIC}">{BULLETS}'
    '<w:abstractNum w:abstractNumId="0"><w:multiLevelType w:val="hybridMultilevel"/>'
    + "".join(
        f'<w:lvl w:ilvl="{level}"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/>'
        f'<w:lvlPicBulletId w:val="{level}"/><w:lvlJc w:val="left"/>'
        f'<w:pPr><w:ind w:left="{360 * (level + 1)}" w:hanging="360"/></w:pPr></w:lvl>'
        for level in (0, 1)
    )
    + "</w:abstractNum>"
    '<w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num>'
    "</w:numbering>"
)
PICTURE_FILL = (
    f'<a:blipFill rotWithShape="1"><a:blip xmlns:r="{R}" r:embed="rId1"/>'
    '<a:tile tx="0" ty="0" sx="100000" sy="100000" flip="none" algn="tl"/></a:blipFill>'
)
PICTURE_THEME = THEME.replace(
    f"<a:bgFillStyleLst>{FILL * 3}", f"<a:bgFillStyleLst>{FILL * 2}{PICTURE_FILL}"
)
PICTURES: dict[str, str | bytes] = {
    **PARTS,
    "word/numbering.xml": PICTURE_NUMBERING,
    # The drawn bullet is the crest, which the first page's header shows.
    "word/_rels/numbering.xml.rels": rels(
        [
            ("rId1", f"{R}/image", "media/tick.png"),
            ("rId2", f"{R}/image", "media/crest.png"),
        ]
    ),
    "word/media/tick.png": png(6, 6, (0x54, 0x82, 0x35)),
    "word/theme/theme1.xml": PICTURE_THEME,
    "word/theme/_rels/theme1.xml.rels": rels(
        [("rId1", f"{R}/image", "../media/paper.png")]
    ),
    "word/media/paper.png": png(4, 4, (0xF5, 0xF1, 0xE6)),
}


def write(file: str, parts: dict[str, str | bytes]) -> None:
    with zipfile.ZipFile(HERE / file, "w", zipfile.ZIP_STORED) as z:
        for name, data in parts.items():
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_STORED
            info.external_attr = 0o644 << 16
            if isinstance(data, str):
                data = data.encode("utf-8")
            z.writestr(info, data)


def main() -> None:
    write("school.dotx", PARTS)
    write("pictures.dotx", PICTURES)


if __name__ == "__main__":
    main()
