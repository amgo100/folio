//! Floats in DOCX (SPEC §11.2, §7.5, §7.7): a float that layout places
//! out of the flow is a text box of its paragraphs anchored at a paragraph
//! of the page it lands on, where layout sets it from the margins; a page
//! of floats starts a page; a `wrap` float stands against its side with
//! the text beside it; a float kept here stays in the flow. And pictures
//! of laid-out boxes: whole when layout cuts them at a page break, and
//! never longer than Word's largest page.

use std::io::{Cursor, Read};

use ecow::EcoVec;
use folio::{Name, Registry, Target, World};
use folio_component::{
    Abs, Body, Component, ComponentManifest, ComponentName, ContentKind, Declarations, ElementKind,
    ElementSchema, Fallback, Fragment, FragmentItem, Location, MappingDecl,
};

const PAGE: &str = "page { page-size: 105mm 148mm; margin-top: 12mm; margin-bottom: 12mm; \
                    margin-inner: 12mm; margin-outer: 12mm; }\n\
                    figure { placement: auto; }\n";

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                        [variants.notes]\ntargets = [\"pdf\", \"docx\"]\n";

/// A box `height` points tall.
fn svg(height: u32) -> Vec<u8> {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="180" height="{height}"><rect width="180" height="{height}"/></svg>"#
    )
    .into_bytes()
}

fn world(styles: &str, text: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "styles/main.fsty",
            &format!("doc {{ font: \"Source Serif 4\"; font-size: 9pt; }}\n{PAGE}{styles}"),
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    for height in [60, 260] {
        world
            .set_file(&format!("box-{height}.svg"), svg(height))
            .unwrap();
    }
    world
}

/// The document part of the build's file, and its diagnostics.
fn compile(world: &World) -> (String, Vec<String>) {
    let variant = Name::new("notes").unwrap();
    let compiled = folio::compile(world, Target::Docx, Some(&variant)).unwrap();
    let messages = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut file = archive.by_name("word/document.xml").unwrap();
    let mut xml = String::new();
    file.read_to_string(&mut xml).unwrap();
    (xml, messages)
}

/// The body's own paragraphs, as written: a text box's paragraphs are
/// inside the paragraph that anchors it.
fn paragraphs(xml: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (at, _) in xml.match_indices('<') {
        let rest = &xml[at..];
        if rest.starts_with("<w:p>") || rest.starts_with("<w:p ") {
            if depth == 0 {
                start = at;
            }
            depth += 1;
        } else if rest.starts_with("</w:p>") {
            depth -= 1;
            if depth == 0 {
                out.push(&xml[start..at + "</w:p>".len()]);
            }
        }
    }
    out
}

/// The text of the runs of some markup.
fn runs(markup: &str) -> String {
    let mut out = String::new();
    for (at, _) in markup.match_indices("<w:t") {
        let rest = &markup[at..];
        let open = rest.find('>').unwrap() + 1;
        if rest[..open].starts_with("<w:tab") || rest[..open].starts_with("<w:txbx") {
            continue;
        }
        let close = rest.find("</w:t>").unwrap();
        out.push_str(&rest[open..close]);
    }
    out
}

/// The paragraph whose own text starts with `start`, without what a text
/// box anchored in it holds.
fn paragraph_starting<'a>(xml: &'a str, start: &str) -> &'a str {
    paragraphs(xml)
        .into_iter()
        .find(|p| own_text(p).starts_with(start))
        .unwrap_or_else(|| panic!("no paragraph starts with {start:?}: {xml}"))
}

fn own_text(paragraph: &str) -> String {
    let mut own = paragraph.to_owned();
    while let (Some(a), Some(b)) = (own.find("<wp:anchor"), own.find("</wp:anchor>")) {
        own.replace_range(a..b + "</wp:anchor>".len(), "");
    }
    runs(&own)
}

/// The position of an anchored drawing in some markup along an axis
/// (`H` or `V`): what it is relative to, and its offset or alignment.
fn position(markup: &str, axis: char) -> (String, String) {
    let tag = format!("<wp:position{axis} relativeFrom=\"");
    let at = markup.find(&tag).expect(markup) + tag.len();
    let rest = &markup[at..];
    let from = rest[..rest.find('"').unwrap()].to_owned();
    let value = rest[rest.find("><wp:").unwrap() + 5..].to_owned();
    let open = value.find('>').unwrap();
    let close = value.find('<').unwrap();
    (
        from,
        format!("{}={}", &value[..open], &value[open + 1..close]),
    )
}

const FILLER: &str = "The text goes on, long enough to fill the lines of its page and to \
                      leave too little room below it for a tall figure, which then moves to \
                      the top of the next page while the text after it fills this one.";

#[test]
fn a_float_moved_to_the_next_page_is_anchored_there() {
    let text = format!(
        "{FILLER}\n\n{FILLER}\n\n{FILLER}\n\n\
         #figure[#image(\"box-260.svg\", alt: \"A tall box\")][A tall figure]\n\n\
         After the figure. {FILLER}\n\n{FILLER}\n\nOn the next page. {FILLER}\n"
    );
    let world = world("", &text);
    let (xml, messages) = compile(&world);
    assert!(
        !messages.iter().any(|m| m.contains("floats")),
        "{messages:?}"
    );
    // Not in the flow: a text box of the image and the caption.
    assert_eq!(xml.matches("<wp:anchor ").count(), 1, "{xml}");
    let anchor = &xml[xml.find("<wp:anchor ").unwrap()..xml.find("</wp:anchor>").unwrap()];
    assert!(anchor.contains("<w:txbxContent>"), "{anchor}");
    assert!(anchor.contains(r#"descr="A tall box""#), "{anchor}");
    assert!(runs(anchor).contains("A tall figure"), "{anchor}");
    assert!(anchor.contains("<wp:wrapTopAndBottom/>"));
    // At the top of the margins of the page layout places it on.
    assert_eq!(
        position(anchor, 'V'),
        ("margin".into(), "posOffset=0".into())
    );
    assert_eq!(
        position(anchor, 'H'),
        ("margin".into(), "posOffset=0".into())
    );
    // Anchored at a paragraph that starts on that page, not at the one
    // after the figure, which starts on the page before.
    let anchoring = paragraphs(&xml)
        .into_iter()
        .find(|p| p.contains("<wp:anchor"))
        .unwrap();
    assert!(
        !own_text(anchoring).starts_with("After the figure"),
        "{xml}"
    );
    // The caption is written once, in the text box.
    assert_eq!(runs(&xml).matches("A tall figure").count(), 1);
}

#[test]
fn floats_at_the_top_and_foot_stand_where_layout_sets_them() {
    let text = "Before the figures.\n\n\
                #figure(class: \"top\")[#image(\"box-60.svg\", alt: \"At the top\")][Top]\n\n\
                #figure(class: \"bottom\")[#image(\"box-60.svg\", alt: \"At the foot\")][Foot]\n\n\
                After the figures.\n";
    let world = world(
        "figure.top { placement: top; }\nfigure.bottom { placement: bottom; }\n",
        text,
    );
    let (xml, _) = compile(&world);
    let anchors: Vec<&str> = xml
        .match_indices("<wp:anchor ")
        .map(|(at, _)| &xml[at..at + xml[at..].find("</wp:anchor>").unwrap()])
        .filter(|a| a.contains("<w:txbxContent>"))
        .collect();
    assert_eq!(anchors.len(), 2, "{xml}");
    assert_eq!(
        position(anchors[0], 'V'),
        ("margin".into(), "posOffset=0".into())
    );
    // The foot figure stands low on the page: its offset and its height
    // reach the foot of the margins (124 mm tall), less its space.
    let (from, offset) = position(anchors[1], 'V');
    assert_eq!(from, "margin");
    let offset: i64 = offset.trim_start_matches("posOffset=").parse().unwrap();
    let extent = &anchors[1][anchors[1].find("<wp:extent ").unwrap()..];
    let cy: i64 = extent[extent.find("cy=\"").unwrap() + 4..]
        .split('"')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let body = 124 * 36_000;
    assert!(offset > body / 2, "{offset}");
    assert!(
        offset + cy <= body && offset + cy > body - 30 * 12_700,
        "{offset} {cy}"
    );
    // Both are anchored at the paragraph after them, on their page.
    let after = paragraph_starting(&xml, "After the figures.");
    assert_eq!(after.matches("<wp:anchor ").count(), 2);
}

#[test]
fn a_page_of_floats_starts_a_page() {
    let text = "Before the figure.\n\n\
                #figure(class: \"page\")[#image(\"box-60.svg\", alt: \"Alone\")][On a page of its own]\n\n\
                After the figure.\n";
    let world = world("figure.page { placement: page; }\n", text);
    let (xml, _) = compile(&world);
    let anchoring = paragraphs(&xml)
        .into_iter()
        .find(|p| p.contains("<wp:anchor"))
        .expect(&xml);
    // A paragraph of its own, which starts a page, holds it at the top.
    assert!(anchoring.contains("<w:pageBreakBefore/>"), "{anchoring}");
    assert_eq!(own_text(anchoring), "");
    assert_eq!(
        position(anchoring, 'V'),
        ("margin".into(), "posOffset=0".into())
    );
}

#[test]
fn a_float_kept_here_stays_in_the_flow() {
    let text = "Before the figure.\n\n\
                #figure(class: \"here\")[#image(\"box-60.svg\", alt: \"Here\")][Kept here]\n\n\
                After the figure.\n";
    let (xml, messages) = compile(&world("figure.here { placement: here; }\n", text));
    assert!(!xml.contains("<wp:anchor"), "{xml}");
    assert!(xml.contains("<wp:inline"));
    assert!(
        !messages.iter().any(|m| m.contains("floats")),
        "{messages:?}"
    );
    // So does one that fits where it stands.
    let (xml, _) = compile(&world("", text));
    assert!(!xml.contains("<wp:anchor"), "{xml}");
}

#[test]
fn a_wrap_float_stands_against_its_side_beside_the_text() {
    let text = format!(
        "#figure(class: \"left\")[#image(\"box-60.svg\", alt: \"On the left\", width: 30mm)][Left] \
         Wrapped beside it. {FILLER}\n\n\
         #figure[#image(\"box-60.svg\", alt: \"Outside\", width: 30mm)][Outer] \
         Wrapped again. {FILLER}\n"
    );
    let world = world(
        "page { sides: two; }\nfigure { placement: wrap; }\n\
         figure.left { side: left; wrap-gap: 12pt; }\n",
        &text,
    );
    let (xml, messages) = compile(&world);
    assert!(
        !messages.iter().any(|m| m.contains("floats")),
        "{messages:?}"
    );
    let left = paragraph_starting(&xml, "Wrapped beside it.");
    assert_eq!(position(left, 'H'), ("margin".into(), "align=left".into()));
    let (from, offset) = line_offset(left);
    assert_eq!(from, "line");
    assert!((8.5..10.0).contains(&offset), "{offset}");
    assert!(
        left.contains(r#"<wp:wrapSquare wrapText="right"/>"#),
        "{left}"
    );
    // 12 pt from the text beside and below it.
    assert!(
        left.contains(r#"distB="152400" distL="152400" distR="152400""#),
        "{left}"
    );
    assert!(runs(left).contains("Left"));
    // The outer side by default, which Word mirrors on facing pages.
    let outer = paragraph_starting(&xml, "Wrapped again.");
    assert_eq!(
        position(outer, 'H'),
        ("margin".into(), "align=outside".into())
    );
    assert!(
        outer.contains(r#"<wp:wrapSquare wrapText="largest"/>"#),
        "{outer}"
    );
}

#[test]
fn a_tall_image_keeps_its_proportions_within_word_s_largest_page() {
    let mut world = world(
        "",
        "#image(\"tall.svg\", width: 50mm, alt: \"A tall strip.\")\n",
    );
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="4000"><rect width="100" height="4000"/></svg>"#;
    world.set_file("tall.svg", svg.to_vec()).unwrap();
    let (xml, _) = compile(&world);
    let extent = &xml[xml.find("<wp:extent ").expect(&xml)..];
    let number = |name: &str| -> i64 {
        let at = extent.find(&format!("{name}=\"")).unwrap() + name.len() + 2;
        extent[at..].split('"').next().unwrap().parse().unwrap()
    };
    let (cx, cy) = (number("cx"), number("cy"));
    // 50 mm wide would be 2,000 mm tall: the height is held at 22 inches
    // and the width narrowed with it.
    assert_eq!(cy, 22 * 914_400);
    assert!((cx * 40 - cy).abs() <= 40, "{cx} × {cy}");
}

/// A component whose `chart` has no mapping of its own, so that Word gets
/// a picture of its box.
struct Charts;

impl Component for Charts {
    fn manifest(&self) -> ComponentManifest {
        ComponentManifest::new(
            ComponentName::new("charts").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf, Target::Docx],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut chart = ElementSchema::new(Name::new("chart").unwrap(), ElementKind::Block);
        chart.body = Body::Content(ContentKind::Blocks);
        let mut declarations = Declarations::new();
        let mut map = ElementSchema::new(Name::new("map").unwrap(), ElementKind::Float);
        map.body = Body::Content(ContentKind::Blocks);
        // Without content, it has nothing to show in Word.
        let plan = ElementSchema::new(Name::new("plan").unwrap(), ElementKind::Float);
        declarations.elements = EcoVec::from([chart, map, plan]);
        declarations.mappings = [
            ("chart", Fallback::Picture),
            ("map", Fallback::Picture),
            ("plan", Fallback::Export),
        ]
        .map(|(name, fallback)| {
            MappingDecl::new(Name::new(name).unwrap(), []).with_fallback(fallback)
        })
        .into_iter()
        .collect();
        declarations
    }
}

/// A `wrap` float written in the flow, as its picture or a placeholder,
/// leaves no mark in the text of its paragraph.
#[test]
fn a_wrap_float_written_in_the_flow_leaves_no_box() {
    let picture = with_chart("map", "[A map.]");
    assert!(picture.contains("<wp:inline"), "{picture}");
    assert!(!picture.contains("<wp:anchor"), "{picture}");
    // Nothing in this one needs the pages laid out.
    let placeholder = with_chart("plan", "()");
    assert!(runs(&placeholder).contains("and on."), "{placeholder}");
    assert!(!placeholder.contains("<wp:anchor"), "{placeholder}");
}

/// The Word document of a paragraph with the element `name` of [`Charts`]
/// written in it by `call`, placed `wrap` level with its line.
fn with_chart(name: &str, call: &str) -> String {
    let mut registry = Registry::new();
    registry.register(Charts).unwrap();
    let manifest = format!("{MANIFEST}\n[components]\ncharts = {{ version = \"0.0.0\" }}\n");
    let mut world = World::builder()
        .components(registry)
        .build(&manifest, None)
        .unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    let styles = format!("{PAGE}charts.{name} {{ placement: wrap; wrap-align: anchor-line; }}\n");
    world.set_source("styles/main.fsty", &styles).unwrap();
    let text = format!("{FILLER} {FILLER} Here#charts.{name}{call} and on. {FILLER}\n");
    world.set_source("main.fol", &text).unwrap();
    compile(&world).0
}

#[test]
fn a_box_cut_at_a_page_break_is_pictured_whole() {
    let mut registry = Registry::new();
    registry.register(Charts).unwrap();
    let manifest = format!("{MANIFEST}\n[components]\ncharts = {{ version = \"0.0.0\" }}\n");
    let body: String = (0..40)
        .map(|i| format!("Line {i} of the chart.\n\n"))
        .collect();
    let mut world = World::builder()
        .components(registry)
        .build(&manifest, None)
        .unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "styles/main.fsty",
            &format!("doc {{ font: \"Source Serif 4\"; font-size: 9pt; }}\n{PAGE}"),
        )
        .unwrap();
    world
        .set_source("main.fol", &format!("#charts.chart[\n{body}]\n"))
        .unwrap();
    let (xml, _) = compile(&world);
    let extent = &xml[xml.find("<wp:extent ").expect(&xml)..];
    let cy: i64 = extent[extent.find("cy=\"").unwrap() + 4..]
        .split('"')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    // Taller than the 124 mm of one page's body: its slices together.
    assert!(cy > 124 * 36_000, "{cy}");
    assert_eq!(xml.matches("<wp:inline").count(), 1, "{xml}");
}

#[test]
fn the_same_document_gives_the_same_bytes() {
    let text = format!(
        "{FILLER}\n\n{FILLER}\n\n{FILLER}\n\n\
         #figure[#image(\"box-260.svg\", alt: \"A tall box\")][A tall figure]\n\n{FILLER}\n"
    );
    let variant = Name::new("notes").unwrap();
    let a = folio::compile(&world("", &text), Target::Docx, Some(&variant))
        .unwrap()
        .output
        .unwrap();
    let b = folio::compile(&world("", &text), Target::Docx, Some(&variant))
        .unwrap()
        .output
        .unwrap();
    assert_eq!(a, b);
}

#[test]
fn a_float_holds_its_table() {
    let text = "Before the table.\n\n\
                #figure(class: \"top\")[#grid(column-tracks: (1fr, 1fr), header-rows: 1)[\n\
                | Quantity | Unit |\n|---|---|\n| mass | kilogram |\n]][Units]\n\n\
                After the table.\n";
    let (xml, _) = compile(&world("figure.top { placement: top; }\n", text));
    let anchor = &xml[xml.find("<wp:anchor ").expect(&xml)..xml.find("</wp:anchor>").unwrap()];
    // The table is in the text box, not in the body.
    assert!(anchor.contains("<w:tbl>"), "{anchor}");
    assert!(runs(anchor).contains("kilogram"));
    assert_eq!(xml.matches("<w:tbl>").count(), 1, "{xml}");
    assert!(runs(anchor).contains("Units"));
}

#[test]
fn the_text_after_a_page_of_floats_starts_a_page() {
    let text = format!(
        "Before the figure.\n\n\
         #figure(class: \"page\")[#image(\"box-60.svg\", alt: \"Alone\")][On its own]\n\n\
         {FILLER}\n\n{FILLER}\n\n{FILLER}\n\n{FILLER}\n\n{FILLER}\n\n{FILLER}\n\n{FILLER}\n\n\
         {FILLER}\n\n{FILLER}\n\n{FILLER}\n"
    );
    let (xml, _) = compile(&world("figure.page { placement: page; }\n", &text));
    let paragraphs = paragraphs(&xml);
    let at = paragraphs
        .iter()
        .position(|p| p.contains("<wp:anchor"))
        .expect(&xml);
    assert!(paragraphs[at].contains("<w:pageBreakBefore/>"));
    // The page of floats holds only them: the next paragraph starts a
    // page.
    let next = paragraphs.get(at + 1).expect(&xml);
    assert!(next.contains("<w:pageBreakBefore/>"), "{next}");
}

/// A figure before a heading, which is cleared below it, moves with the
/// heading's place in the text.
#[test]
fn a_wrap_float_before_a_heading_moves_with_the_text() {
    let text = format!(
        "{FILLER}\n\n#figure[#image(\"box-60.svg\", alt: \"A box\", width: 30mm)][A box]\n\n\
         = Below it\n\n{FILLER}\n"
    );
    let (xml, _) = compile(&world("figure { placement: wrap; }\n", &text));
    assert_eq!(
        position(&xml, 'V'),
        ("paragraph".into(), "posOffset=0".into())
    );
}

/// What the first drawing in some markup is offset from down the page, and
/// by how many points.
fn line_offset(markup: &str) -> (String, f64) {
    let (from, offset) = position(markup, 'V');
    let offset: f64 = offset.trim_start_matches("posOffset=").parse().unwrap();
    (from, offset / 12_700.0)
}

/// The paragraph that anchors the figure written in it, in a build where
/// `figure` has `style`; and its own text before the figure and after it.
fn written_in(style: &str) -> (String, String, String) {
    let text = format!(
        "= Before it\n\nIts own text. {FILLER} {FILLER} It comes later on in its text Here#figure[#image(\"box-60.svg\", alt: \"A box\", \
         width: 30mm)][A box] and on. {FILLER}\n\nThe paragraph after it. {FILLER}\n"
    );
    let (xml, _) = compile(&world(
        &format!("figure {{ placement: wrap; wrap-gap: 9pt; {style} }}\n"),
        &text,
    ));
    assert_eq!(xml.matches("<wp:anchor ").count(), 1, "{xml}");
    let paragraph = paragraph_starting(&xml, "Its own text.");
    let (before, rest) = paragraph.split_once("<wp:anchor ").expect(paragraph);
    let (_, after) = rest.split_once("</wp:anchor>").unwrap();
    assert!(rest.contains("<wp:wrapSquare"), "{rest}");
    (paragraph.to_owned(), runs(before), runs(after))
}

/// A `wrap` figure is anchored in the paragraph it is written in, at its
/// start, level with the first line (SPEC §7.7, D-1778-2). Word sets what a
/// line of 18pt has beyond its text above it, so the baseline is the 3pt of
/// the font's descent above its foot, and the capitals start 6pt above that.
#[test]
fn a_wrap_float_is_anchored_in_its_own_paragraph() {
    let (paragraph, before, after) = written_in("");
    assert_eq!(before, "");
    assert!(after.starts_with("Its own text."), "{after}");
    let (from, offset) = line_offset(&paragraph);
    assert_eq!(from, "line");
    assert!((8.5..10.0).contains(&offset), "{offset}");
}

/// Level with the line it is written in, it is anchored at its place in the
/// text, and raised by as much as its alignment point asks.
#[test]
fn a_wrap_float_level_with_its_line_is_anchored_there() {
    let (top, before, after) = written_in("wrap-align: anchor-line;");
    assert!(before.ends_with(" Here"), "{before}");
    assert!(after.starts_with(" and on."), "{after}");
    let (from, offset) = line_offset(&top);
    assert_eq!(from, "line");
    assert!((8.5..10.0).contains(&offset), "{offset}");
    assert!(top.contains(r#"distT="0" distB="114300""#), "{top}");

    // By its foot: higher by its height, less that of the capitals. The
    // shorter lines beside it push its line down by one of 18pt, and Word
    // sets it from where that line stood before.
    let (foot, before, _) = written_in("wrap-align: anchor-line; align-point: bottom;");
    assert!(before.ends_with(" Here"), "{before}");
    let (from, raised) = line_offset(&foot);
    assert_eq!(from, "line");
    let extent = &foot[foot.find("<wp:extent ").unwrap()..];
    let height = extent[extent.find("cy=\"").unwrap() + 4..]
        .split('"')
        .next()
        .unwrap()
        .parse::<f64>()
        .unwrap()
        / 12_700.0;
    let capitals = raised - 18.0 + height - offset;
    assert!((5.0..7.0).contains(&capitals), "{capitals}");
    // The lines above it keep the gap.
    assert!(foot.contains(r#"distT="114300""#), "{foot}");
}

/// Word swaps `outside` on every second page, so a one-sided document names
/// the right (D-1778-2).
#[test]
fn a_wrap_float_keeps_its_side_in_a_one_sided_document() {
    let side = |style: &str| {
        let text = "Its own text. Here#figure[#image(\"box-60.svg\", alt: \"A box\", \
                    width: 30mm)][A box] and on.\n";
        let (xml, _) = compile(&world(
            &format!("figure {{ placement: wrap; }}\n{style}"),
            text,
        ));
        position(&xml, 'H').1
    };
    assert_eq!(side(""), "align=right");
    assert_eq!(side("figure { side: inner; }\n"), "align=left");
    assert_eq!(side("page { sides: two; }\n"), "align=outside");
}

/// The first paragraph of a figure's text box has no more above it than half
/// the leading of the picture's line, as in layout, whatever its style says,
/// and the box ends as far below its caption (D-1778-2).
#[test]
fn a_wrap_float_is_spaced_in_its_box_as_layout_spaces_it() {
    let text = "Its own text. Here#figure[#image(\"box-60.svg\", alt: \"A box\", \
                width: 30mm)][A box] and on.\n";
    let style = "figure { placement: wrap; space-before: 12pt; space-after: 12pt; }\n\
                 doc { leading: 6pt; }\ncaption { space-before: 5pt; }\n";
    let (xml, _) = compile(&world(style, text));
    let boxed = &xml[xml.find("<w:txbxContent>").unwrap()..xml.find("</w:txbxContent>").unwrap()];
    let paragraphs = paragraphs(boxed);
    let twips = |paragraph: &str, name: &str| -> i32 {
        let from = &paragraph[paragraph.find(name).expect(paragraph) + name.len()..];
        from[..from.find('"').unwrap()].parse().unwrap()
    };
    let (picture, caption) = (paragraphs[0], paragraphs[1]);
    assert_eq!(twips(picture, "w:before=\""), 60, "{picture}");
    // The picture's line ends 1.8pt and half its leading below it, 5pt above
    // the caption's line, whose leading Word sets above the text.
    assert_eq!(twips(picture, "w:after=\""), 36 + 100, "{picture}");
    assert_eq!(twips(caption, "w:before=\""), 0, "{caption}");
    assert_eq!(twips(caption, "w:after=\""), 60, "{caption}");
}

/// Where a caption of several lines holds something taller than its text,
/// its spaces are left to Word but for those at the ends of the box.
#[test]
fn a_wrap_float_with_a_tall_line_in_a_long_caption_keeps_its_spaces() {
    let inside = |formula: &str| {
        let text = format!(
            "Its own text. Here#figure[#image(\"box-60.svg\", alt: \"A box\", width: 30mm)]\
             [A caption with {formula} of several lines beside the text] and on. {FILLER}\n"
        );
        let style = "figure { placement: wrap; width: 32mm; }\ncaption { space-before: 5pt; }\n";
        let (xml, _) = compile(&world(style, &text));
        let from = xml.find("<w:txbxContent>").expect(&xml);
        let boxed = &xml[from..xml.find("</w:txbxContent>").unwrap()];
        paragraphs(boxed)[1].to_owned()
    };
    // Spaced as layout spaces it, against left as its style has it.
    assert!(inside("$x$").contains("w:before=\"0\""));
    assert!(!inside("$mat(1; 2; 3; 4)$").contains("w:before="));
}

/// A label on a figure without a caption is a bookmark around its picture,
/// which is spaced as one without a label is; a figure with a frame
/// loses only the space around it.
#[test]
fn a_labelled_or_padded_wrap_float_keeps_its_spaces() {
    let boxed = |figure: &str, style: &str| {
        let text = format!("Its own text. Here{figure} and on.\n\nSee it.\n");
        let style = format!("figure {{ placement: wrap; {style} }}\ndoc {{ leading: 6pt; }}\n");
        let (xml, _) = compile(&world(&style, &text));
        let from = xml.find("<w:txbxContent>").unwrap();
        xml[from..xml.find("</w:txbxContent>").unwrap()].to_owned()
    };
    let figure = "#figure[#image(\"box-60.svg\", alt: \"A box\", width: 30mm)]";
    let spacing = |xml: &str| {
        let from = &xml[xml.find("<w:spacing ").expect(xml)..];
        from[..from.find("/>").unwrap()].to_owned()
    };
    let plain = boxed(figure, "");
    let labelled = boxed(&format!("{figure}<box>"), "");
    assert!(labelled.contains("<w:bookmarkStart"), "{labelled}");
    assert!(plain.contains("w:before=\"60\""), "{plain}");
    assert_eq!(spacing(&labelled), spacing(&plain));
    // The border's own space is all that stands above and below the picture.
    let framed = boxed(
        figure,
        "border: 0.5pt solid #000000; padding: 10pt; space-before: 12pt; space-after: 12pt;",
    );
    assert!(spacing(&framed).contains("w:before=\"0\""), "{framed}");
    assert!(spacing(&framed).contains("w:after=\"0\""), "{framed}");
}

/// A paragraph with no room beside its figures stands below them, which stand
/// at its top: they are not raised from its first line.
#[test]
fn wrap_floats_with_no_room_beside_them_stand_at_their_paragraphs_top() {
    let figure = |side: &str| {
        format!(
            "#figure(class: \"{side}\")[#image(\"box-60.svg\", alt: \"A box\", \
             width: 32mm)][A box]"
        )
    };
    let text = format!(
        "{FILLER}\n\nIts own text.{}{} {FILLER}\n",
        figure("left"),
        figure("right")
    );
    let style = "figure { placement: wrap; }\n\
                 .left { side: left; }\n.right { side: right; }\n";
    let (xml, _) = compile(&world(style, &text));
    let paragraph = paragraph_starting(&xml, "Its own text.");
    assert_eq!(paragraph.matches("<wp:anchor ").count(), 2, "{paragraph}");
    let at_top = r#"<wp:positionV relativeFrom="paragraph"><wp:posOffset>0<"#;
    assert_eq!(paragraph.matches(at_top).count(), 2, "{paragraph}");
}

/// A figure that layout sets at the top of the next page, beside the rest of
/// its paragraph, is not level with the paragraph after it.
#[test]
fn a_wrap_float_beside_the_end_of_its_paragraph_stands_where_layout_sets_it() {
    let words = "word ".repeat(184);
    let text = format!(
        "{FILLER} {FILLER} {FILLER} {FILLER} {FILLER} {words}\n\n\
         Its own text. {FILLER} Here#figure[#image(\"box-60.svg\", alt: \"A box\", \
         width: 30mm)][A box] and on. {FILLER}\n\nThe paragraph after it. {FILLER}\n"
    );
    let (xml, _) = compile(&world("figure { placement: wrap; }\n", &text));
    let after = paragraph_starting(&xml, "The paragraph after it.");
    let (from, offset) = position(after, 'V');
    assert_eq!((from.as_str(), offset.as_str()), ("margin", "posOffset=0"));
}

#[test]
fn a_wrap_float_with_no_text_beside_it_moves_on_as_in_folio() {
    let text = "A paragraph before the figure.\n\n\
                #figure[#image(\"box-60.svg\", alt: \"Last\", width: 30mm)][Last]\n";
    let (xml, _) = compile(&world("figure { placement: wrap; }\n", text));
    // Layout moves it to the top of a page of its own; so does Word, not
    // level with the paragraph before it.
    let anchoring = paragraphs(&xml)
        .into_iter()
        .find(|p| p.contains("<wp:anchor"))
        .expect(&xml);
    assert!(!own_text(anchoring).starts_with("A paragraph"), "{xml}");
    assert!(anchoring.contains("<w:pageBreakBefore/>"), "{anchoring}");
    assert_eq!(position(anchoring, 'V').0, "margin");
    assert!(anchoring.contains("<wp:wrapSquare"));
}

#[test]
fn tables_a_float_parted_stay_two_tables() {
    let grid = "#grid(column-tracks: (1fr, 1fr))[\n| a | b |\n]\n\n";
    let text = format!(
        "{grid}#figure(class: \"top\")[#image(\"box-60.svg\", alt: \"Between\")][Between]\n\n\
         {grid}After the tables.\n"
    );
    let (xml, _) = compile(&world("figure.top { placement: top; }\n", &text));
    let body = &xml[..xml.find("<w:sectPr").unwrap_or(xml.len())];
    // An empty paragraph between the tables keeps them apart.
    assert!(!body.contains("</w:tbl><w:tbl>"), "{body}");
    assert_eq!(body.matches("<w:tbl>").count(), 2);
}

#[test]
fn a_page_break_before_a_float_stays_in_the_body() {
    let text = "Before the list.\n\n\
                - #figure(class: \"top\")[#image(\"box-60.svg\", alt: \"First\")][First]\n\n  \
                The item's text.\n";
    let (xml, _) = compile(&world(
        "figure.top { placement: top; }\nlist { break-before: page; }\n",
        text,
    ));
    // The figure's own paragraphs are in its text box, where Word ignores
    // a page break: the body's next paragraph starts the page instead.
    assert!(xml.contains("<wp:anchor"), "{xml}");
    let next = paragraphs(&xml)
        .into_iter()
        .find(|p| own_text(p).contains("The item"))
        .expect(&xml);
    assert!(next.contains("<w:pageBreakBefore/>"), "{xml}");
}

#[test]
fn a_page_break_inside_a_float_stays_in_it() {
    let text = "Before the figure.\n\n\
                #figure(class: \"top\")[#image(\"box-60.svg\", alt: \"Top\")][A caption]\n\n\
                After the figure.\n";
    let (xml, _) = compile(&world(
        "figure.top { placement: top; }\ncaption { break-before: page; }\n",
        text,
    ));
    assert!(xml.contains("<wp:anchor"), "{xml}");
    // The caption's break is the float's own: layout breaks no page in
    // the flow for it.
    let after = paragraph_starting(&xml, "After the figure.");
    assert!(!after.contains("<w:pageBreakBefore/>"), "{after}");
}

/// A figure's table that stays in the flow is kept with the caption after
/// it: every paragraph of its cells keeps with the next, so Word sets the
/// table and its caption on one page (#1065).
#[test]
fn a_table_in_the_flow_keeps_with_its_caption() {
    let text = "Before the table.\n\n\
                #figure(class: \"here\")[#grid(column-tracks: (1fr, 1fr), header-rows: 1)[\n\
                | Quantity | Unit |\n|---|---|\n| length | metre |\n| mass | kilogram |\n]][Units]\n\n\
                After the table.\n";
    let (xml, _) = compile(&world("figure.here { placement: here; }\n", text));
    assert!(!xml.contains("<wp:anchor"), "{xml}");
    let start = xml.find("<w:tbl>").expect(&xml);
    let end = xml.find("</w:tbl>").unwrap();
    let table = &xml[start..end];
    // Every cell's paragraph keeps with the next.
    let cells = table.matches("<w:p>").count() + table.matches("<w:p ").count();
    assert_eq!(cells, 6, "{table}");
    assert_eq!(table.matches("<w:keepNext/>").count(), cells, "{table}");
    // The caption is the paragraph right after the table.
    let after = &xml[end..];
    let caption = &after[..after.find("</w:p>").unwrap()];
    assert!(runs(caption).contains("Units"), "{caption}");
    // The text after the figure is not kept with it.
    let rest = paragraph_starting(&xml, "After the table.");
    assert!(!rest.contains("<w:keepNext/>"), "{rest}");
}

/// A table with nothing after it in its figure is kept with nothing.
#[test]
fn a_table_last_in_its_figure_is_not_kept_with_what_follows() {
    let text = "#figure(class: \"here\")[#grid(column-tracks: (1fr, 1fr))[\n\
                | length | metre |\n]]\n\nAfter the table.\n";
    let (xml, _) = compile(&world(
        "figure.here { placement: here; keep-together: true; }\n",
        text,
    ));
    let table = &xml[xml.find("<w:tbl>").expect(&xml)..xml.find("</w:tbl>").unwrap()];
    assert!(!table.contains("<w:keepNext/>"), "{table}");
}

/// Two tables before a caption are kept with it, through the empty
/// paragraph between them.
#[test]
fn two_tables_keep_with_their_caption() {
    let text = "#figure(class: \"here\")[#grid(column-tracks: (1fr, 1fr))[\n\
                | length | metre |\n]\n\n#grid(column-tracks: (1fr, 1fr))[\n\
                | mass | kilogram |\n]][Units]\n\nAfter.\n";
    let (xml, _) = compile(&world("figure.here { placement: here; }\n", text));
    let first = xml.find("</w:tbl>").expect(&xml);
    let second = first + xml[first..].find("<w:tbl>").expect(&xml);
    let between = &xml[first..second];
    assert!(
        between.contains("<w:p>") || between.contains("<w:p "),
        "{between}"
    );
    assert!(!between.contains(r#"<w:keepNext w:val="0"/>"#), "{between}");
    assert!(between.contains("<w:keepNext/>"), "{between}");
}

/// A table layout breaks across pages is kept with what follows by its
/// last row alone, which Word does not move to a page of its own.
#[test]
fn a_long_table_keeps_with_what_follows_by_its_last_row() {
    let rows: String = (0..60)
        .map(|i| format!("| Row {i} | value {i} |\n"))
        .collect();
    let text = format!(
        "= Kept\n\n#grid(column-tracks: (1fr, 1fr))[\n{rows}]\n\nAfter the table, in the \
         section.\n"
    );
    let (xml, _) = compile(&world("section { keep-together: true; }\n", &text));
    let table = &xml[xml.find("<w:tbl>").expect(&xml)..xml.find("</w:tbl>").unwrap()];
    assert_eq!(table.matches("<w:keepNext/>").count(), 1, "{table}");
    let last = &table[table
        .rfind("<w:tr>")
        .or_else(|| table.rfind("<w:tr "))
        .unwrap()..];
    assert!(last.contains("<w:keepNext/>"), "{last}");
}

/// The `w:br` that clears anchored drawings.
const CLEAR: &str = r#"<w:br w:type="textWrapping" w:clear="all"/>"#;

/// The body's paragraph just before the one whose own text starts with
/// `start`.
fn paragraph_before<'a>(xml: &'a str, start: &str) -> &'a str {
    let all = paragraphs(xml);
    let at = all
        .iter()
        .position(|p| own_text(p).starts_with(start))
        .unwrap_or_else(|| panic!("no paragraph starts with {start:?}: {xml}"));
    all[at.checked_sub(1).expect("a paragraph before it")]
}

/// A heading that meets a `wrap` float is cleared below it in Word too: a
/// paragraph a point high that holds a break clearing anchored drawings
/// stands before it, kept with it, so Word sets it below the float
/// (#1066). One with `wrap-clear: none` has none.
#[test]
fn a_heading_that_meets_a_wrap_float_is_cleared_below_it() {
    let text = "#figure[#image(\"box-60.svg\", alt: \"A box\", width: 40mm)][Beside] \
                Short.\n\n= Cleared below\n\nText after the heading.\n";
    let (xml, _) = compile(&world("figure { placement: wrap; }\n", text));
    let clear = paragraph_before(&xml, "Cleared below");
    assert!(clear.contains(CLEAR), "{clear}");
    assert!(clear.contains("<w:keepNext/>"), "{clear}");
    assert!(
        clear.contains(r#"w:line="20" w:lineRule="exact""#),
        "{clear}"
    );
    assert_eq!(own_text(clear), "", "{clear}");
    assert!(!paragraph_starting(&xml, "Cleared below").contains(CLEAR));
    assert_eq!(xml.matches(CLEAR).count(), 1, "{xml}");
    // Set beside the float, as layout sets it, it has none.
    let (xml, _) = compile(&world(
        "figure { placement: wrap; }\nheading { wrap-clear: none; }\n",
        text,
    ));
    assert!(!xml.contains(CLEAR), "{xml}");
}

/// An answer over its space stands below a `wrap` float it meets, as layout
/// sets it, for its lines are as wide as the body (SPEC §6.3).
#[test]
fn an_overlaid_answer_that_meets_a_wrap_float_is_cleared_below_it() {
    let text = "#figure[#image(\"box-60.svg\", alt: \"A box\", width: 40mm)][Beside] \
                Short.\n\n#section(class: \"answer\")[Nine metres.]\n\nAfter.\n";
    let of = |answer: &str| {
        let style = format!("figure {{ placement: wrap; }}\nsection.answer {{ {answer} }}\n");
        compile(&world(&style, text)).0
    };
    let xml = of("display: overlay; rule-lines: 4;");
    assert!(
        paragraph_before(&xml, "Nine metres.").contains(CLEAR),
        "{xml}"
    );
    assert!(!of("").contains(CLEAR));
    // A table that asks to stand beside the float does so over its space.
    let text = "#figure[#image(\"box-60.svg\", alt: \"A box\", width: 40mm)][Beside] \
                Short.\n\n#grid(column-tracks: (1fr, 1fr))[\n| length | metre |\n]\n";
    let style = "figure { placement: wrap; }\n\
                 grid { display: overlay; min-height: 40mm; wrap-clear: none; }\n";
    let xml = compile(&world(style, text)).0;
    assert!(!xml.contains(CLEAR), "{xml}");
}

/// A table that meets a `wrap` float has the paragraph of the break before
/// it, as Word holds no break before a table's first row.
#[test]
fn a_table_that_meets_a_wrap_float_is_cleared_below_it() {
    let text = "#figure[#image(\"box-60.svg\", alt: \"A box\", width: 40mm)][Beside] \
                Short.\n\n#grid(column-tracks: (1fr, 1fr))[\n| length | metre |\n]\n\nAfter.\n";
    let (xml, _) = compile(&world("figure { placement: wrap; }\n", text));
    let table = xml.find("<w:tbl>").expect(&xml);
    let before = &xml[..table];
    let paragraph = &before[before
        .rfind("<w:p>")
        .or_else(|| before.rfind("<w:p "))
        .unwrap()..];
    assert!(paragraph.contains(CLEAR), "{paragraph}");
    assert_eq!(xml.matches(CLEAR).count(), 1, "{xml}");
}

/// A heading before a `wrap` float, and one in a note, have no break.
#[test]
fn a_heading_before_a_wrap_float_has_no_break() {
    let text = "= Before\n\n#figure[#image(\"box-60.svg\", alt: \"A box\", width: 40mm)][Beside] \
                Wrapped.#footnote[$ x^2 $]\n";
    let (xml, _) = compile(&world("figure { placement: wrap; }\n", text));
    assert!(!xml.contains(CLEAR), "{xml}");
}

/// How far below the top of `fragment` the box of `location` starts.
fn top_of(fragment: &Fragment, location: Location) -> Option<Abs> {
    fragment.items.iter().find_map(|(at, item)| {
        let FragmentItem::Group(group) = item else {
            return None;
        };
        match group.location() == location {
            true => Some(at.y),
            false => top_of(group, location).map(|y| at.y + y),
        }
    })
}

/// On a baseline grid a paragraph that wraps keeps the spacing of its lines,
/// so a figure stands as far from its line's baseline as on the page.
#[test]
fn a_wrap_float_on_a_baseline_grid_is_level_with_its_line() {
    let text = format!(
        "Its own text. {FILLER} {FILLER} It comes later on in its text Here#figure[#image(\"box-60.svg\", \
         alt: \"A box\", width: 30mm)][A box] and on. {FILLER}\n"
    );
    let style = "page { baseline-grid: 23pt; }\n\
                 figure { placement: wrap; wrap-align: anchor-line; }\n";
    let world = world(style, &text);
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let page = &pages.pages[0];
    let line = page.beside.first().expect("the figure's line");
    let top = top_of(&page.fragment, line.location).expect("the figure");
    let baseline = top - line.top;
    let off = (page.baselines.iter())
        .map(|b| (*b - baseline).to_pt().abs())
        .fold(f64::INFINITY, f64::min);
    assert!(off < 0.01, "{off} from {:?}", page.baselines);
}
