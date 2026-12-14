//! Flipbooks of sampled frames (SPEC §10.3, #1324): an animation that is
//! not a pure translation, shown in PowerPoint as its states one after
//! another in one place.
//!
//! The slide holds each state as a shape of its own, the state at `from`
//! first and the final state last, all at the same frame. When the
//! flipbook starts, with a click of the build sequence or as the slide
//! comes in, the state at `from` stays in view for an interval and then
//! leaves as frame 1 comes in, and each further frame comes in "after
//! previous", an interval later, as the one before it leaves, so that
//! frame `k` comes in `k` intervals after the start and the final state at
//! the animation's `duration` (#1325): Appear and Disappear, which take no time, each a
//! build group of its own, as every effect on a whole shape is
//! ([`super::effects`]). A frame other than the state at `from` is out of
//! view until the flipbook brings it in, as PowerPoint keeps a shape
//! whose first effect is an entrance.

use super::effects::Target;
use super::motion::Begin;

/// An animation's states shown one after another in one place.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Flipbook {
    /// The shapes of its states, in order: the state at `from` first,
    /// which is in view before it starts, then its frames, the last of
    /// them the final state.
    pub frames: Vec<Target>,
    /// What starts it.
    pub begin: Begin,
    /// How long each frame stays before the next comes in, in
    /// milliseconds.
    pub interval: u32,
}

impl Flipbook {
    /// When each frame after the state at `from` comes in, in
    /// milliseconds from the flipbook's start, with the frame it takes the
    /// place of: frame `k` at `k ·` [`Self::interval`], so that the state at
    /// `from` is in view for an interval too (#1325).
    pub fn stages(&self) -> impl Iterator<Item = (u64, Target, Target)> + '_ {
        self.frames.windows(2).enumerate().map(|(k, pair)| {
            let at = (k as u64 + 1) * u64::from(self.interval);
            (at, pair[1], pair[0])
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_frame_comes_in_an_interval_after_the_one_before() {
        let flipbook = Flipbook {
            frames: (0..4).map(Target::Shape).collect(),
            begin: Begin::Click(1),
            interval: 500,
        };
        let stages: Vec<_> = flipbook.stages().collect();
        assert_eq!(
            stages,
            vec![
                (500, Target::Shape(1), Target::Shape(0)),
                (1000, Target::Shape(2), Target::Shape(1)),
                (1500, Target::Shape(3), Target::Shape(2)),
            ]
        );
    }
}
