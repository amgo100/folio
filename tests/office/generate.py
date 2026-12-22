#!/usr/bin/env python3
"""Writes the hand-made DOCX and PPTX fixtures that test the Office
assumptions of SPEC §16.2 (issue #37).

Standard library only. The zip entries have fixed timestamps and order, so
running the script again gives byte-identical files. Usage:

    python tests/office/generate.py

The files land next to this script, in `docx/` and `pptx/`. What each file
tests, and what was observed, is in `README.md`.
"""

from __future__ import annotations

import dataclasses
import math
import zipfile
from dataclasses import dataclass, replace
from pathlib import Path
from xml.sax.saxutils import escape

HERE = Path(__file__).resolve().parent

# ---------------------------------------------------------------------------
# Packaging


def write_package(path: Path, parts: dict[str, str | bytes]) -> None:
    """Writes an OPC package with fixed timestamps, in the given part order."""
    path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, data in parts.items():
            info = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o644 << 16
            if isinstance(data, str):
                data = data.encode("utf-8")
            z.writestr(info, data)


XML_DECL = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
PKG_RELS = "http://schemas.openxmlformats.org/package/2006/relationships"
DOC_RELS = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"


def rels(entries: list[tuple[str, str, str]]) -> str:
    body = "".join(
        f'<Relationship Id="{rid}" Type="{DOC_RELS}/{kind}" Target="{target}"/>'
        for rid, kind, target in entries
    )
    return f'{XML_DECL}<Relationships xmlns="{PKG_RELS}">{body}</Relationships>'


def content_types(defaults: dict[str, str], overrides: dict[str, str]) -> str:
    d = "".join(f'<Default Extension="{e}" ContentType="{t}"/>' for e, t in defaults.items())
    o = "".join(f'<Override PartName="{p}" ContentType="{t}"/>' for p, t in overrides.items())
    return (
        f"{XML_DECL}<Types xmlns="
        f'"http://schemas.openxmlformats.org/package/2006/content-types">{d}{o}</Types>'
    )


# ---------------------------------------------------------------------------
# DOCX

W_NS = (
    'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
    f'xmlns:r="{DOC_RELS}"'
)
WML = "application/vnd.openxmlformats-officedocument.wordprocessingml"

# A4 with 1-inch margins, in twips.
PAGE_W, PAGE_H, MARGIN = 11906, 16838, 1440

WORDS = (
    "the ball leaves the ground at an angle and follows a parabola until it lands "
    "while its horizontal velocity stays constant and its vertical velocity changes "
    "at a steady rate because the only force acting on it is its weight"
).split()


def filler(seed: int, n: int) -> str:
    """Deterministic filler text of n words."""
    return " ".join(WORDS[(seed * 7 + i) % len(WORDS)] for i in range(n))


def run(text: str, rpr: str = "") -> str:
    rp = f"<w:rPr>{rpr}</w:rPr>" if rpr else ""
    return f'<w:r>{rp}<w:t xml:space="preserve">{escape(text)}</w:t></w:r>'


def field(instr: str, cached: str, rpr: str = "") -> str:
    rp = f"<w:rPr>{rpr}</w:rPr>" if rpr else ""
    return (
        f'<w:r>{rp}<w:fldChar w:fldCharType="begin"/></w:r>'
        f'<w:r>{rp}<w:instrText xml:space="preserve"> {escape(instr)} </w:instrText></w:r>'
        f'<w:r>{rp}<w:fldChar w:fldCharType="separate"/></w:r>'
        f"{run(cached, rpr)}"
        f'<w:r>{rp}<w:fldChar w:fldCharType="end"/></w:r>'
    )


def para(content: str, ppr: str = "") -> str:
    pp = f"<w:pPr>{ppr}</w:pPr>" if ppr else ""
    return f"<w:p>{pp}{content}</w:p>"


def style_ref(style: str) -> str:
    return f'<w:pStyle w:val="{style}"/>'


def sect_pr(
    *,
    kind: str = "continuous",
    cols: int = 1,
    space: int = 340,
    sep: bool = False,
    grid: str = "",
    left: int = MARGIN,
    right: int = MARGIN,
) -> str:
    sep_attr = ' w:sep="1"' if sep else ""
    return (
        "<w:sectPr>"
        f'<w:type w:val="{kind}"/>'
        f'<w:pgSz w:w="{PAGE_W}" w:h="{PAGE_H}"/>'
        f'<w:pgMar w:top="{MARGIN}" w:right="{right}" w:bottom="{MARGIN}" '
        f'w:left="{left}" w:header="709" w:footer="709" w:gutter="0"/>'
        f'<w:cols w:num="{cols}" w:space="{space}"{sep_attr}/>'
        f"{grid}"
        "</w:sectPr>"
    )


def docx_styles(extra: str = "", body_font: str = "Calibri", size: int = 22) -> str:
    return (
        f"{XML_DECL}<w:styles {W_NS}>"
        "<w:docDefaults><w:rPrDefault><w:rPr>"
        f'<w:rFonts w:ascii="{body_font}" w:hAnsi="{body_font}" w:cs="{body_font}" '
        f'w:eastAsia="{body_font}"/>'
        f'<w:sz w:val="{size}"/><w:szCs w:val="{size}"/><w:lang w:val="en-GB"/>'
        "</w:rPr></w:rPrDefault>"
        '<w:pPrDefault><w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/>'
        "</w:pPr></w:pPrDefault></w:docDefaults>"
        '<w:style w:type="paragraph" w:default="1" w:styleId="Normal">'
        '<w:name w:val="Normal"/><w:qFormat/></w:style>'
        '<w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont">'
        '<w:name w:val="Default Paragraph Font"/><w:uiPriority w:val="1"/>'
        "<w:semiHidden/></w:style>"
        '<w:style w:type="paragraph" w:styleId="Title"><w:name w:val="Title"/>'
        '<w:basedOn w:val="Normal"/><w:pPr><w:spacing w:after="120"/></w:pPr>'
        '<w:rPr><w:b/><w:sz w:val="28"/></w:rPr></w:style>'
        f"{extra}</w:styles>"
    )


SETTINGS = (
    f"{XML_DECL}<w:settings {W_NS}>"
    '<w:defaultTabStop w:val="720"/>'
    '<w:characterSpacingControl w:val="doNotCompress"/>'
    "<w:compat>"
    '<w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" '
    'w:val="15"/>'
    "</w:compat></w:settings>"
)


def docx_package(
    path: Path, body: str, styles: str, numbering: str | None = None, namespaces: str = ""
) -> None:
    overrides = {
        "/word/document.xml": f"{WML}.document.main+xml",
        "/word/styles.xml": f"{WML}.styles+xml",
        "/word/settings.xml": f"{WML}.settings+xml",
    }
    doc_rels = [("rId1", "styles", "styles.xml"), ("rId2", "settings", "settings.xml")]
    if numbering is not None:
        overrides["/word/numbering.xml"] = f"{WML}.numbering+xml"
        doc_rels.append(("rId3", "numbering", "numbering.xml"))
    parts: dict[str, str | bytes] = {
        "[Content_Types].xml": content_types(
            {
                "rels": "application/vnd.openxmlformats-package.relationships+xml",
                "xml": "application/xml",
            },
            overrides,
        ),
        "_rels/.rels": rels([("rId1", "officeDocument", "word/document.xml")]),
        "word/_rels/document.xml.rels": rels(doc_rels),
        "word/document.xml": (
            f"{XML_DECL}<w:document {W_NS}{namespaces}><w:body>{body}</w:body></w:document>"
        ),
        "word/styles.xml": styles,
        "word/settings.xml": SETTINGS,
    }
    if numbering is not None:
        parts["word/numbering.xml"] = numbering
    write_package(path, parts)


# --- §13.2: column balancing before a continuous section break -------------


def column_set(tag: str, paragraphs: int, words: int, sect: str, ppr: str = "") -> str:
    """Paragraphs of a column set; the last one carries the set's sectPr."""
    out = []
    for i in range(1, paragraphs + 1):
        text = f"{tag}{i:02d} {filler(i + len(tag[:1]), words + (i * 5) % 11)}"
        out.append(para(run(text), ppr + (sect if i == paragraphs else "")))
    return "".join(out)


def columns_balance() -> None:
    """Five column sets: mid-page (with Word's default widow control, and
    again with it off), across a page break, three columns with a rule, and
    one at the end of the document followed by an empty continuous section.
    Each set is closed by a continuous section break."""
    title = style_ref("Title")
    single_first = sect_pr(kind="nextPage")
    single = sect_pr()
    body = "".join(
        [
            para(run("Column balancing before continuous section breaks (SPEC §13.2)"), title),
            para(run("CASEA Two columns, mid-page, 9 paragraphs. " + filler(1, 30))),
            para(run("Single-column text before the set."), single_first),
            column_set("A", 9, 18, sect_pr(cols=2)),
            para(run("ENDA After set A. " + filler(2, 20))),
            para(run("CASEW Set A again with widow control off."), single),
            column_set("AW", 9, 18, sect_pr(cols=2), '<w:widowControl w:val="0"/>'),
            para(run("ENDAW After set AW.")),
            para(run("CASEB Two columns running across a page break. " + filler(3, 20)), single),
            column_set("B", 40, 40, sect_pr(cols=2)),
            para(run("ENDB After set B. " + filler(4, 20))),
            para(run("CASEC Three columns with a rule, mid-page. " + filler(5, 20)), single),
            column_set("C", 10, 16, sect_pr(cols=3, sep=True)),
            para(run("ENDC After set C. " + filler(6, 20))),
            para(
                run(
                    "CASED Two columns at the end of the document, followed by an "
                    "empty continuous section."
                ),
                single,
            ),
            column_set("D", 7, 18, sect_pr(cols=2)),
            para(""),
            sect_pr(),
        ]
    )
    docx_package(HERE / "docx" / "columns-balance.docx", body, docx_styles())

    # Control: the same set at the end of the document with no section after it.
    body = "".join(
        [
            para(run("Column set at the end of the document, no section after it"), title),
            para(run("CASEE " + filler(1, 30)), sect_pr(kind="nextPage")),
            column_set("E", 7, 18, ""),
            sect_pr(cols=2),
        ]
    )
    docx_package(HERE / "docx" / "columns-end.docx", body, docx_styles())


# --- §7.3: baseline grid ----------------------------------------------------

PITCH = 260  # 13pt in twips


def grid_styles() -> str:
    def pstyle(sid: str, name: str, ppr: str, rpr: str) -> str:
        return (
            f'<w:style w:type="paragraph" w:customStyle="1" w:styleId="{sid}">'
            f'<w:name w:val="{name}"/><w:basedOn w:val="Normal"/>'
            f"<w:pPr>{ppr}</w:pPr><w:rPr>{rpr}</w:rPr></w:style>"
        )

    exact = f'<w:spacing w:before="0" w:after="0" w:line="{PITCH}" w:lineRule="exact"/>'
    auto = '<w:spacing w:before="0" w:after="0" w:line="240" w:lineRule="auto"/>'
    return "".join(
        [
            # Exact line spacing equal to the grid pitch.
            pstyle("Body", "Body", exact, '<w:sz w:val="20"/>'),
            pstyle("BodySmall", "Body Small", exact, '<w:sz w:val="16"/>'),
            pstyle("BodyLarge", "Body Large", exact, '<w:sz w:val="24"/>'),
            # Two grid lines tall in total (2 x 13pt): on the grid.
            pstyle(
                "HeadInt",
                "Heading Integral",
                f'<w:keepNext/><w:spacing w:before="{PITCH}" w:after="0" '
                f'w:line="{PITCH}" w:lineRule="exact"/>',
                '<w:b/><w:sz w:val="28"/>',
            ),
            # 6pt + 17pt = 23pt: not a whole number of grid lines.
            pstyle(
                "HeadOdd",
                "Heading Odd",
                '<w:keepNext/><w:spacing w:before="120" w:after="0" w:line="340" '
                'w:lineRule="exact"/>',
                '<w:b/><w:sz w:val="28"/>',
            ),
            # 6pt + 17pt + 3pt = 26pt: the writer pads the space after so the
            # block is two grid lines, as Folio's grid-snap: block does.
            pstyle(
                "HeadPad",
                "Heading Padded",
                '<w:keepNext/><w:spacing w:before="120" w:after="60" w:line="340" '
                'w:lineRule="exact"/>',
                '<w:b/><w:sz w:val="28"/>',
            ),
            # Auto (single) spacing, relying on Word's grid to snap line heights.
            pstyle("BodyAuto", "Body Auto", auto, '<w:sz w:val="20"/>'),
            pstyle(
                "HeadAuto",
                "Heading Auto",
                '<w:keepNext/><w:spacing w:before="120" w:after="0" w:line="240" '
                'w:lineRule="auto"/>',
                '<w:b/><w:sz w:val="28"/>',
            ),
        ]
    )


def baseline_grid() -> None:
    """Body text with exact 13pt leading on a 13pt document grid, interrupted
    by blocks that are or are not whole grid lines tall; a two-column
    section; a page that starts with a heading (page break before); then the
    same with auto line spacing (Word's grid snapping) and with exact spacing
    and no grid; and last a heading pushed to the top of a page by a natural
    page break."""
    grid = f'<w:docGrid w:type="lines" w:linePitch="{PITCH}"/>'
    no_grid = f'<w:docGrid w:linePitch="{PITCH}"/>'

    def body(tag: str, n: int, style: str = "Body", words: int = 45) -> str:
        return "".join(
            para(run(f"{tag}{i} {filler(i + len(tag), words)}"), style_ref(style))
            for i in range(1, n + 1)
        )

    def head(tag: str, style: str, extra: str = "") -> str:
        return para(run(f"{tag} heading"), style_ref(style) + extra)

    page_break = '<w:pageBreakBefore/>'
    content = "".join(
        [
            # Page 1: exact spacing, grid on.
            body("P1A", 3),
            head("HINT", "HeadInt"),
            body("P1B", 2),
            head("HPAD", "HeadPad"),
            body("P1C", 2),
            para(run("SMALL " + filler(1, 40)), style_ref("BodySmall")),
            para(run("LARGE " + filler(2, 30)), style_ref("BodyLarge")),
            body("P1D", 2),
            head("HODD", "HeadOdd"),
            body("P1E", 2),
            # Page 2 starts with a heading that has space before.
            head("HTOP", "HeadInt", page_break),
            body("P2A", 2),
            para(run("COLS two-column section follows."), style_ref("Body") + sect_pr(grid=grid)),
            body("CL", 6, words=30),
            para(run("COLEND"), style_ref("Body") + sect_pr(cols=2, grid=grid)),
            body("P2B", 2),
            para(run("END1"), style_ref("Body") + sect_pr(grid=grid)),
            # Page 3: auto spacing, grid on.
            para(run("AUTO section: single line spacing, document grid on."),
                 style_ref("BodyAuto")),
            body("P3A", 3, "BodyAuto"),
            head("HAUTO", "HeadAuto"),
            body("P3B", 3, "BodyAuto"),
            para(run("END2"), style_ref("BodyAuto") + sect_pr(kind="nextPage", grid=grid)),
            # Page 4: exact spacing, no grid.
            para(run("NOGRID section: exact line spacing, no document grid."), style_ref("Body")),
            body("P4A", 3),
            head("HPAD4", "HeadPad"),
            body("P4B", 3),
            para(run("END3"), style_ref("Body") + sect_pr(kind="nextPage", grid=no_grid)),
            # Page 5: 52 one-line paragraphs leave 8.9pt, too little for the
            # 26pt heading, so it starts page 6 at a natural page break.
            "".join(para(run(f"line {i}"), style_ref("Body")) for i in range(1, 53)),
            head("HNAT", "HeadInt"),
            body("P6A", 2),
            sect_pr(kind="nextPage", grid=grid),
        ]
    )
    docx_package(HERE / "docx" / "baseline-grid.docx", content, docx_styles(grid_styles()))


# --- §7.1, §7.6: extended blocks and margin notes ---------------------------

# A page with a margin column on the right, in twips: a 2cm left margin, an
# 11cm body, a 0.5cm gap, a 5.5cm margin column and 2cm beyond it.
EB_LEFT, EB_GAP, EB_NOTE = 1134, 284, 3118
EB_RIGHT = EB_GAP + EB_NOTE + 1134
EB_NOTE_X = PAGE_W - EB_RIGHT + EB_GAP
EB_LINE = 280  # exact 14pt lines, in the body and in the notes
EMU_PER_TWIP = 635
DRAWING_NS = (
    ' xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"'
    ' xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"'
    ' xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"'
    ' xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"'
)


def note_box(did: int, tag: str, lines: int, wrap: str) -> str:
    """A margin note as an anchored text box: the margin column's width,
    `lines` exact 14pt lines tall with one line of text each, its top level
    with the top of the paragraph that anchors it. `wrap` is "none" (in
    front of text) or "square" (text on its left only, kept the column's
    gap away)."""
    cx, cy = EB_NOTE * EMU_PER_TWIP, lines * EB_LINE * EMU_PER_TWIP
    if wrap == "square":
        dist_l, wrap_xml, overlap = EB_GAP * EMU_PER_TWIP, '<wp:wrapSquare wrapText="left"/>', 0
    else:
        dist_l, wrap_xml, overlap = 0, "<wp:wrapNone/>", 1
    line_ppr = f'<w:spacing w:after="0" w:line="{EB_LINE}" w:lineRule="exact"/>'
    content = "".join(para(run(f"{tag} note line {k}"), line_ppr) for k in range(1, lines + 1))
    return (
        "<w:r><mc:AlternateContent><mc:Choice Requires=\"wps\"><w:drawing>"
        f'<wp:anchor distT="0" distB="0" distL="{dist_l}" distR="0" simplePos="0" '
        f'relativeHeight="{251658240 + did}" behindDoc="0" locked="0" layoutInCell="1" '
        f'allowOverlap="{overlap}">'
        '<wp:simplePos x="0" y="0"/>'
        f'<wp:positionH relativeFrom="page"><wp:posOffset>{EB_NOTE_X * EMU_PER_TWIP}'
        "</wp:posOffset></wp:positionH>"
        '<wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>'
        f'<wp:extent cx="{cx}" cy="{cy}"/>'
        '<wp:effectExtent l="0" t="0" r="0" b="0"/>'
        f"{wrap_xml}"
        f'<wp:docPr id="{did}" name="{tag}" descr="Margin note {tag}"/>'
        "<wp:cNvGraphicFramePr/>"
        '<a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/'
        'wordprocessingShape"><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr>'
        f'<a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm>'
        '<a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/>'
        '<a:ln w="3175"><a:solidFill><a:srgbClr val="808080"/></a:solidFill></a:ln>'
        "</wps:spPr>"
        f"<wps:txbx><w:txbxContent>{content}</w:txbxContent></wps:txbx>"
        '<wps:bodyPr rot="0" vert="horz" wrap="square" lIns="0" tIns="0" rIns="0" bIns="0" '
        'anchor="t" anchorCtr="0"><a:noAutofit/></wps:bodyPr>'
        "</wps:wsp></a:graphicData></a:graphic></wp:anchor>"
        "</w:drawing></mc:Choice></mc:AlternateContent></w:r>"
    )


def extended_block() -> None:
    """Six pages, one per case, on a page with a margin column on the
    right. Each page has two body paragraphs (P1, P2), then an extended
    block: a continuous section whose right margin ends at the margin
    column's far edge (X1, X2), then a body paragraph again (P4) in a
    continuous section with the body's margins. Margin notes are text boxes
    in the margin column, level with the top of the paragraph that anchors
    them: N1 at P1, clear of the block; N2 at P2, eight lines tall, so that
    it reaches about five lines into the block; N3 at P4, below it. Cases A
    and B set the block in one and two columns with the notes in front of
    the text (wrapNone); AS and BS repeat them with the notes wrapped
    square, text on their left only. AI and AIS set the one-column block
    without a section of its own: its paragraphs stay in a section with
    the body's margins and reach into the margin column by a negative right
    indent."""
    sp = f'<w:spacing w:after="140" w:line="{EB_LINE}" w:lineRule="exact"/>'
    cases = [
        ("A", 1, "none", False, "one column, notes in front of text (wrapNone)"),
        ("AS", 1, "square", False, "one column, notes wrapped square"),
        ("AI", 1, "none", True, "negative right indent, notes in front of text (wrapNone)"),
        ("AIS", 1, "square", True, "negative right indent, notes wrapped square"),
        ("B", 2, "none", False, "two columns, notes in front of text (wrapNone)"),
        ("BS", 2, "square", False, "two columns, notes wrapped square"),
    ]
    body = []
    did = 0
    for i, (tag, cols, wrap, indent, title) in enumerate(cases):

        def note(n: int, lines: int) -> str:
            nonlocal did
            did += 1
            return note_box(did, f"{tag}N{n}", lines, wrap)

        normal = {"left": EB_LEFT, "right": EB_RIGHT}
        wide_right = PAGE_W - EB_NOTE_X - EB_NOTE
        # Without a section of its own, the block reaches into the margin
        # column by its paragraphs' indent.
        wide = {"left": EB_LEFT, "right": wide_right}
        xp = sp + (f'<w:ind w:right="{wide_right - EB_RIGHT}"/>' if indent else "")
        body += [
            para(run(f"CASE{tag} Extended block, {title} (SPEC §7.1, §7.6)"), style_ref("Title")),
            para(note(1, 4) + run(f"{tag}P1 " + filler(i + 1, 70)), sp),
            # With an indent the page is one section, which starts a page;
            # otherwise the body before the block is a section that does,
            # and the block and the body after it continuous sections.
            para(note(2, 8) + run(f"{tag}P2 " + filler(i + 2, 30)),
                 sp + ("" if indent else sect_pr(kind="nextPage", **normal))),
            para(run(f"{tag}X1 " + filler(i + 3, 80)), xp),
            para(run(f"{tag}X2 " + filler(i + 4, 80)),
                 xp + ("" if indent else sect_pr(cols=cols, space=EB_GAP, **wide))),
            para(note(3, 4) + run(f"{tag}P4 " + filler(i + 5, 60)), sp),
        ]
        last = sect_pr(kind="nextPage" if indent else "continuous", **normal)
        if i + 1 < len(cases):
            body.append(para(run(f"END{tag}"), sp + last))
        else:
            body += [para(run(f"END{tag}"), sp), last]
    docx_package(HERE / "docx" / "extended-block.docx", "".join(body), docx_styles(),
                 namespaces=DRAWING_NS)


# --- §11.2: gapped numbering ------------------------------------------------


def lvl(ilvl: int, fmt: str, text: str, indent: int, pstyle: str = "") -> str:
    ps = f'<w:pStyle w:val="{pstyle}"/>' if pstyle else ""
    return (
        f'<w:lvl w:ilvl="{ilvl}"><w:start w:val="1"/><w:numFmt w:val="{fmt}"/>{ps}'
        f'<w:lvlText w:val="{text}"/><w:lvlJc w:val="left"/>'
        f'<w:pPr><w:ind w:left="{indent}" w:hanging="425"/></w:pPr></w:lvl>'
    )


def question_abstract(aid: int, name: str) -> str:
    return (
        f'<w:abstractNum w:abstractNumId="{aid}"><w:multiLevelType w:val="multilevel"/>'
        f'<w:name w:val="{name}"/>'
        + lvl(0, "decimal", "%1.", 425)
        + lvl(1, "lowerLetter", "(%2)", 850)
        + lvl(2, "lowerRoman", "(%3)", 1275)
        + "</w:abstractNum>"
    )


def num(nid: int, aid: int, starts: dict[int, int] | None = None) -> str:
    ov = "".join(
        f'<w:lvlOverride w:ilvl="{i}"><w:startOverride w:val="{v}"/></w:lvlOverride>'
        for i, v in (starts or {}).items()
    )
    return f'<w:num w:numId="{nid}"><w:abstractNumId w:val="{aid}"/>{ov}</w:num>'


def numbering_gaps() -> None:
    """An exam whose numbering group leaves gaps (questions and parts that only
    the mark scheme shows), as the DOCX writer of §11.2 would export it:
    a new list instance with start overrides at each gap, chapter-numbered
    figure captions with `SEQ` resets, and a gapped chapter number.

    Three encodings of a gap are tested side by side:
      list X (abstractNum 0): the new instance overrides only the gapped level;
      list Y (abstractNum 2): the new instance overrides the gapped level and
      every level above it with the values they have at the gap;
      list Z (abstractNum 3): as Y, and a gap in a lower level also ends its
      instance at the next item of a higher level, which starts another
      instance (Question 5 below).
    Each numbered paragraph says which label it expects."""
    numbering = (
        f'{XML_DECL}<w:numbering {W_NS}>'
        + question_abstract(0, "Questions X")
        + (
            '<w:abstractNum w:abstractNumId="1"><w:multiLevelType w:val="multilevel"/>'
            '<w:name w:val="Chapters"/>'
            + lvl(0, "decimal", "%1", 0, "Heading1")
            + "</w:abstractNum>"
        )
        + question_abstract(2, "Questions Y")
        + question_abstract(3, "Questions Z")
        # List X.
        + num(1, 0)
        + num(2, 0, {0: 4})  # Question 3 hidden.
        + num(3, 0, {1: 3})  # Part 4(b) hidden: only level 1 overridden.
        + num(4, 0, {0: 7})  # Question 6 hidden.
        # Chapters.
        + num(10, 1)
        + num(11, 1, {0: 4})  # Chapter 3 hidden.
        # List Y.
        + num(21, 2)
        + num(22, 2, {0: 4})
        + num(23, 2, {0: 4, 1: 3})  # Part 4(b) hidden: level 0 kept at 4.
        + num(24, 2, {0: 7})
        # List Z.
        + num(31, 3)
        + num(32, 3, {0: 4})
        + num(33, 3, {0: 4, 1: 3})
        + num(34, 3, {0: 5})  # Question 5 ends the instance of part 4(c).
        + num(35, 3, {0: 7})
        + "</w:numbering>"
    )
    styles = docx_styles(
        '<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/>'
        '<w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/>'
        '<w:pPr><w:keepNext/><w:numPr><w:numId w:val="10"/></w:numPr>'
        '<w:spacing w:before="240" w:after="120"/><w:outlineLvl w:val="0"/></w:pPr>'
        '<w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style>'
        '<w:style w:type="paragraph" w:customStyle="1" w:styleId="Question">'
        '<w:name w:val="Question"/><w:basedOn w:val="Normal"/>'
        '<w:pPr><w:spacing w:after="60"/></w:pPr></w:style>'
        '<w:style w:type="paragraph" w:styleId="Caption"><w:name w:val="caption"/>'
        '<w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/>'
        '<w:pPr><w:spacing w:after="120"/></w:pPr><w:rPr><w:i/></w:rPr></w:style>'
    )

    def q(numid: int, ilvl: int, expect: str, text: str = "") -> str:
        ppr = (
            style_ref("Question")
            + f'<w:numPr><w:ilvl w:val="{ilvl}"/><w:numId w:val="{numid}"/></w:numPr>'
        )
        return para(run(f"Expected {expect} {text or filler(numid + ilvl, 8)}"), ppr)

    def chapter(title: str, expect: str, numid: int | None = None) -> str:
        ppr = style_ref("Heading1")
        if numid is not None:
            ppr += f'<w:numPr><w:numId w:val="{numid}"/></w:numPr>'
        return para(run(f"{title}, expected {expect}"), ppr)

    def figure(chap: str, n: str, reset: int | None = None) -> str:
        sw = f" \\r {reset}" if reset is not None else ""
        return para(
            run("Figure ")
            + field("STYLEREF 1 \\s", chap)
            + run(".")
            + field(f"SEQ Figure \\* ARABIC{sw} \\s 1", n)
            + run(f" expected {chap}.{n}"),
            style_ref("Caption"),
        )

    def table(n: str, reset: int | None = None) -> str:
        sw = f" \\r {reset}" if reset is not None else ""
        return para(
            run("Table ") + field(f"SEQ Table \\* ARABIC{sw}", n) + run(f" expected {n}"),
            style_ref("Caption"),
        )

    def questions(base: int, split_after_part_gap: bool = False) -> str:
        # base 0 -> list X ids 1..4, base 20 -> list Y ids 21..24,
        # base 30 -> list Z ids 31..35.
        a, b, c = base + 1, base + 2, base + 3
        c2 = base + 4 if split_after_part_gap else c
        d = base + 5 if split_after_part_gap else base + 4
        return "".join(
            [
                q(a, 0, "1."),
                q(a, 1, "(a)"),
                q(a, 1, "(b)"),
                q(a, 0, "2.", "INSERTAFTER " + filler(2, 6)),
                q(a, 1, "(a)"),
                # Question 3 is mark-scheme only.
                q(b, 0, "4."),
                q(b, 1, "(a)"),
                # Part 4(b) is mark-scheme only.
                q(c, 1, "(c)"),
                q(c2, 0, "5."),
                q(c2, 1, "(a)"),
                # Question 6 is mark-scheme only.
                q(d, 0, "7."),
                q(d, 1, "(a)"),
            ]
        )

    body = "".join(
        [
            para(run("Gapped numbering at export (SPEC §11.2)"), style_ref("Title")),
            chapter("Kinematics", "1"),
            para(run("List X: new instances override only the gapped level.")),
            questions(0),
            para(run("List Y: new instances override the gapped level and the levels above.")),
            questions(20),
            para(run("List Z: as Y, and the next question after a part gap starts an instance.")),
            questions(30, split_after_part_gap=True),
            figure("1", "1"),
            figure("1", "2"),
            figure("1", "4", reset=4),  # Figure 1.3 is mark-scheme only.
            table("1"),
            table("3", reset=3),  # Table 2 is mark-scheme only.
            chapter("Dynamics", "2"),
            figure("2", "1"),
            figure("2", "2"),
            table("4"),
            # Chapter 3 is mark-scheme only.
            chapter("Energy", "4", numid=11),
            figure("4", "1"),
            figure("4", "3", reset=3),  # Figure 4.2 is mark-scheme only.
            sect_pr(kind="nextPage"),
        ]
    )
    docx_package(HERE / "docx" / "numbering-gaps.docx", body, styles, numbering)


# ---------------------------------------------------------------------------
# PPTX

P_NS = (
    'xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
    f'xmlns:r="{DOC_RELS}" '
    'xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"'
)
PML = "application/vnd.openxmlformats-officedocument.presentationml"
SLIDE_W, SLIDE_H = 12192000, 6858000  # 16:9
EMU_PER_PT = 12700

THEME = (
    f'{XML_DECL}<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
    'name="Folio test"><a:themeElements>'
    '<a:clrScheme name="Folio test">'
    '<a:dk1><a:srgbClr val="000000"/></a:dk1><a:lt1><a:srgbClr val="FFFFFF"/></a:lt1>'
    '<a:dk2><a:srgbClr val="1F2937"/></a:dk2><a:lt2><a:srgbClr val="E5E7EB"/></a:lt2>'
    '<a:accent1><a:srgbClr val="2563EB"/></a:accent1>'
    '<a:accent2><a:srgbClr val="DC2626"/></a:accent2>'
    '<a:accent3><a:srgbClr val="16A34A"/></a:accent3>'
    '<a:accent4><a:srgbClr val="CA8A04"/></a:accent4>'
    '<a:accent5><a:srgbClr val="9333EA"/></a:accent5>'
    '<a:accent6><a:srgbClr val="0891B2"/></a:accent6>'
    '<a:hlink><a:srgbClr val="2563EB"/></a:hlink>'
    '<a:folHlink><a:srgbClr val="9333EA"/></a:folHlink></a:clrScheme>'
    '<a:fontScheme name="Folio test">'
    '<a:majorFont><a:latin typeface="Calibri"/><a:ea typeface=""/><a:cs typeface=""/></a:majorFont>'
    '<a:minorFont><a:latin typeface="Calibri"/><a:ea typeface=""/><a:cs typeface=""/></a:minorFont>'
    "</a:fontScheme>"
    '<a:fmtScheme name="Folio test"><a:fillStyleLst>'
    '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
    '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
    '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
    "</a:fillStyleLst><a:lnStyleLst>"
    '<a:ln w="6350"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln>'
    '<a:ln w="12700"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln>'
    '<a:ln w="19050"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln>'
    "</a:lnStyleLst><a:effectStyleLst>"
    "<a:effectStyle><a:effectLst/></a:effectStyle>"
    "<a:effectStyle><a:effectLst/></a:effectStyle>"
    "<a:effectStyle><a:effectLst/></a:effectStyle>"
    "</a:effectStyleLst><a:bgFillStyleLst>"
    '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
    '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
    '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
    "</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"
)

EMPTY_TREE = (
    '<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>'
    '<p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/>'
    '<a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>'
)

MASTER = (
    f"{XML_DECL}<p:sldMaster {P_NS}><p:cSld>"
    '<p:bg><p:bgRef idx="1001"><a:schemeClr val="bg1"/></p:bgRef></p:bg>'
    f"<p:spTree>{EMPTY_TREE}</p:spTree></p:cSld>"
    '<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" '
    'accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" '
    'hlink="hlink" folHlink="folHlink"/>'
    '<p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst>'
    "</p:sldMaster>"
)

LAYOUT = (
    f'{XML_DECL}<p:sldLayout {P_NS} type="blank" preserve="1">'
    f'<p:cSld name="Blank"><p:spTree>{EMPTY_TREE}</p:spTree></p:cSld>'
    "<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>"
)


def pptx_package(path: Path, slides: list[tuple[str, list[tuple[str, str, bytes]]]],
                 sections: list[tuple[str, str, list[int]]] | None = None) -> None:
    """slides: (slide XML, [(rId, target name under ppt/media, bytes)]);
    sections: (name, id, the slides it holds, counted from 1), written as
    PowerPoint 2010 writes its section list."""
    overrides = {
        "/ppt/presentation.xml": f"{PML}.presentation.main+xml",
        "/ppt/slideMasters/slideMaster1.xml": f"{PML}.slideMaster+xml",
        "/ppt/slideLayouts/slideLayout1.xml": f"{PML}.slideLayout+xml",
        "/ppt/theme/theme1.xml": "application/vnd.openxmlformats-officedocument.theme+xml",
    }
    for i in range(1, len(slides) + 1):
        overrides[f"/ppt/slides/slide{i}.xml"] = f"{PML}.slide+xml"
    sld_ids = "".join(
        f'<p:sldId id="{255 + i}" r:id="rId{i + 1}"/>' for i in range(1, len(slides) + 1)
    )
    presentation = (
        f'{XML_DECL}<p:presentation {P_NS} saveSubsetFonts="1">'
        '<p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst>'
        f"<p:sldIdLst>{sld_ids}</p:sldIdLst>"
        f'<p:sldSz cx="{SLIDE_W}" cy="{SLIDE_H}"/><p:notesSz cx="6858000" cy="9144000"/>'
        f"{section_list(sections)}</p:presentation>"
    )
    pres_rels = [("rId1", "slideMaster", "slideMasters/slideMaster1.xml")]
    pres_rels += [(f"rId{i + 1}", "slide", f"slides/slide{i}.xml") for i in range(1, len(slides) + 1)]
    pres_rels.append((f"rId{len(slides) + 2}", "theme", "theme/theme1.xml"))
    parts: dict[str, str | bytes] = {
        "[Content_Types].xml": content_types(
            {
                "rels": "application/vnd.openxmlformats-package.relationships+xml",
                "xml": "application/xml",
                "png": "image/png",
            },
            overrides,
        ),
        "_rels/.rels": rels([("rId1", "officeDocument", "ppt/presentation.xml")]),
        "ppt/presentation.xml": presentation,
        "ppt/_rels/presentation.xml.rels": rels(pres_rels),
        "ppt/slideMasters/slideMaster1.xml": MASTER,
        "ppt/slideMasters/_rels/slideMaster1.xml.rels": rels(
            [
                ("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml"),
                ("rId2", "theme", "../theme/theme1.xml"),
            ]
        ),
        "ppt/slideLayouts/slideLayout1.xml": LAYOUT,
        "ppt/slideLayouts/_rels/slideLayout1.xml.rels": rels(
            [("rId1", "slideMaster", "../slideMasters/slideMaster1.xml")]
        ),
        "ppt/theme/theme1.xml": THEME,
    }
    for i, (xml, media) in enumerate(slides, start=1):
        entries = [("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml")]
        for rid, name, data in media:
            entries.append((rid, "image", f"../media/{name}"))
            parts[f"ppt/media/{name}"] = data
        parts[f"ppt/slides/slide{i}.xml"] = xml
        parts[f"ppt/slides/_rels/slide{i}.xml.rels"] = rels(entries)
    write_package(path, parts)


def section_list(sections: list[tuple[str, str, list[int]]] | None) -> str:
    """The presentation's extension list holding its sections, or nothing."""
    if not sections:
        return ""
    items = "".join(
        f'<p14:section name="{name}" id="{sid}"><p14:sldIdLst>'
        + "".join(f'<p14:sldId id="{255 + n}"/>' for n in held)
        + "</p14:sldIdLst></p14:section>"
        for name, sid, held in sections
    )
    return (
        '<p:extLst><p:ext uri="{521415D9-36F7-43E2-AB2F-B90AF26B5E84}">'
        '<p14:sectionLst xmlns:p14="http://schemas.microsoft.com/office/powerpoint/2010/main">'
        f"{items}</p14:sectionLst></p:ext></p:extLst>"
    )


def emu(pt: float) -> int:
    return round(pt * EMU_PER_PT)


def sp(
    spid: int,
    name: str,
    x: float,
    y: float,
    w: float,
    h: float,
    paragraphs: list[str] | None = None,
    *,
    fill: str | None = "E5E7EB",
    line: str | None = "1F2937",
    line_w: float = 1,
    dash: str | None = None,
    geom: str = "rect",
    size: int = 1800,
    blip: str | None = None,
) -> str:
    """A shape at (x, y, w, h) in points with optional text paragraphs."""
    if blip is not None:
        fill_xml = (
            f'<a:blipFill><a:blip r:embed="{blip}"/><a:stretch><a:fillRect/></a:stretch>'
            "</a:blipFill>"
        )
    elif fill is not None:
        fill_xml = f'<a:solidFill><a:srgbClr val="{fill}"/></a:solidFill>'
    else:
        fill_xml = "<a:noFill/>"
    if line is not None:
        d = f'<a:prstDash val="{dash}"/>' if dash else ""
        line_xml = (
            f'<a:ln w="{emu(line_w)}"><a:solidFill><a:srgbClr val="{line}"/></a:solidFill>{d}</a:ln>'
        )
    else:
        line_xml = "<a:ln><a:noFill/></a:ln>"
    paras = paragraphs if paragraphs is not None else [""]
    body = "".join(
        p if p.startswith("<a:p>") else text_p(p, size) for p in paras
    )
    return (
        f'<p:sp><p:nvSpPr><p:cNvPr id="{spid}" name="{escape(name)}"/><p:cNvSpPr/><p:nvPr/>'
        f"</p:nvSpPr><p:spPr>"
        f'<a:xfrm><a:off x="{emu(x)}" y="{emu(y)}"/><a:ext cx="{emu(w)}" cy="{emu(h)}"/></a:xfrm>'
        f'<a:prstGeom prst="{geom}"><a:avLst/></a:prstGeom>{fill_xml}{line_xml}</p:spPr>'
        f'<p:txBody><a:bodyPr wrap="square" lIns="91440" tIns="45720" rIns="91440" '
        f'bIns="45720" rtlCol="0" anchor="ctr"><a:noAutofit/></a:bodyPr><a:lstStyle/>'
        f"{body}</p:txBody></p:sp>"
    )


def pic(spid: int, name: str, x: float, y: float, w: float, h: float, rid: str) -> str:
    """A picture at (x, y, w, h) in points."""
    return (
        f'<p:pic><p:nvPicPr><p:cNvPr id="{spid}" name="{escape(name)}"/>'
        '<p:cNvPicPr><a:picLocks noChangeAspect="1"/></p:cNvPicPr><p:nvPr/></p:nvPicPr>'
        f'<p:blipFill><a:blip r:embed="{rid}"/><a:stretch><a:fillRect/></a:stretch></p:blipFill>'
        f'<p:spPr><a:xfrm><a:off x="{emu(x)}" y="{emu(y)}"/><a:ext cx="{emu(w)}" cy="{emu(h)}"/>'
        '</a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>'
    )


def text_p(text: str, size: int = 1800, algn: str = "ctr") -> str:
    if not text:
        return f'<a:p><a:pPr algn="{algn}"/><a:endParaRPr lang="en-GB" sz="{size}"/></a:p>'
    return (
        f'<a:p><a:pPr algn="{algn}"/><a:r><a:rPr lang="en-GB" sz="{size}" dirty="0">'
        f'<a:solidFill><a:srgbClr val="111111"/></a:solidFill></a:rPr>'
        f"<a:t>{escape(text)}</a:t></a:r></a:p>"
    )


def slide_xml(shapes: str, timing: str = "") -> str:
    return (
        f"{XML_DECL}<p:sld {P_NS}><p:cSld><p:spTree>{EMPTY_TREE}{shapes}"
        f"</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>"
        f"{timing}</p:sld>"
    )


# --- Timing -----------------------------------------------------------------


class Ids:
    def __init__(self) -> None:
        self.n = 2  # 1 is the root, 2 the main sequence

    def __call__(self) -> int:
        self.n += 1
        return self.n


def tgt(spid: int, para_index: int | None) -> str:
    if para_index is None:
        return f'<p:spTgt spid="{spid}"/>'
    return (
        f'<p:spTgt spid="{spid}"><p:txEl><p:pRg st="{para_index}" end="{para_index}"/>'
        "</p:txEl></p:spTgt>"
    )


def bhvr(ids: Ids, target: str, dur: int | str, attrs: list[str] = (), *, extra: str = "",
         ctn_extra: str = "", delay: int | None = None, additive: str = "") -> str:
    st = f'<p:stCondLst><p:cond delay="{delay}"/></p:stCondLst>' if delay is not None else ""
    names = (
        "<p:attrNameLst>" + "".join(f"<p:attrName>{a}</p:attrName>" for a in attrs)
        + "</p:attrNameLst>"
        if attrs
        else ""
    )
    add = f' additive="{additive}"' if additive else ""
    return (
        f'<p:cBhvr{add}{extra}><p:cTn id="{ids()}" dur="{dur}"{ctn_extra}>{st}</p:cTn>'
        f"<p:tgtEl>{target}</p:tgtEl>{names}</p:cBhvr>"
    )


def set_vis(ids: Ids, target: str, value: str, delay: int = 0) -> str:
    return (
        f'<p:set>{bhvr(ids, target, 1, ["style.visibility"], ctn_extra=" fill=\"hold\"", delay=delay)}'
        f'<p:to><p:strVal val="{value}"/></p:to></p:set>'
    )


def anim(ids: Ids, target: str, attr: str, dur: int, frm: str, to: str, additive: str = "") -> str:
    def val(v: str) -> str:
        try:
            float(v)
            return f'<p:fltVal val="{v}"/>'
        except ValueError:
            return f'<p:strVal val="{v}"/>'

    return (
        f'<p:anim calcmode="lin" valueType="num">'
        f'{bhvr(ids, target, dur, [attr], ctn_extra=" fill=\"hold\"", additive=additive)}'
        f'<p:tavLst><p:tav tm="0"><p:val>{val(frm)}</p:val></p:tav>'
        f'<p:tav tm="100000"><p:val>{val(to)}</p:val></p:tav></p:tavLst></p:anim>'
    )


def anim_effect(ids: Ids, target: str, transition: str, filt: str, dur: int) -> str:
    return (
        f'<p:animEffect transition="{transition}" filter="{filt}">'
        f"{bhvr(ids, target, dur)}</p:animEffect>"
    )


def anim_clr(ids: Ids, target: str, attr: str, dur: int, rgb: str, child_style: bool = False) -> str:
    extra = ' override="childStyle"' if child_style else ""
    return (
        f'<p:animClr clrSpc="rgb" dir="cw">'
        f'{bhvr(ids, target, dur, [attr], extra=extra, ctn_extra=" fill=\"hold\"")}'
        f'<p:to><a:srgbClr val="{rgb}"/></p:to></p:animClr>'
    )


def set_str(ids: Ids, target: str, attr: str, dur: int, value: str) -> str:
    return (
        f'<p:set>{bhvr(ids, target, dur, [attr], ctn_extra=" fill=\"hold\"")}'
        f'<p:to><p:strVal val="{value}"/></p:to></p:set>'
    )


# Each effect: (preset class, preset id, subtype, builder(ids, target) -> behaviours XML,
# whether it takes a build group (grpId), extra cTn attributes).
def effect_def(kind: str, dur: int = 500, rgb: str = "DC2626", path: str = ""):
    D = dur
    defs = {
        # Entrances.
        "appear": ("entr", 1, 0, lambda i, t: set_vis(i, t, "visible"), True, ""),
        "fade": ("entr", 10, 0, lambda i, t: set_vis(i, t, "visible")
                 + anim_effect(i, t, "in", "fade", D), True, ""),
        "wipe": ("entr", 22, 8, lambda i, t: set_vis(i, t, "visible")
                 + anim_effect(i, t, "in", "wipe(left)", D), True, ""),
        "fly": ("entr", 2, 4, lambda i, t: set_vis(i, t, "visible")
                + anim(i, t, "ppt_x", D, "#ppt_x", "#ppt_x", "base")
                + anim(i, t, "ppt_y", D, "1+#ppt_h/2", "#ppt_y", "base"), True, ""),
        "zoom": ("entr", 53, 16, lambda i, t: set_vis(i, t, "visible")
                 + anim(i, t, "ppt_w", D, "0", "#ppt_w") + anim(i, t, "ppt_h", D, "0", "#ppt_h")
                 + anim_effect(i, t, "in", "fade", D), True, ""),
        # Exits.
        "appear-out": ("exit", 1, 0, lambda i, t: set_vis(i, t, "hidden"), True, ""),
        "fade-out": ("exit", 10, 0, lambda i, t: anim_effect(i, t, "out", "fade", D)
                     + set_vis(i, t, "hidden", D - 1), True, ""),
        "wipe-out": ("exit", 22, 2, lambda i, t: anim_effect(i, t, "out", "wipe(right)", D)
                     + set_vis(i, t, "hidden", D - 1), True, ""),
        "fly-out": ("exit", 2, 4, lambda i, t: anim(i, t, "ppt_x", D, "#ppt_x", "#ppt_x", "base")
                    + anim(i, t, "ppt_y", D, "#ppt_y", "1+#ppt_h/2", "base")
                    + set_vis(i, t, "hidden", D - 1), True, ""),
        "zoom-out": ("exit", 53, 16, lambda i, t: anim(i, t, "ppt_w", D, "#ppt_w", "0")
                     + anim(i, t, "ppt_h", D, "#ppt_h", "0")
                     + anim_effect(i, t, "out", "fade", D)
                     + set_vis(i, t, "hidden", D - 1), True, ""),
        # Emphasis.
        "fill-colour": ("emph", 1, 2, lambda i, t: anim_clr(i, t, "fillcolor", D, rgb)
                        + set_str(i, t, "fill.type", D, "solid")
                        + set_str(i, t, "fill.on", D, "true"), False, ""),
        "font-colour": ("emph", 3, 2, lambda i, t: anim_clr(i, t, "style.color", D, rgb, True),
                        True, ""),
        "line-colour": ("emph", 7, 2, lambda i, t: anim_clr(i, t, "stroke.color", D, rgb)
                        + set_str(i, t, "stroke.on", D, "true"), False, ""),
        "bold-flash": ("emph", 10, 0, lambda i, t: (
            '<p:anim calcmode="discrete" valueType="str">'
            + bhvr(i, t, D, ["style.fontWeight"], extra=' override="childStyle"',
                   ctn_extra=' fill="hold"')
            + '<p:tavLst><p:tav tm="0"><p:val><p:strVal val="normal"/></p:val></p:tav>'
            '<p:tav tm="50000"><p:val><p:strVal val="bold"/></p:val></p:tav>'
            '<p:tav tm="60000"><p:val><p:strVal val="normal"/></p:val></p:tav>'
            '<p:tav tm="100000"><p:val><p:strVal val="normal"/></p:val></p:tav>'
            "</p:tavLst></p:anim>"), True, ""),
        "bold-reveal": ("emph", 15, 0, lambda i, t: (
            "<p:set>" + bhvr(i, t, "indefinite", ["style.fontWeight"], extra=' override="childStyle"')
            + '<p:to><p:strVal val="bold"/></p:to></p:set>'), True, ""),
        "grow": ("emph", 6, 0, lambda i, t: (
            "<p:animScale>" + bhvr(i, t, D, ctn_extra=' fill="hold"')
            + '<p:by x="150000" y="150000"/></p:animScale>'), True, ""),
        "pulse": ("emph", 26, 0, lambda i, t: (
            '<p:animEffect transition="out" filter="fade">'
            + bhvr(i, t, D, ctn_extra=' tmFilter="0, 0; .2, .5; .8, .5; 1, 0"')
            + "</p:animEffect><p:animScale>"
            + bhvr(i, t, D // 2, ctn_extra=' autoRev="1" fill="hold"')
            + '<p:by x="105000" y="105000"/></p:animScale>'), True, ""),
        # Motion along a path, at uniform speed (no acceleration).
        "path": ("path", 0, 0, lambda i, t: (
            f'<p:animMotion origin="layout" path="{path}" pathEditMode="relative" ptsTypes="">'
            + bhvr(i, t, D, ["ppt_x", "ppt_y"], ctn_extra=' fill="hold"')
            + "</p:animMotion>"), True, ""),
    }
    return defs[kind]


class Effect:
    def __init__(self, kind: str, spid: int, *, para_index: int | None = None,
                 delay: int = 0, **kw) -> None:
        self.kind, self.spid, self.para_index, self.kw = kind, spid, para_index, kw
        # Milliseconds from the start of its stage, as PowerPoint writes an
        # effect's own delay (`TriggerDelayTime`).
        self.delay = delay
        self.cls, self.preset, self.subtype, self.build, self.grouped, _ = effect_def(kind, **kw)

    def xml(self, ids: Ids, node_type: str, grp: dict[tuple[int, str], int]) -> str:
        ctn = ids()
        target = tgt(self.spid, self.para_index)
        grp_attr = ""
        if self.grouped:
            # PowerPoint keeps one effect per build group of a whole shape and
            # drops the others silently, so every effect on a shape gets its
            # own group; effects on paragraphs of one text build share one.
            if self.para_index is None:
                key = (self.spid, f"effect {ctn}")
            else:
                key = (self.spid, "exit" if self.cls == "exit" else "paragraphs")
            grp.setdefault(key, len([k for k in grp if k[0] == self.spid]))
            grp_attr = f' grpId="{grp[key]}"'
        return (
            f'<p:par><p:cTn id="{ctn}" presetID="{self.preset}" presetClass="{self.cls}" '
            f'presetSubtype="{self.subtype}" fill="hold"{grp_attr} nodeType="{node_type}">'
            f'<p:stCondLst><p:cond delay="{self.delay}"/></p:stCondLst>'
            f"<p:childTnLst>{self.build(ids, target)}</p:childTnLst></p:cTn></p:par>"
        )

    def duration(self) -> int:
        return self.kw.get("dur", 500)


def timing(clicks: list[list[list[Effect]]], *, auto_first: bool = False,
           text_shapes: set[int] = frozenset(), build_list: bool = True) -> str:
    """clicks -> stages run one after another -> effects run together.
    With auto_first, the first click group starts with the slide. Without
    build_list, the build list is empty (no `bldP` for any shape)."""
    ids = Ids()
    grp: dict[tuple[int, str], int] = {}
    groups = []
    for ci, stages in enumerate(clicks):
        outer = ids()
        start = '<p:cond delay="indefinite"/>'
        if ci == 0 and auto_first:
            start += '<p:cond evt="onBegin" delay="0"><p:tn val="2"/></p:cond>'
        inner = []
        offset = 0
        for si, effects in enumerate(stages):
            stage_id = ids()
            pars = []
            for ei, e in enumerate(effects):
                if ei > 0:
                    node = "withEffect"
                elif si == 0 and not (ci == 0 and auto_first):
                    node = "clickEffect"
                else:
                    node = "afterEffect"
                pars.append(e.xml(ids, node, grp))
            inner.append(
                f'<p:par><p:cTn id="{stage_id}" fill="hold"><p:stCondLst>'
                f'<p:cond delay="{offset}"/></p:stCondLst><p:childTnLst>{"".join(pars)}'
                "</p:childTnLst></p:cTn></p:par>"
            )
            offset += max(e.delay + e.duration() for e in effects)
        groups.append(
            f'<p:par><p:cTn id="{outer}" fill="hold"><p:stCondLst>{start}</p:stCondLst>'
            f'<p:childTnLst>{"".join(inner)}</p:childTnLst></p:cTn></p:par>'
        )
    bld = []
    for (spid, kind), g in sorted(grp.items(), key=lambda kv: (kv[0][0], kv[1])):
        if not build_list:
            break
        if spid in text_shapes and not kind.startswith("effect"):
            bld.append(f'<p:bldP spid="{spid}" grpId="{g}" build="p"/>')
        else:
            bld.append(f'<p:bldP spid="{spid}" grpId="{g}" animBg="1"/>')
    return (
        '<p:timing><p:tnLst><p:par><p:cTn id="1" dur="indefinite" restart="never" '
        'nodeType="tmRoot"><p:childTnLst><p:seq concurrent="1" nextAc="seek">'
        f'<p:cTn id="2" dur="indefinite" nodeType="mainSeq"><p:childTnLst>{"".join(groups)}'
        "</p:childTnLst></p:cTn>"
        '<p:prevCondLst><p:cond evt="onPrev" delay="0"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond>'
        '</p:prevCondLst><p:nextCondLst><p:cond evt="onNext" delay="0"><p:tgtEl><p:sldTgt/>'
        "</p:tgtEl></p:cond></p:nextCondLst></p:seq></p:childTnLst></p:cTn></p:par></p:tnLst>"
        + (f'<p:bldLst>{"".join(bld)}</p:bldLst>' if bld else "")
        + "</p:timing>"
    )


def caption(spid: int, text: str) -> str:
    return sp(spid, "caption", 30, 10, 900, 40, [text], fill=None, line=None, size=2000)


# --- §10.2 / §10.4: the effect vocabulary -----------------------------------


def effects() -> None:
    slides = []

    # Slide 1: entrances, then exits, one per click.
    names = ["appear", "fade", "wipe", "fly", "zoom"]
    shapes = caption(2, "Entrances, then exits (one per click)")
    clicks = []
    for i, n in enumerate(names):
        spid = 10 + i
        shapes += sp(spid, n, 40 + i * 180, 200, 150, 100, [n])
        clicks.append([[Effect(n, spid)]])
    for i, n in enumerate(names):
        clicks.append([[Effect(f"{n}-out", 10 + i)]])
    slides.append((slide_xml(shapes, timing(clicks)), []))

    # Slide 2: emphasis, one per click.
    names = ["fill-colour", "font-colour", "line-colour", "bold-flash", "bold-reveal",
             "grow", "pulse"]
    shapes = caption(2, "Emphasis (one per click)")
    clicks = []
    for i, n in enumerate(names):
        spid = 10 + i
        shapes += sp(spid, n, 30 + i * 128, 200, 115, 100, [n], line_w=3, size=1400)
        dur = 2000 if n != "pulse" else 500
        clicks.append([[Effect(n, spid, dur=dur)]])
    slides.append((slide_xml(shapes, timing(clicks)), []))

    # Slide 3: paragraph-level effects: build by paragraph, then a colour
    # change and an exit on single paragraphs.
    shapes = caption(2, "Paragraph-level effects")
    items = ["First point", "Second point (turns red)", "Third point (leaves)", "Fourth point"]
    paras = [text_p(t, 2400, "l") for t in items]
    shapes += sp(10, "bullets", 60, 100, 700, 300, paras, fill=None, line=None)
    clicks = [[[Effect("fade", 10, para_index=i)]] for i in range(4)]
    clicks.append([[Effect("font-colour", 10, para_index=1, dur=1000)]])
    clicks.append([[Effect("fade-out", 10, para_index=2)]])
    slides.append((slide_xml(shapes, timing(clicks, text_shapes={10})), []))

    # Slide 4: motion along a custom path.
    shapes = caption(2, "Motion path (uniform speed)")
    shapes += sp(10, "mover", 60, 300, 60, 60, geom="ellipse", fill="DC2626", line=None)
    path = "M 0 0 C 0.2 -0.4 0.4 -0.4 0.6 0 E"
    slides.append((slide_xml(shapes, timing([[[Effect("path", 10, dur=2000, path=path)]]])), []))

    # Slide 5: simultaneous shape swaps for paint changes with no native
    # effect (stroke width, dash): each old copy exits as its new copy enters,
    # three pairs on the same click.
    shapes = caption(2, "Simultaneous shape swaps (stroke width and dash)")
    clicks_stage = []
    for i in range(3):
        x = 80 + i * 280
        shapes += sp(20 + i, f"arrow{i} old", x, 200, 220, 80, geom="rightArrow",
                     fill="FFFFFF", line="1F2937", line_w=1)
        shapes += sp(30 + i, f"arrow{i} new", x, 200, 220, 80, geom="rightArrow",
                     fill="FFFFFF", line="DC2626", line_w=5, dash="dash")
        clicks_stage += [Effect("fade-out", 20 + i, dur=300), Effect("fade", 30 + i, dur=300)]
    # The new copies start hidden: an entrance effect hides its shape until it runs.
    slides.append((slide_xml(shapes, timing([[clicks_stage]])), []))

    # Slide 6: the same swap between two pictures, since graphics reach PPTX
    # as pictures (SPEC §9.4).
    shapes = caption(2, "Picture swap (a stroke change inside a drawing)")
    shapes += pic(20, "drawing old", 200, 200, 440, 160, "rId2")
    shapes += pic(30, "drawing new", 200, 200, 440, 160, "rId3")
    swap_dir = HERE / "pptx" / "swap"
    media = [("rId2", "state1.png", (swap_dir / "state1.png").read_bytes()),
             ("rId3", "state2.png", (swap_dir / "state2.png").read_bytes())]
    stage = [Effect("fade-out", 20, dur=300), Effect("fade", 30, dur=300)]
    slides.append((slide_xml(shapes, timing([[stage]])), media))

    pptx_package(HERE / "pptx" / "effects.pptx", slides)


# --- §10.3: chained motion paths for physical timing ------------------------

U, ANGLE, G = 12.0, math.radians(50), 9.81
T_FLIGHT = 2 * U * math.sin(ANGLE) / G
PLAY = 4.0  # seconds of playback for the whole flight
SCALE = 0.045  # slide widths per metre (and slide heights per metre * 16/9)
BALL = 30  # ball diameter in points
START_X, START_Y = 80.0, 480.0  # ball centre at launch, in points


def projectile(t: float) -> tuple[float, float]:
    """Position in metres at time t."""
    return U * math.cos(ANGLE) * t, U * math.sin(ANGLE) * t - G * t * t / 2


def to_slide(x: float, y: float) -> tuple[float, float]:
    """Metres to motion-path units (fractions of slide width and height, y down)."""
    return x * SCALE, -y * SCALE * (SLIDE_W / SLIDE_H)


def bezier_points(t0: float, t1: float) -> list[tuple[float, float]]:
    """The parabola between t0 and t1 as one exact cubic Bézier: start, two
    control points and end, in path units relative to the launch point."""
    p0 = to_slide(*projectile(t0))
    p3 = to_slide(*projectile(t1))
    # Quadratic control point from the tangents, raised to cubic.
    vx = U * math.cos(ANGLE)
    vy0 = U * math.sin(ANGLE) - G * t0
    dt = t1 - t0
    q = to_slide(projectile(t0)[0] + vx * dt / 2, projectile(t0)[1] + vy0 * dt / 2)
    c1 = (p0[0] + 2 / 3 * (q[0] - p0[0]), p0[1] + 2 / 3 * (q[1] - p0[1]))
    c2 = (p3[0] + 2 / 3 * (q[0] - p3[0]), p3[1] + 2 / 3 * (q[1] - p3[1]))
    return [p0, c1, c2, p3]


def bezier_segment(t0: float, t1: float, rel: tuple[float, float]) -> str:
    """bezier_points as a motion path relative to `rel`."""

    def f(p: tuple[float, float]) -> str:
        return f"{p[0] - rel[0]:.5f} {p[1] - rel[1]:.5f}"

    p0, c1, c2, p3 = bezier_points(t0, t1)
    return f"M {f(p0)} C {f(c1)} {f(c2)} {f(p3)} E"


def motion_chain() -> None:
    """A projectile (12 m/s at 50 degrees) as PowerPoint motion paths:
    slide 1, one path at uniform speed; slides 2 and 3, eight segments of
    equal time chained with 'after previous', written relative to the launch
    point (2) or to each segment's own start (3); slides 4 and 5, 4 and 16
    segments in the encoding of slide 2. Grey dots mark the true positions at
    every 1/16 of the flight. Each slide starts its animation on its own and
    advances after 6 seconds, so a video export shows all of them."""
    ox, oy = START_X - BALL / 2, START_Y - BALL / 2

    def ghosts(first_id: int) -> str:
        out = []
        for k in range(17):
            x, y = to_slide(*projectile(T_FLIGHT * k / 16))
            px = START_X + x * SLIDE_W / EMU_PER_PT
            py = START_Y + y * SLIDE_H / EMU_PER_PT
            out.append(sp(first_id + k, f"ghost{k}", px - 4, py - 4, 8, 8, geom="ellipse",
                          fill="9CA3AF", line=None))
        return "".join(out)

    def ball() -> str:
        return sp(10, "ball", ox, oy, BALL, BALL, geom="ellipse", fill="FF0000", line=None)

    def chained(n: int, relative_to_start: bool) -> list[list[Effect]]:
        stages = []
        seg = PLAY / n
        for k in range(n):
            t0, t1 = T_FLIGHT * k / n, T_FLIGHT * (k + 1) / n
            rel = to_slide(*projectile(t0)) if relative_to_start else (0.0, 0.0)
            stages.append([Effect("path", 10, dur=round(seg * 1000),
                                  path=bezier_segment(t0, t1, rel))])
        return stages

    slides = []
    single = [[Effect("path", 10, dur=round(PLAY * 1000),
                      path=bezier_segment(0, T_FLIGHT, (0.0, 0.0)))]]
    variants = [
        ("1 path, uniform speed", single),
        ("8 segments, paths relative to launch point", chained(8, False)),
        ("8 segments, paths relative to segment start", chained(8, True)),
        ("4 segments", chained(4, False)),
        ("16 segments", chained(16, False)),
    ]
    advance = (
        '<p:transition advClick="1" advTm="6000"/>'
    )
    for title, stages in variants:
        shapes = caption(2, title) + ghosts(100) + ball()
        xml = slide_xml(shapes, timing([stages], auto_first=True))
        xml = xml.replace("</p:clrMapOvr>", f"</p:clrMapOvr>{advance}")
        slides.append((xml, []))
    pptx_package(HERE / "pptx" / "motion-chain.pptx", slides)


# --- §8.3: OMML inside a14:m with an image fallback -------------------------

M_NS = "http://schemas.openxmlformats.org/officeDocument/2006/math"
A14_NS = "http://schemas.microsoft.com/office/drawing/2010/main"
MC_NS = "http://schemas.openxmlformats.org/markup-compatibility/2006"


def mr(text: str, italic: bool = True, sz: int = 2800) -> str:
    """A math run. PowerPoint does not size math runs from the paragraph, so
    each run carries its size."""
    sty = "" if italic else '<m:rPr><m:sty m:val="p"/></m:rPr>'
    return (
        f'<m:r>{sty}<a:rPr lang="en-GB" sz="{sz}" i="{1 if italic else 0}">'
        '<a:latin typeface="Cambria Math" panose="02040503050406030204" pitchFamily="18" '
        'charset="0"/></a:rPr>'
        f"<m:t>{escape(text)}</m:t></m:r>"
    )


def frac(num: str, den: str) -> str:
    return f"<m:f><m:fPr><m:ctrlPr/></m:fPr><m:num>{num}</m:num><m:den>{den}</m:den></m:f>"


def ssup(base: str, sup: str) -> str:
    return f"<m:sSup><m:e>{base}</m:e><m:sup>{sup}</m:sup></m:sSup>"


def ssub(base: str, sub: str) -> str:
    return f"<m:sSub><m:e>{base}</m:e><m:sub>{sub}</m:sub></m:sSub>"


def ssubsup(base: str, sub: str, sup: str) -> str:
    return f"<m:sSubSup><m:e>{base}</m:e><m:sub>{sub}</m:sub><m:sup>{sup}</m:sup></m:sSubSup>"


def nary(op: str, sub: str, sup: str, body: str) -> str:
    return (
        f'<m:nary><m:naryPr><m:chr m:val="{op}"/><m:ctrlPr/></m:naryPr>'
        f"<m:sub>{sub}</m:sub><m:sup>{sup}</m:sup><m:e>{body}</m:e></m:nary>"
    )


def delim(inner: str, beg: str = "(", end: str = ")") -> str:
    return (
        f'<m:d><m:dPr><m:begChr m:val="{beg}"/><m:endChr m:val="{end}"/><m:ctrlPr/></m:dPr>'
        f"<m:e>{inner}</m:e></m:d>"
    )


def matrix(rows: list[list[str]]) -> str:
    mrs = "".join("<m:mr>" + "".join(f"<m:e>{c}</m:e>" for c in row) + "</m:mr>" for row in rows)
    return f"<m:m>{mrs}</m:m>"


EQUATIONS = [
    # (label, OMML content); pptx/math-fallback/fallback.typ draws the fallbacks.
    (
        "fraction, sub- and superscripts",
        mr("v") + mr("=", False) + frac(mr("Δ", False) + mr("s"), mr("Δ", False) + mr("t"))
        + mr(",", False) + mr("  ", False) + ssubsup(mr("x"), mr("1", False), mr("2", False))
        + mr("+", False) + ssub(mr("y"), mr("0", False))
        + mr("+", False) + ssup(mr("z"), mr("n")),
    ),
    (
        "n-ary sum",
        nary("∑", mr("i") + mr("=", False) + mr("1", False), mr("n"), mr("i"))
        + mr("=", False) + frac(mr("n") + delim(mr("n") + mr("+", False) + mr("1", False)),
                                mr("2", False)),
    ),
    (
        "matrix in delimiters",
        mr("A") + mr("=", False) + delim(matrix([[mr("a"), mr("b")], [mr("c"), mr("d")]])),
    ),
]


def fallback_png(index: int) -> bytes:
    path = HERE / "pptx" / "math-fallback" / f"eq{index}.png"
    return path.read_bytes()


FOLIO_TEST_NS = "urn:folio:test:unsupported"


def alternate(choice: str, fallback: str, requires: str) -> str:
    """An mc:AlternateContent as PowerPoint writes it for math. `requires` is
    "a14", or "ftest", a namespace no application knows, which forces the
    fallback."""
    ns = A14_NS if requires == "a14" else FOLIO_TEST_NS
    return (
        f'<mc:AlternateContent xmlns:mc="{MC_NS}">'
        f'<mc:Choice xmlns:{requires}="{ns}" Requires="{requires}">{choice}</mc:Choice>'
        f"<mc:Fallback>{fallback}</mc:Fallback></mc:AlternateContent>"
    )


def math_slide(requires: str, title: str) -> tuple[str, list[tuple[str, str, bytes]]]:
    shapes = caption(2, title)
    media = []
    for i, (label, omml) in enumerate(EQUATIONS, start=1):
        spid = 10 + i
        y = 70 + (i - 1) * 120
        rid = f"rId{i + 1}"
        media.append((rid, f"eq{i}.png", fallback_png(i)))
        choice = sp(
            spid, f"Equation {i}", 60, y, 640, 100,
            [
                '<a:p><a:pPr algn="ctr"/>'
                f'<a14:m xmlns:a14="{A14_NS}"><m:oMathPara xmlns:m="{M_NS}"><m:oMathParaPr>'
                f'<m:jc m:val="centerGroup"/></m:oMathParaPr><m:oMath>{omml}</m:oMath>'
                '</m:oMathPara></a14:m><a:endParaRPr lang="en-GB" sz="2800"/></a:p>'
            ],
            fill=None, line=None,
        )
        fallback = sp(spid, f"Equation {i}", 60, y, 640, 100, [""], line=None, blip=rid)
        shapes += alternate(choice, fallback, requires)
        shapes += sp(40 + i, f"label {i}", 720, y + 30, 220, 40, [label], fill=None, line=None,
                     size=1200)
    # Inline math between ordinary runs in one paragraph.
    inline = (
        '<a:p><a:pPr algn="l"/><a:r><a:rPr lang="en-GB" sz="2400"/>'
        "<a:t>Kinetic energy is </a:t></a:r>"
        f'<a14:m xmlns:a14="{A14_NS}"><m:oMath xmlns:m="{M_NS}">'
        + ssub(mr("E", sz=2400), mr("k", False, 2400)) + mr("=", False, 2400)
        + frac(mr("1", False, 2400), mr("2", False, 2400)) + mr("m", sz=2400)
        + ssup(mr("v", sz=2400), mr("2", False, 2400))
        + '</m:oMath></a14:m><a:r><a:rPr lang="en-GB" sz="2400"/>'
        "<a:t> in joules.</a:t></a:r></a:p>"
    )
    rid = f"rId{len(EQUATIONS) + 2}"
    media.append((rid, "eq4.png", fallback_png(4)))
    choice = sp(20, "Inline equation", 60, 440, 640, 80, [inline], fill=None, line=None)
    fallback = sp(20, "Inline equation", 60, 440, 640, 80, [""], line=None, blip=rid)
    shapes += alternate(choice, fallback, requires)
    shapes += sp(44, "label 4", 720, 460, 220, 40, ["inline, between runs"], fill=None,
                 line=None, size=1200)
    return slide_xml(shapes), media


def math_a14() -> None:
    """Three display equations and one inline equation, each written as
    PowerPoint 2010 writes them: an mc:AlternateContent whose Choice
    (Requires="a14") holds the OMML in a14:m and whose Fallback is the same
    shape filled with a picture of the equation. The fallback pictures are
    red and labelled, so a screenshot shows which branch a viewer took.
    Slide 2 repeats slide 1 with a Choice that requires an unknown
    namespace, so every viewer, PowerPoint included, shows the fallback."""
    pptx_package(
        HERE / "pptx" / "math-a14.pptx",
        [
            math_slide("a14", "OMML in a14:m with image fallback (SPEC §8.3)"),
            math_slide("ftest", "The same, with the fallback forced"),
        ],
    )


# --- §9.2, §9.4, §5.3, §11.2: DrawingML shapes, groups and decorations -----
#
# Issue #1142. The same panels of shapes go into Word documents (one per
# panel, anchored to the page) and a PowerPoint deck (a slide each), so the
# two applications draw identical DrawingML. `measure.py`
# imports this module for the panels' geometry and the checks it makes on a
# PDF of either file.

WPS_URI = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape"
WPG_URI = "http://schemas.microsoft.com/office/word/2010/wordprocessingGroup"
WPG_NS = (
    DRAWING_NS
    + ' xmlns:wpg="http://schemas.microsoft.com/office/word/2010/wordprocessingGroup"'
    + f' xmlns:m="{M_NS}"'
)
LABEL_RGB = "6B7280"


@dataclass(frozen=True)
class Stroke:
    """An outline: width in points, colour, opacity in percent, a preset or
    custom dash (dash and gap lengths in line widths), cap, join, and the
    line ends: `head` is DrawingML's headEnd, at the path's first point,
    `tail` its tailEnd, at the last; each is (type, w, len)."""

    w: float = 1.0
    rgb: str = "111827"
    alpha: int | None = None
    dash: str | None = None
    cust: tuple[tuple[float, float], ...] | None = None
    cap: str | None = None
    join: str | None = None
    head: tuple[str, str, str] | None = None
    tail: tuple[str, str, str] | None = None


@dataclass(frozen=True)
class GPath:
    """A subpath list of commands in points from the shape's top left:
    ("M", x, y), ("L", x, y), ("C", x1, y1, x2, y2, x, y), ("Z",)."""

    cmds: tuple
    fill: bool = True
    stroke: bool = True


@dataclass(frozen=True)
class Shape:
    """A shape at (x, y, w, h) in points: a preset geometry, or custom
    paths (each `a:path` filled on its own)."""

    name: str
    x: float
    y: float
    w: float
    h: float
    prst: str = "rect"
    adj: int | None = None
    paths: tuple[GPath, ...] = ()
    fill: str | None = None
    fill_alpha: int | None = None
    stroke: Stroke | None = Stroke()
    flip_h: bool = False
    flip_v: bool = False


@dataclass(frozen=True)
class TextBox:
    """A text box at (x, y, w, h) with exact lines 1.2 times the font size,
    no autofit, top-anchored. `insets` are left, top, right, bottom in
    points. `math` adds an inline formula after the text ("inline") or a
    display formula as a second paragraph ("display")."""

    name: str
    x: float
    y: float
    w: float
    h: float
    text: str
    size: float = 9
    rgb: str = LABEL_RGB
    insets: tuple[float, float, float, float] = (0, 0, 0, 0)
    wrap: bool = False
    outline: str | None = None
    math: str | None = None


@dataclass(frozen=True)
class Group:
    """A group at (x, y, w, h) in its parent's space whose children are
    placed in the child space `ch` (x, y, w, h)."""

    name: str
    x: float
    y: float
    w: float
    h: float
    ch: tuple[float, float, float, float]
    children: tuple


def moved(item, dx: float, dy: float):
    return replace(item, x=item.x + dx, y=item.y + dy)


def dml_fill(rgb: str | None, alpha: int | None = None) -> str:
    if rgb is None:
        return "<a:noFill/>"
    a = f'<a:alpha val="{alpha * 1000}"/>' if alpha is not None else ""
    return f'<a:solidFill><a:srgbClr val="{rgb}">{a}</a:srgbClr></a:solidFill>'


def dml_geom(s: Shape) -> str:
    if not s.paths:
        av = f'<a:gd name="adj" fmla="val {s.adj}"/>' if s.adj is not None else ""
        return f'<a:prstGeom prst="{s.prst}"><a:avLst>{av}</a:avLst></a:prstGeom>'

    def pt(x: float, y: float) -> str:
        return f'<a:pt x="{round(x * 100)}" y="{round(y * 100)}"/>'

    paths = []
    for p in s.paths:
        attrs = f' w="{round(s.w * 100)}" h="{round(s.h * 100)}"'
        if not p.fill:
            attrs += ' fill="none"'
        if not p.stroke:
            attrs += ' stroke="0"'
        body = ""
        for c in p.cmds:
            if c[0] == "M":
                body += f"<a:moveTo>{pt(*c[1:])}</a:moveTo>"
            elif c[0] == "L":
                body += f"<a:lnTo>{pt(*c[1:])}</a:lnTo>"
            elif c[0] == "C":
                body += f"<a:cubicBezTo>{pt(*c[1:3])}{pt(*c[3:5])}{pt(*c[5:7])}</a:cubicBezTo>"
            else:
                body += "<a:close/>"
        paths.append(f"<a:path{attrs}>{body}</a:path>")
    return (
        "<a:custGeom><a:avLst/><a:gdLst/><a:ahLst/><a:cxnLst/>"
        '<a:rect l="0" t="0" r="r" b="b"/>'
        f'<a:pathLst>{"".join(paths)}</a:pathLst></a:custGeom>'
    )


def dml_line(st: Stroke | None) -> str:
    if st is None:
        return "<a:ln><a:noFill/></a:ln>"
    cap = f' cap="{st.cap}"' if st.cap else ""
    dash = ""
    if st.dash:
        dash = f'<a:prstDash val="{st.dash}"/>'
    elif st.cust:
        dash = "<a:custDash>" + "".join(
            f'<a:ds d="{round(d * 100000)}" sp="{round(g * 100000)}"/>' for d, g in st.cust
        ) + "</a:custDash>"
    join = {"round": "<a:round/>", "bevel": "<a:bevel/>", "miter": '<a:miter lim="800000"/>',
            None: ""}[st.join]
    ends = ""
    for tag, end in (("headEnd", st.head), ("tailEnd", st.tail)):
        if end:
            ends += f'<a:{tag} type="{end[0]}" w="{end[1]}" len="{end[2]}"/>'
    return (
        f'<a:ln w="{emu(st.w)}"{cap}>{dml_fill(st.rgb, st.alpha)}{dash}{join}{ends}</a:ln>'
    )


def dml_xfrm(x: float, y: float, w: float, h: float, flip_h=False, flip_v=False,
             ch: tuple[float, float, float, float] | None = None) -> str:
    flip = (' flipH="1"' if flip_h else "") + (' flipV="1"' if flip_v else "")
    chx = ""
    if ch is not None:
        chx = (f'<a:chOff x="{emu(ch[0])}" y="{emu(ch[1])}"/>'
               f'<a:chExt cx="{emu(ch[2])}" cy="{emu(ch[3])}"/>')
    return (f'<a:xfrm{flip}><a:off x="{emu(x)}" y="{emu(y)}"/>'
            f'<a:ext cx="{emu(w)}" cy="{emu(h)}"/>{chx}</a:xfrm>')


def dml_sppr(s: Shape, x: float, y: float) -> str:
    return (dml_xfrm(x, y, s.w, s.h, s.flip_h, s.flip_v) + dml_geom(s)
            + dml_fill(s.fill, s.fill_alpha) + dml_line(s.stroke))


def box_sppr(t: TextBox, x: float, y: float) -> str:
    line = Stroke(0.5, t.outline) if t.outline else None
    return (dml_xfrm(x, y, t.w, t.h) + '<a:prstGeom prst="rect"><a:avLst/></a:prstGeom>'
            "<a:noFill/>" + dml_line(line))


# Formulas for the text boxes, as in math-a14.pptx: the kinetic energy
# inline and the first display equation.
def kinetic(r) -> str:
    return (ssub(r("E"), r("k", False)) + r("=", False) + frac(r("1", False), r("2", False))
            + r("m") + ssup(r("v"), r("2", False)))


def display_eq(r) -> str:
    return (r("v") + r("=", False) + frac(r("Δ", False) + r("s"), r("Δ", False) + r("t"))
            + r(",", False) + r("  ", False) + ssubsup(r("x"), r("1", False), r("2", False)))


# --- PresentationML

class SpIds:
    def __init__(self) -> None:
        self.n = 1

    def __call__(self) -> int:
        self.n += 1
        return self.n


def p_item(item, ids: SpIds, media: list, x: float | None = None,
           y: float | None = None) -> str:
    """A shape, text box or group on a slide; inside a group, (x, y) are
    its place in the group's child space (as written)."""
    x = item.x if x is None else x
    y = item.y if y is None else y
    if isinstance(item, Group):
        children = "".join(p_item(c, ids, media) for c in item.children)
        return (
            f'<p:grpSp><p:nvGrpSpPr><p:cNvPr id="{ids()}" name="{escape(item.name)}"/>'
            "<p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>"
            f"<p:grpSpPr>{dml_xfrm(x, y, item.w, item.h, ch=item.ch)}</p:grpSpPr>"
            f"{children}</p:grpSp>"
        )
    if isinstance(item, Shape):
        return (
            f'<p:sp><p:nvSpPr><p:cNvPr id="{ids()}" name="{escape(item.name)}"/><p:cNvSpPr/>'
            f"<p:nvPr/></p:nvSpPr><p:spPr>{dml_sppr(item, x, y)}</p:spPr></p:sp>"
        )
    return p_text_box(item, ids, media, x, y)


def p_run(text: str, size: float, rgb: str) -> str:
    return (f'<a:r><a:rPr lang="en-GB" sz="{round(size * 100)}" dirty="0">{dml_fill(rgb)}'
            f'<a:latin typeface="Calibri"/></a:rPr><a:t>{escape(text)}</a:t></a:r>')


def p_text_box(t: TextBox, ids: SpIds, media: list, x: float, y: float) -> str:
    spacing = f'<a:lnSpc><a:spcPts val="{round(t.size * 120)}"/></a:lnSpc>'
    ppr = f'<a:pPr algn="l">{spacing}<a:spcBef><a:spcPts val="0"/></a:spcBef></a:pPr>'
    end = f'<a:endParaRPr lang="en-GB" sz="{round(t.size * 100)}"/>'

    def r(text: str, italic: bool = True) -> str:
        return mr(text, italic, round(t.size * 100))

    paras = f"<a:p>{ppr}{p_run(t.text, t.size, t.rgb)}"
    if t.math == "inline":
        paras += (f'<a14:m xmlns:a14="{A14_NS}"><m:oMath xmlns:m="{M_NS}">{kinetic(r)}'
                  f"</m:oMath></a14:m>{p_run(' in joules.', t.size, t.rgb)}")
    paras += f"{end}</a:p>"
    if t.math == "display":
        paras += (f'<a:p>{ppr}<a14:m xmlns:a14="{A14_NS}"><m:oMathPara xmlns:m="{M_NS}">'
                  '<m:oMathParaPr><m:jc m:val="left"/></m:oMathParaPr>'
                  f"<m:oMath>{display_eq(r)}</m:oMath></m:oMathPara></a14:m>{end}</a:p>")
    l, tp, rt, b = (emu(v) for v in t.insets)
    wrap = "square" if t.wrap else "none"

    def shape(spid: int, body: str, sppr: str) -> str:
        return (
            f'<p:sp><p:nvSpPr><p:cNvPr id="{spid}" name="{escape(t.name)}"/>'
            '<p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr>'
            f"<p:spPr>{sppr}</p:spPr><p:txBody>"
            f'<a:bodyPr wrap="{wrap}" lIns="{l}" tIns="{tp}" rIns="{rt}" bIns="{b}" '
            f'rtlCol="0" anchor="t"><a:noAutofit/></a:bodyPr><a:lstStyle/>{body}'
            "</p:txBody></p:sp>"
        )

    spid = ids()
    choice = shape(spid, paras, box_sppr(t, x, y))
    if t.math is None:
        return choice
    # The fallback: the same box filled with the equation's picture, as
    # math-a14.pptx has it (red, labelled "image fallback").
    rid = f"rId{len(media) + 2}"
    media.append((rid, f"tb{len(media) + 1}.png", fallback_png(4 if t.math == "inline" else 1)))
    fill = (f'<a:blipFill><a:blip r:embed="{rid}"/><a:stretch><a:fillRect/></a:stretch>'
            "</a:blipFill>")
    sppr = dml_xfrm(x, y, t.w, t.h) + '<a:prstGeom prst="rect"><a:avLst/></a:prstGeom>' + fill
    return alternate(choice, shape(spid, "<a:p/>", sppr), "a14")


# --- WordprocessingML

class DocPr:
    def __init__(self) -> None:
        self.n = 0

    def __call__(self) -> int:
        self.n += 1
        return self.n


def w_math_run(size: float):
    def r(text: str, italic: bool = True) -> str:
        sty = "" if italic else '<m:rPr><m:sty m:val="p"/></m:rPr>'
        return (f'<m:r>{sty}<w:rPr><w:rFonts w:ascii="Cambria Math" w:hAnsi="Cambria Math"/>'
                f'<w:sz w:val="{round(size * 2)}"/></w:rPr><m:t>{escape(text)}</m:t></m:r>')
    return r


def w_text_paras(t: TextBox) -> str:
    ppr = (f'<w:pPr><w:spacing w:before="0" w:after="0" w:line="{round(t.size * 24)}" '
           'w:lineRule="exact"/><w:jc w:val="left"/></w:pPr>')
    rpr = (f'<w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:color w:val="{t.rgb}"/>'
           f'<w:sz w:val="{round(t.size * 2)}"/><w:szCs w:val="{round(t.size * 2)}"/>')
    r = w_math_run(t.size)
    body = run(t.text, rpr)
    if t.math == "inline":
        body += f"<m:oMath>{kinetic(r)}</m:oMath>" + run(" in joules.", rpr)
    out = f"<w:p>{ppr}{body}</w:p>"
    if t.math == "display":
        out += (f'<w:p>{ppr}<m:oMathPara><m:oMathParaPr><m:jc m:val="left"/></m:oMathParaPr>'
                f"<m:oMath>{display_eq(r)}</m:oMath></m:oMathPara></w:p>")
    return out


def wps_item(item, ids: DocPr, x: float, y: float, in_group: bool) -> str:
    """A shape, text box or nested group as Word writes it inside a group
    (`in_group`, with its own cNvPr) or as an anchor's graphic."""
    cnv = f'<wps:cNvPr id="{ids()}" name="{escape(item.name)}"/>' if in_group else ""
    if isinstance(item, Group):
        children = "".join(wps_item(c, ids, c.x, c.y, True) for c in item.children)
        xfrm = dml_xfrm(x, y, item.w, item.h, ch=item.ch)
        if in_group:
            return (f'<wpg:grpSp><wpg:cNvPr id="{ids()}" name="{escape(item.name)}"/>'
                    f"<wpg:cNvGrpSpPr/><wpg:grpSpPr>{xfrm}</wpg:grpSpPr>{children}</wpg:grpSp>")
        return (f"<wpg:wgp><wpg:cNvGrpSpPr/><wpg:grpSpPr>{xfrm}</wpg:grpSpPr>{children}"
                "</wpg:wgp>")
    if isinstance(item, Shape):
        return (f"<wps:wsp>{cnv}<wps:cNvSpPr/><wps:spPr>{dml_sppr(item, x, y)}</wps:spPr>"
                "<wps:bodyPr/></wps:wsp>")
    l, tp, rt, b = (emu(v) for v in item.insets)
    wrap = "square" if item.wrap else "none"
    return (
        f'<wps:wsp>{cnv}<wps:cNvSpPr txBox="1"/><wps:spPr>{box_sppr(item, x, y)}</wps:spPr>'
        f"<wps:txbx><w:txbxContent>{w_text_paras(item)}</w:txbxContent></wps:txbx>"
        f'<wps:bodyPr rot="0" vert="horz" wrap="{wrap}" lIns="{l}" tIns="{tp}" rIns="{rt}" '
        f'bIns="{b}" anchor="t" anchorCtr="0"><a:noAutofit/></wps:bodyPr></wps:wsp>'
    )


def w_anchor(item, ids: DocPr, *, behind: bool = False, rel_h: str = "page",
             rel_v: str = "page", layout_in_cell: bool = True) -> str:
    """`item` as a floating object, in front of the text (or behind it),
    wrapped by nothing, placed (item.x, item.y) from `rel_h` and `rel_v`."""
    did = ids()
    group = isinstance(item, Group)
    graphic = wps_item(item, ids, 0, 0, False)
    return (
        f'<w:r><mc:AlternateContent><mc:Choice Requires="{"wpg" if group else "wps"}">'
        "<w:drawing>"
        f'<wp:anchor distT="0" distB="0" distL="0" distR="0" simplePos="0" '
        f'relativeHeight="{251658240 + did}" behindDoc="{1 if behind else 0}" locked="0" '
        f'layoutInCell="{1 if layout_in_cell else 0}" allowOverlap="1">'
        '<wp:simplePos x="0" y="0"/>'
        f'<wp:positionH relativeFrom="{rel_h}"><wp:posOffset>{emu(item.x)}</wp:posOffset>'
        "</wp:positionH>"
        f'<wp:positionV relativeFrom="{rel_v}"><wp:posOffset>{emu(item.y)}</wp:posOffset>'
        "</wp:positionV>"
        f'<wp:extent cx="{emu(item.w)}" cy="{emu(item.h)}"/>'
        '<wp:effectExtent l="0" t="0" r="0" b="0"/><wp:wrapNone/>'
        f'<wp:docPr id="{did}" name="{escape(item.name)}"/><wp:cNvGraphicFramePr/>'
        f'<a:graphic><a:graphicData uri="{WPG_URI if group else WPS_URI}">{graphic}'
        "</a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice>"
        "</mc:AlternateContent></w:r>"
    )


# --- The panels -------------------------------------------------------------
#
# Each panel is 540 x 480pt. On a slide it stands at (40, 40) under a
# caption, on an A4 page at (28, 100) under its title. A check names what
# measure.py measures and in which panel coordinates.

PANEL_PPTX = (40.0, 40.0)
PANEL_DOCX = (28.0, 100.0)


@dataclass
class Panel:
    key: str
    title: str
    items: list = dataclasses.field(default_factory=list)
    checks: list = dataclasses.field(default_factory=list)


def label(name: str, x: float, y: float, text: str, w: float = 120) -> TextBox:
    return TextBox(f"label {name}", x, y, w, 12, text)


def circle_cmds(cx: float, cy: float, r: float, clockwise: bool = True) -> tuple:
    k = 0.5523 * r
    if clockwise:  # y grows downwards: right, bottom, left, top
        return (("M", cx + r, cy), ("C", cx + r, cy + k, cx + k, cy + r, cx, cy + r),
                ("C", cx - k, cy + r, cx - r, cy + k, cx - r, cy),
                ("C", cx - r, cy - k, cx - k, cy - r, cx, cy - r),
                ("C", cx + k, cy - r, cx + r, cy - k, cx + r, cy), ("Z",))
    return (("M", cx + r, cy), ("C", cx + r, cy - k, cx + k, cy - r, cx, cy - r),
            ("C", cx - k, cy - r, cx - r, cy - k, cx - r, cy),
            ("C", cx - r, cy + k, cx - k, cy + r, cx, cy + r),
            ("C", cx + k, cy + r, cx + r, cy + k, cx + r, cy), ("Z",))


def square_cmds(x: float, y: float, s: float, clockwise: bool = True) -> tuple:
    pts = [(x, y), (x + s, y), (x + s, y + s), (x, y + s)]
    if not clockwise:
        pts = [pts[0]] + pts[:0:-1]
    return (("M", *pts[0]),) + tuple(("L", *p) for p in pts[1:]) + (("Z",),)


def cubic_range(p0: float, p1: float, p2: float, p3: float) -> tuple[float, float]:
    """The least and greatest value of a cubic Bézier coordinate."""
    vals = [((1 - t) ** 3 * p0 + 3 * (1 - t) ** 2 * t * p1 + 3 * (1 - t) * t ** 2 * p2
             + t ** 3 * p3) for t in (k / 1000 for k in range(1001))]
    return min(vals), max(vals)


WAVE_TOP, WAVE_BOTTOM = cubic_range(50, -20, 120, 50)


def cubic_at(t: float, p0: float, p1: float, p2: float, p3: float) -> float:
    return (1 - t) ** 3 * p0 + 3 * (1 - t) ** 2 * t * p1 + 3 * (1 - t) * t ** 2 * p2 + t ** 3 * p3


# A point of each lobe of the open wave, on the curve: the fill, were it
# closed, lies between there and the chord through its ends.
WAVE_LOBES = [(cubic_at(t, 0, 30, 60, 120), cubic_at(t, 50, -20, 120, 50)) for t in (0.2, 0.8)]


def geometry_panel() -> Panel:
    """Preset and custom geometry. Every shape has its own outline and fill
    colour, by which measure.py finds it."""
    p = Panel("geometry", "Preset and custom geometry (SPEC §9.1, §9.4; #1142)")

    def add(s: Shape, text: str, checks: list) -> None:
        p.items.append(s)
        p.items.append(label(s.name, s.x, s.y + s.h + 4, text, 150))
        p.checks.extend(checks)

    def bbox(s: Shape) -> dict:
        # A line with flat caps grows across itself only.
        half = s.stroke.w / 2
        grow = (half, half)
        if s.prst == "line":
            length = math.hypot(s.w, s.h)
            grow = (half * s.h / length, half * s.w / length)
        return {"kind": "bbox", "name": s.name, "rgb": s.stroke.rgb,
                "box": (s.x, s.y, s.w, s.h), "grow": grow}

    rect = Shape("rect", 20, 30, 120, 80, fill="FDE68A", stroke=Stroke(1, "B45309"))
    add(rect, "rect", [bbox(rect)])
    rr = Shape("roundRect", 170, 30, 120, 80, prst="roundRect", adj=25000, fill="FBCFE8",
               stroke=Stroke(1, "BE185D"))
    add(rr, "roundRect, adj 25000 (radius 20pt)",
        [bbox(rr), {"kind": "corner", "name": rr.name, "rgb": "BE185D",
                    "corner": (rr.x, rr.y), "radius": 20, "w": 1}])
    el = Shape("ellipse", 320, 30, 160, 80, prst="ellipse", fill="C7D2FE",
               stroke=Stroke(1, "4338CA"))
    add(el, "ellipse", [bbox(el)])
    ln = Shape("line", 20, 140, 120, 60, prst="line", stroke=Stroke(2, "0F766E"))
    add(ln, "line, top left to bottom right",
        [bbox(ln), {"kind": "samples", "name": ln.name, "rgb": "0F766E",
                    "points": [(26, 143, True), (134, 197, True), (26, 197, False),
                               (134, 143, False)]}])
    lf = Shape("line flipV", 170, 140, 120, 60, prst="line", flip_v=True,
               stroke=Stroke(2, "A16207"))
    add(lf, "line, flipV: bottom left to top right",
        [bbox(lf), {"kind": "samples", "name": lf.name, "rgb": "A16207",
                    "points": [(176, 197, True), (284, 143, True), (176, 143, False),
                               (284, 197, False)]}])
    lh = Shape("line horizontal", 320, 170, 160, 0, prst="line", stroke=Stroke(2, "7C2D12"))
    add(lh, "line, no height", [bbox(lh)])

    # Custom geometry.
    bc = Shape("bezier circle", 20, 230, 100, 100, paths=(GPath(circle_cmds(50, 50, 50)),),
               fill="BFDBFE", stroke=Stroke(1, "1D4ED8"))
    add(bc, "custGeom: 4 cubic Béziers",
        [bbox(bc), {"kind": "area", "name": bc.name, "rgb": "BFDBFE",
                    "box": (bc.x, bc.y, bc.w, bc.h), "expected": math.pi * 49.5 ** 2}])
    pe = Shape("preset circle", 140, 230, 100, 100, prst="ellipse", fill="BBF7D0",
               stroke=Stroke(1, "15803D"))
    add(pe, "prstGeom ellipse, the same size",
        [bbox(pe), {"kind": "area", "name": pe.name, "rgb": "BBF7D0",
                    "box": (pe.x, pe.y, pe.w, pe.h), "expected": math.pi * 49.5 ** 2}])
    wave = Shape("open wave", 260, 230, 120, 100, fill="FECACA", stroke=Stroke(1.5, "B91C1C"),
                 paths=(GPath((("M", 0, 50), ("C", 30, -20, 60, 120, 120, 50)), fill=False),))
    add(wave, "open path, fill=\"none\", with a fill set",
        [bbox(wave) | {"box": (260, 230 + WAVE_TOP, 120, WAVE_BOTTOM - WAVE_TOP)},
         {"kind": "absent", "name": wave.name, "rgb": "FECACA",
          "points": [(wave.x + x, wave.y + (y + 50) / 2) for x, y in WAVE_LOBES]}])
    star = []
    for k in range(5):
        a = math.radians(-90 + k * 144)
        star.append((55 + 50 * math.cos(a), 52 + 50 * math.sin(a)))
    sc = (("M", *star[0]),) + tuple(("L", *q) for q in star[1:]) + (("Z",),)
    st = Shape("pentagram", 400, 230, 110, 100, paths=(GPath(sc),), fill="E9D5FF",
               stroke=Stroke(1, "7E22CE"))
    add(st, "self-crossing pentagram",
        [{"kind": "fill_rule", "name": st.name, "rgb": "E9D5FF", "inside": (455, 284),
          "control": (455, 248)}])

    def nested(name, x, cmds_paths, fill, line, text):
        s = Shape(name, x, 370, 80, 80, paths=cmds_paths, fill=fill, stroke=Stroke(1, line))
        add(s, text, [{"kind": "fill_rule", "name": name, "rgb": fill, "inside": (x + 40, 410),
                       "control": (x + 10, 380)}])

    nested("nested same", 20,
           (GPath(square_cmds(0, 0, 80) + square_cmds(20, 20, 40)),),
           "FED7AA", "C2410C", "two subpaths, same winding")
    nested("nested opposite", 140,
           (GPath(square_cmds(0, 0, 80) + square_cmds(20, 20, 40, False)),),
           "A5F3FC", "0E7490", "two subpaths, opposite winding")
    nested("nested paths", 260,
           (GPath(square_cmds(0, 0, 80)), GPath(square_cmds(20, 20, 40))),
           "D9F99D", "4D7C0F", "two a:path elements")
    return p


# Folio's dashes (folio-core `text::draw`): dashed is 3 widths on and 2 off,
# dotted dots 2 widths apart with round caps.
DASHES = [
    ("solid", None, None, None), ("dot", "dot", None, None), ("dash", "dash", None, None),
    ("lgDash", "lgDash", None, None), ("dashDot", "dashDot", None, None),
    ("lgDashDot", "lgDashDot", None, None), ("lgDashDotDot", "lgDashDotDot", None, None),
    ("sysDash", "sysDash", None, None), ("sysDot", "sysDot", None, None),
    ("sysDashDot", "sysDashDot", None, None), ("sysDashDotDot", "sysDashDotDot", None, None),
    ("custDash 3 2 (Folio dashed)", None, ((3, 2),), None),
    ("custDash 3 2, round cap", None, ((3, 2),), "rnd"),
    # A dash may not be empty: d is at least 1, a thousandth of a percent.
    ("custDash 0.00001 2, round cap (Folio dotted)", None, ((0.00001, 2),), "rnd"),
    ("sysDot, round cap", "sysDot", None, "rnd"),
    ("custDash 4 1 1 1", None, ((4, 1), (1, 1)), None),
]
DASH_W = 2.0
DASH_RGB = "1E3A8A"


def strokes_panel() -> Panel:
    """Dashes, caps, joins and opacity."""
    p = Panel("strokes", "Dashes, caps, joins and opacity (SPEC §9.2; #1142)")
    for i, (name, prst, cust, cap) in enumerate(DASHES):
        y = 34 + i * 22
        s = Shape(f"dash {name}", 170, y, 360, 0, prst="line",
                  stroke=Stroke(DASH_W, DASH_RGB, dash=prst, cust=cust, cap=cap))
        p.items += [s, label(s.name, 0, y - 6, name, 165)]
        p.checks.append({"kind": "dash", "name": s.name, "rgb": DASH_RGB, "from": (170, y),
                         "to": (530, y), "w": DASH_W})
    y0 = 400
    for i, cap in enumerate(("flat", "rnd", "sq")):
        x = 20 + i * 70
        s = Shape(f"cap {cap}", x, y0 + 20, 40, 0, prst="line", stroke=Stroke(8, "9D174D", cap=cap))
        p.items += [s, label(s.name, x - 10, y0 + 40, f"cap {cap}", 60)]
        p.checks.append({"kind": "cap", "name": s.name, "rgb": "9D174D", "from": (x, y0 + 20),
                         "to": (x + 40, y0 + 20), "w": 8})
    for i, join in enumerate(("miter", "round", "bevel")):
        x = 230 + i * 60
        s = Shape(f"join {join}", x, y0, 40, 40, fill=None, stroke=Stroke(6, "065F46", join=join),
                  paths=(GPath((("M", 0, 0), ("L", 20, 40), ("L", 40, 0)), fill=False),))
        p.items += [s, label(s.name, x - 5, y0 + 50, f"join {join}", 55)]
        p.checks.append({"kind": "join", "name": s.name, "rgb": "065F46", "apex": (x + 20, y0 + 40),
                         "w": 6})
    p.items.append(Shape("black bar", 420, y0, 12, 50, fill="000000", stroke=None))
    a = Shape("alpha fill", 410, y0 + 10, 50, 30, fill="DC2626", fill_alpha=50, stroke=None)
    b = Shape("alpha line", 470, y0 + 25, 60, 0, prst="line",
              stroke=Stroke(10, "DC2626", alpha=50))
    p.items += [a, b, label("alpha", 410, y0 + 50, "fill and line at 50% alpha", 130)]
    p.checks += [{"kind": "colour", "name": "alpha fill over white", "point": (450, y0 + 25),
                  "expected": (237, 147, 147)},
                 {"kind": "colour", "name": "alpha fill over black", "point": (426, y0 + 25),
                  "expected": (110, 19, 19)},
                 {"kind": "colour", "name": "alpha line over white", "point": (500, y0 + 25),
                  "expected": (237, 147, 147)}]
    return p


LINE_END_TYPES = ["triangle", "stealth", "arrow", "oval", "diamond"]
LINE_END_SIZES = [(w, ln) for w in ("sm", "med", "lg") for ln in ("sm", "med", "lg")]
FOLIO_HEADS = ["stealth", "triangle", "open", "bar", "dot"]
LINE_END_WIDTHS = [0.6, 1.2, 2.4]


def folio_head(kind: str, x1: float, cy: float, lw: float, name: str) -> tuple[list, float]:
    """Folio's head of `kind` at its default length (SPEC §9.2: 4pt plus one
    and a half line widths) with its tip at (x1, cy), heading right, as
    folio-draw's `head` module draws it, and how far the line stops short."""
    s = 4 + 1.5 * lw
    filled = dict(fill="000000", stroke=None)
    if kind == "stealth":
        cmds = (("M", s, 0.4 * s), ("L", 0, 0), ("L", 0.3 * s, 0.4 * s), ("L", 0, 0.8 * s), ("Z",))
        return [Shape(name, x1 - s, cy - 0.4 * s, s, 0.8 * s, paths=(GPath(cmds),),
                      **filled)], 0.6 * s
    if kind == "triangle":
        cmds = (("M", s, 0.35 * s), ("L", 0, 0), ("L", 0, 0.7 * s), ("Z",))
        return [Shape(name, x1 - s, cy - 0.35 * s, s, 0.7 * s, paths=(GPath(cmds),),
                      **filled)], 0.9 * s
    if kind == "open":
        cmds = (("M", 0, 0), ("L", s, 0.45 * s), ("L", 0, 0.9 * s))
        return [Shape(name, x1 - s, cy - 0.45 * s, s, 0.9 * s, paths=(GPath(cmds, fill=False),),
                      fill=None, stroke=Stroke(lw, "000000", cap="rnd", join="miter"))], 0
    if kind == "bar":
        return [Shape(name, x1, cy - s / 2, 0, s, prst="line",
                      stroke=Stroke(lw, "000000", cap="flat"))], 0
    return [Shape(name, x1 - s / 2, cy - s / 2, s, s, prst="ellipse", **filled)], 0


def line_ends_panel(lw: float) -> Panel:
    """Each DrawingML line end type in every width and length at one line
    width, at the end of a horizontal line (tailEnd), and Folio's five heads
    drawn as shapes in the last row."""
    p = Panel(f"line-ends-{lw}", f"Line ends at {lw}pt: tailEnd type × w × len, and Folio's "
              "heads drawn (SPEC §9.2; #1142)")
    x0, col, y0, row = 70, 52, 50, 66
    for j, (w, ln) in enumerate(LINE_END_SIZES):
        p.items.append(label(f"col {j}", x0 + j * col, 30, f"{w}/{ln}", col))
    p.items.append(label("cols", 0, 30, "w/len", 68))
    rows = LINE_END_TYPES + ["Folio"]
    for i, kind in enumerate(rows):
        cy = y0 + i * row + row / 2
        text = kind if kind != "Folio" else "Folio, drawn"
        p.items.append(label(f"row {i}", 0, cy - 6, text, 68))
        cells = LINE_END_SIZES if kind != "Folio" else FOLIO_HEADS
        for j, cell in enumerate(cells):
            a, b = x0 + j * col + 6, x0 + j * col + 40
            name = (f"end {lw} {kind} {cell[0]} {cell[1]}" if kind != "Folio"
                    else f"end {lw} Folio {cell}")
            if kind == "Folio":
                head, setback = folio_head(cell, b, cy, lw, name + " head")
                p.items.append(Shape(name, a, cy, b - setback - a, 0, prst="line",
                                     stroke=Stroke(lw, "000000", cap="flat")))
                p.items += head
                p.items.append(label(name + " label", x0 + j * col, cy + 16, cell, col))
            else:
                p.items.append(Shape(name, a, cy, b - a, 0, prst="line",
                                     stroke=Stroke(lw, "000000", tail=(kind, cell[0], cell[1]))))
            p.checks.append({"kind": "line_end", "name": name, "type": kind,
                             "size": cell, "w": lw, "from": (a, cy), "to": (b, cy)})
    return p


def text_boxes_panel() -> Panel:
    """Text boxes at exact places, with zero insets and no autofit."""
    p = Panel("text-boxes", "Text boxes at exact places (SPEC §9.3, §11.2, §11.3; #1142)")
    boxes = [
        TextBox("TB1", 20, 40, 240, 30, "TB1 exact place, zero insets", 18, "111827",
                outline="9CA3AF"),
        TextBox("TB2", 290, 40, 240, 30, "TB2 insets 7.2 and 3.6pt", 18, "111827",
                insets=(7.2, 3.6, 7.2, 3.6), outline="9CA3AF"),
        TextBox("TB3", 20, 100, 240, 60, "TB3 wrapped in a box of fixed width that breaks "
                "onto further lines at the box's edge", 12, "111827", wrap=True,
                outline="9CA3AF"),
        TextBox("TB4", 290, 100, 240, 20, "TB4 two lines in a box one line tall, "
                "without autofit, so that the second runs out of it below", 12, "111827",
                wrap=True, outline="9CA3AF"),
    ]
    return text_panel(p, boxes)


def text_math_panel() -> Panel:
    """Office Math in text boxes: inline and display."""
    p = Panel("text-math", "Office Math in text boxes (SPEC §8.3, §11.2, §11.3; #1142)")
    return text_panel(p, [
        TextBox("TB5", 20, 40, 500, 30, "TB5 Kinetic energy is ", 18, "111827",
                outline="9CA3AF", math="inline"),
        TextBox("TB6", 20, 100, 500, 90, "TB6 a display formula follows", 18, "111827",
                outline="9CA3AF", math="display"),
    ])


def text_panel(p: Panel, boxes: list) -> Panel:
    p.items += boxes
    for t in boxes:
        # Below the box, the words of TB4 only, which run out of it.
        below = 40 if t.name == "TB4" else 4
        p.checks.append({"kind": "text", "name": t.name, "box": (t.x, t.y, t.w, t.h),
                         "insets": t.insets, "size": t.size, "math": t.math, "wrap": t.wrap,
                         "below": below})
    return p


def groups_panel() -> Panel:
    """Groups whose children are placed in a child space: scaled, offset,
    nested and stretched."""
    p = Panel("groups", "Groups with a child coordinate space (SPEC §5.3, §9.4; #1142)")

    def child_boxes(g: Group, parent=(0.0, 0.0, 1.0, 1.0)) -> list:
        """The page boxes of a group's shapes: (name, rgb, box, line scale)."""
        ox, oy, sx, sy = parent
        gx, gy = ox + g.x * sx, oy + g.y * sy
        gsx, gsy = sx * g.w / g.ch[2], sy * g.h / g.ch[3]
        out = []
        for c in g.children:
            if isinstance(c, Group):
                out += child_boxes(c, (gx - g.ch[0] * gsx, gy - g.ch[1] * gsy, gsx, gsy))
            elif isinstance(c, Shape):
                out.append((c.name, c.stroke.rgb, (gx + (c.x - g.ch[0]) * gsx,
                                                   gy + (c.y - g.ch[1]) * gsy,
                                                   c.w * gsx, c.h * gsy), c.stroke.w))
        return out

    g1 = Group("G1 scaled 2x", 20, 40, 240, 160, (0, 0, 120, 80), (
        Shape("G1 rect", 0, 0, 120, 80, fill="DBEAFE", stroke=Stroke(1, "1D4ED8")),
        Shape("G1 ellipse", 10, 10, 40, 40, prst="ellipse", stroke=Stroke(1, "B91C1C")),
        Shape("G1 arrow", 60, 10, 50, 40, prst="line",
              stroke=Stroke(1, "15803D", tail=("triangle", "med", "med"))),
        TextBox("G1 text", 10, 58, 100, 14, "G1 text 9pt", 9, "111827"),
    ))
    g2 = Group("G2 offset", 290, 40, 120, 80, (1000, 2000, 120, 80), (
        Shape("G2 rect", 1000, 2000, 120, 80, stroke=Stroke(1, "7E22CE")),
        Shape("G2 ellipse", 1040, 2020, 40, 40, prst="ellipse", stroke=Stroke(1, "C2410C")),
    ))
    inner = Group("G3 inner, half scale", 130, 10, 100, 140, (0, 0, 200, 280), (
        Shape("G3 inner rect", 0, 0, 200, 280, fill="ECFCCB", stroke=Stroke(1, "4D7C0F")),
        Shape("G3 inner ellipse", 20, 40, 160, 160, prst="ellipse", stroke=Stroke(1, "BE185D")),
    ))
    g3 = Group("G3 nested", 20, 240, 240, 160, (0, 0, 240, 160), (
        Shape("G3 rect", 0, 0, 240, 160, stroke=Stroke(1, "0E7490")),
        inner,
    ))
    g4 = Group("G4 stretched x2", 290, 240, 240, 80, (0, 0, 120, 80), (
        Shape("G4 ellipse", 0, 0, 120, 80, prst="ellipse", stroke=Stroke(1, "A16207")),
        TextBox("G4 text", 10, 33, 100, 14, "G4 text 9pt", 9, "111827"),
    ))
    ref = TextBox("G0 text", 290, 140, 100, 14, "G0 text 9pt", 9, "111827")
    p.items += [g1, g2, g3, g4, ref,
                label("G1", 20, 204, "scaled 2x: chExt half of ext", 240),
                label("G2", 290, 124, "chOff (1000, 2000)", 120),
                label("G0", 290, 156, "the same text, not grouped", 200),
                label("G3", 20, 404, "nested: inner group at half scale", 240),
                label("G4", 290, 324, "stretched 2x across only", 240)]
    for g in (g1, g2, g3, g4):
        for name, rgb, box, w in child_boxes(g):
            if box[3] == 0 or name.endswith("arrow"):
                continue
            p.checks.append({"kind": "bbox", "name": name, "rgb": rgb, "box": box,
                             "grow": (w / 2, w / 2)})
            p.checks.append({"kind": "thickness", "name": name, "rgb": rgb,
                             "at": (box[0] + box[2] / 2, box[1]), "w": w})
    for name in ("G0", "G1", "G4"):
        p.checks.append({"kind": "word_width", "name": f"{name} text", "word": name})
    return p


def drawing_panels() -> list[Panel]:
    return ([geometry_panel(), strokes_panel()]
            + [line_ends_panel(w) for w in LINE_END_WIDTHS]
            + [text_boxes_panel(), text_math_panel(), groups_panel()])


def drawingml_pptx() -> None:
    slides = []
    for panel in drawing_panels():
        ids = SpIds()
        media: list = []
        shapes = "".join(p_item(moved(item, *PANEL_PPTX), ids, media) for item in panel.items)
        cap = p_text_box(TextBox("caption", 40, 10, 880, 24, panel.title, 16, "111827"),
                         ids, media, 40, 10)
        slides.append((slide_xml(cap + shapes), media))
    pptx_package(HERE / "pptx" / "drawingml.pptx", slides)


def drawingml_docx() -> None:
    """One document per panel (drawingml-<panel>.docx), so that a panel Word
    cannot lay out leaves the others measured."""
    for panel in drawing_panels():
        ids = DocPr()
        anchors = "".join(w_anchor(moved(item, *PANEL_DOCX), ids) for item in panel.items)
        body = (para(run(panel.title, '<w:b/><w:sz w:val="24"/>') + anchors,
                     '<w:spacing w:after="0"/>') + sect_pr(kind="nextPage"))
        docx_package(HERE / "docx" / f"drawingml-{panel.key}.docx", body, docx_styles(),
                     namespaces=WPG_NS)


# --- Block decorations in Word (#1144): a group behind the text ------------

DECO_LINE = 14.0  # exact lines, in points
DECO_PAD = 6.0  # the decoration's padding above and below the text
DECO_INDENT = 12.0  # the text's indent from the decoration's sides
DECO_FILL, DECO_STRIPE, DECO_EDGE = "DBEAFE", "1D4ED8", "93C5FD"
DECO_SHADE = "FEF3C7"  # the paragraphs' own shading in case D2
BODY_W = (PAGE_W - 2 * MARGIN) / 20  # 451.3pt
LINES_PER_PAGE = 49  # floor((841.9 - 144) / 14)


def decoration(name: str, w: float, h: float, x: float = 0, y: float = 0) -> Group:
    """The decoration: a light rounded box with a stripe on its left and a
    dashed edge, a group in its own child space of points."""
    return Group(name, x, y, w, h, (0, 0, w, h), (
        Shape(f"{name} box", 0, 0, w, h, prst="roundRect", adj=6000, fill=DECO_FILL,
              stroke=Stroke(0.75, DECO_EDGE, dash="dash")),
        Shape(f"{name} stripe", 0, 0, 4, h, fill=DECO_STRIPE, stroke=None),
    ))


@dataclass(frozen=True)
class DecoCase:
    """One decorated block. `parts` lists, for each decoration, the block
    line its anchor paragraph starts and how many lines it covers, with
    whether it is padded above and below. `extra_words` makes each line a
    sentence long enough to wrap, so the block is taller than its
    decoration was sized for."""

    tag: str
    title: str
    lines: int
    parts: tuple[tuple[int, int, bool, bool], ...]
    kind: str = "paragraphs"
    filler: int = 0
    extra_words: int = 0


DECO_CASES = [
    DecoCase("D0", "paragraph borders and shading, the control", 6, (), kind="borders"),
    DecoCase("D1", "a group behind the text, anchored at the first paragraph", 6,
             ((1, 6, True, True),)),
    DecoCase("D2", "a group behind text that has its own shading", 6,
             ((1, 6, True, True),), kind="shaded"),
    DecoCase("T1", "one-cell table, anchored in the cell, layoutInCell 1", 4,
             ((1, 4, True, True),), kind="table-cell"),
    DecoCase("T2", "one-cell table, anchored in the cell, layoutInCell 0", 4,
             ((1, 4, True, True),), kind="table-cell-out"),
    DecoCase("T3", "one-cell table, anchored at the paragraph before", 4,
             ((1, 4, True, True),), kind="table-before"),
    DecoCase("T4", "one-cell table, in the cell, from the margin", 4,
             ((1, 4, True, True),), kind="table-margin"),
    DecoCase("S1", "split block, a decoration per part", 10,
             ((1, 4, True, False), (5, 6, False, True)), filler=LINES_PER_PAGE - 4),
    DecoCase("S2", "split block, one decoration for the whole", 10,
             ((1, 10, True, True),), filler=LINES_PER_PAGE - 4),
    DecoCase("R1", "decoration for six lines, the text takes more", 6,
             ((1, 6, True, True),), extra_words=18),
    DecoCase("R2", "split planned after line 4, two lines more before", 10,
             ((1, 4, True, False), (5, 6, False, True)), filler=LINES_PER_PAGE - 2),
]


def deco_height(n: int, top: bool, bottom: bool) -> float:
    return n * DECO_LINE + (DECO_PAD if top else 0) + (DECO_PAD if bottom else 0)


def decorations() -> None:
    """Decorated blocks in Word: what the block decorations of the M6 plan
    write, one file per case (decorations-<case>.docx), so that one Word
    cannot lay out leaves the others measured. Every line is an exact 14pt
    line, one per paragraph, without widow control, so the lines fall where
    the decorations were sized for. Each file starts with a reference line
    (`PAGE...`) at the top of the body."""
    exact = (f'<w:spacing w:before="0" w:after="0" w:line="{round(DECO_LINE * 20)}" '
             'w:lineRule="exact"/>')
    plain = f"<w:widowControl w:val=\"0\"/>{exact}"
    pad = round(DECO_PAD * 20)
    ind = f'<w:ind w:left="{round(DECO_INDENT * 20)}" w:right="{round(DECO_INDENT * 20)}"/>'

    def block_line(case: DecoCase, k: int, anchors: str = "", inner: bool = False) -> str:
        """Line k (from 1) of the block, with the space above the first and
        below the last (outside a table, whose cell margins pad it)."""
        before = pad if k == 1 and not inner else 0
        after = pad if k == case.lines and not inner else 0
        sp = (f'<w:spacing w:before="{before}" w:after="{after}" '
              f'w:line="{round(DECO_LINE * 20)}" w:lineRule="exact"/>')
        extra = (" " + filler(k, case.extra_words)) if case.extra_words else ""
        border = ""
        if case.kind == "shaded":
            border = f'<w:shd w:val="clear" w:color="auto" w:fill="{DECO_SHADE}"/>'
        if case.kind == "borders":
            edge = f'w:val="single" w:sz="6" w:space="4" w:color="{DECO_EDGE}"'
            border = (f'<w:pBdr><w:top {edge}/><w:left w:val="single" w:sz="24" w:space="4" '
                      f'w:color="{DECO_STRIPE}"/><w:bottom {edge}/><w:right {edge}/></w:pBdr>'
                      f'<w:shd w:val="clear" w:color="auto" w:fill="{DECO_FILL}"/>')
        text = f"{case.tag}L{k} line {k} of the block{extra}"
        return para(anchors + run(text), f'<w:widowControl w:val="0"/>{border}{sp}'
                    + ("" if inner else ind))

    for case in DECO_CASES:
        ids = DocPr()
        body = [para(run(f"PAGE{case.tag} reference line at the top of the body"), plain)]
        body.append(para(run(f"CASE{case.tag} {case.title}", "<w:b/>"), plain))
        for k in range(case.filler - 2 if case.filler else 1):
            body.append(para(run(f"{case.tag}F{k + 1} filler line {k + 1}"), plain))

        def anchors_at(k: int, rel_h: str = "column", layout_in_cell: bool = True,
                       dx: float = 0, dy: float = 0) -> str:
            out = ""
            for j, (start, n, top, bottom) in enumerate(case.parts):
                if start == k:
                    g = decoration(f"{case.tag} decoration {j + 1}", BODY_W,
                                   deco_height(n, top, bottom), dx, dy)
                    out += w_anchor(g, ids, behind=True, rel_h=rel_h, rel_v="paragraph",
                                    layout_in_cell=layout_in_cell)
            return out

        if case.kind in ("paragraphs", "borders", "shaded"):
            for k in range(1, case.lines + 1):
                body.append(block_line(case, k, anchors_at(k)))
        else:
            # A one-cell table as wide as the body, its cell padded as the
            # decoration is.
            before = ""
            dx, dy, rel_h, in_cell = -DECO_INDENT, -DECO_PAD, "column", True
            if case.kind == "table-cell-out":
                in_cell = False
            elif case.kind == "table-margin":
                rel_h, dx = "margin", 0
            elif case.kind == "table-before":
                before, dx, dy = anchors_at(1, "column", True, 0, DECO_LINE), 0, 0
            body.append(para(before + run(f"{case.tag}B the paragraph before the table"), plain))
            cell = "".join(
                block_line(case, k, anchors_at(k, rel_h, in_cell, dx, dy)
                           if case.kind != "table-before" else "", inner=True)
                for k in range(1, case.lines + 1))
            w = round(BODY_W * 20)
            mar = (f'<w:top w:w="{pad}" w:type="dxa"/><w:left w:w="{round(DECO_INDENT * 20)}" '
                   f'w:type="dxa"/><w:bottom w:w="{pad}" w:type="dxa"/>'
                   f'<w:right w:w="{round(DECO_INDENT * 20)}" w:type="dxa"/>')
            body.append(
                f'<w:tbl><w:tblPr><w:tblW w:w="{w}" w:type="dxa"/><w:tblInd w:w="0" w:type="dxa"/>'
                f'<w:tblLayout w:type="fixed"/><w:tblCellMar>{mar}</w:tblCellMar></w:tblPr>'
                f'<w:tblGrid><w:gridCol w:w="{w}"/></w:tblGrid><w:tr><w:tc><w:tcPr>'
                f'<w:tcW w:w="{w}" w:type="dxa"/></w:tcPr>{cell}</w:tc></w:tr></w:tbl>')
        body.append(para(run(f"{case.tag}A the paragraph after the block"), plain))
        body.append(sect_pr(kind="nextPage"))
        docx_package(HERE / "docx" / f"decorations-{case.tag}.docx", "".join(body),
                     docx_styles(), namespaces=WPG_NS)


# --- #1730: answer space (ruled lines, frames, what stands behind them) -----

SPACE_MATH = ('<m:oMathPara xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math">'
              '<m:oMathParaPr><m:jc m:val="centerGroup"/></m:oMathParaPr><m:oMath><m:r>'
              '<m:t>s=ut</m:t></m:r></m:oMath></m:oMathPara>')
RULE, FRAME, BEHIND = "1D4ED8", "DC2626", "FDE68A"


def answer_space() -> None:
    """Answer space as Folio writes it, a case on each page, which
    `measure_space.py` measures: ruled lines 454 twips apart with the rules
    in RULE (R*), a frame in FRAME with a filled shape BEHIND it, sent up
    by the frame's border and padding (4.5pt; A*), or by nothing (Z*), and
    frames around a display formula (F*). Each case's name starts its page
    and a line of 454 twips stands before and after it."""
    ids = DocPr()
    body: list[str] = []

    def edge(name: str, colour: str, space: int) -> str:
        return f'<w:{name} w:val="single" w:sz="4" w:space="{space}" w:color="{colour}"/>'

    def spacing(before: int, after: int, line: int, rule: str) -> str:
        return (f'<w:spacing w:before="{before}" w:after="{after}" w:line="{line}" '
                f'w:lineRule="{rule}"/>')

    def frame(space: int = 4) -> str:
        sides = "".join(edge(n, FRAME, space) for n in ("top", "left", "bottom", "right"))
        return f"<w:pBdr>{sides}</w:pBdr>"

    def start(name: str, after: int = 0) -> None:
        body.append(para(run(name), "<w:pageBreakBefore/>" + spacing(0, 0, 454, "exact")))
        body.append(para(run("before"), spacing(0, after, 454, "exact")))

    def end() -> None:
        body.append(para(run("after"), spacing(0, 0, 454, "exact")))

    def rules(name: str, space: int, line: int, content: str = "", between: bool = True,
              kinds: tuple[str, ...] = ("", "", "", "", "", "")) -> None:
        start(name)
        border = edge("bottom", RULE, space) + (edge("between", RULE, space) if between else "")
        for kind in kinds:
            least = "atLeast" if kind in ("math", "least") else "exact"
            ind = '<w:ind w:left="360" w:hanging="360"/>' if kind == "indent" else ""
            text = SPACE_MATH if kind == "math" else run(content) if content or kind else ""
            body.append(para(text, f"<w:pBdr>{border}</w:pBdr>{spacing(0, 0, line, least)}{ind}"))
        end()

    rules("R1", 1, 454)
    rules("R2", 0, 444)
    rules("R3", 0, 444, "text")
    rules("R4", 0, 444, "text", kinds=("", "least", "indent", "", "math", ""))
    rules("R5", 1, 424)
    rules("R6", 0, 444, between=False)

    def shape(height: float, up: float, left: float = 0) -> str:
        box = Group("behind", left, -up, 200, height, (0, 0, 200, height),
                    (Shape("behind box", 0, 0, 200, height, fill=BEHIND, stroke=None),))
        return w_anchor(box, ids, behind=True, rel_h="column", rel_v="paragraph")

    indent = '<w:ind w:left="90" w:right="90"/>'

    def framed(name: str, up: float, before: int, after: int, line: int, rule: str,
               text: str = "text", borders: str | None = None, second: bool = False) -> None:
        start(name, after)
        borders = frame() if borders is None else borders
        body.append(para(shape(60, up) + (run(text) if text else ""),
                         borders + spacing(before, 0, line, rule) + indent))
        if second:
            body.append(para("", borders + spacing(0, 0, 600, "exact") + indent))
        end()

    framed("A1", 4.5, 40, 60, 1417, "exact", text="")
    framed("A2", 4.5, 110, 60, 445, "atLeast", second=True)
    framed("Z0", 0, 0, 0, 445, "atLeast")
    framed("Z1", 0, 0, 0, 445, "exact")
    framed("Z2", 0, 0, 0, 240, "auto")
    framed("Z3", 0, 200, 0, 445, "atLeast")
    framed("Z4", 0, 200, 60, 445, "atLeast")
    framed("Z5", 0, 60, 200, 445, "atLeast")
    framed("Z6", 0, 200, 0, 445, "atLeast", borders="")
    framed("Z7", 0, 200, 60, 445, "atLeast", borders="")
    framed("Z8", 0, 200, 60, 445, "exact")
    framed("Z9", 0, 0, 0, 1417, "exact", text="")

    def cell(name: str, before: int, line: int, rule: str, content: list[str]) -> None:
        start(name)
        width = PAGE_W - 2 * MARGIN
        margins = "".join(f'<w:{n} w:w="80" w:type="dxa"/>'
                          for n in ("top", "left", "bottom", "right"))
        edges = "".join(edge(n, FRAME, 0) for n in ("top", "left", "bottom", "right"))
        inner = "".join(
            para((shape(60, 4.5, -4.5) if i == 0 else "") + c, spacing(before, 0, line, rule))
            for i, c in enumerate(content))
        body.append(
            f'<w:tbl><w:tblPr><w:tblW w:w="{width}" w:type="dxa"/>'
            f'<w:tblInd w:w="0" w:type="dxa"/><w:tblBorders>{edges}</w:tblBorders>'
            f'<w:tblLayout w:type="fixed"/><w:tblCellMar>{margins}</w:tblCellMar></w:tblPr>'
            f'<w:tblGrid><w:gridCol w:w="{width}"/></w:tblGrid><w:tr><w:tc><w:tcPr>'
            f'<w:tcW w:w="{width}" w:type="dxa"/></w:tcPr>{inner}</w:tc></w:tr></w:tbl>')
        end()

    cell("T1", 0, 445, "atLeast", [run("text"), SPACE_MATH, run("text")])
    cell("T2", 110, 445, "atLeast", [run("text")])

    def formula(name: str, ppr: str, math: str = SPACE_MATH) -> None:
        start(name)
        line = spacing(0, 0, 445, "atLeast")
        body.append(para(run("text"), frame() + line + indent))
        body.append(para(math, frame() + line + ppr))
        body.append(para(run("text"), frame() + line + indent))
        end()

    formula("F1", indent)
    formula("F2", indent + '<w:jc w:val="center"/>')
    formula("F3", '<w:ind w:left="180" w:right="180"/>')
    formula("F4", "")
    inline = SPACE_MATH[SPACE_MATH.index("<m:oMath>"):SPACE_MATH.index("</m:oMathPara>")].replace(
        "<m:oMath>",
        '<m:oMath xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math">')
    formula("F5", indent + '<w:jc w:val="center"/>', inline + run("\u200b"))
    body.append(sect_pr(kind="nextPage"))
    docx_package(HERE / "docx" / "answer-space.docx", "".join(body), docx_styles(),
                 namespaces=WPG_NS)


# --- The probe's self-test ------------------------------------------------
#
# probe-drawing.ps1 first exports these trivial files (in selftest/, apart
# from the fixtures the other probes open), so that a run shows
# within minutes whether Word and PowerPoint export at all, and which way.
# selftest-minimal.docx is packaged as every fixture here is (document,
# styles and settings only).


def selftest() -> None:
    body = para(run("Self-test: one paragraph of text.")) + sect_pr(kind="nextPage")
    docx_package(HERE / "selftest" / "selftest-minimal.docx", body, docx_styles())
    pptx_package(HERE / "selftest" / "selftest.pptx", [
        (slide_xml(caption(2, "Self-test: one text box.")), [])])


# --- §11.3: PowerPoint's sections -----------------------------------------


def sections() -> None:
    """Six slides in sections as Folio writes deck sections (#1016): an
    unnamed opening section (slide 1), "Forces" (slides 2 and 3), an empty
    section "Interlude", and "Energy" (slides 4 to 6). Each slide names the
    section it should be in, so the slide sorter shows whether a viewer
    kept them."""
    names = ["", "Forces", "Forces", "Energy", "Energy", "Energy"]
    slides = [
        (slide_xml(caption(2, f"Slide {i}: section {name or '(unnamed)'}")), [])
        for i, name in enumerate(names, start=1)
    ]
    pptx_package(
        HERE / "pptx" / "sections.pptx",
        slides,
        [
            ("", "{6A0F7B37-1D0E-4C55-9D2A-0B1E8E9A0001}", [1]),
            ("Forces", "{6A0F7B37-1D0E-4C55-9D2A-0B1E8E9A0002}", [2, 3]),
            ("Interlude", "{6A0F7B37-1D0E-4C55-9D2A-0B1E8E9A0003}", []),
            ("Energy", "{6A0F7B37-1D0E-4C55-9D2A-0B1E8E9A0004}", [4, 5, 6]),
        ],
    )


# --- #1402: effects on DrawingML groups ------------------------------------


def with_advance(xml: str, ms: int) -> str:
    """The slide moves on by itself after `ms` (`advTm`), as Folio writes a
    split slide that advances (`deck::transition`)."""
    return xml.replace("</p:clrMapOvr>", f'</p:clrMapOvr><p:transition advTm="{ms}"/>')


def first_ids(first: int) -> SpIds:
    """Shape ids from `first` on."""
    ids = SpIds()
    ids.n = first - 1
    return ids


GROUP_W, GROUP_H = 160.0, 120.0


def effect_group(name: str, x: float, y: float, rgb: str, size: float = 10) -> Group:
    """A group as Folio writes a drawing with `export-as: native`: shapes
    and a text box with an inline formula (`a14:m`, its picture as the
    fallback) in a child space at twice the group's size. Its id is the
    first `first_ids` gives; then the box, the ellipse, the arrow and the
    text box."""
    return Group(name, x, y, GROUP_W, GROUP_H, (0, 0, 2 * GROUP_W, 2 * GROUP_H), (
        Shape(f"{name} box", 0, 0, 320, 240, fill="F3F4F6", stroke=Stroke(2, rgb)),
        Shape(f"{name} ellipse", 20, 20, 120, 120, prst="ellipse", fill=rgb, stroke=None),
        Shape(f"{name} arrow", 170, 40, 120, 80, prst="line",
              stroke=Stroke(3, rgb, tail=("triangle", "med", "med"))),
        TextBox(f"{name} text", 20, 150, 280, 80, name, size, "111827", wrap=True,
                math="inline"),
    ))


def group_xml(g: Group, first: int, media: list) -> str:
    """A group on a slide whose id is `first` and whose children, at any
    depth, take the ids after it in document order (`p_item` numbers a
    group after its children)."""
    ids = first_ids(first)

    def item(it) -> str:
        if not isinstance(it, Group):
            return p_item(it, ids, media)
        spid = ids()
        children = "".join(item(c) for c in it.children)
        return (
            f'<p:grpSp><p:nvGrpSpPr><p:cNvPr id="{spid}" name="{escape(it.name)}"/>'
            "<p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>"
            f"<p:grpSpPr>{dml_xfrm(it.x, it.y, it.w, it.h, ch=it.ch)}</p:grpSpPr>"
            f"{children}</p:grpSp>"
        )

    return item(g)


def group_effects() -> None:
    """Effects on whole groups (#1402), each slide as Folio's planner would
    write them on a group if PowerPoint plays them as on a shape: entrances
    then exits (slide 1), the emphasis effects the planner uses (2), a swap
    of two copies of a group (3), a timed flipbook of groups (4), and
    slide 1 again with no `bldP` for the groups, as PowerPoint writes
    pictures (5). Each group's id is a multiple of 10, its children the
    next four ids."""
    slides = []
    colours = ["2563EB", "DC2626", "16A34A", "CA8A04", "9333EA"]

    def entrances_exits(title: str, build_list: bool) -> tuple[str, list]:
        media: list = []
        shapes = caption(2, title)
        names = ["appear", "fade", "wipe", "fly", "zoom"]
        clicks = []
        for i, n in enumerate(names):
            spid = 10 * (i + 1)
            shapes += group_xml(effect_group(f"G {n}", 25 + i * 185, 200, colours[i]),
                                spid, media)
            clicks.append([[Effect(n, spid)]])
        for i, n in enumerate(names):
            clicks.append([[Effect(f"{n}-out", 10 * (i + 1))]])
        return slide_xml(shapes, timing(clicks, build_list=build_list)), media

    slides.append(entrances_exits("Groups: entrances, then exits (one per click)", True))

    # Slide 2: the emphasis effects of §10.2 that the planner writes.
    media: list = []
    shapes = caption(2, "Groups: emphasis (one per click)")
    clicks = []
    for i, (n, dur) in enumerate([("font-colour", 1000), ("bold-reveal", 500),
                                  ("grow", 1000), ("pulse", 500)]):
        spid = 10 * (i + 1)
        shapes += group_xml(effect_group(f"G {n}", 40 + i * 230, 200, colours[i], 12),
                            spid, media)
        clicks.append([[Effect(n, spid, dur=dur)]])
    slides.append((slide_xml(shapes, timing(clicks)), media))

    # Slide 3: a swap, as #1293 writes one for a shape: the group in view
    # fades out as its copy, just above it, fades in, in 0.3 s, on one click.
    media = []
    shapes = caption(2, "Groups: a swap of two copies (one click)")
    shapes += group_xml(effect_group("G before", 400, 200, "2563EB", 12), 10, media)
    shapes += group_xml(effect_group("G after", 400, 200, "DC2626", 12), 20, media)
    stage = [Effect("fade-out", 10, dur=300), Effect("fade", 20, dur=300)]
    slides.append((slide_xml(shapes, timing([[stage]])), media))

    # Slide 4: a timed flipbook of groups, as deck::flipbook writes one of
    # pictures: on the click, frame 1 appears as the state at `from`
    # disappears, then each frame "after previous", 500 ms apart.
    media = []
    shapes = caption(2, "Groups: a flipbook of 6 frames, 500 ms apart (one click)")
    n = 6
    for k in range(n + 1):
        g = effect_group(f"G frame {k}", 400, 200, colours[k % len(colours)], 12)
        # The ellipse moves along the box from frame to frame.
        ellipse = replace(g.children[1], x=20 + 160 * k / n)
        g = replace(g, children=(g.children[0], ellipse) + g.children[2:])
        shapes += group_xml(g, 10 * (k + 1), media)
    stages = [[Effect("appear", 10 * (k + 2), dur=500),
               Effect("appear-out", 10 * (k + 1), dur=500)] for k in range(n)]
    slides.append((slide_xml(shapes, timing([stages])), media))

    slides.append(entrances_exits("Groups: entrances, then exits, no bldP (one per click)",
                                  False))
    pptx_package(HERE / "pptx" / "group-effects.pptx", slides)


def group_children() -> None:
    """Effects on shapes inside a group (#1402), by their own ids, in a file
    of their own in case PowerPoint will not open one: a fade entrance of
    the ellipse, a font colour change of the text box, a wipe exit of the
    arrow, a grow of the box, then a fade exit of the whole group, one per
    click (slide 1); and the same on a group in a group (slide 2)."""
    slides = []
    media: list = []
    shapes = caption(2, "Shapes inside a group (one per click)")
    shapes += group_xml(effect_group("G", 300, 160, "2563EB", 12), 10, media)
    clicks = [[[Effect("fade", 12)]], [[Effect("font-colour", 14, dur=1000)]],
              [[Effect("wipe-out", 13)]], [[Effect("grow", 11, dur=1000)]],
              [[Effect("fade-out", 10)]]]
    slides.append((slide_xml(shapes, timing(clicks)), media))

    media = []
    shapes = caption(2, "Shapes inside a group in a group (one per click)")
    inner = replace(effect_group("G inner", 40, 40, "DC2626", 12), w=GROUP_W, h=GROUP_H)
    outer = Group("G outer", 300, 160, 2 * GROUP_W, 2 * GROUP_H,
                  (0, 0, 2 * GROUP_W, 2 * GROUP_H),
                  (Shape("G outer box", 0, 0, 2 * GROUP_W, 2 * GROUP_H, fill=None,
                         stroke=Stroke(1, "6B7280", dash="dash")), inner))
    # Ids: the outer group 10, its box 11, the inner group 12, then the
    # inner box 13, ellipse 14, arrow 15 and text box 16.
    shapes += group_xml(outer, 10, media)
    clicks = [[[Effect("fade", 14)]], [[Effect("font-colour", 16, dur=1000)]],
              [[Effect("fade-out", 12)]], [[Effect("fade-out", 10)]]]
    slides.append((slide_xml(shapes, timing(clicks)), media))
    pptx_package(HERE / "pptx" / "group-children.pptx", slides)


# --- #1325: how smoothly PowerPoint plays a flipbook ------------------------

FLIP_PLAY = 4000  # ms over which every flipbook plays
FLIP_COUNTS = [6, 8, 12, 20, 24, 40]  # frames: 667, 500, 333, 200, 167 and 100 ms apart
FLIP_X, FLIP_Y, FLIP_W, FLIP_H = 180, 240, 600, 120  # the frames' place, in points
FLIP_BALL = 30
FLIP_MARK = (40, 270, 60, 60)  # the square that tells the encodings apart
FLIP_ONE, FLIP_SPLIT = "2563EB", "16A34A"  # its colour: one slide, split slides
FLIP_BAR = ["DC2626", "CA8A04", "9333EA", "0891B2", "DB2777", "65A30D"]  # by count


def png(width: int, height: int, pixel) -> bytes:
    """An 8-bit RGB PNG whose pixel (x, y) is `pixel(x, y)`, (r, g, b)."""
    import struct
    import zlib

    def chunk(kind: bytes, data: bytes) -> bytes:
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    raw = b"".join(
        b"\0" + bytes(c for x in range(width) for c in pixel(x, y)) for y in range(height)
    )
    return (b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def flip_ball_x(k: int, n: int) -> float:
    """The ball's centre in frame k of n, from the frames' left edge."""
    return FLIP_BALL / 2 + (FLIP_W - FLIP_BALL) * k / n


def flip_frame(k: int, n: int, bar: str) -> bytes:
    """Frame k of n, a pixel to the point: a light strip with a grey track,
    a bar along its top in the colour of the count, and the red ball a
    k/n part of the way along the track."""
    cx, cy, r = flip_ball_x(k, n), FLIP_H / 2, FLIP_BALL / 2
    bar_rgb = tuple(int(bar[i:i + 2], 16) for i in (0, 2, 4))

    def pixel(x: int, y: int) -> tuple[int, int, int]:
        if y < 10:
            return bar_rgb
        if (x + 0.5 - cx) ** 2 + (y + 0.5 - cy) ** 2 <= r * r:
            return (255, 0, 0)
        if abs(y + 0.5 - cy) < 1.5:
            return (156, 163, 175)
        return (243, 244, 246)

    return png(FLIP_W, FLIP_H, pixel)


def flipbook() -> None:
    """A flipbook of n frames over 4 s for each count of FLIP_COUNTS (#1325),
    a red ball moving across a strip, in the two ways Folio writes one: on
    one slide, as deck::flipbook writes pictures (each frame appears "after
    previous" as the one before disappears, frame 1 an interval after the
    slide comes in, the slide moving on after 6 s), then as split slides, as Folio writes a
    flipbook of native drawings (a slide per state that moves on after
    4 s / n, the state at `from` first, the last after 2 s).
    A square on the left says which way (blue: one slide; green: split
    slides), and the bar along the top of each frame which count, so that
    probe-groups-flipbook.ps1 can read each frame of the video back."""
    slides = []
    frames = {n: [flip_frame(k, n, FLIP_BAR[i]) for k in range(n + 1)]
              for i, n in enumerate(FLIP_COUNTS)}

    def mark(rgb: str) -> str:
        return sp(3, "encoding", *FLIP_MARK, fill=rgb, line=None)

    def frame_pic(n: int, k: int, spid: int) -> tuple[str, tuple[str, str, bytes]]:
        rid = f"rId{k + 2}"
        return (pic(spid, f"frame {k}", FLIP_X, FLIP_Y, FLIP_W, FLIP_H, rid),
                (rid, f"flip{n}-{k}.png", frames[n][k]))

    for n in FLIP_COUNTS:
        interval = round(FLIP_PLAY / n)
        shapes = caption(2, f"One slide: {n} frames, {interval} ms apart") + mark(FLIP_ONE)
        media = []
        for k in range(n + 1):
            xml, m = frame_pic(n, k, 100 + k)
            shapes += xml
            media.append(m)
        # Each stage starts the longest `dur` of its effects after the one
        # before, so both carry the interval; the first waits an interval
        # too, so that the state at `from` is in view for one (#1325).
        stages = [[Effect("appear", 101 + k, dur=interval, delay=interval if k == 0 else 0),
                   Effect("appear-out", 100 + k, dur=interval, delay=interval if k == 0 else 0)]
                  for k in range(n)]
        xml = slide_xml(shapes, timing([stages], auto_first=True))
        slides.append((with_advance(xml, FLIP_PLAY + 2000), media))
    for n in FLIP_COUNTS:
        interval = round(FLIP_PLAY / n)
        for k in range(n + 1):
            title = (f"Split slides: {n} frames, {interval} ms apart" if k == 0
                     else f"Split slides: frame {k} of {n}")
            xml, m = frame_pic(n, k, 100)
            shapes = caption(2, title) + mark(FLIP_SPLIT) + xml
            advance = 2000 if k == n else interval
            slides.append((with_advance(slide_xml(shapes), advance), [m]))
    pptx_package(HERE / "pptx" / "flipbook.pptx", slides)


# --- #1728: where PowerPoint sets a line's baseline -------------------------


def line_spacing() -> None:
    """20pt text in five fonts at exact and relative line spacings, and list
    items with other margins and indents (#1728), to export as PDF."""
    ids = iter(range(2, 1000))

    def box(name: str, x: float, y: float, paras: str) -> str:
        return (
            f'<p:sp><p:nvSpPr><p:cNvPr id="{next(ids)}" name="{name}"/>'
            f'<p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm>'
            f'<a:off x="{emu(x)}" y="{emu(y)}"/><a:ext cx="{emu(150)}" cy="{emu(84)}"/>'
            f'</a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/></p:spPr>'
            f'<p:txBody><a:bodyPr wrap="square" lIns="0" tIns="0" rIns="0" bIns="0" anchor="t">'
            f'<a:noAutofit/></a:bodyPr><a:lstStyle/>{paras}</p:txBody></p:sp>'
        )

    def text(words: str, font: str, size: int) -> str:
        return (
            f'<a:r><a:rPr lang="en-GB" sz="{size}"><a:latin typeface="{font}"/></a:rPr>'
            f"<a:t>{words}</a:t></a:r>"
        )

    def line(words: str, font: str, spacing: str, before: int = 0, small: str = "") -> str:
        return (
            f'<a:p><a:pPr marL="0" indent="0"><a:lnSpc>{spacing}</a:lnSpc>'
            f'<a:spcBef><a:spcPts val="{before}"/></a:spcBef><a:buNone/></a:pPr>'
            + text(words, font, 2000)
            + (text(small, font, 1000) if small else "")
            + "</a:p>"
        )

    spacings = [(f"E{pt}", f'<a:spcPts val="{pt}00"/>') for pt in (16, 24, 30, 40)]
    spacings += [(f"P{pct}", f'<a:spcPct val="{pct}000"/>') for pct in (100, 150)]
    shapes = ""
    fonts = ["Source Serif 4", "Calibri", "Arial", "Cambria", "Times New Roman"]
    for row, font in enumerate(fonts):
        for column, (tag, spacing) in enumerate(spacings):
            name = f"{chr(65 + row)}{tag}"
            paras = (
                line(f"H{name}a", font, spacing)
                + line(f"H{name}b", font, spacing)
                + line(f"H{name}c", font, spacing, 600, "Hs")
            )
            shapes += box(name, 20 + column * 155, 10 + row * 88, paras)

    bullet = '<a:buFont typeface="Arial"/><a:buChar char="&#8226;"/>'
    number = '<a:buFont typeface="+mj-lt"/><a:buAutoNum type="arabicPeriod"/>'
    items = [
        (22, 0, None, bullet),
        (22, 0, 40, bullet),
        (40, -18, None, bullet),
        (0, 22, None, bullet),
        (22, 0, 30, bullet),
        (22, 0, 40, number),
    ]
    for column, (margin, indent, tab, marker) in enumerate(items):
        tag = f"L{chr(65 + column)}"
        stops = f'<a:tabLst><a:tab pos="{emu(tab)}" algn="l"/></a:tabLst>' if tab else ""
        item = (
            f'<a:p><a:pPr marL="{emu(margin)}" indent="{emu(indent)}"><a:lnSpc>'
            f'<a:spcPts val="2400"/></a:lnSpc>{marker}{stops}</a:pPr>'
            + text(f"{tag}one wrapping {tag}two words {tag}three", "Arial", 1600)
            + "</a:p>"
        )
        shapes += box(f"list{column}", 20 + column * 155, 450, item)
    pptx_package(HERE / "pptx" / "line-spacing.pptx", [(slide_xml(shapes), [])])


def main() -> None:
    columns_balance()
    baseline_grid()
    extended_block()
    numbering_gaps()
    effects()
    motion_chain()
    math_a14()
    drawingml_docx()
    drawingml_pptx()
    decorations()
    answer_space()
    selftest()
    sections()
    group_effects()
    group_children()
    flipbook()
    line_spacing()


if __name__ == "__main__":
    main()
