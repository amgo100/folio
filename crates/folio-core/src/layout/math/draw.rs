//! Drawings in layout (SPEC §9): each `draw` element's primitives turned
//! into shapes by `folio-draw`, its labels set in the document's fonts and
//! placed around their anchors, and the whole sized as one object of its
//! paragraph, drawn above its baseline like an image.

use std::collections::HashMap;

use ecow::EcoVec;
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
    Collected, DrawItem, DrawKind, DrawLabel, HeadSpec, LabelAt, Look, TextDrawing, TextParagraph,
};

/// The drawings of a build's paragraphs laid out, by the location of their
/// elements; `formulas` are the build's formulas laid out, which the
/// labels' inline maths read.
pub(super) fn drawings(
    db: &dyn Db,
    build: Build<'_>,
    collected: &Collected,
    formulas: &EcoVec<Option<LaidMath>>,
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
        images: Images::default(),
        drawings: Images::default(),
    };
    let cache = db.layout_cache();
    for (location, drawing) in wanted {
        db.unwind_if_revision_cancelled();
        let mut label = |index: usize| {
            let paragraph: &TextParagraph = text.paragraphs.get(index)?;
            set_alone(paragraph, props, &mut metrics, &maths, cache)
        };
        let (laid, unplaced) = lay_out(drawing, &mut label);
        for span in unplaced {
            diag::report(
                db,
                Diagnostic::warning(
                    span,
                    "this label overlaps the drawing or another label: no position around \
                     its anchor is free",
                )
                .with_hint("move it with `label-side` or `label-position`, or make room for it"),
            );
        }
        out.insert(location, laid);
    }
    Images(out)
}

/// A label set, waiting for its place.
struct Pending {
    request: LabelRequest,
    alone: Alone,
    span: folio_syntax::Span,
}

/// Lays a drawing out: what it draws from the start of its baseline, which
/// is its bottom edge, and the primitives whose labels no position left
/// free. `label` sets a paragraph of the build on its own lines.
fn lay_out(
    drawing: &TextDrawing,
    label: &mut dyn FnMut(usize) -> Option<Alone>,
) -> (LaidImage, Vec<folio_syntax::Span>) {
    let frame = frame(drawing);
    let mut marks: Vec<(Mark, folio_syntax::Span, bool)> = Vec::new();
    let mut labels: Vec<Pending> = Vec::new();
    for item in &drawing.items {
        draw_item(item, &frame, &mut marks, &mut labels, label);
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
    let mut unplaced = Vec::new();
    let mut bounds: Option<folio_draw::Rect> = None;
    let mut grow = |r: folio_draw::Rect| bounds = Some(bounds.map_or(r, |b| b.union(r)));
    for (mark, _, _) in &marks {
        if let Some(r) = mark.bounds() {
            grow(r);
        }
    }
    for (pending, place) in labels.iter().zip(&placed) {
        grow(place.rect);
        if !place.free {
            unplaced.push(pending.span);
        }
    }
    let bounds = bounds.unwrap_or(folio_draw::Rect::ZERO);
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
    (LaidImage { metrics, items }, unplaced)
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
    let (ex, ey) = extent(drawing);
    let width = drawing.width.map(|w| w.to_pt()).filter(|_| ex > 1e-9);
    let height = drawing.height.map(|h| h.to_pt()).filter(|_| ey > 1e-9);
    match (width, height) {
        (Some(w), Some(h)) => {
            frame.unit_x = w / ex;
            frame.unit_y = h / ey;
        }
        (Some(w), None) => {
            frame.unit_x = w / ex;
            frame.unit_y = frame.unit_x * aspect;
        }
        (None, Some(h)) => {
            frame.unit_y = h / ey;
            frame.unit_x = frame.unit_y / aspect;
        }
        (None, None) => {}
    }
    frame
}

/// How far the drawing's geometry reaches along `x` and `y`, in its units.
fn extent(drawing: &TextDrawing) -> (f64, f64) {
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
            DrawKind::Shape { points, radii, .. } => {
                let (rx, ry) = (radii.0.get(), radii.1.get());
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
            if closed && let Some((angle, spacing)) = look.hatch {
                let (color, width) = look.stroke.unwrap_or((Color::BLACK, Abs::pt(0.4)));
                let lines = folio_draw::hatch(&outline, angle.get(), spacing.to_pt());
                push(
                    Mark {
                        path: lines,
                        fill: None,
                        line: Some(Line::solid(rgba(color), width.to_pt().min(0.5))),
                    },
                    false,
                );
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
                    if let Some(alone) = paragraph.and_then(|i| label(i)) {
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
        .unwrap_or(rgba(Color::BLACK));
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
        fill_rule: FillRule::NonZero,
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
        };
        let (laid, unplaced) = lay_out(&drawing, &mut |_| None);
        assert!(unplaced.is_empty());
        // 30pt wide and 30pt tall, with half the line's width around.
        assert_eq!(laid.metrics.width, Abs::pt(31.0));
        assert!((laid.metrics.ascent.to_pt() - 30.5).abs() < 1e-6);
        // The rectangle's line, the arrow's line and its head.
        assert_eq!(laid.items.len(), 3);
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
        };
        let frame = frame(&drawing);
        assert!((frame.unit_x - 25.0).abs() < 1e-9);
        assert!((frame.unit_y - 12.5).abs() < 1e-9);
    }
}
