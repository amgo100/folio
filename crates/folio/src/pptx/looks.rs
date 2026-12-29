//! How a block's box looks: its background, borders and backdrop.

use std::collections::HashMap;
use std::rc::Rc;

use folio_component::{Abs, Fragment, FragmentItem, Location};
use folio_core::style::{ComputedStyle, Properties};
use folio_core::text::TextBlock;
use folio_ooxml::deck::{Color, DeckPicture, Frame, Paragraph, Shape, TextBody};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::theme::{ColorSlot, Rgb};
use folio_syntax::Span;

use super::boxed::block_id;
use super::cx::{Cx, Render};
use super::{EMU_PER_PT, grid, ruled};
use crate::office_shapes::{emu, emu_pt};

/// The box around a path's points, in points; `None` for an empty path.
pub(super) fn path_bounds(path: &folio_component::Path) -> Option<(f64, f64, f64, f64)> {
    let mut points = path.0.iter().flat_map(|item| match *item {
        folio_component::PathItem::MoveTo(p) | folio_component::PathItem::LineTo(p) => vec![p],
        folio_component::PathItem::CubicTo(a, b, p) => vec![a, b, p],
        _ => Vec::new(),
    });
    let first = points.next()?;
    let start = (
        first.x.to_pt(),
        first.y.to_pt(),
        first.x.to_pt(),
        first.y.to_pt(),
    );
    Some(points.fold(start, |(x0, y0, x1, y1), p| {
        let (x, y) = (p.x.to_pt(), p.y.to_pt());
        (x0.min(x), y0.min(y), x1.max(x), y1.max(y))
    }))
}

/// An element's backdrop, with the provenance of what it draws, which the
/// walk names before layout sizes it.
pub(super) struct Backdrop {
    pub drawn: std::sync::Arc<folio_core::text::TextBackdrop>,
    /// The element's name, which names the group.
    pub name: String,
    /// The element's own provenance.
    pub id: ProvenanceId,
    /// The provenance of each primitive, by its node and instance.
    pub ids: HashMap<(Span, Location), ProvenanceId>,
    /// The element's own box, whose corners its grid keeps inside and
    /// whose borders lie over the grid; without borders where the element
    /// is written as grouped shapes, whose panel has them.
    pub boxed: Box<folio_core::layout::BlockBox>,
    /// The colour under it, the element's `background`; the panel of an
    /// element written as grouped shapes, which lies over it, has none.
    /// `None` where the panel of a grid or a cell below it has the colour.
    pub fill: Option<Rgb>,
    /// The slots `@export theme` maps, as which its box is written.
    pub slots: Rc<[(ColorSlot, Rgb)]>,
    /// The corners of its grid that a cell with none of its own follows.
    pub corners: Option<grid::Corners>,
    /// Its blocks whose ruled lines it draws, over all the rest of it.
    pub ruled: Vec<ruled::Ruled>,
    /// Whether the lines in its box change from step to step.
    pub relined: bool,
}

impl Backdrop {
    /// Whether ruled lines are all it draws.
    pub(super) fn only_lines(&self) -> bool {
        let (grid, drawn) = self.drawn.layers();
        let drawn = drawn.is_some_and(|d| !d.items.is_empty());
        let plain = grid.is_none() && !drawn && self.fill.is_none();
        let side = Abs::pt(100.0);
        let borders = self.frame(folio_component::Size::new(side, side)).1;
        plain && borders.is_empty() && !self.ruled.is_empty()
    }

    /// The element's box, `size` large, as layout draws it: its outline
    /// filled with the colour under the backdrop, and its borders.
    fn frame(
        &self,
        size: folio_component::Size,
    ) -> (Option<folio_component::Shape>, Vec<folio_component::Shape>) {
        let mut boxed = (*self.boxed).clone();
        boxed.background = self.fill.map(|Rgb(r, g, b)| {
            folio_component::Paint::Solid(folio_component::Color { r, g, b, a: 255 })
        });
        let radii = boxed.radii(size, true, true);
        let mut shapes = folio_core::layout::rounded_shapes(&boxed, size, radii, true, true);
        // The filled outline comes first.
        let borders = shapes.split_off(usize::from(self.fill.is_some()));
        (shapes.pop(), borders)
    }

    /// Its shapes in the element's box, `laid`, as layout fits it: `None`
    /// where it draws nothing, an error where it holds what the shapes
    /// writer cannot write, which [`Backdrop::picture`] draws.
    pub(super) fn shapes(
        &self,
        laid: &Fragment,
    ) -> Option<Result<Box<folio_ooxml::shapes::Drawing>, folio_ooxml::shapes::Fallback>> {
        let size = laid.size;
        // The element's own grid lies below what its template draws.
        let (grid, drawn) = self.drawn.layers();
        let resolved = drawn.and_then(|d| folio_core::layout::resolve_backdrop(&d, size));
        let mut under: Vec<_> = grid
            .iter()
            .flat_map(|grid| {
                let radii = self.boxed.radii(size, true, true);
                crate::office_shapes::background_grid(grid, size, radii, None, self.id)
            })
            .collect();
        let (fill, borders) = self.frame(size);
        // The box of an element that draws nothing else is still its to
        // draw.
        let boxed = fill.is_some() || !borders.is_empty();
        let lines = ruled::items(&self.ruled, laid, &self.slots);
        if resolved.is_none() && under.is_empty() && !boxed && lines.is_empty() {
            return None;
        }
        let mark = |shape: &folio_component::Shape, part: &str| {
            mark(shape, format!("{} {part}", self.name), self.id, &self.slots)
        };
        under.splice(0..0, fill.and_then(|s| mark(&s, "background")));
        under.extend(borders.iter().filter_map(|s| mark(s, "border")));
        let (resolved, origin) = resolved.unwrap_or_else(|| {
            (
                folio_core::layout::resolved::ResolvedDrawing::empty(),
                folio_component::Point::zero(),
            )
        });
        let fallback = self.id;
        let mut id = |span: Span, location: Location| {
            self.ids.get(&(span, location)).copied().unwrap_or(fallback)
        };
        let mut label = |_: &folio_core::layout::resolved::ResolvedLabel| None;
        let mut drawing = crate::office_shapes::drawing(
            &resolved,
            size,
            origin,
            &format!("{} backdrop", self.name),
            self.id,
            &mut crate::office_shapes::Names {
                id: &mut id,
                label: &mut label,
            },
        );
        drawing.items.splice(0..0, under);
        drawing.items.extend(lines);
        Some(match folio_ooxml::shapes::coverage(&drawing) {
            Ok(()) => Ok(Box::new(drawing)),
            Err(uncovered) => Err(folio_ooxml::shapes::Fallback {
                element: self.name.clone(),
                uncovered,
            }),
        })
    }

    /// A picture of it alone in the element's box, `laid`, at `frame`.
    pub(super) fn picture(
        &self,
        laid: &Fragment,
        frame: Frame,
        render: &mut Render<'_>,
    ) -> Option<Shape> {
        let size = laid.size;
        let mut fragment = Fragment::new(size);
        let source = folio_core::span_map::source_ref(Span::detached());
        let mark = |fragment: &mut Fragment, shape| {
            let item = FragmentItem::shape(shape, source);
            fragment.push(folio_component::Point::zero(), item);
        };
        let (fill, borders) = self.frame(size);
        if let Some(fill) = fill {
            mark(&mut fragment, fill);
        }
        let (grid, drawn) = self.drawn.layers();
        if let Some(grid) = grid {
            let radii = self.boxed.radii(size, true, true);
            let lines = folio_core::layout::background_grid(&grid, size, radii);
            fragment.items.extend(lines);
        }
        for border in borders {
            mark(&mut fragment, border);
        }
        if let Some(drawn) = drawn {
            fragment
                .items
                .extend(folio_core::layout::backdrop_items(&drawn, size));
        }
        for (_, lines) in ruled::shapes(&self.ruled, laid) {
            mark(&mut fragment, lines);
        }
        let image = render.exporter.export(&fragment, "")?;
        Some(Shape::Picture {
            frame,
            picture: DeckPicture {
                image,
                width: frame.width,
                height: frame.height,
                alt: String::new(),
                provenance: self.id,
                clip: None,
                camera: false,
            },
        })
    }

    /// Its shapes, or where it cannot be shapes its picture, reported, at
    /// `frame` for the element's box, `laid`.
    pub(super) fn placed(
        &self,
        laid: &Fragment,
        frame: Frame,
        render: &mut Render<'_>,
    ) -> Option<Shape> {
        ruled::note(&self.ruled, laid, render);
        match self.shapes(laid)? {
            Ok(drawing) => Some(Shape::Drawing { frame, drawing }),
            Err(fallback) => {
                render.pictures.push(fallback);
                self.picture(laid, frame, render)
            }
        }
    }
}

/// A shape of a backdrop, in the coordinates of its box, its colours those of
/// the theme's `slots` where they are one's.
pub(super) fn mark(
    shape: &folio_component::Shape,
    name: String,
    id: ProvenanceId,
    slots: &[(ColorSlot, Rgb)],
) -> Option<folio_ooxml::shapes::Item> {
    let scheme = |color: &mut folio_ooxml::shapes::Rgba| {
        let slot = slots.iter().find(|(_, c)| *c == color.rgb);
        color.slot = slot.map(|(slot, _)| *slot);
    };
    let at = |p: folio_component::Point| (emu(p.x), emu(p.y));
    let mut shape = crate::office_shapes::mark_shape(shape, name, id, &at)?;
    shape.fill.iter_mut().for_each(scheme);
    shape.line.iter_mut().for_each(|l| scheme(&mut l.color));
    Some(folio_ooxml::shapes::Item::Shape(shape))
}

/// How a block's box looks: its background, borders and padding, in EMU.
#[derive(Debug, Clone, Default)]
pub(super) struct Look {
    pub fill: Option<Color>,
    /// Top, right, bottom, left.
    pub borders: [Option<folio_ooxml::deck::Outline>; 4],
    /// How far in its text starts, its borders and padding: left, top,
    /// right, bottom.
    pub padding: [i64; 4],
    /// The radii of its corners (`border-radius`, SPEC §7.2).
    pub radius: [folio_core::layout::Radius; 4],
}

impl Look {
    /// The look of a block's box, its colours as they show over `under`,
    /// the opaque colour beneath it.
    pub(super) fn of(props: &Properties, block: &TextBlock, under: Rgb) -> Self {
        Self::styled(props, &block.style, block.span, under)
    }

    /// A translucent colour as it shows over `under`, so that the text on
    /// it reads as it does in the PDF; `None` for a transparent one.
    fn solid(paint: &folio_component::Paint, under: Rgb) -> Option<Color> {
        match paint {
            folio_component::Paint::Solid(c) if c.a == 0 => None,
            folio_component::Paint::Solid(c) => {
                let a = u32::from(c.a);
                let over = |v: u8, u: u8| {
                    ((u32::from(v) * a + u32::from(u) * (255 - a) + 127) / 255) as u8
                };
                Some(Color::Rgb(Rgb(
                    over(c.r, under.0),
                    over(c.g, under.1),
                    over(c.b, under.2),
                )))
            }
        }
    }

    /// A border or rule as PowerPoint's outline.
    pub(super) fn outline(
        side: &Option<folio_component::Stroke>,
        under: Rgb,
    ) -> Option<folio_ooxml::deck::Outline> {
        let s = side.as_ref()?;
        // A dash pattern as PowerPoint's nearest: dots where the dashes are
        // no longer than the line is wide.
        let dash = s.dash.as_ref().map(|d| match d.array.first() {
            Some(on) if *on <= s.thickness => folio_ooxml::deck::LineDash::Dot,
            _ => folio_ooxml::deck::LineDash::Dash,
        });
        Some(folio_ooxml::deck::Outline {
            color: Self::solid(&s.paint, under)?,
            width: emu(s.thickness),
            dash,
        })
    }

    /// The look of a box in `style`, as [`Look::of`].
    pub(super) fn styled(
        props: &Properties,
        style: &ComputedStyle,
        span: Span,
        under: Rgb,
    ) -> Self {
        let boxed = folio_core::layout::BlockBox::for_office(style, props, span);
        let solid = |paint: &folio_component::Paint| Self::solid(paint, under);
        let outline = |side: &Option<folio_component::Stroke>| Self::outline(side, under);
        let b = &boxed.border;
        let p = &boxed.padding;
        // A border takes up its width inside the box, before the padding.
        let inside = |side: &Option<folio_component::Stroke>, pad: Abs| {
            emu(pad) + side.as_ref().map_or(0, |s| emu(s.thickness))
        };
        Self {
            fill: boxed.background.as_ref().and_then(solid),
            borders: [
                outline(&b.top),
                outline(&b.right),
                outline(&b.bottom),
                outline(&b.left),
            ],
            padding: [
                inside(&b.left, p.left),
                inside(&b.top, p.top),
                inside(&b.right, p.right),
                inside(&b.bottom, p.bottom),
            ],
            radius: boxed.radius,
        }
    }

    /// The radii of its corners on a box `frame` large, in points, fitted
    /// to it (SPEC §7.2): a ratio of the box's shorter side.
    pub(super) fn radii(&self, frame: Frame) -> folio_draw::Radii {
        let pt = |v: i64| v as f64 / EMU_PER_PT;
        let (w, h) = (pt(frame.width), pt(frame.height));
        if self.radius.iter().all(folio_core::layout::Radius::is_zero) {
            return [0.0; 4];
        }
        let side = Abs::pt(w.min(h).max(0.0));
        let r = self.radius.map(|r| r.resolve(side).to_pt());
        folio_draw::fit_radii(w, h, r)
    }

    /// Whether it has a fill or a border.
    pub(super) fn draws(&self) -> bool {
        self.fill.is_some() || self.borders.iter().any(Option::is_some)
    }

    /// Its border where it is alike on all four sides.
    pub(super) fn outline_all_round(&self) -> Option<folio_ooxml::deck::Outline> {
        self.borders[0].filter(|b| self.borders.iter().all(|own| *own == Some(*b)))
    }

    /// The look without its fill and borders.
    pub(super) fn bare(&self) -> Self {
        Self {
            fill: None,
            borders: [None; 4],
            ..self.clone()
        }
    }

    /// The panels of this look at `frame` with its text, as [`Self::panel`]
    /// gives one: a second for the text where a marker hangs out of the box.
    pub(super) fn text_panels(
        &self,
        frame: Frame,
        above: Option<i64>,
        body: TextBody,
        lines: &mut Vec<folio_ooxml::deck::Line>,
    ) -> Vec<folio_ooxml::deck::Panel> {
        if hangs_out(&body) == 0 || !self.draws() {
            return vec![self.panel(frame, above, body, lines)];
        }
        let own = self.panel(frame, None, TextBody::default(), lines);
        vec![own, self.bare().panel(frame, above, body, lines)]
    }

    /// A panel of this look at `frame`, with its text, which starts
    /// `above` from its top where that is given (below a header that
    /// stands inside its padding); borders that are not alike on all four
    /// sides are lines along its edges.
    pub(super) fn panel(
        &self,
        frame: Frame,
        above: Option<i64>,
        mut body: TextBody,
        lines: &mut Vec<folio_ooxml::deck::Line>,
    ) -> folio_ooxml::deck::Panel {
        let [top, right, bottom, left] = self.borders;
        let whole = (top.is_some() && [right, bottom, left].iter().all(|s| *s == top))
            .then_some(top)
            .flatten();
        let radii = self.radii(frame);
        let rounded = !folio_draw::is_square(&radii);
        // Rounded corners with borders that are not alike: each run of
        // sides stroked alike a line along the middle of its border, round
        // the corners as layout draws it (SPEC §7.2).
        if whole.is_none() && rounded {
            use folio_ooxml::shapes::Segment;
            let pt = |v: i64| v as f64 / EMU_PER_PT;
            let to_emu = |p: folio_draw::Point| (frame.x + emu_pt(p.x), frame.y + emu_pt(p.y));
            let sides = self.borders.map(|o| o.map(|o| (pt(o.width), o)));
            let sides = [0, 1, 2, 3].map(|i| sides[i].as_ref().map(|(w, o)| (*w, o)));
            for (path, i) in
                folio_draw::border_paths(pt(frame.width), pt(frame.height), radii, sides)
            {
                let Some(outline) = self.borders[i] else {
                    continue;
                };
                let mut segments = Vec::new();
                for el in path.elements() {
                    segments.push(match *el {
                        folio_draw::PathEl::MoveTo(p) => Segment::Move(to_emu(p)),
                        folio_draw::PathEl::LineTo(p) => Segment::Line(to_emu(p)),
                        folio_draw::PathEl::CurveTo(a, b, c) => {
                            Segment::Cubic(to_emu(a), to_emu(b), to_emu(c))
                        }
                        folio_draw::PathEl::QuadTo(_, p) => Segment::Line(to_emu(p)),
                        folio_draw::PathEl::ClosePath => Segment::Close,
                    });
                }
                let ends = |s: &Segment| match *s {
                    Segment::Move(p) | Segment::Line(p) | Segment::Cubic(_, _, p) => Some(p),
                    Segment::Close => None,
                };
                let from = segments
                    .first()
                    .and_then(ends)
                    .unwrap_or((frame.x, frame.y));
                let to = segments.iter().rev().find_map(ends).unwrap_or(from);
                lines.push(folio_ooxml::deck::Line {
                    from,
                    to,
                    outline,
                    path: segments,
                });
            }
        }
        // Layout draws a border inside the box and PowerPoint centres a
        // line on its path: each line runs half its width inside the edge.
        if whole.is_none() && !rounded {
            let (x0, y0) = (frame.x, frame.y);
            let (x1, y1) = (frame.x + frame.width, frame.y + frame.height);
            let half = |o: &folio_ooxml::deck::Outline| o.width / 2;
            for (i, side) in [top, right, bottom, left].into_iter().enumerate() {
                let Some(outline) = side else {
                    continue;
                };
                let h = half(&outline);
                let (from, to) = match i {
                    0 => ((x0, y0 + h), (x1, y0 + h)),
                    1 => ((x1 - h, y0), (x1 - h, y1)),
                    2 => ((x0, y1 - h), (x1, y1 - h)),
                    _ => ((x0 + h, y0), (x0 + h, y1)),
                };
                lines.push(folio_ooxml::deck::Line {
                    from,
                    to,
                    outline,
                    path: Vec::new(),
                });
            }
        }
        // A whole outline: the shape drawn half its width inside the box,
        // its insets that much smaller.
        let half = whole.map_or(0, |o| o.width / 2);
        let mut frame = Frame {
            x: frame.x + half,
            y: frame.y + half,
            width: (frame.width - 2 * half).max(0),
            height: (frame.height - 2 * half).max(0),
        };
        let [l, t, r, b] = self.padding;
        let inset = |v: i64| (v - half).max(0);
        // The shape's outline runs along the middle of the border, so its
        // corners are rounded by the radius less half the border.
        let radii = radii.map(|r| (emu_pt(r) - half).max(0));
        let mut left = inset(l);
        // Its text starts before it where a marker hangs out of it: its
        // shape does where it draws nothing, and the marker stays inside
        // where it does ([`Self::text_panels`] sets them apart).
        let past = hangs_out(&body);
        if past > 0 {
            match self.fill.is_none() && whole.is_none() {
                true => (frame.x, frame.width) = (frame.x - past, frame.width + past),
                false => left = (left - past).max(0),
            }
            for paragraph in &mut body.paragraphs {
                paragraph.inset.0 += past;
            }
        }
        folio_ooxml::deck::Panel {
            frame,
            fill: self.fill,
            outline: whole,
            radii,
            // What its first line has above the text may be over its box.
            insets: [
                left,
                above.map_or(inset(t), |above| above - half),
                inset(r),
                inset(b),
            ],
            body,
            master_text: false,
        }
    }
}

/// How far out of the box a text starts the marker of its first line hangs:
/// that of a list item that starts with the box, which layout sets before it
/// (#2061).
fn hangs_out(body: &TextBody) -> i64 {
    let past = |p: &Paragraph| p.hang.map_or(0, |(start, gutter)| gutter - start);
    (body.paragraphs.iter().map(past).max()).map_or(0, |past| past.max(0))
}

impl<'a> Cx<'a> {
    /// The look of a block's box ([`Look::of`]) on the step being written.
    pub(super) fn look_of(&self, block: &TextBlock, under: Rgb) -> Look {
        match block.part {
            Some(_) => Look::of(self.props, block, under),
            None => {
                let style = self.step_style(block.location, &block.style);
                Look::styled(self.props, style, block.span, under)
            }
        }
    }

    /// Warns, once per build, of a backdrop left out of the deck: a
    /// table's own, or an element's in a table's cell, inside a grouped
    /// element or in the slide's title, where PowerPoint holds its text in
    /// a cell, a group's shape or the title placeholder.
    pub(super) fn backdrop_left_out(&mut self, block: &TextBlock) {
        self.warn_once(
            "backdrop-left-out",
            block.span,
            "PowerPoint holds this element's text where no backdrop can go (a table, a \
             table's cell, an element written as grouped shapes or a part of one, or the slide's \
             title), so its backdrop or grid is left out of the PowerPoint file"
                .into(),
        );
    }

    /// An element's backdrop, with the provenance of what it draws.
    pub(super) fn backdrop(&mut self, block: &TextBlock) -> Option<Backdrop> {
        let drawn = block.backdrop.clone()?;
        let graphics = folio_core::style::GroupId::GRAPHICS;
        let style = self.step_style(block.location, &block.style);
        let group = style.group(graphics).clone();
        if !self.slide.step.as_ref().is_some_and(|step| step.moment) {
            self.matched.graphics.insert(block.location, group);
        } else if self.matched.graphics.get(&block.location) != Some(&group) {
            self.matched.redrawn.insert(block.location);
        }
        Some(self.backdrop_of(block, drawn))
    }

    /// `drawn`, the backdrop of an element or nothing, over its own box.
    pub(super) fn backdrop_of(
        &mut self,
        block: &TextBlock,
        drawn: std::sync::Arc<folio_core::text::TextBackdrop>,
    ) -> Backdrop {
        let id = self.id(block.span, block.location);
        let ids = drawn
            .items
            .iter()
            .map(|item| {
                let key = (item.span, item.location);
                (key, self.id(item.span, item.location))
            })
            .collect();
        // The element's colour, as the step shows it, lies under it, over
        // the slide's.
        let style = self.step_style(block.location, &block.style);
        let fill = match Look::styled(self.props, style, block.span, self.slide.under).fill {
            Some(Color::Rgb(rgb)) => Some(rgb),
            _ => None,
        };
        Backdrop {
            drawn,
            name: block.element.name.to_string(),
            id,
            ids,
            boxed: Box::new(folio_core::layout::BlockBox::of(
                style,
                self.props,
                block.span,
                Abs::zero(),
                Abs::zero(),
            )),
            fill,
            slots: self.doc.slots.clone(),
            corners: None,
            ruled: Vec::new(),
            relined: ruled::holds_relined(block, &self.matched.relined),
        }
    }

    /// Whether a block's own box shows on some step or moment of its slide,
    /// so that its text is set the same way on all of them.
    pub(super) fn boxed_ever(&self, block: &TextBlock) -> bool {
        self.boxed(block).is_some()
            || self.matched.boxed_steps.contains(&block.location)
            || self.boxed_in_style(block, &block.style).is_some()
    }

    /// Whether a block's own box shows, by its background or a border, and
    /// which of the two it is.
    pub(super) fn boxed(&self, block: &TextBlock) -> Option<&'static str> {
        self.boxed_in_style(block, self.step_style(block.location, &block.style))
    }

    /// [`Self::boxed`] of the block in a style.
    pub(super) fn boxed_in_style(
        &self,
        block: &TextBlock,
        style: &ComputedStyle,
    ) -> Option<&'static str> {
        let look = Look::styled(self.props, style, block.span, self.slide.under);
        match look.fill {
            Some(_) => Some("background"),
            None => look.borders.iter().any(Option::is_some).then_some("border"),
        }
    }

    /// Notes for the export report that a block's box is not drawn: one of
    /// a template's parts, or of an element whose text a table's cell, a
    /// grouped element or the title holds.
    pub(super) fn box_left_out(&mut self, block: &TextBlock) {
        let drawn = self.grouping.inner_drawn.contains(&block_id(block)) || block.table.is_some();
        if self.walk.hiding == 0
            && !drawn
            && !self.box_of(block).is_slide()
            && let Some(property) = self.boxed(block)
            && self.report.boxes_left_out.insert(block.location)
        {
            let at = self.id(block.span, block.location);
            // A part of its template by the part's name, as a rule has it.
            let element = match &block.part {
                Some(part) => format!("{} {part}", block.element),
                None => block.element.to_string(),
            };
            self.render.unsupported.push((property, element, at));
        }
    }

    /// Notes for the export report that the box behind an element's text is
    /// not drawn, as its text is on another slide or page.
    pub(super) fn leave_box(&mut self, location: Location) {
        let Some(block) = self.blocks.get(&location).copied() else {
            return;
        };
        if self.report.boxes_left_out.insert(location) {
            // Its ruled lines are reported by themselves.
            let lines = self.matched.ruled_boxes.get(&location);
            let ruled = lines.is_some();
            self.report
                .lines_cut
                .extend(lines.into_iter().flatten().cloned());
            let other = (block.backdrop.is_some() || !ruled).then_some("backdrop");
            if let Some(property) = self.boxed(block).or(other) {
                let at = self.id(block.span, location);
                let element = block.element.to_string();
                self.render.unsupported.push((property, element, at));
            }
        }
    }
}
