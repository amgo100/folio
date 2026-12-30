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
}

/// Nor where the question holds nothing above them.
#[test]
fn a_total_alone_keeps_with_its_rule() {
    let sheet = "exam.question { template: none; marker: none; trailer: \"Total\" rule(1pt); \
        trailer-position: below; }";
    for before in 4..12 {
        let main = format!("{}#exam.question[]\n", "Line.\n\n".repeat(before));
        let w = world(&main, sheet);
        let pages: Pages = folio::pages(&w, Target::Pdf, None).unwrap().unwrap();
        let texts = texts(&w);
        for (page, text) in pages.pages.iter().zip(&texts) {
            let mut rule = false;
            see(&page.fragment, Point::zero(), &mut |_, item| {
                rule |= matches!(item, FragmentItem::Shape { .. });
            });
            let total = text.iter().any(|t| t == "Total");
            assert_eq!(rule, total, "{before}: {texts:?}");
        }
    }
}

/// The paragraphs of a Word file: the text of each, its spaces above and
/// below in twentieths of a point, whether it keeps with the next, and
/// whether a rule is below it, its style's formatting included.
fn word(w: &World) -> Vec<(String, u32, u32, bool, bool)> {
    let compiled = folio::compile(w, Target::Docx, None).unwrap();
    let parts = parts(&compiled.output.unwrap());
    let part = |name: &str| &parts.iter().find(|p| p.0 == name).unwrap().1;
    let styles = part("word/styles.xml");
    let named = |name: &str| {
        let at = styles.find(&format!("w:styleId=\"{name}\"")).unwrap();
        &styles[at..at + styles[at..].find("</w:style>").unwrap()]
    };
    let attribute = |xml: &str, name: &str| {
        let at = xml.find(name)? + name.len();
        Some(xml[at..at + xml[at..].find('"')?].to_owned())
    };
    let document = part("word/document.xml");
    let of = |xml: &str| {
        // Its own formatting, then its style's and those that is based on.
        let xml = &xml[..xml.find("</w:p>").unwrap()];
        let mut from = vec![xml];
        let own = attribute(xml, "<w:pStyle w:val=\"");
        let mut style = Some(own.unwrap_or("Normal".into()));
        while let Some(name) = style {
            let found = named(&name);
            from.push(found);
            style = attribute(found, "<w:basedOn w:val=\"");
        }
        let space = |name| {
            let found = from.iter().find_map(|xml| attribute(xml, name));
            found.map_or(0, |v| v.parse().unwrap())
        };
        let keep = (from.iter()).find_map(|xml| match xml {
            xml if xml.contains("<w:keepNext/>") => Some(true),
            xml if xml.contains("<w:keepNext w:val=") => Some(false),
            _ => None,
        });
        let rule = (from.iter()).find_map(|xml| {
            let at = xml.find("<w:bottom w:val=\"")?;
            Some(!xml[at..].starts_with("<w:bottom w:val=\"nil"))
        });
        let text = xml.split("<w:t xml:space=\"preserve\">").skip(1);
        let text = text.map(|t| &t[..t.find('<').unwrap()]).collect::<String>();
        (
            text.replace('\u{a0}', " "),
            space("w:before=\""),
            space("w:after=\""),
            keep == Some(true),
            rule == Some(true),
        )
    };
    document.split("<w:p>").skip(1).map(of).collect()
}

const MODES: [folio::OfficeMode; 2] = [folio::OfficeMode::MatchPdf, folio::OfficeMode::Editable];

/// The rule of a trailer is an empty paragraph with a border in Word, in
/// both modes. It has the spaces of the blocks it starts or ends, which the
/// paragraph beside it then has not, and stands with what is above it.
#[test]
fn a_rule_of_a_trailer_is_a_line_in_word() {
    for (trailer, rows) in [
        ("rule(1pt)", vec![("", 400, 800, true)]),
        ("stack(rule(1pt))", vec![("", 400, 800, true)]),
        (
            "\"(Total)\" rule(1pt)",
            vec![("(Total)", 400, 0, false), ("", 100, 800, true)],
        ),
        (
            "rule(1pt) \"(Total)\"",
            vec![("", 400, 100, true), ("(Total)", 0, 800, false)],
        ),
    ] {
        let sheet = format!(
            "doc {{ space-before: 0pt; space-after: 0pt; }}\n\
             exam.question {{ template: none; numbering: \"1\"; trailer: {trailer}; \
             trailer-position: below; space-after: 40pt; }}\n\
             exam.part {{ template: none; trailer: none; space-after: 3pt; }}\n\
             exam.question > trailer {{ align: end; space-before: 20pt; }}\n\
             exam.question > trailer rule {{ space-before: 5pt; space-after: 5pt; }}\n"
        );
        for mode in MODES {
            let mut w = world(&format!("{MARKED}\nAfter.\n"), &sheet);
            w.set_office_mode(mode);
            let all = word(&w);
            let context = format!("{trailer} {mode:?}: {all:?}");
            let from = all.iter().position(|p| p.0.contains("Find it.")).unwrap();
            assert!(all[from].3, "{context}");
            for (at, row) in rows.iter().enumerate() {
                let found = &all[from + 1 + at];
                assert_eq!(
                    (found.0.as_str(), found.1, found.2, found.4),
                    *row,
                    "{context}"
                );
                // All but the last keep with the next.
                assert_eq!(found.3, at + 1 < rows.len(), "{context}");
            }
            assert_eq!(all[from + 1 + rows.len()].0, "After.", "{context}");
        }
    }
}

/// The rule takes what its place gives any paragraph: the page break before
/// its element, and the element's keep with the text after it.
#[test]
fn a_rule_of_a_trailer_takes_breaks_and_keeps_in_word() {
    let below = "trailer: rule(1pt); trailer-position: below;";
    for mode in MODES {
        let mut w = world("= Forces\n\nText.\n", &format!("heading {{ {below} }}"));
        w.set_office_mode(mode);
        let all = word(&w);
        assert!(all[1].4 && all[0].3 && all[1].3, "{mode:?}: {all:?}");

        let sheet = format!(
            "exam.question {{ template: none; marker: none; break-before: page; {below} }}"
        );
        let mut w = world("Before.\n\n#exam.question[]\n\nAfter.\n", &sheet);
        w.set_office_mode(mode);
        let compiled = folio::compile(&w, Target::Docx, None).unwrap();
        let parts = parts(&compiled.output.unwrap());
        let document = &parts.iter().find(|p| p.0 == "word/document.xml").unwrap().1;
        let paragraphs: Vec<_> = document.split("<w:p>").skip(1).collect();
        assert_eq!(paragraphs.len(), 3, "{document}");
        assert!(!paragraphs[2].contains("pageBreakBefore"), "{document}");
        assert!(
            paragraphs[1].contains("pageBreakBefore") || mode == folio::OfficeMode::MatchPdf,
            "{document}"
        );
    }
}

/// A rule that draws nothing takes no spaces from the text above it.
#[test]
fn a_rule_without_a_stroke_leaves_the_spaces_in_word() {
    let sheet = "exam.question { template: none; space-after: 40pt; trailer: \"Total\" rule(1pt); \
        trailer-position: below; }\nexam.question > trailer rule { border-top: none !important; }";
    let sheet = sheet
        .replace("rule(1pt)", "rule()")
        .replace(" !important", "");
    for mode in MODES {
        let mut w = world(&format!("{MARKED}\nAfter.\n"), &sheet);
        w.set_office_mode(mode);
        let all = word(&w);
        let total = all.iter().position(|p| p.0 == "Total").unwrap();
        assert_eq!(all[total].2, 800, "{mode:?}: {all:?}");
        assert_eq!(all[total + 1].0, "After.", "{mode:?}: {all:?}");
    }
}

/// A trailer that ends with a table does not hold it to what follows.
#[test]
fn a_table_that_ends_a_trailer_is_not_kept_with_the_next_in_word() {
    let sheet = "figure { trailer: grid(\"Total\", \"3\", columns: 1fr 1fr); \
        trailer-position: below; }";
    for mode in MODES {
        let mut w = world("#figure[Body][Caption]\n\nAfter.\n", sheet);
        w.set_office_mode(mode);
        let all = word(&w);
        for cell in ["Total", "3"] {
            let at = all.iter().position(|p| p.0 == cell).unwrap();
            assert!(!all[at].3, "{mode:?}: {all:?}");
        }
    }
}

/// So is one in the cell of a row or grid of the trailer.
#[test]
fn a_rule_in_a_grid_of_a_trailer_is_a_line_in_word() {
    let sheet = "exam.question { template: none; trailer-position: below; \
        trailer: grid(\"Total\", rule(1pt), columns: 1fr); }";
    for mode in MODES {
        let mut w = world(MARKED, sheet);
        w.set_office_mode(mode);
        let all = word(&w);
        let rule = all.iter().find(|p| p.0.is_empty() && p.4);
        assert!(rule.is_some(), "{mode:?}: {all:?}");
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
