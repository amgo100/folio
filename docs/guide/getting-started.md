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

Folio is one program, `folio`. There is no download yet: releases are
paused for now, so you build the program from its source. It takes a few
minutes, once. Folio is developed and tested on Linux; building it on
macOS and Windows should work but is not yet checked.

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
`folio new slides` a lesson's slides, as a PDF and a PowerPoint deck, and
a handout for the class (see [Slides](slides.md)).

The manifest pins the version of Folio that builds the project, and
declares two variants:

```toml
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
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

## Next

- [Markup](markup.md): how to write the content.
- [The exam component](exam.md): questions, marks and mark schemes.
- [Variants](variants.md): what each variant shows.
- [Stylesheets](stylesheets.md): how the pages look.
- [Slides](slides.md): a lesson's slides, steps and handout.
