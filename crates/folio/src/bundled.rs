//! First-party components the compiler carries as packages (SPEC §3.4,
//! decision D-1588-1).
//!
//! A first-party component may be written as a package, in Folio's own
//! language and stylesheets, rather than in Rust. The compiler then carries
//! the package's files, and every world holds them under the package's
//! root (`@exam` for `exam`), where the core reads them as it reads a
//! package a host serves ([`crate::served`]). A project declares such a
//! component as it declares any first-party one, without a source (`exam =
//! {}`): it is versioned with the compiler, so it is neither locked in
//! `folio.lock` nor checked against a version. Nothing changes its files in
//! a world ([`crate::World::is_bundled`]): a host cannot serve a package of
//! its name, the loader leaves out a project's own files under its root, and
//! `folio fmt` leaves its files as they are.

/// A first-party component carried as a package: its name and its files,
/// by their paths in the package (`folio-package.toml`, `lib.fol`).
#[derive(Debug, Copy, Clone)]
pub struct BundledPackage {
    /// The component's name, a first-party component's
    /// (`folio_core::project::FIRST_PARTY_COMPONENTS`).
    pub name: &'static str,
    /// The names of the elements its content files declare, in the order
    /// they are declared, from its entry file through the files it imports
    /// and includes. A project that does not declare the component is told
    /// to declare it where it uses one (D-1557-1), from this list, so that
    /// the package's files are never parsed in such a project (#1623).
    pub elements: &'static [&'static str],
    /// Its files, by their paths in the package, with their contents.
    pub files: &'static [(&'static str, &'static [u8])],
}

/// The first-party components the compiler carries as packages, which
/// every world has unless its builder sets others
/// ([`crate::WorldBuilder::bundled_packages`]). None yet: the exam becomes
/// one (#1588).
pub const PACKAGES: &[BundledPackage] = &[EXAM];

/// The exam written as a package (SPEC §13.1, #1588), beside the native
/// component it is to replace: a world that leaves the native `exam` out
/// of its components and bundles this uses it.
pub const EXAM: BundledPackage = BundledPackage {
    name: "exam",
    elements: &["question", "part", "answer", "mark", "markscheme-note"],
    files: &[
        (
            "folio-package.toml",
            include_bytes!("../packages/exam/folio-package.toml"),
        ),
        ("lib.fol", include_bytes!("../packages/exam/lib.fol")),
        ("exam.fsty", include_bytes!("../packages/exam/exam.fsty")),
        ("office.fol", include_bytes!("../packages/exam/office.fol")),
        (
            "template/folio.toml",
            include_bytes!("../packages/exam/template/folio.toml"),
        ),
        (
            "template/main.fol",
            include_bytes!("../packages/exam/template/main.fol"),
        ),
        (
            "template/styles/exam.fsty",
            include_bytes!("../packages/exam/template/styles/exam.fsty"),
        ),
    ],
};
