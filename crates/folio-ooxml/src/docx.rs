//! A minimal DOCX writer: paragraphs of runs and inline pictures in the
//! built-in styles, with a theme.
//!
//! It holds the package layer to what Word needs to open a document
//! without repair. The style mapping, numbering, fields and the rest of
//! SPEC §11.2 build on it (M5).

use crate::archive::ZipOptions;
use crate::content::{Picture, Run, segments};
use crate::media::{Media, write_blip};
use crate::opc::{Error, Package, PartId, content_type, rel_type};
use crate::provenance::{Emitted, ProvenanceLog};
use crate::report::ExportReport;
use crate::theme::{FontSlot, Theme};
use crate::xml::XmlWriter;
use crate::{Written, ns};

/// The built-in paragraph styles a paragraph can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BuiltinStyle {
    /// Body text (`Normal`).
    #[default]
    Normal,
    /// The document's title (`Title`), in the theme's major font.
    Title,
    /// A first-level heading (`Heading1`), in the theme's major font.
    Heading1,
}

impl BuiltinStyle {
    fn id(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::Title => "Title",
            Self::Heading1 => "Heading1",
        }
    }
}

/// What a paragraph holds.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Inline {
    /// A run of text.
    Run(Run),
    /// A picture in the line.
    Picture(Picture),
}

/// A paragraph.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Paragraph {
    /// Its style.
    pub style: BuiltinStyle,
    /// Its content.
    pub content: Vec<Inline>,
}

/// A page size and margins, in twentieths of a point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PageSetup {
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
    /// The margin on every side.
    pub margin: u32,
}

impl Default for PageSetup {
    /// A4 with one-inch margins.
    fn default() -> Self {
        Self {
            width: 11_906,
            height: 16_838,
            margin: 1_440,
        }
    }
}

/// A Word document.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Docx {
    /// The theme.
    pub theme: Theme,
    /// The language of the text, as a BCP 47 tag (`en-GB`).
    pub language: String,
    /// The page.
    pub page: PageSetup,
    /// The body.
    pub paragraphs: Vec<Paragraph>,
}

impl Default for Docx {
    fn default() -> Self {
        Self {
            theme: Theme::default(),
            language: "en-GB".to_owned(),
            page: PageSetup::default(),
            paragraphs: Vec::new(),
        }
    }
}

const DOCUMENT: &str = "/word/document.xml";

impl Docx {
    /// Writes the document.
    pub fn write(&self, options: &ZipOptions) -> Result<Written, Error> {
        let mut pkg = Package::new();
        let document = pkg.add_part(DOCUMENT, content_type::DOCX_DOCUMENT, Vec::new())?;
        pkg.relate_package(rel_type::OFFICE_DOCUMENT, document);
        let styles = pkg.add_part("/word/styles.xml", content_type::DOCX_STYLES, self.styles())?;
        pkg.relate(document, rel_type::STYLES, styles);
        let settings = pkg.add_part(
            "/word/settings.xml",
            content_type::DOCX_SETTINGS,
            settings(),
        )?;
        pkg.relate(document, rel_type::SETTINGS, settings);
        let theme = pkg.add_part(
            "/word/theme/theme1.xml",
            content_type::THEME,
            self.theme.to_xml(),
        )?;
        pkg.relate(document, rel_type::THEME, theme);

        let mut log = ProvenanceLog::new();
        let body = self.document(&mut pkg, document, &mut log)?;
        pkg.set_data(document, body);

        let mut report = ExportReport::new();
        report.font(self.theme.font(FontSlot::Minor), false);
        report.font(self.theme.font(FontSlot::Major), false);
        Ok(Written {
            bytes: pkg.write(options)?,
            provenance: log,
            report,
        })
    }

    fn document(
        &self,
        pkg: &mut Package,
        document: PartId,
        log: &mut ProvenanceLog,
    ) -> Result<Vec<u8>, Error> {
        let mut media = Media::new("/word/media");
        let mut drawing_id = 0u32;
        let mut w = XmlWriter::new();
        w.start(
            "w:document",
            &[
                ("xmlns:w", ns::WORDML),
                ("xmlns:r", rel_type::NAMESPACE),
                ("xmlns:wp", ns::WORD_DRAWING),
                ("xmlns:a", ns::DRAWINGML),
                ("xmlns:pic", ns::PICTURE),
            ],
        );
        w.start("w:body", &[]);
        for (index, paragraph) in self.paragraphs.iter().enumerate() {
            let index = index as u32;
            w.start("w:p", &[]);
            if paragraph.style != BuiltinStyle::Normal {
                w.start("w:pPr", &[]);
                w.empty("w:pStyle", &[("w:val", paragraph.style.id())]);
                w.end("w:pPr");
            }
            for inline in &paragraph.content {
                match inline {
                    Inline::Run(run) => {
                        write_run(&mut w, run);
                        log.record(
                            DOCUMENT,
                            index,
                            Emitted::Run(run.text.clone()),
                            run.provenance,
                        );
                    }
                    Inline::Picture(picture) => {
                        drawing_id += 1;
                        let parts = media.add(pkg, &picture.image)?;
                        let ids = parts.relate(pkg, document);
                        write_picture(&mut w, picture, drawing_id, |w| write_blip(w, &ids));
                        log.record(
                            DOCUMENT,
                            index,
                            Emitted::Picture {
                                alt: picture.alt.clone(),
                            },
                            picture.provenance,
                        );
                    }
                }
            }
            w.end("w:p");
        }
        let page = self.page;
        w.start("w:sectPr", &[]);
        w.empty(
            "w:pgSz",
            &[
                ("w:w", &page.width.to_string()),
                ("w:h", &page.height.to_string()),
            ],
        );
        let m = page.margin.to_string();
        w.empty(
            "w:pgMar",
            &[
                ("w:top", &m),
                ("w:right", &m),
                ("w:bottom", &m),
                ("w:left", &m),
                ("w:header", "708"),
                ("w:footer", "708"),
                ("w:gutter", "0"),
            ],
        );
        w.end("w:sectPr");
        w.end("w:body");
        w.end("w:document");
        Ok(w.finish())
    }

    /// `styles.xml`: defaults in the theme's minor font and the document's
    /// language, then the built-in styles.
    fn styles(&self) -> Vec<u8> {
        let mut w = XmlWriter::new();
        w.start("w:styles", &[("xmlns:w", ns::WORDML)]);
        w.start("w:docDefaults", &[]);
        w.start("w:rPrDefault", &[]);
        w.start("w:rPr", &[]);
        w.empty(
            "w:rFonts",
            &[
                ("w:asciiTheme", "minorHAnsi"),
                ("w:hAnsiTheme", "minorHAnsi"),
                ("w:eastAsiaTheme", "minorEastAsia"),
                ("w:cstheme", "minorBidi"),
            ],
        );
        w.empty("w:sz", &[("w:val", "22")]);
        w.empty("w:szCs", &[("w:val", "22")]);
        w.empty("w:lang", &[("w:val", &self.language)]);
        w.end("w:rPr");
        w.end("w:rPrDefault");
        w.start("w:pPrDefault", &[]);
        w.start("w:pPr", &[]);
        w.empty(
            "w:spacing",
            &[
                ("w:after", "160"),
                ("w:line", "259"),
                ("w:lineRule", "auto"),
            ],
        );
        w.end("w:pPr");
        w.end("w:pPrDefault");
        w.end("w:docDefaults");

        w.start(
            "w:style",
            &[
                ("w:type", "paragraph"),
                ("w:default", "1"),
                ("w:styleId", "Normal"),
            ],
        );
        w.empty("w:name", &[("w:val", "Normal")]);
        w.empty("w:qFormat", &[]);
        w.end("w:style");
        w.start(
            "w:style",
            &[
                ("w:type", "character"),
                ("w:default", "1"),
                ("w:styleId", "DefaultParagraphFont"),
            ],
        );
        w.empty("w:name", &[("w:val", "Default Paragraph Font")]);
        w.empty("w:uiPriority", &[("w:val", "1")]);
        w.empty("w:semiHidden", &[]);
        w.empty("w:unhideWhenUsed", &[]);
        w.end("w:style");
        for (id, name, size, outline) in [
            ("Title", "Title", "56", None),
            ("Heading1", "heading 1", "32", Some("0")),
        ] {
            w.start("w:style", &[("w:type", "paragraph"), ("w:styleId", id)]);
            w.empty("w:name", &[("w:val", name)]);
            w.empty("w:basedOn", &[("w:val", "Normal")]);
            w.empty("w:next", &[("w:val", "Normal")]);
            w.empty("w:qFormat", &[]);
            w.start("w:pPr", &[]);
            w.empty("w:keepNext", &[]);
            if let Some(level) = outline {
                w.empty("w:outlineLvl", &[("w:val", level)]);
            }
            w.end("w:pPr");
            w.start("w:rPr", &[]);
            w.empty(
                "w:rFonts",
                &[
                    ("w:asciiTheme", "majorHAnsi"),
                    ("w:hAnsiTheme", "majorHAnsi"),
                    ("w:eastAsiaTheme", "majorEastAsia"),
                    ("w:cstheme", "majorBidi"),
                ],
            );
            w.empty("w:sz", &[("w:val", size)]);
            w.empty("w:szCs", &[("w:val", size)]);
            w.end("w:rPr");
            w.end("w:style");
        }
        w.end("w:styles");
        w.finish()
    }
}

/// `settings.xml`: Word 2013 and later compatibility, as the fixtures of
/// `tests/office` write it.
fn settings() -> Vec<u8> {
    let mut w = XmlWriter::new();
    w.start("w:settings", &[("xmlns:w", ns::WORDML)]);
    w.empty("w:defaultTabStop", &[("w:val", "720")]);
    w.empty("w:characterSpacingControl", &[("w:val", "doNotCompress")]);
    w.start("w:compat", &[]);
    w.empty(
        "w:compatSetting",
        &[
            ("w:name", "compatibilityMode"),
            ("w:uri", "http://schemas.microsoft.com/office/word"),
            ("w:val", "15"),
        ],
    );
    w.end("w:compat");
    w.end("w:settings");
    w.finish()
}

fn write_run(w: &mut XmlWriter, run: &Run) {
    w.start("w:r", &[]);
    if run.bold || run.italic {
        w.start("w:rPr", &[]);
        if run.bold {
            w.empty("w:b", &[]);
        }
        if run.italic {
            w.empty("w:i", &[]);
        }
        w.end("w:rPr");
    }
    for (segment, separator) in segments(&run.text) {
        if !segment.is_empty() {
            w.text_element("w:t", &[("xml:space", "preserve")], segment);
        }
        match separator {
            Some('\t') => w.empty("w:tab", &[]),
            Some(_) => w.empty("w:br", &[]),
            None => {}
        }
    }
    w.end("w:r");
}

/// An inline picture: `w:drawing` with `wp:inline`, its `docPr` numbered
/// from 1 in document order.
fn write_picture(w: &mut XmlWriter, picture: &Picture, id: u32, blip: impl FnOnce(&mut XmlWriter)) {
    let id = id.to_string();
    let name = format!("Picture {id}");
    let cx = picture.width.max(0).to_string();
    let cy = picture.height.max(0).to_string();
    w.start("w:r", &[]);
    w.start("w:drawing", &[]);
    w.start(
        "wp:inline",
        &[
            ("distT", "0"),
            ("distB", "0"),
            ("distL", "0"),
            ("distR", "0"),
        ],
    );
    w.empty("wp:extent", &[("cx", &cx), ("cy", &cy)]);
    w.empty(
        "wp:effectExtent",
        &[("l", "0"), ("t", "0"), ("r", "0"), ("b", "0")],
    );
    w.empty(
        "wp:docPr",
        &[("id", &id), ("name", &name), ("descr", &picture.alt)],
    );
    w.start("wp:cNvGraphicFramePr", &[]);
    w.empty("a:graphicFrameLocks", &[("noChangeAspect", "1")]);
    w.end("wp:cNvGraphicFramePr");
    w.start("a:graphic", &[]);
    w.start("a:graphicData", &[("uri", ns::PICTURE)]);
    w.start("pic:pic", &[]);
    w.start("pic:nvPicPr", &[]);
    w.empty(
        "pic:cNvPr",
        &[("id", &id), ("name", &name), ("descr", &picture.alt)],
    );
    w.empty("pic:cNvPicPr", &[]);
    w.end("pic:nvPicPr");
    w.start("pic:blipFill", &[]);
    blip(w);
    w.start("a:stretch", &[]);
    w.empty("a:fillRect", &[]);
    w.end("a:stretch");
    w.end("pic:blipFill");
    w.start("pic:spPr", &[]);
    w.start("a:xfrm", &[]);
    w.empty("a:off", &[("x", "0"), ("y", "0")]);
    w.empty("a:ext", &[("cx", &cx), ("cy", &cy)]);
    w.end("a:xfrm");
    w.start("a:prstGeom", &[("prst", "rect")]);
    w.empty("a:avLst", &[]);
    w.end("a:prstGeom");
    w.end("pic:spPr");
    w.end("pic:pic");
    w.end("a:graphicData");
    w.end("a:graphic");
    w.end("wp:inline");
    w.end("w:drawing");
    w.end("w:r");
}
