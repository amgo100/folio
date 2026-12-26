//! Rounded corners in Word (SPEC §7.2, §11.2, #1630). Word's paragraph
//! frames and table borders are square, so a block whose background or
//! border Folio rounds is written another way:
//!
//! - As a text box of its own, rounded, filled and outlined as Folio
//!   draws the block, holding its text, its border and padding the box's
//!   inner margins, anchored at a paragraph of its own where it stands in
//!   the flow and placed from that paragraph, with the text above and below
//!   it, so that Word grows it as the text grows, moves what follows down
//!   and moves the box with what stands before it ([`Rounding::TextBox`],
//!   #1727). A block shown with a render template of a
//!   header and a body has its header in a second text box, its tab,
//!   anchored at the same paragraph in front of the first at its top,
//!   which the first's top margin leaves room for: Word grows no shape in
//!   a group, so the two are not grouped.
//! - Broken across pages, which no text box is, as a one-cell table whose
//!   background and side borders Word draws itself, in the row of its
//!   text, so that they follow Word's own page breaks and later edits, with
//!   its rounded top and bottom a shape each behind low rows above and
//!   below that one ([`Rounding::Flowing`], #1755).
//! - Where Word could not keep it in a text box otherwise, as shapes behind
//!   its text from Folio's layout, as a backdrop is drawn
//!   ([`Rounding::Behind`]; [`super::backdrop`]): a block holding a
//!   heading, a footnote or a margin note, which Word sets in no text box,
//!   one with a backdrop, which the shading of a cell would cover, and one
//!   whose border differs by side, which a shape's one outline cannot draw.
//! - Square, as Word frames paragraphs, where Word anchors no drawing: in
//!   a table's cell, a float or a note, with an export-report entry
//!   ([`Rounding::Square`]).

use folio_component::{Abs, Fragment, FragmentItem, Location, Point, Size, Stroke};
use folio_core::layout::BlockBox;
use folio_core::text::{TextBlock, TextFlow};
use folio_ooxml::content::EMU_PER_PT;
use folio_ooxml::docx::drawing::BoxLook;

use super::Cx;
use super::styles::twips;

/// How Word draws a block with rounded corners.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Rounding {
    /// As a rounded text box holding its text, which Word grows.
    TextBox(Box<Boxed>),
    /// As a table Word breaks across pages, which draws its background.
    Flowing(Box<Flowing>),
    /// As shapes behind its text, from Folio's layout.
    Behind,
    /// Square, where Word anchors no drawing.
    Square,
}

/// The text boxes of a block written as one.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Boxed {
    /// The block's box.
    pub(super) look: BoxLook,
    /// The width it lacks for its one line of text, in twentieths of a
    /// point, and the sides its text leaves open ([`keep_line`]).
    lacking: (u32, (bool, bool)),
    /// Its template's header, as a box of its own over the block's top.
    pub(super) tab: Option<Tab>,
}

/// A header's text box, in front of its block's.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Tab {
    pub(super) look: BoxLook,
    /// Where it stands in the block's box.
    pub(super) at: Point,
    /// Its size, as Folio's layout sets it.
    pub(super) size: Size,
    /// Where the block's body starts in its box, in EMU: its box's text
    /// starts there, below the tab.
    pub(super) below: i64,
}

/// A block Word breaks across pages itself, in a one-cell table (#1755).
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Flowing {
    /// How far from the start of its column the block's box stands.
    pub(super) indent: Abs,
    /// How wide its box is.
    pub(super) width: Abs,
    /// Its rounded top and bottom, where it has a border, padding or a
    /// corner there.
    pub(super) top: Option<Cap>,
    pub(super) bottom: Option<Cap>,
    /// Its template's header, a row Word draws and grows too.
    pub(super) header: Option<Head>,
}

/// The header of a [`Flowing`] block: a cell of its own background and side
/// borders, with the block's at its sides, between the top [`Cap`], which
/// has the header's top corners, and the one below it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Head {
    /// Where its box stands from the side of the block's, and how wide it is.
    pub(super) left: Abs,
    pub(super) width: Abs,
    /// The room between its text and the caps above and below it.
    pub(super) margins: (Abs, Abs),
    /// Its bottom and the space between it and the body.
    pub(super) lower: Option<Cap>,
    /// How far below the block's top the body starts.
    pub(super) below: Abs,
}

/// An end of a [`Flowing`] block, or of its header: what Word's cells cannot
/// draw, as shapes behind a low row.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Cap {
    /// The height of its low row.
    pub(super) row: Abs,
    /// How far above the paragraph it is anchored in it starts.
    above: Abs,
    size: Size,
    /// What it draws, back to front, each from its top-left corner.
    shapes: Vec<(Point, folio_component::Shape)>,
}

/// How much deeper than its padding a corner may be for the rows above and
/// below the text to grow to it: a corner in the row of the text would be
/// square, as the row's shading is. A header's text is in the middle of its
/// row, so its row grows by as much at both ends.
const DEEPER: Abs = Abs::pt(12.0);

/// The lowest row Word sets, as tall as a paragraph's lowest line.
const LOWEST: Abs = Abs::pt(1.0);

/// How far a cap reaches behind the row of the text, whose shading covers
/// it, so that no seam shows between them.
const LAP: Abs = Abs::pt(1.0);

/// The thickest border Word draws.
const THICKEST: Abs = Abs::pt(12.0);

/// EMU of a length in points.
pub(super) fn emu(length: Abs) -> i64 {
    (length.to_pt() * EMU_PER_PT as f64).round() as i64
}

/// Whether a block's box rounds a corner it draws: it has a radius and a
/// background or a border.
pub(super) fn rounds(boxed: &BlockBox) -> bool {
    let sides = [
        &boxed.border.top,
        &boxed.border.left,
        &boxed.border.bottom,
        &boxed.border.right,
    ];
    !boxed.radius.iter().all(|r| r.is_zero())
        && (boxed.background.is_some() || sides.iter().any(|s| s.is_some()))
}

/// The one stroke of all four sides of a box, `Ok(None)` for none, or
/// `Err` where its sides differ.
pub(super) fn outline(boxed: &BlockBox) -> Result<Option<&Stroke>, ()> {
    let sides = [
        boxed.border.top.as_ref(),
        boxed.border.left.as_ref(),
        boxed.border.bottom.as_ref(),
        boxed.border.right.as_ref(),
    ];
    match sides.iter().all(|s| *s == sides[0]) {
        true => Ok(sides[0]),
        false => Err(()),
    }
}

/// A box's text-box look at its laid-out `size`, its text inset by its
/// border and padding.
pub(super) fn look_of(boxed: &BlockBox, size: Size, line: Option<&Stroke>) -> BoxLook {
    let inset = boxed.inset();
    BoxLook {
        fill: boxed.background.as_ref().map(crate::office_shapes::rgba),
        line: line.map(crate::office_shapes::stroke_line),
        radii: boxed
            .radii(size, true, true)
            .map(|r| (r * EMU_PER_PT as f64).round() as i64),
        insets: [
            emu(inset.left),
            emu(inset.top),
            emu(inset.right),
            emu(inset.bottom),
        ],
    }
}

/// Gives the text of a box as wide as its content (`width`) the room Word
/// needs to keep its one line, from its padding on the sides its text is
/// not flush with (#1727, [`super::tables::line_room`]). Returns what the
/// box still lacks, and those sides.
fn keep_line(
    cx: &Cx<'_>,
    look: &mut BoxLook,
    block: &TextBlock,
    laid: &Fragment,
) -> (u32, (bool, bool)) {
    const TWIP: i64 = EMU_PER_PT / 20;
    let open =
        super::tables::room_sides(super::styles::paragraph_format(cx.props, &block.style).align);
    if matches!(
        block.style.value(cx.props, cx.props.builtin("width")),
        None | Some(folio_component::Value::Auto)
    ) {
        return (0, open);
    }
    let Some(room) = super::tables::line_room(laid) else {
        return (0, open);
    };
    let spare = emu(laid.size.width - room.text) - look.insets[0] - look.insets[2];
    let lacking = i64::from(room.wanted) - spare.max(0) / TWIP;
    let Some(lacking) = u32::try_from(lacking).ok().filter(|l| *l > 0) else {
        return (0, open);
    };
    let twips = |emu: i64| u32::try_from(emu / TWIP).unwrap_or(0);
    let (mut start, mut end) = (twips(look.insets[0]), twips(look.insets[2]));
    let whole = (start, end);
    let lacking = super::tables::take_padding(lacking, open, &mut start, &mut end);
    look.insets[0] -= i64::from(whole.0 - start) * TWIP;
    look.insets[2] -= i64::from(whole.1 - end) * TWIP;
    (lacking, open)
}

/// A length of twentieths of a point.
fn twentieths(length: u32) -> Abs {
    Abs::pt(f64::from(length) / 20.0)
}

/// Whether a block holds what Word sets in no text box: a heading, a
/// footnote or a margin note.
pub(super) fn holds_unboxable(block: &TextBlock) -> bool {
    block.children.iter().any(|child| match child {
        TextFlow::Block(child) => {
            let name = child.element.name.as_str();
            (child.element.namespace.is_none()
                && child.part.is_none()
                && matches!(name, "heading" | "footnote"))
                || super::notes::is_margin_note(child)
                || holds_unboxable(child)
        }
        TextFlow::Paragraph(_) => false,
    })
}

/// The first box of an instance inside a fragment.
fn find(fragment: &Fragment, location: Location) -> Option<&Fragment> {
    fragment.items.iter().find_map(|(_, item)| match item {
        FragmentItem::Group(group) if !group.artifact => match group.location() == location {
            true => Some(group),
            false => find(group, location),
        },
        _ => None,
    })
}

/// The box layout gives an instance on the pages, the first, with how
/// many pages hold one of its boxes.
pub(super) fn laid(
    pages: &folio_core::layout::Pages,
    location: Location,
) -> Option<(&Fragment, usize)> {
    let first = pages
        .pages
        .iter()
        .find_map(|page| find(&page.fragment, location))?;
    Some((first, super::drawing::pages_holding(pages, location)))
}

/// The first box inside an element's box that is its own: a part its
/// template made, such as its header, which carries its location; with
/// where it stands in the element's box and where the next box, the
/// body's, starts.
pub(super) fn part_box(element: &Fragment, location: Location) -> Option<(Point, &Fragment, Abs)> {
    let mut items = element.items.iter().filter_map(|(at, item)| match item {
        FragmentItem::Group(group) if !group.artifact => Some((*at, group)),
        _ => None,
    });
    let (at, header) = items.by_ref().find(|(_, g)| g.location() == location)?;
    let below = items
        .next()
        .map_or(at.y + header.size.height, |(next, _)| next.y);
    Some((at, header, below))
}

/// How Word draws `block`'s rounded corners, or `None` where it has none
/// to draw, or where a picture of the element shows them.
pub(super) fn rounding(cx: &Cx<'_>, block: &TextBlock) -> Option<Rounding> {
    match on_one_page(cx, block) {
        Some(Rounding::Behind) => Some(match flowing(cx, block) {
            Some(flowing) => Rounding::Flowing(Box::new(flowing)),
            None => Rounding::Behind,
        }),
        rounding => rounding,
    }
}

/// How Word breaks `block`, a rounded block no text box holds, across pages
/// itself: where Folio breaks it too, and Word's cells can draw its sides.
fn flowing(cx: &Cx<'_>, block: &TextBlock) -> Option<Flowing> {
    // A backdrop and a grid are drawn behind the text, below the shading; a
    // block that opens columns is a section, which no table holds.
    if block.backdrop.is_some() || super::sections::opens(cx, block).is_some() {
        return None;
    }
    let boxed = BlockBox::for_office(&block.style, cx.props, block.span);
    // Its own ruled lines are not written in a table's cell.
    if boxed.rules.is_some() && !boxed.overlay {
        return None;
    }
    let header = super::templates::template_header(block).filter(|h| !h.children.is_empty());
    // A header that Word sets in no table is among its paragraphs.
    let tabled = matches!(
        cx.mapping(&block.location),
        Some(folio_component::Mapping::Template(
            folio_component::ExportClass::HeaderBody
        ))
    );
    if header.is_some() && !tabled {
        return None;
    }
    // A cell's shading and borders are opaque.
    if !cell_draws(&boxed) {
        return None;
    }
    let settled = folio_core::pipeline::settle(cx.db, cx.build).clone();
    let pass = cx.build.pass_of(cx.db, settled);
    let pages = folio_core::layout::pages(cx.db, pass).as_ref()?;
    let (laid, count) = laid(pages, block.location)?;
    if count < 2 {
        return None;
    }
    // One as tall as its `min-height`, which is more than its text: Word
    // would draw it around the text alone.
    let slices = super::backdrop::slices(pages, &[block.location]).remove(&block.location)?;
    let inset = boxed.inset();
    if !boxed.overlay && boxed.min_height > Abs::zero() {
        let tall = (slices.iter()).fold(Abs::zero(), |sum, (.., slice)| sum + slice.size.height);
        if tall <= boxed.min_height + inset.top + inset.bottom + Abs::pt(0.5) {
            return None;
        }
    }
    let width = laid.size.width;
    // In a column Word measures from its side.
    let column = cx.in_column();
    // One table is as wide on every page and stands at one place in the
    // text; pages of other masters may set the block otherwise.
    let from =
        |(page, at, _): &(usize, Point, &Fragment)| at.x - pages.pages[*page].master.body.origin.x;
    let near = |a: Abs, b: Abs| (a - b).to_pt().abs() < 0.05;
    let first = from(slices.first()?);
    if !slices.iter().all(|slice| {
        near(slice.2.size.width, width) && (column.is_some() || near(from(slice), first))
    }) {
        return None;
    }
    let wanted = std::iter::once(block.location)
        .chain(column.iter().filter_map(|c| Some(c.set.as_ref()?.0)))
        .collect();
    let places = super::drawing::places(pages, &wanted);
    let x = places.get(&block.location)?.at.x;
    let indent = match &column {
        Some(column) => column.offset(x, &places)?,
        None => x,
    };
    if indent < Abs::pt(-0.05) {
        return None;
    }
    // As it is broken: a ratio is of its width, on every page alike. Word
    // breaks it where it will, so no slice's height narrows a corner.
    let tall = Size::new(width, width.max(Abs::pt(1000.0)));
    let radii = |starts| boxed.radii(tall, starts, !starts);
    // The slice of `boxed` that a cap this tall shows, from its top.
    let slice = |boxed: &BlockBox, size: Size, radii, (starts, ends): (bool, bool), at: Point| {
        folio_core::layout::rounded_shapes(boxed, size, radii, starts, ends)
            .into_iter()
            .map(move |shape| (at, shape))
    };
    let deep = radii(true)[0].max(radii(true)[1]);
    let (top, header) = match header {
        Some(header) => {
            let (at, part, below) = part_box(laid, block.location)?;
            let head = BlockBox::for_office(&header.style, cx.props, header.span);
            if !cell_draws(&head) {
                return None;
            }
            let thick = |side: &Option<Stroke>| side.as_ref().map_or(Abs::zero(), |s| s.thickness);
            // Its side border and the block's would be one cell edge's.
            let right = width - at.x - part.size.width;
            let flush = |side: &Option<Stroke>, own: &Option<Stroke>, room: Abs| {
                side.is_some() && own.is_some() && room - thick(side) < Abs::pt(0.25)
            };
            if flush(&boxed.border.left, &head.border.left, at.x)
                || flush(&boxed.border.right, &head.border.right, right)
            {
                return None;
            }
            let inset = head.inset();
            // One as wide as its line of text gets the room Word needs for
            // it, from what is beside it in the block.
            let (at, wide) = match header.style.value(cx.props, cx.props.builtin("width")) {
                None | Some(folio_component::Value::Auto) => (at, part.size.width),
                _ => {
                    let align = super::styles::paragraph_format(cx.props, &header.style).align;
                    let lacking = super::tables::line_room(part).map_or(0, |line| {
                        let slack = part.size.width - inset.left - inset.right - line.text;
                        line.wanted.saturating_sub(twips(slack.max(Abs::zero())))
                    });
                    let beside = |room: Abs, side| twips((room - thick(side)).max(Abs::zero()));
                    let (start, end) = super::tables::take_beside(
                        lacking,
                        super::tables::room_sides(align),
                        beside(at.x, &boxed.border.left),
                        beside(right, &boxed.border.right),
                    );
                    let points = super::styles::points;
                    (
                        Point::new(at.x - points(start), at.y),
                        part.size.width + points(start + end),
                    )
                }
            };
            // How much of the header its top and its bottom cap hold: its
            // border and corners there, and the block's corners.
            let round = head.radii(part.size, true, true);
            let upper = thick(&head.border.top)
                .max(Abs::pt(round[0].max(round[1])))
                .max(Abs::pt(deep) - at.y)
                .max(LOWEST - at.y);
            let lower = thick(&head.border.bottom).max(Abs::pt(round[2].max(round[3])));
            let margins = (inset.top - upper, inset.bottom - lower);
            // What the corners take beyond the padding at one end is added
            // at both, so that the text stays in the middle.
            let over = (-margins.0).max(-margins.1).max(Abs::zero());
            if over > DEEPER {
                return None;
            }
            let margins = (margins.0 + over, margins.1 + over);
            let corners = |top: bool| {
                let mut radii = round;
                match top {
                    true => (radii[2], radii[3]) = (0.0, 0.0),
                    false => (radii[0], radii[1]) = (0.0, 0.0),
                }
                radii
            };
            let row = at.y + upper;
            let size = Size::new(width, row + LAP);
            let head_size = Size::new(wide, upper + LAP);
            let starts = (true, false);
            let top = Cap {
                row,
                above: Abs::zero(),
                size,
                shapes: slice(&boxed, size, radii(true), starts, Point::zero())
                    .chain(slice(&head, head_size, corners(true), starts, at))
                    .collect(),
            };
            let space = (below - at.y - part.size.height).max(Abs::zero());
            let row = lower + space;
            let lower = (row > Abs::pt(0.25)).then(|| {
                let row = row.max(LOWEST);
                let size = Size::new(width, LAP + row + LAP);
                let head_size = Size::new(wide, LAP + lower);
                let square = boxed.radii(tall, false, false);
                Cap {
                    row,
                    above: LAP,
                    size,
                    shapes: slice(&boxed, size, square, (false, false), Point::zero())
                        .chain(slice(
                            &head,
                            head_size,
                            corners(false),
                            (false, true),
                            Point::new(at.x, Abs::zero()),
                        ))
                        .collect(),
                }
            });
            let head = Head {
                left: at.x,
                width: wide,
                margins,
                lower,
                below: below.max(at.y + part.size.height),
            };
            (Some(top), Some(head))
        }
        None if inset.top <= Abs::zero() && deep <= 0.0 => (None, None),
        None => {
            let row = low_row(inset.top, deep)?;
            let size = Size::new(width, row + LAP);
            let shapes = slice(&boxed, size, radii(true), (true, false), Point::zero()).collect();
            let top = Cap {
                row,
                above: Abs::zero(),
                size,
                shapes,
            };
            (Some(top), None)
        }
    };
    let deep = radii(false)[2].max(radii(false)[3]);
    let bottom = match inset.bottom <= Abs::zero() && deep <= 0.0 {
        true => None,
        false => {
            // Anchored in a lowest row between the text and its own, so that
            // it stays with the text where its own does not fit on the page;
            // that row is part of the padding.
            let row = low_row(inset.bottom - LOWEST, deep)?;
            let size = Size::new(width, LAP + LOWEST + row);
            Some(Cap {
                row,
                above: LAP,
                size,
                shapes: slice(&boxed, size, radii(false), (false, true), Point::zero()).collect(),
            })
        }
    };
    Some(Flowing {
        indent: indent.max(Abs::zero()),
        width,
        top,
        bottom,
        header,
    })
}

/// Whether a cell can draw a box's background and sides, which are opaque
/// there and at most as thick as Word's borders.
fn cell_draws(boxed: &BlockBox) -> bool {
    let opaque = |paint: &folio_component::Paint| crate::office_shapes::rgba(paint).alpha == 255;
    let border = &boxed.border;
    boxed.background.as_ref().is_none_or(opaque)
        && [&border.top, &border.left, &border.bottom, &border.right]
            .into_iter()
            .flatten()
            .all(|s| s.thickness <= THICKEST && opaque(&s.paint))
}

/// The height of the low row that holds `room`, a border and padding, or a
/// corner `deep` where that is more; none where the corner is too deep.
fn low_row(room: Abs, deep: f64) -> Option<Abs> {
    (Abs::pt(deep) - room <= DEEPER).then(|| room.max(Abs::pt(deep)).max(LOWEST))
}

/// A cap's shapes anchored in a low paragraph, whose text stands `inset` EMU from
/// the start of the block's box; `None` where their picture, which
/// applications that do not read Word's groups show, cannot be made.
pub(super) fn cap(
    cx: &mut Cx<'_>,
    block: &TextBlock,
    cap: &Cap,
    inset: i64,
) -> Option<folio_ooxml::docx::drawing::Anchored> {
    use folio_ooxml::docx::drawing::{
        Anchored, Distance, Floated, InlineDrawing, Position, Relative, Wrap,
    };
    let id = cx.id(block.span, block.location);
    let name = block.element.name.to_string();
    let mut fragment = Fragment::new(cap.size);
    let mut items = Vec::new();
    for (offset, shape) in &cap.shapes {
        fragment.push(
            *offset,
            FragmentItem::shape(shape.clone(), folio_core::span_map::source_ref(block.span)),
        );
        let at = |p: Point| (emu(p.x + offset.x), emu(p.y + offset.y));
        items.extend(
            crate::office_shapes::mark_shape(shape, format!("{name} border"), id, &at)
                .map(folio_ooxml::shapes::Item::Shape),
        );
    }
    let (width, height) = (emu(cap.size.width), emu(cap.size.height));
    let image = cx.render.svg_of(&fragment, Some(""))?;
    let drawing = folio_ooxml::shapes::Drawing {
        width,
        height,
        name: format!("{name} edge"),
        alt: String::new(),
        items,
        provenance: id,
    };
    let fallback = folio_ooxml::content::Picture {
        image,
        width,
        height,
        alt: String::new(),
        provenance: id,
        clip: None,
    };
    Some(Anchored {
        content: Floated::Drawing(Box::new(InlineDrawing {
            drawing,
            fallback,
            position: None,
        })),
        width,
        height,
        horizontal: Position::Offset(Relative::Column, -inset),
        vertical: Position::Offset(Relative::Paragraph, -emu(cap.above)),
        wrap: Wrap::Behind,
        distance: Distance::default(),
        name: format!("{name} edge"),
        alt: String::new(),
        overlap: true,
        look: None,
        provenance: id,
    })
}

/// Whether `block` stands in a float, a cell or a note, where Word anchors
/// no drawing, or in the page furniture after the body, which no float
/// leaves.
pub(super) fn boxed_in(cx: &Cx<'_>, block: &TextBlock) -> bool {
    cx.render.floats.open > 0
        || cx.render.floats.body.is_some()
        || !cx.render.cells.is_empty()
        || cx.note_style
        || block.float
        || super::notes::is_margin_note(block)
        || cx.enclosing.iter().any(|b| {
            super::notes::is_margin_note(b)
                || b.element.namespace.is_none() && b.element.name.as_str() == "footnote"
        })
}

/// How Word draws the rounded corners of a block on one page, and
/// [`Rounding::Behind`] of one broken across pages.
fn on_one_page(cx: &Cx<'_>, block: &TextBlock) -> Option<Rounding> {
    // A table, whose corners [`super::body`] reports, and the space
    // `hidden` and `space` keep.
    if block.part.is_some()
        || block.table.is_some()
        || cx.spaces.contains_key(&(block.location, None))
    {
        return None;
    }
    let boxed = BlockBox::for_office(&block.style, cx.props, block.span);
    if !rounds(&boxed) {
        return None;
    }
    let header = match cx.mapping(&block.location) {
        None
        | Some(folio_component::Mapping::Text)
        | Some(folio_component::Mapping::Template(folio_component::ExportClass::Block)) => None,
        Some(folio_component::Mapping::Template(folio_component::ExportClass::HeaderBody)) => {
            super::templates::template_header(block).filter(|h| !h.children.is_empty())
        }
        // A picture, a table or a component's own output.
        Some(_) => return None,
    };
    if cx.exports.is_some_and(|e| e.get(&block.location).is_some()) {
        return None;
    }
    if boxed_in(cx, block) {
        return Some(Rounding::Square);
    }
    let behind = Some(Rounding::Behind);
    if block.backdrop.is_some()
        || holds_unboxable(block)
        || cx.run_ins.holds_unboxable(cx.collected)
    {
        return behind;
    }
    let Ok(line) = outline(&boxed) else {
        return behind;
    };
    // The last layout pass of the page-number fixpoint, which lays the
    // build out for measurement (SPEC §2.3).
    let settled = folio_core::pipeline::settle(cx.db, cx.build).clone();
    let pass = cx.build.pass_of(cx.db, settled);
    let Some(pages) = folio_core::layout::pages(cx.db, pass).as_ref() else {
        return behind;
    };
    let Some((laid, count)) = laid(pages, block.location) else {
        return behind;
    };
    if count > 1 {
        return behind;
    }
    let mut look = look_of(&boxed, laid.size, line);
    let lacking = match header {
        None => keep_line(cx, &mut look, block, laid),
        Some(_) => (0, (false, false)),
    };
    let tab = match header {
        None => None,
        Some(header) => {
            let Some((at, part, below)) = part_box(laid, block.location) else {
                return behind;
            };
            let head = BlockBox::for_office(&header.style, cx.props, header.span);
            let Ok(head_line) = outline(&head) else {
                return behind;
            };
            let mut look = look_of(&head, part.size, head_line);
            let (lacking, open) = keep_line(cx, &mut look, header, part);
            // The rest from the box beside it.
            let twips = |length: Abs| (length.to_pt() * 20.0).max(0.0) as u32;
            let beside = laid.size.width - at.x - part.size.width;
            let (before, after) =
                super::tables::take_beside(lacking, open, twips(at.x), twips(beside));
            Some(Tab {
                look,
                at: Point::new(at.x - twentieths(before), at.y),
                size: Size::new(
                    part.size.width + twentieths(before + after),
                    part.size.height,
                ),
                below: emu(below),
            })
        }
    };
    Some(Rounding::TextBox(Box::new(Boxed { look, lacking, tab })))
}

/// Notes in the export report that Word draws a block's rounded corners
/// square, once an element.
pub(super) fn square(cx: &mut Cx<'_>, block: &TextBlock) {
    if cx.templates.rounded.insert(block.element.clone()) {
        let at = cx.id(block.span, block.location);
        cx.omitted.push(folio_ooxml::docx::Omitted {
            property: "border-radius".into(),
            element: block.element.to_string(),
            at: Some(at),
        });
    }
}

/// Writes a block in a rounded text box of its own ([`Rounding::TextBox`]):
/// its drafts, without the frame its paragraphs would take, as the text
/// of a float that [`super::body`] anchors where it stands, with its
/// header's in a second, its tab, in front of it. Its own spaces are kept
/// outside the box, as Folio's layout keeps them outside its border, and
/// its paragraphs' inside it, as in a table's cell.
pub(super) fn write<'a>(cx: &mut Cx<'a>, block: &'a TextBlock, boxed: Box<Boxed>) {
    cx.framing.insert(block.location);
    let column = cx.in_column();
    // What it holds stays in its box, as in a float's.
    cx.render.floats.open += 1;
    let around = cx.enter_cell(super::styles::CellEdges::Kept);
    // Its insets are the block's padding.
    let place = std::mem::take(&mut cx.place);
    let start = cx.drafts.len();
    cx.block_inner(block);
    let end = cx.drafts.len();
    cx.place = place;
    cx.leave_cell(around);
    cx.render.floats.open -= 1;
    let mid = cx.framed_mid.remove(&block.location).unwrap_or(start);
    let mut look = boxed.look;
    // The block's text starts below its tab, where its body does in
    // Folio's layout, where it has one.
    let tab = boxed.tab.filter(|_| mid > start);
    if let Some(tab) = &tab {
        look.insets[1] = tab.below;
        // Which holds the space before its first paragraph.
        cx.drop_edges(mid, true, false);
        // The room its `align-content` keeps above its body is in that.
        if cx.aligned_box(block).is_some() {
            cx.drop_edges(mid, true, true);
            let at = cx.id(block.span, block.location);
            let reason = folio_ooxml::report::DirectReason::FixedPlace;
            cx.report_direct("align-content", block, reason, at);
        }
    }
    let props = cx.props;
    let space = |name: &str| match block.style.value(props, props.builtin(name)) {
        Some(folio_component::Value::Length(length)) => (*length).max(Abs::zero()),
        _ => Abs::zero(),
    };
    let space = (space("space-before"), space("space-after"));
    let provenance = cx.id(block.span, block.location);
    let name = block.element.to_string();
    cx.render.floats.list.push(super::drawing::Float {
        location: block.location,
        provenance,
        name: name.clone(),
        drafts: mid..end,
        kind: super::drawing::FloatKind::Framed {
            lacking: twentieths(boxed.lacking.0),
            open: boxed.lacking.1,
            column,
        },
        space,
        framed: true,
        look: Some(Box::new(look)),
    });
    if let Some(tab) = tab {
        cx.render.floats.list.push(super::drawing::Float {
            location: block.location,
            provenance,
            name: format!("{name} header"),
            drafts: start..mid,
            kind: super::drawing::FloatKind::Tab {
                at: tab.at,
                size: tab.size,
            },
            space: (Abs::zero(), Abs::zero()),
            framed: true,
            look: Some(Box::new(tab.look)),
        });
    }
}

/// What Folio draws of a rounded block's own box in a slice of it,
/// `slice` its fragment and `size` the box to draw, taller where Word keeps
/// a broken answer space as one: the box's background and borders, rounded, the
/// top only where the block `starts` in the slice and the bottom only
/// where it `ends`, then its template header's where the slice holds the
/// header, each with where it stands in the slice. Word draws these
/// behind the block's text ([`Rounding::Behind`]).
pub(super) fn decorations(
    cx: &Cx<'_>,
    block: &TextBlock,
    slice: &Fragment,
    size: Size,
    starts: bool,
    ends: bool,
) -> Vec<(Point, folio_component::Shape)> {
    let boxed = BlockBox::for_office(&block.style, cx.props, block.span);
    let radii = boxed.radii(size, starts, ends);
    let mut out: Vec<(Point, folio_component::Shape)> =
        folio_core::layout::rounded_shapes(&boxed, size, radii, starts, ends)
            .into_iter()
            .map(|shape| (Point::zero(), shape))
            .collect();
    if starts
        && let Some(header) = super::templates::template_header(block)
        && let Some((at, part, _)) = part_box(slice, block.location)
    {
        let head = BlockBox::for_office(&header.style, cx.props, header.span);
        if rounds(&head) {
            let radii = head.radii(part.size, true, true);
            out.extend(
                folio_core::layout::rounded_shapes(&head, part.size, radii, true, true)
                    .into_iter()
                    .map(|shape| (at, shape)),
            );
        }
    }
    out
}
