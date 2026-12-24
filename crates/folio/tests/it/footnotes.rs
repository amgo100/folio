//! Footnotes (SPEC §7.8) through the whole pipeline: the marker at the
//! anchor, the note at the foot of the anchor's page, notes that continue
//! on the next page, numbering through the document, per section and per
//! page, symbols, the warning for a note that cannot be placed, the page
//! cache, and the PDF structure.

use folio::{Diagnostic, Fragment, FragmentItem, Page, Pages, Resolution, Target, Text, World};
use folio_component::Location;

/// A6-sized pages: a body of about 81mm by 124mm.
const PAGE: &str = "page { page-size: 105mm 148mm; margin-top: 12mm; margin-bottom: 12mm; \
                    margin-inner: 12mm; margin-outer: 12mm; }\n";

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("styles/main.fsty", &format!("{PAGE}{style}"))
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn pages(world: &World) -> Pages {
    folio::pages(world, Target::Pdf, None).unwrap().unwrap()
}

fn text(world: &World) -> Text {
    folio::text(world, Target::Pdf, None).unwrap().unwrap()
}

fn resolution(world: &World) -> Resolution {
    folio::resolve(world, Target::Pdf, None).unwrap().unwrap()
}

fn diagnostics(world: &World) -> Vec<Diagnostic> {
    folio::compile(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .to_vec()
}

const WORDS: &[&str] = &[
    "force", "energy", "momentum", "the", "of", "a", "field", "charge", "is", "and", "wave",
    "particle", "mass", "velocity", "in", "gravity", "with", "light", "to", "measured",
];

/// A sentence of `words` words, the same for the same seed.
fn prose(seed: usize, words: usize) -> String {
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

/// Paragraphs of prose, each with a footnote of `note` words after its
/// `at`th word.
fn noted(paragraphs: usize, words: usize, at: usize, note: usize) -> String {
    let mut out = String::new();
    for p in 0..paragraphs {
        let body = prose(p, words);
        let mut parts: Vec<&str> = body.split(' ').collect();
        let tail = parts.split_off(at.min(parts.len()));
        let footnote = format!("#footnote[{}]", prose(100 + p, note));
        out.push_str(&format!(
            "{}{footnote} {}\n\n",
            parts.join(" "),
            tail.join(" ")
        ));
    }
    out
}

/// Whether a fragment or a fragment inside it is a box of `location`.
fn shows(fragment: &Fragment, location: Location) -> bool {
    fragment.location() == location
        || fragment.items.iter().any(|(_, item)| match item {
            FragmentItem::Group(group) => shows(group, location),
            _ => false,
        })
}

/// The pages, by index, with a box of `location`.
fn pages_showing(pages: &Pages, location: Location) -> Vec<usize> {
    pages
        .pages
        .iter()
        .enumerate()
        .filter(|(_, page)| shows(&page.fragment, location))
        .map(|(i, _)| i)
        .collect()
}

/// The footnotes of a build: each note's location and the page its
/// anchor's line is on.
fn anchors(world: &World) -> Vec<(Location, usize)> {
    let text = text(world);
    let lines = folio::lines(world, Target::Pdf, None).unwrap().unwrap();
    let pages = pages(world);
    let mut out = Vec::new();
    for (p, paragraph) in text.paragraphs.iter().enumerate() {
        for anchor in &paragraph.notes {
            let line = lines.paragraphs[p]
                .lines
                .iter()
                .position(|l| l.range.contains(&anchor.range.start))
                .expect("the anchor is on a line");
            let page = pages
                .pages
                .iter()
                .position(|page: &Page| {
                    page.lines
                        .iter()
                        .any(|l| l.paragraph == p && l.line == line)
                })
                .expect("the anchor's line is on a page");
            out.push((text.notes[anchor.note].location, page));
        }
    }
    out
}

/// The numbers of the footnotes, in document order.
fn numbers(world: &World) -> Vec<String> {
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

#[test]
fn a_note_is_set_at_the_foot_of_its_anchors_page() {
    let world = world(
        "",
        "A ball is thrown.#footnote[Air resistance is negligible.] It falls.\n",
    );
    let text = text(&world);
    // The marker stands at the anchor; the note's text is a paragraph of
    // its own, after its number.
    assert_eq!(
        text.paragraphs[0].shaped.text(),
        "A ball is thrown.1 It falls."
    );
    assert_eq!(
        text.paragraphs[1].shaped.text(),
        "1\u{a0}Air resistance is negligible."
    );
    assert_eq!(text.notes.len(), 1);
    let pages = pages(&world);
    assert_eq!(pages.pages.len(), 1);
    let note = text.notes[0].location;
    assert_eq!(pages.pages_of(&[note]), [Some(0)]);
    // At the foot of the body: below the paragraph, near the bottom.
    let body = match &pages.pages[0].fragment.items[0].1 {
        FragmentItem::Group(body) => body,
        _ => panic!("a page holds its body"),
    };
    let mut tops = Vec::new();
    find(body, note, folio::Point::zero(), &mut tops);
    let top = tops.first().expect("the note has a box").y;
    assert!(top.to_pt() > body.size.height.to_pt() * 0.8, "{top:?}");
    assert!(diagnostics(&world).is_empty(), "{:?}", diagnostics(&world));
}

/// Where the boxes of `location` are, from the fragment's top-left.
fn find(fragment: &Fragment, location: Location, at: folio::Point, out: &mut Vec<folio::Point>) {
    for (pos, item) in &fragment.items {
        if let FragmentItem::Group(group) = item {
            let pos = folio::Point::new(at.x + pos.x, at.y + pos.y);
            if group.location() == location {
                out.push(pos);
            }
            find(group, location, pos, out);
        }
    }
}

#[test]
fn a_note_always_starts_on_the_page_of_its_anchor() {
    for (words, at, note) in [(40, 30, 20), (60, 50, 40), (30, 5, 60), (80, 70, 10)] {
        let world = world("", &noted(12, words, at, note));
        let pages = pages(&world);
        assert!(pages.pages.len() >= 3);
        for (location, page) in anchors(&world) {
            let shown = pages_showing(&pages, location);
            assert_eq!(
                shown.first(),
                Some(&page),
                "a note starts on its anchor's page ({words}, {at}, {note})"
            );
            // A note continues only onto the next pages.
            for pair in shown.windows(2) {
                assert_eq!(pair[1], pair[0] + 1);
            }
        }
        let diags = diagnostics(&world);
        assert!(
            !diags.iter().any(|d| d.message.contains("footnote")),
            "{diags:?}"
        );
    }
}

#[test]
fn a_long_note_continues_on_the_next_page() {
    let source = format!(
        "{}\n\n{}#footnote[{}] {}\n\n{}\n",
        prose(1, 120),
        prose(2, 20),
        prose(3, 220),
        prose(4, 10),
        prose(5, 60)
    );
    let world = world("", &source);
    let pages = pages(&world);
    let text = text(&world);
    let note = text.notes[0].location;
    let shown = pages_showing(&pages, note);
    assert_eq!(shown.len(), 2, "the note is split across two pages");
    let (location, page) = anchors(&world)[0];
    assert_eq!(location, note);
    assert_eq!(shown[0], page);
    assert_eq!(shown[1], page + 1);
    // Only the warnings shown on request, of the breaks the page took.
    let diags = diagnostics(&world);
    assert!(
        diags.iter().all(|d| d
            .code
            .as_deref()
            .is_some_and(|c| folio::layout::DETAIL_CODES.contains(&c))),
        "{diags:?}"
    );
}

#[test]
fn notes_are_numbered_through_the_document() {
    let world = world("", &noted(12, 40, 30, 20));
    let numbers = numbers(&world);
    let expected: Vec<String> = (1..=12).map(|n| n.to_string()).collect();
    assert_eq!(numbers, expected);
}

#[test]
fn page_counter_reset_numbers_notes_from_1_on_every_page() {
    let world = world(
        "page { counter-reset: footnote; }\n",
        &noted(12, 40, 30, 20),
    );
    let pages = pages(&world);
    let resolution = resolution(&world);
    assert!(resolution.footnotes_per_page);
    let numbers = numbers(&world);
    // Each note is numbered among those of its page.
    let mut expected = Vec::new();
    let mut previous = None;
    let mut n = 0;
    for footnote in &resolution.footnotes {
        let page = pages.pages_of(&[footnote.location])[0];
        n = if page == previous { n + 1 } else { 1 };
        previous = page;
        expected.push(n.to_string());
    }
    assert_eq!(numbers, expected);
    assert!(
        numbers.iter().filter(|n| *n == "1").count() >= 3,
        "{numbers:?}"
    );
    // The marker at the anchor shows the number too.
    let text = text(&world);
    for paragraph in &text.paragraphs {
        for anchor in &paragraph.notes {
            let shown = &paragraph.shaped.text()[anchor.range.clone()];
            assert!(numbers.contains(&shown.to_string()), "{shown}");
        }
    }
    let diags = diagnostics(&world);
    assert!(diags.is_empty(), "{diags:?}");
}

#[test]
fn a_heading_restarts_the_notes_of_its_section() {
    let source = format!(
        "= One\n\n{}\n\n= Two\n\n{}",
        noted(2, 20, 10, 5),
        noted(3, 20, 10, 5)
    );
    let world = world("heading { counter-reset: footnote; }\n", &source);
    assert_eq!(numbers(&world), ["1", "2", "1", "2", "3"]);
}

#[test]
fn symbols_number_notes() {
    let world = world("footnote { numbering: \"*\"; }\n", &noted(3, 20, 10, 5));
    assert_eq!(numbers(&world), ["*", "†", "‡"]);
    let text = text(&world);
    assert!(text.paragraphs[0].shaped.text().contains('*'));
}

#[test]
fn page_counter_reset_of_another_counter_warns() {
    let world = world("page { counter-reset: figure; }\n", "Text.\n");
    let diags = diagnostics(&world);
    assert!(
        diags
            .iter()
            .any(|d| d.message.contains("only footnotes are numbered per page")),
        "{diags:?}"
    );
}

#[test]
fn a_note_that_cannot_fit_warns_like_page_overflow() {
    // A body only a few lines high: the anchor's line and the separator
    // leave no room for the note's first line.
    let world = world(
        "page { page-size: 105mm 21mm; margin-top: 5mm; margin-bottom: 5mm; }\n",
        "Text#footnote[A note.] here.\n",
    );
    let pages = pages(&world);
    assert_eq!(pages.pages.len(), 1);
    let diags = diagnostics(&world);
    let overflow: Vec<_> = diags
        .iter()
        .filter(|d| d.code.as_deref() == Some("page-overflow"))
        .collect();
    assert_eq!(overflow.len(), 1, "{diags:?}");
    assert!(overflow[0].message.contains("footnote"));
}

#[test]
fn a_footnote_inside_a_footnote_warns() {
    let world = world("", "Text#footnote[Outer#footnote[Inner.].] here.\n");
    let diags = diagnostics(&world);
    assert!(
        diags
            .iter()
            .any(|d| d.message.contains("footnote inside a footnote")),
        "{diags:?}"
    );
}

#[test]
fn pages_with_notes_come_from_the_cache() {
    let source = noted(16, 40, 30, 20);
    let mut world = world("", &source);
    let before = pages(&world);
    assert!(before.pages.len() >= 5);
    let body = |p: &Page| match &p.fragment.items[0].1 {
        FragmentItem::Group(body) => body.items.as_ptr(),
        _ => panic!("a page holds its body"),
    };
    // An edit to the last paragraph leaves the pages before it alone.
    let last = prose(15, 40);
    let tail = last.split(' ').next_back().unwrap();
    let edited = source.replacen(tail, "changed.", 1);
    let edited = if edited == source {
        format!("{source}More.\n")
    } else {
        edited
    };
    world.set_source("main.fol", &edited).unwrap();
    let after = pages(&world);
    let unchanged = before
        .pages
        .iter()
        .zip(&after.pages)
        .take_while(|(a, b)| body(a) == body(b))
        .count();
    assert!(
        unchanged >= before.pages.len() - 2,
        "{unchanged} of {} pages reused",
        before.pages.len()
    );
    // An edit to a note lays out its page again.
    let note = prose(100, 20);
    let first_word = note.split(' ').next().unwrap();
    let edited = source.replacen(&format!("#footnote[{first_word}"), "#footnote[Edited", 1);
    world.set_source("main.fol", &edited).unwrap();
    let again = pages(&world);
    assert_ne!(body(&before.pages[0]), body(&again.pages[0]));
    assert_eq!(again.hashes.len(), before.hashes.len());
    assert_ne!(again.hashes[0], before.hashes[0]);
}

#[test]
fn the_pdf_tags_each_note() {
    let world = world(
        "",
        "#doc(title: [Notes])\n\nA ball is thrown.#footnote[Air resistance is negligible.] It \
         falls.\n",
    );
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let pdf = compiled.output.clone().expect("a PDF");
    let bytes = String::from_utf8_lossy(&pdf);
    assert!(bytes.contains("/S/Note"), "the PDF has no Note");
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    assert!(
        bytes.contains("<pdfuaid:part>1</pdfuaid:part>"),
        "the PDF claims PDF/UA-1"
    );
}

/// The glyph runs of a fragment and those inside it, with where they
/// start from the fragment's top-left, and their text.
fn runs(fragment: &Fragment, at: folio::Point, out: &mut Vec<(folio::Point, String)>) {
    for (pos, item) in &fragment.items {
        let pos = folio::Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            FragmentItem::Group(group) => runs(group, pos, out),
            FragmentItem::Text(run) => out.push((pos, run.text.to_string())),
            _ => {}
        }
    }
}

#[test]
fn baseline_shift_raises_text_and_makes_its_line_taller() {
    let plain = world("", "Up *here* and on.\n");
    let raised = world("strong { baseline-shift: 3pt; }\n", "Up *here* and on.\n");
    let line = |w: &World| {
        folio::lines(w, Target::Pdf, None)
            .unwrap()
            .unwrap()
            .paragraphs[0]
            .lines[0]
            .clone()
    };
    let (a, b) = (line(&plain), line(&raised));
    assert!(((b.ascent - a.ascent).to_pt() - 3.0).abs() < 1e-6);
    assert!(b.descent <= a.descent);
    let mut found = Vec::new();
    runs(
        &pages(&raised).pages[0].fragment,
        folio::Point::zero(),
        &mut found,
    );
    let y = |text: &str| {
        found
            .iter()
            .find(|(_, t)| t.contains(text))
            .unwrap_or_else(|| panic!("no run of {text:?} in {found:?}"))
            .0
            .y
    };
    assert!(((y("Up") - y("here")).to_pt() - 3.0).abs() < 1e-6);
    // A negative shift lowers it.
    let lowered = world("strong { baseline-shift: -2pt; }\n", "Up *here* and on.\n");
    let c = line(&lowered);
    assert!(((c.descent - a.descent).to_pt() - 2.0).abs() < 1e-6);
    assert!(diagnostics(&raised).is_empty());
}

#[test]
fn baseline_shift_is_a_length_within_the_limit() {
    let world = world("strong { baseline-shift: 2e6pt; }\n", "Up *here*.\n");
    let diags = diagnostics(&world);
    assert!(
        diags.iter().any(|d| d.severity == folio::Severity::Error
            && d.message.contains("`baseline-shift`")
            && d.message.contains("beyond ±1000000pt")),
        "{diags:?}"
    );
    let world2 = world_with("strong { baseline-shift: red; }\n");
    let diags = diagnostics(&world2);
    assert!(
        diags
            .iter()
            .any(|d| d.message.contains("wrong value for `baseline-shift`")),
        "{diags:?}"
    );
}

fn world_with(style: &str) -> World {
    world(style, "Up *here*.\n")
}

#[test]
fn the_footnote_markers_are_raised_by_default() {
    let world = world("", "A ball.#footnote[A note.] It falls.\n");
    let mut found = Vec::new();
    runs(
        &pages(&world).pages[0].fragment,
        folio::Point::zero(),
        &mut found,
    );
    let at = |text: &str| {
        found
            .iter()
            .find(|(_, t)| t == text)
            .unwrap_or_else(|| panic!("no run {text:?} in {found:?}"))
            .0
    };
    let marker = at("1");
    let before = found
        .iter()
        .find(|(_, t)| t.starts_with("A ball"))
        .unwrap()
        .0;
    assert!(marker.y < before.y, "the marker is raised: {found:?}");
}

#[test]
fn a_continued_note_starts_with_its_mark() {
    for (lang, mark) in [("en", "(cont.)"), ("pl", "(cd.)")] {
        let source = format!(
            "{}\n\n{}#footnote[{}] {}\n\n{}\n",
            prose(1, 120),
            prose(2, 20),
            prose(3, 220),
            prose(4, 10),
            prose(5, 60)
        );
        let world = world(&format!("doc {{ lang: \"{lang}\"; }}\n"), &source);
        let pages = pages(&world);
        let note = text(&world).notes[0].location;
        let shown = pages_showing(&pages, note);
        assert_eq!(shown.len(), 2, "{lang}");
        let on = |page: usize| {
            let mut found = Vec::new();
            runs(
                &pages.pages[page].fragment,
                folio::Point::zero(),
                &mut found,
            );
            found.iter().filter(|(_, t)| t == mark).count()
        };
        assert_eq!(on(shown[0]), 0, "{lang}");
        assert_eq!(on(shown[1]), 1, "{lang}");
    }
}

#[test]
fn a_reference_to_a_footnote_shows_its_number_on_its_page() {
    let mut source = noted(12, 40, 30, 20);
    // Label the last footnote and refer to it.
    let at = source.rfind("#footnote[").unwrap();
    let close = at + source[at..].find(']').unwrap() + 1;
    source.insert_str(close, " <fn:last>");
    source.push_str("See note @fn:last[].\n");
    let world = world("page { counter-reset: footnote; }\n", &source);
    let numbers = numbers(&world);
    let resolution = resolution(&world);
    let reference = resolution.references.last().expect("the reference");
    assert_ne!(numbers.last().unwrap(), "12", "numbered per page");
    assert_eq!(reference.text.as_str(), numbers.last().unwrap().as_str());
}

#[test]
fn a_note_does_not_take_the_style_around_its_anchor() {
    let plain = world("", "A claim.#footnote[Source.] Done.\n");
    let emph = world("", "_A claim.#footnote[Source.]_ Done.\n");
    let face = |w: &World| {
        let text = text(w);
        let note = text
            .paragraphs
            .iter()
            .find(|p| p.shaped.text().contains("Source"))
            .unwrap();
        note.segments.last().unwrap().face
    };
    assert_eq!(face(&plain), face(&emph), "the note is upright");
}

#[test]
fn a_footnote_inside_a_footnote_has_no_structure() {
    let world = world(
        "",
        "#doc(title: [Notes])\n\nText#footnote[Outer#footnote[Inner.].] here.\n",
    );
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let pdf = compiled.output.clone().expect("a PDF");
    let bytes = String::from_utf8_lossy(&pdf);
    assert_eq!(bytes.matches("/S/Note").count(), 1);
}

#[test]
fn a_note_with_a_heading_is_set_at_the_note_size() {
    let size_of = |source: &str, needle: &str| {
        let world = world("", source);
        let pages = pages(&world);
        fn find(f: &Fragment, needle: &str) -> Option<f64> {
            f.items.iter().find_map(|(_, item)| match item {
                FragmentItem::Group(g) => find(g, needle),
                FragmentItem::Text(run) if run.text.contains(needle) => Some(run.size.to_pt()),
                _ => None,
            })
        }
        find(&pages.pages[0].fragment, needle).expect("the text is drawn")
    };
    let plain = size_of("Text.#footnote[Some text.] Done.\n", "Some text");
    let sectioned = size_of("Text.#footnote[= Aside\n\nSome text.] Done.\n", "Some text");
    assert!((plain - sectioned).abs() < 1e-6, "{plain} vs {sectioned}");
}

/// The text of a build's paragraphs, joined.
fn shown_text(world: &World) -> String {
    text(world)
        .paragraphs
        .iter()
        .map(|p| p.shaped.paragraph.text.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_footnote_in_a_supplement_is_left_out_with_a_warning() {
    let world = world(
        "",
        "= Heading <h>\n\nA#footnote[One.] See #ref(<h>, [Sec#footnote[In supplement.]]). \
         B#footnote[Two.]\n",
    );
    // No gap in the numbers, and the note's text is not in the reference.
    assert_eq!(numbers(&world), ["1", "2"]);
    let shown = shown_text(&world);
    assert!(!shown.contains("In supplement"), "{shown}");
    assert!(shown.contains("See Sec"), "{shown}");
    let messages: Vec<String> = diagnostics(&world)
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert!(
        messages.contains(&"a footnote in a reference's supplement is left out".to_string()),
        "{messages:?}"
    );
    // Its anchors are the two notes'.
    assert_eq!(text(&world).notes.len(), 2);
}

#[test]
fn an_empty_footnote_is_left_out_with_a_warning() {
    let world = world(
        "",
        "A#footnote[One.] B#footnote[]#footnote[ ]#footnote[Two.]\n",
    );
    assert_eq!(numbers(&world), ["1", "2"]);
    assert_eq!(text(&world).notes.len(), 2);
    let messages: Vec<String> = diagnostics(&world)
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert_eq!(
        messages
            .iter()
            .filter(|m| *m == "an empty footnote is left out")
            .count(),
        2,
        "{messages:?}"
    );
    // The marker of the second note follows `B` directly.
    let shown = shown_text(&world);
    assert!(shown.contains("B2"), "{shown}");
}

#[test]
fn a_footnote_another_variant_fills_is_kept_without_a_warning() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.exam]\ntargets = [\"pdf\"]\n\n\
                    [variants.markscheme]\ntargets = [\"pdf\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_source("styles/main.fsty", PAGE).unwrap();
    world
        .set_source(
            "main.fol",
            "A#footnote[One.] B#footnote[#in-variant(\"markscheme\")[Accept 7.2.]] \
             C#footnote[Two.]\n",
        )
        .unwrap();
    let exam = folio::Name::new("exam").unwrap();
    let compiled = folio::compile(&world, Target::Pdf, Some(&exam)).unwrap();
    let messages: Vec<String> = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert!(
        !messages.iter().any(|m| m.contains("empty footnote")),
        "{messages:?}"
    );
    // It is numbered as the variant that fills it numbers it.
    let resolution = folio::resolve(&world, Target::Pdf, Some(&exam))
        .unwrap()
        .unwrap();
    assert_eq!(resolution.footnotes.len(), 3);
    assert!(resolution.left_out.is_empty());
}

#[test]
fn footnotes_that_show_nothing_are_left_out() {
    for (source, shown) in [
        ("B#footnote()C\n", "BC"),
        ("B#footnote[\\ ]C\n", "BC"),
        ("B#footnote[#\"\"]C\n", "BC"),
        // The spaces around a footnote left out make one.
        ("B #footnote[] C\n", "B C"),
        // A paragraph that ends at one ends without the space before it.
        ("B #footnote[]\n", "B"),
    ] {
        let world = world("", source);
        assert_eq!(shown_text(&world), shown, "{source}");
        assert!(text(&world).notes.is_empty(), "{source}");
        let messages: Vec<String> = diagnostics(&world)
            .iter()
            .map(|d| d.message.to_string())
            .collect();
        assert_eq!(messages, ["an empty footnote is left out"], "{source}");
    }
}

#[test]
fn a_reference_to_a_footnote_left_out_says_so() {
    let world = world("", "A#footnote[] <n> see @n.\n");
    let messages: Vec<String> = diagnostics(&world)
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert_eq!(
        messages,
        [
            "an empty footnote is left out",
            "`<n>` is in a footnote that is left out, so the reference has nothing to refer to"
        ]
    );
}

#[test]
fn a_label_inside_a_footnote_left_out_and_the_supplements_spaces() {
    let world = world(
        "",
        "= Heading <h>\n\nSee #ref(<h>, [Sec. #footnote[See *x* <e>] A]). And @e.\n",
    );
    let messages: Vec<String> = diagnostics(&world)
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert!(
        messages.contains(
            &"`<e>` is in a footnote that is left out, so the reference has nothing to refer to"
                .to_string()
        ),
        "{messages:?}"
    );
    assert!(
        !messages.iter().any(|m| m.contains("does not show")),
        "{messages:?}"
    );
    let shown = shown_text(&world);
    assert!(shown.contains("Sec. A"), "{shown}");
    assert!(!shown.contains("Sec.  A"), "{shown}");
}

#[test]
fn display_line_labels_and_rules_in_footnotes_left_out() {
    let world = world(
        "",
        "= Heading <h>\n\nSee #ref(<h>, [Sec.#footnote[$ a \\ b <l> $]]) and @l.\n\n\
         B#footnote[#rule paragraph { color: red; }]C\n",
    );
    let messages: Vec<String> = diagnostics(&world)
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert!(
        messages.contains(
            &"`<l>` is in a footnote that is left out, so the reference has nothing to refer to"
                .to_string()
        ),
        "{messages:?}"
    );
    assert!(
        messages.contains(&"an empty footnote is left out".to_string()),
        "{messages:?}"
    );
    assert!(text(&world).notes.is_empty());
}

#[test]
fn a_note_longer_than_a_page_holds_the_body_back_until_it_ends() {
    // A note of 2,800 words in the second paragraph, and more paragraphs
    // after it (#357).
    let source = format!(
        "{}\n\n{}#footnote[{}] {}\n\n{}\n\n{}\n",
        prose(1, 60),
        prose(2, 20),
        prose(3, 2800),
        prose(4, 10),
        prose(5, 120),
        prose(6, 120)
    );
    let world = world("", &source);
    let pages = pages(&world);
    let note = text(&world).notes[0].location;
    let shown = pages_showing(&pages, note);
    assert!(shown.len() > 3, "the note runs over {} pages", shown.len());
    // The pages the note continues on hold the note alone until it ends:
    // the body is not cut into single lines between them.
    let lines: Vec<usize> = pages.pages.iter().map(|p| p.lines.len()).collect();
    let middle = &shown[1..shown.len() - 1];
    for &p in middle {
        assert_eq!(lines[p], 0, "page {p} of {lines:?}");
    }
    // No page holds a single line of the body but the anchor's, where the
    // note starts with its anchor's line (SPEC §7.8), and the last.
    let last = pages.pages.len() - 1;
    for (p, &n) in lines.iter().enumerate() {
        assert!(
            n != 1 || p == last || p == shown[0],
            "page {p} holds one line: {lines:?}"
        );
    }
    // Before #357, each page of the note held one line of the body.
    assert!(lines[shown[shown.len() - 1]] > 1, "{lines:?}");
}

#[test]
fn a_short_rest_of_a_note_shares_its_page_with_the_body() {
    // The note of `a_long_note_continues_on_the_next_page`: what runs onto
    // the next page is short, so the body goes on below it there.
    let source = format!(
        "{}\n\n{}#footnote[{}] {}\n\n{}\n",
        prose(1, 120),
        prose(2, 20),
        prose(3, 220),
        prose(4, 10),
        prose(5, 60)
    );
    let world = world("", &source);
    let pages = pages(&world);
    let note = text(&world).notes[0].location;
    let shown = pages_showing(&pages, note);
    assert_eq!(shown.len(), 2);
    assert!(pages.pages[shown[1]].lines.len() > 1, "the body waited");
}

#[test]
fn a_declared_note_inside_a_footnote_warns_as_a_margin_note() {
    // #1334: a note the project declares is a margin note.
    let world = world(
        "",
        "#element hint() {\n  kind: note\n  body: inline\n}\n\n\
         Text#footnote[See#hint[the data booklet].] here.\n",
    );
    let diags = diagnostics(&world);
    assert!(
        diags
            .iter()
            .any(|d| d.message.contains("a margin note inside a note")),
        "{diags:?}"
    );
}

/// Masters beside the default one: `wide`, a landscape page with a body of
/// 146mm, and `slim`, with a body of 46mm. A section takes the master of
/// its class.
const MASTERS: &str = "page.wide { page-size: 170mm 70mm; }\n\
                       page.slim { page-size: 70mm 148mm; }\n\
                       section.wide { break-before: page(wide); }\n\
                       section.slim { break-before: page(slim); }\n\
                       section.plain { break-before: page(default); }\n";

/// A document whose first page, of the first of `classes`, anchors a
/// footnote that holds `note`, with a page of each class after it.
fn across(classes: &[&str], style: &str, note: &str) -> World {
    let mut source = String::new();
    for (i, class) in classes.iter().enumerate() {
        let note = match i {
            0 => format!("#footnote[{note}]"),
            _ => String::new(),
        };
        source.push_str(&format!(
            "#section(class: \"{class}\")[\nBody{note} here.\n]\n\n"
        ));
    }
    let mut world = world(&format!("{MASTERS}{style}"), &source);
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"><rect width="20" height="10"/></svg>"#;
    world.set_file("box.svg", svg.as_bytes().to_vec()).unwrap();
    world
}

/// The part of a footnote on a page.
struct NotePart {
    /// The width of the page's body.
    width: f64,
    /// Its lines, each by where it starts and ends, from the left of the
    /// body, and its text.
    lines: Vec<(f64, f64, String)>,
}

/// The parts of the footnote at `location`, one for each page it is on.
fn parts(pages: &Pages, location: Location) -> Vec<NotePart> {
    fn walk(
        fragment: &Fragment,
        at: folio::Point,
        location: Location,
        inside: bool,
        out: &mut Vec<(folio::Point, f64, String)>,
    ) {
        for (pos, item) in &fragment.items {
            let pos = folio::Point::new(at.x + pos.x, at.y + pos.y);
            match item {
                FragmentItem::Group(group) => {
                    let inside = inside || group.location() == location;
                    walk(group, pos, location, inside, out);
                }
                FragmentItem::Text(run) if inside => {
                    let width: f64 = run
                        .glyphs
                        .iter()
                        .map(|g| g.x_advance.at(run.size).to_pt())
                        .sum();
                    out.push((pos, pos.x.to_pt() + width, run.text.to_string()));
                }
                _ => {}
            }
        }
    }
    let mut parts = Vec::new();
    for page in &pages.pages {
        let mut found = Vec::new();
        let at = folio::Point::new(-page.master.body.origin.x, folio::Abs::zero());
        walk(&page.fragment, at, location, false, &mut found);
        let mut lines: Vec<(f64, f64, f64, String)> = Vec::new();
        for (at, end, text) in found {
            match lines.last_mut() {
                Some(line) if (line.0 - at.y.to_pt()).abs() < 0.01 => {
                    line.1 = line.1.min(at.x.to_pt());
                    line.2 = line.2.max(end);
                    line.3.push_str(&text);
                }
                _ => lines.push((at.y.to_pt(), at.x.to_pt(), end, text)),
            }
        }
        if !lines.is_empty() {
            parts.push(NotePart {
                width: page.master.body.size.width.to_pt(),
                lines: lines
                    .into_iter()
                    .map(|(_, x, end, t)| (x, end, t))
                    .collect(),
            });
        }
    }
    parts
}

/// The letters and digits of a note's `parts`, without the marks that
/// start all but the first.
fn letters(parts: &[NotePart]) -> String {
    let mut out = String::new();
    for (i, part) in parts.iter().enumerate() {
        for (n, (.., text)) in part.lines.iter().enumerate() {
            if i > 0 && n == 0 {
                assert!(["(cont.)", "(cd.)"].contains(&text.as_str()), "{text:?}");
                continue;
            }
            out.extend(text.chars().filter(|c| c.is_alphanumeric()));
        }
    }
    out
}

/// The masters of the pages a note takes in the tests below.
const ROUTES: &[&[&str]] = &[
    &["wide", "plain"],
    &["plain", "wide"],
    &["wide", "slim", "plain", "plain"],
    &["wide", "slim", "wide", "wide"],
    &["slim", "wide", "slim", "slim"],
];

/// The letters and digits of `text`.
fn plain(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// Checks that a footnote that holds `note` shows `expected` across the
/// pages of each route, each part inside its page's body, and that it takes
/// more than one page on every one.
#[track_caller]
fn whole(style: &str, note: &str, expected: &str) {
    for classes in ROUTES {
        let world = across(classes, style, note);
        let parts = parts(&pages(&world), text(&world).notes[0].location);
        let mut widths: Vec<f64> = parts.iter().map(|p| p.width).collect();
        widths.dedup();
        assert!(widths.len() > 1, "{classes:?}: {widths:?}");
        assert_eq!(
            letters(&parts),
            format!("1{}", plain(expected)),
            "{classes:?}"
        );
        for part in &parts {
            let widest = part
                .lines
                .iter()
                .map(|(_, end, _)| *end)
                .fold(0.0, f64::max);
            // Punctuation may hang into the margin.
            assert!(
                widest <= part.width + 3.0,
                "{classes:?}: {widest} in {}",
                part.width
            );
        }
    }
}

#[test]
fn a_note_continued_on_a_page_of_another_master_keeps_its_text() {
    // #1967: its paragraph was broken at one width and continued at a line
    // counted at another.
    for words in [330, 420, 700] {
        let note = prose(3, words);
        whole("", &note, &note);
        whole("footnote { justify: true; indent: 20pt; }\n", &note, &note);
    }
    // Each part fills the lines of its own page.
    for classes in ROUTES {
        let world = across(classes, "", &prose(3, 700));
        for part in parts(&pages(&world), text(&world).notes[0].location) {
            let widest = part
                .lines
                .iter()
                .map(|(_, end, _)| *end)
                .fold(0.0, f64::max);
            assert!(
                part.lines.len() < 5 || widest > part.width * 0.85,
                "{classes:?}: {widest} in {}",
                part.width
            );
        }
    }
}

#[test]
fn a_note_of_many_blocks_continued_on_another_master_keeps_them_all() {
    let (a, b, c) = (prose(3, 130), prose(4, 130), prose(5, 160));
    // Paragraphs, in several of which a page may end.
    whole("", &format!("{a}\n\n{b}\n\n{c}"), &format!("{a}{b}{c}"));
    whole(
        "page { footnote-grid: 11pt; }\n",
        &format!("{a}\n\n{b}\n\n{c}"),
        &format!("{a}{b}{c}"),
    );
    whole(
        "page { counter-reset: footnote; }\n",
        &format!("{a}\n\n{b}\n\n{c}"),
        &format!("{a}{b}{c}"),
    );
    // Items, whose markers hang before their first lines.
    whole(
        "list-item { marker-position: hanging; }\n",
        &format!("Items:\n- {a}\n- {b}\n  - {c}\n\nEnd."),
        &format!("Items{a}{b}{c}End"),
    );
    // What is not text, and is set whole.
    whole(
        "",
        &format!(
            "{a}\n\n$ 1 + 2 = 3 $\n\n{b}\n\n#image(\"box.svg\", width: 40%, alt: \"A box.\")\n\n\
             #grid(column-tracks: (auto, auto))[\n| one | two |\n| three | four |\n]\n\n{c}"
        ),
        &format!("{a}123{b}onetwothreefour{c}"),
    );
}

#[test]
fn a_note_continued_inside_a_word_goes_on_with_the_rest_of_it() {
    // Words that break at hyphens, inserted ones and, in Polish, those a
    // line repeats at its start.
    let english = "electromagnetism thermodynamics interference ".repeat(60);
    let polish = "biało-czerwony fizyczno-chemiczny północno-wschodni ".repeat(45);
    let justified = "footnote { justify: true; hyphenate: true; }\n";
    whole(justified, &english, &english);
    let style = format!("doc {{ lang: \"pl\"; }}\n{justified}");
    whole(&style, &polish, &polish);
}

#[test]
fn a_continued_note_is_broken_as_its_page_is_wide() {
    // The rest of a note is set as its text is set alone at that width: its
    // breaks are those of a paragraph that starts where the page before
    // ended, without the indent of its own first line.
    let note = prose(3, 500);
    let world = across(
        &["wide", "slim", "slim"],
        "footnote { indent: 20pt; }\n",
        &note,
    );
    let found = parts(&pages(&world), text(&world).notes[0].location);
    let rest = &found[1].lines[1..];
    assert!(rest.iter().all(|(x, ..)| x.abs() < 1.0), "{rest:?}");
    assert!(found[0].lines[0].0 > 19.0, "{:?}", found[0].lines[0]);
}

#[test]
fn a_row_of_a_table_in_a_continued_note_keeps_its_lines() {
    // A row that a page breaks goes on in the lines it was broken into,
    // whatever the width of the next page: its columns keep their widths.
    let text = prose(3, 500);
    for classes in [["wide", "plain"], ["plain", "wide"]] {
        let note = format!("#grid(column-tracks: (60mm,))[\n#cell[{text}]\n]");
        let world = across(&classes, "grid { row-breakable: true; }\n", &note);
        let parts = parts(&pages(&world), self::text(&world).notes[0].location);
        assert!(parts.len() > 1, "{classes:?}");
        assert_eq!(letters(&parts), format!("1{}", plain(&text)), "{classes:?}");
    }
}

#[test]
fn a_note_is_whole_when_the_masters_change_more_than_once() {
    // A page that starts with a table shares it with the rest of a note, so
    // the next page, of another master again, continues the note too.
    let note = prose(3, 420);
    let mut source = format!("#section(class: \"wide\")[\nBody#footnote[{note}] here.\n]\n\n");
    for class in ["slim", "wide", "slim"] {
        source.push_str(&format!(
            "#section(class: \"{class}\")[\n#grid(column-tracks: (auto,))[\n| one |\n]\n]\n\n"
        ));
    }
    let world = world(MASTERS, &source);
    let parts = parts(&pages(&world), text(&world).notes[0].location);
    let widths: Vec<f64> = parts.iter().map(|p| p.width.round()).collect();
    assert_eq!(widths[..4], [414.0, 130.0, 414.0, 130.0]);
    assert_eq!(letters(&parts), format!("1{}", plain(&note)));
}

#[test]
fn the_mark_of_a_note_continued_in_a_sized_item_stands_at_the_notes_edge() {
    // The item is placed again on the page; the mark is not in it, but where
    // the note's first paragraph is.
    let note = format!("Start.\n- {}", prose(3, 420));
    let style = "list-item { width: 40%; align: end; }\n";
    for classes in ROUTES {
        let world = across(classes, style, &note);
        let parts = parts(&pages(&world), text(&world).notes[0].location);
        assert!(parts.len() > 1, "{classes:?}");
        for part in &parts[1..] {
            let (x, _, mark) = &part.lines[0];
            assert_eq!(mark, "(cont.)", "{classes:?}");
            assert!(x.abs() < 0.01, "{classes:?}: {x}");
        }
    }
}

#[test]
fn the_mark_of_a_note_continued_in_a_framed_table_stands_above_its_frame() {
    // Where the page goes on inside the table, and where the table starts
    // on it (#2001).
    fn note_box(fragment: &Fragment, location: Location) -> Option<&Fragment> {
        fragment.items.iter().find_map(|(_, item)| match item {
            FragmentItem::Group(g) if g.location() == location => Some(g),
            FragmentItem::Group(g) => note_box(g, location),
            _ => None,
        })
    }
    let rows: String = (0..30).map(|i| format!("| {i} | words |\n")).collect();
    let grid = format!("#grid(column-tracks: (1fr, 3fr))[\n{rows}]");
    let style = "grid { border: 1pt solid #ff0000; background: #eeeeee; }\n";
    for note in [
        format!("Start.\n\n{grid}"),
        format!("{}\n\n{grid}", prose(3, 300)),
    ] {
        let world = across(&["plain", "wide"], style, &note);
        let pages = pages(&world);
        let location = text(&world).notes[0].location;
        let mut marks = 0;
        for page in pages_showing(&pages, location).into_iter().skip(1) {
            let found = note_box(&pages.pages[page].fragment, location).unwrap();
            let Some((_, FragmentItem::Text(run))) = found.items.first() else {
                continue;
            };
            assert_eq!(run.text, "(cont.)");
            // The table's box is below the mark's line.
            let (at, _) = &found.items[1];
            assert!(matches!(&found.items[1].1, FragmentItem::Group(_)));
            assert!(at.y >= found.items[0].0.y, "{at:?}");
            marks += 1;
        }
        assert!(marks > 0);
    }
}

#[test]
fn the_mark_of_a_note_continued_in_ruled_lines_stands_in_their_block() {
    // The lines are a part of a block of text, as its lines of text are
    // (#2001).
    let note = "Start.\n- An item with lines to write on";
    let style = "list-item { rule-lines: 40; rule-spacing: 8mm; rule-stroke: 0.5pt solid \
                 #000000; rule-breakable: true; }\n";
    let world = across(&["plain", "wide"], style, note);
    let pages = pages(&world);
    let shown = pages_showing(&pages, text(&world).notes[0].location);
    assert!(shown.len() > 1);
    /// The boxes around the mark.
    fn around(fragment: &Fragment) -> Option<Vec<Location>> {
        fragment.items.iter().find_map(|(_, item)| match item {
            FragmentItem::Text(run) if run.text == "(cont.)" => Some(Vec::new()),
            FragmentItem::Group(g) => around(g).map(|mut outer| {
                outer.push(g.location());
                outer
            }),
            _ => None,
        })
    }
    for page in &shown[1..] {
        let boxes = around(&pages.pages[*page].fragment).unwrap();
        // The item, its list and the note.
        let note = text(&world).notes[0].location;
        let depth = boxes.iter().position(|l| *l == note).unwrap();
        assert_eq!(depth, 2, "{boxes:?}");
    }
}

#[test]
fn a_rounded_table_after_the_mark_of_a_continued_note_is_drawn_as_any_other() {
    // Its cells' corners are fitted to its own box, without the mark's line
    // above it (#2001).
    fn read(fragment: &Fragment, words: &mut String, shapes: &mut String) {
        for (at, item) in &fragment.items {
            match item {
                FragmentItem::Text(run) => words.push_str(&run.text),
                FragmentItem::Shape { shape, .. } => shapes.push_str(&format!("{at:?}{shape:?}")),
                FragmentItem::Group(g) => {
                    shapes.push_str(&format!("{at:?}"));
                    read(g, words, shapes);
                }
                _ => {}
            }
        }
    }
    /// The shapes of the table, the box whose text is its cells' and that
    /// draws a frame, and whether the mark is right above it.
    fn table(fragment: &Fragment) -> Option<(bool, String)> {
        let mut marked = false;
        for (_, item) in &fragment.items {
            if let FragmentItem::Group(g) = item {
                let framed = matches!(g.items.first(), Some((_, FragmentItem::Shape { .. })));
                let (mut words, mut shapes) = (String::new(), String::new());
                read(g, &mut words, &mut shapes);
                if framed && words == "abcd" {
                    return Some((marked, shapes));
                }
                if let Some(found) = table(g) {
                    return Some(found);
                }
            }
            marked = matches!(item, FragmentItem::Text(run) if run.text == "(cont.)");
        }
        None
    }
    let grid = "#grid(column-tracks: (1fr, 3fr))[\n| a | b |\n| c | d |\n]";
    let style = "grid { border-radius: 50%; border: 2pt solid #ff0000; } \
                 cell { background: #88aaff; }\n";
    let drawn = |note: &str| {
        let world = across(&["plain", "plain"], style, note);
        let pages = pages(&world);
        pages.pages.iter().find_map(|page| table(&page.fragment))
    };
    let (_, plain) = drawn(&format!("Start.\n\n{grid}")).unwrap();
    // The table starts a page after a text of one of these lengths.
    let carried = (100..600)
        .step_by(8)
        .filter_map(|words| drawn(&format!("{}\n\n{grid}", prose(3, words))))
        .find(|(marked, _)| *marked);
    let (_, carried) = carried.expect("a page starts with the table");
    assert_eq!(carried, plain);
}

#[test]
fn a_table_in_a_continued_note_keeps_its_rows_on_pages_with_margin_columns() {
    // The pages give a table that takes in the margin column several widths
    // (D-851-1): a note goes on at the row, or inside the row, where the
    // page before ended, on whichever page it is.
    let masters = "page.wide { margin-outer: 50mm; margin-column: outer, width 34mm, gap 5mm; }\n\
                   grid { extend: outer; }\n";
    let rows: Vec<String> = (0..40)
        .map(|i| format!("| a{i}x | b{i}x {} |", "word ".repeat(i % 7)))
        .collect();
    let rows = rows.join("\n");
    let note = format!("Start.\n\n#grid(column-tracks: (1fr, 1fr))[\n{rows}\n]\n\nEnd.");
    let long = prose(3, 420);
    let row = format!("#grid(column-tracks: (1fr, 1fr))[\n#cell[{long}]\n#cell[]\n]");
    let breakable = "grid { row-breakable: true; }\n";
    // The columns keep their widths, so a part may be wider than its page's
    // body; no row is lost or set twice.
    for (style, note, expected) in [
        ("", &note, format!("Start{rows}End")),
        (breakable, &note, format!("Start{rows}End")),
        (breakable, &row, long.clone()),
    ] {
        for classes in ROUTES {
            let world = across(classes, &format!("{masters}{style}"), note);
            let parts = parts(&pages(&world), text(&world).notes[0].location);
            assert!(parts.len() > 1, "{classes:?}");
            let (set, all) = (letters(&parts), format!("1{}", plain(&expected)));
            if set == all {
                continue;
            }
            // A row that a page breaks may part the lines of its two cells,
            // so they are read in turn: each cell is still set once, and
            // each column in order.
            assert_ne!(expected, long, "{classes:?} {style}: {set}");
            let sorted = |text: &str| {
                let mut chars: Vec<char> = text.chars().collect();
                chars.sort_unstable();
                chars
            };
            assert_eq!(sorted(&set), sorted(&all), "{classes:?} {style}: {set}");
            for column in ["a", "b"] {
                let at: Vec<_> = (0..40)
                    .map(|i| set.find(&format!("{column}{i}x")))
                    .collect();
                assert!(
                    at.iter().all(Option::is_some) && at.is_sorted(),
                    "{classes:?} {style}: {set}"
                );
            }
        }
    }
}

/// The size of each run of text in `fragment`, in drawing order.
fn sizes(fragment: &Fragment, out: &mut Vec<(String, f64)>) {
    for (_, item) in fragment.items.iter() {
        match item {
            FragmentItem::Group(group) => sizes(group, out),
            FragmentItem::Text(run) => out.push((run.text.to_string(), run.size.to_pt())),
            _ => {}
        }
    }
}

/// Every built-in block of a note has the size of its text, 0.8 of the body's, as
/// inline formulas do, and code 0.9 of that (D-1994-1).
#[test]
fn every_block_of_a_note_has_the_size_of_its_text() {
    let style = "doc { font-size: 10pt; }\n\
                 page { margin-outer: 40mm; margin-column: outer, width 30mm, gap 5mm; }\n";
    let bodies = [
        ("Word $x$ on.", 8.0),
        ("$ x $", 8.0),
        ("Word.\n\n$ x $\n\nWord.", 8.0),
        ("- Word.\n\n  $ x $", 8.0),
        ("#except-variant(\"other\")[\n\nWord.\n\n$ x $\n\n]", 8.0),
        ("#draw[#label((1, 1))[Word]]", 8.0),
        ("#styled(font-weight: 400)[\n\nWord.\n\n$ x $\n\n]", 8.0),
        ("Word.\n\n#grid[\n| a | $x$ |\n]", 8.0),
        ("```\nx = 1\n```", 7.2),
    ];
    for note in ["footnote", "sidenote", "marginfigure"] {
        for (body, size) in bodies {
            let main = format!("Text#{note}[{body}]\n");
            let pages = pages(&world(style, &main));
            let mut runs = Vec::new();
            for page in &pages.pages {
                sizes(&page.fragment, &mut runs);
            }
            // Left out: the text and a footnote's two markers.
            runs.retain(|(text, _)| text != "Text" && !text.starts_with('1'));
            assert!(!runs.is_empty(), "{note} of {body:?} is set");
            for (text, found) in &runs {
                assert!(
                    (found - size).abs() < 0.01,
                    "{text:?} in a {note} of {body:?} is {found}pt"
                );
            }
        }
    }
}

/// What a footnote's own render template sets keeps the marker's style, and
/// the blocks it places are scaled once, in a grid of it too (D-1994-1).
#[test]
fn a_footnotes_template_keeps_the_markers_size() {
    for template in [
        "strong(counter()) body",
        "grid { row(strong(counter()), body) }",
        "row(strong(counter()), body)",
    ] {
        let style = format!("doc {{ font-size: 10pt; }}\nrender footnote {{ {template} }}\n");
        let pages = pages(&world(&style, "Text.#footnote[Word.\n\n$ x $]\n"));
        let mut runs = Vec::new();
        sizes(&pages.pages[0].fragment, &mut runs);
        let of = |word: &str| {
            runs.iter()
                .rfind(|(text, _)| text.contains(word))
                .unwrap()
                .1
        };
        assert!((of("1") - 7.0).abs() < 0.01, "{template}: {runs:?}");
        assert!((of("Word") - 8.0).abs() < 0.01, "{template}: {runs:?}");
        assert!((of("𝑥") - 8.0).abs() < 0.01, "{template}: {runs:?}");
    }
}
