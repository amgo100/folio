//! Numbers a script shows in markup (SPEC §4.4, D-575-1, D-575-2): an
//! integer or a float shown as content, in text or in a cell of a grid's
//! `rows:`, is text in the font of the text around it, written in the
//! format of its language: its decimal marker, a true minus, and the
//! shorter of its plain and power-of-ten forms (D-324-2).

use folio::eval::{Content, Node};
use folio::{Fragment, FragmentItem, Severity, Target, World};

fn world(lang: &str, text: &str) -> World {
    let manifest = format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"{lang}\"\n"
    );
    let mut world = World::new(&manifest).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// The glyph runs of a fragment and its descendants: their text and the
/// PostScript name of their font.
fn runs(world: &World, fragment: &Fragment, out: &mut Vec<(String, String)>) {
    let fonts = folio::fonts(world).unwrap();
    for (_, item) in &fragment.items {
        match item {
            FragmentItem::Group(group) => runs(world, group, out),
            FragmentItem::Text(run) => {
                let font = fonts.faces()[run.font.0 as usize]
                    .postscript_name
                    .to_string();
                out.push((run.text.to_string(), font));
            }
            _ => {}
        }
    }
}

/// The glyph runs of a build's pages; fails on errors and warnings.
fn shown_runs(lang: &str, text: &str) -> Vec<(String, String)> {
    let world = world(lang, text);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let diagnostics: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity >= Severity::Warning)
        .map(|d| d.message.to_string())
        .collect();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let mut out = Vec::new();
    for page in pages.pages.iter() {
        runs(&world, &page.fragment, &mut out);
    }
    out
}

/// The text of a build's pages.
fn shown(lang: &str, text: &str) -> String {
    shown_runs(lang, text).into_iter().map(|(t, _)| t).collect()
}

#[test]
fn numbers_in_text_follow_the_language() {
    let text = "Mean: #((0.25 + 0.5) / 2) and #(-3), #(0.1 + 0.2), #(1e21), #(12345), \
                #(2.0 * 1.5e8), #(1e-7), #(1 / 3).";
    assert_eq!(
        shown("en", text),
        "Mean: 0.375 and −3, 0.3, 1\u{202f}×\u{202f}10²¹, 12\u{202f}345, \
         3\u{202f}×\u{202f}10⁸, 1\u{202f}×\u{202f}10⁻⁷, \
         0.333\u{202f}333\u{202f}333\u{202f}333\u{202f}333."
    );
    assert_eq!(
        shown("pl", text),
        "Mean: 0,375 and −3, 0,3, 1\u{202f}×\u{202f}10²¹, 12\u{202f}345, \
         3\u{202f}×\u{202f}10⁸, 1\u{202f}×\u{202f}10⁻⁷, \
         0,333\u{202f}333\u{202f}333\u{202f}333\u{202f}333."
    );
    // `decimal-marker` chooses the marker as it does for quantities.
    let world = {
        let mut world = World::new(
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
             lang = \"pl\"\nstyles = [\"main.fsty\"]\n",
        )
        .unwrap();
        world.set_source("main.fol", "#(1.5) _#(2.5)_").unwrap();
        world
            .set_source("main.fsty", "emph { decimal-marker: point; }")
            .unwrap();
        world
    };
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let mut out = Vec::new();
    runs(&world, &pages.pages[0].fragment, &mut out);
    let text: String = out.into_iter().map(|(t, _)| t).collect();
    assert_eq!(text, "1,5 2.5");
}

#[test]
fn numbers_in_rows_cells_follow_the_language() {
    let text = "#grid(rows: ((0.1 + 0.2, 1e21, -1.5, 7),))";
    assert_eq!(shown("en", text), "0.31\u{202f}×\u{202f}10²¹−1.57");
    assert_eq!(shown("pl", text), "0,31\u{202f}×\u{202f}10²¹−1,57");
}

/// A number is set in the font of the text around it, bold in a heading
/// and italic in emphasis, not in the math font.
#[test]
fn numbers_take_the_font_of_their_text() {
    let runs = shown_runs("en", "= Question #(1 + 1)\n\nTake _#(2.5)_ and #(3).");
    let font_of = |text: &str| {
        runs.iter()
            .find(|(t, _)| t.contains(text))
            .map(|(_, font)| font.clone())
            .unwrap_or_else(|| panic!("no run holds {text}: {runs:?}"))
    };
    assert_eq!(font_of("Question"), font_of("2"));
    assert_eq!(font_of("Take"), font_of("3"));
    assert!(font_of("2.5").contains("Italic"), "{runs:?}");
    assert!(
        runs.iter().all(|(_, font)| !font.contains("Math")),
        "{runs:?}"
    );
}

/// A quotation mark after a number closes, as after the digits it shows.
#[test]
fn a_quotation_mark_after_a_number_closes() {
    assert_eq!(
        shown("en", "He scored \"#(3)\" marks in the #(1990)'s."),
        "He scored “3” marks in the 1990’s."
    );
    assert_eq!(shown("pl", "Wynik \"#(3.5)\"."), "Wynik „3,5”.");
}

/// The plain text of content keeps a number, with a decimal point, so
/// a document title or a reference's supplement keeps it; `repr` gives the
/// code form, and a float that is not finite shows its code form.
#[test]
fn numbers_in_plain_text_and_code() {
    let world = world("pl", "Part #(-1.5) of #(0.1 + 0.2)");
    let content = folio::evaluate(&world, None).unwrap().unwrap();
    assert_eq!(content.plain_text(), "Part −1.5 of 0.3");
    assert_eq!(
        shown("pl", "#repr(0.1 + 0.2) #repr(-3) #(1e308 * 10.0)"),
        "0.30000000000000004 -3 inf"
    );
}

/// A number is no formula: it is a `script-number` element, which `math`
/// selectors and queries do not reach.
#[test]
fn numbers_are_no_formulas() {
    let world = world("en", "#(3) and #(2.5)");
    let content = folio::evaluate(&world, None).unwrap().unwrap();
    fn names(content: &Content, out: &mut Vec<String>) {
        for node in content.nodes() {
            if let Node::Element(element) = node {
                out.push(element.name.to_string());
                for (_, value) in element.fields.iter() {
                    if let folio::eval::Value::Content(inner) = value {
                        names(inner, out);
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    names(&content, &mut out);
    assert!(!out.iter().any(|name| name == "math"), "{out:?}");
    assert_eq!(
        out.iter().filter(|name| *name == "script-number").count(),
        2
    );
}

/// A reference's supplement writes a number in the language of the
/// reference.
#[test]
fn numbers_in_a_supplement_follow_the_language() {
    let mut world = World::new(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"pl\"\nstyles = [\"main.fsty\"]\n",
    )
    .unwrap();
    world
        .set_source("main.fsty", "figure { numbering: \"1\"; }\n")
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#figure[Ball][Path.] <fig:ball>\n\nSee @fig:ball[Fig. #(2.5)].\n",
        )
        .unwrap();
    let text: String = folio::text(&world, Target::Pdf, None)
        .unwrap()
        .unwrap()
        .paragraphs
        .last()
        .unwrap()
        .shaped
        .text()
        .replace('\u{a0}', " ");
    assert!(text.contains("Fig. 2,5 1"), "{text:?}");
}

/// An outline lists a heading's number in its language too.
#[test]
fn numbers_in_an_outline_follow_the_language() {
    let world = world("pl", "#outline(heading)\n\n= Część #(1.5)\n");
    let paragraphs: Vec<String> = folio::text(&world, Target::Pdf, None)
        .unwrap()
        .unwrap()
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().to_string())
        .collect();
    assert!(
        paragraphs
            .iter()
            .filter(|p| p.contains("Część 1,5"))
            .count()
            == 2,
        "{paragraphs:?}"
    );
}

/// A label after a number labels the construct around it, as after the
/// digits it shows; content holding a number can stand in an equation.
#[test]
fn a_number_is_text_to_labels_and_equations() {
    let mut world = World::new(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"en\"\nstyles = [\"main.fsty\"]\n",
    )
    .unwrap();
    world
        .set_source("main.fsty", "heading { numbering: \"1\"; }\n")
        .unwrap();
    world
        .set_source(
            "main.fol",
            "#let n = 3\n= Question #n <q>\n\nSee @q. #let c = [#n]\n$x = #c$\n",
        )
        .unwrap();
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let problems: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity >= Severity::Warning)
        .map(|d| d.message.to_string())
        .collect();
    assert!(problems.is_empty(), "{problems:?}");
    let paragraphs: Vec<String> = folio::text(&world, Target::Pdf, None)
        .unwrap()
        .unwrap()
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().replace('\u{a0}', " "))
        .collect();
    assert!(
        paragraphs.iter().any(|p| p.starts_with("See Section 1.")),
        "{paragraphs:?}"
    );
}

/// A project may still declare an element named `number`.
#[test]
fn a_project_may_declare_a_number_element() {
    let world = world(
        "en",
        "#element number() { kind: inline }\n#number[x] and #(2)\n",
    );
    assert_eq!(shown_runs("en", "#(2)").len(), 1);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| d.message.to_string())
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
}
