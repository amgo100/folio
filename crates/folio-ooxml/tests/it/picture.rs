//! Drawings in Office files (SPEC §9.4): the free-body diagram of the
//! corpus project `drawings`, laid out, exported by `folio-render` as an
//! SVG file with a PNG fallback, the same bytes every time, and placed as
//! a picture in a DOCX and a PPTX, which LibreOffice opens when it is
//! installed.

use std::io::{Cursor, Read};
use std::path::Path;
use std::process::Command;

use folio::{BuildMode, Fragment, FragmentItem, Target, World};
use folio_ooxml::ZipOptions;
use folio_ooxml::content::{EMU_PER_PT, Picture};
use folio_ooxml::docx::{BuiltinStyle, Docx, Inline, Paragraph};
use folio_ooxml::media::Image;
use folio_ooxml::pptx::{Pptx, Shape, Slide};
use folio_ooxml::provenance::{Emitted, ProvenanceId};
use folio_render::{ExportOptions, Exported, Outlines};
use folio_testkit::corpus::{self, Project};
use folio_testkit::golden::FontTable;

/// The drawing's label in `tests/corpus/drawings/main.fol`.
const LABEL: &str = "fig:fbd-drawing";

/// The free-body diagram as laid out, and its `alt`.
fn diagram(world: &World) -> (Fragment, String) {
    let build = folio::BuildKey {
        variant: None,
        version: None,
        target: Target::Pdf,
    };
    let query = folio::query::Query::new(world, "draw").unwrap();
    let matches = folio::query::run(world, &build, &query)
        .unwrap()
        .matches
        .expect("the corpus resolves");
    let found = matches
        .iter()
        .find(|m| m.label.as_deref() == Some(LABEL))
        .expect("the free-body diagram");
    let location = found.location.clone().expect("a drawing has a location");
    let alt = found.fields["alt"].as_str().unwrap().to_owned();
    let pages = folio::pages(world, Target::Pdf, None)
        .unwrap()
        .expect("the corpus lays out");
    fn find<'a>(fragment: &'a Fragment, hit: &dyn Fn(&Fragment) -> bool) -> Option<&'a Fragment> {
        fragment.items.iter().find_map(|(_, item)| match item {
            FragmentItem::Group(group) if hit(group) => Some(group),
            FragmentItem::Group(group) => find(group, hit),
            _ => None,
        })
    }
    let fragment = pages
        .pages
        .iter()
        .find_map(|page| {
            find(&page.fragment, &|group| {
                folio::span_map::locate_fragment(world, group).as_ref() == Some(&location)
            })
        })
        .expect("the drawing is on a page")
        .clone();
    (fragment, alt)
}

fn world() -> World {
    Project::read(&corpus::dir().join("drawings"))
        .unwrap()
        .world(BuildMode::Ci)
}

fn exported(world: &World, fragment: &Fragment, alt: &str, options: &ExportOptions) -> Exported {
    folio_render::export(
        fragment,
        Some(alt),
        &FontTable::new(world),
        &mut Outlines::new(),
        options,
    )
    .unwrap()
}

fn picture(fragment: &Fragment, out: &Exported) -> Picture {
    let emu = |pt: folio::Abs| (pt.to_pt() * EMU_PER_PT as f64).round() as i64;
    Picture {
        image: Image::Svg {
            svg: out.svg.clone(),
            fallback: out.png.clone().into(),
        },
        width: emu(fragment.size.width),
        height: emu(fragment.size.height),
        alt: out.alt.clone().unwrap_or_default(),
        provenance: ProvenanceId(1),
        clip: None,
        link: None,
    }
}

fn docx(picture: &Picture) -> Docx {
    Docx::of_paragraphs(vec![Paragraph {
        content: vec![Inline::Picture(picture.clone())],
        ..Paragraph::new(BuiltinStyle::Normal)
    }])
}

fn pptx(picture: &Picture) -> Pptx {
    Pptx {
        slides: vec![Slide {
            shapes: vec![Shape::Picture {
                x: 36 * EMU_PER_PT,
                y: 36 * EMU_PER_PT,
                picture: picture.clone(),
            }],
        }],
        ..Pptx::default()
    }
}

fn entry(package: &[u8], name: &str) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(Cursor::new(package)).unwrap();
    let mut file = archive.by_name(name).unwrap();
    let mut out = Vec::new();
    file.read_to_end(&mut out).unwrap();
    out
}

/// The export is a standalone SVG of outlines, titled with the alt text,
/// and a PNG at the resolution asked for, both the same bytes in a fresh
/// world.
#[test]
fn the_free_body_diagram_exports_as_svg_and_png() {
    let world = world();
    let (fragment, alt) = diagram(&world);
    assert!(alt.starts_with("A block with its reaction R"), "{alt}");
    let options = ExportOptions {
        dpi: 192.0,
        require_alt: true,
    };
    let out = exported(&world, &fragment, &alt, &options);
    let again = exported(&self::world(), &diagram(&self::world()).0, &alt, &options);
    assert_eq!(out, again, "the export is deterministic");

    let svg = std::str::from_utf8(&out.svg).unwrap();
    assert!(svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
    assert!(
        svg.contains(&format!("<title>{}</title>", escape(&alt))),
        "{svg}"
    );
    // Labels are outlines, not text set in the reader's fonts.
    for absent in ["<text", "font-family", "<use"] {
        assert!(!svg.contains(absent), "{absent} in {svg}");
    }
    let mut reader = quick_xml::Reader::from_str(svg);
    loop {
        match reader.read_event().expect("the SVG is well-formed") {
            quick_xml::events::Event::Eof => break,
            _ => continue,
        }
    }

    let scale = 192.0 / 72.0;
    let size = |pt: folio::Abs| (pt.to_pt() as f32 * scale).ceil() as u32;
    assert_eq!(
        (out.png_width, out.png_height),
        (size(fragment.size.width), size(fragment.size.height))
    );
    let decoder = png::Decoder::new(Cursor::new(&out.png));
    let info = decoder.read_info().unwrap();
    assert_eq!(
        (info.info().width, info.info().height),
        (out.png_width, out.png_height)
    );
    // The fallback has a palette, transparent around the drawing.
    assert_eq!(info.info().color_type, png::ColorType::Indexed);
    assert_eq!(info.info().trns.as_ref().map(|alpha| alpha[0]), Some(0));
}

/// The picture goes into a DOCX and a PPTX as an SVG part and its PNG
/// fallback, described by its alt text, the same bytes every time.
#[test]
fn the_free_body_diagram_in_docx_and_pptx() {
    let world = world();
    let (fragment, alt) = diagram(&world);
    let out = exported(&world, &fragment, &alt, &ExportOptions::default());
    let picture = picture(&fragment, &out);
    for (name, written, again, media, part) in [
        (
            "docx",
            docx(&picture).write(&ZipOptions::default()).unwrap(),
            docx(&picture).write(&ZipOptions::default()).unwrap(),
            "word/media/image1",
            "word/document.xml",
        ),
        (
            "pptx",
            pptx(&picture).write(&ZipOptions::default()).unwrap(),
            pptx(&picture).write(&ZipOptions::default()).unwrap(),
            "ppt/media/image1",
            "ppt/slides/slide1.xml",
        ),
    ] {
        assert_eq!(written.bytes, again.bytes, "{name}");
        assert_eq!(entry(&written.bytes, &format!("{media}.svg")), out.svg);
        assert_eq!(entry(&written.bytes, &format!("{media}.png")), out.png);
        let xml = String::from_utf8(entry(&written.bytes, part)).unwrap();
        assert!(xml.contains("<asvg:svgBlip"), "{name}: {xml}");
        assert!(
            xml.contains(&format!(
                "descr=\"{}\"",
                quick_xml::escape::escape(alt.as_str())
            )),
            "{name}: {xml}"
        );
        assert!(
            written
                .provenance
                .entries()
                .iter()
                .any(|e| matches!(&e.emitted, Emitted::Picture { alt: a } if *a == alt)),
            "{name}"
        );
    }
}

/// LibreOffice opens both packages, when it is installed, and draws the
/// picture. LibreOffice reads the SVG part, so a second package of each
/// kind leaves the `asvg:svgBlip` extension out, as a reader without SVG
/// support ignores it, and shows the PNG fallback instead. Converted to
/// PDF, each has the drawing on its first page, which Poppler's
/// `pdftoppm` renders when it is installed, and the fallback package has
/// the PNG at its size, which Poppler's `pdfimages` lists.
#[test]
fn libreoffice_shows_the_free_body_diagram() {
    let Some(soffice) = find_program("soffice") else {
        println!("note: soffice is not on PATH; skipped opening the packages in LibreOffice");
        return;
    };
    let world = world();
    let (fragment, alt) = diagram(&world);
    let out = exported(&world, &fragment, &alt, &ExportOptions::default());
    let picture = picture(&fragment, &out);
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("profile");
    let docx = docx(&picture).write(&ZipOptions::default()).unwrap().bytes;
    let pptx = pptx(&picture).write(&ZipOptions::default()).unwrap().bytes;
    let cases = [
        ("docx", without_svg(&docx, "word/document.xml"), false),
        ("docx", docx, true),
        ("pptx", without_svg(&pptx, "ppt/slides/slide1.xml"), false),
        ("pptx", pptx, true),
    ];
    for (n, (ext, bytes, svg)) in cases.into_iter().enumerate() {
        let name = format!("drawing{n}");
        let file = dir.path().join(format!("{name}.{ext}"));
        std::fs::write(&file, bytes).unwrap();
        let outdir = dir.path().join(&name);
        let output = Command::new(&soffice)
            .arg(format!(
                "-env:UserInstallation=file://{}",
                profile.display()
            ))
            .args([
                "--headless",
                "--norestore",
                "--convert-to",
                "pdf",
                "--outdir",
            ])
            .arg(&outdir)
            .arg(&file)
            .output()
            .unwrap();
        let pdf = outdir.join(format!("{name}.pdf"));
        let what = format!("{name}.{ext} ({})", if svg { "SVG" } else { "fallback" });
        assert!(
            output.status.success() && pdf.is_file(),
            "LibreOffice did not open {what}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        match find_program("pdftoppm") {
            Some(pdftoppm) => {
                let dark = dark_pixels(&pdftoppm, &pdf, &outdir.join("page"));
                assert!(
                    dark > 100,
                    "{what}: the drawing is not drawn ({dark} dark pixels)"
                );
            }
            None => println!("note: pdftoppm is not on PATH; skipped rendering the pages"),
        }
        if svg {
            continue;
        }
        let Some(pdfimages) = find_program("pdfimages") else {
            println!("note: pdfimages is not on PATH; skipped listing the converted images");
            continue;
        };
        let output = Command::new(pdfimages)
            .arg("-list")
            .arg(&pdf)
            .output()
            .unwrap();
        assert!(output.status.success());
        let list = String::from_utf8_lossy(&output.stdout);
        let size = format!(" {} {} ", out.png_width, out.png_height);
        let sizes: Vec<String> = list
            .lines()
            .skip(2)
            .map(|line| {
                let cols: Vec<&str> = line.split_whitespace().collect();
                format!(
                    " {} {} ",
                    cols.get(3).unwrap_or(&""),
                    cols.get(4).unwrap_or(&"")
                )
            })
            .collect();
        assert!(sizes.contains(&size), "{what}: no image of{size}in\n{list}");
    }
}

/// A package with the `a:extLst` of its pictures' blips left out of one
/// part: what a reader that does not know Office 2016's SVG extension sees.
fn without_svg(package: &[u8], part: &str) -> Vec<u8> {
    let mut archive = zip::ZipArchive::new(Cursor::new(package)).unwrap();
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).unwrap();
        let name = file.name().unwrap().into_owned();
        let mut data = Vec::new();
        file.read_to_end(&mut data).unwrap();
        if name == part {
            let mut xml = String::from_utf8(data).unwrap();
            let start = xml.find("<a:extLst>").expect("an SVG blip");
            let end = xml.find("</a:extLst>").unwrap() + "</a:extLst>".len();
            xml.replace_range(start..end, "");
            data = xml.into_bytes();
        }
        out.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut out, &data).unwrap();
    }
    out.finish().unwrap().into_inner()
}

/// How many pixels of a PDF's first page, rendered at 72 dpi, are dark.
fn dark_pixels(pdftoppm: &Path, pdf: &Path, prefix: &Path) -> usize {
    let status = Command::new(pdftoppm)
        .args(["-r", "72", "-png", "-singlefile", "-f", "1", "-l", "1"])
        .arg(pdf)
        .arg(prefix)
        .status()
        .unwrap();
    assert!(status.success());
    let bytes = std::fs::read(prefix.with_extension("png")).unwrap();
    let image = folio_render::Image::from_png(&bytes).unwrap();
    image
        .rgba
        .chunks_exact(4)
        .filter(|p| p[0].min(p[1]).min(p[2]) < 128)
        .count()
}

/// Text as the SVG writer escapes it in text.
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn find_program(name: &str) -> Option<std::path::PathBuf> {
    std::env::var_os("PATH")?
        .to_str()?
        .split(':')
        .map(|dir| Path::new(dir).join(name))
        .find(|path| path.is_file())
}

/// A cropped picture is the whole image cut by `a:srcRect` (#1633), its
/// one radius a `roundRect` and unequal radii a path, in Word and
/// PowerPoint alike; an uncropped, square picture writes neither.
#[test]
fn cropped_pictures_keep_the_whole_image() {
    use folio_ooxml::content::{PictureClip, PictureRadius};
    let png = Image::Png(vec![0x89, b'P', b'N', b'G']);
    let base = Picture {
        image: png,
        width: 100 * EMU_PER_PT,
        height: 50 * EMU_PER_PT,
        alt: "A photograph".into(),
        provenance: ProvenanceId(1),
        clip: None,
        link: None,
    };
    let xml = |picture: &Picture| {
        let docx = docx(picture).write(&ZipOptions::default()).unwrap().bytes;
        let pptx = pptx(picture).write(&ZipOptions::default()).unwrap().bytes;
        [
            String::from_utf8(entry(&docx, "word/document.xml")).unwrap(),
            String::from_utf8(entry(&pptx, "ppt/slides/slide1.xml")).unwrap(),
        ]
    };
    for part in xml(&base) {
        assert!(!part.contains("a:srcRect"), "{part}");
        assert!(part.contains(r#"prst="rect""#), "{part}");
    }
    let round = Picture {
        clip: Some(PictureClip {
            crop: [12_500, 0, 12_500, 0],
            radii: [PictureRadius {
                length: 0,
                share: 50_000,
            }; 4],
        }),
        ..base.clone()
    };
    for part in xml(&round) {
        assert!(
            part.contains(r#"<a:srcRect l="12500" r="12500"/>"#),
            "{part}"
        );
        assert!(part.contains(r#"prst="roundRect""#), "{part}");
        assert!(
            part.contains(r#"<a:gd name="adj" fmla="val 50000"/>"#),
            "{part}"
        );
    }
    let leaf = Picture {
        clip: Some(PictureClip {
            crop: [0, -2_000, 0, 33_333],
            radii: [
                PictureRadius {
                    length: 10 * EMU_PER_PT,
                    share: 0,
                },
                PictureRadius::default(),
                PictureRadius {
                    length: 10 * EMU_PER_PT,
                    share: 0,
                },
                PictureRadius::default(),
            ],
        }),
        ..base
    };
    for part in xml(&leaf) {
        assert!(
            part.contains(r#"<a:srcRect t="-2000" b="33333"/>"#),
            "{part}"
        );
        assert!(part.contains("<a:custGeom>"), "{part}");
        assert_eq!(part.matches("<a:arcTo ").count(), 2, "{part}");
    }
}
