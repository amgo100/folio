//! Plain script values as text and back, exactly: what the core keeps of a
//! dynamic element of a package between its calls (SPEC §10.5). A number is
//! kept by its bits, so that a state read back is the state written.

use std::fmt::Write;

use ecow::EcoString;
use folio_component::{Abs, Em, Ratio, Scalar};

use crate::eval::{Angle, Array, Dict, Duration, Length, MAX_NESTING, Value};

/// `value` as text; `None` where it holds a value that is not plain, such
/// as content or a function.
pub(crate) fn encode(value: &Value) -> Option<EcoString> {
    let mut out = EcoString::new();
    write(value, &mut out).then_some(out)
}

/// The value that [`encode`] wrote; `None` for any other text.
pub(crate) fn decode(text: &str) -> Option<Value> {
    let mut reader = Reader { text, at: 0 };
    let value = reader.value(0)?;
    (reader.at == text.len()).then_some(value)
}

fn write(value: &Value, out: &mut EcoString) -> bool {
    let float = |out: &mut EcoString, tag: char, n: f64| {
        let _ = write!(out, "{tag}{:x};", n.to_bits());
    };
    match value {
        Value::None => out.push('n'),
        Value::Auto => out.push('o'),
        Value::Bool(true) => out.push('t'),
        Value::Bool(false) => out.push('f'),
        Value::Int(n) => {
            let _ = write!(out, "i{n};");
        }
        Value::Float(n) => float(out, 'd', n.get()),
        Value::Duration(n) => float(out, 'u', n.0.get()),
        Value::Angle(n) => float(out, 'g', n.0.get()),
        Value::Ratio(n) => float(out, 'r', n.get()),
        Value::Length(length) => {
            float(out, 'l', length.abs.to_pt());
            float(out, 'l', length.em.get());
            float(out, 'l', length.rem.get());
        }
        Value::Str(text) => string(out, 's', text),
        Value::Label(label) => string(out, 'b', label),
        Value::Array(items) => {
            let _ = write!(out, "a{};", items.len());
            return items.iter().all(|item| write(item, out));
        }
        Value::Dict(dict) => {
            let _ = write!(out, "m{};", dict.len());
            return dict.iter().all(|(key, value)| {
                string(out, 's', key);
                write(value, out)
            });
        }
        _ => return false,
    }
    true
}

fn string(out: &mut EcoString, tag: char, text: &str) {
    let _ = write!(out, "{tag}{};{text}", text.len());
}

struct Reader<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Reader<'a> {
    fn tag(&mut self) -> Option<u8> {
        let tag = *self.text.as_bytes().get(self.at)?;
        self.at += 1;
        Some(tag)
    }

    /// The text up to the next `;`.
    fn word(&mut self) -> Option<&'a str> {
        let rest = self.text.get(self.at..)?;
        let end = rest.find(';')?;
        self.at += end + 1;
        Some(&rest[..end])
    }

    fn count(&mut self) -> Option<usize> {
        self.word()?.parse().ok()
    }

    fn float(&mut self) -> Option<f64> {
        u64::from_str_radix(self.word()?, 16)
            .ok()
            .map(f64::from_bits)
    }

    fn string(&mut self) -> Option<EcoString> {
        let len = self.count()?;
        let end = self.at.checked_add(len)?;
        let text = self.text.get(self.at..end)?;
        self.at = end;
        Some(text.into())
    }

    fn length_part(&mut self) -> Option<f64> {
        (self.tag()? == b'l').then(|| self.float()).flatten()
    }

    fn value(&mut self, depth: u32) -> Option<Value> {
        if depth > MAX_NESTING {
            return None;
        }
        Some(match self.tag()? {
            b'n' => Value::None,
            b'o' => Value::Auto,
            b't' => Value::Bool(true),
            b'f' => Value::Bool(false),
            b'i' => Value::Int(self.word()?.parse().ok()?),
            b'd' => Value::Float(Scalar::new(self.float()?)),
            b'u' => Value::Duration(Duration(Scalar::new(self.float()?))),
            b'g' => Value::Angle(Angle(Scalar::new(self.float()?))),
            b'r' => Value::Ratio(Ratio::new(self.float()?)),
            b'l' => Value::Length(Length {
                abs: Abs::pt(self.float()?),
                em: Em::new(self.length_part()?),
                rem: Em::new(self.length_part()?),
            }),
            b's' => Value::Str(self.string()?),
            b'b' => Value::Label(self.string()?),
            b'a' => {
                let count = self.count()?;
                let mut items = Vec::new();
                for _ in 0..count {
                    items.push(self.value(depth + 1)?);
                }
                Value::Array(items.into_iter().collect::<Array>())
            }
            b'm' => {
                let count = self.count()?;
                let mut dict = Dict::new();
                for _ in 0..count {
                    let Value::Str(key) = self.value(depth + 1)? else {
                        return None;
                    };
                    dict.insert(key, self.value(depth + 1)?);
                }
                Value::Dict(dict)
            }
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_values_come_back_as_they_were() {
        let mut dict = Dict::new();
        dict.insert("state".into(), Value::Str("żółw; 3".into()));
        dict.insert("left".into(), Value::Duration(Duration(Scalar::new(0.1))));
        dict.insert("on".into(), Value::Bool(true));
        dict.insert(
            "list".into(),
            Value::Array(
                [
                    Value::Int(-3),
                    Value::Float(Scalar::new(1.0 / 3.0)),
                    Value::None,
                    Value::Length(Length::abs(Abs::pt(2.5))),
                    Value::Label("next".into()),
                ]
                .into_iter()
                .collect(),
            ),
        );
        let value = Value::Dict(dict);
        let text = encode(&value).expect("plain");
        assert_eq!(decode(&text), Some(value));
        for cut in 0..text.len() {
            if let Some(part) = text.get(..cut) {
                assert_eq!(decode(part), None);
            }
        }
    }

    #[test]
    fn content_is_not_plain() {
        assert_eq!(encode(&Value::Content(crate::eval::Content::new())), None);
    }
}
