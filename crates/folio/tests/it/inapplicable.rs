//! Declarations on what their property cannot apply to (SPEC §5.2, §7.9):
//! a page property outside a `page` rule, another property in one, a
//! `page` selector that cannot match, a block property on an element that
//! is always inline, and `width` on an element other than an image. Each is
//! a warning at the declaration, once per rule, never a silent loss (#580).

use folio::{Diagnostic, Name, Severity, Target, World};

const MANIFEST: &str = r#"
[project]
entry = "main.fol"
edition = "2027"
compiler = "0.0.0"
styles = ["styles/main.fsty"]

[variants.exam]
targets = ["pdf"]
"#;

const MAIN: &str = "= Forces\n\nA *strong* word and _emphasis_.\n\n#figure[Body][Caption]\n";

fn world(main: &str, sheet: &str) -> World {
    let mut world = World::builder().build(MANIFEST, None).unwrap();
    world.set_source("main.fol", main).unwrap();
    world.set_source("styles/main.fsty", sheet).unwrap();
    world
}

/// The warnings of the exam build, which must have no errors.
#[track_caller]
fn warnings(main: &str, sheet: &str) -> Vec<Diagnostic> {
    let world = world(main, sheet);
    let compiled = folio::compile(&world, Target::Pdf, Some(&Name::new("exam").unwrap())).unwrap();
    assert!(!compiled.has_errors(), "{:#?}", compiled.diagnostics);
    compiled
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Warning)
        .cloned()
        .collect()
}

/// The text a diagnostic's span covers in the stylesheet.
fn at(world: &World, sheet: &str, diagnostic: &Diagnostic) -> String {
    let location = folio::diag::resolve(world, diagnostic)
        .location
        .expect("a place");
    sheet[location.bytes].to_owned()
}

#[track_caller]
fn messages_in(main: &str, sheet: &str) -> Vec<String> {
    warnings(main, sheet)
        .iter()
        .map(|d| d.message.to_string())
        .collect()
}

#[test]
fn page_properties_outside_a_page_rule() {
    let sheet = "doc { page-size: A5; margin-top: 50mm; }\nparagraph { margin-inner: 50mm; }\n";
    let warnings = warnings(MAIN, sheet);
    let world = world(MAIN, sheet);
    let off: Vec<_> = warnings
        .iter()
        .filter(|d| d.message.contains("applies to pages only"))
        .collect();
    assert_eq!(off.len(), 3, "{warnings:#?}");
    let texts: Vec<String> = off.iter().map(|d| at(&world, sheet, d)).collect();
    assert_eq!(
        texts,
        ["page-size: A5;", "margin-top: 50mm;", "margin-inner: 50mm;"],
        "{off:#?}"
    );
    assert!(
        off[0].hints.iter().any(|h| h.contains("`page { .. }`")),
        "{off:#?}"
    );
    // A class or a label cannot match a page either.
    let messages = messages_in(MAIN, ".wide { page-size: A3; }\n");
    assert_eq!(messages.len(), 1, "{messages:#?}");
    assert!(messages[0].starts_with("`page-size` applies to pages only"));
    // A selector that matches a page sets it: a page has no fields, so a
    // `!=` test holds for it.
    let messages = messages_in(MAIN, "[level!=1] { page-size: A5; }\n");
    assert!(messages.is_empty(), "{messages:#?}");
    // Nor can a subject with a parent or a pseudo-class.
    for sheet in [
        "doc > .wide { margin-top: 30mm; }\n",
        ":first { page-size: A5; }\n",
    ] {
        let messages = messages_in(MAIN, sheet);
        assert_eq!(messages.len(), 1, "{sheet}: {messages:#?}");
        assert!(
            messages[0].contains("applies to pages only"),
            "{messages:#?}"
        );
    }
}

#[test]
fn other_properties_in_a_page_rule() {
    let messages = messages_in(
        MAIN,
        "page { color: #ff0000; space-before: 3cm; page-size: A5; \
         counter-reset: footnote; font-size: 12pt; margin-top: 2em; }\n",
    );
    assert_eq!(
        messages,
        [
            "`color` does not apply to pages, so this declaration has no effect",
            "`space-before` does not apply to pages, so this declaration has no effect",
        ]
    );
}

#[test]
fn a_page_selector_that_cannot_match() {
    for sheet in [
        "doc page { page-size: A3; }\n",
        "page paragraph { color: #ff0000; }\n",
    ] {
        let messages = messages_in(MAIN, sheet);
        assert_eq!(messages.len(), 1, "{sheet}: {messages:#?}");
        assert!(
            messages[0].contains("this selector cannot match and the rule is ignored"),
            "{messages:#?}"
        );
    }
    // The rule is ignored: the page stays A4.
    let world = world(MAIN, "doc page { page-size: A3; }\n");
    let pages = folio::pages(&world, Target::Pdf, Some(&Name::new("exam").unwrap()))
        .unwrap()
        .unwrap();
    let size = pages.master.size;
    assert!((size.width.to_pt() - 595.28).abs() < 0.01, "{size:?}");
}

#[test]
fn block_properties_on_inline_elements() {
    let sheet = "strong { keep-together: true; }\n\
                 strong { space-after: 1pt; breakable: false; }\n\
                 emph { space-before: 1cm; min-height: 2cm; }\n";
    let messages = messages_in(MAIN, sheet);
    assert_eq!(messages.len(), 5, "{messages:#?}");
    assert_eq!(
        messages[0],
        "`keep-together` does not apply to `strong`, which is inline, so this declaration has no effect"
    );
    assert!(messages[4].starts_with("`min-height` does not apply to `emph`"));
    // An inline element draws its box (SPEC §7.2, #1631): its background,
    // borders and padding apply.
    let messages = messages_of(
        "strong { background: #ffff00; border: 1pt solid; padding: 2pt; \
         padding-start: 1pt; border-left: none; box-decoration-break: clone; }\n",
    );
    assert!(messages.is_empty(), "{messages:#?}");
    // Elements that may be blocks are not judged by their name: a display
    // formula, a raw block, a styled block.
    let messages =
        messages_of("math, raw, styled, in-variant { background: #ffff00; space-before: 1em; }\n");
    assert!(messages.is_empty(), "{messages:#?}");
}

fn messages_of(sheet: &str) -> Vec<String> {
    messages_in(MAIN, sheet)
}

#[test]
fn initial_values_and_text_properties_are_not_reported() {
    let messages = messages_of(
        "strong { keep-together: false; space-before: 0pt; color: #ff0000; }\n\
         doc { font-size: 12pt; }\npage { page-size: A5; }\n",
    );
    assert!(messages.is_empty(), "{messages:#?}");
}

#[test]
fn once_per_rule() {
    // A selector list shares its declarations: one warning each, naming
    // every subject it cannot apply to.
    let messages = messages_of("strong, emph { keep-together: true; }\n");
    assert_eq!(
        messages,
        [
            "`keep-together` does not apply to `strong` and `emph`, which are inline, \
             so this declaration has no effect"
        ]
    );
    // A rule that the property applies to in one selector and not in the
    // other is still reported: the declaration is lost on `strong`.
    let messages = messages_of("heading, strong { keep-together: true; }\n");
    assert_eq!(
        messages,
        [
            "`keep-together` does not apply to `strong`, which is inline, so it has no effect on `strong`"
        ]
    );
    let messages = messages_of("page, doc { page-size: A5; }\n");
    assert_eq!(
        messages,
        ["`page-size` applies to pages only, so it has no effect on `doc`"]
    );
}

#[test]
fn width_in_a_selector_list() {
    // Every element the list names is reported at the declaration, and the
    // text stage does not repeat it at the elements.
    let messages = messages_in(
        "= Forces\n\nText with *strong* and _emphasised_ words.\n",
        "strong, emph, figure { width: 50%; }\n",
    );
    assert_eq!(
        messages,
        [
            "`width` does not apply to `strong` and `emph`, which are inline, \
             so it has no effect on `strong` and `emph`"
        ]
    );
    // Nor is a scoped rule's in content.
    let messages = messages_in("#rule strong { width: 50%; }\nSome *strong* text.\n", "");
    assert_eq!(messages.len(), 1, "{messages:#?}");
    assert!(
        messages[0].ends_with("so this declaration has no effect"),
        "{messages:#?}"
    );
    // A `:step` rule is linted, and not repeated at the element either.
    let messages = messages_of("strong:step(1) { width: 50%; }\n");
    assert_eq!(messages.len(), 1, "{messages:#?}");
}

#[test]
fn width_on_inline_elements() {
    // At a rule that names the element, and not again at the element.
    let text = "= Forces\n\nSome *strong* text.\n";
    let warnings = warnings(text, "strong { width: 50%; }\n");
    assert_eq!(warnings.len(), 1, "{warnings:#?}");
    assert_eq!(
        warnings[0].message,
        "`width` does not apply to `strong`, which is inline, so this declaration has no effect"
    );
    let world = world(text, "strong { width: 50%; }\n");
    assert_eq!(
        at(&world, "strong { width: 50%; }\n", &warnings[0]),
        "width: 50%;"
    );
    // A class rule cannot be judged: the text stage warns at the element.
    let messages = messages_in(
        "= Forces\n\nSome #strong(class: \"wide\")[strong] text.\n",
        ".wide { width: 50%; }\n",
    );
    assert_eq!(messages.len(), 1, "{messages:#?}");
    assert!(messages[0].contains("size `strong`"), "{messages:#?}");
    // Blocks and images are sized by it (D-1632-1).
    assert!(messages_of("image { width: 50%; }\n").is_empty());
    assert!(messages_of("figure, paragraph { width: fit-content; }\n").is_empty());
}

#[test]
fn local_overrides() {
    // A block property on an inline instance, and a page property on an
    // element, in content.
    let messages = messages_in(
        "A #styled(keep-together: true)[kept] word.\n\n\
         #styled(page-size: \"A5\")[Text]\n",
        "",
    );
    assert_eq!(messages.len(), 2, "{messages:#?}");
    assert!(
        messages[0].starts_with("`keep-together` does not apply to `styled`, which is inline"),
        "{messages:#?}"
    );
    assert!(
        messages[1].starts_with("`page-size` applies to pages only"),
        "{messages:#?}"
    );
    // Repeated on many instances, it is reported once.
    let messages = messages_in(
        "A #styled(space-before: 1em)[one], #styled(space-before: 1em)[two].\n",
        "",
    );
    assert_eq!(messages.len(), 1, "{messages:#?}");
    // A scoped rule does not style pages.
    let messages = messages_in("#rule page { page-size: A5; }\nText.\n", "");
    assert_eq!(messages.len(), 1, "{messages:#?}");
    assert!(messages[0].starts_with("a scoped rule in content does not style pages"));
    // A styled block takes block properties.
    let block = messages_in("#styled(space-before: 1em)[\n\nA block.\n\n]\n", "");
    assert!(block.is_empty(), "{block:#?}");
}
