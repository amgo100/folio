# Variants

A variant is one output of a source. Declare two in `folio.toml`, and one
source gives a question paper and its mark scheme:

```toml
[variants.exam]
targets = ["pdf"]

[variants.markscheme]
targets = ["pdf"]
```

`folio build` then writes `out/main-exam.pdf` and
`out/main-markscheme.pdf`. The examples on this page are in
[`examples/variants`](examples/variants/):
[`markscheme`](examples/variants/markscheme/) (a paper and its mark scheme
with a stylesheet of their own), [`switches`](examples/variants/switches/)
(a worksheet for students and two copies for teachers), [`versions`](examples/variants/versions/)
(shuffled versions) and [`leaks`](examples/variants/leaks/) (the leak check).
The full rules are in [SPEC §6](../SPEC.md#6-variants).

## What each variant shows

There are three ways to choose what a variant shows. Prefer them in this
order.

### 1. By element, in a stylesheet

Content says what each thing is, and the stylesheet says what each variant
shows. The [exam component](exam.md) does this for you: its answers are
ruled lines in every variant except `markscheme`, which shows the answer
instead. You can do the same for any element with a class. The `markscheme`
example marks its worked answers with `class: "answer"`:

```fol
#figure(class: "answer", caption: [Speed of the ball.])[$v = u + a t = 9.8 times 2.0 = 19.6$ m/s. M1 A1.]
```

and its stylesheet shows them as answer space, except in the mark scheme:

```fsty
figure.answer { display: space; rule-lines: 3; }

@variant markscheme {
  figure.answer { display: block; border: 0.5pt solid; padding: 4pt; }
}
```

Rules inside `@variant markscheme { … }` apply only to that variant.
`display` takes these values:

| `display` | What the variant shows |
| --- | --- |
| `none` | Nothing, and no space |
| `hidden` | Empty space as tall as the content would be |
| `space` | Ruled lines (`rule-lines: n`) or an empty box as tall as the content |
| `overlay` | The space of `space`, with the content over it, on its ruled lines or its `background-grid` |
| `placeholder("text")` | The text in place of the content |
| `block`, `inline` | The content |

`overlay` makes a key that looks like the paper filled in: each line of the
answer stands on a ruled line, the lines left over stay empty, and the pages
break where the paper's do. Write `figure.answer { display: overlay; }` in the
key's `@variant` block, with a `color` for the answers if you like.

A formula taller than a line takes as many lines as it needs, with the rules
behind it. `grid-snap-align: centre` on it centres it in them, and an answer
too long for its space adds lines.

An easy-to-edit Word or PowerPoint file, the default, has the answer without the
lines, and `folio check --report export` lists what it left out.
Word and PowerPoint files that look like the PDF (`office = "match-pdf"`) do
the same with fixed lines. In Word, each line of the answer is a paragraph of
its own with its ruled line under it, and the empty lines follow, so the key
has the paper's line count. In PowerPoint, the ruled lines are one shape behind
the text. Neither follows an edit made there: change the source and build
again. `folio build --report export` lists these answers.

These values also work on one piece of an element's render template: a cell,
a row, a box or the header. An answer line set as a grid can hide its value and
keep its symbol, its line and its unit where they are, as in the
[`answer-lines`](examples/variants/answer-lines/) example:

```fsty
render answerline {
  body: grid(field(symbol) " =", slot(), field(unit), columns: auto 30mm auto);
}

@variant exam {
  answerline cell:nth-col(2) {
    display: space;
  }
}
```

`space` keeps the cell's borders, `hidden` leaves the cell blank, and
`placeholder("…")` writes the text in it. A word in a line has no space to keep,
so there `hidden` and `space` leave it out with a warning.

To give a variant less writing room, such as a revision copy with half the
lines, scale it all at once with `space-scale`:
`@variant revision { figure.answer { space-scale: 50%; } }`. An answer with
six ruled lines then has three, and one with five has three too: half lines
round up, and at least one line always stays. A height set with
`space-height` and an empty box as tall as its content are halved as well.

Handwriting takes more room than print. `space-allowance: 1.5` makes the boxes
that are as tall as their content half as tall again, and leaves the ruled
lines and heights you set yourself as they are.

The [stylesheets](stylesheets.md) page explains rules and selectors.

### 2. By condition, in the content

For a sentence or a note that belongs to one variant, wrap it in
`#in-variant("name")[...]`, or in `#except-variant("name")[...]` for every
variant but one. In a line, they are part of the line:

```fol
#except-variant("markscheme")[Answer all questions in the spaces provided.]#in-variant("markscheme")[Mark scheme. M marks are for method, A marks for accuracy.]
```

With a blank line or a block inside, they are blocks of their own:

```fol
#in-variant("markscheme")[
  Examiner's note: accept $g = 9.81$ m/s² in question 1.

  Total: 4 marks.
]
```

`#in-variant` takes several names too, and shows its content in each of
them: `#in-variant("key", "markscheme")[...]`.

### 3. By script

Scripts can read the variant's name as `variant`. Use it only for content a
script makes. An `#if` that only tests the variant is a warning that
suggests `#in-variant` instead:

```text
warning[variant-condition]: this `if` only tests whether the variant is "markscheme", which the content can say without a script
```

## Switches

With more than two or three variants, lists of names become hard to keep:
a note for any teacher's copy has to name every teacher's variant, and a new
variant means finding all those lists again. Name what differs instead. A
switch is declared once, with its values, the usual one first:

```toml
[switches]
audience = ["student", "teacher"]
answers = ["none", "overlay", "appendix"]
```

Each variant then gives only what is not usual. The handout is a student's
copy without answers, so it says nothing:

```toml
[variants.handout]
targets = ["pdf"]

[variants.key]
targets = ["pdf"]
audience = "teacher"
answers = "overlay"
```

A stylesheet asks for a switch in brackets:

```fsty
@variant[audience=teacher] {
  figure.note { display: block; border: 0.5pt solid; padding: 4pt; }
}
@variant[answers=overlay] {
  figure.answer { display: overlay; color: #b03030; }
}
```

and content by its name:

```fol
#in-variant(audience: "teacher")[Allow 10 minutes for this sheet.]
```

- For copies that match both of two switches, write them together:
  `@variant[audience=teacher][answers=appendix]`, or
  `#in-variant(audience: "teacher", answers: "appendix")[...]`.
- For copies that match either, use a comma in a stylesheet,
  `@variant handout, [answers=overlay]`, and a list of values in content:
  `#in-variant(answers: ("overlay", "appendix"))[...]`.
- `#except-variant` takes the same, and shows its content everywhere else.
- A script reads `switch.audience`.

A misspelt switch or value is an error with the closest name, so a note for
teachers cannot go missing because of a typo:

```text
error: the switch `audience` has no value `techer`
  = hint: did you mean `teacher`?
```

A new copy, say one for students to mark themselves, is then a few lines in
`folio.toml`. Nothing changes in the stylesheets or the content. If its
numbers must agree with the others', add its name to their
[numbering group](#numbering-groups) as well.

## Stylesheets for one variant

A variant can add stylesheets of its own, after the project's:

```toml
[variants.markscheme]
targets = ["pdf"]
styles = ["styles/markscheme.fsty"]
```

```fsty
// Only the mark scheme reads this file: answers are set a little smaller.
doc { font-size: 10pt; }
```

## Numbering groups

Each variant numbers what it shows. When the exam hides something that is
numbered, such as a figure with a worked answer, its numbers would differ
from the mark scheme's. A numbering group makes them agree:

```toml
[numbering-groups.paper]
variants = ["exam", "markscheme"]
shared-counters = ["figure"]
```

The variants of a group count the elements in `shared-counters` together,
over everything either variant shows. So a figure that only the mark scheme
shows still takes its number in the exam, and the next figure is
*Figure 2* in both. Counters you can share include `question`, `part`,
`figure`, `heading` and `equation`. `folio new exam` shares `question` and
`part`.

## Shuffled versions

A document can come in several versions, each with its items in an order
of its own: a quiz whose questions are dealt differently to each table, a
worksheet in two orders, a set of cards. List the versions in
`[project]`:

```toml
versions = ["A", "B"]
```

Every variant is then built once for each version: with the variants
`cards` and `answers`, `folio build` writes `main-cards-A.pdf`,
`main-answers-A.pdf`, `main-cards-B.pdf` and `main-answers-B.pdf`.
Scripts read the version's name as `version`.

`#shuffle(seed: version)[...]` puts the blocks inside it in an order that
the seed fixes. Each version's variants take that version's order, and
numbers follow the order things are printed in:

```fol
#shuffle(seed: version)[
  #section[
    = Card
    Translate _le chat_.
    #in-variant("answers")[The cat.]
  ]
  …
]
```

`shuffle(array, seed: version)` shuffles an array instead, such as a bank
of words:

```fol
#for w in shuffle(bank, seed: version) [
  #section[
    = Card
    Translate #w.word.
    #in-variant("answers")[#w.meaning]
  ]
]
```

The same seed always gives the same order. The order belongs to the
language edition, so a later release of Folio prints a version in the same
order. A seed is a string or a number.

- `folio build --versions B` builds version B only.
- `#in-variant` content inside a `#shuffle` moves with the item before
  it, so a note for one variant stays with what it is about.
- Write content for some variants inside a `#shuffle` with `#in-variant`,
  not `#if variant == ..`: a question that only the mark scheme has would
  change how many questions it shuffles, and so their order. Folio warns
  about it (`variant-shuffle-differs`) and points at the question.
- `folio watch` previews the first version; `--versions B` previews
  another.

## The leak check

The leak check makes sure that what a variant hides, such as the answers in
the exam, is nowhere in that variant's PDF: not in the text, the
bookmarks, the metadata or the descriptions of images.

A project whose numbering group has two or more variants, such as a paper
and its mark scheme, runs it on every `folio build` and `folio check`
without asking, and does not write a PDF that leaks. So does every build
with `--ci`, and every build of a project in strict mode:

```toml
[formatting]
mode = "strict"
```

Any other project runs it with `folio check --leaks`, or on every build
with `check = true` under `[leaks]` in `folio.toml`; `check = false` turns
it off for a numbering group ([the manifest reference](cli.md#leaks)).

When the check finds a leak, it says which variant leaks, quotes the text,
and points at the hidden words it comes from. Where those words are
written somewhere else, such as in a `#let` that an answer uses, it also
points at the hidden answer. In the `leaks` example
without its allowlist, the paper's subject and a note for the marker share
six words:

```text
error[leak-text]: text that variant `exam` does not show is in its PDF: “the equations of uniformly accelerated motion.”
  ┌─ main.fol:7:65
  │
7 │     #markscheme-note[Award the marks only for working that uses the equations of uniformly accelerated motion.]
  │                                                                 ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^
  │
  = hint: if this text may appear, add it to `[leaks] allow` in folio.toml

did not write out/main-exam.pdf: the build of exam (pdf) has errors
wrote out/main-markscheme.pdf
```

The check looks for six words in a row, or 30 letters and digits in a row,
of hidden content. Text that the variant also shows, such as an answer
that repeats the words of its question, is not a leak.

When text may appear, as here, where the subject names the topic, add it to
the allowlist:

```toml
[leaks]
allow = ["the equations of uniformly accelerated motion"]
```

The phrases are compared by their letters and digits alone, without case,
spaces or punctuation. A phrase that covers the words an error quotes
silences it. A long quote ends in an ellipsis; then allow the whole
passage it starts.
