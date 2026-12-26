# Diagnostics as JSON

`folio build --diagnostics json` writes one JSON document to standard error when the command ends, in place of the source excerpts and the `wrote …` lines it writes by default (SPEC §12, §12.1). `folio check --diagnostics json` writes the same document: the diagnostics that `folio build` would report, and each build it checked with the status `"checked"` and no path, as a check writes nothing. `folio fmt --diagnostics json` writes it too, in place of the `formatted …` lines: its diagnostics (with `--check`, an error with the code `unformatted` and a fix for each file that is not formatted), no builds, and the files it rewrote in `formatted`. Apart from the cases below, standard error then holds that document and nothing else, so a program can parse all of it. The exit status is the same as without the flag.

Some messages are still plain text, with no document or before it:

- Arguments that do not parse, and commands or flags that are not supported yet, end with a plain message and exit status 2.
- Handing the build to the compiler version that `folio.toml` pins (SPEC §2.4) happens before the arguments are read. A failure to run that version ends with a plain message and exit status 1. A warning that the pinned version has an unfixed security problem is plain text before the pinned version's own output.
- A crash of the compiler (exit status 101) writes no document.

A reader that closes standard error before the document ends, as `head` does, gets what it read; the command writes nothing more and exits with the status it would have had.

## Version 1

```json
{
  "version": 1,
  "diagnostics": [
    {
      "severity": "error",
      "code": null,
      "message": "unclosed delimiter",
      "location": {
        "path": "main.fol",
        "bytes": { "start": 3385, "end": 3386 },
        "start": { "line": 56, "column": 5 },
        "end": { "line": 56, "column": 6 }
      },
      "related": [],
      "hints": [],
      "fixes": [],
      "builds": [
        { "variant": null, "version": null, "target": "pdf" }
      ]
    }
  ],
  "builds": [
    { "variant": null, "version": null, "target": "pdf", "path": "out/main.pdf", "status": "skipped" }
  ]
}
```

### The document

| Field | Type | Meaning |
| --- | --- | --- |
| `version` | integer | The version of this shape: `1`. |
| `diagnostics` | array of diagnostics | Every diagnostic of the command, in the order the terminal would show them. A diagnostic that several builds report appears once. |
| `builds` | array of builds | The builds that were compiled or checked, in the manifest's order, each once. It is empty when the command stopped before compiling, for example because the manifest has errors, and always from `folio fmt`, which builds nothing. |
| `overrides` | array of overrides | Only from `folio check --report overrides`: the local overrides of the builds it checked (SPEC §5.4), each once, by file and position, the weakest form first where several start at one place. Left out without the flag, and when no build was checked, as when the manifest has errors. Decision recorded: D-69-1 = A. |
| `export` | array of export reports | Only from `folio build --report export` and `folio check --report export`: the export report of each DOCX and PPTX build without errors, whose file was written (or, from `folio check`, would be: a check writes it in memory), in the order of `builds` (SPEC §2.5, §11.2). PDF and live builds have none. Left out without the flag, and when no build was run, as when the manifest has errors; empty when no chosen build is a DOCX or PPTX build. |
| `formatted` | array of strings | Only from `folio fmt`: the files it rewrote, relative to the project directory with `/` between directories, in path order. Empty with `--check`, which rewrites nothing, and when every file was formatted already. A file that a link leads to is listed once, under the first path that reaches it. Compilers before the field was added leave it out, so a missing field means the files are not known, not that none was rewritten. |

### An override

| Field | Type | Meaning |
| --- | --- | --- |
| `form` | string | `"id-rule"` (a rule for a label in the overrides stylesheet), `"scoped-rule"` (`#rule`), `"hint"` (an element's layout hints), `"override"` (its `override` field) or `"styled"` (`#styled`). |
| `location` | location or `null` | Where it is written: the rule, or the element whose fields hold it. A location as diagnostics have them. |
| `element` | string | The element it styles (`"figure"`, `"exam.question"`), or a rule's selectors as written (`"#{fig:ball}"`, `"question > answer"`). |
| `label` | string or `null` | The label of the element it styles, if it has one. |
| `properties` | array of strings | The properties it declares, as written (`"space-before"`, `"multicol.columns"`). |
| `scope` | string or `null` | The variant or target it is limited to: the name after `@` of a field (`"markscheme"`), or a scoped rule's scopes (`"variant markscheme"`, `"target pptx"`). |

### An export report

| Field | Type | Meaning |
| --- | --- | --- |
| `variant`, `version`, `target` | as in a build | The build whose file it reports on: `"docx"` or `"pptx"`. |
| `items` | array of items | What the file could not say as Office says it, each once, in the order the writer first met it. |
| `coverage` | object | Only for a PPTX build with a slide that has more than one step or animates: the deck's animation coverage in sum (#127), the totals of its `"animation"` items: `slides` (the slides with an item), `powerpoint_slides`, `steps`, `clicks`, `effects`, `slides_with_effects`, `swaps`, `splits`, `motions`, `flipbooks`, `timed`, `interactive`, `frame_slides`, `samples`, `transitions` (the slides with one) and `still` (what PowerPoint does not play), each a number. Left out otherwise. |

Each item has a `kind`, and the fields of its kind:

| `kind` | Fields | Meaning |
| --- | --- | --- |
| `"unsupported"` | `property`, `element`, `count`, `location` | A property Office cannot express, which the file leaves out: its name as stylesheets write it (`"baseline-grid"`), the element it was set on, how many times it was left out, and where it was first met with a known source, a location as diagnostics have them, or `null`. |
| `"direct"` | `property`, `element`, `reason`, `count`, `location` | A property written as direct formatting rather than through a style, with why: `"content-override"` (a local override in content, SPEC §5.4), `"no-style-equivalent"` (Word styles cannot hold it: anchors, table widths, section settings, a paragraph's numbering) `"no-export-name"` (the element that sets it has no `export-name`, so no style of its own; giving it one makes the formatting a style), `"fixed-place"` (the file holds the place Folio's layout gives the content, which does not follow edits: `align-content` where Office has no setting for it, SPEC §11), `"fitted-to-slide"` (the content is taller than the room on its PowerPoint slide, so the file has it smaller: a graph's `width`, SPEC §11.3) or `"fixed-text"` (Office has no property for it, so the file holds the text it shows, which does not follow edits: `text-transform: lowercase`, a slide count). The other fields as for `"unsupported"`. |
| `"style"` | `name`, `styles`, `origin`, `id`, `based_on`, `differences` | Where one of a Word document's styles landed (the mapping report, SPEC §11.2): its name, what it styles (`"paragraph"`, `"character"` or `"table"`), `"folio"` when Folio defines it or `"template"` when the `docx-template`'s style of that name is reused, its id in the file, the id of another style it is based on or `null`, and its differences as stylesheets name the properties: for Folio's own style, those it records beyond its base; for a reused one, those whose values in the stylesheets differ from the template's, which the file shows as the template has them. |
| `"picture"` | `element`, `reason`, `count`, `location` | A drawing asked for as editable shapes (a backdrop, SPEC §5.3, or `export-as: native`, §9.4) and written as its picture, because it holds something the shapes writer cannot express: the drawing's element, or the element whose backdrop it is, why (`"a label holding an image"`), how many drawings, and where the first was met, as for `"unsupported"`. |
| `"from-pages"` | `element`, `count`, `location` | A block decoration (SPEC §5.3) that a Word file draws as Folio's pages set it (§11.2, D-1241-1): a frame per slice of the element's box, sized and broken where Folio breaks it and anchored at its paragraphs, so it follows Folio's page breaks and can drift from the text after edits in Word. The decorated element, how many blocks of it, and where the first was met, as for `"unsupported"`. |
| `"fixed-lines"` | `element`, `count`, `location` | Text laid over ruled lines (`display: overlay`, SPEC §6.3) that a Word file holds as a paragraph for each line, so that each stands on its rule (§11.2, D-1327-1): its words do not wrap again after edits in Word. The element, how many blocks of it, and where the first was met, as for `"unsupported"`. |
| `"grid"` | `reason`, `holds`, `ungrouped`, `location` | A grid a PowerPoint file holds as shapes, a text box for each cell where Folio sets it, not as a table (SPEC §11.3, `pptx-grid`), one item per grid: `"content"` when a cell holds what a PowerPoint table cannot, whose element `holds` names (`"image"`, `"math"`), or `"asked"` when `pptx-grid: shapes` asks for shapes, `holds` then `null`; whether its cells are shapes of their own rather than one group, because a step changes what the grid holds and PowerPoint plays no effect on a part of a group; and where the grid is, as for `"unsupported"`. |
| `"placed"` | `element`, `count`, `location` | An inline element's box (SPEC §7.2) that a PowerPoint file draws as a shape behind its text where Folio's layout of the slide sets it, because a run cannot have a border (§11.3, D-1631-2): slide text does not break again unless it is edited, so the shape stays behind its text until then. The element, how many boxes of it, and where the first was met, as for `"unsupported"`. |
| `"over-text"` | `element`, `count`, `location` | A picture among words, such as an icon (SPEC §7.2), that a PowerPoint file places over the slide's text where Folio's layout of the slide sets it, with a space of its width kept in the text, because a run cannot hold a picture (§11.3, D-1642-3). It stays there until the text is edited. The element, how many pictures of it, and where the first was met, as for `"unsupported"`. |
| `"font"` | `family`, `embedded` | A font family the file uses, and whether the file embeds it; one that is not embedded is one the file's recipients need. |
| `"animation"` | `slide`, `powerpoint_slide`, `title`, `steps`, `slides`, `clicks`, `effects`, `swaps`, `splits`, `motions`, `flipbooks`, `timed`, `interactive`, `frame_slides`, `samples`, `transition`, `still`, `location` | How PowerPoint plays one slide of a PPTX build (SPEC §11.3, #127), for each slide with more than one step, a transition, or a continuous animation, dynamic element or live region, after the writer's items: the slide's number in the deck from 1 (as its PDF step pages number it), the number in the PowerPoint file of the first slide it makes, which the splits, frame slides and sample slides of the slides before it move on, its title's text or `null`, its steps, the PowerPoint slides it makes, the clicks of its build sequences, its native effects as objects of `class` (`"entrance"`, `"exit"` or `"emphasis"`), `preset` (PowerPoint's name: `"Appear"`, `"Fade"`, `"Wipe"`, `"Fly In"`, `"Zoom"`, `"Disappear"`, `"Fly Out"`, `"Wheel"`, `"Change Font Color"`, `"Line Color"`, `"Bold Reveal"`, `"Grow/Shrink"` or `"Pulse"`) and `count`, a swap's two halves among them, the swaps, each PowerPoint slide of its steps after the first (a step that starts a slide of its own, or a part `slide-overflow` splits off) as objects of `step` (the step it shows), `reason` (`"moved"`, `"partial"`, `"unsupported"`, `"still"`, `"overflow"` or `"samples"`) and `object` (what the step planner split for, such as `"the body"` or ``"a shape of `draw`"``, or `null`), its motion paths, flipbooks on one slide, the dynamic elements it plays by time (`timed`) and by clicks on them (`interactive`), flipbook frame slides and live-region sample slides, its transition by PowerPoint's name (`"Cut"`, `"Fade"`, `"Wipe"`, `"Cover"` or `"Zoom"`) or `null`, what PowerPoint does not play as objects of `element` and `reason`, animations first, then dynamic elements, then live regions, each in document order (`"start"`, an animation or dynamic element that starts other than on a step; `"clicks"`, a dynamic element that a click after its start would end; `"figures"`, one that plays, with what counts its time, such as its figures, as it starts until the end; `"restyled"`, an element that a dynamic element's states restyle in a way PowerPoint does not play, shown as the static state has it; `"final-state"`, an animation shown in its final state, or a dynamic element that a step changes, shown as it starts; `"fallback"`, a dynamic element's static fallback, or its static state where neither a clock nor clicks on it bring it to an end; `"live"`, a live region's static rendering), and the `#slide` element's location. |

New kinds, new fields of `coverage`, and new values of `reason`, `styles`, `origin`, `class` and `preset`, may appear without a change of version.

### A diagnostic

| Field | Type | Meaning |
| --- | --- | --- |
| `severity` | `"error"` or `"warning"` | An error stops the build's output from being written. |
| `code` | string or `null` | The lint or check that reported it, such as `"override-literal"`. |
| `message` | string | What is wrong. |
| `location` | location or `null` | The source it is about; `null` when it points at no file. |
| `related` | array of `{ "location", "message" }` | Other source that explains it, each with what it has to do with the diagnostic. |
| `hints` | array of strings | How to fix it. |
| `fixes` | array of `{ "title", "edits" }` | Quick fixes. Each edit is `{ "location", "replacement" }`: replace the source at `location` with `replacement`. The edits of a fix do not overlap. |
| `builds` | array of `{ "variant", "version", "target" }` | The builds that report it, in the order of the document's `builds`, each with the fields of a build that name it. A diagnostic in a file that several builds read lists each of them; one that only the mark scheme reports lists only the mark scheme's builds. Empty for a diagnostic that no build reports, which the command found itself: an error of the manifest or the lockfile that stops every build, the compiler pin, a variant the manifest does not declare, and every diagnostic of `folio fmt`. Decision recorded: D-601-1 = A. Compilers before the field was added leave it out. |

A related location or a fix whose span no longer resolves is left out, and so is a fix with any such edit.

### Codes

Most diagnostics have no code yet. These have one:

| Code | Severity | Reported when |
| --- | --- | --- |
| `internal-error` | error | A query panicked in a long-lived process; it has no location. |
| `namespace-element` | warning | A selector `name.` where `name` is both a component namespace and an element, so it reads as the namespace. |
| `strict-mode` | error, or warning with `--strict=report` | Formatting in a strict file's content (a scoped rule, `styled`, an element's `override`, layout hints other than the sizing hints `width` and `column-tracks`, or a field limited to a variant or target), or an id rule in the overrides sheet with `allow-overrides-sheet = false` (SPEC §5.5). At what is written. |
| `presentational-class` | warning | In strict mode, a class name that says how something looks, such as `red` or `big-text` (SPEC §5.5). At the class field's value or the class selector. |
| `override-literal` | warning | A local override in content gives a colour as a literal (`rgb("d62728")`, or `#d62728` in a scoped rule) where a stylesheet token would keep it in step with the stylesheets (SPEC §5.4). At the element, or at the colour in a scoped rule. |
| `variant-loop-differs` | error | Two variants of a numbering group have, at one location that a shared counter counts, an instance made from different items of a loop, as filtering the loop by `variant` makes them (SPEC §6.1). At the instance; filter inside the loop, or hide by `display` or `in-variant` instead. |
| `variant-shuffle-differs` | warning | A shuffle with a seed reorders a different number of items in two variants of a numbering group, as content written with `#if variant == ..` inside `#shuffle` makes them, so the variants of one version take different orders (SPEC §6.4). At the shuffle, with a related span at each item that only some variants shuffle; write such content with `#in-variant` instead. |
| `overfull-line` | warning | A line is wider than its space: no break fits. At the text the line ends with, or at the object (an inline formula or image) that makes the line overflow. |
| `underfull-line` | warning | A justified line's spaces stretch further than its badness allows (TeX's limit), or it has no spaces to stretch. At the text the line ends with. |
| `widow` | warning | A page break leaves fewer lines of a paragraph at the top of a page than `widows` asks for. At the paragraph. |
| `orphan` | warning | A page break leaves fewer lines of a paragraph at the foot of a page than `orphans` asks for. At the paragraph. |
| `broken-keep-with-next` | warning | A page break separates a block from the next despite `keep-with-next`, or the line that closes a template from the grid above it (SPEC §5.3). At the block, or the template's element. |
| `broken-keep-together` | warning | A page break falls inside a block despite `keep-together`. At the block. |
| `crosses-spread` | warning | In a two-sided document, a block with `keep-on-spread` is on pages that do not face each other (SPEC §7.1). The message names its first and last page. At the block. |
| `broken-unbreakable` | warning | A page break falls inside a block despite `breakable: false`. At the block. |
| `page-overflow` | warning | Something is taller than the space a page has for it. At what does not fit. |
| `align-point` | warning | A margin note or `wrap` float whose `align-point: baseline(<part>)` names a part it does not have in a block of its own; it stands by its own first baseline. At the note or float. Also a picture in a line with such a value: a picture has no parts, so its own baseline is used. At the picture. |
| `align-center-limited` | warning | A picture that `align: center` cannot put with its `center` at the middle of its line, because the line has no room for it there; it stands as near as fits. At the picture. |
| `page-ref-off-slides` | warning | In a build with slides, a page reference (`#ref(<l>, form: "page")`) to a target on no slide, such as a formula sheet among the handout notes: a deck has no pages, so it shows the reference's normal form (SPEC §4.5, D-1447-1). At the reference. |
| `layout-stuck` | error | A page made no progress, which only a bug in Folio's page builder causes: layout left out what it was stuck on rather than making the same page without end (#836): the content it stood at, or, at the end of the document, the first footnote carried over, else the first float waiting. At what was left out: the grid of the row or the innermost block with a place in a source, or the footnote or float. |
| `mapping-fallback` | warning | In a DOCX or PPTX build, a component's element that its component does not map to the target, exported by the generic mapping it declares instead: as its render template exports, as a picture or as its text (SPEC §3.5). Once per build, element and mapping, at the first instance exported that way. |
| `mapping-placeholder` | warning | In a DOCX or PPTX build, a component's element that its component does not map to the target and that has nothing the generic mapping can show (no template, and no content to flatten to text), so a placeholder stands in its place (SPEC §3.5). Once per build and element, at the first such instance. |
| `missing-image` | warning, error | An `image` whose file does not exist (a warning: every target shows a placeholder box with its `alt` text, SPEC §7.2), or, with `--ci`, in strict mode (but not in the preview) or for an `icon`, an error. At the path. |
| `strict-a11y` | error | With `--strict-a11y`, an image or drawing that the build shows has no `alt` text, or only spaces, in any target (SPEC §9.4, §11.1). At the element; for an image a render template places, at its `image(..)` in the template, with the first element it is shown for as a related span. |
| `leak` | error | Something written to a variant's output comes from content the variant does not show, by its provenance (SPEC §6.4): a box, glyph, image, structure element, bookmark, alternate description, destination, link or metadata entry. At the hidden content. Reported by `folio check --leaks`, and by `folio build`, `folio check` and the outputs of `folio watch` wherever the check runs without being asked: with `--ci`, in strict mode, with `[leaks] check = true`, and for a project with two or more variants in a numbering group unless `[leaks] check = false` (D-602-1). |
| `leak-text` | error | The text of an output, as a reader extracts it, holds six whole words in a row, or 30 letters and digits, of content the variant does not show (SPEC §6.4), unless it lies within a phrase of `[leaks] allow` in `folio.toml`. At the quoted words in the hidden text node, with the hidden instance as a related span where that is elsewhere; at the innermost element with a span for text with no node. Reported as `leak` is. |
| `leak-unsearched` | warning, error | The leak check could not search an output's text, or all of it: the file could not be written, or parts of a Word or PowerPoint file could not be read back (SPEC §6.4). An error for a PDF that was written and could not be read back, or not to the end of every page, so that a PDF is never passed unread. Provenance is still checked. At the document's root (PDF: the whole document). |
| `pptx-footer-unsupported` | warning | In a PPTX build, a piece of the slide master's footer `content` that a PowerPoint footer cannot show (it shows text, `field(doc.title)`, `field(doc.subject)` and `slide-number()`), a field the document does not give, or another declaration of the footer, whose look comes from the master (SPEC §11.3). At the piece or declaration. |
| `pptx-slide-size` | warning | A slide size outside the 1 to 56 inches a side PowerPoint allows: the presentation's slides are made the nearest size it allows, and what layout places on them scaled to fit (SPEC §11.3). At the slide master, or the document's root. |
| `font-look` | warning, error | Italic or bold text (a `font-weight` of 600 or more) set in a face that is neither, because no closer face of the family is pinned or, for a family only system fonts have, installed (SPEC §2.5, D-2055-1). The hint says whether this machine has one that `folio fonts lock` can add. An error with `--ci` and in strict mode, except while watching. Once per face and look, at the first text set in it. |
| `font-clash` | warning | Two packages of the project carry one face in different files; the package declared first gives it (SPEC §2.5, D-2045-1). Once per family and pair of packages, at the later package's declaration. |
| `embed-fonts` | error, warning | With `[output] embed-fonts = true`, in a DOCX or PPTX build, a face the text is set in whose licence forbids embedding it, or allows only its bitmaps (an error), or that cannot be read for embedding (a warning: the file names the font without embedding it) (SPEC §2.5). Once per face, at the first text set in it. |
| `embed-fonts-cff` | warning | With `[output] embed-fonts = true`, in a DOCX or PPTX build, a face the text is set in whose outlines are CFF (an OpenType `.otf` font), which Word and PowerPoint do not embed: the file names the font without embedding it, and the export report lists it as one recipients need installed (SPEC §2.5, D-1069-1). Once per face, at the first text set in it. |
| `office-mode` | warning | A PPTX build that asks for easy-to-edit files (`office = "editable"` in `folio.toml`, or `--office editable`): that mode is not written for PowerPoint yet, and the file matches the PDF (SPEC §11.5, D-2031-1). |
| `binding-clash` | warning | A name bound in `folio.lock` that another component in use now has too, as after an upgrade that added it: the name keeps the meaning bound (SPEC §3.6). At the binding in `folio.lock`; the hint names the qualified forms and `folio components update --bind`. |
| `component-formatting` | warning | A strict project uses a package or component declared `local`, one that relies on local overrides, without `allow-local-packages = true` (SPEC §5.5). At the package's declaration in `folio.toml`. |
| `package-pin` | error, warning | A package that `folio.lock` does not lock (a warning, an error with `--ci`, nothing in `folio watch`), or whose version or files changed since it was locked (an error; `folio watch` checks the version only), or a lock of a component the project no longer declares (a warning) (SPEC §3.6, §4.1). At the package's declaration in `folio.toml`, or at the lock's version or hash in `folio.lock`. `folio components update` settles each. |
| `pptx-template` | error, warning | In a PPTX build, a slide master's `pptx-template` that names a file that is missing, breaks the limits on templates, is no presentation, or holds parts Folio does not copy (an error: the slides are written on Folio's own master), or a template with macros, which are left out (a warning) (SPEC §11.3). At the declaration. |
| `pptx-template-ignored` | warning | In a PPTX build on a template, what the template's master replaces: a placeholder or declaration of the slide master, `@export theme`, or a `slide-size` other than the template's (SPEC §11.3). At the placeholder, the declaration, or the `pptx-template` declaration. |
| `pptx-template-layout` | warning | In a PPTX build on a template, a `slide-layout` name the template has no layout of; its slides take another of the template's layouts, which the message names (SPEC §11.3). At the `slide-layout`. |
| `pptx-grid-overflow` | warning | In a PPTX build, a grid written as shapes (`pptx-grid`, SPEC §11.3) is taller than its slide: its cells on the PDF slide's next page overlap the others on the one PowerPoint slide. At the grid. |
| `pptx-table-overlap` | warning | In a PPTX build, a grid cell placed over another, which a PowerPoint table cannot hold, so it is left out (SPEC §11.3). At the cell. |
| `math-unknown-name` | error | A name in an equation that neither the script's bindings nor math define, or a dotted name that is no symbol (SPEC §8.1). At the name. |
| `math-not-called` | error | A function of math, such as `frac`, named in an equation without its arguments. At the name. |
| `math-arguments` | error | A function of math called with arguments it does not take: too many or too few, a named argument it does not have, a semicolon outside `mat(..)`, or a value it cannot take (`cancel(x, cross: 1)`). At the call or the argument. |
| `math-misplaced` | error | An alignment point, a line break or a label off the top level of a line, a label on an inline formula or on a line that holds nothing else, or a value an equation cannot hold (content that is not math or text, a formula of several lines placed in another). At what is misplaced. |
| `math-too-large` | error | A formula holds more nodes than an equation may, counting a formula placed in another as often as it is placed. At the equation. |
| `tex-unknown-command` | error | A LaTeX formula (`$:tex …$`) uses a command Folio does not know (SPEC §8.1); the hint names the closest known command. At the command. |
| `tex-unknown-environment` | error | A LaTeX formula uses an environment Folio does not know. At `\begin{..}`. |
| `tex-unsupported` | error | A LaTeX formula uses a command Folio knows and does not read, such as `\tag` or `\color`; the hint says what to write instead. At the command. |
| `tex-syntax` | error | A LaTeX formula is not well formed: an unclosed brace, a missing argument, a double superscript, an environment without its end. At the place in the formula. |

`folio build` and `folio check` leave out `underfull-line`, `widow`, `orphan`, `broken-keep-with-next`, `broken-keep-together`, `broken-unbreakable`, `align-center-limited` and `page-ref-off-slides`; `folio check --layout` includes them (SPEC §7.9).

### A location

| Field | Type | Meaning |
| --- | --- | --- |
| `path` | string | The file, relative to the project directory, with `/` between directories. |
| `bytes` | `{ "start", "end" }` | The byte range in the file, UTF-8, end exclusive, counted from the file's first byte, so an edit of a fix applies to the file as it is on disk. A byte order mark at the start of a text file (a source, or a data file such as CSV or JSON), which Folio leaves out of the file's text, counts (3 bytes). |
| `start`, `end` | `{ "line", "column" }` | Where the range starts and ends. Lines and columns count from 1; columns count Unicode scalar values, not bytes or UTF-16 code units, and the byte order mark that Folio leaves out of a text file (a source, or a data file such as CSV or JSON) is not counted in the first line, as an editor shows it. A mark that a source's text keeps (a second one after it, or the only one of a source a program gave Folio as text) counts as a character of the first line. The byte range is exact for any other measure. |

### A build

| Field | Type | Meaning |
| --- | --- | --- |
| `variant` | string or `null` | The variant; `null` for a project without variants. |
| `version` | string or `null` | The version of a shuffled paper (`project.versions`); `null` for a project without versions. |
| `target` | string | The target, as `folio.toml` names it: `"pdf"`, `"docx"`, `"pptx"` or `"live"`. |
| `path` | string or `null` | The output's path, relative to the project directory, when the build has one; always `null` from `folio check`. |
| `status` | string | `"written"`: the output was written. `"skipped"`: it was not, because the build has errors. `"none"`: the target writes no file, or has no writer yet. `"failed"`: the build or the write failed, and a diagnostic says why. `"checked"`: `folio check` checked the build, which writes nothing; the path is then `null`. From `folio check`, `"failed"` means the check failed, or the output could not be placed where `[output] path` puts it. |

## Compatibility

- A program should ignore fields it does not know. New fields, and new values of `status`, may appear without a change of version.
- Removing or renaming a field, or changing the meaning or type of one, raises `version`.
- Corrected within version 1 (decision recorded: D-276-1 = A): `bytes` counts from a file's first byte, a byte order mark included. Earlier compilers gave ranges 3 bytes early for a `.fol` or `.fsty` file that starts with one; this was a bug, not a change of meaning.
