//! `numbering.xml` (SPEC §11.2): multi-level lists linked to their styles,
//! with a list instance at each gap of a numbering group (#107).
//!
//! Not written yet: a list item's marker is text at the start of its
//! paragraph, and its depth an indent of [`LIST_INDENT`] a level.

/// The indent of a list's items for each level they are nested, in
/// twentieths of a point (a quarter of an inch), until `numbering.xml`
/// indents them (#107).
pub const LIST_INDENT: i32 = 360;
