//! Quantities, units and numbers (SPEC §8.1): `qty(9.81, "m s^-2")`,
//! `unit("kg m^2 s^-1")`, `num(6.02e23)`, with uncertainties
//! (`qty(2.31, "m", pm: 0.02)`) and rounding to significant figures
//! (`digits: 3`).
//!
//! A [`Quantity`] is semantic: it holds its number as decimal digits,
//! exactly as written or rounded, and its unit as factors with powers. How
//! it is written out depends on the language of the text it stands in (the
//! decimal marker is a point in English and a comma in Polish) and on the
//! stylesheet, so the tree keeps it whole, and math layout and the Office
//! writers turn it into ordinary nodes with [`Quantity::lower`] once they
//! know the [`NumberFormat`].
//!
//! The written form follows the SI brochure and ISO 80000-1:
//!
//! - digits are grouped in threes, counted from the decimal marker, on each
//!   side that has at least [`NumberFormat::group_min_digits`] digits (five
//!   by default, so `1500` stays whole and `15 000` is grouped); the
//!   separator is a narrow no-break space (U+202F), so a number never
//!   breaks across lines;
//! - a power of ten is written `× 10ⁿ`;
//! - an uncertainty follows the value after `±`, and the two are put in
//!   parentheses when a unit or a shared power of ten follows:
//!   `(2.31 ± 0.02) m`;
//! - units are upright symbols, not words, and are separated from the
//!   number and from each other by a thin space (U+2009) and nothing
//!   more, except that the degree, minute and second of plane angle
//!   follow the number directly (`30°`); negative powers stay powers
//!   (`m s⁻²`), as written.

use std::fmt::{self, Debug, Display, Formatter, Write};
use std::sync::Arc;

use ecow::{EcoString, EcoVec};
use folio_syntax::Span;

use crate::units::UnitRegistry;
use crate::{Atom, Attach, Delimited, MathClass, Node, Row};

/// The minus sign (U+2212) that negative numbers and powers are written
/// with.
pub const MINUS: char = '−';

/// The separator of digit groups: a narrow no-break space (U+202F).
pub const GROUP_SEPARATOR: char = '\u{202F}';

/// The space between a number and its unit, and between the factors of a
/// unit: a thin space (U+2009).
pub const THIN_SPACE: char = '\u{2009}';

/// The largest power of ten a number may be written with, in either
/// direction.
pub const MAX_EXPONENT: i32 = 9999;

/// The largest power a unit may be raised to, in either direction.
pub const MAX_UNIT_POWER: i32 = 99;

/// The most digits a number may have, before and after the marker together.
pub const MAX_DIGITS: usize = 1000;

/// A quantity, a unit alone or a number alone: what `qty`, `unit` and
/// `num` make.
///
/// `qty(9.81, "m s^-2")` has a value and a unit, `unit("kg")` a unit only,
/// and `num(6.02e23)` a value only; any with a value may have an
/// uncertainty. It is a leaf of the tree: [`Quantity::lower`] turns it into
/// the nodes it is set as.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Quantity {
    /// The value, as written or rounded: `9.81`.
    pub value: Option<Number>,
    /// The uncertainty that follows the value after `±`: `0.02`.
    pub pm: Option<Number>,
    /// The unit: `m s^-2`.
    pub unit: Option<Unit>,
    /// The named constant it is the value of, where `constant(..)` made it
    /// (D-1560-2).
    pub constant: Option<Arc<Constant>>,
    /// Where it was written.
    pub span: Span,
}

/// The named constant a quantity is the value of: its symbol, which the
/// quantity shows before its value or in its place, and what it is
/// called, which speech says.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Constant {
    /// The symbol, set in italic: `g`, `N`.
    pub symbol: EcoString,
    /// The symbol's subscript, set upright: `A` of `N_A`.
    pub subscript: Option<EcoString>,
    /// What it is called: `acceleration of free fall`.
    pub words: Option<crate::units::Phrase>,
    /// Whether the quantity shows the symbol: alone, without a value, or
    /// before its value as `g = 9.81 m s⁻²`.
    pub shown: bool,
}

impl Constant {
    /// The symbol's nodes: the symbol in italic, with its subscript
    /// upright.
    fn lower(&self, span: Span, out: &mut Vec<Node>) {
        let symbol = Node::Ident(Atom {
            text: self.symbol.clone(),
            class: MathClass::Alphabetic,
            span,
        });
        match &self.subscript {
            None => out.push(symbol),
            Some(sub) => out.push(Node::Attach(Arc::new(Attach {
                base: Row::new([symbol]),
                sub: Some(Row::new([Node::Text(Atom {
                    text: sub.clone(),
                    class: MathClass::Normal,
                    span,
                })])),
                sup: None,
                primes: 0,
                pre_sub: None,
                pre_sup: None,
                span,
            }))),
        }
    }
}

impl Quantity {
    /// The nodes the quantity is set as, in a format: numbers with their
    /// digits grouped and the format's decimal marker, a power of ten as
    /// `× 10ⁿ`, an uncertainty after `±`, and upright units after thin
    /// spaces (see the module documentation). Every node has the
    /// quantity's span.
    pub fn lower(&self, format: &NumberFormat) -> Row {
        let span = self.span;
        let mut out = Vec::new();
        if let Some(constant) = self.constant.as_ref().filter(|c| c.shown) {
            constant.lower(span, &mut out);
            if self.value.is_none() && self.unit.is_none() {
                return Row::new(out);
            }
            out.push(Node::symbol('=', span));
        }
        if let Some(value) = &self.value {
            match &self.pm {
                None => value.lower(format, span, &mut out),
                Some(pm) => {
                    // A power of ten that both share is written once,
                    // after the parentheses.
                    let shared = value.exponent.filter(|_| value.exponent == pm.exponent);
                    let mut inner = Vec::new();
                    let strip = |n: &Number| Number {
                        exponent: if shared.is_some() { None } else { n.exponent },
                        ..n.clone()
                    };
                    strip(value).lower(format, span, &mut inner);
                    inner.push(Node::symbol('±', span));
                    strip(pm).lower(format, span, &mut inner);
                    if shared.is_some() || self.unit.is_some() {
                        out.push(Node::Delimited(Arc::new(Delimited {
                            open: Some('('),
                            body: Row::new(inner),
                            close: Some(')'),
                            span,
                        })));
                    } else {
                        out.extend(inner);
                    }
                    if let Some(exponent) = shared {
                        power_of_ten(exponent, span, &mut out);
                    }
                }
            }
        }
        if let Some(unit) = &self.unit {
            if self.value.is_some() && !unit.is_angle() {
                out.push(thin_space(span));
            }
            unit.lower(span, &mut out);
        }
        Row::new(out)
    }

    /// Whether the quantity shows a constant's symbol, which plain text
    /// cannot set in italic with its subscript.
    pub fn shows_symbol(&self) -> bool {
        self.constant.as_ref().is_some_and(|c| c.shown)
    }

    /// The quantity as plain text, as [`Quantity::lower`] sets it, for an
    /// output that has neither formulas nor raised text: numbers in the
    /// format, a power of ten as `×10³`, an uncertainty after `±`, and a
    /// unit with its powers in superscript digits (`9.81 m s⁻²`). Its
    /// spaces do not break, as the formula does not: a narrow no-break
    /// space before the unit and between its factors, and no-break spaces
    /// around `±`.
    pub fn plain_text(&self, format: &NumberFormat) -> EcoString {
        let mut out = EcoString::new();
        for piece in self.plain_pieces(format) {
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

    /// The quantity as [`Quantity::plain_text`] writes it, with its powers
    /// as pieces of their own, raised, in ordinary digits and minus signs,
    /// for an output that raises text, such as a PowerPoint run with a
    /// `baseline` (`9.81 m s`, raised `−2`). An output whose font lacks the
    /// superscript digits then sets them in that font.
    pub fn plain_pieces(&self, format: &NumberFormat) -> Vec<PlainPiece> {
        let mut out = Pieces::default();
        // A constant's symbol, its subscript as it is (`g = `, `NA = `);
        // outputs set a quantity that shows one as a formula (D-1560-2).
        if let Some(constant) = self.constant.as_ref().filter(|c| c.shown) {
            out.push_str(&constant.symbol);
            if let Some(sub) = &constant.subscript {
                out.push_str(sub);
            }
            if self.value.is_some() || self.unit.is_some() {
                out.push_str("\u{a0}=\u{a0}");
            }
        }
        if let Some(value) = &self.value {
            match &self.pm {
                None => value.plain_pieces(format, &mut out),
                Some(pm) => {
                    let shared = value.exponent.filter(|_| value.exponent == pm.exponent);
                    let strip = |n: &Number| Number {
                        exponent: if shared.is_some() { None } else { n.exponent },
                        ..n.clone()
                    };
                    let bracket = shared.is_some() || self.unit.is_some();
                    if bracket {
                        out.push_str("(");
                    }
                    strip(value).plain_pieces(format, &mut out);
                    out.push_str("\u{a0}±\u{a0}");
                    strip(pm).plain_pieces(format, &mut out);
                    if bracket {
                        out.push_str(")");
                    }
                    if let Some(exponent) = shared {
                        plain_power_of_ten(exponent, &mut out);
                    }
                }
            }
        }
        if let Some(unit) = &self.unit {
            if self.value.is_some() && !unit.is_angle() {
                out.push(NARROW_NO_BREAK);
            }
            for (i, factor) in unit.factors.iter().enumerate() {
                if i > 0 {
                    out.push(NARROW_NO_BREAK);
                }
                out.push_str(&factor.symbol);
                if factor.power != 1 {
                    out.raise(factor.power);
                }
            }
        }
        out.0
    }

    /// A compact description, as [`Formula::repr`](crate::Formula::repr)
    /// writes it: `qty(9.81, pm: 0.02, unit: "m s^-2")`.
    pub(crate) fn write_repr(&self, out: &mut String) {
        out.push_str("qty(");
        let mut first = true;
        let mut sep = |out: &mut String| {
            if !first {
                out.push_str(", ");
            }
            first = false;
        };
        if let Some(value) = &self.value {
            sep(out);
            write!(out, "{value}").unwrap();
        }
        if let Some(pm) = &self.pm {
            sep(out);
            write!(out, "pm: {pm}").unwrap();
        }
        if let Some(unit) = &self.unit {
            sep(out);
            write!(out, "unit: \"{unit}\"").unwrap();
        }
        out.push(')');
    }
}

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

/// A decimal number: a sign, the digits before and after the decimal
/// marker, and a power of ten. It keeps the digits as written, so that
/// `9.80` keeps its last zero, a significant figure.
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct Number {
    /// Whether it is negative.
    pub negative: bool,
    /// The digits before the decimal marker, without leading zeros, or
    /// `0`.
    pub int: EcoString,
    /// The digits after the decimal marker, as written; empty for an
    /// integer.
    pub frac: EcoString,
    /// The power of ten it is multiplied by, if it was written with one:
    /// `23` of `6.02e23`.
    pub exponent: Option<i32>,
}

impl Number {
    /// Reads a decimal literal: an optional sign (`-`, `−` or `+`), digits
    /// with an optional decimal point, and an optional exponent after `e`
    /// or `E`: `9.81`, `-0.5`, `6.02e23`, `1E-3`.
    pub fn parse(text: &str) -> Result<Self, EcoString> {
        let invalid = || EcoString::from(format!("`{text}` is not a number"));
        let mut rest = text.trim();
        let mut negative = false;
        if let Some(r) = rest.strip_prefix(['-', MINUS]) {
            negative = true;
            rest = r;
        } else if let Some(r) = rest.strip_prefix('+') {
            rest = r;
        }
        let (mantissa, exponent) = match rest.find(['e', 'E']) {
            Some(i) => (&rest[..i], Some(&rest[i + 1..])),
            None => (rest, None),
        };
        let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let all_digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
        if !all_digits(int) || !all_digits(frac) || (int.is_empty() && frac.is_empty()) {
            return Err(invalid());
        }
        if int.len() + frac.len() > MAX_DIGITS {
            return Err(format!("a number can have at most {MAX_DIGITS} digits").into());
        }
        let exponent = match exponent {
            None => None,
            Some(exp) => {
                let (negative, digits) = match exp.strip_prefix(['-', MINUS]) {
                    Some(d) => (true, d),
                    None => (false, exp.strip_prefix('+').unwrap_or(exp)),
                };
                if digits.is_empty() || !all_digits(digits) {
                    return Err(invalid());
                }
                let magnitude = digits
                    .trim_start_matches('0')
                    .parse::<i32>()
                    .ok()
                    .or_else(|| digits.bytes().all(|b| b == b'0').then_some(0))
                    .filter(|&m| m <= MAX_EXPONENT)
                    .ok_or_else(|| {
                        EcoString::from(format!(
                            "a power of ten can be at most {MAX_EXPONENT} in either direction"
                        ))
                    })?;
                Some(if negative { -magnitude } else { magnitude })
            }
        };
        let int = int.trim_start_matches('0');
        // Zero has no sign: `-0` is `0`.
        let zero = int.is_empty() && frac.bytes().all(|b| b == b'0');
        Ok(Self {
            negative: negative && !zero,
            int: if int.is_empty() {
                "0".into()
            } else {
                int.into()
            },
            frac: frac.into(),
            exponent,
        })
    }

    /// An integer.
    pub fn from_int(value: i64) -> Self {
        Self {
            negative: value < 0,
            int: value.unsigned_abs().to_string().into(),
            frac: EcoString::new(),
            exponent: None,
        }
    }

    /// A float that has no written form (computed by a script, or bound to
    /// a name), in the shortest digits that read back as the same float,
    /// written plain or with a power of ten, whichever literal is shorter,
    /// plain on a tie (D-324-2): `3e8` (not `300000000`), `1500` (not
    /// `1.5e3`), `1.2e5`, `0.05`, `1e-3`, `1e3`. A whole float has no
    /// decimals: the `.0` of Rust's form is a figure nobody wrote. `None`
    /// for NaN and the infinities.
    pub fn from_float(value: f64) -> Option<Self> {
        if !value.is_finite() {
            return None;
        }
        // Rust writes the shortest digits that read back as the same
        // float, one before the point: `-1.5e3`.
        let scientific = format!("{:e}", value.abs());
        let (mantissa, exponent) = scientific.split_once('e')?;
        let exponent: i64 = exponent.parse().ok()?;
        let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
        // Where the decimal point falls in `digits` when written plain.
        let point = 1 + exponent;
        let plain = if value == 0.0 {
            "0".to_string()
        } else if point >= digits.len() as i64 {
            let zeros = usize::try_from(point).ok()? - digits.len();
            format!("{digits}{}", "0".repeat(zeros))
        } else if point <= 0 {
            format!("0.{}{digits}", "0".repeat(usize::try_from(-point).ok()?))
        } else {
            let (int, frac) = digits.split_at(usize::try_from(point).ok()?);
            format!("{int}.{frac}")
        };
        let text = if scientific.len() < plain.len() {
            &scientific
        } else {
            &plain
        };
        let mut number = Self::parse(text).ok()?;
        number.negative = value < 0.0;
        Some(number)
    }

    /// Whether every digit is zero.
    pub fn is_zero(&self) -> bool {
        self.int.bytes().chain(self.frac.bytes()).all(|b| b == b'0')
    }

    /// The number rounded to `figures` significant figures, half away from
    /// zero, on its decimal digits: `14.679` to 3 is `14.7`, `9.8` to 3 is
    /// `9.80`, `0.09996` to 2 is `0.10`. Digits before the marker that fall
    /// beyond the figures become zeros (`123456` to 3 is `123000`). A
    /// number with a power of ten stays in that form, and one whose
    /// mantissa a carry made one digit longer moves the marker and the
    /// power with it: `9.99e3` to 2 is `1.0e4`. Zero has no significant figures, so it
    /// keeps `figures - 1` decimals: `0` to 3 is `0.00`.
    pub fn round(&self, figures: u32) -> Self {
        let figures = (figures.max(1) as usize).min(MAX_DIGITS);
        let int_len = self.int.len();
        let mut all: Vec<u8> = self.int.bytes().chain(self.frac.bytes()).collect();
        let Some(first) = all.iter().position(|&b| b != b'0') else {
            return Self {
                negative: false,
                int: "0".into(),
                frac: "0".repeat(figures - 1).into(),
                exponent: self.exponent,
            };
        };
        let cut = first + figures;
        let (mut kept, mut int_len) = if cut >= all.len() {
            // Pad with zeros after the marker.
            all.resize(cut.max(int_len), b'0');
            (all, int_len)
        } else {
            let up = all[cut] >= b'5';
            let mut kept = all[..cut].to_vec();
            let mut int_len = int_len;
            if up {
                let mut i = kept.len();
                loop {
                    if i == 0 {
                        kept.insert(0, b'1');
                        int_len += 1;
                        break;
                    }
                    i -= 1;
                    if kept[i] == b'9' {
                        kept[i] = b'0';
                    } else {
                        kept[i] += 1;
                        break;
                    }
                }
                // A carry into a new leading digit adds a figure: drop the
                // last one if it is a decimal.
                let new_first = kept.iter().position(|&b| b != b'0').unwrap_or(0);
                let old_first = first + (int_len - self.int.len());
                if new_first < old_first && kept.len() > int_len {
                    kept.pop();
                }
            }
            // Digits before the marker that were cut off become zeros.
            if kept.len() < int_len {
                kept.resize(int_len, b'0');
            }
            (kept, int_len)
        };
        let frac = kept.split_off(int_len);
        // Leading zeros before the marker go, but one stays.
        let lead = kept.iter().take_while(|&&b| b == b'0').count();
        let lead = lead.min(kept.len().saturating_sub(1));
        kept.drain(..lead);
        if kept.is_empty() {
            kept.push(b'0');
        }
        int_len = kept.len();
        debug_assert!(int_len > 0);
        let text = |digits: Vec<u8>| EcoString::from(String::from_utf8(digits).expect("digits"));
        let mut frac = frac;
        let mut exponent = self.exponent;
        if let Some(power) = exponent
            && kept.len() > self.int.len()
            && power < MAX_EXPONENT
        {
            // A carry made the mantissa longer: `10e3` is `1.0e4`. A zero
            // that only holds a place is dropped, not made a decimal:
            // `999999e3` to one figure is `100000e4`.
            let last = kept.pop().expect("a longer mantissa has digits");
            if !(frac.is_empty() && last == b'0' && kept.len() >= figures) {
                frac.insert(0, last);
            }
            exponent = Some(power + 1);
        }
        let number = Self {
            negative: self.negative,
            int: text(kept),
            frac: text(frac),
            exponent,
        };
        Self {
            negative: number.negative && !number.is_zero(),
            ..number
        }
    }

    /// The power of ten of its `figure`th significant figure, counted from
    /// its first digit that is not zero: `-2` for the third of `9.81`, `1`
    /// for the first of `60`, `4` for the second of `2.6e5`, `-3` for the
    /// second of `0.020`. Zero has no significant figures: its place is
    /// that of its last digit (`-2` for `0.00`).
    pub fn figure_place(&self, figure: u32) -> i64 {
        let exponent = i64::from(self.exponent.unwrap_or(0));
        let digits = self.int.bytes().chain(self.frac.bytes());
        match digits.clone().position(|b| b != b'0') {
            // The first figure stands at the place `int.len() - 1 - first`.
            Some(first) => {
                exponent + self.int.len() as i64 - 1 - first as i64 - i64::from(figure.max(1) - 1)
            }
            None => exponent - self.frac.len() as i64,
        }
    }

    /// The number rounded, half away from zero, to the decimal place of
    /// the power of ten `place`, with the power of ten it is written with
    /// counted in: `12.3456` to `-3` is `12.346`, `1.5` to `-1` stays
    /// `1.5`, `0.2` to `-3` is `0.200`, `1234` to `2` is `1200`, `3.004e8`
    /// to `6` is `3.00e8`, and `0.4` to `0` is `0`. A number with a power
    /// of ten stays in that form, and one whose mantissa a carry made one
    /// digit longer moves the marker and the power with it, as
    /// [`round`](Self::round) does: `9.996e3` to `1` is `1.000e4`.
    pub fn round_to_place(&self, place: i64) -> Self {
        // The place within the mantissa, bounded so that the number of
        // digits stays within what a number may have.
        let max = MAX_DIGITS as i64;
        let q = (place - i64::from(self.exponent.unwrap_or(0)))
            .clamp(self.int.len() as i64 - max, max - 1);
        // Leading zeros so that a digit stands at the place itself, and
        // the cut is never before the first digit.
        let pad = usize::try_from(q + 1 - self.int.len() as i64).unwrap_or(0);
        let mut all: Vec<u8> = std::iter::repeat_n(b'0', pad)
            .chain(self.int.bytes())
            .chain(self.frac.bytes())
            .collect();
        let mut int_len = pad + self.int.len();
        // The digits before `cut` stay.
        let cut = usize::try_from(int_len as i64 - q).expect("the padding keeps it positive");
        let up = all.get(cut).is_some_and(|&b| b >= b'5');
        all.resize(cut, b'0');
        if up {
            let mut i = all.len();
            loop {
                if i == 0 {
                    all.insert(0, b'1');
                    int_len += 1;
                    break;
                }
                i -= 1;
                if all[i] == b'9' {
                    all[i] = b'0';
                } else {
                    all[i] += 1;
                    break;
                }
            }
        }
        // Digits before the marker that were cut off become zeros.
        if all.len() < int_len {
            all.resize(int_len, b'0');
        }
        let mut frac = all.split_off(int_len);
        let lead = all.iter().take_while(|&&b| b == b'0').count();
        all.drain(..lead.min(all.len().saturating_sub(1)));
        if all.is_empty() {
            all.push(b'0');
        }
        let mut exponent = self.exponent;
        if let Some(power) = exponent
            && all.len() > self.int.len()
            && power < MAX_EXPONENT
        {
            // A carry made the mantissa longer: `10.0e3` is `1.00e4`, and
            // the last digit stays at the same place. A zero that only
            // holds a place before the marker is dropped.
            let last = all.pop().expect("a longer mantissa has digits");
            if !(frac.is_empty() && last == b'0' && q > 0) {
                frac.insert(0, last);
            }
            exponent = Some(power + 1);
        }
        let text = |digits: Vec<u8>| EcoString::from(String::from_utf8(digits).expect("digits"));
        let number = Self {
            negative: self.negative,
            int: text(all),
            frac: text(frac),
            exponent,
        };
        if number.is_zero() && number.exponent.is_some() {
            // Zero needs no power of ten: `0`, not `0 × 10³`, with the
            // decimals that reach the place (`1.5e-3` to `-2` is `0.00`).
            let decimals = -(q + i64::from(self.exponent.unwrap_or(0)));
            return Self {
                negative: false,
                int: "0".into(),
                frac: "0"
                    .repeat(usize::try_from(decimals).unwrap_or(0).min(MAX_DIGITS - 1))
                    .into(),
                exponent: None,
            };
        }
        Self {
            negative: number.negative && !number.is_zero(),
            ..number
        }
    }

    /// The same number written with a lower power of ten, its marker moved
    /// to the right: `1.00e4` with `3` is `10.0e3`. A number with a power
    /// no higher than `exponent`, or none, stays as it is.
    pub fn with_exponent(&self, exponent: i32) -> Self {
        let Some(own) = self.exponent.filter(|&own| own > exponent) else {
            return self.clone();
        };
        let shift = usize::try_from(i64::from(own) - i64::from(exponent))
            .unwrap_or(usize::MAX)
            .min(MAX_DIGITS);
        let mut int: String = self.int.to_string();
        let mut frac: String = self.frac.to_string();
        let moved = shift.min(frac.len());
        int.push_str(&frac[..moved]);
        frac.drain(..moved);
        int.push_str(&"0".repeat(shift - moved));
        let int = int.trim_start_matches('0');
        Self {
            negative: self.negative,
            int: if int.is_empty() {
                "0".into()
            } else {
                int.into()
            },
            frac: frac.into(),
            exponent: Some(exponent),
        }
    }

    /// The mantissa as it is written in a format: `12 345.678`, `9,81`,
    /// without the sign and the power of ten.
    pub fn format_mantissa(&self, format: &NumberFormat) -> EcoString {
        let mut out = EcoString::new();
        group_int(&self.int, format, &mut out);
        if !self.frac.is_empty() {
            out.push(format.decimal_marker);
            group_frac(&self.frac, format, &mut out);
        }
        out
    }

    /// The number as plain pieces: a minus sign, the mantissa and its
    /// power of ten (`−6.02×10`, raised `23`).
    fn plain_pieces(&self, format: &NumberFormat, out: &mut Pieces) {
        if self.negative {
            out.push(MINUS);
        }
        out.push_str(&self.format_mantissa(format));
        if let Some(exponent) = self.exponent {
            plain_power_of_ten(exponent, out);
        }
    }

    /// The nodes of the number: a minus sign, the mantissa as one number,
    /// and its power of ten.
    fn lower(&self, format: &NumberFormat, span: Span, out: &mut Vec<Node>) {
        if self.negative {
            out.push(Node::symbol(MINUS, span));
        }
        out.push(Node::number(self.format_mantissa(format), span));
        if let Some(exponent) = self.exponent {
            power_of_ten(exponent, span, out);
        }
    }
}

impl Display for Number {
    /// The number as a literal that [`Number::parse`] reads back:
    /// `-6.02e23`.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        if self.negative {
            f.write_char('-')?;
        }
        f.write_str(&self.int)?;
        if !self.frac.is_empty() {
            write!(f, ".{}", self.frac)?;
        }
        if let Some(exponent) = self.exponent {
            write!(f, "e{exponent}")?;
        }
        Ok(())
    }
}

impl Debug for Number {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "Number({self})")
    }
}

/// The digits before a decimal marker, grouped in threes from the marker
/// when there are at least [`NumberFormat::group_min_digits`] of them.
pub(crate) fn group_int(digits: &str, format: &NumberFormat, out: &mut EcoString) {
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
pub(crate) fn group_frac(digits: &str, format: &NumberFormat, out: &mut EcoString) {
    let min = format.group_min_digits.max(1) as usize;
    let group = digits.len() >= min;
    for (i, c) in digits.chars().enumerate() {
        if group && i > 0 && i.is_multiple_of(3) {
            out.push(format.group_separator);
        }
        out.push(c);
    }
}

/// The space of a quantity's plain text where its formula has a thin
/// space: a narrow no-break space (U+202F), so it does not break.
const NARROW_NO_BREAK: char = '\u{202F}';

/// A power of ten as plain pieces: `×10`, raised `−3`.
fn plain_power_of_ten(exponent: i32, out: &mut Pieces) {
    out.push_str("×10");
    out.raise(exponent);
}

/// A piece of a quantity's plain text (see [`Quantity::plain_pieces`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlainPiece {
    /// Its text.
    pub text: EcoString,
    /// Whether it is raised: a power, in ordinary digits and minus signs.
    pub raised: bool,
}

/// The pieces of a quantity's plain text as they are written, a piece
/// running on while it is raised or not as the last.
#[derive(Default)]
struct Pieces(Vec<PlainPiece>);

impl Pieces {
    fn piece(&mut self, raised: bool) -> &mut EcoString {
        if self.0.last().is_none_or(|last| last.raised != raised) {
            self.0.push(PlainPiece {
                text: EcoString::new(),
                raised,
            });
        }
        &mut self.0.last_mut().unwrap().text
    }

    fn push(&mut self, c: char) {
        self.piece(false).push(c);
    }

    fn push_str(&mut self, text: &str) {
        self.piece(false).push_str(text);
    }

    /// An integer, raised: `−1`.
    fn raise(&mut self, n: i32) {
        let piece = self.piece(true);
        if n < 0 {
            piece.push(MINUS);
        }
        piece.push_str(&n.unsigned_abs().to_string());
    }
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

/// `× 10ⁿ`.
fn power_of_ten(exponent: i32, span: Span, out: &mut Vec<Node>) {
    out.push(Node::symbol('×', span));
    out.push(Node::Attach(Arc::new(Attach {
        base: Row::new([Node::number("10".into(), span)]),
        sub: None,
        sup: Some(signed(exponent, span)),
        primes: 0,
        pre_sub: None,
        pre_sup: None,
        span,
    })));
}

/// A row of a signed integer: `−2`.
fn signed(n: i32, span: Span) -> Row {
    let mut nodes = Vec::new();
    if n < 0 {
        nodes.push(Node::symbol(MINUS, span));
    }
    nodes.push(Node::number(n.unsigned_abs().to_string().into(), span));
    Row::new(nodes)
}

fn thin_space(span: Span) -> Node {
    Node::Symbol(Atom {
        text: THIN_SPACE.into(),
        class: MathClass::Space,
        span,
    })
}

/// A unit: factors with powers, `kg m^2 s^-1`.
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct Unit {
    /// The factors, in the order they were written.
    pub factors: EcoVec<UnitFactor>,
}

/// A factor of a unit: a symbol with a power, `s^-2`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct UnitFactor {
    /// The symbol, set upright: `m`, `kg`, `Ω`, `°C`.
    pub symbol: EcoString,
    /// The power it is raised to: `1` unless written, never `0`.
    pub power: i32,
}

/// Why a unit could not be read, and where in its text.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct UnitError {
    /// What is wrong.
    pub message: EcoString,
    /// A hint at how to write it, if there is one.
    pub hint: Option<EcoString>,
    /// The bytes of the unit's text it is about.
    pub range: std::ops::Range<usize>,
}

impl Unit {
    /// Reads a unit: factors separated by spaces, each a symbol with an
    /// optional integer power after `^`: `kg m^2 s^-1`. A symbol is
    /// letters of any script and the signs `°`, `′`, `″` and `%`, and may
    /// be or end in a name for a hard-to-type symbol: `ohm` for `Ω`, `deg`
    /// for `°`, `degC` for `°C`, `micro` for `µ` (`microF`), and an SI
    /// prefix before `ohm` (`kohm`, `Mohm`, `mohm`, `microohm`). A symbol of
    /// several letters that ends in a name but is not one of these is an
    /// error, not letters set as they are: `xohm`, `kdegC`. The names are
    /// those of the core's set of units ([`UnitRegistry::si`]).
    pub fn parse(text: &str) -> Result<Self, UnitError> {
        Self::parse_in(text, UnitRegistry::si())
    }

    /// Reads a unit as [`Unit::parse`] does, with the names of the units and
    /// prefixes of a registry.
    pub fn parse_in(text: &str, registry: &UnitRegistry) -> Result<Self, UnitError> {
        let mut factors = EcoVec::new();
        for (start, word) in words(text) {
            let range = start..start + word.len();
            let error = |message: &str, hint: Option<&str>| UnitError {
                message: message.into(),
                hint: hint.map(Into::into),
                range: range.clone(),
            };
            let (symbol, power) = match word.split_once('^') {
                Some((symbol, power)) => (symbol, Some(power)),
                None => (word, None),
            };
            if let Some(bad) = symbol
                .chars()
                .find(|&c| !(c.is_alphabetic() || matches!(c, '°' | '′' | '″' | '%')))
            {
                let hint = match bad {
                    '/' => Some("write a quotient with negative powers: `m s^-1`"),
                    '*' | '.' | '·' | '⋅' => {
                        Some("separate the factors of a unit with spaces: `N m`")
                    }
                    c if c.is_ascii_digit() => Some("a power follows `^`: `m^2`"),
                    _ => None,
                };
                return Err(error(&format!("`{bad}` cannot be part of a unit"), hint));
            }
            if symbol.is_empty() {
                return Err(error("a power needs a unit before it", None));
            }
            let power = match power {
                None => 1,
                Some(power) => {
                    let p = power.strip_prefix('(').and_then(|p| p.strip_suffix(')'));
                    let p = p.unwrap_or(power);
                    let (negative, digits) = match p.strip_prefix(['-', MINUS]) {
                        Some(d) => (true, d),
                        None => (false, p.strip_prefix('+').unwrap_or(p)),
                    };
                    let magnitude = (!digits.is_empty()
                        && digits.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| digits.parse::<i32>().ok())
                    .flatten();
                    let Some(magnitude) = magnitude else {
                        return Err(error(
                            "the power of a unit is an integer",
                            Some("write `m^2` or `s^-1`"),
                        ));
                    };
                    if magnitude == 0 || magnitude > MAX_UNIT_POWER {
                        return Err(error(
                            &format!(
                                "the power of a unit is a whole number from 1 to {MAX_UNIT_POWER}, or its negative"
                            ),
                            None,
                        ));
                    }
                    if negative { -magnitude } else { magnitude }
                }
            };
            let Some(symbol) = expand(symbol, registry) else {
                return Err(unknown_name(symbol, range.start, registry));
            };
            factors.push(UnitFactor { symbol, power });
        }
        if factors.is_empty() {
            return Err(UnitError {
                message: "a unit cannot be empty".into(),
                hint: Some("write its symbols: `m s^-1`".into()),
                range: 0..text.len(),
            });
        }
        Ok(Self { factors })
    }

    /// Whether the unit is one of plane angle written right after its
    /// number: `°`, `′` or `″`.
    pub fn is_angle(&self) -> bool {
        matches!(self.factors.as_slice(), [f] if f.power == 1 && matches!(f.symbol.as_str(), "°" | "′" | "″"))
    }

    /// The nodes of the unit: each factor upright, with its power, and a
    /// thin space between factors.
    fn lower(&self, span: Span, out: &mut Vec<Node>) {
        for (i, factor) in self.factors.iter().enumerate() {
            if i > 0 {
                out.push(thin_space(span));
            }
            let symbol = unit_symbol(&factor.symbol, span);
            if factor.power == 1 {
                out.push(symbol);
            } else {
                out.push(Node::Attach(Arc::new(Attach {
                    base: Row::new([symbol]),
                    sub: None,
                    sup: Some(signed(factor.power, span)),
                    primes: 0,
                    pre_sub: None,
                    pre_sup: None,
                    span,
                })));
            }
        }
    }
}

/// The node of a unit's symbol: one symbol atom of the ordinary class,
/// shaped as one run (`kg`, `°C`). Layout sets it upright, or in the
/// alphabet chosen around the formula (bold, sans), as it sets numbers, and
/// spaces it as an ordinary atom. Quoted text would be spaced from its
/// neighbours like a word, which a unit is not: only the thin spaces
/// [`Quantity::lower`] and [`Unit::lower`] put in separate it from its
/// number and from the other factors.
fn unit_symbol(symbol: &EcoString, span: Span) -> Node {
    Node::Symbol(Atom {
        text: symbol.clone(),
        class: MathClass::Normal,
        span,
    })
}

/// The words of a text separated by whitespace, with the byte offset each
/// starts at.
fn words(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut rest = text;
    let mut offset = 0;
    std::iter::from_fn(move || {
        let trimmed = rest.trim_start();
        offset += rest.len() - trimmed.len();
        if trimmed.is_empty() {
            return None;
        }
        let end = trimmed.find(char::is_whitespace).unwrap_or(trimmed.len());
        let word = (offset, &trimmed[..end]);
        rest = &trimmed[end..];
        offset += end;
        Some(word)
    })
}

/// A symbol with a name for a hard-to-type symbol expanded: `ohm` is `Ω`,
/// `microF` is `µF`, `kohm` is `kΩ`. `None` for a symbol of several
/// letters that ends in a name but is neither the name, nor a prefix's
/// spelled-out name (`micro`) before a symbol, nor a prefix before a name
/// that takes one: `xohm`, `kdeg`, which would otherwise be set as the
/// letters they are.
fn expand(symbol: &str, registry: &UnitRegistry) -> Option<EcoString> {
    if let Some(unit) = registry.unit_name(symbol) {
        return Some(unit.symbol.clone());
    }
    // A prefix spelt out alone: `micro` is `µ`.
    if symbol.chars().count() > 1
        && let Some(prefix) = registry
            .prefixes
            .iter()
            .find(|p| p.names.iter().any(|n| n == symbol))
    {
        return Some(prefix.symbol.clone());
    }
    // A prefix before a name that takes one: `kohm`, `microohm`.
    for unit in registry.units.iter().filter(|u| u.prefixed_names) {
        for name in &unit.names {
            if let Some(prefix) = symbol.strip_suffix(name.as_str())
                && let Some(prefix) = registry.prefix_spelling(prefix)
            {
                let mut out = prefix.symbol.clone();
                out.push_str(&unit.symbol);
                return Some(out);
            }
        }
    }
    // A prefix's other spelling before a symbol: `micro`, or the Greek
    // small letter mu (U+03BC), which many keyboards type and which is the
    // micro sign (U+00B5) before any symbol, so that a document has one
    // micro: `microF` and `μF` are `µF`.
    for prefix in &registry.prefixes {
        for name in &prefix.names {
            if let Some(rest) = symbol.strip_prefix(name.as_str())
                && !rest.is_empty()
                // A name that takes no prefix takes none spelt out either
                // (`microdeg`), and one that takes a prefix takes only one
                // (`microkohm`).
                && !registry.names().any(|(n, _)| n == rest)
                && !registry
                    .units
                    .iter()
                    .filter(|u| u.prefixed_names)
                    .flat_map(|u| &u.names)
                    .any(|n| rest.ends_with(n.as_str()))
            {
                let mut out = prefix.symbol.clone();
                out.push_str(&expand(rest, registry)?);
                return Some(out);
            }
        }
    }
    if ends_in_name(symbol, registry) {
        return None;
    }
    Some(symbol.into())
}

/// Whether a symbol ends in a unit's name, or a prefix spelt out, after
/// other letters: `xohm`, `kdegC`.
fn ends_in_name(symbol: &str, registry: &UnitRegistry) -> bool {
    registry
        .names()
        .any(|(name, _)| symbol.len() > name.len() && symbol.ends_with(name))
}

/// The error for a symbol that ends in a name it cannot be read with:
/// `xohm`, `kdegC`. It points at the symbol, which starts at `start` in the
/// unit's text.
fn unknown_name(symbol: &str, start: usize, registry: &UnitRegistry) -> UnitError {
    let (name, unit) = registry
        .names()
        .filter(|(name, _)| symbol.len() > name.len() && symbol.ends_with(name))
        .max_by_key(|(name, _)| name.len())
        .expect("the symbol ends in a name");
    let prefix = &symbol[..symbol.len() - name.len()];
    let (message, hint) = if unit.is_some_and(|u| u.prefixed_names) {
        (
            format!("`{prefix}` is not an SI prefix of `{name}`"),
            format!(
                "write an SI prefix before `{name}`: `k{name}`, `M{name}`, `m{name}`, `micro{name}`"
            ),
        )
    } else {
        (
            format!("`{name}` takes no prefix, so `{symbol}` is not a unit"),
            format!("write `{name}` alone, or separate the factors with spaces"),
        )
    };
    UnitError {
        message: message.into(),
        hint: Some(hint.into()),
        range: start..start + symbol.len(),
    }
}

impl Display for Unit {
    /// The unit as [`Unit::parse`] reads it back: `kg m^2 s^-1`.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        for (i, factor) in self.factors.iter().enumerate() {
            if i > 0 {
                f.write_char(' ')?;
            }
            f.write_str(&factor.symbol)?;
            if factor.power != 1 {
                write!(f, "^{}", factor.power)?;
            }
        }
        Ok(())
    }
}

impl Debug for Unit {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "Unit({self})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn num(text: &str) -> Number {
        Number::parse(text).unwrap()
    }

    #[test]
    fn plain_text_as_lower_sets_it() {
        let q = |value: Option<&str>, pm: Option<&str>, unit: Option<&str>| Quantity {
            value: value.map(num),
            pm: pm.map(num),
            unit: unit.map(|u| Unit::parse(u).unwrap()),
            constant: None,
            span: Span::detached(),
        };
        let text = |q: Quantity| q.plain_text(&NumberFormat::POINT).to_string();
        assert_eq!(text(q(Some("12"), None, Some("m"))), "12\u{202f}m");
        assert_eq!(
            text(q(Some("9.81"), None, Some("m s^-2"))),
            "9.81\u{202f}m\u{202f}s⁻²"
        );
        assert_eq!(text(q(Some("0.5"), None, None)), "0.5");
        assert_eq!(text(q(Some("-6.02e23"), None, None)), "−6.02×10²³");
        assert_eq!(text(q(Some("45"), None, Some("deg"))), "45°");
        assert_eq!(text(q(None, None, Some("kg"))), "kg");
        assert_eq!(
            text(q(Some("9.81"), Some("0.02"), Some("m s^-2"))),
            "(9.81\u{a0}±\u{a0}0.02)\u{202f}m\u{202f}s⁻²"
        );
        assert_eq!(
            text(q(Some("1.2e3"), Some("0.1e3"), None)),
            "(1.2\u{a0}±\u{a0}0.1)×10³"
        );
        assert_eq!(text(q(Some("12345.5"), None, None)), "12\u{202f}345.5");
        assert_eq!(
            q(Some("0.5"), None, None)
                .plain_text(&NumberFormat::COMMA)
                .as_str(),
            "0,5"
        );
    }

    #[test]
    fn plain_pieces_raise_powers() {
        let pieces = |value: &str, unit: Option<&str>| {
            Quantity {
                value: Some(num(value)),
                pm: None,
                unit: unit.map(|u| Unit::parse(u).unwrap()),
                constant: None,
                span: Span::detached(),
            }
            .plain_pieces(&NumberFormat::POINT)
            .into_iter()
            .map(|p| (p.text.to_string(), p.raised))
            .collect::<Vec<_>>()
        };
        let piece = |text: &str, raised| (text.to_owned(), raised);
        assert_eq!(
            pieces("9.81", Some("m s^-2")),
            [piece("9.81\u{202f}m\u{202f}s", false), piece("−2", true)]
        );
        assert_eq!(
            pieces("-6.02e23", Some("mol^-1 kg")),
            [
                piece("−6.02×10", false),
                piece("23", true),
                piece("\u{202f}mol", false),
                piece("−1", true),
                piece("\u{202f}kg", false),
            ]
        );
        assert_eq!(pieces("12", Some("m")), [piece("12\u{202f}m", false)]);
    }

    #[test]
    fn parses_literals() {
        assert_eq!(num("9.81").to_string(), "9.81");
        assert_eq!(num("-0.50").to_string(), "-0.50");
        assert_eq!(num("006.02e+23").to_string(), "6.02e23");
        assert_eq!(num("1E-3").to_string(), "1e-3");
        assert_eq!(num(".5").to_string(), "0.5");
        assert_eq!(num("−2").to_string(), "-2");
        assert_eq!(num("-0.0").to_string(), "0.0");
        for bad in ["", "-", "e5", "1.2.3", "1e", "1,5", "1e99999", "x"] {
            assert!(Number::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn floats_in_shortest_form() {
        assert_eq!(Number::from_float(0.1).unwrap().to_string(), "0.1");
        assert_eq!(Number::from_float(6.02e23).unwrap().to_string(), "6.02e23");
        let float = |value: f64| Number::from_float(value).unwrap().to_string();
        assert_eq!(float(-0.0), "0");
        assert_eq!(float(2.0), "2");
        assert_eq!(float(2.5), "2.5");
        assert_eq!(float(-1500.0), "-1500");
        assert_eq!(float(2.0 * 1.5e8), "3e8");
        assert_eq!(float(1.2e5), "1.2e5");
        assert_eq!(float(0.05), "0.05");
        assert_eq!(float(0.001), "1e-3");
        assert_eq!(float(100.0), "100");
        assert_eq!(float(1000.0), "1e3");
        assert_eq!(float(9.81), "9.81");
        assert_eq!(float(-1.602e-19), "-1.602e-19");
        assert_eq!(float(6.62607015e-34), "6.62607015e-34");
        assert_eq!(float(123456.789), "123456.789");
        assert_eq!(float(1e21), "1e21");
        assert_eq!(float(f64::MAX).len(), "1.7976931348623157e308".len());
        assert_eq!(float(f64::MIN_POSITIVE), "2.2250738585072014e-308");
        assert_eq!(Number::from_float(f64::NAN), None);
        assert_eq!(Number::from_int(-42).to_string(), "-42");
    }

    #[test]
    fn rounds_to_significant_figures() {
        let r = |text: &str, n| num(text).round(n).to_string();
        assert_eq!(r("14.679", 3), "14.7");
        assert_eq!(r("9.8", 3), "9.80");
        assert_eq!(r("9.996", 3), "10.0");
        assert_eq!(r("99.96", 3), "100");
        assert_eq!(r("0.09996", 2), "0.10");
        assert_eq!(r("0.0012345", 3), "0.00123");
        assert_eq!(r("123456", 3), "123000");
        assert_eq!(r("2.5", 1), "3");
        assert_eq!(r("-2.5", 1), "-3");
        assert_eq!(r("-0.0004", 1), "-0.0004");
        assert_eq!(r("-0.00004", 1), "-0.00004");
        assert_eq!(r("0", 3), "0.00");
        assert_eq!(r("6.0221e23", 3), "6.02e23");
        assert_eq!(r("9.99e3", 2), "1.0e4");
        assert_eq!(r("9.99e3", 3), "9.99e3");
        assert_eq!(r("9.996e-3", 3), "1.00e-2");
        assert_eq!(r("0.96e3", 1), "1e3");
        assert_eq!(r("999999e3", 1), "100000e4");
        assert_eq!(r("99.9e3", 2), "10e4");
        assert_eq!(r("950", 1), "1000");
    }

    #[test]
    fn groups_digits_from_five() {
        let f = |text: &str, format: &NumberFormat| {
            num(text)
                .format_mantissa(format)
                .to_string()
                .replace(GROUP_SEPARATOR, " ")
        };
        let en = NumberFormat::POINT;
        let pl = NumberFormat::COMMA;
        assert_eq!(f("1500", &en), "1500");
        assert_eq!(f("15000", &en), "15 000");
        assert_eq!(f("1234567.1234", &en), "1 234 567.1234");
        assert_eq!(f("0.123456", &en), "0.123 456");
        assert_eq!(f("9.81", &pl), "9,81");
        assert_eq!(f("12345.678", &pl), "12 345,678");
    }

    #[test]
    fn parses_units() {
        assert_eq!(
            Unit::parse("kg m^2 s^-1").unwrap().to_string(),
            "kg m^2 s^-1"
        );
        assert_eq!(Unit::parse(" m  s^(-2) ").unwrap().to_string(), "m s^-2");
        assert_eq!(Unit::parse("ohm").unwrap().to_string(), "Ω");
        assert_eq!(Unit::parse("degC").unwrap().to_string(), "°C");
        assert_eq!(Unit::parse("microF").unwrap().to_string(), "µF");
        assert!(Unit::parse("deg").unwrap().is_angle());
        let error = Unit::parse("m/s").unwrap_err();
        assert_eq!(error.range, 0..3);
        assert!(error.hint.unwrap().contains("s^-1"));
        let error = Unit::parse("m s^x").unwrap_err();
        assert_eq!(error.range, 2..5);
        assert!(Unit::parse("m^0").is_err());
        assert_eq!(
            Unit::parse("kg\tm^+2\u{a0}s").unwrap().to_string(),
            "kg m^2 s"
        );
        assert_eq!(Unit::parse("m  s^x").unwrap_err().range, 3..6);
        assert!(Unit::parse("^2").is_err());
        assert!(Unit::parse("  ").is_err());
    }

    #[test]
    fn expands_prefixed_names() {
        let unit = |text: &str| Unit::parse(text).unwrap().to_string();
        assert_eq!(unit("kohm"), "kΩ");
        assert_eq!(unit("Mohm"), "MΩ");
        assert_eq!(unit("mohm"), "mΩ");
        assert_eq!(unit("Gohm"), "GΩ");
        assert_eq!(unit("microohm"), "µΩ");
        assert_eq!(unit("µohm"), "µΩ");
        assert_eq!(unit("\u{3bc}ohm"), "µΩ");
        assert_eq!(unit("\u{3bc}F \u{3bc}m"), "µF µm");
        assert_eq!(unit("daohm"), "daΩ");
        assert_eq!(unit("kohm m"), "kΩ m");
        assert_eq!(unit("V kohm^-1"), "V kΩ^-1");
        assert_eq!(unit("microF"), "µF");
        assert_eq!(unit("degC"), "°C");
        assert_eq!(unit("angstrom"), "Å");
        // Symbols that merely contain a name stay as they are.
        assert_eq!(unit("kg"), "kg");
        assert_eq!(unit("ohmx"), "ohmx");
    }

    #[test]
    fn rejects_unknown_names() {
        let error = Unit::parse("m xohm").unwrap_err();
        assert_eq!(error.range, 2..6);
        assert!(
            error.message.contains("`x` is not an SI prefix"),
            "{error:?}"
        );
        assert!(error.hint.unwrap().contains("kohm"));
        let error = Unit::parse("kdegC").unwrap_err();
        assert_eq!(error.range, 0..5);
        assert!(
            error.message.contains("`degC` takes no prefix"),
            "{error:?}"
        );
        for bad in [
            "mdeg",
            "microdeg",
            "karcmin",
            "Mangstrom",
            "kiloohm",
            "microxohm",
            "microkohm",
            "micromohm",
            "\u{3bc}deg",
            "\u{3bc}kohm",
        ] {
            assert!(Unit::parse(bad).is_err(), "{bad}");
        }
    }
}
