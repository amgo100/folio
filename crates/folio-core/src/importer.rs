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
use crate::eval::MAX_NESTING;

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
    Some(checked(component.import(format.as_str(), bytes)?))
}

/// An importer's result, unless it nests more deeply than the language
/// allows ([`MAX_NESTING`]) or a dictionary in it holds a key twice: then
/// an error, the value taken apart without recursion, so that no walk of
/// a deep value runs out of stack, here or in what keeps it.
fn checked(result: Result<Value, ImportError>) -> Result<Value, ImportError> {
    let value = result?;
    // Each value with its depth, from the root at 1.
    let mut stack: Vec<(&Value, u32)> = vec![(&value, 1)];
    let mut problem = None;
    while let Some((v, depth)) = stack.pop() {
        if depth > MAX_NESTING {
            problem = Some(eco_format!(
                "the data is nested more than {MAX_NESTING} deep"
            ));
            break;
        }
        match v {
            Value::Array(items) | Value::Call(_, items) => {
                stack.extend(items.iter().map(|i| (i, depth + 1)));
            }
            Value::Dict(entries) => {
                for (i, (key, item)) in entries.iter().enumerate() {
                    if entries[..i].iter().any(|(k, _)| k == key) {
                        problem = Some(eco_format!("a dictionary holds the key `{key}` twice"));
                        break;
                    }
                    stack.push((item, depth + 1));
                }
                if problem.is_some() {
                    break;
                }
            }
            _ => {}
        }
    }
    match problem {
        None => Ok(value),
        Some(message) => {
            dismantle(value);
            Err(ImportError::new(message))
        }
    }
}

/// Drops a value without recursion, however deeply it nests.
fn dismantle(value: Value) {
    let mut stack = vec![value];
    while let Some(v) = stack.pop() {
        match v {
            Value::Array(items) | Value::Call(_, items) => stack.extend(items),
            Value::Dict(entries) => stack.extend(entries.into_iter().map(|(_, v)| v)),
            _ => {}
        }
    }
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
) -> Result<(&'a Registered, Name), (EcoString, EcoString)> {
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
    let other = || {
        EcoString::from(
            "`read(path)` gives a file's text; `json`, `toml`, `csv` and `yaml` read those formats",
        )
    };
    match (matches.len(), asked) {
        (1, _) => Ok(matches.into_iter().next().expect("one match")),
        (0, Asked::Name(text)) => Err((
            eco_format!("no component in use reads the format `{text}`; {}", known()),
            other(),
        )),
        (0, Asked::Extension(ext)) => Err((
            eco_format!(
                "no component in use reads files ending in `.{ext}`; {}",
                known()
            ),
            other(),
        )),
        (_, _) => {
            let names: Vec<String> = matches
                .iter()
                .map(|(c, n)| format!("`{}.{n}`", c.manifest.namespace()))
                .collect();
            Err((
                eco_format!("several importers read this format: {}", names.join(", ")),
                EcoString::from("name one with `format:`, qualified by its component's namespace"),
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
        None => component.import(format.as_str(), bytes).map(checked),
    }
}

/// How many values `value` holds, itself included, and the bytes of its
/// strings: what a script's value made from it costs. Walked without
/// recursion; the value is within the nesting limit ([`checked`]).
pub(crate) fn measure(value: &Value) -> (u64, u64) {
    let mut count = 0u64;
    let mut bytes = 0u64;
    let mut stack = vec![value];
    while let Some(v) = stack.pop() {
        count = count.saturating_add(1);
        match v {
            Value::Array(items) | Value::Call(_, items) => stack.extend(items),
            Value::Dict(entries) => {
                for (key, item) in entries {
                    count = count.saturating_add(1);
                    bytes = bytes.saturating_add(key.as_str().len() as u64);
                    stack.push(item);
                }
            }
            Value::Str(text) => bytes = bytes.saturating_add(text.len() as u64),
            Value::Keyword(word) => bytes = bytes.saturating_add(word.as_str().len() as u64),
            _ => {}
        }
    }
    (count, bytes)
}

/// The first value in `value` of a kind a script does not take from an
/// importer, described for an error (a value of type `length`); `None`
/// where it holds numbers, strings, booleans, `none`, keywords, arrays and
/// dictionaries alone. Walked without recursion.
pub(crate) fn unsupported(value: &Value) -> Option<EcoString> {
    let mut stack = vec![value];
    while let Some(v) = stack.pop() {
        match v {
            Value::Array(items) => stack.extend(items),
            Value::Dict(entries) => stack.extend(entries.iter().map(|(_, v)| v)),
            Value::None | Value::Bool(_) | Value::Int(_) | Value::Number(_) | Value::Str(_) => {}
            Value::Keyword(_) => {}
            other => return Some(eco_format!("a value of type `{}`", other.type_name())),
        }
    }
    None
}
