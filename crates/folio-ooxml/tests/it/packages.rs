//! Minimal DOCX and PPTX packages: byte-identical across runs, with the
//! zip entries, timestamps and parts SPEC §2.4 and §11 ask for, every XML
//! part well-formed, and opened by LibreOffice when it is installed.

use std::io::{Cursor, Read};
use std::path::Path;
use std::process::Command;

use folio_ooxml::ZipOptions;
use folio_ooxml::content::{EMU_PER_PT, Picture, Run};
use folio_ooxml::docx::{BuiltinStyle, Docx, Inline, Paragraph};
use folio_ooxml::media::Image;
use folio_ooxml::pptx::{Frame, Pptx, Shape, Slide, TextBox};
use folio_ooxml::provenance::{Emitted, ProvenanceId};
use folio_ooxml::theme::{ColorSlot, FontSlot, Rgb, Theme};

/// A small PNG: 4 by 4 pixels in the accent colour.
fn png() -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, 4, 4);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer
        .write_image_data(&[0x25, 0x63, 0xEB].repeat(16))
        .unwrap();
    writer.finish().unwrap();
    out
}

fn svg() -> Image {
    Image::Svg {
        svg: br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><circle cx="20" cy="20" r="18" fill="#2563EB"/></svg>"##.to_vec(),
        fallback: png().into(),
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

const TITLE: &str = "Projectile motion";
const BODY: &str = "A ball leaves the ground at 12 m/s & 50° <above> the horizontal.";

fn docx() -> Docx {
    let picture = |image, n: u32| {
        Inline::Picture(Picture {
            image,
            width: 72 * EMU_PER_PT,
            height: 72 * EMU_PER_PT,
            alt: format!("Figure {n}"),
            provenance: ProvenanceId(10 + n),
            clip: None,
            link: None,
        })
    };
    Docx {
        theme: theme(),
        ..Docx::of_paragraphs(vec![
            Paragraph {
                style: BuiltinStyle::Title.id(),
                format: Default::default(),
                run_in: false,
                stays: false,
                content: vec![Inline::Run(Run::new(TITLE, ProvenanceId(1)).into())],
            },
            Paragraph {
                style: BuiltinStyle::Normal.id(),
                format: Default::default(),
                run_in: false,
                stays: false,
                content: vec![
                    Inline::Run(Run::new(BODY, ProvenanceId(2)).into()),
                    Inline::Run(Run::new(" Use\u{1}", ProvenanceId(6)).into()),
                    Inline::Run(
                        Run {
                            bold: true,
                            ..Run::new(" Find\tthe range.\nShow your working.", ProvenanceId(3))
                        }
                        .into(),
                    ),
                ],
            },
            Paragraph {
                style: BuiltinStyle::Heading(1).id(),
                format: Default::default(),
                run_in: false,
                stays: false,
                content: vec![
                    picture(svg(), 1),
                    picture(Image::Png(png()), 2),
                    picture(svg(), 3),
                ],
            },
        ])
    }
}

fn pptx() -> Pptx {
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
                            link: None,
                        },
                    },
                    text(200, "Line one\nline two", 5),
                ],
            },
        ],
        ..Pptx::default()
    }
}

/// The package's entries: (name, last-modified time, unix mode, bytes).
fn entries(bytes: &[u8]) -> Vec<(String, zip::DateTime, Option<u32>, Vec<u8>)> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..archive.len())
        .map(|i| {
            let mut file = archive.by_index(i).unwrap();
            let name = file.name().unwrap().into_owned();
            assert_eq!(file.system(), zip::System::Unix, "{name}");
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            (name, file.last_modified().unwrap(), file.unix_mode(), data)
        })
        .collect()
}

/// Checks that an XML part is well-formed: every element closed, in order.
fn well_formed(name: &str, data: &[u8]) {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_reader(data);
    reader.config_mut().check_end_names = true;
    let mut depth = 0i32;
    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(_)) => depth += 1,
            Ok(Event::End(_)) => depth -= 1,
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => panic!("{name} is not well-formed: {e}"),
        }
        buf.clear();
    }
    assert_eq!(depth, 0, "{name}");
}

fn check_package(bytes: &[u8], expected: &[&str]) {
    let entries = entries(bytes);
    let names: Vec<&str> = entries.iter().map(|e| e.0.as_str()).collect();
    assert_eq!(names, expected);
    for (name, time, mode, data) in &entries {
        assert_eq!(*time, zip::DateTime::default(), "{name}");
        assert_eq!(*mode, Some(0o100644), "{name}");
        if name.ends_with(".xml") || name.ends_with(".rels") {
            well_formed(name, data);
        }
    }
}

#[test]
fn docx_package() {
    let written = docx().write(&ZipOptions::default()).unwrap();
    // The same document twice gives the same bytes.
    assert_eq!(docx().write(&ZipOptions::default()).unwrap(), written);
    check_package(
        &written.bytes,
        &[
            "[Content_Types].xml",
            "_rels/.rels",
            "word/document.xml",
            "word/_rels/document.xml.rels",
            "word/styles.xml",
            "word/settings.xml",
            "word/theme/theme1.xml",
            "word/media/image1.png",
            "word/media/image1.svg",
            "word/media/image2.png",
        ],
    );
    let entries = entries(&written.bytes);
    let text = |name: &str| {
        String::from_utf8(entries.iter().find(|e| e.0 == name).unwrap().3.clone()).unwrap()
    };
    let types = text("[Content_Types].xml");
    assert!(types.contains(r#"<Default Extension="svg" ContentType="image/svg+xml"/>"#));
    assert!(types.contains(r#"<Override PartName="/word/document.xml" "#));
    let rels = text("word/_rels/document.xml.rels");
    assert!(rels.contains(r#"Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png""#), "{rels}");
    assert!(rels.contains(r#"Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.svg""#), "{rels}");
    let document = text("word/document.xml");
    assert!(document.contains("12 m/s &amp; 50° &lt;above&gt; the horizontal."));
    assert!(document.contains(r#"<w:t xml:space="preserve"> Find</w:t><w:tab/>"#));
    assert!(document.contains(r#"<asvg:svgBlip xmlns:asvg="http://schemas.microsoft.com/office/drawing/2016/SVG/main" r:embed="rId5"/>"#));
    // The third picture is the first again, stored once.
    assert_eq!(document.matches(r#"r:embed="rId4""#).count(), 2);

    let log = &written.provenance;
    assert_eq!(log.entries().len(), 7);
    assert_eq!(
        log.entries()[4].emitted,
        Emitted::Picture {
            alt: "Figure 1".into()
        }
    );
    assert_eq!(log.entries()[4].provenance, ProvenanceId(11));
    assert_eq!(
        log.paragraphs()[1],
        (
            "/word/document.xml",
            1,
            format!("{BODY} Use Find\tthe range.\nShow your working.")
        )
    );
    assert_eq!(
        written.report.fonts_needed().collect::<Vec<_>>(),
        ["DejaVu Serif", "DejaVu Sans"]
    );
}

#[test]
fn pptx_package() {
    let written = pptx().write(&ZipOptions::default()).unwrap();
    assert_eq!(pptx().write(&ZipOptions::default()).unwrap(), written);
    check_package(
        &written.bytes,
        &[
            "[Content_Types].xml",
            "_rels/.rels",
            "ppt/presentation.xml",
            "ppt/_rels/presentation.xml.rels",
            "ppt/slideMasters/slideMaster1.xml",
            "ppt/slideMasters/_rels/slideMaster1.xml.rels",
            "ppt/slideLayouts/slideLayout1.xml",
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
            "ppt/theme/theme1.xml",
            "ppt/slides/slide1.xml",
            "ppt/slides/_rels/slide1.xml.rels",
            "ppt/slides/slide2.xml",
            "ppt/slides/_rels/slide2.xml.rels",
            "ppt/media/image1.png",
            "ppt/media/image1.svg",
        ],
    );
    let entries = entries(&written.bytes);
    let rels = String::from_utf8(
        entries
            .iter()
            .find(|e| e.0 == "ppt/slides/_rels/slide2.xml.rels")
            .unwrap()
            .3
            .clone(),
    )
    .unwrap();
    assert!(
        rels.contains(r#"Target="../slideLayouts/slideLayout1.xml""#),
        "{rels}"
    );
    assert!(rels.contains(r#"Target="../media/image1.svg""#), "{rels}");
    // The picture is a paragraph of its own, apart from the text after it.
    let picture = &written.provenance.entries()[2];
    let text = &written.provenance.entries()[3];
    assert_eq!(
        (picture.part.as_str(), text.part.as_str()),
        ("/ppt/slides/slide2.xml", "/ppt/slides/slide2.xml")
    );
    assert_ne!(picture.paragraph, text.paragraph);
    assert_eq!(
        written.provenance.alt_texts().collect::<Vec<_>>(),
        [("/ppt/slides/slide2.xml", "Trajectory")]
    );
    let texts: Vec<_> = written
        .provenance
        .paragraphs()
        .into_iter()
        .map(|(part, _, text)| (part.to_owned(), text))
        .collect();
    assert_eq!(
        texts,
        [
            ("/ppt/slides/slide1.xml".to_owned(), TITLE.to_owned()),
            ("/ppt/slides/slide1.xml".to_owned(), BODY.to_owned()),
            (
                "/ppt/slides/slide2.xml".to_owned(),
                "Line one\nline two".to_owned()
            ),
        ]
    );
}

#[test]
fn timestamps() {
    // Every entry of every package carries 1980-01-01 00:00:00, whatever
    // the clock or `SOURCE_DATE_EPOCH` says (SPEC §2.4, D-893-1).
    let options = ZipOptions::default();
    for bytes in [
        docx().write(&options).unwrap().bytes,
        pptx().write(&options).unwrap().bytes,
    ] {
        for (name, time, ..) in entries(&bytes) {
            assert_eq!(
                (
                    time.year(),
                    time.month(),
                    time.day(),
                    time.hour(),
                    time.minute(),
                    time.second()
                ),
                (1980, 1, 1, 0, 0, 0),
                "{name}"
            );
        }
    }
}

/// Opens both packages in LibreOffice through its Office Open XML import
/// filters, converting each to PDF, when `soffice` is installed: a package
/// LibreOffice cannot read gives no PDF.
/// Where Poppler's `pdftotext` is installed too, the PDF must hold the
/// text of the package.
#[test]
fn libreoffice_opens_packages() {
    let Some(soffice) = find_program("soffice") else {
        println!("note: soffice is not on PATH; skipped opening the packages in LibreOffice");
        return;
    };
    let pdftotext = find_program("pdftotext");
    if pdftotext.is_none() {
        println!("note: pdftotext is not on PATH; skipped reading the converted text");
    }
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("profile");
    // Without an import filter LibreOffice reads any file it cannot place
    // as plain text, and still writes a PDF.
    let cases = [
        (
            "docx",
            docx().write(&ZipOptions::default()).unwrap().bytes,
            "MS Word 2007 XML",
            "Show your working.",
        ),
        (
            "pptx",
            pptx().write(&ZipOptions::default()).unwrap().bytes,
            "Impress MS PowerPoint 2007 XML",
            "line two",
        ),
    ];
    for (ext, bytes, filter, last) in cases {
        let out = dir.path().join(ext);
        std::fs::create_dir(&out).unwrap();
        let file = out.join(format!("minimal.{ext}"));
        std::fs::write(&file, bytes).unwrap();
        let output = Command::new(&soffice)
            .arg(format!(
                "-env:UserInstallation=file://{}",
                profile.display()
            ))
            .args(["--headless", "--norestore"])
            .arg(format!("--infilter={filter}"))
            .args(["--convert-to", "pdf", "--outdir"])
            .arg(&out)
            .arg(&file)
            .output()
            .unwrap();
        let pdf = out.join("minimal.pdf");
        assert!(
            output.status.success() && pdf.is_file(),
            "LibreOffice did not open minimal.{ext}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        if let Some(pdftotext) = &pdftotext {
            let output = Command::new(pdftotext).arg(&pdf).arg("-").output().unwrap();
            assert!(output.status.success());
            let text = String::from_utf8_lossy(&output.stdout);
            let words: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
            for expected in [TITLE, BODY, last] {
                assert!(
                    words.contains(expected),
                    "minimal.{ext} lost `{expected}`: {words}"
                );
            }
        }
    }
}

fn find_program(name: &str) -> Option<std::path::PathBuf> {
    std::env::var_os("PATH")?
        .to_str()?
        .split(':')
        .map(|dir| Path::new(dir).join(name))
        .find(|path| path.is_file())
}
