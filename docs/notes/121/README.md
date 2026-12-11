# Choosing the column-balancing default (#121)

**Decided: D-121-1 = A.** `balance-weight` keeps its initial value of 1: a balanced set never makes a widow or orphan to even its columns, and they may differ by up to a line. SPEC §13.2 records it, and the §16.1 entry is closed.

Evidence for the open question of SPEC §16.1, *column balancing with displays*: should a balanced column set prefer equal heights or fewer awkward breaks? The knob is `balance-weight` (§13.2): a candidate height's score is the cost of the breaks that end its columns (a widow or an orphan 150, a broken keep 10,000) plus its excess height in lines times `balance-weight`. Its initial value is 1.

Each PNG shows one example document built at four weights, a column per weight, its pages one below another:

| Weight | What it means |
|---|---|
| 1 | Any widow, orphan or broken keep costs more than a line of unevenness (the initial value) |
| 150 | A widow or orphan costs as much as a whole line of unevenness |
| 400 | Less than half a line of unevenness costs more than a widow or orphan |
| 20000 | Unevenness costs more than a broken keep too |

- [`glossary.png`](glossary.png): a glossary in three short three-column sets, one per topic.
- [`notes.png`](notes.png): two-column notes with display equations and figures 12 mm and 38 mm tall.
- [`headings.png`](headings.png): a revision sheet, two-column sets of questions under headings that keep with the paragraph after them.

The sources are in `examples/`. `python3 docs/notes/121/build.py [weights…]` rebuilds the PNGs after `cargo build --bin folio`. It needs Poppler's `pdftoppm` and Pillow.

## What the pages show

- **The weight changes little.** The balancer finds the shortest height at which the set fits, and the weight only chooses among heights within one line above it. The core already avoids broken keeps when it breaks each column, so a weight from 1 to 100,000 gives identical pages for the glossary and the revision sheet.
- **It decides one thing: a widow or orphan against up to a line of unevenness.** In the notes, page 2, the first set's last segment shows it.
  - At 1 and 150, the paragraph stays whole in column 1 (three lines) and column 2 holds only the display equation, so the columns differ by about a line.
  - At 400 and 20,000, the columns are even, but the paragraph's last line opens column 2 alone: a widow.
  - The Orbits set below moves accordingly. The switch falls between 200 and 400 here, at about 150 ÷ the fraction of a line gained (0.4 here).
- **A separate defect, at every weight.** The base stylesheet gives `terms-item > term` no `keep-with-next`, so a glossary term's label can stand alone at a column's foot, apart from its description, at no cost. The glossary example sets the keep itself (a comment in `examples/glossary/style.fsty` says so) so that its pages show the balancing, not that defect. Without the keep, the same document strands five labels.
