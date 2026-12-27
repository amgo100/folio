//! Sized blocks (SPEC §6.3): a block of a `min-height`, and ruled lines as
//! answer space has them, laid out by the page builder; ruled lines stay on
//! one page unless `rule-breakable: true` or they fit on none.

use folio::layout::{PageCache, Regions};
use folio::{Abs, Diagnostic, Fragment, FragmentItem, Page, Pages, Point, Target, Text, World};

/// A5 with 15mm margins: a body of 118mm by 180mm.
// Figures stay where they are written, as blocks of the flow (SPEC §7.5).
const PAGE: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                    margin-inner: 15mm; margin-outer: 15mm; }\n\
                    doc { font: \"Source Serif 4\"; }\n\
                    figure { placement: here; }\n";

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n[components]\nmulticol = {}\n";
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

fn diagnostics(world: &World) -> Vec<Diagnostic> {
    folio::compile(world, Target::Pdf, None)
        .unwrap()
        .diagnostics
        .to_vec()
}

/// A paragraph of `n` words.
fn prose(n: usize) -> String {
    let words = ["force", "energy", "momentum", "field", "charge", "wave"];
    let mut out = String::from("Text");
    for i in 0..n {
        out.push(' ');
        out.push_str(words[i % words.len()]);
    }
    out.push('.');
    out
}

/// Where the shapes of a fragment and its descendants are on the page,
/// with each one's width as the extent of its path.
fn shapes(fragment: &Fragment, at: Point, out: &mut Vec<(Point, Abs)>) {
    for (pos, item) in &fragment.items {
        let here = Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            FragmentItem::Group(group) => shapes(group, here, out),
            FragmentItem::Shape { shape, .. } => {
                // The extent of the path's points across: the crate's
                // path types are not re-exported, so read them from their
                // debug form (`x: 12.5pt`).
                let debug = format!("{:?}", shape.path);
                let xs: Vec<f64> = debug
                    .split("x: ")
                    .skip(1)
                    .map(|rest| rest[..rest.find("pt").unwrap()].parse().unwrap())
                    .collect();
                let max = xs.iter().copied().fold(f64::MIN, f64::max);
                let min = xs.iter().copied().fold(f64::MAX, f64::min);
                let width = Abs::pt(max - min);
                out.push((here, width));
            }
            FragmentItem::Object(_) => panic!("a sized block draws no object frame"),
            _ => {}
        }
    }
}

fn page_shapes(page: &Page) -> Vec<(Point, Abs)> {
    let mut out = Vec::new();
    shapes(&page.fragment, Point::zero(), &mut out);
    out
}

/// The baselines of the text runs on a page, from its top.
fn baselines(fragment: &Fragment, at: Abs, out: &mut Vec<Abs>) {
    for (pos, item) in &fragment.items {
        match item {
            FragmentItem::Group(group) => baselines(group, at + pos.y, out),
            FragmentItem::Text(_) => out.push(at + pos.y),
            _ => {}
        }
    }
}

fn page_baselines(page: &Page) -> Vec<Abs> {
    let mut out = Vec::new();
    baselines(&page.fragment, Abs::zero(), &mut out);
    out.dedup();
    out
}

fn close(a: Abs, b: Abs) -> bool {
    (a - b).to_pt().abs() < 1e-6
}

#[test]
fn ruled_lines_are_drawn_a_spacing_apart() {
    let world = world(
        "figure.answer { rule-lines: 4; rule-spacing: 10mm; space-before: 0pt; \
         space-after: 0pt; }\n",
        "Question.\n\n#figure(class: \"answer\")[]\n\nAfter.\n",
    );
    let pages = pages(&world);
    assert_eq!(pages.pages.len(), 1);
    let rules = page_shapes(&pages.pages[0]);
    assert_eq!(rules.len(), 4, "{rules:?}");
    let body = pages.master.body;
    for (i, (pos, width)) in rules.iter().enumerate() {
        // Across the body, from its left edge.
        assert!(close(pos.x, body.origin.x), "{rules:?}");
        assert!(close(*width, body.size.width), "{rules:?}");
        if i > 0 {
            assert!(close(pos.y - rules[i - 1].0.y, Abs::mm(10.0)), "{rules:?}");
        }
    }
    // The rules are under the question, and the text after them below the
    // last.
    let lines = page_baselines(&pages.pages[0]);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[0] < rules[0].0.y && rules[3].0.y < lines[1],
        "{lines:?} {rules:?}"
    );
    // The first rule is a spacing below the top of the block, which
    // starts half a leading below the question's descent.
    let space = rules[1].0.y - rules[0].0.y;
    assert!(close(space, Abs::mm(10.0)));
}

#[test]
fn ruled_lines_default_to_eight_millimetres_and_can_be_blank() {
    let world = world(
        "figure.answer { rule-lines: 3; }\nfigure.blank { rule-lines: 2; rule-stroke: none; }\n",
        "#figure(class: \"answer\")[]\n\n#figure(class: \"blank\")[]\n\nAfter.\n",
    );
    let pages = pages(&world);
    let rules = page_shapes(&pages.pages[0]);
    // The blank lines draw nothing but take their space.
    assert_eq!(rules.len(), 3, "{rules:?}");
    assert!(close(rules[1].0.y - rules[0].0.y, Abs::mm(8.0)));
    let after = page_baselines(&pages.pages[0]);
    assert!(
        after[0] - rules[2].0.y > Abs::mm(16.0),
        "{after:?} {rules:?}"
    );
}

/// The baseline of the paragraph after a block, with the block's style.
fn baseline_after(style: &str, block: &str) -> Abs {
    let world = world(
        &format!("figure {{ space-before: 0pt; space-after: 0pt; }}\n{style}"),
        &format!("Before.\n\n{block}\n\nAfter.\n"),
    );
    let pages = pages(&world);
    assert_eq!(pages.pages.len(), 1);
    *page_baselines(&pages.pages[0]).last().unwrap()
}

#[test]
fn min_height_sizes_an_empty_block() {
    let plain = baseline_after("", "#figure[]");
    let sized = baseline_after("figure { min-height: 30mm; }", "#figure[]");
    assert!(close(sized - plain, Abs::mm(30.0)), "{plain:?} {sized:?}");
    // Padding and borders lie outside it.
    let padded = baseline_after("figure { min-height: 30mm; padding: 5pt; }", "#figure[]");
    assert!(close(padded - plain, Abs::mm(30.0) + Abs::pt(10.0)));
}

#[test]
fn min_height_grows_a_block_whose_content_is_shorter() {
    let block = "#figure[Short.]";
    let plain = baseline_after("", block);
    let sized = baseline_after("figure { min-height: 40mm; }", block);
    // The content box is 40mm tall: the line and the half leadings around
    // it, then the space that fills it.
    let world = world("", "Line.\n");
    let lines = folio::lines(&world, Target::Pdf, None).unwrap().unwrap();
    let line = &lines.paragraphs[0].lines[0];
    let content = line.ascent + line.descent + Abs::pt(0.65 * 11.0);
    assert!(
        close(sized - plain, Abs::mm(40.0) - content),
        "{plain:?} {sized:?} {content:?}"
    );
    // A block taller than its `min-height` keeps its height.
    let tall = baseline_after("figure { min-height: 2pt; }", block);
    assert!(close(tall, plain));
}

/// A document whose first page has about a third of its body left
/// after its prose, then a block of `rules` ruled lines.
fn ruled_after_prose(style: &str, rules: usize) -> World {
    let mut source = String::new();
    for _ in 0..5 {
        source.push_str(&prose(60));
        source.push_str("\n\n");
    }
    source.push_str("#figure(class: \"answer\")[]\n\nAfter.\n");
    world(
        &format!("figure.answer {{ rule-lines: {rules}; rule-spacing: 10mm; }}\n{style}"),
        &source,
    )
}

/// How many rules each page draws.
fn rules_per_page(pages: &Pages) -> Vec<usize> {
    pages.pages.iter().map(|p| page_shapes(p).len()).collect()
}

#[test]
fn ruled_lines_stay_on_one_page() {
    let world = ruled_after_prose("", 12);
    let pages = pages(&world);
    let counts = rules_per_page(&pages);
    // They would fit in part on the first page, but move whole.
    assert_eq!(counts[0], 0, "{counts:?}");
    assert_eq!(counts.iter().sum::<usize>(), 12);
    assert!(counts.contains(&12), "{counts:?}");
    let diags = diagnostics(&world);
    assert!(
        diags.iter().all(|d| !d.message.contains("ruled")),
        "{diags:?}"
    );
}

#[test]
fn ruled_lines_break_when_asked_to() {
    let world = ruled_after_prose("figure.answer { rule-breakable: true; }", 12);
    let pages = pages(&world);
    let counts = rules_per_page(&pages);
    assert_eq!(counts.iter().sum::<usize>(), 12, "{counts:?}");
    let split: Vec<usize> = counts.iter().copied().filter(|&n| n > 0).collect();
    assert_eq!(split.len(), 2, "{counts:?}");
    // At least two on either side of the break.
    assert!(split.iter().all(|&n| n >= 2), "{counts:?}");
}

#[test]
fn ruled_lines_taller_than_a_page_break_with_a_warning() {
    // 25 lines of 10mm do not fit in a body 180mm tall.
    let world = world(
        "figure.answer { rule-lines: 25; rule-spacing: 10mm; }\n",
        "Question.\n\n#figure(class: \"answer\")[]\n",
    );
    let pages = pages(&world);
    let counts = rules_per_page(&pages);
    assert_eq!(counts.iter().sum::<usize>(), 25, "{counts:?}");
    assert!(counts.len() >= 2, "{counts:?}");
    let diags = diagnostics(&world);
    let broken: Vec<_> = diags
        .iter()
        .filter(|d| d.code.as_deref() == Some("broken-unbreakable"))
        .collect();
    assert_eq!(broken.len(), 1, "{diags:?}");
    assert!(broken[0].message.contains("ruled lines"), "{broken:?}");
    // Nothing runs off a page.
    let body = pages.master.body;
    for page in &pages.pages {
        for (pos, _) in page_shapes(page) {
            assert!(pos.y <= body.origin.y + body.size.height + Abs::pt(0.01));
        }
    }
}

#[test]
fn rules_span_the_region_they_are_set_in() {
    let world = world(
        "figure.answer { rule-lines: 2; padding: 0pt 6pt; }\n",
        "#figure(class: \"answer\")[]\n",
    );
    let styled = folio::styles(&world, Target::Pdf, None).unwrap().unwrap();
    let lines = folio::lines(&world, Target::Pdf, None).unwrap().unwrap();
    let fonts = folio::fonts(&world).unwrap();
    let wider = |_: usize| lines.width + Abs::pt(20.0);
    let pages = folio::layout::paginate(
        &text(&world),
        &lines,
        &styled,
        &fonts,
        &folio::layout::Cache::new(),
        &PageCache::new(),
        Regions {
            width: Some(&wider),
            ..Regions::default()
        },
    );
    let rules = page_shapes(&pages.pages[0]);
    assert_eq!(rules.len(), 2);
    let content = lines.width + Abs::pt(20.0) - Abs::pt(12.0);
    for (pos, width) in &rules {
        assert!(close(*width, content), "{rules:?}");
        assert!(close(pos.x, pages.master.body.origin.x + Abs::pt(6.0)));
    }
}

#[test]
fn min_height_is_at_most_the_body_height() {
    // A block asking for more than a page grows to the body's height and
    // still ends on a page, never below its foot.
    let world = world(
        "figure { min-height: 400mm; border: 1pt solid #000000; space-before: 0pt; }\n",
        &format!("{}\n\n#figure[Short.]\n\nAfter.\n", prose(40)),
    );
    let pages = pages(&world);
    let body = pages.master.body;
    for page in &pages.pages {
        for (pos, _) in page_shapes(page) {
            assert!(
                pos.y <= body.origin.y + body.size.height + Abs::pt(0.01),
                "{pos:?}"
            );
        }
    }
    let diags = diagnostics(&world);
    assert!(
        diags
            .iter()
            .all(|d| d.code.as_deref() != Some("page-overflow")),
        "{diags:?}"
    );
}

#[test]
fn unbreakable_ruled_lines_in_an_unbreakable_block_warn_once() {
    let world = world(
        "figure.answer { rule-lines: 25; rule-spacing: 10mm; breakable: false; }\n",
        "Question.\n\n#figure(class: \"answer\")[]\n",
    );
    let diags = diagnostics(&world);
    let broken = diags
        .iter()
        .filter(|d| d.code.as_deref() == Some("broken-unbreakable"))
        .count();
    assert_eq!(broken, 1, "{diags:?}");
}

/// A full-page box with a border and padding, alone or inside a block with
/// its own, fits the body: its content box is clamped to what the body
/// leaves inside the padding and borders of the block and of the blocks
/// around it (#577).
#[test]
fn a_full_page_box_with_padding_and_a_border_fits_the_body() {
    let cases = [
        (
            "figure.w { min-height: 250mm; border: 1pt solid #000000; padding: 6pt; }\n",
            "#figure(class: \"w\")[]\n",
        ),
        (
            "figure.w { display: space; space-height: 250mm; \
             border: 1pt solid #000000; padding: 6pt; }\n",
            "#figure(class: \"w\")[Answer.]\n",
        ),
        (
            "figure.w { min-height: 250mm; border: 1pt solid #000000; padding: 6pt; }\n\
             figure.o { border: 2pt solid #000000; padding: 5pt; }\n",
            "#figure(class: \"o\")[#figure(class: \"w\")[]]\n",
        ),
        (
            "figure.w { display: space; space-height: 250mm; \
             border: 1pt solid #000000; padding: 6pt; }\n\
             figure.o { border: 2pt solid #000000; padding: 5pt; }\n",
            "#figure(class: \"o\")[#figure(class: \"w\")[Answer.]]\n",
        ),
    ];
    // The heights of the answer spaces' content boxes, by case: the body
    // less the box's padding and border, and less the outer box's and the
    // 11pt above and below the box that it holds.
    let body = Abs::mm(180.0);
    let heights = [
        None,
        Some(body - Abs::pt(14.0)),
        None,
        Some(body - Abs::pt(28.0 + 22.0)),
    ];
    for ((style, text), height) in cases.into_iter().zip(heights) {
        let world = world(style, &format!("Before.\n\n{text}\nAfter.\n"));
        let diags = diagnostics(&world);
        assert!(
            diags
                .iter()
                .all(|d| d.code.as_deref() != Some("page-overflow")),
            "{style}: {diags:?}"
        );
        assert!(
            diags
                .iter()
                .all(|d| d.code.as_deref() != Some("broken-unbreakable")),
            "{style}: {diags:?}"
        );
        // The box fills a page of its own, between the text before it
        // and after it.
        let pages = pages(&world);
        assert_eq!(pages.pages.len(), 3, "{style}");
        if let Some(height) = height {
            assert!(
                close(pages.spaces[0].height, height),
                "{style}: {:?}",
                pages.spaces
            );
        }
    }
}

/// A full-page box in a cell of a grid inside a bordered block fits the
/// body with the borders and padding of the cell, the grid and the block
/// (#577).
#[test]
fn a_full_page_box_in_a_cell_fits_the_body() {
    let world = world(
        "figure.w { min-height: 250mm; border: 1pt solid #000000; padding: 6pt; }\n\
         figure.o { border: 2pt solid #000000; padding: 5pt; }\n\
         cell { padding: 3pt; }\n",
        "Before.\n\n#figure(class: \"o\")[#grid(column-tracks: (1fr))[\n\
         #cell[#figure(class: \"w\")[]]\n]]\n\nAfter.\n",
    );
    let diags = diagnostics(&world);
    assert!(
        diags.iter().all(|d| !matches!(
            d.code.as_deref(),
            Some("page-overflow" | "broken-unbreakable")
        )),
        "{diags:?}"
    );
    assert_eq!(pages(&world).pages.len(), 3);
}

/// Styles of a paper and its key (SPEC §6.3, D-1327-1): the paper leaves
/// the answer out and shows its ruled lines, the key lays the answer over
/// them.
const ANSWER: &str = "figure.answer { rule-lines: 4; rule-spacing: 10mm; space-before: 6pt; \
                      space-after: 9pt; }\n";
const PAPER: &str = "figure.answer { display: space; }\n";
const KEY: &str = "figure.answer { display: overlay; }\n";

/// The pages of a document whose answer is `answer`, with the paper's
/// styles and with the key's.
fn paper_and_key(style: &str, text: &str) -> (Pages, Pages) {
    let of = |variant: &str| pages(&world(&format!("{ANSWER}{style}{variant}"), text));
    (of(PAPER), of(KEY))
}

/// Asserts that every page of the key has the rules of the paper's, where
/// the paper has them.
fn assert_same_rules(paper: &Pages, key: &Pages) {
    assert_eq!(paper.pages.len(), key.pages.len());
    for (paper, key) in paper.pages.iter().zip(&key.pages) {
        let (paper, key) = (page_shapes(paper), page_shapes(key));
        assert_eq!(paper.len(), key.len(), "{paper:?} {key:?}");
        for ((a, w), (b, v)) in paper.iter().zip(&key) {
            assert!(
                close(a.x, b.x) && close(a.y, b.y) && close(*w, *v),
                "{paper:?} {key:?}"
            );
        }
    }
}

#[test]
fn an_answer_stands_on_the_papers_ruled_lines() {
    let text = format!(
        "Question.\n\n#figure(class: \"answer\")[{}]\n\nAfter.\n",
        prose(24)
    );
    let (paper, key) = paper_and_key("", &text);
    assert_same_rules(&paper, &key);
    let rules = page_shapes(&key.pages[0]);
    assert_eq!(rules.len(), 4);
    let lines = page_baselines(&key.pages[0]);
    let (first, last) = (lines[0], lines[lines.len() - 1]);
    // The text around the answer is where the paper has it.
    assert_eq!(vec![first, last], page_baselines(&paper.pages[0]));
    let answer = &lines[1..lines.len() - 1];
    assert!(answer.len() >= 2, "{lines:?}");
    // Each line stands just above its rule, all at one height.
    for (line, (rule, _)) in answer.iter().zip(&rules) {
        assert!(*line < rule.y && rule.y - *line < Abs::pt(6.0), "{lines:?}");
        assert!(close(rule.y - *line, rules[0].0.y - answer[0]), "{lines:?}");
    }
}

/// A key's lines are scaled as its paper's are (D-1336-1).
#[test]
fn an_answer_stands_on_the_papers_scaled_lines() {
    let text = "Question.\n\n#figure(class: \"answer\")[Text.]\n\nAfter.\n";
    let (paper, key) = paper_and_key("figure.answer { space-scale: 50%; }\n", text);
    assert_same_rules(&paper, &key);
    assert_eq!(page_shapes(&key.pages[0]).len(), 2);
}

#[test]
fn inline_formulas_keep_an_answer_on_the_papers_ruled_lines() {
    let text = "#figure(class: \"answer\")[Then $v_1^2 = u^2 + 2 a s$ holds.\n\nSo $v = 3$.]\n";
    let (paper, key) = paper_and_key("", text);
    assert_same_rules(&paper, &key);
}

#[test]
fn an_answer_longer_than_its_ruled_lines_adds_lines() {
    let text = format!("#figure(class: \"answer\")[{}]\n", prose(90));
    let (_, key) = paper_and_key("", &text);
    let lines = page_baselines(&key.pages[0]);
    assert!(lines.len() > 4, "{lines:?}");
    let rules = page_shapes(&key.pages[0]);
    assert_eq!(rules.len(), lines.len());
    for pair in rules.windows(2) {
        assert!(close(pair[1].0.y - pair[0].0.y, Abs::mm(10.0)), "{rules:?}");
    }
}

#[test]
fn an_answers_paragraphs_start_on_the_next_rule() {
    // Whatever spaces, leading and rule spacing they have, and with lists.
    let text =
        "Question.\n\n#figure(class: \"answer\")[First.\n\nSecond.\n\n- Third.\n]\n\nAfter.\n";
    let (paper, key) = paper_and_key(
        "paragraph { space-before: 7pt; space-after: 5pt; leading: 1em; }\n\
         list { space-before: 11pt; }\n",
        text,
    );
    assert_same_rules(&paper, &key);
    let lines = page_baselines(&key.pages[0]);
    assert_eq!(lines.len(), 5, "{lines:?}");
    for i in 1..3 {
        assert!(close(lines[i + 1] - lines[i], Abs::mm(10.0)), "{lines:?}");
    }
}

#[test]
fn text_takes_one_line_of_rules_as_far_apart_as_it_is_high() {
    // The font's ascent and descent are taller than its size.
    let text = "#figure(class: \"answer\")[First.\n\nSecond.]\n";
    let (paper, key) = paper_and_key("figure.answer { rule-spacing: 11pt; }\n", text);
    assert_same_rules(&paper, &key);
    let lines = page_baselines(&key.pages[0]);
    assert!(close(lines[1] - lines[0], Abs::pt(11.0)), "{lines:?}");
}

/// Asserts that the text after the key's answer is where the paper has it.
fn assert_same_end(paper: &Pages, key: &Pages) {
    let (paper, key) = (last_line(paper), last_line(key));
    let same = matches!((paper, key), (Some(a), Some(b)) if close(a, b));
    assert!(same, "{paper:?} {key:?}");
}

/// Where the text of `pages`' first page ends.
fn last_line(pages: &Pages) -> Option<Abs> {
    page_baselines(&pages.pages[0]).last().copied()
}

/// A formula taller than a line, in an answer of six ruled lines.
const TALL: &str =
    "#figure(class: \"answer\")[So\n$ s = (u^2 / 2) / (g / (1 + 1/2)) $\nis it.]\n\nAfter.\n";
const SIX: &str = "figure.answer { rule-spacing: 7mm; rule-lines: 6; }\n";

#[test]
fn a_tall_formula_takes_whole_lines_and_its_rules_stay_behind_it() {
    let (paper, key) = paper_and_key(SIX, TALL);
    let (all, drawn) = (page_shapes(&paper.pages[0]), page_shapes(&key.pages[0]));
    assert_eq!(all.len(), 6);
    let across = all[0].1;
    let rules: Vec<_> = drawn.iter().filter(|(_, w)| close(*w, across)).collect();
    assert_eq!(rules.len(), 6, "{drawn:?}");
    for ((a, _), (b, _)) in all.iter().zip(&rules) {
        assert!(close(a.y, b.y), "{drawn:?}");
    }
    assert_same_end(&paper, &key);
}

#[test]
fn grid_snap_align_places_a_formula_in_the_lines_it_takes() {
    // Fraction bars show where the formula stands.
    let bar = |align: &str| {
        let (paper, key) = paper_and_key(
            &format!("{SIX}figure.answer math {{ grid-snap-align: {align}; }}\n"),
            TALL,
        );
        let across = page_shapes(&paper.pages[0])[0].1;
        // The text after it is on the same line whatever its place.
        assert_same_end(&paper, &key);
        page_shapes(&key.pages[0])
            .iter()
            .filter(|(_, w)| !close(*w, across))
            .map(|(p, _)| p.y)
            .min()
            .expect("a fraction bar")
    };
    let (below, centre, above) = (bar("below"), bar("centre"), bar("above"));
    assert!(
        below < centre && centre < above,
        "{below:?} {centre:?} {above:?}"
    );
    assert!(close(centre - below, above - centre));
}

#[test]
fn grid_snap_sets_an_answers_pitch() {
    let text = "#figure(class: \"answer\")[First.\n\nSecond.]\n\nAfter.\n";
    let step = |snap: &str| {
        let (paper, key) = paper_and_key(
            &format!("figure.answer paragraph {{ grid-snap: {snap}; }}\n"),
            text,
        );
        // The rules, and so the block, stay as they are.
        assert_same_rules(&paper, &key);
        assert_same_end(&paper, &key);
        let lines = page_baselines(&key.pages[0]);
        lines[1] - lines[0]
    };
    assert!(close(step("auto"), Abs::mm(10.0)));
    assert!(close(step("0.5"), Abs::mm(5.0)));
    assert!(step("none") < Abs::mm(9.0));
}

#[test]
fn padding_inside_an_answer_keeps_the_text_after_it_on_the_rules() {
    let text = "#figure(class: \"answer\")[First.\n\n#figure(class: \"box\")[Second.]\n\nThird.]\n\nAfter.\n";
    let (paper, key) = paper_and_key(
        "figure.box { padding: 4pt; border: 1pt solid #ff0000; }\n",
        text,
    );
    let lines = page_baselines(&key.pages[0]);
    let all = page_shapes(&paper.pages[0]);
    assert!(close(lines[1] - lines[0], Abs::mm(10.0)), "{lines:?}");
    // The box's foot takes room on the third line, whose text stays on it.
    assert!(close(lines[2] - lines[1], Abs::mm(10.0)), "{lines:?}");
    assert_eq!(all.len(), 4);
    assert_same_end(&paper, &key);
}

#[test]
fn a_figure_in_an_answer_stays_on_its_lines() {
    let text =
        "#figure(class: \"answer\")[First.\n\n#figure(class: \"box\")[]\n\nThird.]\n\nAfter.\n";
    let (paper, key) = paper_and_key("figure.box { placement: top; min-height: 12mm; }\n", text);
    let lines = page_baselines(&key.pages[0]);
    // It takes the second line and some of the third, whose text is clear
    // of it.
    assert!(close(lines[1] - lines[0], Abs::mm(20.0)), "{lines:?}");
    assert_same_end(&paper, &key);
}

#[test]
fn an_answer_on_its_rules_breaks_where_the_paper_does() {
    let mut before = String::new();
    for _ in 0..5 {
        before.push_str(&prose(60));
        before.push_str("\n\n");
    }
    let text = format!(
        "{before}#figure(class: \"answer\")[First.\n\n{}\n\nLast.]\n\nAfter.\n",
        prose(40)
    );
    for style in [
        "figure.answer { rule-lines: 12; }\n",
        "figure.answer { rule-lines: 12; rule-breakable: true; }\n",
        "figure.answer { rule-lines: 25; }\n",
        "figure.answer { rule-lines: 25; rule-breakable: true; }\n",
    ] {
        let (paper, key) = paper_and_key(style, &text);
        assert_eq!(rules_per_page(&paper), rules_per_page(&key), "{style}");
        assert_same_rules(&paper, &key);
    }
}

#[test]
fn an_answer_on_its_rules_snaps_to_the_grid_as_the_paper_does() {
    let text = format!(
        "Question.\n\n#figure(class: \"answer\")[{}]\n\nAfter.\n",
        prose(18)
    );
    let (paper, key) = paper_and_key("page { baseline-grid: 13pt; }\n", &text);
    assert_same_rules(&paper, &key);
    assert_same_end(&paper, &key);
}

#[test]
fn an_overlay_without_a_space_is_a_block_and_its_rules_may_be_blank() {
    let text = "#figure(class: \"answer\")[First.\n\nSecond.]\n";
    let none = pages(&world("figure.answer { display: overlay; }\n", text));
    assert!(page_shapes(&none.pages[0]).is_empty());
    let blank = pages(&world(
        &format!("{ANSWER}{KEY}figure.answer {{ rule-stroke: none; }}\n"),
        text,
    ));
    assert!(page_shapes(&blank.pages[0]).is_empty());
    let lines = page_baselines(&blank.pages[0]);
    assert!(close(lines[1] - lines[0], Abs::mm(10.0)), "{lines:?}");
}

#[test]
fn an_answer_lies_over_a_plain_space() {
    let text = "Question.\n\n#figure(class: \"space\")[First.\n\nSecond.]\n\nAfter.\n";
    let base = "figure.space { border: 1pt solid #000000; padding: 4pt; ";
    let of = |size: &str, display: &str| {
        let style = format!("{base}{size} display: {display}; }}\n");
        last_line(&pages(&world(&style, text))).expect("text after the space")
    };
    for size in [
        "space-height: 40mm;",
        "space-scale: 2;",
        "min-height: 40mm;",
    ] {
        let (paper, key) = (of(size, "space"), of(size, "overlay"));
        assert!(close(paper, key), "{size} {paper:?} {key:?}");
        assert!(of(size, "block") <= key, "{size}");
    }
    // One too small for the answer grows to hold it.
    let small = of("space-height: 2mm;", "overlay");
    assert!(small > of("space-height: 2mm;", "space"));
    assert!(close(small, of("space-height: 2mm;", "block")));
}

#[test]
fn a_plain_space_breaks_only_where_the_paper_may() {
    let text = format!(
        "{}\n\n#figure(class: \"space\")[First.]\n\nAfter.\n",
        prose(200)
    );
    for breakable in ["false", "true"] {
        let of = |display: &str| {
            pages(&world(
                &format!(
                    "figure.space {{ border: 1pt solid #000000; space-height: 150mm; \
                     space-breakable: {breakable}; display: {display}; }}\n"
                ),
                &text,
            ))
        };
        let (paper, key) = (of("space"), of("overlay"));
        assert_eq!(paper.pages.len(), key.pages.len(), "{breakable}");
        let last = |p: &Pages| page_baselines(&p.pages[p.pages.len() - 1]).last().copied();
        let same = matches!((last(&paper), last(&key)), (Some(a), Some(b)) if close(a, b));
        assert!(same, "{breakable}");
    }
}

#[test]
fn a_sized_block_in_an_answer_pushes_the_text_after_it_to_a_rule() {
    let text = "#figure(class: \"answer\")[First.\n\n#figure(class: \"box\")[Second.]\n\n\
                Third.]\n\nAfter.\n";
    let (paper, key) = paper_and_key("figure.box { min-height: 18mm; }\n", text);
    assert_same_rules(&paper, &key);
    let lines = page_baselines(&key.pages[0]);
    assert!(close(lines[2] - lines[1], Abs::mm(20.0)), "{lines:?}");
    assert_same_end(&paper, &key);
}

/// How many shapes as wide as the body `pages` draw on each page: the
/// ruled lines.
fn wide_shapes(pages: &Pages, width: Abs) -> Vec<Vec<Abs>> {
    pages
        .pages
        .iter()
        .map(|p| {
            page_shapes(p)
                .iter()
                .filter(|(_, w)| close(*w, width))
                .map(|(at, _)| at.y)
                .collect()
        })
        .collect()
}

#[test]
fn an_answer_stays_on_its_rules_after_a_page_break() {
    // The box ends between two rules at the foot of the first page.
    let text = format!(
        "{}\n\n#figure(class: \"answer\")[First.\n\n#figure(class: \"box\")[]\n\n{}]\n",
        prose(150),
        prose(60)
    );
    for height in ["14mm", "24mm", "34mm", "44mm", "54mm"] {
        let style = format!(
            "figure.answer {{ rule-lines: 14; rule-breakable: true; }}\n\
             figure.box {{ min-height: {height}; }}\n"
        );
        let (paper, key) = paper_and_key(&style, &text);
        let width = page_shapes(&paper.pages[1])[0].1;
        assert_eq!(key.pages.len(), 2, "{height}");
        let rules = &wide_shapes(&key, width)[1];
        let lines = page_baselines(&key.pages[1]);
        assert!(lines.len() > 1, "{height} {lines:?}");
        for line in &lines {
            // Each has a rule just below it.
            let under = rules
                .iter()
                .any(|r| *r > *line && *r - *line < Abs::pt(6.0));
            assert!(under, "{height} {lines:?} {rules:?}");
        }
        let drawn: usize = wide_shapes(&key, width).iter().map(Vec::len).sum();
        assert_eq!(drawn, 14, "{height}");
    }
}

#[test]
fn an_answer_draws_the_papers_rules_in_a_taller_box() {
    let text = "#figure(class: \"answer\")[First.]\n\nAfter.\n";
    let (paper, key) = paper_and_key("figure.answer { min-height: 90mm; }\n", text);
    assert_same_rules(&paper, &key);
    assert_same_end(&paper, &key);
}

#[test]
fn an_answer_does_not_float_away_from_its_space() {
    // Neither the answer, with the default placement, nor what is in it.
    let text = format!(
        "{}\n\n#figure(class: \"answer\")[First.]\n\n{}\n\n{}\n",
        prose(170),
        prose(20),
        prose(20)
    );
    let (paper, key) = paper_and_key("figure.answer { rule-lines: 8; }\n", &text);
    assert_same_rules(&paper, &key);
    let text = "Before.\n\n#figure(class: \"plain\")[First.\n\n\
                #figure(class: \"top\")[Second.]]\n\nAfter.\n";
    let key = pages(&world(
        "figure.plain { space-height: 60mm; display: overlay; }\n\
         figure.top { placement: top; min-height: 20mm; }\n",
        text,
    ));
    let plain = pages(&world("", "Before.\n"));
    assert_eq!(
        page_baselines(&key.pages[0])[0],
        page_baselines(&plain.pages[0])[0]
    );
}

#[test]
fn a_breakable_plain_space_breaks_where_the_papers_does() {
    let text = format!(
        "{}\n\n#figure(class: \"space\")[First.\n\nSecond.]\n\nAfter.\n",
        prose(150)
    );
    for frame in ["", "border: 1pt solid #000000;"] {
        let of = |display: &str| {
            pages(&world(
                &format!(
                    "figure.space {{ space-height: 120mm; space-breakable: true; {frame} \
                     display: {display}; }}\n"
                ),
                &text,
            ))
        };
        let (paper, key) = (of("space"), of("overlay"));
        assert_eq!((paper.pages.len(), key.pages.len()), (2, 2), "{frame}");
        let last = |p: &Pages| page_baselines(&p.pages[1])[0];
        // Slices end on whole steps from other places, less than one apart.
        let apart = (last(&paper) - last(&key)).to_pt().abs();
        assert!(apart < Abs::mm(8.0).to_pt(), "{frame} {apart:?}");
    }
}

#[test]
fn an_unframed_space_is_as_tall_under_its_answer() {
    let text = "Question.\n\n#figure(class: \"space\")[First.\n\nSecond.]\n\nAfter.\n";
    let of = |display: &str| {
        pages(&world(
            &format!(
                "figure.space paragraph {{ space-before: 20pt; space-after: 14pt; }}\n\
                 figure.space {{ display: {display}; }}\n"
            ),
            text,
        ))
    };
    assert_same_end(&of("space"), &of("overlay"));
}

#[test]
fn an_answer_beside_a_float_starts_below_it_on_its_rules() {
    let text = "#figure(class: \"side\")[]\n\nShort.\n\n\
                #figure(class: \"answer\")[First.\n\nSecond.]\n\nAfter.\n";
    let (paper, key) = paper_and_key(
        "figure.side { placement: wrap; width: 40%; min-height: 30mm; }\n",
        text,
    );
    assert_same_rules(&paper, &key);
    assert_same_end(&paper, &key);
}

#[test]
fn a_finer_grid_keeps_its_lines_whatever_the_alignment() {
    let text = "#figure(class: \"answer\")[First.\n\nSecond.]\n";
    for align in ["below", "centre", "above"] {
        let style =
            format!("figure.answer paragraph {{ grid-snap: 1/2; grid-snap-align: {align}; }}\n");
        let lines = page_baselines(&paper_and_key(&style, text).1.pages[0]);
        assert!(
            close(lines[1] - lines[0], Abs::mm(5.0)),
            "{align} {lines:?}"
        );
    }
}

#[test]
fn a_formula_lies_over_ruled_lines_of_its_own() {
    let text = "Question.\n\n$ x = y / z $\n\nAfter.\n";
    for display in ["overlay", "block"] {
        let drawn = pages(&world(
            &format!("math {{ display: {display}; rule-lines: 6; }}\n"),
            text,
        ));
        // Its lines and its fraction bar.
        assert_eq!(page_shapes(&drawn.pages[0]).len(), 7, "{display}");
    }
}

#[test]
fn a_table_in_an_answer_keeps_its_rows_together() {
    let text = "#figure(class: \"answer\")[#grid[\n| a | b |\n| c | d |\n| e | f |\n]]\n\nAfter.\n";
    let rows = |align: &str| {
        let (paper, key) = paper_and_key(
            &format!(
                "figure.answer {{ rule-lines: 8; }}\n\
                 grid {{ grid-snap: block; grid-snap-align: {align}; }}\n"
            ),
            text,
        );
        assert_same_end(&paper, &key);
        let width = page_shapes(&paper.pages[0])[0].1;
        assert_eq!(wide_shapes(&paper, width)[0].len(), 8);
        page_baselines(&key.pages[0])
    };
    let (below, centre) = (rows("below"), rows("centre"));
    let by = centre[0] - below[0];
    assert!(by > Abs::pt(0.1), "{below:?} {centre:?}");
    for i in 0..3 {
        assert!(close(centre[i] - below[i], by), "{below:?} {centre:?}");
    }
}

#[test]
fn rules_in_the_leading_between_lines_are_drawn() {
    let text = format!("#figure(class: \"answer\")[{}]\n\nAfter.\n", prose(70));
    for snap in ["none", "block"] {
        let style = format!(
            "figure.answer {{ rule-lines: 12; }}\n\
             figure.answer paragraph {{ grid-snap: {snap}; leading: 1.4em; }}\n"
        );
        let (paper, key) = paper_and_key(&style, &text);
        assert!(page_baselines(&key.pages[0]).len() > 4);
        assert_same_rules(&paper, &key);
    }
}

#[test]
fn nested_overlays_are_measured_once_each() {
    // Measured twice at each level, the innermost would be set 3^24 times.
    let depth = 24;
    let text = format!(
        "{}Deep.{}\n",
        "#figure(class: \"space\")[".repeat(depth),
        "]".repeat(depth)
    );
    let set = pages(&world(
        "figure.space { display: overlay; space-breakable: true; space-scale: 1.01; }\n",
        &text,
    ));
    assert_eq!(page_baselines(&set.pages[0]).len(), 1);
}

#[test]
fn an_empty_breakable_space_breaks_under_its_answer_too() {
    for body in ["", "$ x = y / z $"] {
        let text = format!(
            "{}\n\n#figure(class: \"space\")[{body}]\n\nAfter.\n",
            prose(150)
        );
        let of = |display: &str| {
            pages(&world(
                &format!(
                    "figure.space {{ space-height: 120mm; space-breakable: true; \
                     display: {display}; }}\n"
                ),
                &text,
            ))
        };
        let (paper, key) = (of("space"), of("overlay"));
        assert_eq!((paper.pages.len(), key.pages.len()), (2, 2), "{body}");
        let last = |p: &Pages| page_baselines(&p.pages[1])[0].to_pt();
        let apart = (last(&paper) - last(&key)).abs();
        assert!(apart < Abs::mm(8.0).to_pt(), "{body} {apart}");
    }
}

#[test]
fn a_plain_space_on_the_pages_grid_is_as_tall_under_its_answer() {
    let text = format!(
        "Question.\n\n#figure(class: \"space\")[{}]\n\nAfter.\n",
        prose(40)
    );
    let of = |display: &str| {
        pages(&world(
            &format!(
                "page {{ baseline-grid: 14pt; }}\n\
                 figure.space {{ space-height: 60mm; display: {display}; }}\n"
            ),
            &text,
        ))
    };
    assert_same_end(&of("space"), &of("overlay"));
}

#[test]
fn hidden_content_in_an_answer_keeps_the_rules_even() {
    let text = "#figure(class: \"answer\")[First.\n\n\
                #figure(class: \"gone\")[One.\n\nTwo.\n\nThree.]\n\n\
                After hidden.\n\nNext.]\n\nAfter.\n";
    let (paper, key) = paper_and_key(
        "figure.answer { rule-lines: 7; }\nfigure.gone { display: hidden; }\n",
        text,
    );
    assert_same_rules(&paper, &key);
    assert_same_end(&paper, &key);
}

#[test]
fn a_block_of_several_lines_is_aligned_as_one() {
    let text =
        "#figure(class: \"answer\")[First.\n\n#figure(class: \"inner\")[]\n\nLast.]\n\nAfter.\n";
    for align in ["below", "centre", "above"] {
        let (paper, key) = paper_and_key(
            &format!(
                "figure.answer {{ rule-lines: 6; }}\n\
                 figure.inner {{ rule-lines: 2; rule-spacing: 6mm; rule-stroke: 1pt solid; \
                 grid-snap-align: {align}; padding: 0pt 5pt; }}\n"
            ),
            text,
        );
        let width = page_shapes(&paper.pages[0])[0].1;
        assert_eq!(wide_shapes(&key, width)[0].len(), 6, "{align}");
        let inner: Vec<Abs> = page_shapes(&key.pages[0])
            .iter()
            .filter(|(_, w)| !close(*w, width))
            .map(|(at, _)| at.y)
            .collect();
        assert_eq!(inner.len(), 2, "{align}");
        assert!(
            close(inner[1] - inner[0], Abs::mm(6.0)),
            "{align} {inner:?}"
        );
        assert_same_end(&paper, &key);
    }
}

#[test]
fn an_answer_in_an_answer_keeps_the_outer_rules() {
    let text = "#figure(class: \"answer\")[First.\n\n#figure(class: \"inner\")[Second.]\n\n\
                Last.]\n\nAfter.\n";
    let (paper, key) = paper_and_key(
        "figure.answer { rule-lines: 6; }\n\
         figure.inner { display: overlay; rule-lines: 4; rule-spacing: 7mm; padding: 0pt 5pt; }\n",
        text,
    );
    let width = page_shapes(&paper.pages[0])[0].1;
    let (paper_rules, key_rules) = (wide_shapes(&paper, width), wide_shapes(&key, width));
    assert_eq!(key_rules[0].len(), 6);
    let mut pairs = paper_rules[0].iter().zip(&key_rules[0]);
    assert!(pairs.all(|(a, b)| close(*a, *b)), "{key_rules:?}");
    assert_same_end(&paper, &key);
}

#[test]
fn a_breakable_space_in_an_answer_keeps_its_height() {
    let text = "#figure(class: \"answer\")[#figure(class: \"plain\")[One.\n\nTwo.\n\nThree.]\n\n\
                Last.]\n\nAfter.\n";
    for breakable in ["false", "true"] {
        let (paper, key) = paper_and_key(
            &format!(
                "figure.answer {{ rule-lines: 12; }}\n\
                 figure.plain {{ display: overlay; space-height: 48mm; \
                 space-breakable: {breakable}; }}\n"
            ),
            text,
        );
        // Below the 48mm, on the next line clear of them.
        let lines = page_baselines(&key.pages[0]);
        assert!(
            close(lines[3] - lines[0], Abs::mm(50.0)),
            "{breakable} {lines:?}"
        );
        assert_same_rules(&paper, &key);
    }
}

#[test]
fn a_widened_block_in_an_answer_keeps_the_width_of_its_lines() {
    // The space's rules do not reach into the margin column, so a block in
    // the answer that asks to does not either: its lines are those the
    // paper counted (#1679).
    let style = "page { margin-column: outer, width 30mm, gap 5mm; }\n.wide { extend: outer; }\n\
                 figure.answer { rule-lines: 8; rule-spacing: 8mm; }\n";
    let text = format!(
        "Question.\n\n#figure(class: \"answer\")[#section(class: \"wide\")[{}]]\n\nAfter.\n",
        prose(40)
    );
    let (paper, key) = paper_and_key(style, &text);
    assert_same_rules(&paper, &key);
    assert_same_end(&paper, &key);
    assert!(
        diagnostics(&world(&format!("{ANSWER}{style}{KEY}"), &text))
            .iter()
            .all(|d| !d.message.contains("extend")),
    );
}

#[test]
fn a_breakable_space_in_an_answer_breaks_over_its_lines() {
    // The inner space is taller than a page: its empty part is lines of
    // the outer answer, a page break between any two (#1679).
    let text = "Question.\n\n#figure(class: \"answer\")[First.\n\n#figure(class: \"space\")[Inner.]\n\nLast.]\n\nAfter.\n";
    let world = world(
        &format!(
            "{ANSWER}{KEY}figure.answer {{ rule-lines: 2; rule-spacing: 8mm; rule-breakable: true; }}\n\
             figure.space {{ space-height: 250mm; space-breakable: true; display: overlay; }}\n"
        ),
        text,
    );
    let set = pages(&world);
    let rules: Vec<usize> = set.pages.iter().map(|p| page_shapes(p).len()).collect();
    assert_eq!(set.pages.len(), 2, "{rules:?}");
    // The answer's lines run on past the foot of the first page, 8mm apart,
    // as many as the inner space and the text around it take.
    let total: usize = rules.iter().sum();
    let expected = (250.0_f64 / 8.0).ceil() as usize + 2;
    assert!(total + 1 >= expected && total <= expected + 1, "{rules:?}");
    assert!(rules[0] > 15 && rules[1] > 5, "{rules:?}");
}

#[test]
fn a_table_in_an_answer_sets_its_cells_on_the_lines() {
    let text = format!(
        "Question.\n\n#figure(class: \"answer\")[First.\n\n#grid[\n| Mass | {} |\n| Speed | Slow |\n]\n\nLast.]\n\nAfter.\n",
        prose(12)
    );
    let (paper, key) = paper_and_key(
        "figure.answer { rule-lines: 8; rule-spacing: 8mm; }\ncell { padding: 1mm; }\n\
         grid { grid-snap: rows; border-top: none; border-bottom: none; }\n",
        &text,
    );
    assert_same_rules(&paper, &key);
    assert_same_end(&paper, &key);
    // Every line of the answer, with `grid-snap: rows` in the cells too,
    // stands just above a rule.
    let rules: Vec<Abs> = page_shapes(&key.pages[0])
        .iter()
        .filter(|(_, w)| *w > Abs::mm(100.0))
        .map(|(p, _)| p.y)
        .collect();
    let lines = page_baselines(&key.pages[0]);
    let answer = &lines[1..lines.len() - 1];
    assert!(answer.len() >= 5, "{lines:?}");
    let gap = rules[0] - answer[0];
    for line in answer {
        assert!(
            rules.iter().any(|r| close(*r - *line, gap)),
            "{line:?} {rules:?} {lines:?}"
        );
    }
}

/// The baselines of the answer on the key's first page, and the paper's
/// rules there, of a document with a table in its answer.
fn table_lines(style: &str, words: usize) -> (Vec<Abs>, Vec<Abs>) {
    let text = format!(
        "Question.\n\n#figure(class: \"answer\")[First.\n\n#grid[\n| Mass | {} |\n| Speed | Slow |\n]\n\nLast.]\n\nAfter.\n",
        prose(words)
    );
    let (paper, key) = paper_and_key(
        &format!(
            "figure.answer {{ rule-lines: 8; rule-spacing: 8mm; }}\ncell {{ padding: 1mm; }}\n{style}"
        ),
        &text,
    );
    let rules = page_shapes(&paper.pages[0])
        .iter()
        .map(|(p, _)| p.y)
        .collect();
    let lines = page_baselines(&key.pages[0]);
    (lines[1..lines.len() - 1].to_vec(), rules)
}

#[test]
fn a_table_in_an_answer_stays_on_the_lines_however_it_aligns() {
    // The grid keeps its rules above and below; whatever `grid-snap-align`
    // asks, its cells' lines stand on the answer's (#1679).
    for align in ["below", "centre", "above"] {
        let (answer, rules) = table_lines(
            &format!("grid {{ grid-snap: rows; grid-snap-align: {align}; }}\n"),
            12,
        );
        let gap = rules[0] - answer[0];
        for line in &answer {
            assert!(
                rules.iter().any(|r| close(*r - *line, gap)),
                "{align} {line:?} {rules:?} {answer:?}"
            );
        }
    }
}

#[test]
fn a_table_keeps_its_own_spacing_in_an_answer_as_on_a_pages_grid() {
    // Unless its rows are whole lines, a table snaps as a block, as on a
    // page's grid: the lines of its cells keep their own leading, and what
    // follows it is on the answer's lines again.
    for snap in ["auto", "block", "lines", "none"] {
        let (answer, rules) = table_lines(&format!("grid {{ grid-snap: {snap}; }}\n"), 30);
        let gap = rules[0] - answer[0];
        let on = |line: &Abs| rules.iter().any(|r| close(*r - *line, gap));
        assert!(!answer.iter().all(on), "{snap} {answer:?} {rules:?}");
        assert!(answer.last().is_some_and(on), "{snap} {answer:?} {rules:?}");
    }
}

#[test]
fn a_ruled_space_in_a_cell_of_an_answer_draws_its_own_lines() {
    let text = "Question.\n\n#figure(class: \"answer\")[First.\n\n#grid[\n| Mass | #figure(class: \"inner\")[Heavy.] |\n]\n\nLast.]\n\nAfter.\n";
    let style = "figure.answer { rule-lines: 8; rule-spacing: 8mm; }\n\
                 figure.inner { rule-lines: 3; rule-spacing: 6mm; display: overlay; }\n\
                 grid { border-top: none; border-bottom: none; }\n";
    for snap in ["auto", "rows"] {
        let (paper, key) = paper_and_key(&format!("{style}grid {{ grid-snap: {snap}; }}\n"), text);
        let (paper, key) = (page_shapes(&paper.pages[0]), page_shapes(&key.pages[0]));
        // The paper's rules and the inner space's, narrower, in its cell.
        let narrow = key.iter().filter(|(_, w)| *w < Abs::mm(100.0)).count();
        assert!(narrow >= 3, "{paper:?} {key:?}");
        assert!(key.len() >= paper.len() + 3, "{paper:?} {key:?}");
    }
}

#[test]
fn a_sized_block_that_asks_to_extend_keeps_its_width_in_an_answer() {
    // Inside an answer `extend` widens nothing, and the block still takes
    // the width it asks for (#1679).
    let style = "page { margin-column: outer, width 30mm, gap 5mm; }\n\
                 .wide { extend: outer; width: 50%; }\n\
                 figure.answer { rule-lines: 12; rule-spacing: 8mm; }\n";
    let text = format!(
        "Question.\n\n#figure(class: \"answer\")[#section(class: \"wide\")[{}]]\n\nAfter.\n",
        prose(20)
    );
    let narrow = pages(&world(&format!("{ANSWER}{style}{KEY}"), &text));
    let full = pages(&world(
        &format!("{ANSWER}{style}.wide {{ width: auto; }}\n{KEY}"),
        &text,
    ));
    // Half as wide, it takes more of the lines.
    let count = |p: &Pages| page_baselines(&p.pages[0]).len();
    assert!(
        count(&narrow) > count(&full) + 1,
        "{} {}",
        count(&narrow),
        count(&full)
    );
}

#[test]
fn an_answer_in_a_column_set_counts_its_lines_at_the_columns_width() {
    // At the body's width the key's content takes two lines, in a column
    // four: the empty lines below it are counted at the column's (#1679).
    let text = format!(
        "#section(class: \"two\")[Question.\n\n#figure(class: \"answer\")[{}]\n\nAfter.]\n",
        prose(18)
    );
    let style = ".two { columns: 2; column-gap: 6mm; }\n\
                 figure.answer { rule-lines: 6; rule-spacing: 8mm; }\n";
    let of = |variant: &str| pages(&world(&format!("{ANSWER}{style}{variant}"), &text));
    let (paper, key) = (of(PAPER), of(KEY));
    assert_same_rules(&paper, &key);
    assert_same_end(&paper, &key);
}

#[test]
fn a_column_set_in_an_answer_stands_on_its_lines() {
    // The set is as tall as its columns, not as its content in one: the key
    // has the paper's lines, and the columns' lines stand on them (#1679).
    let text = format!(
        "Question.\n\n#figure(class: \"answer\")[#section(class: \"two\")[{}]]\n\nAfter.\n",
        prose(40)
    );
    let style = ".two { columns: 2; column-gap: 6mm; }\n\
                 figure.answer { rule-lines: 10; rule-spacing: 8mm; }\n";
    let of = |variant: &str| pages(&world(&format!("{ANSWER}{style}{variant}"), &text));
    let (paper, key) = (of(PAPER), of(KEY));
    assert_same_rules(&paper, &key);
    assert_same_end(&paper, &key);
    let rules: Vec<Abs> = page_shapes(&paper.pages[0])
        .iter()
        .map(|(p, _)| p.y)
        .collect();
    let lines = page_baselines(&key.pages[0]);
    let answer = &lines[1..lines.len() - 1];
    assert!(answer.len() >= 3, "{lines:?}");
    let gap = rules[0] - answer[0];
    for line in answer {
        assert!(
            rules.iter().any(|r| close(*r - *line, gap)),
            "{line:?} {rules:?} {lines:?}"
        );
    }
}

#[test]
fn a_short_column_set_keeps_its_columns_with_an_answer() {
    // The lines of an answer over a space are counted in the set's columns,
    // so `column-min-lines` leaves the set in them, in an answer or around
    // one (SPEC §13.2, D-1344-1).
    let inside = format!(
        "Question.\n\n#figure(class: \"answer\")[#section(class: \"two\")[{}]]\n\nAfter.\n",
        prose(40)
    );
    let around = format!(
        "#section(class: \"two\")[Question.\n\n#figure(class: \"answer\")[{}]\n\nAfter.]\n",
        prose(18)
    );
    let style = |rules: &str| {
        format!(
            ".two {{ columns: 2; column-gap: 6mm; {rules} }}\n\
             figure.answer {{ rule-lines: 10; rule-spacing: 8mm; }}\n"
        )
    };
    for text in [inside, around] {
        let of = |rules: &str| pages(&world(&format!("{ANSWER}{}{KEY}", style(rules)), &text));
        assert_eq!(of("").hashes, of("column-min-lines: 40;").hashes);
    }
}

#[test]
fn a_column_set_taller_than_an_answer_grows_it_by_whole_lines() {
    // Its columns take more lines than the space has: the key grows by
    // the lines they take past them, and the set draws its rules.
    let text = format!(
        "Question.\n\n#figure(class: \"answer\")[#section(class: \"two\")[{}]]\n\nAfter.\n",
        prose(160)
    );
    let style = ".two { columns: 2; column-gap: 6mm; }\n\
                 figure.answer { rule-lines: 3; rule-spacing: 8mm; }\n";
    let key = pages(&world(&format!("{ANSWER}{style}{KEY}"), &text));
    let rules: Vec<Abs> = page_shapes(&key.pages[0])
        .iter()
        .map(|(p, _)| p.y)
        .collect();
    assert!(rules.len() > 3, "{rules:?}");
    for pair in rules.windows(2) {
        assert!(close(pair[1] - pair[0], Abs::mm(8.0)), "{rules:?}");
    }
    // The text after the answer stands below its last rule.
    let after = *page_baselines(&key.pages[0]).last().unwrap();
    assert!(after > *rules.last().unwrap(), "{after:?} {rules:?}");
    let lines = page_baselines(&key.pages[0]);
    let gap = rules[0] - lines[1];
    for line in &lines[1..lines.len() - 1] {
        assert!(
            rules.iter().any(|r| close(*r - *line, gap)),
            "{line:?} {rules:?}"
        );
    }
}

#[test]
fn an_answer_across_a_column_sets_columns_counts_its_lines_at_their_width() {
    let text = format!(
        "#section(class: \"two\")[Question.\n\n#section(class: \"wide\")[#figure(class: \"answer\")[{}]]\n\nAfter.]\n",
        prose(30)
    );
    let style = ".two { columns: 2; column-gap: 6mm; }\n.wide { column-span: all; }\n\
                 figure.answer { rule-lines: 6; rule-spacing: 8mm; }\n";
    let of = |variant: &str| pages(&world(&format!("{ANSWER}{style}{variant}"), &text));
    let (paper, key) = (of(PAPER), of(KEY));
    assert_same_rules(&paper, &key);
    assert_same_end(&paper, &key);
}

#[test]
fn a_column_set_with_a_footnote_in_an_answer_keeps_the_papers_lines() {
    // The note goes to the foot of the page, and takes none of the lines.
    let text = format!(
        "Question.\n\n#figure(class: \"answer\")[#section(class: \"two\")[{}#footnote[A note.] {}]]\n\nAfter.\n",
        prose(20),
        prose(20)
    );
    let style = ".two { columns: 2; column-gap: 6mm; }\n\
                 figure.answer { rule-lines: 10; rule-spacing: 8mm; }\n";
    let of = |variant: &str| pages(&world(&format!("{ANSWER}{style}{variant}"), &text));
    let (paper, key) = (of(PAPER), of(KEY));
    let count = |p: &Pages| {
        page_shapes(&p.pages[0])
            .iter()
            .filter(|(_, w)| *w > Abs::mm(100.0))
            .count()
    };
    assert_eq!(count(&paper), count(&key));
}

#[test]
fn a_spanning_block_inside_a_section_of_a_set_counts_an_answer_at_the_sets_width() {
    let text = format!(
        "#section(class: \"two\")[#section[Question.\n\n#section(class: \"wide\")[#figure(class: \"answer\")[{}]]]\n\nAfter.]\n",
        prose(30)
    );
    let style = ".two { columns: 2; column-gap: 6mm; }\n.wide { column-span: all; }\n\
                 figure.answer { rule-lines: 6; rule-spacing: 8mm; }\n";
    let of = |variant: &str| pages(&world(&format!("{ANSWER}{style}{variant}"), &text));
    let (paper, key) = (of(PAPER), of(KEY));
    assert_same_rules(&paper, &key);
    assert_same_end(&paper, &key);
}

#[test]
fn a_column_set_that_snaps_as_a_block_counts_as_tall_as_its_columns() {
    let text = format!(
        "Question.\n\n#figure(class: \"answer\")[#section(class: \"two\")[{}]]\n\nAfter.\n",
        prose(40)
    );
    let style = ".two { columns: 2; column-gap: 6mm; grid-snap: block; }\n\
                 figure.answer { rule-lines: 10; rule-spacing: 8mm; }\n";
    let of = |variant: &str| pages(&world(&format!("{ANSWER}{style}{variant}"), &text));
    let (paper, key) = (of(PAPER), of(KEY));
    assert_same_rules(&paper, &key);
    assert_same_end(&paper, &key);
}

#[test]
fn an_answer_over_graph_paper_stands_on_its_lines() {
    let text = format!(
        "Question.\n\n#figure(class: \"space\")[{}\n\nSecond.]\n\nAfter.\n",
        prose(30)
    );
    // The grid is counted from the top of the border box, whatever the
    // border and padding take.
    for (levels, step) in [
        ("5mm 0.3pt #c4c4c4", 5.0),
        ("2mm 0.3pt #c4c4c4, 10mm 0.6pt #808080", 2.0),
    ] {
        for inset in [
            "",
            "border: 0.5pt solid #000000;",
            "border: 1pt solid #000000; padding: 4pt;",
        ] {
            let of = |display: &str| {
                let style = format!(
                    "figure.space {{ background-grid: {levels}; space-height: 60mm; {inset} \
                     display: {display}; }}\n"
                );
                pages(&world(&style, &text))
            };
            let (paper, key) = (of("space"), of("overlay"));
            assert_same_end(&paper, &key);
            let mut lines = page_baselines(&key.pages[0]);
            lines.pop();
            let answer = &lines[1..];
            assert!(answer.len() > 2, "{lines:?}");
            let step = Abs::mm(step);
            for pair in answer.windows(2) {
                let squares = (pair[1] - pair[0]).to_pt() / step.to_pt();
                assert!(
                    squares > 0.5 && (squares - squares.round()).abs() < 0.01,
                    "{lines:?}"
                );
            }
            // The box starts where the paper has its own.
            let top = box_top(&key.pages[0]);
            assert!(close(top, box_top(&paper.pages[0])));
            let above = (answer[0] - top).to_pt().rem_euclid(step.to_pt());
            // The first line is in the first square that holds it.
            let within = if inset.contains("padding") {
                27.0
            } else {
                17.0
            };
            assert!((answer[0] - top).to_pt() < within, "{lines:?}");
            // A line of text ends just above a line of the grid.
            let descent = step.to_pt() - above;
            assert!((2.0..5.5).contains(&descent), "{descent} {lines:?}");
        }
    }
}

/// The top of the highest shape on a page.
fn box_top(page: &Page) -> Abs {
    let tops = page_shapes(page).into_iter().map(|(p, _)| p.y.to_pt());
    Abs::pt(tops.fold(f64::INFINITY, f64::min))
}

#[test]
fn a_breakable_space_of_graph_paper_is_as_tall_as_the_papers() {
    let text = format!(
        "Question.\n\n#figure(class: \"space\")[{}]\n\nAfter.\n",
        prose(40)
    );
    let of = |display: &str| {
        let style = format!(
            "figure.space {{ background-grid: 10mm; space-height: 60mm; \
             space-breakable: true; display: {display}; }}\n"
        );
        pages(&world(&style, &text))
    };
    assert_same_end(&of("space"), &of("overlay"));
}

#[test]
fn what_is_above_a_sized_block_in_an_answer_is_no_part_of_its_height() {
    let text = "#figure(class: \"answer\")[First.\n\n#figure(class: \"box\")[$ 1 / 2 $]\n\n\
                Third.]\n\nAfter.\n";
    for align in ["below", "above", "centre"] {
        let style = format!(
            "figure.answer {{ rule-lines: 6; }}\n\
             figure.box {{ min-height: 18mm; grid-snap: block; grid-snap-align: {align}; }}\n\
             math {{ grid-snap: block; grid-snap-align: {align}; }}\n"
        );
        let (paper, key) = paper_and_key(&style, text);
        assert_same_end(&paper, &key);
        let rules = page_shapes(&paper.pages[0]);
        let lines = page_baselines(&key.pages[0]);
        let third = lines[lines.len() - 2];
        let on = rules
            .iter()
            .any(|(p, _)| (2.0..5.5).contains(&(p.y - third).to_pt()));
        assert!(on, "{align} {third:?} {rules:?}");
    }
}

#[test]
fn an_empty_space_in_an_answer_leaves_the_text_after_it_on_the_rules() {
    let text = "#figure(class: \"answer\")[First.\n\n#figure(class: \"inner\")[]\n\n\
                Last.]\n\nAfter.\n";
    let style = "figure.answer { rule-lines: 6; }\n\
                 figure.inner { display: overlay; background-grid: 5mm; padding: 4pt; \
                 space-height: 20mm; }\n";
    let (paper, key) = paper_and_key(style, text);
    assert_same_end(&paper, &key);
    let of = |p: &Pages| page_baselines(&p.pages[0]);
    let lines = of(&key);
    let gap = (lines[1] - lines[0]).to_pt() / Abs::mm(10.0).to_pt();
    assert!((gap - gap.round()).abs() < 0.01, "{lines:?}");
}

#[test]
fn an_answer_with_an_unsnapped_one_in_it_snaps_to_the_page_as_the_paper_does() {
    let text = "Question.\n\n#figure(class: \"answer\")[First.\n\n\
                #figure(class: \"inner\")[Second.]\n\nThird.]\n\nAfter.\n";
    let style = "page { baseline-grid: 14pt; }\n\
                 figure.answer { rule-lines: 6; grid-snap-align: above; }\n\
                 figure.inner { display: overlay; space-height: 5mm; grid-snap: none; }\n";
    let (paper, key) = paper_and_key(style, text);
    assert_same_rules(&paper, &key);
    assert_same_end(&paper, &key);
}

#[test]
fn an_answer_that_breaks_onto_a_wider_page_has_the_papers_lines() {
    let text = format!(
        "{}\n\n#figure(class: \"answer\")[{}]\n\nAfter.\n",
        prose(100),
        prose(10)
    );
    let style = "page:left { margin-inner: 5mm; margin-outer: 5mm; }\n\
                 page:right { margin-inner: 30mm; margin-outer: 30mm; }\n\
                 figure.answer { rule-lines: 14; rule-breakable: true; }\n";
    let (paper, key) = paper_and_key(style, &text);
    assert!(page_shapes(&paper.pages[0]).len() > 3);
    let count =
        |p: &Pages| -> Vec<usize> { p.pages.iter().map(|p| page_shapes(p).len()).collect() };
    assert_eq!(count(&paper), count(&key));
}

#[test]
fn a_breakable_answer_breaks_where_its_space_does() {
    let mut broken = 0;
    for words in (90..240).step_by(6) {
        let text = format!(
            "{}\n\n#figure(class: \"space\")[{}]\n\nAfter.\n",
            prose(words),
            prose(12)
        );
        let of = |display: &str| {
            let style = format!(
                "figure.space {{ space-height: 80mm; space-breakable: true; \
                 display: {display}; }}\n"
            );
            let last = pages(&world(&style, &text)).pages.last().cloned();
            page_baselines(&last.unwrap())
        };
        let (paper, key) = (of("space"), of("overlay"));
        let (Some(a), Some(b)) = (paper.last(), key.last()) else {
            panic!("{paper:?} {key:?}");
        };
        assert!(close(*a, *b), "{words} {paper:?} {key:?}");
        broken += usize::from(key.len() == 1);
    }
    assert!(broken > 3);
}

#[test]
fn an_answer_that_breaks_after_a_sized_block_keeps_the_rules_above_the_break() {
    for inner in [
        "min-height: 40mm;",
        "display: overlay; rule-lines: 5; rule-spacing: 8mm;",
    ] {
        let style = format!(
            "figure.answer {{ rule-lines: 12; rule-breakable: true; }}\nfigure.box {{ {inner} }}\n"
        );
        // The break moves through the answer.
        for words in (90..190).step_by(6) {
            let text = format!(
                "{}\n\n#figure(class: \"answer\")[#figure(class: \"box\")[First.]\n\n{}]\n\n\
                 After.\n",
                prose(words),
                prose(12)
            );
            let (paper, key) = paper_and_key(&style, &text);
            for (paper, key) in paper.pages.iter().zip(&key.pages) {
                let drawn = page_shapes(key);
                let foot = drawn.iter().map(|(p, _)| p.y).fold(Abs::zero(), Abs::max);
                for (rule, _) in page_shapes(paper) {
                    let found = drawn.iter().any(|(p, _)| close(p.y, rule.y));
                    assert!(found || rule.y > foot, "{inner} {words} {rule:?} {drawn:?}");
                }
            }
        }
    }
}

#[test]
fn the_rules_around_an_answer_in_an_answer_go_on_across_a_page() {
    let style = "figure.answer { rule-lines: 80; rule-spacing: 8mm; rule-breakable: true; }\n\
                 figure.box { display: overlay; rule-lines: 110; rule-spacing: 5mm; \
                 rule-breakable: true; padding: 6pt 0pt 0pt 0pt; }\n";
    let text = "Question.\n\n#figure(class: \"answer\")[First.\n\n\
                #figure(class: \"box\")[Second.]\n\nThird.]\n\nAfter.\n";
    let (_, key) = paper_and_key(style, text);
    // The rules of the outer answer, then those of the inner, on two pages
    // the inner one fills.
    let rules = |page: usize| {
        let all: Vec<f64> = page_shapes(&key.pages[page])
            .iter()
            .map(|(p, _)| p.y.to_pt())
            .collect();
        let inner = all.windows(2).position(|w| w[1] < w[0]).unwrap() + 1;
        (all[..inner].to_vec(), all.len() - inner)
    };
    let ((second, lines), (third, _)) = (rules(1), rules(2));
    let (step, height) = (Abs::mm(8.0).to_pt(), Abs::mm(5.0).to_pt() * lines as f64);
    let steps = (third[0] + height - second[0]) / step;
    assert!((steps - steps.round()).abs() < 1e-6, "{second:?} {third:?}");
    assert!(second.len() > 15 && third.len() > 15);
}

#[test]
fn a_finished_answer_in_a_row_that_goes_on_has_no_more_rules() {
    let text = format!(
        "#grid(column-tracks: (1fr, 1fr))[\n#cell(class: \"answer\")[First.] \
         #cell[{}]\n]\n",
        prose(700)
    );
    let shapes = |answer: &str| -> usize {
        let style = format!("grid {{ row-breakable: true; }}\ncell.answer {{ {answer} }}\n");
        let key = pages(&world(&style, &text));
        assert!(key.pages.len() > 2);
        key.pages.iter().map(|p| page_shapes(p).len()).sum()
    };
    // Besides the rules of the table itself.
    let table = shapes("");
    let answer = shapes("display: overlay; rule-lines: 5; rule-breakable: true;");
    assert_eq!(answer - table, 5);
}

#[test]
fn a_page_break_below_an_answers_text_costs_what_it_does_in_its_space() {
    // A space two slices high, which a page with room for one leaves whole
    // to the next.
    let mut moved = 0;
    for words in (150..260).step_by(3) {
        let text = format!(
            "{}\n\n#figure(class: \"space\")[Nine.]\n\nAfter.\n",
            prose(words)
        );
        let of = |display: &str| {
            let style = format!(
                "figure.space {{ space-height: 60pt; rule-spacing: 30pt; \
                 space-breakable: true; display: {display}; }}\n"
            );
            let pages = pages(&world(&style, &text)).pages;
            (pages.len(), page_baselines(pages.last().unwrap()))
        };
        let ((n, paper), (m, key)) = (of("space"), of("overlay"));
        assert_eq!(n, m, "{words}");
        assert!(
            close(*paper.last().unwrap(), *key.last().unwrap()),
            "{words}"
        );
        moved += usize::from(n == 2 && key.len() == 2);
    }
    assert!(moved > 5);
}

#[test]
fn every_answer_around_another_has_rules_on_a_page_that_one_fills() {
    let style = "figure.answer { rule-lines: 120; rule-spacing: 8mm; rule-breakable: true; }\n\
                 figure.box { display: overlay; rule-lines: 130; rule-spacing: 7mm; \
                 rule-breakable: true; }\n\
                 figure.inner { display: overlay; rule-lines: 150; rule-spacing: 5mm; \
                 rule-breakable: true; }\n";
    let text = "#figure(class: \"answer\")[First.\n\n#figure(class: \"box\")[Second.\n\n\
                #figure(class: \"inner\")[Third.]]]\n";
    let (_, key) = paper_and_key(style, text);
    let mut rules: Vec<f64> = Vec::new();
    for (rule, _) in page_shapes(&key.pages[1]) {
        rules.push(rule.y.to_pt());
    }
    // Those of each block, from the top of the page down.
    let blocks = 1 + rules.windows(2).filter(|w| w[1] < w[0]).count();
    assert_eq!(blocks, 3, "{rules:?}");
}

#[test]
fn the_rules_around_answers_stand_where_the_first_leaf_that_knows_says() {
    // The innermost answer ends on the second page, and the text after it
    // fills the rest of that and the third.
    let style = "figure.answer { rule-lines: 200; rule-spacing: 8mm; rule-breakable: true; }\n\
                 figure.box { display: overlay; rule-lines: 200; rule-spacing: 7mm; \
                 rule-breakable: true; }\n\
                 figure.inner { display: overlay; rule-lines: 45; rule-spacing: 5mm; \
                 rule-breakable: true; }\n";
    let text = format!(
        "#figure(class: \"answer\")[First.\n\n#figure(class: \"box\")[Second.\n\n\
         #figure(class: \"inner\")[Third.]\n\n{}]]\n",
        prose(400)
    );
    let (_, key) = paper_and_key(style, &text);
    // The first two runs of rules on a page: where each starts, and how
    // many there are.
    let runs = |page: usize| {
        let all: Vec<f64> = page_shapes(&key.pages[page])
            .iter()
            .map(|(p, _)| p.y.to_pt())
            .collect();
        let ends: Vec<usize> = (1..all.len()).filter(|&i| all[i] < all[i - 1]).collect();
        let next = ends.get(1).copied().unwrap_or(all.len());
        ((all[0], ends[0]), (all[ends[0]], next - ends[0]))
    };
    let ((outer, middle), (next_outer, next_middle)) = (runs(1), runs(2));
    // What the second page takes of the space is the same by either.
    let taken = |step: f64, (first, count): (f64, usize), (next, _): (f64, usize)| {
        first + Abs::mm(step).to_pt() * count as f64 - next
    };
    let (outer, middle) = (
        taken(8.0, outer, next_outer),
        taken(7.0, middle, next_middle),
    );
    assert!((outer - middle).abs() < 1e-6, "{outer} {middle}");
}

/// Asserts that the key's rules are the paper's and its text ends where
/// the paper's does, each line of the answer just above a rule.
fn assert_on_rules(paper: &Pages, key: &Pages) {
    assert_same_rules(paper, key);
    assert_same_end(paper, key);
    let rules = page_shapes(&key.pages[0]);
    let before = page_baselines(&paper.pages[0]);
    let answer = page_baselines(&key.pages[0]);
    let answer: Vec<Abs> = answer
        .into_iter()
        .filter(|line| !before.iter().any(|b| close(*b, *line)))
        .collect();
    assert!(answer.len() > 1, "{answer:?}");
    for line in answer {
        let below = rules
            .iter()
            .map(|(rule, _)| (rule.y - line).to_pt())
            .filter(|gap| *gap > 0.0)
            .fold(f64::INFINITY, f64::min);
        assert!(below < 6.0, "{line:?} {rules:?}");
    }
}

#[test]
fn an_answer_in_a_column_has_the_papers_lines() {
    let text = format!(
        "#section(class: \"two\")[\n= Questions\n\nFind it.\n\n\
         #figure(class: \"answer\")[{}]\n\nAfter.\n]\n",
        prose(22)
    );
    let style = ".two { columns: 2; column-fill: auto; }\n\
                 figure.answer { rule-spacing: 7mm; rule-lines: 9; }\n";
    let (paper, key) = paper_and_key(style, &text);
    assert_eq!(page_shapes(&paper.pages[0]).len(), 9);
    assert_on_rules(&paper, &key);
}

#[test]
fn a_widened_block_in_an_answer_leaves_the_papers_lines() {
    let text = format!(
        "Find it.\n\n#figure(class: \"answer\")[Short.\n\n\
         #figure(class: \"wide\")[{}]]\n\nAfter.\n",
        prose(30)
    );
    let style = "page { margin-outer: 50mm; margin-column: outer, width 35mm, gap 5mm; }\n\
                 figure.wide { extend: outer; }\n\
                 figure.answer { rule-spacing: 7mm; rule-lines: 9; }\n";
    let (paper, key) = paper_and_key(style, &text);
    assert_on_rules(&paper, &key);
}

#[test]
fn a_column_set_in_an_answer_stands_on_the_papers_lines() {
    let text = format!(
        "Find it.\n\n#figure(class: \"answer\")[Short.\n\n\
         #section(class: \"two\")[{}]\n\nThe end.]\n\nAfter.\n",
        prose(40)
    );
    let style = ".two { columns: 2; }\n\
                 figure.answer { rule-spacing: 7mm; rule-lines: 12; }\n";
    let (paper, key) = paper_and_key(style, &text);
    assert_on_rules(&paper, &key);
}

#[test]
fn a_table_with_whole_rows_stands_on_the_papers_lines() {
    let text = format!(
        "Find it.\n\n#figure(class: \"answer\")[Short.\n\n\
         #grid(column-tracks: (1fr, 1fr))[\n| a | {} |\n| c | d |\n]\n\nThe end.]\n\nAfter.\n",
        prose(12)
    );
    let style = "grid { grid-snap: rows; }\n\
                 figure.answer { rule-spacing: 7mm; rule-lines: 8; }\n";
    let (paper, key) = paper_and_key(style, &text);
    assert_same_end(&paper, &key);
    let rules: Vec<Abs> = page_shapes(&paper.pages[0])
        .iter()
        .map(|(p, _)| p.y)
        .collect();
    let around = page_baselines(&paper.pages[0]);
    let lines = page_baselines(&key.pages[0]);
    let answer = lines
        .iter()
        .filter(|l| !around.iter().any(|a| close(*a, **l)));
    // The two lines of the first row at least, the second's and the text.
    let mut count = 0;
    for line in answer {
        count += 1;
        let on = rules
            .iter()
            .any(|r| (0.0..6.0).contains(&(*r - *line).to_pt()));
        assert!(on, "{line:?} {rules:?}");
    }
    assert!(count >= 5, "{lines:?}");
}

/// Asserts that each page of the key has the paper's rules and text just
/// above rules in its answer, where the answer's text is all between the
/// first rule and the last.
fn assert_pages_on_rules(paper: &Pages, key: &Pages) {
    assert_same_rules(paper, key);
    for (page, whole) in key.pages.iter().zip(&paper.pages) {
        let rules: Vec<f64> = page_shapes(page).iter().map(|(p, _)| p.y.to_pt()).collect();
        let around = page_baselines(whole);
        for line in page_baselines(page) {
            if around.iter().any(|a| close(*a, line)) {
                continue;
            }
            let on = rules
                .iter()
                .any(|r| (0.0..6.5).contains(&(r - line.to_pt())));
            assert!(on, "{line:?} {rules:?}");
        }
    }
}

#[test]
fn a_column_set_broken_across_pages_stands_on_the_papers_lines() {
    for (style, words) in [("", 200), ("padding: 3mm 0pt 0pt 0pt;", 200), ("", 100)] {
        let text = format!(
            "{}\n\n#figure(class: \"answer\")[#section(class: \"two\")[{}]\n\n\
             The end.]\n\nAfter.\n",
            prose(150),
            prose(words)
        );
        let style = format!(
            ".two {{ columns: 2; {style} }}\n\
             figure.answer {{ rule-spacing: 7mm; rule-lines: 26; rule-breakable: true; }}\n"
        );
        let (paper, key) = paper_and_key(&style, &text);
        assert_eq!(paper.pages.len(), 2);
        assert_pages_on_rules(&paper, &key);
        let end = |p: &Pages| page_baselines(&p.pages[1]).last().copied().unwrap();
        assert!(close(end(&paper), end(&key)), "{style} {words}");
        // The set goes on over the page.
        let lines = page_baselines(&key.pages[1]).len();
        assert!(lines > 4, "{lines}");
    }
}

#[test]
fn rows_with_borders_on_a_page_with_a_grid_are_whole_lines() {
    let text = "#figure(class: \"answer\")[Short.\n\n\
                #grid(column-tracks: (1fr, 1fr))[\n| a | b |\n| c | d |\n| e | f |\n]\n\n\
                The end.]\n\nAfter.\n";
    let style = "page { baseline-grid: 12pt; }\n\
                 grid { grid-snap: rows; }\ncell { border: 0.5pt solid #000000; }\n\
                 figure.answer { rule-spacing: 7mm; rule-lines: 8; }\n";
    let (paper, key) = paper_and_key(style, text);
    assert_same_end(&paper, &key);
    let lines = page_baselines(&key.pages[0]);
    // The text before, three rows and the text after, a line each.
    let mut answer = lines[..lines.len() - 1].to_vec();
    answer.dedup_by(|a, b| close(*a, *b));
    assert_eq!(answer.len(), 5, "{lines:?}");
    for pair in answer.windows(2) {
        assert!(close(pair[1] - pair[0], Abs::mm(7.0)), "{lines:?}");
    }
}

#[test]
fn a_column_set_of_an_answer_in_a_cell_stands_on_its_lines() {
    let text = format!(
        "#grid(column-tracks: (1fr,))[\n#cell[#figure(class: \"answer\")[\
         #section(class: \"two\")[{}]]]\n]\n\nAfter.\n",
        prose(40)
    );
    let style = ".two { columns: 2; }\n\
                 figure.answer { rule-spacing: 7mm; rule-lines: 12; }\n";
    let (paper, key) = paper_and_key(style, &text);
    assert_pages_on_rules(&paper, &key);
    assert_same_end(&paper, &key);
}

/// Where the last line on the last page stands.
fn end_of(pages: &Pages) -> (usize, Abs) {
    let last = pages.pages.last().unwrap();
    let line = page_baselines(last).last().copied().unwrap();
    (pages.pages.len(), line)
}

/// Asserts that the key ends on the page and line the paper ends on.
fn assert_ends_alike(paper: &Pages, key: &Pages) {
    let (paper, key) = (end_of(paper), end_of(key));
    assert_eq!(paper.0, key.0);
    assert!(close(paper.1, key.1), "{paper:?} {key:?}");
}

#[test]
fn a_column_set_filled_in_order_across_pages_leaves_the_papers_lines() {
    let text = format!(
        "{}\n\n#figure(class: \"answer\")[#section(class: \"two\")[{}]]\n\nAfter.\n",
        prose(150),
        prose(200)
    );
    let style = ".two { columns: 2; column-fill: auto; }\n\
                 figure.answer { rule-spacing: 7mm; rule-lines: 36; rule-breakable: true; }\n";
    let (paper, key) = paper_and_key(style, &text);
    // It fills the second page: the lines left empty are on the third.
    assert_eq!(paper.pages.len(), 3);
    assert_pages_on_rules(&paper, &key);
    assert_ends_alike(&paper, &key);
}

#[test]
fn text_in_a_column_set_takes_one_line_of_rules_as_far_apart_as_it_is_high() {
    let style = |columns: &str| {
        format!(
            ".two {{ {columns} }}\n\
             figure.answer {{ font-size: 11pt; rule-spacing: 11pt; rule-lines: 30; }}\n"
        )
    };
    let text = format!(
        "Find it.\n\n#figure(class: \"answer\")[#section(class: \"two\")[{}]]\n\nAfter.\n",
        prose(80)
    );
    let (paper, key) = paper_and_key(&style("columns: 2;"), &text);
    assert_same_end(&paper, &key);
    let mut lines = page_baselines(&key.pages[0]);
    lines.sort_by(|a, b| a.to_pt().total_cmp(&b.to_pt()));
    lines.dedup_by(|a, b| close(*a, *b));
    let answer = &lines[1..lines.len() - 1];
    assert!(answer.len() > 3, "{lines:?}");
    for pair in answer.windows(2) {
        assert!(close(pair[1] - pair[0], Abs::pt(11.0)), "{lines:?}");
    }
    // The first stands on the first rule, as without columns.
    let (_, plain) = paper_and_key(&style(""), &text);
    let first = page_baselines(&plain.pages[0])[1];
    assert!(close(answer[0], first), "{first:?} {lines:?}");
}

#[test]
fn an_answer_in_an_answer_in_a_column_has_its_papers_lines() {
    let text = format!(
        "#section(class: \"two\")[\nFind it.\n\n\
         #figure(class: \"answer\")[Short.\n\n#figure(class: \"inner\")[{}]\n\nThe end.]\n\n\
         After.\n]\n",
        prose(25)
    );
    let style = ".two { columns: 2; column-fill: auto; }\n\
                 figure.answer { rule-spacing: 7mm; rule-lines: 12; }\n\
                 figure.inner { rule-spacing: 7mm; rule-lines: 6; display: overlay; }\n";
    let (paper, key) = paper_and_key(style, &text);
    assert_same_end(&paper, &key);
}

#[test]
fn rows_broken_across_pages_end_on_the_papers_lines() {
    let text = format!(
        "{}\n\n#figure(class: \"answer\")[#grid(column-tracks: (1fr, 1fr))[\n\
         #cell[{}\n\n#figure(class: \"loose\")[{}]]\n#cell[b]\n#cell[c]\n#cell[d]\n]\n\n\
         The end.]\n\nAfter.\n",
        prose(150),
        prose(70),
        prose(20)
    );
    let style = "grid { grid-snap: rows; row-breakable: true; }\n\
                 figure.loose { padding: 0pt 0pt 2mm 0pt; }\n\
                 figure.answer { rule-spacing: 7mm; rule-lines: 28; rule-breakable: true; }\n";
    let (paper, key) = paper_and_key(style, &text);
    assert_eq!(key.pages.len(), 2);
    assert_ends_alike(&paper, &key);
    // The row after the broken one and the text after the table.
    let rules: Vec<Abs> = page_shapes(&paper.pages[1])
        .iter()
        .map(|(p, _)| p.y)
        .collect();
    let lines = page_baselines(&key.pages[1]);
    for line in &lines[lines.len() - 4..lines.len() - 1] {
        let on = rules
            .iter()
            .any(|r| (0.0..6.0).contains(&(*r - *line).to_pt()));
        assert!(on, "{line:?} {rules:?}");
    }
}

#[test]
fn header_rows_set_again_stand_on_the_papers_lines() {
    let rows: String = (0..20).map(|i| format!("| {i} | x |\n")).collect();
    let text = format!(
        "{}\n\n#figure(class: \"answer\")[#grid(column-tracks: (1fr, 1fr))[\n\
         | a | b |\n|---|---|\n{rows}]]\n\nAfter.\n",
        prose(150)
    );
    let style = "grid { grid-snap: rows; padding: 3mm 0pt 0pt 0pt; header-rule: none; }\n\
                 figure.answer { rule-spacing: 7mm; rule-lines: 24; rule-breakable: true; }\n";
    let (_, key) = paper_and_key(style, &text);
    assert_eq!(key.pages.len(), 2);
    let step = Abs::mm(7.0);
    let mut lines = page_baselines(&key.pages[1]);
    lines.dedup_by(|a, b| close(*a, *b));
    assert!(lines.len() > 4, "{lines:?}");
    // The page's rules start a line below its top: one under the header.
    let mut rules: Vec<Abs> = wide_rules(&key.pages[1]);
    rules.sort_by(|a, b| a.to_pt().total_cmp(&b.to_pt()));
    for line in &lines[..lines.len() - 1] {
        let on = rules
            .iter()
            .any(|r| (0.0..6.0).contains(&(*r - *line).to_pt()));
        assert!(on, "{line:?} {rules:?}");
    }
    for pair in lines[..lines.len() - 1].windows(2) {
        assert!(close(pair[1] - pair[0], step), "{lines:?}");
    }
}

/// The rules of the answer on a page: those as wide as its widest.
fn wide_rules(page: &Page) -> Vec<Abs> {
    let shapes = page_shapes(page);
    let widest = shapes.iter().map(|(_, w)| w.to_pt()).fold(0.0, f64::max);
    let wide = shapes.iter().filter(|(_, w)| w.to_pt() > widest - 0.1);
    wide.map(|(p, _)| p.y).collect()
}

#[test]
fn a_long_column_set_in_a_cell_leaves_its_row_as_tall_as_the_papers() {
    let text = format!(
        "#grid(column-tracks: (1fr,))[\n#cell[#figure(class: \"answer\")[\
         #section(class: \"two\")[{}]]]\n]\n\nAfter.\n",
        prose(95)
    );
    let style = ".two { columns: 2; }\n\
                 figure.answer { rule-spacing: 7mm; rule-lines: 12; }\n";
    let (paper, key) = paper_and_key(style, &text);
    assert_same_end(&paper, &key);
}

#[test]
fn a_sized_block_in_an_answer_in_a_column_leaves_the_papers_lines() {
    let text = format!(
        "#section(class: \"two\")[Find it.\n\n#figure(class: \"answer\")[\
         #section(class: \"narrow\")[{}]]\n\nAfter.\n\n{}]\n",
        prose(8),
        prose(60)
    );
    let style = ".two { columns: 2; column-fill: auto; }\n.narrow { width: 40mm; }\n\
                 figure.answer { rule-spacing: 7mm; rule-lines: 9; }\n";
    let (paper, key) = paper_and_key(style, &text);
    assert_same_rules(&paper, &key);
    assert_ends_alike(&paper, &key);
}

#[test]
fn a_column_set_broken_between_columns_leaves_the_papers_lines() {
    // The inner set breaks from the first outer column to the second,
    // where the answer's empty lines are.
    let text = format!(
        "#section(class: \"two\")[{}\n\n#figure(class: \"answer\")[\
         #section(class: \"in\")[{}]]\n\nAfter.]\n",
        prose(60),
        prose(60)
    );
    let style = ".two { columns: 2; column-fill: auto; }\n.in { columns: 2; column-fill: auto; }\n\
                 figure.answer { rule-spacing: 7mm; rule-lines: 34; rule-breakable: true; }\n";
    let (paper, key) = paper_and_key(style, &text);
    assert_same_rules(&paper, &key);
    assert_ends_alike(&paper, &key);
}

#[test]
fn a_column_set_that_snaps_as_a_block_is_placed_in_its_lines() {
    let first = |align: &str, snap: &str| {
        let text = format!(
            "#figure(class: \"answer\")[#section(class: \"two\")[{}]\n\nLast.]\n\nAfter.\n",
            prose(40)
        );
        let style = format!(
            ".two {{ columns: 2; grid-snap: {snap}; grid-snap-align: {align}; }}\n\
             figure.answer {{ rule-spacing: 9mm; rule-lines: 12; }}\n"
        );
        let (paper, key) = paper_and_key(&style, &text);
        assert_same_rules(&paper, &key);
        assert_same_end(&paper, &key);
        page_baselines(&key.pages[0])[0]
    };
    let [below, centre, above] = ["below", "centre", "above"].map(|align| first(align, "block"));
    assert!(above > below + Abs::pt(1.0), "{below:?} {above:?}");
    assert!(
        close(centre - below, above - centre),
        "{below:?} {centre:?} {above:?}"
    );
}

#[test]
fn a_column_set_with_its_own_spacing_keeps_it_over_close_rules() {
    let gap = |snap: &str| {
        let text = format!(
            "#figure(class: \"answer\")[#section(class: \"two\")[{}]]\n\nAfter.\n",
            prose(60)
        );
        let style = format!(
            ".two {{ columns: 2; grid-snap: {snap}; }}\n\
             figure.answer {{ font-size: 11pt; leading: 1.3em; rule-spacing: 11pt; rule-lines: 20; }}\n"
        );
        let (_, key) = paper_and_key(&style, &text);
        let lines = page_baselines(&key.pages[0]);
        lines[1] - lines[0]
    };
    let alone = {
        let text = format!("#section(class: \"two\")[{}]\n", prose(60));
        let set = pages(&world(
            ".two { columns: 2; font-size: 11pt; leading: 1.3em; }\n",
            &text,
        ));
        let lines = page_baselines(&set.pages[0]);
        lines[1] - lines[0]
    };
    assert!(close(gap("none"), alone), "{:?} {alone:?}", gap("none"));
    assert!(close(gap("auto"), Abs::pt(11.0)), "{:?}", gap("auto"));
}

#[test]
fn rows_over_graph_paper_with_padding_stand_on_its_squares() {
    let rows: String = (0..5).map(|i| format!("| {i} | x |\n")).collect();
    let text = format!(
        "#figure(class: \"answer\")[#grid(column-tracks: (1fr, 1fr))[\n{rows}]\n\nLast.]\n"
    );
    let style = "figure.answer { rule-lines: 0; rule-spacing: 0pt; background-grid: 5mm 0.2pt solid #888888; \
                 min-height: 80mm; padding: 2mm; display: overlay; }\n\
                 grid { grid-snap: rows; border-top: none; border-bottom: none; }\n";
    let set = pages(&world(style, &text));
    let mut lines = page_baselines(&set.pages[0]);
    lines.dedup_by(|a, b| close(*a, *b));
    assert_eq!(lines.len(), 6, "{lines:?}");
    let step = Abs::mm(5.0).to_pt();
    for pair in lines.windows(2) {
        let steps = (pair[1] - pair[0]).to_pt() / step;
        assert!(
            (steps - steps.round()).abs() < 1e-3 && steps > 0.5,
            "{lines:?}"
        );
    }
}

#[test]
fn a_page_that_starts_between_two_lines_of_an_answer_has_the_papers_rules() {
    // A table keeps its own spacing, so a page may start with a row that
    // starts between two of the answer's lines.
    let rows: String = (0..16).map(|i| format!("| {i} | x |\n")).collect();
    for (header, words) in [
        ("", 100),
        ("| a | b |\n|---|---|\n", 100),
        ("", 112),
        ("", 124),
    ] {
        let text = format!(
            "{}\n\n#figure(class: \"answer\")[#grid(column-tracks: (1fr, 1fr))[\n{header}{rows}]\n\n\
             Last.]\n\nAfter.\n",
            prose(words)
        );
        let style = "grid { border-top: none; border-bottom: none; header-rule: none; }\n\
                     cell { padding: 1mm; }\n\
                     figure.answer { rule-spacing: 7mm; rule-lines: 30; rule-breakable: true; }\n";
        let (paper, key) = paper_and_key(style, &text);
        assert_eq!((paper.pages.len(), key.pages.len()), (2, 2));
        let (whole, drawn) = (wide_rules(&paper.pages[1]), wide_rules(&key.pages[1]));
        for (a, b) in whole.iter().zip(&drawn) {
            assert!(close(*a, *b), "{words} {whole:?} {drawn:?}");
        }
        for pair in drawn.windows(2) {
            assert!(close(pair[1] - pair[0], Abs::mm(7.0)), "{words} {drawn:?}");
        }
    }
}

#[test]
fn an_answer_over_graph_paper_stands_on_its_squares_on_the_next_page() {
    let text = format!(
        "#figure(class: \"answer\")[{}]\n",
        vec![prose(40); 14].join("\n\n")
    );
    let of = |padding: &str| {
        let style = format!(
            "figure.answer {{ background-grid: 5mm 0.2pt solid #888888; min-height: 80mm; \
             space-breakable: true; padding: {padding}; display: overlay; }}\n"
        );
        let set = pages(&world(&style, &text));
        assert!(set.pages.len() > 1);
        let first = page_baselines(&set.pages[1])[0];
        let own = page_baselines(&set.pages[0]);
        (first, own)
    };
    // On the second page the first line stands as with no padding, when
    // the squares go on from the page's top.
    let (padded, plain) = (of("2mm").0, of("0mm").0);
    assert!(close(padded, plain), "{padded:?} {plain:?}");
}
