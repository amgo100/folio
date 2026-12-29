# Tests

How Folio is tested (SPEC §14.1, §14.2): what lives where, what runs when,
and how to update expected output. Every check runs from the scripts in
`scripts/`, the per-PR gate on GitHub Actions too (Hosted CI, below).

## Layout

| Path | What it holds |
| --- | --- |
| `tests/corpus/<project>/` | The test corpus: whole projects (`folio.toml`, content, stylesheets, and where a project has them its data files, images, `folio.lock` and fonts in `fonts/`), each covering features a real document uses. Every build of every project goes through the golden, PDF, determinism and command-line tests. |
| `tests/golden/layout/` | Layout golden files: `<project>-<variant>.<target>.txt` for each corpus build that goes through layout, a text dump of its pages and fragments, and `<project>-<variant>.<target>-<page>.png` for each of its pages, drawn by `folio-render`; `boxes.pdf.*` for a document with fixed-size object boxes; `footnotes.pdf.*` for a document with footnotes numbered per page, one of them continued; `columns.pdf.*` for a document set partly in the prototype column container's columns on a baseline grid, with notes under its columns. |
| `crates/folio-testkit/` | The test infrastructure as a crate: corpus loading, golden-file checks and dumps, the fuzz harnesses, the reference document generator, the benchmarks. |
| `crates/folio-testkit/benches/compile.rs` | The instruction-count benchmarks of the regression gate. |
| `crates/folio/tests/determinism/digests/` | The SHA-256 digests of the corpus outputs (SPEC §2.4), one file per project. |
| `crates/folio-text/tests/golden/` | Shaped paragraphs, golden files of the shaping stage. |
| `crates/folio-component-*/tests/golden/` | Each first-party component's own golden files (#118): `<sample>-<variant>.pdf.txt`, the pages of the sample its conformance suite builds (`tests/it/suite.rs`), checked by `tests/it/golden.rs`. |
| `crates/folio-syntax/tests/corpus/` | The parser's own corpus of `.fol` and `.fsty` files (round trips and incremental reparsing). |
| `fuzz/` | The `cargo fuzz` targets (nightly Rust), a workspace of its own; `fuzz/regressions/<target>/` keeps inputs that once failed. |
| `tests/golden/ooxml/` | OOXML golden files: `<name>.<docx or pptx>.txt`, the normalised text of each Office output of the corpus and of `folio-ooxml`'s minimal packages (below, Office checks). |
| `tests/golden/ooxml-editable/` | The same for some of the corpus's DOCX and PPTX outputs written easy to edit (`office = "editable"`). |
| `tests/pdf/`, `tests/office/` | The prototypes that verified the PDF and Office assumptions of SPEC §16.2, with their own READMEs; `tests/office` also holds the Office check (`check.py`, the Open XML SDK validator in `validator/`, the Windows probe `probe-outputs.ps1`). |

## Integration tests: one executable per crate

Each crate with more than one integration-test file builds them into one
executable, `tests/it/main.rs`, with each former file a module of it
(`tests/it/<name>.rs`), so a crate's integration tests link once and run
side by side in one harness (#1029). Cargo still finds the binary by
itself (`autotests` is on), and the executable is called `it` in every
crate:

```bash
cargo test -p folio --test it                 # all of folio's integration tests
cargo test -p folio --test it incremental::   # one former file, by its module
cargo test -p folio --test it incremental::a_one_character_edit_in_a_paragraph_does_not_rerun_the_cascade   # one test
```

Data a test reads stays where it was (`tests/check/`, `tests/promote/`,
`tests/golden/`, …), found through `CARGO_MANIFEST_DIR`; paths written
relative to the file (`include_bytes!`, `#[path]`) have one more `../`.
A proptest's `<name>.proptest-regressions` file sits beside its module in
`tests/it/`.

These stay executables of their own, each for the reason its crate's
`tests/it/main.rs` gives: `folio`'s `determinism` and `cancellation`,
`folio-cli`'s `toolchain`, `folio-core`'s `memory`, `folio-text`'s
`shaping_thread` and `folio-preview`'s `frames`, whose tests time frames in
Chromium and so run beside no other test. Crates with
one other test file (`folio-lsp`, `folio-preview`, `folio-release`) keep it
as it is.

**Shared helpers.** `crates/folio/tests/it/support.rs` holds what `folio`'s
test files share (#2148): worlds from a manifest and sources
(`support::world`, `match_pdf_world`, `corpus`), the parts of a written
Office file (`parts`, `read_part`), and readers of a build's pages,
diagnostics and styles (`pages`, `runs`, `diagnostics`, …). Look there
before writing a helper, and move one there when a second file needs it.
The check that a component depends on no workspace crate but the interface
is `crates/folio-component/tests/support/component_dependencies.rs`, which
each component's `tests/it/main.rs` includes as its module
`dependency_direction`. The TypeScript packages' tests that draw in Chromium
take the browser, the server of a page and its modules, React and the import
map from `packages/test/browser.mjs`.

**Adding a test file.** Put it in `tests/it/<name>.rs` and add `mod
<name>;` to `tests/it/main.rs`, in alphabetical order. A file left at
`tests/<name>.rs` still builds and runs, as an executable of its own,
which costs a link of the whole dependency tree, about 130 MB of disk and
a run on its own: keep it there only when it needs a process of its own,
and say why in `tests/it/main.rs`. A branch cut before #1029 that adds
`tests/<name>.rs` moves it with `git mv` after merging main.

## What runs when

| When | Command | What it checks |
| --- | --- | --- |
| On every pull request and every push to `main`, by hosted CI; locally to reproduce a failure | `scripts/check.sh` | The per-PR gate, cheapest steps first: rustfmt, the TypeScript packages (`npm run check` in the npm workspace of `packages/`: `tsc`, the viewer bundle check and each package's `node --test` suite, `npm ci` first when the lockfile changed), cargo-deny for both workspaces, clippy, the build of every target, every test (golden files, fuzz regressions and seeds on stable, determinism, PDF/UA-1), with the corpus-wide tests in their per-PR form (below), rustdoc, the wasm32 builds of `folio-render` and `folio-runtime`, the wasm32 check of `folio` (`tests/wasm` runs it, by hand), MSRV. |
| On main in each epic's profiling pass and at each milestone's close; on a branch when asked | `scripts/check.sh --full` | The same steps with every test in full (`FOLIO_TEST_FULL=1`). |
| On a branch that is performance work or changes the incremental machinery (query boundaries, cache keys, what is memoised); on main at the end of each epic, with `--base <main at the epic's start>` | `scripts/bench.sh` | The regression gate: instruction counts of the benchmarks of the group `compile` against a base (by default where the branch started); fails above 3%. A regression is found by comparing the regressed benchmark's callgrind profiles at both ends, function by function, ranked by the growth in instructions. Needs Valgrind and `gungraun-runner`. |
| When the gate runs on a branch that changes what every compile does past Style; on main at the end of each epic, with `--base <main at the epic's start>`; and at each milestone's close | `scripts/bench.sh --reference` | The same for the group `reference`: the full compiles of the reference document, which take long under Callgrind. |
| On a branch that changes what a frame of the live target evaluates (`#animate` frames, live regions' update path); in the passes of the live epics | `scripts/bench.sh --live` | The same for the group `live`: one frame of the acceptance lesson's animation and of its live region at a new value (#1307). |
| On a schedule (nightly or weekly) | `scripts/fuzz.sh [seconds]` | The fuzz smoke job: each target for 60 s by default. Needs nightly Rust and `cargo-fuzz`. |
| Nightly, on the reference machine; on a branch that is performance work; and on main at the end of each epic | `scripts/bench.sh --wall` | Wall-clock times of the M0 exit check (gated: 200 ms), the M1 exit check through `folio watch` (gated: 80 ms) and of the reference document against the targets of SPEC §14.1 (reported). |
| After changes to PDF output | `python tests/pdf/corpus.py` | veraPDF's profile of the PDF/UA part each PDF claims and text extraction; with `--ua2` every project as PDF/UA-2 (`tests/pdf/README.md`). |
| After changes to `folio-ooxml` or to what the DOCX and PPTX writers write | `python tests/office/check.py` | Every Office output of the corpus and `folio-ooxml`'s minimal packages: read as packages, the Open XML SDK validator (needs the .NET SDK; skipped with a note without it) and LibreOffice headless (below, Office checks). |
| When an epic or a milestone closes, on Windows with Microsoft 365 | `tests/office/probe-outputs.ps1` | Word and PowerPoint open the same packages without a repair and read them the same after a save; decks play their animations into a video (`tests/office/README.md`). |
| At each milestone close, and after moving a crate in `third_party/` to a new release | The aarch64 check (below) | The corpus gives the recorded digests on aarch64 as on x86-64, and `cargo test -p folio-pdf --test it colour::` passes there and on x86-64 without AVX2 (SPEC §2.4). |

### Hosted CI

`.github/workflows/ci.yml` runs the per-PR gate on GitHub Actions for every
pull request, drafts included, as merged with `main`, and for every push to
`main`. Each job runs one part of the gate through the same script, so a
failure is reproduced locally by the command in the table:

| Job | Command | Steps |
| --- | --- | --- |
| format and licences | `scripts/check.sh --only format` | rustfmt, cargo-deny for the three workspaces, RustSec advisories against the crates of `third_party/` |
| clippy and rustdoc | `scripts/check.sh --only lint` | clippy, rustdoc |
| build and test | `scripts/check.sh --only test` | the TypeScript packages and Folio Studio, the build of every target, every test in its per-PR form, Studio in Electron and the browser tests in Chromium among them |
| WebAssembly | `scripts/check.sh --only wasm` | the wasm32 builds, the module in Chromium against the native digests |
| MSRV | `scripts/check.sh --only msrv` | `cargo check` with the `rust-version` of `Cargo.toml` |

A pull request merges when every job passed on its head commit. A newer
push to the pull request cancels the run of the one before. The jobs use
the Rust version `RUST_TOOLCHAIN` names in the workflow; raise it there,
with the lints a newer clippy brings fixed in the same pull request. Tests
that are skipped where a tool is missing must run there, so the jobs fail
when Playwright, its Chromium, Electron, `xvfb-run`, LibreOffice or
Poppler is missing. Ubuntu's packages are installed by
`.github/scripts/apt-install.sh`, which gives up on a slow mirror and
tries the next.

Before a push, run `cargo fmt --all --check`, clippy on the crates you
changed and the tests your change affects. On Windows and macOS, CI runs
only Folio Studio's tests (below), it has no aarch64 Linux job, and it does
not run the other rows of the table above: the full tests, the benchmarks,
fuzzing, `tests/pdf/corpus.py` and `tests/office/check.py`. Run those
locally when the table says so.

Two more workflows run Folio Studio on Windows and macOS. On Windows they
run on every push to `main` that concerns them and on the pull requests
that change what they check, so that other pull requests do not wait for
them:

| Workflow | On pull requests that change | What it does |
| --- | --- | --- |
| `studio.yml` | `studio/`, `packages/` | the TypeScript packages' checks, then `cargo test -p folio-node --all-features --test it studio`: Studio's smoke test and its end-to-end tests (`studio/e2e`) in Electron |
| `studio-installers.yml` | Studio's packaging, `scripts/addon/`, `scripts/release/build-windows.ps1` | `folio.exe` and the unsigned installer built by `scripts/release/build-windows.ps1`, the installer installed on the runner and opened on the acceptance exam, and on the acceptance lesson, which it presents (`studio/scripts/check-package.mjs`; `scripts/release/check-present.mjs` checks `folio present`), then thrown away: nothing is published (`docs/studio-packaging.md`) |

A pull request on which they run merges when they passed too.

On macOS both run once a day on `main`, and by hand (*Run workflow* on the
Actions page). GitHub has few macOS runners and cancels a job that finds
none in a quarter of an hour, so a macOS run never holds back a merge: one
that was cancelled says nothing, and one that failed is filed as a bug.

### Per-PR and full tests

`scripts/check.sh` builds every target once, in the profiles `cargo test`
runs them in (`cargo test --no-run --all-targets`), so the test step builds
nothing more; clippy, rustdoc, the wasm32 build and check and the MSRV check keep
their own artifacts. After the build it removes the test and binary
executables in `target/debug/deps` that the build did not report: those of
earlier builds, whose hashes edits and merges changed, which would
otherwise pile up at about 130 MB each from gate to gate. Every test runs
per PR. `cargo test -p folio --test it check::`, `sources_read::`
and the corpus builds and leak checks of `folio-cli`'s `cli` and `leaks`
tests take the corpus projects side by side, one per core. Two tests run
lighter per PR than in full, where `FOLIO_TEST_FULL=1` (which `--full`
sets) runs them as before:

| Test | Per PR | In full |
| --- | --- | --- |
| `cargo test -p folio --test determinism` | One child process with the varied threads, time zone, locale, `SOURCE_DATE_EPOCH`, working directory and hash seeds builds every build of each project in parallel on one world, once; its outputs are compared with the recorded digests. | Two child processes, at the same time: each build in a fresh world, one thread, in reverse order; and every build of a project in parallel on one world after an edit and its revert, with the varied environment. Their outputs and diagnostics are compared byte for byte, then with `digests.txt`. |
| `cargo test -p folio-testkit --test it differential::` | 4 random sequences of edits, side by side. | 12 sequences. `FOLIO_DIFFERENTIAL_CASES` overrides both. |

Run a single test in full with `FOLIO_TEST_FULL=1 cargo test -p folio
--test determinism` or `FOLIO_TEST_FULL=1 cargo test -p folio-testkit
--test it differential::`.

Spell checking's tests load the repository's `dictionaries/`, as a host
loads them (SPEC §12.4, D-1587-1); Studio's smoke and end-to-end tests
name the folder in `FOLIO_DICTIONARIES`.

`cargo test -p folio-node --all-features --test it editor_rules::` compares
the rules that the editor has twice, in Rust and in the TypeScript packages:
the caret's moves, clicks and selections, the moves in a formula, and the
grid and hits of a drawing. It asks the core questions about the acceptance
exam and other documents, and `crates/folio-node/tests/editor-rules.mjs`
answers them with the packages (#2168). A rule changed on one side is changed
on the other; one added to both gets a question there.

`cargo test -p folio-testkit --test it roundtrip::` is the editor core's
exit check (SPEC §12.4, §15; #149), the same per PR and in full: 1,000
random edits made through the editor's transactions (typed text, split
and joined blocks, selections deleted across elements, fields, classes and hints, wrapped, inserted, deleted and moved
elements, and input-method compositions) on the acceptance exam and the
acceptance lesson, in sequences of 100, side by side. After each
sequence, every build of the world the editor changed has the outputs and
diagnostics of a world built afresh from the edited text, the edits each
call answered lead a view to the buffer's text, and undoing every step
gives back the original bytes and outputs (`folio_testkit::roundtrip`).
`FOLIO_ROUNDTRIP_EDITS`, `FOLIO_ROUNDTRIP_SEQUENCE` and
`FOLIO_ROUNDTRIP_SEED` set the number of edits, the length of a sequence
and the first seed, so that a longer run explores further and a failing
sequence can be rerun alone.

A schedule is up to the machine that runs it, for example a `cron` entry
that runs `scripts/fuzz.sh 600` and `scripts/bench.sh --wall` and mails
failures.

### Timing tests under load

A few tests time what they check on the wall clock: `cargo test -p folio
--test cancellation` (an edit stops a long query within milliseconds) and
the save tests of `cargo test -p folio-preview --test preview` (a file saved
in place is held until its writer closes it). They must pass when the
machine is loaded, as when several workers share it during
`scripts/check.sh`. The cancellation test lands each edit in a stage's own
work, in a world brought through the stages before it, and gives each stage
several attempts, one of which must stop in time, so that a thread the
scheduler leaves waiting does not fail it. After changing one of them, or
what it times, run it 20 times in a row with every core kept busy:

```bash
cargo test -p folio --test cancellation --no-run
for i in $(seq $((2 * $(nproc)))); do yes > /dev/null & done
for i in $(seq 20); do
  cargo test -p folio --test cancellation || break
  cargo test -p folio-preview --test preview saves_ || break
done
kill $(jobs -p)
```

`stress --cpu $((2 * $(nproc)))` or `stress-ng` gives the same load where
installed. The release build of the cancellation test (`cargo test --release
-p folio --test cancellation`) holds every compilation stage to 10 ms; that
bound is for a quiet machine.

## Golden files

Expected output lives in files and is compared exactly, except page
images, which are compared within a tolerance (below). After a change
meant to alter output, run

```bash
scripts/bless.sh
```

which rewrites every golden file (layout dumps, page images, shaped
paragraphs and the determinism digests), removes layout files whose build
or page is gone, and prints what changed. Review that diff, and the
changed images, before committing it: a difference nobody meant is a bug. `FOLIO_BLESS=1` on a single golden test does the same for
that test.

A layout dump lists each page, then every fragment, glyph run and shape on
it, indented by nesting, with positions relative to the fragment that holds
it and lengths in points rounded to hundredths. A fragment names the source
it is the box of (`main.fol:12:1`), a run its font by PostScript name,
size, width, glyph count and text. So a diff reads as "this paragraph moved
3 pt down" or "this line now breaks after a different word".

A page image is what `folio-render` draws of a page's display list, at
72 dpi on white, as PNG: what a reader sees, so it catches what the
renderer gets wrong and what a dump cannot show. The renderer uses scalar
float code whose results IEEE 754 fixes, so a page should give the same
pixels on every machine; the golden test still allows each channel of a
pixel to differ by 2 levels of 255 (`golden::TOLERANCE`), and fails on
anything more. Blessing rewrites an image only when a pixel changed. On a
failure the test writes the image it got to `target/golden/<name>.png` and
says how many pixels differ. The same test also sends every page's
display list through the wire format and back.

## Component conformance

Every component runs the conformance suite of `folio-component` (SPEC
§3.5, §14.2) in its own integration tests: a `Suite` made from a function
that makes the component, one or more `Sample` projects that use each of
its elements and together build for every target, and optional `Probe`
edits, run on `FolioHost` (`crates/folio-testkit/src/conformance.rs`),
which builds the samples with `folio` in worlds whose only component is
the one under test. A component crate includes that file by its path, as
`folio` includes the column container, so it needs only `folio` among its
dev-dependencies (the file imports `std`, `ecow`, `folio` and
`folio_component`; samples with shuffled versions are not supported yet):

```bash
cargo test -p folio-component-plot --test it suite::   # the plot runs the suite
cargo test -p folio-component --test it suite::        # the suite itself, on a toy host
```

The native first-party components run it (`plot`, `multicol`, `media`,
`inputs`, each in `tests/it/suite.rs`; the exam is a package, #1588), so `scripts/check.sh`
runs it through their integration tests, and each but `media` also checks the pages
of its sample against golden files of its own (`tests/it/golden.rs`,
`tests/golden/`), which `scripts/bless.sh` rewrites. The components'
golden tests use `folio-testkit` as a dev-dependency.

The suite checks declarations, determinism, totality and incremental
behaviour (the module documentation of `folio_component::conformance`
lists what each covers) and fails with every failure listed. Part of the
determinism check runs the same test again in a child process of the test
binary, with `FOLIO_CONFORMANCE_CHILD` naming the directory it writes its
builds to, another `RAYON_NUM_THREADS`, time zone and locale; a failure
there names the build that differs. An `unread` probe is an edit that
changes nothing the component's lints, aggregates and computed fields
read, made outside the instances' own markup (through a binding, say),
since an edit inside an instance's markup gives it a new location; a
`read` probe changes a field they read.

## Office checks

Hosted CI runs only the normal test suite and has no Windows runner with
Office (SPEC §14.2, decision D-88-1), so the Office checks run in three places:

- **Golden files**, in the normal test suite: `cargo test -p folio-testkit
  --test it golden::ooxml` normalises every DOCX and PPTX output of every
  corpus build, and the minimal packages of `folio-ooxml`'s writers, with
  `folio_testkit::ooxml::normalise` and compares the text with
  `tests/golden/ooxml/<name>.<ext>.txt`. The text lists every zip entry in
  package order with its compression, time stamp, "made by" system and Unix
  mode; an XML part follows pretty-printed,
  one element a line, attributes sorted with namespace declarations first,
  white space between elements left out and tabs and line breaks in text
  written as references; any other part is its size and SHA-256 digest. A
  diff reads as "this run lost its bold" or "this image changed".
  `scripts/bless.sh` rewrites them with the layout files. `cargo test -p
  folio-testkit --test it office_editable::` writes the corpus's DOCX and
  PPTX outputs easy to edit (`office = "editable"`, SPEC §11.5), checks that
  nothing in them is placed or sized by Folio's layout, that no element has
  more than a few styles and that slides leave their placeholders alone, and compares some of them with `tests/golden/ooxml-editable/`.
- **`python tests/office/check.py`**, after changes to `folio-ooxml` or to
  what the writers write: it writes the same packages (through the tests
  above, with `FOLIO_OOXML_OUT`) and checks that each reads as a package,
  passes the Open XML SDK validator (`tests/office/validator`, a .NET 8
  console application on `DocumentFormat.OpenXml`) and opens in
  LibreOffice headless. Without the .NET SDK it skips the validator with a
  note; `--require-validator` makes that a failure. `--fixtures` adds the
  hand-written files of `tests/office`, and `--out DIR` keeps the packages.
- **Word and PowerPoint**, when an epic or a milestone closes: the
  maintainer runs `tests/office/probe-outputs.ps1` on Windows on the
  packages `check.py --out` wrote (`tests/office/README.md`).

No corpus build writes an Office file yet: the corpus's DOCX build reports
that it wrote none, and is left out with a note. Once `folio::compile`
returns a file for a `docx` or `pptx` target, the golden test fails on its
missing golden file until it is blessed, and the check script picks it up.

## Determinism on another architecture

The determinism test compares the corpus outputs with digests recorded on
another machine, so it catches output that depends on the platform only
when it runs on one that differs. SVG figures are where that happened:
upstream crates called the platform's maths library, and an arrowhead in
`tests/corpus/figures` turned by a different last bit on aarch64 (#300).
They are now patched to call `libm` (`third_party/README.md`), as are the
crates that read PDF figures converted to SVG (#304; the figure
`tests/corpus/figures/assets/spectrum.pdf` turns its colours' last bits
into visible ones), and the corpus gives the same digests on x86-64 and
aarch64. The colour conversion and JPEG 2000 decoding of those figures
(`moxcms`, `hayro-jpeg2000`) also fused multiply-adds on some targets
only and picked SIMD paths by CPU at run time, so the same figure could
convert to other colours even on two x86-64 machines (#312); their
patched copies compute the same everywhere. `cargo test -p folio-pdf --test it colour::`
converts `crates/folio-pdf/tests/data/colour.pdf` and compares a digest
recorded on x86-64 with AVX2; `third_party/README.md` says how to run it
under QEMU on aarch64 and on x86-64 CPUs without AVX2 or SSE 4.1.

To check it on an aarch64 machine (Linux, or macOS on Apple Silicon), run
the determinism test there:

```bash
cargo test -p folio --test determinism
```

On x86-64 Linux, the corpus can be built for aarch64 and run under QEMU's
user-mode emulation instead. The test itself starts child processes, which
emulation runs only when binfmt_misc is set up for aarch64, so build the
corpus with the command line and compare the digests:

```bash
apt-get install qemu-user gcc-aarch64-linux-gnu libc6-dev-arm64-cross
rustup target add aarch64-unknown-linux-gnu
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
    cargo build --release -p folio-cli --target aarch64-unknown-linux-gnu
for dir in tests/corpus/*/; do
    out=$(mktemp -d)
    cp -R "$dir" "$out/project"
    QEMU_LD_PREFIX=/usr/aarch64-linux-gnu qemu-aarch64 \
        target/aarch64-unknown-linux-gnu/release/folio build --root "$out/project" >/dev/null
    sha256sum "$out"/project/out/*.pdf
done
```

The command line names a project's outputs after its entry file
(`main.pdf`, `main-exam.pdf`), the digest files after the project
(`figures.pdf`, `exam-exam.pdf`); each digest must appear in the
project's file in `crates/folio/tests/determinism/digests/`.

## The acceptance exam

`tests/corpus/acceptance` is the acceptance exam of SPEC §15: an A-level
physics paper on mechanics, electricity and waves, written as a teacher
would write it, that the M1 and M2 exit criteria are judged on. It is
written with the exam component (SPEC §13.1) and builds two variants in
one numbering group: `exam`, the question paper of eight pages with ruled
answer space, and `markscheme`, its mark scheme of seven pages with each
answer in a box, its mark codes and notes for the marker. Seven questions
(`#question(marks: n)`, each with its total line) hold parts and sub-parts
(`#part(marks: n)`), each part an `#answer(lines: n)` with `#mark` codes
and, in places, a `#markscheme-note`; the paper's total comes from
`#exam.total-marks()`. It uses inline and display maths, a display inside
a question and numbered, labelled equations in the data section (one of
them `$:tex …$`); quantities, units and numbers (`#qty`, with an
uncertainty and an angle) and a semantic vector; references to equations,
figures and questions, and page references to a later and an earlier
page; footnotes outside the questions and in a question, a part and an
answer; a bulleted list with a marker; a table (`#grid`) inside a
question; and two numbered figures inside questions: a force diagram
with arrowheads as SVG (`assets/sledge.svg`, its letters drawn as
strokes, as it was made before Folio set the text of SVG images in the
project's fonts) and an oscilloscope trace as PNG (`assets/trace.png`, generated: a sine of
period 4 and amplitude 2.5 divisions on a 10 × 8 grid).

It is checked as every corpus document is (layout dumps and page images,
PDF/UA-1, determinism, the command line), and by `folio check --leaks`
(`crates/folio-cli/tests/it/leaks.rs`); its golden page images are reviewed
by hand, and a change to them is reviewed as a change to what a teacher
sees. The M1 exit check of `scripts/bench.sh --wall` (`watch-edit`)
previews its `exam` variant.

## The acceptance lesson

`tests/corpus/lesson` is the acceptance lesson of SPEC §15, which the M4
exit criterion is judged on: a Year 12 lesson on projectile motion in
twenty slides. It builds `slides` as step pages in PDF and as a PowerPoint
deck, and `handout` as a PDF of one page per slide in its final state
(`animation: flatten`), the two in one numbering group. Its slides use:

- a slide master with a layout, a title slide made from the document's
  title, slides broken at level-2 headings and at explicit `#slide`s, and
  speaker notes from footnotes, which the handout leaves out;
- `#pause`, `#only`, `#uncover` and `#alert`, lists revealed one item per
  step (a scoped rule, `#rule list { reveal: true; }`), `step: next` on
  the worked answers, a `:step` rule on a drawing's arrow, and `entrance`
  and `transition` effects;
- a `#draw` diagram whose arrows appear on later steps, and plots of
  functions and of data from a CSV file (`assets/ranges.csv`), with
  series inside `#only` and `#uncover` (#919);
- an `#animate` of the ball's flight, which shows its final state;
- countdowns started on a step and by a button, sliders, a choice and a
  `#live` region whose graph the sliders redraw, with two samples: sample
  pages in the slides, small multiples in the handout (`live-static:
  grid`), where the sliders are hidden;
- a slide with more text than its body holds, on purpose: PowerPoint gets
  it shrunk to fit (SPEC §11.3), and the PDF continues it on a second page
  of its master with a `page-overflow` warning (§7.1);
- the worked answers as ruled answer space in the handout, which the leak
  check keeps the answers out of (`crates/folio-cli/tests/it/leaks.rs`).

It is checked as every corpus document is (layout dumps and page images,
normalised PPTX, PDF/UA-1, determinism, the command line), and its PPTX
by `tests/office/check.py`. Its golden pages are reviewed by hand, and a
change to them is reviewed as a change to what a teacher sees.

## The strict project

`tests/corpus/strict` is a worksheet on circuits and its mark scheme
(`exam` and `markscheme` in one numbering group) that brings what M2 added
to projects into the corpus tests, which otherwise only unit tests reach
(#605):

- strict mode (SPEC §5.5) for `questions/**`, with the sizing hints strict
  mode allows (an image's `width`, a grid's `column-tracks`), and an
  overrides sheet (`styles/overrides.fsty`) whose id rules style two
  labelled elements;
- a `#styled` span with a token (SPEC §5.4) in `main.fol`, which is not
  strict;
- a `[leaks] allow` phrase (SPEC §6.4) that the build needs: the subject,
  in the PDF's metadata, repeats the words of a marker's note that the
  paper hides, and without the phrase the leak check, which strict mode
  runs in every build, reports it;
- a `folio.lock` (SPEC §4.1) with a binding of `question` to the exam
  component and a `[[font]]` entry for its project font;
- a project font, Fira Math (`fonts/FiraMath-Regular.otf`, a copy of the
  math layout's test font, under the SIL Open Font License, its licence
  beside it), in which the formulas are set (`math-font`); the project's
  own `.gitattributes` keeps the font's bytes from line-ending conversion;
- an SVG figure with text (SPEC §11.1, `assets/circuit.svg`), whose labels
  name a bundled family, a generic family or none;
- a table whose rows come from a CSV file (`data/readings.csv`).

The corpus tests read a project's `folio.lock` and fonts as the loader
does: `folio_testkit::corpus::Project` keeps them among its files and
gives them to its worlds.

Project names in the corpus have no hyphen: the command-line test reads
the project from a digest's file name up to the first `-` or `.`.

## Adding a corpus document

1. Add a project directory under `tests/corpus/` with `folio.toml`,
   `main.fol` and its stylesheets, as the existing ones do. A font in its
   `fonts/` needs a `.gitattributes` beside it that marks it `-text`, as
   `strict` has: the corpus is otherwise text with LF line endings.
2. Run `scripts/bless.sh` to write its layout golden files and its
   determinism digests, and read the dumps to check the layout is right.
3. Mention what it covers in `tests/pdf/README.md`, which lists the corpus.

## Fuzzing

`scripts/fuzz.sh` seeds each target from the corpora, builds the targets
with `cargo fuzz`, and runs each in turn. The targets' bodies are in
`crates/folio-testkit/src/fuzz.rs`:

| Target | Checks |
| --- | --- |
| `markup` | Parsing content markup is lossless. |
| `stylesheet` | Parsing a stylesheet is lossless. |
| `fmt` | Formatting content or a stylesheet (the first byte chooses) does not fail as `Unsound` on a file without syntax errors, and gives a file without syntax errors that parses to an equivalent tree and is formatted already. |
| `reparse` | After each edit of a sequence to a file, an incremental reparse equals a full parse, and node identities follow the edit. Its seeds include, for each corpus file, delimiters typed and deleted again, and the file made dense with syntax errors with a binding typed into it a character at a time. |
| `style` | Evaluating content and matching a stylesheet's selectors against it finishes without a panic, within small evaluation limits. |
| `nesting` | A script that nests content, arrays, dictionaries, closures and arguments by applying wrappers in loops compiles to PDF on a 2 MiB stack, or stops at the nesting limit, without a panic or a stack overflow. |
| `differential` | After each edit of a random sequence to a corpus project, applied in place (`World::edit_source`, `World::set_manifest`, `World::set_file`), every build, in every version, has the outputs, the diagnostics and the span maps of its pages (spans resolved to byte ranges) of a world built afresh from the same files. The edits insert markup, scripts, equations, labels and references, footnotes (one long enough to split across pages), page-number references and images into content, and rules with box properties, widows and orphans, page breaks, page sizes and per-page footnote numbering into stylesheets; they change the manifest's language, versions, variants, targets and numbering groups, edit the text of data files (CSV, bibliographies, SVG drawings) and replace images with others or with one that does not decode. It catches stale results in the memoised queries and in the shaping, line-break and page caches, which live outside salsa, among them the page cache's queue of carried notes and the layout passes that settle page references. |
| `document` | Evaluating content markup and building its document tree, with no stylesheet, finishes without a panic. |
| `compile` | A whole build of content with a stylesheet generated from the property registry (each three bytes a selector, a property and a value of its type, among them huge, zero, negative and non-finite lengths and numbers, and page sizes past PDF's limits) goes through pages and the PDF writer without a panic. |
| `manifest` | Reading a `folio.toml` finishes without a panic, and every build of a valid one compiles a small document. |
| `lockfile` | Reading a `folio.lock` beside a fixed manifest finishes without a panic, and a valid one compiles. |
| `wire` | Decoding a display list message of `folio-render`'s wire format finishes without a panic, and what decodes encodes to a message that decodes to the same. |
| `tex` | Reading the body of a LaTeX equation (`$:tex …$`) into the math tree finishes without a panic, within the nesting limit, and every error of the build points into the file. |
| `omml` | A LaTeX formula, in the line and as a display, is written to Word and PowerPoint as Office Math whose every part is well-formed XML. |
| `image` | An image file of any bytes is read, written to PDF (embedded, or converted under PDF/UA) and rendered without a panic. |
| `template` | A Word or PowerPoint template of any bytes is read, and a document written on a Word one, without a panic. |
| `data` | A script reads a data file as text, JSON, TOML, CSV, YAML, BibTeX or CSL-JSON (the first byte chooses), and a bibliography is listed, without a panic. |
| `font` | A document set in a project font of any bytes goes to PDF, to Word with its fonts embedded and to page images without a panic. |
| `package` | A package's `folio-package.toml`, entry file and the document that uses it (separated by NUL bytes) check without a panic. |
| `portable` | The zip of a portable project is read without a panic; what reads packs to the same files again and is imported, with every build and the leak check. |

An input of `differential` is a project (by index, or `@name\0`) and up
to six edits of five bytes, `[file, lo, hi, len, snippet]`
(`fuzz::Edits::decode`). `len` shifted right by four gives the kind: below
12 a source edit, which removes `len`'s low four bits of characters; 12 and
13 a manifest edit (`fuzz::MANIFEST_EDITS`); 14 a data file's text edit;
15 an image replaced (`fuzz::IMAGE_EDITS`). A manifest the world refuses
is skipped. Committed inputs are pinned to the changes they make
(`differential_regressions_make_their_edits`), as
`Change::describe` writes them.

The `differential` harness also runs as a property test on stable:
`cargo test -p folio-testkit --test it differential::` checks 4 random
sequences of 6 edits beyond the seed corpus per PR, 12 in full
(`FOLIO_TEST_FULL=1`). `FOLIO_DIFFERENTIAL_CASES=<n>`
runs more, and a failure names its seed, which
`FOLIO_DIFFERENTIAL_SEED=<seed> FOLIO_DIFFERENTIAL_CASES=1` reruns alone.
`crates/folio/tests/it/incremental.rs` checks that results are reused: a
one-character edit in a paragraph does not re-run the cascade, and a
reflow confined to one page takes the other pages from the page cache.

When a target fails, libFuzzer writes the input to `fuzz/artifacts/<target>/`.
Reproduce it with `cargo +nightly fuzz run <target> <file>`, fix the bug,
and commit the input to `fuzz/regressions/<target>/` with the fix;
`cargo test -p folio-testkit --test it fuzz::` replays it from then on.

## Benchmarks and the reference document

`folio_testkit::refdoc` generates the reference document of SPEC §14.1
(100 A4 pages, 30 figures, 400 display equations, 20 tables, and
footnotes) and smaller
documents in the same proportions, the same on every machine. Equations
are numbered display formulas, and running text holds inline ones. Tables
are `#grid` tables with a `|---|` header row; every fourth table, from the
second, has 45 rows, more than the 35 or so a page holds, so it breaks
across pages and its header repeats. Figures are floats (SPEC §7.5): most
are placed where they stand when they fit (`auto`), every fifth from the
first at the top of a page and every fifth from the third at its foot.
Their bodies are text, stand-ins of about their size until graphics (M4)
land; replace the stand-in when they do. Sixty footnotes hang from
sentences of the running text, one in ten long enough that it may split
across pages. Re-tune `refdoc::CHARS_PER_PAGE` if `cargo test -p
folio-testkit --test it refdoc::` says the page count is off; the reference
document itself, which that test does not build, had 100 pages when it
was last tuned (#85).

`refdoc::generate_paper` generates an exam paper written with the exam
component (SPEC §13.1), built as `exam` and `markscheme` in one numbering
group: questions with parts and subparts, marks, answers that are ruled
answer space (with formulas) or measured answer space (text alone) in the
paper and boxes with mark codes and notes in the mark scheme, data tables,
display equations, a block the paper hides (`display: hidden`), a project
element (`#element info`) with a render template, references to questions
and `#exam.total-marks()`. Until #564 and #565 are fixed, it has no
footnotes, and formulas only inline in ruled answer space: none in measured
answer space or hidden content.

`refdoc::generate_variants` generates the same document with three
variants (`exam`, `markscheme` with a stylesheet overlay that sets it at
10pt, `teacher`) and an answer at the end of every page that only the last
two show (they run a little longer); the exam is `refdoc::generate`'s
document unchanged. `refdoc::Edit` holds the edits the benchmarks make:
a word in the middle, and the body's font size.

The instruction-count benchmarks (`cargo bench -p folio-testkit --bench compile`), in three groups. `scripts/bench.sh` runs the group `compile`, `scripts/bench.sh --reference` the group `reference` and `scripts/bench.sh --live` the group `live`; Gungraun takes the filter `compile::<group>::*`.

| Benchmark | Group | What it runs |
| --- | --- | --- |
| `compile_cold m0_exit` | `compile` | The M0 exit check: the ten-page document from source to PDF in a fresh world. |
| `compile_cold exam`, `notes` | `compile` | Corpus documents from source to PDF in a fresh world. |
| `recompile_after_edit m0_exit` | `compile` | The ten-page document recompiled to PDF after a word in its middle is replaced by a longer one. |
| `compile_reference_cold reference` | `reference` | The full compile of SPEC §14.1: the reference document from source to PDF in a fresh world. A warm full compile, in a fresh world of a process that has compiled once, counted within 0.5% of it (#85), so it has no benchmark of its own; `folio-wall`'s `reference-full` times it. |
| `recompile_reference_after_edit reference` | `reference` | The reference document recompiled to PDF after the same one-word edit. |
| `preview_after_edit reference` | `compile` | The preview path: the reference document laid out again to its pages, without emit, after a word in its middle is replaced by a longer one. |
| `check_after_edit reference` | `compile` | The check path (`folio check`): the reference document checked again after the same one-word edit, every stage before Emit and the PDF writer's check, without writing the PDF. |
| `restyle reference` | `compile` | The preview path after a stylesheet edit: the reference document's body font size changes from 11pt to 12pt. |
| `compile_variants one`, `three` | `compile` | The ten-page document with three variants from source to PDF in a fresh world: the teacher's variant alone, and all three one after another. |
| `compile_paper exam_and_markscheme` | `compile` | The generated exam paper (15 questions, about ten pages) and its mark scheme from source to PDF, one after the other, in a fresh CI world, which runs the leak check in every compile: tables, render templates, answer space and hidden blocks measured in discarded layouts, the common tree, and the exam component's lints and aggregate. |
| `export_docx markscheme` | `compile` | The first Word export of the generated mark scheme, in a world that has compiled its PDF: headings, tables whose cells hold formulas, render templates and answer space (#1999). |
| `export_pptx lesson` | `compile` | The first PowerPoint export of the acceptance lesson's variant `native`, in a world that has compiled its PDF: steps, animations, live regions, and drawings and plots as shapes. In `slides`, whose drawings are pictures, drawing and compressing the pictures' PNG fallbacks is about 70% of the count and would hide the writer's own (#1999). |
| `parse reference` | `compile` | Parsing the reference document's markup. |
| `animate_frame lesson` | `live` | A frame of the acceptance lesson's animated slide while its animations run (SPEC §10.3): the projectile and the growing velocity graph called at a time no frame used before, redrawn on the step's page, the page's display list encoded (`folio_testkit::live_budget`). The setup compiles the lesson for the live target and draws one frame. |
| `region_frame lesson` | `live` | The acceptance lesson's live region at a slider value not rendered before (SPEC §10.6): its sub-pipeline, its box composed into the page, the page's display list encoded. The setup compiles the lesson, warms the region's sub-pipeline and renders one value. |

Callgrind counts only the benchmark's own thread. The benchmarks run with
one `rayon` thread (`RAYON_NUM_THREADS=1`), and with one thread
`folio-text` shapes on the calling thread instead of handing paragraphs to
its shaping pool, so every count includes all the shaping its compile does
(`crates/folio-text/tests/shaping_thread.rs` checks this). The preview
benchmarks go through one function, `preview`, which stops at the pages;
the check benchmarks call `folio::check`, which also runs the PDF writer's
check and gathers the diagnostics.

`scripts/bench.sh` fails when a benchmark of the baseline or of this
checkout records 0 instructions, which means Callgrind counted nothing,
rather than reporting it as a regression of +inf% or an improvement of
100%. On Linux it links both builds with `-z separate-code`, appended to
the rustflags the environment already sets (`RUSTFLAGS`, or
`CARGO_ENCODED_RUSTFLAGS` when set): Rust links with LLD on x86_64 Linux,
and Valgrind 3.22 cannot always read the symbols of a binary LLD lays out
without it (#662). Rustflags in Cargo's config files do not apply to the
gate's builds.

`folio-wall` (`scripts/bench.sh --wall`) prints four reports, each against
the limits of SPEC §14.1 and §15:

- scenarios, each run 20 times after a warm-up and judged by its 95th
  percentile: the M0 exit check (gated: 200 ms); the M1 exit check
  (`watch-edit`, gated: 80 ms), which serves the acceptance exam
  (below) with `folio watch`'s preview (`folio-preview`), watching a
  temporary copy on disk, writes an edit of a quantity on the third page
  of its question paper to it and times until a websocket client has the
  display lists of the pages the edit changed; the same edit timed to the completed canvas
  (`watch-paint`, gated: 80 ms), until the viewer in Chromium, driven by
  `crates/folio-preview/tests/paint.cjs`, shows the edited page with every
  glyph drawn (some, at worst, from another quarter-pixel offset until the
  right one arrives), with the few milliseconds Playwright takes to tell
  Node.js; it fails if a frame with holes was shown, and runs
  only when Node.js can load Playwright and its Chromium, so a machine
  without them does not check this gate; an edit on a page with a 4 MB
  photograph that the client shows, timed to the first update it receives
  and decodes (`watch-image`, reported against 80 ms), which the
  photograph's bytes no longer join after the first; the reference document's
  full compile, one-word edit to PDF, one-word edit to the pages (the
  preview of the M1 exit check: 80 ms), one-word edit checked without
  emit (reported only), stylesheet edit, and the ratio of
  three variants in parallel to the same three builds each in a process of
  its own at once (`variants-apart`; target 1.2×, D-859-2), with the limit
  against the teacher's variant alone (2×; the tables below that give 1.3×
  record the target before D-859-1) (all but the
  M0 exit check are release criteria and only reported); and the generated
  exam paper and its mark scheme compiled as `compile_paper` does
  (`paper`, reported only); and one frame of the live target as the group
  `live` counts it, the lesson compiled once and kept between runs: a
  frame of its animated slide (`live-animate`, against 60 frames a second,
  limit 30) and its live region at a new slider value (`live-region`,
  against one frame, limit three), both reported only (#1307); and the
  live targets of SPEC §14.1 in process (#1310): the next step of the
  lesson presented with every step laid out ahead, the session moved and
  its dynamic elements and region painted in (`live-step`, against one
  frame, limit two), a second of its animation, sixty frames back to back
  (`live-second`, against a second, limit two), and its slider dragged to
  a new value through the runtime's session to the repainted, encoded
  page (`live-slider`, against one frame, limit three), reported only;
  the window's drawing of a step in Chromium is `present.cjs`'s check of
  one frame;
- among the scenarios, the other rows of SPEC §14.1 (#165, D-165-1;
  workloads in `folio_testkit::targets`), reported only: a structural edit
  in the editor to all the core lays out for its pages, with the caret
  maps of two of them, before it is handed to the window (`structural-question`, a
  question inserted into the acceptance exam; `structural-figure`, a figure
  dragged in the reference document); a paragraph inserted near the start
  of the reference document, which reflows every page after it, to its own
  page's display list (`reflow-first`); a word added in the multicol
  project's balanced column set, the page stage alone (`rebalance`) and
  from the edit (`columns-edit`); the reference document built from disk by
  a new process, from its start to its exit, with the font cache and the
  system's file cache warm (`cold-full`); and the first Office export of a
  project that is open and laid out, the reference document to Word
  (`docx-export`) and a deck of 40 slides to PowerPoint (`pptx-export`),
  with the same in a fresh world beside them (`docx-full`, `pptx-full`).
  Unless `--iterations` is given, a scenario whose runs have taken 20
  seconds stops there, after five runs at least, and says so;
- stages of the reference document's PDF build: the median and 95th
  percentile of applying the edit, `evaluate`, `document`, `style`,
  `text`, `lines`, `pages` and emit (with the build's checks), for a full
  compile, a one-word edit and a stylesheet edit, measured by calling the
  public queries in pipeline order;
- typing: one character every 100 ms into a paragraph in the middle of the
  reference document (40 by default, `--keystrokes N`), each timed from
  the edit to the pages, against the M1 exit check's 80 ms;
- peak memory (Linux only; `--only memory`): an editing session on the
  reference document in three processes, one after another, and the most
  any of them held after each part: compiled, laid out for the editor, 40
  letters typed, a figure dragged and the font size changed, and exported
  to PDF and Word. It is the core alone, without the memory Node.js and
  Electron add in Studio's core process.

The keystroke to the painted page is measured in Folio Studio, not here:

```bash
npm ci --ignore-scripts && node node_modules/electron/install.js
npm run check                         # builds the packages and Studio
cargo build --release -p folio-node
cp target/release/libfolio_node.so /tmp/folio_node.node
FOLIO_DICTIONARIES=$PWD/dictionaries FOLIO_NODE_ADDON=/tmp/folio_node.node \
    xvfb-run -a node_modules/electron/dist/electron \
    --no-sandbox studio/dist/main/smoke.js tests/corpus/acceptance exam
```

`typing.keyPressToPaint` in the JSON it prints has the median and the 95th
percentile, against two frames (33 ms).

### Figures at milestone close

The reference machine of SPEC §14.1 is the project's `folio` cloud
environment. Each milestone's close records `scripts/bench.sh --wall` there:
two runs, back to back, on an otherwise idle container after
`target/release` was removed. A 95th percentile moved by up to 12%
between runs, and the typing session's, from 40 keystrokes, by a third (M1 close).

M1 close, 27 November 2026, at `7c53648`; 4 cores of an Intel Xeon at
2.10 GHz, 16 GB; the reference document had 97 pages. Run 1 / run 2:

| Scenario | Median | p95 | Target | Limit | Status |
| --- | --- | --- | --- | --- | --- |
| `m0-exit` | 27.8 / 30.2 ms | 33.1 / 37.2 ms | | 200 ms | ok |
| `reference-full` | 247.3 / 266.3 ms | 269.9 / 295.1 ms | 400 ms | 1,000 ms | ok |
| `reference-edit` | 191.6 / 194.8 ms | 222.6 / 221.3 ms | | 600 ms | ok |
| `preview-edit` | 71.6 / 75.2 ms | **81.5 / 86.1 ms** | | 80 ms | **over the limit** in both runs |
| `watch-edit` (M1 exit check) | 21.6 / 21.5 ms | 27.6 / 25.0 ms | | 80 ms | ok |
| `check-edit` | 85.2 / 85.5 ms | 97.9 / 92.2 ms | | | reported |
| `stylesheet-edit` | 224.8 / 230.6 ms | 241.3 / 266.1 ms | 400 ms | 1,000 ms | ok |
| three variants against one (p95) | | 1.38× / 1.30× | 1.3× | 2× | over the target, within the limit |
| typing, 40 characters, edit to pages | 66.1 / 70.7 ms | **82.4 / 110.2 ms** (max 89.7 / 113.3) | | 80 ms | **over the limit** in both runs |

Emit took 124 ms (median) of the 229 ms full build in run 1.

After #409, 28 November 2026, at `32a2667`, on the same machine; the
reference document had 98 pages. #409 removed the world's drop from the
edit scenarios' timing, made built-in property lookups cheap, and
memoised font runs. Run 1 / run 2:

| Scenario | Median | p95 | Target | Limit | Status |
| --- | --- | --- | --- | --- | --- |
| `m0-exit` | 24.7 / 23.9 ms | 26.3 / 31.7 ms | | 200 ms | ok |
| `reference-full` | 216.0 / 219.1 ms | 248.9 / 252.0 ms | 400 ms | 1,000 ms | ok |
| `reference-edit` | 148.6 / 146.8 ms | 155.5 / 185.5 ms | | 600 ms | ok |
| `preview-edit` | 40.9 / 39.9 ms | 46.9 / 58.9 ms | | 80 ms | ok |
| `watch-edit` (M1 exit check) | 19.7 / 19.3 ms | 24.3 / 21.4 ms | | 80 ms | ok |
| `watch-paint` | 26.2 / 25.3 ms | 29.5 / 28.2 ms | | 80 ms | ok |
| `watch-image` | 12.4 / 12.3 ms | 12.9 / 13.2 ms | | 80 ms | ok |
| `check-edit` | 50.2 / 49.1 ms | 52.3 / 54.5 ms | | | reported |
| `stylesheet-edit` | 169.7 / 163.5 ms | 182.5 / 181.6 ms | 400 ms | 1,000 ms | ok |
| three variants against one (p95) | | 1.53× / 1.20× | 1.3× | 2× | over the target in run 1, within the limit |
| typing, 40 characters, edit to pages | 45.5 / 49.0 ms | 66.2 / 55.1 ms (max 71.1 / 56.7) | | 80 ms | ok |

The typing session pauses 100 ms between keystrokes, and on this machine an
edit after a pause takes 10–15 ms longer than the same edit back to back,
with the same instruction count: the machine's caches or clock go cold
while it idles. Its figures carry that.

For #165, 24 December 2026, in a container of 4 cores: every row of SPEC
§14.1. Runs 1 and 2 are M8's second profiling pass at `96df90cc`, one full
run of the pass each, with nothing else running. The two exports are those
of #1999 instead, 15 iterations a run, and the keystroke in Studio is from
23 December (`d3dfb584`). The 95th percentiles:

| Row of §14.1 | Measured by | Run 1 / 2 | Target | Limit | Status |
| --- | --- | --- | --- | --- | --- |
| Typing, the core's display list | `typing-fast` | 1.3 / 1.5 ms | 5 ms | 10 ms | met |
| Typing, keystroke to the painted page | Studio's smoke test, three runs | 24.6 / 26.2 / 24.2 ms | 33 ms | 50 ms | met |
| Structural edit, a question in the exam | `structural-question` | 26 / 21 ms | 50 ms | 120 ms | met |
| Structural edit, a figure in 100 pages | `structural-figure` | 110 / 79 ms | 50 ms | 120 ms | over the target |
| Edit in a paragraph, preview repaint | `watch-paint` | 31 / 29 ms | 30 ms | 80 ms | at the target |
| Reflowing edit, first visible page | `reflow-first` | 70 / 62 ms | 150 ms | 600 ms | met |
| Re-balance of one column set | `rebalance` | 2.8 / 2.6 ms | 2 ms | 10 ms | over the target |
| Live: next step | `live-step` | 0.1 / 0.1 ms | 16.7 ms | 33.3 ms | met, in process |
| Live: continuous animation, a frame | `live-animate` | 1.8 / 1.9 ms | 16.7 ms | 33.3 ms | met, in process |
| Live: slider | `live-slider` | 5.9 / 5.4 ms | 16.7 ms | 50 ms | met |
| Cold full compile | `cold-full` | 388 / 335 ms | 1,500 ms | 4,000 ms | met |
| Warm full compile | `reference-full` | 288 / 279 ms | 400 ms | 1,000 ms | met |
| Stylesheet edit | `stylesheet-edit` | 259 / 207 ms | 400 ms | 1,000 ms | met |
| Word export, 100 pages | `docx-export` | 145 / 145 / 162 ms | 150 ms | 500 ms | at the target: over it in run 3 |
| PowerPoint export, 40 slides | `pptx-export` | 344 / 358 / 349 ms | 150 ms | 500 ms | over the target |
| Three variants against three apart | `variants-three` | 0.98× / 1.02× | 1.2× | 2× one variant | met |
| Peak memory, an editing session | `memory` | 231 / 232 MB | 300 MB | 600 MB | met |

Medians of one scenario differed by up to 40% between runs, and a 95th
percentile by up to half (`rebalance`); peak memory did not differ. Before
#1906 and #1907 the figure moved in 100 pages took 6 to 7 s, the PowerPoint
export about 1.1 s and the editing session 1,675 MB, all over their limits.

#1999 measured both exports before and after it on the same main
(`4f4c05b1`), in turn, three runs each. Word: medians 172, 167 and 169 ms
before, 137, 138 and 135 ms after; 95th percentiles 176, 172 and 175 ms
before. PowerPoint did not move (medians 305, 300 and 300 ms before, 303,
301 and 292 ms after): what is left there is mostly the builds of live
regions' samples, their overflow check and the sampled animations, which
run one after another.

With #1906 (23 December 2026, in another container), an
editor's caret maps are made for the pages it shows alone. Three runs of 20
iterations give `structural-figure` 80 to 84 ms at the median and 88 to
89 ms at the 95th percentile, over the target and within the limit, where
the code before took 7,347 and 9,722 ms there (5 iterations);
`structural-question` 20 and 23 ms; and the peak memory of the session
233 MB, within the target. About half of `structural-figure`'s time is the
compile of the pages, a fifth the index of the places they show, a tenth
each their display lists and the caret maps of the two pages in view.
