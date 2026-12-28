//! The warning at text outside every slide that no build of the project
//! shows (SPEC §11.3, D-1014-5).

use folio::{Name, Target, World};

const DECK: &str = "Before.\n\n#slide[One]\n\nAfter one.\n\n= Section\n\nOpening.\n\n#slide[Two]\n";

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\n\n\
                        [variants.slides]\ntargets = [\"pdf\", \"pptx\", \"live\"]\n";

/// A deck `slides` for PDF, PowerPoint and the live target, and the
/// variants of `more`.
fn world(more: &str, files: &[(&str, &str)]) -> World {
    let manifest = format!("{MANIFEST}{more}");
    let mut world = World::new(&manifest).unwrap();
    for (path, text) in files {
        world.set_source(path, text).unwrap();
    }
    world
}

/// The warnings of a build of `slides`: the text each is at, and its
/// message.
fn warnings(world: &World, target: Target) -> Vec<(String, String)> {
    let name = Name::new("slides").unwrap();
    let checked = folio::check(world, target, Some(&name)).unwrap();
    let snapshot = world.snapshot();
    checked
        .diagnostics
        .iter()
        .filter(|d| d.code.as_ref().is_some_and(|c| c == "off-slides"))
        .map(|d| {
            let place = folio::diag::resolve(&snapshot, d).location.unwrap();
            (
                format!("{}:{}", place.start.line, place.start.column),
                d.message.to_string(),
            )
        })
        .collect()
}

#[test]
fn text_no_build_shows_is_warned_of_once() {
    let w = world("", &[("main.fol", DECK)]);
    for target in [Target::Pdf, Target::Pptx, Target::Live] {
        let found = warnings(&w, target);
        assert_eq!(
            found,
            [(
                "1:1".to_owned(),
                "this stands outside every slide, and no build of the project shows it, nor 2 \
                 more blocks"
                    .to_owned()
            )],
            "{target:?}"
        );
    }
}

#[test]
fn a_deck_with_nothing_beside_its_slides_is_not_warned_of() {
    let text = "= Section\n\n#slide[One]\n\n#slide[Two]\n";
    let w = world("", &[("main.fol", text)]);
    assert_eq!(warnings(&w, Target::Pdf), []);
}

#[test]
fn a_handout_or_a_paper_shows_it() {
    let more = "[variants.paper]\ntargets = [\"pdf\"]\nstyles = [\"paper.fsty\"]\n";
    for style in [
        "doc { presentation: handout; }\n",
        // Without its slides, the document is one of pages.
        "slide { display: none; }\n",
    ] {
        let w = world(more, &[("main.fol", DECK), ("paper.fsty", style)]);
        assert_eq!(warnings(&w, Target::Pdf), [], "{style}");
    }
    // What the handout leaves out is shown nowhere.
    // What the handout leaves out is shown nowhere, whichever way it does.
    let text = "#slide[One]\n\nKept.\n\n#figure(class: \"x\")[Lost.]\n";
    for hides in [
        "display: none",
        "display: hidden",
        "display: space",
        "visibility: hidden",
    ] {
        let style = format!("doc {{ presentation: handout; }}\n.x {{ {hides}; }}\n");
        let w = world(more, &[("main.fol", text), ("paper.fsty", &style)]);
        let found = warnings(&w, Target::Pdf);
        assert_eq!(found.len(), 1, "{hides}: {found:?}");
        assert_eq!(found[0].0, "5:2");
    }
}

/// Whether the text is shown depends on the other variants' files, so a
/// watcher of the deck alone follows them.
#[test]
fn the_other_variants_files_are_read() {
    let more = "[variants.paper]\ntargets = [\"pdf\"]\nstyles = [\"paper.fsty\"]\n";
    let w = world(more, &[("main.fol", DECK), ("paper.fsty", "")]);
    let name = Name::new("slides").unwrap();
    let checked = folio::check(&w, Target::Pdf, Some(&name)).unwrap();
    assert!(
        checked
            .files
            .iter()
            .any(|f| f.path.as_str() == "paper.fsty"),
        "{:?}",
        checked.files
    );
}

/// What cannot stand outside a slide has its own error, and no advice about
/// a handout beside it.
#[test]
fn an_error_is_not_warned_of_too() {
    let w = world("", &[("main.fol", "#slide[One]\n\n#speaker[Note.]\n")]);
    assert_eq!(warnings(&w, Target::Pdf), []);
}

/// The author does not expect to see what the deck hides. A live build
/// keeps what `visibility: hidden` hides, as a state may show it.
#[test]
fn hidden_text_is_not_warned_of() {
    let text = "#slide[One]\n\n#figure[Hidden.]\n";
    let manifest = MANIFEST.replace(
        "lang = \"en\"\n",
        "lang = \"en\"\nstyles = [\"main.fsty\"]\n",
    );
    for hides in ["visibility: hidden", "display: hidden", "display: space"] {
        let style = format!("figure {{ {hides}; }}\n");
        let mut w = world("", &[("main.fol", text), ("main.fsty", &style)]);
        w.set_manifest(&manifest).unwrap();
        for target in [Target::Pdf, Target::Live] {
            assert_eq!(warnings(&w, target), [], "{hides} {target:?}");
        }
    }
}
