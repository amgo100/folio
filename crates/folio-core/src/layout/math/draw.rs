//! Drawings in layout (SPEC §9): each `draw` element's primitives turned
//! into shapes by `folio-draw`, its labels set in the document's fonts and
//! placed around their anchors, and the whole sized as one object of its
//! paragraph, drawn above its baseline like an image.

use std::collections::{HashMap, HashSet};

use ecow::{EcoVec, eco_format};
use folio_component::{
    Abs, Color, Dash, FillRule, FragmentItem, LineCap, LineJoin, Location, Paint, Path, Point,
    Ratio, Shape, Stroke,
};
use folio_draw::{
    BezPath, Frame, Geometry, Head, HeadKind, LabelRequest, Line, Mark, PathEl, Rgba, Side, Size,
    Vec2,
};

use super::{Images, LaidImage, LaidMath, Maths};
use crate::db::{Build, Db};
use crate::diag::{self, Diagnostic};
use crate::fonts::fonts;
use crate::layout::FaceMetrics;
use crate::layout::flow::{Alone, set_alone};
use crate::layout::paragraph::ObjectMetrics;
use crate::pipeline::step_styled;
use crate::span_map::source_ref;
use crate::text::{
    Collected, DrawItem, DrawKind, DrawLabel, HeadSpec, LabelAt, Look, Text, TextDrawing,
    TextParagraph,
};

/// The drawings of a build's paragraphs laid out, by the location of their
/// elements; `formulas` and `images` are the build's formulas and images
/// laid out, which the labels' inline maths and images read.
pub(super) fn drawings(
    db: &dyn Db,
    build: Build<'_>,
    collected: &Collected,
    formulas: &EcoVec<Option<LaidMath>>,
    images: &Images,
) -> Images {
    let mut out = HashMap::new();
    let wanted: Vec<(Location, &TextDrawing)> = collected
        .paragraphs
        .iter()
        .flat_map(|p| p.objects.iter())
        .filter_map(|o| Some((o.location, o.drawing.as_deref()?)))
        .collect();
    if wanted.is_empty() {
        return Images(out);
    }
    let (Some(text), Some(styled)) = (
        crate::text::text(db, build).as_ref(),
        step_styled(db, build),
    ) else {
        return Images(out);
    };
    let props = &styled.properties;
    let fonts = fonts(db, build.project(db));
    let mut metrics = FaceMetrics::new(fonts);
    let maths = Maths {
        formulas: formulas.clone(),
        images: images.clone(),
        drawings: Images::default(),
    };
    let cache = db.layout_cache();
    for (location, drawing) in wanted {
        db.unwind_if_revision_cancelled();
        // Its labels set, whose lines come from the line-break cache; the
        // drawing is laid out again only where they or it changed (SPEC
        // §9.4).
        let labels: Vec<(usize, Option<Alone>)> = drawing_labels(drawing)
            .map(|index| {
                let paragraph: Option<&TextParagraph> = text.paragraphs.get(index);
                let alone =
                    paragraph.and_then(|p| set_alone(p, props, &mut metrics, &maths, cache));
                (index, alone)
            })
            .collect();
        let (laid, problems) = cache.drawing(drawing, labels.clone(), || {
            let set: HashMap<usize, Option<Alone>> = labels.into_iter().collect();
            let mut label = |index: usize| set.get(&index).cloned().flatten();
            lay_out(drawing, &mut label)
        });
        for problem in problems {
            diag::report(db, problem);
        }
        out.insert(location, laid);
    }
    Images(out)
}

/// The paragraphs of the labels of a build's drawings, by index: they are
/// set on lines of their own, so the lines the `lines` query breaks them
/// into at the body's width are not reported.
pub(in crate::layout) fn label_paragraphs(text: &Text) -> HashSet<usize> {
    text.paragraphs
        .iter()
        .flat_map(|p| p.objects.iter().filter_map(|o| o.drawing.as_deref()))
        .flat_map(drawing_labels)
        .collect()
}

/// The paragraphs of a drawing's labels, by index, in the drawing's order:
/// its primitives' labels and its axes' tick labels.
fn drawing_labels(drawing: &TextDrawing) -> impl Iterator<Item = usize> + '_ {
    drawing.items.iter().flat_map(|item| {
        let ticks = match &item.kind {
            DrawKind::Axis { ticks, .. } => ticks.iter().filter_map(|(_, p)| *p).collect(),
            _ => Vec::new(),
        };
        item.label
            .as_ref()
            .map(|l| l.paragraph)
            .into_iter()
            .chain(ticks)
    })
}

/// A label set, waiting for its place.
struct Pending {
    request: LabelRequest,
    alone: Alone,
    span: folio_syntax::Span,
}

/// The largest side of a drawing, in points: a drawing larger than this
/// is drawn as nothing, with a warning, so that no geometry far off the
/// page reaches the writers.
const MAX_SIDE: f64 = 14_400.0;

/// Lays a drawing out: what it draws from the start of its baseline, which
/// is its bottom edge, and the warnings about it, such as a label no
/// position left free. `label` sets a paragraph of the build on its own
/// lines.
fn lay_out(
    drawing: &TextDrawing,
    label: &mut dyn FnMut(usize) -> Option<Alone>,
) -> (LaidImage, Vec<Diagnostic>) {
    let frame = frame(drawing);
    let mut marks: Vec<(Mark, folio_syntax::Span, bool)> = Vec::new();
    let mut labels: Vec<Pending> = Vec::new();
    let mut problems: Vec<Diagnostic> = Vec::new();
    // The marks of hidden primitives: their place, not drawn (SPEC §6.3).
    let mut hidden: Vec<Mark> = Vec::new();
    for item in &drawing.items {
        let before = marks.len();
        draw_item(item, &frame, &mut marks, &mut labels, &mut problems, label);
        if item.hidden {
            hidden.extend(marks.drain(before..).map(|(mark, _, _)| mark));
        }
    }
    // Labels avoid the drawing's lines (not its fills or hatching) and
    // each other (SPEC §9.3).
    let obstacles: Vec<(folio_draw::Point, folio_draw::Point, f64)> = marks
        .iter()
        .filter(|(_, _, avoid)| *avoid)
        .flat_map(|(mark, _, _)| mark.obstacles())
        .collect();
    let requests: Vec<LabelRequest> = labels.iter().map(|l| l.request.clone()).collect();
    let placed = folio_draw::place_labels(&requests, &obstacles);
    let mut bounds: Option<folio_draw::Rect> = None;
    let mut grow = |r: folio_draw::Rect| bounds = Some(bounds.map_or(r, |b| b.union(r)));
    for mark in marks.iter().map(|(mark, _, _)| mark).chain(&hidden) {
        if let Some(r) = mark.bounds() {
            grow(r);
        }
    }
    for (pending, place) in labels.iter().zip(&placed) {
        grow(place.rect);
        if !place.free {
            problems.push(
                Diagnostic::warning(
                    pending.span,
                    "this label overlaps the drawing or another label: no position around \
                     its anchor is free",
                )
                .with_hint("move it with `label-side` or `label-position`, or make room for it"),
            );
        }
    }
    let bounds = bounds.unwrap_or(folio_draw::Rect::ZERO);
    let finite = [bounds.x0, bounds.y0, bounds.x1, bounds.y1]
        .iter()
        .all(|v| v.is_finite());
    if !finite || bounds.width() > MAX_SIDE || bounds.height() > MAX_SIDE {
        let span = drawing
            .items
            .first()
            .map_or(folio_syntax::Span::detached(), |i| i.span);
        problems.push(Diagnostic::warning(
            span,
            eco_format!(
                "this drawing would be more than {}pt across, so it is left out; make its \
                 `unit` smaller",
                MAX_SIDE
            ),
        ));
        let metrics = ObjectMetrics {
            width: Abs::zero(),
            ascent: Abs::zero(),
            descent: Abs::zero(),
            shift: Abs::zero(),
            binds: false,
            after: None,
        };
        return (
            LaidImage {
                metrics,
                items: EcoVec::new(),
            },
            problems,
        );
    }
    let (dx, dy) = (-bounds.x0, -bounds.y1);
    let mut items: EcoVec<(Point, FragmentItem)> = EcoVec::new();
    for (mark, span, _) in &marks {
        if let Some(shape) = lower(mark, dx, dy) {
            items.push((Point::zero(), FragmentItem::shape(shape, source_ref(*span))));
        }
    }
    for (pending, place) in labels.iter().zip(&placed) {
        let origin = Point::new(Abs::pt(place.rect.x0 + dx), Abs::pt(place.rect.y0 + dy));
        for (at, item) in &pending.alone.items {
            items.push((origin + *at, item.clone()));
        }
    }
    let width = Abs::pt(bounds.width());
    let height = Abs::pt(bounds.height());
    let metrics = ObjectMetrics {
        width,
        ascent: height,
        descent: Abs::zero(),
        shift: Abs::zero(),
        binds: false,
        after: None,
    };
    (LaidImage { metrics, items }, problems)
}

/// How the drawing's units map to the page: `unit` along `x` and `unit`
/// × `aspect` along `y`, scaled so that its geometry spans `width` or
/// `height` where they are given.
fn frame(drawing: &TextDrawing) -> Frame {
    let aspect = drawing.aspect.get();
    let unit = drawing.unit.to_pt();
    let mut frame = Frame {
        unit_x: unit,
        unit_y: unit * aspect,
    };
    let width = drawing.width.map(|w| w.to_pt());
    let height = drawing.height.map(|h| h.to_pt());
    let (ex, _) = extent(drawing, 1.0 / aspect);
    if let Some(w) = width.filter(|_| ex > 1e-9) {
        frame.unit_x = w / ex;
        frame.unit_y = frame.unit_x * aspect;
    }
    if let Some(h) = height {
        match width {
            // Both: the `y` unit that makes the geometry `h` tall. A
            // circle is round on the page, so its height follows the `x`
            // unit; the height grows with the `y` unit, so halving finds it.
            Some(_) => {
                let tall = |uy: f64| page_height(drawing, frame.unit_x, uy);
                let mut hi = frame.unit_y.max(1e-6);
                while tall(hi) < h && hi < 1e12 {
                    hi *= 2.0;
                }
                if tall(0.0) < h && tall(hi) >= h {
                    let mut lo = 0.0;
                    for _ in 0..80 {
                        let mid = (lo + hi) / 2.0;
                        if tall(mid) < h {
                            lo = mid;
                        } else {
                            hi = mid;
                        }
                    }
                    frame.unit_y = hi;
                }
            }
            // `height` alone scales both units, keeping `aspect`.
            None => {
                let (_, ey) = extent(drawing, 1.0 / aspect);
                if ey > 1e-9 {
                    frame.unit_y = h / ey;
                    frame.unit_x = frame.unit_y / aspect;
                }
            }
        }
    }
    frame
}

/// How tall the drawing's geometry is on the page with units `ux` and
/// `uy`, circles round.
fn page_height(drawing: &TextDrawing, ux: f64, uy: f64) -> f64 {
    let (mut top, mut bottom) = (f64::NEG_INFINITY, f64::INFINITY);
    let mut see = |y: f64, reach: f64| {
        top = top.max(y * uy + reach);
        bottom = bottom.min(y * uy - reach);
    };
    for item in &drawing.items {
        match &item.kind {
            DrawKind::Shape {
                geometry,
                points,
                radii,
            } => {
                let reach = if geometry.as_str() == "circle" {
                    radii.0.get() * ux
                } else {
                    radii.1.get() * uy
                };
                for (_, y) in points {
                    see(y.get(), reach);
                }
            }
            DrawKind::Path { points, .. }
            | DrawKind::Arrow { points }
            | DrawKind::Axis { points, .. } => {
                for (_, y) in points {
                    see(y.get(), 0.0);
                }
            }
            DrawKind::Label { at } => see(at.1.get(), 0.0),
        }
    }
    if top < bottom { 0.0 } else { top - bottom }
}

/// How far the drawing's geometry reaches along `x` and `y`, in its units,
/// where a unit of `x` is `ratio` units of `y`.
fn extent(drawing: &TextDrawing, ratio: f64) -> (f64, f64) {
    let (mut x0, mut y0, mut x1, mut y1) = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    let mut see = |x: f64, y: f64| {
        x0 = x0.min(x);
        x1 = x1.max(x);
        y0 = y0.min(y);
        y1 = y1.max(y);
    };
    for item in &drawing.items {
        match &item.kind {
            DrawKind::Shape {
                geometry,
                points,
                radii,
            } => {
                // A circle is round on the page: its radius is in units of
                // `x`.
                let rx = radii.0.get();
                let ry = if geometry.as_str() == "circle" {
                    rx * ratio
                } else {
                    radii.1.get()
                };
                for (x, y) in points {
                    see(x.get() - rx, y.get() - ry);
                    see(x.get() + rx, y.get() + ry);
                }
            }
            DrawKind::Path { points, .. }
            | DrawKind::Arrow { points }
            | DrawKind::Axis { points, .. } => {
                for (x, y) in points {
                    see(x.get(), y.get());
                }
            }
            DrawKind::Label { at } => see(at.0.get(), at.1.get()),
        }
    }
    if x0 > x1 {
        return (0.0, 0.0);
    }
    (x1 - x0, y1 - y0)
}

/// The marks and labels of a primitive.
fn draw_item(
    item: &DrawItem,
    frame: &Frame,
    marks: &mut Vec<(Mark, folio_syntax::Span, bool)>,
    labels: &mut Vec<Pending>,
    problems: &mut Vec<Diagnostic>,
    label: &mut dyn FnMut(usize) -> Option<Alone>,
) {
    let look = &item.look;
    let line = look.stroke.map(|(color, width)| Line {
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
    });
    let to_points = |points: &[(folio_component::Scalar, folio_component::Scalar)]| {
        points
            .iter()
            .map(|(x, y)| folio_draw::Point::new(x.get(), y.get()))
            .collect::<Vec<_>>()
    };
    let mut push = |mark: Mark, avoid: bool| marks.push((mark, item.span, avoid));
    // The outline the label is placed along, and its own anchor rule.
    let (outline, kind_side, default_at): (BezPath, Option<Side>, f64) = match &item.kind {
        DrawKind::Shape {
            geometry,
            points,
            radii,
        } => {
            let pts = to_points(points);
            let geometry = match (geometry.as_str(), pts.as_slice()) {
                ("rect", [a, b]) => Geometry::Rect(*a, *b),
                ("circle", [c]) => Geometry::Circle(*c, radii.0.get()),
                ("ellipse", [c]) => Geometry::Ellipse(*c, radii.0.get(), radii.1.get()),
                ("polygon", _) => Geometry::Polygon(pts),
                _ => Geometry::Polyline(pts),
            };
            let outline = geometry.outline(frame);
            let closed = geometry.is_closed();
            if closed && let Some(fill) = look.fill {
                push(
                    Mark {
                        path: outline.clone(),
                        fill: Some(rgba(fill)),
                        line: None,
                    },
                    false,
                );
            }
            if closed && let Some((angle, spacing, color)) = look.hatch {
                let width = look.stroke.map_or(Abs::pt(0.4), |(_, w)| w);
                match folio_draw::hatch(&outline, angle.get(), spacing.to_pt()) {
                    Some(lines) => push(
                        Mark {
                            path: lines,
                            fill: None,
                            line: Some(Line::solid(rgba(color), width.to_pt().min(0.5))),
                        },
                        false,
                    ),
                    None => problems.push(Diagnostic::warning(
                        item.span,
                        eco_format!(
                            "this hatching would take more than {} lines, so it is left out; \
                             make its distance larger",
                            folio_draw::MAX_HATCH_LINES
                        ),
                    )),
                }
            }
            stroke_with_heads(&outline, line.as_ref(), look, false, &mut push);
            (outline, None, -1.0)
        }
        DrawKind::Path {
            points,
            closed,
            smooth,
        } => {
            let outline = Geometry::Path {
                points: to_points(points),
                closed: *closed,
                smooth: *smooth,
            }
            .outline(frame);
            if *closed && let Some(fill) = look.fill {
                push(
                    Mark {
                        path: outline.clone(),
                        fill: Some(rgba(fill)),
                        line: None,
                    },
                    false,
                );
            }
            stroke_with_heads(&outline, line.as_ref(), look, false, &mut push);
            symbols(points, frame, look, line.as_ref(), &mut push);
            (outline, None, 1.0)
        }
        DrawKind::Arrow { points } => {
            let outline = Geometry::Polyline(to_points(points)).outline(frame);
            stroke_with_heads(&outline, line.as_ref(), look, true, &mut push);
            symbols(points, frame, look, line.as_ref(), &mut push);
            (outline, None, 1.0)
        }
        DrawKind::Label { at } => {
            let mut outline = BezPath::new();
            outline.move_to(frame.point(at.0.get(), at.1.get()));
            (outline, Some(Side::Center), 0.0)
        }
        DrawKind::Axis {
            points,
            range,
            ticks,
        } => {
            let outline = Geometry::Polyline(to_points(points)).outline(frame);
            stroke_with_heads(&outline, line.as_ref(), look, false, &mut push);
            let ends: Vec<folio_draw::Point> = outline
                .elements()
                .iter()
                .filter_map(|el| match el {
                    PathEl::MoveTo(p) | PathEl::LineTo(p) => Some(*p),
                    _ => None,
                })
                .collect();
            if let [a, b] = ends.as_slice() {
                let d = *b - *a;
                let len = (d.x * d.x + d.y * d.y).sqrt();
                let dir = if len > 1e-9 {
                    d / len
                } else {
                    Vec2::new(1.0, 0.0)
                };
                let normal = Vec2::new(-dir.y, dir.x);
                let horizontal = dir.x.abs() >= dir.y.abs();
                let tick_side = if horizontal { Side::Below } else { Side::Left };
                let (lo, hi) = (range.0.get(), range.1.get());
                let tick = 2.0;
                let mut tick_path = BezPath::new();
                for (value, paragraph) in ticks {
                    let t = if (hi - lo).abs() > 1e-12 {
                        (value.get() - lo) / (hi - lo)
                    } else {
                        0.0
                    };
                    let p = *a + d * t;
                    tick_path.move_to(p + normal * tick);
                    tick_path.line_to(p - normal * tick);
                    if let Some(alone) = paragraph.and_then(&mut *label) {
                        labels.push(Pending {
                            request: LabelRequest {
                                anchor: folio_draw::Rect::from_points(p, p),
                                size: Size::new(
                                    alone.size.width.to_pt(),
                                    alone.size.height.to_pt(),
                                ),
                                sides: vec![tick_side],
                                gap: tick + 1.5,
                            },
                            alone,
                            span: item.span,
                        });
                    }
                }
                if let Some(line) = &line {
                    push(
                        Mark {
                            path: tick_path,
                            fill: None,
                            line: Some(Line {
                                dash: Vec::new(),
                                ..line.clone()
                            }),
                        },
                        true,
                    );
                }
            }
            (outline, None, 1.0)
        }
    };
    let Some(DrawLabel {
        paragraph,
        position,
        side,
        gap,
    }) = &item.label
    else {
        return;
    };
    let Some(alone) = label(*paragraph) else {
        return;
    };
    let point = |(p, d): (folio_draw::Point, Vec2)| (folio_draw::Rect::from_points(p, p), d);
    let (anchor, direction) = match position {
        LabelAt::Along(t) => point(folio_draw::point_at(&outline, t.get())),
        // A shape's label stands in its middle, or beside it.
        LabelAt::Auto if default_at < 0.0 => (kurbo_bounds(&outline), Vec2::new(1.0, 0.0)),
        LabelAt::Auto => point(folio_draw::point_at(&outline, default_at)),
    };
    let preferred = side
        .or(kind_side)
        .unwrap_or_else(|| match (&item.kind, default_at) {
            (DrawKind::Shape { .. }, _) => Side::Center,
            // An axis's label stands beyond its end.
            (DrawKind::Axis { .. }, _) => beyond(direction),
            _ => beside(direction),
        });
    labels.push(Pending {
        request: LabelRequest {
            anchor,
            size: Size::new(alone.size.width.to_pt(), alone.size.height.to_pt()),
            sides: preferred.candidates(),
            // A centred label ignores the gap; the positions around it
            // keep it.
            gap: gap.to_pt(),
        },
        alone,
        span: item.span,
    });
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

fn kurbo_bounds(path: &BezPath) -> folio_draw::Rect {
    let mark = Mark {
        path: path.clone(),
        fill: None,
        line: None,
    };
    mark.bounds().unwrap_or(folio_draw::Rect::ZERO)
}

/// The line of an outline, with its head and tail.
fn stroke_with_heads(
    outline: &BezPath,
    line: Option<&Line>,
    look: &Look,
    arrow: bool,
    push: &mut dyn FnMut(Mark, bool),
) {
    let Some(line) = line else {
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
    let (path, heads) = folio_draw::arrow_heads(
        outline,
        line,
        head(look.head, arrow),
        head(look.tail, false),
    );
    push(
        Mark {
            path,
            fill: None,
            line: Some(line.clone()),
        },
        true,
    );
    for mark in heads {
        push(mark, true);
    }
}

/// The symbols at the points of a line.
fn symbols(
    points: &[(folio_component::Scalar, folio_component::Scalar)],
    frame: &Frame,
    look: &Look,
    line: Option<&Line>,
    push: &mut dyn FnMut(Mark, bool),
) {
    let Some(kind) = look.symbol else {
        return;
    };
    let color = line
        .map(|l| l.color)
        .or(look.fill.map(rgba))
        .unwrap_or(rgba(look.color));
    for (x, y) in points {
        let at = frame.point(x.get(), y.get());
        let path = folio_draw::symbol(kind, at, look.symbol_size.to_pt());
        let mark = if kind.filled() {
            Mark {
                path,
                fill: Some(look.fill.map(rgba).unwrap_or(color)),
                line: None,
            }
        } else {
            Mark {
                path,
                fill: None,
                line: Some(Line::solid(color, line.map_or(0.6, |l| l.width))),
            }
        };
        push(mark, true);
    }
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
fn lower(mark: &Mark, dx: f64, dy: f64) -> Option<Shape> {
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
        // As hatching fills: by the even-odd rule.
        fill_rule: FillRule::EvenOdd,
        stroke,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::DrawPoint;
    use folio_component::Scalar;

    fn look() -> Look {
        Look {
            stroke: Some((Color::BLACK, Abs::pt(1.0))),
            color: Color::BLACK,
            dash: EcoVec::new(),
            cap: LineCap::Butt,
            join: LineJoin::Miter,
            fill: None,
            hatch: None,
            symbol: None,
            symbol_size: Abs::pt(4.0),
            head: HeadSpec::Auto(None),
            tail: HeadSpec::None,
        }
    }

    fn p(x: f64, y: f64) -> DrawPoint {
        (Scalar::new(x), Scalar::new(y))
    }

    fn item(kind: DrawKind) -> DrawItem {
        DrawItem {
            kind,
            look: look(),
            label: None,
            span: folio_syntax::Span::detached(),
            location: Location::DETACHED,
            hidden: false,
        }
    }

    #[test]
    fn a_drawing_is_as_large_as_its_marks() {
        let drawing = TextDrawing {
            unit: Abs::pt(10.0),
            width: None,
            height: None,
            aspect: Scalar::new(1.0),
            items: EcoVec::from([
                item(DrawKind::Shape {
                    geometry: "rect".into(),
                    points: EcoVec::from([p(0.0, 0.0), p(3.0, 1.5)]),
                    radii: p(0.0, 0.0),
                }),
                item(DrawKind::Arrow {
                    points: EcoVec::from([p(1.5, 1.5), p(1.5, 3.0)]),
                }),
            ]),
            alt: None,
            decorative: false,
        };
        let (laid, problems) = lay_out(&drawing, &mut |_| None);
        assert!(problems.is_empty());
        // 30pt wide and 30pt tall, with half the line's width around.
        assert_eq!(laid.metrics.width, Abs::pt(31.0));
        assert!((laid.metrics.ascent.to_pt() - 30.5).abs() < 1e-6);
        // The rectangle's line, the arrow's line and its head.
        assert_eq!(laid.items.len(), 3);
    }

    #[test]
    fn height_with_a_circle() {
        let drawing = |path_y: f64| TextDrawing {
            unit: Abs::cm(1.0),
            width: Some(Abs::pt(100.0)),
            height: Some(Abs::pt(100.0)),
            aspect: Scalar::new(1.0),
            items: EcoVec::from([
                item(DrawKind::Shape {
                    geometry: "circle".into(),
                    points: EcoVec::from([p(0.0, 0.0)]),
                    radii: p(1.0, 1.0),
                }),
                item(DrawKind::Path {
                    points: EcoVec::from([p(0.0, 0.0), p(3.0, path_y)]),
                    closed: false,
                    smooth: false,
                }),
            ]),
            alt: None,
            decorative: false,
        };
        // 4 units across, 25pt each; the circle reaches 25pt above and
        // below its centre, so the path's 2 units take the other 75pt.
        let two = drawing(2.0);
        let frame2 = frame(&two);
        assert!((frame2.unit_x - 25.0).abs() < 1e-9);
        assert!((frame2.unit_y - 37.5).abs() < 1e-6, "{}", frame2.unit_y);
        assert!((page_height(&two, frame2.unit_x, frame2.unit_y) - 100.0).abs() < 1e-6);
        // A flat path: only the circle is tall, and no `y` unit makes it
        // 100pt, so the unit keeps its aspect.
        let flat = frame(&drawing(0.0));
        assert!((flat.unit_y - 25.0).abs() < 1e-9, "{}", flat.unit_y);
    }

    #[test]
    fn width_scales_the_unit() {
        let drawing = TextDrawing {
            unit: Abs::cm(1.0),
            width: Some(Abs::pt(100.0)),
            height: None,
            aspect: Scalar::new(0.5),
            items: EcoVec::from([item(DrawKind::Path {
                points: EcoVec::from([p(0.0, 0.0), p(4.0, 4.0)]),
                closed: false,
                smooth: false,
            })]),
            alt: None,
            decorative: false,
        };
        let frame = frame(&drawing);
        assert!((frame.unit_x - 25.0).abs() < 1e-9);
        assert!((frame.unit_y - 12.5).abs() < 1e-9);
    }
}
