//! What an editor needs for the accessibility and export of the page view
//! (SPEC §12.4, "Accessibility and platforms", #158), as plain JSON values:
//!
//! - [`Host::page_mirror`]: the accessible mirror of a page
//!   (`folio::mirror`), the nodes of the document's semantic tree that
//!   hold what it shows, in reading order, for a host to give screen
//!   readers as a document: `[{ role, level, kind, text, children }]`.
//! - [`Host::output_path`]: the file a build writes, relative to the
//!   project, as `[output] path` names it (SPEC §6.4), so that a host
//!   writes the outputs it builds where the command line would.

use folio::mirror::{ListKind, MirrorNode, MirrorRole, formula_speech, page_mirror};

use serde_json::{Value, json};

use crate::host::{Host, HostError, HostResult, failed};

impl Host {
    /// The accessible mirror of page `page` (from 0) of a build that lays
    /// out pages (PDF or live): each node `{ role, level, kind, text,
    /// children, place }`, `place` `{ path, start, end }` where its element
    /// is written (API 0.2.22) or `null`, `level` a heading's (1 to 6) and `kind` a list's
    /// (`bulleted`, `numbered` or `terms`), else `null`. `null` where the
    /// page does not exist or the build lays nothing out.
    pub fn page_mirror(
        &self,
        target: &str,
        variant: Option<&str>,
        version: Option<&str>,
        page: u32,
    ) -> HostResult<Value> {
        let key = Host::build_key(variant, target, version)?;
        let nodes = page_mirror(self.world(), &key, page as usize).map_err(failed)?;
        Ok(nodes.map_or(Value::Null, |nodes| {
            Value::Array(nodes.iter().map(node).collect())
        }))
    }

    /// What a screen reader says of the formula written around byte `at`
    /// of the file `path`, as a build shows it (`folio::mirror::
    /// formula_speech`, API 0.2.26): its speech in words, or `None` where
    /// the build shows no formula there.
    pub fn formula_speech(
        &self,
        target: &str,
        variant: Option<&str>,
        version: Option<&str>,
        path: &str,
        at: u32,
    ) -> HostResult<Option<String>> {
        let key = Host::build_key(variant, target, version)?;
        formula_speech(self.world(), &key, path, at as usize).map_err(failed)
    }

    /// The path, relative to the project, of the file a declared build
    /// writes, or `None` where its target writes none (live) or, in a
    /// project with versions, the build has no version. An error for a
    /// build the manifest does not declare.
    pub fn output_path(
        &self,
        target: &str,
        variant: Option<&str>,
        version: Option<&str>,
    ) -> HostResult<Option<String>> {
        let key = Host::build_key(variant, target, version)?;
        if !self.world().versioned_builds().contains(&key) {
            return Err(HostError(format!(
                "the project declares no {} build{}{}",
                key.target.as_str(),
                key.variant
                    .as_ref()
                    .map_or(String::new(), |v| format!(" of variant `{v}`")),
                key.version
                    .as_ref()
                    .map_or(String::new(), |v| format!(" in version `{v}`")),
            )));
        }
        let manifest = self.world().manifest();
        Ok(manifest
            .versioned_output_path(key.variant.as_ref(), key.version.as_ref(), key.target)
            .filter(|_| key.version.is_some() || manifest.project.versions.is_empty())
            .map(|path| path.to_string()))
    }
}

impl Host {
    /// Whether every build of the project runs the leak check when it is
    /// compiled (SPEC §6.4, [`folio::checks_leaks_by_default`]): `[leaks]
    /// check`, a numbering group of two or more variants, strict mode or a
    /// CI build. Where it does, a build that leaks has `leak` errors and
    /// writes nothing; where it does not, a compiled build was not checked.
    pub fn checks_leaks(&self) -> bool {
        folio::checks_leaks_by_default(self.world())
    }
}

fn node(node: &MirrorNode) -> Value {
    let level = match node.role {
        MirrorRole::Heading(level) => Some(level),
        _ => None,
    };
    let kind = match node.role {
        MirrorRole::List(ListKind::Bulleted) => Some("bulleted"),
        MirrorRole::List(ListKind::Numbered) => Some("numbered"),
        MirrorRole::List(ListKind::Terms) => Some("terms"),
        _ => None,
    };
    json!({
        "role": node.role.name(),
        "level": level,
        "kind": kind,
        "text": node.text,
        "children": node.children.iter().map(self::node).collect::<Vec<_>>(),
        "place": node.place.as_ref().map(|(path, range)| json!({
            "path": path.as_str(),
            "start": range.start,
            "end": range.end,
        })),
    })
}
