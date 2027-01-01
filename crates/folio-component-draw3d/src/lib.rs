//! The 3D drawing component of Folio (SPEC §13.11): `#draw3d`, a drawing of
//! what stands in space, seen from a direction and drawn as graphic
//! primitives through the graphic-generator extension point (§3.2).
//!
//! It adds, in the namespace `draw3d`:
//!
//! - **Elements** ([`schemas`]): `draw3d(azimuth:, elevation:, rotate:,
//!   views:)`,
//!   and what it holds, given by points `(x, y, z)`, `z` upwards: the lines
//!   `vector`, `curve` and `axes`; the bodies `face`, `cuboid`, `sphere`,
//!   `cylinder`, `cone` and `surface`; and `spot`, a dot with a label.
//! - **A generator**: the drawing as it is seen from far away (a parallel
//!   projection), each body without what stands before it, each line cut
//!   where a body hides it. All of it is lines and fills, so that it is as
//!   sharp as any drawing and stylesheet rules style it.
//! - **A behaviour** ([`Turning`]): with `rotate: true`, a drag turns it in a
//!   live presentation, and so do the arrow keys once Tab has reached it
//!   and the steps and buttons of the `views` it names.
//!   Without it, the drawing takes no pointer and no keys.
//! - **A default stylesheet** (`src/draw3d.fsty`).
//!
//! The component depends only on `folio-component` (SPEC §2.2), and is
//! versioned with the compiler.

#![forbid(unsafe_code)]

mod cover;
mod draw;
mod scene;
mod space;
mod turn;

use ecow::{EcoString, EcoVec};
use folio_component::{
    Body, Component, ComponentManifest, ComponentName, ContentKind, Declarations, ElementKind,
    ElementSchema, FieldDecl, FieldType, GeneratorDecl, Graphic, GraphicCx, Instance, Name,
    PropertyDecl, PropertyType, QualifiedName, RuntimeBehaviour, RuntimeDecl, StateDecl, Target,
    Value,
};

pub use self::turn::Turning;

/// The component's name, which is also its namespace.
pub const NAME: &str = "draw3d";
/// The drawing.
pub const DRAW3D: &str = "draw3d";
/// An arrow from a point to a point.
pub const VECTOR: &str = "vector";
/// A line through points, or the path of a function.
pub const CURVE: &str = "curve";
/// A flat piece with corners.
pub const FACE: &str = "face";
/// A box along the axes.
pub const CUBOID: &str = "cuboid";
/// A sphere.
pub const SPHERE: &str = "sphere";
/// A cylinder.
pub const CYLINDER: &str = "cylinder";
/// A cone.
pub const CONE: &str = "cone";
/// The surface of a function of `x` and `y`.
pub const SURFACE: &str = "surface";
/// A dot with a label.
pub const SPOT: &str = "spot";
/// The axes `x`, `y` and `z`.
pub const AXES: &str = "axes";

/// The property that says which hidden parts of lines are drawn, dashed:
/// `auto`, those a body that can be seen through hides of its own edges;
/// `dashed`, all; `none`.
pub const HIDDEN_LINES: &str = "hidden-lines";
/// The property that says how much light shades bodies, from 0 to 1.
pub const SHADING: &str = "shading";

/// The property that says what a line with one direction, such as a vector,
/// shows where it is seen end on: `none`, nothing; `sign`, a circle with a
/// dot where it points at the reader and with a cross where it points away.
pub const END_ON: &str = "end-on";

/// The direction it is seen from unless it says otherwise, in degrees.
const AZIMUTH: f64 = 30.0;
const ELEVATION: f64 = 20.0;

/// The default stylesheet.
const SHEET: &str = include_str!("draw3d.fsty");

/// The 3D drawing component.
#[derive(Debug, Default, Copy, Clone)]
pub struct Draw3d;

impl Draw3d {
    /// The 3D drawing component.
    pub fn new() -> Self {
        Self
    }
}

impl Component for Draw3d {
    fn manifest(&self) -> ComponentManifest {
        let version = semver::Version::parse(env!("CARGO_PKG_VERSION"))
            .expect("the crate's version is semver");
        ComponentManifest::new(
            ComponentName::new(NAME).expect("`draw3d` is a component name"),
            version,
            [Target::Pdf],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut declarations = Declarations::new();
        declarations.elements = schemas();
        declarations.stylesheet = Some(EcoString::from(SHEET));
        declarations.properties = EcoVec::from([
            PropertyDecl::new(
                name(HIDDEN_LINES),
                PropertyType::AnyOf(EcoVec::from([
                    PropertyType::Auto,
                    PropertyType::None,
                    PropertyType::Keyword(EcoVec::from([name("dashed")])),
                ])),
                Value::Auto,
            )
            .with_inherited(true),
            PropertyDecl::new(
                name(END_ON),
                PropertyType::AnyOf(EcoVec::from([
                    PropertyType::None,
                    PropertyType::Keyword(EcoVec::from([name("sign")])),
                ])),
                Value::None,
            )
            .with_inherited(true),
            PropertyDecl::new(
                name(SHADING),
                PropertyType::Number,
                Value::Number(0.4.into()),
            )
            .with_inherited(true),
        ]);
        declarations.generators =
            EcoVec::from([GeneratorDecl::new(name(DRAW3D)).to_scale().reading(
                [HIDDEN_LINES, END_ON, SHADING, "fill", "opacity"]
                    .map(|p| QualifiedName::new(p).expect("a property name")),
            )]);
        declarations.runtime = EcoVec::from([RuntimeDecl::new(name(DRAW3D))]);
        declarations.states = EcoVec::from([StateDecl::new(
            name(DRAW3D),
            [name(turn::DRAGGING), name(turn::FOCUSED)],
        )]);
        declarations
    }

    fn generate(
        &self,
        element: &str,
        instance: &Instance,
        cx: &mut dyn GraphicCx,
    ) -> Option<Graphic> {
        (element == DRAW3D).then(|| draw::draw(instance, cx))
    }

    fn runtime(&self, element: &str) -> Option<&dyn RuntimeBehaviour> {
        (element == DRAW3D).then_some(&Turning as &dyn RuntimeBehaviour)
    }
}

/// The schemas of the component's elements.
pub fn schemas() -> EcoVec<ElementSchema> {
    let numbers = || FieldType::Array(Box::new(FieldType::Number));
    let point = |field: &str| FieldDecl::required(name(field), numbers());
    let optional = |field: &str, ty| FieldDecl::with_default(name(field), ty, Value::None);
    let radius = || FieldDecl::required(name("radius"), FieldType::Number);
    let points = || optional("points", FieldType::Array(Box::new(numbers())));
    // A label is content, set in the document's fonts; how far along a line
    // it stands is a part of the line's length.
    let label = || optional("label", FieldType::Content);
    let label_at = || optional("label-at", FieldType::Any);
    let element = |element: &str, positional: &[&str], fields: Vec<FieldDecl>| {
        let mut schema = ElementSchema::new(name(element), ElementKind::Block);
        schema.fields = fields.into_iter().collect();
        schema.positional = positional.iter().map(|field| name(field)).collect();
        // What the generator draws of it joins its body.
        schema.body = Body::Content(ContentKind::Blocks);
        schema
    };
    let origin = || Value::Array(EcoVec::from([Value::Int(0), Value::Int(0), Value::Int(0)]));

    EcoVec::from([
        element(
            DRAW3D,
            &[],
            vec![
                // Where it is seen from: about the upright axis from `x`
                // towards `y`, and above the `xy` plane; angles, or numbers
                // of degrees.
                optional("azimuth", FieldType::Any),
                optional("elevation", FieldType::Any),
                // Whether it can be turned in a live presentation.
                FieldDecl::with_default(name("rotate"), FieldType::Bool, Value::Bool(false)),
                // The views it turns to there, by name: `(side: (azimuth:,
                // elevation:, start:))`, where the start is a step or a
                // press of a button, and an angle left out is its own.
                optional("views", FieldType::Any),
                // The point it turns about; its middle by default.
                optional("center", numbers()),
                // How long a unit is on the page; `width` sizes it otherwise.
                // Any plain value, which a length that depends on a font is
                // not: a generator has no font size to read it at.
                optional("unit", FieldType::Any),
                optional("alt", FieldType::Str),
            ],
        ),
        element(
            VECTOR,
            &["from", "to"],
            vec![point("from"), point("to"), label(), label_at()],
        ),
        element(
            CURVE,
            &["points"],
            vec![
                points(),
                optional("fn", FieldType::Function),
                optional("domain", numbers()),
                FieldDecl::with_default(name("closed"), FieldType::Bool, Value::Bool(false)),
                label(),
                label_at(),
            ],
        ),
        element(FACE, &["points"], vec![points()]),
        element(CUBOID, &["from", "to"], vec![point("from"), point("to")]),
        element(
            SPHERE,
            &["center", "radius"],
            vec![point("center"), radius()],
        ),
        element(
            CYLINDER,
            &["from", "to", "radius"],
            vec![point("from"), point("to"), radius()],
        ),
        element(
            CONE,
            &["from", "to", "radius"],
            vec![point("from"), point("to"), radius()],
        ),
        element(
            SURFACE,
            &["fn"],
            vec![
                FieldDecl::required(name("fn"), FieldType::Function),
                optional("x", numbers()),
                optional("y", numbers()),
                optional("squares", FieldType::Int),
            ],
        ),
        element(
            SPOT,
            &["at"],
            vec![
                FieldDecl::with_default(name("at"), numbers(), origin()),
                label(),
            ],
        ),
        element(
            AXES,
            &[],
            vec![
                FieldDecl::with_default(name("x"), FieldType::Any, Value::Int(1)),
                FieldDecl::with_default(name("y"), FieldType::Any, Value::Int(1)),
                FieldDecl::with_default(name("z"), FieldType::Any, Value::Int(1)),
                FieldDecl::with_default(name("labels"), FieldType::Any, Value::Auto),
            ],
        ),
    ])
}

/// A name of the component's own.
fn name(text: &str) -> Name {
    Name::new(text).expect("the component's names are identifiers")
}
