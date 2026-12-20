//! Numbers in formulas (SPEC §8.1), in each language's [`NumberFormat`].

use folio_math::NumberFormat;
use folio_syntax::Span;

/// Numbers written in a formula, in each format: `9.81` and the comma of
/// `9,81` written without spaces, and how the formula reads.
#[test]
fn numbers_in_formulas_read_in_their_format() {
    use folio_math::{Formula, Node, Row};
    let span = Span::detached();
    let formula = Formula::row(
        Row::new([
            Node::number("9".into(), span),
            Node::decimal_comma(span),
            Node::number("81".into(), span),
            Node::symbol('+', span),
            Node::number("12345.678901".into(), span),
        ]),
        span,
    );
    assert_eq!(
        formula.reading(&NumberFormat::POINT),
        "9, 81 + 12345.678901"
    );
    assert_eq!(formula.reading(&NumberFormat::COMMA), "9,81 + 12345,678901");
    // A number with a decimal comma is in parentheses as a script, as
    // native math needs it: `x^9,81` raises only the `9`.
    let power = Formula::row(
        Row::new([Node::attach(
            Row::new([Node::symbol('x', span)]),
            None,
            Some(Row::new([
                Node::number("9".into(), span),
                Node::decimal_comma(span),
                Node::number("81".into(), span),
            ])),
            0,
            span,
        )]),
        span,
    );
    assert_eq!(power.reading(&NumberFormat::COMMA), "x^(9,81)");
    assert_eq!(power.reading(&NumberFormat::POINT), "x^(9, 81)");
}

