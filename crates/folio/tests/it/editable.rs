//! Editability classes (SPEC §12.4, #142): literal, instance and generated
//! content on laid-out pages, and edits of generated content refused with
//! the place *Edit source* jumps to.

use folio::editable::{Class, Classifier, Editable};
use folio::{Fragment, FragmentItem, Target, World, span_map};

const MANIFEST: &str =
    "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";

const LIB: &str = "#let shout(x) = [Loud #x end]\n#let note = [Imported]\n\
                   #let tag(x) = [#strong[Tag #x]]\n";
const PART: &str = "Included words.\n";
const DATA: &str = r#"{"title": "Waves", "rows": ["Alpha", "Beta"],
  "people": [{"name": "Ann"}, {"name": "Bob", "age": 7}],
  "groups": [{"members": ["Xa", "Xb"]}, {"members": ["Ya", "Yb"]}]}"#;
const TABLE: &str = "Cu,copper\r\nFe,\"iron, cast\"\r\nZn,zinc\r\n";
const SEMI: &str = "k;Ka,ba\nl;Lu;Mo\n";
const MAIN: &str = "#import \"lib.fol\": shout, note, tag\n\
                    #let metals = csv(\"t.csv\")\n\
                    #let semi = csv(\"s.csv\", delimiter: \";\")\n\
                    #let d = json(\"d.json\")\n\
                    #let s = \"Strung\"\n\
                    Plain words.\n\n\
                    #for w in (\"Looped\", \"Twice\") [#w and Kept ]\n\n\
                    #shout[Inner]\n\n\
                    #s and #d.title\n\n\
                    #for r in d.rows [#r ]\n\n\
                    #for p in d.people [#strong[#p.name] ]\n\n\
                    #for g in d.groups [#for m in g.members [#emph[#m] ]]\n\n\
                    #for row in metals [- #row.at(1)\n]\n\n\
                    #for r in semi [#for f in r [#emph[#f] ]]\n\n\
                    #tag[first] and #tag[second]\n\n\
                    #note\n\n\
                    #include \"part.fol\"\n\n\
                    #heading[Called]\n\n\
                    #list-of(heading)[Entry of #field(\"body\")]\n";

fn world() -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_file("d.json", DATA.as_bytes().to_vec()).unwrap();
    world.set_file("t.csv", TABLE.as_bytes().to_vec()).unwrap();
    world.set_file("s.csv", SEMI.as_bytes().to_vec()).unwrap();
    world.set_source("lib.fol", LIB).unwrap();
    world.set_source("part.fol", PART).unwrap();
    world.set_source("main.fol", MAIN).unwrap();
    // A file no build reads: its include does not make `lib.fol` content
    // of the document.
    world
        .set_source("draft.fol", "#include \"lib.fol\"\n")
        .unwrap();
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
    /// `word`, read with the instance its run names.
    fn word(&self, word: &str) -> Editable {
        self.nth(word, 0)
    }

    /// The class of the first glyph of the `n`-th place (from 0) the pages
    /// show `word`.
    fn nth(&self, word: &str, n: usize) -> Editable {
        let classifier = Classifier::new(&self.world, None).unwrap();
        let mut left = n;
        for page in &self.pages {
            let glyphs = span_map::glyphs(page);
            let text: String = glyphs.iter().map(|g| g.text()).collect();
            for (start, _) in text.match_indices(word) {
                if left > 0 {
                    left -= 1;
                    continue;
                }
                let mut seen = 0;
                for glyph in &glyphs {
                    if seen == start {
                        let placed = classifier.placed(glyph).expect("classified");
                        // Without the run, the class is the same.
                        let alone = classifier.glyph(glyph.glyph).unwrap();
                        assert_eq!(alone.class, placed.class);
                        return placed;
                    }
                    seen += glyph.text().len();
                }
            }
        }
        panic!("{word:?} is not on the pages {n} times");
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
    // The only call of `shout` the sources write is the one that shows it.
    let call = loud.call.clone().unwrap();
    assert_eq!(
        (call.path.as_str(), call.bytes.clone()),
        ("main.fol", at(MAIN, "shout[Inner]"))
    );
    let refused = loud.edit_text().unwrap_err();
    assert_eq!(refused.class, Class::Instance);
    assert_eq!(refused.jump, definition);
}

#[test]
fn an_element_call_is_an_instance_with_its_call() {
    let fixture = Fixture::new();
    let classifier = Classifier::new(&fixture.world, None).unwrap();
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
        // The body of a list, set for each element it lists: the list.
        (
            "Entry",
            "main.fol",
            at(MAIN, "list-of(heading)[Entry of #field(\"body\")]"),
        ),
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
    let classifier = Classifier::new(&fixture.world, None).unwrap();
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

#[test]
fn text_in_a_function_body_knows_the_call_that_shows_it() {
    let fixture = Fixture::new();
    for (n, call) in [(0, "tag[first]"), (1, "tag[second]")] {
        let tag = fixture.nth("Tag", n);
        assert_eq!(tag.class, Class::Instance, "{tag:?}");
        assert_eq!(tag.definition.as_ref().unwrap().path, "lib.fol");
        let site = tag
            .call
            .unwrap_or_else(|| panic!("the call of the {n}th Tag"));
        assert_eq!(site.path, "main.fol");
        assert_eq!(site.bytes, at(MAIN, call), "Tag {n}");
    }
}

#[test]
fn edit_source_on_a_data_loop_jumps_to_the_row() {
    let fixture = Fixture::new();
    for (word, path, row) in [
        // An element made in each iteration over a JSON array.
        ("Ann", "d.json", at(DATA, r#"{"name": "Ann"}"#)),
        ("Bob", "d.json", at(DATA, r#"{"name": "Bob", "age": 7}"#)),
        // Nested loops, the inner over a field of the outer's item.
        ("Xb", "d.json", at(DATA, r#""Xb""#)),
        ("Ya", "d.json", at(DATA, r#""Ya""#)),
        // List items made from the rows of a CSV file bound to a variable.
        ("copper", "t.csv", at(TABLE, "Cu,copper")),
        ("cast", "t.csv", at(TABLE, "Fe,\"iron, cast\"")),
        ("zinc", "t.csv", at(TABLE, "Zn,zinc")),
        // A field of a row, split on the delimiter the call gives.
        ("Ka,ba", "s.csv", at(SEMI, "Ka,ba")),
        ("Mo", "s.csv", at(SEMI, "Mo")),
    ] {
        let editable = fixture.word(word);
        assert_eq!(editable.class, Class::Generated, "{word}: {editable:?}");
        let refused = editable.edit_text().unwrap_err();
        assert_eq!(refused.jump.path, path, "{word}");
        assert_eq!(refused.jump.bytes, row, "{word}");
    }
}
