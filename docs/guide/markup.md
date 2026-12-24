# Markup

Content files (`.fol`) say what things are: a heading, a list, an
equation, a question. Stylesheets (`.fsty`) say how they look. A short
document:

```fol
#doc(title: [Circular motion], subject: "Year 12 notes")

= Angular speed <sec:angular>

A body moving in a circle at constant speed is _accelerating_, because the
direction of its velocity changes. This is the *key idea* of the topic.
```

The examples on this page are the projects in
[`examples/markup`](examples/markup/): [`basics`](examples/markup/basics/),
[`maths`](examples/markup/maths/), [`figures`](examples/markup/figures/),
[`citations`](examples/markup/citations/),
[`scripting`](examples/markup/scripting/),
[`tables`](examples/markup/tables/) and
[`placement`](examples/markup/placement/). The markup follows
[Typst](https://typst.app)'s where Folio has no reason to differ. The full
rules are in [SPEC §4.2](../SPEC.md#42-content-markup).

## The document

`#doc(...)` at the top of the entry file gives the document's title and
subject. The title is set at the top of the first page, and both go into
the PDF's metadata. Everything after it is the document's body.

It also takes fields of your own that say what the document is, such as
`kind: "Worksheet"` or `course: "Physics"`, which [headers, footers and
templates](stylesheets.md) print.

## Paragraphs

Text separated by a blank line is a paragraph. A single line break inside a
paragraph is a space, so you can break lines wherever you like in the
source:

```fol
A blank line starts a new paragraph. Line breaks inside a paragraph are
spaces.
```

`#h(18pt)` leaves a gap of a set width in a line, such as between the
quantities a question gives. The spaces you type around it do not add to
it. A line may end at the gap, which then takes no room;
`breakable: false` keeps what stands on either side on one line:

```fol
Radius: 0.40 m #h(18pt) Mass: 0.15 kg #h(18pt) Period: 1.2 s

Name #h(6em, breakable: false) Class
```

In Word and PowerPoint the gap is one space, set as wide as you asked, so
one keystroke deletes it. In a justified line Word stretches or shrinks
it with the line's other spaces; with `breakable: false` it does not.

`//` starts a comment, which runs to the end of the line and reaches no
output; `/* … */` comments out several lines.

```fol
// A comment: Folio leaves it out of every output.
```

## Headings

A line that starts with `=` is a heading. `==` is a heading one level
down, and `===` one more:

```fol
= Angular speed <sec:angular>
…
== What to remember
```

A heading holds everything after it up to the next heading of the same
level or higher, so headings make sections. To give a section a class,
such as one a stylesheet sets in columns, write it as a call:

```fol
#section(class: "two-col")[
  = Notes
  …
]
```

It is the section of the heading it starts with, at that heading's
level, and it ends at its closing bracket, not at the next heading.
Deeper headings inside it make sections inside it as usual; a heading of
its level or higher inside it is warned of. Without a heading at its
start, it is a section one level below the one around it. A label after
its closing bracket names its heading, so a reference to it prints the
heading's number. Headings are not numbered
unless a stylesheet numbers them; the examples here do so with
`heading { numbering: "1."; }`, which numbers them *1.*, *1.1.* and so on.

## Emphasis and strong text

`_text_` is emphasis and `*text*` is strong text. They say what the text
is; the stylesheet decides the look, which is italic and bold by default.

## Lists

```fol
- The speed is constant.
- The velocity is not.
  - Its direction is always along the tangent.

+ Measure the radius of the circle.
+ Time ten revolutions.
+ Divide by ten to find the period.

/ Period: the time for one revolution.
/ Frequency: the number of revolutions per second.
```

`-` starts a bullet item, `+` a numbered item and `/ term:` a term with its
description. Indent an item by two spaces to put it inside the item above.
Numbered items count from 1 in each list.

For questions with marks and answers, use the
[exam component](exam.md) rather than a numbered list.

## Raw text and code

Text in backticks is set as written, in a monospaced font: `` `main.fol` ``.
Three backticks start a block of code, with an optional language name:

````fol
```python
period = 12.0 / 10
print(period)
```
````

## Labels and references

A label names an element so that the text can refer to it. Write it in
angle brackets after the element: at the end of a heading's line, after a
figure or after an equation's line. `@name` refers to it:

```fol
The resultant force points to the centre of the circle, as
@sec:angular explains.#footnote[A force towards the centre is called
_centripetal_.] @sec:force[Part] gives the formula in words, and
@sec:angular[] is the number alone.
```

This prints *as Section 1 explains*, *Part 2 gives …* and *1 is the number
alone*: `@name` gives the element's word and number, `@name[Word]` puts
your word in place of Folio's, and `@name[]` gives the number alone. The
words come from the document's language (*Section*, *Figure*, *Equation*,
*Question*; in Polish *rozdz.*, *rys.*, *wzór*, *zad.*).

A label is letters, digits, `-`, `_` and `:`, such as `fig:ramp` or
`q-3`. A reference to a label that no element has is a warning, and prints
*??*.

`#ref(<sec:angular>, form: "page")` prints the page the element starts on,
such as *page 2*. In slides it prints the slide instead, such as *slide 3*;
an element on no slide, such as a formula sheet after the slides, is
referred to as `@label` would refer to it.

## Links

An address written in the text, starting with `http://` or `https://`,
is a link: `https://phet.colorado.edu` prints the address, and in the PDF
a click on it opens the page. To show other words, give the address to
`#link`: `#link("https://phet.colorado.edu")[the PhET simulations]` prints
*the PhET simulations*, which open the address. The PDF tags each link for
screen readers, which read its text.

A link opens a web page (`https://…` or `http://…`) or writes an email
(`mailto:office@example.org`). Any other address, such as a file on your
computer (`file:…`), or one without its `https://`, is an error: a PDF
handed to students should open nothing else.

The text of a link is set as any other text is, so emphasis, strong text,
maths, images and references inside it show as they do elsewhere:
`#link("https://phet.colorado.edu")[the *PhET* simulations]` is one link
over all three words. Style links as a whole in a stylesheet:
`link { color: $accent; }`.

## Footnotes

`#footnote[...]` straight after a word sets a numbered note at the foot of
the page, as in the example above. Notes are numbered through the
document. A note too long for its page continues on the next one.

`#sidenote[...]` is a margin note, without a number: it stands in the
margin column (`margin-column`, see the [property reference](properties.md))
beside the line it is anchored on. A page without a margin column cannot set
it, and the build stops with an error at the note.
`#marginfigure[...][caption]` is a figure set there in the same way,
numbered with the figures and referred to as one. The top of its picture is
level with the line it is written in. `align-point` in a stylesheet chooses which point of a note is level with the line:
`marginfigure { align-point: baseline(caption); }` lines figures up by their
captions.

A project can declare notes of its own, such as hints:

```
#element hint() {
  kind: note
  body: inline
}
```

`#hint[...]` then stands in the margin column as a sidenote does, and your
stylesheet gives it its look (`hint { .. }`). Like a sidenote, it needs a
page with a margin column, unless the stylesheet sets it in the text with
`hint { placement: here; }`.

## Maths

Maths goes between dollar signs. With no spaces inside the dollar signs it
sits in the line; with a space after the first and before the last it is a
display, on a line of its own:

```fol
Inline maths sits in a line of text: a body with speed $u$ and acceleration
$a$ reaches $v = u + a t$ after a time $t$.

Display maths has spaces inside the dollar signs:

$ s = u t + 1/2 a t^2 $
```

Display formulas written one after another stand as far apart as paragraphs
do. To set them further apart, give them a space in a stylesheet:
`math { space-before: 1em; }`.

Single letters are variables, set in italics. Write a product with spaces:
`a t` is *a* times *t*, while `at` is an error, since no name `at` exists.
Text in quotes is set upright: `$v_"max"$`. A number with its unit is a
quantity: `$qty(12, "m s^-1")$`.

- `^` and `_` make superscripts and subscripts: `t^2`, `x_1`. Brackets
  group a longer script, and are not printed: `x^(a + b)`. A sign belongs
  to the script after it: `10^-3`.
- `/` makes a fraction: `1/2 a t^2`, `(m v - m u) / t`.
- Names give Greek letters, operators and functions: `lambda`, `theta`,
  `sin`, `sqrt(l / g)`, `sum_(i=1)^n`, `integral_0^T`, `abs(x)`, `vec(F)`.

```fol
Greek letters, roots, vectors and operators have names: $lambda$,
$sqrt(l / g)$, $vec(F) = m vec(a)$, $sum_(i=1)^n m_i$ and $sin theta$.
```

Vectors are bold and upright by default.

### Several lines

In a display, `\` ends a line and `&` marks the point where the lines line
up. A label at the end of a line numbers that line and lets the text refer
to it:

```fol
$ v &= u + a t <eq:v> \
  s &= u t + 1/2 a t^2 <eq:s> \
  v^2 &= u^2 + 2 a s <eq:v2> $

@eq:v2 follows from @eq:v and @eq:s.
```

Equations are numbered only if a stylesheet numbers them, as the example
does with `math { numbering: "(1)"; }`. When some lines of a display have
labels, only those lines are numbered.

### LaTeX

A formula that starts with `$:tex` is read as LaTeX, so a formula copied
from elsewhere can be pasted as it is:

```fol
$:tex \frac{1}{2} m v^2 = m g h $
```

It covers the common commands of LaTeX and amsmath: fractions, roots,
scripts, matrices, `align`, `cases`, delimiters, accents, operators and
`\text`. An unknown command is an error that suggests the nearest known
one. `\displaystyle` at the start of an inline formula sets it as large as
a display; the property `math-display: display` does so from a stylesheet,
for LaTeX and Folio formulas alike. A formula in bold text is bold; to keep
symbols light in headings, write `heading math { math-weight: regular; }`,
which leaves quantities as bold as their text. The full rules are in [SPEC §8.1](../SPEC.md#81-input).

## Quantities and units

`qty(value, "unit")` writes a quantity: the number and its unit, upright,
with the right spaces between them. `unit` writes a unit alone and `num` a
number alone. In text, write them with `#`; in maths, without:

Quantities are the `units` component, which a project that writes them
declares in `folio.toml` (`num` needs nothing):

```toml
[components]
units = {}
```

```fol
The acceleration of free fall is #qty(9.81, "m s^-2"). Light travels at
#qty(3.00e8, "m s^-1"). A length of #qty(2.31, "m", pm: 0.02) has an
uncertainty, and #qty(14.679, "s", digits: 3) is rounded to three
significant figures. The unit of momentum is #unit("kg m s^-1"), and
Avogadro's number is #num(6.02e23).
```

This prints *9.81 m s⁻²*, *3.00 × 10⁸ m s⁻¹*, *(2.31 ± 0.02) m*, *14.7 s*,
*kg m s⁻¹* and *6.02 × 10²³*.

Negative powers are written as powers. To write them after a solidus, as
GCSE papers do (*9.81 m/s²*, *J/(kg K)*), set `unit-form: solidus` in a
stylesheet, for the whole document or one variant:
`@variant gcse { doc { unit-form: solidus; } }`. A unit with only
negative powers has 1 above the line: *0.5 1/s*.

- A unit is symbols separated by spaces, each with an optional power:
  `"kg m^2 s^-1"`. `ohm`, `deg`, `degC` and `micro` name symbols that are
  hard to type, and a prefix may stand before `ohm`: `kohm` is kΩ.
- A number keeps the digits you wrote: `3.00e8` keeps its zeros.
  `digits: 3` rounds to three significant figures. `pm:` gives an
  uncertainty.
- Numbers follow the document's language: a decimal point in English, a
  comma in Polish. Long numbers are grouped in threes: *15 000*. A number
  a script shows is written the same way: in Polish `#(0.1 + 0.2)` is
  *0,3* and `#(-3)` is *−3*.

```fol
In an equation: $V = qty(2.0, "mA") times qty(4.7, "kohm") = qty(9.4, "V")$.
```

## Images and figures

`#image("path")` places a picture: SVG, PNG, JPEG, WebP, GIF or PDF. Give
every image a description in `alt:` for readers who cannot see it, and a
`width` as a percentage of the line or as a length. `#figure[...][...]`
holds an image and its caption:

```fol
@fig:ramp shows the forces on a block resting on a rough ramp.

#figure[#image("assets/ramp.svg", alt: "A block on a ramp, with its weight straight down, the normal force at right angles to the ramp and friction up the slope", width: 60%)][The forces on the block.] <fig:ramp>
```

The caption starts with the figure's word and number (*Figure 1: The forces
on the block.*) when a stylesheet numbers figures, as the example does
with `figure { numbering: "1"; }`. An image in a line of text, without a
figure, is set in the line:

```fol
#image("assets/arrow.svg", alt: "an arrow pointing right", width: 12pt)
```

A picture you have not made yet does not stop you: name its file, and every
output shows a dashed box of its `width` with its `alt` text, and a warning,
until the file is there. In Word and PowerPoint the box is a text box you
can edit or replace with a picture.
With `--ci` or `--strict` a missing picture is an error, so a finished
paper never has such a box. A stylesheet can restyle it, or give it the
shape most of your pictures have:

```fsty
image > placeholder { aspect-ratio: 4 / 3; background: #f4f4f4; }
```

`#icon("path")` sets a small picture beside words, as tall as their font
and standing on the line. An SVG icon that paints in `currentColor`, as
most icon sets do, is drawn in the colour of the text around it, so one
file serves a grey line, a blue heading and a white tag:

```fol
#icon("assets/clock.svg", alt: "Time") Allow ten minutes for this task.
```

An `#image` of such a drawing takes its text's colour too. `height` sets
the height of any image whose `width` does not size it, keeping its shape
(`icon { height: 1.2em; }`).

A picture can name its own middle. A lens drawing whose rays reach further
to the right is centred by the lens with `center`, a point in the drawing's
coordinates, and an image takes shares of its width and height from its top
left corner:

```
#draw(unit: 1mm, alt: "A lens", center: (0, 0))[
  #path((-15, 0), (45, 0))
  #shape(ellipse((0, 0), 3, 12))
]

#image("assets/ramp.svg", alt: "A block on a ramp", center: (35%, 50%))
```

`baseline` says which height of a picture stands on the line of the text:
`baseline: 0` in a drawing, `baseline: 80%` from the top of an image. In a
stylesheet, `image { align-point: center; }` sets images level with the
middle of the small letters instead, and `align-point: top` with the top of
the capitals. A picture alone on its line keeps its own `baseline`. Word files
take these points too, as the picture's position in its line and an indent on
one side of its paragraph.

A figure stays where it is written, beside the question or the paragraph it
belongs to. One that does not fit on what is left of the page starts the
next page. In long notes you may prefer figures that float: with
`placement: auto`, a figure that does not fit moves to the top or foot of a
page, and the text after it fills the space it would have left empty. A
reader finds it by its number. `top` and `bottom` always send a figure to
the top or foot of a page, and `page` to a page of figures alone:

```fsty
figure.wide { placement: page; }
```

`placement` works on your own blocks and margin notes too, so one source can
set an equipment list in the margin of your notes and in the text of a
worksheet. The stylesheet of the notes:

```fsty
/* Notes, on a page with a margin column. */
page { margin-outer: 60mm; margin-column: outer, width 45mm; }

equipment { placement: margin; }
```

and that of the worksheet:

```fsty
/* A worksheet, with everything in the text. */
equipment, hint { placement: here; }
```

See [the property reference](properties.md#placement) for the limits on how
much of a page floats take.

## Citations

Citations are the `citations` component, which a project that cites
declares in `folio.toml`:

```toml
[components]
citations = {}
```

`#cite(<key>)` cites an entry of a BibTeX (`.bib`) or CSL-JSON file, and
`#bibliography("file")` prints the list of the works cited:

```fol
Newton set out his laws of motion in the _Principia_ #cite(<newton1687>).
…
#bibliography("refs.bib")
```

The style is IEEE by default. A stylesheet chooses another with the
`citation-style` property of `doc`; the example uses APA:

```fsty
doc { font: "Source Serif 4", "STIX Two Math"; font-size: 11pt; citation-style: "apa"; }
```

`@newton1687` is a reference to a label, not a citation: always write
`#cite(<...>)`. At present citations and the bibliography are plain text, with
no italics. A script reads a file's entries with
`read("refs.bib", format: "bib")` (`format: "csl-json"` for a CSL-JSON
file): an array of dictionaries with each entry's `key`, `type`, `title`,
`authors` and `year`.

## Scripting

`#` also starts code. `#let` names a value or a function, `#if` chooses
content and `#for` repeats it:

```fol
#let g = 9.81
#let period(l) = 2 * calc.pi * calc.sqrt(l / g)

A pendulum #qty(0.50, "m") long has a period of
#qty(calc.round(period(0.50), digits: 2), "s").

#if g > 9 [
  On Earth, $g$ is about #qty(g, "m s^-2").
] else [
  This is not the Earth.
]
```

A call runs to the end of its arguments and the `[..]` written straight
after them, on the same line: `#question(marks: 2)[..]`, not
`#question (marks: 2)[..]` or a `[` on the next line, which Folio warns
about. A `;` after a call is text, so `#qty(0.90, "s");` keeps its
semicolon. A hash sign that starts no code is written `\#`: `Question
\#1`. Folio warns about `#1`, which would show the number without its
hash sign.

In maths, a single letter is always a variable: `$g$` above is the
letter *g*, not 9.81. A longer name bound with `#let` is its value:

```fol
#let length = 1.20
The string is $L = length$ m long.
```

This prints *L = 1.2 m*: a number a script computes or binds is written in
its shortest form. To keep the digits as written, use `qty` with a string,
such as `#qty("1.20", "m")`.

Data files drive content: `csv`, `json`, `toml`, `yaml` and `bib` read a
file of the project. Here each row of a CSV file becomes a list item:

```fol
#let rows = csv("results.csv")
#for row in rows.slice(1) [
  - A length of #qty(row.at(0), "m") gave a period of #qty(row.at(1), "s").
]
```

A loop or a condition can make the rows of a table. Written directly in a
grid's body, the rows in its body are the table's rows, one for each time
round the loop:

```fol
#let rows = csv("results.csv").slice(1)
#grid(column-tracks: 2)[
  | Length / m | Period / s |
  |---|---|
  #for row in rows [
    | #row.at(0) | #row.at(1) |
  ]
]
```

The header row and its `|---|` line come before the loop. `#in-variant`
in a grid's body gives a row to one variant only, such as a row that only
the mark scheme shows:

```fol
#grid(column-tracks: (auto, 1fr, auto))[
  | Question | Answer | Marks |
  |---|---|---|
  | 1(a) | Measure the length. | 1 |
  #in-variant("markscheme")[
    | 1(b) | Time ten swings and divide by ten. | 2 |
  ]
]
```

The question paper leaves the row out, and the rows below it move up
without a gap. `#cell`s work there as rows do, and `#except-variant` gives
a row to every variant but one. [SPEC §7.4](../SPEC.md#74-tables) has the
details.

The first lines of a row's cells stand on one baseline, so a number, a
formula or a tall fraction lines up with the text beside it.

Scripts cannot read the clock, the network or files outside the project,
so a project builds the same way on every computer. The date scripts see
as `today` comes from `project.today` in `folio.toml` or from `--today` on
the command line:

```toml
today = 2026-11-24
```

Shown in text, a date is written out in the language of the text around
it (`lang` in `folio.toml`, or a `lang` a stylesheet or `#styled` sets),
and `display` writes it in another form, in the document's language:

```fol
Written up on #today. Hand in by #today.display("numeric").
```

This prints *Written up on 24 November 2026. Hand in by 24/11/2026.*; with
`lang = "pl"` it prints *24 listopada 2026* and *24.11.2026*.
`display("iso")` gives *2026-11-24*, and a pattern gives any other form:
`[day]`, `[dd]` (with a leading zero), `[month]`, `[m]`, `[mm]` and `[year]`
are replaced, so `#today.display("[month] [year]")` prints *November
2026*. In Polish `[month]` is the month as it stands in a date
(*listopada*) and `[month-alone]` as it stands on its own (*listopad*).
[SPEC §4.4](../SPEC.md#44-scripting-and-data) has the details.
