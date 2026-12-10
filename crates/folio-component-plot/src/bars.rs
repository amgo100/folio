//! Bar charts and histograms (SPEC §13.3): the rows a bar series reads,
//! the bins of a histogram, and the rectangles of their bars, in the
//! coordinates of the data.

use ecow::{EcoString, EcoVec};
use folio_component::{Graphic, Instance, Value};

use crate::draw::{MAX_ROWS, number};

/// The most bins a histogram has.
const MAX_BINS: usize = 1_000;
/// The part of the room between two neighbouring x values that the bars at
/// one of them fill together.
const BAR_FILL: f64 = 0.8;

/// Where a bar stands along x: at a number, or at a category, a value a
/// column gives as text.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum BarX {
    /// A number on a numeric axis.
    Num(f64),
    /// A category, set at its place among the plot's categories.
    Cat(EcoString),
}

/// A bar of a bar series: where it stands and how tall it is.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BarRow {
    pub x: BarX,
    pub y: f64,
    /// Its x as the data writes it, its name where the plot's x axis is
    /// of categories.
    pub label: EcoString,
}

/// A bar's rectangle in the data's coordinates, inside its series.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Bar {
    /// The series, by its place among the plot's children.
    pub series: usize,
    pub x: (f64, f64),
    pub y: (f64, f64),
}

/// The cells of the columns `wanted` names in each row of `data`: rows of
/// dictionaries by key, rows of arrays by the column a header row names,
/// or else by the column's place. Each wanted column is a field of the
/// series that may name it, the key read where it names none, and the
/// column read where it names none. A header row is one where the series
/// names a column, or one `header` takes for one. `None` where the data is
/// no rows, or names a column the data lacks, each with a warning.
fn table(
    series: &Instance,
    data: &Value,
    at: usize,
    out: &mut Graphic,
    wanted: &[(&str, &str, usize)],
    header: impl Fn(&[Value]) -> bool,
) -> Option<Vec<Vec<Option<Value>>>> {
    let Value::Array(rows) = data else {
        out.problem(
            Some(at),
            "a series' `data` is rows of values, such as `csv(..)` reads",
        );
        return None;
    };
    let named = |field: &str| match series.field(field) {
        Some(Value::Str(name)) => Some(name.clone()),
        _ => None,
    };
    if rows.len() > MAX_ROWS {
        out.problem(
            Some(at),
            format!("a series reads at most {MAX_ROWS} rows of data, so the rest are left out"),
        );
    }
    // Rows of dictionaries, by key.
    if rows.first().is_some_and(|r| matches!(r, Value::Dict(_))) {
        let keys: Vec<EcoString> = wanted
            .iter()
            .map(|(field, key, _)| named(field).unwrap_or_else(|| (*key).into()))
            .collect();
        return Some(
            rows.iter()
                .take(MAX_ROWS)
                .map(|row| {
                    keys.iter()
                        .map(|k| match row {
                            Value::Dict(pairs) => pairs
                                .iter()
                                .find(|(n, _)| n.as_str() == k.as_str())
                                .map(|(_, v)| v.clone()),
                            _ => None,
                        })
                        .collect()
                })
                .collect(),
        );
    }
    let cells = |row: &Value| -> EcoVec<Value> {
        match row {
            Value::Array(cells) => cells.clone(),
            _ => EcoVec::new(),
        }
    };
    let first = rows.first().map(cells).unwrap_or_default();
    let has_header = !first.is_empty()
        && (wanted.iter().any(|(field, _, _)| named(field).is_some()) || header(&first));
    let mut columns = Vec::with_capacity(wanted.len());
    for (field, _, fallback) in wanted {
        match named(field) {
            Some(name) => {
                let found = has_header
                    .then(|| {
                        first
                            .iter()
                            .position(|c| matches!(c, Value::Str(s) if s.trim() == name.as_str()))
                    })
                    .flatten();
                let Some(found) = found else {
                    out.problem(
                        Some(at),
                        format!("the data has no column `{name}` in its first row"),
                    );
                    return None;
                };
                columns.push(found);
            }
            None => columns.push(*fallback),
        }
    }
    let skip = usize::from(has_header);
    Some(
        rows.iter()
            .skip(skip)
            .take(MAX_ROWS)
            .map(|row| {
                let cells = cells(row);
                columns.iter().map(|&c| cells.get(c).cloned()).collect()
            })
            .collect(),
    )
}

/// Whether a cell holds nothing: missing, `none` or blank text.
fn empty(cell: &Option<Value>) -> bool {
    match cell {
        None | Some(Value::None) => true,
        Some(Value::Str(s)) => s.trim().is_empty(),
        _ => false,
    }
}

/// The bars of a bar series: each row's x, a number or a category, and
/// its height. Rows without a height, or without an x, are left out with
/// a warning; blank rows silently.
pub(crate) fn bar_rows(
    series: &Instance,
    data: &Value,
    at: usize,
    out: &mut Graphic,
) -> Vec<BarRow> {
    // A first row whose height is no number is a header.
    let header = |first: &[Value]| first.get(1).is_some_and(|c| number(c).is_none());
    let Some(rows) = table(
        series,
        data,
        at,
        out,
        &[("x", "x", 0), ("y", "y", 1)],
        header,
    ) else {
        return Vec::new();
    };
    let mut bars = Vec::new();
    let mut bad = 0;
    for row in rows {
        let (x, y) = (&row[0], &row[1]);
        if empty(x) && empty(y) {
            continue;
        }
        let height = y.as_ref().and_then(number).filter(|h| h.is_finite());
        let label: EcoString = match x {
            Some(Value::Str(s)) => s.trim().into(),
            Some(Value::Int(n)) => n.to_string().into(),
            Some(Value::Number(v)) => v.get().to_string().into(),
            _ => EcoString::new(),
        };
        let x = match x {
            Some(Value::Str(s))
                if number(&Value::Str(s.clone())).is_none() && !s.trim().is_empty() =>
            {
                Some(BarX::Cat(s.trim().into()))
            }
            Some(v) => number(v).filter(|x| x.is_finite()).map(BarX::Num),
            None => None,
        };
        match (x, height) {
            (Some(x), Some(y)) => bars.push(BarRow { x, y, label }),
            _ => bad += 1,
        }
    }
    if bad > 0 {
        out.problem(
            Some(at),
            format!(
                "{bad} of the data's rows have no bar, an x and a height, so they are left out"
            ),
        );
    }
    bars
}

/// The values a histogram counts: the column `x` names, or the first.
pub(crate) fn histogram_values(
    series: &Instance,
    data: &Value,
    at: usize,
    out: &mut Graphic,
) -> Vec<f64> {
    let header = |first: &[Value]| first.first().is_some_and(|c| number(c).is_none());
    let Some(rows) = table(series, data, at, out, &[("x", "x", 0)], header) else {
        return Vec::new();
    };
    let mut values = Vec::new();
    let mut bad = 0;
    for row in rows {
        if empty(&row[0]) {
            continue;
        }
        match row[0].as_ref().and_then(number).filter(|v| v.is_finite()) {
            Some(v) => values.push(v),
            None => bad += 1,
        }
    }
    if bad > 0 {
        out.problem(
            Some(at),
            format!("{bad} of the data's values are not numbers, so the histogram leaves them out"),
        );
    }
    values
}

/// How a histogram's values are binned: `bins: 8` equal bins across the
/// values, `bin-width: 5` bins of that width from a multiple of it, or
/// `bins: (0, 10, 20, 40)` the edges of bins of any widths.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Bins {
    Count(usize),
    Width(f64),
    Edges(Vec<f64>),
}

/// The bins a histogram series asks for; ten equal bins where it asks for
/// none, and where what it gives is not a bin.
pub(crate) fn bins(series: &Instance, at: usize, out: &mut Graphic) -> Bins {
    if let Some(width) = series.field("bin-width").and_then(number) {
        if width.is_finite() && width > 0.0 {
            return Bins::Width(width);
        }
        out.problem(
            Some(at),
            "`bin-width` is the width of a bin, a number above 0",
        );
    }
    match series.field("bins") {
        None | Some(Value::None) => Bins::Count(10),
        Some(Value::Int(n)) if (1..=MAX_BINS as i64).contains(n) => Bins::Count(*n as usize),
        Some(Value::Array(given)) => {
            let edges: Vec<f64> = given.iter().filter_map(number).collect();
            if edges.len() == given.len()
                && edges.len() >= 2
                && edges.len() <= MAX_BINS + 1
                && edges.iter().all(|e| e.is_finite())
                && edges.windows(2).all(|w| w[0] < w[1])
            {
                Bins::Edges(edges)
            } else {
                out.problem(
                    Some(at),
                    "`bins` as a list is the edges of the bins, at least two numbers, each \
                     greater than the one before",
                );
                Bins::Count(10)
            }
        }
        Some(_) => {
            out.problem(
                Some(at),
                format!(
                    "`bins` is how many bins, from 1 to {MAX_BINS}, or the list of their edges"
                ),
            );
            Bins::Count(10)
        }
    }
}

/// A histogram of `values`: each bin's edges and its height, the count of
/// values in it (a value on an edge in the bin above, the last bin's upper
/// edge in the last bin), or with `density` its frequency density, the
/// count over the bin's width. Values outside given edges are left out,
/// with a warning.
pub(crate) fn histogram(
    values: &[f64],
    bins: &Bins,
    density: bool,
    at: usize,
    out: &mut Graphic,
) -> Vec<(f64, f64, f64)> {
    let lo = values.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let edges: Vec<f64> = match bins {
        Bins::Edges(edges) => edges.clone(),
        _ if !(lo.is_finite() && hi.is_finite()) => return Vec::new(),
        Bins::Count(n) => {
            let n = *n;
            let (lo, hi) = if hi > lo {
                (lo, hi)
            } else {
                (lo - 0.5, lo + 0.5)
            };
            // The first and last edges exactly the least and greatest
            // values, so that rounding leaves neither out.
            (0..=n)
                .map(|k| match k {
                    0 => lo,
                    k if k == n => hi,
                    k => lo + (hi - lo) * (k as f64) / (n as f64),
                })
                .collect()
        }
        Bins::Width(w) => {
            // From the multiple of the width at or below the least value
            // (lowered where rounding puts it above), to past the greatest.
            let mut k = (lo / w).floor();
            while k * w > lo {
                k -= 1.0;
            }
            let mut edges = vec![k * w];
            loop {
                let last = *edges.last().expect("an edge");
                if last > hi && edges.len() >= 2 {
                    break;
                }
                if edges.len() > MAX_BINS {
                    out.problem(
                        Some(at),
                        format!(
                            "this histogram would have more than {MAX_BINS} bins; make \
                             `bin-width` larger"
                        ),
                    );
                    return Vec::new();
                }
                k += 1.0;
                let next = k * w;
                if next <= last {
                    out.problem(
                        Some(at),
                        "the values are too large for bins this narrow; make `bin-width` larger",
                    );
                    return Vec::new();
                }
                edges.push(next);
            }
            edges
        }
    };
    let mut counts = vec![0usize; edges.len() - 1];
    let last = counts.len() - 1;
    let mut outside = 0;
    for &v in values {
        let place = edges.partition_point(|e| *e <= v);
        match place {
            0 => outside += 1,
            p if p < edges.len() => counts[p - 1] += 1,
            // On the last edge: in the last bin.
            _ if v == edges[edges.len() - 1] => counts[last] += 1,
            _ => outside += 1,
        }
    }
    if outside > 0 {
        out.problem(
            Some(at),
            format!("{outside} of the data's values lie outside the bins, so the histogram leaves them out"),
        );
    }
    edges
        .windows(2)
        .zip(counts)
        .map(|(e, count)| {
            let height = if density {
                count as f64 / (e[1] - e[0])
            } else {
                count as f64
            };
            (e[0], e[1], height)
        })
        .collect()
}

/// A bar series as the plot lays its bars out: its place among the plot's
/// children, its bars, and whether it stacks.
pub(crate) struct BarSeries<'a> {
    pub at: usize,
    pub rows: &'a [BarRow],
    pub stack: bool,
    /// Whether every variant shows it, so that it takes a place among
    /// the bars (SPEC §6.4).
    pub shaping: bool,
}

/// Where each x stands: a number as it is, a category at its place among
/// `categories`.
fn position(row: &BarRow, categories: &[EcoString]) -> Option<f64> {
    if categories.is_empty() {
        return match row.x {
            BarX::Num(v) => Some(v),
            BarX::Cat(_) => None,
        };
    }
    // On an axis of categories every x is one, by its name: grades `U`,
    // `4`, `5` alike.
    categories
        .iter()
        .position(|k| *k == row.label)
        .map(|p| p as f64)
}

/// The room between the closest two x values the bars stand at, which the
/// bars at one x fill a part of: 1 between categories, and 1 where there
/// is only one x.
pub(crate) fn spacing(series: &[BarSeries<'_>], categories: &[EcoString]) -> f64 {
    if !categories.is_empty() {
        return 1.0;
    }
    // The series every variant shows set it, where any has bars.
    let any = series.iter().any(|s| s.shaping && !s.rows.is_empty());
    let mut xs: Vec<f64> = series
        .iter()
        .filter(|s| s.shaping || !any)
        .flat_map(|s| s.rows.iter().filter_map(|r| position(r, categories)))
        .collect();
    xs.sort_by(f64::total_cmp);
    xs.dedup();
    xs.windows(2)
        .map(|w| w[1] - w[0])
        .filter(|d| *d > 0.0)
        .fold(None, |m: Option<f64>, d| Some(m.map_or(d, |m| m.min(d))))
        .unwrap_or(1.0)
}

/// Whether the series every variant shows stack, so that a series for some
/// variants that stacks has their place to stand on.
pub(crate) fn shaping_stack(series: &[BarSeries<'_>]) -> bool {
    series.iter().any(|s| s.shaping && s.stack)
}

/// The bars of a plot's bar series: at each x, the series side by side in
/// the order written, those that stack one slot together, each on the
/// one before it (a bar below zero below the ones before it that are).
/// Only the series every variant shows take places, so that a series for
/// some variants leaves no gap where a variant hides it (SPEC §6.4): one
/// that stacks stands on the stack of those, where they stack, and any
/// other stands across the whole room at its x.
pub(crate) fn layout(series: &[BarSeries<'_>], categories: &[EcoString]) -> Vec<Bar> {
    let room = spacing(series, categories) * BAR_FILL;
    // The slots: each series every variant shows that does not stack, and
    // one for those that stack, at the place of the first of them.
    let mut slots: Vec<Vec<usize>> = Vec::new();
    let mut stack_slot: Option<usize> = None;
    for (k, s) in series.iter().enumerate().filter(|(_, s)| s.shaping) {
        if s.stack {
            match stack_slot {
                Some(slot) => slots[slot].push(k),
                None => {
                    stack_slot = Some(slots.len());
                    slots.push(vec![k]);
                }
            }
        } else {
            slots.push(vec![k]);
        }
    }
    // Then those for some variants: on the stack where they stack and
    // there is one, else across the room.
    let mut across: Vec<usize> = Vec::new();
    for (k, s) in series.iter().enumerate().filter(|(_, s)| !s.shaping) {
        match (s.stack, stack_slot) {
            (true, Some(slot)) => slots[slot].push(k),
            _ => across.push(k),
        }
    }
    let width = room / slots.len().max(1) as f64;
    let mut bars = Vec::new();
    let places = slots
        .iter()
        .enumerate()
        .map(|(slot, members)| (-room / 2.0 + width * slot as f64, width, members.clone()))
        .chain(across.into_iter().map(|k| (-room / 2.0, room, vec![k])));
    for (left, width, mut members) in places {
        // In a stack, the series every variant shows first, so that one
        // for some variants stands on top and moves none of them.
        members.sort_by_key(|&k| !series[k].shaping);
        // The tops of the stack so far at each x, above and below zero.
        let mut tops: Vec<(f64, f64, f64)> = Vec::new();
        for &k in &members {
            let s = &series[k];
            for row in s.rows {
                let Some(x) = position(row, categories) else {
                    continue;
                };
                let base = match tops.iter_mut().find(|t| t.0 == x) {
                    Some(t) => t,
                    None => {
                        tops.push((x, 0.0, 0.0));
                        tops.last_mut().expect("just pushed")
                    }
                };
                let (from, to) = if row.y >= 0.0 {
                    let from = base.1;
                    base.1 += row.y;
                    (from, base.1)
                } else {
                    let from = base.2;
                    base.2 += row.y;
                    (base.2, from)
                };
                bars.push(Bar {
                    series: s.at,
                    x: (x + left, x + left + width),
                    y: (from, to),
                });
            }
        }
    }
    bars
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(values: &[(f64, f64)]) -> Vec<BarRow> {
        values
            .iter()
            .map(|&(x, y)| BarRow {
                x: BarX::Num(x),
                y,
                label: EcoString::new(),
            })
            .collect()
    }

    #[test]
    fn histograms_count_and_take_density() {
        let mut g = Graphic::new();
        let values = [1.0, 2.0, 2.5, 4.0, 10.0, 39.0, 40.0];
        let bins = Bins::Edges(vec![0.0, 10.0, 20.0, 40.0]);
        let h = histogram(&values, &bins, false, 0, &mut g);
        // 10 is in the bin above it; 40, the last edge, in the last bin.
        assert_eq!(h, [(0.0, 10.0, 4.0), (10.0, 20.0, 1.0), (20.0, 40.0, 2.0)]);
        let d = histogram(&values, &bins, true, 0, &mut g);
        assert_eq!(d[2], (20.0, 40.0, 0.1));
        assert!(g.problems.is_empty());

        let h = histogram(&[0.5, 1.5, 7.0], &Bins::Width(5.0), false, 0, &mut g);
        assert_eq!(h, [(0.0, 5.0, 2.0), (5.0, 10.0, 1.0)]);
        let h = histogram(
            &[0.0, 1.0, 2.0, 3.0, 4.0],
            &Bins::Count(2),
            false,
            0,
            &mut g,
        );
        assert_eq!(h, [(0.0, 2.0, 2.0), (2.0, 4.0, 3.0)]);

        let h = histogram(&[-1.0, 5.0], &bins, false, 0, &mut g);
        assert_eq!(h[0].2, 1.0);
        assert!(g.problems[0].message.contains("outside the bins"));
    }

    #[test]
    fn bars_stand_side_by_side_or_stack() {
        let a = rows(&[(1.0, 2.0), (2.0, 3.0)]);
        let b = rows(&[(1.0, 1.0), (2.0, -1.0)]);
        let side = layout(
            &[
                BarSeries {
                    at: 0,
                    rows: &a,
                    stack: false,
                    shaping: true,
                },
                BarSeries {
                    at: 1,
                    rows: &b,
                    stack: false,
                    shaping: true,
                },
            ],
            &[],
        );
        // Spacing 1, the pair filling 0.8 of it.
        assert_eq!(side[0].x, (0.6, 1.0));
        assert_eq!(side[2].x, (1.0, 1.4));
        let stacked = layout(
            &[
                BarSeries {
                    at: 0,
                    rows: &a,
                    stack: true,
                    shaping: true,
                },
                BarSeries {
                    at: 1,
                    rows: &b,
                    stack: true,
                    shaping: true,
                },
            ],
            &[],
        );
        assert_eq!(stacked[2].y, (2.0, 3.0));
        // A bar below zero stands below zero, not on the one above it.
        assert_eq!(stacked[3].y, (-1.0, 0.0));
        assert_eq!(stacked[0].x, stacked[2].x);
    }

    #[test]
    fn categories_stand_at_their_places() {
        let a = vec![
            BarRow {
                x: BarX::Cat("red".into()),
                y: 3.0,
                label: "red".into(),
            },
            BarRow {
                x: BarX::Cat("blue".into()),
                y: 5.0,
                label: "blue".into(),
            },
        ];
        let cats: Vec<EcoString> = vec!["blue".into(), "red".into()];
        let bars = layout(
            &[BarSeries {
                at: 0,
                rows: &a,
                stack: false,
                shaping: true,
            }],
            &cats,
        );
        assert!((bars[0].x.0 - 0.6).abs() < 1e-12 && (bars[0].x.1 - 1.4).abs() < 1e-12);
        assert!((bars[1].x.0 + 0.4).abs() < 1e-12);
    }

    /// Rounding leaves no value outside equal bins or bins of a width, all
    /// values alike make one bin, and a list of edges with something other
    /// than numbers, or too many bins, is warned of.
    #[test]
    fn bins_hold_every_value() {
        let mut g = Graphic::new();
        let h = histogram(&[1.963, 3.0, 5.959], &Bins::Count(7), false, 0, &mut g);
        assert_eq!(h.iter().map(|b| b.2).sum::<f64>(), 3.0);
        let h = histogram(&[49.98, 49.98], &Bins::Width(0.01), false, 0, &mut g);
        assert_eq!(h.iter().map(|b| b.2).sum::<f64>(), 2.0);
        assert!(g.problems.is_empty(), "{:?}", g.problems);

        let h = histogram(&[0.0, 5000.0], &Bins::Width(1.0), false, 0, &mut g);
        assert!(h.is_empty());
        assert!(g.problems[0].message.contains("more than"));

        let mut g = Graphic::new();
        let mut series = Instance::new(
            folio_component::QualifiedName::new("plot.series").unwrap(),
            folio_component::Location::DETACHED,
        );
        series.fields = [(
            folio_component::Name::new("bins").unwrap(),
            Value::Array(
                [Value::Int(0), Value::Auto, Value::Int(40)]
                    .into_iter()
                    .collect(),
            ),
        )]
        .into_iter()
        .collect();
        assert_eq!(bins(&series, 0, &mut g), Bins::Count(10));
        assert_eq!(g.problems.len(), 1);
    }

    /// A series for some variants takes no place among the bars: the bars
    /// every variant shows stand as they would without it, and it stands
    /// across the room, or on top of their stack.
    #[test]
    fn a_series_for_some_variants_leaves_no_gap() {
        let a = rows(&[(1.0, 2.0)]);
        let b = rows(&[(1.0, 1.0)]);
        let series = |shaping_b: bool, stack: bool| {
            layout(
                &[
                    BarSeries {
                        at: 1,
                        rows: &b,
                        stack,
                        shaping: shaping_b,
                    },
                    BarSeries {
                        at: 0,
                        rows: &a,
                        stack,
                        shaping: true,
                    },
                ],
                &[],
            )
        };
        let alone = layout(
            &[BarSeries {
                at: 0,
                rows: &a,
                stack: false,
                shaping: true,
            }],
            &[],
        );
        let side = series(false, false);
        let a_bar = side.iter().find(|b| b.series == 0).unwrap();
        assert_eq!(a_bar.x, alone[0].x);
        let stacked = series(false, true);
        let a_bar = stacked.iter().find(|b| b.series == 0).unwrap();
        let b_bar = stacked.iter().find(|b| b.series == 1).unwrap();
        // Written first, it still stands on top.
        assert_eq!(a_bar.y, (0.0, 2.0));
        assert_eq!(b_bar.y, (2.0, 3.0));
    }

    /// A series for some variants that stacks, written before the series
    /// every variant shows, moves none of them.
    #[test]
    fn order_leaves_no_gap() {
        let a = rows(&[(1.0, 2.0)]);
        let b = rows(&[(1.0, 1.0)]);
        let c = rows(&[(1.0, 3.0)]);
        let bars = layout(
            &[
                BarSeries {
                    at: 0,
                    rows: &c,
                    stack: true,
                    shaping: false,
                },
                BarSeries {
                    at: 1,
                    rows: &a,
                    stack: false,
                    shaping: true,
                },
                BarSeries {
                    at: 2,
                    rows: &b,
                    stack: true,
                    shaping: true,
                },
            ],
            &[],
        );
        let x = |series: usize| bars.iter().find(|b| b.series == series).unwrap().x;
        // Two slots, A first and the stack second; C on top of B.
        assert_eq!(x(1), (0.6, 1.0));
        assert_eq!(x(2), (1.0, 1.4));
        assert_eq!(x(0), x(2));
        assert_eq!(bars.iter().find(|b| b.series == 0).unwrap().y, (1.0, 4.0));
    }
}
