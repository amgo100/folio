//! A package's output files (SPEC §3.4, D-1645-1): each a function of the
//! package's entry file that a build's PDF and where the elements it names
//! stand on its pages are handed to, and whose value is the file written
//! beside the PDF.

use ecow::{EcoString, eco_format};
use folio_component::Name;

use super::{packages, prefixed};
use crate::db::{Bytes, Db, Project};
use crate::diag::{self, Diagnostic};
use crate::eval::Value;
use crate::project::OutputFormat;

/// The file an output of a package gives for a build.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PackageOutputFile {
    /// What the file's name ends in after the stem of the build's PDF,
    /// without a leading dot.
    pub extension: EcoString,
    /// The file.
    pub bytes: Bytes,
}

/// The file the output `name` of the package with namespace `namespace`
/// gives for `input`, the build as plain data: the function it names, of
/// the package's entry file, is called with it in the evaluator's
/// sandbox, and its value written as the output's format says. `None`,
/// with an error in the package, when it cannot be evaluated or gives a
/// value its format cannot write; `None` too when no package declares
/// the output, which the caller reports where the variant names it.
#[salsa::tracked(returns(ref))]
pub fn package_output(
    db: &dyn Db,
    project: Project,
    namespace: Name,
    name: Name,
    input: Value,
) -> Option<PackageOutputFile> {
    let packages = packages(db, project);
    let package = packages.iter().find(|p| p.namespace() == namespace)?;
    let decl = package.manifest.outputs.iter().find(|o| o.name.v == name)?;
    let package_name = &package.manifest.name.v;
    let what = eco_format!("output `{namespace}.{name}`");
    let fail = |message: EcoString, hint: &str| {
        diag::report(
            db,
            prefixed(
                package_name,
                Diagnostic::error(decl.function.span, eco_format!("{what}: {message}"))
                    .with_hint(hint),
            ),
        );
    };
    let value = match crate::eval::call_package_function(
        db,
        project,
        &package.entry,
        decl.function.v.as_str(),
        input,
    ) {
        Ok(value) => value,
        Err(mut error) => {
            error.message = eco_format!("{what}: {}", error.message);
            if error.span.is_detached() {
                error.span = decl.function.span;
            }
            diag::report(db, prefixed(package_name, error));
            return None;
        }
    };
    let text = match decl.format {
        OutputFormat::Text => match value {
            Value::Str(text) => text,
            other => {
                fail(
                    eco_format!("a {} is not text", other.type_name()),
                    "an output of format `text` returns a string, which is written as it is",
                );
                return None;
            }
        },
        OutputFormat::Json => match json(&value) {
            Ok(json) => {
                let mut text = serde_json::to_string_pretty(&json)
                    .expect("a JSON value without maps keyed by other than strings is written");
                text.push('\n');
                text.into()
            }
            Err(kind) => {
                fail(
                    eco_format!("a {kind} cannot be written as JSON"),
                    "an output of format `json` returns plain data: `none`, booleans, \
                     integers, floats, strings, arrays and dictionaries",
                );
                return None;
            }
        },
    };
    Some(PackageOutputFile {
        extension: decl.extension.v.clone(),
        bytes: text.as_bytes().into(),
    })
}

/// A value as JSON, or the type of the first part of it that JSON has no
/// form for. A dictionary keeps its order.
fn json(value: &Value) -> Result<serde_json::Value, &'static str> {
    Ok(match value {
        Value::None => serde_json::Value::Null,
        Value::Bool(b) => serde_json::Value::Bool(*b),
        Value::Int(i) => serde_json::Value::from(*i),
        Value::Float(f) => serde_json::Number::from_f64(f.get())
            .map(serde_json::Value::Number)
            .ok_or("float that is not finite")?,
        Value::Str(s) => serde_json::Value::String(s.to_string()),
        Value::Array(items) => {
            serde_json::Value::Array(items.iter().map(json).collect::<Result<Vec<_>, _>>()?)
        }
        Value::Dict(dict) => serde_json::Value::Object(
            dict.iter()
                .map(|(k, v)| Ok::<_, &'static str>((k.to_string(), json(v)?)))
                .collect::<Result<serde_json::Map<_, _>, _>>()?,
        ),
        other => return Err(other.type_name()),
    })
}
