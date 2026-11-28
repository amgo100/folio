//! The fonts that text in SVG images is set in (SPEC §11.1).
//!
//! An SVG drawing names its fonts by family, and `usvg` lays its text out
//! with the faces of a font database. That database holds only the faces a
//! project pins (bundled, in its font directory, or locked in `folio.lock`),
//! never the machine's other fonts, so that output does not depend on the
//! machine (SPEC §2.4). A drawing's text is set in the families it names
//! where the project has them, else in the document's font: every generic
//! family (`serif`, `sans-serif`, …) and a drawing that names no family
//! resolve to the first family of the document's `font`. A character no
//! such face has falls back to the first face, in the order given, that
//! has it. The text is drawn as outlines, as the figure's alt text carries
//! its meaning.

use std::fmt::{self, Debug, Formatter};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, OnceLock};

use ecow::EcoString;
use folio_fonts::Font;
use usvg::fontdb;

/// The fonts that text in SVG images is set in. The font database is
/// built the first time an SVG drawing is parsed with it, so a document
/// without SVG images pays nothing for it.
#[derive(Clone)]
pub struct SvgFonts {
    /// The faces, in the order fallback tries them.
    faces: Vec<Font>,
    /// The family that generic families and unnamed text resolve to.
    family: Option<EcoString>,
    /// The names of the faces, as the caller gave them.
    names: Vec<EcoString>,
    /// The database of the faces, once built.
    db: Arc<OnceLock<Arc<fontdb::Database>>>,
}

impl SvgFonts {
    /// No fonts: text in SVG images is not drawn.
    pub fn none() -> Self {
        Self::new([], None)
    }

    /// The fonts of a project: `faces` are the faces it pins, each with a
    /// name that identifies it (such as its PostScript name and where its
    /// file is), in the order fallback tries them, and `family` is the first
    /// family of the document's `font`. Colour fonts are left out (see
    /// [`is_colour`]).
    pub fn new(faces: impl IntoIterator<Item = (EcoString, Font)>, family: Option<&str>) -> Self {
        let (names, faces) = faces
            .into_iter()
            .filter(|(_, font)| !is_colour(font))
            .unzip();
        Self {
            faces,
            family: family.map(EcoString::from),
            names,
            db: Arc::default(),
        }
    }

    /// Whether it has no faces, so that no text can be drawn.
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// The font database of the faces, with every generic family set to
    /// the family of the document's `font`, for a renderer that draws SVG
    /// drawings as this writer does (`folio_render::Fonts::svg_fonts`).
    pub fn database(&self) -> Arc<fontdb::Database> {
        self.db().clone()
    }

    /// The font database of the faces.
    fn db(&self) -> &Arc<fontdb::Database> {
        self.db.get_or_init(|| {
            let mut db = fontdb::Database::new();
            for font in &self.faces {
                let data: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(font.data().clone());
                let ids = db.load_font_source(fontdb::Source::Binary(data));
                // A collection loads every face; only the one given is kept.
                for id in ids {
                    if db.face(id).is_some_and(|face| face.index != font.index()) {
                        db.remove_face(id);
                    }
                }
            }
            if let Some(family) = &self.family {
                db.set_serif_family(family.as_str());
                db.set_sans_serif_family(family.as_str());
                db.set_cursive_family(family.as_str());
                db.set_fantasy_family(family.as_str());
                db.set_monospace_family(family.as_str());
            }
            Arc::new(db)
        })
    }

    /// The characters of an SVG drawing's text that no face has, in the
    /// order of their first use: text that is not drawn. Whitespace and
    /// control characters are left out.
    pub fn missing(&self, svg: &[u8]) -> Vec<char> {
        let mut missing = Vec::new();
        let Ok(tree) = usvg::Tree::from_data(svg, &self.options()) else {
            return missing;
        };
        fn walk(group: &usvg::Group, out: &mut Vec<String>) {
            for node in group.children() {
                match node {
                    usvg::Node::Group(inner) => walk(inner, out),
                    usvg::Node::Text(text) => {
                        out.extend(text.chunks().iter().map(|c| c.text().to_owned()));
                    }
                    _ => {}
                }
                node.subroots(|sub| walk(sub, out));
            }
        }
        let mut texts = Vec::new();
        walk(tree.root(), &mut texts);
        for c in texts.iter().flat_map(|t| t.chars()) {
            if c.is_whitespace() || c.is_control() || missing.contains(&c) {
                continue;
            }
            if !self.faces.iter().any(|font| font.has_char(c)) {
                missing.push(c);
            }
        }
        missing
    }

    /// The options `usvg` parses an SVG drawing with: these fonts, and
    /// images read only from `data:` URLs (SPEC §14.3).
    pub(crate) fn options(&self) -> usvg::Options<'static> {
        usvg::Options {
            image_href_resolver: usvg::ImageHrefResolver {
                resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
                resolve_string: Box::new(|_, _| None),
            },
            font_family: self
                .family
                .as_deref()
                .map_or_else(|| usvg::Options::default().font_family, str::to_owned),
            fontdb: self.db().clone(),
            ..usvg::Options::default()
        }
    }
}

/// Whether a face can draw glyphs in colour: it has a `COLR`, `CBDT`,
/// `sbix` or `SVG ` table. Such faces are left out of SVG text: drawing a COLR v1 glyph
/// turns it with the platform's trigonometry (`ttf-parser`), so its
/// outlines could differ between platforms (SPEC §2.4).
pub fn is_colour(font: &Font) -> bool {
    has_colour_table(font.data(), font.index()).unwrap_or(false)
}

/// Whether the face at `index` of a font file has a colour table, read
/// from the file's table directory; `None` when the file is not readable
/// as one.
fn has_colour_table(data: &[u8], index: u32) -> Option<bool> {
    let u32_at = |at: usize| -> Option<u32> {
        Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
    };
    let u16_at = |at: usize| -> Option<u16> {
        Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
    };
    // A collection lists the offset of each face's directory.
    let start = if data.get(0..4)? == b"ttcf" {
        if index >= u32_at(8)? {
            return None;
        }
        usize::try_from(u32_at(12 + 4 * usize::try_from(index).ok()?)?).ok()?
    } else {
        0
    };
    let tables = usize::from(u16_at(start + 4)?);
    Some((0..tables).any(|i| {
        let at = start + 12 + 16 * i;
        matches!(
            data.get(at..at + 4),
            Some(b"COLR" | b"CBDT" | b"sbix" | b"SVG ")
        )
    }))
}

impl Debug for SvgFonts {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("SvgFonts")
            .field("family", &self.family)
            .field("faces", &self.names)
            .finish()
    }
}

/// Fonts are equal when their faces are, file bytes included, so that a
/// font file changed under the same name is another set of fonts.
impl PartialEq for SvgFonts {
    fn eq(&self, other: &Self) -> bool {
        self.family == other.family && self.names == other.names && self.faces == other.faces
    }
}

impl Eq for SvgFonts {}

impl Hash for SvgFonts {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.family.hash(state);
        self.names.hash(state);
        self.faces.hash(state);
    }
}

#[cfg(test)]
mod tests {
    use folio_fonts::bundled;

    use super::*;

    /// A font file's table directory naming `tags`, with no tables behind
    /// them.
    fn directory(tags: &[&[u8; 4]]) -> Vec<u8> {
        let mut out = vec![0, 1, 0, 0];
        out.extend(u16::try_from(tags.len()).unwrap().to_be_bytes());
        out.extend([0; 6]);
        for tag in tags {
            out.extend(*tag);
            out.extend([0; 12]);
        }
        out
    }

    #[test]
    fn colour_tables_are_found() {
        assert_eq!(
            has_colour_table(&directory(&[b"cmap", b"glyf"]), 0),
            Some(false)
        );
        assert_eq!(
            has_colour_table(&directory(&[b"cmap", b"COLR"]), 0),
            Some(true)
        );
        assert_eq!(has_colour_table(&directory(&[b"SVG "]), 0), Some(true));
        assert_eq!(has_colour_table(b"no", 0), None);
        // A collection names each face's directory.
        let face = directory(&[b"sbix"]);
        let mut collection = b"ttcf\0\x01\0\0\0\0\0\x01\0\0\0\x10".to_vec();
        collection.extend(face);
        assert_eq!(has_colour_table(&collection, 0), Some(true));
        assert_eq!(has_colour_table(&collection, 1), None);
    }

    #[test]
    fn bundled_faces_set_svg_text() {
        let faces: Vec<(EcoString, Font)> = bundled()
            .iter()
            .flat_map(|family| family.faces().map(<[Font]>::to_vec).unwrap_or_default())
            .map(|font| (font.info().postscript_name.clone(), font))
            .collect();
        assert!(faces.iter().all(|(_, font)| !is_colour(font)));
        let fonts = SvgFonts::new(faces.clone(), Some("Source Serif 4"));
        assert!(!fonts.is_empty());
        assert_eq!(fonts.db().len(), faces.len());
        let options = fonts.options();
        assert_eq!(options.font_family, "Source Serif 4");
        assert_eq!(
            fonts.db().family_name(&fontdb::Family::SansSerif),
            "Source Serif 4"
        );
        // Equal sets of faces are equal; another family is not.
        assert_eq!(fonts, SvgFonts::new(faces.clone(), Some("Source Serif 4")));
        assert_ne!(fonts, SvgFonts::new(faces, Some("Source Sans 3")));
        assert!(SvgFonts::none().is_empty());
        // Text no face has is found; text a face has is not.
        let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'>\
                   <text y='8'>F \u{529b}</text></svg>";
        let fonts = SvgFonts::new(
            bundled()
                .iter()
                .flat_map(|family| family.faces().map(<[Font]>::to_vec).unwrap_or_default())
                .map(|font| (font.info().postscript_name.clone(), font)),
            Some("Source Serif 4"),
        );
        assert_eq!(fonts.missing(svg.as_bytes()), ['\u{529b}']);
        assert!(
            fonts
                .missing(b"<svg xmlns='http://www.w3.org/2000/svg'/>")
                .is_empty()
        );
    }
}
