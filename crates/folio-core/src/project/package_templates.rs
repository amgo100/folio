//! A package's project templates in its manifest (SPEC §3.2, §3.4,
//! §12.1, #1562): `[templates.<name>]`, each a directory of the package
//! whose files a new project starts with.
//!
//! ```toml
//! [templates.house-notes]
//! what = "notes in the school's style"
//! dir = "templates/house-notes"
//! ```
//!
//! The directory's `folio.toml` pins the compiler as `compiler =
//! "{compiler}"` and declares the package by `path = "{package}"`, which
//! the template is written with as the package's directory seen from the
//! new project (`folio::templates`).

use ecow::{EcoString, eco_format};

use super::de::{Cx, Invalid, Table};
use super::values::parse_name;
use super::{Name, ProjectPath, Spanned};

/// A project template a package offers: `[templates.<name>]`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PackageTemplate {
    /// Its name, as `folio new` takes it.
    pub name: Spanned<Name>,
    /// `what`: what it makes, in a few words.
    pub what: Spanned<EcoString>,
    /// `dir`: the directory of the package that holds its files, relative
    /// to the package's directory.
    pub dir: Spanned<ProjectPath>,
}

/// Reads `[templates]`: a project template per table.
pub(super) fn read_templates(cx: &mut Cx, table: &Table<'_>) -> Vec<PackageTemplate> {
    let mut out = Vec::new();
    for (key, value) in table.entries() {
        let name = match parse_name(key.name) {
            Ok(name) => cx.spanned(name, key.span.clone()),
            Err(invalid) => {
                cx.invalid(key.span.clone(), invalid);
                continue;
            }
        };
        let Some(entry) = value.table(cx, eco_format!("template `{}`", name.v)) else {
            continue;
        };
        entry.check_keys(cx, &["what", "dir"]);
        let what = entry.require(cx, "what").and_then(|v| {
            v.parse(cx, |s| {
                if s.trim().is_empty() {
                    Err(Invalid::new("`what` is empty")
                        .with_hint("say what the template makes: `notes in the school's style`"))
                } else {
                    Ok(EcoString::from(s.trim()))
                }
            })
        });
        let dir = entry.require(cx, "dir").and_then(|v| {
            v.parse(cx, |s| {
                ProjectPath::parse(s).map_err(|invalid| {
                    if invalid.message.ends_with("leaves the project") {
                        Invalid::new(eco_format!("`{s}` leaves the package"))
                            .with_hint("a template's files are in the package's own directory")
                    } else {
                        invalid
                    }
                })
            })
        });
        let (Some(what), Some(dir)) = (what, dir) else {
            continue;
        };
        out.push(PackageTemplate { name, what, dir });
    }
    out
}

#[cfg(test)]
mod tests {
    use folio_syntax::FileId;

    use super::super::{PackageManifest, ProjectError};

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
    fn templates_are_read() {
        let manifest = parse(
            "[templates.house-notes]\nwhat = \"notes in the school's style\"\n\
             dir = \"templates/notes\"\n",
        )
        .unwrap();
        let [template] = &manifest.templates[..] else {
            panic!("one template");
        };
        assert_eq!(template.name.v.as_str(), "house-notes");
        assert_eq!(template.what.v, "notes in the school's style");
        assert_eq!(template.dir.v.as_str(), "templates/notes");
    }

    #[test]
    fn templates_are_checked() {
        assert_eq!(
            errors("[templates.notes]\nwhat = \"x\"\ndir = \"../x\"\n"),
            ["`../x` leaves the package"]
        );
        assert_eq!(
            errors("[templates.notes]\nwhat = \" \"\ndir = \"x\"\n"),
            ["`what` is empty"]
        );
        assert_eq!(
            errors("[templates.notes]\nwhat = \"x\"\n"),
            ["missing key `dir` in template `notes`"]
        );
        assert_eq!(
            errors("[templates.notes]\nwhat = \"x\"\ndir = \"x\"\nfiles = []\n"),
            ["unknown key `files` in template `notes`"]
        );
    }
}
