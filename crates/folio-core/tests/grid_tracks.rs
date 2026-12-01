//! Property tests of table track sizing (SPEC §7.4, §14.2): the widths
//! [`size_tracks`] gives a grid's columns from their tracks and the
//! min-content and max-content widths of the cells that span them.
//!
//! The properties are those its documentation promises: every size is
//! finite and not negative; a fixed track takes its length; an `auto`
//! track is at least as wide as each cell that spans only it needs; a
//! cell that spans several tracks, one of them `auto`, gets its
//! min-content; the fractions
//! take what is left, so the columns fill the grid when they fit; the
//! overflow is how far they pass it; and without spanning cells or
//! fractions no track grows past what its cells ask for.
//!
//! A cell alone in a track with a least size of its own,
//! `minmax(0pt, auto)`, is not given its min-content: the least size wins,
//! as in CSS. `size_tracks`'s documentation says "a cell that spans tracks
//! of which one is `auto`", which reads as if it were; the tests follow
//! the code.

use folio_component::Abs;
use folio_core::layout::{Grow, Measures, Track, size_tracks};
use proptest::prelude::*;

/// Sums closer than this, in points, are equal: the sizing adds and
/// divides in floating point.
const TOLERANCE: f64 = 1e-3;

/// A track as a stylesheet can write it.
#[derive(Debug, Clone, Copy)]
enum Kind {
    /// `20pt`.
    Fixed(f64),
    /// `auto`.
    Auto,
    /// `1fr`.
    Fr(f64),
    /// `minmax(20pt, auto)`.
    MinAuto(f64),
    /// `minmax(auto, 40pt)`.
    AutoMax(f64),
    /// `minmax(auto, 2fr)`.
    AutoFr(f64),
}

impl Kind {
    fn track(self) -> Track {
        match self {
            Self::Fixed(l) => Track::fixed(Abs::pt(l)),
            Self::Auto => Track::AUTO,
            Self::Fr(f) => Track::fr(f),
            Self::MinAuto(l) => Track {
                min: Some(Abs::pt(l)),
                max: Grow::Auto,
            },
            Self::AutoMax(l) => Track {
                min: None,
                max: Grow::Fixed(Abs::pt(l)),
            },
            Self::AutoFr(f) => Track {
                min: None,
                max: Grow::Fr(f),
            },
        }
    }

    /// Whether it grows to its cells' content, as the sizing reads it: its
    /// least size or its limit is `auto`.
    fn is_auto(self) -> bool {
        matches!(
            self,
            Self::Auto | Self::MinAuto(_) | Self::AutoMax(_) | Self::AutoFr(_)
        )
    }

    fn is_fraction(self) -> bool {
        matches!(self, Self::Fr(_) | Self::AutoFr(_))
    }
}

fn kind() -> impl Strategy<Value = Kind> {
    prop_oneof![
        (0.0..200.0f64).prop_map(Kind::Fixed),
        Just(Kind::Auto),
        (0.1..4.0f64).prop_map(Kind::Fr),
        (0.0..120.0f64).prop_map(Kind::MinAuto),
        (0.0..200.0f64).prop_map(Kind::AutoMax),
        (0.1..4.0f64).prop_map(Kind::AutoFr),
    ]
}

/// A cell's measures: its max-content at least its min-content, as a
/// paragraph's are.
fn measures() -> impl Strategy<Value = Measures> {
    (0.0..150.0f64, 0.0..300.0f64).prop_map(|(min, extra)| Measures {
        min: Abs::pt(min),
        max: Abs::pt(min + extra),
    })
}

/// A grid: its tracks, cells each with its first track, the tracks it
/// spans (some past the last track, as a placed cell's span may reach)
/// and its measures, and the grid's width.
fn grid(spanning: bool) -> impl Strategy<Value = (Vec<Kind>, Vec<(usize, usize, Measures)>, f64)> {
    let max_span: usize = if spanning { 4 } else { 1 };
    prop::collection::vec(kind(), 1..7).prop_flat_map(move |kinds| {
        let n = kinds.len();
        let cell = (0..n, 1..=max_span, measures());
        (
            Just(kinds),
            prop::collection::vec(cell, 0..14),
            0.0..900.0f64,
        )
    })
}

fn size(kinds: &[Kind], cells: &[(usize, usize, Measures)], width: f64) -> (Vec<f64>, f64) {
    let tracks: Vec<Track> = kinds.iter().map(|k| k.track()).collect();
    let (sizes, overflow) = size_tracks(&tracks, cells, Abs::pt(width));
    assert_eq!(sizes.len(), kinds.len(), "one size for each track");
    (sizes.iter().map(|s| s.to_pt()).collect(), overflow.to_pt())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    /// Sizes are finite and not negative, a fixed track takes its length,
    /// and the overflow is how far the sizes pass the width.
    #[test]
    fn sizes_are_sound((kinds, cells, width) in grid(true)) {
        let (sizes, overflow) = size(&kinds, &cells, width);
        for (i, (&s, kind)) in sizes.iter().zip(&kinds).enumerate() {
            prop_assert!(s.is_finite() && s >= 0.0, "track {i} is {s}");
            if let Kind::Fixed(l) = kind {
                prop_assert!((s - l).abs() < TOLERANCE, "fixed track {i} of {l}pt is {s}");
            }
        }
        let total: f64 = sizes.iter().sum();
        prop_assert!(overflow >= 0.0);
        // The overflow is how far the sizes pass the width, or zero
        // within 0.1pt of it.
        prop_assert!(overflow == 0.0 || (overflow - (total - width)).abs() < TOLERANCE,
            "{total}pt in {width}pt overflows by {overflow}");
        if total > width + 0.1 + TOLERANCE {
            prop_assert!(overflow > 0.0, "{total}pt in {width}pt does not overflow");
        } else if total <= width + 0.1 - TOLERANCE {
            prop_assert_eq!(overflow, 0.0);
        }
    }

    /// An `auto` track is at least as wide as every cell that spans only
    /// it needs, and its least size, if it has one.
    #[test]
    fn auto_tracks_hold_their_cells((kinds, cells, width) in grid(true)) {
        let (sizes, _) = size(&kinds, &cells, width);
        for &(first, span, m) in &cells {
            if span == 1 && matches!(kinds[first], Kind::Auto | Kind::AutoMax(_) | Kind::AutoFr(_)) {
                prop_assert!(sizes[first] + TOLERANCE >= m.min.to_pt(),
                    "track {first} is {}, its cell needs {}", sizes[first], m.min.to_pt());
            }
        }
        for (i, kind) in kinds.iter().enumerate() {
            if let Kind::MinAuto(l) = kind {
                prop_assert!(sizes[i] + TOLERANCE >= *l, "track {i} is {}, below {l}", sizes[i]);
            }
        }
    }

    /// A cell that spans several tracks, one of them `auto`, gets its
    /// min-content from the tracks it spans. (A cell in one track with a
    /// least size of its own, `minmax(0pt, auto)`, does not: that size is
    /// the track's least, as in CSS.)
    #[test]
    fn spanning_cells_get_their_min_content((kinds, cells, width) in grid(true)) {
        let (sizes, _) = size(&kinds, &cells, width);
        for &(first, span, m) in &cells {
            let range = first..(first + span).min(kinds.len());
            if span == 1 && matches!(kinds[first], Kind::MinAuto(_)) {
                continue;
            }
            if !kinds[range.clone()].iter().any(|k| k.is_auto()) {
                continue;
            }
            let have: f64 = sizes[range.clone()].iter().sum();
            prop_assert!(have + TOLERANCE >= m.min.to_pt(),
                "the cell over tracks {range:?} has {have}, needs {}", m.min.to_pt());
        }
    }

    /// When a track is a fraction and the tracks need less than the
    /// width, the sizes add up to the width: the fractions take what is
    /// left, in proportion.
    #[test]
    fn fractions_fill_the_width((kinds, cells, width) in grid(true)) {
        let (sizes, overflow) = size(&kinds, &cells, width);
        if !kinds.iter().any(|k| k.is_fraction()) || overflow > 0.0 {
            return Ok(());
        }
        let total: f64 = sizes.iter().sum();
        prop_assert!((total - width).abs() < 0.1 + TOLERANCE,
            "the tracks add up to {total} in {width}");
    }

    /// The plain fractions share what is left in proportion to their
    /// fractions.
    #[test]
    fn fractions_share_in_proportion((kinds, cells, width) in grid(false)) {
        let (sizes, _) = size(&kinds, &cells, width);
        let fr: Vec<(f64, f64)> = kinds
            .iter()
            .zip(&sizes)
            .filter_map(|(k, &s)| match k {
                Kind::Fr(f) => Some((*f, s)),
                _ => None,
            })
            .collect();
        for pair in fr.windows(2) {
            let [(fa, sa), (fb, sb)] = [pair[0], pair[1]];
            prop_assert!((sa * fb - sb * fa).abs() < TOLERANCE * (fa + fb).max(1.0) * 10.0,
                "{sa}pt for {fa}fr and {sb}pt for {fb}fr");
        }
    }

    /// Without spanning cells or fractions, no track grows past what it
    /// asks for: its fixed limit, or the widest max-content of its cells,
    /// but never below its least size or min-content.
    #[test]
    fn tracks_grow_no_further_than_their_cells(
        (kinds, cells, width) in grid(false).prop_filter("no fractions",
            |(kinds, ..)| !kinds.iter().any(|k| k.is_fraction()))
    ) {
        let (sizes, _) = size(&kinds, &cells, width);
        for (i, kind) in kinds.iter().enumerate() {
            let own = cells.iter().filter(|(first, ..)| *first == i);
            let max_content = own.clone().map(|(.., m)| m.max.to_pt()).fold(0.0, f64::max);
            let min_content = own.map(|(.., m)| m.min.to_pt()).fold(0.0, f64::max);
            let (least, limit) = match *kind {
                Kind::Fixed(l) => (l, l),
                Kind::Auto => (min_content, max_content),
                Kind::MinAuto(l) => (l, max_content.max(l)),
                Kind::AutoMax(l) => (min_content, l.max(min_content)),
                Kind::Fr(_) | Kind::AutoFr(_) => unreachable!("filtered out"),
            };
            prop_assert!(sizes[i] <= limit + TOLERANCE,
                "track {i} ({kind:?}) is {}, past {limit}", sizes[i]);
            prop_assert!(sizes[i] + TOLERANCE >= least,
                "track {i} ({kind:?}) is {}, below {least}", sizes[i]);
        }
    }

    /// The sizes depend only on the tracks, the cells and the width.
    #[test]
    fn sizing_is_deterministic((kinds, cells, width) in grid(true)) {
        prop_assert_eq!(size(&kinds, &cells, width), size(&kinds, &cells, width));
    }
}

/// Widths no grid has: a negative or infinite width sizes as zero.
#[test]
fn degenerate_widths_size_as_zero() {
    let tracks = [Track::AUTO, Track::fr(1.0), Track::fixed(Abs::pt(30.0))];
    let cells = [(
        0,
        1,
        Measures {
            min: Abs::pt(10.0),
            max: Abs::pt(50.0),
        },
    )];
    let zero = size_tracks(&tracks, &cells, Abs::zero());
    for width in [Abs::pt(-100.0), Abs::inf(), -Abs::inf()] {
        assert_eq!(size_tracks(&tracks, &cells, width), zero, "{width:?}");
    }
    assert_eq!(zero.0, [Abs::pt(10.0), Abs::zero(), Abs::pt(30.0)]);
    assert_eq!(zero.1, Abs::pt(40.0));
}
