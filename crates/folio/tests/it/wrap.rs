//! Text wrap (SPEC §7.7): a `wrap` float stands against a side of the
//! body beside the paragraph it is written in or before, level with its
//! top or with the anchor's line, the lines beside it are
//! broken at the width it leaves them, headings and other blocks that meet
//! it are set below it, and one that fits beside no text of its page
//! stands at the top of the next, with a warning.

use folio::{Abs, Fragment, FragmentItem, Pages, Point, Target, World};

/// A small page with a body of 81mm by 124mm, and a figure 30mm wide that
/// text wraps around.
const PAGE: &str = "section.two { columns: 2; }\npage { page-size: 105mm 148mm; margin-top: 12mm; margin-bottom: 12mm; \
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
                    lang = \"en\"\nstyles = [\"main.fsty\"]\n\
                    [components]\nmulticol = {}\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("main.fsty", &format!("{PAGE}{style}"))
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    for height in [20, 40, 55, 80] {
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

/// The top and foot of the box of the figure on page `page` whose picture
/// is 30mm wide.
#[track_caller]
fn figure_box(pages: &Pages, page: usize) -> (f64, f64) {
    fn walk(fragment: &Fragment, y: Abs, out: &mut Option<(f64, f64)>) {
        for (pos, item) in &fragment.items {
            if let FragmentItem::Group(group) = item {
                let (top, size) = (y + pos.y, group.size);
                if (mm(size.width) - 30.0).abs() < 0.1 && size.height > Abs::mm(20.0) {
                    out.get_or_insert((top.to_pt(), (top + size.height).to_pt()));
                }
                walk(group, top, out);
            }
        }
    }
    let mut out = None;
    walk(&pages.pages[page].fragment, Abs::zero(), &mut out);
    out.unwrap_or_else(|| panic!("no figure on page {page}"))
}

fn codes(world: &World) -> Vec<String> {
    folio::check_with(world, Target::Pdf, None, folio::LayoutDiagnostics::All)
        .unwrap()
        .diagnostics
        .iter()
        .filter_map(|d| d.code.as_deref())
        .filter(|c| !c.contains("underfull"))
        .map(str::to_string)
        .collect()
}

#[track_caller]
fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 0.05, "{a} is not {b}");
}

/// The top of the capitals of a line of 9pt Source Serif 4.
fn cap_top(baseline: Point) -> f64 {
    baseline.y.to_pt() - 9.0 * 0.67
}

/// A paragraph with a figure of `class` written after the word "Here",
/// `before` words into it, and `after` words after that.
fn inside(class: &str, before: usize, after: usize) -> String {
    let start = prose("Start", before);
    format!(
        "{} Here{} {}\n",
        start.trim_end_matches('.'),
        figure(class, 20.0, "Capown"),
        prose("on", after)
    )
}

const LINE: &str = "figure { wrap-align: anchor-line; }\n";

#[test]
fn a_figure_stands_beside_the_paragraph_it_is_written_in() {
    let world = world(
        "",
        &format!("{}\n{}\n", inside("own", 40, 40), prose("After", 40)),
    );
    let pages = pages(&world);
    let (_, first) = find(&pages, "Start");
    close(figure_box(&pages, 0).0, cap_top(first));
    // Its first lines wrap around it, though it is written further on.
    let (page, anchor) = find(&pages, "Here");
    assert_eq!(page, 0);
    assert!(anchor.y > first.y + Abs::pt(20.0));
    assert!(codes(&world).is_empty(), "{:?}", codes(&world));
}

#[test]
fn a_figure_stands_level_with_the_line_it_is_written_in() {
    let world = world(LINE, &inside("own", 40, 60));
    let pages = pages(&world);
    let (_, first) = find(&pages, "Start");
    let (_, anchor) = find(&pages, "Here");
    assert!(anchor.y > first.y + Abs::pt(20.0));
    close(figure_box(&pages, 0).0, cap_top(anchor));
    assert!(codes(&world).is_empty(), "{:?}", codes(&world));
}

#[test]
fn the_point_of_a_figure_is_level_with_its_line() {
    // The lines above the anchor's wrap around the figure and move that
    // line, and the figure follows it. For some lengths of the text no
    // place is level exactly, so of ten most are, and each is within a line.
    let text = |n| inside("own", n, 70);
    for (value, partner) in [
        ("center", 9.0 * 0.475 / 2.0),
        ("bottom", 0.0),
        ("baseline(caption)", 0.0),
    ] {
        let mut exact = 0;
        for n in 60..70 {
            let world = world(
                &format!("{LINE}figure {{ align-point: {value}; }}\n"),
                &text(n),
            );
            let pages = pages(&world);
            let (_, anchor) = find(&pages, "Here");
            let (_, caption) = find(&pages, "Capown");
            let (top, foot) = figure_box(&pages, 0);
            let point = match value {
                "center" => (top + foot) / 2.0,
                "bottom" => foot,
                _ => caption.y.to_pt(),
            };
            let off = (point - (anchor.y.to_pt() - partner)).abs();
            assert!(off < 18.5, "{value} at {n}: {off}");
            exact += usize::from(off < 0.05);
        }
        assert!(exact >= 5, "{value}: {exact} of 10");
    }
}

#[test]
fn a_figure_is_never_above_the_top_of_its_paragraph() {
    // Its foot would be level with the second line.
    let text = format!("{}\n\n{}", prose("Opening", 30), inside("own", 14, 60));
    let world = world(&format!("{LINE}figure {{ align-point: bottom; }}\n"), &text);
    let pages = pages(&world);
    let (_, first) = find(&pages, "Start");
    let top = figure_box(&pages, 0).0;
    assert!(
        top <= cap_top(first) + 0.05 && top > cap_top(first) - 9.0,
        "{top} {first:?}"
    );
}

#[test]
fn two_figures_of_a_paragraph_keep_clear_of_each_other() {
    let text = format!(
        "{} One{} {} Two{} {}\n",
        prose("Start", 20).trim_end_matches('.'),
        figure("own", 20.0, "Capone"),
        prose("on", 6).trim_end_matches('.'),
        figure("own", 20.0, "Captwo"),
        prose("more", 120)
    );
    let world = world(LINE, &text);
    let pages = pages(&world);
    let (_, one) = find(&pages, "Capone");
    let (_, two) = find(&pages, "Captwo");
    // The second image, 20mm tall, stands below the first's caption.
    assert!(two.y - one.y > Abs::mm(20.0), "{one:?} {two:?}");
    assert!(codes(&world).is_empty(), "{:?}", codes(&world));
}

#[test]
fn a_figure_goes_to_the_next_page_with_its_paragraph() {
    // The opening leaves no room for a line of the paragraph.
    for n in (150..260).step_by(10) {
        let text = format!("{}\n\n{}", prose("Opening", n), inside("own", 12, 90));
        let pages = pages(&world("", &text));
        let (start, first) = find(&pages, "Start");
        let (page, _) = find(&pages, "Capown");
        // Beside the paragraph, or at the top of the page after it starts.
        if page == start {
            close(figure_box(&pages, page).0, cap_top(first));
        } else {
            assert_eq!(page, start + 1);
        }
    }
}

#[test]
fn a_figure_without_room_beside_its_line_stands_by_the_top_of_its_paragraph() {
    // As the opening grows, the page ends first below the figure, then
    // above the figure's foot, then before the anchor's line.
    let mut seen = [0; 3];
    for n in (80..200).step_by(4) {
        let text = format!("{}\n\n{}", prose("Opening", n), inside("own", 70, 60));
        let world = world(LINE, &text);
        let pages = pages(&world);
        let (start, first) = find(&pages, "Start");
        let (line, anchor) = find(&pages, "Here");
        let (page, _) = find(&pages, "Capown");
        let top = figure_box(&pages, page).0;
        let kind = if page == line && (top - cap_top(anchor)).abs() < 0.05 {
            0
        } else if page == start && (top - cap_top(first)).abs() < 0.05 {
            1
        } else {
            assert_eq!(page, start + 1, "{n}: {top}");
            assert!(codes(&world).contains(&"wrap-moved".to_string()), "{n}");
            2
        };
        seen[kind] += 1;
    }
    assert!(seen.iter().all(|n| *n > 0), "{seen:?}");
}

#[test]
fn every_word_of_a_paragraph_around_its_figures_shows_once() {
    for n in (0..300).step_by(23) {
        let words: Vec<String> = (0..400).map(|i| format!("w{i}")).collect();
        let text = format!(
            "{}{} {}{} {}\n",
            words[..n].join(" "),
            figure("own", 20.0, "Capone"),
            words[n..n + 40].join(" "),
            figure("left", 40.0, "Captwo"),
            words[n + 40..].join(" ")
        );
        let style = format!("{LINE}figure {{ align-point: center; }}\n");
        let pages = pages(&world(&style, &text));
        let mut shown: Vec<String> = Vec::new();
        let mut captions = 0;
        for (_, _, t) in runs(&pages) {
            captions += usize::from(t.contains("Cap"));
            shown.extend(
                t.split_whitespace()
                    .filter(|w| w.starts_with('w') && w[1..].chars().all(|c| c.is_ascii_digit()))
                    .map(str::to_string),
            );
        }
        assert_eq!(shown, words, "figures {n} words in");
        assert_eq!(captions, 2, "figures {n} words in");
    }
}

#[test]
fn notes_of_a_figure_keep_the_order_of_the_text() {
    let text = format!(
        "{} first#footnote[Nfirst.] {}{} {} last#footnote[Nlast.] {}\n",
        prose("Start", 10).trim_end_matches('.'),
        prose("on", 10).trim_end_matches('.'),
        figure("own", 20.0, "Cap#footnote[Nfigure.]"),
        prose("then", 10).trim_end_matches('.'),
        prose("more", 40)
    );
    for style in ["", LINE] {
        let pages = pages(&world(style, &text));
        let y = |word| find(&pages, word).1.y;
        assert!(y("Nfirst") < y("Nfigure"), "{style}");
        assert!(y("Nfigure") < y("Nlast"), "{style}");
    }
}

#[test]
fn a_part_a_figure_lacks_is_warned_of() {
    let world = world(
        "figure { align-point: baseline(nothing); }\n",
        &inside("own", 40, 40),
    );
    assert_eq!(codes(&world), ["align-point"]);
}

#[test]
fn a_figure_in_a_column_or_a_cell_still_shows() {
    let columns = format!("#section(class: \"two\")[\n{}\n]\n", inside("own", 30, 60));
    let cell = format!(
        "#grid(column-tracks: (1fr,))[#cell[{}]]\n",
        inside("own", 30, 60)
    );
    for text in [columns, cell] {
        for style in ["", LINE] {
            let pages = pages(&world(style, &text));
            find(&pages, "Capown");
        }
    }
}

#[test]
fn a_paragraph_that_clears_its_figures_is_as_wide_as_the_body() {
    // One on each side: together they leave no room for a line.
    let wide = |class, caption| figure(class, 20.0, caption).replace("30mm", "35mm");
    let text = format!(
        "{} on{} {}\n",
        wide("left", "Capleft"),
        wide("right", "Capright"),
        prose("Start", 60)
    );
    let pages = pages(&world("", &text));
    let (_, caption) = find(&pages, "Capright");
    let (_, first) = find(&pages, "Start");
    assert!(first.y > caption.y, "{first:?} {caption:?}");
    // Its lines start at the body's left edge, as few as at its width.
    let mut ends: Vec<(f64, f64)> = Vec::new();
    for (at, _) in lines_between(&pages, 0, caption.y + Abs::pt(2.0), Abs::mm(130.0)) {
        match ends.last_mut() {
            Some((y, left)) if (*y - at.y.to_pt()).abs() < 1.0 => {
                *left = left.min(mm(at.x));
            }
            _ => ends.push((at.y.to_pt(), mm(at.x))),
        }
    }
    assert!(ends.len() < 11, "{ends:?}");
    for (_, left) in &ends {
        assert!((left - LEFT).abs() < 0.5, "{ends:?}");
    }
}

#[test]
fn a_figure_is_level_with_its_line_only_where_its_page_holds_the_line() {
    let style = format!("{LINE}figure {{ align-point: bottom; }}\n");
    for n in (60..200).step_by(3) {
        let text = format!("{}\n\n{}", prose("Opening", n), inside("own", 70, 60));
        let pages = pages(&world(&style, &text));
        let (start, first) = find(&pages, "Start");
        let (line, _) = find(&pages, "Here");
        let (page, _) = find(&pages, "Capown");
        // Else beside the top of its paragraph, or on a page after it.
        if page == start && line != start {
            let top = figure_box(&pages, page).0;
            assert!((top - cap_top(first)).abs() < 9.0, "{n}: {top} {first:?}");
        }
    }
}

#[test]
fn a_figure_that_starts_a_page_leaves_room_for_a_line() {
    // As wide as a figure may be, in a list, whose lines are narrower than
    // the figure leaves: the item goes below it, where the page has room.
    let picture = "#image(\"box-55.svg\", alt: \"A box\", width: 100%)";
    let text = format!("- #figure[{picture}][Capwide] {}\n", prose("Item", 30));
    for margin in 10..40 {
        let margin = f64::from(margin) / 2.0;
        let world = world(&format!("page {{ margin-bottom: {margin}mm; }}\n"), &text);
        let codes = codes(&world);
        // One moved on is as wide as the body, and may be too tall for it.
        let has = |code: &str| codes.iter().any(|c| c == code);
        assert!(
            has("wrap-moved") || !has("page-overflow"),
            "{margin}: {codes:?}"
        );
    }
}

#[test]
fn a_figure_that_starts_a_page_leaves_room_beside_a_float_at_its_top() {
    let picture = "#image(\"box-20.svg\", alt: \"A box\", width: 100%)";
    let wide = format!("- #figure[{picture}][Capwide] {}\n", prose("Item", 30));
    let top = figure("top", 40.0, "Captop");
    let text = format!("{}{top}\n\n{wide}", prose("Opening", 40));
    let style = "figure.top { placement: top; }\nlist { break-before: page; }\n";
    for margin in 10..100 {
        let margin = f64::from(margin);
        let world = world(
            &format!("page {{ margin-bottom: {margin}mm; }}\n{style}"),
            &text,
        );
        let codes = codes(&world);
        let has = |code: &str| codes.iter().any(|c| c == code);
        assert!(
            has("wrap-moved") || !has("page-overflow"),
            "{margin}: {codes:?}"
        );
    }
}

#[test]
fn a_second_figure_is_level_with_the_first_line_as_it_shows() {
    // At full width the first line holds a tall fraction.
    let text = format!(
        "{} {} Start with some words before the fraction $display((a/b)/(c/d))$ {}\n",
        figure("left", 20.0, "Capleft"),
        figure("right", 20.0, "Capright"),
        prose("after", 40)
    );
    let pages = pages(&world("", &text));
    let (_, left) = find(&pages, "Capleft");
    let (_, right) = find(&pages, "Capright");
    close(left.y.to_pt(), right.y.to_pt());
}
