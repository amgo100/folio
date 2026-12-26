//! Easy-to-edit Office files (`office = "editable"`, SPEC §11.5, D-2031-1):
//! every DOCX and PPTX output of the corpus written so that Word's and
//! PowerPoint's ordinary means change it. No line, place or height is one
//! Folio measured, each element of a document has few styles, each text of a
//! slide its layout's placeholder, and the normalised text of some of the
//! files is kept in
//! `tests/golden/ooxml-editable`. With `FOLIO_OOXML_OUT` set, the packages
//! are written there too, their names starting with `editable-`, as those
//! that match the PDF are (`golden::ooxml`).

use std::collections::BTreeMap;
use std::io::{Cursor, Read as _};
use std::path::PathBuf;

use folio::OfficeMode;
use folio_testkit::golden;
use folio_testkit::ooxml::{self, Package};

/// The projects whose files have golden files: an exam and its mark scheme,
/// boxes, tables, columns, lists, notes, floats and run-in headings.
const GOLDEN: &[&str] = &[
    "acceptance-",
    "answers-",
    "callouts-",
    "gaps-",
    "groups-",
    "insets-",
    "margins-",
    "multicol-",
    "practical-",
    "rounded-",
    "runin-",
    "scheme-",
    "tables-",
    "templates-",
    "wrapbeside-",
];

/// The same for slides: a mark scheme, notes, areas, pictures, steps,
/// boxes and tables.
const GOLDEN_SLIDES: &[&str] = &[
    "acceptance-",
    "answerlines-",
    "areas-",
    "beside-",
    "callouts-",
    "deck-",
    "panes-",
    "slides-",
    "speaker-",
];

/// The most styles an element's paragraphs have.
const MOST_STYLES: usize = 4;

/// A part of a package as text.
fn part(package: &Package, name: &str) -> String {
    let mut zip = zip::ZipArchive::new(Cursor::new(&package.bytes)).unwrap();
    let mut text = String::new();
    zip.by_name(name)
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    text
}

/// `text` without what stands from each `open` to the `close` after it.
fn without(text: &str, open: &str, close: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find(open) {
        out.push_str(&rest[..start]);
        rest = match rest[start..].find(close) {
            Some(end) => &rest[start + end + close.len()..],
            None => "",
        };
    }
    out + rest
}

/// What stands from each `open` to the `close` after it.
fn each<'t>(text: &'t str, open: &'t str, close: &'t str) -> impl Iterator<Item = &'t str> {
    text.match_indices(open).map(move |(start, _)| {
        let end = text[start..].find(close).unwrap_or(text.len() - start);
        &text[start..start + end]
    })
}

/// The value of the first `w:val` of the element `name` in `text`.
fn value<'t>(text: &'t str, name: &str) -> Option<&'t str> {
    let at = text.find(&format!("<{name} "))?;
    let from = at + text[at..].find("w:val=\"")? + "w:val=\"".len();
    text[from..].split('"').next()
}

/// What of a file someone who edits it would stumble over.
fn faults(package: &Package) -> Vec<String> {
    let mut faults = Vec::new();
    // A drawing asked for as shapes places its labels itself.
    let body = without(
        &part(package, "word/document.xml"),
        "<wpg:wgp>",
        "</wpg:wgp>",
    );
    for (mark, what) in [
        ("w:lineRule=\"exact\"", "a line of an exact height"),
        ("behindDoc=\"1\"", "a drawing behind the text"),
        ("<w:specVanish", "a hidden style separator"),
        ("<w:vanish", "hidden text"),
        ("<w:position ", "text moved up or down"),
        ("<w:trHeight", "a row of a set height"),
        ("<w:framePr", "a frame"),
    ] {
        if body.contains(mark) {
            faults.push(format!("{what} (`{mark}`)"));
        }
    }
    // A text box stands level with its line or its paragraph.
    for place in each(&body, "<wp:positionV", "</wp:positionV>") {
        if !place.contains("<wp:posOffset>0</wp:posOffset>") {
            faults.push(format!("a drawing at a measured height: {place}"));
        }
    }
    let mut variants: BTreeMap<String, usize> = BTreeMap::new();
    for style in each(
        &part(package, "word/styles.xml"),
        "<w:style w:type=\"paragraph\"",
        "</w:style>",
    ) {
        let name = value(style, "w:name").unwrap_or_default();
        if style.contains("w:lineRule=\"exact\"") && !name.starts_with("Answer Line") {
            faults.push(format!("the style {name} has lines of an exact height"));
        }
        // Word's own names end with their level.
        let own = ["heading ", "toc "].iter().any(|n| name.starts_with(n));
        let main = match name.rsplit_once(' ') {
            Some((main, number)) if !own && number.parse::<u32>().is_ok() => main,
            _ => name,
        };
        *variants.entry(main.to_owned()).or_default() += 1;
    }
    for (name, count) in variants {
        if count > MOST_STYLES {
            faults.push(format!("{count} styles of {name}"));
        }
    }
    faults
}

/// What of a deck someone who edits it would stumble over.
fn slide_faults(package: &Package) -> Vec<String> {
    let mut faults = Vec::new();
    let zip = zip::ZipArchive::new(Cursor::new(&package.bytes)).unwrap();
    let names = zip.file_names().map(|name| name.unwrap().into_owned());
    let mut slides: Vec<String> = names
        .filter(|name| name.starts_with("ppt/slides/slide"))
        .collect();
    slides.sort_unstable();
    for name in &slides {
        let slide = part(package, name);
        for shape in each(&slide, "<p:sp>", "</p:sp>") {
            if !shape.contains("<p:ph") {
                continue;
            }
            if shape.contains("<p:spPr><a:xfrm") {
                faults.push(format!("{name}: a placeholder moved on its slide"));
            }
            if each(shape, "<a:lnSpc>", "</a:lnSpc>").any(|line| line.contains("<a:spcPts")) {
                faults.push(format!("{name}: a line of an exact height"));
            }
            let body = each(shape, "<a:bodyPr", ">").next().unwrap_or_default();
            if body.contains("anchor=") || body.contains("Ins=") {
                faults.push(format!("{name}: a placeholder set its own way: {body}"));
            }
        }
    }
    faults
}

#[test]
fn files_are_easy_to_edit() {
    let dir = golden::dir().join("ooxml-editable");
    let (packages, _) = ooxml::corpus_outputs(OfficeMode::Editable);
    assert!(!packages.is_empty());
    let mut failures = Vec::new();
    let mut expected = Vec::new();
    if let Some(out) = std::env::var_os(ooxml::OUT).map(PathBuf::from) {
        std::fs::create_dir_all(&out).unwrap();
        for package in &packages {
            let name = format!("editable-{}", package.name);
            std::fs::write(out.join(name), &package.bytes).unwrap();
        }
    }
    for package in &packages {
        let slides = package.name.ends_with(".pptx");
        let (faults, kept) = match slides {
            true => (slide_faults(package), GOLDEN_SLIDES),
            false => (faults(package), GOLDEN),
        };
        for fault in faults {
            failures.push(format!("{}: {fault}", package.name));
        }
        if !kept.iter().any(|name| package.name.starts_with(name)) {
            continue;
        }
        let path = dir.join(format!("{}.txt", package.name));
        let checked = ooxml::normalise(&package.bytes).and_then(|text| golden::check(&path, &text));
        failures.extend(checked.err());
        expected.push(path);
    }
    failures.extend(golden::prune(&dir, "txt", &expected).err());
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
