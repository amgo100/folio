//! Notes in DOCX builds (SPEC §11.2, #110, D-110-1): footnotes as Word's
//! footnotes, numbered by Word as Folio numbers them, and margin notes as
//! text boxes in the margin beside their anchors' lines, each the other
//! as `docx-note` asks.

use std::io::{Cursor, Read};

use folio::{Name, Target, World};

fn world(styles: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.notes]\ntargets = [\"docx\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "styles/main.fsty",
            &format!(
                "doc {{ font: \"Source Serif 4\"; font-size: 11pt; }}\n\
                 page {{ margin-outer: 55mm; margin-column: outer, width 40mm, gap 6mm; }}\n\
                 {styles}"
            ),
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
        .set_file(
            "wave.svg",
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="30"><path d="M0 15 Q15 0 30 15 T60 15" fill="none" stroke="black"/></svg>"#.to_vec(),
        )
        .unwrap();
    world
}

/// The compiled file's parts, by name, and the build's diagnostics.
fn compile(world: &World) -> (Vec<(String, String)>, Vec<String>) {
    let variant = Name::new("notes").unwrap();
    let compiled = folio::compile(world, Target::Docx, Some(&variant)).unwrap();
    let messages = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let parts = (0..archive.len())
        .map(|i| {
            let mut file = archive.by_index(i).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            (name, String::from_utf8_lossy(&data).into_owned())
        })
        .collect();
    (parts, messages)
}

fn part<'a>(parts: &'a [(String, String)], name: &str) -> &'a str {
    &parts
        .iter()
        .find(|(n, _)| n == name)
        .unwrap_or_else(|| panic!("no part {name}"))
        .1
}

fn has(parts: &[(String, String)], name: &str) -> bool {
    parts.iter().any(|(n, _)| n == name)
}

/// The text of a part's `w:t` elements, joined.
fn text(xml: &str) -> String {
    let mut out = String::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<w:t") {
        let after = &rest[start + 4..];
        // `<w:t>` or `<w:t xml:space=..>`, not `<w:tab/>` or `<w:tbl>`.
        if !(after.starts_with('>') || after.starts_with(' ')) {
            rest = after;
            continue;
        }
        let open = after.find('>').unwrap() + 1;
        let close = after.find("</w:t>").unwrap();
        out.push_str(&after[open..close]);
        rest = &after[close..];
    }
    out
}

/// The `w:footnote` elements of the footnotes part, separators left out.
fn notes(footnotes: &str) -> Vec<&str> {
    footnotes
        .split("<w:footnote ")
        .skip(1)
        .filter(|n| !n.starts_with("w:type="))
        .collect()
}

#[test]
fn footnotes_are_word_footnotes() {
    let world = world(
        "",
        "A period.#footnote[Galileo noticed it.] A clock.#footnote[In 1656.]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let document = part(&parts, "word/document.xml");
    // The marks Word numbers, in Word's footnote reference style, and
    // none of Folio's markers as text.
    assert_eq!(document.matches("<w:footnoteReference w:id=").count(), 2);
    assert!(
        document.contains(
            r#"<w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="1"/></w:r>"#
        ),
        "{document}"
    );
    assert_eq!(text(document), "A period. A clock.");
    // The notes in their part, after Word's separators, in Footnote Text,
    // each starting with Word's mark and a space.
    let footnotes = part(&parts, "word/footnotes.xml");
    assert!(footnotes.contains(r#"<w:footnote w:type="separator" w:id="-1">"#));
    let notes = notes(footnotes);
    assert_eq!(notes.len(), 2, "{footnotes}");
    assert!(notes[0].starts_with(r#"w:id="1">"#), "{}", notes[0]);
    assert!(notes[0].contains(r#"<w:pStyle w:val="FootnoteText"/>"#));
    assert!(notes[0].contains("<w:footnoteRef/>"));
    assert_eq!(text(notes[0]), " Galileo noticed it.");
    assert_eq!(text(notes[1]), " In 1656.");
    let rels = part(&parts, "word/_rels/document.xml.rels");
    assert!(rels.contains(r#"Target="footnotes.xml""#), "{rels}");
    let types = part(&parts, "[Content_Types].xml");
    assert!(types.contains("wordprocessingml.footnotes+xml"), "{types}");
    // Both styles, the reference style raised.
    let styles = part(&parts, "word/styles.xml");
    assert!(styles.contains(r#"<w:name w:val="footnote text"/>"#));
    assert!(
        styles.contains(
            r#"<w:name w:val="footnote reference"/><w:basedOn w:val="DefaultParagraphFont"/><w:qFormat/><w:rPr><w:vertAlign w:val="superscript"/>"#
        ),
        "{styles}"
    );
    // Numbered through the document, Word's default.
    let settings = part(&parts, "word/settings.xml");
    assert!(
        settings.contains(
            r#"<w:footnotePr><w:footnote w:id="-1"/><w:footnote w:id="0"/></w:footnotePr>"#
        ),
        "{settings}"
    );
    assert!(!document.contains("<w:footnotePr>"), "{document}");
}

#[test]
fn footnotes_restart_on_each_page_as_the_document_restarts_them() {
    let world = world(
        "page { counter-reset: footnote; }\n",
        "A note.#footnote[One.]\n",
    );
    let (parts, _) = compile(&world);
    let restart = r#"<w:footnotePr><w:numRestart w:val="eachPage"/>"#;
    assert!(part(&parts, "word/settings.xml").contains(restart));
    assert!(part(&parts, "word/document.xml").contains(restart));
}

#[test]
fn footnotes_take_the_format_of_their_numbering() {
    let world = world(
        "footnote { numbering: \"i\"; }\n",
        "One.#footnote[First.] Two.#footnote[Second.]\n",
    );
    let (parts, _) = compile(&world);
    let format = r#"<w:footnotePr><w:numFmt w:val="lowerRoman"/>"#;
    assert!(part(&parts, "word/settings.xml").contains(format));
    assert!(part(&parts, "word/document.xml").contains(format));
}

#[test]
fn a_restart_word_cannot_make_warns() {
    let world = world(
        "list-item { counter-reset: footnote; }\n",
        "- One.#footnote[First.]\n- Two.#footnote[Second.]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(
        messages
            .iter()
            .any(|m| m.starts_with("Word numbers its footnotes")),
        "{messages:?}"
    );
    assert!(!part(&parts, "word/settings.xml").contains("numRestart"));
}

#[test]
fn a_marker_that_is_not_a_number_is_a_custom_mark() {
    let world = world(
        "footnote.dagger { numbering: \"†\"; }\n",
        "A sign.#footnote(class: \"dagger\")[A dagger.]\n",
    );
    let (parts, _) = compile(&world);
    let document = part(&parts, "word/document.xml");
    assert!(
        document.contains(
            r#"<w:footnoteReference w:customMarkFollows="1" w:id="1"/><w:t xml:space="preserve">†</w:t>"#
        ),
        "{document}"
    );
    // The note starts with the mark as text, as Word writes a custom mark.
    let footnotes = part(&parts, "word/footnotes.xml");
    let note = notes(footnotes)[0];
    assert!(!note.contains("<w:footnoteRef/>"), "{note}");
    assert_eq!(text(note), "† A dagger.");
}

#[test]
fn margin_notes_are_text_boxes_beside_their_lines() {
    let world = world(
        "sidenote { export-name: \"Margin Note\"; }\n",
        "Beside the text.#sidenote[In the margin.] More text.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert!(!has(&parts, "word/footnotes.xml"));
    let document = part(&parts, "word/document.xml");
    // An anchored text box at the anchor, beside the body in the margin
    // column: 6mm right of the body's 135mm.
    let anchor = document.find("<wp:anchor").expect(document);
    assert!(document.find("Beside the text.").unwrap() < anchor);
    assert!(anchor < document.find("More text.").unwrap());
    // Down the page, as far below its paragraph's top as layout sets it.
    assert!(
        document.contains(
            r#"<wp:positionH relativeFrom="margin"><wp:posOffset>5076000</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>"#
        ),
        "{document}"
    );
    assert!(
        document.contains(r#"<wp:extent cx="1440000""#),
        "{document}"
    );
    assert!(document.contains(r#"name="sidenote""#), "{document}");
    // Its text in the style its export name gives.
    let boxed = &document[document.find("<w:txbxContent>").unwrap()..];
    assert!(
        boxed.starts_with(r#"<w:txbxContent><w:p><w:pPr><w:pStyle w:val="MarginNote"/>"#),
        "{boxed}"
    );
    assert!(boxed.contains(">In the margin.</w:t>"), "{boxed}");
}

#[test]
fn margin_notes_on_mirrored_pages_stand_in_the_outside_margin_of_either_side() {
    let world = world(
        "page { sides: two; margin-inner: 20mm; }\n",
        "Beside the text.#sidenote[In the margin.]\n",
    );
    let (parts, _) = compile(&world);
    let document = part(&parts, "word/document.xml");
    // Centred in the outside margin of the page Word sets it on, which
    // need not be the side of Folio's page (#1064).
    assert!(
        document.contains(
            r#"<wp:positionH relativeFrom="outsideMargin"><wp:align>center</wp:align></wp:positionH>"#
        ),
        "{document}"
    );
}

#[test]
fn docx_note_makes_each_the_other() {
    let world = world(
        "sidenote.foot, marginfigure.foot { docx-note: footnote; }\n\
         footnote.margin { docx-note: text-box; }\n",
        "A sidenote.#sidenote(class: \"foot\")[At the foot.] A footnote.#footnote(class: \"margin\")[In the margin.]\n\n\
         A figure.#marginfigure(class: \"foot\")[#image(\"wave.svg\", alt: \"A wave\")][A wave, in a footnote.]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let document = part(&parts, "word/document.xml");
    // The sidenote and the margin figure, unmarked, are footnotes with a
    // custom mark.
    assert_eq!(
        document
            .matches(r#"<w:footnoteReference w:customMarkFollows="1""#)
            .count(),
        2,
        "{document}"
    );
    let footnotes = part(&parts, "word/footnotes.xml");
    let notes = notes(footnotes);
    assert_eq!(notes.len(), 2, "{footnotes}");
    assert_eq!(text(notes[0]), "* At the foot.");
    // The margin figure's picture and caption in its note, the picture
    // related from the footnotes part.
    assert!(notes[1].contains(r#"descr="A wave""#), "{}", notes[1]);
    assert!(text(notes[1]).contains("A wave, in a footnote."));
    let rels = part(&parts, "word/_rels/footnotes.xml.rels");
    assert!(rels.contains("media/"), "{rels}");
    // The footnote is a text box in the margin, its number raised beside
    // its anchor and before its text.
    assert_eq!(document.matches("<wp:anchor").count(), 1, "{document}");
    let boxed = &document[document.find("<w:txbxContent>").unwrap()..];
    assert!(boxed.contains(">In the margin.</w:t>"), "{boxed}");
}

#[test]
fn the_same_document_gives_the_same_bytes() {
    let text = "A note.#footnote[One.] A sidenote.#sidenote[Two.]\n";
    let variant = Name::new("notes").unwrap();
    let a = folio::compile(&world("", text), Target::Docx, Some(&variant))
        .unwrap()
        .output;
    let b = folio::compile(&world("", text), Target::Docx, Some(&variant))
        .unwrap()
        .output;
    assert_eq!(a, b);
}

#[test]
fn footnotes_restart_in_each_section_where_sections_restart_them() {
    let world = world(
        "page.wide { page-size: A4 landscape; }\n\
         heading.wide { break-before: page(wide); counter-reset: footnote; }\n",
        "One.#footnote[First.] Two.#footnote[Second.]\n\n\
         #heading(class: \"wide\")[Wide]\n\nThree.#footnote[Third.]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let document = part(&parts, "word/document.xml");
    // The wide master's section lasts as long as its heading: three
    // sections, the third note first in the third.
    assert_eq!(document.matches("<w:sectPr>").count(), 3, "{document}");
    let restart = r#"<w:footnotePr><w:numRestart w:val="eachSect"/>"#;
    assert_eq!(document.matches(restart).count(), 3, "{document}");
    assert!(part(&parts, "word/settings.xml").contains(restart));
}

/// Word holds no footnote in a text box: a footnote in a float's caption
/// follows the caption in the float's text box, its mark raised text.
#[test]
fn a_footnote_in_a_float_follows_its_paragraph() {
    let world = world(
        "figure { placement: top; }\n",
        "Some text.\n\n#figure[#image(\"wave.svg\", alt: \"A wave\")][A wave.#footnote[Drawn by hand.]]\n\n\
         More text.#footnote[A footnote.]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(
        messages
            .iter()
            .any(|m| m.starts_with("Word gets this note")),
        "{messages:?}"
    );
    let document = part(&parts, "word/document.xml");
    let boxed = &document[document.find("<w:txbxContent>").expect(document)..];
    let boxed = &boxed[..boxed.find("</w:txbxContent>").unwrap()];
    assert!(!boxed.contains("<w:footnoteReference"), "{boxed}");
    assert!(boxed.contains("Drawn by hand."), "{boxed}");
    // The body's footnote is Word's first.
    let notes = notes(part(&parts, "word/footnotes.xml"));
    assert_eq!(notes.len(), 1);
    assert_eq!(text(notes[0]), " A footnote.");
    assert!(document.contains(r#"<w:footnoteReference w:id="1"/>"#));
}

/// A restart Word cannot make is in the export report, as SPEC §11.2 has
/// it, beside the warning.
#[test]
fn a_restart_word_cannot_make_is_reported() {
    let world = world(
        "list-item { counter-reset: footnote; }\n",
        "- One.#footnote[First.]\n- Two.#footnote[Second.]\n",
    );
    let key = folio::BuildKey {
        variant: Some(Name::new("notes").unwrap()),
        version: None,
        target: Target::Docx,
    };
    let reports = folio::export_report(&world, [key]).unwrap();
    assert!(
        reports[0].items.iter().any(|item| matches!(
            &item.item,
            folio::ReportItem::Unsupported { property, element, .. }
                if property == "counter-reset" && element == "footnote"
        )),
        "{:#?}",
        reports[0].items
    );
}

/// A note inside a margin note, and a float in one, stay in its text box:
/// Word holds no text box in a text box.
#[test]
fn notes_and_floats_in_a_margin_note_stay_in_it() {
    let world = world(
        "figure { placement: top; }\n",
        "Text.#sidenote[Outer.#sidenote[Inner.] #figure[#image(\"wave.svg\", alt: \"A wave\")][A wave.]]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(
        messages
            .iter()
            .any(|m| m.starts_with("Word gets this note")),
        "{messages:?}"
    );
    let document = part(&parts, "word/document.xml");
    assert_eq!(document.matches("<wp:anchor").count(), 1, "{document}");
    let boxed = &document[document.find("<w:txbxContent>").unwrap()..];
    for text in ["Outer.", "Inner.", "A wave."] {
        assert!(boxed.contains(text), "{text}: {boxed}");
    }
}

/// Word's symbols double after `§`, where Folio goes on to `¶`: the
/// footnotes Word numbers otherwise are in the export report.
#[test]
fn a_sequence_word_writes_otherwise_is_reported() {
    let notes: String = (1..=5)
        .map(|i| format!("N{i}.#footnote[Note {i}.] "))
        .collect();
    let world = world("footnote { numbering: \"*\"; }\n", &notes);
    let (parts, _) = compile(&world);
    assert!(part(&parts, "word/settings.xml").contains(r#"<w:numFmt w:val="chicago"/>"#));
    let key = folio::BuildKey {
        variant: Some(Name::new("notes").unwrap()),
        version: None,
        target: Target::Docx,
    };
    let reports = folio::export_report(&world, [key]).unwrap();
    assert!(
        reports[0].items.iter().any(|item| matches!(
            &item.item,
            folio::ReportItem::Unsupported { property, element, count, .. }
                if property == "numbering" && element == "footnote" && *count == 1
        )),
        "{:#?}",
        reports[0].items
    );
}

/// A corpus project's world, read as `folio build` reads it.
fn corpus(name: &str) -> World {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus")
        .join(name);
    let mut loader = folio::loader::Loader::new(&dir).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    world.load_fonts(&dir, None).unwrap();
    world
}

/// The value of attribute `name` in the first tag of `xml`.
fn attr<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let tag = &xml[..xml.find('>')?];
    let at = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    Some(&tag[at..at + tag[at..].find('"')?])
}

/// The text of the first element `name` in `xml`.
fn inner<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let start = xml.find(&open)? + open.len();
    Some(&xml[start..start + xml[start..].find('<')?])
}

/// A margin note's text box as Word reads it: its frame and the paragraph
/// it is anchored in.
#[derive(Debug)]
struct NoteBox {
    name: String,
    paragraph: usize,
    horizontal: (String, String),
    vertical: (String, i64),
    width: i64,
    height: i64,
    overlap: bool,
    /// Its distance from the text on its left and right, in EMU.
    distance: (i64, i64),
}

/// The text boxes of margin notes in a document's body.
fn note_boxes(document: &str) -> Vec<NoteBox> {
    let mut out = Vec::new();
    // The body's paragraphs before each anchor, those in earlier anchors'
    // text boxes left out.
    let mut paragraphs = 0;
    let mut rest = document;
    while let Some(at) = rest.find("<wp:anchor ") {
        paragraphs += rest[..at].matches("<w:p>").count() + rest[..at].matches("<w:p ").count();
        let anchor = &rest[at..];
        let end = anchor.find("</wp:anchor>").unwrap();
        let anchor = &anchor[..end];
        rest = &rest[at + end..];
        {
            let name = attr(&anchor[anchor.find("<wp:docPr ").unwrap()..], "name").unwrap();
            if !matches!(name, "sidenote" | "marginfigure" | "footnote") {
                continue;
            }
            let position = |tag: &str| {
                let at = anchor.find(tag).unwrap();
                let xml = &anchor[at..];
                let xml = &xml[..xml.find("</wp:position").unwrap()];
                let relative = attr(xml, "relativeFrom").unwrap().to_owned();
                let value = inner(xml, "wp:posOffset")
                    .or_else(|| inner(xml, "wp:align"))
                    .unwrap()
                    .to_owned();
                (relative, value)
            };
            let extent = &anchor[anchor.find("<wp:extent ").unwrap()..];
            let (relative, offset) = position("<wp:positionV ");
            out.push(NoteBox {
                name: name.to_owned(),
                paragraph: paragraphs,
                horizontal: position("<wp:positionH "),
                vertical: (relative, offset.parse().unwrap()),
                width: attr(extent, "cx").unwrap().parse().unwrap(),
                height: attr(extent, "cy").unwrap().parse().unwrap(),
                overlap: attr(anchor, "allowOverlap") == Some("1"),
                distance: (
                    attr(anchor, "distL").unwrap().parse().unwrap(),
                    attr(anchor, "distR").unwrap().parse().unwrap(),
                ),
            });
        }
    }
    out
}

/// The page's width and its left and right margins in EMU, from the
/// body's section, which every section of these documents shares.
fn page_geometry(document: &str) -> (i64, i64, i64) {
    let twips = |s: &str| s.parse::<i64>().unwrap() * 635;
    let mut found = None;
    for (at, _) in document.match_indices("<w:pgSz ") {
        let size = &document[at..];
        let margins = &size[size.find("<w:pgMar ").unwrap()..];
        let geometry = (
            twips(attr(size, "w:w").unwrap()),
            twips(attr(margins, "w:left").unwrap()),
            twips(attr(margins, "w:right").unwrap()),
        );
        assert!(found.is_none_or(|f| f == geometry), "sections differ");
        found = Some(geometry);
    }
    found.unwrap()
}

/// Where a box stands across a page as Word sets it, in EMU from the
/// page's left edge, on a right-hand page (`left == false`) or a
/// left-hand one, with the text area's edges.
fn across(
    note: &NoteBox,
    (width, left, right): (i64, i64, i64),
    mirrored: bool,
    left_hand: bool,
) -> ((i64, i64), (i64, i64)) {
    // Where margins mirror, `w:left` is the inside margin, and a
    // left-hand page has it on the right.
    let (left, right) = match mirrored && left_hand {
        true => (right, left),
        false => (left, right),
    };
    let area = |relative: &str| match (relative, mirrored && left_hand) {
        ("page", _) => (0, width),
        ("margin", _) => (left, width - right),
        ("outsideMargin", false) | ("insideMargin", true) => (width - right, width),
        ("outsideMargin", true) | ("insideMargin", false) => (0, left),
        (other, _) => panic!("{other} across the page"),
    };
    let (relative, value) = &note.horizontal;
    let (from, to) = area(relative);
    let start = match value.as_str() {
        "left" => from,
        "right" => to - note.width,
        // Inside and outside of a page as Word sets it.
        "outside" | "inside" if relative == "page" => {
            match (value == "outside") == (mirrored && left_hand) {
                true => from,
                false => to - note.width,
            }
        }
        "center" => from + (to - from - note.width) / 2,
        offset => from + offset.parse::<i64>().unwrap(),
    };
    ((start, start + note.width), (left, width - right))
}

/// Checks that no margin note of a corpus DOCX build enters the text
/// area or leaves the page, on a right-hand or a left-hand page, wherever
/// Word's pages fall (#1064); one that `bleed` lets into the body enters
/// it by no more than its `bleed`. Notes Folio stacks keep clear of each
/// other, and Word may not move them.
fn check_notes_stay_in_the_margin(project: &str, variant: &str, column: f64, bleed: f64) {
    let world = corpus(project);
    let variant = Name::new(variant).unwrap();
    let compiled = folio::compile(&world, Target::Docx, Some(&variant)).unwrap();
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut read = |name: &str| {
        let mut out = String::new();
        archive
            .by_name(name)
            .unwrap()
            .read_to_string(&mut out)
            .unwrap();
        out
    };
    let document = read("word/document.xml");
    let mirrored = read("word/settings.xml").contains("<w:mirrorMargins/>");
    let geometry = page_geometry(&document);
    let boxes = note_boxes(&document);
    assert!(boxes.len() >= 4, "{boxes:?}");
    for name in ["sidenote", "marginfigure"] {
        assert!(boxes.iter().any(|b| b.name == name), "{project}: no {name}");
    }
    let mm = |mm: f64| (mm * 36_000.0).round() as i64;
    for note in &boxes {
        // Word moves no note, as it would move one into the text (#1064,
        // #1110), and none stands from the margins' top, which holds only
        // where Word's pages break as Folio's (D-1101-1).
        assert!(note.overlap, "{project}: {note:?}");
        assert_ne!(note.vertical.0, "margin", "{project}: {note:?}");
        let bleeds = note.width > mm(column) + 1;
        for left_hand in [false, true] {
            let ((start, end), (body_start, body_end)) =
                across(note, geometry, mirrored, left_hand);
            if bleeds {
                // Text it wraps keeps its `wrap-gap` from it on either side.
                assert!(
                    note.distance.0 > 0 && note.distance.1 > 0,
                    "{project}: {note:?}"
                );
                // Into the body by its bleed at most, and on the page.
                assert!(
                    start >= 0 && end <= geometry.0,
                    "{project}: {note:?} leaves the page"
                );
                assert!(
                    end.min(body_end) - start.max(body_start) <= mm(bleed) + 1,
                    "{project}: {note:?} on a {} page",
                    if left_hand { "left-hand" } else { "right-hand" }
                );
                continue;
            }
            assert!(
                start >= 0 && end <= geometry.0,
                "{project}: {note:?} leaves the page"
            );
            assert!(
                end <= body_start || start >= body_end,
                "{project}: {note:?} enters the text area {body_start}..{body_end} at \
                 {start}..{end} on a {} page",
                if left_hand { "left-hand" } else { "right-hand" }
            );
        }
    }
    // Notes anchored in one paragraph stand below each other as Folio
    // stacks them.
    for pair in boxes.windows(2) {
        let [a, b] = pair else { unreachable!() };
        if a.paragraph == b.paragraph && a.vertical.0 == "paragraph" && b.vertical.0 == "paragraph"
        {
            assert!(
                b.vertical.1 >= a.vertical.1 + a.height,
                "{project}: {b:?} overlaps {a:?}"
            );
        }
    }
}

#[test]
fn margin_notes_stay_in_the_margin_of_a_one_sided_document() {
    check_notes_stay_in_the_margin("wordnotes", "handout", 40.0, 0.0);
}

#[test]
fn margin_notes_stay_in_the_margin_on_either_side_of_a_two_sided_document() {
    check_notes_stay_in_the_margin("margins", "margins", 34.0, 18.0);
}

#[test]
fn a_note_in_a_later_paragraph_of_an_element_stands_by_that_paragraph() {
    let world = world(
        "",
        "- An item of two paragraphs, the first long enough to take a few lines of the \
         page, so that the second starts well below the item's top.\n\n  The second, with a \
         note.#sidenote[Beside the second paragraph.]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let document = part(&parts, "word/document.xml");
    let boxes = note_boxes(document);
    assert_eq!(boxes.len(), 1, "{document}");
    let note = &boxes[0];
    // From the top of its own paragraph, not of the item: less than a
    // line below it.
    assert_eq!(note.vertical.0, "paragraph", "{document}");
    assert!(note.vertical.1 < 12 * 12_700, "{document}");
}

/// The paragraph of the body that holds the text box of the note whose
/// text is `note`, with the box's anchor.
fn holder(document: &str, note: &str) -> (String, String) {
    // The body with each anchored box a marker of the note it holds.
    let mut body = String::new();
    let mut rest = document;
    let mut found = None;
    while let Some(at) = rest.find("<wp:anchor ") {
        body.push_str(&rest[..at]);
        let end = rest[at..].find("</wp:anchor>").unwrap() + at;
        let anchor = &rest[at..end];
        if anchor.contains(note) {
            found = Some((body.len(), anchor.to_owned()));
        }
        body.push_str("[note]");
        rest = &rest[end..];
    }
    body.push_str(rest);
    let (at, anchor) = found.expect(document);
    let start = body[..at].rfind("<w:p>").unwrap();
    let end = body[at..].find("</w:p>").unwrap() + at;
    (body[start..end].to_owned(), anchor)
}

/// On pages of a master of their own, notes stand as they do where that
/// master is the document's: by its lines, and in its margin column
/// (#1946).
#[test]
fn margin_notes_on_pages_of_a_wider_master_stand_by_its_lines() {
    let wide = "page-size: A5 landscape; margin-top: 15mm; margin-bottom: 15mm; \
                margin-inner: 15mm; margin-outer: 60mm; \
                margin-column: outer, width 48mm, gap 6mm;";
    let common = "doc { font-size: 10pt; }\nimage.tall { height: 30pt; }\n\
                  footnote { docx-note: text-box; }\n";
    let filler = "A wave carries energy from one place to another without carrying matter. ";
    let (some, more) = (filler.repeat(16), filler.repeat(14));
    // The picture is on the first line of the wide body, not of the narrow
    // one; the long paragraph goes on over two pages, and no other starts
    // on the last.
    let text = format!(
        "A picture stands on the first line, which is long enough to hold it: \
         #image(\"wave.svg\", class: \"tall\", alt: \"A wave\"), level with it.\
         #sidenote[Level with the picture.]\n\n\
         #marginfigure[#image(\"wave.svg\", width: 100%, alt: \"A wave\")][As wide as the \
         column.]{some}Here#sidenote[On a later page.] {more}{more}It ends \
         here#sidenote[Beside the last line.].\n\nAnother \
         paragraph.#footnote[In the margin of Word.]\n"
    );
    let boxes = |styles: &str, text: &str| {
        let (parts, messages) = compile(&world(&format!("{common}{styles}"), text));
        assert!(messages.is_empty(), "{messages:?}");
        let document = part(&parts, "word/document.xml");
        let pictures: Vec<String> = document
            .match_indices("<pic:spPr>")
            .map(|(at, _)| {
                let size = &document[at..];
                attr(&size[size.find("<a:ext ").unwrap()..], "cx")
                    .unwrap()
                    .to_owned()
            })
            .collect();
        let boxes: Vec<_> = note_boxes(document)
            .into_iter()
            .map(|b| (b.horizontal, b.vertical, b.width, b.height))
            .collect();
        (boxes, pictures)
    };
    let own = boxes(&format!("page {{ {wide} }}\n"), &text);
    let named = boxes(
        &format!(
            "page {{ page-size: A5; margin-inner: 15mm; }}\npage.wide {{ {wide} }}\n\
             section.wide {{ break-before: page(wide); space-before: 0pt; }}\n"
        ),
        &format!("Before it.\n\n#section(class: \"wide\")[{text}]\n\nAfter it.\n"),
    );
    assert_eq!(own.0.len(), 5, "{own:?}");
    assert!(own.0.iter().any(|b| b.1.0 == "line"), "{own:?}");
    assert_eq!(named, own);
}

/// The picture of a figure that moves on from a full margin column to a page
/// of another master is as wide as the column it lands in (#1946).
#[test]
fn a_picture_moved_to_a_page_of_another_master_fits_the_column_there() {
    let note = format!("#sidenote[{}]", "A long note in the margin. ".repeat(14));
    let text = format!(
        "#section(class: \"wide\")[Text.{note}{note} The end.\
         #marginfigure[#image(\"wave.svg\", width: 100%, alt: \"A wave\")]]\n\n\
         After it, on a narrow page.\n"
    );
    let (parts, _) = compile(&world(
        "page { page-size: A5; margin-inner: 15mm; margin-outer: 45mm; \
         margin-column: outer, width 34mm, gap 5mm; }\n\
         page.wide { page-size: A5 landscape; margin-outer: 60mm; \
         margin-column: outer, width 48mm, gap 6mm; }\n\
         section.wide { break-before: page(wide); }\n",
        &text,
    ));
    let document = part(&parts, "word/document.xml");
    let size = &document[document.find("<pic:spPr>").unwrap()..];
    let picture = attr(&size[size.find("<a:ext ").unwrap()..], "cx").unwrap();
    assert_eq!(picture, (34 * 36_000).to_string());
}

/// Small pages whose margin column holds one of the long notes.
const SMALL: &str = "page { page-size: 105mm 148mm; margin-top: 10mm; margin-bottom: 10mm; \
                     margin-inner: 10mm; margin-outer: 40mm; margin-column: outer, width 32mm, \
                     gap 4mm; }\ndoc { font-size: 9pt; }\n";

/// A note long enough to fill most of [`SMALL`]'s margin column.
fn long_note() -> String {
    format!(
        "A note long enough to fill a good part of the margin column of this small page, {}done.",
        "line after line after line after line after line after line after line, ".repeat(4)
    )
}

#[test]
fn a_note_moved_to_the_next_page_stands_on_that_page() {
    // The second and the third note move on to the second page (SPEC
    // §7.6), where the paragraphs after them start.
    let note = long_note();
    let filler = "Text that fills the page, line after line, so that the first page ends soon \
                  after the notes and the next paragraphs start on the second page.";
    let text = format!(
        "{filler}#sidenote[{note}] {filler}#sidenote[{note}] {filler}#sidenote[The third note, \
         moved on.]\n\n{}",
        (0..8)
            .map(|i| format!("Paragraph {i}. {filler}\n\n"))
            .collect::<String>()
    );
    let (parts, _) = compile(&world(SMALL, &text));
    let document = part(&parts, "word/document.xml");
    // In a paragraph of the second page, below its top as layout sets it
    // there (D-1101-1), and Word may not move it.
    let (paragraph, anchor) = holder(document, "The third note, moved on.");
    assert!(paragraph.contains("Paragraph "), "{paragraph}");
    assert!(
        anchor.contains(r#"<wp:positionV relativeFrom="paragraph">"#),
        "{anchor}"
    );
    assert!(anchor.contains(r#"allowOverlap="1""#), "{anchor}");
    let boxes = note_boxes(document);
    // The third note's box, by the height of the anchor that holds its
    // text.
    let height: i64 = {
        let at = anchor.find("<wp:extent ").unwrap();
        let cy = &anchor[at..];
        let cy = &cy[cy.find("cy=\"").unwrap() + 4..];
        cy[..cy.find('"').unwrap()].parse().unwrap()
    };
    let target = boxes
        .iter()
        .find(|b| b.height == height && b.vertical.0 == "paragraph")
        .map(|b| b.paragraph)
        .expect("the third note");
    // The second note, moved on with it, stands by the same paragraph or
    // one before it, each as far below its paragraph's top as layout
    // stacks them, so neither covers the other wherever Word sets them.
    let second = boxes
        .iter()
        .rev()
        .find(|b| b.vertical.0 == "paragraph" && b.height != height)
        .unwrap();
    assert!(second.paragraph <= target, "{boxes:?}");
    for b in &boxes {
        assert!(b.vertical.1 >= 0, "{b:?}");
    }
}

#[test]
fn a_note_moved_from_a_paragraph_that_runs_on_stands_on_the_next_page() {
    // The third note's anchor is on the first page, in a paragraph that
    // runs on to the second, where layout sets the note.
    let note = long_note();
    let filler = "Text that fills the page, line after line, so that the first page ends soon after the notes.";
    let long = [filler; 5].join(" ");
    let more = [filler; 9].join(" ");
    let text = format!(
        "{filler}#sidenote[{note}] {filler}#sidenote[{note}] {long} Near the foot.#sidenote[The \
         third note, moved on.] {more}\n\n{}",
        (0..4)
            .map(|i| format!("Paragraph {i}. {filler}\n\n"))
            .collect::<String>()
    );
    let (parts, _) = compile(&world(SMALL, &text));
    let document = part(&parts, "word/document.xml");
    let (paragraph, anchor) = holder(document, "The third note, moved on.");
    assert!(paragraph.contains("Paragraph 0."), "{paragraph}");
    assert!(
        anchor.contains(r#"<wp:positionV relativeFrom="paragraph">"#),
        "{anchor}"
    );
    // Below the top of that paragraph, never above it, but for what Word
    // sets a box's first line lower than Folio by, under half a line.
    for b in note_boxes(document) {
        assert!(b.vertical.1 > -6 * 12_700, "{b:?}");
    }
}

/// A note moved on to a page where no paragraph of the body starts, here
/// one a table fills, stays by its anchor in Word, which the export report
/// lists (#1076).
#[test]
fn a_moved_note_with_no_paragraph_on_its_page_is_reported() {
    let note = long_note();
    let filler = "Text that fills the page, line after line, so that the first page ends soon \
                  after the notes.";
    let rows: String = (0..60)
        .map(|i| format!("| Row {i} | value {i} |\n"))
        .collect();
    let text = format!(
        "{filler}#sidenote[{note}] {filler}#sidenote[{note}] {filler}#sidenote[The third note, \
         moved on.]\n\n#grid[\n{rows}]\n\nAfter the table.\n"
    );
    let world = world(SMALL, &text);
    let key = folio::BuildKey {
        variant: Some(Name::new("notes").unwrap()),
        version: None,
        target: Target::Docx,
    };
    let reports = folio::export_report(&world, [key]).unwrap();
    assert!(
        reports[0].items.iter().any(|item| matches!(
            &item.item,
            folio::ReportItem::Unsupported { property, element, .. }
                if property == "margin-column" && element == "sidenote"
        )),
        "{:#?}",
        reports[0].items
    );
}

/// One rule says what Word gets out of the flow (#1265): a figure layout
/// sets where it stands is written in the flow, so a sidenote in it is a
/// text box in the margin and its backdrop is anchored, as in any
/// paragraph; a figure layout sets out of the flow is a text box, which
/// holds neither.
#[test]
fn a_figure_in_the_flow_holds_notes_and_backdrops_as_the_body_does() {
    let text = "#element example(title: content = none) {\n  kind: block\n  body: blocks\n}\n\n\
                Some text.\n\n\
                #figure[#example(title: [Cup])[A cup.]][A cup.#sidenote[Beside the figure.]]\n\n\
                More text.\n";
    let styles = |placement: &str| {
        format!(
            "figure {{ placement: {placement}; }}\n\
             render example {{ backdrop: shape(rect((0%, 0%), (100%, 100%)), class: \"frame\"); }}\n\
             example > backdrop shape.frame {{ stroke: 1pt #ff0000; }}\n\
             example {{ padding: 6pt; }}\n"
        )
    };
    let boxed = |m: &String| m.starts_with("Word anchors no drawing");
    // Placed `auto`, where layout keeps it in the flow: the sidenote a
    // text box of its own, the backdrop drawn.
    let (parts, messages) = compile(&world(&styles("auto"), text));
    assert!(!messages.iter().any(boxed), "{messages:?}");
    let document = part(&parts, "word/document.xml");
    assert!(document.contains(r#"name="sidenote""#), "{document}");
    assert!(document.contains(r#"name="shape.frame""#), "{document}");
    // Out of the flow: a text box, which holds neither.
    let (parts, messages) = compile(&world(&styles("top"), text));
    assert!(messages.iter().any(boxed), "{messages:?}");
    let document = part(&parts, "word/document.xml");
    assert!(!document.contains(r#"name="sidenote""#), "{document}");
    assert!(!document.contains(r#"name="shape.frame""#), "{document}");
}

#[test]
fn a_note_the_project_declares_is_a_text_box_in_the_margin() {
    // #1334: as a sidenote is, not a paragraph of the body.
    let world = world(
        "",
        "#element hint() {\n  kind: note\n  body: inline\n}\n\n\
         Beside the text.#hint[In the margin.] More text.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert!(!has(&parts, "word/footnotes.xml"));
    let document = part(&parts, "word/document.xml");
    let anchor = document.find("<wp:anchor").expect(document);
    assert!(document.find("Beside the text.").unwrap() < anchor);
    assert!(anchor < document.find("More text.").unwrap());
    let boxed = &document[document.find("<w:txbxContent>").unwrap()..];
    assert!(boxed.contains(">In the margin.</w:t>"), "{boxed}");
}

/// The paragraph properties of the line above the footnotes.
fn separator(parts: &[(String, String)]) -> &str {
    let xml = part(parts, "word/footnotes.xml");
    let start = xml.find(r#"w:type="separator""#).unwrap();
    let xml = &xml[start..];
    &xml[xml.find("<w:pPr>").unwrap()..xml.find("</w:pPr>").unwrap()]
}

/// The value of attribute `name` of a paragraph property.
fn property<'a>(properties: &'a str, name: &str) -> &'a str {
    let tags = properties.match_indices('<').map(|(at, _)| at);
    tags.map(|at| &properties[at..])
        .find_map(|tag| attr(tag, name))
        .unwrap()
}

/// The room a paragraph of one exact line takes, in twentieths of a point.
fn room(properties: &str) -> i64 {
    ["w:before", "w:after", "w:line"]
        .iter()
        .map(|name| property(properties, name).parse::<i64>().unwrap())
        .sum()
}

#[test]
fn the_line_above_footnotes_stands_where_the_pdf_has_it() {
    let text = "A period.#footnote[Galileo noticed it.]\n";
    // Text at the right makes a `Normal` at the right (#1925).
    let end = "page { page-size: 200mm 200mm; margin-inner: 25mm; margin-outer: 25mm; \
               margin-column: none; }\n\
               paragraph { align: end; }\n";
    let (parts, _) = compile(&world(end, text));
    let line = separator(&parts);
    assert!(line.contains(r#"<w:jc w:val="left"/>"#), "{line}");
    // A third of the 150 mm between the margins.
    let inset: i64 = property(line, "w:right").parse().unwrap();
    assert!((inset - 5669).abs() <= 2, "{line}");
    // 9pt less what Word sets above the note's first line and Folio does
    // not: the leading, less how far the raised marker reaches above the
    // text.
    let height = room(line);
    assert!((80..180).contains(&height), "{line}");
    // 6pt below the text, in the note's own space: lowered.
    let xml = part(&parts, "word/footnotes.xml");
    assert!(xml.contains(r#"<w:position w:val="-"#), "{xml}");
    // More leading leaves less room.
    let loose = format!("{end}footnote paragraph {{ leading: 0.8em; }}\n");
    let (parts, _) = compile(&world(&loose, text));
    assert!(room(separator(&parts)) < height);

    // At the side the language of the first note starts at.
    let arabic = format!("{end}doc {{ lang: \"ar\"; }}\n");
    let (parts, _) = compile(&world(&arabic, text));
    let line = separator(&parts);
    assert!(line.contains(r#"<w:jc w:val="right"/>"#), "{line}");
    assert_eq!(property(line, "w:left").parse(), Ok(inset), "{line}");
}

#[test]
fn the_line_above_footnotes_is_words_own_length_where_widths_differ() {
    let styles = "page.wide { page-size: 297mm 210mm; }\n\
                  heading { break-before: page(wide); }\n";
    let text = "A period.#footnote[Galileo noticed it.]\n\n= Wide\n\nText.\n";
    let (parts, messages) = compile(&world(styles, text));
    let line = separator(&parts);
    assert_eq!(property(line, "w:right"), "0", "{line} {messages:?}");
}

#[test]
fn the_line_above_footnotes_reads_lines_only_the_document_says() {
    // Notes set as the body is take their lines from the document's
    // defaults, no style saying how high they are.
    let styles = "doc, paragraph, footnote paragraph { leading: 5pt; }\n\
                  footnote { baseline-shift: 0pt; }\n\
                  footnote > paragraph { font-size: 11pt; }\n";
    let text = "A period.#footnote[Galileo noticed it.]\n";
    let (parts, _) = compile(&world(styles, text));
    let xml = part(&parts, "word/styles.xml");
    let at = xml.find(r#"w:styleId="FootnoteText""#).unwrap();
    let style = &xml[at..at + xml[at..].find("</w:style>").unwrap()];
    assert!(!style.contains("w:line="), "{style}");
    // 9pt less the leading of 5pt.
    let line = separator(&parts);
    assert_eq!(room(line), 80, "{line}");
}

/// A display formula in a footnote has the size of the note's text in Word
/// too, not that of its mark (D-1994-1).
#[test]
fn a_display_in_a_footnote_has_the_size_of_its_text() {
    let world = world(
        "doc { font-size: 10pt; }\n",
        "Text.#footnote[Note $a$.\n\n$ b = c $]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // The display is in a variant of the style of the notes' text, whose size
    // the formulas take, with only lines of its own (D-1993-1).
    let xml = part(&parts, "word/footnotes.xml");
    for style in ["FootnoteText", "FootnoteText2"] {
        let named = format!("<w:pStyle w:val=\"{style}\"/>");
        assert_eq!(xml.matches(&named).count(), 1, "{xml}");
    }
    let runs: Vec<&str> = xml
        .split("<m:r>")
        .skip(1)
        .map(|run| &run[..run.find("</m:r>").unwrap()])
        .collect();
    assert_eq!(runs.len(), 4, "{xml}");
    assert!(runs.iter().all(|run| !run.contains("<w:sz ")), "{xml}");
    let styles = part(&parts, "word/styles.xml");
    let style = &styles[styles.find("w:styleId=\"FootnoteText\"").unwrap()..];
    let style = &style[..style.find("</w:style>").unwrap()];
    assert!(style.contains("<w:sz w:val=\"16\"/>"), "{style}");
}

/// Past 3999, where Word's roman numerals go on (`mmmm`), Folio writes
/// digits, and so does the Word file (#2163).
#[test]
fn a_roman_footnote_number_past_3999_is_digits() {
    let world = world(
        "footnote { numbering: \"i\"; }\n",
        "#for i in range(4001) [A.#footnote[B.] ]\n",
    );
    let (parts, _) = compile(&world);
    let document = part(&parts, "word/document.xml");
    let custom = |id: u32, mark: &str| {
        document.contains(&format!(
            r#"<w:footnoteReference w:customMarkFollows="1" w:id="{id}"/><w:t xml:space="preserve">{mark}</w:t>"#
        ))
    };
    assert_eq!(document.matches("w:customMarkFollows").count(), 2);
    assert!(custom(4000, "4000") && custom(4001, "4001"));
}
