//! Definitions for a host's Definitions panel (SPEC §12.4, #160): the
//! top-level `#let` bindings of a project's content files
//! (`folio::definitions`), as plain JSON values with byte offsets in the
//! sources' UTF-8 text.
//!
//! - [`Host::definitions`]: `[{ path, name, params, expr, start, end,
//!   exprStart, exprEnd, value, uses }]`, `params` a function's parameters
//!   as written (`null` for a value), `value` what a value evaluates to,
//!   `uses` how many times the content files read the name.
//! - [`Host::definition_edit`]: the change, `{ files: [{ path, range,
//!   text }], label }` as style edits answer, that sets, adds or removes a
//!   definition, which the host makes as an `editSource` operation of its
//!   `Editor` (one undo step). Nothing is changed by the call itself.

use folio::definitions::{self, Change, Definition};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::host::{Host, HostError, HostResult, failed, optional_name};
use crate::style_edit::change_json;

/// A definition as a host sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostDefinition {
    /// The content file.
    pub path: String,
    /// The name it binds.
    pub name: String,
    /// A function's parameters as written; `None` for a value.
    pub params: Option<String>,
    /// The expression or body as written.
    pub expr: String,
    /// The first byte of its binding (its `let`): the key edits name it by.
    pub start: usize,
    /// The byte after its expression.
    pub end: usize,
    /// The first byte of its expression or body.
    pub expr_start: usize,
    /// The byte after it.
    pub expr_end: usize,
    /// What a value evaluates to, as `repr` writes it.
    pub value: Option<String>,
    /// How many times the content files read its name.
    pub uses: usize,
}

fn host_definition(d: Definition) -> HostDefinition {
    HostDefinition {
        path: d.path.into(),
        name: d.name.into(),
        params: d.params.map(Into::into),
        expr: d.expr.into(),
        start: d.range.start,
        end: d.range.end,
        expr_start: d.expr_range.start,
        expr_end: d.expr_range.end,
        value: d.value.map(Into::into),
        uses: d.uses,
    }
}

/// A change to the definitions, as a host gives it.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum HostDefinitionChange {
    /// The definition starting at byte `start` of `path` given new
    /// parameters (`null` for a value) and expression.
    Set {
        /// The content file.
        path: String,
        /// The first byte of its binding.
        start: usize,
        /// A function's parameters.
        #[serde(default)]
        params: Option<String>,
        /// The expression or body.
        expr: String,
    },
    /// A new definition in `path`.
    Add {
        /// The content file.
        path: String,
        /// The name it binds.
        name: String,
        /// A function's parameters.
        #[serde(default)]
        params: Option<String>,
        /// The expression or body.
        expr: String,
    },
    /// The definition starting at byte `start` of `path` taken out.
    Remove {
        /// The content file.
        path: String,
        /// The first byte of its binding.
        start: usize,
    },
}

impl Host {
    /// The project's top-level definitions, the entry file's first, values
    /// as the build of `variant` and `version` evaluates them.
    pub fn definitions(
        &self,
        variant: Option<&str>,
        version: Option<&str>,
    ) -> HostResult<Vec<HostDefinition>> {
        let variant = optional_name(variant, "variant")?;
        let version = optional_name(version, "version")?;
        let found = definitions::definitions(self.world(), variant.as_ref(), version.as_ref())
            .map_err(failed)?;
        Ok(found.into_iter().map(host_definition).collect())
    }

    /// The change that makes a change to the definitions.
    pub fn definition_edit(&self, change: HostDefinitionChange) -> HostResult<Value> {
        let change = match change {
            HostDefinitionChange::Set {
                path,
                start,
                params,
                expr,
            } => Change::Set {
                path: path.into(),
                start,
                params: params.map(Into::into),
                expr: expr.into(),
            },
            HostDefinitionChange::Add {
                path,
                name,
                params,
                expr,
            } => Change::Add {
                path: path.into(),
                name: name.into(),
                params: params.map(Into::into),
                expr: expr.into(),
            },
            HostDefinitionChange::Remove { path, start } => Change::Remove {
                path: path.into(),
                start,
            },
        };
        let change = definitions::edit(self.world(), &change)
            .map_err(|error| HostError(error.to_string()))?;
        Ok(change_json(&change))
    }
}

#[cfg(test)]
mod tests {
    use folio::store::MemoryStore;
    use serde_json::json;

    use super::*;

    const MANIFEST: &str =
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.1.0-alpha.10\"\n";

    const MAIN: &str = "#let g = 9.81\n#let drop(t) = g * t * t / 2\n\nIt falls #drop(2) m.\n";

    fn host() -> Host {
        let mut store = MemoryStore::from_files([
            ("folio.toml".to_owned(), MANIFEST.as_bytes().to_vec()),
            ("main.fol".to_owned(), MAIN.as_bytes().to_vec()),
        ]);
        crate::store::open(&mut store).unwrap()
    }

    #[test]
    fn definitions_are_listed_and_set() {
        let mut host = host();
        let found = host.definitions(None, None).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].value.as_deref(), Some("9.81"));
        assert_eq!(found[0].uses, 1);
        assert_eq!(found[1].params.as_deref(), Some("t"));
        let change: HostDefinitionChange = serde_json::from_value(json!({
            "kind": "set", "path": "main.fol", "start": found[0].start, "expr": "9.8"
        }))
        .unwrap();
        let change = host.definition_edit(change).unwrap();
        let file = &change["files"][0];
        let (start, end) = (
            file["range"]["start"].as_u64().unwrap() as usize,
            file["range"]["end"].as_u64().unwrap() as usize,
        );
        let mut text = MAIN.to_owned();
        text.replace_range(start..end, file["text"].as_str().unwrap());
        host.set_source("main.fol", &text).unwrap();
        assert_eq!(
            host.definitions(None, None).unwrap()[0].value.as_deref(),
            Some("9.8")
        );
        let refused = host.definition_edit(HostDefinitionChange::Add {
            path: "main.fol".into(),
            name: "g".into(),
            params: None,
            expr: "1".into(),
        });
        assert!(
            refused
                .unwrap_err()
                .0
                .contains("bound in this file or read in the project already")
        );
        assert!(
            serde_json::from_value::<HostDefinitionChange>(json!({
                "kind": "remove", "path": "main.fol", "start": 0, "extra": 1
            }))
            .is_err()
        );
    }
}
