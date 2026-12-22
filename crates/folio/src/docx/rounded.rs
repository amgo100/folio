//! Rounded corners in Word (SPEC §7.2, §11.2, #1630). Word's paragraph
//! frames and table borders are square, so a block whose background or
//! border Folio rounds is written another way:
//!
//! - As a text box of its own, rounded, filled and outlined as Folio
//!   draws the block, holding its text, its border and padding the box's
//!   inner margins, anchored at the paragraph after it with the text above
//!   and below it, so that Word grows it as the text grows
//!   ([`Rounding::TextBox`]). A block shown with a render template of a
//!   header and a body has its header in a second text box, its tab,
//!   anchored at the same paragraph in front of the first at its top,
//!   which the first's top margin leaves room for: Word grows no shape in
//!   a group, so the two are not grouped.
//! - Where Word could not keep it in a text box, as shapes behind its
//!   text from Folio's layout, as a backdrop is drawn ([`Rounding::Behind`];
//!   [`super::backdrop`]): a block broken across pages, one holding a
//!   heading, a footnote or a margin note, which Word sets in no text box,
//!   one with a backdrop and one whose border differs by side, which a
//!   shape's one outline cannot draw.
//! - Square, as Word frames paragraphs, where Word anchors no drawing: in
//!   a table's cell, a float or a note, with an export-report entry
//!   ([`Rounding::Square`]).

use folio_component::{Abs, Fragment, FragmentItem, Location, Point, Size, Stroke};
use folio_core::layout::BlockBox;
use folio_core::text::{TextBlock, TextFlow};
use folio_ooxml::content::EMU_PER_PT;
use folio_ooxml::docx::drawing::BoxLook;

use super::Cx;

/// How Word draws a block with rounded corners.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Rounding {
    /// As a rounded text box holding its text, which Word grows.
    TextBox(Box<Boxed>),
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

/// EMU of a length in points.
fn emu(length: Abs) -> i64 {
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
fn outline(boxed: &BlockBox) -> Result<Option<&Stroke>, ()> {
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
fn look_of(boxed: &BlockBox, size: Size, line: Option<&Stroke>) -> BoxLook {
    let inset = boxed.inset();
    BoxLook {
        fill: boxed
            .background
            .as_ref()
            .map(crate::office_shapes::rgba)
            .map(|c| folio_ooxml::shapes::Rgba {
                rgb: c.rgb,
                alpha: c.alpha,
            }),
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

/// Whether a block holds what Word sets in no text box: a heading, a
/// footnote or a margin note.
fn holds_unboxable(block: &TextBlock) -> bool {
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

/// The box layout gives an instance on the pages, the first, with how
/// many pages hold one of its boxes.
pub(super) fn laid(
    pages: &folio_core::layout::Pages,
    location: Location,
) -> Option<(&Fragment, usize)> {
    fn find(fragment: &Fragment, location: Location) -> Option<&Fragment> {
        fragment.items.iter().find_map(|(_, item)| match item {
            FragmentItem::Group(group) if !group.artifact => match group.location() == location {
                true => Some(group),
                false => find(group, location),
            },
            _ => None,
        })
    }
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
    // A table, whose corners [`super::body`] reports, and the space
    // `hidden` and `space` keep.
    if block.part.is_some()
        || block.table.is_some()
        || cx.spaces.contains_key(&(block.location, None))
    {
        return None;
    }
    let boxed = BlockBox::of(&block.style, cx.props, block.span, Abs::zero(), Abs::zero());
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
    // In a float, a cell or a note, where Word anchors no drawing, or in
    // the page furniture after the body, which no float leaves.
    let boxed_in = cx.render.floats.open > 0
        || cx.render.floats.body.is_some()
        || !cx.render.cells.is_empty()
        || cx.note_style
        || block.float
        || super::notes::is_margin_note(block)
        || cx.enclosing.iter().any(|b| {
            super::notes::is_margin_note(b)
                || b.element.namespace.is_none() && b.element.name.as_str() == "footnote"
        });
    if boxed_in {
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
    let look = look_of(&boxed, laid.size, line);
    let tab = match header {
        None => None,
        Some(header) => {
            let Some((at, part, below)) = part_box(laid, block.location) else {
                return behind;
            };
            let head = BlockBox::of(
                &header.style,
                cx.props,
                header.span,
                Abs::zero(),
                Abs::zero(),
            );
            let Ok(head_line) = outline(&head) else {
                return behind;
            };
            Some(Tab {
                look: look_of(&head, part.size, head_line),
                at,
                size: part.size,
                below: emu(below),
            })
        }
    };
    Some(Rounding::TextBox(Box::new(Boxed { look, tab })))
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
/// of a float that [`super::body`] anchors where layout sets it, with its
/// header's in a second, its tab, in front of it. Its own spaces are kept
/// outside the box, as Folio's layout keeps them outside its border, and
/// its paragraphs' inside it, as in a table's cell.
pub(super) fn write<'a>(cx: &mut Cx<'a>, block: &'a TextBlock, boxed: Box<Boxed>) {
    cx.framing.insert(block.location);
    // What it holds stays in its box, as in a float's.
    cx.render.floats.open += 1;
    let around = cx.enter_cell(super::styles::CellEdges::Kept);
    let start = cx.drafts.len();
    cx.block_inner(block);
    let end = cx.drafts.len();
    cx.leave_cell(around);
    cx.render.floats.open -= 1;
    let mid = cx.framed_mid.remove(&block.location).unwrap_or(start);
    let mut look = boxed.look;
    // The block's text starts below its tab, where its body does in
    // Folio's layout, where it has one.
    let tab = boxed.tab.filter(|_| mid > start);
    if let Some(tab) = &tab {
        look.insets[1] = tab.below;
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
    // Placed where Folio's layout sets it, which the export report says
    // (D-1241-1).
    cx.from_pages.push((name.clone(), provenance));
    cx.render.floats.list.push(super::drawing::Float {
        location: block.location,
        provenance,
        name: name.clone(),
        drafts: mid..end,
        kind: super::drawing::FloatKind::Framed,
        space,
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
            look: Some(Box::new(tab.look)),
        });
    }
}

/// What Folio draws of a rounded block's own box in a slice of it,
/// `slice` its fragment: the box's background and borders, rounded, the
/// top only where the block `starts` in the slice and the bottom only
/// where it `ends`, then its template header's where the slice holds the
/// header, each with where it stands in the slice. Word draws these
/// behind the block's text ([`Rounding::Behind`]).
pub(super) fn decorations(
    cx: &Cx<'_>,
    block: &TextBlock,
    slice: &Fragment,
    starts: bool,
    ends: bool,
) -> Vec<(Point, folio_component::Shape)> {
    let boxed = BlockBox::of(&block.style, cx.props, block.span, Abs::zero(), Abs::zero());
    let size = slice.size;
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
        let head = BlockBox::of(
            &header.style,
            cx.props,
            header.span,
            Abs::zero(),
            Abs::zero(),
        );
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
