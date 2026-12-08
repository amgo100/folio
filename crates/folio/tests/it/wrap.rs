//! Text wrap (SPEC §7.7): a `wrap` float stands against a side of the
//! body beside the top of its anchor's paragraph, the lines beside it are
//! broken at the width it leaves them, headings and other blocks that meet
//! it are set below it, and one that fits beside no text of its page
//! stands at the top of the next, with a warning.

use folio::{Abs, Fragment, FragmentItem, Pages, Point, Target, World};

/// A small page with a body of 81mm by 124mm, and a figure 30mm wide that
/// text wraps around.
const PAGE: &str = "page { page-size: 105mm 148mm; margin-top: 12mm; margin-bottom: 12mm; \
                    margin-inner: 12mm; margin-outer: 12mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 9pt; }\n\
                    figure { placement: wrap; }\n\
                    figure.left { side: left; }\n";

/// A figure with a box 30mm wide and `height` tall, and its caption.
fn figure(class: &str, height: f64, caption: &str) -> String {
    format!(
        "#figure(class: \"{class}\")[#image(\"box.svg\", alt: \"A box\", width: 30mm)][{caption}]",
    )
    .replace("box.svg", &format!("box-{height}.svg"))
}

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("main.fsty", &format!("{PAGE}{style}"))
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    for height in [20, 40, 80] {
        let svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"30mm\" height=\"{height}mm\" \
             viewBox=\"0 0 30 {height}\"><rect width=\"30\" height=\"{height}\" fill=\"none\" \
             stroke=\"black\"/></svg>"
        );
        world
            .set_file(&format!("box-{height}.svg"), svg.into_bytes())
            .unwrap();
    }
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

/// The body's left edge and width.
const LEFT: f64 = 12.0;
const WIDTH: f64 = 81.0;

fn mm(x: Abs) -> f64 {
    x.to_pt() / Abs::mm(1.0).to_pt()
}

/// The runs of the body's text lines between `from` and `to` on page 0,
/// with where they start and end.
fn lines_between(pages: &Pages, page: usize, from: Abs, to: Abs) -> Vec<(Point, String)> {
    runs(pages)
        .into_iter()
        .filter(|(p, at, _)| *p == page && at.y > from && at.y < to)
        .map(|(_, at, t)| (at, t))
        .collect()
}

#[test]
fn text_beside_a_figure_takes_the_side_it_leaves() {
    let text = format!(
        "{} {}\n\n{}\n",
        figure("right", 40.0, "Capright"),
        prose("Beside", 60),
        prose("After", 40)
    );
    let pages = pages(&world("", &text));
    let (page, caption) = find(&pages, "Capright");
    assert_eq!(page, 0);
    // The figure stands against the right side of the body.
    assert!(mm(caption.x) > LEFT + WIDTH - 30.0 - 0.5, "{caption:?}");
    // The lines beside it start at the left and are shorter than those
    // below it, at the body's full width.
    let (_, first) = find(&pages, "Beside");
    assert!((mm(first.x) - LEFT).abs() < 0.5, "{first:?}");
    let (page, after) = find(&pages, "After");
    assert_eq!(page, 0);
    let longest = |from: Abs, to: Abs| {
        lines_between(&pages, 0, from, to)
            .into_iter()
            .filter(|(at, _)| mm(at.x) < LEFT + 1.0)
            .map(|(_, t)| t.chars().count())
            .max()
            .unwrap_or(0)
    };
    let beside = longest(first.y - Abs::pt(1.0), first.y + Abs::mm(30.0));
    let below = longest(after.y - Abs::pt(1.0), after.y + Abs::mm(20.0));
    assert!(beside > 0 && beside * 10 < below * 8, "{beside} {below}");
}

#[test]
fn a_figure_on_the_left_moves_the_lines_beside_it_right() {
    let text = format!(
        "{} {}\n",
        figure("left", 20.0, "Capleft"),
        prose("Beside", 80)
    );
    let pages = pages(&world("", &text));
    let (_, caption) = find(&pages, "Capleft");
    assert!(mm(caption.x) < LEFT + 30.0, "{caption:?}");
    let (_, first) = find(&pages, "Beside");
    // The first line starts after the figure and its gap.
    assert!(mm(first.x) > LEFT + 30.0, "{first:?}");
}

#[test]
fn a_heading_that_meets_a_figure_is_set_below_it() {
    let text = format!(
        "{} {}\n\n= Heading\n\n{}\n",
        figure("right", 40.0, "Captall"),
        prose("Short", 8),
        prose("After", 40)
    );
    let check = |style: &str| {
        let pages = pages(&world(style, &text));
        let (_, caption) = find(&pages, "Captall");
        let (_, heading) = find(&pages, "Heading");
        (caption, heading)
    };
    // Cleared: the heading stands below the figure's caption.
    let (caption, heading) = check("");
    assert!(heading.y > caption.y, "{caption:?} {heading:?}");
    // With `wrap-clear: none` it is set beside the figure.
    let (caption, heading) = check("heading { wrap-clear: none; }\n");
    assert!(heading.y < caption.y, "{caption:?} {heading:?}");
}

#[test]
fn a_figure_that_fits_beside_no_text_of_its_page_moves_to_the_next() {
    // A figure taller than the room left on its page, which the next
    // paragraph does not have either.
    let text = format!(
        "{}\n\n{} {}\n",
        prose("Opening", 200),
        figure("right", 80.0, "Capmoved"),
        prose("Beside", 200)
    );
    // It is short enough to stand at the top of a page.
    let world = world("page { float-area-max: 90%; }\n", &text);
    let pages = pages(&world);
    let (anchor, _) = find(&pages, "Beside");
    let (page, caption) = find(&pages, "Capmoved");
    assert_eq!(page, anchor + 1);
    // At the top of the next page, its caption below the box.
    assert!(
        caption.y > Abs::mm(90.0) && caption.y < Abs::mm(110.0),
        "{caption:?}"
    );
    let checked =
        folio::check_with(&world, Target::Pdf, None, folio::LayoutDiagnostics::All).unwrap();
    assert!(
        checked
            .diagnostics
            .iter()
            .any(|d| d.code.as_deref() == Some("wrap-moved")),
        "{:?}",
        checked.diagnostics
    );
}

#[test]
fn wrap_is_deterministic_across_worlds() {
    let text = format!(
        "{} {}\n\n= Heading\n\n{} {}\n",
        figure("right", 40.0, "One"),
        prose("Beside", 150),
        figure("left", 20.0, "Two"),
        prose("Later", 150)
    );
    let a = pages(&world("", &text));
    let b = pages(&world("", &text));
    assert_eq!(a.hashes, b.hashes);
}

#[test]
fn a_margin_figure_with_bleed_reaches_into_the_body_and_the_text_wraps() {
    // A margin column 30mm wide on the right of a body 50mm wide.
    let style = "page { margin-outer: 43mm; margin-column: outer, width 30mm, gap 5mm; }\n\
                 marginfigure { bleed: body 15mm; }\n";
    let text = format!(
        "#marginfigure[#image(\"box-20.svg\", alt: \"A box\", width: 40mm)][Capbleed]{}\n",
        prose("Beside", 80)
    );
    let pages = pages(&world(style, &text));
    let body_right = 12.0 + (105.0 - 12.0 - 43.0);
    // The figure starts before the margin column, in the body.
    let (_, caption) = find(&pages, "Capbleed");
    assert!(mm(caption.x) < body_right + 5.0, "{caption:?}");
    // The lines beside it are shorter than those below it.
    let (_, first) = find(&pages, "Beside");
    let longest = |from: Abs, to: Abs| {
        lines_between(&pages, 0, from, to)
            .into_iter()
            .filter(|(at, _)| mm(at.x) < LEFT + 1.0)
            .map(|(_, t)| t.chars().count())
            .max()
            .unwrap_or(0)
    };
    // Beside the figure, and below it at the body's full width.
    let beside = longest(first.y - Abs::pt(1.0), first.y + Abs::mm(15.0));
    let below = longest(first.y + Abs::mm(30.0), first.y + Abs::mm(50.0));
    assert!(beside > 0 && beside < below, "{beside} {below}");
}

#[test]
fn a_wrapped_paragraph_broken_across_pages_keeps_every_word_once() {
    // Numbered words, so that a word skipped or set twice shows.
    let words: Vec<String> = (0..400).map(|i| format!("w{i}")).collect();
    let text = format!(
        "{}\n\n{} {}\n",
        prose("Opening", 150),
        figure("right", 40.0, "Capbreak"),
        words.join(" ")
    );
    let pages = pages(&world("", &text));
    let shown: Vec<String> = runs(&pages)
        .into_iter()
        .flat_map(|(_, _, t)| {
            t.split_whitespace()
                .map(|w| w.trim_end_matches(['-', '.', '\u{ad}']).to_string())
                .collect::<Vec<_>>()
        })
        .filter(|w| w.starts_with('w') && w[1..].chars().all(|c| c.is_ascii_digit()) && w.len() > 1)
        .collect();
    assert_eq!(shown, words, "the words beside and after the figure");
    assert!(pages.pages.len() >= 2);
}
