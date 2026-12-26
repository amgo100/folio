//! Alignment points in Word (SPEC §7.1, §11.2, #965, D-965-4): pictures
//! lowered in their line by the position of their run, pictures centred by
//! their own centre with an indent on one side, and margin notes set off
//! from their line where their paragraph began on an earlier page.

use std::io::{Cursor, Read};

use folio::{Name, ReportItem, Target, World};

/// Source Serif 4 at 11pt: its capitals are 0.67em tall, its "x" 0.475em.
const CAPITALS: f64 = 11.0 * 0.67;
const X_HEIGHT: f64 = 11.0 * 0.475;

fn world(styles: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"main.fsty\"]\n\n\
                    [variants.notes]\ntargets = [\"docx\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "main.fsty",
            &format!(
                "doc {{ font: \"Source Serif 4\"; font-size: 11pt; }}\n\
                 page {{ margin-outer: 55mm; margin-column: outer, width 40mm, gap 6mm; }}\n\
                 {styles}"
            ),
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    // 60 by 40 CSS pixels, 45 by 30pt.
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"60\" height=\"40\">\
               <rect width=\"60\" height=\"40\"/></svg>";
    world.set_file("a.svg", svg.as_bytes()).unwrap();
    world
}

/// `word/document.xml` of the build.
fn document(world: &World) -> String {
    let variant = Name::new("notes").unwrap();
    let compiled = folio::compile(world, Target::Docx, Some(&variant)).unwrap();
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut file = archive.by_name("word/document.xml").unwrap();
    let mut xml = String::new();
    file.read_to_string(&mut xml).unwrap();
    xml
}

/// The value after each `start` in `xml`, up to the next `"` or `<`.
fn values(xml: &str, start: &str) -> Vec<f64> {
    xml.split(start)
        .skip(1)
        .map(|rest| {
            rest[..rest.find(['"', '<']).unwrap()]
                .parse()
                .unwrap_or_else(|_| panic!("a number after {start}"))
        })
        .collect()
}

/// The positions of the runs, in points.
fn positions(xml: &str) -> Vec<f64> {
    let half = values(xml, "<w:position w:val=\"");
    half.into_iter().map(|v| v / 2.0).collect()
}

/// The properties and elements the export report says Word leaves out.
fn unsupported(world: &World) -> Vec<(String, String)> {
    let key = folio::BuildKey {
        variant: Some(Name::new("notes").unwrap()),
        version: None,
        target: Target::Docx,
    };
    let reports = folio::export_report(world, [key]).unwrap();
    (reports[0].items.iter())
        .filter_map(|item| match &item.item {
            ReportItem::Unsupported {
                property, element, ..
            } => Some((property.to_string(), element.to_string())),
            _ => None,
        })
        .collect()
}

fn close(a: f64, b: f64, within: f64) {
    assert!((a - b).abs() <= within, "{a} is not {b}");
}

#[test]
fn a_picture_in_a_line_is_lowered_or_raised_by_its_run() {
    let at = |value: &str, fields: &str| {
        let world = world(
            &format!("image {{ align-point: {value}; }}\n"),
            &format!("Words #image(\"a.svg\", alt: \"A box.\"{fields}) beside.\n"),
        );
        assert_eq!(unsupported(&world), []);
        positions(&document(&world))
    };
    // On the line, as Word sets it: nothing to write.
    assert_eq!(at("auto", ""), [0.0; 0]);
    assert_eq!(at("bottom", ", baseline: 50%"), [0.0; 0]);
    let one = |value: &str, fields: &str| {
        let found = at(value, fields);
        assert_eq!(found.len(), 1, "{found:?}");
        found[0]
    };
    close(one("auto", ", baseline: 80%"), -6.0, 0.25);
    // Its baseline below its foot: raised.
    close(one("auto", ", baseline: 120%"), 6.0, 0.25);
    close(one("top", ""), CAPITALS - 30.0, 0.25);
    close(one("center", ""), X_HEIGHT / 2.0 - 15.0, 0.25);
}

#[test]
fn a_drawing_s_shapes_and_its_picture_are_lowered() {
    for native in ["", "draw { export-as: native; }\n"] {
        let document = document(&world(
            native,
            "+ #draw(unit: 10pt, alt: \"A box.\", baseline: 1)[\
             #shape(rect((0, 0), (4, 3)))]\n",
        ));
        assert_eq!(document.contains("<wpg:wgp>"), !native.is_empty());
        let found = positions(&document);
        // The shapes and their fallback stand alike.
        assert!(!found.is_empty(), "{document}");
        for position in found {
            close(position, -10.0, 1.0);
        }
    }
}

/// Word lowers a picture by its own height at most.
#[test]
fn a_picture_lowered_further_than_its_height_is_reported() {
    let world = world(
        "",
        "Words #image(\"a.svg\", alt: \"A box.\", baseline: -50%) beside.\n",
    );
    assert_eq!(positions(&document(&world)), [-30.0]);
    assert_eq!(
        unsupported(&world),
        [("align-point".to_owned(), "image".to_owned())]
    );
}

#[test]
fn a_picture_centred_by_its_own_centre_is_indented_on_one_side() {
    let indent = |text: &str| {
        let document = document(&world(
            "doc { align: center; }\nmarginfigure { align: center; }\n",
            text,
        ));
        [
            values(&document, "<w:ind w:left=\""),
            values(&document, "<w:ind w:right=\""),
        ]
    };
    let image =
        |center: &str| format!("Before.\n\n#image(\"a.svg\", alt: \"A box.\"{center})\n\nAfter.\n");
    assert_eq!(indent(&image("")), [const { Vec::<f64>::new() }; 2]);
    // 13.5pt from its middle: an indent of 27pt, on either side.
    assert_eq!(
        indent(&image(", center: (20%, 50%)")),
        [vec![540.0], Vec::new()]
    );
    assert_eq!(
        indent(&image(", center: (80%, 50%)")),
        [Vec::new(), vec![540.0]]
    );
    // In a margin note too.
    assert_eq!(
        indent(
            "Words#marginfigure[#image(\"a.svg\", alt: \"A box.\", center: (20%, 50%))] here.\n"
        ),
        [vec![540.0], Vec::new()]
    );
}

/// In a block with padding, the indent adds to the block's own on that
/// side, which the paragraph's style holds, and leaves the other alone
/// (#1928).
#[test]
fn a_picture_centred_by_its_own_centre_keeps_its_block_s_padding() {
    let indents = |rules: &str, block: &str, center: &str| {
        let xml = document(&world(
            &format!(
                "doc {{ align: center; }}\n\
                 .padded {{ padding-start: 30pt; padding-end: 12pt; }}\n{rules}"
            ),
            &format!(
                "#element inset() {{ kind: block\n body: blocks }}\n\n\
                 {block}[#image(\"a.svg\", alt: \"A box.\", center: ({center}, 50%))]\n"
            ),
        ));
        let at = xml.find("<w:drawing>").unwrap();
        let paragraph = &xml[xml[..at].rfind("<w:p>").unwrap()..at];
        (
            values(paragraph, "w:left=\""),
            values(paragraph, "w:right=\""),
        )
    };
    // The padding, 600 and 240, and twice the 13.5pt from its middle.
    let named = "inset { padding-start: 30pt; padding-end: 12pt; export-name: \"Inset\"; }\n";
    for (rules, block) in [("", "#section(class: \"padded\")"), (named, "#inset")] {
        assert_eq!(indents(rules, block, "20%"), (vec![1140.0], vec![]));
        assert_eq!(indents(rules, block, "80%"), (vec![], vec![780.0]));
    }
}

/// With words in its line, a picture is centred with them, and nothing is
/// indented.
#[test]
fn a_picture_with_words_beside_it_is_not_indented() {
    let document = document(&world(
        "doc { align: center; }\n",
        "Words #image(\"a.svg\", alt: \"A box.\", center: (20%, 50%)) beside.\n",
    ));
    assert!(!document.contains("<w:ind "), "{document}");
}

/// In a frame, which its indent would move with it, a picture stands in the
/// middle by its box, as the report says.
#[test]
fn a_centred_picture_in_a_frame_is_reported() {
    let world = world(
        "outer { align: center; border: 1pt solid; padding: 4pt; }\n",
        "#element outer() { kind: block\n body: blocks }\n\n#outer[#image(\"a.svg\", alt: \"A box.\", center: (20%, 50%))]\n",
    );
    let left = values(&document(&world), "<w:ind w:left=\"");
    assert!(left.iter().all(|v| *v < 540.0), "{left:?}");
    assert_eq!(
        unsupported(&world),
        [("center".to_owned(), "image".to_owned())]
    );
}

/// An image that is a share of its line has the cell's width to go by.
#[test]
fn a_picture_in_a_cell_is_lowered_by_its_height_there() {
    let grid = |tracks: &str| {
        let found = positions(&document(&world(
            "image { width: 20%; }\n",
            &format!(
                "#grid(column-tracks: {tracks})[#cell[Words #image(\"a.svg\", alt: \"A box.\", \
                 baseline: 50%) beside] #cell[b]]\n"
            ),
        )));
        assert_eq!(found.len(), 1, "{found:?}");
        found[0]
    };
    let (whole, half) = (grid("(80%, 1fr)"), grid("(40%, 1fr)"));
    close(half, whole / 2.0, 0.6);
}

/// Marks hung in the margin need the paragraph's own indents and tab.
#[test]
fn a_centred_picture_beside_hung_marks_is_reported() {
    let world = world(
        "paragraph { align: center; trailer: align-end(\"(2)\"); trailer-position: margin; }\n",
        "#image(\"a.svg\", alt: \"A box.\", center: (20%, 50%))\n",
    );
    document(&world);
    assert!(
        unsupported(&world).contains(&("center".to_owned(), "image".to_owned())),
        "{:?}",
        unsupported(&world)
    );
}

/// A box whose paragraph began on an earlier page is set off from its line,
/// level by its own point.
#[test]
fn a_margin_box_on_a_later_page_stands_by_its_point() {
    let filler = "Text that fills the page, line after line. ".repeat(110);
    let place = |point: &str, style: &str| {
        let document = document(&world(
            &format!("marginfigure {{ align-point: {point}; }}\n{style}"),
            &format!(
                "{filler}The line#marginfigure[#image(\"a.svg\", alt: \"A box.\")] of the \
                 figure. {filler}\n"
            ),
        ));
        let anchor = &document[document.find("<wp:anchor ").unwrap()..];
        let vertical = &anchor[anchor.find("<wp:positionV ").unwrap()..];
        assert!(
            vertical.starts_with("<wp:positionV relativeFrom=\"line\">"),
            "{}",
            &vertical[..60]
        );
        let extent = &anchor[anchor.find("<wp:extent ").unwrap()..];
        (
            values(vertical, "<wp:posOffset>")[0] / 12_700.0,
            values(extent, " cy=\"")[0] / 12_700.0,
        )
    };
    let (top, height) = place("top", "paragraph { leading: 0pt; }\n");
    let (bottom, _) = place("bottom", "paragraph { leading: 0pt; }\n");
    close(top - bottom, height - CAPITALS, 0.05);
    // Its top is as far down the line as the top of the capitals.
    assert!((0.0..10.0).contains(&top), "{top}");
    // Below half the leading, as Folio's lines start with it, and by as much
    // again as Word sets the line's text lower and the picture higher (#1819).
    let (loose, _) = place("top", "paragraph { leading: 6pt; }\n");
    close(loose - top, 9.0, 0.05);
    // On a baseline grid, whose lines are not as far apart as the text's,
    // level with the line.
    let (gridded, _) = place("top", "page { baseline-grid: 16pt; }\n");
    close(gridded, 0.0, 0.0);
}

/// An image that `contain` makes smaller than its box is as far down as in
/// the box, which Word does not keep.
#[test]
fn a_fitted_picture_is_lowered_by_its_box() {
    // 45pt wide and 60pt tall, the image 30pt tall in its middle.
    let world = world(
        "image { width: 45pt; height: 60pt; object-fit: contain; align-point: center; }\n",
        "Words #image(\"a.svg\", alt: \"A box.\") beside.\n",
    );
    let found = positions(&document(&world));
    assert_eq!(found.len(), 1, "{found:?}");
    close(found[0], X_HEIGHT / 2.0 - 15.0, 0.25);
}

/// Where Folio's line holds a lowered picture alone, Word's may hold words
/// too.
#[test]
fn a_picture_alone_on_one_of_its_lines_is_lowered() {
    let document = document(&world(
        "",
        "Words before. \\ #image(\"a.svg\", alt: \"A box.\", baseline: 80%) \\ Words after.\n",
    ));
    assert_eq!(positions(&document), [-6.0]);
}

/// Over ruled lines, Word cuts a picture off at a line of exact height.
#[test]
fn a_lowered_picture_over_ruled_lines_is_not_cut_off() {
    let line = |fields: &str| {
        let document = document(&world(
            "answer { min-height: 60pt; rule-lines: 3; rule-spacing: 20pt; display: overlay; }\n",
            &format!(
                "#element answer() {{ kind: block\n body: blocks }}\n\n\
                 #answer[Words #image(\"a.svg\", alt: \"A box.\"{fields}) beside.]\n"
            ),
        ));
        let at = document.find("<w:drawing>").unwrap();
        let start = document[..at].rfind("<w:p>").unwrap();
        document[start..at].contains("w:lineRule=\"exact\"")
    };
    assert_eq!(line(", baseline: 80%"), line(""));
    assert!(!line(", baseline: 80%"));
}

/// An image or a drawing as wide as a share of its line stands by its points as large as
/// Word sets it, in a column or on a master with a wider body too.
#[test]
fn a_picture_sized_by_its_line_is_lowered_by_its_own_size() {
    lowered_by_half("Words #image(\"a.svg\", width: 50%, baseline: 50%, alt: \"a\") beside.");
    // After its item's number.
    lowered_by_half(
        "+ #draw(unit: 10pt, width: 50%, alt: \"a\", baseline: 1.5)[\
         #shape(rect((0, 0), (4, 3)))]",
    );
}

/// Checks that the picture in `line`, whose baseline is half-way up, is
/// lowered by half its height on each page.
fn lowered_by_half(line: &str) {
    let styles = "page { page-size: A5; }\n\
                  page.wide { page-size: A4; }\n\
                  .turned { break-before: page(wide); }";
    let text = format!(
        "{line}\n\n#section(class: \"set\")[{line}]\n\n#section(class: \"turned\")[{line}]\n"
    );
    let mut world = world(
        &format!("{styles}\n.set {{ columns: 2; column-gap: 20pt; }}"),
        &text,
    );
    let manifest = world.manifest_text().to_owned() + "\n[components]\nmulticol = {}\n";
    world.set_manifest(&manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    let xml = document(&world);
    let heights: Vec<f64> = (xml.split("<wp:extent ").skip(1))
        .map(|at| values(at, "cy=\"")[0] / 12_700.0)
        .collect();
    let lowered = positions(&xml);
    assert_eq!(
        (heights.len(), lowered.len()),
        (3, 3),
        "{heights:?} {lowered:?}"
    );
    assert!(
        heights[1] < 0.6 * heights[0] && heights[2] > 1.2 * heights[0],
        "{heights:?}"
    );
    for (height, lowered) in heights.iter().zip(&lowered) {
        assert!(
            (lowered + height / 2.0).abs() <= 0.5,
            "{heights:?} {lowered:?}"
        );
    }
}

/// A centred picture in a column has the column's room beside it.
#[test]
fn a_picture_centred_in_a_column_is_indented_within_it() {
    let document = |width: &str| {
        let mut world = world(
            ".set { columns: 2; column-gap: 20pt; }\nparagraph { align: center; }\n",
            &format!(
                "#section(class: \"set\")[Words.\n\n#image(\"a.svg\", width: {width}, \
                 center: (20%, 50%), alt: \"a\")]\n"
            ),
        );
        let manifest = world.manifest_text().to_owned() + "\n[components]\nmulticol = {}\n";
        world.set_manifest(&manifest).unwrap();
        world.set_office_mode(folio::OfficeMode::MatchPdf);
        document(&world)
    };
    let placed = |xml: &str| {
        let extent = xml.split("<wp:extent ").nth(1).unwrap();
        let indent = values(xml, "<w:ind w:left=\"");
        assert_eq!(indent.len(), 1, "{indent:?}");
        (values(extent, "cx=\"")[0] / 12_700.0, indent[0] / 20.0)
    };
    // Twice the 30% of its width that its centre is from its middle.
    let (width, indent) = placed(&document("50%"));
    close(indent, 0.6 * width, 0.2);
    // One nearly as wide as the column is indented by what room there is.
    let column = 2.0 * width;
    let (_, indent) = placed(&document(&format!("{}pt", column - 12.0)));
    close(indent, 12.0, 0.2);
}

/// One in a block narrower than its column has the block's room only.
#[test]
fn a_picture_centred_in_a_narrow_block_stays_within_it() {
    let xml = document(&world(
        ".narrow { width: 100pt; }\nparagraph { align: center; }\n",
        "#section(class: \"narrow\")[#image(\"a.svg\", width: 90pt, center: (20%, 50%), \
         alt: \"a\")]\n",
    ));
    let left = values(&xml, "<w:ind w:left=\"");
    assert_eq!(left.len(), 1, "{left:?}");
    close(left[0] / 20.0, 10.0, 0.2);
}

/// One on a master with a wider body has that body's room, or its block's.
#[test]
fn a_picture_centred_on_a_wider_page_has_its_room() {
    let left = |block: &str, image: &str| {
        let xml = document(&world(
            &format!(
                "page {{ page-size: A5; margin-outer: 10mm; margin-inner: 10mm; \
                 margin-column: none; }}\n\
                 page.wide {{ page-size: A4; }}\n.turned {{ break-before: page(wide); {block} }}\n\
                 paragraph {{ align: center; }}\n"
            ),
            &format!(
                "Words.\n\n#section(class: \"turned\")[#image(\"a.svg\", {image}, alt: \"a\")]\n"
            ),
        ));
        let left = values(&xml, "<w:ind w:left=\"");
        assert_eq!(left.len(), 1, "{left:?}");
        left[0] / 20.0
    };
    // Twice the tenth of its width that its centre is from its middle: the
    // A5 body has room for 13pt.
    close(left("", "width: 350pt, center: (40%, 50%)"), 70.0, 0.2);
    // A block has its own.
    close(
        left("width: 100pt;", "width: 90pt, center: (20%, 50%)"),
        10.0,
        0.2,
    );
}

/// Word puts the height a line has beyond its text above it, Folio half of
/// the leading on each side: a box moves by the difference, less its own
/// first line's and the space Word keeps before that (#1819).
#[test]
fn a_margin_box_stands_level_with_its_line_as_word_sets_both() {
    let offset = |text: &str, leading: f64, before: f64| {
        let document = document(&world(
            &format!(
                "doc {{ font: \"STIX Two Text\"; }}\n\
                 paragraph {{ leading: {leading}pt; space-before: 0pt; space-after: 0pt; }}\n\
                 marginfigure {{ font-size: 10pt; space-before: {before}pt; align-point: top; }}\n\
                 marginfigure paragraph, sidenote paragraph {{ leading: 4pt; }}\n\
                 sidenote {{ font-size: 10pt; space-before: {before}pt; }}\n"
            ),
            &format!("Words before it.\n\nThe line{text} of the note.\n"),
        ));
        let anchor = &document[document.find("<wp:anchor ").unwrap()..];
        let vertical = &anchor[anchor.find("<wp:positionV ").unwrap()..];
        assert!(vertical.starts_with("<wp:positionV relativeFrom=\"paragraph\">"));
        values(vertical, "<wp:posOffset>")[0] / 12_700.0
    };
    // STIX Two Text reaches 0.762em up and 0.238em down, and Word's single
    // spacing of it is 1.25em. In Folio the baselines are level: the box
    // is as far down as the two first baselines differ below their tops.
    let note = "#sidenote[A note.]";
    let folio = |leading: f64| (0.762 * 11.0 + leading / 2.0) - (0.762 * 10.0 + 2.0);
    // In Word, a line's text stands on its foot.
    let word = |leading: f64, before: f64| {
        let line = (11.0 + leading).max(1.25 * 11.0) - 0.238 * 11.0;
        line - (14.0 - 0.238 * 10.0 + before)
    };
    for (leading, before) in [(7.0, 0.0), (7.0, 4.0), (12.0, 4.0), (0.0, 0.0)] {
        close(offset(note, leading, before), word(leading, before), 0.06);
    }
    // At a leading of the same share the box needs no more than Folio's.
    assert!((word(4.4, 0.0) - folio(4.4)).abs() < 0.3);
    // A picture that starts a box is at its top but for the space before,
    // where Folio has half its leading above it.
    let picture = "#marginfigure[#image(\"a.svg\", alt: \"A box.\")]";
    let tight = offset(picture, 7.0, 0.0);
    close(tight - offset(picture, 7.0, 4.0), 4.0, 0.06);
    // Down by half of the text's leading for Folio and half for Word.
    close(offset(picture, 12.0, 0.0) - tight, 5.0, 0.06);
}

/// What makes the line or the box other than plain text of Folio's own
/// styles counts too (#1819).
#[test]
fn a_margin_box_counts_what_its_line_and_its_start_hold() {
    let styles = "doc { font: \"STIX Two Text\"; }\n\
                  paragraph { leading: 8pt; space-before: 0pt; space-after: 0pt; }\n\
                  sidenote { font-size: 10pt; space-before: 0pt; }\n\
                  sidenote paragraph { leading: 4pt; }\n\
                  image { height: 30pt; }\nsidenote image { height: 6pt; }\n";
    let offset = |text: &str| {
        let document = document(&world(styles, text));
        let at = document.find("<wp:anchor ").unwrap();
        values(&document[at..], "<wp:posOffset>")[1] / 12_700.0
    };
    let below = offset("Words before it.\n\nThe line#sidenote[A note.] of the note.\n");
    // At the top of a page Folio's line has no half of its leading above it,
    // Word's all of it: the box, at the column's top in Folio, goes down by
    // the whole leading, less what its own first line does.
    let first = offset("The line#sidenote[A note.] of the note.\n");
    close(first, 19.0 - 2.618 - (14.0 - 2.38), 0.06);
    // A line that a picture makes taller has nothing beyond it above in
    // Word: its text is half its leading higher than Folio's.
    let tall = offset(
        "Words before it.\n\nThe #image(\"a.svg\", alt: \"A box.\") line#sidenote[A note.] of it.\n",
    );
    let folio = 4.0 + 30.0 - (0.762 * 10.0 + 2.0);
    close(tall, folio - 4.0 - (14.0 - 2.38 - 9.62), 0.06);
    // An icon that starts the note's text stands in its line.
    let icon = offset(
        "Words before it.\n\nThe line#sidenote[#image(\"a.svg\", alt: \"A box.\") A note.] \
         of it.\n",
    );
    close(icon, below, 0.06);
}

/// A picture's own baseline does not move a box it starts, and a frame
/// around the box's first paragraph counts with the space above it (#1819).
#[test]
fn a_margin_box_starts_with_its_frame_or_its_picture() {
    let offset = |styles: &str, note: &str| {
        let document = document(&world(
            &format!(
                "doc {{ font: \"STIX Two Text\"; }}\n\
                 paragraph {{ leading: 8pt; space-before: 0pt; space-after: 0pt; }}\n\
                 marginfigure {{ align-point: top; }}\n{styles}"
            ),
            &format!("Words before it.\n\nThe line{note} of the note.\n"),
        ));
        let at = document.find("<wp:anchor ").unwrap();
        values(&document[at..], "<wp:posOffset>")[1] / 12_700.0
    };
    let figure = |more: &str| {
        let note = format!("#marginfigure[#image(\"a.svg\", alt: \"A box.\"{more})]");
        offset("", &note)
    };
    close(figure(", baseline: 50%"), figure(""), 0.06);
    // Both the frame's top and its text stand where the PDF has them.
    let framed = |padding: f64| {
        let style = format!("sidenote {{ border: 1pt solid #000000; padding: {padding}pt; }}\n");
        offset(&style, "#sidenote[A note.]")
    };
    let (near, far) = (framed(2.0), framed(8.0));
    close(near, far + 6.0, 1.1);
}

/// A note stands by its line where Word sets it: below a frame or a wide
/// space, and on the lines of a baseline grid (#1819).
#[test]
fn a_margin_box_stands_by_a_framed_spaced_or_gridded_line() {
    let offset = |styles: &str, text: &str| {
        let document = document(&world(
            &format!("doc {{ font: \"STIX Two Text\"; }}\n{styles}"),
            text,
        ));
        let at = document.find("<wp:anchor ").unwrap();
        values(&document[at..], "<wp:posOffset>")[1] / 12_700.0
    };
    let text = "Words before it.\n\n= Title#sidenote[A note.]\n\nWords.\n";
    let heading = |more: &str| {
        offset(
            &format!("paragraph {{ space-after: 0pt; }}\nheading {{ {more} }}\n"),
            text,
        )
    };
    let plain = heading("space-before: 0pt;");
    // Word counts the space from the paragraph before.
    close(heading("space-before: 20pt;"), plain + 20.0, 0.3);
    // The frame counts in both, as the title moves down by it in both.
    close(
        heading("space-before: 0pt; border: 1pt solid #000000; padding: 8pt;"),
        plain + 9.0,
        1.1,
    );
    // Its baseline is four fifths down the line of 20pt, the note's own as
    // before.
    let grid = |on: &str| {
        offset(
            &format!("page {{ {on} }}\nparagraph {{ space-before: 0pt; space-after: 0pt; }}\n"),
            "Line#sidenote[A note.] of it.\n",
        )
    };
    let (gridded, free) = (grid("baseline-grid: 20pt;"), grid(""));
    assert!((gridded - free).abs() < 8.0, "{gridded} {free}");
}

/// Larger words on a note's line count as Word sets them, and the space
/// before a paragraph only where Word keeps it (#1819).
#[test]
fn a_margin_box_counts_larger_words_and_spaces_word_keeps() {
    let offsets = |styles: &str, text: &str| -> Vec<f64> {
        let document = document(&world(
            &format!(
                "doc {{ font: \"STIX Two Text\"; }}\n\
                 page {{ page-size: 200mm 60mm; margin-top: 10mm; margin-bottom: 10mm; \
                 margin-inner: 10mm; margin-outer: 60mm; \
                 margin-column: outer, width 40mm, gap 5mm; }}\n\
                 paragraph {{ space-before: 0pt; space-after: 0pt; }}\n{styles}"
            ),
            text,
        ));
        (document.split("<wp:anchor ").skip(1))
            .map(|at| values(at, "<wp:posOffset>")[1] / 12_700.0)
            .collect()
    };
    let words = "Words of the text that go on.\n\n";
    // Word's line is taller above its baseline by the single spacing of
    // the larger words, Folio's by their ascent.
    let large = "strong { font-size: 20pt; }\n";
    let plain = offsets(large, "Line#sidenote[A note.] of *it*.\n")[0];
    let level = offsets("", "Line#sidenote[A note.] of *it*.\n")[0];
    assert!(plain > level + 3.0, "{plain} {level}");
    // A heading at the top of a page, where Word drops the space before it.
    let spaced = |space: &str, before: usize| {
        let styles = format!("heading {{ space-before: {space}; }}\n");
        let text = format!(
            "{}= Title#sidenote[A note.]\n\nWords.\n",
            words.repeat(before)
        );
        offsets(&styles, &text)[0]
    };
    close(spaced("20pt", 1), spaced("0pt", 1) + 20.0, 0.3);
    let at_top = (2..12).any(|n| (spaced("20pt", n) - spaced("0pt", n)).abs() < 0.3);
    assert!(at_top);
    // So does a framed block, whose first paragraph is below its padding.
    let boxed = |space: &str, before: usize| {
        let styles = format!(
            "section.box {{ border: 1pt solid #000000; padding: 8pt; space-before: {space}; }}\n"
        );
        let text = format!(
            "{}#section(class: \"box\")[Boxed#sidenote[A note.] words.]\n",
            words.repeat(before)
        );
        offsets(&styles, &text)[0]
    };
    close(boxed("20pt", 1), boxed("0pt", 1) + 20.0, 0.3);
    let at_top = (2..12).any(|n| (boxed("20pt", n) - boxed("0pt", n)).abs() < 0.3);
    assert!(at_top);
}

/// What runs in to a note's paragraph stands on its line, a page break of a
/// paragraph's own leaves no space above it in Word, and a line broken
/// beside a float is a line of text like any other (#1819).
#[test]
fn a_margin_box_stands_by_titles_page_breaks_and_floats() {
    let offset = |styles: &str, text: &str| {
        let document = document(&world(
            &format!(
                "doc {{ font: \"STIX Two Text\"; }}\n\
                 paragraph {{ leading: 8pt; space-before: 0pt; space-after: 0pt; }}\n{styles}"
            ),
            text,
        ));
        let at = document
            .find("wp:positionV relativeFrom=\"paragraph\"")
            .unwrap();
        values(&document[at..], "<wp:posOffset>")[0] / 12_700.0
    };
    // A larger title counts as larger words of the paragraph do.
    let title = |size: u32| {
        offset(
            &format!(
                "heading {{ display: run-in; font-size: {size}pt; font-weight: 400; \
                 space-before: 0pt; space-after: 0pt; }}\n"
            ),
            "Words.\n\n= Title\n\nThe line#sidenote[A note.] of the note.\n",
        )
    };
    let words = |size: u32| {
        offset(
            &format!("strong {{ font-size: {size}pt; font-weight: 400; }}\n"),
            "Words.\n\n*Title* The line#sidenote[A note.] of the note.\n",
        )
    };
    close(title(24), words(24), 0.06);
    assert!(title(24) > title(11) + 5.0);
    // A larger word of a later line does not, however long the title is.
    let later = |word: &str| {
        offset(
            "heading { display: run-in; font-size: 11pt; space-before: 0pt; space-after: 0pt; }\n\
             strong { font-size: 24pt; }\n",
            &format!(
                "Words.\n\n= A title that takes up half of the line\n\n\
                 The#sidenote[A note.] text goes on after it for one more line of words \
                 or a little more {word} and on.\n"
            ),
        )
    };
    close(later("*large*"), later("small"), 0.06);
    // Word drops the space before a paragraph that breaks the page itself.
    let broken = |space: &str| {
        offset(
            &format!("heading {{ break-before: page; space-before: {space}; }}\n"),
            "Words.\n\n= Title#sidenote[A note.]\n\nWords.\n",
        )
    };
    close(broken("20pt"), broken("0pt"), 0.06);
    // The anchors of the float and the note draw nothing on the line.
    let beside = |figure: &str| {
        let line = "The line#sidenote[A note.] of the note goes on beside it. ";
        offset(
            "figure { placement: wrap; }\nimage { width: 30mm; }\n",
            &format!("Words.\n\n{line}{figure}{}\n", "More words. ".repeat(40)),
        )
    };
    let figure = "#figure[#image(\"a.svg\", alt: \"A box.\")]";
    close(beside(figure), beside(""), 0.06);
    // Beside a line that holds more than text, which is not known there, a
    // note still gives up the space Word keeps before its first paragraph.
    let unknown = |space: &str| {
        offset(
            &format!(
                "figure {{ placement: wrap; }}\nimage {{ width: 30mm; }}\n\
                 sidenote {{ space-before: {space}; }}\n"
            ),
            &format!(
                "Words.\n\nThe line#sidenote[A note.] of $x^2$ goes on. {figure}{}\n",
                "More words. ".repeat(40)
            ),
        )
    };
    close(unknown("0pt"), unknown("20pt") + 20.0, 0.06);
    // Nor is a line there that may hold larger words: the note keeps
    // layout's place for them.
    let large = |figure: &str| {
        offset(
            "strong { font-size: 24pt; }\nfigure { placement: wrap; }\nimage { width: 30mm; }\n",
            &format!(
                "Words.\n\n*Large* words#sidenote[A note.] go on. {figure}{}\n",
                "More words. ".repeat(40)
            ),
        )
    };
    assert!(
        (large(figure) - large("")).abs() < 9.0,
        "{} {}",
        large(figure),
        large("")
    );
    // The space above such a line counts all the same.
    let spaced = |space: &str| {
        offset(
            &format!(
                "strong {{ font-size: 24pt; }}\nfigure {{ placement: wrap; }}\n\
                 image {{ width: 30mm; }}\nheading {{ space-after: 0pt; }}\n\
                 paragraph {{ space-before: {space}; }}\n\
                 sidenote paragraph, sidenote {{ space-before: 0pt; }}\n"
            ),
            &format!(
                "= Title\n\nThe line#sidenote[A note.] goes on. {figure}{}*Large*.\n",
                "More words. ".repeat(40)
            ),
        )
    };
    close(spaced("20pt"), spaced("0pt") + 20.0, 0.3);
    // So does its frame, once, whether it is the paragraph's or that of a
    // block around it.
    let within = |styles: &str| {
        offset(
            &format!(
                "strong {{ font-size: 24pt; }}\nfigure {{ placement: wrap; }}\n\
                 image {{ width: 30mm; }}\n{styles}"
            ),
            &format!(
                "Words.\n\n#section(class: \"box\")[The line#sidenote[A note.] goes on. \
                 {figure}{}*Large*.]\n",
                "More words. ".repeat(40)
            ),
        )
    };
    let frame = "border: 1pt solid #000000; padding: 8pt;";
    let around = within(&format!("section.box {{ {frame} }}\n"));
    close(around, within("") + 9.0, 0.5);
    let own = within(&format!(
        "section.box paragraph {{ {frame} }}\nsection.box sidenote paragraph {{ border: none; padding: 0pt; }}\n"
    ));
    close(own, around, 0.5);
    // A frame above a formula that starts a note is as tall in both: the
    // box moves up by it, as in layout, and by no more.
    let formula = |frame: &str| {
        offset(
            &format!("sidenote {{ {frame} }}\n"),
            "Words.\n\nThe line#sidenote[$ x^2 $] of the note.\n",
        )
    };
    let framed = formula("border: 1pt solid #000000; padding: 8pt;");
    close(framed + 9.0, formula(""), 0.06);
}
