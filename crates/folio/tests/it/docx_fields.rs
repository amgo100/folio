//! Cross-references and contents in DOCX builds (SPEC §11.2, #108):
//! labels are bookmarks, references `REF` and `PAGEREF` fields to them,
//! `#outline` and `#list-of` `TOC` fields, each field caching Folio's
//! text and page numbers, and the document asks Word to update them.

use std::io::{Cursor, Read};

use folio::{Name, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                        lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                        [variants.exam]\ntargets = [\"docx\"]\n\n\
                        [variants.markscheme]\ntargets = [\"docx\"]\n\n\
                        [numbering-groups.paper]\nvariants = [\"exam\", \"markscheme\"]\n\
                        shared-counters = [\"heading\", \"figure\"]\n";

const STYLES: &str = "heading { numbering: \"1\"; }\n\
                      figure { numbering: \"1\"; placement: here; }\n\
                      .scheme { display: none; }\n\
                      @variant markscheme { .scheme { display: auto; } }\n";

fn world(text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world.set_source("styles/main.fsty", STYLES).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// The document, settings and styles parts of a variant's file.
struct Parts {
    document: String,
    settings: String,
    styles: String,
}

fn compile(world: &World, variant: &str) -> Parts {
    let variant = Name::new(variant).unwrap();
    let compiled = folio::compile(world, Target::Docx, Some(&variant)).unwrap();
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut read = |name: &str| {
        let Ok(mut file) = archive.by_name(name) else {
            return String::new();
        };
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        text
    };
    Parts {
        document: read("word/document.xml"),
        settings: read("word/settings.xml"),
        styles: read("word/styles.xml"),
    }
}

/// The instructions of the document's fields, in order.
fn instructions(document: &str) -> Vec<String> {
    document
        .split("<w:instrText xml:space=\"preserve\">")
        .skip(1)
        .map(|rest| {
            rest[..rest.find("</w:instrText>").unwrap()]
                .trim()
                .to_owned()
        })
        .collect()
}

/// The text of the document's runs, joined, with the field instructions
/// left out.
fn text(document: &str) -> String {
    document
        .split("<w:t xml:space=\"preserve\">")
        .skip(1)
        .map(|rest| &rest[..rest.find("</w:t>").unwrap()])
        .collect()
}

const PAPER: &str = "#outline(heading)\n\n\
                     #list-of(figure)\n\n\
                     = Forces <sec:forces>\n\n\
                     See @fig:cart, in @sec:forces, on #ref(<fig:cart>, form: \"page\").\n\n\
                     #figure(caption: [A cart.])[A cart on a slope.] <fig:cart>\n\n\
                     = Energy\n\n\
                     #figure(class: \"scheme\", caption: [The answer.])[Kinetic energy.] <fig:answer>\n\n\
                     Text.\n";

#[test]
fn references_are_fields_to_bookmarks() {
    let world = world(PAPER);
    let parts = compile(&world, "markscheme");
    let fields = instructions(&parts.document);
    // A figure's number: its caption's `SEQ` field, in a bookmark named
    // for its label.
    assert!(
        fields.contains(&r"REF fig_cart \h \* MERGEFORMAT".to_owned()),
        "{fields:?}"
    );
    let bookmark = parts.document.find(r#"w:name="fig_cart""#).unwrap();
    let seq = parts.document[bookmark..].find("SEQ Figure").unwrap();
    let end = parts.document[bookmark..].find("<w:bookmarkEnd").unwrap();
    assert!(seq < end, "the bookmark holds the caption's number");
    // A heading's number: its list item's label.
    assert!(
        fields.contains(&r"REF sec_forces \n \h \* MERGEFORMAT".to_owned()),
        "{fields:?}"
    );
    // A page reference's number.
    assert!(
        fields.contains(&r"PAGEREF fig_cart \h \* MERGEFORMAT".to_owned()),
        "{fields:?}"
    );
    // The cached results are Folio's text.
    assert!(
        text(&parts.document).contains("See Figure\u{a0}1, in Section\u{a0}1, on page\u{a0}1."),
        "{}",
        text(&parts.document)
    );
    // #1103: Word is not asked to update every field on opening, which
    // it does before it has paginated, so that a page reference reads
    // page 1; it refreshes page references when it paginates.
    assert!(
        !parts.settings.contains("updateFields"),
        "{}",
        parts.settings
    );
}

#[test]
fn contents_are_toc_fields() {
    let world = world(PAPER);
    let parts = compile(&world, "markscheme");
    let fields = instructions(&parts.document);
    assert!(
        fields.contains(&r#"TOC \o "1-1" \u \h \z"#.replace('"', "&quot;")),
        "{fields:?}"
    );
    assert!(
        fields.contains(&r#"TOC \c "Figure" \h \z"#.replace('"', "&quot;")),
        "{fields:?}"
    );
    // Each entry links to its target, its page a `PAGEREF` field.
    assert!(
        fields.contains(&r#"HYPERLINK \l "_Toc1""#.replace('"', "&quot;")),
        "{fields:?}"
    );
    assert!(fields.contains(&r"PAGEREF _Toc1 \h \* MERGEFORMAT".to_owned()));
    // In Word's styles for them, which the document defines.
    assert!(parts.document.contains(r#"<w:pStyle w:val="TOC1"/>"#));
    assert!(
        parts
            .document
            .contains(r#"<w:pStyle w:val="TableofFigures"/>"#)
    );
    assert!(parts.styles.contains(r#"w:styleId="TOC1""#));
    assert!(parts.styles.contains(r#"w:styleId="TableofFigures""#));
    // #1103: Word is asked to update the contents on opening, and only
    // them: each `TOC` field is flagged as stale, and no other field.
    assert_eq!(parts.document.matches(r#"w:dirty="true""#).count(), 2);
    for field in parts
        .document
        .split(r#"<w:fldChar w:fldCharType="begin" w:dirty="true"/>"#)
        .skip(1)
    {
        let instruction = &field[field.find("<w:instrText").unwrap()..];
        assert!(instruction.contains("> TOC "), "{instruction}");
    }
    assert!(!parts.settings.contains("updateFields"));
    // The cached entries are Folio's, their pages flush right after dot
    // leaders as Word sets contents without `\p`, which keeps one
    // character of its separator (D-1063-1).
    let entries: Vec<String> = parts
        .document
        .split("<w:p>")
        .filter(|p| {
            p.contains(r#"<w:pStyle w:val="TOC1"/>"#)
                || p.contains(r#"<w:pStyle w:val="TableofFigures"/>"#)
        })
        .map(|p| {
            assert!(
                p.contains(r#"<w:tab w:val="right" w:leader="dot" w:pos=""#),
                "{p}"
            );
            tabbed(p)
        })
        .collect();
    assert!(
        entries.contains(&"1\u{a0}Forces\t1".to_owned()),
        "{entries:?}"
    );
    assert!(
        entries.contains(&"Figure\u{a0}2: The answer\t1".to_owned()),
        "{entries:?}"
    );
}

#[test]
fn only_a_contents_entry_names_its_bookmark() {
    // #1735: Word deletes the bookmarks a `TOC` field's entries name when
    // it makes the entries again, so each outline or list has bookmarks of
    // its own, and none of them is a label's.
    let world = world(&format!("#outline(heading)\n\n{PAPER}"));
    let parts = compile(&world, "markscheme");
    let fields = instructions(&parts.document);
    let linked: Vec<&str> = fields
        .iter()
        .filter_map(|f| {
            f.strip_prefix("HYPERLINK \\l &quot;")?
                .strip_suffix("&quot;")
        })
        .collect();
    // Two headings in each outline, and two figures.
    assert_eq!(linked.len(), 6, "{fields:?}");
    for (i, name) in linked.iter().enumerate() {
        assert!(name.starts_with("_Toc"), "{name}");
        assert!(!linked[..i].contains(name), "{name} is named twice");
        let start = format!(r#"w:name="{name}""#);
        assert_eq!(parts.document.matches(&start).count(), 1, "{name}");
        assert!(fields.contains(&format!(r"PAGEREF {name} \h \* MERGEFORMAT")));
    }
    // The references keep their labels' bookmarks, inside those.
    for (label, text) in [("sec_forces", ">Forces<"), ("fig_cart", "SEQ Figure")] {
        let own = format!(r#"w:name="{label}""#);
        let at = parts.document.find(&own).unwrap();
        let paragraph = parts.document[..at].rfind("<w:p>").unwrap();
        assert!(parts.document[paragraph..at].contains(r#"w:name="_Toc"#));
        let rest = &parts.document[at..];
        assert!(rest.find(text).unwrap() < rest.find("<w:bookmarkEnd").unwrap());
    }
}

/// A paragraph's text, its tabs as `\t`.
fn tabbed(paragraph: &str) -> String {
    let mut out = String::new();
    let mut rest = paragraph;
    while let Some(at) = rest.find('<') {
        rest = &rest[at..];
        if let Some(after) = rest.strip_prefix("<w:tab/>") {
            out.push('\t');
            rest = after;
        } else if rest.starts_with("<w:t>") || rest.starts_with("<w:t ") {
            let open = rest.find('>').unwrap() + 1;
            let end = rest.find("</w:t>").unwrap();
            out.push_str(&rest[open..end]);
            rest = &rest[end..];
        } else {
            rest = &rest[1..];
        }
    }
    out
}

#[test]
fn what_a_variant_hides_names_no_bookmark() {
    let world = world(PAPER);
    let parts = compile(&world, "exam");
    assert!(!parts.document.contains("fig_answer"), "{}", parts.document);
    assert!(parts.document.contains(r#"w:name="fig_cart""#));
}

#[test]
fn a_document_without_references_updates_no_fields() {
    let world = world("= Forces\n\n#figure(caption: [A cart.])[A cart.]\n");
    let parts = compile(&world, "markscheme");
    assert!(
        !parts.settings.contains("updateFields"),
        "{}",
        parts.settings
    );
    assert!(!parts.document.contains("bookmarkStart"));
}

fn world_with(styles: &str, text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source("styles/main.fsty", &format!("{STYLES}{styles}"))
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

#[test]
fn an_outline_word_would_collect_otherwise_stays_links() {
    // A first-level heading in Word's `Heading 2`: a `TOC \o "1-1"` would
    // leave it out, so the entries are links without the field.
    let world = world_with("heading { export-name: \"Heading 2\"; }\n", PAPER);
    let parts = compile(&world, "markscheme");
    let fields = instructions(&parts.document);
    assert!(
        !fields.iter().any(|f| f.starts_with("TOC \\o")),
        "{fields:?}"
    );
    assert!(
        fields.contains(&r#"HYPERLINK \l "_Toc1""#.replace('"', "&quot;")),
        "{fields:?}"
    );
    // The list of figures, whose captions have their `SEQ` fields, is one.
    assert!(
        fields.iter().any(|f| f.starts_with("TOC \\c")),
        "{fields:?}"
    );
    // Every field that begins ends.
    assert_eq!(
        parts.document.matches("fldCharType=\"begin\"").count(),
        parts.document.matches("fldCharType=\"end\"").count()
    );
}

#[test]
fn an_outline_keeps_its_page_break() {
    let world = world_with(
        "outline { break-before: page; }\n",
        &format!("Before.\n\n{PAPER}"),
    );
    let parts = compile(&world, "markscheme");
    // The first entry's style, a variant of `TOC 1` based on it, starts
    // the page; the others are in `TOC 1` itself.
    let toc = parts.document.find(r#"<w:pStyle w:val="TOC1"#).unwrap();
    let rest = &parts.document[toc + r#"<w:pStyle w:val=""#.len()..];
    let id = &rest[..rest.find('"').unwrap()];
    assert_ne!(id, "TOC1", "{}", parts.document);
    let style = parts.styles.find(&format!(r#"w:styleId="{id}""#)).unwrap();
    let style = &parts.styles[style..style + parts.styles[style..].find("</w:style>").unwrap()];
    assert!(style.contains(r#"<w:basedOn w:val="TOC1"/>"#), "{style}");
    assert!(style.contains("<w:pageBreakBefore/>"), "{style}");
}

#[test]
fn a_page_break_around_an_outline_starts_its_entries() {
    // The break of a block the outline starts is the first entry's too.
    let world = world_with(
        ".front { break-before: page; }\n",
        "Before.\n\n#figure(class: \"front\")[#outline(heading)\n\nAfter.]\n\n= Forces\n",
    );
    let parts = compile(&world, "markscheme");
    let toc = parts.document.find(r#"<w:pStyle w:val="TOC1"#).unwrap();
    let rest = &parts.document[toc + r#"<w:pStyle w:val=""#.len()..];
    let id = &rest[..rest.find('"').unwrap()];
    let style = parts.styles.find(&format!(r#"w:styleId="{id}""#)).unwrap();
    let style = &parts.styles[style..style + parts.styles[style..].find("</w:style>").unwrap()];
    assert!(style.contains("<w:pageBreakBefore/>"), "{style}");
}

#[test]
fn an_equation_reference_is_a_field_to_its_number() {
    let world = world_with(
        "math { numbering: \"(1)\"; }\n",
        "$ s = 1/2 g t^2 $ <eq:fall>\n\nBy @eq:fall.\n",
    );
    let parts = compile(&world, "markscheme");
    let fields = instructions(&parts.document);
    assert!(
        fields.contains(&r"REF eq_fall \h \* MERGEFORMAT".to_owned()),
        "{fields:?}"
    );
    let bookmark = parts.document.find(r#"w:name="eq_fall""#).unwrap();
    let rest = &parts.document[bookmark..];
    assert!(rest.find("SEQ Equation").unwrap() < rest.find("<w:bookmarkEnd").unwrap());
}

#[test]
fn an_outline_word_would_collect_more_of_stays_links() {
    // Paragraphs of another element in Word's `Heading 1` have its
    // outline level, which a `TOC \o` field would collect too.
    let world = world_with(
        ".aside { export-name: \"Heading 1\"; }\n",
        &format!("{PAPER}\n#figure(class: \"aside\")[An aside.]\n"),
    );
    let parts = compile(&world, "markscheme");
    let fields = instructions(&parts.document);
    assert!(
        !fields.iter().any(|f| f.starts_with("TOC \\o")),
        "{fields:?}"
    );
}

#[test]
fn a_formula_in_an_entry_is_office_math() {
    let world =
        world("#list-of(figure)\n\n#figure(caption: [Speed $v = u + a t$])[A graph.] <fig:v>\n");
    let parts = compile(&world, "markscheme");
    let entry = parts
        .document
        .find(r#"<w:pStyle w:val="TableofFigures"/>"#)
        .unwrap();
    let paragraph = &parts.document[entry..entry + parts.document[entry..].find("</w:p>").unwrap()];
    assert!(paragraph.contains("<m:oMath "), "{paragraph}");
}

#[test]
fn a_reference_to_an_item_is_a_field_to_its_number() {
    // The item's label is `2.`, which Word's `\n` shows as `2`.
    let world = world("+ First <q:a>\n+ Second <q:b>\n\nSee @q:b.\n");
    let parts = compile(&world, "markscheme");
    let fields = instructions(&parts.document);
    assert!(
        fields.contains(&r"REF q_b \n \h \* MERGEFORMAT".to_owned()),
        "{fields:?}"
    );
}

#[test]
fn an_outline_s_label_names_a_bookmark_before_it() {
    let world = world("#outline(heading) <toc>\n\nSee #ref(<toc>, form: \"page\").\n\n= Forces\n");
    let parts = compile(&world, "markscheme");
    let bookmark = parts.document.find(r#"w:name="toc""#).unwrap();
    let field = parts.document.find("TOC \\o").unwrap();
    assert!(bookmark < field, "{}", parts.document);
    let fields = instructions(&parts.document);
    assert!(
        fields.contains(&r"PAGEREF toc \h \* MERGEFORMAT".to_owned()),
        "{fields:?}"
    );
}

#[test]
fn a_labelled_footnote_shows_its_mark_once() {
    let world = world("Text.#footnote[See the table.] <fn:a>\n\nAs @fn:a says.\n");
    let variant = Name::new("markscheme").unwrap();
    let compiled = folio::compile(&world, Target::Docx, Some(&variant)).unwrap();
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut notes = String::new();
    archive
        .by_name("word/footnotes.xml")
        .unwrap()
        .read_to_string(&mut notes)
        .unwrap();
    let shown = text(&notes);
    assert!(shown.contains("See the table."), "{shown}");
    assert!(
        !shown.contains("1 See") && !shown.contains("1\u{a0}See"),
        "{shown}"
    );
    assert!(notes.contains(r#"w:name="fn_a""#), "{notes}");
}

#[test]
fn a_reference_to_a_written_section_is_a_field_to_its_heading() {
    // #1251: the label of a written section is its heading's bookmark.
    let world = world(
        "#section(class: \"box\")[= Forces\n\nText.] <sec:box>\n\n\
         See @sec:box, on #ref(<sec:box>, form: \"page\").\n",
    );
    let parts = compile(&world, "exam");
    let fields = instructions(&parts.document);
    assert!(
        fields.contains(&r"REF sec_box \n \h \* MERGEFORMAT".to_owned()),
        "{fields:?}"
    );
    assert!(
        fields.contains(&r"PAGEREF sec_box \h \* MERGEFORMAT".to_owned()),
        "{fields:?}"
    );
    let bookmark = parts.document.find(r#"w:name="sec_box""#).unwrap();
    let forces = parts.document.find(">Forces<").unwrap();
    assert!(bookmark < forces, "the bookmark is at the heading");
    assert!(
        text(&parts.document).contains("See Section\u{a0}1, on page\u{a0}1."),
        "{}",
        text(&parts.document)
    );
}
