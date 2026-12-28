//! The backdrop of a page master on its pages (SPEC §7.1, D-1637-1): graphic
//! primitives at ratios and lengths of the page or of its body, drawn on
//! every page of the master as an artifact, behind all else the page shows
//! but its background, with their labels upright or turned by quarter
//! turns; and the boxes that `region:` reserves by name.
//!
//! A fragment holds no turned text: a turned label is drawn as the outlines
//! of its glyphs, which every target that draws fragments shows alike. It
//! is an artifact, which no reader takes for the document's text.

use ecow::{EcoString, EcoVec};
use folio_component::{
    Abs, Fragment, FragmentItem, GlyphRun, Path, PathItem, Point, Rect, Shape, Size,
};
use folio_syntax::Span;

use super::furniture::Furnisher;
use super::master::{BlockBox, PageMaster};
use super::math::{lower_drawing, placed_kind, resolve_placed, resolved::ResolvedDrawing};
use crate::fonts::Fonts;
use crate::span_map::source_ref;
use crate::style::Turn;
use crate::text::{DrawKind, TextPageBackdrop, TextPageBackdropItem};

/// A box of a page that its master's backdrop names (`region:`, SPEC §7.1),
/// for a package or a program that reads the laid-out pages.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct ReservedRegion {
    /// The name.
    pub name: EcoString,
    /// Its box, from the page's top left corner: the bounding box of the
    /// primitive's points and radii, its line's thickness left out, or a
    /// label's box, turned as the label is.
    pub rect: Rect,
}

/// A label of a backdrop placed on the page.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PageBackdropLabel {
    /// Its place among the backdrop's primitives.
    pub item: usize,
    /// Its box on the page, turned as it is: sideways, as wide as its text
    /// is tall.
    pub rect: Rect,
    /// How it is turned.
    pub turn: Turn,
    /// Its text in its box before it is turned, inside its padding and
    /// borders.
    text: Rect,
    /// Its box before it is turned, with its padding, borders and
    /// background, if it draws any.
    pub block: BlockBox,
    /// What it shows, in that box.
    items: Vec<(Point, FragmentItem)>,
}

/// A backdrop placed on a page of a master.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PlacedPageBackdrop {
    /// Its shapes as one drawing, with where the drawing's origin lies on
    /// the page; `None` for a backdrop of labels only.
    pub drawing: Option<(ResolvedDrawing, Point)>,
    /// Its labels, drawn over its shapes.
    pub labels: Vec<PageBackdropLabel>,
    /// The boxes it reserves, in the order they are written.
    pub regions: EcoVec<ReservedRegion>,
}

/// A primitive of a backdrop placed on the pages of a master, for a writer
/// that makes a shape of each (SPEC §11.2, §11.3).
#[derive(Debug, Clone, PartialEq)]
pub struct PageBackdropPiece {
    /// The primitive.
    pub item: TextPageBackdropItem,
    /// It alone, placed.
    pub placed: PlacedPageBackdrop,
    /// What it draws, in the page's coordinates.
    pub fragment: Fragment,
}

impl Furnisher<'_, '_> {
    /// The primitives of a backdrop that draw something, each placed alone on
    /// the pages of a master, back to front: its shapes, then its labels.
    pub(super) fn page_backdrop_pieces(
        &self,
        backdrop: &TextPageBackdrop,
        master: &PageMaster,
    ) -> Vec<PageBackdropPiece> {
        let of = |labels: bool| {
            backdrop
                .items
                .iter()
                .filter(move |item| item.label.is_some() == labels)
                .filter_map(|item| {
                    let alone = TextPageBackdrop {
                        items: EcoVec::from([item.clone()]),
                    };
                    let placed = self.place_page_backdrop(&alone, master);
                    let fragment = placed.fragment(master.size, self.fonts)?;
                    Some(PageBackdropPiece {
                        item: item.clone(),
                        placed,
                        fragment,
                    })
                })
        };
        of(false).chain(of(true)).collect()
    }

    /// Places the backdrop of a page master on its pages.
    pub(super) fn place_page_backdrop(
        &self,
        backdrop: &TextPageBackdrop,
        master: &PageMaster,
    ) -> PlacedPageBackdrop {
        let page = Rect::new(Point::zero(), master.size);
        let of = |body: bool| if body { master.body } else { page };
        let drawing = resolve_placed(
            backdrop
                .items
                .iter()
                .map(|item| (&item.item, of(item.body))),
            master.size,
        );
        let mut labels = Vec::new();
        let mut regions = EcoVec::new();
        for (index, item) in backdrop.items.iter().enumerate() {
            let rect = match &item.label {
                Some(label) => {
                    let Some(center) = label_center(&item.item.geometry, of(item.body)) else {
                        continue;
                    };
                    let placed = self.place_label(index, label, center, item.item.span);
                    let rect = placed.rect;
                    if label.set.is_some() {
                        labels.push(placed);
                    }
                    Some(rect)
                }
                None => placed_kind(&item.item.geometry, of(item.body), master.size.height)
                    .and_then(|kind| bounds(&kind, master.size.height)),
            };
            if let (Some(name), Some(rect)) = (&item.region, rect) {
                regions.push(ReservedRegion {
                    name: name.clone(),
                    rect,
                });
            }
        }
        PlacedPageBackdrop {
            drawing,
            labels,
            regions,
        }
    }

    /// A label set on one line in its box, with its padding, borders and
    /// background, the middle of the box at `center`.
    fn place_label(
        &self,
        item: usize,
        label: &crate::text::TextPageBackdropLabel,
        center: Point,
        span: Span,
    ) -> PageBackdropLabel {
        let mut block = BlockBox::of(&label.style, self.props, span, Abs::zero(), Abs::zero());
        let (set, height) = match &label.set {
            // As wide as it needs: a label does not break.
            Some(text) => self.set(text, Abs::pt(1e5)),
            None => (Vec::new(), Abs::zero()),
        };
        let (mut left, mut right) = (f64::INFINITY, f64::NEG_INFINITY);
        for (at, item) in &set {
            if let FragmentItem::Text(run) = item {
                left = left.min(at.x.to_pt());
                right = right.max((at.x + run.width()).to_pt());
            }
        }
        if left > right {
            (left, right) = (0.0, 0.0);
        }
        let width = Abs::pt(right - left);
        let side = |stroke: &Option<folio_component::Stroke>| {
            stroke.as_ref().map_or(Abs::zero(), |s| s.thickness)
        };
        let (start, top) = (
            block.padding.left + side(&block.border.left),
            block.padding.top + side(&block.border.top),
        );
        let size = Size::new(
            start + width + block.padding.right + side(&block.border.right),
            top + height + block.padding.bottom + side(&block.border.bottom),
        );
        block.width = size.width;
        let mut own = Fragment::new(size);
        super::page::decorate(&mut own, &block);
        let shift = Point::new(start - Abs::pt(left), top);
        for (at, item) in set {
            own.push(at + shift, item);
        }
        let turned = turned_size(size, label.turn);
        PageBackdropLabel {
            item,
            rect: Rect::new(
                Point::new(
                    center.x - turned.width / 2.0,
                    center.y - turned.height / 2.0,
                ),
                turned,
            ),
            turn: label.turn,
            text: Rect::new(Point::new(start, top), Size::new(width, height)),
            block,
            items: own.items.into_iter().collect(),
        }
    }
}

impl PlacedPageBackdrop {
    /// What the backdrop draws on a page of `size`, as an artifact in the
    /// page's coordinates; `None` for one that draws nothing.
    pub(super) fn fragment(&self, size: Size, fonts: &Fonts) -> Option<Fragment> {
        let mut group = Fragment::new(size);
        if let Some((resolved, origin)) = &self.drawing {
            for (at, item) in lower_drawing(resolved.clone()).items {
                group.push(*origin + at, item);
            }
        }
        for label in &self.labels {
            group.push_fragment(label.rect.origin, label.fragment(fonts));
        }
        group.artifact = true;
        (!group.items.is_empty()).then_some(group)
    }
}

impl PageBackdropLabel {
    /// The box of its text on the page, turned as it is, inside its padding
    /// and borders.
    pub fn text_box(&self) -> Rect {
        let size = turned_size(self.rect.size, self.turn);
        let Rect { origin, size: text } = self.text;
        let corner = turn_point(origin, size, self.turn);
        let other = origin + Point::new(text.width, text.height);
        let other = turn_point(other, size, self.turn);
        let at = Point::new(corner.x.min(other.x), corner.y.min(other.y));
        Rect::new(self.rect.origin + at, turned_size(text, self.turn))
    }

    /// How far below the top of its text's box, before it is turned, its
    /// baseline stands; `None` for one without text.
    pub fn baseline(&self) -> Option<Abs> {
        self.items.iter().find_map(|(at, item)| match item {
            FragmentItem::Text(_) => Some(at.y - self.text.origin.y),
            _ => None,
        })
    }

    /// Its background and borders on the page, turned as it is.
    pub fn decorations(&self) -> Vec<Shape> {
        let size = turned_size(self.rect.size, self.turn);
        self.items
            .iter()
            .filter_map(|(at, item)| match item {
                FragmentItem::Shape { shape, .. } => Some(Shape {
                    path: map(&shape.path, |p| {
                        self.rect.origin + turn_point(p + *at, size, self.turn)
                    }),
                    ..shape.clone()
                }),
                _ => None,
            })
            .collect()
    }

    /// Its text alone on the page, as it is drawn, in the page's
    /// coordinates.
    pub fn letters(&self, fonts: &Fonts) -> Fragment {
        let text = Self {
            items: self
                .items
                .iter()
                .filter(|(_, item)| matches!(item, FragmentItem::Text(_)))
                .cloned()
                .collect(),
            ..self.clone()
        };
        let mut out = Fragment::new(self.rect.size);
        out.push_fragment(self.rect.origin, text.fragment(fonts));
        out
    }

    /// What it draws in its box on the page.
    fn fragment(&self, fonts: &Fonts) -> Fragment {
        let mut out = Fragment::new(self.rect.size);
        if self.turn == Turn::None {
            for (at, item) in &self.items {
                out.push(*at, item.clone());
            }
            return out;
        }
        // The size of the box before it was turned.
        let size = turned_size(self.rect.size, self.turn);
        for (at, item) in &self.items {
            let (shape, source) = match item {
                FragmentItem::Shape { shape, source, .. } => (moved(shape, *at), *source),
                FragmentItem::Text(run) => match outlines(run, *at, fonts) {
                    Some(shape) => (shape, source_ref(self.block.span)),
                    None => continue,
                },
                _ => continue,
            };
            let shape = Shape {
                path: map(&shape.path, |p| turn_point(p, size, self.turn)),
                ..shape
            };
            out.push(Point::zero(), FragmentItem::shape(shape, source));
        }
        out
    }
}

/// The middle of a label on the page, in a box `of` it is placed in.
fn label_center(geometry: &crate::style::BoxGeometry<Abs>, of: Rect) -> Option<Point> {
    let crate::style::BoxGeometry::Label((x, y)) = geometry else {
        return None;
    };
    Some(Point::new(
        of.origin.x + of.size.width * x.ratio.get() + x.length,
        of.origin.y + of.size.height * (1.0 - y.ratio.get()) - y.length,
    ))
}

/// The box around the points and radii of a primitive, on a page `height`
/// tall, `y` down.
fn bounds(kind: &DrawKind, height: Abs) -> Option<Rect> {
    let (points, (rx, ry)) = match kind {
        // A rectangle's radius rounds its corners.
        DrawKind::Shape {
            points, geometry, ..
        } if geometry.as_str().ends_with("rect") => (points, (0.0, 0.0)),
        DrawKind::Shape { points, radii, .. } => (points, (radii.0.get(), radii.1.get())),
        DrawKind::Path { points, .. } | DrawKind::Arrow { points } => (points, (0.0, 0.0)),
        _ => return None,
    };
    let mut found: Option<(f64, f64, f64, f64)> = None;
    for (x, y) in points {
        let (x, y) = (x.get(), height.to_pt() - y.get());
        let (x0, y0, x1, y1) = found.unwrap_or((x, y, x, y));
        found = Some((
            x0.min(x - rx),
            y0.min(y - ry),
            x1.max(x + rx),
            y1.max(y + ry),
        ));
    }
    let (x0, y0, x1, y1) = found?;
    Some(Rect::new(
        Point::new(Abs::pt(x0), Abs::pt(y0)),
        Size::new(Abs::pt(x1 - x0), Abs::pt(y1 - y0)),
    ))
}

fn turned_size(size: Size, turn: Turn) -> Size {
    if turn.is_sideways() {
        Size::new(size.height, size.width)
    } else {
        size
    }
}

/// A point of a box of `size` once the box is turned.
fn turn_point(p: Point, size: Size, turn: Turn) -> Point {
    match turn {
        Turn::None => p,
        Turn::Quarter => Point::new(p.y, size.width - p.x),
        Turn::Half => Point::new(size.width - p.x, size.height - p.y),
        Turn::ThreeQuarters => Point::new(size.height - p.y, p.x),
    }
}

fn map(path: &Path, at: impl Fn(Point) -> Point) -> Path {
    Path(
        path.0
            .iter()
            .map(|item| match *item {
                PathItem::MoveTo(p) => PathItem::MoveTo(at(p)),
                PathItem::LineTo(p) => PathItem::LineTo(at(p)),
                PathItem::CubicTo(a, b, c) => PathItem::CubicTo(at(a), at(b), at(c)),
                PathItem::ClosePath => PathItem::ClosePath,
            })
            .collect(),
    )
}

fn moved(shape: &Shape, by: Point) -> Shape {
    Shape {
        path: map(&shape.path, |p| p + by),
        ..shape.clone()
    }
}

/// The glyphs of a run whose baseline starts at `at` as one filled shape;
/// `None` where they draw nothing.
fn outlines(run: &GlyphRun, at: Point, fonts: &Fonts) -> Option<Shape> {
    use folio_fonts::OutlineItem;
    let face = fonts.faces().get(usize::try_from(run.font.0).ok()?)?;
    let font = face.font()?;
    let mut path = Path::new();
    let mut pen = at.x;
    for glyph in &run.glyphs {
        let origin = Point::new(
            pen + glyph.x_offset.at(run.size),
            at.y - glyph.y_offset.at(run.size),
        );
        let place =
            |(x, y): (f64, f64)| Point::new(origin.x + run.size * x, origin.y - run.size * y);
        for item in font.outline(glyph.id).unwrap_or_default() {
            match item {
                OutlineItem::MoveTo(p) => path.move_to(place(p)),
                OutlineItem::LineTo(p) => path.line_to(place(p)),
                OutlineItem::CubicTo(a, b, c) => path.cubic_to(place(a), place(b), place(c)),
                OutlineItem::Close => path.close_path(),
            }
        }
        pen += glyph.x_advance.at(run.size);
    }
    (!path.0.is_empty()).then(|| Shape::filled(path, run.fill.clone()))
}
