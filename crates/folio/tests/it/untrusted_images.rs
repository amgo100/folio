//! Untrusted figures (SPEC §14.3, #333, #376, #377, #382, #1809, #1814,
//! #1821, #1846, #1851, #1865): an image file that would hang the build, take more memory than
//! the machine has or overflow the stack is
//! an error that says the image cannot be read, given in bounded time by
//! `folio check` and `folio build` alike. The figures are in a titled
//! document, so that PDF figures are converted to vector paths (PDF/UA),
//! the path that reads them whole.

use std::time::{Duration, Instant};

use folio::{Diagnostic, Severity, Target, World};

const FORM_CYCLE: &[u8] = include_bytes!("../../../folio-core/tests/untrusted/form-cycle.pdf");
const FORM_CYCLE_ONCE: &[u8] =
    include_bytes!("../../../folio-core/tests/untrusted/form-cycle-once.pdf");

const FLATE_BOMB: &[u8] = include_bytes!("../../../folio-core/tests/untrusted/flate-bomb.pdf");
const DEEP_FUNCTIONS: &[u8] =
    include_bytes!("../../../folio-core/tests/untrusted/deep-functions.pdf");
const DEEP_COLOUR_SPACES: &[u8] =
    include_bytes!("../../../folio-core/tests/untrusted/deep-colour-spaces.pdf");

const SHADING_TEXTURE: &[u8] =
    include_bytes!("../../../folio-core/tests/untrusted/shading-texture.pdf");
const MESH_TRIANGLE: &[u8] =
    include_bytes!("../../../folio-core/tests/untrusted/mesh-triangle.pdf");
const WIDTH_TABLE: &[u8] = include_bytes!("../../../folio-core/tests/untrusted/width-table.pdf");
const INLINE_IMAGE_ENDS: &[u8] =
    include_bytes!("../../../folio-core/tests/untrusted/inline-image-ends.pdf");
const INLINE_IMAGES_NESTED: &[u8] =
    include_bytes!("../../../folio-core/tests/untrusted/inline-images-nested.pdf");

/// How long one check or build of a hostile figure may take. The cases
/// take under a second in a debug build, but for the forms that draw each
/// other, which use up the reader's work limit in about ten; before #333
/// they ran for minutes or aborted. The bound leaves room for a loaded
/// machine.
const BOUND: Duration = Duration::from_secs(60);

fn world(bytes: Vec<u8>, name: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\n";
    let mut world = World::new(manifest).unwrap();
    world
        .set_source(
            "main.fol",
            &format!("#doc(title: [Figures])\n\n#image(\"{name}\", alt: \"x\")\n"),
        )
        .unwrap();
    world.set_file(name, bytes).unwrap();
    world
}

/// The error a hostile figure gives, the same from `check` and `build`,
/// each within [`BOUND`].
fn error(bytes: Vec<u8>, name: &str) -> String {
    let world = world(bytes, name);
    let first = |diagnostics: &[Diagnostic]| {
        diagnostics
            .iter()
            .find(|d| d.severity == Severity::Error)
            .unwrap_or_else(|| panic!("an error: {diagnostics:#?}"))
            .message
            .to_string()
    };
    let start = Instant::now();
    let checked = folio::check(&world, Target::Pdf, None).unwrap();
    assert!(start.elapsed() < BOUND, "check took {:?}", start.elapsed());
    let start = Instant::now();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(start.elapsed() < BOUND, "build took {:?}", start.elapsed());
    let (check, build) = (first(&checked.diagnostics), first(&compiled.diagnostics));
    assert_eq!(check, build, "check and build disagree");
    check
}

/// A PDF of objects 1 to n, numbered in order: a catalog (1), a page tree
/// (2), one page (3) whose content stream is object 4, and `rest`, from
/// object 5 on.
fn pdf(page: &str, content: &[u8], rest: &[Vec<u8>]) -> Vec<u8> {
    pdf_with(page, stream("", content), rest)
}

/// [`pdf`], with the content stream as an object.
fn pdf_with(page: &str, content: Vec<u8>, rest: &[Vec<u8>]) -> Vec<u8> {
    let mut objects = vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R {page} >>")
            .into_bytes(),
        content,
    ];
    objects.extend_from_slice(rest);
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(object);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes(),
    );
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

fn stream(dict: &str, data: &[u8]) -> Vec<u8> {
    let mut out = format!("<< {dict} /Length {} >>\nstream\n", data.len()).into_bytes();
    out.extend_from_slice(data);
    out.extend_from_slice(b"\nendstream");
    out
}

/// A PNG of a size, with a header and no pixels: enough for every reader
/// that refuses it by its size.
fn png_header(width: u32, height: u32, bit_depth: u8, colour: u8) -> Vec<u8> {
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[bit_depth, colour, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &ihdr);
    // A zlib stream of one empty stored block: the pixels are missing.
    chunk(
        &mut out,
        b"IDAT",
        &[0x78, 0x01, 0x01, 0x00, 0x00, 0xff, 0xff],
    );
    chunk(&mut out, b"IEND", &[]);
    out
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn svg_with_png(png: &[u8]) -> Vec<u8> {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><image width="10" height="10" href="data:image/png;base64,{}"/></svg>"#,
        base64(png)
    )
    .into_bytes()
}

fn cannot_be_read(message: &str, format: &str) {
    assert!(
        message.starts_with(&format!("this {format} file cannot be read")),
        "{message}"
    );
}

/// A form XObject whose resources name itself, drawn twice by itself:
/// it ran without end before #333.
#[test]
fn a_form_that_draws_itself() {
    for bytes in [FORM_CYCLE, FORM_CYCLE_ONCE] {
        let message = error(bytes.to_vec(), "cycle.pdf");
        cannot_be_read(&message, "PDF");
        assert!(message.contains("draws itself"), "{message}");
    }
}

/// Forms that each draw the next twice, 40 deep, with no cycle: 2⁴⁰
/// drawings, which the reader's work limit stops.
#[test]
fn forms_that_draw_each_other_exponentially() {
    let depth = 40;
    let mut forms = Vec::new();
    for i in 0..depth {
        let object = 5 + i;
        let (resources, body) = if i + 1 < depth {
            (
                format!("/Resources << /XObject << /X {} 0 R >> >>", object + 1),
                b"/X Do /X Do".to_vec(),
            )
        } else {
            (String::new(), b"0 0 1 1 re f".to_vec())
        };
        forms.push(stream(
            &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] {resources}"),
            &body,
        ));
    }
    let bytes = pdf("/Resources << /XObject << /X 5 0 R >> >>", b"/X Do", &forms);
    let message = error(bytes, "forms.pdf");
    cannot_be_read(&message, "PDF");
    assert!(message.contains("more work"), "{message}");
}

/// 100,000 nested arrays in a page's dictionary overflowed the stack.
#[test]
fn deeply_nested_arrays() {
    let depth = 100_000;
    let page = format!("/Deep {}{}", "[".repeat(depth), "]".repeat(depth));
    let message = error(pdf(&page, b"", &[]), "deep.pdf");
    cannot_be_read(&message, "PDF");
}

/// Nesting within the parser's limit is read.
#[test]
fn nesting_within_the_limit_is_read() {
    let page = format!("/Deep {}{}", "[".repeat(100), "]".repeat(100));
    let world = world(pdf(&page, b"0 0 1 1 re f", &[]), "nested.pdf");
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        compiled
            .diagnostics
            .iter()
            .all(|d| d.severity != Severity::Error),
        "{:#?}",
        compiled.diagnostics
    );
}

/// A 40,000 × 40,000 image XObject in a PDF figure: it took gigabytes
/// before #333.
#[test]
fn a_huge_image_in_a_pdf() {
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 40000 /Height 40000 /ColorSpace /DeviceRGB \
         /BitsPerComponent 8",
        b"",
    );
    let bytes = pdf(
        "/Resources << /XObject << /I 5 0 R >> >>",
        b"100 0 0 100 0 0 cm /I Do",
        &[image],
    );
    let message = error(bytes, "huge.pdf");
    cannot_be_read(&message, "PDF");
    assert!(message.contains("256 MB"), "{message}");
}

/// An inline image counts too.
#[test]
fn a_huge_inline_image_in_a_pdf() {
    let bytes = pdf(
        "",
        b"q 100 0 0 100 0 0 cm BI /W 40000 /H 40000 /CS /RGB /BPC 8 ID \x00 EI Q",
        &[],
    );
    let message = error(bytes, "inline.pdf");
    cannot_be_read(&message, "PDF");
    assert!(message.contains("256 MB"), "{message}");
}

/// A 40,000 × 40,000 PNG as a `data:` URL in an SVG drawing: `check` was
/// silent and `build` aborted before #333.
#[test]
fn a_huge_raster_in_an_svg() {
    let message = error(svg_with_png(&png_header(40_000, 40_000, 8, 6)), "huge.svg");
    cannot_be_read(&message, "SVG");
    assert!(message.contains("256 MB"), "{message}");
}

/// Rasters in an SVG drawing count together.
#[test]
fn rasters_in_an_svg_count_together() {
    let a = base64(&png_header(6_000, 6_000, 8, 6));
    let b = base64(&png_header(6_000, 6_001, 8, 6));
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><image width="5" height="5" href="data:image/png;base64,{a}"/><image x="5" width="5" height="5" href="data:image/png;base64,{b}"/></svg>"#
    );
    let message = error(svg.into_bytes(), "two.svg");
    cannot_be_read(&message, "SVG");
    assert!(message.contains("275 MB"), "{message}");
}

/// An 8,192 × 8,192 16-bit RGBA PNG takes eight bytes a pixel, 512 MB:
/// more than the limit, which counts bytes, not pixels.
#[test]
fn a_sixteen_bit_png_counts_its_bytes() {
    let world = world(png_header(8_192, 8_192, 16, 6), "deep.png");
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let error = compiled
        .diagnostics
        .iter()
        .find(|d| d.severity == Severity::Error)
        .unwrap_or_else(|| panic!("an error: {:#?}", compiled.diagnostics));
    assert_eq!(
        error.message,
        "this PNG image is too large: 8192 × 8192 pixels, 512 MB decoded, more than the 256 MB Folio reads"
    );
}

/// A build of a figure that is read, within [`BOUND`], with no error.
fn read(bytes: Vec<u8>, name: &str) {
    let world = world(bytes, name);
    let start = Instant::now();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(start.elapsed() < BOUND, "build took {:?}", start.elapsed());
    assert!(
        compiled
            .diagnostics
            .iter()
            .all(|d| d.severity != Severity::Error),
        "{:#?}",
        compiled.diagnostics
    );
}

/// An image drawn many times counts once: one decoding of it is in memory
/// at a time.
#[test]
fn an_image_drawn_often_counts_once() {
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 4000 /Height 4000 /ColorSpace /DeviceRGB \
         /BitsPerComponent 8",
        b"",
    );
    let content = "q 5 0 0 5 0 0 cm /I Do Q ".repeat(20);
    read(
        pdf(
            "/Resources << /XObject << /I 5 0 R >> >>",
            content.as_bytes(),
            &[image],
        ),
        "often.pdf",
    );
}

/// JBIG2 and CCITT images take their size from their own data or decode
/// parameters, not the image dictionary; one that claims a huge page is
/// refused before it is decoded, rather than taking gigabytes.
#[test]
fn a_huge_ccitt_image_behind_a_small_dictionary() {
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
         /BitsPerComponent 1 /Filter /CCITTFaxDecode \
         /DecodeParms << /K -1 /Columns 1000000 /Rows 100000 >>",
        b"\x00\x00\x00\x00",
    );
    let bytes = pdf(
        "/Resources << /XObject << /I 5 0 R >> >>",
        b"100 0 0 100 0 0 cm /I Do",
        &[image],
    );
    let message = error(bytes, "ccitt.pdf");
    cannot_be_read(&message, "PDF");
    assert!(message.contains("256 MB"), "{message}");
}

/// An image within the limit drawn over and over is work: each drawing
/// decodes it again.
#[test]
fn a_large_image_drawn_over_and_over() {
    let image = stream(
        "/Type /XObject /Subtype /Image /Width 8192 /Height 8192 /ColorSpace /DeviceRGB \
         /BitsPerComponent 8",
        b"",
    );
    let content = "/I Do ".repeat(10_000);
    let bytes = pdf(
        "/Resources << /XObject << /I 5 0 R >> >>",
        content.as_bytes(),
        &[image],
    );
    let message = error(bytes, "over.pdf");
    cannot_be_read(&message, "PDF");
    assert!(message.contains("more work"), "{message}");
}

/// A PDF figure whose cross-reference table the reader must repair (an
/// object directly after another's `endobj`, a damaged colour space) is
/// embedded as a form XObject without a panic in krilla's writer (#415):
/// the repair happens before the embedding, so every object reads the
/// same throughout it. Its damaged parts are left out of the figure.
#[test]
fn a_figure_whose_table_is_repaired_is_embedded() {
    // The fuzz input: a flag byte, then the file.
    let input = include_bytes!("../../../../fuzz/regressions/image/calgray-broken-dictionary");
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\n";
    let mut world = World::new(manifest).unwrap();
    // Without a title, so that the figure is embedded, not converted.
    world
        .set_source("main.fol", "#image(\"broken.pdf\", alt: \"x\")\n")
        .unwrap();
    world.set_file("broken.pdf", input[1..].to_vec()).unwrap();
    let checked = folio::check(&world, Target::Pdf, None).unwrap();
    assert!(checked.diagnostics.is_empty(), "{:#?}", checked.diagnostics);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:#?}",
        compiled.diagnostics
    );
    let pdf = compiled.output.clone().expect("a PDF");
    // The figure has no form XObjects of its own (its page draws shadings
    // and rectangles), so a form in the output is its embedded page.
    assert!(!String::from_utf8_lossy(&input[1..]).contains("/Form"));
    assert!(
        String::from_utf8_lossy(&pdf).contains("/Subtype/Form")
            && String::from_utf8_lossy(&pdf).contains("/ShadingType 2"),
        "the page as a form XObject, with its shadings"
    );
}

/// `size` bytes of `block` over and over, compressed as a zlib stream.
fn deflate(block: &[u8], size: usize) -> Vec<u8> {
    use std::io::Write as _;
    let mut out = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    for _ in 0..size.div_ceil(block.len()) {
        out.write_all(block).unwrap();
    }
    out.finish().unwrap()
}

/// The data of a stream of 1 GB of zeros: more than any stream of a figure
/// may take decompressed.
fn bomb() -> Vec<u8> {
    deflate(&[0; 1 << 20], 1 << 30)
}

/// A figure is not read as its streams take too much decompressed.
fn bursts(bytes: Vec<u8>, name: &str) {
    let message = error(bytes, name);
    cannot_be_read(&message, "PDF");
    assert!(message.contains("256 MB decompressed"), "{message}");
}

const FLATE: &str = "/Filter /FlateDecode";

/// 1 GB of zeros as a page's content, as a form XObject's and as an image's
/// data (#376): read whole before, in gigabytes of memory.
#[test]
fn a_flate_bomb() {
    let bomb = bomb();
    let form = stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] {FLATE}"),
        &bomb,
    );
    let image = stream(
        &format!(
            "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 {FLATE}"
        ),
        &bomb,
    );
    let resources = "/Resources << /XObject << /X 5 0 R >> >>";
    bursts(pdf_with(resources, stream(FLATE, &bomb), &[]), "page.pdf");
    bursts(pdf(resources, b"/X Do", &[form]), "form.pdf");
    bursts(pdf(resources, b"/X Do", &[image]), "image.pdf");
    // Compressed twice, in a file of a few kilobytes.
    bursts(FLATE_BOMB.to_vec(), "twice.pdf");
}

/// The other filters that expand their data stop too.
#[test]
fn lzw_and_run_length_bombs() {
    // 128 bytes from each two; and those compressed, as the file would
    // otherwise be large.
    let runs = deflate(&[129, 0], (300 << 20) / 64);
    bursts(
        pdf_with(
            "",
            stream("/Filter [/FlateDecode /RunLengthDecode]", &runs),
            &[],
        ),
        "runs.pdf",
    );
    // LZW codes of nine bits that each repeat the longest string so far, up
    // to the end of the table's nine-bit codes, then clear it: 254 codes for
    // some 32,000 bytes.
    let mut bits = Vec::new();
    let mut code = |code: u16| bits.extend((0..9).rev().map(|i| (code >> i & 1) as u8));
    for _ in 0..8 {
        code(256);
        code(0);
        (258..510).for_each(&mut code);
    }
    let block: Vec<u8> = bits
        .chunks(8)
        .map(|bits| bits.iter().fold(0, |byte, bit| byte << 1 | bit))
        .collect();
    let codes = deflate(&block, (300 << 20) / 100);
    bursts(
        pdf_with("", stream("/Filter [/FlateDecode /LZWDecode]", &codes), &[]),
        "lzw.pdf",
    );
}

/// Streams within the limit count together, and as often as they are read.
#[test]
fn streams_count_together() {
    let form = stream(
        &format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] {FLATE}"),
        &deflate(&[b' '; 1 << 20], 100 << 20),
    );
    let resources = "/Resources << /XObject << /X 5 0 R /Y 6 0 R /Z 7 0 R >> >>";
    let forms = [form.clone(), form.clone(), form];
    read(pdf(resources, b"/X Do /Y Do /X Do", &forms), "two.pdf");
    bursts(pdf(resources, b"/X Do /Y Do /Z Do", &forms), "three.pdf");
    let content = "/X Do ".repeat(100_000);
    let message = error(pdf(resources, content.as_bytes(), &forms), "often.pdf");
    cannot_be_read(&message, "PDF");
    assert!(message.contains("more work"), "{message}");
    // A page's content streams are joined.
    let page = format!("/Contents [{}]", "5 0 R ".repeat(100));
    bursts(
        pdf(&page, b"", &forms).replace_first(b"/Contents 4 0 R", b""),
        "parts.pdf",
    );
}

/// A shading whose function stitches the next, 10,000 deep, or itself, and
/// a calculator function of 100,000 nested procedures (#382): the deep ones
/// overflowed the stack. The figure is drawn without the shading, and so is
/// one whose functions each name the next twice.
#[test]
fn functions_that_nest() {
    let page = "/Resources << /Shading << /S << /ShadingType 2 /ColorSpace /DeviceRGB \
                /Coords [0 0 100 0] /Function 5 0 R >> >> >>";
    let stitch = |to: usize, times: usize| {
        let functions = format!("{to} 0 R ").repeat(times);
        format!(
            "<< /FunctionType 3 /Functions [{functions}] /Domain [0 1] /Bounds [0.5] \
             /Encode [0 1 0 1] >>"
        )
        .into_bytes()
    };
    read(DEEP_FUNCTIONS.to_vec(), "chain.pdf");
    read(pdf(page, b"/S sh", &[stitch(5, 1)]), "cycle.pdf");
    let program = "{".repeat(100_000);
    let calculator = stream(
        "/FunctionType 4 /Domain [0 1] /Range [0 1 0 1 0 1]",
        program.as_bytes(),
    );
    read(pdf(page, b"/S sh", &[calculator]), "calculator.pdf");
    let twice: Vec<_> = (0..40).map(|i| stitch(6 + i, 2)).collect();
    read(pdf(page, b"/S sh", &twice), "deep-twice.pdf");
    let mut twice: Vec<_> = (0..30).map(|i| stitch(6 + i, 2)).collect();
    twice.push(b"<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [1 0 0] /N 1 >>".to_vec());
    let message = error(pdf(page, b"/S sh", &twice), "twice.pdf");
    assert!(message.contains("more work"), "{message}");
}

/// A colour space whose alternate is the next, 10,000 deep, or itself, or
/// whose base is (#382).
#[test]
fn colour_spaces_that_nest() {
    let page = "/Resources << /ColorSpace << /C 5 0 R >> >>";
    let content = b"/C cs 0 scn 0 0 50 50 re f";
    let indexed = |to: usize| format!("[/Indexed {to} 0 R 1 <000000FFFFFF>]").into_bytes();
    read(DEEP_COLOUR_SPACES.to_vec(), "chain.pdf");
    let mut chain: Vec<_> = (0..10_000).map(|i| indexed(6 + i)).collect();
    chain.push(b"[/DeviceGray]".to_vec());
    read(pdf(page, content, &chain), "indexed.pdf");
    read(pdf(page, content, &[indexed(5)]), "cycle.pdf");
}

/// A page tree 10,000 deep, which overflowed the stack, and one whose nodes
/// each name the next twice, which had no end.
#[test]
fn page_trees_that_nest() {
    let tree = |depth: usize, times: usize| {
        let nodes: Vec<_> = (0..depth)
            .map(|i| {
                let to = if i + 1 < depth { 6 + i } else { 3 };
                let kids = format!("{to} 0 R ").repeat(times);
                format!("<< /Type /Pages /Kids [{kids}] /Count 1 >>").into_bytes()
            })
            .collect();
        pdf("", b"0 0 1 1 re f", &nodes).replace_first(b"/Kids [3 0 R]", b"/Kids [5 0 R]")
    };
    read(tree(100, 1), "tree.pdf");
    // Not a figure of the first page that is less deep.
    wears(tree(300, 1), "deep.pdf");
    wears(tree(10_000, 1), "deeper.pdf");
    wears(tree(60, 2), "twice.pdf");
}

/// A figure is refused as drawing it takes more than Folio does.
fn wears(bytes: Vec<u8>, name: &str) {
    let message = error(bytes, name);
    cannot_be_read(&message, "PDF");
    assert!(message.contains("more work"), "{message}");
}

/// Streams that fail, or give nothing, after they were decompressed count
/// as others do, however often they are read; so do streams of no filter.
#[test]
fn streams_that_fail_count() {
    let resources = "/Resources << /XObject << /X 5 0 R >> >>";
    let often = "/X Do ".repeat(100_000);
    let form = |filter: &str, data: &[u8]| {
        let dict = format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] {filter}");
        pdf(resources, often.as_bytes(), &[stream(&dict, data)])
    };
    let zeros = deflate(&[0; 1 << 20], 200 << 20);
    for (name, params) in [
        ("predictor.pdf", "/Predictor 2 /BitsPerComponent 3"),
        ("row.pdf", "/Predictor 12 /Columns 2000000000"),
    ] {
        let filter = format!("{FLATE} /DecodeParms << {params} >>");
        wears(form(&filter, &zeros), name);
    }
    // Runs without the byte that ends them.
    let runs = deflate(&[129, 0], (200 << 20) / 64);
    wears(
        form("/Filter [/FlateDecode /RunLengthDecode]", &runs),
        "runs.pdf",
    );
    wears(form("", &vec![b' '; 5 << 20]), "plain.pdf");
    // Four bytes from each `z`, then a byte that is not one of the filter's.
    let mut z = vec![b'z'; 50 << 20];
    z.push(b'{');
    let z = deflate(&z, z.len());
    wears(
        form("/Filter [/FlateDecode /ASCII85Decode]", &z),
        "broken.pdf",
    );
    let z = deflate(&[b'z'; 1 << 20], 100 << 20);
    bursts(form("/Filter [/FlateDecode /ASCII85Decode]", &z), "z.pdf");
}

/// Functions that keep long lists of numbers, named many times over.
#[test]
fn long_functions() {
    let page = "/Resources << /Shading << /S << /ShadingType 2 /ColorSpace /DeviceRGB \
                /Coords [0 0 100 0] /Function 5 0 R >> >> >>";
    let functions = "6 0 R ".repeat(100_000);
    let stitch = format!(
        "<< /FunctionType 3 /Functions [{functions}] /Domain [0 1] /Bounds [] /Encode [0 1] >>"
    );
    let numbers = "0 ".repeat(1_000_000);
    let long = format!("<< /FunctionType 2 /Domain [0 1] /C0 [{numbers}] /C1 [{numbers}] /N 1 >>");
    let functions = [stitch.into_bytes(), long.into_bytes()];
    wears(pdf(page, b"/S sh", &functions), "long.pdf");
}

/// Colours that functions give, from samples or by a program: 32 inks take four billion steps for each pixel of an image, and ordinary
/// images in four are drawn.
#[test]
fn colours_that_functions_give() {
    let page = "/Resources << /XObject << /X 5 0 R >> >>";
    let figure = |inks: usize, side: usize, function: Vec<u8>| {
        let names: String = (0..inks).map(|i| format!("/Ink{i} ")).collect();
        let image = stream(
            &format!(
                "/Type /XObject /Subtype /Image /Width {side} /Height {side} \
                 /ColorSpace [/DeviceN [{names}] /DeviceCMYK 6 0 R] /BitsPerComponent 8 {FLATE}"
            ),
            &deflate(&[128; 1 << 10], side * side * inks),
        );
        pdf(page, b"/X Do", &[image, function])
    };
    let head = |inks: usize| {
        format!(
            "/BitsPerSample 8 /Range [0 1 0 1 0 1 0 1] /Domain [{}] /Size [{}]",
            "0 1 ".repeat(inks),
            "2 ".repeat(inks)
        )
    };
    let samples = |inks: usize| {
        let dict = format!("/FunctionType 0 {} {FLATE}", head(inks));
        stream(&dict, &deflate(&[0; 64], 64))
    };
    let program = format!("{{{}}}", "dup pop ".repeat(128));
    let program = stream(&format!("/FunctionType 4 {}", head(4)), program.as_bytes());
    read(figure(4, 1500, samples(4)), "sampled.pdf");
    read(figure(4, 1500, program), "program.pdf");
    wears(figure(32, 1, samples(32)), "inks.pdf");
}

/// A colour profile of 500 KB chosen 6,000 times: it is decoded once, and
/// looking it up again reads little.
#[test]
fn a_profile_chosen_often() {
    let page = "/Resources << /ColorSpace << /C [/ICCBased 5 0 R] >> >>";
    let profile = stream("/N 4 /Alternate /DeviceCMYK", &vec![0; 500_000]);
    let content = "/C cs 0 0 0 1 scn 0 0 1 1 re f ".repeat(100);
    read(pdf(page, content.as_bytes(), &[profile]), "profile.pdf");
    let mark = "/Resources << /Properties << /P 5 0 R >> >>";
    let content = "/OC /P BDC EMC ".repeat(6_000);
    let data = stream("", &vec![0; 500_000]);
    read(pdf(mark, content.as_bytes(), &[data]), "stream.pdf");
}

/// Harmless figures that are slightly broken: a stream whose length says
/// far more than it has, drawn 500 times, and a table that is missing from a
/// file with a long run of zeros.
#[test]
fn broken_figures_are_still_read() {
    let resources = "/Resources << /XObject << /X 5 0 R >> >>";
    let form = b"<< /Type /XObject /Subtype /Form /BBox [0 0 9 9] /Length 5000000 >>\n\
                 stream\n0 0 1 1 re f\nendstream"
        .to_vec();
    let rest = stream("", &vec![b'x'; 6_000_000]);
    let content = "/X Do ".repeat(500);
    read(
        pdf(resources, content.as_bytes(), &[form, rest]),
        "length.pdf",
    );
    let mut file = pdf("", b"0 0 9 9 re f", &[]);
    let table = file.windows(5).position(|w| w == b"xref\n").unwrap();
    let trailer = file.windows(7).position(|w| w == b"trailer").unwrap();
    let trailer = file.split_off(trailer);
    file.truncate(table);
    file.extend_from_slice(b"7 ");
    file.resize(file.len() + 100_000, 0);
    file.extend_from_slice(&trailer);
    read(file, "zeros.pdf");
}

/// An object stream that puts an object past any place in memory.
#[test]
fn an_object_out_of_reach() {
    // The table's types take a byte, as they mostly do, or two.
    for (width, entry) in [(1, &[2, 6, 0][..]), (2, &[0, 2, 6, 0])] {
        read(with_table_stream(width, entry), "far.pdf");
    }
}

fn with_table_stream(width: usize, entry: &[u8]) -> Vec<u8> {
    let page = "/Resources << /ExtGState << /G 5 0 R >> >>";
    let objects = stream("/Type /ObjStm /N 1 /First 9223372036854775807", b"5 1 <<>>");
    let mut file = pdf(page, b"/G gs 0 0 9 9 re f", &[b"null".to_vec(), objects]);
    // Object 5 is in the object stream 6: a table of only that, before the
    // table of the rest.
    let table = file.windows(5).position(|w| w == b"xref\n").unwrap();
    let start = file.len();
    let dict =
        format!("/Type /XRef /Size 7 /Index [5 1] /W [{width} 1 1] /Root 1 0 R /Prev {table}");
    file.extend_from_slice(b"7 0 obj\n");
    file.extend_from_slice(&stream(&dict, entry));
    file.extend_from_slice(format!("\nendobj\nstartxref\n{start}\n%%EOF\n").as_bytes());
    file
}

/// A large object read for every operator, also as something it is not.
#[test]
fn objects_read_over_and_over() {
    let page = "/Resources << /ExtGState << /G 5 0 R >> >>";
    let content = "/G gs ".repeat(500_000);
    let space = " ".repeat(10 << 20);
    for (name, object) in [
        ("dict.pdf", format!("<<{space}>>")),
        ("array.pdf", format!("[{space}]")),
        ("before.pdf", format!("{space}<<>>")),
    ] {
        wears(pdf(page, content.as_bytes(), &[object.into_bytes()]), name);
    }
    let page = "/Resources << /ColorSpace << /C 5 0 R >> /XObject << /X 5 0 R >> >>";
    let content = "/C cs ".repeat(500_000);
    for (name, object) in [
        ("string.pdf", format!("({space})")),
        ("after.pdf", format!("<<>>{space}")),
    ] {
        wears(pdf(page, content.as_bytes(), &[object.into_bytes()]), name);
    }
    let content = "/X Do ".repeat(500_000);
    let objects = [b"<<>>".to_vec(), space.clone().into_bytes()];
    wears(pdf(page, content.as_bytes(), &objects), "unended.pdf");
    let page = format!("/Resources << /Properties << /P 5 {space} >> >>");
    let content = "/OC /P BDC EMC ".repeat(500_000);
    wears(pdf(&page, content.as_bytes(), &[]), "mark.pdf");
}

/// Files without a table, whose repair read the rest of the file at every
/// object, dictionary or trailer in it.
#[test]
fn repairs_that_read_over_and_over() {
    let space = " ".repeat(10 << 20);
    let comments: String = (1..200_000).map(|i| format!("{i} 0 obj % ")).collect();
    let strings: String = (1..200_000).map(|i| format!("{i} 0 obj ( ")).collect();
    for (name, body) in [
        ("comments.pdf", comments),
        ("strings.pdf", strings),
        ("numbers.pdf", "1 % ".repeat(500_000)),
        ("types.pdf", "<</Type/X>>\n".repeat(200_000)),
        ("streams.pdf", "<</Type/ObjStm>>\n".repeat(200_000)),
        ("probes.pdf", "<< % ".repeat(500_000)),
    ] {
        let file = format!("%PDF-1.7\n{body}\n");
        cannot_be_read(&error(file.into_bytes(), name), "PDF");
    }
    let trailers = "<</Root 1 0 R>>\n".repeat(200_000);
    for (name, root) in [
        ("roots.pdf", format!("<<{space}>>")),
        ("not.pdf", format!("{space}[]")),
    ] {
        let file = format!("%PDF-1.7\n1 0 obj\n{root}\nendobj\n{trailers}");
        cannot_be_read(&error(file.into_bytes(), name), "PDF");
    }
}

/// Meshes of many colour components, and of rows of no vertices, which had
/// no end.
#[test]
fn meshes_that_expand() {
    let page = "/Resources << /Shading << /S 5 0 R >> >>";
    let mesh = |per_row: usize, components: usize, size: usize| {
        let dict = format!(
            "/ShadingType 5 /ColorSpace /DeviceGray /BitsPerCoordinate 1 /BitsPerComponent 1 \
             /VerticesPerRow {per_row} /Decode [0 1 0 1 {}] {FLATE}",
            "0 1 ".repeat(components)
        );
        pdf(
            page,
            b"/S sh",
            &[stream(&dict, &deflate(&[0; 1 << 10], size))],
        )
    };
    read(mesh(2, 1, 1 << 10), "small.pdf");
    read(mesh(0, 1, 1 << 10), "endless.pdf");
    wears(mesh(2, 1000, 200 << 20), "components.pdf");
}

/// The gradient of the tests below, from the left of the page to its right.
const GRADIENT: &str = "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function \
                        << /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [1 0 0] /N 1 >> >>";

/// A gradient that fills far more than the page (#1809): the raster made of
/// it took four bytes for each unit of the area, however it was filled.
#[test]
fn gradients_that_fill_too_much() {
    let too_large = |bytes: Vec<u8>, name: &str| {
        let message = error(bytes, name);
        cannot_be_read(&message, "PDF");
        assert!(message.contains("a gradient in it fills"), "{message}");
    };
    too_large(SHADING_TEXTURE.to_vec(), "fill.pdf");
    let page = format!(
        "/Resources << /Pattern << /P << /PatternType 2 /Shading {GRADIENT} >> >> \
         /XObject << /I 5 0 R >> /Font << /T 6 0 R >> >>"
    );
    let mask = stream(
        "/Type /XObject /Subtype /Image /Width 1 /Height 1 /ImageMask true /BitsPerComponent 1",
        &[0],
    );
    // A font whose one glyph fills a square in the colour of its text.
    let font = b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] /FontMatrix [1 0 0 1 0 0] \
                 /CharProcs << /a 7 0 R >> /Encoding << /Differences [97 /a] >> /FirstChar 97 \
                 /LastChar 97 /Widths [1] >>";
    let glyph = stream("", b"1 0 0 0 1 1 d1 0 0 1 1 re f");
    let rest = [mask, font.to_vec(), glyph];
    let file = |content: &str| pdf(&page, content.as_bytes(), &rest);
    for (name, content) in [
        (
            "stroke.pdf",
            "/Pattern CS /P SCN 100000 w 0 0 m 100000 100000 l S",
        ),
        (
            "mask.pdf",
            "/Pattern cs /P scn 100000 0 0 100000 0 0 cm /I Do",
        ),
        ("glyph.pdf", "/Pattern cs /P scn BT /T 100000 Tf (a) Tj ET"),
    ] {
        too_large(file(content), name);
    }
    read(
        file(
            "/Pattern cs /P scn 0 0 200 200 re f /Pattern CS /P SCN 0 0 m 100 100 l S \
             BT /T 50 Tf (a) Tj ET 100 0 0 100 0 0 cm /I Do",
        ),
        "small.pdf",
    );
}

/// Meshes whose triangles cover more points than the page has: one large
/// triangle, and many over each other (#1809).
#[test]
fn meshes_that_cover_too_much() {
    wears(MESH_TRIANGLE.to_vec(), "large.pdf");
    let page = "/Resources << /Shading << /S 5 0 R >> >>";
    let mesh = |side: u32, triangles: usize| {
        let dict = format!(
            "/ShadingType 4 /ColorSpace /DeviceGray /BitsPerCoordinate 8 /BitsPerComponent 8 \
             /BitsPerFlag 8 /Decode [0 {side} 0 {side} 0 1] {FLATE}"
        );
        // A flag, a point and a colour for each corner.
        let triangle = [0, 0, 0, 0, 0, 255, 0, 128, 0, 0, 255, 255];
        let data = deflate(&triangle, triangle.len() * triangles);
        pdf(page, b"/S sh", &[stream(&dict, &data)])
    };
    read(mesh(100, 2), "small.pdf");
    wears(mesh(100, 1_000_000), "many.pdf");
    // Colours of a thousand components take as much longer.
    let components = "0 1 ".repeat(1_000);
    let dict = format!(
        "/ShadingType 5 /ColorSpace /DeviceGray /BitsPerCoordinate 1 /BitsPerComponent 1 \
         /VerticesPerRow 2 /Decode [0 100 0 100 {components}] {FLATE}"
    );
    // Two rows of two corners of the square, each two bits before its
    // colours, in bytes of its own.
    let mut row = vec![0; 126 * 4];
    for (corner, bits) in [0b0000_0000, 0b1000_0000, 0b0100_0000, 0b1100_0000]
        .into_iter()
        .enumerate()
    {
        row[126 * corner] = bits;
    }
    let data = deflate(&row, row.len() * 5_000);
    let file = pdf(page, b"/S sh", &[stream(&dict, &data)]);
    wears(file, "components.pdf");
}

/// Width tables that name every character there could be (#1809).
#[test]
fn width_tables_that_expand() {
    wears(WIDTH_TABLE.to_vec(), "table.pdf");
    let vertical = WIDTH_TABLE
        .to_vec()
        .replace_first(b"/Identity-H", b"/Identity-V")
        .replace_first(b"/W [0 4294967295 500]", b"/W2[0 99999999 1 2 3]");
    wears(vertical, "vertical.pdf");
    let ordinary = WIDTH_TABLE.to_vec().replace_first(b"4294967295", b"65535");
    read(ordinary, "ordinary.pdf");
    // Only the widths of the 256 codes a simple font has are kept.
    let font = "/Resources << /Font << /F << /Type /Font /Subtype /Type3 /FontBBox [0 0 1 1] \
                /FontMatrix [1 0 0 1 0 0] /CharProcs << >> /Encoding << /Differences [] >> \
                /FirstChar 4000000000 /LastChar 4000000001 /Widths [1 1] >> >> >>";
    read(pdf(font, b"BT /F 10 Tf (a) Tj ET", &[]), "first.pdf");
}

/// Inline images that could end in many places: each `EI` searched the rest
/// of the stream again (#1809), and images that follow each other were read
/// ever deeper, until the stack overflowed.
#[test]
fn inline_images_that_could_end_anywhere() {
    read(INLINE_IMAGE_ENDS.to_vec(), "ends.pdf");
    wears(INLINE_IMAGES_NESTED.to_vec(), "nested.pdf");
    let image = "q BI /W 1 /H 1 /CS /G /BPC 8 ID ";
    let after = |rest: String| pdf("", format!("{image}{rest}").as_bytes(), &[]);
    // Content after each `EI`, and binary data at the very end.
    let mut content = image.as_bytes().to_vec();
    content.extend(format!("EI {}", "0 g ".repeat(21)).repeat(20_000).bytes());
    content.extend(b"\xff EI ");
    read(pdf("", &content, &[]), "binary.pdf");
    read(
        pdf("", "BI ID ".repeat(300_000).as_bytes(), &[]),
        "none.pdf",
    );
    // Operands and dictionaries that do not end.
    wears(after("EI ( ".repeat(100_000)), "strings.pdf");
    wears(
        after(format!("x EI {} EI", "BI /A ".repeat(200_000))),
        "dictionaries.pdf",
    );
    read(
        pdf("", format!("{image}\0 EI Q ").repeat(1_000).as_bytes(), &[]),
        "ordinary.pdf",
    );
}

/// A figure is embedded, in a document that need not be PDF/UA, within the
/// same limits: the hostile files are not read, or embedded as they are.
#[test]
fn hostile_figures_are_embedded_within_limits() {
    for (bytes, fails) in [
        (FLATE_BOMB, true),
        (DEEP_FUNCTIONS, false),
        (DEEP_COLOUR_SPACES, false),
        (SHADING_TEXTURE, true),
        (MESH_TRIANGLE, true),
        (WIDTH_TABLE, true),
        (INLINE_IMAGE_ENDS, false),
        (INLINE_IMAGES_NESTED, true),
    ] {
        let mut world = world(bytes.to_vec(), "figure.pdf");
        world
            .set_source("main.fol", "#image(\"figure.pdf\", alt: \"x\")\n")
            .unwrap();
        let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
        let errors = compiled
            .diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error);
        assert_eq!(errors, fails, "{:#?}", compiled.diagnostics);
    }
}

trait ReplaceFirst {
    fn replace_first(self, from: &[u8], to: &[u8]) -> Self;
}

impl ReplaceFirst for Vec<u8> {
    /// Replaces the first `from` with `to`, padded or cut to its length, so
    /// that the offsets of a cross-reference table stay right.
    fn replace_first(mut self, from: &[u8], to: &[u8]) -> Self {
        let at = self
            .windows(from.len())
            .position(|window| window == from)
            .expect("the bytes to replace");
        let mut to = to.to_vec();
        to.resize(from.len(), b' ');
        self[at..at + from.len()].copy_from_slice(&to);
        self
    }
}

const WIDE_FILTER: &[u8] = include_bytes!("../../../folio-core/tests/untrusted/wide-filter.svg");

/// An SVG drawing of 100 × 100 with `defs` and `body`.
fn svg(defs: &str, body: &str) -> Vec<u8> {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs>{defs}</defs>{body}</svg>"#
    )
    .into_bytes()
}

/// A drawing whose filter, over all of it, is `primitives`.
fn filtered(primitives: &str) -> Vec<u8> {
    svg(
        &format!(
            r#"<filter id="f" filterUnits="userSpaceOnUse" x="0" y="0" width="100" height="100">{primitives}</filter>"#
        ),
        r#"<path d="M9 9h80v80H9z" filter="url(#f)"/>"#,
    )
}

/// The error of a drawing whose filters take too much work.
fn overworks(bytes: Vec<u8>) {
    let message = error(bytes, "filters.svg");
    cannot_be_read(&message, "SVG");
    assert!(message.contains("more work to draw"), "{message}");
}

/// A blur and a spread of a region ten times as wide as the drawing
/// (#377), and a spread whose radius grows with the pixels it is drawn at:
/// drawn, with fewer pixels.
#[test]
fn a_filter_over_a_wide_region_is_drawn() {
    read(WIDE_FILTER.to_vec(), "wide.svg");
    for (from, size) in [("-450", "1000"), ("-49950", "100000")] {
        let wider = String::from_utf8(WIDE_FILTER.to_vec()).unwrap();
        let wider = wider
            .replace(r#"x="-450" y="20""#, &format!(r#"x="{from}" y="{from}""#))
            .replace(
                r#"width="1000" height="50""#,
                &format!(r#"width="{size}" height="{size}""#),
            );
        assert!(wider.matches(size).count() == 2);
        read(wider.into_bytes(), "wider.svg");
    }
    read(filtered(r#"<feMorphology radius="45"/>"#), "spread.svg");
}

/// Filters of many primitives, which each kept a layer of 100 MB, and of
/// primitives that take long for each pixel (#377).
#[test]
fn filters_of_much_work() {
    overworks(filtered(
        &r#"<feGaussianBlur stdDeviation="9"/>"#.repeat(1000),
    ));
    let kernel = "1 ".repeat(101 * 101);
    overworks(filtered(&format!(
        r#"<feConvolveMatrix order="101" kernelMatrix="{kernel}"/>"#
    )));
}

/// Filters on text, which the core reads without fonts: the PDF writer
/// refuses them, in `check` too.
#[test]
fn filters_of_much_work_on_text() {
    let blurs = r#"<feGaussianBlur stdDeviation="9"/>"#.repeat(1000);
    let drawing = svg(
        &format!(r#"<filter id="f" x="-9" y="-9" width="20" height="20">{blurs}</filter>"#),
        r##"<text y="50" font-size="50" font-family="Source Sans 3" filter="url(#f)">x</text>"##,
    );
    overworks(drawing.clone());
    // In a drawing that has no text but in the drawing it holds, beside one
    // that has.
    let nested = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><image width="100" height="100" href="data:image/svg+xml;base64,{}"/></svg>"#,
        base64(&drawing)
    );
    let mut both = world(nested.into_bytes(), "nested.svg");
    let text = r#"<text y="50" font-family="Source Sans 3">x</text>"#;
    both.set_file("text.svg", svg("", text)).unwrap();
    both.set_source(
        "main.fol",
        "#image(\"nested.svg\", alt: \"x\")\n\n#image(\"text.svg\", alt: \"x\")\n",
    )
    .unwrap();
    let checked = folio::check(&both, Target::Pdf, None).unwrap();
    assert!(
        checked
            .diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error && d.message.contains("more work to draw")),
        "{:#?}",
        checked.diagnostics
    );
    for target in [Target::Live, Target::Docx, Target::Pptx] {
        let world = world(drawing.clone(), "filters.svg");
        let checked = folio::check(&world, target, None).unwrap();
        assert!(
            checked
                .diagnostics
                .iter()
                .any(|d| d.severity == Severity::Error && d.message.contains("more work to draw")),
            "{target:?}: {:#?}",
            checked.diagnostics
        );
    }
}

/// Primitives that took long for each pixel, however few (#377): four
/// billion octaves of noise, also at frequencies past the range of an
/// integer, and a kernel much wider than the image it wraps around.
#[test]
fn filters_that_took_long_for_each_pixel() {
    for frequency in ["0.1", "1e30"] {
        for stitch in ["", r#"stitchTiles="stitch""#] {
            let noise = format!(
                r#"<feTurbulence baseFrequency="{frequency}" numOctaves="4000000000" {stitch}/>"#
            );
            read(filtered(&noise), "noise.svg");
        }
    }
    for odd in [
        r#"<feFlood x="3e9" y="0" width="1000" height="20"/>"#,
        r#"<feFlood x="-3e9" y="-3e9" width="6e9" height="6e9"/><feTile/>"#,
        r#"<feOffset dx="3e9" dy="-3e9"/>"#,
        r#"<feDropShadow dx="3e9" stdDeviation="3e9"/>"#,
        r#"<feTurbulence baseFrequency="0.1" seed="-1e10"/>"#,
        r#"<feMorphology radius="3e9"/>"#,
        r#"<feGaussianBlur stdDeviation="3e9"/>"#,
    ] {
        read(filtered(odd), "odd.svg");
    }
    let kernel = "1 ".repeat(100_000);
    let wrap = format!(
        r#"<feConvolveMatrix order="100000 1" targetX="99999" edgeMode="wrap" kernelMatrix="{kernel}"/>"#
    );
    read(
        svg(
            &format!(
                r#"<filter id="f" filterUnits="userSpaceOnUse" x="50" y="50" width="0.1" height="0.1">{wrap}</filter>"#
            ),
            r##"<path d="M9 9h80v80H9z" filter="url(#f)"/>"##,
        ),
        "wrap.svg",
    );
}

/// Layers inside a filter: groups with an opacity, masks and clip paths,
/// each as large as the drawing (#377).
#[test]
fn layers_inside_a_filter_count() {
    let shape = r#"<path d="M0 0h99v99H0z"/>"#;
    let defs = format!(
        r#"<filter id="f"><feOffset dx="1"/></filter><mask id="m">{shape}</mask><clipPath id="c">{shape}</clipPath>"#
    );
    for layer in [
        r#"opacity="0.5""#,
        r##"mask="url(#m)""##,
        r##"clip-path="url(#c)""##,
    ] {
        let group = format!("<g {layer}>{shape}</g>").repeat(2000);
        overworks(svg(&defs, &format!(r##"<g filter="url(#f)">{group}</g>"##)));
    }
}

/// Masks, patterns and clip paths that each draw the next twice: 21 deep, millions of
/// shapes from a few kilobytes, refused, and 18 deep, drawn (#377), and 40
/// deep, refused as quickly (#1814).
#[test]
fn masks_and_patterns_that_double() {
    let doubled = |part: &str, by: &str, depth: usize| {
        let mut defs = String::new();
        for i in 0..depth {
            let next = format!(r##"<path d="M0 0h50v50H0z" {by}="url(#p{})"/>"##, i + 1);
            defs.push_str(&format!(r#"<{part} id="p{i}""#));
            if part == "mask" {
                defs.push_str(r#" maskUnits="userSpaceOnUse" width="60" height="60""#);
            } else {
                defs.push_str(r#" width="60" height="60" patternUnits="userSpaceOnUse""#);
            }
            defs.push_str(&format!(">{next}{next}</{part}>"));
        }
        defs.push_str(&format!(
            r#"<{part} id="p{depth}" width="60" height="60"><path d="M0 0h50v50H0z"/></{part}>"#
        ));
        svg(
            &defs,
            &format!(r##"<path d="M0 0h50v50H0z" {by}="url(#p0)"/>"##),
        )
    };
    for (part, by) in [
        ("mask", "mask"),
        ("pattern", "fill"),
        ("clipPath", "clip-path"),
    ] {
        overworks(doubled(part, by, 21));
        overworks(doubled(part, by, 40));
        read(doubled(part, by, 18), "doubled.svg");
    }
    // A long path, drawn by a pattern of many shapes.
    let long = format!(
        r#"<pattern id="p" patternUnits="userSpaceOnUse" width="9" height="9"><path d="M0 0{}"/></pattern>"#,
        "l1 1l1 0".repeat(50_000)
    );
    overworks(svg(
        &long,
        &r##"<path d="M0 0h9v9H0z" fill="url(#p)"/>"##.repeat(10_000),
    ));
}

/// Reads a drawing as the core does, without writing it.
fn read_quickly(bytes: Vec<u8>) {
    let start = Instant::now();
    folio_core::image::read_image(bytes.into()).unwrap();
    assert!(start.elapsed() < BOUND, "it took {:?}", start.elapsed());
}

/// Drawings that people make: 200 boxes with shadows, a map of hatched
/// shapes, and a figure whose
/// every shape goes through one filter of ten primitives.
#[test]
fn filters_of_ordinary_drawings_are_drawn() {
    let boxes: String = (0..200)
        .map(|i| {
            let (x, y) = (i % 10 * 10, i / 10 * 5);
            format!(r##"<path d="M{x} {y}h8v4h-8z" filter="url(#s)"/>"##)
        })
        .collect();
    let shadow = r##"<filter id="s"><feGaussianBlur in="SourceAlpha" stdDeviation="0.5"/><feOffset dx="0.5" dy="0.5"/><feMerge><feMergeNode/><feMergeNode in="SourceGraphic"/></feMerge></filter>"##;
    read(svg(shadow, &boxes), "boxes.svg");
    // Many shapes filled by one pattern of many, without a filter.
    let hatch = format!(
        r#"<pattern id="h" patternUnits="userSpaceOnUse" width="9" height="9">{}</pattern>"#,
        r#"<path d="M0 0l9 9l1 0z"/>"#.repeat(1000)
    );
    let hatched = r##"<path d="M0 0h9v9H0z" fill="url(#h)"/>"##.repeat(9000);
    read_quickly(svg(&hatch, &hatched));
    read(
        filtered(&r#"<feGaussianBlur stdDeviation="1"/><feOffset dx="0"/>"#.repeat(5)),
        "ten.svg",
    );
}

/// Asserts that a drawing is refused as its parts use each other too often
/// or too deeply.
#[track_caller]
fn entangled(bytes: Vec<u8>) {
    let message = error(bytes, "entangled.svg");
    assert!(
        message.contains("use each other too often or too deeply"),
        "{message}"
    );
}

/// Masks, patterns, clip paths and filters that are converted again for each
/// shape that uses them, and markers drawn at each point, as deep or as many
/// as take no end (#1814).
#[test]
fn parts_converted_again_and_again() {
    const SQUARE: &str = "M0 0h50v50H0z";
    // Each part uses the next twice.
    let deep = |part: &dyn Fn(usize, String) -> String, by: &str| {
        let shapes = |i: usize| {
            let by = by.replace('#', &format!("#p{i}"));
            format!(r#"<path d="{SQUARE}" stroke="red" {by}/>"#).repeat(2)
        };
        let last = part(40, format!(r#"<path d="{SQUARE}"/>"#));
        let defs: String = (0..40).map(|i| part(i, shapes(i + 1))).collect();
        svg(&(defs + &last), &shapes(0))
    };
    let clip = |i, inner| {
        format!(r#"<clipPath id="p{i}" clipPathUnits="objectBoundingBox">{inner}</clipPath>"#)
    };
    entangled(deep(&clip, r#"clip-path="url(#)""#));
    let mask = |i, inner| format!(r#"<mask id="p{i}">{inner}</mask>"#);
    entangled(deep(&mask, r#"mask="url(#)""#));
    read_quickly(include_bytes!("../../../folio-core/tests/untrusted/masks-nested.svg").to_vec());
    let pattern =
        |i, inner| format!(r#"<pattern id="p{i}" width="1" height="1">{inner}</pattern>"#);
    entangled(deep(&pattern, r#"fill="url(#)""#));
    let marker = |i, inner| format!(r#"<marker id="p{i}">{inner}</marker>"#);
    entangled(deep(&marker, r#"marker-start="url(#)""#));
    let filter = |i, inner| {
        format!(r##"<g id="g{i}">{inner}</g><filter id="p{i}"><feImage href="#g{i}"/></filter>"##)
    };
    entangled(deep(&filter, r#"filter="url(#)""#));

    // Many shapes that each use one of many.
    let shapes = format!(r#"<path d="{SQUARE}"/>"#).repeat(5000);
    for (part, by) in [
        (format!(r#"<mask id="p">{shapes}</mask>"#), "mask"),
        (
            format!(r#"<pattern id="p" width="1" height="1">{shapes}</pattern>"#),
            "fill",
        ),
        (
            format!(r#"<filter id="p">{}</filter>"#, "<feFlood/>".repeat(5000)),
            "filter",
        ),
    ] {
        let users = format!(r##"<path d="{SQUARE}" {by}="url(#p)"/>"##).repeat(5000);
        entangled(svg(&part, &users));
    }

    // A drawing in a mask counts with the one it is in.
    let inner = base64(&svg("", &format!(r#"<path d="{SQUARE}"/>"#).repeat(2000)));
    let mask = format!(
        r#"<mask id="p"><image width="9" height="9" href="data:image/svg+xml;base64,{inner}"/></mask>"#
    );
    let users = format!(r##"<path d="{SQUARE}" mask="url(#p)"/>"##).repeat(5000);
    entangled(svg(&mask, &users));
}

/// A pattern of text copied for each shape it fills, which only a build that
/// sets the text finds too large (#1814).
#[test]
fn text_copied_by_patterns() {
    let spans: String = (0..20)
        .map(|i| format!(r##"<tspan fill="#0000{i:02}">a</tspan>"##))
        .collect();
    let text = format!(r#"<text y="9" font-size="9">{spans}</text>"#).repeat(200);
    let users = r##"<path d="M0 0h9v9H0z" fill="url(#p)"/>"##.repeat(400);
    entangled(svg(
        &format!(r#"<pattern id="p" width="1" height="1">{text}</pattern>"#),
        &users,
    ));
}

/// Parts that use each other in a circle, and chains of them so long that
/// following them overflowed the stack (#1814).
#[test]
fn parts_that_use_each_other_in_a_circle() {
    entangled(include_bytes!("../../../folio-core/tests/untrusted/patterns-cycle.svg").to_vec());
    entangled(include_bytes!("../../../folio-core/tests/untrusted/links-cycle.svg").to_vec());

    const SHAPE: &str = "<path d=\"M0 0h50v50H0z\"";
    for (part, by) in [
        ("mask", "mask"),
        ("clipPath", "clip-path"),
        ("mask", "clip-path"),
    ] {
        let user = format!(r##"{SHAPE} {by}="url(#p0)"/>"##);
        let parts = |count: usize, next: &dyn Fn(usize) -> usize, on_part: bool| -> String {
            (0..count)
                .map(|i| {
                    let link = format!(r##"{by}="url(#p{})""##, next(i));
                    if on_part {
                        format!(r#"<{part} id="p{i}" {link}>{SHAPE}/></{part}>"#)
                    } else {
                        format!(r#"<{part} id="p{i}">{SHAPE} {link}/></{part}>"#)
                    }
                })
                .collect()
        };
        if part == "mask" && by == "clip-path" {
            // No clip path by that name: the drawing is read.
            read(svg(&parts(3, &|i| (i + 1) % 3, false), &user), "none.svg");
            continue;
        }
        for on_part in [false, true] {
            entangled(svg(&parts(3, &|i| (i + 1) % 3, on_part), &user));
            entangled(svg(&parts(20_000, &|i| i + 1, on_part), &user));
        }
    }
    // A pattern inside a group that it fills.
    entangled(svg(
        "",
        &format!(
            r##"<g fill="url(#p)"><pattern id="p" width="1" height="1">{SHAPE}/></pattern>{SHAPE}/></g>"##
        ),
    ));
}

/// Drawings that people make: many shapes that share a mask, a pattern and a
/// gradient sized by each, and parts that use each other a few levels deep.
#[test]
fn parts_of_ordinary_drawings_are_read() {
    let shape = r#"<path d="M0 0h9v9H0z"/>"#;
    let defs = format!(
        r##"<mask id="m">{}</mask><pattern id="p" width="1" height="1">{}</pattern><linearGradient id="g"><stop/><stop offset="1" stop-color="red"/></linearGradient>"##,
        shape.repeat(20),
        shape.repeat(20)
    );
    let users = r##"<path d="M0 0h9v9H0z" mask="url(#m)" fill="url(#p)" stroke="url(#g)"/>"##;
    read_quickly(svg(&defs, &users.repeat(10_000)));

    let chain: String = (0..40)
        .map(|i| {
            format!(
                r##"<mask id="m{i}" mask="url(#m{})">{shape}</mask>"##,
                i + 1
            )
        })
        .collect();
    let user = r##"<path d="M0 0h9v9H0z" mask="url(#m0)"/>"##;
    read_quickly(svg(
        &format!(r#"{chain}<mask id="m40">{shape}</mask>"#),
        user,
    ));
}

/// Work that no element converted stands for: children left out, markers
/// that draw nothing, circles found one by one, long values that each shape
/// inherits or each search reads again (#1814).
#[test]
fn parts_that_draw_nothing_count() {
    const SHAPE: &str = r#"<path d="M0 0h9v9H0z"/>"#;
    let left_out = "<stop/>".repeat(60_000);
    for (part, by) in [
        (format!(r#"<mask id="p">{left_out}</mask>"#), "mask"),
        (
            format!(r#"<clipPath id="p" clipPathUnits="objectBoundingBox">{left_out}</clipPath>"#),
            "clip-path",
        ),
        (
            format!(
                r#"<mask id="p"><switch>{}</switch></mask>"#,
                r#"<g requiredExtensions="a"/>"#.repeat(60_000)
            ),
            "mask",
        ),
    ] {
        let users = format!(r##"<path d="M0 0h9v9H0z" {by}="url(#p)"/>"##).repeat(20_000);
        entangled(svg(&part, &users));
    }

    let circles: String = (0..5000)
        .map(|i| format!(r##"<clipPath id="c{i}"><g clip-path="url(#c{i})"/></clipPath>"##))
        .collect();
    entangled(svg(&("<g/>".repeat(60_000) + &circles), ""));

    let filter = format!(
        r#"<filter id="p">{}</filter>"#,
        r##"<feImage href="#r"/>"##.repeat(5000)
    );
    let rect = format!(
        r#"<rect id="r" width="9" height="9" filter="{}"/>"#,
        "url(#a) ".repeat(20_000)
    );
    entangled(svg(&filter, &rect));

    let dashes = "1 ".repeat(100_000);
    entangled(svg(
        "",
        &format!(
            r#"<g stroke="red" stroke-dasharray="{dashes}">{}</g>"#,
            SHAPE.repeat(2000)
        ),
    ));
    let families = "a,".repeat(100_000);
    entangled(svg(
        "",
        &format!(
            r#"<g font-family="{families}b">{}</g>"#,
            "<text>a</text>".repeat(2000)
        ),
    ));
}

/// Style sheets whose reading took time that grew with the square of their
/// length, or memory that did, are read, and rules that take no end to match
/// are refused (#1846).
#[test]
fn style_sheets_of_any_length() {
    const SHAPE: &str = r#"<path d="M0 0h9v9H0z"/>"#;
    let styled = |css: &str, body: &str| svg("", &format!("<style>{css}</style>{body}"));
    read_quickly(include_bytes!("../../../folio-core/tests/untrusted/style-numbers.svg").to_vec());
    let numbers = "1 ".repeat(500_000);
    read_quickly(styled(&format!("*{{stroke-dasharray:{numbers}}}"), SHAPE));
    read_quickly(svg(
        "",
        &format!(r#"<path d="M0 0h9" stroke="red" style="stroke-dasharray:{numbers}"/>"#),
    ));
    read_quickly(styled(&"a{x:}".repeat(100_000), SHAPE));
    // Each selector had a copy of the declarations.
    let (selectors, declarations) = ("a,".repeat(100_000), "x:y;".repeat(100_000));
    read_quickly(styled(&format!("{selectors}b{{{declarations}}}"), SHAPE));

    // Comments in a selector.
    let comments = "/**/".repeat(100_000);
    let spaced = "/**/ ".repeat(100_000);
    read_quickly(styled(
        &format!("a{comments}{{x:y}} a>{spaced}b{{x:y}} a {spaced}b{{x:y}}"),
        SHAPE,
    ));

    // Declarations for each of many selectors that match.
    let (selectors, declarations) = ("*,".repeat(10_000), "x:y;".repeat(10_000));
    entangled(styled(
        &format!("{selectors}*{{{declarations}}}"),
        &SHAPE.repeat(10_000),
    ));
    // Sheets that sort one long selector again.
    entangled(svg(
        "",
        &format!(
            "<style>{}{{x:y}} b{{x:y}}</style>{}",
            "a ".repeat(100_000),
            "<style>x</style>".repeat(50_000)
        ),
    ));
    // Classes of a long list, and one class of an element tried again.
    entangled(styled(
        &format!("{}b{{x:y}}", ".z,".repeat(16_000)),
        &format!(
            r#"<path class="{}a" d="M0 0h9v9H0z"/>"#,
            " ".repeat(1 << 20)
        ),
    ));
    entangled(styled(
        &format!("*{}{{x:y}}", ":first-child".repeat(20_000)),
        &"<g><g/></g>".repeat(20_000),
    ));
    // More selectors than memory: 5 MB here, any size compressed.
    entangled(styled(&format!("{}b{{x:y}}", "a,".repeat(5 << 20)), SHAPE));
    // Each group may be any of the selector's.
    let groups = format!("{}{SHAPE}{}", "<g>".repeat(900), "</g>".repeat(900));
    entangled(styled(
        &format!("x {}path{{fill:red}}", "g ".repeat(12)),
        &groups,
    ));
    // As deep on the stack as there are siblings.
    entangled(styled(
        &format!("*{}{{fill:red}}", "+*".repeat(50_000)),
        &SHAPE.repeat(51_000),
    ));
    entangled(styled(&"a b{x:y}".repeat(50_000), &SHAPE.repeat(50_000)));
}

/// Compressed drawings nested in each other: a few are read, and many are
/// refused before they overflow the stack (#1814).
#[test]
fn drawings_nested_in_each_other() {
    use std::io::Write as _;

    let nested = |levels: usize| {
        let mut drawing = svg("", r#"<path d="M0 0h9v9H0z"/>"#);
        for _ in 0..levels {
            let mut encoder =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            encoder.write_all(&drawing).unwrap();
            let inner = base64(&encoder.finish().unwrap());
            drawing = svg(
                "",
                &format!(
                    r#"<image width="9" height="9" href="data:image/svg+xml;base64,{inner}"/>"#
                ),
            );
        }
        drawing
    };
    read_quickly(nested(5));
    read_quickly(nested(18));
    entangled(nested(300));

    // One that is cut short is left out, and the rest is drawn.
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&svg("", "")).unwrap();
    let mut cut = encoder.finish().unwrap();
    cut.truncate(cut.len() - 6);
    let cut = base64(&cut);
    read_quickly(svg(
        "",
        &format!(
            r#"<image width="9" height="9" href="data:image/svg+xml;base64,{cut}"/><path d="M0 0h9v9H0z"/>"#
        ),
    ));
}

/// A compressed drawing inside another, of 300 MB decompressed (#1814).
#[test]
fn a_compressed_drawing_that_expands() {
    use std::io::Write as _;

    let mut text = svg("", "");
    let end = text.len() - "</svg>".len();
    text.truncate(end);
    text.resize(end + (300 << 20), b' ');
    text.extend_from_slice(b"</svg>");
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(&text).unwrap();
    let bomb = base64(&encoder.finish().unwrap());
    entangled(svg(
        "",
        &format!(r#"<image width="9" height="9" href="data:image/svg+xml;base64,{bomb}"/>"#),
    ));
}

/// Attributes, namespaces and entities as many as made parsing the XML take
/// time that grows with the square of the file, or more memory than the
/// machine has (#1851).
#[test]
fn attributes_and_entities_without_end() {
    /// Asserts that a drawing is refused, by its XML alone.
    #[track_caller]
    fn refused(bytes: Vec<u8>) {
        let start = Instant::now();
        let message = folio_core::image::read_image(bytes.into()).unwrap_err();
        assert!(message.contains("take too much work to read"), "{message}");
        assert!(start.elapsed() < BOUND, "it took {:?}", start.elapsed());
    }
    let attributes = |count: usize| -> String { (0..count).map(|i| format!(" a{i}=''")).collect() };
    let namespaces =
        |count: usize| -> String { (0..count).map(|i| format!(" xmlns:n{i}='u'")).collect() };
    let with_entities = |entities: &str, body: &str| -> Vec<u8> {
        let mut out = format!("<!DOCTYPE svg [{entities}]>").into_bytes();
        out.extend(svg("", body));
        out
    };

    // One element, as an error of the build, and many elements.
    let one = svg("", &format!("<g{}/>", attributes(65_000)));
    let message = error(one, "attributes.svg");
    cannot_be_read(&message, "SVG");
    assert!(message.contains("take too much work to read"), "{message}");
    refused(svg("", &format!("<g{}/>", attributes(5_000)).repeat(12)));
    // Namespaces declared, inherited and looked up.
    refused(svg("", &format!("<g{}/>", namespaces(60_000))));
    let inherited = |child: &str| {
        let children = child.repeat(10_000);
        svg("", &format!("<g{}>{children}</g>", namespaces(8_000)))
    };
    refused(inherited("<g xmlns:q='v'/>"));
    refused(inherited("<g n7999:a=''/>"));
    refused(inherited("<n7999:g/>"));
    // Long namespaces that attributes of the same name have.
    let long: String = (0..250)
        .map(|i| format!(" xmlns:n{i}='{}{i:03}'", "u".repeat(5_000)))
        .collect();
    let same: String = (0..250).map(|i| format!(" n{i}:a=''")).collect();
    let children = format!("<g{same}/>").repeat(50);
    refused(svg("", &format!("<g{long}>{children}</g>")));
    // An entity that gives 2 GB from 160 KB, as text and as an attribute, and
    // many that are searched.
    let long = format!("<!ENTITY e '{}'>", "x".repeat(100_000));
    let references = "&e;".repeat(20_000);
    refused(with_entities(&long, &format!("<text>{references}</text>")));
    refused(with_entities(&long, &format!("<g id='{references}'/>")));
    let many: String = (0..30_000).map(|i| format!("<!ENTITY e{i} ''>")).collect();
    let references = "&e29999;".repeat(10_000);
    refused(with_entities(&many, &format!("<text>{references}</text>")));

    // An element of many attributes shown again and again.
    entangled(svg(
        &format!("<g id='u'{}/>", attributes(4_000)),
        &"<use href='#u'/>".repeat(20_000),
    ));
    // As many copies of attributes as fill the memory, of a group shown by
    // `use`.
    let known = " x='' y='' rx='' ry='' cx='' cy='' r='' fx='' fy='' dx='' dy='' x1='' x2=''";
    let known = format!("{known} y1='' y2='' width='' height='' opacity='' fill='' stroke=''");
    let group = format!("<g id='u'>{}</g>", format!("<g{known}/>").repeat(1_000));
    let message =
        folio_core::image::read_image(svg(&group, &"<use href='#u'/>".repeat(900)).into())
            .unwrap_err();
    assert!(message.contains("too many attributes"), "{message}");
    // A group of what is no part of SVG, searched for each `use`.
    entangled(svg(
        &format!("<g id='u'>{}</g>", "<x/>".repeat(50_000)),
        &"<use href='#u'/>".repeat(20_000),
    ));
    // A text copied by each `tref`, or searched for.
    let text = format!("<text id='z'>{}</text>", "x".repeat(500_000));
    let references = "<tref href='#z'/>".repeat(3_000);
    entangled(svg(&text, &format!("<text>{references}</text>")));
    let uses = "<use href='#z'/>".repeat(8_000);
    entangled(svg(&text, &uses));
    let style = format!("<g id='z' style='/*{}*/'/>", "x".repeat(500_000));
    entangled(svg(&style, &uses));
    let link = format!("<g id='z'><use href='#{}'/></g>", "x".repeat(500_000));
    entangled(svg(&link, &uses));
    let long = "x".repeat(500_000);
    entangled(svg(&format!("<g id='z' {long}=''/>"), &uses));
    entangled(svg(&format!("<g id='z'><{long}/></g>"), &uses));
    // A link in what is no part of SVG, and one that is recursive.
    let link = format!("<use href='#{long}'/>");
    entangled(svg(&format!("<g id='z'><x>{link}</x></g>"), &uses));
    let recursive = format!("<g id='z'>{link}<use href='#z'/></g>");
    entangled(svg(&recursive, &uses));
    let fonts = "font:1px a;".repeat(20_000);
    entangled(svg(&format!("<g id='z' style='{fonts}'/>"), &uses));
    let references = "<tref href='#none'/>".repeat(20_000);
    entangled(svg("", &format!("<text>{references}</text>")));

    // Texts nested deeper than the stack.
    let spans = |depth: usize| {
        let (open, close) = ("<tspan>".repeat(depth), "</tspan>".repeat(depth));
        svg("", &format!("<text>{open}x{close}</text>"))
    };
    entangled(spans(100_000));
    entangled(spans(200));
    read_quickly(spans(100));
    // Values inherited from far up, by copies.
    let inherit = "<g fill='inherit' stroke='inherit' opacity='inherit'/>".repeat(1_000);
    let (open, close) = ("<g x='' y=''>".repeat(900), "</g>".repeat(900));
    entangled(svg(
        &format!("<g id='u'>{inherit}</g>"),
        &format!("{open}{}{close}", "<use href='#u'/>".repeat(300)),
    ));

    // One past a limit nested in another, which is not drawn without it.
    let uris: String = (0..66_000).map(|i| format!("<g xmlns:a='{i}'/>")).collect();
    for inner in [format!("<g{}/>", attributes(9_000)), uris] {
        let inner = base64(&svg("", &inner));
        entangled(svg(
            "",
            &format!("<image width='9' height='9' href='data:image/svg+xml;base64,{inner}'/>"),
        ));
    }
    // Drawings nested in one, each within the limit, malformed or not.
    let nested = |inner: &[u8]| {
        let inner = base64(inner);
        let image =
            format!("<image width='9' height='9' href='data:image/svg+xml;base64,{inner}'/>");
        svg("", &image.repeat(12))
    };
    let mut inner = svg("", &format!("<g{}/>", attributes(6_000)));
    entangled(nested(&inner));
    inner.truncate(inner.len() - 1);
    entangled(nested(&inner));
}

/// Drawings of ordinary attributes, namespaces and entities are read, of any
/// length (#1851).
#[test]
fn many_elements_of_ordinary_attributes() {
    let attributes: String = (0..40).map(|i| format!(" data-a{i}='{i}'")).collect();
    let path = format!("<path d='M0 0h9v9H0z'{attributes}/>");
    read_quickly(svg("", &path.repeat(5_000)));

    // A long text, and empty ones after it.
    let empty = "<tspan xml:space='default'> </tspan>".repeat(5_000);
    let spaces = " ".repeat(200_000);
    read_quickly(svg(
        "",
        &format!("<text xml:space='preserve'>{spaces}x {empty}</text>"),
    ));

    // As some drawing programs write them: a namespace in an entity each.
    let entities: String = (0..12)
        .map(|i| format!("<!ENTITY ns_{i} 'http://ns.example.com/{i}/'>"))
        .collect();
    let namespaces: String = (0..12).map(|i| format!(" xmlns:n{i}='&ns_{i};'")).collect();
    let path = "<path d='M0 0h9v9H0z' n11:a='1' n10:a='2' xmlns:x='y'/>";
    let mut drawing = format!("<!DOCTYPE svg [{entities}]>").into_bytes();
    let body = format!("<g{namespaces}>{}</g>", path.repeat(20_000));
    drawing.extend(svg("", &body));
    read_quickly(drawing);
}

/// Texts along one long path, which each of them reads again, are refused
/// when they are too many (#1865).
#[test]
fn texts_along_one_long_path() {
    let along = "l9 9l9-9".repeat(25_000);
    entangled(svg(
        &format!("<path id='p' d='M0 0{along}'/>"),
        &"<text><textPath href='#p'>a</textPath></text>".repeat(5_000),
    ));
}
