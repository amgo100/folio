//! Drawings in the text stage (SPEC §9): a `draw` element is collected as
//! one object of a paragraph of its own, like an image where blocks
//! stand, holding its primitives with what their computed styles ask
//! for. Labels are paragraphs of the build in no block, so they are set
//! in the document's fonts, with inline maths, and shaped like any other
//! (§9.3); layout sets each on one line and places it.

use std::sync::Arc;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    Abs, BODY, Color, ElementKind, GridLevel, LineCap, LineJoin, Location, Name, QualifiedName,
    Scalar, Value,
};
use folio_draw::{HeadKind, Side, SymbolKind};
use folio_syntax::Span;

use super::{Builder, Collector, TextSource, is_builtin};
use crate::diag::{self, Diagnostic};
use crate::eval::{self, Content, Element};
use crate::locate::Origin;
use crate::locate::StyledChildren;
use crate::style::{
    Backdrop, BoxGeometry, BoxLen, BoxPoint, Child, ComputedStyle, LabelText, NodeName, Properties,
    StyledNode, TemplateDrawing, content_elements, styled_children,
};

/// The width of a generated drawing, such as a plot, that `width` does not
/// set, in centimetres; its height is two thirds of it unless `height` sets
/// it.
pub(crate) const GENERATED_WIDTH_CM: f64 = 8.0;

/// The most ticks one axis has; more are left out with a warning.
const MAX_TICKS: usize = 200;

/// The most minor ticks one axis has: ten to each of a hundred squares of
/// graph paper.
const MAX_MINOR_TICKS: usize = 1000;

/// Where the primitives of a body take their palette colour from (SPEC
/// §9.2).
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
enum Place {
    /// Each its place among its siblings.
    Sibling,
    /// All the place of the element that holds them.
    At(usize),
    /// None: they take no colour of the palette.
    Off,
}

/// The places a drawing's children have taken: primitives among their
/// siblings, and a generated drawing's children by their element.
#[derive(Debug, Default)]
struct Counts {
    /// The primitives so far.
    nth: usize,
    /// How many of each component element came before.
    of_name: Vec<(QualifiedName, usize)>,
}

impl Counts {
    /// The place of the next element named `name` among those so far.
    fn of(&mut self, name: &QualifiedName) -> usize {
        match self.of_name.iter_mut().find(|(n, _)| n == name) {
            Some((_, count)) => {
                *count += 1;
                *count - 1
            }
            None => {
                self.of_name.push((name.clone(), 1));
                0
            }
        }
    }
}

/// What a state of an animation is, as its box is shared (SPEC §10.3).
enum State<'s> {
    /// One `#draw` alone, with its node.
    Drawing(&'s Element, &'s StyledNode),
    /// One `#draw` alone, which the build leaves out.
    Absent,
    /// Anything else.
    Other,
}

/// Whether an element is content for some variants.
fn is_variant_block(element: &Element) -> bool {
    is_builtin(&element.name, "in-variant") || is_builtin(&element.name, "except-variant")
}

/// Counts the places the primitives and the component's children in
/// `body` take, which a step leaves out, as [`Collector::draw_children`]
/// would count them.
fn count_absent(body: &Content, within: Option<&Element>, counts: &mut Counts) {
    for child in content_elements(body) {
        if eval::is_wrapper(child) {
            if !is_variant_block(child)
                && let Some(eval::Value::Content(inner)) = child.field(BODY)
            {
                count_absent(inner, within, counts);
            }
            continue;
        }
        match within {
            Some(owner) if is_own(owner, child) => {
                counts.of(&child.name);
            }
            _ if eval::is_graphic_primitive(&child.name) => counts.nth += 1,
            _ => {}
        }
    }
}

/// Whether `child` is an element of the component that made `owner`.
fn is_own(owner: &Element, child: &Element) -> bool {
    child.name.namespace.is_some() && child.name.namespace == owner.name.namespace
}

/// The states of an animation with sampled frames, as the text stage hands
/// them to the drawing that shows its final state (SPEC §10.3): that
/// drawing's location, the other states as drawings in the order sampled
/// (`None` for one that draws nothing), and the step its `start` names.
pub(super) type ShownStates = (Location, EcoVec<Option<Arc<TextDrawing>>>, Option<u32>);

/// A drawing, as layout reads it (SPEC §9.1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct TextDrawing {
    /// The length of a unit of `x`: the `draw` element's `unit`.
    pub unit: Abs,
    /// The width its geometry spans, where `width` asks for one: its unit
    /// is scaled to it (SPEC §9.2).
    pub width: Option<Abs>,
    /// The height its geometry spans, where `height` asks for one.
    pub height: Option<Abs>,
    /// The part of its line's width its geometry spans, where `width` is a
    /// ratio or a number of line widths (D-1141-1): layout sets `width` to
    /// it, as it sizes an image so (SPEC §7.2, §9.2).
    pub fraction: Option<LineFraction>,
    /// The ratio of its `y` unit to its `x` unit: `aspect`, 1 by default.
    pub aspect: Scalar,
    /// Two opposite corners of a rectangle its box holds and `width` and
    /// `height` size with its geometry (`Graphic::extent`, SPEC §3.2).
    pub extent: Option<(DrawPoint, DrawPoint)>,
    /// Its primitives, in the order they are drawn: document order, with
    /// those a generator drew on top ([`DrawItem::on_top`]) after the
    /// others and those of legends ([`DrawItem::legend`]) last. Groups are
    /// flattened.
    pub items: EcoVec<DrawItem>,
    /// Its `alt` text, the description PDF/UA-1 asks for (SPEC §9.4).
    pub alt: Option<EcoString>,
    /// Whether a render template drew it (SPEC §5.3): it is decoration of
    /// its element, as a template's rules are, so writers that tag output
    /// by meaning make it an artifact rather than a figure.
    pub decorative: bool,
    /// Whether Office files get it as editable shapes (`export-as:
    /// native`, SPEC §9.4) rather than a picture.
    pub native: bool,
    /// The other sampled states of the animation it is a state of (SPEC
    /// §10.3), each a drawing: layout gives it the box of the union of
    /// theirs and its own, so that a slide keeps one layout whichever
    /// state it shows. Empty for a drawing that is no such state.
    pub states: EcoVec<Arc<TextDrawing>>,
    /// For an animation's shown state with [`Self::states`], the step its
    /// `start` names (`on-step(n)`); `None` for any other start, which the
    /// step pages of PDF count from the first step that shows it (SPEC
    /// §10.3).
    pub start: Option<u32>,
}

impl TextDrawing {
    /// Whether some of its primitives are shown in some of the states of a
    /// dynamic element only (SPEC §10.5).
    pub(crate) fn follows_states(&self) -> bool {
        self.items.iter().any(|item| !item.states.is_empty())
    }
}

/// A drawing's `width` as a part of its line's width (D-1141-1), which
/// layout resolves where it knows the line.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
pub struct LineFraction {
    /// The part of the line's width.
    pub of_line: Scalar,
    /// The height, as a part of that width, where neither `height` nor the
    /// geometry gives it: two thirds for a generated drawing.
    pub height: Option<Scalar>,
}

/// A template's backdrop for a block (SPEC §5.3): primitives whose points
/// are in the block's border box, with their looks resolved, which layout
/// fits to each slice of the block and draws behind its content.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct TextBackdrop {
    /// Its primitives, in drawing order.
    pub items: EcoVec<BackdropItem>,
    /// Whether a block broken across pages fits it to the box its slices
    /// make when set one above another, each slice drawing its part cut
    /// at the break lines (`backdrop-break: slice`); else each slice draws
    /// it whole, fitted to its own border box (`clone`).
    pub slice: bool,
}

impl TextBackdrop {
    /// The block's own grid (`background-grid`), which is drawn below its
    /// borders, and what its template draws, above them; `None` for a part
    /// it does not have.
    pub fn layers(&self) -> (Option<Self>, Option<Self>) {
        let layer = |grid: bool| {
            let items: EcoVec<_> = self
                .items
                .iter()
                .filter(|item| matches!(item.geometry, BoxGeometry::Grid) == grid)
                .cloned()
                .collect();
            (!items.is_empty()).then_some(Self {
                items,
                slice: self.slice,
            })
        };
        (layer(true), layer(false))
    }
}

/// A primitive of a backdrop.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct BackdropItem {
    /// Its geometry in the border box: ratios of the box and lengths, `y`
    /// up from its foot.
    pub geometry: BoxGeometry<Abs>,
    /// How it looks.
    pub look: Look,
    /// The levels of a [`BoxGeometry::Grid`], finest first.
    pub levels: EcoVec<DrawGridLevel>,
    /// Its primitive in the template.
    pub span: Span,
    /// The element whose block it decorates: its shapes are that
    /// element's, which the variant shows or hides with it (SPEC §6.4).
    pub location: Location,
    /// Its element's name: `shape`, `path` or `arrow`.
    pub element: QualifiedName,
    /// Its classes.
    pub classes: EcoVec<EcoString>,
}

/// A primitive of a drawing, with its look.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct DrawItem {
    /// What it is and where.
    pub kind: DrawKind,
    /// How it looks.
    pub look: Look,
    /// Its label, where it has one.
    pub label: Option<DrawLabel>,
    /// Its element.
    pub span: Span,
    /// Its element instance.
    pub location: Location,
    /// Its element's name: `arrow`, `shape` ..
    pub element: QualifiedName,
    /// Its classes, as `class:` gives them.
    pub classes: EcoVec<EcoString>,
    /// The groups that hold it, outermost first: `group` elements and the
    /// elements of a generated drawing's component that hold primitives
    /// (a series, a gridline), by location.
    pub groups: EcoVec<Location>,
    /// Whether a variant hides it (`hidden`, `space`): it draws
    /// nothing and has no label, but keeps its place in the drawing's size
    /// (SPEC §6.3).
    pub hidden: bool,
    /// The legend it stands in and its entry there, where a group with
    /// `legend: true` holds it (SPEC §9.3): layout sets it in the legend's
    /// block, not at its own geometry.
    pub legend: Option<LegendSlot>,
    /// The states of its dynamic element it is shown in (SPEC §10.5), by
    /// name, those of a view as one name; empty for all of them.
    pub states: EcoVec<EcoString>,
    /// Whether the state the drawing shows is none of [`Self::states`], or
    /// its generator holds it back (`GraphicItem::held_back`): it draws nothing, but the drawing has room for it and its label, so
    /// that a change of state moves nothing.
    pub held_back: bool,
    /// Its place in the palette (`:nth`), if it takes a colour of it.
    pub nth: Option<usize>,
    /// Whether its generator draws it over the drawing's other primitives
    /// (`GraphicItem::on_top`, SPEC §3.2).
    pub on_top: bool,
    /// Its place in the order the generator draws its primitives in
    /// (`GraphicItem::order`), 0 where it gives none.
    pub order: Scalar,
    /// How much lighter or darker its fill is than its look's
    /// (`GraphicItem::tone`), from -1 to 1.
    pub tone: Scalar,
    /// The way its label stands from its point (`GraphicItem::towards`), `y`
    /// up.
    pub towards: Option<DrawPoint>,
    /// Whether that point is marked with a symbol as large as its look's,
    /// which the label clears (`GraphicItem::marked`).
    pub marked: bool,
}

/// How a generated primitive is placed among the others, as its element says
/// it: what a view or a time of an animation changes beside its geometry.
#[derive(Debug, Copy, Clone, PartialEq)]
pub(crate) struct Placing {
    order: Scalar,
    tone: Scalar,
    marked: bool,
    towards: Option<(Scalar, Scalar)>,
    held_back: bool,
}

impl Placing {
    /// That of a primitive's element.
    pub(crate) fn of(element: &Element) -> Self {
        let number = |field| element.field(field).and_then(eval_number).unwrap_or(0.0);
        Self {
            order: Scalar::new(number(eval::DRAWN_ORDER)),
            tone: Scalar::new(number(eval::DRAWN_TONE).clamp(-1.0, 1.0)),
            marked: element.field(eval::DRAWN_MARKED).is_some(),
            towards: match element.field(eval::DRAWN_TOWARDS) {
                Some(eval::Value::Array(way)) => match way.as_slice() {
                    [x, y] => eval_number(x)
                        .zip(eval_number(y))
                        .map(|(x, y)| (Scalar::new(x), Scalar::new(y))),
                    _ => None,
                },
                _ => None,
            },
            held_back: matches!(
                element.field(eval::HELD_BACK),
                Some(eval::Value::Bool(true))
            ),
        }
    }
}

impl DrawItem {
    /// Places a generated primitive as its element says it.
    pub(crate) fn place(&mut self, placing: Placing) {
        self.order = placing.order;
        self.tone = placing.tone;
        self.marked = placing.marked;
        self.towards = placing.towards;
        self.held_back = placing.held_back;
    }
}

/// Sorts a drawing's primitives into the order they are drawn in: what the
/// generator draws on top after the rest, and legends over both, so that no
/// line or point crosses a legend's text where it has to stand on them;
/// each in the order its generator gives it, else as written.
pub(crate) fn in_drawing_order(items: &mut [DrawItem]) {
    items.sort_by(|a, b| {
        let layer = |item: &DrawItem| (item.legend.is_some(), item.on_top);
        let order = |item: &DrawItem| item.order.get();
        layer(a)
            .cmp(&layer(b))
            .then_with(|| order(a).total_cmp(&order(b)))
    });
}

/// A primitive's place in a legend.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct LegendSlot {
    /// The legend.
    pub legend: Arc<DrawLegend>,
    /// Its entry, counted from 0 in the legend's order: the legend's
    /// child that holds it.
    pub entry: usize,
}

/// A legend (SPEC §9.3): a group with `legend: true`, whose entries layout
/// sets as a block in a corner of the drawing.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct DrawLegend {
    /// The group's element.
    pub span: Span,
    /// The group's instance.
    pub location: Location,
    /// The groups that hold it, outermost first.
    pub groups: EcoVec<Location>,
    /// How its frame looks: the group's own line and fill.
    pub frame: Look,
    /// Its padding, inside the frame: the group's `padding`.
    pub padding: crate::layout::Sides<Abs>,
    /// The corner it stands in: `legend-position`, `None` for `auto`.
    pub position: Option<LegendCorner>,
    /// Whether a variant hides it.
    pub hidden: bool,
}

/// A corner of a drawing, as `legend-position` names it.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum LegendCorner {
    /// The top-left corner.
    TopLeft,
    /// The top-right corner.
    TopRight,
    /// The bottom-left corner.
    BottomLeft,
    /// The bottom-right corner.
    BottomRight,
}

/// A point of a drawing, in its units.
pub type DrawPoint = (Scalar, Scalar);

/// What a primitive is, in the drawing's units.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum DrawKind {
    /// A shape: `rect`, `circle`, `ellipse`, `polygon` or `polyline`.
    Shape {
        /// Its geometry.
        geometry: EcoString,
        /// Its points.
        points: EcoVec<DrawPoint>,
        /// Its radii along `x` and `y`, for a circle or an ellipse.
        radii: DrawPoint,
    },
    /// A line through points.
    Path {
        /// The points.
        points: EcoVec<DrawPoint>,
        /// Whether it returns to its first point.
        closed: bool,
        /// Whether it is smooth.
        smooth: bool,
    },
    /// Straight lines through several rows of points
    /// (`Primitive::Contours`, SPEC §3.2).
    Contours {
        /// The points of every row, one row after another.
        points: EcoVec<DrawPoint>,
        /// How many points each row has.
        rows: EcoVec<usize>,
        /// Whether the rows are closed outlines, filled together, rather
        /// than lines.
        closed: bool,
        /// Whether the first row has the line's tail and the last its head.
        ends: (bool, bool),
    },
    /// An arrow through points.
    Arrow {
        /// The points.
        points: EcoVec<DrawPoint>,
    },
    /// Text at a point: its label is its body.
    Label {
        /// The point.
        at: DrawPoint,
    },
    /// An axis.
    Axis {
        /// Its two ends.
        points: EcoVec<DrawPoint>,
        /// The values at its ends.
        range: DrawPoint,
        /// Its ticks: the value of each, and the paragraph of its number.
        ticks: EcoVec<(Scalar, Option<usize>)>,
        /// The values of its minor ticks, which have no numbers.
        minor: EcoVec<Scalar>,
        /// How its ticks look: the style of its part `tick`; `None` where
        /// that part shows nothing (`display: none`, `hidden` or
        /// `space`), so its ticks have no marks, only their numbers.
        tick: Option<Box<Look>>,
        /// How far its ticks reach on each side of it: the `tick-length` of
        /// its part `tick`, whether or not that part draws them, which
        /// places their numbers.
        reach: Abs,
        /// How its minor ticks look: the style of its part `minor-tick`;
        /// `None` where it shows nothing, as it does by default, or the
        /// axis has no minor ticks.
        minor_tick: Option<Box<Look>>,
    },
    /// Graph paper.
    GridPaper {
        /// Two opposite corners; its lines are counted from the first.
        points: EcoVec<DrawPoint>,
        /// Its levels, finest first.
        levels: EcoVec<DrawGridLevel>,
        /// Whether it fills the box between its corners, as a block's
        /// background does, rather than being whole squares.
        fill: bool,
    },
}

/// A level of graph paper (SPEC §9.2).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct DrawGridLevel {
    /// How far apart its lines are on the page.
    pub spacing: Abs,
    /// How its lines look.
    pub look: Look,
}

/// A primitive's label.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct DrawLabel {
    /// Its paragraph, as an index into the build's paragraphs: in no
    /// block, so that only the drawing draws it.
    pub paragraph: usize,
    /// Where along its primitive it stands: `label-position`.
    pub position: LabelAt,
    /// The side it prefers: the property `label-side`, else its
    /// primitive's field `label-side`; `None` for `auto`.
    pub side: Option<Side>,
    /// How far it stands from its anchor: `label-gap`.
    pub gap: Abs,
}

/// Where along a primitive its label stands.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum LabelAt {
    /// Where the primitive's kind puts it.
    Auto,
    /// At a fraction of the primitive's length.
    Along(Scalar),
}

/// How a primitive looks: its graphic properties resolved (SPEC §9.2).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Look {
    /// The colour and width of its line; `None` for no line.
    pub stroke: Option<(Color, Abs)>,
    /// Its colour, faded by its opacity, whether or not it has a line:
    /// what its symbols are drawn in where no fill is set.
    pub color: Color,
    /// Dash and gap lengths; empty for a solid line.
    pub dash: EcoVec<Abs>,
    /// The shape of open ends.
    pub cap: LineCap,
    /// The shape of corners.
    pub join: LineJoin,
    /// The fill of a closed outline.
    pub fill: Option<Color>,
    /// Hatching across a closed outline: the angle of its lines in
    /// radians, the distance between them, and their colour, which is the
    /// line's whether or not the outline is drawn.
    pub hatch: Option<(Scalar, Abs, Color)>,
    /// The symbol at each point of a path.
    pub symbol: Option<SymbolKind>,
    /// How large symbols are.
    pub symbol_size: Abs,
    /// The head at the end of a line.
    pub head: HeadSpec,
    /// The tail at its start.
    pub tail: HeadSpec,
    /// How far a tick reaches on each side of its axis: `tick-length`,
    /// read on an axis's parts `tick` and `minor-tick`.
    pub tick_length: Abs,
    /// Whether labels and legends keep clear of its lines
    /// (`label-avoid`).
    pub avoid: bool,
}

impl Look {
    /// A look that draws nothing, for one built from its line alone.
    const PLAIN: Self = Self {
        stroke: None,
        color: Color::BLACK,
        dash: EcoVec::new(),
        cap: LineCap::Butt,
        join: LineJoin::Miter,
        fill: None,
        hatch: None,
        symbol: None,
        symbol_size: Abs::pt(4.0),
        head: HeadSpec::None,
        tail: HeadSpec::None,
        tick_length: Abs::pt(0.0),
        avoid: true,
    };
}

/// The line of a level of a `background-grid` that gives none of its own:
/// what the base stylesheet gives `grid-paper`.
const GRID_LINE: (Color, Abs) = (Color::rgb(0xb0, 0xb0, 0xb0), Abs::pt(0.3));

/// A head or tail as a style asks for it.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum HeadSpec {
    /// The kind's own: a stealth head on an arrow, none elsewhere; of
    /// the size `head-size` gives, where it gives one.
    Auto(Option<Abs>),
    /// None.
    None,
    /// A head of a kind, and of a size where it is given.
    Kind(HeadKind, Option<Abs>),
}

/// What a generated drawing's walk records of its instance's children
/// (SPEC §3.2, #1255): each child it visits, and each primitive drawn from
/// a child, which takes that child's style where it stands outside it,
/// such as a legend's sample in a group.
#[derive(Default)]
pub(super) struct DrawnFrom {
    /// Each child visited: its instance, its style, its place in the
    /// palette and whether a variant hides it.
    children: Vec<(Location, ComputedStyle, Option<usize>, bool)>,
    /// Each primitive a generator's group drew from a child, by its index
    /// among the drawing's primitives, with its element and the child's
    /// instance as [`eval::DRAWN_FROM`] gives it.
    items: Vec<(usize, Element, eval::Value)>,
}

impl Collector<'_> {
    /// Collects a `draw` element: a paragraph of the element whose one
    /// object is the drawing.
    pub(super) fn drawing(&mut self, element: &Element, node: &StyledNode) {
        // The other states of an animation it is the shown state of.
        let (states, start) = match self.states.take() {
            Some((location, states, start)) if location == element.location => (states, start),
            other => {
                self.states = other;
                (EcoVec::new(), None)
            }
        };
        // A drawing that `hidden` or `space` leaves out draws
        // nothing where it stands, not even its description: its space is
        // measured from the drawing as the variant would show it (SPEC
        // §6.3, §6.4).
        if self.left_out(element.location) {
            return;
        }
        let mut drawing = self.drawing_of(element, node);
        self.picture_points(element, node);
        // A state that draws nothing keeps its place among the states, as
        // a drawing of no primitives, so that each frame shows the state
        // sampled for it.
        let mut nothing: Option<Arc<TextDrawing>> = None;
        drawing.states = states
            .into_iter()
            .map(|state| {
                state.unwrap_or_else(|| {
                    nothing
                        .get_or_insert_with(|| {
                            Arc::new(TextDrawing {
                                items: EcoVec::new(),
                                alt: None,
                                ..drawing.clone()
                            })
                        })
                        .clone()
                })
            })
            .collect();
        drawing.start = start;
        let style = &node.style;
        let mut builder = self.builder();
        builder.object_with(style, element, node.location, None, None);
        if let Some(object) = builder.objects.last_mut() {
            object.drawing = Some(Arc::new(drawing));
        }
        self.finish(builder, style, element);
    }

    /// The location of the drawing that the animation `element`, whose
    /// node is `node`, shows, with its other states as drawings, in the
    /// order they were sampled (`None` for one that draws nothing), and the
    /// step its `start` names, where its
    /// stylesheets ask for frames (SPEC §10.3). `None` where it has none,
    /// or where the build leaves its drawing out, or where a state is not
    /// one drawing alone, which is warned of, as its states then keep
    /// boxes of their own.
    pub(super) fn animation_states(
        &mut self,
        element: &Element,
        node: &StyledNode,
    ) -> Option<ShownStates> {
        let aside = self
            .animations
            .iter()
            .find(|states| states.location == element.location)?;
        let mut shown = None;
        let mut drawings = Vec::new();
        let mut alone = true;
        match self.state_drawing(element, node) {
            State::Drawing(drawing, _) => shown = Some(drawing.location),
            // Nothing of it is shown, so it has no box to share.
            State::Absent => return None,
            State::Other => alone = false,
        }
        if alone {
            for (state, state_node) in &aside.states {
                match self.state_drawing(state, state_node) {
                    State::Drawing(drawing, drawing_node) => {
                        drawings.push(Some((drawing, drawing_node)));
                    }
                    State::Absent => drawings.push(None),
                    State::Other => {
                        alone = false;
                        break;
                    }
                }
            }
        }
        if !alone {
            if self
                .reported
                .insert(eco_format!("animation-states:{:?}", element.span))
            {
                diag::report(
                    self.db,
                    Diagnostic::warning(
                        element.span,
                        "the states of this animation are not each one drawing, so each keeps \
                         a box of its own and what is around it may move from frame to frame",
                    )
                    .with_hint("make the animation's function return one `#draw` alone"),
                );
            }
            return None;
        }
        let drawings = drawings
            .into_iter()
            .map(|state| {
                state.map(|(drawing, drawing_node)| {
                    let outer = std::mem::replace(&mut self.in_state, true);
                    let drawn = Arc::new(self.drawing_of(drawing, drawing_node));
                    self.in_state = outer;
                    drawn
                })
            })
            .collect();
        Some((shown?, drawings, eval::start_step(element)))
    }

    /// The drawing that a state of an animation, the animation `state`
    /// with the state as its body and its node, is alone, if it is one
    /// alone: its only element a `#draw`, with nothing but spaces beside
    /// it.
    fn state_drawing<'s>(&self, state: &'s Element, node: &'s StyledNode) -> State<'s> {
        let Some(eval::Value::Content(body)) = state.field(BODY) else {
            return State::Other;
        };
        let mut found = None;
        for item in body.nodes() {
            match item {
                eval::Node::Space(_) | eval::Node::Parbreak(_) => {}
                eval::Node::Element(e) if found.is_none() => found = Some(e),
                _ => return State::Other,
            }
        }
        // Nothing, as where Select left the drawing out of a sampled state.
        let Some(drawing) = found else {
            return State::Absent;
        };
        // What a generator draws in a sampled state is not drawn, so only
        // a `#draw` shares its box.
        if !is_builtin(&drawing.name, "draw") {
            return State::Other;
        }
        let mut kids = StyledChildren::new(node);
        match kids.element(drawing) {
            Some(drawing_node) => State::Drawing(drawing, drawing_node),
            // Left out of the build, by `display: none` or a step.
            None => State::Absent,
        }
    }

    /// The drawing of a `draw` element or one a component generates: its
    /// primitives with what their computed styles ask for, its labels as
    /// paragraphs of the build in no block.
    fn drawing_of(&mut self, element: &Element, node: &StyledNode) -> TextDrawing {
        let mut items = Vec::new();
        if let Some(eval::Value::Content(body)) = element.field(BODY) {
            let mut kids = StyledChildren::new(node);
            let (place, within) = if self.is_generated(&element.name) {
                (Place::Off, Some(element))
            } else {
                (Place::Sibling, None)
            };
            let outer = std::mem::take(&mut self.drawn_from);
            self.draw_children(
                body,
                &mut kids,
                &mut items,
                place,
                false,
                within,
                &mut Counts::default(),
                &EcoVec::new(),
                None,
            );
            let drawn = std::mem::replace(&mut self.drawn_from, outer);
            if within.is_some() && !drawn.items.is_empty() {
                items = self.drawn_from_children(items, drawn);
            }
            in_drawing_order(&mut items);
        }
        let style = &node.style;
        let unit = match element.field("unit") {
            Some(eval::Value::Length(length)) => {
                length.at(self.length(style, "font-size"), style.root_size())
            }
            _ => Abs::cm(1.0),
        };
        let size = |this: &Self, name: &str| match this.value(style, name) {
            Some(Value::Length(l)) if *l > Abs::zero() => Some(*l),
            _ => None,
        };
        // A length, or as an image's: a ratio or a number of line widths,
        // which layout resolves against the drawing's line (D-1141-1).
        let mut of_line = None;
        let width = match self.value(style, "width") {
            Some(Value::Length(l)) if *l > Abs::zero() => Some(*l),
            // As wide as its geometry and labels make it, as an image is
            // as wide as its pixels (D-1632-1).
            Some(Value::Auto) | None => None,
            Some(Value::Keyword(k)) if k.as_str() == "fit-content" => None,
            Some(Value::Ratio(r)) if r.get() > 0.0 => {
                of_line = Some(Scalar::new(r.get()));
                None
            }
            Some(value) if number(value).is_some_and(|n| n > 0.0) => {
                of_line = number(value).map(Scalar::new);
                None
            }
            Some(Value::Length(_) | Value::Ratio(_)) => {
                self.draw_warning(
                    element.span,
                    "a drawing's `width` must be above 0, so this one has no effect".into(),
                );
                None
            }
            Some(value) if number(value).is_some() => {
                self.draw_warning(
                    element.span,
                    "a drawing's `width` must be above 0, so this one has no effect".into(),
                );
                None
            }
            Some(_) => {
                self.draw_warning(
                    element.span,
                    "a drawing's `width` is a length, a ratio or a number of line widths, so \
                     this one has no effect"
                        .into(),
                );
                None
            }
        };
        let mut height = size(self, "height");
        let generated = self.is_generated(&element.name);
        // A generated drawing, such as a plot, has a size of its own: its
        // geometry is in the units of its data (SPEC §13.3), two thirds as
        // tall as it is wide unless `height` says otherwise, or as its
        // geometry makes it where the generator draws to scale.
        let to_scale = generated && self.to_scale(&element.name);
        let fraction = of_line.map(|of_line| LineFraction {
            of_line,
            height: (generated && !to_scale && height.is_none()).then(|| Scalar::new(2.0 / 3.0)),
        });
        let width = if to_scale && fraction.is_none() && width.is_none() && height.is_some() {
            // `height` alone sizes one that keeps its shape.
            None
        } else if generated && fraction.is_none() {
            let width = width.unwrap_or(Abs::cm(GENERATED_WIDTH_CM));
            if !to_scale {
                height = Some(height.unwrap_or(width * (2.0 / 3.0)));
            }
            Some(width)
        } else {
            width
        };
        let aspect = match self.value(style, "aspect").and_then(number) {
            Some(a) if a > 0.0 && a.is_finite() => Scalar::new(a),
            Some(_) => {
                self.draw_warning(
                    element.span,
                    "`aspect` is the ratio of a drawing's `y` unit to its `x` unit and must \
                     be above 0"
                        .into(),
                );
                Scalar::new(1.0)
            }
            None => Scalar::new(1.0),
        };
        // A generated drawing with a scale of its own is not sized by
        // `width`, `height` or `aspect` (SPEC §9.2).
        let scale = match element.field(eval::DRAWN_UNIT) {
            Some(eval::Value::Array(units)) => match units.as_slice() {
                [eval::Value::Length(x), eval::Value::Length(y)] => Some((x.abs, y.abs)),
                _ => None,
            },
            _ => None,
        };
        let (unit, width, height, fraction, aspect) = match scale {
            Some((x, y)) => (x, None, None, None, Scalar::new(y.to_pt() / x.to_pt())),
            None => (unit, width, height, fraction, aspect),
        };
        let extent = match points(element, eval::DRAWN_EXTENT).as_slice() {
            [a, b] => Some((*a, *b)),
            _ => None,
        };
        // A line in pieces is no shape of Office's.
        let whole = !items
            .iter()
            .any(|item| matches!(item.kind, DrawKind::Contours { .. }));
        TextDrawing {
            unit,
            width,
            height,
            fraction,
            aspect,
            extent,
            items: items.into_iter().collect(),
            alt: match element.field("alt") {
                Some(eval::Value::Str(alt)) => Some(alt.clone()),
                _ => None,
            },
            decorative: false,
            native: self.native(style) && whole,
            states: EcoVec::new(),
            start: None,
        }
    }

    /// Whether a drawing's style asks for editable shapes in Office files
    /// (`export-as: native`, SPEC §9.4).
    fn native(&self, style: &ComputedStyle) -> bool {
        matches!(
            self.value(style, "export-as"),
            Some(Value::Keyword(k)) if k.as_str() == "native"
        )
    }

    /// Collects a drawing of a render template (SPEC §5.3) for `element`
    /// as an object of the line `out` builds: its primitives drawn as a
    /// drawing in content draws them, each with the style the template's
    /// expansion gave it, on the line's baseline (D-887-3).
    pub(super) fn template_drawing(
        &mut self,
        element: &Element,
        drawing: &TemplateDrawing,
        out: &mut Builder,
    ) {
        let mut items = Vec::new();
        for drawn in &drawing.items {
            let name = QualifiedName::unqualified(drawn.name.clone());
            let mut fields = drawn.fields.clone();
            let mut children = EcoVec::new();
            // Its label's text as content: a `label` primitive's body, or
            // any other's `label` with the style of its part (SPEC §5.3,
            // §9.3, D-960-1).
            // The element's number or marker, which Resolve gave, is set
            // here: the Style stage drew the label before numbers were
            // counted (D-1644-1). An element without one draws no label.
            let label = drawn.label.as_ref().and_then(|(text, style)| {
                let text = match text {
                    LabelText::Text(text) => text.clone(),
                    LabelText::Number => self.counter_text(element)?,
                    LabelText::Marker => self
                        .resolution
                        .marker(element.location)?
                        .text
                        .trim_end_matches(['\u{a0}', ' '])
                        .into(),
                };
                Some((text, style))
            });
            if let Some((text, style)) = label {
                let content = Content::node(eval::Node::Text {
                    text,
                    span: drawn.span,
                });
                if drawn.name.as_str() == "label" {
                    fields.insert(BODY.into(), eval::Value::Content(content));
                } else {
                    fields.insert("label".into(), eval::Value::Content(content));
                    children.push(StyledNode {
                        name: NodeName::Part(Name::new("label").expect("an identifier")),
                        span: drawn.span,
                        location: element.location,
                        style: style.clone(),
                        children: EcoVec::new(),
                        template: None,
                        trailer: None,
                    });
                }
            }
            let primitive = Element {
                name: name.clone(),
                kind: ElementKind::Block,
                fields,
                label: None,
                span: drawn.span,
                // What it draws is its element's, which the variant shows
                // or hides with it (SPEC §6.4).
                location: element.location,
                origin: Origin::ROOT,
            };
            let node = StyledNode {
                name: NodeName::Element(name),
                span: drawn.span,
                location: element.location,
                style: drawn.style.clone(),
                children,
                template: None,
                trailer: None,
            };
            if let Some(item) =
                self.draw_item(&primitive, &node, Some(drawn.nth), false, &EcoVec::new())
            {
                items.push(item);
            }
        }
        let drawing_object = TextDrawing {
            unit: drawing.unit,
            width: None,
            height: None,
            fraction: None,
            aspect: Scalar::new(1.0),
            extent: None,
            items: items.into_iter().collect(),
            alt: None,
            decorative: true,
            native: drawing.native,
            states: EcoVec::new(),
            start: None,
        };
        // Layout keys drawings by location: each of an element's drawings
        // takes one of its own, made from its first primitive's span.
        let location = crate::locate::derived(element.location, drawing.span.into_raw().get());
        out.object_with(&drawing.style, element, location, None, None);
        if let Some(object) = out.objects.last_mut() {
            object.drawing = Some(Arc::new(drawing_object));
        }
    }

    /// Records the backdrop of `element`'s block (SPEC §5.3): each
    /// primitive with its look resolved from the style its template's
    /// expansion gave it, and how a block broken across pages draws it
    /// (`backdrop-break`).
    pub(super) fn backdrop(
        &mut self,
        element: &Element,
        style: &ComputedStyle,
        backdrop: &Backdrop,
    ) {
        let mut items = EcoVec::new();
        for drawn in &backdrop.items {
            let name = QualifiedName::unqualified(drawn.name.clone());
            let primitive = Element {
                name: name.clone(),
                kind: ElementKind::Block,
                fields: eval::Dict::new(),
                label: None,
                span: drawn.span,
                location: element.location,
                origin: Origin::ROOT,
            };
            let look = self.look(&primitive, &drawn.style, Some(drawn.nth));
            items.push(BackdropItem {
                geometry: drawn.geometry.clone(),
                look,
                levels: EcoVec::new(),
                span: drawn.span,
                location: element.location,
                element: name,
                classes: drawn.classes.clone(),
            });
        }
        if items.is_empty() {
            return;
        }
        // Layout leaves out a primitive that reaches further around its box
        // than a page's largest side allows; say so where it is far out.
        if let Some(far) = items.iter().find(|item| reaches_far(&item.geometry)) {
            self.report_once(
                "backdrop-far".into(),
                Diagnostic::warning(
                    far.span,
                    "this backdrop primitive reaches far outside its box, and is left out \
                     where it would make the drawing more than 14400pt across",
                )
                .with_hint("keep a backdrop's ratios between -100% and 200% of its box"),
            );
        }
        let slice = !matches!(
            self.value(style, "backdrop-break"),
            Some(Value::Keyword(k)) if k.as_str() == "clone"
        );
        // The element's own block, which the caller has just opened.
        if let Some(block) = self.blocks.last_mut() {
            // The block's own grid is drawn below its template's backdrop,
            // as its background is.
            if let Some(grid) = &block.backdrop {
                items = grid.items.iter().cloned().chain(items).collect();
            }
            block.backdrop = Some(Arc::new(TextBackdrop { items, slice }));
        }
    }

    /// The grid a block's `background-grid` fills its box with (SPEC §7.2),
    /// as a backdrop of that one item, which a template's joins.
    pub(super) fn background_grid(
        &mut self,
        element: &Element,
        style: &ComputedStyle,
    ) -> Option<Arc<TextBackdrop>> {
        let levels = self.levels(element, style, "background-grid");
        // A hidden block keeps its room and draws nothing (SPEC §6.3).
        let hidden = matches!(
            self.value(style, "display"),
            Some(Value::Keyword(k)) if k.as_str() == "hidden"
        );
        if levels.is_empty() || hidden {
            return None;
        }
        // Its levels give their lines; no property of drawings reaches it.
        let line = |level: &GridLevel| {
            let width = level.width.unwrap_or(GRID_LINE.1);
            let mut cap = LineCap::Butt;
            let dash = level
                .dash
                .as_ref()
                .map(|dash| dash_pattern(dash, width, &mut cap))
                .unwrap_or_default();
            DrawGridLevel {
                spacing: level.spacing,
                look: Look {
                    stroke: Some((level.color.unwrap_or(GRID_LINE.0), width)),
                    cap,
                    dash,
                    ..Look::PLAIN
                },
            }
        };
        let slice = !matches!(
            self.value(style, "backdrop-break"),
            Some(Value::Keyword(k)) if k.as_str() == "clone"
        );
        Some(Arc::new(TextBackdrop {
            items: EcoVec::from([BackdropItem {
                geometry: BoxGeometry::Grid,
                look: Look::PLAIN,
                levels: levels.iter().map(line).collect(),
                span: element.span,
                location: element.location,
                element: QualifiedName::unqualified(Name::new("grid-paper").expect("a name")),
                classes: EcoVec::new(),
            }]),
            slice,
        }))
    }

    /// The levels a property of grids lists. The style stage checked it as
    /// declared (`style::value::check_property`); lengths in `em` may still
    /// be out of order at the element's font size, a warning.
    fn levels(
        &mut self,
        element: &Element,
        style: &ComputedStyle,
        property: &str,
    ) -> EcoVec<GridLevel> {
        let Some(value) = self.value(style, property) else {
            return EcoVec::new();
        };
        match GridLevel::list(value) {
            Ok(levels) => levels,
            Err(why) => {
                self.draw_warning(
                    element.span,
                    eco_format!(
                        "at this element's font size, its `{property}` is no grid, so none is \
                         drawn: {why}"
                    ),
                );
                EcoVec::new()
            }
        }
    }

    /// The shape `line-cap` gives open ends.
    fn line_cap(&self, style: &ComputedStyle) -> LineCap {
        line_cap(self.value(style, "line-cap"))
    }

    /// The levels of a primitive's graph paper: its `grid-levels`, each
    /// line's width, colour and dash style those of the primitive's own
    /// line where the level gives none; none where it draws no line.
    fn grid_levels(
        &mut self,
        element: &Element,
        style: &ComputedStyle,
        look: &Look,
    ) -> EcoVec<DrawGridLevel> {
        let levels = self.levels(element, style, "grid-levels");
        let Some((color, width)) = look.stroke else {
            return EcoVec::new();
        };
        let opacity = match self.value(style, "opacity") {
            Some(value) => opacity(value),
            None => 1.0,
        };
        // The dash style by name, whose pattern each level's own width
        // makes; `None` for the lengths `dash` lists, which all keep.
        let word = match self.value(style, "dash") {
            Some(Value::Keyword(k)) => Some(EcoString::from(k.as_str())),
            None | Some(Value::Auto) => match self.value(style, "stroke") {
                Some(Value::Array(items)) => items.iter().find_map(|item| match item {
                    Value::Keyword(k) => Some(k.as_str().into()),
                    _ => None,
                }),
                Some(Value::Keyword(k)) => Some(k.as_str().into()),
                _ => None,
            },
            _ => None,
        };
        let cap = self.line_cap(style);
        levels
            .iter()
            .map(|level| {
                let width = level.width.unwrap_or(width);
                let mut look = Look {
                    stroke: Some((level.color.map_or(color, |c| fade(c, opacity)), width)),
                    ..look.clone()
                };
                if let Some(dash) = level.dash.as_ref().or(word.as_ref()) {
                    look.cap = cap;
                    look.dash = dash_pattern(dash, width, &mut look.cap);
                }
                DrawGridLevel {
                    spacing: level.spacing,
                    look,
                }
            })
            .collect()
    }

    /// Whether an element is one a component draws (SPEC §3.2): a drawing
    /// whose primitives its generator made.
    pub(super) fn is_generated(&self, name: &QualifiedName) -> bool {
        // A built-in element is drawn by no component: answered without a
        // look at the host, which records a read for each element (#973).
        name.namespace.is_some()
            && crate::db::component_host(self.db, self.project)
                .as_ref()
                .is_some_and(|host| host.generates(name))
    }

    /// Whether the generator of an element draws to scale
    /// (`GeneratorDecl::to_scale`).
    fn to_scale(&self, name: &QualifiedName) -> bool {
        crate::db::component_host(self.db, self.project)
            .as_ref()
            .and_then(|host| host.generator(name))
            .is_some_and(|component| {
                component
                    .declarations
                    .generators
                    .iter()
                    .any(|g| g.element == name.name && g.to_scale)
            })
    }

    /// Whether `width` sizes an element: an image, a drawing, or a drawing
    /// a component generates (SPEC §9.2, §13.3). Blocks and inline
    /// instances alike are checked for `width` only otherwise.
    pub(super) fn sized_by_width(&self, name: &QualifiedName) -> bool {
        super::is_image(name) || is_builtin(name, "draw") || self.is_generated(name)
    }

    /// A graphic primitive outside a drawing: drawn nowhere, with a warning.
    pub(super) fn stray_primitive(&mut self, element: &Element) {
        self.draw_warning(
            element.span,
            eco_format!(
                "`{}` is a graphic primitive and is drawn only inside `#draw[..]`",
                element.name
            ),
        );
    }

    /// The primitives of a drawing's or group's body, in order, each with
    /// its palette colour by its place (`:nth`, [`Place`]); `hidden` when a
    /// variant hides what holds them (SPEC §6.3, §6.4). In a drawing a
    /// component made (`within`, the drawing's element), the component's
    /// elements hold primitives as groups do: the children written in it,
    /// such as series, each take the palette entry of its place among the
    /// children of its name that the variant shows (whether or not
    /// `hidden` or `space` leaves them out where they stand, but
    /// not where `display: none` or content for other variants does), and
    /// the wrappers its generator made, such as gridlines, none. A wrapper
    /// the generator made inside one of those children, such as a point of
    /// a series, takes the child's place, so what it holds takes the
    /// child's colour; `enclosing` is that child's span and place.
    #[allow(clippy::too_many_arguments)]
    fn draw_children<'a>(
        &mut self,
        body: &'a Content,
        kids: &mut StyledChildren<'a>,
        out: &mut Vec<DrawItem>,
        place: Place,
        hidden: bool,
        within: Option<&Element>,
        counts: &mut Counts,
        groups: &EcoVec<Location>,
        enclosing: Option<(Span, Place)>,
    ) {
        for child in content_elements(body) {
            // In a sampled state, which Select has not seen, what it would
            // leave out takes no place, as in the final state.
            if self.in_state && !self.selects(child) {
                continue;
            }
            // Content for some variants, a step control or a styled span
            // holds siblings of the elements around it, which take their
            // places among them where the variant and the step show them
            // (SPEC §10.1).
            if eval::is_wrapper(child) {
                let inner = match child.field(BODY) {
                    Some(eval::Value::Content(inner)) => inner,
                    _ => continue,
                };
                if let Some(node) = kids.element(child) {
                    if self.unselected(node) {
                        continue;
                    }
                    let hidden = hidden || self.left_out(node.location);
                    let mut inner_kids = StyledChildren::new(node);
                    self.draw_children(
                        inner,
                        &mut inner_kids,
                        out,
                        place,
                        hidden,
                        within,
                        counts,
                        groups,
                        enclosing,
                    );
                } else if !is_variant_block(child) {
                    // A step control a step leaves out (`#only`) keeps the
                    // places of what it holds, so the colours of the rest
                    // stay the same from step to step; content for other
                    // variants takes none (SPEC §13.3).
                    count_absent(inner, within, counts);
                }
                continue;
            }
            // The generator's own elements in a drawing it made: a series,
            // a gridline.
            let Some(node) = kids.element(child) else {
                continue;
            };
            if self.unselected(node) {
                continue;
            }
            let seen = within
                .filter(|owner| is_own(owner, child))
                .map(|_| counts.of(&child.name));
            let hidden = hidden || self.left_out(node.location);
            if let (Some(seen), Some(owner)) = (seen, within) {
                // A wrapper the core made carries the span of the drawing's
                // element, or of the child it was drawn inside, whose place
                // it takes (`eval::generate`).
                let inner_place = match enclosing {
                    Some((span, place)) if child.span == span => place,
                    _ if child.span == owner.span => Place::Off,
                    _ => Place::At(seen),
                };
                // One of the instance's children, whose style the primitives
                // drawn from it take wherever they stand.
                if let Place::At(n) = inner_place
                    && enclosing.is_none()
                    && child.span != owner.span
                {
                    self.drawn_from.children.push((
                        node.location,
                        node.style.clone(),
                        Some(n),
                        hidden,
                    ));
                }
                if let Some(eval::Value::Content(inner)) = child.field(BODY) {
                    let mut inner_kids = StyledChildren::new(node);
                    let mut inner_groups = groups.clone();
                    inner_groups.push(node.location);
                    self.draw_children(
                        inner,
                        &mut inner_kids,
                        out,
                        inner_place,
                        hidden,
                        Some(owner),
                        &mut Counts::default(),
                        &inner_groups,
                        Some((child.span, inner_place)),
                    );
                }
                continue;
            }
            if !eval::is_graphic_primitive(&child.name) {
                // Blank paragraphs between calls are no content.
                if !(is_builtin(&child.name, "paragraph") && blank(child)) {
                    self.draw_warning(
                        child.span,
                        eco_format!(
                            "a drawing holds graphic primitives, so this `{}` is not drawn",
                            child.name
                        ),
                    );
                }
                continue;
            }
            let index = match place {
                Place::Sibling => Some(counts.nth),
                Place::At(n) => Some(n),
                // A generated drawing's own primitives, such as its axes,
                // take no colour of its palette.
                Place::Off => None,
            };
            counts.nth += 1;
            if is_builtin(&child.name, "group") {
                if let Some(eval::Value::Content(inner)) = child.field(BODY) {
                    let mut inner_kids = StyledChildren::new(node);
                    let mut inner_groups = groups.clone();
                    inner_groups.push(node.location);
                    let start = out.len();
                    self.draw_children(
                        inner,
                        &mut inner_kids,
                        out,
                        Place::Sibling,
                        hidden,
                        None,
                        &mut Counts::default(),
                        &inner_groups,
                        None,
                    );
                    if matches!(child.field("legend"), Some(eval::Value::Bool(true))) {
                        self.legend(child, node, hidden, groups, &mut out[start..]);
                    }
                }
                continue;
            }
            if let Some(item) = self.draw_item(child, node, index, hidden, groups) {
                // A primitive a generator's group drew from one of the
                // instance's children (`within` in a group).
                if let Some(from) = child.field(eval::DRAWN_FROM) {
                    self.drawn_from
                        .items
                        .push((out.len(), child.clone(), from.clone()));
                }
                out.push(item);
            }
        }
    }

    /// The primitives of a generated drawing, those a group drew from one of
    /// the instance's children, such as a legend's sample, their line,
    /// fill and symbol restyled from that child's computed style and
    /// palette place (SPEC §3.2, #1255); their labels keep their own style.
    /// One drawn from a child the variant does not show is left out, as the
    /// child is, so that a legend does not tell of a series the variant
    /// hides (§6.4); one drawn from a child the variant shows as a space is
    /// hidden, with no label, as the child is.
    fn drawn_from_children(&mut self, mut items: Vec<DrawItem>, drawn: DrawnFrom) -> Vec<DrawItem> {
        let mut drop = vec![false; items.len()];
        for (index, element, from) in drawn.items {
            let Some(item) = items.get_mut(index) else {
                continue;
            };
            let child = drawn
                .children
                .iter()
                .find(|(l, ..)| eval::drawn_from(*l) == from);
            match child {
                Some((_, style, place, hidden)) => {
                    item.look = self.look(&element, style, *place);
                    item.nth = *place;
                    // Hidden with the child, it has no label either.
                    if *hidden {
                        item.hidden = true;
                        item.label = None;
                    }
                }
                None => drop[index] = true,
            }
        }
        let mut keep = drop.into_iter();
        items.retain(|_| !keep.next().unwrap_or(false));
        items
    }

    /// Makes the primitives a group with `legend: true` holds the entries
    /// of its legend (SPEC §9.3): each child of the group is an entry,
    /// the primitives of a child group together. Those already in a
    /// legend inside it stay in that one.
    fn legend(
        &mut self,
        element: &Element,
        node: &StyledNode,
        hidden: bool,
        groups: &EcoVec<Location>,
        items: &mut [DrawItem],
    ) {
        let style = &node.style;
        let position = match self.value(style, "legend-position") {
            Some(Value::Keyword(k)) => match k.as_str() {
                "top-left" => Some(LegendCorner::TopLeft),
                "top-right" => Some(LegendCorner::TopRight),
                "bottom-left" => Some(LegendCorner::BottomLeft),
                "bottom-right" => Some(LegendCorner::BottomRight),
                _ => None,
            },
            _ => None,
        };
        let legend = Arc::new(DrawLegend {
            span: element.span,
            location: node.location,
            groups: groups.clone(),
            frame: self.look(element, style, None),
            padding: crate::layout::logical_padding(
                crate::layout::padding_of(self.value(style, "padding")),
                self.value(style, "padding-start"),
                self.value(style, "padding-end"),
                self.value(style, "lang"),
            ),
            position,
            hidden: hidden || self.left_out(node.location),
        });
        // An entry is the legend's child that holds a primitive: the group
        // just inside the legend, or the primitive itself.
        let depth = groups.len() + 1;
        let mut entries: Vec<Location> = Vec::new();
        for item in items.iter_mut().filter(|item| item.legend.is_none()) {
            let key = item.groups.get(depth).copied().unwrap_or(item.location);
            let entry = match entries.iter().position(|e| *e == key) {
                Some(entry) => entry,
                None => {
                    entries.push(key);
                    entries.len() - 1
                }
            };
            item.legend = Some(LegendSlot {
                legend: legend.clone(),
                entry,
            });
        }
    }

    /// A primitive with its look and label.
    fn draw_item(
        &mut self,
        element: &Element,
        node: &StyledNode,
        nth: Option<usize>,
        hidden: bool,
        groups: &EcoVec<Location>,
    ) -> Option<DrawItem> {
        let mut label_content = match element.field("label") {
            Some(eval::Value::Content(content)) => Some(("label", content)),
            _ => None,
        };
        // The look of a part, such as an axis's ticks (SPEC §9.1), of which one that shows nothing, or keeps only
        // its space, draws no marks.
        let part_look = |this: &mut Self, name: &str| {
            let part = node.part(name)?;
            let shown = match this.value(&part.style, "display") {
                Some(Value::None) => false,
                Some(Value::Keyword(k)) => !matches!(k.as_str(), "hidden" | "space"),
                _ => true,
            };
            shown.then(|| Box::new(this.look(element, &part.style, nth)))
        };
        let kind = match element.name.name.as_str() {
            "shape" | "path" | "arrow" => primitive_kind(element)?,
            "label" => {
                label_content = match element.field(BODY) {
                    Some(eval::Value::Content(content)) => Some((BODY, content)),
                    _ => None,
                };
                primitive_kind(element)?
            }
            "axis" => {
                let ends = points(element, "points");
                let range = match element.field("range") {
                    Some(eval::Value::Array(r)) => match r.as_slice() {
                        [a, b] => (Scalar::new(eval_number(a)?), Scalar::new(eval_number(b)?)),
                        _ => return None,
                    },
                    _ => {
                        let length = match ends.as_slice() {
                            [(x0, y0), (x1, y1)] => {
                                let (dx, dy) = (x1.get() - x0.get(), y1.get() - y0.get());
                                (dx * dx + dy * dy).sqrt()
                            }
                            _ => 0.0,
                        };
                        (Scalar::ZERO, Scalar::new(length))
                    }
                };
                let values = self.tick_values(element, range);
                let ticks = values
                    .into_iter()
                    .map(|v| {
                        let paragraph = if hidden {
                            None
                        } else {
                            self.tick_label(element, node, v)
                        };
                        (Scalar::new(v), paragraph)
                    })
                    .collect();
                let mut minor: Vec<f64> = match element.field("minor") {
                    Some(eval::Value::Array(values)) => {
                        values.as_slice().iter().filter_map(eval_number).collect()
                    }
                    _ => Vec::new(),
                };
                if minor.len() > MAX_MINOR_TICKS {
                    minor.truncate(MAX_MINOR_TICKS);
                    self.too_many_ticks(element.span, MAX_MINOR_TICKS);
                }
                let minor: EcoVec<Scalar> = minor.into_iter().map(Scalar::new).collect();
                let reach = node
                    .part(crate::style::TICK_PART)
                    .map_or(Abs::pt(2.0), |part| self.length(&part.style, "tick-length"));
                let tick = part_look(self, crate::style::TICK_PART);
                let minor_tick = if minor.is_empty() {
                    None
                } else {
                    part_look(self, crate::style::MINOR_TICK_PART)
                };
                DrawKind::Axis {
                    points: ends,
                    range,
                    ticks,
                    minor,
                    tick,
                    reach,
                    minor_tick,
                }
            }
            "grid-paper" => {
                let look = self.look(element, &node.style, nth);
                DrawKind::GridPaper {
                    points: points(element, "points"),
                    levels: self.grid_levels(element, &node.style, &look),
                    fill: element.field(eval::DRAWN_FILL).is_some(),
                }
            }
            _ => return None,
        };
        let look = self.look(element, &node.style, nth);
        let label = match label_content {
            Some((field, content)) if !hidden => self.draw_label(element, node, field, content),
            _ => None,
        };
        let classes = match element.field("class") {
            Some(eval::Value::Array(names)) => names
                .as_slice()
                .iter()
                .filter_map(|n| match n {
                    eval::Value::Str(n) => Some(n.clone()),
                    _ => None,
                })
                .collect(),
            Some(eval::Value::Str(names)) => names.split_whitespace().map(Into::into).collect(),
            _ => EcoVec::new(),
        };
        let mut item = DrawItem {
            kind,
            look,
            label,
            span: element.span,
            location: node.location,
            element: element.name.clone(),
            classes,
            groups: groups.clone(),
            hidden,
            legend: None,
            states: eval::state_names(element, eval::SHOWN_IN),
            held_back: matches!(
                element.field(eval::HELD_BACK),
                Some(eval::Value::Bool(true))
            ),
            nth,
            on_top: element.field(eval::DRAWN_ON_TOP).is_some(),
            order: Scalar::ZERO,
            tone: Scalar::ZERO,
            towards: None,
            marked: false,
        };
        item.place(Placing::of(element));
        Some(item)
    }

    /// The values of an axis's ticks: those `ticks` lists, or every `step`
    /// across its range.
    fn tick_values(&mut self, element: &Element, range: DrawPoint) -> Vec<f64> {
        if let Some(eval::Value::Array(ticks)) = element.field("ticks") {
            let mut values: Vec<f64> = ticks.as_slice().iter().filter_map(eval_number).collect();
            if values.len() > MAX_TICKS {
                values.truncate(MAX_TICKS);
                self.too_many_ticks(element.span, MAX_TICKS);
            }
            return values;
        }
        let Some(step) = element.field("step").and_then(eval_number) else {
            return Vec::new();
        };
        let (lo, hi) = {
            let (a, b) = (range.0.get(), range.1.get());
            (a.min(b), a.max(b))
        };
        let step = step.abs();
        let first = libm::ceil(lo / step - 1e-9);
        let mut out = Vec::new();
        let mut k = first;
        while k * step <= hi + step * 1e-9 {
            if out.len() == MAX_TICKS {
                self.too_many_ticks(element.span, MAX_TICKS);
                break;
            }
            out.push(k * step);
            k += 1.0;
        }
        out
    }

    /// Reports an axis with more ticks, or minor ticks, than `most`.
    fn too_many_ticks(&mut self, span: Span, most: usize) {
        self.draw_warning(
            span,
            eco_format!(
                "this axis would have more than {most} ticks, so the rest are left \
                 out; make `step` larger or list fewer `ticks` or `minor` ticks"
            ),
        );
    }

    /// The paragraph of a tick's number, in the axis's style.
    fn tick_label(&mut self, element: &Element, node: &StyledNode, value: f64) -> Option<usize> {
        let lang = self.settings(&node.style, element.span).lang;
        let marker = crate::locale::number_format(&lang, self.value(&node.style, "decimal-marker"))
            .decimal_marker;
        let text = tick_text(value, marker);
        let mut builder = Builder::default();
        builder.push_part(&text, &node.style, element.span, TextSource::WHOLE, false);
        self.detached(&node.style, element, None, |this| {
            this.finish_as(builder, &node.style, element.span, node.location);
        })
    }

    /// The label of a primitive: its content `field` collected as a
    /// paragraph in no block, in the style of its part `label` (or, for a
    /// `label` element, of the element).
    fn draw_label(
        &mut self,
        element: &Element,
        node: &StyledNode,
        field: &str,
        content: &Content,
    ) -> Option<DrawLabel> {
        let part = (field != BODY).then(|| {
            styled_children(element, node)
                .into_iter()
                .find_map(|(child, n)| match child {
                    Child::Part(name, _) if name == field => Some(n),
                    _ => None,
                })
        });
        let label_node = match part {
            Some(Some(part)) => part,
            Some(None) => return None,
            None => node,
        };
        let part_name = (field != BODY).then(|| Name::new(field)).flatten();
        let style = label_node.style.clone();
        let paragraph = self.detached(&style, element, part_name, |this| {
            let mut kids = StyledChildren::new(label_node);
            this.content(content, &style, element, &mut kids);
        })?;
        let position = match self.value(&style, "label-position") {
            Some(Value::Keyword(k)) => LabelAt::Along(Scalar::new(match k.as_str() {
                "start" => 0.0,
                "middle" => 0.5,
                _ => 1.0,
            })),
            Some(Value::Ratio(r)) => LabelAt::Along(Scalar::new(r.get().clamp(0.0, 1.0))),
            _ => LabelAt::Auto,
        };
        // A `label-side` a rule sets wins over the primitive's own field.
        let side = match self.value(&style, "label-side") {
            Some(Value::Keyword(k)) => Side::from_name(k.as_str()),
            _ => match element.field("label-side") {
                Some(eval::Value::Str(s)) => Side::from_name(s.as_str()),
                _ => None,
            },
        };
        let gap = self.length(&style, "label-gap");
        Some(DrawLabel {
            paragraph,
            position,
            side,
            gap,
        })
    }

    /// Collects paragraphs in a block of their own that joins no block of
    /// the document, and returns the first: what only a drawing, or the box
    /// of a missing image, draws. Content may hold more such paragraphs, as
    /// a label that shows a missing image does, which are not its own.
    pub(super) fn detached(
        &mut self,
        style: &ComputedStyle,
        element: &Element,
        part: Option<Name>,
        collect: impl FnOnce(&mut Self),
    ) -> Option<usize> {
        let before = self.pending.len();
        let markers = std::mem::take(&mut self.markers);
        self.open(style, element, part);
        collect(self);
        self.blocks.pop();
        self.markers = markers;
        // A note anchored in a label has no flow to stand in, though it is
        // numbered: an error, so that no number goes missing.
        if self.pending[before..].iter().any(|p| !p.notes.is_empty())
            && self
                .reported
                .insert(eco_format!("draw-note:{:?}", element.span))
        {
            diag::report(
                self.db,
                Diagnostic::error(
                    element.span,
                    "a drawing's label cannot hold a footnote: it stands in no text for \
                     the note to follow",
                )
                .with_hint("put the footnote in the text around the drawing"),
            );
        }
        let own: Vec<usize> = (before..self.pending.len())
            .filter(|index| self.apart.insert(*index))
            .collect();
        if own.len() > 1 {
            self.draw_warning(
                element.span,
                "a drawing's label is one paragraph, so only its first is drawn".into(),
            );
        }
        own.first().copied()
    }

    /// The look of a primitive from its computed style ([`look`]), with the
    /// warnings about it.
    pub(super) fn look(
        &mut self,
        element: &Element,
        style: &ComputedStyle,
        nth: Option<usize>,
    ) -> Look {
        let mut problem = None;
        let look = look(self.props, style, nth, &mut |message| {
            problem = Some(message)
        });
        if let Some(message) = problem {
            self.draw_warning(element.span, message);
        }
        look
    }

    /// Whether Select would keep `child` of a sampled state of an
    /// animation (SPEC §10.3), which it has not seen, as far as its
    /// variant decides: not content for other variants.
    fn selects(&self, child: &Element) -> bool {
        crate::variants::condition::shows(
            || {
                crate::variants::condition::values(
                    self.db,
                    self.build.project(self.db),
                    self.build.variant(self.db).clone(),
                )
            },
            self.build.variant(self.db).as_ref(),
            child,
        )
    }

    /// Whether Select would leave out an element of a sampled state of an
    /// animation (SPEC §10.3), styled as `node`: `display: none`.
    fn unselected(&self, node: &StyledNode) -> bool {
        self.in_state && matches!(self.value(&node.style, "display"), Some(Value::None))
    }

    /// Whether `hidden` or `space` leaves out the element instance
    /// at `location` here, where it is not the content a space measures.
    fn left_out(&self, location: Location) -> bool {
        self.measuring != Some(location) && self.spaces.contains_key(&(location, None))
    }

    /// The computed value of a built-in property.
    fn value<'s>(&self, style: &'s ComputedStyle, name: &str) -> Option<&'s Value> {
        style.value(self.props, crate::style::builtin(self.props, name))
    }

    /// The computed value of a built-in length property, or zero.
    fn length(&self, style: &ComputedStyle, name: &str) -> Abs {
        match self.value(style, name) {
            Some(Value::Length(l)) => *l,
            _ => Abs::zero(),
        }
    }

    /// A warning about a drawing, once per source and message, in builds
    /// that are laid out.
    fn draw_warning(&mut self, span: Span, message: EcoString) {
        if !self.laid_out {
            return;
        }
        if self.reported.insert(eco_format!("draw:{span:?}:{message}")) {
            diag::report(self.db, Diagnostic::warning(span, message));
        }
    }
}

/// The look of a primitive from its computed style; `nth` is its place
/// among its siblings, which picks its colour from a palette, and `warn`
/// hears of a value it cannot read.
pub(crate) fn look(
    props: &Properties,
    style: &ComputedStyle,
    nth: Option<usize>,
    warn: &mut dyn FnMut(EcoString),
) -> Look {
    let value = |name: &str| style.value(props, crate::style::builtin(props, name));
    let length = |name: &str| match value(name) {
        Some(Value::Length(l)) => *l,
        _ => Abs::zero(),
    };
    // `stroke`: a width, a colour and a dash style, or `none`.
    let (mut width, mut color, mut dash_word, mut none) = (None, None, None, false);
    let shorthand = value("stroke").cloned();
    let items: Vec<Value> = match shorthand {
        Some(Value::Array(items)) => items.into_iter().collect(),
        Some(other) => vec![other],
        None => Vec::new(),
    };
    for item in items {
        match item {
            Value::Length(l) => width = Some(l),
            Value::Color(c) => color = Some(c),
            Value::Keyword(k) => dash_word = Some(k),
            Value::None => none = true,
            _ => {}
        }
    }
    // The longhands win over the parts of `stroke`, but `stroke: none`
    // draws no line whatever they say (SPEC §9.2).
    if let Some(Value::Length(l)) = value("stroke-width") {
        width = Some(*l);
    }
    if let Some(Value::Color(c)) = value("stroke-color") {
        color = Some(*c);
    }
    let palette: Vec<Color> = match value("palette") {
        Some(Value::Color(c)) => vec![*c],
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(|v| match v {
                Value::Color(c) => Some(*c),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    // The primitive's entry, by its place (SPEC §9.2).
    let entry = nth.and_then(|n| palette.get(n % palette.len().max(1)).copied());
    let color = color
        .or(entry)
        .or_else(|| match value("color") {
            Some(Value::Color(c)) => Some(*c),
            _ => None,
        })
        .unwrap_or(Color::BLACK);
    let width = width.unwrap_or(Abs::pt(0.6)).max(Abs::zero());
    let opacity = value("opacity").map_or(1.0, opacity);
    let fade = |c: Color| fade(c, opacity);
    let stroke = (!none && width > Abs::zero()).then(|| (fade(color), width));
    let mut cap = line_cap(value("line-cap"));
    let join = match value("line-join") {
        Some(Value::Keyword(k)) if k.as_str() == "round" => LineJoin::Round,
        Some(Value::Keyword(k)) if k.as_str() == "bevel" => LineJoin::Bevel,
        _ => LineJoin::Miter,
    };
    let dash_value = value("dash").cloned();
    let dash: EcoVec<Abs> = match dash_value {
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(|v| match v {
                Value::Length(l) => Some((*l).max(Abs::zero())),
                _ => None,
            })
            .collect(),
        Some(Value::Length(l)) => EcoVec::from([l, l]),
        Some(Value::Keyword(k)) => dash_pattern(k.as_str(), width, &mut cap),
        Some(Value::None) => EcoVec::new(),
        _ => match &dash_word {
            Some(word) => dash_pattern(word.as_str(), width, &mut cap),
            None => EcoVec::new(),
        },
    };
    // A pattern of nothing but zeros draws nothing (PDF forbids it).
    let dash = if dash.iter().all(|d| *d <= Abs::zero()) {
        EcoVec::new()
    } else {
        dash
    };
    let fill = match value("fill") {
        Some(Value::Color(c)) => Some(fade(*c)),
        // The palette's entry, whatever colour the line has; a primitive
        // that takes none, such as a legend's frame, is not filled, so
        // that no ink covers what it holds.
        Some(Value::Keyword(k)) if k.as_str() == "palette" => entry.map(fade),
        _ => None,
    };
    let hatch = match value("hatch").cloned() {
        None | Some(Value::None) => None,
        Some(value) => {
            let items: Vec<Value> = match value {
                Value::Array(items) => items.into_iter().collect(),
                other => vec![other],
            };
            let (mut angle, mut spacing, mut bad) = (None, None, false);
            for item in items {
                match item {
                    Value::Angle(a) => angle = Some(a),
                    Value::Length(l) if l > Abs::zero() => spacing = Some(l),
                    _ => bad = true,
                }
            }
            if bad || (angle.is_none() && spacing.is_none()) {
                warn(
                    "`hatch` is an angle and a distance between lines, such as \
                     `45deg 3pt`, or `none`"
                        .into(),
                );
                None
            } else {
                Some((
                    angle.unwrap_or(Scalar::new(std::f64::consts::FRAC_PI_4)),
                    spacing.unwrap_or(Abs::pt(3.0)),
                    fade(color),
                ))
            }
        }
    };
    // A size in `symbol` gives way to `symbol-size` where it is set, as
    // the parts of `stroke` give way to its longhands.
    let mut symbol_size = Abs::pt(4.0);
    let symbol = match value("symbol") {
        Some(Value::Keyword(k)) => SymbolKind::from_name(k.as_str()),
        Some(Value::Array(items)) => {
            let mut kind = None;
            for item in items {
                match item {
                    Value::Keyword(k) => kind = SymbolKind::from_name(k.as_str()),
                    Value::Length(l) => symbol_size = *l,
                    _ => {}
                }
            }
            kind
        }
        _ => None,
    };
    if let Some(Value::Length(l)) = value("symbol-size") {
        symbol_size = *l;
    }
    let head_size = match value("head-size") {
        Some(Value::Length(l)) => Some(*l),
        _ => None,
    };
    let head = head_spec(value("head"), head_size);
    let tail = head_spec(value("tail"), head_size);
    Look {
        stroke,
        color: fade(color),
        dash,
        cap,
        join,
        fill,
        hatch,
        symbol,
        symbol_size,
        head,
        tail,
        tick_length: length("tick-length"),
        avoid: !matches!(value("label-avoid"), Some(Value::None)),
    }
}

/// The points of a primitive's field `name`, in its drawing's units;
/// points that are not two numbers are left out.
fn points(element: &Element, name: &str) -> EcoVec<DrawPoint> {
    match element.field(name) {
        Some(eval::Value::Array(points)) => points
            .as_slice()
            .iter()
            .filter_map(|p| match p {
                eval::Value::Array(xy) => match xy.as_slice() {
                    [x, y] => Some((Scalar::new(eval_number(x)?), Scalar::new(eval_number(y)?))),
                    _ => None,
                },
                _ => None,
            })
            .collect(),
        _ => EcoVec::new(),
    }
}

/// What a `shape`, `path`, `arrow` or `label` primitive is and where, from
/// its fields alone (SPEC §9.1): `None` for another element, or one whose
/// geometry is not given. An axis, whose ticks are paragraphs of the
/// build, and graph paper, whose tiers are its parts, are collected with
/// their styles.
pub(crate) fn primitive_kind(element: &Element) -> Option<DrawKind> {
    let flag = |name: &str| matches!(element.field(name), Some(eval::Value::Bool(true)));
    Some(match element.name.name.as_str() {
        "shape" => {
            let geometry = match element.field("geometry") {
                Some(eval::Value::Str(g)) => g.clone(),
                _ => return None,
            };
            let radii = match (element.field("radius"), element.field("radii")) {
                (Some(r), _) if eval_number(r).is_some() => {
                    let r = Scalar::new(eval_number(r)?);
                    (r, r)
                }
                (_, Some(eval::Value::Array(radii))) => match radii.as_slice() {
                    [rx, ry] => (Scalar::new(eval_number(rx)?), Scalar::new(eval_number(ry)?)),
                    _ => (Scalar::ZERO, Scalar::ZERO),
                },
                _ => (Scalar::ZERO, Scalar::ZERO),
            };
            DrawKind::Shape {
                geometry,
                points: points(element, "points"),
                radii,
            }
        }
        "path" if element.field(eval::DRAWN_ROWS).is_some() => {
            let Some(eval::Value::Array(rows)) = element.field(eval::DRAWN_ROWS) else {
                return None;
            };
            let end = |i: usize| matches!(rows.as_slice().get(i), Some(eval::Value::Bool(true)));
            DrawKind::Contours {
                points: points(element, "points"),
                rows: rows
                    .as_slice()
                    .iter()
                    .filter_map(|row| match row {
                        eval::Value::Int(n) => usize::try_from(*n).ok(),
                        _ => None,
                    })
                    .collect(),
                closed: flag("closed"),
                ends: (end(0), end(1)),
            }
        }
        "path" => DrawKind::Path {
            points: points(element, "points"),
            closed: flag("closed"),
            smooth: flag("smooth"),
        },
        "arrow" => DrawKind::Arrow {
            points: points(element, "points"),
        },
        "label" => {
            let at = match element.field("at") {
                Some(eval::Value::Array(xy)) => match xy.as_slice() {
                    [x, y] => (Scalar::new(eval_number(x)?), Scalar::new(eval_number(y)?)),
                    _ => return None,
                },
                _ => return None,
            };
            DrawKind::Label { at }
        }
        _ => return None,
    })
}

/// The dash pattern a style word names for a line `width` wide; dots are
/// round.
fn dash_pattern(word: &str, width: Abs, cap: &mut LineCap) -> EcoVec<Abs> {
    let width = width.max(Abs::pt(0.1));
    match word {
        "dashed" => EcoVec::from([width * 3.0, width * 2.0]),
        "dotted" => {
            *cap = LineCap::Round;
            EcoVec::from([Abs::zero(), width * 2.0])
        }
        _ => EcoVec::new(),
    }
}

/// A head as `head` or `tail` asks for it.
fn head_spec(value: Option<&Value>, size: Option<Abs>) -> HeadSpec {
    let items: &[Value] = match value {
        Some(Value::Array(items)) => items,
        Some(Value::None) => return HeadSpec::None,
        Some(Value::Auto) | None => return HeadSpec::Auto(size),
        Some(single) => std::slice::from_ref(single),
    };
    let mut kind = None;
    let mut length = size;
    for item in items {
        match item {
            Value::Keyword(k) => kind = HeadKind::from_name(k.as_str()),
            Value::Length(l) => length = Some(*l),
            _ => {}
        }
    }
    match kind {
        Some(kind) => HeadSpec::Kind(kind, length),
        // A length alone sizes the kind's own head.
        None => HeadSpec::Auto(length),
    }
}

/// The text of a tick's value: as short as it is exact to ten decimals,
/// with the language's decimal marker and a minus sign.
fn tick_text(value: f64, marker: char) -> EcoString {
    let mut text = format!("{value:.10}");
    if text.contains('.') {
        while text.ends_with('0') {
            text.pop();
        }
        if text.ends_with('.') {
            text.pop();
        }
    }
    if text == "-0" {
        text = "0".into();
    }
    text.replace('.', &marker.to_string())
        .replace('-', "\u{2212}")
        .into()
}

/// A number's value, from a computed property value.
fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Int(n) => Some(*n as f64),
        Value::Number(x) => Some(x.get()),
        _ => None,
    }
}

/// A number's value, from a value of content.
fn eval_number(value: &eval::Value) -> Option<f64> {
    eval::graphic_number(value)
}

/// Whether a paragraph element holds nothing but spaces.
fn blank(element: &Element) -> bool {
    match element.field(BODY) {
        Some(eval::Value::Content(content)) => content.nodes().iter().all(|node| {
            matches!(node, eval::Node::Space(_) | eval::Node::Parbreak(_))
                || matches!(node, eval::Node::Text { text, .. } if text.trim().is_empty())
        }),
        _ => true,
    }
}

/// The shape of a line's ends, from the value of `line-cap`.
fn line_cap(value: Option<&Value>) -> LineCap {
    match value {
        Some(Value::Keyword(k)) if k.as_str() == "round" => LineCap::Round,
        Some(Value::Keyword(k)) if k.as_str() == "square" => LineCap::Square,
        _ => LineCap::Butt,
    }
}

/// The value of `opacity`, from 0 to 1.
fn opacity(value: &Value) -> f64 {
    match value {
        Value::Ratio(r) => r.get(),
        value => number(value).unwrap_or(1.0),
    }
    .clamp(0.0, 1.0)
}

/// A colour faded by an opacity.
fn fade(color: Color, opacity: f64) -> Color {
    Color {
        a: (f64::from(color.a) * opacity).round() as u8,
        ..color
    }
}

/// Whether a backdrop primitive reaches more than its box's size outside
/// it, or more than half a page's largest side: a coordinate's ratio
/// outside -100% to 200%, or its length past 7200pt either way.
pub(super) fn reaches_far(geometry: &BoxGeometry<Abs>) -> bool {
    let far =
        |l: &BoxLen<Abs>| !(-1.0..=2.0).contains(&l.ratio.get()) || l.length.to_pt().abs() > 7200.0;
    let point = |(x, y): &BoxPoint<Abs>| far(x) || far(y);
    match geometry {
        BoxGeometry::Rect(a, b) | BoxGeometry::RoundedRect(a, b, _) => point(a) || point(b),
        BoxGeometry::Circle(c, r) => point(c) || far(r),
        BoxGeometry::Ellipse(c, rx, ry) => point(c) || far(rx) || far(ry),
        BoxGeometry::Polygon(ps)
        | BoxGeometry::Polyline(ps)
        | BoxGeometry::Arrow(ps)
        | BoxGeometry::Path { points: ps, .. } => ps.iter().any(point),
        BoxGeometry::Label(at) => point(at),
        BoxGeometry::Grid | BoxGeometry::Group => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_texts() {
        assert_eq!(tick_text(2.0, '.'), "2");
        assert_eq!(tick_text(0.1 + 0.2, '.'), "0.3");
        assert_eq!(tick_text(-1.5, ','), "\u{2212}1,5");
        assert_eq!(tick_text(-0.0, '.'), "0");
    }
}
