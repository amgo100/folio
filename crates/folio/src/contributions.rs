//! The Studio contributions of a project's components (SPEC §3.2, §12.4,
//! #1563), computed for a build: each status item with its aggregate's
//! value, each summary panel with its rows, the commands and the variant
//! roles, every word in the editor's language. An editor renders them the
//! same way whatever component declares them.

use ecow::{EcoString, eco_format};
use folio_component::{
    ColumnValue, CommandAction, LocaleString, Name, Registered, StudioContributions,
};
use serde::Serialize;

use crate::diag::{Files, Location};
use crate::query::{Match, Query};
use crate::{BuildKey, Failed, World};

/// The most characters of an instance's text a summary panel shows.
pub const TEXT_CHARS: usize = 60;

/// What the components of a project add to an editor's window.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Contributions {
    /// Items of the status bar.
    pub status: Vec<StatusItem>,
    /// Summary panels.
    pub panels: Vec<SummaryPanel>,
    /// Entries of the command palette.
    pub commands: Vec<Command>,
    /// Words and colours of variant names.
    pub roles: Vec<VariantRole>,
}

/// An item of the status bar.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StatusItem {
    /// The component that declares it.
    pub component: EcoString,
    /// Its name, unique in its component.
    pub name: EcoString,
    /// The word before its value (`Marks`).
    pub label: EcoString,
    /// The aggregate's value in the build, as text (`47`); `None` where
    /// the component gives none or the document could not be styled.
    pub value: Option<EcoString>,
}

/// A summary panel with its rows in the build.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SummaryPanel {
    /// The component that declares it.
    pub component: EcoString,
    /// Its name, unique in its component.
    pub name: EcoString,
    /// Its title (`Questions`).
    pub title: EcoString,
    /// The heads of its columns.
    pub columns: Vec<EcoString>,
    /// Its rows, in document order; `None` where the document could not
    /// be styled.
    pub rows: Option<Vec<SummaryRow>>,
}

/// A row of a summary panel: an instance the build shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SummaryRow {
    /// The element, as a call names it qualified (`exam.part`).
    pub element: EcoString,
    /// How many rows above it hold it: 0 for a question, 1 for its parts.
    pub depth: usize,
    /// What each column shows.
    pub cells: Vec<EcoString>,
    /// Where it is written; `None` where no file writes it.
    pub location: Option<Location>,
}

/// An entry of the command palette.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Command {
    /// The component that declares it.
    pub component: EcoString,
    /// Its name, unique in its component.
    pub name: EcoString,
    /// What the palette shows (`Question with parts`).
    pub label: EcoString,
    /// What it does.
    pub action: Action,
}

/// What a command does.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Action {
    /// Inserts the component's insert-menu entry `entry`, which the insert
    /// menu lists with that `entry` and the component's `detail`.
    Insert {
        /// The entry's name.
        entry: EcoString,
    },
    /// Sets `field` of the innermost instance of `element` around the
    /// caret to `value`, script source.
    #[serde(rename_all = "camelCase")]
    SetField {
        /// The element, qualified (`exam.answer`).
        element: EcoString,
        /// The field.
        field: EcoString,
        /// The value, as script source.
        value: EcoString,
    },
}

/// The word and colour of a variant name.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VariantRole {
    /// The component that declares it.
    pub component: EcoString,
    /// The variant name.
    pub variant: EcoString,
    /// Its word (`Mark scheme`).
    pub label: EcoString,
    /// Its colour as CSS writes it (`#b4540a`).
    pub colour: EcoString,
}

/// The text of a locale string in a language: its own, its primary
/// language's, English's, any, or the key.
fn word(strings: &[LocaleString], key: &Name, lang: &str) -> EcoString {
    let of = || strings.iter().filter(|s| s.key == *key);
    let primary = lang.split(['-', '_']).next().unwrap_or(lang);
    of().find(|s| s.lang.eq_ignore_ascii_case(lang))
        .or_else(|| of().find(|s| s.lang.eq_ignore_ascii_case(primary)))
        .or_else(|| of().find(|s| s.lang.eq_ignore_ascii_case("en")))
        .or_else(|| of().next())
        .map_or_else(|| key.as_str().into(), |s| s.text.clone())
}

/// What the components the project uses add to an editor's window, for a
/// build, in language `lang`, in the order the components are registered.
/// A variant given a role by two components takes the first's. Fails as
/// the stage functions fail ([`Failed`]).
pub fn contributions(world: &World, build: &BuildKey, lang: &str) -> Result<Contributions, Failed> {
    let components: Vec<Registered> = {
        let host = folio_core::db::component_host(world.db(), world.project()).as_ref();
        host.map(|h| {
            h.components()
                .filter(|c| !c.studio().is_empty())
                .cloned()
                .collect()
        })
        .unwrap_or_default()
    };
    let mut out = Contributions::default();
    for component in &components {
        let studio: &StudioContributions = component.studio();
        let strings = &component.declarations.locale_strings;
        let name = EcoString::from(component.name().as_str());
        let namespace = component.manifest.namespace();
        for item in &studio.status_items {
            let value = crate::stage(world, || {
                let db = world.db();
                let key = folio_core::db::Build::versioned(
                    db,
                    world.project(),
                    build.target,
                    build.variant.clone(),
                    build.version.clone(),
                );
                folio_core::aggregate::aggregate(db, key, namespace.clone(), item.aggregate.clone())
                    .clone()
            })?;
            out.status.push(StatusItem {
                component: name.clone(),
                name: item.name.as_str().into(),
                label: word(strings, &item.label, lang),
                value: value.as_ref().and_then(text),
            });
        }
        for panel in &studio.summary_panels {
            let selector = panel
                .elements
                .iter()
                .map(|e| eco_format!("{namespace}.{e}"))
                .collect::<Vec<_>>()
                .join(", ");
            let rows = match Query::new(world, &selector) {
                Ok(query) => crate::query::run(world, build, &query)?
                    .matches
                    .map(|matches| rows(world, &matches, &panel.columns)),
                Err(_) => None,
            };
            out.panels.push(SummaryPanel {
                component: name.clone(),
                name: panel.name.as_str().into(),
                title: word(strings, &panel.title, lang),
                columns: panel
                    .columns
                    .iter()
                    .map(|c| word(strings, &c.label, lang))
                    .collect(),
                rows,
            });
        }
        for command in &studio.commands {
            out.commands.push(Command {
                component: name.clone(),
                name: command.name.as_str().into(),
                label: word(strings, &command.label, lang),
                action: match &command.action {
                    CommandAction::Insert(entry) => Action::Insert {
                        entry: entry.as_str().into(),
                    },
                    CommandAction::SetField {
                        element,
                        field,
                        value,
                    } => Action::SetField {
                        element: eco_format!("{namespace}.{element}"),
                        field: field.as_str().into(),
                        value: value.clone(),
                    },
                    // A kind of action a later interface adds, which this
                    // compiler cannot run.
                    #[allow(unreachable_patterns)]
                    _ => continue,
                },
            });
        }
        for role in &studio.variant_roles {
            if out.roles.iter().any(|r| r.variant == role.variant.as_str()) {
                continue;
            }
            out.roles.push(VariantRole {
                component: name.clone(),
                variant: role.variant.as_str().into(),
                label: word(strings, &role.label, lang),
                colour: role.hex(),
            });
        }
    }
    Ok(out)
}

/// A value as a status item or a cell shows it.
fn text(value: &folio_component::Value) -> Option<EcoString> {
    use folio_component::Value;
    Some(match value {
        Value::None => return None,
        Value::Int(n) => eco_format!("{n}"),
        Value::Number(n) => number(n.get()),
        Value::Str(s) => s.clone(),
        Value::Bool(b) => eco_format!("{b}"),
        Value::Keyword(k) => k.as_str().into(),
        _ => return None,
    })
}

/// A number as text: whole numbers without a fraction.
fn number(n: f64) -> EcoString {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        eco_format!("{}", n as i64)
    } else {
        eco_format!("{n}")
    }
}

/// A field of a match, as JSON, as a cell shows it.
fn json_text(value: &serde_json::Value) -> Option<EcoString> {
    Some(match value {
        serde_json::Value::Null => return None,
        serde_json::Value::String(s) => s.as_str().into(),
        serde_json::Value::Number(n) => match n.as_f64() {
            Some(f) => number(f),
            None => eco_format!("{n}"),
        },
        serde_json::Value::Bool(b) => eco_format!("{b}"),
        _ => return None,
    })
}

/// The start of a text, its spaces collapsed, at most [`TEXT_CHARS`]
/// characters, with an ellipsis where it is cut.
fn excerpt(text: &str) -> EcoString {
    let words: Vec<&str> = text.split_whitespace().collect();
    let joined = words.join(" ");
    let mut chars = joined.chars();
    let cut: String = chars.by_ref().take(TEXT_CHARS).collect();
    if chars.next().is_some() {
        eco_format!("{}…", cut.trim_end())
    } else {
        cut.into()
    }
}

/// The rows of a panel: each match with its cells and its depth, a match
/// written strictly inside an earlier one's bytes a level deeper (the
/// instances one call makes in a loop share its bytes and stand level),
/// each location's bytes in the source's text, as an editor counts them,
/// rather than in the file on disk, past a byte order mark.
fn rows(
    world: &World,
    matches: &[Match],
    columns: &[folio_component::SummaryColumn],
) -> Vec<SummaryRow> {
    let mut open: Vec<&Location> = Vec::new();
    matches
        .iter()
        .map(|m| {
            let depth = match &m.location {
                Some(at) => {
                    while open.last().is_some_and(|o| {
                        o.id != at.id
                            || at.bytes.start < o.bytes.start
                            || at.bytes.end > o.bytes.end
                            || at.bytes == o.bytes
                    }) {
                        open.pop();
                    }
                    let depth = open.len();
                    open.push(at);
                    depth
                }
                None => 0,
            };
            let cells = columns
                .iter()
                .map(|column| match &column.value {
                    ColumnValue::Number => m.number.as_deref().unwrap_or("").into(),
                    ColumnValue::Field(fields) => fields
                        .iter()
                        .find_map(|f| m.fields.get(f.as_str()).and_then(json_text))
                        .unwrap_or_default(),
                    ColumnValue::Text => excerpt(&m.text),
                    #[allow(unreachable_patterns)]
                    _ => EcoString::new(),
                })
                .collect();
            SummaryRow {
                element: m.element.as_str().into(),
                depth,
                cells,
                location: m.location.clone().map(|mut at| {
                    let start = world.text_start(at.id);
                    at.bytes =
                        at.bytes.start.saturating_sub(start)..at.bytes.end.saturating_sub(start);
                    at
                }),
            }
        })
        .collect()
}
