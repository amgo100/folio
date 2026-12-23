//! The ruled lines of answer space (`rule-lines`, SPEC §6.3) on a slide
//! (§11.3, D-1875-1): shapes behind the text that stands on them, as
//! squared paper (`background-grid`) is drawn, where Folio's layout of the
//! slide sets each. The lines of one block are one path.

use super::*;

/// A block with ruled lines.
#[derive(Clone)]
pub(super) struct Ruled {
    /// The block's own location, which a part that a variant shows as a space
    /// does not share with its element (D-880-1).
    location: Location,
    /// Its box, as the step being written styles it.
    boxed: Box<folio_core::layout::BlockBox>,
    /// Its element's name, which names the shape.
    name: String,
    id: ProvenanceId,
}

impl<'a> Cx<'a> {
    /// Whether a block has ruled lines that show in the build.
    pub(super) fn is_ruled(&self, block: &TextBlock) -> bool {
        let boxed = self.box_of(block);
        boxed.rules.is_some_and(|rules| rules.stroke.is_some())
            && self.space_of(block) != Some(SpaceKind::Hidden)
    }

    /// The blocks with ruled lines among an element's own: its block and
    /// those its template makes.
    pub(super) fn ruled(&mut self, block: &TextBlock) -> Vec<Ruled> {
        let mut out = Vec::new();
        self.add_ruled(block, &mut out);
        out
    }

    /// Notes that a slide draws the lines of `blocks`, an element's.
    pub(super) fn draws_lines(&mut self, blocks: &[Ruled]) {
        self.lines_drawn.extend(blocks.iter().map(|b| b.location));
    }

    fn add_ruled(&mut self, block: &TextBlock, out: &mut Vec<Ruled>) {
        if self.is_ruled(block) && !self.box_of(block).is_slide() {
            let style = match block.part {
                None => self.step_style(block.location, &block.style),
                Some(_) => &block.style,
            };
            let boxed = folio_core::layout::BlockBox::of(
                style,
                self.props,
                block.span,
                Abs::zero(),
                Abs::zero(),
            );
            out.push(Ruled {
                location: block.location,
                boxed: Box::new(boxed),
                name: block.element.name.to_string(),
                id: self.id(block.span, block.location),
            });
        }
        for child in &block.children {
            if let TextFlow::Block(b) = child
                && b.part.is_some()
            {
                self.add_ruled(b, out);
            }
        }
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
        let found = blocks
            .iter()
            .filter(|b| b.location == location)
            .find_map(|block| {
                let stroke = block.boxed.rules.as_ref()?.stroke.clone()?;
                let mut path = folio_component::Path::new();
                for (at, length) in folio_core::layout::ruled_lines(&block.boxed, fragment) {
                    let y = origin.y + at.y - stroke.thickness / 2.0;
                    let x = origin.x + at.x;
                    path.move_to(folio_component::Point::new(x, y));
                    path.line_to(folio_component::Point::new(x + length, y));
                }
                let shape = folio_component::Shape::stroked(path, stroke);
                (!shape.path.0.is_empty()).then_some((block, shape))
            });
        out.extend(found);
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

/// [`shapes`] for the shapes writer.
pub(super) fn items(
    blocks: &[Ruled],
    laid: &Fragment,
    slots: &[(ColorSlot, Rgb)],
) -> Vec<folio_ooxml::shapes::Item> {
    shapes(blocks, laid)
        .into_iter()
        .filter_map(|(block, shape)| {
            mark(
                &shape,
                format!("{} ruled lines", block.name),
                block.id,
                slots,
            )
        })
        .collect()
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
            name: format!("{name} ruled lines"),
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
