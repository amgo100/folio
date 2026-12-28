//! Breaking a page: the [`Run`] of leaves a page reads from where it
//! starts in the flow, and [`break_page`], which finds where it ends.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Debug;
use std::hash::Hash;
use std::sync::Arc;

use crate::locate::Location;
use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{Abs, ContainerState, FlowStretch, Size};
use folio_syntax::Span;

use crate::pipeline::slides::PlacedArea;

use super::super::container::{ContainerLeaf, ContainerRead};
use super::super::flow::{AlignPoint, FloatPlace, Level, WrapRules, WrapSide};
use super::super::flow::{
    Band, BlockObject, Boundary, CLOSING, Caches, Constraint, Float, Flow, Item, KEEP, Leaf, Note,
    ParagraphInfo, Part, UNBREAKABLE, Walk, content_top, leaf_height,
};
use super::super::footnote::{Carried, NOTE_SPLIT, NoteSet, Placement, SKIP};
use super::super::grid;
use super::super::master::{
    AlignContent, BaselineGrid, BlockBox, Extend, GridAlign, GridSnap, PageMaster,
};
use super::super::overlay::{SetOver, past_line, whole_lines};
use super::super::paragraph::{LineSlot, ParagraphLayout};
use super::assemble::assemble;
use super::cache::Extent;
use super::container::{Laid, lay_alone, lay_container, whole};
use super::floats::{Area, DEFER, Exclusion, FloatRead, FloatSet, Limits, LineAt, Waiting};
use super::lookahead::PAGE;
use super::margin::{NoteLines, note_display, note_flow};
use super::{
    Aligned, Aligning, BesideLine, CellAt, EPSILON, FILL, LayoutPart, Overfull, PageOut, Reports,
    State, content_hash,
};

/// A page to build: where it starts in a flow, and its region.
pub(in crate::layout) struct PageRequest<'a> {
    pub(super) flow: &'a Flow,
    pub(in crate::layout) caches: Caches<'a>,
    /// The size of the page's body: its master's body.
    pub(super) region: Size,
    /// How tall the body of the page it is on is: its own height, but for a
    /// region of a layout container or a cell, which may be shorter.
    pub(super) full: Abs,
    /// Where the page starts.
    pub(super) state: State,
    /// The notes carried over to it.
    pub(in crate::layout) queue: &'a [Carried],
    /// The width of its body.
    pub(super) width: Abs,
    /// The width of the body `flow` was built for: the master's, but for
    /// a band that continues from a page of another width, whose flow it
    /// keeps.
    pub(super) body: Abs,
    /// The space a line reserves at the page's foot, by its leaf and line.
    pub(super) reserve: Option<&'a dyn Fn(usize, usize) -> Abs>,
    /// The width of the page's margin column, where sidenotes are set
    /// (SPEC §7.6), if it has one: a sidenote whose `note-min-width` it
    /// reaches is not one of the page's footnotes.
    pub(in crate::layout) margin: Option<Abs>,
    /// Whether the margin column is on the right of the body.
    pub(in crate::layout) margin_right: bool,
    /// The space between the body and the margin column, which a margin
    /// figure that reaches into the body spans.
    pub(in crate::layout) margin_gap: Abs,
    /// Whether the margin column stands in the outer margin, which a
    /// block with `extend: outer` takes in, or the inner one (SPEC §7.1).
    pub(in crate::layout) margin_outer: bool,
    /// The body's baseline grid (SPEC §7.3), if the page has one: the
    /// body's flow snaps to it, notes and cells do not.
    pub(in crate::layout) grid: Option<BaselineGrid>,
    /// The step of the grid of its footnotes and margin notes
    /// (`footnote-grid`, SPEC §7.3), if the page has one.
    pub(in crate::layout) note_grid: Option<Abs>,
    /// Whether it lays out a margin note (SPEC §7.6), whose lines stand
    /// on the grid of notes from its first line, which stays where it is,
    /// level with its anchor; its flow snaps to no other grid.
    pub(in crate::layout) note: bool,
    /// The leaves of the flow whose first baseline it finds
    /// ([`PageOut::point`]): those of the part a margin note's `align-point`
    /// names (SPEC §7.1).
    pub(in crate::layout) sought: Option<(usize, usize)>,
    /// The floats waiting for it (SPEC §7.5).
    pub(in crate::layout) floats: &'a [Waiting],
    /// What its master gives its floats.
    pub(in crate::layout) limits: Limits,
    /// Whether it places the footnotes anchored in its lines at its foot:
    /// a page's, a note's and a cell's do; a layout container's region
    /// does not unless the container asks, as its notes go to the foot of
    /// the page (SPEC §3.3, §7.8).
    pub(in crate::layout) places_notes: bool,
    /// Whether it is a region of a layout container's child flow.
    pub(in crate::layout) in_container: bool,
    /// Whether that container stands in a note, whose lines the page that
    /// sets the note reports.
    pub(in crate::layout) in_note: bool,
    /// Whether the page's outer side is on the right, where a `wrap` float
    /// with `side: outer` stands (SPEC §7.7): every page of a one-sided
    /// document, and the right-hand pages of a two-sided one.
    pub(in crate::layout) outer_right: bool,
    /// Whether it is the last page of its spread, a right-hand page of a
    /// two-sided document, in a build with a block that asks to be seen on
    /// one spread (`keep-on-spread`, SPEC §7.1), which a break at its end
    /// should not fall in.
    pub(in crate::layout) ends_spread: bool,
    /// Whether the flow's start drops the spaces before its first leaf, as
    /// a page's top does, where the page starts there: the child flow of a
    /// layout container whose leaf starts a page whose top drops the spaces
    /// before it (SPEC §3.3), the first slide of a deck (§7.2, D-1957-1),
    /// and an area of a slide (§11.3, D-1977-1).
    pub(in crate::layout) drops_start: bool,
    /// For a region of a layout container's child flow, the float areas
    /// the container offers in it: the floats they cannot take are handed
    /// back to the page builder (SPEC §3.3, D-1121-1). `None` elsewhere.
    pub(in crate::layout) container_floats: Option<super::floats::Edges>,
    /// Whether a block that asks for a column break ends the region before
    /// it, unless it is the region's first leaf (`break-before: column`,
    /// SPEC §13.2): in the regions of a layout container, not where the
    /// core sets a container's flow as one column itself.
    pub(in crate::layout) column_breaks: bool,
    /// Whether the rows of grids break at the page breaks asked for inside
    /// their cells: not in a cell of a row that may not break itself, which
    /// makes no such break (SPEC §7.4, #593).
    pub(in crate::layout) row_breaks: bool,
    /// For a region of a layout container, the leaf of the flow it ends
    /// before at the latest, even where that leaf would fit
    /// (`LayoutCx::flow_into_before`, SPEC §3.3, D-1126-1).
    pub(in crate::layout) until: Option<usize>,
    /// Where the search over the pages ahead has the page end, by how many
    /// leaves of its [`Run`] it takes ([`super::lookahead`]): `None` for the
    /// cheapest end of the page alone.
    pub(in crate::layout) end: Option<usize>,
    /// For a region of a layout container, what makes its flow taller than
    /// it is (`LayoutCx::flow_stretched`, SPEC §3.3).
    pub(in crate::layout) taller: Option<Taller>,
    /// How the page aligns the content of the slide that starts on it
    /// (`align-content`, SPEC §11.3), if it does.
    pub(in crate::layout) align: Option<SlideAlign>,
    /// Where the content of the areas of the slide that starts on the page
    /// stands at the slide's last step, which a step before it takes
    /// ([`Aligned`]): empty at the last step.
    pub(in crate::layout) area_tops: EcoVec<Aligned>,
    /// For the region of an area of a slide, the page's baseline grid as it
    /// runs from the area's top (SPEC §7.3, §11.3).
    pub(in crate::layout) area_grid: Option<BaselineGrid>,
    /// The bands read and the floats laid out on the pages that a search over
    /// the pages ahead breaks, for each to be made once
    /// ([`super::lookahead`]).
    pub(in crate::layout) known: Option<&'a Known>,
}

/// What a run of the page builder made of bands and floats, which the search
/// over the pages ahead meets on many pages: reading a band sets the lines of
/// all its cells, and a float is laid out whole.
#[derive(Default)]
pub(in crate::layout) struct Known {
    /// The parts of grids' bands read from their tops, by their leaf of the
    /// flow.
    bands: RefCell<HashMap<usize, Vec<BandRead>>>,
    /// The floats laid out, by where they are kept.
    pub(super) floats: RefCell<HashMap<*const Float, Vec<FloatRead>>>,
}

/// A band as [`Run::read_band`] read it from its top, with all it was read
/// by.
struct BandRead {
    band: Arc<Band>,
    repeat: bool,
    region: Size,
    full: Abs,
    body: Abs,
    limits: Limits,
    outer_right: bool,
    grid: Option<BaselineGrid>,
    /// Its parts, the first with whatever boundary was before it.
    parts: Vec<Placed>,
}

impl BandRead {
    /// Band `band` on `page`, whose flow was built for a body `body` wide,
    /// without its parts.
    fn new(band: &Arc<Band>, repeat: bool, page: &PageRequest<'_>, body: Abs) -> Self {
        Self {
            band: band.clone(),
            repeat,
            region: page.region,
            full: page.full,
            body,
            limits: page.limits,
            outer_right: page.outer_right,
            grid: page.grid.filter(|_| band.rows),
            parts: Vec::new(),
        }
    }

    /// Whether the two read the same.
    fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.band, &other.band)
            && self.repeat == other.repeat
            && self.region == other.region
            && self.full == other.full
            && self.body == other.body
            && self.limits == other.limits
            && self.outer_right == other.outer_right
            && self.grid == other.grid
    }
}

impl Known {
    /// Forgets the bands before leaf `k`: no page reads them again.
    pub(super) fn forget(&self, k: usize) {
        self.bands.borrow_mut().retain(|at, _| *at >= k);
    }
}

/// What makes the flow of a region of a layout container taller, where the
/// container asks for that (`LayoutCx::flow_stretched`, SPEC §3.3).
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(in crate::layout) enum Taller {
    /// The space between blocks before leaf `.0` of the flow, `.1` wider.
    Space(usize, Abs),
    /// Paragraph leaf `.0` of the flow, set a line longer.
    Paragraph(usize),
}

impl Taller {
    /// It as a container passes it back, `space` being how wide the space
    /// it widens is.
    pub(in crate::layout) fn encode(self, space: Option<Abs>) -> FlowStretch {
        let code = match self {
            Self::Space(k, by) => EcoVec::from([k as u64, by.to_pt().to_bits()]),
            Self::Paragraph(k) => EcoVec::from([k as u64]),
        };
        FlowStretch::new(code, space)
    }

    /// What [`Self::encode`] gave, or `None` for a code a container made
    /// up.
    pub(in crate::layout) fn decode(stretch: &FlowStretch) -> Option<Self> {
        match *stretch.code.as_slice() {
            [k] => Some(Self::Paragraph(usize::try_from(k).ok()?)),
            [k, by] => {
                let by = f64::from_bits(by);
                by.is_finite()
                    .then_some(Self::Space(usize::try_from(k).ok()?, Abs::pt(by)))
            }
            _ => None,
        }
    }
}

/// The [`PageRequest::area_tops`] of the page that starts at leaf `item` of
/// `flow`.
pub(super) fn area_tops(flow: &Flow, item: usize, slides: &Aligning<'_>) -> EcoVec<Aligned> {
    let (Some(last), Some(item)) = (&slides.last, flow.items.get(item)) else {
        return EcoVec::new();
    };
    let Some(depth) = slide_box(&item.stack) else {
        return EcoVec::new();
    };
    let slide = item.stack[depth].1;
    last.iter()
        .filter(|aligned| aligned.slide == slide && aligned.area.is_some())
        .cloned()
        .collect()
}

/// How a page aligns the content of the slide that starts on it, what
/// follows its title (`align-content`, SPEC §11.3, D-1634-1).
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(in crate::layout) struct SlideAlign {
    /// Where the content stands.
    align: AlignContent,
    /// The top and foot of its layout's `body` area, from the top of the
    /// page's body, or the whole body.
    area: Option<(Abs, Abs)>,
    /// The leaves of the flow from the slide's first to the last of its
    /// title, which its content follows: none for a slide without one.
    titled: usize,
    /// Where the slide's last step sets its content, which a step before
    /// it takes.
    last: Option<Abs>,
}

/// The box of the slide among the blocks `stack` that a leaf is in, by its
/// place there: the innermost that asks for a slide's page master.
fn slide_box(stack: &[(Arc<BlockBox>, Location)]) -> Option<usize> {
    stack.iter().rposition(|(block, _)| block.is_slide())
}

impl SlideAlign {
    /// How the page that starts at leaf `item` of `flow` aligns its slide
    /// among `slides`: `None` where it holds none, one at the top, one
    /// whose title is part of a leaf with its content (in a layout
    /// container or a table), or one whose last step is not aligned.
    pub(super) fn of(
        flow: &Flow,
        item: usize,
        area: Option<(Abs, Abs)>,
        slides: &Aligning<'_>,
    ) -> Option<Self> {
        let stack = &flow.items.get(item)?.stack;
        let depth = slide_box(stack)?;
        let (block, location) = &stack[depth];
        let align = Some(block.align_content).filter(|a| *a != AlignContent::Start)?;
        let slide = slides.slides.slides.iter().find(|s| s.start == *location)?;
        let within = |item: &Item, location: Location| {
            item.stack.iter().any(|(_, block)| *block == location)
        };
        let titled = match slide.title {
            None => 0,
            // A title in an area of its own (D-1640-1) is above no content.
            Some(title) if slide.areas.as_ref().is_some_and(|a| a.of(title).is_some()) => 0,
            Some(title) => {
                flow.items[item..]
                    .iter()
                    .take_while(|item| within(item, *location))
                    .enumerate()
                    .filter(|(_, item)| within(item, title))
                    .last()?
                    .0
                    + 1
            }
        };
        let last = match &slides.last {
            None => None,
            Some(last) => Some(
                last.iter()
                    .find(|a| a.slide == *location && a.area.is_none())?
                    .top,
            ),
        };
        Some(Self {
            align,
            area,
            titled,
            last,
        })
    }
}

/// How far a block reaches past the body on a page, into the margin
/// column its extent takes in (`extend`, SPEC §7.1): the column's gap and
/// width on the column's side, and nothing on the other.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq)]
pub(in crate::layout) struct Reach {
    /// How far it reaches past the body's left edge.
    pub(in crate::layout) left: Abs,
    /// How far it reaches past the body's right edge.
    pub(in crate::layout) right: Abs,
}

impl Reach {
    /// How far a block that takes in the margin column of `master`'s pages
    /// reaches past the body: the column's gap and width, on its side;
    /// nothing where they have none.
    pub(in crate::layout) fn of(master: &PageMaster) -> Self {
        let Some(column) = master.margin_column() else {
            return Self::default();
        };
        let body = master.body;
        let right = column.origin.x > body.origin.x;
        let gap = match right {
            true => column.origin.x - (body.origin.x + body.size.width),
            false => body.origin.x - (column.origin.x + column.size.width),
        };
        let by = gap.max(Abs::zero()) + column.size.width;
        match right {
            true => Self {
                left: Abs::zero(),
                right: by,
            },
            false => Self {
                left: by,
                right: Abs::zero(),
            },
        }
    }

    /// How much wider it makes a block.
    pub(in crate::layout) fn total(self) -> Abs {
        self.left + self.right
    }

    /// Whether it widens nothing.
    pub(in crate::layout) fn is_zero(self) -> bool {
        self.total() == Abs::zero()
    }

    /// `block` widened by it.
    pub(in crate::layout) fn widen(self, block: &Arc<BlockBox>) -> Arc<BlockBox> {
        if self.is_zero() {
            return block.clone();
        }
        Arc::new(BlockBox {
            x: block.x - self.left,
            width: block.width + self.total(),
            ..(**block).clone()
        })
    }
}

/// How far below the top of a page that starts at `state` its first leaf,
/// `item` of the flow, stands: as far as it is below a line of the space it
/// lies over, so that the page starts on a line as the space alone does
/// (`display: overlay`, SPEC §6.3); `band` is the band it sets for a
/// grid's. Below header bands set again, those
/// stand higher by their height.
fn lead(item: &Item, state: &State, band: Option<&Arc<Band>>) -> Abs {
    let Some((_, step)) = item.over_lines().filter(|_| state.container.is_none()) else {
        return Abs::zero();
    };
    // What is left of a row broken across pages starts on a line.
    let below = match state.band.is_empty() {
        true => item.below_line(),
        false => Abs::zero(),
    };
    let headers = band.map_or(Abs::zero(), |band| {
        (band.headers.iter()).fold(Abs::zero(), |sum, h| sum + h.height)
    });
    past_line(below - headers, step)
}

/// `laid`, the layout of a container that `read` was read for too.
fn read_too(
    laid: Result<Laid, ContainerRead>,
    read: Option<ContainerRead>,
) -> Result<Laid, ContainerRead> {
    match laid {
        Ok(laid) => Ok(Laid {
            read: laid.read.zip(read).map(|(a, b)| a.merge(b)),
            ..laid
        }),
        Err(other) => Err(read.map_or(other, |read| read.merge(other))),
    }
}

/// How the blocks open on a page stand there against where the flow put
/// them, for the blocks inside them (#1649): how much further right their
/// content starts and how much wider it is. The body of a layout
/// container's region is wider or narrower than the flow's (SPEC §3.3),
/// and a block that takes in the page's margin column widens its content
/// (§7.1); a block inside either is moved and widened with it, and one that
/// `width` sizes is placed again in it.
#[derive(Debug, Copy, Clone)]
pub(in crate::layout) struct Placing {
    /// How much further right the content starts.
    dx: Abs,
    /// How much wider it is.
    dw: Abs,
    /// How far the innermost block open that `width` sizes moved from
    /// where the flow put it, if any: what the flow placed in it, such as
    /// a grid's cells, moves with it.
    fitted: Abs,
    /// Whether a block open takes in the margin column.
    pub(in crate::layout) extended: bool,
    /// How the body's box is placed, in which blocks of `align-box: body`
    /// stand (SPEC §7.2, D-1646-1): `dx`, `dw`, `fitted` and `extended`
    /// inside the block that makes that box, the outermost open, if any, or
    /// a float in the flow.
    frame: Option<(Abs, Abs, Abs, bool)>,
}

impl Placing {
    /// The body of a page `widen` wider than the flow's.
    pub(in crate::layout) fn body(widen: Abs) -> Self {
        Self {
            dx: Abs::zero(),
            dw: widen,
            fitted: Abs::zero(),
            extended: false,
            frame: None,
        }
    }

    /// The content of a grid's cell or of an area, where the flow put it.
    pub(in crate::layout) fn cell() -> Self {
        Self {
            frame: Some((Abs::zero(), Abs::zero(), Abs::zero(), false)),
            ..Self::body(Abs::zero())
        }
    }

    /// `block` as it stands in the content placed so, widened by `reach`
    /// where `covers` says that it takes in the margin column and no block
    /// around it does, with how the blocks inside it are placed.
    pub(in crate::layout) fn place(
        self,
        block: &Arc<BlockBox>,
        reach: Reach,
        covers: impl FnOnce(&BlockBox) -> bool,
    ) -> (Arc<BlockBox>, Self) {
        // A block in the body's box is placed with it, whatever the blocks
        // between the two do.
        let (dx, dw, around, mut extended) = match self.frame.filter(|_| block.in_body) {
            Some(frame) => frame,
            None => (self.dx, self.dw, self.fitted, self.extended),
        };
        let mut placed = block.moved(dx, dw);
        if !extended && covers(block) {
            placed = reach.widen(&placed);
            extended = true;
        }
        let fitted = if block.fit.is_some() {
            placed.x - block.x
        } else {
            around
        };
        let (dx, dw) = (placed.x - block.x, placed.width - block.width);
        let frame = match self.frame {
            Some(frame) if !block.frames => frame,
            _ => (dx, dw, fitted, extended),
        };
        let inside = Self {
            dx,
            dw,
            fitted,
            extended,
            frame: Some(frame),
        };
        (placed, inside)
    }

    /// How much wider than in the flow it makes the content.
    pub(in crate::layout) fn dw(self) -> Abs {
        self.dw
    }

    /// How much further right than in the flow it moves the content.
    pub(in crate::layout) fn dx(self) -> Abs {
        self.dx
    }

    /// How much further right than in the flow the innermost block that
    /// `width` sizes stands, placed again.
    pub(in crate::layout) fn fitted(self) -> Abs {
        self.fitted
    }

    /// The content of the innermost of the blocks `stack`, the last inside
    /// the others, placed so, on a page `widen` wider than the flow's.
    pub(in crate::layout) fn of<'s>(
        stack: impl IntoIterator<Item = &'s Arc<BlockBox>>,
        widen: Abs,
        reach: Reach,
        covers: impl Fn(&BlockBox) -> bool,
    ) -> (Option<Arc<BlockBox>>, Self) {
        let mut at = Self::body(widen);
        let mut last = None;
        for block in stack {
            let (placed, inside) = at.place(block, reach, &covers);
            last = Some(placed);
            at = inside;
        }
        (last, at)
    }
}

impl<'a> PageRequest<'a> {
    /// The page `region` large that starts `flow`, built for a body `body`
    /// wide, with nothing that a master, a container or a note gives it: no
    /// margin column, grid, reserve or waiting notes and floats. Callers set
    /// what differs, so a new field has its default here alone.
    pub(in crate::layout) fn new(
        flow: &'a Flow,
        caches: Caches<'a>,
        region: Size,
        body: Abs,
    ) -> Self {
        Self {
            flow,
            caches,
            region,
            full: region.height,
            state: State::START,
            queue: &[],
            width: region.width,
            body,
            reserve: None,
            margin: None,
            margin_right: false,
            margin_gap: Abs::zero(),
            margin_outer: false,
            grid: None,
            note_grid: None,
            note: false,
            sought: None,
            floats: &[],
            limits: Limits::DEFAULT,
            places_notes: true,
            in_container: false,
            in_note: false,
            outer_right: true,
            ends_spread: false,
            drops_start: false,
            container_floats: None,
            column_breaks: false,
            row_breaks: true,
            until: None,
            end: None,
            taller: None,
            align: None,
            area_tops: EcoVec::new(),
            area_grid: None,
            known: None,
        }
    }

    /// How far the blocks `stack` reach past the body on the page, the
    /// last inside the others: the margin column's gap and width where one
    /// of them takes the column in (`extend`, SPEC §7.1), as the blocks
    /// inside a block span its content; and the blocks that ask for a
    /// column the page does not have on their side.
    pub(in crate::layout) fn reach<'s>(
        &self,
        stack: impl IntoIterator<Item = &'s Arc<BlockBox>>,
    ) -> (Reach, Option<Span>) {
        let mut missing = None;
        let mut covered = false;
        for block in stack {
            if block.extend == Extend::None {
                continue;
            }
            if self.covers(block) {
                covered = true;
            } else {
                missing.get_or_insert(block.span);
            }
        }
        let reach = if covered {
            self.column_reach()
        } else {
            Reach::default()
        };
        (reach, missing)
    }

    /// Whether `block` takes in the page's margin column.
    pub(in crate::layout) fn covers(&self, block: &BlockBox) -> bool {
        self.margin.is_some() && block.extend.covers(self.margin_outer)
    }

    /// How far a block that takes in the page's margin column reaches
    /// past the body: the column's gap and width, on its side.
    pub(in crate::layout) fn column_reach(&self) -> Reach {
        let Some(width) = self.margin else {
            return Reach::default();
        };
        let by = self.margin_gap + width;
        if self.margin_right {
            Reach {
                left: Abs::zero(),
                right: by,
            }
        } else {
            Reach {
                left: by,
                right: Abs::zero(),
            }
        }
    }
}

/// A leaf of a page: a line of a paragraph, or an empty block.
#[derive(Clone)]
pub(in crate::layout) struct Placed {
    /// What lies before it.
    pub(in crate::layout) before: Boundary,
    /// The leaf of the flow it is or is a line of.
    pub(in crate::layout) item: usize,
    /// The paragraph broken into lines, and the line.
    pub(in crate::layout) line: Option<(Arc<ParagraphInfo>, usize)>,
    /// The sized content of a block, for a block object.
    pub(super) object: Option<Arc<BlockObject>>,
    /// Whether the paragraph was broken at a width other than the flow's,
    /// or with sized objects: other breaks than [`lines`](super::super::lines) reported.
    rebroken: bool,
    /// For a part of a band of a grid, the part (SPEC §7.4).
    pub(in crate::layout) piece: Option<Piece>,
    /// For a layout container, its part in the region (SPEC §3.3).
    pub(in crate::layout) container: Option<Laid>,
    /// Whether it is a layout container that nothing of fits in the space
    /// left on the page: it moves to the next page.
    pub(super) blocked: Option<ContainerRead>,
    /// How far it moves down after the boundary before it, to stand on
    /// the page's baseline grid (SPEC §7.3).
    pub(in crate::layout) shift: Abs,
}

/// A part of a band of a grid, between two heights at which a page may
/// break it: from the top of the band, or from where the page before broke
/// it, each cell of the band breaking at the last boundary of its flow
/// that fits (SPEC §7.4). The parts of a band that a page reads one after
/// another are a *read* of it.
#[derive(Debug, Clone)]
pub(in crate::layout) struct Piece {
    /// The band.
    pub(in crate::layout) band: Arc<Band>,
    /// Where each cell starts in the read: its state, and how far below
    /// the read's top.
    pub(super) starts: EcoVec<CellAt>,
    /// Whether the read starts at the band's top.
    pub(super) fresh: bool,
    /// Whether it is the first part of such a read. A part after it may
    /// start at the top too, where the first has no height.
    first: bool,
    /// Whether the part is the read's last, which ends the band.
    pub(super) ends: bool,
    /// Which read of the run it is part of: the index of its first part.
    pub(super) read: usize,
    /// Where the part starts and ends, from the top of the read.
    pub(super) from: Abs,
    pub(super) to: Abs,
    /// How many leaves of each cell's flow the read has placed by the end
    /// of the part, and how many it has in all.
    pub(super) kept: EcoVec<usize>,
    pub(super) total: EcoVec<usize>,
    /// Where each cell stands at the start of the part.
    at: EcoVec<CellAt>,
    /// What the break before the part does to the band's lines.
    tear: Tear,
    /// Whether it is a header band set again at the top of a page, which
    /// is drawn as a copy and anchors no footnotes.
    pub(in crate::layout) repeat: bool,
    /// The lines of the cells that the part places, so that their
    /// footnotes are placed at the page's foot (SPEC §7.4, §7.8).
    pub(in crate::layout) lines: EcoVec<CellLine>,
    /// What the regions of layout containers in its cells report in the part.
    pub(super) reported: Reports,
}

/// What a break inside a band does to its lines: the line that closes the
/// grid's template keeps with them (SPEC §5.3, D-1939-1), and the first lines
/// of its cells with each other (§7.4, D-1206-2).
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq)]
struct Tear {
    /// Whether it parts the first lines of two cells, such as a number and
    /// the line it numbers.
    parts: bool,
    /// Whether a cell of the band itself goes below it whole, though it
    /// starts beside what stays: `parts` but for grids nested in the cells,
    /// or a cell that starts with a line of text beside several lines.
    apart: bool,
    /// Whether it leaves no line of the band below it.
    empty: bool,
}

impl Tear {
    /// That of a break at `cut` below the top of the band's read, whose
    /// cells' `runs` have placed `kept` leaves each by then, which reach
    /// `heights`; `fresh` where the read starts at the band's top. First
    /// lines are parted where a cell whose first leaf starts above the break
    /// goes below it whole, and no other cell has more than its own first
    /// leaf above. `held` says which cells stop for a break they ask for,
    /// or wait for one that does.
    fn of(
        runs: &[Run<'_>],
        heights: &[Vec<Abs>],
        kept: &[usize],
        cut: Abs,
        fresh: bool,
        held: impl Fn(usize) -> bool,
    ) -> Self {
        let first = kept.iter().all(|&m| m <= 1);
        let mut tear = Self {
            parts: false,
            apart: false,
            empty: true,
        };
        for (c, ((run, heights), &m)) in runs.iter().zip(heights).zip(kept).enumerate() {
            let (Some(leaf), Some(&foot)) = (run.leaves.get(m), heights.get(m)) else {
                continue;
            };
            let inner = leaf.piece.as_ref().map(|p| p.tear).unwrap_or_default();
            tear.parts |= inner.parts;
            if fresh && m == 0 && !held(c) {
                let how = if heights.len() == 1 {
                    Walk::End
                } else {
                    Walk::Bottom
                };
                let top = foot - run.boundary(1).walk(how, |_, _| {}) - leaf.height();
                let beside = (cut - top).to_pt() > EPSILON;
                tear.parts |= first && beside;
                // A tall picture may go on alone, as the text beside it
                // would leave as much of the page empty.
                tear.apart |=
                    beside && (first || run.flow.items[leaf.item].leaf.starts_with_text());
            }
            // The rest of a nested band may be only the foot of its row.
            let rest = m + usize::from(inner.empty);
            tear.empty &= (run.leaves[rest..].iter()).all(|l| l.height().to_pt() <= EPSILON);
        }
        tear
    }
}

/// A line of a cell of a band: the cells and leaves that lead to it, the
/// first of the band, the others of grids nested in it, the last leaf a
/// paragraph's; and the line. A blank leaf of hidden content that holds
/// the notes of its footnotes (SPEC §6.3) is one too, without a line.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct CellLine {
    pub(in crate::layout) path: EcoVec<(usize, usize)>,
    pub(in crate::layout) line: Option<usize>,
}

impl Piece {
    /// Whether it starts its band, other than as a header set again.
    fn starts_band(&self) -> bool {
        self.starts() && !self.repeat
    }

    /// Whether it starts its band, or sets a header band again.
    fn starts(&self) -> bool {
        self.first
    }
}

impl Placed {
    /// Whether it is a layout container's part whose notes go to the
    /// page's foot.
    fn page_notes(&self) -> bool {
        self.container.as_ref().is_some_and(|laid| laid.page_notes)
    }

    /// How tall it is: a line from its ascent to its descent.
    pub(in crate::layout) fn height(&self) -> Abs {
        if let Some(piece) = &self.piece {
            return piece.to - piece.from;
        }
        if self.blocked.is_some() {
            return Abs::inf();
        }
        if let Some(laid) = &self.container {
            return laid.fragment.size.height;
        }
        match &self.line {
            Some((paragraph, line)) => {
                let line = &paragraph.layout.lines[*line];
                line.ascent + line.descent
            }
            None => self.object.as_ref().map_or(Abs::zero(), |o| o.size.height),
        }
    }
}

/// The leaves of a page and those after it, from where it starts in the
/// flow: each paragraph broken into lines at the width of the page's
/// region, or, for the one the page starts inside, at the width it was
/// broken at before. Leaves are made as the page builder reads them. A
/// note on the page is a run of its own flow.
pub(in crate::layout) struct Run<'a> {
    pub(super) page: &'a PageRequest<'a>,
    /// The flow: the body's, or a note's.
    pub(in crate::layout) flow: &'a Flow,
    /// The width of the body the flow was built for ([`PageRequest::body`],
    /// [`Note::body`]).
    pub(super) body: Abs,
    /// Whether it is the body's flow, whose lines the test hook of
    /// [`Regions::reserve`](super::Regions::reserve) reserves space for.
    main: bool,
    pub(in crate::layout) leaves: Vec<Placed>,
    /// The layout container leaves laid out on the page and then laid
    /// out again ([`Run::relay`]), each with what its earlier layout read
    /// of its child flow, `None` for all of it: the page depends on them
    /// too, so the page cache compares them (#1195).
    pub(super) dropped: Vec<(usize, Option<ContainerRead>)>,
    /// What earlier attempts at the page read of the flow: the leaf after
    /// the last, and whether they read past the flow's last leaf.
    pub(super) before: (usize, bool),
    /// The next leaf of the flow to read.
    next: usize,
    /// How many of the first leaves are the header bands of a grid set
    /// again (SPEC §7.4): a page does not end among them, nor directly
    /// after them, so it takes at least one leaf more.
    pub(in crate::layout) fixed: usize,
    /// The space left on the page for the next leaf, from its top, which
    /// the page builder sets as it reads: what a layout container read
    /// there may fill (SPEC §3.3).
    pub(super) room: Abs,
    /// How far below a line of the space it lies over the first leaf
    /// starts, which stands as far below the top of the page ([`lead`]).
    pub(super) lead: Abs,
    /// How tall the parts of layout containers over the lines of a space
    /// were on the pages before, each by its leaf of the flow
    /// ([`State::sets`]).
    sets: Vec<(usize, Abs)>,
    /// The layout container that broke on the page, as a leaf of the run,
    /// with where it continues: the run reads no leaf after it.
    broken: Option<(usize, ContainerState)>,
    /// Whether the page is the document's first, which keeps the spaces
    /// before its first leaf.
    pub(super) first: bool,
    /// The margin figures that reach into the body (`bleed`, SPEC §7.6),
    /// each with the leaf whose first line anchors it at the start of its
    /// paragraph and the space it takes from the text there.
    pub(super) bleeds: Vec<(usize, Arc<Note>, Exclusion)>,
    /// The slots of the lines of a paragraph wrapped around a float on the
    /// page before, which the run starts inside (SPEC §7.7).
    resume: EcoVec<LineSlot>,
    /// For the paragraph the run starts inside, the byte of its text that
    /// its lines start at and the width they were broken at ([`State`]).
    inside: (usize, Abs),
    /// The first leaf of the blocks read since the last line that snapped
    /// to the baseline grid that snap as a whole, with where their excess
    /// goes (SPEC §7.3).
    snap_block: Option<(usize, GridAlign)>,
    /// The last line snapped to the grid: its leaf, baseline from the top
    /// of the body, and descent.
    snap_line: Option<(usize, Abs, Abs)>,
    /// For a run that is not the body's, the grid its lines snap to: a
    /// footnote's, on the page's grid of notes (SPEC §7.3).
    pub(in crate::layout) note_grid: Option<BaselineGrid>,
    /// For a margin note's run, the baseline of its first line, which
    /// stays where it is: the grid of notes stands from it (SPEC §7.3).
    note_first: Option<Option<Abs>>,
    /// Where the leaf it reads next would start, from the top of the body,
    /// before the space before it: the page builder says, before it reads
    /// a layout container, so that the container's regions get the
    /// page's baseline grid as it stands from their top (SPEC §7.3). In an
    /// area of a slide, from the area's top ([`Self::snap_area`]).
    pub(super) at: Abs,
    /// Where the region of the layout container read last starts, from the
    /// top of the body, as its grid was worked out from.
    container_top: Abs,
    /// Space moved before such a block from the line after it, by the
    /// line, the block's first leaf and how far: taken back where the
    /// page ends before the line.
    pub(super) snap_moves: Vec<(usize, usize, Abs)>,
    /// The blocks read that ask for a margin column the page does not
    /// have on their side (SPEC §7.1), each by the index in
    /// [`Run::leaves`] of the first leaf read inside it, and its source.
    pub(super) unextended: Vec<(usize, Span)>,
    /// A boundary where nothing lies, after a container that broke.
    none: Boundary,
    /// Whether the first leaf is the mark of a continued footnote, set
    /// before the innermost block of the leaf after it rather than in it
    /// ([`Self::prepend`]).
    pub(super) mark_before: bool,
}

impl<'a> Run<'a> {
    /// The leaves of `flow` from `state` on, in the region of `page`. A
    /// run that starts at a band after a grid's header bands starts with
    /// those bands, set again (SPEC §7.4).
    pub(in crate::layout) fn new(
        page: &'a PageRequest<'a>,
        flow: &'a Flow,
        state: State,
        main: bool,
    ) -> Self {
        Self::built_for(page, flow, page.body, state, main)
    }

    /// The leaves of footnote `note` from `state` on, on `page`, whose body
    /// may be of another width than the one the note is anchored on.
    pub(in crate::layout) fn of_note(
        page: &'a PageRequest<'a>,
        note: &'a Note,
        state: State,
    ) -> Self {
        Self::built_for(page, &note.flow, note.body, state, false)
    }

    /// [`Self::new`] for a flow built for a body `body` wide.
    fn built_for(
        page: &'a PageRequest<'a>,
        flow: &'a Flow,
        body: Abs,
        state: State,
        main: bool,
    ) -> Self {
        let mut run = Self {
            page,
            lead: Abs::zero(),
            flow,
            body,
            main,
            leaves: Vec::new(),
            dropped: Vec::new(),
            before: (0, false),
            next: state.item,
            fixed: 0,
            room: page.region.height,
            broken: None,
            sets: (state.sets.iter())
                .map(|(back, height)| (state.item.saturating_sub(*back), *height))
                .collect(),
            first: false,
            none: Boundary::default(),
            mark_before: false,
            bleeds: Vec::new(),
            resume: EcoVec::new(),
            inside: (state.start, state.width),
            unextended: Vec::new(),
            snap_block: None,
            snap_line: None,
            note_grid: None,
            note_first: None,
            at: Abs::zero(),
            container_top: Abs::zero(),
            snap_moves: Vec::new(),
        };
        let band = run.band_at(state.item, &state);
        if let Some(item) = flow.items.get(state.item)
            && main
            && state.line == 0
        {
            run.lead = lead(item, &state, band);
        }
        if let Some(item) = flow.items.get(state.item)
            && let Some(band) = band
        {
            let starts = (!state.band.is_empty()).then(|| state.band.clone());
            let mut before = match starts {
                None => item.before.clone(),
                Some(_) => Boundary::default(),
            };
            for header in &band.headers {
                run.read_band(state.item, header, None, before, true);
                before = Boundary::default();
            }
            if !band.headers.is_empty() {
                before.penalty += KEEP;
                before.constraints.push(Constraint::HeaderRows(band.span));
            }
            run.fixed = run.leaves.len();
            run.read_band(state.item, band, starts, before, false);
            run.next += 1;
        } else if let Some(resume) = &state.container {
            // A container continues from where it broke, inside the blocks
            // around it.
            run.read_container(state.item, Some(resume), Boundary::default());
            run.next += 1;
        } else if state.line > 0 {
            run.resume = state.slots.clone();
            run.read(state.item, state.width, state.line);
            run.next += 1;
            // Its lines may keep a spacing of their own.
            let item = &flow.items[state.item];
            let line = run.leaves.first().and_then(|leaf| leaf.line.as_ref());
            if main
                && let Some((paragraph, line)) = line
                && let Some(line) = paragraph.layout.lines.get(*line)
                && let Some((top, step)) = item.over_lines()
            {
                run.lead = past_line(top + line.baseline - line.ascent, step);
            }
        }
        run
    }

    /// The band that leaf `k` of the flow is, of a grid (SPEC §7.4), at the
    /// width its grid's block has on the page, or where the page starts
    /// inside it, `state`, the one that the page before broke (D-851-1).
    fn band_at(&self, k: usize, state: &State) -> Option<&'a Arc<Band>> {
        let item = self.flow.items.get(k)?;
        let Leaf::Band(band) = &item.leaf else {
            return None;
        };
        if band.others.is_empty() {
            return Some(band);
        }
        if !state.band.is_empty() {
            return Some(band.at_width(state.width));
        }
        let stack = || item.stack.iter().map(|(b, _)| b);
        let reach = match self.main {
            true => self.page.reach(stack()).0,
            false => Reach::default(),
        };
        let (block, _) = self.placed(k, reach);
        Some(block.map_or(band, |block| band.at_width(block.content().1)))
    }

    /// Adds layout container leaf `k` of the flow (SPEC §3.3), laid out
    /// from `resume` in the space left after `before`, less what closes
    /// after it. A container that breaks ends the run.
    fn read_container(&mut self, k: usize, resume: Option<&ContainerState>, before: Boundary) {
        let Leaf::Container(leaf) = &self.flow.items[k].leaf else {
            return;
        };
        let reach = self.reach(k);
        let page = self.page;
        // As wide as its innermost block's content on the page (#1649).
        let width = (leaf.width + self.placing(k, reach).dw()).max(Abs::zero());
        // The leaves of cells and notes are read whole, with no space left
        // to measure: a container there has the height of its content as
        // one column, and is set as one column if it breaks in it.
        if !self.main {
            // One that starts an area of a slide starts as at a page's top.
            let top = page.drops_start && self.leaves.is_empty();
            // In an area, its lines stand on the slide's grid (SPEC §7.3).
            let grid = page.area_grid.map(|grid| {
                let space = match top {
                    true => before.walk(Walk::Top, |_, _| {}),
                    false => before.gap(),
                };
                grid.below(self.at + space)
            });
            // Over the lines of a space, as tall as those are counted by.
            let most = match leaf.over {
                Some(_) => Abs::inf(),
                None => page.full,
            };
            let laid = lay_alone(leaf, page.caches, width, false, top, grid, most);
            self.leaves.push(Placed {
                before,
                item: k,
                line: None,
                object: None,
                rebroken: false,
                piece: None,
                container: Some(laid),
                blocked: None,
                shift: Abs::zero(),
            });
            return;
        }
        let over = match resume {
            Some(_) => leaf.over.map(SetOver::resumed),
            None => leaf.over,
        };
        // A page's first leaf must place something.
        let must = self.leaves.is_empty();
        // As the page builder measures the page's top.
        let top = if self.leaves.is_empty() && !self.first {
            before.walk(Walk::Top, |_, _| {}) + self.lead
        } else {
            before.gap()
        };
        let bottom = self.flow.boundary(k + 1).walk(Walk::Bottom, |_, _| {});
        let room = self.room - top - bottom;
        // The page's grid as it stands from the top of the container's
        // region, so that its child flow's lines land on it (SPEC §7.3).
        self.container_top = self.at + top;
        let grid = page.grid.map(|grid| grid.below(self.container_top));
        // Over the lines of a space, that of the space.
        let grid = over.map_or(grid, |over| over.grid);
        // Each part ends on one of its lines.
        let first = must && !self.first;
        let lay = |over: Option<SetOver>| {
            lay_container(
                leaf,
                page.caches,
                width,
                over.map_or(room, |over| over.room(room)),
                over.map_or(page.region.height, |over| {
                    over.resumed().room(page.region.height)
                }),
                page.full,
                must,
                resume,
                true,
                first,
                page.limits,
                grid,
                page.note_grid,
            )
            .map(|laid| whole(laid, over))
        };
        let laid = match (lay(over), over.and_then(SetOver::broken)) {
            // The last part alone ends where the flow has it end.
            (Ok(laid), Some(over)) if laid.resume.is_some() => {
                let read = laid.read;
                read_too(lay(Some(over)), read)
            }
            // A part that breaks may have more room than the last part.
            (Err(read), Some(over)) => read_too(lay(Some(over)), Some(read)),
            (laid, _) => laid,
        };
        let (laid, blocked) = match laid {
            Ok(laid) => (Some(laid), None),
            Err(read) => (None, Some(read)),
        };
        if let Some(resume) = laid.as_ref().and_then(|l| l.resume.clone()) {
            self.broken = Some((self.leaves.len(), resume));
            self.next = self.flow.items.len();
        }
        self.leaves.push(Placed {
            before,
            item: k,
            line: None,
            object: None,
            rebroken: false,
            piece: None,
            container: laid,
            blocked,
            shift: Abs::zero(),
        });
    }

    /// The region cells are laid out in: the body their flow was built
    /// for, whatever the page's width, as their tracks were sized in it.
    pub(super) fn cell_page(&self) -> PageRequest<'a> {
        let page = self.page;
        PageRequest {
            full: page.full,
            width: self.body,
            limits: page.limits,
            outer_right: page.outer_right,
            ..PageRequest::new(page.flow, page.caches, page.region, self.body)
        }
    }

    /// The regions the cells of `band` are laid out in: one for them all
    /// ([`Self::cell_page`]). The areas of a slide start as a page does,
    /// without the spaces and leading before their first line (D-1977-1);
    /// on a page with a baseline grid, each has a region of its own, whose
    /// lines stand on the page's grid as it runs from the area's top (SPEC
    /// §7.3, §11.3).
    pub(super) fn band_pages(&self, band: &Band) -> Vec<PageRequest<'a>> {
        let page = || PageRequest {
            row_breaks: self.page.row_breaks && band.breakable,
            ..self.cell_page()
        };
        let Some((_, areas)) = band.areas.as_ref() else {
            return vec![page()];
        };
        let area_page = || PageRequest {
            drops_start: true,
            ..page()
        };
        let Some(grid) = self.page.grid else {
            return vec![area_page()];
        };
        areas
            .areas
            .iter()
            .map(|area| PageRequest {
                area_grid: Some(grid.below(area.rect.origin.y)),
                ..area_page()
            })
            .collect()
    }

    /// Adds the parts of band `band`, leaf `k` of the flow, from where its
    /// cells stand, `starts`, or from its top: the first part after
    /// `before`, the others after a break inside the band, which costs
    /// what each cell's break costs, plus [`UNBREAKABLE`] without
    /// `row-breakable: true`. A header band set again, `repeat`, is one
    /// part.
    fn read_band(
        &mut self,
        k: usize,
        band: &Arc<Band>,
        starts: Option<EcoVec<CellAt>>,
        before: Boundary,
        repeat: bool,
    ) {
        let known = (self.page.known).filter(|_| self.main && starts.is_none());
        let Some(known) = known.filter(|_| band.areas.is_none()) else {
            return self.make_band(k, band, starts, before, repeat);
        };
        let first = self.leaves.len();
        let mut read = BandRead::new(band, repeat, self.page, self.body);
        let same = |all: &Vec<BandRead>| {
            let made = all.iter().find(|made| made.same(&read))?;
            Some(made.parts.clone())
        };
        let made = known.bands.borrow().get(&k).and_then(same);
        if let Some(parts) = made {
            self.leaves.extend(parts);
            for part in &mut self.leaves[first..] {
                if let Some(piece) = &mut part.piece {
                    piece.read = first;
                }
            }
            if let Some(part) = self.leaves.get_mut(first) {
                part.before = before;
            }
            return;
        }
        self.make_band(k, band, starts, before, repeat);
        read.parts = self.leaves[first..].to_vec();
        known.bands.borrow_mut().entry(k).or_default().push(read);
    }

    /// Reads a band for [`Self::read_band`].
    fn make_band(
        &mut self,
        k: usize,
        band: &Arc<Band>,
        starts: Option<EcoVec<CellAt>>,
        before: Boundary,
        repeat: bool,
    ) {
        let fresh = starts.is_none();
        let mut starts = starts.unwrap_or_else(|| {
            band.cells
                .iter()
                .map(|c| CellAt {
                    state: State::START,
                    wait: c.top,
                })
                .collect()
        });
        let pages = self.band_pages(band);
        let mut runs: Vec<Run<'_>> = band
            .cells
            .iter()
            .zip(&starts)
            .enumerate()
            .map(|(c, (cell, at))| {
                Run::new(
                    pages.get(c).unwrap_or(&pages[0]),
                    &cell.flow,
                    at.state.clone(),
                    false,
                )
            })
            .collect();
        // How tall each cell is through each of its leaves, from the top
        // of the read. In the rest of a band, a cell of a later row that has
        // not started stands below what is left of the cells above it.
        let mut heights: Vec<Vec<Abs>> = vec![Vec::new(); runs.len()];
        let mut order: Vec<usize> = (0..runs.len()).collect();
        order.sort_by(|&a, &b| {
            let top = |c: usize| band.cells[c].top.to_pt();
            top(a).total_cmp(&top(b))
        });
        // How far the rows are lowered for that, and the rows below them.
        let mut lowered = Abs::zero();
        for c in order {
            if !fresh && starts[c].state == State::START {
                let at = starts[c].wait + lowered;
                let above = (band.cells.iter().zip(&heights))
                    .filter(|(above, _)| above.above(&band.cells[c]))
                    .filter_map(|(_, h)| h.last().copied())
                    .fold(at, Abs::max);
                lowered += above - at;
                if above > starts[c].wait {
                    starts.make_mut()[c].wait = above;
                }
            }
            heights[c] = starts[c].wait_heights(&mut runs[c]);
        }
        let floor = if fresh { band.height } else { Abs::zero() };
        // The areas of a slide take no room in its flow (SPEC §11.3,
        // D-1640-1); [`align_areas`] places their content once the page's
        // notes have theirs.
        let full = if band.areas.is_some() {
            floor
        } else {
            heights
                .iter()
                .filter_map(|h| h.last().copied())
                .fold(floor, Abs::max)
        };
        // With `grid-snap: rows`, a row is whole lines of the body's grid
        // tall (SPEC §7.4): what is left of one broken across pages too.
        let full = match self.page.grid.filter(|_| self.main && band.rows) {
            Some(grid) => grid.whole(full),
            None => full,
        };
        // The rest of one over the lines of a space starts on a line, and
        // ends as far below one as the band in the flow (SPEC §6.3).
        let item = &self.flow.items[k];
        let full = match item.over_lines().filter(|_| !fresh) {
            Some((top, step)) => {
                let foot = past_line(top + band.height, step);
                whole_lines(full - foot, step) + foot
            }
            None => full,
        };
        // A cell whose grid continues sets its header bands again, and the
        // band's first part takes the leaf after them, as a page does
        // (SPEC §7.4): a part that ended among or right after them would
        // leave the cell where it started, and every page would repeat
        // them (#833). A cell's run always holds the band after its
        // headers. The part that ends at a page break a cell asks for
        // (below) is as tall as that too.
        let least = runs
            .iter()
            .zip(&heights)
            .filter(|(run, _)| run.fixed > 0)
            .filter_map(|(run, h)| h.get(run.fixed).copied())
            .fold(Abs::zero(), Abs::max);
        // Where each cell asks for a page break inside it (#593): the parts
        // through the one that ends the page keep nothing of the cell past
        // it, even after a leaf that adds no height.
        // And a column break, in a layout container's region (#1185).
        let columns = self.page.column_breaks;
        let breaks = band.breakable && self.page.row_breaks && !repeat;
        let mut forced: Vec<Option<usize>> = if breaks {
            runs.iter()
                .zip(&heights)
                .map(|(run, h)| {
                    (1..h.len()).find(|&m| {
                        let b = run.boundary(m);
                        b.forced || b.column && columns
                    })
                })
                .collect()
        } else {
            vec![None; runs.len()]
        };
        // A cell of a row below such a cell, which a spanning cell joins to
        // it, waits for the rest of it on the next page.
        let waits: Vec<bool> = (band.cells.iter())
            .map(|cell| {
                (band.cells.iter().zip(&forced)).any(|(above, m)| m.is_some() && above.above(cell))
            })
            .collect();
        for (m, _) in forced.iter_mut().zip(&waits).filter(|(_, waits)| **waits) {
            *m = Some(0);
        }
        // Where the first of them stands, below which the rows after it keep
        // their places.
        let waiting = (starts.iter().zip(&waits))
            .filter(|(_, waits)| **waits)
            .map(|(at, _)| at.wait)
            .reduce(Abs::min)
            .unwrap_or_default();
        // The other cells go on beside such a break as far as the page has
        // room, to their ends or their own breaks (D-1206-1): the part that
        // ends the page there is as tall as the tallest cell is by then.
        let end = forced.iter().any(Option::is_some).then(|| {
            forced
                .iter()
                .zip(&heights)
                .filter_map(|(m, h)| match *m {
                    Some(m) => m.checked_sub(1).map(|last| h[last]),
                    None => h.last().copied(),
                })
                .fold(least, Abs::max)
        });
        // Where the band may break: at the foot of a leaf. Through `end`,
        // only of those that a part before it may hold, or a part would be
        // taller than what stands in it.
        let mut cuts: Vec<Abs> = if repeat || band.areas.is_some() {
            Vec::new()
        } else {
            let past = |c: Abs| end.is_none_or(|end| c.to_pt() > end.to_pt() + EPSILON);
            heights
                .iter()
                .zip(&forced)
                .flat_map(|(h, m)| {
                    let m = m.unwrap_or(h.len());
                    (h.iter().enumerate())
                        .filter(move |(i, c)| *i < m || past(**c))
                        .map(|(_, c)| *c)
                })
                .filter(|&c| c.to_pt() > EPSILON && c.to_pt() < full.to_pt() - EPSILON)
                .filter(|&c| c.to_pt() >= least.to_pt() - EPSILON)
                .collect()
        };
        cuts.extend(end);
        cuts.push(full);
        cuts.sort_by(|a, b| a.to_pt().total_cmp(&b.to_pt()));
        cuts.dedup_by(|a, b| (a.to_pt() - b.to_pt()).abs() <= EPSILON);
        let stop = end.and_then(|end| {
            cuts.iter()
                .position(|&c| c.to_pt() >= end.to_pt() - EPSILON)
        });
        // The band's last part keeps every leaf, so the part that ends the
        // page is never the last, even where it is as tall as the band.
        if stop.is_some_and(|stop| stop + 1 == cuts.len()) {
            cuts.push(full);
        }

        let item = &self.flow.items[k];
        let read = self.leaves.len();
        let total: EcoVec<usize> = heights.iter().map(Vec::len).collect();
        let mut at: Vec<CellAt> = starts.iter().cloned().collect();
        let mut kept_before: Vec<usize> = vec![0; heights.len()];
        let mut from = Abs::zero();
        let mut before = Some(before);
        let mut tear = Tear::default();
        for (index, &cut) in cuts.iter().enumerate() {
            let last = index + 1 == cuts.len();
            let kept: EcoVec<usize> = heights
                .iter()
                .enumerate()
                .map(|(c, h)| {
                    let all = if last {
                        h.len()
                    } else {
                        h.partition_point(|&y| y.to_pt() <= cut.to_pt() + EPSILON)
                    };
                    match forced[c] {
                        Some(m) if stop.is_some_and(|stop| index <= stop) => all.min(m),
                        _ => all,
                    }
                })
                .collect();
            let mut lines = EcoVec::new();
            let mut reported = Reports::default();
            if !repeat {
                for (c, run) in runs.iter().enumerate() {
                    for leaf in &run.leaves[kept_before[c]..kept[c]] {
                        if let Some(laid) = &leaf.container {
                            reported.add(&laid.reported);
                        }
                        if let Some((_, line)) = &leaf.line {
                            lines.push(CellLine {
                                path: EcoVec::from([(c, leaf.item)]),
                                line: Some(*line),
                            });
                        } else if leaf.object.as_ref().is_some_and(|o| !o.notes.is_empty()) {
                            lines.push(CellLine {
                                path: EcoVec::from([(c, leaf.item)]),
                                line: None,
                            });
                        } else if let Some(inner) = leaf.piece.as_ref().filter(|p| !p.repeat) {
                            reported.add(&inner.reported);
                            for nested in &inner.lines {
                                let mut path = EcoVec::from([(c, leaf.item)]);
                                path.extend(nested.path.iter().copied());
                                lines.push(CellLine {
                                    path,
                                    line: nested.line,
                                });
                            }
                        }
                    }
                }
            } else {
                for leaf in runs.iter().flat_map(|run| &run.leaves) {
                    if let Some(laid) = &leaf.container {
                        reported.add_again(&laid.reported);
                    }
                    if let Some(inner) = &leaf.piece {
                        reported.add_again(&inner.reported);
                    }
                }
            }
            let boundary = before.take().unwrap_or_default();
            self.leaves.push(Placed {
                before: boundary,
                item: k,
                line: None,
                object: None,
                rebroken: false,
                container: None,
                blocked: None,
                shift: Abs::zero(),
                piece: Some(Piece {
                    band: band.clone(),
                    starts: starts.clone(),
                    fresh,
                    first: fresh && index == 0,
                    ends: last,
                    read,
                    from,
                    to: cut,
                    kept: kept.clone(),
                    total: total.clone(),
                    at: at.iter().cloned().collect(),
                    tear,
                    repeat,
                    lines,
                    reported,
                }),
            });
            if last {
                break;
            }
            // What a break after this part costs, and where each cell
            // continues.
            let mut next = Boundary::default();
            if !band.breakable {
                next.penalty += UNBREAKABLE;
                next.constraints.push(Constraint::UnbreakableRow(band.span));
            }
            // The line that closes the grid's template keeps with a whole
            // line of the band (D-1939-1).
            let held = |c: usize| forced[c] == Some(kept[c]) && stop.is_some_and(|s| index <= s);
            tear = Tear::of(&runs, &heights, &kept, cut, fresh, held);
            if item.closed && (tear.parts || tear.empty) {
                next.penalty += CLOSING;
                next.constraints.push(Constraint::ClosingLine(band.span));
            } else if tear.apart {
                // A number keeps with the text beside it (D-1206-2).
                next.penalty += KEEP;
                next.constraints.push(Constraint::FirstLines(band.span));
            }
            next.penalty += item.inside.penalty;
            next.spreads += item.inside.spreads;
            next.soft += item.inside.soft;
            next.constraints
                .extend(item.inside.constraints.iter().copied());
            for fewest in &item.fewest {
                fewest.in_band(band.height, full - cut, &mut next);
            }
            for (c, run) in runs.iter().enumerate() {
                let start = &starts[c];
                let m = kept[c];
                at[c] = if m == 0 {
                    CellAt {
                        state: start.state.clone(),
                        // Those that wait start right below what is left
                        // of the cells above them, where that is read, or
                        // of the height the grid gives their rows.
                        wait: if waits[c] && stop.is_some_and(|s| index <= s) {
                            start.wait - waiting + (waiting - cut).max(Abs::zero())
                        } else {
                            (start.wait - cut).max(Abs::zero())
                        },
                    }
                } else {
                    if m < total[c] {
                        let b = run.boundary(m);
                        // A cell that waits at its own page break costs
                        // nothing there: the break is made wherever the
                        // band breaks.
                        if !held(c) {
                            next.penalty += b.penalty;
                            next.spreads += b.spreads;
                            next.soft += b.soft;
                            next.constraints.extend(b.constraints.iter().copied());
                        }
                        // A page break a block inside a cell asks for
                        // breaks the row, where it may break (#593), once
                        // the other cells have ended too (D-1206-1);
                        // `layout_page` reports one it may not.
                        let ends = stop == Some(index);
                        if b.forced && ends {
                            next.forced = true;
                            next.parity = next.parity.or(b.parity);
                        }
                        if b.column && columns && ends {
                            next.column = true;
                        }
                    }
                    CellAt {
                        state: run.state_at(m, &start.state),
                        wait: Abs::zero(),
                    }
                };
            }
            before = Some(next);
            kept_before = kept.into_iter().collect();
            from = cut;
        }
    }

    /// Whether leaf `i`, not read yet, is a layout container's.
    fn container_next(&self, i: usize) -> bool {
        self.leaves.len() <= i
            && self
                .flow
                .items
                .get(self.next)
                .is_some_and(|item| matches!(item.leaf, Leaf::Container(_)))
    }

    /// Whether it reads the body's flow.
    pub(in crate::layout) fn is_main(&self) -> bool {
        self.main
    }

    /// Whether a note anchored in the body is set in the page's margin
    /// column rather than at its foot (SPEC §7.6).
    pub(in crate::layout) fn in_margin(&self, note: &Note) -> bool {
        self.main
            && note
                .margin
                .zip(self.page.margin)
                .is_some_and(|(rules, width)| width >= rules.min_width)
    }

    /// Lays out again layout container leaf `k`, the last read, where its
    /// region starts `top` below the top of the body rather than where it
    /// was laid out, below a float it clears or the document's first
    /// floats: so that its child flow's lines land on the page's grid
    /// (SPEC §7.3).
    pub(super) fn regrid(&mut self, k: usize, top: Abs) {
        if !self.main
            || self.page.grid.is_none()
            || self.leaves.len() != k + 1
            || self.leaves[k].container.is_none() && self.leaves[k].blocked.is_none()
            || (top - self.container_top).to_pt().abs() <= EPSILON
        {
            return;
        }
        // The space before it as the container is read: a float it clears
        // adds to it (`clear`), and so does not count again.
        let before = &self.leaves[k].before;
        let old = self.container_top - self.at;
        let new = if k == 0 && !self.first {
            before.walk(Walk::Top, |_, _| {}) + self.lead
        } else {
            before.gap()
        };
        let moved = top - self.container_top;
        self.at = top - new;
        let room = self.room - moved + (new - old);
        self.relay(k, room);
    }

    /// Lays out again layout container leaf `k`, the last read, in `room`
    /// (SPEC §3.3): from where it starts on the page.
    pub(super) fn relay(&mut self, k: usize, room: Abs) {
        let before = self.leaves[k].before.clone();
        let item = self.leaves[k].item;
        for leaf in &self.leaves[k..] {
            match &leaf.container {
                Some(laid) => self.dropped.push((leaf.item, laid.read)),
                None => {
                    if let Some(read) = leaf.blocked {
                        self.dropped.push((leaf.item, Some(read)));
                    }
                }
            }
        }
        self.leaves.truncate(k);
        self.broken = None;
        self.next = item + 1;
        self.room = room;
        let resume = (k == 0)
            .then(|| self.page.state.container.clone())
            .flatten();
        self.read_container(item, resume.as_ref(), before);
        if k == 0 {
            self.lower_first();
        }
    }

    /// Lowers the first leaf by what it stands below a line of the space it
    /// lies over ([`Self::lead`]).
    fn lower_first(&mut self) {
        if let Some(first) = self.leaves.first_mut() {
            first.shift += self.lead;
        }
    }

    /// Whether a layout container broke on the page: the run reads no leaf
    /// after it.
    pub(in crate::layout) fn broken(&self) -> bool {
        self.broken.is_some()
    }

    /// The next leaf of the flow the run reads.
    pub(in crate::layout) fn next(&self) -> usize {
        self.next
    }

    /// Leaf `i`, if the flow has it.
    pub(in crate::layout) fn get(&mut self, i: usize) -> Option<&Placed> {
        let flow = self.flow;
        while self.leaves.len() <= i && self.next < flow.items.len() {
            self.read(self.next, self.page.width, 0);
            self.next += 1;
        }
        self.leaves.get(i)
    }

    /// The boundary before leaf `i`, or after the last for the leaf past
    /// it, once [`Run::get`] has read it.
    pub(in crate::layout) fn boundary(&self, i: usize) -> &Boundary {
        if let Some(leaf) = self.leaves.get(i) {
            return &leaf.before;
        }
        if i == self.leaves.len() {
            // After a layout container that broke, the flow goes on in the
            // next region, and nothing ends here; before a leaf not read
            // yet, the boundary is the one before its item, as reading it
            // would give.
            if self.broken.is_some() {
                return &self.none;
            }
            if let Some(item) = self.flow.items.get(self.next) {
                return &item.before;
            }
        }
        &self.flow.end
    }

    /// Where the flow continues after its first `end` leaves read, for a
    /// run that started at `from`: the leaf of the flow and the line of its
    /// paragraph, with the width the paragraph was broken at when that is
    /// inside it; or the end of the flow.
    pub(in crate::layout) fn state_at(&self, end: usize, from: &State) -> State {
        let state = self.position_at(end, from);
        let sets = self.sets_at(end, state.item);
        State { sets, ..state }
    }

    /// How tall the parts of layout containers over the lines of a space
    /// are through the first `end` leaves read, on this page and those
    /// before it, for the blank lines of the space that leaf `next` of the
    /// flow or one after it holds ([`State::sets`]).
    fn sets_at(&self, end: usize, next: usize) -> EcoVec<(usize, Abs)> {
        let Some(item) = self.flow.items.get(next).filter(|_| self.main) else {
            return EcoVec::new();
        };
        let space = |stack: &EcoVec<(Arc<BlockBox>, Location)>| {
            stack.iter().find(|(b, _)| b.lines().is_some()).map(|s| s.1)
        };
        let Some(open) = space(&item.stack) else {
            return EcoVec::new();
        };
        let mut sets = self.sets.clone();
        for placed in self.leaves.iter().take(end) {
            let over = matches!(&self.flow.items[placed.item].leaf,
                Leaf::Container(leaf) if leaf.over.is_some());
            if let Some(laid) = placed.container.as_ref().filter(|_| over) {
                let height = laid.fragment.size.height;
                match sets.iter_mut().find(|(at, _)| *at == placed.item) {
                    Some((_, sum)) => *sum += height,
                    None => sets.push((placed.item, height)),
                }
            }
        }
        sets.into_iter()
            .filter(|(at, _)| space(&self.flow.items[*at].stack) == Some(open))
            .map(|(at, height)| (next - at, height))
            .collect()
    }

    /// Whether leaf `k` read is a layout container that goes on on the next
    /// page.
    fn breaks_in(&self, k: usize) -> bool {
        self.broken.as_ref().is_some_and(|(at, _)| *at == k)
    }

    /// [`Self::state_at`] without the heights of the containers before it.
    fn position_at(&self, end: usize, from: &State) -> State {
        if let Some((at, resume)) = &self.broken
            && end == at + 1
        {
            return State {
                item: self.leaves[*at].item,
                container: Some(resume.clone()),
                ..State::START
            };
        }
        match self.leaves.get(end) {
            Some(Placed {
                item,
                piece: Some(piece),
                ..
            }) => State {
                item: *item,
                band: if piece.starts() {
                    EcoVec::new()
                } else {
                    piece.at.clone()
                },
                // The width of the band, which goes on at it.
                width: match &self.flow.items[*item].leaf {
                    Leaf::Band(band) if !band.others.is_empty() && !piece.starts() => {
                        piece.band.width
                    }
                    _ => Abs::zero(),
                },
                ..State::START
            },
            Some(leaf) => {
                let line = leaf.line.as_ref().map_or(0, |(_, line)| *line);
                let (start, width) = if line == 0 {
                    (0, Abs::zero())
                } else if leaf.item == from.item && from.line > 0 {
                    self.inside
                } else {
                    // The paragraph keeps its extent, and the width its
                    // block has on this page, on the next (#1649).
                    let stack = self.flow.items[leaf.item].stack.iter().map(|(b, _)| b);
                    let reach = if self.main {
                        self.page.reach(stack).0
                    } else {
                        Reach::default()
                    };
                    (0, self.body + self.placing(leaf.item, reach).dw())
                };
                // A paragraph wrapped around a float keeps the breaks of its
                // lines in their slots (SPEC §7.7).
                let slots = match &leaf.line {
                    Some((info, line)) if *line > 0 => info.line_slots.clone(),
                    _ => EcoVec::new(),
                };
                State {
                    item: leaf.item,
                    line,
                    width,
                    start,
                    band: EcoVec::new(),
                    container: None,
                    slots,
                    sets: EcoVec::new(),
                }
            }
            None => State::end(self.flow.items.len()),
        }
    }

    /// Puts the mark of a continued footnote before the leaves read, on a
    /// line of its own (SPEC §7.8). It stands in the blocks the first leaf
    /// is in, but before a table or a display that goes on or starts
    /// there: neither holds text of its own, so the mark is outside its
    /// box and its structure element (D-2001-1).
    pub(in crate::layout) fn prepend(&mut self, mark: &Arc<ParagraphInfo>) {
        let Some(item) = self.leaves.first().map(|first| first.item) else {
            return;
        };
        // It stands where the note's first paragraph does, whose slot it has,
        // whatever block the note goes on in.
        let first = self
            .flow
            .items
            .iter()
            .position(|item| matches!(item.leaf, Leaf::Paragraph(_)));
        let at = self.placing(first.unwrap_or(item), Reach::default());
        let width = self.body + at.dw();
        let mark = mark.at_width(self.body, width, self.page.caches).0;
        let mark = shifted(mark, -at.dx());
        let Some(first) = self.leaves.first_mut() else {
            return;
        };
        let mut before = std::mem::take(&mut first.before);
        first.before.parts.push(Part::Lead(mark.leading));
        let flow = &self.flow.items[item];
        // The ruled and blank lines of a block of text are not such a leaf.
        self.mark_before = !flow.stack.is_empty()
            && match &flow.leaf {
                Leaf::Band(_) => true,
                Leaf::Box(object) => object.display.is_some(),
                _ => false,
            };
        // Where the block starts on this page, it starts after the mark.
        if self.mark_before
            && let Some(open) = (before.parts.iter()).rposition(|p| matches!(p, Part::Open(..)))
        {
            first
                .before
                .parts
                .extend(before.parts[open..].iter().cloned());
            before.parts.truncate(open);
        }
        self.leaves.insert(
            0,
            Placed {
                before,
                item,
                line: Some((mark, 0)),
                object: None,
                rebroken: false,
                piece: None,
                container: None,
                blocked: None,
                shift: Abs::zero(),
            },
        );
    }

    /// How far leaf `k` of the flow reaches past the body on the page
    /// (SPEC §7.1), noting the blocks it is in that ask for a margin
    /// column the page does not have. Only the body's flow reaches into
    /// the margin: footnotes keep the body's width.
    pub(super) fn reach(&mut self, k: usize) -> Reach {
        if !self.main {
            return Reach::default();
        }
        let (reach, missing) = self
            .page
            .reach(self.flow.items[k].stack.iter().map(|(b, _)| b));
        if let Some(span) = missing
            && !self.unextended.iter().any(|(_, s)| *s == span)
        {
            self.unextended.push((self.leaves.len(), span));
        }
        reach
    }

    /// How the page places the content of the innermost block of leaf `k`
    /// of the flow against where the flow put it, its blocks reaching
    /// `reach` into the margin column: moved and widened with the region
    /// and the margin column, and placed again where `width` sizes it
    /// (#1649).
    fn placing(&self, k: usize, reach: Reach) -> Placing {
        self.placed(k, reach).1
    }

    /// [`Self::placing`], with that block as it stands on the page.
    fn placed(&self, k: usize, reach: Reach) -> (Option<Arc<BlockBox>>, Placing) {
        let page = self.page;
        let covers = |b: &BlockBox| !reach.is_zero() && page.covers(b);
        let stack = self.flow.items[k].stack.iter().map(|(b, _)| b);
        Placing::of(stack, page.width - self.body, reach, covers)
    }

    /// Adds the leaves of leaf `k` of the flow, from line `from` of its
    /// paragraph broken in a region `width` wide: the page's width, or for
    /// a paragraph that continues from the page before, the width it was
    /// broken at, its blocks' reach into the margin included.
    fn read(&mut self, k: usize, width: Abs, from: usize) {
        let reach = self.reach(k);
        let page = self.page;
        let item = &self.flow.items[k];
        let at = self.placing(k, reach);
        let own = self.body + at.dw();
        let width = if from == 0 { own } else { width };
        let shift = at.dx();
        // Where the region is to be taller, by a space or a line (SPEC
        // §3.3).
        let taller = page.taller.filter(|_| self.main);
        let spaced = match taller {
            Some(Taller::Space(at, by)) if at == k && from == 0 => Some(item.before.spaced(by)),
            _ => None,
        };
        let start = spaced.as_ref().unwrap_or(&item.before);
        let empty = |before: &Boundary| Placed {
            before: before.clone(),
            item: k,
            line: None,
            object: None,
            rebroken: false,
            piece: None,
            container: None,
            blocked: None,
            shift: Abs::zero(),
        };
        match &item.leaf {
            Leaf::Empty => self.leaves.push(empty(start)),
            Leaf::Band(band) => {
                let before = start.clone();
                let band = self.band_at(k, &State::START).unwrap_or(band);
                self.read_band(k, band, None, before, false);
            }
            Leaf::Container(_) => {
                let before = start.clone();
                self.read_container(k, None, before);
            }
            Leaf::Box(object) if object.spare.is_some() => {
                let object = self.spare(k, object);
                self.leaves.push(Placed {
                    object: Some(object),
                    ..empty(start)
                });
            }
            Leaf::Box(object) => {
                let body = self.body;
                self.leaves.push(Placed {
                    object: Some(BlockObject::at_width(object, body, width)),
                    ..empty(start)
                });
            }
            Leaf::Paragraph(info) => {
                let body = self.body;
                let mut first = from;
                // A paragraph wrapped on the page before keeps its breaks.
                let (paragraph, rebroken) = if from > 0 && !self.resume.is_empty() {
                    // Its lines on this page keep their widths, and so their
                    // breaks, but stand at the paragraph's own start: the
                    // floats they wrapped around are on the page before.
                    let slots: Vec<LineSlot> = std::mem::take(&mut self.resume)
                        .iter()
                        .enumerate()
                        .map(|(line, slot)| {
                            if line >= from {
                                LineSlot {
                                    offset: info.slot.offset,
                                    ..*slot
                                }
                            } else {
                                *slot
                            }
                        })
                        .collect();
                    (info.with_slots(&slots, page.caches), true)
                } else if let Some((rest, line)) = self.rest(info, from, own) {
                    first = line;
                    (shifted(rest, -shift), true)
                } else if taller == Some(Taller::Paragraph(k)) {
                    let paragraph = info.looser_at(body, width, page.caches);
                    (shifted(paragraph, -shift), true)
                } else {
                    let (paragraph, rebroken) = info.at_width(body, width, page.caches);
                    (shifted(paragraph, -shift), rebroken)
                };
                // A paragraph whose objects the test hook sized was broken
                // again with them, so its lines are not those that `lines`
                // reported.
                // The lines of a paragraph in a block that asks for an
                // extent are the page's to report, at the width it sets
                // them in (SPEC §7.1).
                let rebroken = rebroken
                    || paragraph.hooked
                    || (self.main && item.stack.iter().any(|(b, _)| b.extend != Extend::None));
                if paragraph.layout.lines.is_empty() {
                    self.leaves.push(empty(start));
                    return;
                }
                for line in first..paragraph.layout.lines.len() {
                    let before = if line == 0 && from > 0 {
                        // The rest of a paragraph, inside its blocks.
                        Boundary {
                            parts: EcoVec::from([Part::Lead(paragraph.leading)]),
                            ..Boundary::default()
                        }
                    } else if line == 0 {
                        start.clone()
                    } else {
                        item.between(&paragraph, line)
                    };
                    self.leaves.push(Placed {
                        before,
                        item: k,
                        line: Some((paragraph.clone(), line)),
                        object: None,
                        rebroken,
                        piece: None,
                        container: None,
                        blocked: None,
                        shift: Abs::zero(),
                    });
                }
            }
        }
    }

    /// The rest of paragraph `info` of a footnote that continues from the
    /// page before at line `from` of its lines there, set `width` wide here,
    /// with the first of its lines on this page: broken again from the
    /// character that page ended before where the width is another one, or
    /// as it was broken again on an earlier page (SPEC §7.8, D-1967-1).
    /// `None` where the lines are those of the whole paragraph at one width.
    fn rest(
        &mut self,
        info: &Arc<ParagraphInfo>,
        from: usize,
        width: Abs,
    ) -> Option<(Arc<ParagraphInfo>, usize)> {
        // The body's paragraphs keep the breaks they start with (§7.1), and
        // so do those of cells, whose width never changes.
        if self.main || from == 0 {
            return None;
        }
        let (body, caches) = (self.body, self.page.caches);
        let (start, before) = self.inside;
        if start == 0 && before == width {
            return None;
        }
        let there = match start {
            0 => info.at_width(body, before, caches).0,
            _ => info.rest_at(start, body, before, caches),
        };
        let line = there.layout.lines.get(from)?;
        if before == width {
            return Some((there, from));
        }
        let start = line.range.start;
        self.inside = (start, width);
        Some((info.rest_at(start, body, width, caches), 0))
    }

    /// Blank line `object` of a space, leaf `k` of the flow, as tall as
    /// what lies over the space leaves it on this page (SPEC §6.3).
    fn spare(&self, k: usize, object: &Arc<BlockObject>) -> Arc<BlockObject> {
        let Some(spare) = &object.spare else {
            return object.clone();
        };
        let page = self.page;
        let content = spare.of.height(|back, leaf, blocks| {
            // As the page places its blocks ([`Self::placing`]).
            let reach = match self.main {
                true => page.reach(blocks.iter()).0,
                false => Reach::default(),
            };
            let covers = |b: &BlockBox| !reach.is_zero() && page.covers(b);
            let placing = Placing::of(blocks, page.width - self.body, reach, covers).1;
            let width = self.body + placing.dw();
            match leaf {
                Leaf::Paragraph(info) => {
                    let info = info.at_width(self.body, width, page.caches).0;
                    leaf_height(&Leaf::Paragraph(info))
                }
                Leaf::Box(object) if object.spare.is_some() => {
                    let item = (k - spare.index).saturating_sub(back);
                    self.spare(item, object).size.height
                }
                Leaf::Box(object) => BlockObject::at_width(object, self.body, width).size.height,
                Leaf::Container(leaf) => {
                    // As tall as its parts on this page and those before.
                    let item = (k - spare.index).saturating_sub(back);
                    let before = self.sets.iter().find(|(at, _)| *at == item);
                    let before = before.map(|(_, height)| *height);
                    let placed = self.leaves.iter().rfind(|leaf| leaf.item == item);
                    let placed = placed.and_then(|leaf| leaf.container.as_ref());
                    let here = placed
                        .filter(|laid| before.is_some() || laid.from == State::START)
                        .map(|laid| laid.fragment.size.height);
                    let parts = match (before, here) {
                        (Some(before), Some(here)) => Some(before + here),
                        (before, here) => before.or(here),
                    };
                    parts.unwrap_or_else(|| {
                        let width = (leaf.width + placing.dw()).max(Abs::zero());
                        let laid =
                            lay_alone(leaf, page.caches, width, self.main, false, None, Abs::inf());
                        laid.fragment.size.height
                    })
                }
                leaf => leaf_height(leaf),
            }
        });
        let height = spare.height(content);
        if height == object.size.height {
            return object.clone();
        }
        Arc::new(BlockObject {
            size: Size::new(object.size.width, height),
            ..(**object).clone()
        })
    }

    /// Wraps leaf `i`, whose top stands `top` below the top of the body,
    /// around the `wrap` floats placed on the page (SPEC §7.7): the first
    /// line of a paragraph that meets one breaks the paragraph again with
    /// the free part of each line beside them, as its lines stand at their
    /// spacing; a leaf that clears them, or a paragraph whose first line
    /// would be narrower than their `wrap-min-line`, moves below them.
    /// Returns how far it moved down.
    ///
    /// With `again`, for a paragraph that wraps around floats already, once
    /// more has joined them.
    pub(super) fn wrap(
        &mut self,
        i: usize,
        top: Abs,
        exclusions: &[Exclusion],
        again: bool,
    ) -> Abs {
        if !self.main || exclusions.is_empty() {
            return Abs::zero();
        }
        let Some(leaf) = self.leaves.get(i) else {
            return Abs::zero();
        };
        let item = leaf.item;
        // A block that reaches into the margin column clears the floats
        // and margin figures beside the text, whose place it would take
        // (SPEC §7.1, §7.6).
        let reaches = self.main
            && !self
                .page
                .reach(self.flow.items[item].stack.iter().map(|(b, _)| b))
                .0
                .is_zero();
        let clears = self.flow.items[item].clears || reaches;
        let info = match &leaf.line {
            Some((info, 0)) if !clears => {
                if !again && !info.line_slots.is_empty() {
                    return Abs::zero();
                }
                info.clone()
            }
            Some(_) if !clears => return Abs::zero(),
            // Only a leaf's first line moves; the rest follow it.
            Some((_, line)) if *line > 0 => return Abs::zero(),
            // A table, display or container with `wrap-clear: none` is set
            // where it stands, beside the floats.
            _ if !clears => return Abs::zero(),
            _ => {
                let height = leaf.height();
                if height == Abs::zero() {
                    return Abs::zero();
                }
                return self.clear(i, below(exclusions, top, top + height) - top);
            }
        };
        let extent = |layout: &ParagraphLayout, n: usize| line_extent(layout, info.leading, n);
        if info.layout.lines.is_empty() {
            return Abs::zero();
        }
        let foot = exclusions
            .iter()
            .map(|e| e.bottom)
            .fold(Abs::zero(), Abs::max);
        let mut layout = info.layout.clone();
        let mut wrapped: Option<Arc<ParagraphInfo>> = None;
        // The lines stand at the spacing of the lines before them, so a
        // break with taller lines places them again: a few times at most.
        for _ in 0..4 {
            let mut slots = Vec::new();
            let mut n = 0;
            loop {
                let (from, to) = extent(&layout, n);
                if top + from >= foot || n >= MAX_WRAPPED_LINES {
                    slots.push(info.slot);
                    break;
                }
                match free(info.slot, exclusions, top + from, top + to, true) {
                    Some(slot) => slots.push(slot),
                    // The first line does not fit beside them: the
                    // paragraph moves below them.
                    None if n == 0 => {
                        return self.clear(i, below(exclusions, top + from, top + to) - top);
                    }
                    // A later one is set in what is left of its own line,
                    // however narrow.
                    None => slots.push(
                        free(info.slot, exclusions, top + from, top + to, false).unwrap_or(
                            LineSlot {
                                offset: info.slot.offset,
                                width: Abs::zero(),
                            },
                        ),
                    ),
                }
                n += 1;
            }
            if slots.iter().all(|s| *s == info.slot) {
                return Abs::zero();
            }
            let next = info.with_slots(&slots, self.page.caches);
            let moved = (0..slots.len().min(next.layout.lines.len()))
                .any(|n| extent(&next.layout, n) != extent(&layout, n));
            layout = next.layout.clone();
            wrapped = Some(next);
            if !moved {
                break;
            }
        }
        let Some(wrapped) = wrapped else {
            return Abs::zero();
        };
        // Its lines take the place of the paragraph's.
        let end = self.leaves[i..]
            .iter()
            .position(|l| l.item != item)
            .map_or(self.leaves.len(), |n| i + n);
        let before = self.leaves[i].before.clone();
        let flow_item = &self.flow.items[item];
        let lines: Vec<Placed> = (0..wrapped.layout.lines.len())
            .map(|line| Placed {
                before: if line == 0 {
                    before.clone()
                } else {
                    flow_item.between(&wrapped, line)
                },
                item,
                line: Some((wrapped.clone(), line)),
                object: None,
                rebroken: true,
                piece: None,
                container: None,
                blocked: None,
                shift: Abs::zero(),
            })
            .collect();
        self.leaves.splice(i..end, lines);
        Abs::zero()
    }

    /// The lines of the paragraph whose first line is leaf `i`, as they are
    /// before it is broken around the `wrap` floats that stand beside it;
    /// none where it has no such floats.
    fn own_lines(&self, i: usize) -> Vec<Placed> {
        let leaf = &self.leaves[i];
        if !self.main
            || self.flow.items[leaf.item].wraps.is_empty()
            || !matches!(leaf.line, Some((_, 0)))
        {
            return Vec::new();
        }
        (self.leaves[i..].iter())
            .take_while(|l| l.item == leaf.item)
            .cloned()
            .collect()
    }

    /// Sets the lines of the paragraph whose first line is leaf `i` to
    /// `lines`, below what lies before it now.
    fn set_lines(&mut self, i: usize, lines: &[Placed]) {
        let item = self.leaves[i].item;
        let end = (self.leaves[i..].iter())
            .position(|l| l.item != item)
            .map_or(self.leaves.len(), |n| i + n);
        let before = std::mem::take(&mut self.leaves[i].before);
        self.leaves.splice(i..end, lines.iter().cloned());
        self.leaves[i].before = before;
    }

    /// Adds the margin figures with `bleed` anchored at the start of the
    /// paragraph whose first line is leaf `i`, `top` below the top of the
    /// body (SPEC §7.6, D-82-4): each set in the margin column and reaching
    /// into the body, its top level with the top of the paragraph, where it
    /// fits on the page. The text beside the part in the body wraps around
    /// it.
    pub(super) fn bleed(&mut self, i: usize, top: Abs) {
        let Some(column) = self.page.margin.filter(|_| self.main) else {
            return;
        };
        let Some(Placed {
            line: Some((info, 0)),
            ..
        }) = self.leaves.get(i)
        else {
            return;
        };
        let info = info.clone();
        if info.layout.lines.is_empty() {
            return;
        }
        // The text over a space keeps its lines on the space's, as wide as
        // the block (SPEC §6.3), and nothing wraps beside a space without
        // it either: its margin figures stay in the column in both.
        let item = self.leaves[i].item;
        if self.flow.items[item].stack.iter().any(|(b, _)| b.overlay) {
            return;
        }
        // A paragraph in a block that reaches into the margin column has no
        // column beside it to reach from: its margin figures are notes set
        // after the block (SPEC §7.6).
        if !self
            .page
            .reach(self.flow.items[item].stack.iter().map(|(b, _)| b))
            .0
            .is_zero()
        {
            return;
        }
        let before = self.flow.items[item].beside.iter().filter(|b| !b.after);
        let starting = info.notes.iter().filter(|a| a.range.start == 0);
        for note in before.map(|b| &b.note).chain(starting.map(|a| &a.note)) {
            let Some(rules) = note.margin.filter(|m| m.bleed > Abs::zero()) else {
                continue;
            };
            if !self.in_margin(note)
                || self
                    .bleeds
                    .iter()
                    .any(|(_, n, _)| n.location == note.location)
            {
                continue;
            }
            let laid = super::margin::lay(
                note,
                column + self.page.margin_gap + rules.bleed,
                self.page.caches,
                self.page.note_grid,
            );
            let from = top;
            let to = from + laid.height;
            if to > self.page.region.height {
                continue;
            }
            let width = self.page.width;
            let (left, right) = if self.page.margin_right {
                (width - rules.bleed - rules.gap, width)
            } else {
                (Abs::zero(), rules.bleed + rules.gap)
            };
            let exclusion = Exclusion {
                left,
                right,
                top: from,
                bottom: to,
                rules: WrapRules {
                    side: WrapSide::Outer,
                    width: rules.bleed,
                    gap: rules.gap,
                    min_line: width * 0.25,
                    both: false,
                    anchor_line: false,
                    point: AlignPoint::Top,
                },
            };
            self.bleeds.push((i, note.clone(), exclusion));
        }
    }

    /// The spaces the margin figures with `bleed` read so far take from the
    /// text.
    pub(super) fn bleeding(&self) -> impl Iterator<Item = Exclusion> + '_ {
        self.bleeds.iter().map(|(_, _, e)| *e)
    }

    /// Snaps leaf `i`, whose top stands `top` below the top of the body,
    /// to the page's baseline grid (SPEC §7.3), and returns how far it
    /// moved down, or up: a line whose block snaps its lines stands one
    /// line of the grid below the line before it in its paragraph,
    /// whatever its leading, unless it is too tall for that, and the first
    /// line of a paragraph on the next line of the grid; a leaf whose
    /// block snaps as a whole stays, and the line after it snaps, its
    /// excess moved above the block where `grid-snap-align` asks.
    pub(in crate::layout) fn snap(&mut self, i: usize, top: Abs, movable: bool) -> Abs {
        let Some(snapped) = self.snapped(i, top, self.snap_line) else {
            return Abs::zero();
        };
        match snapped {
            Snapped::Line {
                baseline,
                target,
                descent,
            } => {
                self.snap_line = Some((i, target, descent));
                if self.note_first == Some(None) {
                    self.note_first = Some(Some(target));
                }
                let excess = target - baseline;
                let block = self.snap_block.take();
                if excess.to_pt().abs() <= EPSILON {
                    return Abs::zero();
                }
                // What goes above the block that snapped as a whole, where
                // nothing on the page was placed by where the block stood:
                // no `wrap` float and no margin figure that reaches into
                // the body.
                // Nor where it would move a layout container, whose lines
                // were set on the grid where it stands.
                let movable = movable
                    && block.is_none_or(|(first, _)| {
                        self.leaves[first..i].iter().all(|l| l.container.is_none())
                    });
                let above = match block.filter(|_| movable) {
                    Some((_, GridAlign::Above)) => excess.max(Abs::zero()),
                    Some((_, GridAlign::Centre)) => excess.max(Abs::zero()) / 2.0,
                    _ => Abs::zero(),
                };
                if let Some((first, _)) = block.filter(|_| above > Abs::zero()) {
                    self.leaves[first].shift += above;
                    self.snap_moves.push((i, first, above));
                }
                self.leaves[i].shift += excess - above;
                excess
            }
            Snapped::Block(align) => {
                if self.snap_block.is_none() {
                    self.snap_block = Some((i, align));
                }
                self.snap_line = None;
                Abs::zero()
            }
            Snapped::None => {
                self.snap_block = None;
                self.snap_line = None;
                Abs::zero()
            }
        }
    }

    /// Reads the first `len` leaves of an area of a slide, whose flow the
    /// run starts at, and snaps them to its grid, each before the next is
    /// read, so that a layout container's lines land on the grid where it
    /// stands (SPEC §3.3). Returns how tall they are, with what ends after
    /// them: without the spaces and leading at its ends, as a page is
    /// (D-1977-1).
    pub(super) fn snap_area(&mut self, len: usize) -> Abs {
        let mut y = Abs::zero();
        for i in 0..len {
            self.at = y;
            if self.get(i).is_none() {
                break;
            }
            let how = if i == 0 { Walk::Top } else { Walk::Through };
            y += self.leaves[i].before.walk(how, |_, _| {});
            y += self.snap(i, y, true);
            y += self.leaves[i].height();
        }
        y + self.boundary(len).walk(Walk::Bottom, |_, _| {})
    }

    /// How leaf `i`, whose top stands `top` below the top of the body,
    /// meets the page's baseline grid (SPEC §7.3), after the line `prev`
    /// snapped before it, its leaf, baseline and descent; `None` without
    /// a grid. A paragraph that wraps around a float keeps the spacing of
    /// its slots, and snaps as a block.
    fn snapped(&self, i: usize, top: Abs, prev: Option<(usize, Abs, Abs)>) -> Option<Snapped> {
        // A note's run snaps to the grid of notes, the body's to the
        // page's grid; an area's of a slide
        // to the page's from its own top; a cell's to none.
        let grid = match (self.note_grid, self.main) {
            (Some(grid), _) => grid,
            (None, true) => self.page.grid?,
            (None, false) => self.page.area_grid?,
        };
        // A margin note's grid stands from its first baseline.
        let grid = match self.note_first {
            Some(Some(first)) => BaselineGrid {
                step: grid.step,
                offset: Abs::pt(first.to_pt().rem_euclid(grid.step.to_pt())),
            },
            _ => grid,
        };
        let leaf = &self.leaves[i];
        let item = &self.flow.items[leaf.item];
        // Content over a space stands where the space has it, on its lines
        // where it has any: the block snaps as a whole, as the space alone
        // does (SPEC §6.3).
        let over = item.stack.iter().find(|(b, _)| b.overlay);
        if let Some((b, _)) = over {
            return Some(match b.grid_snap {
                GridSnap::None => Snapped::None,
                _ => Snapped::Block(b.grid_align),
            });
        }
        let (mode, align) = item
            .stack
            .last()
            .map_or((GridSnap::Auto, GridAlign::Below), |(b, _)| {
                (b.grid_snap, b.grid_align)
            });
        let line = match (&leaf.line, &leaf.piece, &leaf.container) {
            (Some((info, line)), None, None) if info.line_slots.is_empty() => {
                info.layout.lines.get(*line)
            }
            _ => None,
        };
        // A finer grid snaps the lines of its block (SPEC §7.3); the line
        // after the block snaps to the page's grid again.
        let grid = match mode {
            GridSnap::Fraction(fraction) => grid.fraction(fraction),
            _ => grid,
        };
        let mode = match (mode, line.is_some()) {
            (GridSnap::Auto | GridSnap::Rows | GridSnap::Fraction(_), true) => GridSnap::Lines,
            (GridSnap::Auto | GridSnap::Rows | GridSnap::Lines | GridSnap::Fraction(_), false) => {
                GridSnap::Block
            }
            (mode, _) => mode,
        };
        Some(match (mode, line) {
            (GridSnap::Lines, Some(line)) => {
                let baseline = top + line.ascent;
                // The line after one of its paragraph stands a grid line
                // below it, or the next grid line clear of it.
                let follows = match (&leaf.line, prev) {
                    (Some((_, l)), Some((p, b, d))) if *l > 0 && p + 1 == i => Some((b, d)),
                    _ => None,
                };
                let target = match follows {
                    Some((b, d)) if (d + line.ascent).to_pt() <= grid.step.to_pt() + EPSILON => {
                        b + grid.step
                    }
                    Some((b, d)) => grid.snap(b + d + line.ascent),
                    // A margin note's first line stays level with its
                    // anchor.
                    None if self.note_first == Some(None) => baseline,
                    None => grid.snap(baseline),
                };
                Snapped::Line {
                    baseline,
                    target,
                    descent: line.descent,
                }
            }
            (GridSnap::Block, _) => Snapped::Block(align),
            _ => Snapped::None,
        })
    }

    /// Takes back the space moved above blocks for lines at or after leaf
    /// `end`, where a page ends before them (SPEC §7.3).
    pub(super) fn unsnap_after(&mut self, end: usize) {
        while let Some(&(line, first, by)) = self.snap_moves.last() {
            if line < end {
                break;
            }
            self.snap_moves.pop();
            if first < end {
                self.leaves[first].shift -= by;
            }
        }
    }

    /// Moves leaf `i` down by `by`, below the `wrap` floats it meets.
    fn clear(&mut self, i: usize, by: Abs) -> Abs {
        if by <= Abs::zero() {
            return Abs::zero();
        }
        self.leaves[i].before.parts.push(Part::Solid(by));
        by
    }

    /// The space leaf `i` reserves at the foot of the page.
    fn reserve(&self, i: usize) -> Abs {
        let leaf = &self.leaves[i];
        match (self.page.reserve, &leaf.line) {
            (Some(f), Some((_, line))) if self.main => f(leaf.item, *line),
            _ => Abs::zero(),
        }
    }
}

/// `paragraph` with its lines moved `by` to the left, as a block that
/// reaches past the body's left edge moves its content (SPEC §7.1).
fn shifted(paragraph: Arc<ParagraphInfo>, by: Abs) -> Arc<ParagraphInfo> {
    if by == Abs::zero() {
        return paragraph;
    }
    let shift = |slot: &LineSlot| LineSlot {
        offset: slot.offset - by,
        ..*slot
    };
    Arc::new(ParagraphInfo {
        slot: shift(&paragraph.slot),
        line_slots: paragraph.line_slots.iter().map(shift).collect(),
        ..(*paragraph).clone()
    })
}

/// How a leaf meets the page's baseline grid (SPEC §7.3).
enum Snapped {
    /// A line that snaps: its baseline as its leading puts it, where it
    /// goes, and its descent.
    Line {
        baseline: Abs,
        target: Abs,
        descent: Abs,
    },
    /// A leaf of a block that snaps as a whole, with where its excess
    /// goes.
    Block(GridAlign),
    /// A leaf that does not snap.
    None,
}

/// The top and foot of line `n` of a paragraph broken as `layout`, from the
/// top of its first; lines past its last stand at its last spacing, or
/// `leading` apart.
fn line_extent(layout: &ParagraphLayout, leading: Abs, n: usize) -> (Abs, Abs) {
    let lines = &layout.lines;
    let first = lines[0].baseline - lines[0].ascent;
    let last = lines.len() - 1;
    let line = &lines[n.min(last)];
    let shift = if n <= last {
        Abs::zero()
    } else {
        let pitch = if last > 0 {
            line.baseline - lines[last - 1].baseline
        } else {
            line.ascent + line.descent + leading
        };
        pitch * (n - last) as f64
    };
    (
        line.baseline - line.ascent - first + shift,
        line.baseline + line.descent - first + shift,
    )
}

/// The most lines of a paragraph set beside `wrap` floats.
const MAX_WRAPPED_LINES: usize = 10_000;

/// The free part of a line in `slot`, from `from` to `to` below the top of
/// the body, beside the `wrap` floats that take `exclusions` (SPEC §7.7):
/// the wider side, or `None` where none is left, or, with `least`, where it
/// is narrower than their `wrap-min-line`.
fn free(
    slot: LineSlot,
    exclusions: &[Exclusion],
    from: Abs,
    to: Abs,
    least: bool,
) -> Option<LineSlot> {
    let mut parts = vec![(slot.offset, slot.offset + slot.width)];
    let mut narrowest = Abs::zero();
    for e in exclusions {
        if !(from < e.bottom && to > e.top) {
            continue;
        }
        narrowest = narrowest.max(e.rules.min_line);
        parts = parts
            .into_iter()
            .flat_map(|(a, b)| {
                let mut out = Vec::new();
                if e.left > a {
                    out.push((a, e.left.min(b)));
                }
                if e.right < b {
                    out.push((e.right.max(a), b));
                }
                out
            })
            .filter(|(a, b)| b > a)
            .collect();
    }
    let (a, b) = parts
        .into_iter()
        .fold(None, |best: Option<(Abs, Abs)>, part| match best {
            Some(best) if best.1 - best.0 >= part.1 - part.0 => Some(best),
            _ => Some(part),
        })?;
    (!least || b - a >= narrowest).then_some(LineSlot {
        offset: a,
        width: b - a,
    })
}

/// How far down the body the `wrap` floats that a leaf from `from` to `to`
/// below its top meets end: where it is set clear of them.
fn below(exclusions: &[Exclusion], from: Abs, to: Abs) -> Abs {
    exclusions
        .iter()
        .filter(|e| from < e.bottom && to > e.top)
        .map(|e| e.bottom)
        .fold(from, Abs::max)
}

/// How many times a layout container is laid out again so that its notes
/// fit at the page's foot.
const NEGOTIATE: usize = 2;

/// Where a page ends.
pub(super) struct Break {
    /// The leaf of the run after the page's last.
    pub(super) end: usize,
    /// The leaf after the last whose boundary after it the builder read.
    read: usize,
    /// Whether the break is a forced one or the end of the flow.
    forced: bool,
    /// How far the page's content is taller than the space left for it.
    overflow: Abs,
    /// How much of each of the page's notes it places (SPEC §7.8).
    pub(super) notes: Placement,
    /// How many of the page's floats it keeps: those anchored before the
    /// break (SPEC §7.5).
    pub(super) floats: usize,
    /// What the page costs a path of pages.
    pub(super) toll: Toll,
}

/// What a page costs a path of pages ([`super::lookahead`]), as the bits of
/// numbers, so that pages are `Eq`.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub(super) struct Toll {
    gap: u64,
    soft: u64,
    hard: u64,
}

impl Toll {
    /// Of a page `empty` of whose height is left over, whose break splits a
    /// note, leaves floats waiting or falls in blocks with a `break-cost` for
    /// `soft`, and goes against constraints for `hard`. The empty part costs
    /// what it does for the page alone, and its share of a page's paper: else
    /// a path over pages that all leave a little empty would seem as good as
    /// one that comes further in as many. Every cost is a whole number of
    /// 256ths, so that sums are exact in any order and paths that cost the
    /// same are found to.
    fn new(empty: f64, soft: f64, hard: f64) -> Self {
        let exact = |cost: f64| ((cost * 256.0).round() / 256.0).to_bits();
        Self {
            gap: exact(FILL * empty * empty + PAGE * empty),
            soft: exact(soft),
            hard: exact(hard),
        }
    }

    /// What it costs but for constraints; the last page before a forced
    /// break or the end of the flow, which `closes` the path, is as empty
    /// as it is for nothing.
    pub(super) fn soft(self, closes: bool) -> f64 {
        let gap = if closes {
            0.0
        } else {
            f64::from_bits(self.gap)
        };
        gap + f64::from_bits(self.soft)
    }

    /// What the constraints its break goes against cost.
    pub(super) fn hard(self) -> f64 {
        f64::from_bits(self.hard)
    }
}

/// A place where a page may end, with what the next one starts from.
pub(super) struct End {
    /// How many leaves of its [`Run`] the page then takes.
    pub(super) end: usize,
    pub(super) toll: Toll,
    pub(super) next: LayoutPart,
}

/// Finds where the page that starts at the first leaf of `run` ends: the
/// body's height less what the lines on it reserve at its foot, and less
/// the notes anchored above the break, is the space its content may fill.
/// The notes of the lines read join `notes` as the lines are read.
pub(super) fn break_page<'a>(
    run: &mut Run<'a>,
    notes: &mut NoteSet<'a>,
    floats: &mut FloatSet<'a>,
    height: Abs,
    first: bool,
    mut ends: Option<&mut Vec<End>>,
) -> Break {
    run.get(0).expect("a page starts at a leaf");
    // The floats that left the flow before the first leaf join the
    // document's first page, or the region of a layout container that
    // starts its child flow at a page's top, or a deck's first slide; on a
    // later page, the page before took them.
    let starts = run.page.drops_start && run.page.state == State::START;
    let mut y = if first || starts {
        let before = floats.len();
        floats.anchor(run, 0, Abs::zero(), height);
        floats.notes_since(before, notes, 0);
        floats.walk(run, 0, if first { Walk::Through } else { Walk::Top })
    } else {
        run.leaves[0].before.walk(Walk::Top, |_, _| {})
    };
    run.lower_first();
    y += run.lead;
    let mut reserved = Abs::zero();
    let mut best: Option<(usize, f64, Placement, usize, Toll)> = None;
    // A page takes its first leaf, and the leaf after a grid's header
    // bands set again.
    let must = run.fixed;
    let mut k = 0;
    loop {
        // The leaf wraps around the `wrap` floats placed so far and the
        // margin figures that reach into the body, or moves below them
        // (SPEC §7.6, §7.7).
        run.bleed(k, y);
        let own = run.own_lines(k);
        let mut exclusions = floats.exclusions();
        exclusions.extend(run.bleeding());
        y += run.wrap(k, y, &exclusions, false);
        // Then around the floats written in it or before it, which join
        // the page with it (D-1778-1).
        let joined = floats.len();
        y += wrap_own(run, floats, notes, k, own, y, height - reserved);
        run.regrid(k, y);
        let movable = exclusions.is_empty() && run.bleeds.is_empty() && floats.len() == joined;
        y += run.snap(k, y, movable);
        y += run.leaves[k].height();
        // A layout container's floats join the page beside the content
        // and the notes above them, and its leaf may be laid out again for
        // them, so what it reserves is read after.
        let handed = hand_floats(run, floats, notes, k, &mut y, height - reserved);
        reserved += run.reserve(k);
        if run.page.places_notes {
            notes.anchor(run, k);
            // The notes of a layout container go to the page's foot: where
            // they do not fit below it, it is laid out again in less room,
            // twice at most (SPEC §3.3, §7.8).
            for _ in 0..NEGOTIATE {
                if !run.leaves[k].page_notes() {
                    break;
                }
                let space = height - reserved - floats.top - floats.bottom;
                let bottom = y + floats.walk(run, k + 1, Walk::Bottom);
                let placed = notes.place(space - bottom, k <= must);
                if placed.ok && !placed.split {
                    break;
                }
                // What the notes need: set whole where they fit on the
                // page, else room for each to start, split.
                let whole = notes.place(Abs::inf(), false).height;
                let excess = if whole <= space {
                    bottom + whole - space
                } else {
                    notes.place(space - bottom, true).overflow
                };
                let old = run.leaves[k].height();
                // The room the container had, from the space left above it.
                let top = if k == 0 && !run.first {
                    run.leaves[k].before.walk(Walk::Top, |_, _| {}) + run.lead
                } else {
                    run.leaves[k].before.gap()
                };
                let room = run.room.min(space - (y - old) + top) - excess;
                if excess.to_pt() <= EPSILON || room <= Abs::zero() {
                    break;
                }
                notes.keep_before(k);
                run.relay(k, room);
                y += run.leaves[k].height() - old;
                // Its floats are those of the new layout, beside the notes
                // before it, as they joined first.
                if let Some(handed) = handed {
                    rehand_floats(run, floats, notes, k, handed, y, height - reserved);
                }
                notes.anchor(run, k);
            }
        }
        // The floats that left the flow after the leaf join the page; those
        // placed here stand in the boundary after it (SPEC §7.5).
        // A float is placed beside the content and the notes anchored
        // above it.
        let before = floats.len();
        if floats.anchors_at(run, k + 1) {
            let left = height - reserved - floats.top - floats.bottom;
            let noted = notes.place(left - y, false).height;
            floats.anchor(run, k + 1, y, height - reserved - noted);
        }
        floats.notes_since(before, notes, k);
        let space = height - reserved - floats.top - floats.bottom;
        // A layout container read next is laid out in what the leaves,
        // floats and notes before it leave.
        run.room = if run.container_next(k + 1) {
            let here = floats.walk(run, k + 1, Walk::Through) - run.boundary(k + 1).gap();
            run.at = y + here;
            let left = space - y - here;
            left - notes.place(left, k <= must).height
        } else {
            space - y
        };
        let last = run.get(k + 1).is_none();
        let boundary = run.boundary(k + 1);
        let bottom = (y + floats.walk(run, k + 1, Walk::Bottom)).max(floats.wrap_foot());
        // The notes take what the body's content leaves, and a page must
        // take its first leaf.
        let placed = notes.place(space - bottom, k <= must);
        // A region of a layout container that must end before the leaf
        // after this one (D-1126-1).
        let stop = !last
            && run.page.until.is_some_and(|until| {
                let next = &run.leaves[k + 1];
                next.item >= until && next.line.as_ref().is_none_or(|(_, line)| *line == 0)
            });
        // The flow's last line, but not a whole container, leaves for the
        // next region with its note where a region as tall holds both,
        // unless that parts what is kept together (D-2003-1): in a region of
        // a layout container that holds its own notes (D-2012-1), so that a
        // note is split only where no region holds it whole.
        let moves_on = run.page.in_container
            && run.page.places_notes
            && placed.split
            && (last || stop)
            && run.leaves[k].container.is_none()
            && best.as_ref().is_some_and(|(end, _, before, ..)| {
                let mut moved = run.leaves[*end].height();
                for i in *end + 1..=k {
                    moved += run.boundary(i).gap() + run.leaves[i].height();
                }
                let above = (before.height - SKIP).max(Abs::zero());
                let noted = notes.place(Abs::inf(), false).height - above;
                run.boundary(*end).penalty < KEEP
                    && (moved + noted).to_pt() <= space.to_pt() + EPSILON
            });
        let fits = bottom.to_pt() <= space.to_pt() + EPSILON && placed.ok && !moves_on;
        if !fits && k > must {
            let (end, _, notes, floats, toll) =
                best.expect("a break before the leaf that overflows");
            return Break {
                end,
                read: k + 1,
                forced: false,
                overflow: Abs::zero(),
                notes,
                floats,
                toll,
            };
        }
        let overflow = (bottom - space).max(Abs::zero());
        let used = bottom + placed.height;
        let empty = ((space - used).to_pt() / height.to_pt()).max(0.0);
        let split = if placed.split { NOTE_SPLIT } else { 0.0 };
        let deferred = DEFER * floats.deferred() as f64;
        if last || stop || boundary.forced || boundary.column && run.page.column_breaks {
            return Break {
                end: k + 1,
                read: k + 1,
                forced: true,
                overflow,
                notes: placed,
                floats: floats.len(),
                // A forced break leaves what it leaves of the page; a layout
                // container that goes on ends the page where it breaks.
                toll: Toll::new(
                    if run.breaks_in(k) { empty } else { 0.0 },
                    split + deferred,
                    0.0,
                ),
            };
        }
        let spread = if run.page.ends_spread {
            boundary.spread_penalty()
        } else {
            0.0
        };
        let cost = FILL * empty * empty + boundary.cost() + spread + split + deferred;
        let inside = boundary.cost() - boundary.penalty;
        let toll = Toll::new(empty, split + deferred + inside, boundary.penalty + spread);
        if run.page.end == Some(k + 1) {
            return Break {
                end: k + 1,
                read: k + 1,
                forced: false,
                overflow,
                notes: placed,
                floats: floats.len(),
                toll,
            };
        }
        if k >= must && best.as_ref().is_none_or(|(_, c, ..)| cost <= *c) {
            best = Some((k + 1, cost, placed.clone(), floats.len(), toll));
        }
        if k >= must
            && let Some(ends) = &mut ends
        {
            ends.push(End {
                end: k + 1,
                toll,
                next: LayoutPart {
                    state: run.state_at(k + 1, &run.page.state),
                    queue: notes.carried(&placed).into_iter().collect(),
                    floats: floats.left(),
                },
            });
        }
        if !fits && k < must {
            // The header bands set again overflow the page: the leaf after
            // them still goes on it.
            y += floats.walk(run, k + 1, Walk::Through);
            k += 1;
            continue;
        }
        if !fits {
            // The first leaf alone overflows the page.
            return Break {
                end: k + 1,
                read: k + 1,
                forced: false,
                overflow,
                notes: placed,
                floats: floats.len(),
                toll,
            };
        }
        if placed.split
            && let Some((end, _, notes, floats, toll)) = best.clone()
        {
            // The notes fill the page: a later break would only split
            // them further (SPEC §7.8).
            return Break {
                end,
                read: k + 1,
                forced: false,
                overflow: Abs::zero(),
                notes,
                floats,
                toll,
            };
        }
        y += floats.walk(run, k + 1, Walk::Through);
        k += 1;
    }
}

/// How often a `wrap` float is placed level with its anchor's line at the
/// most: the lines above that wrap around it move that line, and the float
/// follows it.
const MAX_LEVEL_TRIES: usize = 5;

/// Places the `wrap` floats that stand beside the paragraph whose first
/// line is leaf `k`, the last read, `top` below the top of the body in one
/// whose content may fill `space` (SPEC §7.7, D-1778-1), and breaks the
/// paragraph around each in turn: a float is placed among the lines as the
/// floats before it leave them, and stays there however the lines then
/// break. `whole` are the paragraph's leaves broken around no float
/// ([`Run::own_lines`]). Returns how far the paragraph moved down.
fn wrap_own<'a>(
    run: &mut Run<'a>,
    floats: &mut FloatSet<'a>,
    notes: &mut NoteSet<'a>,
    k: usize,
    whole: Vec<Placed>,
    top: Abs,
    space: Abs,
) -> Abs {
    if whole.is_empty() {
        return Abs::zero();
    }
    let flow: &'a Flow = run.flow;
    let index = run.leaves[k].item;
    let bleeds: Vec<_> = run.bleeding().collect();
    let mut y = top;
    // The floats level with their anchors' lines, and the anchors.
    let mut level = Vec::new();
    let mut beside = Vec::new();
    for wrapped in &flow.items[index].wraps {
        let float = &wrapped.float;
        let FloatPlace::Wrap(rules) = float.place else {
            continue;
        };
        let left = space - floats.top - floats.bottom;
        let space = space - notes.place(left - y, false).height;
        // The line its anchor is in as the floats before it leave the text.
        let before = (run.leaves[k].line.as_ref())
            .and_then(|(info, _)| anchor_line(info, wrapped.at))
            .unwrap_or(0);
        floats.add(float, rules, k);
        let leveled = floats.at_line(float, rules)
            && level_with_anchor(run, floats, rules, k, &whole, wrapped.at, y, space, &bleeds);
        let placed = if leveled {
            level.push((floats.len() - 1, wrapped.at));
            true
        } else {
            beside_first_line(run, floats, rules, k, &whole, &mut y, space, &bleeds)
        };
        if placed {
            beside.push((floats.len() - 1, if leveled { before } else { 0 }));
            notes.beside(&float.notes, k, index, wrapped.at);
        }
    }
    // The line each is level with is the one its anchor is in at last, as a
    // later float may have moved it.
    for (i, at) in level {
        if let Some((info, _)) = &run.leaves[k].line
            && let Some(n) = anchor_line(info, at)
        {
            floats.hold(i, k + n);
        }
    }
    for (i, before) in beside {
        floats.note_line(i, index, k, before, &|n| line_at(run, k, n, y));
    }
    y - top
}

/// Places the float last added to `floats` level with the first line of
/// the paragraph at leaf `k`, whose top is `y` below the top of the body,
/// and breaks the paragraph around it and the floats before it; where its
/// first line finds no room beside them, the paragraph moves below them,
/// and `y` with it. Returns whether the float was placed: where it does not
/// fit, the paragraph is broken around the others.
#[allow(clippy::too_many_arguments)]
fn beside_first_line<'a>(
    run: &mut Run<'a>,
    floats: &mut FloatSet<'a>,
    rules: WrapRules,
    k: usize,
    whole: &[Placed],
    y: &mut Abs,
    space: Abs,
    bleeds: &[Exclusion],
) -> bool {
    run.set_lines(k, whole);
    // How tall its first line is at its full width, as it is below them.
    let full = line_at(run, k, 0, *y).map_or(Abs::zero(), |line| line.foot - line.top);
    // Level with its first line as the floats before it leave it.
    clear_floats(run, k, y, &around(floats, bleeds));
    let first = line_at(run, k, 0, *y);
    let slot = run.leaves[k].line.as_ref().map(|(info, _)| info.slot);
    let room = space - floats.top - floats.bottom;
    let placed = first.zip(slot).is_some_and(|(first, slot)| {
        // A page takes its first line, so the float must leave room for it,
        // beside it or below it.
        let fits = |floats: &[Exclusion]| {
            let all: Vec<_> = floats.iter().chain(bleeds).copied().collect();
            let (mut top, mut height) = (first.top, first.foot - first.top);
            for _ in 0..=all.len() {
                if k > run.fixed || free(slot, &all, top, top + height, true).is_some() {
                    break;
                }
                top = below(&all, top, top + height);
                height = height.max(full);
            }
            k > run.fixed || (top + height).to_pt() <= room.to_pt() + EPSILON
        };
        floats
            .beside(rules, &first, *y, space, bleeds, &fits)
            .is_some()
    });
    if placed {
        run.set_lines(k, whole);
        clear_floats(run, k, y, &around(floats, bleeds));
    }
    placed
}

/// Breaks the paragraph at leaf `k`, whose top is `y` below the top of the
/// body, around `exclusions`, moving it below those its first line has no
/// room beside, and `y` with it.
fn clear_floats(run: &mut Run<'_>, k: usize, y: &mut Abs, exclusions: &[Exclusion]) {
    // Below one the paragraph may meet another.
    for _ in 0..=exclusions.len() {
        let moved = run.wrap(k, *y, exclusions, true);
        if moved == Abs::zero() {
            break;
        }
        *y += moved;
    }
}

/// The line of `info` that holds the anchor at `at` in its text.
fn anchor_line(info: &ParagraphInfo, at: usize) -> Option<usize> {
    (info.layout.lines.iter()).rposition(|l| l.range.start <= at)
}

/// Places the float last added to `floats` level with the line of the
/// paragraph at leaf `k`, whose top is `top` below the top of the body,
/// that holds its anchor, at `at` in the paragraph's text, and breaks the
/// paragraph around it. The lines above that become shorter beside the
/// float push the anchor down, so the float is placed again level with
/// where it stands then, or between two lines of which one was too high
/// and the other too low, [`MAX_LEVEL_TRIES`] times at the most, and keeps
/// the first of the places that left it nearest its anchor's line. Returns
/// whether it was placed: not where its anchor is in the first line, which
/// it is level with in any case, or where it does not fit.
#[allow(clippy::too_many_arguments)]
fn level_with_anchor<'a>(
    run: &mut Run<'a>,
    floats: &mut FloatSet<'a>,
    rules: WrapRules,
    k: usize,
    whole: &[Placed],
    at: usize,
    top: Abs,
    space: Abs,
    bleeds: &[Exclusion],
) -> bool {
    let anchor = |run: &Run<'a>| {
        let (info, _) = run.leaves[k].line.as_ref()?;
        line_at(run, k, anchor_line(info, at)?, top)
    };
    let Some(first) = anchor(run).filter(|line| line.leaf > k) else {
        return false;
    };
    let Some(slot) = run.leaves[k].line.as_ref().map(|(info, _)| info.slot) else {
        return false;
    };
    let before = run.leaves[k].before.clone();
    // Breaks the paragraph around the float level with `line`; returns how
    // far the float's point is from its anchor's line then, and that line.
    let mut attempt = |run: &mut Run<'a>, line: &LineAt| {
        run.set_lines(k, whole);
        // Text beside the float keeps its narrowest line.
        let fits = |floats: &[Exclusion]| {
            let all: Vec<_> = floats.iter().chain(bleeds).copied().collect();
            free(slot, &all, line.top, line.foot, true).is_some()
        };
        let point = floats.beside(rules, line, top, space, bleeds, &fits)?;
        if run.wrap(k, top, &around(floats, bleeds), true) != Abs::zero() {
            // The paragraph moved below the float, away from it.
            run.leaves[k].before = before.clone();
            floats.lift();
            return None;
        }
        let now = anchor(run)?;
        let off = (now.level.at(rules.point) - point).to_pt().abs();
        Some((off, now))
    };
    let mut line = first;
    let mut best: Option<(f64, LineAt)> = None;
    // Whether the last try is the one kept.
    let mut kept = false;
    let (mut above, mut below) = (k, usize::MAX);
    for _ in 0..MAX_LEVEL_TRIES {
        let Some((off, now)) = attempt(run, &line) else {
            kept = false;
            break;
        };
        kept = best.is_none_or(|(least, _)| off < least - EPSILON);
        if kept {
            best = Some((off, line));
        }
        if off <= EPSILON || now.leaf == line.leaf {
            break;
        }
        // Lines between which the float and its anchor meet: the float was
        // above its anchor's line at `above`, and below it at `below`.
        if now.leaf > line.leaf {
            above = above.max(line.leaf);
        } else {
            below = below.min(line.leaf);
        }
        if below <= above + 1 {
            break;
        }
        let next = if (above + 1..below).contains(&now.leaf) {
            Some(now)
        } else {
            line_at(run, k, usize::midpoint(above, below) - k, top)
        };
        let Some(next) = next else { break };
        line = next;
    }
    match best {
        Some((_, line)) => kept || attempt(run, &line).is_some(),
        None => false,
    }
}

/// Line `n` of the paragraph whose first line is leaf `k` of `run`, `top`
/// below the top of the body.
fn line_at(run: &Run<'_>, k: usize, n: usize, top: Abs) -> Option<LineAt> {
    let (info, _) = run.leaves[k].line.as_ref()?;
    info.layout.lines.get(n)?;
    let (from, to) = line_extent(&info.layout, info.leading, n);
    Some(LineAt {
        leaf: k + n,
        top: top + from,
        foot: top + to,
        level: Level::line(info, n, top + from),
    })
}

/// The spaces `floats` and the margin figures `bleeds` take from the text.
fn around(floats: &FloatSet<'_>, bleeds: &[Exclusion]) -> Vec<Exclusion> {
    let mut all = floats.exclusions();
    all.extend(bleeds);
    all
}

/// The floats layout container leaf `k`, the last read, hands back (SPEC
/// §3.3, D-1121-1), as the flow holds them, each with how far below the
/// leaf's top it left the child flow.
fn container_floats<'a>(run: &Run<'a>, k: usize) -> Vec<(&'a Arc<Float>, Abs)> {
    let flow: &'a Flow = run.flow;
    let (Some(laid), Leaf::Container(leaf)) = (
        run.leaves[k].container.as_ref(),
        &flow.items[run.leaves[k].item].leaf,
    ) else {
        return Vec::new();
    };
    let leaf: &'a ContainerLeaf = leaf;
    laid.floats
        .iter()
        .filter_map(|(float, at)| child_float(&leaf.flow, float).map(|f| (f, *at)))
        .collect()
}

/// How the floats a layout container leaf handed back joined: what
/// [`rehand_floats`] replaces when the leaf is laid out again.
#[derive(Debug, Copy, Clone)]
enum Handed {
    /// They joined the page's floats after its first `mark` entries, the
    /// leaf's top `top` below the top of the body, taking `taken` from the
    /// body; placed where they fit if `place`, else all waiting.
    Page {
        mark: usize,
        top: Abs,
        taken: Abs,
        place: bool,
    },
    /// In a region of a layout container, they went on to the page builder
    /// after the region's first `mark` handed floats.
    Region { mark: usize, top: Abs },
}

/// The floats layout container leaf `k` hands back join the page, as the
/// floats anchored at it do, from where each left the child flow below its
/// top, `y` less the leaf's height (SPEC §3.3, §7.5, D-1121-1). Where they
/// take room from the top or foot of the body, the container is laid out
/// again once in the room they leave, and the floats of that layout join
/// instead; where it does not fit there, it keeps its first layout and its
/// floats wait. `y` moves by the change in its height. `height` is what
/// the body's content may fill with no float at its top or foot; the notes
/// anchored before the leaf take their part of it. In a region of a layout
/// container, the floats go on to the page builder with the region's.
/// Returns how they joined, for [`rehand_floats`], for every layout
/// container leaf of the page's or region's own flow, and `None` for any
/// other leaf.
fn hand_floats<'a>(
    run: &mut Run<'a>,
    floats: &mut FloatSet<'a>,
    notes: &mut NoteSet<'a>,
    k: usize,
    y: &mut Abs,
    height: Abs,
) -> Option<Handed> {
    if !run.is_main() || run.leaves[k].container.is_none() {
        return None;
    }
    let list = container_floats(run, k);
    let top = *y - run.leaves[k].height();
    if run.page.container_floats.is_some() {
        let mark = floats.handed.len();
        hand_up(floats, &list, k, top);
        return Some(Handed::Region { mark, top });
    }
    let mark = floats.len();
    if list.is_empty() {
        return Some(Handed::Page {
            mark,
            top,
            taken: Abs::zero(),
            place: true,
        });
    }
    let space = noted_space(floats, notes, *y, height);
    let areas = floats.top + floats.bottom;
    floats.hand(&list, k, top, space, true);
    let mut taken = floats.top + floats.bottom - areas;
    let mut place = true;
    let room = run.room - taken;
    if taken.to_pt() > EPSILON && room > Abs::zero() {
        floats.truncate(mark);
        let (old, before) = (run.room, run.leaves[k].height());
        run.relay(k, room);
        place = run.leaves[k].container.is_some();
        if !place {
            run.relay(k, old);
        }
        *y += run.leaves[k].height() - before;
        // What the content may fill beside the notes with the container
        // as tall as it is now, not as it was (#1185).
        let space = noted_space(floats, notes, *y, height);
        floats.hand(&container_floats(run, k), k, top, space, place);
        taken = floats.top + floats.bottom - areas;
    }
    floats.notes_since(mark, notes, k);
    Some(Handed::Page {
        mark,
        top,
        taken,
        place,
    })
}

/// Gives `out` the tables in `leaves` whose columns are wider than they
/// are: those in layout containers, and where `all` the others. A table the
/// page before started may be so at the width of this one alone
/// (D-1988-1).
fn overfull_leaves(leaves: &[Placed], all: bool, out: &mut Reports) {
    // Whether the leaves read so far hold the start of their table, or a
    // row of it that is reported already.
    let mut known = false;
    for leaf in leaves {
        if let Some(laid) = &leaf.container {
            out.add(&laid.reported);
        }
        if let Some(piece) = &leaf.piece {
            out.add(&piece.reported);
            if all && piece.starts_band() {
                let band = &piece.band;
                known |= band.starts;
                if !known && band.overflow > Abs::zero() {
                    known = true;
                    out.overfull.push(Overfull {
                        span: band.span,
                        by: band.overflow,
                        continues: true,
                    });
                }
                super::overfull_grids(band, out);
            }
        }
    }
}

/// Gives `out` what the tables report that `leaves` of a note start or set
/// the header rows of again.
fn note_cells(leaves: &[Placed], body: Abs, caches: Caches<'_>, out: &mut Reports) {
    for piece in leaves.iter().filter_map(|leaf| leaf.piece.as_ref()) {
        if piece.starts() {
            for cell in &piece.band.cells {
                note_flow(&cell.flow, body, body, piece.repeat, caches, out);
            }
            if piece.repeat {
                // The tables in it, on a page or in a column that may be
                // narrower than the one before.
                let mut again = Reports::default();
                for item in piece.band.cells.iter().flat_map(|c| &c.flow.items) {
                    if let Leaf::Band(inner) = &item.leaf {
                        super::overfull_grids(inner, &mut again);
                    }
                }
                out.add_again(&again);
            }
        }
    }
}

/// Gives `out` the table whose row `run`, the lines of a note, starts with
/// the rest of, where the row, which keeps the width it started at, is wider
/// than the table is there (D-1988-1).
fn torn_row(run: &Run<'_>, leaves: &[Placed], out: &mut Reports) {
    let rest = leaves.iter().find_map(|leaf| {
        let piece = leaf.piece.as_ref()?;
        (!piece.repeat).then_some((leaf.item, piece))
    });
    let Some((item, piece)) = rest.filter(|(_, piece)| !piece.starts()) else {
        return;
    };
    let band = &piece.band;
    let item = &run.flow.items[item];
    let Leaf::Band(first) = &item.leaf else {
        return;
    };
    // The table there, whose rows after this one report the same where the
    // tracks are lengths; other tracks are narrower in them.
    let there = placed_band(item, first, run.page.width - run.body);
    let by = grid::overflow(band.columns, there.width);
    if by > Abs::zero() {
        out.overfull.push(Overfull {
            span: band.span,
            by,
            continues: true,
        });
    }
}

/// Gives `out` the tables of `float` whose columns are wider than they are
/// where it is placed in a region `width` wide.
fn float_grids(float: &Float, width: Abs, out: &mut Reports) {
    for item in &float.flow.items {
        let Leaf::Band(band) = &item.leaf else {
            continue;
        };
        super::overfull_grids(placed_band(item, band, width - float.body), out);
    }
}

/// How much wider than in its flow the content of the innermost block of
/// leaf `item` is in a region `widen` wider than the flow's body: less where
/// a block around it has a `width` of its own.
pub(super) fn item_widen(item: &Item, widen: Abs) -> Abs {
    let stack = item.stack.iter().map(|(b, _)| b);
    Placing::of(stack, widen, Reach::default(), |_| false)
        .1
        .dw()
}

/// The band that leaf `item` of a flow is, as a region `widen` wider than
/// the flow's body sets it.
pub(super) fn placed_band<'a>(item: &Item, band: &'a Arc<Band>, widen: Abs) -> &'a Arc<Band> {
    let stack = item.stack.iter().map(|(b, _)| b);
    let (block, _) = Placing::of(stack, widen, Reach::default(), |_| false);
    block.map_or(band, |block| band.at_width(block.content().1))
}

/// The floats `list` of layout container leaf `k`, whose top stands `top`
/// below the top of a container's region, go on to the page builder with
/// the region's (D-1121-1); leaf `k + 1` and later end the region after
/// the container.
fn hand_up(floats: &mut FloatSet<'_>, list: &[(&Arc<Float>, Abs)], k: usize, top: Abs) {
    floats.handed.extend(
        list.iter()
            .map(|&(float, at)| (float.clone(), k + 1, top + at)),
    );
}

/// What the body's content may fill beside the notes placed so far, with
/// the content `y` tall, in a body whose content may fill `height` with no
/// float at its top or foot.
fn noted_space(floats: &FloatSet<'_>, notes: &NoteSet<'_>, y: Abs, height: Abs) -> Abs {
    let left = height - floats.top - floats.bottom;
    height - notes.place(left - y, false).height
}

/// The floats of layout container leaf `k`, laid out again, replace those
/// of its earlier layout (`handed`), the content `y` tall. Placed as those
/// were, and waiting where they would take more room from the body than
/// those took, as the leaf was not laid out in that room.
fn rehand_floats<'a>(
    run: &Run<'a>,
    floats: &mut FloatSet<'a>,
    notes: &mut NoteSet<'a>,
    k: usize,
    handed: Handed,
    y: Abs,
    height: Abs,
) {
    let list = container_floats(run, k);
    match handed {
        Handed::Region { mark, top } => {
            floats.handed.truncate(mark);
            hand_up(floats, &list, k, top);
        }
        Handed::Page {
            mark,
            top,
            taken,
            place,
        } => {
            floats.truncate(mark);
            let space = noted_space(floats, notes, y, height);
            let areas = floats.top + floats.bottom;
            floats.hand(&list, k, top, space, place);
            if (floats.top + floats.bottom - areas - taken).to_pt() > EPSILON {
                floats.truncate(mark);
                floats.hand(&list, k, top, space, false);
            }
            floats.notes_since(mark, notes, k);
        }
    }
}

/// `float` among the floats of `flow` and of the layout containers in it,
/// as the flow holds it.
fn child_float<'f>(flow: &'f Flow, float: &Arc<Float>) -> Option<&'f Arc<Float>> {
    flow.items
        .iter()
        .flat_map(|item| item.floats.iter())
        .chain(flow.floats.iter())
        .find(|f| Arc::ptr_eq(f, float))
        .or_else(|| {
            flow.items.iter().find_map(|item| match &item.leaf {
                Leaf::Container(leaf) => child_float(&leaf.flow, float),
                _ => None,
            })
        })
}

/// Whether a page that starts with a line of a paragraph holds the notes
/// carried over to it alone (SPEC §7.8): set first and whole, they do not
/// fit on it, or they leave room for fewer of the paragraph's lines than
/// it must start with, its `orphans` at its first line, else one. The body
/// then starts on the next page, so that a note longer than a page does
/// not let it advance a line per page (#357). `Some` with how many leaves
/// it read, for the page cache; `None` for a page broken as any other, as
/// one that starts with a block or continues a grid is.
fn notes_only(run: &mut Run<'_>, notes: &NoteSet<'_>, height: Abs) -> Option<usize> {
    if run.page.queue.is_empty() || run.fixed > 0 {
        return None;
    }
    let (paragraph, line) = run.leaves[0].line.clone()?;
    let take = if line < paragraph.orphans {
        paragraph.orphans - line
    } else {
        1
    }
    .min(paragraph.layout.lines.len() - line)
    .max(1);
    let top = run.leaves[0].before.walk(Walk::Top, |_, _| {});
    let carried = notes.place(height - top, false);
    if carried.split {
        return Some(1);
    }
    // The lines the page must start with, as the page builder measures
    // them: with the boundary after the last and what they reserve.
    let mut y = top;
    let mut reserved = Abs::zero();
    let mut read = 0;
    // The lines on the baseline grid, as the page builder would set them
    // (SPEC §7.3).
    let mut prev = None;
    for k in 0..take {
        if run.get(k).is_none() {
            break;
        }
        if k > 0 {
            y += run.boundary(k).gap();
        }
        if let Some(Snapped::Line {
            baseline,
            target,
            descent,
        }) = run.snapped(k, y, prev)
        {
            y += target - baseline;
            prev = Some((k, target, descent));
        }
        y += run.leaves[k].height();
        reserved += run.reserve(k);
        read = k + 1;
    }
    let bottom = y + run.boundary(read).walk(Walk::Bottom, |_, _| {});
    (bottom + carried.height > height - reserved).then_some(read)
}

/// Places the content of the areas of the slides on a page (SPEC §11.3,
/// D-1640-1) once the notes at its foot, `notes` tall, have their room:
/// each area's where its `align-content` asks in what they leave of the
/// area, by whole lines of the page's baseline grid, and from its top where
/// it is taller. A step before the slide's last sets it where the last
/// does, as far as it fits. The areas of a row (`align-areas`, D-2059-1)
/// start at one height: where the tallest of them asks to stand, no lower
/// than each has room for. A slide that holds nothing but its areas takes
/// the rest of the page, which its box draws. Returns where the content
/// stands, and the areas too small for theirs, each reported at its first
/// element.
fn align_areas(
    run: &mut Run<'_>,
    end: usize,
    notes: Abs,
    first: bool,
) -> (Vec<Aligned>, Vec<(Span, EcoString)>) {
    let mut aligned = Vec::new();
    let mut overflows = Vec::new();
    let foot = run.page.region.height - notes;
    for k in 0..end {
        let Some(piece) = &run.leaves[k].piece else {
            continue;
        };
        let band = piece.band.clone();
        let Some((slide, areas)) = &band.areas else {
            continue;
        };
        let mut starts = piece.starts.clone();
        let pages = run.band_pages(&band);
        let room = |area: &PlacedArea| {
            let whole = area.rect.size.height;
            (foot - area.rect.origin.y).min(whole).max(Abs::zero())
        };
        let heights: Vec<Abs> = areas
            .areas
            .iter()
            .zip(&band.cells)
            .enumerate()
            .map(|(c, (_, cell))| {
                let page = pages.get(c).unwrap_or(&pages[0]);
                let mut content = Run::new(page, &cell.flow, State::START, false);
                content.snap_area(piece.total[c])
            })
            .collect();
        for (c, (area, cell)) in areas.areas.iter().zip(&band.cells).enumerate() {
            let start = &mut starts.make_mut()[c];
            let height = heights[c];
            // Nothing stands in it on this step.
            if height <= Abs::zero() {
                continue;
            }
            let top = area.rect.origin.y;
            let whole = area.rect.size.height;
            // The areas that start with it: itself, or those of its row
            // that hold something.
            let level: Vec<(&PlacedArea, Abs)> = areas
                .areas
                .iter()
                .zip(heights.iter().copied())
                .filter(|&(other, tall)| {
                    std::ptr::eq(other, area)
                        || area.row.is_some() && other.row == area.row && tall > Abs::zero()
                })
                .collect();
            let left = |&(area, tall): &(&PlacedArea, Abs)| (room(area) - tall).max(Abs::zero());
            let least = level.iter().map(left).fold(left(&(area, height)), Abs::min);
            // Where the last step sets it, or its row.
            let last = run.page.area_tops.iter().find(|aligned| {
                areas.areas.iter().any(|other| {
                    aligned.area.as_ref() == Some(&other.name)
                        && (std::ptr::eq(other, area)
                            || area.row.is_some() && other.row == area.row)
                })
            });
            let mut moved = match last {
                Some(last) => last.moved,
                None => {
                    // The tallest, in the most room where two are as tall.
                    let tallest = level.iter().fold((area, height), |tallest, &other| {
                        match other.1 > tallest.1
                            || other.1 == tallest.1 && left(&other) > left(&tallest)
                        {
                            true => other,
                            false => tallest,
                        }
                    });
                    area.align.above(left(&tallest))
                }
            }
            .min(least);
            if let Some(grid) = run.page.grid {
                moved = grid.step * (moved.to_pt() / grid.step.to_pt() + EPSILON).floor();
            }
            start.wait = top + moved;
            if area.align != AlignContent::Start || area.row.is_some() {
                aligned.push(Aligned {
                    slide: *slide,
                    area: Some(area.name.clone()),
                    top: start.wait,
                    moved,
                });
            }
            let room = room(area);
            let by = (height - room).to_pt();
            if by > EPSILON {
                let span = cell
                    .flow
                    .items
                    .first()
                    .and_then(|item| item.stack.get(1))
                    .map_or(band.span, |(block, _)| block.span);
                let than = if room < whole {
                    "the room the slide's footnotes leave in it"
                } else {
                    "the area"
                };
                overflows.push((
                    span,
                    eco_format!(
                        "the content of the slide's area `{}` is {by:.1}pt taller than {than}",
                        area.name
                    ),
                ));
            }
        }
        // The slide's own box, such as its background, spans the page.
        let fills = (end == 1).then(|| {
            let how = if first { Walk::Through } else { Walk::Top };
            let above = run.leaves[k].before.walk(how, |_, _| {});
            let below = run.boundary(end).walk(Walk::Bottom, |_, _| {});
            (foot - above - below).max(Abs::zero())
        });
        if let Some(piece) = &mut run.leaves[k].piece {
            piece.starts = starts;
            if let Some(height) = fills {
                piece.to = piece.from + height;
            }
        }
    }
    (aligned, overflows)
}

/// Places the content of a slide that the page holds whole, what follows
/// its title, between the top and the foot of its layout's `body` area as
/// its `align-content` asks (SPEC §11.3, D-1634-1): space before the first
/// block of it. Content that starts lower than the area, below a tall
/// title, is placed between there and the foot, and notes at the page's
/// foot take their room first. A step before the slide's last sets its
/// content where the last does, as far as it fits. Content taller than the
/// area stays where it is, and so does that of a page with floats out of
/// the text. Returns where it stands; `None` for a slide it does not align.
fn align_slide(
    run: &mut Run<'_>,
    found: &Break,
    floats: &FloatSet<'_>,
    first: bool,
) -> Option<Aligned> {
    let SlideAlign {
        align,
        area,
        titled,
        last,
    } = run.page.align?;
    let flow = run.flow;
    let state = &run.page.state;
    let end = found.end;
    if end == 0
        || state.line > 0
        || !state.band.is_empty()
        || state.container.is_some()
        || floats.top + floats.bottom + floats.wrap_foot() > Abs::zero()
        || !run.bleeds.is_empty()
    {
        return None;
    }
    // The page holds the slide whole: it starts and ends there.
    let stack = &flow.items[state.item].stack;
    let depth = slide_box(stack)?;
    let slide = stack[depth].1;
    let inside = |item: Option<&Item>| {
        item.is_some_and(|item| item.stack.iter().any(|(_, location)| *location == slide))
    };
    let next = run.state_at(end, state);
    if state.item > 0 && inside(flow.items.get(state.item - 1))
        || next.line > 0
        || !next.band.is_empty()
        || next.container.is_some()
        || inside(flow.items.get(next.item))
    {
        return None;
    }
    // Its content starts after the leaves of its title.
    let start = run.leaves[..end]
        .iter()
        .position(|leaf| leaf.item >= state.item + titled)?;
    // Where the space goes in the boundary before the content: at the top
    // of the slide's own content, or after the title's box.
    let before = &run.leaves[start].before;
    let at = if start == 0 {
        let skip = (depth + before.opens()).checked_sub(stack.len())?;
        content_top(before, skip)?
    } else {
        before
            .parts
            .iter()
            .rposition(|part| matches!(part, Part::Close))?
            + 1
    };
    // Where the content stands now, as the page is assembled: the top of
    // its first block and the foot of its last.
    let measure = |run: &Run<'_>| {
        let mut y = Abs::zero();
        let mut top = Abs::zero();
        for (k, leaf) in run.leaves[..end].iter().enumerate() {
            let how = if k > 0 || first {
                Walk::Through
            } else {
                Walk::Top
            };
            if k == start {
                let parts = &leaf.before.parts;
                let block = parts.iter().skip(at).find(|p| matches!(p, Part::Open(..)));
                let mut found = None;
                let height = leaf.before.walk(how, |part, at| {
                    if block.is_some_and(|block| std::ptr::eq(block, part)) {
                        found = Some(at);
                    }
                });
                top = y + found.unwrap_or(height);
                y += height;
            } else {
                y += floats.walk(run, k, how);
            }
            y += leaf.shift + leaf.height();
        }
        // The slide's box closes after those inside it.
        let last = &flow.items[run.leaves[end - 1].item].stack;
        let skip = last.len() - 1 - depth;
        let mut closes = 0;
        let mut foot = None;
        let height = run.boundary(end).walk(Walk::Bottom, |part, at| {
            if let Part::Close = part {
                if closes == skip {
                    foot = Some(at - last[depth].0.inset().bottom);
                }
                closes += 1;
            }
        });
        (top, y + foot.unwrap_or(height))
    };
    let (top, foot) = measure(run);
    let page = run.page.region.height - found.notes.height - stack[depth].0.inset().bottom;
    let (from, to) = area.map_or((Abs::zero(), page), |(from, to)| (from, to.min(page)));
    let from = from.max(top);
    let height = foot - top;
    let left = to - from - height;
    let asked = match last {
        Some(last) => last.min(to - height),
        None => from + align.above(left.max(Abs::zero())),
    };
    let mut moved = (asked - top).max(Abs::zero());
    // The lines stay on the page's baseline grid.
    if let Some(grid) = run.page.grid {
        moved = grid.step * (moved.to_pt() / grid.step.to_pt() + EPSILON).floor();
    }
    if left <= Abs::zero() || moved.to_pt() <= EPSILON {
        moved = Abs::zero();
    } else {
        let parts = &mut run.leaves[start].before.parts;
        // The page's top drops the spaces and leading of the content, which
        // the space moving it down is not to hold there.
        let held = |p: &Part| matches!(p, Part::Solid(h) if *h != Abs::zero());
        if start == 0 && !first && !parts[..at].iter().any(held) {
            for part in parts.make_mut()[at..].iter_mut() {
                match part {
                    Part::Space(h) | Part::Lead(h) => *h = Abs::zero(),
                    part if held(part) => break,
                    _ => {}
                }
            }
        }
        parts.insert(at, Part::Solid(moved));
        // Spaces that collapsed across the place of the space add up around
        // it: it gives way to them.
        let (stands, _) = measure(run);
        let extra = stands - (top + moved);
        if extra.to_pt() > EPSILON {
            run.leaves[start].before.parts.make_mut()[at] =
                Part::Solid((moved - extra).max(Abs::zero()));
        }
    }
    Some(Aligned {
        slide,
        area: None,
        top: top + moved,
        moved,
    })
}

/// A page broken, before it is assembled.
pub(super) struct Attempt<'a> {
    pub(super) run: Run<'a>,
    notes: NoteSet<'a>,
    pub(super) floats: FloatSet<'a>,
    pub(super) found: Break,
    /// Whether it is a page of floats alone.
    float_page: bool,
    /// The float that overflows such a page, and how far.
    float_overflow: Option<(Span, Abs)>,
    /// A float beside its paragraph level with a line after the page's end
    /// ([`FloatSet::past`]).
    pub(super) past: Option<Location>,
    /// Whether a `wrap` float came to stand on the page or waited for it, in
    /// what was read of it: also one anchored after the page's end.
    pub(super) wraps: bool,
}

impl Attempt<'_> {
    /// What the page after it starts from, with `page` the one it breaks.
    pub(super) fn next(&self, page: &PageRequest<'_>) -> LayoutPart {
        // A page of floats alone leaves the flow where it stood.
        let state = if self.float_page {
            page.state.clone()
        } else {
            self.run.state_at(self.found.end, &page.state)
        };
        LayoutPart {
            state,
            queue: self.notes.carried(&self.found.notes).into_iter().collect(),
            floats: self.floats.left(),
        }
    }

    /// Whether the page ends at a forced break or at the end of the flow.
    pub(super) fn stops(&self) -> bool {
        let end = self.found.end;
        self.found.forced && end > 0 && !self.run.breaks_in(end - 1)
    }

    /// Whether the page ends at a forced break before an item of the flow
    /// that it read nothing else of ([`layout_page`]).
    pub(super) fn at_break(&self) -> bool {
        let (run, found) = (&self.run, &self.found);
        found.forced
            && !self.float_page
            && found.end > 0
            && found.end == found.read
            && run.leaves.get(found.read).is_some_and(|leaf| {
                leaf.item != run.leaves[found.end - 1].item
                    && leaf.line.as_ref().is_none_or(|(_, line)| *line == 0)
                    && leaf.piece.is_none()
                    && leaf.container.is_none()
            })
    }

    /// The leaf of its run after the last whose boundary after it it read.
    pub(super) fn read(&self) -> usize {
        self.found.read
    }
}

/// What the attempts at a page before its last read of the flow, which the
/// page depends on too.
#[derive(Default)]
struct Read {
    /// The leaf of the flow after the last read.
    stop: usize,
    /// Whether they read what follows the flow's last leaf.
    end: bool,
    /// The layout containers they laid out ([`Run::dropped`]).
    containers: Vec<(usize, Option<ContainerRead>)>,
}

impl Read {
    /// Takes in what `run` read, up to its leaf `read`.
    fn take(&mut self, run: Run<'_>, read: usize) {
        match run.leaves.get(read) {
            Some(leaf) => self.stop = self.stop.max(leaf.item + 1),
            None => {
                self.stop = run.flow.items.len();
                self.end = true;
            }
        }
        self.containers.extend(run.dropped);
        for leaf in &run.leaves {
            match &leaf.container {
                Some(laid) => self.containers.push((leaf.item, laid.read)),
                None => {
                    if let Some(read) = leaf.blocked {
                        self.containers.push((leaf.item, Some(read)));
                    }
                }
            }
        }
    }

    /// Has `run` have read it too.
    fn give(self, run: &mut Run<'_>) {
        run.dropped.extend(self.containers);
        run.before = (self.stop, self.end);
    }
}

/// Breaks a page, the floats of `raised` no lower than the top of their
/// paragraphs; `first` says whether it is the document's first.
/// The places where the page may end join `ends`, but for the forced ones.
pub(super) fn attempt<'a>(
    page: &'a PageRequest<'a>,
    raised: &[Location],
    first: bool,
    ends: Option<&mut Vec<End>>,
) -> Attempt<'a> {
    let mut run = Run::new(page, page.flow, page.state.clone(), true);
    run.first = first;
    if page.note {
        run.note_grid = page.note_grid.map(|step| BaselineGrid {
            step,
            offset: Abs::zero(),
        });
        run.note_first = Some(None);
    }
    let mut notes = NoteSet::new(page);
    let mut floats = FloatSet::new(page, raised);
    let height = page.region.height;
    // The notes of the floats placed as the page starts (D-80-4).
    floats.notes_since(0, &mut notes, 0);
    let body = run.get(0).is_some();
    // A page of floats alone (SPEC §7.5): a float waits for one, or has
    // waited as long as it may, or the flow has ended while floats wait.
    let float_page = floats.forced() || (!body && floats.waiting());
    let mut float_overflow = None;
    let mut wraps = floats.wraps();
    let found = if float_page {
        // A page of floats sets the notes of its floats, not those of the
        // floats placed at its top and foot when it starts.
        let mut notes_set = NoteSet::new(page);
        let (placed, overflow) = floats.float_page(height);
        floats.notes_since(0, &mut notes_set, 0);
        notes = notes_set;
        if overflow > Abs::zero()
            && let Some(&(i, _)) = placed.first()
        {
            float_overflow = Some((floats.entries[i].float.span, overflow));
        }
        // The notes carried over take what the floats leave at its foot,
        // and the floats are centred in what the notes leave.
        let notes = notes.place(height - floats.top, false);
        let left = height - floats.top - notes.height;
        let toll = Toll::new((left.to_pt() / height.to_pt()).max(0.0), 0.0, 0.0);
        floats.centre(height - notes.height);
        Break {
            end: 0,
            read: 0,
            forced: true,
            overflow: Abs::zero(),
            notes,
            floats: floats.len(),
            toll,
        }
    } else {
        let areas = floats.top + floats.bottom;
        let only = if body {
            notes_only(&mut run, &notes, height - areas)
        } else {
            Some(0)
        };
        if only.is_none() {
            let found = break_page(&mut run, &mut notes, &mut floats, height, first, ends);
            wraps |= floats.wraps();
            // The notes anchored after the break are the next page's;
            // without them, the set is what the break's placement was
            // made for, as the notes of a band may have been put before
            // notes read earlier. So are the floats anchored after it.
            notes.keep_before(found.end);
            floats.truncate(found.floats);
            floats.keep_wraps_before(found.end);
            found
        } else {
            // Only notes carried over are left, or they leave room for too
            // few of the body's lines: the page holds what fits of them.
            let placed = notes.place(height - areas, true);
            let placed = if placed.leaves.iter().any(|&m| m > 0) {
                placed
            } else {
                notes.place_first(height - areas)
            };
            let left = height - areas - placed.height;
            Break {
                end: 0,
                read: only.unwrap_or(0),
                forced: true,
                overflow: Abs::zero(),
                notes: placed,
                floats: floats.len(),
                toll: Toll::new((left.to_pt() / height.to_pt()).max(0.0), 0.0, 0.0),
            }
        }
    };
    let past = floats.past(found.end);
    Attempt {
        run,
        notes,
        floats,
        found,
        float_page,
        float_overflow,
        past,
        wraps,
    }
}

/// Whether `page` is the document's first, which keeps the spaces before
/// its first leaf.
pub(super) fn is_first(page: &PageRequest<'_>) -> bool {
    page.state == State::START
        && page.queue.is_empty()
        && page.floats.is_empty()
        && !page.drops_start
}

/// Breaks a page, its run having read what every attempt at it did; with
/// whether there were several. A float level with a line of its paragraph is
/// placed before the page's end is known: where the page ends before that
/// line, the page is broken again with the float at the top of its paragraph
/// (SPEC §7.7, D-1778-1). Each is raised once, so this ends.
pub(super) fn settle<'a>(page: &'a PageRequest<'a>) -> (Attempt<'a>, bool) {
    let first = is_first(page);
    let mut raised: Vec<Location> = Vec::new();
    let mut read = Read::default();
    loop {
        let mut attempt = attempt(page, &raised, first, None);
        let Some(past) = attempt.past.filter(|l| !raised.contains(l)) else {
            read.give(&mut attempt.run);
            return (attempt, !raised.is_empty());
        };
        read.take(attempt.run, attempt.found.read);
        raised.push(past);
    }
}

/// Breaks and assembles a page; returns it with the run it read, the
/// leaf of the run after the last whose boundary after it was read, and
/// whether the page ends at a forced break before that leaf, which starts
/// an item of the flow the page read nothing else of: the page read only
/// the boundary before it (#1383).
pub(super) fn layout_page<'a>(page: &'a PageRequest<'a>) -> (PageOut, Run<'a>, usize, bool) {
    let first = is_first(page);
    let (attempt, reread) = settle(page);
    let next = attempt.next(page);
    let stops = attempt.stops();
    let at_break = !reread && attempt.at_break();
    let Attempt {
        mut run,
        notes,
        floats,
        found,
        float_overflow,
        ..
    } = attempt;
    // Space moved above a block for a line the page does not hold goes.
    run.unsnap_after(found.end);
    let aligned = align_slide(&mut run, &found, &floats, first);
    let (aligned_areas, area_overflows) =
        align_areas(&mut run, found.end, found.notes.height, first);
    let (fragment, used, margin, keepouts, baselines, slices, point) =
        assemble(&run, &notes, &floats, &found, first);
    let relaxed = if found.forced {
        EcoVec::new()
    } else {
        run.boundary(found.end).constraints.clone()
    };
    let start = page.state.item;
    let aligned = aligned.into_iter().chain(aligned_areas).collect();
    let overflow = (found.overflow > Abs::zero()).then(|| {
        let leaf = &run.leaves[0];
        let span = match &leaf.line {
            Some((paragraph, _)) => paragraph.span,
            None => page.flow.items[leaf.item]
                .stack
                .last()
                .map_or(Span::detached(), |(b, _)| b.span),
        };
        (span, found.overflow)
    });
    let note_overflow = (found.notes.overflow > Abs::zero()).then(|| {
        let i = found
            .notes
            .leaves
            .iter()
            .zip(&notes.runs)
            .position(|(&m, run)| m > 0 && run.anchor.is_some() && !run.note.blank)
            .or_else(|| {
                found
                    .notes
                    .leaves
                    .iter()
                    .zip(&notes.runs)
                    .position(|(&m, run)| m > 0 && run.anchor.is_some())
            })
            .unwrap_or(0);
        let span = notes.runs.get(i).map_or(Span::detached(), |r| r.note.span);
        (span, found.notes.overflow)
    });
    let placed = &run.leaves[..found.end];
    let mut lines = EcoVec::new();
    for leaf in placed {
        if let Some((_, line)) = &leaf.line {
            lines.push((leaf.item - start, *line, None));
        } else if let Some(piece) = &leaf.piece {
            // The flow's cell origins hold those of the band at each of its
            // widths, one after another ([`Band::others`]).
            let skipped = match &page.flow.items[leaf.item].leaf {
                Leaf::Band(band) => band.index_of(&piece.band) * band.cells.len(),
                _ => 0,
            };
            for cell in &piece.lines {
                if let Some(line) = cell.line {
                    let mut path = cell.path.clone();
                    if skipped > 0
                        && let Some((c, _)) = path.make_mut().first_mut()
                    {
                        *c += skipped;
                    }
                    lines.push((leaf.item - start, line, Some(path)));
                }
            }
        } else if let Some(laid) = &leaf.container {
            // The lines of a layout container's child flow, in the order it
            // reads them, by their paths into it (SPEC §3.3).
            for (child, line, path) in &laid.lines {
                let mut full = EcoVec::from([(0, *child)]);
                full.extend(path.iter().flatten().copied());
                lines.push((leaf.item - start, *line, Some(full)));
            }
        }
    }
    // The bands of tables in blocks that ask for an extent, at the width
    // the page sets them at (SPEC §7.1).
    let extended: EcoVec<(usize, Arc<Band>)> = placed
        .iter()
        .filter_map(|leaf| {
            let piece = leaf.piece.as_ref()?;
            let first = piece.starts_band();
            let stack = &page.flow.items[leaf.item].stack;
            let extends = stack.iter().any(|(b, _)| b.extend != Extend::None);
            (first && extends).then(|| (leaf.item - start, piece.band.clone()))
        })
        .collect();
    // Their columns that need more than that width, and those of all tables
    // in the region of a layout container and in notes.
    let mut reported = Reports::default();
    overfull_leaves(placed, page.in_container || page.note, &mut reported);
    if page.in_note {
        note_cells(placed, page.body, page.caches, &mut reported);
        for leaf in placed {
            if let Some((paragraph, 0)) = &leaf.line {
                let lines = NoteLines::of(paragraph, false);
                reported.lines.push((None, lines));
            }
            if let Some(object) = &leaf.object {
                let widen = item_widen(&page.flow.items[leaf.item], page.width - page.body);
                note_display(object, widen, &mut reported);
            }
        }
    }
    for (run, &count) in notes.runs.iter().zip(&found.notes.leaves) {
        // The note of hidden content is not shown.
        if !run.note.blank {
            let leaves = &run.run.leaves[..count];
            let mut of_note = Reports::default();
            torn_row(&run.run, leaves, &mut of_note);
            overfull_leaves(leaves, true, &mut of_note);
            note_cells(leaves, run.note.body, page.caches, &mut of_note);
            of_note.name(run.note.location);
            reported.add(&of_note);
        }
    }
    if page.in_container {
        for e in floats.entries.iter().filter(|e| e.area.is_some()) {
            float_grids(e.float, page.width, &mut reported);
        }
    } else if !page.note {
        for (_, band) in &extended {
            super::overfull_grids(band, &mut reported);
        }
    }
    let rebroken = placed
        .iter()
        .filter_map(|leaf| match &leaf.line {
            Some((paragraph, 0)) if leaf.rebroken => {
                Some((leaf.item - start, paragraph.layout.clone()))
            }
            _ => None,
        })
        .collect();
    let LayoutPart {
        state,
        queue,
        floats: waiting,
    } = next;
    let next = State {
        item: state.item - start,
        ..state
    };
    let mut reports = EcoVec::new();
    // What the layout of the floats placed on the page reports.
    for e in floats.entries.iter().filter(|e| e.area.is_some()) {
        reports.extend(e.placed().reports.iter().cloned());
    }
    reports.extend(area_overflows);
    if let Some((span, by)) = float_overflow {
        reports.push((
            span,
            eco_format!(
                "this float is {:.1}pt taller than the page's body, so it overflows its \
                 page of floats",
                by.to_pt()
            ),
        ));
    }
    let mut inner = EcoVec::new();
    for (k, leaf) in placed.iter().enumerate() {
        if let Some(laid) = &leaf.container {
            reports.extend(laid.reports.iter().cloned());
            let k = leaf.item - start;
            inner.push((EcoVec::from([k]), laid.items.clone()));
            for (path, set) in &laid.nested {
                let mut full = EcoVec::from([k]);
                full.extend(path.iter().copied());
                inner.push((full, set.clone()));
            }
        }
        // A page break asked for inside a cell of a row that may not break
        // is not made: reported on the page that starts the row (#593).
        if let Some(piece) = &leaf.piece
            && piece.fresh
            && piece.read == k
            && !piece.repeat
        {
            for &(span, column) in &piece.band.dropped {
                let kind = if column { "column" } else { "page" };
                reports.push((
                    span,
                    eco_format!(
                        "this asks for a {kind} break inside a row of a grid that does not \
                         break there, so no break is made; let the grid's rows break with \
                         `row-breakable: true`"
                    ),
                ));
            }
        }
    }
    // The margin figures that reach into the body, with their tops where
    // the body's text stands, below the floats at its top.
    let bleeds: EcoVec<(Location, Abs)> = run
        .bleeds
        .iter()
        .filter(|(k, _, _)| *k < found.end)
        .map(|(_, note, e)| (note.location, floats.top + e.top))
        .collect();
    let last = run.leaves[..found.end]
        .iter()
        .rev()
        .find(|leaf| leaf.line.is_some());
    let out = PageOut {
        hash: content_hash(&fragment),
        fragment,
        aligned,
        baselines: baselines.into_iter().collect(),
        used,
        next,
        lines,
        rebroken,
        extended,
        reported,
        beside: (floats.entries.iter())
            .filter(|e| matches!(e.area, Some(Area::Wrap { .. })))
            .filter_map(|e| e.level.clone())
            .map(|level| BesideLine {
                paragraph: level.paragraph - start,
                ..level
            })
            .collect(),
        relaxed,
        overflow,
        queue,
        note_overflow,
        notes_height: found.notes.height,
        notes_left: (run.leaves[..found.end].iter())
            .filter_map(|leaf| leaf.container.as_ref())
            .any(|laid| laid.notes_left),
        reports,
        inner,
        wrap_moved: floats.moved(floats.entries.len()).into_iter().collect(),
        // A block that reaches into the margin column reaches to its side.
        sided: !bleeds.is_empty() || floats.sided() || !keepouts.is_empty(),
        unextended: run
            .unextended
            .iter()
            .filter(|(k, _)| *k < found.end)
            .map(|(_, span)| *span)
            .collect(),
        keepouts: keepouts.into_iter().collect(),
        margin_unplaced: notes
            .unplaced
            .iter()
            .filter(|(k, _)| *k < found.end)
            .map(|(_, span)| *span)
            .collect(),
        floats: waiting,
        toll: found.toll,
        stops,
        read: Extent::default(),
        // What the break costs, where the page ends inside the flow and is
        // not forced to (D-1125-1).
        cost: if found.forced {
            0.0
        } else {
            run.boundary(found.end).cost()
        }
        .to_bits(),
        last_line: last.map_or(Abs::zero(), |leaf| leaf.height()),
        last_leading: last
            .and_then(|leaf| leaf.line.as_ref())
            .map(|(info, _)| info.leading),
        handed: floats.handed_before(found.end),
        margin: margin.into_iter().collect(),
        point,
        bleeds,
        slices: slices.into_iter().collect(),
    };
    (out, run, found.read, at_break)
}
