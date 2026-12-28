"""Checks the DOCX and PPTX files that Folio writes (SPEC §14.2, decision
D-88-1): each must pass the Open XML SDK's schema validator and open in
LibreOffice.

Usage:
    python tests/office/check.py [--out DIR] [--fixtures] [--soffice CMD]
                                 [--dotnet CMD] [--require-validator]
                                 [--restyle]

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

With `--restyle`, each DOCX also goes through the restyle check (SPEC
§11.2, M5's exit): each main paragraph and character style is changed in
turn in
LibreOffice, through its Python bridge, and every paragraph in the style or
a style based on it must take the change, except where a style between
them or the text's own formatting sets the property, and no other may
(`restyle_check`).

Standard library only, and LibreOffice's `uno` module for `--restyle`.
Exits with 1 if any file fails.
"""

import argparse
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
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
         "--quiet", "--", "--nocapture", "golden::ooxml",
         "office_editable::"],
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


# The restyle check (SPEC §11.2, M5's exit, issue #116), in LibreOffice.
# Each main paragraph and character style a DOCX uses (a style in use
# that is not a numbered variant "Question 2" whose parent is "Question",
# and the parent of each variant in use) is changed in
# turn, as a teacher would in the style pane: underline on and font colour
# #123456. Then every text portion of every paragraph (body, table cells,
# text boxes, footnotes, headers and footers) must read as LibreOffice's
# model of inheritance predicts: a portion in a paragraph of the style, or
# of a style whose parents include it (for a character style: a portion in
# the style or one based on it), takes each new value unless a style
# between them, its character style or its own direct formatting sets that
# property; every other portion keeps its values.
RESTYLE = {"CharColor": 0x123456, "CharUnderline": 1}  # SINGLE


def restyle_bridge():
    """Exits unless LibreOffice's Python bridge can be imported."""
    try:
        import uno  # noqa: F401
    except ImportError:
        sys.exit("--restyle needs LibreOffice's Python bridge (the `uno` "
                 "module, Debian's python3-uno): run the script with the "
                 "Python that has it")


def restyle_connect(soffice, work):
    """Starts LibreOffice (`soffice`, a command as a list) listening on a
    pipe of its own, in a profile of its own. Returns (process, desktop)."""
    import uno
    pipe = f"folio_restyle_{os.getpid()}"
    profile = "file://" + os.path.join(work, "restyle-profile")
    proc = subprocess.Popen(
        soffice + [f"-env:UserInstallation={profile}", "--headless", "--norestore",
           "--invisible", f"--accept=pipe,name={pipe};urp;"],
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    local = uno.getComponentContext()
    resolver = local.ServiceManager.createInstanceWithContext(
        "com.sun.star.bridge.UnoUrlResolver", local)
    for _ in range(600):
        try:
            ctx = resolver.resolve(
                f"uno:pipe,name={pipe};urp;StarOffice.ComponentContext")
            break
        except Exception:  # not listening yet
            if proc.poll() is not None:
                sys.exit("LibreOffice stopped before it listened")
            time.sleep(0.1)
    else:
        proc.kill()
        sys.exit("LibreOffice did not listen within a minute")
    desktop = ctx.ServiceManager.createInstanceWithContext(
        "com.sun.star.frame.Desktop", ctx)
    return proc, desktop


def restyle_load(desktop, path):
    import uno
    from com.sun.star.beans import PropertyValue

    def prop(name, value):
        p = PropertyValue()
        p.Name, p.Value = name, value
        return p
    return desktop.loadComponentFromURL(
        uno.systemPathToFileUrl(path), "_blank", 0,
        (prop("Hidden", True), prop("FilterName", FILTERS[".docx"])))


def restyle_texts(doc):
    """Every text of the document with a name, in a fixed order."""
    yield "body", doc.getText()
    notes = doc.getFootnotes()
    for i in range(notes.getCount()):
        yield f"footnote {i + 1}", notes.getByIndex(i)
    page = doc.getDrawPage()
    boxes = set()
    for i in range(page.getCount()):
        shape = page.getByIndex(i)
        info = shape.getPropertySetInfo()
        if info.hasPropertyByName("TextBox") and shape.TextBox:
            frame = shape.TextBoxContent
            boxes.add(frame.getName())
            yield f"text box {i + 1}", frame.getText()
    # Frames of their own (`w:framePr`); a text box's frame is read above.
    frames = doc.getTextFrames()
    for name in sorted(frames.getElementNames()):
        if name not in boxes:
            yield f"frame {name}", frames.getByName(name).getText()
    pages = doc.getStyleFamilies().getByName("PageStyles")
    for name in sorted(pages.getElementNames()):
        style = pages.getByName(name)
        if not style.isInUse():
            continue
        for part in ("Header", "Footer"):
            if not getattr(style, f"{part}IsOn"):
                continue
            for side in ("", "Left", "First"):
                text = getattr(style, f"{part}Text{side}", None)
                if text is not None:
                    yield f"{name} {part.lower()} {side or 'right'}", text


def restyle_paragraphs(text, where):
    """The paragraphs of `text`, those of its tables' cells included."""
    items = text.createEnumeration()
    while items.hasMoreElements():
        item = items.nextElement()
        if item.supportsService("com.sun.star.text.Paragraph"):
            yield where, item
        elif item.supportsService("com.sun.star.text.TextTable"):
            for cell in item.getCellNames():
                yield from restyle_paragraphs(item.getCellByName(cell),
                                              f"{where}, cell {cell}")


def restyle_read(doc):
    """Each paragraph: where it is, its style, its text, and each text
    portion's values, character styles and directly set properties."""
    from com.sun.star.beans.PropertyState import DIRECT_VALUE
    out = []
    for name, text in restyle_texts(doc):
        for where, para in restyle_paragraphs(text, name):
            portions = []
            items = para.createEnumeration()
            while items.hasMoreElements():
                portion = items.nextElement()
                if portion.TextPortionType != "Text":
                    continue
                # LibreOffice ends a paragraph that one character style
                # fills with an empty portion, which names no style though
                # it takes the style's values.
                if portions and not portion.getString():
                    continue
                portions.append((
                    tuple(portion.getPropertyValue(p) for p in RESTYLE),
                    tuple(portion.CharStyleNames or ()),
                    tuple(portion.getPropertyState(p) == DIRECT_VALUE
                          for p in RESTYLE)))
            if not portions:
                # An empty paragraph: its mark's formatting.
                portions.append((
                    tuple(para.getPropertyValue(p) for p in RESTYLE), (),
                    tuple(para.getPropertyState(p) == DIRECT_VALUE
                          for p in RESTYLE)))
            out.append((where, para.ParaStyleName, para.getString()[:40],
                        portions))
    return out


def restyle_check(desktop, path):
    """The restyle check of one DOCX. Returns (main styles, failures)."""
    from com.sun.star.beans.PropertyState import DIRECT_VALUE
    doc = restyle_load(desktop, path)
    if doc is None:
        return [], ["LibreOffice did not load it"], 0
    try:
        families = doc.getStyleFamilies()
        paras = families.getByName("ParagraphStyles")
        chars = families.getByName("CharacterStyles")
        before = restyle_read(doc)

        def parents(family, name):
            """`name`'s parents in `family`, nearest first."""
            chain, seen = [], {name}
            parent = family.getByName(name).ParentStyle
            while parent and parent not in seen and family.hasByName(parent):
                chain.append(parent)
                seen.add(parent)
                parent = family.getByName(parent).ParentStyle
            return chain

        # Each style in use and its parents: paragraph styles, and the
        # character styles of the text portions.
        chains = {name: parents(paras, name) for _, name, _, _ in before}
        cchains = {c: parents(chars, c) for _, _, _, portions in before
                   for _, cstyles, _ in portions for c in cstyles
                   if c and chars.hasByName(c)}

        def sets(family, name, i):
            return family.getByName(name).getPropertyState(
                list(RESTYLE)[i]) == DIRECT_VALUE

        def char_sets(names, i):
            """Whether character styles `names`, or their parents, set
            property `i`."""
            return any(sets(chars, c, i) for n in names if n in cchains
                       for c in [n] + cchains[n])

        def between(chain, name, style):
            """The styles from `name` up to `style`, `style` left out."""
            return [name] + chain[:chain.index(style)] if name != style \
                else []

        def display(family, name):
            return family.getByName(name).DisplayName

        def mains(family, chains):
            """The main styles among `chains`, and failures for variants
            not based on their main style."""
            main = []
            for name, chain in chains.items():
                words = display(family, name).rsplit(" ", 1)
                variant = (len(words) == 2 and words[1].isdigit() and chain
                           and display(family, chain[0]) in (words[0], ) + (
                               ("Default Paragraph Style", "Standard")
                               if words[0] == "Normal" else ()))
                if not variant:
                    main.append(name)
                elif chain[0] not in main:
                    main.append(chain[0])
            main = sorted(set(main), key=lambda n: display(family, n))
            # A numbered name beside a style in use of the plain name is a
            # variant, and must be based on it (Word's Normal is
            # LibreOffice's Default Paragraph Style).
            names = {display(family, n) for n in chains}
            names |= {display(family, c[0]) for c in chains.values() if c}
            if names & {"Default Paragraph Style", "Standard"}:
                names.add("Normal")
            wrong = []
            for name in main:
                words = display(family, name).rsplit(" ", 1)
                if (len(words) == 2 and words[1].isdigit()
                        and words[0] in names and words[0] != "Heading"):
                    wrong.append(f"{display(family, name)}: a variant not "
                                 f"based on {words[0]}")
            return main, wrong

        main, failures = mains(paras, chains)
        cmain, wrong = mains(chars, cchains)
        failures += wrong
        names = ([display(paras, n) for n in main]
                 + [display(chars, n) for n in cmain])
        direct_set = sum(sum(flags) for _, _, _, portions in before
                         for _, _, flags in portions)
        work = [(True, n) for n in main] + [(False, n) for n in cmain]
        for is_para, name in work:
            family = paras if is_para else chars
            label = display(family, name)
            style = family.getByName(name)
            for p, value in RESTYLE.items():
                style.setPropertyValue(p, value)
            after = restyle_read(doc)
            # Each style starts from the file as written.
            doc.close(True)
            doc = None
            doc = restyle_load(desktop, path)
            families = doc.getStyleFamilies()
            paras = families.getByName("ParagraphStyles")
            chars = families.getByName("CharacterStyles")
            if len(after) != len(before):
                failures.append(f"{label}: {len(after)} paragraphs "
                                f"after the change, {len(before)} before")
                continue
            for (where, pstyle, text, old_ps), (_, _, _, new_ps) in zip(
                    before, after):
                in_para = is_para and (pstyle == name
                                       or name in chains[pstyle])
                for (values, cstyles, direct), (new, _, _) in zip(old_ps,
                                                                  new_ps):
                    fam = [c for c in cstyles if c in cchains
                           and (c == name or name in cchains[c])]
                    reached = in_para if is_para else bool(fam)
                    for i, value in enumerate(RESTYLE.values()):
                        if not reached or direct[i]:
                            over = True
                        elif is_para:
                            # A character style, or a paragraph style
                            # between, sets it.
                            over = char_sets(cstyles, i) or any(
                                sets(paras, s, i) for s in
                                between(chains[pstyle], pstyle, name))
                        else:
                            # A character style between, or another of
                            # the portion's character styles, sets it.
                            over = any(
                                sets(chars, s, i) for c in fam
                                for s in between(cchains[c], c, name)
                            ) or char_sets([c for c in cstyles
                                            if c not in fam], i)
                        want = values[i] if over else value
                        if new[i] != want:
                            failures.append(
                                f"{label}: {where}, "
                                f"{display(paras, pstyle)} '{text}': "
                                f"{list(RESTYLE)[i]} {new[i]:#x}, "
                                f"expected {want:#x}")
        return names, failures, direct_set
    finally:
        if doc is not None:
            doc.close(True)


def restyle_all(args, paths, out, tmp):
    """Runs the restyle check on each DOCX of `paths`; returns how many
    fail."""
    proc, desktop = restyle_connect(shlex.split(args.soffice), tmp)
    failed = 0
    try:
        for path in paths:
            if not path.endswith(".docx"):
                continue
            name = os.path.relpath(path, out if path.startswith(out)
                                   else ROOT)
            try:
                main, failures, direct = restyle_check(desktop, path)
            except Exception as e:  # a UNO error: this file fails
                main, failures, direct = [], [f"the check stopped: {e!r}"], 0
            failed += bool(failures)
            kept = (f"; {direct} values set by direct formatting"
                    if direct else "")
            print(f"{'FAIL' if failures else 'ok  '} {name}: restyle "
                  f"{', '.join(main)}{kept}")
            for message in failures[:20]:
                print(f"     {message}")
            if len(failures) > 20:
                print(f"     ... and {len(failures) - 20} more")
    finally:
        try:
            desktop.terminate()
        except Exception:  # the bridge goes away as LibreOffice quits
            pass
        try:
            proc.wait(timeout=30)
        except subprocess.TimeoutExpired:
            proc.kill()
    return failed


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
    parser.add_argument("--restyle", action="store_true",
                        help="also run the restyle check on each DOCX in "
                        "LibreOffice (needs its Python bridge, `uno`)")
    args = parser.parse_args()
    soffice = shlex.split(args.soffice)
    if args.restyle:
        restyle_bridge()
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
        if args.restyle:
            failures += restyle_all(args, paths, out, tmp)
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
