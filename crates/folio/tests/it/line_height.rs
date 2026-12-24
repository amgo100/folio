//! `line-height` (SPEC §7.2, D-2052-1): lines a set distance apart, closer
//! than the font's own height too.

use std::io::{Cursor, Read};

use folio::{Fragment, FragmentItem, Name, Pages, Target, World};

const STYLE: &str = "page { page-size: (100mm, 200mm); margin-inner: 10mm; margin-outer: 10mm; }\n\
                     doc { font: \"Source Serif 4\"; font-size: 20pt; hyphenate: false; }\n\
                     paragraph { space-before: 0pt; space-after: 0pt; }\n";

/// Three lines, by forced breaks.
const LINES: &str = "One\\\nTwo\\\nThree\n";

fn world(target: &str, style: &str, text: &str) -> World {
    let manifest = format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n[components]\nmulticol = {{}}\nunits = {{}}\n\n\
         [variants.notes]\ntargets = [\"{target}\"]\n"
    );
    let mut world = World::new(&manifest).unwrap();
    world
        .set_source("styles/main.fsty", &format!("{STYLE}{style}"))
        .unwrap();
    let elements = "#element card() { kind: block\n body: blocks }\n\n";
    world
        .set_source("main.fol", &format!("{elements}{text}"))
        .unwrap();
    world
}

fn notes() -> Name {
    Name::new("notes").unwrap()
}

#[track_caller]
fn pages(style: &str, text: &str) -> Pages {
    folio::pages(&world("pdf", style, text), Target::Pdf, Some(&notes()))
        .unwrap()
        .unwrap()
}

/// How far below the top of the first page the baseline of the first text
/// that holds `word` stands.
#[track_caller]
fn baseline(pages: &Pages, word: &str) -> f64 {
    fn walk(fragment: &Fragment, y: f64, word: &str) -> Option<f64> {
        fragment.items.iter().find_map(|(pos, item)| {
            let y = y + pos.y.to_pt();
            match item {
                FragmentItem::Group(group) => walk(group, y, word),
                FragmentItem::Text(run) if run.text.contains(word) => Some(y),
                _ => None,
            }
        })
    }
    walk(&pages.pages[0].fragment, 0.0, word).unwrap_or_else(|| panic!("no {word:?}"))
}

#[track_caller]
fn apart(style: &str, text: &str, above: &str, below: &str) -> f64 {
    let pages = pages(style, text);
    baseline(&pages, below) - baseline(&pages, above)
}

#[track_caller]
fn near(a: f64, b: f64) {
    assert!((a - b).abs() < 0.01, "{a} is not {b}");
}

/// Source Serif 4 reaches 1.036 em above the baseline and 0.335 em below.
const FONT: (f64, f64) = (1.036, 0.335);

#[test]
fn lines_stand_the_height_apart() {
    for (value, pt) in [
        ("1.1", 22.0),
        ("1", 20.0),
        ("1.6", 32.0),
        ("23pt", 23.0),
        ("1.25em", 25.0),
    ] {
        let style = format!("doc {{ line-height: {value}; }}\n");
        near(apart(&style, LINES, "One", "Two"), pt);
        near(apart(&style, LINES, "Two", "Three"), pt);
        // Paragraphs without space between them too.
        near(apart(&style, "One\n\nTwo\n", "One", "Two"), pt);
    }
}

#[test]
fn auto_is_the_font_s_height_and_leading() {
    let style = "doc { leading: 3pt; line-height: 1; }\nparagraph { line-height: auto; }\n";
    near(
        apart(style, LINES, "One", "Two"),
        20.0 * (FONT.0 + FONT.1) + 3.0,
    );
}

#[test]
fn a_number_goes_by_each_element_s_font_size() {
    let by = |value| {
        let style = format!("doc {{ line-height: {value}; }}\n.big {{ font-size: 40pt; }}\n");
        apart(
            &style,
            &format!("#card(class: \"big\")[{LINES}]"),
            "One",
            "Two",
        )
    };
    near(by("1.1"), 44.0);
    near(by("30pt"), 30.0);
}

#[test]
fn another_face_or_smaller_text_keeps_the_distance() {
    let style = "doc { line-height: 1.1; }\n.small { font-size: 10pt; }\n\
                 .other { font: \"New Computer Modern\"; }\n";
    let text = "One\\\nTwo #styled(class: \"other\")[other] *bold*\\\n\
                #styled(class: \"small\")[Three]\n";
    near(apart(style, text, "One", "Two"), 22.0);
    near(apart(style, text, "Two", "Three"), 22.0);
}

#[test]
fn a_note_s_marker_does_not_move_its_line() {
    let style = "doc { line-height: 1.1; }\n";
    near(
        apart(style, "One\\\nTwo#footnote[Note.]\\\nThree\n", "One", "Two"),
        22.0,
    );
}

#[test]
fn larger_text_and_tall_formulas_make_their_line_taller() {
    let style = "doc { line-height: 1.1; }\n.big { font-size: 40pt; }\n";
    let larger = "One\\\nTwo #styled(class: \"big\")[big]\\\nThree\n";
    // 0.1 more each side of the larger text's own line.
    let up = 1.1 * FONT.0 / (FONT.0 + FONT.1);
    near(apart(style, larger, "One", "Two"), 22.0 + 20.0 * up);
    // Lines further apart than the font is tall too.
    let loose = "doc { line-height: 1.6; }\n.big { font-size: 40pt; }\n";
    let both = "#styled(class: \"big\")[One]\\\n#styled(class: \"big\")[Two]\\\nThree\n";
    near(apart(loose, both, "One", "Two"), 64.0);
    // A letter fits in the line; a fraction does not, and keeps clear.
    near(
        apart(style, "One\\\nTwo $x$\\\nThree\n", "One", "Two"),
        22.0,
    );
    let fraction = "One\\\nTwo $a / (b / c)$\\\nThree\n";
    assert!(apart(style, fraction, "Two", "Three") > 24.0);
}

/// The boxes of the blocks with a background: their tops and heights.
fn boxes(pages: &Pages) -> Vec<(f64, f64)> {
    fn walk(fragment: &Fragment, y: f64, out: &mut Vec<(f64, f64)>) {
        for (pos, item) in &fragment.items {
            if let FragmentItem::Group(group) = item {
                let y = y + pos.y.to_pt();
                if matches!(group.items.first(), Some((_, FragmentItem::Shape { .. }))) {
                    out.push((y, group.size.height.to_pt()));
                }
                walk(group, y, out);
            }
        }
    }
    let mut out = vec![];
    walk(&pages.pages[0].fragment, 0.0, &mut out);
    out
}

#[test]
fn a_box_is_as_tall_as_its_lines_and_holds_their_letters() {
    let style = "doc { line-height: 1.1; }\ncard { background: #eeeeee; }\n";
    let pages = pages(style, &format!("#card[{LINES}]"));
    let (top, height) = boxes(&pages)[0];
    near(height, 66.0);
    // Descenders of Source Serif 4 reach about 0.24 em.
    let below = top + height - baseline(&pages, "Three");
    assert!(below > 0.24 * 20.0, "{below}");
    assert!(baseline(&pages, "One") - top > 0.75 * 20.0);
}

#[test]
fn lines_on_a_grid_stay_on_it() {
    let grid = "page { baseline-grid: 24pt; }\n";
    let style = format!("{grid}doc {{ line-height: 1.1; }}\n");
    near(apart(&style, LINES, "One", "Two"), 24.0);
    // The font alone is too tall for one grid line.
    near(apart(grid, LINES, "One", "Two"), 48.0);
}

#[test]
fn a_column_set_balances_tight_lines() {
    let style = "doc { line-height: 1; }\ncard { columns: 2; }\n";
    let pages = pages(style, "#card[A1\\\nA2\\\nA3\\\nB1\\\nB2\\\nB3]\n");
    near(baseline(&pages, "A1"), baseline(&pages, "B1"));
    near(baseline(&pages, "A3") - baseline(&pages, "A1"), 40.0);
}

/// Answers over ruled lines stand on the rules, as without a line height.
#[test]
fn answers_over_rules_keep_their_place() {
    let style = "card { rule-lines: 4; rule-spacing: 24pt; rule-stroke: 0.5pt solid black; \
                 display: overlay; }\n";
    let text = format!("Before.\n\n#card[{LINES}]\n");
    let plain = apart(style, &text, "One", "Three");
    let tight = apart(
        &format!("{style}card {{ line-height: 1; }}\n"),
        &text,
        "One",
        "Three",
    );
    near(plain, 48.0);
    near(tight, plain);
}

/// A larger word on one line does not move the lines after it further down.
#[test]
fn a_larger_word_over_rules_takes_its_own_line_s_room() {
    let style = "doc { font-size: 10pt; }\n.big { font-size: 30pt; }\n\
                 card { rule-lines: 6; rule-spacing: 24pt; rule-stroke: 0.5pt solid black; \
                 display: overlay; }\n";
    let text = "#card[One #styled(class: \"big\")[big]\\\nTwo\\\nThree]\n";
    near(apart(style, text, "Two", "Three"), 24.0);
    let tight = format!("{style}card {{ line-height: 1.1; }}\n");
    near(apart(&tight, text, "Two", "Three"), 24.0);
}

#[test]
fn a_line_height_is_positive() {
    for value in ["0", "-1", "0pt", "1em - 2pt", "auto 1"] {
        let world = world("pdf", &format!("doc {{ line-height: {value}; }}\n"), LINES);
        let compiled = folio::compile(&world, Target::Pdf, Some(&notes())).unwrap();
        assert!(!compiled.diagnostics.is_empty(), "{value}");
    }
}

/// The parts `names` of the Office file of `target`.
#[track_caller]
fn parts<const N: usize>(target: Target, style: &str, text: &str, names: [&str; N]) -> [String; N] {
    let name = if target == Target::Docx {
        "docx"
    } else {
        "pptx"
    };
    let world = world(name, style, text);
    let compiled = folio::compile(&world, target, Some(&notes())).unwrap();
    assert!(!compiled.has_errors(), "{:?}", compiled.diagnostics);
    let build = folio::BuildKey {
        target,
        variant: Some(notes()),
        version: None,
    };
    // The file takes it, so nothing says it is left out.
    let reports = folio::export_report(&world, [build]).unwrap();
    assert!(!format!("{:?}", reports[0].items).contains("line-height"));
    let bytes = compiled.output.unwrap();
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    names.map(|name| {
        let mut text = String::new();
        let mut part = archive.by_name(name).unwrap();
        part.read_to_string(&mut text).unwrap();
        text
    })
}

/// The document and the styles of a Word file.
#[track_caller]
fn word(style: &str, text: &str) -> [String; 2] {
    let names = ["word/document.xml", "word/styles.xml"];
    parts(Target::Docx, style, text, names)
}

/// The height of the lines of the paragraph with `text` and its rule, by its
/// own formatting or that of the nearest of its styles that says one.
#[track_caller]
fn word_line([document, styles]: &[String; 2], text: &str) -> (u32, String) {
    fn line(xml: &str) -> Option<(u32, String)> {
        let value = |name: &str| {
            let rest = xml.split_once(name)?.1;
            Some(rest[..rest.find('"')?].to_owned())
        };
        Some((value("w:line=\"")?.parse().ok()?, value("w:lineRule=\"")?))
    }
    let at = (document.find(text)).unwrap_or_else(|| panic!("{text}: {document}"));
    let start = document[..at].rfind("<w:p>").unwrap();
    let paragraph = document[start..].strip_prefix("<w:p><w:pPr>");
    let paragraph = paragraph.map_or("", |own| own.split_once("</w:pPr>").unwrap().0);
    let named = |xml: &str, name: &str| {
        let rest = xml.split_once(&format!("<w:{name} w:val=\""))?.1;
        Some(rest[..rest.find('"')?].to_owned())
    };
    let mut found = line(paragraph);
    let mut id = Some(named(paragraph, "pStyle").unwrap_or("Normal".into()));
    while let (None, Some(name)) = (&found, id) {
        let at = styles.find(&format!("w:styleId=\"{name}\"")).unwrap();
        let end = at + styles[at..].find("</w:style>").unwrap();
        found = line(&styles[at..end]);
        id = named(&styles[at..end], "basedOn");
    }
    let defaults = styles.split_once("</w:docDefaults>").unwrap().0;
    (found.or_else(|| line(defaults))).unwrap_or_else(|| panic!("no line height: {text}"))
}

#[test]
fn word_sets_exact_lines() {
    let exact = |pt: u32| (pt * 20, "exact".to_owned());
    for (value, pt) in [("1.1", 22), ("18pt", 18), ("2", 40)] {
        let file = word(&format!("doc {{ line-height: {value}; }}\n"), LINES);
        assert_eq!(word_line(&file, "One"), exact(pt), "{value}");
    }
    // A number is of each element's own size.
    let style = "doc { line-height: 1.1; }\nheading { font-size: 30pt; }\n";
    let file = word(style, "= Title\n\nText.\n");
    assert_eq!(word_line(&file, "Title"), exact(33));
    assert_eq!(word_line(&file, "Text."), exact(22));
    // One element alone.
    let style = "heading { font-size: 30pt; line-height: 1; }\n";
    let file = word(style, "= Title\n\nText.\n");
    assert_eq!(word_line(&file, "Title"), exact(30));
    assert_eq!(word_line(&file, "Text.").1, "atLeast");
}

/// An exact line would cut off a formula, a picture or larger text.
#[test]
fn word_lines_grow_with_what_they_hold() {
    let style =
        "doc { line-height: 1.1; }\n.big { font-size: 40pt; }\n.small { font-size: 9pt; }\n";
    for (text, rule) in [
        ("Start $x^2$ end.", "atLeast"),
        ("Start $frac(1, 2)$ end.", "atLeast"),
        ("Start #image(\"none.png\", alt: \"A box\") end.", "atLeast"),
        ("Start #styled(class: \"big\")[big] end.", "atLeast"),
        ("Start #styled(class: \"small\")[small] end.", "exact"),
        ("Start *bold* and a note.#footnote[Under it.]", "exact"),
    ] {
        let file = word(style, &format!("{text}\n\nOther.\n"));
        assert_eq!(word_line(&file, "Start"), (440, rule.to_owned()), "{text}");
        assert_eq!(word_line(&file, "Other."), (440, "exact".to_owned()));
        // Nothing that says no height of its own is cut off.
        let defaults = file[1].split_once("</w:docDefaults>").unwrap().0;
        assert!(defaults.contains("w:lineRule=\"atLeast\""), "{defaults}");
    }
}

/// The main style is that of text alone, also where most paragraphs hold
/// more, whose style is a variant of it.
#[test]
fn a_paragraph_with_a_formula_takes_a_variant() {
    let text = "Plain.\n\nOne $x$.\n\nTwo $x$.\n\nThree $x$.\n";
    let file = word("doc { line-height: 1.1; }\n", text);
    assert_eq!(word_line(&file, "Plain."), (440, "exact".to_owned()));
    assert_eq!(word_line(&file, "Three"), (440, "atLeast".to_owned()));
    let normal = file[1].split_once("w:styleId=\"Normal\"").unwrap().1;
    let normal = normal.split_once("</w:style>").unwrap().0;
    assert!(normal.contains("w:lineRule=\"exact\""), "{normal}");
}

/// In a frame and in a cell too, where lines without it are a multiple of
/// single spacing or share what they have beyond their text.
#[test]
fn word_sets_exact_lines_in_boxes() {
    let style = "doc { leading: 8pt; }\ncard { line-height: 1.1; padding: 6pt; \
                 border: 1pt solid #000000; background: #eeeeee; }\ngrid { line-height: 1.1; }\n";
    let grid = "#grid[\n| Cell | Other |\n]\n";
    let file = word(style, &format!("#card[Framed]\n\n{grid}\nAfter.\n"));
    for text in ["Framed", "Cell"] {
        assert_eq!(word_line(&file, text), (440, "exact".to_owned()), "{text}");
    }
    assert_eq!(word_line(&file, "After.").1, "atLeast");
}

/// So does one that starts with a run-in heading of larger text, or of a
/// formula: Word draws the two on one line.
#[test]
fn a_run_in_heading_grows_the_line_it_starts() {
    let style = |size: &str| {
        format!("doc {{ line-height: 1.1; }}\nheading {{ display: run-in; font-size: {size}; }}\n")
    };
    let rule = |size: &str, heading: &str| {
        let file = word(&style(size), &format!("= {heading}\n\nBelow.\n"));
        ["Lead", "Below."].map(|text| word_line(&file, text).1)
    };
    assert_eq!(rule("20pt", "Lead"), ["exact", "exact"]);
    assert_eq!(rule("30pt", "Lead"), ["atLeast", "atLeast"]);
    assert_eq!(rule("20pt", "Lead $frac(1, 2)$"), ["atLeast", "atLeast"]);
}

/// Raised and lowered text no larger than its paragraph's reaches out of a
/// tight line.
#[test]
fn raised_text_grows_a_tight_line() {
    let rule = |shift: &str| {
        let style = format!("doc {{ line-height: 0.9; }}\n.up {{ baseline-shift: {shift}; }}\n");
        let file = word(&style, "Some #styled(class: \"up\")[text] here.\n");
        word_line(&file, "Some ").1
    };
    assert_eq!(rule("0pt"), "exact");
    assert_eq!(rule("0.3em"), "atLeast");
    assert_eq!(rule("-0.1em"), "exact");
    assert_eq!(rule("-0.35em"), "atLeast");
}

/// A quantity alone is written as text, which grows its line as other text
/// does where it is larger.
#[test]
fn a_larger_quantity_grows_its_line() {
    let rule = |size: &str| {
        let style = format!("doc {{ line-height: 1.1; }}\n.big {{ font-size: {size}; }}\n");
        let text = "Speed #styled(class: \"big\")[$qty(5, \"m\")$] here.\n";
        word_line(&word(&style, text), "Speed ").1
    };
    assert_eq!(rule("20pt"), "exact");
    assert_eq!(rule("40pt"), "atLeast");
}

/// The space inside a card's frame at its top and foot, in points, 0 where
/// it has no side there.
#[track_caller]
fn frame_spaces(style: &str, body: &str) -> [u32; 2] {
    let file = word(style, body);
    let styles = &file[1];
    ["top", "bottom"].map(|side| {
        let (_, rest) = styles.split_once(&format!("<w:{side} ")).unwrap();
        let side = &rest[..rest.find("/>").unwrap()];
        let space = side.split_once("w:space=\"").map(|(_, space)| space);
        space.map_or(0, |s| s[..s.find('"').unwrap()].parse().unwrap())
    })
}

/// Word sets the text of an exact line four fifths down it, which is lower
/// than Folio does: a frame has that much less above its text and more below
/// it, and is as high as the PDF's.
#[test]
fn exact_lines_leave_a_frame_as_high() {
    let spaces = |value: &str, padding: &str| {
        let style = format!(
            "doc {{ leading: 8pt; line-height: {value}; }}\ncard {{ padding: {padding}; \
             border: 1pt solid #000000; background: #eeeeee; }}\n"
        );
        frame_spaces(&style, "#card[Framed]\n")
    };
    // 8 pt of padding on each side.
    for value in ["1", "1.2", "1.5", "2"] {
        let [top, bottom] = spaces(value, "8pt");
        assert_eq!(top + bottom, 16, "{value}: {top}, {bottom}");
        assert!(top <= bottom, "{value}: {top}, {bottom}");
    }
    let [top, bottom] = spaces("2", "8pt");
    assert!(bottom - top >= 6, "{top}, {bottom}");
    // No more below than comes off above.
    assert_eq!(spaces("2", "0pt"), [0, 0]);
    assert_eq!(spaces("2", "2pt"), [0, 4]);
}

/// Word shades each line of a filled frame over the tails of the line above,
/// where they reach out of it: such text is raised in its lines by as much.
/// Text without a fill, and that of lines with room for them, is not.
#[test]
fn a_fill_leaves_the_tails_of_tight_lines() {
    let raised = |height: &str, card: &str| {
        let style = format!("card {{ padding: 8pt; line-height: {height}; {card} }}\n");
        let file = word(&style, "Before.\n\n#card[Gypsy\\\nquay]\n");
        assert!(!file[0].contains("<w:position"), "{}", file[0]);
        let (_, rest) = file[1].split_once("<w:position w:val=\"")?;
        rest[..rest.find('"')?].parse::<u32>().ok()
    };
    let fill = "background: #eeeeee;";
    // Tails of about a quarter of 20 pt, of which a fifth of the line holds
    // 4 pt and 3.6 pt.
    assert_eq!(raised("1", fill), Some(2));
    assert_eq!(raised("0.9", fill), Some(3));
    assert_eq!(raised("1.3", fill), None);
    assert_eq!(raised("1", "border: 1pt solid #000000;"), None);
    assert_eq!(raised("auto", fill), None);
}

/// Text on lines that grow is not raised by a variant of a style whose text
/// is.
#[test]
fn a_variant_of_a_raised_style_is_level() {
    let style =
        "card { padding: 8pt; line-height: 1; background: #eeeeee; export-name: \"Card\"; }\n";
    let text = "#card[One]\n\n#card[Two]\n\n#card[Three $x$]\n";
    let [document, styles] = word(style, text);
    let position = |text: &str| {
        let at = document.find(text).unwrap();
        let (_, id) = document[..at].rsplit_once("<w:pStyle w:val=\"").unwrap();
        let id = &id[..id.find('"').unwrap()];
        let (_, rest) = styles.split_once(&format!("w:styleId=\"{id}\"")).unwrap();
        let rest = &rest[..rest.find("</w:style>").unwrap()];
        let (_, value) = rest.split_once("<w:position w:val=\"").unwrap();
        value[..value.find('"').unwrap()].to_owned()
    };
    assert_eq!(["One", "Three"].map(position), ["2", "0"]);
}

/// A fill whose own padding is too small for a side keeps the space of the
/// paragraphs in it.
#[test]
fn exact_lines_keep_the_space_in_a_fill() {
    let style = "doc { leading: 8pt; line-height: 2; }\n\
                 card { padding: 0.5pt; background: #eeeeee; }\n\
                 card paragraph { space-before: 12pt; space-after: 12pt; }\n";
    let [top, bottom] = frame_spaces(style, "#card[Framed\n\nAgain]\n");
    assert!(top >= 6, "{top}, {bottom}");
    assert!((24..=26).contains(&(top + bottom)), "{top}, {bottom}");
}

/// A page's number larger than its footer is not cut off.
#[test]
fn a_larger_page_number_grows_its_footer() {
    let names = ["word/footer1.xml", "word/styles.xml"];
    let style = |size: &str| {
        format!(
            "doc {{ line-height: 1.1; }}\n\
             page footer end {{ content: page-number(); font-size: {size}; }}\n"
        )
    };
    let raised = "10pt; baseline-shift: 4pt";
    for (size, rule) in [("30pt", "atLeast"), ("10pt", "exact"), (raised, "atLeast")] {
        let [footer, styles] = parts(Target::Docx, &style(size), "Text.\n", names);
        let at = footer.find("PAGE").unwrap();
        let text = &footer[at..at + 4];
        assert_eq!(word_line(&[footer.clone(), styles], text).1, rule, "{size}");
    }
}

/// The lines of the paragraph with `text` on the first slide, as a share of
/// PowerPoint's single spacing in thousandths of a percent: its own, or its
/// master's.
#[track_caller]
fn slide_lines(style: &str, text: &str, of: &str, master_style: &str) -> u32 {
    let layout = "slide-layout \"Text\" { title: area(5%, 5%, 90%, 15%); \
                  body: area(5%, 24%, 90%, 68%); }\nslide { slide-layout: \"Text\"; }\n\
                  heading { slide-role: title; }\n";
    let style = &format!("{layout}{style}");
    let names = ["ppt/slides/slide1.xml", "ppt/slideMasters/slideMaster1.xml"];
    let [slide, master] = parts(Target::Pptx, style, text, names);
    let percent = |xml: &str| -> Option<u32> {
        let rest = xml.split_once("<a:spcPct val=\"")?.1;
        rest[..rest.find('"')?].parse().ok()
    };
    let at = (slide.find(of)).unwrap_or_else(|| panic!("{of}: {slide}"));
    let paragraph = &slide[slide[..at].rfind("<a:p>").unwrap()..at];
    let (_, own) = master.split_once(&format!("<p:{master_style}>")).unwrap();
    let own = own.split_once(&format!("</p:{master_style}>")).unwrap().0;
    let spacing = |xml: &str| percent(xml.split_once("<a:lnSpc>")?.1);
    spacing(paragraph)
        .or_else(|| spacing(own))
        .unwrap_or(100_000)
}

/// PowerPoint's single spacing is 1.2 times the font size.
#[test]
fn powerpoint_sets_a_percentage() {
    let text = "#slide[\n= A title\n\nOne\\\nTwo\\\nThree]\n";
    for (value, percent) in [("1.08", 90_000), ("1.2", 100_000), ("1.5", 125_000)] {
        let style = format!("doc {{ line-height: {value}; }}\n");
        assert_eq!(slide_lines(&style, text, "One", "bodyStyle"), percent);
        assert_eq!(slide_lines(&style, text, "A title", "titleStyle"), percent);
    }
    // 21 pt of the 24 pt that 20 pt text has.
    let style = "paragraph { line-height: 21pt; }\n";
    assert_eq!(slide_lines(style, text, "One", "bodyStyle"), 87_500);
    // A title alone, the body as it was.
    let style = "heading { line-height: 0.96; }\n";
    assert_eq!(slide_lines(style, text, "A title", "titleStyle"), 80_000);
    let plain = slide_lines("", text, "One", "bodyStyle");
    assert_eq!(slide_lines(style, text, "One", "bodyStyle"), plain);
}
