//! Graphic generators in evaluation (SPEC §3.2, §9, §13.3): an instance of
//! an element that a component draws is handed to the component when it is
//! made, with a view of its fields and its children's, and what the
//! component draws becomes built-in graphic primitives in its content.
//!
//! A primitive drawn inside one of the instance's children joins that
//! child's body, so it takes the child's style (`series.measured { .. }`);
//! one wrapped in an element of the component is an instance of that
//! element, so rules address it by name (`plot gridline { .. }`). The text
//! stage then collects the instance as a drawing (`crate::text`), its
//! children and wrappers as groups. Evaluation is memoised per item, so an
//! edit to a data file one plot reads draws only that plot again.

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    Abs, BODY, GraphicCx, GraphicItem, Instance, Name, Part, Primitive, QualifiedName, Scalar,
    Size, Value as Plain,
};
use folio_syntax::Span;
use folio_text::{Paragraph, Segment, SegmentKind};

use super::content::{Content, Element, Node};
use super::error::{EvalError, EvalResult, Stop};
use super::value::{Arg, Args, Func, Value};
use super::vm::Vm;
use crate::db::component_host;

/// The first family of the initial `font` chain (SPEC §2.5), which text
/// measurement sets text in.
const INITIAL_FAMILY: &str = "New Computer Modern";

/// The most samples a generator takes of the function of one child, so
/// that a generator cannot make a drawing of millions of points.
const MAX_SAMPLES: usize = 20_000;

impl Vm<'_> {
    /// The instance `element` with what its component draws for it added
    /// to its content, when the element is one a component draws; else
    /// the instance as it is.
    pub(super) fn generated(&mut self, element: Element) -> EvalResult<Element> {
        let Some(namespace) = element.name.namespace.clone() else {
            return Ok(element);
        };
        let Some(host) = component_host(self.db, self.project) else {
            return Ok(element);
        };
        let Some(component) = host.components().find(|c| {
            c.manifest.namespace() == namespace
                && c.declarations
                    .generators
                    .iter()
                    .any(|g| g.element == element.name.name)
        }) else {
            return Ok(element);
        };
        let span = element.span;
        let (children, some): (Vec<Element>, Vec<bool>) =
            children(&element, &namespace).into_iter().unzip();
        let view = view(&element, &children);
        let (graphic, fatal, failed) = {
            let mut cx = Cx {
                vm: self,
                children: &children,
                some: &some,
                span,
                samples: vec![0; children.len()],
                fatal: None,
                failed: Vec::new(),
            };
            let graphic = component.generate(element.name.name.as_str(), &view, &mut cx);
            (graphic, cx.fatal.take(), std::mem::take(&mut cx.failed))
        };
        // What stops evaluation stops it here too: a function that reads
        // `variant` while the item is evaluated for every variant, or one
        // that runs past a limit (SPEC §2.1, §14.3).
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
            return Ok(element);
        };
        for problem in &graphic.problems {
            let at = problem
                .within
                .and_then(|i| children.get(i))
                .map_or(span, |c| c.span);
            self.warn(EvalError::warning(at, problem.message.clone()));
        }
        // The primitives of the instance, and of each child, in order.
        let mut own = Content::new();
        let mut theirs: Vec<Content> = vec![Content::new(); children.len()];
        for item in &graphic.items {
            // A child's primitives come from the child: its span, as the
            // source of the shapes they draw. A step that hides the child
            // (`#uncover`) removes the shapes of its source from its page,
            // and a click on its line finds it (SPEC §10.1).
            let at = item
                .within
                .and_then(|i| children.get(i))
                .map_or(span, |c| c.span);
            let content = self.primitive(item, &namespace, at)?;
            match item.within.filter(|&i| i < children.len()) {
                Some(i) => theirs[i].extend(content),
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
        let mut element = element;
        element.fields.insert(BODY.into(), Value::Content(drawn));
        Ok(element)
    }

    /// A primitive a generator drew, as a built-in primitive element,
    /// wrapped in the component's element where the item asks for one.
    fn primitive(
        &mut self,
        item: &GraphicItem,
        namespace: &Name,
        span: Span,
    ) -> EvalResult<Content> {
        let point = |(x, y): (f64, f64)| -> Value {
            Value::Array(
                [Value::Float(x.into()), Value::Float(y.into())]
                    .into_iter()
                    .collect(),
            )
        };
        let mut fields: Vec<(&str, Value)> = Vec::new();
        let name = match &item.primitive {
            Primitive::Path {
                points,
                closed,
                smooth,
            } => {
                fields.push((
                    "points",
                    Value::Array(points.iter().copied().map(point).collect()),
                ));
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
                fields.push((
                    "points",
                    Value::Array([point(*from), point(*to)].into_iter().collect()),
                ));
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
                if let Some(title) = title {
                    let content = self.axis_title(&title.quantity, title.unit.as_deref(), span)?;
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
            _ => return Ok(Content::new()),
        };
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
        let content = content?;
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

    /// The title of an axis: its quantity as a variable of maths, a
    /// slash, and its unit as `unit(..)` sets it (SPEC §13.3).
    fn axis_title(
        &mut self,
        quantity: &str,
        unit: Option<&str>,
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
            content.extend(Content::node(Node::Text {
                text: " / ".into(),
                span,
            }));
            let mut args = Args::new(
                span,
                [Arg {
                    span,
                    name: None,
                    scope: None,
                    value: Value::Str(unit.into()),
                    spelling: None,
                }]
                .into_iter()
                .collect(),
            );
            match super::library::unit_value(self, &mut args) {
                Ok(Value::Content(unit)) => content.extend(unit),
                Ok(_) => {}
                // A unit the title cannot set is left out, with a warning.
                Err(Stop::Error(error)) => self.warn(EvalError::warning(
                    span,
                    eco_format!("the axis title's unit is left out: {}", error.message),
                )),
                Err(stop) => return Err(stop),
            }
        }
        Ok(content)
    }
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
                if let Some(extra) = theirs.get(*next) {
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
fn plain(value: &Value) -> Option<Plain> {
    Some(match value {
        Value::None => Plain::None,
        Value::Auto => Plain::Auto,
        Value::Bool(b) => Plain::Bool(*b),
        Value::Int(i) => Plain::Int(*i),
        Value::Float(f) => Plain::Number(*f),
        Value::Str(s) | Value::Label(s) => Plain::Str(s.clone()),
        Value::Length(length) if length.em.is_zero() => Plain::Length(length.abs),
        Value::Ratio(ratio) => Plain::Ratio(*ratio),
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
/// the evaluator, and text measured in the initial text font.
struct Cx<'a, 'v> {
    vm: &'a mut Vm<'v>,
    children: &'a [Element],
    /// Whether each child stands in content for some variants.
    some: &'a [bool],
    span: Span,
    /// The samples taken of each child's function.
    samples: Vec<usize>,
    /// What stopped evaluation while sampling, which `generated` passes on.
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

impl GraphicCx for Cx<'_, '_> {
    fn sample(&mut self, child: usize, field: &str, x: f64) -> Option<f64> {
        let Some(Value::Func(func)) = self.children.get(child)?.field(field) else {
            return None;
        };
        let taken = self.samples.get_mut(child)?;
        if *taken >= MAX_SAMPLES || !x.is_finite() {
            return None;
        }
        *taken += 1;
        let func: Func = func.clone();
        let args = Args::new(
            self.span,
            [Arg {
                span: self.span,
                name: None,
                scope: None,
                value: Value::Float(x.into()),
                spelling: None,
            }]
            .into_iter()
            .collect(),
        );
        if self.fatal.is_some() {
            return None;
        }
        let fail = |this: &mut Self, message: EcoString| {
            if !this.failed.iter().any(|(c, _)| *c == child) {
                this.failed.push((child, message));
            }
        };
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
            Ok(Value::Int(n)) => Some(n as f64),
            Ok(Value::Float(f)) => Some(f.get()).filter(|f| f.is_finite()),
            Ok(other) => {
                fail(
                    self,
                    eco_format!("it gives {} where a number is needed", other.type_name()),
                );
                None
            }
            Err(Stop::Error(error)) if !self.vm.exhausted() => {
                fail(self, error.message.clone());
                None
            }
            Err(Stop::Reported) => None,
            Err(stop) => {
                self.fatal = Some(stop);
                None
            }
        }
    }

    fn measure(&mut self, text: &str, size: Abs) -> Option<Size> {
        measure(self.vm, text, size)
    }

    fn in_some_variants(&self, child: usize) -> bool {
        self.some.get(child).copied().unwrap_or(false)
    }
}

/// `text` shaped on one line in the initial text font (SPEC §2.5): its
/// advance, and the font's ascender and descender at `size`.
fn measure(vm: &Vm<'_>, text: &str, size: Abs) -> Option<Size> {
    let fonts = crate::fonts::fonts(vm.db, vm.project);
    let face = fonts.select(INITIAL_FAMILY, folio_fonts::FontVariant::default())?;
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
            },
            lang: None,
            hyphenate: false,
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
