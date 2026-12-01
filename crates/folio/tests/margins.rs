//! Margin notes (SPEC §7.6): sidenotes set in the master's margin column
//! beside their anchor lines, stacked, raised within `note-max-raise`,
//! moved on to the next page with a marker, and set as footnotes where
//! the page has no margin column or it is narrower than `note-min-width`.

use folio::{Abs, Fragment, FragmentItem, Pages, Point, Target, World};

/// A small page with a margin column 30mm wide on the right, beside a body
/// of 63mm by 124mm.
const PAGE: &str = "page { page-size: 105mm 148mm; margin-top: 12mm; margin-bottom: 12mm; \
                    margin-inner: 10mm; margin-outer: 32mm; \
                    margin-column: outer, width 27mm, gap 5mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 9pt; }\n";

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("main.fsty", &format!("{PAGE}{style}"))
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn pages(world: &World) -> Pages {
    folio::pages(world, Target::Pdf, None).unwrap().unwrap()
}

/// Every glyph run on the pages: its page, where its baseline starts on
/// the page, and its text.
fn runs(pages: &Pages) -> Vec<(usize, Point, String)> {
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
#[track_caller]
fn find(pages: &Pages, word: &str) -> (usize, Point) {
    runs(pages)
        .into_iter()
        .find(|(.., text)| text.contains(word))
        .map(|(page, at, _)| (page, at))
        .unwrap_or_else(|| panic!("no run shows {word:?}"))
}

/// A paragraph of `n` words starting with `first`.
fn prose(first: &str, n: usize) -> String {
    let words = ["force", "energy", "momentum", "field", "charge", "wave"];
    let mut out = String::from(first);
    for i in 0..n {
        out.push(' ');
        out.push_str(words[i % words.len()]);
    }
    out.push('.');
    out
}

/// Where the margin column starts: the body's 10mm and 63mm, and the gap.
fn column_x() -> Abs {
    Abs::mm(10.0 + 63.0 + 5.0)
}

fn close(a: Abs, b: Abs) -> bool {
    (a.to_pt() - b.to_pt()).abs() < 0.01
}

#[test]
fn a_note_stands_in_the_margin_level_with_its_anchor_line() {
    let text = format!(
        "{} Anchor here#sidenote[Marginal remark.] then more. {}\n",
        prose("Opening", 30),
        prose("Following", 30)
    );
    let pages = pages(&world("", &text));
    let (note_page, note) = find(&pages, "Marginal");
    let (anchor_page, anchor) = find(&pages, "Anchor");
    assert_eq!((note_page, anchor_page), (0, 0));
    assert!(note.x >= column_x() - Abs::pt(0.01), "{note:?}");
    assert!(close(note.y, anchor.y), "{note:?} {anchor:?}");
    // The body does not move: the same text without the note's words sets
    // its lines in the same places.
    let plain = format!(
        "{} Anchor here#sidenote[] then more. {}\n",
        prose("Opening", 30),
        prose("Following", 30)
    );
    let body = |pages: &Pages| -> Vec<(usize, Point)> {
        runs(pages)
            .into_iter()
            .filter(|(_, at, _)| at.x < column_x())
            .map(|(page, at, _)| (page, at))
            .collect()
    };
    assert_eq!(body(&pages_of(&plain)), body(&pages));
}

fn pages_of(text: &str) -> Pages {
    pages(&world("", text))
}

#[test]
fn notes_anchored_close_together_stack() {
    let text = format!(
        "{} One#sidenote[First note, which runs over several lines of the column.] \
         two#sidenote[Second note.] {}\n",
        prose("Opening", 10),
        prose("Following", 30)
    );
    let pages = pages_of(&text);
    let (_, first) = find(&pages, "First");
    let (_, second) = find(&pages, "Second");
    let (_, anchor) = find(&pages, "One");
    // Both anchors are on one line; the second note stands below the first.
    assert!(close(first.y, anchor.y));
    let lines = runs(&pages)
        .into_iter()
        .filter(|(_, at, _)| at.x >= column_x() - Abs::pt(0.01) && at.y < second.y)
        .count();
    assert!(
        second.y > first.y && lines >= 3,
        "{first:?} {second:?} {lines}"
    );
}

#[test]
fn a_note_near_the_foot_rises_within_its_max_raise_or_moves_on() {
    // Anchored on the page's last line, a note of several lines does not
    // fit below its anchor.
    let note = "Foot note running over several lines of the narrow column here.";
    let text = |n: usize| {
        format!(
            "{} Last#sidenote[{note}] {}\n",
            prose("Opening", n),
            prose("Following", 300)
        )
    };
    // Find how many words put the anchor on the first page's last line.
    let mut fill = 0;
    for n in (100..400).step_by(2) {
        let pages = pages_of(&text(n));
        if find(&pages, "Last").0 == 1 {
            break;
        }
        fill = n;
    }
    let source = text(fill);
    let (_, anchor) = find(&pages_of(&source), "Last");
    // With room to rise, the note ends at the column's foot above its
    // anchor line, on the same page.
    let raised = pages(&world("sidenote { note-max-raise: 40mm; }\n", &source));
    let (page, at) = find(&raised, "Foot note");
    assert_eq!(page, 0);
    assert!(at.y < anchor.y, "{at:?} {anchor:?}");
    // Without, it moves to the top of the next page's column, and a marker
    // stands beside its anchor line.
    let moved = pages_of(&source);
    let (page, at) = find(&moved, "Foot note");
    assert_eq!(page, 1);
    assert!(at.y < Abs::mm(20.0), "{at:?}");
    let (marker_page, marker) = find(&moved, "\u{2192}");
    assert_eq!(marker_page, 0);
    assert!(close(marker.y, anchor.y), "{marker:?} {anchor:?}");
    assert!(
        runs(&moved)
            .iter()
            .any(|(p, _, t)| *p == 0 && t.contains("p.\u{a0}2"))
    );
}

#[test]
fn without_a_margin_column_a_note_is_a_footnote() {
    let text = format!(
        "{} Anchor#sidenote[Marginal remark.] {}\n",
        prose("Opening", 10),
        prose("Following", 10)
    );
    let check = |style: &str| {
        let pages = pages(&world(style, &text));
        let (_, note) = find(&pages, "Marginal");
        let (_, following) = find(&pages, "Following");
        // At the page's foot, below the text, in the body's column.
        assert!(note.x < column_x(), "{note:?}");
        assert!(note.y > following.y, "{note:?} {following:?}");
    };
    check("page { margin-column: none; }\n");
    // A column narrower than the note's `note-min-width`.
    check("sidenote { note-min-width: 40mm; }\n");
}

#[test]
fn a_note_too_tall_for_the_column_overflows_with_a_warning() {
    let text = format!(
        "Anchor#sidenote[{}] {}\n",
        prose("Tall", 400),
        prose("Following", 10)
    );
    let world = world("", &text);
    let pages = pages(&world);
    assert_eq!(find(&pages, "Tall").0, 0);
    let checked = folio::check(&world, Target::Pdf, None).unwrap();
    assert!(
        checked
            .diagnostics
            .iter()
            .any(|d| d.message.contains("margin note does not fit")),
        "{:?}",
        checked.diagnostics
    );
}

#[test]
fn margin_notes_are_deterministic_across_worlds() {
    let text = format!(
        "{} A#sidenote[{}] B#sidenote[Second.] {}\n",
        prose("Opening", 200),
        prose("Long", 60),
        prose("Following", 300)
    );
    let a = pages_of(&text);
    let b = pages_of(&text);
    assert_eq!(a.hashes, b.hashes);
}

#[test]
fn sidenotes_count_with_the_footnotes() {
    // D-81-2: one counter, so a footnote and a sidenote never share a
    // number.
    let text = "A#footnote[Foot one.] B#sidenote[Side two.] C#footnote[Foot three.]\n";
    let pages = pages_of(text);
    let all = runs(&pages);
    let marker = |note: &str| {
        let i = all.iter().position(|(.., t)| t.contains(note)).unwrap();
        all[i - 1].2.clone()
    };
    assert!(marker("Foot one").starts_with('1'));
    assert!(marker("Side two").starts_with('2'));
    assert!(marker("Foot three").starts_with('3'));
    // The sidenote is in the margin, the footnotes at the foot.
    assert!(find(&pages, "Side two").1.x >= column_x() - Abs::pt(0.01));
    assert!(find(&pages, "Foot one").1.x < column_x());
}

#[test]
fn a_margin_figure_is_numbered_and_referred_to_as_a_figure() {
    // D-81-5: margin figures share the figure counter and word.
    let text = "#figure[Body][First caption] <fig:a>\n\n\
                Anchor#marginfigure[Body][Second caption] <fig:b> and @fig:b.\n";
    let pages = pages(&world("figure, marginfigure { numbering: \"1\"; }\n", text));
    let all = runs(&pages);
    let shown: String = all
        .iter()
        .map(|(.., t)| t.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(shown.contains("Figure\u{a0}2"), "{shown}");
    let (_, caption) = find(&pages, "Second");
    assert!(caption.x >= column_x() - Abs::pt(0.01), "{caption:?}");
}

/// A source whose anchor `Last` is on the first page's last line, with
/// `notes` written after it, `follow` words after them and `after` after
/// the paragraph.
fn at_the_foot(notes: &str, follow: usize, after: &str) -> String {
    let text = |n: usize| {
        format!(
            "{} Last{notes} {}\n\n{after}",
            prose("Opening", n),
            prose("Following", follow)
        )
    };
    let mut fill = 100;
    for n in (100..400).step_by(2) {
        if find(&pages_of(&text(n)), "Last").0 == 1 {
            break;
        }
        fill = n;
    }
    text(fill)
}

#[test]
fn notes_after_one_that_moves_on_move_with_it() {
    let source = at_the_foot(
        "#sidenote[Tall note running over several lines of the narrow column here.]\
         #sidenote[Short.]",
        20,
        "",
    );
    let pages = pages_of(&source);
    let (tall, short) = (find(&pages, "Tall note"), find(&pages, "Short"));
    // The short note would fit, but keeps its place after the tall one.
    assert_eq!((tall.0, short.0), (1, 1), "{tall:?} {short:?}");
    assert!(tall.1.y < short.1.y);
}

#[test]
fn a_marker_names_the_page_that_sets_its_note() {
    // A blank page comes between the anchor's page and the next with a
    // margin column.
    let source = at_the_foot(
        "#sidenote[Tall note running over several lines of the narrow column here.]",
        0,
        &format!("= Chapter\n\n{}\n", prose("Later", 40)),
    );
    let pages = pages(&world("heading { break-before: odd-page; }\n", &source));
    let (page, _) = find(&pages, "Tall note");
    assert_eq!(page, 2);
    assert!(
        runs(&pages)
            .iter()
            .any(|(p, _, t)| *p == 0 && t.contains("p.\u{a0}3")),
        "{:?}",
        runs(&pages)
            .iter()
            .filter(|(p, ..)| *p == 0)
            .collect::<Vec<_>>()
    );
}

#[test]
fn the_first_pages_show_the_markers_the_whole_run_shows() {
    // The preview lays out the first page alone: its marker for a note
    // moved on is the one the whole run draws.
    let source = at_the_foot(
        "#sidenote[Tall note running over several lines of the narrow column here.]",
        20,
        "",
    );
    let world = world("", &source);
    let whole = pages(&world);
    let first = folio::pages_through(&world, Target::Pdf, None, 0)
        .unwrap()
        .unwrap();
    assert!(!first.complete);
    assert_eq!(first.pages.hashes[0], whole.hashes[0]);
    assert!(
        runs(&first.pages)
            .iter()
            .any(|(p, _, t)| *p == 0 && t.contains("p.\u{a0}2"))
    );
}

#[test]
fn the_lines_of_a_note_are_reported_at_the_width_of_its_column() {
    // A word longer than the margin column, which fits the body.
    let style = "sidenote paragraph { hyphenate: false; }\n";
    let text = "Text#sidenote[A Pneumonoultramicroscopicsilicovolcanoconiosis case.] more text.\n";
    let overfull = |style: &str| {
        let world = world(style, text);
        folio::check_with(&world, Target::Pdf, None, folio::LayoutDiagnostics::All)
            .unwrap()
            .diagnostics
            .iter()
            .filter(|d| d.code.as_deref() == Some("overfull-line"))
            .count()
    };
    // In the margin column the word runs past the line; as a footnote, at
    // the body's width, it does not.
    assert_eq!(overfull(style), 1);
    // Two notes of the same text, which share their shaped text, are
    // reported each.
    let twice = "Text#sidenote[A Pneumonoultramicroscopicsilicovolcanoconiosis case.] more \
                 text.\n\nAgain#sidenote[A Pneumonoultramicroscopicsilicovolcanoconiosis case.] \
                 text.\n";
    let world2 = world(style, twice);
    let count = folio::check_with(&world2, Target::Pdf, None, folio::LayoutDiagnostics::All)
        .unwrap()
        .diagnostics
        .iter()
        .filter(|d| d.code.as_deref() == Some("overfull-line"))
        .count();
    assert_eq!(count, 2);
    assert_eq!(
        overfull(&format!("{style}page {{ margin-column: none; }}\n")),
        0
    );
}
