//! Block decorations in Word (SPEC §5.3, §11.2): an element's backdrop as
//! a group of shapes behind its text, which stays paragraphs or the
//! one-cell table of a header and a body.
//!
//! Each slice of the element's box that Folio's layout sets on a page is a
//! group of its own, sized as layout sets the slice and holding what the
//! backdrop draws in it (`backdrop-break: clone`, §5.3), or with `slice`
//! a picture of its part of the backdrop, cut at the breaks, anchored behind
//! the text (`behindDoc`, no wrap) at the slice's first paragraph: the
//! element's first, or the first of its paragraphs that starts on the
//! slice's page; around a one-cell table, in its cell.
//!
//! Where it stands down the page is the one choice that #1142's probes in
//! Word decide ([`ANCHORING`]): from its paragraph, so that it moves with
//! its text where Word sets the paragraph elsewhere (the first slice up by
//! the element's top border and padding, a later one from the top of the
//! first paragraph that starts on its page); or every slice on its page as
//! layout sets it, which holds only where Word paginates as Folio does. Either way Word neither
//! grows nor shrinks a group, so a block that Word sets taller or shorter
//! than Folio's layout does keeps a backdrop of Folio's size.

use std::collections::HashMap;
use std::ops::Range;

use folio_component::{Abs, Fragment, FragmentItem, Location, Point, Size};
use folio_core::text::TextBlock;
use folio_ooxml::content::{EMU_PER_PT, Picture};
use folio_ooxml::docx::Inline;
use folio_ooxml::docx::drawing::{
    Anchored, Distance, Floated, InlineDrawing, Position, Relative, Wrap,
};

use super::Cx;
use super::body::{Draft, Item};

/// How a slice's group is placed down the page.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum Anchoring {
    /// Each slice from the top of the paragraph it is anchored at, the
    /// first less the element's top border and padding.
    Paragraph,
    /// Every slice on its page, where layout sets it.
    #[allow(
        dead_code,
        reason = "the other choice of the switch, for #1142's probes"
    )]
    Page,
}

/// The choice #1142's Word probe confirms or turns: whether Word keeps a
/// group placed from its paragraph on that paragraph when it paginates
/// otherwise than Folio. Until it reports, the SPEC's choice.
const ANCHORING: Anchoring = Anchoring::Paragraph;

/// An element with a backdrop the walk wrote, with the drafts it made.
#[derive(Debug)]
pub(super) struct Decorated<'a> {
    pub(super) block: &'a TextBlock,
    pub(super) drafts: Range<usize>,
}

/// Notes an element written from `start` on with a backdrop, where Word
/// can anchor one: in the body's flow, not in a float's or a note's text
/// box, nor a table's cell, where Word anchors no drawing of its own, and
/// not where the element is written as a picture, which shows its
/// backdrop, or as a component's own output. A backdrop left out where
/// Word cannot anchor it is warned of, once per build.
pub(super) fn note<'a>(cx: &mut Cx<'a>, block: &'a TextBlock, start: usize) {
    if block.part.is_some() || block.backdrop.is_none() {
        return;
    }
    let end = cx.drafts.len();
    // Written as a picture of its box, or by its component.
    let pictured = cx.drafts[start..end].iter().any(|d| {
        d.items
            .iter()
            .any(|i| matches!(i, Item::Laid { location, .. } if *location == block.location))
    });
    if pictured || cx.exports.is_some_and(|e| e.get(&block.location).is_some()) {
        return;
    }
    let boxed = block.float
        || cx.render.floats.open > 0
        || !cx.render.cells.is_empty()
        || cx.note_style
        || cx.enclosing.iter().any(|b| {
            super::notes::is_margin_note(b)
                || b.element.namespace.is_none() && b.element.name.as_str() == "footnote"
        });
    if boxed {
        cx.warn_once(
            "backdrop-boxed",
            block.span,
            "Word anchors no drawing in a float, a note or a table's cell, so this element's \
             backdrop is left out of the Word file",
        );
        return;
    }
    if end > start {
        cx.backdrops.push(Decorated {
            block,
            drafts: start..end,
        });
    }
}

/// The slices of each wanted element's box, in order: each its page,
/// where its top-left corner stands on the page, and its size. Each
/// outermost fragment of a box is a slice: one a page, or one a region
/// where a layout container sets it in several, such as columns.
fn slices(
    pages: &folio_core::layout::Pages,
    wanted: &[Location],
) -> HashMap<Location, Vec<(usize, Point, Size)>> {
    fn walk(
        fragment: &Fragment,
        at: Point,
        page: usize,
        wanted: &[Location],
        out: &mut HashMap<Location, Vec<(usize, Point, Size)>>,
    ) {
        if fragment.artifact {
            return;
        }
        let location = fragment.location();
        if wanted.contains(&location) {
            out.entry(location)
                .or_default()
                .push((page, at, fragment.size));
            return;
        }
        for (offset, item) in &fragment.items {
            if let FragmentItem::Group(group) = item {
                walk(group, at + *offset, page, wanted, out);
            }
        }
    }
    let mut out = HashMap::new();
    for (index, page) in pages.pages.iter().enumerate() {
        walk(&page.fragment, Point::zero(), index, wanted, &mut out);
    }
    out
}

/// EMU of a length in points.
fn emu(length: Abs) -> i64 {
    (length.to_pt() * EMU_PER_PT as f64).round() as i64
}

/// Anchors each noted element's backdrop at its drafts, as the module
/// docs say; `paragraphs` is the paragraph of the text stage each draft
/// of the body was made from.
pub(super) fn anchor(
    cx: &mut Cx<'_>,
    drafts: &mut [Draft],
    pages: &folio_core::layout::Pages,
    paragraphs: &HashMap<usize, usize>,
) {
    let decorated = std::mem::take(&mut cx.backdrops);
    let wanted: Vec<Location> = decorated.iter().map(|d| d.block.location).collect();
    let all = slices(pages, &wanted);
    for Decorated {
        block,
        drafts: range,
    } in decorated
    {
        let Some(drawn) = block.backdrop.clone() else {
            continue;
        };
        let Some(laid) = all.get(&block.location) else {
            continue;
        };
        // An element shown with a header and a body is a one-cell table:
        // its first draft marks the table, the next its cell's first
        // paragraph.
        let in_cell = super::templates::template_header(block).is_some()
            && drafts
                .get(range.start)
                .is_some_and(|d| matches!(d.items.as_slice(), [Item::Table(_)]));
        // A draft a slice can be anchored at: a paragraph of text, not a
        // table's mark nor a space `hidden` or `answer-space` keeps.
        let anchorable = |d: &Draft| {
            !d.items
                .iter()
                .any(|i| matches!(i, Item::Table(_) | Item::Space { .. }))
        };
        // Each slice after the first is anchored after the one before.
        let mut after = range.start;
        let boxed = folio_core::layout::BlockBox::of(
            &block.style,
            cx.props,
            block.span,
            Abs::zero(),
            Abs::zero(),
        );
        let thickness =
            |s: &Option<folio_component::Stroke>| s.as_ref().map_or(Abs::zero(), |s| s.thickness);
        let inset_top = thickness(&boxed.border.top) + boxed.padding.top;
        let inset_left = thickness(&boxed.border.left) + boxed.padding.left;
        let id = cx.id(block.span, block.location);
        let name = format!("{} backdrop", block.element.name);
        // With `backdrop-break: slice`, a block broken across pages draws
        // in each slice its part of the backdrop fitted to the slices
        // stacked, cut at the breaks, which Word cannot do to a shape: each
        // slice is a picture of its part.
        let sliced = drawn.slice && laid.len() > 1;
        let stacked = Size::new(
            laid.iter()
                .map(|(_, _, size)| size.width)
                .fold(Abs::zero(), Abs::max),
            laid.iter()
                .fold(Abs::zero(), |sum, (_, _, size)| sum + size.height),
        );
        let mut above = Abs::zero();
        let last = laid.len().saturating_sub(1);
        for (k, &(page, at, size)) in laid.iter().enumerate() {
            let offset = above;
            above += size.height;
            // The draft the slice's group is anchored at.
            let draft = match k {
                0 => (range.start..range.end).find(|&d| anchorable(&drafts[d])),
                _ => (after..range.end).find(|&d| {
                    d > after
                        && anchorable(&drafts[d])
                        && paragraphs.get(&d).is_some_and(|p| {
                            pages.pages[page]
                                .lines
                                .iter()
                                .any(|l| l.paragraph == *p && l.line == 0)
                        })
                }),
            };
            let Some(draft) = draft else { continue };
            after = draft;
            if sliced {
                let mut part = Fragment::new(size);
                part.items.extend(folio_core::layout::backdrop_slice_items(
                    &drawn,
                    stacked,
                    offset,
                    size.height,
                    k == 0,
                    k == last,
                ));
                let Some(image) = cx.render.svg_of(&part, Some("")) else {
                    continue;
                };
                let picture = Picture {
                    image,
                    width: emu(size.width),
                    height: emu(size.height),
                    alt: String::new(),
                    provenance: id,
                };
                let anchored = anchored_at(
                    Floated::Picture(picture),
                    size,
                    place(in_cell, inset_left, inset_top, at, k),
                    &name,
                    id,
                );
                drafts[draft]
                    .items
                    .insert(0, Item::Inline(Inline::Anchored(Box::new(anchored))));
                continue;
            }
            let Some((resolved, origin)) = folio_core::layout::resolve_backdrop(&drawn, size)
            else {
                continue;
            };
            let ids: HashMap<(folio_syntax::Span, Location), _> = drawn
                .items
                .iter()
                .map(|item| ((item.span, item.location), cx.id(item.span, item.location)))
                .collect();
            let mut provenance = |span, location| ids.get(&(span, location)).copied().unwrap_or(id);
            let mut label = |_: &folio_core::layout::resolved::ResolvedLabel| None;
            let shapes = crate::office_shapes::drawing(
                &resolved,
                size,
                origin,
                &name,
                id,
                &mut crate::office_shapes::Names {
                    id: &mut provenance,
                    label: &mut label,
                },
            );
            // Its picture, the fallback of applications that do not read
            // Word's groups, and its whole where it cannot be shapes.
            let mut alone = Fragment::new(size);
            alone
                .items
                .extend(folio_core::layout::backdrop_items(&drawn, size));
            let Some(image) = cx.render.svg_of(&alone, Some("")) else {
                continue;
            };
            let picture = Picture {
                image,
                width: emu(size.width),
                height: emu(size.height),
                alt: String::new(),
                provenance: id,
            };
            let content = match folio_ooxml::shapes::coverage(&shapes) {
                Ok(()) => Floated::Drawing(Box::new(InlineDrawing {
                    drawing: shapes,
                    fallback: picture,
                })),
                Err(uncovered) => {
                    cx.pictures.push(folio_ooxml::shapes::Fallback {
                        element: block.element.name.to_string(),
                        uncovered,
                    });
                    Floated::Picture(picture)
                }
            };
            let anchored = anchored_at(
                content,
                size,
                place(in_cell, inset_left, inset_top, at, k),
                &name,
                id,
            );
            drafts[draft]
                .items
                .insert(0, Item::Inline(Inline::Anchored(Box::new(anchored))));
        }
    }
}

/// Where the `k`th slice of an element's box stands, `at` on its page:
/// across the page where layout sets it, or in a one-cell table's cell
/// from the cell less the element's left border and padding; down the page
/// as [`ANCHORING`] says, a later slice from the top of its paragraph, as
/// it starts at the page's top with no border or padding of its own,
/// unless a paragraph goes on from the page before above it.
fn place(
    in_cell: bool,
    inset_left: Abs,
    inset_top: Abs,
    at: Point,
    k: usize,
) -> (Position, Position) {
    let horizontal = match in_cell {
        true => Position::Offset(Relative::Column, -emu(inset_left)),
        false => Position::Offset(Relative::Page, emu(at.x)),
    };
    let vertical = match (ANCHORING, k) {
        (Anchoring::Paragraph, 0) => Position::Offset(Relative::Paragraph, -emu(inset_top)),
        (Anchoring::Paragraph, _) => Position::Offset(Relative::Paragraph, 0),
        (Anchoring::Page, _) => Position::Offset(Relative::Page, emu(at.y)),
    };
    (horizontal, vertical)
}

/// A slice's drawing anchored behind the text, `size` large, where
/// [`place`] puts it.
fn anchored_at(
    content: Floated,
    size: Size,
    (horizontal, vertical): (Position, Position),
    name: &str,
    provenance: folio_ooxml::provenance::ProvenanceId,
) -> Anchored {
    Anchored {
        content,
        width: emu(size.width),
        height: emu(size.height),
        horizontal,
        vertical,
        wrap: Wrap::Behind,
        distance: Distance::default(),
        name: name.to_owned(),
        alt: String::new(),
        overlap: true,
        provenance,
    }
}
