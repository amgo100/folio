//! Live regions in evaluation (SPEC §10.6): `#live(samples: .., bind: ..,
//! (angle, speed) => [..])`.
//!
//! A region's function is called when the explicit `#slide` around it is
//! made, since only then are the inputs of its scope known: each
//! parameter names an input in scope, the innermost first (an `#inputs`
//! inside the slide, then the slide), or an entry of `bind:`, a value that
//! another dynamic element publishes. The function is called with the
//! inputs' and bound values' defaults, and its content becomes the
//! region's body, which static targets show.
//!
//! A region with `samples` is also rendered at each of them. The slide's
//! samples are numbered across its regions in document order, from 1,
//! and each rendering is a `live-rendering` element with its `sample`
//! number; so is the caption of each input that a sample sets. The body
//! of the region holds the rendering at the defaults, sample 0, and its
//! samples' after it; the body of an input holds its caption at its
//! default, sample 0, and at each sample that sets it. Select keeps, in
//! each build, the renderings of the sample the build shows and leaves
//! the others out (`crate::variants::select`), so that a deck's sample
//! pages show the slide with one sample's values (§10.6).
//!
//! A region is sealed: its content may not hold what would reach outside
//! it, which this checks once its function has made it.

use std::collections::{HashMap, HashSet};

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{BODY, ElementKind, Location, Name, QualifiedName};
use folio_syntax::Span;
use folio_syntax::ast::{self, AstNode};

use super::content::{Content, Element, Node};
use super::error::{EvalError, EvalResult};
use super::value::{Arg, Args, Dict, Func, Value};
use super::vm::Vm;
use crate::db::component_host;

/// The built-in element of a live region.
pub(crate) const LIVE: &str = "live";
/// The built-in element of one of its renderings, or of an input's
/// caption, at a sample.
pub(crate) const RENDERING: &str = "live-rendering";
/// The field of a rendering that holds its sample's number: 0 for the
/// defaults.
pub(crate) const SAMPLE: &str = "sample";
/// The field of a rendering at the defaults that holds the samples at
/// which another rendering takes its place.
pub(crate) const EXCEPT: &str = "except";
/// The field of a rendering the overflow check measures that holds the
/// values it was made at, by parameter.
pub(crate) const CHECK: &str = "check";
/// The field of a live region whose overflow check renders only some
/// combinations of its values.
pub(crate) const PARTIAL: &str = "partial";
/// The field of a rendering that holds a region's small multiples.
pub(crate) const GRID: &str = "grid";
/// The field of a live region, in the live runtime's world scoped to a
/// slide, that holds the defaults of its parameters, in order, at which
/// [`live_body_at`] renders those the runtime gives no value.
const DEFAULTS: &str = "live-defaults";

/// The body of a live region `element` of the live runtime's world scoped
/// to a slide (SPEC §10.6, "Update path"), as evaluation made it, rendered
/// at `values`, by parameter, the others at their defaults, in a call of
/// its function alone: `Some(None)` where the call fails, and `None` where
/// the element is no such region or cannot render alone, as one a closure
/// call made. `file` is the file whose code made it, `origin` the
/// origin of the call that made the slide around it.
pub(crate) fn live_body_at(
    db: &dyn crate::db::Db,
    project: crate::db::Project,
    file: crate::project::ProjectPath,
    mode: super::Mode,
    origin: crate::locate::Origin,
    element: &Element,
    values: &[(EcoString, folio_component::Value)],
) -> Option<Option<Content>> {
    if !is(element, LIVE) {
        return None;
    }
    let span = element.span;
    let Some(Value::Func(func)) = element.field("func") else {
        return None;
    };
    let Some(Value::Array(defaults)) = element.field(DEFAULTS) else {
        return None;
    };
    let params = params(func, span).ok()?;
    if params.len() != defaults.len() {
        return None;
    }
    let mut args: Vec<Value> = defaults.as_slice().to_vec();
    for (name, value) in values {
        if let Some(i) = params.iter().position(|p| p.name == *name) {
            args[i] = from_plain(value);
        }
    }
    let mut vm = Vm::new(db, project, file, mode, 0, super::Scope::default());
    vm.origin = origin;
    let body = vm.live_body(func, &args, element, span);
    vm.forget_made();
    Some(body.ok())
}

/// Whether an element is a rendering of a region's small multiples,
/// which a build of the defaults shows where `live-static` is `grid`.
pub(crate) fn is_grid(element: &Element) -> bool {
    is(element, RENDERING) && matches!(element.field(GRID), Some(Value::Bool(true)))
}

/// Whether a build that shows sample `sample` (0 for the defaults) shows
/// the rendering `element`: the rendering at that sample, or the one at
/// the defaults where the sample has none.
pub(crate) fn rendering_shown(element: &Element, sample: u32) -> bool {
    let own = match element.field(SAMPLE) {
        Some(Value::Int(n)) => *n,
        _ => 0,
    };
    if own != 0 {
        return own == i64::from(sample);
    }
    match element.field(EXCEPT) {
        Some(Value::Array(except)) => !except
            .iter()
            .any(|n| matches!(n, Value::Int(n) if *n == i64::from(sample))),
        _ => true,
    }
}

/// Whether an element is the built-in `name`.
fn is(element: &Element, name: &str) -> bool {
    element.name.namespace.is_none() && element.name.name.as_str() == name
}

/// An input of a scope, as a region's parameter reads it.
#[derive(Clone)]
struct Input {
    /// Its `name` field.
    name: EcoString,
    /// The value it publishes before anything happens.
    default: Value,
    /// The values the overflow check renders it at.
    values: Vec<Value>,
    /// The input, whose caption the small multiples show.
    element: Element,
}

/// A parameter of a region's function, with where it is written.
struct Param {
    name: EcoString,
    span: Span,
}

impl Vm<'_> {
    /// Checks a live region as it is called, before the slide around it
    /// renders it: it takes a function and no content, `samples` is a list
    /// of dictionaries and `bind` a dictionary of published values.
    pub(super) fn check_live(&mut self, element: &Element) -> EvalResult<()> {
        if !is(element, LIVE) {
            return Ok(());
        }
        let span = element.span;
        if let Some(Value::Content(body)) = element.field(BODY)
            && !body.is_empty()
        {
            return Err(EvalError::new(
                span,
                "a live region takes no content: its function makes it",
            )
            .with_hint("write it as `#live((angle) => [..])`")
            .into());
        }
        let Some(Value::Func(func)) = element.field("func") else {
            return Ok(());
        };
        params(func, span)?;
        match element.field("samples") {
            None | Some(Value::None) => {}
            Some(Value::Array(items))
                if items.iter().all(|item| matches!(item, Value::Dict(_))) => {}
            Some(other) => {
                return Err(EvalError::new(
                    span,
                    eco_format!(
                        "`samples` takes a list of dictionaries of input values, such as \
                         `((angle: 30), (angle: 60))`, not {}",
                        super::ops::short_repr(other)
                    ),
                )
                .into());
            }
        }
        match element.field("bind") {
            None | Some(Value::None) => {}
            Some(Value::Dict(dict))
                if dict.iter().all(|(_, v)| match v {
                    Value::Dict(d) => super::runtime::published_parts(d).is_some(),
                    _ => false,
                }) => {}
            Some(_) => {
                return Err(EvalError::new(
                    span,
                    "`bind` takes a dictionary of published values, such as `(left: \
                     <timer:task>.remaining)`",
                )
                .into());
            }
        }
        match element.field("seed") {
            None | Some(Value::None | Value::Int(_) | Value::Str(_)) => Ok(()),
            Some(other) => Err(EvalError::new(
                span,
                eco_format!(
                    "a live region's `seed` is an integer or a string, not {}",
                    super::ops::short_repr(other)
                ),
            )
            .into()),
        }
    }

    /// The slide `element` with each live region in it rendered (see the
    /// module docs); any other element as it is.
    pub(super) fn live_regions(&mut self, mut element: Element) -> EvalResult<Element> {
        if is(&element, "slide") && super::dynamic::binds(&element) {
            let labelled = labelled_dynamic(&element);
            self.bind_dynamic(&mut element, &labelled);
        }
        if !is(&element, "slide") || !holds_live(&element) {
            return Ok(element);
        }
        let mut scopes = vec![self.scope_inputs(&element)];
        let mut cx = Regions {
            next_sample: 1,
            samples: HashMap::new(),
            labelled: labelled_dynamic(&element),
            arrays: HashMap::new(),
        };
        self.render_fields(&mut element, &mut scopes, &mut cx)?;
        if !cx.samples.is_empty() {
            self.sample_captions(&mut element, &cx.samples, &mut HashMap::new())?;
        }
        Ok(element)
    }

    /// The inputs that are in the scope that `element` opens: those it
    /// holds, but in the input scopes inside it.
    fn scope_inputs(&self, element: &Element) -> Vec<Input> {
        let mut out = Vec::new();
        for (_, value) in element.fields.iter() {
            for content in contents(value) {
                self.collect_inputs(content, &mut out);
            }
        }
        out
    }

    fn collect_inputs(&self, content: &Content, out: &mut Vec<Input>) {
        for node in content.nodes() {
            let Node::Element(element) = node else {
                continue;
            };
            if let Some(input) = self.input(element) {
                out.push(input);
                continue;
            }
            if self.is_input_scope(element) {
                continue;
            }
            for (_, value) in element.fields.iter() {
                for content in contents(value) {
                    self.collect_inputs(content, out);
                }
            }
        }
    }

    /// An input of a component, with its default value; `None` for
    /// another element.
    fn input(&self, element: &Element) -> Option<Input> {
        let namespace = element.name.namespace.as_ref()?;
        let host = component_host(self.db, self.project).as_ref()?;
        let component = host
            .components()
            .find(|c| &c.manifest.namespace() == namespace)?;
        let decl = component.runtime_decl(element.name.name.as_str())?;
        if !decl.input {
            return None;
        }
        let Some(Value::Str(name)) = element.field("name") else {
            return None;
        };
        let signature = component
            .runtime(element.name.name.as_str())?
            .signature(&super::instance_view(element));
        let published = signature.get("value").or_else(|| signature.presses());
        let default = published.map_or(Value::None, |v| from_plain(&v.default));
        let values = published.map_or_else(Vec::new, |v| checked_values(v, element));
        Some(Input {
            name: name.clone(),
            default,
            values,
            element: element.clone(),
        })
    }

    fn is_input_scope(&self, element: &Element) -> bool {
        let Some(namespace) = element.name.namespace.as_ref() else {
            return false;
        };
        component_host(self.db, self.project)
            .as_ref()
            .and_then(|host| {
                host.components()
                    .find(|c| &c.manifest.namespace() == namespace)
            })
            .is_some_and(|c| c.is_input_scope(element.name.name.as_str()))
    }

    /// Renders the regions in the content fields of `element`.
    fn render_fields(
        &mut self,
        element: &mut Element,
        scopes: &mut Vec<Vec<Input>>,
        cx: &mut Regions,
    ) -> EvalResult<()> {
        let keys: Vec<EcoString> = element
            .fields
            .iter()
            .filter(|(_, v)| holds_live_value(v))
            .map(|(k, _)| k.clone())
            .collect();
        for key in keys {
            let Some(value) = element.fields.remove(&key) else {
                continue;
            };
            let value = self.render_value(value, scopes, cx)?;
            element.fields.insert(key, value);
        }
        Ok(())
    }

    fn render_value(
        &mut self,
        value: Value,
        scopes: &mut Vec<Vec<Input>>,
        cx: &mut Regions,
    ) -> EvalResult<Value> {
        Ok(match value {
            Value::Content(content) => Value::Content(self.render_content(content, scopes, cx)?),
            Value::Array(items) => {
                // A list shared in a value is rendered once (#491), in one
                // scope; the map keeps it, so no other list takes its
                // place in memory while the key stands for it.
                let key = (items.storage(), items.len());
                if let Some((_, done)) = cx.arrays.get(&key) {
                    return Ok(done.clone());
                }
                let mut out = EcoVec::with_capacity(items.len());
                for item in items.iter() {
                    out.push(if holds_live_value(item) {
                        self.render_value(item.clone(), scopes, cx)?
                    } else {
                        item.clone()
                    });
                }
                let done = Value::Array(out.into_iter().collect());
                cx.arrays.insert(key, (Value::Array(items), done.clone()));
                done
            }
            other => other,
        })
    }

    fn render_content(
        &mut self,
        mut content: Content,
        scopes: &mut Vec<Vec<Input>>,
        cx: &mut Regions,
    ) -> EvalResult<Content> {
        if !content.nodes().iter().any(node_holds_live) {
            return Ok(content);
        }
        for element in content.elements_mut() {
            if is(element, LIVE) {
                self.render_region(element, scopes, cx)?;
            } else if holds_live(element) {
                let scope = self.is_input_scope(element);
                // What is rendered in a scope is rendered again in another.
                let outer = if scope {
                    let inputs = self.scope_inputs(element);
                    scopes.push(inputs);
                    Some(std::mem::take(&mut cx.arrays))
                } else {
                    None
                };
                self.render_fields(element, scopes, cx)?;
                if let Some(outer) = outer {
                    scopes.pop();
                    cx.arrays = outer;
                }
            }
        }
        Ok(content)
    }

    /// Renders one region at its defaults and at its samples, numbering
    /// these from `cx.next_sample`.
    fn render_region(
        &mut self,
        element: &mut Element,
        scopes: &[Vec<Input>],
        cx: &mut Regions,
    ) -> EvalResult<()> {
        let span = element.span;
        let Some(Value::Func(func)) = element.field("func").cloned() else {
            return Ok(());
        };
        let params = params(&func, span)?;
        let bind = match element.field("bind") {
            Some(Value::Dict(dict)) => dict.clone(),
            _ => Dict::new(),
        };
        // The default of each parameter: an input's in scope, the
        // innermost first, else a bound value's.
        let mut defaults: Vec<Value> = Vec::with_capacity(params.len());
        let mut checked: Vec<Vec<Value>> = Vec::with_capacity(params.len());
        let mut sources: Vec<Option<EcoString>> = Vec::with_capacity(params.len());
        let mut inputs: Vec<Option<Element>> = Vec::with_capacity(params.len());
        for param in &params {
            if let Some(input) = scopes
                .iter()
                .rev()
                .find_map(|scope| scope.iter().find(|i| i.name == param.name))
            {
                defaults.push(input.default.clone());
                checked.push(input.values.clone());
                sources.push(Some(input.name.clone()));
                inputs.push(Some(input.element.clone()));
            } else if let Some(Value::Dict(reference)) = bind.get(&param.name) {
                let (default, values) = self.bound_default(reference, &cx.labelled, span)?;
                defaults.push(default);
                checked.push(values);
                sources.push(None);
                inputs.push(None);
            } else {
                let mut names: Vec<String> = scopes
                    .iter()
                    .flatten()
                    .map(|i| format!("`{}`", i.name))
                    .collect();
                names.sort();
                names.dedup();
                let mut error = EvalError::new(
                    param.span,
                    eco_format!(
                        "`{}` names no input in scope and no `bind:` entry of this live region",
                        param.name
                    ),
                );
                error = if names.is_empty() {
                    error.with_hint(
                        "a live region reads the inputs of its `#slide`, or of the \
                         `#inputs[..]` it stands in, by their names",
                    )
                } else {
                    error.with_hint(eco_format!("the inputs in scope are {}", names.join(", ")))
                };
                return Err(error.into());
            }
        }
        // In the live runtime's own world, the region renders at the values
        // the runtime gives it alone: it shows no samples, and the static
        // build has checked its overflow (SPEC §10.6, "Update path"). Where
        // the world is scoped to a slide, the document renders the regions
        // at their values ([`live_body_at`]), so that a change of values
        // evaluates nothing here again: the region renders at its defaults,
        // which it keeps for that. A region a closure call makes is
        // rendered at its values in the whole deck instead: what it makes
        // takes its place from the calls around it as they return, which a
        // call of its function alone cannot repeat.
        if *crate::live::scoped(self.db, self.project) {
            let body = self.live_body(&func, &defaults, element, span)?;
            if !self.origin.is_open() {
                element.fields.insert(
                    DEFAULTS.into(),
                    Value::Array(defaults.into_iter().collect()),
                );
            }
            element.fields.insert(BODY.into(), Value::Content(body));
            return Ok(());
        }
        if let Some(runtime) = self.project.live(self.db) {
            let mut values = defaults;
            for (name, value) in runtime.values(span) {
                if let Some(i) = params.iter().position(|p| p.name == *name) {
                    values[i] = from_plain(value);
                }
            }
            let body = self.live_body(&func, &values, element, span)?;
            element.fields.insert(BODY.into(), Value::Content(body));
            return Ok(());
        }
        let default = self.render_at(&func, &defaults, span)?;
        let samples: Vec<Dict> = match element.field("samples") {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|item| match item {
                    Value::Dict(dict) => Some(dict.clone()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        // The overflow check's renderings: of every combination of the
        // values each parameter is checked at, with the samples' values.
        // The values of one element of a package go together.
        let mut axes = self.together(&params, &bind, &sources, &defaults, &cx.labelled);
        let mut exact: Vec<Vec<Value>> = Vec::new();
        for sample in &samples {
            let mut values = defaults.clone();
            for (key, value) in sample.iter() {
                if let Some(i) = params.iter().position(|p| p.name == *key) {
                    values[i] = value.clone();
                    if !checked[i].contains(value) {
                        checked[i].push(value.clone());
                    }
                }
            }
            for axis in &mut axes {
                let set = axis.of(&values);
                if !axis.values.contains(&set) {
                    axis.values.push(set);
                }
            }
            exact.push(values);
        }
        for (i, values) in checked.into_iter().enumerate() {
            if !axes.iter().any(|axis| axis.params.contains(&i)) {
                axes.push(Axis::one(i, values, &defaults[i]));
            }
        }
        let (combinations, partial) = combinations(&defaults, &axes, &exact);
        let mut checks = Content::new();
        for values in &combinations {
            let content = self.render_at(&func, values, span)?;
            let mut named = Dict::new();
            for (param, value) in params.iter().zip(values) {
                named.insert(param.name.clone(), value.clone());
            }
            checks.extend(Content::node(Node::Element(check(content, named, span))));
        }
        if partial {
            element.fields.insert(PARTIAL.into(), Value::Bool(true));
        }
        if samples.is_empty() {
            let mut body = default;
            body.extend(checks);
            element.fields.insert(BODY.into(), Value::Content(body));
            return Ok(());
        }
        let block = holds_blocks(&default);
        let numbers: Vec<u32> = (0..samples.len())
            .map(|i| cx.next_sample + u32::try_from(i).unwrap_or(u32::MAX))
            .collect();
        // The small multiples (`live-static: grid`): the defaults and each
        // sample, captioned with the values of the inputs the samples set.
        let set: Vec<usize> = (0..params.len())
            .filter(|&i| {
                inputs[i].is_some() && samples.iter().any(|s| s.get(&params[i].name).is_some())
            })
            .collect();
        let mut cells = vec![(default.clone(), defaults.clone(), set.clone())];
        let mut body = Content::node(Node::Element(rendering(0, &numbers, default, block, span)));
        for sample in samples {
            let mut values = defaults.clone();
            for (key, value) in sample.iter() {
                let Some(i) = params.iter().position(|p| p.name == *key) else {
                    let names: Vec<String> =
                        params.iter().map(|p| format!("`{}`", p.name)).collect();
                    return Err(EvalError::new(
                        span,
                        eco_format!(
                            "a sample names `{key}`, which is no parameter of this live region"
                        ),
                    )
                    .with_hint(eco_format!("its parameters are {}", names.join(", ")))
                    .into());
                };
                values[i] = value.clone();
                if let Some(input) = &sources[i] {
                    cx.samples
                        .entry(input.clone())
                        .or_default()
                        .push((cx.next_sample, value.clone()));
                }
            }
            let content = self.render_at(&func, &values, span)?;
            cells.push((content.clone(), values.clone(), set.clone()));
            body.extend(Content::node(Node::Element(rendering(
                cx.next_sample,
                &[],
                content,
                block,
                span,
            ))));
            cx.next_sample += 1;
        }
        // The small multiples are shown only where `live-static` is
        // `grid`: what cannot be made of them fails no region.
        if let Some(multiples) = self.multiples(cells, &inputs, span) {
            body.extend(Content::node(Node::Element(multiples)));
        }
        body.extend(checks);
        element.fields.insert(BODY.into(), Value::Content(body));
        Ok(())
    }

    /// The body of a region in the live runtime's world: its rendering at
    /// `values`, one per parameter, alone.
    fn live_body(
        &mut self,
        func: &Func,
        values: &[Value],
        element: &Element,
        span: Span,
    ) -> EvalResult<Content> {
        let mut body = self.render_at(func, values, span)?;
        // In the shape the static build gives a region with samples, so
        // that its box at the defaults is the box laid out there.
        if matches!(element.field("samples"), Some(Value::Array(items)) if !items.is_empty()) {
            let block = holds_blocks(&body);
            body = Content::node(Node::Element(rendering(0, &[], body, block, span)));
        }
        Ok(body)
    }

    /// The content a region's function makes from `values`, checked to be
    /// sealed.
    fn render_at(&mut self, func: &Func, values: &[Value], span: Span) -> EvalResult<Content> {
        let args = Args::new(
            span,
            values
                .iter()
                .map(|value| Arg {
                    span,
                    name: None,
                    scope: None,
                    value: value.clone(),
                    spelling: None,
                })
                .collect(),
        );
        let value = self.call(func.clone(), args, span)?;
        let content = match value {
            Value::Content(content) => content,
            other => self.display(other, span)?,
        };
        // A component's reference text, such as a citation, is set from
        // every instance in the document (D-1586-1).
        let host = component_host(self.db, self.project).as_ref();
        let reference = |name: &QualifiedName| {
            host.is_some_and(|host| {
                host.components().any(|c| {
                    name.namespace.as_ref() == Some(&c.manifest.namespace())
                        && c.declarations
                            .references
                            .iter()
                            .any(|r| r.elements.contains(&name.name))
                })
            })
        };
        sealed(&content, span, &reference)?;
        Ok(content)
    }

    /// The default of a value bound with `bind:`, the default its element,
    /// a dynamic element of the slide, publishes, and the values the
    /// overflow check renders it at.
    fn bound_default(
        &self,
        reference: &Dict,
        labelled: &HashMap<EcoString, Element>,
        span: Span,
    ) -> EvalResult<(Value, Vec<Value>)> {
        let Some((label, value)) = super::runtime::published_parts(reference) else {
            return Ok((Value::None, Vec::new()));
        };
        let Some(element) = labelled.get(&label) else {
            return Err(EvalError::new(
                span,
                eco_format!(
                    "`<{label}>` labels no dynamic element on this slide, so this live region \
                     cannot bind its `{value}`"
                ),
            )
            .with_hint("a live region binds the values of dynamic elements on its own slide")
            .into());
        };
        let Some(signature) = self.signature(element) else {
            return Ok((Value::None, Vec::new()));
        };
        // A name the signature does not publish is reported by the checks
        // of the build (`crate::runtime`).
        Ok(signature
            .get(&value)
            .map_or((Value::None, Vec::new()), |v| {
                (from_plain(&v.default), self.tried_values(v, element))
            }))
    }

    /// The values a dynamic element is tried at for a value it binds: the
    /// ends of a number's range, or every value of a boolean or a choice.
    pub(super) fn ends(
        &self,
        reference: &Dict,
        labelled: &HashMap<EcoString, Element>,
    ) -> Vec<Value> {
        let published = super::runtime::published_parts(reference).and_then(|(label, value)| {
            let element = labelled.get(&label)?;
            let signature = self.signature(element)?;
            Some((signature.get(&value)?.clone(), element))
        });
        let Some((value, element)) = published else {
            return Vec::new();
        };
        let mut values = self.tried_values(&value, element);
        use folio_component::ValueKind;
        let ranged = matches!(value.kind, ValueKind::Number | ValueKind::Duration);
        if ranged && values.len() > 2 {
            let number = |v: &Value| match v {
                Value::Int(n) => *n as f64,
                Value::Float(n) => n.get(),
                Value::Duration(d) => d.seconds(),
                _ => 0.0,
            };
            values.sort_by(|a, b| number(a).total_cmp(&number(b)));
            values = [values.first(), values.last()]
                .into_iter()
                .flatten()
                .cloned()
                .collect();
        }
        values
    }

    /// The values a published value is checked at ([`checked_values`]), or
    /// those a package's element takes as the build tries it.
    fn tried_values(
        &self,
        value: &folio_component::PublishedValue,
        element: &Element,
    ) -> Vec<Value> {
        let mut out = checked_values(value, element);
        for met in super::dynamic::met(self.db, self.project, element, value.name.as_str()) {
            if !out.contains(&met) {
                out.push(met);
            }
        }
        out
    }

    /// The parameters of a region bound to values of one dynamic element of
    /// a package, with the values it publishes at one time as the build
    /// tries it; `sources` names the inputs of the others.
    fn together(
        &self,
        params: &[Param],
        bind: &Dict,
        sources: &[Option<EcoString>],
        defaults: &[Value],
        labelled: &HashMap<EcoString, Element>,
    ) -> Vec<Axis> {
        let mut found: Vec<(EcoString, Vec<usize>, Vec<EcoString>)> = Vec::new();
        for (i, param) in params.iter().enumerate() {
            if let (None, Some(Value::Dict(reference))) = (&sources[i], bind.get(&param.name))
                && let Some((label, value)) = super::runtime::published_parts(reference)
            {
                match found.iter_mut().find(|(of, ..)| *of == label) {
                    Some((_, at, names)) => {
                        at.push(i);
                        names.push(value);
                    }
                    None => found.push((label, vec![i], vec![value])),
                }
            }
        }
        found
            .into_iter()
            .filter_map(|(label, params, names)| {
                let element = labelled.get(&label)?;
                super::dynamic::found(self.db, self.project, element)?;
                let first: Vec<Value> = params.iter().map(|&i| defaults[i].clone()).collect();
                let values =
                    super::dynamic::met_together(self.db, self.project, element, &names, &first);
                Some(Axis { params, values })
            })
            .collect()
    }

    fn signature(&self, element: &Element) -> Option<folio_component::RuntimeSignature> {
        let namespace = element.name.namespace.as_ref()?;
        let host = component_host(self.db, self.project).as_ref()?;
        let behaviour = host
            .components()
            .find(|c| &c.manifest.namespace() == namespace)?
            .runtime(element.name.name.as_str())?;
        Some(behaviour.signature(&super::instance_view(element)))
    }

    /// Gives each input that a sample sets its caption at that sample,
    /// beside its caption at its default.
    fn sample_captions(
        &mut self,
        element: &mut Element,
        samples: &HashMap<EcoString, Vec<(u32, Value)>>,
        memo: &mut HashMap<(usize, usize), (Value, Value)>,
    ) -> EvalResult<()> {
        let keys: Vec<EcoString> = element
            .fields
            .iter()
            .filter(|(_, v)| !contents(v).is_empty())
            .map(|(k, _)| k.clone())
            .collect();
        for key in keys {
            let Some(value) = element.fields.remove(&key) else {
                continue;
            };
            let value = self.caption_value(value, samples, memo)?;
            element.fields.insert(key, value);
        }
        Ok(())
    }

    fn caption_value(
        &mut self,
        value: Value,
        samples: &HashMap<EcoString, Vec<(u32, Value)>>,
        memo: &mut HashMap<(usize, usize), (Value, Value)>,
    ) -> EvalResult<Value> {
        Ok(match value {
            Value::Content(mut content) => {
                for child in content.elements_mut() {
                    if let Some(Value::Str(name)) = child.field("name").cloned()
                        && let Some(at) = samples.get(&name)
                        && self.input(child).is_some()
                    {
                        self.caption_at(child, at)?;
                    } else if !is(child, LIVE) {
                        self.sample_captions(child, samples, memo)?;
                    }
                }
                Value::Content(content)
            }
            // A list shared in a value is walked once (#491); the map keeps
            // it, so no other list takes its place in memory. A list
            // without content holds no input.
            Value::Array(items) => {
                let key = (items.storage(), items.len());
                if let Some((_, done)) = memo.get(&key) {
                    return Ok(done.clone());
                }
                let list = Value::Array(items);
                if contents(&list).is_empty() {
                    return Ok(list);
                }
                let Value::Array(items) = &list else {
                    return Ok(list);
                };
                let mut out = EcoVec::with_capacity(items.len());
                for item in items.iter() {
                    out.push(self.caption_value(item.clone(), samples, memo)?);
                }
                let done = Value::Array(out.into_iter().collect());
                memo.insert(key, (list, done.clone()));
                done
            }
            other => other,
        })
    }

    /// The small multiples of a region (SPEC §10.6, decision D-101-1):
    /// each of `cells`, a rendering with the values it was made at and the
    /// parameters whose inputs its caption names, in a cell of a grid of
    /// equal columns, at most three to a row, its caption below it. A
    /// caption follows the component's own fallback, whatever a
    /// stylesheet's `fallback` says of the input. `None` where the grid
    /// cannot be made.
    fn multiples(
        &mut self,
        cells: Vec<(Content, Vec<Value>, Vec<usize>)>,
        inputs: &[Option<Element>],
        span: Span,
    ) -> Option<Element> {
        let arg = |name: Option<&str>, value: Value| Arg {
            span,
            name: name.map(Into::into),
            scope: None,
            value,
            spelling: None,
        };
        let columns = cells.len().min(3);
        let mut grid_body = Content::new();
        for (content, values, named) in cells {
            let mut caption = Content::new();
            for &i in &named {
                let Some(input) = &inputs[i] else {
                    continue;
                };
                let Ok(one) = self.caption_of(input, &values[i], span) else {
                    continue;
                };
                if one.is_empty() {
                    continue;
                }
                if !caption.is_empty() {
                    caption.extend(Content::node(Node::Text {
                        text: ", ".into(),
                        span,
                    }));
                }
                caption.extend(one);
            }
            let mut cell = content;
            if !caption.is_empty() {
                cell.extend(Content::node(Node::Parbreak(span)));
                cell.extend(caption);
            }
            let made = self
                .instantiate(
                    &QualifiedName::unqualified(Name::new("cell").expect("a name")),
                    Args::new(
                        span,
                        [arg(None, Value::Content(cell))].into_iter().collect(),
                    ),
                    span,
                )
                .ok()?;
            grid_body.extend(made);
        }
        let tracks: Value = Value::Array(
            (0..columns)
                .map(|_| Value::Fraction(super::value::Fraction(1.0.into())))
                .collect(),
        );
        let grid = self
            .instantiate(
                &QualifiedName::unqualified(Name::new("grid").expect("a name")),
                Args::new(
                    span,
                    [
                        arg(Some("column-tracks"), tracks),
                        arg(None, Value::Content(grid_body)),
                    ]
                    .into_iter()
                    .collect(),
                ),
                span,
            )
            .ok()?;
        let mut element = rendering(0, &[], grid, true, span);
        element.fields.insert(GRID.into(), Value::Bool(true));
        Some(element)
    }

    /// An input's caption at a value: *Launch angle: 30°*.
    fn caption_of(&mut self, input: &Element, value: &Value, span: Span) -> EvalResult<Content> {
        let Some(behaviour) = behaviour(self.db, self.project, input) else {
            return Ok(Content::new());
        };
        let mut at = input.clone();
        at.fields.insert("value".into(), value.clone());
        let fallback = super::runtime::fallback(behaviour, &super::instance_view(&at));
        self.fallback_content(&fallback, &at, span)
    }

    /// Makes an input's body its caption at its default, sample 0, and at
    /// each sample in `at`.
    fn caption_at(&mut self, input: &mut Element, at: &[(u32, Value)]) -> EvalResult<()> {
        let span = input.span;
        let Some(Value::Content(own)) = input.field(BODY).cloned() else {
            return Ok(());
        };
        let Some(behaviour) = behaviour(self.db, self.project, input) else {
            return Ok(());
        };
        let numbers: Vec<u32> = at.iter().map(|(n, _)| *n).collect();
        let mut body = Content::node(Node::Element(rendering(0, &numbers, own, false, span)));
        for (sample, value) in at {
            let mut at_sample = input.clone();
            at_sample.fields.insert("value".into(), value.clone());
            let fallback = super::runtime::fallback(behaviour, &super::instance_view(&at_sample));
            let caption = self.fallback_content(&fallback, &at_sample, span)?;
            body.extend(Content::node(Node::Element(rendering(
                *sample,
                &[],
                caption,
                false,
                span,
            ))));
        }
        input.fields.insert(BODY.into(), Value::Content(body));
        Ok(())
    }
}

/// The runtime behaviour of a component's dynamic element.
fn behaviour<'d>(
    db: &'d dyn crate::db::Db,
    project: crate::db::Project,
    element: &Element,
) -> Option<&'d dyn folio_component::RuntimeBehaviour> {
    let namespace = element.name.namespace.as_ref()?;
    let host = component_host(db, project).as_ref()?;
    host.components()
        .find(|c| &c.manifest.namespace() == namespace)?
        .runtime(element.name.name.as_str())
}

/// What rendering a slide's regions keeps track of.
struct Regions {
    /// The number of the slide's next sample.
    next_sample: u32,
    /// The values each sample sets, by the input's name.
    samples: HashMap<EcoString, Vec<(u32, Value)>>,
    /// The slide's labelled elements, which `bind:` names.
    labelled: HashMap<EcoString, Element>,
    /// The lists rendered so far, by their storage.
    arrays: HashMap<(usize, usize), (Value, Value)>,
}

/// A rendering of a region, or an input's caption, at sample `sample`;
/// at the defaults, with the samples `except` at which another takes its
/// place.
fn rendering(sample: u32, except: &[u32], content: Content, block: bool, span: Span) -> Element {
    let mut fields = Dict::new();
    fields.insert(SAMPLE.into(), Value::Int(i64::from(sample)));
    if !except.is_empty() {
        fields.insert(
            EXCEPT.into(),
            Value::Array(except.iter().map(|n| Value::Int(i64::from(*n))).collect()),
        );
    }
    fields.insert(BODY.into(), Value::Content(content));
    Element {
        name: QualifiedName::unqualified(Name::new(RENDERING).expect("a name")),
        kind: if block {
            ElementKind::Block
        } else {
            ElementKind::Inline
        },
        fields,
        label: None,
        span,
        location: Location::DETACHED,
        origin: Default::default(),
    }
}

/// Whether an element is a rendering of a live region that the overflow
/// check measures.
pub(crate) fn is_check(element: &Element) -> bool {
    is(element, RENDERING) && matches!(element.field(CHECK), Some(Value::Dict(_)))
}

/// A rendering the overflow check measures, at the values `named`: a
/// block, which layout measures and gives no space.
fn check(content: Content, named: Dict, span: Span) -> Element {
    let mut element = rendering(0, &[], content, true, span);
    element.fields.insert(CHECK.into(), Value::Dict(named));
    element
}

/// The most renderings the overflow check makes of a region before it
/// checks only some combinations of its values (SPEC §10.6).
pub(crate) const MAX_CHECKS: usize = 4096;

/// Parameters of a region whose values are checked together, with the
/// values they take at one time.
struct Axis {
    params: Vec<usize>,
    /// At least one list, with a value for each of `params`.
    values: Vec<Vec<Value>>,
}

impl Axis {
    /// One parameter, at its default where it is checked at no value.
    fn one(param: usize, values: Vec<Value>, default: &Value) -> Self {
        let mut values: Vec<Vec<Value>> = values.into_iter().map(|v| vec![v]).collect();
        if values.is_empty() {
            values.push(vec![default.clone()]);
        }
        Self {
            params: vec![param],
            values,
        }
    }

    /// Its values among those of every parameter.
    fn of(&self, all: &[Value]) -> Vec<Value> {
        self.params.iter().map(|&i| all[i].clone()).collect()
    }

    /// `all` with `set` for its parameters.
    fn put(&self, all: &[Value], set: &[Value]) -> Vec<Value> {
        let mut out = all.to_vec();
        for (&i, value) in self.params.iter().zip(set) {
            out[i] = value.clone();
        }
        out
    }

    /// The values it takes where its first parameter is least or greatest.
    fn extreme(&self, greatest: bool) -> &[Value] {
        let firsts: Vec<Value> = self.values.iter().map(|set| set[0].clone()).collect();
        let first = extreme(&firsts, greatest);
        let at = firsts.iter().position(|v| *v == first).unwrap_or(0);
        &self.values[at]
    }
}

/// The combinations of values a region is rendered at for the overflow
/// check (SPEC §10.6), and whether they are only some: every combination
/// of the values each axis is checked at, where they are at most
/// [`MAX_CHECKS`]; otherwise each value of each axis with the others at
/// their least values, their defaults and their greatest values, and the
/// samples exactly. The defaults first, each combination once.
fn combinations(
    defaults: &[Value],
    axes: &[Axis],
    exact: &[Vec<Value>],
) -> (Vec<Vec<Value>>, bool) {
    let mut out: Vec<Vec<Value>> = vec![defaults.to_vec()];
    let push = |values: Vec<Value>, out: &mut Vec<Vec<Value>>| {
        if !out.contains(&values) {
            out.push(values);
        }
    };
    let product = axes
        .iter()
        .try_fold(1usize, |n, axis| n.checked_mul(axis.values.len()))
        .filter(|&n| n <= MAX_CHECKS);
    if product.is_some() {
        let mut all: Vec<Vec<Value>> = vec![defaults.to_vec()];
        for axis in axes {
            all = all
                .iter()
                .flat_map(|values| axis.values.iter().map(|set| axis.put(values, set)))
                .collect();
        }
        for values in all {
            push(values, &mut out);
        }
        return (out, false);
    }
    let ends = |greatest: bool| {
        axes.iter().fold(defaults.to_vec(), |values, axis| {
            axis.put(&values, axis.extreme(greatest))
        })
    };
    let (least, greatest) = (ends(false), ends(true));
    for axis in axes {
        for set in &axis.values {
            for others in [&least[..], defaults, &greatest[..]] {
                push(axis.put(others, set), &mut out);
            }
        }
    }
    for values in exact {
        push(values.clone(), &mut out);
    }
    (out, true)
}

/// The least or greatest number of a list of values, or its first value
/// where it holds no number.
fn extreme(values: &[Value], greatest: bool) -> Value {
    let number = |v: &Value| match v {
        Value::Int(i) => Some(*i as f64),
        Value::Float(f) => Some(f.get()),
        Value::Duration(d) => Some(d.seconds()),
        _ => None,
    };
    values
        .iter()
        .filter_map(|v| number(v).map(|n| (n, v)))
        .reduce(|a, b| if (b.0 > a.0) == greatest { b } else { a })
        .map_or_else(|| values[0].clone(), |(_, v)| v.clone())
}

/// The values the overflow check renders a published value at (SPEC
/// §10.6): a number or duration of a range at its default and at nine
/// evenly spaced values from its least to its greatest, each the nearest
/// value a step reaches where the input has a step, the greatest being the
/// last a step reaches; one of at most nine steps, a toggle's and a
/// choice's at every value; a press count at 0 to 8.
fn checked_values(value: &folio_component::PublishedValue, element: &Element) -> Vec<Value> {
    use folio_component::ValueKind;
    let default = from_plain(&value.default);
    let mut out = vec![default];
    let mut add = |v: Value| {
        if !out.contains(&v) {
            out.push(v);
        }
    };
    match (&value.kind, value.range) {
        (ValueKind::Number | ValueKind::Duration, Some((lo, hi))) => {
            let duration = matches!(value.kind, ValueKind::Duration);
            let make = |x: f64| {
                // Nine decimal places: `0.1 * 3` is 0.3, as a slider shows it.
                let x = libm::round(x * 1e9) / 1e9;
                if duration {
                    Value::Duration(super::value::Duration(x.into()))
                } else if x.fract() == 0.0 && x.abs() < 1e15 {
                    Value::Int(x as i64)
                } else {
                    Value::Float(x.into())
                }
            };
            let step = match element.field("step") {
                Some(Value::Int(n)) if *n > 0 => Some(*n as f64),
                Some(Value::Float(f)) if f.get() > 0.0 => Some(f.get()),
                _ => None,
            };
            // The values a stepped input can take: from its least value,
            // a step at a time, counted with room for rounding, up to the
            // greatest a step reaches.
            let steps = step.map(|step| libm::floor((hi - lo) / step + 1e-9) + 1.0);
            let top = match (step, steps) {
                (Some(step), Some(n)) => lo + step * (n - 1.0),
                _ => hi,
            };
            match (step, steps) {
                (Some(step), Some(n)) if n <= 9.0 => {
                    for k in 0..n as usize {
                        add(make(lo + step * k as f64));
                    }
                }
                _ => {
                    add(make(lo));
                    for k in 1..8 {
                        let x = lo + (hi - lo) * f64::from(k) / 8.0;
                        // A stepped input takes the step nearest.
                        let x = match step {
                            Some(step) => (lo + libm::round((x - lo) / step) * step).min(top),
                            None => x,
                        };
                        add(make(x));
                    }
                }
            }
            add(make(top));
        }
        (ValueKind::Bool, _) => {
            add(Value::Bool(false));
            add(Value::Bool(true));
        }
        (ValueKind::Choice(options), _) => {
            for option in options {
                add(Value::Str(option.clone()));
            }
        }
        (ValueKind::Presses, _) => {
            for n in 0..=8 {
                add(Value::Int(n));
            }
        }
        _ => {}
    }
    out
}

/// The names of the parameters of a live region's function, in order, as
/// the live runtime reads them (SPEC §10.6); `None` for an element that
/// is no region with a function of plain parameters.
pub(crate) fn region_params(element: &Element) -> Option<Vec<EcoString>> {
    if !is(element, LIVE) {
        return None;
    }
    let Some(Value::Func(func)) = element.field("func") else {
        return None;
    };
    let params = params(func, element.span).ok()?;
    Some(params.into_iter().map(|p| p.name).collect())
}

/// The parameters of a region's function: names, one per input or bound
/// value it reads.
fn params(func: &Func, span: Span) -> EvalResult<Vec<Param>> {
    let Func::Closure(closure) = func else {
        return Err(EvalError::new(
            span,
            "a live region takes a function of its inputs, such as `(angle) => [..]`",
        )
        .into());
    };
    let Some(node) = closure.node().cast::<ast::Closure<'_>>() else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for param in node.params().children() {
        match param {
            ast::Param::Pos(ast::Pattern::Normal(ast::Expr::Ident(ident))) => out.push(Param {
                name: ident.get().clone(),
                span: ident.span(),
            }),
            other => {
                return Err(EvalError::new(
                    other.to_untyped().span(),
                    "a live region's function takes plain parameters, each the name of an \
                     input or of a `bind:` entry",
                )
                .into());
            }
        }
    }
    Ok(out)
}

/// The labelled dynamic elements in a slide, by their labels.
fn labelled_dynamic(slide: &Element) -> HashMap<EcoString, Element> {
    fn walk(element: &Element, out: &mut HashMap<EcoString, Element>) {
        for (_, value) in element.fields.iter() {
            for content in contents(value) {
                for node in content.nodes() {
                    if let Node::Element(child) = node {
                        if let Some(label) = &child.label
                            && child.name.namespace.is_some()
                        {
                            out.entry(label.clone()).or_insert_with(|| child.clone());
                        }
                        walk(child, out);
                    }
                }
            }
        }
    }
    let mut out = HashMap::new();
    walk(slide, &mut out);
    out
}

/// The content a field's value holds, each list it shares looked at once:
/// `a = (a, a)` forty times is a list of 2^40 items (#491).
pub(super) fn contents(value: &Value) -> Vec<&Content> {
    fn add<'v>(value: &'v Value, seen: &mut HashSet<(usize, usize)>, out: &mut Vec<&'v Content>) {
        match value {
            Value::Content(content) => out.push(content),
            Value::Array(items) if seen.insert((items.storage(), items.len())) => {
                for item in items.iter() {
                    add(item, seen, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    add(value, &mut HashSet::new(), &mut out);
    out
}

fn holds_live(element: &Element) -> bool {
    element.fields.iter().any(|(_, v)| holds_live_value(v))
}

fn holds_live_value(value: &Value) -> bool {
    contents(value)
        .into_iter()
        .any(|content| content.nodes().iter().any(node_holds_live))
}

fn node_holds_live(node: &Node) -> bool {
    match node {
        Node::Element(element) => is(element, LIVE) || holds_live(element),
        _ => false,
    }
}

fn holds_blocks(content: &Content) -> bool {
    content.nodes().iter().any(|node| match node {
        Node::Parbreak(_) => true,
        Node::Element(element) => crate::model::is_block(element.kind),
        _ => false,
    })
}

/// Checks that a region's content is sealed (SPEC §10.6): it holds no
/// float, note, label, heading, reference text such as a citation
/// (`reference` says which elements are), step control or other live
/// region, which would reach outside it.
fn sealed(
    content: &Content,
    span: Span,
    reference: &dyn Fn(&QualifiedName) -> bool,
) -> EvalResult<()> {
    for node in content.nodes() {
        let Node::Element(element) = node else {
            continue;
        };
        let what = if matches!(element.kind, ElementKind::Float) {
            Some("a float")
        } else if matches!(element.kind, ElementKind::Note) {
            Some("a note")
        } else if element.label.is_some() {
            Some("a label")
        } else if reference(&element.name) {
            Some("a citation or other reference text")
        } else if element.name.namespace.is_none() {
            match element.name.name.as_str() {
                "heading" => Some("a heading"),
                "pause" | "only" | "uncover" | "alert" => Some("a step control"),
                "speaker" => Some("speaker notes"),
                LIVE => Some("a live region"),
                _ => None,
            }
        } else {
            None
        };
        if let Some(what) = what {
            return Err(EvalError::new(
                element.span,
                eco_format!("a live region cannot hold {what}"),
            )
            .with_hint(
                "a live region is sealed: what it shows is redrawn as its inputs change, so \
                 nothing in it may reach the rest of the document",
            )
            .with_related(
                folio_syntax::DiagSpan::from_span(span, None),
                "the live region",
            )
            .into());
        }
        for (_, value) in element.fields.iter() {
            for inner in contents(value) {
                sealed(inner, span, reference)?;
            }
        }
    }
    Ok(())
}

/// A component's plain value as a script's.
fn from_plain(value: &folio_component::Value) -> Value {
    use folio_component::Value as Plain;
    match value {
        Plain::Int(i) => Value::Int(*i),
        // A whole number is an integer, as a script writes it: a
        // stepper's count reaches `range(n)`.
        Plain::Number(n) if n.get().fract() == 0.0 && n.get().abs() < 1e15 => {
            Value::Int(n.get() as i64)
        }
        Plain::Number(n) => Value::Float(n.get().into()),
        Plain::Bool(b) => Value::Bool(*b),
        Plain::Str(s) => Value::Str(s.clone()),
        Plain::Duration(d) => Value::Duration(super::value::Duration(*d)),
        _ => Value::None,
    }
}
