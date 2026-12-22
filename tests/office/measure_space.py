#!/usr/bin/env python3
"""Measures what Word drew of `docx/answer-space.docx` (#1730), from a PDF
of it. Needs PyMuPDF (`pip install pymupdf`). Usage:

    python tests/office/measure_space.py <pdf>

Prints for each case (a page) its words with their baselines, and each
line and filled shape with its colour and box, in points down the page.
"""

import sys

import pymupdf


def main() -> None:
    for page in pymupdf.open(sys.argv[1]):
        words = []
        for block in page.get_text("dict")["blocks"]:
            for line in block.get("lines", []):
                text = "".join(s["text"] for s in line["spans"]).strip()
                if text:
                    words.append((text, round(line["spans"][0]["origin"][1], 2)))
        print(" ".join(f"{t}@{y}" for t, y in words))
        seen = set()
        for d in page.get_drawings():
            colour = d.get("fill") or d.get("color")
            r = d["rect"]
            name = "".join(f"{round(c * 255):02X}" for c in colour) if colour else "none"
            line = f"  {name} x {r.x0:.2f}-{r.x1:.2f} y {r.y0:.2f}-{r.y1:.2f}"
            if line not in seen:
                print(line)
            seen.add(line)


if __name__ == "__main__":
    main()
