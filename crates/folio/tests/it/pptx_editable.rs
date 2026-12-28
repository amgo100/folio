//! Easy-to-edit PowerPoint files (`office = "editable"`, SPEC §11.5,
//! D-2031-1): PowerPoint's ordinary means in cases the corpus does not show.
//! The corpus's decks are checked by `folio-testkit`'s `office_editable.rs`.

use std::io::{Cursor, Read};

use folio::{Name, Target, World};

/// The slides of a deck of `text`.
fn slides(styles: &str, text: &str) -> Vec<String> {
    numbered(&plain_deck(styles), text, "ppt/slides/slide.xml")
}

/// `styles` with a layout of a title and a text.
fn plain_deck(styles: &str) -> String {
    format!(
        "slide {{ slide-layout: \"Text\"; }}\n\
         slide-master \"Plain\" {{ slide-size: 720pt 405pt; }}\n\
         slide-layout \"Text\" {{\n  title: area(5%, 5%, 90%, 14%);\n  \
         body: area(5%, 22%, 90%, 70%);\n}}\n{styles}"
    )
}

/// The file of a deck of `text`.
fn file(styles: &str, text: &str) -> zip::ZipArchive<Cursor<Vec<u8>>> {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"styles/main.fsty\"]\n\n\
                    [output]\noffice = \"editable\"\n\n\
                    [variants.slides]\ntargets = [\"pptx\"]\n";
    let mut world = World::new(manifest).unwrap();
    let styles = format!(
        "doc {{ font: \"Source Serif 4\"; font-size: 18pt; }}\n\
         heading {{ slide-role: title; }}\n{styles}"
    );
    world.set_source("styles/main.fsty", &styles).unwrap();
    let declared = "#element callout() { kind: block; body: blocks }\n\n";
    let text = format!("{declared}{text}");
    world.set_source("main.fol", &text).unwrap();
    let disc = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"40\" height=\"30\">\
                <circle cx=\"20\" cy=\"15\" r=\"12\"/></svg>";
    world.set_file("disc.svg", disc.as_bytes()).unwrap();
    let variant = Name::new("slides").unwrap();
    let compiled = folio::compile(&world, Target::Pptx, Some(&variant)).unwrap();
    let errors = compiled.diagnostics.iter();
    let errors: Vec<_> = errors
        .filter(|d| d.severity == folio::Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    let bytes = compiled.output.expect("a PPTX build writes a file");
    zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap()
}

/// The parts of a deck of `text` that have a number before the extension of
/// `name`, in their order.
fn numbered(styles: &str, text: &str, name: &str) -> Vec<String> {
    let mut archive = file(styles, text);
    let mut out = Vec::new();
    let (name, extension) = name.rsplit_once('.').unwrap();
    while let Ok(mut file) = archive.by_name(&format!("{name}{}.{extension}", out.len() + 1)) {
        let mut part = String::new();
        file.read_to_string(&mut part).unwrap();
        out.push(part);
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
    run.split("srgbClr val=\"").nth(1)?.split('"').next()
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

/// An emphasis PowerPoint's simple effects leave out is bold text.
#[test]
fn growing_text_turns_bold() {
    let styles = "alert { emphasis-effect: grow; }\n";
    let slide = slide(styles, "First.\n\n#alert(on: \"2\")[Big words here.]");
    assert!(slide.contains("<p:timing>"), "{slide}");
    assert!(slide.contains("style.fontWeight"), "{slide}");
}

/// A figure's caption is on the slide its picture is on.
#[test]
fn a_caption_stays_with_its_picture() {
    let words = "Resolve the forces along the slope and across it.\n\n".repeat(9);
    let picture = "#draw(unit: 1cm, alt: \"A line\")[#path((0, 0), (2, 7.8))]";
    let text = format!("#slide[\n= Title\n\n{words}#figure[{picture}][Caption words.]\n]\n");
    let slides = slides("slide { slide-overflow: split; }\n", &text);
    assert!(slides.len() > 1);
    let with: Vec<_> = slides.iter().filter(|s| s.contains("<p:pic>")).collect();
    assert!(with.len() == 1 && with[0].contains("Caption words."));
}

/// A figure's picture fills its layout's place, whatever stands above it.
#[test]
fn a_picture_below_a_header_fills_its_place() {
    let styles = "slide-layout \"Beside\" {\n  title: area(5%, 5%, 90%, 14%);\n  \
                  body: area(5%, 22%, 45%, 70%);\n  picture: area(55%, 22%, 40%, 70%);\n}\n\
                  slide { slide-layout: \"Beside\"; }\nfigure { slide-role: picture; }\n\
                  render figure { header: \"Figure\"; body: slot(); }\n";
    let figure = "#figure[#draw(unit: 1cm, alt: \"A line\")[#path((0, 0), (1, 1))]]";
    let slide = slide(styles, &format!("{figure}\n\nWords."));
    let picture = slide.split("<p:pic>").nth(1).expect("a picture");
    let wide = picture.split("<a:ext cx=\"").nth(1).unwrap();
    let wide: i64 = wide.split('"').next().unwrap().parse().unwrap();
    // Seven centimetres at least, of its own one.
    assert!(wide > 7 * 360_000, "{picture}");
}

/// The texts of a full slide's body shrink alike.
#[test]
fn a_full_bodys_texts_shrink_alike() {
    let styles = "callout { background: #ddeeff; padding: 8pt; }\n";
    let words = "Resolve the forces along the slope and across it.\n\n".repeat(6);
    let slide = slide(styles, &format!("{words}#callout[In the box.]\n\nFinal."));
    let scale = |text: &str| {
        let shape = slide.split("<p:sp>").find(|s| s.contains(text));
        let scale = shape.expect(text).split("fontScale=\"").nth(1)?;
        Some(scale.split('"').next()?.to_owned())
    };
    assert!(scale("Resolve").is_some(), "{slide}");
    assert_eq!(scale("Resolve"), scale("Final."));
}

/// The titles of slides on another master stand where that master has them.
#[test]
fn a_masters_titles_stand_above_its_text() {
    let styles = "slide-master \"Wide\" { slide-size: 720pt 405pt; margin-top: 10pt; margin-inner: 10pt; margin-outer: 10pt; margin-bottom: 10pt; }\n\
                  slide-master \"Plain\" { slide-size: 720pt 405pt; margin-top: 80pt; margin-inner: 80pt; margin-outer: 80pt; margin-bottom: 80pt; }\n\
                  slide.wide { slide-master: \"Wide\"; }\n";
    let text = "#slide[\n= One\n\nFirst.\n]\n\n#slide(class: \"wide\")[\n= Two\n\nSecond.\n]\n";
    let layouts = numbered(styles, text, "ppt/slideLayouts/slideLayout.xml");
    let starts: Vec<Vec<&str>> = (layouts.iter())
        .map(|layout| {
            let shapes = layout.split("<p:sp>").skip(1);
            let shapes = shapes.filter(|s| !s.contains("sldNum") && !s.contains("\"ftr\""));
            shapes
                .filter_map(|s| s.split("<a:off x=\"").nth(1)?.split('"').next())
                .collect()
        })
        .collect();
    // Less PowerPoint's insets.
    for wide in ["924560", "35560"] {
        assert!(starts.iter().any(|s| s == &[wide, wide]), "{starts:?}");
    }
}

/// A layout made for an arrangement has the backdrop of the declared one.
#[test]
fn a_made_layout_keeps_its_backdrop() {
    // The line above the body stands elsewhere in each layout.
    let styles = "slide-master \"Plain\" {\n  slide-size: 720pt 405pt;\n  \
                  backdrop: path((0%, 0%), (100%, 0%), of: body);\n}\n\
                  slide-layout \"Text\" {\n  title: area(5%, 5%, 90%, 14%);\n  \
                  body: area(5%, 22%, 90%, 70%);\n}\n\
                  slide-layout \"Bare\" {\n  body: area(5%, 40%, 90%, 50%);\n}\n\
                  slide { slide-layout: \"Text\"; }\n";
    let text = "#slide[\n= One\n\nWords.\n\n\
                #draw(unit: 1cm, alt: \"A line\")[#path((0, 0), (2, 1))]\n]\n";
    let slides = numbered(styles, text, "ppt/slides/slide.xml");
    let layouts = numbered(styles, text, "ppt/slideLayouts/slideLayout.xml");
    let lines = |part: &str| {
        let shapes = part.split("<p:sp>").skip(1);
        shapes.filter(|s| !s.contains("<p:ph")).count()
    };
    assert_eq!(layouts.len(), 3);
    assert!(layouts.iter().all(|l| lines(l) == 1), "{layouts:?}");
    assert_eq!(lines(&slides[0]), 0, "{}", slides[0]);
}

/// A caption above its table goes with it, not with the one before.
#[test]
fn a_caption_above_stays_with_its_table() {
    let rows = |name: &str| format!("| {name} | two |\n").repeat(7);
    let figure = |name: &str| {
        let table = rows(name);
        format!("#figure[#grid(column-tracks: (1fr, 1fr))[\n{table}]][About {name}.]\n\n")
    };
    let (one, two) = (figure("alpha"), figure("beta"));
    let styles = "render figure { header: \"Table\" slot(caption); body: slot(body); }\n";
    let slides = slides(styles, &format!("#slide[\n= Title\n\n{one}{two}]\n"));
    assert!(slides.len() > 1);
    for name in ["alpha", "beta"] {
        let slide = slides
            .iter()
            .find(|s| s.contains(&format!("About {name}.")));
        assert!(slide.expect(name).contains(&format!(">{name}<")), "{name}");
    }
}

/// Plain text is the first level of the master's body and lists start at the
/// second, so a slide that is reset in PowerPoint keeps its text as text.
#[test]
fn prose_is_the_masters_first_level() {
    let text = "#slide[\n= Title\n\nPlain words.\n\n- A point\n]\n";
    let slide = slides("", text).remove(0);
    let paragraph = |text: &str| {
        let own = slide.split("<a:p>").find(|p| p.contains(text));
        own.expect(text).to_owned()
    };
    assert!(!paragraph("Plain words.").contains("<a:pPr"), "{slide}");
    assert!(paragraph("A point").contains("lvl=\"1\""), "{slide}");
    let master = numbered("", text, "ppt/slideMasters/slideMaster.xml").remove(0);
    let body = master.split("<p:bodyStyle>").nth(1).expect("its text");
    let level = |n: u8| body.split(&format!("<a:lvl{n}pPr")).nth(1).unwrap();
    assert!(level(1).contains(" marL=\"0\" indent=\"0\""), "{body}");
    assert!(
        !level(1)
            .split("</a:lvl1pPr>")
            .next()
            .unwrap()
            .contains("buChar")
    );
    assert!(
        level(2)
            .split("</a:lvl2pPr>")
            .next()
            .unwrap()
            .contains("buChar")
    );
}

/// A picture's place on a layout is a content placeholder, which PowerPoint
/// fits it in, and its caption's says how it is aligned.
#[test]
fn a_reset_keeps_pictures_and_captions() {
    let text = "#slide[\n= Title\n\n#figure(caption: [A line.])[\
                #draw(unit: 1cm, alt: \"A line\")[#path((0, 0), (2, 1))]]\n]\n";
    let styles = "figure { align: center; }\n";
    let slide = slides(styles, text).remove(0);
    let layouts = numbered(styles, text, "ppt/slideLayouts/slideLayout.xml");
    let layout = layouts.iter().find(|l| l.contains("Caption")).unwrap();
    assert!(!layout.contains("type=\"pic\""), "{layout}");
    assert!(!slide.contains("type=\"pic\""), "{slide}");
    assert!(layout.contains("algn=\"ctr\""), "{layout}");
    let caption = slide.split("<a:p>").find(|p| p.contains("A line."));
    assert!(!caption.unwrap().contains("algn="), "{slide}");
}

/// A picture stands exactly where its placeholder does, and its files say
/// it is larger than the slide, so that a reset moves and shrinks neither
/// (D-2217-2).
#[test]
fn a_reset_keeps_a_pictures_place_and_size() {
    let text = "#slide[\n= Title\n\n#draw(unit: 1cm, alt: \"A line\")[#path((0, 0), (2, 1))]\n\n\
                Words.\n]\n";
    let slide = slides("", text).remove(0);
    let picture = slide.split("<p:pic>").nth(1).unwrap();
    let own = &picture[picture.find("<a:off").unwrap()..picture.find("</a:xfrm>").unwrap()];
    let layouts = numbered(&plain_deck(""), text, "ppt/slideLayouts/slideLayout.xml");
    let layout = layouts.iter().find(|l| l.contains("Picture")).unwrap();
    assert!(layout.contains(own), "{own}\n{layout}");
    let drawing = numbered(&plain_deck(""), text, "ppt/media/image.svg").remove(0);
    assert!(drawing.contains("width=\"2880.000pt\""), "{drawing}");
}

/// A placeholder has the outline of its picture and the alignment of its
/// text, which a reset gives them again (D-2217-3).
#[test]
fn a_reset_keeps_round_corners_and_centred_text() {
    let text = "#slide[\n= Title\n\n#figure[#image(\"disc.svg\", alt: \"A disc\", width: 3cm) \
                Beside it.][A disc.]\n]\n";
    let outline = |part: &str| {
        let at = ["<a:prstGeom prst=\"roundRect\"", "<a:custGeom"].map(|tag| part.find(tag));
        let at = at.into_iter().flatten().min().expect(part);
        part[at..].split("</p:spPr>").next().unwrap().to_owned()
    };
    for corners in ["25%", "9pt 0pt"] {
        let styles =
            format!("figure {{ align: center; }}\nimage {{ border-radius: {corners}; }}\n");
        let slide = slides(&styles, text).remove(0);
        let layouts = numbered(
            &plain_deck(&styles),
            text,
            "ppt/slideLayouts/slideLayout.xml",
        );
        let layout = layouts.iter().find(|l| l.contains("Caption")).unwrap();
        assert_eq!(outline(&slide), outline(layout));
        assert!(!slide.contains("algn="), "{slide}");
        let centred = layout.matches("<a:lvl1pPr algn=\"ctr\"").count();
        assert_eq!(centred, 2, "{layout}");
    }
}

/// Only a picture alone in a paragraph at the top of its slide, or in a step
/// control there, leaves the text for its layout's place: not one in a grid's
/// cell or in a box.
#[test]
fn a_picture_in_a_cell_or_a_box_stays_there() {
    let styles = "slide-layout \"Beside\" {\n  title: area(5%, 5%, 90%, 14%);\n  \
                  body: area(5%, 22%, 45%, 70%);\n  picture: area(55%, 22%, 40%, 70%);\n}\n\
                  slide { slide-layout: \"Beside\"; }\nimage { slide-role: picture; }\n\
                  callout { background: #ddeeff; padding: 6pt; }\n";
    let image = "#image(\"disc.svg\", alt: \"A disc\", width: 1cm)";
    let placed = |body: &str| {
        let slide = slide(styles, body);
        let picture = slide.split("<p:pic>").nth(1).expect(body);
        picture.contains("<a:off x=\"5029200\"")
    };
    assert!(placed(&format!("Words.\n\n{image}")));
    assert!(placed(&format!("Words.\n\n#uncover(\"1-\")[\n{image}\n]")));
    let blocks = format!("Words.\n\n#uncover(\"1-\")[\n{image}\n\nMore words.\n]");
    assert!(placed(&blocks));
    assert!(!placed(&format!(
        "#callout[\nInside.\n\n{image}\n\nBelow.\n]"
    )));
    let grid = format!("#grid(column-tracks: (1fr, 1fr))[\n#cell[One] #cell[{image}]\n]");
    assert!(!placed(&grid));
}

/// Pictures that take each other's place step by step stand in the one place
/// of their layout, each on a slide of its own.
#[test]
fn pictures_take_turns_in_their_place() {
    let styles = "slide-layout \"Beside\" {\n  title: area(5%, 5%, 90%, 14%);\n  \
                  body: area(5%, 22%, 45%, 70%);\n  picture: area(55%, 22%, 40%, 70%);\n}\n\
                  slide { slide-layout: \"Beside\"; }\nfigure, image { slide-role: picture; }\n";
    let image = "#image(\"disc.svg\", alt: \"A disc\", width: 1cm)";
    for own in [image.to_owned(), format!("#figure[{image}][A disc.]")] {
        let next = own.replace("A disc", "Another");
        let text = format!(
            "#slide[\n= One\n\nWords.\n\n#only(\"1\")[\n{own}\n]\n\n#only(\"2\")[\n{next}\n]\n]\n"
        );
        let slides = slides(styles, &text);
        assert_eq!(slides.len(), 2);
        for slide in slides {
            let picture = slide.split("<p:pic>").nth(1).unwrap();
            let x = picture.split("<a:off x=\"").nth(1).unwrap();
            let x: i64 = x.split('"').next().unwrap().parse().unwrap();
            assert!(x >= 5_029_200, "{x}: {slide}");
        }
    }
}

/// A slide whose text stands in the places of a declared layout but is
/// aligned another way has that layout again, with its text aligned so, and
/// slides alike share it. A formula alone is centred by itself.
#[test]
fn a_declared_layout_is_kept_beside_its_centred_copy() {
    let styles = plain_deck(".middle { align: center; }\n");
    let text = "#slide[\n= One\n\nWords.\n]\n\n\
                #slide(class: \"middle\")[\n= Two\n\nWords.\n]\n\n\
                #slide(class: \"middle\")[\n= Three\n\nMore words.\n]\n\n\
                #slide[\n= Four\n\n$ v = a t $\n]\n";
    let layouts = numbered(&styles, text, "ppt/slideLayouts/slideLayout.xml");
    let names: Vec<&str> = (layouts.iter())
        .filter_map(|l| l.split("<p:cSld name=\"").nth(1)?.split('"').next())
        .collect();
    assert_eq!(names, ["Text", "Text (centred text)"]);
    assert!(!layouts[0].contains("algn="), "{}", layouts[0]);
    assert!(
        layouts[1].contains("<a:lvl1pPr algn=\"ctr\""),
        "{}",
        layouts[1]
    );

    // The layout itself is so where all its slides are.
    let text = "#slide(class: \"middle\")[\n= Two\n\nWords.\n]\n\n\
                #slide(class: \"middle\")[\n= Three\n\nMore words.\n]\n";
    let layouts = numbered(&styles, text, "ppt/slideLayouts/slideLayout.xml");
    assert_eq!(layouts.len(), 1);
    assert!(layouts[0].contains("name=\"Text\""), "{}", layouts[0]);
    assert!(
        layouts[0].contains("<a:lvl1pPr algn=\"ctr\""),
        "{}",
        layouts[0]
    );
}

/// Rounded pictures of several sizes that fill the place of a layout stay on
/// that layout.
#[test]
fn rounded_pictures_share_their_layout() {
    let styles = "slide-layout \"Beside\" {\n  title: area(5%, 5%, 90%, 14%);\n  \
                  body: area(5%, 22%, 45%, 70%);\n  picture: area(55%, 22%, 40%, 70%);\n}\n\
                  slide { slide-layout: \"Beside\"; }\nimage { slide-role: picture; \
                  border-radius: 9pt; object-fit: cover; }\n\
                  image.wide { aspect-ratio: 3; }\n";
    let text = "#slide[\n= One\n\nWords.\n\n#image(\"disc.svg\", alt: \"A disc\")\n]\n\n\
                #slide[\n= Two\n\nWords.\n\n\
                #image(\"disc.svg\", alt: \"A disc\", class: \"wide\")\n]\n";
    let layouts = numbered(
        &plain_deck(styles),
        text,
        "ppt/slideLayouts/slideLayout.xml",
    );
    let layout = layouts.iter().filter(|l| l.contains("roundRect"));
    let layout: Vec<_> = layout.collect();
    assert_eq!(layout.len(), 1);
    assert!(layout[0].contains("name=\"Beside\""), "{}", layout[0]);
    // And fill its place, though each is in a paragraph of its own.
    let slides = numbered(&plain_deck(styles), text, "ppt/slides/slide.xml");
    assert_eq!(slides.len(), 2);
    for slide in slides {
        let picture = slide.split("<p:pic>").nth(1).unwrap();
        assert!(picture.contains("<p:ph idx=\"110\"/>"), "{slide}");
        assert!(picture.contains("<a:off x=\"5029200\""), "{slide}");
    }
}

/// A table's header row looks as PowerPoint's table style has it.
#[test]
fn a_header_row_is_the_table_styles() {
    let body = "#grid(column-tracks: (1fr, 1fr))[\n| One | Two |\n|---|---|\n| three | four |\n]";
    // The header of the style with thin lines is bold, the stylesheet's not.
    let own = "grid { border-top: 2pt solid #1f5fa8; }\n";
    for (styles, regular) in [("", true), (own, false)] {
        let slide = slide(styles, body);
        let run = slide.split("<a:r>").find(|r| r.contains("One")).unwrap();
        assert!(slide.contains("firstRow=\"1\""), "{slide}");
        assert!(!run.contains("solidFill"), "{run}");
        assert_eq!(run.contains(" b=\"0\""), regular, "{run}");
    }
}

/// Layouts that hold the same are told apart by their picture's size.
#[test]
fn layouts_say_how_they_differ() {
    let own = |height: u8| {
        format!(
            "#slide[\n= Title\n\n#draw(unit: 1cm, alt: \"A line\")[#path((0, 0), (2, {height}))]\n\nWords.\n]\n\n"
        )
    };
    let text = own(1) + &own(4);
    let layouts = numbered("", &text, "ppt/slideLayouts/slideLayout.xml");
    let names: Vec<&str> = (layouts.iter())
        .filter_map(|l| l.split("<p:cSld name=\"").nth(1)?.split('"').next())
        .collect();
    let sized = names
        .iter()
        .filter(|n| n.contains("(picture ") && n.ends_with("%)"));
    assert_eq!(sized.count(), 2, "{names:?}");
}

/// A line that holds only a formula is one, not text around it.
#[test]
fn a_formula_alone_has_no_text_beside_it() {
    let slide = slide("", "It falls:\n\n$ s = 1/2 g t^2 $\n\nfrom rest.");
    assert!(slide.contains("<m:oMathPara"), "{slide}");
    assert!(!slide.contains('\u{200b}'), "{slide}");
}

/// A formula takes its size and colour from the master, but in a table's
/// cell, which PowerPoint gives 18 points.
#[test]
fn formulas_follow_the_master() {
    let cells = "#grid(column-tracks: (1fr, 1fr))[\n| $x$ | speed |\n]";
    let styles = "doc { font-size: 20pt; }\n";
    let slide = slide(styles, &format!("Let $a$ be.\n\n$ v = a t $\n\n{cells}"));
    let sizes: Vec<(bool, bool)> = slide
        .split("</m:oMath>")
        .filter_map(|part| part.split("<m:r>").nth(1))
        .map(|run| (run.contains(" sz=\"2000\""), run.contains("solidFill")))
        .collect();
    assert_eq!(
        sizes,
        [(false, false), (false, false), (true, true)],
        "{slide}"
    );
}

/// The number of a display formula looks as the formula does.
#[test]
fn a_formulas_number_follows_the_master() {
    let slide = slide(
        "math { numbering: \"(1)\"; }\n",
        "It falls:\n\n$ s = 1/2 g t^2 $ <fall>",
    );
    let number = slide.split("<a:r>").find(|r| r.contains("(1)"));
    let number = number.expect(&slide).split("</a:r>").next().unwrap();
    assert!(
        !number.contains(" sz=") && !number.contains("solidFill"),
        "{number}"
    );
}

/// A slide of 40 items that starts with `first` and has a pause before each
/// of `pauses`.
fn long(first: &str, pauses: &[usize]) -> Vec<String> {
    let mut text = format!("#slide[\n= Many\n\n{first}\n\n");
    for n in 1..=40 {
        if pauses.contains(&n) {
            text.push_str("#pause\n");
        }
        text.push_str(&format!("- Item {n} of it.\n"));
    }
    text.push_str("]\n");
    slides("", &text)
}

/// How many clicks a slide has.
fn clicks(slide: &str) -> usize {
    slide.matches("nodeType=\"clickEffect\"").count()
}

/// The items of a slide, in order.
fn items(slide: &str) -> Vec<usize> {
    let after = slide.split(">Item ").skip(1);
    after
        .filter_map(|rest| rest.split(' ').next()?.parse().ok())
        .collect()
}

/// The parts of a split slide have clicks only for what comes in on them:
/// what a step before brought in is there when they come (#2128).
#[test]
fn the_parts_of_a_split_slide_start_with_what_has_come() {
    let own = long("", &[3, 39]);
    assert!(own.len() > 2, "{}", own.len());
    let counts: Vec<usize> = own.iter().map(|slide| clicks(slide)).collect();
    let mut expected = vec![0; own.len()];
    expected[0] = 1;
    // The last part, where the last pause leaves some of it to come.
    let last = own.last().map(|slide| items(slide)).unwrap_or_default();
    expected[own.len() - 1] = usize::from(last[0] < 39);
    assert_eq!(counts, expected);
    let all: Vec<usize> = own.iter().flat_map(|slide| items(slide)).collect();
    assert_eq!(all, (1..=40).collect::<Vec<_>>());
}

/// Where a step puts other text on one part, that part alone comes again.
#[test]
fn a_step_that_changes_one_part_repeats_no_other() {
    let own = long("#only(\"1\")[Before.]\n\n#only(\"2-\")[Afterwards.]", &[]);
    assert!(own[0].contains("Before.") && own[1].contains("Afterwards."));
    assert_eq!(items(&own[0]), items(&own[1]));
    let all: Vec<usize> = own[1..].iter().flat_map(|slide| items(slide)).collect();
    assert_eq!(all, (1..=40).collect::<Vec<_>>());
}

/// A step that changes the title changes it on the first part: the others
/// have it as the step leaves it, each once.
#[test]
fn a_title_that_changes_is_not_played_on_every_part() {
    let mut text = String::from("#slide[\n= Many #uncover(\"2-\")[things]\n\n");
    for n in 1..=40 {
        text.push_str(&format!("- Item {n} of it.\n"));
    }
    text.push_str("]\n");
    let own = slides("", &text);
    let hides = |slide: &String| slide.contains("<a:noFill/>");
    assert!(hides(&own[0]) && !own[1..].iter().any(hides));
    let all: Vec<usize> = own[1..].iter().flat_map(|slide| items(slide)).collect();
    assert_eq!(all, (1..=40).collect::<Vec<_>>());
}

/// Text that comes on a later step of a slide without a title is not there
/// before its click, and text of a later part that goes is there until its
/// own.
#[test]
fn what_comes_and_goes_on_a_split_slide_has_its_clicks() {
    let mut body = String::new();
    for n in 1..=40 {
        body.push_str(&format!("- Item {n} of it.\n"));
    }
    let own = slides("", &format!("#slide[\n#uncover(\"2-\")[\n{body}\n]\n]\n"));
    assert!(own.len() > 1);
    assert_eq!(clicks(&own[0]), 1);
    assert!(own[1..].iter().all(|slide| clicks(slide) == 0));

    let own = slides(
        "",
        &format!(
            "#slide[\n= Many\n\n#alert(\"3\")[Now.]\n\n{body}\n#uncover(\"1-2\")[Going.]\n]\n"
        ),
    );
    let last = own.last().expect("a slide");
    assert!(last.contains("Going.") && clicks(last) == 1, "{last}");
}

/// The box of the shape whose text starts at `text`, or of the picture or
/// table it names: where it starts and ends, across and down.
fn frame(slide: &str, text: &str) -> [i64; 4] {
    let at = slide
        .find(text)
        .unwrap_or_else(|| panic!("{text}: {slide}"));
    let kinds = ["<p:sp>", "<p:pic>", "<p:graphicFrame>"];
    let start = kinds
        .iter()
        .filter_map(|kind| slide[..at].rfind(kind))
        .max();
    let own = &slide[start.expect("a shape")..];
    let value = |tag: &str, name: &str| {
        let tag = &own[own.find(tag).expect("a frame")..];
        let tag = &tag[..tag.find('>').expect("a tag's end")];
        let value = tag.split(&format!("{name}=\"")).nth(1).expect("a value");
        value.split('"').next().unwrap().parse::<i64>().unwrap()
    };
    let (x, y) = (value("<a:off x=", "x"), value("<a:off x=", "y"));
    [
        x,
        y,
        x + value("<a:ext cx=", "cx"),
        y + value("<a:ext cx=", "cy"),
    ]
}

/// Whether two boxes share an area.
fn overlap(a: [i64; 4], b: [i64; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// Two cards beside each other, each with a header row of a number and a word,
/// and two choices, each a letter beside its text (#2126).
const CARDS: &str = "#element cards(a: content, b: content) { kind: block }\n\
                     #element vote(a: content, b: content) { kind: block }\n\n";
const CARD_STYLES: &str = "render cards { body: grid(\
     stack(row(strong(\"1\"), align-end(\"easy\")) box(slot(a))), \
     stack(row(strong(\"2\"), align-end(\"hard\")) box(slot(b))), columns: 1fr 1fr); }\n\
     cards stack > row { background: #1e2d3c; color: #ffffff; }\n\
     cards grid, cards row, vote grid { pptx-grid: shapes; }\n\
     render vote { body: grid(\
     stack(grid(box(strong(\"A\")), slot(a), columns: 2em 1fr)), \
     stack(grid(box(strong(\"B\")), slot(b), columns: 2em 1fr)), columns: 1fr 1fr); }\n\
     vote > grid > cell > stack { border: 1.5pt solid #1e2d3c; padding: 6pt; }\n";

/// A row or grid in a cell of a grid set as shapes stays in its cell.
#[test]
fn nested_grids_stay_in_their_cells() {
    let text = format!(
        "{CARDS}#slide[\n= Title\n\n#cards(a: [First], b: [Second])\n\n\
         #vote(a: [Up], b: [Down])\n]\n"
    );
    let slides = slides(CARD_STYLES, &text);
    assert_eq!(slides.len(), 1);
    let slide = &slides[0];
    let at = |text: &str| frame(slide, &format!("<a:t>{text}</a:t>"));
    let middle = 720 * 12_700 / 2;
    for text in ["1", "easy", "First", "A", "Up"] {
        assert!(at(text)[2] <= middle, "{text}: {:?}", at(text));
    }
    for text in ["2", "hard", "Second", "B", "Down"] {
        assert!(at(text)[0] >= middle, "{text}: {:?}", at(text));
    }
    // Each header is one line, above its card's text, which is above the
    // choices.
    for (number, word, text, choice) in [
        ("1", "easy", "First", "Up"),
        ("2", "hard", "Second", "Down"),
    ] {
        assert!((at(number)[1] - at(word)[1]).abs() < 12_700);
        assert!(at(number)[0] < at(word)[0]);
        // A card's text stands in its cell's box, the header's room above it.
        assert!(at(text)[3] > at(number)[3] && at(choice)[1] > at(text)[1]);
        assert!(!overlap(at(text), at(choice)));
    }
}

/// The text around such a grid stands above and below it, and a picture and a
/// table in its cells stand in them.
#[test]
fn what_a_shapes_cell_holds_stays_in_it() {
    let styles = "grid.panes { pptx-grid: shapes; column-tracks: 1fr 1fr; }\n";
    let body = "Before.\n\n#grid(class: \"panes\")[\n#cell[Left.\n\n\
                #draw(unit: 1cm, alt: \"A line\")[#path((0, 0), (2, 1))]]\n\
                #cell[Right.\n\n#grid(column-tracks: (1fr, 1fr))[\n| one | two |\n]]\n]\n\nAfter.";
    let slide = slide(styles, body);
    let at = |text: &str| frame(&slide, text);
    let middle = 720 * 12_700 / 2;
    assert!(
        at("Left.")[2] <= middle && at("A line")[2] <= middle,
        "{slide}"
    );
    assert!(
        at("Right.")[0] >= middle && at("<a:t>one")[0] >= middle,
        "{slide}"
    );
    // The texts around it have placeholders of their own, whose places the
    // slide's layout has.
    let layouts = numbered(
        &plain_deck(styles),
        &format!("#slide[\n= Title\n\n{body}\n]\n"),
        "ppt/slideLayouts/slideLayout.xml",
    );
    let layout = layouts.iter().find(|l| l.contains("idx=\"10\""));
    let layout = layout.expect("a layout with a second text");
    let (before, after) = (frame(layout, "idx=\"1\""), frame(layout, "idx=\"10\""));
    for text in ["Left.", "A line", "Right.", "<a:t>one"] {
        assert!(at(text)[1] >= before[3], "{text}: {slide}");
        assert!(at(text)[3] <= after[1], "{text}: {slide}");
    }
}

/// What a step brings into such a grid comes on its click, in its cell.
#[test]
fn a_shapes_grid_plays_its_steps() {
    let styles = "grid.panes { pptx-grid: shapes; column-tracks: 1fr 1fr; }\n";
    let body = "#grid(class: \"panes\")[\n#cell[Left.]\n\
                #cell[#uncover(\"2-\")[Right.]]\n]";
    let slide = slide(styles, body);
    assert_eq!(clicks(&slide), 1, "{slide}");
    assert!(frame(&slide, "Right.")[0] >= 720 * 12_700 / 2);
}

/// Light text that follows such a grid's dark box can be read: it takes the
/// colour of the slide's text again outside the box.
#[test]
fn a_shapes_grid_in_a_dark_box_can_be_read() {
    let styles = "callout { background: #1e2d3c; color: #ffffff; padding: 8pt; }\n\
                  grid.panes { pptx-grid: shapes; column-tracks: 1fr 1fr; }\n";
    let body = "#callout[In the box.\n\n#grid(class: \"panes\")[\n#cell[Left.]\n#cell[Right.]\n]]";
    let slide = slide(styles, body);
    let boxed = frame(&slide, "In the box.");
    assert!(!overlap(boxed, frame(&slide, "Left.")), "{slide}");
    assert_ne!(color(&slide, "Left."), Some("FFFFFF"), "{slide}");
}

/// Only light text takes the dark box's colour below it: emphasis in another
/// colour stays, and so does the text of a dark box in a cell.
#[test]
fn colours_that_can_be_read_stay_in_a_shapes_grid() {
    let styles = "callout { background: #1e2d3c; color: #ffffff; padding: 8pt; }\n\
                  strong { color: #c00000; }\n\
                  grid.panes { pptx-grid: shapes; column-tracks: 1fr 1fr; }\n";
    let body = "#callout[In the box.\n\n#grid(class: \"panes\")[\n\
                #cell[Left *red*.]\n#cell[#callout[Inner.]]\n]]";
    let slide = slide(styles, body);
    assert_eq!(color(&slide, "Left "), Some("1E2D3C"), "{slide}");
    assert_eq!(color(&slide, "red"), Some("C00000"), "{slide}");
    assert_eq!(color(&slide, "Inner."), Some("FFFFFF"), "{slide}");
}

/// Where a slide has no room for such a grid below its text, the grid goes
/// whole on to the next slide.
#[test]
fn a_shapes_grid_goes_on_whole() {
    let mut body = "Resolve the forces along the slope and across it.\n\n".repeat(12);
    body.push_str("#cards(a: [First], b: [Second])\n");
    let slides = slides(
        CARD_STYLES,
        &format!("{CARDS}#slide[\n= Title\n\n{body}\n]\n"),
    );
    assert!(slides.len() > 1);
    let last = slides.last().unwrap();
    for text in ["easy", "First", "hard", "Second"] {
        assert!(
            last.contains(&format!("<a:t>{text}</a:t>")),
            "{text}: {last}"
        );
        assert!(frame(last, &format!("<a:t>{text}</a:t>"))[3] <= 405 * 12_700);
    }
}

const CELLS: &str = "grid > cell.card { background: #ddeeff; border: 1pt solid #112233; padding: 6pt; }\n\
                     callout { background: #fff4d6; padding: 6pt; }\n";

/// A grid of cells written without rows is no table (D-2201-1): its cells
/// stand side by side, a box in one keeps its fill and what comes in on a
/// step does on a click.
#[test]
fn a_layout_grid_is_no_table() {
    let text = "#grid(column-tracks: (1fr, 1fr))[\n#cell[Above.\n\n#callout[In the box.]]\n\
                #cell(steps: \"2-\")[Beside it.]\n#cell[Below.]\n]";
    let slide = slide(CELLS, text);
    assert!(!slide.contains("<a:tbl>"), "{slide}");
    let boxed = slide.split("<p:sp>").find(|s| s.contains("In the box."));
    assert!(boxed.expect("the box").contains("FFF4D6"), "{slide}");
    // Each cell's text in a placeholder of its own.
    for text in ["Above.", "Beside it.", "Below."] {
        let shape = slide.split("<p:sp>").find(|s| s.contains(text));
        assert!(shape.expect("the cell").contains("<p:ph "), "{slide}");
    }
    assert_eq!(shapes(&slide), 5, "{slide}");
    assert_eq!(clicks(&slide), 1, "{slide}");
}

/// A layout grid's cells with a fill are boxes, as tall as their row's
/// tallest.
#[test]
fn a_layout_grids_filled_cells_are_level_boxes() {
    let long = "A text that takes several lines in its narrow box. ".repeat(4);
    let text = format!(
        "#grid(column-tracks: (1fr, 1fr))[\n#cell(class: \"card\")[Short.]\n\
         #cell(class: \"card\")[{long}]\n]"
    );
    let slide = slide(CELLS, &text);
    let boxed = slide.split("<p:sp>").find(|s| s.contains("Short."));
    assert!(boxed.expect("the box").contains("DDEEFF"), "{slide}");
    let [short, long] = ["Short.", "A text"].map(|t| frame(&slide, t));
    assert_eq!((short[1], short[3]), (long[1], long[3]));
    // They stay level when one is edited; a box alone grows.
    assert!(!slide.contains("<a:spAutoFit/>"), "{slide}");
    let alone = self::slide(CELLS, "#grid[\n#cell(class: \"card\")[Short.]\n]");
    assert!(alone.contains("<a:spAutoFit/>"), "{alone}");
}

/// Pipe rows, data rows and header rows each make a grid a table, in a
/// loop too, and a cell that holds only a box takes its fill.
#[test]
fn a_grid_with_rows_is_a_table() {
    for grid in [
        "#grid(column-tracks: 2)[\n| a | #cell[#callout[In the box.]] |\n]",
        "#grid(rows: ((\"a\", callout[In the box.]),))",
        "#grid(column-tracks: 2, header-rows: 1)[\n#cell[a]\n#cell[#callout[In the box.]]\n]",
        "#grid(column-tracks: 2)[\n#for x in (\"a\",) [\n| #x | #cell[#callout[In the box.]] |\n]\n]",
    ] {
        let slide = slide(CELLS, grid);
        assert_eq!(slide.matches("<a:tbl>").count(), 1, "{grid}: {slide}");
        let cell = slide.split("<a:tc>").find(|c| c.contains("In the box."));
        assert!(
            cell.expect("the cell").contains("FFF4D6"),
            "{grid}: {slide}"
        );
    }
}

/// Rows in a cell are of the table inside it.
#[test]
fn a_table_in_a_layout_grid_is_the_only_table() {
    let text = "#grid(column-tracks: (1fr, 1fr))[\n#cell[Beside.]\n#cell[\n\
                #grid(column-tracks: 2)[\n| a | b |\n]\n]\n]";
    let slide = slide("", text);
    assert_eq!(slide.matches("<a:tbl>").count(), 1, "{slide}");
    let table = slide.split("<a:tbl>").nth(1).unwrap();
    assert!(!table.contains("Beside."), "{slide}");
}

/// A layout grid of one column is text of what is around it.
#[test]
fn a_layout_grid_of_one_column_is_text() {
    let text = "Before.\n\n#grid[\n#cell[First.]\n#cell[Second.]\n]\n\nAfter.";
    let slide = slide("", text);
    // The title and one text.
    assert_eq!(shapes(&slide), 2, "{slide}");
    let at = ["Before.", "First.", "Second.", "After."].map(|t| slide.find(t).expect(t));
    assert!(at.is_sorted());
}

/// The colours of cells and grids on dark fills.
const DARK: &str = "callout { background: #112244; color: #ffffff; padding: 6pt; }\n\
                    grid.dark { background: #112244; color: #ffffff; }\n\
                    grid > cell.card { background: #ddeeff; }\n";

/// The XML of the run that holds `text`.
fn run_of<'a>(slide: &'a str, text: &str) -> &'a str {
    let runs = slide.split("<a:r>").skip(1);
    let mut own = runs.filter(|r| r.contains(&format!("<a:t>{text}")));
    own.next().unwrap_or_else(|| panic!("{text}: {slide}"))
}

/// Text on a dark fill stays readable: light in a box, where a grid of one
/// column is text of the box, and dark on a slide, where a grid's own fill
/// is left out.
#[test]
fn light_text_of_layout_grids_can_be_read() {
    let text = "#callout[Top.\n\n#grid[\n#cell[First.]\n#cell[Second.]\n]\n]";
    let boxed = slide(DARK, text);
    for text in ["Top.", "First.", "Second."] {
        assert!(!run_of(&boxed, text).contains("112244"), "{boxed}");
    }
    for tracks in ["1", "2"] {
        let text = format!(
            "#grid(class: \"dark\", column-tracks: {tracks})[\n#cell[One.]\n#cell[Two.]\n]"
        );
        let slide = slide(DARK, &text);
        for text in ["One.", "Two."] {
            assert!(run_of(&slide, text).contains("112244"), "{slide}");
        }
    }
}

/// A filled cell comes in on its click, as one without a fill does.
#[test]
fn a_filled_cell_of_a_layout_grid_comes_in_on_a_click() {
    for tracks in ["1", "2"] {
        let text = format!(
            "#grid(column-tracks: {tracks})[\n#cell(class: \"card\")[One.]\n\
             #cell(class: \"card\", steps: \"2-\")[Two.]\n]"
        );
        let slide = slide(DARK, &text);
        assert!(slide.contains("<p:timing>"), "{slide}");
    }
}

/// A table's cell takes the fill of a box it shows, and of no other.
#[test]
fn a_cell_takes_only_the_fill_of_its_own_box() {
    let text = "#slide[\n= Title\n\n#grid(column-tracks: 2)[\n\
                | a | #cell[#callout(steps: \"2-\")[In.]] |\n]\n]\n";
    let steps = slides(DARK, text);
    assert_eq!(steps.len(), 2);
    assert!(!steps[0].contains("112244"), "{}", steps[0]);
    assert!(steps[1].contains("112244"), "{}", steps[1]);
    let over = "#grid(column-tracks: 2, header-rows: 1)[\n#cell(row: 1, column: 1)[a]\n\
                #cell(row: 1, column: 1)[#callout[In.]]\n#cell(row: 2, column: 1)[b]\n]";
    let slide = slide(DARK, over);
    assert!(!slide.contains("112244"), "{slide}");
}

/// Cells of a layout grid placed over each other are all written.
#[test]
fn overlapping_cells_of_a_layout_grid_are_all_written() {
    for (wide, at) in [("colspan: 2", 2), ("colspan: 1", 1)] {
        let text = format!(
            "#grid(column-tracks: 2)[\n#cell(row: 1, column: 1, {wide})[Wide.]\n\
             #cell(row: 1, column: {at})[Over it.]\n#cell(row: 2, column: 2)[Below.]\n]"
        );
        let slide = slide(DARK, &text);
        for text in ["Wide.", "Over it.", "Below."] {
            run_of(&slide, text);
        }
    }
}

/// A table made again from the fields of another is a table too.
#[test]
fn a_grid_of_another_tables_fields_is_a_table() {
    let text = "#let g = grid(column-tracks: 2)[\n| a | b |\n]\n#grid(..g.fields())";
    let slide = slide("", text);
    assert_eq!(slide.matches("<a:tbl>").count(), 1, "{slide}");
}

/// The place of the first shape in `shape`:
/// its left and right edges.
fn edges(shape: &str) -> (i64, i64) {
    let number = |open: &str| -> i64 {
        let from = shape
            .find(open)
            .unwrap_or_else(|| panic!("no {open}: {shape}"))
            + open.len();
        shape[from..].split('"').next().unwrap().parse().unwrap()
    };
    let x = number("<a:off x=\"");
    (x, x + number("<a:ext cx=\""))
}

/// Boxes and tables start and end where the text around them does, by the
/// margin PowerPoint keeps in a text's box; so do those side by side, two
/// margins apart (D-2217-1).
#[test]
fn boxes_and_tables_stand_at_the_texts_edges() {
    const MARGIN: i64 = 91_440;
    // The slide's text is 5% to 95% of 720pt.
    let (left, right) = (36 * 12_700, 684 * 12_700);
    let near = |a: i64, b: i64| (a - b).abs() <= 3;
    let styles = "callout { background: #ddeeff; padding: 6pt; }\n";
    let grid = "#grid(column-tracks: (1fr, 1fr))[\n  | A | B |\n  |---|---|\n  | 1 | 2 |\n]";
    let one = slide(styles, &format!("Text.\n\n#callout[Boxed.]\n\n{grid}"));
    let of = |slide: &str, text: &str| {
        let end = slide.find(text).unwrap();
        edges(&slide[slide[..end].rfind("<p:spPr>").unwrap()..])
    };
    assert_eq!(of(&one, "Boxed."), (left, right), "{one}");
    let table = &one[one.find("<p:graphicFrame>").unwrap()..];
    let xfrm = table[table.find("<a:off").unwrap()..].to_owned();
    assert_eq!(edges(&xfrm).0, left, "{table}");
    let cells = format!("{styles}{CELLS}");
    let text = "#grid(column-tracks: (1fr, 1fr, 1fr))[\n  #cell(class: \"card\")[One.]\n  \
                #cell(class: \"card\")[Two.]\n  #cell(class: \"card\")[Three.]\n]";
    let three = slide(&cells, text);
    let [one, two, last] = ["One.", "Two.", "Three."].map(|text| of(&three, text));
    assert_eq!(one.0, left, "{three}");
    assert_eq!(two.0 - one.1, 2 * MARGIN, "{three}");
    assert!(near(last.1 - last.0, one.1 - one.0), "{three}");
    assert!(near(last.1, right), "{three}");
}

/// A box that `slide-area: picture` puts in a layout's place for pictures
/// stands at its edges.
#[test]
fn a_box_in_a_picture_area_stands_at_its_edges() {
    let styles = "slide-layout \"Beside\" {\n  title: area(5%, 5%, 90%, 14%);\n  \
                  body: area(5%, 22%, 45%, 70%);\n  picture: area(55%, 22%, 40%, 70%);\n}\n\
                  slide { slide-layout: \"Beside\"; }\ncallout { background: #ddeeff; }\n\
                  .q { slide-area: picture; }\n";
    let text = "#callout(class: \"q\")[Boxed.]\n\nWords.";
    let slide = slide(styles, text);
    // 55% to 95% of 720pt.
    let (left, right) = (396 * 12_700, 684 * 12_700);
    let of = |text: &str| {
        let end = slide.find(text).unwrap();
        edges(&slide[slide[..end].rfind("<p:spPr>").unwrap()..])
    };
    assert_eq!(of("Boxed."), (left, right), "{slide}");
}

/// A deck whose slides have their figures beside their text.
const BESIDE: &str = "slide-layout \"Beside\" {\n  title: area(5%, 5%, 90%, 14%);\n  \
                      body: area(5%, 22%, 55%, 70%);\n  picture: area(65%, 22%, 30%, 70%);\n}\n\
                      slide { slide-layout: \"Beside\"; }\nfigure { slide-role: picture; }\n\
                      doc { font-size: 20pt; }\n";
const PICTURE: &str = "#figure[#draw(unit: 1cm, alt: \"A line\")[#path((0, 0), (2, 1))]]";

/// The numbers after each `open` in a slide.
fn numbers(slide: &str, open: &str) -> Vec<i64> {
    let after = slide.split(open).skip(1);
    after
        .map(|s| s.split('"').next().unwrap().parse().unwrap())
        .collect()
}

/// A table in a narrower place than in the PDF keeps its words whole, and is
/// as tall as its text is there (D-2228-1).
#[test]
fn a_table_beside_a_picture_breaks_no_word() {
    let text = format!(
        "{PICTURE}\n\n#grid(column-tracks: (auto, 1fr), header-rows: 1)[\n\
         | Quantity | Definition |\n| Acceleration | The rate at which the velocity of a body \
         changes, which has a direction too |\n]\n\nBelow it."
    );
    let slide = slide(BESIDE, &text);
    let columns = numbers(&slide, "<a:gridCol w=\"");
    // "Acceleration" is about 105pt wide.
    assert!(columns[0] > 115 * 12_700, "{columns:?}");
    assert!(columns[1] > columns[0], "{columns:?}");
    // 55% of 720pt.
    assert!(
        (columns.iter().sum::<i64>() - 396 * 12_700).abs() < 3,
        "{columns:?}"
    );
    let rows = numbers(&slide, "<a:tr h=\"");
    assert!(rows[1] > 2 * rows[0], "{rows:?}");
    assert!(!slide.contains("sz=\"1600\""), "{slide}");
}

/// Where the words of a table need more than its place, its text is smaller.
#[test]
fn a_table_too_narrow_for_its_words_has_smaller_text() {
    let text = format!(
        "{PICTURE}\n\n#grid(column-tracks: 4, header-rows: 1)[\n\
         | Quantity | Symbol | Definition | Measurement |\n\
         | Acceleration | a | Acceleration | Accelerometers |\n]"
    );
    let slide = slide(BESIDE, &text);
    let table = &slide[slide.find("<a:tbl>").unwrap()..slide.find("</a:tbl>").unwrap()];
    let sizes = numbers(table, " sz=\"");
    assert!(!sizes.is_empty(), "{table}");
    assert!(sizes.iter().all(|s| (1600..2000).contains(s)), "{sizes:?}");
}

/// The properties of the paragraph that holds `text`.
fn properties<'s>(slide: &'s str, text: &str) -> &'s str {
    let own = &slide[..slide
        .find(text)
        .unwrap_or_else(|| panic!("no {text}: {slide}"))];
    let own = &own[own.rfind("<a:p>").unwrap()..];
    &own[..own.find("<a:r>").unwrap()]
}

/// The later paragraphs of a list item in a box or a table's cell start under
/// the item's text.
#[test]
fn later_paragraphs_of_items_in_boxes_stand_under_their_text() {
    let styles = "callout { background: #ddeeff; }\n";
    let list = "- One.\n\n  More of one.\n\n  - Two.\n\n    More of two.\n\nProse.";
    let card = slide(styles, &format!("#callout[\n{list}\n]"));
    let cell = slide(
        styles,
        &format!("#grid(column-tracks: 2)[\n| a | #cell[\n{list}\n] |\n]"),
    );
    for slide in [card, cell] {
        for (item, more) in [("One.", "More of one."), ("Two.", "More of two.")] {
            let start = |text| numbers(properties(&slide, text), "marL=\"");
            assert_eq!(start(item), start(more), "{slide}");
            assert!(properties(&slide, more).contains("indent=\"0\""), "{slide}");
        }
        let prose = properties(&slide, "Prose.");
        assert!(prose.contains("marL=\"0\""), "{prose}");
    }
}

/// A list has the bullets of its stylesheet: on the slide master those of
/// most items, and in a box each its own.
#[test]
fn bullets_are_the_stylesheets() {
    let styles = "callout { background: #ddeeff; }\nlist-item { marker: \"–\"; }\n\
                  .tick list-item { marker: \"✓\"; }\n.arrow list-item { marker: \"=>\"; }\n\
                  .bare list-item { marker: none; }\n";
    let text = "#slide[\n= Title\n\n- One.\n- Two.\n\n#callout[\n- Three.\n]\n]\n\
                #slide(class: \"tick\")[\n= Title\n\n- Four.\n]\n\
                #slide(class: \"arrow\")[\n= Title\n\n- Five.\n]\n\
                #slide(class: \"bare\")[\n= Title\n\n- Six.\n]\n";
    let own = slides(styles, text);
    let master = numbered(
        &plain_deck(styles),
        text,
        "ppt/slideMasters/slideMaster.xml",
    );
    let body = master[0].split("<p:bodyStyle>").nth(1).unwrap();
    let level = body.split("<a:lvl2pPr").nth(1).unwrap();
    let level = &level[..level.find("</a:lvl2pPr>").unwrap()];
    assert!(level.contains("<a:buChar char=\"–\"/>"), "{level}");
    assert!(
        !properties(&own[0], "One.").contains("buChar"),
        "{}",
        own[0]
    );
    let three = properties(&own[0], "Three.");
    assert!(three.contains("<a:buChar char=\"–\"/>"), "{three}");
    let four = properties(&own[1], "Four.");
    assert!(four.contains("<a:buChar char=\"✓\"/>"), "{four}");
    // More than a character stays text, and no marker is no bullet.
    let five = properties(&own[2], "Five.");
    assert!(five.contains("<a:buNone/>"), "{five}");
    assert!(
        own[2].contains("=>") || own[2].contains("=&gt;"),
        "{}",
        own[2]
    );
    let six = properties(&own[3], "Six.");
    assert!(six.contains("<a:buNone/>"), "{six}");
}

/// The rows of a table in a narrower place are as tall as its words need,
/// those that a cell spans too, and its bulleted words stay whole.
#[test]
fn a_narrow_tables_rows_hold_their_words() {
    let words = "velocity ".repeat(8);
    let text = format!(
        "{PICTURE}\n\n#grid(column-tracks: (1fr, 1fr, 1fr))[\n\
         | {words} | b | c |\n]"
    );
    let row = numbers(&slide(BESIDE, &text), "<a:tr h=\"")[0];
    // One word on each of eight lines.
    assert!(row > 8 * 20 * 12_700, "{row}");
    let text = format!(
        "{PICTURE}\n\n#grid(column-tracks: (1fr, 1fr))[\n\
         #cell(rowspan: 2)[{words}{words}]\n| b |\n| c |\n]"
    );
    let rows = numbers(&slide(BESIDE, &text), "<a:tr h=\"");
    assert!(rows.iter().sum::<i64>() > 8 * 20 * 12_700, "{rows:?}");
    let text = format!(
        "{PICTURE}\n\n#grid(column-tracks: (1fr, 5fr))[\n\
         | #cell[- a internationalisation] | b |\n]"
    );
    let columns = numbers(&slide(BESIDE, &text), "<a:gridCol w=\"");
    // The word, its indent and its cell's margins.
    assert!(columns[0] > (170 + 27 + 8) * 12_700, "{columns:?}");
}

/// A column as wide as its content keeps its lines whole before others do.
#[test]
fn an_automatic_column_keeps_its_lines_first() {
    let text = format!(
        "{PICTURE}\n\n#grid(column-tracks: (auto, 1fr, 1fr))[\n\
         | Body acceleration | metres a sec | metres a sec |\n]"
    );
    let columns = numbers(&slide(BESIDE, &text), "<a:gridCol w=\"");
    assert!(columns[0] > 165 * 12_700, "{columns:?}");
}

/// Borders on some sides of a box are bars of their own, in a group with the
/// shape that holds its text (D-2228-3).
#[test]
fn a_border_on_one_side_is_a_bar_grouped_with_its_box() {
    let text = "Before.\n\n#callout[In the box.]";
    let styles = "callout { background: #ddeeff; border-left: 4pt solid #1f5fa8; \
                  border-radius: 6pt; padding: 8pt; }\n";
    let own = slide(styles, text);
    let group = own.split("<p:grpSp>").nth(1).expect("a group");
    let (held, bar) = group.split_once("</p:sp>").unwrap();
    assert!(held.contains("In the box."), "{group}");
    assert!(
        held.contains("DDEEFF") && held.contains("<a:spAutoFit/>"),
        "{held}"
    );
    assert!(
        bar.contains("name=\"Callout bar\"") && bar.contains("1F5FA8"),
        "{bar}"
    );
    let width = numbers(bar, "<a:ext cx=\"");
    assert_eq!(width.first(), Some(&50_800), "{bar}");
    // Without a fill too; one below the text alone leaves it in place.
    let bare = slide("callout { border-left: 4pt solid #1f5fa8; }\n", text);
    assert!(bare.contains("Callout bar"), "{bare}");
    let below = slide("callout { border-bottom: 1pt solid #1f5fa8; }\n", text);
    assert!(!below.contains("<p:grpSp>"), "{below}");
    // Nor does one around a box take that one's place.
    let nested = "callout { border-left: 4pt solid #1f5fa8; }\n\
                  callout > callout { border-left: none; background: #ddeeff; }\n";
    let nested = slide(nested, "#callout[\nOuter.\n\n#callout[Inner.]\n]");
    assert!(
        nested.contains("DDEEFF") && !nested.contains("<p:grpSp>"),
        "{nested}"
    );
    let drawn = "callout { border-left: 4pt solid #1f5fa8; }\n\
                 render inner { body: box(slot()); }\n\
                 inner box { background: #ddeeff; }\n";
    let text = "#element inner() { kind: block; body: blocks }\n\n\
                #slide[\n= Title\n\n#callout[\nOuter.\n\n#inner[Inner.]\n]\n]\n";
    let drawn = slides(drawn, text).remove(0);
    assert!(drawn.contains("DDEEFF"), "{drawn}");
    let round = slide(
        "callout { border: 1pt solid #1f5fa8; }\n",
        "#callout[In the box.]",
    );
    assert!(!round.contains("<p:grpSp>"), "{round}");
}

/// A box is as tall as PowerPoint makes it on the first edit, which cuts the
/// last line of text spaced wider than single below its baseline.
#[test]
fn a_box_is_as_tall_as_powerpoint_sets_it() {
    let styles = "callout { background: #ddeeff; border-left: 4pt solid #1f5fa8; \
                  padding: 10pt; font-size: 20pt; }\n";
    let slide = slide(styles, "#callout[In the box.]");
    let group = slide.split("<p:grpSp>").nth(1).expect("a group");
    let height = numbers(group, "cy=\"")[0] as f64 / 12_700.0;
    let percent = numbers(group, "<a:spcPct val=\"")[0] as f64 / 100_000.0;
    let whole = 20.0 + 20.0 * 1.2 * percent;
    assert!(percent > 1.2, "{group}");
    assert!(
        height < whole - 1.0 && height > whole - 6.0,
        "{height}, {whole}"
    );
}

/// What a step brings with its bar comes in as one.
#[test]
fn a_box_with_a_bar_comes_in_whole() {
    let styles = "callout { background: #ddeeff; border-left: 4pt solid #1f5fa8; }\n";
    let slide = slide(styles, "Before.\n\n#callout(steps: \"2-\")[In the box.]");
    let group = slide.split("<p:grpSp>").nth(1).expect("a group");
    let id = numbers(group, "<p:cNvPr id=\"")[0];
    let targets = numbers(&slide, "spid=\"");
    assert!(
        !targets.is_empty() && targets.iter().all(|t| *t == id),
        "{slide}"
    );
}

/// A table that the stylesheet leaves plain has thin lines as in the PDF, by
/// PowerPoint's *Light Style 1*; one with a look of its own PowerPoint's style
/// (D-2228-4).
#[test]
fn a_plain_table_has_thin_lines() {
    use folio_ooxml::deck::{LINES_STYLE, TABLE_STYLE};
    let grid =
        "#grid(column-tracks: (1fr, 1fr), header-rows: 1)[\n| One | Two |\n| three | four |\n]";
    let deck = format!("#slide[\n= Title\n\n{grid}\n]\n");
    let styles = |own: &str| {
        let mut part = String::new();
        let mut archive = file(&plain_deck(own), &deck);
        let mut styles = archive.by_name("ppt/tableStyles.xml").unwrap();
        styles.read_to_string(&mut part).unwrap();
        part
    };
    assert!(slide("", grid).contains(LINES_STYLE));
    let sheet = styles("");
    assert!(
        sheet.contains("Light Style 1") && sheet.contains("w=\"12700\""),
        "{sheet}"
    );
    for own in [
        "grid { border-top: 2pt solid #1f5fa8; }\n",
        "grid { header-rule: none; }\n",
        "cell { background: #ddeeff; }\n",
    ] {
        let slide = slide(own, grid);
        assert!(
            slide.contains(TABLE_STYLE) && !slide.contains(LINES_STYLE),
            "{own}"
        );
        assert!(!styles(own).contains("Light Style 1"), "{own}");
    }
    let two = grid.replace("header-rows: 1", "header-rows: 2");
    assert!(slide("", &two).contains(TABLE_STYLE));
    // Its header has no fill, so light letters on a dark slide stay light.
    let dark = "slide-master \"Plain\" { background: #1f2a44; body { color: #ffffff; } }\n\
                doc { color: #ffffff; }\n";
    let slide = slide(dark, grid);
    assert!(slide.contains(LINES_STYLE), "{slide}");
    assert_eq!(color(&slide, "One"), color(&slide, "three"), "{slide}");
    assert!(color(&slide, "One").is_some(), "{slide}");
}
