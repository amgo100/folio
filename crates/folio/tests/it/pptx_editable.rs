//! Easy-to-edit PowerPoint files (`office = "editable"`, SPEC §11.5,
//! D-2031-1): PowerPoint's ordinary means in cases the corpus does not show.
//! The corpus's decks are checked by `folio-testkit`'s `office_editable.rs`.

use std::io::{Cursor, Read};

use folio::{Name, Target, World};

/// The slides of a deck of `text`.
fn slides(styles: &str, text: &str) -> Vec<String> {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [output]\noffice = \"editable\"\n\n\
                    [variants.slides]\ntargets = [\"pptx\"]\n";
    let mut world = World::new(manifest).unwrap();
    let styles = format!(
        "doc {{ font: \"Source Serif 4\"; font-size: 18pt; }}\n\
         slide {{ slide-layout: \"Text\"; }}\n\
         heading {{ slide-role: title; }}\n\
         slide-master \"Plain\" {{ slide-size: 720pt 405pt; }}\n\
         slide-layout \"Text\" {{\n  title: area(5%, 5%, 90%, 14%);\n  \
         body: area(5%, 22%, 90%, 70%);\n}}\n{styles}"
    );
    world.set_source("styles/main.fsty", &styles).unwrap();
    let declared = "#element callout() { kind: block; body: blocks }\n\n";
    let text = format!("{declared}{text}");
    world.set_source("main.fol", &text).unwrap();
    let variant = Name::new("slides").unwrap();
    let compiled = folio::compile(&world, Target::Pptx, Some(&variant)).unwrap();
    let errors = compiled.diagnostics.iter();
    let errors: Vec<_> = errors
        .filter(|d| d.severity == folio::Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    let bytes = compiled.output.expect("a PPTX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut out = Vec::new();
    while let Ok(mut file) = archive.by_name(&format!("ppt/slides/slide{}.xml", out.len() + 1)) {
        let mut slide = String::new();
        file.read_to_string(&mut slide).unwrap();
        out.push(slide);
    }
    out
}

/// The one slide of a deck of `body`.
fn slide(styles: &str, body: &str) -> String {
    let mut own = slides(styles, &format!("#slide[\n= Title\n\n{body}\n]\n"));
    assert_eq!(own.len(), 1);
    own.remove(0)
}

/// The shapes of a slide that are placeholders or text boxes.
fn shapes(slide: &str) -> usize {
    // Office Math has a fallback of the same shape.
    let fallbacks = slide.matches("<mc:Fallback>").count();
    slide.matches("<p:sp>").count() - fallbacks
}

/// A display formula is a paragraph of the text around it.
#[test]
fn display_formulas_are_paragraphs() {
    let slide = slide("", "It falls:\n\n$ s = 1/2 g t^2 $\n\nfrom rest.");
    assert_eq!(shapes(&slide), 2, "{slide}");
    assert!(slide.contains("<m:oMath"));
}

/// A box is one shape with its text, not a shape behind a text box.
#[test]
fn a_box_is_one_shape_with_its_text() {
    let styles = "callout { background: #ddeeff; border-radius: 6pt; padding: 8pt; }\n";
    let slide = slide(styles, "Before.\n\n#callout[In the box.]\n\nAfter.");
    let boxed = slide.split("<p:sp>").find(|s| s.contains("In the box."));
    let boxed = boxed.expect("the box is there");
    assert!(boxed.contains("prst=\"roundRect\""), "{boxed}");
    assert!(boxed.contains("DDEEFF"), "{boxed}");
    // The title, the box and the text on either side of it.
    assert_eq!(shapes(&slide), 4, "{slide}");
}

/// What a template sets side by side is a line of text, not a table.
#[test]
fn a_templates_row_is_a_line() {
    let styles = "render callout { body: grid(\"Rule:\", slot(), columns: auto 1fr); }\n";
    let slide = slide(styles, "#callout[Energy is conserved.]");
    assert!(!slide.contains("<a:tbl>"), "{slide}");
    let line = slide.split("<a:p>").find(|p| p.contains("Rule:"));
    assert!(line.expect("the line").contains("Energy is conserved."));
}

/// Text beside a table too tall for it goes on to a slide of its own rather
/// than being too small to read.
#[test]
fn text_beside_a_tall_table_is_split() {
    let rows = "| one | two |\n".repeat(11);
    let text = "Resolve the forces along the slope and across it.\n\n".repeat(3);
    let text = format!("#slide[\n= Title\n\n#grid(column-tracks: (1fr, 1fr))[\n{rows}]\n\n{text}]");
    let slides = slides("", &text);
    assert!(slides.len() > 1);
    for slide in slides {
        for scale in slide.split("fontScale=\"").skip(1) {
            let scale: u32 = scale.split('"').next().unwrap().parse().unwrap();
            assert!(scale >= 50_000, "{slide}");
        }
    }
}

/// The colour of the run that holds `text`, or `None` for its placeholder's.
fn color<'s>(slide: &'s str, text: &str) -> Option<&'s str> {
    let run = slide.split("<a:r>").find(|r| r.contains(text)).expect(text);
    let run = run.split("</a:r>").next()?;
    Some(run.split("srgbClr val=\"").nth(1)?.split('"').next()?)
}

/// Steps that no click shows are slides, however the clicks before them are
/// counted.
#[test]
fn a_step_after_one_that_goes_is_a_slide() {
    let text = "#slide[\n= Title\n\n#only(\"1\")[First.]\n\n#only(\"2-\")[Second.]\n\n\
                #only(\"3-\")[Third.]\n]\n";
    let slides = slides("", text);
    assert_eq!(slides.len(), 2);
    assert!(slides[0].contains("First.") && !slides[0].contains("Second."));
    assert!(slides[1].contains("Second.") && slides[1].contains("Third."));
}

/// A picture in its layout's placeholder is not in the body too.
#[test]
fn a_placed_picture_is_written_once() {
    let styles = "slide-layout \"Beside\" {\n  title: area(5%, 5%, 90%, 14%);\n  \
                  body: area(5%, 22%, 45%, 70%);\n  picture: area(55%, 22%, 40%, 70%);\n}\n\
                  slide { slide-layout: \"Beside\"; }\nfigure { slide-role: picture; }\n";
    let figure = "#figure[#draw(unit: 1cm, alt: \"A line\")[#path((0, 0), (2, 1))]][Caption.]";
    let slide = slide(styles, &format!("{figure}\n\nWords."));
    assert_eq!(slide.matches("Caption.").count(), 1, "{slide}");
    assert_eq!(slide.matches("<p:pic>").count(), 1);
}

/// A header's dark fill is not the whole box's, and its light text stays
/// readable without it; in a dark box, light text stays light.
#[test]
fn text_is_read_where_its_fill_is_left_out() {
    let styles = "callout header { background: #203040; color: #ffffff; }\n\
                  render callout { header: \"Head\"; body: slot(); }\n";
    let header = slide(styles, "#callout[Body text.]");
    assert_eq!(color(&header, "Head"), Some("203040"), "{header}");
    assert!(!header.contains("<p:spPr><a:solidFill><a:srgbClr val=\"203040\""));

    let styles = "callout { background: #102030; color: #ffffff; }\n\
                  callout > callout { background: #203040; }\n";
    let nested = slide(styles, "#callout[\nOuter.\n\n#callout[Inner.]\n]");
    assert_eq!(color(&nested, "Inner."), color(&nested, "Outer."));
}

/// Notes are text at the slide's foot, and long ones leave the slide its
/// body.
#[test]
fn notes_stand_at_the_foot() {
    let beside = slide("", "Words.#sidenote[Beside.]");
    let notes = beside.split("<p:sp>").find(|s| s.contains("Beside."));
    assert!(notes.expect("the note").contains("name=\"Notes\""));
    assert!(!beside.contains("<p:grpSp>"), "{beside}");

    let long = format!(
        "Words.#footnote[{}]",
        "A long note about its source. ".repeat(50)
    );
    let long = slide("", &long);
    let body = long.split("<p:sp>").find(|s| s.contains("Words."));
    assert!(!body.expect("the body").contains("fontScale"), "{long}");
}

/// Columns side by side keep their places below a cell that spans rows.
#[test]
fn cells_stay_in_their_columns() {
    let picture = "#draw(unit: 1cm, alt: \"A line\")[#path((0, 0), (2, 1))]";
    let text = format!(
        "#grid(column-tracks: (1fr, 1fr))[\n#cell(rowspan: 2)[Tall.]\n#cell[{picture}]\n\
         #cell[Below.]\n]"
    );
    let slide = slide("", &text);
    let layout = |text: &str| {
        let shape = slide.split("<p:sp>").find(|s| s.contains(text));
        shape.expect("the cell").split("<p:ph").nth(1).unwrap()[..30].to_owned()
    };
    // Each in a placeholder of its own, the second not the body's.
    assert_ne!(layout("Tall."), layout("Below."));
}

/// Speaker notes of a deck that shows nothing are not lost.
#[test]
fn speaker_notes_alone_have_a_slide() {
    assert_eq!(slides("", "#slide[\n#speaker[Only spoken.]\n]\n").len(), 1);
}
