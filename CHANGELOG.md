# Changelog

What changes in Folio, for the people who write documents with it.
Releases are paused for now (decision D-75-6): what is below is in `main`,
which you build from source ([README.md](README.md#install)), and is not
yet a release. The design is in [docs/SPEC.md](docs/SPEC.md); the roadmap in its
§15 says what comes next.

## Unreleased

Exams with their mark schemes, notes and lesson slides, from shared sources,
to PDF, live presentations, Word and PowerPoint.
The [user guide](docs/guide/README.md) shows how to build Folio and
write with it, starting with [Getting started](docs/guide/getting-started.md).

"Folio" is a working name: the project is renamed before anything is
published (SPEC §16.1).

The version is `0.1.0-alpha.10`, a pre-release: `folio --version` and
Folio Studio's *Help > About Folio Studio…* name it with the commit it was
built from. A project made with one pre-release builds with the next, with a
warning that offers to move its pin.

### What you can do

- **Start a project** with `folio new exam`, `folio new notes` or
  `folio new slides`: a `folio.toml` manifest, a content file and a
  stylesheet you can change. `folio new slides` makes a short lesson deck
  that builds to PDF and PowerPoint, and the user guide's
  [Slides](docs/guide/slides.md) page shows how to write one, from steps
  and speaker notes to timers, live graphs and a handout.
- **Write content that says what things are**: headings, paragraphs,
  lists, emphasis, footnotes, figures with captions, tables, and
  references to labelled questions, figures, tables and equations. Figures
  and equations can be numbered by chapter (*Figure 2.1*), with
  `heading[level=1] { counters-within: figure, equation; }`. Content
  files are `.fol`; how things look lives in `.fsty` stylesheets.
- **Write mathematics** natively or in LaTeX notation (`$:tex …$`), inline
  or displayed, with numbered and aligned equations, set with an OpenType
  maths font. Quantities and units (`qty`, `unit`, `num`) are typeset
  correctly, with significant figures and uncertainties, and use the
  decimal comma in Polish.
- **Write an exam and its mark scheme in one file** with the exam
  component: questions and parts with their marks, totals that add up,
  ruled answer lines, and the answers and marking notes
  that only the mark scheme shows. The exam and the mark scheme share
  their question, figure and page numbers, in every format: what one
  format hides (`@target docx { .. }`) does not renumber the others.
  A teacher's copy can print the mark schemes at the end, each entry with
  its marks in words (*1 mark*, *3 marks*):
  `#field("marks", one: "mark", many: "marks")`.
- **Make several outputs from one source**: variants (such as `exam` and
  `markscheme`), versions of a paper (A and B), and content shown only in
  some of them. A leak check stops a build when content meant for one
  variant would reach another, and says where the content came from: in
  PDF files and in PowerPoint files, their speaker notes, pictures and
  document properties included.
- **Draw diagrams and graphs** with `#draw`: shapes, lines, arrows,
  axes with ticks and labels, set on a coordinate system. The stylesheet
  gives them their look (line widths and colours, fills, hatching, arrow
  heads, symbols, a palette of colours), so a greyscale version for
  photocopying is one token change. `series { fill: palette; }` fills
  each series of a bar chart in its own colour. Labels are set in the document's fonts,
  with maths, and placed where they overlap nothing; a label that cannot be
  placed is reported. Drawings are vector paths in the PDF, tagged as
  figures with their `alt` text.
- **Draw in render templates**: a template can place shapes, lines,
  arrows and axes in the line beside its text, such as a coloured dot
  before an example's title (`row(shape(circle((0, 0), 0.3), class:
  "dot") field(title))`), styled by rules like `example shape.dot { fill:
  $accent; }`. Their unit is 1em of the text around them unless `unit:`
  sets one; they decorate the element, so the PDF leaves them out of its
  structure, as it does a template's rules.
- **Plot functions and data** with the plot component: `#plot(x: (0, 4,
  "t", "s"), y: ..)` with `#series(fn: t => 4.9 * t)` or
  `#series(data: csv("trolley.csv"), x: "t", y: "v")`, axes with round
  ticks and titles like `v / m s⁻¹`, and graph paper a rule can show or
  hide. Measured points stand over every line of the plot, so a point
  with `fill: #ffffff` is a hollow symbol that no line crosses.
  A legend stands over the data, so its text stays readable wherever
  `legend-position` puts it.
  Functions are sampled more densely where they bend, and editing a
  data file redraws only the plot that reads it. On slides, a series in
  `#only`, `#uncover`, `#alert` or `#styled` appears on the steps that
  show it, in the same colour on every step. In PowerPoint each plot is
  a picture, as drawings are, with no warning.
- **Draw in three dimensions** with the draw3d component: `#draw3d[..]`
  holds vectors, curves, planes, solids, surfaces and axes, given by points
  `(x, y, z)`. What is in front hides what is behind, and the edges at the
  back of a solid that is seen through are dashed. With `rotate: true` you
  turn the drawing on a live slide by dragging it, or with the arrow keys,
  and `views:` turns it smoothly to views you name, on a step or a press of
  a button. A vector seen end on is a circle with a dot or a cross. In an
  `#animate` the drawing plays, and you can turn it meanwhile; one that
  cannot play is warned of. In a live region it keeps its view when a
  control changes what it shows, and a slider that sets its angle follows it
  as you turn it.
- **Countdowns and controls on slides** with the timer and inputs
  components: `#countdown(5min, start: on-step(2))` and
  `#slider("angle", label: [Launch angle], min: 10, max: 80, value: 45,
  unit: "deg")`, with `stepper`, `toggle`, `choice`, `button` and
  `#inputs[..]`. On paper they show what they start at (`05:00`, *Launch
  angle: 45°*), or what a stylesheet's `fallback` says, and Folio checks
  that triggers and bindings name what they read, that each control
  has a name of its own on its slide, and that every value a countdown
  or control can show fits the box its `reserve` gives it.
- **Draw what the sliders set** with `#live((angle, speed) => [..])`: a
  live region on a slide is drawn from the inputs it names, at their
  starting values on paper, and with `samples: ((angle: 30), (angle:
  60))` each sample gets a page of its own after the slide (`4-s1`,
  `4-s2`), or a slide of its own in PowerPoint, with the controls'
  captions showing the sample's values; `live { live-static: grid; }`
  shows them side by side on the slide instead, for a handout. Folio
  renders the region at
  every value it can take and stops the build, naming the values, when
  one would not fit the height its `reserve` gives it.
- **Animate a drawing over time** with `#animate(to: 2.4s, t => [..])`:
  the function draws the scene at time `t`, and PDF and PowerPoint show
  where it ends, at `t = to`. Folio checks the times and the start
  condition (`start: on-step(2)`, `on-click`, `on(<label>)`, `manual`).
- **Cite sources** from a BibTeX or CSL-JSON file, in a built-in citation
  style, with a bibliography.
- **Write in English or Polish**, with the right quotation marks,
  hyphenation and numbering words, and the Polish rule that keeps
  one-letter words off the end of a line.
- **Get print-quality PDF**: Knuth–Plass line breaking, widows and orphans
  avoided, footnotes at the foot of the page, page references, bookmarks
  and links. The PDF is tagged for accessibility, and meets PDF/UA-1 when
  the document has a title.
- **Pages that end in good places**: Folio looks at the three pages after a
  page before it ends it, so a figure or a box that just misses the foot of
  a page no longer leaves half of it empty. `break-cost` says how much paper
  a block may waste to stay whole, and an exam's questions have one.
  `break-min-lines: 3;` on a kind of box stops a page from holding only a
  line or two of it.
- **Make slides from the same source**: each `#slide[..]` is a slide.
  A heading between slides starts a section of the deck, and the other
  text between them is notes for a handout, on no slide. The sections
  group the slides in PowerPoint's slide sorter and in the PDF's
  bookmarks, and a heading given a `slide-layout`, such as
  `heading[level=1] { slide-layout: "Section Header"; }`, is a slide of
  its own that opens its section.
  `doc { presentation: handout; }` asks for a handout, which for now is
  a document of pages with the slides as blocks in it.
  A `slide-master` gives the slides their size (`slide-size: 16:9`) and
  the text of their titles and bodies its style, and a `slide-layout`
  places the title and body, and a picture beside them where it has a
  `picture` area, made smaller where it is too tall; `slide-role` marks
  titles, pictures and speaker notes. The PDF has one page per slide.
- **Write the slides as a PowerPoint file**: a variant with the `pptx`
  target writes a presentation on a slide master made from your
  `slide-master`, with a layout for each `slide-layout`. Titles, body text
  and pictures go into the layouts' placeholders, carrying only what
  differs from the master, so the deck restyles from PowerPoint's slide
  master; lists become PowerPoint bullets and numbers, tables PowerPoint
  tables, and speaker notes the notes of each slide. Tables, pictures,
  drawings and displayed formulas sit where they are on the PDF slides.
  A slide with steps becomes a slide per step that looks like one
  animated slide: what a step hides keeps its space, and alerts take
  their colour. Quantities and numbers (`#qty`, `#num`, a slider's value)
  are plain text, as on the page, with a unit's powers as superscripts in
  the text's own font. The file is the same bytes on every run.
- **Keep slide text inside its box in PowerPoint**: body text too long for
  its placeholder is shrunk to fit, and a slide whose text would need to
  be smaller than half its size is split into several slides with the
  same title. `slide-overflow: shrink`, `split` or `error` chooses one way
  for a slide or the whole deck, and `slide-fit-margin` keeps more room
  free.
- **Keep a school's look in one package**: a theme package carries its
  fonts, stylesheets, page and slide masters, and every project that
  declares it looks the same. Rules reach the parts a design needs: a
  list's numbers (`list-item > marker`), a table's header row
  (`cell:header`), the distance between lines (`line-height`), the total
  or the line below a question (`trailer-position: below`) and drawings in
  headers.
- **Restyle a deck from PowerPoint's theme**: `@export theme { accent1:
  $accent; major-font: $heading-font; }` maps your tokens to the Office
  theme, and text in those colours follows the theme when you change it in
  PowerPoint.
- **Boxed examples in PowerPoint**: an element shown with a template of a
  header and a body, such as a worked example, becomes a group of shapes
  on its slide, its header bar and its shaded box with their colours and
  borders, placed where the PDF slide has it.
- **Slides on your school's PowerPoint template**: `slide-master "School" {
  pptx-template: "school.potx"; }` writes the deck on the template's slide
  master, theme and layouts, matched to your `slide-layout` names, so the
  slides look like the rest of the school's. Folio warns of what the
  template replaces, of layout names it lacks, and leaves its macros out.
- **Number front pages separately**: `page.front {
  page-numbering: "i"; }` numbers its pages i, ii, iii, and the body after
  them starts at page 1. References, contents lists and a PDF viewer's page
  box show the same numbers, and a Word file numbers its pages so itself.
- **A footer on every slide**: the slide master's `footer { content:
  field(doc.title) " · " slide-number(); }` stands at the foot of each slide
  in the PDF and in a live presentation, its number at the right. In
  PowerPoint it becomes PowerPoint's footer, its slide number one PowerPoint
  keeps up to date.
- **Go through a mark scheme in a lesson**: build the mark scheme as a
  PowerPoint deck, from the paper's own source, and each question is a
  slide, titled *Question 1 (6 marks)*, with its parts and their marks
  as on the paper, the answers revealed one per step and the notes for the
  marker in the speaker notes, while the PDF stays the paper;
  `presentation: deck` makes PDF slides of the questions too. Your own
  elements can be slides the same way, with `slide: true` in their
  `#element` declaration. `step: next` makes any element appear on a
  step of its own from a stylesheet.
- **Page ends in Word exams**: in an easy-to-edit Word file, a part stays on
  the page of its answer lines, a question's total on the page of the lines
  above it, and a table or a figure's caption on the page of the part that
  follows. These are Word's own *Keep with next* settings, so you can change
  them in Word.
- **Tables and boxes in PowerPoint look like the PDF's**: in an easy-to-edit
  file a plain table has thin lines, from a PowerPoint table style you can
  change under *Table Design*, and a box with a border on one side keeps it as
  a bar grouped with the box.
- ***Turn over* in Word exams**: an easy-to-edit Word file prints *Turn over*
  on every odd page but the last, where the stylesheet asks for it. It is a
  field, so it follows the pages as you edit the paper in Word.
- **Layout grids are not tables in Office files**: in an easy-to-edit
  PowerPoint file a grid of `#cell`s becomes text, boxes and pictures side by
  side, and coloured cells are shapes that hold their text. In Word it is a
  table without lines only where cells stand side by side. Grids with `|`
  rows, data rows or header rows stay tables.
- **Pictures above text stay clear of it in PowerPoint**: where a slide
  sets a picture, table or drawing above its text, the body placeholder
  starts below it on that slide, so the two no longer overlap; the text
  stays in the placeholder and still restyles from the slide master.
- **Build slides up step by step**: `#pause`, `#only("2-4")[..]`,
  `#uncover("3-")[..]`, `#alert("4")[..]`, a `steps:` field on any
  element and `reveal: true` on lists, with Beamer's `+` and `.`, number
  the steps of each slide; `:step(..)` rules style each step, and
  `entrance`, `exit`, `emphasis-effect` and `transition` say how changes
  look. The PDF shows one page per step, labelled 4a, 4b …, and
  `doc { animation: flatten; }` in a handout variant gives one page per
  slide in its final state (`handout: "keep"` keeps `#only` content on
  it). Each slide's `transition` plays on its first page in viewers that
  show page transitions, in full-screen or presentation mode.
- **A whole lesson to start from**: `tests/corpus/lesson` is a Year 12
  lesson on projectile motion in twenty slides, built up step by step,
  with a countdown, a graph that sliders redraw, drawings, plots and an
  animation. It builds the slides as step pages and as a PowerPoint deck,
  and a handout for students with space to write the worked answers.
- **Present a lesson live**: `folio present` shows the slides in the
  browser, step by step, with countdowns, sliders and the drawings they
  change, and a presenter view with the next step, the speaker notes and
  the time. Notes can move on while the slide stays as it is:
  `#speaker("+")[…]` takes a step of its own, and PowerPoint gives a step
  that only changes the notes a slide of its own. `#blackout` turns the
  screen black for a step or a whole slide, in every output but handouts,
  and a video waits behind it. The view shows the bold text, lists and
  formulas of the notes.
- **Play online videos on a slide** with `#video` of the `media`
  component: a YouTube or Vimeo address, a picture to show until it plays,
  and the part to play. A click, a step or the presenter view starts it. A
  PowerPoint deck plays it too; a PDF and a Word document show the picture,
  which opens the video's page.
- **Show a camera on a slide** with `#camera` of the same component: the
  live picture of a webcam or a document camera, on only while its slide
  shows it, without sound. In PowerPoint it is PowerPoint's own live camera
  (Cameo); in a PDF and in Word, a box with its description.
- **Write Word files**: a variant with the `docx` target writes a document
  with Word's own styles, numbering, tables and equations, so changing a
  style in Word changes everything set in it.
- **Edit on the page** in Folio Studio, the desktop editor: type into the
  pages, change their look, present the slides and export every file.
- **Move figures out of the text** where a stylesheet asks: to the top or
  foot of a page, into the margin, or with the text wrapped beside them.
- **See every edit at once**: `folio watch` rebuilds as you save and shows
  the pages in your browser; clicking a page jumps to its source in your
  editor.
- **Find mistakes early**: `folio check` reports problems with an excerpt
  of the source and a hint, and `--diagnostics json` gives them to an AI
  coding agent or another tool. The language server (`folio lsp`) shows
  them in your editor as you type.
- **Require alt text** with `folio build --strict-a11y` or `folio check
  --strict-a11y`: each image and drawing without `alt` is then an error,
  in every output format, and no file is written until each is described.
- **Keep sources tidy**: `folio fmt` formats content and stylesheets;
  strict mode forbids formatting written in content, and `folio promote`
  moves such a local override into a stylesheet.
- **Get the same PDF every time**: the same sources, fonts and compiler
  version give byte-identical files. A project pins its compiler version in
  `folio.toml` and its fonts in `folio.lock`. `folio toolchain install`
  will install a pinned version, and only when its signature verifies,
  once releases are published.

### Known limitations

- **Word and PowerPoint files are not the PDF.** In the files written by
  default, for editing, lines and pages may break elsewhere and decoration
  Office has no ordinary form for is left out; `office = "match-pdf"` stays
  as close to the PDF as Office allows. `folio build --report export` lists
  what a file leaves out. To print or to teach from, use the PDF and
  `folio present`.
- **Drawings and plots are pictures in Office files** unless a rule asks for
  editable shapes with `export-as: native`; a drawing that shapes cannot
  express stays a picture, listed in the same report.
- **macOS output is not yet verified byte-identical** with Linux and
  Windows output. The same sources should give the same PDF on every
  platform; that is checked on Linux and on 64-bit ARM, not yet on macOS
  (#316), so a Folio built from source on a Mac may differ.
