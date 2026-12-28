//! Images in packages (SPEC §9, §11): rasters, and SVG drawings with a PNG
//! fallback for applications that cannot draw SVG.
//!
//! Office 2016 and later draw the SVG; older versions and other readers
//! show the PNG. The fallback is the caller's to make: `folio_render::export`
//! makes both of a laid-out drawing, with its alt text (SPEC §9.4); this
//! module stores both, once per distinct image, and writes the `a:blip`
//! that names them.

use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock};

use crate::opc::{Error, Package, PartId, RelId, content_type, rel_type};
use crate::xml::XmlWriter;

/// An image as a package stores it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Image {
    /// A PNG file.
    Png(Vec<u8>),
    /// A JPEG file.
    Jpeg(Vec<u8>),
    /// An SVG drawing and the PNG shown where SVG is not drawn.
    Svg {
        /// The SVG file.
        svg: Vec<u8>,
        /// Its rendering as a PNG file.
        fallback: Fallback,
    },
}

/// Bytes made when they are first read, or the message of the panic that
/// making them ended in.
pub type Later = Arc<LazyLock<Made, Box<dyn FnOnce() -> Made + Send>>>;

/// What making [`Later`] bytes gave.
pub type Made = Result<Vec<u8>, String>;

/// The PNG file of an SVG drawing's fallback, made when it is first read,
/// on any thread, and kept: drawing and compressing it takes most of the
/// time of writing a picture, so a caller may have it made in the
/// background meanwhile (D-1907-2).
#[derive(Clone)]
pub struct Fallback(Later);

impl Fallback {
    /// The file, which this waits for where another thread is making it.
    ///
    /// # Panics
    ///
    /// When making it panicked, with the same message.
    pub fn bytes(&self) -> &[u8] {
        match &**self.0 {
            Ok(bytes) => bytes,
            Err(message) => panic!("{message}"),
        }
    }
}

impl From<Later> for Fallback {
    fn from(later: Later) -> Self {
        Self(later)
    }
}

impl From<Vec<u8>> for Fallback {
    fn from(bytes: Vec<u8>) -> Self {
        Self(Arc::new(LazyLock::new(Box::new(move || Ok(bytes)))))
    }
}

/// The same bytes; two of one origin are equal without being made.
impl PartialEq for Fallback {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.bytes() == other.bytes()
    }
}

impl Eq for Fallback {}

impl Hash for Fallback {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.bytes().hash(state);
    }
}

impl std::fmt::Debug for Fallback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Fallback").field(&self.bytes()).finish()
    }
}

/// The parts of an image in a package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MediaParts {
    /// The raster part: the image, or the fallback of an SVG drawing.
    pub raster: PartId,
    /// The SVG part, for an SVG drawing.
    pub svg: Option<PartId>,
}

/// The relationship ids of an image from the part that shows it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BlipIds {
    /// The raster part's.
    pub raster: RelId,
    /// The SVG part's, for an SVG drawing.
    pub svg: Option<RelId>,
}

/// The images of a package, each stored once under a media folder
/// (`/word/media`, `/ppt/media`) and numbered in the order first added.
#[derive(Debug, Clone)]
pub struct Media {
    folder: String,
    stored: Vec<(Image, MediaParts)>,
    /// The slide its images say they are larger than.
    slide: Option<(i64, i64)>,
}

impl Media {
    /// A store whose parts go in `folder`, such as `/word/media`.
    pub fn new(folder: &str) -> Self {
        Self {
            folder: folder.trim_end_matches('/').to_owned(),
            stored: Vec::new(),
            slide: None,
        }
    }

    /// The store, the files of its images saying that they are larger than a
    /// slide of `slide` EMU, whatever they said, so that PowerPoint keeps a
    /// picture as large as its placeholder when a slide is reset
    /// (SPEC §11.5, D-2217-2).
    #[must_use]
    pub fn larger_than(self, slide: (i64, i64)) -> Self {
        Self {
            slide: Some(slide),
            ..self
        }
    }

    /// Adds an image to the package, or finds the same bytes added before.
    pub fn add(&mut self, package: &mut Package, image: &Image) -> Result<MediaParts, Error> {
        if let Some((_, parts)) = self.stored.iter().find(|(stored, _)| stored == image) {
            return Ok(*parts);
        }
        let n = self.stored.len() + 1;
        let folder = &self.folder;
        // Check every name first, so that a failure adds no part.
        let names: &[&str] = match image {
            Image::Png(_) => &["png"],
            Image::Jpeg(_) => &["jpeg"],
            Image::Svg { .. } => &["png", "svg"],
        };
        for ext in names {
            package.check_new(&format!("{folder}/image{n}.{ext}"))?;
        }
        let enlarged = (self.slide).and_then(|slide| crate::native_size::enlarged(image, slide));
        let parts = match enlarged.as_ref().unwrap_or(image) {
            Image::Png(data) => MediaParts {
                raster: package.add_part(
                    &format!("{folder}/image{n}.png"),
                    content_type::PNG,
                    data.clone(),
                )?,
                svg: None,
            },
            Image::Jpeg(data) => MediaParts {
                raster: package.add_part(
                    &format!("{folder}/image{n}.jpeg"),
                    content_type::JPEG,
                    data.clone(),
                )?,
                svg: None,
            },
            Image::Svg { svg, fallback } => MediaParts {
                raster: package.add_part(
                    &format!("{folder}/image{n}.png"),
                    content_type::PNG,
                    fallback.bytes().to_vec(),
                )?,
                svg: Some(package.add_part(
                    &format!("{folder}/image{n}.svg"),
                    content_type::SVG,
                    svg.clone(),
                )?),
            },
        };
        self.stored.push((image.clone(), parts));
        Ok(parts)
    }
}

impl MediaParts {
    /// Relates the part that shows the image to its parts.
    pub fn relate(&self, package: &mut Package, source: PartId) -> BlipIds {
        BlipIds {
            raster: package.relate(source, rel_type::IMAGE, self.raster),
            svg: self
                .svg
                .map(|svg| package.relate(source, rel_type::IMAGE, svg)),
        }
    }
}

/// The extension that names an SVG drawing beside a blip's raster.
const SVG_BLIP_EXT: &str = "{96DAC541-7B7A-43D3-8B79-37D633B846F1}";

/// Writes `<a:blip>` for an image: the raster as its `r:embed`, and the SVG
/// drawing, if any, in an `asvg:svgBlip` extension. The `a:` and `r:`
/// prefixes must be declared by the part.
pub fn write_blip(w: &mut XmlWriter, ids: &BlipIds) {
    match &ids.svg {
        None => w.empty("a:blip", &[("r:embed", ids.raster.as_str())]),
        Some(svg) => {
            w.start("a:blip", &[("r:embed", ids.raster.as_str())]);
            w.start("a:extLst", &[]);
            w.start("a:ext", &[("uri", SVG_BLIP_EXT)]);
            w.empty(
                "asvg:svgBlip",
                &[
                    ("xmlns:asvg", crate::ns::SVG_BLIP),
                    ("r:embed", svg.as_str()),
                ],
            );
            w.end("a:ext");
            w.end("a:extLst");
            w.end("a:blip");
        }
    }
}

/// The extension of a template's part, from its file name, or for an image
/// stored without one, from its first bytes.
pub(crate) fn media_ext(name: &str, bytes: &[u8]) -> String {
    let file = name.rsplit('/').next().unwrap_or(name);
    if let Some((_, ext)) = file.rsplit_once('.')
        && !ext.is_empty()
        && ext.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return ext.to_ascii_lowercase();
    }
    let sniffed = if bytes.starts_with(b"\x89PNG") {
        "png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "jpeg"
    } else if bytes.starts_with(b"GIF8") {
        "gif"
    } else if bytes.starts_with(b"BM") {
        "bmp"
    } else {
        "bin"
    };
    sniffed.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fallback is made once, when its bytes are first read, and one kept
    /// twice is equal to itself unmade (D-1907-2).
    #[test]
    fn a_fallback_is_made_when_read() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let made = Arc::new(AtomicUsize::new(0));
        let count = made.clone();
        let later: Later = Arc::new(LazyLock::new(Box::new(move || {
            count.fetch_add(1, Ordering::Relaxed);
            Ok(b"png".to_vec())
        })));
        let fallback = Fallback::from(later);
        assert!(fallback == fallback.clone());
        assert_eq!(made.load(Ordering::Relaxed), 0);
        assert_eq!(fallback, Fallback::from(b"png".to_vec()));
        assert_ne!(fallback, Fallback::from(b"other".to_vec()));
        assert_eq!(made.load(Ordering::Relaxed), 1);
    }

    /// What making a fallback failed with reaches whoever reads it, each
    /// time it is read.
    #[test]
    fn a_fallback_that_failed_says_why() {
        let later: Later = Arc::new(LazyLock::new(Box::new(|| Err("no glyph".into()))));
        let fallback = Fallback::from(later);
        for _ in 0..2 {
            let read = std::panic::AssertUnwindSafe(|| fallback.bytes().len());
            let payload = std::panic::catch_unwind(read).unwrap_err();
            assert_eq!(payload.downcast_ref::<String>().unwrap(), "no glyph");
        }
    }

    #[test]
    fn stores_each_image_once() {
        let mut pkg = Package::new();
        let doc = pkg
            .add_part("/word/document.xml", content_type::DOCX_DOCUMENT, vec![])
            .unwrap();
        let mut media = Media::new("/word/media");
        let svg = Image::Svg {
            svg: b"<svg/>".to_vec(),
            fallback: b"png".to_vec().into(),
        };
        let a = media.add(&mut pkg, &svg).unwrap();
        let b = media.add(&mut pkg, &Image::Png(b"png".to_vec())).unwrap();
        assert_eq!(media.add(&mut pkg, &svg).unwrap(), a);
        assert_ne!(a.raster, b.raster);
        assert_eq!(pkg.name(a.raster).as_str(), "/word/media/image1.png");
        assert_eq!(pkg.name(a.svg.unwrap()).as_str(), "/word/media/image1.svg");
        assert_eq!(pkg.name(b.raster).as_str(), "/word/media/image2.png");

        let ids = a.relate(&mut pkg, doc);
        let mut w = XmlWriter::new();
        write_blip(&mut w, &ids);
        let xml = String::from_utf8(w.finish()).unwrap();
        assert!(
            xml.contains(r#"<a:blip r:embed="rId1"><a:extLst>"#),
            "{xml}"
        );
        assert!(xml.contains(r#"r:embed="rId2"/>"#), "{xml}");
    }
}
