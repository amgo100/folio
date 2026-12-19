//! What a screen reader reads of an editor's pages (SPEC §12.4, #164):
//! each page's accessible mirror, read from the build's structure as the
//! pages are laid out (`folio::mirror`).

use serde_json::Value;

use crate::pages::EditPages;

impl EditPages {
    /// Page `page`'s mirror: `[{ role, level, text, place }]` in the order
    /// the page draws its nodes, `role` one of `title`, `heading`,
    /// `paragraph`, `listitem`, `caption`, `note`, `code`, `columnheader`,
    /// `cell`, `figure`, `formula` and `text`, `level` a heading's level or
    /// a list item's depth, `text` what is read (a figure's alt text, a
    /// formula's reading), `place` `{ path, start, end }` where its element
    /// is written, or `null`; `null` past the last page.
    pub fn mirror(&self, page: usize) -> Value {
        self.mirror.page_json(page)
    }
}
