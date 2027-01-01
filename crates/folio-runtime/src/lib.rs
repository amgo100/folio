//! The live runtime of Folio (SPEC §10.5): it runs the dynamic elements of a
//! live presentation, such as scores and sliders, through the live half
//! of their components' [`RuntimeBehaviour`]s.
//!
//! A [`Runtime`] keeps each dynamic element's [`StateBlob`], made by
//! [`RuntimeBehaviour::init`], delivers [`Event`]s to it through
//! [`RuntimeBehaviour::on_event`] and reads what it publishes through
//! [`RuntimeBehaviour::view`]. Time comes only from the [`SessionClock`],
//! which the host advances and which [`Event::Tick`] carries, so a
//! behaviour never reads a clock and a session can be replayed exactly.
//!
//! A [`Session`] runs a presentation over a runtime: it turns what the
//! host reports (moving between steps and slides, pointer input, keys,
//! Tab, the clock moving on) into events for the elements they concern,
//! by the delivery rules of SPEC §10.5, and records each delivery.
//!
//! The crate has no tokio, no threads, no file system and no clock of its
//! own, so that it compiles to WebAssembly (SPEC §2.2, §16.1). What it needs
//! of the compiler, the live-region sub-pipeline that evaluates and lays out
//! a `#live` region at given values (§10.6), the `folio` library injects as
//! a callback ([`LiveRegions`]), so the runtime depends on no core crate;
//! [`LiveRegionSet`] reads each region's values from a session and keeps
//! its renderings in a bounded cache.
//!
//! [`RuntimeBehaviour`]: folio_component::RuntimeBehaviour
//! [`RuntimeBehaviour::init`]: folio_component::RuntimeBehaviour::init
//! [`RuntimeBehaviour::on_event`]: folio_component::RuntimeBehaviour::on_event
//! [`RuntimeBehaviour::view`]: folio_component::RuntimeBehaviour::view
//! [`StateBlob`]: folio_component::StateBlob
//! [`Event`]: folio_component::Event
//! [`Event::Tick`]: folio_component::Event::Tick

#![forbid(unsafe_code)]

mod clock;
mod frames;
mod input;
mod live;
mod runtime;
mod session;

pub use self::clock::SessionClock;
pub use self::frames::{FRAME, Frames, KEPT_MISSES, Missed};
pub use self::input::{key_named, pointer_named};
pub use self::live::{
    BOUND_INTERVAL, INPUT_INTERVAL, LiveRegionSet, LiveRegions, RENDER_CACHE, Region, RegionId,
    RenderKey, Shown, region_seed,
};
pub use self::runtime::{Behaviour, ElementId, Runtime};
pub use self::session::{
    Binding, Delivery, Entry, EventLog, HostInput, Link, MAX_CASCADE, MirrorItem, PAUSED,
    Placement, Retrigger, Session, Slide, Standing, Start, Timeline, TimelineRun,
};
