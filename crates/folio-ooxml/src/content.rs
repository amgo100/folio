//! Content the minimal writers take: runs of text and pictures.

use crate::media::Image;
use crate::provenance::ProvenanceId;
use crate::xml::XmlWriter;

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
    /// How it is cropped and its corners rounded, if it is (#1633).
    pub clip: Option<PictureClip>,
    /// The address that a click on it opens, if any.
    pub link: Option<String>,
}

/// How a picture is cropped and clipped (SPEC §7.2, #1633): what its box
/// cuts off each side of the image, as `a:srcRect` gives it, and the radii
/// of its box's corners, resolved for the frame it is written at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PictureClip {
    /// What is cut off the image's left, top, right and bottom, each in
    /// thousandths of a percent of the image's side (`25000` a quarter).
    pub crop: [i64; 4],
    /// The radii of the box's corners: top left, top right, bottom right
    /// and bottom left.
    pub radii: [PictureRadius; 4],
}

/// A corner's radius as a stylesheet gives it: a length and a share of the
/// box's shorter side, so that it is resolved for whatever frame the
/// picture is written at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PictureRadius {
    /// The length, in EMU.
    pub length: i64,
    /// The share of the shorter side, in thousandths of a percent.
    pub share: i64,
}

impl PictureClip {
    /// Whether it rounds no corner.
    pub fn is_square(&self) -> bool {
        self.radii.iter().all(|r| r.length <= 0 && r.share <= 0)
    }

    /// The radii in EMU for a frame `width` × `height`, scaled down
    /// together where two corners of a side would be longer than it, as
    /// CSS and Folio's layout scale them.
    pub fn radii_at(&self, width: i64, height: i64) -> [i64; 4] {
        let shorter = i128::from(width.min(height).max(0));
        let mut radii = self.radii.map(|r| {
            (i128::from(r.length.max(0)) + i128::from(r.share.max(0)) * shorter / 100_000).max(0)
        });
        let (w, h) = (i128::from(width.max(0)), i128::from(height.max(0)));
        // The smallest side over the radii along it, as a fraction.
        let mut fit: Option<(i128, i128)> = None;
        for (side, a, b) in [(w, 0, 1), (h, 1, 2), (w, 2, 3), (h, 3, 0)] {
            let sum = radii[a] + radii[b];
            if sum > side && fit.is_none_or(|(n, d)| side * d < n * sum) {
                fit = Some((side, sum));
            }
        }
        if let Some((n, d)) = fit {
            radii = radii.map(|r| r * n / d);
        }
        radii.map(|r| r as i64)
    }

    /// The outline it gives a frame `width` × `height`, if not a rectangle.
    pub fn shape_at(&self, width: i64, height: i64) -> Option<PictureShape> {
        let radii = self.radii_at(width, height);
        let shorter = width.min(height);
        if radii == [0; 4] || shorter <= 0 {
            None
        } else if radii.iter().all(|r| *r == radii[0]) {
            // The radius over the shorter side, half of it the most.
            let share = i128::from(radii[0]) * 100_000 / i128::from(shorter);
            Some(PictureShape::Even(share.clamp(0, 50_000) as i64))
        } else {
            Some(PictureShape::Uneven {
                size: (width, height),
                radii,
            })
        }
    }
}

/// The outline of a picture with rounded corners.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PictureShape {
    /// Corners of one radius: its share of the shorter side, in 100,000ths.
    Even(i64),
    /// Corners that differ, at a size.
    Uneven {
        /// The width and the height, in EMU.
        size: (i64, i64),
        /// The radii in EMU: top left, top right, bottom right and bottom
        /// left.
        radii: [i64; 4],
    },
}

/// Writes a picture's `a:srcRect`, where it is cropped, between its
/// `a:blip` and its `a:stretch`.
pub(crate) fn write_src_rect(w: &mut XmlWriter, clip: Option<&PictureClip>) {
    let Some(clip) = clip.filter(|clip| clip.crop != [0; 4]) else {
        return;
    };
    let values = clip.crop.map(|value| value.to_string());
    let attrs: Vec<(&str, &str)> = ["l", "t", "r", "b"]
        .into_iter()
        .zip(values.iter())
        .filter(|(_, value)| value.as_str() != "0")
        .map(|(name, value)| (name, value.as_str()))
        .collect();
    w.empty("a:srcRect", &attrs);
}

/// Writes a picture's geometry: a rectangle, a `roundRect` with its
/// adjustment where every corner has one radius, so that it stays a corner
/// handle the teacher can drag, and a custom path for unequal corners.
pub(crate) fn write_picture_geometry(
    w: &mut XmlWriter,
    width: i64,
    height: i64,
    clip: Option<&PictureClip>,
) {
    write_picture_shape(w, clip.and_then(|clip| clip.shape_at(width, height)));
}

/// Writes the outline of a picture, or of its placeholder on a layout.
pub(crate) fn write_picture_shape(w: &mut XmlWriter, shape: Option<PictureShape>) {
    match shape {
        None => {
            w.start("a:prstGeom", &[("prst", "rect")]);
            w.empty("a:avLst", &[]);
            w.end("a:prstGeom");
        }
        Some(PictureShape::Even(share)) => {
            w.start("a:prstGeom", &[("prst", "roundRect")]);
            w.start("a:avLst", &[]);
            let share = format!("val {share}");
            w.empty("a:gd", &[("name", "adj"), ("fmla", &share)]);
            w.end("a:avLst");
            w.end("a:prstGeom");
        }
        Some(PictureShape::Uneven { size, radii }) => {
            crate::shapes::write_text_box_geometry(w, size.0, size.1, radii, 0);
        }
    }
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
