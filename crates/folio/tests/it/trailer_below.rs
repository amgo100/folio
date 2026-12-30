//! Trailers below their element's content (`trailer-position: below`, SPEC
//! §5.1, D-2054-1, #2054): a paragraph of its own after all the element
//! holds, styled by the part `trailer`, never alone on a page.

use folio::{BuildKey, Pages, ReportItem, Target, World};
use folio_component::{FragmentItem, Point};

use super::support::{glyph_runs as walk, text_parts as parts, walk as see};

const MANIFEST: &str = r#"
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
lang = "en"
styles = ["styles/main.fsty"]

[components]
exam = {}
multicol = {}
"#;

const PAGE: &str = "page { page-size: (300pt, 200pt); margin-inner: 40pt; margin-outer: 40pt; \
    margin-top: 20pt; margin-bottom: 20pt; }\n\
    doc { font: \"Source Serif 4\"; font-size: 10pt; }\n";

/// A question that hangs its number and sets its total below its parts.
const QUESTION: &str = "exam.question { template: none; numbering: \"1\"; \
    marker-position: hanging 24pt; \
    trailer: \"(Total for Question \" counter() \" = \" field(total) \" marks)\"; \
    trailer-position: below; }\n\
    exam.part { template: none; trailer: none; }\n\
    exam.question > trailer { space-before: 6pt; align: end; font-weight: bold; }\n";

fn world(main: &str, sheet: &str) -> World {
    let mut world = World::builder()
        .bundled_packages(folio::bundled::PACKAGES.iter().copied())
        .build(MANIFEST, None)
        .unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world.set_source("main.fol", main).unwrap();
    world
        .set_source("styles/main.fsty", &format!("{PAGE}{sheet}"))
        .unwrap();
    world
}

/// The lines of each page: the texts of the runs on one baseline, joined,
/// with where the first starts.
fn lines(world: &World) -> Vec<Vec<(String, f64, f64)>> {
    let compiled = folio::compile(world, Target::Pdf, None).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:#?}",
        compiled.diagnostics
    );
    let pages: Pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let on = |page: &folio::Page| {
        let mut runs = Vec::new();
        walk(&page.fragment, Point::zero(), &mut runs);
        let mut lines: Vec<(String, f64, f64)> = Vec::new();
        for (run, at) in runs {
            let (x, y) = (at.x.to_pt(), at.y.to_pt());
            match lines.last_mut() {
                Some(last) if (last.2 - y).abs() < 0.01 => last.0.push_str(&run.text),
                _ => lines.push((run.text.to_string(), x, y)),
            }
        }
        lines
    };
    pages.pages.iter().map(on).collect()
}

fn texts(world: &World) -> Vec<Vec<String>> {
    let pages = lines(world).into_iter();
    pages
        .map(|page| {
            page.into_iter()
                .map(|(text, ..)| text.replace('\u{a0}', " "))
                .collect()
        })
        .collect()
}

const TOTAL: &str = "(Total for Question 1 = 3 marks)";

#[test]
fn a_question_with_a_hanging_number_ends_with_its_total() {
    let main = "#exam.question[\nA ball falls.\n\n#exam.part(marks: 1)[Find its speed.]\n\n\
                #exam.part(marks: 2)[Find its height.]\n]\n\nAfter.\n";
    let w = world(main, QUESTION);
    let pages = texts(&w);
    assert_eq!(pages.len(), 1);
    assert_eq!(
        pages[0],
        [
            "1 A ball falls.",
            "(a) Find its speed.",
            "(b) Find its height.",
            TOTAL,
            "After."
        ]
    );
    let lines = &lines(&w)[0];
    assert_eq!(lines[0].1, 40.0);
    // Flush with the end of the question.
    assert!(lines[3].1 > 90.0, "{lines:?}");
}

#[test]
fn a_total_keeps_with_the_last_line_before_it() {
    for before in 4..12 {
        let mut main = "Line.\n\n".repeat(before);
        main.push_str(MARKED);
        let pages = texts(&world(&main, QUESTION));
        for page in &pages {
            assert_ne!(
                page.first().map(String::as_str),
                Some(TOTAL),
                "{before}: {pages:?}"
            );
        }
        assert_eq!(pages.concat().last().unwrap(), TOTAL);
    }
}

#[test]
fn a_total_keeps_with_a_table_and_with_columns() {
    for body in [
        "#grid[\n| One | Two |\n]",
        "#section(class: \"two\")[One.\n\nTwo.]",
        "$ x = 1 $",
        "```\ncode\n```",
    ] {
        for before in 3..12 {
            let mut main = "Line.\n\n".repeat(before);
            main.push_str(&format!("#exam.question[\nA ball.\n\n{body}\n]\n"));
            let sheet = format!(
                "{}\n.two {{ columns: 2; }}\n",
                QUESTION.replace("field(total) \" marks", "\"3 marks")
            );
            let pages = texts(&world(&main, &sheet));
            for page in &pages {
                assert_ne!(
                    page.first().map(String::as_str),
                    Some(TOTAL),
                    "{before}: {pages:?}"
                );
            }
            assert_eq!(pages.concat().last().unwrap(), TOTAL, "{body}");
        }
    }
}

#[test]
fn a_trailer_that_holds_nothing_or_is_hidden_is_no_line() {
    let main = "= Forces\n\nText.\n";
    let below = "heading { trailer-position: below; trailer:";
    let plain = lines(&world(main, ""));
    let empty = lines(&world(
        main,
        &format!("{below} \"x\" if field(level) == 2; }}"),
    ));
    assert_eq!(plain, empty);
    let hidden = lines(&world(
        main,
        &format!("{below} \"x\"; }}\nheading > trailer {{ display: none; }}"),
    ));
    assert_eq!(plain, hidden);
    let shown = texts(&world(main, &format!("{below} \"x\"; }}")));
    assert_eq!(shown[0], ["Forces", "x", "Text."]);
}

const MARKED: &str = "#exam.question[\nA ball falls.\n\n#exam.part(marks: 3)[Find it.]\n]\n";

/// The ends of each rule of the first page, and its height on the page.
fn rules(world: &World) -> Vec<(f64, f64, f64)> {
    let pages: Pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let mut rules = Vec::new();
    let page = &pages.pages[0].fragment;
    see(page, Point::zero(), &mut |at, item| {
        if let FragmentItem::Shape { shape, .. } = item {
            // The crate's path types are not re-exported: read the points
            // from their debug form (`x: 12.5pt`).
            let path = format!("{:?}", shape.path);
            let xs = (path.split("x: ").skip(1))
                .map(|rest| rest[..rest.find("pt").unwrap()].parse::<f64>().unwrap());
            let (from, to) = xs.fold((f64::MAX, f64::MIN), |(a, b), x| (a.min(x), b.max(x)));
            rules.push((at.x.to_pt() + from, at.x.to_pt() + to, at.y.to_pt()));
        }
    });
    rules
}

/// A trailer that holds only a rule draws it, as wide as the line below a
/// total, also across the margin column (D-2246-1, #2246).
#[test]
fn a_trailer_of_only_a_rule_draws_it() {
    let main = "#exam.question[\nA ball falls.\n\n#exam.part[Find its speed.]\n]\n\n\
                #exam.question[\nA ball falls.\n\n#exam.part(marks: 3)[Find it.]\n]\n";
    let sheet = "page { page-size: (300pt, 300pt); margin-outer: 90pt; margin-column: outer, width 60pt, gap 10pt; }\n\
        exam.question { template: none; numbering: \"1\"; marker-position: hanging 24pt; \
        trailer: if field(total) { \"(Total \" field(total) \")\" } rule(1pt); \
        trailer-position: below; }\n\
        exam.part { template: none; trailer: none; }\n\
        exam.question > trailer { space-before: 6pt; extend: outer; }\n";
    let w = world(main, sheet);
    let lines = &lines(&w)[0];
    let texts: Vec<_> = lines.iter().map(|l| l.0.replace('\u{a0}', " ")).collect();
    assert_eq!(
        texts,
        [
            "1 A ball falls.",
            "(a) Find its speed.",
            "2 A ball falls.",
            "(a) Find it.",
            "(Total 3)"
        ]
    );
    let rules = rules(&w);
    let [bare, total] = rules[..] else {
        panic!("{rules:?}")
    };
    assert_eq!((bare.0, bare.1), (total.0, total.1));
    // The end of the margin column, 20pt from the page's edge.
    assert!((bare.1 - 280.0).abs() < 0.01, "{bare:?}");
    assert!(lines[1].2 < bare.2 && bare.2 < lines[2].2, "{bare:?}");
}

/// A page break parts neither the rule from the total above it nor the two
/// from the question.
#[test]
fn a_total_keeps_with_its_rule() {
    let sheet = QUESTION.replace("\" marks)\"", "\" marks)\" rule(1pt)");
    for before in 4..12 {
        let mut main = "Line.\n\n".repeat(before);
        main.push_str(MARKED);
        let w = world(&main, &sheet);
        let last = folio::pages(&w, Target::Pdf, None).unwrap().unwrap();
        let mut shapes = 0;
        see(
            &last.pages.last().unwrap().fragment,
            Point::zero(),
            &mut |_, item| shapes += usize::from(matches!(item, FragmentItem::Shape { .. })),
        );
        let pages = texts(&w);
        let page = pages.last().unwrap();
        assert_eq!(shapes, 1, "{before}: {pages:?}");
        assert!(page.len() > 1, "{before}: {pages:?}");
        assert_eq!(page.last().unwrap(), TOTAL);
    }
    let compiled = folio::compile(&world(MARKED, &sheet), Target::Docx, None).unwrap();
    let parts = parts(&compiled.output.unwrap());
    let document = &parts.iter().find(|p| p.0 == "word/document.xml").unwrap().1;
    let total = document.find("(Total for Question ").unwrap();
    let paragraph = &document[document[..total].rfind("<w:p>").unwrap()..total];
    assert!(paragraph.contains("<w:keepNext/>"), "{document}");
}

/// The rule of a trailer is an empty paragraph with a border in Word, in
/// both modes, below the trailer's space and kept with the line above it.
#[test]
fn a_trailer_of_only_a_rule_is_a_line_in_word() {
    let main = "#exam.question[\nA ball falls.\n\n#exam.part[Find its speed.]\n]\n\nAfter.\n";
    let sheet = "exam.question { template: none; numbering: \"1\"; trailer: rule(1pt); \
        trailer-position: below; }\n\
        exam.part { template: none; trailer: none; }\n\
        exam.question > trailer { space-before: 20pt; }\n";
    for mode in [folio::OfficeMode::MatchPdf, folio::OfficeMode::Editable] {
        let mut w = world(main, sheet);
        w.set_office_mode(mode);
        let compiled = folio::compile(&w, Target::Docx, None).unwrap();
        let parts = parts(&compiled.output.unwrap());
        let part = |name: &str| &parts.iter().find(|p| p.0 == name).unwrap().1;
        let document = part("word/document.xml");
        let from = document.find("Find its speed.").unwrap();
        let to = document.find("After.").unwrap();
        let between = &document[from..to];
        let line = match between.contains("w:val=\"Line\"") {
            true => {
                let styles = part("word/styles.xml");
                let at = styles.find("w:styleId=\"Line\"").unwrap();
                &styles[at..at + styles[at..].find("</w:style>").unwrap()]
            }
            false => between,
        };
        assert!(line.contains("<w:bottom w:val=\"single\""), "{document}");
        assert!(line.contains("w:before=\"400\""), "{line}");
        if mode == folio::OfficeMode::MatchPdf {
            let part = &document[document[..from].rfind("<w:p>").unwrap()..from];
            assert!(part.contains("<w:keepNext/>"), "{part}");
        }
    }
}

#[test]
fn every_block_takes_a_trailer_below_it() {
    let sheet = "list, math, raw, grid, figure { trailer: \"END\"; trailer-position: below; }";
    for (main, last) in [
        ("- One\n- Two\n", "Two"),
        ("$ x = 1 $\n", "1"),
        ("```\ncode\n```\n", "code"),
        ("#grid[\n| One | Two |\n]\n", "Two"),
        ("#figure[Body][Caption]\n", "Caption"),
    ] {
        let pages = texts(&world(main, sheet));
        let page = &pages[0];
        assert_eq!(page.last().map(String::as_str), Some("END"), "{page:?}");
        assert!(page[page.len() - 2].ends_with(last), "{page:?}");
    }
}

#[test]
fn the_part_trailer_styles_a_trailer_in_a_line_too() {
    let main = "#exam.question[\n#exam.part(marks: 1)[Find its speed.]\n]\n";
    let sizes = |sheet: &str| {
        let w = world(main, sheet);
        lines(&w);
        let pages = folio::pages(&w, Target::Pdf, None).unwrap().unwrap();
        let mut runs = Vec::new();
        walk(&pages.pages[0].fragment, Point::zero(), &mut runs);
        let marks = runs.iter().find(|(r, _)| r.text.contains("[1]")).unwrap();
        marks.0.size.to_pt()
    };
    assert_eq!(sizes(""), 10.0);
    assert_eq!(sizes("exam.part > trailer { font-size: 7pt; }"), 7.0);
}

/// The total is an ordinary paragraph after the question in both files,
/// under its rule in Word, and the export report leaves nothing out.
#[test]
fn a_total_is_a_paragraph_in_word_and_powerpoint() {
    let main = "#exam.question[\nA ball falls.\n\n#exam.part(marks: 3)[Find its speed.]\n]\n";
    let sheet = format!("{QUESTION}exam.question > trailer {{ border-top: 0.5pt solid; }}\n");
    let w = world(main, &sheet);
    for (target, name) in [
        (Target::Docx, "word/document.xml"),
        (Target::Pptx, "ppt/slides/slide1.xml"),
    ] {
        let compiled = folio::compile(&w, target, None).unwrap();
        let parts = parts(&compiled.output.unwrap());
        let xml = &parts.iter().find(|p| p.0 == name).unwrap().1;
        let total = xml
            .find("(Total for Question ")
            .unwrap_or_else(|| panic!("{xml}"));
        assert!(xml.find("Find its speed.").unwrap() < total);
        if target == Target::Docx {
            let paragraph = &xml[xml[..total].rfind("<w:p>").unwrap()..total];
            let styles = &parts.iter().find(|p| p.0 == "word/styles.xml").unwrap().1;
            assert!(
                paragraph.contains("<w:pBdr>") || styles.contains("<w:pBdr>"),
                "{paragraph}"
            );
        }
        let key = BuildKey {
            variant: None,
            version: None,
            target,
        };
        let reports = folio::export_report(&w, [key]).unwrap();
        let left = reports.iter().flat_map(|r| &r.items).filter(|item| {
            matches!(&item.item, ReportItem::Unsupported { property, .. } if property == "trailer")
        });
        assert_eq!(left.count(), 0);
    }
}

/// Word keeps the last line before a total with it: the last paragraph, or
/// the last row of a table, and a display formula.
#[test]
fn word_keeps_the_last_line_with_the_total() {
    let sheet = QUESTION.replace("field(total) \" marks", "\"3 marks");
    let sheet = format!("{sheet}.top {{ placement: top; }}\n");
    let kept = "<w:keepNext/>";
    for (body, first, last) in [
        (
            "Ball.\n\n#exam.part(marks: 3)[Find it.]",
            "Ball.",
            "Find it.",
        ),
        ("#grid[\n| One | Two |\n| Three | Four |\n]", "One", "Three"),
        ("Ball.\n\n$ x = 1 $", "Ball.", "<m:oMathPara "),
        // A float is not in the text.
        (
            "Ball.\n\nThen.\n\n#figure(class: \"top\", caption: [Path])[Drawn.]",
            "Ball.",
            "Then.",
        ),
    ] {
        let w = world(&format!("#exam.question[\n{body}\n]\n"), &sheet);
        let compiled = folio::compile(&w, Target::Docx, None).unwrap();
        let parts = parts(&compiled.output.unwrap());
        let document = &parts.iter().find(|p| p.0 == "word/document.xml").unwrap().1;
        let paragraph = |text: &str| {
            let at = document.find(text).unwrap_or_else(|| panic!("{document}"));
            &document[document[..at].rfind("<w:p>").unwrap()..at]
        };
        assert!(paragraph(last).contains(kept), "{body}: {document}");
        assert!(!paragraph(first).contains(kept), "{body}: {document}");
    }
}

/// On a slide the total keeps its space above, and its rule, which
/// PowerPoint has none of for a paragraph, is reported.
#[test]
fn a_total_on_a_slide_keeps_its_space() {
    let sheet = format!("{QUESTION}exam.question > trailer {{ border-top: 0.5pt solid; }}\n");
    let w = world("#exam.question(marks: 3)[Find its speed.]\n", &sheet);
    let compiled = folio::compile(&w, Target::Pptx, None).unwrap();
    let parts = parts(&compiled.output.unwrap());
    let slide = &parts
        .iter()
        .find(|p| p.0 == "ppt/slides/slide1.xml")
        .unwrap()
        .1;
    assert!(slide.contains("(Total for Question "), "{slide}");
    // It is the only space above a paragraph, so the master holds it.
    let master = &parts
        .iter()
        .find(|p| p.0 == "ppt/slideMasters/slideMaster1.xml")
        .unwrap()
        .1;
    assert!(!slide.contains("<a:spcBef>"), "{slide}");
    assert!(
        master.contains("<a:spcBef><a:spcPts val=\"600\"/>"),
        "{master}"
    );
    let key = BuildKey {
        variant: None,
        version: None,
        target: Target::Pptx,
    };
    let reports = folio::export_report(&w, [key]).unwrap();
    assert!(reports.iter().flat_map(|r| &r.items).any(|item| {
        matches!(&item.item, ReportItem::Unsupported { property, .. } if property == "border")
    }));
}

/// A table shown as a space takes the room of the trailer below it too.
#[test]
fn a_hidden_table_keeps_the_room_of_its_trailer() {
    let main = "Before.\n\n#grid[\n| One | Two |\n| Three | Four |\n]\n\nAfter.\n";
    let sheet = "grid { trailer: \"END\"; trailer-position: below; }\n";
    let after = |sheet: &str| lines(&world(main, sheet))[0].last().unwrap().clone();
    let shown = after(sheet);
    assert_eq!(shown.0, "After.");
    assert_eq!(after(&format!("{sheet}grid {{ display: hidden; }}")), shown);
    assert_eq!(after(&format!("{sheet}grid {{ display: space; }}")), shown);
    let bare = after("grid { display: hidden; }");
    assert!(bare.2 < shown.2, "{bare:?}");
}

/// Layout moves a table placed at the top of the page, so a trailer below
/// it would stay behind: it is left out, with a warning.
#[test]
fn a_table_placed_out_of_the_text_has_no_trailer_below_it() {
    let main = "Before.\n\n#grid[\n| One | Two |\n]\n\nAfter.\n";
    let sheet = "grid { placement: top; trailer: \"END\"; trailer-position: below; }";
    let w = world(main, sheet);
    let compiled = folio::compile(&w, Target::Pdf, None).unwrap();
    let messages: Vec<_> = (compiled.diagnostics.iter())
        .map(|d| d.message.to_string())
        .collect();
    assert_eq!(
        messages,
        ["the trailer below this `grid` is not set, as the `grid` is placed out of the text"]
    );
}

/// A placeholder in place of a trailer in a line stays in the line.
#[test]
fn a_placeholder_for_a_trailer_stays_in_its_line() {
    let main = "#exam.question[\n#exam.part(marks: 1)[Find its speed.]\n\nMore.\n]\n";
    let sheet = "exam.part > trailer { display: placeholder(\"[ ]\"); }";
    let page = &texts(&world(main, sheet))[0];
    assert!(
        page.iter()
            .any(|l| l.contains("Find its speed.") && l.contains("[ ]")),
        "{page:?}"
    );
}

/// Word's outline lists the heading, not the trailer below it.
#[test]
fn a_trailer_below_a_heading_is_no_heading_in_word() {
    let sheet = "heading { trailer: \"(10 minutes)\"; trailer-position: below; }";
    let w = world("= Forces\n\nText.\n", sheet);
    let compiled = folio::compile(&w, Target::Docx, None).unwrap();
    let parts = parts(&compiled.output.unwrap());
    let document = &parts.iter().find(|p| p.0 == "word/document.xml").unwrap().1;
    let headings = document.matches("w:pStyle w:val=\"Heading").count();
    assert_eq!(headings, 1, "{document}");
    assert!(document.contains("(10 minutes)"));
}
