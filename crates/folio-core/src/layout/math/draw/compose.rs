//! A drawing resolved (SPEC §9.4): its primitives worked out, its legends
//! and labels placed, and all of it moved into the drawing's own box.

use super::item::{MarkedTick, PageGeometry, Pending, WorkedMark, lower};
use super::*;

/// A line that labels and legends keep clear of, with its width.
type Obstacle = (folio_draw::Point, folio_draw::Point, f64);

/// Resolves a drawing (SPEC §9.4): each primitive's geometry on the page,
/// its style, its marks, its labels set and placed, and its provenance,
/// in the drawing's own box; and the warnings about it.
pub(super) fn resolve(
    drawing: &TextDrawing,
    label: &mut dyn FnMut(usize) -> Option<Alone>,
) -> (ResolvedDrawing, Vec<Diagnostic>) {
    resolve_in(drawing, label, None, &HashMap::new())
}

/// [`resolve`], with the drawing's box grown to hold `within` too, a
/// rectangle on the page in the drawing's geometry (SPEC §10.3: the box
/// of the union of an animation's states), and with the labels of the
/// paragraphs in `sides` on those sides.
pub(super) fn resolve_in(
    drawing: &TextDrawing,
    label: &mut dyn FnMut(usize) -> Option<Alone>,
    within: Option<folio_draw::Rect>,
    sides: &HashMap<usize, Side>,
) -> (ResolvedDrawing, Vec<Diagnostic>) {
    let frame = frame(drawing);
    let mut problems: Vec<Diagnostic> = Vec::new();
    let (mut worked, labels) = work_out(drawing, &frame, label, &mut problems);

    // Labels avoid the drawing's lines (not its fills or hatching) and
    // each other (SPEC §9.3); a hidden primitive keeps its place, so its
    // marks count for the drawing's size but not as obstacles (§6.3).
    let mut obstacles = obstacles_of(marks(drawing, &worked, |item| !away(item)));
    let areas = legend_areas(drawing, &worked);
    let legends = legends(drawing, areas, &obstacles, &mut worked, label);
    let (under_legends, around_legends) = legends_over(drawing, &worked, &obstacles, &legends);
    // The labels placed after the legends avoid them.
    obstacles.extend_from_slice(&around_legends);

    let mut placing = Placing {
        drawing,
        worked: &worked,
        labels: &labels,
        obstacles: &obstacles,
        around_legends: &around_legends,
        places: vec![None; labels.len()],
    };
    placing.on_sides(sides);
    placing.by_state();
    let placed = placing.finish();
    warn_of_overlaps(&labels, &placed, &mut problems);

    // The room a generator keeps for what it draws in other views.
    let kept = drawing.extent.map(|(a, b)| {
        folio_draw::Rect::from_points(
            frame.point(a.0.get(), a.1.get()),
            frame.point(b.0.get(), b.1.get()),
        )
    });
    let within = match (within, kept) {
        (Some(a), Some(b)) => Some(a.union(b)),
        (a, b) => a.or(b),
    };
    let bounds = bounds_of(drawing, &worked, &legends, &placed, within);
    let unit = [
        folio_component::Scalar::new(frame.unit_x),
        folio_component::Scalar::new(frame.unit_y),
    ];
    if is_too_large(bounds) {
        problems.push(too_large(drawing));
        let empty = ResolvedDrawing {
            under_legends: folio_component::Scalar::new(0.0),
            size: folio_component::Size::zero(),
            offset: Point::zero(),
            unit,
            items: EcoVec::new(),
            labels: EcoVec::new(),
            alt: drawing.alt.clone(),
            decorative: drawing.decorative,
        };
        return (empty, problems);
    }

    let shift = Shift {
        dx: -bounds.x0,
        dy: -bounds.y1,
    };
    let (frames, texts) = legend_parts(legends);
    let (mut items, index) = resolve_items(drawing, worked, frames, shift);
    let labels = resolve_labels(labels, &placed, texts, &mut items, &index, shift);
    let resolved = ResolvedDrawing {
        under_legends,
        size: folio_component::Size::new(Abs::pt(bounds.width()), Abs::pt(bounds.height())),
        offset: Point::new(Abs::pt(shift.dx), Abs::pt(shift.dy)),
        unit,
        items: items.into_iter().collect(),
        labels,
        alt: drawing.alt.clone(),
        decorative: drawing.decorative,
    };
    (resolved, problems)
}

/// Whether a primitive is out of the way of what is shown: hidden, or held
/// back for another state of a dynamic element (SPEC §10.5).
fn away(item: &DrawItem) -> bool {
    item.hidden || item.held_back
}

/// Works out the drawing's primitives, and their labels. A legend's are
/// left for [`legends`], as they are set in its block once the rest of the
/// drawing is known (SPEC §9.3).
fn work_out(
    drawing: &TextDrawing,
    frame: &Frame,
    label: &mut dyn FnMut(usize) -> Option<Alone>,
    problems: &mut Vec<Diagnostic>,
) -> (Vec<Option<Worked>>, Vec<Pending>) {
    let mut labels = Vec::new();
    let worked = drawing
        .items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            item.legend
                .is_none()
                .then(|| draw_item(item, index, frame, &mut labels, problems, label))
        })
        .collect();
    (worked, labels)
}

/// The marks of the primitives that `of` keeps, in the drawing's order.
fn marks<'a>(
    drawing: &'a TextDrawing,
    worked: &'a [Option<Worked>],
    of: impl Fn(&DrawItem) -> bool + 'a,
) -> impl Iterator<Item = &'a WorkedMark> {
    drawing
        .items
        .iter()
        .zip(worked)
        .filter(move |(item, _)| of(item))
        .filter_map(|(_, w)| w.as_ref())
        .flat_map(|w| w.marks.iter())
}

/// The lines of the marks that labels avoid.
fn obstacles_of<'a>(marks: impl Iterator<Item = &'a WorkedMark>) -> Vec<Obstacle> {
    marks
        .filter(|(_, avoid, _)| *avoid)
        .flat_map(|(mark, _, _)| mark.obstacles())
        .collect()
}

/// Where the legends may stand: in a corner of the box the drawing's axes
/// enclose, clear of the axes and their ticks, where it has axes along the
/// edges of one and the legend fits in it; else of the area the drawing's
/// marks cover (SPEC §9.3, D-1138-2).
fn legend_areas(drawing: &TextDrawing, worked: &[Option<Worked>]) -> Areas {
    Areas {
        axes: axes_box(drawing, worked),
        marks: marks(drawing, worked, |item| !away(item))
            .filter_map(|(mark, _, _)| mark.bounds())
            .reduce(|a, b| a.union(b))
            .unwrap_or(folio_draw::Rect::ZERO),
    }
}

/// How much the shown legends stand over: lines, filled symbols, such as a
/// series' points, and the legends before them. Text may stand on other
/// fills. With it, the lines that keep labels off every legend.
fn legends_over(
    drawing: &TextDrawing,
    worked: &[Option<Worked>],
    obstacles: &[Obstacle],
    legends: &[LaidLegend],
) -> (folio_component::Scalar, Vec<Obstacle>) {
    let mut coverable = obstacles.to_vec();
    for (mark, avoid, role) in marks(drawing, worked, |item| !away(item)) {
        let filled = *avoid && *role == MarkRole::Symbol && mark.obstacles().is_empty();
        if filled && let Some(bounds) = mark.bounds() {
            coverable.extend(edges(bounds));
        }
    }
    let mut under: f64 = 0.0;
    let mut around = Vec::new();
    for legend in legends {
        let lines = edges(legend.rect).into_iter().chain(diagonals(legend.rect));
        if legend.legend.hidden {
            around.extend(lines);
        } else {
            under += folio_draw::crossings(legend.rect, &coverable);
            let lines: Vec<Obstacle> = lines.collect();
            coverable.extend_from_slice(&lines);
            around.extend(lines);
        }
    }
    (folio_component::Scalar::new(under), around)
}

/// The edges of a rectangle, as lines to keep clear of.
pub(super) fn edges(r: folio_draw::Rect) -> [Obstacle; 4] {
    let [a, b, c, d] = corners(r);
    [(a, b, 0.0), (b, c, 0.0), (c, d, 0.0), (d, a, 0.0)]
}

/// The diagonals of a rectangle, which keep what is smaller than it from
/// standing inside its edges.
pub(super) fn diagonals(r: folio_draw::Rect) -> [Obstacle; 2] {
    let [a, b, c, d] = corners(r);
    [(a, c, 0.0), (b, d, 0.0)]
}

fn corners(r: folio_draw::Rect) -> [folio_draw::Point; 4] {
    [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)]
        .map(|(x, y)| folio_draw::Point::new(x, y))
}

/// The labels of a drawing being placed: those of what is shown avoid its
/// lines and each other. Those held back are placed state by state, each
/// avoiding what its state shows; a label of several states keeps the place
/// of the first.
struct Placing<'a> {
    drawing: &'a TextDrawing,
    worked: &'a [Option<Worked>],
    labels: &'a [Pending],
    /// What the labels of what is shown avoid, legends included.
    obstacles: &'a [Obstacle],
    around_legends: &'a [Obstacle],
    /// The place of each label that has one.
    places: Vec<Option<folio_draw::Placed>>,
}

impl Placing<'_> {
    /// Places every label of a drawing drawn again on the side it had,
    /// given by `sides`, which is empty for a drawing drawn first.
    fn on_sides(&mut self, sides: &HashMap<usize, Side>) {
        if sides.is_empty() {
            return;
        }
        for (label, place) in self.labels.iter().zip(&mut self.places) {
            let mut request = label.request.clone();
            if let Some(side) = sides.get(&label.paragraph) {
                request.sides = vec![*side];
            }
            *place = folio_draw::place_labels(&[request], &[]).pop();
        }
    }

    /// Places the labels of what is shown, then those of each state that
    /// something is held back for.
    fn by_state(&mut self) {
        let drawing = self.drawing;
        self.in_state(None);
        let mut states: Vec<&EcoString> = Vec::new();
        for item in drawing.items.iter().filter(|item| item.held_back) {
            for state in &item.states {
                if !states.contains(&state) {
                    states.push(state);
                }
            }
        }
        for state in states {
            self.in_state(Some(state));
        }
    }

    /// Places the labels a state shows that have no place yet; `None` for
    /// the state that is shown.
    fn in_state(&mut self, state: Option<&EcoString>) {
        let shows = |item: &DrawItem| match state {
            None => !item.held_back,
            Some(state) => item.states.is_empty() || item.states.contains(state),
        };
        // Those placed already first, where they stand.
        let (fixed, new): (Vec<usize>, Vec<usize>) = (0..self.labels.len())
            .filter(|&i| shows(&self.drawing.items[self.labels[i].item]))
            .partition(|&i| self.places[i].is_some());
        if new.is_empty() {
            return;
        }
        let requests: Vec<LabelRequest> = fixed
            .iter()
            .chain(&new)
            .map(|&i| {
                let mut request = self.labels[i].request.clone();
                if let Some(placed) = self.places[i] {
                    request.sides = vec![placed.side];
                }
                request
            })
            .collect();
        let placed = match state {
            None => folio_draw::place_labels(&requests, self.obstacles),
            Some(_) => {
                let shown = marks(self.drawing, self.worked, |item| {
                    !item.hidden && shows(item)
                });
                let mut obstacles = obstacles_of(shown);
                obstacles.extend_from_slice(self.around_legends);
                folio_draw::place_labels(&requests, &obstacles)
            }
        };
        for (i, placed) in new.into_iter().zip(placed.into_iter().skip(fixed.len())) {
            self.places[i] = Some(placed);
        }
    }

    /// The place of every label: one held back in no state by name stands
    /// on the side it prefers.
    fn finish(self) -> Vec<folio_draw::Placed> {
        self.labels
            .iter()
            .zip(self.places)
            .flat_map(|(label, place)| {
                place.or_else(|| {
                    folio_draw::place_labels(std::slice::from_ref(&label.request), &[]).pop()
                })
            })
            .collect()
    }
}

/// Warns of each label no position left free.
fn warn_of_overlaps(
    labels: &[Pending],
    placed: &[folio_draw::Placed],
    problems: &mut Vec<Diagnostic>,
) {
    for (label, _) in labels
        .iter()
        .zip(placed)
        .filter(|(label, place)| !place.free && !label.told)
    {
        problems.push(
            Diagnostic::warning(
                label.span,
                "this label overlaps the drawing or another label: no position around \
                 its anchor is free",
            )
            .with_hint("move it with `label-side` or `label-position`, or make room for it"),
        );
    }
}

/// The box of all a drawing holds, hidden primitives included, and of
/// `within`.
fn bounds_of(
    drawing: &TextDrawing,
    worked: &[Option<Worked>],
    legends: &[LaidLegend],
    placed: &[folio_draw::Placed],
    within: Option<folio_draw::Rect>,
) -> folio_draw::Rect {
    let legends = legends.iter().flat_map(|legend| {
        let frame = legend.frame.marks.iter();
        std::iter::once(legend.rect)
            .chain(frame.filter_map(|(mark, _, _)| mark.bounds()))
            .chain(legend.texts.iter().map(|text| text.rect))
    });
    let marks = marks(drawing, worked, |item| !away(item))
        .chain(marks(drawing, worked, away))
        .filter_map(|(mark, _, _)| mark.bounds());
    legends
        .chain(marks)
        .chain(placed.iter().map(|place| place.rect))
        .chain(within)
        .reduce(|a, b| a.union(b))
        .unwrap_or(folio_draw::Rect::ZERO)
}

/// Whether a drawing with this box is not drawn ([`MAX_SIDE`]).
fn is_too_large(bounds: folio_draw::Rect) -> bool {
    let finite = [bounds.x0, bounds.y0, bounds.x1, bounds.y1]
        .iter()
        .all(|v| v.is_finite());
    !finite || bounds.width() > MAX_SIDE || bounds.height() > MAX_SIDE
}

/// The warning about a drawing that is not drawn for its size.
fn too_large(drawing: &TextDrawing) -> Diagnostic {
    let span = drawing
        .items
        .first()
        .map_or(folio_syntax::Span::detached(), |i| i.span);
    Diagnostic::warning(
        span,
        eco_format!(
            "this drawing would be more than {}pt across, so it is left out; make its \
             `unit` smaller",
            MAX_SIDE
        ),
    )
}

/// A legend's frame, waiting for the legend's first primitive, given by
/// its index, before which it is drawn.
struct LegendFrame {
    first: usize,
    worked: Worked,
    legend: Arc<DrawLegend>,
}

/// The frames of the legends, but for those whose group draws no line or
/// fill, and the texts of their entries.
fn legend_parts(legends: Vec<LaidLegend>) -> (Vec<LegendFrame>, Vec<LegendText>) {
    let mut frames = Vec::new();
    let mut texts = Vec::new();
    for legend in legends {
        if !legend.frame.marks.is_empty() {
            frames.push(LegendFrame {
                first: legend.first,
                worked: legend.frame,
                legend: legend.legend,
            });
        }
        texts.extend(legend.texts);
    }
    (frames, texts)
}

/// The primitives of a drawing in its own box, each legend's frame before
/// the legend's first primitive, so that it is drawn below its entries;
/// and the place of each primitive of the drawing among them.
fn resolve_items(
    drawing: &TextDrawing,
    worked: Vec<Option<Worked>>,
    frames: Vec<LegendFrame>,
    shift: Shift,
) -> (Vec<ResolvedItem>, Vec<usize>) {
    let mut items = Vec::with_capacity(drawing.items.len() + frames.len());
    let mut index = Vec::with_capacity(drawing.items.len());
    let mut frames: Vec<Option<LegendFrame>> = frames.into_iter().map(Some).collect();
    for (i, (item, worked)) in drawing.items.iter().zip(worked).enumerate() {
        for slot in &mut frames {
            if let Some(frame) = slot.take_if(|frame| frame.first == i) {
                let legend = &frame.legend;
                items.push(shift.item(
                    frame.worked,
                    legend.hidden,
                    legend.groups.clone(),
                    Provenance {
                        location: legend.location,
                        span: legend.span,
                        element: folio_component::QualifiedName::new("group").expect("a name"),
                        classes: EcoVec::new(),
                    },
                ));
            }
        }
        index.push(items.len());
        items.push(shift.item(
            worked.expect("every primitive worked out"),
            away(item),
            item.groups.clone(),
            Provenance {
                location: item.location,
                span: item.span,
                element: item.element.clone(),
                classes: item.classes.clone(),
            },
        ));
    }
    (items, index)
}

/// The labels of a drawing in its own box, those of its primitives and
/// ticks, then the texts of its legends where their blocks set them; each
/// is named by its owner in `items`, where `index` finds the drawing's
/// primitives.
fn resolve_labels(
    labels: Vec<Pending>,
    placed: &[folio_draw::Placed],
    texts: Vec<LegendText>,
    items: &mut [ResolvedItem],
    index: &[usize],
    shift: Shift,
) -> EcoVec<ResolvedLabel> {
    let mut resolved = EcoVec::new();
    for (n, (pending, place)) in labels.into_iter().zip(placed).enumerate() {
        let item = index[pending.item];
        let owner = &mut items[item];
        match (pending.tick, &mut owner.kind) {
            (Some(t), ResolvedKind::Axis { ticks, .. }) => {
                if let Some(tick) = ticks.make_mut().get_mut(t) {
                    tick.label = Some(n);
                }
            }
            _ => owner.label = Some(n),
        }
        resolved.push(ResolvedLabel {
            item,
            paragraph: pending.paragraph,
            origin: shift.corner(place.rect),
            size: folio_component::Size::new(pending.alone.size.width, pending.alone.size.height),
            side: place.side,
            free: place.free,
            items: pending.alone.items,
        });
    }
    for text in texts {
        let item = index[text.item];
        items[item].label = Some(resolved.len());
        resolved.push(ResolvedLabel {
            item,
            paragraph: text.paragraph,
            origin: shift.corner(text.rect),
            size: folio_component::Size::new(text.alone.size.width, text.alone.size.height),
            side: Side::Center,
            free: true,
            items: text.alone.items,
        });
    }
    resolved
}

/// The move from the page to the drawing's own box, in points.
#[derive(Copy, Clone)]
struct Shift {
    dx: f64,
    dy: f64,
}

impl Shift {
    fn at(self, p: folio_draw::Point) -> Point {
        Point::new(Abs::pt(p.x + self.dx), Abs::pt(p.y + self.dy))
    }

    fn points(self, points: &[folio_draw::Point]) -> EcoVec<Point> {
        points.iter().map(|p| self.at(*p)).collect()
    }

    /// The top left corner of a rectangle.
    fn corner(self, r: folio_draw::Rect) -> Point {
        self.at(folio_draw::Point::new(r.x0, r.y0))
    }

    /// A primitive in the drawing's box; a hidden one has no marks.
    fn item(
        self,
        worked: Worked,
        hidden: bool,
        groups: EcoVec<Location>,
        provenance: Provenance,
    ) -> ResolvedItem {
        let (marks, roles) = if hidden {
            (EcoVec::new(), EcoVec::new())
        } else {
            worked
                .marks
                .iter()
                .filter_map(|(mark, _, role)| {
                    Some((lower(mark, worked.rule, self.dx, self.dy)?, *role))
                })
                .unzip()
        };
        ResolvedItem {
            kind: self.kind(worked.kind),
            style: worked.style,
            marks,
            roles,
            label: None,
            groups,
            provenance,
            hidden,
        }
    }

    fn kind(self, kind: Kind) -> ResolvedKind {
        match kind {
            Kind::Shape(geometry) => ResolvedKind::Shape {
                geometry: self.geometry(geometry),
            },
            Kind::Path {
                points,
                closed,
                smooth,
            } => ResolvedKind::Path {
                points: self.points(&points),
                closed,
                smooth,
            },
            Kind::Arrow(points) => ResolvedKind::Arrow {
                points: self.points(&points),
            },
            Kind::Label(p) => ResolvedKind::Label { at: self.at(p) },
            Kind::GridPaper(from, to) => ResolvedKind::GridPaper {
                from: self.at(from),
                to: self.at(to),
            },
            Kind::Axis { from, to, ticks } => ResolvedKind::Axis {
                from: self.at(from),
                to: self.at(to),
                ticks: ticks.into_iter().map(|tick| self.tick(tick)).collect(),
            },
        }
    }

    fn geometry(self, geometry: PageGeometry) -> ResolvedGeometry {
        match geometry {
            PageGeometry::Rect(a, b) => ResolvedGeometry::Rect(self.at(a), self.at(b)),
            PageGeometry::Circle(c, r) => ResolvedGeometry::Circle(self.at(c), Abs::pt(r)),
            PageGeometry::Ellipse(c, rx, ry) => {
                ResolvedGeometry::Ellipse(self.at(c), Abs::pt(rx), Abs::pt(ry))
            }
            PageGeometry::Polygon(points) => ResolvedGeometry::Polygon(self.points(&points)),
            PageGeometry::Polyline(points) => ResolvedGeometry::Polyline(self.points(&points)),
        }
    }

    fn tick(self, tick: MarkedTick) -> ResolvedTick {
        ResolvedTick {
            at: self.at(tick.at),
            value: tick.value,
            minor: tick.minor,
            length: Abs::pt(tick.length),
            stroke: tick.stroke,
            label: None,
        }
    }
}
