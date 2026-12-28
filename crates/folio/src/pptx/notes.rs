//! Speaker notes, as plain text.

use std::collections::HashMap;

use folio_component::Location;
use folio_core::eval::{Content, Element, Node};
use folio_core::style::{TextPlace, languages};
use folio_ooxml::deck::{DeckRun, Paragraph, TextBody, TextStyle};
use folio_syntax::Span;

use super::cx::Cx;
use super::styles::SUPERSCRIPT;

/// The quantity a formula is, when it is one quantity alone and nothing
/// else: what `qty` and `num` make in text, and what a control's fallback
/// shows (D-969-1).
pub(super) fn lone_quantity(formula: &folio_math::Formula) -> Option<&folio_math::MathCall> {
    formula.lone_text_call()
}

/// The text of speaker notes as it is gathered: pieces, each raised or
/// not.
#[derive(Default)]
struct NoteText {
    pieces: Vec<(String, bool)>,
    marks: folio_text::QuoteReader,
}

impl NoteText {
    fn text(&mut self, text: &str) {
        let mark = self.marks.text(text);
        self.mark(mark);
        self.push(text, false);
    }

    /// Notes that an object, such as a formula, stands next.
    fn object(&mut self) {
        let mark = self.marks.object();
        self.mark(mark);
    }

    fn quote(&mut self, quotes: folio_text::Quotes, double: bool) {
        let mark = self.marks.quote(quotes, double);
        self.mark(mark);
    }

    /// Ends the text so far; what follows starts another.
    fn end(&mut self) {
        let mark = self.marks.end();
        self.mark(mark);
    }

    /// Writes a quotation mark that waited for what follows it.
    fn mark(&mut self, mark: Option<char>) {
        if let Some(mark) = mark {
            self.push(mark.encode_utf8(&mut [0; 4]), false);
        }
    }

    fn push(&mut self, text: &str, raised: bool) {
        match self.pieces.last_mut() {
            Some((last, r)) if *r == raised => last.push_str(text),
            _ => self.pieces.push((text.to_owned(), raised)),
        }
    }

    /// The pieces without the white space at either end, and without the
    /// pieces left empty.
    fn trimmed(mut self) -> Vec<(String, bool)> {
        self.end();
        while let Some((first, _)) = self.pieces.first_mut() {
            *first = first.trim_start().to_owned();
            if !first.is_empty() {
                break;
            }
            self.pieces.remove(0);
        }
        while let Some((last, _)) = self.pieces.last_mut() {
            *last = last.trim_end().to_owned();
            if !last.is_empty() {
                break;
            }
            self.pieces.pop();
        }
        self.pieces.retain(|(text, _)| !text.is_empty());
        self.pieces
    }
}

impl<'a> Cx<'a> {
    /// The speaker notes of note elements, a paragraph each, as plain
    /// text, in `font`, the theme's body font where Folio knows it: a
    /// quantity's powers raised.
    pub(super) fn notes(
        &mut self,
        elements: &HashMap<Location, &Element>,
        locations: &[Location],
        font: Option<&str>,
    ) -> TextBody {
        let mut notes = TextBody::default();
        for location in locations {
            if let Some(element) = elements.get(location).copied() {
                let id = self.id(element.span, element.location);
                // A `#speaker`'s blocks are a paragraph each (D-1014-4);
                // another note element is one.
                let mut texts = Vec::new();
                if folio_core::model::is_speaker(&element.name) {
                    for (name, value) in element.fields.iter() {
                        if let folio_core::eval::Value::Content(content) = value {
                            let at = TextPlace::new(element.location, name);
                            self.note_blocks(content, &at, font, &mut texts);
                        }
                    }
                } else {
                    let mut text = NoteText::default();
                    self.plain_text(element, None, font, &mut text);
                    texts.push(text);
                }
                for text in texts {
                    let pieces = text.trimmed();
                    if !pieces.is_empty() {
                        let text: String = pieces.iter().map(|(t, _)| t.as_str()).collect();
                        self.piece(element.span, element.location, &text);
                        self.piece(Span::detached(), Location::DETACHED, "");
                        let runs = pieces
                            .into_iter()
                            .map(|(text, raised)| DeckRun {
                                text,
                                style: TextStyle {
                                    baseline: raised.then_some(SUPERSCRIPT),
                                    ..TextStyle::default()
                                },
                                provenance: id,
                            })
                            .collect();
                        notes.paragraphs.push(Paragraph::new(runs));
                    }
                }
            }
        }
        notes
    }

    /// The text of blocks of speaker notes, a [`NoteText`] for each block
    /// that holds no blocks, such as a paragraph, a heading or a list's
    /// item, and one for each run of inline content between blocks. A
    /// block that holds blocks gives those of each of its content fields,
    /// and one for each of its content fields that holds none, such as a
    /// figure's caption or a term's name.
    fn note_blocks(
        &self,
        content: &Content,
        at: &TextPlace<'_>,
        font: Option<&str>,
        out: &mut Vec<NoteText>,
    ) {
        let holds_blocks = |content: &Content| {
            content
                .nodes()
                .iter()
                .any(|n| matches!(n, Node::Element(e) if folio_core::model::is_block(e.kind)))
        };
        let mut inline = NoteText::default();
        for node in folio_core::eval::read_nodes(content.nodes()) {
            match node {
                Node::Element(element) if folio_core::model::is_block(element.kind) => {
                    out.push(std::mem::take(&mut inline));
                    let fields = || {
                        element
                            .fields
                            .iter()
                            .filter_map(|(name, value)| match value {
                                folio_core::eval::Value::Content(content) => Some((name, content)),
                                _ => None,
                            })
                    };
                    if fields().any(|(_, content)| holds_blocks(content)) {
                        for (name, content) in fields() {
                            let at = at.inside(element.location, name);
                            if holds_blocks(content) {
                                self.note_blocks(content, &at, font, out);
                            } else {
                                let mut text = NoteText::default();
                                self.plain_content(content, &at, font, &mut text);
                                out.push(text);
                            }
                        }
                    } else {
                        let mut text = NoteText::default();
                        self.plain_text(element, Some(at), font, &mut text);
                        out.push(text);
                    }
                }
                _ => self.plain_node(node, at, font, &mut inline),
            }
        }
        out.push(inline);
    }

    /// The text of an element's content fields, with spaces and line
    /// breaks, for speaker notes in `font`. Values that are not content,
    /// such as lists, hold no text a note shows.
    fn plain_text(
        &self,
        element: &Element,
        at: Option<&TextPlace<'_>>,
        font: Option<&str>,
        out: &mut NoteText,
    ) {
        // A formula is what an inline formula on a slide is: a quantity
        // alone its text (D-969-1), anything else its reading.
        if element.name.namespace.is_none()
            && element.name.name.as_str() == "math"
            && let Some(folio_core::eval::Value::Math(formula)) = element.field("tree")
        {
            out.object();
            match lone_quantity(formula) {
                Some(quantity) => {
                    let pieces = self.quantity_pieces(
                        quantity,
                        &self.doc.number,
                        font,
                        &TextStyle::default(),
                    );
                    for (text, raised) in pieces {
                        out.push(&text, raised);
                    }
                }
                None => out.push(&formula.reading(&self.doc.number), false),
            }
            return;
        }
        let (mark, line) = folio_core::eval::enter(&mut out.marks, element);
        out.mark(mark);
        let mut first = true;
        for (name, value) in element.fields.iter() {
            if let folio_core::eval::Value::Content(content) = value {
                // Another field's text starts anew.
                if !std::mem::take(&mut first) {
                    out.end();
                }
                let within = match at {
                    Some(at) => at.inside(element.location, name),
                    None => TextPlace::new(element.location, name),
                };
                self.plain_content(content, &within, font, out);
            }
        }
        let mark = folio_core::eval::leave(&mut out.marks, element, line);
        out.mark(mark);
    }

    fn plain_content(
        &self,
        content: &Content,
        at: &TextPlace<'_>,
        font: Option<&str>,
        out: &mut NoteText,
    ) {
        for node in folio_core::eval::read_nodes(content.nodes()) {
            self.plain_node(node, at, font, out);
        }
    }

    fn plain_node(&self, node: &Node, at: &TextPlace<'_>, font: Option<&str>, out: &mut NoteText) {
        match node {
            Node::Text { text, .. } => out.text(text),
            Node::Space(_) => out.text(" "),
            Node::Linebreak(_) | Node::Parbreak(_) => out.text("\n"),
            Node::Quote { double, .. } => {
                let quotes = languages(self.db, self.build).quotes(at);
                out.quote(quotes, *double);
            }
            Node::Element(element) => self.plain_text(element, Some(at), font, out),
            Node::Slot(slot) => self.plain_content(&slot.body, at, font, out),
            _ => {}
        }
    }

    /// A quantity's text as runs set it, in pieces, each raised or not
    /// (D-969-1, #975): its powers raised in ordinary digits, and its
    /// narrow no-break spaces ordinary no-break spaces unless the face of
    /// `family` in `style` is a pinned one known to have them, so that
    /// PowerPoint sets neither in another font.
    pub(super) fn quantity_pieces(
        &self,
        quantity: &folio_math::MathCall,
        number: &folio_math::NumberFormat,
        family: Option<&str>,
        style: &TextStyle,
    ) -> Vec<(String, bool)> {
        const NARROW: &str = "\u{202F}";
        // The face PowerPoint sets the run in: it knows bold and italic
        // alone, so it picks among the regular, bold, italic and bold
        // italic faces, which `select` finds, pinned faces first.
        let narrow = family.is_some_and(|family| {
            let variant = folio_fonts::FontVariant {
                weight: if style.bold == Some(true) { 700 } else { 400 },
                style: if style.italic == Some(true) {
                    folio_fonts::FontStyle::Italic
                } else {
                    folio_fonts::FontStyle::Normal
                },
                ..folio_fonts::FontVariant::NORMAL
            };
            // Only a face the project pins decides, so that the output
            // does not depend on the machine's fonts (SPEC §2.4).
            self.doc
                .faces
                .select(family, variant)
                .map(|i| &self.doc.faces.faces()[i])
                .filter(|face| face.pin != folio_core::fonts::Pin::Unpinned)
                .and_then(|face| face.font())
                .is_some_and(|font| font.has_char('\u{202F}'))
        });
        quantity
            .plain_pieces(number)
            .unwrap_or_default()
            .into_iter()
            .map(|piece| {
                let text = if narrow {
                    piece.text.to_string()
                } else {
                    piece.text.replace(NARROW, "\u{a0}").to_string()
                };
                (text, piece.raised)
            })
            .collect()
    }
}
