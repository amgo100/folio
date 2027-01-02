# folio-node API versions

The host API of `folio-node` has a version of its own, `version().api`
(`src/version.rs`), which the TypeScript modules share (SPEC §2.2, §12.4,
D-1376-4, D-1385-1). It is not the compiler version, `version().compiler`,
which fixes output (SPEC §2.4).

- Before 1.0, a minor version may break: a host written against `0.x.y`
  runs on `0.x.z` for `z ≥ y`. From 1.0, only a major version may break.
  `compatible(wanted)` answers this for a host.
- `tests/api-surface.json` records the API of this version: each export and
  the methods and getters of each class. `tests/compat.mjs` checks an addon
  against a recorded surface; `cargo test -p folio-node` runs it with
  `--exact`, so a change to the API changes that file, the version and this
  list together. A host keeps a surface of the names it calls and runs
  `compat.mjs` against it to check the addon it bundles.
- A project that pins another compiler version builds with the addon's
  compiler: `Project.pin()` reports it, and every build carries a
  `compiler-pin` warning. The host keeps the outputs it built, with the
  compiler version that made them, as the record (SPEC §2.4, D-1385-2).

Prebuilt binaries for hosts, and how a host bundles them, are in
`docs/addon.md` (`scripts/addon/`).

Each version lists what it adds and, before 1.0, what it breaks.

## 0.2.76

Speaker notes keep their format (SPEC §10.4, §11.4, D-2279-1, #2279). A note
of the deck manifest's `notes` and of an outline's `staged_notes` has `blocks`
and `source` beside `paragraphs`. A block is `{ type: "paragraph", runs }`,
`{ type: "heading", level, runs }` or `{ type: "list", items }`, each item
`{ number, blocks }`, `number` `null` in a list without numbers. A run is `{ text, strong, emph, code, link, math }`, where only `text` is always
there; line breaks are line feeds. `math` is `{ source, mathml, display }`,
with the formula's reading in `text` and `mathml` `null` for one too large. A
formula's `source` is in the manifest only, never in the outline, which goes
to windows: it may hold what the variant hides. A note's `source` is
`{ path, range: { start, end } }`, the bytes of its element there, or `null`.
`drawNotes(blocks)` of `@folio/viewer` makes the elements that show blocks.
Breaks nothing.

## 0.2.75

Steps may be black (`#blackout`, SPEC §10.1, D-2277-1, #2277). A page of the
deck manifest (`Project.deckManifest`) and the states of
`PresentSession.audience` and `PresentSession.presenter` have `black`, whether
the step shows nothing; the blank screen of a session's controller is apart
from it. A slide of `Deck.outline` has `black`, and a slide's effects `black`
where it has black steps: their ranges `[first, last]`, counted from 1, `last`
`null` where a range goes on to the end. A host that draws embeds itself
pauses and hides them on a black step. Breaks nothing.

## 0.2.74

Speaker notes may hold on some steps of their slide only (SPEC §10.1,
D-2275-1, #2275). A slide of the deck manifest (`Project.deckManifest`) has
`notes` beside `speaker_notes`, and a slide of `Deck.outline` `staged_notes`
beside `notes`: the same notes one by one, each `{ steps, paragraphs }`.
`steps` is `null` for a note of the whole slide, or ranges `[first, last]`
of steps counted from 1, `last` `null` where a range goes on to the end. The
older lists still hold every note, whatever its steps. Breaks nothing.

## 0.2.73

An element of `Deck.views`, `PresentSession.audience` and
`PresentSession.presenter` may have `embed`, `{ kind, radii, fields }`: what a
window shows in its box in place of its drawing, such as an online video's
player (SPEC §10.5, §13.10, D-2249-1, #2249). An audience element has it only
while it is shown. `embedEvent(id, word)` of `Deck` and `PresentSession` tells
the element what became of it. `SessionController` and `<folio-slide>` of
`@folio/present` do both; a host whose page has a content security policy adds
`frame-src https://www.youtube-nocookie.com https://player.vimeo.com` to it, and
one whose pages have no web address sends the players a `Referer`, as Studio
does (`studio/src/main/security.ts`). Breaks nothing.

## 0.2.72

`Editor.transact` takes an `insertText` on an empty line between two paragraphs,
or at a paragraph's end where such a line follows: the text becomes a paragraph
of its own, where it was refused before. `Project.moveNote` keeps the markup
beside the note as it reads, so its `ops` may hold more than two `editSource`
operations, the last place first. `Editor.autosave` leaves a file that changed
or went on disk since it was read, and names it among those that failed.
`Editor.complete` offers a stylesheet's pseudo-classes after a `:` (SPEC §12.3,
§12.4, D-2235-1, #2027). Breaks nothing.

## 0.2.71

The caret maps (`Pages.carets`, `Typing.caret`) give an inline formula a stop
before and after it where the text beside it gives none, as at the start or end
of a paragraph. They list the parts of the pages' tables as `tables`, `{ page,
box, file, start, end, copy }`, one for each page or column of text that a table
is on: `file`, `start` and `end` are where the table is written, and `copy` tells
which of the copies that a loop or a name makes of it. The entries of `cells`, and the lines of empty cells, name theirs
as `table`, an index into it, by which Up and Down stay in a column. A line
that shows only a running header or a table's repeated header row has
`artifact`.

## 0.2.70

`Editor.copyMarkup(project, path, start, end, shown)` answers the markup of a
selection, `{ lines, names }`, or `null` where it is plain text alone. `lines`
holds the markup of each block the selection reaches into, with the bold,
italic, linked and locally formatted text, formulas, references, notes and
calls that the ranges `shown` say the pages show; `names`, the names it uses
that the file defines or imports, and the sources of its wildcard imports, in
their quotes, where they may give one. `Editor.transact` takes `{ op:
"insertMarkup", range, lines, names?, shown? }`, which puts it in place of a
selection or at a caret, or refuses it where it would not be what it was
(SPEC §12.4, D-2221-1, #2027). Breaks nothing.

## 0.2.69

A presenter state of `PresentSession` has `cut_cascades`: how many times
elements that bind each other's values set each other off without an end and
were stopped, which a presenter window can warn of beside `missed_count`
(SPEC §10.5, #2166). A session no longer keeps a record of every tick and
input, so its memory does not grow while it runs. Breaks nothing.

## 0.2.68

A presenter state of `PresentSession` has `pausable`: whether the pause key
does anything. It is false once every countdown and animation of the slide
has ended, or where the slide has none, and a host then offers no pause
button (SPEC §10.5, D-2027-2, #2027). `held` is false there too, and
`pause()` does nothing. The painted page of a slide with sliders shows their
tracks, and a slider's `rect` takes its track in (§13.5, D-2027-1). Breaks
nothing.

## 0.2.67

`PresentSession.step(slide, step, named?)` and `painted(named?)` take
`named`: with it their lists name their pictures by content hash instead of
holding the files, and `PresentSession.picture(id)` gives the file of one, by
the id `picturesNamed(list)` of `@folio/viewer` reads
(`<content hash>/<format>`; SPEC §12.4, D-2121-1, #2121). Without it they
answer as before. Breaks nothing in the addon.

`@folio/present` of this version changes what its windows are sent:
`SessionController` sends a window the file of each picture once, in a
state's `pictures`, `painted` only where the painted page is another than the
window's last, and no state for a tick that changes only the time (a
presenter's running clock comes once a second). `PresentWindow` keeps what
came (`pictures`, `paintedList`), and `<folio-slide>` draws from it. A host
that draws the lists itself decodes them with `decode(list,
window.pictures)` and reads `window.paintedList` instead of a state's
`painted`. A host that hands the controller a wrapper of the session passes
`named` on and offers `picture`; one that does not sends whole lists, as
before.

## 0.2.66

Adds `PresentSession.effects(slide)`: the slide's transition, its step
controls with their entrances, exits and emphases, and which of them hold
each item of the display lists `step` gives, as `SlideEffects` of
`@folio/viewer` types them. `@folio/present`'s `SessionController` sends them
to its windows once for each slide, and `<folio-slide>` plays them when the
deck moves forward, as `folio present` does (SPEC §11.4, #2119). With an
older addon the windows change at once. Breaks nothing.

## 0.2.65

`Project.setEntry(path)` builds another content file of the project than the
one `folio.toml` names as `project.entry`, and `setEntry(null)` that one
again; `Project.entry()` answers the one built (SPEC §4.1, D-2097-1, #2097).
A portable copy exported with an entry chosen holds that document and the
files it reads, its record lists the rest as `left_out`, and an import with a
file at one of those paths is not `ok`. `{dir}` in `[output] path` is the entry's directory in the
project, and the default path starts `out/{dir}/`: the output of an entry in
a directory has a new path. Breaks nothing in the API.

## 0.2.63

`Project.settings()` gives `office`, how Word and PowerPoint files are
written (`editable` or `match-pdf`), and each variant's own `office`, null
where it leaves it to the project. `Project.editSettings` takes `{ op:
"setOffice", mode }`, which writes `[output] office` (SPEC §11.5, D-2031-1,
#2031). Breaks nothing.

## 0.2.62

`Editor.transact` takes `{ op: "replaceSelection", range, text, shown?,
objects? }`: plain text over a selection within one block, or none to delete
it, across the edges of bold, italic, linked and locally formatted text.
Markup whose whole text goes is deleted with it, and typed text takes the
look of the first letter selected. `shown` lists the ranges of the selection
that the pages show, as a caret map's segments give them: a selection that
holds more is refused. With `objects`, formulas, references and calls it
holds whole go too. `replaceText` deletes the markup of bold, italic or
linked text whose last letter it takes (SPEC §12.4, D-2098-1, #2098). Breaks
nothing.

## 0.2.61

`Editor.transact` takes `{ op: "replaceText", range, text }`: plain text over
a range of text, or none to delete it, with the markup beside it kept what it
is. Without the space, `*bold* word` becomes `#strong[bold]word`; with
`editSource` the bold text ended nowhere (SPEC §12.4, D-2083-1, #2083). An
edit that would add a syntax error is refused. `correction()` answers one
such operation. The other operations keep the markup beside them too. Breaks
nothing.

## 0.2.60

A project may list a package's optional stylesheets in `styles`, and a
package may define masters (SPEC §3.4, §11.3, D-2046-1, D-2047-1, #2046,
#2047). A rule in `masters()` carries `package`, the package that
defines it, or `null` for the project's: a host shows such a rule read-only,
and setting a property of a package's slide master or layout is refused with
a message. Errors in a package's stylesheets carry the file and place
(D-2048-1, #2048). Breaks nothing.

## 0.2.59

A build's caret map gives the empty body of an element that has a box on the
page, such as a mark scheme's empty answer, a stop in that box, on a line
with its box as `cell`, as an empty table cell's. It gives `spaces` too, the
boxes that keep the space of content the variant leaves out, each `{ page,
box }`: a click in one finds no stop (SPEC §12.4, D-2041-1, #2041). Breaks
nothing.

## 0.2.58

Shows every page of a slide longer than its page (SPEC §11.4, D-2044-1,
#2044). A place in a deck is a slide, a step and `part`, the page of the
step counted from 0, as the deck manifest's pages name it: `place` and
`next` of `PresentSession.audience()` and `presenter()`, and
`Deck.views()`, carry it. `next()` and `previous()`, and `Deck.forward()`
and `back()`, go through the pages as well as the steps, so a host that
counted presses to know its step reads `place` instead. `goTo(slide, step,
part?)` moves to a page of a step, or to the step's first place where
`part` is left out; a page the deck does not stop at on that step gives the
last place before that shows it.
`painted()` and `animationFrames()` give the page shown, and
`Deck.thumbnail(slide, step, width, part?)` that of any page. A window
draws `step(slide, step).lists[part]`. An element on another page of the
step than the one shown is `hidden` in both states, though its values
still reach what binds them. Breaks nothing in a deck whose slides fit
their pages; a host that draws `lists[0]` shows a longer slide's first page
at each of its places until it reads `part`.

## 0.2.56

A build's caret map (`Pages.caret`, `caretPages`, `Typing`'s) gives `places`,
where each table cell its pages show is written, `{ page, file, start, end,
grid }`: the bytes between its pipes or in the brackets of its `#cell[..]`,
and where the call of its grid starts, with which `@folio/editor` moves the
caret from cell to cell by Tab. `insertText` takes a space at the end of a
cell, an item, a heading or a paragraph before a blank line, and text after
it, which it refused (SPEC §12.4, #2040). Breaks nothing.

## 0.2.55

Pins of pre-releases (SPEC §2.4, D-2029-1). `Project.pin()` gives
`movable`, true where the project pins an older pre-release, and
`Project.editSettings` takes `{ op: "pinCompiler" }`, which moves that pin
to the addon's compiler and leaves any other. The `compiler-pin` warning
of such a build has a fix that does the same. Breaks nothing.

## 0.2.54

Adds a drawing's own centre and baseline (SPEC §7.1, §9.6, #965).
`Project.graphic` gives `center` and `baseline`, each `{ at, page, written,
draggable }`: the point the `#draw` call gives in the drawing's units and
where it stands on the page (a baseline's at the left of the box), or the
middle and the foot of its box, with `written` false. `Editor.graphicEdit`
takes `{ op: "setCenter", draw, x, y }` and `{ op: "setBaseline", draw, y }`,
which write `center: (x, y)` and `baseline: y` on the `#draw` call at `draw`;
refused where `draggable` is false: one written as an expression or given by a spread, or a
drawing in a function, loop or `#let`. Breaks nothing.

## 0.2.53

The caret maps of some pages (#1906). `Pages.caretPages(request)` answers
the caret map of the pages `request` asks for, as JSON text: what
`Pages.caret` holds of them, with `pages`, the indices of the pages it is
of. Each field of the request adds pages: `pages`, their indices; `at`
`{ path, offset }`, the page of the stop at a byte offset or of the nearest;
`range` `{ path, start, end }`, every page that shows text between two
bytes; `around`, a page and the nearest page with a stop on each side of it;
`file`, the page of the first stop of a file; `first` and `last`, the first
and last page with a stop. `have` leaves out pages the editor has.
`Pages.caret` is now made each time it is read, over a second for a hundred
pages, and no longer costs `Project.pages` anything. Breaks nothing.

## 0.2.52

What a host must not write an output over (#1826). Each `Built` has
`files`, every file the build read or tried to read, `{ path, kind }` with
`kind` one of `content`, `stylesheet`, `data`, `image` and `template`, and
`Project.filesRead()` answers the same for the evaluation of every build,
for a host that exports one build at a time (without the images and Office
templates that only a stylesheet names, which are in that build's `files`). A PDF that the leak check
could not read back whole now has a `leak-unsearched` error, not a pass
(#1841). Breaks nothing.

## 0.2.51

Adds switches on variants (SPEC §6.1, #1329). `Project.settings()` gives
`switches`, each with its name and values, the default first, and each
variant's `switches`, the value it has for every one, by name.
`editSettings` takes `setSwitch` `{ name, values }`, `removeSwitch`
`{ name }` and `setSwitchValue` `{ variant, switch, value }`. The fields of
`in-variant` and `except-variant` in `inspect`, `inspectorForm` and
`setField` include the project's switches, and completion and hover know
them. Breaks nothing.

## 0.2.50

Margin notes a component or the project declares are edited on the page
as sidenotes are (#1614, D-1334-1). `Pages.marginNotes()` lists the margin
notes on the pages, each by its instance as `elementOf` takes it
(`"node:instance"`), the elements whose handle drags them to another
anchor: not a declared note a stylesheet sets in the text (`placement: here`);
`Project.addNote` takes such a note's name, as a call writes it (`hint`),
besides `sidenote` and `marginfigure`; and `moveNote` moves them. A
note's anchor is never placed inside a declared note set in the margin,
and a note the project declares is written only where its name stands for
its declaration. Breaks nothing.

## 0.2.49

`Editor.mathFormula(path, at, project?)` takes the `Project` the buffer is
open on: given it, each slot that is an argument of a component's maths
function carries `param`, the name of the parameter it binds to (`value`
and `unit` in `qty(9.81, "m s^-2")`), else `null` (#1584). A quantity,
`{kind: "quantity"}` in `mathEdit`, is now the call of the maths function
`qty` that a component in use declares (the `units` component), written
from its declaration, and refused where no component declares it.

## 0.2.48

Adds the components a new project can declare (D-1602-1). `components()`
lists the first-party components, each with its name, version, elements,
stylesheet properties and how many named constants it adds; each entry
of `templates()` gains `declares`, the components its manifest declares;
and `templateFiles(name, projectDir, packageDir?, components?)` writes
the first-party components `components` under `[components]` of the new
manifest too, as `name = {}`, after those it declares already. Breaks
nothing.

## 0.2.47

Spelling is a module the host opts into (SPEC §12.4, #1587, D-1587-1):
the addon carries no dictionaries. `loadDictionary(name, aff, dic)` loads
a language's dictionary (a BCP 47 tag such as `en-GB` or `pl`; an affix
file and a word list, plain or compressed with zlib, as the package's
`dictionaries/` folder holds them) for every project, replacing one of the
same name, and `dictionaries()` lists those loaded. Until a host loads one,
`Project.spelling` finds nothing in its language and `Project.suggest`
suggests nothing. `version().features` is gone, with the Cargo feature
`spell` it listed. Breaks a host that relied on the built-in English and
Polish dictionaries, or read `features`.

## 0.2.46

Adds `Project.contributions(target, variant, version, lang)`: what the
components a project uses add to an editor's window for a build (SPEC
§3.2, §12.4, #1563): status items with their aggregates' values, summary
panels with a row per instance the build shows (its depth, its cells and
where it is written), commands that insert an insert-menu entry or set a
field of the element at the caret, and the words and colours of variant
names, every word in `lang`. The exam contributes its total marks, its
outline of questions and parts, two commands and the roles of `exam`
(*Paper*) and `markscheme` (*Mark scheme*). Breaks nothing.

## 0.2.45

`version().features` no longer lists `citations`: citations and
bibliographies are the first-party component `citations`, which a
project declares in `[components]` and every addon has (#1586,
D-1586-1). Breaks a host that looked for `citations` in `features`.

## 0.2.44

Adds a package's templates (#1562). `templates(packageDir?)` lists,
after the core's and the components' own, the templates of the package
in `packageDir`, each with `package`, the package's directory; it throws
where the package or one of its templates cannot be read. A package
template's manifest names the package as `{package}`: the new
`templateFiles(name, projectDir, packageDir?)` gives a template's files
for a project made in `projectDir`, with the package's path from there
written in. Breaks nothing.

## 0.2.43

Adds `Project.outline(pages)` (SPEC §12.4, #1568): the navigator's
outline of a build's pages, its sections, slides, and the elements a
component declares slides (an exam's questions) with their numbered parts,
each `{ kind, element, name, depth, number, title, parent, next, at }`,
`element` naming it among the pages' elements as `dropBlock` takes it. Breaks nothing.

## 0.2.42

Adds `component` to each entry of `templates()`: the component that offers
the template, or nothing for the core's own `notes` and `slides` (#1564,
D-1564-1). The exam component offers `exam`, which now lists after the
core's. Breaks nothing.

## 0.2.41

Adds `Project.checksLeaks()`: whether every build of the project runs
the leak check when it is compiled (SPEC §6.4), so that a host can say
of a compiled build without `leak` errors that it was checked and found
none, and of the others that they were not checked (#1571). Breaks
nothing.

## 0.2.40

Adds `features` to `version()`: the optional parts of the compiler the
addon was built with, `citations` and `spell` (#1565, D-1565-1). A host
building the addon without the Cargo feature `spell` gets no
misspellings from `Project.spelling` and no suggestions from
`Project.suggest`, and can hide its spelling commands where `features`
lacks it; without `citations`, a build that cites reports
`citations-unavailable`. Breaks nothing.

## 0.2.39

Adds formulas to inspector forms (SPEC §12.4, #160). `Project.inspectorForm`
answers a field written as a tuple or a dictionary of formulas, each on
one line (`(0, 16, "x", "m")`, `(angle: 30)`), where no other widget shows
it, with `{ kind: "items", dict, items: [{ name, text }] }`; and every
field with `expression`, whether the value written is one expression on
one line without blocks or comments, which a host edits in a formula box
where the widget cannot show it. Breaks nothing.

## 0.2.38

Adds the `data-file` widget to inspector forms (SPEC §12.4, #160).
`Project.inspectorForm` answers a field that a component shows with a
data-file picker (a plot series' `data`), or a field of plain data
written as a call of a reader whose first argument is a path written as a
string, with `{ kind: "data-file", path, reader, rest, other
}`: the path and reader of that call, what the call writes after the path
(`, format: "x"`), `other` where the field is written otherwise, which
a host edits as source, and `fixed` where no component declared the
picker (a field of type `any`, an array or a dictionary written as a call
of `csv`, `json`, `toml` or `yaml`): the host then lists only the files
that reader takes. A host writes the field as the call of the reader the
chosen file's extension takes. Breaks nothing.

## 0.2.37

Adds new drawings and quantities (SPEC §8.1, §9.6, §12.4, #160).
`Editor.graphicEdit` takes `{ op: "add", draw, primitive }`, which writes
a new primitive on a line of its own at the end of the body of the
`#draw` call at `draw` (`primitive` one of `{ kind: "rect", from, to }`,
`{ kind: "circle", centre, radius }`, `{ kind: "path", points }`,
`{ kind: "arrow", from, to }` and `{ kind: "label", at, text }`, in the
drawing's units), and `{ op: "delete", call }`, which takes a
primitive's call away with a label after it, its line, and a call
around it that would show nothing else. Each entry of `Project.insertMenu` has `source`: for
the *Quantity* entry, `#qty({value}, "m")`, which a host writes at the
caret, a selected number as its value; null for the others. A host that
does not read `source` has the entry refused as an unknown element
(`qty` is a function), so nothing is written. A drawing's last part is
not deleted, as the source shows parts: the core refuses deleting the
last call, variable or field access shown in the body's markup. It also
refuses adding to a drawing written in a function, loop or `#let`, and
deleting a part written there or outside the drawing's own body.
`Project.graphic` says ahead what a host may offer, as the drawing's
`extendable` and each part's `deletable`, which also leave out a
drawing whose call makes another (a file included twice) and the part
of a drawing that draws one only: hosts check them first. `Editor.transact`
takes `{ op: "insertCall", range, source }`, which replaces markup text
(a selection, or none at the caret) with a call written as source
(`#qty(40, "m")`), refused inside a string, code or maths and before a
heading's or an item's marker; hosts write a
*Quantity* through it. The built-in `draw` entry's body is a frame to
draw in. Breaks nothing.

## 0.2.36

Adds the `function` widget to inspector forms (SPEC §12.4, #160).
`Project.inspectorForm` answers a field of type `function` with `{ kind:
"function", params, body, content }`: where the call writes the field as
a closure, `params` its parameters (a lone name, or what stands between
the parentheses) and `body` its body as written, `content` whether the
body is a content block, which the page edits; both `null` where the call
writes another value (a function's name) or none. Hosts that drew
`source` for such fields keep working with the field's written text.

## 0.2.35

Adds `wraps` to each entry of `Project.insertMenu` (SPEC §12.4, #160):
whether the entry may wrap the selection in its body, false for an
element whose body its component or function makes (a slider, an
input, `#live`, `#animate`). Built-in step controls, live regions and
animations come with values that evaluate, a *Deck section* entry writes
a heading placed as a slide is, and the inputs component lists
each control. A call's content block after fields given
by name now fills the body (`#only(on: "2-")[..]`) in evaluation,
`Editor.transact` and `Project.inspect`. Breaks nothing.

## 0.2.34

Adds the Definitions panel's calls (SPEC §12.4, #160).
`Project.definitions(variant?, version?)` lists the top-level `#let` bindings of the
project's content files, the entry file's first, each in source order, as
`[{ path, name, params, expr, start, end, exprStart, exprEnd, value, uses
}]`: `params` a function's parameters as written between its parentheses
(`null` for a value), `expr` the expression or body as written, `value`
what a value evaluates to in the build of `variant` and `version` (as `repr` writes it,
`null` for a function or where evaluation bound nothing), and `uses` how
many identifiers in the content files read the name. Bindings that
destructure, those inside code blocks, functions and loops, and the files
of packages are not listed. `Project.definitionEdit(change)` answers the change, `{ files:
[{ path, range, text }], label }` as style edits answer, that makes `{
kind: "set", path, start, params?, expr }`, `{ kind: "add", path, name,
params?, expr }` or `{ kind: "remove", path, start }`; a host makes it as
an `editSource` operation. A change that the file would not read back as
written, a name that is no identifier, one the file binds already or one the
project's content reads (whatever binds it), and a package's file are
refused. Breaks nothing.

## 0.2.33

Adds labels for references (SPEC §4.5, §12.4, #160).
`Project.labels(target, variant)` answers the labels of the elements a
build shows, in the order the build resolves them, then the labels written
in the project that it does not show, as `[{ label, shown, element,
number, path, line, byte, references }]`, for a reference picker: `element`
and `number` where the build shows it, `path`, `line` and `byte` where the
label is written once (`byte` for `rename`), and `references` how many
times the sources name it otherwise. A label on content the variant
replaces is not shown. `Editor.transact` takes `{ op: "setLabel", range,
label }`, which sets the label of the element written at `range` (an
inspection's `range`): after a call or an equation, at the end of a
heading's line or a list item's first line (before a comment that ends
it), replacing one there, or removing it with its spaces where `label` is
left out; refused for an element a loop, function or binding writes. Breaks nothing.

## 0.2.32

Adds project settings (SPEC §4.1, §12.4, #160). `Project.settings()`
answers what an editor shows of `folio.toml`: `{ entry, lang, styles,
variants: [{ name, targets, styles }], groups: [{ name, variants,
counters }], output, embedFonts, targets }`. `Project.editSettings(change)`
answers the manifest's text after one change, `{ text, label }`, keeping
its comments and layout: `setLang`, `setStyles`, `addVariant`,
`removeVariant` (taking the variant out of its numbering groups, and a
group left with one variant away), `setTargets`, `setGroup`,
`removeGroup`, `setOutput` and `setEmbedFonts`. An optional second
argument is the text to change, as the host's store holds the file, else
the manifest the project last read. It throws why where the manifest
would not read, and changes nothing: the host writes the text.

## 0.2.31

Adds the project templates (SPEC §12.1, §12.4, #160). `templates()`
answers each template `folio new` writes, as `{ name, what, files }`, its
files `{ path, text }` with the manifest first, pinned to the addon's
compiler. Breaks nothing.

## 0.2.30

Adds merged cells and column widths on the page view (SPEC §7.4, §12.4,
#150). `Editor.transact` takes `{ op: "mergeCells", range }`, which
merges the cells of a run of pipe rows from the one at the range's start
to the one at its end, grown to the smallest rectangle that cuts no cell,
into its top-left cell written `#cell(colspan: .., rowspan: ..)[..]` with
the others' text, and `{ op: "splitCell", at }`, which writes a spanning
cell without its spans and an empty cell in each place it took. Both
refuse cells in different runs, one cell, a span not written as a number
and a change that would move another cell.
`Project.tableColumns(pages, page, x, y)` answers the innermost grid
around a point as `{ element, span, x, y, width, height, edges }`, its
columns' edges from the page's left, or `null`; and
`Project.resizeColumn(pages, element, page, edge, x)` the change that
drags one edge between two columns to `x`, the grid's `column-tracks` as
shares of its width (`(25%, 75%,)`), as `{ files, label }` like
`formatFloat`.

## 0.2.29

Reads drawings in shuffled versions (SPEC §6.4, §9.6, #156).
`Project.graphic` and `Project.graphicLabel` take an optional last
argument, `version`: the drawing is read on that version's pages, where
shuffling moved it. Breaks nothing.

## 0.2.28

Adds table rows and columns to the editing operations (SPEC §7.4, §12.4,
#150). `Editor.transact` takes `{ op: "insertRow", at, below }`,
`{ op: "deleteRow", at }`, `{ op: "insertColumn", at, right }` and
`{ op: "deleteColumn", at }`, where `at` is a byte in a row of a grid's
pipe rows. A row is written in the table's columns and the table's rows are
aligned again; a column is written in every row, `---` in the header's
rule, and in `column-tracks` (a count, or `auto` in an array of tracks).
They refuse a byte outside a table row, a header rule, a row a loop,
function or binding writes, and a column of a table with `rows:`, merged
cells, cells outside its rows or rows of different lengths.

## 0.2.27

Adds margin notes on the page view (SPEC §7.6, §12.4, #150).
`Pages.marginColumn(page)` answers the margin column of a page's master as
`{ x, y, width, height }`, or `null` where it has none.
`Project.addNote(pages, page, x, y, kind)` answers the `insertElement` of
an empty `sidenote` or `marginfigure` (`kind`) after the last word of the
body line nearest a click in the margin column, and
`Project.moveNote(pages, element, page, x, y)` two `editSource` operations
that take a margin note's call out, with a label written after it, and
write it after the last word of the body line nearest the point, each as
`{ path, ops }`; `Project.noteAnchor(pages, page, x, y, element?)` answers
where that is, as a caret `{ x, y, height }`, and with the dragged note's
`element` only where its drop would move it. A body line is one in the
page's body, showing no artifact, of markup outside headings, figures,
captions, notes, raw text, strings, maths, loops, functions and bindings.
They answer `null` where the click is outside the margin column or no body
line can take a note. A kind that is not a margin note, an element that is
not one written once in markup and pages of an earlier revision are
refused; a drop where the note stands already answers `null`, and a
dragged note passes over lines of other files and lines under other `#if`
branches, element calls or `#pause`s; a move after which its call would
read otherwise answers `null` too. Lines are ranked by their distance down
the page, then across it. Breaks nothing.

## 0.2.26

Adds what a screen reader says of a formula a maths editor has open (SPEC
§12.4, #155, #164). `Project.formulaSpeech(target, variant, version, path,
at)` answers the speech of the innermost formula written around byte `at`
of `path`, as that build shows it, in the words and the language the
accessible mirror speaks it in (`folio_math::speech`), or `null` where the
build shows no formula there. Breaks nothing.

## 0.2.25

Adds the page view of what a variant hides (SPEC §12.4, #153, D-153-1).
`Project.ghostPages(target, variant, version)` and its promise
`Project.ghostPagesAsync(…, signal)` answer `Pages` as `pages` does, laid
out with what `display: none`, `display: hidden`, `display: space`
(the answer in place of its space) and variant conditions leave out kept
where it stands and painted at 35% of its opacity, counted
nowhere: numbers and references are the variant's own. They are an
editor's view, never an output. `Project.ghostSourceAt(target, variant,
version, page, x, y)` answers what `sourceAt` answers, for a point of those
pages. Breaks nothing.

## 0.2.24

Adds choosing what the step editor edits from the page view (SPEC §10.7,
§12.4, #150, #154). `Project.selectableAt(pages, page, x, y, anywhere)`
answers the element a click at a point of a page chooses: an input or
another dynamic element whose reserved box holds the point, and with
`anywhere` (an Alt-click) the live region around the innermost block
there, as `{ element, name, path, range: { start, end } }`, the bytes its
call is written at; `null` where it chooses nothing. Pages of an earlier
revision are refused. Breaks nothing.

## 0.2.23

Adds comments on documents (SPEC §12.5, #173), written in the sources as
remarks (`/*? … */`, a passage as `/*{…}? … */`; notes are Folio markup), which no build prints: `Project.comments(path)` lists
a source's comments, each with the bytes it is on, its quote and its
replies; `commentEdits(path, change)` answers the text edits that add,
answer, resolve, change or remove one, which the host applies through its
`Editor` (`editSource`); `exportComments(on)` has DOCX builds write them as
Word comments. `Pages.find(path, start, end)` gives the parts of the pages
that show a source's bytes, where a viewer draws a comment. Breaks nothing.

## 0.2.22

Adds where each node of a page's mirror is written (SPEC §12.4, #164), so
an editor can say which node holds the caret: `Project.pageMirror`'s nodes
carry `place`, `{ path, start, end }`, the file and the bytes of the
syntax node of the node's element, or `null` for text no element holds.
Breaks nothing.

## 0.2.21

Adds float handles on the page (SPEC §12.4, "Editing objects", #150).
`Pages.floatTargets(page, element)` answers the places on a page where a
float may be dropped, `[{ set, x, y, width, height }]`: a line at the
body's top (`[["placement", "top"]]`) and foot (`bottom`), the left and
right halves of the body beside it (`[["placement", "wrap"], ["side",
"left"]]`); none for an element that is not a float. `Project.formatFloat(pages, element,
set)` answers the change that sets those properties on the float, one
replacement per file as `formatElement` answers: layout hints on its call
in local mode (`placement: "top"`), its id rule in the overrides sheet in
strict mode. `Project.resizeObject(pages, element, page, width)` sets the
`width` of an image or a drawing to `width` points on that page, written
as a whole percentage (5% to 100%) of the box around it, its parent's on
the page or else the body's. Pages of
an earlier revision are refused. Breaks nothing.

## 0.2.20

Adds what an editor needs for accessibility and export (SPEC §12.4,
"Accessibility and platforms", #158). `Project.pageMirror(target, variant,
version, page)` answers the accessible mirror of a page of a PDF or live
build: the nodes of the document's semantic tree that hold what the page
shows, in reading order, `[{ role, level, kind, text, children }]`, `role`
one of `title`, `section`, `heading`, `paragraph`, `list`, `item`, `label`,
`caption`, `note`, `code`, `formula`, `figure`, `group`, `table`, `row`,
`header-cell` and `cell`, `level` a heading's and `kind` a list's
(`bulleted`, `numbered`, `terms`); formulas and images in a line read as
their text where they stand, a list item's marker is its own text, and
text no node holds (a page's header and footer) comes last; `null` where
the page does not exist or the build lays out no pages.
`Project.outputPath(target, variant, version)` answers the file a declared
build writes, relative to the project, as `[output] path` names it, or
`null` where it writes none; it throws for a build the manifest does not
declare. Breaks nothing.

## 0.2.19

Adds block drag on the page (SPEC §12.4, #150). `Project.dropBlock(pages,
dragged, target)` answers where a block the page's handles dragged lands
when it is dropped on a snap target (both element indexes of `pages`):
`{ path, ops }`, the file and the `moveBlocks` operation that moves the
block's lines there (`{"op": "moveBlocks", "first": a, "last": b, "to": c,
"after": false}`, the blocks starting at `first` through the one starting at
`last` moved before, or after, the block starting at `to`, re-indented to
its place), or `null` where no move writes the drop. Pages of an older
revision than the project's are refused. `Pages.elementOf("node:instance")`
gives the element index of an overlay mark's instance. Breaks nothing.
## 0.2.18

Adds graphic editing (SPEC §9.6, §12.4, #156). `Project.graphic(target,
variant, path, at)` answers the drawing written around byte `at` of a
content file as the build lays it out, or `null`: `{ path, call, page,
frame, origin, unit, grid, parts }`, `frame` its box on its page (`{ x, y,
width, height }` in points), `origin` where its point `(0, 0)` stands,
`unit` the length of its units along `x` and `y` in points (`y` grows
upwards), `grid` the grid drags snap to in its units (a component's
snapping grid around it, else a tenth of a unit), and each part `{ element,
classes, label, call, geometry, outline, closed, labelBox, points,
movable, rules }`: its outline and label box on the page, each point it
writes `{ at: [x, y], page: { x, y }, range, draggable }`, and `rules`,
the rules of the project's stylesheets that style it, highest priority
first (`{ selector, path, range, properties }`). `Editor.graphicEdit(project, path, label,
op, group)` makes one drag as a transaction and answers the editing event:
`{ op: "setPoint", point: { start, end }, x, y }` writes new coordinates
for a point written as two numbers, and `{ op: "move", call: { start, end
}, dx, dy }` moves every point of a primitive. `Project.graphicLabel(target,
variant, path, at, part, x, y)` answers the change that sets the part's
`label-position` to where its label was dragged, `{ files, label }` as
`formatElement` answers it: a local override in local mode, an id rule of
the overrides sheet in strict mode. Breaks nothing.

## 0.2.17

Adds what an editor's step strip asks of the core (SPEC §10.7, §12.4,
#154). `Project.deckSteps(target, variant)` answers each slide of a build
with its steps: `[{ index, place, steps, transition, controls }]`, each
control `{ kind, place, steps, first, spec, entrance, exit, emphasis }` in
document order, its kind `pause`, `paused`, `only`, `uncover`, `steps`,
`alert` or `reveal`, `spec` where its steps are written as a string (`{
field, range, text }`), its effects as a stylesheet writes them; `null`
for a build without slides. `Project.moveStep(target, variant, path, byte,
end, to)` answers the change that moves the control written there to
start at step `to`, keeping the shape of its steps (`2-4` to 3 is `3-5`),
and `Project.setSteps(.., steps)` the change that writes its steps; a
pause, what follows one and a revealed item are refused.
`Project.liveSamples(target, variant, path, byte, end)` answers a live
region's samples, `{ region, written, samples, params }`, each sample an
array of `[name, value]` pairs as written, and `Project.setSamples(..,
samples)` the change that writes others, or takes them away with `[]`.
Each change is `{ files: [{ path, range, text }], label: null, undo }`,
which a host makes as an `editSource` operation, as it makes a style
edit's; the core changes nothing. Effects are set with
`Project.formatElement` on the control's element. The inputs' controls
declare their fields' words for the inspector's forms. Breaks nothing.

## 0.2.16

Adds the transaction operations of the page view's shortcuts (SPEC §12.4,
#150): `toggleEmphasis` (`{"op": "toggleEmphasis", "range": {"start": a,
"end": b}, "style": "strong" | "emph"}`, strong or emphasised text toggled
over a range, or the word around an empty one, written as `*..*` and
`_.._`, or as `#strong[..]` inside a word), `setBlockKind` (`{"op":
"setBlockKind", "at": n, "kind": "paragraph" | "heading" | "list" | "enum",
"level": 2}`, the block whose first paragraph holds `at` made that kind)
and `indentItem` (`{"op": "indentItem", "at": n, "outdent": false}`, a list
item nested under the item before it, or lifted out with `outdent`).
Breaks nothing.

## 0.2.15

Adds the DOCX outline for an editor's target views (SPEC §12.4, #153).
`Project.docxOutline(variant, version)` answers `{ paragraphs: [{ style,
text, depth, source }], styles: [{ id, name, basedOn, reused }] }`: each
paragraph of the Word document the variant's DOCX build writes, in order
(those of table cells and anchored text boxes where they stand, `depth`
one more inside each), with the id of the Word style it receives, its text
and where it is written (`{ path, start, end }`, bytes of the source, or
`null`); and the styles they name, by the names Word shows, `reused` where
the document's Word template defines the style. It is read from the
document the writer writes, so it matches the export's style mapping. It
answers `null` where the build makes no document.

## 0.2.14

Adds what an editor's source pane asks of the core (SPEC §12.3, §12.4,
#157). `Project.definition(path, byte)` answers where what is written there
is defined, as the language server's go-to-definition does: a list of `{
kind: "source", path, range }` and `{ kind: "schema", name, text }`, the
schema page of an element no file declares, in Markdown.
`Project.rename(path, byte, to)` answers the edits that rename the label
written there, `{ from, to, files: [{ path, edits: [{ range, text }] }] }`,
which a host makes as `editSource` operations of its `Editor`, and throws
with why where it cannot (a name in use, not a label); it changes nothing.
`Project.sourceAt(target, variant, version, page, x, y)` answers *Edit
source* from the pages: what page `page` shows at `x`, `y` (points from its
top-left corner), `{ class, node, call, definition, jump }`, its class
`literal`, `instance` or `generated` and each place `{ path, range }`,
`jump` where the source pane opens to edit it; `null` where nothing of a
source is drawn there. Breaks nothing.

## 0.2.13

Adds structural editing of formulas to `Editor` (SPEC §12.4, #155):
`mathFormula(path, at)` answers the formula around byte `at` of an open
buffer, `{ range, tex, display, slots, stops, lines }` (each slot `{ kind,
range, parenthesised, parent, structure, depth, function }`, each stop a
caret `{ slot: { start, end }, at }`), or `null`; `mathEdit(project, path,
label, op, group)` makes one operation as a transaction and answers `{
event, caret }`, the editing event and the caret after it. The operations:
`insertFormula` (`at`, `display`), `insertText` (`caret`, `text`), `insert`
(`caret`, `structure`: `{ kind: "fraction" | "root" | "group" | "quantity"
}`, `{ kind: "call", name, args }` or `{ kind: "matrix", rows, columns }`),
`attach` (`caret`, `script`: `"superscript"` or `"subscript"`), `wrap`
(`caret`, `range`, `structure`), `unwrap`, `tidy`, `lineBreak` and
`alignPoint` (`caret`), `delete` (`caret`, `range`) and `setLabel` (`at`,
`line`, `label`, `null` to remove it). Breaks nothing.

## 0.2.12

Adds inspector forms and the insert menu from element schemas and the
components' editor affordances (SPEC §3.2, §12.4, #151).
`Project.inspectorForm(target, variant, path, byte, end, lang)` answers the
form that edits the element `inspect` finds: `{ fields, handles, grid }`,
each field `{ name, label, help, widget, type, default, required, written
}` with `widget.kind` one of `number` (with `spinner`, `min`, `max`,
`step`), `slider`, `toggle`, `choice` (with `choices`), `text`, `content`
(with `multiline`), `label`, `source` and `hidden`, its label and help in
language `lang`. `Project.insertMenu(lang)` answers the insert menu: the
elements a call can make, each once, and the components' ready-made
entries (a question with two parts), each `{ label, detail, entry,
element, kind, fields, body, required, shape }`, the `element`, `fields`
and `body` of an `insertElement` operation. The `setField` operation now
also replaces a value a call gives by position (`#image("a.png")`, a
figure's caption after its body). Breaks nothing.

## 0.2.11

Adds style editing for an editor's style panel and master editor (SPEC
§5.4, §5.5, §12.4, #152). Each edit answers with a change, `{ files: [{
path, range, text }], label }`, one replacement per file of the text the
project holds, which a host makes as an `editSource` operation of its
`Editor`, and changes nothing itself. `Project.stylesheets()` lists the
project's stylesheets and `Project.styleRules(path)` the rules of one, with
their declarations and the bytes of each value. `Project.setDeclaration(rule,
property, value)` sets a property in a rule (`{ path, start }`, or `{ path,
selector, scopes }` for the last rule of that selector or a new one at the
end of the sheet), or takes it away with `null`, keeping the sheet as
written. `Project.elementStyle(target, variant, path, byte, end)` answers,
for the element `inspect` finds (the heading where a section starts with
it), its rules in the project's sheets, the new rules a panel can offer,
and `formatting`: `overrides`, `id-rule` (with `sheet`) or `classes-only`.
`Project.formatElement(target, variant, path, byte, end, property, value)`
formats that element alone as the project's mode says: a tracked override
on its call in local mode, an id rule in the overrides sheet in strict mode
(with a generated label where it has none), and a refusal in strict mode
without one. `Project.promote(path, byte, to)` moves a local override into
an id rule (`{ kind: "id" }`) or a class rule (`{ kind: "class", name,
sheet }`) as `folio promote` does, refused where any PDF build's pages
would change; its check makes the edits and takes them back, so it releases
open decks as an edit does. `Project.masters()` lists the page masters with their
headers and footers, the slide masters with their placeholders and the
slide layouts, and `Project.setMasterProperty(sheet, master, property,
value)` sets a property of one (`{ kind: "page", master, part }`, `{ kind:
"slide", name, placeholder }`, `{ kind: "layout", name }`), making a new
named page master or slide master where none exists. Breaks nothing.

## 0.2.10

Adds the transaction operations `joinBlocks` (`{"op": "joinBlocks", "at":
n}`, the block whose text starts at `at` joined to the one before it, as
Backspace at a block's start) and `deleteRange` (`{"op": "deleteRange",
"range": {"start": a, "end": b}}`, a selection deleted across the elements
it reaches into, their syntax kept balanced) for `@folio/editor` (SPEC
§12.4, #141). `compose` deletes the range it replaces as `deleteRange`
does, and refuses one that would break the file's syntax. Breaks nothing.

## 0.2.9

Adds spell checking for editors (SPEC §12.4, #148): `Project.spelling(target,
variant, version)` and `Project.spellingAsync(target, variant, version,
signal)` answer the misspelled words of a build's text, each `{ path,
start, end, word, lang }`, by the dictionaries of their languages (British
and American English and Polish built in), off the typing path: a host
asks once it has shown an edit's pages, and an edit cancels the promise.
`Project.suggest(lang, word)` answers the dictionary's suggestions, best
first, and `Project.correction(misspelling, suggestion)` the operations of a
transaction on the misspelling's file that makes one, as `Editor.transact`
takes them, refusing a misspelling the file no longer has at its bytes.
`Pages.overlay` and `Pages.overlaySvg` take `misspellings` (`{ path, start,
end }`) in their request and mark each with a squiggle. Breaks nothing.

## 0.2.8

Adds `Typing.caret(project)` (SPEC §12.4, #147): the caret map of the page
the fast path set again for the last keystroke read, in the form
`Pages.caret` has, its stops at page 0 and at byte offsets of the source
with the edit made (`null` where there is none), so that an editor moves the
caret over the new text before the full layout. A host asks for it once the
page is shown. Breaks nothing.

## 0.2.7

Adds what an editor's panels ask of a project (SPEC §12.3, §12.4, #1389),
each a plain object with byte offsets in the sources' UTF-8 text:
`Project.complete(path, byte)` and `Project.hover(path, byte)` answer
completion and hover as the language server does;
`Project.inspect(target, variant, path, byte, end)` the element of a build
at a byte, or innermost around bytes `byte` to `end` (an element's own range
chooses that element), with its schema's fields and the values its call writes, its classes,
its body, its node id for edit operations and the elements around it;
`Project.styles(target, variant, path, byte, end)` its computed style with the
declaration that sets each property and those it overrides, as the language
server's `folio/styles` answers; and `Project.insertable()` the elements a call
can make, for an insert menu. Breaks nothing.

## 0.2.6

Adds `Typing` (SPEC §12.4, #147), the typing fast path of one build:
`new Typing(target, variant?)`, `settle(project)` after each full compile,
`typeText(project, path, start, end, text)`, which answers `{ page, list,
optimal, slow }` (the page the fast path set again and its encoded display
list, or `slow`, why the edit takes the full path) without changing the
project, `commit(project)`, which makes that edit to the project for a
host that does not make it through an `Editor` (`null` where the source
changed since), and `discard()`, which drops it. A keystroke read must be
in the project, or dropped, before the next `typeText` or `settle`. Breaks nothing.

## 0.2.5

Adds what Folio Studio's page view needs beside a build's pages (SPEC
§12.4; #140, #145): `Project.check(target, variant, version)` answers `{
hasErrors, diagnostics }`, a build's diagnostics as `folio check` shows
them, without writing its output and also where the build fails before
layout and has no pages; `Pages.figure(hash)` answers a vector figure the
pages show, by the content hash `@folio/viewer`'s figure loader is given,
as SVG, as the preview's `/figure/` does; `Pages.fonts` is a key of the
faces the lists' font ids name, which changes when an id may name another
face, so that a viewer knows to drop its glyphs and figures. Breaks
nothing.

## 0.2.4

Adds input-method composition to `Editor` (SPEC §12.4, #141), for
EditContext: `compose(project, path, start, end, text)` puts the text an
input method is composing in place of bytes `start`..`end` of the text as
it was before the composition began, as a provisional transaction outside
the history, each call taking back the last; `endComposition(project,
path, label, commit, group?)` commits it as one transaction, merged into
`group`'s last step like typed letters, or takes it back. Both answer the
editing event, whose state gains `composing`. While a composition is in
progress, `transact` and `save` refuse, and `undo`, `redo` and a reload
take it back first. Breaks nothing.

## 0.2.3

Adds editors' handles and marks over a build's pages (SPEC §12.4, #144):
`Pages.blockAt(page, x, y)` answers the innermost element whose box holds a
point, by its index among the pages' elements, and `Pages.element(index)`
its `{ name, parent, ancestors, span }`. `Pages.overlay(page, request)`
answers the marks to draw over a page as an overlay message of
`folio-render`'s wire format, which `@folio/viewer` decodes and draws, and
`Pages.overlaySvg(page, request)` the same marks as an SVG document as
large as the page; the request names the active `block` (its outline and
name, its ancestors' breadcrumb anchors and its drag grip), the `dragged`
element (where it may be dropped), whether to mark what the build's local
`overrides` style, and `diagnostics` to mark at bytes of project files.
Breaks nothing.

## 0.2.2

Adds a build's pages for editing (SPEC §12.4, #143): `Project.pages(target,
variant, version)` and `Project.pagesAsync(target, variant, version,
signal)` answer a `Pages` of a `pdf` or `live` build, with `lists`, each
page's display list and span map in `folio-render`'s wire format, `sizes`
in points, `caret`, the caret map as data (`{ paths, lines, stops,
segments }`, lengths in points, as `folio::caret::CaretMap::to_json` writes
it), so that an editor moves the caret on its side at every key, and
`revision`, the project's revision they were made at, which every change
of the project raises. `Pages.glyphs` and `Pages.font` answer as `Deck`'s.
Breaks nothing.

## 0.2.1

Adds portable copies of a project for AI coding agents (SPEC §12.1, #1388):
`Project.exportPortable()` answers `{ zip, files, notes, record }`, a copy
the command line builds as it is, with served packages and packages outside
the project declared by their paths in the copy, and the export's record,
JSON the host keeps; `importPortable(zip, record)` and
`importPortableFiles(files, record)` check an agent's copy (every build in
every version, the leak check on each) and answer `{ ok, report, files,
packages }`, `report` the JSON document of `docs/agents.md`, `files` the
project as the host keeps it, its declarations put back, and `packages` the
served packages' files with whether each changed and whether the export
copied it. `version()` gains `commit`, the commit the addon was built from
when `FOLIO_COMMIT` named it, or `null`. Breaks nothing.

## 0.2.0

Adds `PresentSession.goToLabel(label)` (#1383): moves to the first step of
the slide a label names, a `#slide`, an element on one or a deck section's
heading, so that a host that composes a deck from many sources jumps by
the labels its sources carry. Adds `Deck.goToLabel(label)`, as
`PresentSession`'s, and a deck opened again after an edit with its session
kept: `Project.reopen(deck)` and `PresentSession.reopen(project)` open it
at the project as it stands, in place; the dynamic elements and `#animate`
timelines the edit keeps, known by node identity, keep their state, and
the session stays on the slide it showed, found by its element's node
identity.

Breaks `Editor.autosave`: it answers `{ saved, failed }` in place of the
paths saved, and a buffer it cannot save no longer stops the others nor
throws. `saved` is the paths saved and `failed` each buffer that was due
and could not be saved, as `{ path, message }`; such a buffer stays
modified, so the next autosave tries it again (#1462).

## 0.1.4

Adds calls off the JavaScript thread, each a promise that an
`AbortSignal` or an edit of the project cancels: `Project.compileAsync`,
`compileAllAsync` and `deckAsync`. A cancelled promise rejects with an
error whose `code` is `Cancelled`; a pending promise leaves the project
free to edit. Adds the export report of DOCX and PPTX builds as
`Built.report` (a JSON object, as the diagnostics document's `export`
writes each), the deck manifest (`Project.deckManifest`), and, on
`Deck`, live regions and `#animate` drawings painted by `painted()`,
`regionsDue()`, `animations()`, `animationFrames(id, times)` and
`isLaidOut(slide)`, and glyph masks for `@folio/viewer`'s
`GlyphRequest` on `Deck` and `PresentSession` (`glyphs(font, size,
["id.sub", …])`, the message the preview's `/glyphs/` answers with). A deck now lays its slides out on demand: when it
opens, the first two and those its dynamic elements, animations and live
regions stand on; around the slide the session shows as it moves; and
any slide `step` or `thumbnail` asks for. A deck the project changed
since still answers for the slides it holds, and fails for the others
with "open the deck again". Breaks nothing.

## 0.1.3

Adds a project kept in the host's own store (SPEC §12.4, #1386) and
packages the host serves (SPEC §3.2, #1387). A store is any object with
`paths()`, `read(path)`, `write(path, bytes)` and `remove(path)`, which
the addon calls synchronously during the call it is given to; `Project.open(store)`
(a static factory, so not in the recorded surface, which lists prototypes)
reads a project from one, and `load`, `update` and `save` keep the project
in step with it. `MemoryStore` is a store in memory, and
`MemoryStore.snapshot(store)` (static) copies any store. `Editor.save`,
`autosave` and `storeChanged` follow §12.4's saving rules over a store.
`Project.serve`, `served`, `updateReport` (the pages, slides or documents
of every build and version a new version of a package changes) and
`lockComponents` (the new `folio.lock`) serve packages. Breaks nothing.

## 0.1.2

Adds `Editor` (SPEC §12.4, #141): buffers on a `Project`'s sources
(`open`, `close`, `text`, `state`, `saved`), transactions of operations
given as plain objects (`transact`, with an optional undo group), and
`undo` and `redo`. Each call that changes text answers with the editing
event: the edits made and the buffer's state. Breaks nothing.

## 0.1.1

Adds `PresentSession` (#1381): a presentation session a host drives, with
navigation, the start and pause keys, host clock ticks, pointer input
mapped from a window's box, paint times against the frame budget, audience
and presenter states and the live leak check. Breaks nothing.

## 0.1.0

The first versioned API: `Project` (manifest, lockfile, sources, files and
fonts in memory; builds, `compile`, `compileAll`, `deck`, `pin`,
`compilerVersion`), `Deck` (outline, step display lists, thumbnails, fonts
and a runtime session), `version()` and `compatible()`.
