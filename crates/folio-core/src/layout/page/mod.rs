//! The page builder (SPEC §7.1, §2.3): a build's flow broken into pages of
//! one master, front to back, and each page assembled into a fragment.
//!
//! **Breaking.** Each page is filled from where the previous one ended,
//! which may be inside a paragraph. Its builder breaks the paragraphs that
//! start on it into lines at the width of its region, through the
//! line-break cache; a paragraph it starts inside keeps the breaks of the
//! page it started on. It considers every boundary at which the page could
//! end, from its first line until the content would no longer fit in the
//! space left for it, the body less what the lines placed reserve at its
//! foot ([`Regions::reserve`]), and takes
//! the cheapest: the cost of a break is how empty it leaves the page
//! ([`FILL`] times the square of the empty fraction) plus the penalties of
//! the constraints it goes against ([`super::flow`]). Ties go to the later
//! break, a forced break ends the page where it stands, and the end of the
//! flow ends the last. In a PDF a page may end elsewhere, for the sake of
//! the pages after it ([`lookahead`]). No page is reconsidered once it is
//! broken, and where it ends depends on nothing before it but the state
//! coming into it, which is what makes the page cache and the convergence
//! short-circuit sound (§2.3). A leaf that does not fit on an empty page is placed anyway,
//! overflowing it, with a warning.
//!
//! **Fragments.** A page is a fragment of the master's size holding one
//! fragment for its body, which holds a fragment for each block on the
//! page, nested as the blocks are, with its background and borders, its
//! lines as glyph runs, its baselines and its keep data.
//!
//! **The flow state** has two parts (§2.3). The layout part
//! ([`LayoutPart`]) is where a page starts in its flow and the notes
//! carried over to it: it decides the page's breaks. The furniture part
//! ([`Furniture`]) is the page's number and the name of the master its
//! leaf asks for: it chooses the master, which places the body, and what
//! the header and footer print, but never moves a break.
//!
//! **The cache** ([`PageCache`]): each page's body, keyed on the size of
//! its master's body, the width of its region, the layout part coming into
//! it (whether it is the first, and where in the flow it starts: a leaf, or
//! a line of a paragraph broken at some width, with the notes carried
//! over), and the leaves and boundaries its builder read, from its first
//! leaf to the boundary after the last line it considered. A page whose
//! content is unchanged, wherever an edit has moved it, is found there and
//! not broken or assembled again, and keeps its body's content; it is then
//! dressed on its master, so a page that moved to the other side of a
//! two-sided document is only dressed again. Once a run finds a page of an
//! earlier run, it tries that run's next page first (the convergence
//! short-circuit).
//!
//! **Changed pages** ([`Pages::hashes`]): each page has a hash of what it
//! shows, computed once when it is assembled. It leaves out the sources
//! that fragments and glyphs name, whose span numbers a reparse may
//! renumber, so a page that looks the same after an edit has the same hash
//! wherever its source moved, and a watcher draws again only the pages
//! whose hash changed ([`Pages::changed`]); of the others, those whose
//! sources changed need only their span maps sent ([`Pages::remapped`])
//! (§2.3).

use std::collections::{HashMap, HashSet};
use std::fmt::{self, Debug, Formatter};
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    Abs, ContainerState, Fragment, FragmentItem, Location, Mark, Name, PageView, Point, Size, Value,
};
use folio_syntax::Span;

pub(crate) use self::assemble::redecorated;
pub use self::assemble::{rounded_shapes, ruled_lines};
use self::cache::RunPage;
use self::floats::{Limits, Waiting};
use self::lookahead::{Frame, Lookahead, Runs, Start};
use self::margin::NoteLines;
use super::cache::Cache;
use super::codes;
use super::container::Containers;
use super::flow::{
    Caches, CellOrigins, Constraint, Flow, NoteWidths, Origin, Setting, Sizes, Walk,
};
use super::footnote::Carried;
use super::furniture::{Furnish, Furnisher};
use super::master::PageMaster;
use super::math::{Images, InRow, LaidImage, shown_spans, state_items};
use super::paragraph::{ObjectMetrics, ParagraphLayout};
use super::{Lines, lines, report_lines};
use crate::component::ComponentHost;
use crate::db::{Build, Db, component_host};
use crate::diag::{self, Diagnostic};
use crate::fonts::{Fonts, fonts};
use crate::hash::Fx;
use crate::pipeline::slides::Slides;
use crate::pipeline::{resolution, step_styled};
use crate::resolve::PageNumbers;
use crate::style::{ComputedStyle, DeclValue, MasterStyle, NodeView, Properties, Styled};
use crate::text::{FurnitureKey, SpaceKind, Text, TextBlock, TextObject, furniture_text, text};

mod assemble;
mod cache;
pub(super) mod container;
pub(super) mod floats;
mod lookahead;
mod margin;
mod number;
mod run;
mod spread;

pub use self::cache::{PageCache, PageStats};
pub(super) use self::container::alone_height;
pub use self::number::PageNumber;
pub(super) use self::run::{PageRequest, Placing, Reach, Run};

/// How much a page's emptiness costs: an empty page would cost this much.
pub const FILL: f64 = 1_000.0;

/// How many calls of [`pages()`] a page is kept without being asked for.
const MAX_AGE: u64 = 16;

/// Lengths closer than this, in points, are equal.
const EPSILON: f64 = 1e-6;

/// A build's pages.
#[derive(Debug, Clone)]
pub struct Pages {
    /// The master every page is made from.
    pub master: PageMaster,
    /// The pages, at least one.
    pub pages: EcoVec<Page>,
    /// The label of each page of a deck shown step by step (SPEC §10.1):
    /// its slide, and its step where the slide has several; empty where
    /// each page is labelled with its number ([`deck_pages`]).
    pub labels: EcoVec<SlideLabel>,
    /// The transition of each slide of a deck that has one (SPEC §10.4,
    /// §11.1), with the index of the slide's first page; empty for a
    /// document that is not a deck ([`deck_pages`]).
    pub transitions: EcoVec<(usize, crate::pipeline::steps::Effect)>,
    /// The content hash of each page, in the order of [`Pages::pages`]:
    /// a hash of what the page shows, its geometry, glyphs and paint, and
    /// the faces its glyph runs name by index, that leaves out the sources
    /// its fragments and glyphs name. Two pages that look the same have
    /// the same hash, whatever their sources' span numbers. A face counts
    /// by where its file is, its names and its file's length, not its
    /// bytes: a font file replaced in place by one of the same length and
    /// names leaves the hashes as they were, so a watcher draws every page
    /// again when a font file changes.
    pub hashes: EcoVec<u64>,
    /// The page numbers the build's page-number references were set with
    /// (SPEC §2.3): those its layout pass was keyed by, or those the
    /// fixpoint settled on for the build itself. Empty when the build has
    /// none. The fixpoint keeps its own record of them; these tell a
    /// reader of the pages which numbers they show.
    pub page_refs: PageNumbers,
    /// The blocks whose content `hidden` or `space` left out, with
    /// the heights layout gave them (SPEC §6.3): what the Office writers
    /// measure with Folio's layout (§2.1). Each is found by its location
    /// and part; they are in the order layout built them, a space inside
    /// a cell or note with its cell's or note's flow, not document order.
    /// They are measured in the body of the document's master, as the
    /// Office writers lay pages out, whatever master the page that shows
    /// one has in PDF (SPEC §7.1).
    pub spaces: EcoVec<SpaceHeight>,
    /// The room that blocks with a `min-height` keep around their content
    /// where their `align-content` moves it (SPEC §7.2, D-1634-2), for the
    /// Office writers, measured as [`Self::spaces`] are.
    pub rooms: EcoVec<Room>,
    /// Where the content of each slide with an `align-content` other than
    /// `start` stands (SPEC §11.3, D-1634-1), in the order of the pages:
    /// those that a page holds whole.
    pub aligned: EcoVec<Aligned>,
}

/// The room a block with a `min-height` keeps around its content where its
/// `align-content` moves it (SPEC §7.2, D-1634-1). The spaces at the edges
/// of the content are none of it: layout drops them.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Room {
    /// The block's element.
    pub location: Location,
    /// The part of the element the block holds; `None` for its own block.
    pub part: Option<Name>,
    /// The room above the content, below the header a render template
    /// makes.
    pub above: Abs,
    /// The room below it.
    pub below: Abs,
}

/// Where the content of a slide stands on its page (`align-content`, SPEC
/// §11.3, D-1634-1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Aligned {
    /// The slide ([`crate::pipeline::slides::Slide::start`]).
    pub slide: Location,
    /// The area of its layout the content stands in, on a slide whose areas
    /// each hold blocks of their own (D-1640-1); `None` for content in the
    /// box around them.
    pub area: Option<Name>,
    /// The top of its content, what follows its title, from the top of the
    /// page's body.
    pub top: Abs,
    /// How far down it moved from where it would stand at the top.
    pub moved: Abs,
}

/// Equal when every field is: the pages' content hashes first, which a
/// page's content decides, so that pages an edit changed tell themselves
/// apart without a comparison of the pages before them, glyph by glyph, as
/// the query that lays them out compares them with what it gave before
/// (#973).
impl PartialEq for Pages {
    fn eq(&self, other: &Self) -> bool {
        // Every field, by name, so that a new one breaks the build here.
        let Pages {
            master,
            pages,
            labels,
            transitions,
            hashes,
            page_refs,
            spaces,
            rooms,
            aligned,
        } = self;
        *hashes == other.hashes
            && *master == other.master
            && *pages == other.pages
            && *labels == other.labels
            && *transitions == other.transitions
            && *page_refs == other.page_refs
            && *spaces == other.spaces
            && *rooms == other.rooms
            && *aligned == other.aligned
    }
}

impl Eq for Pages {}

impl Hash for Pages {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // As the derive did, every field by name in declaration order.
        let Pages {
            master,
            pages,
            labels,
            transitions,
            hashes,
            page_refs,
            spaces,
            rooms,
            aligned,
        } = self;
        master.hash(state);
        pages.hash(state);
        labels.hash(state);
        transitions.hash(state);
        hashes.hash(state);
        page_refs.hash(state);
        spaces.hash(state);
        rooms.hash(state);
        aligned.hash(state);
    }
}

/// The most `space-scale` and `space-allowance` multiply a space by, each:
/// more is taken as this, and the space fits the body anyway.
pub const MAX_ANSWER_SCALE: f64 = 100.0;

/// The height layout gave a block whose content `hidden` or `space`
/// left out, or the height the content of one with `display: overlay`
/// leaves empty (SPEC §6.3).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct SpaceHeight {
    /// The element instance of the block.
    pub location: Location,
    /// For a part's block, the part.
    pub part: Option<Name>,
    /// What keeps the space.
    pub kind: SpaceKind,
    /// How tall its content box is: for `hidden`, the border box of the
    /// content it held, measured in a discarded layout; for answer space,
    /// its ruled lines, its `space-height`, or its content's height times
    /// `space-scale`. At most the body's height, less the padding and
    /// borders of the block and of the blocks open around it, but for
    /// hidden content, ruled lines and answer space with
    /// `space-breakable: true`, which may be broken across pages. For
    /// `display: overlay`, what is left of it below the content: whole
    /// ruled lines, where it has them.
    pub height: Abs,
    /// For `display: overlay` over ruled lines, what lies over them, in
    /// order.
    pub over: EcoVec<Overlaid>,
    /// For `hidden`, where the content starts and where it ends with a
    /// display, what that takes there beside another one (SPEC §8.2,
    /// D-1981-1).
    pub in_row: (Option<InRow>, Option<InRow>),
    /// For `hidden`, the baseline from the top that the content's first line
    /// shares with the other cells of its row (SPEC §7.4, D-2057-1).
    pub first: Option<Abs>,
}

/// A paragraph, a display or anything else, such as a row of a table, that
/// lies over the ruled lines of its block's space (`display: overlay`,
/// SPEC §6.3).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Overlaid {
    /// A paragraph's source node.
    pub span: Span,
    /// A display's element instance, detached for anything else.
    pub location: Location,
    /// A paragraph's lines, as they stand on the ruled lines.
    pub lines: Option<Arc<ParagraphLayout>>,
    /// The width a paragraph's lines are set in.
    pub width: Abs,
    /// How far below the top of the block's content it starts.
    pub top: Abs,
    /// How far below it it ends, with what a block that it ends leaves
    /// empty of its `min-height`.
    pub end: Abs,
}

impl Pages {
    /// The page each element instance of `targets` starts on, by index,
    /// in the order given: the first page with a box of it, or `None`
    /// where no page has one, as for an inline element, whose text is set
    /// in its paragraph's lines without a box of its own. This is the map
    /// from locations to pages that page-number references read.
    pub fn pages_of(&self, targets: &[Location]) -> Vec<Option<usize>> {
        // Each target's index, looked up but never iterated.
        let mut index_of: HashMap<Location, Vec<usize>> = HashMap::new();
        for (i, target) in targets.iter().enumerate() {
            index_of.entry(*target).or_default().push(i);
        }
        let mut found: Vec<Option<usize>> = vec![None; targets.len()];
        let mut left = targets.len();
        for (index, page) in self.pages.iter().enumerate() {
            if left == 0 {
                break;
            }
            visit(&page.fragment, &mut |location| {
                if let Some(indices) = index_of.remove(&location) {
                    for i in indices {
                        found[i] = Some(index);
                        left -= 1;
                    }
                }
            });
        }
        found
    }

    /// The indices of the pages that differ from those of `before` by
    /// their content hash: pages whose hash changed, and pages that
    /// `before` did not have. These are the pages a watcher draws again.
    /// Pages that `before` had beyond the last of these are gone, which
    /// their numbers tell.
    pub fn changed(&self, before: &Pages) -> Vec<usize> {
        self.hashes
            .iter()
            .enumerate()
            .filter(|&(i, hash)| before.hashes.get(i) != Some(hash))
            .map(|(i, _)| i)
            .collect()
    }

    /// The indices of the pages that show what the same page of `before`
    /// showed, by their content hash, but name other sources: an edit
    /// renumbered the spans of what they show, or moved it to another
    /// file. A watcher need not draw them again, but must send their new
    /// span maps, or clicks on them would lead to the old sources.
    pub fn remapped(&self, before: &Pages) -> Vec<usize> {
        self.pages
            .iter()
            .zip(&before.pages)
            .enumerate()
            .filter(|&(i, (page, old))| {
                self.hashes.get(i) == before.hashes.get(i) && !same(&page.fragment, &old.fragment)
            })
            .map(|(i, _)| i)
            .collect()
    }
}

/// Calls `f` with the location of a fragment and of every fragment and
/// object box inside it, in painting order.
fn visit(fragment: &Fragment, f: &mut dyn FnMut(Location)) {
    let location = fragment.location();
    if location != Location::DETACHED {
        f(location);
    }
    for (_, item) in &fragment.items {
        match item {
            // A copy shows content whose page is the first that shows it.
            FragmentItem::Group(group) if group.artifact => {}
            FragmentItem::Group(group) => visit(group, f),
            FragmentItem::Object(object) => f(object.location),
            _ => {}
        }
    }
}

/// Whether two fragments are equal: at once where they share their items,
/// as a page taken from the cache shares them with the page it was, or
/// else by comparing their content.
fn same(a: &Fragment, b: &Fragment) -> bool {
    let fields = a.size == b.size
        // Span maps name sources, not instances.
        && a.source == b.source
        && a.first_baseline == b.first_baseline
        && a.last_baseline == b.last_baseline
        && a.keep_with_next == b.keep_with_next
        && a.break_penalty_after == b.break_penalty_after
        && a.artifact == b.artifact
        && a.one_column == b.one_column;
    if !fields || a.items.len() != b.items.len() {
        return false;
    }
    if a.items.as_ptr() == b.items.as_ptr() {
        return true;
    }
    // A page is dressed again on each run, so its body, which the page
    // cache shares, is compared by pointer one level down.
    a.items.iter().zip(&b.items).all(|((p, x), (q, y))| {
        p == q
            && match (x, y) {
                (FragmentItem::Group(x), FragmentItem::Group(y)) => same(x, y),
                _ => x == y,
            }
    })
}

/// One page.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Page {
    /// The page: a fragment of the master's size, holding the body's
    /// fragment at the body's position.
    pub fragment: Fragment,
    /// The lines on the page, in order.
    pub lines: EcoVec<LineRef>,
    /// The paragraphs of `lines` that a layout container's child flow sets
    /// (SPEC §3.3), in order, once each: their lines are numbered as the
    /// container's regions break them, not as [`lines`](super::lines)
    /// breaks them at the body's width.
    pub contained: EcoVec<usize>,
    /// Its master (SPEC §7.1).
    pub master: PageMaster,
    /// The baselines of the body's lines of text, from the page's top, in
    /// order: what a preview checks against the master's baseline grid
    /// (SPEC §7.3), with those of the layout containers on it. The lines
    /// of a grid's cells, displays, objects and floats are not among them.
    /// Not part of the page's content hash, which its fragment gives.
    pub baselines: EcoVec<Abs>,
    /// The paragraphs that start on the page and were broken at another
    /// width than [`Lines`](super::Lines) broke them at, or with sized
    /// objects (beside a `wrap` float, in an extended block), as indices
    /// into the build's text: the typing fast path leaves them to the full
    /// path.
    pub rebroken: EcoVec<usize>,
    /// The `wrap` floats of the page that stand beside their own paragraphs,
    /// each with the line it is level with (SPEC §7.7, D-1778-1), in order:
    /// what Word anchors them by. Not part of the page's content hash, which
    /// its fragment gives.
    pub beside: EcoVec<BesideLine>,
    /// The boxes its master's backdrop reserves by name (`region:`, SPEC
    /// §7.1). Not part of the page's content hash.
    pub regions: EcoVec<super::ReservedRegion>,
    /// The name of its master (SPEC §7.1): the named master its content
    /// asks for, `blank` for a padding page, `None` for the default
    /// master. Not part of the page's content hash.
    pub master_name: Option<EcoString>,
    /// Its number (SPEC §7.1, D-881-1). Not part of the page's content
    /// hash, which its furniture gives where it prints it.
    pub number: PageNumber,
    /// Its furniture, part by part, as it is drawn in [`Page::fragment`]
    /// (#1638): what PowerPoint writes as text boxes of each slide. Not
    /// part of the page's content hash, which its fragment gives.
    pub furniture: EcoVec<super::FurniturePart>,
    /// The backdrop its master draws (SPEC §7.1), as the style stage computed
    /// it for the page's master: what PowerPoint writes on a slide whose
    /// backdrop is not its PowerPoint master's (#1638). Not part of the
    /// page's content hash, which its fragment gives.
    pub backdrop: Option<Arc<crate::style::PageBackdrop>>,
    /// The page with what `visibility: hidden` hides still on it, where it
    /// hides something of a live build's page (SPEC §10.5, D-1712-1): what
    /// a state that shows it is painted from. It is never shown itself. Not
    /// part of the page's content hash, which its fragment gives.
    pub whole: Option<Fragment>,
}

/// A line of a build's text.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct LineRef {
    /// The paragraph, as an index into the build's text.
    pub paragraph: usize,
    /// The line of the paragraph.
    pub line: usize,
}

/// A `wrap` float beside the paragraph it is written in or before, and the
/// line of that paragraph it is level with (SPEC §7.7, D-1778-1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct BesideLine {
    /// The float's instance.
    pub location: Location,
    /// The paragraph, as an index into the build's text.
    pub paragraph: usize,
    /// The line of the paragraph.
    pub line: usize,
    /// How many lines the text that wraps around the float moved the line
    /// down by: where it stood before the float joined the page is the line
    /// `pushed` above it.
    pub pushed: usize,
    /// How far the top of the float is below the line's baseline: negative
    /// above it.
    pub top: Abs,
    /// How far the top of the float is below the top of the paragraph's
    /// first line.
    pub below: Abs,
    /// How far the line reaches above its baseline.
    pub ascent: Abs,
    /// How far the line reaches below its baseline.
    pub descent: Abs,
}

/// Where a page starts in the flow, or a note on a page in its own flow:
/// the first slice of the layout part of the flow state (SPEC §2.3), which
/// the queue of notes carried over completes ([`Carried`]). It is small,
/// `Eq` and hashes stably, so that it can key the page cache.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct State {
    /// The leaf of the flow the page starts in.
    pub(in crate::layout) item: usize,
    /// The line of that leaf's paragraph the page starts at: zero at the
    /// start of a leaf.
    pub(in crate::layout) line: usize,
    /// The width of the region the paragraph was broken in when the page
    /// starts inside it, else zero: a paragraph keeps the breaks of the
    /// region it starts in.
    pub(in crate::layout) width: Abs,
    /// For the rest of a footnote whose paragraph was broken again on a page
    /// of another width (SPEC §7.8), the byte of its text those lines start
    /// at, from which `line` counts; else zero.
    pub(in crate::layout) start: usize,
    /// When the page starts inside a band of a grid (SPEC §7.4), where
    /// each of its cells continues; else empty.
    pub(in crate::layout) band: EcoVec<CellAt>,
    /// When the page starts inside a layout container that broke on the
    /// page before (SPEC §3.3), where it continues.
    pub(in crate::layout) container: Option<ContainerState>,
    /// When the page starts inside a paragraph that the page before wrapped
    /// around a float (SPEC §7.7), the slot of each of its lines, which
    /// keep their breaks; else empty.
    pub(in crate::layout) slots: EcoVec<super::paragraph::LineSlot>,
    /// Inside content over the ruled lines of a space (SPEC §6.3), how tall
    /// each layout container in it was on the pages before, by how many
    /// leaves before the one the page starts in it is: the space's empty
    /// lines after it are counted by it.
    pub(in crate::layout) sets: EcoVec<(usize, Abs)>,
}

/// The layout part of the flow state coming into a page (SPEC §2.3): what
/// decides its breaks. It is where the page starts in its flow and the
/// notes carried over to it; it is `Eq`, hashes stably and holds positions
/// and shared notes, never fragments. The page cache finds a page by it,
/// with the size of the master's body, the region's width and the leaves
/// the page read (`cache::Entry::matches`), and two runs that reach equal
/// states over the same flow break the rest alike.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
struct LayoutPart {
    /// Where the page starts.
    state: State,
    /// The notes carried over to it (SPEC §7.8).
    queue: EcoVec<Carried>,
    /// The floats waiting for it (SPEC §7.5).
    floats: EcoVec<Waiting>,
}

/// The furniture part of the flow state of a page (SPEC §2.3): what
/// dresses it but never moves a break. Its number, counted from 1, says
/// whether it is the first and its side; the name of the master its leaf
/// asks for chooses its master's style. Pages whose furniture part alone
/// differs from a run before are found in the page cache and dressed
/// again: their masters place their bodies and print their headers and
/// footers.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
struct Furniture {
    /// The page's number, counted from 1.
    number: usize,
    /// The name of the master its leaf asks for: `None` for the default
    /// master.
    master: Option<EcoString>,
}

impl Furniture {
    /// Whether the page is the first.
    fn first(&self) -> bool {
        self.number == 1
    }

    /// Whether it is a left-hand page: an even one.
    fn left(&self) -> bool {
        self.number.is_multiple_of(2)
    }
}

/// Where a cell of a band continues on the next page: where in its flow,
/// and how far below the top of the band's part there it starts, for a
/// cell of a later row that has not started yet.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct CellAt {
    state: State,
    wait: Abs,
}

impl CellAt {
    /// How tall a cell is through each leaf of `run`, its flow read from
    /// where it stands, from the top of the read: below what it waits,
    /// from the top of its box or where it continues, to the bottom of the
    /// leaf with what ends there. A break inside the cell drops the
    /// spaces and leading there; its own box's padding and border stay at
    /// its ends.
    fn wait_heights(&self, run: &mut Run<'_>) -> Vec<Abs> {
        let mut n = 0;
        while run.get(n).is_some() {
            n += 1;
        }
        if n == 0 {
            return Vec::new();
        }
        let start = if self.state == State::START {
            Walk::Start
        } else {
            Walk::Top
        };
        let mut y = self.wait + run.leaves[0].before.walk(start, |_, _| {});
        let mut out = Vec::with_capacity(n);
        for j in 0..n {
            y += run.leaves[j].height();
            let after = run.boundary(j + 1);
            let how = if j + 1 == n { Walk::End } else { Walk::Bottom };
            out.push(y + after.walk(how, |_, _| {}));
            if j + 1 < n {
                y += after.gap();
            }
        }
        out
    }
}

impl State {
    /// The start of the flow.
    pub(super) const START: Self = Self {
        item: 0,
        line: 0,
        width: Abs::zero(),
        start: 0,
        band: EcoVec::new(),
        container: None,
        slots: EcoVec::new(),
        sets: EcoVec::new(),
    };

    /// The end of a flow of `len` leaves.
    fn end(len: usize) -> Self {
        Self {
            item: len,
            ..Self::START
        }
    }
}

/// A line on a page as its builder records it: its leaf counted from the
/// page's first, the line of its paragraph, and for a line of a cell of a
/// band, the path to it ([`CellLine::path`](run::CellLine::path)); for a
/// line of a layout container's child flow, the path `(0, leaf)` into the
/// child flow, and on from there (SPEC §3.3).
type PageLine = (usize, usize, Option<EcoVec<(usize, usize)>>);

/// A page as its builder made it: it does not depend on where in the flow
/// the page is.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
struct PageOut {
    fragment: Fragment,
    /// The baselines of the body's lines of text, from the top of the body,
    /// in order ([`Page::baselines`]).
    baselines: EcoVec<Abs>,
    /// How tall the content is, from the top of the body: to the foot of
    /// its last block, or the whole body where notes are set at its foot.
    used: Abs,
    /// The content hash of the fragment ([`content_hash`]).
    hash: u64,
    /// What the page costs a path of pages ([`lookahead`]), whether it ends
    /// at a forced break or at the end of the flow, and what it read of the
    /// flow.
    toll: run::Toll,
    stops: bool,
    read: cache::Extent,
    /// Where the next page starts: its leaf counted from the page's first,
    /// and its line and width as in [`State`].
    next: State,
    /// The lines on the page: each a leaf counted from the page's first,
    /// the line of its paragraph, and for a line of a cell of a band
    /// (SPEC §7.4), the cell and the leaf of the cell's flow.
    lines: EcoVec<PageLine>,
    /// The paragraphs that start on the page and were broken at a width
    /// other than the one the flow was built for, or with sized objects,
    /// each a leaf counted from the page's first: their lines' diagnostics
    /// are the page's to report.
    rebroken: EcoVec<(usize, Arc<ParagraphLayout>)>,
    /// The bands that start on the page of tables in blocks that ask for an
    /// extent (`extend`), each a leaf counted from the page's first and the
    /// band at the width it is set at: their diagnostics too.
    extended: EcoVec<(usize, Arc<super::flow::Band>)>,
    /// What it reports of what it sets at the width it sets it at: the tables
    /// in blocks that ask for an extent, in the regions of layout containers
    /// and in notes, and what notes hold.
    reported: Reports,
    /// As [`Page::beside`], the paragraphs leaves counted from the page's
    /// first.
    beside: EcoVec<BesideLine>,
    /// The constraints the break after the page goes against.
    relaxed: EcoVec<Constraint>,
    /// The source of the leaf that overflows the page, and by how much.
    overflow: Option<(Span, Abs)>,
    /// The notes the page carries over to the next, in order (SPEC §7.8).
    queue: EcoVec<Carried>,
    /// The source of a footnote that overflows the page, and by how much.
    note_overflow: Option<(Span, Abs)>,
    /// How tall the notes at its foot are with the separator.
    notes_height: Abs,
    /// Whether a layout container on it left out notes of its regions.
    notes_left: bool,
    /// What else the page reports as `page-overflow` warnings: problems of
    /// the layout containers on it (SPEC §3.3) and page breaks it could not
    /// make, each with its source.
    reports: EcoVec<(Span, EcoString)>,
    /// The `wrap` floats anchored on the page that fit beside none of its
    /// text and wait for the top of the next (SPEC §7.7).
    wrap_moved: EcoVec<Span>,
    /// For each layout container the page sets, the path to it, its leaf
    /// counted from the page's first and, for one nested in another's
    /// child flow, its leaves of the child flows it is nested in, and the
    /// leaves of its child flow it sets there (#1185).
    inner: EcoVec<(EcoVec<usize>, EcoVec<usize>)>,
    /// The floats the page leaves waiting for the next, in order (SPEC
    /// §7.5).
    floats: EcoVec<Waiting>,
    /// For a region of a layout container, the floats handed back to the
    /// page builder, each with how far below the region's top it left the
    /// child flow (D-1121-1).
    handed: EcoVec<(Arc<super::flow::Float>, Abs)>,
    /// What the break after the page costs, as the bits of the penalty of
    /// the boundary it falls at: zero where the flow ends or a break is
    /// forced there (`FlowPiece::cost`, D-1125-1).
    cost: u64,
    /// The height of the page's last line of text, zero where it has none.
    last_line: Abs,
    /// The leading of that line's paragraph.
    last_leading: Option<Abs>,
    /// The sidenotes anchored on the page, set in its margin column, each
    /// with the heights of its anchor line from the top of the body (SPEC §7.6).
    margin: EcoVec<(Arc<super::flow::Note>, super::flow::Level)>,
    /// The first baseline of the leaves its request seeks
    /// ([`PageRequest::sought`](run::PageRequest::sought)).
    point: Option<Abs>,
    /// The margin figures anchored on the page that reach into the body
    /// (`bleed`, SPEC §7.6): the margin column sets them where their
    /// anchors put them, as the text beside them wraps around them.
    bleeds: EcoVec<(Location, Abs)>,
    /// The margin notes anchored in table cells on the page, and in the
    /// layout containers inside them, which no margin column sets (SPEC
    /// §7.6, D-81-1).
    margin_unplaced: EcoVec<Span>,
    /// Whether its layout depends on its side: it places a `wrap` float
    /// against its inner or outer side, or a margin figure that reaches
    /// into the body, or a block that reaches into its margin column
    /// (SPEC §7.1, §7.6, §7.7).
    sided: bool,
    /// The blocks on the page that ask for a margin column it does not
    /// have on their side, by their source (SPEC §7.1).
    unextended: EcoVec<Span>,
    /// Where the content of the slide it holds stands, if it aligns it
    /// (`align-content`, SPEC §11.3).
    aligned: EcoVec<Aligned>,
    /// The stretches of the margin column that blocks reaching into it
    /// cover, from the top of the body: no margin note stands there
    /// (SPEC §7.6).
    keepouts: EcoVec<assemble::Keepout>,
    /// The slices of blocks broken across pages that cut their backdrops
    /// at their breaks, drawn once every page is laid out (SPEC §5.3).
    slices: EcoVec<assemble::Slice>,
}

/// Test hooks for the regions the page builder fills, standing in for
/// what will make them vary: masters chosen by rules and names, floats
/// and footnotes (SPEC §7.1, §7.8). Without hooks, every page has the
/// document's master and its body.
#[derive(Copy, Clone, Default)]
pub struct Regions<'a> {
    /// The width of the body of each page, by the page's index, where it
    /// is not the master's. Blocks are as much narrower or wider as the
    /// body is, and a paragraph that starts on the page is broken at its
    /// width.
    pub width: Option<&'a dyn Fn(usize) -> Abs>,
    /// The master of each page, by the page's index, where it is not the
    /// document's, as masters chosen by rules and by name will give
    /// (SPEC §7.1). Tables, measured spaces and `min-height` are laid out
    /// in the body of each page's master, and a paragraph that starts on
    /// a page is broken at its width.
    pub master: Option<&'a dyn Fn(usize) -> PageMaster>,
    /// The space a line reserves at the foot of the page it is placed on,
    /// as a footnote will: the body's height left for the flow shrinks by
    /// it as the page is filled, and a line that does not fit with what it
    /// reserves moves to the next page.
    pub reserve: Option<&'a dyn Fn(LineRef) -> Abs>,
    /// The size of an inline object, by the element it stands for, as
    /// maths and images will have once they are laid out (SPEC §7.2,
    /// §8.2). A paragraph with sized objects is broken again with them,
    /// and its lines are as tall as its objects reach; an object without a
    /// size is as wide as nothing and drawn as nothing.
    pub object: Option<&'a SizeObject<'a>>,
    /// The size of the content of a block that holds no paragraphs, as a
    /// display will have: the block's content is then a box of that size,
    /// at the start of its content box.
    pub block: Option<&'a SizeBlock<'a>>,
    /// The pages, by index, that make no progress, as a mistake of the
    /// page builder would (#836): such a page is laid out and kept as
    /// drawn, with what it set, but layout goes on from where it started,
    /// so that the check for pages that make no progress takes over. It
    /// exercises that check only.
    pub stall: Option<&'a dyn Fn(usize) -> bool>,
    /// Receives, when layout ends, where the check for pages that make no
    /// progress left something out (#836): what the `pages` query reports
    /// as `layout-stuck`, which [`paginate`] does not report.
    pub stuck: Option<&'a std::cell::RefCell<Vec<Span>>>,
}

/// A hook that sizes an inline object by the element it stands for
/// ([`Regions::object`]).
pub type SizeObject<'a> = dyn Fn(&TextObject) -> Option<ObjectMetrics> + 'a;

/// A hook that sizes the content of a block that holds no paragraphs
/// ([`Regions::block`]).
pub type SizeBlock<'a> = dyn Fn(&TextBlock) -> Option<Size> + 'a;

impl Debug for Regions<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Regions")
            .field("width", &self.width.is_some())
            .field("master", &self.master.is_some())
            .field("reserve", &self.reserve.is_some())
            .field("object", &self.object.is_some())
            .field("block", &self.block.is_some())
            .field("stall", &self.stall.is_some())
            .field("stuck", &self.stuck.is_some())
            .finish()
    }
}

/// The pages of a build, or `None` when the document could not be styled.
/// Reports constraints that a page break had to relax, and content that
/// does not fit on a page. Where every master's body has the default
/// master's width, [`lines`] reports the lines of every paragraph as it
/// broke them; where they differ, this query reports each paragraph, grid
/// and display at the width of the body it is first placed in, and what no
/// page places, such as the paragraphs of footnotes, at the default
/// master's. A paragraph that continues onto a page of another width keeps
/// the breaks of the page it started on, and is reported with them. The
/// page builder also reports the lines of paragraphs that a
/// region breaks again at another width, such as one that continues onto a
/// page of another width.
///
/// The pages carry the page numbers their page-number references were set
/// with ([`Pages::page_refs`]); the fixpoint finds where they put each
/// target ([`Pages::pages_of`], [`crate::pipeline::settle`]). A layout
/// pass of the fixpoint reports nothing here: the build reports what its
/// own layout finds.
#[salsa::tracked(returns(ref))]
pub fn pages(db: &dyn Db, build: Build<'_>) -> Option<Pages> {
    // The lines at the master's widths, broken in parallel: what the page
    // builder reads wherever a region has those widths.
    let lines = lines(db, build).as_ref()?;
    let text = text(db, build).as_ref()?;
    let styled = step_styled(db, build)?;
    let props = &styled.properties;
    let fonts = fonts(db, build.project(db));
    let (master, requested) = PageMaster::checked(&styled.page, props);
    let quiet = build.is_pass(db);
    if !quiet {
        // Each master's size, reported once at each declaration that
        // asked for a size outside PDF's limits.
        let mut reported = HashSet::new();
        if let Some(requested) = requested {
            let view = crate::style::master_view(None, false, false);
            report_page_size(
                db,
                build,
                view,
                master,
                requested,
                text.root.span,
                &mut reported,
            );
        }
        for style in &styled.masters {
            if let (master, Some(requested)) = PageMaster::checked(&style.page, props) {
                let view = crate::style::master_view(style.name.as_ref(), style.first, style.left);
                report_page_size(
                    db,
                    build,
                    view,
                    master,
                    requested,
                    text.root.span,
                    &mut reported,
                );
            }
        }
    }
    let project = build.project(db);
    let furnish = |style: &ComputedStyle, part: Option<&Name>, text: &str| {
        let key = FurnitureKey::new(
            db,
            build,
            style.clone(),
            part.cloned(),
            EcoString::from(text),
        );
        furniture_text(db, key).as_ref()
    };
    let draw = |drawing: &crate::style::TemplateDrawing| draw_furniture(db, build, drawing);
    let backdrop = |backdrop: &Arc<crate::style::PageBackdrop>| {
        crate::text::text_page_backdrop(
            db,
            crate::text::PageBackdropKey::new(db, build, backdrop.clone()),
        )
        .as_ref()
    };
    let host = component_host(db, project);
    let doc = doc_fields(db, build);
    let deck = deck_sections(db, build);
    if !quiet {
        report_furniture_clashes(db, host.as_ref(), text.root.span);
    }
    let containers = Containers::new(host.as_ref(), styled, build.target(db));
    let call_furniture = |c: &folio_component::Registered, function: &str, page: &PageView| {
        call_furniture(db, project, c, function, page)
    };
    let slides = aligning(db, build);
    let input = Input {
        text,
        lines,
        props,
        fonts,
        master,
        styled,
        furnish: Some(&furnish),
        draw: Some(&draw),
        backdrop: Some(&backdrop),
        containers: &containers,
        host: host.as_ref(),
        call_furniture: Some(&call_furniture),
        lang: eco_format!("{}", project.manifest(db).project.lang.v),
        slides: slides.as_ref(),
        doc: &doc,
        deck: deck.as_ref(),
        look_ahead: may_look_ahead(db, build) && deck.is_none() && slides.is_none(),
    };
    let page_refs = resolution(db, build)
        .map(|r| r.pages.clone())
        .unwrap_or_default();
    let mut overfull = HashSet::new();
    let (pages, _, placements) = build_pages(
        &input,
        db.layout_cache(),
        db.page_cache(),
        Regions::default(),
        None,
        // An edit stops the query between pages (SPEC §2.3).
        &mut || db.unwind_if_revision_cancelled(),
        &mut |out, rebroken| {
            if quiet {
                return;
            }
            report(db, out, &mut overfull);
            for (paragraph, layout) in rebroken {
                report_lines(
                    db,
                    project,
                    props,
                    &text.paragraphs[*paragraph],
                    layout,
                    &[],
                );
            }
        },
    );
    if !quiet {
        for span in &placements.margin_overflow {
            diag::report(
                db,
                Diagnostic::warning(
                    *span,
                    "this margin note does not fit in its margin column, and is set \
                     overflowing it",
                )
                .with_code(codes::PAGE_OVERFLOW)
                .with_hint("shorten the note, or widen the margin column"),
            );
        }
        if spread::in_spreads(&styled.page, props) {
            report_spreads(db, &spread::crossings(text, props, &pages));
        }
        report_slide_overflow(db, build, &pages);
        for span in &placements.stuck {
            diag::report(
                db,
                Diagnostic::error(
                    *span,
                    "the page builder made no progress here, so layout left this out to go on",
                )
                .with_code(codes::LAYOUT_STUCK)
                .with_hint("this is a bug in Folio: please report it with this document"),
            );
        }
        // In the order of their pages, each once.
        let mut seen = HashSet::new();
        for &(span, why) in &placements.margin_errors {
            if !seen.insert(span) {
                continue;
            }
            let (message, hint): (EcoString, &str) = match why {
                Unplaced::NoColumn => (
                    "this margin note has no margin column to stand in: its page sets no \
                     `margin-column`"
                        .into(),
                    "give the page a margin column, such as \
                     `page { margin-outer: 45mm; margin-column: outer, width 32mm; }`, or set \
                     the note in the text with `placement: here`",
                ),
                Unplaced::Narrow => (
                    "this margin note does not fit its page's margin column, which is narrower \
                     than its `note-min-width`"
                        .into(),
                    "widen the `margin-column`, lower `note-min-width`, or set the note in the text \
                     with `placement: here`",
                ),
                Unplaced::Nested => (
                    "this margin note is inside another note, a table cell or a layout \
                     container, where no margin column sets it"
                        .into(),
                    "move the note out into the text",
                ),
                Unplaced::TooTall(height) => (
                    eco_format!(
                        "this margin figure does not fit the margin: it is taller than its \
                         page's margin column, which is {:.1}pt tall",
                        height.to_pt()
                    ),
                    "make the figure smaller, or set it as a figure in the text",
                ),
            };
            diag::report(db, Diagnostic::error(span, message).with_hint(hint));
        }
        // Each block once, where it first meets a page without the margin
        // column it asks for.
        let mut seen = HashSet::new();
        for &span in &placements.unextended {
            if seen.insert(span) {
                diag::report(
                    db,
                    Diagnostic::warning(
                        span,
                        "this block's `extend` has no effect on some of its pages, which have no \
                         margin column on that side",
                    )
                    .with_code(codes::EXTEND_IGNORED)
                    .with_hint("give those pages' master a `margin-column` on that side"),
                );
            }
        }
        for &span in &placements.margin_displaced {
            diag::report(
                db,
                Diagnostic::warning(
                    span,
                    "this margin note stands below its anchor: a block that reaches into the \
                     margin column takes the place beside it",
                )
                .with_code(codes::NOTE_DISPLACED)
                .with_hint("anchor the note outside the wide block, or before it"),
            );
        }
        // Each note once, however often its element is made.
        let mut seen = HashSet::new();
        for (span, part) in &placements.margin_no_part {
            if seen.insert((*span, part)) {
                diag::report(
                    db,
                    Diagnostic::warning(
                        *span,
                        eco_format!(
                            "this element has no part `{part}` in a block of its own, which its \
                             `align-point` names, so it stands by its first baseline"
                        ),
                    )
                    .with_code(codes::ALIGN_POINT)
                    .with_hint(eco_format!(
                        "give it a `{part}`, or set another `align-point` for it"
                    )),
                );
            }
        }
        for span in &placements.margin_lost {
            diag::report(
                db,
                Diagnostic::warning(
                    *span,
                    "this margin note is not placed: it does not fit beside its anchor, and no \
                     later page has a margin column",
                )
                .with_code(codes::PAGE_OVERFLOW)
                .with_hint("shorten the note, or give the pages after it a margin column"),
            );
        }
    }
    let in_notes = super::PlacedInNotes::of(text, props, &containers);
    // The page builder reports the lines of the paragraphs of extended
    // blocks at the width it sets them in (SPEC §7.1).
    let extended = super::Extended::of(text, props, &containers);
    // Where the masters' bodies differ in width, each paragraph, grid and
    // display is reported at the width of the body its flow was built for,
    // where it was first placed, and what no page placed, such as the
    // paragraphs of footnotes, at the default master's (#690).
    if !quiet && super::masters_vary(styled, props) {
        let at = |width: Abs| {
            super::lines_at(
                text,
                props,
                fonts,
                lines.maths.clone(),
                db.layout_cache(),
                &containers,
                width,
                super::flow::GridRegions::Pages,
                &mut || db.unwind_if_revision_cancelled(),
            )
        };
        for (width, paragraphs, blocks) in &placements.placed {
            let computed;
            let broken = match placements.brokens.iter().find(|(w, _)| w == width) {
                Some((_, broken)) => broken,
                None => {
                    computed = at(*width);
                    &computed
                }
            };
            super::report_broken(
                db,
                project,
                props,
                text,
                broken,
                &|p| paragraphs.contains(&p) && !extended.paragraphs.contains(&p),
                &|l| {
                    blocks.contains(&l)
                        && !extended.grids.contains(&l)
                        && !in_notes.blocks.contains(&l)
                },
            );
        }
        let broken = at(master.body.size.width);
        super::report_broken(
            db,
            project,
            props,
            text,
            &broken,
            &|p| {
                !in_notes.paragraphs.contains(&p)
                    && !extended.paragraphs.contains(&p)
                    && !placements.placed.iter().any(|(_, ps, _)| ps.contains(&p))
            },
            &|l| {
                !extended.grids.contains(&l)
                    && !in_notes.blocks.contains(&l)
                    && !placements.placed.iter().any(|(_, _, bs)| bs.contains(&l))
            },
        );
    }
    if !quiet {
        report_tables(db, &placements.margin_overfull, &mut overfull);
    }
    // The lines of margin notes, at the width of the margin column they are
    // set in, and those of the tables in footnotes, at the width of the page
    // that sets them (SPEC §7.6, §7.9).
    if !quiet && (!in_notes.paragraphs.is_empty() || !placements.note_displays.is_empty()) {
        // Never the content that spaces measure, which is not shown (SPEC
        // §6.3).
        let (measured, measured_blocks) = super::measured_content(text);
        // In the order of the text, as other lines are reported.
        let mut order: Vec<usize> = (in_notes.paragraphs)
            .iter()
            .copied()
            .filter(|i| !measured.contains(i))
            .collect();
        order.sort_unstable();
        for i in order {
            for set in placements.note_lines.get(&i).into_iter().flatten() {
                let paragraph = &text.paragraphs[i];
                report_lines(db, project, props, paragraph, &set.layout, &set.objects);
            }
        }
        for (location, by) in &placements.note_displays {
            let display = text.maths.iter().find(|m| m.location == *location);
            if let Some(display) = display.filter(|_| !measured_blocks.contains(location)) {
                diag::report(db, super::overfull_display(display.span, *by));
            }
        }
    }
    Some(Pages { page_refs, ..pages })
}

/// The slides whose content a build aligns (`align-content`, SPEC §11.3,
/// D-1634-1).
struct Aligning<'a> {
    slides: &'a Slides,
    /// Where the content stands at each slide's last step, which every step
    /// takes, so that content stays still as steps add to it; a slide that
    /// is not among them stays at the top at every step. `None` where each
    /// slide places its own.
    last: Option<EcoVec<Aligned>>,
}

/// The slides whose content a build aligns, if it has any. The build of the
/// last step places its own, and so does a layout pass, which the last
/// step's build is resolved after: where a slide's content stands on its
/// page changes no page number.
fn aligning<'db>(db: &'db dyn Db, build: Build<'db>) -> Option<Aligning<'db>> {
    let slides = crate::pipeline::sequence(db, build)
        .as_ref()?
        .slides
        .as_ref()?;
    let last = slides
        .slides
        .iter()
        .filter(|slide| slide.aligns())
        .map(|slide| slide.steps)
        .max()?;
    let own =
        last <= 1 || build.pass(db).is_some() || build.step(db).is_some_and(|step| step >= last);
    // A step past a slide's last is its last ([`Build::step`]).
    let last = (!own).then(|| {
        pages(db, build.base(db).with_step(db, last))
            .as_ref()
            .map(|pages| pages.aligned.clone())
            .unwrap_or_default()
    });
    Some(Aligning { slides, last })
}

/// The first pages of a build ([`pages_through`]).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct FirstPages {
    /// The pages laid out: the first pages of what [`pages()`] gives, the
    /// same in every respect, through the page asked for or to the end.
    pub pages: Pages,
    /// Whether they are all the build's pages.
    pub complete: bool,
}

/// Where each slide of a deck starts in its pages: the page of the box of
/// its `#slide` element, or of its heading for a section-header slide,
/// found in one walk of the pages, or the first page for the first slide;
/// `None` for a later slide that has none, as a slide that shows nothing
/// has none.
pub fn slide_starts(pages: &Pages, slides: &Slides) -> Vec<Option<usize>> {
    let all: Vec<Location> = slides.slides.iter().map(|slide| slide.start).collect();
    pages
        .pages_of(&all)
        .into_iter()
        .enumerate()
        .map(|(i, first)| first.or((i == 0).then_some(0)))
        .collect()
}

/// The pages each slide of a deck takes, from where it starts to where
/// the next starts ([`slide_starts`]).
fn slide_ranges(pages: &Pages, slides: &Slides) -> Vec<std::ops::Range<usize>> {
    let firsts = slide_starts(pages, slides);
    (0..firsts.len())
        .map(|i| match firsts[i] {
            Some(first) => {
                let next = firsts[i + 1..]
                    .iter()
                    .flatten()
                    .next()
                    .copied()
                    .unwrap_or(pages.pages.len());
                first..next.max(first)
            }
            None => 0..0,
        })
        .collect()
}

/// The label of a page of a deck (SPEC §10.1): `4` for the page of a slide
/// with one step, `4a`, `4b` … `4z`, `4aa` for its step pages, `4-s1` for
/// a sample page (§10.6) and `4b-f1` for a frame page (§10.3).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct SlideLabel {
    /// The slide, counted from 1.
    pub slide: u32,
    /// The step, counted from 1, for a slide shown step by step.
    pub step: Option<u32>,
    /// For a sample page, the sample, counted from 1 (SPEC §10.6): `4-s1`.
    pub sample: Option<u32>,
    /// For a frame page of a continuous animation, the frame, counted from
    /// 1, after the page of [`Self::step`] (SPEC §10.3): `4b-f1`, or `4-f1`
    /// on a slide of one step.
    pub frame: Option<u32>,
}

/// The most steps a slide's pages are labelled with single letters
/// (`4a` … `4z`) before the labels take two (`4aa`).
pub const SINGLE_LETTER_STEPS: u32 = 26;

/// The pages of a build as the fixed-layout targets show them (SPEC
/// §10.1, §10.4): those of [`pages()`], except for a deck with steps, which
/// shows each slide once per step, each step from the build of that step
/// ([`Build::with_step`]), with what the step hides left out, and every
/// page but each slide's last marked as a copy ([`Fragment::artifact`]),
/// so that the structure of a tagged PDF holds the slide once. A slide
/// whose `animation` is `flatten` (on the slide, or on the `doc` element)
/// shows once, at its last step, as a handout does. The pages are labelled
/// by slide and step ([`Pages::labels`]); a slide of more than 26 steps
/// warns, as its labels go on past `4z` to `4aa`.
///
/// Every step is a build laid out in full; the page cache serves each
/// slide that a step leaves as it was, so each distinct layout of a slide
/// is laid out once.
///
/// A build without slides gets its plain pages themselves, which are
/// neither copied nor compared again (#967).
pub fn deck_pages<'db>(db: &'db dyn Db, build: Build<'db>) -> Option<&'db Pages> {
    match deck_steps(db, build) {
        Some(Some(steps)) => Some(steps),
        Some(None) => pages(db, build).as_ref(),
        None => None,
    }
}

/// The pages of slide `slide` (counted from 0) of a deck at step `step`, as
/// [`deck_pages`] shows a step of it (SPEC §10.4): laid out from the build
/// of that step, with what the step hides and the text after the pauses it
/// has not reached left out. It reads the slide whatever its `animation`,
/// and reports nothing, for a writer that places a step's content on a
/// slide of its own, as the PPTX writer does (#1269). `None` where the
/// build has no such slide or the step cannot be laid out.
pub fn slide_step_pages(
    db: &dyn Db,
    build: Build<'_>,
    slide: usize,
    step: u32,
) -> Option<Vec<Page>> {
    let sequenced = crate::pipeline::sequence(db, build).as_ref()?;
    let slides = sequenced.slides.as_ref()?;
    let of = slides.slides.get(slide)?;
    let at = step.clamp(1, of.steps.max(1));
    let stepped = build.base(db).with_step(db, at);
    let pages = pages(db, stepped).as_ref()?;
    let tree = step_styled(db, stepped)?;
    let range = slide_ranges(pages, slides).get(slide)?.clone();
    let hides = StepHides::new(db, stepped, of, at, !range.is_empty())?;
    // Select left it out of every other target.
    let unseen = match build.target(db) {
        folio_component::Target::Live => {
            crate::style::invisible(&tree.properties, &tree.root, &HashMap::new())
        }
        _ => HashSet::new(),
    };
    Some(
        range
            .map(|i| {
                let mut page = pages.pages[i].clone();
                if !hides.is_empty() {
                    page.fragment = hide(&page.fragment, &hides.hidden, &hides.after_pause);
                }
                if !unseen.is_empty() {
                    let seen = without(&page.fragment, &unseen);
                    if seen != page.fragment {
                        page.whole = Some(std::mem::replace(&mut page.fragment, seen));
                    }
                }
                page
            })
            .collect(),
    )
}

/// What a step of a slide leaves out of the slide's pages (SPEC §10.1): what
/// it hides, and the text after the pauses it has not reached.
#[derive(Debug)]
pub(crate) struct StepHides {
    hidden: HashSet<Location>,
    after_pause: AfterPause,
}

impl StepHides {
    /// That of step `step` of `slide`, whose step build is `stepped`; its
    /// pauses only where the slide has `pages`.
    fn new(
        db: &dyn Db,
        stepped: Build<'_>,
        slide: &crate::pipeline::slides::Slide,
        step: u32,
        pages: bool,
    ) -> Option<Self> {
        let tree = step_styled(db, stepped)?;
        let pauses = &slide.state(step).pauses;
        Some(Self {
            hidden: crate::pipeline::steps::hidden(slide, step, &tree.root),
            after_pause: match pages && !pauses.is_empty() {
                true => PauseIndex::new(db, stepped).after(pauses),
                false => AfterPause::new(),
            },
        })
    }

    /// That of step `step` of the slide `slide` (counted from 0) of a deck.
    pub(crate) fn of(db: &dyn Db, build: Build<'_>, slide: usize, step: u32) -> Option<Self> {
        let sequenced = crate::pipeline::sequence(db, build).as_ref()?;
        let of = sequenced.slides.as_ref()?.slides.get(slide)?;
        let at = step.clamp(1, of.steps.max(1));
        Self::new(db, build.base(db).with_step(db, at), of, at, true)
    }

    fn is_empty(&self) -> bool {
        self.hidden.is_empty() && self.after_pause.is_empty()
    }

    /// The items of a drawing drawn again, the element at `location`,
    /// without what the step leaves out of them.
    pub(crate) fn leave_out(
        &self,
        location: Location,
        items: EcoVec<(Point, FragmentItem)>,
    ) -> EcoVec<(Point, FragmentItem)> {
        if self.is_empty() {
            return items;
        }
        let size = Size::new(Abs::zero(), Abs::zero());
        let mut drawn = Fragment::new(size).with_location(location);
        drawn.items = items;
        hide(&drawn, &self.hidden, &self.after_pause).items
    }
}

/// The primitives of a page master's backdrop, each placed alone on the pages
/// of `master` (SPEC §7.1): what Word's headers and PowerPoint's masters
/// repeat (§11.2, §11.3). Empty where the backdrop draws nothing.
pub fn page_backdrop_pieces(
    db: &dyn Db,
    build: Build<'_>,
    backdrop: &Arc<crate::style::PageBackdrop>,
    master: &PageMaster,
) -> Vec<super::PageBackdropPiece> {
    let Some(styled) = step_styled(db, build) else {
        return Vec::new();
    };
    let key = crate::text::PageBackdropKey::new(db, build, backdrop.clone());
    let Some(text) = crate::text::text_page_backdrop(db, key) else {
        return Vec::new();
    };
    let project = build.project(db);
    let host = component_host(db, project);
    let props = &styled.properties;
    let cache = db.page_cache();
    // Its labels are set already: it asks for no other furniture.
    let furnish = |_: &ComputedStyle, _: Option<&Name>, _: &str| None;
    Furnisher {
        furnish: &furnish,
        draw: None,
        props,
        fonts: fonts(db, project),
        caches: Caches {
            cache: db.layout_cache(),
            shared: &cache.shared,
            now: cache.now(),
            containers: &Containers::new(host.as_ref(), styled, build.target(db)),
        },
        host: host.as_ref(),
        call: None,
        // A backdrop prints no fields nor a deck's sections.
        doc: &[],
        deck: None,
    }
    .page_backdrop_pieces(text, master)
}

/// Calls `f` with each drawing and slide picture of `maths` whose size its
/// lines' width sets, with the width of the lines `pages` have it in, once
/// each where it is first drawn (D-1866-1).
fn each_fitted<'m>(
    pages: &Pages,
    maths: &'m super::Maths,
    mut f: impl FnMut(Location, &'m LaidImage, Abs),
) {
    fn walk<'m>(
        fragment: &Fragment,
        wanted: &mut HashMap<Location, &'m LaidImage>,
        f: &mut dyn FnMut(Location, &'m LaidImage, Abs),
    ) {
        for (_, item) in &fragment.items {
            let FragmentItem::Group(group) = item else {
                continue;
            };
            if let Some(line) = group.line {
                if let Some(laid) = wanted.remove(&group.location()) {
                    f(group.location(), laid, line.sized);
                }
            } else {
                walk(group, wanted, f);
            }
        }
    }
    let mut wanted: HashMap<Location, &LaidImage> = maths.fitted().collect();
    for page in &pages.pages {
        if wanted.is_empty() {
            break;
        }
        walk(&page.fragment, &mut wanted, &mut f);
    }
}

/// Reports the problems of the drawings of `build` whose size their lines'
/// width sets, at the sizes its pages have them in (D-1866-1), for every
/// target: a drawing on no page has none.
pub fn check_fitted(db: &dyn Db, build: Build<'_>) {
    // Only a build that has one is laid out for this.
    let collected = crate::text::collect_text(db, build);
    let fitted = collected.as_ref().is_some_and(|text| {
        let mut objects = text.paragraphs.iter().flat_map(|p| &p.objects);
        objects.any(|o| o.drawing.as_ref().is_some_and(|d| d.fraction.is_some()))
    });
    if !fitted {
        return;
    }
    // The pages that the target's writer reads: Word's and PowerPoint's
    // reads those of the layout pass that settled.
    let read = match build.target(db) {
        folio_component::Target::Pdf | folio_component::Target::Live => build,
        folio_component::Target::Docx | folio_component::Target::Pptx => {
            let settled = crate::pipeline::settle(db, build).clone();
            build.pass_of(db, settled)
        }
    };
    if let (Some(lines), Some(pages)) = (lines(db, read), pages(db, read)) {
        report_fitted(db, &lines.maths, pages);
    }
}

/// Reports the problems of the drawings on the pages of a deck at a step of
/// its slides ([`slide_step_pages`], which reports none), as
/// [`check_fitted`] does those of `build`, from inside a query.
pub fn check_fitted_step(db: &dyn Db, build: Build<'_>, step: u32) {
    let stepped = build.base(db).with_step(db, step);
    if let (Some(lines), Some(pages)) = (lines(db, stepped), pages(db, stepped)) {
        report_fitted(db, &lines.maths, pages);
    }
}

/// Reports the problems of the drawings of `maths` that their lines size,
/// at the sizes `pages` have them in.
fn report_fitted(db: &dyn Db, maths: &super::Maths, pages: &Pages) {
    each_fitted(pages, maths, |_, laid, line| {
        if let Some(fit) = &laid.fit {
            for problem in fit.checked(line, Abs::zero(), db.layout_cache()).1 {
                diag::report(db, problem);
            }
        }
    });
}

/// The drawings and slide pictures of a build whose size their lines' width
/// sets, as [`pages()`] set them where that is another size than
/// `Maths` has them in, which is that of the default master's body
/// (D-1866-1): empty where there are none, and without those on no page.
#[salsa::tracked(returns(ref))]
fn placed_fits(db: &dyn Db, build: Build<'_>) -> Images {
    let mut placed = Images::default();
    let Some(lines) = lines(db, build) else {
        return placed;
    };
    if lines.maths.fitted().next().is_none() {
        return placed;
    }
    let Some(pages) = pages(db, build) else {
        return placed;
    };
    each_fitted(pages, &lines.maths, |location, laid, line| {
        if let Some(fit) = &laid.fit {
            let again = fit.at(line, Abs::zero(), db.layout_cache());
            if again.items != laid.items
                || again.metrics != laid.metrics
                || again.drawing != laid.drawing
                || again.states != laid.states
            {
                placed.insert(location, again);
            }
        }
    });
    placed
}

/// The drawing of `build` at `location` resolved (SPEC §9.4), at the size
/// its page has it in, which its line's width can set.
pub fn placed_drawing<'db>(
    db: &'db dyn Db,
    build: Build<'db>,
    location: Location,
) -> Option<&'db Arc<super::resolved::ResolvedDrawing>> {
    let maths = &lines(db, build).as_ref()?.maths;
    match placed_fits(db, build).get(location) {
        Some(laid) => laid.drawing.as_ref(),
        None => maths.drawing(location),
    }
}

/// The metrics of a drawing whose size its lines' width sets, at the size
/// its page has it in, with that width: `None` where that is the size
/// [`lines()`] has it in, and for any other object.
pub(super) fn placed_metrics(
    db: &dyn Db,
    build: Build<'_>,
    object: &TextObject,
) -> Option<(ObjectMetrics, Abs)> {
    let fit = lines(db, build).as_ref()?.maths.fit(object)?;
    let laid = placed_fits(db, build).get(object.location)?;
    Some((laid.metrics, fit.line_of(laid.metrics.width)?))
}

/// The other sampled states of the animation whose shown state is the
/// drawing at `location` (`Maths::drawing_states`), in the box its page
/// has it in.
pub fn placed_states<'db>(
    db: &'db dyn Db,
    build: Build<'db>,
    location: Location,
) -> &'db [Arc<super::resolved::ResolvedDrawing>] {
    match (placed_fits(db, build).get(location), lines(db, build)) {
        (Some(laid), _) => &laid.states,
        (None, Some(lines)) => lines.maths.drawing_states(location),
        (None, None) => &[],
    }
}

/// The picture of a handout's slide (`Maths::slide`), at the size its
/// page has it in.
pub fn placed_slide<'db>(
    db: &'db dyn Db,
    build: Build<'db>,
    location: Location,
) -> Option<&'db Fragment> {
    let maths = &lines(db, build).as_ref()?.maths;
    match placed_fits(db, build).get(location) {
        Some(laid) => laid.picture(),
        None => maths.slide(location),
    }
}

/// The animations with sampled frames of `build` (`Maths::frames`), each
/// at the size its page has it in.
fn placed_frames<'db>(
    db: &'db dyn Db,
    build: Build<'db>,
) -> impl Iterator<Item = (Location, &'db LaidImage)> {
    let frames = lines(db, build).iter().flat_map(|l| l.maths.frames());
    let placed = placed_fits(db, build);
    frames.map(|(location, laid)| (location, placed.get(location).unwrap_or(laid)))
}

/// The pictures of the slides of a handout (SPEC §10.4), by the location
/// of each `#slide` element: the first page of the slide in the deck of
/// the handout ([`Build::deck_of_handout`]) at the step a handout shows
/// ([`crate::db::HANDOUT`]), its last, with what that step hides left out,
/// at the slide's size; a slide that lays nothing out is an empty page.
/// `None` where the build makes no handout or its deck cannot be laid out.
#[salsa::tracked(returns(ref))]
pub fn handout_slides(db: &dyn Db, build: Build<'_>) -> Option<HandoutSlides> {
    let handout = build.base(db);
    let deck = handout.deck_of_handout(db);
    let sequenced = crate::pipeline::sequence(db, deck).as_ref()?;
    let slides = sequenced.slides.as_ref()?;
    // The page numbers of the handout's pass, or those the handout
    // settles on, which its passes lay out without this build: only of
    // what the slides refer to, so that the deck is laid out once for
    // every pass that leaves those as they were.
    let numbers = slide_page_numbers(db, build, &sequenced.styled, slides);
    let stepped = deck.handout_deck_step(db, numbers, crate::db::HANDOUT);
    let pages = pages(db, stepped).as_ref()?;
    if let Some(lines) = lines(db, stepped) {
        report_fitted(db, &lines.maths, pages);
    }
    let tree = step_styled(db, stepped)?;
    let ranges = slide_ranges(pages, slides);
    let mut pause_index = None;
    let mut out = HashMap::new();
    for (index, (slide, range)) in slides.slides.iter().zip(&ranges).enumerate() {
        let fragment = match pages.pages.get(range.start).filter(|_| !range.is_empty()) {
            Some(page) => {
                let at = slide.steps;
                let hidden = crate::pipeline::steps::hidden(slide, at, &tree.root);
                let state = slide.state(at);
                let after_pause = if state.pauses.is_empty() {
                    AfterPause::new()
                } else {
                    pause_index
                        .get_or_insert_with(|| PauseIndex::new(db, stepped))
                        .after(&state.pauses)
                };
                if hidden.is_empty() && after_pause.is_empty() {
                    page.fragment.clone()
                } else {
                    hide(&page.fragment, &hidden, &after_pause)
                }
            }
            // A blank page of the slide's master, as the deck places it.
            None => self::pages(db, deck)
                .as_ref()
                .and_then(|plain| {
                    let range = slide_ranges(plain, slides).get(index)?.clone();
                    plain.pages.get(range.start)
                })
                .map_or_else(
                    || Fragment::new(slides.size),
                    |page| page.emptied().fragment,
                ),
        };
        out.insert(slide.start, fragment);
    }
    Some(HandoutSlides(out))
}

/// The page numbers that the deck of the handout `build` shows
/// ([`Build::handout_deck_step`]): the handout's, of the targets of the
/// page-number references, query entries and page-numbered footnotes on
/// its slides, or `None` where the slides hold none.
fn slide_page_numbers(
    db: &dyn Db,
    build: Build<'_>,
    deck: &Styled,
    slides: &Slides,
) -> Option<PageNumbers> {
    let counted = crate::pipeline::resolve_counters(db, build.base(db)).as_ref()?;
    let resolution = &counted.resolution;
    if resolution.page_targets().is_empty() {
        return None;
    }
    // Every element instance on a slide.
    let starts: HashSet<Location> = slides.slides.iter().map(|s| s.start).collect();
    let mut inside = HashSet::new();
    fn walk(
        node: &crate::style::StyledNode,
        on_slide: bool,
        starts: &HashSet<Location>,
        inside: &mut HashSet<Location>,
    ) {
        let on_slide = on_slide || starts.contains(&node.location);
        if on_slide {
            inside.insert(node.location);
        }
        for child in &node.children {
            walk(child, on_slide, starts, inside);
        }
    }
    walk(&deck.root, false, &starts, &mut inside);
    let mut seen = HashSet::new();
    let references = resolution
        .references
        .iter()
        .filter(|r| r.page.is_some() && inside.contains(&r.location))
        .filter_map(|r| r.target)
        .map(|t| t.location);
    let entries = resolution
        .queries
        .iter()
        .filter(|q| inside.contains(&q.location))
        .flat_map(|q| match &q.result {
            crate::resolve::query::QueryResult::List(entries) => {
                entries.iter().map(|e| e.target).collect()
            }
            crate::resolve::query::QueryResult::Total(_)
            | crate::resolve::query::QueryResult::Value(_) => Vec::new(),
        });
    let footnotes = resolution
        .footnotes
        .iter()
        .filter(|f| resolution.footnotes_by_page() && inside.contains(&f.location))
        .map(|f| f.location);
    let used: Vec<Location> = references
        .chain(entries)
        .chain(footnotes)
        .filter(|l| seen.insert(*l))
        .collect();
    if used.is_empty() {
        return None;
    }
    let numbers = match build.pass(db) {
        Some(numbers) => numbers.clone(),
        None => crate::pipeline::resolve(db, build.base(db))
            .as_ref()?
            .resolution
            .pages
            .clone(),
    };
    let numbers = numbers.for_targets(used);
    Some(PageNumbers {
        // Which pass measured them is no part of what the deck shows.
        pass: 0,
        unsettled: numbers
            .unsettled
            .iter()
            .filter(|l| numbers.pages.iter().any(|(t, _)| t == *l))
            .copied()
            .collect(),
        ..numbers
    })
}

/// The pictures of the slides of a handout ([`handout_slides`]): each a
/// page of the slide's master, by the location of its `#slide` element.
#[derive(Debug, Clone, Default, Eq, PartialEq)]
pub struct HandoutSlides(HashMap<Location, Fragment>);

impl HandoutSlides {
    /// The picture of the slide whose `#slide` element is at `location`.
    pub fn get(&self, location: Location) -> Option<&Fragment> {
        self.0.get(&location)
    }
}

impl Hash for HandoutSlides {
    /// Independent of the map's order: the sum of a hash of each entry.
    fn hash<H: Hasher>(&self, state: &mut H) {
        let mut sum: u64 = 0;
        for entry in &self.0 {
            let mut hasher = Fx::default();
            entry.hash(&mut hasher);
            sum = sum.wrapping_add(hasher.finish());
        }
        state.write_usize(self.0.len());
        state.write_u64(sum);
    }
}

/// The pages of a deck's steps ([`deck_pages`]): `Some(None)` for a build
/// without slides, whose pages are its plain ones, and `None` for one that
/// could not be laid out, a step of it included.
#[salsa::tracked(returns(ref))]
fn deck_steps(db: &dyn Db, build: Build<'_>) -> Option<Option<Pages>> {
    let plain = pages(db, build).as_ref()?;
    // The overflow check of live regions (SPEC §10.6), on the build of
    // the defaults.
    if !build.is_pass(db) {
        crate::live::check_overflow(db, build);
    }
    let Some(sequenced) = crate::pipeline::sequence(db, build).as_ref() else {
        return Some(None);
    };
    let Some(slides) = sequenced.slides.clone() else {
        return Some(None);
    };
    let flat = slides.flattened(&sequenced.styled);
    report_animation(db, &sequenced.styled, &slides);
    // The slides that show an animation with sampled frames, which PDF
    // shows on frame pages (SPEC §10.3); a flattened slide shows its
    // final state.
    let animated: Vec<bool> = framed_slides(db, build, plain, &slides)
        .into_iter()
        .zip(&flat)
        .map(|(animated, &flat)| animated && !flat)
        .collect();
    // A slide of one step with no step controls and no `:step` rule on it
    // is its plain pages, flattened or not.
    let styles = crate::pipeline::step_styles(db, build).clone();
    let plain_slide: Vec<bool> = slides
        .slides
        .iter()
        .enumerate()
        .map(|(s, slide)| {
            slide.steps == 1
                && slide.controls.is_empty()
                && !animated[s]
                && styles.as_ref().is_none_or(|styles| {
                    styles
                        .slides
                        .get(s)
                        .is_none_or(|steps| steps.steps.iter().all(|step| step.restyled.is_empty()))
                })
        })
        .collect();
    // The sample pages of each slide's live regions (SPEC §10.6).
    let samples: Vec<Vec<crate::live::SamplePage>> = slides
        .slides
        .iter()
        .map(|slide| crate::live::sample_pages(db, build, slide))
        .collect();
    if samples.iter().all(Vec::is_empty)
        && !animated.contains(&true)
        && slides
            .slides
            .iter()
            .zip(&flat)
            .zip(&plain_slide)
            .all(|((slide, &flat), &plain_slide)| plain_slide || (slide.steps == 1 && !flat))
    {
        return Some(Some(with_transitions(plain, &slides, &flat)));
    }

    let mut laid: HashMap<u32, (&Pages, Vec<std::ops::Range<usize>>, &Styled)> = HashMap::new();
    let mut pause_index: HashMap<u32, PauseIndex<'_>> = HashMap::new();
    let mut out = EcoVec::new();
    let mut hashes = EcoVec::new();
    let mut labels = EcoVec::new();
    let mut transitions = EcoVec::new();
    for (s, slide) in slides.slides.iter().enumerate() {
        // A slide's transition plays on its first page (SPEC §10.4), but
        // not on a flattened slide's, which is meant for paper.
        if let Some(transition) = slide.transition.as_ref().filter(|_| !flat[s]) {
            transitions.push((out.len(), transition.clone()));
        }
        if !flat[s] && slide.steps > SINGLE_LETTER_STEPS {
            diag::report(
                db,
                Diagnostic::warning(
                    slide.span,
                    eco_format!(
                        "this slide has {} steps, so its pages are labelled on past `z`, \
                         with `aa`, `ab` …",
                        slide.steps
                    ),
                )
                .with_hint("split the slide in two, or reveal several items on one step"),
            );
        }
        // Key 0 is the plain build.
        let states: Vec<(u32, u32)> = if plain_slide[s] {
            vec![(0, 1)]
        } else if flat[s] {
            vec![(crate::db::HANDOUT, slide.steps)]
        } else {
            (1..=slide.steps).map(|k| (k, k)).collect()
        };
        let label = |at: u32, frame: Option<u32>| SlideLabel {
            slide: u32::try_from(s + 1).unwrap_or(u32::MAX),
            step: (!flat[s] && slide.steps > 1).then_some(at),
            sample: None,
            frame,
        };
        let slide_start = out.len();
        // The pages that are not blank pages of a step that lays nothing
        // out, which are marked as copies where they stand.
        let mut shown_pages = Vec::new();
        // Where each of the slide's pages stands among its steps and frame
        // pages, from `slide_start`: the pages of a step, and those of each
        // of its frames, share a place; later places count up.
        let mut places: Vec<u32> = Vec::new();
        let mut place: u32 = 0;
        // The step each animation with frames starts on (SPEC §10.3).
        let mut starts: HashMap<Location, u32> = HashMap::new();
        // Each step's pages, with what it hides.
        let mut stepped_pages = Vec::new();
        for (key, at) in states {
            if let std::collections::hash_map::Entry::Vacant(entry) = laid.entry(key) {
                if key == 0 {
                    entry.insert((plain, slide_ranges(plain, &slides), &sequenced.styled));
                } else {
                    let stepped = build.base(db).with_step(db, key);
                    let pages = pages(db, stepped).as_ref()?;
                    if let Some(lines) = lines(db, stepped) {
                        report_fitted(db, &lines.maths, pages);
                    }
                    let tree = step_styled(db, stepped)?;
                    entry.insert((pages, slide_ranges(pages, &slides), tree));
                }
            }
            let (pages, ranges, tree) = &laid[&key];
            let hidden = crate::pipeline::steps::hidden(slide, at, &tree.root);
            let state = slide.state(at);
            let after_pause = if state.pauses.is_empty() || ranges[s].is_empty() {
                AfterPause::new()
            } else {
                let stepped = if key == 0 {
                    build
                } else {
                    build.base(db).with_step(db, key)
                };
                pause_index
                    .entry(key)
                    .or_insert_with(|| PauseIndex::new(db, stepped))
                    .after(&state.pauses)
            };
            stepped_pages.push((key, at, *pages, ranges[s].clone(), hidden, after_pause));
        }
        // The animations with frames that each step's build lays out.
        let framed_at = |key: u32| -> HashMap<Location, &LaidImage> {
            if !animated[s] {
                return HashMap::new();
            }
            let stepped = if key == 0 {
                build
            } else {
                build.base(db).with_step(db, key)
            };
            placed_frames(db, stepped).collect()
        };
        // The plain build's, which show every primitive any step shows.
        let all = framed_at(0);
        // The steps that animations with frames name to start on.
        let named_starts = if animated[s] {
            animation_starts(db, build)
        } else {
            HashMap::new()
        };
        // An animation starts on the first step that shows it from the
        // step its `start` names, the first for any other start; one that
        // no such step shows has no frames and shows its final state.
        if animated[s] {
            let mut shown_on: HashMap<Location, Vec<u32>> = HashMap::new();
            for (key, at, pages, range, hidden, after_pause) in &stepped_pages {
                let framed = framed_at(*key);
                if framed.is_empty() {
                    continue;
                }
                for i in range.clone() {
                    let mut fragment = pages.pages[i].fragment.clone();
                    if !hidden.is_empty() || !after_pause.is_empty() {
                        fragment = hide(&fragment, hidden, after_pause);
                    }
                    let mut shows = HashSet::new();
                    groups_of(&fragment, &framed, &mut shows);
                    for location in shows {
                        shown_on.entry(location).or_default().push(*at);
                    }
                }
            }
            for (location, steps) in shown_on {
                let named = named_starts.get(&location).copied().unwrap_or(1);
                if let Some(&start) = steps.iter().filter(|&&at| at >= named).min() {
                    starts.insert(location, start);
                }
            }
        }
        for (key, at, pages, range, hidden, after_pause) in stepped_pages {
            place += 1;
            let copy = !flat[s] && at < slide.steps;
            // A slide of which the step lays nothing out is a blank page of
            // its master, as the plain build places it.
            if range.is_empty() {
                let mut page = slide_ranges(plain, &slides)
                    .get(s)
                    .and_then(|range| plain.pages.get(range.start))
                    .map_or_else(|| Page::empty(plain.master), Page::emptied);
                if copy {
                    for (_, item) in page.fragment.items.make_mut() {
                        if let FragmentItem::Group(group) = item {
                            group.artifact = true;
                        }
                    }
                }
                hashes.push(page_hash(content_hash(&page.fragment), &page.master));
                out.push(page);
                labels.push(label(at, None));
                places.push(place);
                continue;
            }
            // The animations with frames that the step's build lays out.
            let framed: HashMap<Location, Framed<'_>> = if animated[s] {
                let stepped = if key == 0 {
                    build
                } else {
                    build.base(db).with_step(db, key)
                };
                // The primitives each drawing shows on some step (`all`),
                // which the states of this step leave out where its final
                // state does.
                placed_frames(db, stepped)
                    .map(|(location, laid)| {
                        let mut left_out = HashSet::new();
                        if let (Some(every), Some(here)) = (
                            all.get(&location).and_then(|all| all.drawing.as_ref()),
                            laid.drawing.as_ref(),
                        ) {
                            shown_spans(every, &mut left_out);
                            let mut shown = HashSet::new();
                            shown_spans(here, &mut shown);
                            left_out.retain(|span| !shown.contains(span));
                        }
                        (location, Framed { laid, left_out })
                    })
                    .collect()
            } else {
                HashMap::new()
            };
            // A page of the step with the animations of `states` showing
            // the states given, with what the step hides left out, of the
            // states too.
            let showing = |page: &Page, states: &HashMap<Location, usize>| {
                let mut page = page.clone();
                if !states.is_empty() {
                    page.fragment = with_states(&page.fragment, &framed, states);
                }
                if !hidden.is_empty() || !after_pause.is_empty() {
                    page.fragment = hide(&page.fragment, &hidden, &after_pause);
                }
                page
            };
            // The step's pages as laid out, before the step hides anything,
            // with the animations each shows.
            let mut step_pages: Vec<(&Page, HashSet<Location>)> = Vec::new();
            for i in range.clone() {
                let page = showing(&pages.pages[i], &HashMap::new());
                let mut shows = HashSet::new();
                if !framed.is_empty() {
                    groups_of(&page.fragment, &framed, &mut shows);
                }
                // Up to its start, the state at `from`.
                let from: HashMap<Location, usize> = shows
                    .iter()
                    .filter(|location| starts.get(*location).is_some_and(|&start| at <= start))
                    .map(|location| (*location, 0))
                    .collect();
                let shown = if from.is_empty() {
                    page
                } else {
                    showing(&pages.pages[i], &from)
                };
                shown_pages.push(out.len());
                places.push(place);
                let hash =
                    if hidden.is_empty() && after_pause.is_empty() && !copy && from.is_empty() {
                        pages.hashes[i]
                    } else {
                        page_hash(content_hash(&shown.fragment), &shown.master)
                    };
                hashes.push(hash);
                out.push(shown);
                labels.push(label(at, None));
                step_pages.push((&pages.pages[i], shows));
            }
            // The frame pages of the animations that start on this step,
            // as many as the most frames among them: on page `k` of `m`, an
            // animation of `n` frames shows frame ⌈k · n / m⌉, its last the
            // final state; the others the state at `from` up to their start
            // and their final state after it.
            let runs = |location: &Location| starts.get(location) == Some(&at);
            let frames_of = |location: &Location| {
                u32::try_from(framed[location].laid.states.len()).unwrap_or(u32::MAX)
            };
            let m = step_pages
                .iter()
                .flat_map(|(_, shows)| shows.iter().filter(|l| runs(l)))
                .map(frames_of)
                .max()
                .unwrap_or(0);
            for k in 1..=m {
                place += 1;
                for (page, shows) in &step_pages {
                    if !shows.iter().any(runs) {
                        continue;
                    }
                    let state: HashMap<Location, usize> = shows
                        .iter()
                        .filter_map(|location| {
                            if runs(location) {
                                let n = frames_of(location);
                                // ⌈k · n / m⌉, from 1 to n.
                                let frame = (u64::from(k) * u64::from(n)).div_ceil(u64::from(m));
                                let frame = usize::try_from(frame).unwrap_or(usize::MAX);
                                (frame < n as usize).then_some((*location, frame))
                            } else {
                                starts
                                    .get(location)
                                    .is_some_and(|&start| at < start)
                                    .then_some((*location, 0))
                            }
                        })
                        .collect();
                    let framed_page = showing(page, &state);
                    shown_pages.push(out.len());
                    places.push(place);
                    hashes.push(page_hash(
                        content_hash(&framed_page.fragment),
                        &framed_page.master,
                    ));
                    out.push(framed_page);
                    labels.push(label(at, Some(k)));
                }
            }
        }
        // Every page before the slide's last place is a copy: a step page
        // before its last step, or a frame page before the last frame of
        // a run that follows the last step.
        let last = places.last().copied().unwrap_or(0);
        let copies: Vec<usize> = shown_pages
            .iter()
            .copied()
            .filter(|&i| !flat[s] && places[i - slide_start] < last)
            .collect();
        // A copy's content is an artifact where a later step page of the
        // slide shows it again; what it shows for the last time, such as
        // `#only` content of the earlier steps, stays tagged there, so the
        // structure holds every element of the slide (SPEC §11.1, #913).
        if !copies.is_empty() {
            let shown: Vec<HashSet<Location>> = out[slide_start..]
                .iter()
                .map(|page| {
                    let mut found = HashSet::new();
                    shown_locations(&page.fragment, Location::DETACHED, &mut found);
                    found
                })
                .collect();
            // What the pages of each place's later places show, gathered
            // from the last back.
            let mut later: HashMap<u32, HashSet<Location>> = HashMap::new();
            let mut seen: HashSet<Location> = HashSet::new();
            let mut order: Vec<u32> = places.clone();
            order.dedup();
            for &at in order.iter().rev() {
                later.insert(at, seen.clone());
                for (j, _) in places.iter().enumerate().filter(|(_, p)| **p == at) {
                    seen.extend(shown[j].iter().copied());
                }
            }
            for &i in &copies {
                let j = i - slide_start;
                let after = &later[&places[j]];
                let keep: HashSet<Location> = shown[j]
                    .iter()
                    .filter(|location| !after.contains(location))
                    .copied()
                    .collect();
                let page = &mut out.make_mut()[i];
                page.fragment = mark_copy(&page.fragment, &keep, Location::DETACHED)
                    .unwrap_or_else(|| artifact_copy(&page.fragment));
                hashes.make_mut()[i] = page_hash(content_hash(&page.fragment), &page.master);
            }
        }
        // Its sample pages, after its last step: each the slide from the
        // build of its sample, at the step its region is last visible on.
        for sample in &samples[s] {
            let sampled = build.base(db).with_sample(db, sample.sample);
            let stepped = match sample.step {
                Some(step) => sampled.with_step(db, step),
                None => sampled,
            };
            let pages = pages(db, stepped).as_ref()?;
            if let Some(lines) = lines(db, stepped) {
                report_fitted(db, &lines.maths, pages);
            }
            let tree = step_styled(db, stepped)?;
            let (hidden, after_pause) = match sample.step {
                Some(step) => (
                    crate::pipeline::steps::hidden(slide, step, &tree.root),
                    PauseIndex::new(db, stepped).after(&slide.state(step).pauses),
                ),
                None => (HashSet::new(), AfterPause::new()),
            };
            for i in slide_ranges(pages, &slides)[s].clone() {
                let mut page = pages.pages[i].clone();
                if !hidden.is_empty() || !after_pause.is_empty() {
                    page.fragment = hide(&page.fragment, &hidden, &after_pause);
                }
                hashes.push(page_hash(content_hash(&page.fragment), &page.master));
                out.push(page);
                labels.push(SlideLabel {
                    slide: u32::try_from(s + 1).unwrap_or(u32::MAX),
                    step: None,
                    sample: Some(sample.sample),
                    frame: None,
                });
            }
        }
    }
    if out.is_empty() {
        return Some(Some(with_transitions(plain, &slides, &flat)));
    }
    // Every slide has a page, a blank one where it lays nothing out, so no
    // two slides start on the same page.
    Some(Some(Pages {
        pages: out,
        hashes,
        labels,
        transitions,
        ..plain.clone()
    }))
}

/// The step that each animation with sampled frames names in its `start`
/// (`on-step(n)`, SPEC §10.3), by the location of the drawing that shows
/// its final state.
fn animation_starts(db: &dyn Db, build: Build<'_>) -> HashMap<Location, u32> {
    let Some(text) = text(db, build).as_ref() else {
        return HashMap::new();
    };
    text.paragraphs
        .iter()
        .flat_map(|paragraph| &paragraph.objects)
        .filter_map(|object| {
            let drawing = object.drawing.as_ref()?;
            let start = drawing.start.filter(|_| !drawing.states.is_empty())?;
            Some((object.location, start))
        })
        .collect()
}

/// Whether each slide of a deck shows an animation with sampled frames
/// (SPEC §10.3) on its plain pages, `plain`: only on the step pages of PDF.
fn framed_slides(db: &dyn Db, build: Build<'_>, plain: &Pages, slides: &Slides) -> Vec<bool> {
    let none = vec![false; slides.slides.len()];
    if build.target(db) != folio_component::Target::Pdf {
        return none;
    }
    let Some(lines) = lines(db, build).as_ref() else {
        return none;
    };
    let framed: HashMap<Location, &LaidImage> = lines.maths.frames().collect();
    if framed.is_empty() {
        return none;
    }
    slide_ranges(plain, slides)
        .into_iter()
        .map(|range| {
            plain.pages[range].iter().any(|page| {
                let mut found = HashSet::new();
                groups_of(&page.fragment, &framed, &mut found);
                !found.is_empty()
            })
        })
        .collect()
}

/// The drawing of an animation with sampled frames on a step: as the step's
/// build lays it out, and the sources of the primitives it shows on some
/// step but not this one, which its sampled states leave out too.
struct Framed<'a> {
    laid: &'a LaidImage,
    left_out: HashSet<Span>,
}

/// The animations of `framed` whose drawings `fragment` shows: the boxes of
/// those drawings it holds, by their locations.
fn groups_of<V>(fragment: &Fragment, framed: &HashMap<Location, V>, out: &mut HashSet<Location>) {
    for (_, item) in &fragment.items {
        if let FragmentItem::Group(group) = item {
            if framed.contains_key(&group.location()) {
                out.insert(group.location());
            } else {
                groups_of(group, framed, out);
            }
        }
    }
}

/// `fragment` with the drawing of each animation in `states` showing the
/// sampled state given, by its index among [`LaidFrames::states`]
/// (SPEC §10.3): the drawing's box drawing that state, in the same place,
/// as an artifact, since the structure holds the drawing once, where it
/// shows its final state.
fn with_states(
    fragment: &Fragment,
    framed: &HashMap<Location, Framed<'_>>,
    states: &HashMap<Location, usize>,
) -> Fragment {
    let mut out = fragment.clone();
    for (_, item) in out.items.make_mut() {
        let FragmentItem::Group(group) = item else {
            continue;
        };
        let location = group.location();
        let state = states.get(&location).and_then(|&index| {
            let framed = framed.get(&location)?;
            let laid = framed.laid;
            Some((
                laid.metrics.ascent,
                laid.states.get(index)?,
                &framed.left_out,
            ))
        });
        match state {
            Some((ascent, items, left_out)) => {
                group.artifact = true;
                group.items = state_items(items, left_out)
                    .iter()
                    .map(|(pos, item)| (Point::new(pos.x, ascent + pos.y), item.clone()))
                    .collect();
            }
            None => *group = with_states(group, framed, states),
        }
    }
    out
}

/// `pages`, the plain pages of a deck, with the transition of each slide
/// that has one on the slide's first page, unless the slide is flattened
/// (`flat`). Of slides that start on the same page, as an empty first
/// slide and the one after it do, the last's transition is the page's.
fn with_transitions(pages: &Pages, slides: &Slides, flat: &[bool]) -> Pages {
    let mut at: std::collections::BTreeMap<usize, crate::pipeline::steps::Effect> =
        std::collections::BTreeMap::new();
    for (s, (slide, start)) in slides
        .slides
        .iter()
        .zip(slide_starts(pages, slides))
        .enumerate()
    {
        if let Some(start) = start
            && !flat[s]
        {
            match &slide.transition {
                Some(transition) => {
                    at.insert(start, transition.clone());
                }
                None => {
                    at.remove(&start);
                }
            }
        }
    }
    Pages {
        transitions: at.into_iter().collect(),
        ..pages.clone()
    }
}

/// Warns, once, at the first element other than the `doc` element and a
/// `#slide` whose `animation` is `flatten`: only those flatten slides
/// (SPEC §10.4).
fn report_animation(db: &dyn Db, styled: &Styled, slides: &Slides) {
    let whole: HashSet<Location> = slides.slides.iter().map(|slide| slide.start).collect();
    let props = &styled.properties;
    let found = styled.nodes().into_iter().skip(1).find(|node| {
        matches!(node.name, crate::style::NodeName::Element(_))
            && !whole.contains(&node.location)
            && matches!(
                node.style.value(props, super::builtin(props, "animation")),
                Some(Value::Keyword(k)) if k.as_str() == "flatten"
            )
    });
    if let Some(node) = found {
        diag::report(
            db,
            Diagnostic::warning(
                node.span,
                "`animation: flatten` has no effect here: it flattens a `#slide`, or every \
                 slide when set on `doc`",
            )
            .with_hint("to flatten every slide, write `doc { animation: flatten; }`"),
        );
    }
}

/// The element instances `fragment` shows: its boxes', its glyphs' and
/// its objects' and images'. `around` is the element it is in.
fn shown_locations(fragment: &Fragment, around: Location, out: &mut HashSet<Location>) {
    let own = match fragment.location() {
        Location::DETACHED => around,
        location => location,
    };
    if own != Location::DETACHED {
        out.insert(own);
    }
    for (_, item) in &fragment.items {
        match item {
            FragmentItem::Group(group) => shown_locations(group, own, out),
            FragmentItem::Text(run) => {
                for i in 0..run.glyphs.len() {
                    let location = run.instance(i);
                    if location != Location::DETACHED {
                        out.insert(location);
                    }
                }
            }
            FragmentItem::Object(object) if object.location != Location::DETACHED => {
                out.insert(object.location);
            }
            FragmentItem::Image(image) if image.location != Location::DETACHED => {
                out.insert(image.location);
            }
            _ => {}
        }
    }
}

/// A copy page of a slide's step, all of whose content a later step shows
/// again: each of its boxes an artifact, and its glyphs, objects and images
/// outside any box each wrapped in an artifact box of their own (shapes are
/// artifacts already).
fn artifact_copy(fragment: &Fragment) -> Fragment {
    let mut out = fragment.clone();
    for (_, item) in out.items.make_mut() {
        match item {
            FragmentItem::Group(group) => group.artifact = true,
            FragmentItem::Text(_) | FragmentItem::Object(_) | FragmentItem::Image(_) => {
                let mut wrapper = Fragment::new(Size::zero());
                wrapper.push(Point::zero(), item.clone());
                wrapper.artifact = true;
                *item = FragmentItem::Group(wrapper);
            }
            _ => {}
        }
    }
    out
}

/// `fragment`, a copy page of a slide's step or part of one, with what
/// `keep` does not hold made an artifact: each box that holds none of
/// its instances, and the glyphs, objects and images of other instances,
/// each wrapped in a box of their own (shapes are artifacts already); or
/// `None` when it holds none, for the caller to make it an artifact
/// whole. `around` is the element it is in. One pass over the tree.
fn mark_copy(fragment: &Fragment, keep: &HashSet<Location>, around: Location) -> Option<Fragment> {
    let own = match fragment.location() {
        Location::DETACHED => around,
        location => location,
    };
    if own != Location::DETACHED && keep.contains(&own) {
        return Some(fragment.clone());
    }
    let wrap = |pos: Point, item: FragmentItem| {
        let mut wrapper = Fragment::new(Size::zero());
        wrapper.push(Point::zero(), item);
        wrapper.artifact = true;
        (pos, FragmentItem::Group(wrapper))
    };
    let kept_at = |location: Location| location != Location::DETACHED && keep.contains(&location);
    let mut holds = false;
    let mut items = EcoVec::new();
    for (pos, item) in &fragment.items {
        match item {
            FragmentItem::Group(group) => match mark_copy(group, keep, own) {
                Some(marked) => {
                    holds = true;
                    items.push((*pos, FragmentItem::Group(marked)));
                }
                None => {
                    let mut group = group.clone();
                    group.artifact = true;
                    items.push((*pos, FragmentItem::Group(group)));
                }
            },
            FragmentItem::Text(run) => {
                let kept = |i: usize| match run.instance(i) {
                    Location::DETACHED => false,
                    location => kept_at(location),
                };
                if !(0..run.glyphs.len()).any(kept) {
                    items.push(wrap(*pos, item.clone()));
                    continue;
                }
                holds = true;
                // The stretches of the run, each where it stood, those kept
                // tagged and the others artifacts.
                let mut x = Abs::zero();
                let mut start = 0;
                let mut start_x = Abs::zero();
                for i in 1..=run.glyphs.len() {
                    x += run.glyphs[i - 1].x_advance.at(run.size);
                    if i < run.glyphs.len() && kept(i) == kept(start) {
                        continue;
                    }
                    let part = FragmentItem::Text(sub_run(run, start, i));
                    let at = Point::new(pos.x + start_x, pos.y);
                    if kept(start) {
                        items.push((at, part));
                    } else {
                        items.push(wrap(at, part));
                    }
                    start = i;
                    start_x = x;
                }
            }
            FragmentItem::Object(object) => {
                if kept_at(object.location) {
                    holds = true;
                    items.push((*pos, item.clone()));
                } else {
                    items.push(wrap(*pos, item.clone()));
                }
            }
            FragmentItem::Image(image) => {
                if kept_at(image.location) {
                    holds = true;
                    items.push((*pos, item.clone()));
                } else {
                    items.push(wrap(*pos, item.clone()));
                }
            }
            _ => items.push((*pos, item.clone())),
        }
    }
    holds.then(|| {
        let mut out = fragment.clone();
        out.items = items;
        out
    })
}

/// `fragment` without what `hidden` holds: the boxes of its elements and
/// the glyphs of their text, the rest of a glyph run kept where it stands,
/// and the shapes their nodes draw (underlines, backgrounds). A shape names
/// its source node, not its instance, so a shape is left out by its source
/// only when no instance the page still shows shares that source: of the
/// instances of one node (a loop's), a hidden one may keep its shapes, but
/// a shown one never loses them. `after_pause` is the text that pauses
/// the step has not reached leave out, in their paragraphs
/// ([`AfterPause`]).
fn hide(fragment: &Fragment, hidden: &HashSet<Location>, after_pause: &AfterPause) -> Fragment {
    let around = Location::DETACHED;
    let mut shown = HashSet::new();
    shown_sources(fragment, hidden, around, &mut shown);
    let sources: HashSet<folio_component::SourceRef> = hidden
        .iter()
        .map(|location| location.source)
        .filter(|source| !shown.contains(source))
        .collect();
    let cx = HideCx {
        hidden,
        sources: &sources,
        after_pause,
    };
    hide_in(fragment, &cx, around, None)
}

/// `fragment` without the elements `hidden`, whose space is kept: the boxes
/// and glyphs of each, as a step's hidden elements are left out.
pub(crate) fn without(fragment: &Fragment, hidden: &HashSet<Location>) -> Fragment {
    hide(fragment, hidden, &AfterPause::new())
}

/// The text a step leaves out after the pauses it has not reached (SPEC
/// §10.1), for each paragraph that holds such a pause, by its location. A
/// pause splits the text around it into nodes of their own, so the glyphs
/// that name a node after the first such pause, in the paragraph's box,
/// follow it (#910). A drawing's label is a box of its own too (#1276).
type AfterPause = HashMap<Location, PausedText>;

/// The text of a paragraph after its first unreached pause, by the source
/// nodes that give it ([`AfterPause`]).
#[derive(Debug, Default)]
struct PausedText {
    /// For each such node, how many of its occurrences in the paragraph
    /// stand before the pause: a node that the paragraph holds more than
    /// once, as a loop's text or a variable shown twice does, is left out
    /// from that occurrence on, counted in reading order.
    skip: HashMap<folio_component::SourceRef, usize>,
}

impl PausedText {
    /// Whether the glyph of node `node` in occurrence `occurrence` of it
    /// is left out.
    fn hides(&self, node: folio_component::SourceRef, occurrence: usize) -> bool {
        self.skip.get(&node).is_some_and(|skip| occurrence >= *skip)
    }
}

/// The paragraphs of a step build of a deck that hold pauses, by pause.
struct PauseIndex<'db> {
    paragraphs: &'db [crate::text::CollectedParagraph],
    /// Each pause's paragraph, as an index, and its place in its text.
    pauses: HashMap<Location, (usize, usize)>,
}

impl<'db> PauseIndex<'db> {
    fn new(db: &'db dyn Db, build: Build<'db>) -> Self {
        let paragraphs: &[crate::text::CollectedParagraph] =
            match crate::text::collect_text(db, build).as_ref() {
                Some(collected) => &collected.paragraphs,
                None => &[],
            };
        let pauses = paragraphs
            .iter()
            .enumerate()
            .flat_map(|(i, paragraph)| {
                paragraph
                    .pauses
                    .iter()
                    .map(move |(at, pause)| (*pause, (i, *at)))
            })
            .collect();
        Self { paragraphs, pauses }
    }

    /// [`AfterPause`] for the unreached pauses `pauses`.
    fn after(&self, pauses: &[Location]) -> AfterPause {
        let mut first: HashMap<usize, usize> = HashMap::new();
        for pause in pauses {
            if let Some(&(i, at)) = self.pauses.get(pause) {
                let from = first.entry(i).or_insert(at);
                *from = (*from).min(at);
            }
        }
        let mut out = AfterPause::new();
        // In the order of the paragraphs, so that paragraphs that share a
        // location, as a drawing's labels may (#1276), merge the same way
        // whatever order the pauses came in.
        let mut first: Vec<(usize, usize)> = first.into_iter().collect();
        first.sort_unstable();
        for (i, from) in first {
            let paragraph = &self.paragraphs[i];
            let mut before: HashMap<folio_component::SourceRef, usize> = HashMap::new();
            let mut after: HashSet<folio_component::SourceRef> = HashSet::new();
            for source in &paragraph.sources {
                let node = crate::span_map::source_ref(source.span);
                // Detached text has no node of its own to tell apart.
                if node == folio_component::SourceRef::DETACHED {
                    continue;
                }
                if source.range.start >= from {
                    after.insert(node);
                } else if source.within.start == 0
                    || source.within == crate::text::TextSource::WHOLE
                {
                    *before.entry(node).or_default() += 1;
                }
            }
            if after.is_empty() {
                continue;
            }
            // A node that two paragraphs of one location share is left out
            // from the earlier of its places.
            let text = out.entry(paragraph.location).or_default();
            for node in after {
                let n = before.get(&node).copied().unwrap_or(0);
                let entry = text.skip.entry(node).or_insert(n);
                *entry = (*entry).min(n);
            }
        }
        out
    }
}

/// What [`hide_in`] leaves out.
struct HideCx<'a> {
    hidden: &'a HashSet<Location>,
    sources: &'a HashSet<folio_component::SourceRef>,
    after_pause: &'a AfterPause,
}

/// Where [`hide_in`] is in a paragraph that a pause cuts: its text after
/// the pause, the glyph run it is in, and the occurrence of each node it
/// has reached, with where the node's last glyph was.
struct Paused<'a> {
    text: &'a PausedText,
    /// The glyph runs reached, counted from 1.
    run: usize,
    seen: HashMap<folio_component::SourceRef, Seen>,
}

/// The last glyph of a node that [`Paused`] reached.
struct Seen {
    occurrence: usize,
    /// The bytes of the node's text it starts at.
    start: u32,
    /// Its run, and the bytes of the run's text it starts at: the glyphs
    /// of one cluster (a letter and its marks) share them.
    run: usize,
    at: u32,
}

impl Paused<'_> {
    /// Whether the glyph of node `node` that shows bytes from `start` of
    /// its text, and from `at` of its run's, is left out, the glyphs taken
    /// in reading order: a glyph that starts before the last one of its
    /// node, or where it does but in another cluster, starts the node's
    /// next occurrence.
    fn hides(&mut self, node: folio_component::SourceRef, start: u32, at: u32) -> bool {
        if !self.text.skip.contains_key(&node) {
            return false;
        }
        let run = self.run;
        let occurrence = match self.seen.get_mut(&node) {
            Some(seen) => {
                let cluster = seen.run == run && seen.at == at;
                if start < seen.start || (start == seen.start && !cluster) {
                    seen.occurrence += 1;
                }
                seen.start = start;
                seen.run = run;
                seen.at = at;
                seen.occurrence
            }
            None => {
                self.seen.insert(
                    node,
                    Seen {
                        occurrence: 0,
                        start,
                        run,
                        at,
                    },
                );
                0
            }
        };
        self.text.hides(node, occurrence)
    }
}

/// The source nodes of the instances `fragment` shows that `hidden` does
/// not hold.
fn shown_sources(
    fragment: &Fragment,
    hidden: &HashSet<Location>,
    around: Location,
    out: &mut HashSet<folio_component::SourceRef>,
) {
    let own = match fragment.location() {
        Location::DETACHED => around,
        location => location,
    };
    let note = |location: Location, out: &mut HashSet<folio_component::SourceRef>| {
        if location != Location::DETACHED && !hidden.contains(&location) {
            out.insert(location.source);
        }
    };
    note(own, out);
    for (_, item) in &fragment.items {
        match item {
            FragmentItem::Group(group) => {
                if !hidden.contains(&group.location()) {
                    shown_sources(group, hidden, own, out);
                }
            }
            FragmentItem::Text(run) => {
                for i in 0..run.glyphs.len() {
                    let location = match run.instance(i) {
                        Location::DETACHED => own,
                        location => location,
                    };
                    note(location, out);
                }
            }
            FragmentItem::Object(object) => note(object.location, out),
            FragmentItem::Image(image) => note(image.location, out),
            _ => {}
        }
    }
}

/// [`hide`], with the source nodes of `hidden`.
fn hide_in<'a>(
    fragment: &Fragment,
    cx: &HideCx<'a>,
    around: Location,
    paused: Option<&mut Paused<'a>>,
) -> Fragment {
    let hidden = cx.hidden;
    let sources = cx.sources;
    let own = match fragment.location() {
        Location::DETACHED => around,
        location => location,
    };
    // The text after an unreached pause of the paragraph this box is, or
    // is in.
    let mut local = match fragment.location() {
        Location::DETACHED => None,
        location => cx.after_pause.get(&location).map(|text| Paused {
            text,
            run: 0,
            seen: HashMap::new(),
        }),
    };
    let mut paused = match local.as_mut() {
        Some(local) => Some(local),
        None => paused,
    };
    let mut out = fragment.clone();
    let mut items = EcoVec::new();
    for (pos, item) in &fragment.items {
        match item {
            FragmentItem::Group(group) => {
                if hidden.contains(&group.location()) {
                    continue;
                }
                items.push((
                    *pos,
                    FragmentItem::Group(hide_in(group, cx, own, paused.as_deref_mut())),
                ));
            }
            FragmentItem::Text(run) => {
                // Every glyph is counted, in reading order, so that the
                // occurrences of a node after a pause are told apart: a run
                // whose text goes from right to left has its glyphs, which
                // are in visual order, backwards.
                let mut after = vec![false; run.glyphs.len()];
                if let Some(paused) = paused.as_deref_mut() {
                    paused.run += 1;
                    let backwards = run
                        .glyphs
                        .first()
                        .zip(run.glyphs.last())
                        .is_some_and(|(first, last)| first.range.start > last.range.start);
                    let order: Vec<usize> = if backwards {
                        (0..run.glyphs.len()).rev().collect()
                    } else {
                        (0..run.glyphs.len()).collect()
                    };
                    for i in order {
                        let glyph = &run.glyphs[i];
                        after[i] =
                            paused.hides(glyph.source.0, glyph.source.1.start, glyph.range.start);
                    }
                }
                let shown = |i: usize| {
                    let location = match run.instance(i) {
                        Location::DETACHED => own,
                        location => location,
                    };
                    !hidden.contains(&location) && !after[i]
                };
                if (0..run.glyphs.len()).all(shown) {
                    items.push((*pos, item.clone()));
                    continue;
                }
                // The visible stretches of the run, each where it stood.
                let mut x = Abs::zero();
                let mut start = None;
                let mut start_x = Abs::zero();
                for i in 0..=run.glyphs.len() {
                    let visible = i < run.glyphs.len() && shown(i);
                    match (visible, start) {
                        (true, None) => {
                            start = Some(i);
                            start_x = x;
                        }
                        (false, Some(first)) => {
                            let part = sub_run(run, first, i);
                            items.push((
                                Point::new(pos.x + start_x, pos.y),
                                FragmentItem::Text(part),
                            ));
                            start = None;
                        }
                        _ => {}
                    }
                    if i < run.glyphs.len() {
                        x += run.glyphs[i].x_advance.at(run.size);
                    }
                }
            }
            FragmentItem::Object(object) if hidden.contains(&object.location) => {}
            FragmentItem::Image(image) if hidden.contains(&image.location) => {}
            FragmentItem::Shape { source, .. } if sources.contains(source) => {}
            _ if hidden.contains(&own) => {}
            _ => items.push((*pos, item.clone())),
        }
    }
    out.items = items;
    out
}

/// The glyphs `first..end` of a run, as a run of their own, with the
/// instances they come from.
fn sub_run(run: &folio_component::GlyphRun, first: usize, end: usize) -> folio_component::GlyphRun {
    let mut part = run.clone();
    part.glyphs = run.glyphs[first..end].iter().cloned().collect();
    let mut instances = EcoVec::new();
    let opening = run.instance(first);
    if opening != Location::DETACHED || !run.instances.is_empty() {
        instances.push((0, opening));
    }
    for &(at, location) in &run.instances {
        let at = at as usize;
        if at > first && at < end {
            instances.push((u32::try_from(at - first).unwrap_or(u32::MAX), location));
        }
    }
    part.instances = instances;
    part
}

/// Warns at each slide of a build that takes more than one page (SPEC
/// §11.3): its content is taller than its layout's body, so the page
/// builder set the rest on more pages of its master.
fn report_slide_overflow(db: &dyn Db, build: Build<'_>, pages: &Pages) {
    let Some(slides) = crate::pipeline::sequence(db, build)
        .as_ref()
        .and_then(|s| s.slides.clone())
    else {
        return;
    };
    let firsts = slide_starts(pages, &slides);
    for (i, slide) in slides.slides.iter().enumerate() {
        let Some(first) = firsts[i] else {
            continue;
        };
        let next = firsts[i + 1..]
            .iter()
            .flatten()
            .next()
            .copied()
            .unwrap_or(pages.pages.len());
        let taken = next.saturating_sub(first);
        if taken > 1 {
            diag::report(
                db,
                Diagnostic::warning(
                    slide.span,
                    eco_format!("this slide does not fit on one page, and takes {taken}"),
                )
                .with_code(codes::PAGE_OVERFLOW)
                .with_hint(
                    "shorten the slide, split it in two, or give its layout a larger body area",
                ),
            );
        }
    }
}

/// The pages of a build through the page with index `last`, or all of
/// them when it has no more; or `None` when the document could not be
/// styled. The preview lays out the pages a reader sees before the rest
/// (SPEC §12.2): page breaking goes front to back, so the pages before
/// the last visible one are needed anyway, and those after it are not.
///
/// Each page is what [`pages()`] makes of it, through the same page
/// cache, so that [`pages()`] finds these pages there afterwards and only
/// lays out the rest. A blank page that `break-before` pads with counts
/// as a page, so the result may hold a page more than asked for. This is
/// not a query: it reports nothing, and [`pages()`] reports what the
/// pages relax or cannot fit, margin notes that overflow their column
/// among them (SPEC §7.6). An edit stops it between pages, as it does
/// [`pages()`]. A build whose page-number references need the bounded
/// fixpoint (SPEC §2.3) runs its layout passes first, as the build's
/// styled tree depends on them. A build whose furniture prints the count
/// of pages gives all of them, the pages [`pages()`] gives, since the
/// first need the count (D-1330-1).
pub fn pages_through(db: &dyn Db, build: Build<'_>, last: usize) -> Option<FirstPages> {
    let lines = lines(db, build).as_ref()?;
    let text = text(db, build).as_ref()?;
    let styled = step_styled(db, build)?;
    // Furniture that prints the count needs every page (D-1330-1): they
    // are the build's pages, laid out once.
    if super::furniture::counts_pages(styled) {
        return pages(db, build).clone().map(|pages| FirstPages {
            pages,
            complete: true,
        });
    }
    let props = &styled.properties;
    let fonts = fonts(db, build.project(db));
    let (master, _) = PageMaster::checked(&styled.page, props);
    let furnish = |style: &ComputedStyle, part: Option<&Name>, text: &str| {
        let key = FurnitureKey::new(
            db,
            build,
            style.clone(),
            part.cloned(),
            EcoString::from(text),
        );
        furniture_text(db, key).as_ref()
    };
    let draw = |drawing: &crate::style::TemplateDrawing| draw_furniture(db, build, drawing);
    let backdrop = |backdrop: &Arc<crate::style::PageBackdrop>| {
        crate::text::text_page_backdrop(
            db,
            crate::text::PageBackdropKey::new(db, build, backdrop.clone()),
        )
        .as_ref()
    };
    let host = component_host(db, build.project(db));
    let project = build.project(db);
    let doc = doc_fields(db, build);
    let deck = deck_sections(db, build);
    let call_furniture = |c: &folio_component::Registered, function: &str, page: &PageView| {
        call_furniture(db, project, c, function, page)
    };
    let slides = aligning(db, build);
    let input = Input {
        text,
        lines,
        props,
        fonts,
        master,
        styled,
        furnish: Some(&furnish),
        draw: Some(&draw),
        backdrop: Some(&backdrop),
        containers: &Containers::new(host.as_ref(), styled, build.target(db)),
        host: host.as_ref(),
        call_furniture: Some(&call_furniture),
        lang: eco_format!("{}", build.project(db).manifest(db).project.lang.v),
        slides: slides.as_ref(),
        doc: &doc,
        deck: deck.as_ref(),
        look_ahead: may_look_ahead(db, build) && deck.is_none() && slides.is_none(),
    };
    let page_refs = resolution(db, build)
        .map(|r| r.pages.clone())
        .unwrap_or_default();
    let (pages, complete, _) = build_pages(
        &input,
        db.layout_cache(),
        db.page_cache(),
        Regions::default(),
        Some(last),
        &mut || db.unwind_if_revision_cancelled(),
        &mut |_, _| {},
    );
    Some(FirstPages {
        pages: Pages { page_refs, ..pages },
        complete,
    })
}

/// The pages of a build as [`pages()`] makes them, from the stages before
/// it, in regions that the test hooks `regions` change; with `cache` and
/// `pages` for the line-break and page caches. Reports nothing.
pub fn paginate(
    text: &Text,
    lines: &Lines,
    styled: &Styled,
    fonts: &Fonts,
    cache: &Cache,
    pages: &PageCache,
    regions: Regions<'_>,
) -> Pages {
    let props = &styled.properties;
    let (master, _) = PageMaster::checked(&styled.page, props);
    let input = Input {
        text,
        lines,
        props,
        fonts,
        master,
        styled,
        // Test hooks lay out the flow; furniture is drawn by the queries.
        furnish: None,
        draw: None,
        backdrop: None,
        containers: &Containers::default(),
        host: None,
        call_furniture: None,
        lang: EcoString::new(),
        slides: None,
        doc: &[],
        deck: None,
        look_ahead: true,
    };
    build_pages(
        &input,
        cache,
        pages,
        regions,
        None,
        &mut || {},
        &mut |_, _| {},
    )
    .0
}

/// Makes a page cache forget the pages no call has asked for in a while
/// when it is dropped, however the call of the page builder that holds it
/// ends.
struct Sweep<'a> {
    cache: &'a PageCache,
    now: u64,
    /// Whether the call is one that sweeps: a call that lays out the first
    /// pages only forgets nothing.
    on: bool,
}

impl Drop for Sweep<'_> {
    fn drop(&mut self) {
        if self.on {
            self.cache.sweep(self.now);
        }
    }
}

/// The backdrop of a page master placed on its pages: the backdrop, the master,
/// what it draws with its content hash, and the boxes it reserves.
type PlacedOnce = (
    Arc<crate::style::PageBackdrop>,
    PageMaster,
    Option<(u64, Fragment)>,
    EcoVec<super::ReservedRegion>,
);

/// Gives the text of the backdrop of a page master (SPEC §7.1).
type PageBackdropText<'a> =
    dyn Fn(&Arc<crate::style::PageBackdrop>) -> Option<&'a crate::text::TextPageBackdrop> + 'a;

/// Draws a block's background and borders into a fragment the size of its
/// border box, whole.
pub(super) fn decorate(fragment: &mut Fragment, block: &super::BlockBox) {
    assemble::decorate(fragment, block, true, true, false);
}

/// What the page builder reads of the stages before it.
struct Input<'a> {
    text: &'a Text,
    lines: &'a Lines,
    props: &'a Properties,
    fonts: &'a Fonts,
    master: PageMaster,
    /// The styles of the masters (SPEC §7.1).
    styled: &'a Styled,
    /// The text of the furniture of pages, where they print any.
    furnish: Option<&'a Furnish<'a>>,
    /// The drawings of furniture laid out, where it prints any (D-2058-1).
    draw: Option<&'a super::furniture::Draw<'a>>,
    /// The backdrops of the masters, where the pages draw any.
    backdrop: Option<&'a PageBackdropText<'a>>,
    /// The layout containers of the components in use (SPEC §3.3).
    containers: &'a Containers,
    /// The components in use, whose furniture functions headers and
    /// footers call (SPEC §3.2).
    host: Option<&'a ComponentHost>,
    /// How headers and footers call a component's furniture function: a
    /// package's through the evaluator (#1562).
    call_furniture: Option<&'a super::furniture::CallFurniture<'a>>,
    /// The manifest's language, which `lang: auto` stands for.
    lang: EcoString,
    /// The slides whose content it aligns ([`aligning`]).
    slides: Option<&'a Aligning<'a>>,
    /// The fields of the document's `#doc` call as plain text, which
    /// `field(doc.<name>)` prints (D-1331-1).
    doc: &'a [(EcoString, EcoString)],
    /// The deck sections of a deck, which `section-number()` and
    /// `section-count()` print (#1638); `None` for a document of pages.
    deck: Option<&'a super::furniture::DeckSections>,
    /// Whether its pages may be broken by looking at those after them
    /// ([`lookahead`]): those of a PDF or the preview, not of a deck.
    look_ahead: bool,
}

/// Whether the pages of a build may be broken by looking at those after them
/// ([`lookahead`], D-2103-1): Word and PowerPoint break pages by themselves,
/// one after another, so what their files take from the pages does as well.
fn may_look_ahead(db: &dyn Db, build: Build<'_>) -> bool {
    build.target(db) == crate::project::Target::Pdf
}

/// The fields of the document's `#doc` call as the variant shows them, as
/// the plain text on one line that `field(doc.<name>)` prints, by name
/// (D-1331-1, D-2053-1): content reads as its text, without the places of
/// inline objects, as the file's metadata reads it, and an array's items
/// are joined by commas.
pub fn doc_fields(db: &dyn Db, build: Build<'_>) -> Vec<(EcoString, EcoString)> {
    let Some(root) = crate::pipeline::selected_root(db, build) else {
        return Vec::new();
    };
    root.fields
        .iter()
        .filter(|(name, _)| name.as_str() != folio_component::BODY && !name.contains('@'))
        .filter_map(|(name, value)| {
            let at = crate::style::TextPlace::new(root.location, name);
            let value = slide_value(db, build, &at, value)?;
            Some((name.clone(), super::furniture::slide_text(&value)?))
        })
        .collect()
}

/// The deck sections of a build of slides as its furniture reads them
/// (#1638): `None` for a document.
/// What the furniture of each slide of a deck reads (D-1638-1, D-1638-2),
/// by the slide's index in its [`crate::pipeline::slides::Slides`]: the
/// number, from 1, of its outermost deck section and its own fields, as
/// text where they print; and the titles of the deck's outermost
/// sections. `None` for a document.
pub fn slide_furniture(db: &dyn Db, build: Build<'_>) -> Option<SlideFurniture> {
    let deck = deck_sections(db, build)?;
    Some(SlideFurniture {
        slides: deck
            .slides
            .iter()
            .map(|slide| {
                let fields = slide
                    .fields
                    .iter()
                    .filter_map(|(name, value)| {
                        Some((name.clone(), super::furniture::slide_text(value)?))
                    })
                    .collect();
                (slide.section, fields)
            })
            .collect(),
        sections: deck.titles.clone(),
    })
}

/// A slide's fields as text, by name.
pub type SlideFields = Vec<(EcoString, EcoString)>;

/// What the furniture of a deck's slides reads ([`slide_furniture`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SlideFurniture {
    /// Each slide's outermost deck section, from 1, and its fields as
    /// text, by name.
    pub slides: Vec<(Option<usize>, SlideFields)>,
    /// The titles of the deck's outermost sections.
    pub sections: EcoVec<EcoString>,
}

fn deck_sections(db: &dyn Db, build: Build<'_>) -> Option<super::furniture::DeckSections> {
    let sequenced = crate::pipeline::sequence(db, build).as_ref()?;
    let slides = sequenced.slides.as_ref()?;
    let root = crate::pipeline::selected_root(db, build)?;
    let wanted: HashSet<Location> = slides.sections.iter().map(|s| s.heading).collect();
    let headings: HashMap<Location, &crate::eval::Element> =
        crate::mapping::elements_at(root, &wanted)
            .into_iter()
            .map(|e| (e.location, e))
            .collect();
    // Each heading's text on one line, as `field(doc.title)` reads.
    let titles: Vec<EcoString> = slides
        .sections
        .iter()
        .map(|section| {
            let text = match headings.get(&section.heading).and_then(|h| h.field("body")) {
                Some(crate::eval::Value::Content(body)) => {
                    let at = crate::style::TextPlace::new(section.heading, "body");
                    crate::model::reading(db, build, &at, body)
                }
                _ => EcoString::new(),
            };
            let words: Vec<&str> = text
                .split(|c: char| c.is_whitespace() || c == '\u{FFFC}')
                .filter(|w| !w.is_empty())
                .collect();
            EcoString::from(words.join(" "))
        })
        .collect();
    // Each slide's named fields (D-1638-1), content as its text.
    let starts: HashSet<Location> = slides.slides.iter().map(|s| s.start).collect();
    let elements: HashMap<Location, &crate::eval::Element> =
        crate::mapping::elements_at(root, &starts)
            .into_iter()
            .map(|e| (e.location, e))
            .collect();
    let fields = |start: Location| -> EcoVec<(EcoString, Value)> {
        let Some(element) = elements.get(&start) else {
            return EcoVec::new();
        };
        let schema = crate::model::schema(db, build.project(db), &element.name);
        element
            .fields
            .iter()
            .filter(|(name, _)| crate::pipeline::slides::is_own_field(schema, name))
            .filter_map(|(name, value)| {
                let at = crate::style::TextPlace::new(start, name);
                Some((name.clone(), slide_value(db, build, &at, value)?))
            })
            .collect()
    };
    Some(super::furniture::DeckSections::new(
        slides, &titles, &fields,
    ))
}

/// `text` on one line: its words joined by single spaces, without the
/// places of inline objects. A narrow no-break space joins the parts of a
/// number (SPEC §4.4) and stays, as in the file's metadata.
fn one_line(text: &str) -> EcoString {
    let words: Vec<&str> = text
        .split(|c: char| (c.is_whitespace() && c != '\u{202F}') || c == '\u{FFFC}')
        .filter(|w| !w.is_empty())
        .collect();
    words.join(" ").into()
}

/// A field of a slide or of the document as furniture and packages read
/// it (D-1638-1, D-2053-1): text and content as text on one line.
fn slide_value(
    db: &dyn Db,
    build: Build<'_>,
    at: &crate::style::TextPlace<'_>,
    value: &crate::eval::Value,
) -> Option<Value> {
    use crate::eval::Value as V;
    Some(match value {
        V::Content(content) => Value::Str(one_line(&crate::model::reading(db, build, at, content))),
        V::Str(text) => Value::Str(one_line(text)),
        V::Int(n) => Value::Int(*n),
        V::Float(n) => Value::Number(*n),
        V::Bool(b) => Value::Bool(*b),
        V::Array(items) => Value::Array(
            items
                .iter()
                .filter_map(|item| slide_value(db, build, at, item))
                .collect(),
        ),
        _ => return None,
    })
}

/// What a page reports: the page, and the paragraphs, by index into the
/// build's text, whose lines it broke.
type Notes<'a> = dyn FnMut(&PageOut, &[(usize, &ParagraphLayout)]) + 'a;

/// A drawing of a build's page furniture laid out (D-2058-1).
fn draw_furniture<'a>(
    db: &'a dyn Db,
    build: Build<'a>,
    drawing: &crate::style::TemplateDrawing,
) -> Option<&'a LaidImage> {
    let key = crate::text::FurnitureDrawingKey::new(db, build, Arc::new(drawing.clone()));
    super::furniture::furniture_drawing(db, key).as_ref()
}

/// Builds the pages, through the page with index `last` when it is given,
/// calling `check` before each page, before each block of the flows it
/// builds and between the paragraphs it breaks, which may unwind, and
/// `notes` with each
/// page and the paragraphs, by index, whose lines it reports; with whether
/// the pages are all the build's.
fn build_pages(
    input: &Input<'_>,
    layout_cache: &Cache,
    cache: &PageCache,
    regions: Regions<'_>,
    last: Option<usize>,
    check: &mut dyn FnMut(),
    notes: &mut Notes<'_>,
) -> (Pages, bool, Placements) {
    let Input {
        text,
        lines,
        props,
        fonts,
        master,
        styled,
        furnish,
        draw,
        containers,
        host,
        call_furniture,
        doc,
        deck,
        ..
    } = *input;
    // The first pages are laid out on the clock of the `pages` call before
    // them, and forget nothing, so that they do not age the pages that only
    // the `pages` calls ask for.
    let now = match last {
        None => cache.tick(),
        Some(_) => cache.now(),
    };
    // The cache forgets what it would have however the call ends: an
    // edit that stops it, or a panic, unwinds through the guard (#261).
    let _sweep = Sweep {
        cache,
        now,
        on: last.is_none(),
    };
    let caches = Caches {
        cache: layout_cache,
        shared: &cache.shared,
        now,
        containers,
    };
    // The document's language, which furniture functions print words in.
    // `lang: auto` stands for the manifest's language.
    let lang: EcoString = match text.root.style.value(props, super::builtin(props, "lang")) {
        Some(Value::Str(lang)) if !lang.is_empty() => lang.clone(),
        _ => input.lang.clone(),
    };
    // The last running mark of each element set on the pages so far, in
    // the order the elements first set one (SPEC §7.8): the furniture part
    // of the flow state.
    let mut carried: Vec<Mark> = Vec::new();
    let furnisher = furnish.map(|furnish| Furnisher {
        furnish,
        draw,
        props,
        fonts,
        caches,
        host,
        call: call_furniture,
        doc,
        deck,
    });
    // The backdrops of the masters placed, each once for its pages (SPEC
    // §7.1): what it draws with its hash, and the boxes it reserves.
    let mut backdrops: Vec<PlacedOnce> = Vec::new();
    // Draws the backdrop of a page's master on it, behind its body; the hash
    // of what the page then shows, and the boxes the backdrop reserves.
    let mut backed = |page: &mut Fragment, hash: u64, master: &PageMaster, style: &MasterStyle| {
        let (Some(backdrop), Some(furnisher), Some(text_of)) =
            (&style.backdrop, furnisher.as_ref(), input.backdrop)
        else {
            return (hash, EcoVec::new());
        };
        let at = backdrops
            .iter()
            .position(|(f, m, ..)| Arc::ptr_eq(f, backdrop) && m == master)
            .unwrap_or_else(|| {
                let placed =
                    text_of(backdrop).map(|text| furnisher.place_page_backdrop(text, master));
                let group = placed
                    .as_ref()
                    .and_then(|placed| placed.fragment(master.size, fonts));
                let drawn = group.map(|group| (content_hash(&group), group));
                let regions = placed.map(|placed| placed.regions).unwrap_or_default();
                backdrops.push((backdrop.clone(), *master, drawn, regions));
                backdrops.len() - 1
            });
        let (_, _, drawn, regions) = &backdrops[at];
        let Some((drawn_hash, group)) = drawn else {
            return (hash, regions.clone());
        };
        assemble::insert_backdrop(page, master, group.clone());
        let mut mixed = Fx::default();
        mixed.write_u64(hash);
        mixed.write_u64(*drawn_hash);
        (mixed.finish(), regions.clone())
    };
    // Furniture that prints how many pages the build has is set once they
    // are all laid out (D-1330-1): each page's waits, by its index, with
    // what it is set from.
    let counts = furnisher.is_some() && super::furniture::counts_pages(styled);
    let mut unfurnished: Vec<(usize, PageView, PageMaster, MasterStyle, bool)> = Vec::new();
    // A page with its furniture (SPEC §7.1), and the hash of what it shows;
    // the page as it is where its furniture waits for the count.
    let furnished = |mut fragment: Fragment,
                     hash: u64,
                     view: &PageView,
                     master: &PageMaster,
                     style: &MasterStyle,
                     blank: bool,
                     unfurnished: &mut Vec<(usize, PageView, PageMaster, MasterStyle, bool)>,
                     at: usize| {
        if counts {
            unfurnished.push((at, view.clone(), *master, style.clone(), blank));
            return (fragment, hash, EcoVec::new());
        }
        let Some((group, parts)) = furnisher
            .as_ref()
            .and_then(|f| f.furniture(view, None, master, style, blank))
        else {
            return (fragment, hash, EcoVec::new());
        };
        let mut mixed = Fx::default();
        mixed.write_u64(hash);
        mixed.write_u64(content_hash(&group));
        fragment.push_fragment(Point::default(), group);
        (fragment, mixed.finish(), parts)
    };
    let sizes = Sizes {
        inline: regions.object,
        block: regions.block,
        maths: &lines.maths,
    };
    // The leaves of layout containers' child flows whose running marks a
    // page has set, by the container's leaf (#1120) and, for a container
    // nested in others, its leaves of their child flows (#1207).
    let mut child_marked: HashSet<Vec<usize>> = HashSet::new();
    // The page style of each master, which may open a layout container for
    // the body (SPEC §3.3, #1120): a later page's, on the right.
    let mut page_styles: Vec<(Option<EcoString>, ComputedStyle)> =
        vec![(None, styled.master(None, false, false).page.clone())];
    for m in styled.masters.iter().filter(|m| m.name.is_some()) {
        if !page_styles.iter().any(|(n, _)| *n == m.name) {
            let page = styled.master(m.name.as_deref(), false, false).page.clone();
            page_styles.push((m.name.clone(), page));
        }
    }
    // Each master as it is on every page it may style.
    let mut masters: Vec<PageMaster> = Vec::new();
    for (name, _) in &page_styles {
        for (first, left) in [(true, false), (false, false), (true, true), (false, true)] {
            let style = styled.master(name.as_deref(), first, left);
            let of = PageMaster::of(&style.page, props);
            masters.push(match spread::in_spreads(&styled.page, props) && left {
                true => of.mirrored(),
                false => of,
            });
        }
    }
    // The margin columns of the pages whose body is as wide as a flow's,
    // which blocks with `extend` take in (SPEC §7.1, D-851-1).
    let settings = |width: Abs| -> EcoVec<Setting> {
        let mut out: EcoVec<Setting> = EcoVec::new();
        for of in &masters {
            let setting = Setting::of(of).filter(|_| of.body.size.width == width);
            out.extend(setting.filter(|s| !out.contains(s)));
        }
        out
    };
    // The flow of the text in a body of each size its pages' masters have,
    // the default master's first: tables, measured spaces and `min-height`
    // laid out in that body (SPEC §7.1). Lines broken at another width are
    // kept with their flow.
    let mut flows: Vec<(Size, Rc<Flow>)> = vec![(
        master.body.size,
        Rc::new(Flow::new(
            text,
            caches,
            &lines.paragraphs,
            &lines.slots,
            props,
            fonts,
            master.body.size.width,
            master.body.size.height,
            sizes,
            &lines.grids,
            &page_styles,
            settings(master.body.size.width),
            NoteWidths::of(&masters, master.body.size.width),
            &mut *check,
        )),
    )];
    // The lines broken at each width other than the default master's, kept
    // for the reports of `pages` (#690).
    let mut brokens: Vec<(Abs, super::Broken)> = Vec::new();
    let flow_for = |flows: &mut Vec<(Size, Rc<Flow>)>,
                    brokens: &mut Vec<(Abs, super::Broken)>,
                    size: Size,
                    check: &mut dyn FnMut()|
     -> usize {
        if let Some(at) = flows.iter().position(|(s, _)| *s == size) {
            return at;
        }
        if size.width != master.body.size.width && !brokens.iter().any(|(w, _)| *w == size.width) {
            let broken = super::lines_at(
                text,
                props,
                fonts,
                lines.maths.clone(),
                layout_cache,
                input.containers,
                size.width,
                super::flow::GridRegions::Pages,
                &mut *check,
            );
            brokens.push((size.width, broken));
        }
        let at_width = match brokens.iter().find(|(w, _)| *w == size.width) {
            Some((_, broken)) => &broken.lines,
            None => lines,
        };
        let flow = Flow::new(
            text,
            caches,
            &at_width.paragraphs,
            &at_width.slots,
            props,
            fonts,
            size.width,
            size.height,
            sizes,
            &at_width.grids,
            &page_styles,
            settings(size.width),
            NoteWidths::of(&masters, size.width),
            &mut *check,
        );
        flows.push((size, Rc::new(flow)));
        flows.len() - 1
    };
    // The master of each page (SPEC §7.1): of the name the leaf it starts
    // at asks for, as `page:first`, `page:left` and `page:right` style it,
    // mirrored on a left-hand page of a two-sided document (D-77-1).
    // Pages count from 1, so the first is a right-hand page.
    let page_value = |name: &str| styled.page.value(props, super::builtin(props, name));
    let two_sided = spread::in_spreads(&styled.page, props);
    let keeps_spreads = two_sided && spread::any_kept(text, props);
    let multiple = match page_value("page-count-multiple") {
        Some(Value::Int(n @ (2 | 4))) => *n as usize,
        _ => 1,
    };
    let mut memo: HashMap<(Option<EcoString>, bool, bool), PageMaster> = HashMap::new();
    let mut master_of = |furniture: &Furniture| -> PageMaster {
        if let Some(f) = regions.master {
            return f(furniture.number - 1);
        }
        let (first, left) = (furniture.first(), furniture.left());
        let name = furniture.master.as_ref();
        *memo.entry((name.cloned(), first, left)).or_insert_with(|| {
            let style = styled.master(name.map(|n| n.as_str()), first, left);
            let master = PageMaster {
                background: style.background,
                body_area: style.body_area,
                ..PageMaster::of(&style.page, props)
            };
            if two_sided && left {
                master.mirrored()
            } else {
                master
            }
        })
    };
    // Whether the pages of a master are broken by looking at the pages after
    // them (`page-breaks`, SPEC §7.1), which its first and left-hand pages
    // do not change.
    let looks_ahead = |name: Option<&EcoString>| {
        let page = &styled.master(name.map(|n| n.as_str()), false, false).page;
        !matches!(
            page.value(props, super::builtin(props, "page-breaks")),
            Some(Value::Keyword(word)) if word.as_str() == "forward"
        )
    };
    // What each page's style gives its floats (SPEC §7.5): shares of the
    // body between 0 and 1, and a count of top floats.
    let limits = |page: &ComputedStyle| {
        let value = |name: &str| page.value(props, super::builtin(props, name));
        let ratio = |name: &str, default: f64| match value(name) {
            Some(Value::Ratio(r)) if r.get().is_finite() => r.get().clamp(0.0, 1.0),
            _ => default,
        };
        Limits {
            area: ratio("float-area-max", Limits::DEFAULT.area),
            text: ratio("text-area-min", Limits::DEFAULT.text),
            top: match value("max-floats-top") {
                Some(Value::Int(n)) => usize::try_from(*n).unwrap_or(0),
                _ => Limits::DEFAULT.top,
            },
        }
    };
    let blank_name: EcoString = "blank".into();
    let master_style = |furniture: &Furniture| {
        styled.master(
            furniture.master.as_deref(),
            furniture.first(),
            furniture.left(),
        )
    };
    let furniture = |page: usize, master: Option<&EcoString>| Furniture {
        number: page + 1,
        master: master.cloned(),
    };

    // The page and its body are boxes of the document.
    let root = text.root.location;
    // Glyph runs name their fonts by index into the faces, so the faces
    // are part of what every page shows.
    let mut faces = Fx::default();
    fonts.faces().hash(&mut faces);
    let faces = faces.finish();
    let keyed = |hash: u64| {
        let mut keyed = Fx::default();
        keyed.write_u64(hash);
        keyed.write_u64(faces);
        keyed.finish()
    };
    // What the master of page `n` gives its body, in a flow built for a body
    // `body` wide; `style` is its page style.
    let frame = |n: usize, of: &PageMaster, body: Abs, style: &ComputedStyle| {
        let margin = of.margin_column();
        let right = margin.is_some_and(|r| r.origin.x > of.body.origin.x);
        Frame {
            region: of.body.size,
            width: regions.width.map_or(of.body.size.width, |f| f(n)),
            body,
            limits: limits(style),
            margin: margin.map(|r| r.size.width),
            margin_right: right,
            margin_gap: margin.map_or(Abs::zero(), |r| {
                let gap = if right {
                    r.origin.x - (of.body.origin.x + of.body.size.width)
                } else {
                    of.body.origin.x - (r.origin.x + r.size.width)
                };
                gap.max(Abs::zero())
            }),
            margin_outer: of.margin_column.is_some_and(|c| c.outer),
            grid: of.grid,
            note_grid: of.note_grid,
            outer_right: !of.inner_right,
            ends_spread: keeps_spreads && spread::ends_spread(n),
        }
    };
    // The number of each page (D-881-1): by the `page-numbering` of its
    // master, or, in a deck, whose pages show the numbers of their slides,
    // its place.
    let mut numbers = number::PageCounts::default();
    let numbering_of = |page: &ComputedStyle| -> Option<EcoString> {
        if deck.is_some() {
            return Some("1".into());
        }
        match page.value(props, super::builtin(props, "page-numbering")) {
            Some(Value::None) => None,
            Some(Value::Str(pattern)) => Some(pattern.clone()),
            _ => Some("1".into()),
        }
    };
    let mut pages: EcoVec<Page> = EcoVec::new();
    // The slices of broken blocks whose backdrops wait for every page,
    // by the page they are on (SPEC §5.3).
    let mut sliced: Vec<(usize, EcoVec<assemble::Slice>)> = Vec::new();
    let mut hashes = EcoVec::new();
    let mut aligned = EcoVec::new();
    let mut layout = LayoutPart {
        state: State::START,
        queue: EcoVec::new(),
        floats: EcoVec::new(),
    };
    // The flow `state` stands in.
    let mut current = 0;
    let mut complete = true;
    let runs = Runs::new(cache.runs());
    let known = run::Known::default();
    let mut ahead = Lookahead::new(cache, caches, &runs, &known);
    // Test hooks that change a page by its lines or its number lay it out
    // alone.
    let look_ahead = input.look_ahead && regions.reserve.is_none() && regions.stall.is_none();
    let mut follow: Option<RunPage> = None;
    // The margin notes moved on to the next page (SPEC §7.6).
    let mut margin_queue: Vec<Arc<super::flow::Note>> = Vec::new();
    let mut margin_overflow: Vec<Span> = Vec::new();
    // The margin notes no margin column sets, and why.
    let mut margin_errors: Vec<(Span, Unplaced)> = Vec::new();
    // Where pages made no progress (#836).
    let mut stuck: Vec<Span> = Vec::new();
    // The margin notes set past a keepout (SPEC §7.6), and the blocks
    // that ask for a margin column their page does not have (§7.1).
    let mut margin_displaced: Vec<Span> = Vec::new();
    let mut margin_no_part: Vec<(Span, Name)> = Vec::new();
    let mut unextended: Vec<Span> = Vec::new();
    let mut margin_overfull: Vec<Overfull> = Vec::new();
    let mut note_lines: HashMap<usize, Vec<NoteLines>> = HashMap::new();
    // The paragraphs of each note, by index into the build's text, in the
    // order of its flow; made when their lines are first known.
    let mut by_note: Option<HashMap<Location, Vec<usize>>> = None;
    let mut note_displays: Vec<(Location, Abs)> = Vec::new();
    let mut keep_notes = |set: &Reports| {
        for display in &set.displays {
            if !note_displays.contains(display) {
                note_displays.push(*display);
            }
        }
        for (note, line) in &set.lines {
            let index = by_note.get_or_insert_with(|| {
                let placed = super::PlacedInNotes::of(text, props, containers);
                super::note_paragraphs(text, &placed)
            });
            let paragraphs = (note.as_ref())
                .and_then(|note| index.get(note))
                .map_or(&[][..], |list| list);
            // A header row set again is one whose lines are known.
            let at = (paragraphs.iter()).find(|&i| {
                line.repeat == note_lines.contains_key(i) && line.is(&text.paragraphs[*i])
            });
            if let Some(&at) = at {
                let known = note_lines.entry(at).or_default();
                if known.iter().all(|other| other.layout != line.layout) {
                    known.push(line.clone());
                }
            }
        }
    };
    // The markers of notes moved on, until a page sets them.
    let mut margin_markers: Vec<margin::Pending<'_>> = Vec::new();
    let mut run: Vec<RunPage> = Vec::new();
    // What each flow's pages place first, by the flow (#690).
    let mut placed: Vec<(HashSet<usize>, HashSet<Location>)> = Vec::new();
    let mut seen: (HashSet<usize>, HashSet<Location>) = Default::default();
    // Only builds whose masters differ in width report by placement.
    let track = super::masters_vary(styled, props);
    loop {
        // The master the leaf a page starts at asks for: the last leaf's for
        // pages of notes after the end of the flow.
        let name_at = |flow: &Flow, item: usize| {
            let items = &flow.items;
            let item = items.get(item).or(items.last());
            item.and_then(|item| item.master()).cloned()
        };
        // A page starts in the flow of its master's body; a band or a layout
        // container that continues keeps the flow it started in, as a
        // paragraph keeps its breaks.
        let mut prepare = |n: usize, at: usize, mut part: LayoutPart| {
            check();
            let name = name_at(&flows[at].1, part.state.item);
            let dressing = furniture(n, name.as_ref());
            let page_master = master_of(&dressing);
            let mut to = at;
            if part.state.band.is_empty() && part.state.container.is_none() {
                let size = page_master.body.size;
                to = flow_for(&mut flows, &mut brokens, size, &mut *check);
                if to != at {
                    part.state.item = flows[at].1.leaf_in(part.state.item, &flows[to].1);
                }
            }
            let (built, flow) = &flows[to];
            Start {
                at: to,
                flow: flow.clone(),
                part,
                master: page_master,
                frame: frame(n, &page_master, built.width, &master_style(&dressing).page),
            }
        };
        let page_start = prepare(pages.len(), current, layout);
        let flow = &*page_start.flow;
        let page_master = page_start.master;
        let name = name_at(flow, page_start.part.state.item);
        current = page_start.at;
        let LayoutPart {
            state,
            queue,
            floats,
        } = &page_start.part;
        if state.item >= flow.items.len() && queue.is_empty() && floats.is_empty() {
            break;
        }
        // A count needs every page (D-1330-1).
        if !counts && last.is_some_and(|last| pages.len() > last) {
            complete = false;
            // The markers of notes moved on name the next page, which
            // sets them when it has a margin column, as the whole run
            // finds.
            let next = furniture(pages.len(), name.as_ref());
            let next = numbers
                .next(numbering_of(&master_style(&next).page), false)
                .label();
            if let Some(furnisher) = furnisher.as_ref() {
                for marker in &margin_markers {
                    mark(&mut pages, &mut hashes, furnisher, marker, &next, &lang);
                }
            }
            break;
        }
        // `break-before: odd-page` and `even-page` pad with a page of the
        // `blank` master.
        if *state != State::START
            && state.line == 0
            && state.band.is_empty()
            && state.container.is_none()
            && let Some(odd) = flow.boundary(state.item).parity
            && pages.len().is_multiple_of(2) != odd
        {
            let blank = furniture(pages.len(), Some(&blank_name));
            let page_master = master_of(&blank);
            let body = Fragment::new(page_master.body.size);
            let style = master_style(&blank);
            let number = numbers.next(numbering_of(&style.page), true);
            let hash = page_hash(content_hash(&body), &page_master);
            let mut page = dress(&body, root, &page_master);
            let (hash, reserved) = backed(&mut page, hash, &page_master, style);
            let (fragment, hash, furniture) = furnished(
                page,
                hash,
                &view_of(pages.len() + 1, &carried, &[])
                    .with_label(number.label())
                    .with_lang(lang.clone()),
                &page_master,
                style,
                true,
                &mut unfurnished,
                pages.len(),
            );
            hashes.push(keyed(hash));
            pages.push(Page {
                fragment,
                lines: EcoVec::new(),
                contained: EcoVec::new(),
                master: page_master,
                baselines: EcoVec::new(),
                rebroken: EcoVec::new(),
                beside: EcoVec::new(),
                regions: reserved,
                master_name: blank.master.clone(),
                number,
                furniture,
                backdrop: style.backdrop.clone(),
                whole: None,
            });
            // The page after it may have another master, and so another
            // flow.
            layout = page_start.part;
            continue;
        }
        let dressing = furniture(pages.len(), name.as_ref());
        let style = master_style(&dressing);
        let paragraph = |item: usize| match flow.origins[item] {
            Origin::Paragraph(p) => p,
            Origin::Empty => usize::MAX,
        };
        let reserve = regions.reserve.map(|f| {
            move |item: usize, line: usize| {
                f(LineRef {
                    paragraph: paragraph(item),
                    line,
                })
            }
        });
        // The first slide of a deck starts as the slides after it do, whose
        // page break drops the space above them (D-1957-1).
        let drops_start =
            deck.is_some() && *state == State::START && queue.is_empty() && floats.is_empty();
        let request = page_start
            .frame
            .request(flow, caches, None, &page_start.part);
        let page = PageRequest {
            reserve: reserve.as_ref().map(|f| f as &dyn Fn(usize, usize) -> Abs),
            drops_start,
            align: input.slides.and_then(|slides| {
                run::SlideAlign::of(flow, state.item, page_master.body_area, slides)
            }),
            area_tops: input
                .slides
                .map(|slides| run::area_tops(flow, state.item, slides))
                .unwrap_or_default(),
            ..request
        };
        let broken = if look_ahead && looks_ahead(name.as_ref()) {
            ahead.page(pages.len(), &page_start, follow.as_ref(), &mut prepare)
        } else {
            cache.page(&page, follow.as_ref())
        };
        let out = broken.out.clone();
        aligned.extend(out.aligned.iter().cloned());
        unextended.extend(out.unextended.iter().copied());
        follow = runs.after(&out).cloned();
        run.push(broken);
        let fragment = dress(&out.fragment, root, &page_master);
        let mut rebroken: Vec<(usize, &ParagraphLayout)> = out
            .rebroken
            .iter()
            .map(|(k, layout)| (paragraph(state.item + k), &**layout))
            .collect();
        for (k, band) in &out.extended {
            let item = state.item + k;
            let Some(super::flow::Leaf::Band(own)) = flow.items.get(item).map(|i| &i.leaf) else {
                continue;
            };
            let at = flow.cells.partition_point(|(i, _)| *i < item);
            if let Some((_, sources)) = flow.cells.get(at).filter(|(i, _)| *i == item) {
                let sources = sources.iter().skip(own.index_of(band) * own.cells.len());
                cell_paragraphs(band, sources, &mut rebroken);
            }
        }
        notes(&out, &rebroken);
        keep_notes(&out.reported);
        let rebroken_paragraphs: EcoVec<usize> = rebroken.iter().map(|(p, _)| *p).collect();
        // The running marks set on the page (SPEC §7.8): at the leaves
        // whose first line or part it places.
        let starts_inside = state.line > 0 || !state.band.is_empty() || state.container.is_some();
        let ends_inside =
            out.next.line > 0 || !out.next.band.is_empty() || out.next.container.is_some();
        let from = state.item + usize::from(starts_inside);
        let to = state.item + out.next.item + usize::from(ends_inside);
        let lo = flow.marks.partition_point(|(i, _)| *i < from);
        let hi = flow.marks.partition_point(|(i, _)| *i < to);
        let mut placed_marks: Vec<(Vec<usize>, &Mark)> = flow.marks[lo..hi.max(lo)]
            .iter()
            .map(|(i, m)| (vec![*i], m))
            .collect();
        // And those of the leaves of a layout container's child flow it
        // sets, each once, at the first page that sets it (#1120), at any
        // depth of containers nested in one another (#1207).
        for (path, children) in &out.inner {
            let mut path = path.to_vec();
            path[0] += state.item;
            let Some(leaf) = container_at(flow, &path) else {
                continue;
            };
            for &c in children {
                let mut at = path.clone();
                at.push(c);
                if !child_marked.insert(at.clone()) {
                    continue;
                }
                let lo = leaf.flow.marks.partition_point(|(i, _)| *i < c);
                let hi = leaf.flow.marks.partition_point(|(i, _)| *i <= c);
                placed_marks.extend(leaf.flow.marks[lo..hi].iter().map(|(_, m)| (at.clone(), m)));
            }
        }
        // In document order: a leaf's own marks before those of the child
        // flow it holds, and those before the marks of the leaves after it.
        placed_marks.sort_by(|(a, _), (b, _)| a.cmp(b));
        let set: Vec<Mark> = placed_marks.into_iter().map(|(_, m)| m.clone()).collect();
        // Whether the page is the last with content, and the elements it
        // breaks: those the leaf it ends in, or the last it places and the
        // first of the next page, are in (SPEC §3.2, §7.8).
        let next = state.item + out.next.item;
        let last = out.queue.is_empty()
            && out.floats.is_empty()
            && flow.items.get(next..).is_none_or(|rest| {
                rest.iter()
                    .all(|item| matches!(item.leaf, super::flow::Leaf::Empty))
            });
        let open: EcoVec<Location> = match (ends_inside, flow.items.get(next)) {
            (true, Some(item)) => item.stack.iter().map(|(_, l)| *l).collect(),
            (false, Some(item)) if next > state.item => {
                let before = &flow.items[next - 1].stack;
                item.stack
                    .iter()
                    .map(|(_, l)| *l)
                    .filter(|l| before.iter().any(|(_, b)| b == l))
                    .collect()
            }
            _ => EcoVec::new(),
        };
        // The number of the page, as `page-number()` prints it and the
        // markers of margin notes moved on to it name it.
        let number = numbers.next(numbering_of(&style.page), false);
        let printed = number.label();
        // The margin notes (SPEC §7.6): those moved from the pages before,
        // then those anchored on the page. The anchor line of each that
        // moves on gets a marker once a page sets it, naming that page.
        let mut fragment = fragment;
        let mut body_hash = out.hash;
        // A margin note on a page whose master has no margin column as wide
        // as its `note-min-width` is not placed, and is an error (SPEC
        // §7.6, D-81-1).
        let column_width = page_master.margin_column().map(|r| r.size.width);
        let (anchored, missing): (Vec<_>, Vec<_>) =
            out.margin.iter().cloned().partition(|(note, _)| {
                column_width.is_some_and(|w| note.margin.is_some_and(|m| w >= m.min_width))
            });
        for (note, _) in missing {
            let why = if column_width.is_some() {
                Unplaced::Narrow
            } else {
                Unplaced::NoColumn
            };
            margin_errors.push((note.span, why));
        }
        // The notes moved on from the pages before go where this page's
        // column is wide enough for them, as those anchored here do.
        let (fitting, narrow): (Vec<_>, Vec<_>) = std::mem::take(&mut margin_queue)
            .into_iter()
            .partition(|note| {
                column_width.is_none_or(|w| note.margin.is_none_or(|m| w >= m.min_width))
            });
        margin_queue = fitting;
        margin_errors.extend(narrow.iter().map(|note| (note.span, Unplaced::Narrow)));
        margin_errors.extend(
            out.margin_unplaced
                .iter()
                .map(|&span| (span, Unplaced::Nested)),
        );
        if let Some(column) = page_master.margin_column()
            && (!anchored.is_empty() || !margin_queue.is_empty())
        {
            let placed = margin::place(
                &margin_queue,
                &anchored,
                column,
                caches,
                page.note_grid,
                last,
                &out.bleeds,
                page.margin_right,
                page.margin_gap,
                &out.keepouts,
            );
            margin_displaced.extend(placed.displaced.iter().copied());
            margin_no_part.extend(placed.no_part);
            let mut mixed = Fx::default();
            mixed.write_u64(body_hash);
            if let Some(group) = placed.group {
                mixed.write_u64(content_hash(&group));
                fragment.push_fragment(column.origin, group);
            }
            body_hash = mixed.finish();
            // The markers of the notes this page sets, on the pages before,
            // with the number `page-number()` prints on it.
            let mut waiting = Vec::new();
            for marker in std::mem::take(&mut margin_markers) {
                if placed.queue.iter().any(|n| n.location == marker.note) {
                    waiting.push(marker);
                    continue;
                }
                // A figure that turned out too tall for this page's column
                // is set nowhere, and its marker names no page.
                if placed.too_tall.iter().any(|(l, _)| *l == marker.note) {
                    continue;
                }
                if let Some(furnisher) = furnisher.as_ref() {
                    mark(&mut pages, &mut hashes, furnisher, &marker, &printed, &lang);
                }
            }
            margin_markers = waiting;
            for (note, line) in placed.moved {
                margin_markers.push(margin::Pending {
                    note: note.location,
                    page: pages.len(),
                    at: Point::new(column.origin.x, page_master.body.origin.y + line.place()),
                    text: line.text,
                    width: column.size.width,
                    style: &style.page,
                    // The marker stands clear of the notes the page sets
                    // and of the blocks that reach into the column.
                    occupied: placed
                        .occupied
                        .iter()
                        .copied()
                        .chain(
                            out.keepouts
                                .iter()
                                .map(|k| (column.origin.y + k.from, column.origin.y + k.to)),
                        )
                        .collect(),
                    column: (column.origin.y, column.origin.y + column.size.height),
                });
            }
            margin_queue = placed.queue;
            margin_overfull.extend(placed.reported.overfull.iter().copied());
            margin_overflow.extend(placed.overflow);
            margin_errors.extend(placed.nested.iter().map(|&span| (span, Unplaced::Nested)));
            margin_errors.extend(
                placed
                    .too_tall
                    .iter()
                    .map(|&(_, span)| (span, Unplaced::TooTall(column.size.height))),
            );
            keep_notes(&placed.reported);
        }
        let view = view_of(pages.len() + 1, &carried, &set)
            .with_label(printed)
            .with_last(last)
            .with_lang(lang.clone())
            .with_open(open);
        let (hash, reserved) = backed(
            &mut fragment,
            page_hash(body_hash, &page_master),
            &page_master,
            style,
        );
        let (fragment, hash, furniture) = furnished(
            fragment,
            hash,
            &view,
            &page_master,
            style,
            false,
            &mut unfurnished,
            pages.len(),
        );
        for mark in set {
            match carried.iter_mut().find(|m| m.element == mark.element) {
                Some(slot) => *slot = mark,
                None => carried.push(mark),
            }
        }
        hashes.push(keyed(hash));
        let mut contained: Vec<usize> = Vec::new();
        for (k, _, cell) in &out.lines {
            let item = state.item + k;
            if cell.is_some()
                && matches!(
                    flow.items.get(item).map(|i| &i.leaf),
                    Some(super::flow::Leaf::Container(_))
                )
                && let Some(p) = cell
                    .as_ref()
                    .and_then(|path| cell_origin(&flow.cells, item, path))
                && !contained.contains(&p)
            {
                contained.push(p);
            }
        }
        let lines = out
            .lines
            .iter()
            .map(|(k, line, cell)| LineRef {
                paragraph: match cell {
                    None => paragraph(state.item + k),
                    Some(path) => {
                        cell_origin(&flow.cells, state.item + k, path).unwrap_or(usize::MAX)
                    }
                },
                line: *line,
            })
            .collect();
        // The leaves the page read, but for the one the next page starts
        // at, unless it starts inside it.
        let end = state.item + out.next.item;
        let end = if out.next.line > 0 || !out.next.band.is_empty() || out.next.container.is_some()
        {
            end + 1
        } else {
            end
        };
        // The `wrap` floats beside its paragraphs whose `align-point` names
        // a part they do not have (SPEC §7.7).
        for item in &flow.items[state.item.min(flow.items.len())..end.min(flow.items.len())] {
            for float in item.wraps.iter().map(|w| &w.float) {
                margin_no_part.extend(float.no_part.clone().map(|part| (float.span, part)));
            }
        }
        if track {
            if placed.len() <= current {
                placed.resize_with(current + 1, Default::default);
            }
            place(
                flow,
                state.item..end.min(flow.items.len()),
                &out.inner,
                &mut seen,
                &mut placed[current],
            );
        }
        pages.push(Page {
            fragment,
            lines,
            contained: contained.into_iter().collect(),
            baselines: out
                .baselines
                .iter()
                .map(|&b| page_master.body.origin.y + b)
                .collect(),
            rebroken: rebroken_paragraphs,
            beside: out
                .beside
                .iter()
                .map(|b| BesideLine {
                    paragraph: paragraph(state.item + b.paragraph),
                    ..b.clone()
                })
                .collect(),
            regions: reserved,
            master_name: dressing.master.clone(),
            number,
            master: page_master,
            furniture,
            backdrop: style.backdrop.clone(),
            whole: None,
        });
        if !out.slices.is_empty() {
            sliced.push((pages.len() - 1, out.slices.clone()));
        }
        let start = &page_start.part;
        layout = if regions.stall.is_some_and(|stall| stall(pages.len() - 1)) {
            start.clone()
        } else {
            lookahead::after(start, &out)
        };
        // A page that leaves where it started as it was would be followed by
        // the same page without end: a mistake of the page builder (#836).
        // Progress is the flow's state, the notes carried and the floats
        // waiting; a float waiting one more page counts only until its
        // `max-defer` forces a page of floats. Pages in flows of other
        // widths, where a master changes, are each compared in their own
        // flow.
        let floats_moved = layout.floats.len() != start.floats.len()
            || layout
                .floats
                .iter()
                .zip(&start.floats)
                .any(|(a, b)| a.float != b.float);
        let deferring = layout.floats != start.floats
            && layout.floats.iter().any(|w| w.waited <= w.float.max_defer);
        // How tall a container was so far says nothing of where it stands.
        let moved = State {
            sets: start.state.sets.clone(),
            ..layout.state.clone()
        } != start.state;
        let progressed = moved || layout.queue != start.queue || floats_moved || deferring;
        if !progressed {
            // Layout leaves out what it is stuck on, and reports it there.
            // In the flow, that is the leaf it stands at: a page must place
            // its first leaf, and the notes it carries are placed with it,
            // so the leaf is what failed. At the end of the flow, it is the
            // first note carried, else the first float waiting, one a page,
            // so that the others are placed once it is gone. Each such page
            // removes something, so layout ends.
            let flow = &flows[current].1;
            let LayoutPart {
                state,
                queue,
                floats,
            } = &mut layout;
            let span = if let Some(item) = flow.items.get(state.item) {
                *state = State {
                    item: state.item + 1,
                    ..State::START
                };
                // At the grid of a band, or else the innermost block around
                // the leaf, that has a place in a source: a render
                // template's grid has none.
                let band = match &item.leaf {
                    super::flow::Leaf::Band(band) => Some(band.span),
                    _ => None,
                };
                band.into_iter()
                    .chain(item.stack.iter().rev().map(|(block, _)| block.span))
                    .find(|span| !span.is_detached())
            } else if !queue.is_empty() {
                Some(queue.remove(0).note.span)
            } else if !floats.is_empty() {
                Some(floats.remove(0).float.span)
            } else {
                // Not reached: a page is laid out only while the flow, the
                // notes or the floats hold something, and a page that made
                // no progress left them as it found them.
                None
            };
            stuck.push(span.unwrap_or_else(Span::detached));
        }
    }
    // Margin notes moved on past the last page with a margin column are
    // not placed (SPEC §7.6).
    let margin_lost: Vec<Span> = if complete {
        margin_queue.iter().map(|note| note.span).collect()
    } else {
        Vec::new()
    };
    // `page-count-multiple` pads the document with pages of the `blank`
    // master.
    while complete && !pages.len().is_multiple_of(multiple) {
        let blank = furniture(pages.len(), Some(&blank_name));
        let page_master = master_of(&blank);
        let body = Fragment::new(page_master.body.size);
        let style = master_style(&blank);
        let number = numbers.next(numbering_of(&style.page), true);
        let hash = page_hash(content_hash(&body), &page_master);
        let mut page = dress(&body, root, &page_master);
        let (hash, reserved) = backed(&mut page, hash, &page_master, style);
        let (fragment, hash, furniture) = furnished(
            page,
            hash,
            &view_of(pages.len() + 1, &carried, &[])
                .with_label(number.label())
                .with_last(true)
                .with_lang(lang.clone()),
            &page_master,
            style,
            true,
            &mut unfurnished,
            pages.len(),
        );
        hashes.push(keyed(hash));
        pages.push(Page {
            fragment,
            lines: EcoVec::new(),
            contained: EcoVec::new(),
            master: page_master,
            baselines: EcoVec::new(),
            rebroken: EcoVec::new(),
            beside: EcoVec::new(),
            regions: reserved,
            master_name: blank.master.clone(),
            number,
            furniture,
            backdrop: style.backdrop.clone(),
            whole: None,
        });
    }
    // The furniture that waited for the count, mixed into its page's hash.
    if let Some(furnisher) = furnisher.as_ref() {
        for (at, view, master, style, blank) in unfurnished {
            let count = pages.get(at).map(|page| numbers.last(&page.number));
            let Some((group, parts)) =
                furnisher.furniture(&view, count.as_deref(), &master, &style, blank)
            else {
                continue;
            };
            let (Some(page), Some(hash)) =
                (pages.make_mut().get_mut(at), hashes.make_mut().get_mut(at))
            else {
                continue;
            };
            let mut mixed = Fx::default();
            mixed.write_u64(*hash);
            mixed.write_u64(content_hash(&group));
            *hash = mixed.finish();
            page.fragment.push_fragment(Point::default(), group);
            page.furniture = parts;
        }
    }
    // The backdrops of blocks broken across pages, cut at their breaks.
    slice_backdrops(&mut pages, &mut hashes, &sliced);
    // A run cut short by `last` is not followed: the full run of the same
    // build comes after it.
    if last.is_none() {
        cache.record(run);
    }
    let mut rooms = EcoVec::new();
    flows[0].1.all_rooms(&mut rooms);
    let pages = Pages {
        master,
        pages,
        hashes,
        page_refs: PageNumbers::default(),
        spaces: flows[0].1.spaces.clone(),
        rooms,
        aligned,
        labels: EcoVec::new(),
        transitions: EcoVec::new(),
    };
    if let Some(out) = regions.stuck {
        out.borrow_mut().extend(stuck.iter().copied());
    }
    let placements = Placements {
        placed: placed
            .into_iter()
            .enumerate()
            .map(|(i, (paragraphs, blocks))| (flows[i].0.width, paragraphs, blocks))
            .collect(),
        brokens,
        margin_overflow,
        margin_lost,
        stuck,
        note_lines,
        note_displays,
        margin_overfull,
        margin_errors,
        margin_displaced,
        margin_no_part,
        unextended,
    };
    (pages, complete, placements)
}

/// Draws the backdrops of the blocks broken across pages that cut them at
/// their breaks (`backdrop-break: slice`, SPEC §5.3): each block's backdrop
/// is fitted to the box its slices make when set one above another, in
/// page order, each slice as wide as itself, and each slice draws the part
/// between its breaks, cut at the break lines only; the first slice draws
/// what lies above the box, and the last what lies below it. Each page's
/// hash takes in what it draws. A block whose last slice a run cut short
/// by `last` does not reach is fitted to the slices the run made, so the
/// preview may draw such a page again once the full run lays out the rest.
fn slice_backdrops(
    pages: &mut EcoVec<Page>,
    hashes: &mut EcoVec<u64>,
    sliced: &[(usize, EcoVec<assemble::Slice>)],
) {
    if sliced.is_empty() {
        return;
    }
    // Each block's slices, in page order: their heights, and the corners
    // of the box they make, those of its first and last slice. The parts of
    // an element share its location, one after another at the same depth,
    // and a block's first slice starts it.
    let mut blocks: Vec<(Vec<Abs>, [Abs; 4])> = Vec::new();
    let mut open: HashMap<(Location, usize), usize> = HashMap::new();
    // The block of each slice, and which of its slices it is.
    let mut places = Vec::new();
    for slice in sliced.iter().flat_map(|(_, slices)| slices) {
        let key = (slice.location, slice.depth);
        let block = match open.get(&key) {
            Some(&block) if !slice.starts => block,
            _ => {
                blocks.push(Default::default());
                open.insert(key, blocks.len() - 1);
                blocks.len() - 1
            }
        };
        let (heights, corners) = &mut blocks[block];
        places.push((block, heights.len()));
        heights.push(slice.size.height);
        for (corner, radius) in corners.iter_mut().zip(slice.radii) {
            *corner = (*corner).max(radius);
        }
    }
    let mut places = places.into_iter();
    for (page, slices) in sliced {
        // Its slices' places, taken whether or not the page is there.
        let places: Vec<_> = places.by_ref().take(slices.len()).collect();
        let (Some(page_out), Some(hash)) = (
            pages.make_mut().get_mut(*page),
            hashes.make_mut().get_mut(*page),
        ) else {
            continue;
        };
        let mut mixed = Fx::default();
        mixed.write_u64(*hash);
        for (slice, (block, k)) in slices.iter().zip(places) {
            let (heights, corners) = &blocks[block];
            let offset = heights[..k].iter().fold(Abs::zero(), |a, b| a + *b);
            let total = heights.iter().fold(Abs::zero(), |a, b| a + *b);
            let (grid, backdrop) = slice.backdrop.layers();
            // The later place first, which the other's items then move.
            let corners = corners.map(Abs::to_pt);
            for (layer, index, radii) in [
                (backdrop, slice.index, [0.0; 4]),
                (grid, slice.below, corners),
            ] {
                let Some(layer) = layer else {
                    continue;
                };
                let items = super::math::grid_slice(
                    &layer,
                    Size::new(slice.size.width, total),
                    offset,
                    slice.size.height,
                    (slice.starts, slice.ends),
                    radii,
                );
                if items.is_empty() {
                    continue;
                }
                let mut drawn = Fragment::new(slice.size);
                for (at, item) in &items {
                    drawn.push(*at, item.clone());
                }
                let found = insert_into(&mut page_out.fragment, slice, slice.depth, index, items);
                debug_assert!(found, "the slice of {:?} is on its page", slice.location);
                if found {
                    mixed.write_u64(content_hash(&drawn));
                }
            }
        }
        *hash = mixed.finish();
    }
}

/// Inserts `items` into the fragment of `fragment`'s tree that is the box
/// of `slice`'s block, as tall and wide as the slice and inside `depth`
/// more boxes of the same instance, at the item `index`; whether it found
/// it. Of an element's parts alike in all of that, the one that goes on
/// from the page before is the first on the page, and the one that goes on
/// to the next page the last.
fn insert_into(
    fragment: &mut Fragment,
    slice: &assemble::Slice,
    depth: usize,
    index: usize,
    items: Vec<(Point, FragmentItem)>,
) -> bool {
    let depth = match fragment.location() == slice.location {
        true if depth == 0 && fragment.size == slice.size => {
            assemble::insert(fragment, index, items);
            return true;
        }
        // Past the page's and its body's, which are the root's too.
        true => depth.saturating_sub(1),
        false => depth,
    };
    let holds = |(_, item): &(Point, FragmentItem)| match item {
        FragmentItem::Group(group) => contains(group, slice, depth),
        _ => false,
    };
    let at = match slice.starts {
        true => fragment.items.iter().rposition(holds),
        false => fragment.items.iter().position(holds),
    };
    match at.map(|at| &mut fragment.items.make_mut()[at].1) {
        Some(FragmentItem::Group(group)) => insert_into(group, slice, depth, index, items),
        _ => false,
    }
}

/// Whether `fragment`'s tree holds the box of `slice`'s block, inside
/// `depth` more boxes of the same instance.
fn contains(fragment: &Fragment, slice: &assemble::Slice, depth: usize) -> bool {
    let depth = match fragment.location() == slice.location {
        true if depth == 0 && fragment.size == slice.size => return true,
        true => depth.saturating_sub(1),
        false => depth,
    };
    fragment.items.iter().any(|(_, item)| match item {
        FragmentItem::Group(group) => contains(group, slice, depth),
        _ => false,
    })
}

/// Draws the marker of a margin note moved on (SPEC §7.6), pointing to
/// page `number`, on the page of its anchor, and mixes it into that page's
/// hash.
fn mark(
    pages: &mut EcoVec<Page>,
    hashes: &mut EcoVec<u64>,
    furnisher: &Furnisher<'_, '_>,
    marker: &margin::Pending<'_>,
    number: &str,
    lang: &str,
) {
    let Some((at, drawn)) = margin::marker(furnisher, marker, number, lang) else {
        return;
    };
    let (Some(page), Some(hash)) = (
        pages.make_mut().get_mut(marker.page),
        hashes.make_mut().get_mut(marker.page),
    ) else {
        return;
    };
    let mut mixed = Fx::default();
    mixed.write_u64(*hash);
    mixed.write_u64(content_hash(&drawn));
    *hash = mixed.finish();
    page.fragment.push_fragment(at, drawn);
}

/// What the pages laid out in the flow of each body width placed first:
/// the paragraphs, by index into the build's text, and the element
/// instances of blocks, with the width (#690).
pub(super) struct Placements {
    /// What each flow placed first, with its width.
    pub placed: Vec<(Abs, HashSet<usize>, HashSet<Location>)>,
    /// The lines broken at each width other than the default master's.
    pub brokens: Vec<(Abs, super::Broken)>,
    /// The margin notes that overflow their column (SPEC §7.6).
    pub margin_overflow: Vec<Span>,
    /// The margin notes moved on from a page that no later page with a
    /// margin column sets.
    pub margin_lost: Vec<Span>,
    /// Where a page made no progress: what layout left out to go on
    /// (#836).
    pub stuck: Vec<Span>,
    /// The paragraphs of the margin notes set in a margin column, by index
    /// into the build's text, broken at the column's width (SPEC §7.6), and
    /// those of the tables in footnotes, at the width of their page or region
    /// (§7.8); more than once for a header row set again at another width.
    pub note_lines: HashMap<usize, Vec<NoteLines>>,
    /// The displays there that are wider than their space, by how much.
    pub note_displays: Vec<(Location, Abs)>,
    /// The tables in those notes whose columns are wider than the column
    /// gives them room for, and by how much.
    pub margin_overfull: Vec<Overfull>,
    /// The margin notes that no margin column sets, and why: errors (SPEC
    /// §7.6, D-81-1).
    pub margin_errors: Vec<(Span, Unplaced)>,
    /// The margin notes set past a keepout, or below the block that
    /// reaches into the column beside their anchors (SPEC §7.6).
    pub margin_displaced: Vec<Span>,
    /// The margin notes without the part that their `align-point` names,
    /// each with its source and the part (SPEC §7.1).
    pub margin_no_part: Vec<(Span, Name)>,
    /// The blocks that ask for a margin column a page they are on does
    /// not have on their side (SPEC §7.1).
    pub unextended: Vec<Span>,
}

/// Why no margin column sets a margin note (SPEC §7.6, D-81-1).
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(super) enum Unplaced {
    /// Its page has no margin column.
    NoColumn,
    /// Its page's margin column is narrower than its `note-min-width`.
    Narrow,
    /// It is anchored inside another note, a table cell or a layout
    /// container.
    Nested,
    /// It is a margin figure taller than its page's whole margin column,
    /// which is this tall (D-852-1).
    TooTall(Abs),
}

/// The layout container at `path` in `flow`: its leaf and, for one nested
/// in others, the leaves of their child flows that lead to it.
fn container_at<'f>(flow: &'f Flow, path: &[usize]) -> Option<&'f super::container::ContainerLeaf> {
    let (&last, outer) = path.split_last()?;
    let flow = match outer {
        [] => flow,
        _ => &container_at(flow, outer)?.flow,
    };
    match &flow.items.get(last)?.leaf {
        super::flow::Leaf::Container(leaf) => Some(leaf),
        _ => None,
    }
}

/// What furniture functions see of page `number`: the marks `carried`
/// into it, then those `set` on it (SPEC §7.8).
fn view_of(number: usize, carried: &[Mark], set: &[Mark]) -> PageView {
    let marks = carried
        .iter()
        .map(|m| {
            let mut m = m.clone();
            m.here = false;
            m
        })
        .chain(set.iter().cloned())
        .collect();
    PageView::new(number, number.is_multiple_of(2), marks)
}

/// Adds what leaves `items` of `flow` hold to `into`, but what `seen`
/// already holds: their paragraphs, those of their cells, and the blocks
/// they are in. `inner` holds, for each layout container the page sets
/// (its leaf counted from the first of `items`), the leaves of its child
/// flow the page sets.
fn place(
    flow: &Flow,
    items: std::ops::Range<usize>,
    inner: &[(EcoVec<usize>, EcoVec<usize>)],
    seen: &mut (HashSet<usize>, HashSet<Location>),
    into: &mut (HashSet<usize>, HashSet<Location>),
) {
    fn cells(sources: &[super::flow::CellSource], out: &mut Vec<usize>) {
        for source in sources {
            for origin in &source.origins {
                if let Origin::Paragraph(p) = origin {
                    out.push(*p);
                }
            }
            for (_, nested) in &source.cells {
                cells(nested, out);
            }
        }
    }
    /// The block instances of a leaf: a display's, and those of the
    /// blocks in the cells of a band, grids and displays nested in them
    /// among them.
    fn blocks(
        leaf: &super::flow::Leaf,
        seen: &mut (HashSet<usize>, HashSet<Location>),
        into: &mut (HashSet<usize>, HashSet<Location>),
    ) {
        match leaf {
            super::flow::Leaf::Box(object) => {
                if seen.1.insert(object.location) {
                    into.1.insert(object.location);
                }
            }
            super::flow::Leaf::Band(band) => {
                for cell in &band.cells {
                    for item in &cell.flow.items {
                        for (_, location) in &item.stack {
                            if seen.1.insert(*location) {
                                into.1.insert(*location);
                            }
                        }
                        blocks(&item.leaf, seen, into);
                    }
                }
            }
            super::flow::Leaf::Container(leaf) => {
                for item in &leaf.flow.items {
                    for (_, location) in &item.stack {
                        if seen.1.insert(*location) {
                            into.1.insert(*location);
                        }
                    }
                    blocks(&item.leaf, seen, into);
                }
            }
            _ => {}
        }
    }
    /// The leaves of the child flow of the container at `path` that the
    /// page sets.
    fn set_of<'i>(
        inner: &'i [(EcoVec<usize>, EcoVec<usize>)],
        path: &[usize],
    ) -> Option<&'i [usize]> {
        inner
            .iter()
            .find(|(p, _)| p.as_slice() == path)
            .map(|(_, set)| set.as_slice())
    }
    /// The paragraphs of the child flow of container `leaf`, at `path`,
    /// from `source`, that the page sets: of a container nested in it,
    /// only those of the parts it sets, as for the outermost (#1185).
    fn contained(
        leaf: &super::container::ContainerLeaf,
        source: &super::flow::CellSource,
        path: &[usize],
        inner: &[(EcoVec<usize>, EcoVec<usize>)],
        out: &mut Vec<usize>,
    ) {
        for &c in set_of(inner, path).unwrap_or(&[]) {
            if let Some(Origin::Paragraph(p)) = source.origins.get(c) {
                out.push(*p);
            }
            let at = source.cells.partition_point(|(i, _)| *i < c);
            let Some((_, nested)) = source.cells.get(at).filter(|(i, _)| *i == c) else {
                continue;
            };
            let mut deeper = path.to_vec();
            deeper.push(c);
            match (leaf.flow.items.get(c).map(|i| &i.leaf), nested.as_slice()) {
                (Some(super::flow::Leaf::Container(child)), [source])
                    if set_of(inner, &deeper).is_some() =>
                {
                    contained(child, source, &deeper, inner, out);
                }
                _ => cells(nested, out),
            }
        }
    }
    /// The block instances of the child flow of container `leaf`, at
    /// `path`, that the page sets, as [`contained`] gives its paragraphs.
    fn contained_blocks(
        leaf: &super::container::ContainerLeaf,
        path: &[usize],
        inner: &[(EcoVec<usize>, EcoVec<usize>)],
        seen: &mut (HashSet<usize>, HashSet<Location>),
        into: &mut (HashSet<usize>, HashSet<Location>),
    ) {
        for &c in set_of(inner, path).unwrap_or(&[]) {
            let Some(child) = leaf.flow.items.get(c) else {
                continue;
            };
            for (_, location) in &child.stack {
                if seen.1.insert(*location) {
                    into.1.insert(*location);
                }
            }
            let mut deeper = path.to_vec();
            deeper.push(c);
            match &child.leaf {
                super::flow::Leaf::Container(nested) if set_of(inner, &deeper).is_some() => {
                    contained_blocks(nested, &deeper, inner, seen, into);
                }
                other => blocks(other, seen, into),
            }
        }
    }
    let mut paragraphs = Vec::new();
    let first = items.start;
    for k in items {
        if let Origin::Paragraph(p) = flow.origins[k] {
            paragraphs.push(p);
        }
        let at = flow.cells.partition_point(|(i, _)| *i < k);
        if let Some((i, sources)) = flow.cells.get(at)
            && *i == k
        {
            match (&flow.items[k].leaf, sources.as_slice()) {
                // A layout container's child flow, of which the page sets
                // the leaves `inner` names.
                (super::flow::Leaf::Container(leaf), [source]) => {
                    contained(leaf, source, &[k - first], inner, &mut paragraphs);
                }
                _ => cells(sources, &mut paragraphs),
            }
        }
        let item = &flow.items[k];
        for (_, location) in &item.stack {
            if seen.1.insert(*location) {
                into.1.insert(*location);
            }
        }
        match &item.leaf {
            super::flow::Leaf::Container(leaf) if set_of(inner, &[k - first]).is_some() => {
                contained_blocks(leaf, &[k - first], inner, seen, into);
            }
            _ => blocks(&item.leaf, seen, into),
        }
    }
    for p in paragraphs {
        if seen.0.insert(p) {
            into.0.insert(p);
        }
    }
}

/// The paragraph that leaf `path` of the band at leaf `item` comes from,
/// through the bands nested in its cells ([`CellLine::path`](run::CellLine::path)).
fn cell_origin(cells: &CellOrigins, item: usize, path: &[(usize, usize)]) -> Option<usize> {
    let ((c, j), rest) = path.split_first()?;
    let at = cells.partition_point(|(i, _)| *i < item);
    let (i, sources) = cells.get(at)?;
    if *i != item {
        return None;
    }
    let source = sources.get(*c)?;
    if rest.is_empty() {
        return match source.origins.get(*j)? {
            Origin::Paragraph(p) => Some(*p),
            Origin::Empty => None,
        };
    }
    cell_origin(&source.cells, *j, rest)
}

/// What a page, a region of a layout container or a note reports of what it
/// sets, at the width it sets it at.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub(in crate::layout) struct Reports {
    /// The tables whose columns are wider than they are.
    overfull: EcoVec<Overfull>,
    /// The paragraphs of margin notes and of the tables and layout containers
    /// in footnotes, each with its note's element instance (SPEC §7.6,
    /// §7.8); `None` in a part of a note, which does not know it.
    lines: EcoVec<(Option<Location>, NoteLines)>,
    /// The displays there that are wider than their space, by how much.
    displays: EcoVec<(Location, Abs)>,
}

impl Reports {
    /// They are those of `note`, but for the parts of notes in it.
    fn name(&mut self, note: Location) {
        if self.lines.iter().any(|(of, _)| of.is_none()) {
            for (of, _) in self.lines.make_mut() {
                of.get_or_insert(note);
            }
        }
    }

    /// Adds what a part of it reports.
    fn add(&mut self, part: &Self) {
        self.overfull.extend(part.overfull.iter().copied());
        self.lines.extend(part.lines.iter().cloned());
        self.displays.extend(part.displays.iter().copied());
    }

    /// Adds what a part reports that a header row set again holds, which the
    /// page or region before may have reported at another width.
    fn add_again(&mut self, part: &Self) {
        let mut part = part.clone();
        for table in part.overfull.make_mut() {
            table.continues = true;
        }
        for (_, lines) in part.lines.make_mut() {
            lines.repeat = true;
        }
        self.add(&part);
    }
}

/// A table whose columns are wider than it is.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
pub(in crate::layout) struct Overfull {
    /// The grid's element.
    span: Span,
    /// By how much.
    by: Abs,
    /// Whether it started on a page or in a region before.
    continues: bool,
}

/// Gives `out` the grids of which `band` is the first band, or that its
/// cells hold, whose columns are wider than their width, and by how much.
fn overfull_grids(band: &super::flow::Band, out: &mut Reports) {
    if band.starts && band.overflow > Abs::zero() {
        out.overfull.push(Overfull {
            span: band.span,
            by: band.overflow,
            continues: false,
        });
    }
    for item in band.cells.iter().flat_map(|c| &c.flow.items) {
        if let super::flow::Leaf::Band(inner) = &item.leaf {
            overfull_grids(inner, out);
        }
    }
}

/// Adds the paragraphs in the cells of `band`, and of the grids nested in
/// them, whose leaves come from `sources`, with their lines there.
fn cell_paragraphs<'b>(
    band: &'b super::flow::Band,
    sources: impl Iterator<Item = &'b super::flow::CellSource>,
    out: &mut Vec<(usize, &'b ParagraphLayout)>,
) {
    for (cell, source) in band.cells.iter().zip(sources) {
        for (i, (item, origin)) in cell.flow.items.iter().zip(&source.origins).enumerate() {
            match (&item.leaf, origin) {
                (super::flow::Leaf::Paragraph(info), Origin::Paragraph(p)) => {
                    out.push((*p, &info.layout));
                }
                (super::flow::Leaf::Band(inner), _) => {
                    let at = source.cells.partition_point(|(k, _)| *k < i);
                    if let Some((_, nested)) = source.cells.get(at).filter(|(k, _)| *k == i) {
                        cell_paragraphs(inner, nested.iter(), out);
                    }
                }
                _ => {}
            }
        }
    }
}

/// A hash of what a page shows: its fragments' sizes, positions,
/// baselines and break data, its glyph runs and its shapes, without the
/// sources that fragments, glyphs and shapes name.
fn content_hash(fragment: &Fragment) -> u64 {
    fn walk(fragment: &Fragment, h: &mut Fx) {
        fragment.size.hash(h);
        fragment.first_baseline.hash(h);
        fragment.last_baseline.hash(h);
        fragment.keep_with_next.hash(h);
        fragment.break_penalty_after.hash(h);
        fragment.artifact.hash(h);
        fragment.items.len().hash(h);
        for (pos, item) in &fragment.items {
            pos.hash(h);
            match item {
                FragmentItem::Group(group) => {
                    0u8.hash(h);
                    walk(group, h);
                }
                FragmentItem::Text(run) => {
                    1u8.hash(h);
                    run.font.hash(h);
                    run.size.hash(h);
                    run.fill.hash(h);
                    run.text.hash(h);
                    run.glyphs.len().hash(h);
                    for glyph in &run.glyphs {
                        glyph.id.hash(h);
                        glyph.x_advance.hash(h);
                        glyph.x_offset.hash(h);
                        glyph.y_offset.hash(h);
                        glyph.range.hash(h);
                    }
                }
                FragmentItem::Shape { shape, .. } => {
                    2u8.hash(h);
                    shape.hash(h);
                }
                FragmentItem::Object(object) => {
                    3u8.hash(h);
                    object.size.hash(h);
                    object.baseline.hash(h);
                }
                FragmentItem::Image(image) => {
                    4u8.hash(h);
                    image.size.hash(h);
                    image.image.hash(h);
                    // Its crop and corners (#1633).
                    image.view.hash(h);
                    image.view_size.hash(h);
                    image.radii.hash(h);
                }
                // A kind of item added to the interface later must be hashed
                // here, without its sources, before any stage makes it.
                _ => unreachable!("the page hash does not know this kind of item"),
            }
        }
    }
    let mut hasher = Fx::default();
    walk(fragment, &mut hasher);
    hasher.finish()
}

/// A page of a master with `body` in its body region, the page and its
/// body as boxes of the document's root, `root`. The cache keeps bodies
/// whatever document and master they were made for, so pages are dressed
/// afterwards: a page whose master only places its body elsewhere, as a
/// mirrored master does, is dressed again, not broken again (SPEC §2.3).
fn dress(body: &Fragment, root: Location, master: &PageMaster) -> Fragment {
    let mut body = body.clone();
    body.source = root.source;
    body.instance = root.instance;
    let mut page = Fragment::new(master.size).with_location(root);
    fill(&mut page, master);
    page.push_fragment(master.body.origin, body);
    page
}

/// Fills a page of a master with its background, if it has one (SPEC
/// §11.3): a rectangle the size of the page, behind all it shows.
fn fill(page: &mut Fragment, master: &PageMaster) {
    if let Some(color) = master.background {
        page.push(
            Point::zero(),
            FragmentItem::shape(
                folio_component::Shape::filled(
                    folio_component::Path::rect(master.size.width, master.size.height),
                    color,
                ),
                folio_component::SourceRef::DETACHED,
            ),
        );
    }
}

/// The content hash of a page from that of its body: where its master
/// places the body, the page's size and its background.
fn page_hash(body: u64, master: &PageMaster) -> u64 {
    let mut hasher = Fx::default();
    hasher.write_u64(body);
    master.size.hash(&mut hasher);
    master.body.origin.hash(&mut hasher);
    if let Some(color) = master.background {
        color.hash(&mut hasher);
    }
    hasher.finish()
}

/// Reports a page size outside PDF's limits (SPEC §11.1), at the
/// `page-size` declaration that set it: the last valid one of the rules
/// that match the page, as the style stage matches them; or at the
/// document when the size is the default.
fn report_page_size(
    db: &dyn Db,
    build: Build<'_>,
    page: NodeView,
    master: PageMaster,
    requested: Size,
    root: Span,
    reported: &mut HashSet<Span>,
) {
    let cascade = crate::style::cascade(db, build.base(db));
    let page_size = super::builtin(&cascade.properties, "page-size");
    let span = cascade
        .rules
        .iter()
        .filter(|rule| rule.selector.matches(&[&page]))
        .flat_map(|rule| &rule.declarations)
        .rfind(|decl| {
            decl.prop == page_size
                && matches!(&decl.value, DeclValue::Value(value)
                    if crate::style::compute(value, Abs::pt(10.0)).is_ok())
        })
        .map_or(root, |decl| decl.span);
    if !reported.insert(span) {
        return;
    }
    let side = |a: Abs| {
        if a.to_pt().abs() < 1e6 {
            eco_format!("{:.1}pt", a.to_pt())
        } else {
            eco_format!("{:e}pt", a.to_pt())
        }
    };
    diag::report(
        db,
        Diagnostic::warning(
            span,
            eco_format!(
                "this page size, {} by {}, is outside what PDF allows; the pages are {} by {}",
                side(requested.width),
                side(requested.height),
                side(master.size.width),
                side(master.size.height),
            ),
        )
        .with_hint("a side of a PDF page is 3pt to 14,400pt (200in)"),
    );
}

/// Reports what a page relaxed or could not fit.
/// Reports each page-furniture function that two components in use
/// declare (SPEC §3.2): `content` calls it unqualified, so the first
/// registered gives it, and the clash is a warning, once per build.
/// A component's furniture function for a page: a package's is a function
/// of the package (#1562), a native component's its own call.
fn call_furniture(
    db: &dyn Db,
    project: crate::db::Project,
    component: &folio_component::Registered,
    function: &str,
    page: &PageView,
) -> Option<crate::package::FurnitureRuns> {
    if crate::package::is_package(db, project, component) {
        return crate::package::furniture(
            db,
            project,
            &component.manifest.namespace(),
            function,
            page,
        );
    }
    component
        .furniture(function, page)
        .map(|text| vec![(text, None)])
}

fn report_furniture_clashes(db: &dyn Db, host: Option<&ComponentHost>, span: Span) {
    let mut seen: Vec<(&Name, &folio_component::ComponentName)> = Vec::new();
    for component in host.into_iter().flat_map(ComponentHost::components) {
        for decl in &component.declarations.furniture {
            match seen.iter().find(|(name, _)| **name == decl.name) {
                Some((_, first)) => diag::report(
                    db,
                    Diagnostic::warning(
                        span,
                        eco_format!(
                            "the page-furniture function `{}` is declared by the components \
                             `{first}` and `{}`; `{}()` in `content` calls `{first}`'s, \
                             registered first",
                            decl.name,
                            component.name(),
                            decl.name,
                        ),
                    )
                    .with_hint(eco_format!(
                        "call one by its component to choose: `{}.{}()` or `{}.{}()`",
                        first_namespace(host, first),
                        decl.name,
                        component.manifest.namespace(),
                        decl.name
                    )),
                ),
                None => seen.push((&decl.name, component.name())),
            }
        }
    }
}

/// The namespace of the component in use named `name`.
fn first_namespace(host: Option<&ComponentHost>, name: &folio_component::ComponentName) -> Name {
    host.into_iter()
        .flat_map(ComponentHost::components)
        .find(|c| c.name() == name)
        .map_or_else(|| name.namespace(), |c| c.manifest.namespace())
}

/// Reports the blocks with `keep-on-spread` set across spreads (SPEC §7.1,
/// D-1340-1).
fn report_spreads(db: &dyn Db, crossings: &[spread::Crossing]) {
    for crossing in crossings {
        diag::report(
            db,
            Diagnostic::warning(
                crossing.span,
                eco_format!(
                    "this block runs from page {} to page {}, which are not on one spread, \
                     despite `keep-on-spread`",
                    crossing.first + 1,
                    crossing.last + 1
                ),
            )
            .with_code(codes::CROSSES_SPREAD)
            .with_hint(if crossing.starts_left {
                "it does not fit on two facing pages: shorten it"
            } else {
                "start it on a left-hand page with `break-before: even-page`, or shorten it"
            }),
        );
    }
}

/// Reports the overfull `tables`, one that goes on once for all the pages
/// and regions that continue it at a width: `known` holds those reported.
fn report_tables(db: &dyn Db, tables: &[Overfull], known: &mut HashSet<(Span, Abs)>) {
    for table in tables {
        let first = known.insert((table.span, table.by));
        if first || !table.continues {
            diag::report(db, super::overfull_grid(table.span, table.by));
        }
    }
}

fn report(db: &dyn Db, out: &PageOut, overfull: &mut HashSet<(Span, Abs)>) {
    for constraint in &out.relaxed {
        let (span, code, message, hint) = match *constraint {
            Constraint::Widow(span) => (
                span,
                codes::WIDOW,
                "a page break leaves fewer lines of this paragraph at the top of a page \
                 than `widows` asks for",
                "no better break was found; reword the text or allow fewer lines with `widows`",
            ),
            Constraint::Orphan(span) => (
                span,
                codes::ORPHAN,
                "a page break leaves fewer lines of this paragraph at the foot of a page \
                 than `orphans` asks for",
                "no better break was found; reword the text or allow fewer lines with `orphans`",
            ),
            Constraint::KeepWithNext(span) => (
                span,
                codes::BROKEN_KEEP_WITH_NEXT,
                "a page break separates this block from the next despite `keep-with-next`",
                "the blocks kept together do not fit on one page",
            ),
            Constraint::KeepTogether(span) => (
                span,
                codes::BROKEN_KEEP_TOGETHER,
                "a page break falls inside this block despite `keep-together`",
                "the block does not fit on one page",
            ),
            Constraint::Unbreakable(span) => (
                span,
                codes::BROKEN_UNBREAKABLE,
                "a page break falls inside this block despite `breakable: false`",
                "the block does not fit on one page",
            ),
            Constraint::UnbreakableRules(span) => (
                span,
                codes::BROKEN_UNBREAKABLE,
                "a page break falls between the ruled lines of this block, which do not fit \
                 on one page",
                "set fewer `rule-lines`, or let them break with `rule-breakable: true`",
            ),
            Constraint::RulesWidow(span) => (
                span,
                codes::WIDOW,
                "a page break leaves fewer than two of this block's ruled lines at the top of \
                 a page",
                "no better break was found; set more or fewer `rule-lines`",
            ),
            Constraint::RulesOrphan(span) => (
                span,
                codes::ORPHAN,
                "a page break leaves fewer than two of this block's ruled lines at the foot of \
                 a page",
                "no better break was found; set more or fewer `rule-lines`",
            ),
            Constraint::UnbreakableRow(span) => (
                span,
                codes::BROKEN_UNBREAKABLE,
                "a page break falls inside a row of this grid, which does not fit on one page",
                "let its rows break with `row-breakable: true`, or shorten the row",
            ),
            Constraint::FirstLines(span) => (
                span,
                codes::BROKEN_KEEP_WITH_NEXT,
                "a page break falls inside a row of this grid and moves the first line of a cell \
                 to the next page, though the cell beside it starts on this one",
                "no better break was found; shorten the row, or make the cell's first line less \
                 tall",
            ),
            Constraint::HeaderRows(span) => (
                span,
                codes::BROKEN_KEEP_WITH_NEXT,
                "a page break falls inside this grid's header rows or directly after them",
                "the header rows and the row after them do not fit on one page",
            ),
            Constraint::ClosingLine(span) => (
                span,
                codes::BROKEN_KEEP_WITH_NEXT,
                "a page break separates the line that closes this element from the line above it",
                "no better break was found; let the rows and blocks above it break, or shorten \
                 them",
            ),
        };
        diag::report(
            db,
            Diagnostic::warning(span, message)
                .with_code(code)
                .with_hint(hint),
        );
    }
    if let Some((span, by)) = out.overflow {
        diag::report(
            db,
            Diagnostic::warning(
                span,
                eco_format!(
                    "this does not fit on a page: it is {:.1}pt taller than the space left \
                     for it",
                    by.to_pt()
                ),
            )
            .with_code(codes::PAGE_OVERFLOW)
            .with_hint("make it smaller, or the page's margins"),
        );
    }
    report_tables(db, &out.reported.overfull, overfull);
    for (span, message) in &out.reports {
        diag::report(
            db,
            Diagnostic::warning(*span, message.clone()).with_code(codes::PAGE_OVERFLOW),
        );
    }
    for &span in &out.wrap_moved {
        diag::report(
            db,
            Diagnostic::warning(
                span,
                "this figure does not fit beside the text of its page, so it stands at the top \
                 of the next page and no text wraps around it",
            )
            .with_code(codes::WRAP_MOVED)
            .with_hint("make it smaller, or anchor it earlier in its section"),
        );
    }
    if let Some((span, by)) = out.note_overflow {
        diag::report(
            db,
            Diagnostic::warning(
                span,
                eco_format!(
                    "this footnote does not fit on the page of its anchor: it is {:.1}pt taller \
                     than the space left for it",
                    by.to_pt()
                ),
            )
            .with_code(codes::PAGE_OVERFLOW)
            .with_hint("shorten the footnote, or move its anchor"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::flow::{Boundary, Part, Walk};
    use super::super::master::{AlignContent, BlockBox};
    use super::*;

    fn boundary(parts: Vec<Part>) -> Boundary {
        Boundary {
            parts: parts.into_iter().collect(),
            ..Boundary::default()
        }
    }

    #[test]
    fn spaces_collapse_and_drop_at_breaks() {
        let pt = Abs::pt;
        let block = Arc::new(BlockBox {
            span: Span::detached(),
            x: Abs::zero(),
            width: pt(100.0),
            space_before: Abs::zero(),
            space_after: Abs::zero(),
            padding: Default::default(),
            border: Default::default(),
            background: None,
            radius: Default::default(),
            keep_with_next: false,
            keep_together: false,
            keep_on_spread: false,
            break_cost: folio_component::Scalar::new(0.0),
            breakable: true,
            break_before: crate::layout::BreakBefore::Auto,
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
        });
        // A paragraph ends (space after 6pt), a section with padding 2pt
        // starts (space before 10pt), then its heading (space before 4pt).
        let b = boundary(vec![
            Part::Lead(pt(1.0)),
            Part::Solid(Abs::zero()),
            Part::Close,
            Part::Space(pt(6.0)),
            Part::Space(pt(10.0)),
            Part::Open(block.clone(), Location::DETACHED),
            Part::Solid(pt(2.0)),
            Part::Space(pt(4.0)),
            Part::Open(block, Location::DETACHED),
            Part::Solid(Abs::zero()),
            Part::Lead(pt(1.0)),
        ]);
        let mut events = Vec::new();
        let gap = b.walk(Walk::Through, |p, y| {
            events.push((matches!(p, Part::Open(..)), y.to_pt()))
        });
        // 1 + max(6, 10) + 2 + 4 + 1.
        assert_eq!(gap, pt(18.0));
        assert_eq!(events, [(false, 1.0), (true, 11.0), (true, 17.0)]);
        assert_eq!(b.walk(Walk::Bottom, |_, _| {}), Abs::zero());
        let mut tops = Vec::new();
        // 2 + 4 + 1: the padding holds the space and the leading in its box.
        assert_eq!(b.walk(Walk::Top, |_, y| tops.push(y.to_pt())), pt(7.0));
        assert_eq!(tops, [0.0, 6.0]);
        // At the foot, 1 + 5 + 3 inside the box, and nothing after it.
        let foot = boundary(vec![
            Part::Lead(pt(1.0)),
            Part::Solid(Abs::zero()),
            Part::Close,
            Part::Space(pt(5.0)),
            Part::Solid(pt(3.0)),
            Part::Close,
            Part::Space(pt(6.0)),
        ]);
        assert_eq!(foot.walk(Walk::Bottom, |_, _| {}), pt(9.0));
    }
}
