//! The numbers that inputs keep their values by across recompiles (SPEC
//! §10.6, "Values persist across recompiles, keyed by scope and name").

use folio::{Name, Target, World};

const MANIFEST: &str = "[components]\ninputs = {}\n\n[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                        compiler = \"0.0.0\"\nlang = \"en\"\n";

fn world(manifest: &str, text: &str) -> World {
    let mut world = World::new(manifest).unwrap();
    world.set_source("main.fol", text).unwrap();
    world
}

/// Each input of the build's variant by name, with its key.
fn keys(world: &World, variant: Option<&str>) -> Vec<(String, u64)> {
    let variant = variant.map(|v| Name::new(v).unwrap());
    folio::inputs(world, Target::Pdf, variant.as_ref())
        .unwrap()
        .into_iter()
        .map(|input| (input.site.name.to_string(), input.key))
        .collect()
}

const DECK: &str = "#slide[\n  = Range\n  #slider(\"angle\", min: 10, max: 80, value: 45)\n  \
    #toggle(\"air\")\n]\n\n#slide[\n  #slider(\"angle\", min: 0, max: 1)\n  \
    #inputs[#slider(\"angle\", min: 0, max: 1)]\n]\n";

#[test]
fn every_input_has_a_key_of_its_scope_and_name() {
    let w = world(MANIFEST, DECK);
    let found = keys(&w, None);
    let names: Vec<&str> = found.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["angle", "air", "angle", "angle"]);
    // One name in three scopes is three keys, and every key has its top
    // bit set.
    let mut unique: Vec<u64> = found.iter().map(|&(_, k)| k).collect();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), 4);
    assert!(found.iter().all(|&(_, k)| k >> 63 == 1));
    // The same world gives the same keys.
    assert_eq!(keys(&w, None), found);
}

#[test]
fn an_edit_that_keeps_the_scope_and_name_keeps_the_key() {
    let mut w = world(MANIFEST, DECK);
    let before = keys(&w, None);
    // A paragraph before the slides, the slider's range and place in its
    // slide changed, and a title edited.
    let edited = DECK
        .replace(
            "#slide[\n  = Range",
            "Intro.\n\n#slide[\n  = Range of a ball",
        )
        .replace(
            "  #slider(\"angle\", min: 10, max: 80, value: 45)\n  #toggle(\"air\")\n",
            "  #toggle(\"air\")\n  #slider(\"angle\", min: 10, max: 40)\n",
        );
    assert_ne!(edited, DECK);
    w.set_source("main.fol", &edited).unwrap();
    let after = keys(&w, None);
    let key = |found: &[(String, u64)], name: &str, nth: usize| {
        found.iter().filter(|(n, _)| n == name).nth(nth).unwrap().1
    };
    assert_eq!(key(&after, "angle", 0), key(&before, "angle", 0));
    assert_eq!(key(&after, "air", 0), key(&before, "air", 0));
    assert_eq!(key(&after, "angle", 1), key(&before, "angle", 1));
    assert_eq!(key(&after, "angle", 2), key(&before, "angle", 2));

    // A renamed input is another input.
    w.set_source("main.fol", &edited.replace("\"air\"", "\"drag\""))
        .unwrap();
    let renamed = keys(&w, None);
    assert!(renamed.iter().all(|&(_, k)| k != key(&before, "air", 0)));
}

#[test]
fn slides_of_one_loop_key_their_inputs_apart() {
    let w = world(
        MANIFEST,
        "#for n in range(3) [\n  #slide[\n    #stepper(\"n\", min: 0, max: 9)\n  ]\n]\n",
    );
    let found = keys(&w, None);
    assert_eq!(found.len(), 3);
    assert!(found[0].1 != found[1].1 && found[1].1 != found[2].1 && found[0].1 != found[2].1);
}

#[test]
fn an_edit_inside_a_loop_keeps_its_slides_keys() {
    let text = "Intro.\n\n#for n in range(3) [\n  #slide[\n    = Count\n    \
                #stepper(\"n\", min: 0, max: 9)\n  ]\n]\n";
    let mut w = world(MANIFEST, text);
    let before = keys(&w, None);
    w.set_source(
        "main.fol",
        &text
            .replace("= Count", "= Count to nine")
            .replace("Intro.", "An introduction."),
    )
    .unwrap();
    assert_eq!(keys(&w, None), before);
}

#[test]
fn an_input_the_variant_hides_has_no_key() {
    let manifest = format!(
        "{MANIFEST}\n[variants.slides]\ntargets = [\"pdf\"]\n\n[variants.notes]\ntargets = [\"pdf\"]\n"
    );
    let w = world(
        &manifest,
        "#slide[\n  #slider(\"angle\", min: 0, max: 1)\n  \
         #in-variant(\"notes\")[#toggle(\"air\")]\n]\n",
    );
    let slides: Vec<String> = keys(&w, Some("slides"))
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    assert_eq!(slides, ["angle"]);
    let notes = keys(&w, Some("notes"));
    assert_eq!(notes.len(), 2);
    // The input both show has one key in both.
    assert_eq!(keys(&w, Some("slides"))[0].1, notes[0].1);
}

#[test]
fn a_variant_that_hides_an_earlier_slide_keeps_the_later_keys() {
    let manifest = format!(
        "{MANIFEST}\n[variants.slides]\ntargets = [\"pdf\"]\n\n[variants.notes]\ntargets = [\"pdf\"]\n"
    );
    let w = world(
        &manifest,
        "#let s() = slide[#stepper(\"n\", min: 0, max: 9)]\n\n\
         #except-variant(\"slides\")[#s()]\n\n#s()\n\n#s()\n",
    );
    let slides = keys(&w, Some("slides"));
    let notes = keys(&w, Some("notes"));
    assert_eq!(slides.len(), 2);
    assert_eq!(notes.len(), 3);
    assert_eq!(slides[..], notes[1..]);
}

#[test]
fn an_input_scope_outside_a_slide_does_not_count() {
    let slide = "#let g() = inputs[#stepper(\"n\", min: 0, max: 9)]\n\n#slide[#g()]\n";
    let before = keys(&world(MANIFEST, slide), None);
    assert_eq!(before.len(), 1);
    // The same scope's node called outside a slide first, which the build
    // reports, leaves the slide's key alone.
    let outside = slide.replace("#slide[#g()]", "#g()\n\n#slide[#g()]");
    assert_eq!(keys(&world(MANIFEST, &outside), None), before);
}
