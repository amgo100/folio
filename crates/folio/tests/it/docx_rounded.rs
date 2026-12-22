//! Rounded blocks in Word (SPEC §7.2, §11.2, #1630, #1727): text boxes
//! that stand in the flow and move what follows them down, slices of a
//! block broken across pages, and boxes as wide as their text, which keep
//! it on one line.

use folio::{Target, World};

/// A5 with 15mm margins.
const PAGE: &str = "page { page-size: A5; margin-top: 15mm; margin-bottom: 15mm; \
                    margin-inner: 15mm; margin-outer: 15mm; }\n\
                    doc { font: \"Source Serif 4\"; font-size: 10pt; }\n\
                    paragraph { space-after: 3pt; }\n";

const DECLS: &str = "#element field() {\n  kind: block\n  body: blocks\n}\n\n\
                     #element card(label: str = \"Key idea\") {\n  kind: block\n  body: blocks\n}\n\n";

/// A field drawn as a rounded box with 6pt around it.
const FIELD: &str = "field { background: #e8eef7; border-radius: 6pt; padding: 8pt; \
                     space-before: 6pt; space-after: 6pt; breakable: true; }\n";

fn world(style: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en\"\nstyles = [\"styles/main.fsty\"]\n\n[components]\nmulticol = {}\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source("styles/main.fsty", &format!("{PAGE}{style}"))
        .unwrap();
    world
        .set_source("main.fol", &format!("{DECLS}{text}"))
        .unwrap();
    world
}

/// Word's document part of a build, and its diagnostics.
fn document(world: &World) -> (String, Vec<String>) {
    use std::io::Read;
    let built = folio::compile(world, Target::Docx, None).unwrap();
    let messages = built
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    let bytes = built.output.expect("a DOCX file");
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes.to_vec())).unwrap();
    let mut file = archive.by_name("word/document.xml").unwrap();
    let mut text = String::new();
    file.read_to_string(&mut text).unwrap();
    (text, messages)
}

/// The text between `from` and the next `to`.
fn between<'a>(text: &'a str, from: &str, to: &str) -> &'a str {
    let (_, rest) = text.split_once(from).unwrap_or_else(|| panic!("no {from}"));
    rest.split_once(to).unwrap_or_else(|| panic!("no {to}")).0
}

/// A drawing Word anchors, by what it reads to place it.
#[derive(Debug)]
struct Placed {
    /// Where its anchor stands in the document part.
    at: usize,
    /// What it is placed from down the page, and how far, in EMU.
    from: String,
    offset: i64,
    /// The distance kept above it.
    top: i64,
    xml: String,
}

/// Every drawing Word reads, in order, those of a picture fallback left out.
fn placed(document: &str) -> Vec<Placed> {
    let fallbacks: Vec<(usize, usize)> = document
        .match_indices("<mc:Fallback>")
        .map(|(at, _)| {
            let end = document[at..].find("</mc:Fallback>").unwrap();
            (at, at + end)
        })
        .collect();
    document
        .match_indices("<wp:anchor ")
        .filter(|(at, _)| !fallbacks.iter().any(|(from, to)| (from..to).contains(&at)))
        .map(|(at, _)| {
            let end = document[at..].find("</wp:anchor>").unwrap();
            let xml = document[at..at + end].to_owned();
            let vertical = between(&xml, "<wp:positionV ", "</wp:positionV>");
            Placed {
                at,
                from: between(vertical, "relativeFrom=\"", "\"").to_owned(),
                offset: between(vertical, "<wp:posOffset>", "<").parse().unwrap(),
                top: between(&xml, "distT=\"", "\"").parse().unwrap(),
                xml,
            }
        })
        .collect()
}

/// Rounded boxes follow one another in Word in the order they are written:
/// each is anchored at a paragraph of its own where it stands, placed from
/// that paragraph with the text above and below it, so that one that grows
/// moves the next down, whatever page Word sets it on.
#[test]
fn boxes_stand_in_the_flow() {
    let w = world(
        FIELD,
        "Above.\n\n#field[First box.]\n\n#field[Second box.]\n\nBetween.\n\n#field[Third box.]\n\nBelow.\n",
    );
    let (document, _) = document(&w);
    let boxes = placed(&document);
    assert_eq!(boxes.len(), 3, "{boxes:#?}");
    for (one, text) in boxes
        .iter()
        .zip(["First box.", "Second box.", "Third box."])
    {
        assert!(one.xml.contains(text), "{one:#?}");
        assert_eq!(one.from, "paragraph", "{one:#?}");
        assert!(one.xml.contains("<wp:wrapTopAndBottom/>"), "{one:#?}");
        assert!(one.xml.contains("<a:spAutoFit/>"), "{one:#?}");
        // A distance larger than the offset would have Word move the text
        // above the box below it.
        assert_eq!(one.top, one.offset, "{one:#?}");
    }
    // The 6pt between a paragraph that keeps 3pt after it and a box: 3pt
    // of the box's own. Between two boxes the first's 6pt are all.
    let offsets: Vec<i64> = boxes.iter().map(|b| b.offset).collect();
    assert_eq!(offsets, [3 * 12_700, 0, 3 * 12_700]);
    // In the order of the text around them.
    let at = |text: &str| document.find(text).unwrap();
    assert!(at("Above.") < boxes[0].at && boxes[1].at < at("Between."));
    assert!(at("Between.") < boxes[2].at && boxes[2].at < at("Below."));
}

/// A template's header, the tab in front of its box, is placed from the
/// box's paragraph too, as far below it as the box is and where layout sets
/// the tab in it.
#[test]
fn a_tab_moves_with_its_box() {
    let w = world(
        "render card { header: strong(field(label)); body: slot(); }\n\
         card { background: #e8eef7; border-radius: 6pt; padding: 8pt; space-before: 10pt; }\n\
         card > header { background: #1f5fa8; border-radius: 3pt; padding: 2pt 6pt; }\n",
        "Above.\n\n#card[Momentum is conserved.]\n\nBelow.\n",
    );
    let (document, messages) = document(&w);
    let boxes = placed(&document);
    assert_eq!(boxes.len(), 2, "{messages:?} {boxes:#?}");
    let (body, tab) = match boxes[0].xml.contains("Momentum") {
        true => (&boxes[0], &boxes[1]),
        false => (&boxes[1], &boxes[0]),
    };
    assert_eq!(
        (body.from.as_str(), tab.from.as_str()),
        ("paragraph", "paragraph")
    );
    // 10pt less the 3pt the paragraph above keeps; the tab at the padding.
    assert_eq!(body.offset, 7 * 12_700);
    assert_eq!(tab.offset, body.offset + 8 * 12_700);
    // The space before the box's text is in the room its tab takes above
    // it, not its first paragraph's too.
    let text = &body.xml[..body.xml.find("Momentum").unwrap()];
    let paragraph = &text[text.rfind("<w:p>").unwrap()..];
    assert!(paragraph.contains(r#"w:before="0""#), "{paragraph}");
}

/// A rounded block broken across pages is drawn behind its text on every
/// page it is on, one that holds only the middle of a paragraph too: each
/// later slice from the top of its page's body, anchored in the text that
/// stands on that page (#1727).
#[test]
fn a_long_block_is_drawn_on_every_page() {
    let sentence = "A step of the reasoning that runs on for several lines of the block. ";
    let w = world(FIELD, &format!("#field[\n  {}\n]\n", sentence.repeat(110)));
    let pages = folio::pages(&w, Target::Pdf, None).unwrap().unwrap();
    let lines: Vec<usize> = pages.pages.iter().map(|p| p.lines.len()).collect();
    assert!(lines.len() >= 3, "{lines:?}");
    let (document, messages) = document(&w);
    assert!(
        !messages.iter().any(|m| m.contains("backdrop")),
        "{messages:?}"
    );
    // Its padding is in rows of its own above and below its text's: Word
    // would repeat a cell's margins on every page.
    let heights: Vec<&str> = document
        .split("<w:trHeight w:val=\"")
        .skip(1)
        .map(|rest| &rest[..rest.find('"').unwrap()])
        .collect();
    assert_eq!(heights, ["160", "160"]);
    let slices = placed(&document);
    assert_eq!(slices.len(), lines.len(), "{slices:#?}");
    assert_eq!(slices[0].from, "paragraph");
    // How much of the text stands before each slice's anchor.
    let text = |xml: &str| -> usize {
        xml.split("<w:t")
            .skip(1)
            .filter(|t| t.starts_with('>') || t.starts_with(' '))
            .map(|t| t[t.find('>').unwrap() + 1..t.find("</w:t>").unwrap()].len())
            .sum()
    };
    let all = text(&document) as f64;
    let total = lines.iter().sum::<usize>() as f64;
    let mut before = lines[0] as f64;
    for (slice, &count) in slices.iter().zip(&lines).skip(1) {
        assert_eq!((slice.from.as_str(), slice.offset), ("margin", 0));
        let share = text(&document[..slice.at]) as f64 / all;
        assert!(
            share > before / total && share < (before + count as f64) / total,
            "{share} of the text for lines {before} to {} of {total}",
            before + count as f64
        );
        before += count as f64;
    }
}

/// The width of the text of a one-line box in Folio, against the room its
/// Word text box leaves it: more, as Word sets text at its own widths.
#[test]
fn a_box_as_wide_as_its_text_keeps_it_on_one_line() {
    let w = world(
        &format!("{FIELD}field {{ width: fit-content; }}\n"),
        "#field[Impulse is a vector]\n",
    );
    let pages = folio::pages(&w, Target::Pdf, None).unwrap().unwrap();
    fn runs(fragment: &folio::Fragment) -> f64 {
        fragment
            .items
            .iter()
            .map(|(_, item)| match item {
                folio::FragmentItem::Group(group) => runs(group),
                folio::FragmentItem::Text(run) => run.width().to_pt(),
                _ => 0.0,
            })
            .sum()
    }
    let text = runs(&pages.pages[0].fragment);
    let (document, _) = document(&w);
    let boxes = placed(&document);
    assert_eq!(boxes.len(), 1, "{boxes:#?}");
    let xml = &boxes[0].xml;
    let emu = |from: &str| between(xml, from, "\"").parse::<f64>().unwrap() / 12_700.0;
    let room = emu("<wp:extent cx=\"") - emu(" lIns=\"") - emu(" rIns=\"");
    assert!(room >= text * 1.05 + 2.0, "{room}pt for {text}pt of text");
    // Its text starts where Folio sets it.
    assert_eq!(emu(" lIns=\""), 8.0);
}

/// A box after a table stands as far below it as Folio sets it, the space
/// the table keeps after it included, and the first box in a block as far
/// from what is above that block (#1727).
#[test]
fn a_box_keeps_its_distance_from_what_is_above_it() {
    let style = format!(
        "{FIELD}field {{ space-before: 0pt; }}\n\
         grid {{ space-after: 12pt; }}\n\
         card {{ space-before: 20pt; }}\n"
    );
    let table = world(
        &style,
        "#grid(column-tracks: (1fr, 1fr))[\n  | One | Two |\n]\n\n#field[After it.]\n",
    );
    let (xml, _) = document(&table);
    assert_eq!(placed(&xml)[0].offset, 12 * 12_700);
    // The paragraph above keeps 3pt of the 20pt.
    let inner = world(
        &style,
        "Above.\n\n#card[\n  #field[First in a card.]\n\n  Its text.\n]\n",
    );
    let (xml, _) = document(&inner);
    assert_eq!(placed(&xml)[0].offset, 17 * 12_700);
    // After another box, which keeps 6pt after it, too.
    let second = world(
        &style,
        "#field[Above.]\n\n#card[\n  #field[First in a card.]\n\n  Its text.\n]\n",
    );
    let (xml, _) = document(&second);
    assert_eq!(placed(&xml)[1].offset, 14 * 12_700);
}

/// The break that clears a box below a `wrap` float stays in the text above
/// it, not in its box (#1727).
#[test]
fn a_box_clears_a_wrapped_float() {
    let tall = "A tall aside.\n\n  ".repeat(8);
    let w = world(
        "figure { placement: wrap; width: 40%; }\n\
         raw { border-radius: 4pt; background: #eeeeee; padding: 4pt; space-before: 6pt; space-after: 6pt; }\n",
        &format!(
            "#figure[\n  {tall}\n][A caption.] One line beside it.\n\n```\nBelow it.\n```\n\nLast.\n"
        ),
    );
    let (xml, messages) = document(&w);
    let field = placed(&xml)
        .into_iter()
        .find(|b| b.xml.contains("Below it."))
        .unwrap_or_else(|| panic!("no box: {messages:?}"));
    assert!(!field.xml.contains(r#"w:clear="all""#), "{}", field.xml);
    let above = &xml[..field.at];
    assert!(above.contains(r#"w:clear="all""#), "{above}");
    // Nor is the box above itself: the space it keeps after it is none of
    // what is above it.
    assert!(field.offset > 0, "{field:#?}");
}

/// A page that holds a table in the middle of a long block's text has its
/// background from the page's top, not from the table's row (#1727).
#[test]
fn a_slice_is_not_anchored_in_a_table_it_holds() {
    let sentence = "A step of the reasoning that runs on for several lines of the block. ";
    let w = world(
        FIELD,
        &format!(
            "#field[\n  {}\n\n  #grid(column-tracks: (1fr, 1fr))[\n    | One | Two |\n    | Three | Four |\n  ]\n\n  {}\n]\n",
            sentence.repeat(55),
            sentence.repeat(20)
        ),
    );
    let (xml, _) = document(&w);
    let slices = placed(&xml);
    assert_eq!(slices.len(), 3, "{slices:#?}");
    let table = xml.find("Three").unwrap();
    let nested = xml[..table].rfind("<w:tbl>").unwrap()..table;
    assert!(slices.iter().all(|s| !nested.contains(&s.at)), "in a cell");
}

/// A centred label takes the room it lacks from both sides alike, so that
/// it stays where Folio sets it, and a box without padding is widened for
/// its line (#1727).
#[test]
fn a_box_without_padding_is_widened_for_its_line() {
    let size = |align: &str| {
        let w = world(
            &format!(
                "field {{ background: #e8eef7; border-radius: 3pt; width: fit-content; \
                 padding: 0pt; align: {align}; }}\n"
            ),
            "#field[Impulse is a vector in the direction of the force]\n",
        );
        let (xml, _) = document(&w);
        let boxed = placed(&xml).remove(0).xml;
        let across = between(&boxed, "<wp:positionH ", "</wp:positionH>");
        let at: f64 = between(across, "<wp:posOffset>", "<").parse().unwrap();
        let wide: f64 = between(&boxed, "<wp:extent cx=\"", "\"").parse().unwrap();
        (at / 12_700.0, wide / 12_700.0)
    };
    let (start, wide) = size("start");
    assert_eq!(start, 0.0);
    // Centred in the 118mm body, as wide.
    let (at, centred) = size("center");
    let middle = at + centred / 2.0;
    assert!((centred - wide).abs() < 0.2, "{centred} {wide}");
    assert!((middle - 118.0 * 72.0 / 25.4 / 2.0).abs() < 0.2, "{middle}");
}

/// A page of a long decorated block that holds a rounded box in its middle
/// keeps its backdrop: Word shows no drawing anchored in a text box, so the
/// slice is anchored in the block's own text (#1727).
#[test]
fn a_slice_is_not_anchored_in_a_box_it_holds() {
    let sentence = "A step of the reasoning that runs on for several lines of the block. ";
    let style = format!(
        "{FIELD}card {{ padding: 6pt; breakable: true; }}\n\
         render card {{ backdrop: shape(circle((100%, 0%), 4pt), class: \"dot\"); }}\n\
         card > backdrop shape.dot {{ fill: #1f5fa8; }}\n\
         card {{ backdrop-break: clone; }}\n"
    );
    let w = world(
        &style,
        &format!(
            "#card[\n  {}\n\n  #field[Boxed.]\n\n  {}\n]\n",
            sentence.repeat(42),
            sentence.repeat(12)
        ),
    );
    let pages = folio::pages(&w, Target::Pdf, None).unwrap().unwrap();
    let (xml, messages) = document(&w);
    let slices = placed(&xml)
        .iter()
        .filter(|s| s.xml.contains("card backdrop"))
        .count();
    assert_eq!(slices, pages.pages.len(), "{messages:?}");
    assert!(slices > 1);
}

/// A rounded box in a column takes the width its line lacks from its own
/// column, not from the one beside it (#1727).
#[test]
fn a_box_in_a_column_is_widened_within_it() {
    // Where the box ends and how wide it is, in a set with `more`.
    let boxed = |more: &str, text: &str| {
        let w = world(
            &format!(
                "field {{ background: #e8eef7; border-radius: 3pt; width: fit-content; \
                 padding: 0pt; }}\n.two {{ columns: 2; column-gap: 6mm; {more} }}\n"
            ),
            &format!("#section(class: \"two\")[\n#field[{text}]\n]\n"),
        );
        let (xml, _) = document(&w);
        let boxed = placed(&xml).remove(0).xml;
        let across = between(&boxed, "<wp:positionH ", "</wp:positionH>");
        let at: f64 = between(across, "<wp:posOffset>", "<").parse().unwrap();
        let wide: f64 = between(&boxed, "<wp:extent cx=\"", "\"").parse().unwrap();
        ((at + wide) / 12_700.0, wide / 12_700.0)
    };
    // The first of two columns of 56mm in the 118mm body.
    let column = 56.0 * 72.0 / 25.4;
    let (end, _) = boxed("", "Impulse is a change of momentum");
    assert!(end <= column + 0.1, "{end}pt in a column of {column}pt");
    assert!(end > column - 3.0, "the text nearly fills it: {end}pt");
    // In a set with padding, whose columns Word sets elsewhere, as well.
    let (_, plain) = boxed("", "Impulse");
    let (_, padded) = boxed("padding: 8pt;", "Impulse");
    assert!((plain - padded).abs() < 0.2, "{plain}pt and {padded}pt");
}
