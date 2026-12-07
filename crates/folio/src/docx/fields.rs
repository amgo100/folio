//! Fields (SPEC §11.2): figure numbers are `SEQ` fields with Folio's
//! numbers as their cached results, written by [`super::numbering`]
//! (`seq_field`, which a display equation's number calls too), with
//! [`folio_ooxml::docx::fields::seq`]; cross-references and contents as
//! bookmarks with `REF`, `PAGEREF` and `TOC` fields are to come (#108),
//! written with [`folio_ooxml::docx::fields::write_field`].
//!
//! Until then, references and page references are the text the text
//! stage sets, which is what the fields would show.
