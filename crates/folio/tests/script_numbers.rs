//! Numbers a script shows in markup (SPEC §4.4, D-575-1): an integer or a
//! float shown as content, in text or in a cell of a grid's `rows:`, is
//! written as `num` writes it without options, in the language of its
//! text: its decimal marker, a true minus, and the shorter of its plain
//! and power-of-ten forms (D-324-2).

use folio::eval::{Content, Node, Value};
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

fn runs(fragment: &Fragment, out: &mut String) {
    for (_, item) in &fragment.items {
        match item {
            FragmentItem::Group(group) => runs(group, out),
            FragmentItem::Text(run) => {
                out.push_str(&run.text);
                out.push('|');
            }
            _ => {}
        }
    }
}

/// The text of a build's pages, each glyph run followed by `|`.
fn shown(lang: &str, text: &str) -> String {
    let world = world(lang, text);
    let compiled = folio::compile(&world, Target::Pdf, None).unwrap();
    let errors: Vec<_> = compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| d.message.to_string())
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let mut out = String::new();
    for page in pages.pages.iter() {
        runs(&page.fragment, &mut out);
    }
    out
}

/// The formulas of the content, as `folio_math::Formula::repr` writes
/// them.
fn formulas(text: &str) -> Vec<String> {
    fn walk(content: &Content, out: &mut Vec<String>) {
        for node in content.nodes() {
            let Node::Element(element) = node else {
                continue;
            };
            if element.name.to_string() == "math"
                && let Some(Value::Math(formula)) = element.field("tree")
            {
                out.push(formula.repr());
            }
            for (_, value) in element.fields.iter() {
                if let Value::Content(inner) = value {
                    walk(inner, out);
                }
            }
        }
    }
    let world = world("en", text);
    let content = folio::evaluate(&world, None).unwrap().unwrap();
    let mut out = Vec::new();
    walk(&content, &mut out);
    out
}

#[test]
fn numbers_in_text_follow_the_language() {
    let text = "Mean: #((0.25 + 0.5) / 2) and #(-3), #(0.1 + 0.2), #(1e21), #(12345), \
                #(2.0 * 1.5e8), #(1 / 3).";
    assert_eq!(
        shown("en", text),
        "Mean: |0.375| and |−|3|, |0.3|, |1|×|10|21|, |12\u{202f}345|, |3|×|10|8|, \
         |0.333\u{202f}333\u{202f}333\u{202f}333\u{202f}333|.|"
    );
    assert_eq!(
        shown("pl", text),
        "Mean: |0,375| and |−|3|, |0,3|, |1|×|10|21|, |12\u{202f}345|, |3|×|10|8|, \
         |0,333\u{202f}333\u{202f}333\u{202f}333\u{202f}333|.|"
    );
}

#[test]
fn numbers_in_rows_cells_follow_the_language() {
    let text = "#grid(rows: ((0.1 + 0.2, 1e21, -1.5, 7),))";
    assert_eq!(shown("en", text), "0.3|1|×|10|21|−|1.5|7|");
    assert_eq!(shown("pl", text), "0,3|1|×|10|21|−|1,5|7|");
}

/// A number shown is a quantity node, as `num` makes it; `repr` keeps the
/// code form, and a float that is not finite keeps it too.
#[test]
fn numbers_shown_are_quantities() {
    assert_eq!(
        formulas("#(-3) #(0.1 + 0.2) #(1.7976931348623157e308) #(-0.0) #num(7)"),
        [
            "[qty(-3)]",
            "[qty(0.3)]",
            "[qty(1.7976931348623157e308)]",
            "[qty(0)]",
            "[qty(7)]",
        ]
    );
    assert_eq!(
        shown("pl", "#repr(0.1 + 0.2) #repr(-3) #(1e308 * 10.0)"),
        "0.30000000000000004 -3 inf|"
    );
}
