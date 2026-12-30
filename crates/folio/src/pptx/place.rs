//! A slide's free content, which goes in no placeholder, and placing it
//! where Folio's layout has it.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use folio_component::{Abs, Fragment, Location, Point, Size, SourceRef};
use folio_core::text::{Collected, CollectedParagraph, TextImage};
use folio_ooxml::content::PictureClip;
use folio_ooxml::deck::{
    Color, DeckPicture, DeckRun, DeckSlide, Frame, Paragraph, Shape, Table, TextBody, TextStyle,
};
use folio_ooxml::provenance::ProvenanceId;
use folio_syntax::Span;

use super::boxed::{Laid, Step};
use super::cx::Render;
use super::drawings::math_tabs;
use super::extents::{
    BoxOf, Boxes, frame_of, inner_box, innermost, innermost_fragment, nested_box,
};
use super::groups::Grouped;
use super::inline_boxes::{InlineParts, InlineShape};
use super::looks::Backdrop;
use super::{EMU_PER_PT, grid, native, ruled};
use crate::dynamic::{Drawn, Dynamic};
use crate::missing::Missing;
use crate::office_shapes::emu;

/// Content of a slide that goes in no placeholder: placed after the text.
pub(super) struct Free {
    /// The element instance whose box layout places it.
    pub location: Location,
    pub kind: FreeKind,
}

pub(super) enum FreeKind {
    /// A table, with the instance of each cell that starts at a row and
    /// column, to size its tracks as layout does.
    Table(Table, grid::TableCells),
    /// A picture of an image, with the image where its box crops or
    /// rounds it, which is fitted again to the box layout gives it (#1633).
    Picture(DeckPicture, Option<Box<TextImage>>),
    /// A display formula or a drawing, exported as a picture of its
    /// laid-out box (SPEC §9.4), with its reading or `alt` as its
    /// description; where layout has no box, its description as text.
    Laid {
        alt: String,
        provenance: ProvenanceId,
        /// A display formula's paragraphs as Office Math, written with the
        /// picture as their fallback (SPEC §8.3).
        math: Option<Box<TextBody>>,
    },
    /// An element shown with a template of a header and a body (SPEC
    /// §5.3): grouped shapes, the element's box with its body's text and
    /// the header's box above it.
    Group(Box<Grouped>),
    /// The backdrop of an element whose text is in a placeholder or text
    /// box (SPEC §5.3, §11.3): a group of shapes behind the placeholders,
    /// at the element's laid-out box.
    Backdrop(Box<Backdrop>),
    /// The backdrop of a grid written as shapes, or of an element in one
    /// of its cells, above the boxes placed before it.
    Over(Box<Backdrop>),
    /// The box of an inline element in such a cell, likewise.
    OverInline(Box<InlineShape>),
    /// The cells of a grid written as shapes (SPEC §11.3).
    Cells(Box<grid::Cells>),
    /// The box of an inline element with a border (SPEC §7.2): a shape
    /// behind the placeholders for each part of it on the slide's lines,
    /// where Folio's layout sets it (D-1631-2).
    Inline(Box<InlineShape>),
    /// A drawing with `export-as: native` (SPEC §9.4): a group of shapes
    /// at its laid-out box, or its picture where they cannot express it.
    Native(Box<Native>),
    /// A dynamic element (SPEC §10.5): a group of shapes of its start state at its
    /// laid-out box, or its picture where shapes cannot show it.
    Dynamic(Rc<Dynamic>),
}

impl Free {
    /// The boxes that place it: its own, and those of the cells it holds.
    pub(super) fn placed_at(&self) -> Vec<Location> {
        let mut out = vec![self.location];
        match &self.kind {
            FreeKind::Table(_, cells) => out.extend(cells.places.iter().map(|c| c.at)),
            FreeKind::Cells(cells) => out.extend(cells.boxes()),
            _ => {}
        }
        out
    }

    /// The boxes that measure the text of the cells it holds.
    pub(super) fn measured(&self) -> Vec<Location> {
        match &self.kind {
            FreeKind::Cells(cells) => cells.measured().collect(),
            FreeKind::Table(_, cells) => cells.places.iter().flat_map(|c| c.measured()).collect(),
            FreeKind::Group(grouped) => {
                let ruled = grouped.ruled.iter().map(ruled::Ruled::location);
                grouped.owners().chain(ruled).collect()
            }
            FreeKind::Backdrop(b) => vec![self.location]
                .into_iter()
                .chain(b.ruled.iter().map(ruled::Ruled::location))
                .collect(),
            FreeKind::Over(b) if !b.ruled.is_empty() => vec![self.location]
                .into_iter()
                .chain(b.ruled.iter().map(ruled::Ruled::location))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// The texts of the cells or the group it is, with the block each
    /// paragraph is of.
    pub(super) fn texts_mut(&mut self) -> Vec<(&mut TextBody, &[Location])> {
        match &mut self.kind {
            FreeKind::Cells(cells) => cells.texts_mut().collect(),
            FreeKind::Group(group) => vec![(&mut group.text.body, &group.text.owners[..])],
            _ => Vec::new(),
        }
    }

    /// Whether it is a shape behind the text, which then stands where
    /// layout sets it (SPEC §7.2, §11.3).
    pub(super) fn under_text(&self) -> bool {
        matches!(self.kind, FreeKind::Inline(_) | FreeKind::Backdrop(_))
    }

    /// Whether it stands in its element's whole box, whatever else does.
    fn whole(&self) -> bool {
        matches!(
            self.kind,
            FreeKind::Cells(_) | FreeKind::Over(_) | FreeKind::OverInline(_)
        )
    }
}

/// A drawing written as editable shapes, with what the walk knows of it
/// before layout resolves it.
pub(super) struct Native {
    /// Its element's name, which names the group.
    pub name: String,
    /// Its description.
    pub alt: String,
    /// Its own provenance.
    pub id: ProvenanceId,
    /// The provenance of each primitive, by its node and instance.
    pub ids: HashMap<(Span, Location), ProvenanceId>,
    /// Its labels' text as runs and formulas, by paragraph; `None` for one
    /// the shapes writer cannot write.
    pub labels: HashMap<usize, Option<Vec<folio_ooxml::shapes::Piece>>>,
    /// The primitives, by node and instance, that the step its slide shows
    /// leaves out or hides (SPEC §10.4): not drawn, the rest where the
    /// drawing's layout puts them, so what is hidden keeps its place.
    pub unshown: HashSet<(Span, Location)>,
    /// For an image whose file does not exist, the box that stands for it
    /// (SPEC §7.2, #1341), which its laid-out box sizes.
    pub missing: Option<Missing>,
    /// The share of its laid-out size that box keeps where its slide is too
    /// full for its pictures (`tall`).
    pub share: f64,
}

impl Native {
    /// Its shapes, as layout resolved it, without what its step does not
    /// show. Whether shapes can express it is decided on the whole drawing,
    /// so that every step of a slide writes it the same way.
    /// `plain` is the drawing as the build resolves it, `resolved` as the
    /// step's build does on a slide a step of which changes it (#1262,
    /// #1269); a step whose drawing shapes cannot express is reported and
    /// written as its picture.
    fn shapes(
        &self,
        plain: &folio_core::layout::resolved::ResolvedDrawing,
        resolved: &folio_core::layout::resolved::ResolvedDrawing,
    ) -> Result<Box<folio_ooxml::shapes::Drawing>, folio_ooxml::shapes::Fallback> {
        let whole =
            crate::office_shapes::native(plain, &self.name, self.id, &self.ids, &self.labels);
        if whole.is_err() || (self.unshown.is_empty() && std::ptr::eq(plain, resolved)) {
            return whole.map(Box::new);
        }
        let without = |drawing: &folio_core::layout::resolved::ResolvedDrawing| {
            let mut stepped = drawing.clone();
            for item in stepped.items.make_mut() {
                let key = (item.provenance.span, item.provenance.location);
                item.hidden |= self.unshown.contains(&key);
            }
            crate::office_shapes::native(&stepped, &self.name, self.id, &self.ids, &self.labels)
        };
        without(resolved).map(Box::new)
    }
}

/// The drawings written as shapes, as layout resolved them, by location
/// and step: step 0 as the build resolves them, and on a slide a step of
/// which changes a drawing, each step's as that step's build resolves
/// them (#1262, #1269).
pub(super) type Drawings =
    HashMap<(Location, u32), std::sync::Arc<folio_core::layout::resolved::ResolvedDrawing>>;

/// `stepped`, a drawing as a step's build resolves it, with each label
/// naming the paragraph of the build's own text (`collected`) that is the
/// same paragraph as the one it names in the step's (`step_text`): the
/// paragraph whose text, as the step shows it, its shapes write (#1269).
/// Paragraphs pair by their element instance and node, in order where
/// several share them; a label without a pair keeps its paragraph.
pub(super) fn with_paragraphs_of(
    stepped: &folio_core::layout::resolved::ResolvedDrawing,
    step_text: &Collected,
    plain: &folio_core::layout::resolved::ResolvedDrawing,
    collected: &Collected,
) -> folio_core::layout::resolved::ResolvedDrawing {
    let key = |paragraph: &CollectedParagraph| (paragraph.location, paragraph.span);
    // The plain drawing's label paragraphs, by their key, in order.
    let mut paragraphs: HashMap<_, Vec<usize>> = HashMap::new();
    for label in &plain.labels {
        if let Some(paragraph) = collected.paragraphs.get(label.paragraph) {
            paragraphs
                .entry(key(paragraph))
                .or_default()
                .push(label.paragraph);
        }
    }
    let mut out = stepped.clone();
    let mut seen: HashMap<_, usize> = HashMap::new();
    for label in out.labels.make_mut() {
        let Some(paragraph) = step_text.paragraphs.get(label.paragraph) else {
            continue;
        };
        let n = seen.entry(key(paragraph)).or_default();
        if let Some(own) = paragraphs.get(&key(paragraph)).and_then(|p| p.get(*n)) {
            label.paragraph = *own;
        }
        *n += 1;
    }
    out
}

/// The steps of its source slide that each of `count` slides shows: as
/// the planner joined them or the parts of a split slide have them
/// (`joined`), else from `groups`, where a source slide's slides are one per
/// step, or in a sample's deck one per step for each part `slide-overflow`
/// splits it into.
pub(super) fn shown_steps(
    groups: &[(usize, std::ops::Range<usize>, usize)],
    count: usize,
    joined: &HashMap<usize, std::ops::RangeInclusive<u32>>,
) -> Vec<std::ops::RangeInclusive<u32>> {
    let mut out = vec![1..=1; count];
    for (_, range, steps) in groups {
        let steps = (*steps).max(1);
        for (k, at) in range.clone().enumerate() {
            let Some(slot) = out.get_mut(at) else {
                continue;
            };
            *slot = match joined.get(&at) {
                Some(shown) => shown.clone(),
                None => {
                    let step = u32::try_from(k % steps + 1).unwrap_or(u32::MAX);
                    step..=step
                }
            };
        }
    }
    out
}

/// The box drawn behind an element's text on a step: as tall as its last
/// step makes it (`last`) where only its height differs, so that the steps
/// that fill it are one slide with clicks.
fn last_box<'b>(own: &'b BoxOf, last: Option<&'b BoxOf>) -> &'b BoxOf {
    let near = |a: Abs, b: Abs| (a - b).to_pt().abs() <= 1.0;
    last.filter(|last| {
        near(last.0.x, own.0.x) && near(last.0.y, own.0.y) && near(last.1.width, own.1.width)
    })
    .unwrap_or(own)
}

/// Where a slide's free content is placed from: Folio's layout of it.
pub(super) struct LaidOut<'l> {
    /// The boxes of the build's own layout, and those on the step's pages
    /// (SPEC §10.4).
    pub boxes: &'l Boxes,
    pub stepped: Option<&'l Boxes>,
    pub drawings: &'l Drawings,
    /// The step the slide shows; 0 where it shows all.
    pub step: u32,
    /// The parts of the inline boxes, and the slide's page among theirs:
    /// `None` on a step's own pages, which are all the slide's.
    pub inline: &'l InlineParts,
    pub page: Option<usize>,
    pub scale: (f64, f64),
}

/// Places a slide's free content where Folio's layout of the slide puts it
/// (D-92-2); what layout has no box for goes in the slide's body area: in
/// the right half of it beside body text, else all of it, each item a
/// share of the height. A picture on a step's slide is of its box on the
/// step's page, where `from` has it (SPEC §10.4).
pub(super) fn place(
    slide: &mut DeckSlide,
    free: Vec<Free>,
    body: Frame,
    from: &LaidOut<'_>,
    render: &mut Render<'_>,
) -> native::Placed {
    // The element each shape it adds shows, for the step planner.
    let mut placed = native::Placed::default();
    placed.shapes.resize(slide.shapes.len(), None);
    placed.behind.resize(slide.behind.len(), None);
    // A step's own boxes over the build's.
    let overlaid = from.stepped.map(|stepped| {
        let boxes = from.boxes.iter().chain(stepped);
        boxes.map(|(l, b)| (*l, b.clone())).collect::<Boxes>()
    });
    // Backdrops stand behind their elements' boxes, sharing them with
    // nothing, only where layout set the element on the slide.
    let (backdrops, free): (Vec<Free>, Vec<Free>) =
        free.into_iter().partition(|item| item.under_text());
    let area = match slide.body.is_some() {
        true => Frame {
            x: body.x + body.width / 2,
            width: body.width / 2,
            ..body
        },
        false => body,
    };
    // Items that share one box, such as the tables and images a component's
    // output gives for one instance, split it into rows. What stands in its
    // element's whole box shares it with nothing.
    let mut sharing: HashMap<Location, (usize, usize)> = HashMap::new();
    for item in free.iter().filter(|f| !f.whole()) {
        sharing.entry(item.location).or_insert((0, 0)).0 += 1;
    }
    let rows = free.iter().filter(|f| !f.whole()).count().max(1) as i64;
    let mut placer = Placer {
        slide,
        render,
        from,
        boxes: overlaid.as_ref().unwrap_or(from.boxes),
        placed,
        drawn_inline: HashSet::new(),
        sharing,
    };
    for item in backdrops {
        placer.behind(item);
    }
    if free.is_empty() {
        return placer.placed;
    }
    let mut row = 0;
    for item in free {
        let cell = Frame {
            y: area.y + area.height / rows * row,
            height: area.height / rows,
            ..area
        };
        row += i64::from(!item.whole());
        placer.placed.note(placer.slide, Some(item.location));
        if !placer.left_out(&item) {
            placer.item(item, area, cell);
        }
    }
    placer.placed.note(placer.slide, None);
    placer.placed
}

/// Where layout has an item, whether alone there, and its box.
type Own<'l> = (Frame, bool, &'l Fragment);

/// Places free content on a slide ([`place`]).
struct Placer<'s, 'l, 'r, 'a> {
    slide: &'s mut DeckSlide,
    render: &'r mut Render<'a>,
    from: &'l LaidOut<'l>,
    /// The boxes of the slide's step, or the build's.
    boxes: &'l Boxes,
    placed: native::Placed,
    /// The inline boxes drawn: once for content written twice, whose parts
    /// share a node.
    drawn_inline: HashSet<SourceRef>,
    /// How many items share each box, and how many of them are placed.
    sharing: HashMap<Location, (usize, usize)>,
}

impl<'l> Placer<'_, 'l, '_, '_> {
    /// Places what stands behind the text.
    fn behind(&mut self, item: Free) {
        match &item.kind {
            FreeKind::Backdrop(backdrop) => {
                if let Some(own) = self.boxes.get(&item.location) {
                    // Its own where a `:step` rule changes the lines in it.
                    let last = last_box(own, self.from.boxes.get(&item.location));
                    let (origin, size, fragment) = if backdrop.relined { own } else { last };
                    let frame = frame_of(*origin, *size);
                    let shape = backdrop.placed(fragment, frame, self.render);
                    self.slide.behind.extend(shape);
                }
            }
            FreeKind::Inline(boxed) => {
                let shapes = self.inline(boxed);
                self.slide.behind.extend(shapes);
            }
            _ => {}
        }
        let behind = &mut self.placed.behind;
        behind.resize(self.slide.behind.len(), Some(item.location));
    }

    /// An inline box's parts on the slide's page, where its lines set them;
    /// none where the slide's page is not known.
    fn inline(&mut self, boxed: &InlineShape) -> Vec<Shape> {
        match self.drawn_inline.insert(boxed.source) {
            true => boxed.shapes(self.from.inline, self.from.page).collect(),
            false => Vec::new(),
        }
    }

    /// Whether the build lays an item out but the step's pages do not: the
    /// step hides it or leaves it out.
    fn left_out(&self, item: &Free) -> bool {
        // A cell's text goes by its cell, which the step shows, not by the
        // block whose effects it takes, which it may hide.
        !matches!(item.kind, FreeKind::Cells(_))
            && (self.from.stepped).is_some_and(|stepped| !stepped.contains_key(&item.location))
            && self.from.boxes.contains_key(&item.location)
    }

    /// Places an item over the text; `cell` is its place in the slide's body
    /// `area` where layout has none for it.
    fn item(&mut self, item: Free, area: Frame, cell: Frame) {
        let location = item.location;
        let own = match item.whole() {
            true => None,
            false => self.own_box(location),
        };
        match item.kind {
            // Placed behind the text.
            FreeKind::Backdrop(_) | FreeKind::Inline(_) => {}
            FreeKind::Cells(cells) => self.slide.shapes.extend(cells.placed(self.boxes, area)),
            FreeKind::Over(mut backdrop) => {
                if let Some(corners) = backdrop.corners.take() {
                    corners.follow(self.boxes, &mut backdrop.boxed.radius);
                }
                if let Some((origin, size, fragment)) = self.boxes.get(&location) {
                    let frame = frame_of(*origin, *size);
                    let shape = backdrop.placed(fragment, frame, self.render);
                    self.slide.shapes.extend(shape);
                }
            }
            FreeKind::OverInline(boxed) => {
                let shapes = self.inline(&boxed);
                self.slide.shapes.extend(shapes);
            }
            FreeKind::Dynamic(dynamic) => {
                if let Some(picture) = self.dynamic(location, &dynamic) {
                    self.laid(picture, own, cell);
                }
            }
            FreeKind::Native(native) => {
                if let Some(picture) = self.native(location, *native) {
                    self.laid(picture, own, cell);
                }
            }
            FreeKind::Laid {
                alt,
                provenance,
                math,
            } => {
                let picture = Exported {
                    alt,
                    provenance,
                    math,
                };
                self.laid(picture, own, cell);
            }
            FreeKind::Picture(picture, image) => {
                let placed = picture.camera && {
                    let rounded = picture.clip.map(|clip| PictureClip {
                        crop: [0; 4],
                        ..clip
                    });
                    let of = (&picture.alt[..], picture.provenance, rounded);
                    let own = own.as_ref().filter(|(_, alone, _)| *alone);
                    own.is_some_and(|(frame, ..)| self.camera(location, *frame, of))
                };
                if !placed {
                    self.picture(picture, image.as_deref(), own, cell);
                }
            }
            FreeKind::Table(table, cells) => {
                self.table(table, &cells, own, cell);
            }
            FreeKind::Group(grouped) => self.group(location, *grouped, cell),
        }
    }

    /// Where layout has the next of the items at `location`.
    fn own_box(&mut self, location: Location) -> Option<Own<'l>> {
        let (origin, size, fragment) = self.boxes.get(&location)?;
        let frame = frame_of(*origin, *size);
        let (count, seen) = self.sharing.get_mut(&location).expect("counted before");
        let part = frame.height / *count as i64;
        let frame = Frame {
            y: frame.y + part * *seen as i64,
            height: part,
            ..frame
        };
        *seen += 1;
        Some((frame, *count == 1, fragment))
    }

    /// A box at `at` of `size` in one whose frame is `whole`, on a slide
    /// scaled to PowerPoint's sizes.
    fn within(&self, whole: Frame, at: Point, size: Size) -> Frame {
        let (x, y) = self.from.scale;
        Frame {
            x: whole.x + emu(at.x * x),
            y: whole.y + emu(at.y * y),
            width: emu(size.width * x),
            height: emu(size.height * y),
        }
    }

    /// Places a dynamic element as shapes; its picture where they cannot
    /// express it.
    fn dynamic(&mut self, location: Location, dynamic: &Dynamic) -> Option<Exported> {
        let LaidOut { drawings, step, .. } = self.from;
        let drawn: Drawn = dynamic
            .drawings
            .iter()
            .filter_map(|at| {
                let drawing = drawings
                    .get(&(*at, *step))
                    .or_else(|| drawings.get(&(*at, 0)))?;
                Some((*at, drawing.clone()))
            })
            .collect();
        let made = self.boxes.get(&location).map(|(origin, size, fragment)| {
            (frame_of(*origin, *size), dynamic.drawing(fragment, &drawn))
        });
        match made {
            Some((frame, Ok(drawing))) => {
                // Trimmed to what it draws: its own box is as wide as its
                // column.
                if let Some(((x, y), drawing)) = drawing.trimmed() {
                    let scale = self.from.scale;
                    let scaled = |v: i64, by: f64| (v as f64 * by).round() as i64;
                    self.slide.shapes.push(Shape::Drawing {
                        frame: Frame {
                            x: frame.x + scaled(x, scale.0),
                            y: frame.y + scaled(y, scale.1),
                            width: scaled(drawing.width, scale.0).max(1),
                            height: scaled(drawing.height, scale.1).max(1),
                        },
                        drawing: Box::new(drawing),
                    });
                }
                return None;
            }
            Some((_, Err(fallback))) => self.render.pictures.push(fallback),
            None => {}
        }
        Some(Exported {
            alt: dynamic.alt.clone(),
            provenance: dynamic.id,
            math: None,
        })
    }

    /// Places a native drawing as its shapes where layout resolved it and
    /// they express it; else, reported, its picture.
    fn native(&mut self, location: Location, native: Native) -> Option<Exported> {
        // The drawing's own box: the innermost of its location, as its block
        // may share it, measured in the whole box, scaled as the block's is.
        // The box of a missing image on a slide too full for its pictures
        // keeps a share of that.
        let share = native.share;
        let own = self.boxes.get(&location).map(|(origin, size, fragment)| {
            let whole = frame_of(*origin, *size);
            let (at, size) = innermost(fragment, location, Point::zero())
                .unwrap_or((Point::zero(), fragment.size));
            let at = Point::new(at.x * share, at.y * share);
            let size = Size::new(size.width * share, size.height * share);
            (self.within(whole, at, size), size)
        });
        if let (Some(missing), Some((frame, _))) = (&native.missing, &own)
            && missing.camera
            && self.camera(location, *frame, (&missing.alt, missing.id, missing.clip()))
        {
            return None;
        }
        let drawings = self.from.drawings;
        let plain = drawings.get(&(location, 0));
        let resolved = drawings.get(&(location, self.from.step)).or(plain);
        let shapes = match &native.missing {
            Some(missing) => own.map(|(_, size)| {
                let cache = self.render.exporter.db.layout_cache();
                missing.drawing(size, cache).map(Box::new)
            }),
            None => plain
                .zip(resolved)
                .map(|(plain, resolved)| native.shapes(plain, resolved)),
        };
        match (own, shapes) {
            (Some((frame, _)), Some(Ok(drawing))) => {
                self.slide.shapes.push(Shape::Drawing { frame, drawing });
                return None;
            }
            // No box of its own and nothing to say for it: nothing.
            (None, _) if native.alt.is_empty() => return None,
            (_, Some(Err(fallback))) => self.render.pictures.push(fallback),
            _ => {}
        }
        Some(Exported {
            alt: native.alt,
            provenance: native.id,
            math: None,
        })
    }

    /// Places a camera at `frame` as PowerPoint's own live one, over a
    /// picture of its box as layout draws it, so that nothing crops the live
    /// picture; unless the slide has one: whether it did. `of` is its
    /// description, its provenance and its rounded corners.
    fn camera(
        &mut self,
        location: Location,
        frame: Frame,
        (alt, provenance, clip): (&str, ProvenanceId, Option<PictureClip>),
    ) -> bool {
        if self.slide.has_camera() {
            return false;
        }
        let image = self.boxes.get(&location).and_then(|(_, _, fragment)| {
            let own = innermost_fragment(fragment, location, Point::zero());
            let own = own.map_or(fragment, |(_, own)| own);
            self.render.exporter.export(own, alt)
        });
        let Some(image) = image else {
            return false;
        };
        self.slide.shapes.push(Shape::Picture {
            frame,
            picture: DeckPicture {
                image,
                width: frame.width,
                height: frame.height,
                alt: alt.to_owned(),
                provenance,
                clip,
                camera: true,
            },
        });
        true
    }

    /// Places a picture of an image, fitted to the box layout gives it.
    fn picture(
        &mut self,
        mut picture: DeckPicture,
        image: Option<&TextImage>,
        own: Option<Own<'_>>,
        cell: Frame,
    ) {
        // Where `contain` makes it smaller, at the place `object-position`
        // gives it there.
        let mut placed_at = None;
        if let (Some(image), Some((frame, true, _))) = (image, &own) {
            let size = Size::new(
                Abs::pt(frame.width as f64 / EMU_PER_PT),
                Abs::pt(frame.height as f64 / EMU_PER_PT),
            );
            let fitted = crate::office_shapes::picture_clip(image, size);
            picture.width = emu(fitted.size.width);
            picture.height = emu(fitted.size.height);
            picture.clip = fitted.clip;
            placed_at = fitted.offset.map(|at| Frame {
                x: frame.x + emu(at.x),
                y: frame.y + emu(at.y),
                width: picture.width,
                height: picture.height,
            });
        }
        let frame = placed_at.unwrap_or_else(|| match own {
            // A picture of another shape than its laid-out box, an image
            // `contain` fits whole (#1633), is centred in it.
            Some((frame, true, _)) if same_shape(&picture, frame) => frame,
            Some((frame, ..)) => folio_ooxml::deck::fit(&picture, frame),
            None => folio_ooxml::deck::fit(&picture, cell),
        });
        self.slide.shapes.push(Shape::Picture { frame, picture });
    }

    /// Places a table, its tracks as layout sizes them, or without a box of
    /// its own alike.
    fn table(
        &mut self,
        mut table: Table,
        cells: &grid::TableCells,
        own: Option<Own<'_>>,
        cell: Frame,
    ) {
        let frame = match own {
            Some((frame, ..)) => {
                let scale = self.from.scale;
                let width = grid::size_tracks(&mut table, cells, frame, self.boxes, scale);
                Frame { width, ..frame }
            }
            None => {
                let columns = table.columns.len().max(1) as i64;
                for width in &mut table.columns {
                    *width = cell.width / columns;
                }
                let rows = table.rows.len().max(1) as i64;
                let height = (cell.height / rows).min(370_840);
                for row in &mut table.rows {
                    row.0 = height;
                }
                Frame {
                    height: height * rows,
                    ..cell
                }
            }
        };
        self.slide.shapes.push(Shape::Table { frame, table });
    }

    /// Places an element shown with a header and a body as grouped shapes.
    fn group(&mut self, location: Location, grouped: Grouped, cell: Frame) {
        let Grouped {
            name,
            header,
            text: body,
            look: mut body_look,
            inner: body_inner,
            cells: body_cells,
            top,
            backdrop,
            ruled,
            slots,
        } = grouped;
        // The element's whole box, which it shares with nothing it holds.
        let whole = self.boxes.get(&location);
        let whole = whole.map(|(origin, size, fragment)| (frame_of(*origin, *size), fragment));
        let backdrop = backdrop.zip(whole).and_then(|(backdrop, whole)| {
            self.group_backdrop(&backdrop, whole, &mut body_look.fill)
        });
        let keeps_space = header.as_ref().is_some_and(|h| h.keeps_space);
        let headed = keeps_space
            || header
                .as_ref()
                .is_some_and(|h| !h.text.body.paragraphs.is_empty() || !h.cells.is_empty());
        let frame = whole.map_or(cell, |(frame, _)| frame);
        let header_frame = whole
            .filter(|_| headed)
            .and_then(|(frame, fragment)| self.header_box(location, frame, fragment, keeps_space))
            .unwrap_or_else(|| {
                let [l, t, r, _] = body_look.padding;
                Frame {
                    x: frame.x + l,
                    y: frame.y + t,
                    width: (frame.width - l - r).max(0),
                    height: match headed {
                        true => frame.height / 4,
                        false => 0,
                    },
                }
            });
        let mut lines = Vec::new();
        let above = (header_frame.y + header_frame.height - frame.y).max(0);
        // Its text starts where its first line stands on layout's baseline:
        // in a box without much padding above its top, by the room PowerPoint
        // has above the text (#2007).
        let on_line = |top: i64, of: Frame| {
            let down = top - of.y;
            (down < of.height).then_some(down)
        };
        let above = top
            .and_then(|top| on_line(top, frame))
            .or(header.is_some().then_some(above));
        // The boxes inside the header and the body, between their own boxes
        // and their text, where layout sets them.
        let found = |path: &[Step]| {
            let (at, size) = nested_box(whole?.1, path)?;
            Some(self.within(frame, at, size))
        };
        let laid = Laid::new(body_inner, found);
        let mut panels = match laid.is_empty() && body_cells.is_empty() {
            true => body_look.text_panels(frame, above, body.body, &mut lines),
            false => {
                let text = (body, body_cells);
                let foot = headed.then_some(header_frame.y + header_frame.height);
                laid.panels(&body_look, frame, foot, text, found, &mut lines)
            }
        };
        if let Some(head) = header {
            let laid = Laid::new(head.inner, found);
            panels.extend(match laid.is_empty() && head.cells.is_empty() {
                true => {
                    let above = head.top.and_then(|top| on_line(top, header_frame));
                    (head.look).text_panels(header_frame, above, head.text.body, &mut lines)
                }
                false => {
                    let text = (head.text, head.cells);
                    laid.panels(&head.look, header_frame, None, text, found, &mut lines)
                }
            });
        }
        let ruled = whole
            .and_then(|(_, own)| {
                ruled::note(&ruled, own, self.render);
                ruled::drawing(&ruled, own, &name, &slots)
            })
            .map(|drawing| (ruled::under_text(&mut panels), drawing));
        self.slide.shapes.push(Shape::Group {
            frame,
            name,
            panels,
            lines,
            backdrop,
            ruled,
        });
    }

    /// The backdrop of a group whose box is `whole`, behind its panels; where
    /// it cannot be shapes, its picture goes behind the placeholders. It
    /// holds the element's `fill`, under what it draws, which its panel over
    /// it would hide.
    fn group_backdrop(
        &mut self,
        backdrop: &Backdrop,
        (frame, own): (Frame, &Fragment),
        fill: &mut Option<Color>,
    ) -> Option<Box<folio_ooxml::shapes::Drawing>> {
        let shapes = backdrop.shapes(own)?;
        *fill = None;
        match shapes {
            Ok(drawing) => Some(drawing),
            Err(fallback) => {
                self.render.pictures.push(fallback);
                let picture = backdrop.picture(own, frame, self.render);
                self.slide.behind.extend(picture);
                None
            }
        }
    }

    /// The box of a group's header: the first box of the element's own that
    /// layout sets inside its box, `whole`, as the header is set first;
    /// `None` without one inside its border and padding.
    fn header_box(
        &self,
        location: Location,
        whole: Frame,
        fragment: &Fragment,
        keeps_space: bool,
    ) -> Option<Frame> {
        let (at, size) = inner_box(fragment, location, Point::zero())?;
        let header = self.within(whole, at, size);
        let inside = header.x >= whole.x
            && header.y >= whole.y
            && (header.height < whole.height || keeps_space && header.height == whole.height)
            && header.x + header.width <= whole.x + whole.width
            && header.y + header.height <= whole.y + whole.height;
        inside.then_some(header)
    }

    /// Places a picture of what Folio's layout sets; its description where
    /// layout has no box for it. A display formula is editable in PowerPoint,
    /// the picture where `a14:m` is not read (SPEC §8.3).
    fn laid(&mut self, of: Exported, own: Option<Own<'_>>, cell: Frame) {
        let Exported {
            alt,
            provenance,
            math,
        } = of;
        let exporter = &mut self.render.exporter;
        let image = own.and_then(|(frame, _, fragment)| {
            let image = exporter.export(fragment, &alt)?;
            Some((frame, image))
        });
        let frame = image.as_ref().map_or(cell, |(frame, _)| *frame);
        let shape = match image {
            Some((_, image)) => Shape::Picture {
                frame,
                picture: DeckPicture {
                    image,
                    width: frame.width,
                    height: frame.height,
                    alt,
                    provenance,
                    clip: None,
                    camera: false,
                },
            },
            None => Shape::Text {
                frame,
                body: TextBody {
                    paragraphs: vec![Paragraph::new(vec![DeckRun {
                        text: alt,
                        style: TextStyle {
                            italic: Some(true),
                            ..TextStyle::default()
                        },
                        provenance,
                    }])],
                    ..TextBody::default()
                },
            },
        };
        self.slide.shapes.push(match math {
            Some(body) => Shape::Math {
                frame,
                body: math_tabs(*body, frame),
                fallback: Box::new(shape),
            },
            None => shape,
        });
    }
}

/// What a picture of its laid-out box stands for ([`FreeKind::Laid`]).
struct Exported {
    /// Its description.
    alt: String,
    provenance: ProvenanceId,
    /// A display formula's own text.
    math: Option<Box<TextBody>>,
}

/// Whether a picture has its frame's shape, to within a thousandth.
fn same_shape(picture: &DeckPicture, frame: Frame) -> bool {
    let (pw, ph) = (i128::from(picture.width), i128::from(picture.height));
    let (fw, fh) = (i128::from(frame.width), i128::from(frame.height));
    if pw <= 0 || ph <= 0 || fw <= 0 || fh <= 0 {
        return true;
    }
    (pw * fh - ph * fw).abs() * 1000 <= pw * fh
}
