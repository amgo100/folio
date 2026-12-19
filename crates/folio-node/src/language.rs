//! What an editor's panels ask of a project (SPEC §12.3, §12.4): the
//! language server's features through the library, for hosts that hold
//! the project in memory, as plain JSON values with byte offsets in the
//! sources' UTF-8 text.
//!
//! - [`Host::complete`] and [`Host::hover`]: completion and hover at a
//!   place, as `folio::complete` and `folio::hover` answer.
//! - [`Host::inspect`]: the element at a place in a build, with its fields
//!   as its schema declares them and its call writes them, its classes and
//!   the elements around it (`folio::inspect`).
//! - [`Host::styles`]: the element's computed style with the declaration
//!   that sets each property and those it overrides, as the language
//!   server's `folio/styles` answers, with places as paths and bytes
//!   (`folio::explain`).
//! - [`Host::insertable`]: the elements a call can make, for an insert
//!   menu.
//! - [`Host::check`]: a build's diagnostics without writing its output.

use std::collections::HashMap;

use folio::inspect::{BodyShape, Inspected};
use folio::{Span, World};
use serde_json::{Value, json};

use crate::host::{Host, HostResult, cancelled, failed};

/// Bytes `start` to `end`, or the byte `start` alone.
fn span(start: usize, end: Option<usize>) -> std::ops::Range<usize> {
    start..end.unwrap_or(start).max(start)
}

fn range(range: &std::ops::Range<usize>) -> Value {
    json!({ "start": range.start, "end": range.end })
}

fn body(shape: &BodyShape) -> Value {
    match shape {
        BodyShape::None => json!("none"),
        BodyShape::Inline => json!("inline"),
        BodyShape::Blocks => json!("blocks"),
        BodyShape::Slots(slots) => json!({ "slots": slots }),
    }
}

fn inspected(element: &Inspected) -> Value {
    json!({
        "name": element.name.to_string(),
        "node": element.node.map(|n| n.into_raw().get()),
        "range": range(&element.range),
        "kind": element.kind.map(folio::inspect::kind_name),
    })
}

impl Host {
    /// What may be written at byte `byte` of the source at `path`:
    /// `{ range, items: [{ label, kind, detail, insert }] }`, `kind` one of
    /// `element`, `field`, `label`, `part`, `property`, `keyword` and
    /// `token`; `None` where nothing is offered.
    pub fn complete(&self, path: &str, byte: usize) -> Option<Value> {
        let completion = folio::complete::complete(self.world(), path, byte)?;
        let items: Vec<Value> = completion
            .items
            .iter()
            .map(|item| {
                use folio::complete::ItemKind as K;
                let kind = match item.kind {
                    K::Element => "element",
                    K::Field => "field",
                    K::Label => "label",
                    K::Part => "part",
                    K::Property => "property",
                    K::Keyword => "keyword",
                    K::Token => "token",
                    _ => "other",
                };
                json!({
                    "label": item.label.as_str(),
                    "kind": kind,
                    "detail": item.detail.as_str(),
                    "insert": item.insert.as_str(),
                })
            })
            .collect();
        Some(json!({ "range": range(&completion.range), "items": items }))
    }

    /// What hovering byte `byte` of the source at `path` shows:
    /// `{ range, text }`, the text in Markdown; `None` where nothing
    /// documented is written there.
    pub fn hover(&self, path: &str, byte: usize) -> Option<Value> {
        let hover = folio::hover::hover(self.world(), path, byte)?;
        Some(json!({ "range": range(&hover.range), "text": hover.text }))
    }

    /// The element of a build written innermost around bytes `start` to
    /// `end` of the source at `path` (`end` left out: the byte `start`;
    /// an element's own range: that element, even where a child starts
    /// where it does): `{ element: { name, node, range, kind }, label,
    /// call, fields: [{ name, type, default, required, positional, written:
    /// { text, range, positional } }], classes, body, ancestors: [{ name, node, range,
    /// kind }] }`. `node` is the world's node id that edit operations name
    /// (`null` for an element written as markup), `body` `none`, `inline`,
    /// `blocks` or `{ slots }`, and the ancestors run from the outermost
    /// in. `None` where the build styles no element written there.
    pub fn inspect(
        &self,
        target: &str,
        variant: Option<&str>,
        path: &str,
        start: usize,
        end: Option<usize>,
    ) -> HostResult<Option<Value>> {
        let key = Host::build_key(variant, target, None)?;
        let found = folio::inspect::inspect(
            self.world(),
            key.target,
            key.variant.as_ref(),
            path,
            span(start, end),
        )
        .map_err(failed)?;
        Ok(found.map(|found| {
            let fields: Vec<Value> = found
                .fields
                .iter()
                .map(|field| {
                    json!({
                        "name": field.name.as_str(),
                        "type": field.ty,
                        "default": field.default,
                        "required": field.required,
                        "positional": field.positional,
                        "written": field.written.as_ref().map(|w| json!({
                            "text": w.text,
                            "range": range(&w.range),
                            "positional": w.positional,
                        })),
                    })
                })
                .collect();
            json!({
                "element": inspected(&found.element),
                "label": found.label.as_deref(),
                "call": found.call,
                "fields": fields,
                "classes": found.classes,
                "body": body(&found.body),
                "ancestors": found.ancestors.iter().map(inspected).collect::<Vec<_>>(),
            })
        }))
    }

    /// The computed style of the element of a build written innermost
    /// around bytes `start` to `end` of the source at `path`, the element
    /// [`Host::inspect`] answers for, as the language server's
    /// `folio/styles` answers it, with places as `{ path, range }` in
    /// bytes: `{ element: { name, label, path, range }, properties: [{
    /// name, group, value, source, declaration, overridden }] }`, each
    /// declaration `{ path, range, text, selector, origin, specificity,
    /// override, fits }` (`path` `null` for a declaration in the base or a
    /// component's sheet). `None` where the build styles no element there.
    pub fn styles(
        &self,
        target: &str,
        variant: Option<&str>,
        path: &str,
        start: usize,
        end: Option<usize>,
    ) -> HostResult<Option<Value>> {
        let key = Host::build_key(variant, target, None)?;
        let world = self.world();
        let Some((element, _)) = folio::inspect::element_around(
            world,
            key.target,
            key.variant.as_ref(),
            path,
            span(start, end),
        )
        .map_err(failed)?
        else {
            return Ok(None);
        };
        let Some(explanation) =
            folio::explain::explain(world, key.target, key.variant.as_ref(), element.location)
                .map_err(failed)?
        else {
            return Ok(None);
        };
        Ok(Some(styles_json(world, &element, &explanation)))
    }

    /// The elements a call can make in the project, for an insert menu:
    /// `[{ name, detail, kind, required: [{ name, type }], body }]`, in the
    /// order completion after `#` offers them.
    pub fn insertable(&self) -> Value {
        let items: Vec<Value> = folio::inspect::insertable(self.world())
            .iter()
            .map(|item| {
                json!({
                    "name": item.name.as_str(),
                    "detail": item.detail.as_str(),
                    "kind": folio::inspect::kind_name(item.kind),
                    "required": item.required.iter().map(|(name, ty)| json!({
                        "name": name.as_str(),
                        "type": ty,
                    })).collect::<Vec<_>>(),
                    "body": body(&item.body),
                })
            })
            .collect();
        Value::Array(items)
    }

    /// Checks a build through every stage before writing its output: its
    /// diagnostics as a JSON array, each as [`Host::compile`] gives them
    /// but with its bytes in the source's text, as an editor holds it,
    /// not in the file on disk: a byte order mark is not counted.
    pub fn check(
        &self,
        target: &str,
        variant: Option<&str>,
        version: Option<&str>,
    ) -> HostResult<String> {
        let key = Host::build_key(variant, target, version)?;
        let checked = folio::check_versioned(
            self.world(),
            key.target,
            key.variant.as_ref(),
            key.version.as_ref(),
        )
        .map_err(|_| cancelled())?;
        let world = self.world();
        let resolved: Vec<_> = crate::version::with_pin_warning(world, &checked.diagnostics)
            .iter()
            .map(|d| folio::diag::resolve(world, d))
            .collect();
        serde_json::to_string(&resolved).map_err(|e| crate::host::HostError(e.to_string()))
    }
}

/// The name of a cascade origin, as the language server's `folio/styles`
/// writes it.
fn origin_name(origin: folio::style::Origin) -> &'static str {
    use folio::style::Origin as O;
    match origin {
        O::Default => "default",
        O::Base => "base",
        O::ComponentDefault => "component",
        O::Theme => "theme",
        O::Project => "project",
        O::Variant => "variant",
        O::Target => "target",
        O::Overrides => "overrides",
        O::Local => "local",
    }
}

fn styles_json(
    world: &World,
    element: &folio::explain::ElementAt,
    explanation: &folio::explain::Explanation,
) -> Value {
    let snapshot = world.snapshot();
    let mut located: HashMap<Span, Option<(String, std::ops::Range<usize>, String)>> =
        HashMap::new();
    let mut locate = |span: Span| {
        located
            .entry(span)
            .or_insert_with(|| {
                let location = folio::diag::locate(&snapshot, span.into())?;
                let source = world.source(&location.path)?;
                let text = source.text().get(location.bytes.clone())?.to_owned();
                Some((location.path.to_string(), location.bytes, text))
            })
            .clone()
    };
    let mut declaration = |decl: &folio::explain::Declaration| {
        let at = locate(decl.span);
        let selector = decl
            .selector
            .and_then(&mut locate)
            .map(|(_, _, text)| text)
            .or_else(|| decl.selector_text.as_ref().map(|t| t.to_string()));
        json!({
            "path": at.as_ref().map(|(path, _, _)| path),
            "range": at.as_ref().map(|(_, bytes, _)| range(bytes)),
            "text": at.as_ref().map(|(_, _, text)| text),
            "selector": selector,
            "origin": origin_name(decl.origin),
            "specificity": decl.specificity.map(|s| [s.0, s.1, s.2]),
            "override": decl.is_override(),
            "fits": decl.fits,
        })
    };
    let props = &explanation.properties;
    let properties: Vec<Value> = explanation
        .entries
        .iter()
        .map(|entry| {
            let prop = props.get(entry.property);
            let value = match &entry.value {
                folio::style::Computed::Value(value) => folio::explain::value_text(value),
                folio::style::Computed::Template(_) => "render { .. }".into(),
            };
            json!({
                "name": prop.name.to_string(),
                "group": props.group_name(prop.group),
                "value": value,
                "source": match entry.source {
                    folio::explain::PropertySource::Declared => "declared",
                    folio::explain::PropertySource::Inherited => "inherited",
                    folio::explain::PropertySource::Initial => "initial",
                    folio::explain::PropertySource::Manifest => "manifest",
                },
                "declaration": entry.declaration.as_ref().map(&mut declaration),
                "overridden": entry.overridden.iter().map(&mut declaration).collect::<Vec<_>>(),
            })
        })
        .collect();
    let path = folio::diag::locate(&snapshot, element.span.into()).map(|l| l.path.to_string());
    json!({
        "element": {
            "name": element.name.to_string(),
            "label": element.label.as_deref(),
            "path": path,
            "range": range(&element.range),
        },
        "properties": properties,
    })
}
