//! A term keeps with its description (SPEC §7.2, D-1219-1): no page or
//! column ends with a term alone, and a term whose item shows no
//! description is kept with nothing.

use std::io::{Cursor, Read};

use folio::{Fragment, FragmentItem, Name, OfficeMode, Severity, Target, World};
use folio_component::{Abs, Point};

/// A5 pages that hold as many one-line paragraphs as terms and
/// descriptions, without spaces between them.
const PAGE: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                    margin-inner: 15mm; margin-outer: 15mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 10pt; }\n\
                    paragraph, terms { leading: 8pt; space-before: 0pt; space-after: 0pt; }\n\
                    terms-item > paragraph { space-before: 0pt; space-after: 0pt; }\n\
                    list, list-item > paragraph { space-before: 0pt; space-after: 0pt; }\n";

/// A project with two variants, `sheet` and `key`, of which a source may show
/// something in one only.
fn world(style: &str, text: &str) -> World {
    let manifest = "[components]\nmulticol = {}\n\n[project]\nentry = \"main.fol\"\n\
                    edition = \"2027\"\ncompiler = \"0.0.0\"\nlang = \"en\"\n\
                    styles = [\"styles/main.fsty\"]\n\n\
                    [variants.sheet]\ntargets = [\"pdf\", \"docx\"]\n\n\
                    [variants.key]\ntargets = [\"pdf\", \"docx\"]\n";
    let mut world = World::new(manifest).unwrap();
    let sheet = format!("{PAGE}{style}");
    world.set_source("styles/main.fsty", &sheet).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// How many lines each page of `variant` has.
fn lines_of(world: &World, variant: &str) -> Vec<usize> {
    let variant = Name::new(variant).unwrap();
    let compiled = folio::compile(world, Target::Pdf, Some(&variant)).unwrap();
    let found = &compiled.diagnostics;
    assert!(
        !found.iter().any(|d| d.severity == Severity::Error),
        "{found:?}"
    );
    let pages = folio::pages(world, Target::Pdf, Some(&variant))
        .unwrap()
        .unwrap();
    pages.pages.iter().map(|p| p.lines.len()).collect()
}

fn lines(n: usize) -> String {
    (0..n).map(|i| format!("Before {i}.\n\n")).collect()
}

/// How many one-line paragraphs a page holds.
fn capacity() -> usize {
    lines_of(&world("", &lines(90)), "sheet")[0]
}

#[test]
fn a_term_starts_the_next_page_with_its_description() {
    let page = capacity();
    for description in ["matter.", "\n  - matter;\n  - more."] {
        let text = format!("{}/ Mass: {description}\n", lines(page - 1));
        let found = lines_of(&world("", &text), "sheet");
        assert_eq!(found[0], page - 1, "{description:?}");
        // A project's sheet may let them part.
        let parted = "terms-item > term { keep-with-next: false; }\n";
        assert_eq!(lines_of(&world(parted, &text), "sheet")[0], page);
    }
    // Where both fit, both stay.
    let text = format!("{}/ Mass: matter.\n\nAfter.\n", lines(page - 2));
    assert_eq!(lines_of(&world("", &text), "sheet"), [page, 1]);
}

#[test]
fn a_term_starts_the_next_column_with_its_description() {
    let page = capacity();
    let text = format!("{}/ Mass: matter.\n", lines(page - 1));
    let columns = "page { columns: 2; column-fill: auto; }\n";
    let world = world(columns, &text);
    let variant = Name::new("sheet").unwrap();
    let pages = folio::pages(&world, Target::Pdf, Some(&variant))
        .unwrap()
        .unwrap();
    assert_eq!(pages.pages.len(), 1);
    // The item starts the second column, level with the page's first line.
    let mut found = Vec::new();
    runs(&pages.pages[0].fragment, Point::zero(), &mut found);
    let at = |text: &str| found.iter().find(|(_, t)| t.contains(text)).unwrap().0;
    let (first, term, description) = (at("Before 0"), at("Mass"), at("matter"));
    assert!(term.x - first.x > Abs::pt(100.0));
    assert!((term.y - first.y).to_pt().abs() < 0.01, "{term:?}");
    assert!(description.x == term.x && description.y > term.y);
}

/// The glyph runs of a fragment and its descendants, with their origins.
fn runs(fragment: &Fragment, at: Point, out: &mut Vec<(Point, String)>) {
    for (pos, item) in &fragment.items {
        let p = Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            FragmentItem::Group(group) => runs(group, p, out),
            FragmentItem::Text(run) => out.push((p, run.text.to_string())),
            _ => {}
        }
    }
}

/// Terms in a row, each with `description`.
fn terms(n: usize, description: &str) -> String {
    (0..n)
        .map(|i| format!("/ Term {i}: {description}\n\n"))
        .collect()
}

#[test]
fn terms_without_a_description_fill_the_page() {
    let page = capacity();
    let bare = format!("{}{}", lines(page - 4), terms(8, ""));
    assert_eq!(lines_of(&world("", &bare), "sheet"), [page, 4]);
    // Nor does the sheet of a test keep the terms its key describes.
    let hidden = "#in-variant(\"key\")[matter.]";
    let test = world("", &format!("{}{}", lines(page - 4), terms(8, hidden)));
    assert_eq!(lines_of(&test, "sheet"), [page, 4]);
    assert_eq!(lines_of(&test, "key"), [page, 12]);
}

/// Whether Word keeps the paragraph of `text` with the next one: by its
/// own formatting, else by its style.
fn kept_in_word(world: &World, variant: &str, text: &str) -> bool {
    let variant = Name::new(variant).unwrap();
    let compiled = folio::compile(world, Target::Docx, Some(&variant)).unwrap();
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut part = |name: &str| {
        let mut text = String::new();
        let mut file = archive.by_name(name).unwrap();
        file.read_to_string(&mut text).unwrap();
        text
    };
    let (document, styles) = (part("word/document.xml"), part("word/styles.xml"));
    let at = document.find(&format!(">{text}<")).unwrap();
    let paragraph = &document[document[..at].rfind("<w:p>").unwrap()..at];
    let says = |xml: &str| {
        let on = xml.contains("<w:keepNext/>");
        (on || xml.contains("<w:keepNext ")).then_some(on)
    };
    says(paragraph).unwrap_or_else(|| {
        let id = paragraph.split("<w:pStyle w:val=\"").nth(1);
        let id = id
            .and_then(|rest| rest.split('"').next())
            .unwrap_or("Normal");
        let at = styles.find(&format!("w:styleId=\"{id}\"")).unwrap();
        let style = &styles[at..];
        says(&style[..style.find("</w:style>").unwrap()]).unwrap_or(false)
    })
}

#[test]
fn word_keeps_a_term_with_its_description_only() {
    for mode in [OfficeMode::Editable, OfficeMode::MatchPdf] {
        let text = format!(
            "/ Mass: matter.\n\n/ Bare:\n\n{}",
            terms(2, "#in-variant(\"key\")[matter.]")
        );
        let mut world = world("", &text);
        world.set_office_mode(mode);
        for variant in ["sheet", "key"] {
            assert!(kept_in_word(&world, variant, "Mass"), "{variant}");
            assert!(!kept_in_word(&world, variant, "Bare"), "{variant}");
        }
        assert!(!kept_in_word(&world, "sheet", "Term 0"));
        assert!(kept_in_word(&world, "key", "Term 0"));
    }
}

/// Word keeps a table's row with the next where a paragraph in it is kept,
/// so a long table would leave its page.
#[test]
fn word_does_not_keep_rows_by_the_terms_in_them() {
    let text = "#grid(column-tracks: 2)[\n\
                #cell[/ Mass: matter.]\n#cell[Kilogram.]\n\
                #cell[/ Force: a push.]\n#cell[Newton.]\n]\n";
    let mut world = world("", text);
    for mode in [OfficeMode::Editable, OfficeMode::MatchPdf] {
        world.set_office_mode(mode);
        assert!(!kept_in_word(&world, "sheet", "Mass"));
        assert!(!kept_in_word(&world, "sheet", "Force"));
    }
}

/// A term set off by a frame, whose padding Word writes as a paragraph of
/// its own, is kept as one without.
#[test]
fn word_keeps_no_framed_term_without_a_description() {
    let style = "terms-item > term { border: 1pt solid; padding: 8pt; }\n";
    let hidden = "#in-variant(\"key\")[matter.]";
    let mut world = world(style, &terms(3, hidden));
    world.set_office_mode(OfficeMode::MatchPdf);
    let variant = Name::new("sheet").unwrap();
    let compiled = folio::compile(&world, Target::Docx, Some(&variant)).unwrap();
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut document = String::new();
    let mut file = archive.by_name("word/document.xml").unwrap();
    file.read_to_string(&mut document).unwrap();
    assert!(!document.contains("<w:keepNext/>"), "{document}");
}
