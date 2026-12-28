//! The tracks and placement of a grid (SPEC §7.4), as the style stage
//! reads them: the track lists of `column-tracks` and `row-tracks`
//! ([`parse_tracks`]), and where a grid's cells stand ([`place`]). Layout
//! sizes the tracks (`crate::layout::size_tracks`).

use folio_component::{Abs, Value};

use crate::text::{CellSpec, MAX_TRACKS};

/// The most a track list may expand to with `repeat(..)`: more tracks are
/// left out.
const MAX_REPEAT: usize = MAX_TRACKS;

/// A track as `column-tracks` or `row-tracks` gives it: the least size it
/// takes and how far it may grow.
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct Track {
    /// Its least size: a length, or `None` for the largest min-content of
    /// the cells that span only it (`auto`).
    pub min: Option<Abs>,
    /// How far it grows.
    pub max: Grow,
}

/// How far a track grows.
#[derive(Debug, Copy, Clone, PartialEq)]
pub enum Grow {
    /// Up to a length.
    Fixed(Abs),
    /// Up to the largest max-content of the cells that span only it.
    Auto,
    /// By its share, its fraction, of the width left after every other
    /// track.
    Fr(f64),
}

impl Track {
    /// A track of a fixed length.
    pub const fn fixed(length: Abs) -> Self {
        Self {
            min: Some(length),
            max: Grow::Fixed(length),
        }
    }

    /// An `auto` track.
    pub const AUTO: Self = Self {
        min: None,
        max: Grow::Auto,
    };

    /// A track of a fraction of the width left: empty when nothing is
    /// left.
    pub const fn fr(fraction: f64) -> Self {
        Self {
            min: Some(Abs::zero()),
            max: Grow::Fr(fraction),
        }
    }

    /// Whether it grows to the cells' content, as `auto` does.
    pub(crate) fn is_auto(&self) -> bool {
        self.min.is_none() || self.max == Grow::Auto
    }

    /// Its fraction, if it is one.
    pub(crate) fn fraction(&self) -> Option<f64> {
        match self.max {
            Grow::Fr(f) => Some(f),
            _ => None,
        }
    }
}

/// A track list from the value of `column-tracks` or `row-tracks`: `None`
/// for `auto` or `none`, which give no tracks. `font_size` resolves em
/// lengths, and ratios are of `width`. What is not a track is left out.
pub fn parse_tracks(value: &Value, font_size: Abs, width: Abs) -> Option<Vec<Track>> {
    let mut out = Vec::new();
    match value {
        Value::Auto | Value::None => return None,
        // `column-tracks: 3`: three `auto` columns.
        Value::Int(n) => {
            let n = usize::try_from(*n).unwrap_or(0).min(MAX_TRACKS);
            out.extend(std::iter::repeat_n(Track::AUTO, n));
        }
        Value::Array(items) => {
            for item in items {
                push_track(item, font_size, width, &mut out);
            }
        }
        other => push_track(other, font_size, width, &mut out),
    }
    (!out.is_empty()).then_some(out)
}

/// Adds the tracks of one item of a track list: a track, or `repeat(..)`.
fn push_track(value: &Value, font_size: Abs, width: Abs, out: &mut Vec<Track>) {
    if let Value::Call(name, args) = value
        && name.as_str() == "repeat"
    {
        let Some(Value::Int(n)) = args.first() else {
            return;
        };
        let tracks: Vec<Track> = args[1..]
            .iter()
            .filter_map(|v| track(v, font_size, width))
            .collect();
        let n = usize::try_from(*n).unwrap_or(0);
        for _ in 0..n {
            if out.len() + tracks.len() > MAX_REPEAT || tracks.is_empty() {
                break;
            }
            out.extend_from_slice(&tracks);
        }
        return;
    }
    if let Some(t) = track(value, font_size, width)
        && out.len() < MAX_TRACKS
    {
        out.push(t);
    }
}

/// One track: a length, a ratio, a fraction, `auto` or `minmax(a, b)`.
fn track(value: &Value, font_size: Abs, width: Abs) -> Option<Track> {
    Some(match value {
        Value::Call(name, args) if name.as_str() == "minmax" => {
            let [min, max] = args.as_slice() else {
                return None;
            };
            let min = match min {
                Value::Auto => None,
                other => Some(fixed(other, font_size, width)?),
            };
            let max = match max {
                Value::Auto => Grow::Auto,
                Value::Fraction(f) => Grow::Fr(f.get().max(0.0)),
                other => Grow::Fixed(fixed(other, font_size, width)?),
            };
            Track { min, max }
        }
        Value::Auto => Track::AUTO,
        Value::Keyword(k) if k.as_str() == "auto" => Track::AUTO,
        Value::Fraction(f) => Track::fr(f.get().max(0.0)),
        other => Track::fixed(fixed(other, font_size, width)?),
    })
}

/// A fixed size: a length, an em length at `font_size`, a ratio of
/// `width`, or a zero without a unit, which a stylesheet's `column-tracks`
/// keeps as a number (SPEC §5.2); at least zero.
fn fixed(value: &Value, font_size: Abs, width: Abs) -> Option<Abs> {
    let abs = match value {
        Value::Length(abs) => *abs,
        Value::Em(em) => font_size * em.get(),
        Value::Ratio(ratio) => width * ratio.get(),
        Value::Int(0) => Abs::zero(),
        Value::Number(n) if n.get() == 0.0 => Abs::zero(),
        _ => return None,
    };
    abs.is_finite().then(|| abs.max(Abs::zero()))
}

/// Where a cell stands in its grid: its first column and row, from 0, and
/// how many it spans.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub struct Place {
    /// Its first column.
    pub column: usize,
    /// Its first row.
    pub row: usize,
    /// The columns it spans, at least one.
    pub colspan: usize,
    /// The rows it spans, at least one.
    pub rowspan: usize,
}

/// Places cells in a grid of `columns` columns, in order: at their
/// explicit places where they give them, else by auto-flow (see the
/// module's documentation). Returns their places and the number of rows.
pub fn place(cells: &[CellSpec], columns: usize) -> (Vec<Place>, usize) {
    let columns = columns.max(1);
    let mut taken: Vec<Vec<bool>> = Vec::new();
    let free = |taken: &Vec<Vec<bool>>, row: usize, column: usize, place: &Place| {
        (row..row + place.rowspan).all(|r| {
            (column..column + place.colspan).all(|c| !taken.get(r).is_some_and(|cells| cells[c]))
        })
    };
    let mut cursor = (0usize, 0usize);
    let mut out = Vec::with_capacity(cells.len());
    for spec in cells {
        let column = spec.column.map(|c| c.saturating_sub(1).min(columns - 1));
        let colspan = spec.colspan.clamp(1, columns - column.unwrap_or(0));
        let mut place = Place {
            column: 0,
            row: 0,
            colspan,
            rowspan: spec.rowspan.max(1),
        };
        let row = spec.row.map(|r| r.saturating_sub(1).min(MAX_TRACKS));
        place.rowspan = place.rowspan.min(MAX_TRACKS);
        match (column, row) {
            (Some(c), Some(r)) => {
                place.column = c;
                place.row = r;
            }
            (None, Some(r)) => {
                place.row = r;
                place.column = (0..=columns - colspan)
                    .find(|&c| free(&taken, r, c, &place))
                    .unwrap_or(0);
            }
            (Some(c), None) => {
                let mut row = cursor.0 + usize::from(c < cursor.1);
                while !free(&taken, row, c, &place) {
                    row += 1;
                }
                place.column = c;
                place.row = row;
                cursor = (row, c + colspan);
            }
            (None, None) => {
                let (mut row, mut c) = cursor;
                loop {
                    if c + colspan > columns {
                        row += 1;
                        c = 0;
                        continue;
                    }
                    if free(&taken, row, c, &place) {
                        break;
                    }
                    c += 1;
                }
                place.column = c;
                place.row = row;
                cursor = (row, c + colspan);
            }
        }
        let rows = place.row + place.rowspan;
        if taken.len() < rows {
            taken.resize(rows, vec![false; columns]);
        }
        for cells in &mut taken[place.row..rows] {
            for cell in &mut cells[place.column..place.column + place.colspan] {
                *cell = true;
            }
        }
        out.push(place);
    }
    (out, taken.len())
}

/// How many rows a grid's header takes, those that cells spanning from
/// its `header_rows` join to them included.
pub fn headers(places: &[Place], header_rows: usize) -> usize {
    let mut headers = header_rows;
    while let Some(more) = places
        .iter()
        .filter(|p| p.row < headers && p.row + p.rowspan > headers)
        .map(|p| p.row + p.rowspan)
        .max()
    {
        headers = more;
    }
    headers
}

/// How many columns a grid has whose `column-tracks` give `given`: more
/// where its cells ask for more.
pub(super) fn columns(specs: &[CellSpec], given: usize) -> usize {
    let asked = specs
        .iter()
        .map(|s| s.column.unwrap_or(1).saturating_sub(1) + s.colspan.min(MAX_TRACKS))
        .max()
        .unwrap_or(1);
    given.max(asked).clamp(1, MAX_TRACKS)
}

/// How many header rows a grid shows of the `header_rows` it is written
/// with, where a stylesheet hides some of its cells (SPEC §7.4, D-2049-2):
/// the rows of the cells it shows, each with whether it is shown, that
/// start in a header row as written. `given` is how many columns its
/// `column-tracks` give.
pub(crate) fn shown_headers(cells: &[(CellSpec, bool)], given: usize, header_rows: usize) -> usize {
    let written: Vec<CellSpec> = cells.iter().map(|&(spec, _)| spec).collect();
    let (places, _) = place(&written, columns(&written, given));
    let headers = headers(&places, header_rows);
    let (shown, is_header): (Vec<CellSpec>, Vec<bool>) = cells
        .iter()
        .zip(&places)
        .filter(|((_, shown), _)| *shown)
        .map(|(&(spec, _), place)| (spec, place.row < headers))
        .unzip();
    let (places, _) = place(&shown, columns(&shown, given));
    places
        .iter()
        .zip(is_header)
        .filter(|&(_, is_header)| is_header)
        .map(|(place, _)| place.row + 1)
        .max()
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ecow::EcoVec;
    use proptest::prelude::*;

    fn pt(v: f64) -> Abs {
        Abs::pt(v)
    }

    #[test]
    fn auto_flow_skips_taken_cells() {
        let one = CellSpec {
            colspan: 1,
            rowspan: 1,
            column: None,
            row: None,
        };
        let tall = CellSpec { rowspan: 2, ..one };
        let wide = CellSpec { colspan: 2, ..one };
        let (places, rows) = place(&[tall, one, one, wide, one], 3);
        let at: Vec<(usize, usize)> = places.iter().map(|p| (p.row, p.column)).collect();
        assert_eq!(at, [(0, 0), (0, 1), (0, 2), (1, 1), (2, 0)]);
        assert_eq!(rows, 3);
    }

    #[test]
    fn explicit_places_and_clamped_spans() {
        let spec = CellSpec {
            colspan: 5,
            rowspan: 1,
            column: Some(2),
            row: Some(3),
        };
        let (places, rows) = place(&[spec], 3);
        assert_eq!(
            places[0],
            Place {
                column: 1,
                row: 2,
                colspan: 2,
                rowspan: 1
            }
        );
        assert_eq!(rows, 3);
    }

    #[test]
    fn placement_is_total() {
        let spec = CellSpec {
            colspan: 0,
            rowspan: 0,
            column: Some(0),
            row: Some(0),
        };
        let (places, rows) = place(&[spec], 3);
        assert_eq!(
            places[0],
            Place {
                column: 0,
                row: 0,
                colspan: 1,
                rowspan: 1
            }
        );
        assert_eq!(rows, 1);
    }

    #[test]
    fn track_lists() {
        use folio_component::{Name, Ratio, Scalar};
        let name = |n: &str| Name::new(n).unwrap();
        let value = Value::Array(EcoVec::from([
            Value::Length(pt(10.0)),
            Value::Call(
                name("repeat"),
                EcoVec::from([Value::Int(2), Value::Fraction(Scalar::new(1.0))]),
            ),
            Value::Call(
                name("minmax"),
                EcoVec::from([Value::Auto, Value::Length(pt(40.0))]),
            ),
            Value::Ratio(Ratio::new(0.5)),
        ]));
        let tracks = parse_tracks(&value, pt(10.0), pt(200.0)).unwrap();
        assert_eq!(
            tracks,
            [
                Track::fixed(pt(10.0)),
                Track::fr(1.0),
                Track::fr(1.0),
                Track {
                    min: None,
                    max: Grow::Fixed(pt(40.0))
                },
                Track::fixed(pt(100.0)),
            ]
        );
        assert_eq!(
            parse_tracks(&Value::Int(3), pt(10.0), pt(1.0))
                .unwrap()
                .len(),
            3
        );
        assert!(parse_tracks(&Value::Auto, pt(10.0), pt(1.0)).is_none());
    }

    proptest! {
        /// Auto-flow places every cell inside the grid's columns, and no
        /// two cells it places cover the same place.
        #[test]
        fn placement(columns in 1..6usize, spans in prop::collection::vec((1..4usize, 1..3usize), 0..20)) {
            let specs: Vec<CellSpec> = spans
                .iter()
                .map(|&(colspan, rowspan)| CellSpec { colspan, rowspan, column: None, row: None })
                .collect();
            let (places, rows) = place(&specs, columns);
            let mut seen = std::collections::HashSet::new();
            for p in &places {
                prop_assert!(p.column + p.colspan <= columns);
                prop_assert!(p.row + p.rowspan <= rows);
                for r in p.row..p.row + p.rowspan {
                    for c in p.column..p.column + p.colspan {
                        prop_assert!(seen.insert((r, c)));
                    }
                }
            }
        }
    }
}
