//! The objects of a flow: those in the lines of paragraphs, and displays and
//! other sized content that stand as blocks.

use std::hash::Hash;
use std::sync::Arc;

use ecow::EcoVec;
use folio_component::{Abs, FragmentItem, Location, PictureLine, Point, Size, Stroke, Value};

use super::notes::Note;
use super::placeholder::Placeholder;
use crate::layout::cache::Cache;
use crate::layout::math::{Display, InRow, Lead, LineFit, Maths, display_content, laid_image};
use crate::layout::overlay::Spare;
use crate::layout::paragraph::{ObjectMetrics, PicturePlace};
use crate::text::{TextImage, TextObject};

/// An object of a paragraph: where it is, the element instance it stands
/// for, and its size, if it has one.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct InlineObject {
    /// Where its character is in the paragraph's text.
    pub at: usize,
    /// The element instance.
    pub location: Location,
    /// Its size; `None` for an object whose content is not laid out yet.
    pub metrics: Option<ObjectMetrics>,
    /// What it draws, from the start of its baseline: a chunk of an inline
    /// formula or an image. `None` for an object drawn as its box.
    pub content: Option<EcoVec<(Point, FragmentItem)>>,
    /// For an image, the image, which is sized again in lines of another
    /// width, as its size can depend on theirs.
    pub image: Option<TextImage>,
    /// For an image whose file does not exist, what draws the box in its
    /// place (SPEC §7.2, #1341).
    pub placeholder: Option<Arc<Placeholder>>,
    /// For a drawing or a slide's picture whose size its lines' width
    /// sets, what sizes it again as an image is (#1866).
    pub fit: Option<Arc<LineFit>>,
    /// For a picture, the lines it was last sized in, for a `fit` as
    /// [`LineFit::unindented`] gives them; `None` before its paragraph's
    /// line is known.
    pub line: Option<PictureLine>,
    /// Whether it keeps its size and `line` in any lines ([`Self::hold`]).
    pub held: bool,
    /// For a drawing in a block as wide as its content (`width:
    /// fit-content`), how much wider than its lines those are that `fit`
    /// takes a part of, which fill the width there is around the block
    /// (D-1866-1).
    pub beyond: Abs,
    /// Whether it is a drawing (SPEC §9).
    pub drawing: bool,
    /// Whether it is a render template's drawing, which decorates its
    /// element: drawn as an artifact, its tick numbers included (SPEC
    /// §5.3).
    pub decorative: bool,
}

impl InlineObject {
    /// Object `object` of a paragraph, as `maths` sized it before its
    /// paragraph's line was known ([`Self::resized`]).
    pub(in crate::layout) fn of(object: &TextObject, maths: &Maths) -> Self {
        let laid = maths.object(object);
        Self {
            at: object.at,
            location: object.location,
            metrics: laid.as_ref().map(|(m, _)| *m),
            content: laid.map(|(_, items)| items.clone()),
            image: object.image.clone(),
            placeholder: maths.placeholder(object),
            fit: maths.fit(object).cloned(),
            line: None,
            held: false,
            beyond: Abs::zero(),
            drawing: object.drawing.is_some(),
            decorative: object.drawing.as_ref().is_some_and(|d| d.decorative),
        }
    }

    /// Whether its size can depend on the width of its lines.
    pub(super) fn follows_line(&self) -> bool {
        self.image.is_some() || self.fit.is_some()
    }

    /// Whether it is a picture or drawing.
    pub(super) fn is_picture(&self) -> bool {
        self.image.is_some() || self.drawing
    }

    /// The object in lines `line` wide, in a paragraph whose first line is
    /// indented by `indent`: an image is sized again, and a drawing or a
    /// slide's picture that takes a part of them, as their size can depend
    /// on theirs; any other object is as it was.
    pub(in crate::layout) fn resized(&self, line: Abs, indent: Abs, cache: &Cache) -> Self {
        if let Some(fit) = &self.fit {
            let width = line;
            let line = line + self.beyond;
            let mut sized = PictureLine::new(fit.unindented(line, indent));
            let mut laid = fit.at(line, indent, cache);
            // The block is no wider than there is room for.
            if self.beyond > Abs::zero()
                && laid.metrics.width > width
                && let Some(least) = fit.line_of(width)
                && least < line
            {
                sized = sized.sized(least);
                laid = fit.at(least, indent, cache);
            }
            return Self {
                metrics: Some(laid.metrics),
                content: Some(laid.items),
                line: Some(sized),
                ..self.clone()
            };
        }
        let Some(image) = &self.image else {
            return self.clone();
        };
        let laid = laid_image(image, self.location, line, indent, place_of(self));
        Self {
            metrics: Some(laid.metrics),
            content: Some(match &self.placeholder {
                Some(placeholder) => placeholder.items(laid.metrics, cache),
                None => laid.items,
            }),
            line: match self.held {
                true => self.line,
                false => Some(PictureLine::new(line)),
            },
            ..self.clone()
        }
    }
}

impl InlineObject {
    /// Keeps a picture whose width is a part of its lines' at the size it
    /// has, in any lines, or makes it `most` wide where it is wider.
    pub(super) fn hold(&mut self, most: Abs, cache: &Cache) {
        let Some(width) = self.metrics.map(|m| m.width) else {
            return;
        };
        self.held = true;
        if let Some(image) = &mut self.image {
            image.width = Value::Length(width.min(most));
        } else if let Some(fit) = self.fit.take()
            && width > most
            && let Some(line) = fit.line_of(most)
        {
            let laid = fit.at(line, Abs::zero(), cache);
            self.metrics = Some(laid.metrics);
            self.content = Some(laid.items);
            self.line = self.line.map(|l| l.sized(line));
        }
    }
}

/// Where the own points of the picture `object` is are, whatever its size.
fn place_of(object: &InlineObject) -> Option<PicturePlace> {
    object.metrics?.place
}

/// The sizes of a paragraph's objects as the paragraph builder reads them:
/// zero for an object without a size, which adds nothing to its line.
pub(in crate::layout) fn object_metrics(objects: &[InlineObject]) -> EcoVec<ObjectMetrics> {
    objects
        .iter()
        .map(|o| o.metrics.unwrap_or_default())
        .collect()
}

/// A block of content that is not text, such as a display or an image,
/// sized by the stage that lays it out (SPEC §7.2, §8.2): the content of
/// the block that holds it, placed at the start of the block's content.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct BlockObject {
    /// Its size.
    pub size: Size,
    /// The element instance it is the content of.
    pub location: Location,
    /// What it draws, from its top-left corner: a display. `None` for a
    /// box drawn as such.
    pub content: Option<EcoVec<(Point, FragmentItem)>>,
    /// The baselines of its first and last lines, from its top; `None` for
    /// a box, whose baseline is its bottom.
    pub baselines: Option<(Abs, Abs)>,
    /// For a display, what lays it out again in a region of another width.
    pub display: Option<DisplayAt>,
    /// For a display, and for a blank leaf at an end of hidden content that
    /// one stands at: the room it takes above it and below it where another
    /// is next to it there (SPEC §8.2, D-1981-1).
    pub in_row: (Option<InRow>, Option<InRow>),
    /// For hidden content, the baseline that its first line shares with the
    /// other cells of its row, from the top ([`row_baseline`](super::band::row_baseline)).
    pub first: Option<Abs>,
    /// For a ruled line of a block (SPEC §6.3), the rule drawn at its foot
    /// across the content of its block.
    pub rule: Option<Stroke>,
    /// For a blank leaf of hidden content (SPEC §6.3), the notes of the
    /// footnotes anchored in what it stands for, blank: the page builder
    /// places them at the foot of its page, where they keep the space
    /// the notes would take.
    pub notes: EcoVec<Arc<Note>>,
    /// For a blank line below what lies over a space whose lines the
    /// region sets anew (`display: overlay`, SPEC §6.3), what sizes it.
    pub spare: Option<Spare>,
}

/// A display as a block object: the display, its font size, and the width
/// of the content of its block in a region of the body's width.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct DisplayAt {
    pub display: Arc<Display>,
    pub size: Abs,
    pub width: Abs,
    /// The markers set beside it, where it starts an element with one.
    pub lead: Option<Arc<Lead>>,
}

impl BlockObject {
    /// The object in a region `width` wide, for one laid out for the
    /// body's width `body`: a display is centred, and its numbers placed,
    /// in its block's content at that width.
    pub(in crate::layout) fn at_width(object: &Arc<Self>, body: Abs, width: Abs) -> Arc<Self> {
        match &object.display {
            Some(at) if width != body => {
                let content = display_content(
                    &at.display,
                    at.width + (width - body),
                    at.size,
                    at.lead.as_deref(),
                );
                Arc::new(Self {
                    size: content.size,
                    content: Some(content.items),
                    baselines: Some(content.baselines),
                    ..(**object).clone()
                })
            }
            _ => object.clone(),
        }
    }
}
