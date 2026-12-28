//! Effects that clicks on one shape play (SPEC §10.5, D-1712-2), as a
//! dynamic element that clicks change passes through its states: a sequence of its
//! own, which PowerPoint calls a trigger, beside the slide's build sequence.
//!
//! Each click on the trigger plays the next of its clicks, and one after the
//! last does nothing (`restart="never"`; the other value PowerPoint's own
//! menu writes, `whenNotActive`, plays them again from the first). A click
//! elsewhere is the slide's own.

use super::effects::{Animated, Target};

/// What clicks on a shape play.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Interactive {
    /// The shape clicked.
    pub trigger: Target,
    /// The effects of each click, in order. One with a click that plays
    /// nothing is not written, as the clicks after it would come too soon.
    pub clicks: Vec<Vec<Animated>>,
}
