//! Components reach the compiler only through `folio-component`, so it must not
//! depend on the core, the writers or the `folio` library (SPEC §2.2, §3).
//!
//! The check walks the normal and build dependencies of `folio-component`, on
//! every target and with all features, and fails on any workspace crate that
//! is not listed in [`ALLOWED`]. Dev-dependencies are exempt: the conformance
//! suite runs against `folio`.

#[path = "../support/workspace_tree.rs"]
mod workspace_tree;

/// Workspace crates that `folio-component` may depend on. SPEC §2.2 allows
/// `folio-text` and `folio-draw` (glyph runs and graphic primitives), the
/// latter once it is split out of the core crate; their own dependencies are
/// checked too.
const ALLOWED: &[&str] = &["folio-text", "folio-draw"];

#[test]
fn folio_component_depends_on_no_core_crate() {
    let forbidden = workspace_tree::forbidden_crates("folio-component", ALLOWED, &[]);
    assert!(
        forbidden.is_empty(),
        "folio-component must not depend on these workspace crates: {forbidden:?}\n\
         Move the shared types into folio-component instead (SPEC §2.2)."
    );
}
