//! Numbering in DOCX builds (SPEC §11.2, §6.1): headings, list items and
//! a question's and part's numbers are items of multi-level lists in
//! `numbering.xml`, which Word numbers; where a numbering group leaves a
//! gap, a new list instance with start overrides for the gapped level and
//! every level above it, a gap in a lower level ending its instance at the
//! next item above it, as the fixture `tests/office/docx/numbering-gaps.docx`
//! verified in Word; figure numbers are `SEQ` fields whose cached results
//! are Folio's numbers, with a reset switch at each gap.

use std::io::{Cursor, Read};

use folio::{Name, Target, World};

use super::support;

const MANIFEST: &str = "[components]\nexam = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                        lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                        [variants.exam]\ntargets = [\"docx\"]\n\n\
                        [variants.markscheme]\ntargets = [\"docx\"]\n\n\
                        [numbering-groups.paper]\nvariants = [\"exam\", \"markscheme\"]\n\
                        shared-counters = [\"question\", \"part\", \"heading\", \"figure\"]\n";

const STYLES: &str = "heading { numbering: \"1.\"; }\n\
                      figure { numbering: \"1\"; placement: here; }\n\
                      .scheme { display: none; }\n\
                      @variant markscheme { .scheme { display: auto; } }\n";

fn world(styles: &str, text: &str) -> World {
    support::match_pdf_world(
        MANIFEST,
        &[
            ("styles/main.fsty", &format!("{STYLES}{styles}")),
            ("main.fol", text),
        ],
    )
}

/// The document, numbering and styles parts of a variant's file.
struct Parts {
    document: String,
    numbering: String,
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
        numbering: read("word/numbering.xml"),
        styles: read("word/styles.xml"),
    }
}

/// Each numbered paragraph's level and instance, in order.
fn numbered(document: &str) -> Vec<(u8, u32)> {
    document
        .split("<w:numPr>")
        .skip(1)
        .map(|rest| {
            let value = |key: &str| {
                let at = rest.find(key).unwrap() + key.len();
                rest[at..at + rest[at..].find('"').unwrap()].to_owned()
            };
            (
                value(r#"<w:ilvl w:val=""#).parse().unwrap(),
                value(r#"<w:numId w:val=""#).parse().unwrap(),
            )
        })
        .collect()
}

/// The list level and list of each numbered paragraph, by its own
/// numbering or its paragraph style's.
fn listed(parts: &Parts) -> Vec<(u8, u32)> {
    let value = |xml: &str, key: &str| -> Option<String> {
        let at = xml.find(key)? + key.len();
        Some(xml[at..at + xml[at..].find('"')?].to_owned())
    };
    let numbering = |xml: &str| -> Option<(u8, u32)> {
        let at = xml.find("<w:numPr>")?;
        let rest = &xml[at..at + xml[at..].find("</w:numPr>")?];
        Some((
            value(rest, r#"<w:ilvl w:val=""#).map_or(0, |v| v.parse().unwrap()),
            value(rest, r#"<w:numId w:val=""#)?.parse().unwrap(),
        ))
    };
    // A paragraph's own numbering, or that of its paragraph style, which
    // a numbered paragraph style (the exam's `Part`) carries.
    let of_style = |mut id: String| -> Option<(u8, u32)> {
        for _ in 0..8 {
            let key = format!(r#"w:styleId="{id}""#);
            let at = parts.styles.find(&key)?;
            let style = &parts.styles[at..at + parts.styles[at..].find("</w:style>")?];
            if let Some(found) = numbering(style) {
                return Some(found);
            }
            id = value(style, r#"<w:basedOn w:val=""#)?;
        }
        None
    };
    parts
        .document
        .split("<w:p>")
        .skip(1)
        .filter_map(|p| {
            let ppr = &p[..p.find("</w:pPr>").unwrap_or(0)];
            numbering(ppr).or_else(|| of_style(value(ppr, r#"<w:pStyle w:val=""#)?))
        })
        .collect()
}

/// Each instance's list and start overrides.
/// An instance's id, list and start overrides.
type InstanceOf = (u32, u32, Vec<(u8, u32)>);

fn instances(numbering: &str) -> Vec<InstanceOf> {
    numbering
        .split("<w:num ")
        .skip(1)
        .map(|rest| {
            let rest = &rest[..rest.find("</w:num>").unwrap()];
            let attr = |text: &str, key: &str| -> u32 {
                let at = text.find(key).unwrap() + key.len();
                text[at..at + text[at..].find('"').unwrap()]
                    .parse()
                    .unwrap()
            };
            let starts = rest
                .split("<w:lvlOverride ")
                .skip(1)
                .map(|o| {
                    (
                        attr(o, r#"w:ilvl=""#) as u8,
                        attr(o, r#"<w:startOverride w:val=""#),
                    )
                })
                .collect();
            (
                attr(rest, r#"w:numId=""#),
                attr(rest, r#"<w:abstractNumId w:val=""#),
                starts,
            )
        })
        .collect()
}

/// The exam of the fixture: Question 3, part 4(b) and Question 6 are the
/// mark scheme's.
const EXAM: &str = "#question[A.\n  #part(marks: 1)[A a.]\n  #part(marks: 1)[A b.]\n]\n\n\
                    #question[B.\n  #part(marks: 1)[B a.]\n]\n\n\
                    #question(class: \"scheme\")[C.\n  #part(marks: 1)[C a.]\n]\n\n\
                    #question[D.\n  #part(marks: 1)[D a.]\n  #part(class: \"scheme\", marks: 1)[D b.]\n  \
                    #part(marks: 1)[D c.]\n]\n\n\
                    #question[E.\n  #part(marks: 1)[E a.]\n]\n\n\
                    #question(class: \"scheme\")[F.\n  #part(marks: 1)[F a.]\n]\n\n\
                    #question[G.\n  #part(marks: 1)[G a.]\n]\n";

#[test]
fn a_gapped_exam_starts_instances_where_word_would_part_from_folio() {
    let world = world("", EXAM);
    let exam = compile(&world, "exam");
    // Questions at level 0 and parts at level 1 of one list, numbered by
    // Word from the label in their number's cell.
    assert!(
        exam.numbering.contains(r#"<w:lvlText w:val="%1"/>"#),
        "{}",
        exam.numbering
    );
    assert!(
        exam.numbering.contains(r#"<w:lvlText w:val="(%2)"/>"#),
        "{}",
        exam.numbering
    );
    assert!(
        exam.numbering
            .contains(r#"<w:numFmt w:val="lowerLetter"/>"#)
    );
    // 1 (a) (b) 2 (a) | 4 (a) | (c) | 5 (a) | 7 (a), as list Z of the
    // fixture.
    assert_eq!(
        listed(&exam),
        [
            (0, 1),
            (1, 1),
            (1, 1),
            (0, 1),
            (1, 1),
            (0, 2),
            (1, 2),
            (1, 3),
            (0, 4),
            (1, 4),
            (0, 5),
            (1, 5),
        ]
    );
    let starts: Vec<Vec<(u8, u32)>> = instances(&exam.numbering)
        .into_iter()
        .map(|(_, _, s)| s)
        .collect();
    assert_eq!(
        starts,
        [
            vec![],
            vec![(0, 4)],
            vec![(0, 4), (1, 3)],
            vec![(0, 5)],
            vec![(0, 7)],
        ]
    );
    // The numbers are Word's labels, not text.
    assert!(!exam.document.contains(">4<"), "{}", exam.document);
    // The mark scheme has no gap: one instance.
    let scheme = compile(&world, "markscheme");
    assert_eq!(instances(&scheme.numbering).len(), 1);
    assert_eq!(listed(&scheme).len(), 17);
}

#[test]
fn headings_are_a_list_linked_to_their_style() {
    let world = world(
        "",
        "= Kinematics\n\nText.\n\n= Dynamics\n\nText.\n\n\
         #heading(class: \"scheme\")[Worked answers]\n\n= Energy\n\nText.\n",
    );
    let exam = compile(&world, "exam");
    assert!(exam.numbering.contains(r#"<w:lvlText w:val="%1."/>"#));
    assert!(exam.numbering.contains(r#"<w:pStyle w:val="Heading1"/>"#));
    // Heading 1 names the first instance; Energy, after the gap, its own
    // with a start of 4, directly.
    let heading = &exam.styles[exam.styles.find(r#"w:styleId="Heading1""#).unwrap()..];
    let heading = &heading[..heading.find("</w:style>").unwrap()];
    assert!(heading.contains(r#"<w:numId w:val="1"/>"#), "{heading}");
    assert_eq!(numbered(&exam.document), [(0, 2)]);
    assert_eq!(instances(&exam.numbering)[1].2, vec![(0, 4)]);
    // The heading's number is not its text.
    assert!(!exam.document.contains("1. Kinematics"));
    assert!(exam.document.contains(">Kinematics<"));
}

#[test]
fn figure_numbers_are_seq_fields_reset_at_each_gap() {
    let world = world(
        "",
        "#figure(caption: [One.])[A.]\n\n#figure(caption: [Two.])[B.]\n\n\
         #figure(class: \"scheme\", caption: [Three.])[C.]\n\n#figure(caption: [Four.])[D.]\n",
    );
    let exam = compile(&world, "exam");
    let fields: Vec<&str> = exam
        .document
        .split("<w:instrText xml:space=\"preserve\">")
        .skip(1)
        .map(|rest| &rest[..rest.find('<').unwrap()])
        .collect();
    assert_eq!(
        fields,
        [
            " SEQ Figure \\* ARABIC ",
            " SEQ Figure \\* ARABIC ",
            " SEQ Figure \\* ARABIC \\r 4 ",
        ]
    );
    // The cached results are Folio's numbers.
    for n in ["1", "2", "4"] {
        assert!(
            exam.document
                .contains(&format!("<w:t xml:space=\"preserve\">{n}</w:t>")),
            "{n}"
        );
    }
    let scheme = compile(&world, "markscheme");
    assert!(!scheme.document.contains("\\r "));
}

#[test]
fn lists_restart_and_nest() {
    let world = world(
        "",
        "+ One.\n+ Two.\n  + Two a.\n  + Two b.\n\nText.\n\n+ Again.\n\n- A bullet.\n",
    );
    let exam = compile(&world, "exam");
    // The second list counts from 1 again: an instance of its own.
    let numbered = numbered(&exam.document);
    assert_eq!(numbered.len(), 6, "{}", exam.document);
    let instances = instances(&exam.numbering);
    assert!(
        instances.iter().any(|(_, _, s)| *s == vec![(0, 1)]),
        "{instances:?}"
    );
    assert!(exam.numbering.contains(r#"<w:numFmt w:val="bullet"/>"#));
    assert!(exam.numbering.contains(r#"<w:lvlText w:val="•"/>"#));
    assert!(!exam.document.contains(">1. "), "{}", exam.document);
}

#[test]
fn a_list_numbered_otherwise_is_a_list_of_its_own() {
    let world = world(
        "figure enum { numbering: \"(i)\"; }\n",
        "+ One.\n+ Two.\n\nText.\n\n#figure[\n+ First.\n+ Second.\n]\n",
    );
    let exam = compile(&world, "exam");
    assert_eq!(numbered(&exam.document).len(), 4, "{}", exam.document);
    assert_eq!(exam.numbering.matches("<w:abstractNum ").count(), 2);
    assert!(exam.numbering.contains(r#"<w:lvlText w:val="(%1)"/>"#));
    assert!(exam.numbering.contains(r#"<w:numFmt w:val="lowerRoman"/>"#));
}

#[test]
fn numbers_word_cannot_show_stay_text() {
    // Folio's symbols (*, †) are no Word number format.
    let world = world("enum { numbering: \"*\"; }\n", "+ One.\n+ Two.\n");
    let exam = compile(&world, "exam");
    assert!(numbered(&exam.document).is_empty(), "{}", exam.document);
    assert!(exam.document.contains("†"), "{}", exam.document);
}

/// The definition of level `level` of the first list.
fn level(numbering: &str, level: u8) -> &str {
    let at = numbering
        .find(&format!(r#"<w:lvl w:ilvl="{level}">"#))
        .unwrap();
    &numbering[at..at + numbering[at..].find("</w:lvl>").unwrap()]
}

const UNNUMBERED: &str = "heading[level=2] { numbering: none; }\n\
                          heading[level=3] { numbering: \"1.1\"; }\n";

#[test]
fn word_counts_an_unnumbered_heading_a_lower_number_shows() {
    let text = "= A\n\n== B\n\n=== C\n\n=== D\n\n== E\n\n=== F\n\n= G\n\n== H\n\n=== I\n";
    let exam = compile(&world(UNNUMBERED, text), "exam");
    // 1, (1.1), 1.1.1, 1.1.2, (1.2), 1.2.1, 2, (2.1), 2.1.1 without a
    // start override: Word reads none for a level no paragraph has (#1729).
    assert_eq!(
        listed(&exam),
        [0, 1, 2, 2, 1, 2, 0, 1, 2].map(|level| (level, 1))
    );
    assert_eq!(instances(&exam.numbering), [(1, 0, vec![])]);
    let hidden = level(&exam.numbering, 1);
    assert!(hidden.contains(r#"<w:lvlText w:val=""/>"#), "{hidden}");
    assert!(hidden.contains(r#"<w:suff w:val="nothing"/>"#), "{hidden}");
    assert!(hidden.contains(r#"<w:pStyle w:val="Heading2"/>"#));
}

#[test]
fn an_unnumbered_heading_no_number_shows_is_in_no_list() {
    let text = "= A\n\n== B\n\n= C\n\n== D\n";
    let exam = compile(
        &world("heading[level=2] { numbering: none; }\n", text),
        "exam",
    );
    assert_eq!(listed(&exam), [(0, 1), (0, 1)]);
}

#[test]
fn a_value_no_paragraph_has_starts_a_list_of_its_own() {
    // P is 1.2 without a number, where B gives its level a label: it is in
    // no list, so no paragraph gives C and D, 1.2.1 and 1.2.2, their second
    // level. E is 1.3 in the headings' list again.
    let styles = "heading[level=3] { numbering: \"1.1\"; }\n\
                  heading.plain { numbering: none; }\n";
    let text = "= A\n\n== B\n\n#heading(class: \"plain\", level: 2)[P]\n\n=== C\n\n=== D\n\n\
                == E\n\n=== F\n";
    let exam = compile(&world(styles, text), "exam");
    let all = instances(&exam.numbering);
    let own: Vec<_> = all.iter().filter(|(_, list, _)| *list != 0).collect();
    let [(id, list, starts)] = own[..] else {
        panic!("one list of its own: {all:?}");
    };
    assert!(starts.is_empty(), "{all:?}");
    assert_eq!(listed(&exam)[2..4], [(2, *id), (2, *id)]);
    let at = format!(r#"<w:abstractNum w:abstractNumId="{list}">"#);
    let definition = &exam.numbering[exam.numbering.find(&at).unwrap()..];
    assert!(level(definition, 1).contains(r#"<w:start w:val="2"/>"#));
    assert!(!level(definition, 2).contains("w:pStyle"));
}

/// The paragraph that shows `text`, from its properties on.
fn paragraph<'a>(document: &'a str, text: &str) -> &'a str {
    document
        .split("<w:p>")
        .find(|p| p.contains(text))
        .unwrap_or_else(|| panic!("no {text} in {document}"))
}

/// Markers in the line, not hanging as the base stylesheet sets them.
const INSIDE: &str = "list-item, enum-item { marker-position: inside; }\n";

#[test]
fn list_items_stand_where_layout_sets_them() {
    let text = "Before.\n\n- One\n  - Deeper\n\n  More of one.\n\n+ First\n";
    let parts = compile(
        &world(
            &format!("{INSIDE}list, enum {{ padding-start: 20pt; }}"),
            text,
        ),
        "markscheme",
    );
    let left = |text: &str, twips: u32| {
        let p = paragraph(&parts.document, text);
        assert!(p.contains(&format!("<w:ind w:left=\"{twips}\"/>")), "{p}");
    };
    left(">One<", 400);
    left(">Deeper<", 800);
    left(">More of one.<", 400);
    left(">First<", 400);
    // A space after the marker, as in Folio's lines.
    assert!(!parts.document.contains("w:hanging"), "{}", parts.document);
    assert!(
        parts
            .numbering
            .contains("<w:suff w:val=\"space\"/><w:lvlText w:val=\"•\"/>"),
        "{}",
        parts.numbering
    );
}

#[test]
fn a_list_without_padding_is_not_indented() {
    let parts = compile(
        &world(
            &format!("{INSIDE}list {{ padding-start: 0pt; }}"),
            "- One\n",
        ),
        "markscheme",
    );
    let p = paragraph(&parts.document, ">One<");
    assert!(!p.contains("<w:ind "), "{p}");
}

/// Word draws one frame around paragraphs only where their first lines
/// start together (#1741).
#[test]
fn items_in_a_frame_hang_from_its_edge() {
    let text = "#element card() { kind: block }\n\n\
                #card[Need:\n\n- One\n  - Deeper\n\n+ First\n]\n";
    let styles = "list, enum { padding-start: 20pt; }\n\
                  card { padding: 5pt; border: 0.5pt solid; }\n";
    let parts = compile(&world(&format!("{INSIDE}{styles}"), text), "markscheme");
    let mut edges = Vec::new();
    for (text, stop) in [(">One<", 400), (">Deeper<", 800), (">First<", 400)] {
        let p = paragraph(&parts.document, text);
        let value = |name: &str| -> i32 {
            let (_, rest) = p
                .split_once(name)
                .unwrap_or_else(|| panic!("{name} in {p}"));
            rest.split('"').next().unwrap().parse().unwrap()
        };
        assert_eq!(value("w:hanging=\""), stop, "{p}");
        assert_eq!(value("<w:tab w:val=\"left\" w:pos=\""), stop, "{p}");
        edges.push(value("w:left=\"") - stop);
    }
    assert!(edges.iter().all(|e| *e == edges[0]), "{edges:?}");
    for label in ["&#9;•", "&#9;–", "&#9;%1."] {
        assert!(
            parts
                .numbering
                .contains(&format!("<w:lvlText w:val=\"{label}\"/>")),
            "{label} in {}",
            parts.numbering
        );
    }
}

/// A marker that hangs by a gutter in a frame keeps both its places: a tab
/// to the marker's, and one after it to the text's.
#[test]
fn a_hanging_item_in_a_frame_keeps_its_gutter() {
    let text = "#element card() { kind: block }\n\n#card[Need:\n\n- One\n]\n";
    let styles = "list { padding-start: 20pt; }\n\
                  list-item { marker-position: hanging 10pt; }\n\
                  card { padding: 5pt; border: 0.5pt solid; }\n";
    let parts = compile(&world(&format!("{INSIDE}{styles}"), text), "markscheme");
    let p = paragraph(&parts.document, ">One<");
    assert!(p.contains("w:hanging=\"600\""), "{p}");
    assert!(p.contains("<w:tab w:val=\"left\" w:pos=\"400\"/>"), "{p}");
    assert!(!parts.numbering.contains("w:suff"), "{}", parts.numbering);
}

/// A framed block in an exam's part starts at the part's indent, and so do
/// the items in it.
#[test]
fn items_in_a_frame_in_a_part_hang_from_its_edge() {
    let text = "#element card() { kind: block }\n\n\
                #question[Q.\n\n#part[P.\n\n#card[Need:\n\n- One\n]]]\n";
    let styles = "list { padding-start: 20pt; }\n\
                  card { padding: 5pt; border: 0.5pt solid; }\n";
    let parts = compile(&world(&format!("{INSIDE}{styles}"), text), "markscheme");
    let left = |p: &str| -> i32 {
        let (_, rest) = p.split_once("w:left=\"").unwrap_or_else(|| panic!("{p}"));
        rest.split('"').next().unwrap().parse().unwrap()
    };
    let item = paragraph(&parts.document, ">One<");
    assert!(item.contains("w:hanging=\"400\""), "{item}");
    let need = paragraph(&parts.document, ">Need:<");
    assert_eq!(left(item) - 400, left(need), "{item}\n{need}");
}

/// Styles whose list markers hang by 18pt and 4pt, the narrow ones wider
/// than that.
const HUNG: &str = "enum { padding-start: 0pt; }\n\
                    enum-item { marker-position: hanging 18pt; }\n\
                    .narrow enum-item { marker-position: hanging 4pt; }\n\
                    .inline enum-item { marker-position: inside; }\n";

/// The value of `name` where it first stands in `xml`.
fn value(xml: &str, name: &str) -> i32 {
    let (_, rest) =
        (xml.split_once(&format!("{name}=\""))).unwrap_or_else(|| panic!("{name} in {xml}"));
    rest.split('"').next().unwrap().parse().unwrap()
}

/// An item that starts with a display formula is a table row, its numbered
/// paragraph in a cell beside the formula's (D-1750-1): Word sets a formula
/// in a numbered paragraph inline.
#[test]
fn an_item_that_is_a_formula_is_a_table_row() {
    let text = "+ One\n+ $ s = u t $\n+ $ v = u + a t $\n\n  Below.\n+ Four\n";
    let parts = compile(&world(HUNG, text), "markscheme");
    let tables: Vec<&str> = (parts.document.split("<w:tbl>").skip(1))
        .map(|t| t.split("</w:tbl>").next().unwrap())
        .collect();
    assert_eq!(tables.len(), 2, "{}", parts.document);
    for table in tables {
        let cells: Vec<&str> = table.split("<w:tc>").skip(1).collect();
        assert_eq!(cells.len(), 2, "{table}");
        assert_eq!(value(cells[0], "<w:tcW w:w"), 360, "{table}");
        assert!(cells[0].contains("<w:numPr>"), "{table}");
        assert!(!cells[0].contains("<m:oMath"), "{table}");
        assert!(cells[1].contains("<m:oMathPara "), "{table}");
        assert!(!cells[1].contains("<w:numPr>"), "{table}");
        assert!(table.contains(r#"<w:vAlign w:val="center"/>"#), "{table}");
        assert!(!table.contains("w:tblBorders"), "{table}");
    }
    // One list counts them all.
    let numbered = numbered(&parts.document);
    assert_eq!(numbered.len(), 4, "{numbered:?}");
    assert!(numbered.iter().all(|n| *n == numbered[0]), "{numbered:?}");
    // The rest of the item stays a paragraph at its text.
    let below = paragraph(&parts.document, ">Below.<");
    assert!(below.contains("<w:ind w:left=\"360\"/>"), "{below}");
}

/// A heading is on the page of the formula below it (#1895): it keeps with
/// the next, and so does each empty paragraph Folio writes between them,
/// whether the formula is a paragraph, a table row or in a box.
#[test]
fn a_heading_keeps_with_the_formula_below_it() {
    let styles = format!(
        "{HUNG}.numbered math {{ numbering: \"(1)\"; }}\n\
         card {{ border: 1pt solid #000000; background: #eeeeee; padding: 6pt; }}\n\
         round {{ border: 1pt solid #000000; border-radius: 5pt; padding: 6pt; }}\n"
    );
    let formula = "$ F = m a $";
    for body in [
        formula.to_owned(),
        format!("#section(class: \"numbered\")[\n{formula}\n]"),
        format!("+ {formula}"),
        format!("- {formula}"),
        format!("#card[{formula}]"),
        format!("#card[\n+ {formula}\n]"),
        format!("#round[{formula}]"),
    ] {
        let text = format!(
            "#element card() {{ kind: block\n body: blocks }}\n\
             #element round() {{ kind: block\n body: blocks }}\n\n\
             = Heading\n\n{body}\n"
        );
        let parts = compile(&world(&styles, &text), "markscheme");
        let at = parts.document.find(">Heading<").unwrap();
        let start = parts.document[..at].rfind("<w:p>").unwrap();
        // Up to the formula, or the row of the table that holds it.
        let end = ["<m:oMathPara ", "<w:tbl>"]
            .iter()
            .filter_map(|end| parts.document[at..].find(end))
            .min()
            .unwrap_or_else(|| panic!("no formula: {body}"));
        let between = &parts.document[start..at + end];
        for paragraph in between.split_inclusive("</w:p>") {
            if !paragraph.contains("</w:p>") {
                continue;
            }
            let style = (paragraph.split("<w:pStyle w:val=\"").nth(1))
                .map(|rest| rest.split('"').next().unwrap())
                .map(|id| based_on(&parts.styles, id));
            assert!(
                paragraph.contains("<w:keepNext/>")
                    || style.is_some_and(|s| s.contains("<w:keepNext/>")),
                "{body}: {paragraph}"
            );
        }
    }
}

/// A style of `styles.xml` with the styles it is based on.
fn based_on(styles: &str, id: &str) -> String {
    let at = styles.find(&format!("w:styleId=\"{id}\"")).unwrap();
    let style = styles[at..].split("</w:style>").next().unwrap();
    let base = style.split("<w:basedOn w:val=\"").nth(1);
    let base = base.map(|rest| based_on(styles, rest.split('"').next().unwrap()));
    format!("{style}{}", base.unwrap_or_default())
}

/// Between two such rows stands the space Folio's layout has there: Word
/// needs a paragraph to part two tables.
#[test]
fn formula_items_in_a_row_keep_the_space_between_them() {
    let styles = format!("{HUNG}enum-item {{ space-before: 6pt; space-after: 6pt; }}\n");
    let text = "+ $ s = u t $\n+ $ v = u + a t $\n";
    let parts = compile(&world(&styles, text), "markscheme");
    let (_, rest) = parts.document.split_once("</w:tbl>").unwrap();
    let (between, _) = rest.split_once("<w:tbl>").unwrap();
    assert_eq!(
        value(between, "w:before") + value(between, "w:line"),
        // The items' 6pt and, as between lines of text, the leading of
        // 0.65em (D-1981-1).
        264,
        "{between}"
    );
}

/// A marker in its line makes a row too, and leaves the formula in the
/// middle of the item: as much room after it as the marker takes before it.
#[test]
fn a_formula_beside_a_marker_in_its_line_stays_centred() {
    let text = "#section(class: \"inline\")[\n+ $ s = u t $\n]\n";
    let parts = compile(&world(HUNG, text), "markscheme");
    let cells: Vec<&str> = parts.document.split("<w:tc>").skip(1).collect();
    assert_eq!(cells.len(), 2, "{}", parts.document);
    let (_, margins) = cells[1].split_once("<w:tcMar>").unwrap();
    let (_, right) = margins.split_once("<w:right").unwrap();
    assert_eq!(
        value(cells[0], "<w:tcW w:w"),
        value(right, "w:w"),
        "{}",
        parts.document
    );
}

/// The rows of the items that are formulas, `<w:tbl>` to `</w:tbl>`.
fn rows(document: &str) -> Vec<&str> {
    (document.split("<w:tbl>").skip(1))
        .map(|t| t.split("</w:tbl>").next().unwrap())
        .collect()
}

/// In a frame Word draws around paragraphs, which a table would break in
/// two, the formula stays a paragraph in it, its number reported.
#[test]
fn a_formula_item_in_a_frame_of_words_stays_in_it() {
    let styles = format!("{HUNG}.box {{ border: 1pt solid #112233; padding: 6pt; }}\n");
    let text = "#section(class: \"box\")[\nAbove.\n\n+ $ s = u t $\n+ Below.\n\n\
                #grid(column-tracks: (1fr, 1fr))[\n| a | b |\n]\n]\n";
    let world = world(&styles, text);
    let parts = compile(&world, "markscheme");
    assert!(
        !(rows(&parts.document).iter()).any(|r| r.contains("<m:oMath")),
        "{}",
        parts.document
    );
    assert!(reports_numbering(&world), "{}", parts.document);
}

/// In a frame that shapes behind the text draw (D-1767-1) it is a row, its
/// cells without the frame's sides, and the frame's padding stands below
/// the last one.
#[test]
fn formula_items_in_a_frame_of_shapes_are_rows_in_it() {
    let styles = format!("{HUNG}.box {{ border: 1pt solid #112233; padding: 6pt; }}\n");
    let text = "#section(class: \"box\")[\nAbove.\n\n+ $ s = u t $\n]\n\nAfter.\n";
    let world = world(&styles, text);
    let parts = compile(&world, "markscheme");
    let rows = rows(&parts.document);
    assert_eq!(rows.len(), 1, "{}", parts.document);
    assert!(!reports_numbering(&world), "{}", parts.document);
    assert_eq!(value(rows[0], "<w:tblInd w:w"), 140, "{}", rows[0]);
    assert!(
        rows[0].contains(r#"<w:ind w:left="360" w:hanging="360"/>"#),
        "{}",
        rows[0]
    );
    assert!(!rows[0].contains("<wp:anchor"), "{}", rows[0]);
    let (_, below) = parts.document.split_once("</w:tbl>").unwrap();
    let foot = below.split("</w:p>").next().unwrap();
    assert_eq!(value(foot, "w:line"), 140, "{foot}");
    // The cells' paragraphs are in `Normal`, with no indent of the frame's.
    assert!(!rows[0].contains("<w:pStyle"), "{}", rows[0]);
}

/// What stands above and below the row of an item in a frame that shapes
/// draw: an empty paragraph as tall as the border and padding there, those
/// of the blocks inside too, or none where there is neither at the foot.
#[test]
fn a_frame_of_shapes_has_its_padding_around_a_formula_item() {
    let sides = |styles: &str, text: &str| {
        let parts = compile(&world(&format!("{HUNG}{styles}"), text), "markscheme");
        let document = parts.document;
        assert_eq!(rows(&document).len(), 1, "{document}");
        let (above, _) = document.split_once("<w:tbl>").unwrap();
        let (_, below) = document.split_once("</w:tbl>").unwrap();
        let above = above.rsplit("<w:p>").next().unwrap().to_owned();
        (above, below.split("</w:p>").next().unwrap().to_owned())
    };
    let boxed = "Before.\n\n#section(class: \"box\")[\n+ $ s = u t $\n]\n\nAfter.\n";

    // The padding of the list inside the frame.
    let padded = ".box { border: 1pt solid; padding: 6pt; }\n\
                  enum { padding: 4pt 0pt 12pt; }\n";
    let (above, below) = sides(padded, boxed);
    assert_eq!(value(&above, "w:line"), 220, "{above}");
    assert_eq!(value(&below, "w:line"), 380, "{below}");

    // No border or padding above and below: the spaces are one.
    let flat = ".box { border-left: 2pt solid; padding: 0pt 0pt 0pt 8pt; }\n\
                enum { space-before: 10pt; space-after: 10pt; }\n";
    let (above, below) = sides(flat, boxed);
    assert!(above.contains("<wp:anchor"), "{above}");
    assert!(!above.contains(r#"w:after="200""#), "{above}");
    assert!(below.contains(">After.<"), "{below}");

    // The foot is kept with what follows its frame.
    let kept = ".box { border: 1pt solid; padding: 6pt; keep-with-next: true; }\n";
    let (_, below) = sides(kept, boxed);
    assert_eq!(value(&below, "w:line"), 140, "{below}");
    assert!(below.contains("<w:keepNext/>"), "{below}");

    // A float written after the row leaves the flow.
    let floated = "#section(class: \"box\")[\n+ $ s = u t $\n\n#figure(placement: \"top\")[Aside.]\n]\n\nAfter.\n";
    let (_, below) = sides(".box { border: 1pt solid; padding: 6pt; }\n", floated);
    assert!(below.contains(r#"w:line="140""#), "{below}");
}

/// A frame of the formula's own is anchored above its row, by its padding.
#[test]
fn a_formula_item_with_its_own_frame_stands_in_it() {
    let styles = format!("{HUNG}math {{ border: 1pt solid; padding: 6pt; }}\n");
    let parts = compile(
        &world(&styles, "Before.\n\n+ $ s = u t $\n\nAfter.\n"),
        "markscheme",
    );
    assert_eq!(rows(&parts.document).len(), 1, "{}", parts.document);
    let (above, below) = parts.document.split_once("<w:tbl>").unwrap();
    let strut = above.rsplit("<w:p>").next().unwrap();
    assert_eq!(value(strut, "w:line"), 140, "{strut}");
    assert!(strut.contains("<wp:anchor"), "{strut}");
    assert!(!below.contains("<wp:anchor"), "{below}");
}

/// The empty paragraphs above and below the row are whole grid lines, as the
/// row is, so that what follows stands on the grid.
#[test]
fn a_formula_item_in_a_frame_of_shapes_keeps_the_grid() {
    let styles = format!(
        "{HUNG}page {{ baseline-grid: 14pt; }}\n\
         enum, enum-item, math {{ space-before: 0pt; space-after: 0pt; }}\n\
         .box {{ border: 1pt solid; padding: 6pt; }}\n"
    );
    let text = "#section(class: \"box\")[\n+ $ s = u t $\n]\n\nAfter.\n";
    let parts = compile(&world(&styles, text), "markscheme");
    let (above, below) = parts.document.split_once("<w:tbl>").unwrap();
    let (_, below) = below.split_once("</w:tbl>").unwrap();
    for edge in [above.rsplit("<w:p>").next(), below.split("</w:p>").next()] {
        let edge = edge.unwrap();
        let tall = value(edge, "w:line") + value(edge, "w:after");
        assert_eq!(tall % 280, 0, "{edge}");
    }

    // One without a top border or padding takes no line of it.
    let flat = styles.replace("padding: 6pt", "border-top: none; padding: 0pt 0pt 6pt");
    let parts = compile(&world(&flat, text), "markscheme");
    let (above, _) = parts.document.split_once("<w:tbl>").unwrap();
    let strut = above.rsplit("<w:p>").next().unwrap();
    assert_eq!(value(strut, "w:line"), 20, "{strut}");
    assert!(!strut.contains("w:after=\"2"), "{strut}");
}

/// A page that holds only such rows of a frame has its part of the shapes,
/// anchored at the text after the frame or, without any, at its foot.
#[test]
fn a_frame_of_formula_items_goes_on_to_the_next_page() {
    let styles = format!("{HUNG}.box {{ border: 1pt solid; padding: 6pt; }}\n");
    for after in ["", "\nAfter.\n"] {
        let items = "+ $ s = u t $\n".repeat(45);
        let text = format!("#section(class: \"box\")[\n{items}]\n{after}");
        let world = world(&styles, &text);
        let parts = compile(&world, "markscheme");
        assert_eq!(rows(&parts.document).len(), 45);
        // A group of shapes and its picture on each of the two pages.
        assert_eq!(parts.document.matches("<wp:anchor").count(), 4, "{after}");
    }
}

/// A block's `width` holds for the row of an item in it, as for the
/// paragraphs beside it.
#[test]
fn a_formula_item_takes_the_width_around_it() {
    let styles = format!("{HUNG}.slim {{ width: 200pt; padding-start: 10pt; }}\n");
    let text = "#section(class: \"slim\")[\n+ One.\n+ $ s = u t $\n]\n";
    let parts = compile(&world(&styles, text), "markscheme");
    let rows = rows(&parts.document);
    assert_eq!(rows.len(), 1, "{}", parts.document);
    assert!(rows[0].contains(r#"<w:tblInd w:w="200""#), "{}", rows[0]);
    let widths: i32 = (rows[0].split("<w:gridCol ").skip(1))
        .map(|c| value(c, "w:w"))
        .sum();
    assert_eq!(widths, 3800, "{}", rows[0]);
    let one = paragraph(&parts.document, ">One.<");
    assert!(one.contains(r#"w:left="560""#), "{one}");
}

/// The innermost `width` around the row holds, and one of the formula's own
/// leaves the number in the gutter before it.
#[test]
fn a_formula_item_stands_in_nested_and_its_own_widths() {
    let row = |styles: &str, text: &str| {
        let parts = compile(&world(&format!("{HUNG}{styles}"), text), "markscheme");
        let row = rows(&parts.document)[0].to_owned();
        let widths: i32 = (row.split("<w:gridCol ").skip(1))
            .map(|c| value(c, "w:w"))
            .sum();
        let indent = row.split_once("<w:tblInd w:w=\"");
        let indent = indent.map_or(0, |(_, i)| i.split('"').next().unwrap().parse().unwrap());
        (indent, widths)
    };
    let nested = "#section(class: \"wide\")[\nAbove.\n\n#section(class: \"slim\")[\n\
                  + $ s = u t $\n]\n]\n";
    let widths = ".wide { width: 300pt; }\n.slim { width: 200pt; }\n";
    assert_eq!(row(widths, nested), (0, 4000));
    // The gutter of 18pt, then the formula's box.
    let own = "math { width: 200pt; }\n";
    assert_eq!(row(own, "+ $ s = u t $\n"), (0, 4360));
}

/// A list's own item in a component's stands where the list's text items
/// do, its number in its line.
#[test]
fn a_formula_item_in_a_part_starts_with_its_list() {
    let text = "#question(marks: 2)[Find it. #part(marks: 2)[Two.\n\n+ One.\n+ $ s = u t $\n]]\n";
    let parts = compile(&world("", text), "exam");
    let rows = rows(&parts.document);
    let row = rows.iter().rfind(|r| r.contains("<m:oMathPara ")).unwrap();
    let one = paragraph(&parts.document, ">One.<");
    let hanging = match one.contains("w:hanging") {
        true => value(one, "w:hanging"),
        false => 0,
    };
    assert_eq!(
        value(row, "<w:tblInd w:w"),
        value(one, "w:left") - hanging,
        "{one}"
    );
}

/// On a baseline grid the row is whole grid lines tall, and it is kept with
/// what follows where its list is.
#[test]
fn a_formula_item_keeps_the_grid_and_its_keeps() {
    let styles =
        format!("page {{ baseline-grid: 14pt; }}\n{HUNG}enum {{ keep-with-next: true; }}\n");
    let text = "+ One.\n+ $ s = u / t $\n\nAfter.\n";
    let parts = compile(&world(&styles, text), "markscheme");
    let rows = rows(&parts.document);
    let height = value(rows[0], "<w:trHeight w:val");
    assert!(height > 0 && height % 280 == 0, "{}", rows[0]);
    assert_eq!(rows[0].matches("<w:keepNext/>").count(), 2, "{}", rows[0]);

    let text = "+ $ s = u / t $\n+ Last.\n\nAfter.\n";
    let parts = compile(&world(&styles, text), "markscheme");
    assert!(
        !parts
            .document
            .split("</w:tbl>")
            .next()
            .unwrap()
            .contains("<w:keepNext/>")
    );
}

/// An exam's part that starts with a formula has its marks on a line above
/// it, which takes its number, as on the page; the formula stays a
/// paragraph.
#[test]
fn a_part_that_starts_with_a_formula_is_numbered_at_its_marks() {
    let text =
        "#question(marks: 4)[Find it. #part(marks: 2)[Say.] #part(marks: 2)[\n$ s = u t $\n]]\n";
    let world = world("", text);
    let parts = compile(&world, "exam");
    assert!(
        !parts.document.contains("FormulaItem"),
        "{}",
        parts.document
    );
    let (above, _) = parts.document.split_once("<m:oMathPara ").unwrap();
    let marks = above.rsplit("<w:p>").nth(1).unwrap();
    assert!(marks.contains("<w:numPr>"), "{marks}");
    assert!(marks.contains("[2]"), "{marks}");
    // The number ends before the text's place, where Word takes the tab
    // after it: no stop but the marks' is left for the tab before them.
    assert!(!marks.contains("<w:tab w:val=\"left\""), "{marks}");
    assert!(marks.contains("<w:tab w:val=\"right\""), "{marks}");
    assert_eq!(numbered(&parts.document).len(), 2, "{}", parts.document);
}

/// A number Word's lists cannot show does not go to the line of the marks:
/// it is text beside the formula.
#[test]
fn a_parts_number_word_cannot_show_stays_beside_its_formula() {
    let text = "#question(marks: 2)[Find it. #part(marks: 2)[\n$ s = u t $\n]]\n";
    let world = world("part { numbering: \"*\"; }\n", text);
    let parts = compile(&world, "exam");
    let (above, _) = parts.document.split_once("<m:oMathPara ").unwrap();
    assert!(above.contains(">*"), "{}", parts.document);
}

/// The number and the formula of a row are single-spaced, the number with
/// the room above it that Word leaves above a formula, so that they stand
/// level beside a tall formula too, in a row no lower than the formula's
/// box.
#[test]
fn a_formula_items_number_is_level_with_it() {
    let styles = format!("doc {{ font-size: 10pt; }}\n{HUNG}");
    let parts = compile(&world(&styles, "+ $ s = u / t $\n"), "markscheme");
    let row = rows(&parts.document)[0];
    assert_eq!(row.matches(r#"w:line="240" w:lineRule="auto""#).count(), 2);
    let number = row.split("</w:p>").next().unwrap();
    assert_eq!(value(number, "w:before"), 60, "{number}");
    assert!(value(row, "<w:trHeight w:val") > 200, "{row}");
}

/// Beside a formula no taller than a line of text the number has no such
/// room above it.
#[test]
fn the_number_of_a_low_formula_has_no_space_above_it() {
    let styles = format!("doc {{ font-size: 10pt; }}\n{HUNG}");
    let parts = compile(&world(&styles, "+ $ v = u + a t $\n"), "markscheme");
    let row = rows(&parts.document)[0];
    assert_eq!(row.matches(r#"w:line="240" w:lineRule="auto""#).count(), 2);
    let number = row.split("</w:p>").next().unwrap();
    assert!(!number.contains("w:before=\"6"), "{number}");
}

/// Whether the mark scheme's export report says an item's number is left out.
fn reports_numbering(world: &World) -> bool {
    let key = folio::BuildKey {
        variant: Some(Name::new("markscheme").unwrap()),
        target: Target::Docx,
        version: None,
    };
    let reports = folio::export_report(world, [key]).unwrap();
    reports[0].items.iter().any(|item| {
        matches!(
            &item.item,
            folio_ooxml::report::ReportItem::Unsupported { property, element, .. }
                if property == "numbering" && element == "enum-item"
        )
    })
}

/// The number of a formula item where it can be no row, over the ruled
/// lines of an answer space, is in the export report.
#[test]
fn a_formula_item_over_ruled_lines_reports_its_number() {
    let styles = format!("{HUNG}answer {{ display: overlay; min-height: 80pt; rule-lines: 4; }}\n");
    let text = "#question(marks: 2)[Find it. #part(marks: 2)[Now. #answer[\n+ $ s = u t $\n]]]\n";
    let world = world(&styles, text);
    let parts = compile(&world, "markscheme");
    assert!(reports_numbering(&world), "{}", parts.document);
}

/// The tab after a number wider than its gutter stops where the number and
/// its space end, not at Word's next default stop (D-1751-1).
#[test]
fn a_number_wider_than_its_gutter_has_a_tab_stop_after_it() {
    let text = "+ Wide enough.\n\n#section(class: \"narrow\")[\n+ Too narrow.\n]\n";
    let parts = compile(&world(HUNG, text), "markscheme");
    let wide = paragraph(&parts.document, ">Wide enough.<");
    assert!(!wide.contains("<w:tab "), "{wide}");
    let narrow = paragraph(&parts.document, ">Too narrow.<");
    assert!(
        narrow.contains("<w:ind w:left=\"80\" w:hanging=\"80\"/>"),
        "{narrow}"
    );
    let stop = value(narrow, "<w:tab w:val=\"left\" w:pos");
    assert!((120..360).contains(&stop), "{narrow}");
}

/// Markers hang by default (D-1741-2): the later lines of an item start
/// under its text, a gutter of 1.5em after its marker.
#[test]
fn markers_hang_by_default() {
    let text = "- One\n  - Deeper\n\n+ First\n";
    let parts = compile(&world("doc { font-size: 10pt; }", text), "markscheme");
    for (text, left) in [(">One<", 600), (">Deeper<", 1200), (">First<", 600)] {
        let p = paragraph(&parts.document, text);
        let indent = format!("<w:ind w:left=\"{left}\" w:hanging=\"300\"/>");
        assert!(p.contains(&indent), "{p}");
    }
}

/// The instructions of a document's fields, in order.
fn instructions(document: &str) -> Vec<&str> {
    document
        .split("<w:instrText xml:space=\"preserve\">")
        .skip(1)
        .map(|rest| rest[..rest.find('<').unwrap()].trim())
        .collect()
}

/// The text of a document's runs, field results among it.
fn text(document: &str) -> String {
    document
        .split("<w:t xml:space=\"preserve\">")
        .skip(1)
        .map(|rest| rest[..rest.find("</w:t>").unwrap()].replace('\u{a0}', " "))
        .collect()
}

/// #1007, D-1007-2: the number of a figure counted within its chapter is a
/// `STYLEREF` field of the chapter's heading and a `SEQ` field that starts
/// again at each, and a reference to it one field to both.
#[test]
fn numbers_within_chapters_are_fields_of_the_heading_and_the_sequence() {
    let world = world(
        "heading[level=1] { counters-within: figure, equation; }\nmath { numbering: \"(1)\"; }\n",
        "= Kinematics\n\n$ a = b $ <eq>\n\n#figure(caption: [One.])[A.]\n\n\
         #figure(class: \"scheme\", caption: [Two.])[B.]\n\n#figure(caption: [Three.])[C.]\n\n\
         Text.\n\n= Dynamics\n\n#figure(caption: [Four.])[D.] <fig>\n\n\
         See @fig and @eq.\n",
    );
    let exam = compile(&world, "exam");
    assert_eq!(
        instructions(&exam.document),
        [
            "STYLEREF 1 \\s",
            "SEQ Equation \\* ARABIC \\s 1",
            "STYLEREF 1 \\s",
            "SEQ Figure \\* ARABIC \\s 1",
            "STYLEREF 1 \\s",
            "SEQ Figure \\* ARABIC \\r 3 \\s 1",
            "STYLEREF 1 \\s",
            "SEQ Figure \\* ARABIC \\s 1",
            "REF fig \\h \\* MERGEFORMAT",
            "REF eq \\h \\* MERGEFORMAT",
        ],
        "{}",
        exam.document
    );
    let text = text(&exam.document);
    assert!(text.contains("Figure 1.3: Three."), "{text}");
    assert!(text.contains("Figure 2.1: Four."), "{text}");
    assert!(text.contains("See Figure 2.1 and Equation 1.1."), "{text}");
}

/// Where Word would show another number for the chapter, that part is text:
/// under a heading in a style based on *Heading 1*, before a chapter's first
/// section, and within an element that is no heading.
#[test]
fn a_chapter_word_cannot_show_stays_text() {
    let world = world(
        "heading.appendix { numbering: \"A\"; color: #ff0000; counter-reset: heading; }\n\
         heading[level=2] { numbering: \"1.1\"; }\n\
         heading { counters-within: figure; }\n",
        "= Kinematics\n\n#figure(caption: [One.])[A.]\n\n\
         #heading(level: 1, class: \"appendix\")[Data]\n\n#figure(caption: [Two.])[B.]\n\n\
         #figure(caption: [Three.])[C.]\n\n= Energy\n\n== Work\n\n#figure(caption: [Four.])[D.]\n",
    );
    let exam = compile(&world, "exam");
    assert_eq!(
        instructions(&exam.document),
        [
            "STYLEREF 1 \\s",
            "SEQ Figure \\* ARABIC \\s 1",
            "SEQ Figure \\* ARABIC \\r 1",
            "SEQ Figure \\* ARABIC",
            "STYLEREF 2 \\s",
            "SEQ Figure \\* ARABIC \\s 2",
        ],
        "{}",
        exam.document
    );
    let text = text(&exam.document);
    for caption in ["1.1: One.", "A.1: Two.", "A.2: Three.", "2.1.1: Four."] {
        assert!(
            text.contains(&format!("Figure {caption}")),
            "{caption}: {text}"
        );
    }
}

/// The number of a formula in a footnote is text, with its chapter's.
#[test]
fn a_number_in_a_footnote_is_text() {
    let world = world(
        "heading { counters-within: equation; }\nmath { numbering: \"(1)\"; }\n",
        "= Kinematics\n\nText.#footnote[Note.\n\n$ b = c $]\n",
    );
    let compiled = folio::compile(&world, Target::Docx, Some(&Name::new("exam").unwrap())).unwrap();
    let bytes = compiled.output.unwrap();
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut notes = String::new();
    archive
        .by_name("word/footnotes.xml")
        .unwrap()
        .read_to_string(&mut notes)
        .unwrap();
    assert!(instructions(&notes).is_empty(), "{notes}");
    assert!(notes.contains("1.1"), "{notes}");
}
