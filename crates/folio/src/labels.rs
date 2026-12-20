//! The labels a build can refer to (SPEC §4.5, §12.4, #160), for an
//! editor's reference picker: each label an element the build shows has,
//! in the order the build resolves them, with the element, its number and
//! where the label is written, so that a reference is chosen from a list, not typed.

use folio_component::Target;
use folio_core::project::Name;
use serde::Serialize;

use crate::rename::OccurrenceKind;
use crate::{Failed, World};

/// A label a reference can name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LabelEntry {
    /// The label, without angle brackets.
    pub label: String,
    /// The element it names: `figure`, `heading`, `equation`,
    /// `exam.question`.
    pub element: String,
    /// Its number as the build shows it, where it has one.
    pub number: Option<String>,
    /// The source the label is written in, where it is written once.
    pub path: Option<String>,
    /// The line it is written on, from 1.
    pub line: Option<usize>,
    /// The byte of that file it is written at, which a rename names.
    pub byte: Option<usize>,
}

/// The labels of the elements a build shows, in the order the build
/// resolves them. A label on
/// content the variant replaces (`hidden`, `answer-space`, a placeholder)
/// is left out: a reference to it shows its text but is warned of.
pub fn labels(
    world: &World,
    target: Target,
    variant: Option<&Name>,
) -> Result<Vec<LabelEntry>, Failed> {
    let Some(resolution) = crate::resolve(world, target, variant)? else {
        return Ok(Vec::new());
    };
    // Where each label is written, where it is written once.
    let mut written: std::collections::BTreeMap<String, Option<(String, usize, usize)>> =
        std::collections::BTreeMap::new();
    for (name, at) in crate::rename::labels(world) {
        if !matches!(at.kind, OccurrenceKind::Label | OccurrenceKind::Id) {
            continue;
        }
        let line = world
            .source(&at.path)
            .map_or(1, |s| s.text()[..at.range.start].matches('\n').count() + 1);
        written
            .entry(name.to_string())
            .and_modify(|w| *w = None)
            .or_insert(Some((at.path.to_string(), line, at.range.start)));
    }
    let mut out: Vec<LabelEntry> = Vec::new();
    for labelled in resolution.labels.iter().filter(|l| !l.replaced) {
        if out.iter().any(|e| e.label == labelled.label.as_str()) {
            continue;
        }
        let number = resolution
            .numbers
            .iter()
            .find(|n| n.target == labelled.target)
            .and_then(|n| n.number.as_ref().map(ToString::to_string));
        let at = written.get(labelled.label.as_str()).cloned().flatten();
        out.push(LabelEntry {
            label: labelled.label.to_string(),
            element: labelled.element.to_string(),
            number,
            path: at.as_ref().map(|(p, _, _)| p.clone()),
            line: at.as_ref().map(|(_, l, _)| *l),
            byte: at.map(|(_, _, b)| b),
        });
    }
    Ok(out)
}
