//! A minimal PPTX writer: slides of text boxes and pictures on one blank
//! master and layout, with a theme.
//!
//! It holds the package layer to what PowerPoint needs to open a
//! presentation without repair, as the fixtures of `tests/office` do.
//! Masters and layouts from stylesheets, placeholders, slide fitting and
//! animation (SPEC §11.3) build on it (#92).

use crate::archive::ZipOptions;
use crate::content::{Picture, Run, segments};
use crate::media::{Media, write_blip};
use crate::opc::{Error, Package, PartId, content_type, rel_type};
use crate::provenance::{Emitted, ProvenanceLog};
use crate::report::ExportReport;
use crate::theme::{FontSlot, Theme};
use crate::xml::XmlWriter;
use crate::{Written, ns};

/// A rectangle on a slide, in EMU from the slide's top left corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Frame {
    /// Left edge.
    pub x: i64,
    /// Top edge.
    pub y: i64,
    /// Width.
    pub width: i64,
    /// Height.
    pub height: i64,
}

/// A text box.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TextBox {
    /// Where it is.
    pub frame: Frame,
    /// Its paragraphs, each a list of runs.
    pub paragraphs: Vec<Vec<Run>>,
    /// The size of its text in hundredths of a point (`1800` for 18pt).
    pub size: u32,
}

/// What a slide shows.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Shape {
    /// A text box.
    Text(TextBox),
    /// A picture whose top left corner is at `(x, y)`, in EMU.
    Picture {
        /// Left edge.
        x: i64,
        /// Top edge.
        y: i64,
        /// The picture, with its size.
        picture: Picture,
    },
}

/// A slide.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Slide {
    /// Its shapes, back to front.
    pub shapes: Vec<Shape>,
}

/// A presentation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Pptx {
    /// The theme.
    pub theme: Theme,
    /// The language of the text, as a BCP 47 tag (`en-GB`).
    pub language: String,
    /// The slide size in EMU, (width, height).
    pub size: (i64, i64),
    /// The slides.
    pub slides: Vec<Slide>,
}

impl Default for Pptx {
    /// A 16:9 presentation (13.333 by 7.5 inches).
    fn default() -> Self {
        Self {
            theme: Theme::default(),
            language: "en-GB".to_owned(),
            size: (12_192_000, 6_858_000),
            slides: Vec::new(),
        }
    }
}

/// The spTree's own group shape, which every slide, layout and master
/// starts with.
const GROUP: &str = concat!(
    r#"<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>"#,
    r#"<p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/>"#,
    r#"<a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>"#,
);

/// The ids of the first slide master and layout: PresentationML numbers
/// them from 2^31, and slides from 256.
const MASTER_ID: u32 = 2_147_483_648;

fn start_presentation_part(w: &mut XmlWriter, name: &str, extra: &[(&str, &str)]) {
    let mut attrs = vec![
        ("xmlns:a", ns::DRAWINGML),
        ("xmlns:r", rel_type::NAMESPACE),
        ("xmlns:p", ns::PRESENTATIONML),
    ];
    attrs.extend_from_slice(extra);
    w.start(name, &attrs);
}

impl Pptx {
    /// Writes the presentation.
    pub fn write(&self, options: &ZipOptions) -> Result<Written, Error> {
        let mut pkg = Package::new();
        let presentation = pkg.add_part(
            "/ppt/presentation.xml",
            content_type::PPTX_PRESENTATION,
            Vec::new(),
        )?;
        pkg.relate_package(rel_type::OFFICE_DOCUMENT, presentation);
        let master = pkg.add_part(
            "/ppt/slideMasters/slideMaster1.xml",
            content_type::PPTX_SLIDE_MASTER,
            Vec::new(),
        )?;
        let layout = pkg.add_part(
            "/ppt/slideLayouts/slideLayout1.xml",
            content_type::PPTX_SLIDE_LAYOUT,
            layout(),
        )?;
        let theme = pkg.add_part(
            "/ppt/theme/theme1.xml",
            content_type::THEME,
            self.theme.to_xml(),
        )?;
        let master_rel = pkg.relate(presentation, rel_type::SLIDE_MASTER, master);
        let layout_rel = pkg.relate(master, rel_type::SLIDE_LAYOUT, layout);
        pkg.relate(master, rel_type::THEME, theme);
        pkg.relate(layout, rel_type::SLIDE_MASTER, master);
        pkg.set_data(master, slide_master(layout_rel.as_str()));

        let mut media = Media::new("/ppt/media");
        let mut log = ProvenanceLog::new();
        let mut slide_rels = Vec::new();
        for (i, slide) in self.slides.iter().enumerate() {
            let name = format!("/ppt/slides/slide{}.xml", i + 1);
            let part = pkg.add_part(&name, content_type::PPTX_SLIDE, Vec::new())?;
            pkg.relate(part, rel_type::SLIDE_LAYOUT, layout);
            let xml = self.slide(slide, &mut pkg, part, &mut media, &mut log, &name)?;
            pkg.set_data(part, xml);
            slide_rels.push(pkg.relate(presentation, rel_type::SLIDE, part));
        }
        pkg.relate(presentation, rel_type::THEME, theme);

        let mut w = XmlWriter::new();
        start_presentation_part(&mut w, "p:presentation", &[("saveSubsetFonts", "1")]);
        w.start("p:sldMasterIdLst", &[]);
        w.empty(
            "p:sldMasterId",
            &[
                ("id", &MASTER_ID.to_string()),
                ("r:id", master_rel.as_str()),
            ],
        );
        w.end("p:sldMasterIdLst");
        if !slide_rels.is_empty() {
            w.start("p:sldIdLst", &[]);
            for (i, rel) in slide_rels.iter().enumerate() {
                w.empty(
                    "p:sldId",
                    &[("id", &(256 + i).to_string()), ("r:id", rel.as_str())],
                );
            }
            w.end("p:sldIdLst");
        }
        w.empty(
            "p:sldSz",
            &[
                ("cx", &slide_side(self.size.0)),
                ("cy", &slide_side(self.size.1)),
            ],
        );
        w.empty("p:notesSz", &[("cx", "6858000"), ("cy", "9144000")]);
        w.end("p:presentation");
        pkg.set_data(presentation, w.finish());

        let mut report = ExportReport::new();
        report.font(self.theme.font(FontSlot::Minor), false);
        report.font(self.theme.font(FontSlot::Major), false);
        Ok(Written {
            bytes: pkg.write(options)?,
            provenance: log,
            report,
        })
    }

    fn slide(
        &self,
        slide: &Slide,
        pkg: &mut Package,
        part: PartId,
        media: &mut Media,
        log: &mut ProvenanceLog,
        name: &str,
    ) -> Result<Vec<u8>, Error> {
        let mut w = XmlWriter::new();
        start_presentation_part(&mut w, "p:sld", &[]);
        w.start("p:cSld", &[]);
        w.start("p:spTree", &[]);
        w.raw(GROUP);
        // The paragraphs of a slide, counted across its text boxes.
        let mut paragraph = 0u32;
        for (i, shape) in slide.shapes.iter().enumerate() {
            let id = (i + 2).to_string();
            match shape {
                Shape::Text(text) => {
                    let shape_name = format!("TextBox {}", i + 1);
                    w.start("p:sp", &[]);
                    w.start("p:nvSpPr", &[]);
                    w.empty("p:cNvPr", &[("id", &id), ("name", &shape_name)]);
                    w.empty("p:cNvSpPr", &[("txBox", "1")]);
                    w.empty("p:nvPr", &[]);
                    w.end("p:nvSpPr");
                    w.start("p:spPr", &[]);
                    write_xfrm(&mut w, text.frame);
                    w.start("a:prstGeom", &[("prst", "rect")]);
                    w.empty("a:avLst", &[]);
                    w.end("a:prstGeom");
                    w.empty("a:noFill", &[]);
                    w.end("p:spPr");
                    w.start("p:txBody", &[]);
                    w.start("a:bodyPr", &[("wrap", "square"), ("rtlCol", "0")]);
                    w.empty("a:noAutofit", &[]);
                    w.end("a:bodyPr");
                    w.empty("a:lstStyle", &[]);
                    // DrawingML allows sizes of 1pt to 4,000pt.
                    let size = text.size.clamp(100, 400_000).to_string();
                    let paragraphs: &[Vec<Run>] = if text.paragraphs.is_empty() {
                        &[Vec::new()]
                    } else {
                        &text.paragraphs
                    };
                    for runs in paragraphs {
                        w.start("a:p", &[]);
                        for run in runs {
                            self.write_run(&mut w, run, &size);
                            log.record(
                                name,
                                paragraph,
                                Emitted::Run(run.text.clone()),
                                run.provenance,
                            );
                        }
                        w.empty("a:endParaRPr", &[("lang", &self.language), ("sz", &size)]);
                        w.end("a:p");
                        paragraph += 1;
                    }
                    w.end("p:txBody");
                    w.end("p:sp");
                }
                Shape::Picture { x, y, picture } => {
                    let parts = media.add(pkg, &picture.image)?;
                    let ids = parts.relate(pkg, part);
                    let shape_name = format!("Picture {}", i + 1);
                    w.start("p:pic", &[]);
                    w.start("p:nvPicPr", &[]);
                    w.empty(
                        "p:cNvPr",
                        &[("id", &id), ("name", &shape_name), ("descr", &picture.alt)],
                    );
                    w.start("p:cNvPicPr", &[]);
                    w.empty("a:picLocks", &[("noChangeAspect", "1")]);
                    w.end("p:cNvPicPr");
                    w.empty("p:nvPr", &[]);
                    w.end("p:nvPicPr");
                    w.start("p:blipFill", &[]);
                    write_blip(&mut w, &ids);
                    crate::content::write_src_rect(&mut w, picture.clip.as_ref());
                    w.start("a:stretch", &[]);
                    w.empty("a:fillRect", &[]);
                    w.end("a:stretch");
                    w.end("p:blipFill");
                    w.start("p:spPr", &[]);
                    write_xfrm(
                        &mut w,
                        Frame {
                            x: *x,
                            y: *y,
                            width: picture.width,
                            height: picture.height,
                        },
                    );
                    crate::content::write_picture_geometry(
                        &mut w,
                        picture.width,
                        picture.height,
                        picture.clip.as_ref(),
                    );
                    w.end("p:spPr");
                    w.end("p:pic");
                    log.record(
                        name,
                        paragraph,
                        Emitted::Picture {
                            alt: picture.alt.clone(),
                        },
                        picture.provenance,
                    );
                    // A picture counts as a paragraph of its own, so it is
                    // never joined to the text of another shape.
                    paragraph += 1;
                }
            }
        }
        w.end("p:spTree");
        w.end("p:cSld");
        w.start("p:clrMapOvr", &[]);
        w.empty("a:masterClrMapping", &[]);
        w.end("p:clrMapOvr");
        w.end("p:sld");
        Ok(w.finish())
    }

    fn write_run(&self, w: &mut XmlWriter, run: &Run, size: &str) {
        let mut attrs = vec![("lang", self.language.as_str()), ("sz", size)];
        if run.bold {
            attrs.push(("b", "1"));
        }
        if run.italic {
            attrs.push(("i", "1"));
        }
        // Tabs stay in the text, in runs of their own; line feeds are
        // breaks.
        for (segment, separator) in segments(&run.text) {
            if !segment.is_empty() || separator.is_none() {
                w.start("a:r", &[]);
                w.empty("a:rPr", &attrs);
                w.text_element("a:t", &[], segment);
                w.end("a:r");
            }
            match separator {
                Some('\t') => {
                    w.start("a:r", &[]);
                    w.empty("a:rPr", &attrs);
                    w.text_element("a:t", &[], "\t");
                    w.end("a:r");
                }
                Some(_) => {
                    w.start("a:br", &[]);
                    w.empty("a:rPr", &attrs);
                    w.end("a:br");
                }
                None => {}
            }
        }
    }
}

/// A side of the slide, clamped to the 1in to 56in PresentationML allows.
fn slide_side(emu: i64) -> String {
    emu.clamp(914_400, 51_206_400).to_string()
}

fn write_xfrm(w: &mut XmlWriter, frame: Frame) {
    w.start("a:xfrm", &[]);
    w.empty(
        "a:off",
        &[("x", &frame.x.to_string()), ("y", &frame.y.to_string())],
    );
    w.empty(
        "a:ext",
        &[
            ("cx", &frame.width.max(0).to_string()),
            ("cy", &frame.height.max(0).to_string()),
        ],
    );
    w.end("a:xfrm");
}

/// The slide master: a background from the theme, no shapes, the colour
/// map that ties the theme's slots to text and background, and its one
/// layout.
fn slide_master(layout_rel: &str) -> Vec<u8> {
    let mut w = XmlWriter::new();
    start_presentation_part(&mut w, "p:sldMaster", &[]);
    w.start("p:cSld", &[]);
    w.start("p:bg", &[]);
    w.start("p:bgRef", &[("idx", "1001")]);
    w.empty("a:schemeClr", &[("val", "bg1")]);
    w.end("p:bgRef");
    w.end("p:bg");
    w.start("p:spTree", &[]);
    w.raw(GROUP);
    w.end("p:spTree");
    w.end("p:cSld");
    w.empty(
        "p:clrMap",
        &[
            ("bg1", "lt1"),
            ("tx1", "dk1"),
            ("bg2", "lt2"),
            ("tx2", "dk2"),
            ("accent1", "accent1"),
            ("accent2", "accent2"),
            ("accent3", "accent3"),
            ("accent4", "accent4"),
            ("accent5", "accent5"),
            ("accent6", "accent6"),
            ("hlink", "hlink"),
            ("folHlink", "folHlink"),
        ],
    );
    w.start("p:sldLayoutIdLst", &[]);
    w.empty(
        "p:sldLayoutId",
        &[("id", &(MASTER_ID + 1).to_string()), ("r:id", layout_rel)],
    );
    w.end("p:sldLayoutIdLst");
    w.end("p:sldMaster");
    w.finish()
}

/// The blank layout.
fn layout() -> Vec<u8> {
    let mut w = XmlWriter::new();
    start_presentation_part(
        &mut w,
        "p:sldLayout",
        &[("type", "blank"), ("preserve", "1")],
    );
    w.start("p:cSld", &[("name", "Blank")]);
    w.start("p:spTree", &[]);
    w.raw(GROUP);
    w.end("p:spTree");
    w.end("p:cSld");
    w.start("p:clrMapOvr", &[]);
    w.empty("a:masterClrMapping", &[]);
    w.end("p:clrMapOvr");
    w.end("p:sldLayout");
    w.finish()
}
