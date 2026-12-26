//! Formulas in DOCX builds (SPEC §8.3, §11.2): Office Math that Word's
//! equation editor edits, inline in the line and displays as paragraphs
//! of their own in their block's style, numbered ones with their number
//! flush right; a formula that is one quantity alone is its text
//! (D-969-1).

use std::io::{Cursor, Read};

use folio::{Name, Target, World};

fn world(styles: &str, text: &str) -> World {
    let manifest = "[components]\nunits = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.notes]\ntargets = [\"docx\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world
        .set_source(
            "styles/main.fsty",
            &format!("doc {{ font: \"Source Serif 4\"; font-size: 11pt; }}\n{styles}"),
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// The document part and its other parts' names, and the build's
/// diagnostics.
fn compile(world: &World) -> (String, Vec<String>, Vec<String>) {
    let variant = Name::new("notes").unwrap();
    let compiled = folio::compile(world, Target::Docx, Some(&variant)).unwrap();
    let messages = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    let bytes = compiled.output.expect("a DOCX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut document = String::new();
    let mut names = Vec::new();
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).unwrap();
        let name = file.name().unwrap().into_owned();
        if name == "word/document.xml" {
            file.read_to_string(&mut document).unwrap();
        }
        names.push(name);
    }
    (document, names, messages)
}

/// The paragraphs of a document, in order, without the properties of those
/// that have some: a display formula's line spacing is a style of its own.
fn paragraphs(document: &str) -> Vec<&str> {
    document
        .split("<w:p>")
        .skip(1)
        .map(|p| &p[..p.find("</w:p>").unwrap()])
        .map(|p| match p.starts_with("<w:pPr>") {
            true => &p[p.find("</w:pPr>").unwrap() + 8..],
            false => p,
        })
        .collect()
}

#[test]
fn inline_formulas_are_equations_and_quantities_text() {
    let world = world(
        "",
        "Its speed is #qty(12, \"m s^-1\"), and $v = u + a t$ holds.\n",
    );
    let (document, _, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // A quantity alone is its text, its power raised, with narrow
    // no-break spaces where the pinned font has them (D-969-1).
    assert!(
        document.contains(">12\u{202f}m\u{202f}s</w:t>"),
        "{document}"
    );
    assert!(
        document.contains(
            r#"<w:vertAlign w:val="superscript"/></w:rPr><w:t xml:space="preserve">−1</w:t>"#
        ),
        "{document}"
    );
    // The formula is an equation in the line, between the text's runs,
    // its runs in Cambria Math.
    let paragraph = paragraphs(&document)[0];
    let math = paragraph.find("<m:oMath ").expect(paragraph);
    assert!(paragraph[..math].contains(", and </w:t>"), "{paragraph}");
    assert!(paragraph[math..].contains(" holds.</w:t>"), "{paragraph}");
    assert!(
        paragraph.contains(
            r#"<m:oMath xmlns:m="http://schemas.openxmlformats.org/officeDocument/2006/math">"#
        ),
        "{paragraph}"
    );
    assert!(
        paragraph.contains(
            r#"<m:r><w:rPr><w:rFonts w:ascii="Cambria Math" w:hAnsi="Cambria Math" w:eastAsia="Cambria Math" w:cs="Cambria Math"/></w:rPr><m:t xml:space="preserve">v</m:t></m:r>"#
        ),
        "{paragraph}"
    );
    assert!(!paragraph.contains("<w:i/>"), "{paragraph}");
}

/// The run beside a formula that is alone on its line, in no format of its
/// own.
const BESIDE: &str = "<w:r><w:t xml:space=\"preserve\">\u{200b}</w:t></w:r><m:oMath ";

#[test]
fn a_formula_alone_on_its_line_has_a_zero_width_space_beside_it() {
    // Word sets a formula with nothing beside it as a display, at full
    // size and centred (D-1892-1, #1892).
    let world = world(
        "strong { color: #c00000; border: 0.5pt solid #c00000; }\n",
        "$a = u \\/ w$\n\n\
         Text \\\n$b$ \\\nand $c$ beside.\n\n\
         + $d$\n\n\
         #grid(column-tracks: (auto, 1fr))[\n| $e$ | $f$ is text |\n]\n\n\
         *$g$*\n\n\
         $h$ $i$\n\n\
         #qty(12, \"m\")\n\n\
         $ j = k $\n",
    );
    let (document, _, _) = compile(&world);
    let with = |letter: &str| {
        let found = |p: &&str| p.contains(&format!(">{letter}</m:t>"));
        paragraphs(&document).into_iter().find(found).expect(letter)
    };
    for alone in ["a", "b", "d", "e"] {
        let paragraph = with(alone);
        assert_eq!(paragraph.matches(BESIDE).count(), 1, "{paragraph}");
    }
    // The one of the line between the breaks, not the one beside text.
    let lines = with("b");
    let beside = lines.find(BESIDE).unwrap();
    assert!(beside < lines.find(">b</m:t>").unwrap(), "{lines}");
    assert!(lines.find("<w:br/>").expect(lines) < beside, "{lines}");
    // In the colour of the formula's text.
    let coloured = with("g");
    let space = &coloured[..coloured.find('\u{200b}').expect(coloured)];
    let space = &space[space.rfind("<w:r>").unwrap()..];
    assert!(space.contains("C00000"), "{space}");
    assert!(!space.contains("w:bdr"), "{space}");
    // Text beside a formula, if only a space, keeps it inline; a quantity
    // is text; a display stays one.
    for other in ["f", "h", "j"] {
        assert!(!with(other).contains('\u{200b}'), "{}", with(other));
    }
    assert_eq!(document.matches('\u{200b}').count(), 5, "{document}");
}

#[test]
fn a_drawings_label_that_is_a_formula_has_a_zero_width_space_beside_it() {
    let world = world(
        "draw { export-as: native; }\n",
        "#draw(width: 4cm, alt: \"A force\")[#arrow((0, 0), (3, 0), label: $F$)]\n",
    );
    let (document, _, _) = compile(&world);
    let label = document.find(">F</m:t>").expect(&document);
    let start = document[..label].rfind("<w:p>").unwrap();
    assert!(document[start..label].contains('\u{200b}'), "{document}");
}

#[test]
fn a_drawings_label_has_a_box_as_tall_as_word_sets_it() {
    // Word cuts what reaches past a label's box, and its math font is
    // taller than Folio's (D-1900-1, #1900).
    let world = world(
        "draw { export-as: native; font-size: 11pt; }\n",
        "#draw(width: 6cm, alt: \"Two forces\")[\
         #arrow((0, 0), (4, 0), label: $F / 2$)\
         #arrow((0, 0), (0, 2), label: $W = m g$)\
         ]\n",
    );
    let (document, _, _) = compile(&world);
    let number = |text: &str, key: &str| -> f64 {
        let at = text.find(key).expect(text) + key.len();
        let rest = &text[at..];
        rest[..rest.find('"').unwrap()].parse().unwrap()
    };
    let mut boxes = document.split("<wps:cNvSpPr txBox=\"1\"/>").skip(1);
    for _ in 0..2 {
        let label = boxes.next().expect(&document);
        assert!(label.contains("w:lineRule=\"exact\""), "{label}");
        let line = number(label, "w:line=\"") / 20.0;
        let height = number(label, " cy=\"") / 12_700.0;
        // The baseline is four fifths of the line down. In Word's PDF 11pt
        // Cambria Math reached 11.8pt above that of `F / 2` and 5.5pt
        // below it, and `W = m g` 8pt and 2.6pt.
        let (above, below) = match label.contains("m:den") {
            true => (12.0, 6.0),
            false => (9.5, 3.0),
        };
        assert!(line * 0.8 > above, "{line}: {label}");
        assert!(height - line * 0.8 > below, "{height}: {label}");
    }
    assert!(boxes.next().is_none(), "{document}");
}

#[test]
fn a_drawing_in_word_is_as_large_as_its_labels_need() {
    // Word sizes a group by what it holds, and moved a label where that was
    // more than the group said (#1900), so the group says it.
    let world = world(
        "draw { export-as: native; font-size: 11pt; }\n",
        "#draw(width: 6cm, alt: \"A force\")[\
         #arrow((0, 0), (4, 0), label: $F / 2$)\
         ]\n",
    );
    let (document, _, _) = compile(&world);
    let number = |text: &str, key: &str| -> i64 {
        let at = text.find(key).expect(text) + key.len();
        let rest = &text[at..];
        rest[..rest.find('"').unwrap()].parse().unwrap()
    };
    let extent = number(&document[document.find("<wp:extent").unwrap()..], " cy=\"");
    let group = &document[document.find("<wpg:grpSpPr>").unwrap()..];
    let top = number(&group[group.find("<a:chOff").unwrap()..], " y=\"");
    assert_eq!(number(group, " cy=\""), extent);
    assert_eq!(
        number(&group[group.find("<a:chExt").unwrap()..], " cy=\""),
        extent
    );
    let label = document.split("<wps:cNvSpPr txBox=\"1\"/>").nth(1);
    let label = label.expect(&document);
    let (y, height) = (number(label, " y=\""), number(label, " cy=\""));
    assert!(top < 0, "{document}");
    assert!(y >= top && y + height <= top + extent, "{document}");
}

#[test]
fn a_line_on_a_grid_holds_a_drawing_whose_labels_need_room() {
    // Word clips what an exact line does not hold.
    let world = world(
        "page { baseline-grid: 1pt; }\n\
         draw { export-as: native; font-size: 11pt; }\n",
        "#draw(width: 6cm, alt: \"A force\")[\
         #arrow((0, 0), (4, 0), label: $F / 2$)\
         ]\n",
    );
    let (document, _, _) = compile(&world);
    let number = |text: &str, key: &str| -> f64 {
        let at = text.find(key).expect(text) + key.len();
        let rest = &text[at..];
        rest[..rest.find('"').unwrap()].parse().unwrap()
    };
    let paragraph = &document[document.find("<w:p>").unwrap()..];
    let line = number(paragraph, "w:line=\"") / 20.0;
    let extent = &paragraph[paragraph.find("<wp:extent").unwrap()..];
    let height = number(extent, " cy=\"") / 12_700.0;
    let group = &paragraph[paragraph.find("<a:chOff").unwrap()..];
    assert!(number(group, " y=\"") < 0.0, "{document}");
    assert!(paragraph.contains("w:lineRule=\"exact\""), "{document}");
    assert!(line >= height, "{line} {height}: {document}");
}

#[test]
fn a_drawing_with_room_at_its_foot_stands_as_high_in_its_line() {
    // Word stands a drawing's foot on the line, so what its label needs
    // below the foot lowers it.
    let world = world(
        "draw { export-as: native; font-size: 11pt; }\narrow { label-side: right; }\n",
        "Text #draw(width: 6cm, alt: \"A force\")[\
         #arrow((0, 0), (4, 0), label: $F / 2$)\
         ]\n",
    );
    let (document, _, _) = compile(&world);
    let run = &document[..document.find("<mc:AlternateContent").unwrap()];
    let run = &run[run.rfind("<w:r>").unwrap()..];
    assert!(run.contains("<w:position w:val=\"-"), "{run}: {document}");
}

#[test]
fn a_drawings_text_label_of_several_lines_keeps_their_distance() {
    let world = world(
        "draw { export-as: native; font-size: 11pt; leading: 23pt; }\n",
        "#draw(width: 6cm, alt: \"Lines\")[\
         #arrow((0, 0), (4, 0), label: [one \\ two])\
         ]\n",
    );
    let (document, _, _) = compile(&world);
    let label = document.split("<wps:cNvSpPr txBox=\"1\"/>").nth(1);
    let label = label.expect(&document);
    // 23pt of leading and the 15.1pt of the font's line.
    assert!(
        label.contains("w:line=\"762\" w:lineRule=\"exact\""),
        "{label}"
    );
}

#[test]
fn a_drawings_label_of_several_lines_has_room_above_its_middle() {
    // Word sets a formula of several lines centred on its axis, not with
    // the baseline of its first line (D-1900-1).
    let world = world(
        "draw { export-as: native; font-size: 11pt; }\n",
        "#draw(width: 6cm, alt: \"Lines\")[\
         #arrow((0, 0), (4, 0), label: $a = 1 \\ b = 2 \\ c = 3$)\
         ]\n",
    );
    let (document, _, _) = compile(&world);
    let label = document.split("<wps:cNvSpPr txBox=\"1\"/>").nth(1);
    let label = label.expect(&document);
    let line = label.split("w:line=\"").nth(1).expect(label);
    let line: f64 = line[..line.find('"').unwrap()].parse().unwrap();
    assert!(label.contains("m:eqArr"), "{label}");
    // Three lines of 13pt or so: half of them, and the axis's height.
    assert!(line / 20.0 * 0.8 > 22.0, "{line}: {label}");
}

#[test]
fn inline_formulas_take_the_format_of_their_text() {
    // A formula in coloured, larger, bold text has that colour, size and
    // weight on its runs, beside the math font, as the text's runs have
    // (#1020); its letters stay as OMML sets them, not italic by the text.
    let world = world(
        "$warn: #c00000;\n",
        "Plain $x$, then #styled(color: tok.warn, font-size: 14pt, font-weight: 700, \
         font-style: \"italic\")[so $v = u + a t$ holds].\n",
    );
    let (document, _, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let paragraph = paragraphs(&document)[0];
    let runs: Vec<&str> = paragraph
        .split("<m:r>")
        .skip(1)
        .map(|r| &r[..r.find("</m:r>").unwrap()])
        .collect();
    let text = |run: &str| run[run.find("<m:t").unwrap()..].to_owned();
    let plain = runs
        .iter()
        .find(|r| text(r).contains(">x<"))
        .expect(paragraph);
    assert!(!plain.contains("<w:color"), "{plain}");
    assert!(!plain.contains("<w:sz "), "{plain}");
    let styled = runs
        .iter()
        .find(|r| text(r).contains(">v<"))
        .expect(paragraph);
    assert!(
        styled.contains(
            r#"<w:rFonts w:ascii="Cambria Math" w:hAnsi="Cambria Math" w:eastAsia="Cambria Math" w:cs="Cambria Math"/><w:b/><w:bCs/><w:color w:val="C00000"/><w:sz w:val="28"/><w:szCs w:val="28"/></w:rPr>"#
        ),
        "{styled}"
    );
    assert!(!styled.contains("<w:i/>"), "{styled}");
    // Every run of the formula has it.
    let formula = &paragraph[paragraph.rfind("<m:oMath ").unwrap()..];
    let formula = &formula[..formula.find("</m:oMath>").unwrap()];
    assert_eq!(
        formula.matches("<m:r>").count(),
        formula.matches(r#"<w:color w:val="C00000"/>"#).count(),
        "{formula}"
    );
}

#[test]
fn displays_are_paragraphs_of_their_block_style() {
    let world = world(
        "math { export-name: \"Equation\"; }\n",
        "Before.\n\n$ s = (u + v) / 2 t $\n\nAfter.\n",
    );
    let (document, names, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let paragraphs = paragraphs(&document);
    assert_eq!(paragraphs.len(), 3, "{document}");
    let display = paragraphs[1];
    assert!(
        document.contains(r#"<w:pPr><w:pStyle w:val="Equation"/></w:pPr><m:oMathPara "#),
        "{document}"
    );
    assert!(
        display.contains(r#"<m:oMathParaPr><m:jc m:val="centerGroup"/></m:oMathParaPr><m:oMath>"#),
        "{display}"
    );
    assert!(display.contains("<m:f><m:num>"), "{display}");
    // No picture of it.
    assert!(
        !names.iter().any(|n| n.starts_with("word/media/")),
        "{names:?}"
    );
    assert!(!document.contains("<w:drawing>"), "{document}");
}

#[test]
fn numbered_displays_set_their_number_flush_right() {
    let world = world(
        "math { numbering: \"(1)\"; }\n",
        "$ v = u + a t $\n\n\
         $ s &= u t + 1/2 a t^2 <eq:s> \\\n  v^2 &= u^2 + 2 a s <eq:suvat> $\n",
    );
    let (document, _, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // The bookmarks of the lines' labels, around their numbers (#108),
    // are another test's.
    let document = without_bookmarks(&document);
    let paragraphs = paragraphs(&document);
    // The whole display numbered: as Word numbers an equation, one
    // `m:oMathPara` alone in its paragraph, so that Word sets it as a
    // display, its formula the row of an equation array with its number
    // after `#`, which Word sets flush right (#1071).
    let first = paragraphs[0];
    assert!(!first.contains("w:ptab"), "{first}");
    assert!(first.starts_with("<m:oMathPara "), "{first}");
    assert!(first.ends_with("</m:oMathPara>"), "{first}");
    assert!(
        first.contains("<m:oMath><m:eqArr><m:eqArrPr><m:maxDist m:val=\"1\"/></m:eqArrPr><m:e>"),
        "{first}"
    );
    assert_eq!(first.matches("<m:e>").count(), 1, "{first}");
    // The number a `SEQ` field between its pattern's text (SPEC §11.2),
    // a complex field of math runs, which hold a run's content.
    let props = "<m:rPr><m:nor/></m:rPr><w:rPr><w:rFonts w:ascii=\"Cambria Math\" \
                 w:hAnsi=\"Cambria Math\" w:eastAsia=\"Cambria Math\" w:cs=\"Cambria Math\"/></w:rPr>";
    let run = |text: &str| format!("<m:r>{props}<m:t xml:space=\"preserve\">{text}</m:t></m:r>");
    let char = |kind: &str| format!("<m:r>{props}<w:fldChar w:fldCharType=\"{kind}\"/></m:r>");
    let number = format!(
        ">#</m:t></m:r>{}{}<m:r>{props}<w:instrText xml:space=\"preserve\"> SEQ Equation \\* ARABIC </w:instrText></m:r>\
         {}{}{}{}</m:e></m:eqArr></m:oMath></m:oMathPara>",
        run("("),
        char("begin"),
        char("separate"),
        run("1"),
        char("end"),
        run(")"),
    );
    assert!(first.ends_with(&number), "{first}");
    // Lines that align, each numbered on its own, are one equation array
    // with their numbers after `#` (#1025).
    assert_eq!(paragraphs.len(), 2, "{document}");
    let second = paragraphs[1];
    assert!(second.contains("<m:maxDist m:val=\"1\"/>"), "{second}");
    assert_eq!(second.matches(">#</m:t>").count(), 2, "{second}");
    assert!(second.contains(">(2)</m:t>"), "{second}");
    assert!(second.contains(">(3)</m:t>"), "{second}");
    // A display shows the limits of a sum below and above it.
    let world = world_display("$ sum_(i=1)^n i $");
    let (document, _, _) = compile(&world);
    assert!(
        document.contains(r#"<m:limLoc m:val="undOvr"/>"#),
        "{document}"
    );
}

fn world_display(text: &str) -> World {
    world("", &format!("{text}\n"))
}

#[test]
fn aligned_lines_are_an_equation_array() {
    let world = world_display("$ s &= u t \\\n  v &= u + a t $");
    let (document, _, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert!(document.contains("<m:oMath><m:eqArr><m:e>"), "{document}");
    assert_eq!(document.matches("&amp;=").count(), 2, "{document}");
}

#[test]
fn vectors_take_the_stylesheet_style() {
    let (document, _, _) = compile(&world_display("$ vec(F) = m vec(a) $"));
    assert!(
        document.contains(r#"<m:rPr><m:sty m:val="b"/></m:rPr>"#),
        "{document}"
    );
    let (document, _, _) = compile(&world(
        "math.vector { math-style: arrow; }\n",
        "$ vec(F) = m vec(a) $\n",
    ));
    assert!(
        document.contains("<m:acc><m:accPr><m:chr m:val=\"\u{20D7}\"/>"),
        "{document}"
    );
}

#[test]
fn numbers_take_the_language_decimal_marker() {
    let world = world(
        "doc { lang: \"pl\"; }\n",
        "$ g = 9.81 + qty(1.5, \"m\") $\n",
    );
    let (document, _, _) = compile(&world);
    assert!(document.contains("9,81"), "{document}");
    assert!(document.contains("1,5"), "{document}");
}

#[test]
fn lines_numbered_on_their_own_leave_the_others_centred() {
    let world = world(
        "math { numbering: \"(1)\"; }\n",
        "$ a = b \\\n  c = d <eq:c> \\\n  e = f $\n",
    );
    let (document, _, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let paragraphs = paragraphs(&document);
    assert_eq!(paragraphs.len(), 3, "{document}");
    assert!(
        paragraphs[0].starts_with("<m:oMathPara "),
        "{}",
        paragraphs[0]
    );
    // The numbered line a display of its own, numbered after `#` in its
    // one row (#1071).
    assert!(
        paragraphs[1].starts_with("<m:oMathPara "),
        "{}",
        paragraphs[1]
    );
    assert!(
        paragraphs[1].contains("> SEQ Equation \\* ARABIC </w:instrText></m:r>"),
        "{}",
        paragraphs[1]
    );
    assert!(paragraphs[1].contains(">#</m:t>"), "{}", paragraphs[1]);
    assert!(!paragraphs[1].contains("w:ptab"), "{}", paragraphs[1]);
    assert!(
        paragraphs[2].starts_with("<m:oMathPara "),
        "{}",
        paragraphs[2]
    );
}

/// The document without its bookmarks' starts and ends.
fn without_bookmarks(document: &str) -> String {
    let mut out = String::new();
    let mut rest = document;
    while let Some(at) = rest.find("<w:bookmark") {
        out.push_str(&rest[..at]);
        let end = rest[at..].find("/>").expect("a bookmark mark is empty");
        rest = &rest[at + end + 2..];
    }
    out.push_str(rest);
    out
}

#[test]
fn aligned_lines_numbered_on_their_own_stay_aligned() {
    // A three-line display that aligns, only its middle line numbered:
    // one paragraph of one equation array, which keeps the alignment
    // points of every line, the number in the middle line's row after
    // `#`, which Word sets flush right (#1025).
    let world = world(
        "math { numbering: \"(1)\"; }\n",
        "$ v = u + a t $\n\n\
         $ s &= u t + 1/2 a t^2 \\\n  v &= u + a t <eq:v> \\\n  v^2 &= u^2 + 2 a s $\n\n\
         $ F = m a $\n",
    );
    let (document, _, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let paragraphs = paragraphs(&document);
    assert_eq!(paragraphs.len(), 3, "{document}");
    let display = paragraphs[1];
    assert!(display.starts_with("<m:oMathPara "), "{display}");
    assert_eq!(display.matches("<m:oMathPara ").count(), 1, "{display}");
    assert_eq!(display.matches("<m:oMath>").count(), 1, "{display}");
    let rows = display
        .split("<m:eqArr>")
        .nth(1)
        .and_then(|a| a.split("</m:eqArr>").next())
        .unwrap_or_else(|| panic!("an equation array: {display}"));
    assert!(
        rows.starts_with("<m:eqArrPr><m:maxDist m:val=\"1\"/></m:eqArrPr>"),
        "{rows}"
    );
    // Every line's alignment point in the one array.
    assert_eq!(rows.matches("&amp;=").count(), 3, "{rows}");
    // The number at the end of the middle line's row, after a `#`, each a
    // run of its own; the other rows without one.
    assert_eq!(rows.matches(">#</m:t>").count(), 1, "{rows}");
    let middle = &rows[rows.match_indices("&amp;=").nth(1).unwrap().0
        ..rows.match_indices("&amp;=").nth(2).unwrap().0];
    // The line's bookmark stands between them (#1040).
    let number = middle
        .split("<m:t xml:space=\"preserve\">#</m:t></m:r>")
        .nth(1)
        .unwrap_or_else(|| panic!("a `#`: {middle}"));
    assert!(number.starts_with("<w:bookmarkStart "), "{number}");
    assert!(
        number.contains(
            "<m:r><m:rPr><m:nor/></m:rPr><w:rPr><w:rFonts w:ascii=\"Cambria Math\" \
             w:hAnsi=\"Cambria Math\" w:eastAsia=\"Cambria Math\" w:cs=\"Cambria Math\"/>\
             </w:rPr><m:t xml:space=\"preserve\">(2)</m:t></m:r><w:bookmarkEnd "
        ),
        "{number}"
    );
    // And end its row.
    assert!(number.contains("\"/></m:e><m:e>"), "{number}");
    assert!(!display.contains("w:ptab"), "{display}");
    // Its number is text, so the next display's `SEQ` field restarts at
    // its own value.
    assert!(
        paragraphs[2].contains("> SEQ Equation \\* ARABIC \\r 3 </w:instrText></m:r>"),
        "{}",
        paragraphs[2]
    );
}

#[test]
fn a_reference_to_a_line_of_a_numbered_array_links_to_its_number() {
    // An aligned display numbered line by line is one equation array; a
    // labelled line's bookmark stands around its number in its row, and
    // a reference to the line links to it (#1040).
    let world = world(
        "math { numbering: \"(1)\"; }\n",
        "$ s &= u t + 1/2 a t^2 \\\n  v &= u + a t <eq:v> \\\n  v^2 &= u^2 + 2 a s $\n\n\
         See @eq:v.\n",
    );
    let (document, _, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let paragraphs = paragraphs(&document);
    let display = paragraphs[0];
    let start = display
        .find(r#"<w:bookmarkStart w:id=""#)
        .unwrap_or_else(|| panic!("a bookmark: {display}"));
    let id = &display[start..]
        .split('"')
        .nth(1)
        .unwrap_or_else(|| panic!("an id: {display}"));
    let bookmark = format!(r#"<w:bookmarkStart w:id="{id}" w:name="eq_v"/>"#);
    assert!(
        display.contains(&format!(
            ">#</m:t></m:r>{bookmark}<m:r><m:rPr><m:nor/></m:rPr>"
        )),
        "{display}"
    );
    let end = format!(r#"<w:bookmarkEnd w:id="{id}"/>"#);
    assert!(
        display.contains(&format!(">(1)</m:t></m:r>{end}</m:e>")),
        "{display}"
    );
    assert_eq!(display.matches("<w:bookmarkStart ").count(), 1, "{display}");
    assert!(
        paragraphs[1].contains(r#"> HYPERLINK \l &quot;eq_v&quot; <"#),
        "{}",
        paragraphs[1]
    );
}

#[test]
fn a_numbered_display_keeps_its_bookmark_around_its_field() {
    // A labelled display numbered as a whole: its bookmark stands around
    // its number's `SEQ` field in its row, and a reference to it is a
    // `REF` field to the bookmark, as before the number moved into the
    // equation (#1040, #1071).
    let world = world(
        "math { numbering: \"(1)\"; }\n",
        "$ F = m a <eq:f> $\n\nSee @eq:f.\n",
    );
    let (document, _, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let paragraphs = paragraphs(&document);
    let display = paragraphs[0];
    assert!(display.starts_with("<m:oMathPara "), "{display}");
    let start = display
        .find(r#"<w:bookmarkStart w:id=""#)
        .unwrap_or_else(|| panic!("a bookmark: {display}"));
    let id = &display[start..]
        .split('"')
        .nth(1)
        .unwrap_or_else(|| panic!("an id: {display}"));
    let bookmark = format!(r#"<w:bookmarkStart w:id="{id}" w:name="eq_f"/>"#);
    let field = display
        .split(bookmark.as_str())
        .nth(1)
        .unwrap_or_else(|| panic!("the bookmark: {display}"));
    assert!(field.starts_with("<m:r><m:rPr><m:nor/></m:rPr>"), "{field}");
    let field = field
        .split(&format!("<w:bookmarkEnd w:id=\"{id}\"/>"))
        .next()
        .unwrap_or_default();
    assert!(field.starts_with("<m:r>"), "{field}");
    assert!(
        field.contains("<w:fldChar w:fldCharType=\"begin\"/>"),
        "{field}"
    );
    assert!(field.contains("> SEQ Equation \\* ARABIC <"), "{field}");
    assert!(
        field.ends_with("<w:fldChar w:fldCharType=\"end\"/></m:r>"),
        "{field}"
    );
    assert!(paragraphs[1].contains("> REF eq_f "), "{}", paragraphs[1]);
}

#[test]
fn a_display_numbered_as_a_whole_sets_its_number_beside_its_lines() {
    // Lines numbered as a whole: an equation array of the lines in the
    // one row of the numbered array, so that Word sets the number beside
    // them all, not beside the first (#1071).
    let world = world("math { numbering: \"(1)\"; }\n", "$ a = b \\\n  c = d $\n");
    let (document, _, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let paragraphs = paragraphs(&document);
    assert_eq!(paragraphs.len(), 1, "{document}");
    let display = paragraphs[0];
    assert!(display.starts_with("<m:oMathPara "), "{display}");
    assert_eq!(display.matches("<m:eqArr>").count(), 2, "{display}");
    assert_eq!(display.matches(">#</m:t>").count(), 1, "{display}");
    let outer = display.split("<m:eqArr>").nth(1).unwrap_or_default();
    // The outer array's one row holds the inner array of the two lines,
    // then the number.
    assert!(
        outer.starts_with("<m:eqArrPr><m:maxDist m:val=\"1\"/></m:eqArrPr><m:e>"),
        "{outer}"
    );
    let inner = display.split("<m:eqArr>").nth(2).unwrap_or_default();
    let inner = inner.split("</m:eqArr>").next().unwrap_or_default();
    assert_eq!(inner.matches("<m:e>").count(), 2, "{inner}");
    assert!(!inner.contains(">#</m:t>"), "{inner}");
}

#[test]
fn formulas_in_character_styles_take_their_look_directly() {
    // A formula in an inline element with an export name takes what the
    // character style gives its text as direct formatting, without naming
    // the style, whose id a Word template may change (#1020).
    let world = world(
        "strong { export-name: \"Key Term\"; color: #c00000; }\n",
        "A *force $F = m a$ acts*.\n",
    );
    let (document, _, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let paragraph = paragraphs(&document)[0];
    assert!(
        paragraph.contains(r#"<w:rStyle w:val="KeyTerm"/>"#),
        "{paragraph}"
    );
    let start = paragraph.find("<m:oMath ").expect(paragraph);
    let formula = &paragraph[start..paragraph.find("</m:oMath>").unwrap()];
    assert!(!formula.contains("<w:rStyle"), "{formula}");
    assert!(formula.contains("<w:b/>"), "{formula}");
    assert_eq!(
        formula.matches("<m:r>").count(),
        formula.matches(r#"<w:color w:val="C00000"/>"#).count(),
        "{formula}"
    );
}
