//! Sections (SPEC §11.2): the document's one section, with the page size
//! and margins of its page master. Page masters as sections, with their
//! headers and footers, are #980's: until then, a document with other
//! masters, or with headers and footers, is warned of once.

use folio_core::db::{Build, Db};
use folio_core::layout::PageMaster;
use folio_core::style::Styled;
use folio_ooxml::docx::PageSetup;

use super::styles::twips;
use super::warn_unsupported;

/// The page of the document's section: its master's size and margins.
pub(super) fn page_setup(db: &dyn Db, build: Build<'_>, styled: &Styled) -> PageSetup {
    let props = &*styled.properties;
    let master = PageMaster::of(&styled.page, props);
    // Another page, or headers and footers, which sections will carry. A
    // master that only names the same page, such as the built-in `blank`
    // one, changes nothing.
    let furnished = |style: &folio_core::style::ComputedStyle| {
        !matches!(
            style.value(props, props.builtin("content")),
            None | Some(folio_component::Value::None | folio_component::Value::Auto)
        )
    };
    if styled.masters.iter().any(|m| {
        PageMaster::of(&m.page, props) != master || furnished(&m.header) || furnished(&m.footer)
    }) {
        warn_unsupported(
            db,
            build,
            "Word gets the document's own page master as its one section, without headers or \
             footers, until page masters become sections",
        );
    }
    let body = master.body;
    let size = master.size;
    let bottom = size.height - body.origin.y - body.size.height;
    // Word's pages are 1 to 22 inches a side.
    let side = |pt: folio_component::Abs| twips(pt).clamp(1_440, 31_680);
    PageSetup {
        width: side(size.width),
        height: side(size.height),
        top: twips(body.origin.y),
        right: twips(master.far),
        bottom: twips(bottom),
        left: twips(body.origin.x),
    }
}
