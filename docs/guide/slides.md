# Slides

Folio writes a lesson's slides from the same kind of source as a paper.
Each slide is a `#slide[...]`, a stylesheet says how they look, and the
steps inside a slide are written where the content is:

```fol
#slide[
  == The moment of a force

  The moment of a force is the force times the perpendicular distance from the pivot to its line of action.

  #uncover("2-")[It is measured in newton metres, N m.]

  #only("3")[A longer spanner gives a larger moment for the same force.]

  #alert("3")[The distance is measured to the line of action.]
]
```

This is one slide with three steps. A build writes it as three pages of a
PDF, one for each step, and in a PowerPoint deck as slides that look like
one slide with three steps (see [PDF and PowerPoint](#pdf-and-powerpoint)). The same
source can also give a handout, with each slide once and space for the
answers.

The examples on this page are in [`examples/slides`](examples/slides/):
[`lesson`](examples/slides/lesson/) (a lesson deck, its sections and notes, and its handout) and
[`explore`](examples/slides/explore/) (countdowns, a slider and a graph
it redraws). The full rules are in [SPEC §10](../SPEC.md#10-animation-and-steps)
and [SPEC §11.3](../SPEC.md#113-pptx).

## A project for slides

`folio new slides` makes a short lesson deck that builds at once:

```sh
folio new slides lesson
folio build --root lesson
```

It writes the slides, `out/main-slides.pdf` and `out/main-slides.pptx`,
and a handout for the class, `out/main-handout.pdf` and
`out/main-handout.docx`. A variant for slides lists the targets it is
written to:

```toml
[variants.slides]
targets = ["pdf", "pptx"]
```

The handout is a second variant with a stylesheet of its own (see
[The handout](#the-handout)), in a numbering group so that both number
figures alike:

```toml
[variants.handout]
targets = ["pdf", "docx"]
styles = ["styles/handout.fsty"]

[numbering-groups.lesson]
variants = ["slides", "handout"]
shared-counters = ["figure"]
```

## Slides, sections and notes

A slide is a `#slide[...]`, and nothing else is. Whatever a `#slide`
holds is on that slide, and its heading is its title:

```fol
#slide[
  == Learning objectives

  - Define the moment of a force.
  - Calculate moments about a pivot.
  - Use the principle of moments.
]
```

The title slide is a `#slide` too. The `lesson` example gives it a class,
so that a rule can put it on a layout of its own (see
[Masters, layouts and roles](#masters-layouts-and-roles)):

```fol
#slide(class: "title")[
  = Moments

  Forces and turning, lesson 4
]
```

What stands outside the slides is on no slide, and the slides' pages and
PowerPoint leave it out. It is one of two things:

- A heading starts a *section* of the deck, which holds the slides after
  it up to the next heading of its level or a higher one.
- Every other block is *handout notes*, which only a handout shows (see
  [The handout](#the-handout)). Those after a slide are its notes; those
  after a section's heading, before its first slide, are the section's.
  If no variant of the project shows them, a warning says so.

```fol
= Turning forces

A force can make an object turn about a pivot as well as move.

#slide[
  == The moment of a force
…
]

This is the principle of moments: for a balanced object, the clockwise moments about any point equal the anticlockwise moments.
```

The sections group the slides: in PowerPoint they are the sections of
the slide sorter, named by their headings, which you can collapse, move
or hide together; in the PDF each is a bookmark that holds its slides';
and the presenter view of `folio present` lists the slides under them.
Slides before the first section are in a section without a name.

To give each section a slide that announces it, give its heading a
layout. The heading then becomes a slide of its own, titled by it, while
the text after it stays the section's handout notes:

```fsty
slide-layout "Section Header" {
  title: area(10%, 30%, 80%, 40%);
}

heading[level=1] {
  slide-layout: "Section Header";
}
```

A heading inside a `#slide` takes the rule too, and asks for its slide's
layout. A slide takes the first layout that it or what it holds asks
for, the `#slide` first, so the title slide's own rule wins over its
`= Moments`:

```fsty
slide.title {
  slide-layout: "Title Slide";
}
```

Speaker notes go in a `#speaker` inside the slide. They are on none of
the slide's pages. PowerPoint shows them on the slide's notes page, a
paragraph for each of their blocks, the presenter view of `folio present`
shows them beside the slide with their bold text, lists and formulas, and a
handout leaves them out, which the leak check makes sure of:

```fol
#slide[
  == A balanced beam
  …
  The beam balances when the moments on each side are equal.

  #uncover("2-")[Here 4 × 3 = 6 × 2, so it balances.]

  #speaker[Balance a metre rule on a pivot before showing the slide.]
]
```

A `#speaker` anywhere but in a `#slide` is an error.

Notes can move on while the slide stays as it is. Each `#speaker("+")` takes
a step of its own, the first of them the step the slide opens with, so each
press brings up the next:

```fol
#slide[
  == Falling balls

  A heavy and a light ball are dropped together. Which lands first?

  #speaker[Both balls are in the drawer.]

  #speaker("+")[Take a vote.]

  #speaker("+")[Ask someone from each side to explain.]

  #speaker("+")[Drop the balls.]
]
```

This slide has three steps that look the same. The presenter view shows
the notes of the whole slide, here the first, and those of the current step.
`#speaker("3")` and `#speaker("2-")` name their steps by number, as
`#uncover` does, which ties a note to something that appears then. A step
that the slide does not have yet is added. The PDF has a page for each step,
and PowerPoint a slide for each one that only changes the notes. Where a
PowerPoint slide shows several steps by clicks, the notes of one of them
start with its number, such as *Step 2:*.
The notes themselves always go in square brackets.
[This project](examples/slides/notes) holds the slide.

### A black screen

`#blackout` turns the screen black while you show or say something. With
steps, those steps of the slide are black:

```fol
#slide[
  == What you saw

  #blackout("1")

  #speaker("1")[Drop the balls again, and watch the floor.]

  #pause

  Both balls land together.
]
```

The slide opens black, and the next press shows it: `#pause` gives it that
step. A number is the
simplest way to say which step is black: after one `#pause`,
`#blackout("3")` goes black once what follows the pause has been seen. On its own in a slide, `#blackout` makes a stop
between two slides:

```fol
#slide[
  #blackout

  #speaker[Hand out the worksheets.]
]
```

The presenter view shows the notes and says that the screen is off. A
video on the slide waits, and goes on after it. The PDF has an empty black
page for a black step and PowerPoint a black slide, with its notes. A
handout leaves them out.


## Masters, layouts and roles

A slide master sets the slide size and the look of the title and body
text. A slide layout places the title, the body and pictures on a slide:

```fsty
slide-master "Lesson" {
  slide-size: 16:9;
  title {
    font: "Source Sans 3";
    font-size: 32pt;
    color: $accent;
  }
  body {
    font: "Source Serif 4";
    font-size: 22pt;
  }
}

slide-layout "Title and Content" {
  title: area(5%, 5%, 90%, 15%);
  body: area(5%, 22%, 90%, 70%);
}
```

`area(x, y, width, height)` is a box on the slide, as percentages of its
width and height. Text starts at its edges, in PowerPoint too, where the
placeholder is a little larger than the area because PowerPoint keeps a
margin inside every text box. The first layout defined is the one a slide takes when
nothing asks for another.

A `footer` in the master is at the foot of every slide, in the PDF, in a live
presentation and in PowerPoint:

```fsty
slide-master "Lesson" {
  …
  footer {
    content: field(doc.title) " · " slide-number();
  }
}
```

The text stands in the middle, on more lines where it is long, and the
slide's number at the right. The footer
prints text, `field(doc.title)` and other fields of the document or the slide,
`slide-number()`, `page-count()`, `section-number()` and `section-count()`.
Its size, colour and other text properties apply in the PDF and in a live
presentation; PowerPoint's footer keeps its own size. Leave the lowest tenth
of the slide free in your layouts, so that no text runs into it.

A package can define masters and layouts in its stylesheets, so that every
deck of a school shares them: a project that declares the package uses them
by name, as its own. To change one, define a master or a layout of the same
name in a stylesheet of the project. It replaces the package's whole, so
write all of it. A master of your own under another name becomes the deck's,
and your first layout the one slides take when nothing asks for another.

The `lesson` example also has a layout for its title slide, one for its
section headers and one with room for a picture:

```fsty
slide-layout "Title Slide" {
  title: area(10%, 25%, 80%, 25%);
  body: area(10%, 55%, 80%, 20%);
}

slide-layout "Picture with Caption" {
  title: area(5%, 5%, 90%, 15%);
  body: area(5%, 25%, 40%, 65%);
  picture: area(50%, 25%, 45%, 65%);
}
```

A layout with a `picture` area sets the title, the text and the picture each
in its own area. A picture too tall for the area is made smaller, so that it
fits with its caption. Folio warns of anything else that does not fit, such
as a drawing with a fixed size. On a layout without a `picture` area, a
picture stands below the text before it.

Content starts at the top of its slide. To centre it between the title and
the foot of the layout's `body` area on every slide, write
`align-content: center;` in the `body` of the slide master. A rule on a class
of slides changes those: `slide.notes { align-content: start; }`.
`end` puts the content at the foot. A slide with steps keeps its content
still: every step stands where the last one does. In PowerPoint, text alone
on its slide takes PowerPoint's own setting and stays centred as you edit it;
text beside a table or a picture stands where Folio puts it.

A layout may have more areas, under names of your own. `slide-area` puts an
element in one of them. The `lesson` example sets the time a task takes in
the corner beside its title:

```fsty
slide-layout "Timed Task" {
  title: area(5%, 5%, 65%, 15%);
  body: area(5%, 22%, 90%, 70%);
  clock: area(75%, 5%, 20%, 15%);
  clock {
    align-content: center;
  }
}

slide.task {
  slide-layout: "Timed Task";
}

figure.clock {
  slide-area: clock;
}
```

- Only a block at the top of the slide goes to an area. What `#only`,
  `#uncover` or `#alert` holds there may name one too.
- On such a layout each block stands in its own area: the title in `title`,
  a picture in `picture` and the rest in `body`. One area never pushes
  another down.
- The rule of an area, `clock { align-content: center; }`, says where its
  content stands in it. Without one, the slide's `align-content` applies to
  every area but the title's.
- `align-areas: center;` in the layout itself places areas side by side as
  one row (below).
- A section with a background, padding or columns goes into an area as one
  block. `columns` on the slide itself sets the text of `body` in columns.
- Folio warns of a name the layout has no area of, and of content taller
  than its area.
- In PowerPoint each area is a placeholder of the layout under its name. Its
  text goes in it, and tables and drawings stand where Folio puts them. On a
  `pptx-template`, name the template's placeholders after your areas in
  PowerPoint's selection pane; an area without one is a text box, which
  `--report export` lists.

Centred one by one, two columns of different heights start at different
heights. `align-areas` places the areas whose tops are the same as one row:
the tallest is centred and the others start where it starts.

```fsty
slide-layout "Two Columns" {
  title: area(5%, 5%, 90%, 15%);
  body: area(5%, 25%, 55%, 65%);
  aside: area(65%, 25%, 30%, 65%);
  align-areas: center;
}
```

`start` and `end` work the same way, and win over the slide's
`align-content` for the areas of the row. The title is never part of a row,
and an area with a rule of its own stands by that rule.

`slide-role` says what an element is on its slide:

- `title`: the slide's title, set as the master's `title`;
- `picture`: a picture, placed in the layout's `picture` area;
- `notes`: speaker notes, as a `#speaker` always is, which suits an
  element you want on the notes page as well as somewhere else, such as a
  margin note;
- `auto`, the default: body text.

The `lesson` example makes headings the titles and figures of the class
`picture` pictures, on the layout with room for one:

```fsty
doc > title {
  slide-role: title;
  font: "Source Sans 3";
  font-size: 40pt;
  color: $accent;
}

heading {
  slide-role: title;
}

slide {
  transition: fade 300ms;
}

figure.picture {
  slide-role: picture;
  slide-layout: "Picture with Caption";
}
```

## Steps

A slide shows its content step by step. Four controls say when something
appears:

| Control | What it does |
| --- | --- |
| `#pause` | What follows it on the slide appears on the next step |
| `#uncover("2-")[...]` | Shown from step 2; before that its space is kept, empty |
| `#only("3")[...]` | Shown on step 3 only; on other steps it takes no space |
| `#alert("3")[...]` | Always shown, and emphasised on step 3 |

A step is a number (`"3"`), a range (`"2-4"`), an open range (`"2-"`,
`"-3"`) or a list of them (`"1,3-4"`). `#pause` can stand in a paragraph or at the end of a
list item:

```fol
A door handle is far from the hinge. Why? #pause
```

Stylesheets add steps too:

- `reveal: true` on a list shows its items one per step:

  ```fsty
  list {
    reveal: true;
  }
  ```

  A rule in the content, `#rule list { reveal: true; }`, does it only for
  the lists inside the element that holds the rule, such as a
  `#slide[...]`.
- `step: next` makes an element appear on the step after the last one its
  slide has named. Worked answers appear one after another:

  ```fsty
  figure.answer {
    step: next;
  }
  ```

  ```fol
  #figure(class: "answer")[The clockwise moment must be 4 × 3 = 12 N m.]

  #figure(class: "answer")[So the 6 N weight hangs 12 ÷ 6 = 2 m to the right.]
  ```
- `:step(..)` styles an element on some steps only. The forces in the
  beam drawing turn red from step 2:

  ```fsty
  arrow.force:step(2-) {
    stroke-color: $warm;
  }
  ```

  A `:step` rule cannot add steps: the slide needs a control that reaches
  step 2, here `#uncover("2-")`.

`emphasis-effect` sets how `#alert` emphasises. `color(..)` and `bold`
show in the PDF and in PowerPoint; `grow` and `pulse` are motion, which
only PowerPoint plays, in a file that looks like the PDF
(`office = "match-pdf"`):

```fsty
alert {
  emphasis-effect: color($warm);
}
```

`transition` names how a slide comes in: `appear`, `fade`, `wipe`,
`fly-in` or `zoom`, optionally with a side and a duration, such as
`fade 300ms` or `wipe(from-left) 400ms`. A transition that names no duration
takes the `duration` of the `#slide`. The PDF plays it
on the slide's first page, in a viewer that shows page transitions.
`entrance` and `exit` name effects for an element in the same way:
how what a step brings into view comes in, and how what it takes away
goes. PowerPoint plays them where a step only shows or hides whole
paragraphs, pictures or shapes (see [PDF and PowerPoint](#pdf-and-powerpoint)),
so `entrance: fade 250ms` on `uncover` fades in what each `#uncover`
reveals.

## PDF and PowerPoint

PowerPoint files are written in one of two ways, which `office` in
`folio.toml` chooses (see [Word and PowerPoint](getting-started.md#word-and-powerpoint)).
Unless it says otherwise, the deck is easy to edit: text, pictures and
tables stand in the placeholders of a layout, display formulas are lines of
the text, and boxes are single shapes. Plain text is the first level of the
slide master's body text and bullets the second, so Tab turns a line into a
bullet. Clicks bring content in, take it away, or change its colour or make
it bold; anything else a step does starts a slide of its own. Text that does
not fit shrinks to 80% at most before the slide is split. A table beside a
picture keeps its words whole, in smaller text where it has to, and lists
have the bullets of your stylesheet. The rest of this
section describes files that look like the PDF, which `office = "match-pdf"`
asks for.

Each step of a slide is a page of the PDF. In the PowerPoint deck, steps
that only bring whole paragraphs, pictures and shapes into view, take
them away or emphasise them, are one slide with a click for each step,
playing each element's `entrance` and `exit`, an `#alert` on a whole
paragraph as its `emphasis-effect`, and a `:step` rule that restyles a
drawing, a table or a picture outside the layout's picture placeholders
as a fade from one copy of it to another; other steps are slides of their
own:

- **PDF.** Each page shows the slide as it stands at that step. The pages
  of a slide's steps are numbered 4a, 4b, 4c. The PDF is tagged, and meets
  PDF/UA-1 when the document has a title. A slide whose text does not fit
  goes on to a second page, with a `page-overflow` warning.
- **PowerPoint.** The deck has the master and its layouts, with titles
  and body text in their placeholders, so a change to the master in
  PowerPoint restyles every slide. The master and its layouts hold the look
  most of your titles have, whichever rule gives it, so a slide you add in
  PowerPoint gets a title like the others. Lists become PowerPoint bullets and
  numbers, tables PowerPoint tables, and speaker notes go on the notes
  pages. Drawings, plots and display formulas are pictures, placed where
  Folio's layout of the slide puts them. A step that moves text, as
  `#only` content moves what follows it, shows only part of a paragraph,
  as text after a `#pause` in it does, restyles text in the title or the
  body, as a `:step` rule or an `#alert` on part of a paragraph does, or
  makes a formula bold with its paragraph, as PowerPoint's effect bolds text
  alone, or ends a `bold` or `grow` alert, which PowerPoint cannot undo,
  starts a slide of its own, which looks like the same slide animated.
  PowerPoint numbers every slide in turn, so those steps are slides 4, 5, 6
  there.

In an easy-to-edit file, the default, a grid is a PowerPoint table when it
has rows: it is written with `|`, takes its rows from data, or has
`header-rows`. A grid of `#cell`s or other blocks only lays the slide out, and
is no table: its cells are text, boxes and pictures side by side, and a cell
with a background or a border all around is a shape that holds its text.

A table that your stylesheet leaves plain has thin lines there, as in the PDF,
from PowerPoint's table style *Light Style 1*; under *Table Design* you can choose another.
One with fills or lines of its own takes PowerPoint's default style. A box with
a border on one side, such as `border-left: 4pt solid #1f5fa8`, is a group of
the box and a bar, a shape of its own. The bar does not grow when you add lines
to the box, so stretch it by hand.

In a file that matches the PDF, a grid whose cells hold only text becomes a
PowerPoint table, in PowerPoint's table style. A grid that lays a slide out, with a picture, a
drawing, a display formula, another grid or a box of a template in a cell,
becomes shapes instead: a text box for each cell, with its background, borders and
rounded corners, where the PDF slide has it. `pptx-grid` on a grid
chooses:

- `auto`, the default, decides as above;
- `shapes` writes a grid of text as shapes too, so that it keeps its own
  look and its cells can come in one by one. In an easy-to-edit file too,
  what a cell holds then stands where the PDF slide has it in the cell;
- `table` keeps a table, and leaves out what a table cannot hold, with a
  warning.

`folio build --report export` lists the grids written as shapes.

The boxes a template draws, such as a title on a coloured `box(..)` or a
`piece(..)` in a slide's footer, are shapes behind their text.

Text too long for a slide's body is fitted in PowerPoint by
`slide-overflow`. It is read on the `#slide`, and both
it and `slide-fit-margin` are inherited, so a rule on `doc` sets them for
the deck:

- `auto`, the default, shrinks the text, and splits the slide where even
  half the font size does not fit;
- `shrink` shrinks it, with a warning below 70%;
- `split` splits the slide between blocks into slides that each fit;
- `error` reports an error at the slide.

On a slide with steps, each of the slides it is split into comes with the
first step that shows something on it, and again only for a step that changes
it.

Folio estimates PowerPoint's line breaking, so `slide-fit-margin` (5% by
default) keeps a share of the body free.

### Questions from a paper

A paper written with the [exam component](exam.md) needs no `#slide`:
its PowerPoint build is a deck with a slide for each question, its
answers coming in one per step, from the paper's own source. A component
can declare an element of its own a slide like this, and so can a
project, with `slide: true` in an `#element` declaration. Such slides
are made in PowerPoint and live builds, and in PDF where `doc` sets
`presentation: deck`; a PDF of the paper is otherwise the paper. A
question inside a `#slide` is part of that slide.

### A school's own template

`pptx-template` on a slide master writes the deck on a PowerPoint
template (`.potx`) instead of on Folio's own master:

`slide-master "Lesson" { pptx-template: "school.potx"; }` writes the
slides on `school.potx`, beside the stylesheet. The template's master, theme, slide size and layouts are copied as they
are. A slide takes the template's layout of the name its `slide-layout`
gives. The path must stay inside the project. The PDF of the same build
does not change. The master's own `title`, `body` and `footer` are left
out of the PowerPoint file, with a warning, since the template's styles
apply. A template that links to a picture, a sound or a file elsewhere is
refused, since every deck would fetch it: put the picture into the
template instead. Links to web pages and email addresses are fine.
The full rules are in [SPEC §11.3](../SPEC.md#113-pptx).

## The handout

A variant whose stylesheet sets `presentation: handout` on `doc` makes a
handout instead of slides: a document of pages for the class to keep.

```fsty
doc {
  presentation: handout;
}

figure.answer {
  display: space;
  rule-lines: 2;
}
```

- Each slide is a picture of its last step, framed by a thin grey line,
  at the top of a page.
- The handout notes follow it, as the document's own text. The
  document's title, the text before the first slide and each section's
  heading and opening text stand where they are written.
- The speaker notes are left out, and the leak check fails a handout that
  shows them.
- `display: space` keeps the answers' space as ruled lines, as an
  exam's answer space does (see [Variants](variants.md)), and the leak
  check keeps the answers out of the handout.

A handout is written to PDF and Word. In Word each slide is a picture
and the notes are paragraphs in Word's styles, which you can edit.

The picture is as wide as the text by default. `width` on `slide` sets
it smaller, and `break-before` whether each slide starts a page, so
`slide { width: 60%; break-before: auto; }` sets several slides to a
page. `#only` content that the last step no longer shows is left out of
the picture unless it has `handout: keep`.

`animation: flatten` on `doc`, in a variant that is not a handout, is
for printing the slides themselves: each slide once, at its last step,
at the slide's size, with nothing between the slides.

## Timers and controls

The `inputs` component comes with Folio and gives sliders, buttons and
other controls. Folio has no countdown of its own: a package holds one. The
`explore` example keeps such a package in its folder `clock`, which you
can copy into your project. Declare both in `folio.toml`:

```toml
[components]
inputs = {}
plot = {}
"@school/clock" = { path = "clock" }
units = {}
```

The graph below needs `plot` too, and its quantities `units`. After you add
or change a package, run `folio components update`, which writes it to
`folio.lock`.

A countdown starts on a step, on a button, on a click, or by hand:

```fol
#countdown(3min, start: on-step(1), warn-at: 30s, class: "starter")

#speaker[Start the countdown when the groups have their springs.]
```

```fol
#button("done", label: [I have answered]) <done>

#countdown(1min, start: on(<done>), pausable: false)
```

Sliders, steppers, toggles, choices and buttons are inputs. An input
stands on a slide written with `#slide[...]`:

```fol
#choice("law", label: [The extension is proportional to], options: ("the force", "the length", "the mass of the spring"))
```

These elements run in a live presentation. A PDF or a PowerPoint deck
shows each one's *fallback* in its place: a countdown its time (`03:00`),
a slider its label and value, a choice its label and first option. `fallback` on
the element sets another:

```fsty
countdown.starter {
  fallback: text("3 minutes");
}
```

`fallback` takes `auto` (the component's), `caption` (the label and the
value), `none`, or text.

### Elements of your own that change

A package can hold elements that change during a presentation: a countdown,
a timer with a ring, a score, a traffic light. You write three functions, and Folio
keeps the state, runs the clock and shows the drawing. This score goes up
by one at each click.

In `folio-package.toml`, name the states the element can be in and the
functions:

```toml
[dynamic.score]
states = ["counting", "won"]
init = "score-init"
on = "score-on"
draw = "score-draw"
alt = "score-alt"
```

In the package's `lib.fol`, declare the element and write them:

```fol
#element score(target: int = 5) { kind: block }

#let score-init(it) = (state: "counting", points: 0)

#let score-on(it, now, event) = if event.kind == "click" {
  let points = now.points + 1
  (state: if points >= it.target { "won" } else { "counting" }, points: points)
} else {
  now
}

#let score-draw(it, now) = {
  shape(circle((0, 0), 18))
  label((0, 0))[#now.points]
}

#let score-alt(it, now) = "A score, out of " + str(it.target)
```

- `score-init` gives the state at the start: a dictionary with the name of
  the state in `state`, and any numbers, texts or times you want to keep.
- `score-on` gets the element's fields, the state now and what happened,
  and gives the state after it. `event.kind` is `"start"`, `"time"`,
  `"click"` or `"input"`.
- `score-draw` draws a state, and `score-alt`, which you may leave out, says
  the drawing in words.

For something that happens after a time, put `next` in the state: with
`(state: "red", next: 5s)`, a `"time"` event comes five seconds later. In
`draw`, `now.left` is the time left until then and `now.elapsed` the time
since the state began, so a drawing can move as the clock runs. `runs: true`
starts a clock with no end, for a stopwatch, and `paused: true` holds it.

An element can also stand in a line of text and show words instead of a
drawing. Declare it with `kind: inline`, and name a function `text` in place
of `draw` and `alt`. It gets the same two values and returns a string, such
as `str(now.points) + " points"`.

Folio keeps room for the longest text it finds, so the line never moves. A
count with no end needs that room from you: `reserve: "000 points"` in the
stylesheet. The countdown above is made this way: see
[`clock/lib.fol`](examples/slides/explore/clock/lib.fol).

A field of type `start` lets the page say when the clock starts, as for a
countdown. Without one, it starts when the slide is shown. Left out of the call,
it is a click, and a click starts the element again once its time is up.

The drawing is an element named after yours, `score-drawing`, and so is each
content field. A stylesheet can paint them by state:

```fsty
score-drawing {
  width: 1.5cm;
}

score-drawing:won {
  background: #cfe8d5;
}
```

A state can change what stands around the element too. Here a hint, an
element of your own (`#element hint() { kind: block }`), waits in its place
after the score and appears when the score is won:

```fsty
hint {
  visibility: hidden;
}

score:won + hint {
  visibility: visible;
  color: #1a7f37;
}
```

The state may stand on any part of a selector, or inside `:has(..)`, as in
`slide:has(score:won) hint`. Nothing on the slide moves, since a state may
change paint only. PDF and Word show the score as it starts: the hint's space
stays blank, and its text is not in the file. With
`score { static-state: won; }` they show the score won and the hint with it. In
PowerPoint the score stands still too, unless the file looks like the PDF
(`office = "match-pdf"`): there each click on the score adds a point, and the
one that wins it brings the hint in. A live build ignores `static-state`.

When Folio builds the deck it tries the element out, with its timed events
and some clicks, to find how each state looks and keep room for it. A
mistake in any state is an error then, not during the lesson. If something
still goes wrong live, the element keeps its last picture and the presenter
view says why.

PDF, Word and an easy-to-edit PowerPoint file show the first state, or the one
`static-state` names. With `office = "match-pdf"`, PowerPoint plays an element whose timed
events come to an end without a click or a key, started with its slide, on
a step or by a click: its states change at their times, and a ring that
empties clockwise from its top does so smoothly. Text that counts, such as a timer's figures,
stays as it starts until the last state, and the next click on the slide
ends what is running. PowerPoint also plays an element that only clicks on
it change, up to a last state: each click on it plays its next change, one
after the last does nothing, and a click elsewhere moves the slide on. It has
to be on its slide from the first step. What the states of either restyle on the
slide plays with it: a hint comes into view at the warning, a paragraph changes
colour, a box fades into another. A change of part of a paragraph does not play,
nor does what clicks on one element and something else both change. Any other element
shows its first state there, or the one `static-state` names, with what that
restyles, and the export report says why and what else does not play
(`folio check --report export`).

[This project](examples/slides/score) holds the score. The one in
[`tests/corpus/timers`](../../tests/corpus/timers) has a timer with a
ring, a traffic light and a stopwatch made the same way.

## Live regions

`#live` draws content from the values of a slide's inputs. A graph the
slider redraws, with two samples:

```fol
#slider("mass", label: [Mass in kg], min: 0, max: 1, step: 0.05, value: 0.5)

#live(reserve: (100%, 10cm), samples: ((mass: 0.2), (mass: 0.8)), mass => [
  #plot(x: (0, 1, "m", "kg"), y: (0, 0.4, "x", "m"), width: 7cm, alt: "The extension of the spring against the mass hung on it, up to " + str(mass) + " kilograms.")[
    #series(fn: m => m * 9.81 / k, domain: (0, mass))
  ]

  Extension: #qty(calc.round(mass * 9.81 / k, digits: 2), "m")
])
```

- The function takes the inputs by name and returns what to show.
- `reserve` is the box the region keeps, as a width and a height: what
  follows stands below that height, whatever the inputs show. Folio
  draws the region at the inputs' defaults and extremes, and a drawing
  taller than the box is an error at the region. The width is not used
  yet: a region is as wide as the text around it. An
  easy-to-edit PowerPoint file does not keep the height: text that follows
  a region stands right below what it shows.
- `samples` are values to show on paper as well as the defaults.

On paper, `live-static` says how the region is shown:

- `auto` or `samples`: the slide at the defaults, then a page for each
  sample after it, numbered 2-s1, 2-s2;
- `default`: the defaults alone;
- `grid`: the defaults and the samples side by side, three to a row, each
  captioned with its values.

The `explore` example's handout uses `grid`, and leaves out the slider,
whose values the captions give:

```fsty
live {
  live-static: grid;
}

slider {
  display: none;
}
```

## Online videos

The `media` component puts a video from YouTube or Vimeo on a slide.
Declare it in `folio.toml`:

```toml
[components]
media = {}
```

Give `#video` the address you copy from the browser or from the site's
*Share* button:

```fol
#video("https://www.youtube.com/watch?v=aqz-KE-bpKQ", alt: "A feather and a hammer dropped on the Moon")
```

In a live presentation the site's player stands in the video's place. Click
it to play and to pause. The arrow keys go on moving the deck, K pauses the
video, and it stops when you leave the slide.

`from` and `to` play a part of it, `poster` shows a picture of yours until it
plays, and `start` plays it on a step instead of on a click:

```fol
#video("https://vimeo.com/22439234", alt: "A ball in free fall", poster: "poster.svg", from: 30s, to: 36s, start: on-step(2))
```

A video is as wide as the text and 16:9. Rules on its picture change that:

```fsty
video image {
  width: 60%;
  border-radius: 8pt;
}
```

A PDF and a Word document show the poster, or a dark box with the `alt`
text, and a click on it opens the video's page (in Word, with Ctrl held). In
PowerPoint the video plays on the slide, on a click or on its step.

PowerPoint treats it as it does an online video you insert there yourself:

- A bar at the top says *References to external media objects have been
  blocked* when you open the file. Press **Enable Content** before you
  present, or the videos do not play. The bar can come back the next time you
  open the file.
- A YouTube video starts at `from` but does not stop at `to`: PowerPoint has
  no end time for online videos. Click the video to pause it.
- Rounded corners show on the poster only, not on the player.

The presenter view shows the poster too. In Folio Studio, a click on it plays
the video for the audience; in `folio present`, give the video
`start: manual`, and the presenter view's Start button plays it.

- The computer you present on needs the internet. Without it the picture
  stays.
- In `folio present`, press a key or click once in the audience's window, as
  F for full screen does, before a step or the presenter view starts a video:
  browsers keep sound off until then. Folio Studio needs no press.
- Some videos may not be shown outside their site, and copy-protected ones
  cannot play on a slide at all. The player may say so (*Rights issue*), or
  only show its loading ring, so try each video before a lesson.
- Only YouTube and Vimeo work, not the address of a video file.

[This project](examples/slides/video) holds both videos.

## Live cameras

The same component shows the picture of a webcam or a document camera
connected to the computer you present on:

```fol
#camera(device: "document camera", alt: "The ripple tank from above")
```

`device` is a part of the camera's name, as your computer lists it. Leave it
out to show the camera you chose last, or the first one. The browser asks
whether the page may use the camera; Folio Studio does not ask.

- Rest the mouse on the picture to choose another camera.
- If the camera you named is not connected, the slide says so. It does not
  show another one until you choose it.
- The camera is on only while the slide shows it, and off while the screen is
  blank. There is no sound, and nothing is recorded or sent.
- `mirror: true` swaps left and right. `crop: true` fills the box and cuts
  what is over.
- A camera is as wide as the text and 16:9. Rules on `camera image` change
  that, as on `video image`.

A PDF and a Word document show a dark box with the `alt` text, or the picture
that `poster` names. So does the presenter view. In a PowerPoint deck the
camera is PowerPoint's own, called *Cameo*, which fills its box. PowerPoint
asks for the camera there, and does not know the one you named. A slide has
one: a second `#camera` on it is the box or the picture.

[This project](examples/slides/camera) holds the camera.

## Drawings in three dimensions

The `draw3d` component draws what stands in space: write `draw3d = {}`
under `[components]` in `folio.toml`. With `rotate: true` you can turn the
drawing on a live slide by dragging it:

```fol
#draw3d(rotate: true, azimuth: 35, elevation: 25, alt: "A wire along x, a magnetic field along y, and the force on the wire along z.")[
  #axes(x: (-1, 3), y: 3, z: 3)
  #cylinder((-1, 0, 0), (2, 0, 0), 0.15)
  #vector((0.5, 0, 0), (0.5, 2, 0), label: [$bold(B)$], class: "field")
  #vector((0.5, 0, 0), (0.5, 0, 2), label: [$bold(F)$], class: "force")
]
```

Points are written `(x, y, z)`, with `z` upwards. `azimuth` and `elevation`
say where you look from, in degrees: round the upright axis, from `x`
towards `y`, and above the horizontal. A drawing holds:

| Element | What it draws |
| --- | --- |
| `#vector(from, to)` | An arrow |
| `#curve((p, q, ..))` | A line through points. `closed: true` joins its ends. `#curve(fn: t => (x, y, z), domain: (0, 6.28))` draws the path of a function |
| `#face((p, q, r, ..))` | A flat piece with these corners, such as a plane, that you can see through |
| `#cuboid(from, to)` | A box between two opposite corners, along the axes |
| `#sphere(center, radius)` | A sphere |
| `#cylinder(from, to, radius)`, `#cone(from, to, radius)` | A cylinder or a cone round the line between two points; a cone's tip is at `to` |
| `#surface((x, y) => z, x: (-1, 1), y: (-1, 1))` | The graph of a function of `x` and `y`, in 20 squares along each side, or as many as `squares:` says |
| `#spot(at)` | A dot |
| `#axes(x: 3, y: 3, z: 3)` | The axes, each as long as you say or between two values. `labels: ("a", "b", "c")` names them, `none` leaves the names out |

- A `label` on a vector, a curve or a spot stands beyond its end, or
  `label-at: 50%` of the way along it.
- A vector that points straight at you is a circle with a dot, and one that
  points straight away a circle with a cross, in the vector's colour and with
  its label beside it. `symbol-size` sizes them, and `end-on: none` leaves
  them out.
- What is in front hides what is behind. The edges at the back of a solid
  with `fill: none`, or with a fill that you can see through, are dashed.
  `hidden-lines: dashed` on a line dashes it wherever a solid hides it, and
  `none` leaves every hidden part out. A label is left out with what it names.
- Rules style the parts as those of any drawing: `cuboid { fill: #f0d9b5; }`.
  `shading` is how much light shades a solid, from 0 to 1.
- A drawing is 8 cm wide. Set its `width`, or give the length of a unit:
  `#draw3d(unit: 1cm)`. One that turns keeps room for every side of it.
- While you present, drag the drawing to turn it. Or press Tab to reach it,
  the arrow keys to turn it and Home to turn it back. A drawing without
  `rotate: true` stays still, and a click on it goes to the next step.

Name the views you want to show, and the drawing turns to each by itself,
on a step or when you press a button:

```fol
#draw3d(
  rotate: true, azimuth: 35, elevation: 25, unit: 1.5cm,
  alt: "The field and the force on a wire.",
  views: (
    along-the-field: (azimuth: 90, elevation: 0, start: on-step(2)),
    from-above: (elevation: 90, start: on(<above>)),
  ),
)[
  #vector((0, 0, 0), (0, 2, 0), label: [$bold(B)$], class: "field")
  #vector((0, 0, 0), (0, 0, 2), label: [$bold(F)$], class: "force")
]

#button("above", label: [From above]) <above>
```

An angle you leave out is the drawing's own. You can drag the drawing at any
time, while it turns too; it stays as you leave it until the next view.
Stepping back turns it back. Buttons come with the `inputs` component
(`inputs = {}`).

Put the drawing in an `#animate` to make it move, and give what it holds
points that depend on the time. You can turn it while it plays and after it
ends. This electron draws its path as it goes:

```fol
#animate(from: 0s, to: 4s, duration: 4s, start: on-step(1), t => [
  #draw3d(rotate: true, azimuth: -60, elevation: 20, alt: "An electron on a spiral.")[
    #axes(x: 7, y: 2, z: 2)
    #curve(fn: u => (0.25 * u, calc.cos(u), calc.sin(u)), domain: (0, 0.01 + 6.28 * t / 1s))
    #spot((1.57 * t / 1s, calc.cos(6.28 * t / 1s), calc.sin(6.28 * t / 1s)))
  ]
])
```

The time moves things, and does not add or remove them: keep the same
elements, classes and labels at every time, and the drawing's own fields,
such as `azimuth`, as they are. Otherwise the drawing shows its last state
instead, and Folio warns you. A vector of no length draws nothing, so one can
grow from zero. The drawing has the room of its last state,
so give it a `center` or longer axes where things start outside that.
An animation that starts on a click starts when you click the drawing, and a
drag only turns it.

A drawing in a live region keeps its view when a control changes what it
shows, so you can turn it, move a slider, and turn it on. Give it a `unit`
and a `center`, so that it stays the same size and in the same place:

```fol
#slider("n", label: [Turns], min: 1, max: 6, step: 1, value: 3)

#live((n) => [
  #draw3d(rotate: true, unit: 1cm, center: (0, 0, 0), alt: "A coil of #n turns.")[
    #curve(fn: u => (0.1 * u - 0.314 * n, calc.cos(u), calc.sin(u)), domain: (0, 6.28 * n))
    #curve(((-3, 0, 0), (3, 0, 0)))
  ]
])
```

A slider can set the angle as well: give the region its name, as in
`#live((a) => [..])`, and write `azimuth: a` or `elevation: a` in the
drawing. The slider then moves as you turn the drawing, and the drawing
turns as you move the slider. The slider stops at the end of its range, so
let an azimuth go from 0 to 360 or from -180 to 180. This works for an angle
in proportion to the slider's number, such as `90 - a`. With any other
formula, the drawing keeps the angles you turned it to.

A PDF, a Word document and a PowerPoint deck show the drawing from where it
starts. Solids that pass through each other are drawn one over the other,
without the line where they meet.

[This project](examples/slides/solids) holds these drawings.

## Pictures and graphics

Images, drawings and plots work on slides as on a page (see
[Markup](markup.md)). In PowerPoint, a drawing or plot is a picture, an
SVG with a PNG fallback, with its `alt` text as its description. A
drawing's parts can change on a step through `:step` rules, as the beam
drawing's forces do above. `#animate` draws a scene over time; a PDF and
a PowerPoint deck show its last frame. `animate { animation-frames: 6; }`
samples its motion in six frames as well, which share one box, the union
of theirs, so that the text around the drawing stays where it is. In a
PDF, the slide shows the drawing where it starts up to the step the
animation starts on, then six frame pages follow that step's page,
labelled `4b-f1` … `4b-f6` (`4-f1` … on a slide of one step); they are
not steps, and later steps show the last frame. A handout shows the
last frame only. In
PowerPoint with `office = "match-pdf"`, where the animation starts on a step (`start: on-step(n)`) and
does more than move its shapes, the frames play one after another when
that step comes, over its `duration`, as a flipbook, its first state
held as long as each frame. A drawing of pictures keeps time in
PowerPoint at any count. A drawing written as shapes
(`export-as: native`) plays as a slide per frame, and PowerPoint takes a
little longer over each slide change, so a run of many frames runs late:
keep those to 12 frames or fewer. The
full rules are in [SPEC §10.3](../SPEC.md#103-continuous-animation).

## Presenting live

`folio present` shows the deck in your browser, step by step:

```
$ folio present
Presenting slides: 20 slides at http://127.0.0.1:41877/?token=5c1f…
Open it in a browser and press F for full screen. Press Ctrl-C to stop.
The presenter view, with the notes, the next step and the time: http://127.0.0.1:41877/presenter?token=5c1f…
```

Open the address, press F for full screen, and move with the arrow keys,
Page Up and Page Down (which most clickers send), Space or a click. B
or `.` blanks the screen, L shows a pointer that follows the mouse, and
a slide number followed by Enter goes to that slide. Every window opened
on the address shows the same place, so a second screen follows the
first. A slide whose text does not fit its page is shown page by page: the
next press shows the rest of it, after the steps of its first page, before
the deck goes on to the next slide. The project is read when the presentation starts: restart it to
show your edits.

Timers count down and controls work there. A slider shows its track below
its label, with a knob where its value stands. Click or drag a control, or
press Tab to reach it and use the arrow keys, Home, End or Enter;
Escape lets go of it. S starts a timer that waits to be started and K
pauses the timers.

The second address opens the presenter view, for your own screen while
the projector shows the first. It shows the current step and the next,
the current step's speaker notes, the time since your first move (with buttons
to pause and reset it), and a list of the slides grouped by the headings
between them, where a click goes to that slide. It moves the deck with
the same keys, its Blank button blanks the projector,
and its Start and Pause buttons work as S and K. Pause is greyed out
once everything on the slide has ended.

## Known limits at present

- **Not every effect plays everywhere.** The PDF plays a slide's
  `transition`, but no `entrance` or `exit`. PowerPoint plays those only
  where a step shows or hides whole paragraphs, pictures or shapes. The
  `grow` and `pulse` of `emphasis-effect` show nothing in the PDF, and
  PowerPoint plays them only with `office = "match-pdf"`: an easy-to-edit
  deck makes the text bold instead.
- **Quantities in PowerPoint** that stand alone (`#qty`, `#num`, a
  control's value) are plain text and not equations, with a unit's powers
  as superscripts.
- **PDF slides do not fit their text.** Text too long for a slide goes on
  to another page of its master, with a `page-overflow` warning.
- **Word is for handouts.** A deck written to Word is its slides' text and
  pictures, one after another; write a handout to Word instead.
- **Hiding the document's title** (`doc > title { display: none; }`)
  makes the PDF lose its PDF/UA-1 claim, with a warning. Give the title
  `slide-role: title` instead, as the examples do.
