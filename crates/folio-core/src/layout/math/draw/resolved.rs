//! The resolved drawing (SPEC §9, §9.4): one drawing's primitives as
//! layout resolves them, between the primitives the text stage collects
//! and the fragments the targets draw.
//!
//! Layout resolves each drawing once, where drawings are memoised (the
//! layout cache, keyed by the drawing and its labels as set). The lowering
//! to fragments reads only the resolved drawing, so PDF, the preview and
//! the picture export of Office files draw what it holds. The DrawingML
//! writer (§9.4, #1143) reads it too, at the primitive level a fragment
//! has lost: an arrow is a line with a stealth head here, where in
//! fragments it is a line and the outline of its head.
//!
//! Every length and point is in points, from the start of the drawing's
//! baseline, which is the bottom-left corner of its box, with `y` growing
//! downwards, as the fragments a drawing lowers to are placed in its line:
//! the box, [`ResolvedDrawing::size`] large with its labels, runs from
//! `0` to `size.width` across and from `-size.height` to `0` down the
//! page. A writer that wants the top-left corner as its origin adds
//! `size.height` to every `y`. A colour holds its opacity as its alpha (§9.2, `opacity`
//! fades both the line and the fill).

use ecow::{EcoString, EcoVec};
use folio_component::{
    Abs, Color, FragmentItem, LineCap, LineJoin, Location, Point, QualifiedName, Scalar, Shape,
    Size,
};
use folio_draw::{HeadKind, SymbolKind};
use folio_syntax::Span;

/// A drawing resolved by layout (see the module docs).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct ResolvedDrawing {
    /// The size of its box: its marks and labels, nothing around them.
    pub size: Size,
    /// Where the point `(0, 0)` of the drawing's own coordinates lies,
    /// measured as its geometry is: from the start of its baseline.
    pub offset: Point,
    /// How long one of the drawing's units is along `x` and along `y`, in
    /// points: a point `(x, y)` of its geometry is at `offset + (x · unit[0],
    /// −y · unit[1])`. A motion path reads it to place what moves (§10.3).
    pub unit: [Scalar; 2],
    /// Its primitives, back to front: in document order, those a generator
    /// draws on top after the others. A group's primitives stand in their
    /// places among them; each names the groups that hold it
    /// ([`ResolvedItem::groups`]).
    pub items: EcoVec<ResolvedItem>,
    /// Its labels, set and placed, in the order they were placed:
    /// primitives' labels and axes' tick labels, in document order, each
    /// naming its primitive.
    pub labels: EcoVec<ResolvedLabel>,
    /// How much of its other marks its legends stand over, in points.
    pub under_legends: Scalar,
    /// Its description (`alt`), which PDF/UA-1 and Office pictures and
    /// shapes take (§9.4, §11.1).
    pub alt: Option<EcoString>,
    /// Whether a render template drew it (§5.3): decoration of its
    /// element, which writers that tag output by meaning make an artifact.
    pub decorative: bool,
}

impl ResolvedDrawing {
    /// A drawing of nothing, of no size and one point a unit, which
    /// writers can add their own shapes to.
    pub fn empty() -> Self {
        Self {
            under_legends: Scalar::new(0.0),
            size: Size::zero(),
            offset: Point::zero(),
            unit: [Scalar::new(1.0); 2],
            items: EcoVec::new(),
            labels: EcoVec::new(),
            alt: None,
            decorative: true,
        }
    }
}

/// A primitive of a resolved drawing.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct ResolvedItem {
    /// What it is, with its geometry in the drawing's box.
    pub kind: ResolvedKind,
    /// Its computed graphic style, resolved (§9.2).
    pub style: ResolvedStyle,
    /// What it draws, as the fragments draw it, in order: its fill, its
    /// hatching, its line, its heads, its symbols, an axis's ticks. Empty
    /// for a primitive a variant hides ([`Self::hidden`]).
    pub marks: EcoVec<Shape>,
    /// What each of [`Self::marks`] draws, in the same order: what a
    /// writer of Office shapes reads to write a fill, a line and its heads
    /// as one shape with drawn ends.
    pub roles: EcoVec<MarkRole>,
    /// Its label, as an index into [`ResolvedDrawing::labels`].
    pub label: Option<usize>,
    /// The groups that hold it, outermost first, by location: `group`
    /// elements, and the elements of a generated drawing's component that
    /// hold primitives, such as a series or a gridline.
    pub groups: EcoVec<Location>,
    /// Where it comes from, for the leak check (§6.4) and the names of
    /// Office shapes.
    pub provenance: Provenance,
    /// Whether a variant hides it (`hidden`, `space`): it keeps its
    /// place in the drawing's size and draws nothing, label included
    /// (§6.3). A primitive that the state its dynamic element shows leaves
    /// out (§10.5) is hidden too, with its label among the drawing's.
    pub hidden: bool,
}

/// What a mark of a primitive draws.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum MarkRole {
    /// Its fill.
    Fill,
    /// Its hatching's lines.
    Hatch,
    /// Its line, shortened where a head or tail stands.
    Line,
    /// The head at its line's end.
    Head,
    /// The tail at its line's start.
    Tail,
    /// A symbol at one of its points.
    Symbol,
    /// An axis's tick marks.
    Ticks,
    /// The lines of a level of graph paper, counted from 1, the finest.
    Grid(usize),
}

/// Where a primitive comes from.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Provenance {
    /// Its element instance.
    pub location: Location,
    /// Its element's markup or call, which its shapes carry as their
    /// source.
    pub span: Span,
    /// Its element's name: `arrow`, `shape` ..
    pub element: QualifiedName,
    /// Its classes, as `class:` gives them.
    pub classes: EcoVec<EcoString>,
}

/// What a primitive is (§9.1), with its geometry in the drawing's box.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum ResolvedKind {
    /// A shape.
    Shape {
        /// Its geometry.
        geometry: ResolvedGeometry,
    },
    /// A line through points (`path`).
    Path {
        /// The points.
        points: EcoVec<Point>,
        /// Whether it returns to its first point.
        closed: bool,
        /// Whether it is a smooth curve through them.
        smooth: bool,
    },
    /// An arrow through points, its head at the last.
    Arrow {
        /// The points.
        points: EcoVec<Point>,
    },
    /// Text at a point: its label is its body.
    Label {
        /// The point.
        at: Point,
    },
    /// An axis from one end to the other, with its ticks: an axis has
    /// exactly two points, its ends (SPEC §9.1).
    Axis {
        /// Its start.
        from: Point,
        /// Its end.
        to: Point,
        /// Its ticks, in order: its ticks, each with its number's label,
        /// then its minor ticks where they are shown (its part
        /// `minor-tick`, hidden by default).
        ticks: EcoVec<ResolvedTick>,
    },
    /// Graph paper between two opposite corners as its call gives them; its
    /// lines, which reach the second as nearly as whole squares do, are its
    /// marks, one for each level.
    GridPaper {
        /// The corner its lines are counted from.
        from: Point,
        /// The corner across it.
        to: Point,
    },
}

/// The geometry of a shape, in the drawing's box.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum ResolvedGeometry {
    /// A rectangle by two opposite corners.
    Rect(Point, Point),
    /// A circle by its centre and radius.
    Circle(Point, Abs),
    /// An ellipse by its centre and its radii across and up.
    Ellipse(Point, Abs, Abs),
    /// A closed polygon by its corners.
    Polygon(EcoVec<Point>),
    /// An open line by its points.
    Polyline(EcoVec<Point>),
}

/// A tick of an axis.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct ResolvedTick {
    /// Where it stands on the axis.
    pub at: Point,
    /// The value it marks.
    pub value: Scalar,
    /// Whether it is a minor tick: shorter, without a number, in the
    /// style of the axis's part `minor-tick` rather than `tick`.
    pub minor: bool,
    /// How far its mark reaches on each side of the axis.
    pub length: Abs,
    /// Its mark's line, solid: its part's line; `None` for no mark, where
    /// its part has no line or shows nothing.
    pub stroke: Option<ResolvedStroke>,
    /// Its number's label, as an index into [`ResolvedDrawing::labels`].
    pub label: Option<usize>,
}

/// A primitive's graphic style, resolved (§9.2): what it is drawn with.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct ResolvedStyle {
    /// Its line; `None` for none (`stroke: none`).
    pub stroke: Option<ResolvedStroke>,
    /// The fill of its closed outline.
    pub fill: Option<Color>,
    /// Hatching across its closed outline.
    pub hatch: Option<ResolvedHatch>,
    /// The head at the end of its line, where one is drawn.
    pub head: Option<ResolvedHead>,
    /// The tail at the start of its line, where one is drawn.
    pub tail: Option<ResolvedHead>,
    /// The symbol at each of its points.
    pub symbol: Option<ResolvedSymbol>,
}

/// A line's look.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct ResolvedStroke {
    /// Its colour.
    pub color: Color,
    /// Its width.
    pub width: Abs,
    /// Dash and gap lengths; empty for a solid line.
    pub dash: EcoVec<Abs>,
    /// The shape of open ends.
    pub cap: LineCap,
    /// The shape of corners.
    pub join: LineJoin,
}

/// Hatching (`hatch`).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct ResolvedHatch {
    /// The angle of its lines, in radians.
    pub angle: Scalar,
    /// The distance between them.
    pub spacing: Abs,
    /// Their colour: the line's, whether or not the outline is drawn.
    pub color: Color,
    /// Their width.
    pub width: Abs,
}

/// A head or tail of a line.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct ResolvedHead {
    /// Its kind.
    pub kind: HeadKind,
    /// Its length along the line.
    pub size: Abs,
}

/// The symbol at each point of a line.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct ResolvedSymbol {
    /// Its kind.
    pub kind: SymbolKind,
    /// How large it is.
    pub size: Abs,
    /// Its colour: its fill where it is filled, else its line's. One with
    /// a `fill` of its own is outlined in its line's too, as its mark is.
    pub color: Color,
    /// Whether it is filled, or drawn as a line.
    pub filled: bool,
}

/// A label set and placed (§9.3).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct ResolvedLabel {
    /// Its primitive, as an index into [`ResolvedDrawing::items`].
    pub item: usize,
    /// The paragraph of the build it sets, by index.
    pub paragraph: usize,
    /// The top-left corner of its box.
    pub origin: Point,
    /// The size of its box.
    pub size: Size,
    /// The side of its anchor it stands on.
    pub side: folio_draw::Side,
    /// Whether its place was free: a label with no free place stands at
    /// its first, with a warning.
    pub free: bool,
    /// What it draws, from its top-left corner: glyph runs, and any
    /// formula or image its text holds.
    pub items: EcoVec<(Point, FragmentItem)>,
}
