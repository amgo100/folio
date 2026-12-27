//! What a page the builder made holds of its flow: the page
//! ([`PageOut`]) counts leaves from its first, and [`Filled`] reads it back
//! as leaves of the flow and paragraphs of the build.

use ecow::EcoVec;
use folio_component::{Location, Name};
use folio_syntax::Span;

use super::{BesideLine, LineRef, PageOut, State};
use crate::layout::container::ContainerLeaf;
use crate::layout::flow::{Band, CellOrigins, CellSource, Flow, Leaf, Origin};
use crate::layout::paragraph::ParagraphLayout;

/// A page as its builder made it, with the flow it is in and where in it the
/// page starts.
#[derive(Copy, Clone)]
pub(super) struct Filled<'p> {
    pub(super) flow: &'p Flow,
    pub(super) state: &'p State,
    pub(super) out: &'p PageOut,
}

impl<'p> Filled<'p> {
    /// Whether the page starts inside a leaf that the page before broke.
    pub(super) fn starts_inside(&self) -> bool {
        inside(self.state)
    }

    /// Whether it ends inside a leaf, which the next page goes on with.
    fn ends_inside(&self) -> bool {
        inside(&self.out.next)
    }

    /// The leaf the next page starts at.
    fn next(&self) -> usize {
        self.state.item + self.out.next.item
    }

    /// The end of the leaves the page sets, the one it breaks among them.
    pub(super) fn end(&self) -> usize {
        self.next() + usize::from(self.ends_inside())
    }

    /// Those leaves, of the flow's.
    pub(super) fn leaves(&self) -> std::ops::Range<usize> {
        let len = self.flow.items.len();
        self.state.item.min(len)..self.end().min(len)
    }

    /// Whether it is the last page with content: nothing of the flow, no note
    /// and no float is left for a page after it.
    pub(super) fn is_last(&self) -> bool {
        self.out.queue.is_empty()
            && self.out.floats.is_empty()
            && self
                .flow
                .items
                .get(self.next()..)
                .is_none_or(|rest| rest.iter().all(|item| matches!(item.leaf, Leaf::Empty)))
    }

    /// The elements the page breaks: those the leaf it ends in, or the last
    /// it places and the first of the next page, are in (SPEC §3.2, §7.8).
    pub(super) fn open(&self) -> EcoVec<Location> {
        let next = self.next();
        match (self.ends_inside(), self.flow.items.get(next)) {
            (true, Some(item)) => item.stack.iter().map(|(_, l)| *l).collect(),
            (false, Some(item)) if next > self.state.item => {
                let before = &self.flow.items[next - 1].stack;
                item.stack
                    .iter()
                    .map(|(_, l)| *l)
                    .filter(|l| before.iter().any(|(_, b)| b == l))
                    .collect()
            }
            _ => EcoVec::new(),
        }
    }

    /// The paragraph of leaf `k`, counted from the page's first.
    fn paragraph(&self, k: usize) -> usize {
        paragraph_at(self.flow, self.state.item + k)
    }

    /// The paragraphs, by index into the build's text, whose lines the page
    /// broke, with their lines there.
    pub(super) fn rebroken(&self) -> Vec<(usize, &'p ParagraphLayout)> {
        let mut out: Vec<(usize, &ParagraphLayout)> = self
            .out
            .rebroken
            .iter()
            .map(|(k, layout)| (self.paragraph(*k), &**layout))
            .collect();
        for (k, band) in &self.out.extended {
            let item = self.state.item + k;
            let Some(Leaf::Band(own)) = self.flow.items.get(item).map(|i| &i.leaf) else {
                continue;
            };
            let at = self.flow.cells.partition_point(|(i, _)| *i < item);
            if let Some((_, sources)) = self.flow.cells.get(at).filter(|(i, _)| *i == item) {
                let sources = sources.iter().skip(own.index_of(band) * own.cells.len());
                cell_paragraphs(band, sources, &mut out);
            }
        }
        out
    }

    /// The lines on the page ([`Page::lines`](super::Page::lines)).
    pub(super) fn lines(&self) -> EcoVec<LineRef> {
        self.out
            .lines
            .iter()
            .map(|(k, line, cell)| LineRef {
                paragraph: match cell {
                    None => self.paragraph(*k),
                    Some(path) => cell_origin(&self.flow.cells, self.state.item + k, path)
                        .unwrap_or(usize::MAX),
                },
                line: *line,
            })
            .collect()
    }

    /// The paragraphs of layout containers with lines on the page
    /// ([`Page::contained`](super::Page::contained)).
    pub(super) fn contained(&self) -> EcoVec<usize> {
        let mut out: Vec<usize> = Vec::new();
        for (k, _, cell) in &self.out.lines {
            let item = self.state.item + k;
            if let Some(path) = cell
                && let Some(Leaf::Container(_)) = self.flow.items.get(item).map(|i| &i.leaf)
                && let Some(p) = cell_origin(&self.flow.cells, item, path)
                && !out.contains(&p)
            {
                out.push(p);
            }
        }
        out.into_iter().collect()
    }

    /// The lines beside others ([`Page::beside`](super::Page::beside)).
    pub(super) fn beside(&self) -> EcoVec<BesideLine> {
        self.out
            .beside
            .iter()
            .map(|b| BesideLine {
                paragraph: self.paragraph(b.paragraph),
                ..b.clone()
            })
            .collect()
    }

    /// The `wrap` floats beside its paragraphs whose `align-point` names a
    /// part they do not have (SPEC §7.7), with the part.
    pub(super) fn wraps_without_part(&self) -> impl Iterator<Item = (Span, Name)> + use<'p> {
        self.flow.items[self.leaves()]
            .iter()
            .flat_map(|item| item.wraps.iter().map(|w| &w.float))
            .filter_map(|float| float.no_part.clone().map(|part| (float.span, part)))
    }

    /// The layout container at `path` in the flow: its leaf and, for one
    /// nested in others, the leaves of their child flows that lead to it.
    pub(super) fn container_at(&self, path: &[usize]) -> Option<&'p ContainerLeaf> {
        container_at(self.flow, path)
    }
}

/// Whether `state` is inside a leaf that a page broke.
pub(super) fn inside(state: &State) -> bool {
    state.line > 0 || !state.band.is_empty() || state.container.is_some()
}

/// The paragraph that leaf `item` of `flow` comes from, by index into the
/// build's text; `usize::MAX` for one that comes from none.
pub(super) fn paragraph_at(flow: &Flow, item: usize) -> usize {
    match flow.origins[item] {
        Origin::Paragraph(p) => p,
        Origin::Empty => usize::MAX,
    }
}

fn container_at<'f>(flow: &'f Flow, path: &[usize]) -> Option<&'f ContainerLeaf> {
    let (&last, outer) = path.split_last()?;
    let flow = match outer {
        [] => flow,
        _ => &container_at(flow, outer)?.flow,
    };
    match &flow.items.get(last)?.leaf {
        Leaf::Container(leaf) => Some(leaf),
        _ => None,
    }
}

/// The paragraph that leaf `path` of the band at leaf `item` comes from,
/// through the bands nested in its cells ([`CellLine::path`](run::CellLine::path)).
fn cell_origin(cells: &CellOrigins, item: usize, path: &[(usize, usize)]) -> Option<usize> {
    let ((c, j), rest) = path.split_first()?;
    let at = cells.partition_point(|(i, _)| *i < item);
    let (i, sources) = cells.get(at)?;
    if *i != item {
        return None;
    }
    let source = sources.get(*c)?;
    if rest.is_empty() {
        return match source.origins.get(*j)? {
            Origin::Paragraph(p) => Some(*p),
            Origin::Empty => None,
        };
    }
    cell_origin(&source.cells, *j, rest)
}

/// Adds the paragraphs in the cells of `band`, and of the grids nested in
/// them, whose leaves come from `sources`, with their lines there.
fn cell_paragraphs<'b>(
    band: &'b Band,
    sources: impl Iterator<Item = &'b CellSource>,
    out: &mut Vec<(usize, &'b ParagraphLayout)>,
) {
    for (cell, source) in band.cells.iter().zip(sources) {
        for (i, (item, origin)) in cell.flow.items.iter().zip(&source.origins).enumerate() {
            match (&item.leaf, origin) {
                (Leaf::Paragraph(info), Origin::Paragraph(p)) => {
                    out.push((*p, &info.layout));
                }
                (Leaf::Band(inner), _) => {
                    let at = source.cells.partition_point(|(k, _)| *k < i);
                    if let Some((_, nested)) = source.cells.get(at).filter(|(k, _)| *k == i) {
                        cell_paragraphs(inner, nested.iter(), out);
                    }
                }
                _ => {}
            }
        }
    }
}
