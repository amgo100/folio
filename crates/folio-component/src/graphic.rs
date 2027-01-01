//! The graphic-generator extension point (SPEC §3.2, §9, §13.3): an element
//! of a component that the component draws, as graphic primitives computed
//! from its fields, its children's fields and their data.
//!
//! The core calls the generator in the Style stage, once the instance's
//! style is computed, with a view of the instance ([`crate::Instance`]) and
//! a context ([`GraphicCx`]) through which the generator reads the computed
//! values of the stylesheet properties it declares ([`GeneratorDecl`]),
//! samples the functions its instances hold and measures text. The drawing
//! is memoised on what it reads, so a restyle draws again only the
//! generators that read what it changed. What the generator returns
//! ([`Graphic`]) is plain data: primitives in the drawing's own
//! coordinates, each placed in the instance itself or inside one of its
//! children, optionally wrapped in an element of the component so that
//! stylesheet rules address it (`plot gridline { .. }`). The core turns
//! them into the built-in graphic primitives of §9.1, which stylesheets
//! style and the core lays out as a drawing.
//!
//! What needs the styled font is the core's, after styling: labels are
//! placed as a drawing's own are (a [`GraphicItem::side`] says which side a
//! label prefers), and a group marked [`GraphicItem::legend`] is laid out as
//! a legend in a corner of the drawing (SPEC §9.3).
//!
//! # Stability
//!
//! This interface is frozen for interface version 1
//! ([`INTERFACE_VERSION`](crate::INTERFACE_VERSION), `folio-component =
//! "1"`, SPEC §3.5). Within it, changes are additive only, and a generator
//! written against version 1 keeps building and drawing the same:
//!
//! - A new method of [`GraphicCx`] comes with a default. Only
//!   [`GraphicCx::sample`] and [`GraphicCx::measure`] are required, and the
//!   core is the only implementor outside tests.
//! - [`GeneratorDecl`], [`Graphic`], [`GraphicProblem`], [`GraphicItem`],
//!   [`LabelText`] and [`AxisTitle`] are `#[non_exhaustive]` and built with
//!   constructors and builder methods, so a new field comes with a default
//!   that keeps what a generator drew before.
//! - [`Primitive`], [`Geometry`], [`LabelPiece`], [`LabelSide`] and
//!   [`AxisTitleForm`] are `#[non_exhaustive]` enums: match them with a
//!   wildcard arm. Generators build their variants with literals, so a
//!   variant's fields are frozen; anything more a primitive takes comes as
//!   a field of [`GraphicItem`] (as [`GraphicItem::minor_ticks`] did) or as
//!   a new variant.
//! - A later call that lets a drawing adapt to its laid-out size (SPEC
//!   §16.1) comes as a method of [`crate::Component`] with a default, which
//!   does not raise the interface version.
//! - [`Value`], which [`GraphicCx::property`] returns, belongs to the whole
//!   component interface (SPEC §3.2) and is not part of this freeze; it is
//!   not `#[non_exhaustive]`, so match it with a wildcard arm, as the
//!   example does, to keep building when it gains a variant.
//!
//! # Example
//!
//! A generator for a bar chart, `bars`, whose children `bar(height: ..)`
//! are its bars: a bar inside each child, so that the child's style and
//! palette colour reach it, an axis across the heights, a legend of the
//! bars and a title that prefers to stand above its point. It reads one
//! property of its own, `bar-width`, which the component also declares as a
//! property (`Declarations::properties`), as every property a generator
//! reads must be. A legend's sample names its bar's child (`within`): drawn
//! where the legend is, it takes that child's style and palette colour, and
//! goes where a variant does not show the bar.
//!
//! ```
//! use folio_component::{
//!     AxisTitle, Geometry, GeneratorDecl, Graphic, GraphicCx, GraphicItem, Instance, LabelSide,
//!     Name, Primitive, QualifiedName, Value,
//! };
//!
//! /// The declaration, as `Declarations::generators` lists it.
//! fn decl() -> GeneratorDecl {
//!     GeneratorDecl::new(Name::new("bars").unwrap())
//!         .reading([QualifiedName::new("bar-width").unwrap()])
//! }
//!
//! /// What `Component::generate` returns for an instance of `bars`.
//! fn draw(instance: &Instance, cx: &mut dyn GraphicCx) -> Graphic {
//!     let width = match cx.property(None, "bar-width") {
//!         Some(Value::Number(w)) => w.get(),
//!         Some(Value::Int(w)) => w as f64,
//!         _ => 0.8,
//!     };
//!     let mut out = Graphic::new();
//!     if instance.children().next().is_none() {
//!         out.problem(None, "a bar chart needs at least one `bar`");
//!         return out;
//!     }
//!     let (mut low, mut top): (f64, f64) = (0.0, 0.0);
//!     let mut entries = Vec::new();
//!     for (i, bar) in instance.children().enumerate() {
//!         let height = match bar.field("height") {
//!             Some(Value::Number(h)) => h.get(),
//!             Some(Value::Int(h)) => *h as f64,
//!             _ => {
//!                 out.problem(Some(i), "a bar needs a `height`");
//!                 continue;
//!             }
//!         };
//!         low = low.min(height);
//!         top = top.max(height);
//!         let x = i as f64;
//!         out.push(
//!             GraphicItem::new(Primitive::Shape {
//!                 geometry: Geometry::Rect((x, 0.0), (x + width, height)),
//!             })
//!             .within(i),
//!         );
//!         // An entry of the legend: a sample in the bar's style and its
//!         // text, which the core sets in its styled font.
//!         entries.push(GraphicItem::new(Primitive::Group {
//!             items: [
//!                 GraphicItem::new(Primitive::Shape {
//!                     geometry: Geometry::Rect((0.0, 0.0), (1.0, 1.0)),
//!                 })
//!                 .within(i),
//!                 GraphicItem::new(Primitive::Label {
//!                     at: (0.0, 0.0),
//!                     text: format!("Bar {}", i + 1).into(),
//!                 }),
//!             ]
//!             .into_iter()
//!             .collect(),
//!         }));
//!     }
//!     let (low, top) = (low.floor(), top.ceil());
//!     let ticks = (low as i64..=top as i64).map(|t| t as f64).collect();
//!     out.push(GraphicItem::new(Primitive::Axis {
//!         from: (-0.5, low),
//!         to: (-0.5, top),
//!         range: (low, top),
//!         ticks,
//!         title: Some(AxisTitle::new("h", Some("m".into()))),
//!     }));
//!     out.push(GraphicItem::new(Primitive::Group { items: entries.into_iter().collect() }).legend());
//!     out.push(
//!         GraphicItem::new(Primitive::Label {
//!             at: (0.0, top),
//!             text: "Heights".into(),
//!         })
//!         .side(LabelSide::Above),
//!     );
//!     out
//! }
//! #
//! # // A stand-in for the core: `bar-width` is 0.5, and nothing is sampled
//! # // or measured.
//! # use folio_component::{Abs, Location, Part, Scalar, Size};
//! # struct Cx;
//! # impl GraphicCx for Cx {
//! #     fn sample(&mut self, _: usize, _: &str, _: f64) -> Option<f64> { None }
//! #     fn measure(&mut self, _: &str, _: Abs) -> Option<Size> { None }
//! #     fn property(&self, _: Option<usize>, name: &str) -> Option<Value> {
//! #         (name == "bar-width").then(|| Value::Number(Scalar::new(0.5)))
//! #     }
//! # }
//! # let bar = |h: f64| {
//! #     let mut bar = Instance::new(QualifiedName::new("bar").unwrap(), Location::DETACHED);
//! #     bar.fields.push((Name::new("height").unwrap(), Value::Number(Scalar::new(h))));
//! #     bar
//! # };
//! # let mut bars = Instance::new(QualifiedName::new("bars").unwrap(), Location::DETACHED);
//! # bars.parts.push(Part::new(Name::new(folio_component::BODY).unwrap(), [bar(2.0), bar(3.5)]));
//! # assert_eq!(decl().reads.len(), 1);
//! # let graphic = draw(&bars, &mut Cx);
//! # // Two bars, an axis, a legend and a title.
//! # assert_eq!(graphic.items.len(), 5);
//! # assert!(graphic.problems.is_empty());
//! # assert!(graphic.items[3].legend);
//! # assert_eq!(graphic.items[0].within, Some(0));
//! ```

use ecow::{EcoString, EcoVec};

use crate::draw::Color;
use crate::geom::{Abs, Size};
use crate::names::{Name, QualifiedName};
use crate::runtime::View;
use crate::value::Value;

/// An element whose instances the component draws (SPEC §3.2).
///
/// It is `#[non_exhaustive]`: build one with [`GeneratorDecl::new`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct GeneratorDecl {
    /// The element, one of the component's: its instances are drawings
    /// that [`crate::Component::generate`] computes.
    pub element: Name,
    /// The stylesheet properties the generator reads (SPEC §3.2), as a
    /// lint declares the fields it reads: its component's, unqualified or
    /// qualified, and the core's (`font-size`). An unqualified name is the
    /// component's where it declares one, and else the core's. The core
    /// gives their computed values for the instance and each child
    /// ([`GraphicCx::property`]), and draws an instance again only when one
    /// of them changes. Empty by default: a generator that reads none is
    /// drawn again only when the instance's fields, children or fonts
    /// change.
    pub reads: EcoVec<QualifiedName>,
    /// Whether a unit of `y` is as long as a unit of `x` on the page, as in
    /// a `#draw`: the drawing is as tall as its width makes it, unless
    /// `height` is set. `false` by default: the units are the data's, and
    /// the drawing is two thirds as tall as it is wide.
    pub to_scale: bool,
}

impl GeneratorDecl {
    /// A generator for the component's element `element`, reading no
    /// property.
    pub fn new(element: Name) -> Self {
        Self {
            element,
            reads: EcoVec::new(),
            to_scale: false,
        }
    }

    /// The same, drawn to scale: a unit is as long along `y` as along `x`.
    pub fn to_scale(mut self) -> Self {
        self.to_scale = true;
        self
    }

    /// The same, reading the properties `names` too.
    pub fn reading(mut self, names: impl IntoIterator<Item = QualifiedName>) -> Self {
        self.reads.extend(names);
        self
    }
}

/// What the core offers a generator while it draws an instance.
pub trait GraphicCx {
    /// The value at `x` of the function that field `field` of the
    /// instance's child `child` holds (its children counted in the order
    /// [`crate::Instance::children`] gives them), such as a series' `fn`; `None`
    /// where the field holds no function of one number to one number, or
    /// the call fails.
    fn sample(&mut self, child: usize, field: &str, x: f64) -> Option<f64>;

    /// Whether field `field` of the instance's child `child` holds a
    /// function, which the view of the child leaves out. `false` by default.
    fn has_function(&self, child: usize, field: &str) -> bool {
        let _ = (child, field);
        false
    }

    /// The numbers that the function in field `field` of the instance's
    /// child `child` gives at `at`, one argument for each number of `at`:
    /// one number for a function to a number, such as a surface's height
    /// over `(x, y)`, and those of the array for a function to a point, such
    /// as a curve's `(x, y, z)` at `t`. `None` as for [`GraphicCx::sample`],
    /// which counts its samples with these, and by default.
    fn sample_at(&mut self, child: usize, field: &str, at: &[f64]) -> Option<EcoVec<f64>> {
        let _ = (child, field, at);
        None
    }

    /// The view the instance is drawn for, where it is a dynamic element
    /// (SPEC §10.5) that a live presentation draws again as its state
    /// changes. `None` as it is laid out, and by default: the instance is
    /// drawn as it starts. A drawing for a view takes the place of the one
    /// laid out only where it has the same primitives in the same order; it
    /// may move, order ([`GraphicItem::order`]) and shade
    /// ([`GraphicItem::tone`]) them, and leave the geometry of some empty.
    fn view(&self) -> Option<&View> {
        None
    }

    /// What the drawing laid out kept ([`Graphic::keep`]), where the
    /// instance is drawn again in its place for a time of an animation
    /// (SPEC §10.3), when its children may differ. `None`, the default, as
    /// it is laid out.
    fn kept(&self) -> Option<&[f64]> {
        None
    }

    /// The size of `text` set on one line at `size` in the computed font
    /// of the instance, for a generator that makes room for labels; `None`
    /// where the font cannot set it. Measuring counts as reading the
    /// instance's font properties (SPEC §3.2).
    fn measure(&mut self, text: &str, size: Abs) -> Option<Size>;

    /// The size of `text` set on one line at `size` in the computed font
    /// of the instance's child `child`, or of the instance for `None`. By
    /// default, in the instance's font ([`GraphicCx::measure`]).
    fn measure_for(&mut self, child: Option<usize>, text: &str, size: Abs) -> Option<Size> {
        let _ = child;
        self.measure(text, size)
    }

    /// The computed value of the stylesheet property `name`, one the
    /// generator declares it reads ([`GeneratorDecl::reads`]), written as
    /// the declaration writes it, for the instance's child `child`, or for
    /// the instance for `None`. The instance and its children are styled
    /// before what the generator draws exists, so nothing it draws changes
    /// these values (SPEC §3.2). `None` for a property the generator does
    /// not declare, or one the core does not know.
    fn property(&self, child: Option<usize>, name: &str) -> Option<Value> {
        let _ = (child, name);
        None
    }

    /// Whether the instance's child `child` is shown by some variants of
    /// the numbering group only: it stands in content for some variants
    /// (`#in-variant`, `#except-variant`), or a stylesheet hides it in some
    /// (`display: none`, `show-only`, `hidden`, `space`). It is
    /// drawn for every variant and left out where a variant does not show
    /// it, so what it holds should not shape what every variant shows,
    /// such as an automatic range (SPEC §6.4, §13.3). A child that no
    /// variant shows is not in the view. `false` by default.
    fn in_some_variants(&self, child: usize) -> bool {
        let _ = child;
        false
    }
}

/// What a generator draws for one instance.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Graphic {
    /// The primitives, in drawing order.
    pub items: EcoVec<GraphicItem>,
    /// What the generator could not draw, each a warning at the instance
    /// or at one of its children.
    pub problems: EcoVec<GraphicProblem>,
    /// How long a unit along `x` and one along `y` are on the page, for a
    /// graphic drawn to a scale of its own, such as a plot whose values
    /// fall on the squares of graph paper: `width`, `height` and `aspect`
    /// do not size it (SPEC §9.2). `None`, the default, for one they size.
    pub unit: Option<(Abs, Abs)>,
    /// Its own centre, in its coordinates, which `align: center` puts in
    /// the middle of its line and `align-point: center` level with the text
    /// (SPEC §7.1). `None`, the default: the middle of its box.
    pub center: Option<(f64, f64)>,
    /// The height, in its coordinates, that stands on the baseline of its
    /// line (SPEC §7.1). `None`, the default: its foot.
    pub baseline: Option<f64>,
    /// Two opposite corners of a rectangle, in its coordinates, that its box
    /// holds whatever its primitives reach, and that `width` and `height`
    /// size with them, such as the room a drawing takes as it turns.
    /// `None`, the default, for the box of its primitives alone.
    pub extent: Option<(GraphicPoint, GraphicPoint)>,
    /// Numbers that a drawing made in its place at another time of an
    /// animation reads again ([`GraphicCx::kept`]), such as the point a
    /// turned drawing turns about. Empty by default.
    pub kept: EcoVec<f64>,
}

impl Graphic {
    /// A graphic with no primitives.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a primitive.
    pub fn push(&mut self, item: GraphicItem) {
        self.items.push(item);
    }

    /// Draws it to a scale of its own: a unit along `x` is `x` long on the
    /// page and one along `y` is `y` long, both above zero.
    pub fn set_unit(&mut self, x: Abs, y: Abs) {
        self.unit = Some((x, y));
    }

    /// Gives it a centre of its own at `(x, y)`.
    pub fn set_center(&mut self, x: f64, y: f64) {
        self.center = Some((x, y));
    }

    /// Gives it a baseline of its own at the height `y`.
    pub fn set_baseline(&mut self, y: f64) {
        self.baseline = Some(y);
    }

    /// Keeps room for the rectangle between two opposite corners.
    pub fn set_extent(&mut self, from: GraphicPoint, to: GraphicPoint) {
        self.extent = Some((from, to));
    }

    /// Keeps numbers for the drawings made in its place at other times of an
    /// animation.
    pub fn keep(&mut self, numbers: &[f64]) {
        self.kept = numbers.into();
    }

    /// Reports a problem at child `within`, or at the instance.
    pub fn problem(&mut self, within: Option<usize>, message: impl Into<EcoString>) {
        self.problems.push(GraphicProblem {
            within,
            message: message.into(),
        });
    }
}

/// A problem a generator reports: a warning at the instance, or at one of
/// its children.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct GraphicProblem {
    /// The child it concerns, by its place among the instance's children;
    /// `None` for the instance.
    pub within: Option<usize>,
    /// What is wrong.
    pub message: EcoString,
}

/// A primitive a generator draws, with where it goes and how rules address
/// it.
///
/// It is `#[non_exhaustive]`: build one with [`GraphicItem::new`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct GraphicItem {
    /// The child of the instance it is drawn inside, so that it takes the
    /// child's style (a series' line inside its `series`), by its place
    /// among the instance's children; `None` for the instance itself.
    /// Inside a group ([`Primitive::Group`]) it is drawn where the group
    /// is, but still takes that child's computed style and palette colour
    /// (a legend's sample of a series), and is left out where a variant
    /// does not show the child, hidden where it shows it as a space.
    pub within: Option<usize>,
    /// An element of the component it is wrapped in, so that rules address
    /// it by name (`gridline`); `None` for none. The element must be one
    /// the component declares, with a body of blocks.
    pub element: Option<Name>,
    /// Its classes, space-separated, as `class:` gives them.
    pub class: Option<EcoString>,
    /// Its label (`label:`, SPEC §9.1), set beside it as a drawing's own
    /// primitives' labels are; `None` for none. A label primitive
    /// ([`Primitive::Label`], [`Primitive::Text`]) has its text instead,
    /// and a group ([`Primitive::Group`]) takes none: the core leaves it
    /// out with a warning.
    pub label: Option<LabelText>,
    /// For an axis ([`Primitive::Axis`]), the values of its minor ticks:
    /// shorter ticks without numbers, which the core styles as the axis's
    /// part `minor-tick` and hides unless a rule shows them (SPEC §9.1).
    /// Empty by default, and for any other primitive.
    pub minor_ticks: EcoVec<f64>,
    /// The side of its anchor its label prefers (`label-side:`, SPEC §9.3), as
    /// a primitive's label or a label primitive's text; `None` for the
    /// kind's own. A `label-side` a rule sets wins over it.
    pub side: Option<LabelSide>,
    /// For a group ([`Primitive::Group`]), whether it is a legend
    /// (`legend: true`, SPEC §9.3): the core lays what it holds out as a
    /// block of entries, each a sample and a label, in a corner of the
    /// drawing that `legend-position` names. `false` by default; any other
    /// primitive marked so is drawn as an ordinary one, with a warning.
    pub legend: bool,
    /// Whether it is drawn over the drawing's other primitives, wherever it
    /// stands among them, as the points of a data series are over every
    /// line of a plot: those on top are drawn after the others, in their
    /// order, and only legends ([`Self::legend`]) after them. Its place in
    /// the document, by which selectors count (`:nth`), stays.
    /// For a group, all it holds is on top. `false` by default.
    pub on_top: bool,
    /// Its place in the order the drawing's primitives are drawn in,
    /// wherever they stand in the document: those of a lower order first,
    /// and those of one order as they stand. It orders the primitives on
    /// top ([`Self::on_top`]) among themselves, and the others. 0 by default.
    /// A group's own has no effect: each primitive it holds has its own.
    pub order: f64,
    /// For text at a point ([`Primitive::Text`], [`Primitive::Label`]), the
    /// way from the point that it stands, `y` up: its box clears the point by
    /// `label-gap`, wherever around it that is, as the name of a vector
    /// stands beyond its tip. A `label-side` a rule sets wins over it.
    /// `None`, the default, for [`Self::side`].
    pub towards: Option<GraphicPoint>,
    /// For text that stands some way from its point ([`Self::towards`]),
    /// whether the point is marked with a symbol that another primitive
    /// draws there: its box clears a circle as wide as its own style's
    /// `symbol-size`, and then `label-gap`. `false` by default.
    pub marked: bool,
    /// How much lighter (above 0, white at 1) or darker (below 0, black at
    /// -1) its fill is than its style's, as a face turned to or from the
    /// light. 0, the style's own colour, by default.
    pub tone: f64,
    /// Whether it draws nothing in this view, as the name of a point that
    /// something hides. It keeps its place among the drawing's primitives and
    /// its room, so that another view may show it. A group's own has no
    /// effect. `false` by default.
    pub held_back: bool,
    /// The primitive.
    pub primitive: Primitive,
}

impl GraphicItem {
    /// A primitive drawn in the instance itself, unwrapped and without
    /// classes.
    pub fn new(primitive: Primitive) -> Self {
        Self {
            within: None,
            element: None,
            class: None,
            label: None,
            minor_ticks: EcoVec::new(),
            side: None,
            legend: false,
            on_top: false,
            order: 0.0,
            towards: None,
            marked: false,
            tone: 0.0,
            held_back: false,
            primitive,
        }
    }

    /// The same, its label preferring `side` of its anchor.
    pub fn side(mut self, side: LabelSide) -> Self {
        self.side = Some(side);
        self
    }

    /// The same, as a legend: for a group of entries, each a group of a
    /// sample primitive and a label.
    pub fn legend(mut self) -> Self {
        self.legend = true;
        self
    }

    /// The same, drawn over the drawing's other primitives.
    pub fn on_top(mut self) -> Self {
        self.on_top = true;
        self
    }

    /// The same, drawn in the place `order` gives it.
    pub fn order(mut self, order: f64) -> Self {
        self.order = order;
        self
    }

    /// The same, text that stands `way` from its point.
    pub fn towards(mut self, way: GraphicPoint) -> Self {
        self.towards = Some(way);
        self
    }

    /// The same, text that clears the symbol that marks its point where
    /// `marked`.
    pub fn marked(mut self, marked: bool) -> Self {
        self.marked = marked;
        self
    }

    /// The same, its fill lighter or darker than its style's.
    pub fn tone(mut self, tone: f64) -> Self {
        self.tone = tone;
        self
    }

    /// The same, drawing nothing in this view where `held_back`.
    pub fn held_back(mut self, held_back: bool) -> Self {
        self.held_back = held_back;
        self
    }

    /// The same, with minor ticks at `values`, for an axis.
    pub fn minor_ticks(mut self, values: impl IntoIterator<Item = f64>) -> Self {
        self.minor_ticks.extend(values);
        self
    }

    /// The same, labelled.
    pub fn label(mut self, label: impl Into<LabelText>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// The same, drawn inside the instance's child `child`, or inside a
    /// group, drawn where the group is with the child's style.
    pub fn within(mut self, child: usize) -> Self {
        self.within = Some(child);
        self
    }

    /// The same, wrapped in the component's element `element`.
    pub fn wrapped(mut self, element: Name) -> Self {
        self.element = Some(element);
        self
    }

    /// The same, with classes.
    pub fn class(mut self, class: impl Into<EcoString>) -> Self {
        self.class = Some(class.into());
        self
    }
}

/// The side of its anchor a label prefers (SPEC §9.3), as `label-side`
/// names it.
///
/// It is `#[non_exhaustive]`: a `match` on it needs a `_` arm.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum LabelSide {
    /// Centred on the anchor.
    Center,
    /// Above it.
    Above,
    /// Below it.
    Below,
    /// To its left.
    Left,
    /// To its right.
    Right,
    /// Above and to the left.
    AboveLeft,
    /// Above and to the right.
    AboveRight,
    /// Below and to the left.
    BelowLeft,
    /// Below and to the right.
    BelowRight,
}

impl LabelSide {
    /// Its name, as the property and the field `label-side` write it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Center => "center",
            Self::Above => "above",
            Self::Below => "below",
            Self::Left => "left",
            Self::Right => "right",
            Self::AboveLeft => "above-left",
            Self::AboveRight => "above-right",
            Self::BelowLeft => "below-left",
            Self::BelowRight => "below-right",
        }
    }
}

/// A point in a drawing's own coordinates, `y` growing upwards.
pub type GraphicPoint = (f64, f64);

/// A graphic primitive of SPEC §9.1, in the drawing's own coordinates.
///
/// It is `#[non_exhaustive]`: a `match` on it needs a `_` arm, so that a
/// kind added later breaks no component. Generators build its variants with
/// literals, so their fields are frozen for interface version 1: anything
/// more a primitive takes comes as a field of [`GraphicItem`] or a new
/// variant (see the module's Stability section).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Primitive {
    /// A line through points (`path`).
    Path {
        /// The points.
        points: EcoVec<GraphicPoint>,
        /// Whether it returns to its first point.
        closed: bool,
        /// Whether it is a smooth curve through them.
        smooth: bool,
    },
    /// An axis from one point to another, with ticks at values across its
    /// range (`axis`).
    Axis {
        /// Its start.
        from: GraphicPoint,
        /// Its end.
        to: GraphicPoint,
        /// The values at its start and end.
        range: (f64, f64),
        /// The values with ticks, each labelled with its number.
        ticks: EcoVec<f64>,
        /// Its title, set at its end.
        title: Option<AxisTitle>,
    },
    /// Text at a point (`label`).
    Label {
        /// The point.
        at: GraphicPoint,
        /// The text.
        text: EcoString,
    },
    /// A shape (`shape`): a rectangle, circle, ellipse, polygon or
    /// polyline.
    Shape {
        /// Its geometry.
        geometry: Geometry,
    },
    /// An arrow through points, with a head at its last (`arrow`).
    Arrow {
        /// The points, at least two.
        points: EcoVec<GraphicPoint>,
    },
    /// Primitives drawn and styled together (`group`): a rule on the
    /// group reaches what it holds (SPEC §9.2). What it holds is drawn
    /// where the group is; an item with a `within` takes that child's
    /// style instead of the group's ([`GraphicItem::within`]).
    Group {
        /// What it holds, in drawing order.
        items: EcoVec<GraphicItem>,
    },
    /// Text whose words may hold inline maths and quantities, at a point
    /// (`label`), set as content in the document's fonts (SPEC §9.3).
    Text {
        /// The point.
        at: GraphicPoint,
        /// The text.
        text: LabelText,
    },
    /// Straight lines through several rows of points, as one primitive
    /// (`path`): the pieces of a line that something in front interrupts, or
    /// of a face that something in front covers in part. It may have no
    /// row, and then draws nothing.
    Contours {
        /// The rows of points, each a line of its own.
        contours: EcoVec<EcoVec<GraphicPoint>>,
        /// Whether each returns to its first point: together they are then
        /// filled, and their outlines are not drawn, as they are where the
        /// face is cut. Otherwise they are lines, which are not filled.
        closed: bool,
        /// Whether the first row starts where the whole line does, and so
        /// has its `tail`, and whether the last ends where it ends, and so
        /// has its `head`.
        ends: (bool, bool),
    },
    /// Graph paper between two opposite corners (`grid-paper`), its lines
    /// counted from the first: the levels of its `grid-levels`, at their
    /// printed size ([`GridLevel`]). It fills the box between them, its far
    /// squares cut where they do not fit.
    GridPaper {
        /// The corner its lines are counted from.
        from: GraphicPoint,
        /// The corner across it.
        to: GraphicPoint,
    },
}

/// A level of a grid (SPEC §9.2): what `grid-levels` and `background-grid`
/// list, finest first, each a spacing and, optionally, its line.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct GridLevel {
    /// How far apart its lines are on the page.
    pub spacing: Abs,
    /// How wide its lines are, where the value says.
    pub width: Option<Abs>,
    /// The colour of its lines, where the value says.
    pub color: Option<Color>,
    /// The dash style of its lines, where the value says: `solid`,
    /// `dashed` or `dotted`.
    pub dash: Option<EcoString>,
}

impl GridLevel {
    /// The least distance between a level's lines.
    pub const MIN_SPACING_MM: f64 = 0.5;
    /// The widest line a level takes, in points: a length after a spacing
    /// that is wider is a mistake, such as levels written coarsest first.
    pub const MAX_WIDTH_PT: f64 = 2.0;

    /// The levels a computed value lists, `none` for no level: a length
    /// that is more than the level's before it starts the next, and one
    /// that is less is the width of its line, so `2mm 0.3pt, 10mm 0.6pt`
    /// is two levels and so is `2mm, 10mm`. An error says what is wrong
    /// with the value, for a diagnostic.
    pub fn list(value: &Value) -> Result<EcoVec<Self>, EcoString> {
        let mut out = EcoVec::new();
        if *value != Value::None {
            Self::read(value, &mut out)?;
        }
        Ok(out)
    }

    fn read(value: &Value, out: &mut EcoVec<Self>) -> Result<(), EcoString> {
        let wrong = || {
            EcoString::from(
                "a grid is a list of levels, finest first, each the distance between its lines \
                 and, optionally, their width, colour and style: `2mm 0.3pt #c4c4c4, 10mm 0.6pt \
                 #808080`",
            )
        };
        if let Value::Array(items) = value {
            return items.iter().try_for_each(|item| Self::read(item, out));
        }
        let start = |spacing: Abs| {
            if spacing < Abs::mm(Self::MIN_SPACING_MM) {
                return Err(EcoString::from(format!(
                    "the lines of a grid are at least {}mm apart",
                    Self::MIN_SPACING_MM
                )));
            }
            Ok(Self {
                spacing,
                width: None,
                color: None,
                dash: None,
            })
        };
        let first = out.is_empty();
        match (value, out.make_mut().last_mut()) {
            (Value::Length(length), _) if first => out.push(start(*length)?),
            (Value::Length(length), Some(last)) if *length > last.spacing => {
                out.push(start(*length)?);
            }
            (Value::Length(length), Some(last)) if last.width.is_none() => {
                if *length <= Abs::zero() || length.to_pt() > Self::MAX_WIDTH_PT {
                    return Err(format!(
                        "a grid's levels are written finest first, and the line of a level is \
                         above 0 and at most {}pt wide",
                        Self::MAX_WIDTH_PT
                    )
                    .into());
                }
                last.width = Some(*length);
            }
            (Value::Color(color), Some(last)) if last.color.is_none() => last.color = Some(*color),
            (Value::Keyword(word), Some(last)) if last.dash.is_none() => {
                last.dash = Some(dash_style(word.as_str()).ok_or_else(wrong)?);
            }
            // Content writes a keyword as text.
            (Value::Str(word), Some(last)) if last.dash.is_none() => {
                last.dash = Some(dash_style(word).ok_or_else(wrong)?);
            }
            _ => return Err(wrong()),
        }
        Ok(())
    }
}

/// A dash style's name, if `word` is one.
fn dash_style(word: &str) -> Option<EcoString> {
    matches!(word, "solid" | "dashed" | "dotted").then(|| word.into())
}

/// The geometry of a [`Primitive::Shape`] (SPEC §9.1), in the drawing's own
/// coordinates.
///
/// It is `#[non_exhaustive]`: a `match` on it needs a `_` arm.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Geometry {
    /// A rectangle by two opposite corners: `rect(a, b)`.
    Rect(GraphicPoint, GraphicPoint),
    /// A circle by its centre and radius: `circle(c, r)`.
    Circle(GraphicPoint, f64),
    /// An ellipse by its centre and its radii along `x` and `y`:
    /// `ellipse(c, rx, ry)`.
    Ellipse(GraphicPoint, f64, f64),
    /// A closed polygon by its corners, at least three: `polygon(..)`.
    Polygon(EcoVec<GraphicPoint>),
    /// An open line by its points, at least two: `polyline(..)`.
    Polyline(EcoVec<GraphicPoint>),
}

/// Text that a generator draws as content (SPEC §9.3): words, inline maths
/// and quantities, in order, set as one paragraph of the build.
///
/// It is `#[non_exhaustive]`: build one with [`LabelText::new`] and its
/// methods, or from a string.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct LabelText {
    /// Its pieces, in order.
    pub pieces: EcoVec<LabelPiece>,
}

impl LabelText {
    /// Empty text.
    pub fn new() -> Self {
        Self::default()
    }

    /// The same, followed by a piece.
    pub fn piece(mut self, piece: LabelPiece) -> Self {
        self.pieces.push(piece);
        self
    }

    /// The same, followed by plain text.
    pub fn text(mut self, text: impl Into<EcoString>) -> Self {
        self.pieces.push(LabelPiece::Text(text.into()));
        self
    }

    /// The same, followed by an inline formula written in native maths, as
    /// between `$..$`: `"v = 4.9 t"`.
    pub fn math(mut self, source: impl Into<EcoString>) -> Self {
        self.pieces.push(LabelPiece::Math(source.into()));
        self
    }

    /// The same, followed by a quantity, as `qty(value, unit)` sets it: its
    /// value in the number format of its language and its unit as units
    /// are set (SPEC §4.4); `None` for a number alone.
    pub fn quantity(mut self, value: f64, unit: Option<EcoString>) -> Self {
        self.pieces.push(LabelPiece::Quantity { value, unit });
        self
    }
}

impl From<&str> for LabelText {
    fn from(text: &str) -> Self {
        Self::new().text(text)
    }
}

impl From<EcoString> for LabelText {
    fn from(text: EcoString) -> Self {
        Self::new().text(text)
    }
}

/// A piece of [`LabelText`].
///
/// It is `#[non_exhaustive]`: a `match` on it needs a `_` arm.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum LabelPiece {
    /// Plain text.
    Text(EcoString),
    /// An inline formula in native maths, as between `$..$`.
    Math(EcoString),
    /// A quantity: a value and its unit, as `unit(..)` writes it.
    Quantity {
        /// The value.
        value: f64,
        /// The unit; `None` for a number alone.
        unit: Option<EcoString>,
    },
    /// The content of a field of one of the instance's children, such as
    /// the `label` written in a vector: nothing where it holds none.
    Field {
        /// The child, by its place among the instance's children.
        child: usize,
        /// The field.
        field: Name,
    },
}

/// The title of an axis: a quantity and its unit (SPEC §13.3), which the
/// core sets as `t / s` or `t (s)` by its [`AxisTitleForm`], the quantity
/// as a variable of maths and the unit as units are set (§4.4).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct AxisTitle {
    /// The quantity's symbol: `v`.
    pub quantity: EcoString,
    /// Its unit, as `unit(..)` writes it: `m s^-1`; `None` for a quantity
    /// without one.
    pub unit: Option<EcoString>,
    /// How the quantity and its unit are joined, which a generator may
    /// take from a property it declares (`axis-title-form`); a slash by
    /// default.
    pub form: AxisTitleForm,
}

impl AxisTitle {
    /// The title of a quantity in a unit, with a slash between them.
    pub fn new(quantity: impl Into<EcoString>, unit: Option<EcoString>) -> Self {
        Self {
            quantity: quantity.into(),
            unit,
            form: AxisTitleForm::Slash,
        }
    }

    /// The same, in the form `form`.
    pub fn form(mut self, form: AxisTitleForm) -> Self {
        self.form = form;
        self
    }
}

/// How an axis title joins its quantity and unit (SPEC §13.3).
///
/// It is `#[non_exhaustive]`: a `match` on it needs a `_` arm.
#[derive(Debug, Copy, Clone, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AxisTitleForm {
    /// `v / m s⁻¹`.
    #[default]
    Slash,
    /// `v (m s⁻¹)`.
    Parentheses,
}

impl AxisTitleForm {
    /// The form a keyword names, as a property's value writes it: `slash`
    /// or `parentheses`.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "slash" => Some(Self::Slash),
            "parentheses" => Some(Self::Parentheses),
            _ => None,
        }
    }
}
