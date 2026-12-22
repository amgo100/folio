//! A package's Office mappings (SPEC §3.2, §3.4, §3.5, #1562): the
//! [`MappingDecl`]s its manifest declares, and the output a function of its
//! entry file gives for an instance on a target it maps the element to.

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{ExportBlock, ExportInline, Instance, MappingDecl, Name, Target};

use super::{Package, instance_value, packages, prefixed};
use crate::db::{Db, Project};
use crate::diag::{self, Diagnostic};
use crate::eval::Value;
use crate::project::{ComponentName, PackageManifest};

/// The deepest a function's output may nest lists and tables.
const MAX_DEPTH: usize = 16;

/// The package's mappings, each of one of its elements or aggregates;
/// `None` after reporting one that names neither.
pub(super) fn declarations(
    db: &dyn Db,
    name: &ComponentName,
    manifest: &PackageManifest,
    elements: &[Name],
) -> Option<EcoVec<MappingDecl>> {
    let mut ok = true;
    let mut out = EcoVec::new();
    for mapping in &manifest.mappings {
        let element = &mapping.element.v;
        let known =
            elements.contains(element) || manifest.aggregates.iter().any(|a| &a.name.v == element);
        if !known {
            diag::report(
                db,
                prefixed(
                    name,
                    Diagnostic::error(
                        mapping.element.span,
                        eco_format!(
                            "mapping of `{element}`, which is no element or aggregate of the \
                             package"
                        ),
                    ),
                ),
            );
            ok = false;
            continue;
        }
        out.push(
            MappingDecl::new(element.clone(), mapping.targets.iter().map(|t| t.v))
                .with_fallback(mapping.fallback.v),
        );
    }
    ok.then_some(out)
}

/// The output of an instance of `element`, of the package with namespace
/// `namespace`, on `target`, which the package maps the element to (SPEC
/// §3.4, #1562): the function its mapping names, of the package's entry
/// file, is called with the instance as a dictionary of its fields and
/// whether each part is empty,
/// and the target's name, and returns blocks, or `none` to be written as
/// its generic mapping would be. `None` where the mapping names no
/// function or it gives none; what it cannot evaluate, or a value that is
/// not blocks, is an error in the package.
pub fn export(
    db: &dyn Db,
    project: Project,
    namespace: &Name,
    element: &str,
    target: Target,
    instance: &Instance,
) -> Option<EcoVec<ExportBlock>> {
    let packages = packages(db, project);
    let package: &Package = packages.iter().find(|p| &p.namespace() == namespace)?;
    let mapping = package
        .manifest
        .mappings
        .iter()
        .find(|m| m.element.v.as_str() == element)?;
    let function = mapping.function.as_ref()?;
    if !mapping.targets.iter().any(|t| t.v == target) {
        return None;
    }
    let package_name = &package.manifest.name.v;
    let what = eco_format!("the {} mapping of `{namespace}.{element}`", target.as_str());
    let value = match crate::eval::call_package_function_with(
        db,
        project,
        &package.entry,
        function.v.as_str(),
        EcoVec::from([
            instance_value(instance, namespace),
            Value::Str(target.as_str().into()),
        ]),
    ) {
        Ok(value) => value,
        Err(mut error) => {
            error.message = eco_format!("{what}: {}", error.message);
            if error.span.is_detached() {
                error.span = function.span;
            }
            diag::report(db, prefixed(package_name, error));
            return None;
        }
    };
    if let Value::None = value {
        return None;
    }
    match blocks(&value, instance, 0) {
        Ok(blocks) => Some(blocks),
        Err(why) => {
            diag::report(
                db,
                prefixed(
                    package_name,
                    Diagnostic::error(function.span, eco_format!("{what}: {why}")).with_hint(
                        "a mapping's function returns an array of blocks: a string is a \
                         paragraph, and a dictionary is a `paragraph` of runs, a `list` of \
                         items (with `numbered`), a `table` of rows (with `header-rows`) or a \
                         `part` of the instance by name; a run is a string, `strong` or `emph`",
                    ),
                ),
            );
            None
        }
    }
}

/// Blocks: an array of blocks, or one block.
fn blocks(
    value: &Value,
    instance: &Instance,
    depth: usize,
) -> Result<EcoVec<ExportBlock>, EcoString> {
    if depth > MAX_DEPTH {
        return Err("its blocks nest too deeply".into());
    }
    match value {
        Value::Array(items) => items
            .as_slice()
            .iter()
            .map(|v| block(v, instance, depth))
            .collect(),
        other => Ok(EcoVec::from([block(other, instance, depth)?])),
    }
}

/// One block.
fn block(value: &Value, instance: &Instance, depth: usize) -> Result<ExportBlock, EcoString> {
    match value {
        Value::Str(_) => Ok(ExportBlock::Paragraph(inlines(value, depth)?)),
        Value::Dict(dict) => {
            let keys: Vec<&str> = dict.iter().map(|(k, _)| k.as_str()).collect();
            let only = |allowed: &[&str]| -> Result<(), EcoString> {
                match keys.iter().find(|k| !allowed.contains(k)) {
                    Some(k) => Err(eco_format!("a block has no key `{k}`")),
                    None => Ok(()),
                }
            };
            if let Some(runs) = dict.get("paragraph") {
                only(&["paragraph"])?;
                Ok(ExportBlock::Paragraph(inlines(runs, depth + 1)?))
            } else if let Some(part) = dict.get("part") {
                only(&["part"])?;
                let Value::Str(part) = part else {
                    return Err("a `part` is named by a string".into());
                };
                // A part the element does not have would leave nothing in
                // the file, without a word.
                let Some(name) = Name::new(part.as_str())
                    .filter(|name| instance.parts.iter().any(|p| &p.name == name))
                else {
                    let parts: Vec<String> = instance
                        .parts
                        .iter()
                        .map(|p| format!("`{}`", p.name))
                        .collect();
                    return Err(if parts.is_empty() {
                        eco_format!("`{part}` is no part of the element, which has none")
                    } else {
                        eco_format!(
                            "`{part}` is no part of the element, whose parts are {}",
                            parts.join(", ")
                        )
                    });
                };
                Ok(ExportBlock::Part(name))
            } else if let Some(items) = dict.get("list") {
                only(&["list", "numbered"])?;
                let numbered = match dict.get("numbered") {
                    None => false,
                    Some(Value::Bool(b)) => *b,
                    Some(other) => {
                        return Err(eco_format!(
                            "`numbered` is a bool, not a {}",
                            other.type_name()
                        ));
                    }
                };
                let Value::Array(items) = items else {
                    return Err("a `list` is an array of items".into());
                };
                let items = items
                    .as_slice()
                    .iter()
                    .map(|item| blocks(item, instance, depth + 1))
                    .collect::<Result<_, _>>()?;
                Ok(ExportBlock::List { numbered, items })
            } else if let Some(rows) = dict.get("table") {
                only(&["table", "header-rows"])?;
                let header_rows = match dict.get("header-rows") {
                    None => 0,
                    Some(Value::Int(n)) => usize::try_from(*n)
                        .map_err(|_| EcoString::from("`header-rows` is a count of rows"))?,
                    Some(_) => return Err("`header-rows` is a count of rows".into()),
                };
                let Value::Array(rows) = rows else {
                    return Err("a `table` is an array of rows".into());
                };
                let rows = rows
                    .as_slice()
                    .iter()
                    .map(|row| match row {
                        Value::Array(cells) => cells
                            .as_slice()
                            .iter()
                            .map(|cell| blocks(cell, instance, depth + 1))
                            .collect::<Result<EcoVec<_>, _>>(),
                        _ => Err(EcoString::from("a table's row is an array of cells")),
                    })
                    .collect::<Result<_, _>>()?;
                Ok(ExportBlock::Table { header_rows, rows })
            } else {
                Err("a block is a `paragraph`, a `list`, a `table` or a `part`".into())
            }
        }
        other => Err(eco_format!("a {} is not a block", other.type_name())),
    }
}

/// The runs of a paragraph: a string, a run, or an array of them. A line
/// break in a string breaks the line.
fn inlines(value: &Value, depth: usize) -> Result<EcoVec<ExportInline>, EcoString> {
    if depth > MAX_DEPTH {
        return Err("its runs nest too deeply".into());
    }
    let mut out = EcoVec::new();
    match value {
        Value::Str(text) => {
            for (i, line) in text.split('\n').enumerate() {
                if i > 0 {
                    out.push(ExportInline::LineBreak);
                }
                if !line.is_empty() {
                    out.push(ExportInline::text(line));
                }
            }
        }
        Value::Array(items) => {
            for item in items.as_slice() {
                out.extend(inlines(item, depth + 1)?);
            }
        }
        Value::Dict(dict) if dict.len() == 1 => {
            if let Some(runs) = dict.get("strong") {
                out.push(ExportInline::Strong(inlines(runs, depth + 1)?));
            } else if let Some(runs) = dict.get("emph") {
                out.push(ExportInline::Emph(inlines(runs, depth + 1)?));
            } else {
                return Err("a run is a string, `strong` or `emph`".into());
            }
        }
        other => return Err(eco_format!("a {} is not a run", other.type_name())),
    }
    Ok(out)
}
