//! The export report (SPEC §2.5, §5.5, §11.2): what a DOCX or PPTX file
//! could not say as Office says it.
//!
//! A writer collects five kinds of item: properties with no Office
//! equivalent, which the file leaves out; direct formatting it had to use;
//! drawings asked for as shapes and written as pictures, with why; the
//! fonts the file's recipients need; and, for DOCX, where each of the
//! document's styles landed (the mapping report of SPEC §11.2): defined
//! by Folio, or reused from the document's Word template. Items are kept
//! once each, in the order first reported, so the report is the same on
//! every run.

use std::collections::BTreeMap;

use crate::provenance::ProvenanceId;

/// Why a writer formatted content directly rather than through a style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum DirectReason {
    /// A content override in local mode (SPEC §5.4).
    ContentOverride,
    /// The property has no Word style or PowerPoint placeholder equivalent
    /// (anchors, table widths, section settings, a paragraph's numbering
    /// reference).
    NoStyleEquivalent,
    /// The element that sets the property has no `export-name`, so no
    /// style of its own (SPEC §11.2): giving it one in a stylesheet makes
    /// the formatting a style.
    NoExportName,
}

/// What a style of the mapping report styles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum ReportStyleKind {
    /// Paragraphs.
    Paragraph,
    /// Runs.
    Character,
    /// Tables.
    Table,
}

/// Where a style of the mapping report landed (SPEC §11.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum StyleOrigin {
    /// Folio defines it in the file.
    Folio,
    /// The document's Word template has a style of its name, which the
    /// file reuses in its place.
    Template,
}

/// One item of the report.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ReportItem {
    /// A property that Office cannot express, left out of the file.
    Unsupported {
        /// The property's name, as stylesheets write it.
        property: String,
        /// The element it was set on.
        element: String,
        /// How many times it was left out.
        count: u32,
        /// Where it was first met with a known source.
        first: Option<ProvenanceId>,
    },
    /// A property written as direct formatting.
    Direct {
        /// The property's name.
        property: String,
        /// The element it was set on.
        element: String,
        /// Why it is direct.
        reason: DirectReason,
        /// How many times.
        count: u32,
        /// Where it was first met with a known source.
        first: Option<ProvenanceId>,
    },
    /// Where one of the document's styles landed (the mapping report,
    /// SPEC §11.2).
    Style {
        /// The style's name, as the document's export names give it.
        name: String,
        /// What it styles.
        kind: ReportStyleKind,
        /// Whether Folio defines it or the template's style is reused.
        origin: StyleOrigin,
        /// Its id in the file: the template's style's, for a reused one.
        id: String,
        /// The id of the style it is based on in the file, if any.
        based_on: Option<String>,
        /// For a style Folio defines, the properties it records beyond
        /// the style it is based on; for a reused one, the properties
        /// whose values in the document's stylesheets differ from the
        /// template's, which the file shows as the template has them. As
        /// stylesheets name them.
        differences: Vec<String>,
    },
    /// A drawing asked for as editable shapes (SPEC §9.4) and written as
    /// its picture, because it holds something the shapes writer cannot
    /// express ([`crate::shapes::coverage`]).
    Picture {
        /// The drawing's element.
        element: String,
        /// Why, as the writer's check says it.
        reason: String,
        /// How many drawings, for this element and reason.
        count: u32,
        /// Where it was first met with a known source.
        first: Option<ProvenanceId>,
    },
    /// A font the file uses, which recipients need unless it is embedded.
    Font {
        /// The family.
        family: String,
        /// Whether the file embeds it (SPEC §2.5).
        embedded: bool,
    },
}

/// The report of one written file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExportReport {
    items: Vec<ReportItem>,
    index: BTreeMap<(u8, String, String, u8), usize>,
}

impl ExportReport {
    /// An empty report.
    pub fn new() -> Self {
        Self::default()
    }

    /// Reports a property left out because Office cannot express it. Its
    /// place is the first one given that is not `None`; so for
    /// [`Self::direct`].
    pub fn unsupported(&mut self, property: &str, element: &str, at: Option<ProvenanceId>) {
        let key = (0, property.to_owned(), element.to_owned(), 0);
        match self.index.get(&key) {
            Some(&i) => {
                if let ReportItem::Unsupported { count, first, .. } = &mut self.items[i] {
                    *count += 1;
                    // Where it was first met with a known source.
                    if first.is_none() {
                        *first = at;
                    }
                }
            }
            None => self.push(
                key,
                ReportItem::Unsupported {
                    property: property.to_owned(),
                    element: element.to_owned(),
                    count: 1,
                    first: at,
                },
            ),
        }
    }

    /// Reports a property written as direct formatting.
    pub fn direct(
        &mut self,
        property: &str,
        element: &str,
        reason: DirectReason,
        at: Option<ProvenanceId>,
    ) {
        let key = (1, property.to_owned(), element.to_owned(), reason as u8);
        match self.index.get(&key) {
            Some(&i) => {
                if let ReportItem::Direct { count, first, .. } = &mut self.items[i] {
                    *count += 1;
                    // Where it was first met with a known source.
                    if first.is_none() {
                        *first = at;
                    }
                }
            }
            None => self.push(
                key,
                ReportItem::Direct {
                    property: property.to_owned(),
                    element: element.to_owned(),
                    reason,
                    count: 1,
                    first: at,
                },
            ),
        }
    }

    /// Reports a drawing written as its picture where shapes were asked
    /// for, and why: the [`crate::shapes::Uncovered`] reason of its
    /// check, at its provenance.
    pub fn picture(&mut self, element: &str, reason: &str, at: Option<ProvenanceId>) {
        let key = (4, element.to_owned(), reason.to_owned(), 0);
        match self.index.get(&key) {
            Some(&i) => {
                if let ReportItem::Picture { count, first, .. } = &mut self.items[i] {
                    *count += 1;
                    if first.is_none() {
                        *first = at;
                    }
                }
            }
            None => self.push(
                key,
                ReportItem::Picture {
                    element: element.to_owned(),
                    reason: reason.to_owned(),
                    count: 1,
                    first: at,
                },
            ),
        }
    }

    /// Reports a font the file uses. A font reported as embedded once stays
    /// embedded.
    pub fn font(&mut self, family: &str, embedded: bool) {
        let key = (2, family.to_owned(), String::new(), 0);
        match self.index.get(&key) {
            Some(&i) => {
                if let ReportItem::Font { embedded: e, .. } = &mut self.items[i] {
                    *e |= embedded;
                }
            }
            None => self.push(
                key,
                ReportItem::Font {
                    family: family.to_owned(),
                    embedded,
                },
            ),
        }
    }

    /// Reports where one of the document's styles landed. A style is
    /// reported once, by kind and name.
    pub fn style(
        &mut self,
        name: &str,
        kind: ReportStyleKind,
        origin: StyleOrigin,
        id: &str,
        based_on: Option<String>,
        differences: Vec<String>,
    ) {
        let key = (3, name.to_owned(), String::new(), kind as u8);
        if self.index.contains_key(&key) {
            return;
        }
        self.push(
            key,
            ReportItem::Style {
                name: name.to_owned(),
                kind,
                origin,
                id: id.to_owned(),
                based_on,
                differences,
            },
        );
    }

    /// The mapping report: where each of the document's styles landed, in
    /// the order reported.
    pub fn styles(&self) -> impl Iterator<Item = &ReportItem> {
        self.items
            .iter()
            .filter(|item| matches!(item, ReportItem::Style { .. }))
    }

    fn push(&mut self, key: (u8, String, String, u8), item: ReportItem) {
        self.index.insert(key, self.items.len());
        self.items.push(item);
    }

    /// The items, in the order first reported.
    pub fn items(&self) -> &[ReportItem] {
        &self.items
    }

    /// The families recipients need: those the file uses and does not
    /// embed, in the order first reported.
    pub fn fonts_needed(&self) -> impl Iterator<Item = &str> {
        self.items.iter().filter_map(|item| match item {
            ReportItem::Font {
                family,
                embedded: false,
            } => Some(family.as_str()),
            _ => None,
        })
    }

    /// Whether the report has no item.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_each_item_once() {
        let mut r = ExportReport::new();
        r.unsupported("baseline-grid", "page", None);
        r.unsupported("baseline-grid", "page", Some(ProvenanceId(4)));
        r.unsupported("baseline-grid", "page", Some(ProvenanceId(9)));
        r.direct(
            "numbering",
            "question",
            DirectReason::NoStyleEquivalent,
            None,
        );
        r.font("Calibri", false);
        r.font("Source Sans 3", false);
        r.font("Source Sans 3", true);
        assert_eq!(r.items().len(), 4);
        assert_eq!(
            r.items()[0],
            ReportItem::Unsupported {
                property: "baseline-grid".into(),
                element: "page".into(),
                count: 3,
                first: Some(ProvenanceId(4)),
            }
        );
        assert_eq!(r.fonts_needed().collect::<Vec<_>>(), ["Calibri"]);
    }

    #[test]
    fn keeps_a_picture_for_shapes_once_per_element_and_reason() {
        let mut r = ExportReport::new();
        let why = "a label holding an image";
        r.picture("draw", why, None);
        r.picture("draw", why, Some(ProvenanceId(3)));
        r.picture("plot", why, Some(ProvenanceId(5)));
        assert_eq!(
            r.items(),
            [
                ReportItem::Picture {
                    element: "draw".into(),
                    reason: why.into(),
                    count: 2,
                    first: Some(ProvenanceId(3)),
                },
                ReportItem::Picture {
                    element: "plot".into(),
                    reason: why.into(),
                    count: 1,
                    first: Some(ProvenanceId(5)),
                },
            ]
        );
    }
}
