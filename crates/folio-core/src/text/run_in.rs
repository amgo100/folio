//! Run-in elements, which start the paragraph that follows them (SPEC
//! §7.2).

use ecow::{EcoVec, eco_format};
use folio_component::{Abs, BODY, ElementKind, Mapping, Name, Value};

use crate::diag::{self, Diagnostic};
use crate::eval::{self, Element, Node};
use crate::locate::StyledChildren;
use crate::style::{Expansion, Piece as TemplatePiece, StyledNode, builtin_id};

use super::builder::Builder;
use super::role::{LayoutRole, is_builtin, is_inline, layout_role};
use super::types::{RunInText, TextBox, TextFlow, TextRunIn, TextSource};
use super::{Anchored, Collector};

impl Collector<'_> {
    /// Whether element `i` of the blocks `elements` is set at the start of
    /// the paragraph that follows it (`display: run-in`, SPEC §7.2,
    /// D-1643-1): it holds one paragraph's text, and what follows it, past
    /// other run-in elements, is a paragraph. Warns of one that is not,
    /// which is set as a block.
    pub(super) fn runs_in(&mut self, elements: &[(&Element, &StyledNode)], i: usize) -> bool {
        let (element, node) = elements[i];
        if !self.asks_run_in(node) {
            return false;
        }
        // The first element after it that shows something and does not run
        // in itself.
        let next = elements[i + 1..].iter().find(|(e, n)| {
            let joins = || self.asks_run_in(n) && self.no_run_in(e, n).is_none();
            !(only_pauses(e) || joins() && self.share_steps(element, e))
        });
        let hint = if let Some(hint) = self.no_run_in(element, node) {
            hint
        } else if next.is_some_and(|(e, n)| {
            is_builtin(&e.name, "paragraph")
                && n.template.is_none()
                && self.one_line(e, n)
                && layout_role(e, &n.style, self.props) == LayoutRole::Flow
        }) {
            // A slide's title or picture is taken out of its text (SPEC
            // §11.3).
            let taken = next.is_some_and(|(_, n)| {
                !matches!(
                    n.style.value(self.props, builtin_id!("slide-role")),
                    None | Some(Value::None | Value::Auto)
                )
            });
            if taken && self.on_slide() {
                "the paragraph after it has a `slide-role`"
            } else if next.is_none_or(|(e, _)| self.share_steps(element, e)) {
                return true;
            } else {
                "the paragraph after it appears on other steps of the slide than it does"
            }
        } else {
            "write the paragraph it starts right after it, or leave out `display: run-in` for it"
        };
        if self
            .reported
            .insert(eco_format!("run-in:{:?}", element.location))
        {
            diag::report(
                self.db,
                Diagnostic::warning(
                    element.span,
                    "this element cannot run in to a paragraph, so it is set as a block of its own",
                )
                .with_hint(hint),
            );
        }
        false
    }

    /// Why an element cannot run in to any paragraph, whatever follows it:
    /// what would have no place in a line.
    fn no_run_in(&self, element: &Element, node: &StyledNode) -> Option<&'static str> {
        let fields = element.fields.iter();
        let mut content = fields.filter(|(key, v)| {
            *key != BODY && matches!(v, eval::Value::Content(_)) && node.template.is_none()
        });
        if !self.one_line(element, node) || content.next().is_some() {
            return Some(
                "only a heading or another block whose content is text in one paragraph can run in",
            );
        }
        if layout_role(element, &node.style, self.props) != LayoutRole::Flow {
            return Some("its `placement` takes it out of the text");
        }
        if node.trailer.is_some() {
            return Some("it has a `trailer`, which stands at the end of a block");
        }
        if let Some(expansion) = &node.template {
            if expansion.backdrop.is_some() {
                return Some("its template draws a backdrop, which stands behind a block");
            }
            let header = expansion.header.iter().flat_map(|h| h.items.iter());
            let body = expansion.body.iter().flatten();
            if !header.chain(body).all(|piece| in_line(piece, element)) {
                return Some("its template places blocks, which cannot stand in a line");
            }
        }
        if matches!(
            crate::layout::BlockBox::of(
                &node.style,
                self.props,
                element.span,
                Abs::zero(),
                Abs::zero()
            )
            .break_before,
            crate::layout::BreakBefore::Named(_)
        ) {
            return Some("only a block starts the pages of a named master");
        }
        // What its component writes for Word or PowerPoint itself, or a
        // picture of it, stands in the element's place.
        if let Some(mappings) = crate::mapping::target_mappings(self.db, self.build)
            && let Some(Mapping::Component | Mapping::Picture | Mapping::Placeholder) =
                mappings.get(&element.location)
        {
            return Some(
                "its component writes it for this target itself, or it is a picture there",
            );
        }
        // A slide's title goes to the title's place, not to a paragraph
        // (SPEC §11.3).
        let title = matches!(
            node.style.value(self.props, builtin_id!("slide-role")),
            Some(Value::Keyword(k)) if k.as_str() == "title"
        );
        if title && self.on_slide() {
            return Some("it is its slide's title (`slide-role: title`)");
        }
        None
    }

    /// Whether a style says `display: run-in`.
    fn asks_run_in(&self, node: &StyledNode) -> bool {
        matches!(
            node.style.value(self.props, builtin_id!("display")),
            Some(Value::Keyword(k)) if k.as_str() == "run-in"
        )
    }

    /// Whether an element is a block whose body is one paragraph's text, or
    /// whose template sets no block and shows none of the body, as where a
    /// placeholder replaces it in its line.
    fn one_line(&self, element: &Element, node: &StyledNode) -> bool {
        let of_template = |expansion: &Expansion| {
            let header = expansion.header.iter().flat_map(|h| h.items.iter());
            let body = expansion.body.iter().flatten();
            expansion.body.is_some()
                && header.chain(body).all(|piece| {
                    !matches!(piece, TemplatePiece::Block(_) | TemplatePiece::Slot { .. })
                })
        };
        element.kind == ElementKind::Block
            && !is_builtin(&element.name, "raw")
            && !self.is_generated(&element.name)
            && !self.spaces.keys().any(|(at, _)| *at == element.location)
            && (matches!(element.field(BODY), Some(eval::Value::Content(c)) if is_inline(c))
                || node.template.as_deref().is_some_and(of_template))
    }

    /// Collects the block of a run-in element, which holds nothing: its
    /// text waits for the paragraph after it ([`Self::run_in_text`]).
    pub(super) fn run_in(&mut self, element: &Element, node: &StyledNode) {
        self.open(&node.style, element, None);
        self.close();
        self.run_ins.push((element.clone(), node.clone()));
    }

    /// Adds the text of a run-in element to the paragraph it starts (SPEC
    /// §7.2): its marker, its content in its own style, and its separator.
    /// `None` for one that shows nothing.
    pub(super) fn run_in_text<'a>(
        &mut self,
        element: &'a Element,
        node: &'a StyledNode,
        out: &mut Builder,
        anchored: &mut Vec<Anchored<'a>>,
    ) -> Option<TextRunIn> {
        let style = &node.style;
        let owner = self.own(element);
        let outer = std::mem::replace(&mut out.within, element.location);
        let start = out.text.len();
        // An element shown with a template has no marker (SPEC §5.3).
        if node.template.is_none()
            && let Some(marker) = self.resolution.marker(element.location)
            && marker.part.is_none()
        {
            let look = node.marker_style();
            out.push_part(&marker.text, look, element.span, TextSource::WHOLE, false);
        }
        let mut shown = false;
        if let Some(expansion) = &node.template {
            let placed = std::mem::take(&mut self.placed);
            if let Some(header) = &expansion.header {
                self.inline_pieces(element, node, &header.items, out, anchored);
            }
            if let Some(body) = &expansion.body {
                self.inline_pieces(element, node, body, out, anchored);
                shown = true;
            }
            self.placed = placed;
        }
        if !shown && let Some(eval::Value::Content(content)) = element.field(BODY) {
            let mut kids = StyledChildren::new(node);
            self.inline(content, style, element.span, &mut kids, out, anchored);
        }
        // A closing quotation mark takes its form here, not from the
        // separator.
        out.flush_quote(None);
        // Not into the separator of the one before it.
        if out.shown().len() > start {
            out.trim_space();
        }
        let separator = out.text.len();
        let taken = (separator > start).then(|| {
            if crate::layout::paints_box(style, self.props) {
                out.boxes.push(TextBox {
                    range: start..separator,
                    span: element.span,
                    location: element.location,
                    element: element.name.clone(),
                    style: style.clone(),
                });
            }
            if let Some(Value::Str(text)) = style.value(self.props, builtin_id!("run-in-separator"))
            {
                out.push_part(text, style, element.span, TextSource::WHOLE, false);
            }
            TextRunIn {
                range: start..out.text.len(),
                separator,
                location: element.location,
            }
        });
        out.fresh = out.text.len();
        out.starts = out.fresh;
        out.within = outer;
        self.owner = owner;
        taken
    }

    /// Records the run-in elements that paragraph `index` starts with, in
    /// it and in their blocks, the last that the open blocks hold.
    pub(super) fn set_run_ins(&mut self, index: usize, taken: EcoVec<TextRunIn>) {
        if taken.is_empty() || index >= self.pending.len() {
            return;
        }
        for run_in in &taken {
            let block = self.blocks.iter_mut().rev().find_map(|block| {
                let children = block.children.make_mut();
                children.iter_mut().rev().find_map(|child| match child {
                    TextFlow::Block(b) if b.location == run_in.location => Some(b),
                    _ => None,
                })
            });
            if let Some(block) = block {
                block.run_in = Some(Box::new(RunInText {
                    paragraph: index,
                    range: run_in.range.start..run_in.separator,
                }));
            }
        }
        self.pending[index].run_ins = taken;
    }
}

/// Whether `element` is a paragraph that holds pauses and nothing else
/// (`#pause` on a line of its own, SPEC §10.1), which shows nothing.
pub(super) fn only_pauses(element: &Element) -> bool {
    let Some(eval::Value::Content(content)) = element.field(BODY) else {
        return false;
    };
    let mut pauses = false;
    is_builtin(&element.name, "paragraph")
        && content.nodes().iter().all(|node| match node {
            Node::Space(_) => true,
            Node::Element(e) if is_builtin(&e.name, "pause") => {
                pauses = true;
                true
            }
            _ => false,
        })
        && pauses
}

/// Whether what a template's piece places stands in a line of text, as the
/// template of a run-in `element` places it (SPEC §7.2).
pub(super) fn in_line(piece: &TemplatePiece, element: &Element) -> bool {
    let inline = |name: &Name| match element.field(name.as_str()) {
        Some(eval::Value::Content(content)) => is_inline(content),
        _ => true,
    };
    match piece {
        TemplatePiece::Text { .. }
        | TemplatePiece::Counter { .. }
        | TemplatePiece::Image { .. }
        | TemplatePiece::Drawing(_) => true,
        TemplatePiece::Field { name, .. } => inline(name),
        TemplatePiece::Slot {
            name, only, except, ..
        } => only.is_none() && except.is_empty() && inline(name),
        TemplatePiece::Block(_) => false,
    }
}
