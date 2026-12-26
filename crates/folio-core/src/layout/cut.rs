//! Lines that end or start inside a cluster (SPEC §7.2, D-2114-1): *coef-*
//! and *ficient*, whose "ffi" is one glyph where the word is whole. Each
//! side of such a break is shaped again, as far as the shaper says the
//! division reaches, and both the paragraph builder, which measures lines,
//! and [`super::set`], which draws them, take their glyphs from here.
//!
//! What is shaped again on one side of a break is a stretch of its word
//! that does not depend on where the line's other edge is, so that the
//! builder measures each break once. Only a line whose two edges stand in
//! one stretch is shaped as a whole ([`Clusters::parts`]).

use std::ops::Range;

use folio_text::{Glyph, Item, ItemKind, Shaped};

/// The longest stretch shaped again, in glyphs: longer than what one
/// ligature or kerned pair changes, and a bound on the work of a break.
const STRETCH: usize = 16;

/// The glyphs of an item, whose clusters stand in order.
pub(super) struct Clusters<'a> {
    shaped: &'a Shaped,
    item: &'a Item,
    glyphs: &'a [Glyph],
}

/// The parts of a line's range of an item, in the order of the text: what
/// is shaped again at its start, what the paragraph's own glyphs show, and
/// what is shaped again at its end.
#[derive(Debug, Clone, Eq, PartialEq)]
pub(super) struct Parts {
    pub start: Range<usize>,
    pub middle: Range<usize>,
    pub end: Range<usize>,
}

impl<'a> Clusters<'a> {
    /// The clusters of an item, or `None` for one without glyphs, or whose
    /// clusters are out of order, which the shaper does not make.
    pub(super) fn new(shaped: &'a Shaped, item: &'a Item) -> Option<Self> {
        let ItemKind::Glyphs { glyphs, .. } = &item.kind else {
            return None;
        };
        let ordered = match item.is_rtl() {
            false => glyphs.is_sorted_by_key(|g| g.cluster),
            true => glyphs.is_sorted_by_key(|g| std::cmp::Reverse(g.cluster)),
        };
        ordered.then_some(Self {
            shaped,
            item,
            glyphs,
        })
    }

    /// The glyph at `i` in the order of the text.
    fn glyph(&self, i: usize) -> Option<&Glyph> {
        if self.item.is_rtl() {
            self.glyphs.get(self.glyphs.len().checked_sub(i + 1)?)
        } else {
            self.glyphs.get(i)
        }
    }

    /// How many glyphs show the text before byte `at`.
    fn before(&self, at: usize) -> usize {
        let show = |g: &Glyph| (g.cluster as usize) < at;
        if self.item.is_rtl() {
            self.glyphs.len() - self.glyphs.partition_point(|g| !show(g))
        } else {
            self.glyphs.partition_point(show)
        }
    }

    /// The byte the cluster of glyph `i` starts at: the item's end past the
    /// last.
    fn start_of(&self, i: usize) -> usize {
        self.glyph(i)
            .map_or(self.item.range.end, |g| g.cluster as usize)
    }

    /// Whether byte `at` is inside a cluster.
    pub(super) fn divides(&self, at: usize) -> bool {
        self.item.range.start < at
            && at < self.item.range.end
            && self.start_of(self.before(at)) != at
    }

    /// Whether a stretch may start at the cluster of glyph `i`, the first of
    /// its cluster: where the shaper says that the text may be divided, at
    /// either side of a space, whose width a line stretches, and where a
    /// stretch would be too long.
    fn bounds(&self, i: usize) -> bool {
        let at = self.start_of(i);
        let text = self.shaped.text();
        if i == 0 || at >= self.item.range.end || self.glyph(i).is_none_or(|g| g.safe_to_break) {
            return true;
        }
        let previous = self.before(self.start_of(i - 1));
        previous / STRETCH != i / STRETCH
            || text[at..].starts_with(char::is_whitespace)
            || text[..at].ends_with(char::is_whitespace)
    }

    /// The stretch around byte `at`, which divides a cluster.
    pub(super) fn stretch(&self, at: usize) -> Range<usize> {
        let mut end = self.before(at);
        let mut start = self.before(self.start_of(end.saturating_sub(1)));
        while !self.bounds(start) {
            start = self.before(self.start_of(start - 1));
        }
        while !self.bounds(end) {
            end = self.before(self.start_of(end) + 1);
        }
        let from = if start == 0 {
            self.item.range.start
        } else {
            self.start_of(start)
        };
        from..self.start_of(end)
    }

    /// The parts of `range` of the item that a line holds, or `None` where
    /// the line starts and ends in one stretch, all of which is shaped
    /// again ([`Clusters::alone`]).
    pub(super) fn parts(&self, range: Range<usize>) -> Option<Parts> {
        let from = if self.divides(range.start) {
            self.stretch(range.start).end
        } else {
            range.start
        };
        let to = if self.divides(range.end) {
            self.stretch(range.end).start
        } else {
            range.end
        };
        (from <= to).then(|| Parts {
            start: range.start..from,
            middle: from..to,
            end: to..range.end,
        })
    }

    /// The glyphs of the start of a line, `range`, shaped again.
    pub(super) fn starting(&self, range: Range<usize>) -> Vec<Glyph> {
        if range.is_empty() {
            return Vec::new();
        }
        let within = range.start..self.shaped.text().len();
        self.shaped.shape_part(self.item, range, within)
    }

    /// The glyphs of the end of a line, `range`, shaped again.
    pub(super) fn ending(&self, range: Range<usize>) -> Vec<Glyph> {
        if range.is_empty() {
            return Vec::new();
        }
        let within = 0..range.end;
        self.shaped.shape_part(self.item, range, within)
    }

    /// The glyphs of `range`, all that a line holds of its stretch, shaped
    /// again.
    pub(super) fn alone(&self, range: Range<usize>) -> Vec<Glyph> {
        self.shaped.shape_part(self.item, range.clone(), range)
    }

    /// The advance of the paragraph's own glyphs whose clusters start in
    /// `range`, in font units.
    pub(super) fn advance(&self, range: Range<usize>) -> i64 {
        (self.before(range.start)..self.before(range.end))
            .filter_map(|i| self.glyph(i))
            .map(|g| i64::from(g.x_advance))
            .sum()
    }
}

/// The advance of glyphs, in font units.
pub(super) fn advance(glyphs: &[Glyph]) -> i64 {
    glyphs.iter().map(|g| i64::from(g.x_advance)).sum()
}
