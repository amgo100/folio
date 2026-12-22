//! Floats (SPEC §7.5): figures placed here where they fit, at the top or
//! foot of a page, on pages of floats, in source order within a class,
//! after at most `max-defer` pages of waiting; and the footnotes in them,
//! set and numbered on the page the float is placed on (D-80-4, D-80-8).

use folio::{Abs, Fragment, FragmentItem, Pages, Point, Target, World};

/// A small page: a body of 81mm by 124mm.
const PAGE: &str = "page { page-size: 105mm 148mm; margin-top: 12mm; margin-bottom: 12mm; \
                    margin-inner: 12mm; margin-outer: 12mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 9pt; }\n\
                    figure { placement: auto; }\n\
                    figure.box { min-height: 40mm; border: 0.5pt; }\n\
                    figure.tall { min-height: 80mm; border: 0.5pt; }\n\
                    figure.top { placement: top; }\n\
                    figure.bottom { placement: bottom; }\n\
                    figure.page { placement: page; }\n";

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

/// Where the first run that shows `word` is: its page and baseline.
#[track_caller]
fn find(pages: &Pages, word: &str) -> (usize, Abs) {
    runs(pages)
        .into_iter()
        .find(|(.., text)| text.contains(word))
        .map(|(page, at, _)| (page, at.y))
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

#[test]
fn a_figure_that_fits_stays_where_it_is_written() {
    let text = "Before.\n\n#figure(class: \"box\")[][Caption one]\n\nAfter.\n";
    let pages = pages(&world("", text));
    let (before, caption, after) = (
        find(&pages, "Before"),
        find(&pages, "Caption"),
        find(&pages, "After"),
    );
    assert_eq!((before.0, caption.0, after.0), (0, 0, 0));
    assert!(before.1 < caption.1 && caption.1 < after.1);
}

#[test]
fn a_figure_that_does_not_fit_floats_and_text_fills_its_place() {
    let text = format!(
        "{}\n\n#figure(class: \"tall\")[][Caption tall]\n\n{}\n",
        prose("Opening", 120),
        prose("Following", 30)
    );
    let pages = pages(&world("", &text));
    let caption = find(&pages, "Caption");
    let following = find(&pages, "Following");
    // The text after the figure fills the page the figure did not fit on.
    assert_eq!(following.0, 0, "{following:?}");
    assert_eq!(caption.0, 1, "{caption:?}");
    // The figure stands at the top of the next page.
    assert!(caption.1 < Abs::mm(100.0), "{caption:?}");
}

#[test]
fn top_and_bottom_floats_go_to_the_top_and_foot_of_their_page() {
    let text = format!(
        "{}\n\n#figure(class: \"box top\")[][Caption top]\n\n\
         #figure(class: \"box bottom\")[][Caption foot]\n\n{}\n",
        prose("Opening", 20),
        prose("Middle", 20)
    );
    let pages = pages(&world("figure.box { min-height: 15mm; }\n", &text));
    let (top, foot) = (find(&pages, "Caption top"), find(&pages, "Caption foot"));
    let (opening, middle) = (find(&pages, "Opening"), find(&pages, "Middle"));
    assert_eq!((top.0, foot.0, opening.0, middle.0), (0, 0, 0, 0));
    assert!(top.1 < opening.1, "{top:?} {opening:?}");
    assert!(middle.1 < foot.1, "{middle:?} {foot:?}");
}

#[test]
fn a_page_float_waits_for_a_page_of_floats() {
    let text = format!(
        "{}\n\n#figure(class: \"box page\")[][Caption alone]\n\n{}\n",
        prose("Opening", 20),
        prose("Following", 300)
    );
    let pages = pages(&world("", &text));
    let alone = find(&pages, "Caption alone");
    assert_eq!(alone.0, 1, "{alone:?}");
    // Its page holds nothing else.
    let others = runs(&pages)
        .into_iter()
        .filter(|(page, _, text)| *page == 1 && !text.contains("Caption alone"))
        .count();
    assert_eq!(others, 0);
    assert_eq!(find(&pages, "Opening").0, 0);
}

#[test]
fn a_float_too_tall_for_the_top_gets_a_page_of_floats_after_max_defer_pages() {
    // 110mm is more than 70% of a body 124mm tall, so it never fits at a
    // page's top or foot.
    let text = format!(
        "{}\n\n#figure(class: \"huge\")[][Caption huge]\n\n{}\n",
        prose("Opening", 20),
        prose("Following", 900)
    );
    let caption = |defer: usize| {
        let style = format!("figure.huge {{ min-height: 110mm; max-defer: {defer}; }}\n");
        find(&pages(&world(&style, &text)), "Caption huge").0
    };
    // Anchored on the first page, it waits `max-defer` pages, and a page
    // of floats comes before the next page of text.
    assert_eq!(caption(1), 2);
    assert_eq!(caption(2), 3);
}

#[test]
fn floats_of_a_class_keep_their_order() {
    let text = format!(
        "{}\n\n#figure(class: \"tall\")[][Caption first]\n\n\
         #figure(class: \"box top\")[][Caption second]\n\n{}\n",
        prose("Opening", 120),
        prose("Following", 200)
    );
    let pages = pages(&world("", &text));
    let (first, second) = (
        find(&pages, "Caption first"),
        find(&pages, "Caption second"),
    );
    // The second fits on the first page, but waits behind the first.
    assert!(first <= second, "{first:?} {second:?}");
    assert!(first.0 >= 1);
}

#[test]
fn the_note_of_a_float_is_numbered_on_the_page_it_is_placed_on() {
    let text = format!(
        "{}\n\n#figure(class: \"tall\")[][Caption tall#footnote[Note of the figure.]]\n\n\
         Body text#footnote[Note of the body.] after it.\n\n{}\n",
        prose("Opening", 110),
        prose("Following", 30)
    );
    let world = world("", &text);
    let pages = pages(&world);
    let (figure, body) = (
        find(&pages, "Note of the figure"),
        find(&pages, "Note of the body"),
    );
    // The body's note stays on the first page; the figure's goes with
    // the figure to the next.
    assert_eq!((body.0, figure.0), (0, 1), "{body:?} {figure:?}");
    // Numbers follow the pages (D-80-8): the body's note is 1, though its
    // anchor comes after the figure's.
    // The marker before a note is the run before its text.
    let all = runs(&pages);
    let marker = |note: &str| {
        let i = all
            .iter()
            .position(|(.., text)| text.contains(note))
            .unwrap();
        all[i - 1].2.clone()
    };
    let (body, figure) = (marker("Note of the body"), marker("Note of the figure"));
    assert!(body.starts_with('1'), "{body:?}");
    assert!(figure.starts_with('2'), "{figure:?}");
}

#[test]
fn placement_is_deterministic_across_worlds() {
    let text = format!(
        "{}\n\n#figure(class: \"tall\")[][A]\n\n#figure(class: \"box top\")[][B]\n\n\
         #figure(class: \"box page\")[][C]\n\n{}\n",
        prose("Opening", 100),
        prose("Following", 400)
    );
    let a = pages(&world("", &text));
    let b = pages(&world("", &text));
    assert_eq!(a.hashes, b.hashes);
    assert!(a.pages.len() > 2);
}

#[test]
fn a_numbering_group_that_shares_footnotes_keeps_their_document_order() {
    // D-80-8: footnotes in floats are numbered by pages, except where a
    // numbering group shares them, whose variants number them alike on
    // the group's common tree, in document order.
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"main.fsty\"]\n\n\
                    [variants.exam]\ntargets = [\"pdf\"]\n\n\
                    [variants.markscheme]\ntargets = [\"pdf\"]\n\n\
                    [numbering-groups.paper]\nvariants = [\"exam\", \"markscheme\"]\n\
                    shared-counters = [\"footnote\"]\n";
    let text = format!(
        "{}\n\n#figure(class: \"tall\")[][Caption tall#footnote[Note of the figure.]]\n\n\
         Body text#footnote[Note of the body.] after it.\n\n{}\n",
        prose("Opening", 110),
        prose("Following", 30)
    );
    let mut world = World::new(manifest).unwrap();
    world.set_source("main.fsty", PAGE).unwrap();
    world.set_source("main.fol", &text).unwrap();
    let variant = folio::Name::new("exam").unwrap();
    let pages = folio::pages(&world, Target::Pdf, Some(&variant))
        .unwrap()
        .unwrap();
    let all = runs(&pages);
    let marker = |note: &str| {
        let i = all
            .iter()
            .position(|(.., text)| text.contains(note))
            .unwrap();
        all[i - 1].2.clone()
    };
    assert!(marker("Note of the figure").starts_with('1'));
    assert!(marker("Note of the body").starts_with('2'));
}

#[test]
fn a_figure_stays_where_it_is_written_unless_a_stylesheet_floats_it() {
    // D-883-1, #883: the base stylesheet keeps figures in place. In a list
    // item, as a diagram of a worksheet's question, and between paragraphs.
    let text = format!(
        "{}\n\n#figure(class: \"tall\", caption: [Diagram.])[Drawn]\n\nFollowing text.\n\n\
         + Item.\n\n  #figure(class: \"tall\", caption: [Answer.])[Here]\n\n  Rest of it.\n",
        "Filler stands here.\n\n".repeat(9)
    );
    let order = |style: &str| {
        let pages = pages(&world(style, &text));
        ["Diagram", "Following", "Item", "Answer", "Rest"].map(|word| find(&pages, word))
    };
    // PAGE floats figures, as `placement: auto` and `float` do.
    let kept = order("figure { placement: here; }\n");
    assert!(kept.is_sorted_by(|a, b| a <= b), "{kept:?}");
    let floated = order("");
    assert!(floated[0] > floated[1], "{floated:?}");
    assert_eq!(floated, order("figure { placement: float; }\n"));
    // Without a rule of the project's, a figure stays.
    let bare = PAGE.replace("figure { placement: auto; }\n", "");
    assert_ne!(bare, PAGE);
    let mut world = world("", &text);
    world.set_source("main.fsty", &bare).unwrap();
    let pages = pages(&world);
    let default = ["Diagram", "Following", "Item", "Answer", "Rest"].map(|w| find(&pages, w));
    assert_eq!(default, kept);
}
