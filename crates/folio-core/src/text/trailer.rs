//! Trailers: what an element sets at the end of its content (SPEC §5.1).

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{Location, Value};
use folio_text::Paragraph;

use crate::diag::Diagnostic;
use crate::eval::Element;
use crate::style::{
    BlockKind, ComputedStyle, Expansion, Piece as TemplatePiece, StyledNode, TemplateBlock,
    builtin_id,
};
use crate::variants::select::Space;
use crate::variants::select::SpaceKind;

use super::Collector;
use super::builder::Builder;
use super::role::LayoutRole;
use super::types::{TextBlock, TextFlow, TextSource, TextSpace};

impl Collector<'_> {
    /// Sets the trailer of an element that no body placed, at the end of
    /// its block: one below its content (`trailer-position: below`,
    /// D-2054-1), as a block; and a bodiless element's, or that of one whose
    /// template places no body, in a paragraph of its own.
    pub(super) fn trailer_unplaced(&mut self, element: &Element, node: &StyledNode) {
        let Some(trailer) = node.trailer.clone() else {
            return;
        };
        if self.trailers_set.contains(&element.location) {
            return;
        }
        self.trailers_set.push(element.location);
        if let Some(block) = trailer_below(&trailer) {
            let block = TemplateBlock {
                children: trailer_shown(&block.children),
                ..block.clone()
            };
            if self.shows(element, &block.children) {
                // A marker no text took starts the content, not its end.
                let markers = std::mem::take(&mut self.markers);
                self.template_block(element, node, &block);
                self.markers = markers;
            }
            return;
        }
        self.set_trailer(None, element, node, &trailer);
    }

    /// Sets the trailer below a table or a display, whose block is closed,
    /// as a block after it. Below one that layout moves out of the text it
    /// would stay behind, so it is left out with a warning; and below one
    /// that is only measured, it is measured on its own
    /// ([`Self::trailer_space`]).
    pub(super) fn trailer_after(&mut self, element: &Element, node: &StyledNode) {
        if self.measuring == Some(element.location) && self.blocks.is_empty() {
            let content = self.root.take();
            self.trailer_unplaced(element, node);
            self.trailer_measured = self.root.take();
            self.root = content;
            return;
        }
        let role = self.role(element, &node.style);
        let moved = matches!(role, LayoutRole::Float | LayoutRole::Margin)
            && !(self.in_table_cell() || self.in_float());
        if moved || self.blocks.is_empty() {
            self.report_once(
                eco_format!("trailer-moved:{:?}", element.location),
                Diagnostic::warning(
                    element.span,
                    eco_format!(
                        "the trailer below this `{}` is not set, as the `{}` is placed out of \
                         the text",
                        element.name,
                        element.name
                    ),
                )
                .with_hint("put it in a `figure`, and place the figure and set its trailer"),
            );
            return;
        }
        self.trailer_unplaced(element, node);
    }

    /// Keeps the space of the trailer below a table or a display that the
    /// variant shows as `space`, measured in `trailer`: an empty block
    /// after its element's, as the trailer stands where it is shown.
    pub(super) fn trailer_space(&mut self, space: &Space, trailer: TextBlock) {
        let block = TextBlock {
            children: EcoVec::new(),
            ..trailer.clone()
        };
        match self.blocks.last_mut() {
            Some(parent) => parent.children.push(TextFlow::Block(block)),
            // Only a whole document is in no block, and it is no table.
            None => return,
        }
        self.measured.push(TextSpace {
            location: trailer.location,
            part: trailer.part.clone(),
            kind: match space.kind {
                // Its lines are its element's, not its own.
                SpaceKind::Sized => SpaceKind::Hidden,
                kind => kind,
            },
            measure: Some(trailer),
        });
    }

    /// Whether pieces of a trailer below its element's content show
    /// anything: text, or a rule (D-2246-1).
    fn shows(&self, element: &Element, pieces: &[TemplatePiece]) -> bool {
        pieces.iter().any(|piece| match piece {
            TemplatePiece::Text { text, .. } => !text.trim().is_empty(),
            TemplatePiece::Counter { .. } => self.counter_text(element).is_some(),
            TemplatePiece::Block(block) => {
                block.kind == BlockKind::Rule || self.shows(element, &block.children)
            }
            _ => false,
        })
    }

    /// Sets an expanded trailer at the end of paragraph `host`, after a gap
    /// of an em space after which a line may break, so that the trailer
    /// stands at the end of the paragraph's last line where it fits, and
    /// on a line of its own where it does not; its spaces do not break.
    /// Without a host, it is a paragraph of its own in the innermost open
    /// block, where the block now ends.
    pub(super) fn set_trailer(
        &mut self,
        host: Option<usize>,
        element: &Element,
        node: &StyledNode,
        trailer: &Expansion,
    ) {
        let Some(pieces) = &trailer.body else {
            return;
        };
        // An `align-end` trailer is set flush with the end of its line.
        let (flush, pieces): (bool, &[TemplatePiece]) = match pieces.as_slice() {
            [TemplatePiece::Block(block)] if block.kind == BlockKind::Box => {
                let align = block.style.value(self.props, builtin_id!("align"));
                let end = matches!(align, Some(Value::Keyword(k)) if matches!(k.as_str(), "end" | "right"));
                (end, block.children.as_slice())
            }
            other => (false, other),
        };
        let hung = matches!(
            node.style.value(self.props, builtin_id!("trailer-position")),
            Some(Value::Keyword(k)) if k.as_str() == "margin"
        );
        let flush = flush || hung;
        let mut builder = Builder {
            within: element.location,
            ..Builder::default()
        };
        let mut first_style = None;
        self.trailer_text(element, pieces, &mut builder, &mut first_style);
        if builder.text.trim().is_empty() {
            return;
        }
        let gap_style = first_style.unwrap_or_else(|| node.style.clone());
        // The trailer's text is its element's, in its host paragraph.
        let mut full = Builder {
            within: element.location,
            ..Builder::default()
        };
        full.push_part(
            "\u{2003}",
            &gap_style,
            element.span,
            TextSource::WHOLE,
            false,
        );
        let start = full.text.len();
        for piece in &builder.pieces {
            let text = builder.text[piece.range.clone()].to_owned();
            full.push_part(&text, &piece.style, piece.span, TextSource::WHOLE, false);
        }
        let Some(host) = host.filter(|&h| h < self.pending.len()) else {
            // A paragraph of its own, flush with the end of its line, or
            // past it after the gap.
            let before = self.pending.len();
            let (mut own, at) = if hung {
                let pauses = builder.pauses.iter();
                full.pauses
                    .extend(pauses.map(|(at, pause)| (start + at, *pause)));
                (full, start)
            } else {
                (builder, 0)
            };
            own.within = Location::DETACHED;
            self.finish_as(own, &node.style, element.span, element.location);
            if let Some(paragraph) = self.pending.get_mut(before) {
                paragraph.trailer = flush.then_some(at);
                paragraph.hung_from = hung.then_some(0);
            }
            return;
        };
        let (segments, styles) = self.segments_of(&full);
        let paragraph = &mut self.pending[host];
        let base = paragraph.paragraph.text.len();
        let mut text: EcoString = paragraph.paragraph.text.clone();
        text.push_str(&full.text);
        let mut all = paragraph.paragraph.segments.clone();
        all.extend(segments.into_iter().map(|mut s| {
            s.range = s.range.start + base..s.range.end + base;
            s
        }));
        paragraph.paragraph = Paragraph {
            text,
            segments: all,
        };
        paragraph.segments.extend(styles);
        paragraph
            .sources
            .extend(full.sources.into_iter().map(|mut source| {
                source.range = source.range.start + base..source.range.end + base;
                source
            }));
        // The trailer's pieces cover its text in order, from `start`.
        paragraph.pauses.extend(
            builder
                .pauses
                .iter()
                .map(|(at, pause)| (base + start + at, *pause)),
        );
        // A paragraph that ends with two trailers sets the first flush,
        // and the second after it; one after a hung one hangs with it.
        paragraph.trailer = paragraph.trailer.or(flush.then_some(base + start));
        paragraph.hung_from = paragraph.hung_from.or(hung.then_some(base));
    }

    /// The text of a trailer's pieces, with spaces that do not break, into
    /// `builder`; the style of its first piece into `first`.
    fn trailer_text(
        &mut self,
        element: &Element,
        pieces: &[TemplatePiece],
        builder: &mut Builder,
        first: &mut Option<ComputedStyle>,
    ) {
        for piece in pieces {
            let (text, style) = match piece {
                TemplatePiece::Text { text, style } => (text.clone(), style),
                TemplatePiece::Counter { style } => match self.counter_text(element) {
                    Some(number) => (number, style),
                    None => continue,
                },
                TemplatePiece::Block(block) => {
                    self.trailer_text(element, &block.children, builder, first);
                    continue;
                }
                // Content, slots and images are not set in a trailer.
                _ => continue,
            };
            first.get_or_insert_with(|| style.clone());
            let text = text.replace(" ", "\u{a0}");
            builder.push_part(&text, style, element.span, TextSource::WHOLE, false);
        }
    }
}

/// The block of a trailer set below its element's content
/// (`trailer-position: below`, SPEC §5.1).
pub(super) fn trailer_below(trailer: &Expansion) -> Option<&TemplateBlock> {
    match trailer.body.as_deref() {
        Some([TemplatePiece::Block(block)]) if block.kind == BlockKind::Trailer => Some(block),
        _ => None,
    }
}

/// What a trailer shows of its pieces: text, numbers and rules, with the
/// blocks that hold them. Content, slots and images are not set in a trailer.
pub(super) fn trailer_shown(pieces: &[TemplatePiece]) -> EcoVec<TemplatePiece> {
    let shown = pieces.iter().filter_map(|piece| match piece {
        TemplatePiece::Text { .. } | TemplatePiece::Counter { .. } => Some(piece.clone()),
        TemplatePiece::Block(block) => Some(TemplatePiece::Block(TemplateBlock {
            children: trailer_shown(&block.children),
            ..block.clone()
        })),
        _ => None,
    });
    shown.collect()
}
