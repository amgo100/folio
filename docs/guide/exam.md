# The exam component

The exam component writes question papers and their mark schemes. A
question with its marks, its answer space and its answer:

```fol
#question(marks: 3)[
  Define the ohm, and explain why a voltmeter needs a high resistance.
  #answer(lines: 4)[
    One volt per ampere #mark("B1"). A voltmeter in parallel takes little
    current #mark("M1"), so it does not change the voltage it measures
    #mark("A1").
  ]
]
```

The exam shows the question, four ruled lines and *(Total for Question 2:
3 marks)*. The mark scheme shows the answer in a box, with the mark codes,
in place of the lines.

The component comes with Folio; a project that uses it declares it in
`folio.toml`, as `folio new exam` does. The examples on this
page are in [`examples/exam`](examples/exam/):
[`paper`](examples/exam/paper/) (a paper and its mark scheme),
[`table`](examples/exam/table/) (the same paper with its mark scheme as a
table), [`grid`](examples/exam/grid/) (a class test with a marks grid,
and marks in the margin), [`totals`](examples/exam/totals/) (numbers in a
gutter, with each question's total below it) and [`collected`](examples/exam/collected/) (mark
schemes printed after the paper). The full rules are in
[SPEC §13.1](../SPEC.md#131-exam).

## A project for an exam

`folio new exam` makes a project ready for the component (see
[getting started](getting-started.md)). What matters is the component's
declaration under `[components]`, a variant named `markscheme`, which the
component's own stylesheet shows answers in, and a numbering group, so both
variants number questions and parts alike:

```toml
[components]
exam = {}
units = {}

[variants.exam]
targets = ["pdf"]

[variants.markscheme]
targets = ["pdf"]

[numbering-groups.paper]
variants = ["exam", "markscheme"]
shared-counters = ["question", "part"]
```

Every variant other than `markscheme` is a paper for students: it shows
answer space and hides answers, mark codes and notes.

## Questions and parts

`#question[...]` is a question. `#part[...]` inside it is a part, and a
part inside a part is a sub-part:

```fol
#question[
  A cell of electromotive force #qty(1.5, "V") is connected to a resistor of
  #qty(10, "ohm").

  #part(marks: 2)[
    Calculate the current in the resistor.
    …
  ]
  #part[
    The resistor is replaced by a lamp.

    #part(marks: 1)[
      State what happens to the current when the lamp warms up.
      …
    ]
    #part(marks: 2)[
      Explain your answer to part (b)(i).
      …
    ]
  ]
] <q:cell>
```

Questions are numbered *1*, *2*, *3* through the paper. Parts are numbered
*(a)*, *(b)* within their question, and sub-parts *(i)*, *(ii)* within
their part. The parts of the next question start again at *(a)*.

A question that does not fit at the foot of a page starts the next page,
unless that would leave more than about two fifths of the page empty. Then
it breaks, between two of its parts rather than inside one where it can.
[`break-cost`](stylesheets.md#page-setup) in your stylesheet changes how
much paper that may take; `question, part { break-cost: 0; }` lets questions
break wherever a page is full. In a PDF, a question's text always stays on the
page of its figure or first part.

A label after a question or part lets the text refer to it:

```fol
@q:cell is about a cell; question 2 is about meters.
```

`@q:cell` prints *Question 1*. A reference to a part prints *Part a*,
without the brackets; write `part (@p:lamp[])` to get *part (a)*.

## Marks

`marks:` gives a question's or a part's marks. It is a number, so half
marks work: `marks: 1.5`.

- A part with marks shows them in brackets at the end of its first line:
  *[2]*.
- A question shows its total after it, *(Total for Question 2: 3 marks)*:
  its own `marks:`, or else the sum of its parts' marks.
- A question or part without `marks:` counts the marks of its parts.
- The paper and the mark scheme show the same totals: a part that only
  one of them has, through `#if variant == ..`, `#in-variant` or
  `#except-variant`, counts in both, once.

You can give a question's total and its parts' marks both. If they
disagree, Folio warns, and says what the parts add up to:

```text
warning[exam.marks-sum]: the question has 3 marks, but its parts have 2.5 marks (field `marks`)
  ...
  = hint: set `marks: 2.5`, or leave `marks` out to count the parts' marks
```

### Marks in the margin and totals in other words

Exam boards print marks in their own ways. Edexcel sets a part's marks in
the margin, in bold round brackets, and ends each question with *(Total for
Question 1 = 3 marks)* above a rule. Your stylesheet can do the same:

```fsty
part {
  trailer: align-end(strong("(" field(marks) ")")) if field(marks);
  trailer-position: margin;
}

question > box { border-bottom: 0.4pt solid; padding: 0mm 0mm 1mm; }
render question {
    body: stack(grid(strong(counter()), slot(), columns: 8mm 1fr))
          box(strong("(Total for " term() " " counter() " = " field(total) " "
              if field(total) == 1 { word(mark) } else { word(marks) } ")")) if field(total);
}
```

- `trailer` is what stands at the end of a part's text, and
  `trailer-position: margin` hangs it past the end of the line, an em into
  the margin. The text takes the full width, as if there were no marks.
  Make sure the page's margin has room for them.
- `render question` replaces the exam's own template for a question: its
  number beside its text, and after it a box with the total. Write the total
  in any words there. `term()` is *Question*, `counter()` its number and
  `field(total)` its marks.

If a question needs no template of its own, you can keep it as plain text
with its number in a gutter, and set the total and a rule below it as its trailer:

```fsty
question {
  template: none;
  marker-position: hanging 10mm;
  trailer: if field(total) { "(Total for Question " counter() " = " field(total) " marks)" }
           rule(0.4pt);
  trailer-position: below;
}
question > marker { font-size: 12pt; font-weight: bold; }
question > trailer { align: end; font-weight: bold; space-before: 6pt; }
```

- `trailer-position: below` sets the trailer on a line of its own after
  everything the question holds, and keeps it on the page of the last line.
- `question > marker` styles the question's number, and
  `question > trailer` the total.
- `rule(0.4pt)` in the trailer draws a line across the block, also where a
  question has no marks and so no total above it: every question ends with
  the same line.

## The paper's total

`#exam.total-marks()` prints the marks of the whole paper. Each mark is
counted once, whether a question gives its total, its parts' marks, or
both:

```fol
Answer *all* questions. The total mark for this paper is #exam.total-marks().
```

In the `paper` example this prints *8*, in the exam and the mark scheme
alike.

## A marks grid

`#list-of(question)[...]` sets its body once for each question the variant
shows. In a grid it makes a row for each, such as a table on the cover with
a column for the marks awarded:

```fol
#grid(column-tracks: (14mm, 1fr, 1fr))[
  | Q | Marks | Awarded |
  |---|---|---|
  #list-of(question)[
    | #counter() | #field("total") | |
  ]
  | Total | #exam.total-marks() | |
]
```

Inside the brackets, `#counter()` is the question's number, `#term()` its
word (*Question*) and `#field("total")` one of its fields: `total` is its
total, and `marks` only what its own `marks:` gives. Write the row on a line
of its own, as every pipe row is. A question that a variant hides has no
row there, though `#exam.total-marks()` still counts it.

To print the word too, give `field` its forms:
`#field("total", one: "mark", many: "marks")` prints *1 mark* and *3 marks*.
The exam's own words, `mark` and `marks`, follow the document's language
(*3 pkt* in Polish); any other word is printed as you write it, and `few:`
adds the form Polish uses after 2, 3 and 4.

It works for any element and outside a grid too:

```fol
#list-of(figure)[
  - #term() #counter(), #field("caption")
]
```

## Answers

`#answer(lines: n)[...]` holds the answer to a question or part:

```fol
#answer(lines: 3)[
  $I = V / R = 0.15$ A #mark("M1") #mark("A1")
]
```

- The exam shows `n` ruled lines, 8 mm apart, in place of the answer. The
  lines stay together on one page.
- The mark scheme shows the answer in a framed box, without the lines.
- To print the answers on the exam's ruled lines instead, lay them over the
  lines in the mark scheme's `@variant` block:
  `answer { display: overlay; template: none; }`, with a rule that sets the
  lines back for each number of lines the paper uses, such as
  `answer[lines=3] { rule-lines: 3; }`.
- An answer without `lines:` is as tall as its content would be: an empty
  space in the exam, the answer in the mark scheme.
- To give a whole variant less or more writing room, scale it:
  `@variant revision { answer { space-scale: 50%; } }` prints half of each
  answer's lines, and at least one
  (see [variants](variants.md)).
- `lines` is at most 40. Outside 1 to 40 Folio warns and sets no lines.

The answer's text never reaches the exam's PDF, not even as hidden text
(see [the leak check](variants.md#the-leak-check)).

## Mark codes and notes for the marker

`#mark("M1")` is a mark code in an answer. The mark scheme sets it as a
small badge; the exam leaves it out.

`#markscheme-note[...]` inside an answer is a note for the marker, set in
italics in the mark scheme only:

```fol
#markscheme-note[Do not accept "the lamp uses up current".]
```

## The mark scheme

By default the mark scheme is the paper with its answers: every question
and part with its text, and each answer in a box under it.

Exam boards often set the mark scheme as a table instead: a row for each
question and part, with its number, its answer, the notes for the marker
and its marks. The
`markscheme-table` template does this. Add a stylesheet for the mark
scheme:

```toml
[variants.markscheme]
targets = ["pdf"]
styles = ["styles/markscheme.fsty"]
```

```fsty
@variant markscheme {
  question, part {
    template: markscheme-table;
    show-only: answer markscheme-note part;
  }
}
```

`template: markscheme-table` sets each question and part as a row.
`show-only: answer markscheme-note part` keeps their answers, notes and
parts and leaves out the question's own text, so a row holds the number,
the answer, the notes for the marker, in a column of their own, and the
marks.

If you show a part without a template (`template: none`), its number
stands in its first line on the page. Word hangs it in a column of its
own, unless you also set `marker-position: inside` on that part.

## Mark schemes after the paper

A mark scheme written inside its question can be printed at the end of the
document instead, after the whole paper. Declare an element for it, and
write it where it belongs:

```fol
#element scheme() {
  kind: block
  body: blocks
}
```

```fol
#scheme[
  - No resultant force.
  - No resultant moment about any point.
]
```

The stylesheet hides it in the paper and collects it, under a name of your
own, in the variant that prints it at the end:

```fsty
scheme, teachernote { display: none; }
```

```fsty
@variant booklet {
  scheme, teachernote { display: block; collect: "schemes"; }
  collected header { color: #1f5fa8; }
}
```

`#collected` prints them where it stands:

```fol
#in-variant("booklet")[
  = Mark schemes

  #collected("schemes")
]
```

Each question or part that has some gets a line with its number in full,
*Question 1(b)*, which rules style as `collected header`. Several kinds of
element can share a name, and they keep the order they are written in.
Question and figure numbers and the paper's total are the same in every
variant, and a reference to something in a mark scheme leads to the end.

To set the entries your own way, give `#collected` a body, which is set
once for each question or part. `#slot()` is what is collected there, and
`#full-number()` the number, *1(b)*. `#counter()`, `#term()` and
`#field("marks")` show the question or part as in a
[marks grid](#a-marks-grid). In a grid, each entry is a row:

```fol
#grid(column-tracks: (18mm, 1fr, 16mm))[
  | Part | Scheme | Marks |
  |---|---|---|
  #collected("schemes")[
    | #full-number() | #slot() | #field("marks") |
  ]
]
```

Without a column headed *Marks*, print the word as well:
`#field("marks", one: "mark", many: "marks")` gives *1 mark* or *3 marks*.

A variant prints each collection once. What is collected but printed
nowhere is left out, with a warning. Slide steps, live regions and controls
cannot be collected.

## A deck of the questions

Build the mark scheme to PowerPoint as well, and it is a deck of the
paper's questions, from the same source:

```toml
[variants.markscheme]
targets = ["pdf", "pptx"]
```

Each question is a slide, titled *Question 1 (6 marks)*, its text and
parts in the slide's body and each answer coming in on a click of its
own, in order. Mark codes are bold, and the notes for the marker are the
speaker notes. What stands outside the questions, such as the paper's
instructions, is on no slide. The PDF is still the paper: only a
PowerPoint or live build makes a deck of a document without `#slide`
elements. To have the questions as PDF slides too, one page for each
step, set `presentation: deck` on `doc` in that variant's stylesheet. A
question written inside a `#slide` is part of that slide, so a deck of
your own can open with a title slide and go on with questions. See
[Slides](slides.md) for masters, layouts and steps.

## Known limits at present

- In the mark-scheme table (`template: markscheme-table`), a question
  that gives no `marks:` of its own shows no marks in its row: its parts'
  rows show them, so the column adds up to the paper's total.
- *Turn over* at the foot of a page and *Question N continues on the next
  page* are not set by themselves. A rule in your stylesheet prints them:
  `page footer { content: continuation-note() " " turn-over(); }`.
  An easy-to-edit Word file prints *Turn over* too, and it follows the
  pages as you edit; *Question N continues on the next page* is left out
  there, and so is a function inside `piece(..)`. LibreOffice shows *Turn over* only in a two-sided document
  (`page { sides: two; }`).
