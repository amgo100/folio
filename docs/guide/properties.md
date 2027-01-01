# Property reference

Every property a stylesheet can set in Folio today, in the groups the compiler keeps them in. [Stylesheets](stylesheets.md) explains how rules, the cascade and tokens work; this page lists what the rules can say.

```
heading {
  font: "Source Sans 3";
  font-size: 13pt;
  space-before: 12pt;
  keep-with-next: true;
}
```

The [first example](examples/stylesheets/first-sheet/) builds a handout with a stylesheet like this one.

How to read the tables:

- **Values** gives the kinds of value a property takes. A value of the wrong kind is an error at the declaration, and the declaration is ignored.
- **Initial** is the value where no rule sets one. Folio's base stylesheet sets some of these for particular elements (headings are bold, lists are indented): see [the base stylesheet](stylesheets.md#the-base-stylesheet).
- **Inherited** says whether an element without a value takes its parent's. Text, paragraph, graphics and math properties inherit; the others do not.
- **At present** says what Folio does with the property today:
  - *yes*: it takes effect.
  - *warns*: the compiler accepts it, but nothing reads it yet. A declaration that sets it to anything but its initial value gets the warning "`<property>` is not implemented yet, so this declaration has no effect". For the animation and slides groups the warning comes once per build and property, at the first declaration that sets it.
  - *ignored*: it changes only Office files (the export group), which Folio does not write at present. Builds ignore it without a warning.

- **Applies to**, under each group's heading, says what the group's properties style. A declaration on something else has no effect, and the compiler warns at it, once per rule: "`page-size` applies to pages only", "`color` does not apply to pages", "`background` does not apply to `strong`, which is inline". A declaration of the initial value is never reported.

Lengths take the units `pt`, `mm`, `cm`, `in`, `em` and `rem`. A length in `em` is relative to the element's font size (for `font-size`, to its parent's), and one in `rem` to the document's font size (on slides, the slide master's body text), the same wherever it is written: use `rem` for spacing that should not change with a smaller or larger text, so that one `doc { font-size: .. }` resizes a whole document. A zero needs no unit. Colours are written `rgb("1f5fa8")` or `#1f5fa8`; colour names such as `red` are not colours.

## Text

Applies to every element, inline or block. `font-size` applies to pages too: a page's margins in `em` are computed at it. A page's margins in `rem` are computed at the document's font size.

| Property | Values | Initial | Inherited | At present |
| --- | --- | --- | --- | --- |
| `font` | A family name or a list of them, tried in order for each character: only the characters the first family lacks take a later one | `"New Computer Modern", "STIX Two Math"` | yes | yes |
| `font-size` | A positive length; `0`, a negative size, or one such as `1em - 8pt` that could be negative, is an error | `11pt` | yes | yes |
| `font-weight` | `normal`, `bold`, or a whole number from 1 to 1000, such as `700` | `400` | yes | yes |
| `font-style` | `normal`, `italic`, `oblique` | `normal` | yes | yes |
| `tracking` | A length added between letters | `0pt` | yes | yes |
| `text-transform` | `none`, `uppercase` or `lowercase`: letters set in capitals or small letters, by the text's language, while the text stays as written for search, reading aloud and editing; Word's and PowerPoint's own capitals | `none` | yes | yes |
| `baseline-shift` | A length: positive raises text, negative lowers it, and the line grows to fit | `0pt` | yes | yes |
| `features` | `none`, or a list of OpenType feature settings: a tag of up to four characters such as `"smcp"`, a tag turned off (`"-liga"`) or with a value (`"ss01=2"`) | `none` | yes | yes |
| `lang` | `auto`, or a BCP 47 language tag such as `"pl"` or `"en-GB"`, for hyphenation and quotation marks; a two-letter language that is not an ISO 639 code is a warning | `auto` (the project's `lang`) | yes | yes |
| `color` | A colour | black | yes | yes |

## Paragraph

Applies to blocks that hold text, and inherits into them.

| Property | Values | Initial | Inherited | At present |
| --- | --- | --- | --- | --- |
| `leading` | A length that is not negative: the space between lines | `0.65em` | yes | yes |
| `line-height` | `auto`, or the distance from one line to the next, in place of the font's height and `leading`: a number of font sizes such as `1.15`, or a length. Lines with larger text, tall formulas or pictures still grow | `auto` | yes | yes |
| `indent` | A length: the first line's indent | `0pt` | yes | yes |
| `align` | `start`, `center`, `end` | `start` | yes | yes |
| `justify` | `true`, `false` | `true` | yes | yes |
| `hyphenate` | `auto`, `true`, `false` | `auto` | yes | yes |
| `protrusion` | `true`, `false`: punctuation and hyphens hang into the margin | `false` | yes | yes |
| `widows` | A whole number of lines, not negative | `2` | yes | yes |
| `orphans` | A whole number of lines, not negative | `2` | yes | yes |

## Block

Applies to blocks. An element that is always inline (`strong`, `emph`, `ref`, `link`, `cite`, `image` …) takes only its box: `padding`, `padding-start`, `padding-end`, the borders, `background` and `box-decoration-break` draw a box around its text, as a pill or a highlight, in PDF and in `folio present`. Its padding and borders at its start and end take up room in the line; above and below the text they do not make the line taller. Where a line breaks inside the box, `box-decoration-break` says whether each part is left open at the break (`slice`) or closed with the box's padding and borders (`clone`). The spaces at the ends of an inline element stay outside its box. Word and PowerPoint do not draw inline boxes yet. `raw`, `math` and `styled` are blocks where they stand alone (a raw block, a display, a styled block), so rules naming them are not judged. `width` applies to blocks, images and drawings: `#draw`, and a component's drawings such as `#plot`; on another inline element it is a warning.

| Property | Values | Initial | Inherited | At present |
| --- | --- | --- | --- | --- |
| `space-before` | `auto`, or a length. `auto` is no space, but half an em above a display formula where another one is next to it, so that formulas in a row stand apart as paragraphs do; the base stylesheet gives it to display formulas | `0pt` | no | yes |
| `space-after` | `auto`, or a length. `auto` is no space, but half an em below a display formula where another one is next to it, so that formulas in a row stand apart as paragraphs do; the base stylesheet gives it to display formulas | `0pt` | no | yes |
| `padding` | One length for every side, or a list of one to four lengths, as in CSS: `2mm 4mm`; none negative | `0pt` | no | yes |
| `padding-start` | `auto`, or a length, not negative: the padding at the start of the lines, the left in a language written left to right and the right in one written right to left, by the block's `lang`. `auto` takes the side from `padding`; a `padding` declaration that outranks this one sets the side too | `auto` | no | yes |
| `padding-end` | As `padding-start`, at the end of the lines | `auto` | no | yes |
| `border` | `none`, or at most one width, one style and one colour, in any order: `0.5pt solid $accent`, `1pt dashed`. The styles are `solid`, `dashed`, `dotted`, `none` and `hidden`; a width must not be negative | `none` | no | yes |
| `border-top` | As `border`; `auto` takes `border`'s value | `auto` | no | yes |
| `border-right` | As `border-top` | `auto` | no | yes |
| `border-bottom` | As `border-top` | `auto` | no | yes |
| `border-left` | As `border-top` | `auto` | no | yes |
| `border-color` | `auto`, `none` or a colour: the colour of the borders the block has, over the ones they name. `none` draws no line and keeps its room, so a rule on a state (`card:open`) can bring a frame out | `auto` | no | yes |
| `background` | `none`, or a colour | `none` | no | yes |
| `background-grid` | `none`, or a grid behind the block, across its whole box: a list of levels as [`grid-levels`](#graphics) takes, such as `5mm` or `2mm 0.3pt #c4c4c4, 10mm 0.6pt #808080`. Answer space (`display: space`) shows it | `none` | no | yes; in Word and PowerPoint as editable shapes behind the text, one for each level, except in a table's cell or on a part of an element |
| `border-radius` | One radius for every corner, or a list of one to four, as in CSS (from the top-left corner, clockwise): `6pt`, `6pt 0pt`; each a length or a ratio of the box's shorter side (`50%` makes a pill), none negative. The background and borders follow the rounded corners; a block broken across pages rounds only the corners each page's part has, a table's corner cells take its corners, and an inline box (a pill) rounds the ends its line holds. On an image it clips the image to its box's rounded corners | `0pt` | no | yes in PDF and the preview; Word and PowerPoint draw square corners for now, except PowerPoint's shapes of inline boxes |
| `keep-with-next` | `true`, `false`: no page break between this block and the next | `false` | no | yes |
| `keep-together` | `true`, `false`: no page break inside the block | `false` | no | yes |
| `keep-on-spread` | `true`, `false`: in a document with `sides: two`, the block stays on two facing pages where it can, and is a warning where it does not. With `sides: one` it does nothing | `false` | no | yes in PDF and the preview; nothing in Word and PowerPoint |
| `break-cost` | A number from 0 to 1000: how much a page break inside the block is avoided, against leaving the page before it empty. `40` moves the block to the next page where that leaves up to a fifth of the page empty, `250` up to half, `1000` always; the costs of nested blocks add up (see [page setup](stylesheets.md#page-setup)) | `0` | no | yes in PDF and the preview; nothing in Word and PowerPoint, and Word's export report names it |
| `break-min-lines` | A whole number of lines, not negative: the fewest lines of the block that a page break inside it leaves on either page, counted over all its paragraphs. `3` keeps a break from leaving one or two lines of a box behind, or taking only those along; `0` and `1` ask for nothing (see [page setup](stylesheets.md#page-setup)) | `0` | no | yes in PDF and the preview; nothing in Word and PowerPoint, and Word's export report names it |
| `break-before` | `auto`, `page`, `odd-page`, `even-page`, `column`, or `page(name)`: a new page of the master `page.name` defines, for as long as the element lasts | `auto` | no | yes; `column` moves the content of a layout container, such as a column set, to its next region (the next column); in the page's own flow it falls where `auto` would |
| `breakable` | `true`, `false` | `true` | no | yes |
| `running-mark` | `auto`, `true`, `false`: the element sets a running mark, its first paragraph's text, for headers and footers; `auto` for headings and sections | `auto` | no | yes |
| `trailer` | A render template's items set at the end of the block's first paragraphs, after an em; `align-end(..)` flush right, on a line of its own where it does not fit: `align-end("[" field(marks) "]")` | `none` | no | yes |
| `trailer-position` | `inside`; `margin` to hang the trailer past the end of its line, an em into the margin, where it takes no room from the text; or `below` to set it on a line of its own after everything the element holds, kept with the last line above it; there a `rule(..)` draws a line, with text or alone. The part `trailer` styles it: `question > trailer { align: end; space-before: 6pt; }` | `inside` | no | yes |
| `width` | `auto`, `fit-content`, a length, a ratio such as `60%`, or a number of line widths; above 0. A block's border box: `fit-content` as wide as its widest line, a length that wide, a ratio or number that part of its parent's content; never wider than its parent's content, and placed by its `align` (`.tab { width: fit-content; }`). In a column set it is sized and placed in its column, and in a block that `extend` widens, in the widened width. An image keeps its natural size with `fit-content`. A drawing's length is the width its geometry spans; its ratio or number is that part of its line's width for its whole box, labels and lines included, its geometry scaled to fit and its height keeping its shape. A handout's slide (`slide`) is a picture of the slide as wide as its lines with `auto` | `auto` | no | blocks, images, drawings and a handout's slides; a warning on other inline elements and a deck's slides, at a rule that names the element or else at the element |
| `align-box` | `parent`, or `body`: the block is as wide as the page's text, or sized by its `width` and placed by its `align` in it, whatever the blocks around it are indented by, as a figure in a part of a question centred on the page is. In a table's cell, a note, a figure that floats or a column, that one's width | `parent` | no | yes |
| `aspect-ratio` | `auto`, or a number above 0 (`1`, `4 / 3`): an image's box's width over its height; `auto` takes the image's own shape | `auto` | no | images only |
| `object-fit` | `fill`, `contain` or `cover`: how an image fills a box of another shape: stretched to it, whole inside it, or covering it and cropped by it | `fill` | no | images only; in Word and PowerPoint a cropped picture keeps its whole image, and `contain` gives the picture the fitted image's size |
| `object-position` | `auto`, or a place across the box and one down it (`left top`, `centre 25%`), each a ratio of the room the image leaves (`0%` the start, `100%` the end), a length from the start, or `left`, `centre`, `right`, `top`, `bottom`; one value places the image across, or down for `top` and `bottom`; `auto` centres it | `auto` | no | images only |
| `min-height` | A length that is not negative: the least height of the content box | `0pt` | no | yes |
| `align-content` | `auto`, `start`, `center`, `end`: where the content stands in a box taller than it, that is a block with a `min-height`, a grid's cell or a slide (what follows its title). `auto` is `start`, and on a slide the document's value | `auto` | no | on blocks with a `min-height`, cells and slides |
| `rule-lines` | `none`, or a number of ruled lines after the content, or under it with `display: overlay`, not negative | `none` | no | yes |
| `rule-spacing` | A positive length: the distance between ruled lines | `8mm` | no | yes |
| `rule-stroke` | `auto` (0.5pt solid black), `none`, or a border such as `0.4pt dashed` | `auto` | no | yes |
| `rule-breakable` | `true`, `false`: a page break may fall between ruled lines | `false` | no | yes |
| `space-height` | `auto` (the height of the content it replaces), or a length | `auto` | no | yes |
| `space-allowance` | A ratio or a number above 0 and at most 100 (`1.5`, `150%`): the room for handwriting, which multiplies the height of `display: space` and `overlay` where the content sets it, not `rule-lines` or a set `space-height` | `1` | no | yes |
| `space-scale` | A ratio or a number above 0 and at most 100 (`50%`, `0.5`) that multiplies the whole room for writing, whatever sets it: `rule-lines`, to whole lines and at least one, and the height of `display: space` and `overlay` | `1` | no | yes |
| `space-breakable` | `true`, `false`: a page break may divide the space of `display: space` and `overlay` | `false` | no | yes |
| `box-decoration-break` | `slice`, `clone`: where a line breaks inside an inline element's box, whether each part is left open at the break or closed with the box's padding and borders | `slice` | no | in PDF and `folio present`; in Word an inline box is run shading and a run border without padding; in PowerPoint a box with a border is a shape where the slide's layout sets each part, and one without is a highlight |
| `grid-snap` | `auto`, `none`, `lines`, `block`, `rows` or a fraction: how a block's lines meet the page's baseline grid. `lines` puts every baseline on the grid; `block` leaves the block where it falls and puts the line after it on the grid; `auto` is `lines` for a paragraph's lines and `block` for anything else, and headings snap as a block. `rows` on a table makes each row whole grid lines tall, or, in an answer laid over ruled lines (`display: overlay`), whole ruled lines with the text of its cells on them. A fraction above 0 and at most 1 (`1/2`, `0.5` or `50%`) puts every baseline on a finer grid of that fraction of the step, as a large heading of several lines may want; the line after it is on the page's grid again. Not inherited, so the paragraphs of a block that snaps as a whole snap their own lines | `auto` | no | yes |
| `grid-snap-align` | `below`, `above` or `centre`: where the space a block that snaps as a whole leaves goes, after it, before it or half each | `below` | no | yes |

`rule-*` and `space-*` belong to answer space: see the [exam guide](exam.md). With `display: overlay`, content stands on the ruled lines of its space, or on the finest lines of its `background-grid`, and `grid-snap` and `grid-snap-align` on the blocks inside it say how.

## Numbering

Applies to numbered elements, outlines and figure lists. `counter-reset` applies to pages too: `page { counter-reset: footnote; }` numbers footnotes per page.

| Property | Values | Initial | Inherited | At present |
| --- | --- | --- | --- | --- |
| `numbering` | `none`, or a pattern string: `"1."`, `"(a)"`, `"i"`, `"1.1"` | `none` | no | yes |
| `counter-reset` | `none`, a counter name such as `figure`, a component's counter as a string such as `"exam.question"`, or a list of them | `none` | no | yes |
| `counters-within` | `none`, or counters as `counter-reset` names them: they are numbered within the element, such as *Figure 2.1* in chapter 2 | `none` | no | yes; in Word as fields |
| `marker` | `auto` (the element's number), `none`, or a string set in its place, such as `"•"`. The part `marker` styles it: `list-item > marker { color: #1f5fa8; }` | `auto` | no | yes |
| `marker-position` | `auto`, `inside`, or `hanging` with or without a length | `auto` | no | `hanging 18pt` hangs the marker in an 18pt gutter at the start of the element, its text after it; `hanging` alone is 1.5em |
| `ref-format` | `auto` (word and number: *Figure 2*), `number` (the number alone) | `auto` | no | yes |
| `title-stop` | `drop`, `keep`: whether outlines drop a full stop that ends a title | `drop` | no | yes |

## Visibility

Applies to any element.

| Property | Values | Initial | Inherited | At present |
| --- | --- | --- | --- | --- |
| `display` | `auto`, `none`, `block`, `inline`, `run-in`, `hidden`, `space`, `overlay`, or `placeholder("…")`. `run-in` sets a heading, or another block of one paragraph's text, at the start of the paragraph after it | `auto` | no | yes |
| `run-in-separator` | A string: what stands between a `display: run-in` element and the paragraph it starts, in the element's own look: `". "` | an em space | no | yes |
| `show-only` | `none`, or the parts or child elements to keep | `none` | no | yes |
| `collect` | `none`, or a string: the name of the collection that a shown block moves to, which `#collected("name")` prints | `none` | no | yes |
| `visibility` | `visible`, `hidden`: hides the element and all it holds, and keeps its space. A rule on a component's state may set it; PDF, Word and PowerPoint leave out what stays hidden | `visible` | no | yes |

`display` is how variants hide content: see the [variants guide](variants.md).

## Templates

Applies to elements with render templates.

| Property | Values | Initial | Inherited | At present |
| --- | --- | --- | --- | --- |
| `template` | `auto` (the element's default render template), `none`, or a template's name | `auto` | no | yes |
| `backdrop-break` | `slice`, `clone`: how a block broken across pages draws its template's backdrop | `slice` | no | yes, but a block broken in a note, a table cell or a column set draws it whole on each page |

## Extent

Applies to blocks, to containers such as column sets, and to a page's header and footer (`page header { extend: outer; }`). A block widened with `extend` is laid out in the body together with a page's margin column on that side (`margin-column`, under Page), and so are the blocks inside it. Margin notes keep out of the stretch of the column it covers: one that would reach beside it moves up before it or down past it, and one anchored inside it stands below it, level with the first line after it (`note-displaced`, shown by `folio check --layout`). On a page without a margin column on that side the block keeps the body's width, with an `extend-ignored` warning. A table inside a widened block is as wide as the block on each page, and blocks in footnotes, floats and margin notes keep the width they have in the body. A header or footer keeps the body's width on a page without the column, with no warning.

| Property | Values | Initial | Inherited | At present |
| --- | --- | --- | --- | --- |
| `extend` | `none`; `outer`, `inner` or `both`: the body together with the margin column on that side. On a two-sided document `outer` and `inner` mirror between left and right pages; on a one-sided one `outer` is the right and `inner` the left. `both` widens each side that has a margin column | `none` | no | yes |

## Placement

Applies to blocks, floats and margin notes; `column-tracks`, `row-tracks`, `row-breakable` and `header-rule` to tables.

| Property | Values | Initial | Inherited | At present |
| --- | --- | --- | --- | --- |
| `placement` | Where a block, a float or a margin note goes: `auto` (what the element is declared as: a block in the text, a float as `float`, a note in the margin; the base stylesheet sets figures `here`), `here` (in the text, where it is written), `float` (where it stands when it fits there, else the top or foot of a page, else a page of floats), `top`, `bottom`, `page` (a page of floats alone), `wrap` (beside the text of its paragraph, which wraps around it), `margin` (in the margin column) | `auto` | no | On a slide a float stands where it is written |
| `side` | The side of the body a `wrap` float stands against: `auto` (the outer side), `inner`, `outer`, `left`, `right`. On a one-sided document the outer side is the right | `auto` | no | yes |
| `float-order` | `auto`, or a string: the float's class, whose floats keep their source order; `auto` is the element's name, so figures keep theirs | `auto` | no | yes |
| `note-max-raise` | `auto` (as far as the top of the margin column), or a length: how far above its anchor line a margin note may move to make room for the notes after it | `auto` | no | yes |
| `note-min-width` | A length: the narrowest margin column a margin note is set in; in a narrower one, or on a page without one, the note is an error | `20mm` | no | yes |
| `align-point` | `auto`, `top`, `center`, `bottom`, `baseline`, or `baseline(<part>)` such as `baseline(caption)`: the point of a margin note, a margin figure or a `wrap` float that is level with the line it stands beside, or of a picture that is level with the line it stands in. `top` is level with the top of the line's capital letters, `center` with the middle of its small letters, and the others with its baseline. `auto` is the top for a margin figure that starts with a picture, and the first baseline for any other note; a note written between paragraphs that starts with a picture takes the top too, and so does every `wrap` float. A picture in a line takes its own `baseline` by default, its bottom edge where it names none | `auto` | no | Margin notes, margin figures, `wrap` floats, and images, icons and drawings; Word lowers a picture by its own height at most, and cuts one off on a baseline grid |
| `bleed` | `none`, or `body` and a length: how far a margin figure anchored at the start of a paragraph reaches into the body, standing level with the paragraph's top; the text beside it wraps around it, `wrap-gap` from it | `none` | no | yes |
| `float-area` | `container` or `page`: where a float inside a layout container, such as a column set, goes: the top or foot of its own column, at the column's width, or the top or foot of the page's body, at its width; a container without float areas of its own uses the page's. An element set `here`, as figures are unless a stylesheet says otherwise, does not float | `container` | no | yes |
| `max-defer` | A whole number: how many pages a float may wait after its anchor's page before a page of floats is made for it | `2` | no | yes |
| `wrap-sides` | `auto` (text takes the wider side of a `wrap` float) or `both` | `auto` | no | `both` warns |
| `wrap-gap` | A length: the distance between a `wrap` float and the text beside it | `6pt` | no | yes |
| `wrap-min-line` | A percentage of the body: the narrowest line set beside a `wrap` float; the float is no wider than leaves its lines that much | `25%` | no | yes |
| `wrap-clear` | `block` or `none`: whether a heading, code, a table, display maths or a layout container that meets a `wrap` float is set below it, or beside it | `block` | no | yes |
| `wrap-align` | `auto` (a `wrap` float stands level with the first line of the paragraph it is written in, or of the paragraph after it) or `anchor-line` (level with the line it is written in); `align-point` chooses the point of the float | `auto` | no | yes |
| `wrap-shape` | `auto`: text wraps around a float's box | `auto` | no | other values warn |
| `column-tracks` | A table's column widths: a number of equal columns, or a list of `auto`, lengths and `fr` shares such as `(auto, 1fr, 2fr)` | `auto` | no | yes |
| `row-tracks` | A table's row heights, written as `column-tracks` | `auto` | no | yes |
| `row-breakable` | `true`, `false`: a table row may break across pages | `false` | no | yes |
| `header-rule` | `none`, or a border, written as `border`, drawn under a table's header rows | `none` | no | yes |

## Page

Applies to pages only: page properties go in the `page { .. }` rule, or in a rule for some pages (`page:first`, `page:left`, `page:right`) or a named master (`page.landscape`), which take no other property but `counter-reset` and `font-size`. `content` also applies to a page's header and footer, `page header { .. }` and `page footer { .. }`, which take the text properties as well. See [page setup](stylesheets.md#page-setup).

| Property | Values | Initial | Inherited | At present |
| --- | --- | --- | --- | --- |
| `page-size` | `A3`, `A4`, `A5`, `letter`, `legal`, one of them turned (`A4 landscape`, `A4 portrait`), or a width and a height: `210mm 297mm` | `A4` | no | yes |
| `margin-top` | A length | `20mm` | no | yes |
| `margin-bottom` | A length | `20mm` | no | yes |
| `margin-inner` | A length: the margin on the binding side, the left of every page unless `sides: two` | `20mm` | no | yes |
| `margin-outer` | A length: the margin on the other side | `20mm` | no | yes |
| `sides` | `one`, or `two`: left-hand pages mirror the inner and outer margins | `one` | no | yes |
| `page-breaks` | `look-ahead`: a page of a PDF ends where it and the three pages after it leave the least empty; `forward`: where the page alone does | `look-ahead` | no | yes |
| `page-numbering` | `none`, or a pattern whose last counting symbol (`1`, `i`, `I`, `a`, `A` or `*`) counts the pages: `"i"`, `"A-1"`. Each numbering counts its own pages from 1; a page with `none` has no number and is not counted | `"1"` | no | yes, but a deck's slides keep their slide numbers, and Word has no `*` |
| `page-count-multiple` | `1`, `2` or `4`: pads the document with pages of the `blank` master to a multiple of that many pages | `1` | no | yes |
| `float-area-max` | A percentage: the most of the body that floats at a page's top and foot may take | `70%` | no | yes |
| `text-area-min` | A percentage: the least of the body that a page with floats at its top or foot leaves its text | `20%` | no | yes |
| `max-floats-top` | A whole number: the most floats at a page's top | `2` | no | yes |
| `margin-column` | `none`, or a column for margin notes in the margin beside the body: its side, `outer` or `inner`, then `width` and a length, then optionally `gap` and a length (`5mm` unless given): `outer, width 32mm, gap 5mm`. A column that would pass the edge of the page is cut there | `none` | no | yes |
| `baseline-grid` | `none`, or a length: the body's baseline grid, whose lines body text stands on. Margin notes start level with their anchors, on it; table cells and floats keep their own spacing, and footnotes theirs unless `footnote-grid` gives them a grid | `none` | no | yes |
| `grid-offset` | A length: where the grid's first line stands below the body's top, within one line of the grid | `0pt` | no | yes |
| `backdrop` | `none`, or graphic primitives drawn behind every page of the master, in the coordinates of the page | `none` | no | yes, but Word and PowerPoint leave it out on a template of their own |
| `footnote-grid` | `none`, or a positive length: a grid for footnotes and margin notes. Footnotes' lines stand on it, every step up from the foot of the body; a margin note's first line stays level with its anchor and its later lines are steps apart. A line taller than a step, by its font's ascender and descender, takes two, so 8pt notes want about 11pt | `none` | no | yes |
| `content` | `none`, text, `page-number()`, `page-count()`, `section-number()` and `section-count()` in a deck, `first-mark(..)`, `last-mark(..)`, `field(doc.title)`, `field(slide.name)`, `word(page)`, `piece(..)`, a component's furniture function such as `turn-over()`, a graphic primitive such as `shape(circle((0, 0), 1))`, or several of them: `"Page " page-number()`, `"Page " page-number() " of " page-count()`. `first-mark(section)` is the first section that starts on the page, or the last before it; `last-mark(heading)` the last heading on it, or the last before it; a component's element is named as a string, `"exam.question"`. What a header or footer prints, and a `blank` page in its body | `none` | no | yes |

## Graphics

Applies to drawings (`#draw`) and their graphic primitives (`shape`, `path`, `arrow`, `label`, `axis`, `grid-paper`, `group`); set on any element, they inherit into the drawings inside it.

| Property | Values | Initial | Inherited | At present |
| --- | --- | --- | --- | --- |
| `stroke` | `none` (no line, whatever `stroke-width` and `stroke-color` say), or a width, a colour and a dash style (`solid`, `dashed`, `dotted`) in any order: `1.2pt $ink` | `auto` (a 0.6pt line) | yes | yes |
| `stroke-color` | `auto`, or a colour: the line's colour, before `stroke`'s and the palette's, wherever it is set | `auto` | yes | yes |
| `stroke-width` | `auto`, or a length: the line's width, before `stroke`'s, wherever it is set | `auto` | yes | yes |
| `dash` | `auto` (the style of `stroke`), `none`, `solid`, `dashed`, `dotted`, or dash and gap lengths such as `4pt 2pt` | `auto` | yes | yes |
| `line-cap` | `butt`, `round`, `square` | `butt` | yes | yes |
| `line-join` | `miter`, `round`, `bevel` | `miter` | yes | yes |
| `fill` | `none`, `auto` (none), a colour, or `palette`: the inside of a closed shape or path; `palette` takes the shape's entry of the `palette`, whatever colour its line has, so `series { fill: palette; }` fills each series' bars in its own colour | `auto` | yes | yes |
| `opacity` | A ratio or a number from 0 to 1, which fades lines and fills | `100%` | yes | yes |
| `hatch` | `none`, or an angle and a distance: lines across a closed shape, `45deg 3pt` | `none` | yes | yes |
| `symbol` | `auto` (none), `none`, `circle`, `square`, `diamond`, `triangle`, `cross`, `plus`, `circled-dot`, `circled-cross`, optionally with its size (`cross 3pt`): a mark at each point of a path or arrow, in the line's colour; with a `fill`, filled with it and outlined in the line's colour, so `fill: #ffffff` makes a hollow circle | `auto` | yes | yes |
| `symbol-size` | `auto` (the size `symbol` gives, else 4pt), or a length: how large symbols are | `auto` | yes | yes |
| `head` | `auto` (a stealth head on an arrow, none elsewhere), `none`, or a kind (`stealth`, `triangle`, `open`, `bar`, `dot`) and optionally its length: `stealth 5pt`; a length alone sizes the line's own head | `auto` | yes | yes |
| `tail` | As `head`, at a line's start | `none` | yes | yes |
| `head-size` | `auto` (4pt and one and a half times the line's width), or a length: a head's length where `head` gives none | `auto` | yes | yes |
| `label-position` | `auto`, `start`, `middle`, `end`, or a ratio of the line's length: where along it a label stands. `auto` is the end of a line and a shape's middle | `auto` | yes | yes |
| `label-side` | `auto`, `center`, `above`, `below`, `left`, `right`, `above-left`, `above-right`, `below-left`, `below-right`: the side of its anchor a label prefers | `auto` | yes | yes |
| `label-gap` | A length: the space between a label and its anchor | `3pt` | yes | yes |
| `label-avoid` | `auto` for labels and legends to keep clear of a primitive's lines, `none` to let them stand on them, as the default stylesheets do for graph paper and a plot's gridlines | `auto` | yes | yes |
| `tick-length` | A length: how far an axis's tick reaches on each side of it, set on its parts `axis > tick` and `axis > minor-tick` (minor ticks 1pt, and hidden, by default) | `2pt` | yes | yes |
| `grid-levels` | The levels of graph paper (`#grid-paper`, and the paper under a plot), finest first: each a distance between lines and, optionally, their width, colour and dash style, such as `2mm 0.3pt #c4c4c4, 10mm 0.6pt #808080`; or `none` | `5mm` | yes | yes |
| `legend-position` | `auto` (the corner whose block meets the least of the drawing's lines), `top-left`, `top-right`, `bottom-left`, `bottom-right`: the corner of the drawing a legend (`group(legend: true)`) stands in, inside the box its axes enclose where it has axes, set on the legend's group | `auto` | yes | yes |
| `height` | `auto`, or a length: the height a drawing's geometry spans, by scaling its unit; an image's or icon's height where its `width` is `auto`, its width keeping its shape (an `icon` is `1em` high) | `auto` | no | yes |
| `aspect` | `auto` (1), or a number: the ratio of a drawing's `y` unit to its `x` unit | `auto` | no | yes |
| `palette` | `auto`, `none`, a colour or a list of colours (a token may hold the list): a primitive without a line colour of its own takes the entry for its place among its siblings | `auto` | yes | yes |

## Animation

Applies to elements on slides.

| Property | Values | Initial | Inherited | At present |
| --- | --- | --- | --- | --- |
| `entrance` | `none`, or `appear`, `fade`, `wipe`, `fly-in` or `zoom`, with arguments where it takes them and a duration: `fade 250ms`, `wipe(from-left) 400ms` | `none` | no | stored for PowerPoint and live; PDF shows no effects |
| `exit` | as `entrance` | `none` | no | stored for PowerPoint and live; PDF shows no effects |
| `emphasis-effect` | `none`, or `color(..)`, `bold`, `grow` or `pulse`, with a duration where given | `none` | no | `color(..)` and `bold` show in PDF and PowerPoint; `grow` and `pulse` are stored for live |
| `state-effect` | `none`, or an effect of `entrance` or `emphasis-effect` | `none` | no | stored for PowerPoint and live; PDF shows no effects |
| `transition` | as `entrance`, on a `#slide` | `none` | no | PDF plays it on the slide's first page; stored for PowerPoint and live |
| `duration` | `auto`, or a duration such as `0.5s`: the duration of an effect that names none | `auto` | no | as the effect it times |

## Slides

Applies to slides, lists, dynamic elements and live regions.

| Property | Values | Initial | Inherited | At present |
| --- | --- | --- | --- | --- |
| `reveal` | `true`, `false`: on a list, whether its items appear one per step, their space kept | `false` | no | yes |
| `step` | `none`, or `next`: on a slide, the element appears from the step after the highest its slide has named so far (the first on step 2, the next on step 3), its space kept, and nothing after it waits | `none` | no | yes |
| `animation` | `none`, or `flatten` (on a slide or on `doc`): its slide shows once, at its last step, as a handout's picture of it does | `none` | no | yes |
| `animation-frames` | `none`, or a number from 2 to 60: on an `#animate`, how many frames of its motion are sampled after its state at `from`. The states share one box, the union of theirs, so what is around the drawing stays put | `none` | no | frame pages in PDF and, with `office = "match-pdf"`, a flipbook in PowerPoint |
| `live-static` | `auto` or `samples` (a live region's samples on pages, or slides, of their own after its slide), `default` (its defaults alone), or `grid` (its defaults and samples side by side, at most three to a row, each captioned with its values) | `auto` | no | yes |
| `overflow` | `auto`, `error`, `clip` or `shrink`: whether a rendering larger than its `reserve` is accepted (`clip`, `shrink`) or not: for a live region an error (`auto`, `error`), for a dynamic element a warning (`auto`) or an error | `auto` | no | checked; layout does not clip or shrink yet |
| `reserve` | `auto`, a length, a width and a height (`6cm 2cm`), or a string measured in the element's font (`"00:00"`): the box a dynamic element occupies. `auto` is its largest rendering; a smaller box is a warning (an error with `overflow: error`). Of a live region's, only the height is kept | `auto` | no | yes |
| `fallback` | On a dynamic element, what PDF, DOCX and PPTX show: `auto` (its component's: a slider's caption, a countdown's time), `caption` (its label and value), `none`, or text (`text("5 minutes")` or a string) | `auto` | no | yes |
| `static-state` | `auto`, or the name of a state the dynamic element declares: the state PDF and Word show it in, on every step, with all that the state's rules restyle; and PowerPoint, where the element does not play. `auto` is the state it starts in | `auto` | no | yes; a live build ignores it |
| `slide-role` | `auto`, `title` (the slide's title, styled by its master's `title` placeholder), `picture`, or `notes` (speaker notes, left out of the slides' pages) | `auto` | no | yes |
| `slide-layout` | `auto`, or the name of a `slide-layout`: the layout of the slide the element is on | `auto` | no | yes |
| `slide-area` | `auto`, or the name of an area of the slide's layout: on a block at the top of a slide, the area it stands in | `auto` | no | yes |
| `slide-master` | `auto`, or the name of a `slide-master`: on `doc`, the deck's master, and on a `#slide`, that slide's; a slide is a page of its master, styled by its placeholders | `auto` (the last master defined) | yes | yes |
| `slide-background` | `none`, or a colour: on a `#slide`, its background, over its master's | `none` | no | yes |
| `slide-overflow` | `auto` (shrink the text, or split the slide where half its size does not fit), `shrink`, `split`, or `error`: what PowerPoint does with text too long for a slide's body placeholder | `auto` | yes | yes |
| `presentation` | On `doc`: `auto` (a deck where the document has a `#slide`, and in PowerPoint and live builds, whose slides include a paper's questions), `deck` (a deck in every target, PDF step pages too) or `handout` (a document of pages: each slide a picture of its last step, followed by its handout notes) | `auto` | no | yes |
| `bullet-levels` | `auto`, or a number: the levels of bullets of a slide master's `body` placeholder | `auto` | no | warns |
| `slide-fit-margin` | A percentage: the share of a body placeholder's height kept free when its text is fitted to it | `5%` | yes | yes |

## Export

Applies to any element, for Office files.

| Property | Values | Initial | Inherited | At present |
| --- | --- | --- | --- | --- |
| `export-name` | `none`, or the name of a Word or PowerPoint style | `none` | no | ignored |
| `export-as` | `image` (a picture: SVG with a PNG fallback), `native` (editable Office shapes; a drawing they cannot express is its picture, listed in the export report) | `image` | no | yes |
| `docx-template` | On `doc`: `none`, or the path of a Word template (`.dotx`), relative to the stylesheet and inside the project. A DOCX build is written on it: the template's styles of the document's style names are reused, and its theme, page setup and headers apply where the stylesheets set none ([SPEC §11.2](../SPEC.md#112-docx)). A variant can name another, or `none` | `none` | no | yes |
| `docx-note` | On a note (`footnote`, `sidenote`, `marginfigure`): `text-box` (a text box in the margin beside its anchor's line) or `footnote` (a Word footnote; a margin figure's caption and picture in the note) in DOCX ([SPEC §11.2](../SPEC.md#112-docx)). The base stylesheet gives footnotes `footnote`; a class gives some notes the other | `text-box` | no | yes |
| `pptx-grid` | On a grid: `auto` (a PowerPoint table where every cell holds text only, else shapes), `table`, or `shapes` (a text box for each cell where the slide's layout sets it, with pictures, drawings and formulas in their places) in PPTX. In an easy-to-edit file `auto` makes a table of a grid with rows, and sets the cells of any other side by side ([SPEC §11.3](../SPEC.md#113-pptx)) | `auto` | no | yes |
| `docx-*`, `pptx-*` | Any value: any name that starts with `docx-` or `pptx-` is a property | `none` | no | ignored |

## Math

Applies to formulas and the elements around them, by inheritance.

| Property | Values | Initial | Inherited | At present |
| --- | --- | --- | --- | --- |
| `math-font` | A family with an OpenType MATH table, or a list of them | `"New Computer Modern Math"` | yes | yes |
| `math-display` | How inline formulas are set: `inline`, with small fractions and operators that keep the line low, or `display`, as large as in a display formula, in a line as tall as they need. In Word and PowerPoint the limits of a sum stand beside its sign, with a warning | `inline` | yes | yes |
| `math-weight` | How heavy formulas are: `auto` (bold in bold text), `regular` (light in bold text too, except a quantity, unit or number alone) or `bold`. Signs the maths font has no bold form of, such as `=`, stay as they are. | `auto` | yes | yes |
| `math-style` | How vectors are set (`math.vector { .. }`): `auto` (bold upright), `bold-upright`, `bold-italic`, `arrow` | `auto` | yes | yes |
| `decimal-marker` | `auto` (from the language), `point`, `comma` | `auto` | yes | yes |

## Component properties

A component can add a group of its own, named after its namespace, which a project uses once it declares the component in `folio.toml` (`multicol = {}` under `[components]`). A stylesheet writes a component's property without its namespace (`columns: 2`) where no built-in property and no other component's has that name. The exam component adds no properties: it styles its elements with the properties above.

## Multicol

The multicol component sets an element's content in columns. Its properties apply to any block, and a set opens on an element whose `columns` is a number: below the text before it, part of the way down a page if need be, and up to the element's end. The columns follow the direction of the set's language, the first on the left in English and on the right in Arabic or Hebrew. They are filled in order, each as tall as the page allows, and the set continues in the first column of the next page; where a set ends on a page, its columns there are balanced, as short as they can be while they hold the rest of it.

On a page with a baseline grid, balanced columns that would end one line apart are made level where possible: a line of space is added between two blocks that have a space between them, or one paragraph is set a line longer.

```
section.two-col { columns: 2; column-gap: 6mm; column-rule: 0.4pt #7a7a7a; }
```

With this rule, `#section(class: "two-col")[= Notes …]` sets the section of
`= Notes` in two columns, up to its closing bracket (see
[Markup](markup.md)).

| Property | Values | Initial | Inherited | At present |
| --- | --- | --- | --- | --- |
| `multicol.columns` | `auto` (no columns) or the number of columns, from 1 to 32 | `auto` | no | yes |
| `multicol.column-min-lines` | The fewest lines columns may have: a set whose balanced columns would all be shorter is set as one column across its width, as in `.callout { columns: 2; column-min-lines: 6; }`. A set with a `break-before: column` or a page break in it, or with an answer over ruled lines (`display: overlay`), keeps its columns | `1` | no | yes; in Word and PowerPoint the same sets are one column, and stay so when their text is made longer there |
| `multicol.column-gap` | The space between two columns: `normal` (1em) or a length | `normal` | no | yes |
| `multicol.column-rule` | A line in the middle of each gap between two columns that hold text, written as a border: `none`, or a width, a style (`solid`, `dashed`, `dotted`) and a colour, each optional | `none` | no | yes |
| `multicol.column-fill` | `balance` (the columns of a set's end as short as they can be, ending near each other) or `auto` (filled in order) | `balance` | no | yes |
| `multicol.column-span` | `none`, or `all` for a block that spans every column of its set, such as a heading: the columns above it are balanced, and the set goes on in columns below it | `none` | no | yes; a figure takes `placement: auto` and `float-area: page` instead, and `column-span` on one is warned of |
| `multicol.footnote-columns` | `page` (a set's footnotes at the foot of the page) or `per-column` (each at the foot of its column) | `page` | no | yes |
| `multicol.balance-weight` | A number: how much balancing prefers equal columns to fewer awkward breaks, as the cost of one line of difference between the columns, where a widow or an orphan costs 150; at `1` a column a line taller is preferred to an awkward break | `1` | no | yes |

## Plot

The plot component draws its plots with the properties of [Graphics](#graphics): a rule on a `series`, `point`, `errorbar` or `fit` styles what it draws. A series or fit with a `name` (`#series(.., name: "Measured")`) has an entry in the plot's legend, which a rule on `legend` styles, hides (`legend { display: none; }`) or places (`legend { legend-position: bottom-right; }`). It adds properties of its own: one its fits read, and two for its axes, whose ticks and minor ticks `tick-length` and `axis > minor-tick` style (see [Graphics](#graphics)).

`plot grid-paper { display: block; }` puts graph paper under a plot, with the levels its `grid-levels` lists. For a plot whose values fall on the paper's lines, write what a square of the coarsest level is worth along `x` and `y`: `#plot(x: (0, 50, "t", "s"), y: (0, 12, "V", "V"), square: (10, 4))`. The plot is then as large as its squares, with a tick at each.

```
fit { stroke: 0.8pt dashed; show-equation: true; }
plot { axis-style: box; axis-title-form: parentheses; }
```

| Property | Values | Initial | Inherited | At present |
| --- | --- | --- | --- | --- |
| `plot.show-equation` | `true` to set a fit's equation beside its curve, in the axes' quantities, each coefficient to the fit's `digits` significant figures | `false` | no | yes |
| `plot.axis-style` | Where a plot's axes stand: `left-bottom` (at the left and the foot), `box` (there, with the plot closed at its top and right) or `crossing` (through the origin where the ranges hold it) | `left-bottom` | no | yes |
| `plot.axis-title-form` | How an axis title joins its quantity and unit: `slash` (`v / m s⁻¹`) or `parentheses` (`v (m s⁻¹)`) | `slash` | no | yes |

## 3D drawings

The `draw3d` component draws its lines and solids with the properties of [Graphics](#graphics): a rule on a `vector`, `curve`, `face`, `cuboid`, `sphere`, `cylinder`, `cone`, `surface`, `spot` or `axes` styles what it draws, and `path.hidden` the dashed parts of hidden lines. `path.towards` and `path.away` style the signs of vectors seen end on, such as `draw3d path.towards, draw3d path.away { fill: #ffffff; }`, which hides what is behind them. It adds three properties of its own. See [Drawings in three dimensions](slides.md#drawings-in-three-dimensions).

```
cuboid { fill: #f0d9b5; shading: 0.6; }
curve { hidden-lines: dashed; }
```

| Property | Values | Initial | Inherited | At present |
| --- | --- | --- | --- | --- |
| `draw3d.hidden-lines` | Which hidden parts of lines are drawn, dashed: `auto` (the edges that a solid seen through hides of itself), `dashed` (all) or `none` | `auto` | yes | yes |
| `draw3d.end-on` | What a vector shows when you look along it: `sign`, a circle with a dot where it points at you and with a cross where it points away, or `none` | `none`, and `sign` on a `vector` | yes | yes |
| `draw3d.shading` | How much light shades a solid, from 0 to 1 | `0.4` | yes | yes |

## Citations

The citations component sets `#cite` and `#bibliography` (see [Markup](markup.md#citations)) in a style of the archive it bundles, which its one property names on `doc`.

```
doc { citation-style: "apa"; }
```

| Property | Values | Initial | Inherited | At present |
| --- | --- | --- | --- | --- |
| `citations.citation-style` | The name of a bundled citation style: `"ieee"`, `"apa"`, `"chicago-author-date"` … Read on `doc` | `"ieee"` | yes | yes |

## Units

The units component writes quantities and units (see [Markup](markup.md#quantities-and-units)). Its one property chooses how a unit's negative powers are written, so that one source can give papers in both forms.

```
@variant gcse { doc { unit-form: solidus; } }
```

| Property | Values | Initial | Inherited | At present |
| --- | --- | --- | --- | --- |
| `units.unit-form` | How a unit with negative powers is written: `power` (`m s⁻²`, `J kg⁻¹ K⁻¹`, `s⁻¹`) or `solidus` (`m/s²`, `J/(kg K)`, `1/s`), several factors after the slash in parentheses | `power` | yes | yes |
