# M5 checklist, Part B, ticked (Windows, Word and PowerPoint 16.0.20527)

The result of `m5-checklist.md`, Part B, from the second Windows session on 2026-12-08, as the session reported it. Issue numbers in brackets were added afterwards for the items that failed or were newly seen; the items marked "recorded as a note" are not bugs.

Packages: `C:\m5\packages2`, written on `claude/116-docx-acceptance` at 6676f0a (33 files, `golden::ooxml` passed).
Probe: `C:\m5\results2\outputs.json`, `failures: []`, no `save_error`, every restyle check passed.
Source Sans 3 and STIX Two Text are not installed on this machine, so the font items can be tested.

How each item was checked: Word's and PowerPoint's own PDFs, PNGs and COM reads, compared with Folio's PDF. Ctrl+click and the Modify dialog were not done by hand. "Links" means every link and reference target exists as a bookmark, and "restyle" is the probe's check. 21 of the 26 DOCX files are byte-for-byte the ones checked in the previous session (only the five exam documents changed with #1059), so their results carry over.

Key: `[x]` passed; `[ ] FAIL` failed, with a line saying why; `[-]` not testable with this corpus, or not checked by hand.

## Re-checks of #1058 and #1059
- [x] **Word Save As (#1059).** No `save_error` for the five documents. Word's saved copies of acceptance-exam, acceptance-markscheme, gaps-exam, gaps-markscheme and paper-exam re-open without a repair. Their PDFs show every mark ([1]–[3]) at the right margin and no "??".
- [x] **Master text styles (#1058).** Titles 32 pt, first- and second-level body lines 20 pt, footer 12 pt and centred, on every slide of deck-slides.
- [x] **Master restyle (#1058).** Title red, "Second level" green and footer blue, set on the master: every slide's title is red, every level-2 line green and every footer blue, also after a save and re-open.

## acceptance-exam.docx
- [x] Fields before the update: references read Figure, Equation, Question and page numbers; no "Error!".
- [x] Fields after the update: REF and SEQ results are unchanged, and the page reference reads "page 7", which is Word's page.
- [x] Links: all 8 targets exist as bookmarks (not clicked).
- [x] Question layout.
- [x] Part labels.
- [x] Marks flush right (fixed by #1059).
- [x] Answer lines: counts match the PDF, and each part's lines stay on one page. (Word moves a part's text away from its lines at a page break: Q2a, Q4a, Q5a and Q7d; #1072.)
- [ ] FAIL **Justified lines** (#1063): in the mark scheme, a justified line that ends in a line break is spread across the line (Q2b; also "R + T sin θ = mg , so …"). `settings.xml` has no `w:doNotExpandShiftReturn`.
- [x] Restyle: Question and Part, with Part based on Question (probe).
- [x] SUVAT display: the `=` signs line up, and (1)–(4) are flush right.
- [-] Equation editing: not done by hand. Word reads the display as one equation array with `#(1)`…`#(4)`.
- [x] Next equation number is (5) after an update (`SEQ Equation \r 5`).
- [x] Equation bookmarks `eq_v`, `eq_s`, `eq_v2` and `eq_s2` sit on (1)–(4). Not clicked, and not re-checked after an edit.
- [x] Bold in formulas: F and a show bold.
- [-] Formula colour and size: no formula in coloured caption or footnote text in this corpus (#1070).
- [x] Footnotes at the foot of their page, numbered as in the PDF.
- Not an item, but seen: Word sets numbered display equations as inline, so their fractions and integrals are text-size ((7), (11), (12)) (#1071). There is no "Turn over" or "continues" furniture in Word (expected until #1027, D-1027-1 = B, after M5).

## acceptance-markscheme.docx
- [x] Opens without a repair; fields read correctly before and after the update.
- [ ] FAIL **Answers / mark codes bold** (#1063): answers are framed under their parts, but the Mark Code style is not bold (Folio's PDF has them regular too; the PPTX has them bold). Lines that mix formulas and text are spread in columns, pushing the mark codes right (also #1063).
- [x] Restyle: Answer (27 + 3) and Mark Code (50) (probe).

## acceptance-markscheme.pptx
- [x] Opens without a repair. Titles read "Question N (M marks)", one slide per answer step, mark codes bold, the marker's notes in the speaker notes.
- [x] Formulas are `a14:m` equations, now at the text's size. (Footnote marks are small but sit on the baseline, not raised; #1073.)

## paper-table.docx and paper-exam.docx
- [x] paper-table: four-column table with the marker's notes in their column. [-] The table fits on one page, so the repeated header row can't be tested (#1070).
- [x] paper-table restyle: Question (1 + 18), Part (5 + 12), Mark Code (10) (probe).
- [x] paper-exam: laid out as the acceptance exam; marks flush right.

## templates-notes.docx
- [x] Example boxes framed as in the PDF. (The untitled third example collapses to a one-line strip; #1074.)
- [x] Restyle: Example (4 + 4) (probe).
- [x] Trailer flush right.
- [-] Framed answer lines: none in this file (#1070).

## answers-worksheet.docx
- [x] Heights.
- [x] Page starts.
- [x] The hidden hint keeps its space.

## grid-notes.docx
- [x] Body lines look one grid line apart, the same as Folio's PDF (not measured). The #698 fixture measures some lines off the grid: see `C:\m5\fixtures\analysis.txt`.
- [x] Spaces: headings stand where they do in the PDF.
- [ ] FAIL **Document Grid pitch** (#1063): `w:docGrid w:linePitch="280"` has no `w:type`, so Page Setup > Document Grid shows "No grid".
- [x] Lines come back onto the grid after the table.

## wordnotes-handout.docx
- [x] Footnote numbers restart on each page (`wdRestartPage`).
- [x] Custom marks († and \*) shown once.
- [x] The margin figure made a footnote keeps its picture and caption. (Its \* mark comes after the picture; recorded as a note, not a bug.)

## margins-margins.docx
- [ ] FAIL **Margin notes in the margin** (#1064): note 3 overlaps body text on page 1 and note 5 sits in the body on page 2. In wordnotes-handout, "Stacked below the first" and "4 In the margin" sit at x≈532, over the body.
- [ ] FAIL **Body text not under notes** (#1064): the same notes.

## masters-booklet.docx
- [x] First, odd and even headers and footers; page numbers.
- [-] Running header: this corpus has none (its headers are fixed text) (#1070).
- [x] One set of margins per section, as expected.

## floats-floats.docx and wrap-wrap.docx
- [ ] FAIL **floats** (#1065): the pages of floats are right, but the table "A table that floats in a class of its own" stays on page 3 while its caption moves to page 4.
- [ ] FAIL **wrap** (#1066): the heading "Cleared below the figure" is set beside the figure instead of below it. The other wraps and the moved figure are right.

## tables-results.docx
- [x] Header rows repeat; rows are not split. (Two-column text is very loose because `autoHyphenation` is off; #1063.)
- [x] Column widths match the PDF.
- [ ] FAIL **Insert Table default style** (#1063): a new table gets "Table Grid" (Tables.Add, Word 9 behaviour), not "Folio Table", although Folio Table has `w:default="1"`. Worth confirming once through the menu.

## breaks-notes.docx
- [x] Every page start matches the PDF.

## gaps-exam.docx and gaps-markscheme.docx
- [x] Numbers and letters match the PDF, gaps included.
- [ ] FAIL **Enter continues the list** (#1063): the new paragraph is "Normal" with no number. The Part style has `w:next="Normal"`, and its numbering is in the style.
- [x] Figure numbers 1, 2, 4 (and 1–4 in the mark scheme) survive an update.

## groups-exam.docx and groups-markscheme.docx
- [x] Before the update: entries read "Title, N" and references read "Figure N", "Equation N".
- [ ] FAIL **After the update** (#1063): the TOC entries become "Title,1" because Word drops the space of `\p ", "`. Titles are still Folio's. The list of figures is static text, not a TOC field (recorded as a note, not a bug).
- [x] `REF \n` gives "2", with no full stop.
- [-] Page break before the contents: none in this corpus.
- [x] Links: all targets exist as bookmarks (not clicked).

## wordtemplate-answers.docx and wordtemplate-worksheet.docx
- [x] The worksheet uses the template's look, header and footer. (The answers use Folio's own styles, by design.)
- [x] Normal restyled (probe).
- [x] KEY TERM and Key Term restyled (probe).
- [-] TOC 1 / Table of Figures: neither document has contents (#1070).

## embedfonts-handout.docx and embedfonts-slides.pptx
- [ ] FAIL **Word** (#1069): body text is in Calibri, not Source Sans 3. Source Sans 3 is embedded as a CFF (.otf) face, which Word does not use. The headings in STIX Two Text Bold (a TrueType subset) are right.
- [ ] FAIL **PowerPoint** (#1069): the same, with Arial in place of Source Sans 3.
- [x] Neither is reported damaged; the saved copies re-open.

## deck-slides.pptx
- [x] Theme: a new font pair changes titles and body text. A new colour set changes the footer, the only text in a theme colour. This deck has no `@export theme`, so titles and fills are direct colours.
- [x] Grouped drawing: the example is one group (header, body and rule).
- [ ] FAIL **Footer and slide number** (#1067): the footer reads "Waves · N" with a `slidenum` field and the numbers are right. But the deck has no slide-number placeholder, so Insert > Header & Footer shows Slide number off.
- [x] Layouts: "Title and Content" and "Picture with Caption". On slide 4 the text starts below the picture (picture ends at 361 pt, text starts at 362 pt).
- [x] Notes: slide notes are in the speaker notes. [~] The picture stays in its placeholder after a layout change and back, but the frame takes the layout's size (432×216 becomes 432×351); recorded as a note, likely PowerPoint's own behaviour.

## lesson-slides.pptx
- [x] 51 slides; opens without a repair.
- [x] The slide show plays all 51 in order. Steps match the PDF's step pages (hidden text kept in place). The PDF has one extra page where "Common mistakes" overflows; the PPTX shrinks it instead.
- [x] Body text shrinks: every text box is set to shrink on overflow, and slide 40 is shrunk (`fontScale` 77.5%).
- [x] The sample slides (34–36) show the graph at 45°, 30° and 60°, with the input's caption.
- [x] Speaker notes hold the lesson's notes.
- [x] Every plot picture has alt text.
- [x] Upright quantities: "15 m s⁻¹" with the power as a superscript in the same font. Slider captions in dynamic-slides are plain text.
- [ ] FAIL **Formulas are editable equations** (#1068): the formulas in the table on slide 16 are plain linear text ("v_x = u_x", "y = u_y t − 1/2 g t^2"), not `a14:m`. Inline and display formulas elsewhere are equations and sit in their line.

## slides-slides.pptx, dynamic-slides.pptx, embedfonts-slides.pptx
- [x] Each opens without a repair, and each slide show plays every slide in order. No decks have animation effects (steps are slides), so the probe made no videos.

## Guide and starter decks
- [x] guide `lesson` (14 slides), guide `explore` (6) and the `folio new slides` starter (11) open without a repair (`C:\m5\results-guide\outputs.json`, `failures: []`), and their slide shows play to the end.
