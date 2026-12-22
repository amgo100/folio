//! Page backdrops (SPEC §7.1, #1637): graphic primitives a page master draws
//! on each of its pages as an artifact, behind all else they show, with
//! turned labels, reserved regions and packages' backdrop functions.

use std::path::Path;

use folio::loader::Loader;
use folio::{Fragment, FragmentItem, Name, Target, World};
use folio_component::{PathItem, Point};

const MANIFEST: &str = r#"
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
lang = "en"
styles = ["styles/main.fsty"]

[variants.a]
targets = ["pdf"]
"#;

const PAGE: &str = "page { page-size: 200mm 300mm; margin-top: 20mm; margin-bottom: 40mm; \
                    margin-inner: 30mm; margin-outer: 20mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 10pt; }\n";

fn variant(name: &str) -> Option<Name> {
    Name::new(name)
}

fn world(main: &str, sheet: &str) -> World {
    let mut world = World::builder().build(MANIFEST, None).unwrap();
    world.set_source("main.fol", main).unwrap();
    world
        .set_source("styles/main.fsty", &format!("{PAGE}{sheet}"))
        .unwrap();
    world
}

/// A world whose project uses the package `@school/scan` of `lib`.
fn with_package(lib: &str, sheet: &str) -> World {
    let mut world = World::builder()
        .build(
            &format!("{MANIFEST}\n[components]\n\"@school/scan\" = {{ path = \"scan\" }}\n"),
            None,
        )
        .unwrap();
    world.set_source("main.fol", "Text").unwrap();
    world
        .set_source("styles/main.fsty", &format!("{PAGE}{sheet}"))
        .unwrap();
    world
        .set_file(
            "scan/folio-package.toml",
            b"[package]\nname = \"@school/scan\"\nversion = \"1.0.0\"\nfolio-component = \"1\"\n\
              edition = \"2027\"\n\n[backdrops.marks]\nfunction = \"marks\"\n"
                .to_vec(),
        )
        .unwrap();
    world.set_source("scan/lib.fol", lib).unwrap();
    world
}

/// Adds the boxes of the shapes of a fragment at `at`, in millimetres.
fn walk(fragment: &Fragment, at: Point, out: &mut Vec<[f64; 4]>) {
    for (pos, item) in &fragment.items {
        let origin = at + *pos;
        match item {
            FragmentItem::Group(group) => walk(group, origin, out),
            FragmentItem::Shape { shape, .. } => {
                let points: Vec<Point> = shape
                    .path
                    .0
                    .iter()
                    .flat_map(|i| match i {
                        PathItem::MoveTo(p) | PathItem::LineTo(p) => vec![origin + *p],
                        PathItem::CubicTo(_, _, p) => vec![origin + *p],
                        PathItem::ClosePath => Vec::new(),
                    })
                    .collect();
                let mm = |x: f64| (x * 25.4 / 72.0 * 10.0).round() / 10.0;
                let of = |f: fn(f64, f64) -> f64, x: fn(&Point) -> f64| {
                    mm(points.iter().map(x).reduce(f).expect("a path has points"))
                };
                let (x, y) = (|p: &Point| p.x.to_pt(), |p: &Point| p.y.to_pt());
                out.push([
                    of(f64::min, x),
                    of(f64::min, y),
                    of(f64::max, x),
                    of(f64::max, y),
                ]);
            }
            _ => {}
        }
    }
}

/// The boxes, in millimetres to a tenth, of the shapes a page's backdrop
/// draws: the artifact before the page's body.
fn shapes(page: &folio::Page) -> Vec<[f64; 4]> {
    let mut out = Vec::new();
    if let Some((at, FragmentItem::Group(backdrop))) = page.fragment.items.first()
        && backdrop.artifact
    {
        walk(backdrop, *at, &mut out);
    }
    out
}

fn pages(world: &World) -> Vec<folio::Page> {
    let pages = folio::pages(world, Target::Pdf, variant("a").as_ref())
        .unwrap()
        .unwrap();
    assert_eq!(messages(world), Vec::<String>::new());
    pages.pages.iter().cloned().collect()
}

fn messages(world: &World) -> Vec<String> {
    folio::compile(world, Target::Pdf, variant("a").as_ref())
        .unwrap()
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        // The tests write no lockfile.
        .filter(|message| !message.contains("`folio.lock`"))
        .collect()
}

/// A backdrop stands at ratios and lengths of the page, or of its body, on
/// every page of its master and on no other's.
#[test]
fn a_backdrop_is_drawn_on_each_page_of_its_master() {
    let world = world(
        "One\n\n#section(class: \"plain\")[Two]\n\n#section(class: \"new\")[Three]",
        "page { backdrop: shape(rect((17mm, 10mm), (100% - 17mm, 50%))) \
           path((0%, 0%), (100%, 0%), of: body); }\n\
         page.bare { backdrop: none; }\n\
         .plain { break-before: page(bare); }\n.new { break-before: page; }",
    );
    let pages = pages(&world);
    assert_eq!(pages.len(), 3);
    let drawn = vec![[17.0, 150.0, 183.0, 290.0], [30.0, 260.0, 180.0, 260.0]];
    assert_eq!(shapes(&pages[0]), drawn);
    assert_eq!(shapes(&pages[1]), Vec::<[f64; 4]>::new());
    assert_eq!(shapes(&pages[2]), drawn);
}

/// On the left-hand pages of a two-sided document the body is mirrored,
/// and what stands in it with it.
#[test]
fn a_backdrop_in_the_body_follows_a_mirrored_page() {
    let world = world(
        "One\n\n#section(class: \"new\")[Two]",
        "page { sides: two; backdrop: path((0%, 0%), (100%, 0%), of: body); }\n\
         .new { break-before: page; }",
    );
    let pages = pages(&world);
    assert_eq!(shapes(&pages[0]), [[30.0, 260.0, 180.0, 260.0]]);
    assert_eq!(shapes(&pages[1]), [[20.0, 260.0, 170.0, 260.0]]);
}

/// Rules that name the page style a backdrop, and a rule for drawings does
/// not; `display: none` leaves a primitive out.
#[test]
fn a_backdrop_is_styled_through_the_page() {
    let world = world(
        "One",
        "page { backdrop: shape(rect((10mm, 10mm), (20mm, 20mm)), class: \"a\") \
           shape(rect((30mm, 10mm), (40mm, 20mm)), class: \"b\") \
           group(shape(rect((50mm, 10mm), (60mm, 20mm))), class: \"c\"); }\n\
         shape { fill: #ff0000; }\n\
         page backdrop shape.a { fill: #00ff00; stroke: none; }\n\
         page backdrop shape.b { display: none; }\n\
         page backdrop group.c > shape { fill: none; stroke: 2pt solid #0000ff; }",
    );
    let page = &pages(&world)[0];
    let Some((_, FragmentItem::Group(backdrop))) = page.fragment.items.first() else {
        panic!("no backdrop");
    };
    let looks: Vec<String> = backdrop
        .items
        .iter()
        .filter_map(|(_, item)| match item {
            FragmentItem::Shape { shape, .. } => Some(match (&shape.fill, &shape.stroke) {
                (Some(folio_component::Paint::Solid(c)), None) => {
                    format!("fill {} {} {}", c.r, c.g, c.b)
                }
                (None, Some(s)) => format!("line {}", s.thickness.to_pt()),
                _ => "both".into(),
            }),
            _ => None,
        })
        .collect();
    assert_eq!(looks, ["fill 0 255 0", "line 2"]);
}

/// A label turned by a quarter turn stands sideways about its point, drawn
/// as the outlines of its glyphs; upright, it is text.
#[test]
fn labels_turn_about_their_middle() {
    let of = |rotate: &str| {
        let world = world(
            "One",
            &format!(
                "page {{ backdrop: label((100mm, 150mm), \"Do not write here\"{rotate}, \
                 region: \"note\"); }}\n\
                 page backdrop label {{ padding: 1mm 3mm; background: #ffffff; }}"
            ),
        );
        let page = pages(&world).remove(0);
        let region = page.regions[0].rect;
        let mm = |x: folio_component::Abs| x.to_pt() * 25.4 / 72.0;
        let middle = (
            mm(region.origin.x + region.size.width / 2.0),
            mm(region.origin.y + region.size.height / 2.0),
        );
        assert!((middle.0 - 100.0).abs() < 1e-6 && (middle.1 - 150.0).abs() < 1e-6);
        (mm(region.size.width), mm(region.size.height), shapes(&page))
    };
    let (w, h, upright) = of("");
    assert!(w > 4.0 * h, "{w} by {h}");
    assert_eq!(upright.len(), 1, "its background; its text is text");
    for turn in ["90deg", "270deg"] {
        let (tw, th, turned) = of(&format!(", rotate: {turn}"));
        assert!((tw - h).abs() < 1e-9 && (th - w).abs() < 1e-9);
        assert_eq!(turned.len(), 2, "its background and its glyphs");
        let (plate, glyphs) = (turned[0], turned[1]);
        // The glyphs stand inside the plate's padding.
        assert!(glyphs[0] >= plate[0] + 0.9 && glyphs[2] <= plate[2] - 0.9);
        assert!(glyphs[1] >= plate[1] + 2.8 && glyphs[3] <= plate[3] - 2.8);
    }
    assert_eq!(of(", rotate: 180deg").2.len(), 2);
}

/// `region:` reserves the box of a primitive's points under a name.
#[test]
fn regions_are_kept_with_the_page() {
    let world = world(
        "One",
        "page { backdrop: \
           shape(rect((80mm, 8mm), (120mm, 20mm), radius: 2mm), region: \"page-code\") \
           shape(circle((10mm, 290mm), 5mm), region: \"corner\"); }",
    );
    let regions: Vec<(String, [f64; 4])> = pages(&world)[0]
        .regions
        .iter()
        .map(|r| {
            let mm = |x: folio_component::Abs| (x.to_pt() * 254.0 / 72.0).round() / 10.0;
            let rect = [
                mm(r.rect.origin.x),
                mm(r.rect.origin.y),
                mm(r.rect.size.width),
                mm(r.rect.size.height),
            ];
            (r.name.to_string(), rect)
        })
        .collect();
    assert_eq!(
        regions,
        [
            ("page-code".to_string(), [80.0, 280.0, 40.0, 12.0]),
            ("corner".to_string(), [5.0, 5.0, 10.0, 10.0]),
        ]
    );
}

/// What a backdrop does not take is an error where it is written.
#[test]
fn what_a_backdrop_does_not_take_is_an_error() {
    let errors =
        |backdrop: &str| messages(&world("One", &format!("page {{ backdrop: {backdrop}; }}")));
    for (backdrop, message) in [
        (
            "axis((0%, 0%), (100%, 0%))",
            "a page backdrop does not draw `axis`",
        ),
        (
            "\"text\"",
            "a page's backdrop holds graphic primitives only",
        ),
        (
            "shape(rect((1, 2), (3, 4)))",
            "a page backdrop's coordinate is",
        ),
        (
            "label((50%, 50%), \"x\", rotate: 45deg)",
            "turns by quarter turns",
        ),
        ("shape(circle((0%, 0%), 1mm), rotate: 90deg)", "`rotate`"),
        ("shape(circle((0%, 0%), 1mm), of: margin)", "`of` says"),
        ("shape(circle((0%, 0%), 1mm), region: 3)", "`region` takes"),
        ("scan.marks()", "no package in use has the namespace `scan`"),
    ] {
        let found = errors(backdrop);
        assert!(
            found.len() == 1 && found[0].contains(message),
            "{backdrop}: {found:?}"
        );
    }
}

/// A package's function computes a backdrop from the page's measures, in
/// millimetres.
#[test]
fn a_package_computes_a_backdrop() {
    let lib = "#let marks(page) = (\n\
        (shape: rect((5, 5), (page.width - 5, page.height - 5)), radius: 2, region: \"all\"),\n\
        ((path: ((page.body.x, page.body.y), (page.body.x + page.body.width, page.body.y))),),\n\
        (group: ((shape: circle((10, 10), 2)),), of: \"body\"),\n\
        (label: \"Stop\", at: (page.width / 2, 10), rotate: 90deg),\n)";
    let world = with_package(lib, "page { backdrop: scan.marks(); }");
    let page = pages(&world).remove(0);
    let drawn = shapes(&page);
    assert_eq!(
        drawn[..3],
        [
            [5.0, 5.0, 195.0, 295.0],
            [30.0, 260.0, 180.0, 260.0],
            [38.0, 248.0, 42.0, 252.0],
        ]
    );
    assert_eq!(drawn.len(), 4);
    assert_eq!(page.regions[0].name, "all");
}

/// What a package's function gets wrong is an error that names it.
#[test]
fn a_package_function_that_fails_is_an_error() {
    let errors = |body: &str, call: &str| {
        messages(&with_package(
            &format!("#let marks(page) = {body}"),
            &format!("page {{ backdrop: scan.{call}(); }}"),
        ))
    };
    for (body, call, message) in [
        (
            "(5,)",
            "marks",
            "`scan.marks()`: a value of type int is no primitive",
        ),
        ("((shape: 3),)", "marks", "a `shape` is a geometry"),
        (
            "((label: \"x\", at: (1, 2), rotate: 30deg),)",
            "marks",
            "quarter turns",
        ),
        ("((line: 3),)", "marks", "one of the keys"),
        ("page.nothing", "marks", "page backdrop `scan.marks`"),
        ("()", "mark", "declares no page backdrop `mark`"),
    ] {
        let found = errors(body, call);
        assert!(
            found.len() == 1 && found[0].contains(message),
            "{body}: {found:?}"
        );
    }
}

/// A slide master's backdrop is on each of its slides, on every step.
#[test]
fn a_slide_master_has_a_backdrop() {
    let world = world(
        "#slide[One\n\n#pause\n\nTwo]\n\n#slide[Three]",
        "doc { presentation: deck; }\n\
         slide-master \"m\" { slide-size: 200mm 100mm; \
           backdrop: shape(rect((0%, 100% - 3mm), (100%, 100%)), class: \"top\"); }\n\
         page backdrop shape.top { fill: #b4632d; stroke: none; }",
    );
    let pages = folio::pages(&world, Target::Pdf, variant("a").as_ref())
        .unwrap()
        .unwrap();
    assert_eq!(pages.pages.len(), 2);
    for page in &pages.pages {
        assert_eq!(shapes(page), [[0.0, 0.0, 200.0, 3.0]]);
    }
    assert_eq!(messages(&world), Vec::<String>::new());
}

/// The scanned paper of the corpus: its package reads the marker profile
/// from a data file and reserves the code's plate and the scan backdrop.
#[test]
fn the_scanned_paper_reserves_its_regions() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/scanned");
    let mut loader = Loader::new(&root).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    loader.load(&mut world, &mut Vec::new()).unwrap();
    let pages = folio::pages(&world, Target::Pdf, variant("paper").as_ref())
        .unwrap()
        .unwrap();
    // The cover has a backdrop of its own, which the scanner does not read.
    let cover = &pages.pages[1];
    assert!(cover.regions.is_empty(), "the cover is not scanned");
    let names: Vec<&str> = pages.pages[2]
        .regions
        .iter()
        .map(|r| r.name.as_str())
        .collect();
    assert_eq!(names, ["scan-frame", "page-code"]);
}

/// A slide that a step leaves empty still has its master's backdrop: on the
/// PDF's step page, live, and in a handout's picture.
#[test]
fn an_empty_step_keeps_the_frame() {
    let master = "slide-master \"m\" { slide-size: 200mm 100mm; \
                    backdrop: shape(rect((0%, 100% - 3mm), (100%, 100%))); }";
    let bar = [[0.0, 0.0, 200.0, 3.0]];
    let deck = world(
        "#slide[\n#pause\n\nText\n]",
        &format!("doc {{ presentation: deck; }}\n{master}"),
    );
    let stepped = folio::deck_pages(&deck, Target::Pdf, variant("a").as_ref())
        .unwrap()
        .unwrap();
    assert_eq!(stepped.pages.len(), 2);
    for page in &stepped.pages {
        assert_eq!(shapes(page), bar);
    }
    let slide = folio::live::slide(&deck, variant("a").as_ref(), 0)
        .unwrap()
        .unwrap();
    for step in 1..=2 {
        assert_eq!(shapes(&slide.at(step).pages[0]), bar, "live step {step}");
    }

    // The handout shows the last step, which lays nothing out.
    let handout = world(
        "#slide[#only(\"1\")[Text] #only(\"2\")[]]",
        &format!("doc {{ presentation: handout; }}\n{master}"),
    );
    let made = folio::pages(&handout, Target::Pdf, variant("a").as_ref())
        .unwrap()
        .unwrap();
    let page = &made.pages[0];
    let mut drawn = Vec::new();
    walk(&page.fragment, Point::zero(), &mut drawn);
    assert!(!drawn.is_empty(), "the slide's picture has its backdrop");
}

/// On a slide's pages, a package's backdrop function is told the slide's
/// deck section and the deck's sections, so that it draws the deck's
/// progress (D-1638-2): a mark per section, the slide's of class
/// `current`.
#[test]
fn a_package_s_backdrop_draws_a_deck_s_progress() {
    let lib = "#let marks(page) = {\n\
        let out = ()\n\
        for (i, title) in page.sections.enumerate() {\n\
          let class = if page.section == i + 1 { \"current\" } else { \"mark\" }\n\
          out.push((shape: circle((10 + 10 * i, 10), 2 + int(page.section == i + 1)), class: class))\n\
        }\n\
        out\n\
      }";
    let mut world = with_package(
        lib,
        "page { backdrop: scan.marks(); }\npage backdrop shape.current { fill: #c03020; }\n",
    );
    world
        .set_source(
            "main.fol",
            "#slide[Opening.]\n\n= Forces\n\n#slide[One.]\n\n#slide[Two.]\n\n\
             #slide[#speaker[Recap.]]\n\n= Energy\n\n#slide[Three.]\n",
        )
        .unwrap();
    let pages = pages(&world);
    // A slide of speaker notes alone has no page.
    assert_eq!(pages.len(), 4);
    // Before the first section: two marks, neither current. The current
    // mark is filled as well as stroked: one box for both.
    let widths = |page: &folio::Page| -> Vec<f64> {
        let mut drawn = shapes(page);
        drawn.dedup();
        drawn
            .iter()
            .map(|[x0, _, x1, _]| ((x1 - x0) * 10.0).round() / 10.0)
            .collect()
    };
    assert_eq!(widths(&pages[0]), [4.0, 4.0]);
    assert_eq!(widths(&pages[1]), [6.0, 4.0]);
    assert_eq!(widths(&pages[2]), [6.0, 4.0]);
    assert_eq!(widths(&pages[3]), [4.0, 6.0]);
}

/// In PowerPoint, a slide whose backdrop draws its deck section's progress
/// has a backdrop of its own, the master's shapes hidden (#1638): each slide
/// marks its own section.
#[test]
fn a_deck_s_progress_is_each_slide_s_own_backdrop_in_powerpoint() {
    let lib = "#let marks(page) = {\n\
        let out = ()\n\
        for (i, title) in page.sections.enumerate() {\n\
          let class = if page.section == i + 1 { \"current\" } else { \"mark\" }\n\
          out.push((shape: circle((10 + 10 * i, 10), 2 + int(page.section == i + 1)), class: class))\n\
        }\n\
        out\n\
      }";
    let mut world = World::builder()
        .build(
            &format!(
                "{}\n[components]\n\"@school/scan\" = {{ path = \"scan\" }}\n",
                MANIFEST.replace("targets = [\"pdf\"]", "targets = [\"pptx\"]")
            ),
            None,
        )
        .unwrap();
    world
        .set_source(
            "styles/main.fsty",
            "doc { font: \"Source Serif 4\"; font-size: 10pt; }\n\
             page { backdrop: scan.marks(); }\npage backdrop shape.current { fill: #c03020; }\n",
        )
        .unwrap();
    world
        .set_file(
            "scan/folio-package.toml",
            b"[package]\nname = \"@school/scan\"\nversion = \"1.0.0\"\nfolio-component = \"1\"\n\
              edition = \"2027\"\n\n[backdrops.marks]\nfunction = \"marks\"\n"
                .to_vec(),
        )
        .unwrap();
    world.set_source("scan/lib.fol", lib).unwrap();
    world
        .set_source(
            "main.fol",
            "#slide[Opening.]\n\n= Forces\n\n#slide[One.]\n\n= Energy\n\n#slide[Three.]\n",
        )
        .unwrap();
    let compiled = folio::compile(&world, Target::Pptx, variant("a").as_ref()).unwrap();
    let bytes = compiled.output.expect("a deck");
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut read = |name: &str| {
        use std::io::Read;
        let mut out = String::new();
        archive
            .by_name(name)
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        out
    };
    let slides: Vec<String> = (1..=3)
        .map(|n| read(&format!("ppt/slides/slide{n}.xml")))
        .collect();
    for slide in &slides {
        assert!(slide.contains("showMasterSp=\"0\""), "{slide}");
    }
    // Before the first section no mark is current; then the first is.
    assert!(!slides[0].contains("C03020"), "{}", slides[0]);
    assert!(slides[1].contains("C03020"), "{}", slides[1]);
    assert!(slides[2].contains("C03020"), "{}", slides[2]);
    assert_ne!(slides[1], slides[2]);
}
