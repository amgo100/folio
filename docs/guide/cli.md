# The command line

Folio is one program, `folio`, with a command for each job. To build a worksheet and its answers into PDFs:

```sh
$ folio build --root docs/guide/examples/cli/worksheet
wrote out/main-student.pdf
wrote out/main-answers.pdf
```

[`examples/cli/worksheet`](examples/cli/worksheet/) is that project. Inside a project folder you can leave out `--root`: Folio uses the current folder, or the nearest folder above it that holds a `folio.toml`.

| Command | What it does |
| --- | --- |
| [`folio build`](#folio-build) | Builds the outputs |
| [`folio check`](#folio-check) | Reports problems without writing anything |
| [`folio watch`](#folio-watch) | Rebuilds on every save and shows a live preview |
| [`folio fmt`](#folio-fmt) | Lays out `.fol` and `.fsty` files in the standard way |
| [`folio new`](#folio-new) | Creates a project from a template |
| [`folio query`](#folio-query) | Lists elements as JSON |
| [`folio promote`](#folio-promote) | Moves a local override into a stylesheet |
| [`folio fonts lock`](#folio-fonts-lock) | Locks system fonts in `folio.lock` |
| [`folio components`](#folio-components) | Lists the components a project can use |
| [`folio components update`](#folio-components-update) | Locks the project's packages in `folio.lock` |
| [`folio toolchain install`](#folio-toolchain-install) | Installs another compiler version |
| [`folio lsp`](#folio-lsp) | Runs the language server for an editor |

`folio --help` lists the commands, `folio <command> --help` the options of one, and `folio --version` prints the version.

## Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Success. Warnings do not change it. |
| 1 | The command found errors: a build with an error, a file `folio fmt --check` would change, an override `folio promote` cannot move, a project that cannot be read. |
| 2 | The command line is wrong: an unknown option, a bad value, a command or option that is not supported yet, an unknown `folio new` template, or a `folio query` selector that is not a selector. |
| 101 | The compiler crashed. Please report it. |

## Diagnostics

Folio reports problems as diagnostics on standard error, with the source line and a pointer:

```
error: unknown property `colour`
  ┌─ styles/typo.fsty:2:3
  │
2 │   colour: rgb("1f5fa8");
  │   ^^^^^^
  │
  = hint: the property is spelt `color`
```

- An **error** stops the build: no output is written for it. A **warning** does not.
- Some diagnostics have a code in brackets, such as `error[strict-mode]` or `warning[override-literal]`.
- A `= fix:` line names a change that a language-server editor can make for you.
- `--color` chooses when to colour them: `auto` (when standard error is a terminal and `NO_COLOR` is not set), `always` or `never`.
- `--diagnostics json` writes one JSON document to standard error when the command ends, instead of the excerpts. It is described in [diagnostics-json.md](../diagnostics-json.md). An AI agent or a script should use this form.

## Choosing builds

A build is one variant for one target, such as the mark scheme as a PDF. `folio build`, `folio check` and `folio query` run every build the manifest declares unless you choose some:

| Option | Meaning |
| --- | --- |
| `--entry <FILE>` | The document to build, a content file, instead of `project.entry` ([several documents](#several-documents-in-one-project)) |
| `--variant <VARIANT>` | Only this variant; repeat for several |
| `--versions <VERSION>` | Only this shuffled version; repeat for several |
| `--target <TARGET>` | Only this target (`pdf`, `docx`, `pptx`, `live`); repeat for several |
| `--today <DATE>` | The date that scripts see as `today`, such as `2026-11-24`; it replaces `project.today` |
| `--root <DIR>` | The project folder [default: the current folder or the nearest one above it that holds `folio.toml`] |
| `--compiler <VERSION>` | `current` builds with the running `folio` instead of the version `folio.toml` pins |

```sh
folio build --variant answers
folio build --root docs/guide/examples/cli/shuffled --versions B --variant quiz
```

## Several documents in one project

Lessons that share activities, stylesheets and a house style can live in one project, each with a content file of its own. `folio.toml` names one of them as its `entry`; `--entry` names another:

```sh
$ folio build
wrote out/lessons/kinetic-energy/slides.pdf
$ folio build --entry lessons/momentum/slides.fol
wrote out/lessons/momentum/slides.pdf
```

[`examples/cli/lessons`](examples/cli/lessons/) is that project. Both lessons include the same activity with `#include "/activities/ramp.fol"`; a path that starts with `/` is read from the project's top folder.

- The file is given relative to the folder you are in or to the project; where both have one, the folder you are in wins.
- Everything else in `folio.toml`, such as variants, styles and components, holds for every document.
- Each document writes files of its own, since the default output path has the document's folder in it (`{dir}`). If you set [`[output] path`](#output) yourself, keep `{dir}` or `{stem}` in it: a path that would have one lesson replace another is an error.
- `folio build`, `check`, `watch`, `present`, `query`, `fmt`, `promote` and `fonts lock` take `--entry`, one document at a time. Folio Studio and the language server open the `entry` of `folio.toml`.

## `folio build`

Builds the outputs and writes them where `[output] path` says (by default `out/`).

| Option | Meaning |
| --- | --- |
| `--entry`, `--variant`, `--versions`, `--target`, `--today`, `--root`, `--compiler` | See [choosing builds](#choosing-builds) |
| `--color <WHEN>` | `auto`, `always` or `never` |
| `--diagnostics <FORMAT>` | `human` (the default) or `json` |
| `--strict[=report]` | Force strict mode for this build: formatting in content is an error. With `=report` the violations are warnings and the build goes on ([strict mode](stylesheets.md#strict-mode)) |
| `--ci` | Build as on a CI server: a font taken from the computer rather than pinned is an error, and every build is checked for leaks ([the leak check](variants.md#the-leak-check)) |
| `--strict-a11y` | Require alt text: each image and drawing the build shows without `alt` is an error, in every target, and the build writes no file |
| `--comments` | Write the remarks in the sources into each Word file as Word comments, with their replies; a remark on what a variant does not show is left out of that variant's file ([comments](#comments)) |
| `--office <MODE>` | How Word and PowerPoint files are written, in place of `office` in `folio.toml` ([`[output]`](#output)): `editable` or `match-pdf` |
| `--report export` | Also list the export report of each Word and PowerPoint file on standard output, or as the `export` field with `--diagnostics json` ([the export report](#the-export-report)) |

- It prints `wrote <path>` for each file it writes. A build with errors writes nothing and says `did not write <path>`.
- It never writes outside the project folder, and never over the manifest, the lockfile, a content file, a stylesheet, a hidden file or a font in `fonts/`.
- At present PDF, Word and PowerPoint files are written. A `live` target writes no file: [`folio present`](#folio-present) shows it.

## `folio check`

Runs every build up to the point of writing and reports the same diagnostics as `folio build`, but writes nothing. It is the quick way to find problems after an edit.

| Option | Meaning |
| --- | --- |
| `--entry`, `--variant`, `--versions`, `--target`, `--today`, `--root`, `--compiler` | See [choosing builds](#choosing-builds) |
| `--color <WHEN>` | `auto`, `always` or `never` |
| `--diagnostics <FORMAT>` | `human` (the default) or `json` |
| `--layout` | Also report the softer layout problems: underfull lines, widows and orphans, keeps and unbreakable blocks that a page break split, and pictures with no room to be centred by their own `center`. Overfull lines and content too tall for a page are always reported |
| `--leaks` | Also check that content a variant hides reaches none of its outputs. On without it with `--ci`, in strict mode, with `[leaks] check = true` in `folio.toml`, and for variants in a numbering group unless it sets `check = false` |
| `--ci` | Check as on a CI server, as `folio build --ci` does |
| `--report overrides` | Also list the local overrides, one per line on standard output, or as the `overrides` field with `--diagnostics json` ([listing overrides](stylesheets.md#listing-overrides)) |
| `--report export` | Also list the export report of each Word and PowerPoint build, as `folio build --report export` does. Give `--report` twice to list both |
| `--strict-a11y` | Require alt text, as `folio build --strict-a11y` does |
| `--office <MODE>` | How Word and PowerPoint files are written, in place of `office` in `folio.toml` ([`[output]`](#output)): `editable` or `match-pdf` |

`folio build` also leaves out the softer layout problems; only `folio check --layout` shows them.

### The export report

A Word or PowerPoint file cannot say everything a stylesheet says. `--report export` lists, for each `docx` and `pptx` build, what its file could not say as Office says it:

- properties Office cannot express, which the file leaves out, such as a baseline grid;
- formatting written directly on the text rather than through a style, with why: a content override, a property Word styles cannot hold, or an element with no `export-name`;
- for Word, where each style landed: defined by Folio, or reused from the Word template that `docx-template` on `doc` names, and what it sets or where your stylesheets differ from the template;
- drawings asked for as editable shapes, such as a template's backdrop, that are pictures instead, with why;
- for Word, each element whose backdrop frame is drawn as Folio's pages set it: the frame follows Folio's page breaks, not Word's, and can drift from the text after edits in Word;
- the fonts the file uses, which recipients need installed;
- for PowerPoint, how each slide with steps or animation plays: the clicks and native effects of its build sequence, each step that starts a slide of its own and why, its motion paths, flipbooks, timed elements, sample slides and transition, and what PowerPoint does not play, such as a slider, which shows its static fallback. The deck's totals end the list.

```text
$ folio check --report export
export report of notes (docx):
  style `Normal` (paragraph): Folio's `Normal`; sets space-before, space-after
  style `heading 1` (paragraph): Folio's `Heading1`, based on `Normal`; sets font-size, font-weight, keep-with-next, space-before, space-after
  style `Normal 2` (paragraph): Folio's `Normal2`, based on `Normal`; sets space-before, space-after, align
  main.fol:5:43: direct formatting (content override): break-before on paragraph
  font Source Serif 4: not embedded, recipients need it
export report of notes (pptx):
  font Source Serif 4: not embedded, recipients need it
```

For a deck, the slides come last:

```text
export report of slides (pptx):
  font Source Serif 4: not embedded, recipients need it
  main.fol:7:2: slide 2: 2 steps on 1 slide; 1 click: entrance Appear; transition Fade
  main.fol:13:2: slide 3: 3 steps on 2 slides; 1 click: entrance Fade; split at step 3 (moved: the body)
  animation coverage of 2 slides, on 3 PowerPoint slides: 2 native effects on 2 slides, 1 split, 1 transition
```

A property listed with a place in a file points at the first content it was met on, and a slide at its `#slide`. `folio check` writes the files in memory to make the report, so it lists the same as `folio build`. A build with errors writes no file, so it has no report.

### Comments

Comments for people working on a document are written in the source, as block comments that start with `?`, so they stay with the text whether it is edited by hand, in Folio Studio or in an application that embeds Folio:

```
A ball is dropped/*? Adam 2026-12-19: From what height?
> Kim: Twenty metres. */ from rest.

/*{Air resistance is negligible.}? Adam: Why *negligible*? */
/*{The ball moves at constant speed.}<split>*/

/*? @split Adam: Should this be two questions?
> Kim: Yes. */
```

A remark is on the word before it on its line, or on the next word when it opens a line. For a longer passage, put `/*{` before it and end it with `}?` and the note, in text or in a formula. A passage can end with a label instead, `}<split>*/`, and its discussion stand anywhere in the file as a remark starting with `@split`. A note's first line is `author date: text` (without a date, the author is a name such as `Adam` or `Kim Nowak`; both can be left out), a line starting with `>` is a reply, and the text is Folio markup, so `*bold*` stays bold in Word. `!` instead of `?` marks a comment resolved, though resolving one usually just deletes it. Builds skip comments, so a remark never reaches a PDF, a slide deck or a live presentation. `folio build --comments` writes the remarks into each Word file as Word comments, with their replies, a resolved one marked as done. A remark on something a variant leaves out, such as an answer the exam hides, is left out of that variant's file, and the [leak check](variants.md#the-leak-check) reads comments like any other text of the file. Since `/*{` starts a passage, a block comment whose text starts with `{` needs a space after `/*` (`/* {…} */`); `folio check` warns of a `/*{` that nothing ends (`unclosed-passage`) and offers that fix.

## `folio watch`

Rebuilds on every save and serves a live preview in the browser:

```
$ folio watch
Preview at http://127.0.0.1:42195/?token=eacab18b…
Press Ctrl-C to stop.
1 page(s), 0 error(s), 0 warning(s)
wrote out/main-student.pdf
wrote out/main-answers.pdf
```

| Option | Meaning |
| --- | --- |
| `--variant <VARIANT>` | The variant to preview [default: the first the manifest builds for PDF] |
| `--entry <FILE>` | The document to preview, a content file, instead of `project.entry` ([several documents](#several-documents-in-one-project)) |
| `--versions <VERSION>` | The shuffled version to preview [default: the first]; the diagnostics shown are those of every version |
| `--root <DIR>` | The project folder |
| `--port <PORT>` | The port to serve the preview on, on 127.0.0.1 [default: any free one] |
| `--today <DATE>` | The date that scripts see as `today` |
| `--compiler <VERSION>` | `current` runs the running `folio` instead of the pinned version |
| `--color <WHEN>` | `auto`, `always` or `never` |

- Open the printed address, token included, in a browser. The preview only answers on your own computer (127.0.0.1) and only with the token.
- Diagnostics appear on standard error whenever they change.
- After a second without changes, it writes the outputs of every build without errors, as `folio build` does. For a build it does not write, it first prints the errors the preview did not show, such as another variant's or, where the leak check runs without `--leaks` ([`folio check`](#folio-check)), the leak check's, and counts them in a new summary line; the preview lists them too.
- A file it cannot write, on a full disk or while another program holds it open, is reported once and tried again while the project stays quiet, after a second and then less often (up to every 32 seconds), until it is written or you change the project.
- A variant or version the manifest does not declare is an error, as for `folio build`: nothing is previewed or written.
- Ctrl-C stops it.

## `folio present`

Presents a deck live in the browser, step by step:

```
$ folio present
Presenting slides: 20 slides at http://127.0.0.1:41877/?token=5c1f…
Open it in a browser and press F for full screen. Press Ctrl-C to stop.
The presenter view, with the notes, the next step and the time: http://127.0.0.1:41877/presenter?token=5c1f…
```

| Option | Meaning |
| --- | --- |
| `--variant <VARIANT>` | The variant to present [default: the first the manifest builds for the live target, else the first it builds for PDF] |
| `--entry <FILE>` | The document to present, a content file, instead of `project.entry` ([several documents](#several-documents-in-one-project)) |
| `--root <DIR>` | The project folder |
| `--port <PORT>` | The port to serve the presentation on, on 127.0.0.1 [default: any free one] |
| `--today <DATE>` | The date that scripts see as `today` |
| `--compiler <VERSION>` | `current` runs the running `folio` instead of the pinned version |
| `--color <WHEN>` | `auto`, `always` or `never` |

- It checks the build first and prints its diagnostics. With errors, or with no `#slide` in the document, it presents nothing.
- Open the printed address, token included, in a browser; like the preview, it only answers on your own computer and only with the token. Every window opened on it shows the same place.
- Keys: → ↓ Page Down Space Enter or a click for the next step, ← ↑ Page Up Backspace for the step before, Home and End for the first and last, a slide number then Enter to go to that slide, B or `.` to blank the screen, L for a pointer that follows the mouse, F for full screen.
- A slide longer than its page is shown page by page: the next press shows the rest of it before the deck goes on.
- Timers and controls run in the presentation: click or drag a control, or Tab to it and use the arrow keys, Home, End or Enter; Escape leaves it. S starts a timer that waits for its start, K pauses or resumes the timers. Screen readers read the controls and their values.
- The presenter view, at the second address, shows the current step, with its countdowns and controls as the audience sees them, the next one, the current step's speaker notes (a `#speaker` of the whole slide or of that step, never handout notes) with their bold text, lists and formulas, the time since the first move, which you can start, pause and reset, and the slides by deck section, where a click goes to a slide. On a step that `#blackout` makes black it says that the screen is off. It moves the deck with the same keys, its Blank button blanks the audience's screen, and its Start and Pause buttons work as S and K; Pause is greyed out where nothing is left to pause, as after a countdown has ended. It warns you for a few seconds when something on the slide, such as a graph that follows a slider, takes longer than a frame to redraw, so that you know the audience may see it late. Open it on your own screen and the audience view on the projector.
- The project is read once, when it starts: restart it to show edits.
- Ctrl-C stops it.

## `folio fmt`

Rewrites the project's `.fol` and `.fsty` files in the canonical layout. It changes only spaces and line breaks, never what a file means.

| Option | Meaning |
| --- | --- |
| `--check` | Change no file: report each file that is not formatted as an `unformatted` error, and exit with code 1 if there is one |
| `--entry <FILE>` | Format the files this document reads, a content file, instead of `project.entry` ([several documents](#several-documents-in-one-project)) |
| `--root <DIR>` | The project folder |
| `--compiler <VERSION>` | `current` runs the running `folio` instead of the pinned version |
| `--color <WHEN>` | `auto`, `always` or `never` |
| `--diagnostics <FORMAT>` | `human` (the default) or `json` |

- It formats the files a build reads, and prints `formatted <file>` for each one it changes. A file that no build reads, such as a draft that nothing includes, is left alone, as `folio check` leaves it. A file is found from the include or import that names it, even when the build has errors elsewhere. A syntax error can hide an include, as an unclosed raw block does; then a warning says how many files were left as they are.
- A file with syntax errors is left alone, and its errors are reported.

## `folio new`

Creates a project from a template:

```sh
folio new exam physics-test
folio new notes
folio new slides lesson
folio new --package ../house house-notes waves
```

| Argument or option | Meaning |
| --- | --- |
| `<TEMPLATE>` | `notes`, `slides` (a lesson's slides, as PDF and PowerPoint, and its handout), or one a component offers, such as `exam` (a question paper and its mark scheme) |
| `[DIR]` | The folder to create the project in [default: one named after the template, in the current folder] |
| `--package <PACKAGE>` | A package's directory, whose templates are offered too; the project declares the package by its path |

- The project uses only bundled fonts and components that come with Folio, so it builds at once, without a network.
- `notes` and `slides` are Folio's own templates; `exam` comes with the exam component, and other components that come with Folio may add theirs. `folio new` with an unknown name lists every template.
- A package offers templates in its `folio-package.toml` (`[templates.<name>]`). `--package` names the package's folder, and the project made from one of its templates declares the package by its path from the new project. Lock it with `folio components update` before the first build.
- The folder may already hold other files, but `folio new` refuses, writing nothing, if it holds a `folio.toml` or a file it would write (exit code 1).
- `slides` writes `out/main-slides.pdf` and `out/main-slides.pptx`, and the handout `out/main-handout.pdf` and `out/main-handout.docx` (see [Slides](slides.md)). Any other template name is an error (exit code 2).

## `folio query`

Prints the elements a selector matches, with their fields and numbers, as one JSON document on standard output. An AI agent can use it to find every question, figure or label without reading the source.

```sh
folio query heading --variant answers
folio query 'figure[caption]'
```

| Argument or option | Meaning |
| --- | --- |
| `<SELECTOR>` | The elements to find, as a [stylesheet selector](stylesheets.md#rules-and-selectors): `question`, `exam.part[marks>=2]`, `heading:first` |
| `--entry`, `--variant`, `--versions`, `--target`, `--today`, `--root`, `--compiler` | See [choosing builds](#choosing-builds) |
| `--color <WHEN>` | `auto`, `always` or `never` |
| `--diagnostics <FORMAT>` | `human` (the default), or `json` to put diagnostics only into the document |

- Each variant is queried once, at its first target: elements and their numbers do not depend on the target.
- The document is described in [query-json.md](../query-json.md).
- Exit code 1 when a build has errors, 2 when the selector is not a selector.

## `folio promote`

Moves a local override out of content into a stylesheet ([promoting an override](stylesheets.md#promoting-an-override)):

```sh
folio promote main.fol:9
folio promote main.fol:9 --class roomy
```

| Argument or option | Meaning |
| --- | --- |
| `<FILE:LINE>` | Where the override starts, as `file:line` or `file:line:column`: an element call with layout hints or `override`, or a scoped `#rule` |
| `--class <NAME>` | Move it into a rule for this class, which the element is given, instead of an id rule in the overrides sheet |
| `--sheet <FILE>` | The stylesheet for the class rule [default: the first of `project.styles`] |
| `--entry <FILE>` | The document whose pages must stay the same, a content file, instead of `project.entry` ([several documents](#several-documents-in-one-project)) |
| `--root <DIR>` | The project folder |
| `--compiler <VERSION>` | `current` runs the running `folio` instead of the pinned version |
| `--color <WHEN>` | `auto`, `always` or `never` |
| `--diagnostics <FORMAT>` | `human` (the default) or `json` |

It prints `wrote <file>` for each file it changes. When the move would change the output, or cannot be made, it writes nothing and exits with code 1.

## `folio fonts lock`

Locks the system fonts a project uses, so that the project builds the same on another computer:

```sh
folio fonts lock
folio fonts lock "Libertinus Serif"
```

| Argument or option | Meaning |
| --- | --- |
| `[FAMILY]...` | The families to lock, every face of each that the system has [default: every system font the project's builds, in every version, set text in] |
| `--update` | Lock a face again when its installed file no longer has the hash it is locked by |
| `--entry <FILE>` | The document whose fonts to lock, a content file, instead of `project.entry` ([several documents](#several-documents-in-one-project)) |
| `--root <DIR>` | The project folder |
| `--color <WHEN>` | `auto`, `always` or `never` |

- It records each face in `folio.lock` by the hash of its file, and copies the file into Folio's font cache. It never copies fonts into the project.
- It skips a font whose licence forbids embedding it in a PDF.
- It never changes an existing lock without `--update`. A locked face whose installed file has changed is an error.
- Run it again when the document needs another face of a locked family, such as its italic: it adds the face and keeps the locks there are. A build warns until then.
- Bundled fonts, fonts in the project's `fonts/` folder and fonts that a package carries need no lock. See [fonts](#fonts).

## `folio components`

Lists the components a project can use: those that come with Folio and the packages it declares, with each one's version, interface version, namespace, the targets it maps its elements to, its formatting mode, and for a package its path and whether `folio.lock` locks it:

```sh
$ folio components
exam 0.1.0-alpha.10: first-party; interface 1; namespace exam; targets pdf, docx, pptx; strict
@school/house 1.0.0: package; interface 1; namespace house; targets pdf, docx, pptx, live; local; path house-style; locked at 1.0.0
```

| Argument or option | Meaning |
| --- | --- |
| `--json` | Print the list as one JSON document on standard output, described in [components-json.md](../components-json.md) |
| `--root <DIR>` | The project folder |
| `--color <WHEN>` | `auto`, `always` or `never` |

- A first-party component the project does not declare is listed as not declared: the project cannot use its elements until `[components]` declares it.
- A package with errors is left out of the list; its errors are printed, and the command ends with status 1.

## `folio components update`

Locks the packages the project declares in `[components]`, so that a package that changes stops the build until you lock it again:

```sh
folio components update
```

| Argument or option | Meaning |
| --- | --- |
| `--bind <NAME=COMPONENT>` | Bind a name written without a namespace to a component, such as `question=exam`; repeat for several |
| `--root <DIR>` | The project folder |
| `--color <WHEN>` | `auto`, `always` or `never` |

- It records each package in `folio.lock` by its version and the hash of its files, and says what it locked.
- It also binds the names you write without a namespace (`callout`, `question`) to the component that has each, so that a component that later adds the same name cannot change what your documents mean. A clash after an upgrade then keeps the old meaning, with a warning that names the qualified forms (`exam.question`, `house.question`). Write the qualified form where you mean the other one, or bind the name to it with `--bind`.
- Run it after you add a package, and after a package you use changes. A changed package is an error in every build until you do: a new version, or any edit of its files.
- It removes the locks of components the project no longer declares, and keeps every other entry of `folio.lock`.
- It writes nothing when a package has errors.

## `folio toolchain install`

Downloads a compiler version from the Folio release channel, checks its signature and installs it, so that projects pinning that version can build.

| Argument or option | Meaning |
| --- | --- |
| `[VERSION]` | The version, such as `1.2.0` [default: the version the project's `folio.toml` pins] |
| `--root <DIR>` | The project whose pin to install when no version is given |
| `--color <WHEN>` | `auto`, `always` or `never` |

When a project pins a version other than the running one, `folio build`, `check`, `fmt` and `watch` hand the command to that version if it is installed. If it is not, they stop with an error that suggests `--compiler current` to build with the running version.

A project that pins a pre-release, such as `0.1.0-alpha.1`, builds with any other version, with a warning. After an update, set `compiler` in `folio.toml` to the version the warning names, or press *Pin Folio …* at the foot of Folio Studio's window; until then the project still builds.

Releases are paused: no version of Folio has been released, so there is nothing to install, and `folio toolchain install` refuses every version ("this Folio trusts no release key, so it cannot verify a release to install", with a hint that releases are paused). Once releases resume, the error of a pin that is not installed also suggests `folio toolchain install`.

## `folio lsp`

Runs the language server, which an editor starts to show diagnostics as you type and to offer quick fixes.

| Option | Meaning |
| --- | --- |
| `--root <DIR>` | The project folder [default: the nearest one from the editor's workspace folder up, or from the first file it opens] |
| `--stdio` | Talk to the editor over standard input and output, the only way there is; editors pass it |

You do not run it yourself: the editor does. Through it the editor can also open the live preview, where clicking a page jumps to its source. [`crates/folio-lsp/vscode`](../../crates/folio-lsp/vscode/) holds a development extension for VS Code.

## `folio.toml`

Every project has a `folio.toml` in its top folder. This is the manifest of [`examples/cli/worksheet`](examples/cli/worksheet/):

```toml
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.1.0-alpha.10"
lang = "en-GB"
styles = ["styles/worksheet.fsty"]
today = 2026-11-24

[variants.student]
targets = ["pdf"]

[variants.answers]
targets = ["pdf"]
styles = ["styles/answers.fsty"]

[output]
path = "out/{stem}-{variant}.{ext}"

[leaks]
allow = ["kinetic energy"]
```

[`examples/cli/shuffled`](examples/cli/shuffled/) adds versions and a numbering group.

Paths are relative to the folder of `folio.toml`, use `/`, and stay inside the project. An unknown key is an error, and every error in the file is reported at once.

### `[project]`

| Key | Meaning | When left out |
| --- | --- | --- |
| `entry` | The content file the build starts from, unless `--entry` names [another](#several-documents-in-one-project) | Required |
| `edition` | The language edition: `"2027"` | Required |
| `compiler` | The exact compiler version, such as `"0.1.0-alpha.10"` | Required |
| `lang` | The document language, such as `"en-GB"` or `"pl"`: words such as *Figure*, quotation marks, hyphenation, the decimal marker | `"en"` |
| `styles` | Stylesheets every build reads, in order | None |
| `today` | The date that scripts see as `today`, written as a TOML date: `2026-11-24` | `--today` gives it |
| `versions` | The shuffled versions, such as `["A", "B"]`: every variant is built once for each | One build per variant |

### `[switches]`

Each key names a [switch](variants.md#switches), something that differs between variants, with a list of its values: `audience = ["student", "teacher"]`. The first is the value of a variant that gives none. Without it, there are no switches.

### `[variants.<name>]`

| Key | Meaning | When left out |
| --- | --- | --- |
| `targets` | One or more of `"pdf"`, `"docx"`, `"pptx"`, `"live"`. At present PDF and PPTX write a file | Required |
| `styles` | Stylesheets only this variant reads, after `project.styles` | None |
| `office` | How this variant's Word and PowerPoint files are written, as `office` in [`[output]`](#output) | What `[output]` says |
| A switch, such as `audience` | One of the values `[switches]` gives it: `audience = "teacher"` | The switch's first value |

Without any variant, the document is built once, for PDF. See [the variants guide](variants.md).

### `[numbering-groups.<name>]`

| Key | Meaning |
| --- | --- |
| `variants` | Variants that number alike, such as a paper and its mark scheme. A variant is in one group at most |
| `shared-counters` | The counters they share: `["heading", "figure"]`, or a component's counter such as `"question"` |

### `[components]`

| Key | Meaning |
| --- | --- |
| `<name> = {}` | A first-party component the project uses: `exam`, `multicol`, `plot`, `timer`, `inputs`, `physics`, `citations`, `units`, `media` or `draw3d`. It comes with Folio, so it has no path or version. A project uses only the components it declares: `#question` in a project that does not declare `exam` is an error that names the line to add |
| `"<name>" = { path = ".." }` | A package: a folder with a `folio-package.toml`, its content files and its stylesheets, such as a school's house style, with the [fonts](#fonts) it uses in its `fonts/` folder. Its elements and properties are used like a component's, by name (`callout`) or by namespace (`house.callout` for `@school/house`). The path is relative to the project and may lead out of it. Lock it with [`folio components update`](#folio-components-update) |
| `"<name>" = { version = ".." }` | A component from a registry. Accepted, but there is no registry yet: the build fails with "component `<name>` cannot be loaded" |

### `[formatting]`

`mode`, `strict-paths`, `overrides-sheet`, `allow-overrides-sheet` and `allow-local-packages`: see [strict mode](stylesheets.md#strict-mode). `allow-local-packages = true` lets a strict project use a package declared `local` without a warning.

### `[output]`

| Key | Meaning | When left out |
| --- | --- | --- |
| `path` | Where each output is written, with the placeholders `{dir}` (the entry file's folder in the project), `{stem}` (its name without `.fol`), `{variant}`, `{version}` and `{ext}` | `"out/{dir}/{stem}-{variant}-{version}.{ext}"` |
| `embed-fonts` | `true` puts the fonts the text uses into every DOCX and PPTX output, so that the file looks the same on a computer that does not have them. A font whose licence forbids embedding is an error that names it. Fonts are embedded whole, so that any letter can be typed later in Word or PowerPoint. This adds some 100 to 200 KB for each of regular, bold and italic that the text uses, and 300 to 400 KB for each in New Computer Modern, the default font. Word and PowerPoint read only TrueType outlines, so those of other fonts (most `.otf` files) are converted to TrueType in the file, which does not change how they look | `false`: the file only names its fonts, and `--report export` lists those the recipients need installed |
| `office` | How Word and PowerPoint files are written. `"editable"` is for files to work on in Office, with its standard styles, lists, tables, layouts and placeholders: lines and pages may break elsewhere than in the PDF, and decoration Office has no ordinary form for is left out and listed by `--report export`. `"match-pdf"` keeps them as close to the PDF as Office allows | `"editable"` |
| `pdf-standard` | The accessibility standard PDF outputs are written for. `"ua-1"` is PDF/UA-1, in PDF 1.7, which every reader opens; formulas carry a description in words. `"ua-2"` is PDF/UA-2, in PDF 2.0; formulas carry MathML, so a screen reader that knows it can read and explore them as maths. Either way the document needs a title, and one that falls short of the standard is written without claiming it, with a warning that says why | `"ua-1"` |

A placeholder with nothing to fill it is left out with one separator next to it, so the default gives `out/main.pdf` for `main.fol` in a project without variants or versions. Two outputs with the same path are an error.

### `[leaks]`

| Key | Meaning |
| --- | --- |
| `check` | Whether every `folio build` and `folio check` runs the leak check. Leave it out to run it when a numbering group has two or more variants, such as a paper and its mark scheme; `false` turns that off, and `true` turns it on for any project. With `--ci` and in strict mode it runs whatever this says |
| `allow` | Phrases the leak check may find in any output without reporting a leak, such as a question's wording that the mark scheme repeats |

## `folio.lock`

`folio.lock` sits beside `folio.toml`. It pins the fonts that a build would otherwise take from the computer, and the packages the project uses, so that the project gives the same PDF everywhere. Folio writes it; do not edit it by hand.

```toml
version = 1

[[font]]
family = "Libertinus Serif"
postscript-name = "LibertinusSerif-Regular"
hash = "sha256:…"

[[component]]
name = "@school/house"
version = "1.2.0"
hash = "sha256:…"
```

- `[[font]]` locks one font face by the SHA-256 hash of its file. `folio fonts lock` adds the entries.
- `[[component]]` locks one package by its version and the SHA-256 hash of its files. `folio components update` adds and updates the entries. A package that is not locked is a warning (an error with `--ci`); one whose version or files changed since it was locked is an error.
- A locked font that cannot be found, or whose file has another hash, is an error at its entry.
- A project that uses only bundled fonts, project fonts and the components that come with Folio needs no `folio.lock`. Projects made by `folio new` have none.
- The lockfile format also has `[[package]]` and `[bindings]` entries, which Folio does not write at present.

## Fonts

A build looks for a font family in this order:

1. **Project fonts**: font files in the project's `fonts/` folder.
2. **Package fonts**: font files in the `fonts/` folder of a package the project declares, beside its `folio-package.toml`. The package's lock covers them.
3. **Bundled fonts**, which every copy of Folio has: New Computer Modern and New Computer Modern Math, STIX Two Text and STIX Two Math, Source Serif 4, Source Sans 3 and Source Code Pro.
4. **Locked fonts** from `folio.lock`, read from the font cache.
5. **System fonts** installed on the computer, for a family that none of the others has.

Among the first four, the face closest to the style and weight the text asks for is used, and the order decides between equally close ones.

- A system font that `folio.lock` does not lock gives a warning in a build, because another computer may not have it, and an error in strict mode. `folio watch` allows it.
- Italic or bold text whose family has no such face is set in the closest one, with a warning, and an error with `--ci` and in strict mode. If the computer has the face, `folio fonts lock` adds it to `folio.lock`; otherwise put its file in `fonts/`, or set `font`, `font-style` or `font-weight` to what the family has.
- Two packages that carry different files of one font give a warning, and the package declared first is used. A copy in the project's `fonts/` folder settles it.
- A family that no font has is a warning. A character that no font of the `font` chain has is an error, never an empty box: add a font that has it to `font`.
- A font whose licence forbids embedding is an error in a PDF build.
- Folio's cache folder holds the font cache and the installed compiler versions. It is `$FOLIO_CACHE_DIR` when that is set, and otherwise `folio` in your user cache folder: `~/.cache` on Linux, `~/Library/Caches` on macOS, `%LOCALAPPDATA%` on Windows.
