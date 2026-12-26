//! What the slide master and its layouts hold of the look of a PowerPoint
//! deck's titles, and what is left to each title (SPEC §11.3, D-1996-1).

use std::io::{Cursor, Read};

use folio::{Name, Target, World};

type Parts = Vec<(String, String)>;

const STYLES: &str = r#"
doc { font: "STIX Two Text"; font-size: 11pt; }
slide-master "Lesson" { title { font-size: 32pt; color: #1f5fa8; } body { font-size: 20pt; } }
slide-layout "Text" { title: area(5%, 5%, 90%, 15%); body: area(5%, 24%, 90%, 68%); }
slide-layout "Cover" { title: area(5%, 35%, 90%, 15%); body: area(5%, 55%, 90%, 30%); }
slide-layout "Bare" { body: area(5%, 5%, 90%, 90%); }
slide { slide-layout: "Text"; }
slide.cover { slide-layout: "Cover"; }
slide.bare { slide-layout: "Bare"; }
heading { slide-role: title; }
"#;

/// The parts of the deck of `slides`, each the class of its slide, if any,
/// and its title.
fn deck(styles: &str, slides: &[(&str, &str)]) -> Parts {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
                    lang = \"en-GB\"\nstyles = [\"main.fsty\"]\n\n\
                    [variants.slides]\ntargets = [\"pptx\"]\n";
    let mut world = World::new(manifest).unwrap();
    world.set_office_mode(folio::OfficeMode::MatchPdf);
    let styles = format!("{STYLES}{styles}");
    world.set_source("main.fsty", &styles).unwrap();
    let text: String = slides
        .iter()
        .map(|(class, title)| {
            let class = match *class {
                "" => String::new(),
                class => format!("(class: \"{class}\")"),
            };
            format!("#slide{class}[\n== {title}\n\nText.\n]\n\n")
        })
        .collect();
    world.set_source("main.fol", &text).unwrap();
    let variant = Name::new("slides").unwrap();
    let compiled = folio::compile(&world, Target::Pptx, Some(&variant)).unwrap();
    assert!(
        compiled.diagnostics.is_empty(),
        "{:?}",
        compiled.diagnostics
    );
    let bytes = compiled.output.expect("a PPTX build writes a file");
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    (0..archive.len())
        .map(|i| {
            let mut file = archive.by_index(i).unwrap();
            let name = file.name().unwrap().into_owned();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            (name, String::from_utf8_lossy(&data).into_owned())
        })
        .collect()
}

fn part<'a>(parts: &'a Parts, name: &str) -> &'a str {
    let part = parts.iter().find(|(n, _)| n == name);
    &part.unwrap_or_else(|| panic!("no part {name}")).1
}

/// What stands in `xml` from `from` to the first `to` after it.
fn between<'a>(xml: &'a str, from: &str, to: &str) -> &'a str {
    let at = xml.find(from).unwrap_or_else(|| panic!("{from}: {xml}"));
    let rest = &xml[at + from.len()..];
    &rest[..rest.find(to).unwrap_or_else(|| panic!("{to}: {rest}"))]
}

/// The first level of the title style of the deck's `n`th slide master.
fn master_title(parts: &Parts, n: usize) -> &str {
    let master = part(parts, &format!("ppt/slideMasters/slideMaster{n}.xml"));
    between(master, "<p:titleStyle>", "</a:lvl1pPr>")
}

/// The list style of the title of the `n`th layout, empty where it has none
/// of its own.
fn layout_title(parts: &Parts, n: usize) -> &str {
    let layout = part(parts, &format!("ppt/slideLayouts/slideLayout{n}.xml"));
    let title = between(layout, "<p:ph type=\"title\"/>", "</p:sp>");
    match title.contains("<a:lstStyle/>") {
        true => "",
        false => between(title, "<a:lstStyle>", "</a:lstStyle>"),
    }
}

/// The paragraphs of the title of the deck's `n`th slide.
fn title(parts: &Parts, n: usize) -> &str {
    let slide = part(parts, &format!("ppt/slides/slide{n}.xml"));
    between(slide, "<p:ph type=\"title\"/>", "</p:txBody>")
        .split_once("<a:lstStyle/>")
        .unwrap()
        .1
}

/// A title that says nothing of its own.
fn plain(text: &str) -> String {
    format!(
        "<a:p><a:r><a:rPr lang=\"en-GB\"/><a:t>{text}</a:t></a:r>\
         <a:endParaRPr lang=\"en-GB\"/></a:p>"
    )
}

#[test]
fn the_master_holds_the_look_that_a_rule_gives_the_titles() {
    let styles = "heading { font-size: 28pt; font-style: italic; \
                  align: center; color: #b00020; }\n";
    let parts = deck(styles, &[("", "One"), ("", "Two")]);
    let master = master_title(&parts, 1);
    assert!(
        master
            .contains(r#"<a:defRPr sz="2800" b="1" i="1"><a:solidFill><a:srgbClr val="B00020"/>"#),
        "{master}"
    );
    assert!(master.starts_with(r#"<a:lvl1pPr algn="ctr""#), "{master}");
    assert_eq!(layout_title(&parts, 1), "");
    assert_eq!(title(&parts, 1), plain("One"));
    assert_eq!(title(&parts, 2), plain("Two"));
}

#[test]
fn a_title_says_only_what_differs() {
    let styles = "slide.warn heading { color: #b00020; }\nslide.light heading { font-weight: 400; }\n\
                  slide.end heading { align: end; }\n";
    let slides = [
        ("", "One"),
        ("", "Mass and _weight_"),
        ("warn", "Three"),
        ("light", "Four"),
        ("end", "Five"),
        ("", "Six"),
        ("", "Seven"),
    ];
    let parts = deck(styles, &slides);
    let master = master_title(&parts, 1);
    assert!(master.contains(r#"algn="l""#), "{master}");
    assert!(
        master.contains(r#"<a:defRPr sz="3200" b="1"><a:solidFill><a:srgbClr val="1F5FA8"/>"#),
        "{master}"
    );
    assert_eq!(title(&parts, 1), plain("One"));
    let mixed = title(&parts, 2);
    assert!(
        mixed.contains(r#"<a:rPr lang="en-GB" i="1"/><a:t>weight</a:t>"#),
        "{mixed}"
    );
    let red = title(&parts, 3);
    assert!(
        red.contains(
            r#"<a:rPr lang="en-GB"><a:solidFill><a:srgbClr val="B00020"/></a:solidFill></a:rPr>"#
        ),
        "{red}"
    );
    let light = title(&parts, 4);
    assert!(light.contains(r#"<a:rPr lang="en-GB" b="0"/>"#), "{light}");
    let end = title(&parts, 5);
    assert!(end.contains(r#"<a:pPr algn="r"/>"#), "{end}");
}

#[test]
fn a_layout_holds_what_its_own_titles_have_beyond_the_masters() {
    let styles = "@export theme { accent1: #b00020; }\n\
                  slide.cover heading { font-size: 48pt; align: center; color: #b00020; }\n";
    let slides = [
        ("cover", "Cover"),
        ("", "One"),
        ("", "Two"),
        ("bare", "Bare"),
    ];
    let parts = deck(styles, &slides);
    assert!(master_title(&parts, 1).contains(r#"sz="3200" b="1""#));
    assert_eq!(layout_title(&parts, 1), "");
    // The lines of a larger title are closer for their size, as the space
    // between them is the same (D-2014-1). A colour of the theme's as its slot.
    let lines = |percent| format!(r#"<a:lnSpc><a:spcPct val="{percent}"/></a:lnSpc>"#);
    assert!(master_title(&parts, 1).contains(&lines(117_200)));
    let own = lines(105_900);
    let level = |n| {
        format!(
            r#"<a:lvl{n}pPr algn="ctr">{own}<a:defRPr sz="4800"><a:solidFill><a:schemeClr val="accent1"/></a:solidFill></a:defRPr></a:lvl{n}pPr>"#
        )
    };
    let levels: String = (1..=9).map(level).collect();
    assert_eq!(layout_title(&parts, 2), levels);
    assert_eq!(title(&parts, 1), plain("Cover"));
    // One in a text box, which takes nothing from the master, says it all.
    let bare = part(&parts, "ppt/slides/slide4.xml");
    let run = between(bare, "<a:rPr", "<a:t>Bare</a:t>");
    for own in [r#"sz="3200""#, r#"b="1""#, "1F5FA8"] {
        assert!(run.contains(own), "{own}: {bare}");
    }
}

#[test]
fn a_tie_keeps_the_declared_value_and_a_slide_counts_once() {
    let styles = "slide.large heading { font-size: 40pt; }\n";
    let parts = deck(styles, &[("large", "One"), ("", "Two")]);
    assert!(master_title(&parts, 1).contains(r#"sz="3200""#));
    assert!(title(&parts, 1).contains(r#"sz="4000""#));
    // The spacing of the lines goes with the size (D-2014-1).
    assert_eq!(title(&parts, 2), plain("Two"));
    assert!(title(&parts, 1).contains("<a:lnSpc>"));
    // The first slide's steps are slides of their own.
    let steps = "One\n\nA #pause B #pause C";
    let parts = deck(styles, &[("large", steps), ("", "Two"), ("", "Three")]);
    assert!(
        parts
            .iter()
            .any(|(name, _)| name == "ppt/slides/slide5.xml")
    );
    assert!(master_title(&parts, 1).contains(r#"sz="3200""#));
    assert!(master_title(&parts, 1).contains(r#"<a:spcPct val="117200"/>"#));
    assert_eq!(title(&parts, 4), plain("Two"));
}

#[test]
fn an_alignment_the_master_declares_is_kept() {
    // In a tie, and on a master whose slides have no title placeholder.
    let styles = "slide-master \"Bare\" { title { align: end; } }\n\
                  slide-master \"Centred\" { title { font-size: 32pt; align: center; } }\n\
                  slide.bare { slide-master: \"Bare\"; }\n\
                  slide.start heading { align: start; }\n";
    let slides = [("", "One"), ("start", "Two"), ("bare", "Three")];
    let parts = deck(styles, &slides);
    for (n, align) in [(1, "ctr"), (2, "r")] {
        let master = master_title(&parts, n);
        assert!(
            master.starts_with(&format!("<a:lvl1pPr algn=\"{align}\"")),
            "{master}"
        );
    }
    assert_eq!(title(&parts, 1), plain("One"));
    let start = title(&parts, 2);
    assert!(start.contains(r#"<a:pPr algn="l"/>"#), "{start}");
}

/// A formula in a title says its own weight, which the title's bold does
/// not give it (D-2056-1).
#[test]
fn a_formula_in_a_title_has_its_own_weight() {
    let light = "math { math-weight: regular; }\n";
    for (styles, bold) in [("", r#"b="1""#), (light, r#"b="0""#)] {
        let parts = deck(styles, &[("", "Energy $E$"), ("", "Two")]);
        assert!(master_title(&parts, 1).contains(r#"b="1""#));
        let title = title(&parts, 1);
        let formula = between(title, "<m:oMath", "</m:oMath>");
        assert!(formula.contains(bold), "{title}");
    }
}

#[test]
fn each_master_holds_the_look_of_its_own_titles() {
    let styles = "slide-master \"Recap\" { title { font-size: 24pt; color: #1f5fa8; } }\n\
                  slide-master \"Plain\" { title { font-size: 32pt; color: #1f5fa8; } }\n\
                  slide.recap { slide-master: \"Recap\"; }\n\
                  slide.recap heading { font-style: italic; }\n";
    let parts = deck(styles, &[("", "One"), ("recap", "Two"), ("", "Three")]);
    let first = master_title(&parts, 1);
    assert!(first.contains(r#"<a:defRPr sz="3200" b="1">"#), "{first}");
    let second = master_title(&parts, 2);
    assert!(
        second.contains(r#"<a:defRPr sz="2400" b="1" i="1">"#),
        "{second}"
    );
    for (n, text) in [(1, "One"), (2, "Two"), (3, "Three")] {
        assert_eq!(title(&parts, n), plain(text));
    }
}
