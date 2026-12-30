//! The builder of a flow: walks the blocks of a text and adds their leaves,
//! with the boundaries between them. Its modules build what one kind of
//! block takes.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::rc::Rc;
use std::sync::Arc;

use ecow::{EcoString, EcoVec};
use folio_component::{Abs, Location, Mark, Name, Size, Value};
use folio_syntax::Span;

use self::container::Opened;
use self::space::ContentKey;
use super::blank::{Blanks, slices};
use super::boundary::{Constraint, Part, keep_spaces};
use super::boxes::{asked_width, child_box, in_body, placed_in};
use super::fewest::Fewest;
use super::fill::Fill;
use super::floats::{Float, FloatPlace, Wrapped};
use super::heights::held_spaces;
use super::leaf::{Item, Leaf};
use super::notes::{Beside, SoughtPart};
use super::objects::{BlockObject, DisplayAt};
use super::paragraph::{first_text, mark_text, with_formulas};
use super::setting::{NoteWidths, Setting};
use super::shared::{Caches, Shared};
use super::{CLOSING, CellOrigins, Flow, Origin};
use crate::fonts::Fonts;
use crate::layout::cache::Cache;
use crate::layout::container::Containers;
use crate::layout::grid::GridLayout;
use crate::layout::master::{BlockBox, BreakBefore, Extend, GridSnap, length};
use crate::layout::math::{InRow, Lead, Maths, display_content, in_row_with};
use crate::layout::overlay::{Over, Overlay};
use crate::layout::page::{SizeBlock, SizeObject, SpaceHeight};
use crate::layout::paragraph::{LineSlot, ParagraphLayout};
use crate::layout::set::set_line;
use crate::layout::{FaceMetrics, text_line_box};
use crate::pipeline::slides::SlideAreas;
use crate::style::{ComputedStyle, Properties};
use crate::text::{TableRole, Text, TextBlock, TextFlow};

mod container;
mod floats;
mod grid;
mod leaves;
mod measure;
mod notes;
mod rules;
pub(super) mod segment;
mod space;

impl Flow {
    /// Flattens a build's blocks and paragraphs. `layouts` and `slots`
    /// hold the lines and line slots of each paragraph of `text` in a body
    /// `width` wide, its objects without sizes; `pages` holds the page
    /// style of each master, the default's named `None`, where one may open
    /// a layout container for the body (#1120), `settings` the margin
    /// columns of its pages ([`Band::others`](super::band::Band::others)) and
    /// `notes` the widths they
    /// set notes at; `caches` memoise the hyphens they need and share what earlier flows built. `height` is
    /// the body's height, which bounds `min-height` with the padding and
    /// borders around it ([`Builder::room`]). `sizes` gives objects
    /// sizes, and paragraphs with sized objects are broken again. `check`
    /// runs before each block and may unwind, so that an edit stops the
    /// walk (SPEC §2.3).
    #[allow(clippy::too_many_arguments)]
    pub(in crate::layout) fn new(
        text: &Text,
        caches: Caches<'_>,
        layouts: &[Arc<ParagraphLayout>],
        slots: &[LineSlot],
        props: &Properties,
        fonts: &Fonts,
        width: Abs,
        height: Abs,
        sizes: Sizes<'_>,
        grids: &[GridLayout],
        pages: &[(Option<EcoString>, ComputedStyle)],
        settings: EcoVec<Setting>,
        notes: NoteWidths,
        check: &mut dyn FnMut(),
    ) -> Self {
        let check = RefCell::new(check);
        let check = || (*check.borrow_mut())();
        let Caches {
            cache,
            shared,
            now,
            containers,
        } = caches;
        let grids: HashMap<Location, GridLayout> =
            grids.iter().map(|g| (g.location, g.clone())).collect();
        // The masters whose page opens a layout container for the body.
        let masters: Vec<BodyMaster> = pages
            .iter()
            .filter_map(|(name, style)| {
                let (index, trigger) = containers.find(style, props)?;
                Some((name.clone(), index, trigger, style.clone()))
            })
            .collect();
        let displays = text
            .maths
            .iter()
            .enumerate()
            .filter(|(_, m)| m.display)
            .map(|(i, m)| (m.location, i))
            .collect();
        let spaces = RefCell::new(Vec::new());
        let heights = RefCell::new(HashMap::new());
        let space_at: SpaceIndex = text
            .spaces
            .iter()
            .enumerate()
            .map(|(i, s)| ((s.location, s.part.clone()), i))
            .collect();
        let cx = BuildCx {
            sizes,
            check: &check,
            displays: &displays,
            text,
            cache,
            shared,
            now,
            containers,
            layouts,
            slots,
            props,
            fonts,
            height,
            grids: Grids {
                here: &grids,
                body: &grids,
            },
            spaces: &spaces,
            heights: &heights,
            space_at: &space_at,
            pages,
        };
        let builder = Builder {
            floats: true,
            masters: &masters,
            settings,
            ..Builder::new(cx, width, notes)
        };
        let mut flow = builder.flow(&text.root);
        // A page break comes where the named master of the pages changes
        // (SPEC §7.1, D-77-2): before a block that asks for another master
        // than the leaf before it, and after the last leaf of such a block.
        for i in 1..flow.items.len() {
            if flow.items[i - 1].master() != flow.items[i].master() {
                flow.items[i].before.forced = true;
            }
        }
        // A note or cell may be built more than once; each space counts
        // once, as last built.
        let mut seen = HashSet::new();
        let mut kept: Vec<SpaceHeight> = spaces
            .into_inner()
            .into_iter()
            .rev()
            .filter(|s| seen.insert((s.location, s.part.clone())))
            .collect();
        kept.reverse();
        flow.spaces = kept.into_iter().collect();
        flow
    }
}

/// Whether `block` is the block of a `#slide`.
fn is_slide(block: &TextBlock) -> bool {
    block.element.namespace.is_none() && block.element.name.as_str() == "slide"
}

/// What the boundary being built has seen since the last leaf.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
enum Event {
    Close(Arc<BlockBox>),
    Open(Arc<BlockBox>, Location),
    /// A run-in element, whose text the paragraph after it holds (SPEC
    /// §7.2): the space before it and the break it asks for.
    RunIn(Arc<BlockBox>),
    /// What lies inside the box of the content a hidden block measures,
    /// above its first leaf or below its last, without the boxes (SPEC
    /// §6.3).
    Parts(Vec<Part>),
    /// A float left the flow: its index in the floats anchored before the
    /// next leaf.
    Float(usize),
}

/// Test hooks that size objects (SPEC §7.2): until maths and images are
/// laid out, nothing else does.
#[derive(Copy, Clone)]
pub(in crate::layout) struct Sizes<'a> {
    /// The size of an inline object, by the element it stands for.
    pub inline: Option<&'a SizeObject<'a>>,
    /// The size of the content of a block that holds no paragraphs.
    pub block: Option<&'a SizeBlock<'a>>,
    /// The build's formulas laid out, which size inline formulas and
    /// displays where the hooks do not.
    pub maths: &'a Maths,
}

/// The grids a builder sets, by location (SPEC §7.4).
#[derive(Debug, Copy, Clone)]
struct Grids<'a> {
    /// Those of the content it builds.
    here: &'a HashMap<Location, GridLayout>,
    /// Those of the build as the lines query sized them, for the notes
    /// anchored in cells laid out at another width.
    body: &'a HashMap<Location, GridLayout>,
}

impl<'a> Grids<'a> {
    fn get(self, location: &Location) -> Option<&'a GridLayout> {
        self.here.get(location).or_else(|| self.body.get(location))
    }
}

/// What every builder of a build reads, a nested one as the build's own.
#[derive(Copy, Clone)]
struct BuildCx<'a> {
    sizes: Sizes<'a>,
    /// Runs before each block, and may unwind.
    check: &'a dyn Fn(),
    /// The displays of the build, by the location of their element, as
    /// indices into [`Text::maths`].
    displays: &'a HashMap<Location, usize>,
    text: &'a Text,
    cache: &'a Cache,
    shared: &'a Shared,
    /// The page cache's clock, for [`Shared`].
    now: u64,
    /// The layout containers of the components in use (SPEC §3.3).
    containers: &'a Containers,
    layouts: &'a [Arc<ParagraphLayout>],
    slots: &'a [LineSlot],
    props: &'a Properties,
    fonts: &'a Fonts,
    /// The height of the body: no `min-height` is taller than it, less the
    /// padding and borders around the content box ([`Builder::room`]), so
    /// that a block's foot always fits on a page.
    height: Abs,
    /// The grids laid out, by location (SPEC §7.4).
    grids: Grids<'a>,
    /// The spaces laid out so far, shared with the builders of notes and
    /// cells ([`Flow::spaces`]).
    spaces: &'a RefCell<Vec<SpaceHeight>>,
    /// The heights of the contents of blocks over their space, which are
    /// measured inside each other ([`Builder::content_height`]).
    heights: &'a RefCell<HashMap<ContentKey, Abs>>,
    /// The spaces of the text, by element instance and part, as indices
    /// into [`Text::spaces`].
    space_at: &'a SpaceIndex,
    /// The page masters of the build: their names and styles.
    pages: &'a [(Option<EcoString>, ComputedStyle)],
}

struct Builder<'a> {
    cx: BuildCx<'a>,
    /// The width of the body.
    width: Abs,
    /// The width of the page's body, which a footnote's note is as wide
    /// as, also where content is measured in a block of another width.
    body: Abs,
    /// The padding and borders, top and bottom, of the blocks open around
    /// the root of a builder of a cell or of measured content, which a
    /// sized block inside it fits within with its own; zero for the
    /// build's flow and a note's.
    outer: Abs,
    /// The blocks around that root, outermost first, whose spaces count in
    /// the room of a page-high box ([`Builder::held`]).
    around: EcoVec<Arc<BlockBox>>,
    metrics: FaceMetrics<'a>,
    /// The blocks open, outermost first, with their locations.
    stack: EcoVec<(Arc<BlockBox>, Location)>,
    /// The blocks that closed and opened since the last leaf.
    pending: Vec<Event>,
    /// The last header of a render template that ended: its element, and how
    /// many leaves and how many of `pending` stood before its end.
    header: Option<(Location, usize, usize)>,
    /// The last leaf.
    prev: Option<Leaf>,
    /// What the last leaf, where it is a display with at most empty
    /// paragraphs below it, takes below it beside another.
    row_above: Option<InRow>,
    items: Vec<Item>,
    origins: Vec<Origin>,
    /// Whether it builds a footnote's note, whose own footnotes are not
    /// placed (the text stage reports them).
    in_note: bool,
    /// The blocks with a `min-height`, to grow once the flow is built.
    fills: Vec<Fill>,
    /// Whether it builds a cell of a grid, whose paragraphs' images are
    /// sized in the cell's width.
    in_cell: bool,
    /// Whether its flow stands between the edges of such a cell, which drop
    /// the spaces of its first and last blocks (SPEC §7.4). A slide's areas
    /// and a container's regions keep those inside padding, as pages do.
    edged: bool,
    /// Where the leaves of each band's cells come from ([`Flow::cells`]).
    cells: CellOrigins,
    /// The running marks set so far ([`Flow::marks`]).
    marks: Vec<(usize, Mark)>,
    /// Whether floats leave this flow (SPEC §7.5): the build's own and a
    /// layout container's in it, not a note's, a cell's or measured
    /// content's.
    floats: bool,
    /// The page masters whose page opens a layout container for the body
    /// (SPEC §3.3, #1120): each master's name, `None` for the default, with
    /// the container, its trigger's value and the master's page style;
    /// empty but in the build's own flow.
    masters: &'a [BodyMaster],
    /// Whether a block asks for a column break here
    /// ([`Boundary::column`](super::boundary::Boundary::column)):
    /// in a layout container's child flow, and in the content it measures
    /// for hidden content, so that variants break alike (SPEC §6.3).
    columns: bool,
    /// The floats that left the flow since the last leaf, anchored before
    /// the next ([`Item::floats`], [`Flow::floats`]).
    anchored: EcoVec<Arc<Float>>,
    /// The blocks in the margin written since the last leaf
    /// ([`Item::beside`], [`Flow::beside`]).
    beside: EcoVec<Beside>,
    /// For each block open, whether the leaves in it clear `wrap` floats
    /// (SPEC §7.7): `Some(true)` for a heading, code, a table, display
    /// maths or a layout container with `wrap-clear: block`, `Some(false)`
    /// for one with `wrap-clear: none`, `None` for other blocks.
    clears: Vec<Option<bool>>,
    /// For the block built next, where its anchor is, when it is written in
    /// the text of a paragraph that `wrap` floats may stand beside: the
    /// paragraph's leaf, and the place in its text.
    holder: Option<(usize, usize)>,
    /// The innermost block open whose content lies over the lines of its
    /// space (`display: overlay`, SPEC §6.3).
    over: Option<Overlay>,
    /// For the child flow of a layout container over the lines of a space,
    /// that space: its regions put its lines on them (SPEC §6.3).
    regions_over: Option<Overlay>,
    /// How many of the blocks open ask for a width of their own (SPEC
    /// §7.2, D-1632-1): their paragraphs are broken in the box the builder
    /// gives them, and again where a page places it in another width
    /// ([`Builder::child_box`], #1649).
    sized: usize,
    /// Whether what the builder sets lies inside content over its space
    /// (`display: overlay`, SPEC §6.3) whose box is not on its stack: a
    /// cell's or a child flow's, or the content measured for the space,
    /// where `extend` widens no block as over the space ([`Builder::child_box`]).
    unextended: bool,
    /// Of what is around the root of a builder that measures a block:
    /// [`BlockBox::beyond`].
    beyond: Abs,
    /// How much narrower than its content box a layout container sets the
    /// blocks of the child flow being built, such as a column set's columns
    /// (`LayoutContainer::flow_width`): the flow's paragraphs are broken at
    /// that width, so that the lines counted here, such as an answer's
    /// below its content, are those the regions take (SPEC §6.3, #1679).
    narrower: Abs,
    /// The layout container whose child flow is being built and how much
    /// narrower than its box its columns are, so that a block it sets
    /// across them is counted at their width ([`Builder::block`]).
    spanning: Option<(usize, Abs)>,
    /// How the pages and regions the flow is set in give its blocks other
    /// widths than its body does ([`Band::others`](super::band::Band::others)).
    settings: EcoVec<Setting>,
    /// How they give the notes anchored in it other widths.
    notes: NoteWidths,
    /// Whether it builds the cells of a grid at another width than the
    /// lines and slots of their paragraphs are for: they are broken again
    /// in the boxes the builder gives them.
    resized: bool,
    /// The box `align-box: body` stands for (D-1646-1) in a float, whose
    /// content box it is, and in the flow of a block measured on its own,
    /// where it is that of the flow around it; else `None`, and it is the
    /// content of the outermost open block.
    frame: Option<(Abs, Abs)>,
    /// The areas of the slide the flow is in, whose blocks leave it for
    /// theirs ([`TextBlock::areas`], SPEC §11.3, D-1640-1).
    areas: Option<Arc<SlideAreas>>,
    /// The widths of the pictures that are made smaller to fit the area of
    /// their slide (SPEC §11.3, D-2227-1), by their element instances.
    smaller: Option<Rc<HashMap<Location, Abs>>>,
    /// The part of a margin note that its `align-point: baseline(..)`
    /// names, with the note's element instance, and where to put the leaves
    /// it holds once they are made.
    part: Option<SoughtPart>,
}

/// The spaces of a text by element instance and part.
type SpaceIndex = HashMap<(Location, Option<Name>), usize>;

/// A page master whose page opens a layout container for the body (SPEC
/// §3.3, #1120): its name, `None` for the default, the container, its
/// trigger's value, and the master's page style.
pub(in crate::layout) type BodyMaster = (Option<EcoString>, usize, Value, ComputedStyle);

impl<'a> Builder<'a> {
    /// A builder in a body `width` wide, which sets notes at the widths
    /// `notes`, with nothing built and nothing around it. Callers set what
    /// differs, so a new field has its default here alone.
    fn new(cx: BuildCx<'a>, width: Abs, notes: NoteWidths) -> Self {
        Self {
            cx,
            width,
            body: width,
            outer: Abs::zero(),
            around: EcoVec::new(),
            metrics: FaceMetrics::new(cx.fonts),
            stack: EcoVec::new(),
            pending: Vec::new(),
            header: None,
            prev: None,
            row_above: None,
            items: Vec::new(),
            origins: Vec::new(),
            in_note: false,
            fills: Vec::new(),
            in_cell: false,
            edged: false,
            cells: Vec::new(),
            marks: Vec::new(),
            floats: false,
            masters: &[],
            columns: false,
            anchored: EcoVec::new(),
            beside: EcoVec::new(),
            clears: Vec::new(),
            holder: None,
            over: None,
            regions_over: None,
            sized: 0,
            unextended: false,
            beyond: Abs::zero(),
            narrower: Abs::zero(),
            spanning: None,
            settings: EcoVec::new(),
            notes,
            resized: false,
            frame: None,
            areas: None,
            smaller: None,
            part: None,
        }
    }

    /// A builder for content inside this one's, such as a cell or a note, in
    /// the same body: as [`Self::new`] gives it, with what every such builder
    /// takes from the one around it.
    fn nested(&self) -> Self {
        Self {
            body: self.body,
            resized: self.resized,
            smaller: self.smaller.clone(),
            ..Self::new(self.cx, self.width, self.notes.clone())
        }
    }
}

impl Builder<'_> {
    /// Whether the children of the block being built are the top-level
    /// blocks of the build's own flow: the root's, or those of the root's
    /// only block (#1120).
    fn at_body(&self) -> bool {
        let depth = match self.cx.text.root.children.as_slice() {
            [TextFlow::Block(b)]
                if b.element.namespace.is_none() && b.element.name.as_str() == "section" =>
            {
                2
            }
            _ => 1,
        };
        self.floats
            && !self.in_note
            && !self.in_cell
            && !self.in_container()
            && self.stack.len() == depth
    }

    /// The flow of the blocks of `root`, the outermost a box as wide as the
    /// body.
    fn flow(self, root: &TextBlock) -> Flow {
        let root_box = BlockBox::of(
            &root.style,
            self.cx.props,
            root.span,
            Abs::zero(),
            self.width,
        );
        self.flow_in(root, root_box)
    }

    /// The flow of the blocks of `root`, the outermost the box `root_box`.
    fn flow_in(mut self, root: &TextBlock, root_box: BlockBox) -> Flow {
        let root_box = self.cx.shared.block(Arc::new(root_box), self.cx.now);
        self.block(root, root_box);
        let end = self.boundary(None);
        let mut flow = Flow {
            items: self.items,
            end,
            origins: self.origins,
            cells: self.cells,
            spaces: EcoVec::new(),
            rooms: EcoVec::new(),
            marks: self.marks,
            floats: std::mem::take(&mut self.anchored),
            beside: std::mem::take(&mut self.beside),
        };
        // Inner blocks first, so that an outer block measures the inner
        // ones grown.
        for fill in &self.fills {
            flow.fill(fill);
        }
        flow
    }

    /// The running mark `block` sets (SPEC §7.8): where its `running-mark`
    /// is `true`, or `auto` on a heading or a section whose first block is
    /// its heading, the text of its first paragraph, with its marker. A
    /// footnote's note sets none.
    fn mark(&self, block: &TextBlock) -> Option<Mark> {
        if self.in_note || block.part.is_some() {
            return None;
        }
        let sets = match block.style.value(
            self.cx.props,
            crate::layout::builtin(self.cx.props, "running-mark"),
        ) {
            // A slide always marks its pages, so that they know it
            // (D-1638-1).
            Some(Value::Bool(sets)) => *sets || is_slide(block),
            _ => {
                block.element.namespace.is_none()
                    && match block.element.name.as_str() {
                        "heading" => true,
                        // A section whose first block is its heading; a
                        // written one without a heading sets none (§4.2).
                        "section" => crate::model::section_sets_mark(block),
                        // A slide, so that its pages know it and the deck
                        // section it is in (#1638).
                        "slide" => true,
                        _ => false,
                    }
            }
        };
        if !sets {
            return None;
        }
        let text = match first_text(block) {
            Some((paragraph, range)) => {
                let paragraph = self.cx.text.paragraphs.get(paragraph)?;
                mark_text(&with_formulas(paragraph, range, &self.cx.text.maths))
            }
            // A slide without text still marks its pages.
            None if is_slide(block) => EcoString::new(),
            None => return None,
        };
        Some(
            Mark::new(block.element.clone(), text, block.location, true)
                .with_number(block.number.clone()),
        )
    }

    /// Adds `block`, whose box is `boxed`. In a layout container's child
    /// flow whose columns are narrower than its box, a block the container
    /// sets across them is counted at their width (#1679).
    fn block(&mut self, block: &TextBlock, boxed: Arc<BlockBox>) {
        let narrower = self.narrower;
        if let Some((index, by)) = self.spanning
            && by > Abs::zero()
            && self.cx.containers.spans(index, &block.style)
        {
            self.narrower = (narrower - by).max(Abs::zero());
            self.spanning = None;
            let across = self.settings.iter().map(|s| Setting {
                widen: s.across,
                ..*s
            });
            let across = across.collect();
            let settings = std::mem::replace(&mut self.settings, across);
            self.own_block(block, boxed);
            self.settings = settings;
            self.spanning = Some((index, by));
        } else {
            self.own_block(block, boxed);
        }
        self.narrower = narrower;
    }

    fn own_block(&mut self, block: &TextBlock, boxed: Arc<BlockBox>) {
        (self.cx.check)();
        let boxed = self.with_backdrop(block, boxed);
        let holder = self.holder.take();
        // A block in the margin leaves the flow where it is written. The
        // blocks of a note are the note's own.
        if block.margin && !self.in_note {
            let note = self.note(block, None);
            self.beside.push(Beside { note, after: false });
            return;
        }
        let boxed = self.unspaced(boxed);
        if let Some(float) = self.float(block, &boxed) {
            // A `wrap` float written in a paragraph stands beside it (SPEC
            // §7.7, D-1778-1).
            if let (FloatPlace::Wrap(_), Some((item, at))) = (float.place, holder) {
                self.items[item].wraps.push(Wrapped { float, at });
                return;
            }
            self.pending.push(Event::Float(self.anchored.len()));
            self.anchored.push(float);
            return;
        }
        if let Some(mark) = self.mark(block) {
            self.marks.push((self.items.len(), mark));
        }
        // A run-in element has no box: its text is in the paragraph after
        // it (SPEC §7.2).
        if block.run_in.is_some() {
            self.pending.push(Event::RunIn(boxed));
            return;
        }
        let (boxed, space) = self.space(block, boxed);
        // Hidden content brings its own spaces.
        let boxed = self.unspaced(boxed);
        let (boxed, rest) = self.overlaid(block, boxed);
        self.stack.push((boxed.clone(), block.location));
        let outer_frame = self.frame;
        if block.float {
            self.frame = Some(boxed.content());
        }
        let sized = asked_width(block, self.cx.props, &self.cx.text.pictures).is_some()
            || in_body(block, self.cx.props);
        self.sized += usize::from(sized);
        let clearing = block.element.namespace.is_none()
            && matches!(
                block.element.name.as_str(),
                "heading" | "raw" | "grid" | "math"
            )
            || block.table.is_some()
            || self
                .cx
                .containers
                .find(&block.style, self.cx.props)
                .is_some();
        let clear = !matches!(
            block.style.value(
                self.cx.props,
                crate::layout::builtin(self.cx.props, "wrap-clear")
            ),
            Some(Value::None)
        );
        self.clears.push(clearing.then_some(clear));
        self.pending
            .push(Event::Open(boxed.clone(), block.location));
        let before = self.items.len();
        let inside = self.reached();
        // Its content over its space, in which a float stays where it is
        // written, and over the lines of the space where it has any.
        let floats = self.floats;
        self.floats &= !boxed.overlay;
        let outside = self.over.as_ref().map(|over| over.height);
        let around = Overlay::of(&boxed).map(|over| {
            if let (Some(top), Some(outer)) = (inside, &mut self.over) {
                outer.height = top;
            }
            self.over.replace(over)
        });
        let grid = match block.table {
            Some(TableRole::Grid { .. }) => self.cx.grids.get(&block.location),
            _ => None,
        };
        if let Some(layout) = grid {
            self.grid(block, &boxed, layout);
        }
        if block.areas.is_some() {
            self.areas = block.areas.clone();
        }
        // An element that opens a layout container is one leaf, its
        // content a flow of its own (SPEC §3.3).
        // A block without children keeps its own leaf: a display, sized
        // content or a `min-height` box.
        let container = match (grid, space.as_ref()) {
            // On a slide whose text stands in its layout's `body` area, that
            // area opens the slide's container (D-1640-1).
            (None, None)
                if !block.children.is_empty()
                    && !block
                        .areas
                        .as_ref()
                        .is_some_and(|areas| areas.body().is_some()) =>
            {
                self.cx.containers.find(&block.style, self.cx.props)
            }
            _ => None,
        };
        // A block that starts the pages of a named master whose page opens
        // a layout container: its content is the container's child flow,
        // its box in the flow around it, so its pages are the master's
        // (#1120).
        let master = match (&container, grid, space.as_ref(), &boxed.break_before) {
            (None, None, None, BreakBefore::Named(name)) if !block.children.is_empty() => {
                self.body_container(Some(name))
            }
            _ => None,
        };
        let opens = container.is_some() || master.is_some();
        if let Some((index, trigger)) = container {
            self.container(block, &boxed, index, trigger);
        } else if let Some((index, trigger, style)) = master {
            let opened = Opened {
                children: &block.children,
                location: block.location,
                span: block.span,
                style,
            };
            self.container_of(opened, boxed.content(), index, trigger);
        }
        // The top-level blocks of the body, where the master of their pages
        // opens a layout container: each run of them that names no master
        // of its own its child flow (#1120).
        let mut ran = false;
        if grid.is_none() && !opens && self.at_body() {
            let current = self
                .stack
                .iter()
                .rev()
                .find_map(|(b, _)| match &b.break_before {
                    BreakBefore::Named(name) => Some(name.clone()),
                    _ => None,
                });
            if let Some(body) = self.body_container(current.as_ref()) {
                self.body_runs(block, &boxed, body);
                ran = true;
            }
        }
        // What an area holds of a block at the top of its slide is in the
        // flow of no memoised block.
        let memoises = self.areas.is_none() && self.memoises();
        let mut header = 0;
        // The last paragraph of the block's own text, in which the blocks
        // after it may be anchored: its leaf, and which it is.
        let mut own: Option<(usize, usize)> = None;
        for (n, child) in block
            .children
            .iter()
            .enumerate()
            .filter(|_| grid.is_none() && !opens && !ran)
        {
            match child {
                TextFlow::Paragraph(i) => {
                    let start = self.items.len();
                    self.paragraph(*i);
                    own = (self.items.len() > start).then_some((start, *i));
                }
                TextFlow::Block(b) if self.leaves_flow(b) => {}
                TextFlow::Block(b) => {
                    if b.float
                        && let Some((item, paragraph)) = own
                        && self.wrappable(item)
                    {
                        let objects = &self.cx.text.paragraphs[paragraph].objects;
                        let anchor = objects.iter().find(|o| o.location == b.location);
                        self.holder = anchor.map(|o| (item, o.at));
                    }
                    let child = self.child_box(&boxed, b);
                    let child = self.cx.shared.block(child, self.cx.now);
                    let closes = self.closes_grid(&block.children[..n], b, &child);
                    let start = self.items.len();
                    // One that joins a paragraph built before it is not a
                    // block of its own.
                    if memoises && self.holder.is_none() {
                        self.segment(b, child);
                    } else {
                        self.block(b, child);
                    }
                    if closes {
                        self.close_grid(start, b.span);
                    }
                    if is_trailer(b, block.location, &block.children[..n]) && start > before {
                        self.keep_trailer(start, b.span);
                    }
                    if let Some((of, name, found)) = &self.part
                        && b.part.as_ref() == Some(name)
                        && b.location == *of
                        && found.get().is_none()
                        && self.items.len() > start
                    {
                        found.set(Some((start, self.items.len())));
                    }
                    // The header its template made, which carries its span.
                    if b.span == block.span
                        && b.part
                            .as_ref()
                            .is_some_and(|p| p.as_str() == crate::style::HEADER_PART)
                    {
                        header = self.items.len() - before;
                    }
                }
            }
        }
        if let Some(areas) = &block.areas {
            self.slide_areas(block, areas);
            self.areas = None;
        }
        if let Some(blanks) = space.as_ref().filter(|b| !b.leaves.is_empty()) {
            self.blanks(block, &boxed, blanks);
        }
        if boxed.overlay {
            self.strip_foot(&boxed);
        }
        self.floats = floats;
        // A display's formula comes before its ruled lines, or before what
        // is left of its space.
        if (boxed.rules.is_some() || rest.is_some())
            && space.is_none()
            && self.items.len() == before
            && let Some(object) = self.display(block, &boxed)
        {
            self.leaf(Leaf::Box(Arc::new(object)), Origin::Empty);
        }
        // A block in the margin that ends the content over a space stands
        // beside that content, not beside the empty space below it.
        if boxed.overlay && self.items.len() > before {
            self.end_beside();
        }
        if let Some(rest) = &rest {
            // Over its own lines from their top, over an outer space's from
            // where it starts among them.
            let top = match &around {
                Some(_) => Abs::zero(),
                None => inside.unwrap_or_default(),
            };
            let reached = || self.reached().map(|end| end - top);
            let content = rest.content.or_else(reached).unwrap_or_default();
            if (rest.full - content).to_pt() > 1e-6 {
                let blanks = slices(rest.full, content, rest.spacing, rest.room);
                self.blanks(block, &boxed, &blanks);
            }
        }
        if let Some(outer) = around {
            if let Some(rules) = &boxed.rules {
                self.rules_over(block, &boxed, rules, before);
            }
            let inner = std::mem::replace(&mut self.over, outer);
            if let (Some(outer), Some(inner)) = (&mut self.over, inner) {
                outer.take(&inner);
                let depth = self.stack.len();
                for item in &mut self.items[before..] {
                    if let Some(at) = &mut item.over
                        && item.stack[depth..].iter().all(|(b, _)| b.lines().is_none())
                    {
                        at.within = Some(outer.height - inner.height);
                    }
                }
                // With nothing set in it, the block has yet to open.
                if self.items.len() == before {
                    outer.height = outside.unwrap_or_default();
                }
            }
        } else if let Some(rules) = &boxed.rules {
            self.rules(block, &boxed, rules);
        }
        // What lies over a space keeps its height where the block starts a
        // page: the spaces above its content are part of it.
        if boxed.overlay
            && let Some(first) = self.items.get_mut(before)
        {
            keep_spaces(&mut first.before.parts, &boxed);
        }
        let min_height = boxed.min_height.min(self.room(None));
        if self.items.len() > before {
            self.end_beside();
        }
        if self.items.len() == before {
            let leaf = self.childless(block, &boxed, space.as_ref(), min_height);
            self.leaf(leaf, Origin::Empty);
        }
        if min_height > Abs::zero() {
            self.fills.push(Fill {
                first: before,
                end: self.items.len(),
                header,
                depth: self.stack.len() - 1,
                part: block.part.clone(),
                min: min_height,
            });
            // Over the lines of a space, what follows the block starts
            // below what it grows by.
            if let (Some(top), Some(end)) = (inside, self.reached()) {
                let short = min_height - (end - top);
                if let Some(over) = self.over.as_mut().filter(|_| short > Abs::zero()) {
                    over.lower(short);
                }
            }
        }
        // A grid whose bands end on the lines is placed among them already.
        let banded = matches!(block.table, Some(TableRole::Grid { .. }))
            && self.over.is_some()
            && boxed.grid_snap == GridSnap::Rows;
        let above = match banded {
            true => Abs::zero(),
            false => self.align(before),
        };
        if min_height > Abs::zero()
            && let Some(fill) = self.fills.last_mut()
        {
            // It is no part of what the block's content fills.
            fill.min += above;
        }
        if boxed.break_min_lines > 1 {
            self.keep_lines(block, &boxed, before);
        }
        self.stack.pop();
        self.frame = outer_frame;
        self.sized -= usize::from(sized);
        self.clears.pop();
        let boxed = self.keep_lead(block, boxed);
        self.pending.push(Event::Close(boxed));
    }

    /// Has the breaks inside `block`, which ends now and whose leaves are the
    /// items from `first` on, cost what its `break-min-lines` asks (SPEC
    /// §7.1). A block kept whole has no use for it.
    fn keep_lines(&mut self, block: &TextBlock, boxed: &BlockBox, first: usize) {
        if !boxed.breakable || boxed.keep_together {
            return;
        }
        let line = text_line_box(self.cx.fonts, &block.style, self.cx.props);
        let fewest = Fewest::new(boxed.break_min_lines, &line, boxed.span);
        fewest.keep(&mut self.items[first..]);
    }

    /// `boxed`, the box of `block`, which ends now: that of the header of a
    /// render template keeps with what follows it (SPEC §5.3, D-2027-3). A
    /// term without a description (D-1219-1), and a header that nothing
    /// follows in its element, is kept with nothing where `block` is the
    /// item or element it ends.
    fn keep_lead(&mut self, block: &TextBlock, mut boxed: Arc<BlockBox>) -> Arc<BlockBox> {
        if block.template_header {
            Arc::make_mut(&mut boxed).keep_with_next = true;
            self.header = Some((block.location, self.items.len(), self.pending.len()));
            return boxed;
        }
        let at = match self.header {
            // No leaf stands after it: a float or a margin note leaves the
            // flow.
            Some((location, leaves, at))
                if location == block.location
                    && block.part.is_none()
                    && leaves == self.items.len() =>
            {
                Some(at)
            }
            _ if block.is_lone_term() => self.pending.len().checked_sub(1),
            _ => None,
        };
        if let Some(Event::Close(lead)) = at.and_then(|at| self.pending.get_mut(at))
            && lead.keep_with_next
        {
            Arc::make_mut(lead).keep_with_next = false;
        }
        boxed
    }

    /// `boxed`, the box of `block`, with the backdrop its template drew
    /// (SPEC §5.3): a field of the text block, so every key that holds the
    /// block sees it.
    ///
    /// Like [`Self::childless`], apart from [`Self::own_block`] so that the
    /// boxes it makes take no stack at each level of nested blocks.
    fn with_backdrop(&mut self, block: &TextBlock, boxed: Arc<BlockBox>) -> Arc<BlockBox> {
        match &block.backdrop {
            Some(backdrop) if boxed.backdrop.as_ref() != Some(backdrop) => {
                let drawn = Arc::new(BlockBox {
                    backdrop: Some(backdrop.clone()),
                    ..(*boxed).clone()
                });
                self.cx.shared.block(drawn, self.cx.now)
            }
            _ => boxed,
        }
    }

    /// The leaf of `block`, whose box is `boxed` and at least `min_height`
    /// tall, where nothing it holds made one: `space` is its space, where it
    /// is one.
    fn childless(
        &mut self,
        block: &TextBlock,
        boxed: &BlockBox,
        space: Option<&Blanks>,
        min_height: Abs,
    ) -> Leaf {
        let size = self.cx.sizes.block.and_then(|f| f(block));
        let cell = space.and_then(|b| b.cell);
        match size {
            Some(size) => Leaf::Box(Arc::new(BlockObject {
                size,
                location: block.location,
                content: None,
                baselines: None,
                display: None,
                in_row: (None, None),
                first: None,
                rule: None,
                notes: space.map(|b| b.notes.clone()).unwrap_or_default(),
                spare: None,
            })),
            // A space draws no formula: it shares its location with the
            // display measured for it (#564).
            None => match space
                .is_none()
                .then(|| self.display(block, boxed))
                .flatten()
            {
                Some(object) => Leaf::Box(Arc::new(object)),
                // A block with nothing to set and a `min-height` is a
                // box of that height, which a page break does not
                // divide (SPEC §6.3).
                None if min_height > Abs::zero() => Leaf::Box(Arc::new(BlockObject {
                    // A hidden cell's own `min-height` is filled below.
                    size: Size::new(
                        boxed.content().1,
                        cell.map_or(min_height, |(own, _)| own.min(min_height)),
                    ),
                    location: block.location,
                    content: Some(EcoVec::new()),
                    baselines: None,
                    display: None,
                    in_row: (None, None),
                    first: cell.and_then(|(_, first)| first),
                    rule: None,
                    notes: space.map(|b| b.notes.clone()).unwrap_or_default(),
                    spare: None,
                })),
                None => Leaf::Empty,
            },
        }
    }

    /// `boxed` as it is in a block over the lines of a space: what it holds
    /// starts on the next line, whatever the spaces around it (SPEC §6.3).
    fn unspaced(&self, boxed: Arc<BlockBox>) -> Arc<BlockBox> {
        let none = Abs::zero();
        if self.over.is_none() || boxed.space_before == none && boxed.space_after == none {
            return boxed;
        }
        let unspaced = Arc::new(BlockBox {
            space_before: none,
            space_after: none,
            ..(*boxed).clone()
        });
        self.cx.shared.block(unspaced, self.cx.now)
    }

    /// Puts what `grid-snap-align` places above the innermost open block,
    /// which ends now and whose leaves are the items from `first` on, over
    /// the lines of a space (SPEC §6.3): above its first leaf, as on a
    /// page's grid. A block whose lines are on the grid, and one that only
    /// holds others, has nothing to place. Returns how much it placed.
    fn align(&mut self, first: usize) -> Abs {
        let none = Abs::zero();
        let Some(end) = self.reached() else {
            return none;
        };
        let (Some(over), Some((block, _))) = (&mut self.over, self.stack.last()) else {
            return none;
        };
        let depth = self.stack.len();
        let leaves = &mut self.items[first..];
        // Leaves over the block's own lines are placed among those.
        let nested = block.lines().is_some();
        let whole = nested
            || leaves.iter().all(|item| {
                item.stack.len() == depth
                    && !matches!(&item.leaf, Leaf::Paragraph(p) if p.on_grid.is_some())
                    && !matches!(&item.leaf, Leaf::Container(c) if c.over.is_some_and(|over| over.grid.is_some()))
            });
        if leaves.is_empty() || !whole || end <= none {
            return none;
        }
        let above = over.above(block, end + block.inset().bottom);
        if above <= none {
            return none;
        }
        leaves[0].before.parts.push(Part::Lead(above));
        for (i, item) in leaves.iter_mut().enumerate() {
            if let Leaf::Container(leaf) = &mut item.leaf
                && let Some(at) = leaf.over.filter(|_| !nested)
            {
                Arc::make_mut(leaf).over = Some(at.lowered(above));
            }
            let own = item.stack[depth..].iter().all(|(b, _)| b.lines().is_none());
            match &mut item.over {
                Some(at) if !nested => at.shift(above, i == 0),
                Some(Over {
                    within: Some(within),
                    ..
                }) if own => *within += above,
                _ => {}
            }
        }
        over.shift(leaves.len(), above, !nested);
        above
    }

    /// Whether `line`, whose box is `boxed`, is a line that a render
    /// template sets right below a grid of its own that ends `above`, such
    /// as a question's total (SPEC §5.3, D-1939-1): both are blocks the
    /// template of one element makes, and `line` holds one paragraph and
    /// draws no box, or keeps the space of such a line.
    fn closes_grid(&self, above: &[TextFlow], line: &TextBlock, boxed: &BlockBox) -> bool {
        let Some(TextFlow::Block(above)) = above.last() else {
            return false;
        };
        if line.part.is_none() || boxed.shows() || !ends_with_grid(above, line.span) {
            return false;
        }
        let space = (self.cx.space_at.get(&(line.location, line.part.clone())))
            .and_then(|&index| self.cx.text.spaces[index].measure.as_ref());
        let shown = space.unwrap_or(line);
        matches!(shown.children.as_slice(), [TextFlow::Paragraph(_)])
    }

    /// Keeps a trailer set below its element's content, from leaf `start`,
    /// with the last line of the content (SPEC §5.1, D-2054-1), as the line
    /// that closes a template is kept with the grid above it, and what it
    /// holds together.
    fn keep_trailer(&mut self, start: usize, span: Span) {
        let Some((above, [line, ..])) = self.items.split_at_mut_checked(start) else {
            return;
        };
        if let Some(item) = above.last_mut()
            && matches!(item.leaf, Leaf::Band(_))
        {
            item.closed = true;
        }
        line.before.penalty += CLOSING;
        line.before.constraints.push(Constraint::ClosingLine(span));
        // Its own lines and rules stay together (D-2246-1).
        for item in &mut self.items[start + 1..] {
            item.before.penalty += CLOSING;
            item.before.constraints.push(Constraint::ClosingLine(span));
        }
    }

    /// Keeps the line that closes a template, leaf `start`, with the last
    /// line of the grid before it (SPEC §5.3, D-1939-1): a break between
    /// them costs [`CLOSING`], and the page builder breaks the grid's last
    /// band where a line of it goes with the closing line.
    fn close_grid(&mut self, start: usize, span: Span) {
        let Some((above, [line, ..])) = self.items.split_at_mut_checked(start) else {
            return;
        };
        let Some(band) = above.last_mut() else {
            return;
        };
        if matches!(band.leaf, Leaf::Band(_)) {
            band.closed = true;
            line.before.penalty += CLOSING;
            line.before.constraints.push(Constraint::ClosingLine(span));
        }
    }

    /// The content of the block of a display, as wide as the block's
    /// content box.
    fn display(&mut self, block: &TextBlock, boxed: &BlockBox) -> Option<BlockObject> {
        if block.part.is_some() {
            return None;
        }
        let index = *self.cx.displays.get(&block.location)?;
        let display = self.cx.sizes.maths.display(index)?;
        let size = length(&block.style, self.cx.props, "font-size");
        let width = boxed.content().1;
        let lead = self.lead(index);
        let content = display_content(display, width, size, lead.as_deref());
        let (above, below) = in_row_with(
            &mut self.metrics,
            &block.style,
            self.cx.props,
            content.reach(),
        );
        Some(BlockObject {
            size: content.size,
            location: block.location,
            content: Some(content.items),
            baselines: Some(content.baselines),
            display: Some(DisplayAt {
                display: display.clone(),
                size,
                width,
                lead,
            }),
            in_row: (Some(above), Some(below)),
            first: None,
            rule: None,
            notes: EcoVec::new(),
            spare: None,
        })
    }

    /// The markers set beside display `index` (SPEC §4.5, D-326-1): the
    /// first line of their paragraph, from the start of its baseline.
    fn lead(&mut self, index: usize) -> Option<Arc<Lead>> {
        let paragraph = self.cx.text.maths.get(index)?.lead?;
        let info = self.paragraph_info(paragraph)?;
        let line = info.layout.lines.first()?.clone();
        // Drawn from the start of its first line, with its indent, as a
        // text item's marker is, wherever its slot is and however it is
        // aligned. Its width is the line's, with the indent.
        let mut at = (*info).clone();
        at.slot.offset = -line.x;
        let mut items = Vec::new();
        set_line(&at, 0, Abs::zero(), &mut items);
        Some(Arc::new(Lead {
            width: line.width,
            ascent: line.ascent,
            descent: line.descent,
            items: items.into_iter().collect(),
            rtl: info.shaped.level % 2 == 1,
        }))
    }

    /// The height the content box of a sized block may take (SPEC §6.3):
    /// the body's height, less the padding and borders of the blocks open
    /// around it and of `own`, the block itself where it is not yet open,
    /// so that the block's foot fits on a page with theirs.
    fn room(&self, own: Option<&BlockBox>) -> Abs {
        let inset = own.map_or(Abs::zero(), |b| b.inset().top + b.inset().bottom);
        (self.cx.height - self.open_insets() - inset - self.held(own)).max(Abs::zero())
    }

    /// The spaces that the padding and borders of the blocks open here hold,
    /// with those of `own`, a block not yet open ([`held_spaces`]).
    fn held(&self, own: Option<&BlockBox>) -> Abs {
        let around = self.around.iter().map(|b| &**b);
        // The edges of a cell drop those inside it (SPEC §7.4).
        if self.edged {
            return held_spaces(around);
        }
        let open = self.stack.iter().map(|(b, _)| &**b).chain(own);
        held_spaces(around.chain(open))
    }

    /// The blocks open here whose spaces [`Self::held`] counts, for a builder
    /// of what stands inside them.
    fn held_around(&self) -> EcoVec<Arc<BlockBox>> {
        let mut around = self.around.clone();
        if !self.edged {
            around.extend(self.stack.iter().map(|(b, _)| b.clone()));
        }
        around
    }

    /// The padding and borders, top and bottom, of the blocks open here,
    /// with those around the builder's root.
    fn open_insets(&self) -> Abs {
        self.stack
            .iter()
            .map(|(b, _)| b.inset())
            .fold(self.outer, |sum, i| sum + i.top + i.bottom)
    }

    /// The content box that `align-box: body` stands for (SPEC §7.2,
    /// D-1646-1): the body's, or in a cell, a note, a float or a
    /// container's region that one's.
    fn frame(&self) -> Option<(Abs, Abs)> {
        self.frame.or_else(|| Some(self.stack.first()?.0.content()))
    }

    /// The box of `child`, a block inside the block whose box is `parent`,
    /// as [`child_box`] makes it. A layout container lays its child flow
    /// out in regions of widths the flow does not know, from blocks as
    /// wide as the flow (SPEC §3.3), and a block that `extend` widens into
    /// a margin column on the pages that have one widens the blocks inside
    /// it (§7.1): a block that `width` sizes keeps how it was sized
    /// ([`BlockBox::fit`]), so that the page places it again in the width
    /// there is, and breaks its paragraphs there (#1649).
    ///
    /// Inside content laid over its space (`display: overlay`, SPEC §6.3),
    /// `extend` widens no block: the space's lines do not reach into the
    /// margin column, and the content's lines are those the paper counts
    /// (#1679).
    fn child_box(&self, parent: &BlockBox, child: &TextBlock) -> Arc<BlockBox> {
        let body = self.frame().unwrap_or_else(|| parent.content());
        let within = in_body(child, self.cx.props);
        let at = if within { body } else { parent.content() };
        let own = BlockBox::within(at, &child.style, self.cx.props, child.span);
        let extended = own.extend != Extend::None;
        if extended && !self.over_space() {
            return placed_in(own, within, child);
        }
        let pictures = &self.cx.text.pictures;
        let boxed = child_box(
            parent.content(),
            body,
            child,
            self.cx.props,
            pictures,
            |b, w| self.max_content(b, w),
        );
        match extended {
            true => Arc::new(BlockBox {
                extend: Extend::None,
                ..(*boxed).clone()
            }),
            false => boxed,
        }
    }

    /// Whether what the builder sets now lies inside content over its
    /// space (`display: overlay`, SPEC §6.3).
    fn over_space(&self) -> bool {
        self.unextended || self.stack.iter().any(|(b, _)| b.overlay)
    }
}

/// Whether `block`, in the block of the element at `location` after its
/// children `above`, is the trailer that this element, or a table or
/// display it follows, sets below its content (`trailer-position: below`,
/// SPEC §5.1).
#[must_use]
pub fn is_trailer(block: &TextBlock, location: Location, above: &[TextFlow]) -> bool {
    (block.part.as_ref()).is_some_and(|part| part.as_str() == crate::style::TRAILER_PART)
        && (block.location == location
            || matches!(above.last(), Some(TextFlow::Block(b)) if b.location == block.location))
}

/// Whether `block` ends with a grid that the template of the element at
/// `span` makes, in blocks of the template or not.
fn ends_with_grid(block: &TextBlock, span: Span) -> bool {
    if block.part.is_none() || block.span != span {
        return false;
    }
    match (&block.table, block.children.last()) {
        (Some(TableRole::Grid { .. }), _) => true,
        (_, Some(TextFlow::Block(last))) => ends_with_grid(last, span),
        _ => false,
    }
}
