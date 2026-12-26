//! PPTX builds on a template (SPEC §11.3, `pptx-template`): a slide
//! master that names a `.potx` file has its slides written on that file's
//! master, theme, slide size and layouts, matched by name, and what the
//! template replaces is warned of (D-903-1 to D-903-4).

use std::io::{Cursor, Read, Write};

use folio::{Name, Severity, Target, World};
use folio_ooxml::ZipOptions;
use folio_ooxml::deck::{Deck, DeckSlide, Frame, Layout, LayoutPlaceholder, PlaceholderKind};

/// A 4:3 template with a "Title Slide" and a "Title and Content" layout,
/// as PowerPoint names them.
fn template() -> Vec<u8> {
    let frame = |y, height| Frame {
        x: 457_200,
        y,
        width: 8_229_600,
        height,
    };
    let title = |y| LayoutPlaceholder {
        align: None,
        anchor: None,
        kind: PlaceholderKind::Title,
        frame: frame(y, 1_143_000),
    };
    Deck {
        size: (9_144_000, 6_858_000),
        layouts: vec![
            Layout {
                name: "Title Slide".into(),
                placeholders: vec![title(2_130_000)],
            },
            Layout {
                name: "Title and Content".into(),
                placeholders: vec![
                    title(274_638),
                    LayoutPlaceholder {
                        align: None,
                        anchor: None,
                        kind: PlaceholderKind::Body,
                        frame: frame(1_600_200, 4_525_963),
                    },
                ],
            },
        ],
        slides: vec![DeckSlide::new(0)],
        ..Deck::default()
    }
    .write(&ZipOptions::default())
    .unwrap()
    .bytes
}

/// The template with a part added, or in place of its own of that name.
fn with_part(file: &[u8], part: &str, bytes: &[u8]) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(Cursor::new(file)).unwrap();
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).unwrap();
        let name = entry.name().unwrap().into_owned();
        if name == part {
            continue;
        }
        let mut data = Vec::new();
        entry.read_to_end(&mut data).unwrap();
        out.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        out.write_all(&data).unwrap();
    }
    out.start_file(part, zip::write::SimpleFileOptions::default())
        .unwrap();
    out.write_all(bytes).unwrap();
    out.finish().unwrap().into_inner()
}

const STYLES: &str = r#"
slide-master "School" {
  slide-size: 16:9;
  pptx-template: "../templates/school.potx";
  background: #f4f1ea;
  title { font-size: 40pt; }
}
slide-layout "Title and Content" { title: area(5%, 5%, 90%, 15%); body: area(5%, 22%, 90%, 70%); }
slide-layout "Two Content" { title: area(5%, 5%, 90%, 15%); body: area(5%, 22%, 45%, 70%); }
heading[level=2] { slide-role: title; }
heading[level=2].two { slide-layout: "Two Content"; }
"#;

const TEXT: &str = "#slide[\n== Waves\n\nDisplacements add.\n]\n\n\
                    #slide[\n#heading(level: 2, class: \"two\")[Beats]\n\nTwo frequencies.\n]\n";

fn world(template: Option<Vec<u8>>) -> World {
    let manifest = "[components]\nunits = {}\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.slides]\ntargets = [\"pptx\", \"pdf\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world.set_source("styles/main.fsty", STYLES).unwrap();
    world.set_source("main.fol", TEXT).unwrap();
    if let Some(bytes) = template {
        world.set_file("templates/school.potx", bytes).unwrap();
    }
    world
}

type Parts = Vec<(String, String)>;

/// The compiled file's parts, and the build's diagnostics with their
/// severity and code.
fn compile(world: &World) -> (Parts, Vec<(Severity, String, Option<String>)>) {
    let variant = Name::new("slides").unwrap();
    let compiled = folio::compile(world, Target::Pptx, Some(&variant)).unwrap();
    let diagnostics = compiled
        .diagnostics
        .iter()
        .map(|d| {
            (
                d.severity,
                d.message.to_string(),
                d.code.as_ref().map(|c| c.to_string()),
            )
        })
        .collect();
    let mut parts = Vec::new();
    if let Some(bytes) = compiled.output {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
        for i in 0..archive.len() {
            let mut file = archive.by_index(i).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            parts.push((name, String::from_utf8_lossy(&data).into_owned()));
        }
    }
    (parts, diagnostics)
}

fn part<'a>(parts: &'a Parts, name: &str) -> &'a str {
    &parts
        .iter()
        .find(|(n, _)| n == name)
        .unwrap_or_else(|| panic!("no part {name}"))
        .1
}

#[test]
fn slides_are_written_on_the_templates_master_and_layouts() {
    let (parts, diagnostics) = compile(&world(Some(template())));
    let errors: Vec<_> = diagnostics
        .iter()
        .filter(|(s, ..)| *s == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{diagnostics:?}");
    let code = |code: &str| {
        diagnostics
            .iter()
            .filter(|(_, _, c)| c.as_deref() == Some(code))
            .map(|(_, m, _)| m.as_str())
            .collect::<Vec<_>>()
    };
    // What the template replaces: the master's title style, its
    // background, and its slide size.
    let ignored = code("pptx-template-ignored");
    assert_eq!(ignored.len(), 3, "{diagnostics:?}");
    assert!(ignored.iter().any(|m| m.contains("`title` placeholder")));
    assert!(ignored.iter().any(|m| m.contains("template's size")));
    // A layout the template lacks takes its "Title and Content".
    let layout = code("pptx-template-layout");
    assert_eq!(
        layout,
        [
            "the template has no layout `Two Content`, so its slides take the layout `Title and Content`"
        ]
    );
    // The template's size, master and layouts.
    let presentation = part(&parts, "ppt/presentation.xml");
    assert!(
        presentation.contains(r#"cx="9144000" cy="6858000""#),
        "{presentation}"
    );
    assert!(part(&parts, "ppt/slideLayouts/slideLayout1.xml").contains(r#"name="Title Slide""#));
    assert!(
        !parts
            .iter()
            .any(|(n, _)| n == "ppt/slideLayouts/slideLayout3.xml")
    );
    let rels = |n| part(&parts, &format!("ppt/slides/_rels/slide{n}.xml.rels")).to_owned();
    assert!(rels(1).contains("slideLayout2.xml"), "{}", rels(1));
    assert!(rels(2).contains("slideLayout2.xml"), "{}", rels(2));
    // The master is the template's: no background or title style of the
    // stylesheet's, and the slides' text carries no size of its own.
    let master = part(&parts, "ppt/slideMasters/slideMaster1.xml");
    assert!(!master.contains("F4F1EA"), "{master}");
    assert!(!master.contains(r#"sz="4000""#), "{master}");
    let slide = part(&parts, "ppt/slides/slide1.xml");
    assert!(slide.contains("Waves") && slide.contains("Displacements add."));
    assert!(!slide.contains(r#"sz=""#), "{slide}");
}

#[test]
fn a_missing_template_is_an_error_and_the_slides_keep_folios_master() {
    let (parts, diagnostics) = compile(&world(None));
    assert!(
        diagnostics.iter().any(|(s, m, c)| *s == Severity::Error
            && c.as_deref() == Some("pptx-template")
            && m.contains("`templates/school.potx` does not exist")),
        "{diagnostics:?}"
    );
    assert!(
        parts.is_empty() || {
            let master = part(&parts, "ppt/slideMasters/slideMaster1.xml");
            master.contains("F4F1EA")
        }
    );
}

#[test]
fn a_templates_macros_are_left_out_with_a_warning() {
    let (parts, diagnostics) = compile(&world(Some(with_part(
        &template(),
        "ppt/vbaProject.bin",
        b"macros",
    ))));
    assert!(
        diagnostics.iter().any(|(s, m, c)| *s == Severity::Warning
            && c.as_deref() == Some("pptx-template")
            && m.contains("macros")),
        "{diagnostics:?}"
    );
    assert!(!parts.iter().any(|(n, _)| n.contains("vbaProject")));
}

#[test]
fn a_template_that_reaches_outside_the_deck_is_an_error() {
    let rels = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="http://tracker.example/x.png" TargetMode="External"/></Relationships>"#;
    let name = "ppt/theme/_rels/theme1.xml.rels";
    let file = with_part(&template(), name, rels.as_bytes());
    let (parts, diagnostics) = compile(&world(Some(file)));
    assert!(
        diagnostics.iter().any(|(s, m, c)| *s == Severity::Error
            && c.as_deref() == Some("pptx-template")
            && m.contains("`ppt/theme/theme1.xml` reaches outside the document")
            && m.contains("`http://tracker.example/x.png`")),
        "{diagnostics:?}"
    );
    assert!(!parts.iter().any(|(_, xml)| xml.contains("tracker.example")));
}

#[test]
fn a_template_outside_the_project_is_an_error() {
    let mut world = world(Some(template()));
    world
        .set_source(
            "styles/main.fsty",
            &STYLES.replace("../templates/school.potx", "../../school.potx"),
        )
        .unwrap();
    let (_, diagnostics) = compile(&world);
    assert!(
        diagnostics
            .iter()
            .any(|(s, m, _)| *s == Severity::Error && m.contains("is not a file of the project")),
        "{diagnostics:?}"
    );
}

/// `file` with the body placeholder of `part` anchored in the middle.
fn anchored(file: &[u8], part: &str) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(Cursor::new(file)).unwrap();
    let mut xml = String::new();
    let mut entry = archive.by_name(part).unwrap();
    entry.read_to_string(&mut xml).unwrap();
    let body = xml.find("type=\"body\"").or_else(|| xml.find("idx=\"1\""));
    let body = body.expect("a body placeholder");
    let at = body + xml[body..].find("<a:bodyPr").expect("its settings");
    let end = at + xml[at..].find('>').unwrap();
    let mut settings = xml[at..end].trim_end_matches('/').to_owned();
    if let Some(from) = settings.find(" anchor=\"") {
        let to = from + 9 + settings[from + 9..].find('"').unwrap();
        settings.replace_range(from..=to, "");
    }
    let empty = if xml[at..end].ends_with('/') { "/" } else { "" };
    let xml = format!(
        "{}{settings} anchor=\"ctr\"{empty}{}",
        &xml[..at],
        &xml[end..]
    );
    with_part(file, part, xml.as_bytes())
}

#[test]
fn a_text_box_in_columns_stays_where_the_template_sets_its_text() {
    // The box is shorter than the template's (D-1902-1); a template that
    // centres its body text keeps it in the middle.
    let place = |template: Vec<u8>| {
        let mut world = world(Some(template));
        let sheet = format!("{STYLES}\ncols {{ columns: 2; column-gap: 10mm; }}\n");
        world.set_source("styles/main.fsty", &sheet).unwrap();
        let text = "#element cols() { kind: block }\n\n#slide[\n== Waves\n\n#cols[\nOne\n\nTwo\n\nThree\n\nFour\n]\n]\n";
        world.set_source("main.fol", text).unwrap();
        let (parts, messages) = compile(&world);
        let errors = messages.iter().filter(|(s, ..)| *s == Severity::Error);
        assert_eq!(errors.collect::<Vec<_>>(), Vec::<&_>::new());
        let slide = &parts
            .iter()
            .find(|(name, _)| name == "ppt/slides/slide1.xml")
            .unwrap()
            .1;
        let shape = slide
            .split("<p:sp>")
            .find(|s| s.contains("numCol="))
            .unwrap_or_else(|| panic!("{slide}"));
        assert!(shape.contains("<a:spAutoFit/>"), "{shape}");
        let number = |element: &str, name: &str| -> i64 {
            let from = shape.find(element).expect(element);
            let rest = shape[from..].split_once(&format!(" {name}=\"")).unwrap().1;
            rest.split('"').next().unwrap().parse().unwrap()
        };
        (number("<a:off ", "y"), number("<a:ext ", "cy"))
    };
    let top = place(template());
    for part in [
        "ppt/slideMasters/slideMaster1.xml",
        "ppt/slideLayouts/slideLayout2.xml",
    ] {
        let middle = place(anchored(&template(), part));
        assert_eq!(top.1, middle.1);
        assert!(middle.0 > top.0 + 1_000_000, "{part}: {top:?} {middle:?}");
    }
}

#[test]
fn a_pdf_build_is_not_changed_by_the_template() {
    let variant = Name::new("slides").unwrap();
    let pdf = |world: &World| folio::compile(world, Target::Pdf, Some(&variant)).unwrap();
    let on = pdf(&world(Some(template())));
    assert!(
        !on.diagnostics
            .iter()
            .any(|d| d.message.contains("template") || d.code.as_deref() == Some("pptx-template")),
        "{:?}",
        on.diagnostics
    );
    // The same pages as without the declaration.
    let mut plain = world(None);
    plain
        .set_source(
            "styles/main.fsty",
            &STYLES.replace("  pptx-template: \"../templates/school.potx\";\n", ""),
        )
        .unwrap();
    assert_eq!(on.output, pdf(&plain).output);
}

#[test]
fn a_wrong_slide_size_is_not_also_said_to_be_replaced() {
    let mut world = world(Some(template()));
    world
        .set_source(
            "styles/main.fsty",
            &STYLES.replace("slide-size: 16:9;", "slide-size: 0pt 0pt;"),
        )
        .unwrap();
    let (_, diagnostics) = compile(&world);
    assert!(
        diagnostics
            .iter()
            .any(|(s, m, _)| *s == Severity::Error && m.contains("slide-size")),
        "{diagnostics:?}"
    );
    assert!(
        !diagnostics
            .iter()
            .any(|(_, m, _)| m.contains("template's size")),
        "{diagnostics:?}"
    );
}

/// On a template, text takes the template's fonts, which Folio does not
/// know, so a quantity's narrow spaces are ordinary no-break spaces, on
/// the slide and in its notes (#975).
#[test]
fn quantities_on_a_template_keep_to_spaces_every_font_has() {
    let mut world = world(Some(template()));
    world
        .set_source(
            "styles/main.fsty",
            &format!(
                "{STYLES}doc {{ font: \"Source Sans 3\"; }}\nsidenote {{ slide-role: notes; }}\n"
            ),
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#slide[\n== Falling\n\nIt falls at #qty(9.81, \"m s^-2\").#sidenote[Quote #qty(2, \"m\").]\n]\n",
        )
        .unwrap();
    let (parts, diagnostics) = compile(&world);
    assert!(
        diagnostics.iter().all(|(s, ..)| *s != Severity::Error),
        "{diagnostics:?}"
    );
    let slide = part(&parts, "ppt/slides/slide1.xml");
    assert!(slide.contains("9.81\u{a0}m\u{a0}s</a:t>"), "{slide}");
    assert!(!slide.contains('\u{202f}'), "{slide}");
    let notes = part(&parts, "ppt/notesSlides/notesSlide1.xml");
    assert!(notes.contains("Quote 2\u{a0}m."), "{notes}");
}

/// A slide master's backdrop (SPEC §7.1) is left out of a deck on a template,
/// whose master is written as it is, and is in the export report.
#[test]
fn a_backdrop_is_left_out_on_a_template() {
    let mut world = world(Some(template()));
    world
        .set_source(
            "styles/main.fsty",
            &STYLES.replace(
                "  pptx-template:",
                "  backdrop: shape(rect((0%, 0%), (100%, 5mm)));\n  pptx-template:",
            ),
        )
        .unwrap();
    let (parts, diagnostics) = compile(&world);
    let warned = |d: &&(Severity, String, Option<String>)| d.1.contains("backdrop");
    assert_eq!(diagnostics.iter().find(warned), None);
    assert!(!parts.iter().any(|(_, xml)| xml.contains("Folio: backdrop")));
    let key = folio::BuildKey {
        variant: Name::new("slides"),
        version: None,
        target: Target::Pptx,
    };
    let report = &folio::export_report(&world, [key]).unwrap()[0];
    assert!(report.items.iter().any(|item| matches!(
        &item.item,
        folio::ReportItem::Unsupported { property, element, .. }
            if property == "backdrop" && element == "slide-master"
    )));
}

#[test]
fn a_title_on_a_template_ends_above_what_layout_sets_below_it() {
    // The template sets its titles in their placeholder its own way, so the
    // placeholder stays where the template has it (D-1969-1), its foot raised
    // where layout starts the table above it.
    let mut world = world(Some(template()));
    let text = "#slide[\n== Waves\n\n#grid[\n#cell[One]\n#cell[Two]\n]\n]\n\n#slide[\n== Beats\n\nText.\n]\n";
    world.set_source("main.fol", text).unwrap();
    let (parts, _) = compile(&world);
    let title = |n: usize| {
        let slide = part(&parts, &format!("ppt/slides/slide{n}.xml"));
        let title = slide.split("<p:sp>").find(|s| s.contains("type=\"title\""));
        title.unwrap().split("</p:sp>").next().unwrap().to_owned()
    };
    let (above, alone) = (title(1), title(2));
    assert!(alone.contains("<p:spPr/>"), "{alone}");
    let number = |tag: &str| -> i64 {
        let rest = above.split(tag).nth(1).unwrap_or_else(|| panic!("{above}"));
        rest.split('"').next().unwrap().parse().unwrap()
    };
    assert_eq!(number(" y=\""), 274_638);
    assert!(number(" cy=\"") < 1_143_000, "{above}");
}

/// A template spaces its lines itself, which the export report says of text
/// with a `line-height` (#2052).
#[test]
fn a_line_height_on_a_template_is_reported() {
    let reported = |styles: &str| {
        let mut world = world(Some(template()));
        let styles = format!("{styles}\ndoc {{ line-height: 1.5; }}\n");
        world.set_source("styles/main.fsty", &styles).unwrap();
        let build = folio::BuildKey {
            target: Target::Pptx,
            variant: Some(Name::new("slides").unwrap()),
            version: None,
        };
        let reports = folio::export_report(&world, [build]).unwrap();
        format!("{:?}", reports[0].items).contains("line-height")
    };
    assert!(reported(STYLES));
    let own = STYLES.replace("  pptx-template: \"../templates/school.potx\";\n", "");
    assert!(!reported(&own));
}

#[test]
fn text_below_a_tall_shape_stands_below_it_on_a_template() {
    // The template's body ends 482pt down, Folio's 497pt (#2082).
    for height in [320, 328, 334, 340, 345, 350, 355, 360] {
        let mut world = world(Some(template()));
        let sheet = format!(
            "{STYLES}\nrender card {{ header: \"Card\"; body: slot(); }}\n\
             card {{ background: #cfe3f5; min-height: {height}pt; }}\n\
             doc {{ font-size: 11pt; }}\n"
        );
        world.set_source("styles/main.fsty", &sheet).unwrap();
        let text = "#element card() {\n  kind: block\n  body: blocks\n}\n\n\
                    #slide[\n== Waves\n\n#card[Inside]\n\nBelow\n]\n";
        world.set_source("main.fol", text).unwrap();
        let (parts, _) = compile(&world);
        let slide = part(&parts, "ppt/slides/slide1.xml");
        let stretch = |xml: &str| {
            let xml = xml.split("<a:xfrm>").nth(1).expect("a frame of its own");
            let number = |tag: &str| -> i64 {
                let rest = xml.split(tag).nth(1).unwrap();
                rest.split('"').next().unwrap().parse().unwrap()
            };
            (number(" y=\""), number(" cy=\""))
        };
        let (top, tall) = stretch(slide.split("<p:grpSp>").nth(1).expect("the card"));
        let below = slide.split("<p:sp>").find(|s| s.contains("Below")).unwrap();
        let (own, _) = stretch(below);
        assert!(own + 45_720 >= top + tall, "{height}: {own} {top} {tall}");
        assert!(!below.contains("fontScale"), "{height}: {below}");
    }
}
