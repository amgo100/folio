//! A package's Office mappings in its manifest (SPEC §3.2, §3.4, §3.5,
//! #1562): `[mappings.<element>]`, the Office targets the package maps one
//! of its elements (or aggregates) to itself, the generic mapping it falls
//! back to on the others, and the function of its entry file that gives
//! its output where it maps it.
//!
//! ```toml
//! [mappings.question]
//! targets = ["pptx", "docx"]   # optional; none when left out
//! fallback = "text"            # export (the default), picture or text
//! function = "question-slide"  # optional; needs a target
//! ```

use ecow::eco_format;
use folio_component::Fallback;

use super::de::{Cx, Invalid, Table};
use super::values::parse_name;
use super::{Name, Spanned, Target};

/// The targets a package may map an element to itself.
const TARGETS: &[&str] = &["docx", "pptx"];
/// The generic mappings an element may fall back to.
const FALLBACKS: &[&str] = &["export", "picture", "text"];

/// The Office mapping of one of a package's elements: `[mappings.<element>]`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PackageMapping {
    /// The element, or aggregate, of the package it maps.
    pub element: Spanned<Name>,
    /// `targets`: the Office targets the package maps it to itself, in the
    /// order written; none when left out.
    pub targets: Vec<Spanned<Target>>,
    /// `fallback`: what it becomes on the other Office targets.
    pub fallback: Spanned<Fallback>,
    /// `function`: the function of the package's entry file that gives its
    /// output on `targets`; without one the core writes it as its generic
    /// mapping would, without a warning.
    pub function: Option<Spanned<Name>>,
}

/// Reads `[mappings]`: a table per element.
pub(super) fn read_mappings(cx: &mut Cx, table: &Table<'_>) -> Vec<PackageMapping> {
    let mut out = Vec::new();
    for (key, value) in table.entries() {
        let element = match parse_name(key.name) {
            Ok(name) => cx.spanned(name, key.span.clone()),
            Err(invalid) => {
                cx.invalid(key.span.clone(), invalid);
                continue;
            }
        };
        let Some(entry) = value.table(cx, eco_format!("the mapping of `{}`", element.v)) else {
            continue;
        };
        entry.check_keys(cx, &["targets", "fallback", "function"]);
        let targets = entry
            .get("targets")
            .map(|v| v.parse_list(cx, target))
            .unwrap_or_default();
        let fallback = match entry.get("fallback") {
            Some(v) => match v.parse(cx, fallback) {
                Some(f) => f,
                None => continue,
            },
            None => Spanned::detached(Fallback::Export),
        };
        let function = match entry.get("function") {
            Some(v) => match v.parse(cx, parse_name) {
                Some(_) if targets.is_empty() => {
                    cx.error(v.span.clone(), "a mapping's function needs a target");
                    cx.hint("name the targets it writes, as `targets = [\"pptx\"]`");
                    continue;
                }
                Some(f) => Some(f),
                None => continue,
            },
            None => None,
        };
        out.push(PackageMapping {
            element,
            targets,
            fallback,
            function,
        });
    }
    out
}

/// An Office target, as `targets` writes it.
fn target(text: &str) -> Result<Target, Invalid> {
    match text {
        "docx" => Ok(Target::Docx),
        "pptx" => Ok(Target::Pptx),
        "pdf" | "live" => Err(Invalid::new(eco_format!(
            "`{text}` is laid out by the core, not mapped by a package"
        ))
        .with_hint(eco_format!(
            "the mapped targets are {}",
            super::de::list(TARGETS)
        ))),
        _ => Err(
            Invalid::new(eco_format!("unknown target `{text}`")).with_hint(eco_format!(
                "the mapped targets are {}",
                super::de::list(TARGETS)
            )),
        ),
    }
}

/// A generic mapping, as `fallback` writes it.
fn fallback(text: &str) -> Result<Fallback, Invalid> {
    match text {
        "export" => Ok(Fallback::Export),
        "picture" => Ok(Fallback::Picture),
        "text" => Ok(Fallback::Text),
        _ => Err(
            Invalid::new(eco_format!("unknown fallback `{text}`")).with_hint(eco_format!(
                "the fallbacks are {}",
                super::de::list(FALLBACKS)
            )),
        ),
    }
}

#[cfg(test)]
mod tests {
    use folio_syntax::FileId;

    use super::super::{PackageManifest, ProjectError};
    use super::*;

    const MINIMAL: &str = "[package]\nname = \"@school/house\"\nversion = \"1.2.0\"\n\
                           folio-component = \"1\"\nedition = \"2027\"\n\n";

    fn parse(extra: &str) -> Result<PackageManifest, Vec<ProjectError>> {
        PackageManifest::parse(&format!("{MINIMAL}{extra}"), FileId::DETACHED)
    }

    fn errors(extra: &str) -> Vec<String> {
        parse(extra)
            .unwrap_err()
            .into_iter()
            .map(|e| e.message.to_string())
            .collect()
    }

    #[test]
    fn mappings_are_read() {
        let manifest = parse(
            "[mappings.question]\ntargets = [\"pptx\", \"docx\"]\nfallback = \"text\"\n\
             function = \"question-office\"\n\n[mappings.keyword]\n",
        )
        .unwrap();
        let [question, keyword] = &manifest.mappings[..] else {
            panic!("two mappings");
        };
        assert_eq!(question.element.v.as_str(), "question");
        let targets: Vec<Target> = question.targets.iter().map(|t| t.v).collect();
        assert_eq!(targets, [Target::Pptx, Target::Docx]);
        assert_eq!(question.fallback.v, Fallback::Text);
        assert_eq!(
            question.function.as_ref().unwrap().v.as_str(),
            "question-office"
        );
        assert!(keyword.targets.is_empty());
        assert_eq!(keyword.fallback.v, Fallback::Export);
        assert!(keyword.function.is_none());
    }

    #[test]
    fn mappings_are_checked() {
        assert_eq!(
            errors("[mappings.question]\ntargets = [\"pdf\"]\n"),
            ["`pdf` is laid out by the core, not mapped by a package"]
        );
        assert_eq!(
            errors("[mappings.question]\ntargets = [\"odt\"]\n"),
            ["unknown target `odt`"]
        );
        assert_eq!(
            errors("[mappings.question]\nfallback = \"image\"\n"),
            ["unknown fallback `image`"]
        );
        assert_eq!(
            errors("[mappings.question]\nfunction = \"f\"\n"),
            ["a mapping's function needs a target"]
        );
        assert_eq!(errors("[mappings.question]\nwhere = 1\n").len(), 1);
    }
}
