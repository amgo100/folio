"""Checks the PDFs that Folio writes for the test corpus in tests/corpus
(SPEC §11.1, issue #32): each must pass veraPDF's profile of the part of
PDF/UA it claims, PDF/UA-1 or PDF/UA-2 (`[output] pdf-standard`), and the
text that `pdftotext` extracts from it must be the document's text.

Usage:
    python tests/pdf/corpus.py [--verapdf CMD] [--pdftotext CMD] [--out DIR] [--ua2]

The script builds the corpus with `cargo test -p folio --test it pdf::`, which
writes each document's PDF and the text a reader should extract (its
paragraphs, one per line) into DIR (default: a temporary directory). CMD is
the veraPDF command line (default: `verapdf` on PATH) and the `pdftotext`
command (default: `pdftotext`, from Poppler). With --ua2 every project of
the corpus is built for PDF/UA-2, whatever its manifest says. Standard
library only. Exits with 1 if any document fails.

Text is compared as a reader would copy it: a soft hyphen (U+00AD) at the
end of a line, or on a line of its own (where Poppler puts the actual text of
a hyphen that a break inserted), joins the lines around it; a hyphen after a
letter at the end of a line joins it to the next without a space (the line
broke at an explicit hyphen); any other run of white space, including line
and page breaks, is one space. The expected text ends a line with a soft
hyphen where a page breaks inside a word, so its parts join across the notes
between them as in the extracted text.

The text of each formula drawn, quantities among them, stands between
the noncharacters U+FDD0 and U+FDD1 in the expected text. It is compared without white space,
inside it and next to it: `pdftotext` puts a space between glyphs by the
gap between them, and math layout spaces a formula's atoms by gaps, not by
space characters. The rest of the text is compared with its spaces, but for a word space
that raw mode leaves out where Poppler's default mode keeps it between the
same two words (see `separated_gaps`, #1186). An edge of an inline box is
marked as an empty formula, as its padding and border are a gap that
`pdftotext` may read as a space (#1631).
"""

import argparse
import difflib
import os
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
SHY = "\u00ad"  # soft hyphen
MATH_START = "\ufdd0"  # where a formula's text starts in the expected text
MATH_END = "\ufdd1"  # and where it ends


def build(out, ua2):
    env = dict(os.environ, FOLIO_PDF_OUT=out)
    tests = "pdf::"
    if ua2:
        env["FOLIO_PDF_UA2"] = "1"
        tests = "pdf::corpus_is_pdf_ua_1"
    subprocess.run(
        ["cargo", "test", "-p", "folio", "--test", "it", "--locked", "--quiet",
         tests],
        cwd=ROOT, env=env, check=True)


def part(path):
    """The part of PDF/UA the file claims, or 1 if it claims none."""
    with open(path, "rb") as f:
        return 2 if b"<pdfuaid:part>2</pdfuaid:part>" in f.read() else 1


def verapdf(command, path):
    """Returns (compliant, failed rules)."""
    result = subprocess.run(command + ["-f", f"ua{part(path)}", "--format", "xml", path],
                            capture_output=True, check=False)
    try:
        root = ET.fromstring(result.stdout)
        report = next(root.iter("validationReport"))
    except (ET.ParseError, StopIteration):
        sys.exit(f"veraPDF gave no report for {path}:\n"
                 + result.stderr.decode("utf-8", "replace"))
    failed = sorted({
        f"{rule.get('clause')}-{rule.get('testNumber')}"
        for rule in report.iter("rule") if rule.get("status") == "failed"
    })
    return report.get("isCompliant") == "true", failed


def extract(command, path):
    """The text pdftotext extracts, in content order, as a reader copies it."""
    result = subprocess.run(command + ["-raw", "-enc", "UTF-8", path, "-"],
                            capture_output=True, check=True)
    text = result.stdout.decode("utf-8")
    lines = text.replace("\f", "\n").split("\n")
    out = ""
    for line in lines:
        line = line.rstrip()
        if line.strip() == SHY:
            # Poppler puts the actual text of a hyphen at a break on a line
            # of its own.
            out = out.rstrip() + SHY
        elif out.endswith(SHY):
            if line.strip():
                out = out[:-1] + line.lstrip()
        elif re.search(r"\w-$", out):
            out += line.lstrip()
        else:
            out += " " + line
    return normalise(out.replace(SHY, ""))


def separated_gaps(command, path, marked):
    """The gaps between the words of the marked expected text, by index
    (the k-th gap is the k-th space of `marked`), that Poppler's default
    mode extracts as white space between the same two words, in the same
    place. Its raw mode, which the check reads for content order, starts a
    word only where the gap between two glyphs is wider than about 0.15 em
    and drops space glyphs: a justified space that shrinks below that, as a
    bold Source Serif space at full shrink does (0.214 em less a third,
    0.143 em), joins its words there although the PDF holds the space
    (#1186). The default mode takes the space glyph as a word break, so a
    gap it keeps has a space in the PDF; a space missing from the PDF joins
    the words in both modes. Words are matched in order (`difflib`), so a
    pair that the default mode separates elsewhere does not count here."""
    result = subprocess.run(command + ["-enc", "UTF-8", path, "-"],
                            capture_output=True, check=True)
    default = result.stdout.decode("utf-8").replace(SHY, "").split()
    expected = [unmarked(word) for word in marked.split(" ")]
    matcher = difflib.SequenceMatcher(None, expected, default, autojunk=False)
    gaps = set()
    for a, _, size in matcher.get_matching_blocks():
        gaps.update(range(a, a + size - 1))
    return frozenset(gaps)


def unmarked(text):
    return text.replace(MATH_START, "").replace(MATH_END, "")


def pattern(expected, separated=frozenset()):
    """A regular expression for the extracted text of the normalised,
    marked `expected`: white space as it is, but any or none inside a
    formula and next to one, and at the gaps `separated` holds, which the
    PDF separates by a space glyph that raw mode may not see
    ([`separated_gaps`]). No two white-space items stand side by side, so
    a text that does not match fails in linear time."""
    out = []
    gap = None  # the white space before the next character: None, " " or ""
    maths = False
    spaces = 0  # the spaces of `expected` so far: the next gap's index + 1
    for c in expected:
        if c in (MATH_START, MATH_END):
            maths = c == MATH_START
            gap = ""
        elif c.isspace():
            spaces += 1
            # Next to a formula (gap "") any white space may stand.
            gap = "" if maths or gap == "" else " "
        else:
            if maths and gap is None:
                gap = "" if out else None
            if gap == " " and spaces - 1 in separated:
                gap = ""
            if gap is not None:
                out.append(r"\s*" if gap == "" else r"\s+")
            out.append(re.escape(c))
            # The white space after it decides the next gap.
            gap = None
    if gap == "":
        out.append(r"\s*")
    return re.compile("".join(out))


def difference(marked, extracted, separated=frozenset()):
    """Where the extracted text stops matching the marked expected text:
    the end of the longest start of `marked` that matches a start of
    `extracted`, and the end of what it matches there."""
    lo, hi = 0, len(marked)
    while lo < hi:
        k = (lo + hi + 1) // 2
        if pattern(marked[:k], separated).match(extracted):
            lo = k
        else:
            hi = k - 1
    return lo, pattern(marked[:lo], separated).match(extracted).end()


def normalise(text):
    return " ".join(text.split())


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--verapdf", default="verapdf")
    parser.add_argument("--pdftotext", default="pdftotext")
    parser.add_argument("--out", help="where to write the PDFs (kept)")
    parser.add_argument("--ua2", action="store_true",
                        help="build every project for PDF/UA-2")
    args = parser.parse_args()
    verapdf_cmd = shlex.split(args.verapdf)
    if not shutil.which(verapdf_cmd[0]):
        sys.exit(f"veraPDF not found: {args.verapdf}")
    pdftotext_cmd = shlex.split(args.pdftotext)
    if not shutil.which(pdftotext_cmd[0]):
        sys.exit(f"pdftotext not found: {args.pdftotext}")

    with tempfile.TemporaryDirectory() as tmp:
        out = args.out or tmp
        build(out, args.ua2)
        names = sorted(f[:-4] for f in os.listdir(out) if f.endswith(".pdf"))
        if not names:
            sys.exit("the build wrote no PDFs")
        failures = 0
        for name in names:
            pdf = os.path.join(out, f"{name}.pdf")
            compliant, failed = verapdf(verapdf_cmd, pdf)
            expected_path = os.path.join(out, f"{name}.txt")
            if not os.path.exists(expected_path):
                # A deck of step pages or a handout: its pages show the
                # slides per step, so only PDF/UA is checked here.
                failures += not compliant
                status = "ok  " if compliant else "FAIL"
                ua = f"PDF/UA-{part(pdf)} " + ("pass" if compliant else f"FAIL {failed}")
                print(f"{status} {name}: {ua}; text not compared (slide deck or handout)")
                continue
            with open(os.path.join(out, f"{name}.txt"), encoding="utf-8") as f:
                # A soft hyphen ends a line whose word continues after
                # what the page sets in between.
                marked = normalise(re.sub(SHY + r"\n\s*", "", f.read()))
            extracted = extract(pdftotext_cmd, pdf)
            separated = separated_gaps(pdftotext_cmd, pdf, marked)
            same = pattern(marked, separated).fullmatch(extracted) is not None
            ok = compliant and same
            failures += not ok
            status = "ok  " if ok else "FAIL"
            ua = f"PDF/UA-{part(pdf)} " + ("pass" if compliant else f"FAIL {failed}")
            text = "text round-trips" if same else "text DIFFERS"
            print(f"{status} {name}: {ua}; {text}")
            if not same:
                at, to = difference(marked, extracted, separated)
                expected = unmarked(marked)
                at = len(unmarked(marked[:at]))
                print(f"     expected: ...{expected[max(0, at - 40):at + 40]!r}")
                print(f"     extracted: ...{extracted[max(0, to - 40):to + 40]!r}")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
