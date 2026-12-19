//! Style editing (`crate::style_edit`) as `Project.stylesheets`,
//! `Project.styleRules`, `Project.setDeclaration`, `Project.elementStyle`,
//! `Project.formatElement`, `Project.promote`, `Project.masters` and
//! `Project.setMasterProperty`. Each edit answers with the change to make,
//! which the call does not make.

use napi::bindgen_prelude::Result;
use napi_derive::napi;

use super::{JsProject, index, js};

#[napi]
impl JsProject {
    /// The project's stylesheets, as project paths: `project.styles`, the
    /// variants' overlays and the overrides sheet.
    #[napi]
    pub fn stylesheets(&self) -> Vec<String> {
        self.host.stylesheets()
    }

    /// The rules of one of the project's stylesheets, in source order, with
    /// their declarations (`host::Host::style_rules`).
    #[napi]
    pub fn style_rules(&self, path: String) -> Result<serde_json::Value> {
        self.host.style_rules(&path).map_err(js)
    }

    /// The change that sets a property in a rule (`{ path, start }`, or `{
    /// path, selector, scopes }` for the last rule of that selector or a
    /// new one) to a value written as a stylesheet writes it, or takes its
    /// declaration away with `null`: `{ files: [{ path, range, text }],
    /// label }`, to make as `editSource` operations.
    #[napi]
    pub fn set_declaration(
        &self,
        rule: serde_json::Value,
        property: String,
        value: Option<String>,
    ) -> Result<serde_json::Value> {
        self.host
            .set_declaration(&rule, &property, value.as_deref())
            .map_err(js)
    }

    /// The styles an editor can change of the element `inspect` answers
    /// for: its rules in the project's stylesheets, new rules to offer, and
    /// how the project's mode lets it be formatted alone, or `null`.
    #[napi]
    pub fn element_style(
        &self,
        target: String,
        variant: Option<String>,
        path: String,
        byte: u32,
        end: Option<u32>,
    ) -> Result<Option<serde_json::Value>> {
        self.host
            .element_style(
                &target,
                variant.as_deref(),
                &path,
                index(byte),
                end.map(index),
            )
            .map_err(js)
    }

    /// The change that formats that element alone as the mode says: a
    /// tracked override in local mode, an id rule in the overrides sheet in
    /// strict mode; refused in strict mode without one.
    #[napi]
    #[allow(clippy::too_many_arguments)]
    pub fn format_element(
        &self,
        target: String,
        variant: Option<String>,
        path: String,
        byte: u32,
        end: Option<u32>,
        property: String,
        value: Option<String>,
    ) -> Result<serde_json::Value> {
        self.host
            .format_element(
                &target,
                variant.as_deref(),
                &path,
                index(byte),
                end.map(index),
                &property,
                value.as_deref(),
            )
            .map_err(js)
    }

    /// The change that promotes the local override around byte `byte` of a
    /// content file to an id rule (`{ kind: "id" }`) or a class rule (`{
    /// kind: "class", name, sheet }`), checked to change no PDF build's
    /// pages.
    #[napi]
    pub fn promote(
        &mut self,
        path: String,
        byte: u32,
        to: serde_json::Value,
    ) -> Result<serde_json::Value> {
        self.host.promote(&path, index(byte), &to).map_err(js)
    }

    /// The page masters, slide masters and slide layouts of the project's
    /// stylesheets, with their rules, for a master editor.
    #[napi]
    pub fn masters(&self) -> serde_json::Value {
        self.host.masters()
    }

    /// The change that sets a property of a master (`{ kind: "page",
    /// master: "page.landscape", part: "footer" }`, `{ kind: "slide", name,
    /// placeholder }` or `{ kind: "layout", name }`), in `sheet` where it
    /// needs a new rule.
    #[napi]
    pub fn set_master_property(
        &self,
        sheet: Option<String>,
        target: serde_json::Value,
        property: String,
        value: Option<String>,
    ) -> Result<serde_json::Value> {
        self.host
            .set_master_property(sheet.as_deref(), &target, &property, value.as_deref())
            .map_err(js)
    }
}
