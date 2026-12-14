//! Packages a host serves (SPEC §3.2, #1387): a package component, such as
//! a course's house style, kept in the host's own storage rather than in a
//! directory beside the project.
//!
//! The project declares the package by version (`"@school/house" = {
//! version = "1.2" }`) and the host puts its files in the world under the
//! package's served root ([`folio_core::package::served_root`]:
//! `@school/house`), where a package declared by a path outside the
//! project has its files too. The core reads it from there as it reads any
//! package, checks its version against the one the project asks for, and
//! checks it against `folio.lock` by version and the hash of its files, as
//! today. [`serve`] sets a package's files; [`update_report`] tells, before
//! a project moves to another version, which pages of which builds change.

use std::collections::BTreeSet;

use folio_core::package::served_root;
use folio_core::project::ComponentName;

use crate::{Name, Pages, Target, World, WorldError};

/// The world's root for the files of the package `name`, or `None` for a
/// name that is not a package's.
pub fn root(name: &str) -> Option<String> {
    let name = ComponentName::new(name)?;
    served_root(&name).map(|root| root.as_str().to_owned())
}

/// Sets the files of the package `name` that the host serves, by their
/// paths in the package (`folio-package.toml`, `lib.fol`, `style.fsty`),
/// in place of those it served before: files the new set lacks are
/// removed. Returns the world paths whose contents changed.
pub fn serve(
    world: &mut World,
    name: &str,
    files: impl IntoIterator<Item = (String, Vec<u8>)>,
) -> Result<BTreeSet<String>, WorldError> {
    let root = root(name).ok_or_else(|| WorldError::InvalidPath(name.into()))?;
    // Every file is checked before the world changes, so a set that
    // cannot be served leaves the world as it was.
    let mut checked = Vec::new();
    for (path, bytes) in files {
        let path = format!("{root}/{path}");
        if crate::ProjectPath::new(&path).is_none() {
            return Err(WorldError::InvalidPath(path.into()));
        }
        let content = if crate::loader::is_source(&path) {
            Ok(String::from_utf8(bytes)
                .map_err(|_| WorldError::InvalidPath(path.as_str().into()))?)
        } else {
            Err(bytes)
        };
        checked.push((path, content));
    }
    let mut changed = BTreeSet::new();
    let mut kept = BTreeSet::new();
    for (path, content) in checked {
        kept.insert(path.clone());
        match content {
            Ok(text) => {
                if world.source(&path).is_some_and(|s| s.text() == text) {
                    continue;
                }
                world.set_source(&path, &text)?;
            }
            Err(bytes) => {
                if world.file(&path).is_some_and(|b| *b == *bytes) {
                    continue;
                }
                world.set_file(&path, bytes)?;
            }
        }
        changed.insert(path);
    }
    for path in world.paths_under(&root) {
        if !kept.contains(&path) && crate::loader::remove(world, &path) {
            changed.insert(path);
        }
    }
    Ok(changed)
}

/// The files the host serves for the package `name`, by their paths in the
/// package.
pub fn served(world: &World, name: &str) -> Vec<(String, Vec<u8>)> {
    let Some(root) = root(name) else {
        return Vec::new();
    };
    let prefix = format!("{root}/");
    world
        .paths_under(&root)
        .into_iter()
        .filter_map(|path| {
            let rel = path.strip_prefix(&prefix)?.to_owned();
            let bytes = match world.source(&path) {
                Some(source) => source.text().as_bytes().to_vec(),
                None => world.file(&path)?.to_vec(),
            };
            Some((rel, bytes))
        })
        .collect()
}

/// The pages of one build that a package update changes.
#[derive(Debug, Clone, Eq, PartialEq)]
#[non_exhaustive]
pub struct PageChanges {
    /// The variant, or `None` for a project without variants.
    pub variant: Option<Name>,
    /// The target whose pages these are.
    pub target: Target,
    /// The pages that show something else, by number from 1, pages the
    /// build gains among them.
    pub changed: Vec<usize>,
    /// How many pages the build has before the update.
    pub before: usize,
    /// How many after.
    pub after: usize,
}

/// Which pages of which builds change if the host serves `files` for the
/// package `name` in place of what it serves now, by the pages' content
/// hashes ([`Pages::changed`]): every variant's PDF pages, laid out before
/// and after. The world is left serving what it served before. Builds whose
/// pages do not change are left out; a build that cannot be laid out
/// before or after is listed with every page it has as changed.
pub fn update_report(
    world: &mut World,
    name: &str,
    files: Vec<(String, Vec<u8>)>,
) -> Result<Vec<PageChanges>, WorldError> {
    let variants: Vec<Option<Name>> = {
        let mut seen = Vec::new();
        for (variant, target) in world.builds() {
            if target == Target::Pdf && !seen.contains(&variant) {
                seen.push(variant);
            }
        }
        seen
    };
    let pages = |world: &World| -> Vec<Option<Pages>> {
        variants
            .iter()
            .map(|variant| {
                crate::pages(world, Target::Pdf, variant.as_ref())
                    .ok()
                    .flatten()
            })
            .collect()
    };
    let before = pages(world);
    let current = served(world, name);
    serve(world, name, files)?;
    let after = pages(world);
    // What was served before was served, so it serves again.
    serve(world, name, current)?;

    let mut out = Vec::new();
    for ((variant, before), after) in variants.into_iter().zip(before).zip(after) {
        let count = |p: &Option<Pages>| p.as_ref().map_or(0, |p| p.pages.len());
        let changed: Vec<usize> = match (&before, &after) {
            (Some(b), Some(a)) => a.changed(b).into_iter().map(|i| i + 1).collect(),
            _ => (1..=count(&before).max(count(&after))).collect(),
        };
        if changed.is_empty() && count(&before) == count(&after) {
            continue;
        }
        out.push(PageChanges {
            variant,
            target: Target::Pdf,
            changed,
            before: count(&before),
            after: count(&after),
        });
    }
    Ok(out)
}
