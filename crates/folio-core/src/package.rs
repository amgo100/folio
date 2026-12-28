//! Package components (SPEC §3.4, §3.6, decision D-1148-1): components
//! written in Folio's own language and stylesheets, declared in
//! `[components]` by a path.
//!
//! A package is a directory with a manifest, [`PACKAGE_MANIFEST`], its
//! content files and its stylesheets. Its content files declare elements
//! as a project's do (`#element`, SPEC §4.3), collected from the package's
//! entry file and the files it imports inside the package; its manifest
//! declares properties with their initial values, the words it generates
//! and its lints; its stylesheet, if it names one, is its default
//! stylesheet, whose `render` blocks are its templates. Each package is
//! hosted as a component in the namespace its name gives (`house` for
//! `@school/house`), so content, stylesheets, counters, references and lints
//! treat its elements as they treat a native component's.
//!
//! The files of a package are sources and data files of the world like the
//! project's, under the package's root ([`package_root`]): its directory,
//! when the directory is in the project, and otherwise a path that no file
//! of the project can have, `@school/house` for the package `@school/house`
//! (`folio::loader` reads them there). A diagnostic in a package's file
//! therefore names the package and the file (`@school/house/lib.fol`).
//!
//! A package runs nothing but its functions (lints, aggregates, computed
//! fields, page furniture, page backdrops and Office mappings), which the
//! evaluator runs in its sandbox, with its limits (SPEC §14.3): a lint
//! calls a function of the package's entry file with each instance of its
//! element, as a dictionary of the instance's fields ([`lint`]), and an
//! aggregate calls one with all the package's instances ([`aggregate`]).

mod backdrops;
mod computed;
pub(crate) mod dynamic;
mod furniture;
mod insert;
mod mappings;
mod outputs;

pub(crate) use self::backdrops::backdrop;
pub use self::computed::compute;
pub use self::furniture::{FurnitureRuns, component_furniture, furniture};
pub use self::mappings::export;
pub use self::outputs::{PackageOutputFile, package_output};

use std::borrow::Cow;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    AggregateDecl, Component, ComponentManifest, Declarations, ElementSchema, Formatting, Instance,
    InstanceTree, LintDiagnostic, LintReads, LocaleString, Name, PropertyDecl, QualifiedName,
    Registered, Registry, RuntimeBehaviour, Target, Value as Plain,
};
use folio_syntax::{DiagSpan, FileId, Span};

use crate::db::{
    BuildMode, Db, FileKind, Project, component_host, data_file, report_read, source_file,
};
use crate::diag::{self, Diagnostic};
use crate::eval::{Array, Dict, ProjectElements, Value};
use crate::project::{
    ComponentName, ComponentSource, FormattingMode, PACKAGE_MANIFEST, PackageLint, PackageManifest,
    ProjectPath, RelativePath,
};

/// A package in use: its manifest, its files' root and its component.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct Package {
    /// Where its files are in the world ([`package_root`]).
    pub root: ProjectPath,
    /// Its manifest.
    pub manifest: PackageManifest,
    /// The path of its entry file in the world.
    pub entry: ProjectPath,
    /// The files of its default stylesheet in the world, in source order.
    pub sheets: EcoVec<ProjectPath>,
    /// The component that hosts it.
    pub registered: Registered,
    /// The qualified element names in its elements' counters, where they
    /// are written.
    pub counted: EcoVec<(QualifiedName, Span)>,
    /// Whether the compiler carries it as a first-party component (SPEC
    /// §3.4, D-1588-1): declared without a source (`exam = {}`), versioned
    /// with the compiler and never locked.
    pub bundled: bool,
}

impl Package {
    /// The namespace of its elements and properties.
    pub fn namespace(&self) -> Name {
        self.registered.manifest.namespace()
    }

    /// Whether a path in the world is one of its files.
    pub fn contains(&self, path: &ProjectPath) -> bool {
        is_under(path, &self.root)
    }
}

/// Where the files of a package declared by `path` are in the world: the
/// directory's own path when it is in the project, and otherwise the
/// package's name, which starts with `@` (`@school/house`), or `@` and the
/// name for an unscoped one (`@house`). `None` for a path that names the
/// project directory itself.
pub fn package_root(name: &ComponentName, path: &RelativePath) -> Option<ProjectPath> {
    if !leaves_project(path) {
        return ProjectPath::new(path.as_str());
    }
    served_root(name)
}

/// Whether a package's path leaves the project: whether it starts with a
/// `..` segment, which a normalised relative path has only at its start.
pub fn leaves_project(path: &RelativePath) -> bool {
    let path = path.as_str();
    path == ".." || path.starts_with("../")
}

/// The stylesheets that a project's `styles` name and that are its own, in
/// the order listed: not the optional ones of packages, which only their
/// packages change (D-2046-1).
pub fn own_styles<'a>(
    manifest: &'a crate::project::Manifest,
    styles: &'a [crate::project::Spanned<ProjectPath>],
) -> impl Iterator<Item = &'a ProjectPath> {
    styles.iter().map(|s| &s.v).filter(|path| {
        !path.as_str().starts_with('@')
            && !manifest.components.declared.iter().any(|d| {
                matches!(&d.source, ComponentSource::Path(dir)
                    if package_root(&d.name.v, &dir.v).is_some_and(|root| is_under(path, &root)))
            })
    })
}

/// Whether a path is `dir` or under it.
pub(crate) fn is_under(path: &ProjectPath, dir: &ProjectPath) -> bool {
    path.as_str()
        .strip_prefix(dir.as_str())
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The package whose files hold a path in the world, if one does.
pub fn package_of<'a>(packages: &'a [Package], path: &ProjectPath) -> Option<&'a Package> {
    packages.iter().find(|p| p.contains(path))
}

/// The package whose files hold a path in the world, among those the
/// project uses ([`packages`]) and the first-party components the compiler
/// carries as packages, declared or not, whose files are never the
/// project's either: its name and root. An undeclared one is found by its
/// root alone, without reading it (#1624).
pub fn package_or_bundled_of(
    db: &dyn Db,
    project: Project,
    path: &ProjectPath,
) -> Option<PackageFiles> {
    if let Some(package) = package_of(packages(db, project), path) {
        return Some(PackageFiles {
            name: package.manifest.name.v.clone(),
            root: package.root.clone(),
        });
    }
    project.bundled(db).keys().find_map(|name| {
        let root = carried_root(db, project, name)?;
        is_under(path, &root).then(|| PackageFiles {
            name: name.clone(),
            root,
        })
    })
}

/// Where the files of a package are in the world, with its name
/// ([`package_or_bundled_of`]).
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct PackageFiles {
    /// The package's name.
    pub name: ComponentName,
    /// Its root in the world ([`package_root`]).
    pub root: ProjectPath,
}

impl PackageFiles {
    /// Whether a path in the world is one of its files.
    pub fn contains(&self, path: &ProjectPath) -> bool {
        is_under(path, &self.root)
    }
}

/// A stylesheet that a project or a variant lists in `styles`.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct ListedStyle {
    /// The file in the world.
    pub path: ProjectPath,
    /// Where `folio.toml` lists it.
    pub span: DiagSpan,
    /// Whether the variant lists it, not the project.
    pub overlay: bool,
    /// The package whose optional stylesheet it is, if it is one.
    pub package: Option<ComponentName>,
}

/// The stylesheets a build reads through `styles`, the project's, then the
/// variant's, in the order listed. A path that starts with a package's name
/// (`@school/theme/access.fsty`, `@theme/access.fsty` for the package
/// `theme`) is one of the package's optional stylesheets (D-2046-1), found
/// where the package's files are. One that names no such stylesheet is
/// reported and left out.
#[salsa::tracked(returns(ref))]
pub fn listed_styles(db: &dyn Db, project: Project, variant: Option<Name>) -> EcoVec<ListedStyle> {
    let manifest = project.manifest(db);
    let overlays = variant
        .and_then(|v| manifest.variants.iter().find(|d| d.name.v == v))
        .map(|v| v.styles.as_slice())
        .unwrap_or_default();
    let mut out: EcoVec<ListedStyle> = EcoVec::new();
    for (listed, overlay) in (manifest.project.styles.iter().map(|s| (s, false)))
        .chain(overlays.iter().map(|s| (s, true)))
    {
        if let Some((path, package)) = listed_style(db, project, listed) {
            out.push(ListedStyle {
                path,
                span: listed.span,
                overlay,
                package,
            });
        }
    }
    out
}

/// The file a listed stylesheet is, and the package it is of, or `None`
/// after reporting why it names none.
fn listed_style(
    db: &dyn Db,
    project: Project,
    listed: &crate::project::Spanned<ProjectPath>,
) -> Option<(ProjectPath, Option<ComponentName>)> {
    let path = &listed.v;
    let packages = packages(db, project);
    // By the package's name, or by a path among its files.
    let found = packages.iter().find_map(|p| {
        let name = served_root(&p.manifest.name.v)?;
        let root = [&name, &p.root].into_iter().find(|r| is_under(path, r))?;
        Some((p, path.as_str().get(root.as_str().len() + 1..)?))
    });
    let Some((package, file)) = found else {
        if !path.as_str().starts_with('@') {
            return Some((path.clone(), None));
        }
        // A declared package that is not in use is reported where it is
        // declared.
        let components = &project.manifest(db).components.declared;
        let declared = components
            .iter()
            .any(|d| served_root(&d.name.v).is_some_and(|root| is_under(path, &root)));
        if !declared {
            diag::report(
                db,
                Diagnostic::error(
                    listed.span,
                    eco_format!(
                        "`{}` is a stylesheet of a package that the project does not declare",
                        path.as_str()
                    ),
                )
                .with_hint("declare the package in `[components]` of folio.toml"),
            );
        }
        return None;
    };
    let name = &package.manifest.name.v;
    let optional = &package.manifest.optional_styles;
    if optional.iter().any(|s| s.v.as_str() == file) {
        let path = ProjectPath::new(&format!("{}/{file}", package.root.as_str()))?;
        return Some((path, Some(name.clone())));
    }
    let error = if package.manifest.style.iter().any(|s| s.v.as_str() == file) {
        Diagnostic::error(
            listed.span,
            eco_format!("`{file}` is in the default stylesheet of package `{name}`"),
        )
        .with_hint("every build of a project that declares the package reads it; take it out")
    } else {
        let spelled = served_root(name)?;
        let names: Vec<String> = optional
            .iter()
            .map(|s| format!("`{}/{}`", spelled.as_str(), s.v.as_str()))
            .collect();
        Diagnostic::error(
            listed.span,
            eco_format!("package `{name}` offers no stylesheet `{file}`"),
        )
        .with_hint(match names.is_empty() {
            true => eco_format!(
                "a package names the stylesheets a project can list as `optional-styles` in its \
                 `{PACKAGE_MANIFEST}`; this one names none"
            ),
            false => eco_format!("it offers {}", names.join(", ")),
        })
    };
    diag::report(db, error);
    None
}

/// The packages a project declares in `[components]` by a path, that no
/// native component of the same name stands for, in declaration order,
/// each read, checked and registered as a component. A package that
/// cannot be is reported and left out; the build that uses its names then
/// fails at them.
///
/// Reads the manifest, the packages' manifests and the files they declare
/// with, so an edit of a project's content outside a declaration, or of a
/// package's file outside its declarations, gives an equal result.
///
/// The first-party components the compiler carries as packages
/// ([`bundled`]) that the project declares come first, in declaration
/// order, then the others.
#[salsa::tracked(returns(ref))]
pub fn packages(db: &dyn Db, project: Project) -> EcoVec<Package> {
    let registry = project.components(db);
    let manifest = project.manifest(db);
    let mut out: EcoVec<Package> = EcoVec::new();
    for decl in &manifest.components.first_party {
        if let Some(package) = bundled_package(db, project, decl.v.clone()) {
            out.push(package.clone());
        }
    }
    for decl in &manifest.components.declared {
        if registry.get(decl.name.v.as_str()).is_some() {
            continue;
        }
        if matches!(decl.source, ComponentSource::Version(_))
            && !is_served(db, project, &decl.name.v)
        {
            continue;
        }
        let at = decl.name.span;
        // The namespace of the project's own elements (SPEC §4.3).
        if decl.name.v.namespace().as_str() == crate::eval::PROJECT {
            diag::report(
                db,
                Diagnostic::error(
                    at,
                    eco_format!(
                        "package `{}` has the namespace `{}`, which holds the elements the \
                         project declares",
                        decl.name.v,
                        crate::eval::PROJECT
                    ),
                )
                .with_hint("give the package another name"),
            );
            continue;
        }
        let package = match &decl.source {
            ComponentSource::Path(path) => read_by_path(db, project, &decl.name.v, at, path, &out),
            // A package a host serves (SPEC §3.2, #1387): its files are in
            // the world under its served root, put there by the host. One
            // the host does not serve is reported as a component that
            // cannot be loaded ([`crate::component::unhosted`]).
            ComponentSource::Version(req) => served_package(db, project, &decl.name.v, req),
        };
        if let Some(package) = package {
            // A namespace that a component in use or another package has.
            let namespace = package.namespace();
            let taken = registry
                .components()
                .filter(|c| manifest.components.is_enabled(c.name().as_str()))
                .map(|c| c.name().clone())
                .chain(out.iter().map(|p| p.manifest.name.v.clone()))
                .find(|other| other.namespace() == namespace);
            if let Some(other) = taken {
                diag::report(
                    db,
                    Diagnostic::error(
                        at,
                        eco_format!(
                            "package `{}` has the namespace `{namespace}`, which component \
                             `{other}` has too",
                            decl.name.v
                        ),
                    )
                    .with_hint("two components with the same namespace cannot be used together"),
                );
                continue;
            }
            check_pin(db, project, &package, at);
            out.push(package);
        }
    }
    check_formatting(db, project, &out);
    check_bindings(db, project, &out);
    check_uses(db, project, &out);
    // Locks of components the project no longer declares.
    let manifest = project.manifest(db);
    for locked in &project.lockfile(db).components {
        let declared = manifest
            .components
            .declared
            .iter()
            .any(|d| d.name.v == locked.name.v);
        if !declared {
            diag::report(
                db,
                Diagnostic::warning(
                    locked.name.span,
                    eco_format!(
                        "`folio.lock` locks component `{}`, which the project does not declare",
                        locked.name.v
                    ),
                )
                .with_code(PIN_CODE)
                .with_hint("`folio components update` removes the lock"),
            );
        }
    }
    out
}

/// Reads a package declared by a path, after checking that its root is
/// not the project directory and holds no other package's files.
fn read_by_path(
    db: &dyn Db,
    project: Project,
    name: &ComponentName,
    at: DiagSpan,
    path: &crate::project::Spanned<RelativePath>,
    out: &[Package],
) -> Option<Package> {
    let Some(root) = package_root(name, &path.v) else {
        diag::report(
            db,
            Diagnostic::error(
                path.span,
                eco_format!("package `{}` cannot be the project directory", name),
            )
            .with_hint("put the package in a directory of its own"),
        );
        return None;
    };
    // Two packages whose files would share a root.
    if let Some(other) = out
        .iter()
        .find(|p| is_under(&root, &p.root) || is_under(&p.root, &root))
    {
        diag::report(
            db,
            Diagnostic::error(
                path.span,
                eco_format!(
                    "the files of package `{}` would be among those of package `{}`",
                    name,
                    other.manifest.name.v
                ),
            )
            .with_hint("give each package a directory of its own"),
        );
        return None;
    }
    read_package(db, project, name, at, path.v.as_str(), root)
}

/// Where the files of a package that a host serves are in the world: the
/// package's name, which starts with `@` (`@school/house`), or `@` and the
/// name for an unscoped one (`@house`), as for a package declared by a
/// path outside the project.
pub fn served_root(name: &ComponentName) -> Option<ProjectPath> {
    let name = name.as_str();
    match name.strip_prefix('@') {
        Some(_) => ProjectPath::new(name),
        None => ProjectPath::new(&format!("@{name}")),
    }
}

/// Whether the host serves a package of this name: whether the world has
/// its manifest under its served root ([`served_root`]).
pub fn is_served(db: &dyn Db, project: Project, name: &ComponentName) -> bool {
    served_root(name)
        .and_then(|root| ProjectPath::new(&format!("{}/{PACKAGE_MANIFEST}", root.as_str())))
        .is_some_and(|path| data_file(db, project, path).is_some())
}

/// A package declared by version that the host serves, read from its
/// served root and checked against the version the project asks for;
/// `None` when the host does not serve it, or after reporting why it
/// cannot be used.
fn served_package(
    db: &dyn Db,
    project: Project,
    name: &ComponentName,
    req: &crate::project::Spanned<semver::VersionReq>,
) -> Option<Package> {
    if !is_served(db, project, name) {
        return None;
    }
    let root = served_root(name)?;
    let shown = root.as_str().to_owned();
    let package = read_package(db, project, name, req.span, &shown, root)?;
    if !req.v.matches(&package.manifest.version.v) {
        diag::report(
            db,
            Diagnostic::error(
                req.span,
                eco_format!(
                    "the host serves package `{name}` at version {}, which does not match {}",
                    package.manifest.version.v,
                    req.v
                ),
            )
            .with_related(package.manifest.version.span, "the package's version")
            .with_hint("serve a version that matches, or change the version the project asks for"),
        );
        return None;
    }
    Some(package)
}

/// The first-party components the compiler carries as packages (SPEC
/// §3.4, D-1588-1), declared by the project or not, each read and checked
/// as a package ([`bundled_package`]). A name that a native component has,
/// or whose manifest the world lacks, is left out.
///
/// Builds read only the ones the project declares, through [`packages`],
/// and the names of the others through [`undeclared_bundled`]; this is for
/// listings of every component a project can use.
#[salsa::tracked(returns(ref))]
pub fn bundled(db: &dyn Db, project: Project) -> EcoVec<Package> {
    project
        .bundled(db)
        .keys()
        .filter_map(|name| bundled_package(db, project, name.clone()).clone())
        .collect()
}

/// The first-party component the compiler carries as a package under
/// `name` (SPEC §3.4, D-1588-1), read and checked as a package from its
/// root in the world ([`served_root`]: `@exam`), where the host keeps its
/// files ([`Project::bundled`]); `None` for a name the compiler does not
/// carry as a package, that a native component has, or whose manifest the
/// world lacks.
///
/// The compiler versions it with itself, so it is never locked, and one
/// that cannot be read is a bug in the compiler, reported as a package's
/// errors are. The project's undeclared uses of its names are errors that
/// say to declare it ([`undeclared_bundled`],
/// [`crate::component::ComponentHost`]).
#[salsa::tracked(returns(ref))]
pub fn bundled_package(db: &dyn Db, project: Project, name: ComponentName) -> Option<Package> {
    let root = carried_root(db, project, &name)?;
    let at = project
        .manifest(db)
        .components
        .first_party
        .iter()
        .find(|d| d.v == name)
        .map_or_else(DiagSpan::detached, |d| d.span);
    let shown = root.as_str().to_owned();
    let mut package = read_package(db, project, &name, at, &shown, root)?;
    package.bundled = true;
    Some(package)
}

/// The root in the world of a first-party package the compiler carries
/// under `name` ([`served_root`]), unless a native component has the name
/// or the world lacks its manifest.
fn carried_root(db: &dyn Db, project: Project, name: &ComponentName) -> Option<ProjectPath> {
    if !project.bundled(db).contains_key(name)
        || project.components(db).get(name.as_str()).is_some()
        || !is_served(db, project, name)
    {
        return None;
    }
    served_root(name)
}

/// The names of a first-party component that a project does not declare,
/// which the error about a use of one of them names (D-1557-1): its
/// elements, properties, maths functions and page-furniture functions.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct UndeclaredNames {
    /// The component.
    pub name: ComponentName,
    /// Its elements, those of its aggregates included (D-72-1).
    pub elements: EcoVec<Name>,
    /// Its stylesheet properties.
    pub properties: EcoVec<Name>,
    /// Its maths functions.
    pub math_functions: EcoVec<Name>,
    /// Its page-furniture functions.
    pub furniture: EcoVec<Name>,
}

impl UndeclaredNames {
    /// The names of a registered component.
    pub fn of(registered: &Registered) -> Self {
        let declarations = &registered.declarations;
        Self {
            name: registered.name().clone(),
            elements: registered.elements().map(|e| e.name.clone()).collect(),
            properties: declarations
                .properties
                .iter()
                .map(|p| p.name.clone())
                .collect(),
            math_functions: declarations
                .math_functions
                .iter()
                .map(|m| m.name.clone())
                .collect(),
            furniture: declarations
                .furniture
                .iter()
                .map(|f| f.name.clone())
                .collect(),
        }
    }

    /// Its namespace.
    pub fn namespace(&self) -> Name {
        self.name.namespace()
    }
}

/// The first-party components the compiler carries as packages that the
/// project does not declare, with their names only (#1624): their
/// manifests and the element declarations of their content files, read
/// from the syntax. Nothing about them is checked or reported, and no
/// build reads them as packages; a use of one of their names is an error
/// that says to declare the component ([`crate::component::ComponentHost`]).
#[salsa::tracked(returns(ref))]
pub fn undeclared_bundled(db: &dyn Db, project: Project) -> EcoVec<UndeclaredNames> {
    let components = &project.manifest(db).components;
    let mut out = EcoVec::new();
    for (name, declared) in project.bundled(db) {
        if components.is_enabled(name.as_str()) {
            continue;
        }
        let Some(root) = carried_root(db, project, name) else {
            continue;
        };
        let join = |rel: &str| ProjectPath::new(&format!("{}/{rel}", root.as_str()));
        let Some(file) = join(PACKAGE_MANIFEST).and_then(|path| data_file(db, project, path))
        else {
            continue;
        };
        let Some(manifest) = std::str::from_utf8(file.bytes(db))
            .ok()
            .and_then(|text| PackageManifest::parse(text, FileId::DETACHED).ok())
        else {
            continue;
        };
        // The elements from the list the host gives with the package, not
        // its content files, which are then never parsed (#1623).
        let mut elements = declared.clone();
        // An aggregate is an element too (D-72-1): `#total-marks()`.
        elements.extend(manifest.aggregates.iter().map(|a| a.name.v.clone()));
        out.push(UndeclaredNames {
            name: name.clone(),
            elements,
            properties: manifest
                .properties
                .iter()
                .map(|p| p.name.v.clone())
                .collect(),
            math_functions: EcoVec::new(),
            furniture: manifest
                .furniture
                .iter()
                .map(|f| f.name.v.clone())
                .collect(),
        });
    }
    out
}

/// Warns, in a strict project that does not allow local packages (SPEC
/// §5.5), at each component in use declared [`Formatting::Local`]: a
/// package at its declaration, a native component once per build.
fn check_formatting(db: &dyn Db, project: Project, packages: &[Package]) {
    let manifest = project.manifest(db);
    let formatting = &manifest.formatting;
    if formatting.mode.v != FormattingMode::Strict || formatting.allow_local_packages.v {
        return;
    }
    let hint = "set `allow-local-packages = true` under `[formatting]` to allow it, or use a \
                component declared strict";
    let registry = project.components(db);
    for component in registry
        .components()
        .filter(|c| manifest.components.is_enabled(c.name().as_str()))
        .filter(|c| c.manifest.formatting == Formatting::Local)
    {
        let at = manifest
            .components
            .declared
            .iter()
            .find(|d| &d.name.v == component.name())
            .map_or_else(DiagSpan::detached, |d| d.name.span);
        diag::report(
            db,
            Diagnostic::warning(
                at,
                eco_format!(
                    "component `{}` relies on local overrides, which this strict project does \
                     not allow",
                    component.name()
                ),
            )
            .with_code(FORMATTING_CODE)
            .with_hint(hint),
        );
    }
    for package in packages
        .iter()
        .filter(|p| p.manifest.formatting.v == FormattingMode::Local)
    {
        let at = manifest
            .components
            .declared
            .iter()
            .find(|d| d.name.v == package.manifest.name.v)
            .map_or(package.manifest.name.span, |d| d.name.span);
        diag::report(
            db,
            Diagnostic::warning(
                at,
                eco_format!(
                    "package `{}` is declared `local`: it relies on local overrides, which this \
                     strict project does not allow",
                    package.manifest.name.v
                ),
            )
            .with_code(FORMATTING_CODE)
            .with_related(package.manifest.formatting.span, "its formatting mode")
            .with_hint(hint),
        );
    }
}

/// The code of the warning that a strict project uses a component that
/// relies on local overrides (SPEC §5.5).
pub const FORMATTING_CODE: &str = "component-formatting";

/// Warns at each binding of `folio.lock` whose name another component in
/// use now has too, as after an upgrade that added it (SPEC §3.6): the
/// binding stays, so the name keeps its meaning, and the warning names the
/// qualified forms the author can choose between. A binding to a component
/// that no longer has the name is an error where the name is used.
fn check_bindings(db: &dyn Db, project: Project, packages: &[Package]) {
    let manifest = project.manifest(db);
    let registry = project.components(db);
    let components: Vec<&Registered> = registry
        .components()
        .filter(|c| manifest.components.is_enabled(c.name().as_str()))
        .chain(packages.iter().map(|p| &p.registered))
        .collect();
    let bindings = &project.lockfile(db).bindings;
    for (kind, list) in [
        ("element", &bindings.elements),
        ("property", &bindings.properties),
    ] {
        for binding in list {
            let name = binding.name.v.as_str();
            let has = |c: &&Registered| match kind {
                "element" => c.element(name).is_some(),
                _ => c.property(name).is_some(),
            };
            let Some(bound) = components
                .iter()
                .find(|c| c.name() == &binding.component.v && has(c))
            else {
                continue;
            };
            let others: Vec<&&Registered> = components
                .iter()
                .filter(|c| c.name() != bound.name() && has(c))
                .collect();
            if others.is_empty() {
                continue;
            }
            let forms: Vec<String> = std::iter::once(bound)
                .chain(others.iter().copied())
                .map(|c| format!("`{}.{name}`", c.manifest.namespace()))
                .collect();
            diag::report(
                db,
                Diagnostic::warning(
                    binding.name.span,
                    eco_format!(
                        "the {kind} `{name}` is bound to component `{}`, and component{} {} \
                         now {} one too",
                        bound.name(),
                        if others.len() == 1 { "" } else { "s" },
                        others
                            .iter()
                            .map(|c| format!("`{}`", c.name()))
                            .collect::<Vec<_>>()
                            .join(", "),
                        if others.len() == 1 { "has" } else { "have" },
                    ),
                )
                .with_code(BINDING_CODE)
                .with_hint(eco_format!(
                    "`{name}` keeps meaning `{}.{name}`; write {} where it is used to choose, or \
                     bind it to another component with `folio components update --bind \
                     {name}=<component>`",
                    bound.manifest.namespace(),
                    forms.join(" or ")
                )),
            );
        }
    }
}

/// Checks what each package names of other components (`package.uses`,
/// D-1338-1): the project declares every component a package uses, and the
/// elements of others that a lint or a counter names are elements of
/// components it uses.
fn check_uses(db: &dyn Db, project: Project, packages: &[Package]) {
    let manifest = project.manifest(db);
    let registry = project.components(db);
    let components: Vec<&Registered> = registry
        .components()
        .filter(|c| manifest.components.is_enabled(c.name().as_str()))
        .chain(packages.iter().map(|p| &p.registered))
        .collect();
    for package in packages {
        let name = &package.manifest.name.v;
        let own = package.namespace();
        let report = |diagnostic| diag::report(db, prefixed(name, diagnostic));
        let mut used: Vec<&Registered> = Vec::new();
        let mut missing: Vec<Name> = Vec::new();
        for uses in &package.manifest.uses {
            if uses.v == *name {
                report(Diagnostic::error(uses.span, "a package cannot use itself"));
                continue;
            }
            match components.iter().find(|c| c.name() == &uses.v) {
                Some(component) => used.push(component),
                None => {
                    missing.push(uses.v.namespace());
                    let declare = match crate::project::is_first_party(&uses.v) {
                        true => eco_format!("add `{} = {{}}` to `[components]`", uses.v),
                        false => eco_format!("declare `{}` in `[components]` too", uses.v),
                    };
                    report(
                        Diagnostic::error(
                            uses.span,
                            eco_format!("it uses `{}`, which the project does not declare", uses.v),
                        )
                        .with_hint(eco_format!("{declare} in `folio.toml`")),
                    );
                }
            }
        }
        // The schema of an element the package names, where it is another
        // component's; reported at `span` where there is none.
        let element = |named: &QualifiedName, span: DiagSpan| {
            let namespace = named.namespace.as_ref().filter(|n| **n != own)?;
            if missing.contains(namespace) {
                return None;
            }
            let Some(component) = used.iter().find(|c| c.manifest.namespace() == *namespace) else {
                report(
                    Diagnostic::error(
                        span,
                        eco_format!("`{named}` is not an element of this package"),
                    )
                    .with_hint(eco_format!(
                        "to name elements of `{namespace}`, list it under `[package]`: `uses = \
                         [\"{namespace}\"]`"
                    )),
                );
                return None;
            };
            let schema = component.element(named.name.as_str());
            if schema.is_none() {
                report(Diagnostic::error(
                    span,
                    eco_format!(
                        "component `{}` has no element `{}`",
                        component.name(),
                        named.name
                    ),
                ));
            }
            schema
        };
        for lint in &package.manifest.lints {
            for named in &lint.elements {
                let Some(schema) = element(&named.v, named.span) else {
                    continue;
                };
                for field in lint.reads.iter().flatten() {
                    if schema.field(field.v.as_str()).is_none()
                        && !folio_component::UNIVERSAL_FIELDS.contains(&field.v.as_str())
                    {
                        report(Diagnostic::error(
                            field.span,
                            eco_format!("`{}` has no field `{}`", named.v, field.v),
                        ));
                    }
                }
            }
        }
        for (named, span) in &package.counted {
            element(named, (*span).into());
        }
    }
}

/// The code of the warning that a name bound in `folio.lock` clashes with a
/// name another component now has (SPEC §3.6).
pub const BINDING_CODE: &str = "binding-clash";

/// The code of the diagnostics about package pins (SPEC §3.6, §4.1): a
/// package not locked in `folio.lock`, or changed since it was locked,
/// which `folio components update` settles.
pub const PIN_CODE: &str = "package-pin";

/// Checks a package against its lock in `folio.lock` (SPEC §3.6, §4.1): a
/// package locked at another version, or whose files no longer have the
/// locked hash, is an error, until `folio components update` locks it
/// again; one not locked is a warning, an error in a CI build, and nothing
/// in watch mode, which keeps no output. `at` is its declaration.
///
/// The package's [`Package`] does not hold its hash, so an edit of one of
/// its files re-runs the check but leaves the components as they were.
fn check_pin(db: &dyn Db, project: Project, package: &Package, at: DiagSpan) {
    let name = &package.manifest.name.v;
    let hint = "`folio components update` locks the package again, at its version and the \
                hash of its files";
    let Some(locked) = project.lockfile(db).component(name.as_str()) else {
        let mode = *project.mode(db);
        if mode == BuildMode::Watch {
            return;
        }
        let message = eco_format!(
            "package `{name}` is not locked in `folio.lock`, so the output depends on whatever \
             its directory holds"
        );
        let diagnostic = match mode {
            BuildMode::Ci => Diagnostic::error(at, message),
            _ => Diagnostic::warning(at, message),
        };
        diag::report(
            db,
            diagnostic.with_code(PIN_CODE).with_hint(
                "`folio components update` locks it in `folio.lock` at its version and the \
                 hash of its files",
            ),
        );
        return;
    };
    if locked.version.v != package.manifest.version.v {
        diag::report(
            db,
            Diagnostic::error(
                locked.version.span,
                eco_format!(
                    "package `{name}` is locked at version {}, but its manifest gives {}",
                    locked.version.v,
                    package.manifest.version.v
                ),
            )
            .with_code(PIN_CODE)
            .with_related(package.manifest.version.span, "the package's version")
            .with_hint(hint),
        );
        return;
    }
    // Watch mode keeps no output, and hashing reads every file of the
    // package; the builds that write output check the files.
    if *project.mode(db) == BuildMode::Watch {
        return;
    }
    let hash = package_hash(db, project, package.root.clone());
    if hash != locked.hash.v.0 {
        diag::report(
            db,
            Diagnostic::error(
                locked.hash.span,
                eco_format!(
                    "the files of package `{name}` changed since it was locked at version {}",
                    locked.version.v
                ),
            )
            .with_code(PIN_CODE)
            .with_hint(
                "a package's version and files are locked together; a new version of a \
                        package gives it a new version number",
            )
            .with_hint(hint),
        );
    }
}

/// The SHA-256 hash of the files of the package whose files are at `root`
/// (SPEC §3.6, §4.1): of each file under the root that the world has, in
/// the order of their paths, its path relative to the root, a zero byte,
/// its length as eight bytes, least significant first, and its contents. A
/// source counts as its text, without the byte order mark the loader leaves
/// out and with its lines ended by a line feed alone, so that a checkout
/// that ends them with a carriage return too hashes alike; a file that
/// cannot be read, or a source the loader could not take,
/// counts as [`UNREADABLE`] in place of its length and contents.
#[salsa::tracked(returns(copy))]
pub fn package_hash(db: &dyn Db, project: Project, root: ProjectPath) -> [u8; 32] {
    let mut files: std::collections::BTreeMap<&str, Option<Cow<'_, [u8]>>> =
        std::collections::BTreeMap::new();
    fn relative<'a>(path: &'a ProjectPath, root: &ProjectPath) -> Option<&'a str> {
        path.as_str()
            .strip_prefix(root.as_str())
            .and_then(|rest| rest.strip_prefix('/'))
    }
    let sources = project.sources(db);
    for (path, file) in sources {
        if let Some(rel) = relative(path, &root) {
            // Line endings as a checkout on any platform has them.
            let text = file.source(db).text();
            let bytes = match text.contains("\r\n") {
                true => Cow::Owned(text.replace("\r\n", "\n").into_bytes()),
                false => Cow::Borrowed(text.as_bytes()),
            };
            files.insert(rel, Some(bytes));
        }
    }
    let unreadable = project.unreadable(db);
    for path in unreadable.keys() {
        if let Some(rel) = relative(path, &root) {
            files.insert(rel, None);
        }
    }
    let data = project.files(db);
    for (path, file) in data {
        if let Some(rel) = relative(path, &root) {
            files.insert(
                rel,
                file.content(db)
                    .try_load()
                    .ok()
                    .map(|b| Cow::Borrowed(&b[..])),
            );
        }
    }
    let mut buf = Vec::new();
    for (rel, bytes) in files {
        buf.extend_from_slice(rel.as_bytes());
        buf.push(0);
        match bytes {
            Some(bytes) => {
                buf.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
                buf.extend_from_slice(&bytes);
            }
            None => buf.extend_from_slice(&UNREADABLE),
        }
    }
    folio_fonts::FontHash::of(&buf).0
}

/// A binding that `folio components update` records in `folio.lock`
/// (SPEC §3.6): an unqualified element or property name and the component
/// it resolves to.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct NameBinding {
    /// Whether the name is a property's, not an element's.
    pub property: bool,
    /// The unqualified name.
    pub name: Name,
    /// The component it is bound to.
    pub component: ComponentName,
}

/// The bindings `folio components update` records (SPEC §3.6, D-1150-1 =
/// A):
/// when the project declares a package, every unqualified element and
/// property name of every component in use, first-party and packages,
/// that exactly one of them has, bound to it; and every binding the
/// lockfile has whose component still has the name, kept as it is, so a
/// clash after an upgrade keeps the old meaning. A name that several
/// components have and nothing binds is left unbound: the author writes it
/// qualified, or binds it. A project that declares no package records
/// nothing beyond the bindings it has.
///
/// The policy of which names are bound is this function alone, so that
/// it can change without the command that writes them.
pub fn bindings(db: &dyn Db, project: Project) -> Vec<NameBinding> {
    let manifest = project.manifest(db);
    let lockfile = project.lockfile(db);
    let packages = packages(db, project);
    let registry = project.components(db);
    // A binding names a first-party component or a locked one (SPEC
    // §4.1): the packages are locked with their bindings.
    let components: Vec<&Registered> = registry
        .components()
        .filter(|c| manifest.components.is_enabled(c.name().as_str()))
        .filter(|c| crate::project::is_first_party(c.name()))
        .chain(packages.iter().map(|p| &p.registered))
        .collect();
    let mut out: Vec<NameBinding> = Vec::new();
    for property in [false, true] {
        let has = |c: &Registered, name: &str| match property {
            false => c.element(name).is_some(),
            true => c.property(name).is_some(),
        };
        let bound = match property {
            false => &lockfile.bindings.elements,
            true => &lockfile.bindings.properties,
        };
        // The bindings kept: their component is in use and has the name.
        for binding in bound {
            if components
                .iter()
                .any(|c| c.name() == &binding.component.v && has(c, binding.name.v.as_str()))
            {
                out.push(NameBinding {
                    property,
                    name: binding.name.v.clone(),
                    component: binding.component.v.clone(),
                });
            }
        }
        // First-party components carried as packages (D-1588-1) are
        // bound as native first-party ones are.
        if packages.iter().all(|p| p.bundled) {
            continue;
        }
        let mut names: Vec<&Name> = Vec::new();
        for component in &components {
            let declared: Vec<&Name> = match property {
                false => component.elements().map(|e| &e.name).collect(),
                true => component
                    .declarations
                    .properties
                    .iter()
                    .map(|p| &p.name)
                    .collect(),
            };
            for name in declared {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        for name in names {
            if out
                .iter()
                .any(|b| b.property == property && &b.name == name)
            {
                continue;
            }
            let mut having = components.iter().filter(|c| has(c, name.as_str()));
            if let (Some(only), None) = (having.next(), having.next()) {
                out.push(NameBinding {
                    property,
                    name: name.clone(),
                    component: only.name().clone(),
                });
            }
        }
    }
    out
}

/// What a file of a package that cannot be read counts as in its hash
/// ([`package_hash`]), in place of its length and contents: a length no
/// file has.
pub const UNREADABLE: [u8; 8] = u64::MAX.to_le_bytes();

/// What `folio components update` locks (SPEC §3.6, §4.1): the name,
/// version and hash of each package the project uses, in declaration
/// order.
pub fn pins(db: &dyn Db, project: Project) -> Vec<(ComponentName, semver::Version, [u8; 32])> {
    packages(db, project)
        .iter()
        .filter(|p| !p.bundled)
        .map(|p| {
            (
                p.manifest.name.v.clone(),
                p.manifest.version.v.clone(),
                package_hash(db, project, p.root.clone()),
            )
        })
        .collect()
}

/// Reads, checks and registers one package.
fn read_package(
    db: &dyn Db,
    project: Project,
    name: &ComponentName,
    at: DiagSpan,
    path: &str,
    root: ProjectPath,
) -> Option<Package> {
    let manifest = read_manifest(db, project, name, at, path, &root)?;
    let entry = under(&root, manifest.entry.v.as_str())?;
    let elements = read_elements(db, project, name, &manifest, &root, &entry)?;
    check_reserved_fields(db, name, &manifest, &elements.declarations.elements)?;
    let mut declarations = Declarations::new();
    declarations.elements = elements.declarations.elements.clone();
    declarations.slides = elements.declarations.slides.clone();
    declarations.locale_strings = all_words(db, &manifest, &elements.declarations.locale_strings);

    declarations.properties = manifest
        .properties
        .iter()
        .map(|p| {
            PropertyDecl::new(p.name.v.clone(), p.ty.v.clone(), p.initial.v.clone())
                .with_inherited(p.inherited)
                .with_effect(p.effect)
        })
        .collect();
    // Its units, prefixes and named constants (D-1560-1).
    declarations.units = manifest.units.iter().cloned().collect();
    declarations.prefixes = manifest.prefixes.iter().cloned().collect();
    declarations.constants = manifest.constants.iter().cloned().collect();
    // Its Studio contributions, checked with the rest at registration
    // (D-1563-1).
    declarations.studio = manifest.studio.clone();

    // How an editor shows and inserts its elements (#1562).
    declarations.affordances = manifest.affordances.iter().map(|a| a.v.clone()).collect();
    declarations.insert_entries = insert::entries(db, name, &manifest, &declarations.elements)?;

    let sheets = read_sheets(db, project, name, &manifest, &root)?;
    declarations.lint_reads = check_lints(db, name, &manifest, &declarations.elements)?;
    declarations.aggregates = check_aggregates(db, name, &manifest, &declarations.elements)?;
    // Its dynamic elements, with the elements the core makes in them
    // (D-1641-1).
    let dynamic = dynamic::declare(db, name, &manifest, &mut declarations)?;
    // Its page-furniture functions (#1562).
    declarations.furniture = manifest
        .furniture
        .iter()
        .map(|f| {
            folio_component::FurnitureDecl::new(f.name.v.clone()).with_page_class(f.page_class)
        })
        .collect();
    // Its computed fields (#1562).
    declarations.computed_fields =
        computed::declarations(db, name, &manifest, &declarations.elements)?;
    // Its Office mappings (#1562).
    let element_names: Vec<Name> = declarations
        .elements
        .iter()
        .map(|e| e.name.clone())
        .collect();
    declarations.mappings = mappings::declarations(db, name, &manifest, &element_names)?;

    let component = PackageComponent {
        manifest: ComponentManifest::new(
            name.clone(),
            manifest.version.v.clone(),
            [Target::Pdf, Target::Docx, Target::Pptx, Target::Live],
        )
        .with_formatting(match manifest.formatting.v {
            FormattingMode::Local => Formatting::Local,
            FormattingMode::Strict => Formatting::Strict,
        }),
        declarations,
        dynamic,
    };
    let mut registry = Registry::new();
    if let Err(errors) = registry.register(component) {
        for error in errors {
            diag::report(
                db,
                Diagnostic::error(
                    insert::error_span(&manifest, &error.message).unwrap_or(manifest.name.span),
                    eco_format!("package `{name}`: {}", error.message),
                ),
            );
        }
        return None;
    }
    let registered = registry.components().next().cloned()?;
    Some(Package {
        root,
        manifest,
        entry,
        sheets,
        registered,
        counted: elements.qualified.clone(),
        bundled: false,
    })
}

/// A path relative to a package's directory, `root`, as one of the project.
fn under(root: &ProjectPath, rel: &str) -> Option<ProjectPath> {
    ProjectPath::new(&format!("{}/{rel}", root.as_str()))
}

/// Reads a package's manifest, which must name the package as the project
/// declares it.
fn read_manifest(
    db: &dyn Db,
    project: Project,
    name: &ComponentName,
    at: DiagSpan,
    path: &str,
    root: &ProjectPath,
) -> Option<PackageManifest> {
    let manifest_path = under(root, PACKAGE_MANIFEST)?;
    report_read(db, manifest_path.clone(), FileKind::Data);
    let Some(file) = data_file(db, project, manifest_path) else {
        diag::report(
            db,
            Diagnostic::error(
                at,
                eco_format!("package `{name}` has no `{PACKAGE_MANIFEST}` in `{}`", path),
            )
            .with_hint(eco_format!(
                "a package's directory holds its manifest, `{PACKAGE_MANIFEST}`, with its name \
                 and version under `[package]`"
            )),
        );
        return None;
    };
    let text = file.bytes(db);
    let Ok(text) = std::str::from_utf8(text) else {
        diag::report(
            db,
            Diagnostic::error(
                at,
                eco_format!("the `{PACKAGE_MANIFEST}` of package `{name}` is not UTF-8"),
            ),
        );
        return None;
    };
    let manifest = match PackageManifest::parse(text, file.id(db).unwrap_or(FileId::DETACHED)) {
        Ok(manifest) => manifest,
        Err(errors) => {
            for error in errors {
                diag::report(db, prefixed(name, error.into()));
            }
            return None;
        }
    };
    if &manifest.name.v != name {
        diag::report(
            db,
            Diagnostic::error(
                manifest.name.span,
                eco_format!(
                    "the package is named `{}`, but the project declares it as `{name}`",
                    manifest.name.v
                ),
            )
            .with_related(at, "declared here")
            .with_hint("declare the package in `[components]` by the name its manifest gives"),
        );
        return None;
    }
    Some(manifest)
}

/// The elements a package declares: those of the entry file and the files
/// it imports and includes inside the package.
fn read_elements(
    db: &dyn Db,
    project: Project,
    name: &ComponentName,
    manifest: &PackageManifest,
    root: &ProjectPath,
    entry: &ProjectPath,
) -> Option<ProjectElements> {
    if source_file(db, project, entry.clone()).is_none() {
        diag::report(
            db,
            Diagnostic::error(
                manifest.entry.span,
                eco_format!(
                    "package `{name}` has no entry file `{}`",
                    manifest.entry.v.as_str()
                ),
            )
            .with_hint(eco_format!(
                "a package declares its elements in its entry file, `{}` unless `entry` names \
                 another",
                crate::project::DEFAULT_ENTRY
            )),
        );
        return None;
    }
    let declared = crate::eval::declared_from(db, project, entry.clone(), |_, dep| {
        if is_under(&dep.path, root) {
            return true;
        }
        diag::report(
            db,
            Diagnostic::error(
                dep.span,
                eco_format!("a file of package `{name}` cannot read files outside the package"),
            )
            .with_hint("a package reads only its own files"),
        );
        false
    });
    Some(crate::eval::check_declared(
        db,
        &declared,
        |_| None,
        "a counter names built-in elements or elements the package declares",
    ))
}

/// Checks that no element has a field of a name in [`RESERVED_KEYS`].
fn check_reserved_fields(
    db: &dyn Db,
    name: &ComponentName,
    manifest: &PackageManifest,
    elements: &[ElementSchema],
) -> Option<()> {
    // Lint and aggregate functions read `element` as the element's name
    // (#1562), so no field may take it.
    if let Some(element) = elements
        .iter()
        .find(|e| RESERVED_KEYS.iter().any(|key| e.field(key).is_some()))
    {
        let key = RESERVED_KEYS
            .iter()
            .find(|key| element.field(key).is_some())
            .copied()
            .unwrap_or("element");
        diag::report(
            db,
            prefixed(
                name,
                Diagnostic::error(
                    manifest.entry.span,
                    eco_format!(
                        "`{}` has a field named `{key}`, which a package's elements may not have",
                        element.name
                    ),
                )
                .with_hint(
                    "lint and aggregate functions read `element` as the element's name and \
                     `index` as the instance's place; rename the field",
                ),
            ),
        );
        return None;
    }
    Some(())
}

/// The words of a package's elements with those of its manifest, which
/// agree with them.
fn all_words(
    db: &dyn Db,
    manifest: &PackageManifest,
    of_elements: &[LocaleString],
) -> EcoVec<LocaleString> {
    let mut words = of_elements.to_vec();
    for entry in &manifest.words {
        for (lang, text) in &entry.words {
            match words
                .iter()
                .find(|w| w.key == entry.key.v && w.lang.eq_ignore_ascii_case(lang.v.as_str()))
            {
                Some(other) if other.text != *text => diag::report(
                    db,
                    Diagnostic::error(
                        lang.span,
                        eco_format!(
                            "the word for `{}` in `{}` is already declared as {:?}",
                            entry.key.v,
                            lang.v.as_str(),
                            other.text
                        ),
                    ),
                ),
                Some(_) => {}
                None => words.push(LocaleString::new(
                    lang.v.as_str(),
                    entry.key.v.clone(),
                    text.clone(),
                )),
            }
        }
    }
    words.into_iter().collect()
}

/// The default stylesheet, with its render templates: files that the
/// cascade reads. An optional one is read where a project lists it
/// ([`listed_styles`]).
fn read_sheets(
    db: &dyn Db,
    project: Project,
    name: &ComponentName,
    manifest: &PackageManifest,
    root: &ProjectPath,
) -> Option<EcoVec<ProjectPath>> {
    let mut sheets = EcoVec::new();
    for (style, optional) in (manifest.style.iter().map(|s| (s, false)))
        .chain(manifest.optional_styles.iter().map(|s| (s, true)))
    {
        let path = under(root, style.v.as_str())?;
        if source_file(db, project, path.clone()).is_none() {
            diag::report(
                db,
                Diagnostic::error(
                    style.span,
                    eco_format!("package `{name}` has no stylesheet `{}`", style.v.as_str()),
                ),
            );
            return None;
        }
        if !optional {
            report_read(db, path.clone(), FileKind::Stylesheet);
            sheets.push(path);
        }
    }
    Some(sheets)
}

/// Checks the lints, each of which checks an element of the package and
/// reads fields it has, and gives the fields they read together.
fn check_lints(
    db: &dyn Db,
    name: &ComponentName,
    manifest: &PackageManifest,
    elements: &[ElementSchema],
) -> Option<LintReads> {
    let mut reads: Option<EcoVec<Name>> = Some(EcoVec::new());
    let mut lints_ok = true;
    for lint in &manifest.lints {
        let mut schemas = Vec::new();
        for element in &lint.elements {
            // Another component's element is checked with every component
            // known ([`check_uses`]).
            if !is_own(&element.v, &name.namespace()) {
                continue;
            }
            match elements.iter().find(|e| e.name == element.v.name) {
                Some(schema) => schemas.push(schema),
                None => {
                    diag::report(
                        db,
                        Diagnostic::error(
                            element.span,
                            eco_format!("package `{name}` declares no element `{}`", element.v),
                        )
                        .with_hint("a lint checks the instances of the package's elements"),
                    );
                    lints_ok = false;
                }
            }
        }
        match &lint.reads {
            None => reads = None,
            Some(fields) => {
                for field in fields {
                    // A field it reads is one of every element it checks.
                    let lacks = schemas.iter().find(|schema| {
                        schema.field(field.v.as_str()).is_none()
                            && !folio_component::UNIVERSAL_FIELDS.contains(&field.v.as_str())
                    });
                    if let Some(schema) = lacks {
                        diag::report(
                            db,
                            Diagnostic::error(
                                field.span,
                                eco_format!("`{}` has no field `{}`", schema.name, field.v),
                            ),
                        );
                        lints_ok = false;
                    }
                    if let Some(reads) = &mut reads
                        && !reads.contains(&field.v)
                    {
                        reads.push(field.v.clone());
                    }
                }
            }
        }
    }
    if !lints_ok {
        return None;
    }
    Some(match reads {
        Some(fields) if !manifest.lints.is_empty() => LintReads::Fields(fields),
        _ => LintReads::All,
    })
}

/// The aggregates, each reading fields the package's elements have, or
/// every field of them.
fn check_aggregates(
    db: &dyn Db,
    name: &ComponentName,
    manifest: &PackageManifest,
    elements: &[ElementSchema],
) -> Option<EcoVec<AggregateDecl>> {
    let every_field: EcoVec<Name> = {
        let mut fields: EcoVec<Name> = EcoVec::new();
        for field in elements.iter().flat_map(|e| e.fields.iter()) {
            if !fields.contains(&field.name) {
                fields.push(field.name.clone());
            }
        }
        fields
    };
    let mut out = EcoVec::new();
    let mut aggregates_ok = true;
    for aggregate in &manifest.aggregates {
        let fields = match &aggregate.reads {
            None => every_field.clone(),
            Some(fields) => {
                let mut known = EcoVec::new();
                for field in fields {
                    if !every_field.contains(&field.v)
                        && !folio_component::UNIVERSAL_FIELDS.contains(&field.v.as_str())
                    {
                        diag::report(
                            db,
                            prefixed(
                                name,
                                Diagnostic::error(
                                    field.span,
                                    eco_format!(
                                        "aggregate `{}` reads `{}`, which no element of the \
                                         package has",
                                        aggregate.name.v,
                                        field.v
                                    ),
                                ),
                            ),
                        );
                        aggregates_ok = false;
                    } else if !known.contains(&field.v) {
                        known.push(field.v.clone());
                    }
                }
                known
            }
        };
        out.push(AggregateDecl::new(aggregate.name.v.clone()).reading(fields));
    }
    aggregates_ok.then_some(out)
}

/// The keys of an instance's dictionary ([`instance_value`]) that are not
/// fields, so a package's elements may not have fields of these names.
const RESERVED_KEYS: [&str; 2] = ["element", "index"];

/// A diagnostic about a package's manifest, named after the package.
fn prefixed(name: &ComponentName, mut diagnostic: Diagnostic) -> Diagnostic {
    diagnostic.message = eco_format!("package `{name}`: {}", diagnostic.message);
    diagnostic
}

/// The component that hosts a package: its declarations. Its lints and
/// aggregates are functions of the package that the core calls with the
/// database ([`lint`], [`aggregate`]), so the component's own calls return
/// none.
struct PackageComponent {
    manifest: ComponentManifest,
    declarations: Declarations,
    dynamic: Vec<dynamic::DynamicElement>,
}

impl Component for PackageComponent {
    fn manifest(&self) -> ComponentManifest {
        self.manifest.clone()
    }

    fn declarations(&self) -> Declarations {
        self.declarations.clone()
    }

    fn runtime(&self, element: &str) -> Option<&dyn RuntimeBehaviour> {
        self.dynamic
            .iter()
            .find(|d| d.element.as_str() == element)
            .map(|d| d as &dyn RuntimeBehaviour)
    }
}

/// Whether a hosted component is a package's.
pub fn is_package(db: &dyn Db, project: Project, component: &Registered) -> bool {
    packages(db, project)
        .iter()
        .any(|p| p.registered.name() == component.name())
}

/// Whether a component is a package that uses the component `name`
/// (`package.uses`, D-1338-1), whose elements its lints then read too.
pub(crate) fn is_used(
    db: &dyn Db,
    project: Project,
    component: &Registered,
    name: &ComponentName,
) -> bool {
    packages(db, project)
        .iter()
        .filter(|p| p.registered.name() == component.name())
        .any(|p| p.manifest.uses.iter().any(|used| used.v == *name))
}

/// Whether a component is a package with lints of elements of the
/// components it uses.
pub(crate) fn lints_used(db: &dyn Db, project: Project, component: &Registered) -> bool {
    packages(db, project)
        .iter()
        .filter(|p| p.registered.name() == component.name())
        .any(|p| !p.manifest.uses.is_empty() && !p.manifest.lints.is_empty())
}

/// Runs the lints of the package with namespace `namespace` over a view of
/// its instances (SPEC §3.2, D-1148-1): for each lint, the function it
/// names, of the package's entry file, is called with each instance of its
/// element, in document order, as a dictionary: the instance's fields by
/// name, `element` (its element's name, unqualified, or qualified for one of
/// a component the package uses, `exam.part`; D-1338-1), `label` (its label,
/// or `none`), and each of its parts (its body,
/// slots and content fields) as `none` when it holds no content and as an
/// array of the instances inside it, of the package and the components it
/// uses, otherwise, each such a
/// dictionary too. The function returns `none`, a message, or an array of
/// messages, where a message is a string (a warning) or a dictionary with
/// `message` and optionally `severity` (`"warning"` or `"error"`),
/// `field` (a field of the element), `hint` (a string) and `related` (an
/// array of `(at: instance, message: ..)`, `at` an instance inside the one
/// checked, as its dictionary, D-1588-2). What it cannot evaluate, or a
/// value of another kind, is an error in the package.
pub fn lint(
    db: &dyn Db,
    project: Project,
    namespace: &Name,
    view: &InstanceTree,
) -> EcoVec<LintDiagnostic> {
    let packages = packages(db, project);
    let Some(package) = packages.iter().find(|p| &p.namespace() == namespace) else {
        return EcoVec::new();
    };
    let name = &package.manifest.name.v;
    let mut out = EcoVec::new();
    for lint in &package.manifest.lints {
        let instances: Vec<&Instance> = view
            .iter()
            .filter(|i| {
                let namespace = i.name.namespace.as_ref();
                lint.elements.iter().any(|e| {
                    i.name.name == e.v.name
                        && namespace.is_some_and(|n| match &e.v.namespace {
                            Some(named) => named == n,
                            None => n == &package.namespace(),
                        })
                })
            })
            .collect();
        if instances.is_empty() {
            continue;
        }
        for instance in instances {
            let arg = instance_value(instance, namespace);
            let result = crate::eval::call_package_function(
                db,
                project,
                &package.entry,
                lint.function.v.as_str(),
                arg,
            );
            let value = match result {
                Ok(value) => value,
                Err(mut error) => {
                    error.message =
                        eco_format!("lint `{}.{}`: {}", namespace, lint.name.v, error.message);
                    if error.span.is_detached() {
                        error.span = lint.function.span;
                    }
                    diag::report(db, prefixed(name, error));
                    // One report per lint is enough.
                    break;
                }
            };
            let schema = component_host(db, project).as_ref().and_then(|host| {
                host.components()
                    .find(|c| instance.name.namespace == Some(c.manifest.namespace()))?
                    .element(instance.name.name.as_str())
            });
            match messages(lint, instance, namespace, &value, schema) {
                Ok(found) => out.extend(found),
                Err(message) => {
                    diag::report(
                        db,
                        prefixed(
                            name,
                            Diagnostic::error(
                                lint.function.span,
                                eco_format!("lint `{}.{}`: {message}", namespace, lint.name.v),
                            )
                            .with_hint(
                                "a lint function returns `none`, a message, or an array of \
                                 messages: strings, or dictionaries with `message`, \
                                 `severity`, `field`, `hint` and `related`",
                            ),
                        ),
                    );
                    break;
                }
            }
        }
    }
    out
}

/// The value of aggregate `name` of the package with namespace `namespace`
/// over a view of its instances (SPEC §3.4, #1562): the function the
/// aggregate names, of the package's entry file, is called with an array of
/// the package's instances that no other of its instances holds, in
/// document order, each the dictionary a lint receives ([`lint`]), the
/// instances inside its parts within it. The function returns the value
/// as plain data: a number or a string shows where content calls the
/// aggregate (`#house.callout-count()`), and `none` is no value. What it cannot
/// evaluate, or a value without a plain form, such as content or a
/// function, is an error in the package.
pub fn aggregate(
    db: &dyn Db,
    project: Project,
    namespace: &Name,
    name: &Name,
    view: &InstanceTree,
) -> Option<Plain> {
    let packages = packages(db, project);
    let package = packages.iter().find(|p| &p.namespace() == namespace)?;
    let decl = package
        .manifest
        .aggregates
        .iter()
        .find(|a| &a.name.v == name)?;
    let package_name = &package.manifest.name.v;
    // The roots numbered in one sequence, so `index` tells every instance
    // the function is given apart.
    let mut index = 0;
    let arg = Value::Array(
        view.roots
            .iter()
            .map(|root| instance_numbered(root, namespace, &mut index))
            .collect::<Array>(),
    );
    let report = |message: EcoString| {
        diag::report(
            db,
            prefixed(
                package_name,
                Diagnostic::error(
                    decl.function.span,
                    eco_format!("aggregate `{namespace}.{name}`: {message}"),
                )
                .with_hint(
                    "an aggregate function returns a number, a string or other plain data, \
                     or `none` for no value",
                ),
            ),
        );
    };
    let value = match crate::eval::call_package_function(
        db,
        project,
        &package.entry,
        decl.function.v.as_str(),
        arg,
    ) {
        Ok(value) => value,
        Err(mut error) => {
            error.message = eco_format!("aggregate `{namespace}.{name}`: {}", error.message);
            if error.span.is_detached() {
                error.span = decl.function.span;
            }
            diag::report(db, prefixed(package_name, error));
            return None;
        }
    };
    match value {
        Value::None => None,
        value => match crate::eval::plain(&value) {
            Some(plain) => Some(plain),
            None => {
                report(eco_format!("a {} is not plain data", value.type_name()));
                None
            }
        },
    }
}

/// The lint diagnostics a lint function's result gives for an instance.
fn messages(
    lint: &PackageLint,
    instance: &Instance,
    namespace: &Name,
    value: &Value,
    schema: Option<&ElementSchema>,
) -> Result<Vec<LintDiagnostic>, EcoString> {
    let one = |value: &Value| -> Result<LintDiagnostic, EcoString> {
        match value {
            Value::Str(message) => Ok(LintDiagnostic::warning(
                lint.name.v.clone(),
                instance.location,
                message.clone(),
            )),
            Value::Dict(dict) => {
                let Some(Value::Str(message)) = dict.get("message") else {
                    return Err("a message dictionary has no string `message`".into());
                };
                let mut found = match dict.get("severity") {
                    None | Some(Value::None) => LintDiagnostic::warning(
                        lint.name.v.clone(),
                        instance.location,
                        message.clone(),
                    ),
                    Some(Value::Str(s)) if s == "warning" => LintDiagnostic::warning(
                        lint.name.v.clone(),
                        instance.location,
                        message.clone(),
                    ),
                    Some(Value::Str(s)) if s == "error" => LintDiagnostic::error(
                        lint.name.v.clone(),
                        instance.location,
                        message.clone(),
                    ),
                    Some(other) => {
                        return Err(eco_format!(
                            "`severity` is `\"warning\"` or `\"error\"`, not {}",
                            other.repr()
                        ));
                    }
                };
                for (key, _) in dict.iter() {
                    if !["message", "severity", "field", "hint", "related"].contains(&key.as_str())
                    {
                        return Err(eco_format!("a message dictionary has no key `{key}`"));
                    }
                }
                // A hint, and other places the message names (D-1588-2).
                match dict.get("hint") {
                    None | Some(Value::None) => {}
                    Some(Value::Str(hint)) => found = found.with_hint(hint.clone()),
                    Some(other) => {
                        return Err(eco_format!("`hint` is a string, not {}", other.repr()));
                    }
                }
                match dict.get("related") {
                    None | Some(Value::None) => {}
                    Some(Value::Array(items)) => {
                        for item in items.as_slice() {
                            let (at, message) = match item {
                                Value::Dict(item) => (item.get("at"), item.get("message")),
                                _ => (None, None),
                            };
                            let (Some(at), Some(Value::Str(message))) = (at, message) else {
                                return Err(eco_format!(
                                    "an item of `related` is a dictionary with `at`, an instance \
                                     the lint was given, and a string `message`, not {}",
                                    item.repr()
                                ));
                            };
                            let Some(place) = instance_in(instance, namespace, at) else {
                                return Err(
                                    "`at` in `related` is not an instance inside the one checked"
                                        .into(),
                                );
                            };
                            found = found.with_related(place.location, message.clone());
                        }
                    }
                    Some(other) => {
                        return Err(eco_format!(
                            "`related` is an array of places, not {}",
                            other.repr()
                        ));
                    }
                }
                match dict.get("field") {
                    None | Some(Value::None) => {}
                    Some(Value::Str(field)) => {
                        let known = schema.is_some_and(|s| s.field(field).is_some())
                            || folio_component::UNIVERSAL_FIELDS.contains(&field.as_str());
                        match Name::new(field) {
                            Some(name) if known => found = found.with_field(name),
                            _ => {
                                return Err(eco_format!(
                                    "`{}` has no field `{field}`",
                                    instance.name.name
                                ));
                            }
                        }
                    }
                    Some(other) => {
                        return Err(eco_format!(
                            "`field` is a field's name, not {}",
                            other.repr()
                        ));
                    }
                }
                Ok(found)
            }
            other => Err(eco_format!(
                "a message is a string or a dictionary, not {}",
                other.repr()
            )),
        }
    };
    match value {
        Value::None => Ok(Vec::new()),
        Value::Array(items) => items.as_slice().iter().map(one).collect(),
        other => Ok(vec![one(other)?]),
    }
}

/// The instance, `instance` or one inside it, whose dictionary `value`
/// ([`instance_value`]) is, by its `index` and `element`: where a lint's
/// related place is.
fn instance_in<'a>(
    instance: &'a Instance,
    namespace: &Name,
    value: &Value,
) -> Option<&'a Instance> {
    let mut index = 0;
    instance_found(instance, namespace, value, &mut index)
}

/// [`instance_in`] from the instance numbered `index`.
fn instance_found<'a>(
    instance: &'a Instance,
    namespace: &Name,
    value: &Value,
    index: &mut i64,
) -> Option<&'a Instance> {
    let Value::Dict(dict) = value else {
        return None;
    };
    let own = *index;
    *index += 1;
    // By its number and element alone: a whole dictionary need not equal
    // itself (a NaN field).
    if dict.get("index") == Some(&Value::Int(own))
        && dict.get("element") == Some(&Value::Str(element_key(instance, namespace)))
    {
        return Some(instance);
    }
    instance
        .children()
        .find_map(|child| instance_found(child, namespace, value, index))
}

/// The name of an instance's element as a function of the package with
/// namespace `namespace` reads it: unqualified for one of its own, and
/// qualified for one of a component it uses (`exam.part`; D-1338-1).
fn element_key(instance: &Instance, namespace: &Name) -> EcoString {
    if is_own(&instance.name, namespace) {
        instance.name.name.as_str().into()
    } else {
        eco_format!("{}", instance.name)
    }
}

/// Whether a name, in a manifest or of an instance, is of an element of
/// the package with namespace `namespace`.
fn is_own(name: &QualifiedName, namespace: &Name) -> bool {
    name.namespace.as_ref().is_none_or(|n| n == namespace)
}

/// An instance as the dictionary a lint function of the package with
/// namespace `namespace` receives.
fn instance_value(instance: &Instance, namespace: &Name) -> Value {
    instance_numbered(instance, namespace, &mut 0)
}

/// [`instance_value`], numbering the instances from `index` on.
fn instance_numbered(instance: &Instance, namespace: &Name, index: &mut i64) -> Value {
    let own = *index;
    *index += 1;
    let mut pairs: Vec<(EcoString, Value)> =
        Vec::with_capacity(instance.fields.len() + instance.parts.len() + 3);
    for (name, value) in &instance.fields {
        pairs.push((name.as_str().into(), from_plain(value)));
    }
    for part in &instance.parts {
        let value = if part.empty {
            Value::None
        } else {
            Value::Array(
                part.children
                    .iter()
                    .map(|child| instance_numbered(child, namespace, index))
                    .collect::<Array>(),
            )
        };
        pairs.push((part.name.as_str().into(), value));
    }
    // The element's name ([`element_key`]): an aggregate's instances are of
    // several elements. No field of a package's element is named
    // `element` ([`read_package`]).
    pairs.push((
        "element".into(),
        Value::Str(element_key(instance, namespace)),
    ));
    // Its number in document order within the instance the function was
    // given, which is 0: what tells look-alike instances apart (D-1588-2).
    pairs.push(("index".into(), Value::Int(own)));
    if pairs.iter().all(|(key, _)| key != "label") {
        let label = match &instance.label {
            Some(label) => Value::Label(label.clone()),
            None => Value::None,
        };
        pairs.push(("label".into(), label));
    }
    Value::Dict(pairs.into_iter().collect())
}

/// A component's plain value as a script's.
pub(crate) fn from_plain(value: &Plain) -> Value {
    use crate::eval::{Angle, Duration, Fraction, Length};
    match value {
        Plain::None => Value::None,
        Plain::Auto => Value::Auto,
        Plain::Bool(b) => Value::Bool(*b),
        Plain::Int(i) => Value::Int(*i),
        Plain::Number(n) => Value::Float(*n),
        Plain::Str(s) => Value::Str(s.clone()),
        Plain::Keyword(k) => Value::Str(k.as_str().into()),
        Plain::Length(abs) => Value::Length(Length::abs(*abs)),
        Plain::Em(em) => Value::Length(Length::em(*em)),
        Plain::Ratio(r) => Value::Ratio(*r),
        Plain::Color(c) => Value::Color(*c),
        Plain::Duration(d) => Value::Duration(Duration(*d)),
        Plain::Angle(a) => Value::Angle(Angle(*a)),
        Plain::Fraction(f) => Value::Fraction(Fraction(*f)),
        Plain::Call(..) => Value::None,
        Plain::Array(items) => Value::Array(items.iter().map(from_plain).collect::<Array>()),
        Plain::Dict(pairs) => {
            let mut dict = Dict::new();
            for (k, v) in pairs {
                dict.insert(k.as_str().into(), from_plain(v));
            }
            Value::Dict(dict)
        }
    }
}
