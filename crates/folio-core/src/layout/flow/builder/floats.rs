//! The floats, which leave the flow (SPEC §7.5, §7.7).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{Abs, Value};

use super::super::boundary::{Part, strip_spaces};
use super::super::floats::{
    Float, FloatPlace, MAX_DEFER, WrapRules, WrapSide, content_width, held_widths, holds_container,
};
use super::super::notes::{AlignPoint, take_notes};
use super::Builder;
use crate::layout::master::BlockBox;
use crate::text::TextBlock;

impl Builder<'_> {
    /// `block`, whose box is `boxed`, as a float that leaves the flow
    /// (SPEC §7.5): a block of kind `float` in the build's own flow whose
    /// `placement` the page builder makes other than `here`. A float that
    /// hidden content or answer space keeps in place, or whose content
    /// holds a layout container, stays in the flow ([`holds_container`]).
    /// The notes of the footnotes anchored in it leave its flow with it
    /// ([`Float::notes`]).
    pub(super) fn float(&self, block: &TextBlock, boxed: &Arc<BlockBox>) -> Option<Arc<Float>> {
        if !self.floats || !block.float {
            return None;
        }
        let value = |name: &str| {
            block
                .style
                .value(self.cx.props, crate::layout::builtin(self.cx.props, name))
        };
        let mut place = match value("placement") {
            None | Some(Value::Auto) => FloatPlace::Auto,
            Some(Value::Keyword(k)) => match k.as_str() {
                "float" => FloatPlace::Auto,
                "top" => FloatPlace::Top,
                "bottom" => FloatPlace::Bottom,
                "page" => FloatPlace::Page,
                // Its width is known once its flow is built.
                "wrap" => FloatPlace::Wrap(WrapRules {
                    side: match value("side") {
                        Some(Value::Keyword(k)) => match k.as_str() {
                            "left" => WrapSide::Left,
                            "right" => WrapSide::Right,
                            "inner" => WrapSide::Inner,
                            _ => WrapSide::Outer,
                        },
                        _ => WrapSide::Outer,
                    },
                    width: Abs::zero(),
                    gap: match value("wrap-gap") {
                        Some(Value::Length(l)) => (*l).max(Abs::zero()),
                        _ => Abs::pt(6.0),
                    },
                    min_line: match value("wrap-min-line") {
                        Some(Value::Ratio(r)) => self.width * r.get().clamp(0.0, 1.0),
                        _ => self.width * 0.25,
                    },
                    both: matches!(value("wrap-sides"), Some(Value::Keyword(k)) if k.as_str() == "both"),
                    anchor_line: matches!(
                        value("wrap-align"),
                        Some(Value::Keyword(k)) if k.as_str() == "anchor-line"
                    ),
                    // Known once its flow is built, as its width is.
                    point: AlignPoint::Top,
                }),
                _ => return None,
            },
            Some(_) => return None,
        };
        // Nor does content over a space leave the flow (`display:
        // overlay`): it stands where the space does.
        if boxed.overlay
            || self
                .cx
                .space_at
                .contains_key(&(block.location, block.part.clone()))
        {
            return None;
        }
        // A `wrap` float inside a layout container stays in its flow: the
        // text it wraps is the column's (SPEC §3.3, §7.7).
        if matches!(place, FloatPlace::Wrap(_)) && self.in_container() {
            return None;
        }
        let class: EcoString = match value("float-order") {
            Some(Value::Str(s)) => s.clone(),
            Some(Value::Keyword(k)) => k.as_str().into(),
            _ => eco_format!("{}", block.element),
        };
        let max_defer = match value("max-defer") {
            Some(Value::Int(n)) => usize::try_from(*n).unwrap_or(0).min(MAX_DEFER),
            _ => 2,
        };
        let page_area =
            matches!(value("float-area"), Some(Value::Keyword(k)) if k.as_str() == "page");
        let part = self
            .asked_part(block)
            .filter(|_| matches!(place, FloatPlace::Wrap(_)));
        let found = Rc::new(Cell::new(None));
        // It is as wide as the regions of the container it stands in, but
        // for one of the page's areas.
        let regions = self.settings.iter().filter(|s| s.reach.is_zero());
        let settings = match page_area {
            true => EcoVec::new(),
            false => regions.copied().collect(),
        };
        let builder = Builder {
            beyond: self.beyond(),
            settings,
            part: part
                .clone()
                .map(|name| (block.location, name, found.clone())),
            ..self.nested()
        };
        let mut flow = builder.flow_in(block, (**boxed).clone());
        if holds_container(&flow) {
            return None;
        }
        if let FloatPlace::Wrap(rules) = &mut place {
            // As wide as its content, within what leaves the text beside
            // it its narrowest line (D-82-2): the widest of its images and
            // block objects, or half the body where it has none.
            let most = (self.width - rules.gap - rules.min_line).max(Abs::zero());
            let content = content_width(&flow, self.width).unwrap_or(self.width * 0.5);
            rules.width = content.min(most);
            rules.point = match self.align_point(block, found.get()) {
                AlignPoint::Auto => AlignPoint::Top,
                point => point,
            };
        }
        let mut notes = EcoVec::new();
        take_notes(&mut flow, &mut notes);
        // Its origins and marks are left out, as a note's are: a float is
        // the same wherever it is.
        flow.origins.clear();
        flow.marks.clear();
        flow.cells.clear();
        // The spaces around its box separate it from what it is placed
        // next to, which the page builder collapses with theirs: those
        // before the first padding, border or leading, and after the last,
        // as spaces collapse through blocks without padding or borders. Its
        // last line's leading below it stays with it, as kept padding.
        let mut space_before = Abs::zero();
        if let Some(first) = flow.items.first_mut() {
            first.before.parts = strip_spaces(first.before.parts.iter(), &mut space_before);
        }
        let mut space_after = Abs::zero();
        let mut end = strip_spaces(flow.end.parts.iter().rev(), &mut space_after);
        end.make_mut().reverse();
        for part in end.make_mut() {
            if let Part::Lead(h) = part {
                *part = Part::Solid(*h);
            }
        }
        flow.end.parts = end;
        let mut head = flow
            .items
            .first()
            .map(|i| i.before.clone())
            .unwrap_or_default();
        head.parts = head
            .parts
            .iter()
            .filter(|p| !matches!(p, Part::Lead(_)))
            .cloned()
            .collect();
        let held = match &place {
            FloatPlace::Wrap(rules) => {
                held_widths(&flow, self.width, rules.width, self.cx.cache).map(Arc::new)
            }
            _ => None,
        };
        Some(Arc::new(Float {
            location: block.location,
            span: block.span,
            flow,
            held,
            place,
            class,
            max_defer,
            page_area,
            space_before,
            space_after,
            head,
            body: self.width,
            notes,
            no_part: part.filter(|_| found.get().is_none()),
        }))
    }
}
