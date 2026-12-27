//! The widths that pages and regions give a flow's blocks and notes beside
//! its own (D-851-1).

use std::sync::Arc;

use ecow::EcoVec;
use folio_component::{Abs, Location};

use crate::layout::master::{BlockBox, PageMaster};
use crate::layout::page::{Placing, Reach};

/// How far apart widths that count as one are, in points.
pub(super) const SAME_WIDTH: f64 = 0.001;

/// How a page or a container's region sets the blocks of a flow that take
/// in the page's margin column (`extend`, SPEC §7.1), or that stand in one
/// that does: the widths its grids are laid out at beside the flow's own
/// (D-851-1).
#[derive(Debug, Copy, Clone, PartialEq)]
pub(in crate::layout) struct Setting {
    /// How much wider the region is than the flow's body.
    pub(super) widen: Abs,
    /// The same for a block that the container sets across its regions.
    pub(super) across: Abs,
    /// How far a block that takes in the margin column reaches past the
    /// body.
    pub(super) reach: Reach,
    /// Whether the column stands in the outer margin.
    pub(super) outer: bool,
}

impl Eq for Setting {}

impl Setting {
    /// That of a region `widen` wider than the flow's body.
    pub(super) fn wider(widen: Abs) -> Self {
        Self {
            widen,
            across: Abs::zero(),
            reach: Reach::default(),
            outer: false,
        }
    }

    /// The setting of the pages of `master`, where they have a margin
    /// column.
    pub(in crate::layout) fn of(master: &PageMaster) -> Option<Self> {
        let reach = Reach::of(master);
        (!reach.is_zero()).then(|| Self {
            widen: Abs::zero(),
            across: Abs::zero(),
            reach,
            outer: master.margin_column.is_some_and(|c| c.outer),
        })
    }

    /// The innermost of the blocks `stack` as it stands in it.
    pub(super) fn placed(&self, stack: &[(Arc<BlockBox>, Location)]) -> Option<Arc<BlockBox>> {
        let covers = |b: &BlockBox| !self.reach.is_zero() && b.extend.covers(self.outer);
        Placing::of(stack.iter().map(|(b, _)| b), self.widen, self.reach, covers).0
    }
}

/// The widths that the pages set notes at beside the body of the flow they
/// are anchored in (D-1988-1): the tables in a note are laid out at each
/// that may hold it ([`Band::others`](super::band::Band::others)), as the
/// note may go on, or move on,
/// to a page of another master.
#[derive(Debug, Clone, Default, Eq, PartialEq)]
pub(in crate::layout) struct NoteWidths {
    /// Those of the feet of the pages, for footnotes, and of the regions of
    /// the layout containers around their anchors, which may set them.
    pub(super) foot: EcoVec<Setting>,
    /// The width of each margin column, for margin notes, with the space
    /// between it and the body, which a figure with `bleed` spans too.
    columns: EcoVec<(Abs, Abs)>,
}

impl NoteWidths {
    /// Those on the pages of `masters`, for a flow in a body `body` wide.
    pub(in crate::layout) fn of(masters: &[PageMaster], body: Abs) -> Self {
        let mut out = Self::default();
        for master in masters {
            let foot = Setting::wider(master.body.size.width - body);
            if master.body.size.width != body && !out.foot.contains(&foot) {
                out.foot.push(foot);
            }
            if let Some(column) = master.margin_column() {
                let width = column.size.width;
                let column = (width, Reach::of(master).total() - width);
                if !out.columns.contains(&column) {
                    out.columns.push(column);
                }
            }
        }
        out
    }

    /// Those of a margin note, for a flow in a body `body` wide: the
    /// columns no narrower than its `note-min-width`, `min`, and with its
    /// `bleed` where it has one.
    pub(super) fn margin(&self, body: Abs, min: Abs, bleed: Abs) -> EcoVec<Setting> {
        let mut out = EcoVec::new();
        for &(width, gap) in self.columns.iter().filter(|(width, _)| *width >= min) {
            out.push(Setting::wider(width - body));
            if bleed > Abs::zero() {
                out.push(Setting::wider(width + bleed + gap - body));
            }
        }
        out
    }
}
