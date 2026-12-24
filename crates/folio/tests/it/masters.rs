//! Page masters and regions (SPEC §7.1): each page laid out in the body of
//! its own master, through the test hook that chooses a master per page
//! until rules and names choose them; tables, measured spaces and
//! `min-height` sized in that body; mirrored masters moving the body.

use folio::layout::{PageCache, Region, Regions};
use folio::{
    Abs, Fragment, FragmentItem, LineRef, Name, Page, PageMaster, Pages, Point, Size, Target, World,
};
use folio_component::Value;

/// A5 with margins of 15mm, but 25mm inside: a body of 108mm by 180mm.
// Figures stay where they are written, as blocks of the flow (SPEC §7.5).
const PAGE: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                    margin-inner: 25mm; margin-outer: 15mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 11pt; }\n\
                    figure { placement: here; }\n";

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.exam]\ntargets = [\"pdf\"]\n\n\
                    [variants.markscheme]\ntargets = [\"pdf\"]\n\
                    styles = [\"styles/markscheme.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("styles/main.fsty", &format!("{PAGE}{style}"))
        .unwrap();
    world
        .set_source(
            "styles/markscheme.fsty",
            "figure.answer { display: block; }\n",
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn exam() -> Option<Name> {
    Some(Name::new("exam").unwrap())
}

fn pages(world: &World) -> Pages {
    folio::pages(world, Target::Pdf, exam().as_ref())
        .unwrap()
        .unwrap()
}

/// The pages of a world with the test hooks of `regions`.
fn paginate(world: &World, regions: Regions<'_>) -> Pages {
    let variant = exam();
    let variant = variant.as_ref();
    let styled = folio::styles(world, Target::Pdf, variant).unwrap().unwrap();
    let lines = folio::lines(world, Target::Pdf, variant).unwrap().unwrap();
    let text = folio::text(world, Target::Pdf, variant).unwrap().unwrap();
    let fonts = folio::fonts(world).unwrap();
    folio::layout::paginate(
        &text,
        &lines,
        &styled,
        &fonts,
        &folio::layout::Cache::new(),
        &PageCache::new(),
        regions,
    )
}

/// A paragraph of `n` words.
fn prose(n: usize) -> String {
    let words = [
        "the",
        "quick",
        "brown",
        "fox",
        "jumps",
        "over",
        "a",
        "lazy",
        "dog",
        "while",
        "students",
        "measure",
        "falling",
        "objects",
        "carefully",
    ];
    (0..n)
        .map(|i| words[i % words.len()])
        .collect::<Vec<_>>()
        .join(" ")
}

/// The body of a page: its first group.
fn body(page: &Page) -> (Point, &Fragment) {
    page.fragment
        .items
        .iter()
        .find_map(|(pos, item)| match item {
            FragmentItem::Group(body) => Some((*pos, body)),
            _ => None,
        })
        .expect("a page holds its body")
}

/// Every glyph run of a fragment, with its origin.
fn runs(fragment: &Fragment, at: Point, out: &mut Vec<(Point, String)>) {
    for (pos, item) in &fragment.items {
        let here = Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            FragmentItem::Group(group) => runs(group, here, out),
            FragmentItem::Text(run) => out.push((here, run.text.to_string())),
            _ => {}
        }
    }
}

/// Where a word is first drawn: its page and its origin on the page.
fn find(pages: &Pages, word: &str) -> (usize, Point) {
    for (i, page) in pages.pages.iter().enumerate() {
        let mut out = Vec::new();
        runs(
            &page.fragment,
            Point::new(Abs::zero(), Abs::zero()),
            &mut out,
        );
        if let Some((pos, _)) = out.iter().find(|(_, text)| text.contains(word)) {
            return (i, *pos);
        }
    }
    panic!("{word} is not drawn");
}

/// The lines of every page, in order.
fn all_lines(pages: &Pages) -> Vec<LineRef> {
    pages.pages.iter().flat_map(|p| p.lines.clone()).collect()
}

fn close(a: Abs, b: Abs) -> bool {
    (a - b).to_pt().abs() < 0.01
}

/// The document's master with a body `less` narrower, and as much
/// shorter, keeping its top-left corner.
fn smaller(master: PageMaster, less: Abs) -> PageMaster {
    let mut body = master.body;
    body.size = Size::new(body.size.width - less, body.size.height - less);
    PageMaster {
        body,
        far: master.far + less,
        ..master
    }
}

#[test]
fn pages_keep_their_masters_and_mirrored_ones_move_the_body() {
    let world = world("", &format!("{}\n\n{}\n", prose(400), prose(400)));
    let plain = pages(&world);
    assert!(plain.pages.len() >= 3);
    for page in &plain.pages {
        assert_eq!(page.master, plain.master);
    }
    // Left-hand pages, the second, fourth and so on, are mirrored.
    let master = plain.master;
    let side = |page: usize| {
        if !page.is_multiple_of(2) {
            master.mirrored()
        } else {
            master
        }
    };
    let mirrored = paginate(
        &world,
        Regions {
            master: Some(&side),
            ..Regions::default()
        },
    );
    // The body keeps its size, so the lines are the same.
    assert_eq!(all_lines(&mirrored), all_lines(&plain));
    for (i, page) in mirrored.pages.iter().enumerate() {
        assert_eq!(page.master, side(i));
        let (origin, _) = body(page);
        assert_eq!(origin, page.master.region(Region::Body).origin, "{i}");
    }
    // The inner margin is 25mm on the left of a right-hand page and on
    // the right of a left-hand one.
    assert!(close(body(&mirrored.pages[0]).0.x, Abs::mm(25.0)));
    assert!(close(body(&mirrored.pages[1]).0.x, Abs::mm(15.0)));
    let inner = mirrored.pages[1].master.region(Region::MarginInner);
    assert!(close(inner.origin.x, Abs::mm(148.0 - 25.0)));
    assert!(close(inner.size.width, Abs::mm(25.0)));
}

#[test]
fn a_grid_is_laid_out_in_the_body_of_its_page_master() {
    let text = "#grid(column-tracks: (50%, 50%))[\n  #cell[Alpha] #cell[Beta]\n]\n";
    let world = world("", text);
    let plain = pages(&world);
    let less = Abs::mm(40.0);
    let narrow = smaller(plain.master, less);
    let master = |_: usize| narrow;
    let narrowed = paginate(
        &world,
        Regions {
            master: Some(&master),
            ..Regions::default()
        },
    );
    assert_eq!(narrowed.pages[0].master, narrow);
    // The second column starts half the body's width from the first, in
    // the narrower body as in the document's.
    let gap = |pages: &Pages| find(pages, "Beta").1.x - find(pages, "Alpha").1.x;
    assert!(close(gap(&plain), plain.master.body.size.width * 0.5));
    assert!(
        close(gap(&narrowed), narrow.body.size.width * 0.5),
        "{:?}",
        gap(&narrowed)
    );
}

#[test]
fn min_height_is_bounded_by_the_body_of_its_page_master() {
    let style = "figure { min-height: 400mm; border: 1pt solid #000000; space-before: 0pt; }\n";
    let world = world(style, "#figure[Short.]\n\nAfter.\n");
    let plain = pages(&world);
    let narrow = smaller(plain.master, Abs::mm(60.0));
    let master = |_: usize| narrow;
    let narrowed = paginate(
        &world,
        Regions {
            master: Some(&master),
            ..Regions::default()
        },
    );
    // The block is as tall as the body it is in: the text after it is on
    // the next page, at the top of that body, in either.
    for (pages, body) in [(&plain, plain.master.body), (&narrowed, narrow.body)] {
        let (page, at) = find(pages, "After");
        assert_eq!(page, 1);
        assert!(at.y < body.origin.y + Abs::mm(10.0), "{at:?}");
    }
    let figure = |pages: &Pages| {
        let (_, body) = body(&pages.pages[0]);
        body.items
            .iter()
            .filter_map(|(_, item)| match item {
                FragmentItem::Group(group) => Some(group.size.height),
                _ => None,
            })
            .fold(Abs::zero(), Abs::max)
    };
    // The block's box is as much shorter than the body, by what lies
    // around it, in both.
    let short = plain.master.body.size.height - figure(&plain);
    assert!(short < Abs::mm(5.0), "{short:?}");
    assert!(close(narrow.body.size.height - figure(&narrowed), short));
}

#[test]
fn answer_space_measures_the_answer_in_the_body_of_its_page_master() {
    let style = "figure.answer { display: space; }\n";
    let text = format!(
        "Question.\n\n#figure(class: \"answer\")[{}]\n\nAfter.\n",
        prose(40)
    );
    let world = world(style, &text);
    let plain = pages(&world);
    let narrow = smaller(plain.master, Abs::mm(40.0));
    let master = |_: usize| narrow;
    let narrowed = paginate(
        &world,
        Regions {
            master: Some(&master),
            ..Regions::default()
        },
    );
    // The answer takes more lines in a narrower body, so its space is
    // taller there, and the text after it lower.
    let below = |pages: &Pages| {
        let (page, after) = find(pages, "After");
        assert_eq!(page, 0);
        after.y - find(pages, "Question").1.y
    };
    assert!(below(&narrowed) > below(&plain) + Abs::mm(5.0));
}

#[test]
fn a_paragraph_moves_between_masters_of_other_widths() {
    let world = world(
        "",
        &format!("{}\n\n{}\n\n{}\n", prose(300), prose(300), prose(300)),
    );
    let plain = pages(&world);
    let narrow = smaller(plain.master, Abs::mm(30.0));
    // Narrow and full pages alternate.
    let master = |page: usize| {
        if page.is_multiple_of(2) {
            narrow
        } else {
            plain.master
        }
    };
    let mixed = paginate(
        &world,
        Regions {
            master: Some(&master),
            ..Regions::default()
        },
    );
    assert!(mixed.pages.len() > plain.pages.len() - 1);
    // Every paragraph's lines are placed once, in order: a paragraph that
    // continues onto a page of another width keeps the breaks of the page
    // it started on.
    let lines = all_lines(&mixed);
    for pair in lines.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        assert!(
            (b.paragraph == a.paragraph && b.line == a.line + 1)
                || (b.paragraph == a.paragraph + 1 && b.line == 0),
            "{a:?} then {b:?}"
        );
    }
    assert_eq!(lines.first().map(|l| l.line), Some(0));
    for (i, page) in mixed.pages.iter().enumerate() {
        assert_eq!(page.master, master(i));
    }
}

#[test]
fn a_row_that_continues_onto_a_page_of_another_width_keeps_its_cells() {
    let style = "grid { row-breakable: true; }\n";
    let text = format!(
        "#grid(column-tracks: (1fr, 1fr))[\n  #cell[{}] #cell[{}]\n]\n\nAfter.\n",
        prose(700),
        prose(300)
    );
    let world = world(style, &text);
    let plain = pages(&world);
    assert!(plain.pages.len() >= 3);
    let narrow = smaller(plain.master, Abs::mm(30.0));
    let master = |page: usize| if page == 1 { narrow } else { plain.master };
    let mixed = paginate(
        &world,
        Regions {
            master: Some(&master),
            ..Regions::default()
        },
    );
    // The row started in the full body, so it keeps its columns on the
    // narrow page and every line of its cells is placed once.
    let count = |pages: &Pages| {
        let mut lines = all_lines(pages);
        let n = lines.len();
        lines.sort_by_key(|l| (l.paragraph, l.line));
        lines.dedup();
        assert_eq!(lines.len(), n);
        n
    };
    assert_eq!(count(&mixed), count(&plain));
    assert_eq!(find(&mixed, "After").0, mixed.pages.len() - 1);
}

/// The stylesheet of a two-sided booklet with a landscape master.
const BOOKLET: &str = "page { sides: two; page-count-multiple: 4; }\n\
                       page:first { margin-top: 40mm; }\n\
                       page:left { margin-outer: 30mm; }\n\
                       page.landscape { page-size: A4 landscape; }\n\
                       page footer { content: \"Page \" page-number(); font-size: 9pt; }\n\
                       page:first header { content: none; }\n\
                       page header { content: \"Physics\"; }\n\
                       figure.wide { break-before: page(landscape); }\n\
                       page.blank { content: \"This page is intentionally left blank\"; }\n";

/// The messages of a world's diagnostics.
fn messages(world: &World) -> Vec<String> {
    folio::compile(world, Target::Pdf, exam().as_ref())
        .unwrap()
        .diagnostics
        .iter()
        .map(|d| format!("{} ({})", d.message, d.hints.join("; ")))
        .collect()
}

#[test]
fn page_rules_style_masters_by_name_first_page_and_side() {
    let world = world(BOOKLET, "Text.\n");
    assert!(messages(&world).is_empty(), "{:?}", messages(&world));
    let styled = folio::styles(&world, Target::Pdf, exam().as_ref())
        .unwrap()
        .unwrap();
    let props = &styled.properties;
    let get = |style: &folio::style::ComputedStyle, name: &str| {
        style.value(props, props.builtin(name)).cloned()
    };
    let mm = |v: f64| Some(Value::Length(Abs::mm(v)));
    let plain = styled.master(None, false, false);
    assert_eq!(get(&plain.page, "margin-top"), mm(15.0));
    assert_eq!(
        get(&plain.page, "sides"),
        Some(Value::Keyword(Name::new("two").unwrap()))
    );
    let first = styled.master(None, true, false);
    assert_eq!(get(&first.page, "margin-top"), mm(40.0));
    assert_eq!(get(&first.header, "content"), Some(Value::None));
    assert_eq!(
        get(&plain.header, "content"),
        Some(Value::Str("Physics".into()))
    );
    let left = styled.master(None, false, true);
    assert_eq!(get(&left.page, "margin-outer"), mm(30.0));
    assert_eq!(
        get(&left.footer, "font-size"),
        Some(Value::Length(Abs::pt(9.0)))
    );
    // A master no rule names is the default one.
    assert_eq!(styled.master(Some("other"), false, false), plain);
    let landscape = styled.master(Some("landscape"), false, true);
    assert_eq!(landscape.name.as_deref(), Some("landscape"));
    assert_eq!(get(&landscape.page, "margin-outer"), mm(30.0));
    assert!(matches!(
        get(&landscape.page, "page-size"),
        Some(Value::Array(_))
    ));
    let blank = styled.master(Some("blank"), false, false);
    assert_eq!(
        get(&blank.page, "content"),
        Some(Value::Str("This page is intentionally left blank".into()))
    );
}

/// `page:not(..)` leaves out the first page, a side or a master (#1342).
#[test]
fn page_rules_leave_masters_out() {
    let world = world(
        "page { sides: two; margin-top: 10mm; }\n\
         page:not(:first) { margin-top: 20mm; }\n\
         page:not(:left) { margin-outer: 30mm; }\n\
         page:not(.wide) header { content: \"Physics\"; }\n\
         page.wide { page-size: A4 landscape; }\n",
        "Text.\n",
    );
    assert!(messages(&world).is_empty(), "{:?}", messages(&world));
    let styled = folio::styles(&world, Target::Pdf, exam().as_ref())
        .unwrap()
        .unwrap();
    let props = &styled.properties;
    let get = |style: &folio::style::ComputedStyle, name: &str| {
        style.value(props, props.builtin(name)).cloned()
    };
    let mm = |v: f64| Some(Value::Length(Abs::mm(v)));
    let first = styled.master(None, true, false);
    let left = styled.master(None, false, true);
    let right = styled.master(None, false, false);
    assert_eq!(get(&first.page, "margin-top"), mm(10.0));
    assert_eq!(get(&left.page, "margin-top"), mm(20.0));
    assert_eq!(get(&right.page, "margin-outer"), mm(30.0));
    assert_ne!(get(&left.page, "margin-outer"), mm(30.0));
    let physics = Some(Value::Str("Physics".into()));
    assert_eq!(get(&right.header, "content"), physics);
    let wide = styled.master(Some("wide"), false, false);
    assert_ne!(get(&wide.header, "content"), physics);
}

/// A rule that leaves pages out sets nothing for all of them, and a master
/// only a `:not(..)` names is left out all the same (#1342).
#[test]
fn a_rule_that_leaves_pages_out_is_not_the_documents() {
    let nameless = world(
        ":not(:first) { sides: two; }\n:not(:has(strong)) { page-count-multiple: 2; }\n",
        "Text.\n",
    );
    let found = messages(&nameless);
    assert!(
        found.len() == 1 && found[0].contains("all of a document's pages"),
        "{found:?}"
    );
    let world = world(
        "page:not(.wide) { sides: two; margin-top: 20mm; }\n\
         figure { break-before: page(wide); }\n",
        "Text.\n",
    );
    let found = messages(&world);
    assert!(
        found.len() == 1 && found[0].contains("all of a document's pages"),
        "{found:?}"
    );
    let styled = folio::styles(&world, Target::Pdf, exam().as_ref())
        .unwrap()
        .unwrap();
    let props = &styled.properties;
    let get = |style: &folio::style::ComputedStyle, name: &str| {
        style.value(props, props.builtin(name)).cloned()
    };
    assert_ne!(
        get(&styled.page, "sides"),
        Some(Value::Keyword(Name::new("two").unwrap()))
    );
    let top = Some(Value::Length(Abs::mm(20.0)));
    let plain = styled.master(None, false, false);
    assert_eq!(get(&plain.page, "margin-top"), top);
    let wide = styled.master(Some("wide"), false, false);
    assert_ne!(get(&wide.page, "margin-top"), top);
}

#[test]
fn a_rule_for_template_headers_does_not_style_page_headers() {
    let style = format!("{BOOKLET}header {{ font-size: 16pt; }}\n");
    let world = world(&style, "Text.\n");
    let styled = folio::styles(&world, Target::Pdf, exam().as_ref())
        .unwrap()
        .unwrap();
    let props = &styled.properties;
    let header = &styled.master(None, false, false).header;
    assert_eq!(
        header.value(props, props.builtin("font-size")).cloned(),
        Some(Value::Length(Abs::pt(11.0)))
    );
}

#[test]
fn page_selectors_and_values_that_cannot_apply_are_reported() {
    for (style, expected) in [
        (
            "page:last { margin-top: 30mm; }\n",
            "`page:last` cannot match",
        ),
        (
            "page:header { font-size: 9pt; }\n",
            "`page:header` cannot match",
        ),
        (
            "page:nth-row(2) { font-size: 9pt; }\n",
            "`page:nth-row(2)` cannot match",
        ),
        ("page.a.b { margin-top: 30mm; }\n", "one master's name"),
        (
            "figure:left { space-before: 1mm; }\n",
            "matches only `page`",
        ),
        ("page figure { color: #ff0000; }\n", "cannot match"),
        (
            "figure { content: \"x\"; }\n",
            "applies to pages and their headers",
        ),
        ("page footer { page-size: A5; }\n", "applies to pages only"),
        ("page { page-size: 100mm; }\n", "one length"),
        ("page { page-size: 100mm 100mm 100mm; }\n", "a page size is"),
        ("page { page-size: landscape A4; }\n", "a page size is"),
        ("page { page-count-multiple: 3; }\n", "booklets"),
        (
            "figure { break-before: page(1mm); }\n",
            "names one page master",
        ),
        (
            "page footer { content: page-number(1); }\n",
            "takes no arguments",
        ),
        (
            "page.landscape { sides: two; }\n",
            "all of a document's pages",
        ),
        (
            "page:first { page-count-multiple: 4; }\n",
            "all of a document's pages",
        ),
        (
            "page footer { border: 1pt solid #000000; }\n",
            "header or footer",
        ),
        (
            "page { footer: \"Exam\"; }\n",
            "styled as `page footer { content: ..; }`",
        ),
    ] {
        let world = world(style, "Text.\n\n#figure[F.]\n");
        let found = messages(&world);
        assert!(
            found.iter().any(|m| m.contains(expected)),
            "{style}: {found:?}"
        );
    }
}

#[test]
fn a_two_sided_document_mirrors_left_hand_pages_and_pads_to_a_multiple() {
    let text = format!("{}\n\n{}\n", prose(300), prose(300));
    let world = world(BOOKLET, &text);
    let pages = pages(&world);
    // Padded to a multiple of four pages with `blank` pages.
    assert_eq!(pages.pages.len() % 4, 0, "{}", pages.pages.len());
    let filled = pages.pages.iter().filter(|p| !p.lines.is_empty()).count();
    assert!(filled < pages.pages.len());
    for page in &pages.pages[filled..] {
        assert!(page.lines.is_empty());
    }
    // The first page has its own top margin; the inner margin is on the
    // left of right-hand pages and on the right of left-hand ones.
    let a5 = Abs::mm(148.0);
    for (i, page) in pages.pages.iter().enumerate() {
        let master = page.master;
        let top = if i == 0 { 40.0 } else { 15.0 };
        assert!(close(master.body.origin.y, Abs::mm(top)), "{i}");
        let left = !i.is_multiple_of(2);
        assert_eq!(master.inner_right, left, "{i}");
        let inner = master.region(Region::MarginInner);
        assert!(close(inner.size.width, Abs::mm(25.0)), "{i}");
        let outer = master.region(Region::MarginOuter);
        let outer_width = if left { 30.0 } else { 15.0 };
        assert!(close(outer.size.width, Abs::mm(outer_width)), "{i}");
        if left {
            assert!(close(inner.origin.x + inner.size.width, a5), "{i}");
        } else {
            assert!(close(inner.origin.x, Abs::zero()), "{i}");
        }
        assert_eq!(body(page).0, master.body.origin, "{i}");
    }
}

#[test]
fn one_sided_documents_keep_the_inner_margin_on_the_left() {
    let world = world("", &format!("{}\n", prose(600)));
    let pages = pages(&world);
    assert!(pages.pages.len() >= 2);
    for page in &pages.pages {
        assert!(!page.master.inner_right);
        assert!(close(page.master.body.origin.x, Abs::mm(25.0)));
    }
}

#[test]
fn a_named_master_lasts_as_long_as_the_element_that_asks_for_it() {
    let style = "page.landscape { page-size: A5 landscape; }\n\
                 figure.wide { break-before: page(landscape); }\n";
    let text = format!(
        "{}\n\n#figure(class: \"wide\")[Wide one.]\n\n#figure(class: \"wide\")[Wide two.]\n\n\
         After the wide ones.\n",
        prose(40)
    );
    let world = world(style, &text);
    let pages = pages(&world);
    let (first, _) = find(&pages, "quick");
    let (one, _) = find(&pages, "one.");
    let (two, _) = find(&pages, "two.");
    let (after, _) = find(&pages, "After");
    // The wide figures share a landscape page; the text after them starts
    // a new portrait page.
    assert_eq!((first, one, two, after), (0, 1, 1, 2));
    let size = |i: usize| pages.pages[i].master.size;
    assert!(close(size(0).width, Abs::mm(148.0)));
    assert!(close(size(1).width, Abs::mm(210.0)));
    assert!(close(size(1).height, Abs::mm(148.0)));
    assert!(close(size(2).width, Abs::mm(148.0)));
    assert_eq!(pages.pages[1].fragment.size, size(1));
}

#[test]
fn padding_pages_are_blank_pages() {
    let style = "figure { break-before: odd-page; }\n\
                 page.blank { margin-top: 50mm; }\n";
    let world = world(style, "Before.\n\n#figure[After.]\n");
    let pages = pages(&world);
    assert_eq!(pages.pages.len(), 3);
    assert!(pages.pages[1].lines.is_empty());
    assert!(close(pages.pages[1].master.body.origin.y, Abs::mm(50.0)));
    assert!(close(pages.pages[2].master.body.origin.y, Abs::mm(15.0)));
}

/// The text a page draws, with where each run starts.
fn page_runs(page: &Page) -> Vec<(Point, String)> {
    let mut out = Vec::new();
    runs(
        &page.fragment,
        Point::new(Abs::zero(), Abs::zero()),
        &mut out,
    );
    out
}

#[test]
fn headers_and_footers_print_their_content_with_the_page_number() {
    let text = format!("{}\n\n{}\n", prose(300), prose(300));
    let world = world(BOOKLET, &text);
    let pages = pages(&world);
    assert!(pages.pages.len() >= 4);
    for (i, page) in pages.pages.iter().enumerate() {
        let runs = page_runs(page);
        let master = page.master;
        let has = |text: &str| runs.iter().find(|(_, t)| t.contains(text)).map(|(p, _)| *p);
        // The footer, in the bottom margin, with the page's number.
        let number = format!("{}", i + 1);
        let footer = has("Page").unwrap_or_else(|| panic!("page {i}: {runs:?}"));
        assert!(
            runs.iter().any(|(_, t)| t.contains(&number)),
            "page {i}: {runs:?}"
        );
        let bottom = master.region(Region::Footer);
        assert!(footer.y > bottom.origin.y && footer.y < bottom.origin.y + bottom.size.height);
        // The header, but on the first page, in the top margin.
        let header = has("Physics");
        if i == 0 {
            assert!(header.is_none(), "{runs:?}");
        } else {
            let top = master.region(Region::Header);
            let y = header.expect("a header").y;
            assert!(
                y > top.origin.y && y < top.origin.y + top.size.height,
                "{y:?}"
            );
        }
        // Blank pages print their content in the body.
        let blank = has("intentionally");
        assert_eq!(blank.is_some(), page.lines.is_empty(), "page {i}");
    }
    // A footer is a group the writers mark as an artifact.
    let artifacts = pages.pages[1]
        .fragment
        .items
        .iter()
        .filter(|(_, item)| matches!(item, FragmentItem::Group(g) if g.artifact))
        .count();
    assert_eq!(artifacts, 1);
}

#[test]
fn page_count_prints_how_many_pages_the_build_has() {
    // "Page N of M" (D-1330-1), with the blank pages that pad the booklet
    // to a multiple of four counted, and a page reference in the text.
    let style = BOOKLET.replace(
        "content: \"Page \" page-number();",
        "content: \"Page \" page-number() \" of \" page-count();",
    );
    assert!(style.contains("page-count()"));
    let text = format!(
        "See page #ref(<end>, form: \"page\").\n\n{}\n\n{}\n\n#figure[End.] <end>\n",
        prose(300),
        prose(300)
    );
    let world = world(&style, &text);
    let found: Vec<String> = messages(&world)
        .into_iter()
        .filter(|m| !m.contains("underfull"))
        .collect();
    assert!(found.is_empty(), "{found:?}");
    let pages = pages(&world);
    let count = pages.pages.len();
    assert!(count >= 4 && count.is_multiple_of(4), "{count}");
    for (i, page) in pages.pages.iter().enumerate() {
        let runs = page_runs(page);
        let text: String = runs
            .iter()
            .map(|(_, t)| t.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            text.contains(&format!("{} of {count}", i + 1)),
            "page {i}: {text}"
        );
    }
    // The first pages, as the preview lays them out, print the count too.
    let first = folio::pages_through(&world, Target::Pdf, exam().as_ref(), 0)
        .unwrap()
        .unwrap();
    let runs = page_runs(&first.pages.pages[0]);
    assert!(
        runs.iter().any(|(_, t)| t.contains(&format!("{count}"))),
        "{runs:?}"
    );
}

#[test]
fn lines_are_reported_at_the_width_of_the_body_they_are_set_in() {
    let style = "page.landscape { page-size: A5 landscape; }\n\
                 figure.wide { break-before: page(landscape); }\n\
                 paragraph { hyphenate: false; }\n";
    let overfull = |world: &World| -> Vec<String> {
        messages(world)
            .into_iter()
            .filter(|m| m.contains("overfull"))
            .collect()
    };
    // A word as wide as about 360pt: too wide for the portrait body,
    // 108mm, but not for the landscape one, 170mm.
    let word = "m".repeat(40);
    let doc = world(
        style,
        &format!("Before.\n\n#figure(class: \"wide\")[{word}]\n"),
    );
    assert!(overfull(&doc).is_empty(), "{:?}", overfull(&doc));
    // The same word in the portrait body is overfull.
    let doc = world(style, &format!("Before {word}.\n"));
    assert_eq!(overfull(&doc).len(), 1, "{:?}", overfull(&doc));
    // A word too wide for the landscape body too is reported once, by how
    // much it overflows that body.
    let long = "m".repeat(70);
    let doc = world(
        style,
        &format!("Before.\n\n#figure(class: \"wide\")[{long}]\n"),
    );
    let points = |found: Vec<String>| -> f64 {
        assert_eq!(found.len(), 1, "{found:?}");
        found[0]
            .split("overfull: ")
            .nth(1)
            .and_then(|s| s.split("pt").next())
            .and_then(|s| s.parse().ok())
            .unwrap()
    };
    let landscape = points(overfull(&doc));
    let portrait = points(overfull(&world(style, &format!("Before {long}.\n"))));
    // The landscape body is 62mm wider.
    let wider = Abs::mm(170.0 - 108.0).to_pt();
    // The portrait line also holds the full stop after the word.
    assert!(
        (portrait - landscape - wider).abs() < 6.0,
        "{landscape}pt, {portrait}pt"
    );
}

/// A header's items at the start, the centre and the end of its line, with
/// the document's title and a piece in a box (SPEC §7.8, D-1331-1).
#[test]
fn header_items_sit_at_the_start_the_centre_and_the_end() {
    let style = "page header start { content: \"Physics\"; }\n\
                 page header center { content: field(doc.title); }\n\
                 page header end { content: \"Page \" page-number() \" \" \
                 piece(\"TEACHER COPY\", class: \"stamp\"); }\n\
                 page header piece.stamp { border: 0.5pt solid #c00; padding: 2pt; \
                 color: #c00; }\n";
    let world = world(style, "#doc(title: [Forces])\n\nSome text.\n");
    let found: Vec<String> = messages(&world)
        .into_iter()
        .filter(|m| !m.contains("underfull"))
        .collect();
    assert!(found.is_empty(), "{found:?}");
    let pages = pages(&world);
    let page = &pages.pages[0];
    let runs = page_runs(page);
    let top = page.master.region(Region::Header);
    // In the header: the title is also the document's heading.
    let at = |text: &str| {
        runs.iter()
            .find(|(p, t)| t.contains(text) && p.y < top.origin.y + top.size.height)
            .map(|(p, _)| *p)
            .unwrap_or_else(|| panic!("{text}: {runs:?}"))
    };
    let (start, centre, end, stamp) = (at("Physics"), at("Forces"), at("Page"), at("TEACHER"));
    for p in [start, centre, end, stamp] {
        assert!(p.y > top.origin.y, "{p:?}");
    }
    // On one baseline, in order across the line.
    assert!(close(start.y, centre.y) && close(centre.y, end.y) && close(end.y, stamp.y));
    assert!(
        start.x < centre.x && centre.x < end.x && end.x < stamp.x,
        "{runs:?}"
    );
    // The start at the margin, the centre about the middle.
    let body = page.master.region(Region::Body);
    assert!(close(start.x, body.origin.x), "{start:?}");
    let middle = body.origin.x + body.size.width / 2.0;
    assert!((centre.x - middle).to_pt().abs() < 30.0, "{centre:?}");
    // The stamp's box, a group beside its text, drawn before it.
    assert!(stamp.x + Abs::pt(1.0) < body.origin.x + body.size.width);
}

/// Items take the place of the part's own `content`, which is then not
/// printed, with a warning (D-1331-1).
#[test]
fn items_win_over_the_part_s_content() {
    let style = "page header { content: \"Whole\"; }\n\
                 page header end { content: \"End\"; }\n";
    let first = world(style, "Some text.\n");
    let found = messages(&first);
    assert!(
        found.iter().any(|m| m.contains("`content` is not printed")),
        "{found:?}"
    );
    let runs = page_runs(&pages(&first).pages[0]);
    assert!(runs.iter().any(|(_, t)| t.contains("End")), "{runs:?}");
    assert!(!runs.iter().any(|(_, t)| t.contains("Whole")), "{runs:?}");
    // Nor where the items print nothing on a page: before any section.
    let style = "page header { content: \"Whole\"; }\n\
                 page header end { content: first-mark(section); }\n";
    let runs = page_runs(&pages(&world(style, "Some text.\n")).pages[0]);
    assert!(!runs.iter().any(|(_, t)| t.contains("Whole")), "{runs:?}");
}

/// The document's title as one line in furniture: its forced breaks are
/// spaces (D-1331-1).
#[test]
fn a_field_is_one_line() {
    let style = "page header center { content: field(doc.title); }\n";
    let world = world(style, "#doc(title: [Forces \\ and motion])\n\nSome text.\n");
    let runs = page_runs(&pages(&world).pages[0]);
    assert!(
        runs.iter().any(|(_, t)| t.contains("Forces and motion")),
        "{runs:?}"
    );
}

/// The items and pieces are parts of headers and footers alone: elsewhere
/// they name nothing, as an unknown part does (D-1331-1).
#[test]
fn items_are_parts_of_headers_and_footers_alone() {
    let world = world("figure end { color: red; }\n", "Some text.\n");
    let found = messages(&world);
    assert!(
        found.iter().any(|m| m.contains("unknown element `end`")),
        "{found:?}"
    );
}

/// The messages of `world` but those on loose lines.
fn faults(world: &World) -> Vec<String> {
    messages(world)
        .into_iter()
        .filter(|m| !m.contains("underfull"))
        .collect()
}

/// What the document says of itself in named fields prints in headers and
/// footers with `field(doc.<name>)`, a piece's text included, and nowhere
/// else (D-2053-1).
#[test]
fn furniture_prints_the_document_s_own_fields() {
    let style = "page header start { content: field(doc.course); }\n\
                 page header end { content: piece(field(doc.kind), class: \"chip\"); }\n\
                 page header piece.chip { border: 0.5pt solid #000000; }\n\
                 page footer { content: field(doc.topics) \" / \" field(doc.year); }\n\
                 doc[kind=\"Worksheet\"] { color: #c03020; }\n";
    let world = world(
        style,
        "#doc(title: [Forces], kind: \"Worksheet\", course: [Physics A], \
         topics: (\"momentum\", \"impulse\"), year: 12)\n\nSome text.\n",
    );
    let found = faults(&world);
    assert!(found.is_empty(), "{found:?}");
    let pages = pages(&world);
    let shown: Vec<String> = page_runs(&pages.pages[0])
        .into_iter()
        .map(|(_, t)| t)
        .collect();
    let all = shown.join("|");
    for (text, times) in [
        ("Physics A", 1),
        ("Worksheet", 1),
        ("momentum, impulse / 12", 1),
    ] {
        assert_eq!(all.matches(text).count(), times, "{text}: {all}");
    }
}

/// `render doc` places the document's own fields, and a field it does not
/// place stays readable in furniture (D-2053-1).
#[test]
fn a_document_s_template_places_its_own_fields() {
    let style = "page footer { content: field(doc.course); }\n\
                 render doc { header: row(field(title) field(kind)); body: slot(body); }\n";
    let world = world(
        style,
        "#doc(title: [Forces], kind: [Worksheet], course: \"Physics\")\n\nSome text.\n",
    );
    let found = faults(&world);
    assert!(found.is_empty(), "{found:?}");
    let pages = pages(&world);
    let page = &pages.pages[0];
    let runs = page_runs(page);
    let body = page.master.region(Region::Body);
    let kind = runs.iter().find(|(_, t)| t.contains("Worksheet"));
    let course = runs.iter().find(|(_, t)| t.contains("Physics"));
    let (kind, course) = (kind.expect("the kind").0, course.expect("the course").0);
    assert!(kind.y < body.origin.y + body.size.height, "{runs:?}");
    assert!(course.y > body.origin.y + body.size.height, "{runs:?}");
}

/// The rules of a document's own fields are those of a slide's: plain
/// text, a near miss of a field `#doc` has is a typo, and one no
/// stylesheet reads is warned of (D-2053-1).
#[test]
fn a_document_s_own_fields_are_checked() {
    let sheet = "page footer { content: field(doc.kind); }\n";
    for (text, message) in [
        ("#doc(titel: [Forces])\n\nText.\n", "has no field `titel`"),
        ("#doc(kind: x => x)\n\nText.\n", "a document's field holds"),
        (
            "#doc(kind: \"Quiz\", level: \"A\")\n\nText.\n",
            "the document's field `level` is not printed",
        ),
    ] {
        let found = faults(&world(sheet, text));
        assert!(found.iter().any(|m| m.contains(message)), "{found:?}");
        assert!(
            !found.iter().any(|m| m.contains("`kind` is not printed")),
            "{found:?}"
        );
    }
    // A field the document does not say prints nothing.
    let runs = page_runs(&pages(&world(sheet, "Text.\n")).pages[0]);
    assert_eq!(runs.len(), 1, "{runs:?}");
}

/// The shapes and strokes drawn in a page's furniture, with their boxes on
/// the page: those that are no text, below the page's furniture groups.
fn furniture_marks(page: &Page) -> Vec<Point> {
    fn walk(fragment: &Fragment, at: Point, out: &mut Vec<Point>) {
        for (pos, item) in &fragment.items {
            let at = Point::new(at.x + pos.x, at.y + pos.y);
            match item {
                FragmentItem::Group(group) => walk(group, at, out),
                FragmentItem::Shape { .. } => out.push(at),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for (pos, item) in &page.fragment.items {
        if let FragmentItem::Group(group) = item
            && group.artifact
        {
            walk(group, *pos, &mut out);
        }
    }
    out
}

/// A header's and a footer's graphic primitives are drawn in their line, on
/// its baseline, beside the text and in pieces, each by rules that name the
/// furniture it is in (D-2058-1).
#[test]
fn furniture_draws_graphic_primitives() {
    let style = "page header start { content: shape(circle((0.5, 0.3), 0.3), class: \"mark\") \
                 path((1, 0), (1, 0.5)) \" Physics\"; }\n\
                 page header end { content: piece(shape(rect((0, 0), (0.6, 0.6))) \" CODE \" \
                 field(doc.kind), class: \"chip\"); }\n\
                 page header shape { stroke: none; }\n\
                 page header shape.mark { fill: #1f5fa8; }\n\
                 page header piece.chip { border: 0.5pt solid #000000; padding: 2pt; }\n\
                 page header piece.chip shape { fill: #c03020; }\n\
                 shape { fill: #00ff00; }\n\
                 page footer { content: \"Foot \" arrow((0, 0), (2, 0)); }\n";
    let world = world(style, "#doc(kind: \"Quiz\")\n\nSome text.\n");
    let found = faults(&world);
    assert!(found.is_empty(), "{found:?}");
    let pages = pages(&world);
    let page = &pages.pages[0];
    let dump = format!("{:?}", page.fragment);
    assert!(!dump.contains("g: 255"), "a rule of the document's shapes");
    let runs = page_runs(page);
    let at = |text: &str| {
        runs.iter()
            .find(|(_, t)| t.contains(text))
            .map(|(p, _)| *p)
            .unwrap_or_else(|| panic!("{text}: {runs:?}"))
    };
    let (physics, code) = (at("Physics"), at("CODE"));
    assert!(runs.iter().any(|(_, t)| t.contains("Quiz")), "{runs:?}");
    assert!(close(physics.y, code.y), "{runs:?}");
    // The circle and the line stand before the text, the square in the
    // piece before its own.
    let marks = furniture_marks(page);
    let body = page.master.region(Region::Body);
    assert!(physics.x > body.origin.x + Abs::pt(5.0), "{physics:?}");
    let head: Vec<_> = marks.iter().filter(|p| p.y < body.origin.y).collect();
    assert!(head.iter().any(|p| p.x < physics.x), "{marks:?}");
    assert!(
        head.iter().any(|p| p.x > physics.x && p.x < code.x),
        "{marks:?}"
    );
    assert!(marks.iter().any(|p| p.y > body.origin.y), "{marks:?}");
}

/// What a header cannot draw is said where it is written (D-2058-1).
#[test]
fn furniture_s_drawings_are_checked() {
    for (style, message) in [
        (
            "page header { content: shape(square((0, 0), 1)); }\n",
            "not a geometry function",
        ),
        (
            "page header { content: label((0, 0), counter()); }\n",
            "text in quotes",
        ),
        (
            "page.blank { content: \"Blank\" path((0, 0), (1, 0)); }\n",
            "prints text only",
        ),
        (
            "page header { content: furniture-drawing(0); }\n",
            "is not a value a stylesheet writes",
        ),
    ] {
        let found = faults(&world(style, "Text.\n"));
        assert!(
            found.iter().any(|m| m.contains(message)),
            "{style}: {found:?}"
        );
    }
    // One that a rule hides takes no room, nor does the space after it.
    let style = "page header { content: shape(circle((0, 0), 1)) \" Text\"; }\n";
    let shown = pages(&world(style, "Words.\n"));
    let hidden = pages(&world(
        &format!("{style}page header shape {{ display: none; }}\n"),
        "Words.\n",
    ));
    let x = |pages: &Pages| {
        page_runs(&pages.pages[0])
            .iter()
            .find(|(_, t)| t.contains("Text"))
            .expect("the header")
            .0
            .x
    };
    let body = hidden.pages[0].master.region(Region::Body);
    assert!(close(x(&hidden), body.origin.x));
    assert!(x(&shown) > x(&hidden) + Abs::pt(10.0));
}

/// A field of `#doc` prints on one line, however its text is written, and
/// keeps the space that joins the parts of a number (D-2053-1).
#[test]
fn a_document_s_field_prints_on_one_line() {
    let world = world(
        "page header { content: field(doc.kind) \", \" field(doc.sample); }\n",
        "#doc(kind: \"Paper\\n  1\", sample: [Sample of 12\u{202F}345])\n\nText.\n",
    );
    let found = faults(&world);
    assert!(found.is_empty(), "{found:?}");
    let pages = pages(&world);
    let header = &pages.pages[0].furniture[0].runs[0].0;
    assert_eq!(header, "Paper 1, Sample of 12\u{202F}345");
}

/// A header or footer with `extend` is as wide as the body with the margin
/// column on that side, mirrored on left-hand pages, and one without, or on
/// a page without a column, is as wide as the body (D-2051-1).
#[test]
fn a_header_extends_over_the_margin_column() {
    let column = "page { page-size: A4; margin-inner: 20mm; margin-outer: 60mm; \
                  margin-column: outer, width 40mm, gap 6mm; sides: two; }\n";
    let items = "page header start { content: \"Start\"; }\n\
                 page header center { content: \"Middle\"; }\n\
                 page header end { content: \"Ending\"; }\n\
                 page footer { content: \"Foot\"; align: end; }\n";
    let text = "One.\n\n= Two\n";
    let new = "section { break-before: page; }\n";
    // The left edge of `start` and the right edges of `end` and the footer,
    // in millimetres, page by page.
    let edges = |style: &str| -> Vec<[f64; 4]> {
        let world = world(&format!("{column}{items}{new}{style}"), text);
        let found = faults(&world);
        assert!(found.is_empty(), "{found:?}");
        pages(&world)
            .pages
            .iter()
            .map(|page| {
                let part = |text: &str| {
                    let part = page
                        .furniture
                        .iter()
                        .find(|p| p.runs.iter().any(|(run, _)| run == text))
                        .unwrap_or_else(|| panic!("{text}"));
                    let left = part.at.x;
                    let mm = |at: Abs| at.to_pt() / Abs::mm(1.0).to_pt();
                    (mm(left), mm(left + part.fragment.size.width))
                };
                let middle = part("Middle");
                [
                    part("Start").0,
                    (middle.0 + middle.1) / 2.0,
                    part("Ending").1,
                    part("Foot").1,
                ]
            })
            .collect()
    };
    let near = |found: &[[f64; 4]], expected: [[f64; 4]; 2]| {
        assert_eq!(found.len(), 2);
        for (a, b) in found.iter().flatten().zip(expected.iter().flatten()) {
            assert!((a - b).abs() < 0.6, "{found:?} {expected:?}");
        }
    };
    // The body is 130mm wide, from 20mm on a right-hand page and from 60mm
    // on a left-hand one; the column reaches to 196mm and from 14mm.
    near(
        &edges(""),
        [[20.0, 85.0, 150.0, 150.0], [60.0, 125.0, 190.0, 190.0]],
    );
    near(
        &edges("page header { extend: outer; }\n"),
        [[20.0, 108.0, 196.0, 150.0], [14.0, 102.0, 190.0, 190.0]],
    );
    near(
        &edges("page footer { extend: both; }\n"),
        [[20.0, 85.0, 150.0, 196.0], [60.0, 125.0, 190.0, 190.0]],
    );
    // No column stands on the inner side.
    near(
        &edges("page header { extend: inner; }\n"),
        [[20.0, 85.0, 150.0, 150.0], [60.0, 125.0, 190.0, 190.0]],
    );
    // A margin too narrow for the column's gap leaves no column to take in.
    let found = edges("page { margin-outer: 3mm; }\npage header { extend: outer; }\n");
    assert!((found[0][2] - 207.0).abs() < 0.6, "{found:?}");
    // An item shares its header's line.
    let found = faults(&world(
        &format!("{column}{items}page header end {{ extend: outer; }}\n"),
        "One.\n",
    ));
    assert!(
        found.iter().any(|m| m.contains("`extend` does not apply")),
        "{found:?}"
    );
}
