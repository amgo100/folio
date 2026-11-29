# Changelog

What changes in each release of Folio, for the people who write documents
with it. The design is in [docs/SPEC.md](docs/SPEC.md); the roadmap in its
§15 says what comes next.

## 0.1.0 (unreleased)

The first release: an exam and its mark scheme, from one source, to PDF.
The [user guide](docs/guide/README.md) shows how to install Folio and
write with it, starting with [Getting started](docs/guide/getting-started.md).

"Folio" is a working name. This release is published only as a GitHub
release of this repository, with nothing on crates.io or npm, and the
project is renamed before its first public release (SPEC §16.1).

### What you can do

- **Start a project** with `folio new exam` or `folio new notes`: a
  `folio.toml` manifest, a content file and a stylesheet you can change.
- **Write content that says what things are**: headings, paragraphs,
  lists, emphasis, footnotes, figures with captions, tables, and
  references to labelled questions, figures, tables and equations. Content
  files are `.fol`; how things look lives in `.fsty` stylesheets.
- **Write mathematics** natively or in LaTeX notation (`$:tex …$`), inline
  or displayed, with numbered and aligned equations, set with an OpenType
  maths font. Quantities and units (`qty`, `unit`, `num`) are typeset
  correctly, with significant figures and uncertainties, and use the
  decimal comma in Polish.
- **Write an exam and its mark scheme in one file** with the exam
  component: questions and parts with their marks, totals that add up,
  ruled answer lines, and the answers and marking notes
  that only the mark scheme shows. The exam and the mark scheme share
  their question, figure and page numbers.
- **Make several outputs from one source**: variants (such as `exam` and
  `markscheme`), versions of a paper (A and B), and content shown only in
  some of them. A leak check stops a build when content meant for one
  variant would reach another, and says where the content came from.
- **Cite sources** from a BibTeX or CSL-JSON file, in a built-in citation
  style, with a bibliography.
- **Write in English or Polish**, with the right quotation marks,
  hyphenation and numbering words, and the Polish rule that keeps
  one-letter words off the end of a line.
- **Get print-quality PDF**: Knuth–Plass line breaking, widows and orphans
  avoided, footnotes at the foot of the page, page references, bookmarks
  and links. The PDF is tagged for accessibility, and meets PDF/UA-1 when
  the document has a title.
- **See every edit at once**: `folio watch` rebuilds as you save and shows
  the pages in your browser; clicking a page jumps to its source in your
  editor.
- **Find mistakes early**: `folio check` reports problems with an excerpt
  of the source and a hint, and `--diagnostics json` gives them to an AI
  coding agent or another tool. The language server (`folio lsp`) shows
  them in your editor as you type.
- **Keep sources tidy**: `folio fmt` formats content and stylesheets;
  strict mode forbids formatting written in content, and `folio promote`
  moves such a local override into a stylesheet.
- **Get the same PDF every time**: the same sources, fonts and compiler
  version give byte-identical files. A project pins its compiler version in
  `folio.toml` and its fonts in `folio.lock`; `folio toolchain install`
  installs the pinned version, and only when its signature verifies.

### Known limitations

- **Figures sit in the flow** of the text, where they are written. Floats
  (figures that move to the top or bottom of a page), margin notes and text
  wrapped around figures come in 0.2, with exam page furniture.
- **PDF only.** Word (DOCX), PowerPoint (PPTX) and live presentations are
  designed but not written yet: a build that asks for them reports that
  they are not supported.
- **No macOS binary.** 0.1 ships binaries for Linux and Windows only. On
  a Mac, build Folio from source ([README.md](README.md#build-from-source))
  or wait for a later release (decision D-75-5).
- **macOS output is not yet verified byte-identical** with Linux and
  Windows output. The same sources should give the same PDF on every
  platform; that is checked on Linux and on 64-bit ARM, not yet on macOS
  (#316), so a Folio built from source on a Mac may differ.
- **The Linux binary needs glibc 2.39 or newer**: Ubuntu 24.04, Debian 13,
  Fedora 40 or later. On an older system, build Folio from source
  ([README.md](README.md#build-from-source)). Decision D-544-1 = A.
- **The binaries are not code-signed** for Windows, so it warns the first
  time you open one. Each binary has a signature by the
  Folio release key beside it (`.sig`), which `folio toolchain install`
  checks for the versions it installs, but the operating system does not
  know that key. To open the binary the first time:
  - **Windows**: SmartScreen says "Windows protected your PC"; choose
    *More info*, then *Run anyway*.
  - **Linux**: make it executable with `chmod +x folio-x86_64-linux`.
- **One release key** signs releases, kept by the maintainer, who signs
  each release by hand.
