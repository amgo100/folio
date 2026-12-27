# Folio

Folio is a typesetting system written in Rust, inspired by LaTeX and Typst. It compiles one semantic source into print-quality PDF, Word and PowerPoint files that use real styles and slide masters, and live presentations with animation and interactive elements. Content states what things are, stylesheets state how they look, and components add new kinds of content and layout without changing the core.

Its primary use is teaching material: exams with mark schemes, notes and handouts, and lesson slides, all from shared sources.

## Status

Folio works, and is a pre-release: there is no public download, because releases are paused for now (decision D-75-6), so Folio is built from source. From one source it makes:

- **PDF**, tagged for accessibility: exams with their mark schemes as variants of one source, notes, handouts and slides, with maths, quantities and units, tables, figures, drawings, plots, references and citations.
- **Live presentations** in the browser, with steps, timers, sliders and the drawings they change, and a presenter view with the speaker notes.
- **Word and PowerPoint files**, written by default for further editing in Office, or as close to the PDF as Office allows.

`folio watch` previews a document in the browser as it is edited, and problems are reported on the command line and through a language server. [Folio Studio](docs/guide/studio.md) is the desktop editor: it edits a project on its pages, presents its slides and exports its files.

The [user guide](docs/guide/README.md) shows how to write documents with Folio, from building it to presenting a lesson, and [CHANGELOG.md](CHANGELOG.md) lists what Folio does. The full design is in [docs/SPEC.md](docs/SPEC.md), with the roadmap in §15: the milestone in progress is M9 "Before 1.0", and [docs/history.md](docs/history.md) says what the finished ones added.

"Folio" is a working name; the project is renamed before anything is published (SPEC §16.1).

## Install

Build `folio` from source. Folio is developed and tested on Linux; its Windows build is checked in CI, and building on macOS should work. If you were given a Windows pre-release, [Getting started](docs/guide/getting-started.md#on-windows-from-the-two-files) says how to install it.

1. Install Rust with [rustup](https://rustup.rs) (Rust 1.95 or newer), and Git. On a Mac, also install the Xcode command-line tools: `xcode-select --install`. On Windows, rustup's default toolchain needs Microsoft's C++ build tools, which the rustup installer offers to install.
2. Get the source, a checkout of the repository:

   ```bash
   git clone https://github.com/amgo100/folio.git
   cd folio
   ```

3. Build it, which takes a few minutes:

   ```bash
   cargo build --release --locked --bin folio
   ```

4. The program is `target/release/folio` (`folio.exe` on Windows): put it in a directory on your `PATH`.

Folio Studio is built separately, with Node.js 22: [studio/README.md](studio/README.md#running-it) says how to build and run it, and [docs/studio-packaging.md](docs/studio-packaging.md) how to make its installer.

A project pins the compiler version that builds it, and `folio toolchain install` installs a pinned version once releases are published; until then it has nothing to install. [docs/release.md](docs/release.md) describes how releases will be made.

## Usage

The [user guide](docs/guide/README.md) explains the commands below step by step, starting with [Getting started](docs/guide/getting-started.md).

A project is a directory with a `folio.toml` manifest; `tests/corpus` holds examples. Run `folio` in a project directory, or point it at one with `--root`:

```bash
# Start a project from a template: exam, notes or slides
folio new exam forces
cd forces

# Build every variant and target the manifest declares, or only those chosen
folio build
folio build --variant exam --target pdf

# Report diagnostics without writing output; --layout adds the softer
# layout problems (underfull lines, widows and orphans, broken keeps),
# --diagnostics json writes them as one JSON document
folio check
folio check --layout --diagnostics json

# Rebuild on every change and serve a live preview on 127.0.0.1;
# it prints the preview's address
folio watch
folio watch --variant markscheme --port 8080

# In a project with slides, present them live in the browser; it prints
# one address for the audience and one for the presenter view
folio present
```

From a checkout, `cargo run --bin folio -- build --root tests/corpus/exam` builds the example exam, and `cargo run --bin folio -- present --root tests/corpus/lesson` presents the example lesson. `folio --help` and `folio <command> --help` list every flag.

## Licence

Folio is licensed under the [Apache License, Version 2.0](LICENSE). It includes code derived from Typst and patched copies of other crates, bundles fonts and spelling dictionaries under their own licences, and carries citation styles under CC BY-SA 3.0; [NOTICE](NOTICE) lists them. A release will also carry the licences of the crates and runtime libraries its binaries are built from.
