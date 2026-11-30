//! Page masters and regions (SPEC §7.1): each page laid out in the body of
//! its own master, through the test hook that chooses a master per page
//! until rules and names choose them; tables, measured spaces and
//! `min-height` sized in that body; mirrored masters moving the body.

use folio::layout::{PageCache, Region, Regions};
use folio::{
    Abs, Fragment, FragmentItem, LineRef, Name, Page, PageMaster, Pages, Point, Size, Target, World,
};

/// A5 with margins of 15mm, but 25mm inside: a body of 108mm by 180mm.
const PAGE: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                    margin-inner: 25mm; margin-outer: 15mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 11pt; }\n";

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
    let style = "figure.answer { display: answer-space; }\n";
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
