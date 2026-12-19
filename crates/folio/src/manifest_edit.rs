//! Project settings (SPEC §4.1, §12.4, #160): what an editor shows of
//! `folio.toml` and the changes it makes there, so that a project's
//! language, stylesheets, variants and their targets, numbering groups and
//! output are set without opening the file.
//!
//! [`settings`] reads the manifest the world holds. [`edit`] makes one
//! change to the manifest's text through `toml_edit`, which keeps the
//! file's comments, order and layout, and answers the new text only where
//! it still reads as a manifest ([`Manifest::parse`]): a change the
//! manifest's rules refuse, such as a numbering group of an unknown
//! variant, answers why instead.

use folio_core::project::{Manifest, ProjectError, ProjectPath};
use serde::{Deserialize, Serialize};
use toml_edit::{Array, DocumentMut, Item, Table, value};

use crate::World;

/// What an editor shows of a project's manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// The source the project starts from.
    pub entry: String,
    /// The language of the document (`lang`, a BCP 47 tag).
    pub lang: String,
    /// The project's stylesheets, in cascade order.
    pub styles: Vec<String>,
    /// The variants, in the manifest's order.
    pub variants: Vec<VariantSettings>,
    /// The numbering groups, in the manifest's order.
    pub groups: Vec<GroupSettings>,
    /// Where outputs are written: the pattern of their paths.
    pub output: String,
    /// Whether DOCX and PPTX outputs embed their fonts.
    pub embed_fonts: bool,
    /// Every target a variant may name.
    pub targets: Vec<&'static str>,
}

/// A variant's settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct VariantSettings {
    /// Its name.
    pub name: String,
    /// The targets it is built for.
    pub targets: Vec<String>,
    /// The stylesheets it adds to the project's.
    pub styles: Vec<String>,
}

/// A numbering group's settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GroupSettings {
    /// Its name.
    pub name: String,
    /// The variants numbered alike.
    pub variants: Vec<String>,
    /// The counters they share.
    pub counters: Vec<String>,
}

/// The settings of the manifest a world holds.
pub fn settings(world: &World) -> Settings {
    let m = world.manifest();
    let strings = |v: &[folio_syntax::Spanned<ProjectPath, folio_syntax::DiagSpan>]| {
        v.iter()
            .map(|p| p.v.as_str().to_owned())
            .collect::<Vec<_>>()
    };
    Settings {
        entry: m.project.entry.v.as_str().to_owned(),
        lang: m.project.lang.v.as_str().to_owned(),
        styles: strings(&m.project.styles),
        variants: m
            .variants
            .iter()
            .map(|v| VariantSettings {
                name: v.name.v.as_str().to_owned(),
                targets: v.targets.iter().map(|t| t.v.as_str().to_owned()).collect(),
                styles: strings(&v.styles),
            })
            .collect(),
        groups: m
            .numbering_groups
            .iter()
            .map(|g| GroupSettings {
                name: g.name.v.as_str().to_owned(),
                variants: g.variants.iter().map(|v| v.v.as_str().to_owned()).collect(),
                counters: g.shared_counters.iter().map(|c| c.v.to_string()).collect(),
            })
            .collect(),
        output: m.output.path.v.as_str().to_owned(),
        embed_fonts: m.output.embed_fonts.v,
        targets: folio_component::Target::ALL
            .iter()
            .map(|t| t.as_str())
            .collect(),
    }
}

/// A change to the manifest, as an editor asks for it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Change {
    /// Sets the document's language.
    SetLang {
        /// The BCP 47 tag.
        lang: String,
    },
    /// Sets the project's stylesheets, or a variant's.
    SetStyles {
        /// The variant, or none for the project's.
        variant: Option<String>,
        /// The stylesheets, in cascade order.
        styles: Vec<String>,
    },
    /// Adds a variant built for `targets`.
    AddVariant {
        /// Its name.
        name: String,
        /// Its targets.
        targets: Vec<String>,
    },
    /// Removes a variant, and takes it out of the numbering groups; a
    /// group left with fewer than two variants goes too.
    RemoveVariant {
        /// Its name.
        name: String,
    },
    /// Sets a variant's targets.
    SetTargets {
        /// The variant.
        variant: String,
        /// Its targets.
        targets: Vec<String>,
    },
    /// Adds a numbering group, or sets the one of that name.
    SetGroup {
        /// Its name.
        name: String,
        /// The variants numbered alike.
        variants: Vec<String>,
        /// The counters they share.
        counters: Vec<String>,
    },
    /// Removes a numbering group.
    RemoveGroup {
        /// Its name.
        name: String,
    },
    /// Sets the pattern of the outputs' paths; empty for the default.
    SetOutput {
        /// The pattern, as `[output] path` takes it.
        path: String,
    },
    /// Sets whether DOCX and PPTX outputs embed their fonts.
    SetEmbedFonts {
        /// Whether they do.
        on: bool,
    },
}

impl Change {
    /// What an undo list names the change.
    pub fn label(&self) -> &'static str {
        match self {
            Self::SetLang { .. } => "Set Language",
            Self::SetStyles { .. } => "Set Stylesheets",
            Self::AddVariant { .. } => "Add Variant",
            Self::RemoveVariant { .. } => "Remove Variant",
            Self::SetTargets { .. } => "Set Targets",
            Self::SetGroup { .. } => "Set Numbering Group",
            Self::RemoveGroup { .. } => "Remove Numbering Group",
            Self::SetOutput { .. } => "Set Output Path",
            Self::SetEmbedFonts { .. } => "Embed Fonts",
        }
    }
}

/// An array written inline, `["a", "b"]`.
fn array(items: &[String]) -> Item {
    let mut a = Array::new();
    for item in items {
        a.push(item.as_str());
    }
    value(a)
}

/// The table at `key` of `parent`, made where it is missing; an error
/// where `key` holds something else.
fn table<'a>(parent: &'a mut Table, key: &str, implicit: bool) -> Result<&'a mut Table, String> {
    let item = parent.entry(key).or_insert_with(|| {
        let mut t = Table::new();
        t.set_implicit(implicit);
        Item::Table(t)
    });
    item.as_table_mut()
        .ok_or_else(|| format!("`{key}` in folio.toml is not a table"))
}

/// Makes `change` to the manifest's text: the new text, or why the change
/// cannot be made.
pub fn edit(text: &str, change: &Change) -> Result<String, String> {
    let mut doc: DocumentMut = text
        .parse()
        .map_err(|e| format!("folio.toml does not read as TOML: {e}"))?;
    let root = doc.as_table_mut();
    // The tables a removal may leave empty, where they hold something now.
    let filled: Vec<&str> = ["output", "numbering-groups"]
        .into_iter()
        .filter(|key| {
            root.get(key)
                .and_then(Item::as_table)
                .is_some_and(|t| !t.is_empty())
        })
        .collect();
    match change {
        Change::SetLang { lang } => {
            table(root, "project", false)?["lang"] = value(lang.as_str());
        }
        Change::SetStyles { variant, styles } => {
            let at = match variant {
                None => table(root, "project", false)?,
                Some(name) => table(table(root, "variants", true)?, name, false)?,
            };
            if styles.is_empty() {
                at.remove("styles");
            } else {
                at["styles"] = array(styles);
            }
        }
        Change::AddVariant { name, targets } => {
            let variants = table(root, "variants", true)?;
            if variants.contains_key(name) {
                return Err(format!("there is a variant `{name}` already"));
            }
            let mut t = Table::new();
            t["targets"] = array(targets);
            variants.insert(name, Item::Table(t));
        }
        Change::RemoveVariant { name } => {
            let variants = table(root, "variants", true)?;
            if variants.remove(name).is_none() {
                return Err(format!("there is no variant `{name}`"));
            }
            if let Some(groups) = root
                .get_mut("numbering-groups")
                .and_then(Item::as_table_mut)
            {
                let mut emptied = Vec::new();
                for (key, group) in groups.iter_mut() {
                    let Some(list) = group.get_mut("variants").and_then(Item::as_array_mut) else {
                        continue;
                    };
                    let before = list.len();
                    list.retain(|v| v.as_str() != Some(name));
                    if list.len() < before && list.len() < 2 {
                        emptied.push(key.get().to_owned());
                    }
                }
                for key in emptied {
                    groups.remove(&key);
                }
            }
        }
        Change::SetTargets { variant, targets } => {
            let variants = table(root, "variants", true)?;
            let Some(t) = variants.get_mut(variant).and_then(Item::as_table_mut) else {
                return Err(format!("there is no variant `{variant}`"));
            };
            t["targets"] = array(targets);
        }
        Change::SetGroup {
            name,
            variants,
            counters,
        } => {
            let group = table(table(root, "numbering-groups", true)?, name, false)?;
            group["variants"] = array(variants);
            group["shared-counters"] = array(counters);
        }
        Change::RemoveGroup { name } => {
            let removed = root
                .get_mut("numbering-groups")
                .and_then(Item::as_table_mut)
                .and_then(|groups| groups.remove(name));
            if removed.is_none() {
                return Err(format!("there is no numbering group `{name}`"));
            }
        }
        Change::SetOutput { path } => {
            let output = table(root, "output", false)?;
            if path.is_empty() {
                output.remove("path");
            } else {
                output["path"] = value(path.as_str());
            }
        }
        Change::SetEmbedFonts { on } => {
            let output = table(root, "output", false)?;
            if *on {
                output["embed-fonts"] = value(true);
            } else {
                output.remove("embed-fonts");
            }
        }
    }
    // A table this change left empty goes; one written empty stays.
    for key in filled {
        if root
            .get(key)
            .and_then(Item::as_table)
            .is_some_and(|t| t.is_empty())
        {
            root.remove(key);
        }
    }
    let out = doc.to_string();
    Manifest::parse(&out, World::MANIFEST).map_err(|errors| refusal(&errors))?;
    Ok(out)
}

/// Why a changed manifest does not read: its first error, with its hint.
fn refusal(errors: &[ProjectError]) -> String {
    let Some(error) = errors.first() else {
        return "folio.toml would not read as a manifest".into();
    };
    let mut out = error.message.to_string();
    if let Some(hint) = error.hints.first() {
        out.push_str(&format!(" ({hint})"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCEPTANCE: &str = include_str!("../../../tests/corpus/acceptance/folio.toml");

    fn change(text: &str, change: Change) -> String {
        edit(text, &change).unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn keeps_comments_and_layout() {
        let out = change(ACCEPTANCE, Change::SetLang { lang: "pl".into() });
        assert_eq!(out, ACCEPTANCE.replace("lang = \"en-GB\"", "lang = \"pl\""));
    }

    #[test]
    fn adds_and_removes_variants_and_groups() {
        let out = change(
            ACCEPTANCE,
            Change::AddVariant {
                name: "slides".into(),
                targets: vec!["pdf".into(), "pptx".into()],
            },
        );
        // After the last variant, before the numbering groups.
        assert!(
            out.contains(
                "[variants.slides]\ntargets = [\"pdf\", \"pptx\"]\n\n[numbering-groups.paper]"
            ),
            "{out}"
        );
        let out = change(
            &out,
            Change::SetGroup {
                name: "paper".into(),
                variants: vec!["exam".into(), "markscheme".into(), "slides".into()],
                counters: vec!["question".into()],
            },
        );
        assert!(
            out.contains("variants = [\"exam\", \"markscheme\", \"slides\"]"),
            "{out}"
        );
        // Removing a variant takes it out of its group; a group of one goes.
        let out = change(
            &out,
            Change::RemoveVariant {
                name: "markscheme".into(),
            },
        );
        assert!(out.contains("variants = [\"exam\", \"slides\"]"), "{out}");
        let out = change(
            &out,
            Change::RemoveVariant {
                name: "slides".into(),
            },
        );
        assert!(!out.contains("numbering-groups"), "{out}");
        assert!(!out.contains("[variants.markscheme]"), "{out}");
        // A group the variant was not in stays, even of one variant; an
        // empty table written so stays too.
        let solo =
            format!("{ACCEPTANCE}\n[numbering-groups.solo]\nvariants = [\"exam\"]\n\n[output]\n");
        let out = change(
            &solo,
            Change::RemoveVariant {
                name: "markscheme".into(),
            },
        );
        assert!(out.contains("[numbering-groups.solo]"), "{out}");
        assert!(!out.contains("[numbering-groups.paper]"), "{out}");
        assert!(out.ends_with("[output]\n"), "{out}");
    }

    #[test]
    fn refuses_what_the_manifest_refuses() {
        let error = edit(
            ACCEPTANCE,
            &Change::SetTargets {
                variant: "exam".into(),
                targets: vec!["html".into()],
            },
        )
        .unwrap_err();
        assert!(error.contains("unknown target `html`"), "{error}");
        let error = edit(
            ACCEPTANCE,
            &Change::AddVariant {
                name: "exam".into(),
                targets: vec!["pdf".into()],
            },
        )
        .unwrap_err();
        assert!(error.contains("already"), "{error}");
    }

    #[test]
    fn output_and_styles() {
        let out = change(
            ACCEPTANCE,
            Change::SetOutput {
                path: "build/{variant}.{ext}".into(),
            },
        );
        assert!(
            out.ends_with("[output]\npath = \"build/{variant}.{ext}\"\n"),
            "{out}"
        );
        let out = change(
            &out,
            Change::SetOutput {
                path: String::new(),
            },
        );
        assert_eq!(out, ACCEPTANCE);
        let out = change(
            ACCEPTANCE,
            Change::SetStyles {
                variant: Some("markscheme".into()),
                styles: vec!["styles/answers.fsty".into()],
            },
        );
        assert!(
            out.contains(
                "targets = [\"pdf\", \"pptx\", \"docx\"]\nstyles = [\"styles/answers.fsty\"]"
            ),
            "{out}"
        );
    }
}
