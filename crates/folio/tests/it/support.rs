//! What the integration tests share: worlds made from sources given in the
//! test or from the corpus, the parts of written Office files, and readers
//! of laid-out pages.
//!
//! A test file keeps a helper of its own where it differs, such as a `world`
//! with the file's own stylesheet, and builds it on these.

use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use folio::loader::Loader;
use folio::style::{NodeName, Styled, StyledNode};
use folio::{
    Compiled, Diagnostic, FragmentItem, GlyphRun, Name, OfficeMode, Page, Pages, Resolution,
    Severity, Target, Text, World, diag,
};
use folio_component::{Abs, Fragment, Point, Value};

/// The text of a manifest whose project is `main.fol`, in the edition and
/// with the compiler every test uses: `[project]` with those three keys,
/// then the given text, which goes on with the keys of `[project]`. With two
/// arguments, the first stands before `[project]`.
macro_rules! manifest {
    ($rest:literal) => {
        crate::support::manifest!("", $rest)
    };
    ($before:literal, $rest:literal) => {
        concat!(
            $before,
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n",
            $rest
        )
    };
}
pub(crate) use manifest;

/// A world of `manifest` with `sources`, each a path and its text, added in
/// their order.
#[track_caller]
pub(crate) fn world(manifest: &str, sources: &[(&str, &str)]) -> World {
    let mut world = World::new(manifest).unwrap();
    for (path, text) in sources {
        world.set_source(path, text).unwrap();
    }
    world
}

/// [`world`], with its Office files written to match the PDF.
#[track_caller]
pub(crate) fn match_pdf_world(manifest: &str, sources: &[(&str, &str)]) -> World {
    let mut world = world(manifest, sources);
    world.set_office_mode(OfficeMode::MatchPdf);
    world
}

/// The directory of the test corpus, a project in each of its directories.
pub(crate) fn corpus_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus")
}

/// The project in `dir`, read as the command line reads it, with its fonts.
#[track_caller]
pub(crate) fn load(dir: &Path) -> World {
    let mut loader = Loader::new(dir).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    world.load_fonts(dir, None).unwrap();
    world
}

/// The corpus project `name`.
#[track_caller]
pub(crate) fn corpus(name: &str) -> World {
    load(&corpus_dir().join(name))
}

/// [`corpus`], with its Office files written to match the PDF.
#[track_caller]
pub(crate) fn match_pdf_corpus(name: &str) -> World {
    let mut world = corpus(name);
    world.set_office_mode(OfficeMode::MatchPdf);
    world
}

/// The files of the package `bytes`, each its name and its text, in the
/// package's order; bytes that are not UTF-8 are replaced.
#[track_caller]
pub(crate) fn parts(bytes: &[u8]) -> Vec<(String, String)> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..archive.len())
        .map(|i| {
            let mut file = archive.by_index(i).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            (name, String::from_utf8_lossy(&data).into_owned())
        })
        .collect()
}

/// The text of the file `name` of the package `bytes`, which holds it.
#[track_caller]
pub(crate) fn read_part(bytes: &[u8], name: &str) -> String {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut file = archive
        .by_name(name)
        .unwrap_or_else(|error| panic!("{name}: {error}"));
    let mut text = String::new();
    file.read_to_string(&mut text).unwrap();
    text
}

/// The name `text`, such as a variant's.
pub(crate) fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

/// The variant `name`, as a build names it.
pub(crate) fn variant(name: &str) -> Option<Name> {
    Some(Name::new(name).unwrap())
}

/// A manifest of a project in the language `lang` with the stylesheet
/// `styles/main.fsty`.
pub(crate) fn manifest_in(lang: &str) -> String {
    format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"{lang}\"\nstyles = [\"styles/main.fsty\"]\n"
    )
}

/// A world with one Word variant, `notes`, in British English, its files
/// written to match the PDF.
pub(crate) fn notes_world(styles: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.notes]\ntargets = [\"docx\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(OfficeMode::MatchPdf);
    world
        .set_source(
            "styles/main.fsty",
            &format!("doc {{ font: \"Source Serif 4\"; font-size: 11pt; }}\n{styles}"),
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// A paragraph of `n` words starting with `first`.
pub(crate) fn prose(first: &str, n: usize) -> String {
    let words = ["force", "energy", "momentum", "field", "charge", "wave"];
    let mut out = String::from(first);
    for i in 0..n {
        out.push(' ');
        out.push_str(words[i % words.len()]);
    }
    out.push('.');
    out
}

/// Runs `check` on each of `projects` on threads of their own, one per
/// core, and fails with the first project's failure, in order, if any
/// fails. The projects are independent, so this checks what checking them
/// one after the other checks.
pub(crate) fn each_project(projects: &[PathBuf], check: impl Fn(&Path) + Sync) {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failed = std::sync::Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    std::thread::scope(|scope| {
        for _ in 0..threads.min(projects.len()) {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(dir) = projects.get(i) else { break };
                    if let Err(panic) =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check(dir)))
                    {
                        failed.lock().unwrap().push((i, panic));
                    }
                }
            });
        }
    });
    let mut failed = failed.into_inner().unwrap();
    failed.sort_by_key(|(i, _)| *i);
    if let Some((_, panic)) = failed.into_iter().next() {
        std::panic::resume_unwind(panic);
    }
}

/// Writes `text` to `path` under `root`, making the folders it needs.
pub(crate) fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// The text of the PDF build without a variant.
pub(crate) fn text(world: &World) -> Text {
    folio::text(world, Target::Pdf, None).unwrap().unwrap()
}

/// The pages of the PDF build without a variant.
pub(crate) fn pages(world: &World) -> Pages {
    folio::pages(world, Target::Pdf, None).unwrap().unwrap()
}

/// The pages of the PDF build of `variant`.
pub(crate) fn variant_pages(world: &World, variant: &str) -> Pages {
    folio::pages(world, Target::Pdf, Some(&name(variant)))
        .unwrap()
        .unwrap()
}

/// The styled tree of the PDF build without a variant.
pub(crate) fn styled(world: &World) -> Styled {
    folio::styles(world, Target::Pdf, None).unwrap().unwrap()
}

/// What the PDF build without a variant resolves.
pub(crate) fn resolution(world: &World) -> Resolution {
    folio::resolve(world, Target::Pdf, None).unwrap().unwrap()
}

/// What the PDF build of `variant` resolves.
pub(crate) fn variant_resolution(world: &World, variant: &str) -> Resolution {
    folio::resolve(world, Target::Pdf, Some(&name(variant)))
        .unwrap()
        .unwrap()
}

/// The text of each reference, with no-break spaces written `~`.
pub(crate) fn references(world: &World) -> Vec<String> {
    folio::resolve(world, Target::Pdf, None)
        .unwrap()
        .unwrap()
        .references
        .iter()
        .map(|r| r.text.as_str().replace('\u{a0}', "~"))
        .collect()
}

/// The numbers of the footnotes, in document order.
pub(crate) fn footnote_numbers(world: &World) -> Vec<String> {
    let resolution = resolution(world);
    resolution
        .footnotes
        .iter()
        .map(|f| {
            resolution
                .number(folio::ResolveTarget::element(f.location))
                .and_then(|n| n.number.clone())
                .map(|n| n.to_string())
                .unwrap_or_default()
        })
        .collect()
}

/// The text of every paragraph a variant sets, with no-break spaces
/// written `~`.
pub(crate) fn variant_paragraphs(world: &World, variant: &str) -> Vec<String> {
    folio::text(world, Target::Pdf, Some(&name(variant)))
        .unwrap()
        .unwrap()
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().replace('\u{a0}', "~"))
        .collect()
}

/// The bytes of the PDF without a variant.
pub(crate) fn pdf(world: &World) -> Vec<u8> {
    let compiled = folio::compile(world, Target::Pdf, None).unwrap();
    compiled.output.expect("a PDF").to_vec()
}

/// The text read back from the PDF without a variant.
pub(crate) fn pdf_text(world: &World) -> String {
    let compiled = folio::compile(world, Target::Pdf, None).unwrap();
    let pdf = compiled.output.expect("a PDF");
    folio_pdf::extract_text(&pdf).unwrap().pages.join(" ")
}

/// The diagnostics of the PDF build without a variant.
pub(crate) fn diagnostics(world: &World) -> Vec<Diagnostic> {
    folio::compile(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .to_vec()
}

/// The severity and message of each diagnostic of the PDF build of
/// `variant`.
pub(crate) fn variant_diagnostics(world: &World, variant: &str) -> Vec<(Severity, String)> {
    folio::compile(world, Target::Pdf, Some(&name(variant)))
        .unwrap()
        .diagnostics
        .iter()
        .map(|d| (d.severity, d.message.to_string()))
        .collect()
}

/// The message of each diagnostic of the PDF build of the variant `name`.
pub(crate) fn variant_messages(world: &World, name: &str) -> Vec<String> {
    folio::compile(world, Target::Pdf, variant(name).as_ref())
        .unwrap()
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect()
}

/// Every diagnostic's message, except those for what Folio does not lay
/// out yet.
pub(crate) fn messages(world: &World) -> Vec<String> {
    folio::compile(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .filter(|m| !m.contains("not laid out") && !m.contains("not implemented"))
        .collect()
}

/// The errors of a build, each with the source text its span points at.
pub(crate) fn errors_in(world: &World) -> Vec<(String, String)> {
    let compiled = folio::compile(world, Target::Pdf, None).unwrap();
    let main = world.source("main.fol").unwrap();
    compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| {
            let at = diag::locate(world, d.span)
                .map(|location| main.text()[location.bytes].to_string())
                .unwrap_or_default();
            (d.message.to_string(), at)
        })
        .collect()
}

/// An error and the source its span points at.
pub(crate) fn error(message: &str, at: &str) -> (String, String) {
    (message.to_string(), at.to_string())
}

/// Each diagnostic's severity, message and the source text it points at.
pub(crate) fn located(world: &World, compiled: &Compiled) -> Vec<(Severity, String, String)> {
    compiled
        .diagnostics
        .iter()
        .map(|d| {
            let at = diag::locate(world, d.span).map_or(String::new(), |l| {
                let source = world.source(&l.path).unwrap();
                source.text()[l.bytes].to_string()
            });
            (d.severity, d.message.to_string(), at)
        })
        .collect()
}

/// The nodes of the element or part `element`, or the pages for `page`, in
/// document order.
pub(crate) fn all<'a>(styled: &'a Styled, element: &str) -> Vec<&'a StyledNode> {
    styled
        .nodes()
        .into_iter()
        .filter(|n| match &n.name {
            NodeName::Element(qualified) => qualified.to_string() == element,
            NodeName::Part(part) => part.as_str() == element,
            NodeName::Page => element == "page",
        })
        .collect()
}

/// The first of [`all`].
pub(crate) fn first<'a>(styled: &'a Styled, element: &str) -> &'a StyledNode {
    all(styled, element)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("no `{element}`"))
}

/// The computed value of `property` on `node`, or `none`.
pub(crate) fn get(styled: &Styled, node: &StyledNode, property: &str) -> Value {
    styled.value(node, property).cloned().unwrap_or(Value::None)
}

/// A length of `value` points.
pub(crate) fn pt(value: f64) -> Value {
    Value::Length(Abs::pt(value))
}

/// The glyph runs of a fragment and its descendants, with their origins on
/// the page.
pub(crate) fn runs(fragment: &Fragment, at: Point, out: &mut Vec<(Point, String)>) {
    for (pos, item) in &fragment.items {
        let p = Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            FragmentItem::Group(group) => runs(group, p, out),
            FragmentItem::Text(run) => out.push((p, run.text.to_string())),
            _ => {}
        }
    }
}

/// The glyph runs of a page, with their origins.
pub(crate) fn page_runs(page: &Page) -> Vec<(Point, String)> {
    let mut out = Vec::new();
    runs(&page.fragment, Point::zero(), &mut out);
    out
}

/// The text of a page's runs, in drawing order.
pub(crate) fn page_text(page: &Page) -> String {
    page_runs(page)
        .into_iter()
        .map(|(_, t)| t)
        .collect::<Vec<_>>()
        .join(" ")
}

/// The leftmost x of the runs of a page that hold `needle`.
pub(crate) fn x_of(page: &Page, needle: &str) -> Option<Abs> {
    page_runs(page)
        .into_iter()
        .filter(|(_, t)| t.contains(needle))
        .map(|(p, _)| p.x)
        .reduce(Abs::min)
}

/// Every glyph run on the pages: its page, where its baseline starts on
/// the page, and its text.
pub(crate) fn runs_of_pages(pages: &Pages) -> Vec<(usize, Point, String)> {
    fn walk(fragment: &Fragment, at: Point, page: usize, out: &mut Vec<(usize, Point, String)>) {
        for (pos, item) in &fragment.items {
            let here = Point::new(at.x + pos.x, at.y + pos.y);
            match item {
                FragmentItem::Group(group) => walk(group, here, page, out),
                FragmentItem::Text(run) => {
                    let text: String = run
                        .glyphs
                        .iter()
                        .map(|g| &run.text[g.range.start as usize..g.range.end as usize])
                        .collect();
                    out.push((page, here, text));
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for (i, page) in pages.pages.iter().enumerate() {
        walk(&page.fragment, Point::zero(), i, &mut out);
    }
    out
}

/// The first run that shows `word`: its page and where its baseline starts.
pub(crate) fn find(pages: &Pages, word: &str) -> (usize, Point) {
    runs_of_pages(pages)
        .into_iter()
        .find(|(.., text)| text.contains(word))
        .map(|(page, at, _)| (page, at))
        .unwrap_or_else(|| panic!("no run shows {word:?}"))
}

/// The glyph runs of a fragment and its descendants, whole, with their
/// origins on the page.
pub(crate) fn glyph_runs(fragment: &Fragment, at: Point, out: &mut Vec<(GlyphRun, Point)>) {
    for (pos, item) in &fragment.items {
        let origin = at + *pos;
        match item {
            FragmentItem::Group(group) => glyph_runs(group, origin, out),
            FragmentItem::Text(run) => out.push((run.clone(), origin)),
            _ => {}
        }
    }
}

/// Calls `see` with every item of a fragment and its descendants and where
/// it stands on the page.
pub(crate) fn walk(fragment: &Fragment, at: Point, see: &mut dyn FnMut(Point, &FragmentItem)) {
    for (pos, item) in &fragment.items {
        let here = Point::new(at.x + pos.x, at.y + pos.y);
        see(here, item);
        if let FragmentItem::Group(group) = item {
            walk(group, here, see);
        }
    }
}

/// The baseline of the first run of the first page that shows `word`.
pub(crate) fn baseline(pages: &Pages, word: &str) -> f64 {
    baseline_on(pages, 0, word)
}

/// The baseline of the first run of a page, counted from 0, that shows
/// `word`.
pub(crate) fn baseline_on(pages: &Pages, page: usize, word: &str) -> f64 {
    let mut found = None;
    walk(
        &pages.pages[page].fragment,
        Point::zero(),
        &mut |at, item| {
            if let FragmentItem::Text(run) = item
                && run.text.contains(word)
            {
                found.get_or_insert(at.y.to_pt());
            }
        },
    );
    found.unwrap_or_else(|| panic!("no run shows {word:?}"))
}

/// The baselines of the glyph runs of a page, from the top.
pub(crate) fn baselines(fragment: &Fragment, y: f64, out: &mut Vec<f64>) {
    for (pos, item) in &fragment.items {
        let y = y + pos.y.to_pt();
        match item {
            FragmentItem::Group(group) => baselines(group, y, out),
            FragmentItem::Text(_) => out.push(y),
            _ => {}
        }
    }
}

/// The text each page shows.
pub(crate) fn page_texts(pages: &Pages) -> Vec<String> {
    fn walk(fragment: &Fragment, out: &mut String) {
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, out),
                FragmentItem::Text(run) => {
                    out.push_str(&run.text);
                    out.push(' ');
                }
                _ => {}
            }
        }
    }
    pages
        .pages
        .iter()
        .map(|page| {
            let mut out = String::new();
            walk(&page.fragment, &mut out);
            out
        })
        .collect()
}

/// The font size of the first run that shows `word`.
pub(crate) fn size_of(pages: &Pages, word: &str) -> Abs {
    fn walk(fragment: &Fragment, word: &str) -> Option<Abs> {
        fragment.items.iter().find_map(|(_, item)| match item {
            FragmentItem::Group(group) => walk(group, word),
            FragmentItem::Text(run) if run.text.contains(word) => Some(run.size),
            _ => None,
        })
    }
    pages
        .pages
        .iter()
        .find_map(|page| walk(&page.fragment, word))
        .unwrap_or_else(|| panic!("no run shows {word:?}"))
}

/// The first page of the PDF without a variant.
pub(crate) fn first_page(world: &World) -> Page {
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    pages.pages[0].clone()
}

/// The left edge and width of each shape of a fragment and its
/// descendants, in page coordinates.
pub(crate) fn shape_extents(fragment: &Fragment, at: Point, out: &mut Vec<(Abs, Abs)>) {
    for (pos, item) in &fragment.items {
        let here = Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            FragmentItem::Group(group) => shape_extents(group, here, out),
            FragmentItem::Shape { shape, .. } => {
                // The crate's path types are not re-exported: read the
                // points from their debug form (`x: 12.5pt`).
                let debug = format!("{:?}", shape.path);
                let xs: Vec<f64> = debug
                    .split("x: ")
                    .skip(1)
                    .map(|rest| rest[..rest.find("pt").unwrap()].parse().unwrap())
                    .collect();
                let max = xs.iter().copied().fold(f64::MIN, f64::max);
                let min = xs.iter().copied().fold(f64::MAX, f64::min);
                out.push((here.x + Abs::pt(min), Abs::pt(max - min)));
            }
            _ => {}
        }
    }
}

/// A step as its label writes it: a, b … z, aa, ab.
pub(crate) fn letters(mut n: u32) -> String {
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        out.push(char::from(b'a' + (n % 26) as u8));
        n /= 26;
    }
    out.iter().rev().collect()
}

/// The parts of the Word file of the variant `notes`, by name, and the
/// messages of the build's diagnostics.
pub(crate) fn compile_docx(world: &World) -> (Vec<(String, String)>, Vec<String>) {
    let variant = Name::new("notes").unwrap();
    let compiled = folio::compile(world, Target::Docx, Some(&variant)).unwrap();
    let messages = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let parts = parts(&bytes);
    (parts, messages)
}

/// The text of the part `name`, which `parts` holds.
pub(crate) fn part<'a>(parts: &'a [(String, String)], name: &str) -> &'a str {
    &parts
        .iter()
        .find(|(n, _)| n == name)
        .unwrap_or_else(|| panic!("no part {name}"))
        .1
}

/// [`parts`], without those that are not text.
pub(crate) fn text_parts(bytes: &[u8]) -> Vec<(String, String)> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut out = Vec::new();
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).unwrap();
        let mut text = String::new();
        if file.read_to_string(&mut text).is_ok() {
            out.push((file.name().unwrap().into_owned(), text));
        }
    }
    out
}

/// The `w:style` element of a style id in `styles.xml`.
pub(crate) fn word_style<'a>(styles: &'a str, id: &str) -> &'a str {
    let start = styles
        .find(&format!(r#"w:styleId="{id}""#))
        .unwrap_or_else(|| panic!("no style {id}: {styles}"));
    let end = start + styles[start..].find("</w:style>").expect("a closed style");
    &styles[start..end]
}

/// The `w:sectPr` elements of the document, in order.
pub(crate) fn sections(document: &str) -> Vec<&str> {
    document
        .match_indices("<w:sectPr>")
        .map(|(at, _)| {
            let end = document[at..].find("</w:sectPr>").unwrap() + at;
            &document[at..end]
        })
        .collect()
}

/// The words of [`mixed_prose`].
pub(crate) const WORDS: &[&str] = &[
    "force",
    "energy",
    "momentum",
    "the",
    "of",
    "a",
    "field",
    "charge",
    "is",
    "and",
    "wave",
    "particle",
    "mass",
    "velocity",
    "in",
    "acceleration",
];

/// `words` words of prose, different for each seed.
pub(crate) fn mixed_prose(seed: usize, words: usize) -> String {
    (0..words)
        .map(|i| WORDS[(seed * 7 + i * 3 + i / 5) % WORDS.len()])
        .collect::<Vec<_>>()
        .join(" ")
}

/// A sentence of `words` words, the same for the same seed.
pub(crate) fn random_prose(seed: usize, words: usize) -> String {
    const WORDS: &[&str] = &[
        "force", "energy", "momentum", "the", "of", "a", "field", "charge", "is", "and", "wave",
        "particle", "mass", "velocity", "in", "gravity", "with", "light", "to", "measured",
    ];
    let mut out = String::new();
    let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
    for i in 0..words {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let word = WORDS[(state >> 33) % WORDS.len()];
        if i > 0 {
            out.push(' ');
        }
        out.push_str(word);
    }
    out.push('.');
    out
}
