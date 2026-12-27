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
    let what = |name: &Name| eco_format!("template `{name}`");
    table.named(cx, what, |cx, name, entry| {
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
        Some(PackageTemplate {
            name,
            what: what?,
            dir: dir?,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::super::package::testing::{errors, parse};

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
