# Office checks and assumption fixtures

This directory holds two things:

- the Office check of Folio's own DOCX and PPTX output (SPEC §14.2, decision D-88-1): `check.py`, the Open XML SDK validator in `validator/`, the Windows probes `probe-outputs.ps1` and `probe-restyle.ps1`, and `m5-checklist.md`, the Windows session that closes M5, with its results in `m5-results.md` (next section);
- hand-written DOCX and PPTX files that test the Office assumptions of SPEC §16.2 (issues #37 and #1142), the scripts that measure what Word, PowerPoint and LibreOffice make of them, and the results. The results drove the revisions of §7.3, §10.3, §10.4, §11.2 and §13.2.

## The Office check

```
python tests/office/check.py [--out DIR] [--fixtures] [--require-validator] [--restyle]
```

writes every DOCX and PPTX output of every corpus build, and the minimal packages of `folio-ooxml`'s writers, through `cargo test -p folio-testkit --test it golden::ooxml` (which compares them with their golden files in `tests/golden/ooxml` as well), into DIR or a temporary directory. Each file must then

1. read as a package: every zip entry passes its CRC check, `[Content_Types].xml` is there, and every `.xml` and `.rels` part is well-formed. LibreOffice repairs a damaged zip without a word, where Word and PowerPoint would ask, so this comes first;
2. pass the Open XML SDK's `OpenXmlValidator` for Microsoft 365, which knows the Office 2010 and 2016 extensions Folio writes inside their markup-compatibility wrappers (`a14:m`, `asvg:svgBlip`). The validator is `validator/`, a .NET 8 console application; the script builds and runs it with `dotnet`. Without the .NET SDK on `PATH` the script skips this step with a note, or fails with `--require-validator`;
3. convert to PDF in LibreOffice headless, through its Office Open XML import filter (without a filter LibreOffice reads anything as plain text), in a profile of its own. With Poppler's `pdfinfo` on `PATH`, the PDF must have a page.

With `--restyle`, each DOCX then goes through the restyle check of SPEC §11.2 and M5's exit (#116) in LibreOffice, through its Python bridge (the `uno` module; Debian and Ubuntu package it as `python3-uno`, so run the script with a Python that can import it). For each main paragraph and character style the document uses (each style in use that is not a numbered variant such as "Question 2" based on "Question", and the main style of each variant in use), the script loads the document, sets the style's underline and font colour (#123456) as the style pane would, and reads every text portion of every paragraph again: body, table cells, text boxes, footnotes, headers and footers. A portion in a paragraph of the style, or of a style based on it at any depth (its variants, such as `Example 2` under `Example`, and the main styles of exported blocks inside it, such as `Part` under `Question`), must take each new value unless a style between the two, its character style or its own direct formatting sets that property. For a character style (`Mark Code`, `Key Term`), the same holds for the portions in it or a character style based on it. Every other portion must keep its values. A style named like a variant of another style but not based on it fails too. The script reports how many values the paragraphs set by direct formatting, which the export report should account for. This is LibreOffice's reading of the styles, not Word's: it shows that the file's style chains and direct formatting let a restyle through, not how Word lays the result out. It takes about two minutes for the corpus.

`--fixtures` adds the hand-written files below. Run the check after changes to `folio-ooxml` or to what the DOCX and PPTX writers write; it is not part of `scripts/check.sh`, but the golden files are part of `cargo test`.

Ubuntu 24.04 packages the .NET SDK as `dotnet-sdk-8.0` (`apt-get install -y dotnet-sdk-8.0`). The validator fetches `DocumentFormat.OpenXml` from NuGet the first time it builds, and records the restored versions in `validator/packages.lock.json`; commit that file when it first appears or changes.

The corpus's PPTX builds (`slides`, `deck`) write presentations; its DOCX build warns and writes nothing until the DOCX writer (M5). Every corpus build with a `docx` or `pptx` target is picked up with no change here: the golden test fails on the missing golden file until `scripts/bless.sh` writes it, and the check script validates the file.

### Word and PowerPoint

At the end of an epic or a milestone, on Windows with Word and PowerPoint (Microsoft 365). `m5-checklist.md` is the session that closes M5, step by step, with the checks by eye that the milestone's pull requests asked for.

```
cargo test -p folio-testkit --test it --locked golden::ooxml     # with FOLIO_OOXML_OUT=<packages>
powershell -File tests/office/probe-outputs.ps1 -In <packages> -Out <results> [-SkipVideo] [-SkipRestyle]
```

The packages can be written on any machine and copied over (`python tests/office/check.py --out <packages>` writes the same and checks them). For each DOCX the probe records the paragraph styles Word reads and whether they exist, page, picture and equation counts, exports a PDF, saves a copy and reads it again, and then runs the restyle check of `probe-restyle.ps1`: for each main paragraph and character style (as above), it opens the document afresh, underlines the style and colours it #123456 through COM, as Modify Style in the style pane does, and reads every paragraph of every story again, and each run of each character style (through Word's Find). Every paragraph or run in the style or a style based on it must be underlined throughout (Folio writes no underline, so nothing overrides it; one holding a formula, whose math runs Word formats apart, is listed under `notes`), and must take the colour unless a style between them sets a colour of its own or its colour differed from its styles' before (a run's own colour). Each style based on the changed one must, as Word resolves it, take each new value it does not set itself and no style between them sets. A character style based on one linked to a paragraph style (`w:link`), as a run-in heading's separator is in (D-1738-1), counts as based on that paragraph style, and its runs are checked when it changes. Word gives a run-in heading and the text after its style separator as one paragraph, so the probe splits it at the separators and checks each part against its own style; text after a separator that keeps the heading's old colour fails (#1738). Which styles set a colour or an underline is read from the package's `styles.xml`, as Word's object model gives only resolved values. Every other paragraph must read as before, except those holding a run that follows the changed style. A style named like a variant of an existing style but not based on it fails. For each PPTX it records every slide's layout, shapes and main-sequence effects, exports the slides as PNG, plays a deck with effects into a video (every step, 2 s a slide), saves a copy and reads it again. A file fails when Word or PowerPoint will not open it without a repair (with alerts and `OpenAndRepair` off they raise an error instead of the "unreadable content" prompt), when a step of reading, exporting, saving or re-opening it fails (recorded under `error` with the step's name; the file's other checks still run), when it reads differently after a save, when a restyle reaches a paragraph it should not or misses one it should, or when its animations do not play into a video. `<results>\outputs.json` holds everything, with the failures listed under `failures`; the probe exits with 1 if there are any. `powershell -File tests/office/probe-restyle.ps1 -In <packages> -Out <results>` runs the restyle check alone, into `restyle.json`.

### Results: M5 (#116), December 2026

Word and PowerPoint (Microsoft 365) on Windows 11, through `probe-outputs.ps1` on branch `claude/116-docx-acceptance` at 6676f0a, and the checks by eye of `m5-checklist.md`. The checklist's "Results" section summarises them, and `m5-results.md` gives the ticked list item by item.

- **Packages:** all 33 open without a repair and read the same after a save and reopen.
- **Restyle check:** passes for every main paragraph and character style of all 26 documents. This is M5's exit criterion (SPEC §15): changing a main style restyles all its instances and nothing else.
- **Word's Save As** keeps every exam's marks at the right margin after #1059.
- **PowerPoint:** the decks take the master's text styles after #1058, and a master restyle reaches every slide. Every deck plays to the end.
- **Failures** of the checks by eye are #1063 to #1069. The items the corpus could not test are #1070.
- **Not tested:** Keynote, which still leaves §16.2's row open.

## Fixture files

| File | Tests | Section |
| --- | --- | --- |
| `docx/columns-balance.docx` | Column sets closed by continuous section breaks: mid-page (set A, and again with widow control off as set AW), across a page break (B), three columns with a rule (C), and at the end of the document followed by an empty continuous section (D) | §13.2 |
| `docx/columns-end.docx` | Control: a column set at the end of the document with no section after it (E) | §13.2 |
| `docx/baseline-grid.docx` | Body text with exact 13pt leading on a 13pt grid. Blocks that are whole grid lines tall, padded to whole lines, or not; 8pt and 12pt text in 13pt lines; a two-column section; a page that starts with a heading (page break before); then auto spacing with Word's document grid, and exact spacing with no grid; last, a heading pushed to the top of a page by a natural page break | §7.3 |
| `docx/extended-block.docx` | On a page with a 5.5cm margin column on the right, an extended block reaching across the margin column, between body paragraphs, with three margin notes as text boxes in the margin column, each level with the top of its anchor paragraph: N1 clear above the block, N2 reaching about five lines into it, N3 below it. One page per case: the block as a continuous section with a narrower right margin, in one column (A, AS) and two (B, BS), and as paragraphs with a negative right indent in the body's section (AI, AIS); the notes in front of the text (A, AI, B) or wrapped square with the text on their left (AS, AIS, BS) | §7.1, §7.6, §11.2 |
| `docx/numbering-gaps.docx` | An exam with hidden questions and parts, exported three ways (lists X, Y and Z); chapter-numbered figure captions with `STYLEREF` and `SEQ \s 1`; `SEQ` resets with `\r n`; a gapped chapter number | §11.2 |
| `pptx/effects.pptx` | Entrances and exits (slide 1), emphasis effects (2), paragraph-level effects (3), a custom motion path (4), simultaneous swaps of three shape pairs (5), and a swap of two pictures (6) | §10.2, §10.4 |
| `pptx/sections.pptx` | Six slides in PowerPoint's sections as Folio writes deck sections: an unnamed opening section (slide 1), "Forces" (2, 3), an empty "Interlude" (which PowerPoint keeps; Folio leaves a section without slides out since #1430) and "Energy" (4 to 6), each slide naming its section. `probe-sections.ps1` records the sections PowerPoint reads, before and after a save (#1016) | §11.3 |
| `pptx/motion-chain.pptx` | A projectile (12 m/s at 50°, played over 4 s) as one motion path (slide 1), as 8 chained segments written relative to the launch point (2) or to each segment's start (3), and as 4 (4) and 16 (5) segments | §10.3 |
| `docx/drawingml-<panel>.docx`, `pptx/drawingml.pptx` | The same eight panels of DrawingML, each a Word document of its own (shapes anchored to the page, `wps:wsp` and `wpg:wgp`) or a slide of the deck (`p:sp` and `p:grpSp`): preset geometry (`rect`, `roundRect`, `ellipse`, `line`, flipped) and custom geometry (`a:custGeom` with cubic Béziers, an open path with a fill set, a self-crossing pentagram, nested squares of the same and of opposite winding, and as two `a:path` elements); dashes (every `prstDash`, `custDash`, Folio's dashed and dotted), caps, joins and 50% alpha on a fill and a line; every `tailEnd` type in every `w` and `len` at 0.6, 1.2 and 2.4pt, with Folio's five heads drawn as shapes beside them; text boxes at exact places with zero insets and no autofit, wrapped and not, one that its text runs out of (`text-boxes`), and Office Math in them (`text-math`) (`a14:m` with a picture fallback, `m:oMath` in `w:txbxContent`); groups in a child space, scaled, offset, nested and stretched | §5.3, §9.2, §9.4, §11.2, §11.3 |
| `docx/decorations-<case>.docx` | Block decorations as #1144 would write them, a Word document for each case: a group (a light rounded box, a stripe and a dashed edge) anchored behind the text (`behindDoc`) at a block's first paragraph, from the column and the paragraph, sized for its exact 14pt lines. Paragraph borders and shading as the control (D0); a block on one page (D1), and one whose paragraphs have shading of their own, to show which Word draws on top (D2); a one-cell table with the group anchored in the cell (`layoutInCell` 1 and 0, from the column or the margin) or at the paragraph before (T1–T4); a block split across pages with a decoration per part (S1) or one for the whole (S2); and two layouts Word did not make: lines longer than the decoration was sized for (R1), and a split two lines earlier than the decorations were placed for (R2) | §5.3, §11.2 |
| `docx/answer-space.docx` | Answer space as the DOCX writer sets it, each case after a line that names it: ruled lines with room above the rule and without (R1–R6), a shape behind a framed paragraph, with every space before and after (A1, A2, Z0–Z9) and in a one-cell table (T1, T2), and frames beside a display formula (F1–F5) (#1730) | §6.3, §11.2 |
| `selftest/selftest-minimal.docx`, `selftest.pptx` | One line of text each, which `probe-drawing.ps1` exports first to see whether and how Word and PowerPoint export at all; the document packaged as every fixture here is. (The third run also tried `selftest-full.docx`, with the core and app properties and theme Word writes, which hung the same way; it is gone) | (#1142) |
| `pptx/math-a14.pptx` | Three display equations (fraction, scripts, n-ary sum, matrix in delimiters) and one inline equation as OMML in `a14:m` with a picture fallback (slide 1); the same with a `Choice` that no application supports, which forces the fallback (slide 2). The fallback pictures are red and labelled "image fallback" | §8.3 |
| `pptx/group-effects.pptx` | Effects on whole DrawingML groups (`p:grpSp`, by the group's id), each group as Folio writes a drawing with `export-as: native`: a box, an ellipse, an arrow and a text box with an inline formula (`a14:m` with its picture as the fallback) in a child space at twice the group's size. Entrances, then exits (Appear, Fade, Wipe, Fly, Zoom; slide 1), the emphasis effects the step planner writes (Change Font Colour, Bold Reveal, Grow/Shrink, Pulse; 2), a swap of two copies of a group (Fade out and Fade in "with previous", 0.3 s; 3), a timed flipbook of seven groups (Appear and Disappear "after previous", 500 ms apart, on a click, as `deck::flipbook` writes one; 4), and slide 1 again without a `bldP` for the groups, as PowerPoint writes pictures (5). `probe-groups-flipbook.ps1` reads them back (#1402) | §10.2, §10.3, §10.4 |
| `pptx/group-children.pptx` | Effects on shapes inside a group, by their own ids: a Fade entrance of the ellipse, Change Font Colour of the text box, a Wipe exit of the arrow, Grow/Shrink of the box, then a Fade exit of the whole group (slide 1); and on shapes in a group in a group (2). A file of its own, in case PowerPoint will not open it (#1402) | §10.4 |
| `pptx/flipbook.pptx` | A red ball crossing a strip in 6, 8, 12, 20, 24 and 40 frames over 4 s (667, 500, 333, 200, 167 and 100 ms apart), each frame a picture, in the two ways Folio writes a flipbook: on one slide, each frame appearing "after previous" as the one before disappears, frame 1 an interval after the slide's start so that frame 0 is in view for one (#1325), the slide moving on after 6 s (slides 1–6, a blue square on the left); and as split slides, a slide per state moving on by itself after the interval (`advTm`), the state at `from` first, the last after 2 s (slides 7–122, a green square). The bar along the top of each frame is coloured by its count. `probe-groups-flipbook.ps1` reads each frame of the video back (#1325) | §10.3 |
| `pptx/line-spacing.pptx` | Three paragraphs in each of 30 text boxes: 20pt text in Source Serif 4, Calibri, Arial, Cambria and Times New Roman (a row each, their tops 88pt apart from 10pt) at exact spacings of 16, 24, 30 and 40pt and at 100% and 150%, the third paragraph with 6pt before it and a small run. The last row holds wrapping list items with other margins, indents and tab stops. Export it as PDF from PowerPoint and read the glyphs' origins (#1728) | §7.2, §11.3 |

`pptx/math-fallback/fallback.typ` and `pptx/swap/swap.typ` draw the pictures (`generate.py` draws the flipbook's frames itself) (`typst compile --ppi 150 fallback.typ eq{p}.png`, `typst compile --ppi 150 swap.typ state{p}.png`). Every numbered paragraph in `numbering-gaps.docx` says which label it expects.

## Running the assumption probes

Regenerate the fixtures (standard library Python; the output is byte-identical on every run with the same zlib, while another build of zlib may compress the same parts to other bytes):

```
python tests/office/generate.py
```

Measure them in Word and PowerPoint on Windows. The probes drive Office through COM; the PowerPoint probe also renders `motion-chain.pptx` to video and extracts a frame every 100 ms through the Windows media composition API. Then summarise:

```
powershell -File tests/office/probe-word.ps1 -Out <dir>
powershell -File tests/office/probe-powerpoint.ps1 -Out <dir>
python tests/office/analyse.py <dir>
```

The Word probe exports each document to XPS, whose glyph origins give exact baselines, and to PDF for viewing; `analyse.py` reads the PDF of `extended-block.docx` with Poppler's `pdftotext -bbox` for the words' boxes, so it needs Poppler where it runs (the probe's output directory can be copied to Linux to analyse). For that file the probe also records each section's margins and columns and each note's wrap and position as Word reads them. It reads list labels and field results before and after a field update, and inserts a question in two places. The PowerPoint probe reads every shape and effect back through the object model, exports the slides as PNG, saves a copy and reads that again.

### Effects on groups (#1402) and flipbooks (#1325)

```
python tests/office/generate.py
powershell -File tests/office/probe-groups-flipbook.ps1 -Out <dir> [-Fps 30] [-SkipVideo] [-SkipShow]
python tests/office/analyse.py <dir>
```

`probe-groups-flipbook.ps1` opens `group-effects.pptx`, `group-children.pptx` and `flipbook.pptx` in PowerPoint. For each it records every shape, a group with its children, every effect of the main sequence with the shape it targets, that shape's group (where it is a child), its type, trigger and duration, and each slide's automatic advance; exports the slides as PNG; plays the deck into a video (`<name>.mp4`; PowerPoint's video export plays the clicks one after another); saves a copy and reads it again. Then it plays `flipbook.pptx` as a slide show on its own timings, full screen for about 80 s, and records when each slide comes in by a stopwatch; leave the machine alone meanwhile, or pass `-SkipShow`. Last, it reads the flipbook's video at every frame (`-Fps`, 30 by default): the square that tells the two ways apart, the bar that tells the count, and the ball's place, which gives the frame shown (`flipbook-frames.csv`, and a picture each second in `flipbook-frames/`). `groups-flipbook.json` holds the rest, with failures (a deck that does not open, a step that throws, effects or advances that change on a save) under `failures`; the probe exits with 1 if there are any. PowerPoint must not be running when it starts. `analyse.py` then lists each slide's effects as written and as PowerPoint read them, whether the saved copy still targets the same shape ids, and for each flipbook, in the video and in the slide show, how many frames showed and how far apart they came in.

What to look at besides, by eye, in a slide show of each file (F5, clicking through):

- `group-effects.pptx`: each effect plays on the whole group at once, its text and formula included, as on a shape: the group fades, wipes, flies and zooms as one picture would, Change Font Colour reaches the text box's text (and whether the formula's colour changes too), Bold Reveal its text, Grow/Shrink scales the whole group about its centre, the swap shows no gap or double image, and the flipbook steps without a flash. The video shows the same.
- `group-children.pptx`: whether the effects play on the child shapes alone, on the whole group, or not at all; and on slide 2, on the inner group.
- `flipbook.pptx`: how smooth each count looks in each way, and whether the split slides flash between frames.

The expected results, and what each answer means for the writers:

| Question | Expected (would let the writer…) | If not |
| --- | --- | --- |
| Does PowerPoint open `group-effects.pptx` and `group-children.pptx` without a repair? | Yes | Effects on groups stay split slides; record which file and what PowerPoint says |
| Does each effect on a group read back as its preset, on the group, with its trigger and duration, and keep it after a save (slides 1–4)? | Yes, as the effects on shapes of `effects.pptx` do | The planner keeps splitting on groups (`plan::Supports::groups` stays off) |
| Does every effect on a group play on the whole group, text and formula included? | Yes: the planner gives groups entrances, exits, emphasis and swaps instead of splits (#1402) | Turn on only those that do; the others split |
| Do the font colour and bold effects reach the group's text box? | Yes | Colour and bold alerts on a group's text split |
| Does slide 5 (no `bldP` for the groups) read and play as slide 1? | Either way: the writer keeps a `bldP` for every shape it animates, unless only slide 5 works | Write groups without a `bldP` |
| Does the flipbook of groups (slide 4) play on one slide, each frame on time? | Yes: a flipbook of native drawings plays on one slide, as one of pictures does, and stops being split slides (SPEC §10.3) | Native drawings keep split slides |
| Do effects on shapes inside a group read back on those shapes and play on them alone (`group-children.pptx`)? | Not needed: Folio animates whole groups. If they do, a step that changes part of a native drawing could animate that part instead of swapping the group | Folio animates only whole groups |
| In the video and the slide show, does each flipbook show every frame, in order, the interval apart, frame 1 to frame *n* within one frame of (*n* − 1) × the interval? | On one slide, yes at every count; as split slides, perhaps only at 500 ms and more (a guess: slide changes may take longer than 100–200 ms) | The slides guide recommends the counts that hold (§16.2, #1325) |
| Does each slide's advance survive a save? | Yes | Record it; split-slide flipbooks would lose their timing |
| How smooth does each count look, in each way, by eye? | Smooth from 12 frames over 4 s on one slide | Recommend the smallest count that looks smooth |

Record what PowerPoint did in the Results below and in SPEC §16.2 (the row for #1325, and a row for #1402); then the writer changes of #1402 follow.

### DrawingML shapes, groups and decorations (#1142)

```
python tests/office/generate.py
powershell -File tests/office/probe-drawing.ps1 -Out <dir>
python tests/office/measure.py <dir>
python tests/office/measure.py <file.pdf> [<application>] [--json <out.json>]
```

`probe-drawing.ps1` opens each `drawingml-<panel>.docx` and `decorations-<case>.docx` in Word and `drawingml.pptx` in PowerPoint, exports each to PDF, records every shape as the object model reads it (place, size, line ends, text frame, a group's children), saves a copy and reads it again. Then it makes three edits to fresh copies and exports a PDF after each: three paragraphs inserted before the D1 block (`decorations-D1-insert-before`), D1's first line lengthened to three lines (`decorations-D1-lengthen`), and two filler lines deleted before the S1 block (`decorations-S1-delete-before`). Each file runs as a job of its own, with a Word or PowerPoint of its own, for at most `-Timeout` seconds (120 by default): one that takes longer is recorded as a timeout with the step it was on (`<file>.progress.txt`), the application the job started is ended, and the next file runs. `drawing.json` is written again after each file. The Word fixtures are one document per panel and per case because the first run hung: Word, opening the seven panels in one document, did not finish its first PDF export in 15 minutes, at about a fifth of one core, with no dialog (December 2026, Word 16.0 build 20527). The second run (on f80a8514, Word 16.0.20527.20194) timed out at the export of every Word file, D0 (no shapes at all) included, while a blank document exported in 9–10 s on the same machine; PowerShell could not pass the enum argument of PowerPoint's `ExportAsFixedFormat`, so the deck now goes to PDF through `SaveAs(path, 32)`. The raw output of the second, third and fourth runs is no longer in the tree: `probe-1142b/`, `probe-1142c/` and `probe-1142d/` are in [commit 98552818](https://github.com/amgo100/folio/tree/985528183be827a32522ade47f1a6d26bbc27baf/tests/office).

The third run (on 7cfcf960) timed out every Word export in the self-test, of a blank document too, by `ExportAsFixedFormat` and by `SaveAs2`, read-only and read-write, while PowerPoint exported its deck in 2.2 s and saving `selftest-minimal.docx` as PDF by hand in Word took about 2 s. Acrobat's PDFMaker add-in is loaded in that Word. So the export is Word's COM-driven export on that machine, not the files. The fourth run (on 614fd3b7) timed out every way of the self-test, Word's window shown and XPS included; Word refused to disconnect PDFMaker, which is installed for all users ("can only be connected or disconnected by an administrator"); PowerPoint exported in 1.9 s, and nothing was changed. As XPS and a shown window hang too, PDFMaker is not established as the cause, hence the window list and the quiet way below. The cause was found later, in the probe itself ("The Word hang was the probe" under Results): the self-test's ways are kept as a check of the machine.

The probe therefore starts with a self-test (`-SelfTest` runs it alone: where every Word export times out, eight jobs of at most a minute, a few fresh Words of at most a minute each to read and put back settings, and a few seconds after each to let Office exit, about a quarter of an hour, more where Word is slow to exit; at most fifteen jobs where ways work, which then take seconds each): each in a job of its own with at most `-SelfTestTimeout` seconds (60), it exports a blank document with a line of text in seven ways, in this order: `ExportAsFixedFormat` with Word's window shown (`export-visible`) and with every argument given (`export-full`), plainly by `ExportAsFixedFormat` (`export`) and `SaveAs2` (`saveas`), which the third run timed out and which `-Force` falls back to, with Word's background saving and printing off in that Word (`export-quiet`; its options are read first and put back), with PDFMaker disconnected in that Word alone (`export-nopdfmaker`), and to XPS (`xps`): the two that change a setting for their own Word (Word's options, the add-in's state), each put back after every job that uses it, and the one whose file `measure.py` cannot read, last. Printing to Windows' *Microsoft Print to PDF* printer is left out: it sets Windows' default printer, which under "Let Windows manage my default printer" cannot be reliably put back. It exports `selftest/selftest.pptx` in PowerPoint too. Then it tries the ways that worked, in that order, on `selftest/selftest-minimal.docx`, packaged as the fixtures are, and the fixtures go the first way that wrote a file. Each job records how long the export took and whether it wrote a file; a timeout ends Word before it stops the job, so it costs the timeout and no more. What a way may change outside the probe is read first and put back after every job and at the end, whatever stops the run: PDFMaker's `LoadBehavior` under `HKCU` (in case Word stores the disconnect there; `HKLM` is only reported), and the entries Word adds to its resiliency lists (`Resiliency\DisabledItems`, `StartupItems` and `CrashingAddinList`) when an add-in fails or Word is ended while one runs, each on its own so that one failing leaves the other done; neither is touched before it has been read. A fresh Word reports whether PDFMaker is connected before the run and after it, wherever Office keeps that, and the probe says if it differs. Every Word job also turns AutoRecover off in its own Word, which is ended at a timeout and would otherwise leave the user's next Word offering to recover the probe's document; the job puts back the user's interval as read before the run (each Word job records the interval it found, `save_interval_found`) before Word quits, and leaves AutoRecover alone where that was not read. The probe checks Word's options in a fresh Word and puts them back after a quiet export, after a Word ended before its job could (a timeout, a job that wrote no results, a Word that outlived `Quit`), and at the end; in the self-test, once after each batch, so that its timeouts cost no more, each Word entry saying whether a Word had been ended since the last check (`after_killed_word`). A run killed outright within a batch, before its check, can leave AutoRecover off, and a later run cannot put it back, as its `settings_before` reads what the killed run left: compare with the killed run's `settings_before` and set the interval in Word's Options > Save. A run that finds AutoRecover off says so at the start and in `settings_before` (`autorecover_off_before`). The console and `drawing.json` (`settings_before`, `settings_restored`) say what was put back. `settings_before` also records, read-only, Word's version, `ActivePrinter`, `BackgroundSave`, `PrintBackground`, AutoRecover interval (`SaveInterval`) and COM add-ins as a fresh Word reports them (`ended_early` where that Word had to be ended after it answered, so that the values read stand but it may not have quit cleanly), and Windows' printers with their status. At each timeout, before Word is ended, the probe lists every top-level window of Word and PowerPoint, hidden or not, with the text of its controls (in the console and the file's entry, `windows`), so a dialog Word waits on shows; at the timeout of `export-visible` it also saves a screenshot of the desktop (`<file>.screen.png`) and says so, to be left out of what is sent if it shows anything private. Where no way works, the probe says so and skips the Word fixtures unless `-Force` is given, which runs them by `SaveAs2` from copies (`word_way` marked `forced`); the alternative is the user's: PDFMaker turned off by hand for the run. An XPS export is not measured: `measure.py` reads PDFs, so XPS files would need converting first. It starts only when neither Word nor PowerPoint is running, and ends every Word and PowerPoint process after each file and at the end, so neither may be used while it runs. It first deletes what an earlier run left in the output directory (`drawing.json` and its `selftest-*`, `drawingml-*` and `decorations-*` files). `measure.py` reads a directory of the probe's PDFs, or one PDF from any application (LibreOffice's from `soffice --headless --convert-to pdf`, as `check.py` runs it; the PDF's name does not matter). It needs Poppler's `pdftoppm` and `pdftotext`. It renders each panel's areas with `pdftoppm` and finds each shape by its colour, which is unique where it looks; it reads text boxes and decorated blocks from the word boxes of `pdftotext -bbox`. For each line width it matches Folio's five heads, as the same application drew them, to the closest line end of the type each would map to (`stealth`, `triangle`, `arrow` for `open`, `oval` for `dot`; DrawingML has no bar), and calls a match faithful within 10% in width and length.

### Answer space (#1730)

```
python tests/office/generate.py
python tests/office/measure_space.py <answer-space.pdf>
```

Export `docx/answer-space.docx` to PDF in Word first. `measure_space.py` (needs PyMuPDF) prints, for each case, the baselines of its words and the boxes of its lines and fills.

## Results

Word and PowerPoint 16.0 (Microsoft 365), build 20527, on Windows 11, November 2026. Every file opened through COM without an error or a repair.

### Column balancing (§13.2): confirmed

| Set | Lines per column on the set's last page |
| --- | --- |
| A, mid-page | 16, 12 |
| AW, set A with widow control off | 15, 15 |
| B, across a page break | 50 and 51 on full pages; 7, 5 on the last page |
| C, three columns | 17, 15, 15 |
| D, end of document, empty continuous section after | 13, 10 |
| E, end of document, no section after | 22, 0 |

Word balances before a continuous section break, including the last page of a set that runs across pages. It balances by its own line breaks and keeps widow and orphan control (on by default), so columns of whole paragraphs can differ by a few lines. With widow control off they come out equal. Without a section after it, a set at the end of the document is not balanced, so the extra continuous section of §13.2 is needed.

### Baseline grid (§7.3): confirmed, with padding

Baselines measured from the XPS export, against the 13pt grid through the first body line (XPS rounds origins to 0.1pt):

- Body lines with exact 13pt spacing stay on the grid, across pages and in both columns of a two-column section. Lines of 8pt and 12pt text in 13pt lines keep the same baseline.
- A block that is a whole number of grid lines keeps the following text on the grid: a heading with 13pt before and one 13pt line, and a heading of 6pt + 17pt + 3pt after.
- A block that is not (6pt + 17pt) moves every following line 3pt off the grid until the end of the page. Word does not snap back.
- The document grid makes no difference under exact spacing: the same page with no `w:docGrid` gives the same baselines. With auto spacing it rounds line heights up to the grid, but space before still moves text off the grid (5.5pt after a heading with 6pt before).
- Word drops space before at the top of a page, both for a heading with `pageBreakBefore` and for one pushed there by a natural page break. Padding that `grid-snap-align` puts above a block that starts a page is therefore lost.

The approximation therefore holds when the writer makes every block a whole number of grid lines, which §7.3 now specifies. It needs Folio's line count for each block. Where Word breaks lines differently, the block's height changes and the following lines are off the grid until the next page.

### Gapped numbering (§11.2): confirmed, with instance boundaries

All 17 `STYLEREF` and `SEQ` results are right as opened and after `Fields.Update`: Figure 1.1, 1.2, 1.4 (`\r 4`), 2.1, 2.2, 4.1, 4.3 (`\r 3`); Table 1, 3, 4. The heading after a hidden chapter, in a list instance with a start override, is 4, and `STYLEREF 1 \s` returns 4.

List labels, against the expected 1. (a) (b) 2. (a) 4. (a) (c) 5. (a) 7. (a):

- **List X** (override only the gapped level) and **list Y** (override the gapped level and the levels above): Question 5's part (a) shows "(c)". A start override sets the level's start for its whole instance, so after the part 4(b) gap level 1 restarts at 3 for every later question in that instance.
- **List Z** (as Y, and Question 5 starts another instance): every label as expected. This is the encoding §11.2 now specifies.
- Word continues numbering across instances of one abstract list: in list X, Question 5 is 5 without an override on level 0.
- A start override gives no value to a level that has no paragraph (#1729, `runin-notes.docx` of the corpus, 22 Dec 2026): below an unnumbered heading 1.2 that is in no list, 1.2.1 with overrides 1, 2 and 1 shows 1.1.1, in the same list definition and in one of its own. It shows 1.2.1 where the unnumbered heading is an item whose level has an empty label, which adds no space before the heading and no tab to its contents entry, and where the list definition itself starts the second level at 2.
- Lists in a frame (#1741, 22 Dec 2026, Word 16.0.20527): paragraphs with the same borders share one frame only where the edge of their first lines or indents is the same, so items indented without a hang split it, and so do items whose left border space makes up for the indent. Items that hang from the frame's edge keep one frame, with a label that starts with a tab, in a bullet level and in a number level. Word measures that tab from the start of the first line, not from the margin: with the first line 5.5 pt in, a stop at 14.25 pt sets the label 19.75 pt in, where the item's other lines start, and a stop at 19.75 pt sets it 5.5 pt too far. A tab after the label goes to the indent as usual. LibreOffice measures both from the margin, so there the label stands 5.5 pt before the other lines.
- Chapter numbers (#1007, 28 Dec 2026): `STYLEREF n \s` leaves out the words and the final full stop of a heading's label (*Chapter 1.* gives 1, *Appendix C.* gives C), and `SEQ .. \s n` starts again at each heading of that level. All 100 number fields of four files, equations' and `REF` fields among them, are Folio's numbers after an update, and a wrong number stored on purpose is corrected.
- A question inserted after 2(a) (Enter at its end, then Shift+Tab) is 3, and Question 4 stays 4. One inserted at the start of Question 4 (Enter before its text) takes that instance's start, 4, and Question 4 becomes 5.

### OMML in `a14:m` (§8.3): confirmed in PowerPoint; LibreOffice shows the fallback; Keynote not tested

PowerPoint takes the `a14:m` branch for all four equations, inline math between runs included. It renders them as native equations (`math-a14/slide1.png` in the probe's output directory) and keeps both the OMML and the fallback when it saves. Slide 2 shows the fallback pictures, so the fallback markup is valid. Math runs need their own size (`a:rPr sz`); they do not take it from the paragraph.

Not tested in M0: LibreOffice and Keynote (neither available on the test machine), and PowerPoint versions before Microsoft 365. In December 2026 (#1142) LibreOffice 24.2.7 Impress showed the fallback picture of every equation of `math-a14.pptx`, slide 1 included, and of both text boxes with formulas in `drawingml.pptx`. §16.2 keeps the row open for Keynote.

### Effect vocabulary (§10.2, §10.4): confirmed

Every effect reads back as its native preset, with its trigger, duration and paragraph, and is unchanged after PowerPoint saves the file:

| §10.2 | PowerPoint effect (preset class, id) |
| --- | --- |
| appear, fade, wipe, fly-in, zoom (entrance and exit) | Appear (1), Fade (10), Wipe (22), Fly (2), Zoom (53) |
| colour change | Change Fill Colour (emph 1), Change Font Colour (emph 3), Change Line Colour (emph 7) |
| bolding | Bold Flash (emph 10), Bold Reveal (emph 15) |
| growing | Grow/Shrink (emph 6) |
| pulsing | Pulse (emph 26) |
| motion along a path | custom path (path 0) |
| paragraph-level steps | effects on `p:txEl/p:pRg`, with `bldP build="p"` |
| shape swap | Fade exit and Fade entrance "with previous", for three shape pairs and for two pictures on one click |

### Chained motion paths (§10.3): confirmed

Ball centre in the video against the physical position, in points on a 960 × 540pt slide; the flight spans 624 × 186pt:

| Slide | Max | Mean |
| --- | --- | --- |
| 1 path | 41.8 | 27.9 |
| 4 segments | 12.7 | 7.6 |
| 8 segments, relative to the launch point | 5.2 | 1.8 |
| 8 segments, relative to each segment's start | 531 | 290 |
| 16 segments | 2.8 | 1.4 |

- PowerPoint moves along a path at uniform speed in path units, which are fractions of the slide's width and height. On a 16:9 slide vertical travel therefore counts for more than horizontal travel. This model matches every slide to within the measurement noise of about 1.5pt; uniform speed in points does not (12.9pt mean on slide 1).
- Paths are relative to the shape's original position, not to where the previous effect left it. Slide 3, written relative to each segment's start, ends 570pt from the landing point.
- The writer can predict the deviation. For this flight it is 43.9, 12.5, 3.2, 0.8 and 0.2pt for 1, 4, 8, 16 and 32 segments, falling with the square of the number of segments.

### Extended blocks and margin notes (§7.1, §7.6, §11.2): revised

Word 16.0 build 20527 on Windows 11, December 2026, through `probe-word.ps1`; LibreOffice 24.2.7 on Linux, December 2026, with Carlito for Calibri, through `soffice --headless --convert-to pdf` as `check.py` runs it, then

```
python tests/office/analyse.py <dir>/extended-block.pdf "LibreOffice 24.2.7"
```

Word's figures are `analyse.py` run on the PDF Word exported (with Poppler on Linux); they agree to within 0.6pt with the same report made from the XPS export on the Windows machine, whose `pdftotext` gave no word boxes. The fixture places each note from its anchor paragraph's top (`relativeFrom="paragraph"`) and the page's left edge; the DOCX writer places notes from their anchor line and the margin (§11.2). For a note beside its paragraph's first line both put the box in the same place, and the wrap depends on where the box is, not on what it is placed from. In points from the page's top left. The body runs from 56.7 to 368.5 and the margin column from 382.7 to 538.6, so an extended block reaches 538.6. N2's box runs from the top of its anchor paragraph (206.3 in Word, 203.9 in LibreOffice) for 112pt, into the block, which starts about 50pt below it.

| Case | Block reaches (Word / LibreOffice) | Lines under N2 (Word / LibreOffice) |
| --- | --- | --- |
| A, section, one column, in front of text | 537.6 / 368.2 | 4 / 0 |
| AS, section, one column, wrapped square | 533.3 / 368.2 | 0 / 0 |
| AI, negative indent, in front of text | 535.4 / 535.0 | 4 / 4 |
| AIS, negative indent, wrapped square | 538.3 / 537.6 | 4 / 4 |
| B, section, two columns, in front of text | 533.6 / 367.2 | 5 / 0 |
| BS, section, two columns, wrapped square | 531.3 / 367.7 | 0 / 0 |

Five lines of the block lie beside N2 in every case.

- **Word sets the block as a continuous section across the margin column**, in one column and in two. It reads every section's margins and columns as written (`word.json`: 56.7 and 56.7pt for the block's sections, 56.7 and 226.8pt for the body's).
- **In front of the text, a note lies over the block's lines** in Word: four lines in one column, five in two.
- **Wrapped square, it keeps them clear.** In AS and BS the lines beside N2 end at 368.4 and 367.3, a column gap (14.2pt) short of the box at 382.7. Below it they run across the margin column again. The block grows by the lines it loses, its last line from 399.3 to 413.2 in one column and from 378.3 to 413.2 in two. Square wrapping moves none of the body's lines, which never reach the margin. So a note's square wrap is the block's wrap exclusion, and §11.2 specifies it.
- **Neither application wraps paragraphs extended by a negative right indent** around a box in the margin. The indent reaches the margin column in both, but in AIS four lines run under N2 as in AI. LibreOffice appears to wrap text around a drawing only where the drawing is inside the body, and Word behaves the same for indented paragraphs. So an extended block is a section, not an indent.
- **LibreOffice ignores the margins of a continuous section.** The block is set at the body's width, in one column or two (balanced). It never reaches the margin column, and the notes stay clear of it only because it is not extended. A continuous section narrower than the body is ignored too (checked by hand, not in the fixture): LibreOffice keeps the margins of the page the section starts on.
- N1 and N3 are clear of the block in every case, in both applications, as their anchors place them.

In this run the probe could not read the notes' positions: it read them from the text box's text through `TextFrame.TextRange`, which Word gave as null for every note ("You cannot call a method on a null-valued expression"). It now takes them from the shape and its anchor paragraph; that code has not run in Word yet, and the results above do not depend on it. Every note's wrap was as written: in front of the text in A, AI and B, square with text on its left in AS, AIS and BS.

The same December run measured the other Word fixtures again, with the same results as in November: the column sets above line for line, the baseline grid within 0.1pt, and in `numbering-gaps.docx` the same two "(c)" labels in lists X and Y, with list Z as expected.

### Answer space (§6.3, §11.2): Word adds a rule to its line, and frames text by its own rules

Word 16.0 build 20527, 22 December 2026 (#1730). Lengths in points.

- **Ruled lines.** Word adds a paragraph border's width and its `w:space` to a line of exact height. Lines of 22.7 with a 0.5 rule and `w:space="1"` stand 25.2 apart (R1); lines of 22.2 with `w:space="0"` stand 22.7 apart, and what follows them stands where it should, with text, hanging indents, `atLeast` lines and display formulas too (R2–R4). Without `w:between`, only the last rule is drawn (R6). LibreOffice sets the same. Word joins consecutive paragraphs with the same borders and indents and draws the rule between two of them at the top of the lower one: after the space between them, and on the next page where a page ends between them, so the upper one has no rule of its own. In the trial file, another `w:space` of the `w:between` alone did not part them. Without side borders, a bottom rule reaches 1.5 past the paragraph on each side Enter at the end of a ruled line starts a paragraph of the style that follows its own (`w:next`, Normal), without the rule. (#1893, Word build 20625).
- **Where a shape stands.** `relativeFrom="paragraph"` measures from above the paragraph's space before and above its border, and below the space after the paragraph before it. So a frame's top is as far below that point as the space before is larger than the space after above it (A1, Z1–Z9).
- **Frames of text.** Around a line of `atLeast` height Word draws the top border just above the text, the rest of the line's height outside the frame, 7 to 9 for 11pt text (A2, Z0, Z3). In a one-cell table a shape at the cell's paragraph less the border and padding lands on the table's frame within 0.1 (T1, T2).
- **Display formulas.** A paragraph with an `m:oMathPara` has its frame drawn past its indents, 4.5 further out on each side with a padding of 4 and a border of 0.5 (F1–F4). In a one-cell table the frame is one box (T1). LibreOffice does not show this.

### DrawingML shapes, groups and decorations (§5.3, §9.2, §9.4, §11.2, §11.3): confirmed in Word and PowerPoint; heads drawn; decorations do not follow Word's pagination

LibreOffice 24.2.7 on Linux, December 2026, Writer for the DOCX files and Impress for the PPTX, through `soffice --headless --convert-to pdf` and `measure.py`. PowerPoint's and Word's results follow LibreOffice's below, and SPEC §16.2 records them with the verified Office assumptions. Lengths in points, at 600 dpi (a pixel is 0.12pt; 1200 dpi for line ends).

- **Geometry.** Every preset and custom shape lies where it is written, to within 0.15pt in Writer and Impress, a line's flips included. A `roundRect` with `adj` 25000 has a corner radius of 20.1pt for 20. Four cubic Béziers and the preset `ellipse` fill the same area (0.997 and 0.996 of the circle). An open path with `fill="none"` is not filled although the shape has a fill.
- **Fill rule.** Even-odd, in Writer and Impress: the pentagram's centre is empty, and nested squares leave a hole whichever way they wind. Two `a:path` elements fill each on its own, so the inner square is filled over the outer.
- **Dashes.** Every `prstDash` has the dash and gap lengths of ECMA-376 (20.1.10.48) to within 0.1 of a width, starting with a dash at the line's start; the line ends wherever the pattern does. `custDash` 3 2 is Folio's `dashed` exactly. With round caps the caps are inside the dash lengths, not added to them (dashes of 3 widths stay 3), except that a dash shorter than a width is drawn a width long: `custDash` with an empty dash (the least `d` the schema allows, 1) and round caps gives dots two widths across, three widths apart. Folio's `dotted` (round dots a width across, two widths apart) is `sysDot` with round caps.
- **Caps, joins and alpha.** Flat, round and square caps reach 0, 4 and 4pt beyond the ends of an 8pt line. A 53° join of a 6pt line reaches 6.7 (miter), 3.0 (round) and 1.3pt (bevel) beyond the apex, as the geometry gives. 50% alpha on a fill and on a line blends exactly: (237, 146, 146) over white, (110, 19, 19) over black.
- **Line ends.** Width and length are 2, 3 and 5 times the line's width for `sm`, `med` and `lg`, set independently, but not less than for a line about 2pt wide (3.9, 5.9 and 9.9pt at 0.6 and 1.2pt; 4.8, 7.2 and 12.0pt at 2.4pt). `arrow` (open) is about half a width wider. Triangle, stealth and arrow end with their tip at the line's end point; oval and diamond are centred on it. Folio's heads (4pt plus one and a half line widths long) match a line end within 10% only for `triangle` at 1.2 and 2.4pt in Impress and 1.2pt in Writer, and `dot` (as `oval` `med`/`med`) at 1.2 and 2.4pt. Folio's `stealth` is narrower than DrawingML's (0.8 of its length against 1 for equal sizes) and misses by 16–20% everywhere; `open` misses by 12–17%; `bar` has no line end. So the writer draws heads, at least where no match holds in Word and PowerPoint too.
- **Text boxes.** Writer and Impress both put the first word at the box's inset corner, with zero insets and with PowerPoint's 7.2 and 3.6pt alike. Impress puts the glyphs' tops 0.7pt lower than Writer for 18pt text. A box too short for its text draws it out of the box, unclipped. **Office Math in a text box:** Impress shows the `a14:m` fallback picture. **Writer drops `m:oMath` in `w:txbxContent`** and draws the text around it with nothing where the formula was, inline or display.
- **Groups.** Children land where the group's child space maps them, scaled, offset, nested at half scale and stretched to twice the width, to within 0.15pt. A group's scale changes neither line widths (1pt lines stay 1pt at 2×, ½× and 2 × 1) nor text: the first word of the label "G1 text 9pt" is 10.2pt wide in a group scaled 2×, as is "G4" in one stretched 2× across and "G0" outside any group.
- **Decorations (Writer).** A group behind the text, anchored at a paragraph from the column and the paragraph, lands on its block to within 0.6pt: the paragraph's top for `relativeFrom="paragraph"` is above its space before. Paragraphs with shading of their own (D2) have it drawn over the group, which shows only around them, as §11.2 expects of Word. Anchored in a one-cell table's cell from the column, it lands the same with `layoutInCell` 1 or 0, and so does one anchored at the paragraph before the table; from the margin inside the cell it is 12pt to the right, the cell's margin, so Writer measures "margin" in a cell from the cell's text. A block split across pages with a decoration per part, each anchored at its part's first paragraph, is decorated on both pages. One decoration for the whole runs from the block's first line past the body's foot to the page's edge, and the next page has none. Where the lines take more room than the decoration was sized for (R1), it ends 84pt above the text's end; where the page breaks two lines earlier (R2), the first decoration reaches 23pt past the body's foot, below two lines, and the second, anchored at line 5, leaves lines 3 and 4 bare on the next page. The decoration moves with its anchor but never grows, shrinks or splits.

PowerPoint 16.0 build 20527 (Microsoft 365) on Windows 11, December 2026, through `probe-drawing.ps1` at 614fd3b7 (raw output: [`probe-1142d/pdfmaker-off/`](https://github.com/amgo100/folio/tree/985528183be827a32522ade47f1a6d26bbc27baf/tests/office/probe-1142d/pdfmaker-off) in commit 98552818), on `drawingml.pptx`:

- **Geometry, fill rule, caps, joins, alpha and groups:** as in LibreOffice, to within 0.15pt: the presets and custom paths where written, even-odd filling, each `a:path` filled on its own, an open path with `fill="none"` unfilled, caps of 0, 4 and 4pt, joins of 6.6, 3.0 and 1.3pt, alpha blended exactly, and a group's child space scaling neither line widths nor text.
- **Dashes:** every `prstDash` as ECMA-376 gives it, and `custDash` 3 2 is Folio's `dashed`. With round caps the caps are inside the dash lengths; an empty dash gives dots a width across, three widths apart, so Folio's `dotted` (two widths apart) is `sysDot` with round caps, as in LibreOffice.
- **Line ends:** the same sizes as LibreOffice's for `triangle`, `stealth`, `oval` and `diamond` (2, 3 and 5 line widths, but not less than for a line about 2pt wide), with the same placing (the arrow types' tip at the end point, `oval` and `diamond` centred on it). `arrow` is wider than in LibreOffice: at 2.4pt, 3.5, 4.5 and 6 widths across for `sm`, `med` and `lg`. Folio's heads match within 10%: `triangle` (as `sm`/`med`), `open` (as `arrow` `sm`/`med`) and `dot` (as `oval` `med`/`med`) at 1.2 and 2.4pt; at 0.6pt none does, as no line end is smaller than for a 2pt line; `stealth` misses by 13–20% everywhere, as DrawingML's is as wide as it is long, Folio's 0.8 of its length; `bar` has none.
- **Text boxes:** the first word at the inset corner across (to 0.05pt), with zero insets and with 7.2 and 3.6pt alike; down, the glyphs' tops of 18pt text 3.1pt below the inset (LibreOffice Impress 0.8pt, Writer 0.1pt), and of 12pt text 1.8pt. A box too short for its text draws it out of the box.
- **Office Math in a text box:** PowerPoint draws `a14:m` natively, inline and display, and does not show the fallback picture.

Word 16.0 build 20527 (Microsoft 365) on Windows 11, 14 December 2026, through `probe-drawing.ps1` with the paths it gives Word cast to `[string]` (below), on every `drawingml-<panel>.docx` and `decorations-<case>.docx` and the three edits, measured with `measure.py` (the output stayed on the maintainer's machine; the figures are from #1171). The self-test passed every way in 1.1–1.6 s, and each of the 23 Word files exported in 2–3 s.

- **Geometry and groups:** every shape within 0.1pt, as in PowerPoint; a `roundRect` corner of 20.1pt for 20. Custom paths fill even-odd; nested paths in separate `a:path` elements fill each on its own. Line widths in scaled groups are 0.96–1.08pt for 1pt written, so the child space scales no line widths.
- **Dashes, caps, joins and alpha:** as in PowerPoint. The preset dashes match ECMA-376, Folio's `dashed` is `custDash` 3 2, and its `dotted` a dot one width across every three widths (`sysDot` with round caps). Alpha blends to within one level.
- **Line ends:** sized as in PowerPoint and LibreOffice. Folio's heads match a line end within 10% for `triangle`, `open` (as `arrow`) and `dot` (as `oval`) at 1.2 and 2.4pt; none at 0.6pt (18–20% off); `stealth` misses everywhere (13–20%), and `bar` has none. As LibreOffice matches `open` nowhere and `triangle` only at 1.2pt in Writer, and no line end is small enough at 0.6pt in any of the three, **heads stay drawn as shapes** (`shapes::native_end` maps none).
- **Text boxes:** the first word 0.24–0.31pt right of and 2.8–4.1pt below the inset corner; text that overflows its box runs out of it (no autofit).
- **Office Math in a text box:** **Word draws `m:oMath` in `w:txbxContent`**, inline and display, unlike LibreOffice Writer, which drops it.
- **Decorations:** a group behind the text lands on its block to within 0.6pt (D1, D2, R2's second part, S1, T1–T3). Paragraph shading is drawn over it (D2), as §11.2 expects. In a one-cell table, `layoutInCell` 1 and 0 and an anchor at the paragraph before the table agree; T4, placed from the margin, is 11.5–12.4pt off, as written (the cell's margin). Paragraph borders (D0, the control) sit 2–7pt outside the text, as Word pads them.
- **When Word paginates otherwise than the decoration was sized for, it does not follow.** Text longer than it (R1) runs 83.6pt past its end. Lengthening D1's first line to three leaves it 13.5pt short. With two lines deleted before S1, the second part's decoration starts 20pt high and runs off the page. One decoration for a whole split block (S2) runs to 841.2pt, the page's edge. Anchoring itself holds: three paragraphs inserted before D1 move its decoration with the block, still within 0.5pt. So a decoration is right where Word breaks lines and pages as Folio did, and moves with its block otherwise, but neither grows, shrinks nor splits, as in LibreOffice.

**The Word hang was the probe.** Every Word export through COM had timed out (runs two to four above, and a fifth on accf0fcd in which `SaveAs2` to a plain `.docx` hung too, with every COM add-in disconnected). The cause: `Join-Path` returns a string wrapped in a PowerShell object, and Word's `SaveAs2` and `ExportAsFixedFormat` wait forever when given one. A literal path, or the same path cast to `[string]`, saves in 0.3s and exports a PDF in 1.5s; VBScript's save was instant; PowerPoint is not affected. The probe now casts every path it gives Word. `measure.py` writes its report as UTF-8, as a cp1252 Windows console cannot print the math it reads from the PDFs.

### Effects on groups (§10.4, #1402)

`probe-groups-flipbook.ps1` on ab905558, PowerPoint 16.0 build 20527, December 2026 (results posted on #1402):

- **`group-effects.pptx` works.** All five slides play as written: entrances and exits (Appear, Fade, Wipe, Fly, Zoom), emphasis (Change Font Colour, Bold Reveal, Grow/Shrink, Pulse), the swap of two copies and the six-frame chain. Each effect reads back on its group, slide 5 (no `bldP`) as slide 1, and after a save and a re-open every effect is unchanged on the same shape ids. The writer gives whole groups entrances, exits, emphasis and swaps, keeping a `bldP` as for a picture.
- **`group-children.pptx`: PowerPoint does not keep effects on a group's children.** Of the five effects of slide 1 (on the ellipse, text box, arrow and box inside group G, and on G) PowerPoint reads one: a fade on click, retargeted from the ellipse to G; the other four are dropped. Of the four of slide 2 (nested groups) it reads one, the inner ellipse's entrance, on the outer group. The saved copy has no targets left. So the writer never writes an effect on part of a group: a change of part of a drawing written as shapes swaps the whole group, or splits.

### Flipbooks (§10.3, #1325): not yet recorded

The three files pass the Open XML SDK validator and open in LibreOffice 24.2 (which shows each formula's fallback picture), December 2026.

### Rounded blocks' text boxes and slices (§7.2, §11.2, #1727): confirmed in Word

`probe-1727/generate.py <folder>` writes documents of text boxes placed one way each (`boxes-*.docx`) and of bars behind a paragraph broken across pages, in a one-cell table and in the body (`slices-*.docx`). Word 16.0 build 20527, 22 December 2026, exported to PDF and measured from the pages' pictures:

- **A text box with the text above and below it, in a paragraph of its own.** Placed from that paragraph (`relativeFrom="paragraph"`), with an offset and an equal `distT`, it stands where it is written, and a box that grows by 56pt moves all below it by 56pt. An offset of 0 with a `distT` above 0 moves the text above the box below it. The offset is measured from above the paragraph's space before, which Word sets again below the box: the paragraph has none. Box E of the probe falls in the middle of page 2, so it does not show a box that has no room left; Folio's own output does: Word moves it whole to the next page, with what follows it.
- **A drawing anchored in the middle of a paragraph** is drawn on the page of the text it is anchored in. An offset of 0 from the margin is the top of the page's body; in a table's cell, the top of the cell's text on that page. Word repeats a cell's top and bottom margins on every page the cell goes on to.
- **Limits.** Word sets a line a few points lower than Folio and may fit a line or two fewer on a page, so the last slice of a long block can end above its last lines, and an edit that moves lines to another page leaves the slices as they were (§16.2). LibreOffice draws no shape anchored in the part of a paragraph that goes on to a new page.

### Least heights of table rows (§11.2, #1806): confirmed

Folio's own output, in Word 16.0 build 20625, 23 December 2026, exported to PDF: boxes of a header and a body with a `min-height`, and grids with `row-tracks` of 40pt, 50pt and 60pt.

- **Word adds to `w:trHeight` with `atLeast`** the largest top margin of the row's cells, the largest bottom one, also where the cells' differ, and the whole line below the row (0.5pt and 3pt). The table's own lines above its first row and below its last lie outside the rows.
- **With those taken off**, boxes and rows are within 0.2pt of Folio's.
- **Known limit**: of a 3pt rule below the first row that the table style gives (`firstRow`, from `header-rule`), Word adds only 1.1pt and draws the rest over the next row, so a first row whose least height decides comes out 1.9pt short. A thinner rule leaves less.

### Rounded blocks Word breaks across pages (§7.2, #1755): confirmed

Folio's own output, in Word 16.0 build 20527, 22 December 2026, exported to PDF. The first version, a one-cell table of a low row, the text's row and a low row, each low row anchoring its rounded end:

- **The text's row takes the cell's shading and side borders on every page**, also after ten more lines are typed. With the table half a border inside the shapes, the lines meet: no step on the left, 0.07pt on the right (0.18pt in the shading of a block with a left border only). LibreOffice shows a step of about 1.4pt on the right of an indented block; Word does not.
- **A row whose first paragraph is kept with the next is kept whole** with the row after it. A text of several pages that started with a heading left its rounded top alone on a page.
- **A low row after the text goes to the next page alone** where the text's last line fits and it does not (the last paragraph moved down by 52pt to 60pt), with the shape anchored in it.
- **`w:trHeight` with `atLeast` does not count the cell's top and bottom margins**: a header's row of 34.7pt with margins of 2.85pt each was about 5.5pt taller.
- **LibreOffice** drops some shapes anchored in the part of a cell that goes on to a new page, so the bottom is anchored in a lowest row of its own, not at the end of the text's cell.

The second version, with a header's row of three cells, a leading heading in a row of its own and the bottom anchored in a 1pt row after the text:

- **A block that starts with a heading** stays on one page with it, with no gap in the background between the two rows.
- **The rounded bottom is on the page of the last line** wherever Word breaks. With the text moved down by 48pt to 60pt it reaches into the page's bottom margin, whole, and only the empty row after it goes to the next page, where what follows the block starts lower by its height (20pt here).
- **A header's row grows** by a line (20.2pt) for a second line typed in it, with no gap in the background or the side lines. Its text starts 3.2pt lower below it than Folio's, as Word puts a line's leading above its text.
- **Text typed after Enter at a paragraph's end has the format of its mark**, not of the text before it: a header's bold is now on its mark as well as on its text, and a second line typed in it is bold.
- **The background of a cell after one with a right border** starts at the middle of that border and ends as much before its own right border (2pt and 1pt lines: a white line of 0.84pt), where only the first cell names the border. A cell that names its own left border starts and ends at its lines' inner edges, so the cell after a header names the header's border too, and the white line is gone.

### Line spacing and list indents (§7.2, §11.3, #1728): confirmed

`line-spacing.pptx` exported as PDF by PowerPoint on Windows, December 2026. The baseline of the first line below its box's top, in points:

| Font | 16pt | 24pt | 30pt | 40pt | 100% | 150% |
|---|---|---|---|---|---|---|
| Source Serif 4 | 12.0 | 18.1 | 22.6 | 30.0 | 18.1 | 27.0 |
| Calibri | 12.0 | 18.7 | 22.6 | 30.0 | 18.7 | 27.0 |
| Arial | 12.0 | 19.5 | 22.6 | 30.1 | 19.5 | 27.1 |
| Cambria | 12.1 | 19.5 | 22.6 | 30.1 | 19.5 | 27.1 |
| Times New Roman | 12.1 | 19.4 | 22.6 | 30.1 | 19.4 | 27.1 |

- **An exact spacing puts the baseline three quarters of it below the line's top**, in every font. The exception is 1.2 times the font size, which is also what 100% gives: there the font's own line of single spacing shares it, its line gap above the text as in Word: STIX Two Text, with a gap of 0.25em, stood 0.81 of the line down, not the 0.76 of its ascent and descent (#1969).
- Lines are one spacing apart, and `spcBef` adds to that in full. The small run changes nothing.
- **A percentage other than 100% puts the baseline three quarters of the line below its top too**, in every font (the 150% column; #1960: at 137.5% and 20pt the first line stood 5.4pt lower than at 100%). **Below 100% the line is cut above the text** and keeps below the baseline what single spacing has there (#2010): STIX Two Text at 20pt, with 4.57pt there, had 4.5pt at 91.7% (lines of 22.1pt) and at 83.3% (19.9pt), so the baseline was 17.5pt and 15.4pt down.
- **In a table's cell the last line above 100% is cut below its baseline** to what single spacing has there (#1986): at 137.5% and 20pt STIX Two Text took 29.4pt for a line of 33pt, so text anchored in the middle of its row stood 1.9pt lower than whole lines would, and at its foot 3.7pt lower. The margins `marT` and `marB` and the space between paragraphs were kept to 0.3pt. Without a window PowerPoint does not draw rows again that typing makes taller.
- **A text box that grows with its text cuts its last line the same way** (#2228): PowerPoint set a box around 22pt Source Serif 4 at 155% to its margins and 41.3pt a line, less 3.6pt, on its first edit. It keeps a taller saved height until then.
- **PowerPoint's pictures of a slide ignore a table style that only the file defines** (#2228): `Slide.Export` drew a table in one with a full grid. Its built-in styles, known by their ids, and lines set on the cells are drawn: `Table.ApplyStyle` in a new presentation accepts only such an id.
- **`normAutofit`'s `lnSpcReduction` is taken off the percentage** (#1960): 137.5% less 20% is 117.5%, lines 21.2pt apart at 15pt, not 80% of 137.5%. **`fontScale` gives whole sizes**: 20pt at 82.5% was set at 17pt, at 97.5% at 20pt, at 95% at 19pt; at 85%, 13, 26 and 27pt at 11, 22 and 23pt: the nearest, a half up.
- **A line with a formula grows as a whole with the percentage** (#1960): a fraction's line of 35pt was 48.1pt tall at 137.5%, its baseline 43.5pt below the one above. **At 100% a line with a stacked fraction reaches 1.1 times the font size above its baseline** (#2010): 22.0pt at 20pt, for `s/t` and for a numerator with subscripts, in STIX Two Text, whose own line has 19.4pt; a superscript in the numerator adds its rise (27.4pt).
- **List items.** `marL="0" indent="22pt"`: the bullet stands at 0, the first line's text at 22pt and the lines after at 0, as Folio sets a marker that does not hang. `marL="40pt" indent="-18pt"`: the bullet at 22pt and every line at 40pt. With `indent="0"` the text follows the bullet with no gap, whatever tab stops the paragraph has.
- **Word** sets the baseline of an exactly spaced line four fifths of the spacing below its top: 36.0pt down a line of 45.0pt (Cambria), and in the discs of `tests/corpus/discs` 8.8pt down one of 11.0pt (Source Serif 4), where the text rectangle of a shape starts its line's width further in.
- PowerPoint embedded Calibri for Source Serif 4 in the PDF but set the lines by Source Serif 4's own metrics.

### Formulas in the labels of drawings on slides (§9.4, #1912): confirmed, with limits

One formula per text box, starting with an x on the line's baseline, exported as PDF by PowerPoint 16.0 build 20625, December 2026. The baseline below the box's top, in points:

| Size, spacing | Text | x = mg | v with both scripts | F/2 | √(l/g) | k over n | Two lines |
|---|---|---|---|---|---|---|---|
| 11pt, 100% | 10.3 | 10.3 | 10.7 | 13.2 | 17.7 | 10.5 | 13.8 |
| 11pt, 17.6pt | 13.6 | 13.6 | 13.4 | 12.7 | 11.1 | 11.2 | 12.5 |
| 11pt, 26.4pt | 19.6 | 19.6 | 19.4 | 18.7 | 17.1 | 19.3 | 18.6 |
| 11pt, 35.2pt | 26.4 | 26.4 | 26.1 | 25.5 | 25.9 | 23.9 | 25.3 |
| 20pt, 100% | 18.7 | 18.9 | 19.5 | 23.9 | 32.1 | 19.0 | 25.2 |
| 20pt, 32pt | 24.1 | 24.1 | 23.8 | 22.5 | 19.5 | 19.6 | 22.3 |
| 20pt, 48pt | 36.1 | 36.1 | 35.9 | 34.5 | 31.5 | 35.7 | 34.3 |
| 20pt, 64pt | 48.1 | 48.1 | 47.9 | 46.5 | 47.4 | 43.5 | 46.3 |

- **At 100% a formula stands lower in its box the taller it is.** An exact spacing puts text and formulas of letters and scripts three quarters of it below the line's top, and a fraction 0.04 to 0.1 of its size higher than that.
- A root over a fraction and a limit stand up to a quarter of their size higher, not steadily: the shift jumps between spacings.
- The numerator's baseline stands 0.59 of the size above the formula's and the denominator's 0.50 below it, where Folio's math font has 0.39 and 0.35: with the baselines level, a denominator touched the arrow under it.
- PowerPoint cuts nothing off, and text turned by a quarter follows the same rule.

### Neighbouring frames (§11.2, #1740): confirmed

Word 16.0 build 20527 on Windows 11, 22 December 2026, on a hand-made document of bordered and filled paragraphs, exported as PDF and measured:

- **Word joins the frames of consecutive paragraphs** whose borders, their distances from the text and their indents are the same. A right indent 1 twip larger on the second keeps the two apart, for rules at one side, whole boxes and fills without a border alike.
- **A different `w:space` on one paragraph splits a box**, so every paragraph of an element says the same.
- **Restyling:** a style based on a framed one that changes only `w:ind` takes the new borders and fill of the one it is based on; one that writes only some sides in `w:pBdr` takes the others from there, and keeps its own.
- **Line spacing:** with `atLeast`, the height of the first line beyond its text stands above the frame, not in it: 7.1pt of an 18pt line of 9.5pt Arial, so neighbours stand that much further apart and a one-line rule is 10.9pt tall. With `exact` and with a multiple the frame holds the whole line, `exact` with the extra height above the text and a multiple with it below.
- **LibreOffice differs:** it joins fills without a border whatever their indents, and does not split a box at a different `w:space`. Judge both in Word.

### Side borders of frames in table cells (§11.2, #1884): confirmed

Word 16.0 build 20527 on Windows 11, measured on 23 December 2026 in the PDFs Word exported on 22 and 23 December from the corpora `acceptance` and `fitted` and hand-made documents of framed paragraphs:

- **Word draws a paragraph's side borders 1.5pt further out** than their `w:space` and width say: the outer edges of borders 0.25, 0.75 and 2pt wide, 2, 6 and 8pt from the text, all stand 1.4 to 1.5pt outside the indent less both.
- **A table cell cuts them off.** In the acceptance mark scheme the cell ends at 538.6 and the answers' right border runs from 539.6 to 540.1, so it is in the PDF but not seen. A left border at the cell's edge is lost in the same way (`fitted`).
- **What Folio writes** (D-1884-1): in a cell the sides' `w:space` is 2pt less. It is in whole points, and 1pt less would leave the border half a point past the edge; 2pt less puts it half a point inside.
- **Folio's own files**, the same day in Word 16.0 build 20625: every box of `acceptance`, `fitted`, `practical` and a sample has its side borders. They stand 0.5 to 0.7pt inside the cell in the mark scheme and the sample, so Word still draws them 1.4 to 1.5pt further out than written, inside and outside cells.
- **LibreOffice differs:** it draws the sides where `w:space` says, so in a cell they now stand 2pt inside Folio's box, whole and with the text in its place.

### Dashed and dotted paragraph borders (§11.2, #1761): confirmed

Word 16.0 build 20527 on Windows 11, 22 December 2026, on a hand-made document of paragraphs ruled below and framed, 0.5 to 6pt wide, exported as PDF and measured. In widths of the line, the same at every width and on every side:

| `w:val` | Dash | Gap | Folio's |
|---|---|---|---|
| `dashed` | 3 | 1 | 3 and 2 |
| `dashSmallGap` | 4 | 1 | |
| `dotted` | 1, square | 1 | round dots, one every 2 |

### Frames around deeper paragraphs and first-line indents (§11.2, #1759, #1773): confirmed

Word 16.0 build 20527 on Windows 11, 22 December 2026, on hand-made documents of framed paragraphs at different indents, exported as PDF and measured.

- **Word joins frames by where they start**: at the lesser of a paragraph's first line and its left indent, not at `w:left`. A paragraph at `w:left` 20pt with `w:hanging` 20pt stands in the frame of one at 0.
- **A tab at the start of a hanging line stops at the left indent**, without a stop of its own and past the default stops, also in justified, right-aligned and centred text; centred text is centred between its indents with the tab. Later tabs and a right stop keep their places. A second tab goes on to a stop past the indent.
- **A display formula (`m:oMathPara`) hangs without a tab**: it joins the frame, but Word leaves its indents out, so the sides beside it stand further out by their space and width (#1767).
- **`w:firstLine` keeps the frame whole**, on the paragraph or in its style.
- LibreOffice agrees on all but the formula, whose frame it does not move.
- **Folio's own file** (`tests/corpus/indents`), the same day: each box in one frame but for the formula's sides, the later paragraphs of list items at the place Folio's PDF gives them within 0.2pt, and first lines 14pt in, in the text, in a box and in a list item in a box.

### Numbered formulas, wide numbers and padding (§11.2, #1750, #1751, #1752): confirmed

Measured in Word 16.0.20527 on 22 Dec 2026 with hand-written packages.

- **A formula in a numbered paragraph is inline**, with small fractions, whatever it is written as: alone as `m:oMathPara`, between tabs, or in the `#` form of a numbered equation. `m:argSz` and `m:mathPr` do not change its size. A number in a text frame (`w:framePr`) leaves the formula a display but moves its middle, and LibreOffice drops the number.
- **A table row without borders keeps it a display**: the numbered paragraph, empty, in a cell as wide as its gutter (`w:tblInd` at the item's place, `w:vAlign` centre, no cell margins), the formula in the next, centred in that cell. The list counts on through it.
- **A number wider than its gutter** is followed by a tab to the next default stop, half an inch on. A paragraph tab stop where the number and its space end takes the text there, at an indent and in a frame too, where the label starts with a tab of its own.
- **Indents in a style** (`w:ind`) move its text, frames and display formulas in. A left indent in the paragraph keeps the style's right one. A table with `w:tblInd` 600 starts 30pt in.

### Formulas that nothing stands above (§11.2, #1993): confirmed

Word 16.0 build 20625 on Windows 11, 24 December 2026, on hand-made documents of display formulas of 10pt, exported as PDF and measured.

- **A multiple below single spacing** (`w:line` under 240, `auto`) takes 11.72pt times what it is short of 1 off the line, and what follows goes up by as much, whatever the formula. The formula goes up by a share of it:

| | Share, unnumbered and numbered | Cut in a cell once up by |
|---|---|---|
| Text's height | 0.79 | - |
| Root | 0.81, 0.76 | 2.1pt |
| Matrix | 0.46 | 1.6pt |
| Fraction, several lines | 0.43 | 1.3pt |
| Root of a fraction | 0.33, 0.26 | 2.1pt |
| Integral with limits | 0.19, 0.16 | 1.9pt |
| Sum with limits | -0.09 | - |

- **Only a table's cell cuts a formula off**, at the top of its content; a page's top does not at any multiple. A sum that ends its cell loses its lower limit at a multiple of 28/240.
- **Below, a cell cuts off what a multiple has no room for** (#2057, at 11pt): Word makes the line of a formula no lower than its lowest letter, so at 181/240 the tails of `q` and `y` in a denominator go, and more of a fraction or root in one; at 240/240 every formula was whole. A fraction whose denominator holds another goes down, not up, at that multiple.
- **A third fraction in a numerator's numerator**, or a root of a fraction in a numerator, reaches 0.3 of the font size further up than Folio's, besides the 0.24 of a fraction (#2057).
- **A formula in a line of text** makes the line as high as it needs, a fraction 0.24 and a sum 0.455 of the font size more above the baseline than Folio's, and an `atLeast` line higher than that leaves the rest above it (#2057).
- **A formula's own space before** moves it down twice and what follows it once, after text, after a table and first in a cell; at a page's top both move once.
- **In a footnote** a formula with single spacing stands where one in the body does.

### Line spacing in frames (§11.2, #1763): confirmed

Word 16.0 build 20527 on Windows 11, 22 December 2026, on hand-made documents of boxes and rules around 9.5pt Arial in lines of 18pt, exported as PDF and measured. In points, beside Folio's PDF:

| | Folio | `atLeast` | Multiple, half the leading moved up |
|---|---|---|---|
| Box's top edge to the first baseline | 18.3 | 14.9 | 18.8 |
| Last baseline to the box's foot | 11.7 | 8.0 | 11.0 |
| Between two boxes 8pt apart | 8.0 | 15.1 | 8.3 |
| Height of a one-line rule | 18.0 | 10.9 | 18.0 |

- **Single spacing.** A multiple counts from the face's typographic ascent, descent and line gap where OS/2's `USE_TYPO_METRICS` is set, else from its Windows ascent and descent and what the `hhea` line gap has beyond them. Four faces at 20pt: Arial 23.0, STIX Two Text (flag set) 25.0 and not the 29.8 of its Windows metrics, and two made for the probe, one with the flag, 27.0, and one without, 32.0.
- **A multiple sets the extra height below the text**, inside the frame. A line with a formula or a picture gets the text font's extra added, not its own height multiplied, so a line with a fraction is 4 to 5pt taller than Folio's; larger text in a line is multiplied by itself.
- **Exact lines** let a tall word cross the frame, and a fraction typed later ran into the next line. A zero-width character of a larger size and a list label add no height.
- **Around frames:** with half the leading added above the first frame and taken off below the last, text and boxes stand 13.7 and 20.5 apart (Folio 13.7 and 20.3), and frames one after the other 8.3 and 5.0 (8 and 5).
- **Folio's own files**, nine of them, among them the corpora `answers`, `practical`, `fitted`, `bodybox`, `callouts` and `acceptance`, open without a repair and cut nothing off. Down a page, the baselines of boxes, fills and text keep the PDF's distances to within 1pt; text beside a rule at the left stands 3.5pt higher in its frame, and in a box with 2pt of padding 2pt higher. Only exported PDFs were measured, not Word's screen. A formula on a line of its own takes no notice of its paragraph's indents, so its piece of a box is wider by the padding (known since #1730).
- **LibreOffice differs:** it leaves the first line's extra of a multiple out of the frame. Judge frames in Word.

### Points of pictures and margin boxes (§7.1, §11.2, #965): confirmed

Measured from PDFs that Word 16.0 build 20527 exported of hand-written files on Windows, December 2026, with a picture 30pt high in lines of 12pt text and one 100pt wide in a column:

- **A picture's run position moves it.** Lowered by 4.5, 12 and 30pt and raised by 12pt, it lands within 0.1pt, in single and in `atLeast` spacing and in the middle of a longer paragraph. The text keeps its line, and the line grows to hold the picture.
- **A picture is lowered by its own height at most.** Asked for 40pt, it went down 30, and the line still grew by 40.
- **An exact spacing cuts the picture off at the line,** lowered or not.
- **An indent on one side centres a picture by any point of it:** twice the distance of the point from the picture's middle, within 0.2pt, in a column and in a margin box where it just fits. A picture too wide for that is not moved all the way.
- **A box set off from its line** (`relativeFrom="line"` with an offset of 12pt either way) stands within 0.1pt, on the page its paragraph starts on and on the two after it.
- LibreOffice ignores the position of a picture, so its pages do not show it.
- **Folio's own files** (#1819), 23 December 2026: thirteen pictures in lines within 0.1pt of the PDF. Margin boxes placed by Folio's distances stood off their lines, notes 2.9pt low and figures 2.6pt high at the default leading, 3.6 low and 6.2 high at a leading of 10pt. That is what Word's lines give: in `atLeast` spacing the whole height beyond the text stands above it, a typographic line gap included, a picture alone on its line stands at the line's top, and the space before a text box's first paragraph is kept. With the distance the writer now adds, measured again in Word the same day (build 20625, 37 boxes in five files, a baseline grid, spaced and framed headings and framed notes among them), a note's text and a figure's picture stand within 0.6pt of the PDF's, and captions below pictures 1.1pt high at the default leading, 4pt at 10pt. Two kinds are further off: a note beside a line that starts its paragraph with a tall formula, 5.2pt high, as Word's formulas are taller than Folio's, and a box Word cannot set as high as it asks because Word's page breaks before its paragraph. At a leading of 0, where Word's single spacing is higher than Folio's line, a box beside a later line of its paragraph is off by what the lines before it have grown.
- **Embedded subsets of one font seem not to be kept apart.** In files opened one after another in one Word, letters that the first file's subset lacked came out in Cambria and Calibri, though each file embeds them. Start a new Word for each file that embeds fonts.

### Horizontal space (§4.2, #1345): confirmed

One space whose character spacing makes it 2, 6, 18 or 60pt wide, in 12pt and 24pt Arial, measured from PDFs that Word and PowerPoint (16.0.20527, 22 Dec 2026) exported, and through COM; no repair in either.

- **Width.** In lines that are not justified both draw it within 0.1pt at 12pt and 0.3pt at 24pt (0.05pt through COM), at a paragraph's start and narrower than a plain space too.
- **Justified lines.** Word stretches or shrinks a breakable one in proportion to its width, not by as much as the other spaces: 6pt became 7.6 in a loose line, 18pt 17.0 and 60pt 56.1 in lines it shrank. A no-break one keeps its width. PowerPoint keeps both, to within 0.4pt.
- **Line ends.** One that ends a line takes no room, right-aligned and justified lines included, and with a no-break one the words on both sides go to the next line together.
- **LibreOffice** draws one narrower than a plain space as a plain space.

### Quoted text in small parts of formulas (§8.3, #1982): confirmed

Word 16.0 and PowerPoint 16.0 on Windows 11, 23 and 24 December 2026, on decks and a document of formulas with quoted text in scripts, limits, fractions and cases, exported as PDF and measured.

- **PowerPoint never makes normal text (`m:nor`) smaller**: it stands at its run's `sz`, 19pt beside letters of 13.9 and 11.4, in scripts and in the fractions of a line. `m:box` with an `m:argSz` and a run without `sz` do not change that. Word makes it as small as the letters beside it.
- **Upright letters (`m:sty` `p`) take the letters' size** at every level, and keep it when the formula is set to 40pt, where normal text in a smaller size of its own goes to 40pt beside 29.2.
- **PowerPoint's own sizes** are 0.73 of the text in a script and 0.6 further down and in a root's index. Each fraction of an inline formula goes one step down; a display's do not, one inside another included.
- **Characters.** A typed hyphen is a minus sign in normal text and upright letters alike, and U+2010 a hyphen in both; a straight apostrophe is a prime and U+2019 an apostrophe. In upright letters the space after a comma or a full stop is lost, a no-break one too, and U+2004 stays (4.6pt); other spaces stay (2.9pt). `:` `;` `=` `>` `+` `&` `/` `%` `#`, digits, accents, Polish letters, curly quotes and an en dash stand as in normal text; `*` is the centred ∗ in both.
- **`m:lit`** beside `m:sty` fails the repair check: PowerPoint drops the upright style when it saves.

## Notes for the writers

What a writer must do that the specification does not spell out:

- **PPTX build groups.** Every effect on a whole shape needs its own build group: a `grpId` on the effect and a `bldP` for it. When two effects on one shape share a group, PowerPoint keeps the first and drops the rest without a repair prompt. Effects on paragraphs of one text build share a group with `build="p"`.
- **Effect XML.** The behaviours of each preset follow what PowerPoint writes for it (`generate.py`, `effect_def`). PowerPoint maps them back to its presets by `presetClass` and `presetID`.
- **First automatic effect.** An effect that starts with the slide has `nodeType="afterEffect"` in a click group whose start conditions are `delay="indefinite"` and `evt="onBegin"` on the main sequence.
- **DOCX compatibility mode.** `w:compatSetting compatibilityMode=15` keeps Word out of compatibility mode, whose layout differs.
- **DrawingML line ends.** `headEnd` is at a path's first point and `tailEnd` at its last, so Folio's `head` (at the last point) is a `tailEnd` and `tail` a `headEnd`. `custDash` lengths are in thousandths of a percent of the line's width, and a dash may not be empty (`d` at least 1).
- **Groups.** A group's child space scales its children's geometry only, not their line widths or text, so a group need not be written at scale 1 for its lines to stay true.
- **Office COM from PowerShell.** Give Word paths as `[string]`: Word's `SaveAs2` and `ExportAsFixedFormat` hang on the PSObject-wrapped string that `Join-Path` returns. A Word `Paragraph` object follows its paragraph mark, so after a split it refers to the second half. PowerShell variable names are case-insensitive, so `$s` and `$S` are the same variable.
