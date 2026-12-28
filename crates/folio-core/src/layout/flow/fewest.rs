//! The fewest lines of a block that a page break inside it leaves on either
//! side (`break-min-lines`, SPEC §7.1, D-2216-1).

use folio_component::Abs;
use folio_syntax::Span;

use super::WIDOW;
use super::boundary::{Boundary, Constraint};
use super::heights::leaf_height;
use super::leaf::{Item, Leaf};
use crate::layout::TextLineBox;
use crate::layout::paragraph::Line;

/// What `break-min-lines` of a block asks of the breaks inside one of its
/// leaves.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct Fewest {
    /// The fewest lines on either side of a break.
    min: usize,
    /// How many lines of the block stand above the leaf and below it, up to
    /// `min`, so that an edit further away leaves the leaf as it was.
    above: usize,
    below: usize,
    /// How far apart the block's own lines are, from one baseline to the
    /// next, and the leading in that: what counts the lines of something
    /// taller than a line.
    pitch: Abs,
    leading: Abs,
    /// The block.
    span: Span,
}

impl Fewest {
    /// That of the block at `span`, whose text is set in lines as `line`,
    /// for a leaf with nothing of the block around it.
    pub(super) fn new(min: usize, line: &TextLineBox, span: Span) -> Self {
        Self {
            min,
            above: 0,
            below: 0,
            pitch: line.height(),
            leading: line.leading,
            span,
        }
    }

    /// Adds what the block asks of the breaks between and inside `items`,
    /// all its leaves.
    pub(super) fn keep(self, items: &mut [Item]) {
        let counts: Vec<usize> = items.iter().map(|i| self.of_item(i)).collect();
        let total: usize = counts.iter().sum();
        let mut above = 0;
        for (i, (item, count)) in items.iter_mut().zip(counts).enumerate() {
            let below = total - above;
            if i > 0 {
                self.cost(above, below, &mut item.before);
            }
            let after = below - count;
            let near = above < self.min || after < self.min;
            if near && matches!(item.leaf, Leaf::Paragraph(_) | Leaf::Band(_)) {
                item.fewest.push(Self {
                    above: above.min(self.min),
                    below: after.min(self.min),
                    ..self
                });
            }
            above += count;
        }
    }

    /// Adds to `out` what a break before line `at` of a paragraph's `lines`
    /// costs.
    pub(super) fn between(&self, lines: &[Line], at: usize, out: &mut Boundary) {
        // Counted from the break outwards, and no further than needed.
        let count = |from: usize, lines: &mut dyn Iterator<Item = &Line>| {
            let mut n = from;
            while n < self.min
                && let Some(line) = lines.next()
            {
                n += self.of_line(line);
            }
            n
        };
        let above = count(self.above, &mut lines[..at].iter().rev());
        let below = count(self.below, &mut lines[at..].iter());
        self.cost(above, below, out);
    }

    /// Adds to `out` what a break inside a band `height` tall costs that
    /// leaves `rest` of it for the next page.
    pub(in crate::layout) fn in_band(&self, height: Abs, rest: Abs, out: &mut Boundary) {
        let above = self.above + self.lines(height - rest);
        self.cost(above, self.below + self.lines(rest), out);
    }

    /// Adds the cost of a break with `above` lines of the block above it and
    /// `below` lines below.
    fn cost(&self, above: usize, below: usize, out: &mut Boundary) {
        if above < self.min {
            out.penalty += WIDOW;
            out.constraints.push(Constraint::BlockOrphan(self.span));
        }
        if below < self.min {
            out.penalty += WIDOW;
            out.constraints.push(Constraint::BlockWidow(self.span));
        }
    }

    /// How many lines a leaf counts as.
    fn of_item(&self, item: &Item) -> usize {
        match &item.leaf {
            Leaf::Paragraph(paragraph) => {
                let lines = paragraph.layout.lines.iter();
                lines.map(|line| self.of_line(line)).sum()
            }
            Leaf::Empty => 0,
            leaf @ (Leaf::Box(_) | Leaf::Band(_) | Leaf::Container(_)) => {
                self.lines(leaf_height(leaf) - item.blank_top)
            }
        }
    }

    /// How many lines a line of a paragraph counts as: one, or more where a
    /// picture or a formula makes it as tall as more.
    fn of_line(&self, line: &Line) -> usize {
        self.lines(line.ascent + line.descent).max(1)
    }

    /// How many of the block's own lines stand in `height`: at least one in
    /// any height at all.
    fn lines(&self, height: Abs) -> usize {
        if height.to_pt() <= 1e-6 {
            return 0;
        }
        let lines = (height + self.leading).to_pt() / self.pitch.to_pt().max(1.0);
        ((lines + 1e-6).floor() as usize).max(1)
    }
}
