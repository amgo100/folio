//! PDF output (SPEC §11.1) through the whole pipeline: the documents of
//! the test corpus in `tests/corpus` are tagged PDF/UA-1, with the
//! structure of their content, their metadata and their bookmarks, and
//! compile to the same bytes every time.
//!
//! With `FOLIO_PDF_OUT` set to a directory, the test also writes each
//! document's PDF there, with the text a reader should extract from it, for
//! `tests/pdf/corpus.py` to check with veraPDF and `pdftotext`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use folio_core::project::PdfStandard;
use folio_core::text::TableRole;

use folio::{
    Abs, Diagnostic, Fragment, FragmentItem, Name, Page, Pages, Point, Severity, SourceRef, Target,
    Text, TextBlock, TextFlow, World,
};

/// An element instance: its source and instance number.
type Location = (SourceRef, u64);

/// The corpus directory.
fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus")
}

/// A world with a corpus project: its manifest and lockfile, every source
/// file, its fonts, and its other files, such as images, as data files.
fn project(dir: &Path) -> World {
    let manifest = fs::read_to_string(dir.join("folio.toml")).unwrap();
    // `tests/pdf/corpus.py --ua2` checks the whole corpus as PDF/UA-2.
    if std::env::var_os("FOLIO_PDF_UA2").is_some() {
        return project_with(dir, &as_ua_2(&manifest));
    }
    project_with(dir, &manifest)
}

/// A corpus project's manifest with its PDF outputs written for PDF/UA-2.
fn as_ua_2(manifest: &str) -> String {
    const OUTPUT: &str = "[output]\n";
    let standard = "pdf-standard = \"ua-2\"\n";
    if manifest.contains("pdf-standard") {
        manifest.to_string()
    } else if manifest.contains(OUTPUT) {
        manifest.replacen(OUTPUT, &format!("{OUTPUT}{standard}"), 1)
    } else {
        format!("{manifest}\n{OUTPUT}{standard}")
    }
}

/// [`project`] with another manifest than its own.
fn project_with(dir: &Path, manifest: &str) -> World {
    let lockfile = match fs::read_to_string(dir.join("folio.lock")) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => panic!("{}: cannot read folio.lock: {e}", dir.display()),
    };
    let mut world = World::builder()
        .build(manifest, lockfile.as_deref())
        .unwrap();
    world.load_fonts(dir, None).unwrap();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(next) = stack.pop() {
        for entry in fs::read_dir(&next).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let relative = path.strip_prefix(dir).unwrap().to_str().unwrap();
                let relative = relative.replace('\\', "/");
                match path.extension().and_then(|e| e.to_str()) {
                    Some("fol" | "fsty") => {
                        let text = fs::read_to_string(&path).unwrap();
                        world.set_source(&relative, &text).unwrap();
                    }
                    _ if relative == "folio.toml"
                        || relative == "folio.lock"
                        || relative.starts_with("fonts/")
                        || relative.starts_with("out/") => {}
                    _ => world.set_file(&relative, fs::read(&path).unwrap()).unwrap(),
                }
            }
        }
    }
    world
}

/// The corpus projects, by name, in order.
fn projects() -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = fs::read_dir(corpus())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.join("folio.toml").exists())
        .map(|p| (p.file_name().unwrap().to_str().unwrap().to_string(), p))
        .collect();
    out.sort();
    out
}

fn build(world: &World) -> (Vec<u8>, Vec<Diagnostic>) {
    build_variant(world, None)
}

fn build_variant(world: &World, variant: Option<&Name>) -> (Vec<u8>, Vec<Diagnostic>) {
    let compiled = folio::compile(world, Target::Pdf, variant).unwrap();
    let pdf = compiled.output.clone().expect("a PDF");
    (pdf.to_vec(), compiled.diagnostics.to_vec())
}

/// The variants a project builds as PDF: `None` for a project without
/// variants.
fn pdf_variants(world: &World) -> Vec<Option<Name>> {
    world
        .builds()
        .into_iter()
        .filter(|(_, target)| *target == Target::Pdf)
        .map(|(variant, _)| variant)
        .collect()
}

/// The text of a build as a reader should extract it: in order, one
/// paragraph or display formula per line, without the objects that layout
/// does not draw yet. A formula's text is the text of the glyphs drawn for
/// it, in the order they are drawn: each inline chunk at its object
/// character, a display's lines and their numbers as one line. Each
/// page's footnotes follow its body, where the page ends (SPEC §7.8): the
/// text drawn in their boxes, a line at a time, as the page shows them.
fn expected_text(world: &World, variant: Option<&Name>) -> String {
    marked_text(world, variant)
        .chars()
        .filter(|c| !matches!(*c, MATH_START | MATH_END))
        .collect()
}

/// What [`marked_text`] writes at an edge of an inline box (SPEC §7.2,
/// #1631): an empty formula's marks, so that `tests/pdf/corpus.py` takes
/// any white space there or none. A box's padding and border at its side
/// are a gap in the line, which `pdftotext` reads as a space by its width
/// where no space is written, as before a comma after a pill.
const BOX_EDGE: &str = "\u{FDD0}\u{FDD1}";

/// Whether an inline box of a paragraph starts or ends at byte `at` of
/// its text.
fn box_edge(paragraph: &folio_core::text::TextParagraph, at: usize) -> bool {
    paragraph
        .boxes
        .iter()
        .any(|b| !b.range.is_empty() && (b.range.start == at || b.range.end == at))
}

/// Where the text of a drawn formula starts in [`marked_text`].
const MATH_START: char = '\u{FDD0}';
/// Where the text of a drawn formula ends in [`marked_text`].
const MATH_END: char = '\u{FDD1}';

/// The [`expected_text`] of a build, with the text of each formula drawn,
/// quantities among them, between [`MATH_START`] and [`MATH_END`],
/// noncharacters that no text holds:
/// `tests/pdf/corpus.py` compares that text, and the spaces around it,
/// without white space, since math layout spaces atoms by gaps, which
/// `pdftotext` reads as spaces or not by their width (#387).
fn marked_text(world: &World, variant: Option<&Name>) -> String {
    let text = folio::text(world, Target::Pdf, variant).unwrap().unwrap();
    let pages = folio::pages(world, Target::Pdf, variant).unwrap().unwrap();
    // Formulas, and drawings, whose labels are placed rather than spaced,
    // so that their text compares without white space (SPEC §9.3).
    let maths: HashSet<Location> = text
        .maths
        .iter()
        .map(|m| (m.location.source, m.location.instance))
        .chain(
            text.paragraphs
                .iter()
                .flat_map(|p| p.objects.iter())
                .filter(|o| o.drawing.is_some())
                .map(|o| (o.location.source, o.location.instance)),
        )
        .collect();
    // The lists that hold formulas: an entry of an outline is located as the
    // outline, so a formula in it shares its location with the list's box.
    let lists: HashSet<Location> = text
        .paragraphs
        .iter()
        .filter(|p| p.objects.iter().any(|o| o.location == p.location))
        .map(|p| (p.location.source, p.location.instance))
        .collect();
    let mut notes: HashSet<Location> = text
        .notes
        .iter()
        .map(|n| (n.location.source, n.location.instance))
        .collect();
    // A block in the margin is drawn beside the page's body too (SPEC §7.6,
    // #966).
    let mut beside = HashSet::new();
    margin_blocks(&text.root, &mut beside);
    notes.extend(&beside);
    // The cells of tables, each on a line of its own in the text a reader
    // copies, though those of a row share a baseline.
    let mut cells = HashSet::new();
    table_cells(&text.root, &mut cells);
    for note in text.notes.iter() {
        table_cells(note, &mut cells);
    }
    // The text of each box of a formula, by the formula, in drawing order;
    // the page each formula starts on; and the text of each page's notes.
    let mut drawn: HashMap<Location, Vec<String>> = HashMap::new();
    let mut first_page: HashMap<Location, usize> = HashMap::new();
    let mut on_page = Vec::new();
    for (i, page) in pages.pages.iter().enumerate() {
        collect_maths(&page.fragment, &maths, &lists, &mut drawn, &mut |at| {
            first_page.entry(at).or_insert(i);
        });
        let mut page_notes = Vec::new();
        collect_notes(
            &page.fragment,
            &notes,
            [&maths, &cells],
            Point::zero(),
            &mut page_notes,
        );
        // From the top of the footnote area down.
        page_notes.sort_by(|a, b| a.0.total_cmp(&b.0));
        on_page.push(
            page_notes
                .into_iter()
                .map(|(_, text)| text)
                .collect::<String>(),
        );
    }
    // The copies a page sets again at its top, such as a table's header
    // rows: artifacts, which a reader still copies (SPEC §7.4).
    let copies: Vec<String> = pages
        .pages
        .iter()
        .map(|page| {
            let mut out = String::new();
            for (_, item) in page.fragment.items.iter() {
                if let FragmentItem::Group(group) = item
                    && !group.artifact
                {
                    collect_copies(group, &maths, &mut out);
                }
            }
            out
        })
        .collect();
    // A page's furniture, its header, footer and the text of a blank page:
    // artifacts drawn after the body's text, which a reader copies before
    // the page's notes (SPEC §7.1).
    let furniture: Vec<String> = pages
        .pages
        .iter()
        .map(|page| {
            let mut out = String::new();
            for (_, item) in page.fragment.items.iter() {
                if let FragmentItem::Group(group) = item
                    && group.artifact
                {
                    // The header, the footer and a blank page's text,
                    // each a line of its own.
                    for (_, part) in group.items.iter() {
                        if let FragmentItem::Group(part) = part {
                            marked_runs(part, &maths, &mut out);
                            out.push('\n');
                        }
                    }
                    // The marker of a margin note moved on, `→ p. 4`, its
                    // text set directly in the group (SPEC §7.6).
                    if group
                        .items
                        .iter()
                        .any(|(_, item)| matches!(item, FragmentItem::Text(_)))
                    {
                        marked_runs(group, &maths, &mut out);
                        out.push('\n');
                    }
                }
            }
            out
        })
        .collect();
    let turns = page_turns(&text, &pages, &notes, &maths);
    // The floats placed at the top or foot of a page, or on a page of
    // floats, out of the flow (SPEC §7.5): boxes of the body beside the
    // document's, read before its text on the page or after it. Their text
    // is written there, not where they are anchored.
    let mut floats = HashSet::new();
    float_blocks(&text.root, &mut floats);
    let root = (text.root.location.source, text.root.location.instance);
    let mut moved = HashSet::new();
    let mut tops = Vec::new();
    let mut bottoms = Vec::new();
    for page in pages.pages.iter() {
        let (mut top, mut bottom) = (String::new(), String::new());
        for (pos, item) in page.fragment.items.iter() {
            let FragmentItem::Group(body) = item else {
                continue;
            };
            if body.artifact {
                continue;
            }
            let mut after = false;
            for (inner, item) in body.items.iter() {
                let FragmentItem::Group(group) = item else {
                    continue;
                };
                let location = (group.location().source, group.location().instance);
                if location == root {
                    after = true;
                } else if floats.contains(&location) {
                    moved.insert(location);
                    let at = Point::new(pos.x + inner.x, pos.y + inner.y);
                    let mut found = Vec::new();
                    positioned(group, [&maths, &cells], at, &mut found);
                    let out = if after { &mut bottom } else { &mut top };
                    let mut y = None;
                    for (line, run) in found {
                        if y.is_some() && y != Some(line) {
                            out.push('\n');
                        }
                        y = Some(line);
                        out.push_str(&run);
                    }
                    out.push('\n');
                }
            }
        }
        tops.push(top);
        bottoms.push(bottom);
    }
    // The floats a layout container places in its regions, such as a
    // column float at the top of its column (SPEC §3.3, #1127), are read
    // where they are drawn: before the first line drawn after them on
    // their page, or at the page's end.
    let mut float_map = HashMap::new();
    float_block_map(&text.root, &mut float_map);
    // So are the figures that stand beside a paragraph, drawn before it
    // even where they are written in it (SPEC §7.7, D-1778-1).
    let styled = folio::styles(world, Target::Pdf, variant).unwrap().unwrap();
    let props = &styled.properties;
    let wraps: HashSet<Location> = float_map
        .iter()
        .filter(|(_, block)| {
            matches!(block.style.value(props, props.builtin("placement")),
                Some(folio_component::Value::Keyword(k)) if k.as_str() == "wrap")
        })
        .map(|(location, _)| *location)
        .collect();
    let mut placed = ContainerFloats::default();
    for (i, page) in pages.pages.iter().enumerate() {
        let sets = (&floats, &wraps, &moved, &notes, &maths);
        container_floats(&text, page, i, sets, &mut placed);
    }
    // The notes of a float placed out of the flow are drawn in the body,
    // after its text and before its furniture (D-80-4), and so are blocks
    // in the margin: the writer keeps only notes for the page's end.
    let mut floated = beside;
    moved_notes(&text, &text.root, &moved, false, &mut floated);
    for (i, page) in pages.pages.iter().enumerate() {
        let mut found = Vec::new();
        collect_notes(
            &page.fragment,
            &floated,
            [&maths, &cells],
            Point::zero(),
            &mut found,
        );
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, note) in found {
            on_page[i] = on_page[i].replacen(&note, "", 1);
            bottoms[i].push_str(&note);
        }
    }
    let mut w = Expected {
        text: &text,
        drawn: &drawn,
        first_page: &first_page,
        turns: &turns,
        notes: &on_page,
        copies: &copies,
        furniture: &furniture,
        moved: &moved,
        tops: &tops,
        bottoms: &bottoms,
        placed: &placed,
        float_blocks: &float_map,
        written: HashSet::new(),
        page: 0,
        out: String::new(),
    };
    if let Some(top) = tops.first() {
        w.out.push_str(top);
    }
    w.block(&text.root);
    // A placed float whose line is written by no paragraph found here (a
    // grid cell's) is still written, last, rather than lost.
    let mut left: Vec<Location> = placed
        .floats
        .iter()
        .filter(|l| !w.written.contains(*l))
        .copied()
        .collect();
    left.sort();
    for location in left {
        w.placed_float(&location);
    }
    w.reach(on_page.len());
    w.out
}

/// The notes anchored in the floats of `block` that are placed out of the
/// flow, `inside` one or not.
fn moved_notes(
    text: &Text,
    block: &TextBlock,
    moved: &HashSet<Location>,
    inside: bool,
    out: &mut HashSet<Location>,
) {
    let inside = inside || moved.contains(&(block.location.source, block.location.instance));
    for child in block.children.iter() {
        match child {
            TextFlow::Block(child) => moved_notes(text, child, moved, inside, out),
            TextFlow::Paragraph(i) if inside => {
                for anchor in text.paragraphs[*i].notes.iter() {
                    if let Some(note) = text.notes.get(anchor.note) {
                        out.insert((note.location.source, note.location.instance));
                    }
                }
            }
            TextFlow::Paragraph(_) => {}
        }
    }
}

/// The floats that layout containers place in their regions, read where
/// they are drawn (#1127).
#[derive(Default)]
struct ContainerFloats {
    /// The floats, by location.
    floats: HashSet<Location>,
    /// Those drawn before a line, by the paragraph and the byte its line
    /// starts at in the paragraph's text.
    before: HashMap<(usize, usize), Vec<Location>>,
    /// How far into each paragraph's text the lines drawn so far reach.
    cursors: HashMap<usize, usize>,
    /// Those drawn after a page's last line, by the page.
    tails: HashMap<usize, Vec<Location>>,
}

/// What a page draws, in order, for [`container_floats`]: a line of text
/// or a float drawn inside a block of the body.
enum Drawn {
    /// A line, with the text of its first run.
    Line(String),
    /// A line of a float's own.
    FloatLine,
    Float(Location),
}

/// The floats, those of them that text wraps around, those placed out of
/// the flow, the notes and the formulas, by location.
type Sets<'a> = (
    &'a HashSet<Location>,
    &'a HashSet<Location>,
    &'a HashSet<Location>,
    &'a HashSet<Location>,
    &'a HashSet<Location>,
);

/// Adds to `out` the floats page `index` draws inside the blocks of its
/// body, such as a container's columns or beside a paragraph, rather than
/// at its top or foot, each keyed by the first line of the body drawn after it: a run of text
/// at a new baseline starts a line, found in the text of the paragraphs of
/// the page's lines (`Page::lines`, in drawing order). A container breaks
/// its lines at its regions' widths, so a line is known by where its text
/// starts, not by its number.
fn container_floats(
    text: &Text,
    page: &Page,
    index: usize,
    sets: Sets<'_>,
    out: &mut ContainerFloats,
) {
    fn walk(
        fragment: &Fragment,
        at: Point,
        depth: usize,
        region: bool,
        sets: Sets<'_>,
        last: &mut Option<Abs>,
        drawn: &mut Vec<Drawn>,
    ) {
        let (floats, wraps, moved, notes, maths) = sets;
        for (pos, item) in fragment.items.iter() {
            let p = Point::new(at.x + pos.x, at.y + pos.y);
            match item {
                FragmentItem::Group(group) => {
                    let location = (group.location().source, group.location().instance);
                    if group.artifact || notes.contains(&location) || maths.contains(&location) {
                        continue;
                    }
                    // A float in a region a container filled: a part the
                    // core laid out for it, a box of no source.
                    // Or one beside its paragraph.
                    if (region && floats.contains(&location) || wraps.contains(&location))
                        && !moved.contains(&location)
                    {
                        drawn.push(Drawn::Float(location));
                        // Its own lines, which the page's lines hold too.
                        let mut inner = Vec::new();
                        let mut own = None;
                        walk(group, p, depth + 1, region, sets, &mut own, &mut inner);
                        drawn.extend(inner.into_iter().map(|d| match d {
                            Drawn::Line(_) | Drawn::FloatLine => Drawn::FloatLine,
                            float => float,
                        }));
                        *last = None;
                        continue;
                    }
                    let region = region || (depth >= 2 && group.source == SourceRef::DETACHED);
                    walk(group, p, depth + 1, region, sets, last, drawn);
                }
                FragmentItem::Text(run) => {
                    let new = last.is_none_or(|y| (y - p.y).to_pt().abs() > run.size.to_pt() * 0.5);
                    if new {
                        drawn.push(Drawn::Line(run.text.to_string()));
                    }
                    *last = Some(p.y);
                }
                _ => {}
            }
        }
    }
    let mut drawn = Vec::new();
    let mut last = None;
    for (pos, item) in page.fragment.items.iter() {
        if let FragmentItem::Group(body) = item
            && !body.artifact
        {
            walk(body, *pos, 1, false, sets, &mut last, &mut drawn);
        }
    }
    if !drawn.iter().any(|d| matches!(d, Drawn::Float(_))) {
        return;
    }
    // The lines drawn, found in order in the text of the page's lines'
    // paragraphs, each from where the paragraph's last line found ends;
    // text that is in none of them, such as a margin note's, is passed
    // over. Each float is keyed by the first line of the body drawn after
    // it, at the byte that line starts at in its paragraph.
    let paragraphs: Vec<usize> = {
        let mut out: Vec<usize> = page.lines.iter().map(|l| l.paragraph).collect();
        out.dedup();
        out
    };
    let mut current = 0;
    let mut pending: Vec<Location> = Vec::new();
    for item in drawn {
        match item {
            // A float's parts carry its location: it is read once.
            Drawn::Float(location) => {
                if !out.floats.contains(&location) && !pending.contains(&location) {
                    pending.push(location);
                }
            }
            Drawn::FloatLine => {}
            Drawn::Line(run) => {
                let run: String = run.trim().chars().take(12).collect();
                if run.is_empty() {
                    continue;
                }
                // In the current paragraph or a later one of the page's.
                let found = (current..paragraphs.len()).find_map(|k| {
                    let p = paragraphs[k];
                    let from = out.cursors.get(&p).copied().unwrap_or(0);
                    let full = text.paragraphs[p].shaped.text();
                    let at = full.get(from..)?.find(&run)? + from;
                    Some((k, p, at))
                });
                let Some((k, p, at)) = found else { continue };
                current = k;
                out.cursors.insert(p, at + run.len());
                for location in pending.drain(..) {
                    out.floats.insert(location);
                    out.before.entry((p, at)).or_default().push(location);
                }
            }
        }
    }
    for location in pending {
        out.floats.insert(location);
        out.tails.entry(index).or_default().push(location);
    }
}

/// The blocks of floats in `block`, by their locations.
fn float_block_map<'a>(block: &'a TextBlock, out: &mut HashMap<Location, &'a TextBlock>) {
    if block.float {
        out.insert((block.location.source, block.location.instance), block);
    }
    for child in block.children.iter() {
        if let TextFlow::Block(child) = child {
            float_block_map(child, out);
        }
    }
}

/// The blocks in `block` that stand in the margin beside its flow, by
/// location.
fn margin_blocks(block: &TextBlock, out: &mut HashSet<Location>) {
    if block.margin {
        out.insert((block.location.source, block.location.instance));
    }
    for child in block.children.iter() {
        if let TextFlow::Block(child) = child {
            margin_blocks(child, out);
        }
    }
}

/// The cells of the tables in `block`, by location.
fn table_cells(block: &TextBlock, out: &mut HashSet<Location>) {
    if matches!(block.table, Some(TableRole::Cell(_))) {
        out.insert((block.location.source, block.location.instance));
    }
    for child in block.children.iter() {
        if let TextFlow::Block(child) = child {
            table_cells(child, out);
        }
    }
}

/// The blocks of floats in `block`, by location.
fn float_blocks(block: &TextBlock, out: &mut HashSet<Location>) {
    if block.float {
        out.insert((block.location.source, block.location.instance));
    }
    for child in block.children.iter() {
        if let TextFlow::Block(child) = child {
            float_blocks(child, out);
        }
    }
}

/// Writes a document's PDF and the text a reader should extract from it,
/// its formulas marked ([`marked_text`]), to `out` for
/// `tests/pdf/corpus.py`.
fn write_out(out: &Path, name: &str, pdf: &[u8], world: &World, variant: Option<&Name>) {
    fs::create_dir_all(out).unwrap();
    fs::write(out.join(format!("{name}.pdf")), pdf).unwrap();
    fs::write(out.join(format!("{name}.txt")), marked_text(world, variant)).unwrap();
}

/// Where each paragraph of a build goes on to a page: the bytes of its
/// text its part on each page starts at, with the page, in order. They
/// come from what the pages draw, not from `folio::lines`, which breaks
/// every paragraph at the default master's width: a page of another master,
/// a column or a block beside a float breaks it elsewhere (#1995).
///
/// Each page draws a paragraph's glyphs and objects in boxes at the
/// paragraph's location, so its part there is as long as they are many.
/// A build whose count is not its text's fails the test, rather than put a
/// page's notes in the wrong place. Hyphens do not count, as a break
/// inserts some, nor does what may not be drawn, such as spaces. Paragraphs
/// that share a location, as the entries of an outline do, are counted as
/// one text. The boxes of `notes`, whose text is read from what is drawn as
/// a whole, are passed over, and so are displays, the formulas of `maths`
/// that stand outside a paragraph.
fn page_turns(
    text: &Text,
    pages: &Pages,
    notes: &HashSet<Location>,
    maths: &HashSet<Location>,
) -> Vec<Vec<(usize, usize)>> {
    /// What a page draws of the paragraphs at a location: how many
    /// characters and objects, and whether it starts with a hyphen.
    #[derive(Default)]
    struct Part {
        count: usize,
        hyphen: bool,
    }
    fn counts(c: char) -> bool {
        !c.is_whitespace()
            && !c.is_control()
            && !matches!(c, '-' | '\u{AD}' | '\u{FFFC}' | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
    }
    fn walk(
        fragment: &Fragment,
        at: Option<Location>,
        sets: [&HashSet<Location>; 3],
        objects: &HashMap<Location, HashSet<Location>>,
        out: &mut HashMap<Location, Part>,
        shown: &mut HashSet<(Location, Location)>,
    ) {
        let [paragraphs, notes, maths] = sets;
        for (_, item) in fragment.items.iter() {
            match item {
                FragmentItem::Group(group) if group.artifact => {}
                FragmentItem::Group(group) => {
                    let location = (group.location().source, group.location().instance);
                    if notes.contains(&location) {
                        continue;
                    }
                    if let Some(at) = at
                        && objects.get(&at).is_some_and(|o| o.contains(&location))
                    {
                        out.entry(at).or_default().count += 1;
                        shown.insert((at, location));
                        continue;
                    }
                    let at = if paragraphs.contains(&location) {
                        Some(location)
                    } else if maths.contains(&location) {
                        // A display, a block of its own.
                        None
                    } else {
                        at
                    };
                    walk(group, at, sets, objects, out, shown);
                }
                FragmentItem::Text(run) => {
                    let Some(at) = at else { continue };
                    let part = out.entry(at).or_default();
                    if part.count == 0 && run.text.starts_with('-') {
                        part.hyphen = true;
                    }
                    part.count += run.text.chars().filter(|&c| counts(c)).count();
                }
                _ => {}
            }
        }
    }
    let mut paragraphs: HashMap<Location, Vec<usize>> = HashMap::new();
    let mut objects: HashMap<Location, HashSet<Location>> = HashMap::new();
    for (i, p) in text.paragraphs.iter().enumerate() {
        let at = (p.location.source, p.location.instance);
        paragraphs.entry(at).or_default().push(i);
        objects.entry(at).or_default().extend(
            p.objects
                .iter()
                .map(|o| (o.location.source, o.location.instance)),
        );
    }
    let locations: HashSet<Location> = paragraphs.keys().copied().collect();
    let mut shown = HashSet::new();
    let parts: Vec<HashMap<Location, Part>> = pages
        .pages
        .iter()
        .map(|page| {
            let mut out = HashMap::new();
            walk(
                &page.fragment,
                None,
                [&locations, notes, maths],
                &objects,
                &mut out,
                &mut shown,
            );
            out
        })
        .collect();
    let mut turns = vec![Vec::new(); text.paragraphs.len()];
    for (at, indices) in &paragraphs {
        let mut on = parts
            .iter()
            .enumerate()
            .filter_map(|(i, page)| page.get(at).map(|part| (i, part)))
            .filter(|(_, part)| part.count > 0)
            .peekable();
        let Some((mut page, part)) = on.next() else {
            continue;
        };
        // All on one page, whether or not each is drawn: an answer that the
        // variant hides is not.
        if on.peek().is_none() {
            for &index in indices {
                turns[index].push((0, page));
            }
            continue;
        }
        let mut left = part.count;
        for &index in indices {
            let paragraph = &text.paragraphs[index];
            let mut objects = paragraph.objects.iter();
            turns[index].push((0, page));
            let mut first = true;
            // Where the next page's part starts, once this one's is full:
            // past the spaces and the hyphen that end it.
            for (byte, c) in paragraph.shaped.text().char_indices() {
                let counted = match c {
                    '\u{FFFC}' => objects.next().is_some_and(|o| {
                        shown.contains(&(*at, (o.location.source, o.location.instance)))
                    }),
                    c => counts(c),
                };
                let starts = counted
                    || c == '-' && on.peek().is_some_and(|(_, next)| left == 0 && next.hyphen);
                if starts && left == 0 {
                    let (next, part) = on.next().unwrap_or_else(|| {
                        panic!(
                            "the pages draw less than the text from byte {byte} of {:?}",
                            paragraph.shaped.text()
                        )
                    });
                    (page, left) = (next, part.count);
                    // A paragraph that starts the page's part is on no
                    // page before it.
                    if turns[index].len() == 1 && first {
                        turns[index].clear();
                    }
                    turns[index].push((if first { 0 } else { byte }, page));
                }
                left -= usize::from(counted);
                first &= !counted;
            }
        }
        assert!(
            left == 0 && on.next().is_none(),
            "the pages draw more than the text of {:?}",
            text.paragraphs[indices[0]].shaped.text()
        );
    }
    turns
}

/// A soft hyphen where a paragraph's text goes on at byte `at` inside a
/// word, after a line that ends in a hyphen the break inserted: a reader
/// joins the word's parts across what the page sets in between, its notes
/// (#387).
fn hyphen_at(text: &str, at: usize) -> &'static str {
    let before = text[..at].chars().next_back();
    let after = text[at..].chars().next();
    if [before, after]
        .iter()
        .all(|c| c.is_some_and(char::is_alphanumeric))
    {
        "\u{AD}"
    } else {
        ""
    }
}

/// The text of the boxes of formulas in `fragment`, by formula, calling
/// `seen` with each. The box of one of `lists` that holds a box of the same
/// location is the list's, not a formula's.
fn collect_maths(
    fragment: &Fragment,
    maths: &HashSet<Location>,
    lists: &HashSet<Location>,
    drawn: &mut HashMap<Location, Vec<String>>,
    seen: &mut dyn FnMut(Location),
) {
    for (_, item) in fragment.items.iter() {
        if let FragmentItem::Group(group) = item {
            let location = (group.location().source, group.location().instance);
            let list = lists.contains(&location) && holds(group, location);
            if maths.contains(&location) && !list {
                let mut text = String::from(MATH_START);
                runs(group, &mut text);
                text.push(MATH_END);
                drawn.entry(location).or_default().push(text);
                seen(location);
            } else {
                collect_maths(group, maths, lists, drawn, seen);
            }
        }
    }
}

/// Whether a box inside `fragment` has `location`.
fn holds(fragment: &Fragment, location: Location) -> bool {
    fragment.items.iter().any(|(_, item)| match item {
        FragmentItem::Group(group) => {
            (group.location().source, group.location().instance) == location
                || holds(group, location)
        }
        _ => false,
    })
}

/// The text of the boxes of notes in `fragment`, at `at`, each line of it
/// on a line of its own, with the top of the box.
fn collect_notes(
    fragment: &Fragment,
    notes: &HashSet<Location>,
    sets: [&HashSet<Location>; 2],
    at: Point,
    out: &mut Vec<(f64, String)>,
) {
    for (pos, item) in fragment.items.iter() {
        if let FragmentItem::Group(group) = item {
            let pos = Point::new(at.x + pos.x, at.y + pos.y);
            let location = (group.location().source, group.location().instance);
            if notes.contains(&location) {
                let mut found = Vec::new();
                positioned(group, sets, pos, &mut found);
                let mut text = String::new();
                let mut y = None;
                let mut last = String::new();
                for (line, run) in found {
                    if y != Some(line) {
                        // Narrow notes, such as margin notes, break words
                        // (SPEC §7.6), and a reader joins their lines: a
                        // word broken by the line breaker goes on without
                        // the hyphen it drew, a run of its own; a line that
                        // ends in a hyphen of the text, after a letter,
                        // goes on in the next without a space.
                        let mut end = text.chars().rev();
                        let joined = end.next() == Some('-')
                            && end.next().is_some_and(char::is_alphanumeric);
                        if last == "-" && text.ends_with('-') {
                            text.pop();
                        } else if !joined {
                            text.push('\n');
                        }
                        y = Some(line);
                    }
                    text.push_str(&run);
                    last = run;
                }
                text.push('\n');
                out.push((pos.y.to_pt(), text));
            } else {
                collect_notes(group, notes, sets, pos, out);
            }
        }
    }
}

/// The glyph runs in `fragment`, at `at`, in drawing order, each with the
/// line it is on: its baseline in buckets of 4pt, a run within one bucket
/// of the run before it on that run's line, so that a raised marker is on
/// the line of the text after it. A formula's runs are one, on the line of
/// its first, between [`MATH_START`] and [`MATH_END`]. Of `sets`, the formulas
/// and the cells of tables, a cell starts a line, and so does what comes
/// after it.
fn positioned(
    fragment: &Fragment,
    sets: [&HashSet<Location>; 2],
    at: Point,
    out: &mut Vec<(i64, String)>,
) {
    /// The line of no run, between a cell's runs and their neighbours.
    const APART: i64 = i64::MIN / 2;
    let [maths, cells] = sets;
    for (pos, item) in fragment.items.iter() {
        let pos = Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            FragmentItem::Text(run) => {
                let y = (pos.y.to_pt() / 4.0).round() as i64;
                let y = out
                    .last()
                    .map_or(y, |(last, _)| if (last - y).abs() <= 1 { *last } else { y });
                out.push((y, run.text.to_string()));
            }
            FragmentItem::Group(group)
                if maths.contains(&(group.location().source, group.location().instance)) =>
            {
                let mut inner = out.last().cloned().into_iter().collect::<Vec<_>>();
                positioned(group, sets, pos, &mut inner);
                let skip = usize::from(!out.is_empty());
                if let Some(&(y, _)) = inner.get(skip) {
                    let mut text = String::from(MATH_START);
                    for (_, run) in &inner[skip..] {
                        text.push_str(run);
                    }
                    text.push(MATH_END);
                    out.push((y, text));
                }
            }
            FragmentItem::Group(group) => {
                let cell = cells.contains(&(group.location().source, group.location().instance));
                if cell {
                    out.push((APART, String::new()));
                }
                positioned(group, sets, pos, out);
                if cell {
                    out.push((APART, String::new()));
                }
            }
            _ => {}
        }
    }
}

/// The text of the boxes in `fragment` that are copies
/// ([`Fragment::artifact`]), each on a line of its own, in drawing order,
/// their formulas marked.
fn collect_copies(fragment: &Fragment, maths: &HashSet<Location>, out: &mut String) {
    for (_, item) in fragment.items.iter() {
        if let FragmentItem::Group(group) = item {
            if group.artifact {
                marked_runs(group, maths, out);
                out.push('\n');
            } else {
                collect_copies(group, maths, out);
            }
        }
    }
}

/// The text of the glyph runs in `fragment`, in drawing order, that of
/// each formula between [`MATH_START`] and [`MATH_END`].
fn marked_runs(fragment: &Fragment, maths: &HashSet<Location>, out: &mut String) {
    for (_, item) in fragment.items.iter() {
        match item {
            FragmentItem::Text(run) => out.push_str(&run.text),
            FragmentItem::Group(group)
                if maths.contains(&(group.location().source, group.location().instance)) =>
            {
                out.push(MATH_START);
                runs(group, out);
                out.push(MATH_END);
            }
            FragmentItem::Group(group) => marked_runs(group, maths, out),
            _ => {}
        }
    }
}

/// The text of the glyph runs in `fragment`, in drawing order.
fn runs(fragment: &Fragment, out: &mut String) {
    for (_, item) in fragment.items.iter() {
        match item {
            FragmentItem::Text(run) => out.push_str(&run.text),
            FragmentItem::Group(group) => runs(group, out),
            _ => {}
        }
    }
}

/// The expected text being written, and the page it has reached.
struct Expected<'a> {
    text: &'a Text,
    drawn: &'a HashMap<Location, Vec<String>>,
    first_page: &'a HashMap<Location, usize>,
    /// Where each paragraph goes on to a page ([`page_turns`]).
    turns: &'a [Vec<(usize, usize)>],
    notes: &'a [String],
    copies: &'a [String],
    /// The furniture of each page, which comes before its notes.
    furniture: &'a [String],
    /// The floats placed out of the flow, and the text of those at the
    /// top of each page, which comes before its text, and at its foot,
    /// which comes after it (SPEC §7.5).
    moved: &'a HashSet<Location>,
    tops: &'a [String],
    bottoms: &'a [String],
    /// The floats layout containers place in their regions, read where
    /// they are drawn, and the blocks of floats by location.
    placed: &'a ContainerFloats,
    float_blocks: &'a HashMap<Location, &'a TextBlock>,
    /// The placed floats written so far.
    written: HashSet<Location>,
    page: usize,
    out: String,
}

impl Expected<'_> {
    /// Writes the furniture and notes of the pages before `page`, which
    /// the text has reached, each followed by the copies the next page
    /// starts with.
    fn reach(&mut self, page: usize) {
        while self.page < page {
            // The floats a container draws after a page's last line.
            if let Some(tail) = self.placed.tails.get(&self.page) {
                for location in tail.clone() {
                    self.placed_float(&location);
                }
            }
            // The floats at the foot of the body come after its text. The
            // writer draws the furniture, artifacts, before the notes it
            // tags where their anchors are.
            self.out.push_str(&self.bottoms[self.page]);
            self.out.push_str(&self.furniture[self.page]);
            self.out.push_str(&self.notes[self.page]);
            self.page += 1;
            // The floats at the top of the next page come before its text.
            if let Some(top) = self.tops.get(self.page) {
                self.out.push_str(top);
            }
            if let Some(copies) = self.copies.get(self.page) {
                self.out.push_str(copies);
            }
        }
    }

    fn block(&mut self, block: &TextBlock) {
        let location = (block.location.source, block.location.instance);
        // A block in the margin is read after its page's body.
        if block.margin {
            return;
        }
        // A float placed out of the flow is read where it is placed.
        if block.float && (self.moved.contains(&location) || self.placed.floats.contains(&location))
        {
            return;
        }
        self.block_content(block);
    }

    /// Writes a float a layout container draws in its regions, where it is
    /// drawn.
    fn placed_float(&mut self, location: &Location) {
        if !self.written.insert(*location) {
            return;
        }
        if let Some(block) = self.float_blocks.get(location).copied() {
            self.block_content(block);
        }
    }

    /// Writes a block's content.
    fn block_content(&mut self, block: &TextBlock) {
        let text = self.text;
        let location = (block.location.source, block.location.instance);
        if let Some(boxes) = self.drawn.get(&location)
            && text
                .maths
                .iter()
                .any(|m| m.display && m.location == block.location)
        {
            if let Some(&page) = self.first_page.get(&location) {
                self.reach(page);
            }
            self.out.push_str(&boxes.concat());
            self.out.push('\n');
            return;
        }
        // A grid's cells, a render template's grid's among them, are read
        // page by page, as a row broken across pages is drawn: an exam
        // part's marks before the rest of its body (SPEC §7.4, §11.1;
        // #610). The structure tree keeps them in cell order.
        if matches!(block.table, Some(TableRole::Grid { .. })) {
            self.grid(block);
            return;
        }
        for child in block.children.iter() {
            match child {
                TextFlow::Block(child) => self.block(child),
                TextFlow::Paragraph(index) => self.paragraph(*index),
            }
        }
    }

    /// Writes a grid's cells page by page, each page's in the order of the
    /// cells.
    fn grid(&mut self, block: &TextBlock) {
        let mut parts = Vec::new();
        self.grid_parts(block, &mut parts);
        for (page, text) in parts {
            self.reach(page);
            self.out.push_str(&text);
        }
    }

    /// The text of a grid's cells, each part with the page it is on, page
    /// by page and each page's in the order of the cells; a grid in a cell
    /// in the same way.
    fn grid_parts(&self, block: &TextBlock, out: &mut Vec<(usize, String)>) {
        let mut parts: Vec<(usize, usize, String)> = Vec::new();
        for (c, child) in block.children.iter().enumerate() {
            let mut cell = Vec::new();
            match child {
                TextFlow::Block(b) => self.cell_parts(b, &mut cell),
                TextFlow::Paragraph(i) => self.paragraph_parts(*i, &mut cell),
            }
            parts.extend(cell.into_iter().map(|(page, text)| (page, c, text)));
        }
        // A stable sort, so a cell's parts on one page keep their order.
        parts.sort_by_key(|(page, c, _)| (*page, *c));
        out.extend(parts.into_iter().map(|(page, _, text)| (page, text)));
    }

    /// The text of a cell's block, each part with the page it is on.
    fn cell_parts(&self, block: &TextBlock, out: &mut Vec<(usize, String)>) {
        let location = (block.location.source, block.location.instance);
        if let Some(boxes) = self.drawn.get(&location)
            && self
                .text
                .maths
                .iter()
                .any(|m| m.display && m.location == block.location)
        {
            let page = self.first_page.get(&location).copied().unwrap_or(self.page);
            out.push((page, format!("{}\n", boxes.concat())));
            return;
        }
        if matches!(block.table, Some(TableRole::Grid { .. })) {
            self.grid_parts(block, out);
            return;
        }
        for child in block.children.iter() {
            match child {
                TextFlow::Block(child) => self.cell_parts(child, out),
                TextFlow::Paragraph(index) => self.paragraph_parts(*index, out),
            }
        }
    }

    /// The text of a paragraph, each part with the page its lines are on.
    fn paragraph_parts(&self, index: usize, out: &mut Vec<(usize, String)>) {
        let text = self.text;
        let paragraph = &text.paragraphs[index];
        let turns = &self.turns[index];
        let mut page = turns.first().map_or(self.page, |&(_, page)| page);
        let mut line = String::new();
        let mut objects = paragraph.objects.iter();
        for (at, c) in paragraph.shaped.text().char_indices() {
            if let Some(&(_, next)) = turns.iter().find(|(turn, _)| *turn == at)
                && next > page
            {
                line.push_str(hyphen_at(paragraph.shaped.text(), at));
                out.push((page, format!("{}\n", line.trim())));
                line.clear();
                page = next;
            }
            if box_edge(paragraph, at) {
                line.push_str(BOX_EDGE);
            }
            match c {
                '\u{FFFC}' => {
                    let chunk = objects
                        .next()
                        .and_then(|o| {
                            // A drawing is one box, as one chunk.
                            let chunk = match o.math {
                                Some(m) => m.chunk,
                                None => o.drawing.as_ref().map(|_| 0)?,
                            };
                            Some(((o.location.source, o.location.instance), chunk))
                        })
                        .and_then(|(at, chunk)| self.drawn.get(&at)?.get(chunk));
                    if let Some(chunk) = chunk {
                        line.push_str(chunk);
                    }
                }
                '\u{2028}' => line.push(' '),
                c => line.push(c),
            }
        }
        out.push((page, format!("{}\n", line.trim())));
    }

    fn paragraph(&mut self, index: usize) {
        let text = self.text;
        let paragraph = &text.paragraphs[index];
        let mut line = String::new();
        let mut objects = paragraph.objects.iter();
        for (at, c) in paragraph.shaped.text().char_indices() {
            // A page that goes on here ends the one before it.
            if let Some(&(_, page)) = self.turns[index].iter().find(|(turn, _)| *turn == at)
                && page > self.page
            {
                line.push_str(hyphen_at(paragraph.shaped.text(), at));
                self.out.push_str(line.trim());
                self.out.push('\n');
                line.clear();
                self.reach(page);
            }
            // A float a container draws before this line.
            if let Some(floats) = self.placed.before.get(&(index, at)) {
                if !line.trim().is_empty() {
                    line.push_str(hyphen_at(paragraph.shaped.text(), at));
                    self.out.push_str(line.trim());
                    self.out.push('\n');
                    line.clear();
                }
                for location in floats.clone() {
                    self.placed_float(&location);
                }
            }
            if box_edge(paragraph, at) {
                line.push_str(BOX_EDGE);
            }
            match c {
                '\u{FFFC}' => {
                    let chunk = objects
                        .next()
                        .and_then(|o| {
                            // A drawing is one box, as one chunk.
                            let chunk = match o.math {
                                Some(m) => m.chunk,
                                None => o.drawing.as_ref().map(|_| 0)?,
                            };
                            Some(((o.location.source, o.location.instance), chunk))
                        })
                        .and_then(|(at, chunk)| self.drawn.get(&at)?.get(chunk));
                    if let Some(chunk) = chunk {
                        line.push_str(chunk);
                    }
                }
                '\u{2028}' => line.push(' '),
                c => line.push(c),
            }
        }
        self.out.push_str(line.trim());
        self.out.push('\n');
    }
}

/// Every corpus document, in each variant it builds as PDF, is a PDF/UA-1
/// file whose structure follows its content, and compiles to the same bytes
/// in a new world.
#[test]
fn corpus_is_pdf_ua_1() {
    let out = std::env::var_os("FOLIO_PDF_OUT").map(PathBuf::from);
    let projects = projects();
    assert!(projects.len() >= 3, "the corpus has its documents");
    for (project_name, dir) in projects {
        let world = project(&dir);
        for variant in pdf_variants(&world) {
            check_pdf(
                &project_name,
                &dir,
                &world,
                variant.as_ref(),
                out.as_deref(),
            );
        }
    }
}

/// Checks one PDF of a corpus project, and writes it to `out`.
fn check_pdf(
    project_name: &str,
    dir: &Path,
    world: &World,
    variant: Option<&Name>,
    out: Option<&Path>,
) {
    // Named as `folio build` names its outputs (SPEC §6.4).
    let name = match variant {
        Some(variant) => format!("{project_name}-{variant}"),
        None => project_name.to_string(),
    };
    let (pdf, diagnostics) = build_variant(world, variant);
    let problems: Vec<&Diagnostic> = diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error || d.message.contains("PDF"))
        .collect();
    assert!(problems.is_empty(), "{name}: {problems:#?}");
    let text = String::from_utf8_lossy(&pdf);
    let part = match world.manifest().output.pdf_standard.v {
        PdfStandard::Ua1 => "<pdfuaid:part>1</pdfuaid:part>",
        PdfStandard::Ua2 => "<pdfuaid:part>2</pdfuaid:part>",
    };
    assert!(text.contains(part), "{name}");
    // A deck's title and its deck sections are on no slide (D-1014-3,
    // D-1014-5): its headings are those its slides hold, of any level.
    let deck = folio::slides(world, Target::Pdf, variant)
        .ok()
        .flatten()
        .is_some();
    // A handout's slides are figures (SPEC §10.4): its headings are those
    // outside its slides, which it may not have.
    let handout = folio::styles(world, Target::Pdf, variant)
        .ok()
        .flatten()
        .is_some_and(|styled| folio_core::pipeline::slides::is_handout(&styled));
    for element in ["/S/Document", "/S/Title", "/S/Sect", "/S/H1", "/S/P"] {
        match element {
            "/S/Sect" | "/S/H1" if handout => {}
            "/S/Title" if deck => {}
            "/S/H1" if deck => assert!(
                (1..=6).any(|level| text.contains(&format!("/S/H{level}"))),
                "{name} has no heading"
            ),
            _ => assert!(text.contains(element), "{name} has no {element}"),
        }
    }
    assert!(handout || text.contains("/Type/Outlines"), "{name}");
    assert_eq!(
        build_variant(&project(dir), variant).0,
        pdf,
        "{name} is deterministic"
    );
    if let Some(out) = out {
        // A deck shows each slide per step, or once at its last step, with
        // what the step leaves out gone: the build's text is not what its
        // pages show, so only its PDF goes out, and the step-page tests
        // check its text (`tests/it/step_pages.rs`, SPEC §10.4). So with a
        // handout, whose slides are pictures of their last steps, which
        // the handout tests check (`tests/it/handouts.rs`).
        let steps = folio::deck_pages(world, Target::Pdf, variant)
            .unwrap()
            .is_some_and(|pages| !pages.labels.is_empty());
        if steps || handout {
            fs::create_dir_all(out).unwrap();
            fs::write(out.join(format!("{name}.pdf")), &pdf).unwrap();
        } else {
            write_out(out, &name, &pdf, world, variant);
        }
    }
}

/// The acceptance exam and lesson build as PDF/UA-2, M8's exit (SPEC §15,
/// §11.1): in every variant, with nothing to warn of, each formula as
/// MathML whose every token holds what is drawn for it.
#[test]
fn acceptance_documents_are_pdf_ua_2() {
    for name in ["acceptance", "lesson"] {
        let dir = corpus().join(name);
        let manifest = fs::read_to_string(dir.join("folio.toml")).unwrap();
        let world = project_with(&dir, &as_ua_2(&manifest));
        let mut formulas = 0;
        for variant in pdf_variants(&world) {
            let (pdf, diagnostics) = build_variant(&world, variant.as_ref());
            let problems: Vec<&Diagnostic> = diagnostics
                .iter()
                .filter(|d| d.severity == Severity::Error || d.message.contains("PDF"))
                .collect();
            assert!(problems.is_empty(), "{name}: {problems:#?}");
            let text = String::from_utf8_lossy(&pdf);
            assert!(text.contains("<pdfuaid:part>2</pdfuaid:part>"), "{name}");
            // A handout's slides are figures, with their formulas in them.
            formulas += formulas_in_mathml(&pdf);
        }
        assert!(formulas > 0, "{name} has formulas");
    }
}

/// The formulas of a PDF for PDF/UA-2, each checked to be MathML whose
/// tokens hold content, without an alternate description.
fn formulas_in_mathml(pdf: &[u8]) -> usize {
    let text = String::from_utf8_lossy(pdf);
    let role = |element: &str| {
        let at = element.find("/S/").unwrap() + 3;
        let end = element[at..]
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap();
        element[at..at + end].to_string()
    };
    let mut formulas = 0;
    let mut maths = 0;
    for element in text
        .split("endobj")
        .filter(|o| o.contains("/Type/StructElem"))
    {
        match role(element).as_str() {
            "Formula" => {
                assert!(element.contains("/AF"), "{element}");
                assert!(!element.contains("/Alt"), "{element}");
                formulas += 1;
            }
            "math" => maths += 1,
            "mi" | "mn" | "mo" | "mtext" => {
                let holds = element.contains("/K") && !element.contains("/K[]");
                assert!(holds, "an empty token: {element}");
                assert!(element.contains("/ActualText"), "{element}");
            }
            _ => {}
        }
    }
    assert_eq!(formulas, maths);
    formulas
}

/// A document with each construct PDF/UA-2 has a structure of its own for
/// (`tests/corpus/accessible`): a note with its type, a captioned figure
/// in an element of its own, a margin figure as a note, and formulas as
/// MathML of every kind.
#[test]
fn the_structure_of_pdf_ua_2() {
    let (pdf, _) = build(&project(&corpus().join("accessible")));
    assert_eq!(formulas_in_mathml(&pdf), 23);
    let tree = structure_tree(&pdf);
    for expected in [
        // A margin figure in the paragraph it is anchored in.
        "      FENote\n        P\n          Figure alt=\"A sine wave of two periods\"\n        Caption\n",
        // A figure in the text.
        "    Sect\n      P\n        Figure alt=\"A sine wave of two periods, drawn across the page\"\n      Caption\n",
        "munderover\n",
        "mover\n",
        "msqrt\n",
        "mtable\n",
        "mmultiscripts\n",
    ] {
        assert!(tree.contains(expected), "no {expected:?} in\n{tree}");
    }
    let text = String::from_utf8_lossy(&pdf);
    // The footnote; the sidenote and the margin figure.
    assert_eq!(text.matches("/NoteType/Footnote").count(), 1);
    assert_eq!(text.matches("/NoteType/None").count(), 2);
}

/// A document of `main` written for PDF/UA-2, which claims it.
fn built_as_ua_2(main: &str) -> Vec<u8> {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                    compiler = \"0.0.0\"\nlang = \"en-GB\"\n\n\
                    [output]\npdf-standard = \"ua-2\"\n";
    let mut world = World::new(manifest).unwrap();
    world.set_source("main.fol", main).unwrap();
    let (pdf, diagnostics) = build(&world);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    assert!(String::from_utf8_lossy(&pdf).contains("<pdfuaid:part>2</pdfuaid:part>"));
    pdf
}

/// Spaces typed at the ends of quoted text are gaps of the page, so the
/// text's token still holds its glyphs, and text of nothing but spaces is no
/// token (#2023).
#[test]
fn quoted_text_with_typed_spaces_is_mathml() {
    let pdf = built_as_ua_2(
        "#doc(title: [Cases])\n\nHere $x \" if \" y$ and $a \"  \" b$ and \
         $:tex c \\textbf{ or }_1 d$ end.\n",
    );
    let text = String::from_utf8_lossy(&pdf);
    let tokens: Vec<_> = text
        .split("endobj")
        .filter(|o| o.contains("/Type/StructElem") && o.contains("/S/mtext"))
        .collect();
    assert_eq!(tokens.len(), 2, "{tokens:?}");
    for token in tokens {
        assert!(token.contains("/K") && !token.contains("/K[]"), "{token}");
    }
    assert!(text.contains("/S/mspace"));
}

/// A project that asks for a standard by name is told when a document
/// without a title does not meet it; by default a title is optional and
/// nothing is said.
#[test]
fn an_untitled_document_says_so_where_the_standard_is_asked_for() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                    compiler = \"0.0.0\"\n";
    for (output, warnings) in [
        ("", 0),
        ("[output]\npdf-standard = \"ua-1\"\n", 1),
        ("[output]\npdf-standard = \"ua-2\"\n", 1),
    ] {
        let mut world = World::new(&format!("{manifest}{output}")).unwrap();
        world.set_source("main.fol", "A ball falls.\n").unwrap();
        let (pdf, diagnostics) = build(&world);
        assert_eq!(diagnostics.len(), warnings, "{diagnostics:#?}");
        assert!(
            diagnostics
                .iter()
                .all(|d| d.message.contains("has no title"))
        );
        assert!(!String::from_utf8_lossy(&pdf).contains("pdfuaid:part"));
    }
}

/// PDF 2.0 has no blocks in a `P`, so a figure anchored in a paragraph's
/// text follows the paragraph, whose text keeps its formulas in their
/// places.
#[test]
fn a_figure_anchored_in_text_follows_its_paragraph() {
    let pdf = built_as_ua_2(
        "#doc(title: [Waves])\n\nLet $x = 5$ be one#figure[Drawn.][Cap.] and then $y$ after it.\n",
    );
    let tree = structure_tree(&pdf);
    let math = "      math\n        mi\n";
    assert!(
        tree.contains(&format!(
            "  P\n    Formula\n{math}        mo\n        mn\n    Formula\n{math}  Sect\n    P\n    Caption\n"
        )),
        "{tree}"
    );
}

/// Each token of a formula's MathML holds what is drawn for it, also where
/// one node of the source is drawn twice, one above the other, and where a
/// delimiter is built of parts.
#[test]
fn repeated_symbols_and_tall_delimiters_keep_their_tokens() {
    let pdf = built_as_ua_2(
        "#doc(title: [Fractions])\n\n#let a = $x$\n\n$ #a / #a $\n\n\
         $:tex \\bar{\\bar{x}} + \\begin{pmatrix} 7 & 8 \\\\ 8 & 7 \\end{pmatrix} $\n\n\
         #let bar = $abs(mat(1; 2; 3; 4; 5; 6))$\n\n$ #bar + #bar $\n\n\
         $ (mat(1; 2; 3; 4; 5; 6; 7)) quad lr([mat(1; 2; 3; 4; 5; 6; 7)]) quad \
         cases(1, 2, 3, 4, 5, 6, 7) $\n",
    );
    assert_eq!(formulas_in_mathml(&pdf), 4);
}

/// A line over a letter is its token's, and the bar of a fraction in the
/// same LaTeX formula, whose nodes all have one place in the source, is no
/// token's: the overline is drawn and tagged after the letter under it.
#[test]
fn an_overline_beside_a_fraction_keeps_its_token() {
    let pdf = built_as_ua_2(
        "#doc(title: [Lines])\n\n$:tex \\frac{a}{b} + \\overline{x} $\n\n\
         $:tex \\boxed{q} + \\sqrt{y} + \\cancel{z} + \\underline{w} $\n\n\
         $:tex \\sqrt{\\begin{matrix} x \\\\ y \\\\ z \\\\ u \\\\ v \\\\ w \\end{matrix}} + √ $\n",
    );
    assert_eq!(formulas_in_mathml(&pdf), 3);
    let text = String::from_utf8_lossy(&pdf);
    // Everything here is drawn in reading order, so the content of the
    // tokens is numbered in it; a bar or a rule taken for the overline,
    // or a root's sign for the `√` written after it, would be numbered
    // before the letter.
    let contents: Vec<u32> = text
        .split("endobj")
        .filter(|o| ["/S/mi/", "/S/mo/"].iter().any(|role| o.contains(role)))
        .map(|o| {
            let kids = o.split_once("/K[").expect("it has content").1;
            kids[..kids.find(']').unwrap()]
                .parse()
                .expect("one content")
        })
        .collect();
    assert_eq!(contents, Vec::from_iter(1..=21));
}

/// A formula that shows only a line or a sign of its structure, such as a
/// root over a blank to fill in, is in the document too.
#[test]
fn a_root_over_a_blank_is_a_formula() {
    let pdf = built_as_ua_2(
        "#doc(title: [Blanks])\n\nFind $:tex \\sqrt{\\phantom{xx}}$ here.\n\n\
         $:tex \\frac{\\phantom{x}}{\\phantom{y}} $\n",
    );
    assert_eq!(formulas_in_mathml(&pdf), 2);
    // Alone in a document, it is where a label on nothing visible leads.
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                    compiler = \"0.0.0\"\n\n[output]\npdf-standard = \"ua-2\"\n";
    let mut world = World::new(manifest).unwrap();
    let main = "#figure[\n  $:tex \\sqrt{\\phantom{x}}$\n] <f>\n\n\
                #figure[\n  $:tex \\phantom{x}$\n] <g>\n";
    world.set_source("main.fol", main).unwrap();
    let (pdf, diagnostics) = build(&world);
    assert_eq!(
        diagnostics.len(),
        1,
        "only that it has no title: {diagnostics:#?}"
    );
    assert_eq!(String::from_utf8_lossy(&pdf).matches("/SD[").count(), 2);
}

/// A link whose whole text is a formula of blanks, which shows only lines
/// or a sign of its structure, is written with its area, in both standards
/// and in a table of nothing else.
#[test]
fn a_formula_of_blanks_can_be_a_link() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                    compiler = \"0.0.0\"\n\n[output]\npdf-standard = ";
    for (standard, part) in [("ua-1", 1), ("ua-2", 2)] {
        for formula in [r"\sqrt{\phantom{xx}}", r"\frac{\phantom{x}}{\phantom{y}}"] {
            let mut world = World::new(&format!("{manifest}\"{standard}\"\n")).unwrap();
            let link = format!("#link(\"https://example.org/\")[$:tex {formula}$]");
            let main = format!(
                "#doc(title: [Links])\n\nGo {link} and more.\n\n#grid[\n  #cell[{link}]\n]\n"
            );
            world.set_source("main.fol", &main).unwrap();
            let (pdf, diagnostics) = build(&world);
            assert!(diagnostics.is_empty(), "{diagnostics:#?}");
            let text = String::from_utf8_lossy(&pdf);
            assert!(text.contains(&format!("<pdfuaid:part>{part}</pdfuaid:part>")));
            assert_eq!(text.matches("/S/Link").count(), 2, "{standard}: {formula}");
        }
    }
}

/// A description with a character of a private use area is no reading of
/// the figure: PDF/UA-2 does not allow it, and the author is told.
#[test]
fn a_private_character_in_alt_text_does_not_claim_pdf_ua_2() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                    compiler = \"0.0.0\"\n\n[output]\npdf-standard = \"ua-2\"\n";
    let mut world = World::new(manifest).unwrap();
    let main = "#doc(title: [Field])\n\n#draw(alt: \"A \u{E001} field\")[\n  \
                #path((0, 0), (1, 1))\n]\n";
    world.set_source("main.fol", main).unwrap();
    let (pdf, diagnostics) = build(&world);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:#?}");
    assert!(
        diagnostics[0].message.contains("U+E001"),
        "{diagnostics:#?}"
    );
    assert!(!String::from_utf8_lossy(&pdf).contains("pdfuaid:part"));
}

/// A link into a slide with steps leads to the page that holds the
/// element, the slide's last, where the steps before show copies.
#[test]
fn a_link_into_a_slide_with_steps_names_one_page() {
    let pdf = built_as_ua_2(
        "#doc(title: [Deck])\n\n#slide[\n  == One <one>\n\n  First.\n\n  \
         #pause\n\n  See @one.\n]\n",
    );
    let text = String::from_utf8_lossy(&pdf);
    let after = |text: &str, key: &str| -> String {
        let (_, rest) = text
            .split_once(key)
            .unwrap_or_else(|| panic!("no {key} in {text}"));
        rest.split(' ').next().unwrap().to_string()
    };
    let destination = text.split("endobj").find(|o| o.contains("/SD[")).unwrap();
    let page = after(destination, "/D[");
    let element = after(destination, "/SD[");
    let element = text
        .split("endobj")
        .find(|o| o.contains(&format!("\n{element} 0 obj")));
    assert_eq!(after(element.unwrap(), "/Pg "), page);
}

/// The notes use every structure role that the built-in elements map to.
#[test]
fn notes_have_every_role() {
    let (pdf, _) = build(&project(&corpus().join("notes")));
    let text = String::from_utf8_lossy(&pdf);
    for element in [
        "/S/H2",
        "/S/H3",
        "/S/L",
        "/S/LI",
        "/S/Lbl",
        "/S/LBody",
        "/S/Note",
        "/S/Caption",
        "/S/Code",
        "/S/Div",
    ] {
        assert!(text.contains(element), "the notes have no {element}");
    }
    assert!(text.contains("/Title(Waves and Oscillations)"));
    assert!(text.contains("/Subject(A-level Physics, Year 12 notes)"));
    assert!(text.contains("/Lang(en-GB)"));
    assert!(
        text.contains("/Title(Simple harmonic motion)"),
        "a bookmark"
    );
}

/// The title in the metadata is the title as shown, with the language's
/// quotation marks.
#[test]
fn metadata_title_as_shown() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";
    let mut world = World::new(manifest).unwrap();
    let main = "#doc(title: [The \"ideal\" gas])\n\nA ball falls.\n";
    world.set_source("main.fol", main).unwrap();
    let (pdf, diagnostics) = build(&world);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">The \u{201C}ideal\u{201D} gas</rdf:li>"), "{text}");
}

/// A link in the title reads in the metadata as the document shows it:
/// its text, or else its address (#815).
#[test]
fn a_link_in_the_metadata_title_reads_as_shown() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";
    let mut world = World::new(manifest).unwrap();
    for (title, read) in [
        ("See #link(\"https://a.org\")[the *notes*]", "See the notes"),
        ("See #link(\"https://a.org\")", "See https://a.org"),
    ] {
        let main = format!("#doc(title: [{title}])\n\nA ball falls.\n");
        world.set_source("main.fol", &main).unwrap();
        let (pdf, diagnostics) = build(&world);
        assert!(diagnostics.is_empty(), "{diagnostics:#?}");
        assert_eq!(xmp_title(&pdf).as_deref(), Some(read), "{title}");
    }
}

/// The metadata title of a PDF, from its XMP.
fn xmp_title(pdf: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(pdf);
    let start = "<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">";
    let at = text.find(start)? + start.len();
    let end = text[at..].find("</rdf:li>")?;
    Some(text[at..at + end].to_string())
}

/// A title that is not shown as the document's title part, here because a
/// render template sets it in its header, reads in the metadata as one
/// that is: its formulas by their readings, its images by their `alt`
/// text, its numbers and quotation marks in the document's language and
/// its references by their resolved text, without its notes (#414).
#[test]
fn a_title_that_is_not_shown_reads_as_one_that_is() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"pl\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.shown]\ntargets = [\"pdf\"]\n\n\
                    [variants.header]\ntargets = [\"pdf\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            "@variant header { render doc { header: emph(field(title)); body: slot(); } }\n",
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#doc(title: [Energia $E = m c^2$ i #image(\"a.png\", alt: \"fala\") \
             #(1.5)#footnote[Przypis.] \"gazu\" z @wstep na https://x.org #emph[d']Arc])\n\n= Wstęp <wstep>\n\nTekst.\n",
        )
        .unwrap();
    world
        .set_file(
            "a.png",
            include_bytes!("../../../../tests/corpus/figures/assets/wave.png").to_vec(),
        )
        .unwrap();
    let shown = build_variant(&world, Some(&Name::new("shown").unwrap())).0;
    let header = build_variant(&world, Some(&Name::new("header").unwrap())).0;
    let shown = xmp_title(&shown).expect("a title when shown");
    let header = xmp_title(&header).expect("a title in a header");
    assert!(shown.contains("Energia E = m"), "{shown}");
    assert!(shown.contains("fala"), "{shown}");
    assert!(shown.contains("1,5"), "{shown}");
    assert!(!shown.contains("Przypis"), "{shown}");
    assert!(shown.contains("\u{201E}gazu\u{201D}"), "{shown}");
    assert!(shown.contains("rozdz."), "{shown}");
    assert!(shown.contains("na https://x.org"), "{shown}");
    assert!(shown.ends_with("d\u{2019}Arc"), "{shown}");
    assert_eq!(header, shown);
}

/// A document without a title is written tagged, but cannot claim
/// PDF/UA-1, which requires one; that is no warning.
#[test]
fn untitled_document() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("main.fol", "= Forces\n\nA ball falls.\n")
        .unwrap();
    let (pdf, diagnostics) = build(&world);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let text = String::from_utf8_lossy(&pdf);
    assert!(!text.contains("pdfuaid"));
    assert!(text.contains("/S/H1"));
}

/// A document with a title that cannot meet PDF/UA-1 is written tagged,
/// with a warning that says why, at the heading.
#[test]
fn heading_without_text() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";
    let mut world = World::new(manifest).unwrap();
    // A no-break space draws a glyph but gives the heading no text.
    let main = "#doc(title: [Forces])\n\n= ~\n\nA ball falls.\n";
    world.set_source("main.fol", main).unwrap();
    let (pdf, diagnostics) = build(&world);
    let warning = diagnostics
        .iter()
        .find(|d| d.message.contains("PDF/UA-1"))
        .unwrap_or_else(|| panic!("a warning: {diagnostics:#?}"));
    assert_eq!(warning.severity, Severity::Warning);
    assert!(warning.message.contains("this heading has no text"));
    let rendered = folio::diag::render(&world, std::slice::from_ref(warning), false);
    assert!(rendered.contains("main.fol:3:1\n"), "{rendered}");
    let text = String::from_utf8_lossy(&pdf);
    assert!(!text.contains("pdfuaid"));
}

/// The sections a loop makes share their source and differ in instance:
/// each gets its structure element and bookmark, also those that start at
/// the top of a page, which matching by source alone took for the section
/// before continuing (#251).
#[test]
fn loop_made_sections_are_tagged_apart() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";
    let mut world = World::new(manifest).unwrap();
    // Thirty sections over several pages, so that some start a page.
    let body = "A ball falls. ".repeat(20);
    let main =
        format!("#doc(title: [Forces])\n\n#for i in range(30) [\n\n= Part #i\n\n{body}\n\n]\n");
    world.set_source("main.fol", &main).unwrap();
    let (pdf, diagnostics) = build(&world);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.matches("/S/Sect").count(), 30);
    assert_eq!(text.matches("/S/H1").count(), 30);
    for i in 0..30 {
        assert!(
            text.contains(&format!("/Title(Part {i})")),
            "a bookmark for part {i}"
        );
    }
}

/// A document with references, for the navigation tests: labelled
/// sections, a reference to each, one in a loop, and one to a label no
/// element has.
const NAVIGATION: &str = "#doc(title: [Forces])

= Forces <sec:forces>

A ball falls. See @sec:energy for what it loses.

= Energy <sec:energy>

Compare @sec:forces with this section.

#for i in range(2) [As in @sec:forces, again. ]

Nothing has @sec:missing.
";

/// References are links to the named destinations of their labels, tagged
/// as `Link` elements, and the PDF still claims PDF/UA-1. With
/// `FOLIO_PDF_OUT` set, the PDF goes there too, for `tests/pdf/corpus.py`
/// to check with veraPDF.
#[test]
fn references_are_links() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";
    let mut world = World::new(manifest).unwrap();
    world.set_source("main.fol", NAVIGATION).unwrap();
    let (pdf, diagnostics) = build(&world);
    let problems: Vec<&Diagnostic> = diagnostics
        .iter()
        .filter(|d| !d.message.contains("sec:missing"))
        .collect();
    assert!(problems.is_empty(), "{problems:#?}");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("<pdfuaid:part>1</pdfuaid:part>"), "PDF/UA-1");
    // Four references resolve, two of them made by the loop; the one to
    // a missing label goes nowhere.
    assert_eq!(text.matches("/Subtype/Link").count(), 4, "{text}");
    assert_eq!(text.matches("/S/Link").count(), 4);
    assert_eq!(text.matches("/Dest(sec:forces)").count(), 3);
    assert_eq!(text.matches("/Dest(sec:energy)").count(), 1);
    // The alternative description is the reference's text.
    assert_eq!(text.matches("/Contents(Section 1)").count(), 3);
    assert_eq!(text.matches("/Contents(Section 2)").count(), 1);
    assert!(
        text.contains("/Dests<</Names[(sec:energy)") && text.contains("(sec:forces)"),
        "a name tree of the labels, in order"
    );
    // Plain page numbers need no labels.
    assert!(!text.contains("/PageLabels"));
    if let Some(out) = std::env::var_os("FOLIO_PDF_OUT").map(PathBuf::from) {
        write_out(&out, "navigation", &pdf, &world, None);
    }
}

/// An address in text is a link that opens it (SPEC §4.2, §11.1): a URI
/// action, tagged as a `Link` element with the address as its alternative
/// description, and the PDF still claims PDF/UA-1. With `FOLIO_PDF_OUT`
/// set, the PDF goes there too, for `tests/pdf/corpus.py`.
#[test]
fn addresses_are_links() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "main.fol",
            "#doc(title: [Links])\n\nThe simulation is at https://phet.colorado.edu/sims/projectile, \
             and #for i in range(2) [https://example.org/a?b=c ] twice.\n",
        )
        .unwrap();
    let (pdf, diagnostics) = build(&world);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("<pdfuaid:part>1</pdfuaid:part>"), "PDF/UA-1");
    assert_eq!(text.matches("/Subtype/Link").count(), 3, "{text}");
    assert_eq!(text.matches("/S/Link").count(), 3);
    assert_eq!(
        text.matches("/URI(https://phet.colorado.edu/sims/projectile)")
            .count(),
        1,
        "{text}"
    );
    assert_eq!(text.matches("/URI(https://example.org/a?b=c)").count(), 2);
    assert_eq!(
        text.matches("/Contents(https://example.org/a?b=c)").count(),
        2
    );
    if let Some(out) = std::env::var_os("FOLIO_PDF_OUT").map(PathBuf::from) {
        write_out(&out, "links", &pdf, &world, None);
    }
}

/// `#link(address)[text]` shows its own text, which opens the address and
/// describes the link; formatting inside the text is set plain, with a
/// warning at it (SPEC §7.9, §11.1).
#[test]
fn a_link_has_its_own_text() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "main.fol",
            "#doc(title: [Links])\n\nWatch #link(\"https://www.youtube.com/watch?v=Xq1\")[a video of \
             the experiment] first.\n",
        )
        .unwrap();
    let (pdf, diagnostics) = build(&world);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("<pdfuaid:part>1</pdfuaid:part>"), "PDF/UA-1");
    assert_eq!(text.matches("/Subtype/Link").count(), 1, "{text}");
    assert!(text.contains("/URI(https://www.youtube.com/watch?v=Xq1)"));
    assert!(text.contains("/Contents(a video of the experiment)"));
    // The page shows the text, not the address.
    let pages = folio_pdf::extract_text(&pdf).unwrap().pages.concat();
    assert!(pages.contains("a video of the experiment"), "{pages}");
    assert!(!pages.contains("youtube"), "{pages}");

    world
        .set_source(
            "main.fol",
            "#doc(title: [Links])\n\nSee #link(\"https://example.org\")[the *notes*].\n",
        )
        .unwrap();
    // Formatting inside the text is kept (#781): the link is one `Link`
    // over all its words, with one annotation on its one line.
    let (pdf, diagnostics) = build(&world);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.matches("/Subtype/Link").count(), 1, "{text}");
    assert_eq!(text.matches("/S/Link").count(), 1, "{text}");
    assert!(text.contains("/Contents(the notes)"));
    assert!(text.contains("Bold"), "the strong word is set in bold");
    let pages = folio_pdf::extract_text(&pdf).unwrap().pages.concat();
    assert!(pages.contains("See the notes."), "{pages}");

    // So is a formula inside it: one annotation over the whole line.
    world
        .set_source(
            "main.fol",
            "#doc(title: [Links])\n\nSee #link(\"https://example.org\")[the $x^2$ notes].\n",
        )
        .unwrap();
    let (pdf, diagnostics) = build(&world);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.matches("/Subtype/Link").count(), 1, "{text}");
    assert_eq!(text.matches("/S/Link").count(), 1, "{text}");

    // A fraction stacks its parts on the line; a footnote inside the link
    // is not part of it.
    world
        .set_source(
            "main.fol",
            "#doc(title: [Links])\n\nSee #link(\"https://example.org\")[the $1/2 m v^2$ \
             energy#footnote[Treat the ball as a particle.]].\n",
        )
        .unwrap();
    let (pdf, diagnostics) = build(&world);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.matches("/Subtype/Link").count(), 1, "{text}");
    assert_eq!(text.matches("/S/Link").count(), 1, "{text}");

    // Wider parts stacked on the line, a footnote's marker in the link's
    // text, an image as a link, a link over two lines that ends in a tall
    // image, and a link in a footnote inside a link.
    world
        .set_file(
            "a.png",
            include_bytes!("../../../../tests/corpus/figures/assets/wave.png").to_vec(),
        )
        .unwrap();
    for (main, annotations, uris) in [
        (
            "#link(\"https://a.org\")[$1/(a+b+c)$ energy] now.",
            1,
            &["https://a.org"][..],
        ),
        (
            "#link(\"https://a.org\")[speed $(m v - m u)/(Delta t)/(1/2)$ here] now.",
            1,
            &["https://a.org"],
        ),
        (
            "#link(\"https://a.org\")[a `code` b $x$ c] now.",
            1,
            &["https://a.org"],
        ),
        (
            "#styled(tracking: 1pt)[#link(\"https://a.org\")[$x$ energy $y$]] now.",
            1,
            &["https://a.org"],
        ),
        (
            "#link(\"https://a.org\")[the energy#footnote[A note.] here] now.",
            1,
            &["https://a.org"],
        ),
        (
            "See #link(\"https://a.org\")[#image(\"a.png\", alt: \"wave\", width: 1cm)] now.",
            1,
            &["https://a.org"],
        ),
        (
            "#link(\"https://a.org\")[Energy is conserved in every collision of the two balls, and momentum too, so the speeds after it follow from the speeds before it. #image(\"a.png\", alt: \"wave\", width: 3cm)] now.",
            2,
            &["https://a.org"],
        ),
        (
            "#link(\"https://a.org\")[energy#footnote[See #link(\"https://b.org\")[here].]] now.",
            2,
            &["https://a.org", "https://b.org"],
        ),
    ] {
        world
            .set_source("main.fol", &format!("#doc(title: [Links])\n\n{main}\n"))
            .unwrap();
        let (pdf, diagnostics) = build(&world);
        assert!(diagnostics.is_empty(), "{main}: {diagnostics:#?}");
        let text = String::from_utf8_lossy(&pdf);
        // One annotation for each line, in one `Link` for each link.
        assert_eq!(text.matches("/Subtype/Link").count(), annotations, "{main}");
        assert_eq!(text.matches("/S/Link").count(), uris.len(), "{main}");
        for uri in uris {
            assert!(text.contains(&format!("/URI({uri})")), "{main}: {uri}");
        }
    }

    // The `Link` holds a formula in its text, where the text has it,
    // after a footnote's marker too.
    for main in [
        "See #link(\"https://a.org\")[a $x$ c] now.",
        "See #link(\"https://a.org\")[$x$ c] now.",
        "See #link(\"https://a.org\")[a#footnote[A note.] $x$ c] now.",
        "See #link(\"https://a.org\")[$x$] now.",
    ] {
        world
            .set_source("main.fol", &format!("#doc(title: [Links])\n\n{main}\n"))
            .unwrap();
        let (pdf, diagnostics) = build(&world);
        assert!(diagnostics.is_empty(), "{main}: {diagnostics:#?}");
        let text = String::from_utf8_lossy(&pdf);
        assert_eq!(text.matches("/S/Link").count(), 1, "{main}");
        assert_eq!(
            parent_role(&text, "/S/Formula").as_deref(),
            Some("Link"),
            "{main}"
        );
    }
    world
        .set_source(
            "main.fol",
            "#doc(title: [Links])\n\nSee $x$ #link(\"https://a.org\")[c] now.\n",
        )
        .unwrap();
    let (pdf, _) = build(&world);
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(parent_role(&text, "/S/Formula").as_deref(), Some("P"));

    // Links of one source made by a loop stay apart, each over its own
    // formatted text.
    world
        .set_source(
            "main.fol",
            "#doc(title: [Links])\n\n#for u in (\"https://a.org\", \"https://b.org\") [#link(u)[*site*] ]\n",
        )
        .unwrap();
    let (pdf, diagnostics) = build(&world);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.matches("/Subtype/Link").count(), 2, "{text}");
    assert!(text.contains("/URI(https://a.org)") && text.contains("/URI(https://b.org)"));
}

/// A link's text reads as the rest of the text does: a reference in it
/// shows what Resolve gave it; an empty body shows the address; links of
/// one source side by side stay apart.
#[test]
fn a_links_text_reads_as_text_does() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "main.fol",
            "#doc(title: [Links])\n\n= Forces <sec:forces>\n\n\
             Read #link(\"https://example.org/a\")[about @sec:forces] online.\n\n\
             #for u in (\"https://a.org\", \"https://b.org\") [#link(u)[]]\n",
        )
        .unwrap();
    let (pdf, diagnostics) = build(&world);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("/Contents(about Section 1)"), "{text}");
    assert!(text.contains("/URI(https://a.org)"), "{text}");
    assert!(text.contains("/URI(https://b.org)"), "{text}");
    assert!(text.contains("/Contents(https://b.org)"), "{text}");
}

/// A document with footnotes on small pages: a multi-line note in the
/// middle of a paragraph, one long enough to continue on the next page,
/// and notes numbered from 1 on each page (SPEC §7.8).
const FOOTNOTES: &str = "#doc(title: [Footnotes])

A ball is kicked at 35 degrees to the horizontal.#footnote[Treat the ball as a particle, and \
ignore air resistance in every part of the question, as the mark scheme assumes.] Use the \
equations of motion to find how far it goes, and how long it is in the air before it lands on \
the ground again.

The time of flight depends only on the height of the cliff and not on the speed \
of the throw. A faster ball lands further away, but it lands at the same moment as a slower one \
thrown at the same time, because both fall the same height from rest in the vertical direction. \
This surprises many students when they first meet it, and a simple demonstration with two coins \
shows it well.

The range is the horizontal speed multiplied by the time of flight.#footnote[This holds only \
while the ground below is level. On a slope the ball lands earlier or later, and the range must \
be found from where the path meets the ground. The same method works for a ball thrown at an \
angle, once its velocity has been resolved into horizontal and vertical components, each of \
which is treated on its own as before. A worked example follows in the next lesson, with a table \
of results to compare with the experiment, and a short set of exam questions to try at home. \
The questions start with a ball thrown from a table, which is easy to film with a phone held at \
the side, and end with a ball thrown up a slope, which needs both components at once. Bring a \
calculator, a ruler and squared paper, and the notes from the last two lessons.] A \
ball thrown at twice the speed travels twice as far before it lands.

Another paragraph after it, which runs on for a while so that the page fills and the notes \
must share it with the body text above them.
";

/// Each page's footnotes are written after its body (#308): the text a
/// reader extracts in content order reads every sentence whole. With
/// `FOLIO_PDF_OUT` set, the PDF and its expected text go there, for
/// `tests/pdf/corpus.py` to check the order with `pdftotext`.
#[test]
fn footnotes_follow_their_page_in_content_order() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_source("main.fol", FOOTNOTES).unwrap();
    world
        .set_source(
            "main.fsty",
            "page { page-size: 105mm 148mm; margin-top: 12mm; margin-bottom: 12mm; \
             margin-inner: 12mm; margin-outer: 12mm; counter-reset: footnote; }\n",
        )
        .unwrap();
    let (pdf, diagnostics) = build(&world);
    let problems: Vec<&Diagnostic> = diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error || d.message.contains("PDF"))
        .collect();
    assert!(problems.is_empty(), "{problems:#?}");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("<pdfuaid:part>1</pdfuaid:part>"));
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    assert!(pages.pages.len() >= 2, "the notes continue on another page");
    // Each anchor's marker is a `Reference`, before its `Note`, and what
    // is left of the second note on the next page continues its paragraph
    // in the `Note` (#305).
    let tree = structure_tree(&pdf);
    let expected = "\
Document
  Title
  P
    Reference
    Note
      P
  P
  P
    Reference
    Note
      P
  P
";
    assert_eq!(tree, expected, "{tree}");
    // The expected text has the first note after the whole first
    // sentence around its anchor, and the continued note's mark.
    let expected = expected_text(&world, None);
    let flat = expected.split_whitespace().collect::<Vec<_>>().join(" ");
    let sentence = flat.find("Use the equations of motion").unwrap();
    let note = flat.find("Treat the ball as a particle").unwrap();
    assert!(sentence < note, "{flat}");
    assert!(flat.contains("(cont.)"), "{flat}");
    if let Some(out) = std::env::var_os("FOLIO_PDF_OUT").map(PathBuf::from) {
        write_out(&out, "footnotes", &pdf, &world, None);
    }
}

/// The mark of a footnote that a page breaks inside a table, or before a
/// display, stands before it in the note, outside its element: a `Table`
/// holds only rows, and a `Formula` is read as its description (#2001).
#[test]
fn the_mark_of_a_continued_note_stands_outside_tables_and_displays() {
    let row = |i: usize| format!("| Row {i} | {} |\n", "some words of the row ".repeat(6));
    let rows: String = (1..13).map(row).collect();
    let grid = format!("#grid(column-tracks: (1fr, 3fr))[\n{rows}]");
    let header = format!("#grid(column-tracks: (1fr, 3fr))[\n| A | B |\n|---|---|\n{rows}]");
    let display = "$ a = frac(frac(b, c), frac(d, e)) $\n\n".repeat(18);
    let items = "- $ a = frac(frac(b, c), frac(d, e)) $\n".repeat(18);
    let in_item = format!("- An item\n\n  {}", grid.replace('\n', "\n  "));
    // What the last mark is in, and what it is not in.
    for (name, body, inside, outside) in [
        ("table", &grid, "Note", "Table"),
        ("header", &header, "Note", "Table"),
        ("item", &in_item, "LBody", "Table"),
        ("display", &display, "Note", "Formula"),
        ("items", &items, "LBody", "Formula"),
    ] {
        for ua2 in [false, true] {
            let mut manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                 compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"main.fsty\"]\n"
                .to_owned();
            if ua2 {
                manifest = as_ua_2(&manifest);
            }
            let mut world = World::new(&manifest).unwrap();
            let main = format!("#doc(title: [T])\n\nBody.#footnote[Start.\n\n{body}\n\nEnd.]\n");
            world.set_source("main.fol", &main).unwrap();
            let style = "page { page-size: 105mm 148mm; margin-top: 12mm; margin-bottom: 12mm; \
                         margin-inner: 12mm; margin-outer: 12mm; }\n";
            world.set_source("main.fsty", style).unwrap();
            let (pdf, diagnostics) = build(&world);
            assert!(diagnostics.is_empty(), "{name} {ua2}: {diagnostics:#?}");
            let part = if ua2 { 2 } else { 1 };
            let claim = format!("<pdfuaid:part>{part}</pdfuaid:part>");
            assert!(String::from_utf8_lossy(&pdf).contains(&claim), "{name}");
            let tree = structure_tree(&pdf);
            // Each `P` directly in the element the mark stands in.
            let lines: Vec<&str> = tree.lines().collect();
            let depth = |line: &str| line.len() - line.trim_start().len();
            let parent = |i: usize| {
                let above = lines[..i].iter().rev();
                above
                    .copied()
                    .find(|l| depth(l) < depth(lines[i]))
                    .map(str::trim)
            };
            let marks = (0..lines.len()).filter(|&i| lines[i].trim() == "P");
            let marks: Vec<Option<&str>> = marks.map(parent).collect();
            assert!(!marks.contains(&Some(outside)), "{name} {ua2}:\n{tree}");
            let inside = if ua2 && inside == "Note" {
                "FENote"
            } else {
                inside
            };
            let own = marks.iter().filter(|p| **p == Some(inside)).count();
            let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
            // Those of the text around it, then one a page but the first.
            let text = match name {
                "item" => 1,
                "items" => 0,
                _ => 2,
            };
            assert!(pages.pages.len() > 1, "{name}");
            assert_eq!(own, text + pages.pages.len() - 1, "{name} {ua2}:\n{tree}");
        }
    }
}

/// The expected text puts a page's notes where the page ends, also in a
/// paragraph that a page of another master, or a column, breaks into other
/// lines than the default master does (#1995).
#[test]
fn the_expected_text_follows_the_lines_of_each_page() {
    let manifest = "[components]\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\n\
                    edition = \"2027\"\ncompiler = \"0.0.0\"\nlang = \"en\"\n\
                    styles = [\"main.fsty\"]\n";
    let words: Vec<String> = (0..400).map(|i| format!("measurement{i}")).collect();
    let (before, after) = words.split_at(20);
    let text = format!(
        "#section(class: \"other\")[\n{}#footnote[A note $x$ here.] {}\n]\n",
        before.join(" "),
        after.join(" ")
    );
    for style in [
        "page.wide { page-size: 210mm 100mm; }\nsection.other { break-before: page(wide); }\n",
        "section.other { columns: 2; }\n",
    ] {
        let mut world = World::new(manifest).unwrap();
        world.set_source("main.fol", &text).unwrap();
        world
            .set_source(
                "main.fsty",
                &format!("page {{ page-size: 105mm 148mm; }}\n{style}"),
            )
            .unwrap();
        let (pdf, _) = build(&world);
        let pages = folio_pdf::extract_text(&pdf).unwrap().pages;
        assert!(pages.len() > 2, "{style}");
        let letters =
            |text: &str| -> String { text.chars().filter(|c| c.is_alphanumeric()).collect() };
        assert_eq!(
            letters(&expected_text(&world, None)),
            letters(&pages.concat()),
            "{style}"
        );
    }
}

/// A note in a question-like section: its anchor has a quantity after it
/// on the same line, an enumerated list follows, and another section
/// follows on the same page (#308, the acceptance exam's question 4).
const SECTIONED_FOOTNOTES: &str = "#doc(title: [Resistivity])

= Resistivity

A student makes a resistor from a wire of length #qty(\"1.50\", \"m\"). The resistivity of the \
metal#footnote[The resistivity of constantan at room temperature. It changes little with \
temperature, which is why the alloy is used for resistors.] is #qty(4.9e-7, \"ohm m\").

+ Show that the resistance of the wire is about 3.7 ohms.
+ Calculate the current $I$ in the wire.

= Progressive waves

A microphone connected to an oscilloscope detects the sound from a loudspeaker.
";

/// The note of [`SECTIONED_FOOTNOTES`] keeps its `Note` tag, and the
/// expected text puts it after the whole page's body; with
/// `FOLIO_PDF_OUT` set, `tests/pdf/corpus.py` checks that the PDF's content
/// order matches. `folio-pdf`'s own tests check the content order itself.
#[test]
fn a_note_in_a_section_follows_the_whole_page() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\n";
    let mut world = World::new(manifest).unwrap();
    world.set_source("main.fol", SECTIONED_FOOTNOTES).unwrap();
    let (pdf, diagnostics) = build(&world);
    let problems: Vec<&Diagnostic> = diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error || d.message.contains("PDF"))
        .collect();
    assert!(problems.is_empty(), "{problems:#?}");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("<pdfuaid:part>1</pdfuaid:part>"));
    assert_eq!(
        text.matches("/S/Note").count(),
        1,
        "the note keeps its Note"
    );
    let expected = expected_text(&world, None);
    let flat = expected.split_whitespace().collect::<Vec<_>>().join(" ");
    let last_body = flat.find("detects the sound").unwrap();
    let note = flat.find("The resistivity of constantan").unwrap();
    assert!(last_body < note, "{flat}");
    if let Some(out) = std::env::var_os("FOLIO_PDF_OUT").map(PathBuf::from) {
        write_out(&out, "footnotes-sections", &pdf, &world, None);
    }
}

/// A formula after a footnote's anchor on the same line is a `Formula` of
/// the paragraph, after the anchor's `Reference` and its `Note` (#305).
#[test]
fn a_formula_after_an_anchor_is_tagged() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "main.fol",
            "#doc(title: [Motion])\n\nThe ball starts from rest.#footnote[Take $g$ as \
             9.81.] Then $v = u + a t$ gives its speed.\n",
        )
        .unwrap();
    let (pdf, diagnostics) = build(&world);
    let problems: Vec<&Diagnostic> = diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error || d.message.contains("PDF"))
        .collect();
    assert!(problems.is_empty(), "{problems:#?}");
    let tree = structure_tree(&pdf);
    let expected = "\
Document
  Title
  P
    Reference
    Note
      P
        Formula alt=\"g\"
    Formula alt=\"v = u + a t\"
";
    assert_eq!(tree, expected, "{tree}");
    assert!(String::from_utf8_lossy(&pdf).contains("<pdfuaid:part>1</pdfuaid:part>"));
}

/// The footnotes a loop makes from one source in one paragraph each have
/// their own `Reference` before their own `Note` (#305).
#[test]
fn footnotes_of_a_loop_have_their_own_references() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "main.fol",
            "#doc(title: [Motion])\n\nThe ball falls#for i in (1, 2) [ far#footnote[Note \
             #i.]] and lands.\n",
        )
        .unwrap();
    let (pdf, diagnostics) = build(&world);
    let problems: Vec<&Diagnostic> = diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error || d.message.contains("PDF"))
        .collect();
    assert!(problems.is_empty(), "{problems:#?}");
    let tree = structure_tree(&pdf);
    let expected = "\
Document
  Title
  P
    Reference
    Note
      P
    Reference
    Note
      P
";
    assert_eq!(tree, expected, "{tree}");
}

/// A footnote anchored in text that an element holds directly, in the `P`
/// the writer puts that text in, has its `Note` there, right after its
/// anchor's `Reference` (#305).
#[test]
fn a_note_in_text_a_div_holds_follows_its_reference() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "main.fol",
            "#doc(title: [Motion])\n\n#element tip() {\n  kind: block\n  body: inline\n}\n\n\
             #tip[The ball falls.#footnote[Ignore air resistance.] It lands.]\n",
        )
        .unwrap();
    let (pdf, diagnostics) = build(&world);
    let problems: Vec<&Diagnostic> = diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error || d.message.contains("PDF"))
        .collect();
    assert!(problems.is_empty(), "{problems:#?}");
    let tree = structure_tree(&pdf);
    let expected = "\
Document
  Title
  Div
    P
      Reference
      Note
        P
";
    assert_eq!(tree, expected, "{tree}");
}

/// A document whose only formulas are quantities, with no letter of the
/// maths alphabets (#387): its quantities are formulas, whose text is
/// marked for `tests/pdf/corpus.py` to compare as maths. With
/// `FOLIO_PDF_OUT` set, the PDF and its expected text go there.
#[test]
fn quantities_alone_are_maths_for_the_text_check() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "main.fol",
            "#doc(title: \"Quantities\")\n\n= Motion\n\nA car starts from rest and reaches \
             a speed of #qty(18, \"m s^-1\") in #qty(6.0, \"s\") with a uniform \
             acceleration.\n",
        )
        .unwrap();
    let (pdf, diagnostics) = build(&world);
    let problems: Vec<&Diagnostic> = diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error || d.message.contains("PDF"))
        .collect();
    assert!(problems.is_empty(), "{problems:#?}");
    assert!(String::from_utf8_lossy(&pdf).contains("<pdfuaid:part>1</pdfuaid:part>"));
    let text = folio::text(&world, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(text.maths.len(), 2, "each quantity is a formula");
    let marked = marked_text(&world, None);
    assert_eq!(marked.matches(MATH_START).count(), 2, "{marked}");
    assert_eq!(marked.matches(MATH_END).count(), 2, "{marked}");
    let expected = expected_text(&world, None);
    assert!(
        !expected
            .chars()
            .any(|c| ('\u{1D400}'..='\u{1D7FF}').contains(&c)),
        "no maths letters: {expected}"
    );
    if let Some(out) = std::env::var_os("FOLIO_PDF_OUT").map(PathBuf::from) {
        write_out(&out, "quantities", &pdf, &world, None);
    }
}

/// The diagnostics of `folio check` and of `folio build` for one build,
/// by severity, message and rendered place.
fn checked_and_built(world: &World) -> (Vec<String>, Vec<String>, Vec<u8>) {
    let show = |diagnostics: &[Diagnostic]| -> Vec<String> {
        diagnostics
            .iter()
            .map(|d| folio::diag::render(world, std::slice::from_ref(d), false))
            .collect()
    };
    let checked = folio::check(world, Target::Pdf, None).unwrap();
    let (pdf, built) = build(world);
    (show(&checked.diagnostics), show(&built), pdf)
}

/// A heading's text holds its formulas, read from their math trees, and
/// its images' `alt` text, so a heading that is only a formula has a title
/// and a bookmark, and `check` and `build` agree (#319).
#[test]
fn a_heading_of_a_formula_has_its_reading_as_text() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";
    let mut world = World::new(manifest).unwrap();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10"/></svg>"#;
    world.set_file("ramp.svg", svg.to_vec()).unwrap();
    let main = "#doc(title: [Energy])\n\n= $E = m c^2$\n\nMass is energy.\n\n= Units of $g$\n\nIt is an acceleration.\n\n= The #image(\"ramp.svg\", alt: \"ramp\") problem\n\nA block slides.\n";
    world.set_source("main.fol", main).unwrap();
    let (checked, built, pdf) = checked_and_built(&world);
    assert_eq!(checked, built);
    assert!(built.is_empty(), "{built:#?}");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("<pdfuaid:part>1</pdfuaid:part>"));
    // Its bookmark and its `H` title.
    assert!(text.matches("(E = m c^2)").count() >= 3, "{text}");
    assert!(text.contains("(Units of g)"));
    // And its images' descriptions.
    assert!(text.contains("(The ramp problem)"));
}

/// A heading that shows only an image without `alt` has no text: `check`
/// foresees what `build` finds, at the heading (#319).
#[test]
fn a_heading_of_an_undescribed_image_is_untitled_at_the_heading() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";
    let mut world = World::new(manifest).unwrap();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10"/></svg>"#;
    world.set_file("dot.svg", svg.to_vec()).unwrap();
    let main = "#doc(title: [Forces])\n\n= #image(\"dot.svg\")\n\nA ball falls.\n";
    world.set_source("main.fol", main).unwrap();
    let (checked, built, pdf) = checked_and_built(&world);
    assert_eq!(checked, built);
    let heading = built
        .iter()
        .find(|d| d.contains("this heading has no text"))
        .unwrap_or_else(|| panic!("a warning at the heading: {built:#?}"));
    assert!(heading.contains("main.fol:3:1\n"), "{heading}");
    assert!(!String::from_utf8_lossy(&pdf).contains("pdfuaid"));
}

/// The structure tree of a PDF as krilla writes it, its structure elements
/// uncompressed: each element on a line of its own, indented by depth, as
/// its type, with its title (`T`) and its alternate description (`Alt`).
/// Marked content and annotations are left out.
fn structure_tree(pdf: &[u8]) -> String {
    let text = String::from_utf8_lossy(pdf);
    // Each object's dictionary, by number.
    let mut objects: HashMap<u32, &str> = HashMap::new();
    let mut rest: &str = &text;
    while let Some(at) = rest.find(" 0 obj") {
        let number = rest[..at]
            .rsplit(|c: char| !c.is_ascii_digit())
            .next()
            .and_then(|n| n.parse().ok());
        let body = &rest[at + 6..];
        let end = body.find("endobj").unwrap_or(body.len());
        if let Some(number) = number {
            objects.insert(number, &body[..end]);
        }
        rest = &body[end..];
    }
    // The value of `key` in a dictionary, up to the next key.
    fn value<'a>(dict: &'a str, key: &str) -> Option<&'a str> {
        let at = dict.find(key)? + key.len();
        Some(&dict[at..])
    }
    // A string at the start of `s`: literal, unescaped, or hexadecimal
    // UTF-16 with its byte order mark.
    fn string(s: &str) -> String {
        if let Some(hex) = s.strip_prefix("<FEFF") {
            let hex = &hex[..hex.find('>').unwrap()];
            let units: Vec<u16> = (0..hex.len())
                .step_by(4)
                .map(|i| u16::from_str_radix(&hex[i..i + 4], 16).unwrap())
                .collect();
            return String::from_utf16(&units).unwrap();
        }
        let mut out = String::new();
        let mut chars = s.strip_prefix('(').unwrap_or(s).chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => out.extend(chars.next()),
                ')' => break,
                c => out.push(c),
            }
        }
        out
    }
    // The objects that `/K` refers to, in order, past the dictionaries of
    // marked content and annotations it holds.
    fn kids(dict: &str) -> Vec<u32> {
        let Some(k) = value(dict, "/K") else {
            return Vec::new();
        };
        let k = k.trim_start();
        let (list, single) = match k.strip_prefix('[') {
            Some(list) => (list, false),
            None => (k, true),
        };
        let mut out = Vec::new();
        let mut tokens: Vec<&str> = Vec::new();
        let mut depth = 0;
        let bytes = list.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if list[i..].starts_with("<<") {
                depth += 1;
                i += 2;
            } else if list[i..].starts_with(">>") {
                depth -= 1;
                i += 2;
                if depth < 0 {
                    break;
                }
            } else if depth == 0 && (bytes[i] == b']' || bytes[i] == b'/') {
                break;
            } else if depth == 0 && bytes[i].is_ascii_alphanumeric() {
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
                    i += 1;
                }
                tokens.push(&list[start..i]);
                if single && tokens.len() == 3 {
                    break;
                }
            } else {
                i += 1;
            }
        }
        for window in tokens.windows(3) {
            if window[1] == "0" && window[2] == "R" {
                out.push(window[0].parse().unwrap());
            }
        }
        out
    }
    fn show(objects: &HashMap<u32, &str>, number: u32, depth: usize, out: &mut String) {
        let dict = objects[&number];
        let role = value(dict, "/S/")
            .map(|s| {
                s.split(|c: char| !c.is_ascii_alphanumeric())
                    .next()
                    .unwrap()
            })
            .unwrap_or("?");
        out.push_str(&"  ".repeat(depth));
        out.push_str(role);
        // The string after `key`, which is followed by `(` or `<`.
        let text = |key: &str| {
            dict.match_indices(key)
                .map(|(at, _)| &dict[at + key.len()..])
                .find(|v| v.starts_with('(') || v.starts_with('<'))
                .map(string)
        };
        if let Some(t) = text("/T") {
            out.push_str(&format!(" \"{t}\""));
        }
        if let Some(alt) = text("/Alt") {
            out.push_str(&format!(" alt=\"{alt}\""));
        }
        out.push('\n');
        for kid in kids(dict) {
            if objects
                .get(&kid)
                .is_some_and(|d| d.contains("/Type/StructElem"))
            {
                show(objects, kid, depth + 1, out);
            }
        }
    }
    let root = objects
        .values()
        .find(|d| d.contains("/Type/StructTreeRoot"))
        .expect("a structure tree");
    let mut out = String::new();
    for kid in kids(root) {
        show(&objects, kid, 0, &mut out);
    }
    out
}

/// A question of the exam component, whose default template sets its
/// number and body in the cells of a grid, holding a heading, a figure, a
/// formula, a list, a table with a header row and a part.
const QUESTION: &str = "#doc(title: [Waves])

#question(marks: 2)[
  = Waves on a string

  A wave travels along a string.

  #figure[#image(\"wave.svg\", alt: \"A sine wave\", width: 30%)][A wave]

  Its speed is $v = f lambda$.

  - It is transverse.
  - It carries energy.

  #grid(column-tracks: (1fr, 1fr), header-rows: 1)[
    | Quantity | Value |
    | Frequency | 5 Hz |
  ]

  #part(marks: 2)[
    Find the wavelength.
  ]
]
";

/// A world with `main` as its entry and a small SVG image, `wave.svg`.
fn world_with_wave(main: &str) -> World {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\nlang = \"en-GB\"\n";
    let mut world = World::new(manifest).unwrap();
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="10"><path d="M0 5 Q10 0 20 5 T40 5" fill="none" stroke="black"/></svg>"#;
    world.set_file("wave.svg", svg.to_vec()).unwrap();
    world.set_source("main.fol", main).unwrap();
    world
}

/// The content of a render template's grid cells is tagged as it is
/// outside one, each cell's in its own cell: the question's number and
/// body, and the part's number, text and marks (#567).
#[test]
fn content_in_template_cells_is_tagged_in_its_cell() {
    let world = world_with_wave(QUESTION);
    let (pdf, diagnostics) = build(&world);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let tree = structure_tree(&pdf);
    let expected = "\
Document
  Title
  Div
    Div
      Div
        Table
          TR
            TD
            TD
              Sect
                H1 \"Waves on a string\"
                P
                Div
                  P
                    Figure alt=\"A sine wave\"
                  Caption
                P
                  Formula alt=\"v = f λ\"
                L
                  LI
                    Lbl
                    LBody
                      P
                  LI
                    Lbl
                    LBody
                      P
                Table
                  TR
                    TH
                      P
                    TH
                      P
                  TR
                    TD
                      P
                    TD
                      P
                Div
                  Div
                    Div
                      Table
                        TR
                          TD
                          TD
                            P
    Div
      P
";
    assert_eq!(tree, expected, "{tree}");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("<pdfuaid:part>1</pdfuaid:part>"));
    assert!(text.contains("/Title(Waves on a string)"), "a bookmark");
}

/// A question broken across pages keeps its number in the first cell and
/// its body in the second on every page, and a template grid of two rows
/// tags each row's cells in their own row (#567).
#[test]
fn template_cells_continue_across_pages_and_rows() {
    let body = "The string vibrates. ".repeat(40);
    let paragraphs: String = (0..8).map(|i| format!("  {i}. {body}\n\n")).collect();
    let main = format!(
        "#doc(title: [Waves])\n\n#element pair() {{\n  kind: block\n  body: blocks\n}}\n\n#question(marks: 1)[\n{paragraphs}  = Last\n\n  The end.\n]\n\n#pair[Inside.]\n"
    );
    let mut world = world_with_wave(&main);
    world
        .set_source(
            "pair.fsty",
            "render pair { body: grid(\"a\", \"b\", \"c\", slot(), columns: 1fr 1fr); }\n",
        )
        .unwrap();
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\nlang = \"en-GB\"\nstyles = [\"pair.fsty\"]\n";
    world.set_manifest(manifest).unwrap();
    let (pdf, diagnostics) = build(&world);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.matches("/Type/Page/").count() >= 2, "several pages");
    let tree = structure_tree(&pdf);
    let question = format!(
        "\
Document
  Title
  Div
    Div
      Div
        Table
          TR
            TD
            TD
{}              Sect
                H1 \"Last\"
                P
",
        "              L\n".to_string()
            + &"                LI\n                  Lbl\n                  LBody\n                    P\n".repeat(8)
    );
    assert!(tree.starts_with(&question), "{tree}");
    let pair = "\
  Div
    Table
      TR
        TD
        TD
      TR
        TD
        TD
          P
";
    assert!(tree.ends_with(pair), "{tree}");
}

/// A template grid whose second row starts on a new page tags that row's
/// cells in a row of their own (#567): of thirty grids of two rows down
/// several pages, some break between their rows.
#[test]
fn a_template_row_that_starts_a_page_is_its_own_row() {
    let body = "The string vibrates. ".repeat(12);
    let pairs = format!("#pair[{body}]\n\n").repeat(30);
    let main = format!(
        "#doc(title: [Waves])\n\n#element pair() {{\n  kind: block\n  body: blocks\n}}\n\n{pairs}"
    );
    let mut world = world_with_wave(&main);
    world
        .set_source(
            "pair.fsty",
            "render pair { body: grid(\"a\", \"b\", slot(), \"d\", columns: 1fr 1fr); }\n",
        )
        .unwrap();
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\nlang = \"en-GB\"\nstyles = [\"pair.fsty\"]\n";
    world.set_manifest(manifest).unwrap();
    let (pdf, diagnostics) = build(&world);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    // Some grid's second row starts a page that its first row does not.
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let texts: Vec<String> = pages
        .pages
        .iter()
        .map(|page| {
            let mut text = String::new();
            runs(&page.fragment, &mut text);
            text
        })
        .collect();
    assert!(
        texts
            .windows(2)
            .any(|w| w[0].ends_with('b') && w[1].starts_with("The string")),
        "{texts:#?}"
    );
    let tree = structure_tree(&pdf);
    let pair = "  Div\n    Table\n      TR\n        TD\n        TD\n      TR\n        TD\n          P\n        TD\n";
    assert_eq!(tree.matches(pair).count(), 30, "{tree}");
}

/// An exam part broken across pages: its marks cell is drawn on the first
/// page, before the rest of its body on the next, while the structure tree
/// reads the body whole and then the marks (#610). With `FOLIO_PDF_OUT`
/// set, the PDF and its text in drawing order go there, for
/// `tests/pdf/corpus.py` to check with `pdftotext`.
#[test]
fn a_part_broken_across_pages_reads_in_order() {
    let body = "The string vibrates at its fundamental frequency. ".repeat(14);
    let main = format!(
        "#doc(title: [Waves])\n\n#question[\n  A wave travels along a string.\n\n  \
         #part(marks: 2)[\n    {body}\n\n    Show that the speed is about 3.7.\n  ]\n]\n"
    );
    let mut world = world_with_wave(&main);
    world
        .set_source(
            "page.fsty",
            "page { page-size: 105mm 80mm; margin-top: 10mm; margin-bottom: 10mm; \
             margin-inner: 10mm; margin-outer: 10mm; }\n",
        )
        .unwrap();
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\nlang = \"en-GB\"\nstyles = [\"page.fsty\"]\n";
    world.set_manifest(manifest).unwrap();
    let (pdf, diagnostics) = build(&world);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    assert!(pages.pages.len() >= 2, "the part breaks");
    // The structure tree, which assistive technology reads, keeps the
    // order of the cells: the body's paragraphs, both pages of the first,
    // in its cell; the marks end the last, as its trailer (D-609-1).
    let tree = structure_tree(&pdf);
    let part = "\
                    Table
                      TR
                        TD
                        TD
                          P
                          P
";
    // Then the question's total, which it computes from its part's marks
    // (D-477-1): *(Total for Question 1: 2 marks)*.
    let trailer = "    Div\n      P\n";
    assert!(tree.ends_with(&format!("{part}{trailer}")), "{tree}");
    // The content, which `pdftotext` reads, is in drawing order: the marks
    // on the last page, after the body's text.
    let drawn = folio_pdf::extract_text(&pdf).unwrap().pages;
    let last = drawn.last().unwrap();
    assert!(!drawn[0].contains("[2]"), "{drawn:#?}");
    assert!(
        last.find("3.7")
            .zip(last.find("[2]"))
            .is_some_and(|(a, b)| a < b),
        "{drawn:#?}"
    );
    // The first whole word on the next page, past a hyphenated word's end.
    let next = drawn[1]
        .split_whitespace()
        .skip(1)
        .find(|w| !w.ends_with('-'))
        .unwrap_or("");
    assert!(
        !next.is_empty() && !drawn[1].starts_with("Show"),
        "the first paragraph continues: {drawn:#?}"
    );
    let flat = expected_text(&world, None)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let marks = flat.find("[2]").unwrap();
    assert!(flat[..marks].contains(next), "{flat}");
    if let Some(out) = std::env::var_os("FOLIO_PDF_OUT").map(PathBuf::from) {
        write_out(&out, "broken-part", &pdf, &world, None);
    }
}

/// Footnotes inside an exam question, a list in it, a part and an answer
/// are `Note` elements where their anchors are, inside the cells of the
/// templates' grids, never in a row; both variants claim PDF/UA-1 with no
/// warning. With `FOLIO_PDF_OUT` set, the PDFs go there too, for
/// `tests/pdf/corpus.py` to check with veraPDF (#566).
#[test]
fn footnotes_in_a_question_are_notes_in_its_cells() {
    let main = "#doc(title: [Waves])

#question[
  A wave travels.#footnote[Along a string.]

  - It is transverse.#footnote[The string moves across.]

  #part(marks: 1)[Find its speed.#footnote[Use $v = f lambda$.]
    #answer[$v = 2 \"m/s\"$#footnote[Accept 2.0 m/s.] #mark(\"B1\")]
  ]
]
";
    let mut world = world_with_wave(main);
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\nlang = \"en-GB\"\n\n[variants.exam]\ntargets = [\"pdf\"]\n\n[variants.markscheme]\ntargets = [\"pdf\"]\n";
    world.set_manifest(manifest).unwrap();
    for (variant, notes) in [("exam", 3), ("markscheme", 4)] {
        let name = Name::new(variant).unwrap();
        let (pdf, diagnostics) = build_variant(&world, Some(&name));
        assert!(diagnostics.is_empty(), "{variant}: {diagnostics:#?}");
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("<pdfuaid:part>1</pdfuaid:part>"), "{variant}");
        let tree = structure_tree(&pdf);
        assert_eq!(tree.matches("Note\n").count(), notes, "{variant}: {tree}");
        // Every note is in a paragraph, and no row holds anything but
        // cells.
        let lines: Vec<&str> = tree.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            let depth = line.len() - line.trim_start().len();
            let parent = lines[..i]
                .iter()
                .rev()
                .find(|l| l.len() - l.trim_start().len() < depth)
                .map(|l| l.trim());
            if line.trim() == "Note" {
                assert_eq!(parent, Some("P"), "{variant}: {tree}");
            }
            if parent == Some("TR") {
                assert!(matches!(line.trim(), "TD" | "TH"), "{variant}: {tree}");
            }
        }
        if let Some(out) = std::env::var_os("FOLIO_PDF_OUT").map(PathBuf::from) {
            write_out(
                &out,
                &format!("question-notes-{variant}"),
                &pdf,
                &world,
                Some(&name),
            );
        }
    }
}

/// The issue's example of #618: one formula made by a closure twice,
/// `f(1)` in an answer that the exam shows as answer space and `f(2)` in a
/// figure that the exam shows as a placeholder.
const PLACEHOLDER: &str = "#doc(title: [Lines])

#let f(x) = [$ y = #x $]

#question[
  #part(marks: 1)[
    Find the line.
    #answer[#f(1)]
  ]
]

#figure(class: \"shown\")[#f(2)]
";

/// A world of `main` with the exam and mark scheme variants, whose exam
/// shows the display formulas of figures of class `shown` as `[formula]`.
fn placeholder_world(main: &str) -> World {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\nlang = \"en-GB\"\nstyles = [\"paper.fsty\"]\n\n[variants.exam]\ntargets = [\"pdf\"]\n\n[variants.markscheme]\ntargets = [\"pdf\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "paper.fsty",
            "@variant exam { figure.shown math { display: placeholder(\"[formula]\"); } }\n",
        )
        .unwrap();
    world.set_source("main.fol", main).unwrap();
    world
}

/// A display formula that the exam shows as a placeholder is a group of
/// the placeholder's text, never a `Formula` with the reading of another
/// instance of its source: here `f(1)`, which the exam shows as answer
/// space. The leak check finds nothing and the PDF claims PDF/UA-1; the
/// mark scheme reads both formulas (#618).
#[test]
fn a_placeholder_display_is_not_another_instances_formula() {
    let world = placeholder_world(PLACEHOLDER);
    let exam = Name::new("exam").unwrap();
    let (pdf, diagnostics) = build_variant(&world, Some(&exam));
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let leaks = folio::check_leaks(&world, Target::Pdf, Some(&exam), None).unwrap();
    assert!(leaks.is_empty(), "{leaks:#?}");
    assert!(String::from_utf8_lossy(&pdf).contains("<pdfuaid:part>1</pdfuaid:part>"));
    let tree = structure_tree(&pdf);
    assert!(!tree.contains("Formula"), "{tree}");
    assert!(tree.ends_with("  Div\n    Div\n      P\n"), "{tree}");

    let markscheme = Name::new("markscheme").unwrap();
    let (pdf, diagnostics) = build_variant(&world, Some(&markscheme));
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let tree = structure_tree(&pdf);
    assert!(tree.contains("Formula alt=\"y = 1\""), "{tree}");
    assert!(tree.contains("Formula alt=\"y = 2\""), "{tree}");
}

/// A placeholder display with no other instance of its source is a group
/// of the placeholder's text, so the PDF still claims PDF/UA-1, which a
/// `Formula` without alternate text would lose (#618).
#[test]
fn a_placeholder_display_alone_keeps_pdf_ua_1() {
    let world = placeholder_world(
        "#doc(title: [Lines])\n\nThe line is\n\n#figure(class: \"shown\")[$ y = 3 $]\n",
    );
    let exam = Name::new("exam").unwrap();
    let (pdf, diagnostics) = build_variant(&world, Some(&exam));
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    assert!(String::from_utf8_lossy(&pdf).contains("<pdfuaid:part>1</pdfuaid:part>"));
    let tree = structure_tree(&pdf);
    assert_eq!(
        tree, "Document\n  Title\n  P\n  Div\n    Div\n      P\n",
        "{tree}"
    );
    let leaks = folio::check_leaks(&world, Target::Pdf, Some(&exam), None).unwrap();
    assert!(leaks.is_empty(), "{leaks:#?}");
}

/// The number of a list item that holds only a display, which layout sets
/// beside the display (SPEC §4.5, D-326-1), is the item's `Lbl`, before
/// its `LBody` and outside the `Formula`, whose alternate description
/// would hide it from assistive technology (#407). An item with text has
/// its number, at the start of its text, as its `Lbl` too (#603).
#[test]
fn a_number_beside_a_display_is_the_items_label() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "main.fol",
            "#doc(title: [Forces])\n\n+ An item with text.\n+ $ F = m a $\n",
        )
        .unwrap();
    let (pdf, diagnostics) = build(&world);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    assert!(String::from_utf8_lossy(&pdf).contains("<pdfuaid:part>1</pdfuaid:part>"));
    let tree = structure_tree(&pdf);
    assert!(
        tree.contains("    LI\n      Lbl\n      LBody\n        Formula alt=\"F = m a\"\n"),
        "{tree}"
    );
    assert!(
        tree.contains("    LI\n      Lbl\n      LBody\n        P\n"),
        "{tree}"
    );
}

/// A display that starts nested list items at once has the markers of all
/// of them beside it, in one lead (SPEC §4.5, D-326-1): each marker is its
/// own item's `Lbl`, before the item's `LBody`, not all of them the inner
/// item's (#657): the outer `Lbl` reads "1." and the inner one "(a)".
#[test]
fn nested_markers_beside_a_display_are_each_items_label() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("main.fol", "#doc(title: [Squares])\n\n+ + $ x^2 $\n")
        .unwrap();
    let (pdf, diagnostics) = build(&world);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    assert!(String::from_utf8_lossy(&pdf).contains("<pdfuaid:part>1</pdfuaid:part>"));
    let tree = structure_tree(&pdf);
    assert!(
        tree.contains(
            "    LI\n      Lbl\n      LBody\n        L\n          LI\n            Lbl\n            LBody\n              Formula"
        ),
        "{tree}"
    );
}

/// The floats of the floats corpus, drawn here, at the tops and feet of
/// pages, on later pages and on pages of floats, each keep a `Figure` with
/// its alternate description, in document order, in its section, and no
/// section loses its heading to a float drawn above it (SPEC §7.5, §11.1,
/// #791).
#[test]
fn floats_keep_their_figures_in_document_order() {
    let world = project(&corpus().join("floats"));
    let (pdf, diagnostics) = build_variant(&world, Some(&Name::new("floats").unwrap()));
    assert!(
        diagnostics.iter().all(|d| d.severity != Severity::Error),
        "{diagnostics:#?}"
    );
    let tree = structure_tree(&pdf);
    let figures: Vec<&str> = tree
        .lines()
        .filter_map(|line| line.trim().strip_prefix("Figure alt="))
        .collect();
    assert_eq!(
        figures,
        [
            "\"A short box\"",
            "\"A tall box\"",
            "\"A short box at the top\"",
            "\"A short box at the foot\"",
            "\"A box of middle height\"",
            "\"Another box of middle height\"",
            "\"A box on a page of its own\"",
            "\"A box taller than the top area of a page\"",
            "\"A short box kept where it is written\"",
        ],
        "{tree}"
    );
    // Each section starts with its heading.
    let lines: Vec<&str> = tree.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        if line.trim() == "Sect" {
            assert!(
                lines
                    .get(i + 1)
                    .is_some_and(|next| next.trim().starts_with("H1")),
                "a section without its heading first:\n{tree}"
            );
        }
    }
}

/// An equation's number, set at the end of its line, is read after the
/// `Formula`, in a `P` of its own, not inside it: the formula's alternate
/// description is a reading of its math tree, which would hide the number
/// from assistive technology (SPEC §8.2, §11.1, #658). So is a number
/// beside a display in a list item, after the item's `Lbl` and the formula.
#[test]
fn an_equation_number_is_read_after_its_formula() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    styles = [\"styles/main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("styles/main.fsty", "math { numbering: \"(1)\"; }\n")
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#doc(title: [Forces])\n\n= Newton\n\nThe second law:\n\n$ F = m a $\n\n\
             + $ p = m v $\n\n$ v &= u + a t <eq:v> \\\n  s &= u t <eq:s> $\n\n\
             #grid(column-tracks: (1fr, 1fr))[\n  | Law | $ W = F s $ |\n]\n",
        )
        .unwrap();
    let (pdf, diagnostics) = build(&world);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    assert!(String::from_utf8_lossy(&pdf).contains("<pdfuaid:part>1</pdfuaid:part>"));
    let tree = structure_tree(&pdf);
    assert!(
        tree.contains("    P\n    Formula alt=\"F = m a\"\n    P\n    L\n"),
        "{tree}"
    );
    // In a list item, after the item's `Lbl` and the formula; for a
    // display numbered by line, every number after the formula, in one
    // `P`; in a table's cell, in the cell after the formula.
    assert!(
        tree.contains(
            "      LI\n        Lbl\n        LBody\n          Formula alt=\"p = m v\"\n          P\n\
             \x20   Formula alt=\"v = u + a t; s = u t\"\n    P\n    Table\n"
        ),
        "{tree}"
    );
    assert!(
        tree.ends_with("        TD\n          Formula alt=\"W = F s\"\n"),
        "{tree}"
    );
}

/// The markers of an element that is not a list item, set beside a display
/// that starts it, are read before the formula, in a `P` of their own
/// outside the `Formula` (#407).
#[test]
fn a_marker_beside_a_display_is_read_before_it() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    styles = [\"styles/main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("styles/main.fsty", "law { marker: \"Law:\"; }\n")
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#element law() {\n  kind: block\n  body: blocks\n}\n\n\
             #doc(title: [Forces])\n\n#law[\n  $ F = m a $\n]\n",
        )
        .unwrap();
    let (pdf, diagnostics) = build(&world);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let tree = structure_tree(&pdf);
    assert_eq!(
        tree, "Document\n  Title\n  Div\n    P\n    Formula alt=\"F = m a\"\n",
        "{tree}"
    );
}

/// The structure type of the parent of the first structure element of
/// type `role` (`/S/Formula`) in a written file.
fn parent_role(text: &str, role: &str) -> Option<String> {
    let at = text.find(role)?;
    let start = text[..at].rfind(" obj")?;
    let end = at + text[at..].find("endobj")?;
    let object = &text[start..end];
    let p = object.find("/P ")? + 3;
    let number: String = object[p..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    let header = format!("\n{number} 0 obj");
    let parent = text.find(&header)? + header.len();
    let parent = &text[parent..parent + text[parent..].find("endobj")?];
    let s = parent.find("/S/")? + 3;
    Some(
        parent[s..]
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect(),
    )
}

/// A table that the exam hides keeps its space across pages, its header
/// rows set again as blank space (#634), but nothing of it reaches the
/// exam's PDF: no `Table` in the structure tree, no text for the leak check
/// to find, and the file still claims PDF/UA-1.
#[test]
fn a_hidden_table_reaches_no_pdf() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\nlang = \"en-GB\"\nstyles = [\"paper.fsty\"]\n\n[variants.exam]\ntargets = [\"pdf\"]\n\n[variants.markscheme]\ntargets = [\"pdf\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "paper.fsty",
            "figure { placement: here; }\n@variant exam { figure.h { display: hidden; } }\n",
        )
        .unwrap();
    let mut main = String::from(
        "#doc(title: [Results])\n\nThe results follow.\n\n#figure(class: \"h\")[#grid(column-tracks: (auto, 1fr), header-rows: 1)[\n  #cell[Trial] #cell[Reading]\n",
    );
    for i in 1..=80 {
        let note = if i % 20 == 0 {
            format!("#footnote[Repeated reading {i} after recalibration.]")
        } else {
            String::new()
        };
        main.push_str(&format!(
            "  #cell[Trial {i}] #cell[Measured voltage {i}{note}]\n"
        ));
    }
    main.push_str("]]\n\nAfter the table.\n");
    world.set_source("main.fol", &main).unwrap();

    let exam = Name::new("exam").unwrap();
    let (pdf, diagnostics) = build_variant(&world, Some(&exam));
    let errors: Vec<_> = diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:#?}");
    assert!(String::from_utf8_lossy(&pdf).contains("<pdfuaid:part>1</pdfuaid:part>"));
    let tree = structure_tree(&pdf);
    assert!(!tree.contains("Table"), "{tree}");
    let leaks = folio::check_leaks(&world, Target::Pdf, Some(&exam), None).unwrap();
    assert!(leaks.is_empty(), "{leaks:#?}");

    let markscheme = Name::new("markscheme").unwrap();
    let (pdf, _) = build_variant(&world, Some(&markscheme));
    assert!(structure_tree(&pdf).contains("Table"));
}

/// An empty cell of a table keeps its node, so that the rows have as many
/// columns as each other, as PDF/UA-1 asks (ISO 14289-1, 7.2; #1708); a
/// table that shows nothing at all has none.
#[test]
fn an_empty_cell_keeps_its_node() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\nlang = \"en-GB\"\n\n[variants.notes]\ntargets = [\"pdf\"]\n";
    let notes = Name::new("notes").unwrap();
    let tree = |body: &str| {
        let mut world = World::new(manifest).unwrap();
        world
            .set_source("main.fol", &format!("#doc(title: [Marks])\n\n{body}\n"))
            .unwrap();
        let (pdf, _) = build_variant(&world, Some(&notes));
        assert!(String::from_utf8_lossy(&pdf).contains("<pdfuaid:part>1</pdfuaid:part>"));
        structure_tree(&pdf)
    };

    let shown = tree(
        "#grid(column-tracks: (1fr, 1fr, 1fr))[\n  | Q | M | A |\n  |---|---|---|\n  | 1 | | |\n  | | | |\n]",
    );
    assert_eq!(shown.matches("Table").count(), 1, "{shown}");
    assert_eq!(shown.matches("TR").count(), 3, "{shown}");
    assert_eq!(shown.matches("TH").count(), 3, "{shown}");
    assert_eq!(shown.matches("TD").count(), 6, "{shown}");

    let blank = tree("Some text.\n\n#grid(column-tracks: (1fr, 1fr))[\n  | | |\n  | | |\n]");
    assert!(!blank.contains("Table"), "{blank}");
}

/// A deck's step pages keep the structure of each slide whole and in
/// document order: content that only earlier steps show is tagged on the
/// last page that shows it, and the slide's title and list, drawn on its
/// last step after that, keep their own nodes (SPEC §11.1, #913).
#[test]
fn step_pages_keep_each_slide_in_the_structure() {
    let dir = corpus().join("steps");
    let world = project(&dir);
    let (pdf, _) = build_variant(&world, Some(&Name::new("slides").unwrap()));
    let tree = structure_tree(&pdf);
    // The figure that only step 3 shows is tagged on its page, a copy,
    // before the title and list the last step draws: all keep their
    // nodes, in document order.
    let slide = "\
  Div
    Sect
      H1 \"Projectile motion\"
      L
        LI
          Lbl
          LBody
            P
        LI
          Lbl
          LBody
            P
              Formula alt=\"g\"
      Div
        Div
          P
      P
      P
";
    assert!(tree.contains(slide), "{tree}");
}

/// A table on a slide of several steps keeps the deck's PDF/UA-1 claim: a
/// step page that is a copy is an artifact as a whole, its region drawn
/// in no structure node, so the table is tagged once, on its last step
/// (SPEC §10.4, §11.1, #942).
#[test]
fn a_table_on_a_stepped_slide_keeps_pdf_ua_1() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.slides]\ntargets = [\"pdf\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            "slide-master \"L\" { slide-size: 16:9; }\n",
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#doc(title: [Tables on steps])\n\n#slide[\n  == A table\n\n\
             #grid(column-tracks: (auto, 1fr))[\n    | a | b |\n    |---|---|\n    | 1 | 2 |\n  ]\n\n\
             #uncover(\"2\")[Then this.]\n]\n",
        )
        .unwrap();
    let (pdf, diagnostics) = build_variant(&world, Some(&Name::new("slides").unwrap()));
    assert!(
        !diagnostics.iter().any(|d| d.message.contains("PDF/UA-1")),
        "{diagnostics:#?}"
    );
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("<pdfuaid:part>1</pdfuaid:part>"));
    let tree = structure_tree(&pdf);
    assert_eq!(
        tree.matches("Table").count(),
        1,
        "the table is tagged once: {tree}"
    );
    let table = "\
      Table
        TR
          TH
            P
          TH
            P
        TR
          TD
            P
          TD
            P
";
    assert!(tree.contains(table), "cells in their rows: {tree}");
}

/// A slide set by areas has the structure of the same slide without them,
/// in the order of the source, whatever order its areas are drawn in (SPEC
/// §11.1, §11.3, D-1987-1), with its bookmarks and links.
#[test]
fn a_slide_set_by_areas_has_the_structure_of_one_that_flows() {
    let manifest = "[components]\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\n\
                    edition = \"2027\"\ncompiler = \"0.0.0\"\nlang = \"en\"\n\
                    styles = [\"styles/main.fsty\"]\n\n\
                    [variants.slides]\ntargets = [\"pdf\"]\n";
    // The aside and the foot are drawn before the title and the body.
    let areas = "slide-layout \"L\" { aside: area(66%, 28%, 28%, 56%); \
                 foot: area(6%, 88%, 88%, 8%); title: area(6%, 5%, 88%, 12%); \
                 body: area(6%, 20%, 56%, 66%); }\n";
    // Without a `body` area, the title and the text flow around the others.
    let around = "slide-layout \"L\" { aside: area(66%, 28%, 28%, 56%); \
                  foot: area(6%, 88%, 88%, 8%); }\n";
    // The title is drawn after all else.
    let last = "slide-layout \"L\" { aside: area(66%, 28%, 28%, 56%); \
                foot: area(6%, 88%, 88%, 8%); body: area(6%, 20%, 56%, 66%); \
                title: area(6%, 5%, 88%, 12%); }\n";
    let flows = "slide-layout \"L\" { title: area(6%, 5%, 88%, 10%); \
                 body: area(6%, 16%, 88%, 82%); }\n";
    let sheet = "slide-master \"M\" { slide-size: 16:9; }\n\
                 doc { font-size: 9pt; }\n\
                 heading { slide-role: title; }\n\
                 aside { slide-area: aside; }\n\
                 foot { slide-area: foot; }\n\
                 .cols { columns: 2; }\n\
                 .framed { padding: 6pt; border: 1pt solid black; }\n\
                 figure { placement: here; }\n";
    let aside = "#aside[\n  Beside.\n\n  - Seen\n  - Heard\n]\n\n";
    let foot = "#foot[Below.]\n\n";
    let elements = "#element aside() {\n  kind: block\n  body: blocks\n}\n\n\
                    #element foot() {\n  kind: block\n  body: blocks\n}\n\n";
    let grid = "#grid(header-rows: 1)[\n| a | b |\n|---|---|\n| c | $d$ |\n]\n\n";
    let drawing = "#figure[#draw(unit: 1cm, alt: \"A line.\")[#path((0, 0), (2, 1))]]\
                   [A caption.]\n\n";
    let bodies = [
        (
            "text",
            format!("{aside}= Motion <motion>\n\n{foot}Text.\n\nMore."),
        ),
        (
            "two headings",
            format!("= Motion\n\nText.\n\n{aside}== Speed\n\nMore.\n\n{foot}"),
        ),
        (
            "a heading in an area",
            format!("= Motion\n\n#aside[\n== Speed\n\nBeside.\n]\n\nText.\n\n{foot}"),
        ),
        (
            "lists",
            format!("= Motion\n\n- One\n\n  + Inner\n\n  + Last\n\n- Two\n\n{aside}{foot}Text."),
        ),
        ("a table", format!("= Motion\n\n{foot}{grid}{aside}Text.")),
        (
            "a figure",
            format!("= Motion\n\n{foot}{drawing}{aside}Text."),
        ),
        (
            "formulas",
            format!("= Motion $v$\n\n{aside}$ x = 1 $\n\nLet $y$ be.\n\n{foot}"),
        ),
        (
            "a frame",
            format!("= Motion\n\n#styled(class: \"framed\")[\nText.\n\n- One\n]\n\n{aside}{foot}"),
        ),
        (
            "columns",
            format!(
                "= Motion\n\n{aside}#styled(class: \"cols\")[\nText.\n\n- One\n- Two\n\nMore.\n]\n\nLast.\n\n{foot}"
            ),
        ),
        (
            "links",
            format!(
                "= Motion\n\n{foot}See #link(\"https://example.org\")[a page].\n\n{aside}More."
            ),
        ),
        (
            "a footnote",
            format!("= Motion\n\n{foot}Text#footnote[A note.] goes on.\n\n{aside}More."),
        ),
        (
            "a footnote in an area",
            "= Motion\n\nText.\n\n#aside[Beside#footnote[A note.] it.]\n\nMore.".into(),
        ),
        (
            "steps",
            format!(
                "= Motion\n\nText.\n\n- One\n- Two\n\n#pause\n\n{aside}More.\n\n#only(\"2-\")[{foot}]\n\n#only(\"1\")[Early.]\n\n#uncover(\"3\")[- Third]"
            ),
        ),
        (
            "a step in a list",
            format!("= Motion\n\n{aside}- One\n- #uncover(\"2\")[Two]\n- Three\n\n{foot}"),
        ),
    ];
    let build_with = |layout: &str, body: &str, standard: &str| {
        let mut world = World::new(&format!(
            "{manifest}\n[output]\npdf-standard = \"{standard}\"\n"
        ))
        .unwrap();
        world
            .set_source("styles/main.fsty", &format!("{layout}{sheet}"))
            .unwrap();
        let text = format!(
            "#doc(title: [Areas])\n\n{elements}#slide[\n{body}\n]\n\n#slide[\n= Next\n\n{aside}Then.\n]\n"
        );
        world.set_source("main.fol", &text).unwrap();
        build_variant(&world, Some(&Name::new("slides").unwrap()))
    };
    for standard in ["ua-1", "ua-2"] {
        for (what, body) in &bodies {
            let (pdf, _) = build_with(flows, body, standard);
            let flowing = structure_tree(&pdf);
            assert!(flowing.contains("H1 \"Motion"), "{what}: {flowing}");
            for layout in [areas, around, last] {
                let (set, diagnostics) = build_with(layout, body, standard);
                let wrong: Vec<_> = diagnostics
                    .iter()
                    .filter(|d| d.message.contains("PDF/UA") || d.message.contains("slide-area"))
                    .collect();
                assert!(wrong.is_empty(), "{what}: {wrong:#?}");
                assert_eq!(
                    structure_tree(&set),
                    flowing,
                    "{what}, {standard}, {layout}"
                );
                assert_eq!(
                    outline_tree(&set),
                    outline_tree(&pdf),
                    "{what}, {standard}, {layout}"
                );
            }
        }
    }
}

/// A variant that hides the document's title writes a file without one,
/// as hidden content reaches no output (SPEC §6.4), and so without the
/// claim of PDF/UA-1, and the build says why, at `#doc` (§11.1, #937). A
/// shown title, or no title at all, gives no warning.
#[test]
fn a_hidden_title_drops_pdf_ua_1_with_a_warning() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"main.fsty\"]\n";
    let build_with = |sheet: &str, text: &str| {
        let mut world = World::new(manifest).unwrap();
        world.set_source("main.fsty", sheet).unwrap();
        world.set_source("main.fol", text).unwrap();
        build(&world)
    };
    let titled = "#doc(title: [Projectile motion])\n\nA ball falls.\n";
    let warned = |diagnostics: &[Diagnostic]| {
        diagnostics
            .iter()
            .any(|d| d.message.contains("the document's title is hidden"))
    };
    let (pdf, diagnostics) = build_with("doc > title { display: none; }\n", titled);
    assert!(warned(&diagnostics), "{diagnostics:#?}");
    let text = String::from_utf8_lossy(&pdf);
    assert!(!text.contains("pdfuaid"));
    assert!(
        !text.contains("Projectile motion"),
        "the hidden title reaches no output"
    );

    let (pdf, diagnostics) = build_with("", titled);
    assert!(!warned(&diagnostics), "{diagnostics:#?}");
    assert!(String::from_utf8_lossy(&pdf).contains("<pdfuaid:part>1</pdfuaid:part>"));

    for text in [
        "A ball falls.\n",
        "#doc(title: none)\n\nA ball falls.\n",
        "#doc(title: [])\n\nA ball falls.\n",
        "#doc(subject: \"Physics\")\n\nA ball falls.\n",
    ] {
        let (_, diagnostics) = build_with("", text);
        assert!(!warned(&diagnostics), "{text:?}: {diagnostics:#?}");
    }
}

/// A figure anchored after a paragraph that runs from a set's first
/// column into its second floats to the top of the second, above the rest
/// of that paragraph, and is read where it is drawn, as a reader copies
/// the page: after the first column's last line and before the second
/// column's first (#1127).
#[test]
fn a_float_in_a_containers_column_is_read_where_it_is_drawn() {
    let manifest = "[components]\nunits = {}\nexam = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "main.fsty",
            "page { page-size: A5; }\n.two { columns: 2; column-fill: auto; }\n\
             figure.top { placement: top; min-height: 20mm; }\n",
        )
        .unwrap();
    // Words that each occur once, so that a line's text is found once.
    let words = |seed: usize, n: usize| {
        (0..n)
            .map(|i| format!("w{}", seed * 1000 + i))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let main = format!(
        "#element set() {{\n  kind: block\n  body: blocks\n}}\n\n#set(class: \"two\")[\n\
         Start {}\n\n#figure(class: \"top\")[][Caption of the figure]\n\nLong {} End.\n]\n",
        words(0, 330),
        words(1, 60)
    );
    world.set_source("main.fol", &main).unwrap();
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    // The runs of the first page with where they stand.
    fn walk(fragment: &Fragment, at: Point, out: &mut Vec<(Point, String)>) {
        for (pos, item) in fragment.items.iter() {
            let p = Point::new(at.x + pos.x, at.y + pos.y);
            match item {
                FragmentItem::Group(group) => walk(group, p, out),
                FragmentItem::Text(run) => out.push((p, run.text.to_string())),
                _ => {}
            }
        }
    }
    // The page the figure is on, and its runs with where they stand.
    let (page, mut runs) = pages
        .pages
        .iter()
        .enumerate()
        .find_map(|(i, page)| {
            let mut runs = Vec::new();
            walk(&page.fragment, Point::zero(), &mut runs);
            runs.iter()
                .any(|(_, t)| t.contains("Caption"))
                .then_some((i, runs))
        })
        .unwrap();
    runs.retain(|(_, t)| !t.trim().is_empty());
    let caption = runs.iter().find(|(_, t)| t.contains("Caption")).unwrap().0;
    // The figure tops the second column.
    let middle = pages.pages[page].fragment.size.width / 2.0;
    assert!(caption.x > middle, "{caption:?}");
    let first_column_last = runs
        .iter()
        .filter(|(p, t)| p.x < middle && t.len() > 3)
        .max_by(|a, b| a.0.y.to_pt().total_cmp(&b.0.y.to_pt()))
        .unwrap();
    let second_column_first = runs
        .iter()
        .filter(|(p, t)| p.x > middle && t.len() > 3 && !t.contains("Caption"))
        .min_by(|a, b| a.0.y.to_pt().total_cmp(&b.0.y.to_pt()))
        .unwrap();
    let text = expected_text(&world, None);
    let at = |needle: &str| {
        text.find(needle)
            .unwrap_or_else(|| panic!("{needle:?} in {text}"))
    };
    assert!(at(first_column_last.1.trim()) < at("Caption of the figure"));
    assert!(
        at("Caption of the figure") < at(second_column_first.1.trim()),
        "{text}"
    );
    assert_eq!(text.matches("Caption of the figure").count(), 1);
}

/// The outline of a PDF as an indented list of its bookmarks' titles, two
/// spaces a level, in order.
fn outline_tree(pdf: &[u8]) -> String {
    let text = String::from_utf8_lossy(pdf);
    let mut objects: HashMap<u32, &str> = HashMap::new();
    let mut rest: &str = &text;
    while let Some(at) = rest.find(" 0 obj") {
        let number = rest[..at]
            .rsplit(|c: char| !c.is_ascii_digit())
            .next()
            .and_then(|n| n.parse().ok());
        let body = &rest[at + 6..];
        let end = body.find("endobj").unwrap_or(body.len());
        if let Some(number) = number {
            objects.insert(number, &body[..end]);
        }
        rest = &body[end..];
    }
    // The object a key of a dictionary refers to.
    let reference = |dict: &str, key: &str| -> Option<u32> {
        let at = dict.find(key)? + key.len();
        dict[at..].trim_start().split(' ').next()?.parse().ok()
    };
    let title = |dict: &str| -> String {
        let at = dict.find("/Title(").expect("a title") + 7;
        let mut out = String::new();
        let mut chars = dict[at..].chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => out.extend(chars.next()),
                ')' => break,
                c => out.push(c),
            }
        }
        out
    };
    fn walk(
        first: Option<u32>,
        depth: usize,
        objects: &HashMap<u32, &str>,
        reference: &dyn Fn(&str, &str) -> Option<u32>,
        title: &dyn Fn(&str) -> String,
        out: &mut String,
    ) {
        let mut next = first;
        while let Some(number) = next {
            let dict = objects[&number];
            out.push_str(&"  ".repeat(depth));
            out.push_str(&title(dict));
            out.push('\n');
            walk(
                reference(dict, "/First"),
                depth + 1,
                objects,
                reference,
                title,
                out,
            );
            next = reference(dict, "/Next");
        }
    }
    let root = objects
        .values()
        .find(|dict| dict.contains("/Type/Outlines"))
        .expect("an outline");
    let mut out = String::new();
    walk(
        reference(root, "/First"),
        0,
        &objects,
        &reference,
        &title,
        &mut out,
    );
    out
}

/// A deck's bookmarks are grouped by its deck sections (SPEC §11.1,
/// §11.3, #1016): a section whose heading is on no slide is a bookmark of
/// its own, holding its slides' bookmarks, and its slides' headings are
/// still `H1`, as no heading of the section is on the pages, so the PDF
/// keeps its PDF/UA-1 claim; a section-header slide's heading is its
/// section's bookmark, with its slides' below it.
#[test]
fn deck_sections_group_the_bookmarks() {
    let world = project(&corpus().join("lesson"));
    let (pdf, _) = build_variant(&world, Some(&Name::new("slides").unwrap()));
    assert!(String::from_utf8_lossy(&pdf).contains("<pdfuaid:part>1</pdfuaid:part>"));
    let outline = outline_tree(&pdf);
    assert!(
        outline.starts_with(
            "Projectile motion\nGetting started\n  Starter\n  Learning objectives\n\
             The theory\n  Two independent motions\n"
        ),
        "{outline}"
    );
    assert!(outline.contains("Review\n  Common mistakes\n"), "{outline}");
    let tree = structure_tree(&pdf);
    assert!(!tree.contains("H2"), "{tree}");

    let world = project(&corpus().join("slides"));
    let (pdf, _) = build_variant(&world, Some(&Name::new("slides").unwrap()));
    assert!(String::from_utf8_lossy(&pdf).contains("<pdfuaid:part>1</pdfuaid:part>"));
    assert_eq!(
        outline_tree(&pdf),
        "Kinematics\n  Velocity\n  Acceleration\n  Summary\n"
    );

    // A section's title reads as its heading does: its formula by its
    // reading and its image by its `alt` text, without its notes.
    let world = world_with_wave(
        "#doc(title: [Deck])\n\n#slide[= Opening]\n\n\
         = Energy $E = m c^2$#footnote[See chapter 3.]\n\n#slide[== Work]\n\n\
         == Power\n\n#slide[=== Rate]\n\n\
         = #image(\"wave.svg\", alt: \"A wave\")\n\n== Sound\n\n#slide[=== Pitch]\n",
    );
    let (pdf, _) = build(&world);
    assert!(String::from_utf8_lossy(&pdf).contains("<pdfuaid:part>1</pdfuaid:part>"));
    assert_eq!(
        outline_tree(&pdf),
        "Opening\nEnergy E = m c^2\n  Work\n  Power\n    Rate\nA wave\n  Sound\n    Pitch\n"
    );
}
