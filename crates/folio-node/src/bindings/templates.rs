//! The binding of the project templates (`folio::templates`, #160):
//! `templates()`, from which a host such as Folio Studio starts a project,
//! with a package's templates beside them (#1562), and `templateFiles()`,
//! a template's files as a project in a given folder starts with, and
//! `components()`, the first-party components a new project can declare
//! beside its template's (D-1602-1).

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
    /// Its files, the manifest first. A package's template's manifest
    /// writes the package's directory as `{package}`, which
    /// `templateFiles()` fills in for the project's folder.
    pub files: Vec<JsTemplateFile>,
    /// The directory of the package that offers it, from API 0.2.44
    /// (#1562); none for the core's and the components' own.
    pub package: Option<String>,
    /// The components its manifest declares, first-party or not, from
    /// API 0.2.48 (D-1602-1).
    pub declares: Vec<String>,
}

/// A component a new project can declare (D-1602-1).
#[napi(object, js_name = "DeclarableComponent")]
pub(crate) struct JsDeclarable {
    /// Its name, as `[components]` declares it: `plot`.
    pub name: String,
    /// Its version.
    pub version: String,
    /// The names of its elements.
    pub elements: Vec<String>,
    /// The names of its stylesheet properties.
    pub properties: Vec<String>,
    /// How many named constants it adds.
    pub constants: u32,
}

fn js_template(t: &folio::templates::Template) -> JsTemplate {
    JsTemplate {
        name: t.name.to_string(),
        what: t.what.to_string(),
        component: t.component.as_ref().map(|c| c.to_string()),
        files: files(t.files()),
        package: t.package().map(|p| p.display().to_string()),
        declares: (folio::templates::declared(t).into_iter())
            .map(|c| c.to_string())
            .collect(),
    }
}

fn files(files: Vec<(impl std::fmt::Display, String)>) -> Vec<JsTemplateFile> {
    files
        .into_iter()
        .map(|(path, text)| JsTemplateFile {
            path: path.to_string(),
            text,
        })
        .collect()
}

/// Every template: the core's, the first-party components' and, given a
/// package's directory, the package's.
fn all(package: Option<&str>) -> napi::Result<Vec<folio::templates::Template>> {
    let registry = folio::WorldBuilder::first_party();
    let mut all = folio::templates::templates(&registry);
    if let Some(dir) = package {
        let found = folio::templates::package_templates(&registry, std::path::Path::new(dir))
            .map_err(|errors| {
                let messages: Vec<String> = errors.iter().map(|e| e.to_string()).collect();
                napi::Error::from_reason(messages.join("\n"))
            })?;
        all.extend(found);
    }
    Ok(all)
}

/// The project templates, in the order a list shows them: the core's, then
/// those of the first-party components, which this addon hosts, then,
/// given a package's directory (from API 0.2.44, #1562), the package's.
/// Throws where the package or one of its templates cannot be read.
#[napi(js_name = "templates")]
pub(crate) fn js_templates(package: Option<String>) -> napi::Result<Vec<JsTemplate>> {
    Ok(all(package.as_deref())?.iter().map(js_template).collect())
}

/// The first-party components a new project can declare beside those its
/// template declares, from API 0.2.48 (D-1602-1), in the order the addon
/// registers them.
#[napi(js_name = "components")]
pub(crate) fn js_components() -> Vec<JsDeclarable> {
    let registry = folio::WorldBuilder::first_party();
    folio::templates::declarable(&registry)
        .into_iter()
        .map(|c| JsDeclarable {
            name: c.name.to_string(),
            version: c.version.to_string(),
            elements: c.elements.iter().map(|e| e.to_string()).collect(),
            properties: c.properties.iter().map(|p| p.to_string()).collect(),
            constants: u32::try_from(c.constants).unwrap_or(u32::MAX),
        })
        .collect()
}

/// The files of the template `name` for a project made in the folder
/// `project`, a package's template's manifest naming the package by its
/// path from there (from API 0.2.44, #1562), and declaring the first-party
/// components `components` too, each as `name = {}` under `[components]`
/// (from API 0.2.48, D-1602-1). Throws where there is no such template,
/// the project would be inside the package or have no path to it, or a
/// name is not a first-party component's.
#[napi(js_name = "templateFiles")]
pub(crate) fn js_template_files(
    name: String,
    project: String,
    package: Option<String>,
    components: Option<Vec<String>>,
) -> napi::Result<Vec<JsTemplateFile>> {
    let all = all(package.as_deref())?;
    let template = all
        .iter()
        .find(|t| t.name == name)
        .ok_or_else(|| napi::Error::from_reason(format!("there is no template `{name}`")))?;
    let components = components.unwrap_or_default();
    let names: Vec<&str> = components.iter().map(String::as_str).collect();
    let made = template
        .files_declaring(
            &folio::WorldBuilder::first_party(),
            std::path::Path::new(&project),
            &names,
        )
        .map_err(|e| napi::Error::from_reason(e.to_string()))?;
    Ok(files(made))
}
