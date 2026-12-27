//! The numbers of pages (SPEC §7.1, D-881-1): each page's place among the
//! pages with its `page-numbering`, written as that pattern says.
//!
//! The counts are in the furniture part of the flow state (§2.3): they
//! follow from the masters of the pages before, and decide no break.

use ecow::{EcoString, eco_format};

use crate::resolve::PagePattern;

/// The number of a page, as `page-number()`, page-number references,
/// outlines and the PDF's page labels show it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PageNumber {
    /// The `page-numbering` it is written in, such as `"i"`; `None` for a
    /// page without a number (`page-numbering: none`).
    pub numbering: Option<EcoString>,
    /// Its place, counted from 1, among the pages with that numbering; 0
    /// for a page without a number.
    pub count: usize,
}

impl PageNumber {
    /// The number of a page counted with every page before it: `4`.
    pub fn plain(count: usize) -> Self {
        Self {
            numbering: Some("1".into()),
            count,
        }
    }

    /// The number as the page shows it: `4`, `iv` or `A-4`; empty for a
    /// page without one.
    pub fn label(&self) -> EcoString {
        match self.numbering.as_deref() {
            None => EcoString::new(),
            // Every page of most documents.
            Some("1") => eco_format!("{}", self.count),
            Some(pattern) => PagePattern::parse(pattern)
                .map_or_else(EcoString::new, |p| p.format(self.count as u64)),
        }
    }
}

/// Counts the pages of a build, in order.
#[derive(Debug, Clone, Default)]
pub(super) struct PageCounts {
    /// How many pages each numbering has so far.
    counts: Vec<(EcoString, usize)>,
    /// The numbering of the page before.
    before: Option<Option<EcoString>>,
}

impl PageCounts {
    /// The number of the next page, whose master has the numbering `own`. A
    /// `blank` page that pads the document counts with the page before it,
    /// whatever its own master says.
    pub(super) fn next(&mut self, own: Option<EcoString>, blank: bool) -> PageNumber {
        let numbering = match &self.before {
            Some(before) if blank => before.clone(),
            _ => own,
        };
        self.before = Some(numbering.clone());
        let count = match &numbering {
            None => 0,
            Some(pattern) => match self.counts.iter_mut().find(|(p, _)| p == pattern) {
                Some((_, count)) => {
                    *count += 1;
                    *count
                }
                None => {
                    self.counts.push((pattern.clone(), 1));
                    1
                }
            },
        };
        PageNumber { numbering, count }
    }

    /// The last number of the pages numbered as `number` is, which
    /// `page-count()` prints on them: `iii`, or `5`.
    pub(super) fn last(&self, number: &PageNumber) -> EcoString {
        let count = self
            .counts
            .iter()
            .find(|(p, _)| Some(p) == number.numbering.as_ref())
            .map_or(number.count, |(_, count)| *count);
        PageNumber {
            count,
            ..number.clone()
        }
        .label()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_numbering_counts_its_own_pages() {
        let mut counts = PageCounts::default();
        let pages = [
            (None, false),
            // A blank page after a page without a number has none.
            (Some("1"), true),
            (Some("i"), false),
            (Some("i"), false),
            // And one after roman pages is roman.
            (Some("1"), true),
            (Some("1"), false),
            (Some("A-1"), false),
            (None, true),
            (Some("1"), false),
        ];
        let numbers: Vec<PageNumber> = pages
            .iter()
            .map(|(own, blank)| counts.next(own.map(EcoString::from), *blank))
            .collect();
        let labels: Vec<EcoString> = numbers.iter().map(PageNumber::label).collect();
        assert_eq!(labels, ["", "", "i", "ii", "iii", "1", "A-1", "A-2", "2"]);
        assert_eq!(counts.last(&numbers[2]), "iii");
        assert_eq!(counts.last(&numbers[5]), "2");
        assert_eq!(counts.last(&numbers[0]), "");
    }
}
