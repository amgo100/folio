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
with a stylesheet of their own), [`versions`](examples/variants/versions/)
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
| `placeholder("text")` | The text in place of the content |
| `block`, `inline` | The content |

`space` was called `answer-space` before, and its properties
`answer-height`, `answer-scale` and `answer-breakable`. The old names
still work until the first edition, with a warning that offers to write
the new ones: `space-height`, `space-scale` and `space-breakable`.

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

### 3. By script

Scripts can read the variant's name as `variant`. Use it only for content a
script makes. An `#if` that only tests the variant is a warning that
suggests `#in-variant` instead:

```text
warning[variant-condition]: this `if` only tests whether the variant is "markscheme", which the content can say without a script
```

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

A paper can come in several versions, each with the questions in its own
order. List the versions in `[project]`:

```toml
versions = ["A", "B"]
```

Every variant is then built once for each version: `folio build` writes
`main-exam-A.pdf`, `main-markscheme-A.pdf`, `main-exam-B.pdf` and
`main-markscheme-B.pdf`. Scripts read the version's name as `version`.

`#shuffle(seed: version)[...]` puts the blocks inside it in an order that
the seed fixes. Each version's mark scheme takes its own version's order,
and questions are numbered in the order they are printed:

```fol
#shuffle(seed: version)[
  #question(marks: 2)[
    A stone falls from rest for 3.0 s. Find its speed.
    …
  ]
  #question(marks: 1)[
    Give the unit of momentum in base units.
    …
  ]
  …
]
```

`shuffle(array, seed: version)` shuffles an array instead, such as a bank
of questions:

```fol
#for q in shuffle(bank, seed: version) [
  #question(marks: 1)[
    #q.text
    #answer(lines: 2)[#q.answer #mark("B1")]
  ]
]
```

The same seed always gives the same order. The order belongs to the
language edition, so a later release of Folio prints a version in the same
order. A seed is a string or a number.

- `folio build --versions B` builds version B only.
- `#in-variant` content inside a `#shuffle` moves with the question before
  it, so a mark-scheme note stays with its question.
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
