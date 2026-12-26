//! The part `marker` (SPEC §4.5, D-2050-1, #2050): the number, bullet or
//! word that starts an element, styled by itself.

use std::io::{Cursor, Read};

use folio::{BuildKey, Fragment, FragmentItem, GlyphRun, ReportItem, Severity, Target, World};
use folio_component::{Paint, Point};

const MANIFEST: &str = r#"
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
lang = "en"
styles = ["styles/main.fsty"]

[components]
exam = {}
"#;

const PAGE: &str = "page { page-size: (300pt, 400pt); margin-inner: 72pt; margin-outer: 72pt; }\n\
    doc { font: \"Source Serif 4\"; font-size: 10pt; }\n\
    list, enum { padding-start: 0; }\n";

fn world(main: &str, sheet: &str) -> World {
    let mut world = World::builder()
        .bundled_packages(folio::bundled::PACKAGES.iter().copied())
        .build(MANIFEST, None)
        .unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world.set_source("main.fol", main).unwrap();
    world
        .set_source("styles/main.fsty", &format!("{PAGE}{sheet}"))
        .unwrap();
    world
}

fn diagnostics(world: &World) -> Vec<String> {
    let compiled = folio::compile(world, Target::Pdf, None).unwrap();
    let shown = compiled.diagnostics.iter();
    shown
        .map(|d| match d.severity {
            Severity::Error => format!("error: {}", d.message),
            _ => d.message.to_string(),
        })
        .collect()
}

fn walk(fragment: &Fragment, at: Point, out: &mut Vec<(GlyphRun, Point)>) {
    for (pos, item) in &fragment.items {
        let origin = at + *pos;
        match item {
            FragmentItem::Group(group) => walk(group, origin, out),
            FragmentItem::Text(run) => out.push((run.clone(), origin)),
            _ => {}
        }
    }
}

/// Each glyph run of the build's pages, with where it starts.
fn runs(world: &World) -> Vec<(GlyphRun, Point)> {
    assert_eq!(diagnostics(world), Vec::<String>::new());
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let mut out = Vec::new();
    for page in &pages.pages {
        walk(&page.fragment, Point::zero(), &mut out);
    }
    out
}

/// The run that starts with `text`.
#[track_caller]
fn run<'a>(runs: &'a [(GlyphRun, Point)], text: &str) -> &'a (GlyphRun, Point) {
    let texts = || runs.iter().map(|(r, _)| &r.text).collect::<Vec<_>>();
    runs.iter()
        .find(|(r, _)| r.text.starts_with(text))
        .unwrap_or_else(|| panic!("no run starts with {text:?}: {:?}", texts()))
}

/// The colour of a run, as `#rrggbb`.
fn colour(run: &(GlyphRun, Point)) -> String {
    let Paint::Solid(color) = &run.0.fill;
    let (r, g, b) = (color.r, color.g, color.b);
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// Whether the number `marker` is set in blue and bold, and `text` after it
/// is as it was.
#[track_caller]
fn checks_marker(main: &str, sheet: &str, marker: &str, text: &str) {
    let plain = runs(&world(main, ""));
    let styled = runs(&world(main, sheet));
    let (was, is) = (run(&plain, marker), run(&styled, marker));
    assert_eq!(colour(is), "#0000ff");
    assert_ne!(was.0.font, is.0.font, "not bold");
    assert_eq!(was.1.y, is.1.y);
    let (was, is) = (run(&plain, text), run(&styled, text));
    assert_eq!(colour(is), colour(was));
    assert_eq!(was.0.font, is.0.font);
}

const LOOK: &str = "{ color: #0000ff; font-weight: bold; }";

#[test]
fn numbers_and_bullets_are_styled_by_themselves() {
    checks_marker(
        "+ First item\n",
        &format!("enum-item > marker {LOOK}"),
        "1.",
        "First",
    );
    checks_marker(
        "- First item\n",
        &format!("list-item marker {LOOK}"),
        "•",
        "First",
    );
    checks_marker("- First item\n", &format!("marker {LOOK}"), "•", "First");
    let numbered = "heading { numbering: \"1\"; font-weight: 400; }";
    let heading = "= Forces\n";
    let plain = runs(&world(heading, numbered));
    let styled = runs(&world(
        heading,
        &format!("{numbered}\nheading marker {{ color: #0000ff; }}"),
    ));
    assert_eq!(colour(run(&styled, "1")), "#0000ff");
    assert_eq!(colour(run(&styled, "Forces")), colour(run(&plain, "1")));
}

#[test]
fn a_questions_number_is_styled_and_hangs() {
    let main = "#exam.question[\nA ball falls.\n\n#exam.part(marks: 2)[Find its speed.]\n]\n";
    let plain = "exam.question { template: none; numbering: \"1\"; marker-position: hanging 24pt; }\n\
                 exam.part { template: none; }\n";
    let sheet = format!("{plain}exam.question > marker {{ color: #0000ff; font-size: 14pt; }}");
    let (before, after) = (runs(&world(main, plain)), runs(&world(main, &sheet)));
    let number = run(&after, "1");
    assert_eq!(colour(number), "#0000ff");
    assert_eq!(number.0.size.to_pt(), 14.0);
    assert_eq!(number.1.x, run(&before, "1").1.x);
    // The gutter is the question's, whatever the marker's size.
    assert_eq!(run(&after, "A ball").1.x, run(&before, "A ball").1.x);
    assert_ne!(colour(run(&after, "(a)")), "#0000ff");
}

#[test]
fn a_figures_number_is_a_part_of_its_caption() {
    let main = "#figure[Body][The set-up]\n";
    for rule in ["figure marker", "caption > marker"] {
        let sheet = format!("figure {{ numbering: \"1\"; }}\n{rule} {{ color: #0000ff; }}\n");
        let styled = runs(&world(main, &sheet));
        assert_eq!(colour(run(&styled, "Figure")), "#0000ff");
        assert_ne!(colour(run(&styled, "The set-up")), "#0000ff");
    }
}

#[test]
fn a_marker_beside_a_display_takes_its_style() {
    let styled = runs(&world("+ $ x = 1 $\n", &format!("marker {LOOK}")));
    assert_eq!(colour(run(&styled, "1.")), "#0000ff");
}

#[test]
fn a_footnotes_number_is_styled_at_its_anchor_and_before_its_note() {
    let main = "Text#footnote[The note.] more.\n";
    let styled = runs(&world(main, "footnote marker { color: #0000ff; }"));
    let blue = styled.iter().filter(|r| colour(r) == "#0000ff");
    let texts: Vec<_> = blue.map(|(r, _)| r.text.trim().to_owned()).collect();
    assert_eq!(texts, ["1", "1"]);
}

#[test]
fn a_marker_can_be_left_out() {
    let styled = runs(&world("+ First\n+ Second\n", "marker { display: none; }"));
    let texts: Vec<_> = styled.iter().map(|(r, _)| r.text.as_str()).collect();
    assert_eq!(texts, ["First", "Second"]);
}

#[test]
fn a_scoped_rule_styles_markers() {
    let main = "#section[\n#rule marker { color: #0000ff; }\n+ First\n]\n\n+ Other\n";
    let w = world(main, "");
    let pages = folio::pages(&w, Target::Pdf, None).unwrap().unwrap();
    let mut out = Vec::new();
    walk(&pages.pages[0].fragment, Point::zero(), &mut out);
    let numbers: Vec<_> = out
        .iter()
        .filter(|(r, _)| r.text.starts_with("1."))
        .collect();
    assert_eq!(numbers.len(), 2);
    assert_eq!(colour(numbers[0]), "#0000ff");
    assert_ne!(colour(numbers[1]), "#0000ff");
}

/// A step restyles the parts of an element with it: its marker, and a
/// figure's caption with the marker in it.
#[test]
fn a_step_restyles_markers_and_other_parts() {
    let main = "#slide[\n+ First\n\n#figure[Body][The set-up]\n\n#pause\n\nMore.\n]\n";
    let sheet = "doc { presentation: deck; }\nmarker { font-weight: bold; }\n\
                 enum-item:step(2) { color: #0000ff; }\nfigure { numbering: \"1\"; }\n\
                 figure:step(2) { color: #0000ff; }\n";
    let w = world(main, sheet);
    let pages = folio::deck_pages(&w, Target::Pdf, None).unwrap().unwrap();
    for (n, page) in pages.pages.iter().enumerate() {
        let mut out = Vec::new();
        walk(&page.fragment, Point::zero(), &mut out);
        for text in ["1.", "First", "Figure", "The set-up"] {
            assert_eq!(
                colour(run(&out, text)) == "#0000ff",
                n == 1,
                "{text}, page {n}"
            );
        }
    }
    assert_eq!(pages.pages.len(), 2);
}

#[test]
fn a_property_of_a_box_has_no_effect_on_a_marker() {
    let w = world("+ First\n", "marker { background: #ff0000; }");
    assert_eq!(
        diagnostics(&w),
        ["`background` does not apply to a marker, so this declaration has no effect"]
    );
}

/// What a file leaves out, as its export report names it.
fn left_out(world: &World, target: Target) -> Vec<(String, String, u32)> {
    let key = BuildKey {
        variant: None,
        version: None,
        target,
    };
    let reports = folio::export_report(world, [key]).unwrap();
    let items = reports.iter().flat_map(|report| &report.items);
    items
        .filter_map(|item| match &item.item {
            ReportItem::Unsupported {
                property,
                element,
                count,
                ..
            } => Some((property.clone(), element.clone(), *count)),
            _ => None,
        })
        .collect()
}

/// The text of the part `name` of the file `world` builds for `target`.
fn part(world: &World, target: Target, name: &str) -> String {
    let compiled = folio::compile(world, target, None).unwrap();
    let parts = parts(&compiled.output.unwrap());
    parts.into_iter().find(|p| p.0 == name).unwrap().1
}

/// Word's label takes the marker's look, and the text of the item none of
/// it: the run properties of the list's level.
#[test]
fn words_labels_take_the_look_of_markers() {
    let look = "marker { color: #0000fe; font-size: 14pt; font-weight: bold; }";
    for main in ["- One\n- Two\n", "+ One\n+ Two\n"] {
        let w = world(main, look);
        let numbering = part(&w, Target::Docx, "word/numbering.xml");
        let level = numbering.split("<w:lvl ").nth(1).unwrap();
        let level = level.split("</w:lvl>").next().unwrap();
        for property in ["<w:b/>", "w:val=\"0000FE\"", "<w:sz w:val=\"28\"/>"] {
            assert!(level.contains(property), "{property}: {level}");
        }
        assert!(!part(&w, Target::Docx, "word/document.xml").contains("0000FE"));
        assert_eq!(left_out(&w, Target::Docx), []);
    }
}

/// Items whose numbers look otherwise go on counting.
#[test]
fn a_number_of_another_look_goes_on_counting_in_word() {
    let main = "+ One\n+ Two <second>\n+ Three\n";
    let w = world(main, "#{second} > marker { color: #0000fe; }");
    let texts: Vec<_> = runs(&w)
        .iter()
        .map(|r| r.0.text.trim().to_owned())
        .collect();
    assert_eq!(texts[2], "2.", "{texts:?}");
    let numbering = part(&w, Target::Docx, "word/numbering.xml");
    assert!(numbering.contains("0000FE"), "{numbering}");
    assert!(
        numbering.contains("w:startOverride w:val=\"2\"")
            && numbering.contains("w:startOverride w:val=\"3\""),
        "{numbering}"
    );
    assert_eq!(left_out(&w, Target::Docx), []);
}

/// PowerPoint's bullet takes the colour, size and font of the marker. Its
/// weight is its text's, which the export report says.
#[test]
fn powerpoints_bullets_take_the_look_of_markers() {
    let look = "marker { color: #0000fe; font-size: 15pt; }";
    for main in ["#slide[\n- One\n- Two\n]\n", "#slide[\n+ One\n+ Two\n]\n"] {
        let w = world(main, look);
        let slide = part(&w, Target::Pptx, "ppt/slides/slide1.xml");
        let bullet = "<a:buClr><a:srgbClr val=\"0000FE\"/></a:buClr><a:buSzPct val=\"150000\"/>";
        assert_eq!(slide.matches(bullet).count(), 2, "{slide}");
        assert_eq!(slide.matches("0000FE").count(), 2, "{slide}");
        assert_eq!(left_out(&w, Target::Pptx), []);
    }
    let bold = world("#slide[\n- One\n]\n", "marker { font-weight: bold; }");
    let entry = [("marker".to_owned(), "list-item".to_owned(), 1)];
    assert_eq!(left_out(&bold, Target::Pptx), entry);
}

/// PowerPoint sizes a bullet by the first run, and draws it in that run's
/// colour where it says none; Word takes the paragraph's look.
#[test]
fn a_label_is_set_against_the_text_it_starts() {
    let look =
        "marker { font-size: 15pt; color: #000001; }\nstrong { font-size: 20pt; color: #fe0000; }";
    let w = world("#slide[\n- *One* two\n]\n", look);
    let slide = part(&w, Target::Pptx, "ppt/slides/slide1.xml");
    assert!(slide.contains("<a:buSzPct val=\"75000\"/>"), "{slide}");
    let sheet = "enum-item { color: #000001; }\nenum-item paragraph { color: #c00000; }\n\
                 enum-item > marker { color: #000001; font-weight: bold; }";
    let w = world("+ One\n\n  Two\n", sheet);
    let numbering = part(&w, Target::Docx, "word/numbering.xml");
    assert!(numbering.contains("000001"), "{numbering}");
}

/// The spaces above the paragraphs of a file, in its own units.
fn spaces(xml: &str, key: &str) -> Vec<i64> {
    let values = xml.split(key).skip(1);
    let number = |v: &str| v.split('"').next().unwrap().parse().unwrap();
    values.map(number).collect()
}

/// A marker larger than its text makes layout's line higher, and not Word's
/// or PowerPoint's: the spaces around its paragraph make up for it.
#[test]
fn the_room_of_a_larger_marker_is_in_the_spaces() {
    let look = "marker { font-size: 30pt; }";
    let main = "#slide[\n- One\n- Two\n- Three\n]\n";
    // From one item's baseline to the next's in layout.
    let step = |w: &World| {
        let runs = runs(w);
        (run(&runs, "Three").1.y - run(&runs, "Two").1.y).to_pt()
    };
    let (plain, large) = (world(main, ""), world(main, look));
    let more = step(&large) - step(&plain);
    assert!(more > 5.0, "{more}");
    let slide = |w: &World| {
        let key = "<a:spcPts val=\"";
        let own = spaces(&part(w, Target::Pptx, "ppt/slides/slide1.xml"), key);
        // The master has the space that all of them share.
        let master = part(w, Target::Pptx, "ppt/slideMasters/slideMaster1.xml");
        let shared = master.split("<p:bodyStyle>").nth(1).unwrap();
        let space = own.last().copied().unwrap_or(spaces(shared, key)[0]);
        space as f64 / 100.0
    };
    let added = slide(&large) - slide(&plain);
    assert!((added - more).abs() < 0.3, "{added} for {more}");

    // Nor does a marker in another font change the lines of the text.
    let other = world(main, "marker { font: \"Source Code Pro\"; }");
    let lines = |w: &World| {
        let master = part(w, Target::Pptx, "ppt/slideMasters/slideMaster1.xml");
        let slide = part(w, Target::Pptx, "ppt/slides/slide1.xml");
        let key = "<a:spcPct val=\"";
        (spaces(&master, key), spaces(&slide, key))
    };
    assert_eq!(lines(&other), lines(&plain));

    let main = "- One\n- Two\n- Three\n";
    let (plain, large) = (world(main, ""), world(main, look));
    let word = |w: &World| {
        let xml = part(w, Target::Docx, "word/styles.xml");
        let most = |key| spaces(&xml, key).into_iter().max().unwrap() as f64 / 20.0;
        (most("w:before=\""), most("w:after=\""))
    };
    let (was, is) = (word(&plain), word(&large));
    assert!(is.0 > was.0 && is.1 > was.1, "{was:?} {is:?}");
    // The first item stands on the page as the others do.
    let first = |w: &World| {
        let xml = part(w, Target::Docx, "word/document.xml");
        let id = xml.split("w:pStyle w:val=\"").nth(1);
        let id = id.map_or("Normal", |id| id.split('"').next().unwrap());
        let styles = part(w, Target::Docx, "word/styles.xml");
        let style = styles
            .split(&format!("w:styleId=\"{id}\""))
            .nth(1)
            .unwrap()
            .to_owned();
        spaces(style.split("</w:style>").next().unwrap(), "w:before=\"")
    };
    assert!(first(&large)[0] as f64 / 20.0 > more / 2.0);
    // Colour alone moves nothing.
    let blue = world(main, "marker { color: #0000fe; }");
    assert_eq!(word(&blue), was);
}

/// What neither file has for a label is named in the export report.
#[test]
fn a_look_no_label_has_is_reported() {
    let w = world("- One\n", "marker { tracking: 1pt; }");
    let entry = [("marker".to_owned(), "list-item".to_owned(), 1)];
    assert_eq!(left_out(&w, Target::Docx), entry);
    let w = world("#slide[\n- One\n]\n", "marker { baseline-shift: 3pt; }");
    assert_eq!(left_out(&w, Target::Pptx), entry);
}

/// Every mode that shows no marker leaves it out, and the element stays
/// one that references link to.
#[test]
fn a_hidden_number_is_left_out_and_its_element_is_not() {
    for mode in ["hidden", "space", "placeholder(\"x\")"] {
        let sheet =
            format!("heading {{ numbering: \"1\"; }}\nheading > marker {{ display: {mode}; }}");
        let w = world("= Forces <f>\n\nSee @f.\n", &sheet);
        assert_eq!(diagnostics(&w), Vec::<String>::new());
        let styled = runs(&w);
        assert_eq!(styled[0].0.text.trim(), "Forces", "{mode}");
        let resolution = folio::resolve(&w, Target::Pdf, None).unwrap().unwrap();
        assert!(
            resolution.labels.iter().all(|label| !label.replaced),
            "{mode}"
        );
    }
}

/// A rule for markers takes no part of another kind away.
#[test]
fn a_missing_image_with_a_marker_keeps_its_placeholder() {
    let box_of = |sheet: &str| {
        let w = world("#image(\"none.png\", alt: \"A\")\n", sheet);
        let pages = folio::pages(&w, Target::Pdf, None).unwrap().unwrap();
        format!("{:?}", pages.pages[0].fragment)
    };
    let sheet = "image { marker: \"•\"; }\nimage > placeholder { background: #00ff00; }\n";
    let ruled = format!("{sheet}list-item > marker {{ color: #0000ff; }}");
    assert_eq!(box_of(sheet), box_of(&ruled));
}

/// On a step that restyles its heading, a number keeps its own look in
/// PowerPoint as in the PDF.
#[test]
fn a_step_keeps_a_numbers_look_in_powerpoint() {
    let main = "#slide[\n= Forces\n\n#pause\n\nMore.\n]\n";
    let sheet = "doc { presentation: deck; }\nheading { numbering: \"1\"; }\n\
                 heading > marker { color: #0000fe; }\nheading:step(2) { color: #fe0000; }\n";
    let compiled = folio::compile(&world(main, sheet), Target::Pptx, None).unwrap();
    let parts = parts(&compiled.output.unwrap());
    let slides: String = (parts.iter())
        .filter(|p| p.0.starts_with("ppt/slides/slide"))
        .map(|p| p.1.as_str())
        .collect();
    let runs: Vec<_> = slides
        .split("<a:r>")
        .filter(|r| r.contains("<a:t>1"))
        .collect();
    assert!(!runs.is_empty(), "{slides}");
    assert!(runs.iter().all(|r| r.contains("0000FE")), "{runs:#?}");
    assert!(slides.contains("FE0000"));
}

/// A figure's number is a field in Word, in the look of the word before it.
#[test]
fn a_captions_field_takes_the_look_of_its_marker() {
    let sheet = "figure { numbering: \"1\"; }\nfigure marker { color: #0000fe; }";
    let w = world("#figure[Body][The set-up]\n", sheet);
    let document = part(&w, Target::Docx, "word/document.xml");
    let number = document.split(">1</w:t>").next().unwrap();
    let run = &number[number.rfind("<w:r>").unwrap()..];
    assert!(run.contains("0000FE"), "{document}");
    assert_eq!(left_out(&w, Target::Docx), []);
}

/// The XML parts of an Office file, by name.
fn parts(bytes: &[u8]) -> Vec<(String, String)> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut out = Vec::new();
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).unwrap();
        let mut text = String::new();
        if file.read_to_string(&mut text).is_ok() {
            out.push((file.name().unwrap().into_owned(), text));
        }
    }
    out
}
