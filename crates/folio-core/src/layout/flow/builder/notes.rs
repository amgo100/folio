//! The notes of footnotes and of the margin (SPEC §7.6, §7.8).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use folio_component::{Abs, Name, Value};

use super::super::leaf::Leaf;
use super::super::notes::{AlignPoint, MarginRules, Note, starts_with_text};
use super::Builder;
use crate::layout::master::length;
use crate::text::TextBlock;

impl Builder<'_> {
    /// The note of a footnote, whose block is `block`: a flow of its own.
    /// Its origins are left out, as paragraphs' indices in the build's
    /// text move with edits elsewhere, and a note is the same wherever it
    /// is.
    pub(super) fn note(&self, block: &TextBlock, continued: Option<usize>) -> Arc<Note> {
        // A declared note is set as a sidenote is (#1334).
        let figure = block.element.namespace.is_none()
            && matches!(block.element.name.as_str(), "marginfigure" | "figure");
        let min_width = length(&block.style, self.cx.props, "note-min-width").max(Abs::zero());
        let bleed = match (block.style).value(
            self.cx.props,
            crate::layout::builtin(self.cx.props, "bleed"),
        ) {
            Some(Value::Array(items)) if figure => match items.as_slice() {
                [Value::Keyword(k), Value::Length(l)] if k.as_str() == "body" => {
                    (*l).clamp(Abs::zero(), self.width / 2.0)
                }
                _ => Abs::zero(),
            },
            _ => Abs::zero(),
        };
        let mut builder = Builder {
            width: self.body,
            in_note: true,
            settings: match block.margin {
                true => self.notes.margin(self.body, min_width, bleed),
                false => self.notes.foot.clone(),
            },
            ..self.nested()
        };
        let mark = continued.and_then(|i| builder.paragraph_info(i));
        let part = self.asked_part(block).filter(|_| block.margin);
        let found = Rc::new(Cell::new(None));
        builder.part = part
            .clone()
            .map(|name| (block.location, name, found.clone()));
        let mut flow = builder.flow(block);
        let point = match self.align_point(block, found.get()) {
            // A margin figure that starts with a picture stands level by its
            // top, not by the picture's foot (D-965-1).
            AlignPoint::Auto if figure && !starts_with_text(&flow) => AlignPoint::Top,
            point => point,
        };
        let no_part = part.filter(|_| found.get().is_none());
        flow.origins.clear();
        flow.cells.clear();
        // The mark stands where the note's first paragraph does.
        let first = flow.items.iter().find_map(|item| match &item.leaf {
            Leaf::Paragraph(p) => Some(p.slot),
            _ => None,
        });
        let mark = match (mark, first) {
            (Some(mark), Some(slot)) if mark.slot != slot => Some(self.reslot(&mark, slot)),
            (mark, _) => mark,
        };
        let margin = block.margin.then(|| MarginRules {
            point,
            figure,
            // `auto`: as far as the column's top, as `\marginpar` (D-81-3).
            max_raise: match block.style.value(
                self.cx.props,
                crate::layout::builtin(self.cx.props, "note-max-raise"),
            ) {
                Some(Value::Length(l)) => (*l).max(Abs::zero()),
                _ => Abs::inf(),
            },
            min_width,
            bleed,
            gap: length(&block.style, self.cx.props, "wrap-gap").max(Abs::zero()),
        });
        Arc::new(Note {
            location: block.location,
            span: block.span,
            flow,
            body: self.body,
            mark,
            blank: false,
            margin,
            no_part,
        })
    }

    /// The part of `block` whose first baseline its `align-point:
    /// baseline(..)` takes (SPEC §7.1).
    pub(super) fn asked_part(&self, block: &TextBlock) -> Option<Name> {
        let asked = (block.style).value(
            self.cx.props,
            crate::layout::builtin(self.cx.props, "align-point"),
        );
        match asked {
            Some(Value::Call(_, args)) => match args.as_slice() {
                [Value::Keyword(part)] => Some(part.clone()),
                _ => None,
            },
            _ => None,
        }
    }

    /// The point of `block` that its `align-point` names, where the leaves
    /// `found` are those of the part it asks for.
    pub(super) fn align_point(
        &self,
        block: &TextBlock,
        found: Option<(usize, usize)>,
    ) -> AlignPoint {
        let asked = (block.style).value(
            self.cx.props,
            crate::layout::builtin(self.cx.props, "align-point"),
        );
        match (asked, found) {
            (_, Some((from, to))) => AlignPoint::Part(from, to),
            (Some(Value::Keyword(k)), _) => match k.as_str() {
                "top" => AlignPoint::Top,
                "center" => AlignPoint::Center,
                "bottom" => AlignPoint::Bottom,
                _ => AlignPoint::Baseline,
            },
            (Some(Value::Call(..)), _) => AlignPoint::Baseline,
            _ => AlignPoint::Auto,
        }
    }
}
