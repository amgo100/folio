//! Citations and bibliographies (SPEC §4.5): `#cite(<key>)` and
//! `#bibliography(..)`, set by hayagriva in the style `citation-style`
//! names, in the document's language, over the variant's own tree.

use folio::{Name, Resolution, Severity, Target, World};

const BIB: &str = r#"
@book{newton,
  author = {Newton, Isaac},
  title = {Philosophiae Naturalis Principia Mathematica},
  year = {1687},
  publisher = {Royal Society},
}

@article{einstein,
  author = {Einstein, Albert},
  title = {Zur Elektrodynamik bewegter K{\"o}rper},
  journal = {Annalen der Physik},
  year = {1905},
  volume = {17},
  pages = {891--921},
}

@book{feynman,
  author = {Feynman, Richard P. and Leighton, Robert B. and Sands, Matthew},
  title = {The Feynman Lectures on Physics},
  year = {1964},
  publisher = {Addison-Wesley},
}
"#;

const JSON: &str = r#"[
  {"id": "maxwell", "type": "article-journal",
   "title": "A Dynamical Theory of the Electromagnetic Field",
   "author": [{"family": "Maxwell", "given": "James Clerk"}],
   "container-title": "Philosophical Transactions of the Royal Society of London",
   "issued": {"date-parts": [[1865]]}}
]"#;

fn manifest(lang: &str) -> String {
    format!(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
         lang = \"{lang}\"\nstyles = [\"styles/main.fsty\"]\n\n\
         [components]\ncitations = {{}}\n\n\
         [variants.exam]\ntargets = [\"pdf\"]\n\n\
         [variants.markscheme]\ntargets = [\"pdf\"]\n"
    )
}

const STYLE: &str = ".scheme-only { display: none; }\n\
                     @variant markscheme { .scheme-only { display: auto; } }\n";

fn world_with(lang: &str, style: &str, text: &str) -> World {
    let mut world = World::builder().build(&manifest(lang), None).unwrap();
    world.set_source("styles/main.fsty", style).unwrap();
    world.set_file("refs.bib", BIB.as_bytes().to_vec()).unwrap();
    world
        .set_file("more.json", JSON.as_bytes().to_vec())
        .unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

fn world(text: &str) -> World {
    world_with("en", STYLE, text)
}

fn name(variant: &str) -> Name {
    Name::new(variant).unwrap()
}

fn resolution(world: &World, variant: &str) -> Resolution {
    folio::resolve(world, Target::Pdf, Some(&name(variant)))
        .unwrap()
        .unwrap()
}

/// Each citation's text, in document order.
fn citations(world: &World, variant: &str) -> Vec<String> {
    resolution(world, variant)
        .reference_texts
        .iter()
        .map(|(_, text)| text.to_string())
        .collect()
}

/// The key of the entry a bibliography's text sets, by its author.
fn key_of(text: &str) -> String {
    ["newton", "einstein", "feynman", "maxwell"]
        .into_iter()
        .find(|key| text.to_lowercase().contains(key))
        .unwrap_or("?")
        .into()
}

/// The keys and texts of the first bibliography's entries.
fn entries(world: &World, variant: &str) -> Vec<(String, String)> {
    resolution(world, variant)
        .reference_lists
        .first()
        .map(|(_, entries)| entries.iter().map(|e| (key_of(e), e.to_string())).collect())
        .unwrap_or_default()
}

fn paragraphs(world: &World, variant: &str) -> Vec<String> {
    folio::text(world, Target::Pdf, Some(&name(variant)))
        .unwrap()
        .unwrap()
        .paragraphs
        .iter()
        .map(|p| p.shaped.text().replace('\u{a0}', " "))
        .collect()
}

fn diagnostics(world: &World, variant: &str) -> Vec<(Severity, String)> {
    folio::compile(world, Target::Pdf, Some(&name(variant)))
        .unwrap()
        .diagnostics
        .iter()
        .map(|d| (d.severity, d.message.to_string()))
        .collect()
}

const CITING: &str = "\
Gravity #cite(<newton>) and relativity #cite(<einstein>), again #cite(<newton>).

#bibliography(\"refs.bib\")
";

/// IEEE, the default: numbers in citation order, and a list of what is
/// cited, without the entry nobody cites.
#[test]
fn ieee_numbers_citations_in_order() {
    let world = world(CITING);
    assert_eq!(citations(&world, "exam"), ["[1]", "[2]", "[1]"]);
    let list = entries(&world, "exam");
    let keys: Vec<&str> = list.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["newton", "einstein"]);
    assert!(list[0].1.starts_with("[1] I. Newton"), "{}", list[0].1);
    assert!(list[1].1.contains("Annalen der Physik"), "{}", list[1].1);
    let text = paragraphs(&world, "exam");
    assert!(
        text[0].contains("Gravity [1] and relativity [2], again [1]."),
        "{text:?}"
    );
    assert!(text[1].starts_with("[1] I. Newton"), "{text:?}");
    assert!(
        diagnostics(&world, "exam").is_empty(),
        "{:?}",
        diagnostics(&world, "exam")
    );
}

/// Another style of the archive, through `citation-style` on `doc`.
#[test]
fn apa_sets_author_and_year() {
    let world = world_with(
        "en",
        &format!("{STYLE}doc {{ citation-style: \"apa\"; }}\n"),
        CITING,
    );
    let cites = citations(&world, "exam");
    assert_eq!(cites[0], "(Newton, 1687)");
    assert_eq!(cites[1], "(Einstein, 1905)");
    let list = entries(&world, "exam");
    // APA sorts by author.
    assert_eq!(list[0].0, "einstein");
    assert!(
        list[0].1.starts_with("Einstein, A. (1905)."),
        "{}",
        list[0].1
    );
    assert!(diagnostics(&world, "exam").is_empty());
}

/// SPEC §6.4: a citation a variant hides is not in that variant's
/// bibliography, and the numbers follow what it shows.
#[test]
fn hidden_citations_leave_the_bibliography() {
    let text = "\
Gravity #cite(<newton>).

#in-variant(\"markscheme\")[Compare #cite(<feynman>).]

Relativity #cite(<einstein>).

#bibliography(\"refs.bib\")
";
    let world = world(text);
    let keys = |variant| -> Vec<String> {
        entries(&world, variant)
            .into_iter()
            .map(|(k, _)| k)
            .collect()
    };
    assert_eq!(keys("exam"), ["newton", "einstein"]);
    assert_eq!(keys("markscheme"), ["newton", "feynman", "einstein"]);
    assert_eq!(citations(&world, "exam")[1], "[2]");
    assert_eq!(citations(&world, "markscheme")[2], "[3]");
}

/// The locale follows the document's language.
#[test]
fn polish_documents_get_polish_terms() {
    let text = "Wykłady #cite(<feynman>).\n\n#bibliography(\"refs.bib\")\n";
    let world = world_with(
        "pl",
        &format!("{STYLE}doc {{ citation-style: \"apa\"; }}\n"),
        text,
    );
    // Polish APA writes "i" between the last two authors, not "&".
    let cite = &citations(&world, "exam")[0];
    assert_eq!(cite, "(Feynman i in., 1964)");
}

/// CSL-JSON files are read too, and `read(.., format: "bib")` lists the
/// entries to scripts.
#[test]
fn csl_json_and_bib_function() {
    let text = "\
#let entries = read(\"more.json\", format: \"csl-json\")
#for e in entries [#e.key: #e.title (#e.year) by #e.authors.at(0).]

Maxwell #cite(<maxwell>).

#bibliography(\"more.json\")

#let books = read(\"refs.bib\", format: \"bib\").filter(e => e.type == \"book\")
#books.len() books.
";
    let world = world(text);
    assert_eq!(citations(&world, "exam")[0], "[1]");
    let text = paragraphs(&world, "exam");
    assert!(
        text[0].contains(
            "maxwell: A Dynamical Theory of the Electromagnetic Field (1865) by James Clerk Maxwell."
        ),
        "{text:?}"
    );
    assert!(text.iter().any(|p| p.contains("2 books.")), "{text:?}");
    assert!(
        diagnostics(&world, "exam").is_empty(),
        "{:?}",
        diagnostics(&world, "exam")
    );
}

/// An unknown key shows `??` with a warning that suggests a close key.
#[test]
fn unknown_keys_warn() {
    let world = world("See #cite(<newtn>).\n\n#bibliography(\"refs.bib\")\n");
    assert_eq!(citations(&world, "exam")[0], "??");
    let diags = diagnostics(&world, "exam");
    assert!(
        diags
            .iter()
            .any(|(s, m)| *s == Severity::Warning
                && m == "no bibliography entry has the key `newtn`"),
        "{diags:?}"
    );
}

/// Citing with no bibliography warns once.
#[test]
fn citations_need_a_bibliography() {
    let world = world("See #cite(<newton>) and #cite(<einstein>).\n");
    assert_eq!(citations(&world, "exam")[0], "??");
    let diags = diagnostics(&world, "exam");
    let count = diags
        .iter()
        .filter(|(_, m)| m.contains("has no bibliography"))
        .count();
    assert_eq!(count, 1, "{diags:?}");
}

/// A missing file is an evaluation error; an invalid one, an error at the
/// bibliography; mixing formats, an error.
#[test]
fn bad_files_are_errors() {
    let mut world = world("See #cite(<newton>).\n\n#bibliography(\"none.bib\")\n");
    let diags = diagnostics(&world, "exam");
    assert!(
        diags
            .iter()
            .any(|(s, m)| *s == Severity::Error && m.contains("`none.bib` not found")),
        "{diags:?}"
    );

    world
        .set_file("bad.bib", b"@book{x, title = {".to_vec())
        .unwrap();
    world
        .set_source(
            "main.fol",
            "See #cite(<x>).\n\n#bibliography(\"bad.bib\")\n",
        )
        .unwrap();
    let diags = diagnostics(&world, "exam");
    assert!(
        diags.iter().any(|(s, m)| *s == Severity::Error
            && m.starts_with("cannot read `bad.bib`: invalid BibTeX")),
        "{diags:?}"
    );

    world
        .set_source(
            "main.fol",
            "See #cite(<newton>).\n\n#bibliography((\"refs.bib\", \"more.json\"))\n",
        )
        .unwrap();
    let diags = diagnostics(&world, "exam");
    assert!(
        diags.iter().any(|(s, m)| *s == Severity::Error
            && m == "`more.json` is CSL-JSON, but the document's bibliography is BibTeX"),
        "{diags:?}"
    );
}

/// An unknown style warns, suggests a close name, and falls back to IEEE.
#[test]
fn unknown_styles_fall_back() {
    let world = world_with(
        "en",
        &format!("{STYLE}doc {{ citation-style: \"iee\"; }}\n"),
        CITING,
    );
    assert_eq!(citations(&world, "exam")[0], "[1]");
    let diags = diagnostics(&world, "exam");
    assert!(
        diags
            .iter()
            .any(|(_, m)| m == "unknown citation style `iee`, so `ieee` is used"),
        "{diags:?}"
    );
}

/// D-61-2: `@key` stays a label reference, so a citation key written so
/// is a reference that names nothing.
#[test]
fn at_keys_are_references() {
    let world = world("See @newton.\n\n#bibliography(\"refs.bib\")\n");
    let diags = diagnostics(&world, "exam");
    assert!(
        diags
            .iter()
            .any(|(_, m)| m.contains("no element has the label `<newton>`")),
        "{diags:?}"
    );
    assert!(entries(&world, "exam").is_empty());
}

/// A citation in a heading or caption keeps its text in an outline or
/// figure list.
#[test]
fn query_titles_show_citations() {
    let text = "\
#outline(heading)

= Laws of motion #cite(<newton>)

#bibliography(\"refs.bib\")
";
    let world = world(text);
    let resolution = resolution(&world, "exam");
    let folio::QueryResult::List(entries) = &resolution.queries[0].result else {
        panic!("an outline lists");
    };
    assert_eq!(entries[0].title_text(), "Laws of motion [1]");
}

/// A file that cannot be read is one error, not a warning for each
/// citation as well.
#[test]
fn a_broken_file_does_not_also_warn_per_citation() {
    let mut world = world("");
    world
        .set_file("bad.bib", b"@book{x, title = {".to_vec())
        .unwrap();
    world
        .set_source(
            "main.fol",
            "See #cite(<x>) and #cite(<y>).\n\n#bibliography(\"bad.bib\")\n",
        )
        .unwrap();
    let diags = diagnostics(&world, "exam");
    assert_eq!(diags.len(), 1, "{diags:?}");
}

/// SPEC §6.3: a citation in answer space is measured with the text it
/// would have, and is in no bibliography.
#[test]
fn measured_citations_have_text_but_no_entry() {
    let text = "\
Newton #cite(<newton>).

#figure(class: \"answer\")[Cite #cite(<feynman>) and #cite(<newton>).]

#bibliography(\"refs.bib\")
";
    let world = world_with(
        "en",
        &format!("{STYLE}figure.answer {{ display: space; }}\n"),
        text,
    );
    assert_eq!(citations(&world, "exam"), ["[1]", "[1]", "[1]"]);
    let keys: Vec<String> = entries(&world, "exam")
        .into_iter()
        .map(|(k, _)| k)
        .collect();
    assert_eq!(keys, ["newton"]);
    assert!(
        diagnostics(&world, "exam").is_empty(),
        "{:?}",
        diagnostics(&world, "exam")
    );
}

/// D-1586-1: citations are a component, which a project that cites
/// declares; one that does not is told to.
#[test]
fn a_project_that_does_not_declare_citations_is_told_to() {
    let manifest = manifest("en").replace("[components]\ncitations = {}\n\n", "");
    let mut world = World::builder().build(&manifest, None).unwrap();
    world.set_source("styles/main.fsty", STYLE).unwrap();
    world.set_file("refs.bib", BIB.as_bytes().to_vec()).unwrap();
    world.set_source("main.fol", CITING).unwrap();
    let codes: Vec<String> = folio::compile(&world, Target::Pdf, Some(&name("exam")))
        .unwrap()
        .diagnostics
        .iter()
        .filter_map(|d| d.code.as_ref().map(ToString::to_string))
        .collect();
    assert!(
        codes.iter().any(|c| c == "component-undeclared"),
        "{codes:?}"
    );
}
