//! Builds and decks made off the host's thread (SPEC §12.4): each a job on
//! a handle of the project's database of its own, which runs on any
//! thread and can be cancelled from any other.
//!
//! [`Host::compile_job`], [`Host::compile_all_job`] and [`Host::deck_job`]
//! make a job on the host's thread, checking its names there, and the job
//! runs where the host puts it: the Node bindings run it on libuv's pool
//! and answer with a promise. Two things stop a job:
//!
//! - its [`Cancel`], which the bindings call when the host's `AbortSignal`
//!   aborts;
//! - an edit through the [`Host`]. A job waiting to start holds its handle
//!   where the host takes it back before the edit, as a deck's, and fails
//!   when it starts; a running job is cancelled by the edit, which waits
//!   until it gives its handle up, as every edit of a world does. Either
//!   way a job gives its handle up before it answers, so an edit never
//!   waits for a job's answer to reach the host's thread.
//!
//! A job that is cancelled fails with an error that says so
//! ([`is_cancelled`]), even where the cancellation came as its last stage
//! finished and it ran to the end.

use std::sync::{Arc, Mutex};

use folio::{BuildKey, Canceller, Name, World};
use rayon::prelude::*;

use crate::host::{Built, Deck, Host, HostError, HostResult, Slot, built, cancelled};

/// What cancels a job, from any thread; a clone is the same.
#[derive(Debug, Clone, Default)]
pub struct Cancel {
    inner: Arc<Mutex<Cancels>>,
}

#[derive(Debug, Default)]
struct Cancels {
    requested: bool,
    /// Whether the job has answered, after which a request does nothing.
    done: bool,
    /// The cancellers of the handles the job runs on.
    cancellers: Vec<Canceller>,
}

impl Cancel {
    /// Asks the job to stop: it fails as cancelled, at once where it is
    /// running and when it starts otherwise. Once it has answered, this
    /// does nothing.
    pub fn cancel(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.done {
            return;
        }
        inner.requested = true;
        for canceller in &inner.cancellers {
            canceller.cancel();
        }
    }

    /// Whether [`Cancel::cancel`] was called.
    pub fn is_requested(&self) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .requested
    }

    /// A handle the job runs on, which a request cancels: at once where
    /// one came before.
    fn watch(&self, world: &World) {
        let canceller = world.canceller();
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.requested {
            canceller.cancel();
        }
        inner.cancellers.push(canceller);
    }

    /// The job's answer, or cancelled where it was asked to stop. The
    /// handles it ran on are no longer watched: a request after the
    /// answer, such as an abort once a deck is made, changes nothing, and
    /// a deck keeps its handle uncancelled.
    fn answer<T>(&self, result: HostResult<T>) -> HostResult<T> {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        inner.cancellers.clear();
        if inner.requested {
            return Err(cancelled());
        }
        inner.done = true;
        result
    }
}

/// Whether a job's error is that it was cancelled, by its [`Cancel`] or by
/// an edit.
pub fn is_cancelled(error: &HostError) -> bool {
    *error == cancelled()
}

/// What every job holds until it starts: its handle in a slot the host
/// empties before an edit, and what cancels it.
#[derive(Debug)]
pub(crate) struct Waiting {
    slot: Arc<Mutex<Slot>>,
    cancel: Cancel,
}

impl Waiting {
    pub(crate) fn new(host: &mut Host) -> Self {
        let world = host.world().clone();
        Self {
            slot: host.slot(Some(world)),
            cancel: Cancel::default(),
        }
    }

    /// The handle, for a job that starts, watched by its [`Cancel`]; or
    /// cancelled where the project changed since the job was made, or the
    /// job was cancelled.
    pub(crate) fn start(&self) -> HostResult<World> {
        let world = self
            .slot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
            .ok_or_else(cancelled)?;
        if self.cancel.is_requested() {
            return Err(cancelled());
        }
        self.cancel.watch(&world);
        Ok(world)
    }

    /// What cancels the job.
    pub(crate) fn cancel(&self) -> Cancel {
        self.cancel.clone()
    }

    /// The job's answer, as [`Cancel`] gives it.
    pub(crate) fn answer<T>(&self, result: HostResult<T>) -> HostResult<T> {
        self.cancel.answer(result)
    }
}

/// Compiles one build on a handle, as [`Host::compile`] does.
fn compile(world: &World, key: &BuildKey) -> HostResult<Built> {
    let compiled = folio::compile_versioned(
        world,
        key.target,
        key.variant.as_ref(),
        key.version.as_ref(),
    )
    .map_err(|_| cancelled())?;
    Ok(built(
        world,
        key,
        compiled.output.map(|b| b.to_vec()),
        &compiled.diagnostics,
        &compiled.files,
    ))
}

/// One build, compiled off the host's thread ([`Host::compile_job`]).
#[derive(Debug)]
pub struct CompileJob {
    waiting: Waiting,
    key: BuildKey,
}

impl CompileJob {
    /// What cancels it.
    pub fn cancel(&self) -> Cancel {
        self.waiting.cancel.clone()
    }

    /// Compiles the build, as [`Host::compile`] does, and gives the
    /// project's handle up before it answers.
    pub fn run(self) -> HostResult<Built> {
        let world = self.waiting.start()?;
        let result = compile(&world, &self.key);
        drop(world);
        self.waiting.cancel.answer(result)
    }
}

/// Every build of the project, compiled in parallel off the host's thread
/// ([`Host::compile_all_job`]).
#[derive(Debug)]
pub struct CompileAllJob {
    waiting: Waiting,
    builds: Vec<BuildKey>,
}

impl CompileAllJob {
    /// What cancels it: every one of its builds.
    pub fn cancel(&self) -> Cancel {
        self.waiting.cancel.clone()
    }

    /// Compiles every build, as [`Host::compile_all`] does, in the order
    /// of [`Host::builds`], each on a handle of its own, and gives the
    /// project's handles up before it answers.
    pub fn run(self) -> HostResult<Vec<Built>> {
        let world = self.waiting.start()?;
        let handles: Vec<(World, BuildKey)> = self
            .builds
            .into_iter()
            .map(|key| {
                let handle = world.clone();
                self.waiting.cancel.watch(&handle);
                (handle, key)
            })
            .collect();
        drop(world);
        let results: Vec<HostResult<Built>> = handles
            .into_par_iter()
            .map(|(world, key)| compile(&world, &key))
            .collect();
        self.waiting.cancel.answer(results.into_iter().collect())
    }
}

/// A deck, made off the host's thread ([`Host::deck_job`]).
#[derive(Debug)]
pub struct DeckJob {
    waiting: Waiting,
    variant: Option<Name>,
}

impl DeckJob {
    /// What cancels it.
    pub fn cancel(&self) -> Cancel {
        self.waiting.cancel.clone()
    }

    /// Makes the deck, as [`Host::deck`] does. A deck the project changed
    /// under while it was made fails as cancelled: open it again.
    pub fn run(self) -> HostResult<Option<Deck>> {
        let world = self.waiting.start()?;
        // The deck keeps its handle in the slot, which the next edit
        // empties; a deck that is not made drops it here.
        let deck = Deck::new(world, self.variant, self.waiting.slot.clone());
        self.waiting.cancel.answer(deck)
    }
}

impl Host {
    /// A job that compiles one build ([`Host::compile`]) on any thread.
    pub fn compile_job(
        &mut self,
        variant: Option<&str>,
        target: &str,
        version: Option<&str>,
    ) -> HostResult<CompileJob> {
        let key = Host::build_key(variant, target, version)?;
        Ok(CompileJob {
            waiting: Waiting::new(self),
            key,
        })
    }

    /// A job that compiles every build ([`Host::compile_all`]) on any
    /// thread, the builds in parallel.
    pub fn compile_all_job(&mut self) -> CompileAllJob {
        CompileAllJob {
            builds: self.world().versioned_builds(),
            waiting: Waiting::new(self),
        }
    }

    /// A job that makes a variant's deck ([`Host::deck`]) on any thread.
    pub fn deck_job(&mut self, variant: Option<&str>) -> HostResult<DeckJob> {
        let variant = variant
            .map(|v| {
                Name::new(v).ok_or_else(|| HostError(format!("`{v}` is not a valid variant name")))
            })
            .transpose()?;
        Ok(DeckJob {
            waiting: Waiting::new(self),
            variant,
        })
    }
}
