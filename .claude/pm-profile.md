# PM profile

The project-manager skill reads this file before every run on this repository. It wins over the profile saved on the board.

## board
https://claude.ai/artifact/9Po7tAqiim7gjwQoQANm5g

## defaultBranch
main

## audience
A teacher writing exams, notes and slides in Folio, today through the `folio` command line and AI coding agents that read its diagnostics; next in Teaching Assistant, which embeds Folio, and Folio Studio (§12.4, §15).

## read
`CLAUDE.md` (all of it), the sections of `docs/code-map.md` for the crates the item touches, `docs/SPEC.md` (§1.5 terminology, §2–§3, and the sections the issue names), `tests/README.md`.

## environment
Run the manager, and start every worker, in the cloud environment **folio** (`env_01Mvv8bmCsJLhRE8FAMwA8Gy`): pass it as `environment_id` to `create_session`. Its setup script installs everything in `setup` below, including veraPDF on `PATH`. The **Default** environment has none of it.

## setup
In the **folio** environment these are already installed. Elsewhere, run them first:
- `rustup toolchain install 1.95 --profile minimal`
- `cargo install cargo-deny --locked`
- For benchmarks: Valgrind and `cargo install gungraun-runner --version <the gungraun version in Cargo.lock> --locked`.
- For fuzzing: `rustup toolchain install nightly --profile minimal` and `cargo install cargo-fuzz --locked`.
- For the PDF/UA check: Java, Poppler's `pdftotext`, and veraPDF 1.28.2 (`org.verapdf.apps:greenfield-apps` from Maven Central, run through `org.verapdf.apps.GreenfieldCliWrapper`).

## gate
- commands, in order, on the final head commit of the PR's own changes:
  1. The per-PR gate, `scripts/check.sh`, by hosted CI: every job of the `CI` workflow must pass on the PR's head commit. Before a push, run only `cargo fmt --all --check`, clippy on the changed crates and the affected tests (`cargo test -p <crate> --test <name>`). `scripts/check.sh --full` (every test in full) is not part of a PR's gate unless the item changes the determinism or differential tests or what they check (`tests/README.md`, "Per-PR and full tests"); it runs on main in each epic's pass (## epics).
  2. `scripts/bench.sh` per PR only when the item (a) is performance work or (b) changes the incremental machinery (query boundaries, cache keys, what is memoised). Never for docs, the spec, tests or tooling. Other hot-path changes are measured in the epic's profiling pass (## epics). `scripts/bench.sh --wall` only for (a) and the epic pass. A §14.1 budget exceeded during an epic does not hold back a PR: the epic's pass deals with it, where a failing `bench.sh --wall` gated check is the signal. When the gate runs (a or b) on changes past Style, also run `bench.sh --reference`.
  3. `python tests/pdf/corpus.py` after changes to `folio-pdf` or to what layout draws (veraPDF is on `PATH` in the folio environment).
  4. Fuzzing only for the targets the change touches, 60 s each: `cargo +nightly fuzz run <target> -- -max_total_time=60` (the parser, the style matcher, a fuzz target's own code). `scripts/fuzz.sh 60` (every target) only when the change reaches most of them.
- mergeOnly: after merging the default branch into a PR's branch, when the manager's test merge was clean and the merge brings in nothing the branch's own changes touch, push it without local checks: CI runs the gate on it. After a merge that conflicts, or that touches the branch's files, run the affected tests first.
- build: keep incremental builds on; set `CARGO_PROFILE_DEV_DEBUG=line-tables-only` and `CARGO_PROFILE_TEST_DEBUG=line-tables-only` (they do not change output), and before each full gate delete `target/debug/incremental` and check `df -h .`. Delete `target/release` after benchmarks and `fuzz/target` after fuzzing.
- docsOnly: none. CI runs on spec-only and documentation changes too; they need no benchmarks or fuzzing.
- codeReview: yes. CLAUDE.md requires `/code-review` on the branch's diff against its base before the PR is opened and before every later push.
- ciRuns: yes, on every pull request, drafts included, and on `main` (`tests/README.md`, "Hosted CI"). The PR body says which of the local commands 2–4 passed on which commit.

## epics
- Split a milestone run into epics of about 5–10 PRs, grouped by area: an issue labelled `epic` with the work as sub-issues.
- When an epic's last PR merges, run its profiling pass on main: `scripts/check.sh --full` (every test in full; a failure is filed as a `Bug` sub-issue of the epic), `scripts/bench.sh --base <main at the epic's start>`, `scripts/bench.sh --reference --base <main at the epic's start>` and `scripts/bench.sh --wall`, with the figures recorded in the epic issue. At each milestone's close, run `scripts/check.sh --full` on main too.
- A regression above 3%: compare the regressed benchmark's callgrind profiles at the epic's start and end, function by function, ranked by instruction growth, not by share of the total. The functions that grew name the code, and `git log` on their files over the epic names the PR. Benchmark the epic's merge commits in a binary search only when the growth is spread thin, with no few functions accounting for most of it. File it as a `Bug` sub-issue of the epic and fix it before the next epic in that area starts. Accepting it instead is a decision for the user (## decisions).
- Optimisation is separate from the pass: when a §14.1 budget is near or over, profile its path and work on the hottest functions, skipping those an earlier pass already optimised unless their share has grown since.

## labels
- priority: none.
- area: `area: <name>` (`core`, `eval`, `style`, `text`, `layout`, `cli`, `infra`, `pdf`, `ooxml`, `components`, …).
- noDecisions: none.
- spec: `question` (a decision for the user from the start).
- tracking: GitHub sub-issues under an issue labelled `epic`; milestones are named `M<n> — <name>` (M0 = 1, M1 = 2, M2 = 3, M3 = 4).
- status: none.
- issue type: every issue filed by the manager or a worker gets a GitHub issue type:
  - `Bug`: something that behaves wrongly or contradicts the spec, including test or benchmark tooling that gives wrong results;
  - `Feature`: new functionality a user (teacher, agent or developer using the library) can use;
  - `Task`: everything else, such as groundwork, refactors, performance work, tests, docs and spec decisions.
  Add the matching `bug` or `enhancement` label and an `area:` label as well. The issue type does not replace the labels.

## hotSpots
- `Cargo.toml`, `Cargo.lock`, crate `Cargo.toml` files, `fuzz/Cargo.lock`: one dependency change at a time; regenerate lockfiles with cargo.
- `fuzz/Cargo.toml`, `crates/folio-testkit/src/fuzz.rs`: every fuzz target is listed in both.
- `docs/SPEC.md`: owned per section (§n.m). Two unfinished items never edit the same section.
- `docs/history.md`: every item has an entry to add to the same section, so workers do not edit it. They propose the entry in the PR body, and one consolidating PR at the close of an epic or milestone applies them. `CLAUDE.md` changes only when a rule, a command or the milestone in progress does.
- `docs/code-map.md`: owned per section (crate).
- `tests/golden/layout/`, `crates/folio-text/tests/golden/`, `crates/folio/tests/determinism/digests/` (one file per corpus project, so that PRs on different projects do not conflict): items that change output may bless them in parallel. They are regenerated, never hand-merged: whichever PR merges second merges the default branch in, takes the default branch's version of every conflicting golden file, re-runs `scripts/bless.sh` (and `FOLIO_BLESS=1 cargo test -p folio --test determinism`), reviews that the diff is only its own change, and re-runs the gate. The PR body lists which golden files and digests moved and why.
- `crates/folio-testkit/src/refdoc.rs`: changing it changes every benchmark's workload.
- `crates/folio-core/src/style/tree.rs`, `style/rules.rs`: the styled tree, matching and the cascade.
- `crates/folio-core/src/text.rs` (the queries and the `Collector`) and `text/` (its methods by task: `element.rs`, `template.rs`, `inline.rs`, `paragraph.rs`, `types.rs` for what the stage gives): collection, pairing by location, shaping; touched by most text, layout and diagnostics work.
- `crates/folio-core/src/layout/` (`mod.rs`, `flow.rs` and `flow/` for the flow and its builder, `cache.rs`, and `page/`: `mod.rs` for the pages and their report, `run.rs` for the `Run` builder and `break_page`, `assemble.rs` for assembling and drawing a page, `cache.rs` for the page cache): the layout stage.
- `crates/folio-core/src/style/base_rules.rs`, `style/component_rules.rs`: generated from `style/base.fsty` and the first-party components' stylesheets (`exam.fsty`); regenerate, never hand-merge: a branch that changes a sheet regenerates them, and a merge that conflicts in them takes the default branch's version and regenerates.
- `crates/folio/src/lib.rs`, `crates/folio/src/pipeline.rs`: public API and the compile root.
- `crates/folio-cli/src/cli/`: the command line.
- `crates/folio-text/src/cache.rs`: shaping pool and cache.
- `crates/folio-component/src/fragment.rs`: the `FragmentItem` enum is matched exhaustively in tests (`crates/folio/tests/it/check.rs`, `crates/folio/tests/it/pages.rs`, `folio-testkit/src/golden.rs`), so a new variant touches those files too.
- `tests/README.md`: separate sections (fuzzing, benchmarks) can be owned by different items.

## decisions
- The language's semantics and anything SPEC §16.1 lists as open.
- Spec text that changes normative behaviour, beyond recording an issue's own stated scope.
- The format of `folio.toml`, `folio.lock`, `channel.toml` and the JSON diagnostics.
- The `folio-component` interface beyond adding a variant (components are versioned with the compiler, but first-party components build against it).
- Accepting a benchmark regression above the 3% gate.

## actions
none.

## sensitive
- Secrets and private signing keys (release signing, SPEC §14.3); test keys are generated by the test and never committed.
- The user's personal details.

## records
The `docs/SPEC.md` section the answer changes (open points stay in §16.1), plus the PR body.

## stacking
Never give a PR a base other than `main`. A PR stacked on another branch merged into that branch after it had landed (#242), and a stacked PR emptied by its base's merge was auto-merged and closed its issue (#264). Instead, cut the branch from the predecessor's branch, open the PR against `main`, and start its body with "Depends on #N — merge that first". Merge `main` in once the predecessor lands, and only then open or update the PR; never push a merge that leaves the branch with no commits of its own while the PR is open.
