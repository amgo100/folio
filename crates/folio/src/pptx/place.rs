//! A slide's free content, which goes in no placeholder, and placing it
//! where Folio's layout has it.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use folio_component::{Abs, Location, SourceRef};
use folio_core::text::{Collected, CollectedParagraph};
use folio_ooxml::deck::{
    DeckPicture, DeckRun, DeckSlide, Frame, Paragraph, Shape, Table, TextBody, TextStyle,
};
use folio_ooxml::provenance::ProvenanceId;
use folio_syntax::Span;

use super::boxed::{Laid, Step};
use super::cx::Render;
use super::drawings::math_tabs;
use super::extents::{BoxOf, Boxes, frame_of, inner_box, innermost, nested_box};
use super::groups::Grouped;
use super::inline_boxes::{InlineParts, InlineShape};
use super::looks::Backdrop;
use super::{EMU_PER_PT, grid, native, ruled};
use crate::dynamic::{Drawn, Dynamic};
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
    Picture(DeckPicture, Option<Box<folio_core::text::TextImage>>),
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
    pub missing: Option<crate::missing::Missing>,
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

/// Places a slide's free content where Folio's layout of the slide puts it
/// (D-92-2); what layout has no box for goes in the slide's body area: in
/// the right half of it beside body text, else all of it, each item a
/// share of the height. A picture on a step's slide is of its box on the
/// step's page, where `stepped` has it (SPEC §10.4).
#[allow(clippy::too_many_arguments)]
pub(super) fn place(
    slide: &mut DeckSlide,
    free: Vec<Free>,
    body: Frame,
    (boxes, stepped): (&Boxes, Option<&Boxes>),
    (drawings, step): (&Drawings, u32),
    (inline, page): (&InlineParts, Option<usize>),
    scale: (f64, f64),
    render: &mut Render<'_>,
) -> native::Placed {
    // The element each shape it adds shows, for the step planner.
    let mut placed = native::Placed::default();
    placed.shapes.resize(slide.shapes.len(), None);
    placed.behind.resize(slide.behind.len(), None);
    // A step's own boxes over the build's.
    let plain_boxes = boxes;
    let overlaid;
    let boxes = match stepped {
        Some(stepped) => {
            overlaid = boxes
                .iter()
                .chain(stepped.iter())
                .map(|(l, b)| (*l, b.clone()))
                .collect::<Boxes>();
            &overlaid
        }
        None => boxes,
    };
    // Backdrops stand behind their elements' boxes, sharing them with
    // nothing, only where layout set the element on the slide.
    let (backdrops, free): (Vec<Free>, Vec<Free>) = free
        .into_iter()
        .partition(|f| matches!(f.kind, FreeKind::Backdrop(_) | FreeKind::Inline(_)));
    let mut drawn_inline: HashSet<SourceRef> = HashSet::new();
    for item in backdrops {
        if let FreeKind::Backdrop(backdrop) = &item.kind
            && let Some((origin, size, fragment)) = boxes.get(&item.location).map(|own| {
                // Its own where a `:step` rule changes the lines in it.
                let last = last_box(own, plain_boxes.get(&item.location));
                if backdrop.relined { own } else { last }
            })
            && let Some(shape) = backdrop.placed(fragment, frame_of(*origin, *size), render)
        {
            slide.behind.push(shape);
        }
        // An inline box's parts on the slide's page, where its lines set
        // them (all of them on a step's own pages, `None`; none where the
        // slide's page is not known); once for content written twice,
        // whose parts share a node.
        if let FreeKind::Inline(boxed) = &item.kind
            && drawn_inline.insert(boxed.source)
        {
            slide.behind.extend(boxed.shapes(inline, page));
        }
        placed
            .behind
            .resize(slide.behind.len(), Some(item.location));
    }
    if free.is_empty() {
        return placed;
    }
    let area = if slide.body.is_some() {
        Frame {
            x: body.x + body.width / 2,
            width: body.width / 2,
            ..body
        }
    } else {
        body
    };
    // What stands in its element's whole box shares it with nothing.
    let n = free.iter().filter(|f| !f.whole()).count().max(1) as i64;
    let share = area.height / n;
    // Items that share one box, such as the tables and images a
    // component's output gives for one instance, split it into rows.
    let mut sharing: HashMap<Location, (usize, usize)> = HashMap::new();
    for item in free.iter().filter(|f| !f.whole()) {
        sharing.entry(item.location).or_insert((0, 0)).0 += 1;
    }
    let mut next = 0;
    for item in free {
        let i = next;
        next += usize::from(!item.whole());
        let location = item.location;
        placed.note(slide, Some(location));
        // What the build lays out but the step's pages do not, the step
        // hides or leaves out: not drawn.
        // A cell's text goes by its cell, which the step shows, not by the
        // block whose effects it takes, which it may hide.
        if !matches!(item.kind, FreeKind::Cells(_))
            && stepped.is_some_and(|stepped| !stepped.contains_key(&location))
            && plain_boxes.contains_key(&location)
        {
            continue;
        }
        match item.kind {
            FreeKind::Cells(cells) => {
                slide.shapes.extend(cells.placed(boxes, area));
                continue;
            }
            FreeKind::Over(mut backdrop) => {
                if let Some(corners) = backdrop.corners.take() {
                    corners.follow(boxes, &mut backdrop.boxed.radius);
                }
                if let Some((origin, size, fragment)) = boxes.get(&location) {
                    let frame = frame_of(*origin, *size);
                    let shape = backdrop.placed(fragment, frame, render);
                    slide.shapes.extend(shape);
                }
                continue;
            }
            FreeKind::OverInline(boxed) => {
                if drawn_inline.insert(boxed.source) {
                    slide.shapes.extend(boxed.shapes(inline, page));
                }
                continue;
            }
            _ => {}
        }
        let cell = Frame {
            y: area.y + share * i as i64,
            height: share,
            ..area
        };
        let laid = boxes.get(&item.location).map(|(origin, size, fragment)| {
            let frame = frame_of(*origin, *size);
            let (count, seen) = sharing.get_mut(&item.location).expect("counted above");
            let part = frame.height / *count as i64;
            let frame = Frame {
                y: frame.y + part * *seen as i64,
                height: part,
                ..frame
            };
            *seen += 1;
            (frame, *count == 1, fragment)
        });
        // A native drawing as its shapes where layout resolved it and they
        // express it; else, reported, as its picture.
        let kind = match item.kind {
            FreeKind::Dynamic(dynamic) => {
                let drawn: Drawn = dynamic
                    .drawings
                    .iter()
                    .filter_map(|at| {
                        let drawing = drawings
                            .get(&(*at, step))
                            .or_else(|| drawings.get(&(*at, 0)))?;
                        Some((*at, drawing.clone()))
                    })
                    .collect();
                let made = boxes.get(&location).map(|(origin, size, fragment)| {
                    (frame_of(*origin, *size), dynamic.drawing(fragment, &drawn))
                });
                match made {
                    Some((frame, Ok(drawing))) => {
                        // Trimmed to what it draws: its own box is as wide
                        // as its column.
                        if let Some(((x, y), drawing)) = drawing.trimmed() {
                            let scaled = |v: i64, by: f64| (v as f64 * by).round() as i64;
                            slide.shapes.push(Shape::Drawing {
                                frame: Frame {
                                    x: frame.x + scaled(x, scale.0),
                                    y: frame.y + scaled(y, scale.1),
                                    width: scaled(drawing.width, scale.0).max(1),
                                    height: scaled(drawing.height, scale.1).max(1),
                                },
                                drawing: Box::new(drawing),
                            });
                        }
                        continue;
                    }
                    outcome => {
                        if let Some((_, Err(fallback))) = outcome {
                            render.pictures.push(fallback);
                        }
                        FreeKind::Laid {
                            alt: dynamic.alt.clone(),
                            provenance: dynamic.id,
                            math: None,
                        }
                    }
                }
            }
            FreeKind::Native(native) => {
                // The drawing's own box: the innermost of its location, as
                // its block may share it, measured in the whole box, scaled
                // as the block's is.
                // The box of a missing image on a slide too full for its
                // pictures keeps a share of that.
                let share = native.share;
                let own = boxes.get(&location).map(|(origin, size, fragment)| {
                    let frame = frame_of(*origin, *size);
                    let (at, size) = innermost(fragment, location, folio_component::Point::zero())
                        .unwrap_or((folio_component::Point::zero(), fragment.size));
                    let size = folio_component::Size::new(size.width * share, size.height * share);
                    let frame = Frame {
                        x: frame.x + emu(at.x * share * scale.0),
                        y: frame.y + emu(at.y * share * scale.1),
                        width: emu(size.width * scale.0),
                        height: emu(size.height * scale.1),
                    };
                    (frame, size)
                });
                let plain = drawings.get(&(location, 0));
                let resolved = drawings.get(&(location, step)).or(plain);
                let shapes = match &native.missing {
                    Some(missing) => own.map(|(_, size)| {
                        missing
                            .drawing(size, render.exporter.db.layout_cache())
                            .map(Box::new)
                    }),
                    None => plain
                        .zip(resolved)
                        .map(|(plain, resolved)| native.shapes(plain, resolved)),
                };
                match (own, shapes) {
                    (Some((frame, _)), Some(Ok(drawing))) => {
                        slide.shapes.push(Shape::Drawing { frame, drawing });
                        continue;
                    }
                    // No box of its own and nothing to say for it: nothing.
                    (None, _) if native.alt.is_empty() => continue,
                    (_, outcome) => {
                        if let Some(Err(fallback)) = outcome {
                            render.pictures.push(fallback);
                        }
                        FreeKind::Laid {
                            alt: native.alt,
                            provenance: native.id,
                            math: None,
                        }
                    }
                }
            }
            kind => kind,
        };
        match kind {
            // Placed above.
            FreeKind::Backdrop(_)
            | FreeKind::Over(_)
            | FreeKind::OverInline(_)
            | FreeKind::Cells(_)
            | FreeKind::Inline(_) => {}
            // Made a picture above where not shapes.
            FreeKind::Native(_) | FreeKind::Dynamic(_) => {}
            FreeKind::Picture(mut picture, image) => {
                // Fitted to the box layout gives it, where `contain` makes it
                // smaller, at the place `object-position` gives it there.
                let mut placed_at = None;
                if let (Some(image), Some((frame, true, _))) = (&image, &laid) {
                    let size = folio_component::Size::new(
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
                let frame = match laid {
                    _ if placed_at.is_some() => placed_at.expect("a place"),
                    // A picture of another shape than its laid-out box, an
                    // image `contain` fits whole (#1633), centred in it.
                    Some((frame, true, _)) if !same_shape(&picture, frame) => {
                        folio_ooxml::deck::fit(&picture, frame)
                    }
                    Some((frame, true, _)) => frame,
                    Some((frame, false, _)) => folio_ooxml::deck::fit(&picture, frame),
                    None => folio_ooxml::deck::fit(&picture, cell),
                };
                slide.shapes.push(Shape::Picture { frame, picture });
            }
            FreeKind::Table(mut table, cells) => {
                let frame = match laid {
                    Some((frame, _, _)) => {
                        let width = grid::size_tracks(&mut table, &cells, frame, boxes, scale);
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
                slide.shapes.push(Shape::Table { frame, table });
            }
            FreeKind::Group(grouped) => {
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
                } = *grouped;
                // Behind its panels; where it cannot be shapes, its
                // picture behind the placeholders.
                let own = boxes.get(&location).map(|(_, _, fragment)| fragment);
                // The backdrop holds the element's fill, under what it
                // draws, which its panel over it would hide.
                if let Some(backdrop) = &backdrop
                    && own.is_some_and(|own| backdrop.shapes(own).is_some())
                {
                    body_look.fill = None;
                }
                let backdrop = match backdrop.zip(own) {
                    Some((b, own)) => match b.shapes(own) {
                        Some(Ok(drawing)) => Some(drawing),
                        Some(Err(fallback)) => {
                            render.pictures.push(fallback);
                            let frame = boxes.get(&location).map(|(o, s, _)| frame_of(*o, *s));
                            if let Some(picture) =
                                frame.and_then(|frame| b.picture(own, frame, render))
                            {
                                slide.behind.push(picture);
                            }
                            None
                        }
                        None => None,
                    },
                    None => None,
                };
                // The element's whole box, which it shares with nothing it
                // holds. The header's box is the first box of the element's
                // own that layout sets inside it (the header is set first);
                // without one, a quarter of the element's inside its border
                // and padding, and a header without text takes no room.
                let whole = boxes
                    .get(&location)
                    .map(|(origin, size, fragment)| (frame_of(*origin, *size), fragment));
                let keeps_space = header.as_ref().is_some_and(|h| h.keeps_space);
                let headed = keeps_space
                    || header
                        .as_ref()
                        .is_some_and(|h| !h.text.body.paragraphs.is_empty() || !h.cells.is_empty());
                let (frame, header_frame) = match whole {
                    Some((frame, fragment)) if headed => {
                        (
                            frame,
                            inner_box(fragment, location, folio_component::Point::zero())
                                // On a slide scaled to PowerPoint's sizes,
                                // scaled as the element's box is.
                                .map(|(at, size)| Frame {
                                    x: frame.x + emu(at.x * scale.0),
                                    y: frame.y + emu(at.y * scale.1),
                                    width: emu(size.width * scale.0),
                                    height: emu(size.height * scale.1),
                                })
                                .filter(|h| {
                                    h.x >= frame.x
                                        && h.y >= frame.y
                                        && (h.height < frame.height
                                            || keeps_space && h.height == frame.height)
                                        && h.x + h.width <= frame.x + frame.width
                                        && h.y + h.height <= frame.y + frame.height
                                }),
                        )
                    }
                    Some((frame, _)) => (frame, None),
                    None => (cell, None),
                };
                let header_frame = header_frame.unwrap_or_else(|| {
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
                // Its text starts where its first line stands on layout's
                // baseline: in a box without much padding above its top, by
                // the room PowerPoint has above the text (#2007).
                let on_line = |top: i64, of: Frame| {
                    let down = top - of.y;
                    (down < of.height).then_some(down)
                };
                let above = top
                    .and_then(|top| on_line(top, frame))
                    .or(header.is_some().then_some(above));
                // The boxes inside the header and the body, between their own
                // boxes and their text, where layout sets them.
                let found = |path: &[Step]| {
                    let (_, _, fragment) = boxes.get(&location)?;
                    let (at, size) = nested_box(fragment, path)?;
                    Some(Frame {
                        x: frame.x + emu(at.x * scale.0),
                        y: frame.y + emu(at.y * scale.1),
                        width: emu(size.width * scale.0),
                        height: emu(size.height * scale.1),
                    })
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
                    if laid.is_empty() && head.cells.is_empty() {
                        let above = head.top.and_then(|top| on_line(top, header_frame));
                        let text = head.text.body;
                        let look = &head.look;
                        panels.extend(look.text_panels(header_frame, above, text, &mut lines));
                    } else {
                        let text = (head.text, head.cells);
                        let at = header_frame;
                        panels.extend(laid.panels(&head.look, at, None, text, found, &mut lines));
                    }
                }
                let ruled = own
                    .and_then(|own| {
                        ruled::note(&ruled, own, render);
                        ruled::drawing(&ruled, own, &name, &slots)
                    })
                    .map(|drawing| (ruled::under_text(&mut panels), drawing));
                slide.shapes.push(Shape::Group {
                    frame,
                    name,
                    panels,
                    lines,
                    backdrop,
                    ruled,
                });
            }
            FreeKind::Laid {
                alt,
                provenance,
                math,
            } => {
                let (frame, shape) = match laid.and_then(|(frame, _, fragment)| {
                    render
                        .exporter
                        .export(fragment, &alt)
                        .map(|image| (frame, image))
                }) {
                    Some((frame, image)) => (
                        frame,
                        Shape::Picture {
                            frame,
                            picture: DeckPicture {
                                image,
                                width: frame.width,
                                height: frame.height,
                                alt,
                                provenance,
                                clip: None,
                            },
                        },
                    ),
                    None => (
                        cell,
                        Shape::Text {
                            frame: cell,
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
                    ),
                };
                match math {
                    // A display formula, editable in PowerPoint, its picture
                    // where `a14:m` is not read (SPEC §8.3).
                    Some(body) => slide.shapes.push(Shape::Math {
                        frame,
                        body: math_tabs(*body, frame),
                        fallback: Box::new(shape),
                    }),
                    None => slide.shapes.push(shape),
                }
            }
        }
    }
    placed.note(slide, None);
    placed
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
