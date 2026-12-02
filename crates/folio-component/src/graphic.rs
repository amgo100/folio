//! The graphic-generator extension point (SPEC §3.2, §9, §13.3): an element
//! of a component that the component draws, as graphic primitives computed
//! from its fields, its children's fields and their data.
//!
//! The core calls the generator when it evaluates an instance of the
//! element, with a view of the instance ([`crate::Instance`]) and a context
//! ([`GraphicCx`]) through which the generator samples the functions its
//! instances hold and measures text. What the generator returns
//! ([`Graphic`]) is plain data: primitives in the drawing's own
//! coordinates, each placed in the instance itself or inside one of its
//! children, optionally wrapped in an element of the component so that
//! stylesheet rules address it (`plot gridline { .. }`). The core turns
//! them into the built-in graphic primitives of §9.1, which stylesheets
//! style and the core lays out as a drawing.

use ecow::{EcoString, EcoVec};

use crate::geom::{Abs, Size};
use crate::names::Name;

/// An element whose instances the component draws (SPEC §3.2).
///
/// It is `#[non_exhaustive]`: build one with [`GeneratorDecl::new`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct GeneratorDecl {
    /// The element, one of the component's: its instances are drawings
    /// that [`crate::Component::generate`] computes.
    pub element: Name,
}

impl GeneratorDecl {
    /// A generator for the component's element `element`.
    pub fn new(element: Name) -> Self {
        Self { element }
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

    /// The size of `text` set on one line at `size` in the initial text
    /// font (SPEC §2.5), for a generator that makes room for labels;
    /// `None` where the font cannot set it.
    fn measure(&mut self, text: &str, size: Abs) -> Option<Size>;

    /// Whether the instance's child `child` stands in content for some
    /// variants only (`#in-variant`, `#except-variant`): it is drawn for
    /// every variant and left out where a variant does not show it, so
    /// what it holds should not shape what every variant shows, such as
    /// an automatic range (SPEC §6.4). `false` by default.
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
    pub within: Option<usize>,
    /// An element of the component it is wrapped in, so that rules address
    /// it by name (`gridline`); `None` for none. The element must be one
    /// the component declares, with a body of blocks.
    pub element: Option<Name>,
    /// Its classes, space-separated, as `class:` gives them.
    pub class: Option<EcoString>,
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
            primitive,
        }
    }

    /// The same, drawn inside the instance's child `child`.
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

/// A point in a drawing's own coordinates, `y` growing upwards.
pub type GraphicPoint = (f64, f64);

/// A graphic primitive of SPEC §9.1, in the drawing's own coordinates.
///
/// It is `#[non_exhaustive]`: a `match` on it needs a `_` arm, so that a
/// kind added later breaks no component.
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
}

/// The title of an axis: a quantity and its unit (SPEC §13.3), which the
/// core sets as `t / s`, the quantity as a variable of maths and the unit
/// as units are set (§4.4).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct AxisTitle {
    /// The quantity's symbol: `v`.
    pub quantity: EcoString,
    /// Its unit, as `unit(..)` writes it: `m s^-1`; `None` for a quantity
    /// without one.
    pub unit: Option<EcoString>,
}

impl AxisTitle {
    /// The title of a quantity in a unit.
    pub fn new(quantity: impl Into<EcoString>, unit: Option<EcoString>) -> Self {
        Self {
            quantity: quantity.into(),
            unit,
        }
    }
}
