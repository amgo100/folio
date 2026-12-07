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
fn print() {
    for latex in [
        "v = u + a t",
        "\\frac{m v - m u}{t}",
        "x_{i+1}^2 + y'",
        "\\sum_{i=1}^n i = \\frac{n(n+1)}{2}",
        "\\sin x + \\lim_{x \\to 0} f(x)",
        "\\sqrt{x} + \\sqrt[3]{y}",
        "\\begin{pmatrix} 1 & 2 \\\\ 3 & 4 \\end{pmatrix}",
        "{}^{235}_{92}U",
        "\\binom{n}{k} + \\cancel{x} + \\boxed{E} + \\phantom{b}",
        "\\overbrace{a+b}^{n} + \\overline{x} + \\hat{\\theta} + \\mathbf{F} + \\mathcal{L}",
        "f(x) = \\begin{cases} x & x > 0 \\\\ 0 & \\text{else} \\end{cases}",
        "\\left\\{ x \\middle| x > 0 \\right\\}",
        "\\int_0^T v \\, dt",
        "a &= b \\\\ c &= d",
    ] {
        println!("{latex}\n  {}\n", omml(latex));
    }
}
