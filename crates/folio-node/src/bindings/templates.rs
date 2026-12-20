//! The binding of the project templates (`folio::templates`, #160):
//! `templates()`, from which a host such as Folio Studio starts a project.

// napi-rs registers the functions with Node only outside unit tests, so
// that there they are never called.
#![cfg_attr(test, allow(dead_code))]

use napi_derive::napi;

/// A file of a template: its path in the project, `/` between parts, and
/// its text.
#[napi(object, js_name = "TemplateFile")]
pub(crate) struct JsTemplateFile {
    /// The path in the project.
    pub path: String,
    /// The text, the manifest pinned to this addon's compiler.
    pub text: String,
}

/// A project template, as `folio new` writes it.
#[napi(object, js_name = "Template")]
pub(crate) struct JsTemplate {
    /// Its name: `notes`, `slides`, or one a component offers, such as
    /// `exam`.
    pub name: String,
    /// What it makes, in a few words.
    pub what: String,
    /// The component that offers it, from API 0.2.42 (D-1564-1); none for
    /// the core's own.
    pub component: Option<String>,
    /// Its files, the manifest first.
    pub files: Vec<JsTemplateFile>,
}

/// The project templates, in the order a list shows them: the core's, then
/// those of the first-party components, which this addon hosts.
#[napi(js_name = "templates")]
pub(crate) fn js_templates() -> Vec<JsTemplate> {
    folio::templates::templates(&folio::WorldBuilder::first_party())
        .iter()
        .map(|t| JsTemplate {
            name: t.name.to_string(),
            what: t.what.to_string(),
            component: t.component.as_ref().map(|c| c.to_string()),
            files: t
                .files()
                .into_iter()
                .map(|(path, text)| JsTemplateFile {
                    path: path.to_string(),
                    text,
                })
                .collect(),
        })
        .collect()
}
