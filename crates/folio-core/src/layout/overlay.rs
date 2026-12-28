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

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use ecow::EcoVec;
use folio_component::Abs;

use super::flow::{Fx, Leaf, leaf_height};
use super::master::{BaselineGrid, BlockBox, GridAlign, GridSnap};
use super::paragraph::{ParagraphLayout, ParagraphStyle, SegmentMetrics};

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
    /// How far that font reaches where `line-height` sets the lines'
    /// distance: they stand on the grid as if they reached as far.
    font: Option<(Abs, Abs)>,
    /// How thick the lines of the grid are drawn, above their place.
    thickness: Abs,
    /// Whether the regions of a layout container put its lines on the grid,
    /// so that they only take the room a step has for them here.
    regions: bool,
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
                ascent: size * super::FALLBACK_HEIGHTS.ascent,
                descent: size * super::FALLBACK_HEIGHTS.descent,
            },
        }
    }
}

/// `height` in whole lines `step` apart, as many as hold it.
pub(super) fn whole_lines(height: Abs, step: Abs) -> Abs {
    step * (height.to_pt() / step.to_pt() - FUZZ).ceil().max(0.0)
}

/// How far `y` is past the last of the lines `step` apart, one of which is
/// at zero.
pub(super) fn past_line(y: Abs, step: Abs) -> Abs {
    let lines = y.to_pt() / step.to_pt();
    let rest = lines - (lines + FUZZ).floor();
    Abs::pt(rest.max(0.0) * step.to_pt())
}

impl OnGrid {
    /// The lines of `layout` on the grid, one after another without
    /// leading: each stands, its descent just above a line of the grid, on
    /// the next one it is clear of the line before it on.
    ///
    /// A step of at least the font size holds a line of its text, though
    /// the font's own ascent and descent may be taller. In a layout
    /// container, only their ascent changes, by what a step lacks for them:
    /// its regions put them on the grid.
    pub(super) fn paragraph(&self, layout: &ParagraphLayout) -> Arc<ParagraphLayout> {
        let (grid, strut) = (self.grid, self.strut);
        let below = strut.size * CLEARANCE + self.thickness;
        let slack = if strut.size <= grid.step {
            (strut.ascent + strut.descent + below - grid.step).max(Abs::zero())
        } else {
            Abs::zero()
        };
        let mut layout = layout.clone();
        if let Some((ascent, descent)) = self.font {
            let mut lower = Abs::zero();
            for line in layout.lines.make_mut() {
                let above = (ascent - line.ascent).max(Abs::zero());
                let below = (descent - line.descent).max(Abs::zero());
                line.ascent += above;
                line.descent += below;
                lower += above;
                line.baseline += lower;
                lower += below;
            }
            layout.height += lower;
        }
        if self.regions {
            let mut above = Abs::zero();
            for line in layout.lines.make_mut() {
                above += slack;
                line.ascent -= slack;
                line.baseline -= above;
            }
            layout.height -= above;
            return Arc::new(layout);
        }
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

/// Where a layout container lies over the lines of a space: the grid its
/// child flow's lines snap to, as a page's (SPEC §7.3), and how far below
/// one of the lines it starts.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub(super) struct SetOver {
    /// The grid of its baselines, from its top; `None` where its lines
    /// keep their own spacing.
    pub grid: Option<BaselineGrid>,
    step: Abs,
    top: Abs,
    /// How far below a line its last part ends: on one with a grid, else
    /// where its columns end in the flow, so that what follows it stands on
    /// the lines wherever pages break it.
    foot: Abs,
}

impl SetOver {
    /// It for a container `height` tall in the flow: that, or as much more
    /// as has one with a grid end on a line.
    pub(super) fn ending(self, height: Abs) -> Self {
        match self.grid {
            Some(_) => self,
            None => Self {
                foot: past_line(self.top + height, self.step),
                ..self
            },
        }
    }

    /// `height`, the end of its last part, or as much more as has it end as
    /// far below a line as in the flow.
    pub(super) fn whole(self, height: Abs) -> Abs {
        whole_lines(self.top + height - self.foot, self.step) + self.foot - self.top
    }

    /// The most of `room` below its top that ends so.
    pub(super) fn room(self, room: Abs) -> Abs {
        let lines = (self.top + room - self.foot).to_pt() / self.step.to_pt() + FUZZ;
        (self.step * lines.floor().max(0.0) + self.foot - self.top).max(Abs::zero())
    }

    /// The same for a part that goes on in the next region, which ends on a
    /// line; `None` where every part does.
    pub(super) fn broken(self) -> Option<Self> {
        (self.foot != Abs::zero()).then_some(Self {
            foot: Abs::zero(),
            ..self
        })
    }

    /// It in a block that moved `by` down as a whole.
    pub(super) fn lowered(self, by: Abs) -> Self {
        Self {
            top: past_line(self.top + by, self.step),
            foot: past_line(self.foot + by, self.step),
            ..self
        }
    }

    /// How much more room `lines` lines of it take than at their own
    /// spacing, at most.
    pub(super) fn spread(self, lines: usize) -> Abs {
        self.step * lines as f64
    }

    /// The same where it goes on in another region, which starts on a line.
    pub(super) fn resumed(self) -> Self {
        let grid = self.grid.map(|grid| BaselineGrid {
            offset: Abs::pt(
                (grid.offset + self.top)
                    .to_pt()
                    .rem_euclid(grid.step.to_pt()),
            ),
            ..grid
        });
        Self {
            grid,
            top: Abs::zero(),
            ..self
        }
    }
}

/// The lines a space has, and what lies over it, of a block whose lines
/// are not all known as the flow is built: a page or a layout container
/// breaks its paragraphs again at another width, or it holds a container,
/// which is as tall as its columns turn out. The space's blank lines
/// ([`Spare`]) are sized by it as they are read.
#[derive(Debug, Clone)]
pub(super) struct Spares {
    /// The distance between two lines.
    step: Abs,
    /// How many lines the space has alone.
    pub count: usize,
    /// How tall its content is in the flow.
    height: Abs,
    /// The leaves in it whose height may change, with the blocks around
    /// each, counted back from the first blank line.
    leaves: Vec<(usize, Leaf, Vec<Arc<BlockBox>>)>,
    /// The hash of the above, which each blank line repeats.
    hash: u64,
}

impl PartialEq for Spares {
    fn eq(&self, other: &Self) -> bool {
        let key = |s: &Self| (s.hash, s.step, s.count, s.height);
        key(self) == key(other) && self.leaves == other.leaves
    }
}

impl Eq for Spares {}

impl Hash for Spares {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.hash.hash(state);
    }
}

impl Spares {
    pub(super) fn new(
        step: Abs,
        count: usize,
        height: Abs,
        leaves: Vec<(usize, Leaf, Vec<Arc<BlockBox>>)>,
    ) -> Self {
        let mut hasher = Fx::default();
        (step, count, height, &leaves).hash(&mut hasher);
        Self {
            step,
            count,
            height,
            leaves,
            hash: hasher.finish(),
        }
    }

    /// How tall the content is, where `leaf` gives the height of each leaf
    /// in the region it is set in.
    pub(super) fn height(&self, leaf: impl Fn(usize, &Leaf, &[Arc<BlockBox>]) -> Abs) -> Abs {
        let mut height = self.height;
        for (back, at, blocks) in &self.leaves {
            height += leaf(*back, at, blocks) - leaf_height(at);
        }
        height.max(Abs::zero())
    }
}

/// One of the blank leaves below what lies over a space: the rest of the
/// content's last line, then as many as the space has lines, of which the
/// last are the lines left empty and those before them have no height.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(super) struct Spare {
    pub of: Arc<Spares>,
    /// Which it is, from 0.
    pub index: usize,
}

impl Spare {
    /// How tall it is below content `height` tall.
    pub(super) fn height(&self, height: Abs) -> Abs {
        let step = self.of.step;
        let lines = height.to_pt() / step.to_pt();
        let taken = (lines - FUZZ).ceil().max(0.0);
        match self.index {
            0 if (taken - lines).abs() <= FUZZ => Abs::zero(),
            0 => step * taken - height,
            index if index > taken as usize => step,
            _ => Abs::zero(),
        }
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
        style: &ParagraphStyle,
    ) -> Option<OnGrid> {
        let on = self.on(snap, top, segments, style.font_size)?;
        Some(OnGrid {
            font: style.strut.map(|s| s.font),
            ..on
        })
    }

    /// The same for text of `size` whose lines have no `line-height`.
    fn on(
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
            font: None,
            thickness,
            regions: false,
        })
    }

    /// The same for a paragraph in a layout container over the lines, whose
    /// regions put its lines on them ([`Self::set`]).
    pub(super) fn in_regions(
        &self,
        snap: GridSnap,
        segments: &[SegmentMetrics],
        style: &ParagraphStyle,
    ) -> Option<OnGrid> {
        let on = self.paragraph(snap, Abs::zero(), segments, style)?;
        Some(OnGrid {
            regions: true,
            ..on
        })
    }

    /// The lines as they lie behind a cell of a table whose rows are whole
    /// lines, which starts `top` below the top of the content, or on a line
    /// for `None`.
    pub(super) fn cell(&self, top: Option<Abs>) -> Self {
        let top = top.unwrap_or(self.grid.offset);
        let step = self.grid.step;
        let offset = (self.grid.offset - top).to_pt().rem_euclid(step.to_pt());
        Self {
            block: self.block.clone(),
            grid: BaselineGrid {
                step,
                offset: Abs::pt(offset),
            },
            ends: EcoVec::new(),
            tops: EcoVec::new(),
            drawn: Abs::zero(),
            height: Abs::zero(),
        }
    }

    /// How far apart the lines are.
    pub(super) fn step(&self) -> Abs {
        self.grid.step
    }

    /// The height of a row at least `height` tall whose cells lie over the
    /// lines as this one does ([`Self::cell`]), which ends on a line.
    pub(super) fn rows(&self, height: Abs) -> Abs {
        self.grid.snap(height)
    }

    /// How a layout container that starts `top` below the top of the
    /// content lies over the lines, its text's first paragraph set in
    /// `segments` of `size`.
    pub(super) fn set(
        &self,
        snap: GridSnap,
        top: Abs,
        segments: &[SegmentMetrics],
        size: Abs,
    ) -> SetOver {
        let on = self.on(snap, top, segments, size);
        SetOver {
            grid: on.map(|on| {
                let descent = on.strut.descent + on.strut.size * CLEARANCE + on.thickness;
                let offset = (on.grid.offset - descent).to_pt();
                BaselineGrid {
                    offset: Abs::pt(offset.rem_euclid(on.grid.step.to_pt())),
                    ..on.grid
                }
            }),
            step: self.grid.step,
            top: past_line(top - self.grid.offset, self.grid.step),
            foot: Abs::zero(),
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
    /// The place of a leaf that starts `top` below a line, with nothing
    /// above it from there on that draws the lines.
    pub(super) fn below_line(top: Abs) -> Self {
        Self {
            from: top,
            top,
            within: None,
        }
    }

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

    /// Where the leaf starts, below the top of the content.
    pub(super) fn top(self) -> Abs {
        self.top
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
