#!/usr/bin/env python3
"""Reports what Word and PowerPoint made of the fixtures, from what
probe-word.ps1 and probe-powerpoint.ps1 wrote to one output directory.
Standard library only. Usage:

    python tests/office/analyse.py <probe output directory>
    python tests/office/analyse.py <extended-block.pdf> [<application>]

For PowerPoint: how each effect of effects.pptx was read, before and after
a save; which branch each equation of math-a14.pptx took; and for each
slide of motion-chain.pptx, how far the ball in the video is from the
physical position. From what probe-groups-flipbook.ps1 wrote: the
effects of group-effects.pptx and group-children.pptx as written and as
PowerPoint read them, and for each flipbook of flipbook.pptx, in the video
and in the slide show, the frames that showed and the times between them.
For Word: the list labels and field results Word gave numbering-gaps.docx;
for each column set of columns-balance.docx and columns-end.docx,
the lines per column and the last baseline of each column on the set's
last page; and for baseline-grid.docx, the baseline of every line that starts a
paragraph or is off the 13pt grid, with its distance from the grid; for
extended-block.docx, the margins and columns of each section and the wrap
of each margin note as Word read them, and from the PDF Word exported, how
far the body and the extended block reach and which of the block's lines
reach under each note. Given a PDF of extended-block.docx from another
application (LibreOffice), it reports the last of these alone. Reading a
PDF needs Poppler's `pdftotext` on PATH.
"""

from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import zipfile
from dataclasses import dataclass
from html import unescape
from pathlib import Path
from xml.etree import ElementTree

XPS = "{http://schemas.microsoft.com/xps/2005/06}"
LEFT, TEXT_WIDTH = 72.0, 595.3 - 144.0  # A4 with 1-inch margins, in points


@dataclass
class Run:
    page: int
    x: float
    y: float
    size: float
    text: str


@dataclass
class Line:
    page: int
    x: float
    y: float
    size: float
    text: str


def runs(path: Path) -> list[Run]:
    """Glyph runs with their origin in points. Word's XPS pages scale points
    to XPS units (1/96 in) once, on the outer canvas; origins are in points."""
    out = []
    with zipfile.ZipFile(path) as z:
        pages = sorted(
            (n for n in z.namelist() if re.fullmatch(r"Documents/1/Pages/\d+\.fpage", n)),
            key=lambda n: int(re.search(r"(\d+)\.fpage", n).group(1)),
        )
        for number, name in enumerate(pages, start=1):
            root = ElementTree.fromstring(z.read(name))
            for g in root.iter(f"{XPS}Glyphs"):
                text = g.get("UnicodeString", "")
                if text.startswith("{}"):
                    text = text[2:]
                out.append(
                    Run(number, float(g.get("OriginX")), float(g.get("OriginY")),
                        float(g.get("FontRenderingEmSize")), text)
                )
    return out


def lines(rs: list[Run], columns: int = 1, gap: float = 17.0) -> list[Line]:
    """Groups runs into lines by page, column and baseline."""
    width = (TEXT_WIDTH + gap) / columns
    groups: dict[tuple[int, int, float], list[Run]] = {}
    for r in rs:
        col = min(columns - 1, max(0, int((r.x - LEFT) // width)))
        key = (r.page, col, round(r.y, 1))
        groups.setdefault(key, []).append(r)
    out = []
    for (page, _col, y), members in sorted(groups.items(), key=lambda kv: (kv[0][0], kv[0][2], kv[0][1])):
        members.sort(key=lambda r: r.x)
        text = "".join(m.text for m in members).strip()
        if text:
            out.append(Line(page, members[0].x, y, max(m.size for m in members), text))
    return out


def find(ls: list[Line], marker: str) -> Line:
    for line in ls:
        if re.search(rf"(^|\s){re.escape(marker)}(\s|$)", line.text):
            return line
    raise KeyError(marker)


def columns_report(path: Path, cases: list[tuple[str, str, str | None, int]]) -> None:
    rs = runs(path)
    single = lines(rs)
    print(f"\n{path.name}")
    for name, first, end, n in cases:
        start = find(single, first)
        stop = find(single, end) if end else None
        # Lines of the set: between the set's first line and the line after it.
        def inside(r: Run) -> bool:
            after_start = (r.page, r.y) >= (start.page, start.y - 0.01)
            before_end = stop is None or (r.page, r.y) < (stop.page, stop.y - 0.01)
            return after_start and before_end

        set_lines = lines([r for r in rs if inside(r)], n)
        pages = sorted({line.page for line in set_lines})
        print(f"  {name}: {n} columns, pages {pages[0]}-{pages[-1]}")
        for page in pages:
            per_col = []
            width = (TEXT_WIDTH + 17.0) / n
            for c in range(n):
                col = [
                    line for line in set_lines
                    if line.page == page and min(n - 1, int((line.x - LEFT) // width)) == c
                ]
                last = max((line.y for line in col), default=float("nan"))
                per_col.append(f"col {c + 1}: {len(col):2d} lines, last baseline {last:7.2f}pt")
            print(f"    page {page}: " + "; ".join(per_col))


GRID = 13.0
TOLERANCE = 0.15


def grid_report(path: Path) -> None:
    rs = runs(path)
    print(f"\n{path.name} (grid pitch {GRID}pt)")
    # Lines in the two-column section are grouped per column.
    ls_single = lines(rs)
    ref = find(ls_single, "P1A1")
    print(f"  reference: first body baseline {ref.y:.2f}pt on page {ref.page}")
    cols_start = find(ls_single, "CL1")
    cols_end = find(ls_single, "COLEND")
    for page in sorted({r.page for r in rs}):
        page_runs = [r for r in rs if r.page == page]
        in_cols = [r for r in page_runs
                   if (r.page, r.y) >= (cols_start.page, cols_start.y - 0.01)
                   and (r.page, r.y) <= (cols_end.page, cols_end.y + 0.01)]
        rest = [r for r in page_runs if r not in in_cols]
        ls = sorted(lines(rest) + lines(in_cols, 2), key=lambda line: (line.y, line.x))
        print(f"  page {page}")
        for line in ls:
            off = (line.y - ref.y) % GRID
            if off > GRID / 2:
                off -= GRID
            # XPS origins are rounded to 0.1pt.
            if not re.match(r"[A-Z][A-Z0-9]+\b", line.text) and abs(off) <= TOLERANCE:
                continue  # continuation lines on the grid: not printed
            col = " (right column)" if line.x > LEFT + TEXT_WIDTH / 2 else ""
            mark = "on grid" if abs(off) <= TOLERANCE else "OFF GRID"
            print(f"    {line.y:7.2f}pt  {off:+6.2f}  {line.size:5.2f}pt  {mark:8}  "
                  f"{line.text[:24]}{col}")


def numbering_report(path: Path) -> None:
    data = json.loads(path.read_text(encoding="utf-8-sig"))
    n = data["files"]["numbering-gaps"]
    print(f"\nnumbering-gaps.docx (Word {data['word']})")
    for key in ("labels_as_opened", "labels_after_update"):
        labels = n[key]

        def shown(x: dict) -> str:
            # List paragraphs have a list label; captions show their field
            # results as text ("Figure 1.4 expected 1.4").
            return x["label"] or x["text"].split()[1]

        wrong = [f"{shown(x)!r} for {x['expected']!r} ({x['text'][:20]}...)"
                 for x in labels if shown(x) != x["expected"]]
        print(f"  {key}: {len(labels) - len(wrong)} of {len(labels)} as expected"
              + (": " + "; ".join(wrong) if wrong else ""))
    for key in ("fields_as_opened", "fields_after_update"):
        print(f"  {key}: " + " ".join(f["result"] for f in n[key]))
    for case in ("end-of-previous", "start-of-next"):
        r = n[f"insert_{case}"]
        print(f"  question inserted at the {case.replace('-', ' ')} instance: "
              f"gets {r['inserted']}, question 4 then shows {r['question4']}")


# --- Extended blocks (extended-block.docx) -----------------------------------


@dataclass
class Word:
    page: int
    x0: float
    y0: float
    x1: float
    y1: float
    text: str


def pdf_words(path: Path) -> list[Word]:
    """The words of a PDF with their boxes in points, through Poppler's
    `pdftotext -bbox`."""
    html = subprocess.run(["pdftotext", "-bbox", str(path), "-"], check=True,
                          capture_output=True, encoding="utf-8").stdout
    out = []
    for number, page in enumerate(html.split("<page ")[1:], start=1):
        for m in re.finditer(r'<word xMin="([\d.]+)" yMin="([\d.]+)" xMax="([\d.]+)" '
                             r'yMax="([\d.]+)">([^<]*)</word>', page):
            x0, y0, x1, y1 = map(float, m.groups()[:4])
            out.append(Word(number, x0, y0, x1, y1, unescape(m.group(5))))
    return out


@dataclass
class Box:
    x0: float
    y0: float
    x1: float
    y1: float


def span(ws: list[Word]) -> Box:
    return Box(min(w.x0 for w in ws), min(w.y0 for w in ws),
               max(w.x1 for w in ws), max(w.y1 for w in ws))


def extended_report(pdf: Path, who: str) -> None:
    """For each case page of extended-block.docx: how far the body and the
    block reach, where the margin notes are, and which of the block's lines
    reach under note N2. Words of a note are its tag and the three words
    after it ("AN2 note line 3"); a line is the words of one baseline."""
    words = pdf_words(pdf)
    print(f"\n{pdf.name} ({who}); x and y in points from the page's top left")
    if not words:
        print("  no words with positions: this pdftotext gives no boxes (Poppler's -bbox)")
        return
    for page in sorted({w.page for w in words}):
        ws = sorted((w for w in words if w.page == page), key=lambda w: (round(w.y1), w.x0))
        case = next((w.text[4:] for w in ws if w.text.startswith("CASE")), None)
        if case is None:
            continue
        notes: dict[str, list[Word]] = {}
        text: list[Word] = []
        rows: dict[int, list[Word]] = {}
        for w in ws:
            rows.setdefault(round(w.y1), []).append(w)
        for row in rows.values():
            row.sort(key=lambda w: w.x0)
            i = 0
            while i < len(row):
                # A note's line is its tag, "note", "line" and a number; a
                # line of the block on the same baseline may interleave.
                if re.fullmatch(rf"{case}N\d", row[i].text):
                    rest = [w for w in row[i + 1:] if w.text in ("note", "line")
                            or w.text.isdigit()][:3]
                    notes.setdefault(row[i].text, []).extend([row[i], *rest])
                    row = [w for w in row if w not in rest]
                else:
                    text.append(row[i])
                i += 1

        found = {m: next((w for w in text if w.text == f"{case}{m}"), None) for m in ("X1", "P4")}
        missing = [m for m, w in found.items() if w is None]
        if missing:
            print(f"  case {case}: {', '.join(case + m for m in missing)} not on the page; skipped")
            continue
        top, foot = found["X1"].y0 - 0.5, found["P4"].y0 - 0.5
        body = span([w for w in text if w.y1 < top and not w.text.startswith("CASE")])
        block = [w for w in text if top <= w.y0 < foot]
        reach = span(block)
        print(f"  case {case}: body {body.x0:.1f}-{body.x1:.1f}, block {reach.x0:.1f}-"
              f"{reach.x1:.1f}, {reach.y0:.1f}-{reach.y1:.1f}")
        # A note's text over a line of the block can merge with it into one
        # word, hiding the note's tag.
        lost = [f"{case}N{n}" for n in (1, 2, 3) if f"{case}N{n}" not in notes]
        if lost:
            print(f"    {', '.join(lost)} not found: merged with the block's words?")
        for name, nws in sorted(notes.items()):
            b = span(nws)
            beside = [w for w in block if w.y1 > b.y0 and w.y0 < b.y1]
            under = sorted({round(w.y1) for w in beside if w.x1 > b.x0})
            clear = sorted({round(w.y1) for w in beside} - set(under))
            right = max((w.x1 for w in beside), default=float("nan"))
            print(f"    {name}: {b.x0:.1f}-{b.x1:.1f}, {b.y0:.1f}-{b.y1:.1f}; block lines "
                  f"beside it {len(clear) + len(under)}, reaching under it {len(under)}"
                  + (f" (furthest right {right:.1f})" if beside else ""))


WRAP = {0: "square", 1: "tight", 2: "through", 3: "in front of text", 4: "top and bottom",
        5: "behind text", 7: "inline"}


def extended_word(path: Path) -> None:
    """The sections and margin notes of extended-block.docx as Word read
    them through COM (probe-word.ps1)."""
    data = json.loads(path.read_text(encoding="utf-8-sig"))
    e = data["files"].get("extended-block")
    if e is None or "sections" not in e:
        return
    print(f"\nextended-block.docx (Word {data['word']}): sections")
    for s in e["sections"]:
        start = {0: "continuous", 2: "new page"}.get(s["start"], s["start"])
        print(f"  {s['index']:2}: page {s['page']}, {start}, margins {s['left']:.1f} and "
              f"{s['right']:.1f}pt, {s['columns']} column(s), from {s['first']}")
    print("  notes (top left of the box on the page)")
    for n in e["notes"]:
        error = n.get("position_error") or n.get("text_error")
        if "page_x" in n or "page_y" in n:
            x, y = n.get("page_x"), n.get("page_y")
            at = "at " + ", ".join("?" if v is None else f"{v:.1f}" for v in (x, y))
        elif "text_x" in n:  # written by an earlier probe
            at = f"text at {n['text_x']:.1f}, {n['text_y']:.1f}"
        else:
            at = "position unknown"
        if error:
            at += f" ({error})"
        print(f"    {n['name']:6} page {n['anchor_page']}, {WRAP.get(n['wrap'], n['wrap'])}, "
              f"{n['width']:.1f} x {n['height']:.1f}pt, {at}")


# --- PowerPoint ---------------------------------------------------------------

EFFECT_NAMES = {
    0: "custom path", 1: "appear", 2: "fly", 10: "fade", 22: "wipe", 48: "zoom",
    54: "change fill colour", 56: "change font colour", 59: "grow/shrink",
    60: "change line colour", 63: "bold flash", 65: "bold reveal", 75: "pulse",
}
TRIGGERS = {1: "on click", 2: "with previous", 3: "after previous"}


def effects_report(data: dict) -> None:
    deck = data["files"]["effects"]
    print(f"\neffects.pptx (PowerPoint build {data['powerpoint']})")
    if "open_error" in deck:
        print(f"  could not open: {deck['open_error']}")
        return
    for slide in deck["slides"]:
        print(f"  slide {slide['index']}")
        for e in slide["effects"]:
            kind = EFFECT_NAMES.get(e["type"], f"type {e['type']}")
            role = "exit" if e["exit"] else ""
            par = f", paragraph {e['paragraph']}" if e["paragraph"] else ""
            print(f"    {e['shape'][:14]:14} {kind} {role:4} {TRIGGERS[e['trigger']]}, "
                  f"{e['duration']}s{par}")

    def key(slides: list) -> list:
        return [[(e["shape"], e["type"], e["exit"], e["trigger"], e["paragraph"])
                 for e in s["effects"]] for s in slides]

    same = key(deck["slides"]) == key(deck["roundtrip_slides"])
    print(f"  saved again by PowerPoint and reopened: effects {'unchanged' if same else 'CHANGED'}")


def math_report(data: dict, out: Path) -> None:
    deck = data["files"]["math-a14"]
    print("\nmath-a14.pptx")
    copy = out / "math-a14.roundtrip.pptx"
    for slide in deck["slides"]:
        print(f"  slide {slide['index']}")
        for shape in slide["shapes"]:
            if shape["name"].startswith(("Equation", "Inline")):
                # msoFillPicture = 6: the fallback picture; otherwise the a14:m choice.
                branch = "fallback picture" if shape["fill"] == 6 else "a14:m (OMML)"
                print(f"    {shape['name']:16} {branch:18} text {shape['text'].strip()!r}")
        if copy.exists():
            with zipfile.ZipFile(copy) as z:
                xml = z.read(f"ppt/slides/slide{slide['index']}.xml").decode("utf-8")
            print(f"    saved again by PowerPoint: {len(re.findall('<a14:m[ >]', xml))} a14:m "
                  f"elements, {xml.count('<mc:Fallback')} fallbacks")


def read_bmp(path: Path) -> tuple[int, int, int, bytes]:
    data = path.read_bytes()
    offset = int.from_bytes(data[10:14], "little")
    width = int.from_bytes(data[18:22], "little", signed=True)
    height = int.from_bytes(data[22:26], "little", signed=True)
    bpp = int.from_bytes(data[28:30], "little")
    return width, height, bpp, data[offset:]


def ball_centre(path: Path) -> tuple[float, float] | None:
    """Centre of the red ball in a frame, in slide points (frames are 960 px
    wide for a 960pt slide)."""
    width, height, bpp, px = read_bmp(path)
    step = bpp // 8
    stride = (width * step + 3) // 4 * 4
    sx = sy = n = 0
    for row in range(abs(height)):
        y = abs(height) - 1 - row if height > 0 else row
        base = row * stride
        line = px[base:base + width * step]
        for x in range(0, width * step, step):
            b, g, r = line[x], line[x + 1], line[x + 2]
            if r > 180 and g < 90 and b < 90:
                sx += x // step
                sy += y
                n += 1
    if n < 50:
        return None
    scale = 960 / width
    return sx / n * scale, sy / n * scale


def motion_report(out: Path) -> None:
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import generate as g

    frames = sorted((out / "motion-frames").glob("*.bmp"))
    if not frames:
        return
    print("\nmotion-chain.pptx (video frames every 100 ms; each slide lasts 6 s)")
    w_pt, h_pt = g.SLIDE_W / g.EMU_PER_PT, g.SLIDE_H / g.EMU_PER_PT

    def to_pt(p: tuple[float, float]) -> tuple[float, float]:
        return g.START_X + p[0] * w_pt, g.START_Y + p[1] * h_pt

    def physical(tau: float) -> tuple[float, float]:
        t = min(max(tau, 0.0), g.PLAY) * g.T_FLIGHT / g.PLAY
        return to_pt(g.to_slide(*g.projectile(t)))

    def bez(ps: list, u: float) -> tuple[float, float]:
        a = (1 - u) ** 3, 3 * u * (1 - u) ** 2, 3 * u * u * (1 - u), u ** 3
        return (sum(k * p[0] for k, p in zip(a, ps)), sum(k * p[1] for k, p in zip(a, ps)))

    def model(n: int, paced: str | None):
        """Position at playback time tau when n chained segments of equal
        duration each move along their Bézier: at uniform speed along the
        curve, measured in points ("pt") or in path units, which are
        fractions of the slide's width and height ("units"); or uniformly in
        the Bézier parameter (None)."""
        segs = []
        for k in range(n):
            raw = g.bezier_points(g.T_FLIGHT * k / n, g.T_FLIGHT * (k + 1) / n)
            pts = [to_pt(bez(raw, i / 400)) for i in range(401)]
            metric = pts if paced == "pt" else [bez(raw, i / 400) for i in range(401)]
            cum = [0.0]
            for a, b in zip(metric, metric[1:]):
                cum.append(cum[-1] + ((b[0] - a[0]) ** 2 + (b[1] - a[1]) ** 2) ** 0.5)
            segs.append((pts, cum))

        def at(tau: float) -> tuple[float, float]:
            f = min(max(tau, 0.0), g.PLAY) / g.PLAY * n
            k = min(int(f), n - 1)
            frac = f - k
            pts, cum = segs[k]
            if paced is None:
                return pts[round(frac * 400)]
            target = frac * cum[-1]
            i = next((i for i, c in enumerate(cum) if c >= target), 400)
            return pts[i]

        return at

    def dist(a: tuple[float, float], b: tuple[float, float]) -> float:
        return ((a[0] - b[0]) ** 2 + (a[1] - b[1]) ** 2) ** 0.5

    positions = {int(f.stem): ball_centre(f) for f in frames}
    slides = [("1 path", 1), ("8 segments, relative to launch point", 8),
              ("8 segments, relative to segment start", 8), ("4 segments", 4),
              ("16 segments", 16)]
    for k, (title, n) in enumerate(slides):
        start = 6000 * k
        # The first frame of a slide can still show the previous one.
        samples = [(ms - start, positions[ms]) for ms in sorted(positions)
                   if start < ms < start + 6000 and positions[ms] is not None]
        if len(samples) < 10:
            print(f"  slide {k + 1}, {title}: ball found in only {len(samples)} frames")
            continue
        units = model(n, "units")
        # Fit the moment the animation starts (frames are 100 ms apart).
        lag = min(range(-100, 201, 5),
                  key=lambda lag: sum(dist(p, units((ms - lag) / 1000)) for ms, p in samples))
        models = (("physical", physical), ("uniform speed in path units", units),
                  ("uniform speed in points", model(n, "pt")))
        err = {name: [dist(p, f((ms - lag) / 1000)) for ms, p in samples
                      if 0 <= (ms - lag) / 1000 <= g.PLAY]
               for name, f in models}
        end = samples[-1][1]
        land = physical(g.PLAY)
        print(f"  slide {k + 1}, {title}: starts {lag} ms into the slide, rests "
              f"{dist(end, land):.0f}pt from the landing point; distance (max, mean) from")
        for name, e in err.items():
            if e:
                print(f"      {name:28} {max(e):6.1f}pt {sum(e) / len(e):6.1f}pt")


# --- #1402 and #1325: effects on groups, and flipbooks -----------------------

NODE_TRIGGERS = {"clickEffect": 1, "withEffect": 2, "afterEffect": 3}


def written_effects(deck: Path, index: int) -> tuple[list[tuple[str, str, int]], dict[int, str]]:
    """The effects a slide of a deck holds, in order: (preset class, node
    type, target shape id), and its shapes' names by id."""
    with zipfile.ZipFile(deck) as z:
        xml = z.read(f"ppt/slides/slide{index}.xml").decode("utf-8")
    names = {int(i): unescape(n) for i, n in re.findall(r'<p:cNvPr id="(\d+)" name="([^"]*)"', xml)}
    effects = [(cls, node, int(spid)) for cls, node, spid in re.findall(
        r'presetClass="(\w+)"[^>]*?nodeType="(\w+)">.*?<p:spTgt spid="(\d+)"', xml)]
    return effects, names


def groups_report(data: dict, out: Path) -> None:
    """How PowerPoint read the effects of group-effects.pptx and
    group-children.pptx against what they hold, before and after a save."""
    here = Path(__file__).resolve().parent
    for name in ("group-effects", "group-children"):
        deck = data["files"].get(name, {})
        print(f"\n{name}.pptx (PowerPoint build {data['powerpoint']})")
        if "error" in deck:
            print(f"  FAILED {deck['error']}")
        if "slides" not in deck:
            continue
        for slide in deck["slides"]:
            wrote, names = written_effects(here / "pptx" / f"{name}.pptx", slide["index"])
            read = slide["effects"]
            ok = len(read) == len(wrote)
            print(f"  slide {slide['index']}: {len(wrote)} effects written, {len(read)} read")
            for i, (cls, node, spid) in enumerate(wrote):
                want = f"{names.get(spid, spid)} {cls} {node}"
                if i >= len(read):
                    print(f"    {want:42} -> MISSING")
                    continue
                e = read[i]
                same = (e["shape"] == names.get(spid) and bool(e["exit"]) == (cls == "exit")
                        and e["trigger"] == NODE_TRIGGERS[node])
                ok &= same
                kind = EFFECT_NAMES.get(e["type"], f"type {e['type']}")
                group = f" in {e['group']}" if e.get("group") else ""
                print(f"    {want:42} -> {e['shape']}{group}: {kind}"
                      f"{' exit' if e['exit'] else ''}, {TRIGGERS.get(e['trigger'], e['trigger'])}, "
                      f"{e['duration']}s{'' if same else '  DIFFERS'}")
            print(f"    {'as written' if ok else 'NOT as written'}")
        if "roundtrip_slides" in deck:
            def key(slides: list) -> list:
                return [[(e["shape"], e["type"], e["exit"], e["trigger"]) for e in s["effects"]]
                        for s in slides]

            same = key(deck["slides"]) == key(deck["roundtrip_slides"])
            print(f"  saved again by PowerPoint and reopened: effects "
                  f"{'unchanged' if same else 'CHANGED'}")
        copy = out / f"{name}.roundtrip.pptx"
        if copy.exists():
            for slide in deck["slides"]:
                wrote, _ = written_effects(here / "pptx" / f"{name}.pptx", slide["index"])
                kept, _ = written_effects(copy, slide["index"])
                targets = [t for _, _, t in wrote]
                print(f"  slide {slide['index']}, the saved copy targets "
                      f"{'the same shape ids' if [t for _, _, t in kept] == targets else [t for _, _, t in kept]}")


def nearest(rgb: str, palette: dict[str, object], within: float = 80) -> object:
    """The palette entry whose colour is nearest to `rgb`, if within."""
    c = [int(rgb[i:i + 2], 16) for i in (0, 2, 4)]
    best, value = None, within
    for hexa, v in palette.items():
        p = [int(hexa[i:i + 2], 16) for i in (0, 2, 4)]
        d = sum((a - b) ** 2 for a, b in zip(c, p)) ** 0.5
        if d < value:
            best, value = v, d
    return best


def flipbook_report(data: dict, out: Path) -> None:
    """For each flipbook of flipbook.pptx, in the video and in the slide
    show: which frames showed, and how far apart they came in against the
    interval they were written with."""
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import generate as g

    csv = out / "flipbook-frames.csv"
    if csv.exists():
        fps = data.get("fps", 30)
        print(f"\nflipbook.pptx in the video ({fps} frames a second, so times to "
              f"{1000 / fps:.0f} ms)")
        marks = {g.FLIP_ONE: "one slide", g.FLIP_SPLIT: "split slides"}
        bars = dict(zip(g.FLIP_BAR, g.FLIP_COUNTS))
        runs: dict[tuple[str, int], list[tuple[float, int]]] = {}
        for line in csv.read_text(encoding="ascii").splitlines()[1:]:
            ms, mark, bar, left, right = line.split(",")
            way, n = nearest(mark, marks), nearest(bar, bars)
            if way is None or n is None or int(left) < 0:
                continue
            centre = (int(left) + int(right)) / 2 - g.FLIP_X
            k = round((centre - g.FLIP_BALL / 2) / (g.FLIP_W - g.FLIP_BALL) * n)
            runs.setdefault((way, n), []).append((float(ms), k))
        for way in ("one slide", "split slides"):
            for n in g.FLIP_COUNTS:
                flip_run(f"{way}, {n} frames", runs.get((way, n), []), n,
                         round(g.FLIP_PLAY / n))
    show = data.get("show")
    if not show or "log" not in show:
        if show and "error" in show:
            print(f"\nflipbook.pptx as a slide show: FAILED {show['error']}")
        return
    print("\nflipbook.pptx as a slide show (when each slide came in, by a stopwatch)")
    log = [(ms, pos) for ms, pos in show["log"]]
    came = {pos: ms for ms, pos in reversed(log)}  # the first time each slide came in
    ones = len(g.FLIP_COUNTS)
    for i, n in enumerate(g.FLIP_COUNTS, start=1):
        if i in came and i + 1 in came:
            print(f"  one slide, {n} frames: on screen {came[i + 1] - came[i]} ms "
                  f"(written to move on after {g.FLIP_PLAY + 2000} ms)")
    first = ones + 1
    for n in g.FLIP_COUNTS:
        interval = round(g.FLIP_PLAY / n)
        frames = [(came.get(first + k), k) for k in range(n + 1)]
        first += n + 1
        seen = [(ms, k) for ms, k in frames if ms is not None]
        flip_run(f"split slides, {n} frames", seen, n, interval)


def flip_run(title: str, samples: list[tuple[float, int]], n: int, interval: int) -> None:
    """The frames a run of n frames, `interval` ms apart, showed, and the
    times between them."""
    if not samples:
        print(f"  {title}: not found")
        return
    entered: dict[int, float] = {}
    order = []
    for ms, k in samples:
        if k not in entered:
            entered[k] = ms
            order.append(k)
    missing = [k for k in range(n + 1) if k not in entered]
    backwards = sum(1 for a, b in zip(order, order[1:]) if b < a)
    gaps = [entered[k + 1] - entered[k] for k in range(1, n) if k in entered and k + 1 in entered]
    line = f"  {title} ({interval} ms apart): {n + 1 - len(missing)} of {n + 1} frames seen"
    if missing:
        line += f", not seen {missing}"
    if backwards:
        line += f", {backwards} out of order"
    print(line)
    if gaps:
        mean = sum(gaps) / len(gaps)
        worst = max(abs(x - interval) for x in gaps)
        print(f"      between frames: mean {mean:.0f} ms, from {min(gaps):.0f} to {max(gaps):.0f} ms, "
              f"at most {worst:.0f} ms off")
    if 0 in entered and 1 in entered:
        # Frame 0 is in view one interval before frame 1 comes in (#1325).
        print(f"      frame 0 to frame 1: {entered[1] - entered[0]:.0f} ms (written {interval} ms)")
    if 1 in entered and n in entered:
        print(f"      frame 1 to frame {n}: {entered[n] - entered[1]:.0f} ms "
              f"(written {interval * (n - 1)} ms)")


def main() -> None:
    out = Path(sys.argv[1])
    if out.suffix == ".pdf":
        # A PDF of extended-block.docx from another application.
        extended_report(out, sys.argv[2] if len(sys.argv) > 2 else "PDF")
        return
    if (out / "powerpoint.json").exists():
        data = json.loads((out / "powerpoint.json").read_text(encoding="utf-8-sig"))
        effects_report(data)
        math_report(data, out)
        motion_report(out)
    if (out / "groups-flipbook.json").exists():
        data = json.loads((out / "groups-flipbook.json").read_text(encoding="utf-8-sig"))
        groups_report(data, out)
        flipbook_report(data, out)
    if not (out / "word.json").exists():
        return
    numbering_report(out / "word.json")
    columns_report(
        out / "columns-balance.xps",
        [
            ("set A (mid-page)", "A01", "ENDA", 2),
            ("set AW (set A, widow control off)", "AW01", "ENDAW", 2),
            ("set B (across a page break)", "B01", "ENDB", 2),
            ("set C (three columns, rule)", "C01", "ENDC", 3),
            ("set D (end of document, empty continuous section after)", "D01", None, 2),
        ],
    )
    columns_report(
        out / "columns-end.xps",
        [("set E (end of document, no section after)", "E01", None, 2)],
    )
    grid_report(out / "baseline-grid.xps")
    extended_word(out / "word.json")
    pdf = out / "extended-block.pdf"
    if not pdf.exists():
        print(f"\nno {pdf.name}: run probe-word.ps1 from this commit")
    elif shutil.which("pdftotext") is None:
        print(f"\n{pdf.name}: install Poppler's pdftotext to read it")
    else:
        extended_report(pdf, "Word")


if __name__ == "__main__":
    main()
