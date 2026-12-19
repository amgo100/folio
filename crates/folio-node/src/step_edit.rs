//! A deck's steps and live regions' samples for an editor's step strip
//! (SPEC §10.7, §12.4, #154), as plain JSON values with byte offsets in the
//! sources' UTF-8 text:
//!
//! - [`Host::deck_steps`]: each slide with its steps, transition and step
//!   controls (`folio::step_edit::deck_steps`).
//! - [`Host::move_step`] and [`Host::set_steps`]: the change that moves a
//!   control to another step or writes its steps.
//! - [`Host::live_samples`] and [`Host::set_samples`]: a live region's
//!   samples and the change that writes others.
//!
//! Each change has the shape of a style edit's (`crate::style_edit`):
//! `{ files: [{ path, range, text }], label: null, undo }`, which the host
//! makes as an `editSource` operation of its `Editor`. The core changes
//! nothing. Effects are set as style edits (`Project.formatElement`).

use folio::step_edit::{self, Change, Control, Place, Sample, StepEditError};
use serde_json::{Value, json};

use crate::host::{Host, HostError, HostResult};

fn place(place: &Place) -> Value {
    json!({
        "path": place.path.as_str(),
        "range": { "start": place.range.start, "end": place.range.end },
    })
}

fn control(control: &Control) -> Value {
    json!({
        "kind": control.kind,
        "place": control.place.as_ref().map(place),
        "steps": control.steps,
        "first": control.first,
        "spec": control.spec.as_ref().map(|spec| json!({
            "field": spec.field,
            "range": { "start": spec.range.start, "end": spec.range.end },
            "text": spec.text,
        })),
        "entrance": control.entrance,
        "exit": control.exit,
        "emphasis": control.emphasis,
    })
}

fn change(change: &Change) -> Value {
    json!({
        "files": [{
            "path": change.path.as_str(),
            "range": { "start": change.range.start, "end": change.range.end },
            "text": change.text,
        }],
        "label": null,
        "undo": change.label,
    })
}

fn error(error: StepEditError) -> HostError {
    HostError(error.to_string())
}

fn span(byte: usize, end: Option<usize>) -> std::ops::Range<usize> {
    byte..end.unwrap_or(byte).max(byte)
}

/// The samples a host gives: an array of samples, each an array of `[name,
/// value]` pairs, the values as written (`"30"`, `"\"fast\""`).
fn samples_of(value: &Value) -> HostResult<Vec<Sample>> {
    let bad = || HostError("samples are an array of arrays of [name, value] pairs".into());
    value
        .as_array()
        .ok_or_else(bad)?
        .iter()
        .map(|sample| {
            sample
                .as_array()
                .ok_or_else(bad)?
                .iter()
                .map(|pair| {
                    let pair = pair.as_array().filter(|p| p.len() == 2).ok_or_else(bad)?;
                    let name = pair[0].as_str().ok_or_else(bad)?;
                    let value = match &pair[1] {
                        Value::String(text) => text.clone(),
                        Value::Number(n) => n.to_string(),
                        Value::Bool(b) => b.to_string(),
                        _ => return Err(bad()),
                    };
                    Ok((name.into(), value))
                })
                .collect()
        })
        .collect()
}

impl Host {
    /// Each slide of a build with its steps: `[{ index, place, steps,
    /// transition, controls: [{ kind, place, steps, first, spec, entrance,
    /// exit, emphasis }] }]`, or `null` for a build without slides.
    pub fn deck_steps(&self, target: &str, variant: Option<&str>) -> HostResult<Option<Value>> {
        let key = Host::build_key(variant, target, None)?;
        let slides = step_edit::deck_steps(self.world(), key.target, key.variant.as_ref())
            .map_err(crate::host::failed)?;
        Ok(slides.map(|slides| {
            Value::Array(
                slides
                    .iter()
                    .map(|slide| {
                        json!({
                            "index": slide.index,
                            "place": slide.place.as_ref().map(place),
                            "steps": slide.steps,
                            "transition": slide.transition,
                            "controls": slide.controls.iter().map(control).collect::<Vec<_>>(),
                        })
                    })
                    .collect(),
            )
        }))
    }

    /// The change that moves the step control written at bytes `byte` to
    /// `end` of the source at `path` so that it starts at step `to`.
    pub fn move_step(
        &self,
        target: &str,
        variant: Option<&str>,
        path: &str,
        byte: usize,
        end: Option<usize>,
        to: u32,
    ) -> HostResult<Value> {
        let key = Host::build_key(variant, target, None)?;
        step_edit::move_to(
            self.world(),
            key.target,
            key.variant.as_ref(),
            path,
            span(byte, end),
            to,
        )
        .map(|c| change(&c))
        .map_err(error)
    }

    /// The change that writes `steps` as the steps of the control written at
    /// bytes `byte` to `end` of the source at `path`.
    #[allow(clippy::too_many_arguments)]
    pub fn set_steps(
        &self,
        target: &str,
        variant: Option<&str>,
        path: &str,
        byte: usize,
        end: Option<usize>,
        steps: &str,
    ) -> HostResult<Value> {
        let key = Host::build_key(variant, target, None)?;
        step_edit::set_steps(
            self.world(),
            key.target,
            key.variant.as_ref(),
            path,
            span(byte, end),
            steps,
        )
        .map(|c| change(&c))
        .map_err(error)
    }

    /// The samples of the live region written at bytes `byte` to `end` of
    /// the source at `path`: `{ region, written, samples, params }`, each
    /// sample an array of `[name, value]` pairs as written, `samples`
    /// `null` where they are not written as literals.
    pub fn live_samples(
        &self,
        target: &str,
        variant: Option<&str>,
        path: &str,
        byte: usize,
        end: Option<usize>,
    ) -> HostResult<Value> {
        let key = Host::build_key(variant, target, None)?;
        let found = step_edit::samples(
            self.world(),
            key.target,
            key.variant.as_ref(),
            path,
            span(byte, end),
        )
        .map_err(error)?;
        Ok(json!({
            "region": place(&found.region),
            "written": found.written.map(|r| json!({ "start": r.start, "end": r.end })),
            "samples": found.samples.map(|samples| samples
                .iter()
                .map(|sample| sample
                    .iter()
                    .map(|(name, value)| json!([name.as_str(), value]))
                    .collect::<Vec<_>>())
                .collect::<Vec<_>>()),
            "params": found.params.iter().map(|p| p.as_str()).collect::<Vec<_>>(),
        }))
    }

    /// The change that writes `samples` (an array of arrays of `[name,
    /// value]` pairs) as the samples of the live region written at bytes
    /// `byte` to `end` of the source at `path`; an empty array takes them
    /// away.
    pub fn set_samples(
        &self,
        target: &str,
        variant: Option<&str>,
        path: &str,
        byte: usize,
        end: Option<usize>,
        samples: &Value,
    ) -> HostResult<Value> {
        let key = Host::build_key(variant, target, None)?;
        let samples = samples_of(samples)?;
        step_edit::set_samples(
            self.world(),
            key.target,
            key.variant.as_ref(),
            path,
            span(byte, end),
            &samples,
        )
        .map(|c| change(&c))
        .map_err(error)
    }
}
