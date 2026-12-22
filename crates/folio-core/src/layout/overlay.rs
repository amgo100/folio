//! Content laid over the space that stands for it (SPEC §6.3, D-1327-1):
//! `display: overlay`.
//!
//! The lines the space draws, its ruled lines or the finest level of its
//! `background-grid`, are a baseline grid of its own ([`BlockBox::lines`]),
//! which content snaps to by the options of the page's (`grid-snap`,
//! `grid-snap-align`, SPEC §7.3). The page's grid is met as pages are
//! broken, when a block's place is known; this one is met as the flow is
//! built, since its lines do not depend on where the block stands, and the
//! lines the content leaves empty and what breaks between them cost do
//! depend on it. The builder of the flow keeps how far down the space the
//! content reaches ([`Overlay`]) and sets each paragraph on the grid
//! ([`OnGrid`]) as it makes its leaf.

use std::sync::Arc;

use ecow::EcoVec;
use folio_component::Abs;

use super::master::{BaselineGrid, BlockBox, GridAlign, GridSnap};
use super::paragraph::{ParagraphLayout, SegmentMetrics};

/// How much of a step rounding may take.
const FUZZ: f64 = 1e-6;

/// How far a line's descent stands clear of the line of the grid below it,
/// in ems, so that a denominator does not touch a rule.
const CLEARANCE: f64 = 0.1;

/// How a paragraph's lines stand on the grid of the space they lie over.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct OnGrid {
    /// The grid, from the top of the paragraph.
    grid: BaselineGrid,
    /// The font its lines stand by.
    strut: Strut,
    /// How thick the lines of the grid are drawn, above their place.
    thickness: Abs,
}

/// The font of a paragraph's text: its lines stand at one height by it,
/// whatever else they hold.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
struct Strut {
    size: Abs,
    ascent: Abs,
    descent: Abs,
}

impl Strut {
    /// That of the largest of `segments`, the first of several, or of text
    /// `size` high where there are none.
    fn of(segments: &[SegmentMetrics], size: Abs) -> Self {
        let mut largest: Option<&SegmentMetrics> = None;
        for m in segments {
            if largest.is_none_or(|l| m.size > l.size) {
                largest = Some(m);
            }
        }
        match largest {
            Some(m) => Self {
                size: m.size,
                ascent: m.ascent - m.shift,
                descent: m.descent + m.shift,
            },
            None => Self {
                size,
                ascent: size * super::FALLBACK_ASCENT,
                descent: size * super::FALLBACK_DESCENT,
            },
        }
    }
}

impl OnGrid {
    /// The lines of `layout` on the grid, one after another without
    /// leading: each stands, its descent just above a line of the grid, on
    /// the next one it is clear of the line before it on.
    ///
    /// A step of at least the font size holds a line of its text, though
    /// the font's own ascent and descent may be taller.
    pub(super) fn paragraph(&self, layout: &ParagraphLayout) -> Arc<ParagraphLayout> {
        let (grid, strut) = (self.grid, self.strut);
        let below = strut.size * CLEARANCE + self.thickness;
        let slack = if strut.size <= grid.step {
            (strut.ascent + strut.descent + below - grid.step).max(Abs::zero())
        } else {
            Abs::zero()
        };
        let mut layout = layout.clone();
        let mut y = Abs::zero();
        for line in layout.lines.make_mut() {
            let foot = strut.descent.max(line.descent) + below;
            let mut end = grid.snap(y + line.ascent + foot - slack);
            if (end - y).to_pt() <= FUZZ {
                end += grid.step;
            }
            // Text alone needs no more room than its size, such as below a
            // border that takes a little of the first step.
            let text = line.ascent <= strut.ascent && line.descent <= strut.descent;
            let near = grid.snap(y);
            if text && near < end && near - y >= strut.size + below {
                end = near;
            }
            line.baseline = end - foot;
            line.ascent = line.baseline - y;
            line.descent = foot;
            y = end;
        }
        layout.height = y;
        Arc::new(layout)
    }
}

/// The open block whose content lies over the lines of its space.
#[derive(Debug, Clone)]
pub(super) struct Overlay {
    /// Its box, as the flow opened it.
    pub block: Arc<BlockBox>,
    /// The grid its lines are, from the top of its content.
    grid: BaselineGrid,
    /// How far below the top of its content each leaf in it ends, in order.
    pub ends: EcoVec<Abs>,
    /// How far below it each starts.
    pub tops: EcoVec<Abs>,
    /// How far below it the last leaf itself ends, which draws the lines of
    /// the space down to there.
    drawn: Abs,
    /// How far below the top of its content the content set so far reaches,
    /// the leading, padding and borders after its last leaf left out.
    pub height: Abs,
}

impl Overlay {
    /// One for `block`, with nothing set yet; `None` for a block whose
    /// content lies over no lines.
    pub(super) fn of(block: &Arc<BlockBox>) -> Option<Self> {
        Some(Self {
            block: block.clone(),
            grid: block.lines()?,
            ends: EcoVec::new(),
            tops: EcoVec::new(),
            drawn: Abs::zero(),
            height: Abs::zero(),
        })
    }

    /// How far apart its lines are.
    pub(super) fn step(&self) -> Abs {
        self.grid.step
    }

    /// The first of its lines at or below `y`, from the top of its content.
    pub(super) fn snap(&self, y: Abs) -> Abs {
        self.grid.snap(y)
    }

    /// Its lines for content that starts `top` below the top of its own,
    /// such as a cell of a table in it: nothing of that content set yet,
    /// and its leaves drawing none of the lines, which the leaves that hold
    /// it draw.
    pub(super) fn within(&self, top: Abs) -> Self {
        Self {
            block: self.block.clone(),
            grid: BaselineGrid {
                offset: self.grid.offset - top,
                ..self.grid
            },
            ends: EcoVec::new(),
            tops: EcoVec::new(),
            drawn: Abs::zero(),
            height: Abs::zero(),
        }
    }

    /// How many whole lines there are in `height`, from the top of the
    /// content, and what is left of it.
    pub(super) fn lines(&self, height: Abs) -> (usize, Abs) {
        let step = self.grid.step;
        let lines = (height.to_pt() / step.to_pt() + FUZZ).floor().max(0.0);
        let rest = height - step * lines;
        let rest = if rest.to_pt() <= FUZZ * step.to_pt() {
            Abs::zero()
        } else {
            rest
        };
        (lines as usize, rest)
    }

    /// How a paragraph that starts `top` below the top of the content
    /// stands on the grid, by the `grid-snap` of its block, as on a page's
    /// (SPEC §7.3): `None` where its lines do not snap.
    pub(super) fn paragraph(
        &self,
        snap: GridSnap,
        top: Abs,
        segments: &[SegmentMetrics],
        size: Abs,
    ) -> Option<OnGrid> {
        let grid = match snap {
            GridSnap::Auto | GridSnap::Lines | GridSnap::Rows => self.grid,
            GridSnap::Fraction(fraction) => self.grid.fraction(fraction),
            GridSnap::Block | GridSnap::None => return None,
        };
        let thickness = self
            .block
            .rules
            .as_ref()
            .and_then(|r| r.stroke.as_ref())
            .map_or(Abs::zero(), |s| s.thickness);
        Some(OnGrid {
            grid: BaselineGrid {
                offset: grid.offset - top,
                ..grid
            },
            strut: Strut::of(segments, size),
            thickness,
        })
    }

    /// Its lines as a baseline grid for content that starts `top` below
    /// the top of its own and is set where they are met as pages are
    /// broken, such as a layout container's child flow (#1679): the place
    /// of the baselines of text of `segments`, or `size` high, standing on
    /// them as a paragraph's lines do, from `top`, within one step; on a
    /// finer grid where `snap` is a ratio.
    pub(super) fn baselines(
        &self,
        snap: GridSnap,
        top: Abs,
        segments: &[SegmentMetrics],
        size: Abs,
    ) -> BaselineGrid {
        let grid = match snap {
            GridSnap::Fraction(fraction) => self.grid.fraction(fraction),
            _ => self.grid,
        };
        let strut = Strut::of(segments, size);
        let thickness = self
            .block
            .rules
            .as_ref()
            .and_then(|r| r.stroke.as_ref())
            .map_or(Abs::zero(), |s| s.thickness);
        let foot = strut.descent + strut.size * CLEARANCE + thickness;
        let step = grid.step.to_pt();
        let offset = (grid.offset - top - foot).to_pt().rem_euclid(step);
        BaselineGrid {
            step: grid.step,
            offset: Abs::pt(if offset >= step - FUZZ { 0.0 } else { offset }),
        }
    }

    /// What `grid-snap-align` puts above `block`, which snaps as a whole and
    /// would end `end` below the top of the content, of what is
    /// left of its last line (SPEC §7.3). The rest is taken by the line
    /// after it, which snaps.
    pub(super) fn above(&self, block: &BlockBox, end: Abs) -> Abs {
        if block.grid_snap == GridSnap::None {
            return Abs::zero();
        }
        let excess = (self.grid.snap(end) - end).max(Abs::zero());
        match block.grid_align {
            GridAlign::Below => Abs::zero(),
            GridAlign::Above => excess,
            GridAlign::Centre => excess / 2.0,
        }
    }

    /// Notes a leaf set in it, from `top` to `end` below the top of its
    /// content.
    pub(super) fn leaf(&mut self, top: Abs, end: Abs) -> Over {
        let from = std::mem::replace(&mut self.drawn, end);
        self.height = end;
        self.ends.push(end);
        self.tops.push(top);
        Over {
            from,
            top,
            within: None,
        }
    }

    /// Notes that its last `leaves` leaves stand `by` lower than they were
    /// noted to; they draw its lines where `own`.
    pub(super) fn shift(&mut self, leaves: usize, by: Abs, own: bool) {
        self.height += by;
        if own {
            self.drawn += by;
        }
        for at in [&mut self.ends, &mut self.tops] {
            for at in at.make_mut().iter_mut().rev().take(leaves) {
                *at += by;
            }
        }
    }

    /// Whether lines of the first `lines` are below its last leaf.
    pub(super) fn undrawn(&self, lines: usize) -> bool {
        self.lines(self.drawn).0 < lines
    }

    /// Notes that its last leaf ends `by` lower than it was noted to.
    pub(super) fn lower(&mut self, by: Abs) {
        self.height += by;
        if let Some(end) = self.ends.make_mut().last_mut() {
            *end = self.height;
        }
    }

    /// Notes the leaves of `inner`, a block in it over lines of its own
    /// that has just ended. They draw those: the leaf after them draws the
    /// lines of this one behind them.
    pub(super) fn take(&mut self, inner: &Self) {
        let top = self.height;
        self.ends.extend(inner.ends.iter().map(|end| top + *end));
        self.tops.extend(inner.tops.iter().map(|at| top + *at));
        self.height += inner.height;
    }
}

/// Where a leaf lies over the lines of a space, below the top of the
/// content of the block they are of. The page builder draws the lines with
/// the leaves that lie over them, wherever a page breaks: each those from
/// the end of the leaf before it to its own.
#[derive(Debug, Default, Copy, Clone, Eq, PartialEq, Hash)]
pub(super) struct Over {
    /// Where the leaf before it ends.
    from: Abs,
    /// Where it starts itself.
    top: Abs,
    /// How far below the top of the content of the next block around that
    /// one that lies over lines too the content of that one starts.
    pub(super) within: Option<Abs>,
}

impl Over {
    /// The place of the leaf moved `by` down, with the leaf before it
    /// unless it is the `first` that moves.
    pub(super) fn shift(&mut self, by: Abs, first: bool) {
        self.top += by;
        if !first {
            self.from += by;
        }
    }

    /// How far below the leaf's top the lines a `step` apart are that its
    /// part ending `end` below it draws: those after the part `before`
    /// ends at, or, for the leaf's first, after the leaf before it ends.
    pub(super) fn lines(
        self,
        before: Option<Abs>,
        end: Abs,
        step: Abs,
    ) -> impl Iterator<Item = Abs> {
        let index = |y: Abs| (y.to_pt() / step.to_pt() + FUZZ).floor().max(0.0) as usize;
        let from = before.map_or(self.from, |before| self.top + before);
        let lines = index(from) + 1..=index(self.top + end);
        lines
            .take(super::MAX_RULE_LINES)
            .map(move |line| step * line as f64 - self.top)
    }

    /// How far below the leaf's top the content starts of the block around
    /// the one it lies over the lines of, which lies over lines too.
    pub(super) fn around(self) -> Option<Abs> {
        Some(-self.top - self.within?)
    }

    /// How far below the leaf's top the first line is that the part of it
    /// ending `end` below it leaves to what follows.
    pub(super) fn next(self, end: Abs, step: Abs) -> Abs {
        let drawn = ((self.top + end).to_pt() / step.to_pt() + FUZZ).floor();
        step * (drawn.max(0.0) + 1.0) - self.top
    }
}
