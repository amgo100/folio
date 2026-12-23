//! Margin notes (SPEC §7.6): sidenotes set in the master's margin column
//! beside their anchor lines, stacked, raised within `note-max-raise`,
//! moved on to the next page with a marker, and set as footnotes where
//! the page has no margin column or it is narrower than `note-min-width`.

use folio::{Abs, Fragment, FragmentItem, Pages, Point, Target, World};

/// A small page with a margin column 30mm wide on the right, beside a body
/// of 63mm by 124mm; its notes do not rise above their anchors unless a
/// test says so.
const PAGE: &str = "page { page-size: 105mm 148mm; margin-top: 12mm; margin-bottom: 12mm; \
                    margin-inner: 10mm; margin-outer: 32mm; \
                    margin-column: outer, width 27mm, gap 5mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 9pt; }\n\
                    sidenote { note-max-raise: 0pt; }\n";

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

/// The marker of a note that was written before a picture and moved on
/// stands at the picture's top, where the note would have stood.
#[test]
fn the_marker_of_a_note_beside_a_picture_stands_at_its_top() {
    let source = format!(
        "Anchor#sidenote[{}] here.\n\n#sidenote[Moved note.]\n\n\
         #draw(unit: 1pt, alt: \"A box.\")[#shape(rect((0, 0), (60, 200)))]\n\n{}\n",
        prose("Long", 170),
        prose("After", 400)
    );
    let pages = pages_of(&source);
    assert_eq!(find(&pages, "Moved").0, 1);
    let (page, marker) = find(&pages, "\u{2192}");
    let (_, anchor) = find(&pages, "Anchor");
    assert_eq!(page, 0);
    assert!(marker.y - anchor.y < Abs::pt(60.0), "{marker:?} {anchor:?}");
}

/// Where the picture starts its page, its marker starts at the head of the
/// column, not above it.
#[test]
fn a_marker_never_stands_above_the_margin_column() {
    let source = format!(
        "#sidenote[{}]\n\n#sidenote[Moved note.]\n\n\
         #draw(unit: 1pt, alt: \"A box.\")[#shape(rect((0, 0), (60, 200)))]\n\n{}\n",
        prose("Long", 170),
        prose("After", 400)
    );
    let pages = pages_of(&source);
    let (page, marker) = find(&pages, "\u{2192}");
    let (_, long) = find(&pages, "Long");
    assert_eq!(page, 0);
    assert!(marker.y >= long.y - Abs::pt(1.0), "{marker:?} {long:?}");
}

#[test]
fn without_a_margin_column_wide_enough_a_note_is_an_error() {
    // D-81-1: no fallback to footnotes.
    let text = format!(
        "{} Anchor#sidenote[Marginal remark.] {}\n",
        prose("Opening", 10),
        prose("Following", 10)
    );
    let errors = |style: &str| -> Vec<String> {
        let world = world(style, &text);
        folio::check(&world, Target::Pdf, None)
            .unwrap()
            .diagnostics
            .iter()
            .filter(|d| d.is_error())
            .map(|d| d.message.to_string())
            .collect()
    };
    let none = errors("page { margin-column: none; }\n");
    assert_eq!(none.len(), 1, "{none:?}");
    assert!(none[0].contains("no margin column"), "{none:?}");
    let narrow = errors("sidenote { note-min-width: 40mm; }\n");
    assert_eq!(narrow.len(), 1, "{narrow:?}");
    assert!(
        narrow[0].contains("narrower than its `note-min-width`"),
        "{narrow:?}"
    );
    assert!(errors("").is_empty());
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
fn a_margin_figure_taller_than_the_column_is_an_error() {
    // D-852-1: a margin figure that no margin column of its page can hold
    // is an error at the figure, which names the column's height, and it
    // is not set; a sidenote that tall overflows, as above.
    let text = format!(
        "Anchor#marginfigure[][{}] {}\n",
        prose("Tall", 400),
        prose("Following", 10)
    );
    let world = world("", &text);
    let checked = folio::check(&world, Target::Pdf, None).unwrap();
    let errors: Vec<String> = checked
        .diagnostics
        .iter()
        .filter(|d| d.is_error())
        .map(|d| d.message.to_string())
        .collect();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("does not fit the margin"), "{errors:?}");
    // The column is the body's height: 148mm less 24mm of margins.
    assert!(errors[0].contains("351.5pt"), "{errors:?}");
    assert!(
        !runs(&pages(&world))
            .iter()
            .any(|(.., t)| t.contains("Tall"))
    );
}

#[test]
fn a_too_tall_figure_behind_a_note_that_moves_on_is_an_error_without_a_marker() {
    // The note near the foot moves on, and the figure after it, too tall
    // for its page's column, is an error on its own page: it moves nowhere,
    // and no marker points to it.
    let text = at_the_foot(
        &format!(
            "#sidenote[{}]#marginfigure[][{}]",
            prose("Moving", 30),
            prose("Tall", 400)
        ),
        1,
        "#heading(class: \"plain\")[Plain]\n\nFollowing text.",
    );
    let world = world(
        "page.plain { margin-column: none; }\nheading.plain { break-before: page(plain); }\n",
        &text,
    );
    let checked = folio::check(&world, Target::Pdf, None).unwrap();
    let errors: Vec<String> = checked
        .diagnostics
        .iter()
        .filter(|d| d.is_error())
        .map(|d| d.message.to_string())
        .collect();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("does not fit the margin"), "{errors:?}");
    // The note that moved on has its marker; the figure, set nowhere, has
    // none.
    let markers = runs(&pages(&world))
        .into_iter()
        .filter(|(.., t)| t.contains("p.\u{a0}"))
        .count();
    assert_eq!(markers, 1);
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
fn sidenotes_are_unmarked_unless_a_stylesheet_numbers_them() {
    // D-81-2: no marker by default, and a counter of their own.
    let text = "A#footnote[Foot one.] B#sidenote[Side note.] C#footnote[Foot two.]\n";
    let marker = |style: &str| {
        let pages = pages(&world(style, text));
        let all = runs(&pages);
        let i = all
            .iter()
            .position(|(.., t)| t.contains("Side note"))
            .unwrap();
        (
            all[i].2.clone(),
            all.iter()
                .find(|(.., t)| t.contains("Foot two"))
                .map(|(.., t)| t.clone())
                .unwrap(),
            find(&pages, "Side note").1.x >= column_x() - Abs::pt(0.01),
        )
    };
    // Unmarked, in the margin; the footnotes count alone.
    let (side, _, in_margin) = marker("");
    assert!(side.starts_with("Side"), "{side:?}");
    assert!(in_margin);
    let all = runs(&pages(&world("", text)));
    let i = all
        .iter()
        .position(|(.., t)| t.contains("Foot two"))
        .unwrap();
    assert!(all[i - 1].2.starts_with('2'), "{:?}", all[i - 1]);
    // Numbered, it is the first sidenote, whatever the footnotes around it.
    let pages = pages(&world("sidenote { numbering: \"1\"; }\n", text));
    let all = runs(&pages);
    let i = all
        .iter()
        .position(|(.., t)| t.contains("Side note"))
        .unwrap();
    assert!(
        all[i - 1].2.starts_with('1') || all[i].2.starts_with('1'),
        "{:?}",
        &all[i - 1..=i]
    );
}

#[test]
fn notes_rise_as_far_as_the_column_top_by_default() {
    // D-81-3: `note-max-raise: auto` sets no limit.
    let note = "Foot note running over several lines of the narrow column here.";
    let source = at_the_foot(&format!("#sidenote[{note}]"), 20, "");
    let raised = pages(&world("sidenote { note-max-raise: auto; }\n", &source));
    assert_eq!(find(&raised, "Foot note").0, 0);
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
    // In the margin column the word runs past the line, which fits the
    // body's width.
    assert_eq!(overfull(style), 1);
}

/// An element of kind `note` that the project declares, as typed notes
/// (*Hint*, *Recall*) are written.
const HINT: &str = "#element hint() {\n  kind: note\n  body: inline\n}\n\n";

#[test]
fn a_note_the_project_declares_stands_in_the_margin_as_a_sidenote_does() {
    // #1334: it was set as a paragraph of the body after its anchor's.
    let text = format!(
        "{HINT}{} Anchor here#hint[Marginal hint.] then more. {}\n",
        prose("Opening", 30),
        prose("Following", 30)
    );
    let world = world("", &text);
    let checked = folio::check(&world, Target::Pdf, None).unwrap();
    assert!(
        !checked.diagnostics.iter().any(|d| d.is_error()),
        "{:?}",
        checked.diagnostics
    );
    let pages = pages(&world);
    let (note_page, note) = find(&pages, "Marginal");
    let (anchor_page, anchor) = find(&pages, "Anchor");
    assert_eq!((note_page, anchor_page), (0, 0));
    assert!(note.x >= column_x() - Abs::pt(0.01), "{note:?}");
    assert!(close(note.y, anchor.y), "{note:?} {anchor:?}");
    // The body sets its lines where it sets them with a sidenote there.
    let sidenote = format!(
        "{} Anchor here#sidenote[Marginal hint.] then more. {}\n",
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
    assert_eq!(body(&pages_of(&sidenote)), body(&pages));
}

#[test]
fn a_declared_note_without_a_margin_column_is_an_error() {
    // D-81-1 holds for it as for a sidenote.
    let text = format!(
        "{HINT}{} Anchor#hint[Marginal hint.] {}\n",
        prose("Opening", 10),
        prose("Following", 10)
    );
    let world = world("page { margin-column: none; }\n", &text);
    let errors: Vec<String> = folio::check(&world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .iter()
        .filter(|d| d.is_error())
        .map(|d| d.message.to_string())
        .collect();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].contains("no margin column"), "{errors:?}");
}
