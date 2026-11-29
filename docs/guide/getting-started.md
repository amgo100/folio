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

Folio 0.1 is one program, `folio`. Download the file for your system
from the [releases page](https://github.com/amgo100/folio/releases):

| System | File |
| --- | --- |
| Linux on x86-64 | `folio-x86_64-linux` |
| Windows on x86-64 | `folio-x86_64-windows.exe` |
| macOS on Apple Silicon | `folio-aarch64-macos` |

The Linux file runs on Ubuntu 24.04, Debian 13, Fedora 40 or later
(it needs glibc 2.39 or newer). On an older Linux,
[build Folio from source](../../README.md#build-from-source).

The file is the program itself, with nothing to unpack. Rename it to
`folio` (`folio.exe` on Windows) and put it in a folder on your `PATH`.
Check that it runs:

```sh
folio --version
```

The programs are not signed by Apple or Microsoft, so each system asks
once before it runs one:

- **macOS** stops a downloaded program that is not signed. Clear the
  download mark once, in Terminal, in the folder that holds `folio`:

  ```sh
  xattr -d com.apple.quarantine folio
  ```

- **Windows** may warn that the file came from the internet. Unblock it
  once, in PowerShell, in the folder that holds `folio.exe`:

  ```powershell
  Unblock-File .\folio.exe
  ```

  If Windows shows "Windows protected your PC" instead, choose
  **More info** and then **Run anyway**.

- **Linux** needs the file marked as a program, in the folder that holds
  `folio`: `chmod +x folio`.

Folio needs no network and no other software. Its fonts are built in.

## Make a project

`folio new exam forces` makes a folder `forces` with three files:

| File | What it holds |
| --- | --- |
| `folio.toml` | The manifest: the compiler version, the language, the stylesheets and the variants to build |
| `main.fol` | The content: the questions, their marks and their answers |
| `styles/exam.fsty` | The stylesheet: the page size, the margins and the fonts |

`folio new notes` makes a project for notes instead, with one output.

The manifest pins the version of Folio that builds the project, and
declares two variants:

```toml
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.1.0"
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
  A ball is thrown vertically upwards at $12 "m/s"$. Take $g = 9.81 "m/s"^2$.

  #part(marks: 2)[
    Calculate the greatest height the ball reaches.
    #answer(lines: 3)[
      $h = u^2 / (2 g) = 7.3 "m"$ #mark("M1") #mark("A1")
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
content file, then the variant, then the version of a shuffled paper:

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
save a file. Errors are marked on the pages they concern. The first
variant is previewed; `--variant markscheme` previews the mark scheme.
Once you stop typing for a second, `folio watch` also writes the PDFs to
`out`, as `folio build` does. Press Ctrl-C to stop it.

The preview serves only your own computer, and only to a browser that
has the address with its token.

## Next

- [Markup](markup.md): how to write the content.
- [The exam component](exam.md): questions, marks and mark schemes.
- [Variants](variants.md): what each variant shows.
- [Stylesheets](stylesheets.md): how the pages look.
