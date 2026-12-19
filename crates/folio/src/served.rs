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
//! a project moves to another version, which pages, slides or documents of
//! which builds change, in every version of a shuffled paper; and
//! [`crate::loader::lock_components`] locks a served package in
//! `folio.lock` as it locks one by path.

use std::collections::{BTreeMap, BTreeSet};

use folio_core::package::served_root;
use folio_core::project::ComponentName;

use crate::{BuildKey, Name, Pages, Target, World, WorldError};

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
    world.set_served_root(&root, hash_under(world, &root));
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

/// The hash of the world's files under `root`, or `None` where it has none.
pub(crate) fn hash_under(world: &World, root: &str) -> Option<String> {
    let files: Vec<(String, Vec<u8>)> = world
        .paths_under(root)
        .into_iter()
        .filter_map(|path| {
            let bytes = match world.source(&path) {
                Some(source) => source.text().as_bytes().to_vec(),
                None => world.file(&path)?.to_vec(),
            };
            Some((path, bytes))
        })
        .collect();
    (!files.is_empty())
        .then(|| crate::portable::files_hash(files.iter().map(|(p, b)| (p.as_str(), b.as_slice()))))
}

/// What a build's [`PageChanges`] count: its PDF pages, its PowerPoint
/// slides, or a Word document as a whole, which Word paginates itself.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
#[non_exhaustive]
pub enum Unit {
    /// Pages of Folio's layout, by number from 1.
    Page,
    /// Slides of a PowerPoint deck, by number from 1.
    Slide,
    /// The whole document: `changed` is `[1]` when anything in it changes.
    Document,
}

/// The pages of one build that a package update changes.
#[derive(Debug, Clone, Eq, PartialEq)]
#[non_exhaustive]
pub struct PageChanges {
    /// The variant, or `None` for a project without variants.
    pub variant: Option<Name>,
    /// The version of a shuffled paper, or `None` for a project without
    /// versions.
    pub version: Option<Name>,
    /// The target whose pages these are.
    pub target: Target,
    /// What `changed`, `before` and `after` count.
    pub unit: Unit,
    /// The pages (or slides) that show something else, by number from 1,
    /// pages the build gains among them.
    pub changed: Vec<usize>,
    /// How many pages the build has before the update.
    pub before: usize,
    /// How many after.
    pub after: usize,
    /// For a Word or PowerPoint build, the parts of its package that
    /// differ (`word/styles.xml`, `ppt/slides/slide3.xml`), in name order,
    /// parts it gains or loses among them; empty for PDF.
    pub parts: Vec<String>,
}

/// What one build looks like, to compare before and after an update.
enum Look {
    /// The PDF pages, or `None` where they cannot be laid out.
    Pages(Option<Box<Pages>>),
    /// The parts of a Word or PowerPoint package by name, or `None` where
    /// it cannot be built.
    Package(Option<BTreeMap<String, Vec<u8>>>),
}

/// How a build looks now: its pages in PDF, its package's parts in DOCX
/// and PPTX.
fn look(world: &World, build: &BuildKey) -> Look {
    let (variant, version) = (build.variant.as_ref(), build.version.as_ref());
    match build.target {
        Target::Docx | Target::Pptx => Look::Package(
            crate::compile_versioned(world, build.target, variant, version)
                .ok()
                // A query that panicked in a long-lived world answers with
                // the last output it kept, which is not this one.
                .filter(|compiled| {
                    !compiled
                        .diagnostics
                        .iter()
                        .any(|d| d.code.as_deref() == Some("internal-error"))
                })
                .and_then(|compiled| compiled.output)
                .and_then(|bytes| parts(&bytes)),
        ),
        _ => Look::Pages(
            crate::pages_versioned(world, build.target, variant, version)
                .ok()
                .flatten()
                .map(Box::new),
        ),
    }
}

/// The parts of a zip package by name.
fn parts(bytes: &[u8]) -> Option<BTreeMap<String, Vec<u8>>> {
    use std::io::Read;
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).ok()?;
    let mut out = BTreeMap::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).ok()?;
        let mut data = Vec::new();
        entry.read_to_end(&mut data).ok()?;
        out.insert(entry.name().ok()?.into_owned(), data);
    }
    Some(out)
}

/// The slide parts of a PowerPoint package in slide order: the writer
/// names them `ppt/slides/slide1.xml` on.
fn slides(parts: &BTreeMap<String, Vec<u8>>) -> Vec<&str> {
    let mut slides: Vec<(usize, &str)> = parts
        .keys()
        .filter_map(|name| {
            let n = name
                .strip_prefix("ppt/slides/slide")?
                .strip_suffix(".xml")?
                .parse()
                .ok()?;
            Some((n, name.as_str()))
        })
        .collect();
    slides.sort();
    slides.into_iter().map(|(_, name)| name).collect()
}

/// The part a relationship of `part` targets: its `Target` resolved
/// against the part's directory.
fn resolve(part: &str, target: &str) -> String {
    if let Some(absolute) = target.strip_prefix('/') {
        return absolute.to_owned();
    }
    let mut out: Vec<&str> = part.split('/').collect();
    out.pop();
    for segment in target.split('/') {
        match segment {
            ".." => {
                out.pop();
            }
            "." | "" => {}
            other => out.push(other),
        }
    }
    out.join("/")
}

/// The parts a part reaches through its relationships, itself and its
/// relationships part among them: what a slide shows is in them.
fn reached(parts: &BTreeMap<String, Vec<u8>>, part: &str) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut todo = vec![part.to_owned()];
    while let Some(part) = todo.pop() {
        if !seen.insert(part.clone()) {
            continue;
        }
        let (dir, file) = part.rsplit_once('/').unwrap_or(("", part.as_str()));
        let rels = if dir.is_empty() {
            format!("_rels/{file}.rels")
        } else {
            format!("{dir}/_rels/{file}.rels")
        };
        let Some(xml) = parts.get(&rels) else {
            continue;
        };
        seen.insert(rels.clone());
        let xml = String::from_utf8_lossy(xml);
        for relationship in xml.split("<Relationship ").skip(1) {
            let attribute = |name: &str| {
                let start = relationship.find(&format!("{name}=\""))? + name.len() + 2;
                let len = relationship[start..].find('"')?;
                Some(&relationship[start..start + len])
            };
            if attribute("TargetMode") == Some("External") {
                continue;
            }
            if let Some(target) = attribute("Target") {
                todo.push(resolve(&part, target));
            }
        }
    }
    seen
}

/// Which pages of which builds change if the host serves `files` for the
/// package `name` in place of what it serves now: every build the
/// manifest declares, in every version of a shuffled paper
/// ([`World::versioned_builds`]), laid out or built before and after. PDF
/// builds compare their pages' content hashes ([`Pages::changed`]); a
/// PowerPoint build lists the slides whose parts, or any part they reach
/// through their relationships (layouts, masters, themes, pictures,
/// notes), differ, and every slide where the slide size does; a Word build, which Word paginates itself, lists the
/// document as one unit when any part differs. Office builds also list the
/// parts that differ. The live target, which shows the PDF build's pages,
/// is left out. The builds are made in a world of their own
/// ([`World::detached`]), so the world, its caches, the outputs a
/// long-lived world keeps and the decks made on it are left as they were.
/// Builds that do not change are left out; a build that cannot be made
/// before or after is listed with every page it has as changed.
pub fn update_report(
    world: &World,
    name: &str,
    files: Vec<(String, Vec<u8>)>,
) -> Result<Vec<PageChanges>, WorldError> {
    let builds: Vec<BuildKey> = world
        .versioned_builds()
        .into_iter()
        .filter(|b| b.target != Target::Live)
        .collect();
    let looks = |world: &World| -> Vec<Look> { builds.iter().map(|b| look(world, b)).collect() };
    let mut report = world.detached();
    let before = looks(&report);
    serve(&mut report, name, files)?;
    let after = looks(&report);
    drop(report);

    let mut out = Vec::new();
    for ((build, before), after) in builds.into_iter().zip(before).zip(after) {
        let mut changes = PageChanges {
            variant: build.variant,
            version: build.version,
            target: build.target,
            unit: Unit::Page,
            changed: Vec::new(),
            before: 0,
            after: 0,
            parts: Vec::new(),
        };
        match (before, after) {
            (Look::Pages(before), Look::Pages(after)) => {
                let count = |p: &Option<Box<Pages>>| p.as_ref().map_or(0, |p| p.pages.len());
                changes.before = count(&before);
                changes.after = count(&after);
                changes.changed = match (&before, &after) {
                    (Some(b), Some(a)) => a.changed(b).into_iter().map(|i| i + 1).collect(),
                    _ => (1..=changes.before.max(changes.after)).collect(),
                };
            }
            (Look::Package(before), Look::Package(after)) => {
                package_changes(&mut changes, before.as_ref(), after.as_ref());
            }
            _ => unreachable!("a build looks the same way before and after"),
        }
        if changes.changed.is_empty() && changes.before == changes.after && changes.parts.is_empty()
        {
            continue;
        }
        out.push(changes);
    }
    Ok(out)
}

/// The changes of a Word or PowerPoint build, from its package's parts
/// before and after.
fn package_changes(
    changes: &mut PageChanges,
    before: Option<&BTreeMap<String, Vec<u8>>>,
    after: Option<&BTreeMap<String, Vec<u8>>>,
) {
    let empty = BTreeMap::new();
    let (b, a) = (before.unwrap_or(&empty), after.unwrap_or(&empty));
    let differ: BTreeSet<String> = b
        .keys()
        .chain(a.keys())
        .filter(|name| b.get(*name) != a.get(*name))
        .cloned()
        .collect();
    changes.parts = differ.iter().cloned().collect();
    let failed = before.is_none() || after.is_none();
    if changes.target == Target::Pptx {
        changes.unit = Unit::Slide;
        let (sb, sa) = (slides(b), slides(a));
        // The presentation part holds the slide size, which every slide is
        // drawn at. Its slide and section lists, and the embedded fonts,
        // which are subsets of the text, change with the slides that
        // change them.
        let size = |parts: &BTreeMap<String, Vec<u8>>| {
            let xml = String::from_utf8_lossy(parts.get("ppt/presentation.xml")?);
            let start = xml.find("<p:sldSz")?;
            let len = xml[start..].find("/>")?;
            Some(xml[start..start + len].to_owned())
        };
        let deck = size(b) != size(a);
        changes.before = sb.len();
        changes.after = sa.len();
        changes.changed = if failed {
            (1..=sb.len().max(sa.len())).collect()
        } else {
            (0..sa.len())
                .filter(|&i| {
                    let mut reach = reached(a, sa[i]);
                    if let Some(old) = sb.get(i) {
                        reach.extend(reached(b, old));
                    }
                    deck || sb.get(i) != Some(&sa[i]) || reach.iter().any(|p| differ.contains(p))
                })
                .map(|i| i + 1)
                .collect()
        };
    } else {
        changes.unit = Unit::Document;
        changes.before = usize::from(before.is_some());
        changes.after = usize::from(after.is_some());
        if failed || !differ.is_empty() {
            changes.changed = vec![1];
        }
    }
}
