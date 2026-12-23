//! Images and figures through the whole pipeline (SPEC §7.2, §11.1): each
//! format read and sized as an object of its line, `width` as a length or a
//! ratio of the line, images in the PDF as their formats ask (JPEG passed
//! through, SVG as vector paths, PDF figures embedded or converted), and
//! the diagnostics of images: no alt text, a file that is no image, and
//! `width` on an element that is not an image.

use folio::{Abs, Diagnostic, FragmentItem, Severity, Target, World};

const PNG: &[u8] = include_bytes!("../../../../tests/corpus/figures/assets/wave.png");
const JPEG: &[u8] = include_bytes!("../../../../tests/corpus/figures/assets/photo.jpg");
/// `photo.jpg` with Exif orientation 6: turned a quarter turn clockwise.
const TURNED: &[u8] = include_bytes!("../../../../tests/corpus/figures/assets/photo-turned.jpg");
const WEBP: &[u8] = include_bytes!("../../../../tests/corpus/figures/assets/marker.webp");
const GIF: &[u8] = include_bytes!("../../../../tests/corpus/figures/assets/spring.gif");
const SVG: &[u8] = include_bytes!("../../../../tests/corpus/figures/assets/circuit.svg");
const PDF: &[u8] = include_bytes!("../../../../tests/corpus/figures/assets/field.pdf");

/// The page is 100mm wide with 10mm margins: lines are 80mm wide.
const PAGE: &str = "page { page-size: (100mm, 150mm); margin-inner: 10mm; margin-outer: 10mm; }\n";

fn world(title: bool, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            &format!("{PAGE}doc {{ font: \"Source Serif 4\"; font-size: 10pt; }}\n"),
        )
        .unwrap();
    let doc = if title {
        "#doc(title: [Images])\n\n"
    } else {
        ""
    };
    world
        .set_source("main.fol", &format!("{doc}{text}"))
        .unwrap();
    for (path, bytes) in [
        ("a.png", PNG),
        ("a.jpg", JPEG),
        ("turned.jpg", TURNED),
        ("a.webp", WEBP),
        ("a.gif", GIF),
        ("a.svg", SVG),
        ("a.pdf", PDF),
        ("not-an-image.png", b"hello".as_slice()),
    ] {
        world.set_file(path, bytes.to_vec()).unwrap();
    }
    world
}

/// The images of a build's pages, in order: format name and size in
/// points, rounded to hundredths.
fn images(world: &World) -> Vec<(&'static str, f64, f64)> {
    fn walk(fragment: &folio::Fragment, out: &mut Vec<(&'static str, f64, f64)>) {
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, out),
                FragmentItem::Image(image) => out.push((
                    image.image.format().name(),
                    round(image.size.width),
                    round(image.size.height),
                )),
                _ => {}
            }
        }
    }
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    let mut out = Vec::new();
    for page in &pages.pages {
        walk(&page.fragment, &mut out);
    }
    out
}

fn round(length: Abs) -> f64 {
    (length.to_pt() * 100.0).round() / 100.0
}

fn compile(world: &World) -> (Vec<u8>, Vec<Diagnostic>) {
    let compiled = folio::compile(world, Target::Pdf, None).unwrap();
    let pdf = compiled.output.clone().expect("a PDF");
    (pdf.to_vec(), compiled.diagnostics.to_vec())
}

/// Every format is read at its natural size: pixels and SVG user units as
/// CSS pixels (¾ pt), a PDF page as its crop box.
#[test]
fn natural_sizes() {
    let world = world(
        true,
        "#image(\"a.png\", alt: \"p\") #image(\"a.jpg\", alt: \"j\") #image(\"a.webp\", alt: \"w\") \
         #image(\"a.gif\", alt: \"g\") #image(\"a.svg\", alt: \"s\") #image(\"a.pdf\", alt: \"d\")\n",
    );
    assert_eq!(
        images(&world),
        [
            ("PNG", 180.0, 90.0),
            ("JPEG", 120.0, 90.0),
            ("WebP", 48.0, 48.0),
            ("GIF", 72.0, 36.0),
            ("SVG", 180.0, 90.0),
            ("PDF", 200.0, 100.0),
        ]
    );
}

/// A JPEG photograph with an Exif orientation is as large as it is shown,
/// turned: a phone's photograph stored on its side is as tall as it is
/// wide stored (SPEC §11.1, D-603-1). Its file is passed through as it is.
#[test]
fn a_turned_photograph_is_sized_as_shown() {
    let world = world(
        true,
        "#image(\"a.jpg\", alt: \"j\") #image(\"turned.jpg\", alt: \"t\")\n",
    );
    assert_eq!(
        images(&world),
        [("JPEG", 120.0, 90.0), ("JPEG", 90.0, 120.0)]
    );
    let (pdf, diagnostics) = compile(&world);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let text = String::from_utf8_lossy(&pdf);
    assert_eq!(text.matches("/DCTDecode").count(), 2, "JPEG passed through");
    // Both stored 160 × 120 pixels.
    assert_eq!(text.matches("/Width 160/Height 120").count(), 2, "{text}");
}

/// `width: auto` narrows an image wider than its lines to their width; a
/// length or a ratio of the lines sets it; the height keeps the image's
/// shape.
#[test]
fn widths() {
    let line = 80.0 / 25.4 * 72.0;
    let world = world(
        true,
        "#image(\"a.pdf\", alt: \"d\")\n\n#image(\"a.png\", alt: \"p\", width: 2cm)\n\n\
         #image(\"a.svg\", alt: \"s\", width: 50%)\n\n#image(\"a.svg\", alt: \"s\", width: 1/4)\n",
    );
    let sizes = images(&world);
    let close = |a: f64, b: f64| (a - b).abs() < 0.02;
    // 200pt wide, in lines of 226.77pt: natural.
    assert_eq!(sizes[0], ("PDF", 200.0, 100.0));
    assert!(
        close(sizes[1].1, 56.69) && close(sizes[1].2, 28.35),
        "{sizes:?}"
    );
    assert!(
        close(sizes[2].1, line / 2.0) && close(sizes[2].2, line / 4.0),
        "{sizes:?}"
    );
    assert!(close(sizes[3].1, line / 4.0), "{sizes:?}");

    let wide = world_with_wide_image();
    let sizes = images(&wide);
    assert!(close(sizes[0].1, line), "narrowed to the line: {sizes:?}");
    assert!(close(sizes[0].2, line / 2.0), "{sizes:?}");
}

/// A width written as an integer is the same number of lines' widths as
/// the float (#569).
#[test]
fn an_integer_width_is_a_number() {
    let line = 80.0 / 25.4 * 72.0;
    let world = world(
        true,
        "#image(\"a.png\", alt: \"p\", width: 1)\n\n#image(\"a.png\", alt: \"p\", width: 1.0)\n\n\
         #image(\"a.png\", alt: \"p\", width: 0)\n",
    );
    let sizes = images(&world);
    let close = |a: f64, b: f64| (a - b).abs() < 0.02;
    assert!(close(sizes[0].1, line), "{sizes:?}");
    assert_eq!(sizes[0], sizes[1]);
    // A width of 0 is an error at the hint (D-640-1), which is left out: the
    // image keeps its natural size rather than vanishing.
    assert!(close(sizes[2].1, 180.0), "{sizes:?}");
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        compiled.diagnostics.iter().any(|d| d
            .message
            .contains("a `width` given as a number of line widths must be above 0, not 0")),
        "{:?}",
        compiled.diagnostics
    );
}

fn world_with_wide_image() -> World {
    let mut world = world(true, "#image(\"wide.svg\", alt: \"w\")\n");
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="500"/>"#;
    world.set_file("wide.svg", svg.to_vec()).unwrap();
    world
}

/// An image wider than its lines, by a `width` that asks for it, makes an
/// overfull line, as text does (SPEC §7.9).
#[test]
fn an_image_wider_than_its_line_is_overfull() {
    let world = world(true, "#image(\"a.svg\", alt: \"s\", width: 120mm)\n");
    let (_, diagnostics) = compile(&world);
    assert!(
        diagnostics
            .iter()
            .any(|d| d.message.contains("this line is overfull")),
        "{diagnostics:#?}"
    );
}

/// Each image is a `Figure` with its alt text, so a titled document with
/// images of every format claims PDF/UA-1. JPEG is passed through, PNG
/// compressed, and SVG and a PDF figure, converted under PDF/UA, stay
/// vector: no image XObject.
#[test]
fn pdf_figures() {
    let raster = world(
        true,
        "#figure[#image(\"a.jpg\", alt: \"A disc\")][Caption]\n\n\
         #image(\"a.png\", alt: \"A wave\")\n",
    );
    let (pdf, diagnostics) = compile(&raster);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("<pdfuaid:part>1</pdfuaid:part>"));
    assert!(text.contains("/S/Figure"));
    assert!(text.contains("/Alt(A disc)"), "the alt text");
    assert!(text.contains("/S/Caption"));
    assert!(text.contains("/DCTDecode"), "JPEG passed through");
    assert!(text.contains("/Subtype/Image"));

    let vector = world(
        true,
        "#image(\"a.svg\", alt: \"A circuit\")\n\n#image(\"a.pdf\", alt: \"A field\")\n",
    );
    let (pdf, diagnostics) = compile(&vector);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("<pdfuaid:part>1</pdfuaid:part>"));
    assert!(!text.contains("/Subtype/Image"), "SVG and PDF stay vector");
}

/// Without a title, a PDF figure is embedded as it is, as a form XObject
/// of its page.
#[test]
fn pdf_figure_embedded_without_pdf_ua() {
    let world = world(false, "#image(\"a.pdf\", alt: \"A field\")\n");
    let (pdf, diagnostics) = compile(&world);
    assert!(diagnostics.is_empty(), "{diagnostics:#?}");
    let text = String::from_utf8_lossy(&pdf);
    assert!(!text.contains("pdfuaid"));
    assert!(text.contains("/Subtype/Form"), "the page as a form XObject");
    assert!(!text.contains("/Subtype/Image"));
}

/// An image without alt text keeps a titled document from claiming
/// PDF/UA-1, with a warning at the image; the check foresees it, so the
/// file is written once.
#[test]
fn an_image_without_alt_text() {
    let world = world(true, "A wave: #image(\"a.png\").\n");
    let (pdf, diagnostics) = compile(&world);
    let warning = diagnostics
        .iter()
        .find(|d| d.message.contains("PDF/UA-1"))
        .unwrap_or_else(|| panic!("a warning: {diagnostics:#?}"));
    assert_eq!(warning.severity, Severity::Warning);
    assert!(warning.message.contains("this image has no alt text"));
    let rendered = folio::diag::render(&world, std::slice::from_ref(warning), false);
    assert!(rendered.contains("main.fol:3:10\n"), "{rendered}");
    let text = String::from_utf8_lossy(&pdf);
    assert!(!text.contains("pdfuaid"));
    assert!(text.contains("/S/Figure"));
}

/// A file that is not an image Folio reads is an error at the image, which
/// is left out.
#[test]
fn a_file_that_is_no_image() {
    let world = world(true, "#image(\"not-an-image.png\", alt: \"x\")\n");
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let error = compiled
        .diagnostics
        .iter()
        .find(|d| d.severity == Severity::Error)
        .unwrap_or_else(|| panic!("an error: {:#?}", compiled.diagnostics));
    assert!(
        error.message.contains("not an image Folio can read"),
        "{error:#?}"
    );
    assert!(images(&world).is_empty());
}

/// `width` sizes a figure's box and its image alike (D-1632-1): no
/// warning; on inline content other than an image it is one, once per
/// element, at it.
#[test]
fn width_on_other_elements() {
    let world = world(
        true,
        "#figure(width: 50%)[#image(\"a.png\", alt: \"p\", width: 2cm)][C]\n\n\
         #figure(width: 50%)[Text #strong(width: 50%)[bold]][D]\n",
    );
    let (_, diagnostics) = compile(&world);
    let width: Vec<&Diagnostic> = diagnostics
        .iter()
        .filter(|d| d.message.contains("`width`"))
        .collect();
    assert_eq!(width.len(), 1, "{diagnostics:#?}");
    assert!(width[0].message.contains("size `strong`"), "{width:#?}");
}

/// Text in an SVG image is drawn, in the project's fonts (#293).
#[test]
fn text_in_svg() {
    let svg = |text: &str| -> Vec<u8> {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><text x="0" y="20" font-family="Source Sans 3">{text}</text></svg>"#
        )
        .into_bytes()
    };
    let pdf = |text: &str| {
        let mut world = world(true, "#image(\"t.svg\", alt: \"t\")\n");
        world.set_file("t.svg", svg(text)).unwrap();
        let (pdf, diagnostics) = compile(&world);
        assert!(
            !diagnostics.iter().any(|d| d.message.contains("SVG")),
            "{diagnostics:#?}"
        );
        pdf
    };
    // The text is drawn as outlines, in the project's fonts: more of it
    // draws more, and it is no text of the PDF.
    let none = pdf("");
    let short = pdf("Hi");
    let long = pdf("Hello, forces and motion");
    assert!(short.len() > none.len(), "{} {}", short.len(), none.len());
    assert!(long.len() > short.len(), "{} {}", long.len(), short.len());
    assert!(!String::from_utf8_lossy(&long).contains("forces"));
}

/// Characters of an SVG image's text that no font of the project has are
/// not drawn, with a warning at the image (#293).
#[test]
fn svg_text_no_font_has_is_reported() {
    let mut world = world(true, "#image(\"t.svg\", alt: \"t\")\n");
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"100\" height=\"50\">\
               <text x=\"0\" y=\"20\">Force \u{529b}</text></svg>";
    world.set_file("t.svg", svg.as_bytes().to_vec()).unwrap();
    let (_, diagnostics) = compile(&world);
    let messages: Vec<_> = diagnostics
        .iter()
        .filter(|d| d.message.contains("SVG"))
        .map(|d| (d.severity, d.message.to_string()))
        .collect();
    assert_eq!(
        messages,
        [(
            Severity::Warning,
            "the text of this SVG image has characters that are not drawn: \u{529b}".to_owned()
        )]
    );
}

/// SVG text that names no family the project pins falls back to the
/// document's font; when that is not pinned either, it is not drawn, with
/// a warning at the image naming its characters (#293).
#[test]
fn svg_text_without_a_fallback_is_reported() {
    let mut world = world(true, "#image(\"t.svg\", alt: \"t\")\n");
    world
        .set_source(
            "styles/main.fsty",
            &format!("{PAGE}doc {{ font: \"Nope\"; font-size: 10pt; }}\n"),
        )
        .unwrap();
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"100\" height=\"50\">\
               <text x=\"0\" y=\"20\">Force</text></svg>";
    world.set_file("t.svg", svg.as_bytes().to_vec()).unwrap();
    let (_, diagnostics) = compile(&world);
    let messages: Vec<_> = diagnostics
        .iter()
        .filter(|d| d.message.contains("SVG"))
        .map(|d| d.message.to_string())
        .collect();
    assert_eq!(
        messages,
        ["the text of this SVG image has characters that are not drawn: Force"]
    );
}

/// A colour font with bitmap or SVG glyphs is left out of SVG text, with a
/// warning at each SVG image whose text names it (#293, #531).
#[test]
fn bitmap_colour_fonts_are_left_out_of_svg_text() {
    // Fira Math with a `CBDT` entry in its table directory in the place of
    // its `FFTM` table, the records sorted again, as font readers search
    // them by tag.
    let mut font = include_bytes!("../../../folio-math/tests/fonts/FiraMath-Regular.otf").to_vec();
    let tables = usize::from(u16::from_be_bytes([font[4], font[5]]));
    let directory = 12..12 + 16 * tables;
    let mut records: Vec<[u8; 16]> = font[directory.clone()]
        .chunks(16)
        .map(|r| r.try_into().unwrap())
        .collect();
    let fftm = records.iter_mut().find(|r| &r[..4] == b"FFTM").unwrap();
    fftm[..4].copy_from_slice(b"CBDT");
    records.sort_by_key(|r| [r[0], r[1], r[2], r[3]]);
    font[directory].copy_from_slice(&records.concat());
    let svg = |family: &str| -> Vec<u8> {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><text x="0" y="20" font-family="{family}">Hi</text></svg>"#
        )
        .into_bytes()
    };
    let warnings = |family: &str| {
        let mut world = world(true, "#image(\"t.svg\", alt: \"t\")\n");
        world.set_fonts([folio::FontFile::new(
            folio::FontOrigin::Project("fonts/FiraMath.otf".into()),
            font.clone(),
        )]);
        world.set_file("t.svg", svg(family)).unwrap();
        let (pdf, diagnostics) = compile(&world);
        assert!(!pdf.is_empty());
        diagnostics
            .into_iter()
            .filter(|d| d.message.contains("colour font"))
            .map(|d| d.message.to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        warnings("Fira Math"),
        [
            "the text of this SVG image is not set in `Fira Math`, a colour font with bitmap or SVG glyphs"
        ]
    );
    // The warning names the family as the drawing writes it (#626).
    assert_eq!(
        warnings("fira math, FIRA MATH"),
        [
            "the text of this SVG image is not set in `fira math`, a colour font with bitmap or SVG glyphs"
        ]
    );
    assert!(warnings("Source Sans 3").is_empty());
}

/// A `COLR` font sets SVG text as other fonts do, without a warning: its
/// glyphs are drawn in colour, turned by `libm`'s trigonometry (#531).
#[test]
fn colr_fonts_set_svg_text() {
    let colr = include_bytes!("../../../../tests/corpus/figures/fonts/FolioColour.ttf").to_vec();
    // The same font with its `COLR` table renamed, so that only its plain
    // outlines are drawn; the tag keeps the directory in order.
    let mut plain = colr.clone();
    let at = plain.windows(4).position(|w| w == b"COLR").unwrap();
    plain[at..at + 4].copy_from_slice(b"COLQ");
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><text x="0" y="20" font-family="Folio Colour">COLR</text></svg>"#;
    let compiled = |font: &[u8]| {
        let mut world = world(true, "#image(\"t.svg\", alt: \"t\")\n");
        world.set_fonts([folio::FontFile::new(
            folio::FontOrigin::Project("fonts/FolioColour.ttf".into()),
            font.to_vec(),
        )]);
        world.set_file("t.svg", svg.as_bytes().to_vec()).unwrap();
        let (pdf, diagnostics) = compile(&world);
        let warnings: Vec<String> = diagnostics
            .into_iter()
            .filter(|d| d.message.contains("SVG") || d.message.contains("colour"))
            .map(|d| d.message.to_string())
            .collect();
        assert!(warnings.is_empty(), "{warnings:?}");
        pdf
    };
    // The colour layers are drawn, not the plain outlines.
    assert_ne!(compiled(&colr), compiled(&plain));
}

/// The PDF writer draws SVG text as the paths `usvg` flattens it to, as
/// the preview does, so COLR glyphs are painted within Folio's limits: a
/// glyph that would paint 255 to the fifth power times is drawn as its
/// outline, not painted in full by krilla (#745).
#[test]
fn pdf_svg_text_is_drawn_as_usvg_flattens_it() {
    let font = include_bytes!("../../../folio-pdf/tests/data/colr-nested.ttf").to_vec();
    let mut world = world(true, "#image(\"t.svg\", alt: \"t\")\n");
    world.set_fonts([folio::FontFile::new(
        folio::FontOrigin::Project("fonts/colr-nested.ttf".into()),
        font,
    )]);
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50"><text x="0" y="40" font-family="Folio Nested" font-size="40">B</text></svg>"#;
    world.set_file("t.svg", svg.as_bytes().to_vec()).unwrap();
    let (pdf, _) = compile(&world);
    assert!(!pdf.is_empty());
}

/// Text in a project font, one paragraph, compiled to PDF.
fn text_in(font: &[u8], family: &str, text: &str) -> Vec<u8> {
    let mut world = world(true, text);
    world.set_fonts([folio::FontFile::new(
        folio::FontOrigin::Project("fonts/test.ttf".into()),
        font.to_vec(),
    )]);
    world
        .set_source(
            "styles/main.fsty",
            &format!("{PAGE}doc {{ font: \"{family}\"; font-size: 10pt; }}\n"),
        )
        .unwrap();
    compile(&world).0
}

/// Text in a colour font is painted within the limits of SVG text: a glyph
/// that would paint 255 to the fifth power times (`B`) is drawn as its
/// outline, and one of about 7,400 paints (`D`) in colour (SPEC §14.3,
/// #166).
#[test]
fn colour_glyphs_in_text_stop() {
    let font = include_bytes!("../../../folio-pdf/tests/data/colr-nested.ttf");
    let nested = text_in(font, "Folio Nested", "B\n");
    let within = text_in(font, "Folio Nested", "D\n");
    assert!(!nested.is_empty());
    assert!(
        within.len() > nested.len() + 1000,
        "{} and {} bytes",
        within.len(),
        nested.len()
    );
}

/// Colour glyphs that no font maker would draw are drawn as their outlines
/// (`data/colr-hostile.py`): outlines nested in one another, a colour the
/// palette lacks, a fill outside every outline, and a long outline filled or named
/// over and over, in a font whose name has to be cut (SPEC §14.3, #166).
#[test]
fn hostile_colour_glyphs_are_outlines() {
    let font = include_bytes!("../../../folio-pdf/tests/data/colr-hostile.ttf");
    for glyph in ["A", "B", "C", "D", "E", "F"] {
        let pdf = text_in(font, "Folio Hostile", &format!("{glyph}\n"));
        // In colour, `D` alone takes megabytes.
        assert!(
            (1..40_000).contains(&pdf.len()),
            "{glyph}: {} bytes",
            pdf.len()
        );
    }
}

/// A font of no units per em, whose sizes PDF cannot hold, is left out of
/// the document rather than ending the build (SPEC §14.3, #166).
#[test]
fn a_font_of_no_units_is_left_out() {
    let mut font = include_bytes!("../../../folio-pdf/tests/data/colr-hostile.ttf").to_vec();
    // The table's record: its tag, checksum, offset and length.
    let record = font.windows(4).position(|tag| tag == b"head").unwrap();
    let offset = u32::from_be_bytes(font[record + 8..record + 12].try_into().unwrap());
    let units = offset as usize + 18;
    assert_eq!(font[units..units + 2], 1000u16.to_be_bytes());
    font[units..units + 2].fill(0);
    assert!(text_in(&font, "Folio Hostile", "A\n").starts_with(b"%PDF"));
}

/// A bitmap glyph is drawn as an image, and one of more pixels than Folio
/// decodes for a glyph as its outline, as is each after a document's have
/// their limit together (SPEC §14.3, #166).
#[test]
fn large_bitmap_glyphs_are_outlines() {
    let font = include_bytes!("../../../folio-pdf/tests/data/bitmap-large.ttf");
    let images = |text: &str| {
        let pdf = text_in(font, "Folio Bitmap", text);
        String::from_utf8_lossy(&pdf)
            .matches("/Subtype/Image")
            .count()
    };
    assert_eq!(images("A\n"), 1);
    assert_eq!(images("B\n"), 0);
    assert_eq!(images("C\n"), 0);
    let many: String = (0x4E00..0x4E28).filter_map(char::from_u32).collect();
    assert_eq!(images(&many), 32);
    // One picture in many colours counts once.
    let colours: String = (0..34)
        .map(|k| format!("#styled(color: rgb({k}, 0, 0))[\u{4e00}] "))
        .collect();
    assert_eq!(images(&format!("{colours}\u{4e01}\n")), 2);
}

/// Changing an image's bytes at the same size changes its page's hash, so
/// the preview draws the page again.
#[test]
fn a_changed_image_changes_its_page() {
    let mut world = world(true, "#image(\"a.png\", alt: \"p\")\n");
    let before = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let mut other = PNG.to_vec();
    // The same pixel size, another file: a byte of a chunk the size does
    // not read, here the last byte of the end chunk's CRC.
    let last = other.len() - 1;
    other[last] ^= 1;
    world.set_file("a.png", other).unwrap();
    let after = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    assert_eq!(images(&world)[0], ("PNG", 180.0, 90.0));
    assert_eq!(after.changed(&before), [0]);
}

/// In a region narrower than the body, as floats and other masters will
/// make, an image sized by its lines is sized by the region's: `width: auto`
/// narrows to it, and a ratio is of it.
#[test]
fn images_in_a_narrower_region() {
    use folio::layout::{PageCache, Regions};
    let world = world(
        true,
        "#image(\"a.pdf\", alt: \"d\")\n\n#image(\"a.svg\", alt: \"s\", width: 50%)\n",
    );
    let line = 80.0 / 25.4 * 72.0;
    let narrow = Abs::pt(line - 100.0);
    let width = |_: usize| narrow;
    let regions = Regions {
        width: Some(&width),
        ..Regions::default()
    };
    let styled = folio::styles(&world, Target::Pdf, None).unwrap().unwrap();
    let lines = folio::lines(&world, Target::Pdf, None).unwrap().unwrap();
    let text = folio::text(&world, Target::Pdf, None).unwrap().unwrap();
    let fonts = folio::fonts(&world).unwrap();
    let pages = folio::layout::paginate(
        &text,
        &lines,
        &styled,
        &fonts,
        &folio::layout::Cache::new(),
        &PageCache::new(),
        regions,
    );
    let mut sizes = Vec::new();
    fn walk(fragment: &folio::Fragment, out: &mut Vec<(f64, f64)>) {
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => walk(group, out),
                FragmentItem::Image(image) => {
                    out.push((round(image.size.width), round(image.size.height)))
                }
                _ => {}
            }
        }
    }
    for page in &pages.pages {
        walk(&page.fragment, &mut sizes);
    }
    let narrow = narrow.to_pt();
    let close = |a: f64, b: f64| (a - b).abs() < 0.02;
    assert!(
        close(sizes[0].0, narrow) && close(sizes[0].1, narrow / 2.0),
        "{sizes:?}"
    );
    assert!(close(sizes[1].0, narrow / 2.0), "{sizes:?}");
}

/// A PDF figure of a newer version than the output's (PDF 2.0 in a PDF 1.7
/// file) is converted to vector paths with a warning, rather than failing
/// the build, and the check foresees the warning.
#[test]
fn a_newer_pdf_figure_is_converted() {
    let mut world = world(false, "#image(\"new.pdf\", alt: \"A field\")\n");
    let newer = [b"%PDF-2.0".as_slice(), &PDF[8..]].concat();
    world.set_file("new.pdf", newer).unwrap();
    let (pdf, diagnostics) = compile(&world);
    let warning = diagnostics
        .iter()
        .find(|d| d.message.contains("newer PDF version"))
        .unwrap_or_else(|| panic!("a warning: {diagnostics:#?}"));
    assert_eq!(warning.severity, Severity::Warning);
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.starts_with("%PDF-1.7"));
    let checked = folio::check(&world, Target::Pdf, None).unwrap();
    assert!(
        checked
            .diagnostics
            .iter()
            .any(|d| d.message.contains("newer PDF version")),
        "the check foresees it"
    );
}

/// A titled document that cannot claim PDF/UA-1 (an image without alt
/// text) draws PDF figures as an untitled one does, and the check gives the
/// writer's warnings for them (#354): a PDF 2.0 figure is converted with
/// its warning, as the claim does not convert it anyway.
#[test]
fn the_check_prepares_figures_as_the_writer_draws_them() {
    let mut world = world(true, "#image(\"new.pdf\")\n");
    let newer = [b"%PDF-2.0".as_slice(), &PDF[8..]].concat();
    world.set_file("new.pdf", newer).unwrap();
    let (_, written) = compile(&world);
    let checked = folio::check(&world, Target::Pdf, None).unwrap().diagnostics;
    let messages = |diagnostics: &[Diagnostic]| -> Vec<String> {
        diagnostics.iter().map(|d| d.message.to_string()).collect()
    };
    assert!(
        messages(&written)
            .iter()
            .any(|m| m.contains("newer PDF version")),
        "{written:#?}"
    );
    assert!(
        messages(&written).iter().any(|m| m.contains("no alt text")),
        "{written:#?}"
    );
    assert_eq!(messages(&checked), messages(&written));
}

/// An image whose natural size is past the longest length Folio lays out
/// is an error at the image.
#[test]
fn an_image_too_large_to_lay_out() {
    let mut world = world(true, "#image(\"huge.svg\", alt: \"h\")\n");
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="1e30"/>"#;
    world.set_file("huge.svg", svg.to_vec()).unwrap();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        compiled
            .diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error && d.message.contains("too large")),
        "{:#?}",
        compiled.diagnostics
    );
}

/// With `width: auto`, an image in a paragraph whose first line is
/// indented is narrowed to the width that line leaves, so it never makes
/// that line overfull.
#[test]
fn auto_width_leaves_room_for_the_indent() {
    let mut world = world(true, "#image(\"wide.svg\", alt: \"w\")\n");
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1000" height="500"/>"#;
    world.set_file("wide.svg", svg.to_vec()).unwrap();
    world
        .set_source(
            "styles/main.fsty",
            &format!(
                "{PAGE}doc {{ font: \"Source Serif 4\"; font-size: 10pt; }}\nparagraph {{ indent: 20pt; }}\n"
            ),
        )
        .unwrap();
    let line = 80.0 / 25.4 * 72.0;
    let sizes = images(&world);
    assert!((sizes[0].1 - (line - 20.0)).abs() < 0.02, "{sizes:?}");
    let (_, diagnostics) = compile(&world);
    assert!(
        !diagnostics.iter().any(|d| d.message.contains("overfull")),
        "{diagnostics:#?}"
    );
}

/// The check of a revision reuses what drawing each image gives while the
/// image is the same (#474): after an edit to the text, no image is
/// prepared again, so the check does no work proportional to an image's
/// size.
#[test]
fn an_edit_to_the_text_prepares_no_image_again() {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};
    let counts: Arc<Mutex<BTreeMap<String, usize>>> = Arc::default();
    let sink = counts.clone();
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";
    let mut world = World::builder()
        .on_event(move |event| {
            if let folio::Event::Execute { query } = event {
                *sink.lock().unwrap().entry(query.to_string()).or_default() += 1;
            }
        })
        .build(manifest, None)
        .unwrap();
    for (path, bytes) in [("a.png", PNG), ("a.jpg", JPEG), ("a.pdf", PDF)] {
        world.set_file(path, bytes.to_vec()).unwrap();
    }
    let text = |word: &str| {
        format!(
            "#doc(title: [Images])\n\n{word} #image(\"a.png\", alt: \"w\") \
             #image(\"a.jpg\", alt: \"p\") #image(\"a.pdf\", alt: \"f\")\n"
        )
    };
    let prepared = |counts: &Arc<Mutex<BTreeMap<String, usize>>>| -> usize {
        counts
            .lock()
            .unwrap()
            .iter()
            .filter(|(query, _)| query.contains("image_warning"))
            .map(|(_, n)| n)
            .sum()
    };
    world.set_source("main.fol", &text("Waves.")).unwrap();
    folio::check(&world, Target::Pdf, None).unwrap();
    assert_eq!(prepared(&counts), 3, "{:?}", counts.lock().unwrap());
    counts.lock().unwrap().clear();
    world.set_source("main.fol", &text("Ripples.")).unwrap();
    let checked = folio::check(&world, Target::Pdf, None).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
    assert!(
        counts
            .lock()
            .unwrap()
            .keys()
            .any(|q| q.contains("pdf_check")),
        "the check ran again"
    );
    assert_eq!(prepared(&counts), 0, "{:?}", counts.lock().unwrap());
}

/// A world whose stylesheet sets only the page and, where given, the
/// document's `font`, with `t.svg` drawing `text` in `family`, if any.
fn svg_world(font: Option<&str>, family: Option<&str>, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n";
    let mut world = World::new(manifest).unwrap();
    let font = font.map_or_else(String::new, |font| format!("doc {{ font: \"{font}\"; }}\n"));
    world
        .set_source("styles/main.fsty", &format!("{PAGE}{font}"))
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#doc(title: [Images])\n\n#image(\"t.svg\", alt: \"t\")\n",
        )
        .unwrap();
    let family = family.map_or_else(String::new, |family| format!(" font-family=\"{family}\""));
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="60"><text x="10" y="35" font-size="16"{family}>{text}</text></svg>"#
    );
    world.set_file("t.svg", svg.into_bytes()).unwrap();
    world
}

/// SVG text that names no family, a generic family or one the project
/// lacks is drawn in the first family of the document's `font`: the
/// default font, which the base stylesheet sets, and each bundled family,
/// whatever the family its faces' name tables give (#568).
#[test]
fn svg_text_is_drawn_in_the_document_font() {
    let drawn = |font: Option<&str>, family: Option<&str>| {
        let world = svg_world(font, family, "Force F");
        let (pdf, diagnostics) = compile(&world);
        let svg: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.message.contains("SVG"))
            .collect();
        assert!(svg.is_empty(), "{font:?} {family:?}: {svg:#?}");
        let (empty, _) = compile(&svg_world(font, family, ""));
        assert!(
            pdf.len() > empty.len(),
            "{font:?} {family:?}: the text draws outlines"
        );
    };
    for family in [
        None,
        Some("serif"),
        Some("sans-serif"),
        Some("monospace"),
        Some("Arial"),
    ] {
        drawn(None, family);
    }
    for font in folio::BUNDLED_FAMILIES {
        drawn(Some(font), None);
        drawn(Some(font), Some("serif"));
    }
}

/// SVG text is set in a family it names by any name the family's faces
/// answer to, as stylesheets write it or as their name tables give it, and
/// fallback tries the faces of the document's `font` in its order, by any
/// of their names (#626).
#[test]
fn svg_text_finds_families_by_any_name() {
    let pdf = |font: &str, family: Option<&str>, text: &str| {
        let world = svg_world(Some(font), family, text);
        let (pdf, diagnostics) = compile(&world);
        let svg: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.message.contains("SVG"))
            .collect();
        assert!(svg.is_empty(), "{font:?} {family:?}: {svg:#?}");
        pdf
    };
    // The bundled New Computer Modern is `NewComputerModern10` in its
    // name table; a drawing naming it either way is set in it, not in the
    // document's font.
    let serif = "Source Serif 4";
    let stylesheet = pdf(serif, Some("New Computer Modern"), "Force F");
    let table = pdf(serif, Some("NewComputerModern10"), "Force F");
    let document = pdf(serif, None, "Force F");
    assert!(stylesheet == table, "the names set it alike");
    // Whatever the case the drawing writes it in (#682).
    let lower = pdf(serif, Some("new computer MODERN"), "Force F");
    assert!(
        lower == stylesheet,
        "the name is matched without regard to case"
    );
    assert!(stylesheet != document, "not in the document's font");
    // `ƀ`, which Source Serif 4 lacks, falls back to New Computer Modern
    // before STIX Two Text when the document's `font` names it first, by
    // its name table's name too.
    let by_table = pdf(
        "Source Serif 4\", \"NewComputerModern10\", \"STIX Two Text",
        None,
        "\u{180}",
    );
    let by_stylesheet = pdf(
        "Source Serif 4\", \"New Computer Modern\", \"STIX Two Text",
        None,
        "\u{180}",
    );
    let stix = pdf("Source Serif 4\", \"STIX Two Text", None, "\u{180}");
    assert!(by_table == by_stylesheet, "both names rank it");
    assert!(by_table != stix, "it falls back to New Computer Modern");
}
