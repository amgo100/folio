//! DOCX sections (SPEC §11.2, §7.1, §7.8): each page master a Word
//! section with its page size, orientation and margins; headers and
//! footers from `page header` and `page footer`, with `page-number()` a
//! `PAGE` field and running marks `STYLEREF` fields; the first page's
//! and even pages' own where the document has them; named masters and
//! odd-page breaks starting sections.

use std::io::{Cursor, Read};

use folio::{Name, Target, World};

fn world(styles: &str, text: &str) -> World {
    let manifest = "[components]\nexam = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.notes]\ntargets = [\"docx\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            &format!(
                "doc {{ font: \"Source Serif 4\"; font-size: 11pt; }}\n\
                 page {{ page-size: A5; margin-top: 20mm; margin-bottom: 20mm; \
                 margin-inner: 25mm; margin-outer: 15mm; }}\n{styles}"
            ),
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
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

/// The `w:sectPr` elements of the document, in order.
fn sections(document: &str) -> Vec<&str> {
    document
        .match_indices("<w:sectPr>")
        .map(|(at, _)| {
            let end = document[at..].find("</w:sectPr>").unwrap() + at;
            &document[at..end]
        })
        .collect()
}

/// The part a section's reference of `kind` (`headerReference` or
/// `footerReference`) and `type` names.
fn referenced<'a>(parts: &'a [(String, String)], section: &str, kind: &str, ty: &str) -> &'a str {
    let at = section
        .find(&format!("<w:{kind} w:type=\"{ty}\" r:id=\""))
        .unwrap_or_else(|| panic!("no {ty} {kind} in {section}"));
    let rest = &section[at..];
    let id = rest
        .split("r:id=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let rels = part(parts, "word/_rels/document.xml.rels");
    let rel = rels
        .split("<Relationship ")
        .find(|r| r.contains(&format!("Id=\"{id}\"")))
        .unwrap();
    let target = rel
        .split("Target=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    part(parts, &format!("word/{target}"))
}

const BODY: &str = "#doc(title: [Waves])\n\n= Waves\n\nA wave transfers energy.\n\n\
                    #figure(class: \"wide\")[A wide table.]\n\nMore text.\n";

#[test]
fn a_document_without_furniture_is_one_section_without_parts() {
    let world = world("", BODY);
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let document = part(&parts, "word/document.xml");
    let found = sections(document);
    assert_eq!(found.len(), 1, "{document}");
    // A5 with its margins: 25mm inner on the left, 15mm outer on the
    // right.
    assert!(
        found[0].contains(r#"<w:pgSz w:w="8391" w:h="11906"/>"#),
        "{}",
        found[0]
    );
    assert!(found[0].contains(r#"w:left="1417""#), "{}", found[0]);
    assert!(found[0].contains(r#"w:right="850""#), "{}", found[0]);
    assert!(!found[0].contains("Reference"), "{}", found[0]);
    assert!(!parts.iter().any(|(n, _)| n.contains("header")));
    let settings = part(&parts, "word/settings.xml");
    assert!(!settings.contains("mirrorMargins"), "{settings}");
    assert!(!settings.contains("evenAndOddHeaders"), "{settings}");
}

#[test]
fn page_count_is_a_numpages_field() {
    let world = world(
        "page footer { content: \"Page \" page-number() \" of \" page-count(); }\n",
        BODY,
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let document = part(&parts, "word/document.xml");
    let found = sections(document);
    let footer = referenced(&parts, found[0], "footerReference", "default");
    assert!(footer.contains("> PAGE <"), "{footer}");
    assert!(footer.contains("> NUMPAGES <"), "{footer}");
    assert!(footer.contains(">1<"), "{footer}");
    assert!(footer.contains("> of <"), "{footer}");
}

#[test]
fn headers_and_footers_are_parts_with_page_fields() {
    let world = world(
        "page header { content: \"Waves\"; font-size: 8pt; align: end; }\n\
         page footer { content: \"Page \" page-number(); align: center; }\n",
        BODY,
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let document = part(&parts, "word/document.xml");
    let found = sections(document);
    assert_eq!(found.len(), 1, "{document}");
    let header = referenced(&parts, found[0], "headerReference", "default");
    assert!(header.contains("<w:hdr "), "{header}");
    assert!(header.contains(">Waves<"), "{header}");
    assert!(header.contains(r#"<w:pStyle w:val="Header"/>"#), "{header}");
    let footer = referenced(&parts, found[0], "footerReference", "default");
    assert!(footer.contains("<w:ftr "), "{footer}");
    assert!(footer.contains(">Page <"), "{footer}");
    assert!(footer.contains("> PAGE <"), "{footer}");
    // The header's look is its style's: 8pt, at the end of the line.
    let styles = part(&parts, "word/styles.xml");
    let header_style = styles
        .split("<w:style ")
        .find(|s| s.contains(r#"w:styleId="Header""#))
        .unwrap();
    assert!(
        header_style.contains(r#"<w:sz w:val="16"/>"#),
        "{header_style}"
    );
    assert!(
        header_style.contains(r#"<w:jc w:val="right"/>"#),
        "{header_style}"
    );
    // A one-sided document has neither a first page's nor even pages'
    // headers of their own.
    assert!(!found[0].contains("titlePg"), "{}", found[0]);
    assert!(!found[0].contains(r#"w:type="even""#), "{}", found[0]);
    let types = part(&parts, "[Content_Types].xml");
    assert!(
        types.contains("wordprocessingml.header+xml")
            && types.contains("wordprocessingml.footer+xml"),
        "{types}"
    );
}

#[test]
fn the_first_page_and_even_pages_have_their_own() {
    let world = world(
        "page { sides: two; }\n\
         page header { content: \"Waves\"; align: end; }\n\
         page:left header { align: start; }\n\
         page:first header { content: none; }\n",
        BODY,
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let document = part(&parts, "word/document.xml");
    let found = sections(document);
    assert!(found[0].contains("<w:titlePg/>"), "{}", found[0]);
    let first = referenced(&parts, found[0], "headerReference", "first");
    assert!(!first.contains("Waves"), "{first}");
    let odd = referenced(&parts, found[0], "headerReference", "default");
    let even = referenced(&parts, found[0], "headerReference", "even");
    assert!(odd.contains(">Waves<") && even.contains(">Waves<"));
    // Odd and even pages' headers look otherwise: two styles.
    assert!(odd.contains(r#"w:val="Header""#), "{odd}");
    assert!(even.contains(r#"w:val="Header2""#), "{even}");
    let settings = part(&parts, "word/settings.xml");
    assert!(settings.contains("<w:mirrorMargins/>"), "{settings}");
    assert!(settings.contains("<w:evenAndOddHeaders/>"), "{settings}");
    // A footer that shows nothing is a part all the same, so that no
    // section takes another's.
    let footer = referenced(&parts, found[0], "footerReference", "default");
    assert!(footer.contains("<w:p/>"), "{footer}");
}

#[test]
fn a_named_master_is_a_section_of_its_own() {
    let world = world(
        "page.landscape { page-size: A5 landscape; margin-top: 10mm; }\n\
         figure.wide { break-before: page(landscape); }\n\
         page footer { content: page-number(); }\n",
        BODY,
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let document = part(&parts, "word/document.xml");
    let found = sections(document);
    assert_eq!(found.len(), 3, "{document}");
    // The landscape section ends at the figure's paragraph, and the one
    // before it at the paragraph before.
    let paragraph = |text: &str| {
        let at = document.find(text).unwrap();
        &document[document[..at].rfind("<w:p>").unwrap()..at]
    };
    assert!(
        paragraph("A wide table.").contains("landscape"),
        "{document}"
    );
    assert!(
        paragraph("A wave transfers").contains("<w:sectPr>"),
        "{document}"
    );
    assert!(
        !paragraph("More text.").contains("<w:sectPr>"),
        "{document}"
    );
    assert!(
        found[1].contains(r#"<w:pgSz w:w="11906" w:h="8391" w:orient="landscape"/>"#),
        "{}",
        found[1]
    );
    assert!(found[1].contains(r#"w:top="567""#), "{}", found[1]);
    assert!(
        found[1].contains(r#"<w:type w:val="nextPage"/>"#),
        "{}",
        found[1]
    );
    // After it, the document's own master again.
    assert!(
        found[2].contains(r#"<w:pgSz w:w="8391" w:h="11906"/>"#),
        "{}",
        found[2]
    );
    // Every section names the one footer part.
    let footers: Vec<&str> = found
        .iter()
        .map(|s| referenced(&parts, s, "footerReference", "default"))
        .collect();
    assert!(footers.iter().all(|f| *f == footers[0]));
    assert_eq!(
        parts.iter().filter(|(n, _)| n.contains("footer")).count(),
        1
    );
}

#[test]
fn consecutive_blocks_of_one_master_share_a_section() {
    let world = world(
        "page.landscape { page-size: A5 landscape; }\n\
         figure.wide { break-before: page(landscape); }\n",
        "Before.\n\n#figure(class: \"wide\")[One.]\n\n#figure(class: \"wide\")[Two.]\n\nAfter.\n",
    );
    let (parts, _) = compile(&world);
    let found = sections(part(&parts, "word/document.xml"));
    assert_eq!(found.len(), 3, "{found:?}");
}

#[test]
fn an_odd_page_break_starts_a_section_on_an_odd_page() {
    let world = world(
        "heading.part { break-before: odd-page; }\n",
        "Before.\n\n#heading(class: \"part\")[Part two]\n\nAfter.\n",
    );
    let (parts, _) = compile(&world);
    let found = sections(part(&parts, "word/document.xml"));
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(
        found[1].contains(r#"<w:type w:val="oddPage"/>"#),
        "{}",
        found[1]
    );
}

#[test]
fn running_marks_are_style_references() {
    let world = world(
        "page header { content: first-mark(heading) \" | \" last-mark(heading); }\n",
        "= One\n\nText.\n\n= Two\n\nText.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let found = sections(part(&parts, "word/document.xml"));
    let header = referenced(&parts, found[0], "headerReference", "default");
    assert!(
        header.contains(r#"> STYLEREF &quot;heading 1&quot; <"#),
        "{header}"
    );
    assert!(
        header.contains(r#"> STYLEREF &quot;heading 1&quot; \l <"#),
        "{header}"
    );
    // The cached result is the first mark's text.
    assert!(header.contains(">One<"), "{header}");
}

#[test]
fn a_running_marks_result_reads_the_formulas_of_its_heading() {
    // The cached result holds the heading as it reads, its formula as its
    // reading, so the header is right before Word updates the field
    // (#1031).
    let world = world(
        "page header { content: first-mark(heading); }\n",
        "= Motion with $v = u + a t$ today\n\nText.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let found = sections(part(&parts, "word/document.xml"));
    let header = referenced(&parts, found[0], "headerReference", "default");
    assert!(
        header.contains(r#"> STYLEREF &quot;heading 1&quot; <"#),
        "{header}"
    );
    let result = header
        .split(r#"<w:fldChar w:fldCharType="separate"/>"#)
        .nth(1)
        .and_then(|r| r.split(r#"<w:fldChar w:fldCharType="end"/>"#).next())
        .unwrap_or_else(|| panic!("a cached result: {header}"));
    let text: String = result
        .split("<w:t xml:space=\"preserve\">")
        .skip(1)
        .filter_map(|t| t.split("</w:t>").next())
        .collect();
    assert_eq!(text, "Motion with v = u + a t today");
}

#[test]
fn a_running_mark_no_style_picks_out_is_left_out() {
    // A level-1 heading that sets no mark shares the style of those that
    // do, so Word could not tell them apart.
    let world = world(
        "heading.quiet { running-mark: false; }\n\
         page header { content: \"Notes \" first-mark(heading); }\n",
        "= One\n\n#heading(class: \"quiet\")[Two]\n\nText.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let found = sections(part(&parts, "word/document.xml"));
    let header = referenced(&parts, found[0], "headerReference", "default");
    assert!(!header.contains("STYLEREF"), "{header}");
    assert!(header.contains(">Notes<"), "{header}");
}

#[test]
fn components_furniture_is_left_out_with_a_warning() {
    let world = world(
        "page footer { content: \"Page \" page-number() \"\u{2003}\" turn-over(); }\n",
        "#question[What is a wave?]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(
        messages
            .iter()
            .any(|m| m.contains("page furniture of components")),
        "{messages:?}"
    );
    let found = sections(part(&parts, "word/document.xml"));
    let footer = referenced(&parts, found[0], "footerReference", "default");
    assert!(footer.contains("> PAGE <"), "{footer}");
    // The separator before what is left out is not printed at the edge.
    assert!(!footer.contains('\u{2003}'), "{footer}");
}

#[test]
fn furniture_keeps_its_look_beside_an_export_name_of_its_name() {
    let world = world(
        "list { export-name: \"Footer\"; font-size: 14pt; }\n\
         page footer { content: page-number(); font-size: 8pt; }\n",
        "- An item.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let found = sections(part(&parts, "word/document.xml"));
    let footer = referenced(&parts, found[0], "footerReference", "default");
    let id = footer
        .split("<w:pStyle w:val=\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    let styles = part(&parts, "word/styles.xml");
    let style = styles
        .split("<w:style ")
        .find(|s| s.contains(&format!("w:styleId=\"{id}\"")))
        .unwrap();
    assert!(style.contains(r#"<w:sz w:val="16"/>"#), "{style}");
}

#[test]
fn a_named_masters_trailers_stand_at_its_own_margin() {
    let world = world(
        "page.landscape { page-size: A5 landscape; }\n\
         question { break-before: page(landscape); }\n",
        "Before.\n\n\
         #question[Waves.\n\n#part(marks: 2)[State what a wave transfers.]]\n\nAfter.\n",
    );
    let (parts, _) = compile(&world);
    let document = part(&parts, "word/document.xml");
    // The question is a table (its template places a `grid`, SPEC §5.3)
    // and its part a numbered paragraph in its body's cell (SPEC §13.1),
    // so the part's marks stand at the end of that cell, whose columns
    // layout sizes in the landscape master's body.
    assert!(
        document.contains(r#"<w:tab w:val="right" w:pos="9184"/>"#),
        "{document}"
    );
}
