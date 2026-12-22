//! The backdrop of a page master (SPEC §7.1, D-1637-1): graphic primitives
//! drawn on every page of the master, behind all it shows, at ratios and
//! lengths of the page or of its body.
//!
//! `page.scan { backdrop: shape(rect(..)) label(..); }` is a value of graphic
//! primitives as a template's `backdrop` holds them, compiled where a page
//! master computes it ([`Compile::backdrop`]), its calls of packages' backdrop
//! functions (`house.margin-marks()`) made for the page's size and body. The
//! primitives are styled below the part `backdrop` of the page, by rules that
//! name the page alone, as its header and footer are (`page.scan backdrop
//! shape.edge { .. }`), and inherit from the document.

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{Abs, Name};
use folio_syntax::Span;
use folio_syntax::ast::{self, AstNode};

use super::computed::ComputedStyle;
use super::template::{BoxGeometry, BoxGraphic, BoxLen, BoxOf, BoxPoint, Compile};
use super::value::Declared;
use crate::diag::Diagnostic;
use crate::eval;

/// The part of a page its backdrop's primitives stand in.
pub const FRAME_PART: &str = "frame";

/// What only the backdrop of a page master gives a graphic primitive.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub(super) struct OnPage {
    /// Whether its coordinates are of the page's body (`of: body`), rather
    /// than of the page.
    pub(super) body: bool,
    /// The name its bounding box is reserved under (`region:`).
    pub(super) region: Option<EcoString>,
    /// A label's text.
    pub(super) text: Option<EcoString>,
    /// How a label is turned.
    pub(super) turn: Turn,
}

/// How a label of a page's backdrop is turned about its middle,
/// counterclockwise: `90deg` reads upwards.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub enum Turn {
    /// Upright.
    #[default]
    None,
    /// A quarter turn: it reads from the foot of the page to its top.
    Quarter,
    /// Upside down.
    Half,
    /// Three quarters: it reads from the top of the page to its foot.
    ThreeQuarters,
}

impl Turn {
    /// The turn of an angle in degrees, counterclockwise; `None` for one
    /// that is not a multiple of 90.
    pub fn of_degrees(degrees: f64) -> Option<Self> {
        let turned = degrees.rem_euclid(360.0);
        [
            (0.0, Self::None),
            (90.0, Self::Quarter),
            (180.0, Self::Half),
            (270.0, Self::ThreeQuarters),
            (360.0, Self::None),
        ]
        .into_iter()
        .find_map(|(at, turn)| ((turned - at).abs() < 1e-6).then_some(turn))
    }

    /// Its angle in degrees, counterclockwise: 0, 90, 180 or 270.
    pub fn degrees(self) -> u16 {
        match self {
            Self::None => 0,
            Self::Quarter => 90,
            Self::Half => 180,
            Self::ThreeQuarters => 270,
        }
    }

    /// Whether its box is as wide as its text is tall.
    pub fn is_sideways(self) -> bool {
        matches!(self, Self::Quarter | Self::ThreeQuarters)
    }
}

/// The backdrop of a page master with its primitives styled: what
/// [`MasterStyle::backdrop`](super::MasterStyle::backdrop) holds.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PageBackdrop {
    /// Its primitives, in the order they are written, a group's in its
    /// place.
    pub items: EcoVec<PageBackdropDrawn>,
}

/// A primitive of a page's backdrop, with its computed style.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PageBackdropDrawn {
    /// The primitive: `shape`, `path`, `arrow` or `label`.
    pub name: Name,
    /// Its geometry on the page or its body, its lengths absolute.
    pub geometry: BoxGeometry<Abs>,
    /// Whether its coordinates are of the body rather than the page.
    pub body: bool,
    /// The name its bounding box is reserved under.
    pub region: Option<EcoString>,
    /// A label's text and how it is turned.
    pub label: Option<(EcoString, Turn)>,
    /// Its classes.
    pub classes: EcoVec<EcoString>,
    /// Its computed style.
    pub style: ComputedStyle,
    /// Its place among its siblings, which picks its palette colour.
    pub nth: usize,
    /// Where it is written: the primitive, or the call of the package
    /// function that gave it.
    pub span: Span,
}

/// The page a backdrop is drawn on, as a package's function sees it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(crate) struct BackdropPage {
    pub(crate) master: crate::layout::PageMaster,
    pub(crate) first: bool,
    pub(crate) left: bool,
    /// On a slide's pages, the number of its outermost deck section, from
    /// 1, and the titles of the deck's outermost sections (D-1638-2).
    pub(crate) section: Option<usize>,
    pub(crate) sections: EcoVec<EcoString>,
    /// The tokens the slide sets, which the backdrop is drawn in (D-1638-1).
    pub(crate) scope: Option<std::sync::Arc<super::TokenScope>>,
}

/// Whether `primitive` of a backdrop takes the argument `key`, one of those a
/// backdrop adds to its primitives.
pub(super) fn takes(primitive: &str, key: &str) -> bool {
    match key {
        "rotate" => primitive == "label",
        "region" => primitive != "group",
        _ => true,
    }
}

impl Compile<'_> {
    /// Compiles the value of a page master's `backdrop` (SPEC §7.1) for
    /// `page`: its primitives, and those the backdrop functions of packages it
    /// calls give. What is in error is reported and left out.
    pub(super) fn backdrop(
        &self,
        declaration: &folio_syntax::SyntaxNode,
        page: BackdropPage,
    ) -> EcoVec<BoxGraphic> {
        let mut out = EcoVec::new();
        if let Some(declaration) = declaration.cast::<ast::Declaration<'_>>() {
            for expr in declaration.values() {
                self.page_backdrop_item(expr, page.clone(), &mut out);
            }
        }
        out
    }

    fn page_backdrop_item(&self, expr: ast::Expr<'_>, page: BackdropPage, out: &mut EcoVec<BoxGraphic>) {
        match expr {
            ast::Expr::Sequence(seq) => {
                for item in seq.items() {
                    self.page_backdrop_item(item, page.clone(), out);
                }
            }
            ast::Expr::FuncCall(call) => match call.callee() {
                ast::Expr::FieldAccess(access) => {
                    if let ast::Expr::Ident(target) = access.target() {
                        self.backdrop_function(call, target, access.field(), page, out);
                    } else {
                        self.not_a_primitive(call.callee().span());
                    }
                }
                _ => out.extend(self.box_graphic(call, BoxOf::Page)),
            },
            _ => self.not_a_primitive(expr.span()),
        }
    }

    fn not_a_primitive(&self, span: Span) {
        self.error(
            span,
            "a page's backdrop holds graphic primitives only",
            Some(
                "it draws `shape`, `path`, `arrow`, `group` and `label`, and what the backdrop \
                 functions of packages give, such as `house.margin-marks()`",
            ),
        );
    }

    /// The primitives the backdrop function `namespace.function()` of a
    /// package gives for a page (D-1637-3).
    fn backdrop_function(
        &self,
        call: ast::FuncCall<'_>,
        namespace: ast::Ident<'_>,
        function: ast::Ident<'_>,
        page: BackdropPage,
        out: &mut EcoVec<BoxGraphic>,
    ) {
        if let Some(arg) = call.args().items().next() {
            self.error(
                arg.span(),
                eco_format!(
                    "`{}.{}()` takes no arguments",
                    namespace.get(),
                    function.get()
                ),
                Some("a backdrop function is given the size of the page and its body"),
            );
            return;
        }
        match crate::package::backdrop(
            self.db,
            self.values.project,
            namespace.get(),
            function.get(),
            page,
            call.span(),
        ) {
            Ok(value) => {
                if let Err((message, hint)) = given(&value, call.span(), &mut 0, out) {
                    self.error(
                        call.span(),
                        eco_format!("`{}.{}()`: {message}", namespace.get(), function.get()),
                        hint,
                    );
                }
            }
            Err(error) => self.report(error),
        }
    }

    /// An argument only a backdrop's primitives take; `None` after an error.
    pub(super) fn page_argument(
        &self,
        key: &str,
        expr: ast::Expr<'_>,
        on_page: &mut OnPage,
    ) -> Option<()> {
        match key {
            "of" => match self.values.single(expr)? {
                Declared::Keyword(word) if word.as_str() == "body" => on_page.body = true,
                Declared::Keyword(word) if word.as_str() == "page" => on_page.body = false,
                _ => {
                    self.error(
                        expr.span(),
                        "`of` says what a primitive's coordinates are of: `page` or `body`",
                        None,
                    );
                    return None;
                }
            },
            "region" => match self.values.single(expr)? {
                Declared::Value(eval::Value::Str(name)) if !name.trim().is_empty() => {
                    on_page.region = Some(name);
                }
                _ => {
                    self.error(
                        expr.span(),
                        "`region` takes a name in quotes, such as `region: \"page-code\"`",
                        None,
                    );
                    return None;
                }
            },
            _ => {
                let turn = match self.values.single(expr)? {
                    Declared::Value(eval::Value::Angle(angle)) => Turn::of_degrees(angle.to_deg()),
                    _ => None,
                };
                let Some(turn) = turn else {
                    self.error(
                        expr.span(),
                        "a label of a page's backdrop turns by quarter turns: `90deg`, `180deg` \
                         or `270deg`",
                        Some("Word and PowerPoint turn the text of a box by quarter turns only"),
                    );
                    return None;
                };
                on_page.turn = turn;
            }
        }
        Some(())
    }
}

/// Why a value is no primitives of a backdrop, with a hint.
type Wrong = (EcoString, Option<&'static str>);

/// The most primitives a backdrop function may give, in groups or not.
const MAX_GIVEN: usize = 10_000;

/// How deeply the groups a backdrop function gives may nest.
const MAX_NESTING: usize = 32;

/// The primitives of the value a package's backdrop function gives
/// (D-1637-3): an array of dictionaries, each a primitive named by its key,
/// `(shape: rect((17, 17), (193, 280)), radius: 2, class: "scan")`, its
/// numbers in millimetres from the page's bottom left corner.
fn given(
    value: &eval::Value,
    span: Span,
    count: &mut usize,
    out: &mut EcoVec<BoxGraphic>,
) -> Result<(), Wrong> {
    given_in(value, span, count, 0, out)
}

fn given_in(
    value: &eval::Value,
    span: Span,
    count: &mut usize,
    depth: usize,
    out: &mut EcoVec<BoxGraphic>,
) -> Result<(), Wrong> {
    match value {
        eval::Value::None => Ok(()),
        eval::Value::Array(items) => {
            for item in items.as_slice() {
                // One level of arrays is the list of primitives, and a
                // deeper one a list that a helper gave.
                if depth > MAX_NESTING {
                    return Err(("its lists are nested too deeply".into(), None));
                }
                given_in(item, span, count, depth + 1, out)?;
            }
            Ok(())
        }
        eval::Value::Dict(dict) => {
            *count += 1;
            if *count > MAX_GIVEN {
                return Err((
                    eco_format!("it gives more than {MAX_GIVEN} primitives"),
                    None,
                ));
            }
            out.push(primitive(dict, span, count, depth)?);
            Ok(())
        }
        other => Err((
            eco_format!("a value of type {} is no primitive", other.type_name()),
            Some(
                "a backdrop function returns an array of dictionaries, such as \
                 `((shape: rect((17, 17), (193, 280)), class: \"scan\"),)`",
            ),
        )),
    }
}

/// A primitive a backdrop function gave.
fn primitive(
    dict: &eval::Dict,
    span: Span,
    count: &mut usize,
    depth: usize,
) -> Result<BoxGraphic, Wrong> {
    const KINDS: [&str; 5] = ["shape", "path", "arrow", "label", "group"];
    let mut kinds = KINDS.into_iter().filter(|k| dict.get(k).is_some());
    let (Some(kind), None) = (kinds.next(), kinds.next()) else {
        return Err((
            "a primitive is a dictionary with one of the keys `shape`, `path`, `arrow`, `label` \
             and `group`"
                .into(),
            None,
        ));
    };
    let main = dict.get(kind).expect("found above");
    let takes_key = |key: &str| match key {
        "class" | "of" => true,
        "radius" => kind == "shape",
        "closed" | "smooth" => kind == "path",
        "at" => kind == "label",
        _ => matches!(key, "region" | "rotate") && takes(kind, key),
    };
    if let Some((key, _)) = dict
        .iter()
        .find(|(key, _)| key.as_str() != kind && !takes_key(key))
    {
        return Err((eco_format!("a `{kind}` takes no `{key}`"), None));
    }
    let text = |key: &str| match dict.get(key) {
        None | Some(eval::Value::None) => Ok(None),
        Some(eval::Value::Str(text)) => Ok(Some(text.clone())),
        Some(_) => Err((eco_format!("`{key}` of a `{kind}` is text"), None)),
    };
    let flag = |key: &str| match dict.get(key) {
        None => Ok(false),
        Some(eval::Value::Bool(b)) => Ok(*b),
        Some(_) => Err((
            eco_format!("`{key}` of a `{kind}` is `true` or `false`"),
            None,
        )),
    };
    let classes = text("class")?
        .map(|t: EcoString| t.split_whitespace().map(EcoString::from).collect())
        .unwrap_or_default();
    let mut on_page = OnPage {
        body: match text("of")?.as_deref() {
            None | Some("page") => false,
            Some("body") => true,
            Some(_) => return Err(("`of` is `\"page\"` or `\"body\"`".into(), None)),
        },
        region: text("region")?.filter(|name| !name.trim().is_empty()),
        ..OnPage::default()
    };
    let mut children = EcoVec::new();
    let geometry = match kind {
        "group" => {
            if depth > MAX_NESTING {
                return Err(("its groups are nested too deeply".into(), None));
            }
            given_in(main, span, count, depth + 1, &mut children)?;
            BoxGeometry::Group
        }
        "label" => {
            let eval::Value::Str(words) = main else {
                return Err(("a `label` is its text, with its place in `at`".into(), None));
            };
            on_page.text = Some(words.clone());
            on_page.turn = match dict.get("rotate") {
                None => Turn::None,
                Some(eval::Value::Angle(angle)) => Turn::of_degrees(angle.to_deg())
                    .ok_or(("a label turns by quarter turns".into(), None))?,
                Some(_) => return Err(("`rotate` is an angle, such as `90deg`".into(), None)),
            };
            let at = dict
                .get("at")
                .ok_or(("a `label` needs its place, `at: (x, y)`".into(), None))?;
            BoxGeometry::Label(point(at)?)
        }
        "shape" => shape(main, dict.get("radius"))?,
        _ => {
            let points = points(main)?;
            if points.len() < 2 {
                return Err((eco_format!("a `{kind}` needs two points or more"), None));
            }
            if kind == "arrow" {
                BoxGeometry::Arrow(points)
            } else {
                BoxGeometry::Path {
                    points,
                    closed: flag("closed")?,
                    smooth: flag("smooth")?,
                }
            }
        }
    };
    Ok(BoxGraphic {
        name: Name::new(kind).expect("an identifier"),
        geometry,
        classes,
        children,
        span,
        on_page,
    })
}

/// A shape's geometry from the value a geometry function gives.
fn shape(
    value: &eval::Value,
    radius: Option<&eval::Value>,
) -> Result<BoxGeometry<eval::Length>, Wrong> {
    let wrong = || {
        (
            "a `shape` is a geometry: `rect`, `circle`, `ellipse`, `polygon` or `polyline`".into(),
            None,
        )
    };
    let eval::Value::Dict(dict) = value else {
        return Err(wrong());
    };
    let (Some(eval::Value::Str(kind)), Some(at)) = (dict.get("geometry"), dict.get("points"))
    else {
        return Err(wrong());
    };
    let at = points(at)?;
    if radius.is_some() && kind != "rect" {
        return Err(("only a `rect` takes a `radius`".into(), None));
    }
    Ok(match (kind.as_str(), at.as_slice()) {
        ("rect", [a, b]) => match radius {
            Some(r) => BoxGeometry::RoundedRect(*a, *b, length(r)?),
            None => BoxGeometry::Rect(*a, *b),
        },
        ("circle", [c]) => BoxGeometry::Circle(*c, length(dict.get("radius").ok_or_else(wrong)?)?),
        ("ellipse", [c]) => {
            let Some(eval::Value::Array(radii)) = dict.get("radii") else {
                return Err(wrong());
            };
            let [rx, ry] = radii.as_slice() else {
                return Err(wrong());
            };
            BoxGeometry::Ellipse(*c, length(rx)?, length(ry)?)
        }
        ("polygon", [_, _, _, ..]) => BoxGeometry::Polygon(at),
        ("polyline", [_, _, ..]) => BoxGeometry::Polyline(at),
        _ => return Err(wrong()),
    })
}

fn points(value: &eval::Value) -> Result<EcoVec<BoxPoint<eval::Length>>, Wrong> {
    let eval::Value::Array(items) = value else {
        return Err(("points are an array of `(x, y)`".into(), None));
    };
    items.as_slice().iter().map(point).collect()
}

fn point(value: &eval::Value) -> Result<BoxPoint<eval::Length>, Wrong> {
    if let eval::Value::Array(items) = value
        && let [x, y] = items.as_slice()
    {
        return Ok((length(x)?, length(y)?));
    }
    Err(("a point is `(x, y)`".into(), None))
}

/// A coordinate or radius a backdrop function gave: a number of millimetres,
/// a length, or a ratio of the page.
fn length(value: &eval::Value) -> Result<BoxLen<eval::Length>, Wrong> {
    let (ratio, length) = match value {
        eval::Value::Length(length) => (0.0, *length),
        eval::Value::Ratio(ratio) => (ratio.get(), eval::Length::default()),
        other => match eval::graphic_number(other).filter(|n| n.is_finite()) {
            Some(n) => (0.0, eval::Length::abs(Abs::mm(n))),
            None => {
                return Err((
                    eco_format!("a {} is no coordinate", other.type_name()),
                    Some("coordinates are numbers of millimetres"),
                ));
            }
        },
    };
    Ok(BoxLen {
        ratio: folio_component::Scalar::new(ratio),
        length,
    })
}

/// Whether a selector names what stands in the backdrop of a page: the part
/// (`page.scan backdrop`) or a primitive in it (`page backdrop shape.edge`).
pub(super) fn is_page_backdrop(steps: &[(Option<ast::Combinator>, super::selector::Compound)]) -> bool {
    use super::selector::NodeName;
    let [
        (_, page),
        (Some(ast::Combinator::Descendant | ast::Combinator::Child), part),
        rest @ ..,
    ] = steps
    else {
        return false;
    };
    page.name == Some(NodeName::Page)
        && matches!(&part.name, Some(NodeName::Part(name)) if name.as_str() == BACKDROP_PART)
        && rest
            .iter()
            .all(|(_, compound)| compound.name != Some(NodeName::Page))
}

/// Compiled backdrops, by declaration and page.
pub(super) type Compiled =
    std::collections::HashMap<(folio_syntax::SyntaxNode, BackdropPage), EcoVec<BoxGraphic>>;

/// A diagnostic of a call that names no backdrop function.
pub(crate) fn unknown_function(
    namespace: &str,
    function: &str,
    declared: &[&str],
    component: Option<&str>,
    span: Span,
) -> Diagnostic {
    let Some(component) = component else {
        return Diagnostic::error(
            span,
            eco_format!("no package in use has the namespace `{namespace}`"),
        );
    };
    let error = Diagnostic::error(
        span,
        eco_format!("`{component}` declares no page backdrop `{function}`"),
    );
    match crate::project::suggest(function, declared) {
        Some(close) => error.with_hint(eco_format!("did you mean `{namespace}.{close}()`?")),
        None if declared.is_empty() => error
            .with_hint("a package declares its page backdrops in its manifest: `[backdrops.margin-marks]`"),
        None => error.with_hint(eco_format!(
            "it declares {}",
            declared
                .iter()
                .map(|f| format!("`{namespace}.{f}()`"))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}
