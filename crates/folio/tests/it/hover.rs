//! Hover (SPEC §12.3): a label shows what it names, with its number and
//! how a reference reads; an element of a component its schema.

use folio::World;
use folio::hover;

const MANIFEST: &str = "[components]\nexam = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en-GB\"\n";

#[test]
fn a_label_shows_its_number_and_reference() {
    let main = "#figure(caption: [A ramp.])[Ramp] <fig:a>\n\nSee @fig:a.\n\n#question[Find it.]\n";
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("main.fol", main).unwrap();
    let at = main.find("@fig:a").unwrap() + 2;
    let found = hover::hover(&world, "main.fol", at).unwrap();
    assert_eq!(&main[found.range.clone()], "fig:a");
    // The figure has no numbering pattern, so no number of its own; a plain
    // reference shows its counter's value, the word and number joined by
    // a no-break space.
    assert!(
        found
            .text
            .contains("`figure`, a reference reads `Figure\u{a0}1`"),
        "{:?}",
        found.text
    );
    let at = main.find("#question").unwrap() + 3;
    let found = hover::hover(&world, "main.fol", at).unwrap();
    assert!(
        found.text.starts_with("# `exam.question`"),
        "{}",
        found.text
    );
    // A label no element has.
    world.set_source("main.fol", "See @nowhere.\n").unwrap();
    let found = hover::hover(&world, "main.fol", 6).unwrap();
    assert!(found.text.contains("No element"), "{}", found.text);
}

/// A token's value ends at its `;`, or at the `}` of the block it is in.
#[test]
fn a_token_shows_its_values() {
    let manifest = format!("{MANIFEST}styles = [\"s.fsty\"]\n");
    let mut world = World::new(&manifest).unwrap();
    world.set_source("main.fol", "Text.\n").unwrap();
    let sheet = "$ink: #111111;\n@variant exam { $ink: #222222 }\nparagraph { color: $ink; }\n";
    world.set_source("s.fsty", sheet).unwrap();
    let at = sheet.rfind("$ink").unwrap() + 2;
    let found = hover::hover(&world, "s.fsty", at).unwrap();
    assert!(
        found.text.contains("- `#111111` in s.fsty:1"),
        "{}",
        found.text
    );
    assert!(
        found.text.contains("- `#222222` in s.fsty:2"),
        "{}",
        found.text
    );
}

const SWITCHES: &str = "[switches]\naudience = [\"student\", \"teacher\"]\n\
                        answers = [\"none\", \"appendix\"]\n\n[variants.handout]\ntargets = [\"pdf\"]\n\n\
                        [variants.key]\ntargets = [\"pdf\"]\naudience = \"teacher\"\n";

/// A switch shows its values and the variants that have each, wherever it is
/// named (SPEC §6.1).
#[test]
fn a_switch_shows_its_values() {
    let mut world = World::new(&format!("{MANIFEST}\n{SWITCHES}")).unwrap();
    let expected = "`audience`: a switch of the project's variants\n\n\
                    - `student`, the default: `handout`\n- `teacher`: `key`";
    for (path, text) in [
        ("main.fol", "#in-variant(audience: \"teacher\")[a]\n"),
        ("main.fol", "#if switch.audience == \"teacher\" [a]\n"),
        (
            "main.fol",
            "#rule @variant[audience=teacher] heading { color: red; }\n",
        ),
        (
            "s.fsty",
            "@variant[audience=teacher] { heading { color: red; } }\n",
        ),
    ] {
        world.set_source(path, text).unwrap();
        let at = text.find("audience").unwrap() + 2;
        let found = hover::hover(&world, path, at).unwrap_or_else(|| panic!("{text}"));
        assert_eq!(&text[found.range.clone()], "audience");
        assert_eq!(found.text, expected, "{text}");
    }
    // The element's page lists the project's switches.
    let text = "#in-variant(\"key\")[a]\n";
    world.set_source("main.fol", text).unwrap();
    let page = hover::hover(&world, "main.fol", 3).unwrap().text;
    assert!(page.contains("`audience`"), "{page}");
}

/// An element's name in a `:not(..)` shows its schema, as elsewhere in a
/// selector (#1342).
#[test]
fn an_element_left_out_shows_its_schema() {
    let manifest = format!("{MANIFEST}styles = [\"s.fsty\"]\n");
    let mut world = World::new(&manifest).unwrap();
    world.set_source("main.fol", "Text.\n").unwrap();
    let sheet = "question:not(:has(part)):not(figure) { color: #111111; }\n";
    world.set_source("s.fsty", sheet).unwrap();
    for (name, title) in [("part", "exam.part"), ("figure", "figure")] {
        let at = sheet.find(name).unwrap() + 2;
        let found = hover::hover(&world, "s.fsty", at).unwrap();
        assert!(found.text.contains(&format!("`{title}`")), "{}", found.text);
    }
}

#[test]
fn align_areas_shows_its_values_in_a_slide_layout() {
    let mut world = World::new(&format!("{MANIFEST}styles = [\"s.fsty\"]\n")).unwrap();
    world.set_source("main.fol", "Text.\n").unwrap();
    let sheet = "slide-layout \"L\" { align-areas: center; body: area(5%, 5%, 40%, 90%); }\n\
                 p { align-areas: center; }\n";
    world.set_source("s.fsty", sheet).unwrap();
    let at = sheet.find("align-areas").unwrap() + 2;
    let found = hover::hover(&world, "s.fsty", at).unwrap();
    assert_eq!(&sheet[found.range.clone()], "align-areas");
    assert!(
        found
            .text
            .starts_with("`align-areas`: `auto`, `start`, `center`, `end`"),
        "{}",
        found.text
    );
    // It is no property of a rule.
    let at = sheet.rfind("align-areas").unwrap() + 2;
    assert!(hover::hover(&world, "s.fsty", at).is_none());
}
