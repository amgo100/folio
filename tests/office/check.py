"""Checks the DOCX and PPTX files that Folio writes (SPEC §14.2, decision
D-88-1): each must pass the Open XML SDK's schema validator and open in
LibreOffice.

Usage:
    python tests/office/check.py [--out DIR] [--fixtures] [--soffice CMD]
                                 [--dotnet CMD] [--require-validator]

The script writes the packages with `cargo test -p folio-testkit --test
it golden::ooxml`, which also compares them with their golden files: every
Office output of every corpus build (the builds whose manifests declare a
`docx` or `pptx` target, once Folio writes them) and the minimal packages of
`folio-ooxml`'s writers. They go into DIR (default: a temporary directory;
DIR must hold no Office files yet),
where the Windows probe `probe-outputs.ps1` can open them in Word and
PowerPoint. `--fixtures` adds the hand-written files of `tests/office/docx`
and `tests/office/pptx`.

Each file is then

- read as a package: a zip file whose entries all pass their CRC check,
  with `[Content_Types].xml`, and every XML part (`.xml`, `.rels`)
  well-formed. LibreOffice repairs a damaged zip without a word, where Word
  and PowerPoint ask, so this is checked first;
- validated against the OOXML schemas, Office 2007 to Microsoft 365, by the
  Open XML SDK's `OpenXmlValidator` (`tests/office/validator`, a .NET console
  application; CMD is the `dotnet` command, default `dotnet` on PATH). Where
  .NET is missing the validator is skipped with a note, unless
  `--require-validator` is given;
- converted to PDF by LibreOffice headless (CMD is the `soffice` command,
  default `soffice` on PATH), in a profile of its own, through its Office
  Open XML import filter (without one it reads any file as plain text): a
  package LibreOffice cannot read gives no PDF. Where Poppler's `pdfinfo` is installed, the PDF
  must have a page.

Standard library only. Exits with 1 if any file fails.
"""

import argparse
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET
import zipfile
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
VALIDATOR = os.path.join(HERE, "validator")
EXTENSIONS = (".docx", ".pptx")
# LibreOffice's import filters for Office Open XML.
FILTERS = {
    ".docx": "MS Word 2007 XML",
    ".pptx": "Impress MS PowerPoint 2007 XML",
}


def build(out):
    """Writes the packages into `out`; their golden files are checked too."""
    env = dict(os.environ, FOLIO_OOXML_OUT=out)
    subprocess.run(
        ["cargo", "test", "-p", "folio-testkit", "--test", "it", "--locked",
         "--quiet", "golden::ooxml", "--", "--nocapture"],
        cwd=ROOT, env=env, check=True)


def fixtures():
    out = []
    for kind in ("docx", "pptx"):
        folder = os.path.join(HERE, kind)
        out += sorted(os.path.join(folder, f) for f in os.listdir(folder)
                      if f.endswith(EXTENSIONS))
    return out


def validate(dotnet, paths):
    """Runs the Open XML SDK validator over `paths`. Returns a map from each
    path to its list of errors."""
    built = subprocess.run(
        dotnet + ["build", VALIDATOR, "-c", "Release", "--nologo",
                  "-v", "quiet"],
        capture_output=True, check=False)
    if built.returncode != 0:
        sys.exit("the validator does not build:\n"
                 + built.stdout.decode("utf-8", "replace")
                 + built.stderr.decode("utf-8", "replace"))
    result = subprocess.run(
        dotnet + ["run", "--project", VALIDATOR, "-c", "Release",
                  "--no-build", "--"] + paths,
        capture_output=True, check=False)
    if result.returncode not in (0, 1):
        sys.exit("the validator failed:\n"
                 + result.stderr.decode("utf-8", "replace"))
    errors = {path: [] for path in paths}
    # One line per error: the file, a tab, then the error.
    for line in result.stdout.decode("utf-8").splitlines():
        path, _, message = line.partition("\t")
        if path in errors:
            errors[path].append(message)
        elif line.strip():
            sys.exit(f"the validator wrote an unexpected line: {line}")
    return errors


def package(path):
    """Reads `path` as an OPC package. Returns None if it is one, or why
    not."""
    try:
        with zipfile.ZipFile(path) as archive:
            bad = archive.testzip()
            if bad is not None:
                return f"the zip entry {bad} is damaged"
            names = archive.namelist()
            if "[Content_Types].xml" not in names:
                return "the package has no [Content_Types].xml"
            for name in names:
                if name.endswith((".xml", ".rels")):
                    try:
                        ET.fromstring(archive.read(name))
                    except ET.ParseError as e:
                        return f"{name} is not well-formed: {e}"
    except (zipfile.BadZipFile, OSError, EOFError, zlib.error,
            NotImplementedError) as e:
        return f"not a readable zip file: {e}"
    return None


def libreoffice(soffice, pdfinfo, path, work):
    """Converts `path` to PDF. Returns None if it worked, or why not."""
    name = os.path.splitext(os.path.basename(path))[0]
    out = os.path.join(work, "pdf", os.path.basename(path))
    os.makedirs(out, exist_ok=True)
    profile = "file://" + os.path.join(work, "profile")
    result = subprocess.run(
        soffice + [f"-env:UserInstallation={profile}", "--headless",
                   "--norestore",
                   f"--infilter={FILTERS[os.path.splitext(path)[1]]}",
                   "--convert-to", "pdf", "--outdir", out, path],
        capture_output=True, check=False, timeout=300)
    pdf = os.path.join(out, f"{name}.pdf")
    if result.returncode != 0 or not os.path.isfile(pdf):
        output = (result.stdout + result.stderr).decode("utf-8", "replace")
        return "LibreOffice gave no PDF: " + " ".join(output.split())
    if pdfinfo:
        info = subprocess.run(pdfinfo + [pdf], capture_output=True,
                              check=False)
        pages = [line.split()[-1] for line in
                 info.stdout.decode("utf-8", "replace").splitlines()
                 if line.startswith("Pages:")]
        if info.returncode != 0 or pages in ([], ["0"]):
            return "LibreOffice's PDF has no pages"
    return None


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--out", help="where to write the packages (kept)")
    parser.add_argument("--fixtures", action="store_true",
                        help="check the hand-written fixtures too")
    parser.add_argument("--soffice", default="soffice")
    parser.add_argument("--dotnet", default="dotnet")
    parser.add_argument("--pdfinfo", default="pdfinfo")
    parser.add_argument("--require-validator", action="store_true",
                        help="fail when .NET is missing")
    args = parser.parse_args()
    soffice = shlex.split(args.soffice)
    if not shutil.which(soffice[0]):
        sys.exit(f"LibreOffice not found: {args.soffice}")
    dotnet = shlex.split(args.dotnet)
    if not shutil.which(dotnet[0]):
        if args.require_validator:
            sys.exit(f".NET not found: {args.dotnet}")
        print(f"note: .NET not found ({args.dotnet}): skipped the Open XML "
              "SDK validator; LibreOffice and the golden files still run")
        dotnet = None
    pdfinfo = shlex.split(args.pdfinfo)
    if not shutil.which(pdfinfo[0]):
        print("note: pdfinfo not found: skipped counting the pages of "
              "LibreOffice's PDFs")
        pdfinfo = None

    with tempfile.TemporaryDirectory() as tmp:
        out = os.path.abspath(args.out or os.path.join(tmp, "out"))
        if os.path.isdir(out) and any(f.endswith(EXTENSIONS)
                                      for f in os.listdir(out)):
            sys.exit(f"{out} already holds Office files: give --out an empty "
                     "or new directory, so that only this build's are checked")
        build(out)
        paths = sorted(os.path.join(out, f) for f in os.listdir(out)
                       if f.endswith(EXTENSIONS))
        if args.fixtures:
            paths += fixtures()
        if not paths:
            sys.exit("the build wrote no packages")
        errors = validate(dotnet, paths) if dotnet else {}
        failures = 0
        for path in paths:
            name = os.path.relpath(path, out if path.startswith(out) else ROOT)
            invalid = errors.get(path, [])
            damaged = package(path)
            opened = libreoffice(soffice, pdfinfo, path, tmp)
            ok = damaged is None and not invalid and opened is None
            failures += not ok
            if dotnet is None:
                schema = "schemas not checked"
            elif invalid:
                schema = f"schemas FAIL ({len(invalid)} errors)"
            else:
                schema = "schemas pass"
            office = "LibreOffice opens it" if opened is None \
                else "LibreOffice FAILS"
            zipped = "package reads" if damaged is None else "package FAILS"
            print(f"{'ok  ' if ok else 'FAIL'} {name}: {zipped}; {schema}; "
                  f"{office}")
            if damaged is not None:
                print(f"     {damaged}")
            for message in invalid[:20]:
                print(f"     {message}")
            if len(invalid) > 20:
                print(f"     ... and {len(invalid) - 20} more")
            if opened is not None:
                print(f"     {opened}")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
