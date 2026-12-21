//! The colour of a block's borders (SPEC §7.2, D-1641-3): `border-color`
//! paints the borders there are, `none` keeping their room without a line,
//! in PDF and in Word.

use std::io::{Cursor, Read};

use folio::{BuildKey, DirectReason, Fragment, FragmentItem, ReportItem, Target, World};
use folio_component::{Color, Paint};

fn world(style: &str) -> World {
    world_with(style, "")
}

/// [`world`] with arguments in the panel's call.
fn world_with(style: &str, args: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            &format!("$blue: #0000ff;\npanel {{ {style} }}\nrender panel {{ body: box(slot()); }}"),
        )
        .unwrap();
    world
        .set_source(
            "main.fol",
            &format!(
                "#element panel() {{\n  kind: block\n  body: blocks\n}}\n\n\
                 #panel{args}[A framed line.]\n\nThe next one.\n"
            ),
        )
        .unwrap();
    world
}

/// The colours of the lines on the first page, and where each text run
/// stands, from the top.
fn page(style: &str) -> (Vec<Color>, Vec<f64>) {
    fn walk(fragment: &Fragment, y: f64, out: &mut (Vec<Color>, Vec<f64>)) {
        for (at, item) in fragment.items.iter() {
            let y = y + at.y.to_pt();
            match item {
                FragmentItem::Group(inner) => walk(inner, y, out),
                FragmentItem::Text(_) => out.1.push(y),
                FragmentItem::Shape { shape, .. } => {
                    if let Some(stroke) = &shape.stroke
                        && let Paint::Solid(color) = stroke.paint
                    {
                        out.0.push(color);
                    } else if let Some(Paint::Solid(color)) = shape.fill {
                        out.0.push(color);
                    }
                }
                _ => {}
            }
        }
    }
    let pages = folio::pages(&world(style), Target::Pdf, None)
        .unwrap()
        .unwrap();
    let mut out = (Vec::new(), Vec::new());
    walk(&pages.pages[0].fragment, 0.0, &mut out);
    out
}

/// The body and the styles of the Word document.
fn word(style: &str) -> String {
    word_of(&world(style), &["word/document.xml", "word/styles.xml"])
}

/// Parts of the Word document.
fn word_of(world: &World, parts: &[&str]) -> String {
    let compiled = folio::compile(world, Target::Docx, None).unwrap();
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut out = String::new();
    for name in parts {
        archive
            .by_name(name)
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
    }
    out
}

#[test]
fn it_paints_the_borders_there_are_and_moves_nothing() {
    let (red, texts) = page("border: 3pt solid #ff0000;");
    assert!(!red.is_empty());
    assert!(red.iter().all(|c| (c.r, c.g) == (255, 0)), "{red:?}");

    let (blue, same) = page("border: 3pt solid #ff0000; border-color: #0000ff;");
    assert_eq!(blue.len(), red.len());
    assert!(blue.iter().all(|c| (c.r, c.b) == (0, 255)), "{blue:?}");
    assert_eq!(same, texts);

    // No line, with its room kept.
    let (none, same) = page("border: 3pt solid #ff0000; border-color: none;");
    assert_eq!(none, []);
    assert_eq!(same, texts);

    // It makes no border.
    assert_eq!(page("border-color: #0000ff;").0, []);
}

#[test]
fn a_border_without_a_line_is_none_in_word() {
    let blue = word("border: 3pt solid #ff0000; border-color: #0000ff;");
    assert!(blue.contains("w:color=\"0000FF\""), "{blue}");
    assert!(!blue.contains("w:color=\"FF0000\""), "{blue}");
    assert!(!word("border: 3pt solid #ff0000; border-color: none;").contains("<w:pBdr>"));
}

#[test]
fn a_colour_one_block_is_given_is_its_paragraph_s_own_in_word() {
    let world = world_with(
        "border: 3pt solid #ff0000; export-name: \"Panel\";",
        "[An ordinary one.]\n\n#panel(override: (border-color: tok.blue))",
    );
    // No style of its own.
    assert!(!word_of(&world, &["word/styles.xml"]).contains("Panel2"));
    let key = BuildKey {
        variant: None,
        version: None,
        target: Target::Docx,
    };
    let reports = folio::export_report(&world, [key]).unwrap();
    let direct = reports[0].items.iter().any(|item| {
        matches!(&item.item, ReportItem::Direct { property, reason, .. }
            if property == "border" && *reason == DirectReason::ContentOverride)
    });
    assert!(direct, "{:?}", reports[0].items);
}

#[test]
fn an_inline_box_without_a_line_has_none_in_word() {
    let world = |color: &str| {
        let mut world = world(&format!(
            "color: #000000; }}\nstrong {{ background: #eeeeee; border: 1pt solid #ff0000; {color}"
        ));
        world.set_source("main.fol", "A *tag* here.\n").unwrap();
        word_of(&world, &["word/document.xml"])
    };
    assert!(world("").contains("<w:bdr "));
    let none = world("border-color: none;");
    assert!(!none.contains("<w:bdr "), "{none}");
}
