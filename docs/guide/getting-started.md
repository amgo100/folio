# Getting started

Three commands make a question paper and its mark scheme:

```sh
folio new exam forces
cd forces
folio build
```

Folio writes two PDF files: `out/main-exam.pdf`, the paper with ruled
lines for the answers, and `out/main-markscheme.pdf`, the same questions
with the answers and mark codes. The project these commands make is in
[`examples/getting-started/forces`](examples/getting-started/forces/).

## Install Folio

Folio is one program, `folio`, and [Folio Studio](studio.md) is its
editor. If you were given the two files for Windows, install them as
below. There is no public download yet: releases are paused for now, so
everyone else builds the program from its source.

### On Windows, from the two files

You need `folio-studio-<version>-win-x64.exe`, the installer of Folio
Studio, and `folio-<version>-win-x64.zip`, the `folio` command. Each works
without the other. Neither is signed yet, so Windows warns about both.

**Folio Studio.** Run the installer. Windows may say *Windows protected
your PC*: choose *More info*, then *Run anyway*. Do this only with a file
from someone you trust. The installer asks where to put Studio, needs no
administrator rights, and adds *Folio Studio* to the Start menu.

**The `folio` command.**

1. Right-click the zip file and choose *Properties*. Tick *Unblock* if it
   is there, and choose *OK*.
2. Extract the zip into a folder of its own that stays where it is, such
   as `C:\Users\<you>\folio`.
3. Open the Start menu, type *environment variables* and choose *Edit
   environment variables for your account*. Select *Path*, choose *Edit*,
   then *New*, and enter that folder.
4. Open a new terminal and run `folio --version`. It prints the version
   and the commit it was built from.

To update, run the newer installer, which replaces the old Studio, and
extract the newer zip over the old folder. Your projects stay as they
are. A project made with an earlier pre-release still builds, with a
warning that offers to move it to the new version.

### From source

Building takes a few minutes, once. Folio is developed and tested on
Linux; its Windows build is checked too, and building it on macOS should
work.

First install what the build needs:

| System | What to install |
| --- | --- |
| Every system | Rust 1.95 or newer, with [rustup](https://rustup.rs), and Git |
| macOS | The Xcode command-line tools: `xcode-select --install` |
| Windows | Microsoft's C++ build tools, which the rustup installer offers to install |

Then get the source, a checkout of the repository, and build it:

```sh
git clone https://github.com/amgo100/folio.git
cd folio
cargo build --release --locked --bin folio
```

The program is `target/release/folio` (`target\release\folio.exe` on
Windows). Put it in a folder on your `PATH`, and check that it runs:

```sh
folio --version
```

The [README](../../README.md#install) has the same steps.

Folio needs no network once it is built, and no other software. Its fonts
are built in.

## Make a project

`folio new exam forces` makes a folder `forces` with three files:

| File | What it holds |
| --- | --- |
| `folio.toml` | The manifest: the compiler version, the language, the stylesheets and the variants to build |
| `main.fol` | The content: the questions, their marks and their answers |
| `styles/exam.fsty` | The stylesheet: the page size, the margins and the fonts |

`folio new notes` makes a project for notes instead, with one output, and
`folio new slides` a lesson's slides, to present live, as a PDF and as a
PowerPoint deck, and a handout for the class (see
[Present a lesson](#present-a-lesson)).

The manifest pins the version of Folio that builds the project, and
declares two variants:

```toml
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.1.0-alpha.10"
lang = "en-GB"
styles = ["styles/exam.fsty"]

[variants.exam]
targets = ["pdf"]

[variants.markscheme]
targets = ["pdf"]

[numbering-groups.paper]
variants = ["exam", "markscheme"]
shared-counters = ["question", "part"]
```

`compiler` fixes the output: the same source and the same compiler always
give the same PDF, byte for byte. `lang` chooses the language of generated
words and quotation marks; `en-GB` and `pl` are built in. The
[variants](variants.md) page explains `[variants]` and
`[numbering-groups]`.

The content is written in Folio's markup. A question with two parts looks
like this:

```fol
#question[
  A ball is thrown vertically upwards at #qty(12, "m s^-1"). Take $g = qty(9.81, "m s^-2")$.

  #part(marks: 2)[
    Calculate the greatest height the ball reaches.
    #answer(lines: 3)[
      $h = u^2 / (2 g) = qty(7.3, "m")$ #mark("M1") #mark("A1")
    ]
  ]
  …
]
```

The [markup](markup.md) page explains the markup, and the
[exam component](exam.md) page explains questions, parts and answers.

## Build

Run `folio build` in the project folder, or name the folder from
anywhere:

```sh
folio build --root forces
```

Folio builds every variant and prints what it wrote:

```text
wrote out/main-exam.pdf
wrote out/main-markscheme.pdf
```

## Where the PDFs go

Outputs go to the `out` folder of the project. A file is named after the
content file, then the variant, then the version where the project shuffles its content:

| Project | Files |
| --- | --- |
| No variants | `out/main.pdf` |
| Variants `exam` and `markscheme` | `out/main-exam.pdf`, `out/main-markscheme.pdf` |
| Versions A and B as well | `out/main-exam-A.pdf`, `out/main-markscheme-A.pdf`, `out/main-exam-B.pdf`, `out/main-markscheme-B.pdf` |

`[output] path` in `folio.toml` changes these names; the
[command line](cli.md) page explains it.

When a build has an error, Folio prints it with the line of the source it
is in, and does not write that build's file. Warnings do not stop a build.

## Preview as you type

`folio watch` builds the project and keeps it up to date while you edit:

```sh
folio watch
```

It prints an address to open in a web browser:

```text
Preview at http://127.0.0.1:43541/?token=82675e…
Press Ctrl-C to stop.
```

The preview shows the pages and redraws the ones that change each time you
save a file. Errors are marked on the pages they concern. On a page with
a baseline grid (`baseline-grid`), the Grid button, or the `g` key, shows
the grid's lines and marks in red the lines of body text that are off it. The
first variant is previewed; `--variant markscheme` previews the mark
scheme.
Once you stop typing for a second, `folio watch` also writes the PDFs to
`out`, as `folio build` does. Press Ctrl-C to stop it.

The preview serves only your own computer, and only to a browser that
has the address with its token.

If you edit on another machine, through VS Code Remote or in a
Codespace, open the preview from the editor with the Folio extension's
**Folio: Open Preview** command rather than with `folio watch`. The
editor forwards the preview's port to your computer, and the extension
tells the preview the address it forwards it to, so the preview accepts
that address as well. Any other address is still refused.

## Present a lesson

`folio new slides` makes a lesson's slides, and `folio present` shows them
live in your browser, step by step:

```sh
folio new slides newton
folio present --root newton
```

It prints two addresses. Open the first in a window on the projector and
press F for full screen; open the second on your own screen, for the
current step, the next one and your notes. The arrow keys, Space and most
clickers move on. Countdowns, sliders and other controls run in the
presentation. [Presenting live](slides.md#presenting-live) has the rest.

## Word and PowerPoint

A variant can also be written as a Word file or a PowerPoint deck: add
`"docx"` or `"pptx"` to its `targets` in `folio.toml`. There are two ways to
write them, and `office` under `[output]` in `folio.toml` chooses one, as in
`office = "match-pdf"`:

- `"editable"`, which you get when you write nothing, is a file to go on
  working on, the way a careful Word or PowerPoint user would have made it.
  Headings and paragraphs have styles, questions are a numbered list, a
  slide's text is in its layout's placeholders, and equations are Office
  equations. Change a style or the slide master and the whole file follows.
  Lines and pages may break elsewhere than in the PDF, and some decoration
  is left out. A grid of `#cell`s that only sets things side by side is no
  table in PowerPoint, and one in Word only where cells do stand side by
  side.
- `"match-pdf"` stays as close to the PDF as Office allows. It looks right
  when opened, but takes text boxes, fixed line heights and shapes behind
  the text, which get in the way when you edit.

`folio build --report export` lists what a file leaves out or shows
differently. To print or to teach from, use the PDF and `folio present`.

## Next

- [Markup](markup.md): how to write the content.
- [The exam component](exam.md): questions, marks and mark schemes.
- [Variants](variants.md): what each variant shows.
- [Stylesheets](stylesheets.md): how the pages look.
- [Slides](slides.md): a lesson's slides, steps and handout.
