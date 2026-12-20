//! Inspector forms and the insert menu (SPEC §3.2, §12.4, #151), from
//! element schemas and the components' editor affordances, as plain JSON
//! values with byte offsets in the sources' UTF-8 text.
//!
//! - [`Host::inspector_form`]: the element of a build at a place, as
//!   [`Host::inspect`] finds it, with the form that edits it: a widget per
//!   field (a question's marks as a spinner from zero in whole marks),
//!   labels and help in the editor's language, drag handles and a
//!   snapping grid (`folio::affordance::form`).
//! - [`Host::insert_menu`]: what the insert menu offers, each entry the
//!   fields and body of an `insertElement` operation
//!   (`folio::affordance::insert_menu`).

use folio::affordance::{Form, FormWidget, MenuEntry};
use serde_json::{Value, json};

use crate::host::{Host, HostResult, failed};

fn widget(widget: &FormWidget) -> Value {
    let kind = widget.kind();
    match widget {
        FormWidget::Number {
            spinner,
            min,
            max,
            step,
        } => json!({ "kind": kind, "spinner": spinner, "min": min, "max": max, "step": step }),
        FormWidget::Slider { min, max, step } => {
            json!({ "kind": kind, "min": min, "max": max, "step": step })
        }
        FormWidget::Choice(choices) => json!({ "kind": kind, "choices": choices }),
        FormWidget::Text { multiline } | FormWidget::Content { multiline } => {
            json!({ "kind": kind, "multiline": multiline })
        }
        FormWidget::Function {
            params,
            body,
            content,
        } => json!({
            "kind": kind,
            "params": params.as_deref(),
            "body": body.as_deref(),
            "content": content,
        }),
        FormWidget::DataFile {
            path,
            reader,
            rest,
            other,
            fixed,
        } => json!({
            "kind": kind,
            "path": path.as_deref(),
            "reader": reader.as_deref(),
            "rest": rest.as_str(),
            "other": other,
            "fixed": fixed,
        }),
        FormWidget::Items { items, dict } => json!({
            "kind": kind,
            "dict": dict,
            "items": items
                .iter()
                .map(|i| json!({ "name": i.name.as_deref(), "text": i.text.as_str() }))
                .collect::<Vec<_>>(),
        }),
        _ => json!({ "kind": kind }),
    }
}

fn form(form: &Form) -> Value {
    let fields: Vec<Value> = form
        .fields
        .iter()
        .map(|field| {
            json!({
                "name": field.name.as_str(),
                "label": field.label.as_str(),
                "help": field.help.as_deref(),
                "widget": widget(&field.widget),
                "type": field.ty,
                "default": field.default,
                "required": field.required,
                "written": field.written.as_ref().map(|w| json!({
                    "text": w.text,
                    "range": { "start": w.range.start, "end": w.range.end },
                    "positional": w.positional,
                })),
                "expression": field.expression,
            })
        })
        .collect();
    let handles: Vec<Value> = form
        .handles
        .iter()
        .map(|h| {
            json!({
                "field": h.field.as_str(),
                "edge": h.edge,
                "min": h.min,
                "max": h.max,
                "step": h.step,
                "per": h.per,
            })
        })
        .collect();
    json!({
        "fields": fields,
        "handles": handles,
        "grid": form.grid.map(|(x, y)| json!({ "x": x, "y": y })),
    })
}

fn entry(entry: &MenuEntry) -> Value {
    json!({
        "label": entry.label.as_str(),
        "detail": entry.detail.as_str(),
        "entry": entry.entry.as_deref(),
        "element": entry.element.as_str(),
        "kind": folio::inspect::kind_name(entry.kind),
        "fields": entry
            .fields
            .iter()
            .map(|(f, v)| json!([f.as_str(), v.as_str()]))
            .collect::<Vec<_>>(),
        "body": entry.body.as_deref(),
        "required": entry
            .required
            .iter()
            .map(|(name, ty)| json!({ "name": name.as_str(), "type": ty }))
            .collect::<Vec<_>>(),
        "shape": crate::language::body(&entry.shape),
        "wraps": entry.wraps,
        "source": entry.source.as_deref(),
    })
}

impl Host {
    /// The form an inspector shows for the element of a build at byte
    /// `start` of the source at `path`, or innermost around bytes `start`
    /// to `end`, its words in language `lang` (English where none is
    /// given): `{ fields: [{ name, label, help, widget, type, default,
    /// required, written }], handles: [{ field, edge, min, max, step, per
    /// }], grid }`, `widget` an object whose `kind` is one of `number`,
    /// `slider`, `toggle`, `choice`, `text`, `content`, `label`, `source`
    /// and `hidden`; `None` where the build styles no element there.
    pub fn inspector_form(
        &self,
        target: &str,
        variant: Option<&str>,
        path: &str,
        start: usize,
        end: Option<usize>,
        lang: Option<&str>,
    ) -> HostResult<Option<Value>> {
        let key = Host::build_key(variant, target, None)?;
        let range = start..end.unwrap_or(start).max(start);
        let found =
            folio::inspect::inspect(self.world(), key.target, key.variant.as_ref(), path, range)
                .map_err(failed)?;
        Ok(found.map(|found| {
            form(&folio::affordance::form(
                self.world(),
                &found,
                lang.unwrap_or("en"),
            ))
        }))
    }

    /// What the insert menu offers, its words in language `lang` (English
    /// where none is given): `[{ label, detail, entry, element, kind,
    /// fields: [[name, value]], body, required: [{ name, type }], shape
    /// }]`, each component's entries before its elements, so that an
    /// `insertElement` operation with `element`, `fields` and `body` makes
    /// one; a host puts the indentation of the line it inserts at after
    /// each line break of `body`.
    pub fn insert_menu(&self, lang: Option<&str>) -> Value {
        let menu = folio::affordance::insert_menu(self.world(), lang.unwrap_or("en"));
        Value::Array(menu.iter().map(entry).collect())
    }
}
