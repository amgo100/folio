//! Content measured before it is set: the widths and heights of blocks.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;

use folio_component::{Abs, Location, Name, Scalar, Value};

use super::super::Flow;
use super::super::boxes::child_box;
use super::{BuildCx, Builder};
use crate::layout::grid::Measurer;
use crate::layout::master::BlockBox;
use crate::layout::{FaceMetrics, input_with};
use crate::text::{TextBlock, TextFlow, TextParagraph};

/// What the box of measured content leaves out (SPEC §6.3).
#[derive(Copy, Clone)]
pub(super) enum Bare {
    /// Its `min-height`, so that only its content counts, which answer
    /// space scales.
    MinHeight,
    /// What a break inside it costs, which the hidden block that holds the
    /// blank leaves adds itself.
    Keeps,
}

impl Builder<'_> {
    /// The max-content width of `block`, with its padding and borders, in
    /// a width `available` wide, which `fit-content` sizes it by (SPEC
    /// §7.2, D-1632-1): measured as the lines query measures it, so that
    /// its box is the one its paragraphs were broken in
    /// ([`slots_with`](super::super::slots::slots_with)), the content that
    /// hidden content and space leave
    /// out measured as the variant that shows it does (SPEC §6.3).
    pub(super) fn max_content(&self, block: &TextBlock, available: Abs) -> Abs {
        let block = &*self.with_measured(block);
        // A drawing takes its part of the lines that fill the width there
        // is, as it does once the block is made as wide as its content
        // ([`InlineObject::beyond`]).
        let mut filled = HashMap::new();
        if self.cx.sizes.maths.fitted().next().is_some() {
            self.filled(block, (Abs::zero(), available), &mut filled);
        }
        self.measurer(&|i| filled.get(&i).copied(), |measurer| {
            measurer.block_measures(block, available).max
        })
    }

    /// `block` with the content that its hidden content and spaces leave
    /// out, by which tables and `fit-content` are sized (SPEC §6.3).
    pub(super) fn with_measured<'b>(&self, block: &'b TextBlock) -> Cow<'b, TextBlock> {
        let spaces: HashMap<(Location, Option<Name>), &TextBlock> = self
            .cx
            .text
            .spaces
            .iter()
            .filter_map(|s| Some(((s.location, s.part.clone()), s.measure.as_ref()?)))
            .collect();
        match spaces.is_empty() {
            true => Cow::Borrowed(block),
            false => Cow::Owned(crate::layout::with_measured(block, &spaces)),
        }
    }

    /// `paragraph` with the images that are made smaller as wide as they are
    /// then.
    fn with_smaller<'b>(&self, paragraph: &'b TextParagraph) -> Cow<'b, TextParagraph> {
        let Some(widths) = &self.smaller else {
            return Cow::Borrowed(paragraph);
        };
        let mut paragraph = paragraph.clone();
        for object in paragraph.objects.make_mut() {
            if let (Some(image), Some(&width)) = (&mut object.image, widths.get(&object.location)) {
                image.width = Value::Length(width);
            }
        }
        Cow::Owned(paragraph)
    }

    /// What `f` measures with a measurer as the lines query's, the drawings
    /// that take a part of their line sized in the lines whose width `line`
    /// gives by paragraph.
    pub(super) fn measurer<T>(
        &self,
        line: &dyn Fn(usize) -> Option<Abs>,
        f: impl FnOnce(&mut Measurer<'_>) -> T,
    ) -> T {
        let text = self.cx.text;
        let maths = self.cx.sizes.maths;
        let metrics = RefCell::new(FaceMetrics::new(self.cx.fonts));
        let paragraph = |i: usize| {
            let paragraph = &*self.with_smaller(&text.paragraphs[i]);
            let mut input = input_with(paragraph, self.cx.props, &mut metrics.borrow_mut());
            input.objects = maths.metrics(&paragraph.objects);
            if let Some(line) = line(i) {
                let sizes = input.objects.make_mut().iter_mut();
                for (size, object) in sizes.zip(&paragraph.objects) {
                    if object.drawing.is_some()
                        && let Some(fit) = maths.fit(object)
                    {
                        let smaller = self.smaller.as_ref();
                        let most = smaller.and_then(|widths| widths.get(&object.location));
                        let line = most.and_then(|most| fit.line_of(*most)).unwrap_or(line);
                        *size = fit.at(line, Abs::zero(), self.cx.cache).metrics;
                    }
                }
            }
            crate::layout::paragraph_measures(paragraph, &input, self.cx.cache)
        };
        let display = |location: Location| {
            let i = *self.cx.displays.get(&location)?;
            Some(maths.display(i)?.math.width)
        };
        f(&mut Measurer {
            props: self.cx.props,
            paragraph: &paragraph,
            display: &display,
            grids: HashMap::new(),
            // It knows the pictures at their own sizes.
            memo: (self.smaller.is_none()).then_some((self.cx.cache, &text.paragraphs[..], maths)),
            containers: self.cx.containers,
            measured: HashMap::new(),
            framed: crate::layout::paragraph::Measures::default(),
            pictures: &text.pictures,
        })
    }

    /// How much wider than its content that of the innermost open block
    /// would be, were the blocks as wide as their content to fill the width
    /// there is ([`BlockBox::beyond`]).
    pub(super) fn beyond(&self) -> Abs {
        let blocks = self.stack.iter();
        blocks.fold(self.beyond, |around, (b, _)| b.beyond(around))
    }

    /// The width of the lines of each paragraph in `block`, outside tables,
    /// where it fills the width there is, `at` (from the left, and how
    /// wide), and so do the blocks in it as wide as their content.
    fn filled(&self, block: &TextBlock, at: (Abs, Abs), out: &mut HashMap<usize, Abs>) {
        if block.table.is_some() {
            return;
        }
        let content = BlockBox::within(at, &block.style, self.cx.props, block.span).content();
        for child in &block.children {
            match child {
                TextFlow::Paragraph(i) => {
                    out.insert(*i, content.1);
                }
                TextFlow::Block(child) => {
                    let pictures = &self.cx.text.pictures;
                    let boxed = child_box(
                        content,
                        self.frame().unwrap_or(content),
                        child,
                        self.cx.props,
                        pictures,
                        |_, w| w,
                    );
                    self.filled(child, (boxed.x, boxed.width), out);
                }
            }
        }
    }

    /// The flow of `block` as a block as wide as `boxed`, its box, built on
    /// its own to be measured and discarded (SPEC §6.3), with what `bare` leaves out of
    /// the box of `block` itself.
    pub(super) fn measure(&self, block: &TextBlock, boxed: &BlockBox, bare: Bare) -> Flow {
        let width = boxed.width;
        // Its box is open where its content is measured from inside it.
        let open = (self.stack.last())
            .is_some_and(|(b, location)| *location == block.location && b.width == width);
        let beyond = match open {
            true => self.beyond(),
            false => boxed.beyond(self.beyond()),
        };
        let mut around = self.held_around();
        if open && !self.edged {
            // It is the root of the builder.
            around.pop();
        }
        let discarded = RefCell::new(Vec::new());
        let unextended = self.over_space();
        let mut builder = Builder {
            cx: BuildCx {
                spaces: &discarded,
                ..self.cx
            },
            width,
            outer: self.open_insets(),
            around,
            in_note: self.in_note,
            in_cell: self.in_cell,
            edged: self.edged,
            columns: self.columns,
            sized: self.sized,
            unextended,
            beyond,
            narrower: self.narrower,
            spanning: self.spanning,
            // Its place across the page changes no height.
            frame: self.frame().map(|(_, width)| (Abs::zero(), width)),
            areas: self.areas.clone(),
            ..self.nested()
        };
        let mut root = BlockBox::of(&block.style, self.cx.props, block.span, Abs::zero(), width);
        builder.unextended |= root.overlay;
        match bare {
            Bare::MinHeight => {
                root.min_height = Abs::zero();
                // The content alone, not over the space it sizes.
                root.overlay = false;
            }
            Bare::Keeps => {
                // A block kept whole asks nothing of its lines.
                if root.keep_together || !root.breakable {
                    root.break_min_lines = 0;
                }
                root.keep_together = false;
                root.keep_on_spread = false;
                root.break_cost = Scalar::new(0.0);
                root.breakable = true;
            }
        }
        builder.flow_in(block, root)
    }
}
