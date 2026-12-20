//! The project templates (SPEC §12.1, §12.4): `folio new` writes one into a
//! folder, and an editor such as Folio Studio starts a project from one.
//!
//! The core's own are `notes` (decision recorded: D-74-2 = A) and `slides`,
//! a lesson's slides as step pages and a PowerPoint deck, with its handout
//! as a PDF and a Word document. Components offer more through the
//! project-template extension point (SPEC §3.2, D-1564-1): the exam
//! component offers `exam`, a question paper with its mark scheme. A list
//! of templates is the core's, then each registered component's in the
//! order the components were registered. Templates use only bundled fonts
//! and first-party components, so they need no `folio.lock` and build
//! without a network. Each manifest pins this compiler
//! ([`crate::VERSION`]).
//!
//! A package offers templates too (SPEC §3.4, #1562), which
//! [`package_templates`] reads from the package's directory on disk: a
//! project made from one declares the package by its path, which
//! [`Template::files_at`] writes in as the package's directory seen from
//! the new project. A first-party component the compiler carries as a
//! package ([`crate::bundled`]) offers its templates in the list
//! [`templates`] gives, after the components', read from the files the
//! compiler carries ([`bundled_templates`], D-1588-3).

use std::path::{Component, Path, PathBuf};

use ecow::{EcoString, eco_format};
use folio_component::{COMPILER_PLACEHOLDER, ComponentName, Registry};
use folio_core::project::{PACKAGE_MANIFEST, PackageManifest};

use crate::bundled::BundledPackage;

/// What a package template's manifest writes for the package's directory,
/// seen from the new project: `path = "{package}"`.
pub const PACKAGE_PLACEHOLDER: &str = "{package}";

/// The most files a package template may have.
const MAX_FILES: usize = 256;

/// The most bytes a package template's files may hold together.
const MAX_BYTES: u64 = 16 * 1024 * 1024;

/// A project template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    /// Its name, as `folio new` takes it.
    pub name: EcoString,
    /// What it makes, in a few words: "a question paper and its mark scheme".
    pub what: EcoString,
    /// The component that offers it, or `None` for the core's own.
    pub component: Option<ComponentName>,
    /// Its files, each a path in the project, `/` between parts, and its
    /// text, in which `{compiler}` stands for the compiler version the
    /// manifest pins; [`Template::files`] writes it in.
    raw: Vec<(EcoString, EcoString)>,
    /// The directory of the package that offers it, for a package's
    /// template, whose manifest names it as `{package}`.
    package: Option<PathBuf>,
}

impl Template {
    /// Its files, each a path in the project and its text, the manifest
    /// first, pinned to this compiler.
    pub fn files(&self) -> Vec<(EcoString, String)> {
        self.raw
            .iter()
            .enumerate()
            .map(|(i, (path, text))| {
                // Only the manifest has placeholders; the other files are
                // written as they are.
                let text = if i == 0 {
                    text.replace(COMPILER_PLACEHOLDER, crate::VERSION)
                        .to_string()
                } else {
                    text.to_string()
                };
                (path.clone(), text)
            })
            .collect()
    }

    /// The directory of the package that offers it, for a package's
    /// template.
    pub fn package(&self) -> Option<&Path> {
        self.package.as_deref()
    }

    /// Its files as [`Template::files`] gives them, for a project made in
    /// the directory `project`: a package's template's manifest naming the
    /// package's directory as seen from there. An error where it cannot:
    /// a project inside the package, or one on another drive.
    pub fn files_at(&self, project: &Path) -> Result<Vec<(EcoString, String)>, EcoString> {
        let mut files = self.files();
        if let Some(package) = &self.package {
            let path = relative_path(project, package)?;
            if let Some((_, manifest)) = files.first_mut() {
                *manifest = manifest.replace(PACKAGE_PLACEHOLDER, &path);
            }
        }
        Ok(files)
    }
}

/// A template of the core's own: its name, what it makes, and its files,
/// each a path and its text.
type CoreTemplate = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

/// The core's own templates, in the order a list shows them.
const CORE: &[CoreTemplate] = &[
    (
        "notes",
        "notes",
        &[
            ("folio.toml", include_str!("../templates/notes/folio.toml")),
            ("main.fol", include_str!("../templates/notes/main.fol")),
            (
                "styles/notes.fsty",
                include_str!("../templates/notes/styles/notes.fsty"),
            ),
        ],
    ),
    (
        "slides",
        "a lesson's slides",
        &[
            ("folio.toml", include_str!("../templates/slides/folio.toml")),
            ("main.fol", include_str!("../templates/slides/main.fol")),
            (
                "styles/deck.fsty",
                include_str!("../templates/slides/styles/deck.fsty"),
            ),
            (
                "styles/handout.fsty",
                include_str!("../templates/slides/styles/handout.fsty"),
            ),
        ],
    ),
];

/// Every template the core, `registry`'s components and the compiler's
/// bundled packages ([`crate::bundled::PACKAGES`]) offer: the core's
/// first, then each component's in the order the registry holds them,
/// then each bundled package's ([`templates_with`]).
pub fn templates(registry: &Registry) -> Vec<Template> {
    templates_with(registry, crate::bundled::PACKAGES)
}

/// [`templates`] with the bundled packages `bundled` (SPEC §3.4,
/// D-1588-1): the core's and the components' first, in the order the
/// registry holds them, which checks that no two have a name (SPEC §3.2),
/// then each bundled package's in the order of `bundled`
/// ([`bundled_templates`]). A bundled package for which a native
/// component of its name stands offers none (D-1588-1). A bundled
/// package's template named as one listed before it is left out, as is
/// one its package does not declare well, the package's others still
/// listed; the compiler's tests rule both out for its own packages.
pub fn templates_with(registry: &Registry, bundled: &[BundledPackage]) -> Vec<Template> {
    let core = CORE.iter().map(|(name, what, files)| Template {
        name: (*name).into(),
        what: (*what).into(),
        component: None,
        package: None,
        raw: files
            .iter()
            .map(|(path, text)| ((*path).into(), (*text).into()))
            .collect(),
    });
    let components = registry.components().flat_map(|component| {
        component
            .declarations
            .project_templates
            .iter()
            .map(|template| Template {
                name: template.name.as_str().into(),
                what: template.what.clone(),
                component: Some(component.manifest.name.clone()),
                raw: template.files.iter().cloned().collect(),
                package: None,
            })
    });
    let mut out: Vec<Template> = core.chain(components).collect();
    for package in bundled {
        // A native component of the same name stands for the package
        // (D-1588-1), so its templates are the native one's.
        if registry
            .components()
            .any(|c| c.manifest.name.as_str() == package.name)
        {
            continue;
        }
        for template in bundled_parts(package).0 {
            if out.iter().all(|t| t.name != template.name) {
                out.push(template);
            }
        }
    }
    out
}

/// The templates of a bundled package (SPEC §3.4, D-1588-1), read from its
/// manifest and the files it carries under each template's `dir`, as
/// [`package_templates`] reads a package's directory: the manifest first,
/// then the rest by path, hidden files, `folio.lock` and `out` left out.
/// A project made from one declares the component as any first-party one,
/// `exam = {}`, so its `folio.toml` must hold that line and pin the
/// compiler as `compiler = "{compiler}"`. Every problem found is an
/// error, which names the template.
pub fn bundled_templates(package: &BundledPackage) -> Result<Vec<Template>, Vec<EcoString>> {
    match bundled_parts(package) {
        (templates, errors) if errors.is_empty() => Ok(templates),
        (_, errors) => Err(errors),
    }
}

/// The well-formed templates of a bundled package and the errors in the
/// others ([`bundled_templates`]).
fn bundled_parts(package: &BundledPackage) -> (Vec<Template>, Vec<EcoString>) {
    read_bundled(package).unwrap_or_else(|errors| (Vec::new(), errors))
}

/// [`bundled_parts`], or the errors that leave the package no templates.
#[allow(clippy::type_complexity)]
fn read_bundled(
    package: &BundledPackage,
) -> Result<(Vec<Template>, Vec<EcoString>), Vec<EcoString>> {
    let name = package.name;
    let manifest = package
        .files
        .iter()
        .find(|(path, _)| *path == PACKAGE_MANIFEST)
        .and_then(|(_, bytes)| std::str::from_utf8(bytes).ok())
        .ok_or_else(|| vec![eco_format!("the bundled package `{name}` has no manifest")])?;
    let manifest =
        PackageManifest::parse(manifest, folio_syntax::FileId::DETACHED).map_err(|errors| {
            errors
                .into_iter()
                .map(|e| eco_format!("@{name}/{PACKAGE_MANIFEST}: {}", e.message))
                .collect::<Vec<_>>()
        })?;
    let component = ComponentName::new(name)
        .ok_or_else(|| vec![eco_format!("`{name}` is not a component's name")])?;
    let mut out = Vec::new();
    let mut errors = Vec::new();
    for decl in &manifest.templates {
        let template = decl.name.v.as_str();
        let at = |message: EcoString| {
            eco_format!("@{name}/{PACKAGE_MANIFEST}: template `{template}`: {message}")
        };
        let before = errors.len();
        let dir = decl.dir.v.as_str().trim_end_matches('/');
        let mut files: Vec<(EcoString, EcoString)> = Vec::new();
        for (path, bytes) in package.files {
            let Some(relative) = path.strip_prefix(dir).and_then(|p| p.strip_prefix('/')) else {
                continue;
            };
            let hidden = relative.split('/').any(|part| part.starts_with('.'));
            let top = relative.split('/').next().unwrap_or_default();
            if hidden || relative == "folio.lock" || top == "out" {
                continue;
            }
            match std::str::from_utf8(bytes) {
                Ok(text) => files.push((relative.into(), text.into())),
                Err(_) => errors.push(at(eco_format!("`{path}` is not a text file in UTF-8"))),
            }
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let Some(first) = files.iter().position(|(path, _)| path == "folio.toml") else {
            errors.push(at(eco_format!("`{dir}` has no `folio.toml`")));
            continue;
        };
        let manifest_file = files.remove(first);
        files.insert(0, manifest_file);
        let text = &files[0].1;
        if !text.contains(&*eco_format!("compiler = \"{COMPILER_PLACEHOLDER}\"")) {
            errors.push(at(eco_format!(
                "its `folio.toml` does not pin the compiler as `compiler = \"{COMPILER_PLACEHOLDER}\"`"
            )));
        }
        if !text
            .lines()
            .any(|line| line.trim() == format!("{name} = {{}}"))
        {
            errors.push(at(eco_format!(
                "its `folio.toml` does not declare the component as `{name} = {{}}`"
            )));
        }
        if errors.len() == before {
            out.push(Template {
                name: template.into(),
                what: decl.what.v.clone(),
                component: Some(component.clone()),
                raw: files,
                package: None,
            });
        }
    }
    Ok((out, errors))
}

/// The template of a name among those [`templates`] lists.
pub fn template(registry: &Registry, name: &str) -> Option<Template> {
    templates(registry).into_iter().find(|t| t.name == name)
}

/// The templates of the package in the directory `dir` (SPEC §3.4,
/// #1562), read from its manifest and the directories it names: each
/// template's files, the manifest first, then the rest by path. A
/// template's directory holds a `folio.toml` that pins the compiler as
/// `compiler = "{compiler}"` and declares the package by `path =
/// "{package}"`, and only text files, at most 256 of them; its
/// name may not be one of `registry`'s templates. Every problem found is
/// an error, which names the file it is in.
pub fn package_templates(registry: &Registry, dir: &Path) -> Result<Vec<Template>, Vec<EcoString>> {
    let manifest_path = dir.join(PACKAGE_MANIFEST);
    let text = std::fs::read_to_string(&manifest_path).map_err(|error| {
        vec![eco_format!(
            "cannot read `{}`: {error}",
            manifest_path.display()
        )]
    })?;
    let manifest =
        PackageManifest::parse(&text, folio_syntax::FileId::DETACHED).map_err(|errors| {
            errors
                .into_iter()
                .map(|e| eco_format!("{}: {}", manifest_path.display(), e.message))
                .collect::<Vec<_>>()
        })?;
    let package = std::fs::canonicalize(dir)
        .map_err(|error| vec![eco_format!("cannot read `{}`: {error}", dir.display())])?;
    let taken: Vec<EcoString> = templates(registry).into_iter().map(|t| t.name).collect();
    let mut out = Vec::new();
    let mut errors = Vec::new();
    for decl in &manifest.templates {
        let name = decl.name.v.as_str();
        let at = |message: EcoString| {
            eco_format!("{}: template `{name}`: {message}", manifest_path.display())
        };
        if taken.iter().any(|t| t == name) {
            errors.push(at(eco_format!("a template is already named `{name}`")));
            continue;
        }
        // The directory itself, through any link on the way, must be in
        // the package.
        let root = match std::fs::canonicalize(package.join(decl.dir.v.as_str())) {
            Ok(root) if root.starts_with(&package) && root.is_dir() => root,
            Ok(_) => {
                errors.push(at(eco_format!(
                    "`{}` is not a directory of the package",
                    decl.dir.v.as_str()
                )));
                continue;
            }
            Err(error) => {
                errors.push(at(eco_format!(
                    "cannot read `{}`: {error}",
                    decl.dir.v.as_str()
                )));
                continue;
            }
        };
        let mut files = Vec::new();
        let mut bytes = 0;
        if let Err(error) = read_dir(&root, &root, &mut files, &mut bytes) {
            errors.push(at(error));
            continue;
        }
        let Some(first) = files.iter().position(|(path, _)| path == "folio.toml") else {
            errors.push(at(eco_format!(
                "`{}` has no `folio.toml`",
                decl.dir.v.as_str()
            )));
            continue;
        };
        let manifest_file = files.remove(first);
        files.insert(0, manifest_file);
        let text = &files[0].1;
        if !text.contains(&*eco_format!("compiler = \"{COMPILER_PLACEHOLDER}\"")) {
            errors.push(at(eco_format!(
                "its `folio.toml` does not pin the compiler as `compiler = \"{COMPILER_PLACEHOLDER}\"`"
            )));
        }
        if !text.contains(&*eco_format!("path = \"{PACKAGE_PLACEHOLDER}\"")) {
            errors.push(at(eco_format!(
                "its `folio.toml` does not declare the package as `\"{}\" = {{ path = \"{PACKAGE_PLACEHOLDER}\" }}`",
                manifest.name.v
            )));
        }
        out.push(Template {
            name: name.into(),
            what: decl.what.v.clone(),
            component: Some(manifest.name.v.clone()),
            raw: files,
            package: Some(package.clone()),
        });
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors)
    }
}

/// Reads the files under `dir`, each by its path from `root`, `/` between
/// parts, sorted by path; links are not followed. Hidden files and
/// folders (their names start with `.`), `folio.lock` and the folder
/// `out`, where builds of the template write by default, are left out.
fn read_dir(
    root: &Path,
    dir: &Path,
    files: &mut Vec<(EcoString, EcoString)>,
    bytes: &mut u64,
) -> Result<(), EcoString> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(|error| eco_format!("cannot read `{}`: {error}", dir.display()))?
        .collect::<Result<_, _>>()
        .map_err(|error| eco_format!("cannot read `{}`: {error}", dir.display()))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let top = dir == root;
        if name.starts_with('.') || (top && (name == "folio.lock" || name == "out")) {
            continue;
        }
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|error| eco_format!("cannot read `{}`: {error}", path.display()))?;
        if kind.is_dir() {
            read_dir(root, &path, files, bytes)?;
        } else if kind.is_file() {
            let relative = path
                .strip_prefix(root)
                .ok()
                .and_then(|p| {
                    let parts: Option<Vec<&str>> = p.iter().map(|part| part.to_str()).collect();
                    parts.map(|parts| parts.join("/"))
                })
                .ok_or_else(|| {
                    eco_format!("`{}` is not a path a project can have", path.display())
                })?;
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            *bytes += size;
            if files.len() >= MAX_FILES || *bytes > MAX_BYTES {
                return Err(eco_format!(
                    "it has more than {MAX_FILES} files or {} MB",
                    MAX_BYTES / (1024 * 1024)
                ));
            }
            let text = std::fs::read_to_string(&path)
                .map_err(|_| eco_format!("`{}` is not a text file in UTF-8", path.display()))?;
            files.push((relative.into(), text.into()));
        } else {
            return Err(eco_format!(
                "`{}` is a link, which a template may not hold",
                path.display()
            ));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(())
}

/// The path of the package's directory `package` (canonical) seen from
/// the directory `project`, which need not exist yet, `/` between parts.
fn relative_path(project: &Path, package: &Path) -> Result<String, EcoString> {
    let project = absolute(project)?;
    if project.starts_with(package) {
        return Err(eco_format!(
            "the project `{}` would be inside the package `{}`",
            project.display(),
            package.display()
        ));
    }
    let ours: Vec<Component<'_>> = project.components().collect();
    let theirs: Vec<Component<'_>> = package.components().collect();
    let shared = ours.iter().zip(&theirs).take_while(|(a, b)| a == b).count();
    let rooted = |c: &Component<'_>| matches!(c, Component::Prefix(_) | Component::RootDir);
    if ours.iter().take(shared).filter(|c| rooted(c)).count()
        != theirs.iter().filter(|c| rooted(c)).count()
    {
        return Err(eco_format!(
            "the project `{}` and the package `{}` have no path between them",
            project.display(),
            package.display()
        ));
    }
    let mut parts: Vec<String> = vec!["..".into(); ours.len() - shared];
    for part in &theirs[shared..] {
        let text = part
            .as_os_str()
            .to_str()
            .filter(|t| !t.contains(['"', '\\']) && !t.chars().any(char::is_control))
            .ok_or_else(|| {
                eco_format!(
                    "the package's path `{}` cannot be written in `folio.toml`",
                    package.display()
                )
            })?;
        parts.push(text.into());
    }
    Ok(parts.join("/"))
}

/// `path` made absolute, through the links of the part of it that exists,
/// as the package's directory is, and without `.` and `..`.
fn absolute(path: &Path) -> Result<PathBuf, EcoString> {
    let path = std::path::absolute(path)
        .map_err(|error| eco_format!("cannot read `{}`: {error}", path.display()))?;
    let mut normal = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                normal.pop();
            }
            Component::CurDir => {}
            other => normal.push(other),
        }
    }
    // The longest part that exists, through its links, and the rest.
    let mut existing = normal.clone();
    let mut rest = Vec::new();
    while !existing.exists() {
        match (
            existing.file_name().map(|n| n.to_owned()),
            existing.parent(),
        ) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                existing = parent.to_path_buf();
            }
            _ => return Ok(normal),
        }
    }
    let mut out = std::fs::canonicalize(&existing)
        .map_err(|error| eco_format!("cannot read `{}`: {error}", existing.display()))?;
    for name in rest.into_iter().rev() {
        out.push(name);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first_party() -> Vec<Template> {
        templates(&crate::WorldBuilder::first_party())
    }

    #[test]
    fn templates_pin_this_compiler() {
        for template in first_party() {
            let (path, raw) = &template.raw[0];
            assert_eq!(path, "folio.toml");
            assert!(
                raw.contains("compiler = \"{compiler}\""),
                "{}",
                template.name
            );
            let (_, manifest) = &template.files()[0];
            assert!(
                manifest.contains(&format!("compiler = \"{}\"", crate::VERSION)),
                "{}",
                template.name
            );
        }
    }

    /// The core's templates come first, then the exam component's, which
    /// the core does not hold (D-1564-1).
    #[test]
    fn the_exam_template_comes_from_its_component() {
        let all = first_party();
        let names: Vec<(&str, Option<&str>)> = all
            .iter()
            .map(|t| (t.name.as_str(), t.component.as_ref().map(|c| c.as_str())))
            .collect();
        assert_eq!(
            names,
            [("notes", None), ("slides", None), ("exam", Some("exam"))]
        );
        assert!(templates(&Registry::new()).iter().all(|t| t.name != "exam"));
    }

    /// A package's template, read from its directory (#1562).
    #[test]
    fn a_package_offers_templates() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("house");
        let write = |path: &str, text: &str| {
            let file = package.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        write(
            "folio-package.toml",
            "[package]\nname = \"@school/house\"\nversion = \"1.0.0\"\n\
             folio-component = \"1\"\nedition = \"2027\"\n\n\
             [templates.house]\nwhat = \"house notes\"\ndir = \"t\"\n",
        );
        write("t/main.fol", "Text, not {package} or {compiler}.\n");
        write("t/.DS_Store", "x");
        write("t/out/main-notes.pdf", "x");
        write("t/folio.lock", "x");
        write("t/styles/a.fsty", "");
        write(
            "t/folio.toml",
            "compiler = \"{compiler}\"\n\"@school/house\" = { path = \"{package}\" }\n",
        );
        let registry = crate::WorldBuilder::first_party();
        let [template] = &package_templates(&registry, &package).unwrap()[..] else {
            panic!("one template");
        };
        assert_eq!(template.name, "house");
        assert_eq!(
            template.component.as_ref().unwrap().as_str(),
            "@school/house"
        );
        let paths: Vec<&str> = template.raw.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(paths, ["folio.toml", "main.fol", "styles/a.fsty"]);
        let files = template
            .files_at(&dir.path().join("lessons/waves"))
            .unwrap();
        assert!(
            files[0].1.contains("path = \"../../house\"")
                && files[0]
                    .1
                    .contains(&format!("compiler = \"{}\"", crate::VERSION)),
            "{}",
            files[0].1
        );
        assert_eq!(files[1].1, "Text, not {package} or {compiler}.\n");
        // Not inside the package.
        assert!(template.files_at(&package.join("t/x")).is_err());

        // A name taken, and a manifest that neither pins nor declares.
        write(
            "folio-package.toml",
            "[package]\nname = \"@school/house\"\nversion = \"1.0.0\"\n\
             folio-component = \"1\"\nedition = \"2027\"\n\n\
             [templates.exam]\nwhat = \"x\"\ndir = \"t\"\n\n\
             [templates.plain]\nwhat = \"x\"\ndir = \"t/styles\"\n",
        );
        let errors = package_templates(&registry, &package).unwrap_err();
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors[0].ends_with("template `exam`: a template is already named `exam`"));
        assert!(errors[1].ends_with("template `plain`: `t/styles` has no `folio.toml`"));
    }

    /// The manifest of a bundled package `house` with `templates`.
    fn house(templates: &str) -> String {
        format!(
            "[package]\nname = \"@folio/house\"\nversion = \"1.0.0\"\n\
             folio-component = \"1\"\nedition = \"2027\"\n\n{templates}"
        )
    }

    /// A bundled package's templates come after the components', read from
    /// the files it carries (D-1588-1).
    #[test]
    fn a_bundled_package_offers_templates() {
        let manifest = house(
            "[templates.house-notes]\nwhat = \"house notes\"\ndir = \"template\"\n\n\
             [templates.exam]\nwhat = \"a second exam\"\ndir = \"template\"\n",
        );
        let files: &[(&str, &[u8])] = &[
            ("folio-package.toml", manifest.as_bytes()),
            ("lib.fol", b"#let x = 1\n"),
            (
                "template/folio.toml",
                b"compiler = \"{compiler}\"\n\n[components]\nhouse = {}\nexam = {}\n",
            ),
            ("template/main.fol", b"Text, not {compiler}.\n"),
            ("template/styles/a.fsty", b""),
            ("template/.hidden", b"x"),
            ("template/out/main.pdf", b"x"),
            ("template/folio.lock", b"x"),
            ("templates/other.fol", b"x"),
        ];
        // Leaked for the `'static` a bundled package's files have.
        let files: &'static [(&'static str, &'static [u8])] = Box::leak(
            files
                .iter()
                .map(|(p, b)| (*p, &*Box::leak(b.to_vec().into_boxed_slice())))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        );
        let package = BundledPackage {
            name: "house",
            files,
        };
        let all = templates_with(&crate::WorldBuilder::first_party(), &[package]);
        let names: Vec<(&str, Option<&str>)> = all
            .iter()
            .map(|t| (t.name.as_str(), t.component.as_ref().map(|c| c.as_str())))
            .collect();
        // Its `exam` is left out: the exam component's comes first.
        assert_eq!(
            names,
            [
                ("notes", None),
                ("slides", None),
                ("exam", Some("exam")),
                ("house-notes", Some("house"))
            ]
        );
        let template = &all[3];
        assert!(template.package().is_none());
        let paths: Vec<&str> = template.raw.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(paths, ["folio.toml", "main.fol", "styles/a.fsty"]);
        let files = template.files_at(Path::new("anywhere")).unwrap();
        assert!(
            files[0]
                .1
                .contains(&format!("compiler = \"{}\"", crate::VERSION))
        );
        assert_eq!(files[1].1, "Text, not {compiler}.\n");
        // Without the exam component, its `exam` is listed.
        let names: Vec<EcoString> = templates_with(&Registry::new(), &[package])
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(names, ["notes", "slides", "house-notes", "exam"]);
        // A native component of its name stands for the package: none of
        // its templates is listed.
        let exam = BundledPackage {
            name: "exam",
            ..package
        };
        let names: Vec<EcoString> = templates_with(&crate::WorldBuilder::first_party(), &[exam])
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(names, ["notes", "slides", "exam"]);
        let names: Vec<EcoString> = templates_with(&Registry::new(), &[exam])
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(names, ["notes", "slides", "house-notes", "exam"]);
    }

    /// A bundled package's template must pin the compiler and declare the
    /// component as a first-party one is declared.
    #[test]
    fn a_bundled_package_s_templates_are_checked() {
        let manifest = house(
            "[templates.plain]\nwhat = \"x\"\ndir = \"t\"\n\n\
             [templates.none]\nwhat = \"x\"\ndir = \"u\"\n\n\
             [templates.good]\nwhat = \"x\"\ndir = \"g\"\n",
        );
        let manifest: &'static str = Box::leak(manifest.into_boxed_str());
        let files: &'static [(&'static str, &'static [u8])] = Box::leak(Box::new([
            ("folio-package.toml", manifest.as_bytes()),
            (
                "t/folio.toml",
                b"[components]\nhouse = { path = \"x\" }\n".as_slice(),
            ),
            (
                "g/folio.toml",
                b"compiler = \"{compiler}\"\n[components]\nhouse = {}\n".as_slice(),
            ),
        ]));
        let package = BundledPackage {
            name: "house",
            files,
        };
        // The well-formed one is still listed.
        let listed = templates_with(&Registry::new(), &[package]);
        assert_eq!(listed.last().unwrap().name, "good");
        assert_eq!(listed.len(), 3);
        let errors = bundled_templates(&package).unwrap_err();
        assert_eq!(
            errors,
            [
                "@house/folio-package.toml: template `plain`: its `folio.toml` does not pin the \
                 compiler as `compiler = \"{compiler}\"`",
                "@house/folio-package.toml: template `plain`: its `folio.toml` does not declare \
                 the component as `house = {}`",
                "@house/folio-package.toml: template `none`: `u` has no `folio.toml`",
            ]
        );
    }

    /// The compiler's own bundled packages declare their templates well.
    #[test]
    fn the_bundled_packages_templates_are_well_formed() {
        for package in crate::bundled::PACKAGES
            .iter()
            .chain([&crate::bundled::EXAM])
        {
            let declared = match bundled_templates(package) {
                Ok(templates) => templates,
                Err(errors) => panic!("{}: {errors:?}", package.name),
            };
            // Each is listed, unless a native component of the package's
            // name stands for it: none takes a name listed before it.
            let registry = crate::WorldBuilder::first_party();
            if registry
                .components()
                .any(|c| c.manifest.name.as_str() == package.name)
            {
                continue;
            }
            let listed = templates_with(&registry, &[*package]);
            for template in declared {
                assert!(
                    listed.contains(&template),
                    "{}: the template `{}` takes a name listed before it",
                    package.name,
                    template.name
                );
            }
        }
    }

    /// A template's directory that a link leads out of the package is
    /// refused (#1562).
    #[cfg(unix)]
    #[test]
    fn a_template_does_not_leave_its_package() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("house");
        let outside = dir.path().join("secrets");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("folio.toml"), "key").unwrap();
        std::os::unix::fs::symlink(&outside, package.join("t")).unwrap();
        std::fs::write(
            package.join("folio-package.toml"),
            "[package]\nname = \"@school/house\"\nversion = \"1.0.0\"\n\
             folio-component = \"1\"\nedition = \"2027\"\n\n\
             [templates.house]\nwhat = \"x\"\ndir = \"t\"\n",
        )
        .unwrap();
        let errors = package_templates(&crate::WorldBuilder::first_party(), &package).unwrap_err();
        assert!(
            errors[0].ends_with("`t` is not a directory of the package"),
            "{errors:?}"
        );
    }
}
