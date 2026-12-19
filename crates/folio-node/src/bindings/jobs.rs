//! The jobs of [`crate::jobs`] as napi-rs tasks: run on libuv's pool, each
//! answering a promise on the JavaScript thread.
//!
//! An `AbortSignal` passed with a call cancels its job: one that has not
//! started fails when it does, and a running one stops at its next query.
//! Either way the promise rejects with an error whose `code` is
//! `Cancelled`, as one an edit of the project cancelled does.
//!
//! The tasks are spawned on the environment, not returned as napi-rs's
//! `AsyncTask`, which would keep the `Project` borrowed until the promise
//! settles: a host must be able to edit the project, which cancels the
//! job, while the promise is pending.

use napi::bindgen_prelude::{AbortSignal, Error, PromiseRaw, Result, Status};
use napi::{Env, Task};

use super::{JsBuilt, JsDeck};
use crate::host::HostError;
use crate::jobs::{Cancel, CompileAllJob, CompileJob, DeckJob, is_cancelled};

/// A job's error for JavaScript: `code` `Cancelled` for a cancelled job.
pub(super) fn job_error(error: HostError) -> Error {
    if is_cancelled(&error) {
        Error::new(Status::Cancelled, error.0)
    } else {
        Error::from_reason(error.0)
    }
}

/// A job that a signal's abort cancels.
pub(super) trait Cancellable {
    /// What cancels it, until it runs.
    fn cancel(&self) -> Option<Cancel>;
}

/// The promise of a task run on libuv's pool, which `signal` cancels.
pub(super) fn spawn<'env, T>(
    env: &'env Env,
    task: T,
    signal: Option<AbortSignal>,
) -> Result<PromiseRaw<'env, T::JsValue>>
where
    T: Task + Cancellable + 'static,
{
    if let (Some(signal), Some(cancel)) = (&signal, task.cancel()) {
        signal.on_abort(move || cancel.cancel());
    }
    Ok(env.spawn(task)?.promise_object())
}

/// [`CompileJob`] as a task; `None` once it ran.
pub(super) struct Compile(pub(super) Option<CompileJob>);

impl Cancellable for Compile {
    fn cancel(&self) -> Option<Cancel> {
        self.0.as_ref().map(CompileJob::cancel)
    }
}

impl Task for Compile {
    type Output = crate::host::Built;
    type JsValue = JsBuilt;

    fn compute(&mut self) -> Result<Self::Output> {
        let job = self
            .0
            .take()
            .ok_or_else(|| Error::from_reason("the build ran already"))?;
        job.run().map_err(job_error)
    }

    fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
        Ok(JsBuilt::from(output))
    }
}

/// [`CompileAllJob`] as a task; `None` once it ran.
pub(super) struct CompileAll(pub(super) Option<CompileAllJob>);

impl Cancellable for CompileAll {
    fn cancel(&self) -> Option<Cancel> {
        self.0.as_ref().map(CompileAllJob::cancel)
    }
}

impl Task for CompileAll {
    type Output = Vec<crate::host::Built>;
    type JsValue = Vec<JsBuilt>;

    fn compute(&mut self) -> Result<Self::Output> {
        let job = self
            .0
            .take()
            .ok_or_else(|| Error::from_reason("the builds ran already"))?;
        job.run().map_err(job_error)
    }

    fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
        Ok(output.into_iter().map(JsBuilt::from).collect())
    }
}

/// [`DeckJob`] as a task; `None` once it ran.
pub(super) struct MakeDeck(pub(super) Option<DeckJob>);

impl Cancellable for MakeDeck {
    fn cancel(&self) -> Option<Cancel> {
        self.0.as_ref().map(DeckJob::cancel)
    }
}

impl Task for MakeDeck {
    type Output = Option<crate::host::Deck>;
    type JsValue = Option<JsDeck>;

    fn compute(&mut self) -> Result<Self::Output> {
        let job = self
            .0
            .take()
            .ok_or_else(|| Error::from_reason("the deck was made already"))?;
        job.run().map_err(job_error)
    }

    fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
        Ok(output.map(|deck| JsDeck { deck }))
    }
}
