//! The editor's typing fast path (SPEC §12.4, §7.2, §14.1).
//!
//! A [`Typist`] keeps what one build of the world last laid out (its text,
//! lines and pages) and takes the edits that typing makes. An edit inside
//! one paragraph's text whose element and style it leaves alone is made to
//! the world and, without evaluation, styling or resolution, the paragraph
//! is set again on its page from what the build last laid out: its text
//! spliced and shaped again, broken into lines within
//! [`TYPING_BUDGET`] (greedily past it), and put in place of its old lines
//! ([`folio_core::layout::typing`]). The edited page comes back as a
//! fragment and a display list, for the editor to draw at once; the full
//! incremental compile follows.
//!
//! An edit takes the fast path when:
//!
//! - it neither adds nor removes a line break of the source, and it lies in
//!   a run of text and spaces of markup that stays such a run, with the
//!   same nodes around it: typing that makes or ends markup (`*`, `#`, a
//!   list marker at a line's start, a quotation mark) takes the full path;
//! - the run is the text of one paragraph, once, in the build's flow: not
//!   text a closure sets in several places, a footnote's, or content that
//!   answer space measures;
//! - nothing else reads the paragraph's text: a heading's, a caption's, the
//!   first paragraph of a block with a running mark, or, where the
//!   document has an outline or a list, of any element but a paragraph
//!   ([`folio_core::layout::typing::editable`]);
//! - the font of the text has every new character;
//! - the page shows the paragraph whole as the build set it (see
//!   [`folio_core::layout::typing`]).
//!
//! Every other edit is made to the world with nothing more, and the
//! typist waits for [`Typist::settle`].
//!
//! **Layout stability** (SPEC §12.4): the fast path never moves a float or
//! another page's content; a paragraph that gains a line pushes what
//! follows it down its own page. The host takes the full compile's pages
//! for the pages below the edit once typing has paused for
//! [`REFLOW_PAUSE`], and calls [`Typist::settle`] with the world those
//! pages came from. Once idle, the pages are the full compile's, which are
//! the export's: a paragraph broken greedily is broken by total fit again
//! there.
//!
//! The typist must see every edit of its build's sources: an edit made to
//! the world another way, or a change to its manifest, data or fonts,
//! leaves it stale until the next [`Typist::settle`]. It checks that the
//! world's sources are those it last saw, and takes the full path where
//! they are not.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use ecow::{EcoString, EcoVec};
use folio_component::{Abs, Fragment, FragmentItem, Location, Name, SourceRef, Target};
use folio_core::db::Db;
use folio_core::layout::typing::{self, Shown};
use folio_core::layout::{Clock, Deadline, LineSlot, Maths, ParagraphLayout};
use folio_core::span_map::source_ref;
use folio_core::style::Properties;
use folio_core::text::{Text, TextParagraph};
use folio_render::DisplayList;
use folio_syntax::{LinkedNode, Side, Source, Span, SyntaxKind, SyntaxNode};

use crate::{Failed, Fonts, World, WorldError};

pub use folio_core::layout::TYPING_BUDGET;

/// How long typing pauses before the host takes the full compile's pages
/// below the edited one (SPEC §12.4).
pub const REFLOW_PAUSE: Duration = Duration::from_millis(300);

/// The typing fast path of one build of a world (see the module's
/// documentation).
pub struct Typist {
    target: Target,
    variant: Option<Name>,
    base: Option<Base>,
}

/// What a build last laid out, with the fast path's edits since.
struct Base {
    /// The build's paragraphs, as it set them.
    text: Text,
    /// The slot of each paragraph's lines and the build's formulas.
    slots: EcoVec<LineSlot>,
    maths: Maths,
    /// The build's lines and pages, as it set them.
    layouts: EcoVec<Arc<ParagraphLayout>>,
    pages: EcoVec<Fragment>,
    /// How far down each page its body's flow reaches
    /// ([`typing::flow_end`]), as the page shows it now.
    flow_ends: Vec<Option<Abs>>,
    props: Arc<Properties>,
    fonts: Fonts,
    /// The build's empty bodies, for the caret maps of its pages.
    bodies: crate::caret::Bodies,
    /// The page that shows each paragraph whole ([`typing::placed`]).
    placed: HashMap<usize, usize>,
    /// The paragraphs the fast path may set again
    /// ([`typing::editable`]).
    editable: Vec<bool>,
    /// The paragraph each source node's text is in, and how many of the
    /// build's paragraphs hold it.
    spans: HashMap<Span, (usize, usize)>,
    /// The sources the layout was made from, by path.
    sources: HashMap<EcoString, Source>,
    /// The pages that name each source node, as fragments name them.
    named: HashMap<SourceRef, Vec<usize>>,
    /// The paragraphs the fast path set again since, with their lines.
    edited: HashMap<usize, (TextParagraph, Arc<ParagraphLayout>)>,
    /// The pages it set again.
    retyped: HashMap<usize, Fragment>,
}

impl Base {
    /// Takes the new numbers a reparse gave the nodes in `renumbered` into
    /// the layout's paragraphs other than `edited`; the fast path renumbers
    /// that and the page that shows them itself.
    fn renumber(&mut self, renumbered: &HashMap<Span, Span>, edited: usize) {
        let mut paragraphs = Vec::new();
        let moved: Vec<_> = renumbered
            .iter()
            .filter_map(|(old, new)| Some((*new, self.spans.remove(old)?)))
            .collect();
        for (new, entry) in moved {
            if entry.0 != edited {
                paragraphs.push(entry.0);
            }
            self.spans.insert(new, entry);
        }
        paragraphs.sort_unstable();
        paragraphs.dedup();
        for index in paragraphs {
            let Some((paragraph, layout)) = self.paragraph(index) else {
                continue;
            };
            let mut paragraph = paragraph.clone();
            let layout = Arc::new(layout.clone());
            renumber_paragraph(&mut paragraph, renumbered);
            self.edited.insert(index, (paragraph, layout));
        }
        // Only the page shown names them ([`set`](Typist::set) checks).
        let renumbered = refs(renumbered);
        self.bodies.renumber(&renumbered);
        for (old, new) in renumbered {
            if let Some(on) = self.named.remove(&old) {
                self.named.entry(new).or_default().extend(on);
            }
        }
    }

    /// Paragraph `index` and its lines as the page shows them now.
    fn paragraph(&self, index: usize) -> Option<(&TextParagraph, &ParagraphLayout)> {
        match self.edited.get(&index) {
            Some((paragraph, layout)) => Some((paragraph, layout)),
            None => Some((self.text.paragraphs.get(index)?, self.layouts.get(index)?)),
        }
    }

    /// Page `index` as it shows now.
    fn page(&self, index: usize) -> Option<&Fragment> {
        self.retyped.get(&index).or_else(|| self.pages.get(index))
    }
}

/// What [`Typist::type_text`] made of an edit, which [`Typist::commit`]
/// then makes to the world.
#[derive(Debug, Clone)]
pub struct Typed {
    /// The page the fast path set again, or why the edit takes the full
    /// path.
    pub page: Result<TypedPage, Slow>,
    /// Whether the fast path set the page again.
    fast: bool,
    /// The edit.
    path: EcoString,
    range: Range<usize>,
    with: EcoString,
    /// The source the edit's range is in, as it was before the edit.
    before: Option<Source>,
    /// The source after it, where the fast path parsed it.
    parsed: Option<Source>,
}

impl Typed {
    /// Whether `world` holds the edit: its source is the one the edit
    /// made, as after [`Typist::commit`] or the same edit made another way.
    pub fn is_made(&self, world: &World) -> bool {
        let Some(now) = world.source(&self.path) else {
            return false;
        };
        if let Some(parsed) = &self.parsed {
            return same_text(&now, parsed);
        }
        let Some(before) = &self.before else {
            return false;
        };
        let (old, now) = (before.text(), now.text());
        let (head, tail) = (&old[..self.range.start], &old[self.range.end..]);
        now.len() == head.len() + self.with.len() + tail.len()
            && now.starts_with(head)
            && now[head.len()..].starts_with(self.with.as_str())
            && now.ends_with(tail)
    }
}

/// A world's files with one source as an edit made it.
struct Edited<'a> {
    world: &'a World,
    parsed: &'a Source,
}

impl crate::diag::Files for Edited<'_> {
    fn path(&self, id: folio_syntax::FileId) -> Option<EcoString> {
        crate::diag::Files::path(self.world, id)
    }

    fn source(&self, id: folio_syntax::FileId) -> Option<Source> {
        if id == self.parsed.id() {
            return Some(self.parsed.clone());
        }
        crate::diag::Files::source(self.world, id)
    }

    fn text_start(&self, id: folio_syntax::FileId) -> usize {
        crate::diag::Files::text_start(self.world, id)
    }
}

/// A page the fast path set again.
#[derive(Debug, Clone)]
pub struct TypedPage {
    /// The page, as an index into the build's pages.
    pub index: usize,
    /// The page: the last layout's, with the edited paragraph's new lines.
    pub fragment: Fragment,
    /// Its display list.
    pub list: DisplayList,
    /// Whether the paragraph was broken by total fit, as the full compile
    /// breaks it; `false` where it took longer than [`TYPING_BUDGET`] and
    /// was broken greedily.
    pub optimal: bool,
}

/// Why an edit took the full path.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum Slow {
    /// The typist has no layout of the build: [`Typist::settle`] has not
    /// run since it was made, or since an edit took the full path.
    Unsettled,
    /// The world's sources are not those of the typist's layout.
    Stale,
    /// The edit adds or removes a line break, or is not in a run of text
    /// and spaces of markup, or changes the markup around it.
    Markup,
    /// The run is not the text of one paragraph of the build's flow, once.
    NotOneParagraph,
    /// Something else reads the paragraph's text: an outline, a list or a
    /// running mark.
    Read,
    /// The paragraph's font lacks a new character, or the text is not one
    /// segment's.
    Text,
    /// The page does not show the paragraph whole as the build set it, or
    /// the new lines cannot be fitted in.
    Layout,
}

impl Typist {
    /// A typist for a build of a world: a variant (`None` only for a
    /// project that declares none) for a target that is laid out.
    pub fn new(target: Target, variant: Option<Name>) -> Self {
        Self {
            target,
            variant,
            base: None,
        }
    }

    /// Whether the typist has a layout to set edits in.
    pub fn is_settled(&self) -> bool {
        self.base.is_some()
    }

    /// Forgets the layout, as after an edit that took the full path, until
    /// the next [`Self::settle`].
    pub fn unsettle(&mut self) {
        self.base = None;
    }

    /// The caret map of the page the fast path set again for `typed`, its
    /// stops at page 0 and resolved against the source the edit makes, so
    /// that an editor can move the caret over the new text before the full
    /// layout: `None` where the edit took the full path, or the world's
    /// source is neither the one the keystroke was read against nor the
    /// one it makes. The fonts are the layout's, so nothing is compiled.
    pub fn caret(&self, world: &World, typed: &Typed) -> Option<crate::caret::CaretMap> {
        let (Ok(page), Some(parsed), Some(base)) = (&typed.page, &typed.parsed, &self.base) else {
            return None;
        };
        let now = world.source(&typed.path)?;
        if !same_text(&now, parsed) && !typed.before.as_ref().is_some_and(|b| same_text(&now, b)) {
            return None;
        }
        let files = Edited { world, parsed };
        Some(crate::caret::CaretMap::with_bodies(
            &files,
            &[&page.fragment],
            &base.fonts,
            &base.bodies,
        ))
    }

    /// Takes the world's layout of the build, after the full compile (the
    /// queries it reads are then memoised): returns whether the build was
    /// laid out. Fails as [`crate::pages`] does.
    pub fn settle(&mut self, world: &World) -> Result<bool, Failed> {
        self.base = None;
        // Shuffled versions lay out each version's build, which the fast
        // path does not follow yet: every edit takes the full path.
        if world.manifest().version_keys().iter().any(Option::is_some) {
            return Ok(false);
        }
        let variant = self.variant.as_ref();
        let Some(pages) = crate::pages(world, self.target, variant)? else {
            return Ok(false);
        };
        let Some(text) = crate::text(world, self.target, variant)? else {
            return Ok(false);
        };
        let Some(lines) = crate::lines(world, self.target, variant)? else {
            return Ok(false);
        };
        let fonts = crate::fonts(world)?;
        let bodies = crate::caret::Bodies::new(world, self.target, variant, None, false)?;
        let (props, listed) = crate::stage(world, || {
            let db = world.db();
            let build =
                folio_core::db::Build::new(db, world.project(), self.target, self.variant.clone());
            let props = folio_core::pipeline::step_styled(db, build).map(|s| s.properties.clone());
            let listed = folio_core::model::uses(db, world.project(), self.variant.clone(), None)
                .as_ref()
                .is_none_or(|uses| {
                    uses.builtin("outline")
                        || uses.builtin("list-of")
                        || uses.builtin("list-value")
                        || uses.collected
                });
            (props, listed)
        })?;
        let Some(props) = props else {
            return Ok(false);
        };
        let editable = typing::editable(&text, &props, listed);
        let placed = typing::placed(&pages, &lines);
        let mut spans: HashMap<Span, (usize, usize)> = HashMap::new();
        for (i, paragraph) in text.paragraphs.iter().enumerate() {
            for source in &paragraph.sources {
                spans
                    .entry(source.span)
                    .and_modify(|(_, count)| *count += 1)
                    .or_insert((i, 1));
            }
        }
        let sources = world
            .source_paths()
            .filter_map(|path| Some((EcoString::from(path.as_str()), world.source(path.as_str())?)))
            .collect();
        self.base = Some(Base {
            text,
            slots: lines.slots,
            maths: lines.maths,
            layouts: lines.paragraphs,
            pages: pages
                .pages
                .iter()
                .map(|page| page.fragment.clone())
                .collect(),
            flow_ends: pages.pages.iter().map(typing::flow_end).collect(),
            named: named(pages.pages.iter().map(|page| &page.fragment)),
            props,
            fonts,
            bodies,
            placed,
            editable,
            spans,
            sources,
            edited: HashMap::new(),
            retyped: HashMap::new(),
        });
        Ok(true)
    }

    /// Reads an edit that replaces the bytes `range` of the source at
    /// `path` with `with`, and sets the edited paragraph again on its page
    /// where the fast path applies (see the module's documentation), with
    /// total fit running for [`TYPING_BUDGET`] by `clock`. The world is
    /// left as it is: [`Self::commit`] makes the edit to it, once the page
    /// is on its way to the screen.
    pub fn type_text(
        &mut self,
        world: &World,
        path: &str,
        range: Range<usize>,
        with: &str,
        clock: &dyn Clock,
    ) -> Result<Typed, WorldError> {
        let mut typed = Typed {
            page: Err(Slow::Unsettled),
            fast: false,
            path: path.into(),
            range: range.clone(),
            with: with.into(),
            before: None,
            parsed: None,
        };
        let project_path =
            crate::ProjectPath::new(path).ok_or_else(|| WorldError::InvalidPath(path.into()))?;
        let source = world
            .source(path)
            .ok_or(WorldError::NotFound(project_path))?;
        let text = source.text();
        if range.start > range.end
            || range.end > text.len()
            || !text.is_char_boundary(range.start)
            || !text.is_char_boundary(range.end)
        {
            return Err(WorldError::InvalidRange(range));
        }
        typed.before = Some(source.clone());
        let plan = match self.plan(world, &source, path, range.clone(), with) {
            Ok(plan) => plan,
            Err(slow) => {
                typed.page = Err(slow);
                return Ok(typed);
            }
        };
        let mut edited = source.clone();
        let reparsed = edited.edit(range, with);
        typed.page = self.set(&source, &edited, reparsed, path, plan, world, clock);
        typed.fast = typed.page.is_ok();
        typed.parsed = Some(edited);
        Ok(typed)
    }

    /// Makes an edit that [`Self::type_text`] read to the world, as
    /// [`World::edit_source`] does, and returns the range of the source's
    /// new text that was reparsed. Where the edit took the full path, the
    /// typist forgets its layout until the next [`Self::settle`]. Where the
    /// source changed since `type_text` read it, the edit's range is no
    /// longer the one it named: nothing is made and the answer is `None`,
    /// and the caller makes the edit again against the source as it is.
    pub fn commit(
        &mut self,
        world: &mut World,
        typed: Typed,
    ) -> Result<Option<Range<usize>>, WorldError> {
        if !typed.fast {
            self.base = None;
        }
        let Some(before) = typed.before else {
            return Ok(None);
        };
        let reparsed = typed.range.start..typed.range.start + typed.with.len();
        if let Some(new) = typed.parsed {
            if world.set_edited_source(&typed.path, &before, new)? {
                return Ok(Some(reparsed));
            }
            // The world changed in between: the layout is not its.
            self.base = None;
            return Ok(None);
        }
        if !world
            .source(&typed.path)
            .is_some_and(|now| same_text(&now, &before))
        {
            self.base = None;
            return Ok(None);
        }
        world
            .edit_source(&typed.path, typed.range, &typed.with)
            .map(Some)
    }

    /// [`Self::type_text`] and [`Self::commit`] at once: the edit made to
    /// the world, with the page the fast path set again or why it did not.
    pub fn edit(
        &mut self,
        world: &mut World,
        path: &str,
        range: Range<usize>,
        with: &str,
        clock: &dyn Clock,
    ) -> Result<Result<TypedPage, Slow>, WorldError> {
        let mut typed = self.type_text(world, path, range, with, clock)?;
        // The page is the caller's; the commit needs only whether it was set.
        let page = std::mem::replace(&mut typed.page, Err(Slow::Unsettled));
        self.commit(world, typed)?;
        Ok(page)
    }

    /// What an edit replaces, read from the source before it: the run of
    /// text and spaces it lies in and that run's place in its paragraph.
    fn plan(
        &self,
        world: &World,
        source: &Source,
        path: &str,
        range: Range<usize>,
        with: &str,
    ) -> Result<Plan, Slow> {
        let base = self.base.as_ref().ok_or(Slow::Unsettled)?;
        // The world's sources are the layout's.
        let mut count = 0;
        for p in world.source_paths() {
            count += 1;
            let same = base
                .sources
                .get(p.as_str())
                .zip(world.source(p.as_str()))
                .is_some_and(|(a, b)| same_text(a, &b));
            if !same {
                return Err(Slow::Stale);
            }
        }
        if count != base.sources.len() || !base.sources.contains_key(path) {
            return Err(Slow::Stale);
        }
        let text = source.text();
        if text[range.clone()].contains(['\n', '\r']) || with.contains(['\n', '\r']) {
            return Err(Slow::Markup);
        }
        let run = Run::at(source.root(), range.start).ok_or(Slow::Markup)?;
        if range.start < run.range.start || range.end > run.range.end {
            return Err(Slow::Markup);
        }
        // A space at either end of the run that the paragraph drops, as it
        // drops one at its end, is left out.
        let dropped = |(span, _, kind): &&(Span, EcoString, SyntaxKind)| {
            *kind == SyntaxKind::Space && !base.spans.contains_key(span)
        };
        let front = run.nodes.iter().take_while(dropped).count();
        let back = run.nodes[front..].iter().rev().take_while(dropped).count();
        let nodes = &run.nodes[front..run.nodes.len() - back];
        // Each other node of the run is the text of one paragraph, once,
        // in order and without gaps.
        let mut paragraph = None;
        for (span, _, _) in nodes {
            let &(at, count) = base.spans.get(span).ok_or(Slow::NotOneParagraph)?;
            if count != 1 || paragraph.is_some_and(|p| p != at) {
                return Err(Slow::NotOneParagraph);
            }
            paragraph = Some(at);
        }
        let index = paragraph.ok_or(Slow::NotOneParagraph)?;
        let (shown, _) = base.paragraph(index).ok_or(Slow::NotOneParagraph)?;
        let first = shown
            .sources
            .iter()
            .position(|s| Some(s.span) == nodes.first().map(|n| n.0))
            .ok_or(Slow::NotOneParagraph)?;
        let mut at = shown.sources[first].range.start;
        for (k, (span, visible, _)) in nodes.iter().enumerate() {
            let Some(source) = shown.sources.get(first + k) else {
                return Err(Slow::NotOneParagraph);
            };
            let text = &shown.shaped.paragraph.text;
            if source.span != *span
                || source.range.start != at
                || text.get(source.range.clone()) != Some(visible.as_str())
            {
                return Err(Slow::NotOneParagraph);
            }
            at = source.range.end;
        }
        if !base.editable.get(index).copied().unwrap_or(false) {
            return Err(Slow::Read);
        }
        if !base.placed.contains_key(&index) {
            return Err(Slow::Layout);
        }
        let space =
            |n: Option<&(Span, EcoString, SyntaxKind)>| n.is_some_and(|n| n.2 == SyntaxKind::Space);
        Ok(Plan {
            index,
            front,
            back,
            edges: (space(nodes.first()), space(nodes.last())),
            replaces: shown.sources[first].range.start..at,
            delta: with.len() as isize - range.len() as isize,
            run,
        })
    }

    /// Sets the planned paragraph again from the edited source.
    #[allow(clippy::too_many_arguments)]
    fn set(
        &mut self,
        before: &Source,
        source: &Source,
        reparsed: Range<usize>,
        path: &str,
        plan: Plan,
        world: &World,
        clock: &dyn Clock,
    ) -> Result<TypedPage, Slow> {
        let base = self.base.as_mut().ok_or(Slow::Unsettled)?;
        // The run is still a run, at the same place among the same nodes.
        let shifted = |at: usize| at.checked_add_signed(plan.delta).ok_or(Slow::Markup);
        let run = Run::at(source.root(), plan.run.range.start).ok_or(Slow::Markup)?;
        let same = run.range == (plan.run.range.start..shifted(plan.run.range.end)?)
            && run.parent == (plan.run.parent.start..shifted(plan.run.parent.end)?)
            && run.index == plan.run.index
            && run.siblings - run.nodes.len() == plan.run.siblings - plan.run.nodes.len()
            && run.first_kind == plan.run.first_kind
            && run.last_kind == plan.run.last_kind
            && run.before == plan.run.before
            && run.after == plan.run.after;
        if !same {
            return Err(Slow::Markup);
        }
        // The nodes around the run that the reparse numbered anew, which
        // the layout names by their old spans.
        let mut renumbered = renumbered(
            before.root(),
            source.root(),
            reparsed,
            plan.run.range.clone(),
            run.range.clone(),
        )
        .ok_or(Slow::Markup)?;
        // And the run's own nodes, which the paragraph's element may be
        // named by: those the edit left as they were, from either end, and
        // the one it changed where it changed one.
        let (old_nodes, new_nodes) = (&plan.run.nodes, &run.nodes);
        let same = |a: &(Span, EcoString, SyntaxKind), b: &(Span, EcoString, SyntaxKind)| {
            a.1 == b.1 && a.2 == b.2
        };
        let front = old_nodes
            .iter()
            .zip(new_nodes)
            .take_while(|(a, b)| same(a, b))
            .count();
        let back = old_nodes[front..]
            .iter()
            .rev()
            .zip(new_nodes[front..].iter().rev())
            .take_while(|(a, b)| same(a, b))
            .count();
        let mut pairs: Vec<(Span, Span)> = Vec::new();
        pairs.extend(
            old_nodes[..front]
                .iter()
                .zip(new_nodes)
                .map(|(a, b)| (a.0, b.0)),
        );
        pairs.extend(
            old_nodes[old_nodes.len() - back..]
                .iter()
                .zip(&new_nodes[new_nodes.len() - back..])
                .map(|(a, b)| (a.0, b.0)),
        );
        // The nodes the edit changed: merged into one node (a character
        // typed between a word and a space before its punctuation), each
        // stands where that one does; split (a space typed inside a word),
        // the first stands where the new first does, and a later one the
        // layout names has no such place: which new node names it is the
        // full compile's to say.
        let middle = &old_nodes[front..old_nodes.len() - back];
        let new_middle = &new_nodes[front..new_nodes.len() - back];
        if let [new] = new_middle {
            pairs.extend(middle.iter().map(|old| (old.0, new.0)));
        } else if new_middle.is_empty() {
            // Deleted: a node the layout names has no node to stand for it.
            if middle
                .iter()
                .any(|node| base.named.contains_key(&source_ref(node.0)))
            {
                return Err(Slow::Markup);
            }
        } else if let (Some(old), Some(new)) = (middle.first(), new_middle.first()) {
            pairs.push((old.0, new.0));
            if middle[1..]
                .iter()
                .any(|node| base.named.contains_key(&source_ref(node.0)))
            {
                return Err(Slow::Markup);
            }
        }
        renumbered.extend(pairs.into_iter().filter(|(a, b)| a != b));
        // The spaces the paragraph drops are dropped again.
        let kept = run
            .nodes
            .len()
            .checked_sub(plan.front + plan.back)
            .ok_or(Slow::Markup)?;
        let nodes = &run.nodes[plan.front..plan.front + kept];
        let spaces = |nodes: &[(Span, EcoString, SyntaxKind)]| {
            nodes.iter().all(|n| n.2 == SyntaxKind::Space)
        };
        if kept == 0
            || !spaces(&run.nodes[..plan.front])
            || !spaces(&run.nodes[plan.front + kept..])
            || nodes.first().is_some_and(|n| n.2 == SyntaxKind::Space) && plan.front > 0
            || nodes.last().is_some_and(|n| n.2 == SyntaxKind::Space) && plan.back > 0
            // A space new at an end of the run, which the paragraph may
            // drop there as it drops one at its own end.
            || nodes.first().is_some_and(|n| n.2 == SyntaxKind::Space) && !plan.edges.0
            || nodes.last().is_some_and(|n| n.2 == SyntaxKind::Space) && !plan.edges.1
        {
            return Err(Slow::Markup);
        }
        let pieces: Vec<(EcoString, Span)> = nodes
            .iter()
            .map(|(span, visible, _)| (visible.clone(), *span))
            .collect();
        let page = *base.placed.get(&plan.index).ok_or(Slow::Layout)?;
        // A node renumbered on another page would keep its old number in
        // the host's span map of that page.
        if renumbered.keys().any(|span| {
            base.named
                .get(&source_ref(*span))
                .is_some_and(|on| on.iter().any(|&p| p != page))
        }) {
            return Err(Slow::Layout);
        }
        let (old, layout) = base.paragraph(plan.index).ok_or(Slow::Layout)?;
        // The paragraph and its page with the new numbers, as the layout of
        // the edited source would name them.
        let (old, page_fragment) = if renumbered.is_empty() {
            (old.clone(), base.page(page).ok_or(Slow::Layout)?.clone())
        } else {
            let mut old = old.clone();
            renumber_paragraph(&mut old, &renumbered);
            let mut fragment = base.page(page).ok_or(Slow::Layout)?.clone();
            renumber_fragment(&mut fragment, &renumbered);
            (old, fragment)
        };
        let edited = typing::splice(
            &old,
            plan.replaces.clone(),
            &pieces,
            world.db().text_cache(),
        )
        .ok_or(Slow::Text)?;
        let shown = Shown {
            paragraph: &old,
            layout,
            slot: *base.slots.get(plan.index).ok_or(Slow::Layout)?,
            page: &page_fragment,
            flow_end: *base.flow_ends.get(page).ok_or(Slow::Layout)?,
        };
        let deadline = Deadline::after(clock, TYPING_BUDGET);
        let retyped = typing::retype(
            shown,
            &base.maths,
            &base.props,
            &base.fonts,
            world.db().layout_cache(),
            &edited,
            Some(deadline),
        )
        .ok_or(Slow::Layout)?;

        // The layout now holds the edit, for the next keystroke.
        for (span, _, _) in &plan.run.nodes {
            base.spans.remove(span);
        }
        if !renumbered.is_empty() {
            base.renumber(&renumbered, plan.index);
        }
        for (_, span) in &pieces {
            base.spans.insert(*span, (plan.index, 1));
            let on = base.named.entry(source_ref(*span)).or_default();
            if !on.contains(&page) {
                on.push(page);
            }
        }
        base.sources.insert(EcoString::from(path), source.clone());
        let optimal = retyped.layout.optimal;
        base.edited.insert(plan.index, (edited, retyped.layout));
        base.retyped.insert(page, retyped.fragment.clone());
        base.flow_ends[page] = retyped.flow_end;
        Ok(TypedPage {
            index: page,
            list: DisplayList::from_fragment(&retyped.fragment),
            fragment: retyped.fragment,
            optimal,
        })
    }
}

/// The spans that the reparse of `reparsed` (a range of `new`) gave anew
/// to the nodes of `old` around the run of text at `run_old` (`run_new` in
/// `new`), old to new: the nodes before the run paired in order, those
/// after it from the end and those around it from the outside in, each by
/// kind and length. `None` where the trees differ there otherwise.
fn renumbered(
    old: &SyntaxNode,
    new: &SyntaxNode,
    reparsed: Range<usize>,
    run_old: Range<usize>,
    run_new: Range<usize>,
) -> Option<HashMap<Span, Span>> {
    let delta = (run_new.end as isize) - (run_old.end as isize);
    let window_new = reparsed;
    let window_old = window_new.start..window_new.end.checked_add_signed(-delta)?;
    // The nodes in a window, before, around and after the run.
    type Nodes = (
        Vec<(usize, usize, SyntaxKind, Span)>,
        Vec<(SyntaxKind, Span)>,
        Vec<(usize, usize, SyntaxKind, Span)>,
    );
    fn walk(
        node: &SyntaxNode,
        at: usize,
        window: &Range<usize>,
        run: &Range<usize>,
        out: &mut Nodes,
    ) {
        let end = at + node.len();
        if end <= window.start || at >= window.end {
            return;
        }
        let inside = at >= window.start && end <= window.end;
        if inside && end <= run.start && !(at == run.start && end == run.start) {
            out.0.push((at, end - at, node.kind(), node.span()));
        } else if inside && at >= run.end && !(at == run.end && end == run.end) {
            out.2
                .push((at - run.end, end - at, node.kind(), node.span()));
        } else if inside && at <= run.start && end >= run.end {
            out.1.push((node.kind(), node.span()));
        } else if at >= run.start && end <= run.end {
            // The run's own nodes, which the fast path takes as they are.
            return;
        }
        let mut child_at = at;
        for child in node.children() {
            walk(child, child_at, window, run, out);
            child_at += child.len();
        }
    }
    let (mut a, mut b): (Nodes, Nodes) = Default::default();
    walk(old, 0, &window_old, &run_old, &mut a);
    walk(new, 0, &window_new, &run_new, &mut b);
    if a.0.len() != b.0.len() || a.1.len() != b.1.len() || a.2.len() != b.2.len() {
        return None;
    }
    let mut map = HashMap::new();
    for (x, y) in a.0.iter().zip(&b.0) {
        if (x.0, x.1, x.2) != (y.0, y.1, y.2) {
            return None;
        }
        if x.3 != y.3 {
            map.insert(x.3, y.3);
        }
    }
    for (x, y) in a.2.iter().zip(&b.2) {
        if (x.0, x.1, x.2) != (y.0, y.1, y.2) {
            return None;
        }
        if x.3 != y.3 {
            map.insert(x.3, y.3);
        }
    }
    for (x, y) in a.1.iter().zip(&b.1) {
        if x.0 != y.0 {
            return None;
        }
        if x.1 != y.1 {
            map.insert(x.1, y.1);
        }
    }
    Some(map)
}

/// `paragraph` with the spans in `renumbered` named by their new numbers.
fn renumber_paragraph(paragraph: &mut TextParagraph, renumbered: &HashMap<Span, Span>) {
    let to = |span: &mut Span| {
        if let Some(new) = renumbered.get(span) {
            *span = *new;
        }
    };
    let refs = refs(renumbered);
    to(&mut paragraph.span);
    renumber_location(&mut paragraph.location, &refs);
    for source in paragraph.sources.make_mut() {
        to(&mut source.span);
        renumber_location(&mut source.location, &refs);
    }
    if paragraph
        .objects
        .iter()
        .any(|o| renumbered.contains_key(&o.span) || refs.contains_key(&o.location.source))
    {
        for object in paragraph.objects.make_mut() {
            to(&mut object.span);
            renumber_location(&mut object.location, &refs);
        }
    }
}

/// The pages that name each source node: as a box's source, an instance's,
/// a glyph's or a shape's.
fn named<'a>(pages: impl Iterator<Item = &'a Fragment>) -> HashMap<SourceRef, Vec<usize>> {
    fn walk(fragment: &Fragment, page: usize, out: &mut HashMap<SourceRef, Vec<usize>>) {
        let mut add = |source: SourceRef| {
            let pages = out.entry(source).or_default();
            if pages.last() != Some(&page) {
                pages.push(page);
            }
        };
        add(fragment.source);
        let mut groups = Vec::new();
        for (_, item) in &fragment.items {
            match item {
                FragmentItem::Group(group) => groups.push(group),
                FragmentItem::Text(run) => {
                    let mut last = None;
                    for glyph in &run.glyphs {
                        if last != Some(glyph.source.0) {
                            last = Some(glyph.source.0);
                            add(glyph.source.0);
                        }
                    }
                    for (_, location) in &run.instances {
                        add(location.source);
                    }
                }
                FragmentItem::Shape { source, .. } => add(*source),
                FragmentItem::Object(object) => add(object.location.source),
                FragmentItem::Image(image) => add(image.location.source),
                _ => {}
            }
        }
        for group in groups {
            walk(group, page, out);
        }
    }
    let mut out = HashMap::new();
    for (page, fragment) in pages.enumerate() {
        walk(fragment, page, &mut out);
    }
    out.remove(&SourceRef::DETACHED);
    out
}

/// The renumbering of spans as the references fragments hold.
fn refs(renumbered: &HashMap<Span, Span>) -> HashMap<SourceRef, SourceRef> {
    renumbered
        .iter()
        .map(|(old, new)| (source_ref(*old), source_ref(*new)))
        .collect()
}

fn renumber_location(location: &mut Location, refs: &HashMap<SourceRef, SourceRef>) {
    if let Some(new) = refs.get(&location.source) {
        location.source = *new;
    }
}

/// `fragment` with the spans in `renumbered` named by their new numbers.
fn renumber_fragment(fragment: &mut Fragment, renumbered: &HashMap<Span, Span>) {
    fn walk(fragment: &mut Fragment, refs: &HashMap<SourceRef, SourceRef>) {
        if let Some(new) = refs.get(&fragment.source) {
            fragment.source = *new;
        }
        for (_, item) in fragment.items.make_mut() {
            match item {
                FragmentItem::Group(group) => walk(group, refs),
                FragmentItem::Text(run) => {
                    if run.glyphs.iter().any(|g| refs.contains_key(&g.source.0)) {
                        for glyph in run.glyphs.make_mut() {
                            if let Some(new) = refs.get(&glyph.source.0) {
                                glyph.source.0 = *new;
                            }
                        }
                    }
                    if run
                        .instances
                        .iter()
                        .any(|(_, l)| refs.contains_key(&l.source))
                    {
                        for (_, location) in run.instances.make_mut() {
                            renumber_location(location, refs);
                        }
                    }
                }
                FragmentItem::Shape { source, .. } => {
                    if let Some(new) = refs.get(source) {
                        *source = *new;
                    }
                }
                FragmentItem::Object(object) => renumber_location(&mut object.location, refs),
                FragmentItem::Image(image) => renumber_location(&mut image.location, refs),
                _ => {}
            }
        }
    }
    walk(fragment, &refs(renumbered));
}

/// Whether two sources have the same text: at once where they share it.
fn same_text(a: &Source, b: &Source) -> bool {
    let (a, b) = (a.text(), b.text());
    std::ptr::eq(a, b) || a == b
}

impl std::fmt::Debug for Typist {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Typist")
            .field("target", &self.target)
            .field("variant", &self.variant)
            .field("settled", &self.base.is_some())
            .finish()
    }
}

/// An edit the fast path can make, read from the source before it.
struct Plan {
    /// The paragraph, as an index into the build's text.
    index: usize,
    /// The run of text and spaces the edit lies in.
    run: Run,
    /// How many spaces at its start and at its end the paragraph drops.
    front: usize,
    back: usize,
    /// Whether the run's first and last nodes that the paragraph shows are
    /// spaces.
    edges: (bool, bool),
    /// The bytes of the paragraph's text that the run is.
    replaces: Range<usize>,
    /// How much longer the source gets.
    delta: isize,
}

/// A run of text and spaces of markup: the most of them side by side
/// around a place in a source.
#[derive(Debug, Clone, Eq, PartialEq)]
struct Run {
    /// Each node's span and the text the paragraph shows for it: a text
    /// node's text, or one space.
    nodes: Vec<(Span, EcoString, SyntaxKind)>,
    /// The bytes of the source it covers.
    range: Range<usize>,
    /// The bytes of its markup.
    parent: Range<usize>,
    /// Where it starts among the markup's children.
    index: usize,
    /// How many children the markup has.
    siblings: usize,
    /// The kinds of its first and last nodes.
    first_kind: SyntaxKind,
    last_kind: SyntaxKind,
    /// The kinds of the nodes before and after it, if any.
    before: Option<SyntaxKind>,
    after: Option<SyntaxKind>,
}

impl Run {
    /// The run at `at`: in a node of text or a space, or beside one.
    fn at(root: &SyntaxNode, at: usize) -> Option<Self> {
        let linked = LinkedNode::new(root);
        let leaf = [Side::After, Side::Before]
            .into_iter()
            .filter_map(|side| linked.leaf_at(at, side))
            .find(|leaf| {
                matches!(leaf.kind(), SyntaxKind::Text | SyntaxKind::Space)
                    && leaf.parent_kind() == Some(SyntaxKind::Markup)
            })?;
        let parent = leaf.parent()?;
        let children: Vec<LinkedNode<'_>> = parent.children().collect();
        let in_run = |n: &LinkedNode<'_>| matches!(n.kind(), SyntaxKind::Text | SyntaxKind::Space);
        let mut lo = leaf.index();
        while lo > 0 && in_run(&children[lo - 1]) {
            lo -= 1;
        }
        let mut hi = leaf.index() + 1;
        while hi < children.len() && in_run(&children[hi]) {
            hi += 1;
        }
        let nodes: Vec<(Span, EcoString, SyntaxKind)> = children[lo..hi]
            .iter()
            .map(|n| {
                let text = match n.kind() {
                    SyntaxKind::Space => EcoString::from(" "),
                    _ => n.get().leaf_text().clone(),
                };
                (n.span(), text, n.kind())
            })
            .collect();
        if !children[lo..hi]
            .iter()
            .any(|n| n.kind() == SyntaxKind::Text)
        {
            return None;
        }
        Some(Self {
            nodes,
            range: children[lo].offset()..children[hi - 1].range().end,
            parent: parent.range(),
            index: lo,
            siblings: children.len(),
            first_kind: children[lo].kind(),
            last_kind: children[hi - 1].kind(),
            before: lo.checked_sub(1).map(|i| children[i].kind()),
            after: children.get(hi).map(|n| n.kind()),
        })
    }
}
