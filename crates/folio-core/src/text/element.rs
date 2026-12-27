//! Collecting an element: its block, its body and its content fields.

use ecow::{EcoVec, eco_format};
use folio_component::{BODY, ElementKind, Name, Value};
use folio_syntax::Span;

use crate::diag::Diagnostic;
use crate::eval::{self, Content, Element};
use crate::locate::StyledChildren;
use crate::style::{
    Child, ComputedStyle, StyledNode, builtin_id, content_elements, styled_children,
};

use super::builder::Builder;
use super::image::is_image;
use super::inline::raw_text;
use super::math::MathChunk;
use super::role::{LayoutRole, declared_role, is_builtin, is_inline, layout_role};
use super::run_in::only_pauses;
use super::trailer::trailer_below;
use super::types::{CellSpec, MAX_TRACKS, TableRole, TextBlock, TextFlow, TextRunIn, TextSource};
use super::{Collector, Pending};

impl Collector<'_> {
    /// Opens a block of a style: the box of an element, or of its part
    /// `part`.
    pub(super) fn open(&mut self, style: &ComputedStyle, element: &Element, part: Option<Name>) {
        let table = if part.is_none() {
            self.table_role(element)
        } else {
            None
        };
        let number = if part.is_none() {
            self.resolution
                .number(crate::resolve::Target::element(element.location))
                .map(|number| {
                    number
                        .values
                        .iter()
                        .map(|v| v.to_string())
                        .collect::<Vec<_>>()
                        .join(".")
                        .into()
                })
        } else {
            None
        };
        let role = self.role(element, style);
        let float = part.is_none()
            && (role == LayoutRole::Float
                || (element.kind == ElementKind::Float && role != LayoutRole::Margin));
        if float {
            self.float_hints(element, style);
        }
        let areas = match part {
            None => self.areas.get(&element.location).cloned(),
            Some(_) => None,
        };
        let stays = part.is_none() && self.staying.take_if(|at| *at == element.location).is_some();
        let margin = part.is_none() && role == LayoutRole::Margin && !stays;
        let note = part.is_none() && declared_role(element) == LayoutRole::Margin;
        let backdrop = self.background_grid(element, style);
        self.blocks.push(TextBlock {
            style: style.clone(),
            span: element.span,
            location: element.location,
            element: element.name.clone(),
            table,
            part,
            children: EcoVec::new(),
            number,
            float,
            margin,
            note,
            areas,
            template_header: false,
            backdrop,
            run_in: None,
        });
    }

    /// What an element's block is in a table, with its fields checked: a
    /// span or position below 1, or above [`MAX_TRACKS`], is a warning, and
    /// taken as the nearest it may be.
    fn table_role(&mut self, element: &Element) -> Option<TableRole> {
        let mut int = |field: &str, min: i64| -> Option<usize> {
            let eval::Value::Int(n) = element.field(field)? else {
                return None;
            };
            let max = MAX_TRACKS as i64;
            if *n < min || *n > max {
                self.report_once(
                    eco_format!("table-field:{:?}:{field}", element.location),
                    Diagnostic::warning(
                        element.span,
                        eco_format!(
                            "`{field}` of `{}` is {n}; it is taken as {}",
                            element.name,
                            (*n).clamp(min, max)
                        ),
                    )
                    .with_hint(eco_format!("it counts from {min} to {max}")),
                );
            }
            usize::try_from((*n).clamp(min, max)).ok()
        };
        if is_builtin(&element.name, "grid") {
            let header_rows = int("header-rows", 0).unwrap_or(0);
            return Some(TableRole::Grid {
                header_rows,
                layout: header_rows == 0 && element.field(eval::HAS_ROWS).is_none(),
            });
        }
        if is_builtin(&element.name, "cell") {
            return Some(TableRole::Cell(CellSpec {
                colspan: int("colspan", 1).unwrap_or(1),
                rowspan: int("rowspan", 1).unwrap_or(1),
                column: int("column", 1),
                row: int("row", 1),
            }));
        }
        None
    }

    /// Closes the innermost block and adds it to its parent.
    pub(super) fn close(&mut self) {
        let block = self.blocks.pop().expect("a block is open");
        match self.blocks.last_mut() {
            Some(parent) => parent.children.push(TextFlow::Block(block)),
            None => self.root = Some(block),
        }
    }

    /// Collects the paragraphs of an element and its descendants, in a
    /// block of the element's.
    pub(super) fn element(&mut self, element: &Element, node: &StyledNode) {
        if self.anchors_only(element, node) {
            return;
        }
        let noting = self.noting.take();
        if noting != Some(element.location)
            && self.measuring != Some(element.location)
            && self.role(element, &node.style) == LayoutRole::Margin
        {
            self.margin_block(element, node);
            return;
        }
        // A dynamic block whose `fallback` a stylesheet sets shows that in
        // place of its own, as an inline element does (SPEC §10.5).
        let instead = match crate::runtime::static_fallback(
            self.db,
            self.build,
            element,
            node.style.value(self.props, builtin_id!("fallback")),
        ) {
            crate::runtime::Shown::Own => None,
            crate::runtime::Shown::Nothing => return,
            crate::runtime::Shown::Text(text) => Some(text),
        };
        // A slide's block is as large as its master makes it, and the
        // block of an element sized as a picture as wide as its parent's
        // content: `width` sizes the picture (SPEC §7.2, §10.4). Any other
        // block's box is sized by `width` (D-1632-1).
        let sized = self.sized_by_width(&element.name);
        let slide = element.kind == ElementKind::Slide;
        if slide && !sized && !(self.handout || self.build.deck(self.db)) {
            self.check_width(element, &node.style);
        }
        if (sized || slide)
            && node
                .style
                .value(self.props, builtin_id!("width"))
                .is_some_and(|w| *w != Value::Auto)
        {
            self.pictures.push(element.location);
        }
        let space = match self.measuring {
            Some(location) if location == element.location => None,
            _ => self.spaces.get(&(element.location, None)).copied(),
        };
        self.open(&node.style, element, None);
        // An emptied grid lays out no cells; the grid it measures does.
        if space.is_some()
            && let Some(block) = self.blocks.last_mut()
            && matches!(block.table, Some(TableRole::Grid { .. }))
        {
            block.table = None;
        }
        let owner = self.own(element);
        if let Some(text) = instead {
            if space.is_none() {
                let mut builder = self.builder();
                builder.push_part(&text, &node.style, element.span, TextSource::WHOLE, false);
                self.finish(builder, &node.style, element);
            }
            self.owner = owner;
            self.close();
            if let Some(space) = space {
                self.space(space, element);
            }
            return;
        }
        if let Some(expansion) = &node.template {
            // A block a variant shows as a space draws no backdrop (SPEC
            // §5.3, §6.3).
            if let Some(backdrop) = &expansion.backdrop
                && space.is_none()
            {
                self.backdrop(element, &node.style, backdrop);
            }
            self.templated(element, node, expansion);
            self.trailer_unplaced(element, node);
            self.owner = owner;
            self.close();
            return;
        }
        // A marker that no paragraph of the element takes is dropped with
        // it. A space has no paragraph to take one.
        let markers = self.markers.len();
        if let Some(marker) = self.resolution.marker(element.location)
            && marker.part.is_none()
            && space.is_none()
        {
            self.markers.push(Pending {
                text: marker.text.clone(),
                style: node.style.clone(),
                look: node.marker_style().clone(),
                span: element.span,
                location: element.location,
            });
        }
        self.element_content(element, node);
        // The block of a table or a display holds nothing beside it, so a
        // trailer below one follows its block.
        let table = (self.blocks.last())
            .is_some_and(|block| matches!(block.table, Some(TableRole::Grid { .. })));
        let after = (table || is_builtin(&element.name, "math"))
            && (node.trailer.as_deref()).is_some_and(|trailer| trailer_below(trailer).is_some());
        if !after {
            self.trailer_unplaced(element, node);
        }
        if self.markers.len() > markers {
            // No paragraph or display of the element took its marker.
            self.report_once(
                eco_format!("marker-not-set:{:?}", element.location),
                Diagnostic::warning(
                    element.span,
                    "this element's marker is not set, as it holds no text or display to \
                     start",
                )
                .with_hint("start it with text, or hide the marker with `marker: none`"),
            );
        }
        self.markers.truncate(markers);
        self.owner = owner;
        self.close();
        if after {
            self.trailer_after(element, node);
        }
        if let Some(space) = space {
            self.space(space, element);
            if let Some(trailer) = self.trailer_measured.take() {
                self.trailer_space(space, trailer);
            }
        }
    }

    /// Where `element`, styled `style`, is put.
    pub(super) fn role(&self, element: &Element, style: &ComputedStyle) -> LayoutRole {
        layout_role(element, style, self.props)
    }

    /// Whether the innermost blocks open are in a table cell.
    pub(super) fn in_table_cell(&self) -> bool {
        self.blocks
            .iter()
            .any(|b| matches!(b.table, Some(TableRole::Cell(_))))
    }

    /// Whether a block open is a float that may leave the flow. One set over
    /// its space (`display: overlay`), or inside such a block, stands where
    /// it is written (SPEC §6.3).
    pub(super) fn in_float(&self) -> bool {
        let (placement, display) = (builtin_id!("placement"), builtin_id!("display"));
        let overlaid = |b: &TextBlock| {
            matches!(
                b.style.value(self.props, display),
                Some(Value::Keyword(k)) if k.as_str() == "overlay"
            )
        };
        let mut outside = self.blocks.iter().take_while(|b| !overlaid(b));
        outside.any(|b| {
            b.float
                && !matches!(
                    b.style.value(self.props, placement),
                    Some(Value::Keyword(k)) if k.as_str() == "here"
                )
        })
    }

    /// Makes an element the owner of text without a node of its own,
    /// unless the document model made it (a paragraph, list or section,
    /// whose span is that of its first node or heading), and returns the
    /// previous owner.
    pub(super) fn own(&mut self, element: &Element) -> Span {
        let previous = self.owner;
        let made = ["paragraph", "list", "enum", "terms"]
            .iter()
            .any(|name| is_builtin(&element.name, name))
            || crate::model::is_made_section(element);
        if !made && !element.span.is_detached() {
            self.owner = element.span;
        }
        previous
    }

    pub(super) fn element_content(&mut self, element: &Element, node: &StyledNode) {
        // A slide of a handout is a picture of the slide, in a paragraph
        // of its own (SPEC §10.4); what it holds is on the picture only.
        if self.handout && element.kind == ElementKind::Slide {
            self.handout_slide(element, node);
            return;
        }
        // An animation with frames shares one box among its states (SPEC
        // §10.3).
        if is_builtin(&element.name, "animate") {
            self.states = self.animation_states(element, node);
        }
        // A drawing is one object, in a paragraph of its own (SPEC §9);
        // its primitives are drawn by it alone.
        if is_builtin(&element.name, "draw") || self.is_generated(&element.name) {
            self.drawing(element, node);
            return;
        }
        if eval::is_graphic_primitive(&element.name) {
            self.stray_primitive(element);
            return;
        }
        // A code block is a paragraph whose lines end in forced breaks.
        if let Some(text) = raw_text(element) {
            let mut builder = self.builder();
            builder.raw(text, &node.style, element.span);
            self.finish(builder, &node.style, element);
            return;
        }
        // An element with no content to set, such as a component's block
        // without fields of content: layout draws its box, and nothing in
        // it. A misplaced `#doc` is reported by the document model.
        if !is_builtin(&element.name, "doc")
            && !element
                .fields
                .iter()
                .any(|(_, value)| matches!(value, eval::Value::Content(_)))
        {
            // A display is laid out by math layout, as its block's
            // content; images are reported as such. The markers waiting
            // for a paragraph go beside it.
            if let Some(index) = self.formula(element, node, true) {
                self.maths[index].lead = self.lead();
                return;
            }
            // An outline or figure list (SPEC §4.5): a paragraph for each
            // entry Resolve listed, in the list's style.
            if is_builtin(&element.name, "outline") || is_builtin(&element.name, "list-of") {
                self.entries(element, node);
                return;
            }
            // A component's block of reference text, such as a
            // bibliography (SPEC §3.2, D-1586-1): a paragraph for each entry
            // Resolve set.
            if let Some(entries) = self.resolution.reference_list(element) {
                for entry in entries {
                    let mut builder = self.builder();
                    builder.push_part(entry, &node.style, element.span, TextSource::WHOLE, false);
                    self.finish(builder, &node.style, element);
                }
                return;
            }
            // An image where blocks stand is a paragraph of its own.
            if is_image(&element.name) {
                let mut builder = self.builder();
                self.image_object(&node.style, element, node, &mut builder);
                self.finish(builder, &node.style, element);
                return;
            }
            if is_builtin(&element.name, "math") {
                self.not_laid_out(element);
                return;
            }
            // The place of what is collected, in an entry that nothing is
            // printed in, which a space may measure (SPEC §6.2).
            if crate::model::collected::is_slot(element) {
                return;
            }
            // An empty grid or cell is laid out as such (SPEC §7.4).
            if is_builtin(&element.name, "grid") || is_builtin(&element.name, "cell") {
                return;
            }
            self.report_once(
                eco_format!("not-laid-out:{}", element.name),
                Diagnostic::warning(
                    element.span,
                    eco_format!(
                        "`{}` is not laid out yet, so the output shows at most its box",
                        element.name
                    ),
                )
                .with_hint("this version of Folio checks it but does not draw what it holds"),
            );
            return;
        }
        // The body and the parts, in the order of the element's fields, as
        // they are written. Each element and part finds its styled node by
        // location or name, so a node that a later stage dropped or added
        // shifts no other (`crate::locate`).
        let parts = element
            .fields
            .iter()
            .any(|(key, value)| key != BODY && matches!(value, eval::Value::Content(_)));
        let kids = if parts {
            styled_children(element, node)
        } else {
            Vec::new()
        };
        for (key, value) in element.fields.iter() {
            let eval::Value::Content(content) = value else {
                continue;
            };
            if key == BODY {
                let mut body_kids = StyledChildren::new(node);
                self.body(content, &node.style, element, node, &mut body_kids);
            } else if let Some(field) = Name::new(key)
                && let Some(part_node) = kids.iter().find_map(|(child, node)| match child {
                    Child::Part(name, _) if *name == key.as_str() => Some(*node),
                    _ => None,
                })
            {
                let mut part_kids = StyledChildren::new(part_node);
                self.open(&part_node.style, element, Some(field.clone()));
                let markers = self.markers.len();
                // An element shown with a template has no marker (SPEC
                // §5.3): the template places its number.
                if let Some(marker) = self.resolution.marker(element.location)
                    && marker.part.as_ref() == Some(&field)
                    && node.template.is_none()
                {
                    self.markers.push(Pending {
                        text: marker.text.clone(),
                        style: part_node.style.clone(),
                        look: part_node.marker_style().clone(),
                        span: element.span,
                        location: element.location,
                    });
                }
                self.content(content, &part_node.style, element, &mut part_kids);
                self.markers.truncate(markers);
                self.close();
                if let Some(space) = self.spaces.get(&(element.location, Some(field))).copied() {
                    self.space(space, element);
                }
            }
        }
    }

    /// Collects the body of `element`, as [`Self::content`] does, and sets
    /// the element's block trailer (SPEC §5.1, §5.2) at the end of the
    /// body's host paragraph: the last of the paragraphs it starts with,
    /// before its first block that is not a paragraph. A body that starts
    /// with such a block takes the trailer in a paragraph of its own at
    /// its start; one whose first paragraphs set no text, at its end.
    pub(super) fn body<'a>(
        &mut self,
        content: &'a Content,
        style: &ComputedStyle,
        element: &Element,
        node: &StyledNode,
        kids: &mut StyledChildren<'a>,
    ) {
        let Some(trailer) = node.trailer.clone() else {
            self.content(content, style, element, kids);
            return;
        };
        // One below the content is set once the element's block holds all
        // the rest ([`Self::trailer_unplaced`]).
        if self.trailers_set.contains(&element.location) || trailer_below(&trailer).is_some() {
            self.content(content, style, element, kids);
            return;
        }
        self.trailers_set.push(element.location);
        let new_paragraph = |this: &Self, from: usize| {
            this.blocks.last().and_then(|b| {
                b.children[from.min(b.children.len())..]
                    .iter()
                    .find_map(|child| match child {
                        TextFlow::Paragraph(i) => Some(*i),
                        TextFlow::Block(_) => None,
                    })
            })
        };
        let host = if is_inline(content) {
            let at = self.blocks.last().map_or(0, |b| b.children.len());
            self.content(content, style, element, kids);
            new_paragraph(self, at)
        } else {
            let elements: Vec<(&Element, &StyledNode)> = content_elements(content)
                .filter_map(|element| Some((element, kids.element(element)?)))
                .collect();
            let runs_in: Vec<bool> = (0..elements.len())
                .map(|i| self.runs_in(&elements, i))
                .collect();
            // A body that starts with another block takes the trailer in a
            // paragraph of its own before it, collected first so that
            // paragraphs keep document order.
            if elements
                .iter()
                .zip(&runs_in)
                .find(|(_, runs_in)| !**runs_in)
                .is_some_and(|((first, _), _)| !is_builtin(&first.name, "paragraph"))
            {
                self.set_trailer(None, element, node, &trailer);
                self.content(content, style, element, kids);
                return;
            }
            let mut host = None;
            let mut leading = true;
            for ((child, child_node), runs_in) in elements.into_iter().zip(runs_in) {
                if runs_in {
                    self.run_in(child, child_node);
                    continue;
                }
                let before = self.blocks.last().map_or(0, |b| b.children.len());
                self.element(child, child_node);
                if !leading {
                    continue;
                }
                if !is_builtin(&child.name, "paragraph") {
                    leading = false;
                    continue;
                }
                // The paragraph element's block, and the paragraph in it.
                let found = self
                    .blocks
                    .last()
                    .and_then(|b| b.children.get(before))
                    .and_then(|child| match child {
                        TextFlow::Block(block) => {
                            block.children.iter().rev().find_map(|c| match c {
                                TextFlow::Paragraph(i) => Some(*i),
                                TextFlow::Block(_) => None,
                            })
                        }
                        TextFlow::Paragraph(i) => Some(*i),
                    });
                if found.is_some() {
                    host = found;
                }
            }
            host
        };
        self.set_trailer(host, element, node, &trailer);
    }

    /// Collects the paragraphs of content, the content of `owner`: one
    /// paragraph if it is inline, else those of its blocks. `kids` finds
    /// the styled node of each element of the content.
    pub(super) fn content<'a>(
        &mut self,
        content: &'a Content,
        style: &ComputedStyle,
        owner: &Element,
        kids: &mut StyledChildren<'a>,
    ) {
        if !is_inline(content) {
            let elements: Vec<(&Element, &StyledNode)> = content_elements(content)
                .filter_map(|element| Some((element, kids.element(element)?)))
                .collect();
            for (i, (element, node)) in elements.iter().enumerate() {
                if self.runs_in(&elements, i) {
                    self.run_in(element, node);
                } else {
                    self.element(element, node);
                }
            }
            return;
        }
        // A paragraph that only pauses shows nothing for them to start.
        let run_ins = match only_pauses(owner) {
            true => Vec::new(),
            false => std::mem::take(&mut self.run_ins),
        };
        let mut builder = self.builder();
        let mut ahead = Vec::new();
        let taken: EcoVec<TextRunIn> = run_ins
            .iter()
            .filter_map(|(element, node)| self.run_in_text(element, node, &mut builder, &mut ahead))
            .collect();
        let mut anchored = Vec::new();
        self.inline(
            content,
            style,
            owner.span,
            kids,
            &mut builder,
            &mut anchored,
        );
        let index = self.pending.len();
        self.finish(builder, style, owner);
        self.set_run_ins(index, taken);
        for (element, node, note) in ahead.into_iter().chain(anchored) {
            match note {
                Some(index) => self.note(element, node, index),
                None => self.element(element, node),
            }
        }
    }

    /// The entries of an outline or figure list (SPEC §4.5), each a
    /// paragraph in the list's style: its marker, its title and its page.
    /// A formula in a title is laid out by math layout as inline formulas
    /// are, an object for each of its chunks, in the list's style (rules
    /// that select the `math` element where it stands do not reach it),
    /// and belongs to the list, as it is set there; its objects name the
    /// formula's source.
    fn entries(&mut self, element: &Element, node: &StyledNode) {
        let Some(crate::resolve::QueryResult::List(entries)) = self
            .resolution
            .query(element.location)
            .map(|q| q.result.clone())
        else {
            return;
        };
        let style = &node.style;
        for entry in &entries {
            let mut builder = self.builder();
            let part = |builder: &mut Builder, text: &str| {
                builder.push_part(text, style, element.span, TextSource::WHOLE, false);
            };
            part(&mut builder, entry.marker.as_deref().unwrap_or(""));
            self.title_pieces(&entry.title, element, node, &mut builder);
            part(&mut builder, &entry.page_text());
            self.finish(builder, style, element);
        }
    }

    /// Adds the text and formulas that a query took from another element,
    /// in the style of the query's.
    pub(super) fn title_pieces(
        &mut self,
        pieces: &[crate::resolve::TitlePiece],
        element: &Element,
        node: &StyledNode,
        out: &mut Builder,
    ) {
        let style = &node.style;
        for piece in pieces {
            match piece {
                crate::resolve::TitlePiece::Text(text) => {
                    out.push_part(text, style, element.span, TextSource::WHOLE, false);
                }
                crate::resolve::TitlePiece::Formula { math, .. } => {
                    if let Some(formula) = self.formula(math, node, false) {
                        let chunks =
                            folio_math::layout::inline_chunks(&self.maths[formula].formula);
                        for chunk in 0..chunks {
                            out.object_with(
                                style,
                                math,
                                node.location,
                                Some(MathChunk { formula, chunk }),
                                None,
                            );
                        }
                    }
                }
            }
        }
    }
}
