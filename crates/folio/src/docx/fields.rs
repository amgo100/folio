//! Fields (SPEC §11.2): figure, table and equation numbers as `SEQ`
//! fields (#107), cross-references and contents as bookmarks with `REF`,
//! `PAGEREF` and `TOC` fields (#108), written with
//! [`folio_ooxml::docx::fields::write_field`] and Folio's numbers as their
//! cached results.
//!
//! Until then, numbers, references and page references are the text the
//! text stage sets, which is what the fields would show.
