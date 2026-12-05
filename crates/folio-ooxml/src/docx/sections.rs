//! Sections (SPEC §11.2): the page size and margins of the document's one
//! section, written as the body's last `w:sectPr`. Page masters as
//! sections, with their headers and footers, are #980's.

use crate::xml::XmlWriter;

/// A page size and margins, in twentieths of a point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PageSetup {
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
    /// The top margin.
    pub top: u32,
    /// The right margin.
    pub right: u32,
    /// The bottom margin.
    pub bottom: u32,
    /// The left margin.
    pub left: u32,
}

impl Default for PageSetup {
    /// A4 with one-inch margins.
    fn default() -> Self {
        Self {
            width: 11_906,
            height: 16_838,
            top: 1_440,
            right: 1_440,
            bottom: 1_440,
            left: 1_440,
        }
    }
}

impl PageSetup {
    /// The width between the margins.
    pub fn text_width(&self) -> u32 {
        self.width.saturating_sub(self.left + self.right)
    }
}

/// Writes a section's properties: its page size and margins, its header
/// and footer half an inch from the edge, or at the margin where that is
/// less.
pub(crate) fn write_section(w: &mut XmlWriter, page: &PageSetup) {
    w.start("w:sectPr", &[]);
    w.empty(
        "w:pgSz",
        &[
            ("w:w", &page.width.to_string()),
            ("w:h", &page.height.to_string()),
        ],
    );
    let header = page.top.min(708).to_string();
    let footer = page.bottom.min(708).to_string();
    w.empty(
        "w:pgMar",
        &[
            ("w:top", &page.top.to_string()),
            ("w:right", &page.right.to_string()),
            ("w:bottom", &page.bottom.to_string()),
            ("w:left", &page.left.to_string()),
            ("w:header", &header),
            ("w:footer", &footer),
            ("w:gutter", "0"),
        ],
    );
    w.end("w:sectPr");
}
