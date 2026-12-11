#!/usr/bin/env python3
"""Builds the example documents of #121 at several `balance-weight` values
and sets their pages side by side, one PNG per document, a column per
weight.

Run from the repository root after `cargo build --bin folio`:

    python3 docs/notes/121/build.py [weight ...]

Needs Poppler's `pdftoppm` and Pillow. Each example is copied to a
temporary directory, its `weight.fsty` rewritten for each weight, and
built with `target/debug/folio`; nothing in the repository changes but
the PNGs in `docs/notes/121/`.
"""

import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parents[3]
HERE = Path(__file__).resolve().parent
FOLIO = ROOT / "target" / "debug" / "folio"
FONT = ROOT / "crates" / "folio-fonts" / "bundled" / "SourceSans3-Regular.otf"
BOLD = ROOT / "crates" / "folio-fonts" / "bundled" / "SourceSans3-Bold.otf"
EXAMPLES = ["glossary", "notes", "headings"]
# 1: any widow, orphan or broken keep costs more than a line of
# unevenness (the initial value). 150: a widow or orphan costs as much as
# a whole line of unevenness. 400: under half a line of unevenness costs
# more than a widow or orphan (where the notes example changes). 20000:
# unevenness costs more than a broken keep too.
WEIGHTS = ["1", "150", "400", "20000"]
DPI = 70
GAP = 24


def build(example: str, weight: str, work: Path) -> list[Image.Image]:
    """The pages of `example` at `weight`, as images."""
    project = work / f"{example}-{weight}"
    shutil.copytree(HERE / "examples" / example, project, ignore=shutil.ignore_patterns("out"))
    (project / "weight.fsty").write_text(
        "// The weight under comparison; build.py writes it for each build.\n"
        f".set, page.glossary {{ balance-weight: {weight}; }}\n"
    )
    subprocess.run(
        [str(FOLIO), "build", "--root", str(project)],
        check=True,
        capture_output=True,
    )
    prefix = project / "page"
    subprocess.run(
        ["pdftoppm", "-r", str(DPI), "-png", str(project / "out" / "main.pdf"), str(prefix)],
        check=True,
    )
    return [Image.open(p).convert("RGB") for p in sorted(project.glob("page-*.png"))]


def compose(example: str, columns: list[tuple[str, list[Image.Image]]]) -> Image.Image:
    """The pages of each weight in a column, pages down, a label on top."""
    font = ImageFont.truetype(str(BOLD), 22)
    small = ImageFont.truetype(str(FONT), 16)
    width = max(p.width for _, pages in columns for p in pages)
    height = max(p.height for _, pages in columns for p in pages)
    rows = max(len(pages) for _, pages in columns)
    top = 70
    sheet = Image.new(
        "RGB",
        (GAP + len(columns) * (width + GAP), top + rows * (height + GAP)),
        "#d9d9d9",
    )
    draw = ImageDraw.Draw(sheet)
    for i, (weight, pages) in enumerate(columns):
        x = GAP + i * (width + GAP)
        draw.text((x, 12), f"balance-weight: {weight}", fill="black", font=font)
        draw.text((x, 40), f"{example}, {len(pages)} page(s)", fill="#333333", font=small)
        for j, page in enumerate(pages):
            sheet.paste(page, (x, top + j * (height + GAP)))
    return sheet


def main() -> None:
    weights = sys.argv[1:] or WEIGHTS
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        for example in EXAMPLES:
            columns = [(w, build(example, w, work)) for w in weights]
            out = HERE / f"{example}.png"
            compose(example, columns).save(out, optimize=True)
            print(f"wrote {out.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
