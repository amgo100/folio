//! Run-in elements in Word (`display: run-in`, SPEC §7.2, §11.2,
//! D-1643-2): the element a paragraph in its own style whose mark is
//! Word's style separator, the paragraph after it on the same line.

use std::io::{Cursor, Read};

use folio::{Name, Target, World};

const RUN_IN: &str = "heading { display: run-in; font-size: 1em; space-before: 12pt; \
                      space-after: 6pt; keep-with-next: true; }\n\
                      paragraph { space-before: 0pt; space-after: 4pt; }\n";

fn world(styles: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.notes]\ntargets = [\"docx\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    let sheet = format!("doc {{ font: \"Source Serif 4\"; font-size: 10pt; }}\n{styles}");
    world.set_source("styles/main.fsty", &sheet).unwrap();
    let text =
        format!("#element idea() {{\n  kind: block\n  body: inline\n  counter: auto\n}}\n\n{text}");
    world.set_source("main.fol", &text).unwrap();
    world
}

/// The document's XML and the build's diagnostics.
fn compile(world: &World) -> (String, Vec<String>) {
    let (document, _, messages) = parts(world);
    (document, messages)
}

/// The document's and the styles' XML, and the build's diagnostics.
fn parts(world: &World) -> (String, String, Vec<String>) {
    let variant = Name::new("notes").unwrap();
    let compiled = folio::compile(world, Target::Docx, Some(&variant)).unwrap();
    let messages = compiled.diagnostics.iter().map(|d| d.message.to_string());
    let messages = messages.collect();
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut read = |name: &str| {
        let mut data = String::new();
        let mut file = archive.by_name(name).unwrap();
        file.read_to_string(&mut data).unwrap();
        data
    };
    (read("word/document.xml"), read("word/styles.xml"), messages)
}

/// Part `name` of the document a build writes.
fn part(world: &World, name: &str) -> String {
    let variant = Name::new("notes").unwrap();
    let compiled = folio::compile(world, Target::Docx, Some(&variant)).unwrap();
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut data = String::new();
    let mut file = archive.by_name(name).unwrap();
    file.read_to_string(&mut data).unwrap();
    data
}

/// Whether a paragraph says `what`, itself or by its style.
fn says(styles: &str, paragraph: &str, what: &str) -> bool {
    let tag = what.split([' ', '/']).next().unwrap();
    if paragraph.contains(tag) {
        return paragraph.contains(what);
    }
    let id = paragraph.split_once("<w:pStyle w:val=\"");
    let id = id.map_or("Normal", |(_, rest)| rest.split_once('"').unwrap().0);
    let (_, style) = styles.split_once(&format!("w:styleId=\"{id}\"")).unwrap();
    style.split("</w:style>").next().unwrap().contains(what)
}

/// The paragraphs of the document: whether each runs in to the next, its
/// text and its XML.
fn paragraphs(document: &str) -> Vec<(bool, String, &str)> {
    document
        .split("<w:p>")
        .skip(1)
        .map(|p| {
            let p = p.split("</w:p>").next().unwrap_or(p);
            let text = p
                .split("<w:t")
                .skip(1)
                .filter_map(|t| Some(t.split_once('>')?.1.split_once("</w:t>")?.0))
                .collect();
            (p.contains("<w:vanish/><w:specVanish/>"), text, p)
        })
        .collect()
}

fn texts(document: &str) -> Vec<(bool, String)> {
    let all = paragraphs(document).into_iter();
    all.map(|(joined, text, _)| (joined, text)).collect()
}

fn is(joined: bool, text: &str) -> (bool, String) {
    (joined, text.to_owned())
}

#[test]
fn a_heading_keeps_its_paragraph_with_a_style_separator() {
    let (document, messages) = compile(&world(RUN_IN, "= Inertia\n\nA body.\n\nLast.\n"));
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(
        texts(&document),
        [
            is(true, "Inertia"),
            is(false, "\u{2003}A body."),
            is(false, "Last.")
        ]
    );
    let all = paragraphs(&document);
    assert!(
        all[0].2.contains(r#"<w:pStyle w:val="Heading1"/>"#),
        "{document}"
    );
    assert!(!all[1].2.contains("w:pStyle"), "{document}");
}

#[test]
fn the_two_share_one_paragraph_formatting() {
    let (document, _) = compile(&world(RUN_IN, "First.\n\n= Inertia\n\nA body.\n\nLast.\n"));
    let all = paragraphs(&document);
    // The heading's space above, the paragraph's below, on both; the
    // joined paragraph is not kept with the next.
    assert!(all[1].2.contains(r#"w:after="80""#), "{}", all[1].2);
    assert!(
        all[1].2.contains(r#"<w:keepNext w:val="0"/>"#),
        "{}",
        all[1].2
    );
    assert!(all[2].2.contains(r#"w:before="240""#), "{}", all[2].2);
    // Neither reaches the paragraphs around them.
    assert!(!all[3].2.contains("w:before"), "{}", all[3].2);
}

/// Marks hung in the margin after a run-in heading: both paragraphs of the
/// line reach as far past its end (#1343).
#[test]
fn both_reach_to_marks_hung_in_the_margin() {
    let world = world(
        "heading { display: run-in; }\n\
         paragraph { trailer: align-end(\"(2)\"); trailer-position: margin; }\n",
        "= Forces\n\nState them.\n",
    );
    let document = compile(&world).0;
    let right = |text: &str| -> Option<String> {
        let at = document.find(text).unwrap();
        let start = document[..at].rfind("<w:p>").unwrap();
        let (_, rest) = document[start..at].split_once("w:right=\"")?;
        rest.split('"').next().map(str::to_owned)
    };
    let end = right("State").unwrap_or_else(|| panic!("{document}"));
    assert!(end.starts_with('-'), "{end}: {document}");
    assert_eq!(right("Forces"), Some(end), "{document}");
}

#[test]
fn several_run_in_to_one_paragraph() {
    let sheet = "heading, idea { display: run-in; run-in-separator: \". \"; }";
    let (document, _) = compile(&world(sheet, "= Head\n\n#idea[Idea]\n\nText.\n"));
    assert_eq!(
        texts(&document),
        [
            is(true, "Head"),
            is(true, ". "),
            is(true, "Idea"),
            is(false, ". Text.")
        ]
    );
}

#[test]
fn a_page_break_is_the_first_paragraphs() {
    let sheet = format!("{RUN_IN}heading {{ break-before: page; }}");
    let (document, _) = compile(&world(&sheet, "First.\n\n= Head\n\nText.\n"));
    let all = paragraphs(&document);
    // The heading's is its style's; the paragraph after it says none.
    assert!(all[1].0, "{document}");
    assert!(!all[2].2.contains("pageBreakBefore"), "{document}");
}

#[test]
fn a_reference_and_the_outline_find_it() {
    let sheet = format!("{RUN_IN}heading {{ numbering: \"1.1\"; }}");
    let text = "#outline(heading)\n\n= Head <head>\n\nText.\n\nSee @head.\n";
    let (document, messages) = compile(&world(&sheet, text));
    assert!(messages.is_empty(), "{messages:?}");
    let all = paragraphs(&document);
    let head = all.iter().find(|(joined, ..)| *joined).unwrap();
    assert_eq!(head.1, "Head");
    assert!(head.2.contains(r#"w:name="head""#), "{document}");
    assert!(document.contains("REF head"), "{document}");
    assert!(document.contains(r"TOC \o"), "{document}");
}

#[test]
fn a_footnote_in_it_stays_with_it() {
    let text = "= Head#footnote[In the head.] end\n\nText.#footnote[In the text.]\n";
    let (document, messages) = compile(&world(RUN_IN, text));
    assert!(messages.is_empty(), "{messages:?}");
    let all = paragraphs(&document);
    assert_eq!(
        all[0].2.matches("footnoteReference ").count(),
        1,
        "{document}"
    );
    assert_eq!(
        all[1].2.matches("footnoteReference ").count(),
        1,
        "{document}"
    );
}

#[test]
fn a_list_item_keeps_its_label_and_indent() {
    let sheet = "idea { display: run-in; }";
    let (document, _) = compile(&world(sheet, "- #idea[Title]\n\n  The text.\n"));
    let all = paragraphs(&document);
    assert_eq!(all[0].1, "Title", "{document}");
    assert!(all[0].2.contains("<w:numPr>"), "{document}");
    assert!(!all[1].2.contains("<w:numPr>"), "{document}");
    let indent = |p: &str| {
        p.split_once("<w:ind ")
            .map(|(_, r)| r.split_once("/>").unwrap().0.to_owned())
    };
    assert!(indent(all[0].2).is_some(), "{document}");
    assert_eq!(indent(all[0].2), indent(all[1].2), "{document}");
}

#[test]
fn its_background_shades_its_text_alone() {
    let sheet = "idea { display: run-in; background: #ffeeaa; }";
    let (document, _) = compile(&world(sheet, "#idea[Title]\n\nThe text.\n"));
    let all = paragraphs(&document);
    let props = all[0].2.split("</w:pPr>").next().unwrap();
    assert!(!props.contains("w:shd"), "{document}");
    assert!(all[0].2.contains(r#"w:fill="FFEEAA""#), "{document}");
    assert!(!all[1].2.contains("w:shd"), "{document}");
}

#[test]
fn on_the_baseline_grid_the_line_is_counted_once() {
    let sheet = format!("page {{ baseline-grid: 14pt; }}\n{RUN_IN}");
    let (document, _) = compile(&world(&sheet, "First.\n\n= Head\n\nText.\n\nLast.\n"));
    let all = paragraphs(&document);
    let spacing = |p: &str| {
        p.split_once("<w:spacing ")
            .map(|(_, r)| r.split_once("/>").unwrap().0.to_owned())
    };
    // The first line of each on the grid: 12pt grows to 14pt.
    assert!(
        spacing(all[2].2).unwrap().contains(r#"w:before="280""#),
        "{document}"
    );
    assert!(
        spacing(all[1].2).unwrap().contains(r#"w:line="280""#),
        "{document}"
    );
    assert!(
        spacing(all[1].2).unwrap().contains(r#"w:before="280""#),
        "{document}"
    );
}

#[test]
fn a_float_after_it_is_anchored_with_it() {
    let sheet = format!("{RUN_IN}figure {{ placement: top; }}");
    let text = "= Head\n\nText.\n\n#figure(caption: [A figure])[Body]\n\nLast.\n";
    let (document, messages) = compile(&world(&sheet, text));
    assert!(messages.is_empty(), "{messages:?}");
    assert!(document.contains("wp:anchor"), "{document}");
    assert_eq!(document.matches("specVanish").count(), 1);
}

#[test]
fn a_page_break_of_any_of_them_is_the_lines() {
    let breaks = |sheet: &str, text: &str| -> Vec<bool> {
        let run_in = "heading, idea { display: run-in; }";
        let world = world(&format!("{run_in} {sheet}"), text);
        let (document, styles, _) = parts(&world);
        let all = paragraphs(&document).into_iter();
        all.map(|(_, _, p)| says(&styles, p, "<w:pageBreakBefore/>"))
            .collect()
    };
    let text = "First.\n\n= Head\n\n#idea[Idea]\n\nText.\n";
    let expected = [false, true, false, false, false];
    assert_eq!(breaks("idea { break-before: page; }", text), expected);
    let after = "idea + paragraph { break-before: page; }";
    assert_eq!(breaks(after, text), expected);
}

#[test]
fn a_section_starts_above_the_line() {
    let sheet = "heading { display: run-in; } heading + paragraph { break-before: odd-page; }";
    let (document, _) = compile(&world(sheet, "First.\n\n= Head\n\nText.\n"));
    let all = paragraphs(&document);
    assert!(all[0].2.contains("w:sectPr"), "{document}");
    assert!(all[1].0 && !all[1].2.contains("w:sectPr"), "{document}");
}

#[test]
fn the_space_above_is_the_greatest_of_the_line_and_none_at_a_cells_edge() {
    let sheet = "heading, idea { display: run-in; } heading { space-before: 0pt; } \
                 idea { space-before: 20pt; }";
    let text = "First.\n\n= Head\n\n#idea[Idea]\n\nText.\n";
    let (document, styles, _) = parts(&world(sheet, text));
    for (_, _, p) in &paragraphs(&document)[1..5] {
        let direct = p.contains(r#"w:before="400""#);
        let own = !p.contains("w:before")
            && says(&styles, &p.replace("w:spacing", ""), "w:before=\"400\"");
        assert!(direct || own, "{p}");
    }
    let cell = "#grid(column-tracks: (1fr,))[\n  #cell[\n    = Head\n\n    Text.\n  ]\n]\n";
    let sheet = "heading { display: run-in; space-before: 9pt; }";
    let (document, _) = compile(&world(sheet, cell));
    assert!(!document.contains(r#"w:before="180""#), "{document}");
}

#[test]
fn a_paragraph_that_shows_nothing_ends_the_line() {
    let (document, _) = compile(&world(RUN_IN, "= Head\n\n#emph[~]\n\nNext.\n"));
    let texts = texts(&document);
    assert_eq!(texts.last().unwrap(), &is(false, "Next."));
    assert_eq!(texts[0].1, "Head");
    assert_eq!(texts.len(), 3, "{texts:?}");
}

#[test]
fn a_numbered_element_after_another_has_its_number_as_text() {
    let sheet = "idea { display: run-in; numbering: \"1\"; run-in-separator: \". \"; }";
    let (document, _) = compile(&world(sheet, "#idea[One]\n\n#idea[Two]\n\nText.\n"));
    let all = paragraphs(&document);
    // The first is a list item, whose number its style gives.
    assert_eq!(all[0].1, "One", "{document}");
    assert!(
        all[2].1.starts_with('2') && all[2].1.ends_with("Two"),
        "{document}"
    );
}

#[test]
fn a_hanging_marker_does_not_hang_from_a_run_in_heading() {
    let numbering = |hang: &str| {
        let sheet = format!("{RUN_IN}heading {{ numbering: \"1\"; {hang} }}");
        part(&world(&sheet, "= Head\n\nText.\n"), "word/numbering.xml")
    };
    assert_eq!(numbering("marker-position: hanging 10mm;"), numbering(""));
}

#[test]
fn a_paragraphs_rounded_box_with_a_run_in_heading_is_no_text_box() {
    let sheet = "paragraph { background: #eeeeee; border-radius: 4pt; }";
    let boxed = |more: &str| {
        let text = "= Head\n\nText.\n";
        compile(&world(&format!("{sheet}{more}"), text))
            .0
            .contains("<w:txbxContent>")
    };
    assert!(boxed(""));
    assert!(!boxed(RUN_IN));
}

#[test]
fn a_run_in_headings_style_is_not_based_on_its_paragraphs() {
    let sheet = format!("{RUN_IN}paragraph {{ export-name: \"Body\"; }}");
    let (_, styles, _) = parts(&world(&sheet, "= Head\n\nText.\n"));
    let (_, heading) = styles.split_once("w:styleId=\"Heading1\"").unwrap();
    let heading = heading.split("</w:style>").next().unwrap();
    assert!(
        !heading.contains("<w:basedOn w:val=\"Body\"/>"),
        "{heading}"
    );
}

#[test]
fn a_run_in_element_takes_no_style_from_its_paragraph() {
    let sheet = "idea { display: run-in; } paragraph { export-name: \"Body\"; }";
    let (document, _) = compile(&world(sheet, "#idea[Title]\n\nText.\n"));
    let all = paragraphs(&document);
    let style = r#"<w:pStyle w:val="Body"/>"#;
    assert!(!all[0].2.contains(style), "{document}");
    assert!(all[1].2.contains(style), "{document}");
}

#[test]
fn a_note_in_a_text_box_stands_after_the_whole_line() {
    let sheet = "idea { display: run-in; } figure { placement: top; }";
    let text = "Before.\n\n#figure[\n  #idea[Title#footnote[Note.]]\n\n  Text.\n]\n";
    let (document, _) = compile(&world(sheet, text));
    let [title, own, note] = ["Title", "Text.", "Note."].map(|t| document.find(t).unwrap());
    assert!(title < own && own < note, "{document}");
}

#[test]
fn a_line_kept_with_its_answer_space_is_kept_whole() {
    let sheet = format!("{RUN_IN}idea {{ display: space; space-height: 2cm; }}");
    let text = "= Head\n\nExplain why.\n\n#idea[Because.]\n";
    let (document, _) = compile(&world(&sheet, text));
    let all = paragraphs(&document);
    assert!(all[1].2.contains("<w:keepNext/>"), "{document}");
    assert!(
        !all[0].2.contains(r#"<w:keepNext w:val="0"/>"#),
        "{document}"
    );
}

#[test]
fn a_drawing_its_template_places_is_a_picture_in_the_line() {
    let sheet = "idea { display: run-in; } \
                 render idea { body: shape(circle((0, 0), 0.24)) \" \" slot(); }";
    let (document, messages) = compile(&world(sheet, "#idea[Title]\n\nText.\n"));
    assert!(messages.is_empty(), "{messages:?}");
    let all = paragraphs(&document);
    assert!(all[0].0 && all[0].2.contains("<pic:pic"), "{document}");
    assert_eq!(all[0].1, " Title");
}

#[test]
fn a_trailers_stop_is_on_the_whole_line() {
    let sheet = format!("{RUN_IN}paragraph {{ trailer: align-end(\"[3]\"); }}");
    let (document, _) = compile(&world(&sheet, "= Head\n\nText.\n"));
    let all = paragraphs(&document);
    assert!(all[1].2.contains("<w:tabs>"), "{document}");
    assert!(all[0].2.contains("<w:tabs>"), "{document}");
}

#[test]
fn a_run_in_box_does_not_indent_a_hanging_item() {
    let indent = |padding: &str| {
        let sheet = format!(
            "list {{ marker-position: hanging 18pt; }} list-item {{ marker-position: hanging 18pt; }} \
             idea {{ display: run-in; background: #ffeeaa; {padding} }}"
        );
        let (document, _) = compile(&world(&sheet, "- #idea[Title]\n\n  Text.\n"));
        let (_, rest) = document.split_once("<w:ind ").unwrap();
        rest.split_once("/>").unwrap().0.to_owned()
    };
    assert_eq!(indent(""), indent("padding: 0pt 6pt;"));
}

#[test]
fn margin_notes_of_a_line_of_several_stay_apart() {
    let page = "page { page-size: A4; margin-outer: 60mm; margin-column: outer, width 40mm, gap 5mm; } \
                heading, idea { display: run-in; }";
    let text = "= Head\n\n#idea[Idea]\n\nText.#sidenote[One.]#sidenote[Two.]\n";
    let (document, _) = compile(&world(page, text));
    let offsets: Vec<&str> = document
        .split(r#"<wp:positionV relativeFrom="paragraph"><wp:posOffset>"#)
        .skip(1)
        .map(|r| r.split_once('<').unwrap().0)
        .collect();
    assert_eq!(offsets.len(), 2, "{document}");
    assert_ne!(offsets[0], offsets[1], "{document}");
}

/// The XML of the style `id`.
fn style<'a>(styles: &'a str, id: &str) -> &'a str {
    let at = styles.find(&format!("w:styleId=\"{id}\""));
    let at = at.unwrap_or_else(|| panic!("no style {id}: {styles}"));
    styles[at..].split("</w:style>").next().unwrap()
}

/// The first run of a paragraph.
fn first_run(paragraph: &str) -> &str {
    let (_, run) = paragraph.split_once("<w:r>").unwrap();
    run.split("</w:r>").next().unwrap()
}

/// D-1738-1.
#[test]
fn its_separator_is_in_a_style_that_follows_its_own() {
    let sheet = format!(
        "{RUN_IN}heading {{ run-in-separator: \". \"; color: #a4562a; font-weight: 700; }}\n\
         heading + paragraph {{ font-size: 8pt; }}"
    );
    let (document, styles, messages) =
        parts(&world(&sheet, "= Inertia\n\nA body.\n\nMore.\n\nLast.\n"));
    assert!(messages.is_empty(), "{messages:?}");
    let all = paragraphs(&document);
    // Only its size is said directly: the style of the text it starts has
    // another, and the heading's says none.
    assert_eq!(
        first_run(all[1].2),
        "<w:rPr><w:rStyle w:val=\"Heading1Separator\"/></w:rPr><w:t xml:space=\"preserve\">. </w:t>"
            .replace(
                "</w:rPr>",
                "<w:sz w:val=\"20\"/><w:szCs w:val=\"20\"/></w:rPr>"
            ),
    );
    // Not in the linked style itself, whose text Word lists in a contents.
    assert!(!document.contains("Heading1Char"), "{document}");
    assert_eq!(
        style(&styles, "Heading1Separator"),
        r#"w:styleId="Heading1Separator"><w:name w:val="Heading 1 Separator"/><w:basedOn w:val="Heading1Char"/><w:qFormat/>"#
    );
    let heading = style(&styles, "Heading1");
    assert!(
        heading.contains(r#"<w:link w:val="Heading1Char"/>"#),
        "{heading}"
    );
    let linked = style(&styles, "Heading1Char");
    assert!(
        linked.contains(
            r#"<w:name w:val="Heading 1 Char"/><w:basedOn w:val="DefaultParagraphFont"/><w:link w:val="Heading1"/>"#
        ),
        "{linked}"
    );
    // It says of text what the heading's style says.
    let run = |style: &str| style.split_once("<w:rPr>").unwrap().1.to_owned();
    assert_eq!(run(linked), run(heading));
    // No other style is linked.
    assert_eq!(styles.matches("<w:link ").count(), 2, "{styles}");
}

#[test]
fn a_variants_linked_style_is_based_on_its_main_styles() {
    let sheet = "heading { display: run-in; } heading.late { color: #a4562a; }";
    let text =
        "= One\n\nText.\n\n= Two\n\nText.\n\n#heading(level: 1, class: \"late\")[Three]\n\nText.\n";
    let (document, styles, messages) = parts(&world(sheet, text));
    assert!(messages.is_empty(), "{messages:?}");
    let all = paragraphs(&document);
    assert!(
        first_run(all[1].2).contains(r#"<w:rStyle w:val="Heading1Separator"/>"#),
        "{document}"
    );
    assert!(
        first_run(all[5].2).starts_with(r#"<w:rPr><w:rStyle w:val="Heading12Separator"/></w:rPr>"#),
        "{document}"
    );
    let variant = style(&styles, "Heading12Char");
    assert!(
        variant.contains(
            r#"<w:name w:val="Heading 1 2 Char"/><w:basedOn w:val="Heading1Char"/><w:link w:val="Heading12"/>"#
        ),
        "{variant}"
    );
}

#[test]
fn each_separator_of_several_is_in_its_own_elements_style() {
    let sheet = "heading, idea { display: run-in; run-in-separator: \". \"; } \
                 heading { font-style: italic; } idea { font-weight: 700; export-name: \"Idea\"; }";
    let (document, styles, _) = parts(&world(sheet, "= Head\n\n#idea[Idea]\n\nText.\n"));
    let all = paragraphs(&document);
    assert!(
        first_run(all[1].2).contains(r#"<w:rStyle w:val="Heading1Separator"/>"#),
        "{document}"
    );
    assert!(
        first_run(all[3].2).starts_with(r#"<w:rPr><w:rStyle w:val="IdeaSeparator"/></w:rPr>"#),
        "{document}"
    );
    assert!(
        style(&styles, "IdeaChar").contains(r#"<w:link w:val="Idea"/>"#),
        "{styles}"
    );
}

/// `Normal` has no linked style: an element that looks as the text around
/// it takes none.
#[test]
fn an_element_in_normal_takes_no_linked_style() {
    let sheet = "idea { display: run-in; }";
    let (document, styles, _) = parts(&world(sheet, "#idea[Title]\n\nThe text.\n"));
    assert!(!document.contains("<w:rStyle"), "{document}");
    assert!(!styles.contains("<w:link "), "{styles}");
}
