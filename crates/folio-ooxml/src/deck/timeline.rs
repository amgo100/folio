//! Timelines (SPEC §10.5, #1641): effects that PowerPoint plays at fixed
//! times after a click or the slide's start, as a dynamic element passes through its
//! states.
//!
//! Every effect plays "with previous", waiting its own delay from the
//! timeline's start, so that the times do not add up and a teacher reads
//! each off the animation pane. A shape whose first effect is an entrance is
//! out of view until it plays, as PowerPoint keeps it.

use super::effects::{Effect, Target};
use super::motion::Begin;

/// Effects at fixed times after one start.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Timeline {
    /// What starts it.
    pub begin: Begin,
    /// Its effects, in the order the animation pane lists them.
    pub effects: Vec<Timed>,
}

/// An effect of a [`Timeline`] on a whole shape, or on a paragraph of its
/// text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Timed {
    /// How long after the timeline's start it plays, in milliseconds.
    pub at: u32,
    /// The shape.
    pub target: Target,
    /// The paragraph of the shape's text it plays on, from 0; `None` for the
    /// whole shape.
    pub paragraph: Option<u32>,
    /// The effect.
    pub effect: Effect,
}
