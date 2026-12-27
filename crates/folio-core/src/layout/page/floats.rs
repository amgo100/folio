//! Floats in the page builder (SPEC §7.5): the floats a page places at
//! the top and foot of its body, here in the flow, or on a page of floats
//! alone, and the queue of those that wait.
//!
//! A float leaves the flow at its anchor ([`Float`]) and is anchored
//! before the leaf after it ([`Item::floats`](super::super::flow::Item)),
//! or at the end of the flow. As the page builder reads the leaves of a
//! page, the floats anchored before each join the page's floats, after the
//! floats earlier pages left waiting, and each is placed once, in order,
//! where it fits:
//!
//! - **Here**, an `auto` float, where its anchor stands, when it fits
//!   there whole: in the flow, between the blocks around its anchor.
//! - At the **top** or the **foot** of the body: an `auto` float at the
//!   one nearer its anchor, the top on a tie, and a waiting float at the
//!   top first; a `top` or `bottom` float only there. The floats of a page
//!   take at most `float-area-max` of its body, leave its text at least
//!   `text-area-min`, and at most `max-floats-top` of them stand at its
//!   top. A float anchored on the page is placed only where the content
//!   read so far still fits beside it: a float never pushes text that
//!   stands before its anchor off the page.
//! - Otherwise it **waits** for the next page. A float waits behind the
//!   floats of its class (`float-order`) that wait, so each class keeps
//!   its source order. A `page` float always waits for a page of floats.
//!
//! A `wrap` float written in or before a paragraph is not anchored before
//! the leaf after it but belongs to that paragraph
//! ([`Item::wraps`](super::super::flow::Item)): it stands beside it, level
//! with its first line or its anchor's, and the page builder places it as
//! it reads the paragraph's first line (SPEC §7.7, D-1778-1).
//!
//! A page of floats alone comes before the next page of text when a `page`
//! float waits, or a float has waited `max-defer` pages and still does not
//! fit at the top or foot of that page; and after the end of the flow
//! while floats wait. It places the waiting floats in order from the top of
//! its body, as many as fit, and at least one, which overflows the page
//! with a warning when it is taller.
//!
//! A break whose anchored floats wait costs [`DEFER`] each, so the page
//! builder weighs a float that waits against a page that ends before its
//! anchor. The queue a page leaves for the next ([`Waiting`]) is part of
//! the layout part of the flow state (§2.3), which keys the page cache: a
//! float holds no position in the document, so a page that places it is
//! found in the cache after an edit before it.

use std::sync::Arc;

use ecow::{EcoString, EcoVec};
use folio_component::{Abs, FragmentItem, Point, Size};
use folio_syntax::Span;

use super::super::flow::{
    AlignPoint, Boundary, Float, FloatPlace, Level, Part, Walk, WrapRules, WrapSide,
};
use super::super::footnote::NoteSet;
use super::run::{PageRequest, Run, layout_page};
use super::{BesideLine, EPSILON, State};
use crate::locate::Location;

/// The cost of a page break that leaves a float anchored on the page
/// waiting for a later one.
pub(super) const DEFER: f64 = 10.0;

/// The float areas a layout container offers in its regions (SPEC §3.3,
/// §7.5): whether floats of its child flow may stand at the top of a
/// region, and at its foot. A float the container's areas cannot take, or
/// one with `float-area: page` or `placement: page`, is handed back to the
/// page builder (D-1121-1).
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub(in crate::layout) struct Edges {
    pub(in crate::layout) top: bool,
    pub(in crate::layout) bottom: bool,
}

/// A float waiting for a page: the float, and how many pages it has
/// waited after the page of its anchor.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct Waiting {
    pub(in crate::layout) float: Arc<Float>,
    pub(in crate::layout) waited: usize,
}

/// What a page's master gives its floats (SPEC §7.5): the share of the
/// body they may take at most, the share the text keeps at least, and how
/// many may stand at the top.
#[derive(Debug, Copy, Clone, PartialEq)]
pub(in crate::layout) struct Limits {
    pub(in crate::layout) area: f64,
    pub(in crate::layout) text: f64,
    pub(in crate::layout) top: usize,
}

impl Limits {
    /// The limits of the page properties' initial values.
    pub(in crate::layout) const DEFAULT: Self = Self {
        area: 0.7,
        text: 0.2,
        top: 2,
    };
}

impl Eq for Limits {}

impl std::hash::Hash for Limits {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.area.to_bits().hash(state);
        self.text.to_bits().hash(state);
        self.top.hash(state);
    }
}

/// A float laid out whole at the page's width: its items, from the top
/// of its box and the left of the body, and how tall its box is.
#[derive(Debug, Clone)]
pub(in crate::layout) struct Laid {
    pub(in crate::layout) items: EcoVec<(Point, FragmentItem)>,
    pub(in crate::layout) height: Abs,
    /// Its first and last baselines, from the top of its box, if it has
    /// lines.
    pub(in crate::layout) baselines: Option<(Abs, Abs)>,
    /// What its layout reports, as `page-overflow` warnings of the page
    /// that places it: what does not fit, and page breaks it cannot make.
    pub(in crate::layout) reports: EcoVec<(Span, EcoString)>,
    /// The first baseline of the part its `align-point` names, from the top
    /// of its box.
    part: Option<Abs>,
}

impl Laid {
    /// How far below the top of its box its point `point` is (SPEC §7.1).
    fn point(&self, point: AlignPoint) -> Abs {
        let first = self.baselines.map_or(self.height, |(first, _)| first);
        match point {
            AlignPoint::Auto | AlignPoint::Top => Abs::zero(),
            AlignPoint::Center => self.height / 2.0,
            AlignPoint::Bottom => self.height,
            AlignPoint::Baseline => first,
            AlignPoint::Part(..) => self.part.unwrap_or(first),
        }
    }
}

/// Where an area stands on the page, from the top: the top, then here in
/// the flow, then the foot.
fn rank(area: Area) -> u8 {
    match area {
        Area::Top => 0,
        Area::Here | Area::Wrap { .. } => 1,
        Area::Bottom => 2,
    }
}

/// Where a float of a page is placed.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(in crate::layout) enum Area {
    /// In the flow, before the leaf it is anchored at.
    Here,
    /// At the top of the body.
    Top,
    /// At the foot of the body.
    Bottom,
    /// Beside the text, which wraps around it (SPEC §7.7): its top-left
    /// corner, from the top-left of the body.
    Wrap { x: Abs, y: Abs },
}

/// The space a `wrap` float takes from the text beside it (SPEC §7.7),
/// from the top-left of the body: the float's box widened by its gap on
/// the sides text takes, with how text wraps around it.
#[derive(Debug, Copy, Clone, PartialEq)]
pub(in crate::layout) struct Exclusion {
    pub(in crate::layout) left: Abs,
    pub(in crate::layout) right: Abs,
    pub(in crate::layout) top: Abs,
    pub(in crate::layout) bottom: Abs,
    pub(in crate::layout) rules: WrapRules,
}

/// A line of a paragraph a `wrap` float may be level with (D-1778-1).
#[derive(Debug, Copy, Clone)]
pub(in crate::layout) struct LineAt {
    /// The leaf of the run it is.
    pub(in crate::layout) leaf: usize,
    /// Its top and foot, from the top of the body.
    pub(in crate::layout) top: Abs,
    pub(in crate::layout) foot: Abs,
    /// The heights an alignment point is level with.
    pub(in crate::layout) level: Level,
}

impl Entry<'_> {
    /// What [`walk_here`] reads of it: its mark's index, its space
    /// before, its height and its space after.
    pub(in crate::layout) fn here(&self) -> (usize, Abs, Abs, Abs) {
        (
            self.index,
            self.float.space_before,
            self.laid.height,
            self.float.space_after,
        )
    }

    /// It laid out as it is placed: as at the top of a page in the top
    /// area.
    pub(in crate::layout) fn placed(&self) -> &Laid {
        if self.area == Some(Area::Top) {
            &self.top
        } else {
            &self.laid
        }
    }
}

/// A float of a page.
pub(in crate::layout) struct Entry<'a> {
    pub(in crate::layout) float: &'a Arc<Float>,
    /// How many pages it has waited, for a float carried over.
    waited: usize,
    /// The leaf of the page's run it is anchored before, or `None` for a
    /// float carried over. A float anchored after the flow's last leaf is
    /// anchored at the run's end.
    pub(in crate::layout) anchor: Option<usize>,
    /// Its index among the floats anchored with it, which its mark in the
    /// boundary names.
    pub(in crate::layout) index: usize,
    pub(in crate::layout) laid: Laid,
    /// It laid out as it stands at the top of a page.
    top: Laid,
    /// Where it is placed, or `None` where it waits.
    pub(in crate::layout) area: Option<Area>,
    /// For a `wrap` float beside its own paragraph (D-1778-1), the space
    /// it takes from the text above it, and the leaf of the run that is the
    /// line it is level with, which the page must hold.
    beside: Option<(Abs, usize)>,
    /// For such a float, once its paragraph is broken, that line and how
    /// far the float's top is below its baseline ([`BesideLine`]).
    pub(in crate::layout) level: Option<BesideLine>,
}

/// The floats of a page: those carried over, then those anchored in the
/// leaves the page builder has read, in order, each placed as it joins.
pub(in crate::layout) struct FloatSet<'a> {
    page: &'a PageRequest<'a>,
    pub(in crate::layout) entries: Vec<Entry<'a>>,
    /// How many of the entries were carried over.
    carried: usize,
    /// How tall the top and foot areas are, with the spaces that part
    /// them from the text.
    pub(in crate::layout) top: Abs,
    pub(in crate::layout) bottom: Abs,
    /// How far below the top of the body the top floats start: on a page
    /// of floats, centred in what its notes leave (D-80-3); else zero.
    offset: Abs,
    /// The entries of the `wrap` floats that did not fit at their
    /// paragraphs, to be tried once more at the next (SPEC §7.7).
    retry: Vec<usize>,
    /// The floats beside their paragraphs that cannot stand level with
    /// their anchors' lines, as the page ends before those (D-1778-1).
    raised: Vec<Location>,
    /// Those placed when tried again, whose notes join the page.
    retried: Vec<usize>,
    /// In a region of a layout container, the floats handed back to the
    /// page builder (D-1121-1): each with the boundary of the run it left
    /// the flow at and how far below the region's top that stands.
    pub(in crate::layout) handed: Vec<(Arc<Float>, usize, Abs)>,
}

impl<'a> FloatSet<'a> {
    /// The floats `page` starts with: those carried over, placed at its
    /// top and foot where they fit. Those of `raised` stand no lower than
    /// the top of their paragraphs.
    pub(in crate::layout) fn new(page: &'a PageRequest<'a>, raised: &[Location]) -> Self {
        let mut set = Self {
            page,
            entries: Vec::new(),
            carried: 0,
            top: Abs::zero(),
            bottom: Abs::zero(),
            offset: Abs::zero(),
            retry: Vec::new(),
            raised: raised.to_vec(),
            retried: Vec::new(),
            handed: Vec::new(),
        };
        for waiting in page.floats {
            let height = page.region.height;
            set.join(&waiting.float, waiting.waited, None, 0, Abs::zero(), height);
        }
        set.carried = set.entries.len();
        set
    }

    /// Whether the page must be a page of floats: a `page` float waits, or
    /// a float that has waited `max-defer` pages does not fit at its top
    /// or foot.
    pub(in crate::layout) fn forced(&self) -> bool {
        self.entries[..self.carried].iter().any(|e| {
            e.area.is_none() && (e.float.place == FloatPlace::Page || e.waited >= e.float.max_defer)
        })
    }

    /// Whether any float waits.
    pub(in crate::layout) fn waiting(&self) -> bool {
        self.entries.iter().any(|e| e.area.is_none())
    }

    /// How many entries the set has: what [`FloatSet::truncate`] goes back
    /// to.
    pub(in crate::layout) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Adds to `notes` the notes of the floats placed among the entries
    /// from `from` on (D-80-4), anchored in leaf `k` of the body's run.
    pub(in crate::layout) fn notes_since(
        &mut self,
        from: usize,
        notes: &mut NoteSet<'a>,
        k: usize,
    ) {
        for e in self.entries.get(from..).unwrap_or_default() {
            if e.area.is_some() {
                notes.float(&e.float.notes, k);
            }
        }
        // The `wrap` floats placed when tried again, which joined earlier.
        for i in std::mem::take(&mut self.retried) {
            notes.float(&self.entries[i].float.notes, k);
        }
    }

    /// How many floats anchored on the page wait.
    pub(in crate::layout) fn deferred(&self) -> usize {
        self.entries[self.carried..]
            .iter()
            .filter(|e| e.area.is_none() && e.float.place != FloatPlace::Page)
            .count()
    }

    /// Adds the floats that left the flow at the boundary before leaf `k`
    /// of the body's run, or after the flow's last leaf where `k` is past
    /// the run's last: each here where `auto` and it fits there, else at
    /// the top or foot where it fits beside the content read so far, else
    /// waiting. `y` is how tall the content is from the top of the body to
    /// the boundary, and `space` the height it may fill with no float at
    /// the top or foot. The boundary is the one before a leaf the run has
    /// not read yet where `k` is past its last.
    pub(in crate::layout) fn anchor(&mut self, run: &Run<'a>, k: usize, y: Abs, space: Abs) {
        let top = y + self.walk(run, k, Walk::Through);
        // A `wrap` float that did not fit at its paragraph is tried at the
        // next boundary between leaves of the flow, not between lines.
        if !self.retry.is_empty()
            && run
                .leaves
                .get(k)
                .is_none_or(|leaf| leaf.line.as_ref().is_none_or(|(_, line)| *line == 0))
        {
            self.retry(k, top, space);
        }
        let Some((floats, boundary)) = floats_at(run, k) else {
            return;
        };
        for (index, float) in floats.iter().enumerate() {
            if self.hands_back(float) {
                self.handed.push((float.clone(), k, top));
                continue;
            }
            if let FloatPlace::Wrap(rules) = float.place {
                self.wrap(float, rules, k, index, top, space);
                continue;
            }
            let waits = self
                .entries
                .iter()
                .any(|e| e.area.is_none() && e.float.class == float.class);
            if !waits && float.place == FloatPlace::Auto && self.placed_rank(&float.class) <= 1 {
                let laid = measure(self.page, float, false);
                let mut here: Vec<_> = self.here(k).into_iter().map(|(_, e)| e.here()).collect();
                here.push((index, float.space_before, laid.height, float.space_after));
                // Where its box ends, from the boundary's top.
                let mut foot = Abs::zero();
                walk_here(boundary, Walk::Through, &here, &mut |step| {
                    if let Step::Float(j, at) = step
                        && j + 1 == here.len()
                    {
                        foot = at + laid.height;
                    }
                });
                let room = space - self.top - self.bottom;
                if (y + foot).to_pt() <= room.to_pt() + EPSILON {
                    self.entries.push(Entry {
                        float,
                        waited: 0,
                        anchor: Some(k),
                        index,
                        top: laid.clone(),
                        laid,
                        area: Some(Area::Here),
                        beside: None,
                        level: None,
                    });
                    continue;
                }
            }
            self.join(float, 0, Some(k), index, y, space);
        }
    }

    /// Whether `float`, in a region of a layout container, goes back to the
    /// page builder rather than to the container's areas: it asks for the
    /// page's (`float-area: page`) or for a page of floats, or the
    /// container offers no area (D-1121-1).
    fn hands_back(&self, float: &Float) -> bool {
        let Some(edges) = self.page.container_floats else {
            return false;
        };
        float.page_area
            || float.place == FloatPlace::Page
            || match float.place {
                FloatPlace::Top => !edges.top,
                FloatPlace::Bottom => !edges.bottom,
                FloatPlace::Auto => !edges.top && !edges.bottom,
                _ => false,
            }
    }

    /// The floats handed back to the page builder from the region's first
    /// `end` leaves, each with how far below the region's top it left the
    /// flow (D-1121-1).
    pub(in crate::layout) fn handed_before(&self, end: usize) -> EcoVec<(Arc<Float>, Abs)> {
        self.handed
            .iter()
            .filter(|(_, k, _)| *k <= end)
            .map(|(float, _, y)| (float.clone(), *y))
            .collect()
    }

    /// Adds the floats a layout container's leaf `k` hands back (SPEC §3.3,
    /// D-1121-1), whose content starts `top` below the top of the body,
    /// each with how far below that it left the child flow: placed at the
    /// top or foot of the body where they fit, in what the body's content
    /// may fill, `space`, else waiting, as floats anchored there are;
    /// without `place`, all waiting.
    pub(in crate::layout) fn hand(
        &mut self,
        floats: &[(&'a Arc<Float>, Abs)],
        k: usize,
        top: Abs,
        space: Abs,
        place: bool,
    ) {
        // No space at all: every area is too small, so each float waits.
        let space = if place { space } else { -Abs::inf() };
        for &(float, y) in floats {
            self.join(float, 0, Some(k), 0, top + y, space);
        }
    }

    /// Whether floats left the flow at the boundary before leaf `k` of
    /// `run`, which [`FloatSet::anchor`] would add, or a `wrap` float waits
    /// to be tried again there.
    pub(in crate::layout) fn anchors_at(&self, run: &Run<'a>, k: usize) -> bool {
        floats_at(run, k).is_some() || !self.retry.is_empty()
    }

    /// Places a `wrap` float anchored at the boundary before leaf `k`,
    /// whose top would stand `top` below the top of the body, in a body
    /// whose content may fill `space` (SPEC §7.7): beside the text where
    /// it fits whole, its top level with the top of the leaf after the
    /// boundary. Else it waits: it is tried once more at the next block or
    /// paragraph of the page, and after that it waits for the top of the
    /// next page, with a warning.
    #[allow(clippy::too_many_arguments)]
    fn wrap(
        &mut self,
        float: &'a Arc<Float>,
        rules: WrapRules,
        k: usize,
        index: usize,
        top: Abs,
        space: Abs,
    ) {
        let laid = measure_at(self.page, float, rules.width);
        self.entries.push(Entry {
            float,
            waited: 0,
            anchor: Some(k),
            index,
            top: laid.clone(),
            laid,
            area: None,
            beside: None,
            level: None,
        });
        let i = self.entries.len() - 1;
        if !self.place_wrap(i, rules, top, space) {
            self.retry.push(i);
        }
    }

    /// Places `wrap` float `i` beside the text, the space before it `top`
    /// below the top of the body, where it fits whole in what the body's
    /// content may fill, `space`.
    fn place_wrap(&mut self, i: usize, rules: WrapRules, top: Abs, space: Abs) -> bool {
        let y = top + self.entries[i].float.space_before;
        self.place_at(i, rules, y, space, &[])
    }

    /// Places `wrap` float `i` with the top of its box `y` below the top of
    /// the body, or below the `wrap` floats placed and the margin figures
    /// `bleeds` that it would cover there, where it fits whole.
    fn place_at(
        &mut self,
        i: usize,
        rules: WrapRules,
        y: Abs,
        space: Abs,
        bleeds: &[Exclusion],
    ) -> bool {
        let e = &self.entries[i];
        let width = self.page.width;
        let right = match rules.side {
            WrapSide::Right => true,
            WrapSide::Left => false,
            WrapSide::Outer => self.page.outer_right,
            WrapSide::Inner => !self.page.outer_right,
        };
        let x = if right {
            (width - rules.width).max(Abs::zero())
        } else {
            Abs::zero()
        };
        // The boxes that stand beside the text, each with the space it
        // keeps from the next.
        let placed = self
            .entries
            .iter()
            .filter_map(|e| match (e.area, e.float.place) {
                (Some(Area::Wrap { x, y }), FloatPlace::Wrap(rules)) => {
                    let box_ = (x, x + rules.width, y, y + e.laid.height);
                    Some((box_, e.float.space_after))
                }
                _ => None,
            });
        let bleeds = bleeds
            .iter()
            .map(|b| ((b.left, b.right, b.top, b.bottom), Abs::zero()));
        let mut others: Vec<_> = placed.chain(bleeds).collect();
        // From the top down, as moving below one may meet the next.
        others.sort_by(|a, b| a.0.2.to_pt().total_cmp(&b.0.2.to_pt()));
        let mut y = y;
        for ((left, right, top, bottom), after) in others {
            let beside = x + rules.width <= left || x >= right;
            let gap = after.max(e.float.space_before);
            if !beside && y < bottom + gap && y + e.laid.height > top {
                y = bottom + gap;
            }
        }
        let room = space - self.top - self.bottom;
        let foot = y + e.laid.height + e.float.space_after;
        if foot.to_pt() > room.to_pt() + EPSILON {
            return false;
        }
        self.entries[i].area = Some(Area::Wrap { x, y });
        true
    }

    /// Adds `wrap` float `float`, written in or before the paragraph whose
    /// first line is leaf `k` (SPEC §7.7, D-1778-1), for
    /// [`beside`](Self::beside) to place; where nothing places it, it
    /// waits for the next page.
    pub(in crate::layout) fn add(&mut self, float: &'a Arc<Float>, rules: WrapRules, k: usize) {
        let laid = measure_at(self.page, float, rules.width);
        self.entries.push(Entry {
            float,
            waited: 0,
            anchor: Some(k),
            index: 0,
            top: laid.clone(),
            laid,
            area: None,
            beside: None,
            level: None,
        });
    }

    /// Places the float last [added](Self::add), again if it is placed,
    /// beside its paragraph, whose top is `top` below the top of the body:
    /// its alignment point level with `line`, but never above the
    /// paragraph's top, where it fits whole and where `fits` says that text
    /// may be set beside the floats, given their spaces. Returns the height
    /// of its alignment point, or `None` where it does not fit.
    pub(in crate::layout) fn beside(
        &mut self,
        rules: WrapRules,
        line: &LineAt,
        top: Abs,
        space: Abs,
        bleeds: &[Exclusion],
        fits: &dyn Fn(&[Exclusion]) -> bool,
    ) -> Option<Abs> {
        let i = self.entries.len().checked_sub(1)?;
        self.lift();
        let point = self.entries[i].laid.point(rules.point);
        let y = (line.level.at(rules.point) - point).max(top);
        if !self.place_at(i, rules, y, space, bleeds) {
            return None;
        }
        let Some(Area::Wrap { y, .. }) = self.entries[i].area else {
            return None;
        };
        // The lines above it come no nearer than its gap; the line it is
        // level with is beside it from its own top.
        let from = if y >= line.top && y < line.foot {
            line.top
        } else {
            (y - rules.gap).max(top)
        };
        self.entries[i].beside = Some((from, line.leaf));
        if !fits(&self.exclusions()) {
            self.lift();
            return None;
        }
        Some(y + point)
    }

    /// Has float `i`, placed level with its anchor's line, be level with
    /// leaf `line`, which holds the anchor once the paragraph is broken.
    pub(in crate::layout) fn hold(&mut self, i: usize, line: usize) {
        if let Some((_, leaf)) = &mut self.entries[i].beside {
            *leaf = line;
        }
    }

    /// Notes the line float `i`, placed beside its paragraph at item `item`
    /// of the flow, whose first line is leaf `k`, is level with, where the
    /// lines of the paragraph, broken for good, stand as `line_at` says; it
    /// was line `before` until the text wrapped around the float.
    pub(in crate::layout) fn note_line(
        &mut self,
        i: usize,
        item: usize,
        k: usize,
        before: usize,
        line_at: &dyn Fn(usize) -> Option<LineAt>,
    ) {
        let e = &mut self.entries[i];
        let (Some(Area::Wrap { y, .. }), Some((_, leaf))) = (e.area, e.beside) else {
            return;
        };
        let line = leaf.checked_sub(k).and_then(line_at);
        let Some((line, first)) = line.zip(line_at(0)) else {
            return;
        };
        e.level = Some(BesideLine {
            location: e.float.location,
            paragraph: item,
            line: leaf - k,
            pushed: (leaf - k).saturating_sub(before),
            top: y - line.level.baseline,
            below: y - first.top,
            ascent: line.level.baseline - line.top,
            descent: line.foot - line.level.baseline,
        });
    }

    /// Whether `float` may stand level with its anchor's line, where its
    /// style asks for that.
    pub(in crate::layout) fn at_line(&self, float: &Float, rules: WrapRules) -> bool {
        rules.anchor_line && !self.raised.contains(&float.location)
    }

    /// Takes the float last [added](Self::add) back from the page.
    pub(in crate::layout) fn lift(&mut self) {
        if let Some(e) = self.entries.last_mut() {
            e.area = None;
            e.beside = None;
        }
    }

    /// A float placed beside its paragraph whose line the page does not
    /// hold, ending before leaf `end`.
    pub(in crate::layout) fn past(&self, end: usize) -> Option<Location> {
        self.entries.iter().find_map(|e| {
            let (_, line) = e.beside?;
            (line >= end && matches!(e.area, Some(Area::Wrap { .. }))).then_some(e.float.location)
        })
    }

    /// Tries the `wrap` floats that did not fit at their paragraphs once
    /// more at the boundary before leaf `k`, which `top` is below the top
    /// of the body: the next position they may take (SPEC §7.7).
    fn retry(&mut self, k: usize, top: Abs, space: Abs) {
        for i in std::mem::take(&mut self.retry) {
            let e = &mut self.entries[i];
            if let FloatPlace::Wrap(rules) = e.float.place {
                e.anchor = Some(k);
                if self.place_wrap(i, rules, top, space) {
                    self.retried.push(i);
                }
            }
        }
    }

    /// Where the lowest `wrap` float placed on the page ends, with the space
    /// after it, from the top of the body's content: the content of the
    /// page reaches at least that far, so the notes at its foot do not
    /// cover it.
    pub(in crate::layout) fn wrap_foot(&self) -> Abs {
        self.entries
            .iter()
            .filter_map(|e| match e.area {
                Some(Area::Wrap { y, .. }) => Some(y + e.laid.height + e.float.space_after),
                _ => None,
            })
            .fold(Abs::zero(), Abs::max)
    }

    /// Takes back the `wrap` floats placed at the boundary before leaf
    /// `end` or after it, where the page ends: the text they stand beside
    /// is on the next page, so they wait for it (SPEC §7.7).
    pub(in crate::layout) fn keep_wraps_before(&mut self, end: usize) {
        for e in &mut self.entries {
            if matches!(e.area, Some(Area::Wrap { .. })) && e.anchor.is_some_and(|k| k >= end) {
                e.area = None;
            }
        }
        self.retry.clear();
    }

    /// Whether a `wrap` float is anchored on the page or waits for it.
    pub(in crate::layout) fn wraps(&self) -> bool {
        (self.entries.iter()).any(|e| matches!(e.float.place, FloatPlace::Wrap(_)))
    }

    /// Whether a `wrap` float placed on the page stands against its inner
    /// or outer side, which mirror between left and right pages.
    pub(in crate::layout) fn sided(&self) -> bool {
        self.entries.iter().any(|e| {
            matches!(e.area, Some(Area::Wrap { .. }))
                && matches!(
                    e.float.place,
                    FloatPlace::Wrap(WrapRules {
                        side: WrapSide::Inner | WrapSide::Outer,
                        ..
                    })
                )
        })
    }

    /// The spaces the `wrap` floats placed so far take from the text.
    pub(in crate::layout) fn exclusions(&self) -> Vec<Exclusion> {
        self.entries
            .iter()
            .filter_map(|e| self.exclusion(e))
            .collect()
    }

    /// The space `e` takes from the text, if it is a `wrap` float placed.
    fn exclusion(&self, e: &Entry<'_>) -> Option<Exclusion> {
        match (e.area, e.float.place) {
            (Some(Area::Wrap { x, y }), FloatPlace::Wrap(rules)) => Some(Exclusion {
                left: x - rules.gap,
                right: x + rules.width + rules.gap,
                top: e.beside.map_or(y - e.float.space_before, |(from, _)| from),
                bottom: y + e.laid.height + e.float.space_after,
                rules,
            }),
            _ => None,
        }
    }

    /// The sources of the `wrap` floats anchored on the page that wait for
    /// the next among its first `count` entries: they fit beside no text of
    /// it (SPEC §7.7).
    pub(in crate::layout) fn moved(&self, count: usize) -> Vec<Span> {
        self.entries[..count.min(self.entries.len())]
            .iter()
            .filter(|e| {
                e.anchor.is_some()
                    && e.area.is_none()
                    && matches!(e.float.place, FloatPlace::Wrap(_))
            })
            .map(|e| e.float.span)
            .collect()
    }

    /// The height of the boundary before leaf `k` of `run`, walked as
    /// `how`, with the floats placed here in it.
    pub(in crate::layout) fn walk(&self, run: &Run<'_>, k: usize, how: Walk) -> Abs {
        let boundary = run.boundary(k);
        let here: Vec<_> = self.here(k).into_iter().map(|(_, e)| e.here()).collect();
        walk_here(boundary, how, &here, &mut |_| {})
    }

    /// The floats placed here before leaf `k`, in order, with their
    /// entries' indices.
    pub(in crate::layout) fn here(&self, k: usize) -> Vec<(usize, &Entry<'a>)> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.anchor == Some(k) && e.area == Some(Area::Here))
            .collect()
    }

    /// Adds `float` and places it at the top or foot where it fits, with
    /// the content `content` tall in a body whose content may fill
    /// `space`; returns its entry.
    fn join(
        &mut self,
        float: &'a Arc<Float>,
        waited: usize,
        anchor: Option<usize>,
        index: usize,
        content: Abs,
        space: Abs,
    ) {
        let laid = measure(self.page, float, false);
        let top = measure(self.page, float, true);
        self.entries.push(Entry {
            float,
            waited,
            anchor,
            index,
            laid,
            top,
            area: None,
            beside: None,
            level: None,
        });
        let i = self.entries.len() - 1;
        if self.blocked(i) {
            return;
        }
        let height = self.page.region.height;
        // The one nearer its anchor first: the top for a float carried
        // over or anchored in the upper half of the body.
        let upper = anchor.is_none() || content.to_pt() <= (height / 2.0).to_pt() + EPSILON;
        let areas: &[Area] = match float.place {
            FloatPlace::Top => &[Area::Top],
            FloatPlace::Bottom => &[Area::Bottom],
            FloatPlace::Auto if upper => &[Area::Top, Area::Bottom],
            FloatPlace::Auto => &[Area::Bottom, Area::Top],
            FloatPlace::Page => &[],
            // A `wrap` float that fits beside no text of its anchor's page
            // stands at the top of the next (SPEC §7.7).
            FloatPlace::Wrap(_) if anchor.is_none() => &[Area::Top],
            FloatPlace::Wrap(_) => &[],
        };
        let limits = self.page.limits;
        let after = self.placed_rank(&float.class);
        let edges = self.page.container_floats;
        for &area in areas {
            // A float never stands above an earlier one of its class.
            if rank(area) < after {
                continue;
            }
            // In a container's region, only where the container offers an
            // area (SPEC §3.3).
            if edges
                .is_some_and(|e| area == Area::Top && !e.top || area == Area::Bottom && !e.bottom)
            {
                continue;
            }
            self.entries[i].area = Some(area);
            let tops = self
                .entries
                .iter()
                .filter(|e| e.area == Some(Area::Top))
                .count();
            let (top, bottom) = self.heights();
            let taken = top + bottom;
            let ok = (area != Area::Top || tops <= limits.top)
                && taken.to_pt() <= (height * limits.area).to_pt() + EPSILON
                && (height - taken).to_pt() + EPSILON >= (height * limits.text).to_pt()
                && (content + taken).to_pt() <= space.to_pt() + EPSILON;
            if ok {
                self.top = top;
                self.bottom = bottom;
                return;
            }
            self.entries[i].area = None;
        }
    }

    /// How far down the page the floats of `class` placed so far stand at
    /// the most, by [`rank`]: a later float of the class is placed no
    /// higher.
    fn placed_rank(&self, class: &EcoString) -> u8 {
        self.entries
            .iter()
            .filter(|e| e.float.class == *class)
            .filter_map(|e| e.area.map(rank))
            .max()
            .unwrap_or(0)
    }

    /// Whether float `i` waits behind an earlier float of its class.
    fn blocked(&self, i: usize) -> bool {
        let class = &self.entries[i].float.class;
        self.entries[..i]
            .iter()
            .any(|e| e.area.is_none() && e.float.class == *class)
    }

    /// The heights of the top and foot areas, as the entries are placed.
    fn heights(&self) -> (Abs, Abs) {
        let mut top = Abs::zero();
        let mut last_top: Option<&Entry<'_>> = None;
        let mut bottom = Abs::zero();
        let mut last_bottom: Option<&Entry<'_>> = None;
        for e in &self.entries {
            match e.area {
                Some(Area::Top) => {
                    top += match last_top {
                        None => e.top.height,
                        Some(prev) => {
                            prev.float.space_after.max(e.float.space_before) + e.top.height
                        }
                    };
                    last_top = Some(e);
                }
                Some(Area::Bottom) => {
                    bottom += match last_bottom {
                        None => e.float.space_before + e.laid.height,
                        Some(prev) => {
                            prev.float.space_after.max(e.float.space_before) + e.laid.height
                        }
                    };
                    last_bottom = Some(e);
                }
                _ => {}
            }
        }
        if let Some(last) = last_top {
            top += last.float.space_after;
        }
        // The body's text below the top floats stays on the baseline grid
        // (SPEC §7.3): the area is a whole number of the grid's lines.
        if let Some(grid) = self.page.grid
            && top > Abs::zero()
        {
            top = grid.step * (top.to_pt() / grid.step.to_pt() - 1e-6).ceil();
        }
        (top, bottom)
    }

    fn recompute(&mut self) {
        let (top, bottom) = self.heights();
        self.top = top;
        self.bottom = bottom;
    }

    /// Goes back to the first `len` entries, as the set was at a break
    /// considered earlier: the floats anchored after it belong to the next
    /// page.
    pub(in crate::layout) fn truncate(&mut self, len: usize) {
        self.entries.truncate(len);
        self.recompute();
    }

    /// The places of the top floats, from the top of the body, and of the
    /// foot floats, above `foot`: each entry with the top of its box.
    pub(in crate::layout) fn positions(&self, foot: Abs) -> Vec<(usize, Abs)> {
        let mut out = Vec::new();
        let mut y = self.offset;
        let mut prev: Option<&Entry<'_>> = None;
        for (i, e) in self.entries.iter().enumerate() {
            if e.area == Some(Area::Top) {
                if let Some(p) = prev {
                    y += p.top.height + p.float.space_after.max(e.float.space_before);
                }
                out.push((i, y));
                prev = Some(e);
            }
        }
        let mut y = foot - self.bottom;
        let mut prev: Option<&Entry<'_>> = None;
        for (i, e) in self.entries.iter().enumerate() {
            if e.area == Some(Area::Bottom) {
                y += match prev {
                    None => e.float.space_before,
                    Some(p) => p.laid.height + p.float.space_after.max(e.float.space_before),
                };
                out.push((i, y));
                prev = Some(e);
            }
        }
        out
    }

    /// The floats the page leaves waiting for the next, in order: those
    /// carried over that it did not place, having waited one page more,
    /// and those anchored on it that wait.
    pub(in crate::layout) fn left(&self) -> EcoVec<Waiting> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.area.is_none())
            .map(|(i, e)| Waiting {
                float: e.float.clone(),
                waited: if i < self.carried { e.waited + 1 } else { 0 },
            })
            .collect()
    }

    /// Centres the floats of a page of floats in the `height` its notes
    /// leave at the top of its body (D-80-3).
    pub(in crate::layout) fn centre(&mut self, height: Abs) {
        self.offset = ((height - self.top) / 2.0).max(Abs::zero());
    }

    /// The floats a page of floats alone places: those carried over, in
    /// order, from the top of a body `height` tall, while they fit, and at
    /// least one. Each with the top of its box; with how far the first
    /// overflows the page, if it does.
    pub(in crate::layout) fn float_page(&mut self, height: Abs) -> (Vec<(usize, Abs)>, Abs) {
        let mut out = Vec::new();
        let mut y = Abs::zero();
        let mut overflow = Abs::zero();
        for e in &mut self.entries {
            e.area = None;
        }
        for i in 0..self.carried {
            let e = &self.entries[i];
            let top = match out.last() {
                None => Abs::zero(),
                Some(&(p, at)) => {
                    let p: &Entry<'_> = &self.entries[p];
                    at + p.top.height + p.float.space_after.max(e.float.space_before)
                }
            };
            let bottom = top + e.top.height;
            if !out.is_empty() && bottom.to_pt() > height.to_pt() + EPSILON {
                break;
            }
            if out.is_empty() {
                overflow = (bottom - height).max(Abs::zero());
            }
            out.push((i, top));
            y = bottom;
        }
        for &(i, _) in &out {
            self.entries[i].area = Some(Area::Top);
        }
        self.top = y;
        self.bottom = Abs::zero();
        (out, overflow)
    }
}

/// The floats that left the flow at the boundary before leaf `k` of
/// `run`, with the boundary: those of the leaf's item where the leaf is
/// where the item starts, or, past the run's last leaf, those of the next
/// leaf of the flow, which the run reads from its start, or of the flow's
/// end.
fn floats_at<'a, 'r>(run: &'r Run<'a>, k: usize) -> Option<(&'a EcoVec<Arc<Float>>, &'r Boundary)> {
    let flow = run.flow;
    let floats = match run.leaves.get(k) {
        Some(leaf) => {
            let starts = match &leaf.piece {
                Some(piece) => piece.fresh && piece.read == k && !piece.repeat,
                None => {
                    leaf.line.as_ref().is_none_or(|(_, line)| *line == 0)
                        && !(k == 0 && run.page.state.container.is_some())
                }
            };
            if !starts {
                return None;
            }
            &flow.items[leaf.item].floats
        }
        None if k == run.leaves.len() && !run.broken() => match flow.items.get(run.next()) {
            Some(item) => &item.floats,
            None => &flow.floats,
        },
        None => return None,
    };
    (!floats.is_empty()).then(|| (floats, run.boundary(k)))
}

/// A float laid out for a page, with all it was laid out by.
pub(in crate::layout) struct FloatRead {
    /// Kept, so that nothing else takes its place in memory.
    float: Arc<Float>,
    top: bool,
    /// The width of its own region ([`measure_at`]), if it has one.
    own: Option<Abs>,
    width: Abs,
    full: Abs,
    limits: Limits,
    outer_right: bool,
    laid: Laid,
}

/// `float` as `lay` lays it out on `page`, at the top of a page (`top`) or in
/// a region `own` wide: once for all the pages that a search over the pages
/// ahead breaks.
fn once(
    page: &PageRequest<'_>,
    float: &Arc<Float>,
    top: bool,
    own: Option<Abs>,
    lay: impl FnOnce() -> Laid,
) -> Laid {
    let Some(known) = page.known else {
        return lay();
    };
    let key = Arc::as_ptr(float);
    let same = |read: &&FloatRead| {
        Arc::ptr_eq(&read.float, float)
            && read.top == top
            && read.own == own
            && read.width == page.width
            && read.full == page.full
            && read.limits == page.limits
            && read.outer_right == page.outer_right
    };
    let made =
        (known.floats.borrow().get(&key)).and_then(|all| Some(all.iter().find(same)?.laid.clone()));
    made.unwrap_or_else(|| {
        let laid = lay();
        let read = FloatRead {
            float: float.clone(),
            top,
            own,
            width: page.width,
            full: page.full,
            limits: page.limits,
            outer_right: page.outer_right,
            laid: laid.clone(),
        };
        known.floats.borrow_mut().entry(key).or_default().push(read);
        laid
    })
}

/// `float` laid out whole at the width of `page`: as it stands at the top
/// of a page (`top`), without the leading above its first line, or below
/// other content.
pub(in crate::layout) fn measure(page: &PageRequest<'_>, float: &Arc<Float>, top: bool) -> Laid {
    let first = float.flow.items.first();
    let top = top && first.is_some_and(|i| i.before != float.head);
    once(page, float, top, None, || lay_float(page, float, top))
}

fn lay_float(page: &PageRequest<'_>, float: &Float, top: bool) -> Laid {
    let headed;
    let flow = if top {
        let mut flow = float.flow.clone();
        flow.items[0].before = float.head.clone();
        headed = flow;
        &headed
    } else {
        &float.flow
    };
    let request = PageRequest {
        flow,
        caches: page.caches,
        region: Size::new(page.width, Abs::inf()),
        full: page.full,
        state: State::START,
        queue: &[],
        width: page.width,
        body: float.body,
        reserve: None,
        floats: &[],
        limits: page.limits,
        margin: None,
        margin_right: false,
        margin_gap: Abs::zero(),
        margin_outer: false,
        grid: None,
        note_grid: None,
        note: false,
        sought: None,
        places_notes: true,
        in_container: false,
        known: None,
        in_note: false,
        outer_right: page.outer_right,
        ends_spread: false,
        drops_start: false,
        container_floats: None,
        column_breaks: false,
        row_breaks: true,
        until: None,
        end: None,
        taller: None,
        align: None,
        area_tops: EcoVec::new(),
        area_grid: None,
    };
    let (out, ..) = layout_page(&request);
    let fragment = &out.fragment;
    let lined = fragment.first_baseline != Abs::zero() || fragment.last_baseline != Abs::zero();
    Laid {
        items: fragment.items.clone(),
        height: out.used,
        baselines: lined.then_some((fragment.first_baseline, fragment.last_baseline)),
        reports: out.reports.clone(),
        part: out.point,
    }
}

/// `float` laid out whole in a region `width` wide, or the page's where
/// `width` is zero: a `wrap` float beside the text (SPEC §7.7).
pub(in crate::layout) fn measure_at(
    page: &PageRequest<'_>,
    float: &Arc<Float>,
    width: Abs,
) -> Laid {
    if width == Abs::zero() {
        return measure(page, float, false);
    }
    once(page, float, false, Some(width), || {
        lay_at(page, float, width)
    })
}

fn lay_at(page: &PageRequest<'_>, float: &Float, width: Abs) -> Laid {
    let request = PageRequest {
        flow: float.held.as_deref().unwrap_or(&float.flow),
        caches: page.caches,
        region: Size::new(width, Abs::inf()),
        full: page.full,
        state: State::START,
        queue: &[],
        width,
        body: float.body,
        reserve: None,
        floats: &[],
        limits: page.limits,
        margin: None,
        margin_right: false,
        margin_gap: Abs::zero(),
        margin_outer: false,
        grid: None,
        note_grid: None,
        note: false,
        sought: match float.place {
            FloatPlace::Wrap(WrapRules {
                point: AlignPoint::Part(from, to),
                ..
            }) => Some((from, to)),
            _ => None,
        },
        places_notes: true,
        in_container: false,
        known: None,
        in_note: false,
        outer_right: page.outer_right,
        ends_spread: false,
        drops_start: false,
        container_floats: None,
        column_breaks: false,
        row_breaks: true,
        until: None,
        end: None,
        taller: None,
        align: None,
        area_tops: EcoVec::new(),
        area_grid: None,
    };
    let (out, ..) = layout_page(&request);
    let fragment = &out.fragment;
    let lined = fragment.first_baseline != Abs::zero() || fragment.last_baseline != Abs::zero();
    Laid {
        items: fragment.items.clone(),
        height: out.used,
        baselines: lined.then_some((fragment.first_baseline, fragment.last_baseline)),
        reports: out.reports.clone(),
        part: out.point,
    }
}

/// What [`walk_here`] meets: a block that ends or starts, or a float set
/// here, by its index in the floats given, at a height from the top of
/// the boundary.
pub(in crate::layout) enum Step<'p> {
    Part(&'p Part, Abs),
    Float(usize, Abs),
}

/// Walks `boundary` as `how` does with the floats `here` set where they
/// left the flow, inside the blocks open there: each the index of its
/// mark ([`Part::Float`]), its space before, its height and its space
/// after, the spaces collapsing with the spaces around them. `f` is
/// called with each block that ends or starts and each float. Returns the
/// height it takes.
pub(in crate::layout) fn walk_here(
    boundary: &Boundary,
    how: Walk,
    here: &[(usize, Abs, Abs, Abs)],
    f: &mut dyn FnMut(Step<'_>),
) -> Abs {
    if here.is_empty() {
        return boundary.walk(how, |p, at| f(Step::Part(p, at)));
    }
    // At a page's foot, the blocks that start at the boundary move to the
    // next page, and the floats placed here stay above them.
    let first_open = boundary
        .parts
        .iter()
        .position(|p| matches!(p, Part::Open(..)))
        .unwrap_or(boundary.parts.len());
    let mut set = Boundary::default();
    let mut later: Vec<Part> = Vec::new();
    for (n, part) in boundary.parts.iter().enumerate() {
        let moved = how == Walk::Bottom && n >= first_open;
        match part {
            Part::Float(i, _) => {
                if let Some(j) = here.iter().position(|h| h.0 == *i) {
                    let (_, before, height, after) = here[j];
                    set.parts.push(Part::Space(before));
                    set.parts.push(Part::Float(j, height));
                    set.parts.push(Part::Space(after));
                }
            }
            _ if moved => later.push(part.clone()),
            _ => set.parts.push(part.clone()),
        }
    }
    set.parts.extend(later);
    let mut step = |p: &Part, at: Abs| match p {
        Part::Float(j, _) => f(Step::Float(*j, at)),
        _ => f(Step::Part(p, at)),
    };
    if how != Walk::Bottom {
        return set.walk(how, step);
    }
    // At a page's foot, what stands above the last float is kept as
    // between leaves, and only what follows it is dropped.
    let last = set
        .parts
        .iter()
        .rposition(|p| matches!(p, Part::Float(..)))
        .map_or(0, |i| i + 1);
    let head = Boundary {
        parts: set.parts[..last].iter().cloned().collect(),
        ..Boundary::default()
    };
    let tail = Boundary {
        parts: set.parts[last..].iter().cloned().collect(),
        ..Boundary::default()
    };
    let y = head.walk(Walk::Through, &mut step);
    y + tail.walk(Walk::Bottom, |p, at| step(p, y + at))
}
