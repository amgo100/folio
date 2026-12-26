//! Hidden content, answer space and the baseline grid in DOCX builds
//! (SPEC §6.3, §7.3, §11.2): ruled lines as paragraphs of their height,
//! each with its rule, kept together unless `rule-breakable`; answer
//! space as a framed paragraph as tall as Folio's layout makes it; hidden
//! content as empty space of its measured height; a placeholder as its
//! text; and a master's baseline grid carried by exact line spacing and
//! padding to whole grid lines.

use std::io::{Cursor, Read};

use folio::{BuildKey, Name, ReportItem, Target, World};

fn world(styles: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.paper]\ntargets = [\"docx\"]\n\n\
                    [components]\nmulticol = {}\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "styles/main.fsty",
            &format!(
                "page {{ page-size: A4; margin-inner: 25mm; margin-outer: 25mm; }}\n\
                 doc {{ font: \"Source Serif 4\"; font-size: 11pt; }}\n\
                 figure {{ placement: here; }}\n{styles}"
            ),
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// The document part of the compiled file, and the build's diagnostics.
fn compile(world: &World) -> (String, Vec<String>) {
    compile_part(world, "word/document.xml")
}

/// The part `name` of the compiled file, and the build's diagnostics.
fn compile_part(world: &World, name: &str) -> (String, Vec<String>) {
    let variant = Name::new("paper").unwrap();
    let compiled = folio::compile(world, Target::Docx, Some(&variant)).unwrap();
    let messages = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut file = archive.by_name(name).unwrap();
    let mut text = String::new();
    file.read_to_string(&mut text).unwrap();
    (text, messages)
}

/// The body's paragraphs, each its XML.
fn paragraphs(document: &str) -> Vec<&str> {
    document
        .split("<w:p>")
        .skip(1)
        .map(|rest| &rest[..rest.find("</w:p>").unwrap_or(rest.len())])
        .collect()
}

/// A numeric attribute of the first element named `element` in `xml`.
fn attr(xml: &str, element: &str, name: &str) -> Option<u32> {
    let start = xml.find(&format!("<{element} "))?;
    let tag = &xml[start..start + xml[start..].find('>')?];
    let at = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    tag[at..at + tag[at..].find('"')?].parse().ok()
}

/// The paragraphs with exact lines and no text, as ruled lines and kept
/// space are.
fn exact_empty<'a>(paragraphs: &[&'a str]) -> Vec<&'a str> {
    paragraphs
        .iter()
        .copied()
        .filter(|p| {
            p.contains(r#"w:lineRule="exact""#)
                && !p.contains("<w:t>")
                && !p.contains("<w:t ")
                && !p.contains("<m:oMath")
        })
        .collect()
}

/// Word has the lines and the height that `space-scale` leaves (D-1336-1).
#[test]
fn scaled_space_is_as_layout_makes_it() {
    let document = |style: &str| {
        let world = world(
            &format!("figure.space {{ display: space; rule-spacing: 10mm; {style} }}"),
            "Find it.\n\n#figure(class: \"space\")[It is 4 m/s.]\n\nNext.\n",
        );
        let (document, messages) = compile(&world);
        assert!(messages.is_empty(), "{messages:?}");
        document
    };
    let scaled = document("rule-lines: 5; space-scale: 50%;");
    assert_eq!(exact_empty(&paragraphs(&scaled)).len(), 3, "{scaled}");
    assert_eq!(scaled, document("rule-lines: 3;"));
    assert_eq!(
        document("space-height: 40mm; space-scale: 50%;"),
        document("space-height: 20mm;")
    );
}

#[test]
fn ruled_lines_each_have_their_rule_and_stay_together() {
    let world = world(
        "figure.space { display: space; rule-lines: 3; rule-spacing: 10mm; }\n\
         figure.loose { rule-lines: 2; rule-breakable: true; }",
        "Find the speed.\n\n\
         #figure(class: \"space\")[It is 4 m/s.]\n\n\
         Sketch the graph.\n\n\
         #figure(class: \"loose\")[]\n",
    );
    let (document, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert!(!document.contains("It is 4"), "{document}");
    let lines = exact_empty(&paragraphs(&document));
    assert_eq!(lines.len(), 5, "{document}");
    for line in &lines {
        // Word draws the borders of paragraphs that have the same ones
        // once around them all: the rule between them says each.
        assert!(line.contains("<w:bottom "), "{line}");
        assert!(line.contains("<w:between "), "{line}");
    }
    // 10 mm is 567 twentieths of a point, of which the rule takes 10: Word
    // adds a border and the room between it and the text to a line of exact
    // height (#1730).
    for line in &lines[..3] {
        assert_eq!(attr(line, "w:spacing", "w:line"), Some(557), "{line}");
        assert_eq!(attr(line, "w:between", "w:sz"), Some(4), "{line}");
        assert_eq!(attr(line, "w:between", "w:space"), Some(0), "{line}");
        assert_eq!(attr(line, "w:bottom", "w:space"), Some(0), "{line}");
    }
    // Kept together: each with the next but the last.
    assert!(lines[0].contains("<w:keepNext/>"));
    assert!(lines[1].contains("<w:keepNext/>"));
    assert!(!lines[2].contains("<w:keepNext/>"));
    // A sized block's lines may break with `rule-breakable`.
    assert!(!lines[3].contains("<w:keepNext/>"), "{}", lines[3]);
    // 8 mm by default.
    assert_eq!(attr(lines[4], "w:spacing", "w:line"), Some(444));
}

#[test]
fn answer_space_is_a_framed_space_as_tall_as_layout_makes_it() {
    let world = world(
        "figure.box { display: space; space-height: 25mm; \
         border: 0.5pt solid #808080; padding: 4pt; }",
        "Sketch the graph.\n\n#figure(class: \"box\")[A straight line.]\n",
    );
    let (document, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert!(!document.contains("straight"), "{document}");
    let spaces = exact_empty(&paragraphs(&document));
    assert_eq!(spaces.len(), 1, "{document}");
    let space = spaces[0];
    // 25 mm is 1,417 twentieths of a point.
    assert_eq!(attr(space, "w:spacing", "w:line"), Some(1417), "{space}");
    for side in ["w:top", "w:left", "w:bottom", "w:right"] {
        let tag = format!("<{side} w:val=\"single\"");
        assert!(space.contains(&tag), "{side}: {space}");
    }
    assert_eq!(attr(space, "w:top", "w:space"), Some(4));
    assert!(space.contains(r#"w:color="808080""#), "{space}");
    // Kept on one page.
    assert!(space.contains("<w:keepLines/>"), "{space}");
}

#[test]
fn a_filled_answer_space_without_borders_keeps_its_padding() {
    // Word shades a paragraph only as far as its borders: the padding of
    // a filled box without a border is a hairline of its fill, its space
    // the padding less the hairline's quarter point (#1085).
    let world = world(
        "figure.box { display: space; space-height: 25mm; \
         background: #eeeeee; padding: 6pt; }",
        "Sketch the graph.\n\n#figure(class: \"box\")[A straight line.]\n",
    );
    let (document, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let spaces = exact_empty(&paragraphs(&document));
    assert_eq!(spaces.len(), 1, "{document}");
    let space = spaces[0];
    for side in ["top", "left", "bottom", "right"] {
        let tag =
            format!("<w:{side} w:val=\"single\" w:sz=\"2\" w:space=\"6\" w:color=\"EEEEEE\"/>");
        assert!(space.contains(&tag), "{side}: {space}");
    }
    assert!(space.contains(r#"w:fill="EEEEEE""#), "{space}");
    // Inside the column, as Folio's box is: indented by the hairlines'
    // space and width on both sides (#1100).
    assert!(
        space.contains(r#"<w:ind w:left="125" w:right="125"/>"#),
        "{space}"
    );
}

#[test]
fn hidden_content_is_empty_space_and_placeholders_their_text() {
    let world = world(
        "figure.hint { display: hidden; }\n\
         emph.note { display: placeholder(\"(See the mark scheme.)\"); }",
        "Before.\n\n\
         #figure(class: \"hint\")[Start from the equation of motion, with the \
         acceleration of free fall downwards.]\n\n\
         After. #emph(class: \"note\")[Use energy.]\n",
    );
    let (document, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert!(!document.contains("equation of motion"), "{document}");
    assert!(!document.contains("Use energy"), "{document}");
    assert!(document.contains("(See the mark scheme.)"), "{document}");
    let spaces = exact_empty(&paragraphs(&document));
    assert_eq!(spaces.len(), 1, "{document}");
    // As tall as the content's lines, and nothing drawn.
    let height = attr(spaces[0], "w:spacing", "w:line").unwrap();
    assert!((200..=900).contains(&height), "{height}");
    assert!(!spaces[0].contains("<w:pBdr>"), "{}", spaces[0]);
    assert!(!spaces[0].contains("<w:keepLines/>"), "{}", spaces[0]);
}

#[test]
fn an_empty_block_with_a_minimum_height_is_a_framed_box() {
    let world = world(
        "figure.working { min-height: 30mm; border: 0.5pt solid; padding: 4pt; }",
        "Sketch the graph in the box.\n\n#figure(class: \"working\")[]\n",
    );
    let (document, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let boxes = exact_empty(&paragraphs(&document));
    assert_eq!(boxes.len(), 1, "{document}");
    // 30 mm is 1,701 twentieths of a point.
    assert_eq!(attr(boxes[0], "w:spacing", "w:line"), Some(1701));
    assert!(boxes[0].contains("<w:pBdr>"), "{}", boxes[0]);
}

#[test]
fn tables_side_by_side_are_parted_by_a_paragraph_one_point_high() {
    let world = world(
        "",
        "#grid(column-tracks: (1fr, 1fr))[\n| a | b |\n]\n\
         #grid(column-tracks: (1fr, 1fr))[\n| c | d |\n]\n",
    );
    let (document, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let between = &document[document.find("</w:tbl>").unwrap()..document.rfind("<w:tbl>").unwrap()];
    assert_eq!(attr(between, "w:spacing", "w:line"), Some(20), "{between}");
}

#[test]
fn the_baseline_grid_is_carried_by_exact_lines_and_padding() {
    let world = world(
        "page { baseline-grid: 14pt; }\n\
         doc { font-size: 10pt; leading: 3pt; }\n\
         heading { font-size: 13pt; space-before: 0pt; space-after: 4pt; }\n\
         heading.above { grid-snap-align: above; }\n\
         paragraph { space-before: 5pt; space-after: 0pt; }\n\
         figure.space { rule-lines: 2; rule-spacing: 8mm; space-before: 0pt; space-after: 0pt; }",
        "= A heading\n\n\
         Every line of this paragraph stands on the grid of the page, one grid \
         line below the line before it, whatever its leading.\n\n\
         #figure(class: \"space\")[]\n\n\
         The next paragraph.\n\n\
         $ x = (a + b) / 2 $\n\n\
         #heading(class: \"above\")[Another heading]\n\n\
         The last paragraph.\n",
    );
    let (document, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // The section records the grid's pitch, without Word's snapping.
    assert!(
        document.contains(r#"<w:docGrid w:linePitch="280"/>"#),
        "{document}"
    );
    let all = paragraphs(&document);
    let find = |text: &str| *all.iter().find(|p| p.contains(text)).unwrap();
    let step = 280;
    // Body lines are one grid line each, and a paragraph's first line
    // starts on the grid: its 5pt before grows to a whole grid line.
    for text in ["Every line", "The next", "The last"] {
        let p = find(text);
        assert_eq!(attr(p, "w:spacing", "w:line"), Some(step), "{p}");
    }
    // Word sets the larger of two spaces that meet: the ruled lines'
    // padded space after, a whole number of grid lines with them, or
    // the paragraph's own space before, grown to one.
    let next = find("The next");
    let before = attr(next, "w:spacing", "w:before").unwrap_or(0);
    assert!(before == 0 || before.is_multiple_of(step), "{next}");
    // A heading snaps as a block: its line and the space after it are
    // whole grid lines together, the excess below it.
    let heading = find("A heading");
    let line = attr(heading, "w:spacing", "w:line").unwrap();
    let after = attr(heading, "w:spacing", "w:after").unwrap();
    assert_ne!(line % step, 0, "{heading}");
    assert_eq!((line + after) % step, 0, "{heading}");
    // With `grid-snap-align: above`, the excess stands before it.
    let above = find("Another heading");
    let line = attr(above, "w:spacing", "w:line").unwrap();
    let before = attr(above, "w:spacing", "w:before").unwrap_or(0);
    let after = attr(above, "w:spacing", "w:after").unwrap_or(0);
    assert_eq!((before + line) % step, 0, "{above}");
    assert_eq!(after % step, 0, "{above}");
    // A display formula in Office Math has a line of whole grid lines
    // that holds its box.
    let display = *all.iter().find(|p| p.contains("<m:oMath")).unwrap();
    let line = attr(display, "w:spacing", "w:line").unwrap();
    assert_eq!(line % step, 0, "{display}");
    // A built-up fraction at 10pt is taller than one 14pt line.
    assert!(line >= 2 * step, "{display}");
    // Ruled lines 8 mm apart are padded to whole grid lines as a block:
    // the last line's space after takes the excess.
    let rules = exact_empty(&all);
    assert_eq!(rules.len(), 2, "{document}");
    let after = attr(rules[1], "w:spacing", "w:after").unwrap_or(0);
    assert_eq!((2 * 454 + after) % step, 0, "{}", rules[1]);
}

#[test]
fn without_a_grid_nothing_is_padded() {
    let world = world(
        "heading { space-after: 4pt; }",
        "= A heading\n\nA paragraph.\n",
    );
    let (document, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert!(!document.contains("<w:docGrid"), "{document}");
    assert!(!document.contains(r#"w:lineRule="exact""#), "{document}");
}

#[test]
fn answer_breakable_lets_an_answer_s_ruled_lines_break() {
    // As layout lets them (SPEC §6.3): an answer space's lines break with
    // `space-breakable` as with `rule-breakable`.
    let world = world(
        "figure.space { display: space; rule-lines: 3; space-breakable: true; }",
        "Find the speed.\n\n#figure(class: \"space\")[It is 4 m/s.]\n",
    );
    let (document, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let lines = exact_empty(&paragraphs(&document));
    assert_eq!(lines.len(), 3, "{document}");
    assert!(
        lines.iter().all(|l| !l.contains("<w:keepNext/>")),
        "{document}"
    );
}

/// The paragraph of the body whose text contains `text`.
fn paragraph_with<'a>(document: &'a str, text: &str) -> &'a str {
    paragraphs(document)
        .into_iter()
        .find(|p| p.contains(text))
        .unwrap_or_else(|| panic!("no paragraph holds {text:?}: {document}"))
}

/// The text before an answer space keeps with it, past a hidden block
/// between them; a second answer space right after the first does not
/// tie the first's lines to it (#1072).
#[test]
fn the_text_before_an_answer_space_keeps_with_it() {
    let world = world(
        "figure.box { display: space; rule-lines: 2; }\n\
         figure.hint { display: hidden; }",
        "Before.\n\n\
         Calculate the speed.\n\n\
         #figure(class: \"hint\")[Use the equation of motion.]\n\n\
         #figure(class: \"box\")[Nine metres per second.]\n\n\
         #figure(class: \"box\")[A second answer.]\n\n\
         After.\n",
    );
    let (document, _) = compile(&world);
    assert!(
        paragraph_with(&document, "Calculate the speed.").contains("<w:keepNext/>"),
        "{document}"
    );
    assert!(!paragraph_with(&document, "Before.").contains("<w:keepNext/>"));
    assert!(!paragraph_with(&document, "After.").contains("<w:keepNext/>"));
    // Of the four ruled lines, the first of each answer keeps with the
    // second, and neither answer's last line keeps with the next.
    let lines: Vec<&str> = paragraphs(&document)
        .into_iter()
        .filter(|p| p.contains("w:lineRule=\"exact\"") && p.contains("<w:pBdr>"))
        .collect();
    assert_eq!(lines.len(), 4, "{document}");
    let kept: Vec<bool> = lines.iter().map(|p| p.contains("<w:keepNext/>")).collect();
    assert_eq!(kept, [true, false, true, false], "{document}");
}

/// Answer space in a table's cell keeps the text before it in that cell
/// with it, and nothing outside the cell: the paragraph kept is never the
/// cell's last, so no row is kept with the next.
#[test]
fn answer_space_in_a_cell_keeps_only_within_its_cell() {
    let world = world(
        "figure.box { display: space; rule-lines: 1; }",
        "Before the table.\n\n\
         #grid(column-tracks: (1fr, 1fr))[\n| b | #figure(class: \"box\")[Nine.] |\n\
         | Calculate the speed. #figure(class: \"box\")[Nine.] | c |\n]\n",
    );
    let (document, _) = compile(&world);
    let cell = paragraph_with(&document, "Calculate the speed.");
    assert!(cell.contains("<w:keepNext/>"), "{document}");
    // An answer first in its cell keeps nothing before the cell with it.
    assert!(
        !paragraph_with(&document, ">b<").contains("<w:keepNext/>"),
        "{document}"
    );
    assert!(!paragraph_with(&document, "Before the table.").contains("<w:keepNext/>"));
}

#[test]
fn an_overlaid_answer_stays_in_the_flow_and_an_empty_one_keeps_its_lines() {
    let world = world(
        "figure.answer { display: overlay; rule-lines: 4; placement: wrap; width: 40%; }",
        "Find it.\n\n#figure(class: \"answer\")[It is 4 m/s.]\n\n\
         And this.\n\n#figure(class: \"answer\")[]\n\nAfter.\n",
    );
    let (document, _) = compile(&world);
    assert!(document.contains("It is 4"), "{document}");
    assert!(!document.contains("wp:anchor"), "{document}");
    // Three below the answer, and the four of the other.
    assert_eq!(exact_empty(&paragraphs(&document)).len(), 7, "{document}");
}

#[test]
fn the_lines_left_empty_above_a_list_start_where_the_others_do() {
    // The gap is lines of the answer, not of the list below it (D-1924-1).
    let world = world(
        "figure.answer { display: overlay; rule-lines: 9; }\n\
         list { padding: 60pt 0pt 0pt 30pt; }",
        "Find it.\n\n#figure(class: \"answer\")[\n  It is this:\n\n  - One\n]\n",
    );
    let (document, _) = compile(&world);
    let paragraphs = paragraphs(&document);
    let lines = exact_empty(&paragraphs);
    let item = (paragraphs.iter())
        .position(|p| p.contains(">One<"))
        .unwrap();
    assert!(
        !exact_empty(&paragraphs[..item]).is_empty() && lines.len() >= 3,
        "{document}"
    );
    for line in lines {
        assert!(!line.contains("w:left=\""), "{line}");
    }
}

#[test]
fn an_empty_overlaid_answer_breaks_as_its_space_does() {
    for display in ["space", "overlay"] {
        let world = world(
            &format!(
                "figure.answer {{ display: {display}; rule-lines: 4; space-breakable: true; }}"
            ),
            "Find it.\n\n#figure(class: \"answer\")[]\n",
        );
        let (document, _) = compile(&world);
        let paragraphs = paragraphs(&document);
        let lines = exact_empty(&paragraphs);
        assert_eq!(lines.len(), 4, "{display}");
        assert!(
            !lines.iter().any(|l| l.contains("<w:keepNext/>")),
            "{display}"
        );
    }
}

/// The key of the paper in `styles`, in which `figure.answer` shows its
/// space, with the figure over it.
fn paper_and_key(styles: &str, text: &str) -> (World, World) {
    let of = |display: &str| {
        world(
            &format!("figure.answer {{ align: start; display: {display}; {styles} }}"),
            text,
        )
    };
    (of("space"), of("overlay"))
}

/// The paragraphs with a rule below them, each with how high its line is at
/// least with the rule, in twips, and its text.
fn ruled(world: &World) -> Vec<(u32, String)> {
    let (document, _) = compile(world);
    paragraphs(&document)
        .into_iter()
        .filter(|p| p.contains("<w:between "))
        .map(|p| {
            let (_, line) = p.split_once("w:line=\"").unwrap();
            let text = p.split("<w:t ").skip(1).filter_map(|t| {
                let (_, t) = t.split_once('>')?;
                Some(t.split_once('<')?.0)
            });
            // The rule's width, in eighths of a point.
            let rule = attr(p, "w:between", "w:sz").unwrap() * 5 / 2;
            // Word adds the space between the text and the rule too.
            let rule = rule + attr(p, "w:bottom", "w:space").unwrap() * 20;
            (
                line.split('"').next().unwrap().parse::<u32>().unwrap() + rule,
                text.collect(),
            )
        })
        .collect()
}

const PROSE: &str = "The resultant force on the trolley is the pull of the string less the \
                     friction at its axles, so the acceleration is smaller than it would be \
                     without friction, and it falls as the trolley speeds up.";

#[test]
fn an_answer_over_ruled_lines_is_a_paragraph_for_each_line() {
    let text = format!(
        "Explain it.\n\n#figure(class: \"answer\")[{PROSE}\n\n\
         - An item that is long enough that its words go on to the second line of the list, \
         where they start under it.\n\n$ a = F / m $\n\nThe end.]\n\nAfter.\n"
    );
    let (paper, key) = paper_and_key("rule-lines: 12; font-size: 13pt;", &text);
    let (paper, lines) = (ruled(&paper), ruled(&key));
    assert_eq!(paper.len(), 12);
    // The paper's lines, whatever the answer takes of them.
    let height = |lines: &[(u32, String)]| lines.iter().map(|(h, _)| h).sum::<u32>();
    assert_eq!(height(&lines), height(&paper), "{lines:?}");
    // The words of the answer, in lines no longer than Folio's.
    let words: Vec<&str> = lines.iter().map(|(_, t)| t.as_str()).collect();
    assert!(
        words.len() > 6 && words.last().unwrap().is_empty(),
        "{words:?}"
    );
    assert!(words.iter().all(|t| t.len() < 100), "{words:?}");
    let joined = words.join(" ").replace("- ", "");
    assert!(joined.contains("where they start under it."), "{joined}");
    // One label for the item, and its second line under its text.
    let (document, _) = compile(&key);
    assert_eq!(document.matches("<w:numPr>").count(), 1, "{document}");
    assert_eq!(document.matches("<w:tab/>").count(), 1, "{document}");
}

#[test]
fn a_formula_over_a_ruled_line_stands_clear_of_the_rule() {
    let text = "#figure(class: \"answer\")[Plain words.\n\nSpeed $v = s / t$ here.#footnote[A note.]\n\n\
                Again $v = s / t$ here.\n\n$ a = F / m $\n\nThe end.]\n";
    let (_, key) = paper_and_key("rule-lines: 10;", text);
    let (document, _) = compile(&key);
    let lines: Vec<&str> = paragraphs(&document)
        .into_iter()
        .filter(|p| p.contains("<w:between "))
        .collect();
    let space = |p: &&str| {
        (
            p.contains("<m:oMath"),
            attr(p, "w:bottom", "w:space").unwrap(),
            attr(p, "w:between", "w:space").unwrap(),
        )
    };
    let spaces: Vec<_> = lines.iter().map(space).collect();
    // No two neighbours with a formula say the same: Word would add the
    // space below the rule between them too, off the lines' pitch.
    assert_eq!(
        spaces[..5],
        [
            (false, 0, 0),
            (true, 1, 1),
            (true, 1, 0),
            (true, 1, 1),
            (false, 0, 0),
        ],
        "{document}"
    );
    // Every line keeps the pitch.
    let heights: Vec<u32> = ruled(&key).into_iter().map(|(h, _)| h).collect();
    assert_eq!(heights[1], heights[0]);
    assert_eq!(heights[2], heights[0]);
}

#[test]
fn a_word_broken_between_ruled_lines_has_its_hyphen() {
    let text = "Explain it.\n\n#figure(class: \"answer\")[Internationalisation of measurements \
                notwithstanding, electromagnetism incontrovertibly demonstrates \
                interrelationships.]\n";
    let (_, key) = paper_and_key(
        "rule-lines: 8; hyphenate: true; justify: true; padding-end: 105mm;",
        text,
    );
    let lines = ruled(&key);
    let text: Vec<&str> = lines.iter().map(|(_, t)| t.as_str()).collect();
    assert!(text.iter().any(|t| t.ends_with('-')), "{text:?}");
    assert_eq!(
        text.concat().replace(['-', ' '], ""),
        "Internationalisationofmeasurementsnotwithstanding,electromagnetism\
         incontrovertiblydemonstratesinterrelationships."
    );
}

#[test]
fn an_answer_over_ruled_lines_breaks_where_its_space_may() {
    let text = format!("Explain it.\n\n#figure(class: \"answer\")[{PROSE}]\n\nAfter.\n");
    for (breakable, kept) in [(false, 5), (true, 0)] {
        let (paper, key) = paper_and_key(
            &format!("rule-lines: 6; rule-breakable: {breakable};"),
            &text,
        );
        for world in [paper, key] {
            let (document, _) = compile(&world);
            let of = |p: &&&str| p.contains("<w:between ") && p.contains("<w:keepNext/>");
            let paragraphs = paragraphs(&document);
            assert_eq!(paragraphs.iter().filter(of).count(), kept, "{document}");
        }
    }
}

#[test]
fn the_report_says_that_the_lines_of_an_answer_do_not_wrap() {
    let text = format!("Explain it.\n\n#figure(class: \"answer\")[{PROSE}]\n");
    let (paper, key) = paper_and_key("rule-lines: 6;", &text);
    let fixed = |world: &World| {
        let key = BuildKey {
            variant: Some(Name::new("paper").unwrap()),
            version: None,
            target: Target::Docx,
        };
        let reports = folio::export_report(world, [key]).unwrap();
        reports[0].items.iter().any(|item| {
            matches!(&item.item, ReportItem::FixedLines { element, count: 1, .. } if element == "figure")
        })
    };
    assert!(!fixed(&paper));
    assert!(fixed(&key));
}

#[test]
fn an_answer_in_a_box_keeps_the_rest_of_its_space() {
    let of = |body: &str| {
        let (_, key) = paper_and_key(
            "space-height: 60mm; border: 1pt solid #000000;",
            &format!("Find it.\n\n#figure(class: \"answer\")[{body}]\n"),
        );
        let (document, _) = compile(&key);
        let paragraphs = paragraphs(&document);
        let framed = paragraphs.iter().filter(|p| p.contains("<w:pBdr>")).count();
        (heights(&paragraphs), framed)
    };
    let (whole, framed) = of("");
    assert_eq!((whole.len(), framed), (1, 1));
    // The answer is in the box too, and the space is shorter by it.
    let (rest, framed) = of("It is 4.");
    assert_eq!((rest.len(), framed), (1, 2));
    assert!(
        rest[0] < whole[0] && rest[0] + 600 > whole[0],
        "{rest:?} {whole:?}"
    );
}

#[test]
fn an_empty_overlaid_answer_is_kept_with_its_question_on_one_page() {
    for style in ["rule-lines: 4;", "space-height: 400mm;"] {
        let world = world(
            &format!("figure.answer {{ display: overlay; {style} }}"),
            "Find it.\n\n#figure(class: \"answer\")[]\n",
        );
        let (document, _) = compile(&world);
        let paragraphs = paragraphs(&document);
        let question = paragraphs.iter().find(|p| p.contains("Find it.")).unwrap();
        assert!(question.contains("<w:keepNext/>"), "{style} {question}");
        // No line is taller than an A4 page (16,838 twips).
        let lines = heights(&paragraphs);
        assert!(lines.iter().all(|h| *h < 16_838), "{style} {lines:?}");
    }
}

/// The heights of the empty exact lines, in twips.
fn heights(paragraphs: &[&str]) -> Vec<u32> {
    exact_empty(paragraphs)
        .iter()
        .map(|line| {
            let (_, height) = line.split_once("w:line=\"").unwrap();
            height.split('"').next().unwrap().parse().unwrap()
        })
        .collect()
}

#[test]
fn a_breakable_overlaid_space_keeps_its_height_over_pages() {
    let world = world(
        "figure.answer { display: overlay; space-height: 800mm; space-breakable: true; }",
        "Find it.\n\n#figure(class: \"answer\")[]\n",
    );
    let (document, _) = compile(&world);
    let lines = heights(&paragraphs(&document));
    // Slices that fill the page the space starts on, 800mm in all.
    assert!(lines.iter().all(|h| *h < 1_000), "{lines:?}");
    assert!(
        lines.iter().sum::<u32>().abs_diff(45_354) <= 20,
        "{lines:?}"
    );
}

#[test]
fn an_answer_space_in_a_float_keeps_nothing_with_it() {
    for display in ["space", "overlay"] {
        let world = world(
            &format!(
                "figure.top {{ placement: top; }}\n\
                 figure.answer {{ display: {display}; rule-lines: 4; }}"
            ),
            "Before it.\n\n#figure(class: \"top\")[#figure(class: \"answer\")[]]\n\n\
             After it.\n",
        );
        let (document, _) = compile(&world);
        let paragraphs = paragraphs(&document);
        let before = paragraphs
            .iter()
            .find(|p| p.contains("Before it."))
            .unwrap();
        assert!(!before.contains("<w:keepNext/>"), "{display} {before}");
    }
}

/// What the export report of `world`'s Word file says of ruled lines:
/// whether any are left out, and whether any text is fixed to them.
fn reported(world: &World) -> (Vec<String>, bool) {
    let key = BuildKey {
        variant: Some(Name::new("paper").unwrap()),
        version: None,
        target: Target::Docx,
    };
    let reports = folio::export_report(world, [key]).unwrap();
    let items = reports[0].items.iter();
    let omitted = items.clone().filter_map(|item| match &item.item {
        ReportItem::Unsupported { property, .. } => Some(property.to_string()),
        _ => None,
    });
    let fixed = items
        .clone()
        .any(|item| matches!(&item.item, ReportItem::FixedLines { .. }));
    (omitted.collect(), fixed)
}

#[test]
fn a_full_overlaid_answer_keeps_the_space_after_it() {
    let text = "Find it.\n\n#figure(class: \"answer\")[It is 4.#footnote[To 1 s.f.]]\n\nAfter.\n";
    let (paper, key) = paper_and_key("rule-lines: 1; space-after: 12pt;", text);
    assert_eq!(ruled(&key).len(), ruled(&paper).len());
    let (document, _) = compile(&key);
    let line = paragraph_with(&document, "It is 4.");
    assert!(!line.contains("w:after=\"0\""), "{line}");
    assert!(!line.contains("<w:keepNext/>"), "{line}");
}

#[test]
fn a_formula_below_a_table_over_ruled_lines_takes_its_own_lines() {
    let table = "#grid(column-tracks: (1fr, 1fr))[\n| a | b |\n| c | d |\n| e | f |\n]";
    let body = format!("#figure(class: \"answer\")[{table}\n\n$ a = F / m $]");
    let (_, key) = paper_and_key("rule-lines: 12;", &format!("Find it.\n\n{body}\n"));
    let lines = ruled(&key);
    let (formula, empty) = (lines[0].0, lines[1].0);
    // Not the lines of the table above it too.
    assert!(formula <= 3 * empty, "{lines:?}");
    // There are no rules behind the table.
    let (omitted, fixed) = reported(&key);
    assert!(omitted.contains(&"rule-lines".to_owned()), "{omitted:?}");
    assert!(fixed);
}

#[test]
fn a_table_alone_over_ruled_lines_fixes_no_text() {
    let table = "#grid(column-tracks: (1fr, 1fr))[\n| a | b |\n]";
    let text = format!("Find it.\n\n#figure(class: \"answer\")[{table}]\n");
    let (_, key) = paper_and_key("rule-lines: 4;", &text);
    let (omitted, fixed) = reported(&key);
    assert!(omitted.contains(&"rule-lines".to_owned()), "{omitted:?}");
    assert!(!fixed);
}

#[test]
fn a_drawing_over_ruled_lines_is_not_cut_off() {
    let body = "#draw(alt: \"A square\")[#shape(rect((0, 0), (2, 2)))]";
    let text = format!("Find it.\n\n#figure(class: \"answer\")[See {body} here.]\n");
    let (_, key) = paper_and_key("rule-lines: 8;", &text);
    let (document, _) = compile(&key);
    let line = paragraph_with(&document, "<w:drawing>");
    assert!(line.contains("w:lineRule=\"atLeast\""), "{line}");
}

#[test]
fn a_table_in_a_boxed_answer_is_in_its_box() {
    let table = "#grid(column-tracks: (1fr, 1fr))[\n| a | b |\n]";
    let text = format!("Find it.\n\n#figure(class: \"answer\")[{table}]\n");
    let (_, key) = paper_and_key("space-height: 60mm; border: 1pt solid #000000;", &text);
    let (document, _) = compile(&key);
    let paragraphs = paragraphs(&document);
    assert_eq!(heights(&paragraphs).len(), 1, "{document}");
    assert!(!paragraphs.iter().any(|p| p.contains("<w:pBdr>")));
    assert_eq!(document.matches("<w:tbl>").count(), 2, "{document}");
    let (omitted, _) = reported(&key);
    assert!(!omitted.contains(&"border".to_owned()), "{omitted:?}");
}

#[test]
fn an_overlaid_answer_without_space_ties_nothing() {
    let (_, key) = paper_and_key("", "Before it.\n\n#figure(class: \"answer\")[]\n\nAfter.\n");
    let (document, _) = compile(&key);
    let before = paragraph_with(&document, "Before it.");
    assert!(!before.contains("<w:keepNext/>"), "{before}");
}

#[test]
fn an_answer_in_columns_is_written_as_text() {
    let text =
        format!("#section(class: \"two\")[\n= Notes\n\n#figure(class: \"answer\")[{PROSE}]\n]\n");
    let (_, key) = paper_and_key("rule-lines: 6; } .two { columns: 2;", &text);
    assert_eq!(ruled(&key), []);
    let (omitted, fixed) = reported(&key);
    assert!(omitted.contains(&"rule-lines".to_owned()), "{omitted:?}");
    assert!(!fixed);
}

#[test]
fn a_footnote_in_a_boxed_answer_has_no_box() {
    let text = "Find it.\n\n#figure(class: \"answer\")[It is 4.#footnote[To 1 s.f.]]\n";
    let (_, key) = paper_and_key("space-height: 60mm; border: 1pt solid #000000;", text);
    let (notes, _) = compile_part(&key, "word/footnotes.xml");
    assert!(
        notes.contains("To 1") && !notes.contains("<w:pBdr>"),
        "{notes}"
    );
}

#[test]
fn a_heading_over_ruled_lines_is_one_paragraph() {
    let text = format!("Find it.\n\n#figure(class: \"answer\")[= {PROSE}\n\nText.]\n");
    let (paper, key) = paper_and_key("rule-lines: 12;", &text);
    let (document, _) = compile(&key);
    let headings = document.matches("<w:pStyle w:val=\"Heading1\"/>").count();
    assert_eq!(headings, 1, "{document}");
    assert!(ruled(&paper).len() > ruled(&key).len());
}

#[test]
fn an_answer_on_a_master_of_another_width_is_written_as_text() {
    let text = format!("Find it.\n\n#figure(class: \"answer\")[{PROSE}]\n");
    let (_, key) = paper_and_key(
        "rule-lines: 6; break-before: page(narrow); } \
         page.narrow { page-size: A5; margin-inner: 30mm; margin-outer: 30mm;",
        &text,
    );
    let (document, _) = compile(&key);
    assert!(document.contains("speeds up."), "{document}");
    assert_eq!(ruled(&key), []);
    assert!(reported(&key).0.contains(&"rule-lines".to_owned()));
}

#[test]
fn a_heading_over_ruled_lines_keeps_its_line_break() {
    let text = "#figure(class: \"answer\")[= First part \\ Second part]\n";
    let (_, key) = paper_and_key("rule-lines: 6;", text);
    let (document, _) = compile(&key);
    let heading = paragraph_with(&document, "First part");
    assert!(
        heading.contains("<w:br/>") && heading.contains("Second part"),
        "{heading}"
    );
}

#[test]
fn an_answer_that_fills_its_box_has_its_frame() {
    let text = "Find it.\n\n#figure(class: \"answer\")[It is 4.]\n\nAfter.\n";
    let (_, key) = paper_and_key(
        "space-height: 1mm; border: 1pt solid #000000; } \
         paragraph { space-before: 0pt; space-after: 0pt;",
        text,
    );
    let (document, _) = compile(&key);
    let answer = paragraph_with(&document, "It is 4.");
    assert!(answer.contains("<w:pBdr>"), "{answer}");
    assert!(!answer.contains("<w:keepNext/>"), "{answer}");
    assert!(exact_empty(&paragraphs(&document)).is_empty());
}

#[test]
fn justified_lines_of_an_answer_are_reported() {
    let text = format!("Find it.\n\n#figure(class: \"answer\")[{PROSE}]\n");
    for justify in [true, false] {
        let (_, key) = paper_and_key(&format!("rule-lines: 6; justify: {justify};"), &text);
        let (omitted, _) = reported(&key);
        assert_eq!(omitted.contains(&"justify".to_owned()), justify);
    }
}

#[test]
fn a_margin_note_stands_beside_its_line_of_an_answer() {
    let body = PROSE.replace("so the", "so#sidenote[A note.] the");
    let text = format!("Find it.\n\n#figure(class: \"answer\")[{body}]\n");
    let (_, key) = paper_and_key(
        "rule-lines: 6; } page { margin-outer: 55mm; margin-column: outer, width 40mm, gap 6mm;",
        &text,
    );
    let (document, _) = compile(&key);
    let (_, vertical) = document
        .split_once("<wp:positionV relativeFrom=\"paragraph\">")
        .unwrap();
    let (_, offset) = vertical.split_once("<wp:posOffset>").unwrap();
    let offset: i64 = offset.split_once('<').unwrap().0.parse().unwrap();
    // Within its line, 8mm high; its anchor is on the second.
    assert!(offset.abs() < 288_000, "{offset}");
}

#[test]
fn a_rounded_answer_has_one_frame() {
    let key = world(
        ".answer { display: overlay; space-height: 60mm; border: 1pt solid #000000; \
         border-radius: 4pt; }",
        "Find it.\n\n#section(class: \"answer\")[It is 4.]\n",
    );
    let (document, _) = compile(&key);
    assert!(document.contains("txBox=\"1\""), "{document}");
    assert!(!document.contains("<w:pBdr>"), "{document}");
}

#[test]
fn a_framed_answer_with_a_display_formula_is_one_cell() {
    // Word draws a paragraph's frame past its indents beside a display
    // formula, so that it steps outwards there (#1730).
    let key = world(
        ".answer { display: overlay; space-height: 60mm; border: 1pt solid #000000; \
         padding: 4pt; }",
        "Find it.\n\n#section(class: \"answer\")[By Newton:\n\n$ a = F / m $\n\nIt is 4.]\n",
    );
    let (document, _) = compile(&key);
    let cell = document.split_once("<w:tbl>").expect(&document).1;
    let cell = cell.split_once("</w:tbl>").unwrap().0;
    for held in ["By Newton:", "<m:oMathPara", "It is 4."] {
        assert!(cell.contains(held), "{held}: {document}");
    }
    assert_eq!(document.matches("<w:tbl>").count(), 1, "{document}");
    assert!(!document.contains("<w:pBdr>"), "{document}");
}

/// How far below its paragraph each backdrop's group stands in Word, in
/// twentieths of a point.
fn backdrops(document: &str) -> Vec<i64> {
    let (from, to) = (
        "<wp:positionV relativeFrom=\"paragraph\"><wp:posOffset>",
        "</wp:posOffset>",
    );
    // Not those of the fallbacks.
    let groups = document.split("<mc:Fallback>");
    let shown = groups.enumerate().map(|(i, part)| match i {
        0 => part,
        _ => part.split_once("</mc:Fallback>").unwrap().1,
    });
    shown
        .flat_map(|part| part.split(from).skip(1))
        .map(|rest| rest.split_once(to).unwrap().0.parse::<i64>().unwrap() / 635)
        .collect()
}

#[test]
fn a_grid_stands_at_the_frame_of_its_space() {
    // Word measures from above a paragraph's frame and the space before it,
    // less the space after the paragraph above (#1730). Half the leading of
    // that paragraph, 71 twips, stands between them too (D-1763-1).
    let style = "space-height: 25mm; background-grid: 5mm; border: 0.5pt solid #808080; \
                 padding: 4pt; space-before: 9pt; } paragraph { space-after: ";
    let text = "Draw it.\n\n#section(class: \"answer\")[A line.]\n";
    for (after, top) in [("0pt", 251), ("3pt", 191), ("12pt", 71)] {
        let paper = format!(".answer {{ display: space; {style}{after}; }}");
        let (document, _) = compile(&world(&paper, text));
        assert_eq!(backdrops(&document), [top], "{after}: {document}");
        // Around an answer, a table's frame, a border and padding above
        // the text in its cell, whose margin gives half of what the line
        // has beyond its text to the one below (D-1780-1).
        let key = format!(".answer {{ display: overlay; {style}{after}; }}");
        let (document, _) = compile(&world(&key, text));
        assert!(document.contains("<w:tbl>"), "{after}: {document}");
        assert_eq!(backdrops(&document), [-19], "{after}: {document}");
    }
    // At the top of a page that a section starts, the space before is whole,
    // whatever stands above; where the page breaks by itself, Word has none.
    let new = "Draw it.\n\n#section(class: \"new\")[#section(class: \"answer\")[A line.]]\n";
    let rest = "page wide { page-size: A4; } section.new { break-before: page(wide); }";
    let paper = format!(".answer {{ display: space; {style}12pt; }} {rest}");
    let (document, _) = compile(&world(&paper, new));
    assert!(document.matches("<w:sectPr").count() > 1, "{document}");
    assert_eq!(backdrops(&document), [180], "{document}");
    let paper = format!(
        ".answer {{ display: space; {style}0pt; }} page {{ page-size: A5; }} \
         section.tall {{ min-height: 170mm; }}"
    );
    let low = "#section(class: \"tall\")[Draw it.]\n\n#section(class: \"answer\")[A line.]\n";
    let (document, _) = compile(&world(&paper, low));
    assert_eq!(backdrops(&document), [0], "{document}");
    // The frame of a block inside is not the element's.
    let nested = "section.answer { background-grid: 5mm; border: 0.5pt solid #808080; \
                  padding: 4pt; } section.in { border: 1pt solid #000000; padding: 2pt; } \
                  paragraph { space-before: 0pt; space-after: 0pt; }";
    let text_in = "#section(class: \"answer\")[#section(class: \"in\")[A line.]]\n";
    let (document, _) = compile(&world(nested, text_in));
    assert_eq!(backdrops(&document), [-90], "{document}");
    // Nor where it looks the same.
    let alike = nested.replace(
        "border: 1pt solid #000000; padding: 2pt;",
        "border: 0.5pt solid #808080; padding: 4pt;",
    );
    let (document, _) = compile(&world(&alike, text_in));
    assert_eq!(backdrops(&document), [-90], "{document}");
    // Above centred text, the frame starts around the room above it; in a
    // cell, the grid stands up over that room.
    let centred = format!(".answer {{ display: overlay; align-content: center; {style}0pt; }}");
    let (document, _) = compile(&world(&centred, text));
    assert!(!document.contains("<w:tbl>"), "{document}");
    assert_eq!(backdrops(&document), [251], "{document}");
    let list = "Draw it.\n\n#section(class: \"answer\")[- A line.]\n";
    let (document, _) = compile(&world(&centred, list));
    assert!(document.contains("<w:tbl>"), "{document}");
    assert!(backdrops(&document)[0] < -400, "{document}");
    // Without a frame, from the text itself.
    let bare = ".answer { display: space; space-height: 25mm; background-grid: 5mm; \
                space-before: 9pt; } paragraph { space-after: 3pt; }";
    let (document, _) = compile(&world(bare, text));
    assert_eq!(backdrops(&document), [120], "{document}");
}

#[test]
fn an_empty_answer_sized_by_its_least_height_breaks_as_its_space_does() {
    let of = |breakable: bool| {
        let world = world(
            &format!(
                "figure.answer {{ display: overlay; min-height: 400mm; \
                 space-breakable: {breakable}; }}"
            ),
            "Find it.\n\n#figure(class: \"answer\")[]\n",
        );
        let (document, _) = compile(&world);
        let find = paragraph_with(&document, "Find it.").contains("<w:keepNext/>");
        assert!(find, "{document}");
        let paragraphs = paragraphs(&document);
        let heights = exact_empty(&paragraphs).into_iter().map(|p| {
            let (_, line) = p.split_once("w:line=\"").unwrap();
            line.split('"').next().unwrap().parse::<u32>().unwrap()
        });
        heights.sum::<u32>()
    };
    // 400mm in twips.
    assert!(of(true).abs_diff(22677) < 30, "{}", of(true));
    assert!(of(false) < 17000);
}

#[test]
fn text_of_an_answer_in_a_float_does_not_snap_to_the_page_in_word() {
    let of = |display: &str| {
        let world = world(
            &format!(
                "page {{ baseline-grid: 23pt; }}\nfigure.out {{ placement: auto; }}\n\
                 figure.answer {{ display: {display}; space-height: 20mm; }}"
            ),
            "Before.\n\n#figure(class: \"out\")[#figure(class: \"answer\")[Text.]]\n\nAfter.\n",
        );
        paragraph_with(&compile(&world).0, "Text.").contains("w:line=\"460\"")
    };
    assert_eq!((of("block"), of("overlay")), (false, false));
}

#[test]
fn an_answer_with_text_is_not_kept_with_what_follows_it() {
    let world = world(
        "figure.answer { display: overlay; min-height: 30mm; }",
        "Find it.\n\n#figure(class: \"answer\")[It is 4.]\n\nAfter.\n",
    );
    let (document, _) = compile(&world);
    // The text is kept with the rest of its own space, and that with
    // nothing.
    let paragraphs = paragraphs(&document);
    let rest = exact_empty(&paragraphs);
    assert_eq!(rest.len(), 1, "{document}");
    assert!(!rest[0].contains("<w:keepNext/>"), "{document}");
}

#[test]
fn what_a_block_leaves_empty_in_an_answer_keeps_its_lines() {
    let inner = "#section(class: \"in\")[Nine.]";
    let bodies = [
        format!("{inner}\n\nLast."),
        format!("First.\n\n{inner}"),
        format!("First.\n\n{inner}\n\nLast."),
        "First.\n\n#section(class: \"in\")[$ a = F / m $]\n\nLast.".to_owned(),
    ];
    for inner in [
        "min-height: 30mm;",
        "padding: 20mm 0pt 0pt 0pt;",
        "padding: 0pt 0pt 20mm 0pt;",
    ] {
        for body in &bodies {
            let text = format!("Find it.\n\n#section(class: \"answer\")[{body}]\n\nAfter.\n");
            let style = format!("rule-lines: 12; }} section.in {{ {inner}");
            let key = world(&format!(".answer {{ display: overlay; {style} }}"), &text);
            let paper = world(&format!(".answer {{ display: space; {style} }}"), &text);
            let total = |w: &World| ruled(w).iter().map(|l| l.0).sum::<u32>();
            assert_eq!(total(&paper), total(&key), "{inner} {body:?}");
        }
    }
}

#[test]
fn a_thin_empty_block_is_written() {
    let world = world(
        "figure.rule { min-height: 0.5pt; background: #000000; }",
        "Before.\n\n#figure(class: \"rule\")[]\n\nAfter.\n",
    );
    let (document, _) = compile(&world);
    assert_eq!(exact_empty(&paragraphs(&document)).len(), 1, "{document}");
}

#[test]
fn text_in_a_table_over_ruled_lines_leaves_them_to_the_same_text_below_it() {
    let text = "#let v = [It is 4.]\n\nFind it.\n\n#figure(class: \"answer\")[\
                #grid(column-tracks: (1fr, 1fr))[\n| #v | b |\n]\n\n#v]\n";
    let (_, key) = paper_and_key("rule-lines: 8;", text);
    let (document, _) = compile(&key);
    let table = document.find("</w:tbl>").unwrap();
    let ruled = |xml: &str| {
        let text = xml.split("<w:p>").find(|p| p.contains("It is 4.")).unwrap();
        text.contains("w:lineRule=\"exact\"")
    };
    assert!(!ruled(&document[..table]), "{document}");
    assert!(ruled(&document[table..]), "{document}");
}

#[test]
fn a_table_in_an_unbreakable_answer_keeps_with_its_space() {
    let table = "#grid(column-tracks: (1fr, 1fr))[\n| a | b |\n]";
    let text = format!("Find it.\n\n#figure(class: \"answer\")[See this.\n\n{table}]\n");
    for breakable in [true, false] {
        let style = format!("space-height: 60mm; space-breakable: {breakable};");
        let (document, _) = compile(&paper_and_key(&style, &text).1);
        for text in ["See this.", ">a<"] {
            let kept = paragraph_with(&document, text).contains("<w:keepNext/>");
            assert_eq!(kept, !breakable, "{text} {document}");
        }
    }
}

#[test]
fn a_framed_answer_with_a_list_or_a_table_has_one_frame() {
    let list = "See.\n\n- One.\n- Two.";
    let table = "See.\n\n#grid(column-tracks: (1fr, 1fr))[\n| a | b |\n]";
    for (body, tables) in [(list, 1), (table, 2)] {
        let text = format!("Find it.\n\n#figure(class: \"answer\")[{body}]\n\nAfter.\n");
        let style = "space-height: 60mm; padding: 4pt; border: 1pt solid #000000;";
        let (_, key) = paper_and_key(style, &text);
        let (document, _) = compile(&key);
        assert_eq!(document.matches("<w:tbl>").count(), tables, "{document}");
        assert!(!document.contains("<w:pBdr>"), "{document}");
        // The space left is in the frame, which no page divides.
        let lines = heights(&paragraphs(&document));
        assert_eq!(lines.len(), 1, "{document}");
        assert!((1_500..3_402).contains(&lines[0]), "{lines:?}");
        assert!(document.contains("<w:cantSplit/>"), "{document}");
        assert!(!reported(&key).0.contains(&"border".to_owned()));
    }
}

#[test]
fn a_rounded_answer_keeps_the_space_it_leaves() {
    let text = "Find it.\n\n#section(class: \"answer\")[See.]\n\nAfter.\n";
    for breakable in ["false", "true"] {
        let style = format!(
            "}} section.answer {{ display: overlay; space-height: 60mm; space-breakable: {breakable}; breakable: {breakable}; \
             padding: 4pt; border: 1pt solid #000000; border-radius: 4pt;"
        );
        let (_, key) = paper_and_key(&style, text);
        let (document, _) = compile(&key);
        let left: u32 = heights(&paragraphs(&document)).iter().sum();
        assert!((2_000..3_402).contains(&left), "{left}: {document}");
    }
}

/// The indent and width of the first table, in twentieths of a point.
fn first_table(document: &str) -> (u32, u32) {
    let table = document.split("<w:tbl>").nth(1).expect("a table");
    let number = |tag: &str| {
        let at = table.split(&format!("<{tag} w:w=\"")).nth(1)?;
        at.split('"').next()?.parse().ok()
    };
    (
        number("w:tblInd").unwrap_or(0),
        number("w:tblW").expect("a width"),
    )
}

#[test]
fn a_framed_answer_with_a_list_is_as_wide_as_its_box() {
    let list = "#figure(class: \"answer\")[See.\n\n- One.\n- Two.]";
    let framed = "space-height: 60mm; border: 1pt solid #000000;";
    let style = format!("{framed} width: 80mm;");
    let (_, key) = paper_and_key(&style, &format!("Find it.\n\n{list}\n"));
    let (_, width) = first_table(&compile(&key).0);
    assert!(width.abs_diff(4_535) <= 2, "{width}");
    let style = format!("{framed} }} .in {{ padding: 0pt 0pt 0pt 40pt;");
    let text = format!("Find it.\n\n#section(class: \"in\")[\n{list}\n]\n");
    let (_, key) = paper_and_key(&style, &text);
    let (indent, width) = first_table(&compile(&key).0);
    assert_eq!(indent, 800);
    assert!((indent + width).abs_diff(9_071) <= 2, "{width}");
}

#[test]
fn a_framed_answer_that_writes_nothing_keeps_its_space() {
    let body = "#section(class: \"in\")[]";
    let text = format!("Find it.\n\n#figure(class: \"answer\")[{body}]\n\nAfter.\n");
    let style = "space-height: 60mm; border: 1pt solid #000000; } \
                 .in { padding: 0pt 0pt 0pt 9pt;";
    let (_, key) = paper_and_key(style, &text);
    let (document, _) = compile(&key);
    let left: u32 = heights(&paragraphs(&document)).iter().sum();
    assert!((3_200..=3_402).contains(&left), "{left}: {document}");
}

#[test]
fn a_figure_in_a_framed_answer_stays_in_it() {
    let float = "#figure(class: \"up\")[Up there.]";
    let body = format!("See.\n\n- One.\n\n{float}\n");
    let text = format!("Find it.\n\n#figure(class: \"answer\")[\n{body}\n]\n\nAfter.\n");
    let style = "space-height: 60mm; border: 1pt solid #000000; } .up { placement: top;";
    let (_, key) = paper_and_key(style, &text);
    let (document, _) = compile(&key);
    assert!(!document.contains("<w:txbxContent>"), "{document}");
    let table = document.split("<w:tbl>").nth(1).expect("a table");
    let table = table.split("</w:tbl>").next().expect("its end");
    assert!(
        table.contains("One.") && table.contains("Up there."),
        "{document}"
    );
}

#[test]
fn a_table_that_ends_an_unbreakable_answer_is_not_tied_to_what_follows() {
    let table = "#grid(column-tracks: (1fr, 1fr))[\n| a | b |\n| c | d |\n| e | f |\n]";
    let text = format!("Find it.\n\n#figure(class: \"answer\")[{table}]\n\nAfter.\n");
    let (_, key) = paper_and_key("space-height: 5mm; space-breakable: false;", &text);
    let (document, _) = compile(&key);
    let row = |cell: &str| paragraph_with(&document, &format!(">{cell}<")).to_owned();
    assert!(row("a").contains("<w:keepNext/>"), "{document}");
    assert!(!row("e").contains("<w:keepNext/>"), "{document}");
}

#[test]
fn an_answer_with_a_header_has_its_space_once_in_its_table() {
    let world = world(
        "render card { header: strong(field(title)); body: slot(body); }\n\
         card { display: overlay; space-height: 60mm; border: 1pt solid #000000; }",
        "#element card(title: str) { kind: block\n body: blocks }\n\n\
         #card(title: \"Answer\")[See.]\n\nAfter.\n",
    );
    let (document, _) = compile(&world);
    let (table, after) = document.split_once("</w:tbl>").expect("a table");
    assert_eq!(heights(&paragraphs(table)).len(), 1, "{document}");
    assert!(heights(&paragraphs(after)).is_empty(), "{document}");
    assert!(!table.contains("<w:pBdr>"), "{document}");
}

#[test]
fn a_rounded_answer_with_a_list_has_one_frame() {
    let text = "Find it.\n\n#section(class: \"answer\")[See.\n\n- One.\n- Two.]\n";
    let style = "} section.answer { display: overlay; space-height: 60mm; padding: 4pt; border: 1pt solid #000000; \
                 border-radius: 4pt;";
    let (_, key) = paper_and_key(style, text);
    let (document, _) = compile(&key);
    assert!(!document.contains("<w:tbl>"), "{document}");
}

#[test]
fn a_block_in_a_narrow_framed_answer_is_as_wide_as_its_part_of_it() {
    let half = "#section(class: \"half\")[Half.]";
    let body = format!("See.\n\n- One.\n\n{half}");
    let text = format!("Find it.\n\n#figure(class: \"answer\")[\n{body}\n]\n");
    let style = "space-height: 60mm; width: 80mm; border: 1pt solid #000000; } \
                 .half { width: 50%;";
    let (_, key) = paper_and_key(style, &text);
    let (document, _) = compile(&key);
    let half = paragraph_with(&document, "Half.");
    if let Some(end) = half.split("w:right=\"").nth(1) {
        let end: u32 = end.split('"').next().unwrap().parse().unwrap();
        assert!(end < 2_400, "{half}");
    }
    let columns = "#section(class: \"two\")[\n= Notes\n\n";
    let answer = "#figure(class: \"answer\")[See.\n\n- One.\n- Two.]";
    let style = "space-height: 60mm; width: 50mm; border: 1pt solid #000000; } \
                 .two { columns: 2;";
    let (_, key) = paper_and_key(style, &format!("{columns}{answer}\n]\n"));
    let (indent, width) = first_table(&compile(&key).0);
    assert_eq!(indent, 0);
    assert!(width.abs_diff(2_835) <= 2, "{width}");
}

#[test]
fn a_framed_answer_keeps_its_sidenote_and_a_note_its_answer() {
    let list = "See.\n\n- One.\n- Two.";
    let page = "} page { margin-outer: 60mm; margin-column: 45mm;";
    // As in any table's cell, the note follows its paragraph.
    let text = "#figure(class: \"answer\")[See#sidenote[A note.] this.\n\n- One.]\n";
    let style = format!("space-height: 60mm; border: 1pt solid #000000; {page}");
    let (_, key) = paper_and_key(&style, text);
    let (document, _) = compile(&key);
    assert!(!document.contains("<w:txbxContent>"), "{document}");
    let (table, _) = document.split_once("</w:tbl>").expect("a table");
    assert!(table.contains("A note."), "{document}");
    // An answer in a note is text in its box, whatever its width.
    let answer = format!("#section(class: \"answer\")[{list}]");
    let text = format!("Find it.#sidenote[{answer}] Well.\n");
    let style = format!(
        "}} section.answer {{ display: overlay; space-height: 20mm; width: 30mm; \
         border: 1pt solid #000000; {page}"
    );
    let (_, key) = paper_and_key(&style, &text);
    let (document, _) = compile(&key);
    assert!(document.contains("<w:txbxContent>"), "{document}");
    assert!(!document.contains("<w:tbl>"), "{document}");
}

#[test]
fn a_framed_answer_shown_with_a_template_is_whole() {
    let element = "#element card(title: str) { kind: block\n body: blocks }\n\n\
                   #card(title: \"Answer\")[See.]\n\nAfter.\n";
    let card = "card { display: overlay; space-height: 60mm; space-breakable: false; \
                border: 1pt solid #000000; }";
    let header = "render card { header: strong(field(title)); body: slot(body); }\n";
    let grid = "render card { body: grid(\"x\", slot(body), columns: 2); }\n";
    for (template, tables) in [(header, 1), (grid, 2)] {
        let world = world(&format!("{template}{card}"), element);
        let (document, _) = compile(&world);
        assert_eq!(document.matches("<w:tbl>").count(), tables, "{document}");
        let rows = document.matches("<w:tr>").count();
        assert_eq!(
            document.matches("<w:cantSplit/>").count(),
            rows,
            "{document}"
        );
    }
}

#[test]
fn a_framed_answer_over_ruled_lines_breaks_as_its_rules_do() {
    let by = [
        ("rule-breakable: true", false),
        ("space-breakable: true", false),
        ("rule-breakable: false", true),
    ];
    for (breakable, whole) in by {
        let world = world(
            &format!(
                "render card {{ header: strong(field(title)); body: slot(body); }}\n\
                 card {{ display: overlay; rule-lines: 20; {breakable}; \
                 border: 1pt solid #000000; }}"
            ),
            "#element card(title: str) { kind: block\n body: blocks }\n\n\
             #card(title: \"Answer\")[See.]\n",
        );
        let (document, _) = compile(&world);
        let body = document.split("<w:tr>").nth(2).expect("a body row");
        assert_eq!(body.contains("<w:cantSplit/>"), whole, "{document}");
    }
}

#[test]
fn rows_of_whole_ruled_lines_are_as_tall_in_word() {
    let table = "#grid(column-tracks: (1fr, 1fr))[\n| a | b |\n| c | d |\n]";
    let text = format!("Find it.\n\n#figure(class: \"answer\")[{table}]\n");
    let (_, key) = paper_and_key("rule-lines: 4; } grid { grid-snap: rows;", &text);
    let (document, _) = compile(&key);
    assert_eq!(
        document.matches("<w:trHeight w:val=\"454\"").count(),
        2,
        "{document}"
    );
    assert_eq!(exact_empty(&paragraphs(&document)).len(), 2, "{document}");
    // Its cells have no margins above and below the text.
    let margins = document.split("<w:tcMar>").skip(1);
    let margins: Vec<&str> = margins
        .filter_map(|m| m.split("</w:tcMar>").next())
        .collect();
    assert_eq!(margins.len(), 4, "{document}");
    for margin in margins {
        assert!(margin.contains("<w:top w:w=\"0\""), "{margin}");
        assert!(margin.contains("<w:bottom w:w=\"0\""), "{margin}");
    }
}

#[test]
fn a_column_set_in_an_answer_leaves_the_lines_it_does_not_take() {
    let words = "word ".repeat(200);
    let text =
        format!("Find it.\n\n#figure(class: \"answer\")[#section(class: \"set\")[{words}]]\n");
    let empty = |columns: &str| {
        let style = format!("rule-lines: 20; }} .set {{ {columns}");
        let (_, key) = paper_and_key(&style, &text);
        exact_empty(&paragraphs(&compile(&key).0)).len()
    };
    // Three columns take a line more than the text does at full width.
    assert_eq!((empty(""), empty("columns: 3;")), (7, 6));
}

#[test]
fn a_footnote_in_a_column_set_takes_no_lines_of_its_answer() {
    let empty = |note: &str| {
        let words = "word ".repeat(100);
        let text = format!(
            "Find it.\n\n#figure(class: \"answer\")[#section(class: \"set\")[{words}{note}]]\n"
        );
        let (_, key) = paper_and_key("rule-lines: 20; } .set { columns: 2;", &text);
        exact_empty(&paragraphs(&compile(&key).0)).len()
    };
    let note = format!("#footnote[{}]", "note ".repeat(30));
    assert_eq!(empty(&note), empty(""));
}

#[test]
fn rows_in_a_cell_of_a_table_in_an_answer_keep_their_padding() {
    let inner = "#grid(class: \"in\")[\n#cell[a]\n#cell[b]\n]";
    let text =
        format!("Find it.\n\n#figure(class: \"answer\")[#grid[\n#cell[{inner}]\n#cell[c]\n]]\n");
    let style = "rule-lines: 8; } .in { grid-snap: rows; } cell { padding: 2mm;";
    let (_, key) = paper_and_key(style, &text);
    let (document, _) = compile(&key);
    assert_eq!(document.matches("<w:tbl>").count(), 2, "{document}");
    assert!(!document.contains("<w:trHeight"), "{document}");
    assert!(!document.contains("<w:top w:w=\"0\""), "{document}");
}

#[test]
fn whole_rows_in_a_cell_of_whole_rows_are_whole_lines_too() {
    let inner = "#grid[\n#cell[a]\n#cell[b]\n]";
    let text =
        format!("Find it.\n\n#figure(class: \"answer\")[#grid[\n#cell[{inner}]\n#cell[c]\n]]\n");
    let style = "rule-lines: 8; } grid { grid-snap: rows; } cell { padding: 2mm;";
    let (_, key) = paper_and_key(style, &text);
    let (document, _) = compile(&key);
    assert_eq!(document.matches("<w:trHeight").count(), 4, "{document}");
}

#[test]
fn a_formula_that_ends_an_answer_leaves_the_papers_lines() {
    let text = "Find it.\n\n#figure(class: \"answer\")[$ a = (b / c) / (d / e) $]\n";
    for spacing in 16..44 {
        let style = format!("rule-lines: 10; rule-spacing: {spacing}pt;");
        let (paper, key) = paper_and_key(&style, text);
        let total = |w: &World| ruled(w).iter().map(|l| l.0).sum::<u32>();
        assert!(total(&paper).abs_diff(total(&key)) < 30, "{spacing}");
    }
}

#[test]
fn an_answer_centred_in_its_space_keeps_the_space_once() {
    let text = "Find it.\n\n#section(class: \"answer\")[It is 4.]\n\nAfter.\n";
    let style = "} section.answer { display: overlay; min-height: 60mm; align-content: center;";
    let (_, key) = paper_and_key(style, text);
    let (document, _) = compile(&key);
    let kept = heights(&paragraphs(&document));
    // 60mm less the line, in two halves.
    assert_eq!(kept.len(), 2, "{document}");
    assert!(kept[0].abs_diff(kept[1]) <= 2, "{kept:?}");
    let total: u32 = kept.iter().sum();
    assert!((2_900..3_402).contains(&total), "{kept:?}");
    // Its frame goes around the room too, and the whole stays together.
    let (_, key) = paper_and_key(&format!("{style} border: 1pt solid #000000;"), text);
    let (document, _) = compile(&key);
    let kept = heights(&paragraphs(&document));
    assert!(kept.iter().sum::<u32>() < 3_402, "{kept:?} {document}");
    assert_eq!(document.matches("<w:pBdr>").count(), 3, "{document}");
    assert!(paragraph_with(&document, "It is 4.").contains("<w:keepNext/>"));
    // As in a space of its own height.
    let style = style.replace("min-height", "space-height");
    let (_, key) = paper_and_key(&style, text);
    assert_eq!(heights(&paragraphs(&compile(&key).0)).len(), 2);
}

#[test]
fn an_empty_answer_centred_over_ruled_lines_keeps_them() {
    let text = "Find it.\n\n#section(class: \"answer\")[]\n\nAfter.\n";
    let style = "} section.answer { display: overlay; rule-lines: 4; min-height: 100mm; \
                 align-content: center;";
    let (_, key) = paper_and_key(style, text);
    let (document, _) = compile(&key);
    assert_eq!(document.matches("<w:pBdr>").count(), 4, "{document}");
}
