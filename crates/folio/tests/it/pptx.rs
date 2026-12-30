//! PPTX builds (SPEC §11.3): a build of the `pptx` target writes a
//! presentation of its slides on a master made from the stylesheets'
//! `slide-master`, with a layout for each `slide-layout`; titles, body
//! text, pictures and notes go into placeholders and carry only what
//! differs from the master, so the deck restyles from it.

use std::io::{Cursor, Read};

use crate::pptx_layouts::with_layout_frames;
use folio::{Name, Target, World};

use super::support::{self, part};

const MASTER: &str = r#"
slide-master "Lesson" {
  slide-size: 4:3;
  background: #f4f1ea;
  title { font: "Source Sans 3"; font-size: 32pt; color: #1f5fa8; }
  body  { font-size: 20pt; }
}
slide-layout "Title and Content" { title: area(5%, 5%, 90%, 15%); body: area(5%, 22%, 90%, 70%); }
slide-layout "Title Only" { title: area(5%, 5%, 90%, 15%); }
heading[level=2] { slide-role: title; }
sidenote         { slide-role: notes; }
"#;

/// `text` with each run of blocks that starts at a level-2 heading at the
/// start of a line, up to the next such heading, a level-1 heading or a
/// `#slide`, written as a `#slide` (D-1014-1): the tests write most slides
/// as level-2 sections.
fn explicit(text: &str) -> String {
    let mut out = String::new();
    let mut open = false;
    for line in text.split_inclusive('\n') {
        let starts = line.starts_with("== ");
        let ends = starts || line.starts_with("= ") || line.starts_with("#slide");
        if open && ends {
            out.push_str("]\n\n");
            open = false;
        }
        if starts {
            out.push_str("#slide[\n");
            open = true;
        }
        out.push_str(line);
    }
    if open {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("]\n");
    }
    out
}

fn world(styles: &str, text: &str) -> World {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.slides]\ntargets = [\"pptx\"]\n\n\
                    [components]\nunits = {}\ninputs = {}\nmulticol = {}\n\"@school/clock\" = { path = \"clock\" }\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    super::clock::add(&mut world);
    world
        .set_source(
            "styles/main.fsty",
            &format!("doc {{ font: \"Source Serif 4\"; font-size: 11pt; }}\n{styles}"),
        )
        .unwrap();
    world.set_source("main.fol", &explicit(text)).unwrap();
    world
}

/// The compiled file's parts, by name, and the build's diagnostics.
fn compile(world: &World) -> (Vec<(String, String)>, Vec<String>) {
    let variant = Name::new("slides").unwrap();
    let compiled = folio::compile(world, Target::Pptx, Some(&variant)).unwrap();
    let messages = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    let bytes = compiled.output.expect("a PPTX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut parts: Vec<(String, String)> = (0..archive.len())
        .map(|i| {
            let mut file = archive.by_index(i).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            (name, String::from_utf8_lossy(&data).into_owned())
        })
        .collect();
    for (name, xml) in &mut parts {
        let n = name.strip_prefix("ppt/slides/slide");
        let n = n.and_then(|n| n.strip_suffix(".xml")?.parse().ok());
        if let Some(n) = n {
            *xml = with_layout_frames(&mut archive, xml, n);
        }
    }
    (parts, messages)
}

#[test]
fn placeholders_restyle_from_the_master() {
    let world = world(
        MASTER,
        "== Velocity\n\nVelocity is *the rate* of change.#sidenote[A vector.]\n\n\
         - A magnitude.\n  - In metres per second.\n- A direction.\n\n\
         == Steps\n\n+ Measure.\n+ Record.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");

    let master = part(&parts, "ppt/slideMasters/slideMaster1.xml");
    assert!(master.contains(r#"<p:cSld name="Lesson">"#), "{master}");
    assert!(master.contains(r#"<a:srgbClr val="F4F1EA"/>"#), "{master}");
    assert!(
        master.contains(r#"<a:defRPr sz="3200" b="1"><a:solidFill><a:srgbClr val="1F5FA8"/></a:solidFill><a:latin typeface="+mj-lt"/>"#),
        "{master}"
    );
    let theme = part(&parts, "ppt/theme/theme1.xml");
    assert!(
        theme.contains(r#"<a:majorFont><a:latin typeface="Source Sans 3"/>"#),
        "{theme}"
    );
    assert!(
        theme.contains(r#"<a:minorFont><a:latin typeface="Source Serif 4"/>"#),
        "{theme}"
    );
    let presentation = part(&parts, "ppt/presentation.xml");
    // 4:3, 7.5 inches high.
    assert!(
        presentation.contains(r#"<p:sldSz cx="9144000" cy="6858000"/>"#),
        "{presentation}"
    );

    let slide = part(&parts, "ppt/slides/slide1.xml");
    // The title carries nothing of its own: the master's title style gives
    // its size, colour, font and weight.
    assert!(slide.contains(r#"<p:ph type="title"/>"#), "{slide}");
    assert!(
        slide.contains(r#"<a:p><a:r><a:rPr lang="en-GB"/><a:t>Velocity</a:t>"#),
        "{slide}"
    );
    // Body text in the body placeholder, emphasis as its own formatting.
    assert!(slide.contains(r#"<p:ph idx="1"/>"#), "{slide}");
    assert!(
        slide.contains(r#"<a:rPr lang="en-GB" b="1"/><a:t>the rate</a:t>"#),
        "{slide}"
    );
    assert!(!slide.contains("sz=\""), "{slide}");
    // List items take PowerPoint's bullets, without Folio's markers.
    assert!(
        slide.contains(r#"<a:p><a:r><a:rPr lang="en-GB"/><a:t>A magnitude.</a:t>"#),
        "{slide}"
    );
    assert!(
        slide.contains(
            r#"<a:pPr lvl="1"/><a:r><a:rPr lang="en-GB"/><a:t>In metres per second.</a:t>"#
        ),
        "{slide}"
    );
    assert!(!slide.contains('\u{2022}'), "{slide}");
    let notes = part(&parts, "ppt/notesSlides/notesSlide1.xml");
    assert!(notes.contains("<a:t>A vector.</a:t>"), "{notes}");
    // The sidenote's text is on no slide.
    assert!(!slide.contains("A vector."), "{slide}");

    let slide = part(&parts, "ppt/slides/slide2.xml");
    assert!(slide.contains(r#"<a:buAutoNum type="arabicPeriod"/></a:pPr><a:r><a:rPr lang="en-GB"/><a:t>Measure.</a:t>"#), "{slide}");
    assert!(slide.contains(r#"<a:buAutoNum type="arabicPeriod" startAt="2"/></a:pPr><a:r><a:rPr lang="en-GB"/><a:t>Record.</a:t>"#), "{slide}");
}

/// PowerPoint counts `1.` but not `(a)`, which is text before a tab: it
/// hangs by indents of its own, for the master's reach only its bullets.
#[test]
fn a_letter_written_as_text_hangs_on_a_slide() {
    let world = world(MASTER, "== Steps\n\n+ Measure.\n  + The length.\n");
    let (parts, _) = compile(&world);
    let (_, slide) = parts
        .iter()
        .find(|(_, slide)| slide.contains("The length."))
        .unwrap();
    let paragraph = slide
        .split("<a:p>")
        .find(|p| p.contains("The length."))
        .unwrap();
    assert!(
        paragraph.contains("marL=\"1524000\" indent=\"-381000\""),
        "{paragraph}"
    );
}

#[test]
fn every_level_and_the_footer_take_the_masters_styles() {
    // #1058: every layout placeholder has a text body, so PowerPoint
    // applies the master's text styles; the master's body style and its
    // prompt cover every level, and nothing on a slide repeats what the
    // master gives (its sizes, its title colour, the footer's size and
    // alignment).
    let world = world(
        &MASTER.replace(
            "body  { font-size: 20pt; }",
            "body  { font-size: 20pt; }\n  footer { content: \"Waves \u{b7} \" slide-number(); }",
        ),
        "== Velocity\n\n- A magnitude.\n  - In metres per second.\n\n\
         == Steps\n\n+ Measure.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");

    let layouts: Vec<&(String, String)> = parts
        .iter()
        .filter(|(n, _)| n.starts_with("ppt/slideLayouts/slideLayout") && n.ends_with(".xml"))
        .collect();
    assert_eq!(layouts.len(), 2);
    for (name, layout) in layouts {
        let shapes: Vec<&str> = layout.split("<p:sp>").skip(1).collect();
        assert!(
            shapes.iter().any(|s| s.contains(r#"type="ftr""#)),
            "{layout}"
        );
        for shape in shapes {
            // The footer's hold the master's text and field (#1099).
            assert!(
                shape.contains("<p:txBody><a:bodyPr/><a:lstStyle/><a:p>"),
                "{name}: {shape}"
            );
            if shape.contains(r#"type="sldNum""#) {
                assert!(
                    shape.contains(
                        "type=\"slidenum\"><a:rPr lang=\"en-GB\"/><a:t>\u{2039}#\u{203a}</a:t>"
                    ),
                    "{name}: {shape}"
                );
            } else if shape.contains(r#"type="ftr""#) {
                assert!(shape.contains("<a:t>Waves</a:t>"), "{name}: {shape}");
            } else {
                assert!(
                    shape.contains(r#"<p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:endParaRPr lang="en-GB"/></a:p></p:txBody>"#),
                    "{name}: {shape}"
                );
            }
        }
    }
    let master = part(&parts, "ppt/slideMasters/slideMaster1.xml");
    assert!(master.contains("<a:lvl9pPr "), "{master}");
    // Its levels are indented as Folio's lists are, so items say nothing
    // of their own (D-1741-2).
    let slides = parts
        .iter()
        .filter(|(n, _)| n.starts_with("ppt/slides/slide"));
    for (name, slide) in slides {
        assert!(!slide.contains("indent=\"-"), "{name}: {slide}");
    }
    assert!(
        master.contains(r#"<a:pPr lvl="1"/><a:r><a:rPr lang="en-GB"/><a:t>Second level</a:t>"#),
        "{master}"
    );
    assert!(
        master.contains(r#"<a:lstStyle><a:lvl1pPr algn="ctr"><a:defRPr sz="1200"><a:solidFill>"#),
        "{master}"
    );

    for (name, slide) in parts
        .iter()
        .filter(|(n, _)| n.starts_with("ppt/slides/slide") && n.ends_with(".xml"))
    {
        // No size and no colour: the master's styles give them all.
        let sized = slide
            .match_indices(" sz=\"")
            .any(|(at, m)| slide[at + m.len()..].starts_with(|c: char| c.is_ascii_digit()));
        assert!(!sized, "{name}: {slide}");
        assert!(!slide.contains("<a:solidFill>"), "{name}: {slide}");
        assert!(!slide.contains("algn="), "{name}: {slide}");
        assert!(slide.contains(r#"type="ftr""#), "{name}: {slide}");
        assert!(slide.contains(r#"type="sldNum""#), "{name}: {slide}");
        assert!(!slide.contains("anchor="), "{name}: {slide}");
    }
    let slide = part(&parts, "ppt/slides/slide1.xml");
    assert!(
        slide.contains(
            r#"<a:pPr lvl="1"/><a:r><a:rPr lang="en-GB"/><a:t>In metres per second.</a:t>"#
        ),
        "{slide}"
    );
}

#[test]
fn layouts_by_name() {
    let styles = format!("{MASTER}\nheading[level=2].only {{ slide-layout: \"Title Only\"; }}\n");
    let world = world(
        &styles,
        "== First\n\nIn the body.\n\n\
         #slide[#heading(level: 2, class: \"only\")[Second]\n\nBeside the title.]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let layout = part(&parts, "ppt/slideLayouts/slideLayout2.xml");
    assert!(layout.contains(r#"<p:cSld name="Title Only">"#), "{layout}");
    assert!(layout.contains(r#"type="titleOnly""#), "{layout}");
    let rels = part(&parts, "ppt/slides/_rels/slide2.xml.rels");
    assert!(rels.contains("slideLayout2.xml"), "{rels}");
    // A layout with no body placeholder: the body is a text box.
    let slide = part(&parts, "ppt/slides/slide2.xml");
    assert!(slide.contains(r#"txBox="1""#), "{slide}");
    assert!(slide.contains("Beside the title."), "{slide}");
}

#[test]
fn a_document_without_slides_is_one_slide() {
    let world = world("", "= Notes\n\nA paragraph.\n");
    let (parts, messages) = compile(&world);
    assert!(
        messages
            .iter()
            .any(|m| m.contains("this document has no `#slide`")),
        "{messages:?}"
    );
    assert!(parts.iter().any(|(n, _)| n == "ppt/slides/slide1.xml"));
    assert!(!parts.iter().any(|(n, _)| n == "ppt/slides/slide2.xml"));
    let slide = part(&parts, "ppt/slides/slide1.xml");
    assert!(slide.contains("A paragraph."), "{slide}");
}

#[test]
fn a_titled_document_without_slides_is_one_slide_of_its_content_once() {
    // The title is a part of the document, which shares its location: it
    // names no block of its own (#1687).
    let world = world("", "#doc(title: [Momentum])\n\n= Notes\n\nA paragraph.\n");
    let (parts, _) = compile(&world);
    assert!(!parts.iter().any(|(n, _)| n == "ppt/slides/slide2.xml"));
    let slide = part(&parts, "ppt/slides/slide1.xml");
    assert_eq!(slide.matches("A paragraph.").count(), 1, "{slide}");
}

#[test]
fn a_slide_inside_content_for_a_variant_is_a_slide() {
    // `#in-variant` that stands as a block holds the slides in it, and the
    // document's title is on none of them (D-1014-3, #1687).
    let world = world(
        "",
        "#doc(title: [Momentum])\n\n#in-variant(\"slides\")[\n#slide[\n== Impulse\n\nA paragraph.\n]\n]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(
        !messages.iter().any(|m| m.contains("has no `#slide`")),
        "{messages:?}"
    );
    assert!(!parts.iter().any(|(n, _)| n == "ppt/slides/slide2.xml"));
    let slide = part(&parts, "ppt/slides/slide1.xml");
    assert_eq!(slide.matches("A paragraph.").count(), 1, "{slide}");
    assert_eq!(slide.matches("Impulse").count(), 1, "{slide}");
    assert!(!slide.contains("Momentum"), "{slide}");
}

#[test]
fn tables_and_formulas() {
    let world = world(
        MASTER,
        "== Results\n\nWe find $v = s / t$.\n\n#grid(column-tracks: (auto, 1fr))[\n  | A | B |\n  |---|---|\n  | 1 | 2 |\n]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let slide = part(&parts, "ppt/slides/slide1.xml");
    // The formula is Office Math in `a14:m`, in a shape that PowerPoint
    // reads, and its reading in the same shape for applications that do
    // not read `a14:m` (SPEC §8.3, §11.3).
    let choice = slide.find(r#"<mc:Choice xmlns:a14="#).expect(slide);
    let fallback = slide.find("<mc:Fallback>").expect(slide);
    assert!(slide[choice..fallback].contains("<a14:m "), "{slide}");
    assert!(slide[choice..fallback].contains("<m:oMath "), "{slide}");
    assert!(slide[choice..fallback].contains("We find "), "{slide}");
    assert!(!slide[fallback..].contains("<a14:m "), "{slide}");
    assert!(slide[fallback..].contains("<a:t>v = s/t</a:t>"), "{slide}");
    // Math runs carry their size and Cambria Math.
    assert!(
        slide.contains(r#"<a:latin typeface="Cambria Math"/>"#),
        "{slide}"
    );
    assert!(
        slide.contains(r#"<a:tblPr firstRow="1" bandRow="1">"#),
        "{slide}"
    );
    assert!(slide.contains("<a:gridCol "), "{slide}");
    assert!(slide.contains("<a:t>A</a:t>"), "{slide}");
    assert!(slide.contains("<a:t>2</a:t>"), "{slide}");
}

#[test]
fn footnote_marks_are_raised() {
    // #1073: a footnote's mark, which the base stylesheet raises with
    // `baseline-shift`, is PowerPoint's superscript, as in PDF and Word.
    let world = world(
        MASTER,
        "== Motion\n\nIt speeds up#footnote[Uniformly.] at once.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let at = slide.find("<a:t>1</a:t>").expect(slide);
    let props = &slide[slide[..at].rfind("<a:rPr").unwrap()..at];
    assert!(props.contains(r#"baseline="30000""#), "{props}");
    // At the paragraph's size, which the master gives here: PowerPoint
    // sets a superscript smaller.
    assert!(!props.contains(" sz="), "{props}");
    // The text beside it is not raised.
    assert_eq!(slide.matches("baseline=").count(), 1, "{slide}");
}

#[test]
fn a_raised_mark_takes_its_paragraphs_size() {
    // #1073: a paragraph larger than the master's body gives its mark its
    // own size, not the master's.
    let world = world(
        &format!("{MASTER}\nparagraph {{ font-size: 28pt; }}\n"),
        "== Motion\n\nIt speeds up#footnote[Uniformly.].\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let at = slide.find("<a:t>1</a:t>").expect(slide);
    let props = &slide[slide[..at].rfind("<a:rPr").unwrap()..at];
    assert!(props.contains(r#"baseline="30000""#), "{props}");
    assert!(props.contains(r#"sz="2800""#), "{props}");
}

#[test]
fn lowered_text_is_a_subscript() {
    // #1073: a negative `baseline-shift` is PowerPoint's subscript.
    let world = world(MASTER, "== Water\n\nH#styled(baseline-shift: -2pt)[2]O\n");
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let at = slide.find("<a:t>2</a:t>").expect(slide);
    let props = &slide[slide[..at].rfind("<a:rPr").unwrap()..at];
    assert!(props.contains(r#"baseline="-25000""#), "{props}");
}

/// Quoted text in a script or a fraction of a line is upright letters of
/// the math, which PowerPoint makes smaller, and normal text elsewhere
/// (D-1982-1).
#[test]
fn small_quoted_text_in_formulas_is_upright_letters() {
    let world = world(
        MASTER,
        "== Results\n\nHere $x_(a \"half-life\" b)$ and $v \"now\" w$ end.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let run = |text: &str| {
        let at = slide.find(text).expect(slide);
        &slide[slide[..at].rfind("<m:r>").expect(slide)..at]
    };
    assert!(
        run("half\u{2010}life").contains(r#"<m:sty m:val="p"/>"#),
        "{slide}"
    );
    assert!(run("now").contains("<m:nor/>"), "{slide}");
}

#[test]
fn formulas_in_table_cells_are_office_math() {
    // #1068: a table whose cells hold formulas is written twice in
    // `mc:AlternateContent`, as a text box with formulas is: its formulas
    // Office Math in `a14:m`, then their readings for applications that
    // do not read it.
    let world = world(
        MASTER,
        "== Motion\n\n#grid(column-tracks: (auto, 1fr))[\n  | Quantity | Formula |\n  |---|---|\n  | Velocity | $v_x = u_x$ |\n]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let choice = slide.find(r#"<mc:Choice xmlns:a14="#).expect(slide);
    let fallback = slide.find("<mc:Fallback>").expect(slide);
    let end = slide.find("</mc:AlternateContent>").expect(slide);
    let (shown, read) = (&slide[choice..fallback], &slide[fallback..end]);
    for table in [shown, read] {
        assert_eq!(table.matches("<p:graphicFrame>").count(), 1, "{table}");
        assert!(table.contains("<a:t>Velocity</a:t>"), "{table}");
    }
    assert!(shown.contains("<a14:m "), "{shown}");
    assert!(shown.contains("<m:oMath "), "{shown}");
    assert!(!shown.contains("<a:t>v_x = u_x</a:t>"), "{shown}");
    assert!(!read.contains("<a14:m "), "{read}");
    assert!(read.contains("<a:t>v_x = u_x</a:t>"), "{read}");
    // The table is written nowhere else.
    assert_eq!(slide.matches("<a:tbl>").count(), 2, "{slide}");
}

#[test]
fn formulas_keep_the_spaces_beside_them() {
    let world = world(
        MASTER,
        "== Speed\n\n$v$ is the speed and $a$ $b$ the rest of $c$\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let shown = slide.split("<mc:Fallback>").next().unwrap();
    assert!(shown.contains("<a:t> is the speed and </a:t>"), "{shown}");
    assert!(shown.contains("<a:t> </a:t>"), "{shown}");
    assert!(shown.contains("<a:t> the rest of </a:t>"), "{shown}");
    assert_eq!(shown.matches("<a14:m ").count(), 4, "{shown}");
}

#[test]
fn display_formulas_are_equations_with_their_picture_as_fallback() {
    let world = world(
        &format!("{MASTER}\nmath {{ numbering: \"(1)\"; }}\n"),
        "== Motion\n\n$ s = u t + 1/2 a t^2 $\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let choice = slide.find(r#"<mc:Choice xmlns:a14="#).expect(slide);
    let fallback = slide.find("<mc:Fallback>").expect(slide);
    let end = slide.find("</mc:Fallback>").expect(slide);
    // PowerPoint reads a text box of Office Math at the formula's box,
    // centred by a tab and numbered at the end of the line.
    let math = &slide[choice..fallback];
    assert!(math.contains(r#"txBox="1""#), "{math}");
    assert!(math.contains("<m:f><m:num>"), "{math}");
    assert!(math.contains(r#"<a:tab pos="#), "{math}");
    assert!(math.contains("<a:t>\t(1)</a:t>"), "{math}");
    // Its runs carry their size, which PowerPoint does not take from the
    // paragraph.
    assert!(math.contains(r#"<a:rPr lang="en-GB" sz="#), "{math}");
    // Elsewhere, the picture of it as Folio sets it, with its reading.
    let picture = &slide[fallback..end];
    assert!(picture.contains("<p:pic>"), "{picture}");
    assert!(
        picture.contains(r#"descr="s = u t + 1/2 a t^2""#),
        "{picture}"
    );
}

/// A component that maps `card` to PPTX itself: a strong heading, the
/// card's body as Folio writes it, a numbered list (D-92-1) and a table.
struct Cards;

impl folio_component::Component for Cards {
    fn manifest(&self) -> folio_component::ComponentManifest {
        folio_component::ComponentManifest::new(
            folio_component::ComponentName::new("cards").unwrap(),
            semver::Version::new(0, 0, 0),
            [Target::Pdf, Target::Pptx],
        )
    }

    fn declarations(&self) -> folio_component::Declarations {
        let mut card = folio_component::ElementSchema::new(
            Name::new("card").unwrap(),
            folio_component::ElementKind::Block,
        );
        card.body = folio_component::Body::Content(folio_component::ContentKind::Blocks);
        card.fields = ecow::EcoVec::from([folio_component::FieldDecl::required(
            Name::new("topic").unwrap(),
            folio_component::FieldType::Str,
        )]);
        let mut declarations = folio_component::Declarations::new();
        declarations.elements = ecow::EcoVec::from([card]);
        declarations
    }

    fn export(
        &self,
        element: &str,
        target: Target,
        instance: &folio_component::Instance,
    ) -> Option<ecow::EcoVec<folio_component::ExportBlock>> {
        use folio_component::{ExportBlock, ExportInline};
        assert_eq!((element, target), ("card", Target::Pptx));
        let topic = instance.fields.iter().find_map(|(n, v)| match v {
            folio_component::Value::Str(s) if n.as_str() == "topic" => Some(s.clone()),
            _ => None,
        })?;
        Some(ecow::EcoVec::from([
            ExportBlock::Paragraph(ecow::EcoVec::from([ExportInline::Strong(
                ecow::EcoVec::from([ExportInline::text(format!("Card: {topic}"))]),
            )])),
            ExportBlock::Part(Name::new(folio_component::BODY).unwrap()),
            ExportBlock::List {
                numbered: true,
                items: ecow::EcoVec::from([
                    ecow::EcoVec::from([ExportBlock::paragraph("Recall")]),
                    ecow::EcoVec::from([ExportBlock::paragraph("Apply")]),
                ]),
            },
            ExportBlock::Table {
                header_rows: 1,
                rows: ecow::EcoVec::from([
                    ecow::EcoVec::from([ecow::EcoVec::from([ExportBlock::paragraph("Term")])]),
                    ecow::EcoVec::from([ecow::EcoVec::from([ExportBlock::paragraph("Period")])]),
                ]),
            },
        ]))
    }
}

#[test]
fn components_give_their_own_output() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.slides]\ntargets = [\"pptx\"]\n\n\
                    [components]\nunits = {}\ncards = { version = \"0.0.0\" }\n";
    let mut registry = folio::Registry::new();
    registry.register(Cards).unwrap();
    let mut world = World::builder()
        .components(registry)
        .build(manifest, None)
        .unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    world.set_source("styles/main.fsty", MASTER).unwrap();
    world
        .set_source(
            "main.fol",
            "#slide[\n== Revision\n\n#cards.card(topic: \"Waves\")[A wave carries energy.]\n]\n",
        )
        .unwrap();
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let text: Vec<&str> = slide
        .split("<a:t>")
        .skip(1)
        .map(|t| t.split('<').next().unwrap())
        .collect();
    assert_eq!(
        text,
        [
            "Revision",
            "Card: Waves",
            "A wave carries energy.",
            "Recall",
            "Apply",
            "Term",
            "Period"
        ]
    );
    assert!(
        slide.contains(r#"<a:rPr lang="en-GB" b="1"/><a:t>Card: Waves</a:t>"#),
        "{slide}"
    );
    // The header of its table is not bold unless it says so (#1890).
    let header = &slide[..slide.find("<a:t>Term").unwrap()];
    let props = &header[header.rfind("<a:rPr").unwrap()..];
    assert!(props.contains("b=\"0\""), "{slide}");
    assert!(
        slide.contains(r#"<a:buAutoNum type="arabicPeriod" startAt="2"/>"#),
        "{slide}"
    );
}

#[test]
fn grids_lettered_lists_and_text_boxes() {
    let styles = format!(
        "{MASTER}\nheading[level=2].only {{ slide-layout: \"Title Only\"; }}\n\
         enum {{ numbering: \"(a)\"; }}\n"
    );
    let world = world(
        &styles,
        "== Grid\n\n#grid[\n  | a | b |\n  | c | d |\n]\n\n\
         + First.\n+ Second.\n\n\
         #slide[#heading(level: 2, class: \"only\")[Boxed]\n\n- In a text box.]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let slide = part(&parts, "ppt/slides/slide1.xml");
    // Two columns, as layout counts them without `column-tracks`.
    assert_eq!(slide.matches("<a:gridCol ").count(), 2, "{slide}");
    assert_eq!(slide.matches("<a:tr ").count(), 2, "{slide}");
    // A lettered list keeps Folio's markers as text, unmarked by PowerPoint.
    assert!(slide.contains("<a:t>(a)"), "{slide}");
    assert!(slide.contains("<a:t>(b)"), "{slide}");
    assert!(!slide.contains("buAutoNum"), "{slide}");
    // A list in a text box writes its bullets in full.
    let slide = part(&parts, "ppt/slides/slide2.xml");
    assert!(slide.contains(r#"<a:buChar char="•"/>"#), "{slide}");
}

#[test]
fn steps_split_into_slides() {
    let styles = format!("{MASTER}\nalert {{ emphasis-effect: color(#c0392b); }}\n");
    let world = world(
        &styles,
        "#slide[\n  == Waves\n\n  First. #pause\n  Second.\n\n  \
         #only(\"2\")[Only on two.]\n\n  #alert(\"2\")[Alerted.]\n\n  \
         #sidenote[Same notes on every step.]\n]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let texts = |n: usize| -> Vec<(String, bool)> {
        let slide = part(&parts, &format!("ppt/slides/slide{n}.xml"));
        slide
            .split("<a:r>")
            .skip(1)
            .map(|r| {
                let hidden = r.split("</a:rPr>").next().unwrap().contains("<a:noFill/>");
                let text = r.split("<a:t>").nth(1).unwrap().split('<').next().unwrap();
                (text.trim().to_owned(), hidden)
            })
            .collect()
    };
    // Step 1: what follows the pause keeps its space, hidden; `#only("2")`
    // is not there.
    assert_eq!(
        texts(1),
        [
            ("Waves".to_owned(), false),
            ("First.".to_owned(), false),
            ("Second.".to_owned(), true),
            ("Alerted.".to_owned(), true),
        ]
    );
    // Step 2: everything, the alert in its colour.
    let slide = part(&parts, "ppt/slides/slide2.xml");
    assert!(slide.contains("Only on two."), "{slide}");
    assert!(
        slide.contains(r#"<a:srgbClr val="C0392B"/></a:solidFill></a:rPr><a:t>Alerted.</a:t>"#),
        "{slide}"
    );
    assert!(!slide.contains("<a:noFill/>"), "{slide}");
    // Two slides, the same layout and notes on each.
    assert!(!parts.iter().any(|(n, _)| n == "ppt/slides/slide3.xml"));
    for n in [1, 2] {
        let notes = part(&parts, &format!("ppt/notesSlides/notesSlide{n}.xml"));
        assert!(notes.contains("Same notes on every step."), "{notes}");
        let rels = part(&parts, &format!("ppt/slides/_rels/slide{n}.xml.rels"));
        assert!(rels.contains("slideLayout1.xml"), "{rels}");
    }
}

/// A quantity alone, `#qty` and `#num` in text and the value a control's
/// fallback shows, is upright text in PowerPoint, as it reads, with no
/// warning; a formula that holds more is its reading, with one (D-969-1).
#[test]
fn quantities_are_text() {
    let deck = world(
        MASTER,
        "#slide[\n  == Quantities\n\n  A ball falls at #qty(9.81, \"m s^-2\") for #num(0.5) s.\n\n  \
         #slider(\"mass\", label: [Mass], min: 0, max: 2, step: 0.5, value: 1, unit: \"kg\")\n]\n",
    );
    let (parts, messages) = compile(&deck);
    assert!(
        !messages.iter().any(|m| m.contains("inline formulas")),
        "{messages:?}"
    );
    let slide = part(&parts, "ppt/slides/slide1.xml");
    // A unit's power is raised, in ordinary digits, as PowerPoint sets a
    // superscript (#975).
    assert!(
        slide.contains(
            "<a:t>9.81\u{202f}m\u{202f}s</a:t></a:r>\
             <a:r><a:rPr lang=\"en-GB\" baseline=\"30000\"/><a:t>−2</a:t>"
        ),
        "{slide}"
    );
    assert!(slide.contains("<a:t>0.5</a:t>"), "{slide}");
    assert!(slide.contains("<a:t>1\u{202f}kg</a:t>"), "{slide}");
    assert!(!slide.contains(r#" i="1""#), "{slide}");
    assert!(!slide.contains('⁻') && !slide.contains('²'), "{slide}");

    // In a font without the narrow no-break space, the space is an
    // ordinary no-break space, which every font has.
    let modern = world(
        "doc { font: \"New Computer Modern\"; }\n",
        "#slide[\n  == Quantities\n\n  It falls at #qty(9.81, \"m s^-2\").\n]\n",
    );
    let (parts, _) = compile(&modern);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    assert!(slide.contains("<a:t>9.81\u{a0}m\u{a0}s</a:t>"), "{slide}");
    assert!(!slide.contains('\u{202f}'), "{slide}");

    // A family Folio does not have is PowerPoint's to choose: the space is
    // an ordinary no-break space, whatever fonts the machine has.
    let unknown = world(
        "doc { font: \"No Such Family\"; }\n",
        "#slide[\n  == Quantities\n\n  It falls at #qty(9.81, \"m s^-2\").\n]\n",
    );
    let (parts, _) = compile(&unknown);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    assert!(slide.contains("<a:t>9.81\u{a0}m\u{a0}s</a:t>"), "{slide}");

    // In speaker notes too, a quantity is its text and a formula its
    // reading.
    let noted = world(
        MASTER,
        "== Falling\n\nIt falls.#sidenote[Quote #qty(9.81, \"m s^-2\") and $v = g t$.]\n",
    );
    let (parts, _) = compile(&noted);
    let notes = part(&parts, "ppt/notesSlides/notesSlide1.xml");
    assert!(
        notes.contains(
            "<a:t>Quote 9.81\u{202f}m\u{202f}s</a:t></a:r>\
             <a:r><a:rPr lang=\"en-GB\" baseline=\"30000\"/><a:t>−2</a:t>"
        ),
        "{notes}"
    );
    assert!(notes.contains("v = g t"), "{notes}");

    // A note that starts with a quantity starts with its text, and one
    // that ends with a power ends with it.
    let edges = world(
        MASTER,
        "== Falling\n\nIt falls.#sidenote[ #qty(9.81, \"m s^-2\") ]\n",
    );
    let (parts, _) = compile(&edges);
    let notes = part(&parts, "ppt/notesSlides/notesSlide1.xml");
    assert!(
        notes.contains(
            "<a:buNone/></a:pPr><a:r><a:rPr lang=\"en-GB\"/>\
             <a:t>9.81\u{202f}m\u{202f}s</a:t></a:r>\
             <a:r><a:rPr lang=\"en-GB\" baseline=\"30000\"/><a:t>−2</a:t></a:r>\
             <a:endParaRPr"
        ),
        "{notes}"
    );

    // A formula that holds more than a quantity is an equation, without
    // a warning (SPEC §8.3).
    let formula = world(MASTER, "== Speed\n\nWe find $v = qty(3, \"m s^-1\")$.\n");
    let (parts, messages) = compile(&formula);
    assert!(messages.is_empty(), "{messages:?}");
    assert!(part(&parts, "ppt/slides/slide1.xml").contains("<a14:m "));
}

/// Every character of a quantity's runs is one the run's font has, in
/// each bundled text family, so PowerPoint sets none in another font
/// (#975).
#[test]
fn quantities_are_in_their_own_font() {
    let text = "#slide[\n  == Q\n\n  #qty(9.81, \"m s^-2\") #qty(-6.02e23, \"mol^-1\") \
                #qty(9.81, pm: 0.02, \"m s^-2\") #num(1.2e3, pm: 0.1e3) #num(12345.5) \
                #qty(4.7, \"kohm\") #qty(3, \"micro m\") #qty(45, \"deg\") #qty(20, \"degC\")\n]\n";
    for family in [
        "New Computer Modern",
        "Source Serif 4",
        "Source Sans 3",
        "Source Code Pro",
        "STIX Two Text",
    ] {
        let face = folio_fonts::bundled()
            .iter()
            .flat_map(|file| file.faces().unwrap().iter().cloned())
            .find(|font| {
                font.info().family == family
                    && font.info().variant == folio_fonts::FontVariant::NORMAL
            })
            .unwrap_or_else(|| panic!("a regular face of {family}"));
        let deck = world(&format!("doc {{ font: \"{family}\"; }}\n"), text);
        let (parts, messages) = compile(&deck);
        assert!(messages.is_empty(), "{family}: {messages:?}");
        let slide = part(&parts, "ppt/slides/slide1.xml");
        let missing: Vec<char> = slide
            .split("<a:t>")
            .skip(1)
            .flat_map(|t| t.split("</a:t>").next().unwrap().chars())
            .filter(|&c| !face.has_char(c))
            .collect();
        assert!(missing.is_empty(), "{family} lacks {missing:?}");
    }
}

#[test]
fn pauses_hide_the_rest_of_their_paragraph() {
    let world = world(
        MASTER,
        "#let more = [Defined above.]\n\n#slide[\n  == Pauses\n\n  *First #pause second* third.\n\n  \
         Intro #pause then #more\n\n  Next #pause#more\n\n  Last #pause$x^2$\n]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let runs = |n: usize| -> Vec<(String, bool)> {
        // What PowerPoint shows: a shape's first branch.
        let slide = part(&parts, &format!("ppt/slides/slide{n}.xml"));
        let shown: String = slide
            .split("<mc:Fallback>")
            .enumerate()
            .map(|(i, piece)| match i {
                0 => piece,
                _ => piece.split("</mc:Fallback>").nth(1).unwrap_or(""),
            })
            .collect();
        shown
            .split("<a:r>")
            .skip(1)
            .map(|r| {
                let hidden = r.split("<a:t>").next().unwrap().contains("<a:noFill/>");
                let text = r.split("<a:t>").nth(1).unwrap().split('<').next().unwrap();
                (text.trim().to_owned(), hidden)
            })
            .filter(|(t, _)| !t.is_empty())
            .collect()
    };
    let hidden = |n: usize, text: &str| {
        let runs = runs(n);
        runs.iter().find(|(t, _)| t.contains(text)).map(|r| r.1)
    };
    // Step 1: a pause inside strong text hides the rest of its paragraph,
    // and every block after it.
    assert_eq!(hidden(1, "First"), Some(false), "{:?}", runs(1));
    assert_eq!(hidden(1, "second"), Some(true), "{:?}", runs(1));
    assert_eq!(hidden(1, "third"), Some(true), "{:?}", runs(1));
    assert_eq!(hidden(1, "Intro"), Some(true), "{:?}", runs(1));
    // Step 2: the second paragraph's own pause hides what follows it,
    // content written elsewhere and placed there included.
    assert_eq!(hidden(2, "third"), Some(false), "{:?}", runs(2));
    assert_eq!(hidden(2, "Intro"), Some(false), "{:?}", runs(2));
    assert_eq!(hidden(2, "Defined above."), Some(true), "{:?}", runs(2));
    // Step 3: content written elsewhere right after a pause, and a formula
    // after one, are hidden until the pause's step.
    assert_eq!(hidden(3, "Next"), Some(false), "{:?}", runs(3));
    assert!(
        runs(3).contains(&("Defined above.".to_owned(), true)),
        "{:?}",
        runs(3)
    );
    assert_eq!(hidden(4, "Last"), Some(false), "{:?}", runs(4));
    // The formula's runs are hidden, its space kept.
    let slide = part(&parts, "ppt/slides/slide4.xml");
    let math = &slide[slide.find("<a14:m ").unwrap()..slide.find("</a14:m>").unwrap()];
    assert!(math.contains("<a:noFill/>"), "{math}");
    let slide = part(&parts, "ppt/slides/slide5.xml");
    assert!(!slide.contains("<a:noFill/>"), "{slide}");
}

#[test]
fn pauses_by_their_place() {
    let world = world(
        MASTER,
        "#slide[\n  == Places\n\n  #let x = [bound here]\n  A #pause B #x\n\n  \
         \"C #pause D\"\n\n  E#footnote[note #pause more] F\n]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let runs = |n: usize| -> Vec<(String, bool)> {
        // What PowerPoint shows: a shape's first branch.
        let slide = part(&parts, &format!("ppt/slides/slide{n}.xml"));
        let shown: String = slide
            .split("<mc:Fallback>")
            .enumerate()
            .map(|(i, piece)| match i {
                0 => piece,
                _ => piece.split("</mc:Fallback>").nth(1).unwrap_or(""),
            })
            .collect();
        shown
            .split("<a:r>")
            .skip(1)
            .map(|r| {
                let hidden = r.split("<a:t>").next().unwrap().contains("<a:noFill/>");
                let text = r.split("<a:t>").nth(1).unwrap().split('<').next().unwrap();
                (text.trim().to_owned(), hidden)
            })
            .filter(|(t, _)| !t.is_empty())
            .collect()
    };
    // Whether every run holding `text` on step `n` is hidden, or shown.
    let all = |n: usize, text: &str, hidden: bool| {
        let runs = runs(n);
        runs.iter().any(|(t, _)| t.contains(text))
            && runs
                .iter()
                .filter(|(t, _)| t.contains(text))
                .all(|(_, h)| *h == hidden)
    };
    // Step 1: a `#let` inside the slide placed after the pause is hidden
    // with what follows it.
    assert!(all(1, "A", false), "{:?}", runs(1));
    assert!(all(1, "bound here", true), "{:?}", runs(1));
    // Step 2: a pause in quotation marks hides the rest, the closing mark
    // too.
    assert!(all(2, "bound here", false), "{:?}", runs(2));
    assert!(runs(2).contains(&("“C".to_owned(), false)), "{:?}", runs(2));
    assert!(all(2, "D”", true), "{:?}", runs(2));
    // Step 3: a pause in a footnote does not hide the text its note is
    // anchored in.
    assert!(all(3, "E", false), "{:?}", runs(3));
    assert!(all(3, "F", false), "{:?}", runs(3));
}

#[test]
fn a_pause_after_a_quotation_mark() {
    let world = world(MASTER, "#slide[\n  == Quotes\n\n  \"C\"#pause D\n]\n");
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let slide = part(&parts, "ppt/slides/slide1.xml");
    // The closing mark was written before the pause: shown on step 1.
    assert!(
        slide.contains("<a:rPr lang=\"en-GB\"/><a:t>“C”</a:t>"),
        "{slide}"
    );
    assert!(
        slide.contains("<a:noFill/></a:rPr><a:t> D</a:t>"),
        "{slide}"
    );
}

/// A slide of `n` list items.
fn items(n: usize) -> String {
    let mut text = String::from("== Many\n\n");
    for i in 1..=n {
        text.push_str(&format!("- Item number {i} of the list.\n"));
    }
    text.push_str("\n== After\n\nShort.\n");
    text
}

/// How many slides a compiled file has.
fn slide_count(parts: &[(String, String)]) -> usize {
    parts
        .iter()
        .filter(|(n, _)| n.starts_with("ppt/slides/slide") && n.ends_with(".xml"))
        .count()
}

/// The `normAutofit` of a slide's body placeholder.
fn autofit(slide: &str) -> &str {
    let start = slide
        .find("<a:normAutofit")
        .expect("a body that fits its shape");
    let end = start + slide[start..].find("/>").unwrap() + 2;
    &slide[start..end]
}

/// The font scale of a slide's shrunk body placeholder.
fn font_scale(slide: &str) -> u32 {
    let fit = autofit(slide);
    fit.strip_prefix(r#"<a:normAutofit fontScale=""#)
        .and_then(|f| f.split('"').next())
        .unwrap_or_else(|| panic!("{fit}"))
        .parse()
        .unwrap()
}

#[test]
fn text_that_fits_is_left_at_its_size() {
    let (parts, messages) = compile(&world(MASTER, &items(6)));
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(slide_count(&parts), 2);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    assert_eq!(autofit(slide), "<a:normAutofit/>");
}

#[test]
fn overflowing_text_shrinks_by_default() {
    let (parts, messages) = compile(&world(MASTER, &items(12)));
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(slide_count(&parts), 2);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    // A scale in PowerPoint's steps of 2.5%.
    let scale = font_scale(slide);
    assert!((50_000..100_000).contains(&scale), "{scale}");
    assert_eq!(scale % 2_500, 0, "{scale}");
    // A larger margin shrinks it further.
    let styles = format!("{MASTER}\ndoc {{ slide-fit-margin: 30%; }}\n");
    let (parts, _) = compile(&world(&styles, &items(12)));
    let more = font_scale(part(&parts, "ppt/slides/slide1.xml"));
    assert!(more < scale, "{more} against {scale}");
}

#[test]
fn text_far_too_long_splits_the_slide() {
    // By default, where even half its size does not fit.
    let (parts, messages) = compile(&world(MASTER, &items(40)));
    assert!(messages.is_empty(), "{messages:?}");
    let count = slide_count(&parts);
    assert!(count > 3, "{count} slides");
    // Every part has the title; the items are all there, in order, once.
    let mut seen = Vec::new();
    for i in 1..count {
        let slide = part(&parts, &format!("ppt/slides/slide{i}.xml"));
        assert!(slide.contains("<a:t>Many</a:t>"), "{slide}");
        for n in 1..=40 {
            if slide.contains(&format!(">Item number {n} of the list.<")) {
                seen.push(n);
            }
        }
    }
    assert_eq!(seen, (1..=40).collect::<Vec<_>>());
    let last = part(&parts, &format!("ppt/slides/slide{count}.xml"));
    assert!(last.contains("Short."), "{last}");

    // `split` splits text that would shrink, and leaves each part at its
    // size.
    let styles = format!("{MASTER}\nslide {{ slide-overflow: split; }}\n");
    let (parts, messages) = compile(&world(&styles, &items(16)));
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(slide_count(&parts), 3);
    for i in 1..=2 {
        let slide = part(&parts, &format!("ppt/slides/slide{i}.xml"));
        assert_eq!(autofit(slide), "<a:normAutofit/>", "{slide}");
    }
    // `shrink` shrinks it however far, but no further than 25%.
    let styles = format!("{MASTER}\ndoc {{ slide-overflow: shrink; }}\n");
    let (parts, _) = compile(&world(&styles, &items(40)));
    assert_eq!(slide_count(&parts), 2);
    let scale = font_scale(part(&parts, "ppt/slides/slide1.xml"));
    assert!((25_000..50_000).contains(&scale), "{scale}");
}

#[test]
fn overflow_as_an_error() {
    let styles = format!("{MASTER}\ndoc {{ slide-overflow: error; }}\n");
    let world = world(&styles, &items(16));
    let variant = Name::new("slides").unwrap();
    let compiled = folio::compile(&world, Target::Pptx, Some(&variant)).unwrap();
    assert!(
        compiled.diagnostics.iter().any(|d| d
            .message
            .contains("the text of this slide does not fit its placeholder")),
        "{:?}",
        compiled.diagnostics
    );
}

#[test]
fn a_slide_of_steps_splits_part_by_part() {
    // 40 items, the second half after a pause: each part comes once, with
    // the first step that shows it, and again only for a step that changes
    // it (#2128).
    let mut text = String::from("#slide[\n  == Many\n\n");
    for i in 1..=40 {
        if i == 21 {
            text.push_str("  #pause\n");
        }
        text.push_str(&format!("  - Item number {i} of the list.\n"));
    }
    text.push_str("]\n");
    let (parts, messages) = compile(&world(MASTER, &text));
    assert!(messages.is_empty(), "{messages:?}");
    let count = slide_count(&parts);
    // The items each slide shows, and those it only keeps room for.
    let slides: Vec<(Vec<usize>, Vec<usize>)> = (1..=count)
        .map(|n| items_on(part(&parts, &format!("ppt/slides/slide{n}.xml"))))
        .collect();
    assert!(
        slides.iter().all(|(shown, _)| !shown.is_empty()),
        "{slides:?}"
    );
    // The one part the pause divides has a slide for each step.
    let again = slides.iter().filter(|(_, hidden)| !hidden.is_empty());
    assert!(again.count() <= 1, "{slides:?}");
    let full = slides.iter().filter(|(_, hidden)| hidden.is_empty());
    let seen: Vec<usize> = full.flat_map(|(shown, _)| shown.clone()).collect();
    assert_eq!(seen, (1..=40).collect::<Vec<_>>());
}

/// The numbers of the items a slide shows and of those it hides.
fn items_on(slide: &str) -> (Vec<usize>, Vec<usize>) {
    let (mut shown, mut hidden) = (Vec::new(), Vec::new());
    for run in slide.split("<a:r>").skip(1) {
        let run = run.split("</a:r>").next().unwrap_or_default();
        let number = run.split_once("Item number ").and_then(|(_, rest)| {
            let number = rest.split(' ').next()?;
            number.parse().ok()
        });
        match (number, run.contains("<a:noFill/>")) {
            (Some(number), false) => shown.push(number),
            (Some(number), true) => hidden.push(number),
            (None, _) => {}
        }
    }
    (shown, hidden)
}

/// The slides of a long slide that starts with `first`, by the items they
/// show, and whether a motion path plays on each.
fn long_slide(first: &str, last: &str) -> Vec<(String, Vec<usize>, bool)> {
    let mut text = format!("#slide[\n  == Many\n\n{first}\n\n");
    for i in 1..=40 {
        text.push_str(&format!("  - Item number {i} of the list.\n"));
    }
    text.push_str(&format!("\n{last}\n]\n"));
    let (parts, _) = compile(&world(MASTER, &text));
    (1..=slide_count(&parts))
        .map(|n| {
            let slide = part(&parts, &format!("ppt/slides/slide{n}.xml"));
            let shown = items_on(slide).0;
            (slide.to_owned(), shown, slide.contains("<p:animMotion"))
        })
        .collect()
}

#[test]
fn a_step_that_changes_one_part_repeats_no_other() {
    let first = "  #only(\"1\")[Before.]\n\n  #only(\"2-\")[Afterwards.]";
    let slides = long_slide(first, "");
    // The first part at both steps, then the others once.
    assert!(slides[0].0.contains("Before.") && slides[1].0.contains("Afterwards."));
    assert_eq!(slides[0].1, slides[1].1);
    let seen: Vec<usize> = slides[1..].iter().flat_map(|s| s.1.clone()).collect();
    assert_eq!(seen, (1..=40).collect::<Vec<_>>());
}

#[test]
fn an_animation_keeps_the_slide_of_its_start_step_on_a_split_slide() {
    let first = "  #animate(from: 0s, to: 2s, start: on-step(2), t => [\n    \
                 #draw(unit: 1cm, alt: \"A ball\")[\n      #path((0, 0), (8, 0))\n      \
                 #shape(circle((t / 1s * 3 + 1, 1), 0.3))\n    ]\n  ])";
    let slides = long_slide(first, "  #uncover(\"3-\")[The end.]");
    // Its first part looks alike on every step, and plays on the second.
    assert_eq!(slides[0].1, slides[1].1);
    let playing: Vec<bool> = slides.iter().map(|s| s.2).collect();
    assert_eq!(playing.iter().filter(|p| **p).count(), 1, "{playing:?}");
    assert!(playing[1], "{playing:?}");
    let seen: Vec<usize> = slides[1..].iter().flat_map(|s| s.1.clone()).collect();
    assert_eq!(seen[..39], (1..=39).collect::<Vec<_>>());
}

#[test]
fn a_slide_sets_its_own_overflow() {
    // The document's `error`, and a slide's own `auto`.
    let styles =
        format!("{MASTER}\ndoc {{ slide-overflow: error; }}\nslide {{ slide-overflow: auto; }}\n");
    let (parts, messages) = compile(&world(&styles, &items(12)));
    assert!(messages.is_empty(), "{messages:?}");
    assert!(font_scale(part(&parts, "ppt/slides/slide1.xml")) < 100_000);
}

#[test]
fn nested_lists_are_measured_once() {
    // Items with sub-items and a second paragraph after them: the item's
    // block holds the others, which are not counted twice.
    let mut text = String::from("== Nested\n\n");
    for i in 1..=2 {
        text.push_str(&format!(
            "- Item {i}.\n  - Sub {i}a.\n  - Sub {i}b.\n\n  After the subs of {i}.\n\n"
        ));
    }
    let (parts, messages) = compile(&world(MASTER, &text));
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(slide_count(&parts), 1);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    assert!(slide.contains("After the subs of 2."), "{slide}");
    // The seven lines fill the body but for a few points.
    assert_eq!(autofit(slide), "<a:normAutofit/>", "{slide}");
}

#[test]
fn far_shrunk_text_is_warned_of() {
    // Lines set closer first, then a smaller font: below 70%, a warning.
    let (parts, messages) = compile(&world(MASTER, &items(16)));
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let fit = autofit(slide);
    assert!(fit.contains(r#"lnSpcReduction="20000""#), "{fit}");
    let scale = font_scale(slide);
    assert!((50_000..70_000).contains(&scale), "{scale}");
    assert!(
        messages
            .iter()
            .any(|m| m.contains("the text of this slide is shrunk to")),
        "{messages:?}"
    );
}

#[test]
fn the_body_starts_below_a_picture_above_its_text() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect width="200" height="100" fill="teal"/></svg>"#;
    let text = "== Above\n\n#figure[#image(\"box.svg\", alt: \"A box\", width: 50%)][A box]\n\n\
                The text below it.\n\n== Beside\n\nText first.\n\n\
                #figure[#image(\"box.svg\", alt: \"A box\", width: 50%)][A box]\n";
    let mut world = world(MASTER, text);
    world.set_file("box.svg", svg.as_bytes().to_vec()).unwrap();
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // The picture is above all the text: the body placeholder starts below
    // it, on this slide only, and keeps its text.
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let body = &slide[slide
        .find(r#"<p:ph idx="1"/>"#)
        .expect("a body placeholder")..];
    let own = body
        .split("</p:spPr>")
        .next()
        .filter(|p| p.contains("<a:xfrm>"))
        .unwrap_or_else(|| panic!("no frame of its own: {body}"));
    let y: i64 = own
        .split(r#"<a:off x=""#)
        .nth(1)
        .and_then(|r| r.split(r#"y=""#).nth(1))
        .and_then(|r| r.split('"').next())
        .unwrap()
        .parse()
        .unwrap();
    let picture = &slide[slide.find("<p:pic>").expect("a picture")..];
    let off = |s: &str, key: &str| -> i64 {
        s.split(&format!(r#"{key}=""#))
            .nth(1)
            .and_then(|r| r.split('"').next())
            .unwrap()
            .parse()
            .unwrap()
    };
    let (top, height) = (off(picture, "y"), off(picture, "cy"));
    assert!(
        y >= top + height,
        "body at {y}, picture to {}",
        top + height
    );
    assert!(body.contains("The text below it."), "{body}");
    // Text above the picture: the body starts where layout sets the text,
    // above the picture, and the caption below it keeps the picture's room
    // before it (D-1432-1).
    let slide = part(&parts, "ppt/slides/slide2.xml");
    let body = &slide[slide
        .find(r#"<p:ph idx="1"/>"#)
        .expect("a body placeholder")..];
    let picture = &slide[slide.find("<p:pic>").expect("a picture")..];
    assert!(off(body, "y") < off(picture, "y"), "{body}");
    let caption = &body[body.rfind("<a:p>").unwrap()..];
    assert!(caption.contains(">A box<"), "{body}");
    let room: i64 = caption
        .split(r#"<a:spcPts val=""#)
        .nth(1)
        .and_then(|r| r.split('"').next())
        .unwrap_or_else(|| panic!("no room before the caption: {body}"))
        .parse()
        .unwrap();
    assert!(room >= off(picture, "cy") / 127, "{room} {body}");
}

/// Dynamic elements (SPEC §10.5) show their static fallbacks: what their
/// components lower into them, and a stylesheet's `fallback` in its place.
#[test]
fn dynamic_elements_show_their_fallbacks() {
    let world = world(
        "countdown.starter { fallback: text(\"5 minutes\"); }\n",
        "#slide[\n  Time left: #countdown(90s)\n\n  Starter: #countdown(5min, class: \"starter\")\n\n  \
         #slider(\"angle\", label: [Launch angle], min: 10, max: 80, value: 45, unit: \"deg\")\n\n  \
         #toggle(\"air\", label: [Air resistance])\n]\n",
    );
    let (parts, messages) = compile(&world);
    // Each is the component's own mapping: no fallback is warned of, and
    // the slider's value is text, not a formula (D-969-1).
    assert!(messages.is_empty(), "{messages:?}");
    let slide = part(&parts, "ppt/slides/slide1.xml");
    for shown in [
        "Time left: ",
        "01:30",
        "Starter: ",
        "5 minutes",
        "Launch angle: ",
        "Air resistance: off",
    ] {
        assert!(slide.contains(shown), "{shown:?} not in {slide}");
    }
    // The slider's value is its text, upright.
    assert!(slide.contains("<a:t>45°</a:t>"), "{slide}");
    assert!(!slide.contains(r#" i="1""#), "{slide}");
}

/// A question of an exam, its mark scheme as a deck (SPEC §13.1).
const EXAM: &str = "#question(marks: 3)[\n  A ball is dropped from rest.\n  \
    #part(marks: 2)[\n    Find its speed after two seconds.\n    \
    #answer[$v = g t$ #mark(\"M1\") \\ $v = 19.6$ #mark(\"A1\")]\n  ]\n  \
    #part(marks: 1)[\n    State its direction.\n    #answer[Downwards. #mark(\"B1\")]\n    \
    #markscheme-note[Accept vertically down.]\n  ]\n]\n";

/// The mark scheme's or paper's PowerPoint build of [`EXAM`], its source
/// as a paper writes it: each question is a slide (D-1314-1).
fn exam_deck(variant: &str) -> (Vec<(String, String)>, Vec<String>) {
    exam_deck_of(variant, EXAM)
}

fn exam_deck_of(variant: &str, text: &str) -> (Vec<(String, String)>, Vec<String>) {
    let manifest = format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
         [variants.{variant}]\ntargets = [\"pptx\"]\n\n[components]\nunits = {{}}\nexam = {{}}\n"
    );
    let world = support::match_pdf_world(
        &manifest,
        &[("styles/main.fsty", MASTER), ("main.fol", text)],
    );
    let variant = Name::new(variant).unwrap();
    let compiled = folio::compile(&world, Target::Pptx, Some(&variant)).unwrap();
    let messages: Vec<String> = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .filter(|m| !m.contains("inline formulas"))
        .collect();
    let bytes = compiled.output.expect("a PPTX build writes a file");
    let parts = support::parts(&bytes);
    (parts, messages)
}

/// The paragraphs of a slide's body, each with whether a step hides it.
fn paragraphs(slide: &str) -> Vec<(String, bool)> {
    let body = &slide[slide.find(r#"<p:ph idx="1"/>"#).expect("a body")..];
    // What PowerPoint shows: a shape's first branch, with its formulas.
    let body = body.split("<mc:Fallback>").next().unwrap();
    body.split("<a:p>")
        .skip(1)
        .map(|p| {
            let p = p.split("</a:p>").next().unwrap();
            let text: String = p
                .replace(r#"<m:t xml:space="preserve">"#, "<a:t>")
                .split("<a:t>")
                .skip(1)
                .map(|t| t.split('<').next().unwrap().to_owned())
                .collect();
            (text, p.contains("<a:noFill/>"))
        })
        .filter(|(t, _)| !t.is_empty())
        .collect()
}

#[test]
fn an_exam_question_is_a_slide_with_its_answers_as_steps() {
    let (parts, messages) = exam_deck("markscheme");
    assert!(messages.is_empty(), "{messages:?}");
    // The question shows from step 1; each answer comes on a step of its
    // own, in order (D-103-1): one slide whose clicks bring in the answers
    // (SPEC §10.4).
    assert_eq!(slide_count(&parts), 1);
    let slide = part(&parts, "ppt/slides/slide1.xml").to_owned();
    // Its number and total as the title (D-103-2).
    // At the master's title size: the title's run sets none.
    assert!(
        slide.contains(r#"<a:rPr lang="en-GB"/><a:t>Question 1 (3 marks)</a:t>"#),
        "{slide}"
    );
    assert!(slide.contains(r#"<p:ph type="title"/>"#), "{slide}");
    let texts: Vec<String> = paragraphs(&slide).into_iter().map(|p| p.0).collect();
    assert_eq!(texts.len(), 5, "{texts:?}");
    assert!(texts[0].starts_with("A ball is dropped"), "{texts:?}");
    // A part's marks after its text.
    assert!(
        texts[1].starts_with("(a)\u{a0}Find its speed") && texts[1].ends_with("[2]"),
        "{texts:?}"
    );
    assert!(texts[3].starts_with("(b)\u{a0}State its direction") && texts[3].ends_with("[1]"));
    // Every answer is written in view, and enters on its click.
    let hidden: Vec<bool> = paragraphs(&slide).iter().map(|p| p.1).collect();
    assert_eq!(hidden, [false; 5]);
    let timing = &slide[slide.find("<p:timing>").expect("a click sequence")..];
    assert_eq!(
        timing.matches(r#"nodeType="clickEffect""#).count(),
        2,
        "{timing}"
    );
    assert_eq!(
        timing.matches(r#"presetClass="entr""#).count(),
        2,
        "{timing}"
    );
    let first = timing.find("<p:pRg ").expect("an answer's paragraph");
    let second = timing.rfind("<p:pRg ").expect("another answer's paragraph");
    assert!(timing[first..].starts_with(r#"<p:pRg st=""#));
    assert_ne!(
        timing[first..first + 24],
        timing[second..second + 24],
        "{timing}"
    );
    // Mark codes as bold text after the line they mark.
    assert!(slide.contains(r#"b="1"/><a:t>M1</a:t>"#), "{slide}");
    assert!(texts[4].ends_with("Downwards. B1"), "{texts:?}");
    // The note for the marker in the speaker notes.
    let notes = part(&parts, "ppt/notesSlides/notesSlide1.xml");
    assert!(notes.contains("Accept vertically down."), "{notes}");
    assert!(!slide.contains("Accept vertically down."));
}

/// The warning at text outside every slide in a project without a handout.
const OFF_SLIDES: &str = "this stands outside every slide, and no build of the project shows it";

#[test]
fn a_paper_is_a_deck_of_its_questions() {
    // The front matter is on no slide, which is warned of as this project
    // makes no paper of it; each question is a slide,
    // without the warning of a document without `#slide` (D-1314-1).
    let text = format!("Answer all questions.\n\n{EXAM}\n{EXAM}");
    let (parts, messages) = exam_deck_of("markscheme", &text);
    assert_eq!(messages, [OFF_SLIDES]);
    assert_eq!(slide_count(&parts), 2);
    let first = part(&parts, "ppt/slides/slide1.xml");
    assert!(first.contains("Question 1 (3 marks)"), "{first}");
    assert!(!first.contains("Answer all questions."), "{first}");
    let second = part(&parts, "ppt/slides/slide2.xml");
    assert!(second.contains("Question 2 (3 marks)"), "{second}");
    // A question written in a `#slide` is that slide's, and starts no
    // other: one slide, its title the question's.
    let (parts, messages) = exam_deck_of("markscheme", &format!("#slide[\n{EXAM}]\n"));
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(slide_count(&parts), 1);
    assert!(part(&parts, "ppt/slides/slide1.xml").contains("Question 1 (3 marks)"));
    // A `#slide` and the questions after it are slides in document order.
    let text = format!("#slide[== Practice]\n\n{EXAM}\n{EXAM}");
    let (parts, messages) = exam_deck_of("markscheme", &text);
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(slide_count(&parts), 3);
    assert!(part(&parts, "ppt/slides/slide1.xml").contains("Practice"));
    assert!(part(&parts, "ppt/slides/slide3.xml").contains("Question 2 (3 marks)"));
}

#[test]
fn a_question_paper_on_slides_has_no_steps_for_its_answer_space() {
    // The paper shows answers as space: no step reveals anything.
    let (parts, messages) = exam_deck("exam");
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(slide_count(&parts), 1);
}

/// A live region's samples (SPEC §10.6) are slides of their own after
/// their slide's, with its inputs' captions at the samples' values.
#[test]
fn live_samples_are_slides_of_their_own() {
    let world = world(
        "",
        "#slide[\n  #slider(\"angle\", label: [Angle], min: 10, max: 80, value: 45)\n\n  \
         #live(samples: ((angle: 30),), (angle) => [Range at #angle degrees.])\n]\n\n\
         #slide[Next.]\n",
    );
    let (parts, messages) = compile(&world);
    // The slider's value is text, not a formula (D-969-1).
    assert!(messages.is_empty(), "{messages:?}");
    // The text of a slide's runs, joined.
    let text = |n: usize| -> String {
        part(&parts, &format!("ppt/slides/slide{n}.xml"))
            .split("<a:t>")
            .skip(1)
            .filter_map(|t| t.split("</a:t>").next())
            .collect()
    };
    assert!(text(1).contains("Range at 45 degrees."), "{}", text(1));
    assert!(text(2).contains("Range at 30 degrees."), "{}", text(2));
    assert!(text(2).contains("Angle: 30"), "{}", text(2));
    assert!(!text(2).contains("Range at 45"), "{}", text(2));
    assert!(text(3).contains("Next."), "{}", text(3));
}

/// A live region that outgrows its box fails a PPTX build too (SPEC
/// §10.6).
#[test]
fn an_overflowing_live_region_fails_the_build() {
    let world = world(
        "",
        "#slide[\n  #stepper(\"n\", min: 1, max: 9, value: 1)\n\n  \
         #live(reserve: (10cm, 1cm), (n) => [#for i in range(n) [Line #i.\\\n]])\n]\n",
    );
    let variant = Name::new("slides").unwrap();
    let compiled = folio::compile(&world, Target::Pptx, Some(&variant)).unwrap();
    assert!(
        compiled
            .diagnostics
            .iter()
            .any(|d| d.message.contains("does not fit its reserved box")),
        "{:?}",
        compiled.diagnostics
    );
}

#[test]
fn master_warnings_are_for_pdf_slides_only() {
    // A placeholder other than the title, the body and the footer is not
    // shown on PDF slides yet, so a PDF build warns of it; PowerPoint's
    // master has it, so its build does not (#902).
    let manifest = "[components]\nunits = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.slides]\ntargets = [\"pdf\", \"pptx\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    let master = MASTER.replace(
        "background: #f4f1ea;",
        "background: #f4f1ea;\n  date { content: \"Physics\"; }",
    );
    world.set_source("styles/main.fsty", &master).unwrap();
    world
        .set_source("main.fol", "#slide[\n== One\n\nText.\n]\n")
        .unwrap();
    let variant = Name::new("slides").unwrap();
    let warned = |target| {
        folio::compile(&world, target, Some(&variant))
            .unwrap()
            .diagnostics
            .iter()
            .any(|d| d.message.contains("not shown on PDF slides yet"))
    };
    assert!(warned(Target::Pdf));
    assert!(!warned(Target::Pptx));
}

#[test]
fn notes_with_no_slide_to_go_with_are_kept() {
    // A slide that holds only speaker notes is no slide, and there is no
    // other: the notes go on a blank slide of their own (#921).
    let world = world(MASTER, "#slide[#sidenote[Only a note for the speaker.]]\n");
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(slide_count(&parts), 1);
    let notes = part(&parts, "ppt/notesSlides/notesSlide1.xml");
    assert!(notes.contains("Only a note for the speaker."), "{notes}");
}

#[test]
fn the_theme_comes_from_export_theme() {
    // Tokens mapped to the Office theme (SPEC §11.2): the theme carries
    // them, and text in a mapped colour refers to its slot.
    let styles = format!(
        "$accent: #c0392b;\n$heading: \"Source Serif 4\", \"Noto Serif\";\n\
         @export theme {{ accent2: $accent; major-font: $heading; minor-font: \"Source Sans 3\"; }}\n\
         {MASTER}\nstrong {{ color: $accent; }}\n"
    );
    let world = world(&styles, "== Waves\n\nA *wave* carries *energy*.\n");
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let theme = part(&parts, "ppt/theme/theme1.xml");
    assert!(
        theme.contains(r#"<a:accent2><a:srgbClr val="C0392B"/></a:accent2>"#),
        "{theme}"
    );
    assert!(
        theme.contains(r#"<a:majorFont><a:latin typeface="Source Serif 4"/>"#),
        "{theme}"
    );
    assert!(
        theme.contains(r#"<a:minorFont><a:latin typeface="Source Sans 3"/>"#),
        "{theme}"
    );
    let slide = part(&parts, "ppt/slides/slide1.xml");
    assert!(slide.contains(r#"<a:schemeClr val="accent2"/>"#), "{slide}");
    assert!(!slide.contains("C0392B"), "{slide}");
}

#[test]
fn unknown_theme_slots_are_warned_of() {
    let styles = format!(
        "@export theme {{ accent9: #ff0000; dk1: 3pt; }}\n@export colours {{ a: #000000; }}\n{MASTER}"
    );
    let world = world(&styles, "== One\n\nText.\n");
    let variant = Name::new("slides").unwrap();
    let compiled = folio::compile(&world, Target::Pptx, Some(&variant)).unwrap();
    let messages: Vec<String> = compiled
        .diagnostics
        .iter()
        .map(|d| d.message.to_string())
        .collect();
    assert!(
        messages
            .iter()
            .any(|m| m.contains("`accent9` is no slot of the Office theme")),
        "{messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("`dk1` of the Office theme takes a colour")),
        "{messages:?}"
    );
    assert!(
        messages
            .iter()
            .any(|m| m.contains("`@export colours` exports nothing")),
        "{messages:?}"
    );
}

#[test]
fn the_master_footer_is_on_every_slide() {
    // SPEC §11.3's master: its footer shows the document's title and the
    // slide's number, a field PowerPoint keeps up to date.
    let styles = MASTER.replace(
        "body  { font-size: 20pt; }",
        "body  { font-size: 20pt; }\n  footer { content: field(doc.title) \" \u{b7} \" slide-number(); }",
    );
    let world = world(
        &styles,
        "#doc(title: [Waves])\n\n== One\n\nText.\n\n== Two\n\nMore text.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let master = part(&parts, "ppt/slideMasters/slideMaster1.xml");
    assert!(
        master.contains(r#"<p:ph type="ftr" sz="quarter" idx="9"/>"#),
        "{master}"
    );
    assert!(
        master.contains(r#"<p:ph type="sldNum" sz="quarter" idx="8"/>"#),
        "{master}"
    );
    // The title in the footer placeholder, without the separator, and the
    // number in the slide-number placeholder (#1067).
    let slide = part(&parts, "ppt/slides/slide2.xml");
    let ftr = &slide[slide.find(r#"type="ftr""#).unwrap()..];
    let ftr = &ftr[..ftr.find("</p:sp>").unwrap()];
    assert!(ftr.contains("<a:t>Waves</a:t>"), "{ftr}");
    assert!(
        !ftr.contains("\u{b7}") && !ftr.contains("slidenum"),
        "{ftr}"
    );
    let number = &slide[slide.find(r#"type="sldNum""#).unwrap()..];
    let number = &number[..number.find("</p:sp>").unwrap()];
    assert!(
        number.contains(r#"type="slidenum"><a:rPr lang="en-GB"/><a:t>2</a:t>"#),
        "{number}"
    );
}

#[test]
fn what_a_footer_cannot_show_is_warned_of() {
    let styles = MASTER.replace(
        "body  { font-size: 20pt; }",
        "body  { font-size: 20pt; }\n  footer { content: \"Page \" counter(slide); }",
    );
    let world = world(&styles, "== One\n\nText.\n");
    let (parts, messages) = compile(&world);
    assert!(
        messages
            .iter()
            .any(|m| m.contains("a PowerPoint footer shows text")),
        "{messages:?}"
    );
    let slide = part(&parts, "ppt/slides/slide1.xml");
    assert!(slide.contains("<a:t>Page </a:t>"), "{slide}");
}

#[test]
fn a_footer_shows_one_slide_number() {
    // #1067: PowerPoint's slide-number placeholder holds one number, so a
    // second, and the words that lead to it, are left out with a warning;
    // words beside the number stay
    // with it, and a title is never split at a separator inside it.
    let styles = MASTER.replace(
        "body  { font-size: 20pt; }",
        "body  { font-size: 20pt; }\n  footer { content: field(doc.title) \" Slide \" slide-number() \" of \" page-number(); }",
    );
    let world = world(
        &styles,
        "#doc(title: [Waves | Part 1])\n\n== One\n\nText.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(
        messages
            .iter()
            .any(|m| m.contains("shows the slide number once")),
        "{messages:?}"
    );
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let ftr = &slide[slide.find(r#"type="ftr""#).unwrap()..];
    let ftr = &ftr[..ftr.find("</p:sp>").unwrap()];
    assert!(ftr.contains("<a:t>Waves | Part 1</a:t>"), "{ftr}");
    let number = &slide[slide.find(r#"type="sldNum""#).unwrap()..];
    let number = &number[..number.find("</p:sp>").unwrap()];
    assert!(number.contains("<a:t>Slide </a:t>"), "{number}");
    assert!(!number.contains(" of"), "{number}");
    assert_eq!(number.matches("slidenum").count(), 1, "{number}");
}

#[test]
fn a_footer_s_look_and_missing_fields_are_warned_of() {
    let styles = MASTER.replace(
        "body  { font-size: 20pt; }",
        "body  { font-size: 20pt; }\n  footer { font-size: 9pt; content: field(doc.subject) \"x\"; }",
    );
    let world = world(&styles, "== One\n\nText.\n");
    let (parts, messages) = compile(&world);
    assert!(
        messages
            .iter()
            .any(|m| m.contains("takes its look from the master")),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("gives no such field")),
        "{messages:?}"
    );
    let slide = part(&parts, "ppt/slides/slide1.xml");
    assert!(slide.contains("<a:t>x</a:t>"), "{slide}");
}

/// The slide master's footer prints what the document says of itself
/// (D-2053-1).
#[test]
fn a_footer_prints_the_document_s_own_fields() {
    let styles = MASTER.replace(
        "body  { font-size: 20pt; }",
        "body  { font-size: 20pt; }\n  footer { content: field(doc.course); }",
    );
    let world = world(&styles, "#doc(course: [Physics A])\n\n== One\n\nText.\n");
    let (parts, messages) = compile(&world);
    assert!(
        !messages.iter().any(|m| m.contains("field")),
        "{messages:?}"
    );
    let slide = part(&parts, "ppt/slides/slide1.xml");
    assert!(slide.contains("<a:t>Physics A</a:t>"), "{slide}");
}

#[test]
fn a_header_and_body_template_is_grouped_shapes() {
    // SPEC §5.3: an element shown with a template of a header and a body
    // is grouped shapes, its box and its header's, with their fills and
    // borders, placed where layout puts it.
    let styles = format!(
        "{MASTER}\nexample {{ padding: 3mm 4mm; border-left: 1.5pt solid #1f5fa8; \
         background: #e8eef7; }}\n\
         example header {{ background: #1f5fa8; color: #ffffff; }}\n\
         render example {{ header: row(strong(term() \" \" counter())); \
         body: slot(statement) slot(solution); }}\n"
    );
    let world = world(
        &styles,
        "#element example() {\n  kind: block\n  body: slots(statement: blocks, solution: blocks)\n  \
         counter: auto\n  ref-key: \"example\"\n  words: (en: \"Example\")\n}\n\n\
         == Motion\n\nBefore.\n\n\
         #example[\n  #statement[A ball is dropped.]\n  #solution[Use the equations of motion.]\n]\n",
    );
    let (parts, messages) = compile(&world);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    assert!(slide.contains("<p:grpSp>"), "{slide}");
    assert!(
        slide.contains(r#"name="project.example""#) || slide.contains(r#"name="example""#),
        "{slide}"
    );
    // The header's text and fill, and the body's text, fill and left border.
    let group = &slide[slide.find("<p:grpSp>").unwrap()..slide.find("</p:grpSp>").unwrap()];
    assert!(group.contains("Example 1"), "{group}");
    assert!(group.contains("A ball is dropped."), "{group}");
    assert!(group.contains("Use the equations of motion."), "{group}");
    assert!(group.contains(r#"<a:srgbClr val="E8EEF7"/>"#), "{group}");
    assert!(group.contains(r#"<a:srgbClr val="1F5FA8"/>"#), "{group}");
    assert!(group.contains(r#"<a:prstGeom prst="line">"#), "{group}");
    // None of it is in the body placeholder.
    let body = &slide[..slide.find("<p:grpSp>").unwrap()];
    assert!(!body.contains("A ball is dropped."), "{body}");
    assert!(body.contains("Before."), "{body}");
    assert!(
        !messages.iter().any(|m| m.contains("example")),
        "{messages:?}"
    );
}

#[test]
fn a_grouped_header_keeps_the_slide_title_and_transparency() {
    // A transparent background is no fill, not white; and an element
    // whose header holds the slide's title is not grouped (SPEC §11.3).
    let element = "#element example() {\n  kind: block\n  body: slots(statement: blocks)\n  \
                   counter: auto\n  ref-key: \"example\"\n  words: (en: \"Example\")\n}\n\n";
    let template = "render example { header: row(strong(term() \" \" counter())); \
                    body: slot(statement); }\n";
    let styles = format!(
        "{MASTER}\nexample {{ background: #e8eef7; border: 1pt dashed #1f5fa8; }}\n\
         example header {{ background: #1f5fa800; }}\n{template}"
    );
    let plain = world(
        &styles,
        &format!("{element}== Motion\n\n#example[\n  #statement[A ball is dropped.]\n]\n"),
    );
    let (parts, _) = compile(&plain);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let group = &slide[slide.find("<p:grpSp>").expect(slide)..];
    assert!(!group.contains(r#"val="FFFFFF""#), "{group}");
    // The header has no fill and no line; the element's dashed border
    // is its whole outline.
    assert_eq!(group.matches("<a:noFill/>").count(), 2, "{group}");
    assert!(group.contains(r#"<a:prstDash val="dash"/>"#), "{group}");

    let styles = format!(
        "{MASTER}\nexample {{ background: #e8eef7; }}\n\
         example header row {{ slide-role: title; }}\n{template}"
    );
    let titled = world(
        &styles,
        &format!("{element}#slide[#example[\n  #statement[A ball is dropped.]\n]]\n"),
    );
    let (parts, _) = compile(&titled);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    // Its box stands behind its text and the title (#1731).
    assert_eq!(slide.matches("<p:grpSp>").count(), 1, "{slide}");
    assert!(slide.contains("name=\"example backdrop\""), "{slide}");
}

#[test]
fn a_grouped_element_may_hold_a_table_and_stays_text_in_a_cell() {
    // A table in a slot is the element's content, not its template's: the
    // element is still grouped, the table placed over it. In a table cell,
    // which holds text only, the element is its text, where the grid is
    // asked to be a table.
    let element = "#element example() {\n  kind: block\n  body: slots(statement: blocks)\n  \
                   counter: auto\n  ref-key: \"example\"\n  words: (en: \"Example\")\n}\n\n";
    let styles = format!(
        "{MASTER}\nexample {{ background: #e8eef7; }}\n\
         render example {{ header: row(strong(term() \" \" counter())); \
         body: slot(statement); }}\n"
    );
    let with_table = world(
        &styles,
        &format!(
            "{element}== Motion\n\n#example[\n  #statement[\n    Data:\n\n    \
             #grid[\n      | t | s |\n      | 1 | 5 |\n    ]\n  ]\n]\n"
        ),
    );
    let (parts, _) = compile(&with_table);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let group = slide.find("<p:grpSp>").expect(slide);
    let table = slide.find("<p:graphicFrame>").expect(slide);
    assert!(group < table, "{slide}");

    let in_cell = world(
        &format!("{styles}grid {{ pptx-grid: table; }}\n"),
        &format!(
            "{element}== Motion\n\n#grid[\n  | #example[#statement[A ball is dropped.]] | b |\n]\n"
        ),
    );
    let (parts, _) = compile(&in_cell);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    assert!(!slide.contains("<p:grpSp>"), "{slide}");
    assert!(slide.contains("A ball is dropped."), "{slide}");
}

/// A dynamic element keeps its reserved box in PowerPoint too (SPEC
/// §10.5, #915): after what it shows, a no-break space whose character
/// spacing makes up the box's width, at the box's height where that is
/// taller than its text.
#[test]
fn a_dynamic_element_keeps_its_reserved_box() {
    let world = world(
        "countdown { reserve: (4cm, 30pt); }\n",
        "#slide[\n  Left #countdown(5min) right.\n]\n",
    );
    let (parts, _) = compile(&world);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let spacer = slide
        .split("<a:r>")
        .find(|run| run.contains("<a:t>\u{a0}</a:t>"))
        .unwrap_or_else(|| panic!("no spacer run in {slide}"));
    assert!(spacer.contains("sz=\"3000\""), "the box's height: {spacer}");
    let spc: f64 = spacer
        .split("spc=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("no spacing in {spacer}"));
    // 4cm, less `05:00` and the no-break space itself: between 2cm and 4cm.
    assert!(spc > 5_669.0 && spc < 11_339.0, "spacing {spc}");
    // Without a box larger than its text, no spacer.
    let (parts, _) = compile(&world_plain());
    assert!(!part(&parts, "ppt/slides/slide1.xml").contains("<a:t>\u{a0}</a:t>"));
}

fn world_plain() -> World {
    world("", "#slide[\n  Left #countdown(5min) right.\n]\n")
}

/// #1047: a `:step` rule restyles on its step a lone quantity, an
/// inline formula and a display formula, as it does text (SPEC §10.4).
#[test]
fn step_rules_restyle_quantities_and_formulas() {
    let styles = format!(
        "{MASTER}\nemph:step(2) {{ color: #c0392b; font-weight: bold; font-style: normal; }}\n\
         math:step(2) {{ color: #c0392b; }}\n"
    );
    let world = world(
        &styles,
        "#slide[\n  == Mass\n\n  First. #pause Then.\n\n  \
         A mass of _#qty(3, \"kg\")_ and _$x^2$_.\n\n  $ E = m c^2 $\n]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let first = part(&parts, "ppt/slides/slide1.xml");
    let second = part(&parts, "ppt/slides/slide2.xml");
    let red = r#"<a:srgbClr val="C0392B"/>"#;
    assert!(!first.contains(red), "{first}");
    // The quantity's run, in the step's colour and bold.
    let kg = &second[..second.find("kg</a:t>").expect("the quantity")];
    let kg = &kg[kg.rfind("<a:r>").unwrap()..];
    assert!(kg.contains(red) && kg.contains("b=\"1\""), "{kg}");
    // The formula, in the step's colour and bold with its text, which the
    // display is not.
    let maths = |slide: &'_ str| {
        let maths = slide.split("<a14:m ").skip(1);
        let maths = maths.map(|math| math.split("</a14:m>").next().unwrap().to_owned());
        maths.collect::<Vec<_>>()
    };
    let sty = r#"<m:sty m:val="bi"/>"#;
    let [inline, display] = &maths(second)[..] else {
        panic!("two formulas: {second}")
    };
    assert!(inline.contains(red) && inline.contains(sty), "{inline}");
    assert!(!display.contains(sty), "{display}");
    assert!(maths(first).iter().all(|math| !math.contains(sty)));
}

/// Formulas are bold on the steps that make their text bold, and light on
/// those that make it light (D-2056-1, #2056).
#[test]
fn formulas_take_the_weight_of_their_text_on_each_step() {
    let bold_on = |rules: &str, body: &str| {
        let world = world(
            &format!("{MASTER}\n{rules}\n"),
            &format!("#slide[\n  == Mass\n\n  First. #pause Then.\n\n  {body}\n]\n"),
        );
        let (parts, messages) = compile(&world);
        assert!(messages.is_empty(), "{messages:?}");
        [1, 2].map(|n| {
            let slide = part(&parts, &format!("ppt/slides/slide{n}.xml"));
            let run = |text: &str, open: &str| {
                let at = slide
                    .find(text)
                    .unwrap_or_else(|| panic!("{text}: {slide}"));
                slide[slide[..at].rfind(open).unwrap()..at].contains(" b=\"1\"")
            };
            [run(">x</m:t>", "<m:r>"), run("kg</a:t>", "<a:r>")]
        })
    };
    let body = "_At $x = 2$ and #qty(3, \"kg\")_.";
    let light = "emph { font-weight: bold; }\nemph:step(2) { font-weight: 400; }";
    assert_eq!(bold_on(light, body), [[true; 2], [false; 2]]);
    let alert = "alert { emphasis-effect: bold; }";
    let body = "#alert(on: \"2\")[At $x = 2$ and #qty(3, \"kg\")].";
    assert_eq!(bold_on(alert, body), [[false; 2], [true; 2]]);
    let kept = format!("{alert}\nmath {{ math-weight: regular; }}");
    assert_eq!(bold_on(&kept, body), [[false; 2], [false, true]]);
}

/// An alert that bolds a paragraph is one effect on it, which leaves its
/// formulas light: where they turn bold with it, the step is a slide of its
/// own (D-2056-1).
#[test]
fn a_bold_effect_is_for_paragraphs_whose_formulas_stay_light() {
    let slides = |rules: &str| {
        let world = world(
            &format!("{MASTER}\nalert {{ emphasis-effect: bold; }}\n{rules}\n"),
            "#slide[\n  == Mass\n\n  #alert(on: \"2\")[At $x = 2$ it stops.]\n]\n",
        );
        let (parts, messages) = compile(&world);
        assert!(messages.is_empty(), "{messages:?}");
        let slides = parts
            .iter()
            .filter(|(name, _)| name.starts_with("ppt/slides/slide"));
        let bold = |xml: &str| {
            xml.contains(r#"presetClass="emph" presetID="15""#)
                || xml.contains(r#"presetID="15" presetClass="emph""#)
        };
        let effects = parts
            .iter()
            .filter(|(name, xml)| name.starts_with("ppt/slides/slide") && bold(xml));
        (slides.count(), effects.count())
    };
    assert_eq!(slides(""), (2, 0));
    assert_eq!(slides("math { math-weight: regular; }"), (1, 1));
}

/// A light formula in a bold body says that it is light (D-2056-1).
#[test]
fn a_light_formula_in_a_bold_placeholder_is_light() {
    let rules =
        "slide-master \"M\" { body { font-weight: bold; } }\nmath { math-weight: regular; }\n";
    let world = world(rules, "#slide[\n  == Mass\n\n  At $x = 2$ it stops.\n]\n");
    let (parts, _) = compile(&world);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let at = slide.find(">x</m:t>").expect("the formula");
    let run = &slide[slide[..at].rfind("<m:r>").unwrap()..at];
    assert!(run.contains(" b=\"0\""), "{run}");
}

#[test]
fn a_slide_body_in_one_column_set_takes_powerpoints_columns() {
    // A column set on a slide (SPEC §13.2, #120): `numCol` on the body's
    // text where the set holds all of it; one column, with a warning,
    // where it holds only part of it.
    let element = "#element notes() {\n  kind: block\n  body: blocks\n}\n\n";
    let world = world(
        &format!("{MASTER}\n.two {{ columns: 2; column-gap: 10mm; }}"),
        &format!(
            "{element}== Whole\n\n#notes(class: \"two\")[\nOne paragraph.\n\nAnother.\n]\n\n\
             == Part\n\nAn introduction.\n\n#notes(class: \"two\")[\nOne.\n\nTwo.\n]\n"
        ),
    );
    let (parts, messages) = compile(&world);
    let first = part(&parts, "ppt/slides/slide1.xml");
    // 10mm, in twentieths of a point (567), in EMU.
    assert!(
        first.contains(r#"<a:bodyPr numCol="2" spcCol="360045">"#),
        "{first}"
    );
    let second = part(&parts, "ppt/slides/slide2.xml");
    assert!(!second.contains("numCol"), "{second}");
    assert!(
        messages
            .iter()
            .any(|m| m.contains("PowerPoint sets this slide's body in one column")),
        "{messages:?}"
    );
}

#[test]
fn a_short_column_set_on_a_slide_is_one_column() {
    // As in the PDF: a set that `column-min-lines` makes one column takes no
    // `numCol`, whatever it holds of the slide, and a longer one does (SPEC
    // §13.2, D-1344-3).
    let element = "#element notes() {\n  kind: block\n  body: blocks\n}\n\n";
    let long = "Another paragraph of the set, which goes on. ".repeat(12);
    let styles = |rules: &str| {
        format!("{MASTER}\n.two {{ column-gap: 10mm; {rules} }}\n.across {{ column-span: all; }}")
    };
    let short = format!(
        "{element}== Whole\n\n#notes(class: \"two\")[\nOne paragraph.\n\n\
         #notes(class: \"across\")[Across.]\n\nAnother.\n]\n\n\
         == Part\n\nAn introduction.\n\n#notes(class: \"two\")[\nOne.\n\nTwo.\n]\n\n\
         A word after it.\n"
    );
    let two = styles("columns: 2; column-min-lines: 4;");
    let (parts, messages) = compile(&world(&two, &short));
    assert!(messages.is_empty(), "{messages:?}");
    let (plain, _) = compile(&world(&styles(""), &short));
    for ((name, set), (_, plain)) in parts.iter().zip(&plain) {
        assert_eq!(set, plain, "{name}");
    }
    let long = format!("{short}\n== Long\n\n#notes(class: \"two\")[\nOne.\n\n{long}\n]\n");
    let (parts, _) = compile(&world(&two, &long));
    let has = |slide| part(&parts, slide).contains("numCol=\"2\"");
    assert!(!has("ppt/slides/slide1.xml") && !has("ppt/slides/slide2.xml"));
    assert!(has("ppt/slides/slide3.xml"));
}

#[test]
fn a_tall_block_that_starts_a_short_column_set_keeps_its_leading() {
    // Its leading stands inside its box, as outside a set (D-1344-3).
    let element = "#element notes() {\n  kind: block\n  body: blocks\n}\n\n\
                   #element line() {\n  kind: block\n  body: inline\n}\n\n";
    let body = format!(
        "{element}== Part\n\nAn introduction.\n\n#notes(class: \"two\")[\n\
         #line(class: \"tall\")[One.]\n\nTwo.\n]\n"
    );
    let slide = |rules: &str| {
        let sheet = format!(
            "{MASTER}\ndoc {{ leading: 10pt; }}\n.two {{ column-gap: 10mm; {rules} }}\n\
             .tall {{ min-height: 30pt; }}"
        );
        part(&compile(&world(&sheet, &body)).0, "ppt/slides/slide1.xml").to_owned()
    };
    let short = slide("columns: 2; column-min-lines: 5;");
    assert_eq!(short, slide(""));
}

/// The body's text box on a slide: its top, its height and its `a:bodyPr`.
fn column_box(slide: &str) -> Option<(i64, i64, String)> {
    let shape = slide
        .split("<p:sp>")
        .find(|shape| shape.contains("numCol="))?;
    let settings = shape.split("<a:bodyPr").nth(1)?.split("</a:bodyPr>").next();
    shape.contains("<a:off ").then(|| {
        let (y, height) = (attr(shape, "<a:off ", "y"), attr(shape, "<a:ext ", "cy"));
        (y, height, settings.unwrap_or_default().to_owned())
    })
}

/// How tall a text box is, in EMU, that holds `lines` of the body's 20pt
/// text, each a block, as far apart as layout's: 114.3% of PowerPoint's
/// 24pt (D-1960-1).
fn box_of(lines: i64) -> i64 {
    lines * LINE + 2 * 45_720
}

/// One such line, in EMU.
const LINE: i64 = 24 * 1_143 * 127 / 10;

const COLS: &str = "#element cols() { kind: block }\n\n";

/// The slides of `body`, whose `cols` are in two columns, with lines and
/// blocks that have no space between them.
fn slides_in_columns(rules: &str, body: &str) -> Vec<String> {
    let sheet = format!(
        "{MASTER}\ndoc {{ font-size: 20pt; leading: 0pt; }}\n\
         paragraph {{ space-before: 0pt; space-after: 0pt; }}\n\
         cols {{ columns: 2; column-gap: 10mm; }}\n{rules}"
    );
    let (parts, messages) = compile(&world(&sheet, &format!("{COLS}{body}")));
    assert!(messages.is_empty(), "{messages:?}");
    let mut slides: Vec<(usize, String)> = parts
        .iter()
        .filter_map(|(name, text)| {
            let n = name
                .strip_prefix("ppt/slides/slide")?
                .strip_suffix(".xml")?;
            Some((n.parse().ok()?, text.clone()))
        })
        .collect();
    slides.sort();
    slides.into_iter().map(|(_, text)| text).collect()
}

#[test]
fn a_text_box_in_columns_is_as_tall_as_its_columns_and_grows() {
    // PowerPoint fills a column to the foot of its box, and shares text out
    // over the columns of a box shorter than it (D-1902-1).
    let slides = slides_in_columns(
        "",
        "== Four\n\n#cols[\nOne\n\nTwo\n\nThree\n\nFour\n]\n\n\
         == Five\n\n#cols[\nOne\n\nTwo\n\nThree\n\nFour\n\nFive\n]\n\n\
         == Plain\n\nOne\n",
    );
    for (slide, lines) in slides.iter().zip([2, 3]) {
        let (_, height, settings) = column_box(slide).expect("a box of its own");
        assert_eq!(height, box_of(lines), "{slide}");
        assert!(settings.contains("<a:spAutoFit/>"), "{settings}");
    }
    assert!(!slides[2].contains("spAutoFit"), "{}", slides[2]);
}

#[test]
fn text_filled_in_order_or_shrunk_keeps_its_tall_box() {
    let long = "A paragraph of the set, which goes on.\n\n".repeat(60);
    let slides = slides_in_columns(
        ".order { column-fill: auto; }",
        &format!(
            "== Order\n\n#cols(class: \"order\")[\nOne\n\nTwo\n]\n\n\
             == Long\n\n#cols[\n{long}\n]\n"
        ),
    );
    for slide in &slides {
        assert!(slide.contains("numCol=\"2\""), "{slide}");
        assert!(!slide.contains("spAutoFit"), "{slide}");
    }
}

#[test]
fn a_text_box_in_columns_stays_where_its_slide_aligns_it() {
    let body = "== Four\n\n#cols[\nOne\n\nTwo\n\nThree\n\nFour\n]\n";
    let at = |align: &str| {
        let rule = format!("slide {{ align-content: {align}; }}");
        column_box(&slides_in_columns(&rule, body)[0]).expect("a box of its own")
    };
    let (start, center, end) = (at("start"), at("center"), at("end"));
    assert_eq!(start.1, box_of(2));
    assert_eq!((start.1, start.1), (center.1, end.1));
    // Half as far down its area in the middle as at the foot: the area
    // starts 118.8pt down, PowerPoint's inset above it. At the start it
    // stands where layout sets it, right under the title (D-1969-1).
    let area = 1_463_040;
    assert!(((center.0 - area) * 2 - (end.0 - area)).abs() <= 2);
    assert!(start.0 < area);
    assert!(center.2.contains("anchor=\"ctr\"") && end.2.contains("anchor=\"b\""));
}

#[test]
fn the_steps_of_a_slide_in_columns_share_one_box() {
    // Steps PowerPoint plays on one slide have the box of the fullest.
    let steps = "== Steps\n\n#cols[\nOne\n\nTwo\n\n\
                 #only(\"2-\")[Three\n\nFour]\n]\n";
    let slides = slides_in_columns("", steps);
    assert_eq!(slides.len(), 1);
    assert_eq!(column_box(&slides[0]).map(|b| b.1), Some(box_of(2)));
    assert!(slides[0].contains("<p:timing"), "{}", slides[0]);
}

#[test]
fn a_set_that_enters_on_a_later_step_has_its_box() {
    let steps = "== Steps\n\n#only(\"2-\")[#cols[\nOne\n\nTwo\n\nThree\n\nFour\n]]\n";
    let slides = slides_in_columns("", steps);
    assert_eq!(slides.len(), 1);
    assert_eq!(column_box(&slides[0]).map(|b| b.1), Some(box_of(2)));
}

#[test]
fn steps_on_slides_of_their_own_have_boxes_of_their_own() {
    // The drawing the second step changes has no native effect of its own,
    // so each step is a slide.
    let steps = "== Steps\n\n#cols[\nOne\n\nTwo\n\n\
                 #only(\"2-\")[Three\n\nFour]\n]\n\n\
                 #draw(unit: 1cm, alt: \"An arrow.\")[\n  #arrow((0, 0), (2, 0))\n  \
                 #only(\"2-\")[#arrow((0, 0), (0, 2))]\n]\n";
    let slides = slides_in_columns("", steps);
    let heights: Vec<_> = slides.iter().map(|s| column_box(s).map(|b| b.1)).collect();
    assert_eq!(heights, [Some(box_of(1)), Some(box_of(2))]);
}

#[test]
fn text_beside_a_drawing_among_its_columns_keeps_its_tall_box() {
    let draw = "#draw(unit: 1cm, alt: \"An arrow.\")[#arrow((0, 0), (2, 1))]";
    let body = format!("== Drawing\n\n#cols[\nOne\n\n{draw}\n\nTwo\n\nThree\n\nFour\n\nFive\n]\n");
    let slides = slides_in_columns("", &body);
    assert!(slides[0].contains("numCol=\"2\""), "{}", slides[0]);
    assert!(!slides[0].contains("spAutoFit"), "{}", slides[0]);

    // On every step of a slide, one of which shows it.
    let body = format!(
        "== Drawing\n\n#cols[\nOne\n\n#only(\"2-\")[{draw}]\n\nTwo\n\nThree\n\nFour\n\nFive\n]\n"
    );
    for slide in slides_in_columns("", &body) {
        assert!(slide.contains("numCol=\"2\""), "{slide}");
        assert!(!slide.contains("spAutoFit"), "{slide}");
    }
}

#[test]
fn an_area_in_columns_is_as_tall_as_its_columns() {
    let slides = slides_in_columns(
        "slide-layout \"Two\" { title: area(5%, 5%, 90%, 15%); body: area(5%, 22%, 40%, 70%); \
         aside: area(50%, 22%, 45%, 70%); }\nslide { slide-layout: \"Two\"; }\n\
         .aside { slide-area: aside; }",
        "== Area\n\nText.\n\n#cols(class: \"aside\")[\nOne\n\nTwo\n\nThree\n]\n",
    );
    let (_, height, settings) = column_box(&slides[0]).expect("a box of its own");
    assert_eq!(height, box_of(2));
    assert!(settings.contains("<a:spAutoFit/>"), "{settings}");
}

#[test]
fn a_paragraph_that_starts_a_column_has_the_space_of_the_others() {
    // PowerPoint drops it at the top of a column, and an edit may move the
    // paragraph down one.
    let slides = slides_in_columns(
        "paragraph { space-before: 6pt; }",
        "== Columns\n\n#cols[\nOne\n\nTwo\n\nThree\n\nFour\n]\n",
    );
    let above = |text: &str| properties_of(&slides[0], text);
    assert_eq!(above("Three"), above("Four"));
    assert_eq!(above("Two"), above("Three"));
}

/// What a slide writes before the text of the paragraph that holds `text`.
fn properties_of(slide: &str, text: &str) -> String {
    let mut paragraphs = slide.split("<a:p>");
    let paragraph = paragraphs.find(|p| p.contains(&format!("<a:t>{text}<")));
    let paragraph = paragraph.unwrap_or_else(|| panic!("{text}: {slide}"));
    paragraph.split("<a:r>").next().unwrap_or("").to_owned()
}

#[test]
fn a_paragraph_that_starts_a_column_on_one_step_has_its_space_on_all() {
    // `Two` starts the second column on the first step only.
    let slides = slides_in_columns(
        "paragraph { space-before: 6pt; }\ngap { space-before: 20pt; }",
        "#element gap() { kind: block }\n\n== Steps\n\n#cols[\nOne\n\n#gap[Two]\n\n\
         #only(\"2-\")[Three\n\nFour\n\nFive]\n]\n",
    );
    assert_eq!(slides.len(), 1, "one slide with clicks");
    assert!(slides[0].contains("<p:timing"), "{}", slides[0]);
}

#[test]
fn room_kept_for_a_formula_is_not_the_space_of_a_column() {
    // The space above `Two` holds the formula; `Four` starts a column.
    let slides = slides_in_columns(
        "paragraph { space-before: 6pt; }",
        "== Formula\n\n#cols[\nOne\n\n$ x^2 $\n\nTwo\n\nThree\n\nFour\n\nFive\n\nSix\n\nSeven\n]\n",
    );
    let slide = &slides[0];
    let two = properties_of(slide, "Two");
    for text in ["Three", "Four", "Five", "Six", "Seven"] {
        let properties = properties_of(slide, text);
        assert!(
            !properties.contains("spcBef") || properties != two,
            "{text}: {properties}"
        );
    }
}

#[test]
fn sets_one_below_the_other_share_a_box_as_tall_as_their_text_needs() {
    // PowerPoint sets the two as one text: a tall line and one, then three.
    let slides = slides_in_columns(
        ".big { font-size: 30pt; }",
        "== Sets\n\n#cols[\n#strong(class: \"big\")[One]\n\nTwo\n]\n\n\
         #cols[\nThree\n\nFour\n\nFive\n]\n",
    );
    let (_, height, settings) = column_box(&slides[0]).expect("a box of its own");
    assert_eq!(height, box_of(3), "{}", slides[0]);
    assert!(settings.contains("<a:spAutoFit/>"), "{settings}");
}

#[test]
fn larger_words_make_a_box_in_columns_taller() {
    let slides = slides_in_columns(
        ".big { font-size: 30pt; }",
        "== Large\n\n#cols[\nA #strong(class: \"big\")[large] word\n\nTwo\n]\n",
    );
    let (_, height, _) = column_box(&slides[0]).expect("a box of its own");
    // One line half as tall again.
    assert!((height - box_of(1) - LINE / 2).abs() <= 1, "{height}");
}

#[test]
fn areas_shown_on_different_steps_have_their_own_heights() {
    let slides = slides_in_columns(
        "slide-layout \"Two\" { title: area(5%, 5%, 90%, 15%); body: area(5%, 22%, 25%, 70%); \
         left: area(32%, 22%, 30%, 70%); right: area(65%, 22%, 30%, 70%); }\n\
         slide { slide-layout: \"Two\"; }\n\
         .left { slide-area: left; }\n.right { slide-area: right; }",
        "== Areas\n\nText.\n\n\
         #only(\"1\")[#cols(class: \"left\")[\nOne\n\nTwo\n]]\n\n\
         #only(\"2-\")[#cols(class: \"right\")[\nThree\n\nFour\n\nFive\n]]\n",
    );
    let heights: Vec<i64> = slides
        .iter()
        .flat_map(|slide| slide.split("<p:sp>"))
        .filter_map(|shape| column_box(&format!("<p:sp>{shape}")).map(|b| b.1))
        .collect();
    assert_eq!(heights, [box_of(1), box_of(2)]);
}

/// How wide the text in columns of each slide is that has a place of its
/// own.
fn widths_in_columns(parts: &[(String, String)]) -> Vec<i64> {
    let slides = parts
        .iter()
        .filter(|(name, _)| name.starts_with("ppt/slides/slide"));
    slides
        .flat_map(|(name, _)| part(parts, name).split("<p:sp>").skip(1))
        .filter(|shape| shape.contains("numCol=") && shape.contains("<a:off "))
        .map(|shape| attr(shape, "<a:ext ", "cx"))
        .collect()
}

#[test]
fn a_step_with_a_short_column_set_keeps_the_text_as_wide_as_the_set() {
    // The slide has the set in columns, and its second step, which leaves
    // the long paragraph out, in one (D-1344-3), though what is left is
    // narrower than the set.
    let element = "#element notes() {\n  kind: block\n  body: blocks\n}\n\n";
    let long = "Another paragraph of the set, which goes on. ".repeat(12);
    let body = format!(
        "{element}== Steps\n\n#notes(class: \"two\")[\n#notes(class: \"fill\")[One.]\n\n\
         #only(\"1\")[{long}]\n]\n\n\
         #draw(unit: 1cm, alt: \"An arrow.\")[\n  #arrow((0, 0), (2, 0))\n  \
         #only(\"2-\")[#arrow((0, 0), (0, 2))]\n]\n"
    );
    for fill in ["", "width: 40%;"] {
        let sheet = format!(
            "{MASTER}\n.two {{ columns: 2; column-gap: 10mm; column-min-lines: 4; }}\n\
             .fill {{ background: #eeeeff; {fill} }}\ndraw {{ export-as: native; }}"
        );
        let widths = widths_in_columns(&compile(&world(&sheet, &body)).0);
        assert_eq!(widths.len(), 2, "{widths:?}");
        // Less than a hundredth of a point apart.
        assert!((widths[0] - widths[1]).abs() < 127, "{fill} {widths:?}");
    }
}

#[test]
fn pictures_below_a_short_column_set_are_fitted_as_below_plain_text() {
    // The leading above the set's first line is not taken off twice.
    let element = "#element notes() {\n  kind: block\n  body: blocks\n}\n\n";
    let body = format!(
        "{element}== Tall\n\n#notes(class: \"two\")[One.]\n\n\
         #draw(unit: 1cm, alt: \"A tall arrow.\")[#arrow((0, 0), (0, 20))]\n"
    );
    let height = |rules: &str| {
        let sheet = format!("{MASTER}\ndoc {{ leading: 20pt; }}\n.two {{ {rules} }}\n");
        let (parts, _) = compile(&world(&sheet, &body));
        let slide = part(&parts, "ppt/slides/slide1.xml");
        let picture = &slide[slide.find("<p:pic>").expect("a picture")..];
        attr(picture, "<a:ext ", "cy")
    };
    let (short, plain) = (height("columns: 2; column-min-lines: 6;"), height(""));
    assert_eq!(short, plain);
}

#[test]
fn columns_in_a_short_column_set_are_as_wide_as_the_set() {
    let element = "#element notes() {\n  kind: block\n  body: blocks\n}\n\n";
    let long = "Another paragraph of the set, which goes on. ".repeat(12);
    let body = format!(
        "{element}== Nested\n\n#notes(class: \"outer\")[\n#notes(class: \"inner\")[\n\
         #notes(class: \"fill\")[{long}]\n]\n]\n"
    );
    let widths = |outer: &str, inner: &str| {
        let sheet = format!(
            "{MASTER}\n.outer {{ {outer} }}\n.inner {{ columns: 3; column-gap: 10mm; {inner} }}\n\
             .fill {{ background: #eeeeff; }}"
        );
        widths_in_columns(&compile(&world(&sheet, &body)).0)
    };
    let nested = widths("columns: 2; column-min-lines: 100;", "");
    assert_eq!(nested.len(), 1);
    assert_eq!(nested, widths("", ""));
    // And so is a set in columns that holds only a short one.
    let long = widths("columns: 2; column-gap: 10mm;", "column-min-lines: 100;");
    assert_eq!(long.len(), 1);
    assert!((long[0] - nested[0]).abs() < 127, "{long:?} {nested:?}");
}

#[test]
fn a_reference_to_a_written_section_shows_its_heading_s_number() {
    // #1251: a label on a written section names its heading.
    let world = world(
        &format!("{MASTER}heading {{ numbering: \"1\"; }}\n"),
        "== Motion\n\n#section(class: \"box\")[=== Notes\n\nn] <notes>\n\nSee @notes.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(
        messages.iter().all(|m| !m.contains("notes")),
        "{messages:?}"
    );
    let slide = part(&parts, "ppt/slides/slide1.xml");
    assert!(slide.contains("Section\u{a0}0.1.1<"), "{slide}");
}

#[test]
fn a_native_drawing_shows_what_each_step_shows() {
    // #1243: each step slide's group of shapes holds only what that step
    // shows (SPEC §9.4, §10.4): a primitive left out by `#only` or hidden
    // by `#uncover` is not drawn, and the rest stay where they were.
    let world = world(
        &format!("{MASTER}draw {{ export-as: native; }}\n"),
        "== Forces\n\n\
         #draw(unit: 1cm, alt: \"Two arrows.\")[\n\
         \x20 #arrow((0, 0), (2, 0), class: \"first\")\n\
         \x20 #only(\"2-\")[#arrow((0, 0), (0, 2), class: \"second\")]\n\
         \x20 #uncover(\"3-\")[#arrow((0, 0), (2, 2), class: \"third\")]\n\
         ]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // The steps swap the drawing's groups on one slide where its frame
    // stays (#1402).
    let groups = deck_groups(&parts, "draw");
    assert_eq!(groups.len(), 3, "{groups:?}");
    let arrows = |n: usize| -> Vec<&str> {
        let slide = &groups[n - 1];
        ["arrow.first", "arrow.second", "arrow.third"]
            .into_iter()
            .filter(|name| slide.contains(&format!("name=\"{name}\"")))
            .collect()
    };
    assert_eq!(arrows(1), ["arrow.first"]);
    assert_eq!(arrows(2), ["arrow.first", "arrow.second"]);
    assert_eq!(arrows(3), ["arrow.first", "arrow.second", "arrow.third"]);
    // What `#uncover` hides keeps its space: the first arrow is at the
    // same place on steps 2 and 3, in a frame of the same place and size.
    // (Step 1 is laid out without what `#only` leaves out, as its PDF page
    // is, so its frame may differ: #1269.)
    let at = |n: usize| {
        let slide = &groups[n - 1];
        let group = &slide[slide.find("name=\"draw\"").unwrap()..];
        let frame = group[group.find("<a:off").unwrap()..][..60].to_owned();
        let from = slide.find("name=\"arrow.first\"").unwrap();
        let rest = &slide[from..];
        (frame, rest[rest.find("<a:off").unwrap()..][..60].to_owned())
    };
    assert_eq!(at(2), at(3));
}

#[test]
fn a_drawing_s_picture_shows_what_each_step_shows() {
    // #1261: a drawing exported as a picture is a picture of what each
    // step shows (SPEC §9.4, §10.4), in the same frame on every step.
    let world = world(
        MASTER,
        "== Forces\n\n\
         #draw(unit: 1cm, alt: \"Two arrows.\")[\n\
         \x20 #arrow((0, 0), (2, 0))\n\
         \x20 #only(\"2-\")[#arrow((0, 0), (0, 2))]\n\
         \x20 #uncover(\"3-\")[#arrow((0, 0), (2, 2))]\n\
         ]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // Each step's picture: its SVG's paths, and its frame. The steps swap
    // the drawing's pictures on one slide (#1293).
    assert_eq!(slide_count(&parts), 1);
    let pictures = deck_pictures(&parts);
    let picture = |n: usize| -> (usize, String) {
        let (svg, frame) = &pictures[n - 1];
        (svg.matches("<path").count(), frame.clone())
    };
    let (first, frame) = picture(1);
    let (second, frame_2) = picture(2);
    let (third, frame_3) = picture(3);
    // One arrow, then two, then three: each a line and a head.
    assert!(
        first > 0 && second > first && third > second,
        "{first} {second} {third}"
    );
    assert_eq!(second - first, third - second);
    assert_eq!(frame, frame_2);
    assert_eq!(frame, frame_3);
}

#[test]
fn a_native_drawing_enters_and_swaps_as_a_whole_group() {
    // #1402: PowerPoint plays effects on a whole group as on a shape, so a
    // drawing written as shapes comes into view by its group's entrance
    // and a step that restyles part of one swaps its group, on one slide.
    let world = world(
        &format!(
            "{MASTER}draw {{ export-as: native; }}\n\
             arrow.late:step(2) {{ stroke-color: #2e8b57; }}\n"
        ),
        "== Forces\n\n\
         #uncover(\"2\")[#draw(unit: 1cm, alt: \"Entering.\")[#arrow((0, 0), (0, 3))]]\n\n\
         #draw(unit: 1cm, alt: \"Changing.\")[\n\
         \x20 #arrow((0, 0), (2, 0), class: \"late\")\n\
         ]\n\n\
         The text below it.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(slide_count(&parts), 1);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let groups = deck_groups(&parts, "draw");
    // Each group's id, and how many of the timing's effects name it.
    let id = |group: &str| {
        let at = group.find("<p:cNvPr id=\"").unwrap() + 13;
        group[at..at + group[at..].find('"').unwrap()].to_owned()
    };
    let described = |alt: &str| -> Vec<String> {
        groups
            .iter()
            .filter(|g| g.contains(&format!("descr=\"{alt}\"")))
            .map(|g| id(g))
            .collect()
    };
    let timing = &slide[slide.find("<p:timing>").expect("a timing")..];
    let on = |id: &str| timing.matches(&format!("<p:spTgt spid=\"{id}\"")).count();
    // The changing drawing and its copy, which fade out and in on the
    // click; the other drawing, which enters on it.
    let changing = described("Changing.");
    let entering = described("Entering.");
    assert_eq!((changing.len(), entering.len()), (2, 1), "{groups:?}");
    for group in changing.iter().chain(&entering) {
        assert!(on(group) >= 1, "{group} in {timing}");
        assert!(
            timing.contains(&format!("<p:bldP spid=\"{group}\"")),
            "{timing}"
        );
    }
    // No child of a group has an effect of its own.
    for group in &groups {
        for (at, _) in group.match_indices("<p:cNvPr id=\"").skip(1) {
            let at = at + 13;
            let child = &group[at..at + group[at..].find('"').unwrap()];
            assert_eq!(on(child), 0, "{child} in {timing}");
        }
    }
}

#[test]
fn a_backdrop_comes_into_view_with_its_text() {
    // #1402: a backdrop behind the body's text is a group, which enters
    // whole as its element's paragraph does, on one slide.
    let world = world(
        &format!(
            "{MASTER}render example {{ backdrop: shape(rect((0%, 0%), (100%, 100%)), \
             class: \"frame\"); }}\n\
             example > backdrop shape.frame {{ stroke: 1pt #ff0000; }}\n"
        ),
        "#element example() {\n  kind: block\n  body: blocks\n}\n\n\
         == Framed\n\n\
         First.\n\n\
         #uncover(\"2-\")[#example[Framed text.]]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(slide_count(&parts), 1);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let group = &slide[..slide
        .find("name=\"example backdrop\"")
        .expect("the backdrop's group")];
    let at = group.rfind("<p:cNvPr id=\"").unwrap() + 13;
    let id = &group[at..at + group[at..].find('"').unwrap()];
    let timing = &slide[slide.find("<p:timing>").expect("a timing")..];
    assert!(
        timing.contains(&format!("<p:spTgt spid=\"{id}\"")),
        "{id} in {timing}"
    );
}

#[test]
fn a_native_drawing_s_label_hides_what_its_step_hides() {
    // #1262: text a step hides in a label of a native drawing keeps its
    // place and shows nothing (SPEC §10.4).
    let world = world(
        &format!("{MASTER}draw {{ export-as: native; }}\n"),
        "== Forces\n\n\
         #draw(unit: 1cm, alt: \"A force.\")[\n\
         \x20 #arrow((0, 0), (3, 0), label: [Force #uncover(\"2-\")[Hidden]])\n\
         ]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // The label's runs: their text, and whether each shows.
    // The step swaps the drawing's group on one slide (#1402).
    assert_eq!(slide_count(&parts), 1);
    let groups = deck_groups(&parts, "draw");
    assert_eq!(groups.len(), 2, "{groups:?}");
    let runs = |n: usize| -> Vec<(String, bool)> {
        let slide = &groups[n - 1];
        let label = &slide[slide.find("name=\"arrow label\"").unwrap()..];
        label[..label.find("</p:txBody>").unwrap()]
            .split("<a:r>")
            .skip(1)
            .map(|run| {
                let at = run.find("<a:t>").unwrap();
                let text = &run[at + 5..run.find("</a:t>").unwrap()];
                (text.to_owned(), !run[..at].contains("<a:noFill/>"))
            })
            .collect()
    };
    // The same text on both steps, so it stands in the same place; the
    // first step shows none of what it hides.
    assert_eq!(
        runs(1),
        [("Force ".to_owned(), true), ("Hidden".to_owned(), false)]
    );
    assert_eq!(
        runs(2),
        [("Force ".to_owned(), true), ("Hidden".to_owned(), true)]
    );
}

#[test]
fn a_native_drawing_takes_its_steps_alerts_and_restyles() {
    // #1262: an `#alert` and a `:step` rule on a primitive change its shape
    // on its step slide only (SPEC §10.2, §10.4).
    let world = world(
        &format!(
            "{MASTER}draw {{ export-as: native; }}\n\
             alert {{ emphasis-effect: color(#c0392b); }}\n\
             arrow.late:step(3) {{ stroke-color: #2e8b57; }}\n"
        ),
        "== Forces\n\n\
         #draw(unit: 1cm, alt: \"Two arrows.\")[\n\
         \x20 #alert(\"2\")[#arrow((0, 0), (3, 0), class: \"early\")]\n\
         \x20 #arrow((0, 0), (0, 3), class: \"late\")\n\
         ]\n\n\
         #pause Three steps.\n\n#pause End.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // The drawing's group as step `n` has it: the steps swap its groups
    // on one slide (#1402).
    let groups = deck_groups(&parts, "draw");
    assert_eq!(groups.len(), 3, "{groups:?}");
    // The colour of the line of the arrow `name` on step `n`.
    let colour = |n: usize, name: &str| -> String {
        let slide = &groups[n - 1];
        let at = slide.find(&format!("name=\"{name}\"")).unwrap();
        let rest = &slide[at..];
        let line = &rest[rest.find("<a:ln").unwrap()..];
        let srgb = &line[line.find("<a:srgbClr val=\"").unwrap() + 16..];
        srgb[..6].to_owned()
    };
    assert_ne!(colour(1, "arrow.early"), "C0392B");
    assert_eq!(colour(2, "arrow.early"), "C0392B");
    assert_ne!(colour(3, "arrow.early"), "C0392B");
    assert_ne!(colour(2, "arrow.late"), "2E8B57");
    assert_eq!(colour(3, "arrow.late"), "2E8B57");
}

#[test]
fn a_drawing_s_picture_takes_its_steps_restyles() {
    // #1262: a `:step` rule on a primitive of a drawing exported as a
    // picture changes that step's picture only.
    let world = world(
        &format!("{MASTER}arrow.late:step(2) {{ stroke-color: #2e8b57; }}\n"),
        "== Forces\n\n\
         #draw(unit: 1cm, alt: \"An arrow.\")[\n\
         \x20 #arrow((0, 0), (0, 3), class: \"late\")\n\
         ]\n\n\
         #pause Two steps.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let svgs = step_svgs(&parts, 2);
    assert!(!svgs[0].to_lowercase().contains("2e8b57"));
    assert!(svgs[1].to_lowercase().contains("2e8b57"));
}

#[test]
fn a_native_shape_takes_a_fill_its_step_gives_it() {
    // #1262: a `:step` rule that gives an outline a fill adds a mark the
    // other steps lack; the step's shape is filled, the others not.
    let world = world(
        &format!(
            "{MASTER}draw {{ export-as: native; }}\n\
             shape.box:step(2) {{ fill: #ff0000; }}\n"
        ),
        "== Boxes\n\n\
         #draw(unit: 1cm, alt: \"A box.\")[\n\
         \x20 #shape(rect((0, 0), (2, 1)), class: \"box\")\n\
         ]\n\n\
         #pause Two steps.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // The step swaps the drawing's group on one slide (#1402).
    assert_eq!(slide_count(&parts), 1);
    let groups = deck_groups(&parts, "draw");
    assert_eq!(groups.len(), 2, "{groups:?}");
    let filled = |n: usize| {
        let slide = &groups[n - 1];
        let at = slide.find("name=\"shape.box\"").unwrap();
        let shape = &slide[at..at + slide[at..].find("</p:sp>").unwrap()];
        shape.contains("<a:srgbClr val=\"FF0000\"/>")
    };
    assert!(!filled(1));
    assert!(filled(2));
}

#[test]
fn a_legend_a_step_leaves_out_has_no_frame() {
    // A legend's frame, which layout draws for the legend's group, goes
    // with the group on a step that leaves it out (#1262).
    let world = world(
        &format!("{MASTER}draw {{ export-as: native; }}\n"),
        "== Paths\n\n\
         #draw(unit: 1cm, alt: \"A line and its legend.\")[\n\
         \x20 #path((0, 0), (4, 3))\n\
         \x20 #only(\"2-\")[#group(legend: true)[\n\
         \x20   #group[#path((0, 0), (1, 0)) #label((0, 0))[Measured]]\n\
         \x20 ]]\n\
         ]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // The shapes (not groups of shapes) named `group`: the legend's frame.
    let frames = |n: usize| {
        part(&parts, &format!("ppt/slides/slide{n}.xml"))
            .split("<p:nvSpPr>")
            .skip(1)
            .filter(|shape| {
                let head = &shape[..shape.find('>').unwrap()];
                head.contains("name=\"group\"")
            })
            .count()
    };
    assert_eq!(frames(1), 0);
    assert_eq!(frames(2), 1);
}

#[test]
fn a_drawing_s_picture_hides_the_label_text_its_step_hides() {
    // #1269: label text a step hides is left out of the step's picture of
    // a drawing exported as a picture, its space kept (SPEC §10.4).
    let world = world(
        MASTER,
        "== Forces\n\n\
         #draw(unit: 1cm, alt: \"A force.\")[\n\
         \x20 #arrow((0, 0), (3, 0), label: [Force #uncover(\"2-\")[Hidden]])\n\
         ]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // The step's picture, as SVG.
    let svgs = step_svgs(&parts, 2);
    let (first, second) = (svgs[0].clone(), svgs[1].clone());
    // Each glyph is drawn as a path of its own.
    let glyphs = |svg: &str| svg.matches("<path").count();
    assert!(
        glyphs(&first) + "Hidden".len() <= glyphs(&second),
        "{} {}",
        glyphs(&first),
        glyphs(&second)
    );
    // What step 1 shows stands where step 2 draws it: the hidden text
    // keeps its space.
    let paths = |svg: &str| -> Vec<String> {
        svg.split("<path")
            .skip(1)
            .map(|p| p[..p.find("/>").unwrap_or(p.len())].to_owned())
            .collect()
    };
    let later = paths(&second);
    for path in paths(&first) {
        assert!(later.contains(&path), "{path}");
    }
}

/// The SVG of the picture on each slide of a compiled deck.
fn step_svgs(parts: &[(String, String)], steps: usize) -> Vec<String> {
    let pictures = deck_pictures(parts);
    assert_eq!(pictures.len(), steps, "{pictures:?}");
    pictures.into_iter().map(|(svg, _)| svg).collect()
}

/// Every group of shapes named `name` of a deck (a drawing written as
/// shapes is one), slide by slide in the order each holds them: a group
/// each step of a slide changes is on a slide of its own, or a copy just
/// after the one it swaps for (#1293, #1402).
fn deck_groups(parts: &[(String, String)], name: &str) -> Vec<String> {
    let mut out = Vec::new();
    for n in 1..=slide_count(parts) {
        let slide = part(parts, &format!("ppt/slides/slide{n}.xml"));
        // The top-level groups, by the depth of their tags.
        let mut depth = 0usize;
        let mut start = 0usize;
        let mut at = 0usize;
        while let Some(found) = slide[at..].find("p:grpSp>") {
            let tag = at + found;
            let open = slide[..tag].ends_with('<');
            let close = slide[..tag].ends_with("</");
            if open {
                if depth == 0 {
                    start = tag - 1;
                }
                depth += 1;
            } else if close {
                depth -= 1;
                if depth == 0 {
                    let group = &slide[start..tag + "p:grpSp>".len()];
                    let head = &group[..group.find("</p:nvGrpSpPr>").unwrap()];
                    if head.contains(&format!("name=\"{name}\"")) {
                        out.push(group.to_owned());
                    }
                }
            }
            at = tag + 1;
        }
    }
    out
}

/// Every picture of a deck, slide by slide in the order each holds them,
/// as its SVG and its frame: a picture each step of a slide changes is on
/// a slide of its own, or a copy just after the one it swaps for (#1293).
fn deck_pictures(parts: &[(String, String)]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for n in 1..=slide_count(parts) {
        let slide = part(parts, &format!("ppt/slides/slide{n}.xml"));
        let rels = part(parts, &format!("ppt/slides/_rels/slide{n}.xml.rels"));
        for pic in slide.split("<p:pic>").skip(1) {
            let Some(at) = pic.find("svgBlip") else {
                continue;
            };
            let id = pic[at..].split("r:embed=\"").nth(1).unwrap();
            let id = &id[..id.find('"').unwrap()];
            let rel = rels
                .split("<Relationship ")
                .find(|r| r.contains(&format!("Id=\"{id}\"")))
                .unwrap();
            let target = rel.split("Target=\"").nth(1).unwrap();
            let target = &target[..target.find('"').unwrap()];
            let svg = part(parts, &format!("ppt/{}", target.trim_start_matches("../")));
            let frame = pic[pic.find("<a:off").unwrap()..pic.find("</a:xfrm>").unwrap()].to_owned();
            out.push((svg.to_owned(), frame));
        }
    }
    out
}

/// The paths of an SVG, each as written.
fn svg_paths(svg: &str) -> Vec<String> {
    svg.split("<path")
        .skip(1)
        .map(|p| p[..p.find("/>").unwrap_or(p.len())].to_owned())
        .collect()
}

#[test]
fn a_drawing_s_picture_hides_a_formula_its_step_hides() {
    // #1269: a formula a step hides is left out of a label in the step's
    // picture, its space kept, as the step's PDF page draws it.
    let label = "[Force #uncover(\"2-\")[$m a$]]";
    let world = world(
        MASTER,
        &format!(
            "== Forces\n\n\
             #draw(unit: 1cm, alt: \"A force.\")[\n\
             \x20 #arrow((0, 0), (3, 0), label: {label})\n\
             ]\n"
        ),
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{label}: {messages:?}");
    let svgs = step_svgs(&parts, 2);
    let (first, second) = (svg_paths(&svgs[0]), svg_paths(&svgs[1]));
    assert!(
        first.len() < second.len(),
        "{label}: {} {}",
        first.len(),
        second.len()
    );
    for path in &first {
        assert!(second.contains(path), "{label}: {path}");
    }
}

#[test]
fn a_drawing_s_picture_closes_up_label_text_its_step_leaves_out() {
    // #1269: label text a step leaves out (`#only`) is not there, as on the
    // step's PDF page: the label is set again without it.
    let world = world(
        MASTER,
        "== Forces\n\n\
         #draw(unit: 1cm, alt: \"A force.\")[\n\
         \x20 #arrow((0, 0), (3, 0), label: [A #only(\"2\")[long words] B])\n\
         ]\n\n\
         #pause Two. #pause Three.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let svgs = step_svgs(&parts, 3);
    let paths: Vec<_> = svgs.iter().map(|svg| svg_paths(svg)).collect();
    // Steps 1 and 3 leave the words out and look alike; step 2 shows them.
    assert_eq!(paths[0], paths[2]);
    assert!(paths[0].len() < paths[1].len());
    // "B" moves up to "A": not every glyph of step 1 stands where step 2
    // draws it.
    assert!(paths[0].iter().any(|path| !paths[1].contains(path)));
}

#[test]
fn a_flattened_slide_s_step_pictures_show_what_each_step_shows() {
    // #1269: the PPTX writer writes a slide per step whatever `animation`
    // says, so a slide that PDF flattens still has each step's picture of
    // what the step shows, and the build reports nothing of PDF's pages.
    let world = world(
        &format!("{MASTER}doc {{ animation: flatten; }}\n"),
        "== Forces\n\n\
         #draw(unit: 1cm, alt: \"Two arrows.\")[\n\
         \x20 #arrow((0, 0), (2, 0))\n\
         \x20 #only(\"2-\")[#arrow((0, 0), (0, 2))]\n\
         ]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let paths: Vec<_> = step_svgs(&parts, 2)
        .iter()
        .map(|svg| svg_paths(svg))
        .collect();
    assert!(
        paths[0].len() < paths[1].len(),
        "{} {}",
        paths[0].len(),
        paths[1].len()
    );
}

#[test]
fn a_step_s_slide_places_all_its_pictures_from_the_step_s_page() {
    // #1269: on a slide whose steps change a drawing, every picture of a
    // step is placed from the step's page, so what the step leaves out
    // moves the pictures after it up together, and none overlaps another.
    let world = world(
        MASTER,
        "== Forces\n\n\
         #only(\"1\")[#draw(unit: 1cm, alt: \"Tall.\")[#arrow((0, 0), (0, 3))]]\n\n\
         #draw(unit: 1cm, alt: \"Plain.\")[#arrow((0, 0), (3, 0))]\n\n\
         #draw(unit: 1cm, alt: \"Changing.\")[\n\
         \x20 #arrow((0, 0), (2, 0))\n\
         \x20 #uncover(\"2-\")[#arrow((0, 0), (2, 1))]\n\
         ]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // The frames of a slide's pictures, by description: (y, height).
    let frames = |n: usize| -> Vec<(String, i64, i64)> {
        let slide = part(&parts, &format!("ppt/slides/slide{n}.xml"));
        slide
            .split("<p:pic>")
            .skip(1)
            .map(|pic| {
                let descr = &pic[pic.find("descr=\"").unwrap() + 7..];
                let descr = descr[..descr.find('"').unwrap()].to_owned();
                let number = |from: &str, key: &str| -> i64 {
                    let at = &pic[pic.find(from).unwrap()..];
                    let at = &at[at.find(key).unwrap() + key.len()..];
                    at[..at.find('"').unwrap()].parse().unwrap()
                };
                (
                    descr,
                    number("<a:off ", " y=\""),
                    number("<a:ext ", "cy=\""),
                )
            })
            .collect()
    };
    let second = frames(2);
    let find = |name: &str| second.iter().find(|(d, ..)| d == name).cloned().unwrap();
    let (_, plain_y, plain_h) = find("Plain.");
    let (_, changing_y, _) = find("Changing.");
    assert!(plain_y + plain_h <= changing_y, "{second:?}");
    // And the plain drawing moved up with the rest on step 2.
    let first = frames(1);
    let (_, plain_first_y, _) = first.iter().find(|(d, ..)| d == "Plain.").cloned().unwrap();
    assert!(plain_y < plain_first_y, "{first:?} {second:?}");
}

#[test]
fn a_native_axis_keeps_its_tick_labels_when_its_title_is_left_out() {
    // #1269: an axis whose title a step leaves out keeps each tick label's
    // own text, the step's labels paired with the build's by paragraph.
    let world = world(
        &format!("{MASTER}draw {{ export-as: native; }}\n"),
        "== Axes\n\n\
         #draw(unit: 1cm, alt: \"An axis.\")[\n\
         \x20 #axis((0, 0), (4, 0), step: 1, label: [#only(\"2\")[Time]])\n\
         \x20 #only(\"2\")[#arrow((0, 0), (1, 1))]\n\
         ]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // The texts of a slide's runs, in order.
    let texts = |n: usize| -> Vec<String> {
        part(&parts, &format!("ppt/slides/slide{n}.xml"))
            .split("<a:t>")
            .skip(1)
            .map(|t| t[..t.find("</a:t>").unwrap()].to_owned())
            .filter(|t| t != "Time")
            .collect()
    };
    let (first, second) = (texts(1), texts(2));
    assert_eq!(first, second);
    assert!(!part(&parts, "ppt/slides/slide1.xml").contains(">Time<"));
}

#[test]
fn a_step_s_body_starts_below_the_step_s_own_pictures() {
    // #1274: on a slide whose steps change a drawing, each step's body
    // placeholder starts below that step's pictures, as its PDF step page
    // sets the text (D-907-1): higher on the step that leaves out a tall
    // drawing.
    let world = world(
        MASTER,
        "== Growing\n\n\
         #only(\"2\")[#draw(unit: 1cm, alt: \"Tall.\")[#arrow((0, 0), (0, 3))]]\n\n\
         #draw(unit: 1cm, alt: \"Changing.\")[\n\
         \x20 #arrow((0, 0), (2, 0))\n\
         \x20 #uncover(\"2-\")[#arrow((0, 0), (2, 1))]\n\
         ]\n\n\
         The text below it.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let number = |s: &str, key: &str| -> i64 {
        s.split(&format!(r#" {key}=""#))
            .nth(1)
            .and_then(|r| r.split('"').next())
            .unwrap()
            .parse()
            .unwrap()
    };
    // The body's top and the lowest picture's foot on a slide.
    let place = |n: usize| -> (i64, i64) {
        let slide = part(&parts, &format!("ppt/slides/slide{n}.xml"));
        let body = &slide[slide
            .find(r#"<p:ph idx="1"/>"#)
            .expect("a body placeholder")..];
        let own = body
            .split("</p:spPr>")
            .next()
            .filter(|p| p.contains("<a:xfrm>"))
            .unwrap_or_else(|| panic!("no frame of its own: {body}"));
        let foot = slide
            .split("<p:pic>")
            .skip(1)
            .map(|pic| number(pic, "y") + number(pic, "cy"))
            .max()
            .expect("a picture");
        (number(own, "y"), foot)
    };
    let (body_1, foot_1) = place(1);
    let (body_2, foot_2) = place(2);
    assert!(foot_1 < foot_2, "{foot_1} {foot_2}");
    // Each below its own step's picture, the first higher than the second.
    assert!(body_1 >= foot_1 && body_2 >= foot_2, "{body_1} {body_2}");
    assert!(body_1 < body_2, "{body_1} {body_2}");
    assert!(
        body_1 - foot_1 < foot_2 - foot_1,
        "{body_1} {foot_1} {foot_2}"
    );
}

#[test]
fn a_picture_a_step_hides_keeps_its_space_above_the_body() {
    // #1274: a drawing a step hides (`#uncover`) keeps its space on the
    // step's PDF page, so the body stands below it on that step too.
    let world = world(
        MASTER,
        "== Hidden\n\n\
         #uncover(\"2\")[#draw(unit: 1cm, alt: \"Tall.\")[#arrow((0, 0), (0, 3))]]\n\n\
         #draw(unit: 1cm, alt: \"Changing.\")[\n\
         \x20 #arrow((0, 0), (2, 0))\n\
         \x20 #uncover(\"2-\")[#arrow((0, 0), (2, 1))]\n\
         ]\n\n\
         The text below it.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let body_y = |n: usize| -> i64 {
        let slide = part(&parts, &format!("ppt/slides/slide{n}.xml"));
        let body = &slide[slide
            .find(r#"<p:ph idx="1"/>"#)
            .expect("a body placeholder")..];
        let own = body.split("</p:spPr>").next().unwrap();
        own.split(r#" y=""#)
            .nth(1)
            .and_then(|r| r.split('"').next())
            .unwrap_or_else(|| panic!("no frame of its own: {body}"))
            .parse()
            .unwrap()
    };
    // One slide, where the steps swap the changing drawing (#1293), its
    // body below the tall drawing that step 1 hides.
    assert_eq!(slide_count(&parts), 1);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let tall = &slide[slide.find(r#"descr="Tall.""#).expect("the tall drawing")..];
    let number = |name: &str| -> i64 {
        let at = tall.find(&format!(" {name}=\"")).unwrap() + name.len() + 3;
        tall[at..at + tall[at..].find('"').unwrap()]
            .parse()
            .unwrap()
    };
    assert!(body_y(1) >= number("y") + number("cy"), "{slide}");
}

/// #1291: steps that only bring whole paragraphs into view are one slide
/// with a click for each, each paragraph entering with its control's
/// `entrance` (SPEC §10.4).
#[test]
fn steps_that_reveal_paragraphs_are_clicks_on_one_slide() {
    let world = world(
        "uncover { entrance: wipe(from-bottom) 300ms; }\n",
        "#slide[\n  == Reveal\n\n  First.\n\n  #uncover(\"2-\")[Second.]\n\n  \
         #uncover(\"3-\")[Third.]\n]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(slide_count(&parts), 1);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    for text in ["First.", "Second.", "Third."] {
        assert!(slide.contains(&format!("<a:t>{text}</a:t>")), "{slide}");
    }
    assert!(!slide.contains("<a:noFill/>"), "{slide}");
    let timing = &slide[slide.find("<p:timing>").expect("a click sequence")..];
    assert_eq!(timing.matches(r#"nodeType="clickEffect""#).count(), 2);
    assert_eq!(
        timing
            .matches(r#"presetID="22" presetClass="entr" presetSubtype="4""#)
            .count(),
        2,
        "{timing}"
    );
    assert!(timing.contains(r#"filter="wipe(down)""#), "{timing}");
    assert!(timing.contains(r#"dur="300""#), "{timing}");
    assert!(timing.contains(r#"build="p""#), "{timing}");
}

/// #1291: a step that leaves out content moves what follows it, which
/// PowerPoint cannot animate: the steps stay slides of their own.
#[test]
fn steps_that_move_text_stay_slides() {
    let world = world(
        "",
        "#slide[\n  == Moves\n\n  #only(\"2\")[New.]\n\n  Stays.\n]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(slide_count(&parts), 2);
    for n in 1..=2 {
        let slide = part(&parts, &format!("ppt/slides/slide{n}.xml"));
        assert!(!slide.contains("<p:timing>"), "{slide}");
    }
}

/// The deck sections of the highest level are PowerPoint's sections,
/// named by their headings, each holding the slides its slides made, steps
/// included; slides before the first are in an unnamed section, and a
/// heading with a `slide-layout` is a section-header slide, its section's
/// first, titled by it (SPEC §11.3, #1016).
#[test]
fn deck_sections_are_powerpoints_sections() {
    let styles = format!(
        "{MASTER}\nslide-layout \"Section Header\" {{ title: area(10%, 30%, 80%, 40%); }}\n\
         heading[level=1] {{ slide-layout: \"Section Header\"; slide-role: title; }}\n"
    );
    let world = world(
        &styles,
        "#slide[\n  == Mechanics\n]\n\n= Forces\n\nWhat pushes and pulls.\n\n\
         #slide[\n  == Weight\n\n  W. #pause More.\n]\n\n=== Detail\n\n\
         #slide[\n  == Friction\n]\n\n= Energy\n\n#slide[\n  == Work\n]\n",
    );
    let (parts, messages) = compile(&world);
    assert_eq!(messages, [OFF_SLIDES]);
    assert_eq!(slide_count(&parts), 7);
    // The section-header slides, on their layout, titled by the heading.
    let header = part(&parts, "ppt/slides/slide2.xml");
    assert!(header.contains("<a:t>Forces</a:t>"), "{header}");
    assert!(header.contains(r#"<p:ph type="title"/>"#), "{header}");
    assert!(!header.contains("pushes"), "{header}");
    assert!(part(&parts, "ppt/slides/slide6.xml").contains("<a:t>Energy</a:t>"));
    let presentation = part(&parts, "ppt/presentation.xml");
    let sections = &presentation[presentation.find("<p14:sectionLst").expect("sections")..];
    let section = |name: &str| -> Vec<u32> {
        let at = sections
            .find(&format!(r#"<p14:section name="{name}""#))
            .unwrap_or_else(|| panic!("no section {name:?}: {sections}"));
        let body = &sections[at..];
        let body = &body[..body.find("</p14:section>").unwrap()];
        body.match_indices(r#"<p14:sldId id=""#)
            .map(|(i, m)| {
                let rest = &body[i + m.len()..];
                rest[..rest.find('"').unwrap()].parse().unwrap()
            })
            .collect()
    };
    assert_eq!(sections.matches("<p14:section ").count(), 3, "{sections}");
    assert_eq!(section(""), [256]);
    assert_eq!(section("Forces"), [257, 258, 259, 260]);
    assert_eq!(section("Energy"), [261, 262]);
}

/// A deck section that holds no slides, such as a mark scheme's data
/// sheet after its questions, is no PowerPoint section, and a deck whose
/// sections hold none has no section list, so no unnamed one either
/// (SPEC §11.3, #1430).
#[test]
fn deck_sections_without_slides_are_no_sections() {
    let sections = |source: &str| -> Vec<String> {
        let world = world(MASTER, source);
        let (parts, messages) = compile(&world);
        assert!(messages.iter().all(|m| m == OFF_SLIDES), "{messages:?}");
        let presentation = part(&parts, "ppt/presentation.xml");
        presentation
            .match_indices(r#"<p14:section name=""#)
            .map(|(i, m)| {
                let rest = &presentation[i + m.len()..];
                rest[..rest.find('"').unwrap()].to_string()
            })
            .collect()
    };
    // Only a heading after the last slide: no section list.
    assert!(
        sections("#slide[\n  == One\n]\n\n#slide[\n  == Two\n]\n\n= Data and formulae\n\nData.\n")
            .is_empty()
    );
    // An empty section between two others, and one at the end, are none.
    assert_eq!(
        sections(
            "= Forces\n\n#slide[\n  == Weight\n]\n\n= Interlude\n\n= Energy\n\n\
             #slide[\n  == Work\n]\n\n= Appendix\n"
        ),
        ["Forces", "Energy"]
    );
}

/// The click sequence of a slide's part.
fn timing_of(slide: &str) -> &str {
    &slide[slide.find("<p:timing>").expect("a click sequence")..]
}

/// #1292: an alert that colours a whole paragraph is a colour change on it,
/// and its end a colour change back to the text's own colour, on one slide
/// (SPEC §10.4).
#[test]
fn an_alert_on_a_paragraph_is_a_colour_change() {
    let world = world(
        "alert { emphasis-effect: color(#c0392b) 2s; }\n",
        "#slide[\n  == Alert\n\n  Plain.\n\n  #alert(\"2\")[Warm.]\n\n  \
         #uncover(\"3\")[More.]\n]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(slide_count(&parts), 1);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let timing = timing_of(slide);
    assert_eq!(timing.matches(r#"nodeType="clickEffect""#).count(), 2);
    assert_eq!(
        timing
            .matches(r#"presetID="3" presetClass="emph" presetSubtype="2""#)
            .count(),
        2,
        "{timing}"
    );
    // Into the alert's colour, then back, by paragraph.
    let warm = timing.find(r#"<a:srgbClr val="C0392B"/>"#).expect("warm");
    assert!(
        timing[warm..].contains(r#"<p:to><a:srgbClr val="000000"/></p:to>"#),
        "{timing}"
    );
    assert_eq!(timing.matches(r#"<p:pRg st="2" end="2"/>"#).count(), 2);
    assert!(timing.contains(r#"dur="2000""#), "{timing}");
    assert!(timing.contains(r#"presetClass="entr""#), "{timing}");
    // The paragraph is written in its own colour, before the alert.
    let text = &slide[..slide.find("<p:timing>").unwrap()];
    assert!(!text.contains("C0392B"), "{text}");
}

/// #1292: nothing takes bolding away, so the step that ends a bold alert
/// starts a slide of its own; the step that starts it is a click.
#[test]
fn a_bold_alert_that_ends_splits() {
    let world = world(
        "alert { emphasis-effect: bold; }\n",
        "#slide[\n  == Alert\n\n  Plain.\n\n  #alert(\"2\")[Strong.]\n\n  \
         #uncover(\"3\")[More.]\n]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(slide_count(&parts), 2);
    let first = part(&parts, "ppt/slides/slide1.xml");
    let timing = timing_of(first);
    assert!(
        timing.contains(r#"presetID="15" presetClass="emph""#),
        "{timing}"
    );
    assert!(timing.contains("<p:attrName>style.fontWeight</p:attrName>"));
    assert!(!part(&parts, "ppt/slides/slide2.xml").contains("<p:timing>"));
}

/// #1292: a pulse plays on the step its alert starts, and its end changes
/// nothing; growing plays on a whole shape too.
#[test]
fn pulses_and_growing_are_emphasis_effects() {
    let world = world(
        "alert { emphasis-effect: pulse; }\nalert.big { emphasis-effect: grow 1s; }\n",
        "#slide[\n  == Alert\n\n  Plain.\n\n  #alert(\"2\")[Pulsing.]\n\n  \
         #uncover(\"3\")[More.]\n\n  #alert(\"3\", class: \"big\")[Growing.]\n]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(slide_count(&parts), 1);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let timing = timing_of(slide);
    assert_eq!(timing.matches(r#"nodeType="clickEffect""#).count(), 2);
    assert_eq!(
        timing
            .matches(r#"presetID="26" presetClass="emph""#)
            .count(),
        1
    );
    assert_eq!(
        timing.matches(r#"presetID="6" presetClass="emph""#).count(),
        1
    );
    assert!(
        timing.contains(r#"<p:by x="150000" y="150000"/>"#),
        "{timing}"
    );
    assert!(timing.contains(r#"autoRev="1""#), "{timing}");
}

/// #1292: a colour change would make a paragraph's text one colour, so an
/// alert on a paragraph in several colours starts slides of their own.
#[test]
fn a_colour_alert_on_text_in_several_colours_splits() {
    let world = world(
        "alert { emphasis-effect: color(#c0392b); }\nemph { color: #1f77b4; }\n",
        "#slide[\n  == Alert\n\n  Plain.\n\n  #alert(\"2\")[Some _blue_ words.]\n]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(slide_count(&parts), 2);
    assert!(!part(&parts, "ppt/slides/slide1.xml").contains("<p:timing>"));
}

/// #1292: what comes back into view in a growing alert grows once.
#[test]
fn growing_back_into_view_grows_once() {
    let world = world(
        "alert { emphasis-effect: grow; }\n",
        "#slide[\n  == Alert\n\n  Plain.\n\n  \
         #alert(\"3\")[#uncover(\"1,3\")[Back.]]\n\n  #uncover(\"2-\")[More.]\n]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(slide_count(&parts), 1);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let timing = timing_of(slide);
    assert_eq!(
        timing.matches(r#"presetID="6" presetClass="emph""#).count(),
        1,
        "{timing}"
    );
}

#[test]
fn transitions_are_powerpoints_on_each_slides_first_slide() {
    // SPEC §10.2, §11.3 (#1294): each slide's `transition` as the nearest
    // PowerPoint transition with its duration, on the first of the slides
    // its steps make only.
    let styles = format!(
        "{MASTER}\nslide {{ transition: fade 300ms; }}\n\
         slide.wiped {{ transition: wipe(from-top); duration: 1s; }}\n\
         slide.plain {{ transition: none; }}\n"
    );
    let world = world(
        &styles,
        "#slide[== Faded\n\n#only(\"1\")[Only on one.]\n\nOn both.\n\n#only(\"2\")[Only on two.]]\n\n\
         #slide(class: \"wiped\")[== Wiped\n\nText.]\n\n\
         #slide(class: \"plain\")[== Plain\n\nText.]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    // The first slide's steps split: the transition is on the first only.
    let first = part(&parts, "ppt/slides/slide1.xml");
    assert!(
        first.contains(
            "<p:transition p14:dur=\"300\"><p:fade/></p:transition></mc:Choice>\
             <mc:Fallback><p:transition><p:fade/></p:transition></mc:Fallback>"
        ),
        "{first}"
    );
    let second = part(&parts, "ppt/slides/slide2.xml");
    assert!(second.contains("Only on two."), "{second}");
    assert!(!second.contains("p:transition"), "{second}");
    let wiped = part(&parts, "ppt/slides/slide3.xml");
    assert!(
        wiped.contains("<p:transition spd=\"slow\"><p:wipe dir=\"d\"/></p:transition>"),
        "{wiped}"
    );
    let plain = part(&parts, "ppt/slides/slide4.xml");
    assert!(!plain.contains("p:transition"), "{plain}");
}

/// #1293: a `:step` restyle of an arrow in a drawing, which PowerPoint has
/// no effect for, is a swap of the drawing's pictures on one slide: the
/// copy as the step draws it fades in as the drawing fades out.
#[test]
fn a_restyled_drawing_swaps_its_picture() {
    let world = world(
        "arrow.force:step(2-) { stroke-color: #c0392b; stroke-width: 3pt; }\n",
        "#slide[\n  == Force\n\n  \
         #draw(unit: 1cm, alt: \"A force.\")[#arrow((0, 0), (3, 0), class: \"force\")]\n\n  \
         #uncover(\"2-\")[It turns red.]\n]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(slide_count(&parts), 1);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    assert_eq!(slide.matches("<p:pic>").count(), 2, "{slide}");
    let timing = timing_of(slide);
    assert_eq!(timing.matches(r#"nodeType="clickEffect""#).count(), 1);
    assert!(
        timing.contains(r#"presetID="10" presetClass="exit""#),
        "{timing}"
    );
    assert_eq!(
        timing
            .matches(r#"presetID="10" presetClass="entr""#)
            .count(),
        1,
        "{timing}"
    );
    assert!(timing.contains(r#"dur="300""#), "{timing}");
}

/// #1405: an `#uncover` that holds a whole paragraph after a `#pause`
/// enters with its own entrance, not the pause's.
#[test]
fn an_uncover_after_a_pause_enters_with_its_own_effect() {
    let world = world(
        "uncover { entrance: wipe(from-left) 400ms; exit: fade 200ms; }\n",
        "#slide[\n  == A\n\n  First. #pause\n\n  #uncover(\"2\")[Prompt.]\n\n  \
         #uncover(\"3\")[Last.]\n]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(slide_count(&parts), 1);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let timing = &slide[slide.find("<p:timing>").expect("a click sequence")..];
    assert_eq!(
        timing
            .matches(r#"presetID="22" presetClass="entr""#)
            .count(),
        2,
        "{timing}"
    );
    assert!(
        !timing.contains(r#"presetID="1" presetClass="entr""#),
        "{timing}"
    );
    assert!(
        timing.contains(r#"presetID="10" presetClass="exit""#),
        "{timing}"
    );
}

/// #1405: the live target holds the paragraph of an `#uncover` after a
/// `#pause` by the uncover first, so that it plays the uncover's entrance,
/// as PowerPoint does.
#[test]
fn live_holds_an_uncover_after_a_pause_by_the_uncover_first() {
    use folio::ControlKind;
    let world = world(
        "uncover { entrance: wipe(from-left) 400ms; }\n",
        "#slide[\n  == A\n\n  First. #pause\n\n  #uncover(\"2\")[Prompt.]\n\n  \
         #uncover(\"3\")[Last.]\n]\n",
    );
    let variant = Name::new("slides").unwrap();
    let laid = folio::live::slide(&world, Some(&variant), 0)
        .unwrap()
        .expect("the slide lays out");
    let controls = &laid.slide.controls;
    let index = |kind| {
        controls
            .iter()
            .position(|c| c.kind == kind)
            .map(|i| u32::try_from(i).unwrap())
            .unwrap()
    };
    let (paused, uncover) = (index(ControlKind::Paused), index(ControlKind::Uncover));
    let holding: Vec<&Vec<u32>> = laid
        .chains
        .iter()
        .filter(|chain| chain.contains(&uncover))
        .collect();
    assert!(!holding.is_empty(), "{:?}", laid.chains);
    for chain in holding {
        // The uncover before the pause around it, where the chain has both.
        let position = |c| chain.iter().position(|&i| i == c);
        assert_eq!(position(uncover), Some(0), "{chain:?}");
        assert!(position(paused).is_some(), "{chain:?}");
    }
}

/// A number after `key="` in `s`, from where `from` first stands.
fn attr(s: &str, from: &str, key: &str) -> i64 {
    let at = &s[s.find(from).unwrap_or_else(|| panic!("no {from}"))..];
    let at = &at[at.find(&format!(r#"{key}=""#)).unwrap() + key.len() + 2..];
    at[..at.find('"').unwrap()].parse().unwrap()
}

#[test]
fn the_paragraph_after_a_display_formula_keeps_room_for_it() {
    // #1432: a display formula between two paragraphs is a text box where
    // layout sets it, and the paragraph after it starts below it: it keeps
    // the room before it (D-1432-1), as PowerPoint sets the body's text
    // without the formula.
    let world = world(
        MASTER,
        "== The range\n\n\
         The range is the distance travelled in the time of flight:\n\n\
         $ R = (u^2 sin 2 theta) / g $\n\n\
         The range is greatest when $sin 2 theta = 1$.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let slide = part(&parts, "ppt/slides/slide1.xml");
    // The paragraphs of the body, with the space before each.
    let body = &slide[slide.find("<p:ph idx=\"1\"/>").unwrap()..];
    let body = &body[..body.find("</p:sp>").unwrap()];
    let spaces: Vec<Option<i64>> = body
        .split("<a:p>")
        .skip(1)
        .map(|p| {
            p.contains("<a:spcBef>")
                .then(|| attr(p, "<a:spcPts", "val"))
        })
        .collect();
    assert_eq!(spaces.len(), 2, "{body}");
    assert_eq!(spaces[0], None);
    // At least the formula's height, in hundredths of a point.
    let formula = &slide[slide.rfind("<p:sp>").unwrap()..];
    let height = attr(formula, "<a:ext ", "cy") / 127;
    assert!(
        spaces[1].is_some_and(|s| s >= height),
        "{spaces:?} {height}"
    );
}

#[test]
fn the_body_starts_where_layout_sets_the_text_beside_a_drawing() {
    // #1432: on a slide of PowerPoint's default layout, whose body Folio
    // sets higher than the placeholder, the body starts where layout sets
    // its text, so that a drawing placed below the text stays clear of it.
    let world = world(
        "",
        "#slide[\n\
         \x20 A projectile.\n\n\
         \x20 #draw(unit: 1cm, alt: \"A path.\")[#arrow((0, 0), (6, 2))]\n\n\
         \x20 It lands far away.\n\
         ]\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let body = &slide[slide.find("<p:ph idx=\"1\"/>").unwrap()..];
    let body_y = attr(body, "<a:off ", "y");
    let picture = &slide[slide.find("<p:pic>").unwrap()..];
    let picture_y = attr(picture, "<a:off ", "y");
    // PowerPoint's default body starts at 26.7% of the slide's height.
    let size = part(&parts, "ppt/presentation.xml");
    let slide_height = attr(size, "<p:sldSz ", "cy");
    assert!(
        body_y < slide_height * 267 / 1000,
        "{body_y} {slide_height}"
    );
    assert!(body_y < picture_y, "{body_y} {picture_y}");
    // And the line after the drawing keeps room for it.
    assert!(body.contains("<a:spcBef>"), "{body}");
}

#[test]
fn a_footer_s_slide_count_is_text_beside_the_number() {
    // D-1330-1: PowerPoint has no field for the slide count, so it is the
    // deck's count as text, kept with the number, and the export report
    // says so.
    let styles = MASTER.replace(
        "body  { font-size: 20pt; }",
        "body  { font-size: 20pt; }\n  footer { content: \"Slide \" slide-number() \" of \" page-count(); }",
    );
    let world = world(
        &styles,
        "== One\n\nText.\n\n== Two\n\nMore.\n\n== Three\n\nLast.\n",
    );
    let (parts, messages) = compile(&world);
    assert!(messages.is_empty(), "{messages:?}");
    let slide = part(&parts, "ppt/slides/slide2.xml");
    let number = &slide[slide.find(r#"type="sldNum""#).unwrap()..];
    let number = &number[..number.find("</p:sp>").unwrap()];
    assert!(number.contains("<a:t>Slide </a:t>"), "{number}");
    assert!(number.contains("slidenum"), "{number}");
    assert!(number.contains(" of 3</a:t>"), "{number}");
    let key = folio::BuildKey {
        variant: Some(Name::new("slides").unwrap()),
        version: None,
        target: Target::Pptx,
    };
    let reports = folio::export_report(&world, [key]).unwrap();
    assert!(
        reports[0].items.iter().any(|item| matches!(
            &item.item,
            folio::ReportItem::Direct { property, reason, .. }
                if property == "page-count" && *reason == folio::DirectReason::FixedText
        )),
        "{:#?}",
        reports[0].items
    );
}

/// A trailer that hangs in the margin on a page stays in the placeholder
/// on a slide, listed in the export report: in a paragraph of its own, it
/// starts at the paragraph's start (D-1343-1).
#[test]
fn a_hung_trailer_stays_on_its_slide() {
    let world = world(
        ".t { trailer: align-end(\"(2)\"); trailer-position: margin; }",
        &explicit("== Marks\n\n#section(class: \"t\")[- An item.]\n"),
    );
    let (parts, _) = compile(&world);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    assert!(slide.contains("<a:t>(2)</a:t>"), "{slide}");
    assert!(!slide.contains("\u{2003}(2)"), "{slide}");
    let key = folio::BuildKey {
        variant: None,
        version: None,
        target: Target::Pptx,
    };
    let reports = folio::export_report(&world, [key]).unwrap();
    let left_out = reports[0].items.iter().filter(|item| {
        matches!(&item.item, folio::ReportItem::Unsupported { property, .. }
            if property == "trailer-position")
    });
    assert_eq!(left_out.count(), 1);
}

/// A slide's page furniture is a text box of the slide's own, named after
/// its part, with the slide's fields as Folio sets them, and a footer that
/// shows the slide's number alone is PowerPoint's field (#1638).
#[test]
fn a_slide_s_furniture_is_its_own_text_boxes() {
    let (parts, messages) = compile(&world(
        "page header { content: field(slide.eyebrow) \" \" piece(field(slide.mode), class: \"chip\"); }\n\
         page footer { content: page-number(); }\n",
        "#slide(eyebrow: [Worked example], mode: \"solo\")[Alpha.]\n\n\
         #slide(eyebrow: [Practice])[Beta.]\n",
    ));
    let unexpected: Vec<&String> = messages
        .iter()
        .filter(|m| !m.contains("underfull"))
        .collect();
    assert!(unexpected.is_empty(), "{unexpected:?}");
    let first = part(&parts, "ppt/slides/slide1.xml");
    let second = part(&parts, "ppt/slides/slide2.xml");
    assert!(first.contains("name=\"Folio: header\""), "{first}");
    assert!(first.contains(">Worked example <"), "{first}");
    assert!(first.contains(">solo<"), "{first}");
    assert!(
        second.contains(">Practice<") && !second.contains("solo"),
        "{second}"
    );
    // The footer is the slide's number, kept up to date.
    assert!(first.contains("name=\"Folio: footer\""), "{first}");
    let footer = &first[first.find("Folio: footer").unwrap()..];
    assert!(footer.contains("type=\"slidenum\""), "{footer}");
    assert!(
        second[second.find("Folio: footer").unwrap()..].contains(">2<"),
        "{second}"
    );
    // Never animated: no timing names them.
    assert!(
        !first.contains("<p:timing>") || !first.contains("spTgt"),
        "{first}"
    );
}

/// The master's footer may read its slide (#1638): a slide's field and
/// its deck section's number are each slide's own footer text.
#[test]
fn the_master_s_footer_reads_its_slide() {
    let world = world(
        &MASTER.replace(
            "body  { font-size: 20pt; }",
            "body  { font-size: 20pt; }\n  footer { content: field(slide.eyebrow) \" \" section-number() \"/\" section-count(); }",
        ),
        "= Forces\n\n#slide(eyebrow: [Worked])[Alpha.]\n\n= Energy\n\n#slide(eyebrow: [Practice])[Beta.]\n",
    );
    let (parts, messages) = compile(&world);
    let unexpected: Vec<&String> = messages
        .iter()
        .filter(|m| !m.contains("underfull"))
        .collect();
    assert!(unexpected.is_empty(), "{unexpected:?}");
    let slides: Vec<&(String, String)> = parts
        .iter()
        .filter(|(n, _)| n.starts_with("ppt/slides/slide") && n.ends_with(".xml"))
        .collect();
    let all: String = slides.iter().map(|(_, x)| x.as_str()).collect();
    assert!(all.contains("Worked 1/2"), "{all}");
    assert!(all.contains("Practice 2/2"), "{all}");
}

/// A piece that draws is a box without text of its own, with its drawing and
/// its text over it; one of text alone beside a drawing holds its text
/// (D-2058-2, D-2061-2).
#[test]
fn a_header_s_piece_with_a_drawing_is_a_box_behind_both() {
    let world = world(
        "page header { content: piece(shape(circle((0, 0), 1)) \" Physics\", class: \"chip\") \
         \" and \" piece(\"plain\", class: \"chip\"); }\n\
         page header piece.chip { background: #eeeeff; padding: 2pt; }\n",
        "#slide[Alpha.]\n",
    );
    let (parts, _) = compile(&world);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    let boxes: Vec<&str> = (slide.split("<p:sp>").skip(1))
        .filter(|shape| shape.contains("\"Folio: header\""))
        .collect();
    let filled = |shape: &str| shape.contains("EEEEFF");
    assert_eq!(boxes.len(), 4, "{slide}");
    assert!(filled(boxes[0]) && !boxes[0].contains("<a:t>"), "{slide}");
    assert!(
        !filled(boxes[1]) && boxes[1].contains(">Physics<"),
        "{slide}"
    );
    assert!(!filled(boxes[2]) && boxes[2].contains(">and<"), "{slide}");
    assert!(filled(boxes[3]) && boxes[3].contains(">plain<"), "{slide}");
    let drawing = slide.find("\"Folio: header drawing\"").unwrap();
    assert!(slide.rfind("\"Folio: header\"").unwrap() < drawing);
}

/// The graphic primitives of a header are shapes on each slide, where
/// Folio draws them, beside text boxes of its text (D-2058-2).
#[test]
fn a_header_s_drawing_is_a_shape() {
    let world = world(
        "page header { content: \"Go\" shape(circle((0, 0), 1), label: \"7\") \" Physics\"; }\n",
        "#slide[Alpha.]\n",
    );
    let (parts, _) = compile(&world);
    let slide = part(&parts, "ppt/slides/slide1.xml");
    for text in ["Go<", "Physics<", ">7<", "\"Folio: header drawing\""] {
        assert!(slide.contains(text), "{text}: {slide}");
    }
    let offset = |before: &str| -> i64 {
        let start = slide[..slide.find(before).unwrap()]
            .rfind("<a:off x=\"")
            .unwrap()
            + 10;
        let end = slide[start..].find('"').unwrap();
        slide[start..start + end].parse().unwrap()
    };
    let drawing = {
        let own = &slide[slide.find("Folio: header drawing").unwrap()..];
        let own = &own[own.find("<a:off x=\"").unwrap() + 10..];
        own[..own.find('"').unwrap()].parse::<i64>().unwrap()
    };
    assert!(offset(">Go<") < drawing && drawing < offset("Physics<"));
    // Every shape of the slide has an id of its own.
    let ids: Vec<&str> = (slide.split("<p:cNvPr id=\"").skip(1))
        .map(|s| &s[..s.find('"').unwrap()])
        .collect();
    let own: std::collections::BTreeSet<&&str> = ids.iter().collect();
    assert_eq!(own.len(), ids.len(), "{ids:?}");
    let key = folio::BuildKey {
        variant: None,
        version: None,
        target: Target::Pptx,
    };
    let reports = folio::export_report(&world, [key]).unwrap();
    assert!(!reports[0].items.iter().any(|item| {
        matches!(&item.item, folio::ReportItem::Unsupported { property, .. } if property == "drawing")
    }));
}

/// A slide's first camera is PowerPoint's own live one, in the shape and
/// place of its picture, and any other is its picture or box (SPEC §13.10).
#[test]
fn a_slides_first_camera_is_powerpoints_own() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [variants.slides]\ntargets = [\"pptx\"]\n\n[components]\nmedia = {}\n";
    // Of another shape than the box, which cuts it.
    let poster = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"120\" height=\"90\">\
                  <rect width=\"120\" height=\"90\" fill=\"#246\"/></svg>";
    let named = "#camera(alt: \"Bench\")";
    let pictured = "#camera(alt: \"Tank\", poster: \"tank.svg\")";
    // One that a picture placeholder would hold were it an image.
    let figure = "#figure[#camera(alt: \"Tank\", poster: \"tank.svg\")]";
    for mode in [folio::OfficeMode::MatchPdf, folio::OfficeMode::Editable] {
        for (first, second, alt) in [
            (named, pictured, "Bench"),
            (pictured, named, "Tank"),
            (named, figure, "Bench"),
            (figure, named, "Tank"),
        ] {
            let mut world = World::new(manifest).unwrap();
            world.set_office_mode(mode);
            world
                .set_source(
                    "styles/main.fsty",
                    &format!("{MASTER}\ncamera image {{ width: 30%; border-radius: 6pt; }}"),
                )
                .unwrap();
            world
                .set_file("tank.svg", poster.as_bytes().to_vec())
                .unwrap();
            let source = format!("#slide[\n== Waves\n\n{first}\n\n{second}\n]\n");
            world.set_source("main.fol", &source).unwrap();
            let (parts, messages) = compile(&world);
            assert!(messages.is_empty(), "{messages:?}");
            let slide = part(&parts, "ppt/slides/slide1.xml");
            assert_eq!(slide.matches("<alf:liveFeedProps").count(), 1, "{slide}");
            let camera = (slide.split("<p:pic>"))
                .find(|pic| pic.contains("<alf:liveFeedProps"))
                .unwrap();
            assert!(camera.contains(&format!("descr=\"{alt}\"")), "{camera}");
            assert!(camera.contains("prst=\"roundRect\""), "{camera}");
            assert!(!camera.contains("<p:ph"), "{camera}");
            assert!(!camera.contains("srcRect"), "{camera}");
            for alt in ["Bench", "Tank"] {
                let shown = slide.matches(&format!("descr=\"{alt}\"")).count();
                assert_eq!(shown, 1, "{alt}: {slide}");
            }
        }
    }
}
