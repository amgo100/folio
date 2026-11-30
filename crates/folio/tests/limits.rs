//! Limits on property values that would otherwise reach layout and the PDF
//! writer out of range, the suspects of fuzzing past the style stage (SPEC
//! §11.1, §14.2), whose `compile` target and seeds cover them too: values
//! that are not finite, lengths longer than 1,000,000pt (SPEC §5.1), and
//! page sizes outside PDF's limits.

use folio::style::NodeName;
use folio::{Severity, Target, World, diag};
use folio_component::{Abs, Value};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nstyles = [\"main.fsty\"]\n";

fn build(sheet: &str) -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", "= A\n\nSome text.\n").unwrap();
    world.set_source("main.fsty", sheet).unwrap();
    world
}

/// The diagnostics of a PDF build: severity, message and the text they
/// point at.
fn diagnostics(world: &World) -> Vec<(Severity, String, String)> {
    let compiled = folio::compile(world, Target::Pdf, None).unwrap();
    assert!(compiled.output.is_some(), "a PDF is written");
    compiled
        .diagnostics
        .iter()
        .map(|d| {
            let resolved = diag::resolve(world, d);
            let text = resolved.location.map_or(String::new(), |l| {
                world.source(&l.path).unwrap().text()[l.bytes].to_string()
            });
            (d.severity, d.message.to_string(), text)
        })
        .collect()
}

fn page_size(world: &World) -> (f64, f64) {
    let pages = folio::pages(world, Target::Pdf, None).unwrap().unwrap();
    (
        pages.master.size.width.to_pt(),
        pages.master.size.height.to_pt(),
    )
}

#[test]
fn values_that_are_not_finite_are_errors() {
    for (sheet, property, what) in [
        ("doc { font-size: 1e308pt * 10; }", "font-size", "length"),
        ("paragraph { indent: -1e308pt * 10; }", "indent", "length"),
        (
            "page { page-size: 1e308pt * 10 100mm; }",
            "page-size",
            "length",
        ),
        // Not a number, which a length would make zero.
        (
            "paragraph { indent: -1e308pt * 10 + 1e308em * 10; }",
            "indent",
            "length",
        ),
    ] {
        let world = build(sheet);
        let diags = diagnostics(&world);
        let error = diags
            .iter()
            .find(|(severity, ..)| *severity == Severity::Error)
            .unwrap_or_else(|| panic!("{sheet}: no error in {diags:?}"));
        assert_eq!(
            error.1,
            format!("wrong value for `{property}`: this {what} is not finite"),
            "{sheet}"
        );
        assert!(sheet.contains(&error.2), "{sheet}: points at {:?}", error.2);
    }
    // A float that overflows is an error where it does, in a stylesheet as
    // in a script (D-595-1).
    let sheet = "paragraph { widows: 1e308 * 10; }";
    let diags = diagnostics(&build(sheet));
    let error = diags
        .iter()
        .find(|(severity, ..)| *severity == Severity::Error)
        .unwrap_or_else(|| panic!("{sheet}: no error in {diags:?}"));
    assert_eq!(error.1, "the result is too large", "{sheet}");
    assert!(sheet.contains(&error.2), "{sheet}: points at {:?}", error.2);
}

#[test]
fn lengths_longer_than_the_limit_are_errors() {
    for (sheet, property) in [
        ("doc { font-size: 1e300pt; }", "font-size"),
        ("paragraph { indent: 1e300pt; }", "indent"),
        ("paragraph { indent: -1000001pt; }", "indent"),
        ("heading { space-before: 1e6pt + 1pt; }", "space-before"),
        ("page { page-size: 1e300pt 100mm; }", "page-size"),
        ("page { page-size: 100mm 2e6pt; }", "page-size"),
        // At the nominal font size it is checked at, 10pt.
        ("heading { space-before: 1e300em; }", "space-before"),
    ] {
        let world = build(sheet);
        let diags = diagnostics(&world);
        let error = diags
            .iter()
            .find(|(severity, ..)| *severity == Severity::Error)
            .unwrap_or_else(|| panic!("{sheet}: no error in {diags:?}"));
        assert_eq!(
            error.1,
            format!(
                "wrong value for `{property}`: this length is beyond ±1000000pt \
                 (about 350 m), the limit of a length"
            ),
            "{sheet}"
        );
        assert!(sheet.contains(&error.2), "{sheet}: points at {:?}", error.2);
    }
}

#[test]
fn lengths_up_to_the_limit_are_kept() {
    let world = build("doc { font-size: 1000000pt; }\nparagraph { indent: -1e6pt; }\n");
    let diags = diagnostics(&world);
    assert!(
        !diags
            .iter()
            .any(|(severity, ..)| *severity == Severity::Error),
        "{diags:?}"
    );
    let styled = folio::styles(&world, Target::Pdf, None).unwrap().unwrap();
    let nodes = styled.nodes();
    let paragraph = nodes
        .iter()
        .find(|n| styled.value(n, "indent") == Some(&Value::Length(Abs::pt(-1e6))))
        .unwrap_or_else(|| panic!("no paragraph with the indent"));
    assert_eq!(
        styled.value(paragraph, "font-size"),
        Some(&Value::Length(Abs::pt(1e6)))
    );
}

#[test]
fn an_em_length_longer_than_the_limit_at_a_font_size_is_left_out() {
    // Within the limit where it is declared, at a nominal font size, but
    // not at the element's: the value is left out, and the initial one
    // used, so nothing after Style sees it.
    let world = build("doc { font-size: 1e6pt; }\nheading { space-before: 2em; }\n");
    let diags = diagnostics(&world);
    assert!(
        !diags
            .iter()
            .any(|(severity, ..)| *severity == Severity::Error),
        "{diags:?}"
    );
    let styled = folio::styles(&world, Target::Pdf, None).unwrap().unwrap();
    let nodes = styled.nodes();
    let heading = nodes
        .iter()
        .find(|n| matches!(&n.name, NodeName::Element(q) if q.to_string() == "heading"))
        .expect("a heading");
    assert_eq!(
        styled.value(heading, "font-size"),
        Some(&Value::Length(Abs::pt(1e6)))
    );
    // Not `2em`, 2,000,000pt, but what the heading has without it.
    let without = build("doc { font-size: 1e6pt; }\n");
    let styled_without = folio::styles(&without, Target::Pdf, None).unwrap().unwrap();
    let nodes_without = styled_without.nodes();
    let heading_without = nodes_without
        .iter()
        .find(|n| matches!(&n.name, NodeName::Element(q) if q.to_string() == "heading"))
        .expect("a heading");
    assert_eq!(
        styled.value(heading, "space-before"),
        styled_without.value(heading_without, "space-before")
    );
    // The base stylesheet's `1.2em` is too long there as well, so both fall
    // back to the initial value.
    assert_eq!(
        styled.value(heading, "space-before"),
        Some(&Value::Length(Abs::zero()))
    );
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    for page in &pages.pages {
        let mut stack = vec![&page.fragment];
        while let Some(fragment) = stack.pop() {
            assert!(fragment.size.width.is_finite() && fragment.size.height.is_finite());
            for (pos, item) in &fragment.items {
                assert!(pos.x.is_finite() && pos.y.is_finite());
                if let folio::FragmentItem::Group(group) = item {
                    stack.push(group);
                }
            }
        }
    }
}

#[test]
fn page_sizes_outside_pdf_limits_are_clamped_with_a_warning() {
    let world = build("page { page-size: 20000pt 2pt; }\n");
    assert_eq!(page_size(&world), (14_400.0, 3.0));
    let diags = diagnostics(&world);
    let warning = diags
        .iter()
        .find(|(_, message, _)| message.starts_with("this page size"))
        .unwrap_or_else(|| panic!("no warning in {diags:?}"));
    assert_eq!(warning.0, Severity::Warning);
    assert_eq!(
        warning.1,
        "this page size, 20000.0pt by 2.0pt, is outside what PDF allows; \
         the pages are 14400.0pt by 3.0pt"
    );
    assert_eq!(warning.2, "page-size: 20000pt 2pt;");

    // Up to the limit of a length, which is written in scientific
    // notation.
    let huge = build("page { page-size: 1e6pt 100mm; }\n");
    assert_eq!(page_size(&huge).0, 14_400.0);
    assert!(
        diagnostics(&huge)
            .iter()
            .any(|(_, message, _)| message.starts_with("this page size, 1e6pt by")),
        "{:?}",
        diagnostics(&huge)
    );
}

#[test]
fn page_sizes_within_pdf_limits_are_kept_without_a_warning() {
    for (sheet, size) in [
        ("", (595.2755905511812, 841.8897637795276)),
        (
            "page { page-size: A3; }",
            (841.8897637795276, 1190.5511811023623),
        ),
        ("page { page-size: 14400pt 3pt; }", (14_400.0, 3.0)),
    ] {
        let world = build(sheet);
        assert_eq!(page_size(&world), size, "{sheet}");
        let diags = diagnostics(&world);
        assert!(
            !diags
                .iter()
                .any(|(_, m, _)| m.starts_with("this page size")),
            "{sheet}: {diags:?}"
        );
    }
}

#[test]
fn the_page_size_warning_points_at_the_declaration_that_set_it() {
    // Neither a `page-size` on another element nor an invalid one that
    // comes later set the page's size.
    let world = build(
        "page { page-size: 20000pt 100mm; }\n\
         heading { page-size: A4; }\n\
         page { page-size: 1e308pt * 10 100mm; }\n",
    );
    let diags = diagnostics(&world);
    let warning = diags
        .iter()
        .find(|(_, message, _)| message.starts_with("this page size"))
        .unwrap_or_else(|| panic!("no warning in {diags:?}"));
    assert_eq!(warning.2, "page-size: 20000pt 100mm;");
}

#[test]
fn margins_wider_than_the_page_leave_the_body_on_it() {
    let world = build("page { page-size: 2pt 2pt; margin-inner: 20mm; margin-top: 20mm; }\n");
    let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
    let master = pages.master;
    assert_eq!(page_size(&world), (3.0, 3.0));
    assert!(master.body.origin.x < master.size.width);
    assert!(master.body.origin.y < master.size.height);
}
