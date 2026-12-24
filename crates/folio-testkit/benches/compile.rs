//! Instruction-count benchmarks (SPEC §14.1): the regression gate.
//!
//! Each benchmark runs once under Callgrind (Gungraun, formerly
//! `iai-callgrind`), which counts the instructions it executes; counts are
//! stable on shared hardware, where wall-clock times are not. The gate
//! fails when a benchmark executes more than 3% more instructions than the
//! baseline it is compared with. `scripts/bench.sh` records the baseline
//! from the commit a branch starts from, or from the revision `--base`
//! names (main at an epic's start, in the epic's pass), and compares the
//! checkout with it.
//!
//! Run them with `cargo bench -p folio-testkit --bench compile`; they need
//! Valgrind and `gungraun-runner` of the same version as `gungraun`
//! (`cargo install gungraun-runner --version <version> --locked`).
//!
//! `compile_cold::m0_exit` is the M0 exit check (SPEC §15) counted in
//! instructions: the ten-page document compiled from source in a fresh
//! world. `folio-wall` times it against its 200 ms limit.
//!
//! The group `reference` holds the full compiles of SPEC §14.1 on the
//! reference document, which take long under Callgrind, so the gate runs
//! them only when asked (`scripts/bench.sh --reference`):
//! `compile_reference_cold` from source in a fresh world, and
//! `recompile_reference_after_edit` to PDF after the one-word edit. The
//! group `compile` holds the rest, the reference document's edits to its
//! pages and its check among them. The two reference benchmarks repeat the
//! bodies of `compile_cold` and `recompile_after_edit` rather than call a
//! shared function, which Gungraun would stop counting in.
//!
//! The group `live` counts what the live target evaluates for one frame
//! (SPEC §10.3, §10.6, #1307), through [`folio_testkit::live_budget`]:
//! `animate_frame`, a frame of the acceptance lesson's animated slide, and
//! `region_frame`, its live region rendered at a slider value not rendered
//! before, each to its page's encoded display list, the lesson compiled
//! and one frame drawn in the setup. The gate leaves the group out
//! (`scripts/bench.sh --live` runs it); #1310 builds on it.
//!
//! A warm full compile, in a fresh world of a process that has compiled
//! the document once, counted within 0.5% of a cold one when it was tried
//! (#85): what a process keeps between worlds (the built-in schemas, the
//! property registry, citation styles) is small next to a compile, so it
//! is not a benchmark of its own; `folio-wall`'s
//! `reference-full` times it.
//!
//! `preview_after_edit` and `restyle` count the preview path (SPEC §14.1,
//! the M1 exit check of §15): the reference document laid out again after
//! an edit, up to its pages and without emit. Both go through [`preview`].
//! `check_after_edit` counts the check path of the same one-word edit (SPEC
//! §12.1, `folio check`): every stage before Emit and the PDF writer's
//! check, which give a build's diagnostics without its file.
//! `compile_variants` counts the ten-page document with three variants: the
//! teacher's variant alone, and all three. `compile_paper` counts the
//! generated exam paper (`refdoc::generate_paper`) as a paper and its mark
//! scheme in a CI world, with the leak check on. `rebalance` counts the
//! re-balance of one column set (SPEC §13.2, §14.1): the multicol corpus
//! project laid out again after a word is added to the last segment of
//! its two-column set.
//!
//! `export_docx` and `export_pptx` count the first Office export of a
//! project that is open, its PDF compiled (SPEC §14.1): the generated mark
//! scheme to Word, whose tables hold formulas, and the acceptance lesson
//! to PowerPoint, its drawings as shapes (#1999). `folio-wall`'s
//! `docx-export` and `pptx-export` time the reference document and the
//! 40-slide deck.
//!
//! `type_keystroke` counts a keystroke through the typing fast path (SPEC
//! §12.4, #147): a letter typed into the reference document's edited
//! paragraph, set again on its page and encoded as a display list before
//! the world takes the edit.
//!
//! `type_in_broken_source` counts the parse alone of ten letters typed into
//! the reference document while another part of it has a syntax error
//! (#390).
//!
//! `recompose` counts what a host waits for after it changes a deck it
//! composes from twenty sources in memory (#1383,
//! [`folio_testkit::composed`]): every step of every slide laid out again
//! for the live target, as a host that opens the deck again does, after
//! an edit to a word of one source (`edit`) and after a swap of two
//! sources in the entry file (`swap`). The page cache gives back every
//! slide the change leaves as it was, so each counts the deck's queries
//! and the one slide, or none, it breaks again.
//!
//! Callgrind counts only the benchmark function's thread. The benchmarks
//! run with one `rayon` thread (`RAYON_NUM_THREADS=1`), and with one
//! thread `folio-text` shapes on the calling thread instead of handing
//! paragraphs to its shaping pool, so every count includes all the shaping
//! its compile does (`crates/folio-text/tests/shaping_thread.rs` checks
//! this). Gungraun also turns counting on and off on entering and leaving
//! any function of a benchmark's wrapper module, a closure that the body
//! defines and does not inline included, so the bodies here do their work
//! in loops rather than closures (the small closures that only read a
//! length are inlined).
//!
//! The benchmarks that make or hold a world return it, and their teardown
//! (`drop_world`) drops it outside the count: freeing a world's caches and
//! memoised results is no part of the work a build or an edit waits for,
//! and it made up a tenth of the count after an edit.

// Gungraun's macros expand to paths the first lint calls redundant, and to
// public items without documentation.
#![allow(unused_qualifications, missing_docs)]

use std::hint::black_box;
use std::num::NonZeroU16;
use std::ops::Range;

use folio::typing::Typist;
use folio::{BuildMode, Name, Target, World};
use folio_syntax::{FileId, Source};
use folio_testkit::composed::{self, Change, Composed};
use folio_testkit::corpus::{self, Project};
use folio_testkit::live_budget::{self, AnimationFrames, RegionFrames};
use folio_testkit::refdoc::{self, Edit, Spec};
use gungraun::prelude::*;
use gungraun::{Callgrind, EventKind};

/// Drops a benchmark's world after its count: the teardown of the
/// benchmarks that hold one, so that the counts leave out freeing the
/// world's caches and memoised results, which no edit waits for.
fn drop_world((_, world): (usize, World)) {
    drop(world);
}

/// The regression limit on instruction counts, in per cent.
const LIMIT: f64 = 3.0;

/// The ten-page document of the M0 exit check.
fn m0_exit() -> Project {
    refdoc::generate(&Spec::M0_EXIT)
}

/// The reference document of SPEC §14.1.
fn reference() -> Project {
    refdoc::generate(&Spec::REFERENCE)
}

/// A corpus project, by name.
fn corpus_project(name: &str) -> Project {
    corpus::projects()
        .into_iter()
        .find(|p| p.name == name)
        .unwrap_or_else(|| panic!("no corpus project {name}"))
}

/// A project's first build.
fn first_build(world: &World) -> (Option<Name>, Target) {
    world.builds().into_iter().next().expect("a build")
}

// Compiles a project's first build in a fresh world: everything from
// parsing to the PDF's bytes.
#[library_benchmark]
#[bench::m0_exit(setup = m0_exit, teardown = drop_world)]
#[bench::exam(args = ("exam"), setup = corpus_project, teardown = drop_world)]
#[bench::notes(args = ("notes"), setup = corpus_project, teardown = drop_world)]
fn compile_cold(project: Project) -> (usize, World) {
    let world = project.world(BuildMode::Build);
    let (variant, target) = first_build(&world);
    let compiled = folio::compile(&world, target, variant.as_ref()).expect("not cancelled");
    (
        black_box(compiled.output.map_or(0, |bytes| bytes.len())),
        world,
    )
}

/// A world that has compiled a project's first build, and the range of a
/// word in the middle of its entry file, for an edit.
fn compiled(project: Project) -> (World, String, Range<usize>) {
    let world = project.world(BuildMode::Build);
    let (variant, target) = first_build(&world);
    folio::compile(&world, target, variant.as_ref()).expect("not cancelled");
    let entry = world.manifest().project.entry.v.to_string();
    let edit = Edit::word(&project);
    assert_eq!(edit.path, entry);
    (world, entry, edit.range)
}

/// The M0 exit document, compiled, with a word to edit.
fn compiled_m0_exit() -> (World, String, Range<usize>) {
    compiled(m0_exit())
}

/// The reference document, compiled, with a word to edit.
fn compiled_reference() -> (World, String, Range<usize>) {
    compiled(reference())
}

// Recompiles after an edit that adds a word to a paragraph in the middle
// of the document, so that the following pages may reflow: the memoised
// queries and the shaping, line and page caches are warm.
#[library_benchmark]
#[bench::m0_exit(setup = compiled_m0_exit, teardown = drop_world)]
fn recompile_after_edit(
    (mut world, entry, range): (World, String, Range<usize>),
) -> (usize, World) {
    world
        .edit_source(&entry, range, "This")
        .expect("a valid edit");
    let (variant, target) = first_build(&world);
    let compiled = folio::compile(&world, target, variant.as_ref()).expect("not cancelled");
    (
        black_box(compiled.output.map_or(0, |bytes| bytes.len())),
        world,
    )
}

/// The preview path: the pages of a project without variants, which is
/// what a preview repaints from; returns their number, and panics when the
/// build cannot be laid out, so that a broken edit is not counted as a
/// cheap one.
fn preview(world: &World) -> usize {
    folio::pages(world, Target::Pdf, None)
        .expect("not cancelled")
        .expect("the build is laid out")
        .pages
        .len()
}

/// The reference document laid out to its pages, and an edit to make.
fn previewed(edit: fn(&Project) -> Edit) -> (World, Edit) {
    let project = refdoc::generate(&Spec::REFERENCE);
    let world = project.world(BuildMode::Build);
    preview(&world);
    let edit = edit(&project);
    (world, edit)
}

/// The reference document laid out, with a one-word edit in its middle.
fn previewed_word_edit() -> (World, Edit) {
    previewed(Edit::word)
}

/// The reference document laid out, with the body's font size changed.
fn previewed_style_edit() -> (World, Edit) {
    previewed(Edit::style)
}

// Lays the reference document out again after an edit: the preview path,
// with the memoised queries and the shaping, line and page caches warm.
#[library_benchmark]
#[bench::reference(setup = previewed_word_edit, teardown = drop_world)]
fn preview_after_edit((mut world, edit): (World, Edit)) -> (usize, World) {
    world
        .edit_source(&edit.path, edit.range, edit.with)
        .expect("a valid edit");
    (black_box(preview(&world)), world)
}

/// A clock that stands still: total fit is never cut short, so that the
/// count does not depend on the time.
struct Still;

impl folio::layout::Clock for Still {
    fn now(&self) -> std::time::Duration {
        std::time::Duration::ZERO
    }
}

/// The reference document laid out, with a typist settled on it and the
/// place of the one-word edit to type at (SPEC §12.4, #147).
fn typist_on_reference() -> (World, Typist, Edit) {
    let (world, edit) = previewed_word_edit();
    let mut typist = Typist::new(Target::Pdf, None);
    assert!(typist.settle(&world).expect("not cancelled"));
    (world, typist, edit)
}

fn drop_typist((_, world, typist): (usize, World, Typist)) {
    drop(typist);
    drop_world((0, world));
}

// A keystroke through the typing fast path: the edited paragraph set again
// on its page and its display list encoded, before the world takes the
// edit (`folio-wall --only typing-fast` times it against 5 ms).
#[library_benchmark]
#[bench::reference(setup = typist_on_reference, teardown = drop_typist)]
fn type_keystroke((world, mut typist, edit): (World, Typist, Edit)) -> (usize, World, Typist) {
    let at = edit.range.start;
    let typed = typist
        .type_text(&world, &edit.path, at..at, "x", &Still)
        .expect("a valid edit");
    let page = typed.page.expect("the fast path");
    let bytes = folio_render::wire::encode(&page.list).len();
    (black_box(bytes), world, typist)
}

/// The reference document checked ([`folio::check`]), with a one-word
/// edit in its middle.
fn checked_word_edit() -> (World, Edit) {
    let project = refdoc::generate(&Spec::REFERENCE);
    let world = project.world(BuildMode::Build);
    folio::check(&world, Target::Pdf, None).expect("not cancelled");
    let edit = Edit::word(&project);
    (world, edit)
}

// Checks the reference document again after a one-word edit, as `folio
// check`, the language server and the preview do: every stage before
// Emit and the PDF writer's check, with the memoised queries and the
// shaping, line and page caches warm; returns the number of diagnostics.
#[library_benchmark]
#[bench::reference(setup = checked_word_edit, teardown = drop_world)]
fn check_after_edit((mut world, edit): (World, Edit)) -> (usize, World) {
    world
        .edit_source(&edit.path, edit.range, edit.with)
        .expect("a valid edit");
    let checked = folio::check(&world, Target::Pdf, None).expect("not cancelled");
    (black_box(checked.diagnostics.len()), world)
}

// Lays the reference document out again after its body's font size
// changes in the stylesheet: every paragraph is set at the new size and
// broken again, and every page reflows.
#[library_benchmark]
#[bench::reference(setup = previewed_style_edit, teardown = drop_world)]
fn restyle((mut world, edit): (World, Edit)) -> (usize, World) {
    world
        .edit_source(&edit.path, edit.range, edit.with)
        .expect("a valid edit");
    (black_box(preview(&world)), world)
}

/// The multicol corpus project laid out to its pages, with an edit that
/// adds a word to the last paragraph of its two-column set, which ends
/// balanced on its second page.
fn balanced_set_edit() -> (World, Edit) {
    let project = corpus_project("multicol");
    let world = project.world(BuildMode::Build);
    preview(&world);
    let text = &project.sources["main.fol"];
    let at = text
        .find("so it lands about")
        .expect("the set's last paragraph");
    let edit = Edit {
        path: "main.fol".into(),
        range: at..at + 2,
        with: "so then",
    };
    (world, edit)
}

// Lays a page with a balanced column set out again after a one-word edit
// in the set's last segment (SPEC §13.2, §14.1: the re-balance of one
// column set): the set is balanced again on its page, with the memoised
// queries and the shaping, line and page caches warm.
#[library_benchmark]
#[bench::multicol(setup = balanced_set_edit, teardown = drop_world)]
fn rebalance((mut world, edit): (World, Edit)) -> (usize, World) {
    world
        .edit_source(&edit.path, edit.range, edit.with)
        .expect("a valid edit");
    (black_box(preview(&world)), world)
}

/// The variant that `compile_variants::one` compiles: the teacher's, which
/// shows everything and shares its styles with the exam.
const ONE_VARIANT: &[&str] = &["teacher"];

/// The ten-page document with three variants (and answers, which make two
/// of them a little longer), and the variants to compile.
fn m0_exit_variants(variants: &'static [&'static str]) -> (Project, &'static [&'static str]) {
    (refdoc::generate_variants(&Spec::M0_EXIT), variants)
}

// Compiles variants of the ten-page document with three variants in a
// fresh world, to PDF: the teacher's alone, and all three, which share
// what does not read the variant (SPEC §6). The builds run one after
// another on the benchmark's thread rather than through
// `folio::compile_builds`, whose worker threads Callgrind would not count:
// the counts compare the work, not how it is shared out.
#[library_benchmark]
#[bench::one(args = (ONE_VARIANT), setup = m0_exit_variants, teardown = drop_world)]
#[bench::three(args = (&refdoc::VARIANTS), setup = m0_exit_variants, teardown = drop_world)]
fn compile_variants((project, variants): (Project, &[&str])) -> (usize, World) {
    // Loops and matches rather than closures: Gungraun toggles counting on
    // entering and leaving any function of the benchmark's wrapper module,
    // a closure in its body included, which would stop counting inside it.
    let world = project.world(BuildMode::Build);
    let mut size = 0;
    for &variant in variants {
        let variant = Name::new(variant).expect("a name");
        let compiled = folio::compile(&world, Target::Pdf, Some(&variant)).expect("not cancelled");
        if let Some(bytes) = compiled.output {
            size += bytes.len();
        }
    }
    (black_box(size), world)
}

/// The generated exam paper, and its variants.
fn paper() -> (Project, &'static [&'static str]) {
    (
        refdoc::generate_paper(refdoc::PAPER_QUESTIONS),
        &refdoc::PAPER_VARIANTS,
    )
}

// Compiles the generated exam paper and its mark scheme, a numbering
// group, one after the other in a fresh CI world, which runs the leak
// check in every compile (SPEC §6.4): tables, render templates, the answer
// space measured in a discarded layout and hidden blocks, the common tree,
// the exam component's lints and aggregate.
#[library_benchmark]
#[bench::exam_and_markscheme(setup = paper, teardown = drop_world)]
fn compile_paper((project, variants): (Project, &[&str])) -> (usize, World) {
    let world = project.world(BuildMode::Ci);
    let mut size = 0;
    for &variant in variants {
        let variant = Name::new(variant).expect("a name");
        let compiled = folio::compile(&world, Target::Pdf, Some(&variant)).expect("not cancelled");
        if let Some(bytes) = compiled.output {
            size += bytes.len();
        }
    }
    (black_box(size), world)
}

/// A world that has compiled a project's PDF build of `variant`, for an
/// Office export of it.
fn open((project, variant): (Project, &str)) -> (World, Name) {
    let world = project.world(BuildMode::Build);
    let variant = Name::new(variant).expect("a name");
    folio::compile(&world, Target::Pdf, Some(&variant)).expect("not cancelled");
    (world, variant)
}

/// The generated mark scheme, open.
fn open_markscheme() -> (World, Name) {
    open((
        refdoc::generate_paper(refdoc::PAPER_QUESTIONS),
        "markscheme",
    ))
}

/// The acceptance lesson with its drawings as editable shapes, open.
fn open_lesson() -> (World, Name) {
    open((live_budget::lesson(), "native"))
}

// Exports the generated mark scheme to Word for the first time, in a world
// that has compiled its PDF: headings, tables whose cells hold formulas,
// render templates and answer space.
#[library_benchmark]
#[bench::markscheme(setup = open_markscheme, teardown = drop_world)]
fn export_docx((world, variant): (World, Name)) -> (usize, World) {
    let compiled = folio::compile(&world, Target::Docx, Some(&variant)).expect("not cancelled");
    let output = compiled.output.expect("the build has no errors");
    (black_box(output.len()), world)
}

// Exports the acceptance lesson to PowerPoint for the first time, in a
// world that has compiled its PDF: slides with steps, animations, live
// regions, drawings and plots. Its variant `native` writes the drawings as
// shapes: of `slides`, whose drawings are pictures, seven tenths of the
// count is drawing and compressing their PNG fallbacks, beside which a
// change of the writer's own would not show.
#[library_benchmark]
#[bench::lesson(setup = open_lesson, teardown = drop_world)]
fn export_pptx((world, variant): (World, Name)) -> (usize, World) {
    let compiled = folio::compile(&world, Target::Pptx, Some(&variant)).expect("not cancelled");
    let output = compiled.output.expect("the build has no errors");
    (black_box(output.len()), world)
}

/// The reference document's markup.
fn reference_markup() -> String {
    refdoc::generate(&Spec::REFERENCE).sources["main.fol"].clone()
}

// Parses the reference document's 100 pages of markup.
#[library_benchmark]
#[bench::reference(setup = reference_markup)]
fn parse(text: String) -> usize {
    black_box(folio_syntax::parse(&text).len())
}

/// The reference document with `error` in place of its first word `The`
/// that starts a paragraph after the given part of the text, and where the
/// one-word edit in its middle starts.
fn broken_reference((part, error): (f64, &str)) -> (Source, usize) {
    let project = refdoc::generate(&Spec::REFERENCE);
    let mut at = Edit::word(&project).range.start;
    let mut text = reference_markup();
    let from = text.ceil_char_boundary((text.len() as f64 * part) as usize);
    let broken = from + text[from..].find("\n\nThe ").expect("a paragraph") + 2;
    text.replace_range(broken..broken + "The".len(), error);
    if broken < at {
        at = at + error.len() - "The".len();
    }
    let source = Source::new(FileId::from_raw(NonZeroU16::MIN), text);
    assert!(source.root().diagnosis().errors);
    (source, at)
}

// Keystrokes in the middle of the reference document while another part of
// it has a syntax error (#390): ten letters typed one by one, the parse
// alone. `before` has a broken binding near the start, `after` a call near
// the end whose `[` is unclosed.
#[library_benchmark]
#[bench::before(args = ((0.1, "#let x = )")), setup = broken_reference)]
#[bench::after(args = ((0.9, "#emph[The")), setup = broken_reference)]
fn type_in_broken_source((mut source, at): (Source, usize)) -> (usize, Source) {
    for i in 0..10 {
        source.edit(at + i..at + i, "x");
    }
    (black_box(source.root().len()), source)
}

// The reference document compiled from source in a fresh world: the full
// compile of SPEC §14.1, everything from parsing to the PDF's bytes.
#[library_benchmark]
#[bench::reference(setup = reference, teardown = drop_world)]
fn compile_reference_cold(project: Project) -> (usize, World) {
    let world = project.world(BuildMode::Build);
    let (variant, target) = first_build(&world);
    let compiled = folio::compile(&world, target, variant.as_ref()).expect("not cancelled");
    (
        black_box(compiled.output.map_or(0, |bytes| bytes.len())),
        world,
    )
}

// The reference document recompiled to PDF after the one-word edit, with
// the memoised queries and the caches warm.
#[library_benchmark]
#[bench::reference(setup = compiled_reference, teardown = drop_world)]
fn recompile_reference_after_edit(
    (mut world, entry, range): (World, String, Range<usize>),
) -> (usize, World) {
    world
        .edit_source(&entry, range, "This")
        .expect("a valid edit");
    let (variant, target) = first_build(&world);
    let compiled = folio::compile(&world, target, variant.as_ref()).expect("not cancelled");
    (
        black_box(compiled.output.map_or(0, |bytes| bytes.len())),
        world,
    )
}

/// The composed deck of [`composed::SOURCES`] sources laid out, with an
/// edit to a word of its eighth source.
fn composed_edit() -> (World, Change) {
    let world = Composed::new(composed::SOURCES).world();
    composed::lay_out(&world);
    (world, Composed::word_edit(7))
}

/// The composed deck laid out, with a swap of its fourth and thirteenth
/// sources.
fn composed_swap() -> (World, Change) {
    let mut deck = Composed::new(composed::SOURCES);
    let world = deck.world();
    composed::lay_out(&world);
    let swap = deck.swap(3, 12);
    (world, swap)
}

// Lays a composed deck out again after a change to it, as a host that
// opens the deck again does: every step of every slide, with the memoised
// queries and the shaping, line and page caches warm; returns the number
// of pages.
#[library_benchmark]
#[bench::edit(setup = composed_edit, teardown = drop_world)]
#[bench::swap(setup = composed_swap, teardown = drop_world)]
fn recompose((mut world, change): (World, Change)) -> (usize, World) {
    world
        .edit_source(&change.path, change.range, &change.with)
        .expect("a valid edit");
    (black_box(composed::lay_out(&world)), world)
}

/// The acceptance lesson's animated slide, compiled for the live target and
/// one frame drawn.
fn animation_frames() -> AnimationFrames {
    AnimationFrames::new()
}

/// The acceptance lesson's live region, compiled for the live target,
/// warmed and rendered at one value.
fn region_frames() -> RegionFrames {
    RegionFrames::new()
}

/// Drops the lesson of a live benchmark after its count.
fn drop_frames<T>((_, frames): (usize, T)) {
    drop(frames);
}

// A frame of the lesson's animated slide while it runs: its animations
// called at a new time, redrawn on their page, the display list encoded.
#[library_benchmark]
#[bench::lesson(setup = animation_frames, teardown = drop_frames)]
fn animate_frame(mut frames: AnimationFrames) -> (usize, AnimationFrames) {
    (black_box(frames.frame()), frames)
}

// The lesson's live region at a new slider value: its sub-pipeline, the
// box composed into its page, the display list encoded.
#[library_benchmark]
#[bench::lesson(setup = region_frames, teardown = drop_frames)]
fn region_frame(mut frames: RegionFrames) -> (usize, RegionFrames) {
    (black_box(frames.frame()), frames)
}

library_benchmark_group!(name = live, benchmarks = [animate_frame, region_frame]);

library_benchmark_group!(
    name = reference,
    benchmarks = [compile_reference_cold, recompile_reference_after_edit]
);

library_benchmark_group!(
    name = compile,
    benchmarks = [
        compile_cold,
        recompile_after_edit,
        preview_after_edit,
        check_after_edit,
        restyle,
        rebalance,
        compile_variants,
        compile_paper,
        export_docx,
        export_pptx,
        recompose,
        parse,
        type_keystroke,
        type_in_broken_source
    ]
);

main!(
    config = LibraryBenchmarkConfig::default()
        // One thread, so that counts do not depend on how work is shared
        // out.
        .env("RAYON_NUM_THREADS", "1")
        .tool(Callgrind::default().soft_limits([(EventKind::Ir, LIMIT)])),
    library_benchmark_groups = [compile, reference, live]
);
