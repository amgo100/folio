//! Asset importers (SPEC §3.2): the data formats components read, which a
//! script names in `read(path, format: ..)`.
//!
//! A format is found by its name, unqualified where one component in use
//! declares it and qualified by the component's namespace otherwise
//! (`logger.dlog`), or with `format: auto` by the file's extension. The
//! component's importer is pure (SPEC §3.5): it is called with the file's
//! bytes alone, and [`imported`] keeps its result for a data file of the
//! project while the file is unchanged, so an edit elsewhere never reads
//! the file again, and an edit of the file evaluates again only what read
//! it.

use ecow::{EcoString, eco_format};
use folio_component::{ImportError, Name, Registered, Value};

use crate::db::{DataFile, Db, Project, component_host};

/// The data component `namespace`'s importer of format `format` reads in
/// a data file of the project: a query of its own, keyed by the file, so
/// the importer runs once per version of the file. `None` where the
/// component or its importer is unknown, or it reads nothing.
#[salsa::tracked(returns(ref))]
pub fn imported(
    db: &dyn Db,
    project: Project,
    file: DataFile,
    namespace: Name,
    format: Name,
) -> Option<Result<Value, ImportError>> {
    let host = component_host(db, project).as_ref()?;
    let component = host
        .components()
        .find(|c| c.manifest.namespace() == namespace)?;
    let bytes = file.bytes(db);
    let bytes = bytes.strip_prefix(BOM).unwrap_or(bytes);
    component.import(format.as_str(), bytes)
}

/// The UTF-8 byte order mark, which an importer is given the bytes after,
/// as the core's own readers read the text after it.
pub(crate) const BOM: &[u8] = b"\xEF\xBB\xBF";

/// What a script asks to read a file as: a format's name, or the format the
/// file's extension gives.
pub(crate) enum Asked<'a> {
    /// `format: "name"`, or `"namespace.name"`.
    Name(&'a str),
    /// `format: auto`, with the file's extension.
    Extension(&'a str),
}

/// The component and format that read a file asked for as `asked`, or why
/// none does: no component in use declares it, or several do and the
/// script must say which.
pub(crate) fn find<'a>(
    components: &[&'a Registered],
    asked: Asked<'_>,
) -> Result<(&'a Registered, Name), EcoString> {
    let components = components.iter().copied();
    let matches: Vec<(&Registered, Name)> = match asked {
        Asked::Name(text) => match text.split_once('.') {
            Some((namespace, name)) => components
                .clone()
                .filter(|c| c.manifest.namespace().as_str() == namespace)
                .filter_map(|c| c.importer_decl(name).map(|d| (c, d.name.clone())))
                .collect(),
            None => components
                .clone()
                .filter_map(|c| c.importer_decl(text).map(|d| (c, d.name.clone())))
                .collect(),
        },
        Asked::Extension(ext) => components
            .clone()
            .flat_map(|c| {
                c.declarations
                    .importers
                    .iter()
                    .filter(|d| d.extensions.iter().any(|e| e.as_str() == ext))
                    .map(move |d| (c, d.name.clone()))
            })
            .collect(),
    };
    let known = || {
        let names: Vec<String> = components
            .clone()
            .flat_map(|c| {
                let ns = c.manifest.namespace();
                c.declarations
                    .importers
                    .iter()
                    .map(move |d| format!("`{ns}.{}`", d.name))
            })
            .collect();
        match names.is_empty() {
            true => "no component in use reads any".to_owned(),
            false => format!("the components in use read {}", names.join(", ")),
        }
    };
    match (matches.len(), asked) {
        (1, _) => Ok(matches.into_iter().next().expect("one match")),
        (0, Asked::Name(text)) => Err(eco_format!(
            "no component in use reads the format `{text}`; {}",
            known()
        )),
        (0, Asked::Extension(ext)) => Err(eco_format!(
            "no component in use reads files ending in `.{ext}`; {}",
            known()
        )),
        (_, _) => {
            let names: Vec<String> = matches
                .iter()
                .map(|(c, n)| format!("`{}.{n}`", c.manifest.namespace()))
                .collect();
            Err(eco_format!(
                "several components read this format: name one of {}",
                names.join(", ")
            ))
        }
    }
}

/// The importer of component `namespace` and format `format` for a data
/// file of the project, or for bytes the project holds otherwise (a
/// source read as data), which are read each time.
pub(crate) fn import(
    db: &dyn Db,
    project: Project,
    file: Option<DataFile>,
    component: &Registered,
    format: &Name,
    bytes: &[u8],
) -> Option<Result<Value, ImportError>> {
    match file {
        Some(file) => imported(
            db,
            project,
            file,
            component.manifest.namespace(),
            format.clone(),
        )
        .clone(),
        None => component.import(format.as_str(), bytes),
    }
}

/// How many values `value` holds, itself included, and how deeply it
/// nests: what a script's value made from it costs and whether it is
/// within the language's limit (`MAX_NESTING`).
pub(crate) fn measure(value: &Value) -> (u64, u32) {
    match value {
        Value::Array(items) | Value::Call(_, items) => {
            let mut count = 1u64;
            let mut depth = 0u32;
            for item in items {
                let (c, d) = measure(item);
                count = count.saturating_add(c);
                depth = depth.max(d);
            }
            (count, depth.saturating_add(1))
        }
        Value::Dict(entries) => {
            let mut count = 1u64;
            let mut depth = 0u32;
            for (_, item) in entries {
                let (c, d) = measure(item);
                count = count.saturating_add(c.saturating_add(1));
                depth = depth.max(d);
            }
            (count, depth.saturating_add(1))
        }
        _ => (1, 0),
    }
}

/// The kinds of plain value a script takes from an importer, by name, for
/// the error that names one it does not.
pub(crate) fn unsupported(value: &Value) -> Option<&'static str> {
    match value {
        Value::Array(items) => items.iter().find_map(unsupported),
        Value::Dict(entries) => entries.iter().find_map(|(_, v)| unsupported(v)),
        Value::None | Value::Bool(_) | Value::Int(_) | Value::Number(_) | Value::Str(_) => None,
        Value::Keyword(_) => None,
        other => Some(other.type_name()),
    }
}
