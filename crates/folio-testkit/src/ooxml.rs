//! OOXML golden files and the Office check's packages (SPEC §14.2,
//! decision D-88-1).
//!
//! A DOCX or PPTX file is a zip package of XML parts and media. Its golden
//! file is its normalised text ([`normalise`]): every entry in package
//! order with its compression, time stamp, system and mode, each XML part pretty-printed with one
//! element a line and attributes in a stable order, and each other part by
//! its size and SHA-256 digest. A diff of two of them reads as "this run
//! lost its bold" or "this image changed", and the same package always
//! gives the same text.
//!
//! The packages checked are [`outputs`]: every Office output of every
//! corpus build ([`corpus_outputs`]: the builds whose targets the
//! manifests declare as `docx` or `pptx`, once `folio::compile` writes
//! them) and the minimal packages of `folio-ooxml`'s own writers
//! ([`samples`]). `tests/it/golden.rs` compares their normalised text with
//! `tests/golden/ooxml/<name>.txt` and, when [`OUT`] names a directory,
//! writes the packages there, where `tests/office/check.py` validates them
//! with the Open XML SDK and opens them in LibreOffice.

use std::fmt::Write as _;
use std::io::{Cursor, Read};

use folio::{BuildMode, OfficeMode, Target};
use folio_ooxml::ZipOptions;
use folio_ooxml::content::{EMU_PER_PT, Picture, Run};
use folio_ooxml::deck::{Deck, DeckSlide, Layout, Shape as DeckShape};
use folio_ooxml::docx::drawing::{
    Anchored, Distance, Floated, InlineDrawing, Position, Relative, Wrap,
};
use folio_ooxml::docx::{
    BuiltinStyle, Docx, Field, Inline, PageSetup, Paragraph, RunFormat, Section,
};
use folio_ooxml::media::Image;
use folio_ooxml::pptx::{Frame, Pptx, Shape, Slide, TextBox};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::shapes;
use folio_ooxml::theme::{ColorSlot, FontSlot, Rgb, Theme};
use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use sha2::{Digest, Sha256};

use crate::corpus;

/// The variable naming a directory to write the checked packages to, for
/// `tests/office/check.py`.
pub const OUT: &str = "FOLIO_OOXML_OUT";

/// An Office file to check: its name with its extension, and its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    /// The file name: the build's name as the layout golden files name it,
    /// with the target's extension (`exam-exam.docx`), or a sample's name.
    pub name: String,
    /// The package's bytes.
    pub bytes: Vec<u8>,
}

/// Every package the Office check covers but the easy-to-edit ones
/// ([`corpus_outputs`] of [`OfficeMode::Editable`]): those of the corpus,
/// then [`samples`], with notes on the corpus builds that wrote nothing.
pub fn outputs() -> (Vec<Package>, Vec<String>) {
    let (mut packages, notes) = corpus_outputs(OfficeMode::MatchPdf);
    packages.extend(samples());
    (packages, notes)
}

/// The DOCX and PPTX outputs of every corpus build, in every variant and
/// version, in corpus order, written in `mode` (SPEC §11.5); only DOCX for
/// easy-to-edit files, which PPTX has none of yet. A build whose target has no writer yet gives
/// no file: it is left out with a note, and is picked up without a change
/// here once `folio::compile` writes it.
///
/// # Panics
///
/// When the corpus cannot be read or a build is cancelled.
pub fn corpus_outputs(mode: OfficeMode) -> (Vec<Package>, Vec<String>) {
    let mut packages = Vec::new();
    let mut notes = Vec::new();
    for project in corpus::projects() {
        let mut world = project.world(BuildMode::Ci);
        world.set_office_mode(mode);
        for build in world.versioned_builds() {
            let (variant, version, target) = (build.variant, build.version, build.target);
            if !matches!(target, Target::Docx | Target::Pptx) {
                continue;
            }
            if mode == OfficeMode::Editable && target == Target::Pptx {
                continue;
            }
            let name = format!(
                "{}.{}",
                project.versioned_build_name(variant.as_ref(), version.as_ref()),
                target.as_str()
            );
            let compiled =
                folio::compile_versioned(&world, target, variant.as_ref(), version.as_ref())
                    .expect("nothing cancels the build");
            match compiled.output {
                Some(bytes) => packages.push(Package {
                    name,
                    bytes: bytes.to_vec(),
                }),
                None => notes.push(format!("{name}: the build wrote no file")),
            }
        }
    }
    (packages, notes)
}

/// The minimal DOCX and PPTX packages of `folio-ooxml`'s writers: text
/// with characters XML escapes, a tab and a line break, a bold run, PNG
/// and SVG pictures (one of them twice), and two slides.
///
/// # Panics
///
/// When a writer fails, which these documents never make it do.
pub fn samples() -> Vec<Package> {
    let options = ZipOptions::default();
    vec![
        Package {
            name: "folio-ooxml-minimal.docx".into(),
            bytes: sample_docx()
                .write(&options)
                .expect("the sample DOCX")
                .bytes,
        },
        Package {
            name: "folio-ooxml-minimal.pptx".into(),
            bytes: sample_pptx()
                .write(&options)
                .expect("the sample PPTX")
                .bytes,
        },
        Package {
            name: "folio-ooxml-shapes.docx".into(),
            bytes: shapes_docx()
                .write(&options)
                .expect("the shapes DOCX")
                .bytes,
        },
        Package {
            name: "folio-ooxml-headers.docx".into(),
            bytes: headers_docx()
                .write(&options)
                .expect("the headers DOCX")
                .bytes,
        },
        Package {
            name: "folio-ooxml-shapes.pptx".into(),
            bytes: shapes_deck()
                .write(&options)
                .expect("the shapes PPTX")
                .bytes,
        },
    ]
}

/// A drawing of every kind of primitive the shapes writer writes (SPEC
/// §9.4, #1143): a group of a rectangle with a translucent fill and a
/// circle, a dashed line with a drawn head and tail, a closed polygon, a
/// smooth open path, hatching as strokes, a symbol, and labels of text and
/// of a formula, 200 by 120 points.
pub fn sample_drawing() -> shapes::Drawing {
    use shapes::{
        Cap, Drawing, End, EndKind, Geometry, Group, Item, Join, Label, Line, Look, Path, Piece,
        Preset, Rgba, Segment, Shape,
    };
    let pt = |x: i64, y: i64| (x * EMU_PER_PT, y * EMU_PER_PT);
    let blue = Rgb(0x25, 0x63, 0xEB);
    let line = |dash: Vec<i64>| Line {
        color: Rgba::opaque(Rgb(0x1F, 0x29, 0x37)),
        width: EMU_PER_PT,
        dash,
        cap: Cap::Butt,
        join: Join::Miter,
        head: None,
        tail: None,
    };
    let path = |segments: Vec<Segment>, filled: bool| Path {
        segments,
        filled,
        stroked: !filled,
    };
    let shape = |name: &str, geometry, fill, line, p| {
        Item::Shape(Shape {
            name: name.into(),
            geometry,
            fill,
            line,
            text: None,
            provenance: ProvenanceId(p),
        })
    };
    let look = Look {
        font: "DejaVu Sans".into(),
        size: 1000,
        color: Rgb(0x1F, 0x29, 0x37),
        bold: false,
        italic: false,
        caps: false,
        baseline: 0,
        spacing: 0,
        hidden: false,
    };
    let span = folio_syntax::Span::detached();
    let formula = folio_math::Formula::row(
        folio_math::Row::new([
            folio_math::Node::symbol('v', span),
            folio_math::Node::symbol('=', span),
            folio_math::Node::number("12".into(), span),
        ]),
        span,
    );
    let math = folio_ooxml::omml::Math {
        formula,
        number: folio_math::NumberFormat::POINT,
        vector: folio_math::layout::VectorStyle::BoldUpright,
        bold: false,
        line: None,
        display: false,
        enlarge: None,
        upright_text: false,
        paragraph: false,
        provenance: ProvenanceId(31),
    };
    Drawing {
        width: 200 * EMU_PER_PT,
        height: 120 * EMU_PER_PT,
        name: "draw".into(),
        alt: "A box, a ball and the velocity of the ball".into(),
        items: vec![
            Item::Group(Group {
                name: "group.body".into(),
                items: vec![
                    shape(
                        "shape.box",
                        Geometry::Preset {
                            kind: Preset::Rect,
                            at: pt(10, 60),
                            width: 60 * EMU_PER_PT,
                            height: 40 * EMU_PER_PT,
                        },
                        Some(Rgba {
                            rgb: blue,
                            alpha: 96,
                            slot: None,
                        }),
                        Some(line(Vec::new())),
                        21,
                    ),
                    shape(
                        "shape.ball",
                        Geometry::Preset {
                            kind: Preset::Ellipse,
                            at: pt(90, 70),
                            width: 20 * EMU_PER_PT,
                            height: 20 * EMU_PER_PT,
                        },
                        Some(Rgba::opaque(blue)),
                        None,
                        22,
                    ),
                ],
                provenance: ProvenanceId(20),
            }),
            shape(
                "arrow.velocity",
                Geometry::Line {
                    from: pt(110, 80),
                    to: pt(170, 40),
                },
                None,
                Some(Line {
                    head: Some(End {
                        kind: EndKind::Stealth,
                        size: 6 * EMU_PER_PT,
                        drawn: vec![path(
                            vec![
                                Segment::Move(pt(170, 40)),
                                Segment::Line(pt(162, 41)),
                                Segment::Line(pt(165, 44)),
                                Segment::Line(pt(165, 48)),
                                Segment::Close,
                            ],
                            true,
                        )],
                    }),
                    tail: Some(End {
                        kind: EndKind::Bar,
                        size: 4 * EMU_PER_PT,
                        drawn: vec![path(
                            vec![Segment::Move(pt(108, 77)), Segment::Line(pt(112, 83))],
                            false,
                        )],
                    }),
                    ..line(vec![3 * EMU_PER_PT, 2 * EMU_PER_PT])
                }),
                23,
            ),
            shape(
                "shape.ground",
                Geometry::Custom(vec![path(
                    vec![
                        Segment::Move(pt(0, 100)),
                        Segment::Line(pt(200, 100)),
                        Segment::Line(pt(200, 110)),
                        Segment::Line(pt(0, 110)),
                        Segment::Close,
                    ],
                    true,
                )]),
                Some(Rgba::opaque(Rgb(0xE5, 0xE7, 0xEB))),
                None,
                24,
            ),
            shape(
                "shape.ground hatching",
                Geometry::Custom(
                    (0..10)
                        .map(|i| {
                            path(
                                vec![
                                    Segment::Move(pt(i * 20, 110)),
                                    Segment::Line(pt(i * 20 + 10, 100)),
                                ],
                                false,
                            )
                        })
                        .collect(),
                ),
                None,
                Some(Line {
                    width: EMU_PER_PT / 2,
                    ..line(Vec::new())
                }),
                24,
            ),
            shape(
                "path.trajectory",
                Geometry::Custom(vec![path(
                    vec![
                        Segment::Move(pt(100, 70)),
                        Segment::Cubic(pt(120, 10), pt(160, 10), pt(190, 95)),
                    ],
                    false,
                )]),
                None,
                Some(line(vec![EMU_PER_PT, 2 * EMU_PER_PT])),
                25,
            ),
            shape(
                "path.trajectory symbol",
                Geometry::Custom(vec![path(
                    vec![
                        Segment::Move(pt(145, 28)),
                        Segment::Line(pt(148, 31)),
                        Segment::Line(pt(145, 34)),
                        Segment::Line(pt(142, 31)),
                        Segment::Close,
                    ],
                    true,
                )]),
                Some(Rgba::opaque(Rgb(0xDC, 0x26, 0x26))),
                None,
                25,
            ),
            Item::Label(Label {
                name: "label.title".into(),
                at: pt(10, 10),
                width: 80 * EMU_PER_PT,
                height: 14 * EMU_PER_PT,
                turns: 0,
                baseline: 0,
                line: 0,
                stands: shapes::Stands::Beside,
                pieces: vec![Piece::Run {
                    text: "Box & ball <1>".into(),
                    look: Look {
                        bold: true,
                        ..look.clone()
                    },
                    provenance: ProvenanceId(30),
                }],
                wraps: false,
                align: shapes::TextAlign::Start,
                provenance: ProvenanceId(30),
            }),
            // A disc with its number as its own text (#1644).
            Item::Shape(Shape {
                name: "shape.disc".into(),
                geometry: Geometry::Preset {
                    kind: Preset::Ellipse,
                    at: pt(100, 10),
                    width: 16 * EMU_PER_PT,
                    height: 16 * EMU_PER_PT,
                },
                fill: Some(Rgba::opaque(Rgb(0x1F, 0x5F, 0xA8))),
                line: None,
                text: Some(Box::new(Label {
                    name: "shape.disc label".into(),
                    at: pt(104, 13),
                    width: 8 * EMU_PER_PT,
                    height: 10 * EMU_PER_PT,
                    turns: 0,
                    baseline: 0,
                    line: 0,
                    stands: shapes::Stands::Beside,
                    pieces: vec![Piece::Run {
                        text: "3".into(),
                        look: Look {
                            bold: true,
                            color: Rgb(0xFF, 0xFF, 0xFF),
                            ..look.clone()
                        },
                        provenance: ProvenanceId(33),
                    }],
                    wraps: false,
                    align: shapes::TextAlign::Start,
                    provenance: ProvenanceId(33),
                })),
                provenance: ProvenanceId(33),
            }),
            Item::Label(Label {
                name: "arrow.velocity label".into(),
                at: pt(150, 50),
                width: 46 * EMU_PER_PT,
                height: 14 * EMU_PER_PT,
                turns: 0,
                baseline: 0,
                line: 0,
                stands: shapes::Stands::Beside,
                pieces: vec![
                    Piece::Math {
                        math,
                        look: look.clone(),
                        fallback: "v equals 12".into(),
                    },
                    Piece::Run {
                        text: " m/s".into(),
                        look,
                        provenance: ProvenanceId(32),
                    },
                ],
                wraps: false,
                align: shapes::TextAlign::Start,
                provenance: ProvenanceId(23),
            }),
        ],
        provenance: ProvenanceId(19),
    }
}

/// The sample drawing as Word writes it, with a picture for a fallback.
fn word_drawing() -> InlineDrawing {
    let drawing = sample_drawing();
    let fallback = Picture {
        image: Image::Png(PNG.to_vec()),
        width: drawing.width,
        height: drawing.height,
        alt: drawing.alt.clone(),
        provenance: drawing.provenance,
        clip: None,
    };
    InlineDrawing {
        drawing,
        fallback,
        position: None,
    }
}

/// A Word document whose header holds a picture and a drawing in the
/// line, and whose footer a drawing anchored behind the page's text from
/// its corner (#1221), each related to the images of its own part.
fn headers_docx() -> Docx {
    let logo = Picture {
        image: Image::Png(PNG.to_vec()),
        width: 12 * EMU_PER_PT,
        height: 12 * EMU_PER_PT,
        alt: "The school's logo".into(),
        provenance: ProvenanceId(40),
        clip: None,
    };
    let drawing = word_drawing();
    let behind = Anchored {
        width: drawing.drawing.width,
        height: drawing.drawing.height,
        content: Floated::Drawing(Box::new(drawing.clone())),
        horizontal: Position::Offset(Relative::Page, 18 * EMU_PER_PT),
        vertical: Position::Offset(Relative::Page, 24 * EMU_PER_PT),
        wrap: Wrap::Behind,
        distance: Distance::default(),
        name: "frame".into(),
        alt: String::new(),
        overlap: true,
        look: None,
        provenance: ProvenanceId(41),
    };
    let line = |content: Vec<Inline>| Paragraph {
        content,
        ..Paragraph::default()
    };
    let mut section = Section::new(PageSetup {
        top: 3_600,
        header: 400,
        ..PageSetup::default()
    });
    section.headers.default = vec![line(vec![
        Inline::Picture(logo),
        Inline::Run(Run::new(" Mechanics ", ProvenanceId(42)).into()),
        Inline::Drawing(Box::new(drawing)),
    ])];
    section.footers.default = vec![line(vec![
        Inline::Run(Run::new("Turn over", ProvenanceId(43)).into()),
        Inline::Anchored(Box::new(behind)),
    ])];
    Docx {
        theme: theme(),
        sections: vec![section],
        ..Docx::of_paragraphs(vec![line(vec![Inline::Run(
            Run::new(TITLE, ProvenanceId(1)).into(),
        )])])
    }
}

/// A Word document of a paragraph and the sample drawing in the line.
fn shapes_docx() -> Docx {
    let drawing = word_drawing();
    Docx {
        theme: theme(),
        ..Docx::of_paragraphs(vec![
            Paragraph {
                content: vec![Inline::Run(Run::new(TITLE, ProvenanceId(1)).into())],
                ..Paragraph::new(BuiltinStyle::Title)
            },
            Paragraph {
                content: vec![Inline::Drawing(Box::new(drawing))],
                ..Paragraph::new(BuiltinStyle::Normal)
            },
        ])
    }
}

/// A deck of one slide that holds the sample drawing.
fn shapes_deck() -> Deck {
    let drawing = sample_drawing();
    let frame = Frame {
        x: 72 * EMU_PER_PT,
        y: 72 * EMU_PER_PT,
        width: drawing.width * 2,
        height: drawing.height * 2,
    };
    let mut slide = DeckSlide::new(0);
    slide.shapes.push(DeckShape::Drawing {
        frame,
        drawing: Box::new(drawing),
    });
    Deck {
        theme: theme(),
        layouts: vec![Layout {
            name: "Blank".into(),
            placeholders: Vec::new(),
        }],
        slides: vec![slide],
        ..Deck::default()
    }
}

/// A PNG of 4 by 4 pixels in the accent colour.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x04, 0x08, 0x02, 0x00, 0x00, 0x00, 0x26, 0x93, 0x09,
    0x29, 0x00, 0x00, 0x00, 0x10, 0x49, 0x44, 0x41, 0x54, 0x78, 0xDA, 0x63, 0x50, 0x4D, 0x7E, 0x0D,
    0x47, 0x0C, 0xC4, 0x71, 0x00, 0x4E, 0xD2, 0x17, 0x31, 0xBB, 0xEE, 0xE2, 0xF2, 0x00, 0x00, 0x00,
    0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

const TITLE: &str = "Projectile motion";
const BODY: &str = "A ball leaves the ground at 12 m/s & 50° <above> the horizontal.";

fn svg() -> Image {
    Image::Svg {
        svg: br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><circle cx="20" cy="20" r="18" fill="#2563EB"/></svg>"##.to_vec(),
        fallback: PNG.to_vec().into(),
    }
}

fn theme() -> Theme {
    let mut theme = Theme::default();
    theme.name = "Folio test".into();
    theme.set_color(ColorSlot::Accent1, Rgb(0x25, 0x63, 0xEB));
    theme.set_font(FontSlot::Major, "DejaVu Sans");
    theme.set_font(FontSlot::Minor, "DejaVu Serif");
    theme
}

fn sample_docx() -> Docx {
    let picture = |image, n: u32| {
        Inline::Picture(Picture {
            image,
            width: 72 * EMU_PER_PT,
            height: 72 * EMU_PER_PT,
            alt: format!("Figure {n}"),
            provenance: ProvenanceId(10 + n),
            clip: None,
        })
    };
    let paragraph = |style: BuiltinStyle, content| Paragraph {
        content,
        ..Paragraph::new(style)
    };
    Docx {
        theme: theme(),
        ..Docx::of_paragraphs(vec![
            paragraph(
                BuiltinStyle::Title,
                vec![Inline::Run(Run::new(TITLE, ProvenanceId(1)).into())],
            ),
            paragraph(
                BuiltinStyle::Normal,
                vec![
                    Inline::Run(Run::new(BODY, ProvenanceId(2)).into()),
                    Inline::Run(
                        Run {
                            bold: true,
                            ..Run::new(" Find\tthe range.\nShow your working.", ProvenanceId(3))
                        }
                        .into(),
                    ),
                ],
            ),
            paragraph(
                BuiltinStyle::Heading(1),
                vec![
                    picture(svg(), 1),
                    picture(Image::Png(PNG.to_vec()), 2),
                    picture(svg(), 3),
                ],
            ),
            paragraph(
                BuiltinStyle::Normal,
                vec![
                    Inline::Run(Run::new("Page ", ProvenanceId(4)).into()),
                    Inline::Field(Field {
                        instruction: "PAGE".into(),
                        result: "1".into(),
                        format: RunFormat::default(),
                        provenance: ProvenanceId(5),
                    }),
                ],
            ),
        ])
    }
}

fn sample_pptx() -> Pptx {
    let text = |y, s: &str, p| {
        Shape::Text(TextBox {
            frame: Frame {
                x: 36 * EMU_PER_PT,
                y: y * EMU_PER_PT,
                width: 600 * EMU_PER_PT,
                height: 60 * EMU_PER_PT,
            },
            paragraphs: vec![vec![Run::new(s, ProvenanceId(p))]],
            size: 2800,
        })
    };
    Pptx {
        theme: theme(),
        slides: vec![
            Slide {
                shapes: vec![text(36, TITLE, 1), text(120, BODY, 2)],
            },
            Slide {
                shapes: vec![
                    Shape::Picture {
                        x: 36 * EMU_PER_PT,
                        y: 36 * EMU_PER_PT,
                        picture: Picture {
                            image: svg(),
                            width: 144 * EMU_PER_PT,
                            height: 144 * EMU_PER_PT,
                            alt: "Trajectory".into(),
                            provenance: ProvenanceId(4),
                            clip: None,
                        },
                    },
                    text(200, "Line one\nline two", 5),
                ],
            },
        ],
        ..Pptx::default()
    }
}

/// The normalised text of a package: a line for each entry, in package
/// order, with its name, compression, time stamp, "made by" system and
/// Unix mode (what SPEC §2.4 fixes), then for an XML part (`.xml` and
/// `.rels`) its elements one a line, indented two spaces a level, and for
/// any other part its size and SHA-256 digest.
///
/// An element's attributes are sorted by name, namespace declarations
/// first. An element whose only content is text is one line with its text;
/// text beside elements is a line of its own, and white space between
/// elements is left out. In text and attribute values, `&`, `<`, `>` and
/// `"`, tabs, line feeds and carriage returns are written as references,
/// so each line stays one line and spaces at the ends of text stay
/// visible inside its tags.
///
/// # Errors
///
/// When the bytes are not a zip file, or an XML part is not well-formed,
/// with the part's name.
pub fn normalise(bytes: &[u8]) -> Result<String, String> {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("not a zip file: {e}"))?;
    let mut out = String::new();
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| format!("entry {i}: {e}"))?;
        let name = file
            .name()
            .map_err(|e| format!("entry {i}: {e}"))?
            .into_owned();
        let method = file.compression();
        let time = file
            .last_modified()
            .map_or_else(|| "no time".to_owned(), |t| t.to_string());
        let system = format!("{:?}", file.system());
        let mode = file
            .unix_mode()
            .map_or_else(|| "no mode".to_owned(), |m| format!("{m:o}"));
        let mut data = Vec::new();
        file.read_to_end(&mut data)
            .map_err(|e| format!("{name}: {e}"))?;
        let _ = writeln!(out, "== {name} ({method}, {time}, {system} {mode})");
        if name.ends_with(".xml") || name.ends_with(".rels") {
            pretty(&data, &mut out).map_err(|e| format!("{name}: {e}"))?;
        } else {
            let digest: String = Sha256::digest(&data)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            let _ = writeln!(out, "{} bytes, sha256 {digest}", data.len());
        }
    }
    Ok(out)
}

/// A node of a parsed XML part.
enum Node {
    Element {
        /// The start tag as written out: name and sorted attributes.
        tag: String,
        name: String,
        children: Vec<Node>,
    },
    Text(String),
    /// A declaration, comment or processing instruction, as written out.
    Other(String),
}

/// Parses an XML part and writes it pretty-printed to `out`.
fn pretty(data: &[u8], out: &mut String) -> Result<(), String> {
    let text = std::str::from_utf8(data).map_err(|e| format!("not UTF-8: {e}"))?;
    let mut reader = quick_xml::Reader::from_str(text);
    reader.config_mut().check_end_names = true;
    // The stack of open elements' children; the bottom is the document.
    let mut stack: Vec<(String, String, Vec<Node>)> = vec![(String::new(), String::new(), vec![])];
    loop {
        let event = reader
            .read_event()
            .map_err(|e| format!("not well-formed at byte {}: {e}", reader.error_position()))?;
        match event {
            Event::Start(start) => {
                let (name, tag) = start_tag(&start)?;
                stack.push((name, tag, Vec::new()));
            }
            Event::Empty(start) => {
                let (name, tag) = start_tag(&start)?;
                top(&mut stack).push(Node::Element {
                    tag,
                    name,
                    children: Vec::new(),
                });
            }
            Event::End(_) => {
                if stack.len() < 2 {
                    return Err("an end tag without a start".into());
                }
                let (name, tag, children) = stack.pop().expect("an open element");
                top(&mut stack).push(Node::Element {
                    tag,
                    name,
                    children,
                });
            }
            Event::Text(t) => push_text(top(&mut stack), &t.xml10_content()),
            Event::CData(t) => {
                push_text(top(&mut stack), &t.into_inner());
            }
            Event::GeneralRef(r) => {
                let resolved = match r.resolve_char_ref().map_err(|e| e.to_string())? {
                    Some(c) => c.to_string(),
                    None => {
                        let name = r.to_string();
                        quick_xml::escape::resolve_predefined_entity(&name)
                            .ok_or_else(|| format!("unknown entity &{name};"))?
                            .to_owned()
                    }
                };
                push_text(top(&mut stack), &resolved);
            }
            Event::Decl(d) => top(&mut stack).push(Node::Other(format!("<?{}?>", d.trim()))),
            Event::PI(p) => top(&mut stack).push(Node::Other(format!("<?{}?>", p.trim()))),
            Event::Comment(c) => top(&mut stack).push(Node::Other(format!("<!--{}-->", &*c))),
            Event::DocType(d) => {
                top(&mut stack).push(Node::Other(format!("<!DOCTYPE {}>", d.trim())))
            }
            Event::Eof => break,
        }
    }
    if stack.len() != 1 {
        return Err("an element is not closed".into());
    }
    let (_, _, nodes) = stack.pop().expect("the document");
    for node in &nodes {
        write_node(node, 0, out);
    }
    Ok(())
}

/// The children of the innermost open element.
fn top(stack: &mut [(String, String, Vec<Node>)]) -> &mut Vec<Node> {
    &mut stack.last_mut().expect("the document").2
}

/// Adds text to the last text node of `nodes`, or as a new one: a
/// reference splits text into several events.
fn push_text(nodes: &mut Vec<Node>, text: &str) {
    if let Some(Node::Text(last)) = nodes.last_mut() {
        last.push_str(text);
    } else {
        nodes.push(Node::Text(text.to_owned()));
    }
}

/// An element's name and its start tag's text without the angle brackets:
/// the name, then the attributes sorted with namespace declarations first.
fn start_tag(start: &BytesStart<'_>) -> Result<(String, String), String> {
    let name = start.name().as_ref().to_owned();
    let mut attributes = Vec::new();
    for attribute in start.attributes().with_checks(true) {
        let attribute = attribute.map_err(|e| e.to_string())?;
        let key = attribute.key.as_ref().to_owned();
        let value = attribute
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(|e| e.to_string())?
            .into_owned();
        let declaration = key == "xmlns" || key.starts_with("xmlns:");
        attributes.push((!declaration, key, value));
    }
    attributes.sort();
    let mut tag = name.clone();
    for (_, key, value) in attributes {
        let _ = write!(tag, " {key}=\"{}\"", escape(&value));
    }
    Ok((name, tag))
}

fn write_node(node: &Node, depth: usize, out: &mut String) {
    let indent = "  ".repeat(depth);
    match node {
        Node::Element {
            tag,
            name,
            children,
        } => match children.as_slice() {
            [] => {
                let _ = writeln!(out, "{indent}<{tag}/>");
            }
            [Node::Text(text)] => {
                let _ = writeln!(out, "{indent}<{tag}>{}</{name}>", escape(text));
            }
            _ => {
                let _ = writeln!(out, "{indent}<{tag}>");
                for child in children {
                    // White space between elements is not content.
                    if matches!(child, Node::Text(text) if text.trim().is_empty()) {
                        continue;
                    }
                    write_node(child, depth + 1, out);
                }
                let _ = writeln!(out, "{indent}</{name}>");
            }
        },
        Node::Text(text) => {
            if !text.trim().is_empty() {
                let _ = writeln!(out, "{indent}{}", escape(text));
            }
        }
        Node::Other(text) => {
            let _ = writeln!(out, "{indent}{text}");
        }
    }
}

/// Text or an attribute value with the characters that would end it, or
/// break its line, written as references.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' => out.push_str("&#9;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn package(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in entries {
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored)
                .last_modified_time(zip::DateTime::default())
                .unix_permissions(0o644);
            zip.start_file(*name, options).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    #[test]
    fn normalises_parts() {
        let xml = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document z="1" xmlns:w="urn:w" a="x&amp;&#10;y"><w:body>
  <w:p><w:r><w:t xml:space="preserve"> a &lt;b&gt;&#9;</w:t></w:r><w:r><w:br/></w:r></w:p>
  <w:p>mixed<w:r/>text</w:p></w:body></w:document>"#;
        let bytes = package(&[("word/document.xml", xml), ("word/media/a.png", b"abc")]);
        let text = normalise(&bytes).unwrap();
        assert_eq!(
            text,
            "== word/document.xml (Stored, 1980-01-01 00:00:00, Unix 100644)\n\
             <?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
             <w:document xmlns:w=\"urn:w\" a=\"x&amp;&#10;y\" z=\"1\">\n\
             \x20 <w:body>\n\
             \x20   <w:p>\n\
             \x20     <w:r>\n\
             \x20       <w:t xml:space=\"preserve\"> a &lt;b&gt;&#9;</w:t>\n\
             \x20     </w:r>\n\
             \x20     <w:r>\n\
             \x20       <w:br/>\n\
             \x20     </w:r>\n\
             \x20   </w:p>\n\
             \x20   <w:p>\n\
             \x20     mixed\n\
             \x20     <w:r/>\n\
             \x20     text\n\
             \x20   </w:p>\n\
             \x20 </w:body>\n\
             </w:document>\n\
             == word/media/a.png (Stored, 1980-01-01 00:00:00, Unix 100644)\n\
             3 bytes, sha256 ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad\n"
        );
    }

    #[test]
    fn rejects_broken_parts() {
        let bytes = package(&[("a.xml", b"<a><b></a>")]);
        let error = normalise(&bytes).unwrap_err();
        assert!(error.starts_with("a.xml: not well-formed"), "{error}");
        assert!(normalise(b"not a zip").is_err());
    }

    #[test]
    fn samples_are_stable() {
        let first = samples();
        assert_eq!(first, samples());
        for package in first {
            normalise(&package.bytes).unwrap();
        }
    }
}
