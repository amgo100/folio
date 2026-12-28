//! The leaves of a flow, and each with what lies before it.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use ecow::{EcoString, EcoVec};
use folio_component::{Abs, Location};

use super::WIDOW;
use super::band::Band;
use super::boundary::{Boundary, Constraint, Part, Walk};
use super::fewest::Fewest;
use super::floats::{Float, FloatPlace, Wrapped};
use super::notes::Beside;
use super::objects::BlockObject;
use super::paragraph::ParagraphInfo;
use crate::layout::container::ContainerLeaf;
use crate::layout::master::{BlockBox, BreakBefore};
use crate::layout::overlay::{Over, past_line};

/// A leaf of the flow.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) enum Leaf {
    /// A paragraph, which the page builder breaks into lines.
    Paragraph(Arc<ParagraphInfo>),
    /// A block without lines, which is as tall as its padding and borders.
    Empty,
    /// The sized content of a block that holds no paragraphs.
    Box(Arc<BlockObject>),
    /// A band of a grid (SPEC §7.4): a row, or rows that a cell spans,
    /// with its cells side by side.
    Band(Arc<Band>),
    /// The content of an element that opens a layout container (SPEC
    /// §3.3), which the container lays out region by region.
    Container(Arc<ContainerLeaf>),
}

impl Leaf {
    /// Whether it starts with a line of text or a formula, not a picture or
    /// a drawing: a band, whether one of its cells does.
    pub(in crate::layout) fn starts_with_text(&self) -> bool {
        match self {
            Self::Paragraph(info) => {
                (info.layout.lines.first()).is_some_and(|line| !info.has_picture(&line.range))
            }
            Self::Box(object) => object.display.is_some(),
            Self::Band(band) => (band.cells.iter())
                .filter_map(|cell| cell.flow.items.first())
                .any(|item| item.leaf.starts_with_text()),
            Self::Empty | Self::Container(_) => false,
        }
    }
}

impl Leaf {
    /// A cheap fingerprint for looking it up: equal leaves of the same
    /// shared paragraph have equal ones.
    pub(in crate::layout) fn fingerprint(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        match self {
            Self::Paragraph(paragraph) => {
                (Arc::as_ptr(&paragraph.layout) as usize).hash(&mut hasher);
                (Arc::as_ptr(&paragraph.shaped) as usize).hash(&mut hasher);
            }
            Self::Empty => 0u8.hash(&mut hasher),
            Self::Box(object) => object.hash(&mut hasher),
            Self::Band(band) => band.hash.hash(&mut hasher),
            // Its own data, not its child flow, which a page of it reads
            // only in part (#1195).
            Self::Container(leaf) => {
                leaf.index.hash(&mut hasher);
                leaf.location.hash(&mut hasher);
                leaf.span.hash(&mut hasher);
                leaf.width.hash(&mut hasher);
                leaf.body.hash(&mut hasher);
            }
        }
        hasher.finish()
    }
}

/// A leaf, with the boundary before it and the blocks it is in.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct Item {
    /// What lies before it.
    pub before: Boundary,
    /// The leaf.
    pub leaf: Leaf,
    /// The blocks it is in, outermost first, each with the location of the
    /// element instance it is the box of.
    pub stack: EcoVec<(Arc<BlockBox>, Location)>,
    /// What a break inside the blocks it is in costs, for a break between
    /// the lines of a paragraph: no parts, only the penalty and
    /// constraints of its `keep-together` and unbreakable blocks.
    pub inside: Boundary,
    /// The floats anchored before it, which left the flow there (SPEC
    /// §7.5), in order.
    pub floats: EcoVec<Arc<Float>>,
    /// For a paragraph, the `wrap` floats that stand beside it, written in
    /// it or before it (SPEC §7.7), in order: they are on the page it
    /// starts on.
    pub wraps: EcoVec<Wrapped>,
    /// The blocks written before it that stand in the margin (SPEC §7.6),
    /// in order, each with the line it is level with.
    pub beside: EcoVec<Beside>,
    /// Whether it is set below the `wrap` floats it meets rather than
    /// beside them (SPEC §7.7).
    pub clears: bool,
    /// For a blank leaf of a hidden block, the leaf of the measured content
    /// it stands for, by its index there: a flow of another width has
    /// another number of blank leaves for it, and a page that starts in
    /// that flow finds its place by it ([`Flow::leaf_in`](super::Flow::leaf_in), #854).
    pub blank: Option<usize>,
    /// How much of such a leaf's height is the padding and borders of blocks
    /// of the content that start with it, which are none of its lines.
    pub blank_top: Abs,
    /// Where it lies over the lines of the innermost block around it whose
    /// content does (`display: overlay`, SPEC §6.3).
    pub over: Option<Over>,
    /// For a grid's last band, whether a line that closes the grid's
    /// template follows it (SPEC §5.3, D-1939-1): the band's last line
    /// keeps with that line.
    pub closed: bool,
    /// For a paragraph or a band, the blocks it is in whose
    /// `break-min-lines` a break inside it may go against (SPEC §7.1).
    pub fewest: EcoVec<Fewest>,
}

/// Whether the two are equal: at once where they share their elements, as
/// those of a block kept from an earlier flow do.
pub(super) fn shared<T: PartialEq>(a: &EcoVec<T>, b: &EcoVec<T>) -> bool {
    std::ptr::eq(a.as_slice(), b.as_slice()) || a == b
}

impl Item {
    /// Whether it equals `other`, quickly where they are of one block.
    pub(in crate::layout) fn same(&self, other: &Self) -> bool {
        let Self {
            before,
            leaf,
            stack,
            inside,
            floats,
            wraps,
            beside,
            clears,
            blank,
            blank_top,
            over,
            closed,
            fewest,
        } = self;
        *clears == other.clears
            && *blank == other.blank
            && *blank_top == other.blank_top
            && *over == other.over
            && *closed == other.closed
            && *leaf == other.leaf
            && before.same(&other.before)
            && shared(stack, &other.stack)
            && inside.same(&other.inside)
            && shared(floats, &other.floats)
            && shared(wraps, &other.wraps)
            && shared(beside, &other.beside)
            && shared(fewest, &other.fewest)
    }

    /// Has the `wrap` floats anchored before it stand beside it (SPEC
    /// §7.7): they are its own, not of the boundary before it.
    pub(super) fn take_wraps(&mut self) {
        let wraps = |f: &Arc<Float>| matches!(f.place, FloatPlace::Wrap(_));
        if !self.floats.iter().any(wraps) {
            return;
        }
        // The marks of the floats left name them by their new places.
        let mut places = Vec::new();
        let mut left = EcoVec::new();
        for float in std::mem::take(&mut self.floats) {
            if wraps(&float) {
                places.push(None);
                self.wraps.push(Wrapped { float, at: 0 });
            } else {
                places.push(Some(left.len()));
                left.push(float);
            }
        }
        self.floats = left;
        self.before.parts = (self.before.parts.iter())
            .filter_map(|part| match part {
                Part::Float(i, height) => {
                    let place = places.get(*i).copied().flatten()?;
                    Some(Part::Float(place, *height))
                }
                part => Some(part.clone()),
            })
            .collect();
    }

    /// Where it starts below the first place a line may be of the space it
    /// lies over (`display: overlay`, SPEC §6.3), the top of that space's
    /// content but for graph paper with padding, and how far apart the
    /// lines of that space are.
    pub(in crate::layout) fn over_lines(&self) -> Option<(Abs, Abs)> {
        let grid = self.lined()?.lines()?;
        Some((self.over?.top() - grid.offset, grid.step))
    }

    /// The innermost block it is in whose content lies over lines.
    fn lined(&self) -> Option<&Arc<BlockBox>> {
        let block = self.stack.iter().rfind(|(b, _)| b.lines().is_some());
        block.map(|(b, _)| b)
    }

    /// How far below one of those lines it starts at the top of a page, but
    /// for the padding and borders of the blocks that start before it, so
    /// that the space's lines go on from there; nothing where that space
    /// starts with it.
    pub(in crate::layout) fn below_line(&self) -> Abs {
        let (Some((top, step)), Some(block)) = (self.over_lines(), self.lined()) else {
            return Abs::zero();
        };
        let mut parts = self.before.parts.iter();
        if parts.any(|p| matches!(p, Part::Open(b, _) if Arc::ptr_eq(b, block))) {
            return Abs::zero();
        }
        past_line(top - self.before.walk(Walk::Top, |_, _| {}), step)
    }

    /// The named master of the leaf's pages (SPEC §7.1): that of the
    /// innermost block it is in with `break-before: page(name)`, or `None`
    /// for the master the document's pages have.
    pub(in crate::layout) fn master(&self) -> Option<&EcoString> {
        self.stack
            .iter()
            .rev()
            .find_map(|(b, _)| match &b.break_before {
                BreakBefore::Named(name) => Some(name),
                _ => None,
            })
    }

    /// The boundary between lines `line - 1` and `line` of `paragraph`,
    /// this item's paragraph broken into lines: the leading between them,
    /// and what a break there costs.
    pub(in crate::layout) fn between(&self, paragraph: &ParagraphInfo, line: usize) -> Boundary {
        let lines = &paragraph.layout.lines;
        let (above, below) = (&lines[line - 1], &lines[line]);
        let lead = below.baseline - above.baseline - above.descent - below.ascent;
        let mut out = Boundary::default();
        out.parts.push(Part::Lead(lead.max(Abs::zero())));
        if line < paragraph.orphans {
            out.penalty += WIDOW;
            out.constraints.push(Constraint::Orphan(paragraph.span));
        }
        if lines.len() - line < paragraph.widows {
            out.penalty += WIDOW;
            out.constraints.push(Constraint::Widow(paragraph.span));
        }
        out.penalty += self.inside.penalty;
        out.spreads += self.inside.spreads;
        out.soft += self.inside.soft;
        out.constraints
            .extend(self.inside.constraints.iter().copied());
        for fewest in &self.fewest {
            fewest.between(lines, line, &mut out);
        }
        out
    }
}
