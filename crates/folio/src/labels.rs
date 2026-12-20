//! The labels a build can refer to (SPEC §4.5, §12.4, #160), for an
//! editor's reference picker: each label an element the build shows has,
//! in the order the build resolves them, with the element, its number and
//! where the label is written, so that a reference is chosen from a list,
//! not typed.

use std::collections::BTreeMap;

use folio_component::Target;
use folio_core::project::Name;
use serde::Serialize;

use crate::rename::OccurrenceKind;
use crate::{Failed, World};

/// A label a reference can name, or one written in the project that the
/// build does not show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LabelEntry {
    /// The label, without angle brackets.
    pub label: String,
    /// Whether the build shows what it labels, so that a reference to it
    /// resolves; a label only another variant shows is listed too, since
    /// a new label may not take its name.
    pub shown: bool,
    /// The element it names, where the build shows it: `figure`,
    /// `heading`, `equation`, `exam.question`.
    pub element: Option<String>,
    /// Its number as the build shows it, where it has one.
    pub number: Option<String>,
    /// The source the label is written in, where it is written once.
    pub path: Option<String>,
    /// The line it is written on, from 1.
    pub line: Option<usize>,
    /// The byte of that file it is written at, which a rename names.
    pub byte: Option<usize>,
    /// How many times the project's sources name it otherwise: references,
    /// `ref` fields, triggers and stylesheets' id selectors.
    pub references: usize,
}

/// The labels of the elements a build shows, in the order the build
/// resolves them, then those written in the project that it does not
/// show, by name. A label on content the variant replaces (`hidden`,
/// `answer-space`, a placeholder) is not shown: a reference to it shows
/// its text but is warned of.
pub fn labels(
    world: &World,
    target: Target,
    variant: Option<&Name>,
) -> Result<Vec<LabelEntry>, Failed> {
    // Where each label is written, where it is written once.
    let mut written: BTreeMap<String, Option<(String, usize, usize)>> = BTreeMap::new();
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
    let entry = |label: &str, element: Option<String>, number: Option<String>| {
        let at = written.get(label).cloned().flatten();
        let references = crate::rename::occurrences(world, label)
            .iter()
            .filter(|o| !matches!(o.kind, OccurrenceKind::Label | OccurrenceKind::Id))
            .count();
        LabelEntry {
            label: label.to_string(),
            shown: element.is_some(),
            element,
            number,
            path: at.as_ref().map(|(p, _, _)| p.clone()),
            line: at.as_ref().map(|(_, l, _)| *l),
            byte: at.map(|(_, _, b)| b),
            references,
        }
    };
    let mut out: Vec<LabelEntry> = Vec::new();
    if let Some(resolution) = crate::resolve(world, target, variant)? {
        for labelled in resolution.labels.iter().filter(|l| !l.replaced) {
            if out.iter().any(|e| e.label == labelled.label.as_str()) {
                continue;
            }
            let number = resolution
                .numbers
                .iter()
                .find(|n| n.target == labelled.target)
                .and_then(|n| n.number.as_ref().map(ToString::to_string));
            out.push(entry(
                labelled.label.as_str(),
                Some(labelled.element.to_string()),
                number,
            ));
        }
    }
    for name in written.keys() {
        if !out.iter().any(|e| &e.label == name) {
            out.push(entry(name, None, None));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Numbers come from stylesheets (none here); Studio's end-to-end test
    // reads them from the acceptance exam.
    #[test]
    fn labels_are_listed_with_numbers_references_and_those_not_shown() {
        let manifest =
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n";
        let mut world = World::builder().build(manifest, None).unwrap();
        let main = "= Waves <sec:w>\n\n#figure(caption: [A wave])[A] <fig:a>\n\nSee @fig:a and #ref(<fig:a>).\n\n\
                    #if false [#figure[B][Not shown] <fig:b>]\n";
        world.set_source("main.fol", main).unwrap();
        let found = labels(&world, Target::Pdf, None).unwrap();
        let brief: Vec<_> = found
            .iter()
            .map(|e| (e.label.as_str(), e.shown, e.number.as_deref(), e.references))
            .collect();
        assert_eq!(
            brief,
            [
                ("sec:w", true, None, 0),
                ("fig:a", true, None, 2),
                ("fig:b", false, None, 0),
            ]
        );
        let fig = &found[1];
        assert_eq!(fig.element.as_deref(), Some("figure"));
        assert_eq!((fig.path.as_deref(), fig.line), (Some("main.fol"), Some(3)));
        assert_eq!(&main[fig.byte.unwrap()..][..5], "fig:a");
    }
}
