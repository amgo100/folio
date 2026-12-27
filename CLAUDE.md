# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository. Every session loads it whole, so it holds only rules and facts that most work needs.

## Project status

Folio is a typesetting system, written in Rust, that compiles one semantic source into PDF, DOCX, PPTX and live presentations. Its primary use is teaching material: exams with mark schemes, notes, handouts and lesson slides from shared sources.

- **Milestones**: M0 to M8, E1 (embedding), S1 to S3 (Folio Studio, the editor) and D1 (themes) are finished; **M9 "Before 1.0"** is in progress. SPEC §15 is the roadmap.
- **Releases are paused** (D-75-6): Release 0.1 is not cut, no release key exists and nothing is published. The version is a pre-release, set by `scripts/release/set-version.sh`; the maintainer uses its Windows build (`docs/release.md`).

## Where to look

| File | What it holds |
| --- | --- |
| `docs/SPEC.md` | The design, and the single source of truth. Over 1 MB: list its headings (`grep -n '^#' docs/SPEC.md`) and read the sections you need. |
| `docs/code-map.md` | What each crate and package holds, with modules and types. Read the section of the crate you work on. |
| `docs/history.md` | What each milestone added, with issue and decision numbers. Search it for `#1234`, `D-1234-1` or a property name; do not read it whole. |
| `tests/README.md` | The test layout, what runs when, golden files, fuzzing, benchmarks and their figures. |
| `docs/guide/` | The user guide; its examples and references are tested. `CHANGELOG.md` says what users can do. |
| `docs/addon.md`, `docs/agents.md`, `docs/studio-packaging.md`, `docs/release.md`, `docs/security-review.md` | Embedding, portable copies for agents, Studio's installers, releases, untrusted input. |

Main directories:

- `crates/`: the workspace. `folio-core` holds the stages from evaluation to layout that are not crates of their own yet; `folio` is the library (`folio::World`, `folio::compile`) with the DOCX and PPTX mapping and the bundled packages, the exam among them (`crates/folio/packages/exam`); `folio-cli` is the `folio` binary; `folio-testkit` is the test infrastructure. `crates/folio-wasm` and `fuzz/` are workspaces of their own.
- `packages/` (the `@folio/*` TypeScript modules) and `studio/` (Folio Studio, Electron): one npm workspace.
- `tests/corpus/` (one project per directory), `tests/golden/`, `tests/office/`, `tests/pdf/`.
- `third_party/`: patched copies of crates.io releases.

## Build, lint and test

Rust edition 2024, MSRV 1.95 (`rust-version` in `Cargo.toml`). `tests/README.md` has the detail behind this section.

**Hosted CI is the gate.** It runs `scripts/check.sh` on every pull request, drafts included, and on every push to `main`, one job per part (`scripts/check.sh --only format|lint|test|wasm|msrv`). A PR merges only when all its jobs passed on its head commit.

**Before a push**, run only:

```bash
cargo fmt --all --check
cargo clippy -p <crate> --all-targets --all-features --locked -- -D warnings   # each crate you changed
cargo test -p <crate> --test it <module>::                                     # the tests your change affects
npm ci && npm run check                                                        # after changes to packages/ or studio/
```

Run the whole gate locally only to reproduce a failure or when CI is down (`--fast` skips cargo-deny and the MSRV check).

**What CI leaves out**, run locally when it applies:

| When | Command |
| --- | --- |
| Performance work, or a change to the incremental machinery (query boundaries, cache keys, what is memoised) | `scripts/bench.sh` (instruction counts against a base, fails above 3%); performance work also `--wall` |
| The same, when it changes what every compile does past Style (the text stage, layout, Emit, `folio-pdf`) | also `scripts/bench.sh --reference` |
| A change to what a frame of the live target evaluates | `scripts/bench.sh --live` |
| Changes to `folio-pdf` or to what layout draws | `python tests/pdf/corpus.py` (needs veraPDF and `pdftotext`) |
| Changes to `folio-ooxml` or to what the DOCX and PPTX writers write | `python tests/office/check.py` |
| Changes to the parser, the style matcher or a fuzz target | `scripts/fuzz.sh [seconds]`; commit a failing input to `fuzz/regressions/<target>/` with its fix |
| Each epic's profiling pass and each milestone's close, on main | `scripts/check.sh --full`; `scripts/bench.sh --base <main at the epic's start>`, the same with `--reference`, and `--wall`; `tests/office/probe-outputs.ps1` on Windows |

Other changes are not benchmarked one by one: the epic's pass measures them together. A regression is found by comparing the regressed benchmark's callgrind profiles at both ends, function by function, ranked by the growth in instructions.

**Tests**

- A crate's integration tests are one executable, `it`: a new test file goes in `tests/it/` with a `mod` line in `main.rs`. Tests that run the `folio` binary live in `folio-cli`.
- `cargo test -p folio --test it incremental::` checks which queries and pages an edit reuses; `cargo test -p folio-testkit --test it differential::` compares incremental compiles with fresh ones; `cargo test -p folio --test it pdf::` checks PDF/UA-1.
- Studio: `cargo test -p folio-node --all-features --test it studio::` (smoke test) and `studio_e2e::` (end to end; `FOLIO_BLESS=1` rewrites its ARIA snapshots), under `xvfb-run`. `scripts/check.sh` installs Electron's binary, which `npm ci --ignore-scripts` skips.
- The host API of `folio-node` is recorded in `crates/folio-node/tests/api-surface.json` and has a version of its own (`src/version.rs`).
- Run the binary with `cargo run --bin folio -- build --root tests/corpus/exam`.

**Generated and golden files**: never edit or merge them by hand.

- `scripts/bless.sh` rewrites the golden files (layout dumps and page images, normalised Office packages, shaped paragraphs, maths) and the determinism digests (`crates/folio/tests/determinism/digests/`, one file per project). `FOLIO_BLESS=1` on one golden test rewrites its files alone. Review the diff before committing.
- `cargo test -p folio --test determinism` compares the corpus outputs with digests recorded on another machine. A mismatch nobody intended is a determinism bug, not a digest to update.
- The base stylesheet and the first-party components' sheets are compiled ahead of time (`crates/folio-core/src/style/base_rules.rs`, `crates/folio/src/first_party_sheets.rs`): after changing a sheet, run the test `base_rules::` or `component_rules::` of `folio-core` with `FOLIO_BLESS=1`.

**One-time setup**: `rustup toolchain install 1.95 --profile minimal`, `rustup target add wasm32-unknown-unknown`, `cargo install cargo-deny --locked`, `cargo install wasm-bindgen-cli --version 0.2.130 --locked` (the version `crates/folio-wasm/Cargo.toml` pins) and Node.js 22 with npm. For the benchmarks, Valgrind and `cargo install gungraun-runner --version <the gungraun version in Cargo.lock> --locked`; for fuzzing, `rustup toolchain install nightly --profile minimal` and `cargo install cargo-fuzz --locked`.

**Code rules**

- Lints are set once in `[workspace.lints]` in the root `Cargo.toml`; every crate has `[lints] workspace = true` and `#![forbid(unsafe_code)]` in each crate root (`lib.rs`, `main.rs`), with the exceptions under Constraints. `missing_docs` is on, so public items need doc comments.
- **Dependency direction**: `folio-component` must not depend (normally or at build time) on any other workspace crate except those in `ALLOWED` in `crates/folio-component/tests/it/dependency_direction.rs`, whose own dependencies are checked too (`folio-text` depends on no other workspace crate). Move shared types into `folio-component` instead of widening the list.
- New dependencies must pass `deny.toml`: permissive licences only, no unknown registries or git sources.
- `third_party/` is changed through `scripts/patch-third-party.sh` (`--check` compares the copies with their releases; `third_party/README.md`).

## Code derived from Typst

`folio-syntax` (from `typst-syntax`) and `folio-math` (from Typst's math layout) derive from Apache-2.0 code. When importing Typst code: copy from a tagged release, keep Typst's copyright line, put the attribution header shown in `NOTICE` at the top of every derived file, update that crate's entry in `NOTICE`, and refresh `third_party/typst/LICENSE` and `NOTICE` if the release differs from the one recorded. Folio's own code is licensed under Apache-2.0 (`LICENSE`, SPEC §16.1); `NOTICE` lists what it carries under other licences.

## Pull requests

Every pull request is reviewed with the `/code-review` skill (which may spread the review over reviewer subagents, depending on effort level):

- Before opening a PR, and before every later push to one, run `/code-review` on the branch's diff against `main`. Fix confirmed findings, or say in the PR why one does not apply, before pushing.
- When asked to review or check someone else's PR, use `/code-review <PR number>` rather than reviewing by hand; add `--comment` only when asked to post the findings on GitHub.
- This applies to spec-only and documentation changes too.
- Every PR targets `main`. When work builds on an unmerged PR, cut the branch from that PR's branch but still open it against `main`, start its body with "Depends on #N — merge that first", and merge `main` in once #N lands. A PR based on another branch can be merged into that branch after it has landed, and one left with no commits of its own after its base merges is closed as merged with its `Closes` issue.
- **History**: a PR adds nothing to this file about what it did. It proposes one entry for `docs/history.md` in its body ("Proposed for docs/history.md, M9: …", with the issue and decision numbers), and one PR at an epic's or milestone's close applies the entries together, since branches would conflict on them.
- **Code map**: a PR that moves or renames what `docs/code-map.md` describes corrects it in the same PR. This file changes only when a rule, a command or the milestone in progress does; keep it short.

## Issues

- Every issue gets a GitHub issue type: `Bug` for behaviour that is wrong or contradicts the spec (test and benchmark tooling that gives wrong results included), `Feature` for functionality a user can use (a teacher, an agent, or a developer of the library), `Task` for everything else (groundwork, refactors, performance work, tests, docs, spec decisions). Add the matching `bug` or `enhancement` label and an `area: <name>` label as well.
- Milestones are `M<n> — <name>`, with `E1` (embedding), `S1` to `S3` (the editor), `D1` (themes), `Mac support` for the macOS work and `After 1.0`; a milestone's follow-up work is collected under an issue labelled `epic`, with the work as its sub-issues.
- Multi-issue runs with the project-manager skill read `.claude/pm-profile.md` (gate, hot spots, what goes to the user as a decision).

## Working on the specification

`docs/SPEC.md` is the single source of truth for the design. When editing it:

- Sections are cross-referenced by number (`§7.3`, `§10.5`) throughout, and the requirements table in §1.2 maps R1–R17 to sections. Renumbering or moving a section means updating every reference to it, including the §1.2 table, the roadmap (§15) and the assumptions table (§16.2).
- Terms in the §1.5 terminology table (element, component, variant, numbering group, common tree, flow state, live region, fragment, span map…) are used with those exact meanings; keep new text consistent with them, and add new terms there.
- Undecided points go in §16.1 (open questions) or §16.2 (assumptions with a verification method), not as hedges inside the normative sections.
- The spec and the docs use British spelling (memoised, colour, licence, behaviour) and short declarative sentences.
- Diagrams are Mermaid blocks followed by a one-line italic caption.

## Architecture (as specified)

Read SPEC §2–§3 before writing any code; the key ideas that span many sections:

- **Pipeline** (§2.1): Parse (lossless, error-tolerant CST) → Evaluate (shared; only code that reads `variant` re-runs per variant) → then per variant and target: Style → Select → Sequence → Resolve → Step styling → Layout → Emit. The pipeline forks after Resolve and Step styling: PDF, live and preview go through Folio's own layout engine; DOCX and PPTX are generated from the resolved, step-styled tree (using Folio layout for measurement and placement).
- **Incremental and deterministic** (§2.3, §2.4): every stage is a memoised query built on `salsa` (early cutoff, cancellation, durability; the page-number fixpoint runs as explicit layout passes, each a build keyed by the page numbers it sets). Page breaking is strictly forward, with a bounded look-ahead in PDF builds (`page-breaks: look-ahead`, D-2103-1); the flow state is split into a *layout part* (decides breaks, must be `Eq` with a stable hash) and a *furniture part* (page numbers, running marks). The same inputs and the same compiler version must give byte-identical output: no wall-clock time; fonts and components pinned via `folio.lock`; `folio.toml` pins the language edition (syntax and semantics only) and the compiler version (output).
- **Crates** (§2.2 has the target structure): crates are split out of `folio-core` as interfaces settle; the `folio-component` boundary is fixed. PDF goes through `krilla`. `folio-render` and `folio-runtime` stay free of tokio and threads so that they compile to WebAssembly. Folio Studio uses `folio-node` (napi-rs) and is a thin shell over the shared TypeScript modules (`@folio/client`, `@folio/viewer`, `@folio/present`, `@folio/editor`, `@folio/panels`), which host applications such as Teaching Assistant wrap too.
- **Small core, components** (§3): anything not every document needs is a component that reaches the core only through the extension points in §3.2. First-party components (`folio-component-multicol`, `-plot`, `-inputs`, `-physics`, `-citations`, `-units`; the exam is a bundled package, `crates/folio/packages/exam`) depend only on `folio-component`, never on core internals, and they are versioned with the compiler, not frozen per edition. The test for core vs component is in §3.1. Layout containers (§3.3) are the most demanding extension point and must support multicol as a component.
- **Source formats** (§4–§5): `.fol` content markup with a scripting layer, `.fsty` stylesheets (a CSS-like hybrid: expressions only in values and render templates; rationale in Appendix A; parsed losslessly like content, with one expression grammar shared by scripts, stylesheet values and templates), `folio.toml` manifest. Content says what things are; stylesheets say how they look. Local overrides are tracked; strict mode forbids them.
- **Variants** (§6): one source yields several outputs (exam, markscheme, slides); numbering groups share counters resolved on the common tree, and a leak check guarantees hidden content does not reach outputs.
- **Editor-first** (§1.4, §12.4): source positions, span maps, node identity and edit transactions exist from the first version so the visual editor is a front end, not a retrofit.

## Constraints

- `#![forbid(unsafe_code)]` everywhere except `folio-node` and font memory-mapping (§14.2). Those two declare their own `[lints]` table instead of inheriting the workspace one: `folio-fonts` copies the workspace lints with `unsafe_code = "deny"`, has `#![deny(unsafe_code)]` in its root, and allows unsafe code only in the `map` module of `src/cache.rs`. Keep its table in step with `[workspace.lints]`. The fuzz crate in `fuzz/` (a workspace of its own, never shipped) has neither the workspace lints nor the attribute: `fuzz_target!` exports a `no_mangle` function, which the lint rejects; its targets only call the safe harnesses in `folio-testkit`.
- Performance targets in §14.1 are release criteria (e.g. 5 ms for a typing edit's display list, warm full compile ≤ 400 ms p95).
- Testing (§14.2): golden files for layout, normalised OOXML and animation steps; leak tests on every variant; the `folio-component` conformance suite for every component; fuzzing of parser and style matcher.
- Deterministic output (§2.4): no wall-clock time, no output that depends on hash-map iteration order or on how parallel work is scheduled, and no float operation whose result varies by platform. `clippy.toml` disallows `powi` and the `f32`/`f64` methods that call the system maths library (`sin`, `exp`, `powf`, `ln`, …); use the `libm` crate, or multiply out a small integer power. The WebAssembly module's `+simd128` paths are audited in `third_party/README.md`.
- Component contracts (§3.5): pure, deterministic, memoisable, encapsulated, paint-only states, and total (a missing target mapping falls back, never fails a build).
