//! Top-level blocks taken from an earlier flow, and what they are found by
//! (#831).

use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use ecow::EcoVec;
use folio_component::{Abs, FragmentItem, Location, Mark, Point};

use super::super::fill::Fill;
use super::super::floats::Float;
use super::super::leaf::{Item, Leaf};
use super::super::notes::Beside;
use super::super::setting::{NoteWidths, Setting};
use super::super::{CellOrigins, Origin};
use super::{Builder, Event};
use crate::hash::Fx;
use crate::layout::grid::GridLayout;
use crate::layout::master::BlockBox;
use crate::layout::math::{Display, InRow, LineFit};
use crate::layout::page::SpaceHeight;
use crate::layout::paragraph::{LineSlot, ObjectMetrics, ParagraphLayout};
use crate::text::{TableRole, TextBlock, TextFlow, TextMath, TextParagraph, TextSpace};

/// What the build's flow made of one of its top-level blocks (#831): the
/// leaves it added and what they set, with the indices of leaves counted
/// from its first, and the builder's state after it. A later flow whose
/// block reads what [`SegmentKey`] holds, and starts from the same state,
/// makes the same, so it takes these instead of building them again.
pub(in crate::layout) struct Segment {
    pub(in crate::layout::flow) key: SegmentKey,
    items: Vec<Item>,
    origins: Vec<Origin>,
    cells: CellOrigins,
    marks: Vec<(usize, Mark)>,
    fills: Vec<Fill>,
    spaces: Vec<SpaceHeight>,
    pending: Vec<Event>,
    prev: Option<Leaf>,
    row_above: Option<InRow>,
    anchored: EcoVec<Arc<Float>>,
    beside: EcoVec<Beside>,
}

impl PartialEq for Segment {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for Segment {}

/// Everything a top-level block's leaves depend on (#831): the block and
/// its box, the bodies it is laid out in, the builder's state before it,
/// and the parts of the text and of the earlier stages it reads, each
/// with its index.
#[derive(Clone, Eq, PartialEq)]
pub(in crate::layout::flow) struct SegmentKey {
    /// Whether the build's layout only measures, which its containers read.
    measures_only: bool,
    width: Abs,
    body: Abs,
    height: Abs,
    stack: EcoVec<(Arc<BlockBox>, Location)>,
    clears: Vec<Option<bool>>,
    boxed: Arc<BlockBox>,
    block: TextBlock,
    pending: Vec<Event>,
    prev: Option<Leaf>,
    row_above: Option<InRow>,
    last: Option<EcoVec<(Arc<BlockBox>, Location)>>,
    anchored: EcoVec<Arc<Float>>,
    beside: EcoVec<Beside>,
    paragraphs: Vec<(usize, Arc<ParagraphLayout>, LineSlot, TextParagraph)>,
    /// The inline formulas and images of those paragraphs, laid out.
    objects: Vec<Option<LaidObject>>,
    notes: Vec<(usize, TextBlock, Option<usize>)>,
    /// The displays, with their formulas laid out.
    maths: Vec<(usize, TextMath, Option<Arc<Display>>)>,
    /// The inline formulas of those paragraphs, whose readings a running
    /// mark's text holds (D-1031-1).
    inline: Vec<(usize, TextMath)>,
    grids: Vec<GridLayout>,
    /// The other widths they may have; none without grids.
    settings: EcoVec<Setting>,
    /// The same for the notes anchored in it.
    widths: NoteWidths,
    spaces: Vec<(usize, TextSpace)>,
}

impl SegmentKey {
    /// A cheap fingerprint: equal keys of the same shared paragraphs have
    /// equal ones, and keys that differ in what they hold by pointer only
    /// are told apart by equality.
    pub(in crate::layout::flow) fn fingerprint(&self) -> u64 {
        let mut hasher = Fx::default();
        self.width.hash(&mut hasher);
        self.body.hash(&mut hasher);
        self.height.hash(&mut hasher);
        self.block.location.hash(&mut hasher);
        self.block.span.hash(&mut hasher);
        self.block.children.len().hash(&mut hasher);
        self.pending.len().hash(&mut hasher);
        self.prev.as_ref().map(Leaf::fingerprint).hash(&mut hasher);
        self.anchored.len().hash(&mut hasher);
        self.beside.len().hash(&mut hasher);
        for (i, layout, slot, paragraph) in &self.paragraphs {
            i.hash(&mut hasher);
            (Arc::as_ptr(layout) as usize).hash(&mut hasher);
            slot.hash(&mut hasher);
            (Arc::as_ptr(&paragraph.shaped) as usize).hash(&mut hasher);
            paragraph.location.hash(&mut hasher);
        }
        self.notes.len().hash(&mut hasher);
        self.maths.len().hash(&mut hasher);
        self.inline.len().hash(&mut hasher);
        self.grids.len().hash(&mut hasher);
        self.spaces.len().hash(&mut hasher);
        hasher.finish()
    }
}

/// An inline formula or image laid out: its size, what it draws and what
/// sizes it in lines of another width.
type LaidObject = (
    ObjectMetrics,
    EcoVec<(Point, FragmentItem)>,
    Option<Arc<LineFit>>,
);

/// The parts of the text a block reads, by index (#831).
#[derive(Default)]
struct Reads {
    paragraphs: BTreeSet<usize>,
    notes: BTreeSet<usize>,
    maths: BTreeSet<usize>,
    grids: Vec<Location>,
    spaces: BTreeSet<usize>,
}

impl Builder<'_> {
    /// Whether the children of the block being built are top-level blocks
    /// of the build's flow, which it takes from earlier flows where they
    /// read the same (#831): the root's, or those of the root's only
    /// block, in the build's own flow, without test hooks that size
    /// objects.
    pub(super) fn memoises(&self) -> bool {
        // A root that holds one block, such as a document of one section,
        // has that block's children as its top-level blocks.
        let depth = match self.cx.text.root.children.as_slice() {
            [TextFlow::Block(_)] => 2,
            _ => 1,
        };
        self.floats
            && !self.in_note
            && !self.in_cell
            && !self.in_container()
            && self.masters.is_empty()
            && self.stack.len() == depth
            && self.cx.sizes.inline.is_none()
            && self.cx.sizes.block.is_none()
    }

    /// Top-level block `block` with its box `boxed` (#831): its leaves as
    /// an earlier flow made them where the block read the same and the
    /// builder was in the same state, or else built and kept.
    pub(super) fn segment(&mut self, block: &TextBlock, boxed: Arc<BlockBox>) {
        let key = self.segment_key(block, &boxed);
        if let Some(segment) = self.cx.shared.segment(&key, self.cx.now) {
            (self.cx.check)();
            let base = self.items.len();
            self.items.extend(segment.items.iter().cloned());
            self.origins.extend(segment.origins.iter().copied());
            self.cells.extend(
                segment
                    .cells
                    .iter()
                    .map(|(k, cells)| (base + k, cells.clone())),
            );
            self.marks.extend(
                segment
                    .marks
                    .iter()
                    .map(|(k, mark)| (base + k, mark.clone())),
            );
            self.fills.extend(segment.fills.iter().map(|fill| Fill {
                first: base + fill.first,
                end: base + fill.end,
                ..fill.clone()
            }));
            self.cx
                .spaces
                .borrow_mut()
                .extend(segment.spaces.iter().cloned());
            self.pending = segment.pending.clone();
            self.prev = segment.prev.clone();
            self.row_above = segment.row_above;
            self.anchored = segment.anchored.clone();
            self.beside = segment.beside.clone();
            return;
        }
        let base = self.items.len();
        let (cells, marks, fills) = (self.cells.len(), self.marks.len(), self.fills.len());
        let spaces = self.cx.spaces.borrow().len();
        self.block(block, boxed);
        let segment = Segment {
            key,
            items: self.items[base..].to_vec(),
            origins: self.origins[base..].to_vec(),
            cells: self.cells[cells..]
                .iter()
                .map(|(k, c)| (k - base, c.clone()))
                .collect(),
            marks: self.marks[marks..]
                .iter()
                .map(|(k, m)| (k - base, m.clone()))
                .collect(),
            fills: self.fills[fills..]
                .iter()
                .map(|fill| Fill {
                    first: fill.first - base,
                    end: fill.end - base,
                    ..fill.clone()
                })
                .collect(),
            spaces: self.cx.spaces.borrow()[spaces..].to_vec(),
            pending: self.pending.clone(),
            prev: self.prev.clone(),
            row_above: self.row_above,
            anchored: self.anchored.clone(),
            beside: self.beside.clone(),
        };
        self.cx.shared.keep_segment(segment, self.cx.now);
    }

    /// What top-level block `block`, with its box `boxed`, reads (#831),
    /// with the builder's state before it.
    fn segment_key(&self, block: &TextBlock, boxed: &Arc<BlockBox>) -> SegmentKey {
        let mut reads = Reads::default();
        self.reads(block, &mut reads);
        let text = self.cx.text;
        SegmentKey {
            measures_only: self.cx.containers.measures_only(),
            width: self.width,
            body: self.body,
            height: self.cx.height,
            stack: self.stack.clone(),
            clears: self.clears.clone(),
            boxed: boxed.clone(),
            block: block.clone(),
            pending: self.pending.clone(),
            prev: self.prev.clone(),
            row_above: self.row_above,
            last: self.items.last().map(|item| item.stack.clone()),
            anchored: self.anchored.clone(),
            beside: self.beside.clone(),
            paragraphs: reads
                .paragraphs
                .iter()
                .map(|&i| {
                    (
                        i,
                        self.cx.layouts[i].clone(),
                        self.cx.slots[i],
                        text.paragraphs[i].clone(),
                    )
                })
                .collect(),
            notes: reads
                .notes
                .iter()
                .map(|&i| {
                    (
                        i,
                        text.notes[i].clone(),
                        text.continued.get(i).copied().flatten(),
                    )
                })
                .collect(),
            objects: reads
                .paragraphs
                .iter()
                .flat_map(|&i| text.paragraphs[i].objects.iter())
                .map(|o| {
                    let maths = self.cx.sizes.maths;
                    let (metrics, items) = maths.object(o)?;
                    Some((metrics, items.clone(), maths.fit(o).cloned()))
                })
                .collect(),
            maths: reads
                .maths
                .iter()
                .map(|&i| {
                    (
                        i,
                        text.maths[i].clone(),
                        self.cx.sizes.maths.display(i).cloned(),
                    )
                })
                .collect(),
            inline: reads
                .paragraphs
                .iter()
                .flat_map(|&i| text.paragraphs[i].objects.iter())
                .filter_map(|o| o.math.as_ref())
                .filter(|chunk| chunk.chunk == 0)
                .filter_map(|chunk| {
                    let math = text.maths.get(chunk.formula)?;
                    Some((chunk.formula, math.clone()))
                })
                .collect(),
            grids: reads
                .grids
                .iter()
                .filter_map(|l| self.cx.grids.get(l).cloned())
                .collect(),
            settings: match reads.grids.is_empty() {
                true => EcoVec::new(),
                false => self.settings.clone(),
            },
            widths: match reads.grids.is_empty() {
                true => NoteWidths::default(),
                false => self.notes.clone(),
            },
            spaces: reads
                .spaces
                .iter()
                .map(|&i| (i, text.spaces[i].clone()))
                .collect(),
        }
    }

    /// Collects what `block` reads of the text (#831): its paragraphs, the
    /// footnotes they anchor and the marks that continue those, its
    /// displays and the paragraphs of their markers, its grids, and the
    /// spaces of its blocks with the content they measure.
    fn reads(&self, block: &TextBlock, out: &mut Reads) {
        if let Some(&i) = self.cx.space_at.get(&(block.location, block.part.clone()))
            && out.spaces.insert(i)
            && let Some(measure) = &self.cx.text.spaces[i].measure
        {
            self.reads(measure, out);
        }
        if let Some(&i) = self.cx.displays.get(&block.location)
            && out.maths.insert(i)
            && let Some(lead) = self.cx.text.maths[i].lead
        {
            self.read_paragraph(lead, out);
        }
        if let Some(TableRole::Grid { .. }) = block.table {
            out.grids.push(block.location);
        }
        // The text of its running mark.
        if let Some(run_in) = &block.run_in {
            self.read_paragraph(run_in.paragraph, out);
        }
        for child in &block.children {
            match child {
                TextFlow::Paragraph(i) => self.read_paragraph(*i, out),
                TextFlow::Block(b) => self.reads(b, out),
            }
        }
    }

    /// Collects paragraph `index` and the footnotes it anchors (#831).
    fn read_paragraph(&self, index: usize, out: &mut Reads) {
        if !out.paragraphs.insert(index) {
            return;
        }
        let text = self.cx.text;
        for anchor in &text.paragraphs[index].notes {
            if out.notes.insert(anchor.note) {
                if let Some(note) = text.notes.get(anchor.note) {
                    self.reads(note, out);
                }
                if let Some(Some(mark)) = text.continued.get(anchor.note) {
                    self.read_paragraph(*mark, out);
                }
            }
        }
    }
}
