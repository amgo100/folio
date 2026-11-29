# Folio

Folio is a typesetting system written in Rust, inspired by LaTeX and Typst. It compiles one semantic source into print-quality PDF, Word and PowerPoint files that use real styles and slide masters, and live presentations with animation and interactive elements. Content states what things are, stylesheets state how they look, and components add new kinds of content and layout without changing the core.

Its primary use is teaching material: exams with mark schemes, notes and handouts, and lesson slides, all from shared sources.

## Status

Release 0.1 is being prepared: an exam and its mark scheme, from one source, to PDF. M0 "Skeleton" and M1 "Math, preview, diagnostics" are done, and M2 "Structure and variants" is nearly done. Folio builds tagged PDF with math, quantities and units, references and footnotes, tables, citations, and exams with their mark schemes as variants of one source; it previews documents in the browser as they are edited, and reports diagnostics on the command line and through a language server. DOCX, PPTX and live presentations are not written yet. The [user guide](docs/guide/README.md) shows how to write documents with Folio, from installing it to exams with mark schemes. [CHANGELOG.md](CHANGELOG.md) lists what each release brings and its known limitations. The full design is in [docs/SPEC.md](docs/SPEC.md); implementation follows the roadmap in §15.

"Folio" is a working name: releases are published only as GitHub releases of this repository until the project is renamed (SPEC §16.1).

## Install

Download the binary for your platform from the [releases](https://github.com/amgo100/folio/releases): `folio-x86_64-linux`, `folio-x86_64-windows.exe` or `folio-aarch64-macos` (Apple Silicon). The Linux binary needs glibc 2.39 or newer (Ubuntu 24.04, Debian 13, Fedora 40 or later); on an older Linux, [build from source](#build-from-source). Rename it to `folio` (`folio.exe` on Windows) and put it in a directory on your `PATH`. `SHA256SUMS` beside them gives each file's SHA-256 hash.

The binaries are not code-signed for Windows or macOS, so the system warns the first time you open one:

- **Windows**: SmartScreen says "Windows protected your PC"; choose *More info*, then *Run anyway*.
- **macOS**: run `xattr -d com.apple.quarantine folio` in Terminal, or open it once, then choose *Open Anyway* in *System Settings → Privacy & Security*.
- **Linux**: make it executable with `chmod +x folio`.

A project pins the compiler version that builds it; `folio toolchain install` installs a pinned version, checking its signature with the Folio release key. [docs/release.md](docs/release.md) describes how releases are made.

### Build from source

On a system the binaries do not cover, such as a Linux older than the ones above, build `folio` yourself:

1. Install Rust with [rustup](https://rustup.rs) (Rust 1.95 or newer), and Git.
2. Get the source of the release, for example version 0.1.0:

   ```bash
   git clone --branch v0.1.0 https://github.com/amgo100/folio.git
   cd folio
   ```

3. Build it, which takes a few minutes:

   ```bash
   cargo build --release --locked --bin folio
   ```

4. The program is `target/release/folio`: put it in a directory on your `PATH`.

## Usage

The [user guide](docs/guide/README.md) explains the commands below step by step, starting with [Getting started](docs/guide/getting-started.md).

A project is a directory with a `folio.toml` manifest; `tests/corpus` holds examples. Build the `folio` binary from this repository and run it in a project directory, or point it at one with `--root`:

```bash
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
```

From a checkout, `cargo run --bin folio -- build --root tests/corpus/exam` builds the example exam. `folio --help` and `folio <command> --help` list every flag.

## Licence

Folio is licensed under the [Apache License, Version 2.0](LICENSE). It includes code derived from Typst and patched copies of other crates, bundles fonts under their own licences, and carries citation styles under CC BY-SA 3.0; [NOTICE](NOTICE) lists them. Each release also carries the licences of the crates and runtime libraries its binaries are built from.
