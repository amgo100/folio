//! Grids in PowerPoint (SPEC §11.3, #1639): a table where their cells hold
//! text, else, or where `pptx-grid` asks, a text box for each cell where
//! layout sets it, with what a table cannot hold above them.

use std::io::{Cursor, Read};

use folio::{BuildKey, Name, Target, World};
use folio_ooxml::report::ReportItem;

const STYLES: &str = r#"
doc { font: "Source Serif 4"; font-size: 11pt; }
slide-master "Lesson" {
  slide-size: 16:9;
  title { font: "Source Sans 3"; font-size: 32pt; }
  body  { font: "Source Serif 4"; font-size: 20pt; }
}
slide-layout "Title and Content" { title: area(5%, 5%, 90%, 15%); body: area(5%, 22%, 90%, 70%); }
heading[level=2] { slide-role: title; }
cell { background: #e8eef7; }
"#;

const DRAWING: &str =
    "#draw(unit: 1cm, alt: \"A box\")[\n        #shape(rect((0, 0), (2, 1)))\n      ]";

fn world(styles: &str, slide: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"main.fsty\"]\n\n\
                    [variants.slides]\ntargets = [\"pptx\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source("main.fsty", &format!("{STYLES}{styles}"))
        .unwrap();
    let text = format!("#slide[\n  == Grids\n\n{slide}\n]\n");
    world.set_source("main.fol", &text).unwrap();
    world
}

/// The build's slides, its diagnostics and the grids its report lists:
/// what each holds and whether it is ungrouped.
#[allow(clippy::type_complexity)]
fn build(world: &World) -> (Vec<String>, Vec<String>, Vec<(Option<String>, bool)>) {
    let variant = Name::new("slides").unwrap();
    let compiled = folio::compile(world, Target::Pptx, Some(&variant)).unwrap();
    let messages = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    let bytes = compiled.output.expect("a PPTX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut slides = Vec::new();
    while let Ok(mut file) = archive.by_name(&format!("ppt/slides/slide{}.xml", slides.len() + 1)) {
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        slides.push(text);
    }
    let leaks = folio::check_leaks(world, Target::Pptx, Some(&variant), None).unwrap();
    assert!(leaks.is_empty(), "{leaks:?}");
    let key = BuildKey {
        variant: Some(variant),
        version: None,
        target: Target::Pptx,
    };
    let reports = folio::export_report(world, [key]).unwrap();
    let grids = reports[0]
        .items
        .iter()
        .filter_map(|item| match &item.item {
            ReportItem::Grid {
                holds, ungrouped, ..
            } => {
                assert!(item.span.is_some(), "{item:?}");
                Some((holds.clone(), *ungrouped))
            }
            _ => None,
        })
        .collect();
    (slides, messages, grids)
}

/// The names of the slide's groups, in order.
fn groups(slide: &str) -> Vec<&str> {
    slide
        .split("<p:nvGrpSpPr>")
        .skip(2)
        .map(|g| {
            let from = g.find("name=\"").unwrap() + 6;
            &g[from..from + g[from..].find('"').unwrap()]
        })
        .collect()
}

fn count(slide: &str, what: &str) -> usize {
    slide.matches(what).count()
}

#[test]
fn a_grid_of_text_is_a_table_unless_asked() {
    let text = "  #grid[\n    | a | $x^2$ |\n    | b | *c* |\n  ]";
    let boxes = |slide: &str| count(&slide[..slide.find("<mc:Fallback").unwrap()], "<p:grpSp>");
    let (slides, _, grids) = build(&world("", text));
    assert_ne!(count(&slides[0], "<p:graphicFrame>"), 0, "{}", slides[0]);
    assert!(groups(&slides[0]).is_empty(), "{}", slides[0]);
    assert!(grids.is_empty(), "{grids:?}");

    let (slides, _, grids) = build(&world("grid { pptx-grid: shapes; }", text));
    assert_eq!(count(&slides[0], "<p:graphicFrame>"), 0, "{}", slides[0]);
    assert_eq!(boxes(&slides[0]), 1, "{}", slides[0]);
    assert_eq!(grids, [(None, false)]);
}

#[test]
fn what_a_table_cannot_hold_makes_shapes() {
    let cases = [
        (DRAWING.to_owned(), "draw", "<p:pic>"),
        ("$ v = u + a t $".to_owned(), "math", "<a14:m "),
        (
            "#grid[\n        | s | t |\n      ]".to_owned(),
            "grid",
            "<p:graphicFrame>",
        ),
    ];
    for (content, element, written) in cases {
        let text = format!(
            "  Before.\n\n  #grid[\n    #cell[Beside.]\n    #cell[\n      Text.\n\n      \
             {content}\n    ]\n  ]\n\n  After."
        );
        let (slides, _, grids) = build(&world("", &text));
        let slide = &slides[0];
        assert_eq!(groups(slide), ["grid"], "{slide}");
        assert_eq!(grids, [(Some(element.to_owned()), false)]);
        // Above the group's text boxes, not in them.
        let end = slide.find("</p:grpSp>").unwrap();
        assert!(slide[end..].contains(written), "{element}: {slide}");
        // The text around it is the body's.
        assert!(slide.find("Before.") < slide.find("<p:grpSp>"), "{slide}");
        assert!(slide.find("After.") < slide.find("<p:grpSp>"), "{slide}");

        // A table asked for leaves it out, and says so.
        let table = world("grid { pptx-grid: table; }", &text);
        let (slides, messages, grids) = build(&table);
        assert!(groups(&slides[0]).is_empty(), "{}", slides[0]);
        assert!(grids.is_empty(), "{grids:?}");
        assert!(
            messages.iter().any(|m| m.contains("`pptx-grid: auto`")),
            "{messages:?}"
        );
    }
}

#[test]
fn cells_stand_where_layout_sets_them_in_the_masters_styles() {
    let styles = "grid { pptx-grid: shapes; column-tracks: 1fr 3fr; border-top: none; \
                  border-bottom: none; }\n\
                  cell { border: 1pt solid #1f5fa8; border-radius: 6pt; padding: 10pt; }\n\
                  cell:nth-col(2) { align: center; font-size: 14pt; }";
    let text = "  #grid[\n    #cell[One.]\n    #cell[Two.]\n  ]";
    let (slides, ..) = build(&world(styles, text));
    let slide = &slides[0];
    let group = &slide[slide.find("<p:grpSp>").unwrap()..];
    let boxes: Vec<&str> = group.split("<p:sp>").skip(1).collect();
    assert_eq!(boxes.len(), 2, "{group}");
    let number = |text: &str, name: &str| -> i64 {
        let from = text.find(&format!("{name}=\"")).unwrap() + name.len() + 2;
        let rest = &text[from..];
        rest[..rest.find('"').unwrap()].parse().unwrap()
    };
    let off = |b: &str| number(&b[b.find("<a:off").unwrap()..], "x");
    let width = |b: &str| number(&b[b.find("<a:ext").unwrap()..], "cx");
    // A quarter and three quarters of the body, each its outline's width
    // smaller, one after the other.
    assert!(
        (width(boxes[1]) - 3 * width(boxes[0])).abs() < 30_000,
        "{group}"
    );
    assert!(
        (off(boxes[1]) - off(boxes[0]) - width(boxes[0]) - 12_700).abs() < 3,
        "{group}"
    );
    for b in &boxes {
        // Its background, its outline, its rounded corners, its insets.
        assert!(b.contains("E8EEF7") && b.contains("1F5FA8"), "{b}");
        assert!(b.contains("<a:custGeom>"), "{b}");
        // Padding and border, less half the outline, for the shape's own.
        assert_eq!(number(b, "lIns"), 11 * 12_700 - 6_350, "{b}");
        // The master's body levels, which its text takes.
        assert!(b.contains("<a:lvl1pPr") && b.contains("sz=\"2000\""), "{b}");
    }
    // Only what differs from them is written on the text.
    let run = |b: &str| b[b.find("<a:r>").unwrap()..].to_owned();
    assert!(!run(boxes[0]).contains("sz="), "{}", boxes[0]);
    assert!(!run(boxes[0]).contains("<a:latin"), "{}", boxes[0]);
    assert!(run(boxes[1]).contains("sz=\"1400\""), "{}", boxes[1]);
    assert!(boxes[1].contains("algn=\"ctr\""), "{}", boxes[1]);
}

#[test]
fn cells_come_in_on_their_steps() {
    let text = "  #grid[\n    #cell[One.]\n    #cell(steps: \"2-\")[Two.]\n    \
                #cell[\n      Three.\n\n      #uncover(\"3-\")[Four.]\n    ]\n  ]";
    let (slides, _, grids) = build(&world("grid { pptx-grid: shapes; }", text));
    // One slide with a click for each step.
    assert_eq!(slides.len(), 1);
    let slide = &slides[0];
    assert_eq!(grids, [(None, true)]);
    // Each cell a group of its own; the text of the one a step changes
    // inside apart from its box, with its copy for the click.
    let names = groups(slide);
    assert!(
        names.iter().filter(|n| **n == "cell").count() >= 5,
        "{names:?}"
    );
    assert!(slide.contains("<p:timing"), "{slide}");
    // The last holds the hidden text too, which keeps its space.
    for (word, times) in [("One.", 1), ("Two.", 1), ("Three.", 2), ("Four.", 2)] {
        assert_eq!(count(slide, word), times, "{word}: {slide}");
    }

    // A grid that comes in whole stays one group.
    let whole = "  #uncover(\"2-\")[\n    #grid[\n      | a | b |\n    ]\n  ]";
    let (slides, _, grids) = build(&world("grid { pptx-grid: shapes; }", whole));
    assert_eq!(slides.len(), 1);
    assert_eq!(grids, [(None, false)]);
    assert_eq!(groups(&slides[0]), ["grid"], "{}", slides[0]);
}

#[test]
fn backdrops_stand_between_the_cells_and_their_text() {
    let text = "  #grid[\n    #cell[#keypoint[Charge is conserved.]]\n    #cell[Beside.]\n  ]";
    let world = keypoints("", text);
    let (slides, _, grids) = build(&world);
    let slide = &slides[0];
    assert_eq!(grids, [(Some("keypoint".to_owned()), false)]);
    assert_eq!(
        groups(slide),
        ["grid", "keypoint backdrop", "grid"],
        "{slide}"
    );
    let backdrop = slide.find("keypoint backdrop").unwrap();
    assert!(slide.find("E8EEF7").unwrap() < backdrop, "{slide}");
    assert!(slide.find("Charge is").unwrap() > backdrop, "{slide}");
}

#[test]
fn a_grid_taller_than_its_slide_is_warned_of() {
    let rows = "    | a | b |\n".repeat(30);
    let grid = format!("#grid[\n{rows}  ]");
    // Once, also where it comes in on a later step.
    for text in [
        format!("  {grid}"),
        format!("  #uncover(\"2-3\")[{grid}]\n\n  #only(\"4\")[End.]"),
    ] {
        let (_, messages, _) = build(&world("grid { pptx-grid: shapes; }", &text));
        let warned = messages
            .iter()
            .filter(|m| m.contains("taller than its slide"));
        assert_eq!(warned.count(), 1, "{messages:?}");
    }
}

/// A world with an element that has a backdrop.
fn keypoints(styles: &str, text: &str) -> World {
    let element = "keypoint { padding: 6pt; }\n\
                   render keypoint { body: slot(body); \
                   backdrop: shape(rect((0%, 0%), (0% + 6pt, 100%))); }\n";
    let mut world = world(&format!("{element}{styles}"), text);
    let slide = format!(
        "#element keypoint() {{\n  kind: block\n  body: blocks\n}}\n\n\
         #slide[\n  == Grids\n\n{text}\n]\n"
    );
    world.set_source("main.fol", &slide).unwrap();
    world
}

#[test]
fn what_comes_in_on_a_step_keeps_its_place_back_to_front() {
    let text = "  #grid(header-rows: 1)[\n    #cell[Head.]\n    #cell(steps: \"2-\")[Late.]\n    \
                #cell[\n      Intro.\n\n      #uncover(\"2-\")[#keypoint[Charge.]]\n    ]\n    \
                #cell[Beside.]\n  ]";
    let styles = "grid { column-tracks: 1fr 1fr; header-rule: 2pt solid #c0392b; }";
    let (slides, ..) = build(&keypoints(styles, text));
    assert_eq!(slides.len(), 1);
    let slide = &slides[0];
    // The backdrop below the text it comes in with, and the late header
    // cell below the header's rule.
    let backdrop = slide.find("keypoint backdrop").expect(slide);
    assert!(slide.rfind("Charge.").unwrap() > backdrop, "{slide}");
    assert!(slide.find("Intro.").unwrap() > backdrop, "{slide}");
    assert!(slide.find("Late.") < slide.find("C0392B"), "{slide}");
}

#[test]
fn text_beside_what_a_step_hides_stays() {
    // On a slide a step of which changes a drawing, which is placed from
    // its step pages.
    let text = "  #draw(unit: 1cm, alt: \"A box\")[\n    #shape(rect((0, 0), (2, 1)))\n    \
                #only(\"2-\")[#shape(rect((1, 0), (2, 1)))]\n  ]\n\n  \
                #grid[\n    #cell[\n      #only(\"2-\")[First.\n\n      Second.]\n\n      \
                Always.\n    ]\n  ]";
    let (slides, ..) = build(&world("grid { pptx-grid: shapes; }", text));
    assert!(slides[0].contains("Always."), "{}", slides[0]);
}

#[test]
fn a_list_in_a_cell_is_indented_once() {
    let text = "  #grid[\n    #cell[\n      - One.\n\n        More.\n      - Two.\n    ]\n  ]";
    let (slides, ..) = build(&world("grid { pptx-grid: shapes; }", text));
    // The cell's own padding alone, 0.5em.
    assert!(slides[0].contains("lIns=\"127000\""), "{}", slides[0]);
}

#[test]
fn a_slides_picture_in_a_cell_stands_above_its_box() {
    let text = "  #grid[\n    #cell[Text.]\n    #cell[#figure[#image(\"a.svg\", alt: \"A box\")][A box.]]\n  ]";
    let mut world = world("figure { slide-role: picture; }", text);
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="60" height="30"><rect width="60" height="30" fill="#c0392b"/></svg>"##;
    world.set_file("a.svg", svg.as_bytes().to_vec()).unwrap();
    let (slides, ..) = build(&world);
    let slide = &slides[0];
    assert!(
        slide.find("<p:pic>").unwrap() > slide.find("</p:grpSp>").unwrap(),
        "{slide}"
    );
}

#[test]
fn an_inline_box_in_a_cell_stands_below_its_text() {
    let mut world = world(
        "pill { background: #fff4d6; border: 1pt solid #d9822b; padding: 0pt 4pt; }",
        "",
    );
    let text = "#element pill() {\n  kind: inline\n  body: inline\n}\n\n\
                #slide[\n  == Grids\n\n  #grid[\n    #cell[Do it #pill[now], please.]\n    \
                #cell[Beside.]\n  ]\n]\n";
    world.set_source("main.fol", text).unwrap();
    let (slides, _, grids) = build(&world);
    let slide = &slides[0];
    assert_eq!(grids, [(Some("pill".to_owned()), false)]);
    let pill = slide.find("Folio: pill").expect(slide);
    assert!(slide.find("E8EEF7").unwrap() < pill, "{slide}");
    assert!(slide.find("please").unwrap() > pill, "{slide}");
    // Its lines as far apart as layout sets them, to meet the shape.
    assert!(slide.contains("<a:spcPts"), "{slide}");
}

#[test]
fn a_hanging_marker_in_a_cell_is_indented_once() {
    let mut world = world(
        "grid { pptx-grid: shapes; }\n\
         step { numbering: \"1.\"; marker-position: hanging 20pt; }",
        "",
    );
    let text = "#element step() {\n  kind: block\n  body: blocks\n  counter: auto\n}\n\n\
                #slide[\n  == Grids\n\n  #grid[\n    #cell[#step[Weigh it.]]\n  ]\n]\n";
    world.set_source("main.fol", text).unwrap();
    let (slides, ..) = build(&world);
    let slide = &slides[0];
    // The gutter on the paragraph, the cell's padding alone on its box.
    assert!(
        slide.contains("marL=\"254000\" indent=\"-254000\""),
        "{slide}"
    );
    assert!(slide.contains("lIns=\"127000\""), "{slide}");
}

/// The tables of a slide.
fn tables(slide: &str) -> Vec<&str> {
    let frames = slide.split("</p:graphicFrame>");
    frames
        .filter_map(|t| t.split_once("<p:graphicFrame>").map(|(_, t)| t))
        .collect()
}

/// The numbers of an attribute wherever `before` stands before it.
fn numbers(text: &str, before: &str) -> Vec<i64> {
    let after = text.split(before).skip(1);
    after
        .map(|t| t[..t.find('"').unwrap()].parse().unwrap())
        .collect()
}

#[test]
fn tracks_narrower_than_the_grid_keep_their_width() {
    // The body area is 90% of a slide 13⅓in wide, and the base stylesheet
    // draws the grid's rules across it (#1869). A cell's padding is half of
    // its 20pt text's size.
    let full = 12_192_000 * 9 / 10;
    let pad = 127_000;
    let near = |a: i64, b: i64| (a - b).abs() <= 1_300;
    let table = |styles: &str, grid: &str| -> (Vec<i64>, i64, Vec<i64>) {
        let styles = format!("cell {{ background: none; }}\n{styles}");
        let (slides, messages, _) = build(&world(&styles, grid));
        assert!(messages.is_empty(), "{messages:?}");
        let tables = tables(&slides[0]);
        assert_eq!(tables.len(), 1, "{}", slides[0]);
        let columns = numbers(tables[0], r#"<a:gridCol w=""#);
        let frame = numbers(tables[0], r#"<a:ext cx=""#)[0];
        assert!(near(columns.iter().sum(), frame), "{columns:?} {frame}");
        (columns, frame, numbers(tables[0], r#"marR=""#))
    };
    let one = |track: &str| format!("#grid(column-tracks: ({track},))[\n#cell[Some words]\n]");

    // The rules go on over the room, which is in the cell's right margin: its
    // text is as wide as in layout.
    let (columns, _, margins) = table("", &one("50%"));
    assert!(near(columns[0], full), "{columns:?}");
    let text = full / 2 - 2 * pad;
    assert!(near(margins[0], full - pad - text), "{margins:?}");

    // A fraction fills the grid: the margins are the cells' padding (#1986).
    let padded = |margins: &[i64]| margins.iter().all(|m| near(*m, pad));
    let (columns, _, margins) = table("", &one("1fr"));
    assert!(near(columns[0], full), "{columns:?}");
    assert!(padded(&margins), "{margins:?}");

    // Borders of the cell's own, or no rules: the table ends at the track.
    for styles in [
        "cell { border: 0.5pt solid; }\n",
        "grid { border-top: none; border-bottom: none; }\n",
    ] {
        let (columns, _, margins) = table(styles, &one("50%"));
        assert!(near(columns[0], full / 2), "{styles}: {columns:?}");
        // With the cell's own border.
        assert!(
            margins.iter().all(|m| (m - pad).abs() <= 6_350 + 1_300),
            "{margins:?}"
        );
    }

    // Lines above and below that run along the grid's own, or along the rule
    // below its header, stop nothing (#1942); one between two rows does.
    let lined = "cell { border-top: 0.5pt solid; border-bottom: 0.5pt solid; }\n";
    let rows = |hints: &str, rows: &str| format!("#grid(column-tracks: (50%,){hints})[\n{rows}]");
    let two = "#cell[a]\n#cell[b]\n";
    let spanning = "#cell(rowspan: 2)[a]\n#cell[b]\n";
    for (grid, wide) in [
        (one("50%"), true),
        (rows(", header-rows: 1", two), true),
        (rows(", header-rows: 1", spanning), true),
        (rows("", two), false),
        (
            rows(", header-rows: 1", "#cell[a]\n#cell[b]\n#cell[c]\n"),
            false,
        ),
    ] {
        let (columns, _, margins) = table(lined, &grid);
        let expected = if wide { full } else { full / 2 };
        assert!(near(columns[0], expected), "{grid}: {columns:?}");
        assert_eq!(padded(&margins), !wide, "{grid}: {margins:?}");
    }
    // Where the grid has no line there, the cell's own is the last.
    let open = format!("{lined}grid {{ border-bottom: none; }}\n");
    let (columns, ..) = table(&open, &one("50%"));
    assert!(near(columns[0], full / 2), "{columns:?}");

    // Two tracks and a cell over both: the room is beside the last alone.
    let spans = "#grid(column-tracks: (4cm, 4cm))[\n| a | b |\n#cell(colspan: 2)[Both]\n]";
    let (columns, _, margins) = table("", spans);
    assert!(near(columns[0], 1_440_000), "{columns:?}");
    assert!(near(columns[1], full - 1_440_000), "{columns:?}");
    let room = full - 2 * 1_440_000 + pad;
    assert_eq!(margins.len(), 3);
    assert!(near(margins[0], pad), "{margins:?}");
    assert!(margins[1..].iter().all(|m| near(*m, room)), "{margins:?}");

    // An automatic track breaks no line, so the room beside it is in no
    // margin, but where its text does not start at the left. The one before
    // it gives its line room.
    let auto = "#grid(column-tracks: (auto, auto))[\n| a | Some words |\n]";
    let (columns, _, margins) = table("", auto);
    assert!(near(columns.iter().sum(), full), "{columns:?}");
    assert!(margins[0] < pad && near(margins[1], pad), "{margins:?}");
    let (columns, _, margins) = table("cell { align: end; }\n", auto);
    let (tight, ..) = table("grid { border-top: none; border-bottom: none; }\n", auto);
    // The room for its line in a table that ends with it is the same.
    let text = columns[1] - margins[1] - pad;
    assert!(near(tight[1] - text, 2 * pad), "{tight:?} {text}");
}

#[test]
fn a_grid_as_shapes_keeps_its_boxes() {
    let grid = "#grid(column-tracks: (50%,))[\n#cell[Some words]\n]";
    let (slides, _, _) = build(&world("grid { pptx-grid: shapes; }\n", grid));
    assert!(tables(&slides[0]).is_empty());
    let widths = numbers(&slides[0], r#"<a:ext cx=""#);
    let half = 12_192_000 * 9 / 20;
    assert!(
        widths.iter().any(|w| (w - half).abs() < 1_300),
        "{widths:?}"
    );
}

#[test]
fn words_that_just_fit_a_table_cell_have_room() {
    // Automatic columns are as wide as their longest word and the cells'
    // padding, 10pt a side (#1890).
    let grid = "#grid(column-tracks: (auto, auto, 1fr))[\n| Temperature | Resistance | x |\n\
                |---|---|---|\n| thermometer | a | x |\n]";
    // Each cell's `marL` and `marR`, row by row.
    let margins = |styles: &str| -> Vec<(i64, i64)> {
        let (slides, _, _) = build(&world(styles, grid));
        let table = tables(&slides[0])[0].to_owned();
        let one = |cell: &str, name: &str| {
            numbers(cell, &format!("{name}=\""))
                .first()
                .copied()
                .unwrap_or(91_440)
        };
        let cells = table.split("<a:tcPr").skip(1);
        cells
            .map(|c| &c[..c.find('>').unwrap()])
            .map(|c| (one(c, "marL"), one(c, "marR")))
            .collect()
    };
    let own = (127_000, 127_000);
    // Text at the left takes the room at its right alone; a cell with room
    // to spare keeps its padding.
    let start = margins("");
    for tight in [0, 1, 3] {
        assert_eq!(start[tight].0, own.0, "{start:?}");
        assert!((1..100_000).contains(&start[tight].1), "{start:?}");
    }
    assert_eq!((start[2], start[4], start[5]), (own, own, own));
    // Text at the right, at its left; centred text stays in the middle.
    let end = margins("cell { align: end; }\n");
    assert_eq!(end[3], (start[3].1, own.1), "{end:?}");
    let centred = margins("cell { align: center; }\n");
    let (left, right) = centred[3];
    assert_eq!(left, right, "{centred:?}");
    assert!(
        (left + right - start[3].1 - own.1).abs() <= 1,
        "{centred:?}"
    );

    // Where the padding has too little, the line takes all of it.
    let small = margins("cell { padding: 4pt; }\n");
    assert_eq!(small[3], (50_800, 0), "{small:?}");
    assert_eq!((small[2], small[4].0), ((50_800, 50_800), 50_800));
}

#[test]
fn a_header_row_is_bold_where_its_text_is() {
    // PowerPoint's table style makes the first row bold (#1890).
    let grid = "#grid[\n| Plain $R$ | *Strong* |\n|---|---|\n| body | x |\n]";
    let (slides, _, _) = build(&world("", grid));
    let table = tables(&slides[0])[0].to_owned();
    let before = |text: &str| {
        let head = &table[..table.find(text).unwrap()];
        let props = &head[head.rfind("<a:rPr").unwrap()..];
        props[..props.find('>').unwrap()].to_owned()
    };
    assert!(before("<a:t>Plain ").contains("b=\"0\""), "{table}");
    assert!(before(">R</m:t>").contains("b=\"0\""), "{table}");
    assert!(before("<a:t>Strong").contains("b=\"1\""), "{table}");
    assert!(!before("<a:t>body").contains("b=\""), "{table}");
}

#[test]
fn words_that_just_fit_a_cell_as_a_shape_have_room() {
    let grid = "#grid(column-tracks: (auto, 4.2cm, 4.2cm))[\n\
                #cell[Temperature]\n#cell[Resistances fall slowly with it]\n\
                #cell[a—b—c—d—e—f—g—h—i—j—k—l—m—n—o—p—q—r—s—t]\n]";
    let insets = |styles: &str| {
        let styles = format!("grid {{ pptx-grid: shapes; hyphenate: false; }}\n{styles}");
        let (slides, _, _) = build(&world(&styles, grid));
        let boxes = slides[0].split("<p:sp>").filter(|s| s.contains("txBox"));
        boxes
            .map(|s| (numbers(s, "lIns=\"")[0], numbers(s, "rIns=\"")[0]))
            .collect::<Vec<_>>()
    };
    // 10pt a side, as its padding, less what the word lacks.
    let start = insets("");
    let (word, wrapped) = (start[0], start[1]);
    assert_eq!(word.0, 127_000, "{start:?}");
    assert!((25_400..80_000).contains(&word.1), "{start:?}");
    // A word alone on a line of wrapped text, too.
    assert_eq!(wrapped.0, 127_000, "{start:?}");
    assert!(wrapped.1 < 127_000, "{start:?}");
    // Lines without spaces that may break inside need none.
    assert_eq!(start[2], (127_000, 127_000), "{start:?}");
    let centred = insets("cell { align: center; }\n");
    assert_eq!(centred[0].0, centred[0].1, "{centred:?}");
    let end = insets("cell { align: end; }\n");
    assert_eq!(end[0], (word.1, word.0), "{end:?}");
}

#[test]
fn a_tight_last_column_keeps_the_room_beside_it() {
    // Tracks that leave 8pt of the body's 864pt free, under the grid's own
    // rules: the last column's text ends 10pt from the table's end, with
    // its padding (#1890).
    let styles = "cell { background: none; padding: 2pt; align: end; }\n\
                  grid { hyphenate: false; }\n";
    let grid = "#grid(column-tracks: (716pt, 140pt))[\n| a | Representations |\n]";
    let (slides, _, _) = build(&world(styles, grid));
    let right = numbers(tables(&slides[0])[0], "marR=\"");
    let last = *right.last().unwrap();
    assert!((last - 127_000).abs() <= 1_300, "{right:?}");
}

#[test]
fn every_paragraph_of_a_cell_counts() {
    // Text around a list is several paragraphs of one cell.
    let grid = "#grid(column-tracks: (auto, 1fr))[\n\
                #cell[\nHi\n- b\nTemperature\n]\n#cell[x]\n]";
    let (slides, _, _) = build(&world("", grid));
    let right = numbers(tables(&slides[0])[0], "marR=\"");
    assert!(right[0] < 80_000, "{right:?}");
    assert_eq!(right[1], 127_000, "{right:?}");
}

/// Rules on header rows and rows reach PowerPoint's tables and the shapes
/// of a grid (D-2049-1).
#[test]
fn header_cells_and_rows_take_their_look() {
    let look = "cell:header { color: #112233; font-weight: 700; }\n\
                cell:nth-row(3) { color: #445566; }\n";
    let text =
        "  #grid(column-tracks: 2)[\n  | A | B |\n  |---|---|\n  | 1 | 2 |\n  | 3 | 4 |\n  ]";
    let (slides, ..) = build(&world(look, text));
    let rows: Vec<&str> = slides[0].split("</a:tr>").collect();
    let runs = |of: &str| [0, 1, 2].map(|r| rows[r].matches(of).count());
    // Each cell's text and the mark of its paragraph's end.
    let coloured = |of: &str| runs(of).map(|n| n > 0);
    assert_eq!(coloured("112233"), [true, false, false], "{}", slides[0]);
    assert_eq!(coloured("445566"), [false, false, true], "{}", slides[0]);
    let shapes = "grid { pptx-grid: shapes; }\ncell:header { background: #112233; }\n\
                  cell:nth-row(3) { background: #445566; }\n";
    let (slides, ..) = build(&world(shapes, text));
    let fills = |of: &str| slides[0].matches(of).count();
    assert_eq!((fills("112233"), fills("445566")), (2, 2), "{}", slides[0]);
}
