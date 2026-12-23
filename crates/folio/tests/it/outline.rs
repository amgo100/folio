//! The outline of a build for the navigator (SPEC §12.4, #1568): sections,
//! slides, questions and their parts, with numbers, titles and where each
//! starts on the pages.

use std::path::{Path, PathBuf};

use folio::handles::Handles;
use folio::loader::Loader;
use folio::outline::{EntryKind, OutlineEntry, outline};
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

fn entries(world: &World, target: Target, variant: Option<&Name>) -> (Vec<OutlineEntry>, Handles) {
    let document = folio::document(world, variant).unwrap().unwrap();
    let pages = folio::pages(world, target, variant).unwrap().unwrap();
    let fragments: Vec<_> = pages.pages.iter().map(|p| &p.fragment).collect();
    let handles = Handles::new(&document, &fragments);
    let out = outline(world, target, variant, None, &document, &handles).unwrap();
    (out, handles)
}

fn brief(entries: &[OutlineEntry]) -> Vec<String> {
    entries
        .iter()
        .map(|e| {
            format!(
                "{}{:?} {} {} | {}",
                "  ".repeat(e.depth),
                e.kind,
                e.name,
                e.number.as_deref().unwrap_or("-"),
                e.title
            )
        })
        .collect()
}

#[test]
fn a_paper_lists_its_questions_and_their_parts() {
    let world = corpus("acceptance");
    let exam = Name::new("exam").unwrap();
    let (entries, handles) = entries(&world, Target::Pdf, Some(&exam));
    let lines = brief(&entries);
    assert_eq!(
        lines
            .iter()
            .filter(|l| l.starts_with("Item exam.question"))
            .count(),
        7
    );
    assert_eq!(
        &lines[..6],
        [
            "Item exam.question 1 | A cyclist rides along a straight, level road. She passes a marker post at 4.0 m…",
            "  Item exam.part (a) | Calculate her speed at the end of the acceleration.",
            "  Item exam.part (b) | Show that she travels about 38 m while she accelerates.",
            "  Item exam.part (c) | The combined mass of the cyclist and her bicycle is 85 kg. Newton’s second law…",
            "    Item exam.part (i) | Explain why the law is written in terms of vectors.",
            "    Item exam.part (ii) | Calculate the resultant force on the cyclist while she accelerates.",
        ]
    );
    assert_eq!(
        &lines[lines.len() - 5..],
        [
            "Section section - | Data and formulae",
            "  Section section - | Uniformly accelerated motion",
            "  Section section - | Forces and work",
            "  Section section - | Electricity",
            "  Section section - | Waves",
        ]
    );
    // Each entry names its element among the pages' handles, and where it
    // starts, in document order.
    let mut last = (0, f64::MIN);
    for entry in &entries {
        assert_eq!(handles.name(entry.element), entry.name);
        assert_eq!(handles.parent(entry.element), entry.parent);
        let at = entry.at.expect("every entry is on a page");
        assert!(
            at.page > last.0 || at.page == last.0 && at.y >= last.1,
            "{entry:?}"
        );
        last = (at.page, at.y);
    }
    // A part's parent is its question's element.
    assert_eq!(entries[1].parent, Some(entries[0].element));
}

#[test]
fn a_deck_lists_its_sections_and_slides() {
    let world = corpus("lesson");
    let slides = Name::new("slides").unwrap();
    let (entries, _) = entries(&world, Target::Pdf, Some(&slides));
    let lines = brief(&entries);
    assert_eq!(
        &lines[..5],
        [
            "Slide slide - | Projectile motion",
            "Section section - | Getting started",
            "  Slide slide - | Starter",
            "  Slide slide - | Learning objectives",
            "Section section - | The theory",
        ]
    );
    assert_eq!(
        entries
            .iter()
            .filter(|e| e.kind == EntryKind::Slide)
            .count(),
        20
    );
    assert_eq!(
        entries
            .iter()
            .filter(|e| e.kind == EntryKind::Section)
            .count(),
        4
    );
}

#[test]
fn headings_nest_by_level_with_their_numbers() {
    let mut world = World::new(
        "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\nstyles = [\"s.fsty\"]\n",
    )
    .unwrap();
    world
        .set_source("s.fsty", "heading { numbering: \"1.1\"; }\n")
        .unwrap();
    world
        .set_source(
            "main.fol",
            "= Forces\n\nText.\n\n== Weight\n\nMore.\n\n= Energy\n\nEnd.\n",
        )
        .unwrap();
    let (entries, _) = entries(&world, Target::Pdf, None);
    assert_eq!(
        brief(&entries),
        [
            "Section section 1 | Forces",
            "  Section section 1.1 | Weight",
            "Section section 2 | Energy",
        ]
    );
}

#[test]
fn a_version_of_a_shuffled_paper_has_its_own_order_and_numbers() {
    let world = corpus("versions");
    let exam = Name::new("exam").unwrap();
    let titles = |version: &str| {
        let version = Name::new(version).unwrap();
        let document = folio::document_versioned(&world, Some(&exam), Some(&version))
            .unwrap()
            .unwrap();
        let pages = folio::pages_versioned(&world, Target::Pdf, Some(&exam), Some(&version))
            .unwrap()
            .unwrap();
        let fragments: Vec<_> = pages.pages.iter().map(|p| &p.fragment).collect();
        let handles = Handles::new(&document, &fragments);
        let out = outline(
            &world,
            Target::Pdf,
            Some(&exam),
            Some(&version),
            &document,
            &handles,
        )
        .unwrap();
        brief(&out)
    };
    let (a, b) = (titles("A"), titles("B"));
    assert_ne!(a, b, "each version has its own order");
    for out in [&a, &b] {
        assert!(out.len() >= 4, "{out:#?}");
        assert!(
            out.iter().all(|line| !line.contains(" - |")),
            "every heading numbered: {out:#?}"
        );
    }
}

#[test]
fn a_title_never_shows_what_the_build_leaves_out() {
    let manifest = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\n\
                    [variants.exam]\ntargets = [\"pdf\"]\n\n[variants.markscheme]\ntargets = [\"pdf\"]\n";
    let mut world = World::builder().build(manifest, None).unwrap();
    world
        .set_source(
            "main.fol",
            "= #in-variant(\"markscheme\")[Marking notes] Forces\n\nText.\n\n\
             #in-variant(\"markscheme\")[\n= Answers\n\nAll of them.\n]\n",
        )
        .unwrap();
    let exam = Name::new("exam").unwrap();
    let (out, _) = entries(&world, Target::Pdf, Some(&exam));
    assert_eq!(brief(&out).len(), 1, "{out:#?}");
    assert!(!out[0].title.contains("Marking"), "{:?}", out[0].title);
    let markscheme = Name::new("markscheme").unwrap();
    let (out, _) = entries(&world, Target::Pdf, Some(&markscheme));
    assert!(out[0].title.contains("Marking notes"), "{:?}", out[0].title);
    assert_eq!(
        out.len(),
        2,
        "the mark scheme's own section is listed there only: {out:#?}"
    );
}

/// A title's quotation marks are those its heading shows on the page, after
/// a formula too (D-1853-1).
#[test]
fn a_title_quotes_a_formula_as_its_heading_does() {
    let source = "On \"the $x$\" and '$y$'";
    for (lang, source, title) in [
        ("en", source, "On “the x” and ‘y’"),
        ("pl", source, "On „the x” and ‚y’"),
        ("en", "Of $x$ #h(1em) \"law\"", "Of x “law”"),
    ] {
        let mut world = World::new(&format!(
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n\
             lang = \"{lang}\"\n"
        ))
        .unwrap();
        world
            .set_source("main.fol", &format!("= {source}\n\nText.\n"))
            .unwrap();
        let (entries, _) = entries(&world, Target::Pdf, None);
        assert_eq!(entries[0].title, title);
    }
}
