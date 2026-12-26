//! The typing fast path (SPEC §12.4, #147): which edits it takes, and that
//! the page it sets is the page the full compile lays out.

use folio::typing::{Slow, TypedPage, Typist};
use folio::{Fragment, FragmentItem, SourceRef, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"main.fsty\"]\n";

const SHEET: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                     margin-inner: 15mm; margin-outer: 15mm; }\n\
                     doc { font: \"Source Serif 4\"; font-size: 11pt; }\n\
                     heading { keep-with-next: true; }\n";

/// A document of sections, each a heading and paragraphs, over several
/// pages.
fn document(sections: usize) -> String {
    let mut out = String::new();
    for s in 0..sections {
        out.push_str(&format!("= Section {s}\n\n"));
        for p in 0..3 {
            for w in 0..10 {
                out.push_str(&format!(
                    "Sentence {w} of paragraph {p} in section {s} says little. "
                ));
            }
            out.push_str("\n\n");
        }
    }
    out
}

/// A fragment without the sources and instances its boxes and glyphs name:
/// what the page shows. The full compile numbers the edited file's nodes
/// anew, which the fast path cannot foresee.
fn shown(fragment: &Fragment) -> Fragment {
    let mut out = fragment.clone();
    out.source = SourceRef::DETACHED;
    out.instance = 0;
    for (_, item) in out.items.make_mut() {
        match item {
            FragmentItem::Group(group) => *group = shown(group),
            FragmentItem::Text(run) => {
                run.instances = Default::default();
                for glyph in run.glyphs.make_mut() {
                    glyph.source = (SourceRef::DETACHED, glyph.source.1.clone());
                }
            }
            _ => {}
        }
    }
    out
}

/// Where two fragments first differ, as a path of item indices and what
/// differs there.
fn difference(a: &Fragment, b: &Fragment, path: &str) -> Option<String> {
    let near = |x: folio::Abs, y: folio::Abs| (x - y).to_pt().abs() < 1e-9;
    let near_at = |p: &folio::Point, q: &folio::Point| near(p.x, q.x) && near(p.y, q.y);
    if !near(a.size.width, b.size.width)
        || !near(a.size.height, b.size.height)
        || a.source != b.source
        || a.instance != b.instance
    {
        return Some(format!(
            "{path}: box {:?} {:?} vs {:?} {:?}",
            a.size, a.source, b.size, b.source
        ));
    }
    if !near(a.first_baseline, b.first_baseline) || !near(a.last_baseline, b.last_baseline) {
        return Some(format!(
            "{path}: baselines {:?}..{:?} vs {:?}..{:?}",
            a.first_baseline, a.last_baseline, b.first_baseline, b.last_baseline
        ));
    }
    for (i, ((pa, ia), (pb, ib))) in a.items.iter().zip(&b.items).enumerate() {
        if !near_at(pa, pb) {
            return Some(format!("{path}/{i}: at {pa:?} vs {pb:?}"));
        }
        match (ia, ib) {
            (FragmentItem::Group(x), FragmentItem::Group(y)) => {
                if let Some(d) = difference(x, y, &format!("{path}/{i}")) {
                    return Some(d);
                }
            }
            (FragmentItem::Text(x), FragmentItem::Text(y)) if x != y => {
                let glyph = x.glyphs.iter().zip(&y.glyphs).position(|(g, h)| g != h);
                return Some(format!(
                    "{path}/{i}: run {:?} vs {:?}, first glyph differing {glyph:?}: {:?} vs {:?}",
                    x.text,
                    y.text,
                    glyph.map(|g| &x.glyphs[g]),
                    glyph.map(|g| &y.glyphs[g]),
                ));
            }
            (x, y) if x != y => return Some(format!("{path}/{i}: {x:?} vs {y:?}")),
            _ => {}
        }
    }
    (a.items.len() != b.items.len())
        .then(|| format!("{path}: {} items vs {}", a.items.len(), b.items.len()))
}

fn world(main: &str) -> World {
    let mut world = World::builder().build(MANIFEST, None).unwrap();
    world.set_source("main.fol", main).unwrap();
    world.set_source("main.fsty", SHEET).unwrap();
    world
}

/// A world laid out, with a typist settled on it.
fn settled(main: &str) -> (World, Typist) {
    let world = world(main);
    let mut typist = Typist::new(Target::Pdf, None);
    assert!(typist.settle(&world).unwrap());
    (world, typist)
}

fn edit(
    world: &mut World,
    typist: &mut Typist,
    range: std::ops::Range<usize>,
    with: &str,
) -> Result<TypedPage, Slow> {
    typist
        .edit(world, "main.fol", range, with, &Stopped)
        .unwrap()
}

/// A clock that never moves, so that total fit always finishes: a test
/// run beside others may take longer than the typing budget.
struct Stopped;

impl folio::layout::Clock for Stopped {
    fn now(&self) -> std::time::Duration {
        std::time::Duration::ZERO
    }
}

/// Where `needle` starts in the world's main source.
fn find(world: &World, needle: &str) -> usize {
    world
        .source("main.fol")
        .unwrap()
        .text()
        .find(needle)
        .expect("in the source")
}

#[test]
fn typing_a_sentence_sets_the_page_the_full_compile_sets() {
    let (mut world, mut typist) = settled(&document(6));
    let mut at = find(&world, "Sentence 3 of paragraph 1 in section 0");
    let mut fast = 0;
    for c in "Short words go in here. ".chars() {
        let mut buf = [0; 4];
        let typed = edit(&mut world, &mut typist, at..at, c.encode_utf8(&mut buf));
        at += c.len_utf8();
        let page = typed.unwrap_or_else(|why| panic!("{c:?} took the full path: {why:?}"));
        fast += 1;
        let full = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
        if let Some(d) = difference(
            &shown(&page.fragment),
            &shown(&full.pages[page.index].fragment),
            "",
        ) {
            panic!("after {c:?}, the fast page differs from the full compile's: {d}");
        }
        assert!(page.optimal);
        // The host settles on the full compile once it has it.
        assert!(typist.settle(&world).unwrap());
    }
    assert_eq!(fast, 24);
}

/// Lines that end inside a ligature are as wide on the fast page as on the
/// full compile's (#2114).
#[test]
fn typing_beside_a_divided_ligature_sets_the_full_page() {
    let words = "An efficient office finds the coefficient sufficient for different effects. ";
    let (mut world, mut typist) = settled(&format!("{}\n", words.repeat(5)));
    let mut at = find(&world, "office finds");
    let mut divided = 0;
    for c in "a few more words of it ".chars() {
        let mut buf = [0; 4];
        let page = edit(&mut world, &mut typist, at..at, c.encode_utf8(&mut buf))
            .unwrap_or_else(|why| panic!("{c:?} took the full path: {why:?}"));
        at += c.len_utf8();
        let full = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
        let (fast, full) = (
            shown(&page.fragment),
            shown(&full.pages[page.index].fragment),
        );
        assert_eq!(difference(&fast, &full, ""), None, "after {c:?}");
        let text = folio::text(&world, Target::Pdf, None).unwrap().unwrap();
        let text = text.paragraphs[0].shaped.text();
        let lines = folio::lines(&world, Target::Pdf, None).unwrap().unwrap();
        divided += (lines.paragraphs[0].lines.iter())
            .filter(|l| l.hyphen && text[..l.content_end].ends_with('f'))
            .count();
        assert!(typist.settle(&world).unwrap());
    }
    assert!(divided > 0, "no line ends inside a ligature");
}

#[test]
fn keystrokes_chain_without_settling() {
    let (mut world, mut typist) = settled(&document(4));
    let mut at = find(&world, "Sentence 5 of paragraph 2 in section 1");
    for c in "abc def".chars() {
        let mut buf = [0; 4];
        let typed = edit(&mut world, &mut typist, at..at, c.encode_utf8(&mut buf));
        assert!(typed.is_ok(), "{c:?}: {:?}", typed.err());
        at += c.len_utf8();
    }
    // Deleting what was typed, a character at a time.
    for _ in 0..7 {
        let typed = edit(&mut world, &mut typist, at - 1..at, "");
        assert!(typed.is_ok(), "{:?}", typed.err());
        at -= 1;
    }
    let typed = edit(&mut world, &mut typist, at..at, "x");
    let page = typed.unwrap();
    let full = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    if let Some(d) = difference(
        &shown(&page.fragment),
        &shown(&full.pages[page.index].fragment),
        "",
    ) {
        panic!("the fast page differs from the full compile's: {d}");
    }
}

#[test]
fn markup_takes_the_full_path() {
    let (mut world, mut typist) = settled(&document(2));
    let at = find(&world, "Sentence 3 of paragraph 1");
    let typed = edit(&mut world, &mut typist, at..at, "*");
    assert_eq!(typed.unwrap_err(), Slow::Markup);
    // Unsettled until the host settles again.
    let typed = edit(&mut world, &mut typist, at..at, "a");
    assert_eq!(typed.unwrap_err(), Slow::Unsettled);
    assert!(typist.settle(&world).unwrap());
    let typed = edit(&mut world, &mut typist, at..at, "\n");
    assert_eq!(typed.unwrap_err(), Slow::Markup);
}

#[test]
fn headings_are_read_by_running_marks() {
    let (mut world, mut typist) = settled(&document(2));
    let at = find(&world, "Section 1");
    let typed = edit(&mut world, &mut typist, at..at, "A");
    assert_eq!(typed.unwrap_err(), Slow::Read);
}

#[test]
fn an_edit_made_another_way_makes_the_typist_stale() {
    let (mut world, mut typist) = settled(&document(2));
    let at = find(&world, "Sentence 3 of paragraph 1");
    world.edit_source("main.fol", at..at, "b").unwrap();
    let typed = edit(&mut world, &mut typist, at..at, "a");
    assert_eq!(typed.unwrap_err(), Slow::Stale);
}

const MORE: &str = "Many more words are typed here so that the paragraph needs another line. ";

#[test]
fn a_paragraph_that_gains_a_line_pushes_its_page_down() {
    // The last page has room below its text.
    let (mut world, mut typist) = settled(&document(4));
    let at = find(&world, "Sentence 9 of paragraph 1 in section 3");
    let before = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let page = edit(&mut world, &mut typist, at..at, MORE).unwrap();
    assert_eq!(page.index, before.pages.len() - 1);
    assert_ne!(
        shown(&page.fragment),
        shown(&before.pages[page.index].fragment)
    );
    let full = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    if let Some(d) = difference(
        &shown(&page.fragment),
        &shown(&full.pages[page.index].fragment),
        "",
    ) {
        panic!("the fast page differs from the full compile's: {d}");
    }
}

#[test]
fn a_line_gained_on_a_full_page_takes_the_full_path() {
    // Every page but the last is full: the line would go to the next.
    let (mut world, mut typist) = settled(&document(4));
    let at = find(&world, "Sentence 9 of paragraph 0 in section 1");
    let typed = edit(&mut world, &mut typist, at..at, MORE);
    assert!(matches!(typed, Err(Slow::Layout)), "{typed:?}");
}

#[test]
fn notes_stay_at_the_foot_when_a_line_is_gained() {
    let source = "= Notes\n\nA first paragraph says little.#footnote[A note at the foot.] It goes on.\n\n\
                  A second paragraph says little more than the first.\n\n\
                  A third paragraph closes the page.\n";
    let (mut world, mut typist) = settled(source);
    let at = find(&world, "A second paragraph");
    let page = edit(&mut world, &mut typist, at..at, MORE).unwrap();
    let full = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    if let Some(d) = difference(
        &shown(&page.fragment),
        &shown(&full.pages[page.index].fragment),
        "",
    ) {
        panic!("the fast page differs from the full compile's: {d}");
    }
}

#[test]
fn type_text_leaves_the_world_to_commit() {
    let (mut world, mut typist) = settled(&document(2));
    let at = find(&world, "Sentence 3 of paragraph 1");
    let before = world.source("main.fol").unwrap().text().to_owned();
    let typed = typist
        .type_text(&world, "main.fol", at..at, "z", &Stopped)
        .unwrap();
    assert!(typed.page.is_ok());
    assert_eq!(world.source("main.fol").unwrap().text(), before);
    let range = typist.commit(&mut world, typed).unwrap();
    assert_eq!(range, Some(at..at + 1));
    assert_eq!(&world.source("main.fol").unwrap().text()[at..at + 1], "z");
    // The next keystroke goes on from the committed edit.
    assert!(edit(&mut world, &mut typist, at + 1..at + 1, "y").is_ok());
}

#[test]
fn a_commit_after_another_edit_makes_nothing() {
    let (mut world, mut typist) = settled(&document(2));
    let at = find(&world, "Sentence 3 of paragraph 1");
    let typed = typist
        .type_text(&world, "main.fol", at..at, "z", &Stopped)
        .unwrap();
    // An edit before the keystroke's place moves the text it was read in.
    world.edit_source("main.fol", 0..0, "Before.\n\n").unwrap();
    let before = world.source("main.fol").unwrap().text().to_owned();
    assert_eq!(typist.commit(&mut world, typed).unwrap(), None);
    assert_eq!(world.source("main.fol").unwrap().text(), before);
    assert!(!typist.is_settled());
}

/// A clock on which every reading is a second after the one before: a
/// deadline has passed by the time it is checked.
struct Late(std::sync::atomic::AtomicU64);

impl folio::layout::Clock for Late {
    fn now(&self) -> std::time::Duration {
        let n = self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::time::Duration::from_secs(n)
    }
}

#[test]
fn a_paragraph_past_the_budget_is_broken_greedily() {
    let (mut world, mut typist) = settled(&document(2));
    let at = find(&world, "Sentence 3 of paragraph 1");
    let page = typist
        .edit(
            &mut world,
            "main.fol",
            at..at,
            "q",
            &Late(Default::default()),
        )
        .unwrap()
        .unwrap();
    assert!(!page.optimal);
    // The full compile breaks it by total fit, as export does.
    assert!(typist.settle(&world).unwrap());
    let full = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    assert!(!full.pages[page.index].lines.is_empty());
}

#[test]
fn closures_text_shown_twice_takes_the_full_path() {
    let main = "#let twice = [Repeated words here.]\n\n#twice\n\n#twice\n";
    let (mut world, mut typist) = settled(main);
    let at = find(&world, "words");
    assert_eq!(
        edit(&mut world, &mut typist, at..at, "x").unwrap_err(),
        Slow::NotOneParagraph
    );
}

#[test]
fn a_space_new_at_the_end_of_a_paragraph_takes_the_full_path() {
    let (mut world, mut typist) = settled("= Section\n\nOne two three\n\nFour five.\n");
    let at = find(&world, "three") + "three".len();
    assert!(edit(&mut world, &mut typist, at..at, "s").is_ok());
    // The paragraph would drop a space at its end; the full compile does.
    let typed = edit(&mut world, &mut typist, at + 1..at + 1, " ");
    assert_eq!(typed.unwrap_err(), Slow::Markup);
}

#[test]
fn a_cell_that_gains_lines_takes_the_full_path() {
    let source = "= Section\n\nBefore the table.\n\n#grid(column-tracks: (3cm, 3cm))[\n| Short text | Other |\n]\n\nAfter the table.\n";
    let (mut world, mut typist) = settled(source);
    let at = find(&world, "Short text") + "Short".len();
    let typed = edit(
        &mut world,
        &mut typist,
        at..at,
        " and many more words that need lines",
    );
    assert!(typed.is_err(), "{:?}", typed.map(|p| p.index));
}

#[test]
fn the_page_names_the_nodes_a_reparse_numbered_anew() {
    let source = "= Section\n\nA paragraph before says little.\n\nSome *bold* words and _more_ words.\n\nAfter.\n";
    let (mut world, mut typist) = settled(source);
    let at = find(&world, "words and");
    let bold = find(&world, "old*");
    for (place, c) in [
        (at, "x"),
        (at + 1, "y"),
        (bold, "e"),
        (at + 3, " "),
        (at + 4, "z"),
    ] {
        let page = edit(&mut world, &mut typist, place..place, c).unwrap();
        let full = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
        // Sources and all: the page's span map is the full compile's.
        if let Some(d) = difference(&page.fragment, &full.pages[page.index].fragment, "") {
            panic!("after {c:?}, the fast page differs from the full compile's: {d}");
        }
    }
    // A keystroke in the paragraph before, renumbered by the reparses,
    // still takes the fast path.
    let at = find(&world, "says little");
    assert!(edit(&mut world, &mut typist, at..at, "e").is_ok());
}

#[test]
fn the_acceptance_exams_paragraphs_take_the_fast_path() {
    // Its questions and parts are set through render templates, whose
    // boxes and cells hold their paragraphs.
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/acceptance");
    let mut loader = folio::loader::Loader::new(&dir).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    let exam = folio::Name::new("exam").unwrap();
    let mut typist = Typist::new(Target::Pdf, Some(exam.clone()));
    assert!(typist.settle(&world).unwrap());
    // A space typed before the punctuation after a word splits its node,
    // and the next character, typed without a layout between, merges them
    // again.
    for (place, len) in [("shown in brackets", 17), ("rides along a straight", 22)] {
        let at = find(&world, place) + len;
        for (i, c) in [" ", "q"].into_iter().enumerate() {
            let page = edit(&mut world, &mut typist, at + i..at + i, c)
                .unwrap_or_else(|why| panic!("{c:?} after {place:?}: {why:?}"));
            let full = folio::pages(&world, Target::Pdf, Some(&exam))
                .unwrap()
                .unwrap();
            if let Some(d) = difference(&page.fragment, &full.pages[page.index].fragment, "") {
                panic!("after {c:?} after {place:?}, the fast page differs: {d}");
            }
        }
        // A space typed again, and both taken out, so the places below read
        // as written: deleting nodes keeps the full compile's page too.
        assert!(typist.settle(&world).unwrap());
        for (range, with) in [(at + 1..at + 1, " "), (at..at + 3, "")] {
            if let Ok(page) = edit(&mut world, &mut typist, range, with) {
                let full = folio::pages(&world, Target::Pdf, Some(&exam))
                    .unwrap()
                    .unwrap();
                if let Some(d) = difference(&page.fragment, &full.pages[page.index].fragment, "") {
                    panic!("after deleting after {place:?}, the fast page differs: {d}");
                }
            }
        }
        assert!(typist.settle(&world).unwrap());
    }
    for place in [
        "shown in brackets",
        "rides along a straight",
        "Show that she travels",
        "written in terms",
    ] {
        let at = find(&world, place) + place.len();
        let typed = typist
            .type_text(&world, "main.fol", at..at, " quickly", &Stopped)
            .unwrap();
        let page = typed
            .page
            .clone()
            .unwrap_or_else(|why| panic!("after {place:?}: {why:?}"));
        // The page's caret stops, before the edit is made and after.
        let caret = typist.caret(&world, &typed).expect("a caret map").to_json();
        typist.commit(&mut world, typed.clone()).unwrap();
        assert_eq!(typist.caret(&world, &typed).unwrap().to_json(), caret);
        let full = folio::pages(&world, Target::Pdf, Some(&exam))
            .unwrap()
            .unwrap();
        let full_page = &full.pages[page.index].fragment;
        if let Some(d) = difference(&page.fragment, full_page, "") {
            panic!("after {place:?}, the fast page differs from the full compile's: {d}");
        }
        let fonts = folio::fonts(&world).unwrap();
        let bodies =
            folio::caret::Bodies::new(&world, Target::Pdf, Some(&exam), None, false).unwrap();
        let full_caret =
            folio::caret::CaretMap::with_bodies(&world, &[full_page], &fonts, &bodies).to_json();
        assert_eq!(caret, full_caret, "after {place:?}, the caret stops differ");
        assert!(typist.settle(&world).unwrap());
    }
    // A space typed inside a word splits its node: the page is still the
    // full compile's.
    for (place, at) in [
        ("shown in brackets", 2),
        ("rides along a straight", 2),
        ("written in terms", 2),
    ] {
        let at = find(&world, place) + at;
        let page = edit(&mut world, &mut typist, at..at, " ")
            .unwrap_or_else(|why| panic!("a space in {place:?}: {why:?}"));
        let full = folio::pages(&world, Target::Pdf, Some(&exam))
            .unwrap()
            .unwrap();
        if let Some(d) = difference(&page.fragment, &full.pages[page.index].fragment, "") {
            panic!("after a space in {place:?}, the fast page differs: {d}");
        }
        typist.settle(&world).unwrap();
    }
}

#[test]
fn a_space_typed_inside_a_word_keeps_the_full_compiles_page() {
    // The space splits the word's node in two.
    let source = "= Section\n\nA paragraph before says little.\n\nSome *bold* words and _more_ words.\n\nAfter.\n";
    for word in ["Some", "paragraph", "little", "After", "more"] {
        let (mut world, mut typist) = settled(source);
        let at = find(&world, word) + 1;
        let page = edit(&mut world, &mut typist, at..at, " ")
            .unwrap_or_else(|why| panic!("in {word:?}: {why:?}"));
        let full = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
        if let Some(d) = difference(&page.fragment, &full.pages[page.index].fragment, "") {
            panic!("after a space in {word:?}, the fast page differs: {d}");
        }
    }
}

#[test]
fn the_flow_ends_above_the_footnotes_separator_not_another_shape() {
    use folio::{Abs, Point};
    use folio_component::{Color, Path, Shape};
    let source = "A first paragraph says little.#footnote[A note at the foot.] It goes on.\n\n\
                  A second paragraph says little more than the first.\n";
    let world = world(source);
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let page = pages.pages[0].clone();
    let end = folio_core::layout::typing::flow_end(&page).unwrap();
    assert!(end > Abs::zero());
    // A shape in the body above the flow, such as a background or a rule,
    // is not the separator: the flow still ends where it did.
    let mut shaped = page.clone();
    for (_, item) in shaped.fragment.items.make_mut() {
        if let FragmentItem::Group(body) = item {
            let rect = Shape::filled(Path::rect(Abs::pt(40.0), Abs::pt(4.0)), Color::BLACK);
            let mut items = vec![(
                Point::zero(),
                FragmentItem::shape(rect, SourceRef::DETACHED),
            )];
            items.extend(body.items.iter().cloned());
            body.items = items.into_iter().collect();
        }
    }
    assert_eq!(folio_core::layout::typing::flow_end(&shaped), Some(end));
}

#[test]
fn typing_in_an_item_with_a_hanging_number_sets_the_full_compiles_page() {
    let mut world = world(
        "+ A ball is thrown upwards from the edge of a cliff and lands in the sea.\n\
         + Two\n",
    );
    world
        .set_source(
            "main.fsty",
            &format!("{SHEET}enum-item {{ marker-position: hanging 20pt; }}\n"),
        )
        .unwrap();
    let mut typist = Typist::new(Target::Pdf, None);
    assert!(typist.settle(&world).unwrap());
    let mut at = find(&world, "lands");
    for c in "softly ".chars() {
        let mut buf = [0; 4];
        let typed = edit(&mut world, &mut typist, at..at, c.encode_utf8(&mut buf));
        at += c.len_utf8();
        let page = typed.unwrap_or_else(|why| panic!("{c:?} took the full path: {why:?}"));
        let full = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
        if let Some(d) = difference(
            &shown(&page.fragment),
            &shown(&full.pages[page.index].fragment),
            "",
        ) {
            panic!("after {c:?}, the fast page differs from the full compile's: {d}");
        }
        assert!(typist.settle(&world).unwrap());
    }
}
