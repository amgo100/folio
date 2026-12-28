//! Drawing a plot (SPEC §13.3): its axes, gridlines and series, in the
//! coordinates of its data.

use ecow::{EcoString, EcoVec};
use folio_component::{
    AxisTitle, AxisTitleForm, Geometry, Graphic, GraphicCx, GraphicItem, GraphicPoint, GridLevel,
    Instance, LabelText, Name, Primitive, Value,
};

use crate::GRID_LEVELS;
use crate::bars::{self, Bar, BarRow, BarSeries, BarX};
use crate::fits;
use crate::{
    AXIS_STYLE, AXIS_TITLE_FORM, ERRORBAR, FIT, GRIDLINE, LEGEND, POINT, SERIES, SHOW_EQUATION,
};

/// The number of intervals a function is first sampled at, before the
/// intervals where it bends are halved.
const FIRST_SAMPLES: usize = 64;
/// How many times an interval may be halved: an interval of the first
/// samples halved this often is a 65,536th of the domain.
const MAX_DEPTH: u32 = 10;
/// The most samples a function series takes beyond its first ones, so that
/// a function that never settles (`sin(1/x)` near 0) stays within a bound,
/// well below the core's limit on samples per child.
const MAX_REFINED: usize = 4096;
/// The width of the widest plot the sampling is fine enough for, in
/// points: wider than a 16:9 slide (960pt). The generator draws before
/// layout, so the plot's own size is not known yet; a narrower plot is
/// sampled more finely than it needs.
const REFERENCE_WIDTH: f64 = 1000.0;
/// How far, in points on a plot [`REFERENCE_WIDTH`] wide, a function may
/// stray from the straight line between two samples before the interval
/// is halved: a tenth of a point, below what print or a screen shows.
const TOLERANCE_PT: f64 = 0.1;
/// The smallest step, in points on a plot [`REFERENCE_WIDTH`] wide, that
/// halving tests for a jump: a smaller one drawn as a line looks the same.
const JUMP_PT: f64 = 0.5;
/// How many halvings in a row must leave a step whole before it is taken
/// for a jump: the half that holds it keeps most of the interval's rise
/// each time, and at the last level still [`JUMP_KEPT`] of the rise it had
/// when the run began. A smooth function's rise halves with its interval;
/// one with an upright tangent, such as a cube root at 0, keeps a fixed
/// share of it each time (`2^(-1/3)`), so over these levels it loses more
/// than a jump does.
const JUMP_LEVELS: u8 = 4;
/// The share of a step's rise that halving must keep over
/// [`JUMP_LEVELS`] halvings for the step to be a jump.
const JUMP_KEPT: f64 = 0.9;
/// About how many intervals an axis is divided into by its ticks.
const TICK_INTERVALS: f64 = 6.0;
/// How far an axis runs past its range, as a part of it.
const OVERHANG: f64 = 0.06;
/// The most squares a plot drawn to `square` has across or up: 2 m.
const MAX_SQUARES: f64 = 100.0;
/// The most parts minor ticks divide one of the plot's squares into.
const MAX_PARTS: f64 = 10.0;
/// The size of the frame a plot is drawn in, in the drawing's own units:
/// its axes' ranges with their overhang, whatever the data's units.
const FRAME: (f64, f64) = (150.0, 100.0);
/// The most rows of data a series reads.
pub(crate) const MAX_ROWS: usize = 10_000;

/// An axis as a plot's field gives it.
#[derive(Debug, Clone, Default, PartialEq)]
struct AxisSpec {
    min: Option<f64>,
    max: Option<f64>,
    title: Option<AxisTitle>,
}

/// A measured point of a data series, with its errors.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Datum {
    /// The point.
    p: GraphicPoint,
    /// Its error along x: a bar from `x - e` to `x + e`.
    ex: Option<f64>,
    /// Its error along y.
    ey: Option<f64>,
}

impl Datum {
    /// The x values its point and error bar reach.
    fn xs(&self) -> [f64; 2] {
        let e = self.ex.unwrap_or(0.0);
        [self.p.0 - e, self.p.0 + e]
    }

    /// The y values its point and error bar reach.
    fn ys(&self) -> [f64; 2] {
        let e = self.ey.unwrap_or(0.0);
        [self.p.1 - e, self.p.1 + e]
    }
}

/// A series' points, by kind.
enum Points {
    /// Measured points.
    Data(Vec<Datum>),
    /// Bars, each at an x, and whether they stack.
    Bars(Vec<BarRow>, bool),
    /// The bins of a histogram: each one's edges and height.
    Histogram(Vec<(f64, f64, f64)>),
    /// A function, sampled over its domain later, when the plot's range
    /// is known.
    Function(Option<(f64, f64)>),
}

/// Draws a plot: gridlines, then its axes, then a line through each
/// series, in a frame of 150 by 100 units that its axes' ranges span.
pub fn draw(plot: &Instance, cx: &mut dyn GraphicCx) -> Graphic {
    draw_at(plot, cx, true).unwrap_or_else(|| {
        // Its ranges were rounded out to its squares: drawn again without.
        let mut out = draw_at(plot, cx, false).unwrap_or_default();
        out.problem(
            None,
            format!(
                "this plot would be more than {MAX_SQUARES} squares across, so its `square` is \
                 left out; make its squares worth more"
            ),
        );
        out
    })
}

/// Draws a plot, to the scale its `square` gives where `squared`; `None`
/// where that is of too many squares.
fn draw_at(plot: &Instance, cx: &mut dyn GraphicCx, squared: bool) -> Option<Graphic> {
    let mut out = Graphic::new();
    let x = axis_spec(plot.field("x"), "x", &mut out);
    let y = axis_spec(plot.field("y"), "y", &mut out);

    // Each child that is a series, by its place among the plot's children.
    let series: Vec<(usize, &Instance)> = plot
        .children()
        .enumerate()
        .filter(|(_, c)| c.name.name.as_str() == SERIES)
        .collect();
    let found = read_series(&series, &mut out);
    let shapes = shaping_series(&found, (&x, &y), cx, &mut out);
    let contents = Contents::new(found, shapes, &mut out);
    let paper = Paper::new(plot, cx, &contents.categories, squared, &mut out);

    let xs = x_range(&x, &contents, &paper, &mut out);
    let (sampled, ys) = sample_functions(cx, &contents, xs, &y, &paper, &mut out);
    let frame = Frame::new(xs, ys);
    if !frame.drawable() {
        out.problem(None, "the plot's values are too large to draw");
        return Some(out);
    }
    if paper.too_many_squares(&frame) {
        return None;
    }
    paper.set_unit(&frame, &mut out);

    let ticks = Ticks::new(&contents, &paper, &frame);
    draw_grid(&ticks, &frame, &mut out);
    let foot = draw_axes(cx, (&x, &y), ticks, &contents, &paper, &frame, &mut out);
    draw_categories(&contents.categories, foot, &frame, &mut out);

    warn_of_cut_series(&contents, &sampled, &frame, &mut out);
    // The fits are drawn after the series, but their warnings come first.
    let (fit_items, fits_drawn) = fit_curves(
        plot,
        &series,
        &contents.found,
        cx,
        (&x, &y),
        &frame,
        &mut out,
    );
    draw_series(&contents, &sampled, &frame, &mut out);
    for item in fit_items {
        out.push(item);
    }
    draw_legend(plot, fits_drawn, &frame, &mut out);
    Some(out)
}

/// What each series of a plot draws, by the series' place among the plot's
/// children; a series with nothing to draw is left out with a warning.
fn read_series(series: &[(usize, &Instance)], out: &mut Graphic) -> Vec<(usize, Points)> {
    let mut found: Vec<(usize, Points)> = Vec::new();
    for &(i, s) in series {
        let kind = match s.field("kind") {
            Some(Value::Str(kind)) => kind.as_str(),
            _ => "line",
        };
        let data = s.field("data").filter(|d| **d != Value::None);
        let points = match (kind, data) {
            ("bar", Some(data)) => {
                let stack = matches!(s.field("stack"), Some(Value::Bool(true)));
                Points::Bars(bars::bar_rows(s, data, i, out), stack)
            }
            ("histogram", Some(data)) => {
                let values = bars::histogram_values(s, data, i, out);
                let bins = bars::bins(s, i, out);
                let density = matches!(s.field("density"), Some(Value::Bool(true)));
                Points::Histogram(bars::histogram(&values, &bins, density, i, out))
            }
            ("bar" | "histogram", None) => {
                out.problem(
                    Some(i),
                    format!("a `{kind}` series draws its `data`, which it has none of"),
                );
                continue;
            }
            (_, Some(data)) => Points::Data(data_points(s, data, i, out)),
            (_, None) => Points::Function(match s.field("domain") {
                Some(Value::Array(d)) => match d.as_slice() {
                    [a, b] => number(a).zip(number(b)),
                    _ => None,
                },
                _ => None,
            }),
        };
        found.push((i, points));
    }
    found
}

/// The series that shape the automatic ranges: those every variant
/// shows, so that a series only the mark scheme shows, its answer,
/// gives the paper's axes no hint of it (SPEC §6.4); all of them where
/// every series is for some variants.
fn shaping_series(
    found: &[(usize, Points)],
    (x, y): (&AxisSpec, &AxisSpec),
    cx: &mut dyn GraphicCx,
    out: &mut Graphic,
) -> Vec<usize> {
    let (some, every): (Vec<usize>, Vec<usize>) = found
        .iter()
        .map(|(i, _)| *i)
        .partition(|&i| cx.in_some_variants(i));
    if !every.is_empty() {
        return every;
    }
    let automatic = [x.min, x.max, y.min, y.max].iter().any(Option::is_none);
    if !some.is_empty() && automatic {
        out.problem(
            None,
            "every series of this plot is for some variants, so its automatic \
             ranges come from them in every variant; give the plot `x` and `y` \
             ranges so that its axes show nothing of a series a variant hides",
        );
    }
    some
}

/// What a plot draws, in the coordinates of its data.
struct Contents {
    /// What each series draws, by its place among the plot's children.
    found: Vec<(usize, Points)>,
    /// The series that shape the automatic ranges ([`shaping_series`]).
    shapes: Vec<usize>,
    /// The categories of the x axis, in the order the series first name
    /// them; none where the axis is of numbers.
    categories: Vec<EcoString>,
    /// The bars of the bar series and histograms; bars at categories
    /// stand at their places among the plot's categories.
    bars: Vec<Bar>,
}

impl Contents {
    /// Places the bars of the series in `found`, and leaves out the series
    /// at numbers of a plot whose x axis is of categories.
    fn new(mut found: Vec<(usize, Points)>, shapes: Vec<usize>, out: &mut Graphic) -> Self {
        let categories = categories(&found, &shapes);
        let categorical = !categories.is_empty();
        let bar_series: Vec<BarSeries<'_>> = found
            .iter()
            .filter_map(|(i, p)| match p {
                Points::Bars(rows, stack) => Some(BarSeries {
                    at: *i,
                    rows,
                    stack: *stack,
                    shaping: shapes.contains(i),
                }),
                _ => None,
            })
            .collect();
        for s in &bar_series {
            if categorical && s.rows.iter().any(|r| !categories.contains(&r.label)) {
                out.problem(
                    Some(s.at),
                    "this bar series, for some variants, names categories the series every \
                     variant shows do not, so its bars there are left out",
                );
            }
            if !s.shaping && !(s.stack && bars::shaping_stack(&bar_series)) {
                out.problem(
                    Some(s.at),
                    "this bar series is for some variants, so the bars every variant shows \
                     leave no room beside them for it, and it stands across their places; give \
                     it `stack: true` to stand on them instead",
                );
            }
        }
        let mut bars = bars::layout(&bar_series, &categories);
        if categorical {
            found.retain(|(i, p)| {
                let stays = matches!(p, Points::Bars(..));
                if !stays {
                    out.problem(
                        Some(*i),
                        "this series stands at numbers, and the plot's x axis is of categories, \
                         so it is left out",
                    );
                }
                stays
            });
        }
        for (i, p) in &found {
            if let Points::Histogram(bins) = p {
                bars.extend(bins.iter().map(|&(lo, hi, h)| Bar {
                    series: *i,
                    x: (lo, hi),
                    y: (0.0, h),
                }));
            }
        }
        Self {
            found,
            shapes,
            categories,
            bars,
        }
    }

    /// Whether the series at `i` shapes the automatic ranges.
    fn shaping(&self, i: usize) -> bool {
        self.shapes.contains(&i)
    }

    /// The bars of the series at `i`.
    fn bars_of(&self, i: usize) -> impl Iterator<Item = &Bar> {
        self.bars.iter().filter(move |b| b.series == i)
    }

    /// The bars of the series that shape the ranges.
    fn shaping_bars(&self) -> impl Iterator<Item = &Bar> {
        self.bars.iter().filter(|b| self.shaping(b.series))
    }

    /// The x values of what shapes the x range: the data with its error
    /// bars, the functions' domains and the bars.
    fn x_values(&self) -> Vec<f64> {
        self.found
            .iter()
            .filter(|(i, _)| self.shaping(*i))
            .flat_map(|(_, p)| match p {
                Points::Data(points) => points.iter().flat_map(Datum::xs).collect::<Vec<_>>(),
                Points::Function(Some((a, b))) => vec![*a, *b],
                Points::Function(None) | Points::Bars(..) | Points::Histogram(_) => Vec::new(),
            })
            .chain(self.shaping_bars().flat_map(|b| [b.x.0, b.x.1]))
            .collect()
    }

    /// The y values of what stands within the x range `xs`, of the series
    /// that shape the y range; of a function, those that do not run to a
    /// pole.
    fn y_values(&self, (x0, x1): (f64, f64), functions: &[Function]) -> Vec<f64> {
        let in_x = |p: GraphicPoint| p.0 >= x0 && p.0 <= x1;
        self.found
            .iter()
            .filter(|(i, _)| self.shaping(*i))
            .flat_map(|(_, p)| match p {
                Points::Data(points) => points
                    .iter()
                    .filter(|d| in_x(d.p))
                    .flat_map(Datum::ys)
                    .collect::<Vec<_>>(),
                Points::Function(_) | Points::Bars(..) | Points::Histogram(_) => Vec::new(),
            })
            .chain(self.shaping_bars().flat_map(|b| [b.y.0, b.y.1]))
            .chain(
                functions
                    .iter()
                    .filter(|f| self.shaping(f.series))
                    .flat_map(|f| steady(&f.refined, f.cap))
                    .filter(|p| in_x(*p))
                    .map(|p| p.1),
            )
            .collect()
    }
}

/// The categories of a plot's x axis, in the order its bar series first
/// name them; none where no bar stands at one. They, and the places of the
/// bars, come from the series every variant shows, so that a series for
/// some variants, such as the answer of a mark scheme, leaves no trace on
/// the axis or the spacing of the others (SPEC §6.4).
fn categories(found: &[(usize, Points)], shapes: &[usize]) -> Vec<EcoString> {
    let rows = || {
        found
            .iter()
            .filter(|(i, _)| shapes.contains(i))
            .filter_map(|(_, p)| match p {
                Points::Bars(rows, _) => Some(rows),
                _ => None,
            })
            .flatten()
    };
    let mut categories: Vec<EcoString> = Vec::new();
    if rows().any(|r| matches!(r.x, BarX::Cat(_))) {
        for row in rows() {
            if !categories.contains(&row.label) {
                categories.push(row.label.clone());
            }
        }
    }
    categories
}

/// The graph paper of a plot.
struct Paper {
    /// Its levels, the finest first (`grid-levels`).
    levels: EcoVec<GridLevel>,
    /// What a square of its coarsest level is worth along x and y, where
    /// the plot is drawn to scale ([`square`]).
    square: Option<(f64, f64)>,
}

impl Paper {
    /// The graph paper of `plot`, drawn to its `square` where `squared`.
    fn new(
        plot: &Instance,
        cx: &mut dyn GraphicCx,
        categories: &[EcoString],
        squared: bool,
        out: &mut Graphic,
    ) -> Self {
        let levels = match cx.property(None, GRID_LEVELS) {
            Some(value) => GridLevel::list(&value).unwrap_or_default(),
            None => EcoVec::new(),
        };
        let square = squared
            .then(|| square(plot, categories, &levels, out))
            .flatten();
        Self { levels, square }
    }

    /// What a square is worth along x.
    fn across(&self) -> Option<f64> {
        self.square.map(|s| s.0)
    }

    /// What a square is worth along y.
    fn up(&self) -> Option<f64> {
        self.square.map(|s| s.1)
    }

    /// Whether the plot's ranges take more squares than it may have.
    fn too_many_squares(&self, frame: &Frame) -> bool {
        let ((x0, x1), (y0, y1)) = (frame.xs, frame.ys);
        self.square.is_some_and(|(sx, sy)| {
            (x1 - x0) / sx > MAX_SQUARES + 0.5 || (y1 - y0) / sy > MAX_SQUARES + 0.5
        })
    }

    /// Sets the size of the drawing's units, so that a square of the paper
    /// is worth what `square` says.
    fn set_unit(&self, frame: &Frame, out: &mut Graphic) {
        if let Some((sx, sy)) = self.square
            && let Some(coarsest) = self.levels.last()
        {
            let unit = |span: f64, worth: f64, size: f64| coarsest.spacing * (span / worth / size);
            out.set_unit(
                unit(frame.spans.0, sx, FRAME.0),
                unit(frame.spans.1, sy, FRAME.1),
            );
        }
    }

    /// The minor ticks of a range: on graph paper at the lines of its level
    /// below the coarsest, where those divide a square, worth `worth`, into
    /// a few parts.
    fn minor_ticks(&self, (lo, hi): (f64, f64), worth: Option<f64>) -> Vec<f64> {
        let Some(worth) = worth else {
            return minor_ticks(lo, hi);
        };
        let [.., finer, coarsest] = self.levels.as_slice() else {
            return Vec::new();
        };
        let parts = coarsest.spacing.to_pt() / finer.spacing.to_pt();
        let whole = parts.round();
        if (parts - whole).abs() < 1e-6 && whole <= MAX_PARTS {
            divisions(worth, whole as i64, lo, hi)
        } else {
            Vec::new()
        }
    }
}

/// The x range: as given, or the data's (and the functions' domains, and
/// the bars) rounded out to ticks; an axis of categories runs half a place
/// past the first and the last.
fn x_range(x: &AxisSpec, contents: &Contents, paper: &Paper, out: &mut Graphic) -> (f64, f64) {
    if contents.categories.is_empty() {
        return whole_squares(range(x, contents.x_values()), paper.across());
    }
    if x.min.is_some() || x.max.is_some() {
        out.problem(
            None,
            "this plot's x axis is of categories, which stand at their places, so its `x` \
             range is left out; its title stays",
        );
    }
    (-0.5, contents.categories.len() as f64 - 0.5)
}

/// A function series, sampled.
struct Function {
    /// The series, by its place among the plot's children.
    series: usize,
    /// The x values it is sampled over.
    domain: (f64, f64),
    /// Its first samples, from which it is refined.
    first: Vec<Option<GraphicPoint>>,
    /// How far its line may run towards a pole and still shape the range
    /// ([`steady`]), as its first samples set it.
    cap: Option<(f64, f64)>,
    /// Its samples as last refined.
    refined: Refined,
}

impl Function {
    /// Samples the series at `series` across `domain`.
    fn new(cx: &mut dyn GraphicCx, series: usize, domain: (f64, f64), out: &mut Graphic) -> Self {
        let first = uniform(cx, series, domain.0, domain.1);
        if first.iter().all(Option::is_none) {
            out.problem(
                Some(series),
                "this series draws nothing: it needs `fn`, a function of one number, or \
                 `data`",
            );
        }
        Self {
            series,
            domain,
            cap: pole_cap(&first),
            refined: Refined::plain(first.clone()),
            first,
        }
    }

    /// Refines it for `view`, from its first samples.
    fn refine(&mut self, cx: &mut dyn GraphicCx, view: &View) {
        self.refined = refine(cx, self.series, self.first.clone(), self.domain, view);
    }
}

/// Samples the function series over the x range `xs`, and gives the y range
/// that they and the rest of the plot take: as `y` gives it, or theirs
/// rounded out to ticks.
fn sample_functions(
    cx: &mut dyn GraphicCx,
    contents: &Contents,
    xs: (f64, f64),
    y: &AxisSpec,
    paper: &Paper,
    out: &mut Graphic,
) -> (Vec<Function>, (f64, f64)) {
    let mut functions: Vec<Function> = Vec::new();
    for (i, points) in &contents.found {
        if let Points::Function(domain) = points {
            functions.push(Function::new(cx, *i, domain.unwrap_or(xs), out));
        }
    }
    // The functions refined where they bend, in the frame the plot is
    // drawn in, as the x range and the y range of their first samples give
    // it, so that the y range then takes in the peaks between those
    // samples too. A larger final y range only makes the refinement finer
    // than it needs to be; a smaller one, where samples near a pole are
    // left out of it, has the functions refined again in its frame.
    let y_range = |functions: &[Function]| {
        whole_squares(range(y, contents.y_values(xs, functions)), paper.up())
    };
    let view_of = |(lo, hi): (f64, f64)| View {
        x: overhung(xs),
        shown: xs,
        y: overhung((lo, hi)),
        // Only a range the plot gives is a bound: an automatic one grows
        // to what the samples find. Whole squares may take in more of it.
        y_min: y.min.map(|min| lo.min(min)),
        y_max: y.max.map(|max| hi.max(max)),
    };
    // The series that shape the ranges first; then the others, which are
    // cut off at the ranges those set, so no more of them shows.
    let provisional = y_range(&functions);
    let view = view_of(provisional);
    for f in functions.iter_mut().filter(|f| contents.shaping(f.series)) {
        f.refine(cx, &view);
    }
    let mut ys = y_range(&functions);
    if ys.1 - ys.0 < provisional.1 - provisional.0 {
        let view = view_of(ys);
        for f in functions.iter_mut().filter(|f| contents.shaping(f.series)) {
            f.refine(cx, &view);
        }
        ys = y_range(&functions);
    }
    let cut = View {
        y_min: Some(ys.0),
        y_max: Some(ys.1),
        ..view_of(ys)
    };
    for f in functions.iter_mut().filter(|f| !contents.shaping(f.series)) {
        f.refine(cx, &cut);
    }
    (functions, ys)
}

/// A range with its axis's overhang: the axes run a little past their last
/// ticks, so that their titles stand clear of the ticks' numbers.
fn overhung((lo, hi): (f64, f64)) -> (f64, f64) {
    (lo, hi + (hi - lo) * OVERHANG)
}

/// The frame a plot is drawn in, the same whatever the data's units, so
/// that values far from 1 lose no precision when the drawing is scaled to
/// its size.
struct Frame {
    /// The x range.
    xs: (f64, f64),
    /// The y range.
    ys: (f64, f64),
    /// Where the x axis and the y axis end, past their ranges.
    ends: (f64, f64),
    /// How much of x and y the axes span, their overhang with them.
    spans: (f64, f64),
}

impl Frame {
    /// The frame of a plot of these ranges.
    fn new(xs: (f64, f64), ys: (f64, f64)) -> Self {
        let ends = (overhung(xs).1, overhung(ys).1);
        Self {
            xs,
            ys,
            ends,
            spans: (ends.0 - xs.0, ends.1 - ys.0),
        }
    }

    /// Whether it has a finite, positive width and height.
    fn drawable(&self) -> bool {
        [self.spans.0, self.spans.1]
            .iter()
            .all(|s| s.is_finite() && *s > 0.0)
    }

    /// Where a point of the data stands in the drawing.
    fn at(&self, (px, py): GraphicPoint) -> GraphicPoint {
        (
            (px - self.xs.0) / self.spans.0 * FRAME.0,
            (py - self.ys.0) / self.spans.1 * FRAME.1,
        )
    }

    /// The straight lines through points of the data.
    fn line(&self, points: impl IntoIterator<Item = GraphicPoint>) -> Primitive {
        Primitive::Path {
            points: points.into_iter().map(|p| self.at(p)).collect(),
            closed: false,
            smooth: false,
        }
    }

    /// The rectangle between two points of the data.
    fn rect(&self, from: GraphicPoint, to: GraphicPoint) -> Primitive {
        Primitive::Shape {
            geometry: Geometry::Rect(self.at(from), self.at(to)),
        }
    }

    /// Whether a point of the data stands within the ranges.
    fn holds(&self, p: &GraphicPoint) -> bool {
        within(p, self.xs, self.ys)
    }
}

/// The ticks of a plot's axes.
struct Ticks {
    x: Vec<f64>,
    y: Vec<f64>,
}

impl Ticks {
    /// The ticks at round values, or at the squares of the plot's paper.
    fn new(contents: &Contents, paper: &Paper, frame: &Frame) -> Self {
        let along = |(lo, hi): (f64, f64), worth: Option<f64>| match worth {
            Some(worth) => ticks_every(worth, lo, hi),
            None => ticks(lo, hi),
        };
        Self {
            // An axis of categories has no ticks of numbers: its
            // categories' names stand below it instead.
            x: if contents.categories.is_empty() {
                along(frame.xs, paper.across())
            } else {
                Vec::new()
            },
            y: along(frame.ys, paper.up()),
        }
    }
}

/// Draws the graph paper, hidden until a rule shows it (`plot grid-paper {
/// display: block; }`), and a gridline at every tick, wrapped so that rules
/// address it (`plot gridline { display: block; }`).
fn draw_grid(ticks: &Ticks, frame: &Frame, out: &mut Graphic) {
    let ((x0, x1), (y0, y1)) = (frame.xs, frame.ys);
    out.push(GraphicItem::new(Primitive::GridPaper {
        from: frame.at((x0, y0)),
        to: frame.at((x1, y1)),
    }));
    let gridline = Name::new(GRIDLINE).expect("an identifier");
    let upright = ticks.x.iter().map(|&t| [(t, y0), (t, y1)]);
    let level = ticks.y.iter().map(|&t| [(x0, t), (x1, t)]);
    for ends in upright.chain(level) {
        out.push(GraphicItem::new(frame.line(ends)).wrapped(gridline.clone()));
    }
}

/// Draws the axes, where `axis-style` places them: at the left and the foot
/// (`left-bottom`), there with the plot closed by lines at its top and
/// right (`box`), or through the origin where the ranges hold it
/// (`crossing`); their titles joined as `axis-title-form` asks; minor
/// ticks between the ticks, which a rule shows (`axis > minor-tick`).
/// Returns the y at which the x axis stands.
fn draw_axes(
    cx: &mut dyn GraphicCx,
    (x, y): (&AxisSpec, &AxisSpec),
    mut ticks: Ticks,
    contents: &Contents,
    paper: &Paper,
    frame: &Frame,
    out: &mut Graphic,
) -> f64 {
    let ((x0, x1), (y0, y1), (xe, ye)) = (frame.xs, frame.ys, frame.ends);
    let numbers = contents.categories.is_empty();
    let keyword = |name: &str| match cx.property(None, name) {
        Some(Value::Keyword(k)) => Some(k.as_str().to_string()),
        Some(Value::Str(k)) => Some(k.to_string()),
        _ => None,
    };
    let style = keyword(AXIS_STYLE).unwrap_or_else(|| "left-bottom".into());
    let form = keyword(AXIS_TITLE_FORM)
        .and_then(|f| AxisTitleForm::from_name(&f))
        .unwrap_or_default();
    let (mut ox, mut oy) = (x0, y0);
    if style == "crossing" {
        // An axis of categories has no origin: the y axis stays at its left.
        if numbers && x0 <= 0.0 && 0.0 < x1 {
            ox = 0.0;
        }
        if y0 <= 0.0 && 0.0 < y1 {
            oy = 0.0;
        }
        // Axes that cross at the origin label it once: a tick at 0 is left
        // out of an axis where the other runs on past the origin, through
        // it. Where each runs on through the other, the y axis keeps the 0.
        if ox == 0.0 && oy == 0.0 {
            if y0 < 0.0 {
                ticks.x.retain(|t| *t != 0.0);
            } else if x0 < 0.0 {
                ticks.y.retain(|t| *t != 0.0);
            }
        }
    }
    let axis = |from, to, range, ticks: Vec<f64>, title: Option<AxisTitle>| {
        GraphicItem::new(Primitive::Axis {
            from: frame.at(from),
            to: frame.at(to),
            range,
            ticks: ticks.into_iter().collect(),
            title: title.map(|t| t.form(form)),
        })
    };
    let x_minor = if numbers {
        paper.minor_ticks(frame.xs, paper.across())
    } else {
        Vec::new()
    };
    let y_minor = paper.minor_ticks(frame.ys, paper.up());
    out.push(axis((x0, oy), (xe, oy), (x0, xe), ticks.x, x.title.clone()).minor_ticks(x_minor));
    out.push(axis((ox, y0), (ox, ye), (y0, ye), ticks.y, y.title.clone()).minor_ticks(y_minor));
    if style == "box" {
        // The top and right of the box: axes without ticks or titles, so
        // that `plot axis` rules style them as the others. They meet the
        // axes' ends, past the last ticks, so the corners close.
        out.push(axis((x0, ye), (xe, ye), (x0, xe), Vec::new(), None));
        out.push(axis((xe, y0), (xe, ye), (y0, ye), Vec::new(), None));
    }
    oy
}

/// Draws the names of the categories, each below its place on the x axis,
/// which stands at `foot` (`plot label.category`).
fn draw_categories(categories: &[EcoString], foot: f64, frame: &Frame, out: &mut Graphic) {
    for (k, name) in categories.iter().enumerate() {
        out.push(
            GraphicItem::new(Primitive::Label {
                at: frame.at((k as f64, foot)),
                text: name.clone(),
            })
            .class("category"),
        );
    }
}

/// Warns of each series for some variants that leaves the ranges the others
/// set: it is cut off there, and its variant should show it whole.
fn warn_of_cut_series(
    contents: &Contents,
    functions: &[Function],
    frame: &Frame,
    out: &mut Graphic,
) {
    let outside = |p: &GraphicPoint| !frame.holds(p);
    for (i, points) in &contents.found {
        if contents.shaping(*i) {
            continue;
        }
        let leaves = match points {
            Points::Data(points) => points.iter().any(|d| {
                d.xs().into_iter().any(|x| outside(&(x, d.p.1)))
                    || d.ys().into_iter().any(|y| outside(&(d.p.0, y)))
            }),
            Points::Function(_) => functions
                .iter()
                .filter(|f| f.series == *i)
                .any(|f| f.refined.samples.iter().flatten().any(outside)),
            Points::Bars(..) | Points::Histogram(_) => contents
                .bars_of(*i)
                .any(|b| outside(&(b.x.0, b.y.0)) || outside(&(b.x.1, b.y.1))),
        };
        if leaves {
            out.problem(
                Some(*i),
                "this series, for some variants, runs past the plot's ranges, which the \
                 series every variant shows set, so it is cut off there; give the plot `x` \
                 and `y` ranges that hold it",
            );
        }
    }
}

/// Draws the series, each inside its element.
fn draw_series(contents: &Contents, functions: &[Function], frame: &Frame, out: &mut Graphic) {
    for (i, points) in &contents.found {
        match points {
            Points::Bars(..) | Points::Histogram(_) => {
                draw_bars(*i, contents.bars_of(*i), frame, out);
            }
            Points::Data(points) => draw_data(*i, points, frame, out),
            Points::Function(_) => {
                for f in functions.iter().filter(|f| f.series == *i) {
                    for piece in pieces(&f.refined.samples, frame.xs, frame.ys) {
                        out.push(GraphicItem::new(frame.line(piece)).within(*i));
                    }
                }
            }
        }
    }
}

/// Draws the bars of the series at `i`: rectangles inside their series, cut
/// off at the plot's edges, so that `fill` and `hatch` on the series style
/// them.
fn draw_bars<'a>(i: usize, bars: impl Iterator<Item = &'a Bar>, frame: &Frame, out: &mut Graphic) {
    let ((x0, x1), (y0, y1)) = (frame.xs, frame.ys);
    for b in bars {
        let xs = (b.x.0.max(x0), b.x.1.min(x1));
        let ys = (b.y.0.max(y0), b.y.1.min(y1));
        if xs.0 >= xs.1 || ys.0 > ys.1 {
            continue;
        }
        out.push(GraphicItem::new(frame.rect((xs.0, ys.0), (xs.1, ys.1))).within(i));
    }
}

/// Draws the measured points of the series at `i`, their error bars and the
/// line through them, the points and error bars each in its element. Points
/// outside the plot are left out, and the line breaks there rather than
/// joining the points around them.
fn draw_data(i: usize, points: &[Datum], frame: &Frame, out: &mut Graphic) {
    let point = Name::new(POINT).expect("an identifier");
    let shown = || points.iter().filter(|d| frame.holds(&d.p));
    // The points first, so that they are the first elements of the series
    // and `point:nth(n)` is its n-th point; then the error bars and the
    // line, in the series' colour. They are drawn on top, so that no line
    // of the plot crosses a symbol with a fill of its own.
    for d in shown() {
        // A path of one point that its symbol marks.
        out.push(
            GraphicItem::new(frame.line([d.p]))
                .wrapped(point.clone())
                .within(i)
                .on_top(),
        );
    }
    for d in shown() {
        draw_error_bars(i, d, frame, out);
    }
    for piece in points
        .split(|d| !frame.holds(&d.p))
        .filter(|piece| piece.len() > 1)
    {
        out.push(GraphicItem::new(frame.line(piece.iter().map(|d| d.p))).within(i));
    }
}

/// Draws the error bars of a point of the series at `i`, cut off at the
/// plot's edges, along y and then along x.
fn draw_error_bars(i: usize, d: &Datum, frame: &Frame, out: &mut Graphic) {
    let p = d.p;
    let ends = [
        d.ey.map(|e| ((p.0, p.1 - e), (p.0, p.1 + e))),
        d.ex.map(|e| ((p.0 - e, p.1), (p.0 + e, p.1))),
    ];
    for (a, b) in ends.into_iter().flatten() {
        let Some((ca, cb)) = clip(a, b, frame.xs, frame.ys) else {
            continue;
        };
        let mut item = GraphicItem::new(frame.line([ca, cb]))
            .wrapped(Name::new(ERRORBAR).expect("an identifier"))
            .within(i);
        // An end the plot's edge cuts off is no end of the error: the
        // default stylesheet gives it no bar (`errorbar > path.cut-tail`,
        // `.cut-head`).
        let cut: Vec<&str> = [(ca != a, "cut-tail"), (cb != b, "cut-head")]
            .into_iter()
            .filter_map(|(cut, class)| cut.then_some(class))
            .collect();
        if !cut.is_empty() {
            item = item.class(cut.join(" "));
        }
        out.push(item);
    }
}

/// Draws the legend (SPEC §13.3): an entry for each series and fit that has
/// a `name`, in the order they are written, each a sample that takes its
/// style (its line and symbol, or a bar's swatch) labelled with the name,
/// left out with it where a variant does not show it. The core sets it in a
/// corner of the plot (`legend-position`, §9.3); its samples' geometry is
/// the core's, not these points'.
///
/// Only what the plot draws has an entry: a series or fit it leaves out with
/// a warning (no data, too few points, no series of its class) has none. A
/// fit's curve stands inside its series where only some variants show the
/// series, so the fits are counted as [`fit_curves`] drew them, in
/// `fits_drawn`.
fn draw_legend(plot: &Instance, fits_drawn: Vec<usize>, frame: &Frame, out: &mut Graphic) {
    let ((x0, x1), (y0, y1)) = (frame.xs, frame.ys);
    let mut drawn: Vec<usize> = out.items.iter().filter_map(|item| item.within).collect();
    drawn.extend(fits_drawn);
    let mut entries = EcoVec::new();
    for (i, child) in plot.children().enumerate() {
        let element = child.name.name.as_str();
        if (element != SERIES && element != FIT) || !drawn.contains(&i) {
            continue;
        }
        let Some(Value::Str(name)) = child.field("name") else {
            continue;
        };
        if name.trim().is_empty() {
            continue;
        }
        let swatch = element == SERIES
            && matches!(child.field("kind"), Some(Value::Str(k)) if k == "bar" || k == "histogram");
        let primitive = if swatch {
            frame.rect((x0, y0), (x1, y1))
        } else {
            frame.line([(x0, y0), (x1, y0)])
        };
        entries.push(
            GraphicItem::new(primitive)
                .within(i)
                .label(LabelText::new().text(name.clone())),
        );
    }
    if !entries.is_empty() {
        out.push(
            GraphicItem::new(Primitive::Group { items: entries })
                .legend()
                .wrapped(Name::new(LEGEND).expect("an identifier")),
        );
    }
}

/// Whether an instance has the class `class`: its `class` field holds its
/// classes as a list of names (or a string of them).
fn has_class(instance: &Instance, class: &str) -> bool {
    match instance.field("class") {
        Some(Value::Array(names)) => names
            .iter()
            .any(|n| matches!(n, Value::Str(s) if s.as_str() == class)),
        Some(Value::Str(names)) => names.split_whitespace().any(|n| n == class),
        _ => false,
    }
}

/// The curves of a plot's fits (SPEC §13.3): each the least-squares fit of
/// its model to the data series whose class its `of` names, over the x
/// values of that data or its own `domain`, cut off at the plot's edges.
/// A curve is wrapped in a `fit` and drawn inside the fit itself, so that
/// its steps, styles and variants show it; inside its series where the
/// series is for some variants, so that a variant that hides the series
/// hides its fit. With
/// `show-equation`, its equation stands beside it as a formula in the axes'
/// quantities, its coefficients to `digits` significant figures.
fn fit_curves(
    plot: &Instance,
    series: &[(usize, &Instance)],
    found: &[(usize, Points)],
    cx: &mut dyn GraphicCx,
    (x, y): (&AxisSpec, &AxisSpec),
    frame: &Frame,
    out: &mut Graphic,
) -> (Vec<GraphicItem>, Vec<usize>) {
    let wrapper = Name::new(FIT).expect("an identifier");
    let mut items = Vec::new();
    // The fits that draw a curve, by their place among the plot's
    // children, whichever child their curve is drawn inside.
    let mut drawn = Vec::new();
    for (fi, f) in plot
        .children()
        .enumerate()
        .filter(|(_, c)| c.name.name.as_str() == FIT)
    {
        let Some(Value::Str(of)) = f.field("of") else {
            out.problem(
                Some(fi),
                "a fit names the series it fits by its class: `of: \"measured\"`",
            );
            continue;
        };
        let target = series.iter().find(|(_, s)| has_class(s, of));
        let Some(&(si, _)) = target else {
            out.problem(
                Some(fi),
                format!("no series of this plot has the class `{of}`"),
            );
            continue;
        };
        let points: Vec<GraphicPoint> = match found.iter().find(|(i, _)| *i == si) {
            Some((_, Points::Data(data))) => data.iter().map(|d| d.p).collect(),
            _ => {
                out.problem(
                    Some(fi),
                    format!("a fit fits the points of a data series, and `{of}` has none"),
                );
                continue;
            }
        };
        let model = match f.field("model") {
            Some(Value::Str(name)) => fits::Model::from_name(name).unwrap_or(fits::Model::Linear),
            _ => fits::Model::Linear,
        };
        let Some(fitted) = fits::fit(model, &points) else {
            let mut xs: Vec<f64> = points.iter().map(|p| p.0).collect();
            xs.sort_by(f64::total_cmp);
            xs.dedup();
            let message = if model == fits::Model::Exponential && points.iter().any(|p| p.1 <= 0.0)
            {
                format!(
                    "an exponential fit takes the logarithms of the values, so every value of \
                     `{of}` must be above zero"
                )
            } else if model == fits::Model::Proportional && xs == [0.0] {
                format!("a fit through the origin needs a point of `{of}` away from x = 0")
            } else if xs.len() < model.needs() {
                let needs = match model.needs() {
                    1 => "a point".to_string(),
                    n => format!("{n} points"),
                };
                format!("this fit needs {needs} of `{of}` at different x values")
            } else {
                format!("the values of `{of}` are too large for this fit")
            };
            out.problem(Some(fi), message);
            continue;
        };
        let (a, b) = match f.field("domain") {
            None | Some(Value::None) => None,
            Some(Value::Array(d)) if matches!(d.as_slice(), [a, b] if number(a).is_some() && number(b).is_some()) => {
                number(&d[0]).zip(number(&d[1]))
            }
            Some(_) => {
                out.problem(
                    Some(fi),
                    "a fit's `domain` is the x values its curve spans, two numbers such as \
                     `(0, 6)`, so it spans the data's instead",
                );
                None
            }
        }
        .unwrap_or_else(|| {
            let lo = points.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
            let hi = points.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
            (lo, hi)
        });
        // A straight line needs its ends; a curve, enough samples to be
        // smooth at print resolution.
        let steps = match model {
            fits::Model::Linear | fits::Model::Proportional => 1,
            fits::Model::Quadratic | fits::Model::Exponential => 256,
        };
        let samples: Vec<Option<GraphicPoint>> = (0..=steps)
            .map(|k| {
                let px = a + (b - a) * (k as f64) / (steps as f64);
                let py = fitted.at(px);
                py.is_finite().then_some((px, py))
            })
            .collect();
        let shown = matches!(
            cx.property(Some(fi), SHOW_EQUATION),
            Some(Value::Bool(true))
        );
        let label = shown.then(|| {
            let quantity = |spec: &AxisSpec, fallback: &str| {
                spec.title
                    .as_ref()
                    .map_or_else(|| fallback.to_string(), |t| t.quantity.to_string())
            };
            let digits = match f.field("digits") {
                Some(Value::Int(d)) if *d >= 1 => (*d).min(15) as usize,
                _ => 3,
            };
            LabelText::new().math(fits::equation(
                &fitted,
                &quantity(y, "y"),
                &quantity(x, "x"),
                digits,
                (a, b),
            ))
        });
        let (fit_some, series_some) = (cx.in_some_variants(fi), cx.in_some_variants(si));
        if fit_some && series_some {
            out.problem(
                Some(fi),
                "this fit and the series it fits are each for some variants; the fit is drawn \
                 wherever its series is shown, so hide it with its series",
            );
        }
        // Inside its series where the series is for some variants, so that
        // a variant that hides the series hides its fit; else inside the
        // fit itself, so that its own steps, styles and variants show it.
        let inside = if series_some { si } else { fi };
        // A straight line is one segment, cut off at the plot's edges: it
        // may cross the plot from below to above.
        let pieces = match model {
            fits::Model::Linear | fits::Model::Proportional => match (samples[0], samples[1]) {
                (Some(p), Some(q)) => clip(p, q, frame.xs, frame.ys)
                    .map(|(p, q)| vec![vec![p, q]])
                    .unwrap_or_default(),
                _ => Vec::new(),
            },
            _ => pieces(&samples, frame.xs, frame.ys),
        };
        let mut pieces = pieces.into_iter().peekable();
        if pieces.peek().is_none() {
            out.problem(Some(fi), "this fit's curve lies outside the plot");
        }
        while let Some(piece) = pieces.next() {
            let mut item = GraphicItem::new(frame.line(piece))
                .wrapped(wrapper.clone())
                .within(inside);
            // The fit's own classes on its curve.
            let classes: Vec<EcoString> = match f.field("class") {
                Some(Value::Array(names)) => names
                    .iter()
                    .filter_map(|n| match n {
                        Value::Str(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect(),
                Some(Value::Str(names)) => vec![names.clone()],
                _ => Vec::new(),
            };
            if !classes.is_empty() {
                item = item.class(classes.join(" "));
            }
            // The equation beside the last piece.
            if pieces.peek().is_none()
                && let Some(label) = &label
            {
                item = item.label(label.clone());
            }
            items.push(item);
            if !drawn.contains(&fi) {
                drawn.push(fi);
            }
        }
    }
    (items, drawn)
}

/// An axis from a plot's field: `(min, max)`, `(min, max, quantity)` or
/// `(min, max, quantity, unit)`, with `auto` for either end; or `auto` or
/// nothing for a range from the data.
fn axis_spec(value: Option<&Value>, which: &str, out: &mut Graphic) -> AxisSpec {
    let items = match value {
        None | Some(Value::None) | Some(Value::Auto) => return AxisSpec::default(),
        Some(Value::Array(items)) => items,
        Some(_) => {
            out.problem(
                None,
                format!(
                    "`{which}` is an axis: its range and optionally its quantity and unit, \
                     such as `(0, 4, \"t\", \"s\")`"
                ),
            );
            return AxisSpec::default();
        }
    };
    let end = |v: Option<&Value>| v.and_then(number);
    let text = |v: Option<&Value>| match v {
        Some(Value::Str(s)) if !s.is_empty() => Some(s.clone()),
        _ => None,
    };
    let mut spec = AxisSpec {
        min: end(items.first()),
        max: end(items.get(1)),
        title: text(items.get(2)).map(|q| AxisTitle::new(q, text(items.get(3)))),
    };
    if let (Some(a), Some(b)) = (spec.min, spec.max)
        && (a >= b || a.is_nan() || b.is_nan())
    {
        out.problem(
            None,
            format!("`{which}` runs from its least value to its greatest, so its range is left to the data"),
        );
        spec.min = None;
        spec.max = None;
    }
    spec
}

/// The points of a data series: rows of `data`, each an array of numbers
/// or of strings that read as numbers, the columns `x` and `y` names in
/// its first row (as `csv(..)` reads a file with a header), or else its
/// first two columns; with the errors in the columns `errors` and
/// `xerrors` name, where they give a number (its size: a bar from the
/// value less it to the value plus it).
fn data_points(series: &Instance, data: &Value, at: usize, out: &mut Graphic) -> Vec<Datum> {
    let Value::Array(rows) = data else {
        out.problem(
            Some(at),
            "a series' `data` is rows of numbers, such as `csv(..)` reads",
        );
        return Vec::new();
    };
    let cells = |row: &Value| -> Option<EcoVec<Value>> {
        match row {
            Value::Array(cells) => Some(cells.clone()),
            _ => None,
        }
    };
    // Rows of dictionaries, as `json(..)` and `yaml(..)` read objects: `x`
    // and `y` name their keys.
    if rows.first().is_some_and(|r| matches!(r, Value::Dict(_))) {
        let key = |field: &str, fallback: &str| match series.field(field) {
            Some(Value::Str(name)) => name.clone(),
            _ => fallback.into(),
        };
        let (kx, ky) = (key("x", "x"), key("y", "y"));
        let error_key = |field: &str| match series.field(field) {
            Some(Value::Str(name)) => Some(name.clone()),
            _ => None,
        };
        let (kex, key_) = (error_key("xerrors"), error_key("errors"));
        // The core keeps the keys that are names (SPEC §3.2).
        if let Some(k) = [Some(&kx), Some(&ky), kex.as_ref(), key_.as_ref()]
            .into_iter()
            .flatten()
            .find(|k| !folio_component::is_ident(k))
        {
            out.problem(
                Some(at),
                format!(
                    "rows of dictionaries are read by keys that are names, and `{k}` is not one; \
                     name the keys with letters, digits, `-` and `_`, or read the data with `csv(..)`"
                ),
            );
            return Vec::new();
        }
        if rows.len() > MAX_ROWS {
            out.problem(
                Some(at),
                format!("a series reads at most {MAX_ROWS} rows of data, so the rest are left out"),
            );
        }
        let mut points = Vec::new();
        let mut bad = 0;
        for row in rows.iter().take(MAX_ROWS) {
            let get = |k: &str| match row {
                Value::Dict(pairs) => pairs
                    .iter()
                    .find(|(n, _)| n.as_str() == k)
                    .and_then(|(_, v)| number(v)),
                _ => None,
            };
            let error = |k: &Option<EcoString>| match (k, row) {
                (Some(k), Value::Dict(pairs)) => read_error(
                    pairs
                        .iter()
                        .find(|(n, _)| n.as_str() == k.as_str())
                        .map(|(_, v)| v),
                ),
                _ => Ok(None),
            };
            match get(&kx).zip(get(&ky)) {
                Some(p) => points.push(Raw {
                    p,
                    ex: error(&kex),
                    ey: error(&key_),
                }),
                None => bad += 1,
            }
        }
        if bad > 0 {
            out.problem(
                Some(at),
                format!("{bad} of the data's rows have no numbers at `{kx}` and `{ky}`, so they are left out"),
            );
        }
        return checked_errors(points, at, out);
    }
    // The first row is a header where `x` or `y` name columns, or where a
    // cell it has in the first two columns is text that is no number.
    // An error column the series names makes the first row a header only
    // where that row holds its name, so that data without a header keeps
    // its first row.
    let names = ["x", "y"]
        .iter()
        .any(|f| matches!(series.field(f), Some(Value::Str(_))));
    let error_names: Vec<EcoString> = ["errors", "xerrors"]
        .iter()
        .filter_map(|f| match series.field(f) {
            Some(Value::Str(name)) => Some(name.clone()),
            _ => None,
        })
        .collect();
    let header = rows.first().and_then(cells).filter(|cells| {
        names
            || cells
                .iter()
                .take(2)
                .any(|c| number(c).is_none() && !matches!(c, Value::Str(s) if s.trim().is_empty()))
            || cells.iter().any(|c| {
                matches!(c, Value::Str(s) if error_names.iter().any(|n| s.trim() == n.as_str()))
            })
    });
    let column = |field: &str, fallback: usize, out: &mut Graphic| -> Option<usize> {
        match series.field(field) {
            Some(Value::Str(name)) => {
                let found = header.as_ref().and_then(|h| {
                    h.iter()
                        .position(|c| matches!(c, Value::Str(s) if s.trim() == name.as_str()))
                });
                if found.is_none() {
                    out.problem(
                        Some(at),
                        format!("the data has no column `{name}` in its first row"),
                    );
                }
                found
            }
            _ => Some(fallback),
        }
    };
    let (Some(cx), Some(cy)) = (column("x", 0, out), column("y", 1, out)) else {
        return Vec::new();
    };
    // The error columns, where the series names them; one the data lacks
    // draws no bars.
    let given = |field: &str| matches!(series.field(field), Some(Value::Str(_)));
    let cex = given("xerrors")
        .then(|| column("xerrors", 0, out))
        .flatten();
    let cey = given("errors").then(|| column("errors", 0, out)).flatten();
    let skip = usize::from(header.is_some());
    let mut points = Vec::new();
    let mut bad: Vec<usize> = Vec::new();
    for (n, row) in rows.iter().enumerate().skip(skip).take(MAX_ROWS) {
        let point = cells(row).and_then(|cells| {
            let x = cells.get(cx).and_then(number)?;
            let y = cells.get(cy).and_then(number)?;
            let error = |c: Option<usize>| match c {
                Some(c) => read_error(cells.get(c)),
                None => Ok(None),
            };
            Some(Raw {
                p: (x, y),
                ex: error(cex),
                ey: error(cey),
            })
        });
        match point {
            Some(d) if d.p.0.is_finite() && d.p.1.is_finite() => points.push(d),
            // A blank last line is no row.
            _ if blank(row) => {}
            _ => bad.push(n + 1),
        }
    }
    if rows.len() > MAX_ROWS + skip {
        out.problem(
            Some(at),
            format!("a series reads at most {MAX_ROWS} rows of data, so the rest are left out"),
        );
    }
    if let Some(&first) = bad.first() {
        out.problem(
            Some(at),
            format!(
                "{} of the data's rows have no numbers in its columns, so they are left out \
                 (the first is row {first})",
                bad.len()
            ),
        );
    }
    checked_errors(points, at, out)
}

/// A point of data as read, its errors not yet checked.
struct Raw {
    p: GraphicPoint,
    ex: Result<Option<f64>, ()>,
    ey: Result<Option<f64>, ()>,
}

/// An error as a cell gives it: its size where it holds a number, nothing
/// where it is blank or missing, and `Err` where it holds something else.
fn read_error(cell: Option<&Value>) -> Result<Option<f64>, ()> {
    match cell {
        None | Some(Value::None) => Ok(None),
        Some(Value::Str(s)) if s.trim().is_empty() => Ok(None),
        Some(v) => number(v)
            .filter(|e| e.is_finite())
            .map(|e| Some(e.abs()))
            .ok_or(()),
    }
}

/// The points with their errors, an error that is no number, or reaches
/// past what a number holds, left out with a warning.
fn checked_errors(raw: Vec<Raw>, at: usize, out: &mut Graphic) -> Vec<Datum> {
    let mut bad = 0;
    let mut keep = |e: Result<Option<f64>, ()>, v: f64| match e {
        Ok(Some(e)) if (v - e).is_finite() && (v + e).is_finite() => Some(e),
        Ok(None) => None,
        _ => {
            bad += 1;
            None
        }
    };
    let points = raw
        .into_iter()
        .map(|r| Datum {
            p: r.p,
            ex: keep(r.ex, r.p.0),
            ey: keep(r.ey, r.p.1),
        })
        .collect();
    if bad > 0 {
        out.problem(
            Some(at),
            format!("{bad} of the data's errors are not numbers, so their points have no error bars there"),
        );
    }
    points
}

/// Whether a row of data holds nothing.
fn blank(row: &Value) -> bool {
    match row {
        Value::Array(cells) => cells
            .iter()
            .all(|c| matches!(c, Value::Str(s) if s.trim().is_empty())),
        _ => false,
    }
}

/// A number from a value: a number, or a string that reads as one.
pub(crate) fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Int(n) => Some(*n as f64),
        Value::Number(x) => Some(x.get()),
        Value::Str(s) => s.trim().parse().ok().filter(|x: &f64| x.is_finite()),
        _ => None,
    }
}

/// An axis's range: its ends as given, else the values' least and
/// greatest, with zero, rounded out to the ticks of the range they span:
/// a graph of physics starts at its origin unless its axes say otherwise.
fn range(spec: &AxisSpec, values: Vec<f64>) -> (f64, f64) {
    let lo = values.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = values.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let (mut lo, mut hi) = if lo.is_finite() && hi.is_finite() {
        (lo.min(0.0), hi.max(0.0))
    } else {
        (0.0, 1.0)
    };
    if let Some(min) = spec.min {
        lo = min;
    }
    if let Some(max) = spec.max {
        hi = max;
    }
    if hi <= lo {
        hi = lo + 1.0;
    }
    let step = step(hi - lo);
    if spec.min.is_none() {
        lo = (lo / step).floor() * step;
    }
    if spec.max.is_none() {
        hi = (hi / step).ceil() * step;
    }
    (lo, hi)
}

/// What a square of the coarsest level of a plot's `grid-levels` is worth
/// along x and y, where the
/// plot's `square` says so: two numbers above zero. A plot with an axis of
/// categories, which stand at no numbers, takes none.
fn square(
    plot: &Instance,
    categories: &[EcoString],
    levels: &[GridLevel],
    out: &mut Graphic,
) -> Option<(f64, f64)> {
    let worth = match plot.field("square") {
        None | Some(Value::None) => return None,
        Some(Value::Array(items)) => match items.as_slice() {
            [x, y] => number(x).zip(number(y)),
            _ => None,
        },
        Some(_) => None,
    };
    let above_zero = |v: f64| v.is_finite() && v > 0.0;
    let Some((x, y)) = worth.filter(|(x, y)| above_zero(*x) && above_zero(*y)) else {
        out.problem(
            None,
            "`square` is what a square of the coarsest level of the plot's `grid-levels` is \
             worth along x and y, two numbers above 0, such as `(1, 5)`",
        );
        return None;
    };
    if !categories.is_empty() {
        out.problem(
            None,
            "this plot's x axis is of categories, which stand at no numbers, so its `square` \
             is left out",
        );
        return None;
    }
    if levels.is_empty() {
        out.problem(
            None,
            "this plot's `grid-levels` lists no level, so its `square` is left out",
        );
        return None;
    }
    Some((x, y))
}

/// A range rounded out to whole squares, each worth `square`.
fn whole_squares((lo, hi): (f64, f64), square: Option<f64>) -> (f64, f64) {
    let Some(square) = square else {
        return (lo, hi);
    };
    let down = (lo / square + 1e-9).floor() * square;
    let up = (hi / square - 1e-9).ceil() * square;
    (down, up.max(down + square))
}

/// A round distance between ticks for a range `span` wide: 1, 2 or 5
/// times a power of ten, about a sixth of it.
fn step(span: f64) -> f64 {
    let raw = span / TICK_INTERVALS;
    if !(raw.is_finite() && raw > 0.0) {
        return 1.0;
    }
    let mut power = 1.0;
    while power * 10.0 <= raw {
        power *= 10.0;
    }
    while power > raw {
        power /= 10.0;
    }
    let ratio = raw / power;
    let factor = if ratio < 1.5 {
        1.0
    } else if ratio < 3.5 {
        2.0
    } else if ratio < 7.5 {
        5.0
    } else {
        10.0
    };
    factor * power
}

/// The ticks of a range: every step from its first multiple on.
fn ticks(lo: f64, hi: f64) -> Vec<f64> {
    ticks_every(step(hi - lo), lo, hi)
}

/// The ticks of a range every `step`, from its first multiple on.
fn ticks_every(step: f64, lo: f64, hi: f64) -> Vec<f64> {
    let first = (lo / step - 1e-9).ceil();
    let mut out = Vec::new();
    let mut k = first;
    while k * step <= hi + step * 1e-9 && out.len() <= MAX_SQUARES as usize {
        // Round away the error of the multiplication: ticks are round.
        let value = k * step;
        let value = if value.abs() < step * 1e-9 {
            0.0
        } else {
            value
        };
        out.push(value);
        k += 1.0;
    }
    out
}

/// The minor ticks of a range: between its ticks, fifths of a step of 1 or
/// 5 times a power of ten and quarters of a step of 2, as graph paper
/// divides them; none on a tick.
fn minor_ticks(lo: f64, hi: f64) -> Vec<f64> {
    let step = step(hi - lo);
    // The step's leading digit: 1, 2 or 5.
    let mut lead = step;
    while lead >= 10.0 {
        lead /= 10.0;
    }
    while lead < 1.0 {
        lead *= 10.0;
    }
    let parts: i64 = if (lead - 2.0).abs() < 1e-9 { 4 } else { 5 };
    divisions(step, parts, lo, hi)
}

/// The values in a range that divide each `step` into `parts`, none on a
/// multiple of `step`.
fn divisions(step: f64, parts: i64, lo: f64, hi: f64) -> Vec<f64> {
    let minor = step / parts as f64;
    let first = (lo / minor - 1e-9).ceil() as i64;
    let last = (hi / minor + 1e-9).floor() as i64;
    if last - first > 2_000 {
        return Vec::new();
    }
    (first..=last)
        .filter(|k| k.rem_euclid(parts) != 0)
        .map(|k| k as f64 * minor)
        .collect()
}

/// A function sampled at evenly spaced points across `[a, b]`.
fn uniform(cx: &mut dyn GraphicCx, at: usize, a: f64, b: f64) -> Vec<Option<GraphicPoint>> {
    (0..=FIRST_SAMPLES)
        .map(|k| {
            let x = a + (b - a) * (k as f64) / (FIRST_SAMPLES as f64);
            cx.sample(at, "fn", x)
                .filter(|y| y.is_finite())
                .map(|y| (x, y))
        })
        .collect()
}

/// How many times the typical spread of a function's values its line may
/// reach from their median on its way to a pole and still shape the
/// automatic y range.
const POLE_REACH: f64 = 10.0;
/// How much nearer to a gap one sample must be than another for its
/// growth to show a pole.
const POLE_NEARER: f64 = 16.0;
/// How many times further from the median a sample that much nearer the
/// gap must be: a pole's values grow without bound as they near it, while
/// a curve that jumps to a value and leaves it, such as a decay switched on
/// at a time, settles at that value.
const POLE_GROWTH: f64 = 8.0;

/// How a function's values are spread: the median of its first samples,
/// which are evenly spread, and [`POLE_REACH`] times the median distance
/// from it, the furthest a sample running to a pole may stray from the
/// median and still shape the automatic y range. `None` for a function
/// with no first sample.
fn pole_cap(first: &[Option<GraphicPoint>]) -> Option<(f64, f64)> {
    let median = |mut values: Vec<f64>| -> Option<f64> {
        values.sort_by(f64::total_cmp);
        values.get(values.len() / 2).copied()
    };
    let center = median(first.iter().flatten().map(|p| p.1).collect())?;
    let distances: Vec<f64> = first
        .iter()
        .flatten()
        .map(|p| (p.1 - center).abs())
        .collect();
    // Where most samples lie at the median (a curve flat but for an arm),
    // the smallest distance any other lies from it.
    let spread = median(distances.clone())?;
    let spread = if spread > 0.0 {
        spread
    } else {
        distances
            .iter()
            .copied()
            .filter(|d| *d > 0.0)
            .fold(f64::INFINITY, f64::min)
    };
    let spread = if spread.is_finite() { spread } else { 0.0 };
    Some((center, spread * POLE_REACH))
}

/// The samples of a function that shape the automatic y range: all but
/// those that run to a pole, so that a pole does not stretch the axis
/// until the rest of the curve hugs it (`1/x` across 0). A gap in the
/// line is a break (a jump, or a point where the function is undefined)
/// or an interval that refinement left unsettled. On each side of a gap,
/// the samples whose distance from the median grows towards it run to a
/// pole where that distance grows without bound: [`POLE_GROWTH`] times
/// from the first sample of the run [`POLE_NEARER`] times further from the
/// gap to the nearest. Those of them further
/// from the median than `spread` allows are left out. A step and a decay
/// switched on at a jump settle at their values, a fast oscillation
/// strays without growing, and a function that grows fast with no gap,
/// such as `exp(x)`, has nothing to run to: they keep all their samples.
fn steady(refined: &Refined, spread: Option<(f64, f64)>) -> Vec<GraphicPoint> {
    let samples = &refined.samples;
    let Some((center, cap)) = spread else {
        return samples.iter().flatten().copied().collect();
    };
    let mut out_of_range = vec![false; samples.len()];
    let at = |k: isize| {
        usize::try_from(k)
            .ok()
            .and_then(|k| samples.get(k).copied().flatten())
    };
    // The gaps: the last sample before each and the first after it. A
    // break straight after an unsettled interval is that interval's gap.
    let unsettled = |k: usize| refined.unsettled.get(k).copied().unwrap_or(false);
    let next_defined = |k: usize| {
        (k + 1..samples.len())
            .find(|&j| samples[j].is_some())
            .map_or(samples.len() as isize, |j| j as isize)
    };
    let mut gaps: Vec<(isize, isize)> = Vec::new();
    for (b, sample) in samples.iter().enumerate() {
        if sample.is_none() {
            if b == 0 || !unsettled(b - 1) {
                gaps.push((b as isize - 1, next_defined(b)));
            }
        } else if unsettled(b) {
            gaps.push((b as isize, next_defined(b)));
        }
    }
    for (left, right) in gaps {
        // Where the gap stands: between the samples either side of it.
        // With a sample on one side only (an undefined end of the domain),
        // as far beyond the nearest as the next lies from it: samples are
        // halved towards such an end.
        let beyond = |near: isize, step: isize| {
            let p = at(near)?;
            Some(at(near + step).map_or(p.0, |q| p.0 - (q.0 - p.0)))
        };
        let place = match (at(left), at(right)) {
            (Some(p), Some(q)) => (p.0 + q.0) / 2.0,
            (Some(_), None) => match beyond(left, -1) {
                Some(x) => x,
                None => continue,
            },
            (None, Some(_)) => match beyond(right, 1) {
                Some(x) => x,
                None => continue,
            },
            (None, None) => continue,
        };
        for (start, step) in [(left, -1_isize), (right, 1)] {
            // The run: outwards while the distance from the median falls.
            let mut run: Vec<(usize, GraphicPoint)> = Vec::new();
            let mut k = start;
            while let Some(p) = at(k) {
                let size = (p.1 - center).abs();
                if run
                    .last()
                    .is_some_and(|&(_, q): &(usize, GraphicPoint)| size >= (q.1 - center).abs())
                {
                    break;
                }
                run.push((k as usize, p));
                k += step;
            }
            let Some(&(_, near)) = run.first() else {
                continue;
            };
            let near_distance = (near.0 - place).abs();
            let near_size = (near.1 - center).abs();
            // Its growth from the first sample of the run that far from
            // the gap: unbounded at a pole, little where the curve settles.
            let pole = run
                .iter()
                .find(|&&(_, p)| (p.0 - place).abs() >= POLE_NEARER * near_distance)
                .is_some_and(|&(_, p)| near_size >= POLE_GROWTH * (p.1 - center).abs());
            if pole {
                for &(k, p) in &run {
                    if (p.1 - center).abs() > cap {
                        out_of_range[k] = true;
                    }
                }
            }
        }
    }
    samples
        .iter()
        .zip(out_of_range)
        .filter_map(|(p, out)| if out { None } else { *p })
        .collect()
}

/// The part of a plot a function is refined for.
#[derive(Clone, Copy)]
struct View {
    /// The x range, with its overhang.
    x: (f64, f64),
    /// The x range, past which a line is cut off.
    shown: (f64, f64),
    /// The y range as the first samples give it, with its overhang.
    y: (f64, f64),
    /// The least y the plot gives, below which nothing shows.
    y_min: Option<f64>,
    /// The greatest y the plot gives, above which nothing shows.
    y_max: Option<f64>,
}

impl View {
    /// Whether its ranges span a finite, positive width and height, so
    /// that the plot can be drawn; it is refined for only if so.
    fn drawable(&self) -> bool {
        [self.x.1 - self.x.0, self.y.1 - self.y.0]
            .iter()
            .all(|s| s.is_finite() && *s > 0.0)
    }

    /// A point in the frame the plot is drawn in, scaled to points on a
    /// plot [`REFERENCE_WIDTH`] wide.
    fn page(&self, (px, py): GraphicPoint) -> GraphicPoint {
        let unit = REFERENCE_WIDTH / FRAME.0;
        (
            (px - self.x.0) / (self.x.1 - self.x.0) * FRAME.0 * unit,
            (py - self.y.0) / (self.y.1 - self.y.0) * FRAME.1 * unit,
        )
    }

    /// Whether points all lie beyond one x edge of the plot, where no
    /// part of the line between them shows.
    fn beside(&self, xs: &[f64]) -> bool {
        xs.iter().all(|&x| x < self.shown.0) || xs.iter().all(|&x| x > self.shown.1)
    }

    /// Whether three points all lie beyond one edge the plot gives, by
    /// more, in points, than `reach`, so that no curve between them that
    /// strays by about that much shows.
    fn hidden(&self, points: [GraphicPoint; 3], reach: f64) -> bool {
        if self.beside(&points.map(|p| p.0)) {
            return true;
        }
        let unit = REFERENCE_WIDTH / FRAME.0 * FRAME.1 / (self.y.1 - self.y.0);
        let beyond = |edge: Option<f64>, below: bool| {
            edge.is_some_and(|e| {
                points.iter().all(|p| {
                    let past = if below { e - p.1 } else { p.1 - e };
                    past * unit > 2.0 * reach
                })
            })
        };
        beyond(self.y_min, true) || beyond(self.y_max, false)
    }
}

/// An interval between two samples that refinement may halve.
#[derive(Clone, Copy)]
struct Open {
    /// How many halvings in a row have left its height whole.
    whole: u8,
    /// Its rise, in points, when that run of halvings began.
    anchor: f64,
    /// How far its parent strayed, in points, which orders the intervals
    /// halved first when the samples run short.
    weight: f64,
}

/// A function's samples, refined (SPEC §13.3): an interval between two
/// samples is halved where the function strays from the straight line
/// between them by more than [`TOLERANCE_PT`], or where it holds a step
/// that halving may show to be a jump; an interval between a sample and a
/// point where the function is undefined is halved to find where the line
/// ends. Intervals are halved a level at a time, those that strayed most
/// first when the samples run short, so the bound on samples spends them
/// where the line needs them and the result is the same on every run. A
/// step that halving leaves whole down to the last level is a jump, and
/// the line breaks there rather than join across it.
///
/// `first` holds the samples [`uniform`] took across `[a, b]`.
fn refine(
    cx: &mut dyn GraphicCx,
    at: usize,
    first: Vec<Option<GraphicPoint>>,
    (a, b): (f64, f64),
    view: &View,
) -> Refined {
    // A plot whose values are too large to draw takes no more samples.
    if !view.drawable() {
        return Refined::plain(first);
    }
    // An interval not yet tested: the first ones, which the bound always
    // covers, and those that hold an end of the line, whose search ranks
    // below an interval that strays by more than a point.
    let fresh = Open {
        whole: 0,
        anchor: 0.0,
        weight: 1.0,
    };
    // Each sample's x, its y where the function is defined there, and the
    // interval after it while it may be halved.
    let last = first.len().saturating_sub(1);
    let mut nodes: Vec<Node> = first
        .iter()
        .enumerate()
        .map(|(k, p)| {
            let x = p.map_or_else(|| a + (b - a) * (k as f64) / (last.max(1) as f64), |p| p.0);
            let next = first.get(k + 1).copied().flatten();
            let open = (k < last && (p.is_some() || next.is_some())).then_some(fresh);
            Node {
                x,
                y: p.map(|p| p.1),
                open,
            }
        })
        .collect();
    let mut budget = MAX_REFINED;
    for _ in 0..MAX_DEPTH {
        // The intervals this level halves: all of them, or those that
        // strayed most while the samples last, after the steps on their
        // way to being jumps, the longest run first, so that a jump is
        // confirmed though a busy stretch elsewhere wants the samples.
        let mut open: Vec<(usize, u8, f64)> = nodes
            .iter()
            .enumerate()
            .filter_map(|(k, n)| n.open.map(|o| (k, o.whole, o.weight)))
            .collect();
        if open.is_empty() || budget == 0 {
            break;
        }
        if open.len() > budget {
            open.sort_by(|a, b| b.1.cmp(&a.1).then(b.2.total_cmp(&a.2)).then(a.0.cmp(&b.0)));
            open.truncate(budget);
            open.sort_by_key(|a| a.0);
        }
        budget -= open.len();
        let mut chosen = open.into_iter().map(|(k, _, _)| k).peekable();
        let mut next: Vec<Node> = Vec::with_capacity(nodes.len() * 2);
        for k in 0..nodes.len() {
            let node = nodes[k];
            if chosen.peek() != Some(&k) {
                next.push(node);
                continue;
            }
            chosen.next();
            let state = node.open.expect("a chosen interval is open");
            let after = nodes[k + 1];
            let x = (node.x + after.x) / 2.0;
            let y = cx.sample(at, "fn", x).filter(|y| y.is_finite());
            let (left, right) = match (node.y, y, after.y) {
                // Between two samples: halved again where it strays.
                (Some(py), Some(my), Some(qy)) => {
                    match split(view, (node.x, py), (x, my), (after.x, qy), state) {
                        Some((left, right)) => (Some(left), Some(right)),
                        None => {
                            // Straight enough: the middle sample is not needed.
                            next.push(Node { open: None, ..node });
                            continue;
                        }
                    }
                }
                // Undefined between two samples, or at the end of the line:
                // each half that holds an end of the line is halved again
                // to find it, and a half between two samples is tested as
                // any interval.
                (p, m, q) => (
                    ((p.is_some() || m.is_some()) && !view.beside(&[node.x, x])).then_some(fresh),
                    ((m.is_some() || q.is_some()) && !view.beside(&[x, after.x])).then_some(fresh),
                ),
            };
            next.push(Node { open: left, ..node });
            next.push(Node { x, y, open: right });
        }
        nodes = next;
    }
    // A step still whole at the last level is a jump: no line across it.
    // Its sign: up or down.
    let jumps: Vec<Option<bool>> = nodes
        .iter()
        .enumerate()
        .map(|(k, node)| {
            let (py, state, after) = (node.y?, node.open?, nodes.get(k + 1)?);
            let qy = after.y?;
            let r = rise(view, (node.x, py), (after.x, qy));
            (state.whole >= JUMP_LEVELS && r > JUMP_PT && r >= state.anchor * JUMP_KEPT)
                .then_some(qy > py)
        })
        .collect();
    let mut out = Vec::with_capacity(nodes.len());
    let mut unsettled = Vec::with_capacity(nodes.len());
    for (k, node) in nodes.iter().enumerate() {
        out.push(node.y.map(|y| (node.x, y)));
        // An interval still open after the last level, or when the samples
        // ran out, has not settled: the function still strays there, as it
        // does on its way to a pole.
        unsettled.push(node.open.is_some() && node.y.is_some());
        // Two steps either side of one sample, one up and one down, are a
        // spike narrower than the last level, not two jumps: it is drawn.
        let spike =
            |a: Option<bool>, b: Option<bool>| matches!((a, b), (Some(a), Some(b)) if a != b);
        let before = k.checked_sub(1).and_then(|j| jumps[j]);
        let after = jumps.get(k + 1).copied().flatten();
        if jumps[k].is_some() && !spike(before, jumps[k]) && !spike(jumps[k], after) {
            out.push(None);
            unsettled.push(false);
        }
    }
    Refined {
        samples: out,
        unsettled,
    }
}

/// A function's samples after refinement, and for each whether the
/// interval from it to the next has not settled ([`refine`]).
#[derive(Debug, Clone, Default)]
struct Refined {
    samples: Vec<Option<GraphicPoint>>,
    unsettled: Vec<bool>,
}

impl Refined {
    /// Samples that were not refined: every interval settled.
    fn plain(samples: Vec<Option<GraphicPoint>>) -> Self {
        let unsettled = vec![false; samples.len()];
        Self { samples, unsettled }
    }
}

/// A sample of a function being refined.
#[derive(Clone, Copy)]
struct Node {
    /// Where it was taken.
    x: f64,
    /// The function's value there; `None` where it is undefined.
    y: Option<f64>,
    /// The interval from it to the next sample, while it may be halved.
    open: Option<Open>,
}

/// The two halves of the interval from `p` to `q`, whose middle sample is
/// `m`, where it needs halving again: where `m` strays from the line from
/// `p` to `q` by more than [`TOLERANCE_PT`], or where the interval rises
/// by more than [`JUMP_PT`] and `m` leaves most of the rise to one half,
/// as at a jump. `None` where the line from `p` to `q` draws it, or none of
/// it shows.
fn split(
    view: &View,
    p: GraphicPoint,
    m: GraphicPoint,
    q: GraphicPoint,
    state: Open,
) -> Option<(Open, Open)> {
    let (pp, mp, qp) = (view.page(p), view.page(m), view.page(q));
    let stray = distance(pp, qp, mp);
    // Beyond an edge, unless the curve may reach it between the samples.
    // Beyond by more than the middle sample's gap from the chord, the
    // interval's rise and its width together, nothing between the
    // samples is likely to reach the plot.
    let reach = (mp.1 - (pp.1 + qp.1) / 2.0).abs() + (qp.1 - pp.1).abs() + (qp.0 - pp.0).abs();
    if view.hidden(
        [p, m, q],
        if reach.is_nan() { f64::INFINITY } else { reach },
    ) {
        return None;
    }
    let rise = (qp.1 - pp.1).abs();
    let stepped = rise > JUMP_PT && {
        let near = (mp.1 - pp.1).abs().min((mp.1 - qp.1).abs());
        near < rise / 4.0
    };
    if !(stray > TOLERANCE_PT || stepped || stray.is_nan()) {
        return None;
    }
    // A half whose rise is most of the whole's leaves the step whole, and
    // carries the rise its run began with; only where the middle sample
    // lies between the ends, not at a peak or a trough inside the interval.
    // (within the tolerance: a function that falls a little before it
    // jumps up still jumps).
    let between = {
        let (lo, hi) = (pp.1.min(qp.1), pp.1.max(qp.1));
        (lo - mp.1).max(mp.1 - hi) <= TOLERANCE_PT
    };
    let half = |a: GraphicPoint, b: GraphicPoint| {
        let (whole, anchor) = if stepped && between && (b.1 - a.1).abs() > rise * 0.75 {
            let anchor = if state.whole == 0 { rise } else { state.anchor };
            (state.whole.saturating_add(1), anchor)
        } else {
            (0, 0.0)
        };
        Open {
            whole,
            anchor,
            weight: if stray.is_nan() {
                f64::INFINITY
            } else if stepped {
                stray.max(rise)
            } else {
                stray
            },
        }
    };
    Some((half(pp, mp), half(mp, qp)))
}

/// How far `m` lies from the line through `p` and `q`.
fn distance(p: GraphicPoint, q: GraphicPoint, m: GraphicPoint) -> f64 {
    let (dx, dy) = (q.0 - p.0, q.1 - p.1);
    let length = (dx * dx + dy * dy).sqrt();
    if length == 0.0 {
        let (ex, ey) = (m.0 - p.0, m.1 - p.1);
        return (ex * ex + ey * ey).sqrt();
    }
    ((m.0 - p.0) * dy - (m.1 - p.1) * dx).abs() / length
}

/// How far the line from `p` to `q` rises or falls, in points on a plot
/// [`REFERENCE_WIDTH`] wide.
fn rise(view: &View, p: GraphicPoint, q: GraphicPoint) -> f64 {
    (view.page(q).1 - view.page(p).1).abs()
}

/// The pieces of a sampled function inside the plot: each segment between
/// two samples clipped to the plot's edges, so that a line that leaves the
/// plot runs to its edge; a piece ends where the function is undefined or
/// leaves the plot.
fn pieces(
    samples: &[Option<GraphicPoint>],
    xs: (f64, f64),
    ys: (f64, f64),
) -> Vec<Vec<GraphicPoint>> {
    let mut out: Vec<Vec<GraphicPoint>> = Vec::new();
    for pair in samples.windows(2) {
        let (Some(p), Some(q)) = (pair[0], pair[1]) else {
            continue;
        };
        // From beyond one edge to beyond the other in one step: a pole or
        // a jump, not a line across the plot.
        let (lo, hi) = (ys.0.min(ys.1), ys.0.max(ys.1));
        if (p.1 < lo && q.1 > hi) || (p.1 > hi && q.1 < lo) {
            continue;
        }
        let Some((a, b)) = clip(p, q, xs, ys) else {
            continue;
        };
        match out.last_mut() {
            Some(piece) if piece.last() == Some(&a) => piece.push(b),
            _ => out.push(vec![a, b]),
        }
    }
    out
}

/// The part of the segment from `p` to `q` inside the rectangle `xs` by
/// `ys` (Liang–Barsky), its ends unchanged where they are inside.
fn clip(
    p: GraphicPoint,
    q: GraphicPoint,
    xs: (f64, f64),
    ys: (f64, f64),
) -> Option<(GraphicPoint, GraphicPoint)> {
    let (dx, dy) = (q.0 - p.0, q.1 - p.1);
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    for (d, near, far) in [(dx, p.0 - xs.0, xs.1 - p.0), (dy, p.1 - ys.0, ys.1 - p.1)] {
        for (dir, dist) in [(-d, near), (d, far)] {
            if dir == 0.0 {
                if dist < 0.0 {
                    return None;
                }
            } else {
                let t = dist / dir;
                if dir < 0.0 {
                    t0 = t0.max(t);
                } else {
                    t1 = t1.min(t);
                }
            }
        }
    }
    if t0 > t1 {
        return None;
    }
    let at = |t: f64| {
        if t == 0.0 {
            p
        } else if t == 1.0 {
            q
        } else {
            (p.0 + dx * t, p.1 + dy * t)
        }
    };
    Some((at(t0), at(t1)))
}

fn within(p: &GraphicPoint, xs: (f64, f64), ys: (f64, f64)) -> bool {
    let slack = |(a, b): (f64, f64)| (b - a).abs() * 1e-9;
    p.0 >= xs.0 - slack(xs)
        && p.0 <= xs.1 + slack(xs)
        && p.1 >= ys.0 - slack(ys)
        && p.1 <= ys.1 + slack(ys)
}

#[cfg(test)]
mod tests {
    use super::*;
    use folio_component::{Abs, Location, Part, QualifiedName, Size};

    /// A context whose children's functions are Rust functions.
    struct Funcs(Vec<fn(f64) -> f64>, usize);

    impl GraphicCx for Funcs {
        fn sample(&mut self, child: usize, field: &str, x: f64) -> Option<f64> {
            assert_eq!(field, "fn");
            self.1 += 1;
            self.0.get(child).map(|f| f(x))
        }
        fn measure(&mut self, text: &str, size: Abs) -> Option<Size> {
            Some(Size::new(size * (text.len() as f64 * 0.5), size))
        }
    }

    fn instance(name: &str, fields: Vec<(&str, Value)>) -> Instance {
        let mut out = Instance::new(
            QualifiedName::new(&format!("plot.{name}")).unwrap(),
            Location::DETACHED,
        );
        out.fields = fields
            .into_iter()
            .map(|(k, v)| (Name::new(k).unwrap(), v))
            .collect();
        out
    }

    fn plot(fields: Vec<(&str, Value)>, children: Vec<Instance>) -> Instance {
        let mut out = instance("plot", fields);
        out.parts = EcoVec::from([Part::new(Name::new("body").unwrap(), children)]);
        out
    }

    fn arr(values: impl IntoIterator<Item = Value>) -> Value {
        Value::Array(values.into_iter().collect())
    }

    fn n(x: f64) -> Value {
        Value::Number(x.into())
    }

    fn s(text: &str) -> Value {
        Value::Str(text.into())
    }

    #[test]
    fn steps_are_round() {
        assert_eq!(step(4.0), 0.5);
        assert_eq!(step(20.0), 2.0);
        assert_eq!(step(30.0), 5.0);
        assert_eq!(step(1.0), 0.2);
        assert_eq!(step(1000.0), 200.0);
        assert_eq!(
            ticks(0.0, 4.0),
            [0.0, 0.5, 1.0, 1.5, 2.0, 2.5, 3.0, 3.5, 4.0]
        );
        assert_eq!(ticks(0.0, 30.0), [0.0, 5.0, 10.0, 15.0, 20.0, 25.0, 30.0]);
    }

    #[test]
    fn a_function_plot() {
        let p = plot(
            vec![
                ("x", arr([n(0.0), n(4.0), s("t"), s("s")])),
                ("y", arr([n(0.0), n(20.0), s("v"), s("m s^-1")])),
            ],
            vec![instance("series", vec![("domain", arr([n(0.0), n(4.0)]))])],
        );
        let mut cx = Funcs(vec![|t| 4.9 * t], 0);
        let g = draw(&p, &mut cx);
        assert!(g.problems.is_empty(), "{:?}", g.problems);
        // Graph paper, 9 + 11 gridlines, two axes, one line.
        assert_eq!(g.items.len(), 1 + 9 + 11 + 2 + 1);
        let Primitive::Path { points, .. } = &g.items.last().unwrap().primitive else {
            panic!()
        };
        // A straight line needs no refining.
        assert_eq!(points.len(), FIRST_SAMPLES + 1);
        assert_eq!(g.items.last().unwrap().within, Some(0));
        let Primitive::Axis { title, .. } = &g.items[21].primitive else {
            panic!()
        };
        assert_eq!(
            title.as_ref().unwrap(),
            &AxisTitle::new("t", Some("s".into()))
        );
    }

    #[test]
    fn sampling_follows_curvature() {
        let p = plot(
            vec![("x", arr([n(0.0), n(1.0)])), ("y", arr([n(0.0), n(1.0)]))],
            vec![instance("series", vec![])],
        );
        let mut cx = Funcs(vec![|x| libm_free_sqrt(x)], 0);
        let g = draw(&p, &mut cx);
        let Primitive::Path { points, .. } = &g.items.last().unwrap().primitive else {
            panic!()
        };
        let points = data(&g, points);
        // The square root bends sharply near 0: more samples there.
        let near = points.iter().filter(|p| p.0 < 1.0 / 64.0).count();
        let far = points.iter().filter(|p| p.0 > 1.0 - 1.0 / 64.0).count();
        assert!(near > far + 3, "{near} {far}");
    }

    /// The points of a line in the data's coordinates, from the frame the
    /// plot is drawn in.
    fn data(g: &Graphic, points: &[GraphicPoint]) -> Vec<GraphicPoint> {
        let axes: Vec<_> = g
            .items
            .iter()
            .filter_map(|i| match &i.primitive {
                Primitive::Axis {
                    from, to, range, ..
                } => Some((*from, *to, *range)),
                _ => None,
            })
            .collect();
        let (_, xt, xr) = axes[0];
        let (_, yt, yr) = axes[1];
        points
            .iter()
            .map(|p| {
                (
                    xr.0 + p.0 / xt.0 * (xr.1 - xr.0),
                    yr.0 + p.1 / yt.1 * (yr.1 - yr.0),
                )
            })
            .collect()
    }

    /// The tolerance follows the plot's height: neither the function's
    /// values past the x range nor its own small spread set it.
    #[test]
    fn tolerance_follows_the_plot() {
        let steep = plot(
            vec![("x", arr([n(0.0), n(2.0)]))],
            vec![instance("series", vec![("domain", arr([n(0.0), n(20.0)]))])],
        );
        let mut cx = Funcs(vec![|t| t * t * t * t], 0);
        let g = draw(&steep, &mut cx);
        let Primitive::Path { points, .. } = &g.items.last().unwrap().primitive else {
            panic!()
        };
        // The part within the plot is refined, not a handful of segments.
        assert!(points.len() > 12, "{}", points.len());

        // A kink a thousandth of the plot's height deep: refined at its
        // own spread it would take every halving; at the plot's height,
        // none.
        let flat = plot(vec![], vec![instance("series", vec![])]);
        let mut cx = Funcs(vec![|t| 100.0 + 0.01 * libm_free_sqrt((t - 0.5).abs())], 0);
        let _ = draw(&flat, &mut cx);
        // The first samples, and the middle of each interval to test it.
        assert_eq!(cx.1, 2 * FIRST_SAMPLES + 1);
    }

    /// The pieces of the lines a plot draws for its first series, in the
    /// data's coordinates.
    fn lines(g: &Graphic) -> Vec<Vec<GraphicPoint>> {
        g.items
            .iter()
            .filter(|i| i.within == Some(0))
            .map(|i| match &i.primitive {
                Primitive::Path { points, .. } => data(g, points),
                _ => panic!(),
            })
            .collect()
    }

    /// A straight line takes its first samples and one test of each
    /// interval; a sharp peak takes many more, near the peak.
    #[test]
    fn samples_follow_the_curve() {
        let p = |y: (f64, f64)| {
            plot(
                vec![("x", arr([n(0.0), n(1.0)])), ("y", arr([n(y.0), n(y.1)]))],
                vec![instance("series", vec![])],
            )
        };
        let mut line = Funcs(vec![|x| 0.2 + 0.5 * x], 0);
        let _ = draw(&p((0.0, 1.0)), &mut line);
        assert_eq!(line.1, 2 * FIRST_SAMPLES + 1);

        let mut peak = Funcs(vec![|x| 1.0 / (1.0 + 2500.0 * (x - 0.5) * (x - 0.5))], 0);
        let g = draw(&p((0.0, 1.0)), &mut peak);
        assert!(peak.1 > line.1 + FIRST_SAMPLES, "{}", peak.1);
        assert!(peak.1 <= FIRST_SAMPLES + 1 + MAX_REFINED);
        let points: Vec<_> = lines(&g).concat();
        let near = points.iter().filter(|p| (p.0 - 0.5).abs() < 0.05).count();
        let far = points.iter().filter(|p| p.0 < 0.1).count();
        assert!(near > 4 * far, "{near} {far}");
        // The top of the peak is found, between the first samples.
        let top = points.iter().map(|p| p.1).fold(f64::MIN, f64::max);
        assert!(top > 0.999, "{top}");
    }

    /// `1/x` across 0: two pieces, neither crossing the pole.
    #[test]
    fn a_pole_breaks_the_line() {
        let p = plot(
            vec![
                ("x", arr([n(-1.0), n(1.1)])),
                ("y", arr([n(-10.0), n(10.0)])),
            ],
            vec![instance("series", vec![])],
        );
        let mut cx = Funcs(vec![|x| 1.0 / x], 0);
        let g = draw(&p, &mut cx);
        let pieces = lines(&g);
        assert_eq!(pieces.len(), 2, "{pieces:?}");
        assert!(pieces[0].iter().all(|p| p.0 < 0.0 && p.1 < 0.0));
        assert!(pieces[1].iter().all(|p| p.0 > 0.0 && p.1 > 0.0));
        assert!(cx.1 <= FIRST_SAMPLES + 1 + MAX_REFINED);
    }

    /// The y range of an axis, from the plot's second axis.
    fn y_range(g: &Graphic) -> (f64, f64) {
        g.items
            .iter()
            .filter_map(|i| match &i.primitive {
                Primitive::Axis { range, .. } => Some(*range),
                _ => None,
            })
            .nth(1)
            .unwrap()
    }

    /// A pole does not stretch an automatic y range until the rest of the
    /// curve hugs the axes: `1/x` across 0 keeps its arms readable, while
    /// a function that grows fast with no break, `exp(x)`, keeps its whole
    /// range, and so does a pole at an end of the domain no further than
    /// the curve's own size allows.
    #[test]
    fn a_pole_leaves_the_range_readable() {
        let p = |x: (f64, f64)| {
            plot(
                vec![("x", arr([n(x.0), n(x.1)]))],
                vec![instance("series", vec![])],
            )
        };
        let g = draw(&p((-1.0, 1.1)), &mut Funcs(vec![|x| 1.0 / x], 0));
        let (lo, hi) = y_range(&g);
        assert!(lo >= -50.0 && hi <= 50.0, "{lo} {hi}");
        assert!(lo <= -5.0 && hi >= 5.0, "{lo} {hi}");
        // Both arms are drawn, reaching the plot's edges.
        assert_eq!(lines(&g).len(), 2);

        // `exp(x)` on 0..10 grows to 22026 with no pole: its whole range.
        fn exp(x: f64) -> f64 {
            // e^x as (e^(x/16))^16, the inner power by its series.
            let y = x / 16.0;
            let (mut term, mut sum) = (1.0, 1.0);
            for k in 1..30 {
                term *= y / f64::from(k);
                sum += term;
            }
            let mut out = sum;
            for _ in 0..4 {
                out *= out;
            }
            out
        }
        let g = draw(&p((0.0, 10.0)), &mut Funcs(vec![exp], 0));
        assert!(y_range(&g).1 >= 22026.0, "{:?}", y_range(&g));

        // A tall, narrow peak settles, so it keeps its top: 1 against a
        // median value of about 0.02.
        let g = draw(
            &p((0.0, 1.0)),
            &mut Funcs(vec![|x| 1.0 / (1.0 + 2500.0 * (x - 0.5) * (x - 0.5))], 0),
        );
        assert!(y_range(&g).1 >= 1.0, "{:?}", y_range(&g));

        // A decay switched on at a jump settles at its value there: its
        // whole height shapes the range.
        let g = draw(
            &p((-5.0, 5.0)),
            &mut Funcs(vec![|t| if t < 0.0 { 0.0 } else { 10.0 * decay(t) }], 0),
        );
        assert!(y_range(&g).1 >= 10.0, "{:?}", y_range(&g));

        // A pole on a curve far from zero: the arms reach as far as the
        // curve's spread about its median allows, not ten times its
        // distance from zero (3,000); the range starts at zero, as every
        // automatic range does.
        let g = draw(
            &p((0.0, 1.0)),
            &mut Funcs(vec![|x| 300.0 + 1.0 / (x - 0.5)], 0),
        );
        let (lo, hi) = y_range(&g);
        assert!(lo >= 0.0 && hi <= 500.0, "{lo} {hi}");

        // A fast oscillation that runs out of samples is no pole.
        let g = draw(
            &p((0.0, 10.0)),
            &mut Funcs(vec![|x| decay(x) * sine(50.0 * x)], 0),
        );
        assert!(y_range(&g).1 >= 0.9, "{:?}", y_range(&g));

        // At most two bounds of samples past the first, where the range
        // shrinks and the function is refined again.
        let mut cx = Funcs(vec![|x| 1.0 / x], 0);
        let _ = draw(&p((-1.0, 1.1)), &mut cx);
        assert!(cx.1 <= FIRST_SAMPLES + 1 + 2 * MAX_REFINED, "{}", cx.1);

        // A curve flat but for an arm that runs to a pole: the arm shows.
        let g = draw(
            &p((0.0, 1.0)),
            &mut Funcs(vec![|x| if x < 0.7 { 0.0 } else { 1.0 / (x - 0.7) }], 0),
        );
        let hi = y_range(&g).1;
        assert!((10.0..=200.0).contains(&hi), "{hi}");

        // `1/x` from 0: a pole at the end of the domain, capped too.
        let g = draw(&p((0.0, 1.0)), &mut Funcs(vec![|x| 1.0 / x], 0));
        assert!(y_range(&g).1 <= 100.0, "{:?}", y_range(&g));
    }

    /// A jump between two values inside the plot breaks the line rather
    /// than join them with a line no function draws.
    #[test]
    fn a_jump_breaks_the_line() {
        let p = plot(
            vec![("x", arr([n(0.0), n(1.0)])), ("y", arr([n(0.0), n(2.0)]))],
            vec![instance("series", vec![])],
        );
        let mut cx = Funcs(vec![|x| if x < 0.501 { 0.5 } else { 1.5 }], 0);
        let g = draw(&p, &mut cx);
        let pieces = lines(&g);
        assert_eq!(pieces.len(), 2, "{pieces:?}");
        for piece in &pieces {
            let first = piece[0].1;
            assert!(piece.iter().all(|p| p.1 == first), "{piece:?}");
        }
        // The pieces end close to the jump.
        let gap = pieces[1][0].0 - pieces[0].last().unwrap().0;
        assert!(gap > 0.0 && gap < 1e-3, "{gap}");

        // A steep line is no jump, however steep.
        let mut cx = Funcs(vec![|x| ((x - 0.5) * 400.0).clamp(-1.0, 1.0) + 1.0], 0);
        let g = draw(&p, &mut cx);
        assert_eq!(lines(&g).len(), 1);
    }

    /// An upright tangent is no jump: a cube root through 0 and a fourth
    /// root from 0 are each one unbroken line, from where they start.
    #[test]
    fn an_upright_tangent_is_no_jump() {
        let p = |x0: f64| {
            plot(
                vec![("x", arr([n(x0), n(1.0)])), ("y", arr([n(x0), n(1.0)]))],
                vec![instance("series", vec![])],
            )
        };
        /// A cube root without the platform's maths library, by halving.
        fn cbrt(x: f64) -> f64 {
            let (mut lo, mut hi) = (0.0_f64, x.abs().max(1.0));
            for _ in 0..100 {
                let mid = (lo + hi) / 2.0;
                if mid * mid * mid < x.abs() {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            x.signum() * lo
        }
        let g = draw(&p(-1.0), &mut Funcs(vec![cbrt], 0));
        assert_eq!(lines(&g).len(), 1, "{:?}", lines(&g));
        let g = draw(&p(0.0), &mut Funcs(vec![|x| x.max(0.0).sqrt().sqrt()], 0));
        let pieces = lines(&g);
        assert_eq!(pieces.len(), 1);
        assert_eq!(pieces[0][0], (0.0, 0.0));
    }

    /// A curve that dips into the plot between samples beyond its edge
    /// is found, though its samples all lie beyond the edge.
    #[test]
    fn a_dip_between_samples_is_drawn() {
        let p = plot(
            vec![("x", arr([n(0.0), n(1.0)])), ("y", arr([n(0.0), n(1.0)]))],
            vec![instance("series", vec![])],
        );
        let mut cx = Funcs(vec![|x| 1e6 * (x - 0.5037) * (x - 0.5037)], 0);
        let g = draw(&p, &mut cx);
        let low = lines(&g)
            .concat()
            .iter()
            .map(|p| p.1)
            .fold(f64::MAX, f64::min);
        assert!(low < 0.01, "{low}");
    }

    /// A jump beside a stretch that takes every sample is still found,
    /// and a plot too large to draw takes no samples past its first.
    #[test]
    fn jumps_come_before_the_bound() {
        let p = plot(
            vec![("x", arr([n(0.0), n(1.0)])), ("y", arr([n(-1.0), n(2.0)]))],
            vec![instance("series", vec![])],
        );
        let mut cx = Funcs(
            vec![|x| sine(1.0 / x) * 0.5 + if x > 0.7 { 1.0 } else { 0.0 }],
            0,
        );
        let g = draw(&p, &mut cx);
        let pieces = lines(&g);
        let across = pieces
            .iter()
            .any(|p| p.iter().any(|p| p.0 < 0.69) && p.iter().any(|p| p.0 > 0.71));
        assert!(!across, "the line joins across the jump at 0.7");

        let huge = plot(
            vec![("x", arr([n(-1e308), n(1e308)]))],
            vec![instance("series", vec![])],
        );
        let mut cx = Funcs(vec![|x| x], 0);
        let _ = draw(&huge, &mut cx);
        assert_eq!(cx.1, FIRST_SAMPLES + 1);
    }

    /// `sin(1/x)` near 0 never settles: its samples stay within the bound,
    /// and every line stays inside the plot.
    #[test]
    fn an_endless_wiggle_is_bounded() {
        let p = plot(
            vec![("x", arr([n(0.0), n(1.0)])), ("y", arr([n(-1.0), n(1.0)]))],
            vec![instance("series", vec![])],
        );
        let mut cx = Funcs(vec![|x| sine(1.0 / x)], 0);
        let g = draw(&p, &mut cx);
        assert!(cx.1 <= FIRST_SAMPLES + 1 + MAX_REFINED, "{}", cx.1);
        let pieces = lines(&g);
        assert!(!pieces.is_empty());
        for p in pieces.concat() {
            assert!(
                p.0 >= -1e-9 && p.0 <= 1.0 + 1e-9 && p.1.abs() <= 1.0 + 1e-9,
                "{p:?}"
            );
        }
        // Away from 0 the curve is smooth and drawn in one piece.
        let away: Vec<usize> = pieces
            .iter()
            .enumerate()
            .filter(|(_, p)| p.iter().any(|p| p.0 > 0.3))
            .map(|(k, _)| k)
            .collect();
        assert_eq!(away.len(), 1, "{away:?}");
        let mut again = Funcs(vec![|x| sine(1.0 / x)], 0);
        assert_eq!(lines(&draw(&p, &mut again)), pieces, "deterministic");
    }

    /// Where a function becomes undefined, its line runs to the edge of
    /// where it is defined, found by halving.
    #[test]
    fn a_line_runs_to_where_it_ends() {
        let p = plot(
            vec![("x", arr([n(-1.0), n(1.0)])), ("y", arr([n(0.0), n(1.0)]))],
            vec![instance("series", vec![])],
        );
        // Defined on [-0.7, 0.7] only, which no first sample hits.
        let mut cx = Funcs(
            vec![|x| {
                if x.abs() <= 0.7 {
                    (0.49 - x * x).max(0.0).sqrt()
                } else {
                    f64::NAN
                }
            }],
            0,
        );
        let g = draw(&p, &mut cx);
        let pieces = lines(&g);
        assert_eq!(pieces.len(), 1);
        let (first, last) = (pieces[0][0].0, pieces[0].last().unwrap().0);
        assert!((first + 0.7).abs() < 1e-3, "{first}");
        assert!((last - 0.7).abs() < 1e-3, "{last}");
    }

    /// A sine for the tests, without the platform's maths library: the
    /// angle reduced to within a quarter turn of 0, then a Taylor series.
    fn sine(x: f64) -> f64 {
        let tau = 2.0 * std::f64::consts::PI;
        let mut r = x - (x / tau).round() * tau;
        if r > std::f64::consts::FRAC_PI_2 {
            r = std::f64::consts::PI - r;
        } else if r < -std::f64::consts::FRAC_PI_2 {
            r = -std::f64::consts::PI - r;
        }
        let (mut term, mut sum) = (r, r);
        for k in 1..12 {
            term *= -r * r / f64::from((2 * k) * (2 * k + 1));
            sum += term;
        }
        sum
    }

    /// `e^-x` for the tests, without the platform's maths library.
    fn decay(x: f64) -> f64 {
        // e^(-x) as (e^(-x/64))^64, the inner power by its series.
        let y = -x / 64.0;
        let (mut term, mut sum) = (1.0, 1.0);
        for k in 1..20 {
            term *= y / f64::from(k);
            sum += term;
        }
        let mut out = sum;
        for _ in 0..6 {
            out *= out;
        }
        out
    }

    fn libm_free_sqrt(x: f64) -> f64 {
        x.max(0.0).sqrt()
    }

    #[test]
    fn data_with_a_header() {
        let rows = arr([
            arr([s("t"), s("v"), s("dv")]),
            arr([s("0"), s("0.1"), s("0.2")]),
            arr([s("1"), s("4.8"), s("0.2")]),
            arr([s("2"), s("x"), s("0.2")]),
            arr([s("3"), s("14.9"), s("0.3")]),
        ]);
        let p = plot(
            vec![],
            vec![instance(
                "series",
                vec![("data", rows), ("x", s("t")), ("y", s("v"))],
            )],
        );
        let g = draw(&p, &mut Funcs(vec![], 0));
        assert_eq!(g.problems.len(), 1, "{:?}", g.problems);
        assert!(g.problems[0].message.contains("row 4"));
        let line = g
            .items
            .iter()
            .find(|i| i.within == Some(0) && i.element.is_none())
            .unwrap();
        let Primitive::Path { points, .. } = &line.primitive else {
            panic!()
        };
        let points = data(&g, points);
        let expected = [(0.0, 0.1), (1.0, 4.8), (3.0, 14.9)];
        assert_eq!(points.len(), expected.len());
        for (p, q) in points.iter().zip(expected) {
            assert!(
                (p.0 - q.0).abs() < 1e-9 && (p.1 - q.1).abs() < 1e-9,
                "{points:?}"
            );
        }
        // A point each, before the line.
        let marks = g
            .items
            .iter()
            .filter(|i| i.element.as_ref().is_some_and(|e| e.as_str() == POINT))
            .count();
        assert_eq!(marks, 3);
        // The ranges round out to ticks, from zero.
        let Primitive::Axis { range, ticks, .. } = &g
            .items
            .iter()
            .find(|i| matches!(i.primitive, Primitive::Axis { .. }))
            .unwrap()
            .primitive
        else {
            panic!()
        };
        assert!((range.1 - 3.18).abs() < 1e-9, "{range:?}");
        assert_eq!(ticks.last(), Some(&3.0));
    }

    /// The bars of a data series' errors: one per point along y and one
    /// along x, each in an `errorbar`, cut off at the plot's edges; the
    /// automatic ranges take them in.
    #[test]
    fn error_bars() {
        let rows = arr([
            arr([s("t"), s("v"), s("dv"), s("dt")]),
            arr([s("1"), s("2"), s("0.5"), s("")]),
            arr([s("2"), s("4"), s("-1.5"), s("0.25")]),
        ]);
        let series = |_: Value| {
            instance(
                "series",
                vec![
                    ("data", rows.clone()),
                    ("x", s("t")),
                    ("y", s("v")),
                    ("errors", s("dv")),
                    ("xerrors", s("dt")),
                ],
            )
        };
        let bars = |g: &Graphic| -> Vec<Vec<GraphicPoint>> {
            g.items
                .iter()
                .filter(|i| i.element.as_ref().is_some_and(|e| e.as_str() == ERRORBAR))
                .map(|i| {
                    assert_eq!(i.within, Some(0));
                    match &i.primitive {
                        Primitive::Path { points, .. } => data(g, points),
                        _ => panic!(),
                    }
                })
                .collect()
        };
        let close =
            |a: GraphicPoint, b: GraphicPoint| (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9;

        let g = draw(
            &plot(vec![], vec![series(Value::None)]),
            &mut Funcs(vec![], 0),
        );
        assert!(g.problems.is_empty(), "{:?}", g.problems);
        let found = bars(&g);
        // The first point has no x error (a blank cell); the second's
        // y error is its size, whatever its sign.
        assert_eq!(found.len(), 3, "{found:?}");
        assert!(close(found[0][0], (1.0, 1.5)) && close(found[0][1], (1.0, 2.5)));
        assert!(close(found[1][0], (2.0, 2.5)) && close(found[1][1], (2.0, 5.5)));
        assert!(close(found[2][0], (1.75, 4.0)) && close(found[2][1], (2.25, 4.0)));
        // The automatic y range takes in the top of the last bar.
        let Primitive::Axis { range, .. } = &g
            .items
            .iter()
            .filter(|i| matches!(i.primitive, Primitive::Axis { .. }))
            .nth(1)
            .unwrap()
            .primitive
        else {
            panic!()
        };
        assert!(range.1 >= 5.5, "{range:?}");

        // Given ranges cut the bars off at the plot's edges.
        let g = draw(
            &plot(
                vec![("x", arr([n(0.0), n(3.0)])), ("y", arr([n(0.0), n(5.0)]))],
                vec![series(Value::None)],
            ),
            &mut Funcs(vec![], 0),
        );
        let found = bars(&g);
        assert!(close(found[1][1], (2.0, 5.0)), "{found:?}");
    }

    /// An error bar the plot's edge cuts off says so by its classes, so
    /// that the cut end has no bar; an error column alone makes no header
    /// of a first row of numbers; an error that is no number draws no bar,
    /// with a warning.
    #[test]
    fn cut_bars_headers_and_bad_errors() {
        let p = |rows: Value, fields: Vec<(&'static str, Value)>, y: Option<(f64, f64)>| {
            let mut f = vec![("data", rows)];
            f.extend(fields);
            let axes = match y {
                Some((a, b)) => vec![("x", arr([n(0.0), n(4.0)])), ("y", arr([n(a), n(b)]))],
                None => vec![],
            };
            plot(axes, vec![instance("series", f)])
        };
        let classes = |g: &Graphic| -> Vec<Option<String>> {
            g.items
                .iter()
                .filter(|i| i.element.as_ref().is_some_and(|e| e.as_str() == ERRORBAR))
                .map(|i| i.class.as_ref().map(|c| c.to_string()))
                .collect()
        };
        // A bar from 2 to 6 in a plot up to 5: its head is cut.
        let rows = arr([
            arr([s("t"), s("v"), s("dv")]),
            arr([s("1"), s("4"), s("2")]),
            arr([s("2"), s("2"), s("1")]),
        ]);
        let g = draw(
            &p(
                rows,
                vec![("x", s("t")), ("y", s("v")), ("errors", s("dv"))],
                Some((0.0, 5.0)),
            ),
            &mut Funcs(vec![], 0),
        );
        assert_eq!(classes(&g), [Some("cut-head".into()), None]);

        // No header: the error column named alone keeps the first row.
        let rows = arr([arr([n(1.0), n(2.0), n(0.5)]), arr([n(2.0), n(4.0), n(0.5)])]);
        let g = draw(
            &p(rows, vec![("errors", s("dv"))], None),
            &mut Funcs(vec![], 0),
        );
        let marks = g
            .items
            .iter()
            .filter(|i| i.element.as_ref().is_some_and(|e| e.as_str() == POINT))
            .count();
        assert_eq!(marks, 2, "{:?}", g.problems);

        // An error that is no number: no bar, and a warning.
        let rows = arr([
            arr([s("t"), s("v"), s("dv")]),
            arr([s("1"), s("2"), s("n/a")]),
            arr([s("2"), s("3"), s("0.5")]),
        ]);
        let g = draw(
            &p(
                rows,
                vec![("x", s("t")), ("y", s("v")), ("errors", s("dv"))],
                None,
            ),
            &mut Funcs(vec![], 0),
        );
        assert_eq!(classes(&g).len(), 1);
        assert!(
            g.problems
                .iter()
                .any(|p| p.message.contains("errors are not numbers")),
            "{:?}",
            g.problems
        );
    }

    /// A bar chart of categories: a rectangle per bar inside its series,
    /// the categories' names below the x axis, no ticks of numbers there,
    /// and a y range from zero that takes in the stacked tops.
    #[test]
    fn a_bar_chart_of_categories() {
        let bars = |name: &str, rows: &[(&str, f64)], stack: bool| {
            let mut data = vec![arr([s("source"), s(name)])];
            data.extend(rows.iter().map(|(c, v)| arr([s(c), n(*v)])));
            instance(
                "series",
                vec![
                    ("data", arr(data)),
                    ("x", s("source")),
                    ("y", s(name)),
                    ("kind", s("bar")),
                    ("stack", Value::Bool(stack)),
                ],
            )
        };
        let p = plot(
            vec![],
            vec![
                bars("a", &[("coal", 4.0), ("wind", 1.0)], true),
                bars("b", &[("wind", 2.0), ("solar", 3.0)], true),
            ],
        );
        let g = draw(&p, &mut Funcs(vec![], 0));
        assert!(g.problems.is_empty(), "{:?}", g.problems);
        let labels: Vec<_> = g
            .items
            .iter()
            .filter_map(|i| match &i.primitive {
                Primitive::Label { text, .. } => Some((text.as_str(), i.class.as_deref())),
                _ => None,
            })
            .collect();
        assert_eq!(
            labels,
            [
                ("coal", Some("category")),
                ("wind", Some("category")),
                ("solar", Some("category"))
            ]
        );
        let rects: Vec<_> = g
            .items
            .iter()
            .filter(|i| matches!(i.primitive, Primitive::Shape { .. }))
            .map(|i| i.within)
            .collect();
        assert_eq!(rects, [Some(0), Some(0), Some(1), Some(1)]);
        let axes: Vec<_> = g
            .items
            .iter()
            .filter_map(|i| match &i.primitive {
                Primitive::Axis { ticks, range, .. } => Some((ticks.len(), *range)),
                _ => None,
            })
            .collect();
        // No ticks along x; y from 0 past the stack of wind, 1 + 2.
        assert_eq!(axes[0].0, 0);
        assert_eq!(axes[1].1.0, 0.0);
        assert!(axes[1].1.1 >= 4.0, "{axes:?}");
    }

    /// On an axis of categories every x is one by its name, whether or
    /// not it reads as a number: grades `U`, `4`, `5`.
    #[test]
    fn grades_are_categories() {
        let data = arr([
            arr([s("grade"), s("n")]),
            arr([s("U"), n(1.0)]),
            arr([s("4"), n(5.0)]),
            arr([s("5"), n(7.0)]),
        ]);
        let p = plot(
            vec![],
            vec![instance(
                "series",
                vec![
                    ("data", data),
                    ("x", s("grade")),
                    ("y", s("n")),
                    ("kind", s("bar")),
                ],
            )],
        );
        let g = draw(&p, &mut Funcs(vec![], 0));
        assert!(g.problems.is_empty(), "{:?}", g.problems);
        let shapes = g
            .items
            .iter()
            .filter(|i| matches!(i.primitive, Primitive::Shape { .. }))
            .count();
        assert_eq!(shapes, 3);
    }

    /// A histogram series draws a rectangle per bin with its count, and a
    /// bar series without data, or an `x` range on categories, is warned of.
    #[test]
    fn histograms_and_warnings() {
        let values = arr([arr([s("t")]), arr([n(1.0)]), arr([n(1.5)]), arr([n(3.0)])]);
        let p = plot(
            vec![],
            vec![instance(
                "series",
                vec![
                    ("data", values),
                    ("x", s("t")),
                    ("kind", s("histogram")),
                    ("bins", arr([n(0.0), n(2.0), n(4.0)])),
                ],
            )],
        );
        let g = draw(&p, &mut Funcs(vec![], 0));
        assert!(g.problems.is_empty(), "{:?}", g.problems);
        let rects = g
            .items
            .iter()
            .filter(|i| matches!(i.primitive, Primitive::Shape { .. }))
            .count();
        assert_eq!(rects, 2);

        let p = plot(
            vec![("x", arr([n(0.0), n(3.0)]))],
            vec![
                instance("series", vec![("kind", s("bar"))]),
                instance(
                    "series",
                    vec![("data", arr([arr([s("a"), n(1.0)])])), ("kind", s("bar"))],
                ),
            ],
        );
        let g = draw(&p, &mut Funcs(vec![], 0));
        let messages: Vec<_> = g.problems.iter().map(|p| p.message.as_str()).collect();
        assert!(
            messages.iter().any(|m| m.contains("which it has none of")),
            "{messages:?}"
        );
        assert!(
            messages
                .iter()
                .any(|m| m.contains("x axis is of categories")),
            "{messages:?}"
        );
    }

    /// A context whose plot has the properties it lists.
    struct Props(Vec<(&'static str, Value)>);

    impl GraphicCx for Props {
        fn sample(&mut self, _: usize, _: &str, x: f64) -> Option<f64> {
            Some(x)
        }
        fn measure(&mut self, text: &str, size: Abs) -> Option<Size> {
            Some(Size::new(size * (text.len() as f64 * 0.5), size))
        }
        fn property(&self, child: Option<usize>, name: &str) -> Option<Value> {
            if child.is_some() {
                return None;
            }
            self.0
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| v.clone())
        }
    }

    /// An axis as drawn: its ends, how many ticks, its title and its
    /// minor ticks.
    type Drawn = (
        GraphicPoint,
        GraphicPoint,
        usize,
        Option<AxisTitle>,
        Vec<f64>,
    );

    fn axes(g: &Graphic) -> Vec<Drawn> {
        let page = |g: &Graphic, p: GraphicPoint| data(g, &[p])[0];
        g.items
            .iter()
            .filter_map(|i| match &i.primitive {
                Primitive::Axis {
                    from,
                    to,
                    ticks,
                    title,
                    ..
                } => Some((
                    page(g, *from),
                    page(g, *to),
                    ticks.len(),
                    title.clone(),
                    i.minor_ticks.to_vec(),
                )),
                _ => None,
            })
            .collect()
    }

    /// `axis-style` places the axes: at the left and the foot, there with
    /// the box closed, or through the origin; `axis-title-form` joins the
    /// titles; the axes carry minor ticks between their ticks.
    #[test]
    fn axis_styles_and_title_forms() {
        let p = plot(
            vec![
                ("x", arr([n(-2.0), n(4.0), s("t"), s("s")])),
                ("y", arr([n(-1.0), n(2.0), s("v"), s("m s^-1")])),
            ],
            vec![instance("series", vec![])],
        );
        let keyword = |k: &str| Value::Keyword(Name::new(k).unwrap());

        let g = draw(&p, &mut Props(vec![]));
        let plain = axes(&g);
        assert_eq!(plain.len(), 2);
        // At the left and the foot, titles with a slash.
        assert!((plain[0].0.1 - -1.0).abs() < 1e-9 && (plain[1].0.0 - -2.0).abs() < 1e-9);
        assert_eq!(plain[0].3.as_ref().unwrap().form, AxisTitleForm::Slash);
        // Minor ticks between the ticks: x by 1 in fifths, y by 0.5 in
        // fifths, none on a tick.
        assert!(
            plain[0].4.contains(&0.2) && !plain[0].4.contains(&1.0),
            "{:?}",
            plain[0].4
        );
        assert!(
            plain[1]
                .4
                .iter()
                .all(|v| (v / 0.5 - (v / 0.5).round()).abs() > 1e-9)
        );

        let g = draw(
            &p,
            &mut Props(vec![
                (AXIS_STYLE, keyword("crossing")),
                (AXIS_TITLE_FORM, keyword("parentheses")),
            ]),
        );
        let crossing = axes(&g);
        // Through the origin.
        assert!(
            crossing[0].0.1.abs() < 1e-9 && crossing[1].0.0.abs() < 1e-9,
            "{crossing:?}"
        );
        assert_eq!(
            crossing[1].3.as_ref().unwrap().form,
            AxisTitleForm::Parentheses
        );
        // The origin is labelled once: the x axis, which the y axis runs on
        // through, has no tick at 0; the y axis keeps its 0.
        assert_eq!(crossing[0].2, plain[0].2 - 1);
        assert_eq!(crossing[1].2, plain[1].2);

        let g = draw(&p, &mut Props(vec![(AXIS_STYLE, keyword("box"))]));
        let boxed = axes(&g);
        // Two more lines, without ticks or titles, at the top and right.
        assert_eq!(boxed.len(), 4);
        assert!(boxed[2..].iter().all(|a| a.2 == 0 && a.3.is_none()));
        // They meet the ends of the axes: the top at the y axis's end, the
        // right at the x axis's.
        assert!((boxed[2].0.1 - boxed[1].1.1).abs() < 1e-9, "{boxed:?}");
        assert!((boxed[3].0.0 - boxed[0].1.0).abs() < 1e-9, "{boxed:?}");
    }

    #[test]
    fn minor_ticks_divide_the_steps() {
        // A step of 1 in fifths, of 2 in quarters, of 5 in fifths.
        assert_eq!(minor_ticks(0.0, 6.0).len(), 6 * 4);
        assert_eq!(minor_ticks(0.0, 1.0).len(), 5 * 3);
        let two = minor_ticks(0.0, 12.0);
        assert!(two.contains(&0.5) && !two.contains(&2.0), "{two:?}");
        let five = minor_ticks(0.0, 30.0);
        assert!(five.contains(&1.0) && !five.contains(&5.0), "{five:?}");
    }

    /// A context that shows the equations of fits.
    struct Show;

    impl GraphicCx for Show {
        fn sample(&mut self, _: usize, _: &str, _: f64) -> Option<f64> {
            None
        }
        fn measure(&mut self, text: &str, size: Abs) -> Option<Size> {
            Some(Size::new(size * (text.len() as f64 * 0.5), size))
        }
        fn property(&self, _: Option<usize>, name: &str) -> Option<Value> {
            (name == SHOW_EQUATION).then_some(Value::Bool(true))
        }
    }

    /// A fit draws its curve inside the series whose class it names,
    /// wrapped in a `fit`, with its equation where `show-equation` asks;
    /// a fit of no series is warned of.
    #[test]
    fn a_fit_of_a_series() {
        let data = arr([
            arr([s("t"), s("v")]),
            arr([n(0.0), n(1.0)]),
            arr([n(1.0), n(3.0)]),
            arr([n(2.0), n(5.0)]),
        ]);
        let mut measured = instance("series", vec![("data", data), ("x", s("t")), ("y", s("v"))]);
        measured
            .fields
            .push((Name::new("class").unwrap(), arr([s("measured")])));
        let fit = instance("fit", vec![("of", s("measured")), ("model", s("linear"))]);
        let p = plot(
            vec![
                ("x", arr([n(0.0), n(2.0), s("t"), s("s")])),
                ("y", arr([n(0.0), n(6.0), s("v"), s("m s^-1")])),
            ],
            vec![measured, fit],
        );
        let g = draw(&p, &mut Show);
        assert!(g.problems.is_empty(), "{:?}", g.problems);
        let curve = g
            .items
            .iter()
            .find(|i| i.element.as_ref().is_some_and(|e| e.as_str() == FIT))
            .unwrap();
        // Inside the fit itself, which its own steps and styles reach.
        assert_eq!(curve.within, Some(1));
        let label = curve.label.as_ref().unwrap();
        assert_eq!(
            label.pieces.as_slice(),
            [folio_component::LabelPiece::Math(
                "v = 2.00 t + 1.00".into()
            )]
        );
        // Without `show-equation`, no label.
        let g = draw(&p, &mut Funcs(vec![], 0));
        let curve = g
            .items
            .iter()
            .find(|i| i.element.as_ref().is_some_and(|e| e.as_str() == FIT))
            .unwrap();
        assert!(curve.label.is_none());

        // A straight line from below the plot to above it crosses it.
        let crossing = plot(
            vec![("x", arr([n(0.0), n(7.0)])), ("y", arr([n(0.0), n(12.0)]))],
            vec![
                {
                    let mut m = instance(
                        "series",
                        vec![(
                            "data",
                            arr([
                                arr([n(1.0), n(1.0)]),
                                arr([n(3.0), n(5.0)]),
                                arr([n(5.0), n(9.0)]),
                            ]),
                        )],
                    );
                    m.fields.push((Name::new("class").unwrap(), arr([s("m")])));
                    m
                },
                instance(
                    "fit",
                    vec![("of", s("m")), ("domain", arr([n(0.0), n(7.0)]))],
                ),
            ],
        );
        let g = draw(&crossing, &mut Funcs(vec![], 0));
        assert!(g.problems.is_empty(), "{:?}", g.problems);
        assert!(
            g.items
                .iter()
                .any(|i| i.element.as_ref().is_some_and(|e| e.as_str() == FIT))
        );

        let lost = plot(vec![], vec![instance("fit", vec![("of", s("nothing"))])]);
        let g = draw(&lost, &mut Funcs(vec![], 0));
        assert!(
            g.problems[0].message.contains("no series"),
            "{:?}",
            g.problems
        );
    }

    /// A legend has an entry for each named series and fit the plot
    /// draws, in order, drawn from it and labelled with its name.
    #[test]
    fn a_legend_of_named_series() {
        let data = arr([
            arr([s("t"), s("v")]),
            arr([n(0.0), n(1.0)]),
            arr([n(1.0), n(3.0)]),
        ]);
        let named = |mut i: Instance, name: &str| {
            i.fields.push((Name::new("name").unwrap(), s(name)));
            i
        };
        let mut measured = named(
            instance(
                "series",
                vec![("data", data.clone()), ("x", s("t")), ("y", s("v"))],
            ),
            "Measured",
        );
        measured
            .fields
            .push((Name::new("class").unwrap(), arr([s("measured")])));
        let unnamed = instance("series", vec![("fn", Value::None)]);
        let bars = named(
            instance(
                "series",
                vec![
                    ("data", data),
                    ("x", s("t")),
                    ("y", s("v")),
                    ("kind", s("bar")),
                ],
            ),
            "Counts",
        );
        let fit = named(
            instance("fit", vec![("of", s("measured")), ("model", s("linear"))]),
            "Best fit",
        );
        // A fit of no series draws nothing, so it has no entry either.
        let stray = named(
            instance("fit", vec![("of", s("nosuch")), ("model", s("linear"))]),
            "Stray",
        );
        let p = plot(
            vec![("x", arr([n(0.0), n(2.0)])), ("y", arr([n(0.0), n(6.0)]))],
            vec![measured, unnamed, bars, fit, stray],
        );
        let g = draw(&p, &mut Funcs(vec![], 0));
        let legends: Vec<&GraphicItem> = g.items.iter().filter(|i| i.legend).collect();
        assert_eq!(legends.len(), 1);
        let legend = legends[0];
        assert_eq!(legend.element.as_ref().map(|e| e.as_str()), Some(LEGEND));
        let Primitive::Group { items } = &legend.primitive else {
            panic!("a group: {legend:?}");
        };
        // An entry for each named series and fit, in order, drawn from it
        // and labelled with its name; a bar series' sample is a swatch.
        let entries: Vec<(Option<usize>, String, bool)> = items
            .iter()
            .map(|e| {
                let text = match e.label.as_ref().map(|l| l.pieces.as_slice()) {
                    Some([folio_component::LabelPiece::Text(t)]) => t.to_string(),
                    other => panic!("a plain label: {other:?}"),
                };
                (
                    e.within,
                    text,
                    matches!(e.primitive, Primitive::Shape { .. }),
                )
            })
            .collect();
        assert_eq!(
            entries,
            [
                (Some(0), "Measured".into(), false),
                (Some(2), "Counts".into(), true),
                (Some(3), "Best fit".into(), false),
            ]
        );

        // A fit whose series only some variants show draws its curve
        // inside the series, and still has its entry.
        struct Some0;
        impl GraphicCx for Some0 {
            fn sample(&mut self, _: usize, _: &str, _: f64) -> Option<f64> {
                None
            }
            fn measure(&mut self, text: &str, size: Abs) -> Option<Size> {
                Some(Size::new(size * (text.len() as f64 * 0.5), size))
            }
            fn in_some_variants(&self, child: usize) -> bool {
                child == 0
            }
        }
        let g = draw(&p, &mut Some0);
        let legend = g.items.iter().find(|i| i.legend).expect("a legend");
        let Primitive::Group { items } = &legend.primitive else {
            panic!("a group: {legend:?}");
        };
        let fits: Vec<Option<usize>> = items
            .iter()
            .filter(|e| matches!(e.primitive, Primitive::Path { .. }))
            .map(|e| e.within)
            .collect();
        assert_eq!(fits, [Some(0), Some(3)], "{items:?}");

        // A plot whose series have no name has no legend.
        let p = plot(
            vec![("x", arr([n(0.0), n(2.0)])), ("y", arr([n(0.0), n(6.0)]))],
            vec![instance("series", vec![("fn", Value::None)])],
        );
        let g = draw(&p, &mut Funcs(vec![], 0));
        assert!(!g.items.iter().any(|i| i.legend));
    }

    /// Rows of dictionaries name their errors by key.
    #[test]
    fn error_bars_from_dictionaries() {
        let row = |t: f64, v: f64, dv: f64| {
            Value::Dict(
                [("t", n(t)), ("v", n(v)), ("dv", n(dv))]
                    .into_iter()
                    .map(|(k, v)| (Name::new(k).unwrap(), v))
                    .collect(),
            )
        };
        let p = plot(
            vec![],
            vec![instance(
                "series",
                vec![
                    ("data", arr([row(1.0, 2.0, 0.5), row(2.0, 3.0, 0.5)])),
                    ("x", s("t")),
                    ("y", s("v")),
                    ("errors", s("dv")),
                ],
            )],
        );
        let g = draw(&p, &mut Funcs(vec![], 0));
        assert!(g.problems.is_empty(), "{:?}", g.problems);
        let count = g
            .items
            .iter()
            .filter(|i| i.element.as_ref().is_some_and(|e| e.as_str() == ERRORBAR))
            .count();
        assert_eq!(count, 2);
    }

    #[test]
    fn a_missing_column() {
        let rows = arr([arr([s("t"), s("v")]), arr([s("0"), s("1")])]);
        let p = plot(
            vec![],
            vec![instance("series", vec![("data", rows), ("x", s("time"))])],
        );
        let g = draw(&p, &mut Funcs(vec![], 0));
        assert!(g.problems[0].message.contains("no column `time`"));
    }

    #[test]
    fn a_series_without_data_or_function() {
        let p = plot(vec![], vec![instance("series", vec![])]);
        let g = draw(&p, &mut Funcs(vec![], 0));
        assert!(
            g.problems[0]
                .message
                .starts_with("this series draws nothing")
        );
    }

    #[test]
    fn functions_leave_the_plot() {
        let p = plot(
            vec![("x", arr([n(-1.0), n(1.0)])), ("y", arr([n(0.0), n(10.0)]))],
            vec![instance("series", vec![])],
        );
        let mut cx = Funcs(vec![|x| 1.0 / (x * x)], 0);
        let g = draw(&p, &mut cx);
        // Two pieces, either side of the pole, each inside the plot and
        // reaching its top edge.
        let lines: Vec<_> = g.items.iter().filter(|i| i.within == Some(0)).collect();
        assert_eq!(lines.len(), 2);
        for line in lines {
            let Primitive::Path { points, .. } = &line.primitive else {
                panic!()
            };
            let points = data(&g, points);
            assert!(points.iter().all(|p| p.1 <= 10.0 + 1e-9));
            let top = points.iter().map(|p| p.1).fold(f64::MIN, f64::max);
            assert!((top - 10.0).abs() < 1e-9, "{top}");
        }
    }
}

#[cfg(test)]
mod more {
    use folio_component::Abs;

    use super::*;

    #[test]
    fn segments_are_clipped_to_the_plot() {
        let xs = (0.0, 10.0);
        let ys = (0.0, 10.0);
        assert_eq!(
            clip((1.0, 1.0), (2.0, 2.0), xs, ys),
            Some(((1.0, 1.0), (2.0, 2.0)))
        );
        assert_eq!(
            clip((5.0, 5.0), (5.0, 15.0), xs, ys),
            Some(((5.0, 5.0), (5.0, 10.0)))
        );
        assert_eq!(clip((11.0, 11.0), (12.0, 12.0), xs, ys), None);
        let pieces = pieces(
            &[
                Some((0.0, 0.0)),
                Some((1.0, 20.0)),
                Some((2.0, 5.0)),
                None,
                Some((3.0, 1.0)),
            ],
            xs,
            ys,
        );
        assert_eq!(pieces.len(), 2, "{pieces:?}");
        assert_eq!(pieces[0], [(0.0, 0.0), (0.5, 10.0)]);
        assert_eq!(pieces[1][0], (1.0 + 10.0 / 15.0, 10.0));
        // A jump from below the plot to above it is no line.
        assert!(super::pieces(&[Some((0.0, -5.0)), Some((1.0, 50.0))], xs, ys).is_empty());
    }

    #[test]
    fn data_without_a_header_keeps_its_first_row() {
        let rows = Value::Array(
            [
                Value::Array(
                    ["0", "0.1", ""]
                        .map(|t| Value::Str(t.into()))
                        .into_iter()
                        .collect(),
                ),
                Value::Array(
                    ["1", "2", "0.1"]
                        .map(|t| Value::Str(t.into()))
                        .into_iter()
                        .collect(),
                ),
            ]
            .into_iter()
            .collect(),
        );
        let series = Instance::new(
            folio_component::QualifiedName::new("plot.series").unwrap(),
            folio_component::Location::DETACHED,
        );
        let mut g = Graphic::new();
        let points = data_points(&series, &rows, 0, &mut g);
        let points: Vec<_> = points.iter().map(|d| d.p).collect();
        assert_eq!(points, [(0.0, 0.1), (1.0, 2.0)]);
        assert!(g.problems.is_empty());
    }

    /// A plot from fields and one series of `v = 4 t`.
    fn squared(fields: &[(&str, Value)]) -> Graphic {
        let mut series = instance("series", &[]);
        series.fields.push((
            name("domain"),
            Value::Array([num(0.0), num(3.4)].into_iter().collect()),
        ));
        let mut plot = instance("plot", fields);
        plot.parts.push(folio_component::Part::new(
            name(folio_component::BODY),
            [series],
        ));
        draw(&plot, &mut Line)
    }

    fn num(v: f64) -> Value {
        Value::Number(folio_component::Scalar::new(v))
    }

    fn name(text: &str) -> Name {
        Name::new(text).unwrap()
    }

    fn instance(element: &str, fields: &[(&str, Value)]) -> Instance {
        let mut out = Instance::new(
            folio_component::QualifiedName::new(element).unwrap(),
            folio_component::Location::DETACHED,
        );
        for (key, value) in fields {
            out.fields.push((name(key), value.clone()));
        }
        out
    }

    struct Line;

    impl GraphicCx for Line {
        fn sample(&mut self, _: usize, _: &str, x: f64) -> Option<f64> {
            Some(4.0 * x)
        }
        fn measure(&mut self, _: &str, _: Abs) -> Option<folio_component::Size> {
            None
        }
        fn property(&self, _: Option<usize>, name: &str) -> Option<Value> {
            let mm = |v| Value::Length(Abs::mm(v));
            (name == GRID_LEVELS)
                .then(|| Value::Array([mm(2.0), mm(10.0), mm(20.0)].into_iter().collect()))
        }
    }

    /// With `square`, a plot is drawn to the scale of graph paper: its
    /// ranges whole squares, a tick at each, a unit of its frame the
    /// length that makes a square of its coarsest level, 20 mm.
    #[test]
    fn a_square_sets_the_scale_the_ranges_and_the_ticks() {
        let pair = |x: f64, y: f64| Value::Array([num(x), num(y)].into_iter().collect());
        let plain = squared(&[]);
        assert_eq!(plain.unit, None);
        let graphic = squared(&[("square", pair(1.0, 5.0))]);
        assert!(graphic.problems.is_empty(), "{:?}", graphic.problems);
        let axes: Vec<_> = graphic
            .items
            .iter()
            .filter_map(|i| match &i.primitive {
                Primitive::Axis { ticks, .. } => Some((ticks.to_vec(), i.minor_ticks.to_vec())),
                _ => None,
            })
            .collect();
        // 3.4 and 13.6 round out to 4 squares and 3.
        assert_eq!(axes[0].0, [0.0, 1.0, 2.0, 3.0, 4.0]);
        assert_eq!(axes[0].1, [0.5, 1.5, 2.5, 3.5]);
        assert_eq!(axes[1].0, [0.0, 5.0, 10.0, 15.0]);
        let (x, y) = graphic.unit.unwrap();
        let paper = graphic
            .items
            .iter()
            .find_map(|i| match &i.primitive {
                Primitive::GridPaper { from, to } => Some((to.0 - from.0, to.1 - from.1)),
                _ => None,
            })
            .unwrap();
        assert!((paper.0 * x.to_pt() - Abs::mm(80.0).to_pt()).abs() < 1e-6);
        assert!((paper.1 * y.to_pt() - Abs::mm(60.0).to_pt()).abs() < 1e-6);
        // What it does not take leaves the plot as one without.
        for bad in [pair(0.0, 1.0), num(1.0), pair(1e-6, 1.0)] {
            let graphic = squared(&[("square", bad)]);
            assert_eq!(graphic.unit, None);
            assert_eq!(graphic.problems.len(), 1, "{:?}", graphic.problems);
        }
    }
}
