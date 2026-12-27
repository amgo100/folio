//! A paragraph's text as it is collected.

use std::ops::Range;

use ecow::EcoVec;
use folio_component::{Abs, Location};
use folio_syntax::Span;
use folio_text::{Lang, OBJECT};

use crate::eval::Element;
use crate::style::ComputedStyle;

use super::math::MathChunk;
use super::types::{TextAnchor, TextBox, TextImage, TextObject, TextSlide, TextSource};

/// A paragraph's text as it is collected.
#[derive(Default)]
pub(super) struct Builder {
    pub(super) text: String,
    /// Ranges of one style and kind, in order, covering the text.
    pub(super) pieces: Vec<Piece>,
    pub(super) sources: Vec<TextSource>,
    /// The elements its object characters stand for.
    pub(super) objects: Vec<TextObject>,
    /// The anchors of its footnotes.
    pub(super) anchors: Vec<TextAnchor>,
    /// Where each `#pause` stands in its text.
    pub(super) pauses: Vec<(usize, Location)>,
    /// The pauses, by index into `pauses`, written while a quotation mark
    /// waited for its form: they move past it when it is written.
    pub(super) quoted_pauses: Vec<usize>,
    /// A quotation mark whose form waits for the character after it.
    pub(super) quote: Option<Quote>,
    /// Where the paragraph's own text starts, after the run-in elements
    /// before it, or a field after what its template drew: a quotation
    /// mark there opens (SPEC §7.2).
    pub(super) fresh: usize,
    /// Where the text ended after what a render template drew last: a
    /// quotation mark that starts a field placed there opens (SPEC §7.2).
    pub(super) drawn: usize,
    /// Where the paragraph's own text starts, after its markers and run-in
    /// elements: a horizontal space there starts the paragraph (SPEC §4.2).
    pub(super) starts: usize,
    /// The innermost inline element instance that text appended now is
    /// in, or [`Location::DETACHED`] for the paragraph's own element.
    pub(super) within: Location,
    /// Where the text of each inline element being collected starts, the
    /// innermost last.
    pub(super) open: Vec<usize>,
    /// The boxes of the inline elements that draw one, in the order they
    /// close.
    pub(super) boxes: Vec<TextBox>,
    /// The markers it starts with, where they hang (SPEC §4.5).
    pub(super) hang: Option<crate::layout::Hang>,
}

/// A quotation mark of markup, in a style and its language.
pub(super) struct Quote {
    pub(super) double: bool,
    pub(super) style: ComputedStyle,
    pub(super) lang: Lang,
    pub(super) span: Span,
}

pub(super) struct Piece {
    pub(super) range: Range<usize>,
    pub(super) style: ComputedStyle,
    pub(super) kind: PieceKind,
    /// Where to report a problem with the piece's style.
    pub(super) span: Span,
}

/// What a piece holds.
#[derive(Copy, Clone, Eq, PartialEq)]
pub(super) enum PieceKind {
    /// Text.
    Text,
    /// The marker of a note: text that a line does not break before.
    Marker,
    /// The object character of an element or image.
    Object,
    /// The object character of an anchor that draws nothing, such as an
    /// unmarked note's or a float's (SPEC §7.2, D-1833-1).
    Anchor,
    /// The object characters of the chunks of an inline formula, as an
    /// index into [`Text::maths`](super::Text::maths): they are one piece and one object
    /// segment, which runs left to right as a unit in right-to-left text
    /// ([`SegmentKind::Object`](folio_text::SegmentKind::Object), #287).
    Formula(usize),
    /// The space character of a horizontal space of this width (SPEC
    /// §4.2), a segment of its own.
    Gap(Abs),
}

impl PieceKind {
    /// Whether it is text, which has a font.
    pub(super) fn is_text(self) -> bool {
        matches!(self, Self::Text | Self::Marker | Self::Gap(_))
    }
}

impl Builder {
    /// Appends text in a style; `span` is the node it is the text of.
    pub(super) fn push(&mut self, text: &str, style: &ComputedStyle, span: Span) {
        self.push_part(text, style, span, 0..text.len(), false);
    }

    /// Appends a space or line break that markup implies, the text of node
    /// `span`. Problems with its style are reported at the text around it,
    /// not at the whitespace.
    pub(super) fn push_implied(&mut self, text: &str, style: &ComputedStyle, span: Span) {
        self.push_part(text, style, span, 0..text.len(), true);
    }

    /// Appends text in a style that is the bytes `within` of the text of
    /// node `span` (see [`TextSource::within`]); `implied` as for
    /// [`Self::push_implied`].
    pub(super) fn push_part(
        &mut self,
        text: &str,
        style: &ComputedStyle,
        span: Span,
        within: Range<usize>,
        implied: bool,
    ) {
        if text.is_empty() {
            return;
        }
        self.flush_quote(text.chars().next());
        let start = self.text.len();
        self.text.push_str(text);
        let end = self.text.len();
        if !span.is_detached() {
            self.sources.push(TextSource {
                range: start..end,
                span,
                within,
                location: self.within,
            });
        }
        let report = if implied { Span::detached() } else { span };
        self.extend(start..end, style, PieceKind::Text, report);
    }

    /// Appends the marker of a note, `text`, which stands for the whole
    /// element at `span`. A line does not break before it, but at a space.
    pub(super) fn marker(&mut self, text: &str, style: &ComputedStyle, span: Span) {
        let start = self.text.len();
        self.text.push_str(text);
        let end = self.text.len();
        if !span.is_detached() {
            self.sources.push(TextSource {
                range: start..end,
                span,
                within: TextSource::WHOLE,
                location: self.within,
            });
        }
        self.extend(start..end, style, PieceKind::Marker, span);
    }

    /// The text without the anchors that draw nothing at its end.
    pub(super) fn shown(&self) -> &str {
        let anchors = self.pieces.iter().rev();
        let end = anchors
            .take_while(|p| p.kind == PieceKind::Anchor)
            .last()
            .map_or(self.text.len(), |p| p.range.start);
        &self.text[..end]
    }

    /// Whether a space would follow another of the element that text
    /// appended now is in, past the anchors that draw nothing, or start the
    /// paragraph. A space inside an element that has closed is that
    /// element's, which a slide's step may leave out.
    pub(super) fn ends_in_own_space(&self) -> bool {
        let end = self.shown().len();
        end <= self.starts
            || self.shown().ends_with(' ')
                && matches!(
                    self.sources.last(),
                    Some(s) if s.range.end == end && s.location == self.within
                )
    }

    /// Whether what was collected last draws nothing: an unmarked anchor,
    /// or a `#pause`.
    pub(super) fn ends_unseen(&self) -> bool {
        self.quote.is_none()
            && (matches!(self.pieces.last(), Some(p) if p.kind == PieceKind::Anchor)
                || matches!(self.pauses.last(), Some((at, _)) if *at == self.text.len()))
    }

    /// Appends the text of a `raw` element, `text`, with its line breaks as
    /// forced ones. Each line is the same part of the element's text, and
    /// each break stands for the newline it replaces.
    pub(super) fn raw(&mut self, text: &str, style: &ComputedStyle, span: Span) {
        let mut at = 0;
        for (i, line) in text.split('\n').enumerate() {
            if i > 0 {
                self.push_part("\u{2028}", style, span, at - 1..at, false);
            }
            self.push_part(line, style, span, at..at + line.len(), false);
            at += line.len() + 1;
        }
    }

    /// The boxes of the paragraph: each without the spaces, and the
    /// anchors that draw nothing, at its ends,
    /// within the text as it ends, and none that holds nothing; outer
    /// boxes before those inside them, in the order of the text.
    pub(super) fn boxes(&mut self) -> EcoVec<TextBox> {
        let text = self.text.as_str();
        // The bytes of `range` that show something, from its first to its
        // last.
        let pieces = &self.pieces;
        let seen = |range: Range<usize>| {
            let mut seen = range.start..range.start;
            let first = pieces.partition_point(|p| p.range.end <= range.start);
            for piece in pieces[first..]
                .iter()
                .take_while(|p| p.range.start < range.end)
                .filter(|p| p.kind != PieceKind::Anchor)
            {
                let from = piece.range.start.max(range.start);
                let part = text.get(from..piece.range.end.min(range.end))?;
                let start = from + part.len() - part.trim_start().len();
                let end = from + part.trim_end().len();
                if start < end {
                    seen = if seen.is_empty() { start } else { seen.start }..end;
                }
            }
            (!seen.is_empty()).then_some(seen)
        };
        // An element's box is pushed as it closes, after those inside it:
        // reversed, an outer box comes first of boxes that hold the same
        // text, which the stable sort keeps.
        let mut boxes: Vec<TextBox> = std::mem::take(&mut self.boxes)
            .into_iter()
            .rev()
            .filter_map(|mut b| {
                let end = b.range.end.min(text.len());
                let start = b.range.start.min(end);
                b.range = seen(start..end)?;
                Some(b)
            })
            .collect();
        boxes.sort_by(|a, b| {
            a.range
                .start
                .cmp(&b.range.start)
                .then(b.range.end.cmp(&a.range.end))
        });
        boxes.into_iter().collect()
    }

    /// Appends a horizontal space of a width (SPEC §4.2), of the element at
    /// `span`, in place of a space that markup gave before it.
    pub(super) fn gap(&mut self, width: Abs, breakable: bool, style: &ComputedStyle, span: Span) {
        // A space that starts a line was put there on purpose, so no line
        // breaks after it, and the markers or run-in elements before it
        // keep the space they end with.
        let mut starts = self.quote.is_none() && self.shown().len() <= self.starts;
        if !starts {
            while self.shown().len() > self.starts && self.trim_space() {}
            starts = self.quote.is_none() && self.shown().ends_with('\u{2028}');
        }
        let space = if breakable && !starts { ' ' } else { '\u{a0}' };
        self.flush_quote(Some(space));
        let start = self.text.len();
        self.text.push(space);
        let end = self.text.len();
        if !span.is_detached() {
            self.sources.push(TextSource {
                range: start..end,
                span,
                within: TextSource::WHOLE,
                location: self.within,
            });
        }
        self.extend(start..end, style, PieceKind::Gap(width), span);
        // Another after it starts the line with it.
        if starts {
            self.starts = end;
        }
    }

    /// Whether the text ends in a horizontal space.
    pub(super) fn ends_in_gap(&self) -> bool {
        self.quote.is_none()
            && matches!(
                self.pieces.iter().rev().find(|p| p.kind != PieceKind::Anchor),
                Some(p) if matches!(p.kind, PieceKind::Gap(_))
            )
    }

    /// Removes a space that ends the text, but for the anchors that draw
    /// nothing after it, which markup's spaces give. A horizontal space
    /// stays. Whether there was one.
    pub(super) fn trim_space(&mut self) -> bool {
        let shown = self.shown();
        if self.quote.is_some() || !shown.ends_with(' ') || self.ends_in_gap() {
            return false;
        }
        let end = shown.len() - 1;
        self.text.remove(end);
        // What stands after the space, or holds it, moves with the text.
        let moved = |at: usize| if at > end { at - 1 } else { at };
        let moved_range = |range: &mut Range<usize>| {
            *range = moved(range.start)..moved(range.end);
        };
        for held in &mut self.boxes {
            moved_range(&mut held.range);
        }
        for at in (self.pauses.iter_mut().map(|(at, _)| at))
            .chain(&mut self.open)
            .chain(self.objects.iter_mut().rev().map(|o| &mut o.at))
        {
            *at = moved(*at);
        }
        for anchor in self.anchors.iter_mut().rev() {
            moved_range(&mut anchor.range);
        }
        let first = self.pieces.partition_point(|p| p.range.end <= end);
        for piece in &mut self.pieces[first..] {
            moved_range(&mut piece.range);
        }
        if self.pieces.get(first).is_some_and(|p| p.range.is_empty()) {
            self.pieces.remove(first);
        }
        if let Some(last) = self.sources.last_mut()
            && last.range.end > end
        {
            if last.range.len() == last.within.len() {
                last.within.end -= 1;
            }
            last.range.end = end;
            if last.range.is_empty() {
                self.sources.pop();
            }
        }
        true
    }

    /// Appends the anchor of `element`, an object that draws nothing, in a
    /// style, standing for its instance `location`.
    pub(super) fn anchor(&mut self, style: &ComputedStyle, element: &Element, location: Location) {
        self.object_with(style, element, location, None, None);
        if let Some(last) = self.pieces.last_mut() {
            last.kind = PieceKind::Anchor;
        }
    }

    /// An object character for an element, for a chunk of its formula, or
    /// for its image.
    pub(super) fn object_with(
        &mut self,
        style: &ComputedStyle,
        element: &Element,
        location: Location,
        math: Option<MathChunk>,
        image: Option<TextImage>,
    ) {
        self.flush_quote(Some(OBJECT));
        let start = self.text.len();
        self.text.push(OBJECT);
        self.objects.push(TextObject {
            at: start,
            element: element.name.clone(),
            span: element.span,
            location,
            math,
            image,
            drawing: None,
            spacer: None,
            slide: None,
            placeholder: None,
        });
        let kind = math.map_or(PieceKind::Object, |m| PieceKind::Formula(m.formula));
        self.extend(start..self.text.len(), style, kind, element.span);
    }

    /// Appends the picture of a slide of a handout (SPEC §10.4).
    pub(super) fn slide_object(
        &mut self,
        style: &ComputedStyle,
        element: &Element,
        location: Location,
        slide: TextSlide,
    ) {
        self.object_with(style, element, location, None, None);
        if let Some(object) = self.objects.last_mut() {
            object.slide = Some(slide);
        }
    }

    /// Appends a range of text or an object character to the pieces: the
    /// last piece grows when it is text and this is text of the same
    /// style, or both are chunks of one formula.
    pub(super) fn extend(
        &mut self,
        range: Range<usize>,
        style: &ComputedStyle,
        kind: PieceKind,
        span: Span,
    ) {
        if let Some(last) = self.pieces.last_mut()
            && matches!(kind, PieceKind::Text | PieceKind::Formula(_))
            && last.kind == kind
            && last.range.end == range.start
            && (last.style.ptr_eq(style) || last.style == *style)
        {
            last.range.end = range.end;
            if last.span.is_detached() {
                last.span = span;
            }
            return;
        }
        self.pieces.push(Piece {
            range,
            style: style.clone(),
            kind,
            span,
        });
    }

    /// Starts a field that a render template places: straight after what the
    /// template drew, a quotation mark is at the start of the field's text.
    /// One that waits for its form stands between the two.
    pub(super) fn start_field(&mut self) {
        if self.quote.is_none() && self.drawn == self.text.len() {
            self.fresh = self.drawn;
        }
    }

    /// Adds a quotation mark, whose form waits for the character after it.
    pub(super) fn quote(&mut self, quote: Quote) {
        let mark = if quote.double { '"' } else { '\'' };
        self.flush_quote(Some(mark));
        self.quote = Some(quote);
    }

    /// Writes the pending quotation mark in its language's form, given the
    /// character after it.
    pub(super) fn flush_quote(&mut self, after: Option<char>) {
        let Some(quote) = self.quote.take() else {
            return;
        };
        let before = match self.shown().len() <= self.fresh {
            true => None,
            false => self.shown().chars().next_back(),
        };
        let mark = quote.lang.quotes().mark(quote.double, before, after);
        let mut buf = [0; 4];
        self.push(mark.encode_utf8(&mut buf), &quote.style, quote.span);
        for index in std::mem::take(&mut self.quoted_pauses) {
            if let Some((at, _)) = self.pauses.get_mut(index) {
                *at += mark.len_utf8();
            }
        }
    }
}
