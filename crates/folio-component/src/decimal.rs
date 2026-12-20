//! Decimal numbers as Folio writes them (SPEC §8.1): the digits of a
//! number as written or rounded, which `num` in the core and the maths
//! functions of components such as `units` show (`9.80`, `6.02e23`), with
//! what a formula, plain text and speech make of a value and its
//! uncertainty ([`Measured`]).
//!
//! A [`Decimal`] keeps its digits, so that `9.80` keeps its last zero, a
//! significant figure. It is never formatted here: a formula's
//! [`MathNode::Number`]s, plain text's [`TextPiece::Number`]s and speech's
//! [`SpeechPiece::Number`]s are literals, which the core writes in the
//! number format of the text they stand in (its decimal marker and digit
//! groups).

use std::fmt::{self, Debug, Display, Formatter, Write};

use ecow::{EcoString, eco_format};

use crate::math::{MathNode, SpeechPiece, TextPiece};

/// The minus sign (U+2212) that negative numbers and powers are written
/// with.
pub const MINUS: char = '−';

/// The largest power of ten a number may be written with, in either
/// direction.
pub const MAX_EXPONENT: i32 = 9999;

/// The most digits a number may have, before and after the marker together.
pub const MAX_DIGITS: usize = 1000;

/// A decimal number: a sign, the digits before and after the decimal
/// marker, and a power of ten. It keeps the digits as written, so that
/// `9.80` keeps its last zero, a significant figure.
#[derive(Clone, Eq, PartialEq, Hash)]
pub struct Decimal {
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

impl Decimal {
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
}

impl Display for Decimal {
    /// The number as a literal that [`Decimal::parse`] reads back:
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

impl Debug for Decimal {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "Decimal({self})")
    }
}

impl Decimal {
    /// The mantissa as a literal, without its sign and power of ten:
    /// `6.02` of `-6.02e23`.
    pub fn mantissa(&self) -> EcoString {
        if self.frac.is_empty() {
            self.int.clone()
        } else {
            eco_format!("{}.{}", self.int, self.frac)
        }
    }

    /// The nodes of the number in a formula: a minus sign, the mantissa
    /// as one number, and its power of ten as `× 10` with a superscript.
    pub fn nodes(&self, out: &mut Vec<MathNode>) {
        if self.negative {
            out.push(MathNode::symbol(MINUS));
        }
        out.push(MathNode::Number(self.mantissa()));
        if let Some(exponent) = self.exponent {
            power_of_ten(exponent, out);
        }
    }

    /// The number as plain text: a minus sign, the mantissa and its power
    /// of ten (`−6.02×10`, raised `23`).
    pub fn plain(&self, out: &mut Vec<TextPiece>) {
        if self.negative {
            out.push(TextPiece::text(MINUS));
        }
        out.push(TextPiece::Number(self.mantissa()));
        if let Some(exponent) = self.exponent {
            out.push(TextPiece::text("×10"));
            out.push(TextPiece::raised(exponent));
        }
    }
}

/// A value with an optional uncertainty, as `num(..)` and a quantity show
/// it: `2.31`, `2.31 ± 0.02`, `(2.31 ± 0.02) m`, `(6.0 ± 0.2) × 10²³`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Measured {
    /// The value.
    pub value: Decimal,
    /// The uncertainty after `±`, never negative.
    pub pm: Option<Decimal>,
}

impl Measured {
    /// A value with an uncertainty, rounded to `figures` significant
    /// figures where given: the value alone, or, with an uncertainty, the
    /// uncertainty, and the value to the place of the uncertainty's last
    /// figure (D-349-2), so that `(1.5 ± 0.3) m` is never `(2 ± 0.3) m`.
    pub fn new(value: Decimal, pm: Option<Decimal>, figures: Option<u32>) -> Self {
        let pm = pm.map(|number| match figures {
            Some(figures) => number.round(figures),
            None => number,
        });
        let value = match (figures, &pm) {
            (Some(figures), Some(pm)) => {
                let rounded = value.round_to_place(pm.figure_place(figures));
                // A power of ten the two shared stays shared, though a
                // carry raised the value's: `(10.0 ± 0.5) × 10³`.
                match (value.exponent, pm.exponent) {
                    (Some(a), Some(b)) if a == b && rounded.exponent != Some(b) => {
                        rounded.with_exponent(b)
                    }
                    _ => rounded,
                }
            }
            (Some(figures), None) => value.round(figures),
            (None, _) => value,
        };
        Self { value, pm }
    }

    /// The power of ten the value and its uncertainty share, which is
    /// written once, after parentheses.
    fn shared(&self) -> Option<i32> {
        let pm = self.pm.as_ref()?;
        self.value
            .exponent
            .filter(|_| self.value.exponent == pm.exponent)
    }

    /// The value and the uncertainty without the power of ten they share.
    fn parts(&self) -> (Decimal, Option<Decimal>) {
        let shared = self.shared();
        let strip = |n: &Decimal| Decimal {
            exponent: if shared.is_some() { None } else { n.exponent },
            ..n.clone()
        };
        (strip(&self.value), self.pm.as_ref().map(strip))
    }

    /// The nodes of a formula: the value, and an uncertainty after `±`,
    /// in parentheses where a power of ten they share or, with `unit`, a
    /// unit follows.
    pub fn nodes(&self, unit: bool, out: &mut Vec<MathNode>) {
        let (value, pm) = self.parts();
        let Some(pm) = pm else {
            value.nodes(out);
            return;
        };
        let shared = self.shared();
        let mut inner = Vec::new();
        value.nodes(&mut inner);
        inner.push(MathNode::symbol('±'));
        pm.nodes(&mut inner);
        if shared.is_some() || unit {
            out.push(MathNode::Delimited {
                open: Some('('),
                body: inner.into_iter().collect(),
                close: Some(')'),
            });
        } else {
            out.extend(inner);
        }
        if let Some(exponent) = shared {
            power_of_ten(exponent, out);
        }
    }

    /// The same as plain text, its spaces no-break ones: `(2.31 ± 0.02)`.
    pub fn plain(&self, unit: bool, out: &mut Vec<TextPiece>) {
        let (value, pm) = self.parts();
        let Some(pm) = pm else {
            value.plain(out);
            return;
        };
        let shared = self.shared();
        let bracket = shared.is_some() || unit;
        if bracket {
            out.push(TextPiece::text("("));
        }
        value.plain(out);
        out.push(TextPiece::text("\u{a0}±\u{a0}"));
        pm.plain(out);
        if bracket {
            out.push(TextPiece::text(")"));
        }
        if let Some(exponent) = shared {
            out.push(TextPiece::text("×10"));
            out.push(TextPiece::raised(exponent));
        }
    }

    /// What speech says: the value, and "plus or minus" the uncertainty.
    pub fn speech(&self, out: &mut Vec<SpeechPiece>) {
        out.push(SpeechPiece::Number(self.value.to_string().into()));
        if let Some(pm) = &self.pm {
            out.push(SpeechPiece::words_in("plus or minus", "plus minus"));
            out.push(SpeechPiece::Number(pm.to_string().into()));
        }
    }
}

/// `× 10ⁿ`.
fn power_of_ten(exponent: i32, out: &mut Vec<MathNode>) {
    out.push(MathNode::symbol('×'));
    out.push(MathNode::Attach {
        base: [MathNode::Number("10".into())].into_iter().collect(),
        sub: None,
        sup: Some(signed_integer(exponent).into_iter().collect()),
        pre_sub: None,
        pre_sup: None,
    });
}

/// The nodes of a signed integer: `−2`.
pub fn signed_integer(n: i32) -> Vec<MathNode> {
    let mut nodes = Vec::new();
    if n < 0 {
        nodes.push(MathNode::symbol(MINUS));
    }
    nodes.push(MathNode::Number(n.unsigned_abs().to_string().into()));
    nodes
}
