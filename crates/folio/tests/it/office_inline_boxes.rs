//! Inline boxes in Word and PowerPoint (SPEC §7.2, §11, #1631, D-1631-2):
//! in Word a box's fill is run shading and its border a run border, held in
//! the element's character style, its padding and rounded corners left out
//! and reported; in PowerPoint a fill alone is the runs' highlight, and a
//! bordered box a shape behind the text where Folio's layout sets it.

use std::io::{Cursor, Read};

use crate::pptx_layouts::with_layout_frames;
use folio::{BuildKey, Name, ReportItem, Target, World};

const ELEMENTS: &str = "#element pill() {\n  kind: inline\n  body: inline\n}\n\
                        #element mark-src() {\n  kind: inline\n  body: inline\n}\n\n";

const SHEET: &str = "doc { font: \"Source Serif 4\"; font-size: 11pt; }\n\
                     pill { export-name: \"Pill\"; background: #dde6ff; \
                     border: 0.75pt solid #3355aa; padding: 1pt 4pt; border-radius: 50%; }\n\
                     mark-src { background: #fff27a; padding: 0pt 1.5pt; }\n";

fn world(target: &str, text: &str) -> World {
    let manifest = format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
         [variants.a]\ntargets = [\"{target}\"]\n\n[variants.b]\ntargets = [\"{target}\"]\n\n\
         [numbering-groups.both]\nvariants = [\"a\", \"b\"]\n"
    );
    let mut world = World::new(&manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world.set_source("styles/main.fsty", SHEET).unwrap();
    world
        .set_source("main.fol", &format!("{ELEMENTS}{text}"))
        .unwrap();
    world
}

/// The parts of the compiled file whose names start with `prefix`,
/// joined.
fn parts(world: &World, target: Target, prefix: &str) -> String {
    let variant = Name::new("a").unwrap();
    let compiled = folio::compile(world, target, Some(&variant)).unwrap();
    let errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == folio::Severity::Error)
        .map(|d| d.message.to_string())
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    let bytes = compiled.output.expect("the build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut out = String::new();
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).unwrap();
        let name = file.name().unwrap_or_default().into_owned();
        if name.starts_with(prefix) && name.ends_with(".xml") {
            file.read_to_string(&mut out).unwrap();
        }
    }
    if prefix == "ppt/slides/slide1.xml" {
        out = with_layout_frames(&mut archive, &out, 1);
    }
    out
}

/// The properties left out and the shapes reported, with their elements.
fn report(world: &World, target: Target) -> Vec<(String, String)> {
    let key = BuildKey {
        variant: Some(Name::new("a").unwrap()),
        version: None,
        target,
    };
    let reports = folio::export_report(world, [key]).unwrap();
    let mut out: Vec<(String, String)> = reports[0]
        .items
        .iter()
        .filter_map(|item| match &item.item {
            ReportItem::Unsupported {
                property, element, ..
            } => Some((property.clone(), element.clone())),
            ReportItem::Placed { element, .. } => Some(("placed".into(), element.clone())),
            _ => None,
        })
        .collect();
    out.sort();
    out
}

const TEXT: &str = "A tag #pill[Higher] and #mark-src[a highlight] in a line.\n";

#[test]
fn word_writes_a_box_as_run_shading_and_border_in_its_character_style() {
    let world = world("docx", TEXT);
    let styles = parts(&world, Target::Docx, "word/styles.xml");
    let start = styles
        .find("w:styleId=\"Pill\"")
        .expect("a character style Pill");
    let pill = &styles[start..start + styles[start..].find("</w:style>").unwrap()];
    assert!(
        pill.contains("<w:bdr w:val=\"single\" w:sz=\"6\""),
        "{pill}"
    );
    assert!(pill.contains("w:fill=\"DDE6FF\""), "{pill}");
    let document = parts(&world, Target::Docx, "word/document.xml");
    // The highlight, which has no export name, is shaded directly.
    assert!(document.contains("w:fill=\"FFF27A\""), "{document}");
    // Text stays in styles: the pill's run names its style and sets no
    // shading of its own.
    let higher = document.find(">Higher<").unwrap();
    let run = &document[document[..higher].rfind("<w:r>").unwrap()..higher];
    assert!(run.contains("<w:rStyle w:val=\"Pill\"/>"), "{run}");
    assert!(!run.contains("w:shd"), "{run}");
    let report = report(&world, Target::Docx);
    for expected in [
        ("border-radius", "project.pill"),
        ("padding", "project.mark-src"),
        ("padding", "project.pill"),
    ] {
        assert!(
            report.contains(&(expected.0.into(), expected.1.into())),
            "{report:?}"
        );
    }
}

#[test]
fn powerpoint_highlights_a_fill_and_draws_a_bordered_box_as_a_shape() {
    let world = world(
        "pptx",
        &format!("#slide[\n{TEXT}\n#pause\n\nThen #pill[Done].\n]\n"),
    );
    let slide = parts(&world, Target::Pptx, "ppt/slides/slide1.xml");
    assert!(
        slide.contains("<a:highlight><a:srgbClr val=\"FFF27A\"/></a:highlight>"),
        "{slide}"
    );
    // Each pill a shape of its own, rounded as layout rounds it.
    assert_eq!(slide.matches("name=\"Folio: pill\"").count(), 4, "{slide}");
    assert!(slide.contains("<a:cubicBezTo>"), "{slide}");
    // The pill after the pause appears with its text: one entrance for the
    // paragraph and one for its shape.
    assert_eq!(slide.matches("presetClass=\"entr\"").count(), 2, "{slide}");
    let report = report(&world, Target::Pptx);
    for expected in [("padding", "project.mark-src"), ("placed", "project.pill")] {
        assert!(
            report.contains(&(expected.0.into(), expected.1.into())),
            "{report:?}"
        );
    }
}

#[test]
fn a_box_a_variant_hides_reaches_no_office_file() {
    for target in ["docx", "pptx"] {
        let text = "#slide[\nShown #in-variant(\"a\")[#pill[secret words here]] text.\n]\n";
        let world = world(target, text);
        let target = match target {
            "docx" => Target::Docx,
            _ => Target::Pptx,
        };
        let name = Name::new("b").unwrap();
        let found = folio::check_leaks(&world, target, Some(&name), None).unwrap();
        assert!(found.is_empty(), "{found:?}");
        let name = Name::new("a").unwrap();
        let found = folio::check_leaks(&world, target, Some(&name), None).unwrap();
        assert!(found.is_empty(), "{found:?}");
    }
}

#[test]
fn a_pill_that_starts_a_paragraph_keeps_its_left_side_in_powerpoint() {
    let world = world("pptx", "#slide[\n#pill[Higher] starts the line.\n]\n");
    let slide = parts(&world, Target::Pptx, "ppt/slides/slide1.xml");
    // A zero-width space spaced by the pill's left padding and border,
    // 4.75pt, before its text.
    assert!(
        slide.contains("spc=\"475\"/><a:t>\u{200B}</a:t>"),
        "{slide}"
    );
}

#[test]
fn pills_written_by_one_helper_are_drawn_once_each_on_their_own_slides() {
    let text = "#let tag(x) = pill[#x]\n\
                #slide[\nOne #tag[A] and #tag[B] here.\n]\n\
                #slide[\nTwo #tag[C] there.\n]\n";
    let world = world("pptx", text);
    let first = parts(&world, Target::Pptx, "ppt/slides/slide1.xml");
    let second = parts(&world, Target::Pptx, "ppt/slides/slide2.xml");
    // Two shapes on the first slide and one on the second, each a group
    // and its shape.
    assert_eq!(first.matches("name=\"Folio: pill\"").count(), 4, "{first}");
    assert_eq!(
        second.matches("name=\"Folio: pill\"").count(),
        2,
        "{second}"
    );
}

/// The numbers of an attribute in every tag that starts with `tag`.
fn numbers(xml: &str, tag: &str, attribute: &str) -> Vec<f64> {
    xml.split(tag)
        .skip(1)
        .map(|rest| {
            let start = rest.find(attribute).unwrap() + attribute.len();
            let rest = &rest[start..];
            rest[..rest.find('"').unwrap()].parse().unwrap()
        })
        .collect()
}

/// The baselines of a page's lines, down the page, with those of raised
/// and lowered text left out.
fn baselines(fragment: &folio::Fragment, y: f64, out: &mut Vec<f64>) {
    for (at, item) in &fragment.items {
        match item {
            folio::FragmentItem::Group(group) => baselines(group, y + at.y.to_pt(), out),
            folio::FragmentItem::Text(_) => {
                let line = y + at.y.to_pt();
                if out.last().is_none_or(|last| (last - line).abs() > 0.5) {
                    out.push(line);
                }
            }
            _ => {}
        }
    }
}

/// Where layout sets the baselines of the first slide of `text`, and where
/// PowerPoint sets those of its body's paragraphs, `lines` of them each:
/// three quarters of an exact spacing below a line's top
/// (`tests/office/README.md`), the text 0.05in below its box's top.
fn slide_baselines(text: &str, lines: &[usize]) -> (Vec<f64>, Vec<f64>, String) {
    let slide = parts(&world("pptx", text), Target::Pptx, "ppt/slides/slide1.xml");
    let name = Name::new("a").unwrap();
    let pages = folio::pages(&world("pdf", text), Target::Pdf, Some(&name))
        .unwrap()
        .unwrap();
    let mut laid = Vec::new();
    baselines(&pages.pages[0].fragment, 0.0, &mut laid);
    let content = &slide[slide.find("name=\"Content\"").unwrap()..];
    let content = &content[..content.find("</p:sp>").unwrap()];
    let mut top = numbers(content, "<a:off ", "y=\"")[0] / 12_700.0 + 3.6;
    let paragraphs: Vec<&str> = content.split("<a:pPr").skip(1).collect();
    assert_eq!(paragraphs.len(), lines.len(), "{content}");
    let mut set = Vec::new();
    for (paragraph, lines) in paragraphs.iter().zip(lines) {
        let spacing = numbers(paragraph, "<a:lnSpc>", "val=\"");
        let spacing = spacing.first().unwrap_or_else(|| panic!("{paragraph}")) / 100.0;
        let before = numbers(paragraph, "<a:spcBef>", "val=\"");
        top += before.first().copied().unwrap_or(0.0) / 100.0;
        for _ in 0..*lines {
            set.push(top + 0.75 * spacing);
            top += spacing;
        }
    }
    (laid, set, slide)
}

fn assert_on_lines((laid, set, slide): (Vec<f64>, Vec<f64>, String)) {
    assert_eq!(laid.len(), set.len(), "{laid:?} {set:?} {slide}");
    for (laid, at) in laid.iter().zip(&set) {
        assert!((laid - at).abs() < 0.1, "{at} for {laid}: {slide}");
    }
}

#[test]
fn the_text_of_a_slide_with_pills_stands_on_layouts_baselines_in_powerpoint() {
    assert_on_lines(slide_baselines(
        "#slide[\n= Tags\n\nA tag #pill[Higher] here.\n\nThen #pill[Done] there.\n\n\
         And #pill[Core] last.\n]\n",
        &[1, 1, 1, 1],
    ));
}

#[test]
fn text_after_a_wrapped_paragraph_and_a_figure_stands_on_layouts_baselines() {
    let long = "words that go on and on across the whole slide ".repeat(5);
    let text = format!(
        "#slide[\nA tag #pill[Higher] and {long}.\n\nThen #pill[Done] there.\n\n\
         #figure(caption: [A box #pill[Core] drawn])[#draw(alt: \"A box\")[#shape(rect((0, 0), \
         (3, 2)))]]\n\nAfter #pill[it].\n]\n"
    );
    let (laid, set, slide) = slide_baselines(&text, &[2, 1, 1, 1]);
    assert_on_lines((laid, set, slide));
}

/// The top of the first box on a page that holds a line itself.
fn text_top(fragment: &folio::Fragment, y: f64) -> Option<f64> {
    let text = |(_, item): &(_, folio::FragmentItem)| matches!(item, folio::FragmentItem::Text(_));
    if fragment.items.iter().any(text) {
        return Some(y);
    }
    fragment.items.iter().find_map(|(at, item)| match item {
        folio::FragmentItem::Group(group) => text_top(group, y + at.y.to_pt()),
        _ => None,
    })
}

#[test]
fn a_line_with_an_inline_formula_stands_on_layouts_baseline() {
    let text = "#slide[\nA formula $x^2$ and #pill[Higher] here.\n]\n";
    let deck = world("pptx", text);
    let slide = parts(&deck, Target::Pptx, "ppt/slides/slide1.xml");
    let master = parts(&deck, Target::Pptx, "ppt/slideMasters/slideMaster1.xml");
    let content = &slide[slide.find("name=\"Content\"").unwrap()..];
    assert!(!content.contains("<a:lnSpc>"), "{content}");
    let body = &master[master.find("<p:bodyStyle>").unwrap()..];
    let percent = numbers(body, "<a:lnSpc>", "val=\"")[0] / 100_000.0;
    let name = Name::new("a").unwrap();
    let pages = folio::pages(&world("pdf", text), Target::Pdf, Some(&name))
        .unwrap()
        .unwrap();
    // Its baseline in layout: below the font's ascent, 1.036em. The half of the leading is dropped at the
    // slide's top.
    let ascent = 1.036;
    let line = text_top(&pages.pages[0].fragment, 0.0).unwrap();
    let laid = line + ascent * 11.0;
    // Three quarters down PowerPoint's line, a percentage of its own spacing
    // of 1.2em (D-1960-1).
    let drop = 0.75 * percent * 1.2 * 11.0;
    let set = numbers(content, "<a:off ", "y=\"")[0] / 12_700.0 + 3.6 + drop;
    assert!((laid - set).abs() < 0.1, "{set} for {laid}: {slide}");
}

#[test]
fn a_list_item_that_starts_with_a_pill_counts_the_pills_side_once() {
    let world = world("pptx", "#slide[\n- #pill[Higher] first\n]\n");
    let slide = parts(&world, Target::Pptx, "ppt/slides/slide1.xml");
    let master = parts(&world, Target::Pptx, "ppt/slideMasters/slideMaster1.xml");
    let content = &slide[slide.find("name=\"Content\"").unwrap()..];
    let text = numbers(content, "<a:off ", "x=\"")[0] + 91_440.0;
    // The item takes the master's indents (#1896), whose text starts at the
    // level's margin, its bullet hung back from there.
    assert!(!content.contains("marL="), "{slide}");
    let levels = &master[master.find("<p:bodyStyle>").unwrap()..];
    let start = text + numbers(levels, "<a:lvl1pPr ", "marL=\"")[0];
    let pill = numbers(&slide, "<a:off ", "x=\"")[1];
    // The words' zero-width space, as wide as the pill's side, starts at
    // the pill's left.
    assert!(
        (start - pill).abs() < 0.5 * 12_700.0,
        "{start} {pill}: {slide}"
    );
}
