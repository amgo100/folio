//! A first-party component reaches the compiler only through
//! `folio-component` (SPEC §2.2, §3), so it depends on no other workspace
//! crate but those `folio-component` may depend on.
//!
//! Every component crate's tests include this file as their module
//! `dependency_direction`. The check walks the normal and build dependencies
//! of the crate that includes it, on every target and with all features, and
//! fails on any workspace crate that is not listed in [`ALLOWED`].
//! Dev-dependencies are exempt: the tests build documents with `folio`.

#[path = "workspace_tree.rs"]
mod workspace_tree;

use workspace_tree::forbidden_crates;

/// The component whose tests include this file.
const COMPONENT: &str = env!("CARGO_PKG_NAME");

/// Workspace crates that may be in a component's dependency tree: the
/// component interface, and the crates it may itself depend on (SPEC §2.2).
const ALLOWED: &[&str] = &["folio-component", "folio-text", "folio-draw"];

/// The one workspace crate a component may depend on directly.
const DIRECT: &str = "folio-component";

#[test]
fn the_component_depends_only_on_the_interface() {
    // Its whole tree holds no workspace crate but the interface's.
    let forbidden = forbidden_crates(COMPONENT, ALLOWED, &[]);
    assert!(
        forbidden.is_empty(),
        "{COMPONENT} must not depend on these workspace crates: {forbidden:?}\n\
         A component uses only the interface of folio-component (SPEC §2.2)."
    );

    // And it reaches `folio-text` and `folio-draw`, if at all, only
    // through `folio-component`.
    let forbidden = forbidden_crates(COMPONENT, &[DIRECT], &["--depth", "1"]);
    assert!(
        forbidden.is_empty(),
        "{COMPONENT} must depend directly on no workspace crate but \
         folio-component: {forbidden:?} (SPEC §2.2)"
    );
}
