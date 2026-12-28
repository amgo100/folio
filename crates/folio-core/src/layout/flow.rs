//! The flow of a build (SPEC §7.1): its blocks and lines flattened into
//! what the page builder breaks.
//!
//! The flow is a sequence of *leaves* (paragraphs, sized content such as
//! displays and the ruled lines of SPEC §6.3, and empty blocks), with
//! a *boundary* before each and one after the last. A boundary says what
//! lies between two leaves: where blocks end and start, their padding,
//! borders and spaces, and half the leading of the paragraphs on either
//! side. It also says what a page break there costs. The page builder
//! breaks each paragraph into lines at the width of the region it starts
//! in ([`ParagraphInfo::at_width`]), and the boundaries between its lines
//! ([`Item::between`]) hold the leading and what a break between them
//! costs. Pages break only at boundaries, so a line is never split, and
//! the page builder decides by these costs alone.
//!
//! **Spaces.** `space-after` and `space-before` meet at a boundary and
//! collapse to the largest of the spaces that meet, unless padding or a
//! border separates them; a block's space lies outside its box. Half the
//! leading of a paragraph lies above its first line and below its last,
//! inside its block, so consecutive paragraphs are a leading apart where
//! no space separates them. At a page break the spaces and the leading of
//! the boundary are dropped, the padding and borders of the blocks that
//! end there stay on the page, and those of the blocks that start there
//! move to the next. The decoration of a block broken across pages is
//! sliced: its top border is drawn where it starts, its bottom border where
//! it ends.
//!
//! **Costs.** A break between the lines of a paragraph that leaves fewer
//! than `orphans` lines on the page or fewer than `widows` on the next
//! costs [`WIDOW`]; a break directly after a block with `keep-with-next`,
//! or inside one with `keep-together`, costs [`KEEP`]; one that leaves
//! fewer lines of a block than its `break-min-lines` on either side costs
//! [`WIDOW`] for each side; inside a block with
//! `breakable: false`, [`UNBREAKABLE`]; inside one with `keep-on-spread`,
//! [`KEEP`] where the page is the last of its spread; inside one with
//! `break-cost`, that number, up to [`MOST_SOFT`] in all; before the line that
//! closes a template's grid, [`CLOSING`]. A block with `break-before: page`
//! forces a break before it; `odd-page` and `even-page` also ask for a page
//! of that parity, and `column` breaks nothing in a body of one column. Costs add up, and they are costs, not rules: the page
//! builder takes the cheapest break and reports the constraints it had to
//! relax (SPEC §7.2).

use std::hash::Hash;
use std::sync::Arc;

use ecow::EcoVec;
use folio_component::Mark;

use super::Room;
use super::page::SpaceHeight;

mod alone;
mod band;
mod blank;
mod boundary;
mod boxes;
mod breaks;
mod builder;
mod fewest;
mod fill;
mod floats;
mod heights;
mod leaf;
mod notes;
mod objects;
mod paragraph;
mod placeholder;
mod setting;
mod shared;
mod slots;

pub(super) use self::alone::{Alone, set_alone};
pub(super) use self::band::{Band, BandCell};
pub(super) use self::boundary::{Boundary, Constraint, Part, Walk, content_top};
pub(crate) use self::boxes::draws_no_box;
pub use self::boxes::in_body;
pub(super) use self::boxes::{
    asked_width, for_page, frames, grid_cell_radii, grid_radii, in_text_area,
};
pub(super) use self::builder::Sizes;
pub use self::builder::is_trailer;
pub(super) use self::floats::{Float, FloatPlace, WrapRules, WrapSide};
pub(super) use self::heights::{flow_height, leaf_height};
pub(super) use self::leaf::{Item, Leaf};
pub(super) use self::notes::{AlignPoint, Beside, Level, Note};
pub(super) use self::objects::{BlockObject, InlineObject, object_metrics};
pub(super) use self::paragraph::{
    ParagraphInfo, SegmentPaint, em, fill, first_paragraph, glyphs, paints,
};
pub use self::placeholder::BoxText;
pub(super) use self::placeholder::Placeholder;
pub(super) use self::setting::{NoteWidths, Setting};
pub use self::shared::FlowStats;
pub(super) use self::shared::{Caches, Shared};
pub(crate) use self::slots::GridRegions;
pub(super) use self::slots::{slots, slots_with};

// `pub(super)` while `layout::math` still names the hasher through this module.
pub(super) use crate::hash::Fx;

/// The cost of a break that leaves a widow or an orphan (TeX's
/// `\widowpenalty` and `\clubpenalty`).
pub const WIDOW: f64 = 150.0;

/// The cost of a break that separates a block with `keep-with-next` from
/// the next, or breaks one with `keep-together`: more than any page fill
/// costs.
pub const KEEP: f64 = 10_000.0;

/// The cost of a break that leaves a page starting with a line that closes
/// a template's grid, or with a trailer: over [`KEEP`] by more than an empty
/// page and a widow cost, so that where one of the two has to give, a
/// question's total stays with its last part and the text above the part is
/// what is cut off (D-1939-1).
pub(super) const CLOSING: f64 = KEEP + 1_500.0;

/// The cost of a break inside a block with `breakable: false`.
pub const UNBREAKABLE: f64 = 100_000.0;

/// The most that the `break-cost` of the blocks a break falls in cost
/// together, however many are nested (SPEC §7.1): five empty pages, so that
/// with a page's emptiness, and a widow or two, they stay below [`KEEP`].
const MOST_SOFT: f64 = 5_000.0;

/// What a break costs between two blank leaves of hidden content that the
/// content sets with no break between them (#634): more than any break the
/// content has, so that it falls there only where nothing else fits.
const GLUED: f64 = 100.0 * UNBREAKABLE;

/// Where a leaf comes from, for the pages' line lists.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub(super) enum Origin {
    /// Paragraph `.0` of the build's text.
    Paragraph(usize),
    /// An empty block.
    Empty,
}

/// Where the leaves of the cells of each band come from, by the band's
/// leaf ([`Flow::cells`]).
pub(super) type CellOrigins = Vec<(usize, Vec<CellSource>)>;

/// Where the leaves of a cell come from, and those of the cells of the
/// bands it holds.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub(super) struct CellSource {
    /// Where each leaf of the cell's flow comes from.
    pub origins: Vec<Origin>,
    /// The same for the bands of grids nested in the cell.
    pub cells: CellOrigins,
}

/// The flow of a build, or of a footnote's note.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct Flow {
    /// The leaves, with what lies before each; at least one.
    pub items: Vec<Item>,
    /// What lies after the last leaf.
    pub end: Boundary,
    /// Where each leaf comes from.
    pub origins: Vec<Origin>,
    /// Where the leaves of the cells of each band come from, by the band's
    /// leaf, for the pages' line lists: kept out of the bands, so that a
    /// band is equal wherever an edit moved it (SPEC §2.3). Empty in the
    /// flows of notes and cells.
    pub cells: CellOrigins,
    /// The spaces of `hidden` and `space` laid out, with the
    /// heights they keep (SPEC §6.3), in the order they were built. Empty
    /// in the flows of notes and cells, whose spaces their build's flow
    /// holds.
    pub spaces: EcoVec<SpaceHeight>,
    /// The room its own blocks with a `min-height` keep around their
    /// content where their `align-content` moves it (SPEC §7.2).
    pub rooms: EcoVec<Room>,
    /// The running marks its elements set (SPEC §7.8), each with the leaf
    /// it is set at, the first of its element's block, in order. The marks
    /// of cells and containers are set at their band's or container's leaf.
    /// Empty in the flows of notes.
    pub marks: Vec<(usize, Mark)>,
    /// The floats anchored after the last leaf (SPEC §7.5).
    pub floats: EcoVec<Arc<Float>>,
    /// The blocks written after the last leaf that stand in the margin
    /// ([`Item::beside`]), level with it.
    pub beside: EcoVec<Beside>,
}

impl Flow {
    /// Where leaf `item` of this flow stands in `other`, a flow of the same
    /// text built for a body of another size (SPEC §7.1): the leaf of the
    /// same paragraph, or the leaf of the same innermost block counted in
    /// order, or its last where `other` holds fewer, as the content that
    /// a hidden block measures may (§6.3): a blank leaf of a hidden block
    /// is found among the blank leaves of the content leaf it stands for
    /// ([`Item::blank`], #854). The end of the flow stands at the end of
    /// `other`.
    pub(super) fn leaf_in(&self, item: usize, other: &Flow) -> usize {
        if item >= self.items.len() {
            return other.items.len();
        }
        let key = |flow: &Flow, i: usize| {
            let item = &flow.items[i];
            (
                flow.origins[i],
                item.stack.last().map(|(_, l)| *l),
                item.blank,
            )
        };
        let wanted = key(self, item);
        // The empty lines below what lies over a space (§6.3) are as many
        // as it leaves, which may differ: as many are left in both.
        let below = |flow: &Flow, i: usize| {
            let block = flow.items[i].stack.last();
            let blank = matches!(&flow.items[i].leaf, Leaf::Box(o) if o.display.is_none());
            blank && block.is_some_and(|(b, _)| b.overlay)
        };
        if below(self, item) {
            let left = |flow: &Flow, from: usize| -> Vec<usize> {
                let blanks = from..flow.items.len();
                blanks
                    .filter(|&i| below(flow, i) && key(flow, i) == wanted)
                    .collect()
            };
            let (here, there) = (left(self, item).len(), left(other, 0));
            if let Some(&first) = there.get(there.len().saturating_sub(here)) {
                return first;
            }
        }
        let nth = (0..item).filter(|&i| key(self, i) == wanted).count();
        let mut last = None;
        for (n, i) in (0..other.items.len())
            .filter(|&i| key(other, i) == wanted)
            .enumerate()
        {
            if n == nth {
                return i;
            }
            last = Some(i);
        }
        last.unwrap_or(item.min(other.items.len()))
    }

    /// The boundary before leaf `i`, or after the last for `i == len`.
    pub(super) fn boundary(&self, i: usize) -> &Boundary {
        self.items.get(i).map_or(&self.end, |item| &item.before)
    }

    /// The boundary before leaf `i`, or after the last, to change.
    fn boundary_mut(&mut self, i: usize) -> &mut Boundary {
        match self.items.get_mut(i) {
            Some(item) => &mut item.before,
            None => &mut self.end,
        }
    }

    /// The room its blocks keep around their content ([`Self::rooms`]),
    /// and those of its cells, containers, floats and notes, added to
    /// `out`.
    pub(super) fn all_rooms(&self, out: &mut EcoVec<Room>) {
        out.extend(self.rooms.iter().cloned());
        let floats = self.items.iter().flat_map(|item| {
            let wraps = item.wraps.iter().map(|w| &w.float);
            item.floats.iter().chain(wraps)
        });
        for float in floats.chain(&self.floats) {
            float.flow.all_rooms(out);
        }
        for item in &self.items {
            match &item.leaf {
                Leaf::Paragraph(paragraph) => {
                    for anchor in &paragraph.notes {
                        anchor.note.flow.all_rooms(out);
                    }
                }
                Leaf::Band(band) => {
                    for cell in &band.cells {
                        cell.flow.all_rooms(out);
                    }
                }
                Leaf::Container(leaf) => leaf.flow.all_rooms(out),
                Leaf::Empty | Leaf::Box(_) => {}
            }
        }
    }
}
