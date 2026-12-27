//! The stages between Style and Layout (SPEC §2.1): Select, Sequence,
//! Resolve and Step styling, each a query on a [`Build`].
//!
//! The nine stages of §2.1 are these queries:
//!
//! 1. **Parse**: the host parses a source when it sets it, reparsing only
//!    the smallest block an edit touches ([`SourceFile`](crate::db::SourceFile));
//!    [`check_source`](crate::db::check_source) reports its syntax errors.
//! 2. **Evaluate**: [`evaluate`](crate::eval::evaluate) and the document
//!    model ([`document`]). Neither reads the
//!    target, and code that does not read `variant` is evaluated once for
//!    every variant.
//! 3. **Style**: [`styles()`].
//! 4. **Select**: [`select()`].
//! 5. **Sequence**: [`sequence()`].
//! 6. **Resolve**: [`resolve()`].
//! 7. **Step styling**: [`step_style()`].
//! 8. **Layout**, for the fixed-layout targets (PDF, live): the text stage
//!    ([`text`](crate::text::text)), the paragraph builder
//!    ([`lines`](crate::layout::lines)) and the page builder
//!    ([`pages`](crate::layout::pages())), which read the step-styled tree.
//! 9. **Emit**: the `folio` crate's `emit` query, which hands a
//!    fixed-layout target's pages to its writer. The Office targets fork
//!    after step styling and will take the step-styled tree (M4, M5).
//!
//! Every stage from Style on runs per variant and target. Select leaves
//! out what the variant does not show ([`crate::variants::select`]). Until
//! the milestones that fill them in, Sequence and Step styling pass the
//! styled tree on unchanged: Sequence until slides (M4), and Step styling
//! until steps (M4). Resolve passes it on with
//! the counters, markers, labels and references it resolved
//! ([`crate::resolve`]). They are queries already, so the stages after
//! them read the tree from the stage before, and an edit that leaves the
//! styled tree equal stops at Style (early cutoff, SPEC §2.3).

pub mod slides;
pub mod steps;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ecow::{EcoVec, eco_format};

use crate::db::{Build, Db};
use crate::diag::{self, Diagnostic};
use crate::eval::Element;
use crate::layout::pages;
use crate::model::document;
use crate::resolve::page_refs::{self, EXTRA_PASSES};
use crate::resolve::{PageNumbers, PageRef, Resolution, resolve_tree};
use crate::style::{Styled, styles};
use crate::variants::select::{Space, Unseen};

use self::slides::Slides;

/// The styled tree after Select (SPEC §2.1, §6.2, §6.3): the nodes the
/// variant does not show removed, and placeholders substituted
/// ([`crate::variants::select`]).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Selected {
    /// The tree.
    pub styled: Styled,
    /// The `doc` element of the document tree with the same content left
    /// out or replaced, or `None` when the variant shows all of the
    /// document tree ([`selected_root`]).
    pub root: Option<Element>,
    /// The elements and parts whose content `hidden` or `space`
    /// replaced, which layout sizes
    /// ([`Selection::spaces`](crate::variants::select::Selection::spaces)).
    pub spaces: EcoVec<Space>,
    /// In a build that shows what its variant hides ([`Build::ghosts`]),
    /// the elements kept that the variant leaves out
    /// ([`Selection::ghosts`](crate::variants::select::Selection::ghosts));
    /// empty in every other build.
    pub ghosts: EcoVec<folio_component::Location>,
    /// The elements whose content a placeholder replaced
    /// ([`Selection::replaced`](crate::variants::select::Selection::replaced)).
    pub replaced: EcoVec<folio_component::Location>,
    /// The text that nodes of render templates withhold
    /// ([`Selection::withheld`](crate::variants::select::Selection::withheld)).
    pub withheld: EcoVec<crate::variants::select::WithheldText>,
    /// The tree that is counted, where content is collected
    /// ([`Selection::counted`](crate::variants::select::Selection::counted)).
    counted: Option<Box<(Element, crate::style::StyledNode)>>,
    /// The numbered element of each entry of a collection
    /// ([`Selection::numbered`](crate::variants::select::Selection::numbered)).
    pub(crate) numbered: EcoVec<crate::variants::collect::Numbered>,
    /// The elements written in the body of a `#collected`, each with its
    /// copy in an entry that is printed
    /// ([`Selection::copies`](crate::variants::select::Selection::copies)).
    pub copies: EcoVec<(folio_component::Location, folio_component::Location)>,
    /// What the entries of the document's lists with a body and of the
    /// collections printed hold together, which Resolve counts on from.
    pub(crate) entries: crate::model::listed::EntrySize,
}

impl Selected {
    /// Whether something is printed elsewhere than where it is counted.
    pub(crate) fn collects(&self) -> bool {
        self.counted.is_some()
    }

    /// The `doc` element's node of the styled tree that counters, totals
    /// and lints read: the tree shown, with collected content where it is
    /// written (SPEC §6.2, D-1335-1).
    pub(crate) fn counted_node(&self) -> &crate::style::StyledNode {
        self.counted
            .as_ref()
            .map_or(&self.styled.root, |counted| &counted.1)
    }
}

/// The selected tree after Sequence (SPEC §2.1, §10.1, §11.3): split into
/// slides ([`slides`]). The steps of each slide are numbered with steps
/// (#90); until then every slide has one.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Sequenced {
    /// The tree. In a build of slides each block is on the page master of
    /// its slide ([`slides::master_name`]), and speaker notes are left out.
    pub styled: Styled,
    /// The slides, in document order, or `None` for a build without a
    /// `#slide`, or whose `presentation` is `handout`: a document of pages.
    pub slides: Option<Arc<Slides>>,
}

/// The sequenced tree after Resolve (SPEC §2.1, §4.5): counters,
/// cross-references, citations and queries resolved. Counters, markers and
/// references are resolved ([`Resolution`]); citations and queries come
/// later. The tree is the sequenced one: what Resolve generates is keyed by
/// location, and the text stage sets it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Resolved {
    /// The tree.
    pub styled: Styled,
    /// What was resolved.
    pub resolution: Resolution,
}

/// The resolved tree after Step styling (SPEC §2.1, §10.2): the collected
/// `:step` rules applied as a style delta per step of each slide. The tree
/// is every step's, as the stages before gave it: layout reads it, and the
/// Office targets will map it. Each step's delta and layout are those of
/// [`step_styles`], for the targets that show slides step by step (§10.4).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct StepStyled {
    /// The tree.
    pub styled: Styled,
}

/// Selects the content of a build (stage 4), or `None` when the document
/// could not be styled: what the variant does not show is left out of the
/// styled tree and the document tree, and placeholders replace content
/// (SPEC §6.2, §6.3; [`crate::variants::select`]).
#[salsa::tracked(returns(ref))]
pub fn select(db: &dyn Db, build: Build<'_>) -> Option<Selected> {
    // Shared by the layout passes and steps of a build.
    let base = build.base(db);
    if base != build {
        return select(db, base).clone();
    }
    let styled = crate::style::shown_styles(db, build)?;
    let project = build.project(db);
    let variant = build.variant(db).clone();
    let doc = document(db, project, variant.clone(), build.version(db).clone()).as_ref()?;
    // The document with what generators draw, where they draw (SPEC §3.2).
    let root = styled.document.as_deref().unwrap_or(&doc.root);
    let handout = crate::variants::select::is_handout(&styled.properties, &styled.root);
    let elsewhere = build.ghosts(db).then(|| shown_elsewhere(db, build));
    // A state may show what a live build hides (D-1712-1), and a moment what
    // a deck does.
    let unseen = match build.played(db) {
        _ if build.target(db) == folio_component::Target::Live => Unseen::All,
        Some(_) => Unseen::Some(&crate::runtime::moments(db, build).kept),
        None => Unseen::None,
    };
    let select =
        |root: &Element, node: &crate::style::StyledNode, entries: Option<&Element>, collect| {
            let selection = crate::variants::select::select_ghosts(
                db,
                project.manifest(db),
                variant.as_ref(),
                &styled.properties,
                root,
                node,
                build.sample(db).unwrap_or(0),
                handout,
                unseen,
                elsewhere.as_ref(),
                entries,
                collect,
            );
            for warning in &selection.spaceless {
                diag::report_shown(db, build, warning.clone());
            }
            selection
        };
    let point = crate::variants::collect::Point {
        db,
        build,
        printed: doc.uses.collected,
        entries: doc.entries,
    };
    let selection = select(
        root,
        &styled.root,
        doc.uses.entries.then_some(&doc.root),
        Some(point),
    );
    // The sampled states of animations (SPEC §10.3), each selected as the
    // final state is, so that a frame shows what the variant shows.
    let frames = styled
        .frames
        .iter()
        .map(|animation| crate::style::AnimationStates {
            states: animation
                .states
                .iter()
                .map(|(state, node)| {
                    let selected = select(state, node, None, None);
                    (
                        selected.root.unwrap_or_else(|| state.clone()),
                        selected.styled,
                    )
                })
                .collect(),
            ..animation.clone()
        })
        .collect();
    Some(Selected {
        styled: Styled {
            root: selection.styled,
            frames,
            ..styled.clone()
        },
        root: selection
            .root
            .or_else(|| styled.document.as_deref().cloned()),
        spaces: selection.spaces,
        ghosts: selection.ghosts,
        replaced: selection.replaced,
        withheld: selection.withheld,
        counted: selection.counted,
        numbered: selection.numbered,
        copies: selection.copies,
        entries: selection.entries.unwrap_or(doc.entries),
    })
}

/// The elements that the other variants of a build's project show, in the
/// build's version and target, for a build that shows what its variant
/// hides (D-153-1): each in their selected trees, less those whose content
/// `hidden` or `space` leaves out or a placeholder replaces there
/// too.
fn shown_elsewhere(db: &dyn Db, build: Build<'_>) -> HashSet<folio_component::Location> {
    fn walk(node: &crate::style::StyledNode, out: &mut HashSet<folio_component::Location>) {
        out.insert(node.location);
        for child in &node.children {
            walk(child, out);
        }
    }
    let project = build.project(db);
    let mut shown = HashSet::new();
    for declared in &project.manifest(db).variants {
        let name = &declared.name.v;
        if build.variant(db).as_ref() == Some(name) {
            continue;
        }
        let other = Build::versioned(
            db,
            project,
            build.target(db),
            Some(name.clone()),
            build.version(db).clone(),
        );
        let Some(selected) = select(db, other).as_ref() else {
            continue;
        };
        let mut theirs = HashSet::new();
        walk(&selected.styled.root, &mut theirs);
        // An entry's elements are looked for where its body writes them.
        theirs.extend(selected.copies.iter().map(|&(written, _)| written));
        for space in &selected.spaces {
            if space.part.is_none() {
                theirs.remove(&space.location);
            }
        }
        for location in &selected.replaced {
            theirs.remove(location);
        }
        shown.extend(theirs);
    }
    shown
}

/// The `doc` element of the document tree that Select reads for a build:
/// the evaluated document with what generators draw (SPEC §3.2), before
/// Select leaves out what the variant does not show; `None` when the
/// document could not be styled.
pub(crate) fn unselected_root<'db>(db: &'db dyn Db, build: Build<'db>) -> Option<&'db Element> {
    let build = build.base(db);
    let styled = styles(db, build).as_ref()?;
    match styled.document.as_deref() {
        Some(root) => Some(root),
        None => document(
            db,
            build.project(db),
            build.variant(db).clone(),
            build.version(db).clone(),
        )
        .as_ref()
        .map(|doc| &doc.root),
    }
}

/// The `doc` element of the document tree that a build shows: the
/// document tree after Select, which the stages after it read beside the
/// styled tree; or `None` when the document could not be styled.
pub fn selected_root<'db>(db: &'db dyn Db, build: Build<'db>) -> Option<&'db Element> {
    let build = build.base(db);
    let selected = select(db, build).as_ref()?;
    match &selected.root {
        Some(root) => Some(root),
        None => document(
            db,
            build.project(db),
            build.variant(db).clone(),
            build.version(db).clone(),
        )
        .as_ref()
        .map(|doc| &doc.root),
    }
}

/// The `doc` element of the document tree that a build counts: the tree it
/// shows ([`selected_root`]), with collected content where it is written
/// (SPEC §6.2, D-1335-1), which counters, totals, aggregates and lints
/// read; or `None` when the document could not be styled.
pub fn counted_root<'db>(db: &'db dyn Db, build: Build<'db>) -> Option<&'db Element> {
    let build = build.base(db);
    match &select(db, build).as_ref()?.counted {
        Some(counted) => Some(&counted.0),
        None => selected_root(db, build),
    }
}

/// Sequences the selected content of a build into slides (stage 5), or
/// `None` when the document could not be styled. Content Select left out
/// is on no slide. A build in which nothing starts a slide passes its tree
/// on ([`slides`]).
#[salsa::tracked(returns(ref))]
pub fn sequence(db: &dyn Db, build: Build<'_>) -> Option<Sequenced> {
    // Shared by the layout passes and steps of a build.
    let base = build.base(db);
    if base != build {
        return sequence(db, base).clone();
    }
    let selected = select(db, build).as_ref()?;
    let root = selected_root(db, build)?;
    Some(match slides::split(db, build, &selected.styled, root) {
        Some((styled, mut slides)) => {
            if let Some(slides) = &mut slides
                && build.played(db).is_some()
            {
                crate::runtime::moments(db, build).add_to(slides);
            }
            Sequenced {
                styled,
                slides: slides.map(Arc::new),
            }
        }
        None => Sequenced {
            styled: selected.styled.clone(),
            slides: None,
        },
    })
}

/// Resolves the counters, references, citations and queries of a build
/// (stage 6), or `None` when the document could not be styled: counters,
/// markers and references so far ([`resolve_tree`]).
///
/// Page-number references show the page numbers that [`settle`] found
/// for the build, or, for a layout pass of the fixpoint, those the pass
/// was made with. What does not depend on pages is resolved once for a
/// build and its passes ([`resolve_counters`]).
#[salsa::tracked(returns(ref))]
pub fn resolve(db: &dyn Db, build: Build<'_>) -> Option<Resolved> {
    // In the live runtime's world, the deck's resolution as it was, page
    // numbers included: nothing is counted or settled again for a change
    // of live values (SPEC §10.6, "Update path").
    if *crate::live::scoped(db, build.project(db)) {
        return resolve_counters(db, build.base(db)).clone();
    }
    // The deck of a handout shows the handout's page numbers, which its
    // pass carries ([`Build::handout_deck_step`]); it settles none of its
    // own, since the handout's pages hold what its references name.
    if build.deck(db) {
        let counted = resolve_counters(db, build.base(db)).as_ref()?;
        let mut resolution = counted.resolution.clone();
        if let Some(numbers) = build.pass(db)
            && !resolution.page_targets().is_empty()
        {
            resolution.set_pages(numbers);
        }
        return Some(Resolved {
            styled: counted.styled.clone(),
            resolution,
        });
    }
    // A step of a deck resolves as the build does.
    if build.step(db).is_some() {
        return resolve(db, build.base(db)).clone();
    }
    // A build that shows what its variant hides is numbered and its
    // references resolved as the build without it, page numbers
    // included: what it keeps is counted nowhere (D-153-1).
    if build.ghosts(db) {
        let resolution = resolve(db, build.without_ghosts(db))
            .as_ref()?
            .resolution
            .clone();
        let counted = resolve_counters(db, build.base(db)).as_ref()?;
        return Some(Resolved {
            styled: counted.styled.clone(),
            resolution,
        });
    }
    let counted = resolve_counters(db, build.base(db)).as_ref()?;
    let mut resolution = counted.resolution.clone();
    if !resolution.page_targets().is_empty() {
        match build.pass(db) {
            Some(numbers) => resolution.set_pages(numbers),
            None => {
                let numbers = settle(db, build);
                resolution.set_pages(numbers);
                report_unsettled(db, &resolution);
            }
        }
    }
    Some(Resolved {
        styled: counted.styled.clone(),
        resolution,
    })
}

/// Resolves what does not depend on pages: [`resolve`] without the page
/// numbers of page-number references, which show [`UNRESOLVED`] here.
///
/// [`UNRESOLVED`]: crate::resolve::UNRESOLVED
#[salsa::tracked(returns(ref))]
pub fn resolve_counters(db: &dyn Db, build: Build<'_>) -> Option<Resolved> {
    let sequenced = sequence(db, build).as_ref()?;
    // In the live runtime's world, the slide whose regions render stands
    // alone in the document, with the resolution of the whole deck
    // ([`crate::live::RegionScope`]).
    if let Some(scope) = build.project(db).live_scope(db) {
        return Some(Resolved {
            styled: sequenced.styled.clone(),
            resolution: (*scope.resolution).clone(),
        });
    }
    // The deck of a handout numbers what it shows as the handout does,
    // whose tree also holds what stands outside the slides (SPEC §10.4);
    // a build that shows what its variant hides as the build without it
    // (D-153-1).
    let resolution = if build.ghosts(db) {
        resolve_counters(db, build.without_ghosts(db))
            .as_ref()?
            .resolution
            .clone()
    } else if build.deck(db) {
        resolve_counters(db, build.without_deck(db).base(db))
            .as_ref()?
            .resolution
            .clone()
    } else if let Some(slides) = &sequenced.slides {
        // A deck numbers what it shows as the document does: on the
        // selected tree, which also holds what stands on no slide (handout
        // notes, deck sections and speaker notes), so that a reference on
        // a slide to an equation of a formula sheet outside the slides has
        // its number (D-1014-3), as in the handout of the same source. The
        // slides' page masters still say which counters restart per page.
        // Its page references show slides (D-1447-1).
        let selected = select(db, build).as_ref()?;
        let full = Styled {
            root: selected.counted_node().clone(),
            ..sequenced.styled.clone()
        };
        crate::resolve::resolve_deck(db, build, &full, &sequenced.styled.root, slides)
    } else if let Some(selected) = select(db, build).as_ref().filter(|s| s.counted.is_some()) {
        let counted = Styled {
            root: selected.counted_node().clone(),
            ..sequenced.styled.clone()
        };
        resolve_tree(db, build, &counted)
    } else {
        resolve_tree(db, build, &sequenced.styled)
    };
    Some(Resolved {
        styled: sequenced.styled.clone(),
        resolution,
    })
}

/// The page numbers that a build's page-number references show: the
/// bounded fixpoint of [`page_refs`], run as layout passes of the build
/// (SPEC §2.3).
///
/// The first pass knows no page. Each pass is the build with its
/// references set to the numbers the pass before measured, a key of its
/// own ([`Build::pass`]), so every pass is memoised like the build, and
/// the shaping, line-break and page caches serve the paragraphs and pages
/// that a pass leaves as they were. The passes stop when one measures the
/// numbers it was set with, or freeze the numbers after the extra passes;
/// the build is then laid out with them, as the last pass was. The
/// passes always start from no page known, so the numbers do not depend on
/// which stage a host asks for first or on what an earlier revision
/// found (SPEC §2.4).
///
/// A DOCX or PPTX build measures its tree with Folio's layout too, which
/// gives the cached results of its page fields (SPEC §11.2); the text
/// stage reports no layout warnings for it.
#[salsa::tracked(returns(ref))]
pub fn settle(db: &dyn Db, build: Build<'_>) -> PageNumbers {
    let build = build.base(db);
    let Some(counted) = resolve_counters(db, build).as_ref() else {
        return PageNumbers::default();
    };
    let mut used = PageNumbers::default().for_targets(counted.resolution.page_targets());
    loop {
        // A sample's build keeps its sample (SPEC §10.6).
        let pass = build.pass_of(db, used.clone());
        let Some(pages) = pages(db, pass).as_ref() else {
            return used;
        };
        let targets: Vec<_> = used.pages.iter().map(|(target, _)| *target).collect();
        let measured: Vec<Option<PageRef>> = pages
            .pages_of(&targets)
            .into_iter()
            .map(|page| {
                let page = page?;
                Some(PageRef {
                    place: u32::try_from(page + 1).ok()?,
                    // Word numbers its pages by their place (D-881-1).
                    label: match build.target(db) {
                        folio_component::Target::Docx => eco_format!("{}", page + 1),
                        _ => pages.pages.get(page)?.number.label(),
                    },
                })
            })
            .collect();
        let next = page_refs::next(&used, &measured);
        if next == used || next.frozen {
            return next;
        }
        used = next;
    }
}

/// Warns at each page-number reference whose target's page did not
/// settle, so its number was frozen, and at each whose target the build's
/// layout puts on no page, or on one without a number, so it shows
/// [`UNRESOLVED`]; and at each
/// footnote numbered per page whose page did not settle.
///
/// [`UNRESOLVED`]: crate::resolve::UNRESOLVED
fn report_unsettled(db: &dyn Db, resolution: &Resolution) {
    let numbers = &resolution.pages;
    for footnote in &resolution.footnotes {
        if resolution.footnotes_by_page() && numbers.unsettled.contains(&footnote.location) {
            diag::report(
                db,
                Diagnostic::warning(
                    footnote.span,
                    eco_format!(
                        "the page of this footnote did not settle after {EXTRA_PASSES} more layout \
                         passes, so its number, counted by its page, may be wrong"
                    ),
                )
                .with_hint(
                    "the width of footnote numbers moves this footnote between pages; rewording \
                     the text before it settles it",
                ),
            );
        }
    }
    for r in &resolution.references {
        let Some(target) = r.target.filter(|_| r.page.is_some()) else {
            continue;
        };
        if numbers.unsettled.contains(&target.location) {
            diag::report(
                db,
                Diagnostic::warning(
                    r.span,
                    eco_format!(
                        "the page of `<{}>` did not settle after {EXTRA_PASSES} more layout \
                         passes, so this reference shows the last pass's page, which may be wrong",
                        r.label
                    ),
                )
                .with_hint(
                    "the reference's own number moves its target between pages; rewording \
                     the text before the target, or a break before it, settles it",
                ),
            );
        } else if numbers.page(target.location).is_none() {
            diag::report(
                db,
                Diagnostic::warning(
                    r.span,
                    eco_format!(
                        "`<{}>` is on no page, so the reference has no page number to show",
                        r.label
                    ),
                )
                .with_hint(
                    "an inline element has no box of its own to find; refer to a block \
                     element, such as a heading, a figure or a display equation",
                ),
            );
        } else if (numbers.page(target.location)).is_some_and(|page| page.label.is_empty()) {
            diag::report(
                db,
                Diagnostic::warning(
                    r.span,
                    eco_format!(
                        "`<{}>` is on a page without a number, so the reference has none to show",
                        r.label
                    ),
                )
                .with_hint(
                    "the page's master has `page-numbering: none`; refer to the element without \
                     `form: \"page\"`, or number its page",
                ),
            );
        }
    }
}

/// What the Resolve stage resolved in a build, or `None` when the document
/// could not be styled.
pub fn resolution<'db>(db: &'db dyn Db, build: Build<'db>) -> Option<&'db Resolution> {
    resolve(db, build).as_ref().map(|r| &r.resolution)
}

/// Applies the `:step` rules of a build per step (stage 7), or `None` when
/// the document could not be styled. Until steps (M4) it passes the tree
/// on.
#[salsa::tracked(returns(ref))]
pub fn step_style(db: &dyn Db, build: Build<'_>) -> Option<StepStyled> {
    let resolved = resolve(db, build).as_ref()?;
    // The steps are styled with the tree, so that a build reports what
    // styling them finds; the tree does not depend on them.
    let _ = step_styles(db, build.base(db));
    // A step of a deck is its slides at that step (SPEC §10.4).
    if let Some(step) = build.step(db) {
        let base = build.base(db);
        if let (Some(slides), Some(styles), Some(root)) = (
            sequence(db, base).as_ref().and_then(|s| s.slides.clone()),
            step_styles(db, base).clone(),
            selected_root(db, base),
        ) {
            return Some(StepStyled {
                styled: steps::at_step(db, &resolved.styled, &slides, &styles, root, step),
            });
        }
    }
    Some(StepStyled {
        styled: resolved.styled.clone(),
    })
}

/// The style of each step of each slide of a build (stage 7, SPEC §10.2),
/// or `None` for a build that is not split into slides or could not be
/// styled ([`steps::style`]). A query of its own, beside [`step_style`],
/// so that an edit that changes only the steps leaves the tree that
/// layout reads as it was; and made for the build itself, which its
/// layout passes share.
#[salsa::tracked(returns(ref))]
pub fn step_styles(db: &dyn Db, build: Build<'_>) -> Option<Arc<steps::StepStyles>> {
    let build = build.base(db);
    let resolved = resolve_counters(db, build).as_ref()?;
    let slides = sequence(db, build).as_ref()?.slides.clone()?;
    let root = matched_root(db, build)?;
    Some(Arc::new(steps::style(
        db,
        build,
        &resolved.styled,
        &slides,
        root,
    )))
}

/// The tree that `:step` rules match, or `None` where there is none: the
/// tree the cascade matches, before Select, so that a structural selector
/// (`:nth(n)`, `:first`, `+`) counts the same siblings with `:step` as
/// without it, those a variant hides included (SPEC §10.2, #914), with what
/// generators draw (§3.2).
pub(crate) fn matched_root<'db>(db: &'db dyn Db, build: Build<'db>) -> Option<&'db Element> {
    let drawn = styles(db, build)
        .as_ref()
        .and_then(|styled| styled.document.as_deref());
    if drawn.is_some() {
        return drawn;
    }
    let document = document(
        db,
        build.project(db),
        build.variant(db).clone(),
        build.version(db).clone(),
    );
    document.as_ref().map(|document| &document.root)
}

/// The declarations that the rules of a step give the elements of a build's
/// slides ([`steps::decls_at`]); none for a build that is not split into
/// slides.
pub(crate) fn step_decls(
    db: &dyn Db,
    build: Build<'_>,
    step: u32,
) -> HashMap<folio_component::Location, EcoVec<crate::style::StepDecl>> {
    let decls = || {
        let styled = &resolve_counters(db, build).as_ref()?.styled;
        let slides = sequence(db, build).as_ref()?.slides.clone()?;
        let root = matched_root(db, build)?;
        Some(steps::decls_at(db, build, styled, &slides, root, step))
    };
    decls().unwrap_or_default()
}

/// The tree a build lays out or maps: the styled tree after every stage up
/// to Step styling, or `None` when the document could not be styled.
pub fn step_styled<'db>(db: &'db dyn Db, build: Build<'db>) -> Option<&'db Styled> {
    step_style(db, build).as_ref().map(|s| &s.styled)
}
