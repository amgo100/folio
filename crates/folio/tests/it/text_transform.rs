//! `text-transform` (SPEC §5.2, D-1339-1): letters set in capitals or small
//! letters while the text stays as written: in a PDF's text, in Word's runs
//! with `w:caps`, and in PowerPoint's with `cap="all"`.

use std::io::{Cursor, Read};

use folio::{Name, Target, World};

fn world(styles: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.notes]\ntargets = [\"pdf\", \"docx\", \"pptx\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            &format!("doc {{ font: \"Source Serif 4\"; font-size: 11pt; }}\n{styles}"),
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn notes() -> Name {
    Name::new("notes").unwrap()
}

/// The compiled file of a target, and its diagnostics' messages.
fn compile(world: &World, target: Target) -> (Vec<u8>, Vec<String>) {
    let compiled = folio::compile(world, target, Some(&notes())).unwrap();
    let messages = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    (compiled.output.expect("a file").to_vec(), messages)
}

/// The text of a part of an Office file.
fn part(bytes: &[u8], name: &str) -> String {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut file = archive.by_name(name).unwrap();
    let mut data = String::new();
    file.read_to_string(&mut data).unwrap();
    data
}

/// How wide the text of the build's first page is: the advance of its
/// glyph runs.
fn text_width(world: &World) -> f64 {
    let pages = folio::pages(world, Target::Pdf, Some(&notes()))
        .unwrap()
        .unwrap();
    let mut width = 0.0f64;
    fn walk(fragment: &folio::Fragment, width: &mut f64) {
        for (_, item) in &fragment.items {
            match item {
                folio::FragmentItem::Text(run) => *width += run.width().to_pt(),
                folio::FragmentItem::Group(group) => walk(group, width),
                _ => {}
            }
        }
    }
    walk(&pages.pages[0].fragment, &mut width);
    width
}

const LABEL: &str = "#strong[Misconception] heavier objects fall faster.\n";

#[test]
fn capitals_are_set_but_the_text_stays_as_written() {
    let plain = world("", LABEL);
    let upper = world("strong { text-transform: uppercase; }\n", LABEL);
    // The capitals are wider than the small letters they show.
    assert!(text_width(&upper) > text_width(&plain) + 10.0);
    let (pdf, messages) = compile(&upper, Target::Pdf);
    assert!(messages.is_empty(), "{messages:?}");
    let text = folio_pdf::extract_text(&pdf).unwrap().pages.join(" ");
    assert!(text.contains("Misconception"), "{text}");
    assert!(!text.contains("MISCONCEPTION"), "{text}");
    // Small letters too.
    let lower = world(
        "strong { text-transform: lowercase; }\n",
        "#strong[MISCONCEPTION] heavier objects fall faster.\n",
    );
    let shouted = world("", "#strong[MISCONCEPTION] heavier objects fall faster.\n");
    assert!(text_width(&lower) + 10.0 < text_width(&shouted));
}

#[test]
fn word_and_powerpoint_show_capitals_themselves() {
    let upper = world("strong { text-transform: uppercase; }\n", LABEL);
    let (docx, messages) = compile(&upper, Target::Docx);
    assert!(messages.is_empty(), "{messages:?}");
    let document = part(&docx, "word/document.xml");
    let styles = part(&docx, "word/styles.xml");
    assert!(
        document.contains("<w:caps/>") || styles.contains("<w:caps/>"),
        "{document}\n{styles}"
    );
    assert!(document.contains(">Misconception<"), "{document}");
    let (pptx, _) = compile(&upper, Target::Pptx);
    let slide = part(&pptx, "ppt/slides/slide1.xml");
    assert!(slide.contains(r#"cap="all""#), "{slide}");
    assert!(slide.contains(">Misconception<"), "{slide}");
    // Neither has small letters of its own: they are written so.
    let lower = world(
        "strong { text-transform: lowercase; }\n",
        "#strong[MISCONCEPTION] heavier objects fall faster.\n",
    );
    let (docx, _) = compile(&lower, Target::Docx);
    let document = part(&docx, "word/document.xml");
    assert!(document.contains(">misconception<"), "{document}");
}

/// Text in `lowercase` is written changed, which the export report says
/// of each Office file (D-1339-1).
#[test]
fn lowercase_written_changed_is_reported() {
    let lower = world(
        "strong { text-transform: lowercase; }\n",
        "#strong[MISCONCEPTION] heavier objects fall faster.\n",
    );
    for target in [Target::Docx, Target::Pptx] {
        let key = folio::BuildKey {
            variant: Some(notes()),
            version: None,
            target,
        };
        let reports = folio::export_report(&lower, [key]).unwrap();
        assert!(
            reports[0].items.iter().any(|item| matches!(
                &item.item,
                folio::ReportItem::Direct { property, element, reason, .. }
                    if property == "text-transform"
                        && element == "strong"
                        && *reason == folio::DirectReason::FixedText
            )),
            "{target:?}: {:#?}",
            reports[0].items
        );
    }
    let (pptx, _) = compile(&lower, Target::Pptx);
    let slide = part(&pptx, "ppt/slides/slide1.xml");
    assert!(slide.contains(">misconception<"), "{slide}");
}

/// A capital the face lacks is an error, as a written letter it lacks is:
/// the face is chosen by the written letters (D-1339-1).
#[test]
fn a_capital_the_face_lacks_is_reported() {
    let data = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../folio-fonts/bundled/SourceSerif4-Regular.otf"
    ))
    .unwrap();
    let font = folio_fonts::Font::new(folio_fonts::FontData::from(data), 0).unwrap();
    // A small letter the face has whose one capital it lacks.
    let letter = (0x00E0..0x2C00u32)
        .filter_map(char::from_u32)
        .find(|&c| {
            let mut upper = c.to_uppercase();
            let (Some(u), None) = (upper.next(), upper.next()) else {
                return false;
            };
            u != c && font.has_char(c) && !font.has_char(u)
        })
        .expect("a letter whose capital Source Serif 4 lacks");
    let text = format!("Fine {letter}.\n");
    let plain = world("", &text);
    let (_, messages) = compile(&plain, Target::Pdf);
    assert!(messages.is_empty(), "{messages:?}");
    let upper = world("doc { text-transform: uppercase; }\n", &text);
    let (_, messages) = compile(&upper, Target::Pdf);
    assert!(
        messages
            .iter()
            .any(|m| m.contains("no font of the `font` chain has")),
        "{letter}: {messages:?}"
    );
}

/// A formula is set as written in capitalised text, in Word as in the PDF
/// (D-1339-1): Word's All Caps is turned off on its runs.
#[test]
fn formulas_in_capitals_stay_as_written_in_word() {
    // Capitals from the document's defaults, which the formula's runs
    // would take.
    let upper = world(
        "doc { text-transform: uppercase; }\n",
        "Speed $v$ is a scalar.\n",
    );
    let (docx, _) = compile(&upper, Target::Docx);
    let document = part(&docx, "word/document.xml");
    let math = &document[document.find("<m:oMath").expect("a formula")..];
    let math = &math[..math.find("</m:oMath>").unwrap()];
    assert!(math.contains(r#"<w:caps w:val="0"/>"#), "{document}");
}

/// A header in `lowercase` is written changed in Word, and reported.
#[test]
fn a_lowercase_header_is_written_changed() {
    let lower = world(
        "page header { content: \"PHYSICS PAPER 1\"; text-transform: lowercase; }\n",
        "Text.\n",
    );
    let (docx, _) = compile(&lower, Target::Docx);
    let headers: String = (1..=3)
        .filter_map(|n| {
            let mut archive = zip::ZipArchive::new(Cursor::new(docx.clone())).ok()?;
            let mut file = archive.by_name(&format!("word/header{n}.xml")).ok()?;
            let mut data = String::new();
            file.read_to_string(&mut data).ok()?;
            Some(data)
        })
        .collect();
    assert!(headers.contains(">physics paper 1<"), "{headers}");
    let key = folio::BuildKey {
        variant: Some(notes()),
        version: None,
        target: Target::Docx,
    };
    let reports = folio::export_report(&lower, [key]).unwrap();
    assert!(
        reports[0].items.iter().any(|item| matches!(
            &item.item,
            folio::ReportItem::Direct { property, element, reason, .. }
                if property == "text-transform"
                    && element == "page header"
                    && *reason == folio::DirectReason::FixedText
        )),
        "{:#?}",
        reports[0].items
    );
}
