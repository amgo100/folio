//! Packages' output files (SPEC §3.4, §11.1, D-1645-1): files written
//! beside a build's PDF, which a package computes from where the elements
//! it names stand on the build's pages, such as the marking file that a
//! school's scanning system reads. Folio writes no such format itself: a
//! package declares the output in `[outputs.<name>]` and a variant asks
//! for it with `outputs = ["<namespace>.<name>"]`.
//!
//! The package's function is given the build as plain data: its variant,
//! version and target, the PDF's path, and its pages, each with its size
//! and the instances of the elements the output names on it. An instance
//! is its element (qualified), its label, number, plain text and fields,
//! as `folio query` gives them, and its region on the page
//! ([`crate::regions`]): its box from the page's top-left corner in
//! points, which slice of it the page holds and the instance around it.
//! Its value is the file, written as JSON or as text, and searched by the
//! leak check for text the variant does not show.

use std::collections::{HashMap, HashSet};

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{Location, Name, Scalar, Target};
use folio_core::db::Bytes;
use folio_core::db::Read;
use folio_core::diag::Reported;
use folio_core::eval::{Array, Dict, Value, from_json};
use folio_core::package::package_output;

use crate::query::{Match, Query};
use crate::regions::element_regions;
use crate::{BuildKey, Diagnostic, World};

/// A file a package writes beside a build's PDF (D-1645-1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PackageFile {
    /// The output, as the variant names it: `scan.marking`.
    pub name: EcoString,
    /// What the file's name ends in after the stem of the build's PDF,
    /// without a leading dot: `marking.json`, so that `out/paper.pdf` has
    /// `out/paper.marking.json` beside it.
    pub extension: EcoString,
    /// The file.
    pub bytes: Bytes,
}

impl PackageFile {
    /// The path of the file beside the build's PDF at `pdf`: the PDF's
    /// path with its extension replaced by the output's.
    pub fn path_beside(&self, pdf: &str) -> EcoString {
        let stem = pdf.strip_suffix(".pdf").unwrap_or(pdf);
        eco_format!("{stem}.{}", self.extension)
    }
}

/// What the package files of a build come to.
#[derive(Default)]
pub(crate) struct Found<'w> {
    /// The files, in the order the variant names them.
    pub files: EcoVec<PackageFile>,
    /// The problems found that the build has not reported already.
    pub diagnostics: EcoVec<Diagnostic>,
    /// The files the packages' functions read.
    pub reads: Vec<&'w Read>,
}

/// The extensions an output may not take: those of the files a build
/// writes itself, which it would replace.
const TARGET_EXTENSIONS: &[&str] = &["pdf", "docx", "pptx"];

/// The package files a PDF build writes, with the problems found: none
/// for another target, or when its PDF is not written (`written`).
/// `known` holds the build's own diagnostics, which are not repeated;
/// `leaks` says whether the leak check searches the files.
pub(crate) fn package_files<'w>(
    world: &'w World,
    build: folio_core::db::Build<'w>,
    key: &BuildKey,
    written: bool,
    known: &[Diagnostic],
    leaks: bool,
) -> Found<'w> {
    let mut found = Found::default();
    if key.target != Target::Pdf || !written {
        return found;
    }
    let Found {
        files,
        diagnostics,
        reads,
    } = &mut found;
    let manifest = world.manifest();
    let Some(variant) = key
        .variant
        .as_ref()
        .and_then(|name| manifest.variants.iter().find(|v| &v.name.v == name))
    else {
        return found;
    };
    if variant.outputs.is_empty() {
        return found;
    }
    let mut extensions: Vec<&EcoString> = Vec::new();
    let db = world.db();
    let project = world.project();
    let packages = folio_core::package::packages(db, project);
    for wanted in &variant.outputs {
        let declared = wanted.v.namespace.as_ref().and_then(|namespace| {
            let package = packages.iter().find(|p| &p.namespace() == namespace)?;
            let decl = package
                .manifest
                .outputs
                .iter()
                .find(|o| o.name.v == wanted.v.name)?;
            Some((namespace, decl))
        });
        let Some((namespace, decl)) = declared else {
            let known: Vec<String> = packages
                .iter()
                .flat_map(|p| {
                    let namespace = p.namespace();
                    p.manifest
                        .outputs
                        .iter()
                        .map(move |o| format!("`{namespace}.{}`", o.name.v))
                })
                .collect();
            let hint = if known.is_empty() {
                "no package the project declares has outputs: a package declares one in \
                 `[outputs.<name>]` of its manifest"
                    .to_owned()
            } else {
                format!("the packages' outputs are {}", known.join(", "))
            };
            diagnostics.push(
                Diagnostic::error(
                    wanted.span,
                    eco_format!("no package declares the output `{}`", wanted.v),
                )
                .with_hint(hint),
            );
            continue;
        };
        if TARGET_EXTENSIONS.contains(&decl.extension.v.as_str()) {
            diagnostics.push(
                Diagnostic::error(
                    decl.extension.span,
                    eco_format!(
                        "output `{}` would replace the build's own `.{}` file",
                        wanted.v,
                        decl.extension.v
                    ),
                )
                .with_hint("give the output an extension of its own, such as `marking.json`"),
            );
            continue;
        }
        if extensions.contains(&&decl.extension.v) {
            diagnostics.push(
                Diagnostic::error(
                    wanted.span,
                    eco_format!(
                        "output `{}` would be written to the same file as another output the \
                         variant lists, which ends in `.{}`",
                        wanted.v,
                        decl.extension.v
                    ),
                )
                .with_hint("list only one of them, or give one another extension"),
            );
            continue;
        }
        extensions.push(&decl.extension.v);
        let elements: Vec<String> = decl
            .elements
            .iter()
            .map(|e| match &e.v.namespace {
                Some(_) => e.v.to_string(),
                None => format!("{namespace}.{}", e.v.name),
            })
            .collect();
        let found = if elements.is_empty() {
            None
        } else {
            match Query::new(world, &elements.join(", ")) {
                Ok(query) => {
                    let queried = crate::query::run_in(world, key, &query);
                    // What the query warns of, such as a field too large
                    // to give, beside what the build reports itself.
                    for diagnostic in &queried.diagnostics {
                        if !known.contains(diagnostic) && !diagnostics.contains(diagnostic) {
                            diagnostics.push(diagnostic.clone());
                        }
                    }
                    Some(queried)
                }
                Err(error) => {
                    let at = decl.elements[0].span;
                    let mut diagnostic = Diagnostic::error(
                        at,
                        eco_format!("output `{}`: {}", wanted.v, error.message),
                    );
                    if let Some(hint) = error.hint {
                        diagnostic = diagnostic.with_hint(hint);
                    }
                    diagnostics.push(diagnostic);
                    continue;
                }
            }
        };
        let input = build_value(world, build, key, found.as_ref());
        let call = || {
            (
                project,
                namespace.clone(),
                wanted.v.name.clone(),
                input.clone(),
            )
        };
        let (p, n, o, v) = call();
        let file = package_output(db, p, n, o, v);
        let (p, n, o, v) = call();
        diagnostics.extend(crate::collect(package_output::accumulated::<Reported>(
            db, p, n, o, v,
        )));
        let (p, n, o, v) = call();
        reads.extend(package_output::accumulated::<Read>(db, p, n, o, v));
        let Some(file) = file else {
            continue;
        };
        if leaks {
            let text = String::from_utf8_lossy(&file.bytes);
            diagnostics.extend(crate::leaks::output_leaks(db, build, &text));
        }
        files.push(PackageFile {
            name: eco_format!("{}", wanted.v),
            extension: file.extension.clone(),
            bytes: file.bytes.clone(),
        });
    }
    found
}

/// The build as an output's function receives it.
fn build_value(
    world: &World,
    build: folio_core::db::Build<'_>,
    key: &BuildKey,
    found: Option<&crate::query::Queried>,
) -> Value {
    let name = |n: Option<&Name>| n.map_or(Value::None, |n| Value::Str(n.as_str().into()));
    let mut dict = Dict::new();
    dict.insert("variant".into(), name(key.variant.as_ref()));
    dict.insert("version".into(), name(key.version.as_ref()));
    dict.insert("target".into(), Value::Str("pdf".into()));
    let file = world.manifest().versioned_output_path(
        key.variant.as_ref(),
        key.version.as_ref(),
        key.target,
    );
    dict.insert("file".into(), file.map_or(Value::None, Value::Str));
    // The instances found, by location.
    let mut matches: HashMap<Location, &Match> = HashMap::new();
    if let Some(found) = found
        && let Some(found_matches) = &found.matches
    {
        for (location, matched) in found.instances.iter().zip(found_matches) {
            matches.insert(*location, matched);
        }
    }
    let chosen: HashSet<Location> = matches.keys().copied().collect();
    let pages = folio_core::layout::deck_pages(world.db(), build);
    let regions = match pages {
        Some(pages) => element_regions(pages, &chosen),
        None => Vec::new(),
    };
    let pages: Array = regions
        .iter()
        .map(|page| {
            let mut p = Dict::new();
            p.insert("index".into(), Value::Int(page.index as i64));
            p.insert("number".into(), Value::Int(page.index as i64 + 1));
            p.insert("width".into(), points(page.size.width.to_pt()));
            p.insert("height".into(), points(page.size.height.to_pt()));
            // The master's name and the boxes its backdrop reserves by
            // name (SPEC §7.1, #1637). The masters Folio makes for slides
            // have names no project writes, starting with `_`.
            let laid = pages.and_then(|pages| pages.pages.get(page.index));
            let master = laid
                .and_then(|laid| laid.master_name.as_deref())
                .filter(|name| !name.starts_with('_'));
            p.insert("master".into(), text(master));
            let reserved: Array = laid
                .map(|laid| {
                    laid.regions
                        .iter()
                        .map(|region| {
                            let mut r = Dict::new();
                            r.insert("name".into(), Value::Str(region.name.as_str().into()));
                            r.insert("x".into(), points(region.rect.origin.x.to_pt()));
                            r.insert("y".into(), points(region.rect.origin.y.to_pt()));
                            r.insert("width".into(), points(region.rect.size.width.to_pt()));
                            r.insert("height".into(), points(region.rect.size.height.to_pt()));
                            Value::Dict(r)
                        })
                        .collect()
                })
                .unwrap_or_default();
            p.insert("regions".into(), Value::Array(reserved));
            let instances: Array = page
                .regions
                .iter()
                .filter_map(|region| {
                    let matched = matches.get(&region.location)?;
                    let mut i = Dict::new();
                    i.insert("id".into(), Value::Int(region.id as i64));
                    i.insert(
                        "element".into(),
                        Value::Str(matched.element.as_str().into()),
                    );
                    i.insert("label".into(), text(matched.label.as_deref()));
                    i.insert("number".into(), text(matched.number.as_deref()));
                    i.insert("text".into(), Value::Str(matched.text.as_str().into()));
                    i.insert(
                        "fields".into(),
                        from_json(serde_json::Value::Object(matched.fields.clone())),
                    );
                    i.insert("x".into(), points(region.rect.origin.x.to_pt()));
                    i.insert("y".into(), points(region.rect.origin.y.to_pt()));
                    i.insert("width".into(), points(region.rect.size.width.to_pt()));
                    i.insert("height".into(), points(region.rect.size.height.to_pt()));
                    i.insert("slice".into(), Value::Int(region.slice.0 as i64));
                    i.insert("slices".into(), Value::Int(region.slice.1 as i64));
                    i.insert(
                        "parent".into(),
                        region.parent.map_or(Value::None, |p| Value::Int(p as i64)),
                    );
                    Some(Value::Dict(i))
                })
                .collect();
            p.insert("instances".into(), Value::Array(instances));
            Value::Dict(p)
        })
        .collect();
    dict.insert("pages".into(), Value::Array(pages));
    Value::Dict(dict)
}

/// A length in points, rounded to a hundredth: what a scanner can tell
/// apart, and the same on every platform.
fn points(pt: f64) -> Value {
    Value::Float(Scalar::new((pt * 100.0).round() / 100.0))
}

fn text(text: Option<&str>) -> Value {
    text.map_or(Value::None, |t| Value::Str(t.into()))
}
