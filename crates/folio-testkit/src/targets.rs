//! The workloads of the rows of SPEC §14.1 that are neither a plain
//! compile nor a live frame (#165), which `folio-wall` times: structural
//! edits in the editor, a reflowing edit to its first visible page, the
//! re-balance of a column set, a cold compile, the Word and PowerPoint
//! exports, and the peak memory of an editing session.
//!
//! Each timed workload is prepared by a function here, which returns the
//! part to time as a closure ([`Timed`]).

use std::any::Any;
use std::path::Path;
use std::sync::Arc;

use folio::caret::{Bodies, CaretPages, CaretRequest};
use folio::edit::Editor;
use folio::float_drag::Frame;
use folio::handles::Handles;
use folio::loader::Loader;
use folio::{BuildKey, BuildMode, Fragment, Name, Target, World, span_map};
use folio_fonts::FontCache;
use folio_render::{DisplayList, wire};

use crate::corpus::{self, Project};
use crate::live_budget;
use crate::refdoc::{self, Edit, Spec};

/// The timed part of a workload. It returns what it leaves to be dropped,
/// so that the caller can stop the clock first.
pub type Timed = Box<dyn FnOnce() -> Box<dyn Any>>;

/// The entry file of every project here.
const MAIN: &str = "main.fol";

/// A corpus project by name.
fn corpus_project(name: &str) -> Project {
    corpus::projects()
        .into_iter()
        .find(|project| project.name == name)
        .unwrap_or_else(|| panic!("the corpus project {name}"))
}

/// Lays a PDF build out for an editor, doing what `folio-node`'s
/// `Project.pages` does (`lay_out` in its `pages.rs`; SPEC §12.4), makes
/// the caret maps of two pages in view, in the middle of the document
/// (`Pages.caretPages`), and returns what the core keeps while the pages
/// are shown: the block handles, the overrides, the caret maps made and
/// their JSON, every page's encoded display list, the span-map index and
/// the pages. What it costs to hand these to JavaScript is not in it.
///
/// # Panics
///
/// When the build cannot be laid out.
pub fn editor_pages(world: &World, variant: Option<&Name>) -> Box<dyn Any> {
    let target = Target::Pdf;
    let pages = folio::pages(world, target, variant)
        .expect("not cancelled")
        .expect("the build is laid out");
    let fragments: Vec<&Fragment> = pages.pages.iter().map(|p| &p.fragment).collect();
    let document = folio::document(world, variant)
        .expect("not cancelled")
        .expect("a document");
    let mut handles = Handles::new(&document, &fragments);
    if handles.has_declared_notes()
        && let Some(text) = folio::text(world, target, variant).expect("not cancelled")
    {
        handles.set_in_text(&text);
    }
    let overrides = folio::overrides(world, [pdf_build(variant)]).expect("not cancelled");
    let fonts = folio::fonts(world).expect("not cancelled");
    let lists: Vec<Vec<u8>> = fragments.iter().map(|f| encoded(f)).collect();
    let svg_fonts = folio::svg_fonts(world, target, variant).expect("not cancelled");
    let index = Arc::new(span_map::Index::new(world, &fragments));
    let frames: Vec<Frame> = pages.pages.iter().map(|p| Frame::of(&p.master)).collect();
    let kept: Arc<Vec<Fragment>> =
        Arc::new(pages.pages.iter().map(|p| p.fragment.clone()).collect());
    let bodies = Bodies::new(world, target, variant, None, false).expect("not cancelled");
    let carets = CaretPages::new(Arc::clone(&kept), Arc::clone(&index), fonts, bodies);
    let middle = fragments.len() / 2;
    let caret = carets.answer(&CaretRequest {
        pages: vec![middle, middle + 1],
        ..CaretRequest::default()
    });
    Box::new((
        (handles, overrides, carets, caret),
        (lists, svg_fonts, index, frames, kept),
    ))
}

/// A page's display list as the wire carries it.
fn encoded(page: &Fragment) -> Vec<u8> {
    wire::encode(&DisplayList::from_fragment(page))
}

/// Lays a build out before an edit and runs every query [`editor_pages`]
/// reads, so that the edit finds the project as it is when its pages are
/// shown. The caret maps, the handles and the index are not memoised, so
/// making them here would change nothing.
fn laid_out(world: &World, variant: Option<&Name>) {
    let pages = folio::pages(world, Target::Pdf, variant).expect("not cancelled");
    assert!(pages.is_some(), "the build is laid out");
    folio::overrides(world, [pdf_build(variant)]).expect("not cancelled");
    folio::fonts(world).expect("not cancelled");
    folio::svg_fonts(world, Target::Pdf, variant).expect("not cancelled");
}

/// The PDF build of a variant.
fn pdf_build(variant: Option<&Name>) -> BuildKey {
    BuildKey {
        variant: variant.cloned(),
        version: None,
        target: Target::Pdf,
    }
}

/// The question [`insert_question`] inserts.
const QUESTION: &str = "
  A trolley of mass 0.50 kg rolls from rest down a smooth ramp.

  #part(marks: 2)[
    Calculate its speed after it has dropped through a height of 0.20 m.
    #answer(lines: 3)[Its potential energy becomes kinetic energy. #mark(\"M1\")]
  ]
";

/// Inserts a question before the third of the open question paper `world`
/// holds (the acceptance exam), as the insert menu does.
fn question_inserted(world: &mut World, editor: &mut Editor) {
    editor
        .transact(world, MAIN, "Insert question", None, |tx| {
            let at = tx
                .text()
                .match_indices("\n#question(")
                .nth(2)
                .map(|(i, _)| i + 1)
                .expect("a third question");
            tx.edit_source(at..at, "\n\n")?;
            tx.insert_element(at, "question", &[("marks", "2")], Some(QUESTION))
        })
        .expect("a valid edit");
}

/// A structural edit: a question inserted into the acceptance exam, open
/// in the editor, to the pages the editor shows ([`editor_pages`]).
pub fn insert_question() -> Timed {
    let mut world = corpus_project("acceptance").world(BuildMode::Build);
    let exam = Name::new("exam").expect("a name");
    laid_out(&world, Some(&exam));
    let mut editor = Editor::new();
    editor.open(&world, MAIN).expect("the entry file");
    Box::new(move || {
        question_inserted(&mut world, &mut editor);
        let pages = editor_pages(&world, Some(&exam));
        Box::new((pages, world, editor))
    })
}

/// Drags the first figure after the middle of the reference document to
/// before the block that follows it, as a drop of its handle does. Returns
/// where the figure stood.
fn figure_dragged(world: &mut World, editor: &mut Editor) -> usize {
    let mut from = 0;
    editor
        .transact(world, MAIN, "Move figure", None, |tx| {
            let text = tx.text();
            let middle = text.ceil_char_boundary(text.len() / 2);
            // A figure and the paragraph after the one that follows it.
            let (figure, to) = text[middle..]
                .match_indices("\n\n#figure")
                .find_map(|(i, _)| {
                    let figure = middle + i + 2;
                    let next = figure + text[figure..].find("\n\nThe ")? + 2;
                    let to = next + text[next..].find("\n\nThe ")? + 2;
                    Some((figure, to))
                })
                .expect("a figure with paragraphs after it");
            from = figure;
            tx.move_blocks(figure, figure, to, false)
        })
        .expect("a valid edit");
    from
}

/// A structural edit: a figure dragged past a paragraph in the middle of
/// the reference document, open in the editor, to the pages the editor
/// shows ([`editor_pages`]).
pub fn drag_figure() -> Timed {
    let mut world = refdoc::generate(&Spec::REFERENCE).world(BuildMode::Build);
    laid_out(&world, None);
    let mut editor = Editor::new();
    editor.open(&world, MAIN).expect("the entry file");
    Box::new(move || {
        figure_dragged(&mut world, &mut editor);
        let pages = editor_pages(&world, None);
        Box::new((pages, world, editor))
    })
}

/// What [`Reflow`] inserts: a paragraph of some six lines.
const PARAGRAPH: &str = "This paragraph is new, and it takes several lines of the page, so that \
    everything after it moves down. The pendulum swings with a constant period as long as its \
    amplitude stays small. The period depends on the length of the string and on the strength of \
    the gravitational field, and it does not depend on the mass of the bob. A longer string gives \
    a longer period, which a student can check with a ruler and a stopwatch by timing twenty \
    swings and dividing the time by twenty.\n\n";

/// The reference document, laid out, with an edit that reflows every page
/// after it: `PARAGRAPH` inserted at the start of the document's second
/// section.
#[derive(Debug)]
pub struct Reflow {
    world: World,
    /// The bytes of the source where the paragraph goes.
    at: usize,
    /// The page that shows them, which the reader looks at.
    page: usize,
}

impl Reflow {
    /// The document of `spec`, laid out.
    pub fn new(spec: &Spec) -> Self {
        let project = refdoc::generate(spec);
        let world = project.world(BuildMode::Build);
        let text = &project.sources[MAIN];
        let section = text
            .match_indices("\n== ")
            .nth(1)
            .map(|(i, _)| i)
            .expect("a second section");
        let at = section + text[section..].find("\n\nThe ").expect("a paragraph") + 2;
        let pages = folio::pages(&world, Target::Pdf, None)
            .expect("not cancelled")
            .expect("the document is laid out");
        let fragments: Vec<&Fragment> = pages.pages.iter().map(|p| &p.fragment).collect();
        let page = span_map::find(&world, &fragments, MAIN, at..at + 3)
            .first()
            .expect("the paragraph is shown")
            .page;
        Self { world, at, page }
    }

    /// The page the edit is on, from 0.
    pub fn page(&self) -> usize {
        self.page
    }

    /// The document's world.
    pub fn world(&self) -> &World {
        &self.world
    }

    /// Makes the edit and lays out the pages through the one it is on, as
    /// the preview does first (SPEC §12.2): that page's encoded display
    /// list.
    pub fn first_page(&mut self) -> Vec<u8> {
        self.world
            .edit_source(MAIN, self.at..self.at, PARAGRAPH)
            .expect("a valid edit");
        let first = folio::pages_through(&self.world, Target::Pdf, None, self.page)
            .expect("not cancelled")
            .expect("the document is laid out");
        encoded(&first.pages.pages[self.page].fragment)
    }
}

/// An edit that reflows every following page of the reference document, to
/// its first visible page ([`Reflow`]).
pub fn reflow() -> Timed {
    let mut reflow = Reflow::new(&Spec::REFERENCE);
    Box::new(move || {
        let list = reflow.first_page();
        Box::new((list, reflow))
    })
}

/// The multicol corpus project laid out, and a word added to the last
/// paragraph of its two-column set, which ends balanced on its second
/// page: the edit the benchmark `rebalance` counts.
fn column_set() -> (World, Edit) {
    let project = corpus_project("multicol");
    let world = project.world(BuildMode::Build);
    laid_out(&world, None);
    let at = project.sources[MAIN]
        .find("so it lands about")
        .expect("the set's last paragraph");
    let edit = Edit {
        path: MAIN.into(),
        range: at..at + 2,
        with: "so then",
    };
    (world, edit)
}

/// Lays out a project's pages and nothing after them.
fn page_stage(world: &World) {
    let pages = folio::pages(world, Target::Pdf, None).expect("not cancelled");
    assert!(pages.is_some(), "the project is laid out");
}

/// The re-balance of one column set: the page stage alone after an edit in
/// the set, with the edited paragraph already broken into lines. Beside the
/// balancing it holds the page builder's walk through the project's other,
/// unchanged pages.
pub fn rebalance() -> Timed {
    let (mut world, edit) = column_set();
    world
        .edit_source(&edit.path, edit.range, edit.with)
        .expect("a valid edit");
    folio::lines(&world, Target::Pdf, None).expect("not cancelled");
    Box::new(move || {
        page_stage(&world);
        Box::new(world)
    })
}

/// The same edit as [`rebalance`]'s with every stage in the time, from the
/// edit to the pages.
pub fn column_edit() -> Timed {
    let (mut world, edit) = column_set();
    Box::new(move || {
        world
            .edit_source(&edit.path, edit.range, edit.with)
            .expect("a valid edit");
        page_stage(&world);
        Box::new(world)
    })
}

/// The slides of the reference deck (SPEC §14.1).
pub const DECK_SLIDES: usize = 40;

/// The reference deck of SPEC §14.1, 40 slides with 150 steps: the
/// acceptance lesson padded to them ([`live_budget::padded_lesson`]), with
/// one more step on each slide added.
pub fn reference_deck() -> Project {
    let mut project = live_budget::padded_lesson(DECK_SLIDES);
    let main = project.sources.get_mut(MAIN).expect("the entry file");
    let step = "time of flight. #pause\n";
    *main = main.replace(
        step,
        &format!("{step}  - Find its greatest height. #pause\n"),
    );
    project
}

/// An Office export of a project, in a world whose PDF is compiled already
/// (`open`: a project open in Studio, exported for the first time) or in a
/// fresh one of a warm process, its caches empty.
fn export(project: Project, target: Target, variant: Option<&str>, open: bool) -> Timed {
    let variant = variant.map(|name| Name::new(name).expect("a name"));
    let compile = move |world: &World, target| {
        let compiled = folio::compile(world, target, variant.as_ref()).expect("not cancelled");
        compiled.output.expect("the build has no errors")
    };
    let opened = open.then(|| {
        let world = project.world(BuildMode::Build);
        compile(&world, Target::Pdf);
        world
    });
    Box::new(move || {
        let world = opened.unwrap_or_else(|| project.world(BuildMode::Build));
        let bytes = compile(&world, target);
        Box::new((bytes, world))
    })
}

/// The reference document exported to Word, in a world that has compiled its PDF
/// (`open`) or in a fresh one.
pub fn export_docx(open: bool) -> Timed {
    export(refdoc::generate(&Spec::REFERENCE), Target::Docx, None, open)
}

/// The reference deck exported to PowerPoint; see
/// [`export_docx`] for `open`.
pub fn export_pptx(open: bool) -> Timed {
    export(reference_deck(), Target::Pptx, Some("slides"), open)
}

/// Writes a project's files into a directory, as a teacher has them.
///
/// # Panics
///
/// When a file cannot be written.
pub fn write_project(project: &Project, dir: &Path) {
    let write = |path: &str, bytes: &[u8]| {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().expect("a file's folder")).expect("a folder");
        std::fs::write(path, bytes).expect("a project file");
    };
    write("folio.toml", project.manifest.as_bytes());
    for (path, text) in &project.sources {
        write(path, text.as_bytes());
    }
    for (path, bytes) in &project.files {
        write(path, bytes);
    }
}

/// What `folio build` does with a project of one PDF build in `root`: reads
/// it from disk, with the system's fonts and the font cache, compiles it
/// and writes `out.pdf` beside it.
///
/// # Panics
///
/// When the project cannot be read, compiled or written.
pub fn build_from_disk(root: &Path) {
    let cache = FontCache::default_dir().map(FontCache::new);
    let mut loader = Loader::new(root)
        .expect("a project")
        .with_font_cache(cache.clone());
    let mut world = loader.world(World::builder()).expect("a valid project");
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).expect("its files");
    world
        .load_fonts(root, cache.as_ref())
        .expect("the project's fonts");
    world.set_system_fonts(folio::system_fonts());
    let compiled = folio::compile(&world, Target::Pdf, None).expect("not cancelled");
    let pdf = compiled.output.expect("the build has no errors");
    std::fs::write(root.join("out.pdf"), &pdf[..]).expect("the PDF is written");
}

/// The parts of [`editing_session`], after each of which it reports.
pub const SESSION: [&str; 5] = ["compiled", "opened", "typed", "restyled", "exported"];

/// An editing session on the reference document, as Studio's core process
/// has one: the document compiled, then laid out for the editor, 40 letters
/// typed on the fast path, a figure dragged and the body's font size
/// changed, each laid out again and checked, then exports to PDF and Word.
/// Calls `after` with the name of each part ([`SESSION`]) once it is done.
///
/// # Panics
///
/// When an edit is refused or a build fails.
pub fn editing_session(spec: &Spec, mut after: impl FnMut(&'static str)) {
    let project = refdoc::generate(spec);
    let mut world = World::builder()
        .long_lived(true)
        .build(&project.manifest, None)
        .expect("a valid project");
    for (path, text) in &project.sources {
        world.set_source(path, text).expect("a valid path");
    }
    // The pages shown, which the core keeps until the next ones are made.
    let show = |world: &World, shown: &mut Option<Box<dyn Any>>| {
        *shown = Some(editor_pages(world, None));
        folio::check(world, Target::Pdf, None).expect("not cancelled");
    };
    let compiled = folio::compile(&world, Target::Pdf, None).expect("not cancelled");
    assert!(compiled.output.is_some(), "the build has no errors");
    drop(compiled);
    after(SESSION[0]);
    let mut shown = None;
    show(&world, &mut shown);
    after(SESSION[1]);

    let word = Edit::word(&project);
    let clock = folio::layout::SystemClock::new();
    let mut typist = folio::typing::Typist::new(Target::Pdf, None);
    typist.settle(&world).expect("not cancelled");
    for i in 0..40 {
        let at = word.range.start + i;
        let typed = typist
            .type_text(&world, &word.path, at..at, "a", &clock)
            .expect("a valid edit");
        typist.commit(&mut world, typed).expect("a valid edit");
        // The full layout follows every tenth letter, as after a pause.
        if i % 10 == 9 {
            show(&world, &mut shown);
            typist.settle(&world).expect("not cancelled");
        }
    }
    after(SESSION[2]);

    let mut editor = Editor::new();
    editor.open(&world, MAIN).expect("the entry file");
    figure_dragged(&mut world, &mut editor);
    show(&world, &mut shown);
    let style = Edit::style(&project);
    world
        .edit_source(&style.path, style.range, style.with)
        .expect("a valid edit");
    show(&world, &mut shown);
    after(SESSION[3]);

    for target in [Target::Pdf, Target::Docx] {
        let compiled = folio::compile(&world, target, None).expect("not cancelled");
        assert!(compiled.output.is_some(), "the build has no errors");
    }
    after(SESSION[4]);
    drop(shown);
}

/// The most memory this process has held so far, in bytes: `VmHWM` of
/// `/proc/self/status`, so `None` away from Linux.
pub fn peak_memory() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find_map(|l| l.strip_prefix("VmHWM:"))?;
    let kib: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    Some(kib * 1024)
}
