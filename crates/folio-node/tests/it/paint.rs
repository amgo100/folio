//! A deck lays its slides out on demand, and paints the slide shown with
//! its animations and live regions (`folio_node::paint`).

use folio_node::host::{Deck, Host};

use crate::{lesson_dir, open_in_memory};

/// The lesson's deck, with the host it was made by.
fn lesson_deck() -> (Host, Deck) {
    let mut host = open_in_memory(&lesson_dir());
    let deck = host
        .deck(Some("slides"))
        .expect("lays out")
        .expect("a deck");
    (host, deck)
}

#[test]
fn a_deck_lays_out_slides_on_demand() {
    let (_host, mut deck) = lesson_deck();
    let count = deck.slide_count();
    assert!(deck.is_laid_out(0) && deck.is_laid_out(1));
    // Not every slide is laid out when the deck opens.
    let far = (2..count)
        .rev()
        .find(|&i| !deck.is_laid_out(i))
        .expect("a slide not laid out yet");
    assert!(deck.step(far, 1).is_ok());
    assert!(deck.is_laid_out(far));
    // The session moving keeps the slides beside the one shown.
    let middle = count / 2;
    assert!(deck.go_to(middle, 1, 0));
    for i in middle - 1..=middle + 1 {
        assert!(deck.is_laid_out(i), "slide {i}");
    }
    if far + 1 < middle || far > middle + 1 {
        assert!(!deck.is_laid_out(far), "slide {far} let go");
    }
    // Every step of every slide still answers.
    for i in 0..count {
        assert!(deck.step(i, 1).is_ok(), "slide {i}");
    }
}

/// The first slide whose session shows something for `found`.
fn find(deck: &mut Deck, mut found: impl FnMut(&mut Deck) -> bool) -> usize {
    (0..deck.slide_count())
        .find(|&i| {
            deck.go_to(i, 1, 0);
            found(deck)
        })
        .expect("a slide")
}

#[test]
fn animations_are_painted_where_their_timelines_stand() {
    let (_host, mut deck) = lesson_deck();
    let slide = find(&mut deck, |d| !d.animations().is_empty());
    let animations = deck.animations();
    let first = &animations[0];
    assert!(first.to > first.from, "{first:?}");
    // Started on the slide's first step, the projectile flies as the clock
    // runs, and lands at its final state.
    deck.advance_to(1_000_000);
    let running = deck.animations();
    assert_eq!(running[0].run, "running", "{running:?}");
    let mid = deck.painted().expect("paints").expect("a frame mid-flight");
    let laid = deck.step(slide, 1).expect("a step").lists.remove(0);
    assert_ne!(mid, laid);
    deck.advance_to(60_000_000);
    let end = deck.painted().expect("paints");
    assert_ne!(end.as_ref(), Some(&mid));

    // A table of frames for a host that runs the clock itself.
    let id = first.id.clone();
    let frames = deck
        .animation_frames(&id, &[first.from, (first.from + first.to) / 2, first.to])
        .expect("frames");
    assert_eq!(frames.len(), 3);
    assert_ne!(frames[0], frames[1]);
    // At `to` it draws its final state: the step as laid out.
    assert_eq!(frames[2], laid);
    assert!(deck.animation_frames("no number", &[0]).is_err());
    assert!(deck.animation_frames("1", &vec![0; 1801]).is_err());
}

#[test]
fn live_regions_are_painted_at_their_inputs_values() {
    let (_host, mut deck) = lesson_deck();
    // The slide of the two sliders and the graph they drive.
    let slide = find(&mut deck, |d| {
        d.views().is_some_and(|v| {
            v.elements
                .iter()
                .filter(|e| e.values.contains_key("value"))
                .count()
                >= 2
        })
    });
    let before = deck.painted().expect("paints");
    // The first slider takes the focus and moves a step.
    deck.tab(false);
    for _ in 0..10 {
        deck.key("ArrowRight").expect("a key");
    }
    deck.advance_to(1_000_000);
    let after = deck.painted().expect("paints").expect("painted");
    assert_ne!(before.as_ref(), Some(&after), "slide {slide}");
    let laid = deck.step(slide, 1).expect("a step").lists.remove(0);
    assert_ne!(after, laid);
    // Nothing is held back once the clock has moved on.
    deck.advance_to(2_000_000);
    let again = deck.painted().expect("paints").expect("painted");
    assert_eq!(again, after);
    assert_eq!(deck.regions_due(), None);
}

#[test]
fn glyph_masks_come_as_the_previews_message() {
    let (_host, deck) = lesson_deck();
    let wanted: Vec<(u16, u8)> = (1..60).map(|id| (id, (id % 4) as u8)).collect();
    let message = deck
        .glyphs(0, 32.0, &wanted)
        .expect("rasterises")
        .expect("font 0");
    let count = u32::from_le_bytes(message[..4].try_into().expect("a count"));
    assert_eq!(count as usize, wanted.len());
    let mut at = 4;
    let mut drawn = 0;
    for &(id, sub) in &wanted {
        let u16_at = |i: usize| u16::from_le_bytes([message[i], message[i + 1]]);
        let u32_at = |i: usize| u32::from_le_bytes(message[i..i + 4].try_into().expect("4 bytes"));
        assert_eq!((u16_at(at), message[at + 2]), (id, sub));
        let (width, height) = (u32_at(at + 12), u32_at(at + 16));
        at += 20 + (width * height) as usize;
        drawn += usize::from(width > 0);
    }
    assert_eq!(at, message.len());
    assert!(drawn > 0, "some glyphs have outlines");
    assert_eq!(deck.glyphs(9_999, 32.0, &wanted).expect("no error"), None);
    assert!(deck.glyphs(0, 0.0, &wanted).is_err());
    assert!(folio_node::glyphs::parse_glyph("12.3").is_ok());
    assert!(folio_node::glyphs::parse_glyph("12.4").is_err());
}
