//! The composed deck of the benchmark `recompose` (#1383): what it
//! measures is what it means to, an edit to one source and a reorder of
//! two that lay out no other source's slides again, with the slides a
//! fresh world lays out.

use folio_testkit::composed::{Change, Composed, SOURCES, lay_out};

fn apply(world: &mut folio::World, change: &Change) {
    world
        .edit_source(&change.path, change.range.clone(), &change.with)
        .expect("a valid edit");
}

/// The display lists of every step of every slide, in order.
fn lists(world: &folio::World) -> Vec<folio_render::DisplayList> {
    let mut deck = folio::live::Presentation::new(world, None)
        .unwrap()
        .unwrap();
    deck.prepare_all(world).unwrap();
    let mut out = Vec::new();
    for s in 0..deck.slides().slides.len() {
        let slide = deck.slide(s).unwrap();
        for step in 1..=slide.step_count() {
            out.extend(slide.at(step).lists.iter().map(|l| (**l).clone()));
        }
    }
    out
}

#[test]
fn an_edit_and_a_reorder_lay_out_only_what_they_change() {
    let mut composed = Composed::new(SOURCES);
    let mut world = composed.world();
    // Two slides a source, three steps between them.
    assert_eq!(lay_out(&world), 3 * SOURCES);

    let before = world.page_stats();
    let edit = Composed::word_edit(7);
    apply(&mut world, &edit);
    assert_eq!(lay_out(&world), 3 * SOURCES);
    assert_eq!(world.page_stats().misses - before.misses, 1);

    let before = world.page_stats();
    let swap = composed.swap(3, 12);
    apply(&mut world, &swap);
    assert_eq!(lay_out(&world), 3 * SOURCES);
    assert_eq!(world.page_stats().misses - before.misses, 0);

    // What the cache gave back is what a fresh world lays out.
    let mut fresh = composed.world();
    apply(&mut fresh, &edit);
    assert_eq!(lists(&world), lists(&fresh));
}
