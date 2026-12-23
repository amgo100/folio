// Copyright 2018 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

mod clippath;
mod converter;
mod filter;
// Folio: the Exif orientation of embedded JPEG images (#708).
pub(crate) mod folio_exif;
// Folio: limits on what reading a drawing takes (#1814).
pub(crate) mod folio_work;
mod image;
mod marker;
mod mask;
mod options;
mod paint_server;
mod shapes;
mod style;
mod svgtree;
mod switch;
mod units;
mod use_node;

#[cfg(feature = "text")]
mod text;
#[cfg(feature = "text")]
pub(crate) use converter::Cache;
pub use image::{ImageHrefDataResolverFn, ImageHrefResolver, ImageHrefStringResolverFn};
pub use options::Options;
pub(crate) use svgtree::{AId, EId};

/// List of all errors.
#[derive(Debug)]
pub enum Error {
    /// Only UTF-8 content are supported.
    NotAnUtf8Str,

    /// Compressed SVG must use the GZip algorithm.
    MalformedGZip,

    /// We do not allow SVG with more than 1_000_000 elements for security reasons.
    ElementsLimitReached,

    /// SVG doesn't have a valid size.
    ///
    /// Occurs when width and/or height are <= 0.
    ///
    /// Also occurs if width, height and viewBox are not set.
    InvalidSize,

    /// Folio: its masks, patterns, clip paths, filters or markers use each
    /// other too often or too deeply (`folio_work`).
    TooMuchWork,

    /// Failed to parse an SVG data.
    ParsingFailed(roxmltree::Error),
}

impl From<roxmltree::Error> for Error {
    fn from(e: roxmltree::Error) -> Self {
        Error::ParsingFailed(e)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match *self {
            Error::NotAnUtf8Str => {
                write!(f, "provided data has not an UTF-8 encoding")
            }
            Error::MalformedGZip => {
                write!(f, "provided data has a malformed GZip content")
            }
            Error::ElementsLimitReached => {
                write!(f, "the maximum number of SVG elements has been reached")
            }
            Error::InvalidSize => {
                write!(f, "SVG has an invalid size")
            }
            Error::TooMuchWork => {
                write!(
                    f,
                    "its masks, patterns, clip paths, filters or markers use each other too often or too deeply, or its text is set in too many ways"
                )
            }
            Error::ParsingFailed(ref e) => {
                write!(f, "SVG data parsing failed cause {}", e)
            }
        }
    }
}

impl std::error::Error for Error {}

pub(crate) trait OptionLog {
    fn log_none<F: FnOnce()>(self, f: F) -> Self;
}

impl<T> OptionLog for Option<T> {
    #[inline]
    fn log_none<F: FnOnce()>(self, f: F) -> Self {
        self.or_else(|| {
            f();
            None
        })
    }
}

impl crate::Tree {
    /// Parses `Tree` from an SVG data.
    ///
    /// Can contain an SVG string or a gzip compressed data.
    pub fn from_data(data: &[u8], opt: &Options) -> Result<Self, Error> {
        if data.starts_with(&[0x1f, 0x8b]) {
            let (data, whole) = decompress(data);
            // Folio: what a drawing nested in another decompresses to counts,
            // malformed or too large as it may be (#1814).
            if !folio_work::take(data.len() as u64 / 64) {
                return Err(Error::TooMuchWork);
            }
            whole?;
            let text = std::str::from_utf8(&data).map_err(|_| Error::NotAnUtf8Str)?;
            Self::from_str(text, opt)
        } else {
            let text = std::str::from_utf8(data).map_err(|_| Error::NotAnUtf8Str)?;
            Self::from_str(text, opt)
        }
    }

    /// Similar to the `from_data` method, except that it ignores all `image` elements linking to
    /// external files, as required by the SVG specification when SVG files are loaded
    /// for `<image href="..." />` tags.
    pub fn from_data_nested(data: &[u8], opt: &Options) -> Result<Self, Error> {
        let nested_opt = Options {
            resources_dir: None,
            dpi: opt.dpi,
            font_size: opt.font_size,
            languages: opt.languages.clone(),
            shape_rendering: opt.shape_rendering,
            text_rendering: opt.text_rendering,
            image_rendering: opt.image_rendering,
            default_size: opt.default_size,
            image_href_resolver: ImageHrefResolver {
                resolve_data: Box::new(|a, b, c| (opt.image_href_resolver.resolve_data)(a, b, c)),
                // External images should be ignored.
                resolve_string: Box::new(|_, _| None),
            },
            // In the referenced SVG, we start with the unmodified user-provided
            // fontdb, not the one from the cache.
            #[cfg(feature = "text")]
            fontdb: opt.fontdb.clone(),
            // Can't clone the resolver, so we create a new one that forwards to it.
            #[cfg(feature = "text")]
            font_resolver: crate::FontResolver {
                select_font: Box::new(|font, db| (opt.font_resolver.select_font)(font, db)),
                select_fallback: Box::new(|c, used_fonts, db| {
                    (opt.font_resolver.select_fallback)(c, used_fonts, db)
                }),
            },
            // Folio: a nested drawing draws no COLR glyphs, which would add
            // nodes beyond the limit of the drawing that holds it.
            folio_no_colr: true,
            ..Options::default()
        };

        Self::from_data(data, &nested_opt)
    }

    /// Parses `Tree` from an SVG string.
    pub fn from_str(text: &str, opt: &Options) -> Result<Self, Error> {
        // Folio: the work of parsing a drawing nested in another counts with
        // the other's, malformed as it may be (#1851).
        let work = std::cell::Cell::new(0);
        let xml_opt = roxmltree::ParsingOptions {
            allow_dtd: true,
            // Folio: at most four nodes for each of the elements a drawing
            // may have (#1851).
            nodes_limit: 4_000_000,
            work: Some(&work),
            ..Default::default()
        };

        let doc = roxmltree::Document::parse_with_options(text, xml_opt);
        if !folio_work::step(work.get()) {
            return Err(Error::TooMuchWork);
        }
        let doc = doc.map_err(past_limit)?;

        Self::from_xmltree(&doc, opt)
    }

    /// Parses `Tree` from `roxmltree::Document`.
    pub fn from_xmltree(doc: &roxmltree::Document, opt: &Options) -> Result<Self, Error> {
        // Folio: within limits, which a drawing nested in this one shares.
        let _reading = folio_work::read();
        let doc = svgtree::Document::parse_tree(doc, opt.style_sheet.as_deref());
        if folio_work::over() {
            return Err(Error::TooMuchWork);
        }
        let doc = doc.map_err(past_limit)?;
        folio_work::allow(doc.root());
        let tree = self::converter::convert_doc(&doc, opt);
        if folio_work::over() {
            return Err(Error::TooMuchWork);
        }
        tree
    }
}

/// Folio: the error of a drawing whose XML is not read. Where that is for a
/// limit, a drawing it is nested in is refused too, rather than drawn without
/// it (#1851).
fn past_limit(error: roxmltree::Error) -> Error {
    if matches!(
        error,
        roxmltree::Error::WorkLimitReached
            | roxmltree::Error::NodesLimitReached
            | roxmltree::Error::AttributesLimitReached
            | roxmltree::Error::NamespacesLimitReached
    ) {
        folio_work::step(u64::MAX);
    }
    Error::ParsingFailed(error)
}

/// Folio: the most an SVGZ file may decompress to: 256 MiB, as the streams of
/// a PDF figure.
const MAX_SVGZ_BYTES: u64 = 256 << 20;

/// Decompresses an SVGZ file.
pub fn decompress_svgz(data: &[u8]) -> Result<Vec<u8>, Error> {
    let (decoded, whole) = decompress(data);
    whole.map(|()| decoded)
}

/// Folio: decompresses at most `MAX_SVGZ_BYTES`, as a short file can
/// decompress to one of any size (Folio's SPEC §14.3, #1814): what there is
/// before an error, and the error.
fn decompress(data: &[u8]) -> (Vec<u8>, Result<(), Error>) {
    use std::io::Read;

    let mut decoder = flate2::read::GzDecoder::new(data).take(MAX_SVGZ_BYTES + 1);
    let mut decoded = Vec::with_capacity(data.len() * 2);
    let read = decoder.read_to_end(&mut decoded);
    let whole = if read.is_err() || decoded.len() as u64 > MAX_SVGZ_BYTES {
        Err(Error::MalformedGZip)
    } else {
        Ok(())
    };
    (decoded, whole)
}

#[inline]
pub(crate) fn f32_bound(min: f32, val: f32, max: f32) -> f32 {
    debug_assert!(min.is_finite());
    debug_assert!(val.is_finite());
    debug_assert!(max.is_finite());

    if val > max {
        max
    } else if val < min {
        min
    } else {
        val
    }
}
