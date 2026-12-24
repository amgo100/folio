//! OMML from the math tree (SPEC §8.3): each node as its Office Math
//! element.

use folio_math::layout::VectorStyle;
use folio_math::{NumberFormat, tex};
use folio_ooxml::omml::{self, Enlarge, Math, RunLook, RunSize};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::xml::XmlWriter;
use folio_syntax::Span;

fn math(latex: &str) -> Math {
    Math {
        formula: tex::parse(latex, Span::detached(), 256).unwrap(),
        number: NumberFormat::POINT,
        vector: VectorStyle::BoldUpright,
        bold: false,
        line: None,
        display: false,
        enlarge: None,
        upright_text: false,
        paragraph: false,
        provenance: ProvenanceId(0),
    }
}

/// The OMML of a formula, without the XML declaration, and the text of
/// its runs.
fn write(math: &Math) -> (String, String) {
    let mut w = XmlWriter::new();
    let text = omml::write(&mut w, math, &|_, _: RunLook| {}).expect("it fits");
    let xml = String::from_utf8(w.finish()).unwrap();
    let xml = xml.split_once("?>\n").unwrap().1.to_owned();
    let xml = xml.replace(&format!(" xmlns:m=\"{}\"", omml::NAMESPACE), "");
    (xml, text)
}

fn omml(latex: &str) -> String {
    write(&math(latex)).0
}

#[test]
fn nodes_map_to_their_elements() {
    for (latex, element) in [
        ("\\frac{m v - m u}{t}", "<m:f><m:num>"),
        ("x_{i+1}^2", "<m:sSubSup><m:e>"),
        ("y'", "<m:sup><m:r><m:t xml:space=\"preserve\">′</m:t>"),
        ("\\sum_{i=1}^n i", "<m:nary><m:naryPr><m:chr m:val=\"∑\"/>"),
        ("\\sin x", "<m:func><m:fName>"),
        ("\\lim_{x \\to 0} f", "<m:fName><m:sSub>"),
        ("\\sqrt{x}", "<m:degHide m:val=\"1\"/>"),
        ("\\sqrt[3]{y}", "<m:deg><m:r>"),
        (
            "\\begin{pmatrix} 1 & 2 \\\\ 3 & 4 \\end{pmatrix}",
            "<m:mcJc m:val=\"center\"/>",
        ),
        ("{}^{235}_{92}U", "<m:sPre><m:sub>"),
        ("\\binom{n}{k}", "<m:type m:val=\"noBar\"/>"),
        ("\\cancel{x}", "<m:strikeBLTR m:val=\"1\"/>"),
        ("\\boxed{E}", "<m:borderBox><m:e>"),
        ("\\phantom{b}", "<m:show m:val=\"0\"/>"),
        ("\\overbrace{a+b}^{n}", "<m:limUpp><m:e><m:groupChr>"),
        ("\\overline{x}", "<m:pos m:val=\"top\"/>"),
        ("\\hat{\\theta}", "<m:acc><m:accPr>"),
        ("\\mathbf{F}", "<m:sty m:val=\"b\"/>"),
        ("\\mathcal{L}", "<m:scr m:val=\"script\"/>"),
        (
            "\\begin{cases} x & x > 0 \\\\ 0 & \\text{else} \\end{cases}",
            "<m:eqArr>",
        ),
        ("\\text{else}", "<m:nor/>"),
        (
            "\\left\\{ x \\middle| x > 0 \\right\\}",
            "<m:sepChr m:val=\"|\"/>",
        ),
        ("a &= b \\\\ c &= d", "&amp;="),
    ] {
        let xml = omml(latex);
        assert!(xml.contains(element), "{latex}: {xml}");
    }
    // The text of the runs, as a reader sees it.
    let (_, text) = write(&math("v = u + a t"));
    assert_eq!(text, "v=u+at");
}

/// The space around quoted text and the one between the parts of a case,
/// which layout sets and Word and PowerPoint do not (#1974).
#[test]
fn quoted_text_and_cases_keep_their_spaces() {
    let text = |latex| write(&math(latex)).1;
    for (latex, shown) in [
        // Around text, and between two texts.
        (r"a \text{if} b", "a\u{2004}if\u{2004}b"),
        (r"\text{a}\text{b}", "a\u{2004}b"),
        // Before a unit with a script, and after the script.
        (r"9 \text{m}^2 s", "9\u{2004}m2\u{2004}s"),
        (r"x_{a \text{if} b}", "xa\u{2004}if\u{2004}b"),
        // Relations, operators, punctuation and brackets have their own.
        (r"x = \text{c} + y", "x=c+y"),
        (r"(\text{c})", "c"),
        // Beside a separator, in the parts of the brackets.
        (
            r"\left( \text{A} \middle| \text{B} \right)",
            "A\u{2004}\u{2004}B",
        ),
        // Thinner ones after punctuation and before a differential.
        (r"x, \text{where} y", "x,\u{2006}where\u{2004}y"),
        (r"\int v \dd t", "v\u{2006}dt"),
        // A case's parts, each a quad from the last and all starting at one
        // place; not aligned lines.
        (
            r"\begin{cases} x & \text{if} y \\ 0 & z \end{cases}",
            "&x\u{2004}\u{2004}\u{2004}\u{2004}&&if\u{2004}y&0\u{2004}\u{2004}\u{2004}&&z",
        ),
        (r"a &= b \\ c &= d", "a&=bc&=d"),
        // What an odd point aligns starts at it.
        (
            r"a & \text{if} b & \text{or} \\ c & d",
            "a\u{2004}&if\u{2004}b&\u{2004}orc&d",
        ),
    ] {
        assert_eq!(text(latex), shown, "{latex}");
    }
    // They are normal text, which keeps its spaces.
    assert!(
        omml(r"a \text{if} b").contains(
            "<m:rPr><m:nor/></m:rPr><m:t xml:space=\"preserve\">\u{2004}if\u{2004}</m:t>"
        )
    );
}

/// A space typed at an end of quoted text stands in place of the one layout
/// sets there, and is kept where layout sets none (D-2023-1, #2023).
#[test]
fn a_space_typed_in_quoted_text_is_written_once() {
    let xml = |latex| write(&math(latex));
    for (typed, plain) in [
        (r"a \text{ if } b", r"a \text{if} b"),
        (r"a \text{  if  } b", r"a \text{if} b"),
        (r"\text{a }\text{ b}", r"\text{a}\text{b}"),
        (r"9 \text{ m}^2 s", r"9 \text{m}^2 s"),
        // The application sets the space of a relation or an operator.
        (r"x = \text{ c } + y", r"x = \text{c} + y"),
        (r"\sin \text{ c } y", r"\sin \text{c} y"),
        (r"\sum \text{ c } y", r"\sum \text{c} y"),
        (r"\sin \text{ } x", r"\sin x"),
        (
            r"\left( \text{A } \middle| \text{ B} \right)",
            r"\left( \text{A} \middle| \text{B} \right)",
        ),
        (
            r"\begin{cases} x & \text{ if } y \\ 0 & z \end{cases}",
            r"\begin{cases} x & \text{if} y \\ 0 & z \end{cases}",
        ),
    ] {
        assert_eq!(xml(typed), xml(plain), "{typed}");
    }
    for (latex, shown) in [
        (r"\text{ if }", "\u{2004}if\u{2004}"),
        (r"\text{ }", "\u{2004}"),
        (r"(\text{ c })", "\u{2004}c\u{2004}"),
        (r"\text{c }, d", "c\u{2004},d"),
        (r"x, \text{ where } y", "x,\u{2004}where\u{2004}y"),
        (r"\sum \text{a }, b", "a\u{2004},b"),
        // An operator sets no space before a bracket.
        (r"\sin \text{ } (x)", "sin\u{2004}x"),
        (r"\sum \text{ } (a)", "\u{2004}a"),
    ] {
        assert_eq!(xml(latex).1, shown, "{latex}");
    }
}

/// Word and PowerPoint set an `m:oMath` of each line on one line (#1973).
#[test]
fn a_displays_lines_are_the_rows_of_one_array() {
    let display = |latex| {
        let (xml, text) = write(&Math {
            display: true,
            paragraph: true,
            ..math(latex)
        });
        assert_eq!(xml.matches("<m:oMath>").count(), 1, "{latex}: {xml}");
        (xml, text)
    };
    let (xml, text) = display(r"a \\ b \\ c");
    assert_eq!(xml.matches("<m:eqArr>").count(), 1, "{xml}");
    assert_eq!(xml.matches("<m:e>").count(), 3, "{xml}");
    // No point aligns them, so Word centres each.
    assert_eq!(text, "abc");
    let (xml, text) = display(r"a &= b \\ c &= d");
    assert_eq!(xml.matches("<m:e>").count(), 2, "{xml}");
    assert_eq!(text, "a&=bc&=d");
    assert!(!display("a").0.contains("m:eqArr"));
    // An array would read an `&` or a `#` that shows as a mark of its own,
    // so it is in a box; one line has no array.
    for (latex, shown) in [
        (r"A \& B \\ C", "&amp;"),
        (r"A \# B \\ C", "#"),
        (r"A &= \# B \\ C &= D", "#"),
        (r"A &= \frac{\#}{B} \\ C &= D", "#"),
        (r"\begin{cases} \# & B \\ C & D \end{cases}", "#"),
    ] {
        let xml = display(latex).0;
        let run = format!(
            r#"<m:box><m:e><m:r><m:t xml:space="preserve">{shown}</m:t></m:r></m:e></m:box>"#
        );
        assert!(xml.contains(&run), "{latex}: {xml}");
    }
    for latex in [r"a &= b \\ c &= d", r"A \& B"] {
        assert!(!display(latex).0.contains("m:box"), "{latex}");
    }
}

#[test]
fn a_function_takes_a_number_with_a_decimal_comma() {
    use folio_math::{Formula, Node, Operator, Row};
    // `sin 0,5` in native math: a comma between numbers without spaces.
    let span = Span::detached();
    let row = Row::new([
        Node::Operator(Operator {
            name: "sin".into(),
            limits: false,
            span,
        }),
        Node::number("0".into(), span),
        Node::decimal_comma(span),
        Node::number("5".into(), span),
    ]);
    let mut polish = Math {
        formula: Formula::row(row, span),
        ..math("x")
    };
    polish.number = NumberFormat::COMMA;
    let (xml, _) = write(&polish);
    assert!(
        xml.contains(r#"<m:e><m:r><m:t xml:space="preserve">0,5</m:t></m:r></m:e></m:func>"#),
        "{xml}"
    );
}

#[test]
fn middle_delimiters_other_than_the_first_stay_symbols() {
    let xml = omml("\\left\\langle a \\middle| b \\middle\\| c \\right\\rangle");
    assert!(xml.contains(r#"<m:sepChr m:val="|"/>"#), "{xml}");
    assert_eq!(xml.matches("<m:e>").count(), 2, "{xml}");
    assert!(xml.contains("‖"), "{xml}");
}

#[test]
fn too_large_a_formula_is_not_written() {
    let mut row = folio_math::Row::new([folio_math::Node::symbol('x', Span::detached())]);
    for _ in 0..20 {
        row = folio_math::Row::new([folio_math::Node::Frac(std::sync::Arc::new(
            folio_math::Frac {
                num: row.clone(),
                den: row,
                linear: false,
                span: Span::detached(),
            },
        ))]);
    }
    let formula = folio_math::Formula::row(row, Span::detached());
    assert!(!omml::fits(&formula));
    let mut w = XmlWriter::new();
    let big = Math {
        formula,
        ..math("x")
    };
    assert!(omml::write(&mut w, &big, &|_, _| {}).is_none());
}

#[test]
fn an_n_ary_operator_takes_the_next_with_its_term() {
    let xml = omml("\\sum_i \\sum_j a_{ij} + \\int_0^1 \\, -f");
    // The outer sum's term is the inner sum with its own.
    assert!(
        xml.contains("<m:e><m:nary><m:naryPr><m:chr m:val=\"∑\"/>"),
        "{xml}"
    );
    assert!(!xml.contains("<m:e/></m:nary>"), "{xml}");
}

/// The OMML of an inline formula in display style, with each run and mark
/// that is not in the text's size named by its size.
fn enlarged(latex: &str, enlarge: Enlarge) -> String {
    let math = Math {
        enlarge: Some(enlarge),
        ..math(latex)
    };
    let mut w = XmlWriter::new();
    omml::write(&mut w, &math, &|w, look: RunLook| {
        if look.size != RunSize::Text {
            w.empty("size", &[("of", &look.size.of(20).to_string())]);
        }
    })
    .expect("it fits");
    let xml = String::from_utf8(w.finish()).unwrap();
    xml.split_once("?>\n")
        .unwrap()
        .1
        .replace(&format!(" xmlns:m=\"{}\"", omml::NAMESPACE), "")
        .replace(" xml:space=\"preserve\"", "")
}

const WORD: Enlarge = Enlarge::Word(20);

#[test]
fn word_gets_the_parts_of_an_inline_display_fraction_in_larger_type() {
    let part = |t: &str| format!(r#"<m:r><size of="28"/><m:t>{t}</m:t></m:r>"#);
    let xml = enlarged(r"\frac{a}{b}", WORD);
    let (a, b) = (part("a"), part("b"));
    assert_eq!(
        xml,
        format!("<m:oMath><m:f><m:num>{a}</m:num><m:den>{b}</m:den></m:f></m:oMath>")
    );
    // Through brackets and roots, and a binomial's parts too.
    for latex in [
        r"\sqrt{\frac{a}{b}}",
        r"\left(\frac{a}{b}\right)^2",
        r"\binom{a}{b}",
    ] {
        let xml = enlarged(latex, WORD);
        assert!(xml.contains(&a) && xml.contains(&b), "{latex}: {xml}");
    }
    // A script in a part is as small as any, and a fraction inside it as
    // small as in a display.
    let xml = enlarged(r"\frac{x^2 + \frac{a}{b}}{c}", WORD);
    assert!(xml.contains(r#"<m:sup><m:r><size of="25"/>"#), "{xml}");
    assert!(xml.contains(&part("c")), "{xml}");
    assert!(
        xml.contains("<m:num><m:r><m:t>a</m:t></m:r></m:num>"),
        "{xml}"
    );
}

#[test]
fn brackets_in_a_part_are_characters_unless_they_must_grow() {
    let xml = enlarged(r"\frac{\left(a\right)^2}{\left[b\right]}", WORD);
    let run = |t: &str| format!(r#"<m:r><size of="28"/><m:t>{t}</m:t></m:r>"#);
    assert!(!xml.contains("<m:d>"), "{xml}");
    let base = format!("<m:e>{}{}{}</m:e>", run("("), run("a"), run(")"));
    assert!(xml.contains(&base), "{xml}");
    assert!(xml.contains(&run("[")), "{xml}");
    let tall = r"\frac{\left(\frac{a}{b}\right)}{c}";
    assert!(enlarged(tall, WORD).contains("<m:d>"));
    // Elsewhere, and in PowerPoint, they are delimiters.
    assert!(enlarged(r"\left(a\right)", WORD).contains("<m:d>"));
    let xml = enlarged(r"\frac{\left(a\right)}{c}", Enlarge::PowerPoint);
    assert!(xml.contains("<m:d>"), "{xml}");
}

#[test]
fn cells_in_a_part_are_left_for_word_to_shrink() {
    let xml = enlarged(r"\frac{\begin{pmatrix} a \\ b \end{pmatrix}}{c}", WORD);
    assert!(xml.contains("<m:e><m:r><m:t>a</m:t></m:r></m:e>"), "{xml}");
}

#[test]
fn powerpoint_gets_the_parts_an_argument_size_larger() {
    let larger = r#"<m:argPr><m:argSz m:val="1"/></m:argPr>"#;
    let xml = enlarged(r"\frac{x^2 + \frac{a}{b}}{c}", Enlarge::PowerPoint);
    assert_eq!(xml.matches(larger).count(), 2, "{xml}");
    assert!(xml.contains(&format!("<m:num>{larger}")), "{xml}");
    assert!(xml.contains(&format!("<m:den>{larger}")), "{xml}");
    assert!(!xml.contains("<size"), "{xml}");
}

#[test]
fn signs_and_limits_of_inline_display_formulas_are_a_displays() {
    for enlarge in [WORD, Enlarge::PowerPoint] {
        for latex in [r"\int_0^1 x", r"\sum_{i}^n x"] {
            let xml = enlarged(latex, enlarge);
            let sign = r#"<m:limLoc m:val="subSup"/><m:ctrlPr><size of="40"/></m:ctrlPr>"#;
            assert!(xml.contains(sign), "{xml}");
            assert_eq!(xml.matches("<size").count(), 1, "only the sign: {xml}");
        }
        let xml = enlarged(r"\lim_{x \to 0} f", enlarge);
        assert!(xml.contains("<m:limLow>"), "{xml}");
    }
}

#[test]
fn scripts_and_cells_of_inline_display_formulas_stay_as_they_are() {
    for latex in [
        r"x^{\frac{a}{b}}",
        r"\begin{pmatrix} \frac{a}{b} \end{pmatrix}",
        r"\begin{cases} \frac{a}{b} \end{cases}",
        r"E = m c^2",
    ] {
        assert_eq!(
            enlarged(latex, WORD),
            write(&math(latex)).0.replace(" xml:space=\"preserve\"", ""),
            "{latex}"
        );
    }
    // A display is not enlarged: the application sizes it.
    let display = Math {
        display: true,
        ..math(r"\frac{a}{b}")
    };
    let asked = Math {
        enlarge: Some(Enlarge::PowerPoint),
        ..display.clone()
    };
    assert_eq!(write(&asked), write(&display));
}

#[test]
fn how_far_a_formula_reaches_goes_by_its_first_and_last_line() {
    let past = |latex: &str| omml::past(&math(latex).formula);
    let (sum, fraction, root) = (
        past(r"\sum_{k=1}^n k").unwrap(),
        past(r"\frac{a}{b}").unwrap(),
        past(r"\sqrt{x}").unwrap(),
    );
    assert!(sum.0 > fraction.0 && fraction.0 > root.0);
    assert!(sum.1 > root.1 && root.1 > fraction.1);
    for text in [r"v = u + a t", r"x^{\frac{a}{b}}", r"a \\ b"] {
        assert_eq!(past(text), None, "{text}");
    }
    // The sign of a sum reaches as far up with no limit there, not down.
    assert_eq!(past(r"\sum_k k"), Some(sum));
    assert_eq!(past(r"\sum^n k"), Some((sum.0, fraction.1)));
    // Word's integrals reach as far as Folio's, whatever stands after them.
    assert_eq!(past(r"\int_0^t \frac{a}{b}"), Some((0.0, 0.0)));
    // A root of something high reaches further than one of text.
    let high = past(r"\sqrt{\frac{a}{b}}").unwrap();
    assert!(high.0 > root.0 && high.1 > root.1);
    assert_eq!(past(r"\int_0^t \sqrt{\frac{a}{b}}"), Some(high));
    // Matrices and cases in rows of text reach less far than Folio's.
    let rows = past(r"\begin{pmatrix} 1 & 0 \\ 0 & 1 \end{pmatrix}").unwrap();
    assert!(rows.0 < 0.0 && rows.1 < 0.0);
    assert_eq!(
        past(r"\begin{cases} 0 & a \\ 1 & b \end{cases}"),
        Some(rows)
    );
    // Nor does a sum in a matrix or in a script count as the line's.
    let matrix = r"\begin{pmatrix} \sum_{k=1}^n k \end{pmatrix}";
    assert_eq!(past(matrix), Some(fraction));
    assert_eq!(past(r"\sqrt{x} e^{\frac{a}{b}}"), Some(root));
    assert_eq!(past(r"\lim_{x \to 0} x"), Some(fraction));
    // A third level above the bar reaches further up, one below it does not.
    let fraction = past(r"\frac{a}{b}").unwrap();
    assert_eq!(past(r"\frac{\frac{a}{b}}{\frac{c}{d}}"), Some(fraction));
    let deep = past(r"\frac{\frac{\frac{a}{b}}{c}}{d}").unwrap();
    assert!(deep.0 > fraction.0 + 0.2 && deep.1 == fraction.1);
    assert_eq!(past(r"\frac{\sqrt{\frac{a}{b}}}{c}"), Some(deep));
    assert_eq!(past(r"\frac{a}{\sqrt{\frac{b}{c}}}"), Some(fraction));
    // Beside a sum the one that reaches further counts, not both.
    let beside = past(r"\sum_{k=1}^n k + \frac{\frac{\frac{a}{b}}{c}}{d}").unwrap();
    assert_eq!(beside.0, deep.0);
    assert_eq!(
        past(r"\sum_{\frac{\frac{\frac{a}{b}}{c}}{d}}^n k"),
        Some(sum)
    );
    // Of several lines, the first above and the last below.
    assert_eq!(past(r"a \\ \sum_{k=1}^n k"), Some((0.0, sum.1)));
    assert_eq!(past(r"\sum_{k=1}^n k \\ a"), Some((sum.0, 0.0)));
}

#[test]
fn a_formula_goes_up_in_its_line_by_its_kind() {
    let lift = |latex: &str| omml::lift(&math(latex).formula, false);
    assert_eq!(lift("x = c"), None);
    let fraction = lift(r"\frac{a}{b}").unwrap();
    let root = lift(r"\sqrt{x}").unwrap();
    assert!(root > fraction);
    // Lines of text are one array.
    assert_eq!(lift(r"a \\ b"), Some(fraction));
    // A sum stays where it is, whatever stands beside it.
    assert_eq!(lift(r"\sum_{k=1}^n k"), Some(0.0));
    assert_eq!(lift(r"\frac{a}{b} \\ \sum_{k=1}^n k"), Some(0.0));
    // Lines that are paragraphs of their own go up each by itself.
    let first = |latex: &str| omml::lift(&math(latex).formula, true);
    assert_eq!(first(r"a \\ \sum_{k=1}^n k"), None);
    assert_eq!(first(r"\sqrt{x} \\ a"), Some(root));
}

/// Quoted text in scripts and inline fractions is upright letters of the
/// math for PowerPoint, which never makes normal text smaller, and normal
/// text everywhere else (D-1982-1).
#[test]
fn small_quoted_text_is_upright_letters_for_powerpoint() {
    let runs = |latex: &str, upright_text: bool, display: bool| {
        write(&Math {
            upright_text,
            display,
            ..math(latex)
        })
        .0
    };
    let upright = "<m:rPr><m:sty m:val=\"p\"/></m:rPr>";
    let normal = "<m:rPr><m:nor/></m:rPr>";
    for (latex, display, small) in [
        ("x_{\\text{if}}", false, true),
        ("x_{\\text{if}}", true, true),
        ("\\frac{\\text{if}}{c}", false, true),
        ("\\frac{\\text{if}}{c}", true, false),
        ("\\frac{x_{\\text{if}}}{c}", true, true),
        ("\\text{if}", false, false),
        ("\\frac{a}{c} \\text{if}", false, false),
        ("x_a \\text{if}", false, false),
    ] {
        let xml = runs(latex, true, display);
        assert_eq!(xml.contains(upright), small, "{latex} {display}: {xml}");
        assert_eq!(xml.contains(normal), !small, "{latex} {display}: {xml}");
        // Word makes normal text smaller by itself.
        let xml = runs(latex, false, display);
        assert!(xml.contains(normal) && !xml.contains(upright), "{xml}");
    }
    // What PowerPoint would read as math in the letters.
    let xml = runs("x_{\\text{first, half-life don't}}", true, false);
    let text = "first,\u{2004}half\u{2010}life don\u{2019}t";
    assert!(xml.contains(&format!(">{text}</m:t>")), "{xml}");
    let xml = runs("x_{\\text{approx.~max}}", true, false);
    assert!(xml.contains(">approx.\u{2004}max</m:t>"), "{xml}");
    let xml = runs("x_{i,\\text{ odd}}", true, false);
    assert!(xml.contains("\u{2004}odd</m:t>"), "{xml}");
}

/// A bold formula's runs take the bold form of their style, but for the
/// alphabets without one and an equation's number (D-2056-1, #2056).
#[test]
fn bold_formulas_take_bold_styles() {
    let bold = |latex: &str| {
        let math = Math {
            bold: true,
            ..math(latex)
        };
        let mut w = XmlWriter::new();
        let number = omml::LineNumber::new("(1)");
        let mark = |w: &mut XmlWriter, look: RunLook| {
            w.empty("look", &[("b", if look.bold { "1" } else { "0" })]);
        };
        omml::write_display_numbered(&mut w, &math, &number, &mark).expect("it fits");
        String::from_utf8(w.finish()).unwrap()
    };
    let run = |props: &str, b: u8, text: &str| {
        format!("<m:r>{props}<look b=\"{b}\"/><m:t xml:space=\"preserve\">{text}</m:t></m:r>")
    };
    let sty = |sty: &str| format!("<m:rPr><m:sty m:val=\"{sty}\"/></m:rPr>");
    let nor = "<m:rPr><m:nor/></m:rPr>";
    for (latex, expected) in [
        ("x", run(&sty("bi"), 1, "x")),
        ("2", run(&sty("b"), 1, "2")),
        // Its point as normal text, as the math's sets a space after it.
        (
            "2.5",
            [
                run(&sty("b"), 1, "2"),
                run(nor, 1, "."),
                run(&sty("b"), 1, "5"),
            ]
            .concat(),
        ),
        ("\\mathrm{d}", run(&sty("b"), 1, "d")),
        ("\\mathit{d}", run(&sty("bi"), 1, "d")),
        ("\\text{if}", run(nor, 1, "if")),
        (
            "\\mathbb{R}",
            run(
                "<m:rPr><m:scr m:val=\"double-struck\"/><m:sty m:val=\"p\"/></m:rPr>",
                0,
                "R",
            ),
        ),
        ("x", run(nor, 0, "(1)")),
    ] {
        let xml = bold(latex);
        assert!(xml.contains(&expected), "{latex}: {expected} in {xml}");
    }
}
