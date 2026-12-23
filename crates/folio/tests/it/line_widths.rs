//! Pictures whose `width` is a part of their lines' (SPEC §7.2, D-1866-1,
//! #1866): images, drawings and plots take that part of the lines they are
//! set in, on any page master, in padded blocks, table cells, column sets,
//! floats and the areas of slides, and the room kept for each is its size.

use std::collections::HashMap;

use folio::{Fragment, FragmentItem, Point, Target, World};
use folio_component::{Location, PathItem};

/// A body 400pt wide, and one 100pt wide on the master `narrow`.
const PAGE: &str = "page { page-size: (500pt, 700pt); margin-inner: 50pt; margin-outer: 50pt; \
     margin-top: 50pt; margin-bottom: 50pt; }\n\
     page.narrow { margin-inner: 200pt; margin-outer: 200pt; }\n\
     section.narrow { break-before: page(narrow); }\n\
     doc { font: \"Source Serif 4\"; font-size: 10pt; }\n\
     paragraph { space-before: 0pt; space-after: 0pt; }\n\
     .pad { padding: 0pt 10pt; }\n\
     .half { column-tracks: 50% 50%; }\n\
     .auto { column-tracks: auto auto; }\n\
     cell { padding: 0pt; }\n\
     .cols { columns: 2; column-gap: 20pt; }\n\
     image { width: 50%; }\n\
     draw { width: 50%; }\n\
     plot { width: 100%; }\n";

const BLOCKS: &str = "#element box() {\n  kind: block\n  body: blocks\n}\n\n";

const IMAGE: &str = "#image(\"a.svg\", alt: \"a\")";
const DRAW: &str = "#draw(alt: \"a\")[#shape(rect((0, 0), (2, 1)))]";
const PLOT: &str = "#plot(x: (0, 4), y: (0, 20), alt: \"a\")[#series(fn: t => 4.9 * t)]";

fn world(sheet: &str, main: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"main.fsty\"]\n\n\
                    [components]\nplot = {}\nmulticol = {}\n";
    let mut world = World::builder().build(manifest, None).unwrap();
    world.set_source("main.fsty", sheet).unwrap();
    world
        .set_source("main.fol", &format!("{BLOCKS}{main}"))
        .unwrap();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="500"><rect width="1000" height="500" fill="red"/></svg>"#;
    world.set_file("a.svg", svg.as_bytes().to_vec()).unwrap();
    world
}

/// A picture or line of text on a page: its page, its top-left corner and
/// its size; of a text run, where its baseline starts and no size.
#[derive(Debug, Clone, Copy)]
struct Seen {
    page: usize,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// Whether `fragment` holds a box of the instance at `location`.
fn holds(fragment: &Fragment, location: Location) -> bool {
    fragment.items.iter().any(|(_, item)| match item {
        FragmentItem::Group(group) => group.location() == location || holds(group, location),
        _ => false,
    })
}

/// The pictures on the pages of a build, in the order drawn, and its runs
/// of text outside drawings.
fn seen(world: &World) -> (Vec<Seen>, Vec<Seen>) {
    let found = folio::compile(world, Target::Pdf, None).unwrap();
    assert!(found.output.is_some(), "{:#?}", found.diagnostics);
    let text = folio::text(world, Target::Pdf, None).unwrap().unwrap();
    let drawings: HashMap<Location, ()> = (text.paragraphs.iter())
        .flat_map(|p| &p.objects)
        .filter(|o| o.drawing.is_some())
        .map(|o| (o.location, ()))
        .collect();
    fn walk(
        fragment: &Fragment,
        at: Point,
        page: usize,
        drawings: &HashMap<Location, ()>,
        out: &mut (Vec<Seen>, Vec<Seen>),
    ) {
        for (pos, item) in &fragment.items {
            let at = at + *pos;
            let seen = |width: f64, height: f64| Seen {
                page,
                x: at.x.to_pt(),
                y: at.y.to_pt(),
                width,
                height,
            };
            match item {
                FragmentItem::Image(image) => {
                    let size = image.size;
                    out.0.push(seen(size.width.to_pt(), size.height.to_pt()));
                }
                // A drawing's box is the innermost of its instance.
                FragmentItem::Group(group)
                    if drawings.contains_key(&group.location())
                        && !holds(group, group.location()) =>
                {
                    let size = group.size;
                    out.0.push(seen(size.width.to_pt(), size.height.to_pt()));
                }
                FragmentItem::Group(group) => walk(group, at, page, drawings, out),
                FragmentItem::Text(_) => out.1.push(seen(0.0, 0.0)),
                _ => {}
            }
        }
    }
    let pages = folio::deck_pages(world, Target::Pdf, None)
        .unwrap()
        .unwrap();
    let mut out = (Vec::new(), Vec::new());
    for (i, page) in pages.pages.iter().enumerate() {
        walk(&page.fragment, Point::zero(), i, &drawings, &mut out);
    }
    out
}

/// The widths of the pictures of `main` in `sheet`, none of which stands
/// over a line of text.
fn widths(sheet: &str, main: &str) -> Vec<f64> {
    let (pictures, runs) = seen(&world(sheet, main));
    for p in &pictures {
        for r in runs.iter().filter(|r| r.page == p.page) {
            let beside = r.x < p.x - 0.1 || r.x > p.x + p.width - 0.1;
            assert!(
                beside || r.y <= p.y + 0.1 || r.y >= p.y + p.height + 1.0,
                "{r:?} in {p:?}"
            );
        }
    }
    pictures.iter().map(|p| p.width).collect()
}

fn near(found: &[f64], expected: &[f64]) -> bool {
    found.len() == expected.len()
        && found
            .iter()
            .zip(expected)
            .all(|(f, e)| (f - e).abs() < 0.05)
}

/// Each kind of picture, with the part of its lines it takes.
const KINDS: [(&str, f64); 3] = [(IMAGE, 0.5), (DRAW, 0.5), (PLOT, 1.0)];

/// Checks that each kind of picture in `main` takes its part of the
/// `lines` it is set in, in order.
fn check(what: &str, sheet: &str, main: impl Fn(&str) -> String, lines: &[f64]) {
    for (picture, part) in KINDS {
        let found = widths(sheet, &main(picture));
        let expected: Vec<f64> = lines.iter().map(|line| line * part).collect();
        assert!(
            near(&found, &expected),
            "{what}: {found:?}, not {expected:?}, for {picture}"
        );
    }
}

/// `text` on the narrow master, under a heading.
fn narrow(text: &str) -> String {
    format!("Before\n\n#section(class: \"narrow\")[\n= Narrow\n\n{text}\n\nAfter\n]\n")
}

#[test]
fn on_a_page_master_of_another_width() {
    let both = |p: &str| format!("{p}\n\n{}", narrow(p));
    check("both masters", PAGE, both, &[400.0, 100.0]);
    // The first page's own margins.
    let first = format!("{PAGE}page:first {{ margin-inner: 150pt; }}\n");
    let pages = |p: &str| format!("{p}\n\n#box(class: \"next\")[{p}]\n");
    let next = format!("{first}.next {{ break-before: page; }}\n");
    check("the first page", &next, pages, &[300.0, 400.0]);
}

#[test]
fn in_a_padded_block() {
    let padded = |p: &str| narrow(&format!("#box(class: \"pad\")[{p}]"));
    check("padding", PAGE, padded, &[80.0]);
}

#[test]
fn in_table_cells() {
    let cells = |p: &str| format!("#grid(class: \"half\")[\n| {p} | {p} |\n]\n\nText\n");
    check("cells", PAGE, cells, &[200.0; 2]);
    let on_narrow = |p: &str| narrow(&cells(p));
    check("cells of a narrow page", PAGE, on_narrow, &[50.0; 2]);
}

/// Drawings alone in the columns of a grid sized by what they hold share
/// its width: they ask for as much as they would take of the page.
#[test]
fn drawings_share_automatic_columns() {
    for (picture, part) in &KINDS[1..] {
        let grid = format!("#grid(class: \"auto\")[\n| {picture} | {picture} |\n]\n");
        let found = widths(PAGE, &grid);
        assert!(near(&found, &[200.0 * part; 2]), "{found:?} for {picture}");
    }
}

#[test]
fn in_column_sets() {
    let set = |p: &str| format!("#box(class: \"cols\")[\n{p}\n\nText\n\n{p}\n\nText\n]\n");
    check("columns", PAGE, set, &[190.0; 2]);
    let on_narrow = |p: &str| narrow(&set(p));
    check("columns of a narrow page", PAGE, on_narrow, &[40.0; 2]);
}

/// A `wrap` float is as wide as its picture is in the body, not that part
/// of the float again (D-1866-2), and at most what leaves the text beside
/// it `wrap-min-line`.
#[test]
fn in_floats() {
    let figure = |p: &str| format!("One\n\n#figure[{p}]\n\nText beside it.\n");
    let top = format!("{PAGE}figure {{ placement: top; }}\n");
    check("a float", &top, figure, &[400.0]);
    let wrap = format!("{PAGE}figure {{ placement: wrap; }}\nplot {{ width: 50%; }}\n");
    for (picture, _) in KINDS {
        let found = widths(&wrap, &figure(picture));
        assert!(near(&found, &[200.0]), "{found:?} for {picture}");
    }
    let whole = format!("{PAGE}figure {{ placement: wrap; }}\nimage, draw {{ width: 100%; }}\n");
    let found = KINDS.map(|(picture, _)| widths(&whole, &figure(picture)));
    assert!(found[0][0] < 300.0, "{found:?}");
    assert!(found.iter().all(|f| near(f, &found[0])), "{found:?}");
    // A figure that is itself a part of the body's width, wider than its
    // picture or as wide.
    for (part, expected) in [("60%", 120.0), ("75%", 150.0)] {
        let sheet =
            format!("{PAGE}figure {{ placement: wrap; width: {part}; }}\nplot {{ width: 50%; }}\n");
        for (picture, _) in KINDS {
            let found = widths(&sheet, &figure(picture));
            assert!(near(&found, &[expected]), "{found:?} for {picture}");
        }
    }
    let filled = format!(
        "{PAGE}figure {{ placement: wrap; width: 60%; }}\nimage, draw {{ width: 100%; }}\n"
    );
    for (picture, _) in KINDS {
        let found = widths(&filled, &figure(picture));
        assert!(near(&found, &[240.0]), "{found:?} for {picture}");
    }
}

/// A `wrap` figure that finds no room beside its text and moves to the top
/// of the next page takes the whole body there.
#[test]
fn a_float_moved_to_the_next_page_takes_its_whole_width() {
    let sheet = format!(
        "{PAGE}figure {{ placement: wrap; }}\nimage, draw {{ width: 100%; }}\n\
         .tall {{ min-height: 560pt; }}\n"
    );
    for (picture, _) in KINDS {
        let main =
            format!("#box(class: \"tall\")[Tall]\n\n#figure[{picture}]\n\nText beside it.\n");
        let (found, _) = seen(&world(&sheet, &main));
        assert_eq!(found[0].page, 1, "{found:?} for {picture}");
        assert!(
            (found[0].width - 400.0).abs() < 0.05,
            "{found:?} for {picture}"
        );
    }
}

/// A block as wide as its content is as wide as a drawing in it, which
/// takes its part of the width there is around the block, not of the block.
#[test]
fn in_blocks_as_wide_as_their_content() {
    let sheet = format!("{PAGE}.card {{ width: fit-content; padding: 0pt 10pt; }}\n");
    for (picture, part) in &KINDS[1..] {
        let card = format!("#box(class: \"card\")[{picture}]");
        let found = widths(&sheet, &format!("{card}\n\n{}", narrow(&card)));
        assert!(
            near(&found, &[380.0 * part, 80.0 * part]),
            "{found:?} for {picture}"
        );
        // In a float in it, and in a block as wide as the body in it.
        let float = format!("#box(class: \"card\")[#figure[\nAbove\n\n{picture}\n]]\n\nAfter\n");
        let floating = format!("{sheet}figure {{ placement: top; }}\n");
        let found = widths(&floating, &float);
        assert!(near(&found, &[380.0 * part]), "{found:?} for {picture}");
        let inner = format!("#box(class: \"card\")[#box(class: \"body\")[{picture}]]");
        let within = format!("{sheet}.body {{ align-box: body; }}\n");
        let found = widths(&within, &inner);
        assert!(near(&found, &[400.0 * part]), "{found:?} for {picture}");
        let columns = format!("#box(class: \"cols\")[\n{card}\n\nText\n]\n");
        let found = widths(&sheet, &columns);
        assert!(found[0] <= 170.05, "{found:?} for {picture}");
    }
}

/// A drawing whose label leaves it no room in a narrow line.
const LABELLED: &str = "#draw(alt: \"a\")[\n#shape(rect((0, 0), (2, 1)))\n\
     #label((1, 2))[a label of some length]\n]";

fn warnings(world: &World, target: Target) -> usize {
    let found = folio::compile(world, target, None).unwrap();
    let wider = |m: &str| m.contains("wider than the part of its line");
    (found.diagnostics.iter())
        .filter(|d| wider(&d.message))
        .count()
}

/// The warning for a drawing wider than its part is of the line it is set
/// in, not of the default master's.
#[test]
fn a_drawing_too_wide_warns_at_its_own_line() {
    let sheet = format!("{PAGE}draw {{ width: 30%; }}\n");
    for target in [Target::Pdf, Target::Docx] {
        assert_eq!(warnings(&world(&sheet, LABELLED), target), 0);
        assert_eq!(warnings(&world(&sheet, &narrow(LABELLED)), target), 1);
    }
    // Too wide for the default master's lines alone.
    let sheet = sheet
        .replace(
            "margin-inner: 50pt; margin-outer: 50pt",
            "margin-inner: 200pt; margin-outer: 200pt",
        )
        .replace(
            "page.narrow { margin-inner: 200pt; margin-outer: 200pt; }",
            "page.narrow { margin-inner: 50pt; margin-outer: 50pt; }",
        );
    assert_eq!(warnings(&world(&sheet, &narrow(LABELLED)), Target::Pdf), 0);
}

/// The warnings of the slides of a handout are the handout's.
#[test]
fn a_drawing_too_wide_on_a_slide_of_a_handout_warns() {
    let sheet = format!("{DECK}doc {{ presentation: handout; }}\ndraw {{ width: 5%; }}\n");
    let main = format!("#slide[\n= One\n\n{LABELLED}\n]\n");
    for target in [Target::Pdf, Target::Docx] {
        assert_eq!(warnings(&world(&sheet, &main), target), 1, "{target:?}");
    }
}

/// Nor are those of a step alone lost.
#[test]
fn a_drawing_too_wide_on_a_step_warns() {
    let sheet = format!(
        "{DECK}draw {{ width: 5%; }}\nlabel {{ font-size: 0.5pt; }}\n\
         label:step(2) {{ font-size: 10pt; }}\n"
    );
    let main = format!("#slide[\n= One\n\n{LABELLED}\n\n#pause\n\nMore\n]\n");
    let world = world(&sheet, &main);
    for target in [Target::Pdf, Target::Pptx, Target::Live] {
        assert!(warnings(&world, target) > 0, "{target:?}");
    }
    // A slide shown outside a check says nothing of it.
    assert!(folio::live::slide(&world, None, 0).unwrap().is_some());
}

/// A hidden drawing in a block as wide as its content keeps the room it
/// takes where it shows, on any page master.
#[test]
fn a_hidden_drawing_in_a_fitted_block_keeps_its_room() {
    let card = format!("#box(class: \"card\")[#box(class: \"answer\")[{DRAW}]]");
    let main = format!("{card}\n\nAfter\n\n{}", narrow(&card));
    let place = |display: &str| {
        let sheet =
            format!("{PAGE}.card {{ width: fit-content; }}\n.answer {{ display: {display}; }}\n");
        let (_, runs) = seen(&world(&sheet, &main));
        runs.iter().map(|r| (r.page, r.y)).collect::<Vec<_>>()
    };
    let (shown, hidden) = (place("show"), place("hidden"));
    assert_eq!(shown.len(), hidden.len());
    for (s, h) in shown.iter().zip(&hidden) {
        assert!(
            s.0 == h.0 && (s.1 - h.1).abs() < 0.05,
            "{shown:?} {hidden:?}"
        );
    }
}

/// Word writes a drawing whose labels keep it wider than its part as the
/// page has it: its geometry in the room they leave, not as wide as they
/// are.
#[test]
fn a_drawing_too_wide_is_the_same_in_word() {
    let sheet = format!("{PAGE}draw {{ width: 30%; export-as: native; }}\n");
    let world = world(&sheet, &narrow(LABELLED));
    let (pictures, _) = seen(&world);
    let xml = package(&world, Target::Docx, "word/document.xml");
    let emu = |pt: f64| (pt * 12700.0).round();
    let extent: Vec<f64> = (xml.split("<wp:extent ").nth(1).unwrap().split('"'))
        .filter_map(|n| n.parse().ok())
        .take(2)
        .collect();
    for (found, expected) in extent
        .iter()
        .zip([pictures[0].width, pictures[0].height].map(emu))
    {
        assert!((found - expected).abs() < 200.0, "{extent:?} {pictures:?}");
    }
    // As tall and wide on both pages, with another rectangle.
    let sheet = format!("{PAGE}draw {{ width: 15%; height: 60pt; export-as: native; }}\n");
    let both = self::world(&sheet, &format!("{LABELLED}\n\n{}", narrow(LABELLED)));
    let xml = package(&both, Target::Docx, "word/document.xml");
    let mut shapes: Vec<&str> = (xml.split("<a:ext cx=\"").skip(1))
        .filter_map(|rest| rest.split('"').next())
        .collect();
    let half = shapes.split_off(shapes.len() / 2);
    assert_ne!(shapes, half, "{xml}");
}

/// Slides whose layout `side` has a body 200pt wide, half that of the
/// other slides.
const DECK: &str = "doc { font: \"Source Serif 4\"; font-size: 10pt; }\n\
     slide-master \"M\" { slide-size: 500pt 300pt; }\n\
     slide-layout \"wide\" { title: area(10%, 5%, 80%, 10%); body: area(10%, 20%, 80%, 75%); }\n\
     slide-layout \"side\" { title: area(10%, 5%, 40%, 10%); body: area(10%, 20%, 40%, 75%); }\n\
     slide { slide-layout: \"wide\"; }\n\
     slide.side { slide-layout: \"side\"; }\n\
     heading { slide-role: title; }\n\
     image { width: 50%; }\n\
     draw { width: 50%; }\n\
     plot { width: 100%; }\n";

#[test]
fn on_slides_of_other_layouts() {
    let deck = |p: &str| {
        format!("#slide[\n= One\n\n{p}\n]\n\n#slide(class: \"side\")[\n= Two\n\n{p}\n]\n")
    };
    check("slides", DECK, deck, &[400.0, 200.0]);
}

/// The frames of an animation, which are drawn in place of its final
/// state, are drawn at its size.
#[test]
fn sampled_frames_take_the_size_of_their_slide() {
    let sheet = format!("{DECK}animate {{ animation-frames: 3; }}\n");
    let ball =
        "#animate(to: 2s, t => [\n#draw(alt: \"a\")[#shape(circle((t / 1s * 3, 0), 0.5))]\n])";
    let main =
        format!("#slide[\n= One\n\nText\n]\n\n#slide(class: \"side\")[\n= Two\n\n{ball}\n]\n");
    let world = world(&sheet, &main);
    let pages = folio::deck_pages(&world, Target::Pdf, None)
        .unwrap()
        .unwrap();
    // The right-most point drawn in the body of each page.
    fn right(fragment: &Fragment, x: f64) -> f64 {
        (fragment.items.iter()).fold(0.0, |most: f64, (at, item)| {
            let x = x + at.x.to_pt();
            most.max(match item {
                FragmentItem::Group(group) => right(group, x),
                FragmentItem::Shape { shape, .. } => {
                    let ends = shape.path.0.iter().filter_map(|item| match item {
                        PathItem::MoveTo(p) | PathItem::LineTo(p) | PathItem::CubicTo(_, _, p) => {
                            Some(p.x.to_pt())
                        }
                        PathItem::ClosePath => None,
                    });
                    x + ends.fold(0.0, f64::max)
                }
                _ => 0.0,
            })
        })
    }
    let found: Vec<f64> = (pages.pages.iter().skip(1))
        .map(|page| right(&page.fragment, 0.0))
        .collect();
    assert!(found.len() > 2, "{found:?}");
    // The body starts at 50pt, and the drawing is 100pt wide.
    let last = found.iter().copied().fold(0.0, f64::max);
    assert!((last - 150.0).abs() < 1.0, "{found:?}");
    assert!(found[0] < 80.0, "{found:?}");
}

/// Word and PowerPoint write a drawing as shapes at the size layout keeps
/// for it.
#[test]
fn office_shapes_take_the_size_of_their_place() {
    let sheet = |sheet: &str| format!("{sheet}draw {{ export-as: native; }}\n");
    let word = world(&sheet(PAGE), &narrow(DRAW));
    let xml = package(&word, Target::Docx, "word/document.xml");
    // 50pt, in EMU.
    assert!(xml.contains("<wp:extent cx=\"635000\""), "{xml}");
    assert!(xml.contains("<a:ext cx=\"635000\""), "{xml}");
    let deck = format!("#slide(class: \"side\")[\n= Two\n\n{DRAW}\n]\n");
    let slide = package(
        &world(&sheet(DECK), &deck),
        Target::Pptx,
        "ppt/slides/slide1.xml",
    );
    assert!(slide.contains("<a:chExt cx=\"1270000\""), "{slide}");
}

/// A handout's slides are pictures as wide as their lines, on each page
/// master, in Word too.
#[test]
fn slides_of_a_handout_take_the_width_of_their_page() {
    let sheet = format!(
        "{PAGE}doc {{ presentation: handout; }}\n\
         slide-master \"M\" {{ slide-size: 400pt 300pt; }}\n"
    );
    let slide = "#slide[\nOn the slide.\n]";
    let handout = world(&sheet, &format!("{slide}\n\n{}", narrow(slide)));
    let xml = package(&handout, Target::Docx, "word/document.xml");
    // 400pt and 100pt, in EMU.
    let found: Vec<&str> = (xml.split("<wp:extent cx=\"").skip(1))
        .filter_map(|rest| rest.split('"').next())
        .collect();
    assert_eq!(found, ["5080000", "1270000"]);
}

/// The part `name` of the package that `world` builds for `target`.
fn package(world: &World, target: Target, name: &str) -> String {
    let output = folio::compile(world, target, None).unwrap().output.unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(output.to_vec())).unwrap();
    let mut xml = String::new();
    std::io::Read::read_to_string(&mut zip.by_name(name).unwrap(), &mut xml).unwrap();
    xml
}
