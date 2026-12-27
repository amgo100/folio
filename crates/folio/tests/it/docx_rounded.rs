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
    world.set_office_mode(folio::OfficeMode::MatchPdf);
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

/// Squares behind a field, which Word draws from Folio's layout: a cell's
/// shading would cover them.
const SQUARES: &str = "field { background-grid: 5mm 0.3pt #c4c4c4; }\n";

/// A rounded block broken across pages whose background Word cannot draw is
/// drawn behind its text on every page it is on, one that holds only the middle of a paragraph too: each
/// later slice from the top of its page's body, anchored in the text that
/// stands on that page (#1727).
#[test]
fn a_long_block_is_drawn_on_every_page() {
    let sentence = "A step of the reasoning that runs on for several lines of the block. ";
    let w = world(
        &format!("{FIELD}{SQUARES}"),
        &format!("#field[\n  {}\n]\n", sentence.repeat(110)),
    );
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
    // Half of what a line has beyond its text goes from the one to the
    // other (D-1780-1).
    assert_eq!(heights, ["95", "225"]);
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

/// Word sets the first line of a page four fifths down an exact line, and
/// Folio at the page's top without its half leading: what is drawn behind a
/// block that goes on there is as much higher (#2052).
#[test]
fn a_slice_reaches_down_to_exact_lines() {
    let sentence = "A step of the reasoning that runs on for several lines of the block. ";
    let field = "field { breakable: true; line-height: 2; }\n";
    let w = world(
        &format!("{field}{SQUARES}"),
        &format!("#field[\n  {}\n]\n", sentence.repeat(35)),
    );
    // As far below Word's last baseline as the font reaches, as in Folio.
    let below = below_the_text(&w, 0.0);
    assert!((below - 3.36).abs() < 0.1, "{below}");
    // A block that starts the page holds that half inside its padding, in
    // Folio too, and the half below its last line (D-1166-1): 20pt less the
    // 10.36pt and 3.35pt that the font reaches above and below its baseline.
    let w = world(
        &format!(
            "{field}{SQUARES}paragraph {{ space-before: 0pt; space-after: 0pt; }}\n\
             card {{ padding: 4pt; }}\n.next {{ break-before: page; }}\n"
        ),
        &format!("#field[\n  #card[First.]\n\n  #card(class: \"next\")[{sentence}{sentence}]\n]\n"),
    );
    let below = below_the_text(&w, 4.0);
    assert!((below - 3.36 - 3.15 - 4.0).abs() < 0.1, "{below}");
}

/// How far what is drawn behind a block on the second page reaches below
/// Word's last baseline there, with exact lines of 20pt that start `inset`
/// below the page's top.
fn below_the_text(w: &World, inset: f64) -> f64 {
    let pages = folio::pages(w, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(pages.pages.len(), 2);
    let page = &pages.pages[1];
    /// How far down the page's body the baselines of `fragment` stand.
    fn baselines(fragment: &folio::Fragment, y: f64, out: &mut Vec<f64>) {
        for (at, item) in &fragment.items {
            match item {
                folio::FragmentItem::Group(group) => baselines(group, y + at.y.to_pt(), out),
                folio::FragmentItem::Text(_) => out.push(y + at.y.to_pt()),
                _ => {}
            }
        }
    }
    let mut lines = Vec::new();
    baselines(
        &page.fragment,
        -page.master.body.origin.y.to_pt(),
        &mut lines,
    );
    let (first, last) = (lines[0], lines[lines.len() - 1]);
    let (document, _) = document(w);
    let slices = placed(&document);
    assert_eq!(slices.len(), 2, "{slices:#?}");
    let height = between(&slices[1].xml, "<wp:extent ", "/>");
    let height = between(height, "cy=\"", "\"").parse::<f64>().unwrap() / 12_700.0;
    height - (last - first + inset + 0.8 * 20.0)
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
        &format!("{FIELD}{SQUARES}"),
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

/// The rows of the last table of a document part, each its XML.
fn rows(document: &str) -> Vec<&str> {
    let table = &document[document.rfind("<w:tbl>").expect("a table")..];
    table
        .split("<w:tr>")
        .skip(1)
        .map(|row| &row[..row.find("</w:tr>").unwrap()])
        .collect()
}

/// A field long enough for three pages.
fn long(call: &str) -> String {
    let sentence = "A step of the reasoning that runs on for several lines of the block. ";
    format!("{call}[\n  {}\n]\n", sentence.repeat(110))
}

/// Word draws the background and the side borders of a rounded block broken
/// across pages, in the row of its text, which it breaks where it breaks the
/// text; its rounded top and bottom are a shape each behind a low row, whose
/// lines meet the row's borders (#1755). The bottom is anchored in a lowest
/// row that goes on with the text's, so that it is on the page of the text's
/// end where the room kept for it is not.
#[test]
fn word_draws_the_background_of_a_long_block() {
    let w = world(
        &format!("{FIELD}field {{ border: 2pt solid #1f5fa8; }}\n"),
        &long("#field"),
    );
    let (document, _) = document(&w);
    let rows = rows(&document);
    assert_eq!(rows.len(), 4);
    let shading = "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"E8EEF7\"/>";
    assert!(rows[1].contains(shading) && !rows[1].contains("<w:drawing>"));
    let borders = between(rows[1], "<w:tcBorders>", "</w:tcBorders>");
    assert!(borders.contains("<w:left ") && borders.contains("<w:right "));
    assert!(!borders.contains("<w:top ") && !borders.contains("<w:bottom "));
    // A row that may break, its cell with no margin Word would repeat on
    // each page.
    assert!(!rows[1].contains("cantSplit"));
    let margins = between(rows[1], "<w:tcMar>", "</w:tcMar>");
    assert!(margins.contains("<w:top w:w=\"0\"") && margins.contains("<w:bottom w:w=\"0\""));
    // Its border and padding: 10pt above and below, there with the 1pt of
    // the row its bottom is anchored in.
    for (row, tall) in [(rows[0], 200), (rows[3], 180)] {
        let height = format!("<w:trHeight w:val=\"{tall}\"");
        assert!(row.contains(&height) && !row.contains("<w:shd"), "{row}");
    }
    assert!(rows[2].contains(shading) && rows[2].contains(borders));
    assert!(rows[2].contains("w:line=\"20\" w:lineRule=\"exact\""));
    assert!(rows[2].contains("<wp:anchor ") && !rows[3].contains("<wp:anchor "));
    assert!(rows[0].contains("<w:keepNext/>"));
    // One shape each, none of them placed from a page.
    let caps = placed(&document);
    assert_eq!(caps.len(), 2, "{caps:#?}");
    assert!(caps.iter().all(|c| c.from == "paragraph"), "{caps:#?}");
    // The table stands half a border inside the shapes on each side, as Word
    // centres a border on its cell's edge.
    let twips = |xml: &str, from: &str| between(xml, from, "\"").parse::<i64>().unwrap() * 635;
    let indent = twips(&document, "<w:tblInd w:w=\"");
    let wide = twips(&document, "<w:tblW w:w=\"");
    let text = twips(margins, "<w:left w:w=\"");
    for cap in &caps {
        let across = between(&cap.xml, "<wp:positionH ", "</wp:positionH>");
        let at: i64 = between(across, "<wp:posOffset>", "<").parse().unwrap();
        let width: i64 = between(&cap.xml, "<wp:extent cx=\"", "\"").parse().unwrap();
        let left = indent + text + at;
        assert_eq!(indent - left, 12_700);
        let right = left + width - (indent + wide);
        assert!((right - 12_700).abs() <= 635, "{right}");
    }
}

/// So does one that holds a heading and a footnote, or whose border is on
/// one side; the export report says nothing of Folio's pages. The heading,
/// kept with the text after it, is a row of its own: Word would keep the
/// whole row of a text that starts with it on the page of the row below.
#[test]
fn a_long_block_with_a_heading_follows_words_pages() {
    let w = world(
        &format!("{FIELD}field {{ border-left: 3pt solid #1f5fa8; }}\n"),
        &long("#field").replacen("[\n", "[\n  == Inside\n\n  Noted.#footnote[A note.]\n\n", 1),
    );
    let (xml, _) = document(&w);
    let rows = rows(&xml);
    assert_eq!(rows.len(), 5);
    for row in &rows[1..4] {
        let borders = between(row, "<w:tcBorders>", "</w:tcBorders>");
        assert!(borders.contains("<w:left ") && !borders.contains("<w:right "));
        assert!(row.contains("<w:shd "));
    }
    assert!(rows[1].contains("Inside") && rows[1].contains("Heading"));
    assert!(rows[2].contains("<w:footnoteReference") && !rows[2].contains("<w:keepNext/>"));
    assert!(rows[2].contains("<w:spacing w:before=\"0\""));
    let report = folio::export_report(
        &w,
        [folio::BuildKey {
            variant: None,
            version: None,
            target: Target::Docx,
        }],
    )
    .unwrap();
    assert!(!format!("{report:?}").contains("FromPages"), "{report:?}");
}

/// A template's header is a row Word grows: a cell with the header's
/// background between two with the block's, no height set, its corners in the
/// shapes above and below it; Enter in it gives another of its lines.
#[test]
fn a_long_block_s_header_grows_with_its_text() {
    let w = world(
        "render card { header: strong(field(label)); body: slot(); }\n\
         card { background: #e8eef7; border-radius: 6pt; padding: 8pt; breakable: true; }\n\
         card > header { background: #1f5fa8; border-radius: 3pt; padding: 2pt 6pt; }\n",
        &long("#card()"),
    );
    let (document, messages) = document(&w);
    let rows = rows(&document);
    assert_eq!(rows.len(), 6, "{messages:?}");
    assert!(rows[0].contains("1F5FA8") && rows[0].contains("E8EEF7"));
    assert!(rows[1].contains("Key idea") && !rows[1].contains("<w:trHeight "));
    let fills: Vec<&str> = rows[1]
        .split("w:fill=\"")
        .skip(1)
        .map(|rest| &rest[..6])
        .collect();
    assert_eq!(fills, ["E8EEF7", "1F5FA8", "E8EEF7"]);
    // As wide as the padding beside it.
    assert!(rows[1].contains("<w:tcW w:w=\"160\""), "{}", rows[1]);
    // Enter at its end goes on in its bold.
    let header = &rows[1][..rows[1].find("Key idea").unwrap()];
    let bold = "<w:rPr><w:b/><w:bCs/></w:rPr>";
    assert!(header.contains(&format!("{bold}</w:pPr>")), "{header}");
    assert!(rows[2].contains("1F5FA8") && rows[2].contains("<w:keepNext/>"));
    assert!(rows[2].contains("<w:gridSpan w:val=\"3\"/>"));
    assert!(rows[3].contains("<w:shd"));
    assert_eq!(placed(&document).len(), 3);
}

/// The edges of the header of a long block, styled so, and its row's.
fn header_of(card: &str, header: &str) -> (Vec<String>, String) {
    let w = world(
        &format!(
            "render card {{ header: strong(field(label)); body: slot(); }}\n\
             card {{ background: #e8eef7; padding: 8pt; breakable: true; {card} }}\n\
             card > header {{ background: #1f5fa8; padding: 2pt 6pt; {header} }}\n"
        ),
        &long("#card()"),
    );
    let (xml, _) = document(&w);
    let rows = rows(&xml);
    let edges = placed(&xml).into_iter().map(|p| p.xml).collect();
    let row = rows.iter().find(|row| row.contains("Key idea")).unwrap();
    (edges, (*row).to_owned())
}

/// A header with corners deeper than its padding is taller by as much at
/// both ends, so that its text stays in the middle.
#[test]
fn a_header_s_deep_corners_keep_its_text_in_the_middle() {
    let (edges, row) = header_of("border-radius: 6pt;", "border-radius: 5pt 5pt 0pt 0pt;");
    assert_eq!(edges.len(), 3);
    let cell = row
        .split("<w:tc>")
        .find(|c| c.contains("Key idea"))
        .unwrap();
    // 5pt of corner above the text, 2pt of padding and 3pt more below it,
    // of which half of what the line has beyond its text moves up
    // (D-1780-1).
    let margins = between(cell, "<w:tcMar>", "</w:tcMar>");
    assert!(margins.contains("<w:top w:w=\"65\""), "{margins}");
    assert!(margins.contains("<w:bottom w:w=\"35\""), "{margins}");
}

/// A header as wide as its text takes the room Word needs for its line from
/// what is beside it.
#[test]
fn a_header_as_wide_as_its_text_keeps_its_line() {
    let width = |header: &str| {
        let (_, row) = header_of("border-radius: 6pt;", header);
        let cell = row
            .split("<w:tc>")
            .find(|c| c.contains("Key idea"))
            .unwrap();
        let width = between(cell, "<w:tcW w:w=\"", "\"");
        width.parse::<u32>().unwrap()
    };
    let fitted = width("width: fit-content;");
    // Bold 10pt text of 8 letters: 38pt or so, 12pt of padding, and room.
    assert!((1040..1200).contains(&fitted), "{fitted}");
    assert!(width("") > 6000);
}

/// A text all kept with the next, or that starts with many such paragraphs,
/// is one row Word breaks, its first paragraph not kept.
#[test]
fn a_long_text_kept_with_the_next_still_breaks() {
    let w = world(
        &format!("{FIELD}field > paragraph {{ keep-with-next: true; }}\n"),
        &format!("#field[\n{}]\n", "  One line of it.\n\n".repeat(60)),
    );
    let (xml, _) = document(&w);
    let rows = rows(&xml);
    assert_eq!(rows.len(), 4);
    assert!(!rows[1].contains("cantSplit"));
    let first = between(rows[1], "<w:p>", "</w:p>");
    assert!(first.contains("<w:keepNext w:val=\"0\"/>"), "{first}");
}

/// Where a header's side border stands on the block's, one edge of a cell
/// would be both: the block keeps the shapes drawn from Folio's layout.
#[test]
fn a_header_s_border_on_the_block_s_keeps_its_shapes() {
    let rounded = |border: &str, header: &str| {
        let w = world(
            &format!(
                "render card {{ header: strong(field(label)); body: slot(); }}\n\
                 card {{ background: #e8eef7; {border} border-radius: 6pt; \
                 breakable: true; }}\n\
                 card > header {{ background: #1f5fa8; padding: 2pt 6pt; {header} }}\n"
            ),
            &long("#card()"),
        );
        let (xml, _) = document(&w);
        xml.contains("name=\"card edge\"")
    };
    let (block, header) = ("border: 1pt solid #1f5fa8;", "border: 1pt solid #a03020;");
    assert!(rounded(block, "") && rounded("", header));
    assert!(!rounded(block, header));
}

/// The cell after a header with a border names that border too: Word leaves
/// a white line beside the block's own border otherwise.
#[test]
fn the_cell_after_a_bordered_header_names_its_border() {
    let (_, row) = header_of(
        "border: 1pt solid #1f5fa8; border-radius: 6pt;",
        "border: 2pt solid #a03020;",
    );
    let cells: Vec<&str> = row.split("<w:tc>").skip(1).collect();
    assert_eq!(cells.len(), 3);
    let line = |cell: &str, side: &str| {
        let borders = between(cell, "<w:tcBorders>", "</w:tcBorders>");
        between(borders, &format!("<w:{side} "), "/>").to_owned()
    };
    assert_eq!(line(cells[2], "left"), line(cells[1], "right"));
    assert!(line(cells[2], "right").contains("1F5FA8"));
}

/// A corner deeper than the padding makes its low row as tall as it, as the
/// row of the text is square; one much deeper, and a translucent background,
/// which a cell cannot have, are drawn from Folio's layout as before.
#[test]
fn a_corner_word_cannot_draw_in_a_row() {
    let slices = |style: &str| {
        let w = world(&format!("{FIELD}{style}"), &long("#field"));
        let (xml, _) = document(&w);
        let heights: Vec<String> = xml
            .split("<w:trHeight w:val=\"")
            .skip(1)
            .map(|rest| rest[..rest.find('"').unwrap()].to_owned())
            .collect();
        (xml.contains("<w:shd"), heights)
    };
    let heights = |of: [&str; 2]| of.map(str::to_owned).to_vec();
    let grown = slices("field { border-radius: 14pt 14pt 4pt 4pt; }\n");
    assert_eq!(grown, (true, heights(["280", "140"])));
    let deep = slices("field { border-radius: 40pt; }\n");
    assert_eq!(deep, (false, heights(["95", "225"])));
    let clear = slices("field { background: #1f5fa840; }\n");
    assert_eq!(clear, (false, heights(["95", "225"])));
}

/// Blocks whose box Word's cells cannot take over keep the shapes drawn from
/// Folio's layout: one whose template's header is written among its
/// paragraphs, one that opens a column set, one whose own ruled lines or
/// `min-height`, not its text, make it long, and one its pages set at
/// different widths.
#[test]
fn a_long_block_no_table_holds_keeps_its_shapes() {
    let list = "list { background: #e8eef7; border-radius: 6pt; padding: 8pt; breakable: true; }\n\
                 render list { header: strong(\"Steps\"); body: slot(); }\n";
    let one = "#field[One line of text.]\n".to_owned();
    for (style, text) in [
        (list.to_owned(), "- One step.\n".repeat(90)),
        (format!("{FIELD}field {{ columns: 2; }}\n"), long("#field")),
        (
            format!(
                "{FIELD}field {{ rule-lines: 60; rule-spacing: 8mm; rule-breakable: true; }}\n"
            ),
            one,
        ),
        (
            format!("{FIELD}field {{ min-height: 170mm; }}\n"),
            format!(
                "{}#field[\n{}]\n",
                "Above it.\n\n".repeat(14),
                "  Inside it.\n\n".repeat(16)
            ),
        ),
        (
            format!("{FIELD}field {{ min-height: 170mm; padding: 20pt; }}\n"),
            format!(
                "{}#field[\n{}]\n",
                "Above it.\n\n".repeat(14),
                "  Inside it.\n\n".repeat(16)
            ),
        ),
        (
            format!("{FIELD}page:first {{ margin-inner: 35mm; margin-outer: 35mm; }}\n"),
            long("#field"),
        ),
    ] {
        let mut w = world(&style, &text);
        if style.contains("columns") {
            w = world(&style, &text);
        }
        let pages = folio::pages(&w, Target::Pdf, None).unwrap().unwrap();
        assert!(pages.pages.len() > 1, "{style}");
        let (xml, messages) = document(&w);
        assert!(!xml.contains("<w:shd"), "{style}{messages:?}");
        assert!(xml.contains("backdrop\""), "{style}{messages:?}");
    }
}

/// A block in from its column's side stands there in Word too.
#[test]
fn a_long_block_in_a_column_keeps_its_place() {
    let style = format!(
        "{FIELD}card {{ columns: 2; column-gap: 10pt; }}\nlist {{ padding-start: 12pt; }}\n"
    );
    let text = format!(
        "#card[\n  - Item\n\n    {}\n]\n",
        long("#field").replace('\n', "\n    ")
    );
    let w = world(&style, &text);
    let (xml, messages) = document(&w);
    assert!(xml.contains("<w:shd"), "{messages:?}");
    let number = |from: &str| between(&xml, from, "\"").parse::<f64>().unwrap() / 20.0;
    let (indent, wide) = (number("<w:tblInd w:w=\""), number("<w:tblW w:w=\""));
    assert!(indent >= 12.0, "{indent}");
    let column = (118.0 * 72.0 / 25.4 - 10.0) / 2.0;
    assert!(
        (indent + wide - column).abs() < 0.2,
        "{indent} {wide} {column}"
    );
}

/// The space between a header and its body is the row's between them alone.
#[test]
fn a_long_block_sets_the_space_below_its_header_once() {
    let w = world(
        "render card { header: strong(field(label)); body: slot(); }\n\
         card { background: #e8eef7; border-radius: 6pt; padding: 8pt; breakable: true; }\n\
         card > paragraph { space-before: 12pt; }\n",
        &long("#card()"),
    );
    let (xml, _) = document(&w);
    let rows = rows(&xml);
    assert_eq!(rows.len(), 6);
    assert!(rows[2].contains("<w:trHeight w:val=\"240\""), "{}", rows[2]);
    assert!(rows[1].contains("w:after=\"0\""), "{}", rows[1]);
    assert!(
        rows[3].contains("<w:spacing w:before=\"0\""),
        "{}",
        &rows[3][..900]
    );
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
