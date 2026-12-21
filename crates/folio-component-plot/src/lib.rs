//! The plot component of Folio (SPEC §13.3): function and data plots,
//! drawn as graphic primitives through the graphic-generator extension
//! point (§3.2).
//!
//! It adds, in the namespace `plot` (a call of the namespace, `#plot(..)`,
//! makes its element `plot`):
//!
//! - **Elements** ([`schemas`]): `plot(x:, y:, alt:)`, whose axes take a
//!   range and optionally a quantity and its unit (`x: (0, 4, "t", "s")`),
//!   and `square:`, which draws it to the scale of graph paper, a square
//!   of its coarsest level worth so much along each axis;
//!   `series(fn:, domain:)` for a function and `series(data:, x:, y:)` for
//!   rows of data such as `csv(..)` reads, with `errors:` and `xerrors:`
//!   naming the columns of each point's errors, `kind: "bar"` for bars at
//!   numbers or categories, side by side or stacked, and
//!   `kind: "histogram"` for a histogram of a column, by counts or
//!   frequency densities; and the wrappers the
//!   generator makes: `gridline` round the lines at its ticks, `point`
//!   round each data point, which carries its symbol, and `errorbar` round
//!   each error bar.
//! - **A generator** ([`draw`]): a plot's axes with ticks at round
//!   values and titles, its gridlines, and a line through each series:
//!   a data series through its points, a function sampled adaptively,
//!   more densely where it bends at the resolution of print, its line
//!   broken where the function jumps or is undefined.
//! - **A default stylesheet** (`src/plot.fsty`): series in a palette of
//!   colours, axes in ink, gridlines and graph paper (`grid-paper`)
//!   hidden until a rule shows them.
//!
//! Every part is a graphic primitive inside its element (a series' line
//! inside its `series`, a gridline inside a `gridline`), so stylesheet
//! rules style it: `series.measured { stroke: none; symbol: cross 3pt; }`,
//! `plot gridline { display: block; }`.
//!
//! The component depends only on `folio-component` (SPEC §2.2), and is
//! versioned with the compiler.

#![forbid(unsafe_code)]

mod bars;
mod draw;
mod fits;

pub use self::draw::draw;

use ecow::{EcoString, EcoVec};
use folio_component::{
    AffordanceDecl, Body, Component, ComponentManifest, ComponentName, ContentKind, Declarations,
    ElementKind, ElementSchema, FieldAffordance, FieldDecl, FieldType, GeneratorDecl, Graphic,
    GraphicCx, Instance, Name, PropertyDecl, PropertyType, QualifiedName, Target, Value, Widget,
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
/// A fit of a model to a data series, and the element that wraps its
/// curve inside the series.
pub const FIT: &str = "fit";
/// The element that wraps a plot's legend: an entry for each series and
/// fit that has a `name`.
pub const LEGEND: &str = "legend";
/// The property that sets a fit's equation beside its curve.
pub const SHOW_EQUATION: &str = "show-equation";
/// The property that places a plot's axes: `left-bottom`, `box` or
/// `crossing`, a property the plot reads in the Style stage (D-1139-2 = C).
pub const AXIS_STYLE: &str = "axis-style";
/// The core's property that gives graph paper its levels, whose coarsest
/// a plot's `square` counts in (D-1337-2).
pub const GRID_LEVELS: &str = "grid-levels";
/// The property that joins an axis title's quantity and unit: `slash`
/// (`v / m s⁻¹`) or `parentheses` (`v (m s⁻¹)`).
pub const AXIS_TITLE_FORM: &str = "axis-title-form";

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
        declarations.properties = EcoVec::from([
            // Whether a fit sets its equation beside its curve.
            PropertyDecl::new(name(SHOW_EQUATION), PropertyType::Bool, Value::Bool(false)),
            // Where a plot's axes stand.
            PropertyDecl::new(
                name(AXIS_STYLE),
                PropertyType::Keyword(EcoVec::from([
                    name("left-bottom"),
                    name("box"),
                    name("crossing"),
                ])),
                Value::Keyword(name("left-bottom")),
            ),
            // How its axis titles join a quantity and its unit.
            PropertyDecl::new(
                name(AXIS_TITLE_FORM),
                PropertyType::Keyword(EcoVec::from([name("slash"), name("parentheses")])),
                Value::Keyword(name("slash")),
            ),
        ]);
        declarations.generators = EcoVec::from([GeneratorDecl::new(name(PLOT)).reading(
            [SHOW_EQUATION, AXIS_STYLE, AXIS_TITLE_FORM, GRID_LEVELS]
                .map(|p| QualifiedName::new(p).expect("a property name")),
        )]);
        // A series' rows are picked from the project's data files (#160).
        declarations.affordances = EcoVec::from([AffordanceDecl::new(name(SERIES))
            .with_field(FieldAffordance::new(name("data"), Widget::DataFile))]);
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
        // What a square of the coarsest level of its `grid-levels` is worth
        // along x and y: the plot is drawn to that scale, whatever `width` says,
        // its ranges whole squares with a tick at each (D-1337-2).
        optional("square", FieldType::Array(Box::new(FieldType::Number))),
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
        // What the series draws: a line through its points (`line`, by
        // default), a bar at each x (`bar`), or a histogram of the values
        // of its column `x` (`histogram`).
        optional(
            "kind",
            FieldType::Choice(EcoVec::from([
                "line".into(),
                "bar".into(),
                "histogram".into(),
            ])),
        ),
        // A bar series that stacks its bars on those of the bar series
        // before it that stack.
        FieldDecl::with_default(name("stack"), FieldType::Bool, Value::Bool(false)),
        // A histogram's bins: how many (`8`), or their edges (`(0, 10,
        // 20, 40)`); or their width.
        optional("bins", FieldType::Any),
        optional("bin-width", FieldType::Number),
        // A histogram whose bars are frequency densities, the count over
        // the bin's width, rather than counts.
        FieldDecl::with_default(name("density"), FieldType::Bool, Value::Bool(false)),
        // What the plot's legend calls the series; a series without one
        // has no entry there.
        optional("name", FieldType::Str),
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

    // A fit: the series it fits, by its class (`of: "measured"`), its
    // model, the x values its curve spans, and the significant figures of
    // its equation. Its curve is drawn inside the series, wrapped in a
    // `fit`, so that a variant that hides the series hides its fit.
    let mut fit = ElementSchema::new(name(FIT), ElementKind::Block);
    fit.fields = EcoVec::from([
        optional("of", FieldType::Str),
        FieldDecl::with_default(
            name("model"),
            FieldType::Choice(fits::Model::NAMES.iter().map(|&n| n.into()).collect()),
            Value::Str("linear".into()),
        ),
        optional("domain", FieldType::Array(Box::new(FieldType::Number))),
        FieldDecl::with_default(name("digits"), FieldType::Int, Value::Int(3)),
        // What the plot's legend calls the fit; a fit without one has no
        // entry there.
        optional("name", FieldType::Str),
    ]);
    fit.body = Body::Content(ContentKind::Blocks);

    EcoVec::from([
        plot,
        series,
        fit,
        wrapper(GRIDLINE),
        wrapper(POINT),
        wrapper(ERRORBAR),
        wrapper(LEGEND),
    ])
}

fn name(text: &str) -> Name {
    Name::new(text).expect("the plot component's names are identifiers")
}
