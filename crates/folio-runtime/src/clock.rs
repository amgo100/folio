//! The session clock (SPEC §10.5).

use std::time::Duration;

use folio_component::SessionTime;

/// The clock of a live session: how long the session has run.
///
/// The runtime never reads a clock of the system. The host, such as
/// `folio present`, reads its own and advances this one, and every
/// [`Event::Tick`](folio_component::Event::Tick) carries the time it
/// shows, so the same advances give the same session. It only moves
/// forward: an earlier time is ignored.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub struct SessionClock {
    now: SessionTime,
}

impl SessionClock {
    /// A clock at the start of a session.
    pub fn new() -> Self {
        Self::default()
    }

    /// The time it shows.
    pub fn now(&self) -> SessionTime {
        self.now
    }

    /// Moves it to a time, unless the time is earlier than the one it
    /// shows; returns the time it shows then.
    pub fn advance_to(&mut self, time: SessionTime) -> SessionTime {
        self.now = self.now.max(time);
        self.now
    }

    /// Moves it on by a duration; returns the time it shows then.
    pub fn advance_by(&mut self, duration: Duration) -> SessionTime {
        self.now = self.now.after(duration);
        self.now
    }
}
