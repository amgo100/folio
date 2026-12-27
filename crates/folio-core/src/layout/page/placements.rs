//! What the pages report once layout ends: what each flow's pages place
//! first ([`FirstPlaced`]), and what notes hold at the widths they are set
//! at ([`NoteReports`]), as [`Placements`] gives them to the `pages` query.

use std::collections::{HashMap, HashSet};

use ecow::EcoVec;
use folio_component::{Abs, Location, Name};
use folio_syntax::Span;

use super::filled::Filled;
use super::margin::NoteLines;
use super::{Overfull, Reports};
use crate::layout::container::{ContainerLeaf, Containers};
use crate::layout::flow::{CellSource, Flow, Leaf, Origin};
use crate::layout::{Broken, PlacedInNotes, note_paragraphs};
use crate::style::Properties;
use crate::text::Text;

/// What the pages laid out in the flow of each body width placed first:
/// the paragraphs, by index into the build's text, and the element
/// instances of blocks, with the width (#690).
pub(super) struct Placements {
    /// What each flow placed first, with its width.
    pub placed: Vec<(Abs, HashSet<usize>, HashSet<Location>)>,
    /// The lines broken at each width other than the default master's.
    pub brokens: Vec<(Abs, Broken)>,
    /// The margin notes that overflow their column (SPEC §7.6).
    pub margin_overflow: Vec<Span>,
    /// The margin notes moved on from a page that no later page with a
    /// margin column sets.
    pub margin_lost: Vec<Span>,
    /// Where a page made no progress: what layout left out to go on
    /// (#836).
    pub stuck: Vec<Span>,
    /// The paragraphs of the margin notes set in a margin column, by index
    /// into the build's text, broken at the column's width (SPEC §7.6), and
    /// those of the tables in footnotes, at the width of their page or region
    /// (§7.8); more than once for a header row set again at another width.
    pub note_lines: HashMap<usize, Vec<NoteLines>>,
    /// The displays there that are wider than their space, by how much.
    pub note_displays: Vec<(Location, Abs)>,
    /// The tables in those notes whose columns are wider than the column
    /// gives them room for, and by how much.
    pub margin_overfull: Vec<Overfull>,
    /// The margin notes that no margin column sets, and why: errors (SPEC
    /// §7.6, D-81-1).
    pub margin_errors: Vec<(Span, Unplaced)>,
    /// The margin notes set past a keepout, or below the block that
    /// reaches into the column beside their anchors (SPEC §7.6).
    pub margin_displaced: Vec<Span>,
    /// The margin notes without the part that their `align-point` names,
    /// each with its source and the part (SPEC §7.1).
    pub margin_no_part: Vec<(Span, Name)>,
    /// The blocks that ask for a margin column a page they are on does
    /// not have on their side (SPEC §7.1).
    pub unextended: Vec<Span>,
}

/// Why no margin column sets a margin note (SPEC §7.6, D-81-1).
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(super) enum Unplaced {
    /// Its page has no margin column.
    NoColumn,
    /// Its page's margin column is narrower than its `note-min-width`.
    Narrow,
    /// It is anchored inside another note, a table cell or a layout
    /// container.
    Nested,
    /// It is a margin figure taller than its page's whole margin column,
    /// which is this tall (D-852-1).
    TooTall(Abs),
}

/// Paragraphs, by index into the build's text, and the element instances of
/// blocks.
type Placed = (HashSet<usize>, HashSet<Location>);

/// What each flow's pages place first, by the index of the flow (#690).
pub(super) struct FirstPlaced {
    /// Whether it is kept: only builds whose masters differ in width report
    /// by placement.
    kept: bool,
    seen: Placed,
    placed: Vec<Placed>,
}

impl FirstPlaced {
    pub(super) fn new(kept: bool) -> Self {
        Self {
            kept,
            seen: Placed::default(),
            placed: Vec::new(),
        }
    }

    /// Adds what a page in the flow with index `at` places.
    pub(super) fn add(&mut self, at: usize, page: &Filled<'_>) {
        if !self.kept {
            return;
        }
        if self.placed.len() <= at {
            self.placed.resize_with(at + 1, Default::default);
        }
        place(
            page.flow,
            page.leaves(),
            &page.out.inner,
            &mut self.seen,
            &mut self.placed[at],
        );
    }

    /// What each flow's pages placed first, by the index of the flow.
    pub(super) fn into_placed(self) -> Vec<Placed> {
        self.placed
    }
}

/// What the notes on the pages hold, at the widths they are set at
/// ([`Placements::note_lines`], [`Placements::note_displays`]).
pub(super) struct NoteReports<'a> {
    text: &'a Text,
    props: &'a Properties,
    containers: &'a Containers,
    /// The paragraphs of each note, by index into the build's text, in the
    /// order of its flow; made when their lines are first known.
    by_note: Option<HashMap<Location, Vec<usize>>>,
    pub(super) lines: HashMap<usize, Vec<NoteLines>>,
    pub(super) displays: Vec<(Location, Abs)>,
}

impl<'a> NoteReports<'a> {
    pub(super) fn new(text: &'a Text, props: &'a Properties, containers: &'a Containers) -> Self {
        Self {
            text,
            props,
            containers,
            by_note: None,
            lines: HashMap::new(),
            displays: Vec::new(),
        }
    }

    /// Keeps what a page or its margin column reports of its notes.
    pub(super) fn keep(&mut self, set: &Reports) {
        for display in &set.displays {
            if !self.displays.contains(display) {
                self.displays.push(*display);
            }
        }
        for (note, line) in &set.lines {
            let index = self.by_note.get_or_insert_with(|| {
                let placed = PlacedInNotes::of(self.text, self.props, self.containers);
                note_paragraphs(self.text, &placed)
            });
            let paragraphs = (note.as_ref())
                .and_then(|note| index.get(note))
                .map_or(&[][..], |list| list);
            // A header row set again is one whose lines are known.
            let at = (paragraphs.iter()).find(|&i| {
                line.repeat == self.lines.contains_key(i) && line.is(&self.text.paragraphs[*i])
            });
            if let Some(&at) = at {
                let known = self.lines.entry(at).or_default();
                if known.iter().all(|other| other.layout != line.layout) {
                    known.push(line.clone());
                }
            }
        }
    }
}

/// Adds what leaves `items` of `flow` hold to `into`, but what `seen`
/// already holds: their paragraphs, those of their cells, and the blocks
/// they are in. `inner` holds, for each layout container the page sets
/// (its leaf counted from the first of `items`), the leaves of its child
/// flow the page sets.
fn place(
    flow: &Flow,
    items: std::ops::Range<usize>,
    inner: &[(EcoVec<usize>, EcoVec<usize>)],
    seen: &mut Placed,
    into: &mut Placed,
) {
    fn cells(sources: &[CellSource], out: &mut Vec<usize>) {
        for source in sources {
            for origin in &source.origins {
                if let Origin::Paragraph(p) = origin {
                    out.push(*p);
                }
            }
            for (_, nested) in &source.cells {
                cells(nested, out);
            }
        }
    }
    /// The block instances of a leaf: a display's, and those of the
    /// blocks in the cells of a band, grids and displays nested in them
    /// among them.
    fn blocks(leaf: &Leaf, seen: &mut Placed, into: &mut Placed) {
        match leaf {
            Leaf::Box(object) => {
                if seen.1.insert(object.location) {
                    into.1.insert(object.location);
                }
            }
            Leaf::Band(band) => {
                for cell in &band.cells {
                    for item in &cell.flow.items {
                        for (_, location) in &item.stack {
                            if seen.1.insert(*location) {
                                into.1.insert(*location);
                            }
                        }
                        blocks(&item.leaf, seen, into);
                    }
                }
            }
            Leaf::Container(leaf) => {
                for item in &leaf.flow.items {
                    for (_, location) in &item.stack {
                        if seen.1.insert(*location) {
                            into.1.insert(*location);
                        }
                    }
                    blocks(&item.leaf, seen, into);
                }
            }
            _ => {}
        }
    }
    /// The leaves of the child flow of the container at `path` that the
    /// page sets.
    fn set_of<'i>(
        inner: &'i [(EcoVec<usize>, EcoVec<usize>)],
        path: &[usize],
    ) -> Option<&'i [usize]> {
        inner
            .iter()
            .find(|(p, _)| p.as_slice() == path)
            .map(|(_, set)| set.as_slice())
    }
    /// The paragraphs of the child flow of container `leaf`, at `path`,
    /// from `source`, that the page sets: of a container nested in it,
    /// only those of the parts it sets, as for the outermost (#1185).
    fn contained(
        leaf: &ContainerLeaf,
        source: &CellSource,
        path: &[usize],
        inner: &[(EcoVec<usize>, EcoVec<usize>)],
        out: &mut Vec<usize>,
    ) {
        for &c in set_of(inner, path).unwrap_or(&[]) {
            if let Some(Origin::Paragraph(p)) = source.origins.get(c) {
                out.push(*p);
            }
            let at = source.cells.partition_point(|(i, _)| *i < c);
            let Some((_, nested)) = source.cells.get(at).filter(|(i, _)| *i == c) else {
                continue;
            };
            let mut deeper = path.to_vec();
            deeper.push(c);
            match (leaf.flow.items.get(c).map(|i| &i.leaf), nested.as_slice()) {
                (Some(Leaf::Container(child)), [source]) if set_of(inner, &deeper).is_some() => {
                    contained(child, source, &deeper, inner, out);
                }
                _ => cells(nested, out),
            }
        }
    }
    /// The block instances of the child flow of container `leaf`, at
    /// `path`, that the page sets, as [`contained`] gives its paragraphs.
    fn contained_blocks(
        leaf: &ContainerLeaf,
        path: &[usize],
        inner: &[(EcoVec<usize>, EcoVec<usize>)],
        seen: &mut Placed,
        into: &mut Placed,
    ) {
        for &c in set_of(inner, path).unwrap_or(&[]) {
            let Some(child) = leaf.flow.items.get(c) else {
                continue;
            };
            for (_, location) in &child.stack {
                if seen.1.insert(*location) {
                    into.1.insert(*location);
                }
            }
            let mut deeper = path.to_vec();
            deeper.push(c);
            match &child.leaf {
                Leaf::Container(nested) if set_of(inner, &deeper).is_some() => {
                    contained_blocks(nested, &deeper, inner, seen, into);
                }
                other => blocks(other, seen, into),
            }
        }
    }
    let mut paragraphs = Vec::new();
    let first = items.start;
    for k in items {
        if let Origin::Paragraph(p) = flow.origins[k] {
            paragraphs.push(p);
        }
        let at = flow.cells.partition_point(|(i, _)| *i < k);
        if let Some((i, sources)) = flow.cells.get(at)
            && *i == k
        {
            match (&flow.items[k].leaf, sources.as_slice()) {
                // A layout container's child flow, of which the page sets
                // the leaves `inner` names.
                (Leaf::Container(leaf), [source]) => {
                    contained(leaf, source, &[k - first], inner, &mut paragraphs);
                }
                _ => cells(sources, &mut paragraphs),
            }
        }
        let item = &flow.items[k];
        for (_, location) in &item.stack {
            if seen.1.insert(*location) {
                into.1.insert(*location);
            }
        }
        match &item.leaf {
            Leaf::Container(leaf) if set_of(inner, &[k - first]).is_some() => {
                contained_blocks(leaf, &[k - first], inner, seen, into);
            }
            _ => blocks(&item.leaf, seen, into),
        }
    }
    for p in paragraphs {
        if seen.0.insert(p) {
            into.0.insert(p);
        }
    }
}
