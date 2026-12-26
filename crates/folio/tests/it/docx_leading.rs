//! Line spacing in Word (SPEC §11.2, #1241): every paragraph style, and
//! the document's defaults, give lines at least as high as Folio's layout
//! sets them (`w:lineRule="atLeast"`), the ascent and descent of the face
//! the text is set in at its size plus `leading`, so that Word's pages
//! hold as many lines as Folio's and a formula or picture taller than the
//! text makes its line taller instead of being clipped.

use std::io::{Cursor, Read};

use folio::{Name, Target, World};

fn world(styles: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.notes]\ntargets = [\"pdf\", \"docx\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "styles/main.fsty",
            &format!(
                "doc {{ font: \"Source Serif 4\"; font-size: 10pt; }}\n\
                 paragraph {{ space-before: 0pt; space-after: 0pt; }}\n{styles}"
            ),
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn notes() -> Name {
    Name::new("notes").unwrap()
}

/// The document's and the styles' XML.
fn compile(world: &World) -> (String, String) {
    let compiled = folio::compile(world, Target::Docx, Some(&notes())).unwrap();
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut read = |name: &str| {
        let mut file = archive.by_name(name).unwrap();
        let mut data = String::new();
        file.read_to_string(&mut data).unwrap();
        data
    };
    (read("word/document.xml"), read("word/styles.xml"))
}

/// The baselines of the glyph runs of a page, from the top.
fn baselines(fragment: &folio::Fragment, y: f64, out: &mut Vec<f64>) {
    for (pos, item) in &fragment.items {
        let y = y + pos.y.to_pt();
        match item {
            folio::FragmentItem::Group(group) => baselines(group, y, out),
            folio::FragmentItem::Text(_) => out.push(y),
            _ => {}
        }
    }
}

/// The distances between the distinct baselines of the first page of
/// Folio's PDF layout, in twentieths of a point.
fn pitches(world: &World) -> Vec<u32> {
    let pages = folio::pages(world, Target::Pdf, Some(&notes()))
        .unwrap()
        .unwrap();
    let mut out = Vec::new();
    baselines(&pages.pages[0].fragment, 0.0, &mut out);
    out.sort_by(f64::total_cmp);
    out.dedup_by(|a, b| (*a - *b).abs() < 0.01);
    out.windows(2)
        .map(|w| ((w[1] - w[0]) * 20.0).round() as u32)
        .collect()
}

/// The `w:spacing` of an XML fragment's first paragraph properties.
fn spacing(xml: &str) -> Option<&str> {
    let start = xml.find("<w:spacing ")?;
    let end = start + xml[start..].find("/>")?;
    Some(&xml[start..end])
}

/// The `w:line` of a `w:spacing` that is `atLeast`.
fn at_least(spacing: &str) -> u32 {
    assert!(spacing.contains(r#"w:lineRule="atLeast""#), "{spacing}");
    let (_, rest) = spacing.split_once(r#"w:line=""#).expect("a line");
    rest.split_once('"').unwrap().0.parse().unwrap()
}

/// The `w:style` element of a style id in `styles.xml`.
fn style<'a>(styles: &'a str, id: &str) -> &'a str {
    let start = styles
        .find(&format!(r#"w:styleId="{id}""#))
        .unwrap_or_else(|| panic!("no style {id}: {styles}"));
    let end = start + styles[start..].find("</w:style>").expect("a closed style");
    &styles[start..end]
}

const TEXT: &str = "A paragraph long enough to break across several lines in Folio's \
                    layout, so that the distance between its baselines is the line \
                    height that Word must give its lines too, whatever it breaks.\n\n\
                    It goes on for a while longer, past the end of its second line, \
                    to be sure of a third.\n\n\
                    A second paragraph, one leading below the first.\n";

#[test]
fn the_defaults_give_folio_s_line_height() {
    let world = world("", TEXT);
    let (_, styles) = compile(&world);
    let defaults = styles
        .split_once("<w:pPrDefault>")
        .and_then(|(_, rest)| rest.split_once("</w:pPrDefault>"))
        .unwrap()
        .0;
    let line = at_least(spacing(defaults).expect("the defaults' spacing"));
    // Between the lines of a paragraph and between two paragraphs
    // without space, Folio's lines are as far apart as Word's.
    let pitches = pitches(&world);
    assert!(pitches.len() >= 3, "{pitches:?}");
    for pitch in pitches {
        assert!(pitch.abs_diff(line) <= 1, "{pitch} vs {line}");
    }
    // Source Serif 4 at 10pt reaches 13.7pt, plus 0.65em: 20.2pt, where
    // Word's single spacing would be 13.5pt.
    assert_eq!(line, 404);
}

#[test]
fn a_style_of_other_text_gives_its_own_line_height() {
    let world = world(
        ".big { font-size: 20pt; }\n.tight { leading: 1pt; export-name: \"Tight\"; }",
        &format!("#section(class: \"big\")[Big text.]\n\n#section(class: \"tight\")[{TEXT}]"),
    );
    let (document, styles) = compile(&world);
    // Source Serif 4 at 20pt: 27.4pt plus the 6.5pt of leading that
    // `doc` computes and the text inherits, in the style of its paragraph.
    let big = document
        .split("<w:p>")
        .find(|p| p.contains("Big text"))
        .unwrap_or_else(|| panic!("{document}"));
    let style_id = big
        .split_once(r#"<w:pStyle w:val=""#)
        .and_then(|(_, r)| r.split_once('"'))
        .map_or("Normal", |(id, _)| id);
    assert_eq!(
        at_least(spacing(style(&styles, style_id)).expect("its spacing")),
        678
    );
    // 13.7pt plus 1pt.
    assert_eq!(
        at_least(spacing(style(&styles, "Tight")).expect("its spacing")),
        294
    );
}

#[test]
fn a_content_override_of_leading_is_direct() {
    let world = world(
        "",
        "Plain text.\n\nMore plain text.\n\n#styled(leading: 2pt)[\n\nOverridden text.\n\n]\n",
    );
    let (document, _) = compile(&world);
    let overridden = document
        .split("<w:p>")
        .find(|p| p.contains("Overridden text"))
        .unwrap();
    // 13.7pt plus 2pt, on the paragraph, which keeps Normal's style.
    assert_eq!(
        at_least(spacing(overridden).unwrap_or_else(|| panic!("{overridden}"))),
        314
    );
    assert!(!overridden.contains("<w:pStyle"), "{overridden}");
}

#[test]
fn a_formula_taller_than_the_text_is_not_clipped() {
    let world = world("", "A fraction $1/2$ in the line.\n");
    let (document, _) = compile(&world);
    // The formula's line is Word's to make taller: nothing says the
    // paragraph's lines are exactly the text's height.
    assert!(!document.contains(r#"w:lineRule="exact""#), "{document}");
}
