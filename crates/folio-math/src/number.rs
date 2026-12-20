//! Numbers in formulas (SPEC §8.1): how number literals are written in the
//! [`NumberFormat`] of the text a formula stands in, and the plain text of
//! a maths function's call ([`MathCall::plain_pieces`]).
//!
//! A number is written as the SI brochure and ISO 80000-1 write it: digits
//! are grouped in threes, counted from the decimal marker, on each side
//! that has at least [`NumberFormat::group_min_digits`] digits (five by
//! default, so `1500` stays whole and `15 000` is grouped); the separator
//! is a narrow no-break space (U+202F), so a number never breaks across
//! lines. The digits themselves are kept as written ([`Number`]), so that
//! `9.80` keeps its last zero, a significant figure.

use std::sync::Arc;

use ecow::EcoString;

use crate::{Atom, Attach, CallPlain, Formula, MathCall, MathClass, Node, Row};

pub use folio_component::{Decimal as Number, MAX_DIGITS, MAX_EXPONENT, MINUS};

/// The separator of digit groups: a narrow no-break space (U+202F).
pub const GROUP_SEPARATOR: char = '\u{202F}';

/// A thin space (U+2009), which `thin` writes and which separates a
/// quantity's number from its unit.
pub const THIN_SPACE: char = '\u{2009}';

/// How numbers are written: the decimal marker and the grouping of digits.
/// It depends on the language of the text a number stands in and on the
/// stylesheet; math layout builds it from the computed style.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct NumberFormat {
    /// The decimal marker: `.` in English, `,` in Polish.
    pub decimal_marker: char,
    /// The separator of digit groups.
    pub group_separator: char,
    /// The fewest digits on one side of the marker that are grouped: five,
    /// so that `1500` and `0.1234` stay whole and `15 000` is grouped, as
    /// the SI brochure and ISO 80000-1 do.
    pub group_min_digits: u8,
}

impl NumberFormat {
    /// The format with a decimal point.
    pub const POINT: Self = Self::with_marker('.');

    /// The format with a decimal comma.
    pub const COMMA: Self = Self::with_marker(',');

    /// The format with a decimal marker and the default grouping.
    pub const fn with_marker(decimal_marker: char) -> Self {
        Self {
            decimal_marker,
            group_separator: GROUP_SEPARATOR,
            group_min_digits: 5,
        }
    }
}

impl Default for NumberFormat {
    fn default() -> Self {
        Self::POINT
    }
}

/// The nodes of a row with its numbers written in a format (SPEC §8.1):
/// a number literal (`9.81`, `12345`) with the format's decimal marker and
/// digit groups, and a comma written between two numbers without spaces
/// ([`Node::decimal_comma`]) as the decimal marker where the format's is a
/// comma, and as punctuation elsewhere: `9,81` is `9,81` in Polish and
/// `9, 81` in English. Node for node, so that the row keeps its length;
/// a node that is not a literal (a quantity's own digits, already
/// written) stays as it is.
pub fn format_numbers<'a>(
    nodes: &'a [Node],
    format: &NumberFormat,
) -> std::borrow::Cow<'a, [Node]> {
    let decimal_comma = format.decimal_marker == ',';
    let mut out: Option<Vec<Node>> = None;
    for (i, node) in nodes.iter().enumerate() {
        // Whether the node holds the digits after a decimal comma.
        let after_comma =
            decimal_comma && i > 0 && matches!(&nodes[i - 1], Node::Number(c) if c.text == ",");
        let new = match node {
            // A comma between two numbers.
            Node::Number(atom) if atom.text == "," => (!decimal_comma).then(|| {
                Node::Symbol(Atom {
                    text: ",".into(),
                    class: MathClass::Punctuation,
                    span: atom.span,
                })
            }),
            Node::Number(atom) => written(atom, format, after_comma).map(Node::Number),
            // The digits after a decimal comma may carry scripts: `9,81^2`.
            Node::Attach(attach) if after_comma => match attach.base.nodes() {
                [Node::Number(base)] => written(base, format, true).map(|base| {
                    Node::Attach(Arc::new(Attach {
                        base: Row::new([Node::Number(base)]),
                        ..Attach::clone(attach)
                    }))
                }),
                _ => None,
            },
            _ => None,
        };
        if let Some(new) = new {
            out.get_or_insert_with(|| nodes.to_vec())[i] = new;
        }
    }
    match out {
        Some(nodes) => std::borrow::Cow::Owned(nodes),
        None => std::borrow::Cow::Borrowed(nodes),
    }
}

/// A number's atom written in a format, or `None` where that leaves it as
/// it is.
fn written(atom: &Atom, format: &NumberFormat, fraction: bool) -> Option<Atom> {
    write_literal(&atom.text, format, fraction)
        .filter(|text| *text != atom.text)
        .map(|text| Atom {
            text,
            class: atom.class,
            span: atom.span,
        })
}

/// A number literal (ASCII digits, with a point and more digits) written
/// in a format, or `None` for text that is no literal. `fraction` writes
/// the digits as those after a decimal marker, grouped from their start.
fn write_literal(text: &str, format: &NumberFormat, fraction: bool) -> Option<EcoString> {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let (int, frac) = text.split_once('.').unwrap_or((text, ""));
    if !digits(int) || !(frac.is_empty() || digits(frac)) || (fraction && text.contains('.')) {
        return None;
    }
    let mut out = EcoString::new();
    if fraction {
        group_frac(int, format, &mut out);
        return Some(out);
    }
    group_int(int, format, &mut out);
    if !frac.is_empty() {
        out.push(format.decimal_marker);
        group_frac(frac, format, &mut out);
    }
    Some(out)
}

/// What only a number format can write of a [`Number`].
pub trait FormatNumber {
    /// The mantissa as it is written in a format: `12 345.678`, `9,81`,
    /// without the sign and the power of ten.
    fn format_mantissa(&self, format: &NumberFormat) -> EcoString;
}

impl FormatNumber for Number {
    fn format_mantissa(&self, format: &NumberFormat) -> EcoString {
        let mut out = EcoString::new();
        group_int(&self.int, format, &mut out);
        if !self.frac.is_empty() {
            out.push(format.decimal_marker);
            group_frac(&self.frac, format, &mut out);
        }
        out
    }
}

impl MathCall {
    /// The call as plain text, as its function gives it, its numbers in a
    /// format, a piece running on while it is raised or not as the last:
    /// `9.81 m s`, raised `−2`. `None` where the function gives none, and
    /// the call stays a formula.
    pub fn plain_pieces(&self, format: &NumberFormat) -> Option<Vec<PlainPiece>> {
        Some(plain_pieces(self.plain.as_ref()?, format))
    }

    /// The call as plain text, as [`MathCall::plain_pieces`] writes it,
    /// for an output that has neither formulas nor raised text: its powers
    /// in superscript digits (`9.81 m s⁻²`).
    pub fn plain_text(&self, format: &NumberFormat) -> Option<EcoString> {
        Some(plain_text(self.plain.as_ref()?, format))
    }
}

impl Formula {
    /// The call a formula is, when it is one call alone and nothing else,
    /// and its function gives it as plain text: what `qty`, `unit` and
    /// `num` make in text, and what a control's fallback shows, which
    /// Office files get as text (D-969-1). A constant that shows its symbol
    /// gives none, and stays a formula (D-1560-2).
    pub fn lone_text_call(&self) -> Option<&MathCall> {
        match self.lines() {
            [line] if line.label.is_none() => match line.row.nodes() {
                [Node::Call(call)] if call.plain.is_some() => Some(call),
                _ => None,
            },
            _ => None,
        }
    }
}

/// Plain text's pieces with their numbers in a format, a piece running on
/// while it is raised or not as the last.
pub fn plain_pieces(plain: &[CallPlain], format: &NumberFormat) -> Vec<PlainPiece> {
    let mut out: Vec<PlainPiece> = Vec::new();
    for piece in plain {
        let (text, raised) = match piece {
            CallPlain::Text(text) => (text.clone(), false),
            CallPlain::Number(digits) => (
                write_literal(digits, format, false).unwrap_or_else(|| digits.clone()),
                false,
            ),
            CallPlain::Raised(text) => (text.clone(), true),
        };
        match out.last_mut() {
            Some(last) if last.raised == raised => last.text.push_str(&text),
            _ => out.push(PlainPiece { text, raised }),
        }
    }
    out
}

/// Plain text with its numbers in a format and its raised pieces in
/// superscript digits (`9.81 m s⁻²`), for an output that has neither
/// formulas nor raised text.
pub fn plain_text(plain: &[CallPlain], format: &NumberFormat) -> EcoString {
    let mut out = EcoString::new();
    for piece in plain_pieces(plain, format) {
        if piece.raised {
            for c in piece.text.chars() {
                out.push(superscript_char(c));
            }
        } else {
            out.push_str(&piece.text);
        }
    }
    out
}

/// The digits before a decimal marker, grouped in threes from the marker
/// when there are at least [`NumberFormat::group_min_digits`] of them.
fn group_int(digits: &str, format: &NumberFormat, out: &mut EcoString) {
    let min = format.group_min_digits.max(1) as usize;
    let group = digits.len() >= min;
    for (i, c) in digits.chars().enumerate() {
        if group && i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(format.group_separator);
        }
        out.push(c);
    }
}

/// The digits after a decimal marker, grouped in threes from the marker
/// when there are at least [`NumberFormat::group_min_digits`] of them.
fn group_frac(digits: &str, format: &NumberFormat, out: &mut EcoString) {
    let min = format.group_min_digits.max(1) as usize;
    let group = digits.len() >= min;
    for (i, c) in digits.chars().enumerate() {
        if group && i > 0 && i.is_multiple_of(3) {
            out.push(format.group_separator);
        }
        out.push(c);
    }
}

/// A piece of a call's plain text (see [`MathCall::plain_pieces`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlainPiece {
    /// Its text.
    pub text: EcoString,
    /// Whether it is raised: a power, in ordinary digits and minus signs.
    pub raised: bool,
}

/// The superscript form of a digit or minus sign of a raised piece: `⁻¹`.
fn superscript_char(c: char) -> char {
    const DIGITS: [char; 10] = ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'];
    match c {
        MINUS => '⁻',
        '0'..='9' => DIGITS[usize::from(c as u8 - b'0')],
        c => c,
    }
}

