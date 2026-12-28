//! DOCX sections (SPEC §11.2, §7.1, §7.8): each page master a Word
//! section with its page size, orientation and margins; headers and
//! footers from `page header` and `page footer`, with `page-number()` a
//! `PAGE` field and running marks `STYLEREF` fields; the first page's
//! and even pages' own where the document has them; named masters and
//! odd-page breaks starting sections.

use folio::{BuildKey, Name, ReportItem, Target, World};

use super::support::{compile_docx as compile, part, sections};

fn world(styles: &str, text: &str) -> World {
    let manifest = "[components]\nexam = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.notes]\ntargets = [\"docx\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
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
fn turn_over_is_a_field_of_the_page_s_side_and_the_last_page() {
    let footers = |styles: &str, text: &str| {
        let mut world = world(styles, text);
        world.set_office_mode(folio::OfficeMode::Editable);
        let (parts, messages) = compile(&world);
        assert!(
            !(messages.iter()).any(|m| m.contains("page furniture of components")),
            "{messages:?}"
        );
        let found = sections(part(&parts, "word/document.xml"));
        (found.iter())
            .map(|section| {
                ["default", "even", "first"].map(|ty| {
                    let has = section.contains(&format!("<w:footerReference w:type=\"{ty}\""));
                    has.then(|| {
                        printed(referenced(&parts, section, "footerReference", ty))
                            .replace("&quot;", "\"")
                            .replace("&lt;", "<")
                            .replace("{}", "")
                    })
                })
            })
            .collect::<Vec<_>>()
    };
    let turn = "page footer { content: turn-over(); }\n";
    let two_pages = "#question[A]\n\n= Data\n\nB\n";
    let text = "#question[What is a wave?]\n";
    // One footer for both sides: the inner field asks for the last page.
    let both = footers(turn, text)[0].clone();
    assert_eq!(
        both,
        [
            Some(
                "{IF}{PAGE}{=}{= 2 * INT(}{PAGE}{/ 2)}{\"\"}{IF}{PAGE}{<}{NUMPAGES}\
                 {\"Turn over\" \"\"}"
                    .to_owned()
            ),
            None,
            None
        ]
    );
    // Footers of their own for the sides: only the right-hand one has it.
    let two = footers(&format!("page {{ sides: two; }}\n{turn}"), text)[0].clone();
    let one_side = "{IF}{PAGE}{<}{NUMPAGES}{\"Turn over\" \"\"}";
    assert_eq!(two[0].as_deref(), Some(one_side));
    assert_eq!(two[1].as_deref().unwrap_or_default(), "");
    // Its result is that of the first page, in the document's language.
    let long = format!(
        "doc {{ lang: \"pl\"; }}\nheading {{ break-before: page; }}\npage {{ sides: two; }}\n{turn}"
    );
    let polish = footers(&long, two_pages)[0].clone();
    assert_eq!(
        polish[0].as_deref(),
        Some("{IF}{PAGE}{<}{NUMPAGES}{\"Proszę odwrócić kartkę\" \"\"}Proszę odwrócić kartkę")
    );
    // The blank page that pads a document is no page to turn to.
    let padded = format!("page {{ sides: two; page-count-multiple: 2; }}\n{turn}");
    assert_eq!(footers(&padded, text)[0][0].as_deref(), Some(one_side));
    // Roman numbers are compared as numbers, and a first page that is not
    // counted is.
    let roman = footers(
        &format!("page {{ page-numbering: \"i\"; sides: two; }}\n{turn}"),
        text,
    );
    assert!(
        roman[0][0]
            .as_deref()
            .unwrap()
            .contains("{PAGE \\* Arabic}")
    );
    let cover = footers(
        &format!("page {{ sides: one; }}\npage:first {{ page-numbering: none; }}\n{turn}"),
        two_pages,
    );
    let main = cover[0][0].clone().unwrap();
    assert!(main.contains("{=}{PAGE}{+ 1}{<}{NUMPAGES}"), "{main}");
}

#[test]
fn turn_over_is_left_out_where_word_cannot_tell_the_page() {
    // A section that starts on an odd page may add a blank page, which
    // Word's count of the pages leaves out.
    let mut world = world(
        "page footer { content: \"Exam \" turn-over(); }\nheading { break-before: odd-page; }\n",
        "#question[A]\n\n= Data\n\nB\n",
    );
    world.set_office_mode(folio::OfficeMode::Editable);
    let (parts, messages) = compile(&world);
    assert!(
        (messages.iter()).any(|m| m.contains("page furniture of components")),
        "{messages:?}"
    );
    let found = sections(part(&parts, "word/document.xml"));
    let footer = referenced(&parts, found[0], "footerReference", "default");
    assert_eq!(printed(footer), "Exam");
}

#[test]
fn components_furniture_is_left_out_with_a_warning() {
    let world = world(
        "page footer { content: \"Page \" page-number() \"\u{2003}\" continuation-note(); }\n",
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

/// What the export report says of the notes build, as (kind, property,
/// element): `omitted` for what Word leaves out, `direct` for direct
/// formatting.
fn report(world: &World) -> Vec<(&'static str, String, String)> {
    let key = BuildKey {
        variant: Some(Name::new("notes").unwrap()),
        version: None,
        target: Target::Docx,
    };
    let reports = folio::export_report(world, [key]).unwrap();
    let mut found: Vec<_> = reports[0]
        .items
        .iter()
        .filter_map(|item| match &item.item {
            ReportItem::Unsupported {
                property, element, ..
            } => Some(("omitted", property.clone(), element.clone())),
            ReportItem::Direct {
                property, element, ..
            } => Some(("direct", property.clone(), element.clone())),
            _ => None,
        })
        .collect();
    found.sort();
    found
}

const ITEMS: &str = "page header start { content: \"Physics\"; }\n\
                     page header center { content: field(doc.title); }\n\
                     page header end { content: \"Page \" page-number(); }\n";

/// A header's items are one paragraph, the centre and the end after
/// Word's alignment tabs, which the items' own `content` replaces the
/// header's (D-1331-1).
#[test]
fn a_header_s_items_are_one_line_with_alignment_tabs() {
    let world = world(
        &format!("page header {{ content: \"Left out\"; }}\n{ITEMS}"),
        "#doc(title: [Forces], subject: \"Mechanics\")\n\nSome text.\n",
    );
    let (parts, _) = compile(&world);
    let found = sections(part(&parts, "word/document.xml"));
    let header = referenced(&parts, found[0], "headerReference", "default");
    assert_eq!(
        header.matches("<w:p>").count() + header.matches("<w:p ").count(),
        1,
        "{header}"
    );
    let physics = header.find(">Physics<").expect(header);
    let center = header
        .find(r#"<w:ptab w:relativeTo="margin" w:alignment="center""#)
        .expect(header);
    let title = header.find("> TITLE <").expect(header);
    let end = header
        .find(r#"<w:ptab w:relativeTo="margin" w:alignment="right""#)
        .expect(header);
    let page = header.find("> PAGE <").expect(header);
    assert!(
        physics < center && center < title && title < end && end < page,
        "{header}"
    );
    // The title's field holds Folio's text of it.
    assert!(header.contains(">Forces<"), "{header}");
    assert!(!header.contains("Left out"), "{header}");
}

/// The subject is Word's `SUBJECT` field; any other field is its text.
#[test]
fn the_subject_is_a_field_of_its_own() {
    let world = world(
        "page footer { content: field(doc.subject) \" \u{2013} \" field(doc.title); }\n",
        "#doc(title: [Forces], subject: \"Mechanics\")\n\nSome text.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let found = sections(part(&parts, "word/document.xml"));
    let footer = referenced(&parts, found[0], "footerReference", "default");
    assert!(footer.contains("> SUBJECT <"), "{footer}");
    assert!(footer.contains(">Mechanics<"), "{footer}");
    assert!(footer.contains("> TITLE <"), "{footer}");
    assert!(!footer.contains("<w:ptab"), "{footer}");
}

/// An item that prints nothing still holds its place, and an empty end
/// leaves no tab behind.
#[test]
fn items_keep_their_places() {
    let world = world(
        "page header end { content: \"Page \" page-number(); }\n\
         page footer center { content: \"Draft\"; }\n",
        BODY,
    );
    let (parts, _) = compile(&world);
    let found = sections(part(&parts, "word/document.xml"));
    let header = referenced(&parts, found[0], "headerReference", "default");
    assert_eq!(header.matches("<w:ptab").count(), 2, "{header}");
    assert!(header.contains(r#"w:alignment="right""#), "{header}");
    let footer = referenced(&parts, found[0], "footerReference", "default");
    assert_eq!(footer.matches("<w:ptab").count(), 1, "{footer}");
    assert!(footer.contains(r#"w:alignment="center""#), "{footer}");
}

/// A piece is a run of a character style named by its export name, or its
/// class, with its border as the run's; what Word's run border cannot
/// draw is in the export report (D-1331-1).
#[test]
fn a_piece_is_a_character_style_with_a_border() {
    let world = world(
        "page header end { content: piece(\"TEACHER COPY\", class: \"stamp\"); }\n\
         page header piece.stamp { border: 0.5pt solid #cc0000; padding: 2pt 3pt; \
         border-radius: 2pt; color: #cc0000; font-weight: bold; }\n\
         page footer { content: piece(\"DRAFT\", class: \"draft\"); }\n\
         page footer piece.draft { export-name: \"Draft mark\"; background: #eeeeee; }\n",
        BODY,
    );
    let (parts, _) = compile(&world);
    let styles = part(&parts, "word/styles.xml");
    let stamp = styles
        .split("<w:style ")
        .find(|s| s.contains(r#"<w:name w:val="stamp"/>"#))
        .unwrap_or_else(|| panic!("no stamp style in {styles}"));
    assert!(stamp.contains(r#"w:type="character""#), "{stamp}");
    assert!(
        stamp.contains(r#"<w:bdr w:val="single" w:sz="4" w:space="3" w:color="CC0000"/>"#),
        "{stamp}"
    );
    assert!(stamp.contains("<w:b/>"), "{stamp}");
    assert!(stamp.contains(r#"<w:color w:val="CC0000"/>"#), "{stamp}");
    assert!(
        styles.contains(r#"<w:name w:val="Draft mark"/>"#),
        "{styles}"
    );
    let found = sections(part(&parts, "word/document.xml"));
    let header = referenced(&parts, found[0], "headerReference", "default");
    assert!(header.contains("<w:rStyle w:val="), "{header}");
    assert!(header.contains(">TEACHER COPY<"), "{header}");
    // The border is the style's, not the run's own.
    assert!(!header.contains("<w:bdr"), "{header}");
    let report = report(&world);
    for (property, element) in [
        ("background", "page footer piece"),
        ("border-radius", "page header end piece"),
        ("padding", "page header end piece"),
    ] {
        assert!(
            report.contains(&("omitted", property.into(), element.into())),
            "{property} of {element}: {report:?}"
        );
    }
}

/// An item's look beyond its header's is direct formatting the export
/// report lists, and its fields take it too.
#[test]
fn an_item_s_own_look_is_direct_formatting() {
    let world = world(
        "page header end { content: \"Page \" page-number(); color: #336699; }\n",
        BODY,
    );
    let (parts, _) = compile(&world);
    let found = sections(part(&parts, "word/document.xml"));
    let header = referenced(&parts, found[0], "headerReference", "default");
    assert!(
        header.matches(r#"<w:color w:val="336699"/>"#).count() >= 2,
        "{header}"
    );
    let report = report(&world);
    assert!(
        report.contains(&("direct", "color".into(), "page header end".into())),
        "{report:?}"
    );
}

/// A running mark after text in an item stands where the item prints it,
/// in the item's look, and the item keeps its header's look.
#[test]
fn an_item_keeps_its_header_s_look_and_its_marks() {
    let world = world(
        "page header { color: #666666; font-weight: bold; }\n\
         page header start { content: \"Physics\"; }\n\
         page header end { content: \"By \" field(doc.title) \" \u{2013} \" last-mark(section); \
         color: #336699; }\n",
        "#doc(title: [Forces])\n\n= Waves\n\nSome text.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let found = sections(part(&parts, "word/document.xml"));
    let header = referenced(&parts, found[0], "headerReference", "default");
    // Nothing undoes the header style's colour and weight.
    assert!(!header.contains("000000"), "{header}");
    assert!(!header.contains(r#"<w:b w:val="0"/>"#), "{header}");
    let title = header.find("> TITLE <").expect(header);
    let mark = header.find("STYLEREF").expect(header);
    assert!(title < mark, "{header}");
    // The mark's field runs in the item's colour.
    let field = &header[mark.saturating_sub(200)..mark];
    assert!(field.contains("336699"), "{header}");
}

/// Masters whose items print alike but look different keep their own
/// looks.
#[test]
fn left_and_right_items_keep_their_own_looks() {
    let world = world(
        "page { sides: two; }\n\
         page header end { content: \"Page \" page-number(); }\n\
         page:left header end { color: #cc0000; }\n",
        &format!("{BODY}\n#pagebreak()\n\nMore.\n"),
    );
    let (parts, _) = compile(&world);
    let found = sections(part(&parts, "word/document.xml"));
    let right = referenced(&parts, found[0], "headerReference", "default");
    let left = referenced(&parts, found[0], "headerReference", "even");
    assert!(!right.contains("CC0000"), "{right}");
    assert!(left.contains("CC0000"), "{left}");
}

/// A Word handout, whose pages show slides, leaves out the deck's section
/// number and a slide's fields, and the export report lists them
/// (D-1638-1, D-1638-2).
#[test]
fn a_handout_leaves_out_deck_furniture() {
    let world = world(
        "doc { presentation: handout; }\n\
         page footer { content: \"Part \" section-number() \" \" field(slide.eyebrow); }\n",
        "= Forces\n\n#slide(eyebrow: [Worked example])[Alpha.]\n",
    );
    let (_, messages) = compile(&world);
    assert!(
        !messages.iter().any(|m| m.contains("error")),
        "{messages:?}"
    );
    let report = report(&world);
    for property in ["section-number", "field"] {
        assert!(
            report
                .iter()
                .any(|(kind, p, _)| *kind == "omitted" && p == property),
            "{property}: {report:?}"
        );
    }
}

/// A header prints what the document says of itself as text (D-2053-1).
#[test]
fn a_header_prints_the_document_s_own_fields() {
    let world = world(
        "page header { content: field(doc.course) \" \" field(doc.kind); }\n",
        &format!("#doc(kind: \"Worksheet\", course: [Physics A])\n\n{BODY}"),
    );
    let (parts, messages) = compile(&world);
    assert!(
        !messages.iter().any(|m| m.contains("field")),
        "{messages:?}"
    );
    let found = sections(part(&parts, "word/document.xml"));
    let header = referenced(&parts, found[0], "headerReference", "default");
    assert!(header.contains("Physics A"), "{header}");
    assert!(header.contains("Worksheet"), "{header}");
}

/// The graphic primitives of a header are small pictures in its line, one
/// in a piece within the piece's border (D-2058-2).
#[test]
fn a_header_s_drawings_are_pictures_in_its_line() {
    let world = world(
        "page header start { content: shape(circle((0, 0), 0.5)) \" Physics\"; }\n\
         page header end { content: piece(path((0, 0), (1, 1)) \" Quiz\", class: \"chip\"); }\n\
         page header piece.chip { border: 1pt solid #000000; }\n",
        BODY,
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let found = sections(part(&parts, "word/document.xml"));
    let header = referenced(&parts, found[0], "headerReference", "default");
    let at = |what: &str| {
        header
            .find(what)
            .unwrap_or_else(|| panic!("{what}: {header}"))
    };
    let pictures: Vec<usize> = header
        .match_indices("<w:drawing>")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(pictures.len(), 2, "{header}");
    assert!(pictures[0] < at("> Physics<"), "{header}");
    assert!(at("> Physics<") < pictures[1] && pictures[1] < at("> Quiz<"));
    let before = |i: usize| &header[header[..i].rfind("<w:r>").unwrap()..i];
    assert!(before(pictures[1]).contains("<w:bdr "), "{header}");
    assert!(
        !report(&world).iter().any(|(_, p, _)| p == "drawing"),
        "{:?}",
        report(&world)
    );
}

/// A header widened over the margin column reaches past the text by a
/// negative indent on the column's side, on the other side on left-hand
/// pages, with tab stops at its own middle and end; one on a page without a
/// column is as wide as the text (D-2051-2).
#[test]
fn a_widened_header_reaches_past_the_text() {
    let widened = "page header { extend: outer; }\n\
                   page header start { content: \"Physics\"; }\n\
                   page header end { content: \"Quiz\"; }\n";
    let column = "margin-outer: 60mm; margin-column: outer, width 40mm, gap 5mm;";
    let header = |style: &str, kind: &str| {
        let world = world(style, BODY);
        assert!(!report(&world).iter().any(|(_, p, _)| p == "extend"));
        let (parts, _) = compile(&world);
        let found = sections(part(&parts, "word/document.xml"));
        let header = referenced(&parts, found[0], "headerReference", kind).to_owned();
        let ind = header
            .split("<w:ind ")
            .nth(1)
            .map_or("", |own| &own[..own.find("/>").unwrap()]);
        let ind = ind.to_owned();
        (header, ind)
    };
    // 45 mm in twentieths of a point.
    let one = format!("page {{ {column} }}\n{widened}");
    let (text, style) = header(&one, "default");
    assert!(style.contains("w:right=\"-2551\""), "{style}");
    assert!(!style.contains("w:left=\"-"), "{style}");
    // Nothing in the middle, so one stop, 45 mm past the text's own end.
    assert_eq!(text.matches("<w:tab/>").count(), 1, "{text}");
    assert_eq!(text.matches("<w:tab w:val=\"right\"").count(), 1, "{text}");
    assert!(!text.contains("w:ptab"), "{text}");
    let middle = format!("{one}page header center {{ content: \"Unit 4\"; }}\n");
    let (text, _) = header(&middle, "default");
    assert_eq!(text.matches("<w:tab/>").count(), 2, "{text}");
    let stop = |kind: &str| -> i32 {
        let at = format!("<w:tab w:val=\"{kind}\" w:pos=\"");
        let own = text.split(&at).nth(1).unwrap();
        own[..own.find('"').unwrap()].parse().unwrap()
    };
    assert!((stop("center") * 2 - stop("right")).abs() <= 1, "{text}");

    let two = format!("page {{ sides: two; {column} }}\n{widened}");
    let (_, style) = header(&two, "default");
    assert!(style.contains("w:right=\"-2551\""), "{style}");
    let (_, style) = header(&two, "even");
    assert!(style.contains("w:left=\"-2551\""), "{style}");
    assert!(!style.contains("w:right=\"-"), "{style}");

    let (text, style) = header(widened, "default");
    assert!(!style.contains("=\"-"), "{style}");
    assert!(
        text.contains("w:ptab") && !text.contains("<w:tab"),
        "{text}"
    );

    // A first page that only widens its header has one of its own.
    let first = format!(
        "page {{ {column} }}\npage header {{ content: \"Physics\"; }}\n\
         page:first header {{ extend: outer; }}\n"
    );
    let (_, style) = header(&first, "first");
    assert!(style.contains("w:right=\"-2551\""), "{style}");
    // So has one whose page has no column to reach over.
    let bare = format!("{one}page:first {{ margin-column: none; }}\n");
    let (_, style) = header(&bare, "first");
    assert!(style.is_empty(), "{style}");

    // Word sets a first page with the margins of the others, so its header
    // ends where Folio's does, measured from them: 40 mm less 5 mm.
    let other = format!("page {{ margin-outer: 20mm; }}\npage:first {{ {column} }}\n{widened}");
    let (text, ind) = header(&other, "first");
    let end = 1_134 - (60 - 45) * 567 / 10;
    let own = ind.split("w:right=\"-").nth(1).unwrap();
    let own: i32 = own[..own.find('"').unwrap()].parse().unwrap();
    assert!((own - end).abs() <= 1, "{ind}: {text}");
}

/// A header with a drawing taller than its text starts higher, so that it
/// ends above the text where the margin holds it (D-2058-2).
#[test]
fn a_header_with_a_tall_drawing_starts_higher() {
    let distance = |content: &str| -> u32 {
        let style =
            format!("page {{ margin-top: 25mm; }}\npage header {{ content: {content}; }}\n");
        let (parts, _) = compile(&world(&style, BODY));
        let document = part(&parts, "word/document.xml");
        let own = document.split("w:header=\"").nth(1).unwrap();
        own[..own.find('"').unwrap()].parse().unwrap()
    };
    let tall = distance("shape(circle((0, 0), 2.5)) \" Physics\"");
    assert!(tall < distance("\"Physics\""));
    // The margin is 1,417 twentieths of a point, the circle 5em of 11pt.
    assert!(tall + 1_100 <= 1_417, "{tall}");
    // Not one that fits in its text's line.
    let small = distance("shape(circle((0, 0), 0.3)) \" Physics\"");
    assert_eq!(small, distance("\"Physics\""));
    // Nor one the header does not print, since its items have `content`.
    let unused = "shape(circle((0, 0), 2.5)); } page header start { content: \"Physics\"";
    assert_eq!(small, distance(unused));
}

/// A first page whose header differs only in an item has a header of its
/// own.
#[test]
fn a_first_page_s_own_items_are_its_own_header() {
    let world = world(
        "page header start { content: \"Physics\"; }\n\
         page:first header start { content: \"Welcome\"; }\n",
        BODY,
    );
    let (parts, _) = compile(&world);
    let found = sections(part(&parts, "word/document.xml"));
    let first = referenced(&parts, found[0], "headerReference", "first");
    assert!(first.contains(">Welcome<"), "{first}");
    let rest = referenced(&parts, found[0], "headerReference", "default");
    assert!(rest.contains(">Physics<"), "{rest}");
}

/// The text of a header or footer part, each field as its instruction in
/// braces with its result.
fn printed(part: &str) -> String {
    let mut out = String::new();
    for piece in part.split('<').skip(1) {
        let (tag, text) = piece.split_once('>').unwrap_or((piece, ""));
        match tag.split(' ').next() {
            Some("w:instrText") => out.push_str(&format!("{{{}}}", text.trim())),
            Some("w:t") => out.push_str(text),
            _ => {}
        }
    }
    out
}

/// The `page-numbering` entries of the export report.
fn numbering_report(world: &World) -> Vec<String> {
    report(world)
        .into_iter()
        .filter(|(_, property, _)| {
            ["page-numbering", "page-count", "page-number"].contains(&&**property)
        })
        .map(|(kind, property, element)| format!("{kind} {property} {element}"))
        .collect()
}

const FOOTER: &str = "page footer { content: \"Page \" page-number() \" of \" page-count(); }\n";

/// Front pages are a section of Word's own roman numbers, and the body
/// after it starts at 1; references stay fields (D-881-1).
#[test]
fn front_pages_are_numbered_by_word() {
    let world = world(
        &format!(
            "{FOOTER}page.front {{ page-numbering: \"i\"; }}\n\
             section.front {{ break-before: page(front); }}\n"
        ),
        "#section(class: \"front\")[\n= Preface <preface>\n\nText.\n]\n\n\
         = Body <body>\n\nSee #ref(<preface>, form: \"page\") and #ref(<body>, form: \"page\").\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let document = part(&parts, "word/document.xml");
    let found = sections(document);
    assert_eq!(found.len(), 2, "{document}");
    assert!(
        found[0].contains(r#"<w:pgNumType w:fmt="lowerRoman"/>"#),
        "{}",
        found[0]
    );
    assert!(
        found[1].contains(r#"<w:pgNumType w:start="1"/>"#),
        "{}",
        found[1]
    );
    let footer = |at: usize| printed(referenced(&parts, found[at], "footerReference", "default"));
    assert_eq!(footer(0), r"Page {PAGE}i of {SECTIONPAGES \* roman}i");
    assert_eq!(footer(1), "Page {PAGE}1 of {SECTIONPAGES}1");
    let text = printed(document);
    assert!(
        text.contains(r"{PAGEREF preface \h \* MERGEFORMAT}i"),
        "{text}"
    );
    assert!(
        text.contains(r"{PAGEREF body \h \* MERGEFORMAT}1"),
        "{text}"
    );
    assert_eq!(numbering_report(&world), Vec::<String>::new());
}

/// A cover without a number is page 0 of its section, so that the page
/// after it is 1, and Word would count it, so the count is text.
#[test]
fn a_cover_without_a_number_prints_none() {
    let world = world(
        &format!(
            "{FOOTER}page:first {{ page-numbering: none; }}\nheading {{ break-before: page; }}\n"
        ),
        "= Cover <cover>\n\n= Body\n\n\
         See #ref(<cover>, form: \"page\").\n",
    );
    let (parts, messages) = compile(&world);
    assert_eq!(messages.len(), 1, "{messages:?}");
    let document = part(&parts, "word/document.xml");
    let found = sections(document);
    assert_eq!(found.len(), 1, "{document}");
    assert!(
        found[0].contains(r#"<w:pgNumType w:start="0"/>"#),
        "{}",
        found[0]
    );
    assert!(found[0].contains("<w:titlePg/>"), "{}", found[0]);
    let footer = |ty: &str| printed(referenced(&parts, found[0], "footerReference", ty));
    assert_eq!(footer("first"), "Page  of");
    assert_eq!(footer("default"), "Page {PAGE}1 of 1");
    // Word would give the cover a number.
    assert!(!printed(document).contains("PAGEREF"), "{document}");
    assert_eq!(numbering_report(&world), ["direct page-count page footer"]);
}

/// A first page numbered in another way than its section has its number as
/// text, as Word gives a section one format.
#[test]
fn a_first_page_of_another_numbering_has_its_number_as_text() {
    let world = world(
        &format!("{FOOTER}page:first {{ page-numbering: \"i\"; }}\n"),
        BODY,
    );
    let (parts, _) = compile(&world);
    let found = sections(part(&parts, "word/document.xml"));
    assert!(
        found[0].contains(r#"<w:pgNumType w:start="0"/>"#),
        "{}",
        found[0]
    );
    let first = printed(referenced(&parts, found[0], "footerReference", "first"));
    assert_eq!(first, "Page i of i");
    assert_eq!(
        numbering_report(&world),
        [
            "direct page-count page footer",
            "direct page-number page footer"
        ]
    );
}

/// Word's number of a first page numbered apart is another than the page's,
/// so references and contents that name it are text; a section with the
/// first page's numbering counts on from it.
#[test]
fn a_first_page_numbered_apart_is_named_by_text() {
    let world = world(
        &format!(
            "{FOOTER}page:first, page.front {{ page-numbering: \"i\"; }}\n\
             section.front {{ break-before: page(front); }}\n\
             page {{ sides: two; }}\n"
        ),
        "#outline(heading)\n\n= One <one>\n\n\
         #section(class: \"front\")[\n= Front\n\nText.\n]\n\n\
         = Three\n\nSee #ref(<one>, form: \"page\").\n",
    );
    let (parts, _) = compile(&world);
    let document = part(&parts, "word/document.xml");
    let found = sections(document);
    assert!(
        found[1].contains(r#"<w:pgNumType w:fmt="lowerRoman" w:start="2"/>"#),
        "{}",
        found[1]
    );
    assert!(!printed(document).contains("{TOC"), "{document}");
    assert!(!printed(document).contains("{PAGEREF one"), "{document}");
    // Every page is on its side.
    let sides: Vec<String> = report(&world)
        .into_iter()
        .filter(|(_, property, _)| property == "sides")
        .map(|(_, _, element)| element)
        .collect();
    assert_eq!(sides, Vec::<String>::new());
}

/// The blank pages Folio pads with are neither counted nor taken for the
/// start of a section.
#[test]
fn blank_pages_leave_the_numbers_of_sections() {
    let world = world(
        &format!(
            "{FOOTER}page {{ page-count-multiple: 4; }}\n\
             page:first {{ page-numbering: none; }}\n\
             page.data {{ page-numbering: \"A-1\"; }}\n\
             section.data {{ break-before: page(data); }}\n\
             heading {{ break-before: odd-page; }}\n"
        ),
        "Cover.\n\n= One\n\n= Two\n\n\
         #section(class: \"data\")[\nText.\n]\n\nMore.\n",
    );
    let (parts, _) = compile(&world);
    let found = sections(part(&parts, "word/document.xml"));
    let starts: Vec<&str> = found
        .iter()
        .map(|s| s.split("w:start=\"").nth(1).map_or("", |s| &s[..1]))
        .collect();
    // One is page 1, blank page 2, Two page 3, and the text after the data 4.
    assert_eq!(starts, ["0", "", "", "1", "4"], "{found:?}");
    let footer = printed(referenced(&parts, found[4], "footerReference", "default"));
    assert_eq!(footer, "Page {PAGE}1 of 4");
}

/// Left-hand pages of a numbering of their own are no section's start.
#[test]
fn left_hand_pages_start_no_section() {
    let world = world(
        "page:left, page.plates { page-numbering: none; }\n\
         section.plates { break-before: page(plates); }\n\
         heading { break-before: page; }\n",
        "= One\n\n= Two\n\n= Three\n\n\
         #section(class: \"plates\")[\nText.\n]\n\nMore.\n",
    );
    let (parts, _) = compile(&world);
    let found = sections(part(&parts, "word/document.xml"));
    assert_eq!(found.len(), 3, "{found:?}");
    assert!(found[2].contains(r#"w:start="3""#), "{}", found[2]);
}

/// A section starts at the number of its own first page, past hidden pages
/// of its master, which layout keeps, and past text on the `blank` master.
#[test]
fn a_section_starts_at_its_own_page() {
    let world = world(
        "page.data { page-numbering: \"A-1\"; }\n\
         page.blank { page-numbering: none; }\n\
         section.data { break-before: page(data); }\n\
         section.gone { break-before: page(data); display: hidden; }\n\
         section.plain { break-before: page(blank); }\n",
        "One.\n\n#section(class: \"gone\")[\nHidden.\n]\n\nTwo.\n\n\
         #section(class: \"data\")[\nData.\n]\n\nThree.\n\n\
         #section(class: \"plain\")[\nPlain.\n]\n\nFour.\n",
    );
    let numbers: Vec<String> = folio::pages(&world, Target::Docx, Name::new("notes").as_ref())
        .unwrap()
        .unwrap()
        .pages
        .iter()
        .map(|page| page.number.label().to_string())
        .collect();
    let (parts, _) = compile(&world);
    let document = part(&parts, "word/document.xml");
    let starts: Vec<&str> = sections(document)
        .iter()
        .map(|s| s.split("w:start=\"").nth(1).map_or("", |s| &s[..1]))
        .collect();
    assert_eq!(numbers.join(" "), "1 A-1 2 A-2 3  4");
    assert_eq!(starts, ["", "1", "2", "2", "3", "", "4"]);
}

/// A number's capital letters follow `text-transform`.
#[test]
fn a_lowercase_footer_has_small_numbers() {
    let world = world(
        "page { page-numbering: \"I\"; }\n\
         page footer { text-transform: lowercase; content: \"Page \" page-number() \"/\" page-count(); }\n",
        BODY,
    );
    let (parts, _) = compile(&world);
    let found = sections(part(&parts, "word/document.xml"));
    let footer = printed(referenced(&parts, found[0], "footerReference", "default"));
    assert_eq!(footer, r"page {PAGE \* roman}i/{NUMPAGES \* roman}i");
}

/// A cover alone in its section stays Word's page 1, a right-hand page,
/// and the next section says where it starts; one that shares its section
/// is page 0.
#[test]
fn a_two_sided_cover_alone_in_its_section_is_a_right_hand_page() {
    let styles = "page:first { page-numbering: none; }\n\
                  page.wide { margin-inner: 30mm; }\n\
                  page.front { page-numbering: \"i\"; }\n\
                  section.front { break-before: page(front); }\n\
                  section.wide { break-before: page(wide); }\n\
                  section.next { break-before: page; }\n\
                  section.odd { break-before: odd-page; }\n";
    for (sides, class, starts) in [
        ("two", "front", vec!["", "1"]),
        ("two", "wide", vec!["", "1"]),
        ("two", "odd", vec!["", "1"]),
        ("two", "next", vec!["0"]),
        ("two", "", vec![""]),
        ("one", "front", vec!["0", "1"]),
        ("one", "wide", vec!["0", ""]),
        ("one", "", vec!["0"]),
    ] {
        let next = match class {
            "" => String::new(),
            _ => format!("#section(class: \"{class}\")[\n= Next\n\nText.\n]\n"),
        };
        let styles = format!("page {{ sides: {sides}; }}\n{styles}");
        let (parts, _) = compile(&world(&styles, &format!("Cover.\n\n{next}")));
        let found: Vec<&str> = sections(part(&parts, "word/document.xml"))
            .iter()
            .map(|s| s.split("w:start=\"").nth(1).map_or("", |s| &s[..1]))
            .collect();
        assert_eq!(found, starts, "{sides} {class}");
    }
}

/// Letters past *aa* are others in Word.
#[test]
fn letters_past_aa_are_in_the_report() {
    for (pages, listed) in [(27, false), (28, true)] {
        let world = world(
            "page { page-numbering: \"a\"; }\nheading { break-before: page; }\n",
            &"= Page\n\n".repeat(pages),
        );
        assert_eq!(!numbering_report(&world).is_empty(), listed, "{pages}");
    }
}

/// A numbering that goes on after pages of another starts at the number
/// Folio's layout gives, and its count is text; the text around a number
/// is typed, and Word's references lose it.
#[test]
fn a_numbering_goes_on_after_pages_of_another() {
    let world = world(
        &format!(
            "{FOOTER}page.data {{ page-numbering: \"A-1\"; }}\n\
             page.unused {{ page-numbering: \"(1)\"; }}\n\
             heading {{ break-before: page; }}\n\
             section.data {{ break-before: page(data); }}\n"
        ),
        "= One\n\n= Two\n\n\
         #section(class: \"data\")[\n= Data <data>\n\nText.\n]\n\n\
         = Three\n\nSee #ref(<data>, form: \"page\").\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let document = part(&parts, "word/document.xml");
    let found = sections(document);
    assert_eq!(found.len(), 3, "{document}");
    assert!(!found[0].contains("pgNumType"), "{}", found[0]);
    assert!(
        found[1].contains(r#"<w:pgNumType w:start="1"/>"#),
        "{}",
        found[1]
    );
    assert!(
        found[2].contains(r#"<w:pgNumType w:start="3"/>"#),
        "{}",
        found[2]
    );
    let footer = |at: usize| printed(referenced(&parts, found[at], "footerReference", "default"));
    assert_eq!(footer(0), "Page {PAGE}1 of 3");
    assert_eq!(footer(1), "Page A-{PAGE}1 of A-{SECTIONPAGES}1");
    assert_eq!(footer(2), "Page {PAGE}1 of 3");
    let text = printed(document);
    assert!(
        text.contains(r"{PAGEREF data \h \* MERGEFORMAT}A-1"),
        "{text}"
    );
    assert_eq!(
        numbering_report(&world),
        [
            "direct page-count page footer",
            "direct page-numbering page.data"
        ]
    );
}

/// One numbering throughout is counted by `NUMPAGES`, in its format, and a
/// contents list that names a page without a number is text, as Word would
/// number it.
#[test]
fn one_numbering_is_the_document_s_and_contents_may_be_text() {
    let roman = world(
        &format!("{FOOTER}page {{ page-numbering: \"I\"; }}\n"),
        BODY,
    );
    let (parts, _) = compile(&roman);
    let found = sections(part(&parts, "word/document.xml"));
    assert!(
        found[0].contains(r#"<w:pgNumType w:fmt="upperRoman"/>"#),
        "{}",
        found[0]
    );
    let footer = printed(referenced(&parts, found[0], "footerReference", "default"));
    assert_eq!(footer, r"Page {PAGE}I of {NUMPAGES \* ROMAN}I");
    for (styles, field) in [
        ("", true),
        ("page:first { page-numbering: none; }\n", false),
    ] {
        let world = world(styles, "#outline(heading)\n\n= One\n\nText.\n");
        let (parts, _) = compile(&world);
        let text = printed(part(&parts, "word/document.xml"));
        assert_eq!(text.contains("{TOC"), field, "{text}");
    }
}
