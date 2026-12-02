//! Content the minimal writers take: runs of text and pictures.

use crate::media::Image;
use crate::provenance::ProvenanceId;

/// English Metric Units per point (DrawingML's unit: 914,400 per inch).
pub const EMU_PER_PT: i64 = 12_700;

/// A run of text in one format.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Run {
    /// The text. A tab is written as a tab and a line feed as a line break.
    pub text: String,
    /// Bold.
    pub bold: bool,
    /// Italic.
    pub italic: bool,
    /// Where the text comes from (SPEC §6.4).
    pub provenance: ProvenanceId,
}

impl Run {
    /// A plain run.
    pub fn new(text: &str, provenance: ProvenanceId) -> Self {
        Self {
            text: text.to_owned(),
            bold: false,
            italic: false,
            provenance,
        }
    }
}

/// A picture: an image at a size.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Picture {
    /// The image.
    pub image: Image,
    /// Width in EMU.
    pub width: i64,
    /// Height in EMU.
    pub height: i64,
    /// The alternative text, written as the drawing's description.
    pub alt: String,
    /// Where the picture comes from (SPEC §6.4).
    pub provenance: ProvenanceId,
}

/// Splits text at tabs and line feeds, for writers that write each as an
/// element of its own: `(segment, separator after it)`.
pub(crate) fn segments(text: &str) -> impl Iterator<Item = (&str, Option<char>)> {
    let mut rest = Some(text);
    std::iter::from_fn(move || {
        let text = rest?;
        match text.find(['\t', '\n']) {
            Some(i) => {
                let sep = text[i..].chars().next();
                rest = Some(&text[i + 1..]);
                Some((&text[..i], sep))
            }
            None => {
                rest = None;
                Some((text, None))
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_at_tabs_and_line_feeds() {
        let parts: Vec<_> = segments("a\tb\n\nc").collect();
        assert_eq!(
            parts,
            [
                ("a", Some('\t')),
                ("b", Some('\n')),
                ("", Some('\n')),
                ("c", None)
            ]
        );
        assert_eq!(segments("").collect::<Vec<_>>(), [("", None)]);
    }
}
