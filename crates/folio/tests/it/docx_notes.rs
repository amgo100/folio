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
    // An anchored text box at the anchor, level with its line, beside the
    // body in the margin column: 6mm right of the body's 135mm.
    let anchor = document.find("<wp:anchor").expect(document);
    assert!(document.find("Beside the text.").unwrap() < anchor);
    assert!(anchor < document.find("More text.").unwrap());
    assert!(
        document.contains(
            r#"<wp:positionH relativeFrom="margin"><wp:posOffset>5076000</wp:posOffset></wp:positionH><wp:positionV relativeFrom="line"><wp:posOffset>0</wp:posOffset></wp:positionV><wp:extent cx="1440000""#
        ),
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
fn margin_notes_on_mirrored_pages_stand_where_layout_sets_them() {
    let world = world(
        "page { sides: two; margin-inner: 20mm; }\n",
        "Beside the text.#sidenote[In the margin.]\n",
    );
    let (parts, _) = compile(&world);
    let document = part(&parts, "word/document.xml");
    // From the page's edge: the 20mm inner margin, the 135mm body and the
    // 6mm gap.
    assert!(
        document.contains(
            r#"<wp:positionH relativeFrom="page"><wp:posOffset>5796000</wp:posOffset></wp:positionH>"#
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
