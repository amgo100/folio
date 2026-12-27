//! Drawings in layout (SPEC §9): each `draw` element's primitives turned
//! into shapes by `folio-draw`, its labels set in the document's fonts and
//! placed around their anchors, and the whole sized as one object of its
//! paragraph, drawn above its baseline like an image.

use std::collections::{HashMap, HashSet};

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    Abs, Color, Dash, FillRule, Fragment, FragmentItem, GlyphRun, LineCap, LineJoin, Location,
    Paint, Path, Point, Ratio, Shape, Stroke,
};
use folio_draw::{
    BezPath, Frame, Geometry, Head, HeadKind, LabelRequest, Line, Mark, PathEl, Rgba, Side, Size,
    Vec2,
};

mod refit;
pub mod resolved;

pub use self::refit::{Refit, refitted};

use self::resolved::{
    MarkRole, Provenance, ResolvedDrawing, ResolvedGeometry, ResolvedHatch, ResolvedHead,
    ResolvedItem, ResolvedKind, ResolvedLabel, ResolvedStroke, ResolvedStyle, ResolvedSymbol,
    ResolvedTick,
};

use std::sync::Arc;

use super::super::Cache;
use super::{Images, LaidImage, LaidMath, LineFit, Maths, Places, drawing_place};
use crate::db::{Build, Db};
use crate::diag::{self, Diagnostic};
use crate::fonts::fonts;
use crate::layout::FaceMetrics;
use crate::layout::flow::{Alone, set_alone};
use crate::layout::paragraph::ObjectMetrics;
use crate::pipeline::step_styled;
use crate::span_map::source_ref;
use crate::style::{BoxGeometry, BoxLen, BoxPoint, Properties};
use crate::text::{
    BackdropItem, Collected, DrawItem, DrawKind, DrawLabel, DrawLegend, HeadSpec, LabelAt,
    LegendCorner, Look, PicturePoints, Text, TextBackdrop, TextDrawing, TextParagraph,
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
    let found: Vec<(usize, Location, &Arc<TextDrawing>)> = collected
        .paragraphs
        .iter()
        .enumerate()
        .flat_map(|(i, p)| p.objects.iter().map(move |o| (i, o)))
        .filter_map(|(i, o)| Some((i, o.location, o.drawing.as_ref()?)))
        .collect();
    if found.is_empty() {
        return Images(out);
    }
    let (Some(text), Some(styled)) = (
        crate::text::text(db, build).as_ref(),
        step_styled(db, build),
    ) else {
        return Images(out);
    };
    let props = &styled.properties;
    // A drawing whose `width` is a part of its line's is that part of the
    // width of its paragraph's lines, as an image is (SPEC §7.2, §9.2,
    // D-1141-1): its whole box, its labels and lines included, so that
    // `100%` fills the line and no more. Its geometry is scaled to what
    // they leave, and its height keeps its shape.
    let slots = found.iter().any(|(_, _, d)| d.fraction.is_some()).then(|| {
        let body = super::super::PageMaster::of(&styled.page, props)
            .body
            .size
            .width;
        let host = super::super::component_host(db, build.project(db));
        super::super::flow::slots(
            &collected.root,
            &collected.notes,
            props,
            body,
            collected.paragraphs.len(),
            &collected.maths,
            &collected.pictures,
            &super::super::Containers::new(host.as_ref(), styled, build.target(db)),
        )
        .0
    });
    // Each with the width of its line, where its width is a part of it.
    let wanted: Vec<(Location, &Arc<TextDrawing>, Option<Abs>)> = found
        .into_iter()
        .map(|(i, location, drawing)| {
            let line = slots.as_ref().and_then(|s| s.get(i)).map(|s| s.width);
            (location, drawing, line)
        })
        .collect();
    let fonts = fonts(db, build.project(db));
    let mut metrics = FaceMetrics::new(fonts);
    let places = Places::new(collected);
    let maths = Maths {
        formulas: formulas.clone(),
        images: images.clone(),
        drawings: Images::default(),
    };
    let cache = db.layout_cache();
    for (location, drawing, target) in &wanted {
        let location = *location;
        db.unwind_if_revision_cancelled();
        // The drawing is laid out again only where its labels or it changed
        // (SPEC §9.4).
        let labels = set_labels(drawing, text, props, &mut metrics, &maths, cache);
        let fit = drawing.fraction.is_some().then(|| DrawingFit {
            drawing: Arc::clone(drawing),
            labels: labels.clone(),
            points: places.points(location),
        });
        let (laid, problems) = match (&fit, target) {
            (Some(fit), Some(line)) => fit.at(*line, cache),
            // No line to take a part of: a generated drawing at its own
            // width, as one without `width` is (SPEC §13.3).
            (Some(_), None) => {
                let width = Abs::cm(crate::text::GENERATED_WIDTH_CM);
                lay_cached(&geometry_wide(drawing, width), &labels, cache)
            }
            (None, _) => lay_cached(drawing, &labels, cache),
        };
        // Those of a drawing sized by its line are reported at the size its
        // page has it in ([`super::super::check_fitted`]).
        if fit.is_none() || target.is_none() {
            for problem in problems {
                diag::report(db, problem);
            }
        }
        let place =
            (laid.drawing.as_deref()).and_then(|resolved| places.drawing(location, resolved));
        out.insert(
            location,
            LaidImage {
                metrics: laid.metrics.placed(place),
                fit: fit.map(|fit| Arc::new(LineFit::Drawing(fit))),
                ..laid
            },
        );
    }
    Images(out)
}

/// A drawing whose `width` is a part of its line's (D-1141-1), with its
/// labels set: what lays it out in lines of any width (SPEC §7.2,
/// D-1866-1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct DrawingFit {
    drawing: Arc<TextDrawing>,
    labels: Vec<(usize, Option<Alone>)>,
    /// Its own points, where it has any (SPEC §7.1).
    points: Option<PicturePoints>,
}

impl DrawingFit {
    /// The part of its line's width it takes.
    pub(in crate::layout) fn of_line(&self) -> f64 {
        self.drawing.fraction.map_or(0.0, |f| f.of_line.get())
    }

    /// The drawing in a line `line` wide, from the world's cache where it
    /// was laid out before, with the warnings its layout gives: its whole
    /// box as wide as its part, its geometry narrowed by what its labels
    /// and lines add, which scaling leaves about the same; never to
    /// nothing.
    pub(in crate::layout) fn at(&self, line: Abs, cache: &Cache) -> (LaidImage, Vec<Diagnostic>) {
        let lay = |width| lay_cached(&geometry_wide(&self.drawing, width), &self.labels, cache);
        let target = (line * self.of_line())
            .max(Abs::zero())
            .min(Abs::pt(MAX_SIDE));
        let least = (target * 0.1).max(Abs::pt(1.0));
        let mut geometry = target;
        let mut laid = lay(geometry);
        for _ in 0..3 {
            let over = laid.0.metrics.width - target;
            if over.to_pt().abs() < 0.01 {
                break;
            }
            let next = (geometry - over).max(least);
            if (next - geometry).to_pt().abs() < 0.01 {
                break;
            }
            geometry = next;
            laid = lay(geometry);
        }
        let (mut laid, mut problems) = laid;
        if laid.metrics.width - target > Abs::pt(0.5) {
            let first = self.drawing.items.first();
            problems.push(Diagnostic::warning(
                first.map_or(folio_syntax::Span::detached(), |i| i.span),
                eco_format!(
                    "this drawing is {:.1}pt wider than the part of its line its `width` gives \
                     it: its labels and lines leave its geometry too little room",
                    (laid.metrics.width - target).to_pt()
                ),
            ));
        }
        let place = (self.points.zip(laid.drawing.as_deref()))
            .map(|(points, resolved)| drawing_place(points, resolved));
        laid.metrics = laid.metrics.placed(place);
        (laid, problems)
    }
}

/// `drawing` with its geometry `width` wide, its height by its shape.
fn geometry_wide(drawing: &TextDrawing, width: Abs) -> TextDrawing {
    let mut sized = drawing.clone();
    let width = width.max(Abs::zero());
    sized.width = Some(width);
    if let Some(h) = drawing.fraction.and_then(|f| f.height) {
        sized.height = Some(drawing.height.unwrap_or(width * h.get()));
    }
    sized
}

/// The labels of a drawing by their paragraphs, set, whose lines come from
/// the line-break cache. An animation's state sets the labels of its other
/// states too, which its box holds (SPEC §10.3).
fn set_labels(
    drawing: &TextDrawing,
    text: &Text,
    props: &Properties,
    metrics: &mut FaceMetrics<'_>,
    maths: &Maths,
    cache: &Cache,
) -> Vec<(usize, Option<Alone>)> {
    let states = drawing.states.iter();
    drawing_labels(drawing)
        .chain(states.flat_map(|state| drawing_labels(state)))
        .map(|index| {
            let paragraph: Option<&TextParagraph> = text.paragraphs.get(index);
            let alone = paragraph.and_then(|p| {
                let alone = set_alone(p, props, metrics, maths, cache)?;
                Some(boxed(alone, p.location))
            });
            (index, alone)
        })
        .collect()
}

/// The drawing that `text` holds, set apart from the build's flow, laid out
/// (D-2058-1): a drawing of page furniture, with the warnings about it.
pub(in crate::layout) fn drawn_alone(
    text: &Text,
    props: &Properties,
    fonts: &crate::fonts::Fonts,
    cache: &Cache,
) -> Option<(LaidImage, Vec<Diagnostic>)> {
    let drawing = (text.paragraphs.iter())
        .flat_map(|p| &p.objects)
        .find_map(|object| object.drawing.as_ref())?;
    let mut metrics = FaceMetrics::new(fonts);
    let labels = set_labels(drawing, text, props, &mut metrics, &Maths::default(), cache);
    Some(lay_cached(drawing, &labels, cache))
}

/// A drawing laid out with its labels set, from the world's cache where it
/// was before.
fn lay_cached(
    drawing: &TextDrawing,
    labels: &[(usize, Option<Alone>)],
    cache: &Cache,
) -> (LaidImage, Vec<Diagnostic>) {
    cache.drawing(drawing, labels.to_vec(), || {
        let set: HashMap<usize, Option<Alone>> = labels.iter().cloned().collect();
        let mut label = |index: usize| set.get(&index).cloned().flatten();
        lay_out(drawing, &mut label)
    })
}

/// A label set on its own lines in one box of its paragraph's instance,
/// so that its glyphs stand in a box of their own on the page, as a
/// paragraph's do: what the step pages leave out after a pause in it, the
/// span map and the structure find it there (#1276).
fn boxed(mut alone: Alone, location: Location) -> Alone {
    let mut own = Fragment::new(alone.size).with_location(location);
    own.first_baseline = alone.baseline;
    own.last_baseline = alone.last_baseline;
    own.items = std::mem::take(&mut alone.items);
    alone.items = EcoVec::from([(Point::zero(), FragmentItem::Group(own))]);
    alone
}

/// A block's backdrop resolved in a box of `size`, its border box or a
/// slice of it (SPEC §5.3), and where the resolved drawing's origin (the
/// start of its baseline) lies from the box's top-left corner; `None` for
/// one that draws nothing: each point's ratios of the box and lengths
/// resolved, `y` up from its foot, a circle's radius a ratio of the box's
/// shorter side and an ellipse's radii of its width and height (a negative
/// radius drawn as none, and a primitive reaching so far around the box
/// that the drawing would be more than `MAX_SIDE` across left out), drawn
/// as a drawing's primitives are.
pub fn resolve_backdrop(
    backdrop: &TextBackdrop,
    size: folio_component::Size,
) -> Option<(ResolvedDrawing, Point)> {
    let whole = folio_component::Rect::new(Point::zero(), size);
    resolve_placed(backdrop.items.iter().map(|item| (item, whole)), size)
}

/// Primitives, each placed in a box of its own (`y` down from the top of
/// the box of `size`, a page or a block's border box), as one drawing over
/// that box and where its origin lies from the box's top-left corner
/// ([`resolve_backdrop`]).
pub(in crate::layout) fn resolve_placed<'i>(
    items: impl Iterator<Item = (&'i BackdropItem, folio_component::Rect)>,
    size: folio_component::Size,
) -> Option<(ResolvedDrawing, Point)> {
    let (w, h) = (size.width.to_pt(), size.height.to_pt());
    // Every primitive within this much of the box on each side keeps the
    // drawing within `MAX_SIDE`, with room for strokes and arrow heads.
    let (mx, my) = (
        ((MAX_SIDE - w) / 2.0 - 100.0).max(0.0),
        ((MAX_SIDE - h) / 2.0 - 100.0).max(0.0),
    );
    let within = |kind: &DrawKind| {
        let (points, (rx, ry)) = match kind {
            DrawKind::Shape { points, radii, .. } => (points, (radii.0.get(), radii.1.get())),
            DrawKind::Path { points, .. } | DrawKind::Arrow { points } => (points, (0.0, 0.0)),
            _ => return true,
        };
        points.iter().all(|(x, y)| {
            let (x, y) = (x.get(), y.get());
            x - rx >= -mx && x + rx <= w + mx && y - ry >= -my && y + ry <= h + my
        })
    };
    let items: EcoVec<DrawItem> = items
        .filter_map(|(item, within_box)| {
            let kind = match &item.geometry {
                BoxGeometry::Grid => DrawKind::GridPaper {
                    // From the box's top-left corner.
                    points: EcoVec::from([
                        (
                            folio_component::Scalar::ZERO,
                            folio_component::Scalar::new(h),
                        ),
                        (
                            folio_component::Scalar::new(w),
                            folio_component::Scalar::ZERO,
                        ),
                    ]),
                    levels: item.levels.clone(),
                    fill: true,
                },
                geometry => placed_kind(geometry, within_box, size.height)?,
            };
            // Left out where it would make the drawing too large to draw
            // at all (the text stage warns of such primitives).
            if !within(&kind) {
                return None;
            }
            Some(DrawItem {
                kind,
                look: item.look.clone(),
                label: None,
                span: item.span,
                location: item.location,
                element: item.element.clone(),
                classes: item.classes.clone(),
                groups: EcoVec::new(),
                hidden: false,
                legend: None,
                states: EcoVec::new(),
                held_back: false,
                nth: None,
                on_top: false,
            })
        })
        .collect();
    if items.is_empty() {
        return None;
    }
    // A drawing of one point per unit, decoration of its element.
    let drawing = TextDrawing {
        unit: Abs::pt(1.0),
        width: None,
        height: None,
        fraction: None,
        aspect: folio_component::Scalar::new(1.0),
        items,
        alt: None,
        decorative: true,
        native: false,
        states: EcoVec::new(),
        start: None,
    };
    let (resolved, _) = resolve(&drawing, &mut |_| None);
    // The drawing's `(0, 0)` at the box's foot, on its left edge.
    let origin = Point::new(-resolved.offset.x, size.height - resolved.offset.y);
    Some((resolved, origin))
}

/// A primitive's geometry with its ratios and lengths of the box `of`
/// resolved, in points from the bottom left corner of a page or box
/// `height` tall whose top left corner `of` is placed from, `y` up; `None`
/// for a label or a group, which draw nothing of their own, and a block's
/// grid, which needs its levels.
pub(in crate::layout) fn placed_kind(
    geometry: &BoxGeometry<Abs>,
    of: folio_component::Rect,
    height: Abs,
) -> Option<DrawKind> {
    let (w, h) = (of.size.width.to_pt(), of.size.height.to_pt());
    let left = of.origin.x.to_pt();
    let foot = (height - of.origin.y - of.size.height).to_pt();
    let len = |l: &BoxLen<Abs>, side: f64| l.ratio.get() * side + l.length.to_pt();
    let point = |(x, y): &BoxPoint<Abs>| {
        (
            folio_component::Scalar::new(left + len(x, w)),
            folio_component::Scalar::new(foot + len(y, h)),
        )
    };
    let points = |ps: &EcoVec<BoxPoint<Abs>>| ps.iter().map(point).collect::<EcoVec<_>>();
    let zero = folio_component::Scalar::ZERO;
    Some(match geometry {
        BoxGeometry::Rect(a, b) => DrawKind::Shape {
            geometry: "rect".into(),
            points: EcoVec::from([point(a), point(b)]),
            radii: (zero, zero),
        },
        BoxGeometry::RoundedRect(a, b, r) => {
            let r = folio_component::Scalar::new(len(r, w.min(h)).max(0.0));
            DrawKind::Shape {
                geometry: "rounded-rect".into(),
                points: EcoVec::from([point(a), point(b)]),
                radii: (r, r),
            }
        }
        BoxGeometry::Circle(c, r) => {
            let r = folio_component::Scalar::new(len(r, w.min(h)).max(0.0));
            DrawKind::Shape {
                geometry: "circle".into(),
                points: EcoVec::from([point(c)]),
                radii: (r, r),
            }
        }
        BoxGeometry::Ellipse(c, rx, ry) => DrawKind::Shape {
            geometry: "ellipse".into(),
            points: EcoVec::from([point(c)]),
            radii: (
                folio_component::Scalar::new(len(rx, w).max(0.0)),
                folio_component::Scalar::new(len(ry, h).max(0.0)),
            ),
        },
        BoxGeometry::Polygon(ps) => DrawKind::Shape {
            geometry: "polygon".into(),
            points: points(ps),
            radii: (zero, zero),
        },
        BoxGeometry::Polyline(ps) => DrawKind::Shape {
            geometry: "polyline".into(),
            points: points(ps),
            radii: (zero, zero),
        },
        BoxGeometry::Path {
            points: ps,
            closed,
            smooth,
        } => DrawKind::Path {
            points: points(ps),
            closed: *closed,
            smooth: *smooth,
        },
        BoxGeometry::Arrow(ps) => DrawKind::Arrow { points: points(ps) },
        BoxGeometry::Label(_) | BoxGeometry::Grid | BoxGeometry::Group => return None,
    })
}

/// What a block's backdrop draws in a box of `size`, as
/// [`resolve_backdrop`] resolves it, from the box's top-left corner: what
/// layout draws behind the block, and the picture an Office writer places
/// where it cannot write the backdrop as shapes.
pub fn backdrop(
    backdrop: &TextBackdrop,
    size: folio_component::Size,
) -> Vec<(Point, FragmentItem)> {
    let Some((resolved, origin)) = resolve_backdrop(backdrop, size) else {
        return Vec::new();
    };
    let laid = lower_drawing(resolved);
    laid.items
        .into_iter()
        .map(|(at, item)| (origin + at, item))
        .collect()
}

/// What a block's own grid draws in its box, as [`backdrop`] draws it, with
/// its lines kept inside corners of `radii`.
pub fn background_grid(
    grid: &TextBackdrop,
    size: folio_component::Size,
    radii: folio_draw::Radii,
) -> Vec<(Point, FragmentItem)> {
    let mut items = backdrop(grid, size);
    keep_inside(&mut items, size, radii);
    items
}

/// The lines of a block's own grid as an Office writer draws them in a box
/// of `size`, or in the slices that make it: [`resolve_backdrop`]'s, kept
/// inside corners of `radii` and, for a slice, between the breaks at its
/// top and foot, measured from the box's top. `origin` is where the
/// resolved drawing's own lies from the box's top-left corner.
pub fn trim_grid(
    resolved: &mut ResolvedDrawing,
    origin: Point,
    size: folio_component::Size,
    radii: folio_draw::Radii,
    band: Option<(Abs, Abs)>,
) {
    let band = band.map(|(top, foot)| (top.to_pt(), foot.to_pt()));
    for item in resolved.items.make_mut() {
        let roles = item.roles.clone();
        for (mark, role) in item.marks.make_mut().iter_mut().zip(roles.iter()) {
            if matches!(role, MarkRole::Grid(_)) {
                mark.path = shortened(&mark.path, origin, size, radii, band);
            }
        }
    }
}

/// Shortens the lines of a block's grid, which run across and down its box
/// of `size`, to the box's outline where its corners are rounded.
fn keep_inside(
    items: &mut [(Point, FragmentItem)],
    size: folio_component::Size,
    radii: folio_draw::Radii,
) {
    if folio_draw::is_square(&radii) {
        return;
    }
    for (at, item) in items {
        if let FragmentItem::Shape { shape, .. } = item {
            shape.path = shortened(&shape.path, *at, size, radii, None);
        }
    }
}

/// A path of lines across and down a box of `size`, `at` from its top-left
/// corner, with each line shortened to the box's outline, its corners
/// rounded by `radii`, and to a `band` between two heights from its top.
fn shortened(
    path: &Path,
    at: Point,
    size: folio_component::Size,
    radii: folio_draw::Radii,
    band: Option<(f64, f64)>,
) -> Path {
    let (w, h) = (size.width.to_pt(), size.height.to_pt());
    // How far the outline lies in from a side, `along` that side from a
    // corner of radius `r`.
    let inset = |r: f64, along: f64| {
        let d = (r - along).clamp(0.0, r);
        r - libm::sqrt((r * r - d * d).max(0.0))
    };
    let [tl, tr, br, bl] = radii;
    let (dx, dy) = (at.x.to_pt(), at.y.to_pt());
    let (top, foot) = band.unwrap_or((f64::NEG_INFINITY, f64::INFINITY));
    let mut out = Path::new();
    for line in path.0.chunks(2) {
        let &[
            folio_component::PathItem::MoveTo(a),
            folio_component::PathItem::LineTo(b),
        ] = line
        else {
            continue;
        };
        let (ax, ay) = (a.x.to_pt() + dx, a.y.to_pt() + dy);
        let (bx, by) = (b.x.to_pt() + dx, b.y.to_pt() + dy);
        let (from, to) = if a.x == b.x {
            let above = inset(tl, ax).max(inset(tr, w - ax));
            let below = h - inset(bl, ax).max(inset(br, w - ax));
            let (lo, hi) = (
                ay.min(by).max(above).max(top),
                ay.max(by).min(below).min(foot),
            );
            ((ax, lo), (ax, hi))
        } else {
            if ay < top || ay > foot {
                continue;
            }
            let left = inset(tl, ay).max(inset(bl, h - ay));
            let right = w - inset(tr, ay).max(inset(br, h - ay));
            let (lo, hi) = (ax.min(bx).max(left), ax.max(bx).min(right));
            ((lo, ay), (hi, ay))
        };
        if from.0 < to.0 || from.1 < to.1 {
            let point = |(x, y): (f64, f64)| Point::new(Abs::pt(x - dx), Abs::pt(y - dy));
            out.move_to(point(from));
            out.line_to(point(to));
        }
    }
    out
}

/// What a slice of a block broken across pages draws of its backdrop with
/// `backdrop-break: slice` (SPEC §5.3): the backdrop fitted to `stacked`,
/// the box the block's slices make when set one above another, moved up by
/// `offset`, the height of the slices before this one, and cut at the
/// slice's breaks: at its top unless the block `starts` on it, and at its
/// foot, `height` below its top, unless the block `ends` on it. Nothing is
/// cut at the box's sides, so the first slice draws what lies above the
/// box and the last what lies below it. Positioned from the slice's
/// top-left corner.
pub fn backdrop_slice(
    backdrop: &TextBackdrop,
    stacked: folio_component::Size,
    offset: Abs,
    height: Abs,
    starts: bool,
    ends: bool,
) -> Vec<(Point, FragmentItem)> {
    let square = [0.0; 4];
    grid_slice(backdrop, stacked, offset, height, (starts, ends), square)
}

/// What a slice draws of a block's own grid, as [`backdrop_slice`] draws its
/// part of a backdrop, with its lines kept inside the corners of `radii` of
/// the box the slices make.
pub fn grid_slice(
    backdrop: &TextBackdrop,
    stacked: folio_component::Size,
    offset: Abs,
    height: Abs,
    (starts, ends): (bool, bool),
    radii: folio_draw::Radii,
) -> Vec<(Point, FragmentItem)> {
    // A stack too tall to draw as one drawing with room around its box
    // draws each slice whole, as `clone` does.
    if stacked.height.to_pt() > MAX_BACKDROP_STACK {
        return self::backdrop(backdrop, folio_component::Size::new(stacked.width, height));
    }
    let top = (!starts).then_some(0.0);
    let bottom = (!ends).then_some(height.to_pt());
    let mut out = Vec::new();
    for (at, item) in background_grid(backdrop, stacked, radii) {
        cut_item(Point::new(at.x, at.y - offset), item, top, bottom, &mut out);
    }
    out
}

/// A fragment cut at `height` below its top (SPEC §10.6): the live runtime
/// clips a live region's rendering to its box so. Nothing it keeps paints
/// below the line: a shape that crosses it is cut there, its stroke as the
/// outline it paints; a run of text is kept only where it reaches no lower
/// than the line, by `depth`, how far below its baseline its glyphs'
/// outlines reach; an image or an object only where its whole box does;
/// and each group kept is no taller than the part of it above the line,
/// nor are its baselines lower.
pub fn clip_below(fragment: &Fragment, height: Abs, depth: &dyn Fn(&GlyphRun) -> Abs) -> Fragment {
    let mut clipped = fragment.clone();
    clipped.items = clip_items(fragment, height.to_pt(), depth)
        .into_iter()
        .collect();
    clipped.size.height = clipped.size.height.min(height);
    clipped.first_baseline = clipped.first_baseline.min(height);
    clipped.last_baseline = clipped.last_baseline.min(height);
    clipped
}

/// The items of `fragment` that paint above `bottom`, from its top.
fn clip_items(
    fragment: &Fragment,
    bottom: f64,
    depth: &dyn Fn(&GlyphRun) -> Abs,
) -> Vec<(Point, FragmentItem)> {
    let mut out = Vec::new();
    for (at, item) in fragment.items.iter().cloned() {
        let y = at.y.to_pt();
        match item {
            FragmentItem::Group(group) => {
                let inner = clip_items(&group, bottom - y, depth);
                if !inner.is_empty() {
                    let mut kept = group;
                    kept.items = inner.into_iter().collect();
                    let height = kept.size.height.min(Abs::pt((bottom - y).max(0.0)));
                    kept.size.height = height;
                    kept.first_baseline = kept.first_baseline.min(height);
                    kept.last_baseline = kept.last_baseline.min(height);
                    out.push((at, FragmentItem::Group(kept)));
                }
            }
            FragmentItem::Shape { .. } => cut_item(at, item, None, Some(bottom), &mut out),
            FragmentItem::Text(_) | FragmentItem::Object(_) | FragmentItem::Image(_) => {
                // How far below its position the item paints.
                let depth = match &item {
                    FragmentItem::Text(run) => depth(run).to_pt(),
                    FragmentItem::Object(object) => object.size.height.to_pt(),
                    FragmentItem::Image(image) => image.size.height.to_pt(),
                    _ => f64::INFINITY,
                };
                if y + depth <= bottom {
                    out.push((at, item));
                }
            }
            // A kind of item to come is left out, as its extent is not
            // known here.
            _ => {}
        }
    }
    out
}

/// `item` at `at`, cut to the band between `top` and `bottom` (either
/// open), each from the top of the box, into `out`: a shape that crosses a
/// line cut there, its stroke as the outline it paints; one that lies
/// outside left out; one inside kept as it is.
fn cut_item(
    at: Point,
    item: FragmentItem,
    top: Option<f64>,
    bottom: Option<f64>,
    out: &mut Vec<(Point, FragmentItem)>,
) {
    let (top, bottom) = (
        top.map(|t| t - at.y.to_pt()),
        bottom.map(|b| b - at.y.to_pt()),
    );
    match item {
        FragmentItem::Shape {
            ref shape, source, ..
        } => {
            let path = to_bez(&shape.path);
            // How far beyond its path a shape paints: its stroke, with
            // room for a miter.
            let reach = shape.stroke.as_ref().map_or(0.0, |s| {
                // A square cap on a slanted line reaches √2 of its half.
                s.thickness.to_pt() / 2.0 * s.miter_limit.get().max(std::f64::consts::SQRT_2)
            });
            let bounds = kurbo_bounds(&path);
            let (y0, y1) = (bounds.y0 - reach, bounds.y1 + reach);
            let above = top.is_some_and(|t| y1 <= t);
            let below = bottom.is_some_and(|b| y0 >= b);
            if above || below {
                return;
            }
            let inside = top.is_none_or(|t| y0 >= t) && bottom.is_none_or(|b| y1 <= b);
            if inside {
                out.push((at, item));
                return;
            }
            if let Some(fill) = &shape.fill {
                let cut = folio_draw::clip_band(&path, top, bottom);
                if !cut.elements().is_empty() {
                    let shape = Shape {
                        path: from_bez(&cut),
                        fill: Some(fill.clone()),
                        fill_rule: shape.fill_rule,
                        stroke: None,
                    };
                    out.push((at, FragmentItem::shape(shape, source)));
                }
            }
            if let Some(stroke) = &shape.stroke {
                let dash: Vec<f64> = stroke
                    .dash
                    .iter()
                    .flat_map(|d| d.array.iter().map(|a| a.to_pt()))
                    .collect();
                let phase = stroke.dash.as_ref().map_or(0.0, |d| d.phase.to_pt());
                // A stroke of no width, which PDF draws as the thinnest
                // line a device shows, is cut as a hairline of 0.1pt.
                let outline = folio_draw::stroke_outline(
                    &path,
                    stroke.thickness.to_pt().max(0.1),
                    match stroke.cap {
                        LineCap::Butt => folio_draw::Cap::Butt,
                        LineCap::Round => folio_draw::Cap::Round,
                        LineCap::Square => folio_draw::Cap::Square,
                    },
                    match stroke.join {
                        LineJoin::Miter => folio_draw::Join::Miter,
                        LineJoin::Round => folio_draw::Join::Round,
                        LineJoin::Bevel => folio_draw::Join::Bevel,
                    },
                    stroke.miter_limit.get(),
                    (&dash, phase),
                );
                let cut = folio_draw::clip_band(&outline, top, bottom);
                if !cut.elements().is_empty() {
                    let shape = Shape {
                        path: from_bez(&cut),
                        fill: Some(stroke.paint.clone()),
                        fill_rule: FillRule::NonZero,
                        stroke: None,
                    };
                    out.push((at, FragmentItem::shape(shape, source)));
                }
            }
        }
        FragmentItem::Group(group) => {
            // A group's items, each cut as itself, from the group's corner.
            let mut inner = Vec::new();
            for (pos, child) in group.items.iter().cloned() {
                cut_item(pos, child, top, bottom, &mut inner);
            }
            if !inner.is_empty() {
                let mut kept = group.clone();
                kept.items = inner.into_iter().collect();
                out.push((at, FragmentItem::Group(kept)));
            }
        }
        // A backdrop draws shapes alone; anything else is kept where its
        // corner falls within the band.
        other => {
            if top.is_none_or(|t| t <= 0.0) && bottom.is_none_or(|b| b >= 0.0) {
                out.push((at, other));
            }
        }
    }
}

/// A fragment's path as `folio-draw`'s.
fn to_bez(path: &Path) -> BezPath {
    let p = |q: Point| folio_draw::Point::new(q.x.to_pt(), q.y.to_pt());
    let mut out = BezPath::new();
    for item in path.0.iter() {
        match *item {
            folio_component::PathItem::MoveTo(a) => out.move_to(p(a)),
            folio_component::PathItem::LineTo(a) => out.line_to(p(a)),
            folio_component::PathItem::CubicTo(a, b, c) => out.curve_to(p(a), p(b), p(c)),
            folio_component::PathItem::ClosePath => out.close_path(),
        }
    }
    out
}

/// `folio-draw`'s path as a fragment's, its quadratic curves as cubic ones.
pub(in crate::layout) fn from_bez(path: &BezPath) -> Path {
    let at = |p: folio_draw::Point| Point::new(Abs::pt(p.x), Abs::pt(p.y));
    let mut out = Path::new();
    let mut last = folio_draw::Point::ZERO;
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                out.move_to(at(p));
                last = p;
            }
            PathEl::LineTo(p) => {
                out.line_to(at(p));
                last = p;
            }
            PathEl::QuadTo(c, p) => {
                let c1 = last + (c - last) * (2.0 / 3.0);
                let c2 = p + (c - p) * (2.0 / 3.0);
                out.cubic_to(at(c1), at(c2), at(p));
                last = p;
            }
            PathEl::CurveTo(a, b, p) => {
                out.cubic_to(at(a), at(b), at(p));
                last = p;
            }
            PathEl::ClosePath => out.close_path(),
        }
    }
    out
}

/// The paragraphs of the labels of a build's drawings, by index, and of the
/// boxes that stand for missing images: they are set on lines of their own,
/// so the lines the `lines` query breaks them into at the body's width are
/// not reported.
pub(in crate::layout) fn label_paragraphs(text: &Text) -> HashSet<usize> {
    let objects = || text.paragraphs.iter().flat_map(|p| &p.objects);
    objects()
        .filter_map(|o| o.drawing.as_deref())
        .flat_map(|d| std::iter::once(d).chain(d.states.iter().map(|s| &**s)))
        .flat_map(drawing_labels)
        .chain(objects().filter_map(|o| Some(o.placeholder.as_ref()?.paragraph)))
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

/// A label set, waiting for its place: its primitive, as an index into
/// the drawing's items, and the tick whose number it is, if it is one.
struct Pending {
    request: LabelRequest,
    alone: Alone,
    span: folio_syntax::Span,
    item: usize,
    tick: Option<usize>,
    paragraph: usize,
}

/// The largest side of a drawing, in points: a drawing larger than this
/// is drawn as nothing, with a warning, so that no geometry far off the
/// page reaches the writers.
const MAX_SIDE: f64 = 14_400.0;

/// The tallest stack of a block's slices, in points, to which `slice`
/// fits its backdrop (SPEC §5.3): one taller draws each slice whole, as
/// `clone` does, as a drawing with room around its box would be too large.
pub const MAX_BACKDROP_STACK: f64 = MAX_SIDE - 800.0;

/// Lays a drawing out: what it draws from the start of its baseline, which
/// is its bottom edge, and the warnings about it, such as a label no
/// position left free. `label` sets a paragraph of the build on its own
/// lines. What it draws is the lowering of the drawing resolved
/// ([`resolve`]), which it keeps.
fn lay_out(
    drawing: &TextDrawing,
    label: &mut dyn FnMut(usize) -> Option<Alone>,
) -> (LaidImage, Vec<Diagnostic>) {
    if drawing.states.is_empty() {
        let (resolved, problems) = resolve(drawing, label);
        return (lower_drawing(resolved), problems);
    }
    // The state of an animation (SPEC §10.3): in the box of the union of
    // its states' boxes, each laid out on the same units, so that a slide
    // keeps one layout whichever state it shows.
    let states = on_shared_units(drawing);
    // A state's box, on the page in the drawing's geometry; `None` for
    // one that draws nothing.
    let rect = |resolved: &ResolvedDrawing| {
        if resolved.size == folio_component::Size::zero() && resolved.items.is_empty() {
            return None;
        }
        let x0 = -resolved.offset.x.to_pt();
        let y1 = -resolved.offset.y.to_pt();
        Some(folio_draw::Rect::new(
            x0,
            y1 - resolved.size.height.to_pt(),
            x0 + resolved.size.width.to_pt(),
            y1,
        ))
    };
    let mut union: Option<folio_draw::Rect> = None;
    let mut own = None;
    for (i, state) in states.iter().enumerate() {
        let (resolved, _) = resolve(state, label);
        let Some(r) = rect(&resolved) else {
            continue;
        };
        union = Some(union.map_or(r, |u| u.union(r)));
        if i == 0 {
            own = union;
        }
    }
    // The box every state is drawn in, for the writers that show each.
    let mut shared = union;
    // The shown state's own box is in the union, which it is laid out in
    // again; where the union is its box, as it is.
    if union == own {
        union = None;
    }
    let mut problems = Vec::new();
    // States that reach so far apart that one box of them all would be
    // too large to draw keep boxes of their own.
    if union.is_some_and(|u| u.width() > MAX_SIDE || u.height() > MAX_SIDE) {
        union = None;
        shared = None;
        let span = drawing
            .items
            .first()
            .map_or(folio_syntax::Span::detached(), |i| i.span);
        problems.push(Diagnostic::warning(
            span,
            eco_format!(
                "the states of this animation together would be more than {}pt across, so \
                 each keeps a box of its own",
                MAX_SIDE
            ),
        ));
    }
    let (resolved, mut own) = resolve_in(&states[0], label, union, &HashMap::new());
    problems.append(&mut own);
    let mut laid = lower_drawing(resolved);
    // Each other state in the same box, the state at `from` first.
    if shared.is_some() {
        laid.states = states[1..]
            .iter()
            .map(|state| Arc::new(resolve_in(state, label, shared, &HashMap::new()).0))
            .collect();
    }
    (laid, problems)
}

/// A label of a drawing set anew: its size and what it draws from the
/// top-left corner of its box.
pub(crate) type ChangedLabel = (folio_component::Size, EcoVec<(Point, FragmentItem)>);

/// A frame of a continuous animation's drawing (SPEC §10.3): `drawing`, as
/// the text stage collected its final state, with each primitive as
/// `change` makes it, drawn in the units of the final state's layout
/// `resolved` and with its labels as that layout set them, but for those
/// `labels` gives anew by their paragraphs, so that only what changes
/// moves. A dynamic element's drawing is drawn for a view so too (SPEC
/// §10.5). What it draws is placed from
/// the start of the final state's baseline, so that the drawing's own
/// origin stays where it is on the page, whatever the frame's extent.
pub(crate) fn redraw(
    drawing: &TextDrawing,
    resolved: &ResolvedDrawing,
    change: &mut dyn FnMut(&mut DrawItem),
    labels: &HashMap<usize, ChangedLabel>,
) -> EcoVec<(Point, FragmentItem)> {
    lowered(resolve_again(drawing, resolved, change, labels))
}

/// A drawing whose primitives `looks` gives, by index, are painted in other
/// looks, those of a change of state (SPEC §10.5), each label on the side it
/// was laid out on, so that nothing moves: what it draws, from the start of
/// its baseline.
pub(crate) fn relook(
    drawing: &TextDrawing,
    resolved: &ResolvedDrawing,
    looks: &HashMap<usize, Look>,
) -> EcoVec<(Point, FragmentItem)> {
    let mut i = 0;
    let mut change = |item: &mut DrawItem| {
        if let Some(look) = looks.get(&i) {
            item.look = look.clone();
        }
        i += 1;
    };
    lowered(resolve_changed(
        drawing,
        resolved,
        &mut change,
        &HashMap::new(),
        true,
    ))
}

fn lowered((moved, shift): (ResolvedDrawing, Point)) -> EcoVec<(Point, FragmentItem)> {
    lower_drawing(moved)
        .items
        .into_iter()
        .map(|(at, item)| (at + shift, item))
        .collect()
}

/// [`redraw`]'s drawing before it is lowered, with where its origin, the
/// start of its baseline, stands from the one `resolved` has.
pub(crate) fn resolve_again(
    drawing: &TextDrawing,
    resolved: &ResolvedDrawing,
    change: &mut dyn FnMut(&mut DrawItem),
    labels: &HashMap<usize, ChangedLabel>,
) -> (ResolvedDrawing, Point) {
    // The labels of a drawing that follows a dynamic element's states keep
    // the sides they were laid out on, so that they stay in its box and do
    // not jump as what is shown changes.
    resolve_changed(drawing, resolved, change, labels, drawing.follows_states())
}

/// [`resolve_again`], each label on the side it was laid out on where
/// `keep_sides`.
fn resolve_changed(
    drawing: &TextDrawing,
    resolved: &ResolvedDrawing,
    change: &mut dyn FnMut(&mut DrawItem),
    labels: &HashMap<usize, ChangedLabel>,
    keep_sides: bool,
) -> (ResolvedDrawing, Point) {
    let (ux, uy) = (resolved.unit[0].get(), resolved.unit[1].get());
    let mut frame = TextDrawing {
        states: EcoVec::new(),
        ..drawing.clone()
    };
    if ux > 0.0 && uy > 0.0 {
        frame.unit = Abs::pt(ux);
        frame.aspect = folio_component::Scalar::new(uy / ux);
        frame.width = None;
        frame.height = None;
        frame.fraction = None;
    }
    for item in frame.items.make_mut() {
        change(item);
    }
    let set: HashMap<usize, Alone> = resolved
        .labels
        .iter()
        .map(|label| {
            let (size, items) = match labels.get(&label.paragraph) {
                Some((size, items)) => (*size, items.clone()),
                None => (label.size, label.items.clone()),
            };
            let alone = Alone {
                size,
                baseline: Abs::zero(),
                last_baseline: Abs::zero(),
                items,
            };
            (label.paragraph, alone)
        })
        .collect();
    let mut label = |index: usize| set.get(&index).cloned();
    let sides: HashMap<usize, Side> = if keep_sides {
        let labels = resolved.labels.iter();
        labels.map(|l| (l.paragraph, l.side)).collect()
    } else {
        HashMap::new()
    };
    let (moved, _) = resolve_in(&frame, &mut label, None, &sides);
    let shift = Point::new(
        resolved.offset.x - moved.offset.x,
        resolved.offset.y - moved.offset.y,
    );
    (moved, shift)
}

/// The shown state of an animation, `drawing`, then its other states,
/// each without states of its own and on the same units: where `width` or
/// `height` scales a drawing, the units that scale the union of the
/// states' geometry so, as one drawing of them all would be, so that each
/// state is drawn at the same scale.
fn on_shared_units(drawing: &TextDrawing) -> Vec<TextDrawing> {
    let bare = |d: &TextDrawing| TextDrawing {
        states: EcoVec::new(),
        start: None,
        ..d.clone()
    };
    let mut states: Vec<TextDrawing> = std::iter::once(bare(drawing))
        .chain(drawing.states.iter().map(|d| bare(d)))
        .collect();
    if drawing.width.is_none() && drawing.height.is_none() {
        return states;
    }
    let all = TextDrawing {
        items: states
            .iter()
            .flat_map(|d| d.items.iter().cloned())
            .collect(),
        ..bare(drawing)
    };
    let shared = frame(&all);
    for state in &mut states {
        state.unit = Abs::pt(shared.unit_x);
        state.aspect = folio_component::Scalar::new(if shared.unit_x > 0.0 {
            shared.unit_y / shared.unit_x
        } else {
            1.0
        });
        state.width = None;
        state.height = None;
    }
    states
}

/// What a resolved drawing draws, from the top-left corner of its box: its
/// fragments as the targets that draw fragments place them, for a writer
/// that needs its picture without the page it stands on, such as the
/// fallback of Office shapes (SPEC §9.4).
pub fn drawing_items(resolved: &ResolvedDrawing) -> Vec<(Point, FragmentItem)> {
    let shift = Point::new(Abs::zero(), resolved.size.height);
    lower_drawing(resolved.clone())
        .items
        .into_iter()
        .map(|(at, item)| (at + shift, item))
        .collect()
}

/// What a sampled state of an animation draws, as [`LaidImage::items`]
/// does, with the primitives written at `left_out` left out with their
/// labels: those a step leaves out of the final state (SPEC §10.3).
pub(in crate::layout) fn state_items(
    state: &ResolvedDrawing,
    left_out: &HashSet<folio_syntax::Span>,
) -> EcoVec<(Point, FragmentItem)> {
    if left_out.is_empty() {
        return lower_drawing(state.clone()).items;
    }
    let mut state = state.clone();
    for item in state.items.make_mut() {
        if left_out.contains(&item.provenance.span) {
            item.hidden = true;
        }
    }
    let items = state.items.clone();
    state.labels = state
        .labels
        .iter()
        .filter(|label| items.get(label.item).is_none_or(|item| !item.hidden))
        .cloned()
        .collect();
    lower_drawing(state).items
}

/// The sources of the primitives a resolved drawing shows.
pub(in crate::layout) fn shown_spans(
    drawing: &ResolvedDrawing,
    out: &mut HashSet<folio_syntax::Span>,
) {
    out.extend(
        drawing
            .items
            .iter()
            .filter(|item| !item.hidden)
            .map(|item| item.provenance.span),
    );
}

/// A drawing's fragments, from the drawing resolved: each visible
/// primitive's marks in order, then its labels, drawn above the baseline.
pub(in crate::layout) fn lower_drawing(resolved: ResolvedDrawing) -> LaidImage {
    let mut items: EcoVec<(Point, FragmentItem)> = EcoVec::new();
    for item in resolved.items.iter().filter(|i| !i.hidden) {
        for shape in &item.marks {
            items.push((
                Point::zero(),
                FragmentItem::shape(shape.clone(), source_ref(item.provenance.span)),
            ));
        }
    }
    for label in &resolved.labels {
        if resolved
            .items
            .get(label.item)
            .is_some_and(|item| item.hidden)
        {
            continue;
        }
        for (at, item) in &label.items {
            items.push((label.origin + *at, item.clone()));
        }
    }
    let metrics = ObjectMetrics {
        width: resolved.size.width,
        ascent: resolved.size.height,
        descent: Abs::zero(),
        shift: Abs::zero(),
        binds: false,
        after: None,
        place: None,
    };
    LaidImage {
        metrics,
        items,
        placeholder: None,
        drawing: Some(Arc::new(resolved)),
        states: EcoVec::new(),
        fit: None,
    }
}

/// A primitive as [`draw_item`] works it out, on the page before the
/// drawing's box is known.
struct Worked {
    kind: Kind,
    style: ResolvedStyle,
    /// Its marks, each with whether labels avoid it and what it draws.
    marks: Vec<(Mark, bool, MarkRole)>,
}

/// What a primitive is, with its geometry on the page.
enum Kind {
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
struct MarkedTick {
    at: folio_draw::Point,
    value: folio_component::Scalar,
    minor: bool,
    length: f64,
    stroke: Option<ResolvedStroke>,
}

/// A shape's geometry on the page.
enum PageGeometry {
    Rect(folio_draw::Point, folio_draw::Point),
    Circle(folio_draw::Point, f64),
    Ellipse(folio_draw::Point, f64, f64),
    Polygon(Vec<folio_draw::Point>),
    Polyline(Vec<folio_draw::Point>),
}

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
fn resolve_in(
    drawing: &TextDrawing,
    label: &mut dyn FnMut(usize) -> Option<Alone>,
    within: Option<folio_draw::Rect>,
    sides: &HashMap<usize, Side>,
) -> (ResolvedDrawing, Vec<Diagnostic>) {
    let frame = frame(drawing);
    let mut worked: Vec<Option<Worked>> = Vec::with_capacity(drawing.items.len());
    let mut labels: Vec<Pending> = Vec::new();
    let mut problems: Vec<Diagnostic> = Vec::new();
    for (index, item) in drawing.items.iter().enumerate() {
        // A legend's primitives are set in its block, once the rest of
        // the drawing is known (SPEC §9.3).
        if item.legend.is_some() {
            worked.push(None);
            continue;
        }
        worked.push(Some(draw_item(
            item,
            index,
            &frame,
            &mut labels,
            &mut problems,
            label,
        )));
    }
    // What is held back for another state of a dynamic element (SPEC §10.5)
    // is out of the way of what is shown, as a hidden primitive is.
    let away = |item: &DrawItem| item.hidden || item.held_back;
    // Labels avoid the drawing's lines (not its fills or hatching) and
    // each other (SPEC §9.3); a hidden primitive keeps its place, so its
    // marks count for the drawing's size but not as obstacles (§6.3).
    let marks_of = |worked: &[Option<Worked>], hidden: bool| {
        drawing
            .items
            .iter()
            .zip(worked)
            .filter(move |(item, _)| away(item) == hidden)
            .filter_map(|(_, w)| w.as_ref())
            .flat_map(|w| w.marks.iter())
            .cloned()
            .collect::<Vec<_>>()
    };
    let mut obstacles: Vec<(folio_draw::Point, folio_draw::Point, f64)> = marks_of(&worked, false)
        .iter()
        .filter(|(_, avoid, _)| *avoid)
        .flat_map(|(mark, _, _)| mark.obstacles())
        .collect();
    // Legends stand in a corner of the box the drawing's axes enclose,
    // clear of the axes and their ticks, where it has axes along the
    // edges of one and the legend fits in it; else of the area the
    // drawing's marks cover (SPEC §9.3, D-1138-2). The labels placed after
    // them avoid them.
    let marks_area = marks_of(&worked, false)
        .iter()
        .filter_map(|(mark, _, _)| mark.bounds())
        .reduce(|a, b| a.union(b))
        .unwrap_or(folio_draw::Rect::ZERO);
    let area = Areas {
        axes: axes_box(drawing, &worked),
        marks: marks_area,
    };
    let legends = legends(drawing, area, &obstacles, &mut worked, label);
    // What the shown legends stand over: lines, filled symbols, such as a
    // series' points, and other legends. Text may stand on other fills.
    let mut coverable = obstacles.clone();
    for (mark, avoid, role) in marks_of(&worked, false) {
        let filled = avoid && role == MarkRole::Symbol && mark.obstacles().is_empty();
        if filled && let Some(b) = mark.bounds() {
            let corners = [(b.x0, b.y0), (b.x1, b.y0), (b.x1, b.y1), (b.x0, b.y1)]
                .map(|(x, y)| folio_draw::Point::new(x, y));
            for k in 0..4 {
                coverable.push((corners[k], corners[(k + 1) % 4], 0.0));
            }
        }
    }
    let mut under_legends: f64 = 0.0;
    let mut around_legends: Vec<(folio_draw::Point, folio_draw::Point, f64)> = Vec::new();
    for legend in &legends {
        let r = legend.rect;
        let shown = !legend.legend.hidden;
        if shown {
            under_legends += folio_draw::crossings(r, &coverable);
        }
        let first = around_legends.len();
        let corners = [
            folio_draw::Point::new(r.x0, r.y0),
            folio_draw::Point::new(r.x1, r.y0),
            folio_draw::Point::new(r.x1, r.y1),
            folio_draw::Point::new(r.x0, r.y1),
        ];
        for k in 0..4 {
            around_legends.push((corners[k], corners[(k + 1) % 4], 0.0));
        }
        around_legends.push((corners[0], corners[2], 0.0));
        around_legends.push((corners[1], corners[3], 0.0));
        if shown {
            coverable.extend_from_slice(&around_legends[first..]);
        }
    }
    let under_legends = folio_component::Scalar::new(under_legends);
    obstacles.extend_from_slice(&around_legends);
    let worked: Vec<Worked> = worked
        .into_iter()
        .map(|w| w.expect("every primitive worked out"))
        .collect();
    let visible = || {
        drawing
            .items
            .iter()
            .zip(&worked)
            .filter(|(item, _)| !away(item))
            .flat_map(|(_, w)| w.marks.iter())
    };
    // The labels of what is shown avoid its lines and each other. Those
    // held back are placed state by state, each avoiding what its state
    // shows; a label of several states keeps the place of the first.
    let mut place: Vec<Option<folio_draw::Placed>> = vec![None; labels.len()];
    if !sides.is_empty() {
        // A drawing drawn again: each label on the side it had.
        for (l, place) in labels.iter().zip(&mut place) {
            let mut request = l.request.clone();
            if let Some(side) = sides.get(&l.paragraph) {
                request.sides = vec![*side];
            }
            *place = folio_draw::place_labels(&[request], &[]).pop();
        }
    }
    let mut states: Vec<Option<&EcoString>> = vec![None];
    for item in drawing.items.iter().filter(|item| item.held_back) {
        for state in &item.states {
            if !states.contains(&Some(state)) {
                states.push(Some(state));
            }
        }
    }
    for state in states {
        let shows = |item: &DrawItem| match state {
            None => !item.held_back,
            Some(state) => item.states.is_empty() || item.states.contains(state),
        };
        let mine: Vec<usize> = (0..labels.len())
            .filter(|&i| shows(&drawing.items[labels[i].item]))
            .collect();
        if mine.iter().all(|&i| place[i].is_some()) {
            continue;
        }
        let lines: Vec<_> = match state {
            None => Vec::new(),
            Some(_) => drawing
                .items
                .iter()
                .zip(&worked)
                .filter(|(item, _)| !item.hidden && shows(item))
                .flat_map(|(_, w)| w.marks.iter())
                .filter(|(_, avoid, _)| *avoid)
                .flat_map(|(mark, _, _)| mark.obstacles())
                .chain(around_legends.iter().copied())
                .collect(),
        };
        let obstacles = if state.is_none() { &obstacles } else { &lines };
        // Those placed already first, where they stand.
        let (fixed, new): (Vec<usize>, Vec<usize>) =
            mine.into_iter().partition(|&i| place[i].is_some());
        let requests: Vec<LabelRequest> = fixed
            .iter()
            .chain(&new)
            .map(|&i| {
                let mut request = labels[i].request.clone();
                if let Some(placed) = place[i] {
                    request.sides = vec![placed.side];
                }
                request
            })
            .collect();
        let placed = folio_draw::place_labels(&requests, obstacles);
        for (i, placed) in new.into_iter().zip(placed.into_iter().skip(fixed.len())) {
            place[i] = Some(placed);
        }
    }
    // One held back in no state by name stands on the side it prefers.
    let placed: Vec<folio_draw::Placed> = labels
        .iter()
        .zip(place)
        .flat_map(|(l, place)| {
            place.or_else(|| folio_draw::place_labels(std::slice::from_ref(&l.request), &[]).pop())
        })
        .collect();
    let mut bounds: Option<folio_draw::Rect> = None;
    let mut grow = |r: folio_draw::Rect| bounds = Some(bounds.map_or(r, |b| b.union(r)));
    for legend in &legends {
        grow(legend.rect);
        for (mark, _, _) in &legend.frame.marks {
            if let Some(r) = mark.bounds() {
                grow(r);
            }
        }
        for text in &legend.texts {
            grow(text.rect);
        }
    }
    let hidden = drawing
        .items
        .iter()
        .zip(&worked)
        .filter(|(item, _)| away(item))
        .flat_map(|(_, w)| w.marks.iter());
    for (mark, _, _) in visible().chain(hidden) {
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
    if let Some(within) = within {
        grow(within);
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
        let empty = ResolvedDrawing {
            under_legends: folio_component::Scalar::new(0.0),
            size: folio_component::Size::zero(),
            offset: Point::zero(),
            unit: [
                folio_component::Scalar::new(frame.unit_x),
                folio_component::Scalar::new(frame.unit_y),
            ],
            items: EcoVec::new(),
            labels: EcoVec::new(),
            alt: drawing.alt.clone(),
            decorative: drawing.decorative,
        };
        return (empty, problems);
    }
    let (dx, dy) = (-bounds.x0, -bounds.y1);
    let at = |p: folio_draw::Point| Point::new(Abs::pt(p.x + dx), Abs::pt(p.y + dy));
    let resolve_item = |w: Worked,
                        hidden: bool,
                        groups: EcoVec<Location>,
                        provenance: Provenance|
     -> ResolvedItem {
        let points = |ps: &[folio_draw::Point]| ps.iter().map(|p| at(*p)).collect();
        let kind = match w.kind {
            Kind::Shape(geometry) => ResolvedKind::Shape {
                geometry: match geometry {
                    PageGeometry::Rect(a, b) => ResolvedGeometry::Rect(at(a), at(b)),
                    PageGeometry::Circle(c, r) => ResolvedGeometry::Circle(at(c), Abs::pt(r)),
                    PageGeometry::Ellipse(c, rx, ry) => {
                        ResolvedGeometry::Ellipse(at(c), Abs::pt(rx), Abs::pt(ry))
                    }
                    PageGeometry::Polygon(ps) => ResolvedGeometry::Polygon(points(&ps)),
                    PageGeometry::Polyline(ps) => ResolvedGeometry::Polyline(points(&ps)),
                },
            },
            Kind::Path {
                points: ps,
                closed,
                smooth,
            } => ResolvedKind::Path {
                points: points(&ps),
                closed,
                smooth,
            },
            Kind::Arrow(ps) => ResolvedKind::Arrow {
                points: points(&ps),
            },
            Kind::Label(p) => ResolvedKind::Label { at: at(p) },
            Kind::GridPaper(from, to) => ResolvedKind::GridPaper {
                from: at(from),
                to: at(to),
            },
            Kind::Axis { from, to, ticks } => ResolvedKind::Axis {
                from: at(from),
                to: at(to),
                ticks: ticks
                    .into_iter()
                    .map(|tick| ResolvedTick {
                        at: at(tick.at),
                        value: tick.value,
                        minor: tick.minor,
                        length: Abs::pt(tick.length),
                        stroke: tick.stroke,
                        label: None,
                    })
                    .collect(),
            },
        };
        let (marks, roles) = if hidden {
            (EcoVec::new(), EcoVec::new())
        } else {
            w.marks
                .iter()
                .filter_map(|(mark, _, role)| Some((lower(mark, dx, dy)?, *role)))
                .unzip()
        };
        ResolvedItem {
            kind,
            style: w.style,
            marks,
            roles,
            label: None,
            groups,
            provenance,
            hidden,
        }
    };
    // A legend's frame stands before its first primitive, so that it is
    // drawn below its entries; `index` maps each primitive of the drawing
    // to its place among the resolved items.
    let mut frames: Vec<Option<(usize, Worked, Arc<DrawLegend>)>> = Vec::new();
    let mut texts: Vec<LegendText> = Vec::new();
    for legend in legends {
        // A legend whose group draws no line or fill has no frame.
        if !legend.frame.marks.is_empty() {
            frames.push(Some((legend.first, legend.frame, legend.legend)));
        }
        texts.extend(legend.texts);
    }
    let mut items: Vec<ResolvedItem> = Vec::with_capacity(drawing.items.len() + frames.len());
    let mut index = Vec::with_capacity(drawing.items.len());
    for (i, (item, w)) in drawing.items.iter().zip(worked).enumerate() {
        for slot in frames.iter_mut() {
            if slot.as_ref().is_some_and(|(first, _, _)| *first == i)
                && let Some((_, frame, legend)) = slot.take()
            {
                items.push(resolve_item(
                    frame,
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
        items.push(resolve_item(
            w,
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
    let mut resolved_labels = EcoVec::new();
    for (n, (pending, place)) in labels.into_iter().zip(&placed).enumerate() {
        let owner = &mut items[index[pending.item]];
        match (pending.tick, &mut owner.kind) {
            (Some(t), ResolvedKind::Axis { ticks, .. }) => {
                if let Some(tick) = ticks.make_mut().get_mut(t) {
                    tick.label = Some(n);
                }
            }
            _ => owner.label = Some(n),
        }
        resolved_labels.push(ResolvedLabel {
            item: index[pending.item],
            paragraph: pending.paragraph,
            origin: Point::new(Abs::pt(place.rect.x0 + dx), Abs::pt(place.rect.y0 + dy)),
            size: folio_component::Size::new(pending.alone.size.width, pending.alone.size.height),
            side: place.side,
            free: place.free,
            items: pending.alone.items,
        });
    }
    // A legend's texts stand where its block sets them.
    for text in texts {
        let n = resolved_labels.len();
        items[index[text.item]].label = Some(n);
        resolved_labels.push(ResolvedLabel {
            item: index[text.item],
            paragraph: text.paragraph,
            origin: Point::new(Abs::pt(text.rect.x0 + dx), Abs::pt(text.rect.y0 + dy)),
            size: folio_component::Size::new(text.alone.size.width, text.alone.size.height),
            side: Side::Center,
            free: true,
            items: text.alone.items,
        });
    }
    let resolved = ResolvedDrawing {
        under_legends,
        size: folio_component::Size::new(Abs::pt(bounds.width()), Abs::pt(bounds.height())),
        offset: Point::new(Abs::pt(dx), Abs::pt(dy)),
        unit: [
            folio_component::Scalar::new(frame.unit_x),
            folio_component::Scalar::new(frame.unit_y),
        ],
        items: items.into_iter().collect(),
        labels: resolved_labels,
        alt: drawing.alt.clone(),
        decorative: drawing.decorative,
    };
    (resolved, problems)
}

/// A legend laid out (SPEC §9.3): its block on the page, its frame, the
/// texts of its entries, and the first of its primitives, before which
/// its frame is drawn.
struct LaidLegend {
    legend: Arc<DrawLegend>,
    rect: folio_draw::Rect,
    frame: Worked,
    texts: Vec<LegendText>,
    first: usize,
}

/// Where a drawing's legends may stand ([`legends`]).
#[derive(Copy, Clone)]
struct Areas {
    /// The box its axes enclose, inside them ([`axes_box`]), where a
    /// legend that fits stands.
    axes: Option<folio_draw::Rect>,
    /// The area its marks cover, where any other stands.
    marks: folio_draw::Rect,
}

/// The box a drawing's shown axes enclose, from their ends, less the reach
/// of their ticks inside it and [`LEGEND_GAP`], where a legend stands
/// clear of the axes, their ticks and their numbers (D-1138-2); `None`
/// where the drawing has no axes, where an axis does not lie along an
/// edge of the box they span (axes that cross inside it, or two panels'),
/// or where the box has no room inside.
fn axes_box(drawing: &TextDrawing, worked: &[Option<Worked>]) -> Option<folio_draw::Rect> {
    let mut lines: Vec<(folio_draw::Point, folio_draw::Point)> = Vec::new();
    let mut bounds: Option<folio_draw::Rect> = None;
    let mut reach: f64 = 0.0;
    for (item, w) in drawing.items.iter().zip(worked) {
        let Some(Worked {
            kind: Kind::Axis { from, to, ticks },
            ..
        }) = w
        else {
            continue;
        };
        if item.hidden {
            continue;
        }
        let line = folio_draw::Rect::from_points(*from, *to);
        bounds = Some(bounds.map_or(line, |b| b.union(line)));
        lines.push((*from, *to));
        for tick in ticks {
            reach = reach.max(tick.length);
        }
    }
    let b = bounds?;
    // Each axis along an edge of the box: across it on its top or foot,
    // or up it at its left or right.
    let near = |a: f64, b: f64| (a - b).abs() < 0.5;
    let on_edge = |(p, q): &(folio_draw::Point, folio_draw::Point)| {
        (near(p.y, q.y) && (near(p.y, b.y0) || near(p.y, b.y1)))
            || (near(p.x, q.x) && (near(p.x, b.x0) || near(p.x, b.x1)))
    };
    if !lines.iter().all(on_edge) {
        return None;
    }
    let inset = reach + LEGEND_GAP;
    (b.width() > 2.0 * inset && b.height() > 2.0 * inset)
        .then(|| folio_draw::Rect::new(b.x0 + inset, b.y0 + inset, b.x1 - inset, b.y1 - inset))
}

/// The text of a legend's entry, set where the legend's block puts it.
struct LegendText {
    item: usize,
    paragraph: usize,
    rect: folio_draw::Rect,
    alone: Alone,
}

/// How wide a legend's sample is, in points.
const SAMPLE_WIDTH: f64 = 16.0;

/// The least height of a legend's row, in points.
const ROW_HEIGHT: f64 = 8.0;

/// The space between a legend's sample and its text, and between its rows.
const LEGEND_GAP: f64 = 4.0;

/// Lays out the legends of a drawing (SPEC §9.3): each a block of its
/// entries, one per row, a sample of each primitive's look beside its
/// text, inside the group's padding and framed by its line and fill, in
/// the corner of `area` that `legend-position` names (the box the
/// drawing's axes enclose where it fits there, else the area the
/// drawing's other marks cover), or for `auto` the one whose block holds the
/// least length of `obstacles` (top right, top left, bottom right, bottom
/// left on a tie). Each primitive's work goes in `worked`.
fn legends(
    drawing: &TextDrawing,
    areas: Areas,
    obstacles: &[(folio_draw::Point, folio_draw::Point, f64)],
    worked: &mut [Option<Worked>],
    label: &mut dyn FnMut(usize) -> Option<Alone>,
) -> Vec<LaidLegend> {
    // The legends in the order of their first primitives, each with its
    // entries' primitives in order.
    let mut found: Vec<(Arc<DrawLegend>, Vec<Vec<usize>>)> = Vec::new();
    for (index, item) in drawing.items.iter().enumerate() {
        let Some(slot) = &item.legend else {
            continue;
        };
        let at = match found.iter().position(|(l, _)| Arc::ptr_eq(l, &slot.legend)) {
            Some(at) => at,
            None => {
                found.push((slot.legend.clone(), Vec::new()));
                found.len() - 1
            }
        };
        let entries = &mut found[at].1;
        if entries.len() <= slot.entry {
            entries.resize(slot.entry + 1, Vec::new());
        }
        entries[slot.entry].push(index);
    }
    let unit = Frame::uniform(1.0);
    let mut laid = Vec::new();
    // Each legend placed is an obstacle to the next.
    let mut obstacles = obstacles.to_vec();
    for (legend, entries) in found {
        let entries: Vec<Vec<usize>> = entries.into_iter().filter(|e| !e.is_empty()).collect();
        // Each entry's text and its samples.
        let mut rows = Vec::new();
        for entry in &entries {
            let mut texts = Vec::new();
            let mut samples = Vec::new();
            for &index in entry {
                let item = &drawing.items[index];
                // A text a variant hides keeps its place, as a hidden
                // primitive does (SPEC §6.3), but is not drawn.
                if let Some(l) = &item.label
                    && let Some(alone) = label(l.paragraph)
                {
                    texts.push((index, l.paragraph, alone, item.hidden));
                }
                if !matches!(item.kind, DrawKind::Label { .. }) {
                    samples.push(index);
                }
            }
            let width: f64 = texts
                .iter()
                .map(|(_, _, a, _)| a.size.width.to_pt())
                .sum::<f64>()
                + LEGEND_GAP * texts.len().saturating_sub(1) as f64;
            let height = texts
                .iter()
                .map(|(_, _, a, _)| a.size.height.to_pt())
                .fold(ROW_HEIGHT, f64::max);
            rows.push((texts, samples, width, height));
        }
        let pad = &legend.padding;
        let samples = rows.iter().any(|(_, s, _, _)| !s.is_empty());
        let lead = if samples {
            SAMPLE_WIDTH + LEGEND_GAP
        } else {
            0.0
        };
        let inner_w = lead + rows.iter().map(|r| r.2).fold(0.0, f64::max);
        let inner_h = rows.iter().map(|r| r.3).sum::<f64>()
            + LEGEND_GAP * rows.len().saturating_sub(1) as f64;
        let w = pad.left.to_pt() + inner_w + pad.right.to_pt();
        let h = pad.top.to_pt() + inner_h + pad.bottom.to_pt();
        // Inside the axes where it fits there, else in a corner of the
        // marks' area, as a legend larger than the axes' box would stand
        // over an axis.
        let axes = areas.axes.filter(|a| w <= a.width() && h <= a.height());
        let area = axes.unwrap_or(areas.marks);
        let corner = |c: LegendCorner| {
            let (x, y) = match c {
                LegendCorner::TopLeft => (area.x0, area.y0),
                LegendCorner::TopRight => (area.x1 - w, area.y0),
                LegendCorner::BottomLeft => (area.x0, area.y1 - h),
                LegendCorner::BottomRight => (area.x1 - w, area.y1 - h),
            };
            folio_draw::Rect::new(x, y, x + w, y + h)
        };
        let rect = match legend.position {
            Some(c) => corner(c),
            None => [
                LegendCorner::TopRight,
                LegendCorner::TopLeft,
                LegendCorner::BottomRight,
                LegendCorner::BottomLeft,
            ]
            .into_iter()
            .map(corner)
            .enumerate()
            .map(|(order, r)| (folio_draw::crossings(r, &obstacles), order, r))
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|(_, _, r)| r)
            .expect("four corners"),
        };
        // The frame: a rectangle of the group's look, its provenance the
        // group's.
        let mut no_labels = Vec::new();
        let mut no_problems = Vec::new();
        let synthetic = |kind: DrawKind, look: Look, of: &DrawItem| DrawItem {
            kind,
            look,
            label: None,
            span: of.span,
            location: of.location,
            element: of.element.clone(),
            classes: of.classes.clone(),
            groups: of.groups.clone(),
            hidden: of.hidden,
            legend: None,
            states: of.states.clone(),
            held_back: of.held_back,
            nth: None,
            on_top: of.on_top,
        };
        let pt = |x: f64, y: f64| {
            (
                folio_component::Scalar::new(x),
                folio_component::Scalar::new(-y),
            )
        };
        let first = entries.iter().flatten().copied().min().unwrap_or(0);
        let frame_item = synthetic(
            DrawKind::Shape {
                geometry: "rect".into(),
                points: [pt(rect.x0, rect.y0), pt(rect.x1, rect.y1)]
                    .into_iter()
                    .collect(),
                radii: (folio_component::Scalar::ZERO, folio_component::Scalar::ZERO),
            },
            legend.frame.clone(),
            &drawing.items[first],
        );
        let frame = draw_item(
            &frame_item,
            first,
            &unit,
            &mut no_labels,
            &mut no_problems,
            &mut |_| None,
        );
        // The rows, top to bottom.
        let mut texts = Vec::new();
        let mut y = rect.y0 + pad.top.to_pt();
        let x = rect.x0 + pad.left.to_pt();
        for (row_texts, row_samples, _, height) in rows {
            let mid = y + height / 2.0;
            for index in row_samples {
                let item = &drawing.items[index];
                let (x0, x1) = (x, x + SAMPLE_WIDTH);
                let kind = match &item.kind {
                    // A shape is a swatch of its fill and line, and so is
                    // graph paper.
                    DrawKind::Shape { .. } | DrawKind::GridPaper { .. } => {
                        let half = (height * 0.35).min(4.0);
                        DrawKind::Shape {
                            geometry: "rect".into(),
                            points: [pt(x0, mid - half), pt(x1, mid + half)]
                                .into_iter()
                                .collect(),
                            radii: (folio_component::Scalar::ZERO, folio_component::Scalar::ZERO),
                        }
                    }
                    DrawKind::Arrow { .. } => DrawKind::Arrow {
                        points: [pt(x0, mid), pt(x1, mid)].into_iter().collect(),
                    },
                    // A line, or a point's symbol alone, across the sample.
                    _ => DrawKind::Path {
                        points: if item.look.stroke.is_none() {
                            [pt((x0 + x1) / 2.0, mid)].into_iter().collect()
                        } else {
                            [pt(x0, mid), pt(x1, mid)].into_iter().collect()
                        },
                        closed: false,
                        smooth: false,
                    },
                };
                let mut look = item.look.clone();
                // A line's symbol stands once, in its middle; a path with
                // no line keeps its one point's symbol; a shape's swatch
                // has none.
                let symbol = match &item.kind {
                    DrawKind::Shape { .. } | DrawKind::GridPaper { .. } => {
                        look.symbol = None;
                        None
                    }
                    _ if item.look.stroke.is_some() => look.symbol.take(),
                    _ => None,
                };
                let sample = synthetic(kind, look, item);
                let mut w = draw_item(
                    &sample,
                    index,
                    &unit,
                    &mut no_labels,
                    &mut no_problems,
                    &mut |_| None,
                );
                if let Some(kind) = symbol {
                    let mut look = item.look.clone();
                    look.symbol = Some(kind);
                    let line = line_of(&look);
                    let mut push = |role, mark, avoid| w.marks.push((mark, avoid, role));
                    symbols(
                        &[pt((x0 + x1) / 2.0, mid)],
                        &unit,
                        &look,
                        line.as_ref(),
                        &mut w.style,
                        &mut push,
                    );
                }
                worked[index] = Some(w);
            }
            let mut tx = x + lead;
            for (index, paragraph, alone, hidden) in row_texts {
                let (tw, th) = (alone.size.width.to_pt(), alone.size.height.to_pt());
                let top = mid - th / 2.0;
                let rect = folio_draw::Rect::new(tx, top, tx + tw, top + th);
                tx += tw + LEGEND_GAP;
                if worked[index].is_none() {
                    // A label primitive: its place is its text's middle.
                    worked[index] = Some(Worked {
                        kind: Kind::Label(rect.center()),
                        style: ResolvedStyle {
                            stroke: None,
                            fill: None,
                            hatch: None,
                            head: None,
                            tail: None,
                            symbol: None,
                        },
                        marks: Vec::new(),
                    });
                }
                if !hidden {
                    texts.push(LegendText {
                        item: index,
                        paragraph,
                        rect,
                        alone,
                    });
                }
            }
            y += height + LEGEND_GAP;
        }
        // A label primitive with no text, or one a variant hides, stands
        // at the legend's corner.
        for &index in entries.iter().flatten() {
            if worked[index].is_none() {
                worked[index] = Some(Worked {
                    kind: Kind::Label(folio_draw::Point::new(rect.x0, rect.y0)),
                    style: ResolvedStyle {
                        stroke: None,
                        fill: None,
                        hatch: None,
                        head: None,
                        tail: None,
                        symbol: None,
                    },
                    marks: Vec::new(),
                });
            }
        }
        let corners = [
            folio_draw::Point::new(rect.x0, rect.y0),
            folio_draw::Point::new(rect.x1, rect.y0),
            folio_draw::Point::new(rect.x1, rect.y1),
            folio_draw::Point::new(rect.x0, rect.y1),
        ];
        for k in 0..4 {
            obstacles.push((corners[k], corners[(k + 1) % 4], 0.0));
        }
        obstacles.push((corners[0], corners[2], 0.0));
        obstacles.push((corners[1], corners[3], 0.0));
        laid.push(LaidLegend {
            legend,
            rect,
            frame,
            texts,
            first,
        });
    }
    laid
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
    for item in drawing.items.iter().filter(|i| i.legend.is_none()) {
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
            | DrawKind::Axis { points, .. }
            | DrawKind::GridPaper { points, .. } => {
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
    for item in drawing.items.iter().filter(|i| i.legend.is_none()) {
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
            | DrawKind::Axis { points, .. }
            | DrawKind::GridPaper { points, .. } => {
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

/// The marks, style and geometry of a primitive, the `index`th of its
/// drawing, and its labels.
fn draw_item(
    item: &DrawItem,
    index: usize,
    frame: &Frame,
    labels: &mut Vec<Pending>,
    problems: &mut Vec<Diagnostic>,
    label: &mut dyn FnMut(usize) -> Option<Alone>,
) -> Worked {
    let look = &item.look;
    let line = line_of(look);
    let mut style = ResolvedStyle {
        stroke: stroke_of(look),
        fill: None,
        hatch: None,
        head: None,
        tail: None,
        symbol: None,
    };
    let to_points = |points: &[(folio_component::Scalar, folio_component::Scalar)]| {
        points
            .iter()
            .map(|(x, y)| folio_draw::Point::new(x.get(), y.get()))
            .collect::<Vec<_>>()
    };
    let on_page = |points: &[folio_draw::Point]| {
        points
            .iter()
            .map(|p| frame.point(p.x, p.y))
            .collect::<Vec<_>>()
    };
    let mut marks: Vec<(Mark, bool, MarkRole)> = Vec::new();
    let mut push = |role: MarkRole, mark: Mark, avoid: bool| marks.push((mark, avoid, role));
    // The outline the label is placed along, and its own anchor rule.
    let (outline, kind_side, default_at, kind): (BezPath, Option<Side>, f64, Kind) =
        match &item.kind {
            DrawKind::Shape {
                geometry,
                points,
                radii,
            } => {
                let pts = to_points(points);
                let geometry = match (geometry.as_str(), pts.as_slice()) {
                    ("rect", [a, b]) => Geometry::Rect(*a, *b),
                    ("rounded-rect", [a, b]) => Geometry::RoundedRect(*a, *b, radii.0.get()),
                    ("circle", [c]) => Geometry::Circle(*c, radii.0.get()),
                    ("ellipse", [c]) => Geometry::Ellipse(*c, radii.0.get(), radii.1.get()),
                    ("polygon", _) => Geometry::Polygon(pts),
                    _ => Geometry::Polyline(pts),
                };
                let page = match &geometry {
                    Geometry::Rect(a, b) => {
                        PageGeometry::Rect(frame.point(a.x, a.y), frame.point(b.x, b.y))
                    }
                    // Its corners: what draws it as a shape of its own takes
                    // the outline (`office_shapes`), which has them round.
                    Geometry::RoundedRect(a, b, _) => PageGeometry::Polygon(on_page(&[
                        *a,
                        folio_draw::Point::new(b.x, a.y),
                        *b,
                        folio_draw::Point::new(a.x, b.y),
                    ])),
                    Geometry::Circle(c, r) => {
                        PageGeometry::Circle(frame.point(c.x, c.y), r * frame.unit_x)
                    }
                    Geometry::Ellipse(c, rx, ry) => PageGeometry::Ellipse(
                        frame.point(c.x, c.y),
                        rx * frame.unit_x,
                        ry * frame.unit_y,
                    ),
                    Geometry::Polygon(ps) => PageGeometry::Polygon(on_page(ps)),
                    Geometry::Polyline(ps) | Geometry::Path { points: ps, .. } => {
                        PageGeometry::Polyline(on_page(ps))
                    }
                };
                let outline = geometry.outline(frame);
                let closed = geometry.is_closed();
                if closed && let Some(fill) = look.fill {
                    style.fill = Some(fill);
                    push(
                        MarkRole::Fill,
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
                    let width = width.to_pt().min(0.5);
                    match folio_draw::hatch(&outline, angle.get(), spacing.to_pt()) {
                        Some(lines) => {
                            style.hatch = Some(ResolvedHatch {
                                angle,
                                spacing,
                                color,
                                width: Abs::pt(width),
                            });
                            push(
                                MarkRole::Hatch,
                                Mark {
                                    path: lines,
                                    fill: None,
                                    line: Some(Line::solid(rgba(color), width)),
                                },
                                false,
                            )
                        }
                        None => problems.push(Diagnostic::warning(
                            item.span,
                            eco_format!(
                                "this hatching would take more than {} lines, so it is left \
                                 out; make its distance larger",
                                folio_draw::MAX_HATCH_LINES
                            ),
                        )),
                    }
                }
                stroke_with_heads(&outline, line.as_ref(), look, false, &mut style, &mut push);
                (outline, None, -1.0, Kind::Shape(page))
            }
            DrawKind::Path {
                points,
                closed,
                smooth,
            } => {
                let pts = to_points(points);
                let page = on_page(&pts);
                let outline = Geometry::Path {
                    points: pts,
                    closed: *closed,
                    smooth: *smooth,
                }
                .outline(frame);
                if *closed && let Some(fill) = look.fill {
                    style.fill = Some(fill);
                    push(
                        MarkRole::Fill,
                        Mark {
                            path: outline.clone(),
                            fill: Some(rgba(fill)),
                            line: None,
                        },
                        false,
                    );
                }
                stroke_with_heads(&outline, line.as_ref(), look, false, &mut style, &mut push);
                symbols(points, frame, look, line.as_ref(), &mut style, &mut push);
                let kind = Kind::Path {
                    points: page,
                    closed: *closed,
                    smooth: *smooth,
                };
                (outline, None, 1.0, kind)
            }
            DrawKind::Arrow { points } => {
                let pts = to_points(points);
                let page = on_page(&pts);
                let outline = Geometry::Polyline(pts).outline(frame);
                stroke_with_heads(&outline, line.as_ref(), look, true, &mut style, &mut push);
                symbols(points, frame, look, line.as_ref(), &mut style, &mut push);
                (outline, None, 1.0, Kind::Arrow(page))
            }
            DrawKind::Label { at } => {
                let point = frame.point(at.0.get(), at.1.get());
                let mut outline = BezPath::new();
                outline.move_to(point);
                (outline, Some(Side::Center), 0.0, Kind::Label(point))
            }
            DrawKind::Axis {
                points,
                range,
                ticks,
                minor,
                tick,
                reach,
                minor_tick,
            } => {
                let pts = to_points(points);
                let page = on_page(&pts);
                let outline = Geometry::Polyline(pts).outline(frame);
                stroke_with_heads(&outline, line.as_ref(), look, false, &mut style, &mut push);
                let ends: Vec<folio_draw::Point> = outline
                    .elements()
                    .iter()
                    .filter_map(|el| match el {
                        PathEl::MoveTo(p) | PathEl::LineTo(p) => Some(*p),
                        _ => None,
                    })
                    .collect();
                let mut marked = Vec::new();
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
                    let along = |value: f64| {
                        let t = if (hi - lo).abs() > 1e-12 {
                            (value - lo) / (hi - lo)
                        } else {
                            0.0
                        };
                        *a + d * t
                    };
                    // Each kind of tick has the line its part's style
                    // gives, solid (SPEC §9.1).
                    let tick_line = tick.as_deref().and_then(line_of);
                    let minor_line = minor_tick.as_deref().and_then(line_of);
                    let major = reach.to_pt();
                    let mut tick_path = BezPath::new();
                    for (t_index, (value, paragraph)) in ticks.iter().enumerate() {
                        let p = along(value.get());
                        marked.push(MarkedTick {
                            at: p,
                            value: *value,
                            minor: false,
                            length: major,
                            stroke: tick.as_deref().and_then(solid_stroke),
                        });
                        tick_path.move_to(p + normal * major);
                        tick_path.line_to(p - normal * major);
                        if let Some(paragraph) = paragraph
                            && let Some(alone) = label(*paragraph)
                        {
                            labels.push(Pending {
                                request: LabelRequest {
                                    anchor: folio_draw::Rect::from_points(p, p),
                                    size: Size::new(
                                        alone.size.width.to_pt(),
                                        alone.size.height.to_pt(),
                                    ),
                                    sides: vec![tick_side],
                                    gap: major.max(0.0) + 1.5,
                                },
                                alone,
                                span: item.span,
                                item: index,
                                tick: Some(t_index),
                                paragraph: *paragraph,
                            });
                        }
                    }
                    if let Some(line) = &tick_line {
                        push(
                            MarkRole::Ticks,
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
                    // Minor ticks, shorter and without numbers, where their
                    // part shows them.
                    if let Some(minor_look) = minor_tick.as_deref() {
                        let length = minor_look.tick_length.to_pt();
                        let mut minor_path = BezPath::new();
                        for value in minor {
                            let p = along(value.get());
                            marked.push(MarkedTick {
                                at: p,
                                value: *value,
                                minor: true,
                                length,
                                stroke: solid_stroke(minor_look),
                            });
                            minor_path.move_to(p + normal * length);
                            minor_path.line_to(p - normal * length);
                        }
                        if let Some(line) = &minor_line {
                            push(
                                MarkRole::Ticks,
                                Mark {
                                    path: minor_path,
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
                }
                let (from, to) = match page.as_slice() {
                    [from, .., to] => (*from, *to),
                    [only] => (*only, *only),
                    [] => (folio_draw::Point::ZERO, folio_draw::Point::ZERO),
                };
                let kind = Kind::Axis {
                    from,
                    to,
                    ticks: marked,
                };
                (outline, None, 1.0, kind)
            }
            DrawKind::GridPaper {
                points,
                levels,
                fill,
            } => {
                let pts = to_points(points);
                let (a, b) = match pts.as_slice() {
                    [a, .., b] => (*a, *b),
                    _ => (folio_draw::Point::ZERO, folio_draw::Point::ZERO),
                };
                let (from, to) = (frame.point(a.x, a.y), frame.point(b.x, b.y));
                let paper = folio_draw::GridPaper {
                    from,
                    to,
                    spacings: levels.iter().map(|l| l.spacing.to_pt()).collect(),
                    fill: *fill,
                };
                match paper.lines() {
                    Some(paths) => {
                        if !levels.is_empty() && paths.iter().all(|p| p.elements().is_empty()) {
                            problems.push(Diagnostic::warning(
                                item.span,
                                "this graph paper is smaller than one of its squares, so \
                                 nothing of it is drawn",
                            ));
                        }
                        for (i, (path, level)) in paths.into_iter().zip(levels).enumerate() {
                            if !path.elements().is_empty() {
                                push(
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
                    None => problems.push(Diagnostic::warning(
                        item.span,
                        eco_format!(
                            "this graph paper would take more than {} lines, so it is left out; \
                             make its squares larger",
                            folio_draw::MAX_GRID_LINES
                        ),
                    )),
                }
                // The paper's own `stroke` is what its levels take theirs from.
                style.stroke = None;
                let outline = Geometry::Rect(a, b).outline(frame);
                (outline, None, -1.0, Kind::GridPaper(from, to))
            }
        };
    // Labels keep clear of none of a primitive's lines where it says they
    // may stand on them, as on graph paper (`label-avoid`, SPEC §9.3).
    if !look.avoid {
        for (_, avoid, _) in &mut marks {
            *avoid = false;
        }
    }
    let worked = |marks| Worked { kind, style, marks };
    let Some(DrawLabel {
        paragraph,
        position,
        side,
        gap,
    }) = &item.label
    else {
        return worked(marks);
    };
    let Some(alone) = label(*paragraph) else {
        return worked(marks);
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
            (DrawKind::Shape { .. } | DrawKind::GridPaper { .. }, _) => Side::Center,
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
        item: index,
        tick: None,
        paragraph: *paragraph,
    });
    worked(marks)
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
    style: &mut ResolvedStyle,
    push: &mut dyn FnMut(MarkRole, Mark, bool),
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
    let resolved = |h: Option<Head>| {
        h.map(|h| ResolvedHead {
            kind: h.kind,
            size: Abs::pt(h.size),
        })
    };
    style.head = resolved(head(look.head, arrow));
    style.tail = resolved(head(look.tail, false));
    let (path, heads) = folio_draw::arrow_heads(
        outline,
        line,
        head(look.head, arrow),
        head(look.tail, false),
    );
    push(
        MarkRole::Line,
        Mark {
            path,
            fill: None,
            line: Some(line.clone()),
        },
        true,
    );
    // `arrow_heads` gives the head's mark, then the tail's, of those drawn.
    let ends = [
        head(look.head, arrow).map(|_| MarkRole::Head),
        head(look.tail, false).map(|_| MarkRole::Tail),
    ];
    for (mark, role) in heads.into_iter().zip(ends.into_iter().flatten()) {
        push(role, mark, true);
    }
}

/// The symbols at the points of a line.
fn symbols(
    points: &[(folio_component::Scalar, folio_component::Scalar)],
    frame: &Frame,
    look: &Look,
    line: Option<&Line>,
    style: &mut ResolvedStyle,
    push: &mut dyn FnMut(MarkRole, Mark, bool),
) {
    let Some(kind) = look.symbol else {
        return;
    };
    let color = line
        .map(|l| l.color)
        .or(look.fill.map(rgba))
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
        push(MarkRole::Symbol, mark, true);
    }
}

/// The line a look draws, if any.
fn line_of(look: &Look) -> Option<Line> {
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
            tick_length: Abs::pt(2.0),
            avoid: true,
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
            element: folio_component::QualifiedName::new("arrow").unwrap(),
            classes: EcoVec::from(["force".into()]),
            groups: EcoVec::new(),
            hidden: false,
            legend: None,
            states: EcoVec::new(),
            held_back: false,
            nth: None,
            on_top: false,
        }
    }

    #[test]
    fn an_arrow_resolves_to_a_line_with_a_stealth_head() {
        let drawing = TextDrawing {
            unit: Abs::pt(10.0),
            width: None,
            height: None,
            fraction: None,
            aspect: Scalar::new(1.0),
            items: EcoVec::from([item(DrawKind::Arrow {
                points: EcoVec::from([p(0.0, 0.0), p(3.0, 0.0)]),
            })]),
            alt: Some("a force".into()),
            decorative: false,
            native: false,
            states: EcoVec::new(),
            start: None,
        };
        let (resolved, problems) = resolve(&drawing, &mut |_| None);
        assert!(problems.is_empty());
        let item = &resolved.items[0];
        // The primitive, not its outline: two points, a line, a head.
        let ResolvedKind::Arrow { points } = &item.kind else {
            panic!("{:?}", item.kind);
        };
        assert_eq!(points.len(), 2);
        assert_eq!(item.style.head.map(|h| h.kind), Some(HeadKind::Stealth));
        assert_eq!(item.style.tail, None);
        assert_eq!(
            item.style.stroke.as_ref().map(|s| s.width),
            Some(Abs::pt(1.0))
        );
        // Its marks are what the fragments draw: the line and the head.
        assert_eq!(item.marks.len(), 2);
        assert_eq!(item.roles.as_slice(), [MarkRole::Line, MarkRole::Head]);
        let laid = lower_drawing(resolved.clone());
        assert_eq!(laid.items.len(), 2);
        assert_eq!(laid.metrics.width, resolved.size.width);
        // Its provenance names its element and classes.
        assert_eq!(item.provenance.element.to_string(), "arrow");
        assert_eq!(item.provenance.classes.as_slice(), ["force"]);
        assert_eq!(resolved.alt.as_deref(), Some("a force"));
        // Points are measured from the drawing's baseline, its bottom-left
        // corner: the arrow runs left to right across the box, which
        // reaches from `-height` to `0` down the page.
        assert!(points[0].x < points[1].x);
        assert!((points[0].y.to_pt() - points[1].y.to_pt()).abs() < 1e-9);
        let height = resolved.size.height.to_pt();
        for point in points {
            assert!(point.x.to_pt() >= 0.0 && point.x <= resolved.size.width);
            assert!(
                point.y.to_pt() <= 0.0 && point.y.to_pt() >= -height,
                "{point:?}"
            );
        }
    }

    #[test]
    fn a_hidden_primitive_keeps_its_place_and_draws_nothing() {
        let mut hidden = item(DrawKind::Shape {
            geometry: "circle".into(),
            points: EcoVec::from([p(5.0, 0.0)]),
            radii: p(1.0, 1.0),
        });
        hidden.hidden = true;
        let drawing = TextDrawing {
            unit: Abs::pt(10.0),
            width: None,
            height: None,
            fraction: None,
            aspect: Scalar::new(1.0),
            items: EcoVec::from([
                item(DrawKind::Path {
                    points: EcoVec::from([p(0.0, 0.0), p(1.0, 0.0)]),
                    closed: false,
                    smooth: false,
                }),
                hidden,
            ]),
            alt: None,
            decorative: false,
            native: false,
            states: EcoVec::new(),
            start: None,
        };
        let (resolved, _) = resolve(&drawing, &mut |_| None);
        assert!(resolved.items[1].hidden);
        assert!(resolved.items[1].marks.is_empty());
        let ResolvedKind::Shape {
            geometry: ResolvedGeometry::Circle(_, r),
        } = &resolved.items[1].kind
        else {
            panic!("{:?}", resolved.items[1].kind);
        };
        assert_eq!(*r, Abs::pt(10.0));
        // As wide as the circle's far edge, with half a line around.
        assert!(resolved.size.width.to_pt() > 60.0);
    }

    #[test]
    fn a_drawing_is_as_large_as_its_marks() {
        let drawing = TextDrawing {
            unit: Abs::pt(10.0),
            width: None,
            height: None,
            fraction: None,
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
            native: false,
            states: EcoVec::new(),
            start: None,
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
            fraction: None,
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
            native: false,
            states: EcoVec::new(),
            start: None,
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
            fraction: None,
            aspect: Scalar::new(0.5),
            items: EcoVec::from([item(DrawKind::Path {
                points: EcoVec::from([p(0.0, 0.0), p(4.0, 4.0)]),
                closed: false,
                smooth: false,
            })]),
            alt: None,
            decorative: false,
            native: false,
            states: EcoVec::new(),
            start: None,
        };
        let frame = frame(&drawing);
        assert!((frame.unit_x - 25.0).abs() < 1e-9);
        assert!((frame.unit_y - 12.5).abs() < 1e-9);
    }
}
