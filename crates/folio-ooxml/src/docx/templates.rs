//! The generic export of render templates (SPEC §5.3, §11.2, #983)
//! needs no writer of its own: the DOCX target writes a template's text
//! in a paragraph style framed and filled by its borders and shading
//! ([`super::ParagraphBorders`]), a header and a body as a one-cell table
//! and grids and rows as tables ([`super::tables`]), and graphic
//! primitives as pictures ([`super::drawing`]).
