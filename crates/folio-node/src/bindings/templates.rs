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
    /// Its name: `exam`, `notes` or `slides`.
    pub name: String,
    /// What it makes, in a few words.
    pub what: String,
    /// Its files, the manifest first.
    pub files: Vec<JsTemplateFile>,
}

/// The project templates, in the order a list shows them.
#[napi(js_name = "templates")]
pub(crate) fn js_templates() -> Vec<JsTemplate> {
    folio::templates::TEMPLATES
        .iter()
        .map(|t| JsTemplate {
            name: t.name.to_owned(),
            what: t.what.to_owned(),
            files: t
                .files()
                .into_iter()
                .map(|(path, text)| JsTemplateFile {
                    path: path.to_owned(),
                    text,
                })
                .collect(),
        })
        .collect()
}
