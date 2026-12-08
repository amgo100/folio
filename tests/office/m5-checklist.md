# M5 "DOCX": the Windows session

One session on Windows with Word and PowerPoint (Microsoft 365) closes M5's exit check (#116, SPEC §15): every DOCX and PPTX file Folio writes opens without a repair, and changing a main style in Word restyles all its instances. Part A is scripted and takes about half an hour, mostly unattended. Part B is the checks by eye that the milestone's pull requests asked for, grouped by file. Part C is optional and needs a Mac.

What Linux already covers (`python tests/office/check.py --require-validator --restyle`, see the README): every package reads, passes the Open XML SDK validator and opens in LibreOffice, and changing each main paragraph and character style in LibreOffice restyles exactly the text it should. Word is what is left.

## A. Scripted (about 30 minutes)

Before you start: close Word and PowerPoint, and check that Source Sans 3 and STIX Two Text are **not** installed (Settings › Personalisation › Fonts; search for each). If they are, the font items in B are not testable on this machine; note that.

1. **Write the packages.** On any machine with the repository at `main` and Rust (Windows included):

   ```
   cargo test -p folio-testkit --test it --locked golden::ooxml
   ```

   with the environment variable `FOLIO_OOXML_OUT` set to an empty folder, for example in PowerShell:

   ```
   $env:FOLIO_OOXML_OUT = "C:\m5\packages"; cargo test -p folio-testkit --test it --locked golden::ooxml
   ```

   Run it on `main`, or on the branch under test. The test must pass. The folder then holds 33 files (26 `.docx`, 7 `.pptx`), named `<corpus project>-<variant>.<ext>`. Copy it to the Windows machine if you wrote it elsewhere. (`python tests/office/check.py --out C:\m5\packages` does the same and checks the files in LibreOffice, if LibreOffice and .NET are installed.)

2. **Run the probe.** In PowerShell, from the repository:

   ```
   powershell -ExecutionPolicy Bypass -File tests\office\probe-outputs.ps1 -In C:\m5\packages -Out C:\m5\results
   ```

   Word and PowerPoint stay hidden; do not use them while it runs. For each DOCX it opens the file without a repair, records its styles, pages, pictures and equations, exports a PDF, saves a copy and reads it again, then runs the restyle check: each main paragraph and character style in turn (`Question`, `Part`, `Answer`, `Normal`, `Heading 1`, `Example`, `Mark Code`, `Key Term`, …) is underlined and coloured #123456. All text in that style or a style based on it must change, in each property no style between them sets (the variants `Example 2`–`4` under `Example`, `Part` under `Question`), and no other text may. This covers the Word check of the style mapping asked for in #106 (PR #990). For each PPTX it records the slides and effects, exports PNGs, plays the deck into a video and reads a saved copy again. It prints `ok` or `FAIL` per file and ends with `wrote C:\m5\results`.

   If it stops with an error, send the last screen of output. A file that hangs Word: end `WINWORD.EXE` in Task Manager, move the file out of `C:\m5\packages`, run again, and say which file.

3. **The #698 fixture (PR #1026), on the same machine.** This one is measured from the PR's branch:

   ```
   git switch claude/698-office-extended
   powershell -ExecutionPolicy Bypass -File tests\office\probe-word.ps1 -Out C:\m5\fixtures
   git switch main
   ```

4. **Send back** (a zip is fine):
   - `C:\m5\results\outputs.json`;
   - for each file `outputs.json` lists under `failures`: its PDF (Word) or its folder of PNGs and MP4 (PowerPoint) from `C:\m5\results`;
   - the whole `C:\m5\fixtures` folder (`word.json`, `extended-block.pdf` and the other PDFs);
   - this checklist with part B ticked, and a line for each item that failed.

## Results, 2026-12-08

Two sessions on Windows 11 with Microsoft 365. The second ran on `claude/116-docx-acceptance` at 6676f0a.

- **Part A:** all 33 packages open in Word and PowerPoint without a repair and read the same after a save. `outputs.json` lists no failures. Every restyle check passes, character styles included. **M5's exit criterion is met.**
- **Re-checks of #1058 and #1059:** all pass. Word's Save As keeps every mark at the right margin. `deck-slides` is 32/20/20/12 pt with the footer centred. A master restyle reaches every slide and survives a save and reopen.
- **Slide shows:** every deck plays to the end, the guide's two decks and the starter included.
- **Part B failures, filed under #985:**
  - #1063: a justified line before a line break, Mark Code not bold, the document grid's type, Insert Table's style, the next style after Part, and contents entries as `Title,1`;
  - #1064: margin notes over the text;
  - #1065: a float's caption on the next page;
  - #1066: clearing below wrap floats;
  - #1067: no slide-number placeholder;
  - #1068: formulas in PowerPoint table cells as plain text;
  - #1069: CFF faces ignored when embedded (since D-1069-1 = C, CFF faces are not embedded, with an `embed-fonts-cff` warning; conversion is #1077).
- **Newly seen, outside the items:** #1071 (numbered displays inline-size in Word), #1072 (a part's text separated from its answer lines at a page break), #1073 (PowerPoint footnote marks not raised), #1074 (an untitled example collapsing to a strip); hyphenation and lines mixing formulas and text are in #1063.
- **Not covered by the corpus (#1070):** paper-table's repeated header row, framed answer lines, a running header in DOCX, a template's own contents styles, and a formula in coloured caption text.
- **Not done:** Ctrl+click, and editing an equation by hand.
- **Not run:** Part C (Keynote).

`m5-results.md` is the ticked copy of Part B from that session, item by item, with how each was checked. The notes after the items below summarise it where an item did not pass.

## B. By eye

Open each file from `C:\m5\packages` by double-clicking. A file that asks to repair itself fails A already; say so here too. Tick an item when what it says is true.

When Word asks "This document contains fields that may refer to other files. Update the fields?", answer **Yes** unless the item says otherwise. Folio's PDF of the same build is the reference where an item compares with it: `cargo run --bin folio -- build --root tests/corpus/<project>` writes it to that project's `out/` folder.

### `acceptance-exam.docx` (the acceptance paper)

- [ ] **Fields on open (#1103).** Open it: Word does not ask to update fields, as the paper has no contents. References read "Figure N", "Equation N", "Question N" and "page N" with numbers, never "Error!", and "Data and formulae … on page 7" reads page 7.
- [ ] **Fields, after the update.** Ctrl+A, F9: the same references still read correctly, and page numbers follow Word's pages (page 7 stays page 7).
- [ ] **Links.** Ctrl+click a reference to a question and one to an equation: Word jumps to it. — *2026-12-08: not done.*
- [ ] **Question layout.** Each question number stands in its cell beside the question's text; parts are list paragraphs below it.
- [ ] **Part labels.** (a), (b) and (i), (ii) hang to the left, and the lines of a part's text start at one edge.
- [ ] **Marks.** Each part's marks, such as [2], sit flush with the right margin.
- [ ] **Answer lines.** Every ruled answer line is drawn (count a part's lines against the PDF), and the lines of one part are on one page.
- [ ] **Justified lines.** A line of a justified answer that ends in a line break is not stretched across the page. — *2026-12-08: fails, #1063.*
- [ ] **Restyle by hand.** In the Styles pane (Home › Styles, the small arrow), right-click **Question** › Modify › Format › Font colour red › OK: every question's text turns red, and so does every part, as **Part** is based on **Question**; the title, the instructions and the headings stay as they were. Then Modify **Part** (blue): every part turns blue and the questions stay red. Close without saving.
- [ ] **SUVAT display (formula sheet).** The four lines' `=` signs line up; each number (1) to (4) is flush right on its own line.
- [ ] **Equation editing.** Click into the SUVAT display: Word's equation editor opens and shows the `#(n)` numbering. Change a symbol in one line: the other lines and numbers stay. — *2026-12-08: not done.*
- [ ] **Next equation number.** After updating fields (Ctrl+A, F9), the next numbered display shows (5).
- [ ] **Equation bookmarks.** Insert › Bookmark lists `eq_v`, `eq_s`, `eq_v2` and `eq_s2`. The references to `eq_v` and `eq_s2` in the text go to those lines (Ctrl+click), and still do after you edit an equation. — *2026-12-08: the Ctrl+click and after-edit parts were not done.*
- [ ] **Bold in formulas.** Bold symbols in formulas (vectors) show bold, and a formula in bold text, where there is one, is bold too.
- [ ] **Formula colour and size.** A formula in a caption or a footnote takes that text's colour and size. — *2026-12-08: not covered by the corpus, #1070.*
- [ ] **Footnotes.** Footnotes are at the foot of their page, numbered as in the PDF.

### `acceptance-markscheme.docx`

- [ ] Opens without a repair; the same two field checks as the exam: references and page numbers read correctly before and after the update.
- [ ] **Answers.** Each part's answer stands under the part, framed as in the PDF; mark codes such as M1, A1, B1 are bold. — *2026-12-08: mark codes not bold, #1063.*
- [ ] **Restyle by hand.** Modify **Answer** (red) and **Mark Code** (green) as above: every answer and every mark code changes, nothing else does. Close without saving.

### `acceptance-markscheme.pptx`

- [ ] Opens without a repair. Each question is a slide titled *Question N (M marks)*; each click shows the next answer; mark codes are bold; the marker's notes are the speaker notes.
- [ ] Formulas are editable equations (double-click one: the equation tools open), not pictures.

### `paper-table.docx` and `paper-exam.docx`

- [ ] `paper-table.docx`: each question's mark scheme is a four-column table, the marker's notes in their column, the header row repeated on each page the table continues on. — *2026-12-08: the header row is not covered by the corpus (no table continues onto a page), #1070.*
- [ ] `paper-table.docx`: Modify **Question**, then **Part**, then **Mark Code**, each in its own colour: each restyles all its instances and nothing else.
- [ ] `paper-exam.docx`: questions and parts laid out as in the acceptance exam.

### `templates-notes.docx` (render templates)

- [ ] **Example boxes.** Each example is a framed box (border and fill) or a one-cell table with a header and a body, as in the PDF.
- [ ] **Restyle by hand.** Modify **Example** (red): the text of every example turns red, including the examples in `Example 2`, `Example 3` and `Example 4` (in the Styles pane, *Show Preview* names a paragraph's style), unless such a variant has a colour of its own; nothing else changes.
- [ ] **Trailer tab.** A line with text at the right margin (a trailer) is flush right even in an indented paragraph.
- [ ] **Framed answer lines.** Ruled lines inside a framed element: each line is drawn once; consecutive lines are not merged into one rule. — *2026-12-08: not covered by the corpus, #1070.*

### `answers-worksheet.docx`

- [ ] The sketch box, the 4- and 9-line answer spaces, and the lined, fixed (25 mm) and 1.5 × answer frames have about the heights of the PDF's (within a line).
- [ ] Each page starts with the same item as the PDF's page.
- [ ] The hidden hint takes its space and shows nothing.

### `grid-notes.docx` (baseline grid)

- [ ] Body lines are one grid line apart, also after headings, displays and ruled lines. (Turn on View › Gridlines with Layout › Align › Grid Settings set to the document's grid, or compare line positions with the PDF.)
- [ ] The space between two paragraphs is the larger of the first's space after and the second's space before, not their sum (compare a heading's distance from the text before it with the PDF).
- [ ] Layout › Page Setup › Document Grid shows the grid's pitch (14 pt). Note where Word puts the baseline in a line of exact height. — *2026-12-08: the grid's type is wrong, #1063.*
- [ ] After a table, lines come back onto the grid on the next page at the latest.

### `wordnotes-handout.docx` (footnotes and notes)

- [ ] Footnote numbers restart on each page.
- [ ] A note with a custom mark (†, \*) shows the mark once at the start of its text, not twice.
- [ ] A margin figure made a footnote shows its picture and caption inside the footnote.

### `margins-margins.docx` (margin notes)

- [ ] Margin notes stand in the margin beside the line of their anchor, on right- and left-hand pages, and do not overlap each other.
- [ ] The body text does not run under them. — *2026-12-08: fails, #1064.*

### `masters-booklet.docx` (sections)

- [ ] Headers and footers differ for the first, odd and even pages as in the PDF; page numbers count as in the PDF.
- [ ] A running header (the current section's title) shows the right title on each page. — *2026-12-08: not covered by the corpus, #1070.*
- [ ] The first page's own top margin is not expected (Word has one set of margins per section; the export report says so).

### `floats-floats.docx` and `wrap-wrap.docx` (floats)

- [ ] `floats`: each figure stands on the page the PDF puts it on, at about its place (top or foot of the page); its caption is editable text below or above it; a page of figures starts a page. — *2026-12-08: a caption lands on the next page, #1065.*
- [ ] `wrap`: each wrapped figure sits against its side of the page, with text running beside it on the other side. — *2026-12-08: clearing below a wrap float fails, #1066.*

### `tables-results.docx` (tables)

- [ ] Header rows repeat on each page a table continues on; rows are not split across pages unless the PDF splits them.
- [ ] Column widths match the PDF's.
- [ ] Insert › Table in an empty paragraph: the new table has Folio's light rules (the default table style **Folio Table**). — *2026-12-08: the new table does not take Folio Table, #1063.*

### `breaks-notes.docx` (page breaks)

- [ ] Every block that starts a page in the PDF starts a page in Word, including a table that starts a page.

### `gaps-exam.docx` and `gaps-markscheme.docx` (numbering with gaps)

- [ ] Question numbers and part letters match the PDF's, gaps included (Question 4 after Question 2).
- [ ] Put the cursor at the end of a part, press Enter: the new paragraph continues that list without renumbering the questions after the gap.
- [ ] Figure numbers (SEQ fields) match the PDF's after Ctrl+A, F9.

### `groups-exam.docx` and `groups-markscheme.docx` (contents and references)

- [ ] On open, Word offers to update fields (the contents' `TOC` fields are flagged as stale, #1103). Answer **No** first: the contents and the list of figures show Folio's entries, each as `Title, 4` (title, comma, page), and references read "Figure N", "Question N", "page N". — *2026-12-08: the entries read `Title,1`, #1063.*
- [ ] Close, open again, answer **Yes**: the entries are still Folio's titles; page numbers follow Word's pages, not all page 1 (#1103: the contents are updated on opening through `w:dirty`); the references in the text, "page N" included, keep their numbers; a figure entry may keep its caption's full stop (D-65-2).
- [ ] A reference to a numbered item (`REF \n`) gives its number without a full stop (`1`, not `1.`).
- [ ] A page break before the contents is still there after the update.
- [ ] Ctrl+click an entry and a reference: Word jumps to the target. — *2026-12-08: not done.*

### `wordtemplate-answers.docx` and `wordtemplate-worksheet.docx` (Word templates)

- [ ] Text uses the template's look (its fonts, colours and its `Normal`), and the template's header and footer appear.
- [ ] Modify the template's **Normal** (red): all plain text turns red.
- [ ] Modify the character style **Key Term** (in `wordtemplate-worksheet.docx`, **KEY TERM**) to green: every key term in the text changes, and nothing else.
- [ ] Where the template has its own `TOC 1` or `Table of Figures`, the document's contents use those styles. — *2026-12-08: not covered by the corpus, #1070.*

### `embedfonts-handout.docx` and `embedfonts-slides.pptx` (embedded fonts)

Only on a machine without Source Sans 3 and STIX Two Text (see the start of A).

Source Sans 3 is a CFF family, which Word and PowerPoint do not embed (D-1069-1, #1069): the files name it without embedding it, `folio build` warns `embed-fonts-cff` once for each of its four faces, and `folio build --report export` lists it as a font recipients need. STIX Two Text is TrueType and embedded.

- [ ] Word: headings in STIX Two Text Bold, embedded. (Click into a heading: the font box names the font without substituting.) The body text, in Source Sans 3, falls back to another font, without errors.
- [ ] PowerPoint: the same in the deck, the slide titles' STIX Two Text Bold embedded.
- [ ] Neither says the file is damaged. Save a copy (File › Save a copy), close, open the copy: the fonts are still there.

### Re-checks of #1058 and #1059

- [ ] **Word Save As (#1059).** Open `acceptance-exam.docx`, `acceptance-markscheme.docx`, `gaps-exam.docx`, `gaps-markscheme.docx` and `paper-exam.docx` in turn. For each: File › Save As › Word Document (`.docx`) under a new name, close it, and open the copy. It opens without a repair, and each part's marks such as [2] still stand at the right margin. (The probe does the same save; its `outputs.json` should list no `error` for them.)
- [ ] **Master text styles (#1058).** In `deck-slides.pptx`, click into a slide's title, a first-level and a second-level body line, and the footer: Home › Font size shows 32, 20, 20 and 12 pt, and the footer is centred.
- [ ] **Master restyle (#1058).** View › Slide Master; on the master, set the title's colour to red, the "Second level" line's to green and the footer's to blue; close the master view. Every slide's title turns red, every second-level line green and every footer blue.

### `deck-slides.pptx` (the PowerPoint writer)

- [ ] **Theme (#904).** Design › Variants › Colours: choose another colour set. Text and fills in theme colours change with it. Design › Variants › Fonts: choose another font pair. Titles and body text change font.
- [ ] **Grouped drawing (#905).** An element drawn with a header and a body (a box with a title bar) is one group: clicking it selects the group, and its header and body move together.
- [ ] **Footer and slide number (#906).** Each slide's footer shows the document's title, and the slide number is right. Insert › Header & Footer lists both as on. — *2026-12-08: no slide-number placeholder, #1067.*
- [ ] **Layouts (#907).** Home › Layout names a Folio layout for each slide. On a slide with a picture above its text, the text starts below the picture and does not overlap it.
- [ ] **Notes and pictures (#907).** The speaker notes (View › Notes) hold each slide's notes. A picture in a picture placeholder stays in its frame when you change the slide's layout and back. — *2026-12-08: partial: the picture keeps its placeholder after a layout change and back, but its frame takes the layout's size (432×216 becomes 432×351), which may be PowerPoint's own behaviour.*

### `lesson-slides.pptx` (the acceptance lesson, #104)

- [ ] It opens without a repair and has 51 slides: the lesson's twenty slides once per step, and the sample slides of its live graph (the old A-92-1 count of 52 predates later changes; the golden file has 51).
- [ ] Slide Show from the start: each step adds what the PDF's step pages add, in order.
- [ ] Body text fits its placeholder; on a slide where it was too long, the text is shrunk (Format Shape › Text Options › Shrink text on overflow is on), not cut.
- [ ] The sample slides of the slider-driven graph show the graph at each sample value, with the input's caption.
- [ ] Speaker notes hold the lesson's notes.
- [ ] The plot's picture has alt text (right-click › View Alt Text): a description of the plot, not empty.
- [ ] **Upright quantities (#969, #975).** Quantities such as 9.81 m s⁻² are upright text in the slide's font: the unit's power is a superscript in the same font (not a fallback font), and no box or odd space appears between number and unit. A slider's caption (`dynamic-slides.pptx`) shows its value as plain text, not as an equation.
- [ ] Formulas are editable equations; inline formulas sit in their line. — *2026-12-08: formulas in table cells are plain text, #1068.*

### `slides-slides.pptx`, `dynamic-slides.pptx`, `embedfonts-slides.pptx`

- [ ] Each opens without a repair; the slide show plays every step in order (the probe's videos show this too).

### The guide's and the starter decks

These are not in the packages. Build them from the repository and open each `.pptx` (the build prints where it writes):

```
cargo run --bin folio -- build --root docs/guide/examples/slides/lesson
cargo run --bin folio -- build --root docs/guide/examples/slides/explore
cargo run --bin folio -- new slides C:\m5\starter
cargo run --bin folio -- build --root C:\m5\starter
```

- [ ] The three decks open in PowerPoint without a repair, and their slide shows play to the end.

## C. Optional: Keynote (needs a Mac)

The OMML in PowerPoint files has a picture fallback for applications without equations (SPEC §8.3, #109; §16.2 keeps this row open).

- [ ] Open `lesson-slides.pptx` and `acceptance-markscheme.pptx` in Keynote. Each display formula shows, either as an equation or as its picture, and inline formulas show as text in their line. Nothing is missing or shown as a blank box. Note which of the two Keynote shows.
