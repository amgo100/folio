//! Render templates in DOCX builds (SPEC §5.3, §11.2, §3.5): an element
//! shown with a template exports by the template's Office class: a header
//! and a body as a one-cell table framed as the element's box, a grid or
//! row as a table, a rule as a ruled paragraph, its text in its style
//! otherwise, and graphic primitives and nested layouts as a picture, the
//! latter with a `mapping-fallback` warning. A component's elements that
//! fall back to a picture are described by their `alt`, and a component's
//! paragraph that shows nothing is not written.

use std::io::{Cursor, Read};

use ecow::EcoVec;
use folio::{Name, Registry, Target, World};
use folio_component::{
    Body, Component, ComponentManifest, ComponentName, ContentKind, Declarations, ElementKind,
    ElementSchema, ExportBlock, ExportInline, Fallback, FieldDecl, FieldType, Instance,
    MappingDecl,
};

fn name(text: &str) -> Name {
    Name::new(text).unwrap()
}

/// The templates corpus, which `tests/corpus/templates` builds as notes
/// for PDF and DOCX.
fn corpus() -> World {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/templates");
    let read = |path: &str| std::fs::read_to_string(dir.join(path)).unwrap();
    let mut world = World::new(&read("folio.toml")).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world.set_source("main.fol", &read("main.fol")).unwrap();
    world
        .set_source("styles/templates.fsty", &read("styles/templates.fsty"))
        .unwrap();
    world
}

/// A world of the templates corpus's stylesheet and more, and `text`.
fn world(styles: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.notes]\ntargets = [\"docx\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "styles/main.fsty",
            &format!("doc {{ font: \"Source Serif 4\"; font-size: 11pt; }}\n{styles}"),
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// The document and styles parts of the compiled file, and the build's
/// diagnostics as `code: message`.
fn compile(world: &World) -> (String, String, Vec<String>) {
    let variant = Name::new("notes").unwrap();
    let compiled = folio::compile(world, Target::Docx, Some(&variant)).unwrap();
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
    let messages = compiled
        .diagnostics
        .iter()
        .map(|d| format!("{}: {}", d.code.as_deref().unwrap_or("-"), d.message))
        .collect();
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut read = |name: &str| {
        let mut file = archive.by_name(name).unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        text
    };
    (read("word/document.xml"), read("word/styles.xml"), messages)
}

/// The body's top-level blocks: each table whole, each paragraph whole.
fn top_level(document: &str) -> Vec<&str> {
    let body = &document[document.find("<w:body>").unwrap() + 8..];
    let mut out = Vec::new();
    let mut rest = body;
    loop {
        let (open, close) = if rest.starts_with("<w:tbl>") {
            ("<w:tbl>", "</w:tbl>")
        } else if rest.starts_with("<w:p>") {
            ("<w:p>", "</w:p>")
        } else {
            break;
        };
        // The end of this block, past the blocks of the same kind it holds.
        let mut depth = 0;
        let mut at = 0;
        loop {
            let next_open = rest[at..].find(open).map(|i| i + at);
            let next_close = rest[at..].find(close).map(|i| i + at).unwrap();
            match next_open {
                Some(o) if o < next_close => {
                    depth += 1;
                    at = o + open.len();
                }
                _ => {
                    depth -= 1;
                    at = next_close + close.len();
                    if depth == 0 {
                        break;
                    }
                }
            }
        }
        out.push(&rest[..at]);
        rest = &rest[at..];
    }
    out
}

/// The rows of a table, without the rows of tables in its cells.
fn rows(table: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0, None);
    let mut at = 0;
    while let Some(i) = table[at..].find('<').map(|i| i + at) {
        let tag = &table[i..];
        if tag.starts_with("<w:tbl>") {
            depth += 1;
        } else if tag.starts_with("</w:tbl>") {
            depth -= 1;
        } else if depth == 1 && tag.starts_with("<w:tr>") {
            start = Some(i);
        } else if depth == 1 && tag.starts_with("</w:tr>") {
            out.push(&table[start.take().unwrap()..i + 7]);
        }
        at = i + 1;
    }
    out
}

/// The text of the runs in some XML.
fn text(xml: &str) -> String {
    xml.split("<w:t")
        .skip(1)
        .filter(|rest| rest.starts_with('>') || rest.starts_with(' '))
        .map(|rest| {
            let start = rest.find('>').unwrap() + 1;
            &rest[start..rest.find("</w:t>").unwrap()]
        })
        .collect()
}

/// The definition of a style, by its id.
fn style_of<'a>(styles: &'a str, id: &str) -> &'a str {
    let start = styles
        .find(&format!(r#"w:styleId="{id}""#))
        .unwrap_or_else(|| panic!("no style {id}"));
    let rest = &styles[start..];
    &rest[..rest.find("</w:style>").unwrap()]
}

/// The paragraph styles of some XML, in order.
fn paragraph_styles(xml: &str) -> Vec<&str> {
    xml.split(r#"<w:pStyle w:val=""#)
        .skip(1)
        .map(|rest| &rest[..rest.find('"').unwrap()])
        .collect()
}

#[test]
fn each_template_exports_by_its_class() {
    let (document, styles, messages) = compile(&corpus());
    // Nothing falls back.
    assert!(
        messages.iter().all(|m| !m.starts_with("mapping-")),
        "{messages:?}"
    );
    let blocks = top_level(&document);
    let find = |needle: &str| {
        *blocks
            .iter()
            .find(|b| b.contains(needle))
            .unwrap_or_else(|| panic!("no block holds {needle:?}: {blocks:#?}"))
    };

    // A header and a body: a one-cell table, the header its header row.
    let slope = find("Projectile on a slope");
    assert!(slope.starts_with("<w:tbl>"), "{slope}");
    assert!(
        slope.contains(r#"<w:tblStyle w:val="ExampleTable"/>"#),
        "{slope}"
    );
    let rows = rows(slope);
    assert_eq!(rows.len(), 2, "{slope}");
    // Layout sets the header once: Word does not repeat it on a page the
    // table continues on.
    assert!(!slope.contains("<w:tblHeader/>"), "{slope}");
    // The header's `row` is a table of its own in the header row, the
    // badge's cell framed as the badge is.
    assert!(rows[0].contains("<w:tbl>"), "{}", rows[0]);
    assert!(text(rows[0]).starts_with("Example 1.1: Projectile on a slope"));
    assert!(text(rows[0]).ends_with("extension"), "{}", rows[0]);
    assert!(rows[0].contains(r#"w:color="1F5FA8""#), "{}", rows[0]);
    // The body below it: the statement, a rule, the solution.
    let body = rows.last().unwrap();
    assert!(text(body).starts_with("A particle is projected"), "{body}");
    assert!(body.contains("<w:pBdr><w:bottom"), "{body}");
    assert!(text(body).contains("Resolve along"), "{body}");
    // The table style is framed as the element: its left border, padding
    // and background. Its name keeps clear of the paragraph style's.
    let style = &styles[styles.find(r#"w:styleId="ExampleTable""#).unwrap()..];
    let style = &style[..style.find("</w:style>").unwrap()];
    assert!(
        style.contains(r#"<w:left w:val="single" w:sz="12" w:space="0" w:color="1F5FA8"/>"#),
        "{style}"
    );
    assert!(
        style.contains(r#"<w:left w:w="227" w:type="dxa"/>"#),
        "{style}"
    );
    assert!(style.contains(r#"w:fill="E8EEF7""#), "{style}");
    assert!(styles.contains(r#"<w:name w:val="Example Table"/>"#));
    assert!(paragraph_styles(slope).contains(&"Example"), "{slope}");

    // Block properties only: the text outside any table, in a style of
    // its export name with the element's frame and fill.
    let short = find("A stone is dropped");
    assert!(short.starts_with("<w:p"), "{short}");
    let id = paragraph_styles(short)[0];
    assert!(id.starts_with("Example"), "{short}");
    let framed = style_of(&styles, id);
    assert!(
        framed.contains(r#"<w:basedOn w:val="Example"/>"#),
        "{framed}"
    );
    assert!(
        framed.contains(r#"<w:left w:val="single" w:sz="12" w:space="11" w:color="1F5FA8"/>"#),
        "{framed}"
    );
    // Its padding above and below a hairline of its fill, which the
    // shading reaches: a box as tall as Folio's, not a strip (#1074), with
    // the space above its first paragraph (#1740) and half the leading of
    // its lines (D-1763-1).
    assert!(
        framed.contains(r#"<w:top w:val="single" w:sz="2" w:space="16" w:color="E8EEF7"/>"#),
        "{framed}"
    );
    assert!(framed.contains(r#"w:fill="E8EEF7""#), "{framed}");
    // The paragraphs in the boxes' tables take the main style, unframed.
    assert!(!style_of(&styles, "Example").contains("<w:pBdr>"));

    // A grid: a table of two columns, the name beside the formula, an
    // equation (SPEC §8.3).
    let range = find("Range on level ground");
    assert!(range.starts_with("<w:tbl>"), "{range}");
    assert_eq!(range.matches("<w:gridCol ").count(), 2, "{range}");
    assert!(range.contains("<m:oMathPara "), "{range}");

    // An inline element's template: runs in its style.
    let first = find("A projectile moves");
    assert!(
        first.contains("<w:b/><w:bCs/></w:rPr><w:t xml:space=\"preserve\"> downwards"),
        "{first}"
    );
}

/// A template with graphic primitives is a picture of the element as
/// Folio lays it out, its text the picture's description: the export
/// the §5.3 table gives it, not a fallback.
#[test]
fn graphic_templates_are_pictures() {
    let (document, _, messages) = compile(&world(
        "render note { body: slot() shape(rect((0, 0), (1, 1))); }\n",
        "#element note() { kind: block\n body: blocks }\n\n\
         Before.\n\n#note[A drawn note.]\n\nAfter.\n",
    ));
    assert!(
        messages.iter().all(|m| !m.starts_with("mapping-")),
        "{messages:?}"
    );
    let blocks = top_level(&document);
    assert_eq!(blocks.len(), 3, "{blocks:#?}");
    assert!(blocks[1].contains("<w:drawing>"), "{}", blocks[1]);
    assert!(
        blocks[1].contains(r#"descr="A drawn note.""#),
        "{}",
        blocks[1]
    );
    assert_eq!(text(blocks[1]), "");
}

/// A layout in a cell of another of its template's layouts is a picture,
/// with a warning once for the element.
#[test]
fn nested_layouts_fall_back_to_a_picture() {
    let (document, _, messages) = compile(&world(
        "render card { body: row(grid(field(title), slot(), columns: 2), stack(\"Side\")); }\n",
        "#element card(title: str) { kind: block\n body: blocks }\n\n\
         #card(title: \"One\")[First.]\n\n#card(title: \"Two\")[Second.]\n",
    ));
    let fallbacks: Vec<&String> = messages
        .iter()
        .filter(|m| m.starts_with("mapping-fallback"))
        .collect();
    assert_eq!(
        fallbacks,
        [
            "mapping-fallback: `project.card` is exported to DOCX as a picture: its render \
             template nests a layout in another's cell, which the generic export does not \
             write as tables"
        ],
        "{messages:?}"
    );
    let blocks = top_level(&document);
    assert_eq!(blocks.len(), 2, "{blocks:#?}");
    assert!(
        blocks.iter().all(|b| b.contains("<w:drawing>")),
        "{blocks:#?}"
    );
    assert!(
        blocks[0].contains(r#"descr="One First. Side""#),
        "{}",
        blocks[0]
    );
    assert!(!document.contains("<w:tbl>"), "{document}");
}

/// A template with a header and a grid is of the class of its grid: a
/// table, after its header's paragraph.
#[test]
fn a_header_above_a_grid_is_a_paragraph_and_a_table() {
    let (document, _, messages) = compile(&world(
        "card { border: 1pt solid #000000; padding: 2mm; export-name: \"Card\"; }\n\
         render card { header: strong(field(title)); body: grid(\"x\", slot(), columns: 2); }\n",
        "#element card(title: str) { kind: block\n body: blocks }\n\n\
         #card(title: \"Forces\")[Pairs of forces.]\n",
    ));
    assert!(
        messages.iter().all(|m| !m.starts_with("mapping-")),
        "{messages:?}"
    );
    let blocks = top_level(&document);
    assert_eq!(blocks.len(), 3, "{blocks:#?}");
    assert_eq!(text(blocks[0]), "Forces");
    // A variant of `Card`: the grid's cells, more of them and without the
    // spaces their edges drop, give `Card` its look.
    assert_eq!(paragraph_styles(blocks[0]), ["Card2"]);
    assert!(blocks[1].starts_with("<w:tbl>"), "{}", blocks[1]);
    assert_eq!(blocks[1].matches("<w:gridCol ").count(), 2, "{}", blocks[1]);
    assert_eq!(text(blocks[1]), "xPairs of forces.");
    assert_eq!(blocks[2], "<w:p></w:p>");
}

/// A header's own look is its cell's: its rule below it a bottom border
/// of the header row's cell only.
#[test]
fn a_header_keeps_its_own_look() {
    let (document, _, _) = compile(&world(
        "card { border: 1pt solid #000000; padding: 2mm; export-name: \"Card\"; }\n\
         card > header { border-bottom: 0.5pt solid #000000; }\n\
         render card { header: strong(field(title)); body: slot(); }\n",
        "#element card(title: str) { kind: block\n body: blocks }\n\n\
         #card(title: \"Forces\")[Pairs of forces.]\n",
    ));
    let blocks = top_level(&document);
    let rows = rows(blocks[0]);
    assert_eq!(rows.len(), 2, "{}", blocks[0]);
    assert_eq!(text(rows[0]), "Forces");
    assert!(
        rows[0].contains(r#"<w:tcBorders><w:bottom w:val="single" w:sz="4""#),
        "{}",
        rows[0]
    );
    assert!(!rows[1].contains("<w:tcBorders>"), "{}", rows[1]);
    assert_eq!(text(rows[1]), "Pairs of forces.");
    assert!(blocks[0].contains(r#"<w:tblStyle w:val="CardTable"/>"#));
}

/// A component's elements that fall back to a picture, and the output it
/// gives for those it maps itself.
struct Widgets;

impl Component for Widgets {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("widgets").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf, Target::Docx],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut chart = ElementSchema::new(name("chart"), ElementKind::Block);
        chart.body = Body::Content(ContentKind::Blocks);
        chart.fields = EcoVec::from([FieldDecl::with_default(
            name("alt"),
            FieldType::Str,
            folio_component::Value::Str("".into()),
        )]);
        let mut summary = ElementSchema::new(name("summary"), ElementKind::Block);
        summary.body = Body::Content(ContentKind::Blocks);
        let mut points = ElementSchema::new(name("points"), ElementKind::Block);
        points.body = Body::Content(ContentKind::Blocks);
        let mut declarations = Declarations::new();
        declarations.elements = EcoVec::from([chart, summary, points]);
        declarations.mappings = EcoVec::from([
            MappingDecl::new(name("chart"), []).with_fallback(Fallback::Picture),
            MappingDecl::new(name("summary"), [Target::Docx]),
            MappingDecl::new(name("points"), [Target::Docx]),
        ]);
        declarations
    }

    fn export(
        &self,
        element: &str,
        _target: Target,
        _instance: &Instance,
    ) -> Option<EcoVec<ExportBlock>> {
        let paragraph = |text: &str| {
            EcoVec::from([ExportBlock::Paragraph(EcoVec::from([ExportInline::Text(
                text.into(),
            )]))])
        };
        if element == "points" {
            return Some(EcoVec::from([ExportBlock::List {
                numbered: true,
                items: EcoVec::from([
                    paragraph("Mass"),
                    EcoVec::from([ExportBlock::Paragraph(EcoVec::new())]),
                    paragraph("Weight"),
                ]),
            }]));
        }
        (element == "summary").then(|| {
            EcoVec::from([
                ExportBlock::Paragraph(EcoVec::new()),
                ExportBlock::Paragraph(EcoVec::from([ExportInline::Text("".into())])),
                ExportBlock::Paragraph(EcoVec::from([ExportInline::Text("In summary.".into())])),
            ])
        })
    }
}

fn widgets(text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\n\n[variants.notes]\ntargets = [\"docx\"]\n\n\
                    [components]\nwidgets = { version = \"0.0.0\" }\n";
    let mut registry = Registry::new();
    registry.register(Widgets).unwrap();
    let mut world = World::builder()
        .components(registry)
        .build(manifest, None)
        .unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world.set_source("main.fol", text).unwrap();
    world
}

#[test]
fn pictures_of_fallbacks_are_described_by_their_alt() {
    let (document, _, _) = compile(&widgets(
        "#widgets.chart(alt: \"The path of a ball\")[A parabola.]\n\n\
         #widgets.chart[Its range.]\n",
    ));
    let blocks = top_level(&document);
    assert_eq!(blocks.len(), 2, "{blocks:#?}");
    assert!(
        blocks[0].contains(r#"descr="The path of a ball""#),
        "{}",
        blocks[0]
    );
    // Without one, the text the picture shows.
    assert!(blocks[1].contains(r#"descr="Its range.""#), "{}", blocks[1]);
}

#[test]
fn empty_component_paragraphs_are_not_written() {
    let (document, _, _) = compile(&widgets("#widgets.summary[Ignored.]\n"));
    let blocks = top_level(&document);
    assert_eq!(blocks.len(), 1, "{blocks:#?}");
    assert_eq!(text(blocks[0]), "In summary.");
}

/// A list item that shows nothing keeps its number.
#[test]
fn empty_list_items_keep_their_marker() {
    let (document, _, _) = compile(&widgets("#widgets.points[Ignored.]\n"));
    let blocks = top_level(&document);
    let texts: Vec<String> = blocks.iter().map(|b| text(b)).collect();
    assert_eq!(texts, ["1.Mass", "2.", "3.Weight"], "{blocks:#?}");
}

/// The items of a component's list are a level in from the text around them,
/// inside its owner's frame and padding too, which count once.
#[test]
fn a_components_list_is_a_level_inside_its_frame() {
    let left = |style: &str| {
        let text = format!("#widgets.points(override: ({style}))[Ignored.]\n");
        let (document, _, _) = compile(&widgets(&text));
        let item = top_level(&document)[0].to_owned();
        let (_, rest) = item.split_once("w:left=\"").unwrap();
        rest.split('"').next().unwrap().parse::<i32>().unwrap()
    };
    assert_eq!(left(":"), 360);
    assert_eq!(left("padding: 12pt"), 360 + 240);
    assert_eq!(left("border: (1pt, \"solid\"), padding: 12pt"), 360 + 260);
    // The side of a fill's padding is a hairline, a quarter of a point.
    let filled = left("background: rgb(\"eeeeee\"), padding: 12pt");
    assert_eq!(filled, 360 + 240 + 5);
}

/// An element laid out across pages is a picture of all of it.
#[test]
fn pictures_span_the_pages_of_their_element() {
    let paragraphs: String = (1..=60)
        .map(|n| format!("Line {n} of a long note.\n\n"))
        .collect();
    let (document, _, _) = compile(&world(
        "page { page-size: A5; }\n\
         note { breakable: true; }\n\
         render note { body: slot() shape(rect((0, 0), (1, 1))); }\n",
        &format!("#element note() {{ kind: block\n body: blocks }}\n\n#note[{paragraphs}]\n"),
    ));
    // One picture of its slices, one below the other: taller than the
    // body of an A5 page.
    assert_eq!(document.matches("<w:drawing>").count(), 1, "{document}");
    let extent = &document[document.find("<wp:extent ").unwrap()..];
    let cy: i64 = extent[extent.find("cy=\"").unwrap() + 4..]
        .split('"')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(cy > 180 * 36_000, "{cy}");
}

/// A header that hiding leaves empty is no header: the element is its
/// text in its style, as a template of block properties only exports.
#[test]
fn a_hidden_header_frames_nothing() {
    let (document, _, _) = compile(&world(
        "card { export-name: \"Card\"; }\ncard > header { display: none; }\n\
         render card { header: strong(field(title)); body: slot(); }\n",
        "#element card(title: str) { kind: block\n body: blocks }\n\n\
         #card(title: \"Forces\")[Pairs of forces.]\n",
    ));
    assert!(!document.contains("<w:tbl>"), "{document}");
    let blocks = top_level(&document);
    assert_eq!(blocks.len(), 1, "{blocks:#?}");
    assert_eq!(text(blocks[0]), "Pairs of forces.");
    assert_eq!(paragraph_styles(blocks[0]), ["Card"]);
}

/// A content field named `header` that a template places is no template
/// header: a template without one is no table.
#[test]
fn a_header_field_is_not_a_template_header() {
    let (document, _, _) = compile(&world(
        "render card { body: slot(header) slot(); }\n",
        "#element card(header: content = none) { kind: block\n body: blocks }\n\n\
         #card(header: [Forces])[Pairs of forces.]\n",
    ));
    assert!(!document.contains("<w:tbl>"), "{document}");
    assert_eq!(text(&document), "ForcesPairs of forces.");
}

/// The footnotes anchored in an element written as a picture follow it,
/// as layout sets them outside its box.
#[test]
fn footnotes_in_a_picture_follow_it() {
    let (document, _, _) = compile(&world(
        "render note { body: slot() shape(rect((0, 0), (1, 1))); }\n",
        "#element note() { kind: block\n body: blocks }\n\n\
         #note[A drawn note.#footnote[Its source.]]\n",
    ));
    let blocks = top_level(&document);
    assert_eq!(blocks.len(), 2, "{blocks:#?}");
    assert!(blocks[0].contains("<w:drawing>"), "{}", blocks[0]);
    assert_eq!(text(blocks[1]), "1\u{a0}Its source.", "{}", blocks[1]);
    assert_eq!(paragraph_styles(blocks[1]), ["FootnoteText"]);
}

/// A template's framed `box` in an element without an export name, as
/// the exam's `markscheme-box` is: its paragraphs take a variant of
/// `Normal` with the box's frame, padding and fill, and Word draws one
/// frame around them.
#[test]
fn a_framed_box_frames_its_paragraphs() {
    let (document, styles, messages) = compile(&world(
        "paragraph { space-before: 5pt; space-after: 5pt; }\n\
         reply > box { border: 0.5pt solid #000000; padding: 4pt 6pt; background: #f2f2f2; }\n\
         render reply { body: box(slot()); }\n",
        "#element reply() { kind: block\n body: blocks }\n\n\
         Before.\n\n#reply[First line.\n\nSecond line.]\n\nAfter.\n",
    ));
    assert!(
        messages.iter().all(|m| !m.starts_with("mapping-")),
        "{messages:?}"
    );
    assert!(!document.contains("<w:tbl>"), "{document}");
    let blocks = top_level(&document);
    assert_eq!(blocks.len(), 4, "{blocks:#?}");
    let inside: Vec<&str> = blocks[1..3]
        .iter()
        .map(|b| paragraph_styles(b)[0])
        .collect();
    // The same frame on both, with the space above the first and below
    // the last inside it (#1740); the paragraphs' own spaces differ.
    let frame = |id: &str| {
        let style = style_of(&styles, id);
        let start = style.find("<w:pBdr>").unwrap();
        style[start..style.find("</w:pBdr>").unwrap()].to_owned()
    };
    assert_eq!(frame(inside[0]), frame(inside[1]));
    let before = paragraph_styles(blocks[0]);
    assert!(before.iter().all(|s| !inside.contains(s)));
    let framed = style_of(&styles, inside[0]);
    assert!(
        framed.contains(r#"<w:basedOn w:val="Normal"/>"#),
        "{framed}"
    );
    // Half the leading of its lines, 4 pt, moved from its foot to its top
    // (D-1763-1).
    for (side, space) in [("top", 13), ("bottom", 5)] {
        assert!(
            framed.contains(&format!(
                r#"<w:{side} w:val="single" w:sz="4" w:space="{space}" w:color="000000"/>"#
            )),
            "{framed}"
        );
    }
    assert!(
        framed.contains(r#"<w:left w:val="single" w:sz="4" w:space="6" w:color="000000"/>"#),
        "{framed}"
    );
    assert!(framed.contains(r#"w:fill="F2F2F2""#), "{framed}");
}

/// A filled box with padding but no border on some sides, as the
/// templates corpus's untitled example: the padding there a hairline in
/// the fill's colour as far from the text, less its width, so that Word's
/// shading reaches it and the box is as tall as Folio draws it, not a
/// strip (#1074). A box without a fill gets no such line.
#[test]
fn a_filled_box_keeps_its_padding_above_and_below() {
    let (_, styles, _) = compile(&world(
        "paragraph { space-before: 0pt; space-after: 0pt; }\n\
         reply { padding: 3mm 4mm; border-left: 1.5pt solid #1f5fa8; background: #e8eef7; \
         export-name: \"Reply\"; }\n\
         render reply { body: slot(); }\n\
         aside { padding: 3mm 4mm; border-left: 1pt solid #000000; export-name: \"Aside\"; }\n\
         render aside { body: slot(); }\n",
        "#element reply() { kind: block\n body: blocks }\n\
         #element aside() { kind: block\n body: blocks }\n\n\
         #reply[A stone is dropped from rest.]\n\n#aside[Unfilled.]\n",
    ));
    let framed = style_of(&styles, "Reply");
    // 3 mm is 8.5 pt: 8 pt and the hairline's quarter, with 4 pt of its
    // foot's at its top for half the leading (D-1763-1); 4 mm 11 pt.
    for (side, space) in [("top", 12), ("bottom", 4), ("right", 11)] {
        assert!(
            framed.contains(&format!(
                r#"<w:{side} w:val="single" w:sz="2" w:space="{space}" w:color="E8EEF7"/>"#
            )),
            "{framed}"
        );
    }
    assert!(
        framed.contains(r#"<w:left w:val="single" w:sz="12" w:space="11" w:color="1F5FA8"/>"#),
        "{framed}"
    );
    assert!(framed.contains(r#"w:fill="E8EEF7""#), "{framed}");
    // Indented by each side's space and width, so that the frame stands
    // inside the column as Folio's box does (#1100): 11 pt and 1.5 pt at
    // the start, 11 pt and a quarter at the end.
    assert!(
        framed.contains(r#"<w:ind w:left="250" w:right="225"/>"#),
        "{framed}"
    );
    let unfilled = style_of(&styles, "Aside");
    assert!(unfilled.contains(r#"<w:top w:val="nil"/>"#), "{unfilled}");
    assert!(
        unfilled.contains(r#"<w:bottom w:val="nil"/>"#),
        "{unfilled}"
    );
}

/// A list item in a framed box: its own indent stands in for its style's,
/// so it is inset by the frame too, as the style's paragraphs are (#1100).
#[test]
fn list_items_in_a_frame_are_inset_by_it() {
    let (document, _, _) = compile(&world(
        "reply { padding: 3mm 4mm; border-left: 1.5pt solid #1f5fa8; background: #e8eef7; \
         export-name: \"Reply\"; }\n\
         render reply { body: slot(); }\n",
        "#element reply() { kind: block\n body: blocks }\n\n\
         - Outside.\n\n#reply[- Inside.]\n",
    ));
    let left = |text: &str| {
        let at = document
            .find(text)
            .unwrap_or_else(|| panic!("{text}: {document}"));
        let start = document[..at].rfind("<w:p>").unwrap();
        let paragraph = &document[start..at];
        let ind = paragraph
            .split("<w:ind w:left=\"")
            .nth(1)
            .unwrap_or_else(|| panic!("an indent: {paragraph}"));
        ind[..ind.find('"').unwrap()].parse::<i32>().unwrap()
    };
    // 11 pt of space and a 1.5 pt border at the start.
    assert_eq!(left("Inside."), left("Outside.") + 250, "{document}");
}

/// A rule in a framed box keeps the frame's side and fill past it, and
/// its own spacing even when that is none; a table in the box is a frame
/// of its own, which the box's frame does not reach into.
#[test]
fn a_frame_goes_on_past_a_rule_and_stops_at_a_table() {
    let (document, styles, _) = compile(&world(
        "note > box { border-left: 1pt solid #000000; background: #eeeeee; }\n\
         note rule { space-before: 0pt; space-after: 0pt; }\n\
         render note { body: box(slot(a) rule(0.5pt) slot(b)); }\n\
         render pair { body: grid(field(x), slot(), columns: 2); }\n",
        "#element note() { kind: block\n body: slots(a: blocks, b: blocks) }\n\n\
         #element pair(x: str) { kind: block\n body: blocks }\n\n\
         One.\n\nTwo.\n\nThree.\n\n\
         #note[#a[Above.] #b[Below.\n\n#pair(x: \"Left\")[Right.]]]\n\nFour.\n",
    ));
    let blocks = top_level(&document);
    let rule = blocks
        .iter()
        .find(|b| text(b).is_empty() && b.contains("<w:pBdr>"))
        .unwrap_or_else(|| panic!("no rule: {blocks:#?}"));
    assert!(
        rule.contains(r#"<w:left w:val="single" w:sz="8""#),
        "{rule}"
    );
    assert!(
        rule.contains(r#"<w:bottom w:val="single" w:sz="4""#),
        "{rule}"
    );
    assert!(rule.contains(r#"w:fill="EEEEEE""#), "{rule}");
    assert!(rule.contains(r#"w:before="0" w:after="0""#), "{rule}");
    // Above and below the rule, the frame's style.
    let above = blocks.iter().find(|b| text(b) == "Above.").unwrap();
    let framed = style_of(&styles, paragraph_styles(above)[0]);
    assert!(framed.contains(r#"w:fill="EEEEEE""#), "{framed}");
    // The table's cells are not framed.
    let table = blocks.iter().find(|b| b.starts_with("<w:tbl>")).unwrap();
    for id in paragraph_styles(table) {
        assert!(!style_of(&styles, id).contains("<w:pBdr>"), "{id}");
    }
    assert!(!table.contains("<w:pBdr>"), "{table}");
}

/// A frame stays on its own paragraphs: `Normal` is not framed even when
/// most paragraphs are, and nor are the lines kept at an exact height.
#[test]
fn normal_is_not_framed_by_most_paragraphs() {
    let (document, styles, _) = compile(&world(
        "callout { border: 1pt solid #000000; background: #eeeeee; }\n\
         render callout { body: box(slot()); }\n",
        "#element callout() { kind: block\n body: blocks }\n\n\
         Plain.\n\n#callout[One.\n\nTwo.\n\nThree.]\n",
    ));
    let normal = style_of(&styles, "Normal");
    assert!(!normal.contains("<w:pBdr>"), "{normal}");
    assert!(!normal.contains("w:fill=\"EEEEEE\""), "{normal}");
    let blocks = top_level(&document);
    let one = blocks.iter().find(|b| text(b) == "One.").unwrap();
    let framed = style_of(&styles, paragraph_styles(one)[0]);
    assert!(framed.contains("<w:pBdr>"), "{framed}");
}

/// A template's rule is as wide as the text around it: in padding, beside a
/// frame's side, and in padding inside that, which moves no side. Outside a
/// frame its paragraph stands in by the 1.5pt Word draws it past (D-1924-1), and
/// a twentieth of a point, so that Word joins it to no ruled line beside it.
#[test]
fn a_rule_is_as_wide_as_the_text_around_it() {
    for (style, past) in [
        ("note { padding-start: 40pt; padding-end: 30pt; }", 30),
        (
            "note { border-left: 1pt solid #000000; padding: 0pt 30pt 0pt 39pt; }",
            0,
        ),
        (
            "note { border-left: 1pt solid #000000; padding: 0pt 0pt 0pt 9pt; }\n\
         note > box { padding-start: 30pt; }",
            0,
        ),
    ] {
        let (document, styles, _) = compile(&world(
            &format!("{style}\nrender note {{ body: box(slot(a) rule(0.4pt) slot(b)); }}\n"),
            "#element note() { kind: block\n body: slots(a: blocks, b: blocks) }\n\n\
             #note[#a[Above.] #b[Below.]]\n",
        ));
        let indent = |xml: &str| {
            let (_, rest) = xml.split_once("<w:ind w:left=\"").unwrap();
            let (left, rest) = rest.split_once('"').unwrap();
            let right = rest.strip_prefix(" w:right=\"");
            let right = right.map_or("0", |rest| rest.split('"').next().unwrap());
            (left.parse::<i32>().unwrap(), right.parse::<i32>().unwrap())
        };
        let blocks = top_level(&document);
        let rule = (blocks.iter())
            .find(|b| text(b).is_empty() && b.contains("<w:bottom "))
            .unwrap_or_else(|| panic!("no rule: {blocks:#?}"));
        let above = blocks.iter().find(|b| text(b) == "Above.").unwrap();
        let framed = style_of(&styles, paragraph_styles(above)[0]);
        let (left, right) = indent(framed);
        assert_eq!(
            indent(rule),
            (left + past + i32::from(past > 0), right + past),
            "{style}: {rule}\n{above}\n{framed}"
        );
    }
}

/// A rule above an answer's lines is no line of theirs to Word, which draws
/// paragraphs of the same borders and indents as one group; one in a fill is
/// as wide as the fill.
#[test]
fn a_rule_stands_apart_from_answer_lines_and_fills_its_background() {
    let indent = |style: &str| {
        let (document, ..) = compile(&world(
            &format!("{style}\nrender note {{ body: slot(a) rule() slot(b); }}\n"),
            "#element note() { kind: block\n body: slots(a: blocks, b: blocks) }\n\n\
             #note[#a[Above.] #b[#figure(class: \"lines\")[]]]\n",
        ));
        let blocks = top_level(&document);
        let lines: Vec<String> = (blocks.iter())
            .filter(|b| text(b).is_empty() && b.contains("<w:bottom "))
            .map(|b| {
                let ind = b.split_once("<w:ind ").map_or("", |(_, rest)| rest);
                ind.split("/>").next().unwrap().to_owned()
            })
            .collect();
        assert!(!lines.is_empty(), "{document}");
        lines
    };
    let lines = indent("figure.lines { display: space; rule-lines: 2; }");
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_ne!(lines[0], lines[1]);
    let filled = indent("note { background: #eeeeee; }");
    assert_eq!(filled, [""]);
}

/// A trailer hung in the padding of a block around its paragraph takes the
/// lines as far into it as itself, not to the end of the column.
#[test]
fn a_trailer_hung_in_padding_ends_the_lines_with_it() {
    let (document, ..) = compile(&world(
        ".in { padding-end: 80pt; }\n\
         .in paragraph { trailer: align-end(\"(2)\"); trailer-position: margin; }\n",
        "#section(class: \"in\")[Say why.]\n",
    ));
    let (_, right) = document.split_once("w:right=\"").unwrap();
    let right: i32 = right.split('"').next().unwrap().parse().unwrap();
    assert!((800..1600).contains(&right), "{document}");
}

/// A rule in a box framed on every side does not take the frame, which
/// Word would draw as boxes of their own; a header-and-body element whose
/// header is hidden is framed as a block.
#[test]
fn a_closed_frame_leaves_its_rule_and_a_hidden_header_its_block() {
    let (document, styles, _) = compile(&world(
        "note { border: 0.5pt solid #000000; }\nnote > header { display: none; }\n\
         render note { header: strong(\"Note\"); body: slot(a) rule(0.4pt) slot(b); }\n",
        "#element note() { kind: block\n body: slots(a: blocks, b: blocks) }\n\n\
         Plain.\n\nMore plain.\n\nAnd more.\n\n#note[#a[Above.] #b[Below.]]\n",
    ));
    assert!(!document.contains("<w:tbl>"), "{document}");
    let blocks = top_level(&document);
    let rule = blocks
        .iter()
        .find(|b| text(b).is_empty() && b.contains("<w:pBdr>"))
        .unwrap_or_else(|| panic!("no rule: {blocks:#?}"));
    assert!(!rule.contains("<w:left"), "{rule}");
    let above = blocks.iter().find(|b| text(b) == "Above.").unwrap();
    let framed = style_of(&styles, paragraph_styles(above)[0]);
    assert!(
        framed.contains(r#"<w:top w:val="single" w:sz="4""#),
        "{framed}"
    );
}

/// A content field named `header` that a template of a header and a body
/// places is written in the body row, after the template's header.
#[test]
fn a_header_field_beside_a_template_header_is_kept() {
    let (document, _, _) = compile(&world(
        "render card { header: strong(field(title)); body: slot(header) slot(); }\n",
        "#element card(title: str, header: content = none) { kind: block\n body: blocks }\n\n\
         #card(title: \"T\", header: [Note.])[Body.]\n",
    ));
    let blocks = top_level(&document);
    let rows = rows(blocks[0]);
    assert_eq!(rows.len(), 2, "{}", blocks[0]);
    assert_eq!(text(rows[0]), "T");
    assert_eq!(text(rows[1]), "Note.Body.");
}

/// `Normal` is not framed even when every paragraph in its group is.
#[test]
fn normal_is_not_framed_by_all_its_paragraphs() {
    let (_, styles, _) = compile(&world(
        "callout > box { border: 1pt solid #000000; background: #eeeeee; }\n\
         render callout { body: box(slot()); }\n",
        "#element callout() { kind: block\n body: blocks }\n\n#callout[One.\n\nTwo.]\n",
    ));
    let normal = style_of(&styles, "Normal");
    assert!(!normal.contains("<w:pBdr>"), "{normal}");
    assert!(!normal.contains("w:fill=\"EEEEEE\""), "{normal}");
}

/// A float shown with a template is exported by its class and anchored
/// where layout places it, as any float is.
#[test]
fn a_framed_float_is_anchored() {
    let (document, _, _) = compile(&world(
        "card { border: 1pt solid #000000; placement: top; }\n\
         render card { header: strong(field(title)); body: slot(); }\n",
        "#element card(title: str) { kind: float\n body: blocks }\n\n\
         Before.\n\n#card(title: \"Forces\")[Pairs of forces.]\n\nAfter.\n",
    ));
    assert!(document.contains("<wp:anchor"), "{document}");
    let anchored = &document[document.find("<wp:anchor").unwrap()..];
    let anchored = &anchored[..anchored.find("</wp:anchor>").unwrap()];
    assert!(anchored.contains("<w:tbl>"), "{anchored}");
    assert_eq!(text(anchored), "ForcesPairs of forces.");
}

/// A float in a cell of a template's grid stays in the cell, as one in a
/// grid element's cell does.
#[test]
fn a_float_in_a_template_grid_stays_in_its_cell() {
    let (document, _, _) = compile(&world(
        "aside { placement: top; }\n\
         render pair { body: grid(field(x), slot(), columns: 2); }\n",
        "#element aside() { kind: float\n body: blocks }\n\n\
         #element pair(x: str) { kind: block\n body: blocks }\n\n\
         Before.\n\n#pair(x: \"Left\")[Right.\n\n#aside[Aside.]]\n\nAfter.\n",
    ));
    assert!(!document.contains("<wp:anchor"), "{document}");
    let blocks = top_level(&document);
    let table = blocks.iter().find(|b| b.starts_with("<w:tbl>")).unwrap();
    assert_eq!(text(table), "LeftRight.Aside.", "{table}");
}

/// The element's padding is its cells' margins only where it is in
/// Folio's layout, above the header and below the body, and the space
/// between them is the greater of the two that meet, not their sum
/// (#1241), but for half of what a line has beyond its text, which moves
/// between each cell's own margins (D-1780-1).
#[test]
fn a_header_and_a_body_keep_the_padding_at_the_box_edges() {
    let (document, styles, _) = compile(&world(
        "card { padding: 9pt 8pt 6pt 8pt; export-name: \"Card\"; }\n\
         card header { space-after: 2pt; }\n\
         card paragraph { space-before: 5pt; }\n\
         render card { header: field(title); body: slot(); }\n",
        "#element card(title: content = none) { kind: block\n body: blocks }\n\n\
         #card(title: [Remember])[First.]\n",
    ));
    let margins: Vec<&str> = document
        .split("<w:tcMar>")
        .skip(1)
        .map(|rest| &rest[..rest.find("</w:tcMar>").unwrap()])
        .collect();
    assert_eq!(
        margins,
        [
            r#"<w:top w:w="109" w:type="dxa"/><w:left w:w="160" w:type="dxa"/><w:bottom w:w="71" w:type="dxa"/><w:right w:w="160" w:type="dxa"/>"#,
            r#"<w:top w:w="71" w:type="dxa"/><w:left w:w="160" w:type="dxa"/><w:bottom w:w="49" w:type="dxa"/><w:right w:w="160" w:type="dxa"/>"#,
        ],
        "{document}"
    );
    // The body's first paragraph adds 3pt to the header's 2pt: 5pt, as
    // Folio collapses them.
    let paragraph = document
        .split("<w:p>")
        .find(|p| p.contains("First."))
        .unwrap();
    let [style] = paragraph_styles(paragraph)[..] else {
        panic!("{paragraph}");
    };
    let defined = styles
        .split("<w:style ")
        .find(|s| s.contains(&format!(r#"w:styleId="{style}""#)))
        .unwrap();
    assert!(defined.contains(r#"w:before="60""#), "{defined}");
}

/// The header row is kept with the body row, so that Word never leaves a
/// header alone at a page's foot with its body and its backdrop's slices
/// on the next page; the body row keeps nothing with what follows (#1241).
#[test]
fn a_header_is_kept_with_its_body() {
    let (document, _, _) = compile(&world(
        "card { export-name: \"Card\"; breakable: true; }\n\
         render card { header: field(title); body: slot(); }\n",
        "#element card(title: content = none) { kind: block\n body: blocks }\n\n\
         #card(title: [Worked reasoning])[Step one.\n\nStep two.]\n\nAfter.\n",
    ));
    let rows: Vec<&str> = document
        .split("<w:tr>")
        .skip(1)
        .map(|rest| &rest[..rest.find("</w:tr>").unwrap()])
        .collect();
    let [head, body] = rows[..] else {
        panic!("{document}");
    };
    assert_eq!(text(head), "Worked reasoning", "{head}");
    assert!(head.contains("<w:keepNext/>"), "{head}");
    assert!(head.contains("<w:cantSplit/>"), "{head}");
    assert!(!body.contains("<w:keepNext/>"), "{body}");
}

/// A picture of an element shows its padding, so its paragraph takes only
/// that of the blocks around it (D-1752-1).
#[test]
fn a_picture_is_not_moved_in_by_its_own_padding() {
    let sides = |styles: &str| {
        let styles =
            format!("render note {{ body: slot() shape(rect((0, 0), (1, 1))); }}\n{styles}");
        let text = "#element note() { kind: block }\n#element outer() { kind: block }\n\n\
                    Before.\n\n#outer[#note[Drawn.]]\n\nAfter.\n";
        let (document, sheet, _) = compile(&world(&styles, text));
        let drawn = top_level(&document)[1];
        assert!(drawn.contains("<w:drawing>"), "{drawn}");
        assert!(!drawn.contains("<w:ind "), "{drawn}");
        let id = drawn.split_once("<w:pStyle w:val=\"");
        let id = id.map_or("Normal", |(_, id)| id.split('"').next().unwrap());
        let style = sheet.split_once(&format!("w:styleId=\"{id}\"")).unwrap().1;
        let style = style.split("</w:style>").next().unwrap();
        let left = style.split_once("w:left=\"");
        left.map_or(0, |(_, l)| l.split('"').next().unwrap().parse().unwrap())
    };
    assert_eq!(sides("note { padding: 12pt; }\n"), 0);
    assert_eq!(
        sides("note { padding: 12pt; }\nouter { padding-start: 20pt; }\n"),
        400
    );
}
