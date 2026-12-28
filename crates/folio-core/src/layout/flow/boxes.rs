//! The boxes of blocks: where a block stands in its parent, the body or an
//! area of its slide, and the rounded corners of a grid's cells.

use std::sync::Arc;

use folio_component::{Abs, Location, Ratio, Scalar, Value};
use folio_syntax::Span;

use crate::layout::container::Containers;
use crate::layout::grid::{GridLayout, Place};
use crate::layout::master::{
    AlignContent, BlockBox, BlockWidth, BreakBefore, Extend, GridSnap, Radius, Sides,
};
use crate::pipeline::slides::{PlacedArea, SlideAreas};
use crate::style::{ComputedStyle, Properties};
use crate::text::{TableRole, TextBlock, TextFlow};

/// Whether `block` of a slide with the areas `areas` stands in the one for
/// its text, `body`.
pub(in crate::layout) fn in_text_area(areas: &SlideAreas, block: &TextBlock) -> bool {
    areas.body().is_some() && area_of(areas, block).map(|(at, _)| at) == areas.body()
}

/// Whether `block` is a float for the page's float areas (`float-area:
/// page`, SPEC §7.5).
pub(in crate::layout) fn for_page(block: &TextBlock, props: &Properties) -> bool {
    let id = crate::layout::builtin(props, "float-area");
    block.float
        && matches!(
            block.style.value(props, id),
            Some(Value::Keyword(k)) if k.as_str() == "page"
        )
}

/// The area among `areas` that `block` stands in, with its index (SPEC
/// §11.3, D-1640-1): `None` for a block in the flow around it, for the
/// block of an element's part, and for a note in the slide's margin.
pub(super) fn area_of<'a>(
    areas: &'a SlideAreas,
    block: &TextBlock,
) -> Option<(usize, &'a PlacedArea)> {
    if block.part.is_some() || block.margin {
        return None;
    }
    let index = areas.of(block.location)?;
    Some((index, &areas.areas[index]))
}

/// Whether everything `block` holds leaves it for the areas of its slide, as
/// what a step control holds may: it takes no room where it stands.
pub(super) fn emptied(areas: &SlideAreas, block: &TextBlock) -> bool {
    !block.children.is_empty()
        && block.children.iter().all(|child| match child {
            TextFlow::Block(b) => area_of(areas, b).is_some() || emptied(areas, b),
            TextFlow::Paragraph(_) => false,
        })
}

/// Whether a block of `style` draws no box and keeps nothing together: what
/// it holds would be set the same without it. A `break-cost` does not count,
/// nor does `break-min-lines`, as what a break costs is no reason to place the
/// block's content elsewhere: a container still looks through the block, and a
/// slide's areas still take its blocks one by one (SPEC §7.1).
pub(crate) fn draws_no_box(style: &ComputedStyle, props: &Properties, span: Span) -> bool {
    let boxed = BlockBox::of(style, props, span, Abs::zero(), Abs::zero());
    let sides = |s: &Sides<Abs>| {
        [s.top, s.right, s.bottom, s.left]
            .iter()
            .all(|v| *v == Abs::zero())
    };
    sides(&boxed.padding)
        && [
            &boxed.border.top,
            &boxed.border.right,
            &boxed.border.bottom,
            &boxed.border.left,
        ]
        .iter()
        .all(|s| s.is_none())
        && boxed.background.is_none()
        && !boxed.keep_with_next
        && !boxed.keep_together
        && !boxed.keep_on_spread
        && boxed.breakable
        && boxed.break_before == BreakBefore::Auto
        && boxed.min_height == Abs::zero()
        && boxed.rules.is_none()
        && !boxed.overlay
        && boxed.extend == Extend::None
        && boxed.grid_snap == GridSnap::Auto
}

/// The box of an area of a slide, from the left of the body.
pub(super) fn area_box(span: Span, area: &PlacedArea) -> BlockBox {
    plain_box(span, area.rect.origin.x, area.rect.size.width)
}

/// The box of `child`, a block in a block whose content is `parent`: as
/// wide as that content, or as its `width` sizes it, placed by its `align`
/// (SPEC §7.2, D-1632-1); in `body` where its `align-box` says so
/// (D-1646-1). Each is where the content starts, from the left of the body,
/// and how wide it is. The cells of a grid, margin notes and the blocks in
/// `pictures`, whose `width` sizes what they show, take the whole width.
/// `measure` gives a block's max-content width, with its padding and
/// borders, in a width there is, for `fit-content`.
pub(in crate::layout) fn child_box(
    parent: (Abs, Abs),
    body: (Abs, Abs),
    child: &TextBlock,
    props: &Properties,
    pictures: &[Location],
    measure: impl FnOnce(&TextBlock, Abs) -> Abs,
) -> Arc<BlockBox> {
    let within = in_body(child, props);
    let at = if within { body } else { parent };
    let boxed = match asked_width(child, props, pictures) {
        Some(asked) => {
            BlockBox::fitted_within(at, &child.style, props, child.span, asked, |available| {
                measure(child, available)
            })
        }
        None => BlockBox::within(at, &child.style, props, child.span),
    };
    placed_in(boxed, within, child)
}

/// `boxed`, the box of `block`, with what the page places it again by:
/// whether it stands in the body's box, `within`, and whether its content
/// is that box for the blocks in it (D-1646-1).
pub(super) fn placed_in(boxed: Arc<BlockBox>, within: bool, block: &TextBlock) -> Arc<BlockBox> {
    if !within && !block.float {
        return boxed;
    }
    Arc::new(BlockBox {
        in_body: within,
        frames: block.float,
        ..(*boxed).clone()
    })
}

/// Whether `block` is as wide as the body and aligned in it, not in its
/// parent's content (`align-box: body`, SPEC §7.2, D-1646-1). The cells of
/// a grid stand in their tracks, and margin notes in their column.
pub fn in_body(block: &TextBlock, props: &Properties) -> bool {
    !matches!(block.table, Some(TableRole::Cell(_)))
        && !block.margin
        && matches!(
            block.style.value(props, crate::layout::builtin(props, "align-box")),
            Some(Value::Keyword(k)) if k.as_str() == "body"
        )
}

/// Whether the content box of `block` is the one `align-box: body` stands
/// for in the blocks it holds (D-1646-1): a float's, which stands anywhere
/// on its page, and that of an element that opens a layout container, whose
/// regions are laid out from it. A cell's, a note's and the body's root are
/// the outermost of their flows.
pub(in crate::layout) fn frames(
    block: &TextBlock,
    props: &Properties,
    containers: &Containers,
) -> bool {
    block.float || containers.find(&block.style, props).is_some()
}

/// How `width` sizes the box of `block` ([`child_box`]): `None` for a
/// block as wide as its parent's content.
pub(in crate::layout) fn asked_width(
    block: &TextBlock,
    props: &Properties,
    pictures: &[Location],
) -> Option<BlockWidth> {
    match block.table {
        Some(TableRole::Cell(_)) => None,
        _ if block.margin => None,
        _ => BlockWidth::of(&block.style, props).filter(|_| !pictures.contains(&block.location)),
    }
}

/// The radii of a grid's rounded corners (`border-radius`, SPEC §7.2), in
/// points, fitted to its box as its slices fit them: with a ratio of the
/// shorter side of its box where it stands whole on one page, `height` tall
/// there, and of its width where it is broken across pages, whose slices'
/// heights differ (`None`; D-1630-1).
pub(in crate::layout) fn grid_radii(grid: &BlockBox, height: Option<Abs>) -> [f64; 4] {
    let width = grid.width.max(Abs::zero());
    let (side, height) = match height {
        Some(height) => {
            let height = height.max(Abs::zero());
            (width.min(height), height.to_pt())
        }
        None => (width, f64::INFINITY),
    };
    let r = grid.radius.map(|r| r.resolve(side).to_pt());
    folio_draw::fit_radii(width.to_pt(), height, r)
}

/// Which of its grid's corners the cell at `place` stands in, top left
/// first, clockwise.
pub(super) fn grid_corners(layout: &GridLayout, place: &Place) -> [bool; 4] {
    let (top, left) = (place.row == 0, place.column == 0);
    let bottom = place.row + place.rowspan >= layout.rows;
    let right = place.column + place.colspan >= layout.columns.len();
    [top && left, top && right, bottom && right, bottom && left]
}

/// The radii a cell's box takes at the `corners` of its grid it stands in,
/// from the grid's `fitted` radii ([`grid_radii`]): the grid's, less its
/// border and padding on the wider of the corner's two sides, so that the
/// cell's background stays inside the grid's rounded box; none at its
/// other corners.
pub(in crate::layout) fn grid_cell_radii(
    grid: &BlockBox,
    fitted: &[f64; 4],
    corners: [bool; 4],
) -> [Radius; 4] {
    if grid.radius.iter().all(Radius::is_zero) {
        return [Radius::default(); 4];
    }
    let inset = grid.inset();
    let sides = [
        (inset.left, inset.top),
        (inset.right, inset.top),
        (inset.right, inset.bottom),
        (inset.left, inset.bottom),
    ];
    std::array::from_fn(|i| {
        if corners[i] {
            let (across, down) = sides[i];
            Radius {
                length: (Abs::pt(fitted[i]) - across.max(down)).max(Abs::zero()),
                ratio: Ratio::zero(),
            }
        } else {
            Radius::default()
        }
    })
}

/// A box without spaces, padding, borders or constraints, `width` wide at
/// `x` from the left of the body: the cell of a paragraph that stands in a
/// grid without a block of its own.
pub(super) fn plain_box(span: Span, x: Abs, width: Abs) -> BlockBox {
    BlockBox {
        span,
        x,
        width,
        space_before: Abs::zero(),
        space_after: Abs::zero(),
        padding: Sides::default(),
        border: Sides::default(),
        background: None,
        radius: Default::default(),
        keep_with_next: false,
        keep_together: false,
        keep_on_spread: false,
        break_cost: Scalar::new(0.0),
        break_min_lines: 0,
        breakable: true,
        break_before: BreakBefore::Auto,
        min_height: Abs::zero(),
        align_content: AlignContent::Start,
        rules: None,
        overlay: false,
        squares: None,
        extend: Default::default(),
        grid_snap: Default::default(),
        grid_align: Default::default(),
        backdrop: None,
        fit: None,
        in_body: false,
        frames: false,
    }
}
