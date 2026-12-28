# Stylesheets

Content says what things are; stylesheets say how they look. A stylesheet is a `.fsty` file of rules, much like CSS:

```
@import "tokens.fsty";

page {
  page-size: A4;
  margin-top: 18mm;
  margin-bottom: 18mm;
  margin-inner: 20mm;
  margin-outer: 20mm;
  counter-reset: footnote;
}

doc {
  font: "Source Serif 4", "STIX Two Math";
  font-size: $body-size;
}

heading {
  font: "Source Sans 3", "STIX Two Math";
  color: $accent;
  numbering: "1.";
}

heading + paragraph {
  space-before: 0pt;
}

figure.key {
  padding: 2mm;
  border: 0.5pt solid $accent;
}
```

This is part of [`examples/stylesheets/first-sheet`](examples/stylesheets/first-sheet/), a handout you can build:

```sh
folio build --root docs/guide/examples/stylesheets/first-sheet
```

`font` takes a list of families, and a character the first family lacks is set in the next one that has it. A `font` declaration replaces the whole list, the default one included, so end each list with `"STIX Two Math"`: it has the symbols text fonts often lack. Source Serif 4 has no `∈`, `∀`, `∇` or `ℏ`, for example, so without it those characters in text are missing-glyph errors.

The rest of this page explains each piece. [The property reference](properties.md) lists every property.

## Where stylesheets come from

A project lists its stylesheets in `folio.toml`:

```toml
[project]
styles = ["styles/handout.fsty"]        # every build reads these, in order

[variants.markscheme]
targets = ["pdf"]
styles = ["styles/markscheme.fsty"]     # only the mark scheme reads this

[formatting]
overrides-sheet = "styles/overrides.fsty"   # rules for single elements
```

- A stylesheet can read another with `@import "tokens.fsty";` at its top level. The path is relative to the stylesheet that imports it.
- `@import` inside an `@variant` or `@target` block is a syntax error.
- `@import` of a package's file, such as `@import "@school/theme/x.fsty";`, is an error. List the package's stylesheet in `styles` instead ([below](#stylesheets-of-a-package)).
- A stylesheet reached twice (listed and imported, or imported by two sheets) is read once.
- A project with no stylesheets builds too: Folio's [base stylesheet](#the-base-stylesheet) gives every element a readable look.

### Stylesheets of a package

A package, such as a school's theme, has stylesheets of its own. It names them in its `folio-package.toml`:

```toml
[package]
name = "@school/theme"
style = ["styles/base.fsty", "styles/slides.fsty"]   # one file, or a list read in order
optional-styles = ["styles/access.fsty"]             # read only where a project lists them
```

The files of `style` are the package's default stylesheet. Every project that declares the package reads them, and the project's own rules win over them. A stylesheet in `optional-styles` is a variation the package offers, such as larger type. List it by the package's name and the file's path in the package, for the whole project or for one variant:

```toml
[variants.large-print]
targets = ["pdf"]
styles = ["@school/theme/styles/access.fsty"]
```

- It stands where the list has it, so it wins over the package's default stylesheet and over the stylesheets listed before it.
- Names of elements and properties in a package's stylesheets are the package's. When an optional stylesheet defines a token of the package again, such as `$ink`, the package's rules and yours take the new value.
- A package's stylesheet can define page masters, an `@export theme` block, and [slide masters and layouts](slides.md#masters-layouts-and-roles).
- It cannot use `@import`: list the files in `style` instead.
- An error in a package's stylesheet is shown with its file, line and column, as an error in your own is.

## Rules and selectors

A rule is a selector and a block of declarations: `heading { font-size: 14pt; }`. A selector names the elements the rule styles.

| Selector | Matches |
| --- | --- |
| `heading` | Every element of that name |
| `.key` | Every element with the class `key` (`#figure(class: "key")[..]` in content) |
| `figure.key` | Figures with the class `key` |
| `#{fig:plates}` | The element labelled `<fig:plates>`. The braces are needed because labels may contain `:` |
| `heading[level=1]` | Headings whose field `level` is 1. The tests are `=`, `!=`, `<`, `<=`, `>`, `>=` |
| `figure[caption]` | Figures that have a caption |
| `question answer` | An `answer` anywhere inside a `question` |
| `figure > caption` | A `caption` directly inside a `figure` |
| `heading + paragraph` | A paragraph straight after a heading |
| `paragraph:first`, `paragraph:last` | The first or last paragraph among its siblings |
| `enum-item:nth(2)` | The second item among its siblings (counting from 1) |
| `cell:nth-col(1)` | The cells of a table's first column |
| `cell:header` | The cells of a table's header rows, also where the next page repeats them |
| `cell:nth-row(2)` | The cells of a table's second row, header rows counted |
| `question:has(figure)` | A question with a figure directly inside it |
| `question:not(:has(part))` | A question with no part directly inside it. `:not(..)` takes one compound selector and counts as specific as it |

- Several selectors can share one block: `list, enum, terms { .. }`.
- The parts of an element, such as a figure's caption, are named like elements and reached with `>` or a space: `figure > caption`. Parts never count as siblings for `:first`, `:last`, `:nth` or `+`, except the cells of a render template's grid: those are siblings for `+` and have columns for `:nth-col(n)` and rows for `:nth-row(n)`, but no `:first`, `:last` or `:nth`.
- An element of a component can be named with its namespace: `exam.question`. A plain `question` works too while no other component uses that name.
- An unknown element name is a warning ("unknown element `questoin`; the rule matches nothing"), and the rule is ignored.
- There is no `~` (general sibling) selector, and `:has` looks only at direct children.
- `:not(..)` tests the element itself: `paragraph:not(:first)`, `figure:not(.key)`, `:not(heading)`. It takes one compound selector, so write `:not(.a):not(.b)` to leave out both, and it cannot hold another `:not`, a step or a component state. It may stand beside a state: `slider:not(.plain):dragging`. For the pages after the first, write it on the page: `page:not(:first) header { .. }`.
- `:step(..)` styles the steps of a slide (`arrow:step(3-) { color: $accent; }`): each step of a slide takes the rules of its steps. Folio records every step's style; PDF shows one page per slide at present, so step pages come later.
- A component's element can have states, such as a slider's `dragging`, written as pseudo-classes: `slider:dragging { color: $accent; }`. The state may also be another element's: `toggle:on + .hint` is what follows a toggle that is on, and `paragraph:has(toggle:on) + .hint` what follows a paragraph that holds one. A state rule may set colours and other paint properties and `state-effect` only, so a change of state never moves anything; a size or spacing in one is an error. `visibility: hidden` and `visible` hide and show text in its place. PDF and Word show each element in the state it starts in, or the one `static-state` names (`score { static-state: won; }`), and so does PowerPoint where it cannot play the element. PowerPoint plays what the states of a package's element that runs by time, or changes by clicks on it, restyle on its slide: whole paragraphs that change colour or come into view, and shapes that are painted otherwise.

The element names (`doc`, `title`, `heading`, `paragraph`, `list`, `list-item`, `enum`, `enum-item`, `terms`, `terms-item`, `term`, `figure`, `caption`, `grid`, `cell`, `strong`, `emph`, `raw`, `footnote`, `math`, `image` and more) are those of the [markup guide](markup.md).

## Values

Values are written as in the scripting language of content:

| Kind | Examples |
| --- | --- |
| Length | `11pt`, `20mm`, `2cm`, `1in`, `1.2em`, `1.5rem`, `0` (a zero needs no unit) |
| Ratio | `60%` |
| Colour | `rgb("1f5fa8")`, `#1f5fa8` |
| String | `"Source Serif 4"`, `"1."` |
| Keyword | `bold`, `center`, `solid`, `A4` |
| List | `"Source Code Pro", "New Computer Modern"`, or `2mm 4mm` for `padding` |
| Arithmetic | `$body-size * 0.9`, `1em + 2pt` |

- A bare word is a keyword, never a variable: stylesheets have no variables, only [tokens](#tokens).
- Colour names such as `red` are keywords, not colours, so `color: red;` is an error.
- A property that takes a list takes a single item as a list of one.
- A length in `em` is relative to the element's font size. For `font-size` it is relative to the parent's font size, so `font-size: 1.2em` makes text 20% larger than its surroundings.
- A length in `rem` is relative to the document's font size, the font size of `doc`, wherever it is written: `padding: 0.6rem` gives a box in small print the same padding as one in body text, and `page { margin-top: 3rem; }` sets the margin from the body size too. On slides it is the font size of the slide master's body text. Use `em` for what should grow with the text it belongs to (the space after a heading, a list's indent) and `rem` for what should be the same throughout a document (paddings, rules, tabs, answer lines), so that a large-print copy changes only `doc { font-size: .. }`. `em` and `rem` add up: `1rem + 0.5em`. In `doc`'s own `font-size`, `rem` is the initial font size, 11pt.
- A value that does not fit its property is an error at the declaration, and the declaration is ignored. So is an unknown property:

```
error: unknown property `colour`
  ┌─ styles/typo.fsty:2:3
  │
2 │   colour: rgb("1f5fa8");
  │   ^^^^^^
  │
  = hint: the property is spelt `color`
```

[`examples/stylesheets/unknown-property`](examples/stylesheets/unknown-property/) shows that error on purpose: its build fails.

- Lengths must lie within ±1,000,000pt and numbers must be finite. Nothing on a real page comes near that limit.
- Some properties check more than the kind of value. These are errors too: a `font-size` that is not positive, a negative `leading`, `widows` or `orphans`, a `line-height` that is not positive, a `font-weight` outside 1 to 1000, more than four `padding` lengths, and a border with more than one width, style or colour, a negative width, or a style other than `solid`, `dashed`, `dotted`, `none` and `hidden`.
- A property that Folio accepts but does not lay out yet, such as `reveal` or `entrance`, gives a warning that the declaration has no effect. The [property reference](properties.md) marks each one.

## Tokens

A token is a value with a name, defined once and used in many rules:

```
$accent: rgb("1f5fa8");
$body-size: 11pt;

heading { color: $accent; }
figure > caption { font-size: $body-size * 0.9; }
```

- A token is defined at the top level of any stylesheet of the build, and can be used in every other one.
- A token defined twice takes the definition from the higher [origin](#the-cascade), and the later one among those. A variant's stylesheet can therefore redefine a project token for that variant.
- In content, outside a `#rule`, a token is written `tok.accent`, because `$` starts maths there: `#styled(color: tok.accent)[..]`. See [local overrides](#local-overrides).
- An unknown token is an error at the declaration that uses it. In a rule that only applies to one variant or target, a token only that variant or target defines is fine.


### Tokens for part of a document

A rule can set a token for what it matches and everything inside it, as CSS custom properties do:

```
$mode-listen: #2060c0;
$mode-solo: #c03020;
$mode: $mode-listen;
$mode-ink: $mode;

slide.solo { $mode: $mode-solo; }
heading { color: $mode; }
strong { color: $mode-ink; }
```

Every heading on a `solo` slide takes the solo colour, and so does its strong text, through `$mode-ink`, which is defined from `$mode`. Render templates and trailers that use the token draw with the slide's value too. Define the token at the top level as well: that is its value everywhere else. Only a rule on elements can set a token, not a page rule, a `:step` rule or a render template. Word and PowerPoint keep the top-level value in their theme.

## The cascade

When several rules set the same property on an element, the cascade decides which wins:

1. **Origin** first. From weakest to strongest:

   | Origin | What it is |
   | --- | --- |
   | Initial values | The property's *Initial* in the [reference](properties.md) |
   | Base stylesheet | Folio's own sheet, always on |
   | Component defaults | The stylesheets of components in use, such as the exam component |
   | Imported sheets | Sheets reached only through `@import` |
   | Project sheets | `project.styles` |
   | Variant overlay | A variant's `styles`, and `@variant` blocks |
   | Target overlay | `@target` blocks |
   | Overrides sheet | `formatting.overrides-sheet` |
   | Local overrides | Overrides written in content |

2. **Specificity** next, within one origin: a label (`#{..}`) beats classes, attribute tests and pseudo-classes, which beat element names. `heading[level=1]` beats `heading`.
3. **Source order** last: the later rule wins.

There is no `!important`.

### The base stylesheet

Folio ships one stylesheet, always on, at the lowest origin. It gives a project without stylesheets the look of a printed school handout:

- a bold, larger document title;
- bold headings sized by level, with more space above than below, kept with what follows;
- space between paragraphs and no indent;
- indented lists, with items marked •, – and ◦ and enum items numbered *1.*, *(a)* and *(i)* by depth, and later lines starting under the item's text (`list-item, enum-item { marker-position: inside; }` starts them under the marker in PDF and Word; PowerPoint hangs a slide's markers either way);
- bold terms in `/ term: description` lists, each kept with its description;
- centred figures with space around them, and a figure with a caption kept together;
- tables with light rules above, below and under the header rows;
- bold `strong`, italic `emph`, and code in Source Code Pro;
- footnotes numbered through the document with small raised numbers.

Any rule in a project sheet beats the base sheet whatever its specificity, so you restyle only what you want to change. To undo something, set it back: `strong { font-weight: normal; }`. It numbers no headings: add `heading { numbering: "1."; }` if you want numbers.

### Inheritance

Text, paragraph, graphics and math properties inherit: set `font` on `doc` and every element uses it unless a rule says otherwise. Block, numbering and page properties do not: `space-before` on a section does not reach its paragraphs. The [property reference](properties.md) says which is which.

## Page setup

The `page` rule sets up every page of a build:

```
page {
  page-size: A4;
  margin-top: 18mm;
  margin-bottom: 18mm;
  margin-inner: 20mm;
  margin-outer: 20mm;
  counter-reset: footnote;
}
```

- `page-size` takes `A3`, `A4`, `A5`, `letter`, `legal`, one of them turned, `page-size: A4 landscape;`, or a width and a height: `page-size: 210mm 297mm;`. Each side is kept between 3pt and 14,400pt, PDF's limits, with a warning.
- `margin-inner` is the margin on the binding side and `margin-outer` the other. Pages are one-sided unless `sides: two;`: then left-hand pages, the even ones, have the inner margin on the right.
- `counter-reset: footnote;` in `page` numbers footnotes from 1 on every page. Without it they are numbered through the document.
- `margin-column: outer, width 32mm, gap 5mm;` sets a column for margin notes (`#sidenote[...]`) in the outer margin, 5mm from the text; make `margin-outer` wide enough to hold it. Each note stands level with the line it is anchored on, below the note before it. A note that would pass the foot of the column moves to the top of the next page's column, with a marker such as *→ p. 4* beside its anchor line, unless the notes above it can move up far enough: as far as the column's top, or `note-max-raise` above their anchors where a rule sets it. A margin note needs a margin column: on a page without one, or with one narrower than `note-min-width`, it is an error.
- To start an element on a new page, give it `break-before: page` (or `odd-page`, `even-page`) in a rule.
- In a PDF, Folio looks a few pages ahead before it ends a page, so that a figure or a box that just misses the foot of a page does not leave a large gap: the pages before it end a little earlier and share the gap. Typing can therefore move the end of a page up to three pages before the one you type on. `page { page-breaks: forward; }` turns this off, and `page.handout { page-breaks: forward; }` for one named page master. A Word file can end its pages elsewhere than the PDF.
- To keep a block whole where that wastes little paper, give it a `break-cost`. `.box { break-cost: 90; }` moves a box that does not fit to the next page, unless that would leave more than about a third of the page empty: then the box breaks. The number says how much of the page you would rather leave empty than break the block:

  | `break-cost` | The block moves if it leaves empty at most |
  | --- | --- |
  | `0` | nothing: it breaks wherever the page ends |
  | `10` | a tenth of the page |
  | `40` | a fifth |
  | `90` | about a third |
  | `250` | half |
  | `1000` | the whole page: it breaks only if it is taller than a page |

  Costs of blocks inside each other add up, so a page ends between two parts of a question rather than inside one. `keep-together: true;` is stronger than any cost, and is reported by `folio check --layout` when it cannot be kept; a cost never is. Word breaks its own pages and does not know the cost.
- To let a box break, but never with only a line or two of it on a page, give it `break-min-lines`. One rule can cover every box of a document: `.tip, .warning, .example { break-min-lines: 3; }`. A page break then leaves at least three lines of a box on each page, and a box too short for that stays whole. `widows` and `orphans` count the lines of one paragraph; this counts the lines of the whole box, its title included, and something tall, such as a figure, counts as the lines it takes the place of. Where nothing better is possible the page breaks anyway, and `folio check --layout` says so. Word breaks its own pages and does not know the setting.
- In a document with `sides: two;`, `keep-on-spread: true;` keeps an element on two facing pages, such as a question and the graph it reads: rather than start part-way down a right-hand page and run overleaf, it starts the next left-hand page. It never adds a blank page, so one that starts at the top of a right-hand page may still cross. One that crosses is a warning (`crosses-spread`) with its page numbers; `break-before: even-page` starts it at the top of a spread.

Some pages can be set up apart from the rest:

```
page:first { margin-top: 40mm; }          // the first page
page:left { margin-outer: 30mm; }         // left-hand pages
page.landscape { page-size: A4 landscape; }
grid.wide { break-before: page(landscape); }
```

- `page:first`, `page:left` and `page:right` style the first page and the pages on each side; the first page is a right-hand page.
- `page.landscape { .. }` defines a page master named `landscape`, and `break-before: page(landscape)` gives an element pages of it: a wide table gets landscape pages, and the text after it starts a new page in the master before. Elements one after another that ask for the same master share its pages.
- `page-count-multiple: 4;` pads the document with blank pages to a multiple of four pages, for a booklet (2 for leaves printed on both sides). Blank pages are pages of the `blank` master: `page.blank { content: "This page is intentionally left blank"; }` prints that on them.

Headers and footers are styled like elements, and `content` says what they print:

```
page header { content: "Waves: a revision booklet"; font-size: 8pt; align: end; }
page:first header { content: none; }
page footer { content: "Page " page-number(); align: center; }
```

The header is set in the top margin and the footer in the bottom margin, as wide as the text and centred in the margin's height. `page-number()` is the page's number. `page-count()` is how many pages the document has, so `content: "Page " page-number() " of " page-count();` prints *Page 2 of 5*; in Word it is a field that Word keeps up to date. In a deck, `section-number()` is the number of the deck section the slide is in and `section-count()` how many sections the deck has, so `"Part " section-number() " of " section-count()` prints *Part 2 of 3*.

To number the front pages separately, give their master a `page-numbering`:

```
page.front { page-numbering: "i"; }
section.front { break-before: page(front); }
page:first { page-numbering: none; }      // a cover without a number
```

The pages of `#section(class: "front")[..]` are i, ii, iii, and the text after it starts at page 1 by itself, as each numbering counts its own pages. `"A-1"` numbers an appendix A-1, A-2. References to pages, contents lists and the page box of a PDF viewer show the same numbers, and `page-count()` counts the pages numbered like the page it is on: *Page ii of iii*, then *Page 2 of 5*. A Word file numbers its pages the same way, with Word's own page numbers, which follow your edits. In a two-sided document Word adds a blank page where one is needed for page 1 to be a right-hand page. A count of pages in several sections is fixed text there, and references lose the `A-` of *A-1* once Word updates them.

A header or footer can set text at the start, the centre and the end of its line, each part styled on its own:

```
page header start { content: "Physics"; }
page header center { content: field(doc.title); }
page header end { content: piece("TEACHER COPY", class: "stamp"); }
page header piece.stamp { border: 0.5pt solid #c00; padding: 2pt; color: #c00; }
```

`field(doc.title)` prints the title the document's `#doc` gives, and `field(doc.subject)` its subject. `piece(..)` prints its text in a box of its own, which `page header piece` rules style by its classes. When any item prints something, the header's own `content` is not printed, with a warning. In Word the items are one line with Word's alignment tabs, the title and subject are Word's `TITLE` and `SUBJECT` fields, and a piece is a character style named by its `export-name` or its class, with its border around the text; Word cannot pad a run above and below or round its corners, which the export report lists. On a PowerPoint slide a piece is a text box with its background and border.

On pages with a margin column, `page header { extend: outer; }` sets the header across the text and the column, so its end stands over the notes' far edge; `page footer` takes it too. On two-sided pages it mirrors with the column. It reaches as far in Word.

A header, a footer or a piece can hold small drawings beside its text, made with the primitives a template draws with:

```
page header start { content: shape(circle((0.3, 0.3), 0.3), class: "mark") " Physics"; }
page header shape.mark { fill: #1f5fa8; stroke: none; }
page footer end { content: "Turn over " arrow((0, 0), (0.6, 0)); }
```

Only rules that start with the header or footer style them, so a rule on `shape` for the document's own drawings leaves them alone. They are decoration: a screen reader skips them. Their labels are text in quotes. In Word each is a small picture in the header's line, in PowerPoint a shape you can edit.

`word(key)` prints a word in the document's language, so one stylesheet serves
an English and a Polish document. Folio's own words have the keys `section`,
`figure`, `equation`, `page` and `slide`; a package gives its own in its
manifest, and an `#element` in its `words`:

```
page footer { content: word(page) " " page-number(); }
```

This prints *page 2* in English and *s. 2* in Polish. A word can stand in a
piece, beside a drawing too, and so can a component's furniture function. Where
two components give the same key, name one: `word(theme.listen)`.

The document can say more of itself in named fields of your own, such as
`#doc(title: "Forces", kind: "Worksheet", course: [Physics])`. A header or
footer prints them with `field(doc.kind)`, or as a piece, and a template of the
document places them, `render doc { header: row(field(title) " " field(kind));
body: slot(body); }`. They hold text, a number or a list of them, printed joined
by commas. A field no stylesheet uses is warned of, and one the document does
not give prints nothing.

A slide says what it is in fields of its own, `#slide(eyebrow: [Worked example], mode: "solo", keywords: ("momentum", "impulse"))[..]`, and a slide's header and footer print them with `field(slide.eyebrow)`, a list joined by commas, or as a piece, `piece(field(slide.mode), class: "chip")`. A field no header or footer prints is warned of. A slide's header, footer and backdrop take the tokens the slide sets, so `slide.solo { $mode: $mode-solo; }` and `page footer piece.chip { background: $mode; }` colour the chip of each solo slide. A package's page backdrop is told the slide's deck section and the deck's sections, so it can draw a mark per section with the slide's of class `current`.

### A background layer on every page

`backdrop` on a page master draws shapes and short labels behind everything else on each of its pages: a border, a coloured bar, a note along an edge. It is to a page what a template's `backdrop` is to a block. [`examples/stylesheets/page-backdrop`](examples/stylesheets/page-backdrop/) holds this one:

```
page {
  page-size: A4;
  backdrop:
    shape(rect((10mm, 10mm), (100% - 10mm, 100% - 10mm), radius: 2mm), class: "border")
    label((10mm, 50%), "Mock paper", rotate: 90deg);
}

page backdrop shape.border {
  stroke: 0.5pt solid #7a7a7a;
  fill: none;
}

page backdrop label {
  font-size: 7pt;
  color: #7a7a7a;
  background: #ffffff;
  padding: 0.4mm 2mm;
}

page.cover {
  backdrop: path((0%, 0%), (100%, 0%), of: body, class: "rule");
}

page.cover backdrop path.rule {
  stroke: 1pt solid #b4632d;
}

.cover {
  break-before: page(cover);
}

.questions {
  break-before: page;
}
```

- The layer is a list of `shape`, `path`, `arrow`, `group` and `label`. A coordinate is a length, a ratio of the page, or both (`100% - 10mm`), measured from the page's bottom left corner with `y` going up. `of: body` measures from the text area instead, and `rect` takes a `radius`.
- Rules that start with `page backdrop` give it its look, by class where a layer has several shapes. A master without one says `backdrop: none;`.
- A label is one line of text, the same on every page, centred at its point. `rotate` turns it by quarter turns only (`90deg` reads upwards), as Word and PowerPoint can do no other. With a `background` it hides the line it stands on.
- The layer takes no room from the text, so set the margins to keep clear of it.
- A slide master takes a `backdrop` too, drawn on each of its slides and styled by the same `page backdrop` rules.
- `region: "name"` on a shape or label gives its box a name for packages that read the laid-out pages. It draws nothing itself.
- A package can compute a layer, from measurements in a data file say: its manifest names a function in `[backdrops.<name>]`, and a stylesheet calls it, `backdrop: house.margin-marks();`.

### Not done yet

What Folio does not do yet, each with a warning:

- `page:last` and `page:nth(2)`, which cannot match a page.

## Numbering

Headings, figures, equations, footnotes and list items are numbered by their stylesheet:

```
heading { numbering: "1."; }
heading[level=2] { numbering: "1.1"; }
enum enum { numbering: "(a)"; }
figure { ref-format: number; }
```

- `numbering` takes a pattern string: `"1."`, `"(a)"`, `"i"`, `"A"`, `"1.1"`, or `none`.
- `marker` replaces the number shown before an element: `list-item { marker: "–"; }`.
- The part `marker` styles a number or bullet by itself: `heading > marker { color: #1f5fa8; }` colours the numbers of headings and leaves their text as it is. It takes the text properties (`font`, `font-size`, `font-weight`, `color` …). With `>` the rule reaches the element's own marker only; `question marker` reaches those of the lists inside it too. For a figure write `figure marker`.
- `counter-reset` restarts counters on an element: `heading[level=1] { counter-reset: figure; }` numbers figures from 1 in each chapter. A component's counter is written as a string: `counter-reset: "exam.question";`.
- `counters-within` numbers figures and equations by chapter:

  ```
  heading { numbering: "1"; }
  heading[level=1] { counters-within: figure, equation; }
  figure { numbering: "1"; }
  math { numbering: "(1)"; }
  ```

  The figures of chapter 2 are *Figure 2.1*, *Figure 2.2* and so on, in captions, references and lists, and its equations *(2.1)*, *(2.2)*. The chapter's number is written as its heading writes it, so in an appendix B they are *Figure B.1*. Before the first chapter, figures have a single number. To count within sections as well, name them too: `heading[level=2] { counters-within: figure; }` gives *Figure 2.3.1*. It works on any numbered element: `exam.question { counters-within: figure; }` numbers figures by question.
- `ref-format: number` makes a reference such as `@fig:plates` show *2* rather than *Figure 2*.

## Variant and target scoping

One source can give several outputs, called variants, such as a question paper and its mark scheme ([the variants guide](variants.md)). Stylesheets can style each one differently.

A variant's own stylesheets go in `folio.toml`:

```toml
[project]
styles = ["styles/paper.fsty"]

[variants.markscheme]
targets = ["pdf"]
styles = ["styles/markscheme.fsty"]
```

A block inside any stylesheet can apply to some variants or targets only:

```
@variant markscheme {
  heading {
    color: $mark;
  }
}

@target docx, pptx {
  heading {
    font-size: 14pt;
  }
}
```

- Both take a comma-separated list: `@variant markscheme, teacher { .. }`.
- `@variant[audience=teacher] { .. }` applies to every variant whose [switch](variants.md#switches) `audience` is `teacher`.
- Their rules rank as the variant or target overlay, above the project's plain rules.
- A variant's stylesheets also rank as the variant overlay, so their tokens win over the project's.
- `@target docx` blocks are checked but have no output yet: at present Folio writes PDF and PowerPoint files.

[`examples/stylesheets/variants`](examples/stylesheets/variants/) builds a paper and a mark scheme from one source with both kinds of scoping.

## Local overrides

Sometimes one figure needs more space, or one phrase needs a warning colour. A local override changes the look of one element or passage from the content itself, without a new rule in a stylesheet. Overrides use the same properties and checks as stylesheets, and they beat every stylesheet.

| Form | Example | Styles |
| --- | --- | --- |
| Id rule in the overrides sheet | `#{fig:uniform} { space-after: 2em; }` in the overrides sheet | One labelled element |
| Scoped rule | `#rule strong { color: $warn; }` in content | Its selector, inside the element that holds the rule |
| Layout hint | `#figure(keep-with-next: true)[..]` | One element |
| Override field | `#figure(override: (space-before: 2em))[..]` | One element |
| Styled span or block | `#styled(color: tok.warn)[every unit]` | The content it wraps |

The forms are listed weakest first. [`examples/stylesheets/overrides`](examples/stylesheets/overrides/) uses all five:

```
#rule @variant teacher strong { color: $warn; }

The electric field strength at a point is the force per unit *positive* charge.

#figure(caption: [Field lines between two plates.], keep-with-next: true, override@teacher: (space-before: 2em))[
  Field lines run from the positive plate to the negative plate.
] <fig:plates>

Read #styled(color: tok.warn)[every unit] in the answer carefully.
```

- **Layout hints** are the fields `placement`, `side`, `width`, `wrap-shape`, `column-tracks`, `break-before`, `keep-with-next` and `reserve`, given to an element directly. `width`, `column-tracks` and a live region's `reserve` size an element; the others place it or break the page around it.
- **Scoped rules** are written exactly as in a stylesheet: `$warn` is a token and `#d62728` a colour. A rule moves between content and a stylesheet unchanged.
- **What scoped rules reach**: the elements in the content around them. The headers, rows and cells a render template makes take their element's style, but only a stylesheet rule can select them.
- **Tokens elsewhere in content** are written `tok.warn`. A script cannot compute with them: `tok.size * 1.2` is an error. Use a scoped rule for that.
- **Scoping**: `override@teacher: (..)`, `keep-with-next@exam: true` and `#rule @variant teacher ..` or `#rule @target pdf ..` apply only in that variant or target.
- **On one element**, the forms rank by kind, not by the order you write them: hints, then scoped hints, then `override`, then scoped `override`. `#figure(override: (width: 40%), width: 30%)` gets 40%.
- `#styled` cannot be scoped to a variant or target. Use a scoped rule.
- A colour written out in an override, such as `#styled(color: rgb("d62728"))`, gives the warning `override-literal`, which suggests a token instead.

### Listing overrides

Overrides are allowed in a project's default mode, but Folio keeps track of them. `folio check --report overrides` lists every one, by file and line:

```
$ folio check --report overrides
main.fol:5:2: scoped-rule @variant teacher strong: color
main.fol:9:2: hint figure <fig:plates>: keep-with-next
main.fol:9:2: override @teacher figure <fig:plates>: space-before
main.fol:13:7: styled: color
styles/overrides.fsty:1:1: id-rule #{fig:uniform}: space-after
```

Each line gives the place, the form, the scope, what it styles, the label and the properties. With `--diagnostics json` the list is the `overrides` field of the [JSON document](../diagnostics-json.md).

## Strict mode

Strict mode makes stylesheets the only source of formatting. It suits a department's shared question bank: every question looks the same because no question can carry its own formatting.

```toml
[formatting]
mode = "strict"                           # "local" (the default) or "strict"
strict-paths = ["questions/**"]           # optional: only these files are strict
overrides-sheet = "styles/overrides.fsty"
allow-overrides-sheet = true              # the default
```

| Key | Meaning | When left out |
| --- | --- | --- |
| `mode` | `"local"` or `"strict"` | `"local"` |
| `strict-paths` | Content files that are strict, as patterns: `*` within a folder, `**` across folders, `?` and `[...]`. A pattern that names a folder names what is in it. An error unless `mode = "strict"` | Every file is strict |
| `overrides-sheet` | The stylesheet that holds id rules for single elements | No overrides sheet |
| `allow-overrides-sheet` | Whether the overrides sheet may hold id rules in strict mode | `true` |
| `allow-local-packages` | Whether a strict project may use a package (or component) declared `local`, one that relies on local overrides, without a warning | `false` |

In a strict file, these are errors with the code `strict-mode`:

- a scoped rule (`#rule`);
- a `#styled` span or block;
- an `override` field;
- a layout hint other than `width` and `column-tracks`;
- any field scoped to a variant or target, `width@markscheme` and `column-tracks@exam` included.

So `#grid(column-tracks: (2fr, 1fr))` and an image's `width: 60%` are allowed: they are part of what the content is, like an image's size. A size that differs by variant goes in a rule instead: `@variant markscheme { #{fig:graph} { width: 80%; } }`.

With `allow-overrides-sheet = false`, an id rule in the overrides sheet is an error too. Id rules in the project's other stylesheets are ordinary rules.

[`examples/stylesheets/strict-error`](examples/stylesheets/strict-error/) shows the error on purpose:

```
error[strict-mode]: the layout hint `keep-with-next` of `figure` is a local override, which strict mode does not allow
  ┌─ main.fol:3:54
  │
3 │ #figure(caption: [Two trolleys before a collision.], keep-with-next: true)[
  │                                                      ^^^^^^^^^^^^^^^^^^^^
  │
  = hint: move it to a stylesheet: a rule for a class the element is given, or an id rule (`#{label} { .. }`) in the overrides sheet
  = fix: Move to an id rule in the overrides sheet
```

[`examples/stylesheets/strict`](examples/stylesheets/strict/) is the same kind of project done right: a class rule in the house style and an id rule in the overrides sheet.

More about strict mode:

- When the project has an overrides sheet that may hold id rules, the error comes with a fix that moves the override there. An editor connected to `folio lsp` offers it as a quick fix; `folio promote` makes the same move from the command line.
- The check reads calls as written. An element reached through a variable or `.with` is not seen.
- In strict mode the lint `presentational-class` warns about class names that describe a look, such as `red`, `bold` or `big-text`. Name what the thing is instead: `key`, `data`, `warning`.
- Strict mode also checks every variant for leaks: content a variant hides must not reach its output ([the variants guide](variants.md)).
- `folio build --strict` forces strict mode for one build, for example before sharing a question bank. `folio build --strict=report` lists the violations as warnings and builds anyway, in the project's own mode.

## Promoting an override

`folio promote` moves a local override out of content into a stylesheet. Give it the file and line where the override starts:

```sh
folio promote main.fol:9
```

On the overrides example this removes the hint and the override from the figure:

```
#figure(caption: [Field lines between two plates.])[
  Field lines run from the positive plate to the negative plate.
] <fig:plates>
```

and adds rules at the end of the overrides sheet:

```
#{fig:plates} {
  keep-with-next: true;
}

@variant teacher {
  #{fig:plates} {
    space-before: 2em;
  }
}
```

- By default the override becomes an id rule in the overrides sheet. An element without a label gets one, such as `<figure:3>`.
- With `--class roomy` it becomes a rule for the class `roomy` instead, in the first stylesheet of `project.styles` (or the one `--sheet` names), and the element is given `class: "roomy"`.
- A scoped `#rule` moves as a rule for what it styles inside the element around it, such as `#{fig:plates} strong { .. }`.
- Overrides scoped to a variant or target go into `@variant` and `@target` blocks. `tok.warn` is written `$warn`.
- `folio promote` refuses, and changes no file, when the move would change any PDF build's pages (another rule would win over the moved one), when a value is computed by the script, for a `#styled` span (wrap its content in an element first), and for an id rule when the project has no overrides sheet or a strict one that may hold no id rules.

The [command-line guide](cli.md#folio-promote) lists its options.
