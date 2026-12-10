//! The plot component of Folio (SPEC §13.3): function and data plots,
//! drawn as graphic primitives through the graphic-generator extension
//! point (§3.2).
//!
//! It adds, in the namespace `plot` (a call of the namespace, `#plot(..)`,
//! makes its element `plot`):
//!
//! - **Elements** ([`schemas`]): `plot(x:, y:, alt:)`, whose axes take a
//!   range and optionally a quantity and its unit (`x: (0, 4, "t", "s")`),
//!   `series(fn:, domain:)` for a function and `series(data:, x:, y:)` for
//!   rows of data such as `csv(..)` reads, with `errors:` and `xerrors:`
//!   naming the columns of each point's errors; and the wrappers the
//!   generator makes: `gridline` round the lines of graph paper, `point`
//!   round each data point, which carries its symbol, and `errorbar` round
//!   each error bar.
//! - **A generator** ([`draw`]): a plot's axes with ticks at round
//!   values and titles, its gridlines, and a line through each series:
//!   a data series through its points, a function sampled adaptively,
//!   more densely where it bends at the resolution of print, its line
//!   broken where the function jumps or is undefined.
//! - **A default stylesheet** (`src/plot.fsty`): series in a palette of
//!   colours, axes in ink, gridlines hidden until a rule shows them.
//!
//! Every part is a graphic primitive inside its element (a series' line
//! inside its `series`, a gridline inside a `gridline`), so stylesheet
//! rules style it: `series.measured { stroke: none; symbol: cross 3pt; }`,
//! `plot gridline { display: block; }`.
//!
//! The component depends only on `folio-component` (SPEC §2.2), and is
//! versioned with the compiler.

#![forbid(unsafe_code)]

mod draw;

pub use self::draw::draw;

use ecow::{EcoString, EcoVec};
use folio_component::{
    Body, Component, ComponentManifest, ComponentName, ContentKind, Declarations, ElementKind,
    ElementSchema, FieldDecl, FieldType, GeneratorDecl, Graphic, GraphicCx, Instance, Name, Target,
    Value,
};

/// The component's name, which is also its namespace.
pub const NAME: &str = "plot";
/// The plot element, which the component draws.
pub const PLOT: &str = "plot";
/// A series of a plot.
pub const SERIES: &str = "series";
/// The element that wraps each gridline.
pub const GRIDLINE: &str = "gridline";
/// The element that wraps each point of a data series, which carries its
/// symbol.
pub const POINT: &str = "point";
/// The element that wraps each error bar of a data series.
pub const ERRORBAR: &str = "errorbar";

/// The default stylesheet.
const SHEET: &str = include_str!("plot.fsty");

/// The plot component.
#[derive(Debug, Default, Copy, Clone)]
pub struct Plot;

impl Plot {
    /// The plot component.
    pub fn new() -> Self {
        Self
    }
}

impl Component for Plot {
    fn manifest(&self) -> ComponentManifest {
        let version = semver::Version::parse(env!("CARGO_PKG_VERSION"))
            .expect("the crate's version is semver");
        ComponentManifest::new(
            ComponentName::new(NAME).expect("`plot` is a component name"),
            version,
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut declarations = Declarations::new();
        declarations.elements = schemas();
        declarations.stylesheet = Some(EcoString::from(SHEET));
        declarations.generators = EcoVec::from([GeneratorDecl::new(name(PLOT))]);
        declarations
    }

    fn generate(
        &self,
        element: &str,
        instance: &Instance,
        cx: &mut dyn GraphicCx,
    ) -> Option<Graphic> {
        (element == PLOT).then(|| draw(instance, cx))
    }
}

/// The schemas of the component's elements.
pub fn schemas() -> EcoVec<ElementSchema> {
    let optional = |field: &str, ty| FieldDecl::with_default(name(field), ty, Value::None);

    let mut plot = ElementSchema::new(name(PLOT), ElementKind::Block);
    plot.fields = EcoVec::from([
        // `(min, max)`, `(min, max, quantity)` or `(min, max, quantity,
        // unit)`; `auto` for a range from the data.
        optional("x", FieldType::Any),
        optional("y", FieldType::Any),
        optional("alt", FieldType::Str),
    ]);
    plot.body = Body::Content(ContentKind::Blocks);

    let mut series = ElementSchema::new(name(SERIES), ElementKind::Block);
    series.fields = EcoVec::from([
        optional("fn", FieldType::Function),
        optional("domain", FieldType::Array(Box::new(FieldType::Number))),
        optional("data", FieldType::Any),
        optional("x", FieldType::Str),
        optional("y", FieldType::Str),
        // The columns (or keys) of the data that hold each point's error
        // along y and along x: a bar from the value less it to the value
        // plus it.
        optional("errors", FieldType::Str),
        optional("xerrors", FieldType::Str),
    ]);
    // The line the generator draws joins the body.
    series.body = Body::Content(ContentKind::Blocks);

    // The wrappers the generator makes: rules address what they hold by
    // their names (`plot gridline`, `series.measured point`).
    let wrapper = |element: &str| {
        let mut schema = ElementSchema::new(name(element), ElementKind::Block);
        schema.body = Body::Content(ContentKind::Blocks);
        schema
    };

    EcoVec::from([
        plot,
        series,
        wrapper(GRIDLINE),
        wrapper(POINT),
        wrapper(ERRORBAR),
    ])
}

fn name(text: &str) -> Name {
    Name::new(text).expect("the plot component's names are identifiers")
}
