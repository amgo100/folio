//! The `footer` of a slide master on the pages of its slides (SPEC §11.3,
//! D-2227-2): `footer { content: field(doc.title) " · " slide-number(); }`,
//! compiled into what stands at the centre and at the end of its line, as
//! PowerPoint's footer and slide-number placeholders do.

use ecow::{EcoString, EcoVec};
use folio_component::{Abs, Name, Point, Rect, Size};

use super::Decl;
use super::value::Declared;
use crate::eval::Value;

/// The `footer` placeholder of a slide master, compiled for the pages of
/// PDF and live slides.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub(crate) struct SlideFooter {
    /// Its text and paragraph properties.
    pub(crate) declarations: EcoVec<Decl>,
    /// Its text, centred: its `content` without the slide's number.
    pub(crate) text: Option<Declared>,
    /// The slide's number with the words beside it, at the end.
    pub(crate) number: Option<Declared>,
}

/// The font size of a footer that sets none, in points, as the PowerPoint
/// master's.
pub(crate) const FOOTER_SIZE: f64 = 12.0;

/// How much of the slide's height is below the body where the slide's
/// layout does not say, on a master with a footer: down from the top of the
/// footer's box, as in PowerPoint.
pub(crate) const FOOTER_INSET: f64 = 3.0 / 40.0;

/// The box of the footer on a slide of `size`: where PowerPoint's footer
/// placeholders stand, whatever the slide's layout.
pub(crate) fn footer_box(size: Size) -> Rect {
    Rect::new(
        Point::new(size.width / 20.0, size.height * (1.0 - FOOTER_INSET)),
        Size::new(size.width * 0.9, size.height / 20.0),
    )
}

/// A piece of a footer's `content`.
#[derive(Debug, Clone, Eq, PartialEq)]
pub(super) enum Piece {
    /// Text the stylesheet writes.
    Text(EcoString),
    /// A count that goes with the words beside it: `page-count()`,
    /// `section-number()`, `section-count()`.
    Count(Declared),
    /// A field of the document or of the slide.
    Field(Declared),
    /// The slide's number.
    Number,
}

/// The characters that set the slide's number off from the other text
/// anywhere: a middle dot, bullets, a bar and dashes.
fn separator(c: char) -> bool {
    matches!(
        c,
        '\u{b7}' | '\u{2022}' | '\u{2219}' | '\u{2027}' | '|' | '\u{2013}' | '\u{2014}'
    )
}

/// Whether a character where the number stood is left out: a space or a
/// separator, a hyphen and a slash included.
fn edge(c: char) -> bool {
    c.is_whitespace() || separator(c) || matches!(c, '-' | '/')
}

/// The separators of a text, with their byte offsets: a [`separator`]
/// anywhere, and a hyphen or a slash with a space or the text's edge on both
/// sides (`Waves - 3`, not `3-4`).
fn separators(text: &str) -> Vec<(usize, char)> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let spaced = |i: usize| {
        i.checked_sub(1).is_none_or(|j| chars[j].1.is_whitespace())
            && chars.get(i + 1).is_none_or(|(_, c)| c.is_whitespace())
    };
    (chars.iter().enumerate())
        .filter(|&(i, &(_, c))| separator(c) || (matches!(c, '-' | '/') && spaced(i)))
        .map(|(_, &at)| at)
        .collect()
}

/// Leaves out the spaces and separators at the end of `pieces`.
fn trim_end(pieces: &mut Vec<Piece>) {
    while let Some(Piece::Text(text)) = pieces.last_mut() {
        *text = text.trim_end_matches(edge).into();
        if !text.is_empty() {
            break;
        }
        pieces.pop();
    }
}

/// Leaves out the spaces and separators at the start of `pieces`.
fn trim_start(pieces: &mut Vec<Piece>) {
    while let Some(Piece::Text(text)) = pieces.first_mut() {
        *text = text.trim_start_matches(edge).into();
        if !text.is_empty() {
            break;
        }
        pieces.remove(0);
    }
}

/// The text of a footer and its number with the words beside it, back to the
/// nearest separator or field on each side, as the PowerPoint writer divides
/// them between its two placeholders (`folio_ooxml`'s `FooterSplit`; the
/// test `slide_footer::pdf_and_powerpoint_divide_a_footer_alike` compares
/// the two).
pub(super) fn split(mut pieces: Vec<Piece>) -> (Option<Declared>, Option<Declared>) {
    let Some(at) = pieces.iter().position(|p| *p == Piece::Number) else {
        return (content(pieces), None);
    };
    let mut after = pieces.split_off(at + 1);
    pieces.pop();
    let mut before = pieces;
    let mut found = None;
    // The words before the number, from the last to the first.
    let mut number = Vec::new();
    while let Some(piece) = before.pop() {
        match piece {
            Piece::Text(text) => match separators(&text).last() {
                Some(&(i, c)) => {
                    found = Some(c);
                    number.push(Piece::Text(text[i..].into()));
                    before.push(Piece::Text(text[..i].into()));
                    break;
                }
                None => number.push(Piece::Text(text)),
            },
            Piece::Count(_) => number.push(piece),
            Piece::Field(_) | Piece::Number => {
                before.push(piece);
                break;
            }
        }
    }
    number.reverse();
    trim_start(&mut number);
    number.push(Piece::Number);
    let mut words = Vec::new();
    while !after.is_empty() {
        match after.remove(0) {
            Piece::Text(text) => match separators(&text).first() {
                Some(&(i, c)) => {
                    found = found.or(Some(c));
                    words.push(Piece::Text(text[..i].into()));
                    after.insert(0, Piece::Text(text[i..].into()));
                    break;
                }
                None => words.push(Piece::Text(text)),
            },
            piece @ Piece::Count(_) => words.push(piece),
            piece @ (Piece::Field(_) | Piece::Number) => {
                after.insert(0, piece);
                break;
            }
        }
    }
    trim_end(&mut words);
    number.extend(words);
    trim_end(&mut before);
    trim_start(&mut after);
    if !before.is_empty() && !after.is_empty() {
        before.push(Piece::Text(match found {
            Some(c) => ecow::eco_format!(" {c} "),
            None => " ".into(),
        }));
    }
    before.extend(after);
    (content(before), content(number))
}

/// The `content` that prints `pieces`; `None` for none.
fn content(pieces: Vec<Piece>) -> Option<Declared> {
    let mut items: EcoVec<Declared> = (pieces.into_iter())
        .filter(|piece| !matches!(piece, Piece::Text(text) if text.is_empty()))
        .map(|piece| match piece {
            Piece::Text(text) => Declared::Value(Value::Str(text)),
            Piece::Count(value) | Piece::Field(value) => value,
            Piece::Number => Declared::Call(
                Name::new("page-number").expect("an identifier"),
                EcoVec::new(),
            ),
        })
        .collect();
    match items.len() {
        0 | 1 => items.pop(),
        _ => Some(Declared::List(items)),
    }
}

/// The font size of a footer that sets none.
pub(crate) fn footer_size() -> Declared {
    Declared::Value(Value::Length(crate::eval::Length::abs(Abs::pt(
        FOOTER_SIZE,
    ))))
}
