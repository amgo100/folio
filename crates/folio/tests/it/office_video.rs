//! Online videos in PowerPoint and Word (SPEC §11.2, §11.3, D-2249-2).

use std::io::{Cursor, Read};

use folio::{Name, OfficeMode, Severity, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en-GB\"\n\n\
                        [components]\nmedia = {}\n\n\
                        [variants.slides]\ntargets = [\"pptx\", \"docx\"]\n";

const YOUTUBE: &str = "https://www.youtube.com/watch?v=aqz-KE-bpKQ";

/// Each part of a build named in `parts`.
fn parts(mode: OfficeMode, target: Target, body: &str, parts: &[&str]) -> Vec<String> {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_office_mode(mode);
    let text = format!("#slide[\n  = Falling\n\n{body}\n]\n");
    world.set_source("main.fol", &text).unwrap();
    let variant = Name::new("slides").unwrap();
    let compiled = folio::compile(&world, target, Some(&variant)).unwrap();
    let mut errors = compiled.diagnostics.iter();
    assert!(errors.all(|d| d.severity != Severity::Error));
    let bytes = compiled.output.expect("a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    let mut read = |name: &&str| {
        let mut xml = String::new();
        let mut file = archive.by_name(name).unwrap();
        file.read_to_string(&mut xml).unwrap();
        xml
    };
    parts.iter().map(&mut read).collect()
}

/// The first slide of a deck and its relationships.
fn slide(mode: OfficeMode, body: &str) -> [String; 2] {
    let names = ["ppt/slides/slide1.xml", "ppt/slides/_rels/slide1.xml.rels"];
    parts(mode, Target::Pptx, body, &names).try_into().unwrap()
}

/// Each slide of a deck of one slide, `body`, with a stylesheet.
fn styled(mode: OfficeMode, styles: &str, body: &str) -> Vec<String> {
    let manifest = MANIFEST.replace(
        "\n\n[components]",
        "\nstyles = [\"deck.fsty\"]\n\n[components]",
    );
    let mut world = World::new(&manifest).unwrap();
    world.set_office_mode(mode);
    world.set_source("deck.fsty", styles).unwrap();
    let text = format!("#slide[\n  = Falling\n\n{body}\n]\n");
    world.set_source("main.fol", &text).unwrap();
    let variant = Name::new("slides").unwrap();
    let compiled = folio::compile(&world, Target::Pptx, Some(&variant)).unwrap();
    let mut errors = compiled.diagnostics.iter();
    assert!(errors.all(|d| d.severity != Severity::Error));
    let bytes = compiled.output.expect("a deck");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    (1..)
        .map_while(|n| {
            let mut xml = String::new();
            let mut file = archive.by_name(&format!("ppt/slides/slide{n}.xml")).ok()?;
            file.read_to_string(&mut xml).unwrap();
            Some(xml)
        })
        .collect()
}

/// How often slides start a video on a step.
fn played(slides: &[String]) -> usize {
    let played = slides.iter().map(|s| s.matches("playFrom(0.0)").count());
    played.sum()
}

const MODES: [OfficeMode; 2] = [OfficeMode::Editable, OfficeMode::MatchPdf];

#[test]
fn a_video_plays_in_powerpoint_on_a_click() {
    for mode in MODES {
        let body = format!("#video(\"{YOUTUBE}\", alt: \"A feather\", from: 5s, to: 9s)");
        let [slide, rels] = slide(mode, &body);
        let address =
            "https://www.youtube.com/embed/aqz-KE-bpKQ?feature=oembed&amp;start=5&amp;end=9";
        assert!(
            rels.contains(&format!("Target=\"{address}\" TargetMode=\"External\"")),
            "{rels}"
        );
        assert!(slide.contains("<a:videoFile r:link="), "{slide}");
        assert!(slide.contains("action=\"ppaction://media\""));
        assert!(slide.contains("descr=\"A feather\""));
        assert!(slide.contains("cmd=\"togglePause\""));
        // By itself it starts on nothing, so it has no click in the slide's
        // sequence.
        assert!(!slide.contains("mainSeq"));
    }
}

#[test]
fn a_step_plays_a_video_in_powerpoint() {
    for mode in MODES {
        // With what its step brings, and on a step of its own.
        for (after, node) in [("\n\n#pause\n\nWatch.", "withEffect"), ("", "clickEffect")] {
            let body = format!("#video(\"{YOUTUBE}\", alt: \"A\", start: on-step(2)){after}");
            let [slide, _] = slide(mode, &body);
            let play = slide.split("cmd=\"playFrom(0.0)\"").next().unwrap();
            let effect = play.rsplit("presetClass=\"mediacall\"").next().unwrap();
            assert!(
                slide.contains("playFrom") && slide.contains("mainSeq"),
                "{slide}"
            );
            assert!(effect.contains(node), "{node}: {slide}");
        }
        let body = format!("#video(\"{YOUTUBE}\", alt: \"A\", start: on-step(1))");
        let [slide, _] = slide(mode, &body);
        assert!(slide.contains("evt=\"onBegin\"") && slide.contains("playFrom"));
    }
}

#[test]
fn videos_on_steps_of_their_own_each_have_their_click() {
    for mode in MODES {
        // The first on the page plays last.
        let body = format!(
            "#video(\"{YOUTUBE}\", alt: \"A\", start: on-step(3), width: 5cm)\n\n\
             #video(\"{YOUTUBE}\", alt: \"B\", start: on-step(2), width: 5cm)"
        );
        let [slide, _] = slide(mode, &body);
        let shape = |alt: &str| {
            let before = slide.split(&format!("descr=\"{alt}\"")).next().unwrap();
            let id = before.rsplit("<p:cNvPr id=\"").next().unwrap();
            id.split('"').next().unwrap().to_owned()
        };
        let played: Vec<&str> = slide
            .split("cmd=\"playFrom(0.0)\"")
            .skip(1)
            .map(|after| after.split("spid=\"").nth(1).unwrap())
            .map(|after| after.split('"').next().unwrap())
            .collect();
        assert_eq!(played, [shape("B"), shape("A")]);
    }
}

#[test]
fn a_video_plays_on_its_step_where_its_slide_is_split() {
    let long = "A paragraph that takes some room on the slide.\n\n".repeat(30);
    let video = format!("#video(\"{YOUTUBE}\", alt: \"A\", start: on-step(2), width: 5cm)");
    let styles = "doc { slide-overflow: split; }";
    let slides = styled(OfficeMode::MatchPdf, styles, &format!("{video}\n\n{long}"));
    assert!(slides.len() > 1);
    assert_eq!(played(&slides), 1);
}

#[test]
fn a_video_in_a_figures_cell_plays() {
    let styles = "figure { slide-role: picture; } grid { pptx-grid: table; }";
    let video = format!("#video(\"{YOUTUBE}\", alt: \"A\", width: 5cm)");
    let body = format!("#figure[#grid[\n#cell[Text.]\n#cell[{video}]\n]]");
    let slides = styled(OfficeMode::MatchPdf, styles, &body);
    assert!(slides[0].contains("<a:videoFile"), "{slides:?}");
}

#[test]
fn a_video_restyled_by_a_step_starts_once() {
    // Its last step leaves room, which an easy-to-edit deck shows on another
    // slide.
    let rest = "#uncover(\"2-\")[Two.]\n\n#uncover(\"3-\")[Three.]\n\n\
                #only(\"1-3\")[Gone.]\n\n#uncover(\"4-\")[Four.]";
    for mode in MODES {
        for step in 2..=4 {
            let video =
                format!("#video(\"{YOUTUBE}\", alt: \"A\", start: on-step({step}), width: 5cm)");
            let styles = "image:step(3) { border-radius: 12pt; }";
            let slides = styled(mode, styles, &format!("{video}\n\n{rest}"));
            assert_eq!(played(&slides), 1, "{mode:?} {step}");
        }
    }
}

#[test]
fn a_vimeo_address_keeps_the_key_and_the_start() {
    let body = "#video(\"https://vimeo.com/76979871/0a1b2c3d4e\", alt: \"A\", from: 65s)";
    let [_, rels] = slide(OfficeMode::Editable, body);
    let address = "https://player.vimeo.com/video/76979871?h=0a1b2c3d4e#t=65s";
    assert!(rels.contains(address), "{rels}");
}

#[test]
fn a_click_in_word_opens_the_page_of_a_video() {
    for mode in MODES {
        let body = format!("#video(\"{YOUTUBE}\", alt: \"A feather\", from: 5s)");
        let names = ["word/document.xml", "word/_rels/document.xml.rels"];
        let made = parts(mode, Target::Docx, &body, &names);
        let link = made[0]
            .split("<a:hlinkClick r:id=\"")
            .nth(1)
            .expect("a link");
        let id = link.split('"').next().unwrap();
        let of = made[1]
            .split("<Relationship ")
            .find(|r| r.contains(&format!("Id=\"{id}\"")));
        let of = of.unwrap();
        assert!(
            of.contains("watch?v=aqz-KE-bpKQ&amp;t=5s") && of.contains("External"),
            "{of}"
        );
    }
}

#[test]
fn the_export_report_says_nothing_of_a_video_that_plays() {
    let mut world = World::new(MANIFEST).unwrap();
    let text = format!("#slide[\n  = Falling\n\n#video(\"{YOUTUBE}\", alt: \"A\")\n]\n");
    world.set_source("main.fol", &text).unwrap();
    let key = folio::BuildKey {
        version: None,
        target: Target::Pptx,
        variant: Some(Name::new("slides").unwrap()),
    };
    let report = format!("{:?}", folio::export_report(&world, [key]).unwrap());
    assert!(!report.contains("Fallback"), "{report}");
}
