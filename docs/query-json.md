# Query results as JSON

`folio query <selector>` prints the elements of a project's builds that a selector matches, with their fields and resolved numbers, as one JSON document on standard output (SPEC §12.1). Decision recorded: D-74-1 = A. A number or a date a script shows in markup (`script-number`, `script-date`, SPEC §4.4) is not listed ([The selector](#the-selector)).

The document is the whole of standard output. As for `docs/diagnostics-json.md`, some failures end before it is written, with a plain message on standard error and no document: a selector that is not one (status 2), and handing the command to the compiler version that `folio.toml` pins (SPEC §2.4) when that version cannot run or has no `folio query` (status 1, with a hint to use `--compiler current`).

It reads the project as `folio check` does, and takes the same `--variant`, `--versions`, `--target`, `--today`, `--root`, `--compiler`, `--color` and `--diagnostics` flags. It queries each chosen variant (and version) once, at the first of its targets that the flags leave, since a variant's elements and their numbers do not depend on the target. Diagnostics go to standard error with source excerpts, as `folio check` writes them; with `--diagnostics json` they are only in the document, and standard error holds nothing. The exit status is 0 when no build has errors, 1 when one has or the project cannot be read, and 2 when the selector is not one (then standard output is empty and standard error says why).

## The selector

The selector is written as a stylesheet rule's selector (SPEC §5.1), and matches as that rule would, with one exception: a number or a date a script shows (`script-number`, `script-date`) is never listed. A selector that ends in one, such as `script-number:first` or `paragraph > script-date`, finds nothing, though the same selector in a stylesheet styles it. Elsewhere in a selector the query sees it as the text it shows, as a stylesheet does: it is no element's sibling for `+`, `:first`, `:last` or `:nth(n)`, and no child for `:has(..)` (D-648-1, #716). The selector takes:

- element names, built-in (`heading`) or of a component in use, qualified (`exam.question`) or not (`question`);
- classes (`.hard`), labels (`#{q:ball}`) and attribute tests (`[marks]`, `[marks>=3]`, `[difficulty=extension]`);
- the pseudo-classes `:first`, `:last`, `:nth(n)` and `:has(..)`, which count the elements of their parent's body;
- the descendant (`question answer`), child (`>`) and next-sibling (`+`) combinators;
- a list separated by commas (`question, part`), whose matches are listed once each, in document order.

An attribute test compares with a literal: a number, a string, a boolean, `none`, a word (read as a string, as in stylesheets) or a length in `pt`, `mm`, `cm`, `in` or `em`, or a percentage. Decision recorded: D-74-4 = A. A query has no stylesheet whose tokens an expression could read. Selectors name elements, not parts or pages. `:step(..)` is not taken, since a query does not step through slides. `:nth-col(n)` tests the column a cell starts in, `:nth-row(n)` its row and `:header` whether that is a header row, as the build's style stage places it from the grid's `column-tracks` and `header-rows` and the cells' `colspan`, `column` and `row`, so `cell:nth-col(2)` finds the cells a stylesheet rule `cell:nth-col(2)` would style in that variant (#644).

The selector matches on the document tree, as a stylesheet's does, so positions and previous siblings count elements that the variant hides too. The query reports only the elements the build shows (SPEC §6.2), as the build shows them: a mark scheme's answers and mark codes are found in the mark scheme, not in the question paper.

## Version 1

```json
{
  "version": 1,
  "query": "question",
  "diagnostics": [],
  "builds": [
    {
      "variant": "exam",
      "version": null,
      "target": "pdf",
      "status": "queried",
      "diagnostics": [],
      "elements": [
        {
          "element": "exam.question",
          "label": "q:ball",
          "classes": [],
          "number": "1",
          "counter": "exam.question",
          "values": [1],
          "fields": { "marks": 4 },
          "text": "A ball is thrown vertically upwards at $12 \"m/s\"$.",
          "location": {
            "path": "main.fol",
            "bytes": { "start": 152, "end": 636 },
            "start": { "line": 7, "column": 2 },
            "end": { "line": 23, "column": 2 }
          }
        }
      ]
    }
  ]
}
```

### The document

| Field | Type | Meaning |
| --- | --- | --- |
| `version` | integer | The version of this shape: `1`. |
| `query` | string | The selector, as given. |
| `diagnostics` | array of diagnostics | The problems found before any build was queried: in `folio.toml`, `folio.lock` or the project's files, and a compiler pin that is not this compiler. Diagnostics are as in `docs/diagnostics-json.md`. |
| `builds` | array of builds | Each build queried, in the manifest's order. Empty when the command stopped before querying. |

### A build

| Field | Type | Meaning |
| --- | --- | --- |
| `variant` | string or `null` | The variant; `null` for a project without variants. |
| `version` | string or `null` | The version of a shuffled paper; `null` for none. |
| `target` | string | The target it was queried at, as the manifest names it. |
| `status` | `"queried"` or `"failed"` | `"failed"` when the build's tree could not be made: the document could not be built or styled, or the compiler failed. Its diagnostics say why, and it has no elements. A build with errors whose tree could still be made is `"queried"`: compilation is partial (SPEC §12.2). |
| `diagnostics` | array of diagnostics | The build's diagnostics up to Resolve, all of them, even those another build reported too. |
| `elements` | array of elements | The elements matched, in document order. |

### An element

| Field | Type | Meaning |
| --- | --- | --- |
| `element` | string | Its name, qualified when a component provides it: `"exam.question"`, `"heading"`. |
| `label` | string or `null` | Its label, without angle brackets. |
| `classes` | array of strings | Its classes. |
| `number` | string or `null` | The number it shows, formatted by its `numbering`: `"1"`, `"(a)"`. `null` when it is not numbered, or is counted without a number shown. |
| `counter` | string or `null` | The counter that numbers it: `"exam.question"`, `"heading"`. |
| `values` | array of integers | The counter's values for it, as Resolve counted them: `[1, 2]` for heading 1.2. A counter that counts within another element starts again in each, so part (b) of any question has `[2]`. Empty when it is not numbered. A question in a numbering group has the group's number in each variant (SPEC §6.1). |
| `fields` | object | Its fields other than the body and `class`, by name. Numbers, strings and booleans are JSON values; content is its plain text, as in `text`; arrays and dictionaries are JSON arrays and objects; any other value (a length, a ratio, a fraction, a colour, a date) is a string of its source form, such as `"12pt"`, `"60%"` or `"1.5fr"`: a whole number before a unit has no decimal point, and a length is given in points (and em). A field that is not set, or is `none`, is absent, so a question without `marks` has none. The fields its component computes (SPEC §3.2, D-477-1) are listed with them, computed from the documents as written, before Select, with the instance as every variant of the build's numbering group has it, merged by location (D-794-1): an exam question has `total`, its own marks or else its parts'. The fields of a build's matches write at most 1,000,000 items in all (lists, dictionaries and the values in them, a shared part counted each time); a field that would pass what is left is the string `"<value too large to write>"`, and the build has a warning at the element (D-735-1). |
| `text` | string | The plain text of its body: its text, each formula as written (`$v = f lambda$`), and the text of the content fields of the elements in it, with one space between words, blocks and formulas. A string field of an element in it, such as a mark code, is in that element's `fields`, not here. |
| `location` | location or `null` | Where it is written, as a diagnostic's location (`docs/diagnostics-json.md`); `null` when it comes from no file. |
