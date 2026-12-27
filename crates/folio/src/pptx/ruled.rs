//! The ruled lines of answer space (`rule-lines`, SPEC §6.3) on a slide
//! (§11.3, D-1875-1): shapes behind the text that stands on them, as
//! squared paper (`background-grid`) is drawn, where Folio's layout of the
//! slide sets each. The lines of one block are one path.

use std::collections::HashSet;

use folio_component::{Abs, Fragment, FragmentItem, Location};
use folio_core::style::{ComputedStyle, Properties};
use folio_core::text::{SpaceKind, TableRole, TextBlock, TextFlow};
use folio_ooxml::deck::{Shape, TextBody};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::theme::{ColorSlot, Rgb};
use folio_syntax::Span;

use super::cx::{Cx, Render};
use super::looks::{Backdrop, mark};
use super::table::is_row;
use crate::office_shapes::emu;

/// How the name of a shape of ruled lines ends, after its element's.
const NAME: &str = " ruled lines";

/// What tells a ruled block from the others: its location, and the part its
/// template makes of it.
pub(super) type RuledId = (Location, Option<crate::Name>);

/// A block with ruled lines.
#[derive(Clone)]
pub(super) struct Ruled {
    /// The block's own location, which a part that a variant shows as a space
    /// does not share with its element (D-880-1).
    location: Location,
    part: Option<crate::Name>,
    /// Its box, as the step being written styles it.
    boxed: Box<folio_core::layout::BlockBox>,
    /// Its element's name, which names the shape.
    name: String,
    id: ProvenanceId,
}

impl<'a> Cx<'a> {
    /// Whether a block has ruled lines that show on the step being written.
    pub(super) fn is_ruled(&self, block: &TextBlock) -> bool {
        has_lines(self.props, self.own_style(block), block.span)
            && self.space_of(block) != Some(SpaceKind::Hidden)
    }

    /// Whether it has them on some step of its slide, so that it is written
    /// the same way on all of them.
    pub(super) fn ruled_ever(&self, block: &TextBlock) -> bool {
        let restyled = block.part.is_none() && self.matched.ruled_steps.contains(&block.location);
        (restyled || has_lines(self.props, &block.style, block.span))
            && self.space_of(block) != Some(SpaceKind::Hidden)
            || self.is_ruled(block)
    }

    /// The style of a block on the step being written, that of a part its
    /// template's.
    fn own_style<'s>(&'s self, block: &'s TextBlock) -> &'s ComputedStyle {
        match block.part {
            None => self.step_style(block.location, &block.style),
            Some(_) => &block.style,
        }
    }

    /// The blocks with ruled lines among an element's own: its block and
    /// those its template makes, but for the slide's title and the grids,
    /// whose cells draw their own. A row whose cells' text is a line of a
    /// grouped element's is no grid.
    pub(super) fn ruled(&mut self, block: &TextBlock) -> Vec<Ruled> {
        let mut out = Vec::new();
        self.add_ruled(block, &mut out);
        out
    }

    /// Notes that a slide is to draw the lines of `blocks`, an element's,
    /// where layout has them.
    pub(super) fn draws_lines(&mut self, blocks: &[Ruled]) {
        for block in blocks {
            self.report
                .lines_drawn
                .entry(block.id())
                .or_insert_with(|| (block.name.clone(), block.id));
        }
    }

    /// What PowerPoint cannot express, with the blocks whose lines no slide
    /// has after all, as layout sets them on another page than the shapes
    /// they go with.
    pub(super) fn unsupported(&mut self) -> Vec<(&'static str, String, ProvenanceId)> {
        let mut missing: Vec<_> = self
            .report
            .lines_drawn
            .drain()
            .filter(|(id, _)| !self.render.ruled.contains(id) || self.report.lines_cut.contains(id))
            .filter(|(id, _)| self.report.lines_left_out.insert(id.clone()))
            .map(|(_, (element, at))| ("rule-lines", element, at))
            .collect();
        missing.sort_by_key(|(.., at)| *at);
        let mut out = std::mem::take(&mut self.render.unsupported);
        out.extend(missing);
        out
    }

    /// The lines of `ruled`, those of a cell a template makes, alone.
    pub(super) fn lines_of(&mut self, cell: &TextBlock, ruled: Vec<Ruled>) -> Backdrop {
        let nothing = folio_core::text::TextBackdrop {
            items: Default::default(),
            slice: true,
        };
        let mut lines = self.backdrop_of(cell, std::sync::Arc::new(nothing));
        lines.fill = None;
        lines.boxed.border = Default::default();
        lines.ruled = ruled;
        lines
    }

    fn add_ruled(&mut self, block: &TextBlock, out: &mut Vec<Ruled>) {
        let title = self.title.part.is_some_and(|t| std::ptr::eq(t, block));
        if title {
            return;
        }
        if self.is_ruled(block) && !self.box_of(block).is_slide() {
            let boxed = folio_core::layout::BlockBox::of(
                self.own_style(block),
                self.props,
                block.span,
                Abs::zero(),
                Abs::zero(),
            );
            out.push(Ruled {
                location: block.location,
                part: block.part.clone(),
                boxed: Box::new(boxed),
                name: block.element.name.to_string(),
                id: self.id(block.span, block.location),
            });
        }
        for child in &block.children {
            if let TextFlow::Block(b) = child
                && b.part.is_some()
                && (!matches!(b.table, Some(TableRole::Grid { .. }))
                    || (self.grouping.on && is_row(b)))
            {
                self.add_ruled(b, out);
            }
        }
    }
}

/// Whether the ruled lines of a block, or of one it holds, are not the same
/// on every step: `relined` are the blocks a step gives others.
pub(super) fn holds_relined(block: &TextBlock, relined: &HashSet<Location>) -> bool {
    !relined.is_empty()
        && (relined.contains(&block.location)
            || block.children.iter().any(|child| match child {
                TextFlow::Block(b) => holds_relined(b, relined),
                TextFlow::Paragraph(_) => false,
            }))
}

/// Whether two styles of a block give it other ruled lines.
pub(super) fn relines(props: &Properties, styles: [&ComputedStyle; 2], span: Span) -> bool {
    let [a, b] = styles.map(|style| {
        folio_core::layout::BlockBox::of(style, props, span, Abs::zero(), Abs::zero()).rules
    });
    a != b
}

/// Whether a style has ruled lines that show.
pub(super) fn has_lines(props: &Properties, style: &ComputedStyle, span: Span) -> bool {
    let boxed = folio_core::layout::BlockBox::of(style, props, span, Abs::zero(), Abs::zero());
    boxed.rules.is_some_and(|rules| rules.stroke.is_some())
}

impl Ruled {
    pub(super) fn id(&self) -> RuledId {
        (self.location, self.part.clone())
    }

    /// Its own location, at which layout has its box.
    pub(super) fn location(&self) -> Location {
        self.location
    }
}

/// The ruled lines of `blocks` where `laid`, the box of the element that
/// draws them, has them: those of each block as one shape, in the box's
/// coordinates.
pub(super) fn shapes<'r>(
    blocks: &'r [Ruled],
    laid: &Fragment,
) -> Vec<(&'r Ruled, folio_component::Shape)> {
    fn walk<'r>(
        blocks: &'r [Ruled],
        fragment: &Fragment,
        origin: folio_component::Point,
        out: &mut Vec<(&'r Ruled, folio_component::Shape)>,
    ) {
        let location = fragment.location();
        // A part may share its element's location: the stroke tells their
        // lines apart, or the order their boxes nest in.
        let found = blocks
            .iter()
            .filter(|b| b.location == location)
            .filter_map(|block| {
                let stroke = block.boxed.rules.as_ref()?.stroke.as_ref()?;
                let lines = folio_core::layout::ruled_lines(&block.boxed, fragment);
                (!lines.is_empty()).then_some((block, stroke, lines))
            })
            .min_by_key(|(block, stroke, lines)| {
                let other = lines.iter().any(|(.., drawn)| drawn != stroke);
                let taken = out.iter().any(|(b, _)| std::ptr::eq(*b, *block));
                (other, taken)
            });
        if let Some((block, stroke, lines)) = found {
            let mut path = folio_component::Path::new();
            for (at, length, _) in lines {
                let y = origin.y + at.y - stroke.thickness / 2.0;
                let x = origin.x + at.x;
                path.move_to(folio_component::Point::new(x, y));
                path.line_to(folio_component::Point::new(x + length, y));
            }
            out.push((block, folio_component::Shape::stroked(path, stroke.clone())));
        }
        for (at, item) in &fragment.items {
            if let FragmentItem::Group(group) = item {
                walk(blocks, group, origin + *at, out);
            }
        }
    }
    let mut out = Vec::new();
    if !blocks.is_empty() {
        walk(blocks, laid, folio_component::Point::zero(), &mut out);
    }
    out
}

/// Notes which of `blocks` have lines in `laid`, a box a slide draws.
pub(super) fn note(blocks: &[Ruled], laid: &Fragment, render: &mut Render<'_>) {
    let drawn = shapes(blocks, laid);
    render
        .ruled
        .extend(drawn.iter().map(|(block, _)| block.id()));
}

/// [`shapes`] for the shapes writer.
pub(super) fn items(
    blocks: &[Ruled],
    laid: &Fragment,
    slots: &[(ColorSlot, Rgb)],
) -> Vec<folio_ooxml::shapes::Item> {
    shapes(blocks, laid)
        .into_iter()
        .filter_map(|(block, shape)| mark(&shape, format!("{}{NAME}", block.name), block.id, slots))
        .collect()
}

/// Takes the ruled lines out of a shape behind a slide's text. Gives whether
/// it draws anything else; a picture, which holds them, is not kept.
pub(super) fn without_lines(shape: &mut Shape) -> bool {
    let Shape::Drawing { drawing, .. } = shape else {
        return false;
    };
    drawing.items.retain(|item| match item {
        folio_ooxml::shapes::Item::Shape(shape) => !shape.name.ends_with(NAME),
        _ => true,
    });
    !drawing.items.is_empty()
}

/// The ruled lines a grouped element named `name` draws, as a group in its
/// box, `laid`.
pub(super) fn drawing(
    blocks: &[Ruled],
    laid: &Fragment,
    name: &str,
    slots: &[(ColorSlot, Rgb)],
) -> Option<Box<folio_ooxml::shapes::Drawing>> {
    let items = items(blocks, laid, slots);
    let provenance = blocks.first()?.id;
    (!items.is_empty()).then(|| {
        Box::new(folio_ooxml::shapes::Drawing {
            width: emu(laid.size.width),
            height: emu(laid.size.height),
            name: format!("{name}{NAME}"),
            alt: String::new(),
            items,
            provenance,
        })
    })
}

/// Parts the boxes of a group from their text, for ruled lines between
/// them: the boxes first, whose number it gives.
pub(super) fn under_text(panels: &mut Vec<folio_ooxml::deck::Panel>) -> usize {
    let mut texts = Vec::new();
    let mut boxes = Vec::new();
    for panel in panels.drain(..) {
        if panel.fill.is_some() || panel.outline.is_some() {
            boxes.push(folio_ooxml::deck::Panel {
                body: TextBody::default(),
                ..panel.clone()
            });
        }
        if !panel.body.is_empty() {
            texts.push(folio_ooxml::deck::Panel {
                fill: None,
                outline: None,
                ..panel
            });
        }
    }
    let count = boxes.len();
    *panels = boxes;
    panels.extend(texts);
    count
}
