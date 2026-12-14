#!/usr/bin/env python3
"""Measures what an application drew of the DrawingML fixtures of issue
#1142 (`docx/drawingml-<panel>.docx`, `pptx/drawingml.pptx` and
`docx/decorations-<case>.docx`), from a PDF of the file it exported. Standard
library only, with Poppler's `pdftoppm` and `pdftotext` on PATH. Usage:

    python tests/office/measure.py <pdf> [<application>] [--json <out.json>]
    python tests/office/measure.py <probe-drawing.ps1 output directory>

The fixture is told by the PDF's text and the target by its page size; the
geometry and the checks come from `generate.py`. Pages are rendered at 600
dpi (1200 for line ends) and each shape found by its colour, which is
unique within the area searched. Text boxes and decorated blocks are
measured from the words' boxes that `pdftotext -bbox` gives. Every length
is in points.
"""

from __future__ import annotations

import json
import math
import re
import subprocess
import sys
from html import unescape
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import generate as g  # noqa: E402

DPI = 600
TOL = 0.75  # points: what counts as where it should be
PAGE_H = g.PAGE_H / 20

# DrawingML's preset dashes (ECMA-376 Part 1, 20.1.10.48), dash and gap
# lengths in line widths.
PRESET_DASHES = {
    "dot": [1, 3], "dash": [4, 3], "lgDash": [8, 3], "dashDot": [4, 3, 1, 3],
    "lgDashDot": [8, 3, 1, 3], "lgDashDotDot": [8, 3, 1, 3, 1, 3], "sysDash": [3, 1],
    "sysDot": [1, 1], "sysDashDot": [3, 1, 1, 1], "sysDashDotDot": [3, 1, 1, 1, 1, 1],
}


class Pdf:
    def __init__(self, path: Path) -> None:
        self.path = path
        self.words = self._words()

    def _words(self) -> list[tuple[int, float, float, float, float, str]]:
        html = subprocess.run(["pdftotext", "-bbox", str(self.path), "-"], capture_output=True,
                              check=True).stdout.decode("utf-8", "replace")
        m = re.search(r'<page width="([\d.]+)"', html)
        self.page_width = float(m.group(1)) if m else 0.0
        out = []
        for page, chunk in enumerate(html.split("<page ")[1:], start=1):
            for m in re.finditer(r'<word xMin="([\d.]+)" yMin="([\d.]+)" xMax="([\d.]+)" '
                                 r'yMax="([\d.]+)">([^<]*)</word>', chunk):
                x0, y0, x1, y1 = (float(v) for v in m.groups()[:4])
                out.append((page, x0, y0, x1, y1, unescape(m.group(5))))
        return out

    def render(self, page: int, box: tuple[float, float, float, float],
               dpi: int = DPI) -> "Image":
        """The area box (x, y, w, h) of a page."""
        s = dpi / 72
        x, y = max(0, int(box[0] * s)), max(0, int(box[1] * s))
        w, h = max(1, int(box[2] * s)), max(1, int(box[3] * s))
        data = subprocess.run(
            ["pdftoppm", "-f", str(page), "-l", str(page), "-r", str(dpi), "-x", str(x),
             "-y", str(y), "-W", str(w), "-H", str(h), str(self.path)],
            capture_output=True, check=True).stdout
        return Image(data, x / s, y / s, 72 / dpi)


class Image:
    """A PPM image of an area whose top left is (x, y) on the page and
    whose pixels are `step` points wide."""

    def __init__(self, data: bytes, x: float, y: float, step: float) -> None:
        fields = []
        pos = 0
        while len(fields) < 4:
            m = re.compile(rb"\s*(#[^\n]*\n\s*)*(\S+)").match(data, pos)
            fields.append(m.group(2))
            pos = m.end()
        self.w, self.h = int(fields[1]), int(fields[2])
        self.px = data[pos + 1:]
        self.x, self.y, self.step = x, y, step

    def at(self, i: int, j: int) -> tuple[int, int, int]:
        k = 3 * (j * self.w + i)
        return self.px[k], self.px[k + 1], self.px[k + 2]

    def mask(self, test) -> list[tuple[int, int]]:
        px, out = self.px, []
        for j in range(self.h):
            row = 3 * j * self.w
            for i in range(self.w):
                k = row + 3 * i
                if test(px[k], px[k + 1], px[k + 2]):
                    out.append((i, j))
        return out

    def page(self, i: float, j: float) -> tuple[float, float]:
        return self.x + i * self.step, self.y + j * self.step


def colour(rgb: str, tol: int = 60):
    r0, g0, b0 = int(rgb[0:2], 16), int(rgb[2:4], 16), int(rgb[4:6], 16)
    return lambda r, gg, b: abs(r - r0) + abs(gg - g0) + abs(b - b0) <= tol


def dark(r: int, gg: int, b: int) -> bool:
    return r + gg + b < 3 * 110


def bbox(img: Image, test) -> tuple[float, float, float, float] | None:
    pts = img.mask(test)
    if not pts:
        return None
    i0, i1 = min(p[0] for p in pts), max(p[0] for p in pts) + 1
    j0, j1 = min(p[1] for p in pts), max(p[1] for p in pts) + 1
    (x0, y0), (x1, y1) = img.page(i0, j0), img.page(i1, j1)
    return x0, y0, x1, y1


def fmt(v: float) -> str:
    return f"{v:+.2f}"


# --- The panels -------------------------------------------------------------


def panel_pages(pdf: Pdf) -> list[tuple[int, "g.Panel"]]:
    """The panels a PDF shows, each with its page, told by the first four
    words of its title anywhere on the page: the deck holds them all, a
    Word file one. A page with no title found is reported, not skipped."""
    pages: dict[int, list[str]] = {}
    for wd in pdf.words:
        pages.setdefault(wd[0], []).append(wd[5])
    out = []
    for page, words in sorted(pages.items()):
        text = " ".join(words)
        found = [p for p in g.drawing_panels() if " ".join(p.title.split()[:4]) in text]
        if found:
            out.append((page, found[0]))
        else:
            print(f"  page {page}: no panel's title found; not measured")
    return out


def panel_checks(pdf: Pdf, target: str) -> list[dict]:
    ox, oy = g.PANEL_PPTX if target == "pptx" else g.PANEL_DOCX
    results = []
    for page, panel in panel_pages(pdf):
        for c in panel.checks:
            r = {"panel": panel.key, "page": page, **{k: v for k, v in c.items()}}
            try:
                r.update(measure(pdf, page, c, ox, oy))
            except Exception as e:  # noqa: BLE001 - reported, not fatal
                r["error"] = f"{type(e).__name__}: {e}"
            results.append(r)
    return results


def measure(pdf: Pdf, page: int, c: dict, ox: float, oy: float) -> dict:
    kind = c["kind"]

    def area(x, y, w, h, margin=0.0):
        return (ox + x - margin, oy + y - margin, w + 2 * margin, h + 2 * margin)

    if kind == "bbox":
        x, y, w, h = c["box"]
        img = pdf.render(page, area(x, y, w, h, 8))
        got = bbox(img, colour(c["rgb"]))
        if got is None:
            return {"found": False}
        gx, gy = c["grow"]
        want = (ox + x - gx, oy + y - gy, ox + x + w + gx, oy + y + h + gy)
        d = [got[k] - want[k] for k in range(4)]
        return {"found": True, "delta": d, "ok": all(abs(v) <= TOL for v in d)}
    if kind == "corner":
        cx, cy = c["corner"]
        img = pdf.render(page, area(cx, cy, 20, 20))
        test = colour(c["rgb"])
        for n in range(img.w):
            if test(*img.at(n, n)):
                d = n * img.step * math.sqrt(2)
                r = (d + c["w"] / 2) / (math.sqrt(2) - 1)
                return {"radius": r, "ok": abs(r - c["radius"]) <= 1.5}
        return {"radius": None, "ok": False}
    if kind == "samples":
        got = []
        for x, y, expect in c["points"]:
            img = pdf.render(page, area(x - 1, y - 1, 2, 2))
            found = bool(img.mask(colour(c["rgb"])))
            got.append(found == expect)
        return {"ok": all(got)}
    if kind == "area":
        x, y, w, h = c["box"]
        img = pdf.render(page, area(x, y, w, h, 2), 300)
        n = len(img.mask(colour(c["rgb"], 30)))
        a = n * img.step ** 2
        return {"area": a, "ratio": a / c["expected"], "ok": abs(a / c["expected"] - 1) < 0.03}
    if kind == "absent":
        filled = 0
        for x, y in c["points"]:
            img = pdf.render(page, area(x - 1, y - 1, 2, 2))
            filled += len(img.mask(colour(c["rgb"], 30))) > 0.5 * img.w * img.h
        return {"filled": filled, "ok": filled == 0}
    if kind == "fill_rule":
        def filled(p):
            img = pdf.render(page, area(p[0] - 1, p[1] - 1, 2, 2))
            return len(img.mask(colour(c["rgb"], 30))) > 0.5 * img.w * img.h
        inside, control = filled(c["inside"]), filled(c["control"])
        return {"inside_filled": inside, "control_filled": control,
                "rule": ("nonzero or separate fills" if inside else "even-odd")
                if control else "not filled"}
    if kind == "dash":
        (x0, y), (x1, _) = c["from"], c["to"]
        img = pdf.render(page, area(x0 - 6, y - 1, x1 - x0 + 12, 2))
        test = colour(c["rgb"], 150)
        j = img.h // 2
        runs, cur, start, ink = [], None, None, []
        for i in range(img.w):
            on = test(*img.at(i, j))
            ink.append(on)
            if on != cur:
                if cur is not None:
                    runs.append((cur, (i - start) * img.step))
                cur, start = on, i
        runs.append((cur, (img.w - start) * img.step))
        on_idx = [i for i, v in enumerate(ink) if v]
        if not on_idx:
            return {"found": False}
        first, last = img.page(on_idx[0], 0)[0], img.page(on_idx[-1] + 1, 0)[0]
        inner = [round(length / c["w"], 2) for on, length in runs[1:-1]]
        return {"found": True, "start": first - (ox + x0), "end": last - (ox + x1),
                "pattern": inner[:8]}
    if kind == "cap":
        (x0, y), (x1, _) = c["from"], c["to"]
        img = pdf.render(page, area(x0 - 10, y - 1, x1 - x0 + 20, 2))
        got = bbox(img, colour(c["rgb"]))
        return {"left": (ox + x0) - got[0], "right": got[2] - (ox + x1)}
    if kind == "join":
        ax, ay = c["apex"]
        img = pdf.render(page, area(ax - 10, ay - 10, 20, 20))
        got = bbox(img, colour(c["rgb"]))
        return {"beyond_apex": got[3] - (oy + ay)}
    if kind == "colour":
        x, y = c["point"]
        img = pdf.render(page, area(x - 1, y - 1, 2, 2))
        n = img.w * img.h
        avg = tuple(round(sum(img.px[3 * k + ch] for k in range(n)) / n) for ch in range(3))
        return {"rgb": avg, "ok": sum(abs(a - b) for a, b in zip(avg, c["expected"])) <= 30}
    if kind == "line_end":
        return line_end(pdf, page, c, ox, oy)
    if kind == "text":
        return text_box(pdf, page, c, ox, oy)
    if kind == "thickness":
        x, y = c["at"]
        img = pdf.render(page, area(x - 0.5, y - 5, 1, 10))
        test = colour(c["rgb"], 90)
        i = img.w // 2
        rows = [j for j in range(img.h) if test(*img.at(i, j))]
        t = len(rows) * img.step
        return {"thickness": t, "ok": abs(t - c["w"]) <= 0.35}
    if kind == "word_width":
        ws = [w for w in pdf.words if w[0] == page and w[5] == c["word"]]
        return {"width": ws[0][3] - ws[0][1]} if ws else {"found": False}
    raise ValueError(kind)


def line_end(pdf: Pdf, page: int, c: dict, ox: float, oy: float) -> dict:
    """The head at the end of a horizontal line: its width across the line,
    its length back from its tip, and where its tip is against the line's
    end point, from the columns of dark pixels."""
    (x0, y), (x1, _) = c["from"], c["to"]
    img = pdf.render(page, (ox + x1 - 18, oy + y - 10, 28, 20), 1200)
    cols = []
    for i in range(img.w):
        rows = [j for j in range(img.h) if dark(*img.at(i, j))]
        cols.append(rows[-1] - rows[0] + 1 if rows else 0)
    inked = [i for i, n in enumerate(cols) if n]
    if not inked:
        return {"found": False}
    # The line itself, at the left of the area, which starts 18pt before the
    # line's end point, where only the line is drawn.
    lead = sorted(cols[inked[0] + 4:inked[0] + 40]) or [cols[inked[0]]]
    body = lead[len(lead) // 2]
    tip = inked[-1]
    # The head is the run of columns wider than the line around its widest
    # column (the last of them), less the taper of its point.
    peak = max(range(len(cols)), key=lambda i: (cols[i], i))
    start = peak
    while start > 0 and cols[start - 1] > 1.5 * body:
        start -= 1
    if cols[peak] <= 1.5 * body:
        start = tip + 1
    s = img.step
    return {
        "found": True,
        "line": body * s,
        "width": cols[peak] * s,
        "length": (tip + 1 - start) * s,
        "tip": img.page(tip + 1, 0)[0] - (ox + x1),
    }


def text_box(pdf: Pdf, page: int, c: dict, ox: float, oy: float) -> dict:
    x, y, w, h = c["box"]
    bx, by = ox + x, oy + y
    words = [wd for wd in pdf.words
             if wd[0] == page and bx - 4 <= wd[1] <= bx + w + 4
             and by - 4 <= wd[2] <= by + h + c["below"]]
    out: dict = {"words": " ".join(wd[5] for wd in words)}
    img = pdf.render(page, (bx, by, w, h), 150)
    red = len(img.mask(lambda r, gg, b: r > 180 and gg < 140 and b < 140)) * img.step ** 2
    out["fallback_picture"] = red > 20
    first = [wd for wd in words if wd[5] == c["name"]]
    if first:
        f = first[0]
        out["first_x"] = f[1] - (bx + c["insets"][0])
        out["first_top"] = f[2] - (by + c["insets"][1])
        tops = sorted({round(wd[2]) for wd in words})
        lines = [tops[0]]
        for t in tops[1:]:
            if t - lines[-1] > c["size"] * 0.6:
                lines.append(t)
        out["lines"] = len(lines)
        out["bottom_past_box"] = max(wd[4] for wd in words) - (by + h)
    return out


# --- Decorations ------------------------------------------------------------


def decoration_checks(pdf: Pdf) -> list[dict]:
    results = []
    words = {wd[5]: wd for wd in pdf.words}
    left, right = g.MARGIN / 20, g.MARGIN / 20 + g.BODY_W
    off = None
    for case in g.DECO_CASES:
        if f"CASE{case.tag}" not in words:
            continue  # a case of another file
        ref = words.get(f"PAGE{case.tag}")
        if ref is not None:
            off = ref[2] - g.MARGIN / 20  # glyph box top below its line's top
        lines = [words.get(f"{case.tag}L{k}") for k in range(1, case.lines + 1)]
        if any(wd is None for wd in lines) or off is None:
            results.append({"case": case.tag, "error": "lines not found"})
            continue
        r = {"case": case.tag, "title": case.title,
             "pages": sorted({wd[0] for wd in lines}),
             "lines_per_page": [sum(1 for wd in lines if wd[0] == p)
                                for p in sorted({wd[0] for wd in lines})]}
        parts = case.parts or ((1, case.lines, True, True),)
        r["parts"] = []
        tail = words.get(f"{case.tag}A")
        for start, n, top, bottom in parts:
            first, last = lines[start - 1], lines[start + n - 2]
            nxt = lines[start + n - 1] if start + n - 1 < case.lines else tail
            part: dict = {"lines": f"{start}-{start + n - 1}", "page": first[0]}
            want_top = first[2] - off - (g.DECO_PAD if top else 0)
            # The part ends where the text after it starts (which a longer
            # text moves down), or with its last line where a page ends it.
            if nxt is not None and nxt[0] == first[0]:
                want_bottom = nxt[2] - off
            elif last[0] == first[0]:
                want_bottom = last[2] - off + g.DECO_LINE + (g.DECO_PAD if bottom else 0)
            else:
                want_bottom = None
                part["lines_cross_page"] = True
            height = (want_bottom if want_bottom is not None else PAGE_H) - want_top
            # 20pt around, less than the space between two cases on a page.
            y0 = max(0.0, want_top - 20)
            band = (left - 20, y0, right - left + 40, min(height + 40, PAGE_H - y0 - 0.5))
            img = pdf.render(first[0], band, 300)
            # The fill, and the stripe that covers its left edge.
            fill, stripe = colour(g.DECO_FILL, 25), colour(g.DECO_STRIPE, 60)
            got = bbox(img, lambda r, gg, b: fill(r, gg, b) or stripe(r, gg, b))
            if got is None:
                part["found"] = False
            else:
                part.update({"found": True, "left": got[0] - left, "right": got[2] - right,
                             "top": got[1] - want_top})
                if want_bottom is None:
                    part["bottom_on_page"] = got[3]
                else:
                    part["bottom"] = got[3] - want_bottom
            r["parts"].append(part)
        if case.kind == "shaded":
            # Which is drawn on top between the text's indents, where both the
            # group's fill and the paragraphs' shading lie: spots at the end of
            # each line, clear of its words, each read as the colour it is
            # close to, if either.
            seen = []
            for wd in lines:
                x = right - g.DECO_INDENT - 10
                y = wd[2] - off + g.DECO_LINE / 2
                if any(o[0] == wd[0] and o[1] - 2 <= x <= o[3] + 2 and o[2] - 2 <= y <= o[4] + 2
                       for o in pdf.words):
                    continue
                img = pdf.render(wd[0], (x - 1, y - 1, 2, 2), 300)
                n = img.w * img.h
                avg = [sum(img.px[3 * k + ch] for k in range(n)) / n for ch in range(3)]

                def dist(rgb: str) -> float:
                    return sum(abs(v - int(rgb[2 * i:2 * i + 2], 16)) for i, v in enumerate(avg))

                d_shade, d_fill = dist(g.DECO_SHADE), dist(g.DECO_FILL)
                seen.append("the shading" if d_shade <= 60 and d_shade < d_fill else
                            "the group" if d_fill <= 60 else "neither colour")
            r["on_top"] = (seen[0] if seen and len(set(seen)) == 1
                           else f"not one colour: {', '.join(seen) or 'no clear spot'}")
        results.append(r)
    return results


# --- Report -----------------------------------------------------------------


def report(results: list[dict], fixture: str, app: str) -> None:
    print(f"{fixture} ({app})")
    if fixture.endswith(": decorations"):
        for r in results:
            if "error" in r:
                print(f"  {r['case']}: {r['error']}")
                continue
            print(f"  {r['case']} {r['title']}: lines on pages {r['pages']} "
                  f"({', '.join(map(str, r['lines_per_page']))})")
            if "on_top" in r:
                print(f"    between the text's indents: {r['on_top']} on top")
            for p in r["parts"]:
                if not p.get("found"):
                    print(f"    lines {p['lines']}: no decoration found on page {p['page']}")
                    continue
                bottom = (f"bottom {fmt(p['bottom'])}" if "bottom" in p else
                          f"its lines cross a page; it ends {p['bottom_on_page']:.1f} from the "
                          f"page's top ({PAGE_H - g.MARGIN / 20:.1f} is the body's foot, "
                          f"{PAGE_H:.1f} the page's edge)")
                print(f"    lines {p['lines']} (page {p['page']}): decoration off by "
                      f"left {fmt(p['left'])}, right {fmt(p['right'])}, top {fmt(p['top'])}, "
                      + bottom)
        return
    panel = None
    for r in results:
        if r["panel"] != panel:
            panel = r["panel"]
            print(f"  {panel} (page {r['page']})")
        if "error" in r:
            print(f"    {r['name']}: ERROR {r['error']}")
            continue
        k = r["kind"]
        name = r["name"]
        if k == "bbox":
            if not r["found"]:
                print(f"    {name}: not found")
            else:
                d = ", ".join(fmt(v) for v in r["delta"])
                print(f"    {name}: box {'ok' if r['ok'] else 'OFF'} (l t r b {d})")
        elif k == "corner":
            rad = r["radius"]
            print(f"    {name}: corner radius {rad:.1f} (20 written)" if rad else
                  f"    {name}: corner not found")
        elif k == "samples":
            print(f"    {name}: direction {'ok' if r['ok'] else 'WRONG'}")
        elif k == "area":
            print(f"    {name}: filled area {r['ratio']:.3f} of a circle")
        elif k == "absent":
            print(f"    {name}: {'not filled' if r['ok'] else 'FILLED'}")
        elif k == "fill_rule":
            print(f"    {name}: {r['rule']}")
        elif k == "dash":
            if not r["found"]:
                print(f"    {name}: not found")
                continue
            key = name.removeprefix("dash ")
            want = PRESET_DASHES.get(key.split(",")[0])
            print(f"    {name}: {r['pattern']} widths"
                  + (f" (ECMA {want})" if want else "")
                  + f", ink from {fmt(r['start'])} to {fmt(r['end'])}")
        elif k == "cap":
            print(f"    {name}: beyond its ends by {r['left']:.2f} and {r['right']:.2f}")
        elif k == "join":
            print(f"    {name}: {r['beyond_apex']:.2f} beyond the apex")
        elif k == "colour":
            print(f"    {name}: {r['rgb']} (expected about {tuple(r['expected'])})")
        elif k == "line_end":
            if not r["found"]:
                print(f"    {name}: not found")
                continue
            w = r["w"]
            print(f"    {name}: width {r['width']:.2f} ({r['width'] / w:.1f} w), "
                  f"length {r['length']:.2f} ({r['length'] / w:.1f} w), tip {fmt(r['tip'])}")
        elif k == "text":
            extra = ""
            if "first_x" in r:
                extra = (f"first word at {fmt(r['first_x'])}, {fmt(r['first_top'])} from the "
                         f"inset corner, {r['lines']} lines, bottom {fmt(r['bottom_past_box'])} "
                         "past the box")
            if r.get("math"):
                extra += (", formula as the fallback picture" if r["fallback_picture"]
                          else ", no fallback picture")
            print(f"    {name}: {extra}; text {r['words'][:90]!r}")
        elif k == "thickness":
            print(f"    {name}: line {r['thickness']:.2f} thick ({r['w']} written)")
        elif k == "word_width":
            print(f"    {name}: word {r.get('width', float('nan')):.2f} wide")


# Folio's head kinds and the DrawingML line end each would map to.
HEAD_TYPES = {"stealth": "stealth", "triangle": "triangle", "open": "arrow", "dot": "oval",
              "bar": None}
FAITHFUL = 0.10  # the largest relative difference in width or length that matches


def line_end_matches(results: list[dict]) -> list[dict]:
    """For each line width and Folio head kind, the DrawingML line end of
    the mapped type whose width and length come closest to Folio's head as
    the same application drew it, and how far off it is."""
    out = []
    for w in g.LINE_END_WIDTHS:
        ends = [r for r in results if r.get("kind") == "line_end" and r["w"] == w
                and r.get("found")]
        folio = {r["size"]: r for r in ends if r["type"] == "Folio"}
        for kind, typ in HEAD_TYPES.items():
            f = folio.get(kind)
            if f is None:
                continue
            best = None
            for r in ends:
                if r["type"] != typ:
                    continue
                err = max(abs(r["width"] / f["width"] - 1), abs(r["length"] / f["length"] - 1))
                if best is None or err < best[0]:
                    best = (err, r)
            m = {"w": w, "head": kind, "width": f["width"], "length": f["length"]}
            if best is not None:
                m.update({"type": typ, "size": best[1]["size"], "error": best[0],
                          "faithful": best[0] <= FAITHFUL})
            out.append(m)
    return out


def run(path: Path, app: str, out: Path | None) -> None:
    pdf = Pdf(path)
    if any(wd[5].startswith("PAGE") for wd in pdf.words[:5]):
        fixture, results = "decorations", decoration_checks(pdf)
    else:
        target = "pptx" if pdf.page_width > 700 else "docx"
        fixture, results = f"drawingml.{target}", panel_checks(pdf, target)
    report(results, f"{path.name}: {fixture}", app)
    matches = line_end_matches(results) if fixture != "decorations" else []
    if matches:
        print("  Folio's heads against the closest line end of their type "
              f"(faithful within {FAITHFUL:.0%} in width and length)")
        for m in matches:
            if "type" not in m:
                print(f"    {m['w']}pt {m['head']}: no line end type; drawn")
                continue
            print(f"    {m['w']}pt {m['head']} ({m['width']:.2f} x {m['length']:.2f}): "
                  f"{m['type']} {'/'.join(m['size'])} off by {m['error']:.0%}"
                  f" {'faithful' if m['faithful'] else 'drawn'}")
        results = results + [{"kind": "line_end_match", **m} for m in matches]
    if out is not None:
        out.write_text(json.dumps({"fixture": fixture, "application": app, "results": results},
                                  indent=1, default=list), encoding="utf-8")


def main() -> None:
    # Words read from the PDFs hold math and other letters a Windows console's
    # code page (cp1252) cannot print: write UTF-8, replacing what still fails.
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    args = sys.argv[1:]
    out = None
    if "--json" in args:
        i = args.index("--json")
        out = Path(args[i + 1])
        del args[i:i + 2]
    path = Path(args[0])
    if path.is_dir():
        # The output directory of probe-drawing.ps1: every PDF in it, with
        # the application from drawing.json; a JSON file beside each.
        probe = json.loads((path / "drawing.json").read_text(encoding="utf-8-sig"))
        if "word_way" in probe:
            way = probe["word_way"]
            if way and way.get("method") == "xps":
                print("Word exported to XPS only: its files are not measured here "
                      "(measure.py reads PDFs; convert the .xps files first)")
            print("Word's way of exporting: "
                  + (f"{way['method']}{', read-write' if way['read_write'] else ''}"
                     + (" (forced: none worked in the self-test)" if way.get("forced") else "")
                     if way else "none worked in the self-test"))
        for key, entry in probe["files"].items():
            if "timeout" in entry:
                print(f"  {key}: timeout after {entry['timeout']} s at {entry['step']}")
                for window in entry.get("windows") or []:
                    print(f"    window: {window}")
            elif "error" in entry:
                print(f"  {key}: error {entry['error']}")
            elif key.startswith("selftest"):
                print(f"  {key}: exported in {entry.get('export_seconds')} s"
                      + ("" if entry.get("wrote_file", entry.get("wrote_pdf"))
                         else ", but wrote no file"))
        print()
        for pdf in sorted(path.glob("*.pdf")):
            if pdf.name.startswith("selftest"):
                continue
            app = probe["files"].get(pdf.stem, {}).get("app", "unknown application")
            run(pdf, app, pdf.with_suffix(".measure.json"))
            print()
        return
    run(path, args[1] if len(args) > 1 else "unknown application", out)

if __name__ == "__main__":
    main()
