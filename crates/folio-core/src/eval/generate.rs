//! Graphic generators (SPEC §3.2, §9, §13.3): an instance of an element
//! that a component draws is handed to the component in the Style stage,
//! once its style is computed, with a view of its fields and its
//! children's and the computed values of the properties the generator
//! declares, and what the component draws becomes built-in graphic
//! primitives in its content ([`drawing`]).
//!
//! A primitive drawn inside one of the instance's children joins that
//! child's body, so it takes the child's style (`series.measured { .. }`);
//! one wrapped in an element of the component is an instance of that
//! element, so rules address it by name (`plot gridline { .. }`). The text
//! stage then collects the instance as a drawing (`crate::text`), its
//! children and wrappers as groups. The drawing is a query keyed by what
//! it reads, so a restyle draws again only the generators that read what
//! it changed, and an edit to a data file one plot reads draws only that
//! plot again.

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    Abs, AxisTitleForm, BODY, Geometry, GraphicCx, GraphicItem, Instance, LabelPiece, LabelText,
    Location, Name, Part, Primitive, QualifiedName, Scalar, Size, StateBlob, Value as Plain, View,
};
use folio_syntax::Span;
use folio_text::{Paragraph, Segment, SegmentKind};

use super::content::{Content, Element, Node};
use super::error::{EvalError, EvalResult, Stop};
use super::value::{Arg, Args, Func, Value};
use super::vm::Vm;
use super::{Mode, Scope};
use crate::db::{Db, Project, component_host};
use crate::diag;
use crate::project::ProjectPath;

/// The first family of the initial `font` chain (SPEC §2.5), which text
/// measurement falls back to where no family of the computed `font` is
/// known.
const INITIAL_FAMILY: &str = "New Computer Modern";

/// The most samples a generator takes of the function of one child, so
/// that a generator cannot make a drawing of millions of points.
const MAX_SAMPLES: usize = 20_000;

/// How deeply groups nest in what a generator draws; deeper groups are
/// left out with a warning.
const MAX_GROUP_DEPTH: usize = 32;

/// Which variants of the numbering group show a child of a generated
/// instance (SPEC §3.2, §13.3).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub(crate) enum Shown {
    /// Every variant that shows the instance.
    All,
    /// Some of them: the child is drawn for every variant, and marked so
    /// that it shapes nothing every variant shows
    /// ([`GraphicCx::in_some_variants`]).
    Some,
    /// None of them: the child is not in the view.
    None,
}

/// What the Style stage gives a generator beside the instance: the
/// computed values it declares it reads, the fonts it measures in and
/// which children each variant of the group shows (SPEC §3.2). The drawing
/// is memoised on these and the instance.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(crate) struct DrawInputs {
    /// For each child the generator could read ([`children`]), in order,
    /// which variants show it.
    pub shown: EcoVec<Shown>,
    /// The values of the declared properties, as the declaration writes
    /// their names: the instance's first, then each child's, in the order
    /// of [`Self::shown`].
    pub properties: EcoVec<EcoVec<(EcoString, Plain)>>,
    /// The families of the computed `font` of the instance first, then of
    /// each child, which text is measured in.
    pub fonts: EcoVec<EcoVec<EcoString>>,
    /// The case letters are set in (`text-transform`, D-1339-1) and the
    /// language whose case mappings set them, of the instance first, then
    /// of each child, in which text is measured.
    pub cases: EcoVec<(folio_text::Case, Option<folio_text::Lang>)>,
    /// The state a static target shows of the dynamic element whose drawing
    /// it is (`static-state`, SPEC §10.5), where not the one it starts in.
    pub state: Option<Name>,
}

/// What [`drawing`] keys on.
#[salsa::interned(debug)]
pub(crate) struct DrawKey<'db> {
    #[returns(copy)]
    project: Project,
    /// The file whose code the instance is in, which the functions a
    /// generator samples are called from.
    #[returns(ref)]
    file: ProjectPath,
    /// The instance, with its fields and children as written.
    #[returns(ref)]
    instance: Element,
    #[returns(ref)]
    inputs: DrawInputs,
    /// The variant and version the functions are sampled for, where one of
    /// them reads `variant` or `version`; `None` while they are sampled for
    /// every variant at once.
    #[returns(ref)]
    mode: Option<(Option<Name>, Option<Name>)>,
}

/// A drawing: the instance's body with the primitives its generator drew,
/// each child's joined to the child's body, the instance's own first.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(crate) enum Drawn {
    /// The body, its new elements located from the instance's location, and
    /// the fields the core keeps what the generator says of the whole
    /// drawing in: its scale and its own points ([`DRAWN_UNIT`],
    /// [`DRAWN_CENTER`], [`DRAWN_BASELINE`]).
    Body(Content, EcoVec<(EcoString, Value)>),
    /// The component draws nothing for the instance.
    Nothing,
    /// A function the generator sampled reads `variant` or `version`: the
    /// drawing is made again for the build's variant and version.
    NeedsVariant,
}

/// Draws an instance of an element a component generates (SPEC §3.2):
/// calls the component with the view of the instance and its children and
/// a context, reports what it could not draw, and lowers what it drew into
/// built-in primitive elements.
#[salsa::tracked(returns(ref))]
pub(crate) fn drawing<'db>(db: &'db dyn Db, key: DrawKey<'db>) -> Drawn {
    let project = key.project(db);
    let element = key.instance(db);
    let inputs = key.inputs(db);
    let mode = match key.mode(db) {
        Some((variant, version)) => Mode::Variant(variant.clone(), version.clone()),
        None => Mode::Shared,
    };
    let mut vm = Vm::new(db, project, key.file(db).clone(), mode, 0, Scope::default());
    let outcome = vm.drawing(element, inputs, None, None);
    for error in std::mem::take(&mut vm.recovered) {
        diag::report(db, error.into());
    }
    match outcome {
        Ok(Some((body, of))) => Drawn::Body(locate(body, element.location, element.origin), of),
        Ok(None) => Drawn::Nothing,
        Err(Stop::NeedsVariant) => Drawn::NeedsVariant,
        Err(Stop::Error(error)) => {
            diag::report(db, (*error).into());
            Drawn::Nothing
        }
        Err(Stop::Reported) => Drawn::Nothing,
    }
}

/// What a generator draws of an instance, as [`drawing`] draws it, but not
/// memoised: the live renderer draws a generated instance again at each
/// frame of an animation whose state changes it (SPEC §10.3, §13.3), and
/// each frame's drawing would add an entry that a long-lived world keeps.
/// The calls the generator samples are forgotten once it has drawn, as
/// [`drawing`]'s are. `None` where the component draws nothing or fails,
/// which the final state's drawing has reported where it fails there.
/// `view` is the view it is drawn for where it shows a dynamic element
/// (SPEC §10.5), and `kept` what the drawing it takes the place of kept.
#[expect(clippy::too_many_arguments, reason = "what one call is given")]
pub(crate) fn drawing_at_once(
    db: &dyn Db,
    project: Project,
    file: ProjectPath,
    mode: Option<(Option<Name>, Option<Name>)>,
    element: &Element,
    inputs: &DrawInputs,
    view: Option<&View>,
    kept: Option<&[f64]>,
) -> Option<Content> {
    let mode = match mode {
        Some((variant, version)) => Mode::Variant(variant, version),
        None => Mode::Shared,
    };
    let mut vm = Vm::new(db, project, file, mode, 0, Scope::default());
    let outcome = vm.drawing(element, inputs, view, kept);
    vm.forget_made();
    match outcome {
        Ok(Some((body, _))) => Some(locate(body, element.location, element.origin)),
        _ => None,
    }
}

/// What a view shows, as [`state_drawing`] keys on it: its states and its
/// published values, with the state a package's function draws.
pub(crate) type ViewKey = (EcoVec<Name>, EcoVec<(Name, Plain)>, Option<StateBlob>);

/// What a generator draws of a dynamic element in a view (SPEC §10.5),
/// memoised: a PowerPoint file shows the few states of the element's
/// schedule, which an edit elsewhere does not change.
#[salsa::tracked(returns(ref))]
pub(crate) fn state_drawing<'db>(
    db: &'db dyn Db,
    key: DrawKey<'db>,
    view: ViewKey,
) -> Option<Content> {
    let (states, values, kept) = view;
    let mut view = View::new();
    view.kept = kept;
    view.states = states;
    view.values = values;
    drawing_at_once(
        db,
        key.project(db),
        key.file(db).clone(),
        key.mode(db).clone(),
        key.instance(db),
        key.inputs(db),
        Some(&view),
        None,
    )
}

/// The field the core gives a primitive of a generated group that is drawn
/// from one of the instance's children (`GraphicItem::within`, #1255): the
/// child's instance ([`drawn_from`]). It is the core's own, which no schema
/// declares and no markup writes.
pub(crate) const DRAWN_FROM: &str = "drawn-from";

/// The field the core gives a primitive of a dynamic element that is shown
/// in some of its states only (SPEC §10.5): the names of those states. The
/// core's own, as [`DRAWN_FROM`] is.
pub(crate) const SHOWN_IN: &str = "shown-in";

/// The field that says whether a primitive with [`SHOWN_IN`], or one its
/// generator holds back (`GraphicItem::held_back`), is left out of the view
/// it was drawn for. The core's own, as [`DRAWN_FROM`] is.
pub(crate) const HELD_BACK: &str = "held-back";

/// The names a field of the core's own lists.
pub(crate) fn state_names(element: &Element, field: &str) -> EcoVec<EcoString> {
    match element.fields.get(field) {
        Some(Value::Array(names)) => names
            .as_slice()
            .iter()
            .filter_map(|name| match name {
                Value::Str(name) => Some(name.clone()),
                _ => None,
            })
            .collect(),
        _ => EcoVec::new(),
    }
}

/// The field the core gives a generated instance whose drawing has a scale
/// of its own (`Graphic::unit`): how long its units along `x` and `y` are.
/// It is the core's own, as [`DRAWN_FROM`] is.
pub(crate) const DRAWN_UNIT: &str = "drawn-unit";

/// The fields the core gives a generated instance whose drawing has a
/// centre or a baseline of its own (`Graphic::center`, `Graphic::baseline`,
/// SPEC §7.1), in the drawing's coordinates. They are the core's own, as
/// [`DRAWN_FROM`] is.
pub(crate) const DRAWN_CENTER: &str = "drawn-center";
pub(crate) const DRAWN_BASELINE: &str = "drawn-baseline";

/// The field the core gives a generated `grid-paper`: that it fills the box
/// between its corners, so that the paper under a plot covers it all,
/// rather than being whole squares. It is the core's own, as
/// [`DRAWN_FROM`] is.
pub(crate) const DRAWN_FILL: &str = "drawn-fill";

/// The field that says that a generated primitive is drawn over the
/// drawing's others (`GraphicItem::on_top`). It is the core's own, as
/// [`DRAWN_FROM`] is.
pub(crate) const DRAWN_ON_TOP: &str = "drawn-on-top";

/// The field of a generated `path` of several rows of points
/// (`Primitive::Contours`): whether its first row has the line's tail and
/// its last the line's head, then how many of its points each row has. It
/// is the core's own, as [`DRAWN_FROM`] is.
pub(crate) const DRAWN_ROWS: &str = "drawn-rows";

/// The fields of a generated primitive with a place of its own in the
/// drawing's order and a tone of its own (`GraphicItem::order`,
/// `GraphicItem::tone`). They are the core's own, as [`DRAWN_FROM`] is.
pub(crate) const DRAWN_ORDER: &str = "drawn-order";
pub(crate) const DRAWN_TONE: &str = "drawn-tone";

/// The field of generated text that stands some way from its point
/// (`GraphicItem::towards`): the way. It is the core's own, as
/// [`DRAWN_FROM`] is.
pub(crate) const DRAWN_TOWARDS: &str = "drawn-towards";

/// The field of generated text whose point is marked with a symbol
/// (`GraphicItem::marked`). It is the core's own, as [`DRAWN_FROM`] is.
pub(crate) const DRAWN_MARKED: &str = "drawn-marked";

/// The field the core gives a generated instance whose drawing keeps room
/// for a rectangle (`Graphic::extent`): two opposite corners of it. It is
/// the core's own, as [`DRAWN_FROM`] is.
pub(crate) const DRAWN_EXTENT: &str = "drawn-extent";

/// The field the core gives a generated instance whose drawing keeps
/// numbers for those made in its place (`Graphic::keep`). It is the core's
/// own, as [`DRAWN_FROM`] is.
pub(crate) const DRAWN_KEPT: &str = "drawn-kept";

/// Whether a field is one that says how a generated primitive is placed
/// among the others, which a drawing made in its place may change as it
/// changes its geometry.
pub(crate) fn is_placing(name: &str) -> bool {
    matches!(
        name,
        DRAWN_ROWS | DRAWN_ORDER | DRAWN_TONE | DRAWN_TOWARDS | DRAWN_MARKED | HELD_BACK
    )
}

/// Whether a field is one the core keeps on a drawn element for itself, which
/// lists of an element's fields leave out.
pub fn is_core_field(name: &str) -> bool {
    matches!(
        name,
        DRAWN_FROM
            | DRAWN_UNIT
            | DRAWN_CENTER
            | DRAWN_BASELINE
            | DRAWN_FILL
            | DRAWN_ON_TOP
            | DRAWN_ROWS
            | DRAWN_ORDER
            | DRAWN_TONE
            | DRAWN_TOWARDS
            | DRAWN_MARKED
            | DRAWN_EXTENT
            | DRAWN_KEPT
            | SHOWN_IN
            | HELD_BACK
            | super::dynamic::SUBJECT
    )
}

/// The value of [`DRAWN_FROM`] for a child: its instance, exactly.
pub(crate) fn drawn_from(location: Location) -> Value {
    Value::Array(
        [
            Value::Int(location.source.0 as i64),
            Value::Int(location.instance as i64),
        ]
        .into_iter()
        .collect(),
    )
}

/// The children of a generated instance that a generator may read, with
/// whether each stands in content for some variants
/// ([`children`]), for the Style stage.
pub(crate) fn instance_children(element: &Element) -> Vec<(Element, bool)> {
    match element.name.namespace.as_ref() {
        Some(namespace) => children(element, namespace),
        None => Vec::new(),
    }
}

/// What a component draws in an instance, and the core's fields it gives
/// the drawing.
type Made = (Content, EcoVec<(EcoString, Value)>);

impl Vm<'_> {
    /// The body of `element`, an instance of an element a component draws,
    /// with what the component draws for it, for the view `shown` of a
    /// dynamic element where one is given, with what the drawing it takes the
    /// place of kept, if any, and the scale it gives; `None` where it draws
    /// nothing.
    fn drawing(
        &mut self,
        element: &Element,
        inputs: &DrawInputs,
        shown: Option<&View>,
        kept: Option<&[f64]>,
    ) -> EvalResult<Option<Made>> {
        let Some(host) = component_host(self.db, self.project) else {
            return Ok(None);
        };
        let Some(component) = host.generator(&element.name) else {
            return Ok(None);
        };
        let Some(namespace) = element.name.namespace.clone() else {
            return Ok(None);
        };
        // The drawing of a dynamic element of a package.
        if element.field(super::dynamic::SUBJECT).is_some() {
            let fixed = match (shown, &inputs.state) {
                (None, Some(state)) => {
                    super::dynamic::view_in(self.db, self.project, element, state)
                }
                _ => None,
            };
            let body = self.dynamic_drawing(element, shown.or(fixed.as_ref()))?;
            return Ok(body.map(|body| (body, EcoVec::new())));
        }
        let span = element.span;
        let all = children(element, &namespace);
        // The children the view holds: those some variant shows, each by
        // its place among all the children.
        let mut held = Vec::new();
        for (i, (child, content_some)) in all.iter().enumerate() {
            let shown = inputs.shown.get(i).copied().unwrap_or(Shown::All);
            if shown == Shown::None {
                continue;
            }
            held.push((i, child.clone(), *content_some || shown == Shown::Some));
        }
        let children: Vec<Element> = held.iter().map(|(_, c, _)| c.clone()).collect();
        let some: Vec<bool> = held.iter().map(|(_, _, s)| *s).collect();
        let view = view(element, &children);
        let none = EcoVec::new();
        let properties: Vec<&EcoVec<(EcoString, Plain)>> =
            std::iter::once(inputs.properties.first().unwrap_or(&none))
                .chain(
                    held.iter()
                        .map(|(i, _, _)| inputs.properties.get(i + 1).unwrap_or(&none)),
                )
                .collect();
        let no_fonts = EcoVec::new();
        let fonts: Vec<&EcoVec<EcoString>> =
            std::iter::once(inputs.fonts.first().unwrap_or(&no_fonts))
                .chain(
                    held.iter()
                        .map(|(i, _, _)| inputs.fonts.get(i + 1).unwrap_or(&no_fonts)),
                )
                .collect();
        let as_written = (folio_text::Case::AsWritten, None);
        let cases: Vec<&(folio_text::Case, Option<folio_text::Lang>)> =
            std::iter::once(inputs.cases.first().unwrap_or(&as_written))
                .chain(
                    held.iter()
                        .map(|(i, _, _)| inputs.cases.get(i + 1).unwrap_or(&as_written)),
                )
                .collect();
        let (graphic, fatal, failed) = {
            let mut cx = Cx {
                vm: self,
                children: &children,
                some: &some,
                properties: &properties,
                fonts: &fonts,
                cases: &cases,
                span,
                shown,
                kept,
                samples: vec![0; children.len()],
                fatal: None,
                failed: Vec::new(),
            };
            let graphic = component.generate(element.name.name.as_str(), &view, &mut cx);
            (graphic, cx.fatal.take(), std::mem::take(&mut cx.failed))
        };
        // What stops evaluation stops the drawing too: a function that reads
        // `variant` while the drawing is made for every variant, or one that
        // runs past a limit (SPEC §2.1, §14.3).
        if let Some(stop) = fatal {
            return Err(stop);
        }
        // A function that fails is reported where it is given, once a child.
        for (child, message) in failed {
            let at = children.get(child).map_or(span, |c| c.span);
            self.warn(EvalError::warning(
                at,
                eco_format!(
                    "this function fails at some points, which its line leaves out: {message}"
                ),
            ));
        }
        let Some(graphic) = graphic else {
            return Ok(None);
        };
        for problem in &graphic.problems {
            let at = problem
                .within
                .and_then(|i| children.get(i))
                .map_or(span, |c| c.span);
            self.warn(EvalError::warning(at, problem.message.clone()));
        }
        // Each child the generator sees: its instance and its span.
        let seen: Vec<(Location, Span)> =
            held.iter().map(|(_, c, _)| (c.location, c.span)).collect();
        // The primitives of the instance, and of each child, in order.
        let mut own = Content::new();
        let mut theirs: Vec<Content> = vec![Content::new(); all.len()];
        for item in &graphic.items {
            // A child's primitives come from the child: its span, as the
            // source of the shapes they draw. A step that hides the child
            // (`#uncover`) removes the shapes of its source from its page,
            // and a click on its line finds it (SPEC §10.1).
            let at = item
                .within
                .and_then(|i| children.get(i))
                .map_or(span, |c| c.span);
            let content = self.primitive(item, &namespace, at, &seen, None, 0, &children)?;
            match item.within.and_then(|i| held.get(i)) {
                Some((i, _, _)) => theirs[*i].extend(content),
                None => own.extend(content),
            }
        }
        // The children with their primitives, in the instance's body.
        let body = match element.fields.get(BODY) {
            Some(Value::Content(body)) => body.clone(),
            _ => Content::new(),
        };
        let mut next = 0;
        let out = splice(&body, &namespace, &theirs, &mut next);
        // Gridlines and axes are drawn first, the children's lines over them.
        let mut drawn = own;
        drawn.extend(out);
        let mut of = EcoVec::new();
        let unit = graphic
            .unit
            .filter(|(x, y)| {
                [x, y]
                    .iter()
                    .all(|l| l.to_pt().is_finite() && **l > Abs::zero())
            })
            .map(|(x, y)| {
                Value::Array(
                    [x, y]
                        .into_iter()
                        .map(|l| Value::Length(l.into()))
                        .collect(),
                )
            });
        if let Some(unit) = unit {
            of.push((DRAWN_UNIT.into(), unit));
        }
        // A point that is no number gives none. Any other is taken, as a
        // generator may draw in any units.
        if let Some((x, y)) = graphic
            .center
            .filter(|(x, y)| x.is_finite() && y.is_finite())
        {
            let xy = [x, y].map(|v| Value::Float(Scalar::new(v)));
            of.push((DRAWN_CENTER.into(), Value::Array(xy.into_iter().collect())));
        }
        if let Some(y) = graphic.baseline.filter(|y| y.is_finite()) {
            of.push((DRAWN_BASELINE.into(), Value::Float(Scalar::new(y))));
        }
        if let Some((a, b)) = graphic
            .extent
            .filter(|(a, b)| [a.0, a.1, b.0, b.1].iter().all(|v| v.is_finite()))
        {
            let corner = |(x, y): (f64, f64)| {
                let xy = [x, y].map(|v| Value::Float(Scalar::new(v)));
                Value::Array(xy.into_iter().collect())
            };
            let corners = [corner(a), corner(b)];
            of.push((
                DRAWN_EXTENT.into(),
                Value::Array(corners.into_iter().collect()),
            ));
        }
        if !graphic.kept.is_empty() && graphic.kept.iter().all(|v| v.is_finite()) {
            let kept = graphic.kept.iter().map(|v| Value::Float((*v).into()));
            of.push((DRAWN_KEPT.into(), Value::Array(kept.collect())));
        }
        Ok(Some((drawn, of)))
    }

    /// A primitive a generator drew, as a built-in primitive element,
    /// wrapped in the component's element where the item asks for one.
    /// `holders` are the children the generator sees, whose fields a label may
    /// show.
    #[allow(clippy::too_many_arguments)]
    fn primitive(
        &mut self,
        item: &GraphicItem,
        namespace: &Name,
        span: Span,
        children: &[(Location, Span)],
        from: Option<Location>,
        depth: usize,
        holders: &[Element],
    ) -> EvalResult<Content> {
        let point = |(x, y): (f64, f64)| -> Value {
            Value::Array(
                [Value::Float(x.into()), Value::Float(y.into())]
                    .into_iter()
                    .collect(),
            )
        };
        let points = |points: &[(f64, f64)]| -> Value {
            Value::Array(points.iter().copied().map(point).collect())
        };
        let mut fields: Vec<(&str, Value)> = Vec::new();
        let name = match &item.primitive {
            Primitive::Path {
                points: at,
                closed,
                smooth,
            } => {
                fields.push(("points", points(at)));
                fields.push(("closed", Value::Bool(*closed)));
                fields.push(("smooth", Value::Bool(*smooth)));
                "path"
            }
            Primitive::Axis {
                from,
                to,
                range,
                ticks,
                title,
            } => {
                fields.push(("points", points(&[*from, *to])));
                fields.push((
                    "range",
                    Value::Array(
                        [Value::Float(range.0.into()), Value::Float(range.1.into())]
                            .into_iter()
                            .collect(),
                    ),
                ));
                fields.push((
                    "ticks",
                    Value::Array(ticks.iter().map(|t| Value::Float((*t).into())).collect()),
                ));
                if !item.minor_ticks.is_empty() {
                    fields.push((
                        "minor",
                        Value::Array(
                            item.minor_ticks
                                .iter()
                                .map(|t| Value::Float((*t).into()))
                                .collect(),
                        ),
                    ));
                }
                if let Some(title) = title {
                    let content =
                        self.axis_title(&title.quantity, title.unit.as_deref(), title.form, span)?;
                    fields.push(("label", Value::Content(content)));
                }
                "axis"
            }
            Primitive::Label { at, text } => {
                fields.push(("at", point(*at)));
                fields.push((
                    "body",
                    Value::Content(Content::node(Node::Text {
                        text: text.clone(),
                        span,
                    })),
                ));
                "label"
            }
            Primitive::Text { at, text } => {
                fields.push(("at", point(*at)));
                let body = self.label_text(text, span, holders)?;
                // A child without the content its label shows has no label.
                let shows = |piece: &LabelPiece| matches!(piece, LabelPiece::Field { .. });
                if body.is_empty() && !text.pieces.is_empty() && text.pieces.iter().all(shows) {
                    return Ok(Content::new());
                }
                fields.push(("body", Value::Content(body)));
                "label"
            }
            Primitive::Shape { geometry } => {
                let (kind, at, radius) = match geometry {
                    Geometry::Rect(a, b) => ("rect", points(&[*a, *b]), None),
                    Geometry::Circle(c, r) => (
                        "circle",
                        points(&[*c]),
                        Some(("radius", Value::Float((*r).into()))),
                    ),
                    Geometry::Ellipse(c, rx, ry) => (
                        "ellipse",
                        points(&[*c]),
                        Some((
                            "radii",
                            Value::Array(
                                [Value::Float((*rx).into()), Value::Float((*ry).into())]
                                    .into_iter()
                                    .collect(),
                            ),
                        )),
                    ),
                    Geometry::Polygon(at) => ("polygon", points(at), None),
                    Geometry::Polyline(at) => ("polyline", points(at), None),
                    _ => return Ok(Content::new()),
                };
                fields.push(("geometry", Value::Str(kind.into())));
                fields.push(("points", at));
                if let Some(radius) = radius {
                    fields.push(radius);
                }
                "shape"
            }
            Primitive::Arrow { points: at } => {
                fields.push(("points", points(at)));
                "arrow"
            }
            Primitive::Contours { contours, .. } => {
                let all: Vec<(f64, f64)> = contours.iter().flatten().copied().collect();
                // The element takes no path without points, which this one
                // may be: they are taken from it again below.
                fields.push((
                    "points",
                    points(if all.is_empty() { &[(0.0, 0.0)] } else { &all }),
                ));
                "path"
            }
            Primitive::GridPaper { from, to } => {
                fields.push(("points", points(&[*from, *to])));
                "grid-paper"
            }
            Primitive::Group { items } => {
                if depth >= MAX_GROUP_DEPTH {
                    self.warn(EvalError::warning(
                        span,
                        eco_format!(
                            "groups nest more than {MAX_GROUP_DEPTH} deep in this drawing, so the \
                             deeper ones are left out"
                        ),
                    ));
                    return Ok(Content::new());
                }
                let mut body = Content::new();
                for inner in items {
                    // An item drawn from one of the instance's children
                    // (`within`, or its group's) carries the child's span,
                    // so that a step that hides the child hides it too,
                    // and the child's instance (`DRAWN_FROM`), by which the
                    // text stage styles it as that child and leaves it out
                    // where the variant does not show the child (SPEC
                    // §3.2, #1255).
                    let own = inner.within.and_then(|i| children.get(i));
                    let inner_from = own.map(|(l, _)| *l).or(from);
                    let at = own.map_or(span, |(_, s)| *s);
                    // What a group on top holds is on top.
                    let raised = (item.on_top && !inner.on_top).then(|| inner.clone().on_top());
                    let inner = raised.as_ref().unwrap_or(inner);
                    body.extend(self.primitive(
                        inner,
                        namespace,
                        at,
                        children,
                        inner_from,
                        depth + 1,
                        holders,
                    )?);
                }
                fields.push(("body", Value::Content(body)));
                if item.legend {
                    fields.push(("legend", Value::Bool(true)));
                }
                "group"
            }
            _ => return Ok(Content::new()),
        };
        // A label primitive's text is its body; a group has no label of its
        // own (SPEC §9.1), and any other primitive takes one.
        if item.label.is_some() && name == "group" {
            self.warn(EvalError::warning(
                span,
                "a group of primitives takes no label, so this one is left out; label one of \
                 the primitives it holds",
            ));
        }
        // Only a group is a legend.
        if item.legend && name != "group" {
            self.warn(EvalError::warning(
                span,
                eco_format!(
                    "only a group of primitives is a legend, so this `{name}` is drawn as one \
                     primitive"
                ),
            ));
        }
        if let Some(side) = item.side {
            if name == "group" {
                self.warn(EvalError::warning(
                    span,
                    "a group of primitives has no label, so its `label-side` is left out; give \
                     it to the primitives it holds",
                ));
            } else {
                fields.push(("label-side", Value::Str(side.name().into())));
            }
        }
        // Minor ticks are an axis's alone.
        if !item.minor_ticks.is_empty() && name != "axis" {
            self.warn(EvalError::warning(
                span,
                eco_format!("only an axis has minor ticks, so those of this `{name}` are left out"),
            ));
        }
        if let Some(label) = &item.label
            && !matches!(name, "label" | "group")
        {
            let content = self.label_text(label, span, holders)?;
            fields.push(("label", Value::Content(content)));
        }
        if let Some(class) = &item.class {
            fields.push(("class", Value::Str(class.clone())));
        }
        // A generator may draw in any units, which the frame of its
        // drawing scales to its size, however large they are (the plot
        // component draws in a frame of its own; its axes' values are
        // the data's).
        let unbounded = std::mem::replace(&mut self.unbounded_geometry, true);
        let content = self.builtin(name, fields, span);
        self.unbounded_geometry = unbounded;
        let mut content = content?;
        if let Some(from) = from
            && name != "group"
            && let Some(element) = content.last_element_mut()
        {
            element.fields.insert(DRAWN_FROM.into(), drawn_from(from));
        }
        if let Primitive::Contours {
            contours,
            closed,
            ends,
        } = &item.primitive
            && let Some(element) = content.last_element_mut()
        {
            let rows = [ends.0, ends.1]
                .into_iter()
                .map(Value::Bool)
                .chain(contours.iter().map(|row| Value::Int(row.len() as i64)));
            element
                .fields
                .insert(DRAWN_ROWS.into(), Value::Array(rows.collect()));
            element.fields.insert("closed".into(), Value::Bool(*closed));
            if contours.iter().all(|row| row.is_empty()) {
                element.fields.insert("points".into(), points(&[]));
            }
        }
        if name != "group"
            && let Some(element) = content.last_element_mut()
        {
            if let Some(way) = item.towards.filter(|(x, y)| x.is_finite() && y.is_finite()) {
                element.fields.insert(DRAWN_TOWARDS.into(), point(way));
            }
            if item.marked {
                element
                    .fields
                    .insert(DRAWN_MARKED.into(), Value::Bool(true));
            }
            if item.held_back {
                element.fields.insert(HELD_BACK.into(), Value::Bool(true));
            }
            for (field, value) in [(DRAWN_ORDER, item.order), (DRAWN_TONE, item.tone)] {
                if value != 0.0 && value.is_finite() {
                    element
                        .fields
                        .insert(field.into(), Value::Float(value.into()));
                }
            }
        }
        if name == "grid-paper"
            && let Some(element) = content.last_element_mut()
        {
            element.fields.insert(DRAWN_FILL.into(), Value::Bool(true));
        }
        if item.on_top
            && name != "group"
            && let Some(element) = content.last_element_mut()
        {
            element
                .fields
                .insert(DRAWN_ON_TOP.into(), Value::Bool(true));
        }
        let Some(wrapper) = &item.element else {
            return Ok(content);
        };
        let name = QualifiedName::qualified(namespace.clone(), wrapper.clone());
        let args = Args::new(
            span,
            [Arg {
                span,
                name: Some(BODY.into()),
                scope: None,
                value: Value::Content(content),
                spelling: None,
            }]
            .into_iter()
            .collect(),
        );
        self.instantiate(&name, args, span)
    }

    /// Text a generator draws as content (SPEC §9.3): its words as text,
    /// its maths as inline formulas and its quantities as `qty(..)` sets
    /// them.
    fn label_text(
        &mut self,
        text: &LabelText,
        span: Span,
        holders: &[Element],
    ) -> EvalResult<Content> {
        let mut content = Content::new();
        for piece in &text.pieces {
            match piece {
                LabelPiece::Text(text) => content.extend(Content::node(Node::Text {
                    text: text.clone(),
                    span,
                })),
                LabelPiece::Math(source) => {
                    let root = folio_syntax::parse_math(source);
                    let broken = !root.errors_and_warnings().0.is_empty();
                    let formula = match root.cast::<folio_syntax::ast::Math<'_>>() {
                        Some(math) if !broken => self.formula(math, span),
                        _ => Err(EvalError::new(
                            span,
                            eco_format!("the label's maths `{source}` does not parse"),
                        )
                        .into()),
                    };
                    match formula.and_then(|f| self.math_content(f, false, span)) {
                        Ok(math) => content.extend(math),
                        // Maths a label cannot set is left out, with a
                        // warning at the instance.
                        Err(Stop::Error(error)) => self.warn(EvalError::warning(
                            span,
                            eco_format!("a label's maths is left out: {}", error.message),
                        )),
                        Err(stop) => return Err(stop),
                    }
                }
                LabelPiece::Quantity { value, unit } => {
                    match self.quantity_content(*value, unit.as_deref(), false, span) {
                        Ok(quantity) => content.extend(quantity),
                        Err(Stop::Error(error)) => self.warn(EvalError::warning(
                            span,
                            eco_format!("a label's quantity is left out: {}", error.message),
                        )),
                        Err(stop) => return Err(stop),
                    }
                }
                LabelPiece::Field { child, field } => {
                    match holders.get(*child).and_then(|c| c.field(field.as_str())) {
                        // What it holds is made here too, so it is told apart
                        // from what the child's field holds.
                        Some(Value::Content(written)) => content.extend(made_again(written)),
                        Some(Value::Str(text)) => content.extend(Content::node(Node::Text {
                            text: text.clone(),
                            span,
                        })),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        Ok(content)
    }

    /// The title of an axis: its quantity as a variable of maths and its
    /// unit as `unit(..)` sets it, after a slash or in parentheses (SPEC
    /// §13.3).
    fn axis_title(
        &mut self,
        quantity: &str,
        unit: Option<&str>,
        form: AxisTitleForm,
        span: Span,
    ) -> EvalResult<Content> {
        let row = folio_math::Row::new(
            quantity
                .chars()
                .map(|c| folio_math::Node::symbol(c, span))
                .collect::<Vec<_>>(),
        );
        let formula = folio_math::Formula::new([folio_math::Line {
            row,
            label: None,
            span,
        }]);
        let mut content = self.math_content(formula, false, span)?;
        if let Some(unit) = unit {
            let text = |text: &str| {
                Content::node(Node::Text {
                    text: text.into(),
                    span,
                })
            };
            // The unit as the maths function `unit` that a component in use
            // declares sets it (D-1584-1), or as its text where none does.
            let unit = match self.core_math_call("unit", vec![Value::Str(unit.into())], span) {
                Ok(Some(unit)) => Some(unit),
                Ok(None) => {
                    self.warn(no_units(span, "an axis title's unit"));
                    Some(text(unit))
                }
                // A unit the title cannot set is left out, with a warning.
                Err(Stop::Error(error)) => {
                    self.warn(EvalError::warning(
                        span,
                        eco_format!("the axis title's unit is left out: {}", error.message),
                    ));
                    None
                }
                Err(stop) => return Err(stop),
            };
            if let Some(unit) = unit {
                if form == AxisTitleForm::Parentheses {
                    content.extend(text(" ("));
                    content.extend(unit);
                    content.extend(text(")"));
                } else {
                    content.extend(text(" / "));
                    content.extend(unit);
                }
            }
        }
        Ok(content)
    }
}

/// Gives the elements a drawing made their locations: each told apart from
/// the instance's own and from each other's by its place in the body, in
/// document order, and made at the instance's origin. The children written
/// in the instance keep theirs.
fn locate(mut body: Content, instance: Location, origin: crate::locate::Origin) -> Content {
    fn walk(
        content: &mut Content,
        instance: Location,
        origin: crate::locate::Origin,
        next: &mut u64,
    ) {
        if !content
            .nodes()
            .iter()
            .any(|n| matches!(n, Node::Element(_)))
        {
            return;
        }
        for element in content.elements_mut() {
            if element.location == Location::DETACHED {
                // Salted, so that no drawing's location is one a render
                // template derives from the same instance.
                *next += 1;
                element.location = crate::locate::derived(instance, 0x6765_6e65_7261_7465 ^ *next);
                element.origin = origin;
            }
            let keys: Vec<EcoString> = element
                .fields
                .iter()
                .filter(|(_, v)| matches!(v, Value::Content(_)))
                .map(|(k, _)| k.clone())
                .collect();
            for key in keys {
                element.fields.update(&key, false, |value| {
                    if let Value::Content(inner) = value {
                        walk(inner, instance, origin, next);
                    }
                });
            }
        }
    }
    let mut next = 0;
    walk(&mut body, instance, origin, &mut next);
    body
}

/// Content written elsewhere, made once more: its elements have no location
/// yet, so that [`locate`] gives them their own.
fn made_again(content: &Content) -> Content {
    fn walk(content: &mut Content) {
        for element in content.elements_mut() {
            element.location = Location::DETACHED;
            let keys: Vec<EcoString> = element
                .fields
                .iter()
                .filter(|(_, v)| matches!(v, Value::Content(_)))
                .map(|(k, _)| k.clone())
                .collect();
            for key in keys {
                element.fields.update(&key, false, |value| {
                    if let Value::Content(inner) = value {
                        walk(inner);
                    }
                });
            }
        }
    }
    let mut out = content.clone();
    walk(&mut out);
    out
}

/// The children of an instance that a generator reads: the elements of its
/// component in its body, in order, including those inside content for
/// some variants (`#in-variant`, `#except-variant`), which Select keeps
/// or leaves out per variant after the generator has drawn them, and inside
/// step controls and styled spans (`#only`, `#uncover`, `#alert`,
/// `#styled`), which the steps of a slide show or hide as they do any
/// content (SPEC §10.1). Each child is given with whether it stands in
/// content for some variants.
fn children(element: &Element, namespace: &Name) -> Vec<(Element, bool)> {
    let mut out = Vec::new();
    if let Some(Value::Content(body)) = element.fields.get(BODY) {
        collect(body, namespace, false, &mut out);
    }
    out
}

fn collect(body: &Content, namespace: &Name, some: bool, out: &mut Vec<(Element, bool)>) {
    for node in body.nodes() {
        match node {
            Node::Element(child) if is_child(child, namespace) => out.push((child.clone(), some)),
            Node::Element(wrapper) if is_wrapper(wrapper) => {
                if let Some(Value::Content(inner)) = wrapper.fields.get(BODY) {
                    collect(inner, namespace, some || is_variant_block(wrapper), out);
                }
            }
            _ => {}
        }
    }
}

/// The body with each child's primitives joined to its body, the children
/// counted in the order [`children`] gives them.
fn splice(body: &Content, namespace: &Name, theirs: &[Content], next: &mut usize) -> Content {
    let mut out = Content::new();
    for node in body.nodes() {
        match node {
            Node::Element(child) if is_child(child, namespace) => {
                let mut child = child.clone();
                if let Some(extra) = theirs.get(*next)
                    && !extra.is_empty()
                {
                    let mut inner = match child.fields.get(BODY) {
                        Some(Value::Content(inner)) => inner.clone(),
                        _ => Content::new(),
                    };
                    inner.extend(extra.clone());
                    child.fields.insert(BODY.into(), Value::Content(inner));
                }
                *next += 1;
                out.extend(Content::node(Node::Element(child)));
            }
            Node::Element(wrapper) if is_wrapper(wrapper) => {
                let mut wrapper = wrapper.clone();
                if let Some(Value::Content(inner)) = wrapper.fields.get(BODY) {
                    let inner = splice(inner, namespace, theirs, next);
                    wrapper.fields.insert(BODY.into(), Value::Content(inner));
                }
                out.extend(Content::node(Node::Element(wrapper)));
            }
            other => out.extend(Content::node(other.clone())),
        }
    }
    out
}

fn is_variant_block(element: &Element) -> bool {
    element.name.namespace.is_none()
        && matches!(element.name.name.as_str(), "in-variant" | "except-variant")
}

/// Whether an element wraps the children of a generated graphic as content
/// around them does: content for some variants, a step control or a styled
/// span.
pub(crate) fn is_wrapper(element: &Element) -> bool {
    is_variant_block(element)
        || (element.name.namespace.is_none()
            && matches!(
                element.name.name.as_str(),
                "only" | "uncover" | "alert" | "styled"
            ))
}

fn is_child(element: &Element, namespace: &Name) -> bool {
    element.name.namespace.as_ref() == Some(namespace)
}

/// The view of an instance and its children: their fields with plain
/// values; functions and content are left out.
fn view(element: &Element, children: &[Element]) -> Instance {
    let mut out = flat(element);
    out.parts = EcoVec::from([Part::new(
        Name::new(BODY).expect("an identifier"),
        children.iter().map(flat),
    )]);
    out
}

pub(super) fn flat(element: &Element) -> Instance {
    let mut out = Instance::new(element.name.clone(), element.location);
    out.label = element.label.clone();
    out.fields = element
        .fields
        .iter()
        .filter_map(|(key, value)| Some((Name::new(key)?, plain(value)?)))
        .collect();
    out
}

/// Whether a value has a plain form, as a field of type `any` holds
/// (SPEC §3.2).
pub(super) fn is_plain(value: &Value) -> bool {
    plain(value).is_some()
}

/// A value as plain data, if it has a plain form.
pub(crate) fn plain(value: &Value) -> Option<Plain> {
    Some(match value {
        Value::None => Plain::None,
        Value::Auto => Plain::Auto,
        Value::Bool(b) => Plain::Bool(*b),
        Value::Int(i) => Plain::Int(*i),
        Value::Float(f) => Plain::Number(*f),
        Value::Str(s) | Value::Label(s) => Plain::Str(s.clone()),
        Value::Length(length) if length.is_absolute() => Plain::Length(length.abs),
        Value::Ratio(ratio) => Plain::Ratio(*ratio),
        Value::Angle(angle) => Plain::Angle(angle.0),
        Value::Color(color) => Plain::Color(*color),
        Value::Duration(duration) => Plain::Duration(Scalar::new(duration.seconds())),
        Value::Array(items) => {
            Plain::Array(items.as_slice().iter().map(plain).collect::<Option<_>>()?)
        }
        // A component reads a dictionary by keys that are names; the
        // others, such as a JSON key `t (s)`, are left out.
        Value::Dict(dict) => {
            let mut pairs = EcoVec::new();
            for (key, value) in dict.iter() {
                if let Some(key) = Name::new(key) {
                    pairs.push((key, plain(value)?));
                }
            }
            Plain::Dict(pairs)
        }
        _ => return None,
    })
}

/// What the core offers a generator: the instance's functions sampled with
/// the evaluator, the declared properties' computed values, and text
/// measured in the computed fonts.
struct Cx<'a, 'v> {
    vm: &'a mut Vm<'v>,
    children: &'a [Element],
    /// Whether each child is shown by some variants only.
    some: &'a [bool],
    /// The declared properties' values: the instance's, then each child's.
    properties: &'a [&'a EcoVec<(EcoString, Plain)>],
    /// The families of the computed `font`: the instance's, then each
    /// child's.
    fonts: &'a [&'a EcoVec<EcoString>],
    /// The case letters are set in and its language: the instance's, then
    /// each child's.
    cases: &'a [&'a (folio_text::Case, Option<folio_text::Lang>)],
    span: Span,
    /// The view of a dynamic element it is drawn for.
    shown: Option<&'a View>,
    /// What the drawing it takes the place of kept.
    kept: Option<&'a [f64]>,
    /// The samples taken of each child's function.
    samples: Vec<usize>,
    /// What stopped evaluation while sampling, which `drawing` passes on.
    fatal: Option<Stop>,
    /// The first error of each child's function, by the child.
    failed: Vec<(usize, EcoString)>,
}

impl Drop for Cx<'_, '_> {
    /// The calls made while sampling are kept only while the plot samples.
    fn drop(&mut self) {
        self.vm.forget_made();
    }
}

impl Cx<'_, '_> {
    /// Keeps the first error of a child's function.
    fn fail(&mut self, child: usize, message: EcoString) {
        if !self.failed.iter().any(|(c, _)| *c == child) {
            self.failed.push((child, message));
        }
    }

    /// What the function in a field of a child gives at some numbers.
    fn called(&mut self, child: usize, field: &str, at: &[f64]) -> Option<Value> {
        let Some(Value::Func(func)) = self.children.get(child)?.field(field) else {
            return None;
        };
        let taken = self.samples.get_mut(child)?;
        if *taken >= MAX_SAMPLES || !at.iter().all(|x| x.is_finite()) {
            return None;
        }
        *taken += 1;
        let func: Func = func.clone();
        let args = Args::new(
            self.span,
            at.iter()
                .map(|x| Arg {
                    span: self.span,
                    name: None,
                    scope: None,
                    value: Value::Float((*x).into()),
                    spelling: None,
                })
                .collect(),
        );
        if self.fatal.is_some() {
            return None;
        }
        // Unmemoised: the sample points move with every edit of the plot
        // (#901).
        // Only a closure, bound or not, is called so; a native's own
        // calls are memoised.
        let mut inner = &func;
        while let Func::With(applied) = inner {
            inner = applied.func();
        }
        let direct = matches!(inner, Func::Closure(_));
        let unmemoised = std::mem::replace(&mut self.vm.unmemoised, direct);
        let called = self.vm.call(func, args, self.span);
        self.vm.unmemoised = unmemoised;
        match called {
            Ok(value) => Some(value),
            Err(Stop::Error(error)) if !self.vm.exhausted() => {
                self.fail(child, error.message.clone());
                None
            }
            Err(Stop::Reported) => None,
            Err(stop) => {
                self.fatal = Some(stop);
                None
            }
        }
    }
}

impl GraphicCx for Cx<'_, '_> {
    fn sample(&mut self, child: usize, field: &str, x: f64) -> Option<f64> {
        match self.called(child, field, &[x])? {
            Value::Int(n) => Some(n as f64),
            Value::Float(f) => Some(f.get()).filter(|f| f.is_finite()),
            other => {
                let gives = other.type_name();
                self.fail(
                    child,
                    eco_format!("it gives {gives} where a number is needed"),
                );
                None
            }
        }
    }

    fn has_function(&self, child: usize, field: &str) -> bool {
        let child = self.children.get(child);
        child.is_some_and(|child| matches!(child.field(field), Some(Value::Func(_))))
    }

    fn sample_at(&mut self, child: usize, field: &str, at: &[f64]) -> Option<EcoVec<f64>> {
        let value = self.called(child, field, at)?;
        let numbers: Option<EcoVec<f64>> = match &value {
            Value::Array(items) => items.as_slice().iter().map(super::graphic_number).collect(),
            one => super::graphic_number(one).map(|n| EcoVec::from([n])),
        };
        let Some(numbers) = numbers else {
            let gives = value.type_name();
            self.fail(
                child,
                eco_format!("it gives {gives} where a number or an array of numbers is needed"),
            );
            return None;
        };
        numbers.iter().all(|n| n.is_finite()).then_some(numbers)
    }

    fn view(&self) -> Option<&View> {
        self.shown
    }

    fn kept(&self) -> Option<&[f64]> {
        self.kept
    }

    fn measure(&mut self, text: &str, size: Abs) -> Option<Size> {
        let families = self.fonts.first().copied();
        measure(self.vm, families, self.cases.first().copied(), text, size)
    }

    fn measure_for(&mut self, child: Option<usize>, text: &str, size: Abs) -> Option<Size> {
        let at = child.map_or(0, |c| c + 1);
        let families = self.fonts.get(at).or(self.fonts.first()).copied();
        let case = self.cases.get(at).or(self.cases.first()).copied();
        measure(self.vm, families, case, text, size)
    }

    fn property(&self, child: Option<usize>, name: &str) -> Option<Plain> {
        let at = child.map_or(Some(0), |c| (c < self.children.len()).then_some(c + 1))?;
        self.properties
            .get(at)?
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
    }

    fn in_some_variants(&self, child: usize) -> bool {
        self.some.get(child).copied().unwrap_or(false)
    }
}

/// `text` shaped on one line in the first of `families` the project's
/// fonts know, else in the initial text font (SPEC §2.5): its advance, and
/// the font's ascender and descender at `size`.
fn measure(
    vm: &Vm<'_>,
    families: Option<&EcoVec<EcoString>>,
    case: Option<&(folio_text::Case, Option<folio_text::Lang>)>,
    text: &str,
    size: Abs,
) -> Option<Size> {
    let fonts = crate::fonts::fonts(vm.db, vm.project);
    let variant = folio_fonts::FontVariant::default();
    let face = families
        .into_iter()
        .flatten()
        .find_map(|family| fonts.select(family, variant))
        .or_else(|| fonts.select(INITIAL_FAMILY, variant))?;
    let font = fonts.faces()[face].font()?;
    let shaping = vm.db.text_cache().font(font.data(), font.index())?;
    let metrics = font.metrics();
    let height = metrics.to_em(metrics.ascender) - metrics.to_em(metrics.descender);
    if text.is_empty() {
        return Some(Size::new(Abs::zero(), size * height));
    }
    let paragraph = Paragraph {
        text: text.into(),
        segments: EcoVec::from([Segment {
            range: 0..text.len(),
            kind: SegmentKind::Text {
                font: Some(shaping),
                features: EcoVec::new(),
                case: case.map_or(folio_text::Case::AsWritten, |(case, _)| *case),
            },
            // The language decides only the case mappings here.
            lang: case.and_then(|(_, lang)| lang.clone()),
            hyphenate: false,
            anchor: false,
        }]),
    };
    let shaped = vm.db.text_cache().shape(&paragraph);
    let mut advance = 0.0;
    for item in &shaped.items {
        if let folio_text::ItemKind::Glyphs {
            glyphs,
            units_per_em,
        } = &item.kind
        {
            let units: i64 = glyphs.iter().map(|g| i64::from(g.x_advance)).sum();
            advance += units as f64 / f64::from((*units_per_em).max(1));
        }
    }
    Some(Size::new(size * advance, size * height))
}

/// The warning where the core sets a quantity or a unit and no component
/// in use declares the maths function that sets it (D-1584-1).
pub(super) fn no_units(span: Span, what: &str) -> EvalError {
    EvalError::warning(
        span,
        eco_format!("{what} is set as plain text: no component in use declares `qty` and `unit`"),
    )
    .with_hint("declare the `units` component in `[components]` of folio.toml: `units = {}`")
    .with_code("no-units")
}

impl Vm<'_> {
    /// A value with its unit, as the maths function `qty` that a component
    /// in use declares sets it, or alone, as `num` does; as plain text,
    /// with a warning, where no component declares `qty` (D-1584-1). A
    /// whole value is an integer where `whole_as_int` asks, as a dynamic
    /// element's fallback writes it (`300000000`), and otherwise a float,
    /// in the shorter form of D-324-2 (`3 × 10⁸`), as a generator's label
    /// writes it.
    pub(super) fn quantity_content(
        &mut self,
        value: f64,
        unit: Option<&str>,
        whole_as_int: bool,
        span: Span,
    ) -> EvalResult<Content> {
        let number = if whole_as_int && value.fract() == 0.0 && value.abs() < 1e15 {
            Value::Int(value as i64)
        } else {
            Value::Float(value.into())
        };
        let Some(unit) = unit else {
            let mut args = Args::new(
                span,
                [Arg {
                    span,
                    name: None,
                    scope: None,
                    value: number,
                    spelling: None,
                }]
                .into_iter()
                .collect(),
            );
            return Ok(match super::library::num_value(self, &mut args)? {
                Value::Content(content) => content,
                _ => Content::new(),
            });
        };
        if let Some(content) =
            self.core_math_call("qty", vec![number.clone(), Value::Str(unit.into())], span)?
        {
            return Ok(content);
        }
        self.warn(no_units(span, "a quantity"));
        let mut content = Content::new();
        let mut args = Args::new(
            span,
            [Arg {
                span,
                name: None,
                scope: None,
                value: number,
                spelling: None,
            }]
            .into_iter()
            .collect(),
        );
        if let Value::Content(num) = super::library::num_value(self, &mut args)? {
            content.extend(num);
        }
        content.extend(Content::node(Node::Text {
            text: eco_format!("\u{a0}{unit}"),
            span,
        }));
        Ok(content)
    }
}
