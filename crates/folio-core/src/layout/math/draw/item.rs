//! A drawing's primitives worked out on the page, before the drawing's box
//! is known: the marks each draws, its style and geometry, and its labels
//! set and waiting for their places.

use super::*;
use crate::text::{DrawGridLevel, DrawPoint};

/// A mark of a primitive, with whether labels avoid it and what it draws.
pub(super) type WorkedMark = (Mark, bool, MarkRole);

/// A primitive as [`draw_item`] works it out, on the page before the
/// drawing's box is known.
pub(super) struct Worked {
    pub(super) kind: Kind,
    pub(super) style: ResolvedStyle,
    pub(super) marks: Vec<WorkedMark>,
    /// How its outlines are filled: rows of points together, so that where two
    /// overlap is filled, and others as hatching fills them.
    pub(super) rule: FillRule,
}

/// What a primitive is, with its geometry on the page.
pub(super) enum Kind {
    Shape(PageGeometry),
    Path {
        points: Vec<folio_draw::Point>,
        closed: bool,
        smooth: bool,
    },
    Arrow(Vec<folio_draw::Point>),
    Label(folio_draw::Point),
    Axis {
        from: folio_draw::Point,
        to: folio_draw::Point,
        ticks: Vec<MarkedTick>,
    },
    GridPaper(folio_draw::Point, folio_draw::Point),
}

/// A tick of an axis on the page.
pub(super) struct MarkedTick {
    pub(super) at: folio_draw::Point,
    pub(super) value: folio_component::Scalar,
    pub(super) minor: bool,
    pub(super) length: f64,
    pub(super) stroke: Option<ResolvedStroke>,
}

/// A shape's geometry on the page.
pub(super) enum PageGeometry {
    Rect(folio_draw::Point, folio_draw::Point),
    Circle(folio_draw::Point, f64),
    Ellipse(folio_draw::Point, f64, f64),
    Polygon(Vec<folio_draw::Point>),
    Polyline(Vec<folio_draw::Point>),
}

/// A label set, waiting for its place: its primitive, as an index into
/// the drawing's items, and the tick whose number it is, if it is one.
pub(super) struct Pending {
    pub(super) request: LabelRequest,
    pub(super) alone: Alone,
    pub(super) span: folio_syntax::Span,
    pub(super) item: usize,
    pub(super) tick: Option<usize>,
    pub(super) paragraph: usize,
    /// Whether its generator says which way it stands from its point, over
    /// whatever is there: it is not warned of.
    pub(super) told: bool,
}

/// A primitive drawn: what its label is placed along, and what it is.
struct Drawn {
    outline: BezPath,
    /// Where along the outline its label stands unless it says otherwise.
    label_at: Option<f64>,
    kind: Kind,
}

/// The marks, style and geometry of a primitive, the `index`th of its
/// drawing, and its labels: an axis's numbers, then its own.
pub(super) fn draw_item(
    item: &DrawItem,
    index: usize,
    frame: &Frame,
    labels: &mut Vec<Pending>,
    problems: &mut Vec<Diagnostic>,
    label: &mut dyn FnMut(usize) -> Option<Alone>,
) -> Worked {
    let mut pen = Pen {
        look: &item.look,
        tone: item.tone.get(),
        line: line_of(&item.look),
        frame,
        span: item.span,
        style: ResolvedStyle {
            stroke: stroke_of(&item.look),
            fill: None,
            hatch: None,
            head: None,
            tail: None,
            symbol: None,
        },
        marks: Vec::new(),
        problems,
    };
    let drawn = match &item.kind {
        DrawKind::Shape {
            geometry,
            points,
            radii,
        } => pen.shape(&shape_geometry(geometry, points, *radii)),
        DrawKind::Path {
            points,
            closed,
            smooth,
        } => pen.path(points, *closed, *smooth),
        DrawKind::Contours {
            points,
            rows,
            closed,
            ends,
        } => pen.contours(points, rows, *closed, *ends),
        DrawKind::Arrow { points } => pen.arrow(points),
        DrawKind::Label { at } => pen.label(*at),
        DrawKind::Axis {
            points,
            range,
            ticks,
            minor,
            tick,
            reach,
            minor_tick,
        } => {
            let scale = AxisScale::new(&pen.outline(points), *range);
            let major = Ticks {
                values: ticks.iter().map(|(value, _)| *value).collect(),
                minor: false,
                length: reach.to_pt(),
                look: tick.as_deref(),
            };
            // Minor ticks, shorter and without numbers, where their part
            // shows them.
            let minor = minor_tick.as_deref().map(|look| Ticks {
                values: minor.to_vec(),
                minor: true,
                length: look.tick_length.to_pt(),
                look: Some(look),
            });
            if let Some(scale) = &scale {
                labels.extend(scale.numbers(item, index, ticks, major.length, label));
            }
            pen.axis(points, scale.as_ref(), [Some(major), minor])
        }
        DrawKind::GridPaper {
            points,
            levels,
            fill,
        } => pen.grid_paper(points, levels, *fill),
    };
    if let Some(own) = &item.label
        && let Some(alone) = label(own.paragraph)
    {
        labels.push(Pending {
            request: own_request(item, own, &drawn, &alone),
            alone,
            span: item.span,
            item: index,
            tick: None,
            paragraph: own.paragraph,
            told: item.towards.is_some() && own.side.is_none(),
        });
    }
    let mut worked = pen.finish(drawn.kind);
    if matches!(item.kind, DrawKind::Contours { .. }) {
        worked.rule = FillRule::NonZero;
    }
    worked
}

/// A fill made lighter, up to white at a tone of 1, or darker, down to
/// black at -1.
fn toned(fill: Color, tone: f64) -> Color {
    if tone == 0.0 {
        return fill;
    }
    let to = if tone > 0.0 { 255.0 } else { 0.0 };
    let part = |channel: u8| {
        let from = f64::from(channel);
        (from + (to - from) * tone.abs()).round() as u8
    };
    Color {
        r: part(fill.r),
        g: part(fill.g),
        b: part(fill.b),
        a: fill.a,
    }
}

/// Where a primitive's own label may stand.
fn own_request(item: &DrawItem, own: &DrawLabel, drawn: &Drawn, alone: &Alone) -> LabelRequest {
    let kind = &item.kind;
    let point = |(p, d): (folio_draw::Point, Vec2)| (folio_draw::Rect::from_points(p, p), d);
    let along = match own.position {
        LabelAt::Along(t) => Some(t.get()),
        LabelAt::Auto => drawn.label_at,
    };
    let (anchor, direction) = match along {
        Some(t) => point(folio_draw::point_at(&drawn.outline, t)),
        // A shape's label stands in its middle, or beside it.
        None => (kurbo_bounds(&drawn.outline), Vec2::new(1.0, 0.0)),
    };
    // Its box just clear of the point, the way its generator gives.
    if let (None, Some((x, y))) = (own.side, item.towards) {
        let (dx, dy) = (x.get(), -y.get());
        let long = (dx * dx + dy * dy).sqrt();
        if long > 1e-12 {
            let (dx, dy) = (dx / long, dy / long);
            let size = size_of(alone);
            let reach = |half: f64, d: f64| {
                if d.abs() > 1e-9 {
                    half / d.abs()
                } else {
                    f64::INFINITY
                }
            };
            let gap = own.gap.to_pt();
            let by = if item.marked {
                // Clear of the symbol too, at whose edge its nearest corner
                // or the middle of its nearest side stands.
                let out = gap + item.look.symbol_size.to_pt() / 2.0;
                let side = |d: f64| (d * std::f64::consts::SQRT_2).clamp(-1.0, 1.0) / 2.0;
                Vec2::new(
                    dx * out + side(dx) * size.width,
                    dy * out + side(dy) * size.height,
                )
            } else {
                let by = gap + reach(size.width / 2.0, dx).min(reach(size.height / 2.0, dy));
                Vec2::new(dx * by, dy * by)
            };
            return LabelRequest {
                anchor: anchor + by,
                size,
                sides: vec![Side::Center],
                gap: 0.0,
            };
        }
    }
    let preferred = own.side.unwrap_or_else(|| match kind {
        DrawKind::Label { .. } | DrawKind::Shape { .. } | DrawKind::GridPaper { .. } => {
            Side::Center
        }
        // An axis's label stands beyond its end.
        DrawKind::Axis { .. } => beyond(direction),
        DrawKind::Path { .. } | DrawKind::Contours { .. } | DrawKind::Arrow { .. } => {
            beside(direction)
        }
    });
    LabelRequest {
        anchor,
        size: size_of(alone),
        sides: preferred.candidates(),
        // A centred label ignores the gap; the positions around it keep it.
        gap: own.gap.to_pt(),
    }
}

/// The size of a label set.
fn size_of(alone: &Alone) -> Size {
    Size::new(alone.size.width.to_pt(), alone.size.height.to_pt())
}

/// Draws one primitive: gathers its marks and resolved style.
struct Pen<'a> {
    look: &'a Look,
    /// How much lighter or darker its fill is than its look's.
    tone: f64,
    /// The line its look draws, if any.
    line: Option<Line>,
    frame: &'a Frame,
    /// Where the primitive is written, for warnings.
    span: folio_syntax::Span,
    style: ResolvedStyle,
    marks: Vec<WorkedMark>,
    problems: &'a mut Vec<Diagnostic>,
}

impl Pen<'_> {
    /// A shape: its fill, its hatching and its line.
    fn shape(&mut self, geometry: &Geometry) -> Drawn {
        let outline = geometry.outline(self.frame);
        if geometry.is_closed() {
            self.fill(&outline);
            self.hatch(&outline);
        }
        self.stroke_with_heads(&outline, false);
        Drawn {
            outline,
            label_at: None,
            kind: Kind::Shape(self.page_geometry(geometry)),
        }
    }

    /// A line through points: its fill where it is closed, its line and
    /// its symbols.
    fn path(&mut self, points: &[DrawPoint], closed: bool, smooth: bool) -> Drawn {
        let pts = to_points(points);
        let page = self.on_page(&pts);
        let outline = Geometry::Path {
            points: pts,
            closed,
            smooth,
        }
        .outline(self.frame);
        if closed {
            self.fill(&outline);
        }
        self.stroke_with_heads(&outline, false);
        self.symbols(points);
        Drawn {
            outline,
            label_at: Some(1.0),
            kind: Kind::Path {
                points: page,
                closed,
                smooth,
            },
        }
    }

    /// Rows of points: closed ones filled together, open ones lines, with
    /// the line's tail and head at the ends `ends` says are its own. A row of
    /// one point is a symbol there.
    fn contours(
        &mut self,
        points: &[DrawPoint],
        rows: &[usize],
        closed: bool,
        ends: (bool, bool),
    ) -> Drawn {
        let mut rest = points;
        let mut lines = Vec::with_capacity(rows.len());
        for &row in rows {
            let (own, after) = rest.split_at(row.min(rest.len()));
            rest = after;
            lines.push(own);
        }
        let mut outline = BezPath::new();
        for row in &lines {
            for (i, p) in self.on_page(&to_points(row)).into_iter().enumerate() {
                if i == 0 {
                    outline.move_to(p);
                } else {
                    outline.line_to(p);
                }
            }
            if closed && !row.is_empty() {
                outline.close_path();
            }
        }
        if closed {
            if !outline.elements().is_empty() {
                self.fill(&outline);
                self.hatch(&outline);
            }
        } else if let Some(line) = self.line.clone() {
            let last = lines.len().saturating_sub(1);
            let mut path = BezPath::new();
            let mut heads = Vec::new();
            for (i, row) in lines.iter().enumerate().filter(|(_, row)| row.len() > 1) {
                let head = self.head_of(self.look.head).filter(|_| ends.1 && i == last);
                let tail = self.head_of(self.look.tail).filter(|_| ends.0 && i == 0);
                let roles = [head.map(|_| MarkRole::Head), tail.map(|_| MarkRole::Tail)];
                let row = self.outline(row);
                let (row, marks) = folio_draw::arrow_heads(&row, &line, head, tail);
                path.extend(row.elements().iter().copied());
                heads.extend(roles.into_iter().flatten().zip(marks));
            }
            if !path.elements().is_empty() {
                let mark = Mark {
                    path,
                    fill: None,
                    line: Some(line),
                };
                self.push(MarkRole::Line, mark, true);
            }
            for (role, mark) in heads {
                self.push(role, mark, true);
            }
        }
        if !closed {
            for row in lines.iter().filter(|row| row.len() == 1) {
                self.symbols(row);
            }
        }
        Drawn {
            outline,
            label_at: Some(1.0),
            kind: Kind::Path {
                points: self.on_page(&to_points(points)),
                closed,
                smooth: false,
            },
        }
    }

    /// The head a look asks for by its kind, at its size on this line.
    fn head_of(&self, spec: HeadSpec) -> Option<Head> {
        let line = self.line.as_ref()?;
        match spec {
            HeadSpec::Auto(_) | HeadSpec::None => None,
            HeadSpec::Kind(kind, size) => Some(Head {
                kind,
                size: size.map_or(4.0 + 1.5 * line.width, |s| s.to_pt()),
            }),
        }
    }

    /// An arrow: its line with its head, and its symbols.
    fn arrow(&mut self, points: &[DrawPoint]) -> Drawn {
        let outline = self.outline(points);
        self.stroke_with_heads(&outline, true);
        self.symbols(points);
        Drawn {
            outline,
            label_at: Some(1.0),
            kind: Kind::Arrow(self.on_page(&to_points(points))),
        }
    }

    /// Text at a point, which draws nothing but its label.
    fn label(&mut self, at: DrawPoint) -> Drawn {
        let point = self.frame.point(at.0.get(), at.1.get());
        let mut outline = BezPath::new();
        outline.move_to(point);
        Drawn {
            outline,
            label_at: Some(0.0),
            kind: Kind::Label(point),
        }
    }

    /// An axis: its line, then each kind of tick.
    fn axis(
        &mut self,
        points: &[DrawPoint],
        scale: Option<&AxisScale>,
        kinds: [Option<Ticks<'_>>; 2],
    ) -> Drawn {
        let outline = self.outline(points);
        self.stroke_with_heads(&outline, false);
        let mut marked = Vec::new();
        if let Some(scale) = scale {
            for ticks in kinds.into_iter().flatten() {
                self.ticks(scale, &ticks, &mut marked);
            }
        }
        let (from, to) = match self.on_page(&to_points(points)).as_slice() {
            [from, .., to] => (*from, *to),
            [only] => (*only, *only),
            [] => (folio_draw::Point::ZERO, folio_draw::Point::ZERO),
        };
        Drawn {
            outline,
            label_at: Some(1.0),
            kind: Kind::Axis {
                from,
                to,
                ticks: marked,
            },
        }
    }

    /// One kind of an axis's ticks, in the line its part's style gives,
    /// solid (SPEC §9.1).
    fn ticks(&mut self, scale: &AxisScale, ticks: &Ticks<'_>, marked: &mut Vec<MarkedTick>) {
        let mut path = BezPath::new();
        for value in &ticks.values {
            let p = scale.at(*value);
            marked.push(MarkedTick {
                at: p,
                value: *value,
                minor: ticks.minor,
                length: ticks.length,
                stroke: ticks.look.and_then(solid_stroke),
            });
            path.move_to(p + scale.normal * ticks.length);
            path.line_to(p - scale.normal * ticks.length);
        }
        if let Some(line) = ticks.look.and_then(line_of) {
            self.push(
                MarkRole::Ticks,
                Mark {
                    path,
                    fill: None,
                    line: Some(Line {
                        dash: Vec::new(),
                        ..line
                    }),
                },
                true,
            );
        }
    }

    /// Graph paper: the lines of each level.
    fn grid_paper(&mut self, points: &[DrawPoint], levels: &[DrawGridLevel], fill: bool) -> Drawn {
        let (a, b) = match to_points(points).as_slice() {
            [a, .., b] => (*a, *b),
            _ => (folio_draw::Point::ZERO, folio_draw::Point::ZERO),
        };
        let (from, to) = (self.frame.point(a.x, a.y), self.frame.point(b.x, b.y));
        let paper = folio_draw::GridPaper {
            from,
            to,
            spacings: levels.iter().map(|l| l.spacing.to_pt()).collect(),
            fill,
        };
        match paper.lines() {
            Some(paths) => {
                if !levels.is_empty() && paths.iter().all(|p| p.elements().is_empty()) {
                    self.warn(
                        "this graph paper is smaller than one of its squares, so \
                         nothing of it is drawn",
                    );
                }
                for (i, (path, level)) in paths.into_iter().zip(levels).enumerate() {
                    if !path.elements().is_empty() {
                        self.push(
                            MarkRole::Grid(i + 1),
                            Mark {
                                path,
                                fill: None,
                                line: line_of(&level.look),
                            },
                            true,
                        );
                    }
                }
            }
            None => self.warn(eco_format!(
                "this graph paper would take more than {} lines, so it is left out; \
                 make its squares larger",
                folio_draw::MAX_GRID_LINES
            )),
        }
        // The paper's own `stroke` is what its levels take theirs from.
        self.style.stroke = None;
        Drawn {
            outline: Geometry::Rect(a, b).outline(self.frame),
            label_at: None,
            kind: Kind::GridPaper(from, to),
        }
    }

    /// The fill of a closed outline, if its look has one.
    fn fill(&mut self, outline: &BezPath) {
        let Some(fill) = self.look.fill else {
            return;
        };
        let fill = toned(fill, self.tone);
        self.style.fill = Some(fill);
        self.push(
            MarkRole::Fill,
            Mark {
                path: outline.clone(),
                fill: Some(rgba(fill)),
                line: None,
            },
            false,
        );
    }

    /// The hatching of a closed outline, if its look has one.
    fn hatch(&mut self, outline: &BezPath) {
        let Some((angle, spacing, color)) = self.look.hatch else {
            return;
        };
        let width = self.look.stroke.map_or(Abs::pt(0.4), |(_, w)| w);
        let width = width.to_pt().min(0.5);
        let Some(lines) = folio_draw::hatch(outline, angle.get(), spacing.to_pt()) else {
            self.warn(eco_format!(
                "this hatching would take more than {} lines, so it is left \
                 out; make its distance larger",
                folio_draw::MAX_HATCH_LINES
            ));
            return;
        };
        self.style.hatch = Some(ResolvedHatch {
            angle,
            spacing,
            color,
            width: Abs::pt(width),
        });
        self.push(
            MarkRole::Hatch,
            Mark {
                path: lines,
                fill: None,
                line: Some(Line::solid(rgba(color), width)),
            },
            false,
        );
    }

    /// The line of an outline, with its head and tail.
    fn stroke_with_heads(&mut self, outline: &BezPath, arrow: bool) {
        let look = self.look;
        let Some(line) = self.line.clone() else {
            return;
        };
        let default_size = 4.0 + 1.5 * line.width;
        let head = |spec: HeadSpec, auto: bool| match spec {
            HeadSpec::Auto(size) if auto => Some(Head {
                kind: HeadKind::Stealth,
                size: size.map_or(default_size, |s| s.to_pt()),
            }),
            HeadSpec::Auto(_) | HeadSpec::None => None,
            HeadSpec::Kind(kind, size) => Some(Head {
                kind,
                size: size.map_or(default_size, |s| s.to_pt()),
            }),
        };
        let resolved = |h: Option<Head>| {
            h.map(|h| ResolvedHead {
                kind: h.kind,
                size: Abs::pt(h.size),
            })
        };
        self.style.head = resolved(head(look.head, arrow));
        self.style.tail = resolved(head(look.tail, false));
        let (path, heads) = folio_draw::arrow_heads(
            outline,
            &line,
            head(look.head, arrow),
            head(look.tail, false),
        );
        self.push(
            MarkRole::Line,
            Mark {
                path,
                fill: None,
                line: Some(line),
            },
            true,
        );
        // `arrow_heads` gives the head's mark, then the tail's, of those drawn.
        let ends = [
            head(look.head, arrow).map(|_| MarkRole::Head),
            head(look.tail, false).map(|_| MarkRole::Tail),
        ];
        for (mark, role) in heads.into_iter().zip(ends.into_iter().flatten()) {
            self.push(role, mark, true);
        }
    }

    /// The symbols at the points of a line.
    fn symbols(&mut self, points: &[DrawPoint]) {
        symbols(
            points,
            self.frame,
            self.look,
            self.line.as_ref(),
            &mut self.style,
            &mut self.marks,
        );
    }

    /// A shape's geometry on the page.
    fn page_geometry(&self, geometry: &Geometry) -> PageGeometry {
        let frame = self.frame;
        match geometry {
            Geometry::Rect(a, b) => {
                PageGeometry::Rect(frame.point(a.x, a.y), frame.point(b.x, b.y))
            }
            // Its corners: what draws it as a shape of its own takes
            // the outline (`office_shapes`), which has them round.
            Geometry::RoundedRect(a, b, _) => PageGeometry::Polygon(self.on_page(&[
                *a,
                folio_draw::Point::new(b.x, a.y),
                *b,
                folio_draw::Point::new(a.x, b.y),
            ])),
            Geometry::Circle(c, r) => PageGeometry::Circle(frame.point(c.x, c.y), r * frame.unit_x),
            Geometry::Ellipse(c, rx, ry) => {
                PageGeometry::Ellipse(frame.point(c.x, c.y), rx * frame.unit_x, ry * frame.unit_y)
            }
            Geometry::Polygon(ps) => PageGeometry::Polygon(self.on_page(ps)),
            Geometry::Polyline(ps) | Geometry::Path { points: ps, .. } => {
                PageGeometry::Polyline(self.on_page(ps))
            }
        }
    }

    /// The outline of straight lines through points.
    fn outline(&self, points: &[DrawPoint]) -> BezPath {
        Geometry::Polyline(to_points(points)).outline(self.frame)
    }

    /// Points of the drawing on the page.
    fn on_page(&self, points: &[folio_draw::Point]) -> Vec<folio_draw::Point> {
        points.iter().map(|p| self.frame.point(p.x, p.y)).collect()
    }

    fn push(&mut self, role: MarkRole, mark: Mark, avoid: bool) {
        self.marks.push((mark, avoid, role));
    }

    fn warn(&mut self, message: impl Into<EcoString>) {
        self.problems.push(Diagnostic::warning(self.span, message));
    }

    /// The primitive worked out.
    fn finish(self, kind: Kind) -> Worked {
        let mut marks = self.marks;
        // Labels keep clear of none of a primitive's lines where it says
        // they may stand on them, as on graph paper (`label-avoid`, SPEC
        // §9.3).
        if !self.look.avoid {
            for (_, avoid, _) in &mut marks {
                *avoid = false;
            }
        }
        Worked {
            kind,
            style: self.style,
            marks,
            rule: FillRule::EvenOdd,
        }
    }
}

/// A kind of an axis's ticks.
struct Ticks<'a> {
    values: Vec<folio_component::Scalar>,
    minor: bool,
    /// How far they reach on each side of the axis, in points.
    length: f64,
    /// The style of their part; `None` where it shows nothing.
    look: Option<&'a Look>,
}

/// Where the values of an axis stand on the page.
struct AxisScale {
    start: folio_draw::Point,
    /// From its start to its end.
    span: Vec2,
    /// Across it, one point long.
    normal: Vec2,
    /// The side its numbers stand on.
    side: Side,
    /// The values at its ends.
    range: (f64, f64),
}

impl AxisScale {
    /// The scale of an axis with this outline; `None` unless it has two
    /// ends.
    fn new(outline: &BezPath, range: DrawPoint) -> Option<Self> {
        let ends: Vec<folio_draw::Point> = outline
            .elements()
            .iter()
            .filter_map(|el| match el {
                PathEl::MoveTo(p) | PathEl::LineTo(p) => Some(*p),
                _ => None,
            })
            .collect();
        let [a, b] = ends.as_slice() else {
            return None;
        };
        let d = *b - *a;
        let len = (d.x * d.x + d.y * d.y).sqrt();
        let dir = if len > 1e-9 {
            d / len
        } else {
            Vec2::new(1.0, 0.0)
        };
        let horizontal = dir.x.abs() >= dir.y.abs();
        Some(Self {
            start: *a,
            span: d,
            normal: Vec2::new(-dir.y, dir.x),
            side: if horizontal { Side::Below } else { Side::Left },
            range: (range.0.get(), range.1.get()),
        })
    }

    /// Where a value stands.
    fn at(&self, value: folio_component::Scalar) -> folio_draw::Point {
        let (lo, hi) = self.range;
        let t = if (hi - lo).abs() > 1e-12 {
            (value.get() - lo) / (hi - lo)
        } else {
            0.0
        };
        self.start + self.span * t
    }

    /// The numbers of the axis's ticks, which reach `length`: the labels of
    /// `item`, the `index`th primitive of its drawing.
    fn numbers(
        &self,
        item: &DrawItem,
        index: usize,
        ticks: &[(folio_component::Scalar, Option<usize>)],
        length: f64,
        label: &mut dyn FnMut(usize) -> Option<Alone>,
    ) -> Vec<Pending> {
        let mut numbers = Vec::new();
        for (tick, (value, paragraph)) in ticks.iter().enumerate() {
            if let Some(paragraph) = *paragraph
                && let Some(alone) = label(paragraph)
            {
                numbers.push(Pending {
                    request: self.number_request(*value, length, &alone),
                    alone,
                    span: item.span,
                    item: index,
                    tick: Some(tick),
                    paragraph,
                    told: false,
                });
            }
        }
        numbers
    }

    /// Where the number of the tick at `value` stands, beside a tick that
    /// reaches `length`.
    fn number_request(
        &self,
        value: folio_component::Scalar,
        length: f64,
        alone: &Alone,
    ) -> LabelRequest {
        let p = self.at(value);
        LabelRequest {
            anchor: folio_draw::Rect::from_points(p, p),
            size: size_of(alone),
            sides: vec![self.side],
            gap: length.max(0.0) + 1.5,
        }
    }
}

/// A shape's geometry in the units of its drawing.
fn shape_geometry(name: &str, points: &[DrawPoint], radii: DrawPoint) -> Geometry {
    let pts = to_points(points);
    match (name, pts.as_slice()) {
        ("rect", [a, b]) => Geometry::Rect(*a, *b),
        ("rounded-rect", [a, b]) => Geometry::RoundedRect(*a, *b, radii.0.get()),
        ("circle", [c]) => Geometry::Circle(*c, radii.0.get()),
        ("ellipse", [c]) => Geometry::Ellipse(*c, radii.0.get(), radii.1.get()),
        ("polygon", _) => Geometry::Polygon(pts),
        _ => Geometry::Polyline(pts),
    }
}

fn to_points(points: &[DrawPoint]) -> Vec<folio_draw::Point> {
    points
        .iter()
        .map(|(x, y)| folio_draw::Point::new(x.get(), y.get()))
        .collect()
}

/// The side beside a line heading `d`: above a line that runs across, to
/// the right of one that runs up or down.
fn beside(d: Vec2) -> Side {
    if d.x.abs() >= d.y.abs() {
        Side::Above
    } else {
        Side::Right
    }
}

/// The side beyond the end of a line heading `d`.
fn beyond(d: Vec2) -> Side {
    if d.x.abs() >= d.y.abs() {
        if d.x >= 0.0 { Side::Right } else { Side::Left }
    } else if d.y <= 0.0 {
        Side::Above
    } else {
        Side::Below
    }
}

pub(super) fn kurbo_bounds(path: &BezPath) -> folio_draw::Rect {
    let mark = Mark {
        path: path.clone(),
        fill: None,
        line: None,
    };
    mark.bounds().unwrap_or(folio_draw::Rect::ZERO)
}

/// The symbols at the points of a line.
pub(super) fn symbols(
    points: &[(folio_component::Scalar, folio_component::Scalar)],
    frame: &Frame,
    look: &Look,
    line: Option<&Line>,
    style: &mut ResolvedStyle,
    marks: &mut Vec<WorkedMark>,
) {
    let Some(kind) = look.symbol else {
        return;
    };
    // What fills a circle with a sign in it is behind the sign, so it gives
    // the sign no colour.
    let signed = matches!(kind, SymbolKind::CircledDot | SymbolKind::CircledCross);
    let color = line
        .map(|l| l.color)
        .or(look.fill.filter(|_| !signed).map(rgba))
        .unwrap_or(rgba(look.color));
    style.symbol = Some(ResolvedSymbol {
        kind,
        size: look.symbol_size,
        color: if kind.filled() {
            look.fill.unwrap_or(self::color(color))
        } else {
            self::color(color)
        },
        filled: kind.filled(),
    });
    for (x, y) in points {
        let at = frame.point(x.get(), y.get());
        let path = folio_draw::symbol(kind, at, look.symbol_size.to_pt());
        let mark = if kind.filled() {
            Mark {
                path,
                fill: Some(look.fill.map(rgba).unwrap_or(color)),
                // With a fill of its own, its outline in the line's
                // colour, as a shape has: a hollow symbol on white.
                line: line
                    .filter(|_| look.fill.is_some())
                    .map(|l| Line::solid(l.color, l.width)),
            }
        } else {
            Mark {
                path,
                fill: None,
                line: Some(Line::solid(color, line.map_or(0.6, |l| l.width))),
            }
        };
        // A circle with a sign in it may be filled behind the sign.
        let sign = folio_draw::sign(kind, at, look.symbol_size.to_pt()).map(|path| Mark {
            path,
            ..match kind {
                SymbolKind::CircledDot => Mark {
                    fill: Some(color),
                    line: None,
                    ..mark.clone()
                },
                _ => mark.clone(),
            }
        });
        let mark = match &sign {
            Some(_) => Mark {
                fill: look.fill.map(rgba),
                ..mark
            },
            None => mark,
        };
        marks.push((mark, true, MarkRole::Symbol));
        marks.extend(sign.map(|sign| (sign, true, MarkRole::Symbol)));
    }
}

/// The line a look draws, if any.
pub(super) fn line_of(look: &Look) -> Option<Line> {
    look.stroke.map(|(color, width)| Line {
        color: rgba(color),
        width: width.to_pt(),
        dash: look.dash.iter().map(|d| d.to_pt()).collect(),
        cap: match look.cap {
            LineCap::Butt => folio_draw::Cap::Butt,
            LineCap::Round => folio_draw::Cap::Round,
            LineCap::Square => folio_draw::Cap::Square,
        },
        join: match look.join {
            LineJoin::Miter => folio_draw::Join::Miter,
            LineJoin::Round => folio_draw::Join::Round,
            LineJoin::Bevel => folio_draw::Join::Bevel,
        },
    })
}

/// A look's line, resolved and solid, as a tick's mark draws it.
fn solid_stroke(look: &Look) -> Option<ResolvedStroke> {
    stroke_of(look).map(|stroke| ResolvedStroke {
        dash: EcoVec::new(),
        ..stroke
    })
}

/// A look's line, resolved.
fn stroke_of(look: &Look) -> Option<ResolvedStroke> {
    look.stroke.map(|(color, width)| ResolvedStroke {
        color,
        width,
        dash: look.dash.clone(),
        cap: look.cap,
        join: look.join,
    })
}

fn rgba(color: Color) -> Rgba {
    Rgba {
        r: color.r,
        g: color.g,
        b: color.b,
        a: color.a,
    }
}

fn color(rgba: Rgba) -> Color {
    Color::rgba(rgba.r, rgba.g, rgba.b, rgba.a)
}

/// A mark as a fragment's shape, moved by `(dx, dy)`; `None` for one that
/// draws nothing.
pub(super) fn lower(mark: &Mark, fill_rule: FillRule, dx: f64, dy: f64) -> Option<Shape> {
    if mark.path.elements().is_empty() || (mark.fill.is_none() && mark.line.is_none()) {
        return None;
    }
    let at = |p: folio_draw::Point| Point::new(Abs::pt(p.x + dx), Abs::pt(p.y + dy));
    let mut path = Path::new();
    let mut last = folio_draw::Point::ZERO;
    for el in mark.path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                path.move_to(at(p));
                last = p;
            }
            PathEl::LineTo(p) => {
                path.line_to(at(p));
                last = p;
            }
            PathEl::QuadTo(c, p) => {
                let c1 = last + (c - last) * (2.0 / 3.0);
                let c2 = p + (c - p) * (2.0 / 3.0);
                path.cubic_to(at(c1), at(c2), at(p));
                last = p;
            }
            PathEl::CurveTo(a, b, p) => {
                path.cubic_to(at(a), at(b), at(p));
                last = p;
            }
            PathEl::ClosePath => path.close_path(),
        }
    }
    let stroke = mark.line.as_ref().map(|line| Stroke {
        paint: Paint::Solid(color(line.color)),
        thickness: Abs::pt(line.width),
        cap: match line.cap {
            folio_draw::Cap::Butt => LineCap::Butt,
            folio_draw::Cap::Round => LineCap::Round,
            folio_draw::Cap::Square => LineCap::Square,
        },
        join: match line.join {
            folio_draw::Join::Miter => LineJoin::Miter,
            folio_draw::Join::Round => LineJoin::Round,
            folio_draw::Join::Bevel => LineJoin::Bevel,
        },
        miter_limit: Ratio::new(4.0),
        dash: (!line.dash.is_empty()).then(|| Dash {
            array: line.dash.iter().map(|d| Abs::pt(*d)).collect(),
            phase: Abs::zero(),
        }),
    });
    Some(Shape {
        path,
        fill: mark.fill.map(|c| Paint::Solid(color(c))),
        fill_rule,
        stroke,
    })
}
