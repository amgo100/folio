//! Editability classes (SPEC §12.4, #142): literal, instance and generated
//! content on laid-out pages, and edits of generated content refused with
//! the place *Edit source* jumps to.

use folio::editable::{Class, Classifier, Editable};
use folio::{Fragment, FragmentItem, Target, World, span_map};

const MANIFEST: &str =
    "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";

const LIB: &str = "#let shout(x) = [Loud #x end]\n#let note = [Imported]\n";
const PART: &str = "Included words.\n";
const DATA: &str = r#"{"title": "Waves", "rows": ["Alpha", "Beta"]}"#;
const MAIN: &str = "#import \"lib.fol\": shout, note\n\
                    #let d = json(\"d.json\")\n\
                    #let s = \"Strung\"\n\
                    Plain words.\n\n\
                    #for w in (\"Looped\", \"Twice\") [#w and Kept ]\n\n\
                    #shout[Inner]\n\n\
                    #s and #d.title\n\n\
                    #for r in d.rows [#r ]\n\n\
                    #note\n\n\
                    #include \"part.fol\"\n\n\
                    #heading[Called]\n";

fn world() -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_file("d.json", DATA.as_bytes().to_vec()).unwrap();
    world.set_source("lib.fol", LIB).unwrap();
    world.set_source("part.fol", PART).unwrap();
    world.set_source("main.fol", MAIN).unwrap();
    world
}

/// The bytes of `needle` in `text`, which holds it once.
fn at(text: &str, needle: &str) -> std::ops::Range<usize> {
    assert_eq!(text.matches(needle).count(), 1, "{needle:?} once");
    let start = text.find(needle).unwrap();
    start..start + needle.len()
}

struct Fixture {
    world: World,
    pages: Vec<Fragment>,
}

impl Fixture {
    fn new() -> Self {
        let world = world();
        let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
        let pages = pages.pages.iter().map(|p| p.fragment.clone()).collect();
        Self { world, pages }
    }

    /// The class of the first glyph of the first place the pages show
    /// `word`.
    fn word(&self, word: &str) -> Editable {
        let classifier = Classifier::new(&self.world);
        for page in &self.pages {
            let glyphs = span_map::glyphs(page);
            let text: String = glyphs.iter().map(|g| g.text()).collect();
            if let Some(start) = text.find(word) {
                let mut seen = 0;
                for glyph in &glyphs {
                    if seen == start {
                        return classifier.glyph(glyph.glyph).expect("classified");
                    }
                    seen += glyph.text().len();
                }
            }
        }
        panic!("{word:?} is not on the pages");
    }
}

#[test]
fn text_written_in_place_is_literal() {
    let fixture = Fixture::new();
    for (word, path, text) in [
        ("Plain", "main.fol", MAIN),
        ("Inner", "main.fol", MAIN),
        ("Called", "main.fol", MAIN),
        ("Included", "part.fol", PART),
    ] {
        let editable = fixture.word(word);
        assert_eq!(editable.class, Class::Literal, "{word}: {editable:?}");
        let place = editable.edit_text().unwrap();
        assert_eq!(place.path, path);
        let start = at(text, word).start;
        assert_eq!(
            place.bytes,
            start..start + 1,
            "{word}: the glyph's own byte"
        );
    }
}

#[test]
fn text_in_a_function_body_is_an_instance_of_its_definition() {
    let fixture = Fixture::new();
    let loud = fixture.word("Loud");
    assert_eq!(loud.class, Class::Instance, "{loud:?}");
    let definition = loud.definition.clone().unwrap();
    assert_eq!(definition.path, "lib.fol");
    assert_eq!(definition.bytes, at(LIB, "let shout(x) = [Loud #x end]"));
    assert_eq!(loud.call, None);
    let refused = loud.edit_text().unwrap_err();
    assert_eq!(refused.class, Class::Instance);
    assert_eq!(refused.jump, definition);
}

#[test]
fn an_element_call_is_an_instance_with_its_call() {
    let fixture = Fixture::new();
    let classifier = Classifier::new(&fixture.world);
    let call = at(MAIN, "heading[Called]");
    let mut found = Vec::new();
    fn walk(fragment: &Fragment, out: &mut Vec<Fragment>) {
        out.push(fragment.clone());
        for (_, item) in &fragment.items {
            if let FragmentItem::Group(group) = item {
                walk(group, out);
            }
        }
    }
    for page in &fixture.pages {
        walk(page, &mut found);
    }
    let instance = found
        .iter()
        .filter_map(|fragment| classifier.fragment(fragment))
        .find(|editable| editable.call.as_ref().is_some_and(|c| c.bytes == call))
        .expect("the heading's box is the instance of its call");
    assert_eq!(instance.class, Class::Instance);
    assert_eq!(instance.jump.bytes, call);
    assert!(instance.edit_text().is_err());
}

#[test]
fn loops_imports_and_values_are_generated_with_a_jump_target() {
    let fixture = Fixture::new();
    let words_loop = at(MAIN, "for w in (\"Looped\", \"Twice\") [#w and Kept ]");
    let rows_loop = at(MAIN, "for r in d.rows [#r ]");
    for (word, path, jump) in [
        // A loop's items and the markup of its body: the loop.
        ("Looped", "main.fol", words_loop.clone()),
        ("Kept", "main.fol", words_loop),
        // Rows of a data file shown by a loop: the loop.
        ("Alpha", "main.fol", rows_loop),
        // A variable and a field of a data file: the expression.
        (
            "Strung",
            "main.fol",
            at(MAIN, "s and").start..at(MAIN, "s and").start + 1,
        ),
        ("Waves", "main.fol", at(MAIN, "d.title")),
        // Content defined in an imported file: its definition there.
        ("Imported", "lib.fol", at(LIB, "let note = [Imported]")),
    ] {
        let editable = fixture.word(word);
        assert_eq!(editable.class, Class::Generated, "{word}: {editable:?}");
        let refused = editable.edit_text().unwrap_err();
        assert_eq!(refused.class, Class::Generated);
        assert_eq!(refused.jump.path, path, "{word}");
        assert_eq!(refused.jump.bytes, jump, "{word}");
    }
}

#[test]
fn every_glyph_of_a_page_is_classified() {
    let fixture = Fixture::new();
    let classifier = Classifier::new(&fixture.world);
    for page in &fixture.pages {
        for glyph in span_map::glyphs(page) {
            if glyph.glyph.source.0 == folio::SourceRef::DETACHED {
                continue;
            }
            assert!(
                classifier.glyph(glyph.glyph).is_some(),
                "{:?} is not classified",
                glyph.text()
            );
        }
    }
}
