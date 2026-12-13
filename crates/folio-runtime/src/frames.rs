//! The one-frame budget (SPEC §10.5, "Budget").

use std::time::Duration;

use folio_component::SessionTime;

/// The most missed updates a [`Frames`] keeps for the presenter view, the
/// latest; [`Frames::missed_count`] counts them all.
pub const KEPT_MISSES: usize = 64;

/// One frame at 60 frames a second, the budget of an update in process.
pub const FRAME: Duration = Duration::from_micros(16_667);

/// An update that missed its budget, which the presenter view warns of.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct Missed {
    /// The session time of the update.
    pub at: SessionTime,
    /// How long it took, as the host measured it; `None` for an update
    /// that gave no rendering at all.
    pub took: Option<Duration>,
}

/// The renderings of one box on screen, such as a dynamic element or a
/// live region, held to the one-frame budget: an update that misses it
/// leaves the last good rendering on screen and is recorded as missed.
///
/// The runtime reads no clock, so the host times each update and reports
/// how long it took; what stays on screen depends only on what it reports.
#[derive(Debug, Clone)]
pub struct Frames<R> {
    budget: Duration,
    shown: Option<R>,
    missed: Vec<Missed>,
    count: u64,
}

impl<R> Default for Frames<R> {
    fn default() -> Self {
        Self::new(FRAME)
    }
}

impl<R> Frames<R> {
    /// A box with nothing shown yet, held to a budget.
    pub fn new(budget: Duration) -> Self {
        Self {
            budget,
            shown: None,
            missed: Vec::new(),
            count: 0,
        }
    }

    /// The budget.
    pub fn budget(&self) -> Duration {
        self.budget
    }

    /// Offers the rendering of an update at a session time, which took the
    /// host `took` to make, or `None` where the update gave no rendering
    /// (it failed, or the host gave up on it). One within the budget is
    /// shown; any other is recorded as missed and the last good rendering
    /// stays, unless nothing has been shown yet, when a late rendering is
    /// still better than none. Returns whether the offered rendering is
    /// shown now.
    pub fn offer(&mut self, at: SessionTime, took: Duration, rendering: Option<R>) -> bool {
        let in_time = took <= self.budget;
        match rendering {
            Some(rendering) if in_time || self.shown.is_none() => {
                if !in_time {
                    self.miss(Missed {
                        at,
                        took: Some(took),
                    });
                }
                self.shown = Some(rendering);
                true
            }
            rendering => {
                self.miss(Missed {
                    at,
                    took: rendering.map(|_| took),
                });
                false
            }
        }
    }

    fn miss(&mut self, missed: Missed) {
        self.count += 1;
        if self.missed.len() == KEPT_MISSES {
            self.missed.remove(0);
        }
        self.missed.push(missed);
    }

    /// How many updates have missed the budget in all.
    pub fn missed_count(&self) -> u64 {
        self.count
    }

    /// The rendering on screen.
    pub fn shown(&self) -> Option<&R> {
        self.shown.as_ref()
    }

    /// The latest updates that missed the budget, at most [`KEPT_MISSES`],
    /// which the presenter view has not yet taken.
    pub fn missed(&self) -> &[Missed] {
        &self.missed
    }

    /// The missed updates so far, which are then forgotten: the presenter
    /// view takes them to show its warning.
    pub fn take_missed(&mut self) -> Vec<Missed> {
        std::mem::take(&mut self.missed)
    }
}
