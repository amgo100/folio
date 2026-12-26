//! Project settings (SPEC §4.1, §12.4, #160): what an editor shows of
//! `folio.toml` and the changes it makes there, so that a project's
//! language, stylesheets, switches, variants with their targets and
//! switches, numbering groups and output are set without opening the file.
//!
//! [`settings`] reads the manifest the world holds. [`edit`] makes one
//! change to the manifest's text through `toml_edit`, which keeps the
//! file's comments, order and layout, and answers the new text only where
//! it still reads as a manifest ([`Manifest::parse`]): a change the
//! manifest's rules refuse, such as a numbering group of an unknown
//! variant, answers why instead.

use std::collections::BTreeMap;

use folio_core::project::{Manifest, OfficeMode, ProjectError, ProjectPath};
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
    /// The switches, in the manifest's order (SPEC §6.1).
    pub switches: Vec<SwitchSettings>,
    /// The variants, in the manifest's order.
    pub variants: Vec<VariantSettings>,
    /// The numbering groups, in the manifest's order.
    pub groups: Vec<GroupSettings>,
    /// Where outputs are written: the pattern of their paths.
    pub output: String,
    /// Whether DOCX and PPTX outputs embed their fonts.
    pub embed_fonts: bool,
    /// How DOCX and PPTX outputs are written (`[output] office`,
    /// D-2031-1): `editable` or `match-pdf`.
    pub office: &'static str,
    /// Every target a variant may name.
    pub targets: Vec<&'static str>,
}

/// A switch: what differs between variants.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SwitchSettings {
    /// Its name.
    pub name: String,
    /// The values it can have, the default first.
    pub values: Vec<String>,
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
    /// The value of each switch of the project in it, by the switch's
    /// name: what it gives, or else the default.
    pub switches: BTreeMap<String, String>,
    /// How its DOCX and PPTX outputs are written, where it says so itself
    /// rather than leaving it to `[output]`.
    pub office: Option<&'static str>,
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
    // The file's own, where another entry is built in place of the one it
    // names ([`World::set_entry`]).
    let written = world
        .entry()
        .and_then(|_| Manifest::parse(world.manifest_text(), World::MANIFEST).ok());
    let m = written.as_ref().unwrap_or(world.manifest());
    let strings = |v: &[folio_syntax::Spanned<ProjectPath, folio_syntax::DiagSpan>]| {
        v.iter()
            .map(|p| p.v.as_str().to_owned())
            .collect::<Vec<_>>()
    };
    Settings {
        entry: m.project.entry.v.as_str().to_owned(),
        lang: m.project.lang.v.as_str().to_owned(),
        styles: strings(&m.project.styles),
        switches: m
            .switches
            .iter()
            .map(|s| SwitchSettings {
                name: s.name.v.as_str().to_owned(),
                values: s.values.iter().map(|v| v.v.as_str().to_owned()).collect(),
            })
            .collect(),
        variants: m
            .variants
            .iter()
            .map(|v| VariantSettings {
                name: v.name.v.as_str().to_owned(),
                targets: v.targets.iter().map(|t| t.v.as_str().to_owned()).collect(),
                styles: strings(&v.styles),
                switches: m
                    .switch_values(Some(&v.name.v))
                    .into_iter()
                    .map(|(switch, value)| (switch.to_string(), value.to_string()))
                    .collect(),
                office: v.office.map(|mode| mode.v.as_str()),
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
        office: m.output.office.v.as_str(),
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
    /// Adds a switch with its values, or sets the values of the one of that
    /// name. Where the default changes, the variants that had it give it
    /// from then on, so that none changes; a value a variant has cannot be
    /// left out.
    SetSwitch {
        /// Its name.
        name: String,
        /// Its values, the default first.
        values: Vec<String>,
    },
    /// Removes a switch, and the values variants give it.
    RemoveSwitch {
        /// Its name.
        name: String,
    },
    /// Sets the value of a switch in a variant. The default is not written.
    SetSwitchValue {
        /// The variant.
        variant: String,
        /// The switch.
        switch: String,
        /// Its value.
        value: String,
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
    /// Sets how DOCX and PPTX outputs are written, where a variant does
    /// not say so itself.
    SetOffice {
        /// `editable` or `match-pdf`, as `[output] office` takes it.
        mode: String,
    },
    /// Sets whether DOCX and PPTX outputs embed their fonts.
    SetEmbedFonts {
        /// Whether they do.
        on: bool,
    },
    /// Pins the running compiler in place of an older pre-release
    /// ([`crate::pin`]).
    PinCompiler,
}

impl Change {
    /// What an undo list names the change.
    pub fn label(&self) -> &'static str {
        match self {
            Self::SetLang { .. } => "Set Language",
            Self::SetStyles { .. } => "Set Stylesheets",
            Self::SetSwitch { .. } => "Set Switch",
            Self::RemoveSwitch { .. } => "Remove Switch",
            Self::SetSwitchValue { .. } => "Set Switch in Variant",
            Self::AddVariant { .. } => "Add Variant",
            Self::RemoveVariant { .. } => "Remove Variant",
            Self::SetTargets { .. } => "Set Targets",
            Self::SetGroup { .. } => "Set Numbering Group",
            Self::RemoveGroup { .. } => "Remove Numbering Group",
            Self::SetOutput { .. } => "Set Output Path",
            Self::SetEmbedFonts { .. } => "Embed Fonts",
            Self::SetOffice { .. } => "Set Word and PowerPoint Files",
            Self::PinCompiler => "Pin This Compiler",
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

/// Sets a value, keeping the comment that follows the one it replaces.
fn set(table: &mut Table, key: &str, item: Item) {
    let decor = table
        .get(key)
        .and_then(Item::as_value)
        .map(|old| old.decor().clone());
    table[key] = item;
    if let (Some(decor), Some(new)) = (decor, table[key].as_value_mut()) {
        *new.decor_mut() = decor;
    }
}

/// Where in the file the first table of `item` stands: its own, or the
/// first of those in it where its own is not written (`[variants.exam]`).
fn first_position(item: Option<&Item>) -> Option<isize> {
    let table = item?.as_table()?;
    let inner = table.iter().filter_map(|(_, i)| i.as_table()?.position());
    table.position().into_iter().chain(inner).min()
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
    let filled: Vec<&str> = ["output", "numbering-groups", "switches"]
        .into_iter()
        .filter(|key| {
            root.get(key)
                .and_then(Item::as_table)
                .is_some_and(|t| !t.is_empty())
        })
        .collect();
    match change {
        Change::PinCompiler => {
            let project = table(root, "project", false)?;
            let pinned = project
                .get("compiler")
                .and_then(Item::as_str)
                .and_then(|text| semver::Version::parse(text).ok());
            if !pinned.is_some_and(|pinned| crate::pin::can_move(&pinned)) {
                return Err("only the pin of an older pre-release is moved".into());
            }
            set(project, "compiler", value(crate::VERSION));
        }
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
        Change::SetSwitch { name, values } => {
            // New, the table goes above the variants that read it.
            if !root.contains_key("switches") {
                let mut t = Table::new();
                if let Some(at) = first_position(root.get("variants")) {
                    t.set_position(Some(at - 1));
                }
                root.insert("switches", Item::Table(t));
            }
            let switches = table(root, "switches", false)?;
            let default = |item: Option<&Item>| {
                let first = item?.as_array()?.get(0)?.as_str()?;
                Some(first.to_owned())
            };
            let before = default(switches.get(name));
            set(switches, name, array(values));
            // Another default does not change the variants that had the one
            // before: they now give it.
            if let Some(before) = before.filter(|b| values.first() != Some(b)) {
                let variants = root.get_mut("variants").and_then(Item::as_table_like_mut);
                for (_, variant) in variants.into_iter().flat_map(|v| v.iter_mut()) {
                    if let Some(variant) = variant.as_table_like_mut()
                        && !variant.contains_key(name)
                    {
                        variant.insert(name, value(before.as_str()));
                    }
                }
            }
        }
        Change::RemoveSwitch { name } => {
            let removed = root
                .get_mut("switches")
                .and_then(Item::as_table_mut)
                .and_then(|switches| switches.remove(name));
            if removed.is_none() {
                return Err(format!("there is no switch `{name}`"));
            }
            let variants = root.get_mut("variants").and_then(Item::as_table_like_mut);
            for (_, variant) in variants.into_iter().flat_map(|v| v.iter_mut()) {
                if let Some(variant) = variant.as_table_like_mut() {
                    variant.remove(name);
                }
            }
        }
        Change::SetSwitchValue {
            variant,
            switch,
            value: given,
        } => {
            let default = root
                .get("switches")
                .and_then(|switches| switches.get(switch))
                .and_then(Item::as_array)
                .ok_or_else(|| format!("there is no switch `{switch}`"))?
                .get(0)
                .and_then(|v| v.as_str())
                == Some(given.as_str());
            let variants = table(root, "variants", true)?;
            let Some(t) = variants.get_mut(variant).and_then(Item::as_table_mut) else {
                return Err(format!("there is no variant `{variant}`"));
            };
            if default {
                t.remove(switch);
            } else {
                set(t, switch, value(given.as_str()));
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
        Change::SetOffice { mode } => {
            // Written whichever it is, so that the choice stays the
            // project's own; a name that is no mode is refused below.
            let output = table(root, "output", false)?;
            set(output, OfficeMode::KEY, value(mode.as_str()));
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
    fn adds_sets_and_removes_switches() {
        let set = |values: &[&str]| Change::SetSwitch {
            name: "audience".into(),
            values: values.iter().map(|v| (*v).to_owned()).collect(),
        };
        let give = |value: &str| Change::SetSwitchValue {
            variant: "markscheme".into(),
            switch: "audience".into(),
            value: value.into(),
        };
        // Above the first variant, with a blank line around it.
        let added = change(ACCEPTANCE, set(&["student", "teacher"]));
        let table = "\n\n[switches]\naudience = [\"student\", \"teacher\"]\n\n";
        assert!(added.contains(table), "{added}");
        assert!(
            added.find("[switches]") < added.find("[variants."),
            "{added}"
        );
        let given = change(&added, give("teacher"));
        assert!(given.contains("audience = \"teacher\"\n"), "{given}");
        // The default is not written.
        assert_eq!(change(&given, give("student")), added);
        // A comment after the values stays.
        let noted = given.replace("\"teacher\"]", "\"teacher\"]  # who for");
        let more = change(&noted, set(&["student", "teacher", "parent"]));
        assert!(more.contains("\"parent\"]  # who for"), "{more}");
        // Another default changes no variant.
        let swapped = change(&given, set(&["teacher", "student"]));
        let world = World::new(&swapped).unwrap();
        let has: Vec<_> = settings(&world)
            .variants
            .into_iter()
            .map(|v| (v.name, v.switches["audience"].clone()))
            .collect();
        let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(
            has,
            [pair("exam", "student"), pair("markscheme", "teacher")]
        );
        // So the default cannot go while a variant has it.
        assert!(edit(&given, &set(&["teacher", "parent"])).is_err());
        // A value a variant has cannot go, nor one be given that is not there.
        assert!(edit(&given, &set(&["student", "parent"])).is_err());
        assert!(edit(&given, &give("parent")).is_err());
        assert!(edit(ACCEPTANCE, &give("teacher")).is_err());
        assert!(edit(ACCEPTANCE, &set(&[])).is_err());
        let gone = Change::RemoveSwitch {
            name: "audience".into(),
        };
        assert_eq!(change(&given, gone.clone()), ACCEPTANCE);
        assert!(edit(ACCEPTANCE, &gone).is_err());
    }

    #[test]
    fn moves_the_pin_of_an_older_pre_release_only() {
        let pinned = |version: &str| {
            ACCEPTANCE.replace(
                &format!("\"{}\"", crate::VERSION),
                &format!("\"{version}\" # ours"),
            )
        };
        assert_eq!(
            change(&pinned("0.0.0"), Change::PinCompiler),
            pinned(crate::VERSION)
        );
        for kept in ["99.0.0-alpha.1", "99.0.0", crate::VERSION] {
            assert!(edit(&pinned(kept), &Change::PinCompiler).is_err(), "{kept}");
        }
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

    #[test]
    fn the_office_mode() {
        let mode = |mode: &str| Change::SetOffice { mode: mode.into() };
        let out = change(ACCEPTANCE, mode("editable"));
        assert!(out.ends_with("[output]\noffice = \"editable\"\n"), "{out}");
        // Written over the one there, whose comment stays.
        let text = out.replace("\"editable\"\n", "\"editable\" # to share\n");
        let out = change(&text, mode("match-pdf"));
        assert!(
            out.ends_with("[output]\noffice = \"match-pdf\" # to share\n"),
            "{out}"
        );
        assert!(edit(ACCEPTANCE, &mode("pretty")).is_err());
    }
}
