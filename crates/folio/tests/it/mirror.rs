//! The accessible mirror of a build's pages (`folio::mirror`, SPEC §12.4,
//! #164), on the acceptance exam and a small document: what a screen
//! reader reads of each page, in order, with headings, list items,
//! formulas and figures read as such and each node's place in source.

use std::path::{Path, PathBuf};

use folio::loader::Loader;
use folio::mirror::{self, MirrorRole};
use folio::{Name, Target, World};

fn corpus(name: &str) -> World {
    let dir: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus")
        .join(name);
    let mut loader = Loader::new(&dir).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    world.load_fonts(&dir, None).unwrap();
    world
}

fn mirror_of(world: &World, variant: Option<&Name>) -> mirror::Mirror {
    let pages = folio::pages(world, Target::Pdf, variant).unwrap().unwrap();
    let fragments: Vec<_> = pages.pages.iter().map(|p| &p.fragment).collect();
    mirror::mirror(world, Target::Pdf, variant, None, &fragments).unwrap()
}

fn find<'a>(page: &'a [mirror::MirrorNode], text: &str) -> &'a mirror::MirrorNode {
    page.iter()
        .find(|n| n.text.contains(text))
        .unwrap_or_else(|| panic!("no node reads {text:?}: {page:#?}"))
}

#[test]
fn the_exam_reads_page_by_page() {
    let world = corpus("acceptance");
    let exam = Name::new("exam").unwrap();
    let m = mirror_of(&world, Some(&exam));
    let pages = folio::pages(&world, Target::Pdf, Some(&exam))
        .unwrap()
        .unwrap();
    assert_eq!(m.pages.len(), pages.pages.len());

    // Page 1: the title first, then the instructions, the rules as list
    // items with their bullets, an inline quantity by its reading, and
    // text a template writes as text of no node.
    let one = &m.pages[0];
    assert_eq!(one[0].role, MirrorRole::Title);
    assert_eq!(one[0].text, "Physics: Paper 1");
    let rule = find(one, "Use black ink");
    assert_eq!(rule.role, MirrorRole::ListItem(1));
    let (path, range) = rule.place.clone().unwrap();
    assert_eq!(path, "main.fol");
    let source = world.source("main.fol").unwrap().text().to_owned();
    assert!(source[range].contains("Use black ink"));
    assert!(find(one, "A cyclist rides").text.contains("4.0 m s^(−1)"));
    // A question's number and a part's letter start the paragraph beside
    // them.
    assert!(find(one, "A cyclist rides").text.starts_with("1 A cyclist"));
    assert!(
        find(one, "Calculate her speed")
            .text
            .starts_with("(a) Calculate")
    );
    let total = find(one, "Total for this paper");
    assert!(
        total.text.contains("Total for this paper: 50 marks"),
        "{:?}",
        total.text
    );
    assert_eq!(find(one, "(Total for Question 1").role, MirrorRole::Text);
    // The title is read once, on its page only.
    assert!(
        m.pages[1..]
            .iter()
            .flatten()
            .all(|n| n.role != MirrorRole::Title)
    );

    // A figure by its alt text, before its caption; display formulas by
    // their readings, each once.
    let all: Vec<_> = m.pages.iter().flatten().collect();
    let figure = all
        .iter()
        .position(|n| n.role == MirrorRole::Figure && n.text.starts_with("A sledge"))
        .unwrap();
    assert_eq!(all[figure + 1].role, MirrorRole::Caption);
    assert!(all[figure + 1].text.starts_with("Figure\u{a0}1"));
    let heading = all.iter().find(|n| n.text == "Data and formulae").unwrap();
    assert_eq!(heading.role, MirrorRole::Heading(1));
    let formula = all
        .iter()
        .find(|n| n.text.starts_with("vec(F) = m vec(a)"))
        .unwrap();
    assert_eq!(formula.role, MirrorRole::Formula);
    let data = all
        .iter()
        .find(|n| n.text.starts_with("Data. The acceleration"))
        .unwrap();
    assert_eq!(data.text.matches("g = 9.81").count(), 1, "{:?}", data.text);
}

#[test]
fn headings_and_lists_read_with_their_levels() {
    let mut world =
        World::new("[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n")
            .unwrap();
    world
        .set_source(
            "main.fol",
            "= Forces\n\n== Weight\n\nThe weight is\n$W = m g$.\n\n- One\n  - Inner\n- Two\n",
        )
        .unwrap();
    let m = mirror_of(&world, None);
    let page = &m.pages[0];
    let roles: Vec<_> = page.iter().map(|n| (n.role, n.text.as_str())).collect();
    assert_eq!(roles[0], (MirrorRole::Heading(1), "Forces"));
    assert_eq!(roles[1], (MirrorRole::Heading(2), "Weight"));
    // Lines join with a space, and the formula reads in its sentence.
    assert_eq!(roles[2], (MirrorRole::Paragraph, "The weight is W = m g."));
    assert_eq!(find(page, "One").role, MirrorRole::ListItem(1));
    assert_eq!(find(page, "Inner").role, MirrorRole::ListItem(2));
    assert_eq!(find(page, "Two").role, MirrorRole::ListItem(1));
    let json = m.page_json(0);
    assert_eq!(json[0]["role"], "heading");
    assert_eq!(json[0]["level"], 1);
    assert_eq!(json[0]["place"]["path"], "main.fol");
    assert!(m.page_json(9).is_null());
}

#[test]
fn text_after_a_formula_that_starts_a_line_follows_it() {
    let mut world =
        World::new("[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n")
            .unwrap();
    world
        .set_source("main.fol", "The force is \\\n($F$) on the cart.\n")
        .unwrap();
    let m = mirror_of(&world, None);
    assert_eq!(m.pages[0][0].text, "The force is (F) on the cart.");
}
