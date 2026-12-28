//! The warning at text of a deck that no build of the project shows (SPEC
//! §11.3, D-1014-5): what stands outside the slides is handout notes, which
//! the slides leave out, so without a handout, or another build that sets
//! the document as pages, nobody sees it.
//!
//! It reads the other builds, so it runs beside a build, not in it: what
//! styling them reports belongs to them.

use std::collections::HashSet;

use ecow::{EcoString, eco_format};
use folio_component::{Location, Value};
use folio_core::db::{Build, Db, Read, build_files};
use folio_core::pipeline::{Selected, select, sequence};
use folio_core::style::{NodeName, StyledNode};

use crate::World;
use folio_core::diag::Diagnostic;

/// The code of the warning.
pub(crate) const OFF_SLIDES: &str = "off-slides";

/// What [`check`] found.
#[derive(Default)]
pub(crate) struct OffSlides<'db> {
    /// The warning, where text is shown nowhere.
    pub(crate) warning: Option<Diagnostic>,
    /// The files read for the other builds, so that a watcher checks the
    /// build again when one of them changes.
    pub(crate) reads: Vec<&'db Read>,
}

/// Looks for blocks outside the slides of `build` that no build of the
/// project shows. A build that already failed, with one of `diagnostics`,
/// is not looked at: what is outside its slides may be what is wrong.
pub(crate) fn check<'db>(
    world: &'db World,
    build: Build<'db>,
    diagnostics: &[Diagnostic],
) -> OffSlides<'db> {
    let mut out = OffSlides::default();
    if !diagnostics.iter().any(Diagnostic::is_error) {
        out.warning = unshown(world, build, &mut out.reads);
    }
    out
}

/// The warning at the first block outside the slides of `build` that no
/// build of the project shows, with how many more there are; `None` where
/// each is shown somewhere, or the build has no slides.
fn unshown<'db>(
    world: &'db World,
    build: Build<'db>,
    reads: &mut Vec<&'db Read>,
) -> Option<Diagnostic> {
    let db: &dyn Db = world.db();
    let slides = sequence(db, build).as_ref()?.slides.as_ref()?;
    let notes: HashSet<Location> = (slides.handout_notes.iter())
        .chain(slides.sections.iter().flat_map(|s| &s.handout_notes))
        .chain(slides.slides.iter().flat_map(|s| &s.handout_notes))
        .copied()
        .collect();
    if notes.is_empty() {
        return None;
    }
    // In document order, without what the build itself hides.
    let mut left: Vec<&StyledNode> = Vec::new();
    walk_shown(select(db, build).as_ref()?, &mut |node| {
        if matches!(node.name, NodeName::Element(_)) && notes.contains(&node.location) {
            left.push(node);
        }
    });
    for (variant, target) in world.builds() {
        if left.is_empty() {
            return None;
        }
        let version = build.version(db).clone();
        let other = Build::versioned(db, world.project(), target, variant, version);
        if other == build {
            continue;
        }
        let sequenced = sequence(db, other).as_ref();
        // The sources and stylesheets, then what evaluating them reads.
        reads.extend(build_files::accumulated::<Read>(db, other));
        reads.extend(sequence::accumulated::<Read>(db, other));
        // One with errors of its own: what it shows is not known.
        let (sequenced, selected) = (sequenced?, select(db, other).as_ref()?);
        // A build with slides shows none of it either. One without them
        // sets the document as pages, as a handout does.
        if sequenced.slides.is_none() {
            let mut shown = HashSet::new();
            walk_shown(selected, &mut |node| {
                shown.insert(node.location);
            });
            left.retain(|node| !shown.contains(&node.location));
        }
    }
    let first = left.first()?;
    let more = match left.len() - 1 {
        0 => EcoString::new(),
        1 => ", nor 1 more block".into(),
        n => eco_format!(", nor {n} more blocks"),
    };
    Some(
        Diagnostic::warning(
            first.span,
            eco_format!(
                "this stands outside every slide, and no build of the project shows it{more}"
            ),
        )
        .with_code(OFF_SLIDES)
        .with_hint(
            "put it in a `#slide`, or in a `#speaker` for the presenter alone; a variant with \
             `doc { presentation: handout; }` shows what stands between the slides",
        ),
    )
}

/// Calls `f` with each node that a build shows, parents first: not those
/// whose content it leaves out for a space or a placeholder (SPEC §6.3), or
/// that `visibility: hidden` hides, which a live build keeps for a state to
/// show (D-1712-1), nor what they hold.
fn walk_shown<'a>(selected: &'a Selected, f: &mut impl FnMut(&'a StyledNode)) {
    fn walk<'a>(
        node: &'a StyledNode,
        selected: &'a Selected,
        empty: &HashSet<Location>,
        f: &mut impl FnMut(&'a StyledNode),
    ) {
        let hidden = matches!(
            selected.styled.value(node, "visibility"),
            Some(Value::Keyword(k)) if k.as_str() == "hidden"
        );
        if hidden || empty.contains(&node.location) {
            return;
        }
        f(node);
        for child in &node.children {
            walk(child, selected, empty, f);
        }
    }
    let spaces = selected.spaces.iter().filter(|s| s.part.is_none());
    let empty = (spaces.map(|s| s.location))
        .chain(selected.replaced.iter().copied())
        .collect();
    walk(&selected.styled.root, selected, &empty, f);
}
