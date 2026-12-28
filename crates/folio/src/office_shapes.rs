//! A resolved drawing as the shapes of Office files (SPEC §9.4): the
//! primitives that `folio_ooxml::shapes` writes as a DrawingML group, made
//! from what layout resolved (`folio_core::layout::resolved`).
//!
//! A rectangle, circle or ellipse is a preset with its fill and line; any
//! other primitive is a custom geometry of the outlines layout drew for it,
//! its fill and line on one shape. Its head and tail are its line's ends,
//! with the outlines layout drew for them, which the writer draws as shapes
//! where Office's line ends do not match (`shapes::native_end`). Hatching,
//! symbols and an axis's ticks are shapes of their own after it. Each
//! primitive is named by its element and classes; the groups that hold
//! primitives nest as they do in the drawing.

use folio_component::{
    Abs, Color, FragmentItem, LineCap, LineJoin, Location, Paint, PathItem, Point, Shape, Stroke,
};
use folio_core::layout::resolved::{
    MarkRole, ResolvedDrawing, ResolvedGeometry, ResolvedItem, ResolvedKind, ResolvedLabel,
};
use folio_core::layout::{Grow, Place, Sides};
use folio_core::style::{ComputedStyle, Properties};
use folio_draw::{HeadKind, Side};
use folio_ooxml::content::EMU_PER_PT;
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::shapes::{
    self, Cap, Drawing, End, EndKind, Geometry, Group, Item, Join, Line, Path, Preset, Rgba,
    Segment,
};
use folio_ooxml::theme::Rgb;
use folio_syntax::Span;

/// The room Word and PowerPoint need beside a line `text` wide, which they
/// set a little wider than Folio does: a twentieth of it and two points.
pub(crate) fn line_wants(text: Abs) -> Abs {
    text * 0.05 + Abs::pt(2.0)
}

/// The room Word needs beside a line `text` wide with a formula, whose font
/// is wider than Folio's: a tenth of it and two points, above what the
/// formulas of the corpus take in Word (#1883).
pub(crate) fn formula_wants(text: Abs) -> Abs {
    text * 0.1 + Abs::pt(2.0)
}

/// Whether the last of the `columns` of a grid, as wide as `inside`, is as
/// wide as its content, so that its lines just fit.
pub(crate) fn ends_fitted(
    props: &Properties,
    style: &ComputedStyle,
    columns: usize,
    inside: Abs,
) -> bool {
    style
        .value(props, props.builtin("column-tracks"))
        .and_then(|v| folio_core::layout::parse_tracks(v, Abs::pt(11.0), inside))
        .and_then(|tracks| tracks.get(columns.checked_sub(1)?).copied())
        .is_none_or(|track| track.max == Grow::Auto)
}

/// The sides of a cell at `place` where a grid of `rows` by `columns` draws
/// a line of its own, by top, left, bottom and right: its outer `border`,
/// or the rule below its `header_rows`, where it is `ruled`. The cell's own
/// line there gives way to it (D-1926-1).
pub(crate) fn meets(
    border: &Sides<Option<Stroke>>,
    ruled: bool,
    header_rows: usize,
    (rows, columns): (usize, usize),
    place: &Place,
) -> [bool; 4] {
    let (bottom, right) = (place.row + place.rowspan, place.column + place.colspan);
    let ruled = |row: usize| ruled && header_rows > 0 && row == header_rows;
    [
        (place.row == 0 && border.top.is_some()) || ruled(place.row),
        place.column == 0 && border.left.is_some(),
        (bottom >= rows && border.bottom.is_some()) || ruled(bottom),
        right >= columns && border.right.is_some(),
    ]
}

/// The character spacing, in points, that makes the one space of a
/// horizontal space (`#h(18pt)`, SPEC §4.2) as wide as it is in text of
/// `size` points (D-1345-4): its width less that of the space character
/// `space` in its face. Negative for one narrower than a space, and `None`
/// for other text.
pub(crate) fn gap_spacing(
    segment: &folio_core::text::SegmentStyle,
    space: Option<char>,
    size: f64,
    faces: &folio_core::fonts::Fonts,
) -> Option<f64> {
    let gap = segment.gap?;
    let font = segment
        .face
        .and_then(|face| faces.faces().get(face)?.font());
    // A quarter of an em, as most faces have it, without a face to ask.
    let advance = font
        .and_then(|font| font.advance(space?).or_else(|| font.advance(' ')))
        .unwrap_or(0.25);
    Some(gap.to_pt() - advance * size)
}

/// Whether the part `range` of a paragraph's `text` is a horizontal space
/// that ends a line its author ended, which drops it (SPEC §4.2) unless it
/// is a no-break space.
pub(crate) fn dropped_gap(
    text: &str,
    range: std::ops::Range<usize>,
    segment: &folio_core::text::SegmentStyle,
) -> bool {
    segment.gap.is_some()
        // Past others after it, which it drops too.
        && text[range.end..].trim_start_matches(' ').starts_with('\u{2028}')
        && text[range].chars().all(|c| c == ' ')
}

/// What the conversion asks of its caller.
pub(crate) struct Names<'a> {
    /// The id of the provenance of a node and instance.
    pub id: &'a mut dyn FnMut(Span, Location) -> ProvenanceId,
    /// A label's text as runs and formulas, or `None` where it holds what
    /// the writer cannot write (an image), which makes the drawing its
    /// picture.
    pub label: &'a mut dyn FnMut(&ResolvedLabel) -> Option<Vec<shapes::Piece>>,
}

/// A resolved drawing as shapes, `size` points large: `origin` is where
/// the drawing's own origin, the start of its baseline, lies from the top-
/// left corner of that box (for a drawing in its own box, its height down;
/// for a backdrop, what `resolve_backdrop` gives).
pub(crate) fn drawing(
    resolved: &ResolvedDrawing,
    size: folio_component::Size,
    origin: Point,
    name: &str,
    provenance: ProvenanceId,
    names: &mut Names<'_>,
) -> Drawing {
    let at = |p: Point| -> shapes::Pt { (emu(p.x + origin.x), emu(p.y + origin.y)) };
    // The groups open, outermost first, each with what it holds so far.
    let mut stack: Vec<(Location, Group)> = Vec::new();
    let mut top: Vec<Item> = Vec::new();
    fn close(stack: &mut Vec<(Location, Group)>, top: &mut Vec<Item>) {
        // One whose primitives draw nothing, such as a series' line with
        // `stroke: none`, is no group to write.
        if let Some((_, group)) = stack.pop()
            && !group.items.is_empty()
        {
            match stack.last_mut() {
                Some((_, outer)) => outer.items.push(Item::Group(group)),
                None => top.push(Item::Group(group)),
            }
        }
    }
    for (index, item) in resolved.items.iter().enumerate() {
        if item.hidden {
            continue;
        }
        // Close the groups that do not hold it, open those that do.
        let common = stack
            .iter()
            .zip(item.groups.iter())
            .take_while(|((open, _), want)| open == *want)
            .count();
        while stack.len() > common {
            close(&mut stack, &mut top);
        }
        for location in &item.groups[common..] {
            stack.push((
                *location,
                Group {
                    name: "group".into(),
                    items: Vec::new(),
                    provenance: (names.id)(Span::detached(), *location),
                },
            ));
        }
        let made = item_shapes(resolved, index, &at, names);
        match stack.last_mut() {
            Some((_, group)) => group.items.extend(made),
            None => top.extend(made),
        }
    }
    while !stack.is_empty() {
        close(&mut stack, &mut top);
    }
    Drawing {
        width: emu(size.width),
        height: emu(size.height),
        name: name.into(),
        alt: resolved.alt.as_deref().unwrap_or_default().into(),
        items: top,
        provenance,
    }
}

/// A block's own grid (`background-grid`, SPEC §7.2) in a box of `size` with
/// corners of `radii`: a shape for each level, all of its lines one path.
/// For a slice of a block broken across pages, `size` is the box its slices
/// make and `slice` how far down it the slice starts and how tall it is:
/// the lines end at its breaks, from its own top.
pub(crate) fn background_grid(
    grid: &folio_core::text::TextBackdrop,
    size: folio_component::Size,
    radii: folio_draw::Radii,
    slice: Option<(Abs, Abs)>,
    provenance: ProvenanceId,
) -> Vec<Item> {
    let Some((mut resolved, origin)) = folio_core::layout::resolve_backdrop(grid, size) else {
        return Vec::new();
    };
    let band = slice.map(|(top, height)| (top, top + height));
    folio_core::layout::trim_grid(&mut resolved, origin, size, radii, band);
    let above = slice.map_or(Abs::zero(), |(top, _)| top);
    drawing(
        &resolved,
        size,
        Point::new(origin.x, origin.y - above),
        "",
        provenance,
        &mut Names {
            id: &mut |_, _| provenance,
            label: &mut |_| None,
        },
    )
    .items
}

/// The shapes and labels of the primitive at `index`, back to front, with
/// `at` where its points lie; none for a hidden one.
pub(crate) fn item_shapes(
    resolved: &ResolvedDrawing,
    index: usize,
    at: &dyn Fn(Point) -> shapes::Pt,
    names: &mut Names<'_>,
) -> Vec<Item> {
    let Some(item) = resolved.items.get(index).filter(|item| !item.hidden) else {
        return Vec::new();
    };
    let mut made = primitive(item, at, names);
    // Its label, a text box after it, or the shape's own text.
    for label in resolved.labels.iter().filter(|l| l.item == index) {
        let box_at = at(label.origin);
        let label_name = format!("{} label", shape_name(item));
        let provenance = (names.id)(item.provenance.span, item.provenance.location);
        let made_label = match (names.label)(label) {
            Some(pieces) => {
                let (baseline, pitch) = baselines(label, &pieces);
                let label = shapes::Label {
                    name: label_name,
                    at: box_at,
                    width: emu(label.size.width),
                    height: emu(label.size.height),
                    pieces,
                    wraps: false,
                    align: shapes::TextAlign::Start,
                    turns: 0,
                    baseline,
                    line: pitch,
                    stands: match label.side {
                        Side::Above | Side::AboveLeft | Side::AboveRight => shapes::Stands::Above,
                        Side::Below | Side::BelowLeft | Side::BelowRight => shapes::Stands::Below,
                        Side::Center | Side::Left | Side::Right => shapes::Stands::Beside,
                    },
                    provenance,
                };
                // A label in the middle of its rectangle, circle or
                // ellipse is the shape's own text, so a disc's number
                // is edited inside the disc (#1644): where the shape is
                // all the primitive draws, so that no hatching or
                // symbol after it covers the text.
                match made.as_mut_slice() {
                    [Item::Shape(shape)]
                        if shape.text.is_none()
                            && !label.has_math()
                            && centred_in(&label, &shape.geometry) =>
                    {
                        shape.text = Some(Box::new(label));
                        continue;
                    }
                    _ => Item::Label(label),
                }
            }
            None => Item::Unsupported {
                reason: "a label holding an image".into(),
                provenance,
            },
        };
        made.push(made_label);
    }
    made
}

/// Where the baseline of a label's first line stands in its box, that of
/// the box layout sets it in, as a fraction's numerator stands above it,
/// and how far apart the baselines of its lines are, where line breaks give
/// it several, all as far apart; 0 for what it does not have.
fn baselines(label: &ResolvedLabel, pieces: &[shapes::Piece]) -> (i64, i64) {
    /// The baselines of the runs of text among `items`, `top` down.
    fn runs(items: &[(Point, FragmentItem)], top: Abs, out: &mut Vec<Abs>) {
        for (at, item) in items {
            match item {
                FragmentItem::Text(_) => out.push(top + at.y),
                FragmentItem::Group(inner) => runs(&inner.items, top + at.y, out),
                _ => {}
            }
        }
    }
    let own = label.items.iter().find_map(|(at, item)| match item {
        FragmentItem::Group(own) => Some((at.y, own)),
        _ => None,
    });
    let Some((top, own)) = own else {
        return (0, 0);
    };
    let first = emu(top + own.first_baseline);
    let breaks = |piece: &shapes::Piece| match piece {
        shapes::Piece::Run { text, .. } => text.matches('\n').count(),
        shapes::Piece::Math { .. } => 0,
    };
    let breaks = pieces.iter().map(breaks).sum::<usize>();
    if breaks == 0 {
        return (first, 0);
    }
    let pitch = (own.last_baseline - own.first_baseline) / breaks as f64;
    let mut set = Vec::new();
    runs(&own.items, Abs::zero(), &mut set);
    // Each line between the first and the last stands where it would.
    let even = (1..breaks).all(|line| {
        let at = own.first_baseline + pitch * line as f64;
        set.iter().any(|run| (*run - at).to_pt().abs() < 0.1)
    });
    (first, if even { emu(pitch) } else { 0 })
}

/// Whether a label's box lies inside a preset's box with its middle at
/// the preset's, within a point.
fn centred_in(label: &shapes::Label, geometry: &Geometry) -> bool {
    let Geometry::Preset {
        at, width, height, ..
    } = geometry
    else {
        return false;
    };
    let near = |a: i64, b: i64| (a - b).abs() <= EMU_PER_PT;
    near(2 * label.at.0 + label.width, 2 * at.0 + width)
        && near(2 * label.at.1 + label.height, 2 * at.1 + height)
        && label.width <= *width
        && label.height <= *height
}

/// A primitive's name in the selection pane: its element and classes
/// (`arrow.force`).
pub(crate) fn shape_name(item: &ResolvedItem) -> String {
    let mut name = item.provenance.element.name.to_string();
    for class in &item.provenance.classes {
        name.push('.');
        name.push_str(class);
    }
    name
}

/// The shapes of one primitive, back to front.
fn primitive(
    item: &ResolvedItem,
    at: &dyn Fn(Point) -> shapes::Pt,
    names: &mut Names<'_>,
) -> Vec<Item> {
    let name = shape_name(item);
    let provenance = (names.id)(item.provenance.span, item.provenance.location);
    let marks = || item.marks.iter().zip(item.roles.iter().copied());
    let of = |role: MarkRole| marks().find(|(_, r)| *r == role).map(|(m, _)| m);
    let fill = of(MarkRole::Fill);
    let line_mark = of(MarkRole::Line);
    let line = line_mark
        .and_then(|m| m.stroke.as_ref())
        .map(|stroke| Line {
            color: rgba(&stroke.paint),
            width: emu(stroke.thickness),
            dash: stroke
                .dash
                .as_ref()
                .map(|d| d.array.iter().map(|a| emu(*a)).collect())
                .unwrap_or_default(),
            cap: cap(stroke.cap),
            join: match stroke.join {
                LineJoin::Miter => Join::Miter,
                LineJoin::Round => Join::Round,
                LineJoin::Bevel => Join::Bevel,
            },
            head: end(item, MarkRole::Head, at),
            tail: end(item, MarkRole::Tail, at),
        });
    let fill_color = fill.and_then(|m| m.fill.as_ref()).map(rgba);
    let mut out = Vec::new();
    // Its outline: a preset where it is one.
    let geometry = match &item.kind {
        ResolvedKind::Shape {
            geometry: ResolvedGeometry::Rect(a, b),
        } => Some(preset(Preset::Rect, *a, *b, at)),
        ResolvedKind::Shape {
            geometry: ResolvedGeometry::Circle(c, r),
        } => Some(preset(
            Preset::Ellipse,
            Point::new(c.x - *r, c.y - *r),
            Point::new(c.x + *r, c.y + *r),
            at,
        )),
        ResolvedKind::Shape {
            geometry: ResolvedGeometry::Ellipse(c, rx, ry),
        } => Some(preset(
            Preset::Ellipse,
            Point::new(c.x - *rx, c.y - *ry),
            Point::new(c.x + *rx, c.y + *ry),
            at,
        )),
        // Anything else: the outline layout drew, filled where it fills
        // and stroked where it has a line.
        _ => {
            let mut paths = Vec::new();
            match (fill, line_mark) {
                // A closed outline's fill and line are the same path.
                (Some(f), Some(l)) if f.path == l.path => {
                    paths.extend(path_of(&f.path, true, true, at));
                }
                (f, l) => {
                    if let Some(f) = f {
                        paths.extend(path_of(&f.path, true, false, at));
                    }
                    if let Some(l) = l {
                        paths.extend(path_of(&l.path, false, true, at));
                    }
                }
            }
            (!paths.is_empty()).then_some(Geometry::Custom(paths))
        }
    };
    if let Some(geometry) = geometry
        && (fill_color.is_some() || line.is_some())
    {
        out.push(Item::Shape(shapes::Shape {
            name: name.clone(),
            geometry,
            fill: fill_color,
            line,
            text: None,
            provenance,
        }));
    }
    // Hatching, symbols, ticks and the levels of graph paper, each a shape
    // of the marks it draws.
    for (mark, role) in marks() {
        let suffix = match role {
            MarkRole::Hatch => "hatching",
            MarkRole::Symbol => "symbol",
            MarkRole::Ticks => "ticks",
            MarkRole::Grid(level) => &format!("level {level}"),
            MarkRole::Fill | MarkRole::Line | MarkRole::Head | MarkRole::Tail => continue,
        };
        if let Some(mut shape) = mark_shape(mark, format!("{name} {suffix}"), provenance, at) {
            // Its dots are zero lengths that their round caps make.
            if let (MarkRole::Grid(_), Some(line), Some(stroke)) =
                (role, &mut shape.line, &mark.stroke)
            {
                line.cap = cap(stroke.cap);
            }
            out.push(Item::Shape(shape));
        }
    }
    out
}

/// The shape of a line's open ends, as the shapes writer names it.
fn cap(cap: LineCap) -> Cap {
    match cap {
        LineCap::Butt => Cap::Butt,
        LineCap::Round => Cap::Round,
        LineCap::Square => Cap::Square,
    }
}

/// A preset by two opposite corners.
fn preset(kind: Preset, a: Point, b: Point, at: &dyn Fn(Point) -> shapes::Pt) -> Geometry {
    let (a, b) = (at(a), at(b));
    let (x0, y0) = (a.0.min(b.0), a.1.min(b.1));
    Geometry::Preset {
        kind,
        at: (x0, y0),
        width: (a.0 - b.0).abs(),
        height: (a.1 - b.1).abs(),
    }
}

/// A head or tail of a primitive's line, with the outline layout drew.
fn end(item: &ResolvedItem, role: MarkRole, at: &dyn Fn(Point) -> shapes::Pt) -> Option<End> {
    let head = match role {
        MarkRole::Head => item.style.head?,
        _ => item.style.tail?,
    };
    let mark = item
        .marks
        .iter()
        .zip(item.roles.iter())
        .find(|(_, r)| **r == role)
        .map(|(m, _)| m)?;
    let filled = mark.fill.is_some();
    Some(End {
        kind: match head.kind {
            HeadKind::Stealth => EndKind::Stealth,
            HeadKind::Triangle => EndKind::Triangle,
            HeadKind::Open => EndKind::Open,
            HeadKind::Bar => EndKind::Bar,
            HeadKind::Dot => EndKind::Dot,
        },
        size: emu(head.size),
        drawn: path_of(&mark.path, filled, !filled, at),
    })
}

/// A mark as a shape of its own: its path with its fill and line.
pub(crate) fn mark_shape(
    mark: &Shape,
    name: String,
    provenance: ProvenanceId,
    at: &dyn Fn(Point) -> shapes::Pt,
) -> Option<shapes::Shape> {
    let fill = mark.fill.as_ref().map(rgba);
    let line = mark.stroke.as_ref().map(stroke_line);
    let paths = path_of(&mark.path, fill.is_some(), line.is_some(), at);
    if paths.is_empty() || (fill.is_none() && line.is_none()) {
        return None;
    }
    Some(shapes::Shape {
        name,
        geometry: Geometry::Custom(paths),
        fill,
        line,
        text: None,
        provenance,
    })
}

/// A fragment's path as one custom path of the writer, in EMU.
fn path_of(
    path: &folio_component::Path,
    filled: bool,
    stroked: bool,
    at: &dyn Fn(Point) -> shapes::Pt,
) -> Vec<Path> {
    let segments: Vec<Segment> = path
        .0
        .iter()
        .map(|item| match *item {
            PathItem::MoveTo(p) => Segment::Move(at(p)),
            PathItem::LineTo(p) => Segment::Line(at(p)),
            PathItem::CubicTo(a, b, c) => Segment::Cubic(at(a), at(b), at(c)),
            PathItem::ClosePath => Segment::Close,
        })
        .collect();
    match segments.first() {
        Some(Segment::Move(_)) => vec![Path {
            segments,
            filled,
            stroked,
        }],
        _ => Vec::new(),
    }
}

/// A stroke as a line of the shapes writer, with butt ends and mitred
/// corners, as Folio draws a border.
pub(crate) fn stroke_line(stroke: &Stroke) -> Line {
    Line {
        color: rgba(&stroke.paint),
        width: emu(stroke.thickness),
        dash: stroke
            .dash
            .as_ref()
            .map(|d| d.array.iter().map(|a| emu(*a)).collect())
            .unwrap_or_default(),
        cap: Cap::Butt,
        join: Join::Miter,
        head: None,
        tail: None,
    }
}

/// A paint as a colour of the shapes writer, with its alpha.
pub(crate) fn rgba(paint: &Paint) -> Rgba {
    let Paint::Solid(Color { r, g, b, a }) = *paint;
    Rgba {
        rgb: Rgb(r, g, b),
        alpha: a,
        slot: None,
    }
}

/// EMU of a length, rounded.
pub(crate) fn emu(length: Abs) -> i64 {
    emu_pt(length.to_pt())
}

/// EMU of a number of points, rounded.
pub(crate) fn emu_pt(points: f64) -> i64 {
    (points * EMU_PER_PT as f64).round() as i64
}

/// A drawing with `export-as: native` as shapes (SPEC §9.4), as layout
/// resolved it in its own box: its primitives by the provenance `ids`
/// gives each node and instance, else `id`, and its labels' text by
/// paragraph from `labels`. An error, for the export report, where the
/// shapes writer cannot express it.
pub(crate) fn native(
    resolved: &ResolvedDrawing,
    name: &str,
    id: ProvenanceId,
    ids: &std::collections::HashMap<(Span, Location), ProvenanceId>,
    labels: &std::collections::HashMap<usize, Option<Vec<shapes::Piece>>>,
) -> Result<Drawing, shapes::Fallback> {
    let size = resolved.size;
    let mut provenance =
        |span: Span, location: Location| ids.get(&(span, location)).copied().unwrap_or(id);
    let mut label = |label: &ResolvedLabel| labels.get(&label.paragraph).cloned().flatten();
    let drawing = drawing(
        resolved,
        size,
        Point::new(Abs::zero(), size.height),
        name,
        id,
        &mut Names {
            id: &mut provenance,
            label: &mut label,
        },
    );
    match shapes::coverage(&drawing) {
        Ok(()) => Ok(drawing),
        Err(uncovered) => Err(shapes::Fallback {
            element: name.to_owned(),
            uncovered,
        }),
    }
}

/// An image's picture in Word and PowerPoint (SPEC §7.2, #1633), for a
/// box `size` large ([`picture_clip`]).
pub(crate) struct OfficePicture {
    /// The picture's size: the box's, or the fitted image's where
    /// `contain` makes it smaller than its box.
    pub(crate) size: folio_component::Size,
    /// How it is cropped and its corners rounded.
    pub(crate) clip: Option<folio_ooxml::content::PictureClip>,
    /// Where a picture smaller than its box stands in it, from the box's
    /// top-left corner, as `object-position` places it.
    pub(crate) offset: Option<Point>,
}

/// An image's picture for a box `size` large (SPEC §7.2, #1633). A picture
/// `cover` crops, or `object-position` moves across a box it overflows,
/// keeps the box and cuts the image by `a:srcRect`; one smaller than its
/// box (`contain`) is the image at its fitted size, as an Office picture
/// holds no room around its image, with its offset in the box. Its corners
/// are kept as the stylesheet gives them, resolved for the frame the
/// picture is written at. No clip where the image fills its box as it is,
/// with square corners.
pub(crate) fn picture_clip(
    image: &folio_core::text::TextImage,
    size: folio_component::Size,
) -> OfficePicture {
    use folio_ooxml::content::{PictureClip, PictureRadius};
    let (view, view_size, _) = folio_core::layout::image_view(image, size);
    let inside = view_size.width <= size.width && view_size.height <= size.height;
    let (picture, crop, offset) = if view_size == size || view_size.width <= Abs::zero() {
        (size, [0; 4], None)
    } else if inside {
        (view_size, [0; 4], Some(view))
    } else {
        // What the box cuts off each side, in thousandths of a percent of
        // the image's side; negative where the image falls short of it.
        let part = |cut: Abs, side: Abs| -> i64 {
            if side <= Abs::zero() {
                return 0;
            }
            (cut.to_pt() / side.to_pt() * 100_000.0).round() as i64
        };
        let crop = [
            part(-view.x, view_size.width),
            part(-view.y, view_size.height),
            part(view.x + view_size.width - size.width, view_size.width),
            part(view.y + view_size.height - size.height, view_size.height),
        ];
        (size, crop, None)
    };
    let radii = folio_core::layout::image_radii(image).map(|r| PictureRadius {
        length: emu(r.length),
        share: (r.ratio.get() * 100_000.0).round() as i64,
    });
    let clip = PictureClip { crop, radii };
    OfficePicture {
        size: picture,
        clip: (crop != [0; 4] || !clip.is_square()).then_some(clip),
        offset,
    }
}

/// The face that text in a computed style is set in: the first family of
/// its `font` that the project has, in its weight and style.
pub(crate) fn text_font(
    props: &Properties,
    style: &ComputedStyle,
    fonts: &folio_core::fonts::Fonts,
) -> Option<folio_fonts::Font> {
    use folio_component::Value;
    use folio_fonts::{FontStyle, FontVariant};
    let value = |name: &str| style.value(props, props.builtin(name));
    let families: Vec<&str> = match value("font") {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|v| match v {
                Value::Str(s) => Some(s.as_str()),
                _ => None,
            })
            .collect(),
        Some(Value::Str(s)) => vec![s.as_str()],
        _ => Vec::new(),
    };
    let weight = match value("font-weight") {
        Some(Value::Int(n)) => u16::try_from((*n).clamp(1, 1000)).unwrap_or(400),
        Some(Value::Keyword(k)) if k.as_str() == "bold" => 700,
        _ => 400,
    };
    let italic = match value("font-style") {
        Some(Value::Keyword(k)) if k.as_str() == "italic" => FontStyle::Italic,
        Some(Value::Keyword(k)) if k.as_str() == "oblique" => FontStyle::Oblique,
        _ => FontStyle::Normal,
    };
    let variant = FontVariant {
        weight,
        style: italic,
        stretch: 1000,
    };
    let face = families
        .iter()
        .find_map(|family| fonts.select(family, variant))?;
    fonts.faces()[face].font()
}
