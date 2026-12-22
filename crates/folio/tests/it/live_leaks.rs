//! The leak check of live clients (SPEC §6.4, #138): what `folio present`
//! sends its windows (the display lists of every step, the frames of each
//! animation's table, the pages painted for dynamic elements, the speaker
//! notes and the accessible mirror) holds nothing the variant does not
//! show. The unit tests of `folio::leaks` send a window what another
//! variant shows, and check that it is caught.

use std::fs;
use std::path::{Path, PathBuf};

use folio::leaks::{LEAK, LEAK_TEXT, LEAK_UNSEARCHED};
use folio::loader::Loader;
use folio::{Diagnostic, Name, Target, World};

const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\n\
                        styles = [\"deck.fsty\"]\n\n\
                        [variants.lesson]\ntargets = [\"pdf\", \"live\"]\n\n\
                        [variants.answers]\ntargets = [\"pdf\", \"live\"]\n";

const STYLE: &str = "figure { placement: here; }\n\
                     figure.answer { display: none; }\n\
                     @variant answers { figure.answer { display: block; } }\n";

/// An answer of more than six words.
const ANSWER: &str = "The ball lands twenty two metres from the cliff";

/// A deck whose answer the lesson hides: in a figure, and as the label of
/// an animated drawing on the slide, inside the animation's group, which
/// every frame of its table draws again.
fn deck() -> World {
    let mut world = World::new(MANIFEST).unwrap();
    world.set_source("deck.fsty", STYLE).unwrap();
    world
        .set_source(
            "main.fol",
            &format!(
                "#doc(title: [Projectiles])\n\n\
                 #slide[\n= A projectile\n\n\
                 A ball is thrown from a cliff. Where does it land?\n\n\
                 #animate(from: 0s, to: 1s, duration: 2s, start: on-step(1), t => [\n\
                   #draw(unit: 1cm, alt: \"A ball in flight.\")[\n\
                     #shape(circle((3 * (t / 1s), 0), 0.2), class: \"ball\")\n\
                     #label((3 * (t / 1s), 0.5))[ball]\n\
                     #in-variant(\"answers\")[#label((0, -1))[{ANSWER} at the end]]\n\
                   ]\n\
                 ])\n\n\
                 #figure(class: \"answer\")[{ANSWER}.]\n\n\
                 #speaker[Ask where it lands before showing the answer.]\n]\n"
            ),
        )
        .unwrap();
    world
}

fn live_leaks(world: &World, variant: &str) -> Vec<Diagnostic> {
    let variant = Name::new(variant).unwrap();
    folio::check_leaks(world, Target::Live, Some(&variant), None)
        .unwrap()
        .to_vec()
}

#[test]
fn hidden_text_inside_an_animated_group_is_not_sent() {
    // The lesson's slide, the frames of its animation and its notes hold
    // nothing of the answer; the answers show it all.
    let world = deck();
    assert_eq!(live_leaks(&world, "lesson"), []);
    assert_eq!(live_leaks(&world, "answers"), []);
    // The animation moves, so its frames are among what is checked.
    let lesson = Name::new("lesson").unwrap();
    let mut presentation = folio::live::Presentation::new(&world, Some(&lesson))
        .unwrap()
        .unwrap();
    presentation.prepare_all(&world).unwrap();
    let dynamics = folio::live::Dynamics::new(&world, Some(&lesson), |i| {
        Ok(presentation.slide(i).cloned())
    })
    .unwrap();
    let animations = folio::live::Animations::new(&world, Some(&lesson), &dynamics, |i| {
        Ok(presentation.slide(i).cloned())
    })
    .unwrap();
    assert_eq!(animations.items().len(), 1);
    assert!(!animations.items()[0].is_still());
}

#[test]
fn a_live_build_is_checked_by_default() {
    // With the two variants in a numbering group, every build of the
    // project runs the leak check, the live builds too, and finds them
    // clean.
    let mut world = deck();
    world
        .set_manifest(&format!(
            "{MANIFEST}\n[numbering-groups.lesson]\nvariants = [\"lesson\", \"answers\"]\n"
        ))
        .unwrap();
    assert!(folio::checks_leaks_by_default(&world));
    let lesson = Name::new("lesson").unwrap();
    let checked = folio::check(&world, Target::Live, Some(&lesson)).unwrap();
    assert!(
        !checked.diagnostics.iter().any(Diagnostic::is_error),
        "{:?}",
        checked.diagnostics
    );
}

/// The corpus directory.
fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus")
}

/// A world with a corpus project, read as `folio present` reads it.
fn project(dir: &Path) -> World {
    let mut loader = Loader::new(dir).unwrap();
    let mut world = loader.world(World::builder()).unwrap();
    let mut warnings = Vec::new();
    loader.load(&mut world, &mut warnings).unwrap();
    world.load_fonts(dir, None).unwrap();
    world
}

/// Every variant of every corpus deck that `folio present` could show,
/// the acceptance lesson among them, sends its windows nothing it hides.
#[test]
fn the_corpus_decks_send_no_leaks() {
    let mut dirs: Vec<PathBuf> = fs::read_dir(corpus())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.join("folio.toml").is_file())
        .collect();
    dirs.sort();
    let mut checked = Vec::new();
    for dir in dirs {
        let world = project(&dir);
        let mut variants: Vec<Option<Name>> = world.builds().into_iter().map(|(v, _)| v).collect();
        variants.dedup();
        for variant in variants {
            if folio::live::outline(&world, variant.as_ref())
                .unwrap()
                .is_none()
            {
                continue;
            }
            let found = folio::check_leaks(&world, Target::Live, variant.as_ref(), None).unwrap();
            let bad: Vec<_> = found
                .iter()
                .filter(|d| {
                    [LEAK, LEAK_TEXT, LEAK_UNSEARCHED].contains(&d.code.as_deref().unwrap_or(""))
                })
                .collect();
            assert!(bad.is_empty(), "{} {variant:?}: {bad:#?}", dir.display());
            checked.push(format!(
                "{}:{}",
                dir.file_name().unwrap().to_string_lossy(),
                variant.as_ref().map_or("", |v| v.as_str())
            ));
        }
    }
    for build in ["lesson:slides", "motion:slides"] {
        assert!(
            checked.iter().any(|c| c == build),
            "{build} not checked: {checked:?}"
        );
    }
}

/// Samples that set every input of a live region leak nothing (#1498):
/// its small multiples, left out where `live-static` is not `grid`, are
/// captioned with every input's value, and their text, beside the region's
/// at the defaults, is what the slide shows.
#[test]
fn samples_that_set_every_input_leak_nothing() {
    let dir = corpus().join("lesson");
    let mut world = project(&dir);
    let text = world.source("main.fol").unwrap().text().to_owned();
    let before = "samples: ((angle: 30), (angle: 60))";
    assert!(
        text.contains(before),
        "the lesson's live region has samples"
    );
    for samples in [
        "samples: ((angle: 50, speed: 10),)",
        "samples: ((angle: 20, speed: 15), (angle: 70))",
    ] {
        world
            .set_source("main.fol", &text.replace(before, samples))
            .unwrap();
        for (variant, target) in world.builds() {
            if !matches!(target, Target::Pptx | Target::Docx) {
                continue;
            }
            let found = folio::check_leaks(&world, target, variant.as_ref(), None).unwrap();
            let bad: Vec<_> = found
                .iter()
                .filter(|d| [LEAK, LEAK_TEXT].contains(&d.code.as_deref().unwrap_or("")))
                .collect();
            assert!(bad.is_empty(), "{samples} {variant:?} {target:?}: {bad:#?}");
        }
    }
}

#[test]
fn what_a_package_draws_for_another_variant_is_not_sent() {
    // An element of a package (SPEC §10.5) that writes, in the state a
    // click brings it to, a line that only the answers show.
    let manifest = MANIFEST.replace(
        "[variants.lesson]",
        "[components]\n\"@school/theme\" = { path = \"theme\" }\n\n[variants.lesson]",
    );
    let mut world = World::new(&manifest).unwrap();
    let package = "[package]\nname = \"@school/theme\"\nversion = \"1.0.0\"\n\
                   folio-component = \"1\"\nedition = \"2027\"\n\n\
                   [dynamic.card]\nstates = [\"front\", \"back\"]\n\
                   init = \"init\"\non = \"on\"\ndraw = \"draw\"\nalt = \"alt\"\n";
    world
        .set_file("theme/folio-package.toml", package.as_bytes().to_vec())
        .unwrap();
    for (path, text) in [
        (
            "theme/lib.fol",
            format!(
                "#element card() {{ kind: block }}\n\
                 #let init(it) = (state: \"front\")\n\
                 #let on(it, now, event) = if event.kind == \"click\" {{ (state: \"back\") }} \
                 else {{ now }}\n\
                 #let draw(it, now) = label((0, 0))[#if now.state == \"back\" [Up \
                 #in-variant(\"answers\")[{ANSWER}]] else [Work]]\n\
                 #let alt(it, now) = \"A card\"\n"
            ),
        ),
        ("deck.fsty", STYLE.into()),
        ("main.fol", "#slide[\n#card()\n]\n".into()),
    ] {
        world.set_source(path, &text).unwrap();
    }
    assert_eq!(live_leaks(&world, "lesson"), []);
    assert_eq!(live_leaks(&world, "answers"), []);
    let up = |variant: &str| {
        let variant = Name::new(variant).unwrap();
        let slide = folio::live::slide(&world, Some(&variant), 0)
            .unwrap()
            .unwrap();
        let dynamics =
            folio::live::Dynamics::new(&world, Some(&variant), |_| Ok(Some(slide.clone().into())))
                .unwrap();
        let mut session = dynamics.session();
        session.start();
        let card = &dynamics.elements()[0];
        let at = card.placement.rect.origin;
        session.pointer(folio_component::PointerKind::Click, at);
        let page = dynamics
            .paint(&world, &slide.at(1).pages[0], 0, 1, |id| {
                session.runtime().view(id)
            })
            .unwrap()
            .unwrap();
        text(&page.fragment)
    };
    assert_eq!(up("lesson").trim(), "Up");
    assert!(up("answers").contains("The ball lands"));
}

/// The text a page shows.
fn text(fragment: &folio_component::Fragment) -> String {
    use folio_component::FragmentItem;
    let mut out = String::new();
    for (_, item) in fragment.items.iter() {
        match item {
            FragmentItem::Group(inner) => out.push_str(&text(inner)),
            FragmentItem::Text(run) => {
                out.push_str(&run.text);
                out.push(' ');
            }
            _ => {}
        }
    }
    out
}

#[test]
fn what_an_element_says_in_a_later_state_is_searched() {
    // A package's element in a line whose later text is the answer, with a
    // character its first text's font lacks: no page can show it, but the
    // mirror would read it to a window.
    let manifest = MANIFEST.replace(
        "[variants.lesson]",
        "[components]\n\"@school/theme\" = { path = \"theme\" }\n\n[variants.lesson]",
    );
    let mut world = World::new(&manifest).unwrap();
    let package = "[package]\nname = \"@school/theme\"\nversion = \"1.0.0\"\n\
                   folio-component = \"1\"\nedition = \"2027\"\n\n\
                   [dynamic.card]\nstates = [\"front\", \"back\"]\n\
                   init = \"init\"\non = \"on\"\ntext = \"words\"\n";
    world
        .set_file("theme/folio-package.toml", package.as_bytes().to_vec())
        .unwrap();
    for (path, text) in [
        (
            "theme/lib.fol",
            format!(
                "#element card() {{ kind: inline }}\n\
                 #let init(it) = (state: \"front\")\n\
                 #let on(it, now, event) = if event.kind == \"click\" {{ (state: \"back\") }} \
                 else {{ now }}\n\
                 #let words(it, now) = if now.state == \"back\" {{ \"\u{2200} {ANSWER}\" }} \
                 else {{ \"0\" }}\n"
            ),
        ),
        ("deck.fsty", STYLE.into()),
        (
            "main.fol",
            format!("#slide[\n#card()\n\n#figure(class: \"answer\")[{ANSWER}.]\n]\n"),
        ),
    ] {
        world.set_source(path, &text).unwrap();
    }
    let found = live_leaks(&world, "lesson");
    assert!(
        found.iter().any(|d| d.code.as_deref() == Some(LEAK_TEXT)),
        "{found:?}"
    );
    assert_eq!(live_leaks(&world, "answers"), []);
}
