//! OMML from the math tree (SPEC §8.3): each node as its Office Math
//! element.

use folio_math::layout::VectorStyle;
use folio_math::{NumberFormat, tex};
use folio_ooxml::omml::{self, Math, RunLook};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::xml::XmlWriter;
use folio_syntax::Span;

fn math(latex: &str) -> Math {
    Math {
        formula: tex::parse(latex, Span::detached(), 256).unwrap(),
        number: NumberFormat::POINT,
        vector: VectorStyle::BoldUpright,
        line: None,
        display: false,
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
