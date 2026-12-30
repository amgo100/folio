//! Figures: their images, their captions, and what stands in the margin.

use std::collections::HashSet;

use ecow::eco_format;
use folio_component::{Abs, ImageFormat, Location, Mapping, Value};
use folio_core::db::Db;
use folio_core::diag::{self, Diagnostic};
use folio_core::text::{Collected, CollectedParagraph, TableRole, TextBlock, TextFlow, TextObject};
use folio_ooxml::deck::{DeckPicture, DeckSlide, Frame, Shape, TextBody, TextStyle};
use folio_ooxml::media::Image;
use folio_syntax::Span;

use super::EMU_PER_PT;
use super::cx::Cx;
use super::extents::has_words;
use super::fit::{Fitting, INSET_X, INSET_Y, MIN_SCALE, Overflow, WARN_SCALE, shrinking};
use super::lines::{SINGLE, stretches};
use super::place::{Free, FreeKind};
use super::styles::ThemeFonts;
use crate::office_shapes::emu;

/// Whether a block or what it holds has text of its own, not only images.
pub(super) fn holds_text(block: &TextBlock, collected: &Collected) -> bool {
    block.children.iter().any(|child| match child {
        TextFlow::Paragraph(index) => collected.paragraphs[*index]
            .paragraph
            .text
            .chars()
            .any(|c| !c.is_whitespace() && c != '\u{FFFC}'),
        TextFlow::Block(child) => holds_text(child, collected),
    })
}

/// Whether an object's image goes in no picture placeholder: the box of a
/// missing one, and a camera, which PowerPoint shows live.
fn in_no_placeholder(object: &TextObject) -> bool {
    object.placeholder.is_some() || object.image.as_ref().is_some_and(|image| image.camera)
}

/// Whether a block holds text or formulas.
pub(super) fn holds_words(block: &TextBlock, collected: &Collected) -> bool {
    block.children.iter().any(|child| match child {
        TextFlow::Paragraph(index) => {
            let paragraph = &collected.paragraphs[*index];
            let mut text = paragraph.paragraph.text.chars();
            text.any(|c| !c.is_whitespace() && c != '\u{FFFC}')
                || paragraph.objects.iter().any(|o| o.math.is_some())
        }
        TextFlow::Block(child) => holds_words(child, collected),
    })
}

/// The caption of a figure whose picture is in a picture placeholder, which
/// stands in a text box of its own under the picture, inside the
/// placeholder's area (SPEC §11.3, D-1734-1).
pub(super) struct Caption {
    /// Its block.
    pub location: Location,
    pub body: TextBody,
    /// Its paragraphs, by their index in the build's text.
    pub paragraphs: Vec<usize>,
    pub align: Option<folio_ooxml::deck::Align>,
    /// Its picture, by its place among the slide's.
    pub picture: usize,
}

impl Caption {
    /// Sets it on its slide under its picture, which is fitted in what it
    /// leaves of the placeholder's area, at least half. Gives how much of
    /// the height its text needs it then has, where that is not all.
    pub(super) fn set<'l>(
        mut self,
        slide: &mut DeckSlide,
        lines: impl Fn(usize) -> Option<(&'l str, &'l folio_core::layout::ParagraphLayout)>,
        fitting: Fitting,
    ) -> Option<f64> {
        use folio_ooxml::deck::Align;
        let (picture, area) = slide.pictures.get_mut(self.picture)?;
        let whole = *area;
        // In line with the picture's side its text is aligned to.
        let under = |room: i64| {
            let area = Frame {
                height: whole.height - room,
                ..whole
            };
            let picture = folio_ooxml::deck::fit(picture, area);
            let (left, right) = (whole.x, whole.x + whole.width);
            let (left, right) = match self.align {
                Some(Align::Center) => (left, right),
                Some(Align::End) => (left, picture.x + picture.width + INSET_X),
                _ => (picture.x - INSET_X, right),
            };
            let frame = Frame {
                x: left,
                y: picture.y + picture.height,
                width: right - left,
                height: room,
            };
            (area, frame)
        };
        // A smaller picture may leave the text less width, so it is measured
        // again until its room holds.
        let mut needed = 0;
        let mut room = 0;
        for _ in 0..4 {
            let more = self.height(under(room).1.width, &lines);
            if more <= needed {
                break;
            }
            needed = more;
            room = needed.min(whole.height / 2);
        }
        let (left, frame) = under(room);
        *area = left;
        let tall = |h: i64| (h - 2 * INSET_Y).max(0) as f64;
        let ratio = (needed > room).then(|| tall(room) / tall(needed).max(1.0));
        if fitting.overflow != Overflow::Error {
            self.body.shrink = ratio.map(|ratio| shrinking(ratio, SINGLE));
        }
        // A text box takes no alignment from a placeholder.
        for paragraph in &mut self.body.paragraphs {
            paragraph.align = paragraph.align.or(self.align);
        }
        slide.shapes.push(Shape::Text {
            frame,
            body: self.body,
        });
        ratio
    }

    /// How tall its text box is at a width, by its lines in Folio's layout.
    fn height<'l>(
        &self,
        width: i64,
        lines: &impl Fn(usize) -> Option<(&'l str, &'l folio_core::layout::ParagraphLayout)>,
    ) -> i64 {
        let width = (width - 2 * INSET_X).max(1) as f64 / EMU_PER_PT;
        let tall: f64 = self
            .paragraphs
            .iter()
            .filter_map(|&index| {
                let (text, laid) = lines(index)?;
                // By the length of their text, which PowerPoint may set a
                // little wider: no more lines than in layout where each of
                // those fits, else no fewer.
                let mut count = 0.0;
                for stretch in stretches(text, &laid.lines) {
                    let own = stretch.len() as f64;
                    let widest = stretch.iter().copied().fold(0.0, f64::max);
                    let long = 1.05 * stretch.iter().sum::<f64>() / width;
                    count += match widest <= width {
                        true => (long + 0.15).ceil().min(own),
                        false => long.ceil().max(own),
                    };
                }
                let line = laid.lines.iter().map(|l| emu(l.ascent + l.descent) as f64);
                Some(count * LINE_ROOM * line.fold(0.0, f64::max))
            })
            .sum();
        tall.round() as i64 + 2 * INSET_Y
    }
}

/// Reports a caption that needs more than its share of its placeholder's
/// area, of which it has `ratio`, as other text too long for its place is.
pub(super) fn report_long_caption(db: &dyn Db, ratio: f64, fitting: Fitting, span: Span) {
    let shrunk = shrinking(ratio, SINGLE);
    let scale = shrunk.font_scale;
    // PowerPoint's smallest text, at its closest lines, is still too tall.
    let lines = 1.0 - f64::from(shrunk.line_reduction) / 100_000.0;
    let too_long = ratio < MIN_SCALE * lines;
    let diagnostic = if fitting.overflow == Overflow::Error {
        Diagnostic::error(
            span,
            "a caption on this slide does not fit under its picture in the picture placeholder",
        )
        .with_hint("shorten it, or set `slide-overflow: shrink` on the slide (SPEC §11.3)")
        .with_code("pptx-slide-overflow")
    } else if too_long {
        Diagnostic::warning(
            span,
            "a caption on this slide does not fit under its picture in PowerPoint, even at the \
             smallest size PowerPoint shrinks text to",
        )
        .with_hint("shorten it, or make the area `picture` taller in its `slide-layout`")
        .with_code("pptx-slide-overflow")
    } else if f64::from(scale) / 100_000.0 < WARN_SCALE {
        Diagnostic::warning(
            span,
            eco_format!(
                "a caption on this slide is shrunk to {}% of its size to fit under its picture \
                 in PowerPoint",
                scale / 1_000,
            ),
        )
        .with_hint("shorten it, or make the area `picture` taller in its `slide-layout`")
        .with_code("pptx-slide-shrunk")
    } else {
        return;
    };
    diag::report(db, diagnostic);
}

/// How tall a line of PowerPoint's single spacing is at most, as a share of
/// a line of the same text in Folio's layout without its leading.
const LINE_ROOM: f64 = 1.2;

/// The paragraphs a block holds itself, by their index in the build's text.
pub(super) fn paragraphs_of(block: &TextBlock) -> impl Iterator<Item = usize> + '_ {
    block.children.iter().filter_map(|child| match child {
        TextFlow::Paragraph(index) => Some(*index),
        TextFlow::Block(_) => None,
    })
}

impl<'a> Cx<'a> {
    /// Writes the margin notes anchored in a paragraph, each a shape of its
    /// own (SPEC §7.6).
    pub(super) fn margin_notes(
        &mut self,
        paragraph: &CollectedParagraph,
        base: &TextStyle,
        fonts: &ThemeFonts,
        body: &mut TextBody,
        free: &mut Vec<Free>,
    ) {
        let collected = self.collected;
        let paused = self.paused_from(paragraph);
        for anchor in &paragraph.notes {
            // PowerPoint has no footnotes: an easy-to-edit slide has them at
            // its foot (SPEC §11.5), where another leaves them out.
            let foot = self.plain.is_some();
            let note = collected.notes.get(anchor.note);
            let Some(note) = note.filter(|n| n.margin || foot) else {
                continue;
            };
            if foot || (self.gathered.owners.is_some() && !self.walk.in_cell) {
                // One after a pause waits for its step, as the text there
                // does.
                let waits = paused.is_some_and(|from| anchor.range.start >= from);
                self.walk.hiding += u32::from(waits);
                match foot {
                    true => self.plain_note(note, base, fonts),
                    false => self.block(note, base, fonts, 0, body, free, true),
                }
                self.walk.hiding -= u32::from(waits);
            } else {
                self.warn_once(
                    "note-left-out",
                    note.span,
                    "PowerPoint gets no margin note from inside a table, a title or a grouped \
                     element, so the slide leaves it out"
                        .into(),
                );
            }
        }
    }

    /// Writes what stands in the margin beside an element written as a
    /// picture, which the picture leaves out: the margin notes anchored in
    /// it, and the blocks in the margin it holds.
    pub(super) fn beside_picture(
        &mut self,
        block: &'a TextBlock,
        base: &TextStyle,
        fonts: &ThemeFonts,
        body: &mut TextBody,
        free: &mut Vec<Free>,
    ) {
        for child in &block.children {
            match child {
                TextFlow::Paragraph(index) => {
                    let paragraph = &self.collected.paragraphs[*index];
                    self.margin_notes(paragraph, base, fonts, body, free);
                }
                TextFlow::Block(child) if child.margin => {
                    self.block(child, base, fonts, 0, body, free, true);
                }
                TextFlow::Block(child) => self.beside_picture(child, base, fonts, body, free),
            }
        }
    }

    /// Whether no block around a figure on its slide draws a box, holds its
    /// text in a shape of its own or is written as something else in its
    /// place, which its caption would leave.
    pub(super) fn stands_free(&self, figure: &TextBlock) -> bool {
        let mut at = self.parents.get(&figure.location).copied();
        // A tree, so the walk ends at the root; bounded all the same.
        for _ in 0..=self.parents.len() {
            let Some(here) = at else { break };
            if let Some(block) = self.blocks.get(&here).copied() {
                if self.box_of(block).is_slide() {
                    break;
                }
                if block.table.is_some()
                    || block.backdrop.is_some()
                    || self.boxed_ever(block)
                    || self.grouped_header(block).is_some()
                    || self.grouped_as(block).is_some()
                    || self.doc.shaped.contains(&here)
                    || self.doc.exports.is_some_and(|e| e.get(&here).is_some())
                    || matches!(
                        self.mapping(&here),
                        Some(Mapping::Picture | Mapping::Placeholder)
                    )
                {
                    return false;
                }
            }
            at = self.parents.get(&here).copied();
        }
        true
    }

    /// Gives back the room of a placeholder's image in a line that holds an
    /// image no placeholder does
    /// ([`Matching::roomless`](super::cx::Matching::roomless)).
    pub(super) fn keep_shared_rooms(&mut self, block: &TextBlock) {
        for child in &block.children {
            match child {
                TextFlow::Paragraph(index) => {
                    let objects = self.collected.paragraphs[*index].objects.iter();
                    let images: Vec<Location> = objects
                        .filter(|o| o.image.is_some())
                        .map(|o| o.location)
                        .collect();
                    if images.iter().any(|l| !self.matched.roomless.contains(l)) {
                        self.matched.roomless.retain(|l| !images.contains(l));
                    }
                }
                TextFlow::Block(child) => self.keep_shared_rooms(child),
            }
        }
    }

    /// The missing images and cameras of a block among those at `at`.
    pub(super) fn missing_in(
        &self,
        block: &TextBlock,
        at: &HashSet<Location>,
    ) -> Vec<&'a TextObject> {
        let mut out = Vec::new();
        for child in &block.children {
            match child {
                TextFlow::Paragraph(index) => {
                    let objects = self.collected.paragraphs[*index].objects.iter();
                    out.extend(
                        objects.filter(|o| in_no_placeholder(o) && at.contains(&o.location)),
                    );
                }
                TextFlow::Block(child) => out.extend(self.missing_in(child, at)),
            }
        }
        out
    }

    /// The images of a block that stand in a grid's cell, in it or around it
    /// (`inside`), which a table would leave out.
    pub(super) fn cell_images(&self, block: &TextBlock, inside: bool, out: &mut HashSet<Location>) {
        let inside = inside || matches!(block.table, Some(TableRole::Cell(_)));
        for child in &block.children {
            match child {
                TextFlow::Paragraph(index) if inside => {
                    let objects = self.collected.paragraphs[*index].objects.iter();
                    out.extend(objects.filter(|o| o.image.is_some()).map(|o| o.location));
                }
                TextFlow::Paragraph(_) => {}
                TextFlow::Block(child) => self.cell_images(child, inside, out),
            }
        }
    }

    /// Whether the body writes what a block holds, not its component's own
    /// output, a picture of it or its name.
    pub(super) fn writes_text(&self, block: &TextBlock) -> bool {
        self.doc
            .exports
            .is_none_or(|e| e.get(&block.location).is_none())
            && !matches!(
                self.mapping(&block.location),
                Some(Mapping::Picture | Mapping::Placeholder)
            )
    }

    /// Whether a figure holds anything but images outside its parts, such
    /// as its caption: words beside an image, a formula, a drawing, in a
    /// grid's cells or not.
    /// A footnote's mark is not enough, as a slide gets no footnotes.
    pub(super) fn holds_more(&self, figure: &TextBlock) -> bool {
        figure.children.iter().any(|child| match child {
            TextFlow::Paragraph(index) => {
                let paragraph = &self.collected.paragraphs[*index];
                let notes = &paragraph.notes;
                let marks = |at: usize| notes.iter().any(|n| n.range.contains(&at));
                let mut text = paragraph.paragraph.text.char_indices();
                text.any(|(at, c)| !c.is_whitespace() && c != folio_text::OBJECT && !marks(at))
                    // The box of a missing image or a camera, which no
                    // placeholder of a layout holds, stands with the text
                    // (#1341).
                    || (paragraph.objects.iter())
                        .any(|o| o.image.is_none() || in_no_placeholder(o))
                    || (notes.iter())
                        .any(|n| self.collected.notes.get(n.note).is_some_and(|n| n.margin))
            }
            TextFlow::Block(child) => {
                child.part.is_none()
                    && (child.margin
                        // The caption of a figure in this one.
                        || child.children.iter().any(|c| match c {
                            TextFlow::Block(c) => {
                                c.part.is_some() && holds_words(c, self.collected)
                            }
                            TextFlow::Paragraph(_) => false,
                        })
                        || self.holds_more(child)
                        || self.doc.formulas.display(child.location).is_some())
            }
        })
    }

    /// Whether a block stands in one of `figures`.
    pub(super) fn stands_in_one(&self, block: Location, figures: &[Location]) -> bool {
        // A tree, so the walk ends at the root; bounded all the same.
        std::iter::successors(self.parents.get(&block), |l| self.parents.get(l))
            .take(self.parents.len())
            .any(|l| figures.contains(l) && self.blocks.contains_key(l))
    }

    /// The paragraph that holds `image` and nothing else, where it is one of
    /// the slide's `blocks` or in a step control among them.
    pub(super) fn paragraph_of(&self, image: Location, blocks: &[Location]) -> Option<Location> {
        // Past a step control in the paragraph.
        let mut around = std::iter::successors(self.parents.get(&image), |l| self.parents.get(l));
        let at = *around.find(|l| self.blocks.contains_key(l))?;
        let [TextFlow::Paragraph(index)] = &self.blocks.get(&at)?.children[..] else {
            return None;
        };
        let paragraph = &self.collected.paragraphs[*index];
        if has_words(&paragraph.paragraph.text) || paragraph.objects.len() != 1 {
            return None;
        }
        let is = |l: &Location, names: &[&str]| {
            let name = self.blocks.get(l).map(|block| &block.element);
            name.is_some_and(|n| n.namespace.is_none() && names.contains(&n.name.as_str()))
        };
        // A tree, so the walk ends at the root.
        let mut top = Some(&at).filter(|l| is(l, &["paragraph"]))?;
        while !blocks.contains(top) {
            top = (self.parents.get(top)).filter(|l| is(l, &["only", "uncover", "alert"]))?;
        }
        Some(at)
    }

    /// Whether a block stands in a grid's cell.
    pub(super) fn stands_in_cell(&self, block: &TextBlock) -> bool {
        let mut at = self.parents.get(&block.location);
        // A tree, so the walk ends at the root; bounded all the same.
        for _ in 0..=self.parents.len() {
            let Some(here) = at else { break };
            let holds = self.blocks.get(here);
            if holds.is_some_and(|b| matches!(b.table, Some(TableRole::Cell(_)))) {
                return true;
            }
            at = self.parents.get(here);
        }
        false
    }

    /// The parts of a figure that are its caption, where they can stand in a
    /// text box of their own: paragraphs of text and formulas, without
    /// boxes, pictures or margin notes, which layout places on its own page.
    pub(super) fn caption_of(&self, figure: &'a TextBlock) -> Vec<&'a TextBlock> {
        let parts: Vec<&TextBlock> = figure
            .children
            .iter()
            .filter_map(|child| match child {
                TextFlow::Block(part) if part.part.is_some() => Some(part),
                _ => None,
            })
            .filter(|part| holds_words(part, self.collected))
            .collect();
        // The figure leaves the text whole, so all it holds has to be here.
        let elsewhere = self.holds_more(figure);
        let plain = |part: &&TextBlock| {
            part.backdrop.is_none()
                && self.boxed_in_style(part, &part.style).is_none()
                && paragraphs_of(part).count() == part.children.len()
                && paragraphs_of(part).all(|index| {
                    let paragraph = &self.collected.paragraphs[index];
                    let mut notes = paragraph.notes.iter();
                    paragraph.boxes.is_empty()
                        && paragraph.objects.iter().all(|o| o.math.is_some())
                        && !notes.any(|n| {
                            let note = self.collected.notes.get(n.note);
                            note.is_some_and(|note| note.margin)
                        })
                })
        };
        match !elsewhere && parts.iter().all(plain) {
            true => parts,
            false => Vec::new(),
        }
    }

    /// The text of a figure's caption ([`Self::caption_of`]), formatted
    /// directly, as it is no placeholder's.
    pub(super) fn caption(
        &mut self,
        parts: &[&'a TextBlock],
        fonts: &ThemeFonts,
        free: &mut Vec<Free>,
    ) -> TextBody {
        let owners = self.gathered.owners.take();
        let grouping = std::mem::replace(&mut self.grouping.on, true);
        let mut body = TextBody::default();
        for part in parts {
            self.block(
                part,
                &TextStyle::default(),
                fonts,
                0,
                &mut body,
                free,
                false,
            );
        }
        self.gathered.owners = owners;
        self.grouping.on = grouping;
        body
    }

    /// The images of a block's paragraphs, as pictures.
    pub(super) fn images(&mut self, block: &TextBlock, out: &mut Vec<(Location, DeckPicture)>) {
        for child in &block.children {
            match child {
                TextFlow::Paragraph(index) => {
                    let paragraph = &self.collected.paragraphs[*index];
                    for object in &paragraph.objects {
                        if let Some(image) = &object.image
                            && !in_no_placeholder(object)
                            && let Some(picture) = self.picture(object.span, object.location, image)
                        {
                            out.push((object.location, picture));
                        }
                    }
                }
                TextFlow::Block(child) => self.images(child, out),
            }
        }
    }

    /// What an object's image is on a slide: a picture, or the box of a
    /// missing one.
    pub(super) fn free_image(
        &mut self,
        object: &TextObject,
        fonts: &ThemeFonts,
    ) -> Option<FreeKind> {
        if object.placeholder.is_some() {
            // That of a video without a poster is a picture too, as
            // PowerPoint plays a video in nothing else.
            if self.doc.videos.contains_key(&object.location) {
                let alt = object.image.as_ref()?.alt.as_deref();
                return Some(FreeKind::Laid {
                    alt: alt.unwrap_or("").to_owned(),
                    provenance: self.id(object.span, object.location),
                    math: None,
                });
            }
            let missing = self.missing(object, fonts)?;
            return Some(FreeKind::Native(Box::new(missing)));
        }
        let image = object.image.as_ref()?;
        let picture = self.picture(object.span, object.location, image)?;
        Some(FreeKind::Picture(picture, Some(Box::new(image.clone()))))
    }

    pub(super) fn picture(
        &mut self,
        span: Span,
        location: Location,
        image: &folio_core::text::TextImage,
    ) -> Option<DeckPicture> {
        let loaded = &image.loaded;
        let bytes = loaded.image.bytes().to_vec();
        let upright = loaded.image.orientation() == folio_component::Orientation::Normal;
        let stored = match loaded.image.format() {
            ImageFormat::Png => Image::Png(bytes),
            ImageFormat::Jpeg if upright => Image::Jpeg(bytes),
            other => match self.render.exporter.image(&loaded.image, loaded.size) {
                Some(image) => image,
                None => {
                    self.warn_once(
                        "image-format",
                        span,
                        eco_format!(
                            "this {} image cannot be converted for PowerPoint, so it is left out",
                            other.name()
                        ),
                    );
                    return None;
                }
            },
        };
        let id = self.id(span, location);
        // Its box's shape, as layout gives it (`aspect-ratio`), and how the
        // box crops and rounds it (#1633); the frame it is fitted to is
        // its laid-out box.
        let shape =
            folio_core::layout::image_size(image, loaded.size.width.max(Abs::pt(1.0)), Abs::zero());
        let crate::office_shapes::OfficePicture { size, clip, .. } =
            crate::office_shapes::picture_clip(image, shape);
        Some(DeckPicture {
            image: stored,
            width: emu(size.width),
            height: emu(size.height),
            alt: image.alt.as_deref().unwrap_or("").to_owned(),
            provenance: id,
            clip,
            camera: image.camera,
        })
    }

    /// The width a picture keeps in its line's text on a slide, as Folio's
    /// layout sizes it, where it stands among words (an icon, D-1642-3):
    /// `None` for a picture alone in its paragraph, such as a figure's, and
    /// for one sized by a share of the line or by its natural width that
    /// layout sets beside no words ([`super::extents::widths_beside_words`]).
    pub(super) fn in_text_width(
        &self,
        text: &str,
        at: Location,
        image: &folio_core::text::TextImage,
    ) -> Option<Abs> {
        if !has_words(text) {
            return None;
        }
        match &image.width {
            Value::Length(width) => Some(*width),
            _ => self.doc.widths.get(&at).copied(),
        }
    }
}
