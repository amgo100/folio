//! The check of live builds.

use std::collections::HashSet;

use ecow::EcoVec;
use folio_component::{Name, Target};
use folio_core::db::Build;
use folio_core::diag::Diagnostic;

use crate::World;
use crate::leaks::found::Found;
use crate::leaks::hidden::Hidden;
use crate::leaks::live::{LIVE, check_sent};
use crate::leaks::{LEAK, LEAK_TEXT};

use super::{ANSWER, MANIFEST, world};

/// The exam and mark scheme of [`world`] as a deck for the live
/// target, the answer also a label of an animated drawing that only
/// the mark scheme shows.
fn live_world() -> World {
    let mut world = world();
    world
        .set_manifest(&MANIFEST.replace("[\"pdf\"]", "[\"live\"]"))
        .unwrap();
    world
        .set_source(
            "main.fol",
            &format!(
                "#doc(title: [Forces])\n\n#slide[\n= Question one\n\n\
                 A ball is dropped from rest. Find its speed after two seconds.\n\n\
                 #animate(from: 0s, to: 1s, duration: 2s, start: on-step(1), t => [\n\
                   #draw(unit: 1cm, alt: \"A falling ball.\")[\n\
                     #shape(circle((0, -4.9 * (t / 1s) * (t / 1s)), 0.2))\n\
                     #in-variant(\"markscheme\")[#label((1, -2))[{ANSWER}]]\n\
                   ]\n\
                 ])\n\n\
                 #figure(class: \"answer\")[{ANSWER}.]\n]\n"
            ),
        )
        .unwrap();
    world
}

/// The leaks [`check_sent`] finds in what the exam's presentation
/// sends, after `change` changes it, given what the mark scheme's
/// sends.
fn live_leaks(
    change: impl FnOnce(&mut crate::live::sent::Sent, &crate::live::sent::Sent),
) -> EcoVec<Diagnostic> {
    let world = live_world();
    let db = world.db();
    let variant = |name: &str| Some(Name::new(name).unwrap());
    let exam = Build::new(db, world.project(), Target::Live, variant("exam"));
    let markscheme = Build::new(db, world.project(), Target::Live, variant("markscheme"));
    let hidden = Hidden::of(db, exam).unwrap();
    let mut sent = crate::live::sent::sent(db, exam).unwrap();
    let theirs = crate::live::sent::sent(db, markscheme).unwrap();
    // Each step's slide and the animation's frames.
    assert!(sent.boxes.iter().any(|(_, what)| *what == "a slide"));
    assert!(
        sent.boxes
            .iter()
            .any(|(_, what)| *what == "a frame of an animation")
    );
    change(&mut sent, &theirs);
    let mut found = Found::of(Some("exam"), LIVE);
    check_sent(&hidden, &sent, &[], &mut found);
    found.diagnostics
}

#[test]
fn what_a_live_presentation_sends_is_clean() {
    let found = live_leaks(|_, _| {});
    assert!(found.is_empty(), "{found:?}");
    // And the check of the build, which makes the same.
    let world = live_world();
    let exam = Name::new("exam").unwrap();
    let checked = crate::check_leaks(&world, Target::Live, Some(&exam), None).unwrap();
    assert!(checked.is_empty(), "{checked:?}");
}

#[test]
fn hidden_text_inside_an_animated_group_sent_to_a_window_is_caught() {
    // A frame drawn from the mark scheme's tree, as a renderer that
    // lost the variant would draw it: the label inside the animated
    // group is hidden by provenance and by its text.
    let found = live_leaks(|sent, theirs| {
        sent.boxes.extend(
            theirs
                .boxes
                .iter()
                .filter(|(_, what)| *what == "a frame of an animation")
                .cloned(),
        );
    });
    let codes: HashSet<&str> = found.iter().filter_map(|d| d.code.as_deref()).collect();
    assert_eq!(codes, HashSet::from([LEAK, LEAK_TEXT]), "{found:?}");
    assert!(
        found
            .iter()
            .any(|d| d.message.contains("a frame of an animation")),
        "{found:?}"
    );
    assert!(found.iter().all(|d| d.is_error()));
}

#[test]
fn hidden_text_sent_as_text_is_caught() {
    // Speaker notes or a mirror's label that hold the answer.
    let found = live_leaks(|sent, _| sent.strings.push(format!("Say: {ANSWER}.")));
    // The figure's answer and the label's, each a hidden passage.
    let codes: HashSet<&str> = found.iter().filter_map(|d| d.code.as_deref()).collect();
    assert_eq!(codes, HashSet::from([LEAK_TEXT]), "{found:?}");
    assert!(found[0].message.contains("live presentation"), "{found:?}");
}
