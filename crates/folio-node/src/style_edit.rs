//! Style editing for an editor's style panel and master editor (SPEC §5.4,
//! §5.5, §12.4, #152), as plain JSON values with byte offsets in the
//! sources' UTF-8 text (`folio::style_edit`).
//!
//! Every edit answers with a change, `{ files: [{ path, range: { start,
//! end }, text }], label }`: for each file, one replacement of the text the
//! project holds, which a host makes as an `editSource` operation of its
//! `Editor` (an undo step of that file), and `label` the label generated
//! for an element that had none. Nothing is changed by the call itself.
//!
//! - [`Host::stylesheets`], [`Host::style_rules`]: the project's
//!   stylesheets and a sheet's rules, `{ path, package, range, kind, selector,
//!   master, scopes, declarations: [{ property, value, range, valueRange
//!   }] }`, `kind` one of `style`, `slide-master`, `placeholder` (with
//!   `master`) and `slide-layout`, `package` the package whose stylesheet
//!   it is (only among the masters) or `null`.
//! - [`Host::set_declaration`]: a property of a rule, named `{ path, start
//!   }` or `{ path, selector, scopes }`.
//! - [`Host::element_style`]: for the element the inspector finds, its
//!   rules, the rules a panel can offer to add, and `formatting`:
//!   `overrides`, `id-rule` (with `sheet`) or `classes-only`.
//! - [`Host::format_element`]: formats it alone as the mode says.
//! - [`Host::promote`]: moves a local override into an id or class rule,
//!   checked to change no PDF build's pages.
//! - [`Host::masters`], [`Host::set_master_property`]: the master editor.

use folio::promote::PromoteTo;
use folio::style_edit::{
    self, ElementFormatting, MasterTarget, PageMasterName, RuleKind, RuleRef, SheetRule,
    StyleChange, StyleEditError,
};
use serde_json::{Value, json};

use crate::host::{Host, HostError, HostResult};

fn error(error: StyleEditError) -> HostError {
    HostError(error.to_string())
}

fn invalid(message: impl Into<String>) -> HostError {
    HostError(message.into())
}

fn range(range: &std::ops::Range<usize>) -> Value {
    json!({ "start": range.start, "end": range.end })
}

/// A change as JSON.
pub(crate) fn change_json(change: &StyleChange) -> Value {
    json!({
        "files": change.files.iter().map(|f| json!({
            "path": f.path.as_str(),
            "range": range(&f.range),
            "text": f.text.as_str(),
        })).collect::<Vec<_>>(),
        "label": change.label.as_deref(),
    })
}

fn rule_json(rule: &SheetRule) -> Value {
    let (kind, master) = match &rule.kind {
        RuleKind::Style => ("style", None),
        RuleKind::SlideMaster => ("slide-master", None),
        RuleKind::Placeholder { master } => ("placeholder", Some(master.as_str())),
        RuleKind::SlideLayout => ("slide-layout", None),
    };
    json!({
        "path": rule.path.as_str(),
        "package": rule.package.as_deref(),
        "range": range(&rule.range),
        "kind": kind,
        "selector": rule.selector.as_str(),
        "master": master,
        "scopes": rule.scopes,
        "declarations": rule.declarations.iter().map(|d| json!({
            "property": d.property.as_str(),
            "value": d.value.as_str(),
            "range": range(&d.range),
            "valueRange": range(&d.value_range),
        })).collect::<Vec<_>>(),
    })
}

fn rule_ref_json(rule: &RuleRef) -> Value {
    match rule {
        RuleRef::At { path, start } => json!({ "path": path.as_str(), "start": start }),
        RuleRef::New {
            path,
            selector,
            scopes,
        } => json!({ "path": path.as_str(), "selector": selector.as_str(), "scopes": scopes }),
    }
}

fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// A rule named `{ path, start }` or `{ path, selector, scopes }`.
fn rule_ref(value: &Value) -> HostResult<RuleRef> {
    let path = str_field(value, "path").ok_or_else(|| invalid("a rule names its `path`"))?;
    if let Some(start) = value.get("start").and_then(Value::as_u64) {
        return Ok(RuleRef::At {
            path: path.into(),
            start: usize::try_from(start).unwrap_or(usize::MAX),
        });
    }
    let selector = str_field(value, "selector")
        .ok_or_else(|| invalid("a rule names its `start` or its `selector`"))?;
    let scopes = match value.get("scopes") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|s| {
                s.as_str()
                    .map(Into::into)
                    .ok_or_else(|| invalid("a scope is a string: `variant markscheme`"))
            })
            .collect::<HostResult<_>>()?,
        Some(_) => return Err(invalid("`scopes` is a list of strings")),
    };
    Ok(RuleRef::New {
        path: path.into(),
        selector: selector.into(),
        scopes,
    })
}

fn master_name(name: &PageMasterName) -> Value {
    match name {
        PageMasterName::Default => json!({ "kind": "default", "selector": "page" }),
        PageMasterName::Pseudo(p) => {
            json!({ "kind": "pseudo", "name": p.as_str(), "selector": name.selector().as_str() })
        }
        PageMasterName::Named(n) => {
            json!({ "kind": "named", "name": n.as_str(), "selector": name.selector().as_str() })
        }
    }
}

/// A page master named by its selector: `page`, `page:first`,
/// `page.landscape`.
fn page_master(selector: &str) -> HostResult<PageMasterName> {
    PageMasterName::parse(selector).ok_or_else(|| {
        invalid(format!(
            "`{selector}` is not a page master: page, page:first, page:left, page:right or page.name"
        ))
    })
}

/// What the master editor sets: `{ kind: "page", master: "page.landscape",
/// part }`, `{ kind: "slide", name, placeholder }` or `{ kind: "layout",
/// name }`.
fn master_target(value: &Value) -> HostResult<MasterTarget> {
    let optional = |key: &str| str_field(value, key).map(Into::into);
    match str_field(value, "kind") {
        Some("page") => Ok(MasterTarget::Page {
            master: page_master(str_field(value, "master").unwrap_or("page"))?,
            part: optional("part"),
        }),
        Some("slide") => Ok(MasterTarget::Slide {
            name: str_field(value, "name")
                .ok_or_else(|| invalid("a slide master names its `name`"))?
                .into(),
            placeholder: optional("placeholder"),
        }),
        Some("layout") => Ok(MasterTarget::Layout {
            name: str_field(value, "name")
                .ok_or_else(|| invalid("a slide layout names its `name`"))?
                .into(),
        }),
        _ => Err(invalid("a master's `kind` is `page`, `slide` or `layout`")),
    }
}

fn span(start: usize, end: Option<usize>) -> std::ops::Range<usize> {
    start..end.unwrap_or(start).max(start)
}

impl Host {
    /// The project's stylesheets, as project paths.
    pub fn stylesheets(&self) -> Vec<String> {
        style_edit::stylesheets(self.world())
            .into_iter()
            .map(Into::into)
            .collect()
    }

    /// The rules of one of the project's stylesheets, in source order.
    pub fn style_rules(&self, path: &str) -> HostResult<Value> {
        let rules = style_edit::rules(self.world(), path).map_err(error)?;
        Ok(Value::Array(rules.iter().map(rule_json).collect()))
    }

    /// The change that sets `property` to `value` in a rule, written as a
    /// stylesheet writes it, or takes its declaration away with `None`.
    pub fn set_declaration(
        &self,
        rule: &Value,
        property: &str,
        value: Option<&str>,
    ) -> HostResult<Value> {
        let rule = rule_ref(rule)?;
        style_edit::set_declaration(self.world(), &rule, property, value)
            .map(|c| change_json(&c))
            .map_err(error)
    }

    /// The styles an editor can change of the element of a build written
    /// innermost around bytes `start` to `end` of the source at `path`:
    /// `{ name, label, classes, range, call, formatting: { kind, sheet },
    /// rules, suggestions }`, or `None` where the build styles none there.
    pub fn element_style(
        &self,
        target: &str,
        variant: Option<&str>,
        path: &str,
        start: usize,
        end: Option<usize>,
    ) -> HostResult<Option<Value>> {
        let key = Host::build_key(variant, target, None)?;
        let found = style_edit::element_style(
            self.world(),
            key.target,
            key.variant.as_ref(),
            path,
            span(start, end),
        )
        .map_err(error)?;
        Ok(found.map(|style| {
            let formatting = match &style.formatting {
                ElementFormatting::Overrides => json!({ "kind": "overrides" }),
                ElementFormatting::IdRule { sheet } => {
                    json!({ "kind": "id-rule", "sheet": sheet.as_str() })
                }
                ElementFormatting::ClassesOnly => json!({ "kind": "classes-only" }),
            };
            json!({
                "name": style.name.to_string(),
                "label": style.label.as_deref(),
                "classes": style.classes,
                "range": range(&style.range),
                "call": style.call,
                "formatting": formatting,
                "rules": style.rules.iter().map(rule_json).collect::<Vec<_>>(),
                "suggestions": style.suggestions.iter().map(rule_ref_json).collect::<Vec<_>>(),
            })
        }))
    }

    /// The change that formats the element [`Host::element_style`] answers
    /// for alone, as its file's mode says.
    #[allow(clippy::too_many_arguments)]
    pub fn format_element(
        &self,
        target: &str,
        variant: Option<&str>,
        path: &str,
        start: usize,
        end: Option<usize>,
        property: &str,
        value: Option<&str>,
    ) -> HostResult<Value> {
        let key = Host::build_key(variant, target, None)?;
        style_edit::format_element(
            self.world(),
            key.target,
            key.variant.as_ref(),
            path,
            span(start, end),
            property,
            value,
        )
        .map(|c| change_json(&c))
        .map_err(error)
    }

    /// The change that promotes the innermost local override around byte
    /// `byte` of a content file: to an id rule with `to` `{ kind: "id" }`,
    /// or to a class rule with `{ kind: "class", name, sheet }`. Checked
    /// first: refused where any PDF build's pages would change. The check
    /// makes the edits in the project and takes them back, so, like an
    /// edit, it releases the decks made before; a promotion refused before
    /// the check does not.
    pub fn promote(&mut self, path: &str, byte: usize, to: &Value) -> HostResult<Value> {
        let to = match str_field(to, "kind") {
            Some("id") => PromoteTo::Id,
            Some("class") => PromoteTo::Class {
                name: str_field(to, "name")
                    .ok_or_else(|| invalid("a class promotion names its class"))?
                    .into(),
                sheet: str_field(to, "sheet").map(Into::into),
            },
            _ => return Err(invalid("a promotion's `kind` is `id` or `class`")),
        };
        // What the promotion would be, refused without touching the
        // project; only its check makes the edits in the world and takes
        // them back, which releases open decks as any edit does.
        folio::promote::promote_at(self.world(), path, byte, &to)
            .map_err(|e| error(StyleEditError::Promote(e)))?;
        style_edit::promote(self.world_mut(), path, byte, &to)
            .map(|c| change_json(&c))
            .map_err(error)
    }

    /// The masters of the project's stylesheets: `{ pages: [{ master, rules,
    /// header, footer }], slides: [{ name, rules, placeholders }], layouts,
    /// pageProperties, slideProperties }`.
    pub fn masters(&self) -> Value {
        let masters = style_edit::masters(self.world());
        let rules = |list: &[SheetRule]| list.iter().map(rule_json).collect::<Vec<_>>();
        json!({
            "pages": masters.pages.iter().map(|p| json!({
                "master": master_name(&p.name),
                "rules": rules(&p.rules),
                "header": rules(&p.header),
                "footer": rules(&p.footer),
            })).collect::<Vec<_>>(),
            "slides": masters.slides.iter().map(|m| json!({
                "name": m.name.as_str(),
                "rules": rules(&m.rules),
                "placeholders": rules(&m.placeholders),
            })).collect::<Vec<_>>(),
            "layouts": rules(&masters.layouts),
            "pageProperties": masters.page_properties,
            "slideProperties": masters.slide_properties,
        })
    }

    /// The change that sets a property of a master (`master_target`), in
    /// `sheet` where it needs a new rule.
    pub fn set_master_property(
        &self,
        sheet: Option<&str>,
        target: &Value,
        property: &str,
        value: Option<&str>,
    ) -> HostResult<Value> {
        let target = master_target(target)?;
        style_edit::set_master_property(self.world(), sheet, &target, property, value)
            .map(|c| change_json(&c))
            .map_err(error)
    }
}
