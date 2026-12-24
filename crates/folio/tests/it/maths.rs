//! Maths through the whole pipeline (SPEC §8.2): inline formulas sized in
//! their lines and broken only after relations and binary operators,
//! displays as the content of their blocks with their numbers, and the
//! characters the math font cannot set as warnings.

use folio::{Abs, FragmentItem, Lines, Severity, Target, Text, World};

/// The page is 100mm wide with 10mm margins: lines are 80mm wide.
const PAGE: &str = "page { page-size: (100mm, 150mm); margin-inner: 10mm; margin-outer: 10mm; }\n";

fn world(style: &str, text: &str) -> World {
    let manifest = "[components]\nunits = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            &format!("{PAGE}doc {{ font: \"Source Serif 4\"; font-size: 10pt; }}\n{style}"),
        )
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn lines(world: &World) -> Lines {
    folio::lines(world, Target::Pdf, None).unwrap().unwrap()
}

fn text(world: &World) -> Text {
    folio::text(world, Target::Pdf, None).unwrap().unwrap()
}

/// For each line of a paragraph, the chunks of formulas it holds, as
/// (formula, chunk).
fn chunks_by_line(world: &World, index: usize) -> Vec<Vec<(usize, usize)>> {
    let text = text(world);
    let paragraph = &text.paragraphs[index];
    let layout = &lines(world).paragraphs[index];
    layout
        .lines
        .iter()
        .map(|line| {
            paragraph
                .objects
                .iter()
                .filter(|o| line.range.contains(&o.at))
                .filter_map(|o| o.math.map(|m| (m.formula, m.chunk)))
                .collect()
        })
        .collect()
}

#[test]
fn an_inline_formula_breaks_only_after_relations_and_binary_operators() {
    let world = world(
        "",
        "The sum is $a + b + c + d + e + f + g + h + i + j + k + l + m + n + o + p = q r s t u v w x$ here.\n",
    );
    let maths = lines(&world).maths;
    let by_line = chunks_by_line(&world, 0);
    assert!(by_line.len() > 1, "the formula is longer than a line");
    // Every line that ends inside the formula ends after a chunk that may
    // break, and the formula's chunks are in order across lines.
    let laid = match &maths.formulas[0] {
        Some(folio::layout::LaidMath::Inline(math)) => math.clone(),
        other => panic!("an inline formula, not {other:?}"),
    };
    let mut seen = Vec::new();
    for line in &by_line[..by_line.len() - 1] {
        if let Some(&(_, chunk)) = line.last() {
            seen.extend(line.iter().map(|&(_, c)| c));
            if chunk + 1 < laid.chunks.len() {
                assert!(laid.chunks[chunk].after.is_some());
            }
        }
    }
    seen.extend(by_line.last().unwrap().iter().map(|&(_, c)| c));
    assert_eq!(seen, (0..laid.chunks.len()).collect::<Vec<_>>());
    // `q r s t u v w x` is one chunk: a product does not break.
    assert_eq!(laid.chunks.len(), 17);
    let last = laid.chunks.last().unwrap();
    assert!(last.after.is_none());
    // Each break after `+` costs TeX's \binoppenalty, after `=` its
    // \relpenalty.
    assert_eq!(laid.chunks[0].after.unwrap().penalty, 700);
    assert_eq!(laid.chunks[15].after.unwrap().penalty, 500);
}

#[test]
fn a_formula_binds_to_the_text_it_touches() {
    // At this width the formula and its hyphenated word would end a line;
    // they stay together.
    let world = world(
        "",
        "The quantities measured along the direction of motion are on the $x$-axis and the rest on $y$, \
         the vertical.\n",
    );
    let text = text(&world);
    let paragraph = &text.paragraphs[0];
    let s = paragraph.shaped.text();
    for line in &lines(&world).paragraphs[0].lines {
        let start = &s[line.range.start..];
        assert!(
            !start.starts_with('-'),
            "a line starts with the hyphen after a formula"
        );
        assert!(
            !start.starts_with(','),
            "a line starts with the comma after a formula"
        );
    }
}

#[test]
fn a_display_is_its_block_with_its_numbers() {
    let world = world(
        "math { numbering: \"(1)\"; }\n",
        "Text.\n\n$ E = m c^2 $\n\n$ v &= u + a t <eq:v> \\\n s &= u t <eq:s> $\n",
    );
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        compiled
            .diagnostics
            .iter()
            .all(|d| d.severity != Severity::Error),
        "{:?}",
        compiled.diagnostics
    );
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let mut texts = Vec::new();
    collect_texts(&pages.pages[0].fragment, &mut texts);
    for number in ["(1)", "(2)", "(3)"] {
        assert!(texts.iter().any(|t| t == number), "{number} in {texts:?}");
    }
    // The formulas' letters are set in their math alphabet.
    assert!(texts.iter().any(|t| t == "𝐸"), "{texts:?}");
}

fn collect_texts(fragment: &folio::Fragment, out: &mut Vec<String>) {
    for (_, item) in fragment.items.iter() {
        match item {
            FragmentItem::Group(group) => collect_texts(group, out),
            FragmentItem::Text(run) => out.push(run.text.to_string()),
            _ => {}
        }
    }
}

#[test]
fn a_character_the_math_font_cannot_set_is_a_warning() {
    let world = world("", "A symbol $x ☃ y$ here.\n");
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let warning = compiled
        .diagnostics
        .iter()
        .find(|d| d.message.contains("has no glyph"))
        .expect("a warning");
    assert_eq!(warning.severity, Severity::Warning);
    assert_eq!(
        warning.message,
        "the math font New Computer Modern Math has no glyph for `☃`, so it is left out"
    );
}

/// In a LaTeX formula, the warning points at the character or command
/// that wrote what the font cannot set, as its errors do, not at the whole
/// formula (#721).
#[test]
fn a_missing_glyph_in_a_latex_formula_points_at_it() {
    let world = world("", "A symbol $:tex x \\alpha ☃ y$ here.\n");
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let warning = compiled
        .diagnostics
        .iter()
        .find(|d| d.message.contains("has no glyph"))
        .expect("a warning");
    let location = folio::diag::locate(&world, warning.span).unwrap();
    let source = world.source(&location.path).unwrap();
    assert_eq!(&source.text()[location.bytes], "☃");
}

#[test]
fn an_inline_formula_is_as_tall_as_its_line_needs() {
    let world = world("", "A fraction $1/2$ and a letter $x$.\n");
    let maths = lines(&world).maths;
    let size = |i: usize| match &maths.formulas[i] {
        Some(folio::layout::LaidMath::Inline(math)) => math.chunks[0].ascent,
        _ => Abs::zero(),
    };
    assert!(size(0) > size(1));
}

#[test]
fn a_formula_s_glyphs_lead_back_to_their_nodes() {
    let world = world("", "Speed $v = alpha t$ here.\n\n$ sqrt(x) $\n");
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let mut found = Vec::new();
    for placed in folio::span_map::glyphs(&pages.pages[0].fragment) {
        let text = placed.text();
        if ["𝑣", "𝛼", "√", "𝑥"].contains(&text) {
            let location = folio::span_map::locate_glyph(&world, placed.glyph).unwrap();
            let source = world.source(&location.path).unwrap();
            found.push((text.to_string(), source.text()[location.bytes].to_string()));
        }
    }
    assert_eq!(
        found,
        [
            ("𝑣".into(), "v".into()),
            ("𝛼".into(), "alpha".into()),
            ("√".into(), "sqrt(x)".into()),
            ("𝑥".into(), "x".into()),
        ]
    );
}

#[test]
fn a_display_wider_than_its_block_is_overfull_and_numbered_below() {
    let world = world(
        "math { numbering: \"(1)\"; }\n",
        "Text.\n\n$ a + b + c + d + e + f + g + h + i + j + k + l + m + n + o + p + q + r + s + t + u $\n",
    );
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let overfull = compiled
        .diagnostics
        .iter()
        .find(|d| d.message.starts_with("this display is overfull"))
        .expect("an overfull warning");
    assert_eq!(overfull.code.as_deref(), Some("overfull-line"));
    // The number is below the formula, not over it.
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let mut runs = Vec::new();
    collect_runs(&pages.pages[0].fragment, folio::Point::zero(), &mut runs);
    let number = runs.iter().find(|(t, _)| t == "(1)").expect("the number").1;
    let formula = runs
        .iter()
        .find(|(t, _)| t == "𝑢")
        .expect("the last letter")
        .1;
    assert!(number.y > formula.y, "{number:?} below {formula:?}");
}

fn collect_runs(
    fragment: &folio::Fragment,
    at: folio::Point,
    out: &mut Vec<(String, folio::Point)>,
) {
    for (pos, item) in fragment.items.iter() {
        let p = folio::Point::new(at.x + pos.x, at.y + pos.y);
        match item {
            FragmentItem::Group(group) => collect_runs(group, p, out),
            FragmentItem::Text(run) => out.push((run.text.to_string(), p)),
            _ => {}
        }
    }
}

#[test]
fn an_empty_string_in_a_formula_sets_nothing_and_warns_of_nothing() {
    let world = world("", "A formula $x #\"\" y$ here.\n");
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
}

#[test]
fn a_number_the_math_font_cannot_set_is_a_warning() {
    let world = world("math { numbering: \"☃1\"; }\n", "Text.\n\n$ x $\n");
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let messages: Vec<&str> = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.as_str())
        .collect();
    assert_eq!(
        messages,
        [
            "the math font New Computer Modern Math cannot set the equation number `☃1`, so it is left out"
        ]
    );
}

/// The texts of the glyph runs on a build's first page, and its
/// diagnostics' messages.
fn drawn(world: &World) -> (Vec<String>, Vec<String>) {
    let compiled = folio::compile(world, Target::Pdf, None).unwrap();
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let mut texts = Vec::new();
    collect_texts(&pages.pages[0].fragment, &mut texts);
    let messages = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    (texts, messages)
}

#[test]
fn every_formula_is_a_pdf_formula_with_a_reading_of_its_tree_as_alt_text() {
    let world = world(
        "",
        "Speed $v = u + a t /* a note */$ and $:tex \\frac{1}{2}$ here.\n\n$ s = u t $\n",
    );
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let pdf = compiled.output.expect("a PDF");
    let pdf = String::from_utf8_lossy(pdf.as_ref());
    assert_eq!(pdf.matches("/S/Formula").count(), 3, "three formulas");
    for alt in ["/Alt(v = u + a t)", "/Alt(1/2)", "/Alt(s = u t)"] {
        assert!(pdf.contains(alt), "{alt}");
    }
}

/// The size of the first formula and what its build says of its style.
fn first_formula(style: &str, text: &str, target: Target) -> (f64, Vec<String>) {
    let world = world(style, text);
    let checked = folio::check(&world, target, None).unwrap();
    let messages = checked.diagnostics.iter().map(|d| d.message.to_string());
    let messages = messages.filter(|m| m.contains("limits of a sum")).collect();
    let laid = folio::lines(&world, target, None).unwrap().unwrap();
    let height = match &laid.maths.formulas[0] {
        Some(folio::layout::LaidMath::Inline(math)) => math
            .chunks
            .iter()
            .map(|c| (c.ascent + c.descent).to_pt())
            .fold(0.0, f64::max),
        other => panic!("an inline formula, not {other:?}"),
    };
    (height, messages)
}

#[test]
fn math_display_and_displaystyle_set_inline_formulas_in_display_style() {
    let height = |style: &str, text: &str| first_formula(style, text, Target::Pdf).0;
    let half = "A half $1/2$ here.\n";
    let small = height("", half);
    let large = height("math { math-display: display; }\n", half);
    assert!(large > small * 1.2, "{large} against {small}");
    // By inheritance, for one span, and by LaTeX whatever the property is.
    assert_eq!(height("doc { math-display: display; }\n", half), large);
    assert_eq!(
        height(
            "",
            "A half #styled(math-display: \"display\")[$1/2$] here.\n"
        ),
        large
    );
    let tex = r"A half $:tex \displaystyle\frac12$ here.";
    assert_eq!(height("", tex), large);
    assert_eq!(height("math { math-display: inline; }\n", tex), large);
    assert_eq!(height("", r"A half $:tex \frac12$ here."), small);
    // The line is as tall as the formula.
    let line = |style: &str| {
        let line = &lines(&world(style, half)).paragraphs[0].lines[0];
        (line.ascent + line.descent).to_pt()
    };
    assert!(line("math { math-display: display; }\n") >= large);
    assert!(line("") < large);
}

#[test]
fn office_builds_measure_display_style_and_warn_once_of_stacked_limits() {
    let display = "math { math-display: display; }\n";
    let halves = "A half $1/2$ and $integral_0^1 x$ and $lim_(x -> 0) x$ here.\n";
    let sums = "A sum $sum_(i=1)^n i$ and another $sum_(i=1)^n i$ here.\n";
    let large = first_formula(display, halves, Target::Pdf).0;
    let (stacked, none) = first_formula(display, sums, Target::Pdf);
    assert!(none.is_empty(), "PDF sets them");
    for target in [Target::Docx, Target::Pptx] {
        let (height, none) = first_formula(display, halves, target);
        assert!(none.is_empty(), "{none:?}");
        assert_eq!(height, large, "layout measures what the file shows");
        let (height, told) = first_formula(display, sums, target);
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(height < stacked, "the limits beside the sign");
        let (_, none) = first_formula("", sums, target);
        assert!(none.is_empty(), "{none:?}");
    }
}

/// The text of the first formula's runs, their glyphs and their fonts.
fn first_runs(
    style: &str,
    text: &str,
    target: Target,
) -> (String, Vec<u16>, Vec<folio_component::FontId>) {
    let world = world(style, text);
    let laid = folio::lines(&world, target, None).unwrap().unwrap();
    let Some(folio::layout::LaidMath::Inline(math)) = &laid.maths.formulas[0] else {
        panic!("an inline formula");
    };
    let mut out = (String::new(), Vec::new(), Vec::new());
    for (_, item) in math.chunks.iter().flat_map(|c| &c.items) {
        if let FragmentItem::Text(run) = item {
            for glyph in &run.glyphs {
                assert!(run.text.is_char_boundary(glyph.range.start as usize));
                assert!(run.text.is_char_boundary(glyph.range.end as usize));
                assert!(glyph.range.start < glyph.range.end);
            }
            out.0.push_str(&run.text);
            out.1.extend(run.glyphs.iter().map(|g| g.id));
            out.2.push(run.font);
        }
    }
    out
}

#[test]
fn formulas_take_the_weight_of_their_text() {
    let runs = |style: &str, text: &str| first_runs(style, text, Target::Pdf);
    for formula in ["$v^2 = 2.5 a \"m\"$", "#qty(30, \"m s^-1\")", "#num(12.5)"] {
        let (light, bold) = (
            format!("At {formula} here.\n"),
            format!("*At {formula} here.*\n"),
        );
        let regular = runs("", &light);
        let heavy = runs("", &bold);
        assert_ne!(heavy.1, regular.1, "{formula} is set in other glyphs");
        assert_eq!(heavy.0, regular.0, "{formula} stands for the same text");
        assert_eq!(heavy.2, regular.2, "from the same font");
        assert_eq!(runs("math { math-weight: bold; }\n", &light), heavy);
        assert_eq!(runs("strong { font-weight: 600; }\n", &bold), heavy);
        assert_eq!(runs("strong { font-weight: 500; }\n", &bold), regular);
        assert_eq!(first_runs("", &bold, Target::Docx), heavy);
        // A quantity alone is text, and keeps its weight.
        let kept = runs("math { math-weight: regular; }\n", &bold);
        assert_eq!(
            kept,
            if formula.starts_with('$') {
                regular
            } else {
                heavy
            }
        );
    }
}

#[test]
fn bold_formulas_keep_what_has_no_bold_form_and_the_bold_that_means_something() {
    let glyphs = |style: &str, text: &str| first_runs(style, text, Target::Pdf).1;
    let bold = "math { math-weight: bold; }\n";
    let signs = "$= + (.) -> bb(R)$";
    assert_eq!(glyphs(bold, signs), glyphs("", signs));
    // A vector is upright, a variable italic, in either weight.
    assert_eq!(glyphs(bold, "$vec(F)$"), glyphs("", "$vec(F)$"));
    assert_ne!(glyphs(bold, "$vec(F)$"), glyphs(bold, "$F$"));
    let (_, missing) = drawn(&world(
        bold,
        "All $x + 2 Omega cal(L) dot(i) sqrt(sin 3)$.\n",
    ));
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn bold_formulas_are_set_in_the_bold_face_of_their_font() {
    let family = "math { math-font: \"Source Serif 4\"; }\n";
    let regular = first_runs(family, "At $1 + 1 = 2$ here.\n", Target::Pdf);
    let bold = first_runs(family, "*At $1 + 1 = 2$ here.*\n", Target::Pdf);
    assert_eq!(bold.0, regular.0);
    assert!(
        bold.2.iter().all(|font| !regular.2.contains(font)),
        "{bold:?}"
    );
}

/// The parts of a build's Office file that hold its text.
fn office_text(style: &str, text: &str, target: Target) -> String {
    let compiled = folio::compile(&world(style, text), target, None).unwrap();
    let file = compiled.output.expect("a file");
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(file.to_vec())).unwrap();
    let mut out = String::new();
    for i in 0..zip.len() {
        let mut part = zip.by_index(i).unwrap();
        let name = part.name().unwrap().into_owned();
        if name == "word/document.xml" || name.starts_with("ppt/slides/slide") {
            std::io::Read::read_to_string(&mut part, &mut out).unwrap();
        }
    }
    out
}

/// The `m:sty` of the maths run that holds `text`, and whether its host's
/// run properties make it bold, if they say.
fn math_run(xml: &str, text: &str) -> (Option<String>, Option<bool>) {
    let run = (xml.split("<m:r>").skip(1))
        .map(|run| run.split("</m:r>").next().unwrap())
        .find(|run| run.contains(&format!(">{text}</m:t>")))
        .unwrap_or_else(|| panic!("no maths run {text}: {xml}"));
    let sty = run.split("<m:sty m:val=\"").nth(1);
    let bold = match run {
        _ if run.contains("<w:b/>") || run.contains(" b=\"1\"") => Some(true),
        _ if run.contains("<w:b w:val=\"0\"/>") || run.contains(" b=\"0\"") => Some(false),
        _ => None,
    };
    (sty.map(|s| s.split('"').next().unwrap().to_owned()), bold)
}

/// A light formula of a heading in Word undoes the bold of its style.
#[test]
fn light_formulas_in_word_headings_are_not_bold() {
    let style = "math { math-weight: regular; }\n";
    let xml = office_text(style, "= Motion with $x$\n", Target::Docx);
    assert_eq!(math_run(&xml, "x"), (None, Some(false)));
    // So do one of a contents entry and a display in bold text.
    let style = "doc { math-weight: regular; }\n";
    let style = format!("{style}outline {{ font-weight: bold; }}\n.b {{ font-weight: bold; }}\n");
    let text =
        "#outline(target: heading)\n\n= With $x$\n\n#section(class: \"b\")[\n== B\n\n$ y $\n]\n";
    let xml = office_text(&style, text, Target::Docx);
    assert_eq!(math_run(&xml, "x"), (None, Some(false)));
    assert_eq!(math_run(&xml, "y"), (None, Some(false)));
}

/// Word and PowerPoint get a bold formula in the bold styles of Office
/// Math, a light one in bold text by `math-weight: regular` without them,
/// and a quantity alone as a bold run (D-2056-1).
#[test]
fn office_files_hold_bold_formulas_and_quantities() {
    for target in [Target::Docx, Target::Pptx] {
        let sty = |style: &str, main: &str, text: &str| {
            let (sty, bold) = math_run(&office_text(style, main, target), text);
            (sty.unwrap_or_default(), bold)
        };
        let bold = "*At $x = 2 \"m\"$ it stops.*\n";
        assert_eq!(sty("", bold, "x"), ("bi".into(), Some(true)), "{target:?}");
        assert_eq!(sty("", bold, "=2").0, "b", "{target:?}");
        let light = sty("math { math-weight: regular; }\n", bold, "x");
        assert_eq!(light.0, "", "{target:?}");
        assert_ne!(light.1, Some(true), "{target:?}");
        let display = "$ y = 3 $\n";
        let all = "math { math-weight: bold; }\n";
        assert_eq!(sty(all, display, "y"), ("bi".into(), Some(true)));
        assert_eq!(sty("", display, "y").0, "", "{target:?}");

        // A quantity alone: bold with its text, or by itself.
        let run = |style: &str, main: &str| {
            let xml = office_text(style, main, target);
            let at = xml.find(">3\u{a0}m<").or_else(|| xml.find(">3\u{202f}m<"));
            let at = at.unwrap_or_else(|| panic!("{target:?}: {xml}"));
            let start = xml[..at].rfind(if target == Target::Docx {
                "<w:r>"
            } else {
                "<a:r>"
            });
            let run = &xml[start.unwrap()..at];
            run.contains("<w:b/>") || run.contains(" b=\"1\"")
        };
        assert!(run(all, "It is #qty(3, \"m\") long.\n"), "{target:?}");
        assert!(!run("", "It is #qty(3, \"m\") long.\n"), "{target:?}");
        let light = "math { math-weight: regular; }\n";
        assert!(run(light, "Now *#qty(3, \"m\")* long.\n"), "{target:?}");
    }
}

#[test]
fn contents_in_word_hold_their_bold_formulas() {
    let text = "#outline(target: heading)\n\n= Motion with #styled(font-weight: 400)[$a = 2$]\n";
    let first = |style: &str| math_run(&office_text(style, text, Target::Docx), "a").0;
    assert_eq!(
        first("outline { font-weight: bold; }\n").as_deref(),
        Some("bi")
    );
    assert_eq!(first(""), None);
}

#[test]
fn math_font_chooses_the_family_and_warns_of_what_it_cannot_use() {
    let width = |style: &str| {
        let world = world(style, "A formula $x + y = z$ here.\n");
        let (_, messages) = drawn(&world);
        let lines = lines(&world);
        let line = &lines.paragraphs[0].lines[0];
        (line.width, messages)
    };
    let (newcm, messages) = width("");
    assert!(messages.is_empty(), "{messages:?}");
    let (stix, messages) = width("math { math-font: \"STIX Two Math\"; }\n");
    assert!(messages.is_empty(), "{messages:?}");
    assert_ne!(newcm, stix, "STIX Two Math sets the formula");
    let (fallback, messages) = width("math { math-font: \"Nope Math\"; }\n");
    assert_eq!(fallback, newcm, "New Computer Modern Math sets it instead");
    assert!(
        messages
            .iter()
            .any(|m| m.contains("no family of `math-font`")),
        "{messages:?}"
    );
    let (_, messages) = width("math { math-font: \"Source Serif 4\"; }\n");
    assert!(
        messages.iter().any(|m| m.contains("is not a math font")),
        "{messages:?}"
    );
}

#[test]
fn vectors_are_set_in_the_style_of_their_part() {
    let text = |style: &str| drawn(&world(style, "A field $vec(E)$ here.\n")).0.concat();
    assert!(text("").contains('𝐄'), "bold upright by default");
    assert!(
        text("math.vector { math-style: bold-italic; }\n").contains('𝑬'),
        "bold italic"
    );
    let arrow = text("math.vector { math-style: arrow; }\n");
    assert!(arrow.contains('𝐸') && arrow.contains('\u{20D7}'), "{arrow}");
}

#[test]
fn quantities_are_written_with_the_decimal_marker() {
    let text = |style: &str| {
        drawn(&world(style, "Gravity $g = qty(9.81, \"m s^-2\")$ here.\n"))
            .0
            .concat()
    };
    assert!(text("").contains("9.81"), "{}", text(""));
    let comma = text("math { decimal-marker: comma; }\n");
    assert!(comma.contains("9,81"), "{comma}");
}

/// Where the first glyph run with text `text` starts across, on a page.
fn run_x(fragment: &folio::Fragment, at: Abs, text: &str) -> Option<Abs> {
    fragment.items.iter().find_map(|(pos, item)| match item {
        FragmentItem::Group(group) => run_x(group, at + pos.x, text),
        FragmentItem::Text(run) if run.text == text => Some(at + pos.x),
        _ => None,
    })
}

#[test]
fn a_display_is_centred_and_numbered_in_the_width_of_its_region() {
    let world = world("math { numbering: \"(1)\"; }\n", "Text.\n\n$ E = m c^2 $\n");
    let styled = folio::styles(&world, Target::Pdf, None).unwrap().unwrap();
    let lines = lines(&world);
    let fonts = folio::fonts(&world).unwrap();
    let text = text(&world);
    let paginate = |width: Option<&dyn Fn(usize) -> Abs>| {
        let regions = folio::layout::Regions {
            width,
            ..folio::layout::Regions::default()
        };
        let pages = folio::layout::paginate(
            &text,
            &lines,
            &styled,
            &fonts,
            &folio::layout::Cache::new(),
            &folio::layout::PageCache::new(),
            regions,
        );
        let page = &pages.pages[0].fragment;
        let x = |text| run_x(page, Abs::zero(), text).expect(text);
        (x("(1)"), x("𝐸"), pages.master.body.size.width)
    };
    let (number, formula, body) = paginate(None);
    let narrower = move |_: usize| body - Abs::pt(40.0);
    let (narrow_number, narrow_formula, _) = paginate(Some(&narrower));
    let close = |a: Abs, b: Abs| (a - b).to_pt().abs() < 0.01;
    assert!(
        close(narrow_number, number - Abs::pt(40.0)),
        "{narrow_number:?} {number:?}"
    );
    assert!(
        close(narrow_formula, formula - Abs::pt(20.0)),
        "{narrow_formula:?} {formula:?}"
    );
}

#[test]
fn numbers_in_formulas_are_written_in_the_number_format_of_their_text() {
    let polish = "doc { lang: \"pl\"; }\n";
    let text = |style: &str, main: &str| drawn(&world(style, main)).0.concat();
    // A number literal takes the decimal marker and digit groups (D-349-1).
    let pl = text(polish, "$g = 9.81$ i $12345.5$ i $2026$\n");
    assert!(pl.contains("9,81"), "{pl}");
    assert!(pl.contains("12\u{202F}345,5"), "{pl}");
    assert!(pl.contains("2026"), "{pl}");
    // The digits after a decimal comma are grouped from it, with a script
    // or without.
    let pl = text(polish, "$1,23456$ i $1,23456^2$\n");
    assert_eq!(pl.matches("234\u{202F}56").count(), 2, "{pl}");
    // So does a float embedded with `#`, as written or computed (#421).
    let pl = text(polish, "$#3.00e8$ i $#(2.0 * 1.25)$ i $#(1.0 / 3.0)$\n");
    assert!(pl.contains("3,00") && pl.contains("2,5"), "{pl}");
    assert!(pl.contains("0,333"), "{pl}");
    assert!(!pl.contains("300000000"), "{pl}");
    let en = text("", "$g = 9.81$ and $12345.5$\n");
    assert!(
        en.contains("9.81") && en.contains("12\u{202F}345.5"),
        "{en}"
    );
    // Where the marker is a comma, `9,81` without spaces is one number,
    // set as `9.81` is; `9, 81` stays a list, spaced after its comma.
    let width = |style: &str, formula: &str| {
        let world = world(style, &format!("{formula}\n"));
        let (_, messages) = drawn(&world);
        assert!(messages.is_empty(), "{messages:?}");
        lines(&world).paragraphs[0].lines[0].width
    };
    // The same glyphs, in runs of their own: equal to rounding.
    let same = |a: Abs, b: Abs| (a - b).to_pt().abs() < 1e-6;
    assert!(same(width(polish, "$9,81$"), width(polish, "$9.81$")));
    assert!(width(polish, "$9, 81$") > width(polish, "$9,81$"));
    assert!(same(width(polish, "$9,81^2$"), width(polish, "$9.81^2$")));
    // Elsewhere the comma is punctuation, with or without a space.
    assert!(same(width("", "$9,81$"), width("", "$9, 81$")));
    assert!(width("", "$9,81$") > width("", "$9.81$"));
    let comma = "math { decimal-marker: comma; }\n";
    assert!(same(width(comma, "$9,81$"), width(comma, "$9.81$")));
    // The reading of the formula follows its text too.
    let alt = |style: &str, main: &str| {
        let compiled = folio::compile(&world(style, main), Target::Pdf, None).unwrap();
        String::from_utf8_lossy(compiled.output.expect("a PDF").as_ref()).into_owned()
    };
    let pdf = alt(polish, "$g = 9,81$ i $v = 2.5$ i $(1, 2)$\n");
    for reading in ["/Alt(g = 9,81)", "/Alt(v = 2,5)", "/Alt((1, 2))"] {
        assert!(pdf.contains(reading), "{reading}");
    }
    let pdf = alt("", "$g = 9,81$\n");
    assert!(pdf.contains("/Alt(g = 9, 81)"), "English reads a list");
}

/// A space typed at an end of quoted text is the gap there, not one more
/// than the gap Folio sets, in native math and in LaTeX (D-2023-1, #2023).
#[test]
fn a_space_typed_in_quoted_text_does_not_double_the_gap() {
    // How wide the parts of the formula are.
    let widths = |formula: &str| -> Vec<Abs> {
        let world = world("", &format!("Here {formula} ends.\n"));
        match &lines(&world).maths.formulas[0] {
            Some(folio::layout::LaidMath::Inline(math)) => {
                math.chunks.iter().map(|chunk| chunk.width).collect()
            }
            other => panic!("an inline formula, not {other:?}"),
        }
    };
    let one = widths("$a \"if\" b$");
    assert!(!one.is_empty());
    for formula in [
        "$a \" if \" b$",
        "$a \"if  \" b$",
        r"$:tex a \text{if} b$",
        r"$:tex a \text{ if } b$",
    ] {
        assert_eq!(widths(formula), one, "{formula}");
    }
    // Text of nothing but spaces is one space.
    assert_eq!(widths("$a \" \" b$"), widths(r"$:tex a \text{ } b$"));
    assert!(widths("$a \" \" b$") > widths("$a b$"));
}
