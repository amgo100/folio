//! The Resolve stage (SPEC §2.1, §4.5): counters, the markers of numbered
//! elements and list items, labels and cross-references.
//!
//! [`resolve_tree`] walks the document tree beside the sequenced styled
//! tree, pairing the two by location ([`crate::locate`]), so that only the
//! elements a build shows are counted, and only their labels can be
//! referred to. Its result, [`Resolution`], keys everything by location:
//!
//! - **Counters**: an element whose schema declares a counter steps it
//!   once per instance. The counter is named after the element
//!   (`figure`, `exam.question`), except display equations', which is
//!   `equation`. Headings count by level: a heading of level 2 steps the
//!   second value and clears those below, so its values are `[2, 1]` in
//!   *Section 2.1*. A counter declared `within` an element restarts at each
//!   of that element's instances and takes their values before its own
//!   (`[2, 1]` for the first figure after the second chapter), and
//!   `counter-reset` restarts the counters it names at each element it
//!   applies to. A counter `scoped` to elements opens a new level inside
//!   each of their instances and gets its value back on leaving it, so
//!   `exam.part` scoped to `exam.question` and `exam.part` numbers parts
//!   *(a)*, *(i)*, *(ii)*, *(b)*. The items of an `enum` are counted within
//!   it in the same way, from 1 or from the `number` an item gives.
//!   `counter-reset` names a component's counter qualified or not; an
//!   unqualified name resolves through the lockfile's bindings.
//! - **Numbers**: the values formatted by the element's `numbering` pattern
//!   ([`Pattern`]), or none where it is `none`. A display equation is
//!   numbered once, or, when lines of it have labels, on each labelled
//!   line.
//! - **Markers**: the text set before an element's content: its number
//!   (`2.1 `), a word and its number before a figure's caption
//!   (`Figure 3: `), or the string of `marker`. The text stage sets it in
//!   the element's first paragraph, or in its caption.
//! - **References**: each `@label` as the text it shows, by its target's
//!   `ref-format`: the target's reference word in the reference's language
//!   ([`crate::locale`]) and its number in the pattern it was numbered
//!   with (an item's own, or its enum's), trimmed of the pattern's text
//!   before and after (`Figure 3`, `Section 2.1`, `b` for an item `(b)`).
//!   An element without `numbering`, or whose pattern has no counting
//!   symbol, still counts, and a reference to it shows the values as `1.1`
//!   would. A reference to a label that no shown element has, or to
//!   an element without a counter, is a warning, and shows [`UNRESOLVED`].
//!
//! - **Footnotes** (SPEC §7.8): a footnote counts with the counter
//!   `footnote`, and its number is its marker, at its anchor and before its
//!   note. `counter-reset: footnote` restarts it at the elements it applies
//!   to, so `heading[level=1] { counter-reset: footnote; }` numbers the
//!   footnotes of each section from 1; on `page`, it restarts on every
//!   page, which only layout knows: the page-number fixpoint measures each
//!   footnote's page like a page-number reference's target
//!   ([`Resolution::set_pages`]), so per-page numbers are in the layout
//!   part of the flow state (SPEC §2.3).
//! - **Page-number references**: a reference with the page form shows the
//!   page its target is on (`page 4`), which only layout knows. Resolve
//!   gives each the page numbers of the pass before
//!   ([`Resolution::set_pages`]), in the bounded fixpoint of
//!   [`page_refs`]. In a deck ([`resolve_deck`]) a page has no meaning: a
//!   page-number reference shows its target's slide (`slide 3`), or, for
//!   a target on no slide, what the normal form shows, with a warning
//!   (D-1447-1). Neither waits for layout.
//!
//! - **Measured content** (SPEC §6.3): the content that a `hidden` or
//!   `space` block measures, which Select keeps out of the tree, is
//!   resolved where the block stands, as where it is shown, so that its
//!   markers and references have their text when layout measures it. The
//!   rest of the build does not count it, its labels are seen only by
//!   references in measured content, and it reports nothing. Page-number
//!   references in it to targets in it show [`UNRESOLVED`], as those
//!   targets are on no page.
//!
//! Counters are resolved per build, on the variant's own tree, except the
//! shared counters of a numbering group (SPEC §6.1), whose values come from
//! the group's common tree ([`crate::variants::common`]), counted by the
//! same walk without reporting anything ([`count_common`]).

mod numbering;
pub mod page_refs;
pub mod query;
mod reference;

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    CounterDecl, ElementKind, Location, Name, QualifiedName, Registered, Value as StyleValue,
    Within,
};
use folio_math::NumberFormat;
use folio_syntax::Span;
use folio_text::Lang;

pub use self::numbering::{PagePattern, Pattern};
pub use self::page_refs::{PageNumbers, PageRef};
pub use self::query::{Entry, Query, QueryResult, TitlePiece, pieces_text};

use crate::component::Reason;
use crate::db::{Build, Db, component_host};
use crate::diag::{self, Diagnostic};
use crate::eval::{Content, Element, Node, Value};
use crate::locale;
use crate::locate::StyledChildren;
use crate::model::collected;
use crate::model::listed::{self, LIST_VALUE};
use crate::model::{document, schema};
use crate::style::{
    Child, ComputedStyle, Languages, NodeName, PropId, Properties, Styled, StyledNode, TextPlace,
    content_elements, is_shown, languages, styled_children,
};
use crate::variants::collect::{Link, Numbered};
use crate::variants::common::CommonNumber;
use crate::variants::select::{Measure, Space, WithheldTitle};

/// The no-break space between a word and its number, and after a marker,
/// so that neither is left alone at the end of a line.
pub const NBSP: char = '\u{a0}';

/// What a reference or a marker shows where it cannot resolve: the mark
/// that tells a reader something is missing, as LaTeX shows it.
pub const UNRESOLVED: &str = "??";

/// What can be numbered and referred to: an element instance, or a line of
/// a display equation.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct Target {
    /// The element instance.
    pub location: Location,
    /// The line of an equation, counted from 0; `None` for the element.
    pub line: Option<u32>,
}

impl Target {
    /// The element instance itself.
    pub fn element(location: Location) -> Self {
        Self {
            location,
            line: None,
        }
    }
}

/// A numbered element instance or equation line.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Number {
    /// What is numbered.
    pub target: Target,
    /// The counter that numbers it: `heading`, `figure`, `equation`,
    /// `enum-item`, `exam.question`.
    pub counter: EcoString,
    /// The counter's values for it: one for a flat counter, one per level
    /// for a heading, and the values of the instance it is counted within
    /// before its own.
    pub values: EcoVec<u64>,
    /// The values formatted by the element's `numbering` pattern, or `None`
    /// where `numbering` is `none`.
    pub number: Option<EcoString>,
    /// The element it is counted within by `counters-within`.
    pub chapter: Option<Chapter>,
}

/// The element that a number is counted within by `counters-within`, such as
/// the heading of its chapter (SPEC §4.5).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Chapter {
    /// The element instance.
    pub location: Location,
    /// How many of the number's values, from the first, are the element's.
    pub levels: usize,
    /// The element's number as a reference shows it, which the number shows
    /// for those values: `2` in *Figure 2.1*, `B` in *Figure B.1*.
    pub text: EcoString,
}

/// Text that the text stage sets before an element's content (SPEC §4.5).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Marker {
    /// The element instance.
    pub location: Location,
    /// The text, with the space after it.
    pub text: EcoString,
    /// The part it goes before (`caption`), or `None` for the element's
    /// first paragraph.
    pub part: Option<Name>,
}

/// A label and what it names.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Labelled {
    /// The label, without angle brackets.
    pub label: EcoString,
    /// What it names.
    pub target: Target,
    /// The element, or the equation whose line it names; for a written
    /// section, the heading it starts with, which the label names (SPEC
    /// §4.2).
    pub element: QualifiedName,
    /// Where the label's element (or line) was made: for a written
    /// section, the section, which holds the label.
    pub span: Span,
    /// Whether the variant replaces the element's content, showing it as
    /// `hidden`, `space` or a placeholder (SPEC §6.3): a reference
    /// to it shows its text, but the label's name reaches no output, so
    /// the element has no named destination and the reference no link
    /// (§6.4, D-606-1).
    pub replaced: bool,
}

/// A cross-reference, resolved.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Reference {
    /// The `ref` element instance.
    pub location: Location,
    /// The label it names.
    pub label: EcoString,
    /// What the label names, or `None` when no element the build shows has
    /// it.
    pub target: Option<Target>,
    /// The text it shows: `Figure 3`, `page 4`, or [`UNRESOLVED`].
    pub text: EcoString,
    /// For a page-number reference, the word before its page number: the
    /// reference word for a page in the reference's language, or its
    /// supplement; empty for the number alone. `None` for a reference to
    /// a number.
    pub page: Option<EcoString>,
    /// Where the reference was made.
    pub span: Span,
}

/// What the Resolve stage found in a build: numbers, markers, labels and
/// references, each keyed by location and listed in document order.
///
/// Later stages read it beside the step-styled tree: the text stage sets
/// markers and reference text, and page-number references (#45),
/// footnotes (#46), figures (#47) and PDF links (#48) build on it.
#[derive(Debug, Clone, Default)]
pub struct Resolution {
    /// The numbered instances and equation lines.
    pub numbers: EcoVec<Number>,
    /// The markers.
    pub markers: EcoVec<Marker>,
    /// The labels of the elements the build shows, each once: the first
    /// element that has it.
    pub labels: EcoVec<Labelled>,
    /// The references.
    pub references: EcoVec<Reference>,
    /// The page numbers the page-number references show
    /// ([`Resolution::set_pages`]): of the pass before, for the targets of
    /// the references in the order they are first referred to, then, when
    /// footnotes are numbered per page, the footnotes. Empty when the build
    /// has neither.
    pub pages: PageNumbers,
    /// The footnotes, in document order; where content is collected (SPEC
    /// §6.2), in the order they are printed in.
    pub footnotes: EcoVec<Footnote>,
    /// Whether footnotes are numbered from 1 on every page: `page {
    /// counter-reset: footnote; }`.
    pub footnotes_per_page: bool,
    /// Whether a footnote is anchored in a float, whose note goes to the
    /// page the float is placed on, or in content that is collected:
    /// footnotes are then numbered in the order of their pages (SPEC §7.8,
    /// D-80-8).
    pub footnotes_in_floats: bool,
    /// The queries: totals, outlines and figure lists (SPEC §4.5), in
    /// document order.
    pub queries: EcoVec<Query>,
    /// The footnotes left out (SPEC §7.8, D-350-1): empty as written, or in
    /// a reference's supplement; and the other notes and floats in a
    /// supplement (D-495-1). They have no number, marker or note.
    pub left_out: EcoVec<Location>,
    /// The text of each instance of a component's inline reference-text
    /// element (SPEC §3.2, D-1586-1), such as a citation, in document
    /// order.
    pub reference_texts: EcoVec<(Location, EcoString)>,
    /// The entries of each instance of a component's block reference-text
    /// element, such as a bibliography, in document order.
    pub reference_lists: EcoVec<(Location, EcoVec<EcoString>)>,
    /// The inline and the block reference-text elements of the components
    /// in use, each sorted: their instances show what the lists above
    /// give them, or `??` and no entries.
    reference_elements: (EcoVec<QualifiedName>, EcoVec<QualifiedName>),
    /// The references whose supplements hold references, whose text is
    /// written again as those change ([`Resolution::set_pages`], #495).
    nested: EcoVec<Nested>,
    /// What entries of lists show that a layout pass may change, whose text
    /// is written again with the pages ([`Resolution::set_pages`]).
    paged_values: EcoVec<PagedValue>,
    /// The quotation marks of the build's texts, where text is written again
    /// with the pages.
    languages: Option<Arc<Languages>>,
    index: Index,
}

/// A reference whose supplement holds references.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
struct Nested {
    /// Its index in [`Resolution::references`].
    index: usize,
    /// The supplement as written, and the number format it is written in.
    content: Content,
    format: NumberFormat,
    /// The supplement's text as the reference's text shows it now.
    text: EcoString,
}

/// A footnote, as its numbers per page are set ([`Resolution::set_pages`]).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Footnote {
    /// The `footnote` element instance.
    pub location: Location,
    /// Its value of the counter `footnote` in document order, which
    /// `counter-reset` on elements restarts.
    pub value: u64,
    /// The pattern of its `numbering`, if it has one.
    pub pattern: Option<Pattern>,
    /// Whether its marker is its number, rather than a string or none.
    pub numbered_marker: bool,
    /// Where it was made.
    pub span: Span,
}

/// Lookups into a [`Resolution`] by location, made once.
#[derive(Debug, Clone, Default)]
struct Index {
    numbers: crate::hash::FastMap<Target, usize>,
    /// The first number of each location, for an equation numbered by line.
    first: HashMap<Location, usize>,
    markers: HashMap<Location, usize>,
    labels: HashMap<EcoString, usize>,
    references: HashMap<Location, usize>,
    queries: HashMap<Location, usize>,
    left_out: HashSet<Location>,
    reference_texts: HashMap<Location, usize>,
    reference_lists: HashMap<Location, usize>,
}

impl PartialEq for Resolution {
    fn eq(&self, other: &Self) -> bool {
        // The index is made from the lists.
        self.numbers == other.numbers
            && self.markers == other.markers
            && self.labels == other.labels
            && self.references == other.references
            && self.pages == other.pages
            && self.footnotes == other.footnotes
            && self.footnotes_per_page == other.footnotes_per_page
            && self.footnotes_in_floats == other.footnotes_in_floats
            && self.queries == other.queries
            && self.left_out == other.left_out
            && self.reference_texts == other.reference_texts
            && self.reference_lists == other.reference_lists
            && self.reference_elements == other.reference_elements
            && self.nested == other.nested
            && self.paged_values == other.paged_values
            && self.languages == other.languages
    }
}

impl Eq for Resolution {}

impl Hash for Resolution {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.numbers.hash(state);
        self.markers.hash(state);
        self.labels.hash(state);
        self.references.hash(state);
        self.pages.hash(state);
        self.footnotes.hash(state);
        self.footnotes_per_page.hash(state);
        self.footnotes_in_floats.hash(state);
        self.queries.hash(state);
        self.left_out.hash(state);
        self.reference_texts.hash(state);
        self.reference_lists.hash(state);
        self.reference_elements.hash(state);
        self.nested.hash(state);
        self.paged_values.hash(state);
        self.languages.hash(state);
    }
}

/// An element of an entry of a list (D-1328-1) whose text pages change.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
struct PagedValue {
    /// Its query, by its place in [`Resolution::queries`].
    query: usize,
    source: PagedSource,
}

#[derive(Debug, Clone, Eq, PartialEq, Hash)]
enum PagedSource {
    /// The number of a footnote, which its page may give.
    Counter(Location),
    /// Content of a field of an element that holds references, whose text
    /// may give a page.
    Content(Content, NumberFormat, Location, EcoString),
}

/// The quotation marks at a place, of the languages a resolution keeps.
fn written_quotes(languages: &Option<Arc<Languages>>, at: &TextPlace<'_>) -> folio_text::Quotes {
    match languages {
        Some(languages) => languages.quotes(at),
        None => Lang::english().quotes(),
    }
}

/// Text as the pieces of a value; none for empty text.
fn text_pieces(text: EcoString) -> EcoVec<TitlePiece> {
    (!text.is_empty())
        .then_some(TitlePiece::Text(text))
        .into_iter()
        .collect()
}

impl Number {
    /// The pattern the number is formatted with, for its element's own: with
    /// the number of its chapter in it. `None` where the values show as
    /// `1.1` would show them.
    fn within(&self, own: Option<&Pattern>) -> Option<Pattern> {
        match &self.chapter {
            None => own.cloned(),
            Some(chapter) => Some(within_chapter(own, chapter.levels, &chapter.text)),
        }
    }

    /// The number as a template's `counter()` shows it: formatted, or its
    /// values as `1.1` would show them where its element has no
    /// `numbering`.
    pub fn shown(&self) -> EcoString {
        match &self.number {
            Some(text) => text.clone(),
            None => shown(self.within(None).as_ref(), &self.values),
        }
    }
}

/// The text of a reference or citation in a title, which Resolve gave it.
fn shown_text(resolution: &Resolution, element: &Element) -> Option<EcoString> {
    if let Some(text) = resolution.reference_text(element) {
        return Some(text.into());
    }
    is_builtin(&element.name, "ref").then(|| {
        resolution
            .reference(element.location)
            .map_or(UNRESOLVED.into(), |r| r.text.clone())
    })
}

impl Resolution {
    /// Whether a footnote is left out (SPEC §7.8, D-350-1).
    pub fn is_left_out(&self, location: Location) -> bool {
        self.index.left_out.contains(&location)
    }

    /// The number of an element instance or equation line. An equation
    /// numbered by line answers for itself with its first numbered line.
    pub fn number(&self, target: Target) -> Option<&Number> {
        let i = self.index.numbers.get(&target).copied().or_else(|| {
            if target.line.is_some() {
                return None;
            }
            self.index.first.get(&target.location).copied()
        })?;
        Some(&self.numbers[i])
    }

    /// The marker of an element instance.
    pub fn marker(&self, location: Location) -> Option<&Marker> {
        Some(&self.markers[*self.index.markers.get(&location)?])
    }

    /// What a label names.
    pub fn label(&self, label: &str) -> Option<&Labelled> {
        Some(&self.labels[*self.index.labels.get(label)?])
    }

    /// The result of a query element instance: a total, an outline or a
    /// figure list.
    pub fn query(&self, location: Location) -> Option<&Query> {
        Some(&self.queries[*self.index.queries.get(&location)?])
    }

    /// The text an instance of a component's inline reference-text
    /// element shows (SPEC §3.2, D-1586-1), such as a citation's `[1]`:
    /// what the component set, or [`UNRESOLVED`]. `None` for an element of
    /// another kind.
    pub fn reference_text(&self, element: &Element) -> Option<&str> {
        if !self.reference_elements.0.contains(&element.name) {
            return None;
        }
        Some(
            self.index
                .reference_texts
                .get(&element.location)
                .map_or(UNRESOLVED, |&i| self.reference_texts[i].1.as_str()),
        )
    }

    /// The entries an instance of a component's block reference-text
    /// element shows, a paragraph each, such as a bibliography's: what the
    /// component set, or none. `None` for an element of another kind.
    pub fn reference_list(&self, element: &Element) -> Option<&[EcoString]> {
        if !self.reference_elements.1.contains(&element.name) {
            return None;
        }
        Some(
            self.index
                .reference_lists
                .get(&element.location)
                .map_or(&[][..], |&i| self.reference_lists[i].1.as_slice()),
        )
    }

    /// The reference that a `ref` element instance is.
    pub fn reference(&self, location: Location) -> Option<&Reference> {
        Some(&self.references[*self.index.references.get(&location)?])
    }

    /// Whether footnotes are numbered by the pages a layout pass found them
    /// on: per page, or in the order of their pages where a float may move
    /// a note (D-80-8).
    pub fn footnotes_by_page(&self) -> bool {
        self.footnotes_per_page || self.footnotes_in_floats
    }

    /// What layout must find the pages of: the targets of the page-number
    /// references, each once, in the order they are first referred to,
    /// then, when footnotes are numbered per page, the footnotes, then the
    /// instances that outlines and figure lists list.
    pub fn page_targets(&self) -> Vec<Location> {
        let mut seen = HashSet::new();
        let footnotes = self
            .footnotes
            .iter()
            .filter(|_| self.footnotes_by_page())
            .map(|f| f.location);
        let entries = self.queries.iter().flat_map(|q| match &q.result {
            QueryResult::List(entries) => entries.iter().map(|e| e.target).collect(),
            QueryResult::Total(_) | QueryResult::Value(_) => Vec::new(),
        });
        self.references
            .iter()
            .filter(|r| r.page.is_some())
            .filter_map(|r| r.target)
            .map(|t| t.location)
            .chain(footnotes)
            .chain(entries)
            .filter(|l| seen.insert(*l))
            .collect()
    }

    /// Sets the page-number references with the page numbers of a pass
    /// ([`page_refs`]): each shows its word and the number of its target's page, or
    /// [`UNRESOLVED`] where the pass did not find its target on a page with
    /// one.
    /// When footnotes are numbered per page, each is numbered among the
    /// footnotes of its page, as the pass found them; before any pass
    /// knows a page, in document order.
    pub fn set_pages(&mut self, numbers: &PageNumbers) {
        let numbers = numbers.for_targets(self.page_targets());
        if self.footnotes_by_page() {
            self.number_footnotes(&numbers);
        }
        for r in self.references.make_mut() {
            let (Some(word), Some(target)) = (&r.page, r.target) else {
                continue;
            };
            let page = match numbers.page(target.location) {
                Some(page) if !page.label.is_empty() => page.label.clone(),
                _ => UNRESOLVED.into(),
            };
            r.text = if word.is_empty() {
                page
            } else {
                eco_format!("{word}{NBSP}{page}")
            };
        }
        self.rewrite_supplements();
        for q in self.queries.make_mut() {
            let QueryResult::List(entries) = &mut q.result else {
                continue;
            };
            for entry in entries.make_mut() {
                entry.page = match numbers.page(entry.target) {
                    Some(page) => page.label.clone(),
                    None => UNRESOLVED.into(),
                };
            }
        }
        for value in std::mem::take(&mut self.paged_values) {
            let pieces = match &value.source {
                PagedSource::Counter(target) => {
                    text_pieces(self.counter_text(*target).unwrap_or_default())
                }
                PagedSource::Content(content, number, location, field) => {
                    let shown = |element: &Element| shown_text(self, element);
                    let reader = query::TitleReader {
                        shown: &shown,
                        number: *number,
                        quotes: &|at| written_quotes(&self.languages, at),
                    };
                    query::read(content.nodes(), &TextPlace::new(*location, field), &reader)
                        .pieces
                        .into_iter()
                        .collect()
                }
            };
            self.queries.make_mut()[value.query].result = QueryResult::Value(pieces);
            self.paged_values.push(value);
        }
        self.pages = numbers;
    }

    /// The number of an element instance as a template's `counter()` shows
    /// it; `None` for one without a counter.
    pub fn counter_text(&self, location: Location) -> Option<EcoString> {
        self.number(Target::element(location)).map(Number::shown)
    }

    /// Writes the supplements that hold references again, from the last to
    /// the first, as the text of those references changed (#495): a
    /// page-number reference in a supplement shows its page once a pass
    /// has measured it. A supplement is the start of its reference's text,
    /// and of its word before a page.
    fn rewrite_supplements(&mut self) {
        if self.nested.is_empty() {
            return;
        }
        let mut texts: HashMap<Location, EcoString> = self
            .references
            .iter()
            .map(|r| (r.location, r.text.clone()))
            .collect();
        let mut nested = std::mem::take(&mut self.nested);
        for n in nested.make_mut().iter_mut().rev() {
            let at = self.references[n.index].location;
            let quotes = |at: &TextPlace<'_>| written_quotes(&self.languages, at);
            let (text, _) = supplement_text(&n.content, at, n.format, &texts, self, &quotes);
            if text == n.text {
                continue;
            }
            let reference = &mut self.references.make_mut()[n.index];
            if let Some(word) = &mut reference.page {
                *word = text.clone();
            }
            // The number after the supplement, joined by a no-break space
            // where there is one.
            let rest = reference
                .text
                .strip_prefix(n.text.as_str())
                .map(|rest| rest.strip_prefix(NBSP).unwrap_or(rest));
            if let Some(rest) = rest
                && reference.target.is_some()
            {
                reference.text = if text.is_empty() {
                    rest.into()
                } else if rest.is_empty() {
                    text.clone()
                } else {
                    eco_format!("{text}{NBSP}{rest}")
                };
            }
            texts.insert(reference.location, reference.text.clone());
            n.text = text;
        }
        self.nested = nested;
    }

    /// Puts the footnotes in the order that `root`, the tree the variant
    /// prints, holds them in, with the values they have in it, and says
    /// whether that changed it.
    fn print_order(&mut self, root: &Element) -> bool {
        /// Where each footnote is printed, and whether in a collection.
        fn walk(element: &Element, moved: bool, places: &mut HashMap<Location, (usize, bool)>) {
            if is_builtin(&element.name, "footnote") {
                let n = places.len();
                places.entry(element.location).or_insert((n, moved));
            }
            let moved = moved
                || is_builtin(&element.name, collected::ENTRY)
                || collected::row(element).is_some();
            for (_, value) in element.fields.iter() {
                if let Value::Content(content) = value {
                    for child in content_elements(content) {
                        walk(child, moved, places);
                    }
                }
            }
        }
        let mut places = HashMap::new();
        walk(root, false, &mut places);
        // One that a space measures stays after the one before it.
        let mut last = (0, false);
        // The stretch between two restarts of the counter each is in.
        let mut stretch = 0;
        let mut order = Vec::with_capacity(self.footnotes.len());
        for (i, footnote) in self.footnotes.iter().enumerate() {
            last = places.get(&footnote.location).copied().unwrap_or(last);
            stretch += usize::from(i > 0 && footnote.value == 1);
            order.push((last.0, i, last.1, stretch));
        }
        if order.is_sorted() {
            return false;
        }
        order.sort_unstable();
        let old = std::mem::take(&mut self.footnotes);
        // The counter goes on through a collection, and restarts at the
        // first footnote after each element that restarts it that is
        // printed where it is written.
        let (mut value, mut current) = (0, 0);
        self.footnotes = order
            .iter()
            .map(|&(_, i, moved, stretch)| {
                let restarts = !moved && stretch != current;
                if !moved {
                    current = stretch;
                }
                value = if restarts { 1 } else { value + 1 };
                Footnote {
                    value,
                    ..old[i].clone()
                }
            })
            .collect();
        true
    }

    /// Numbers the footnotes by their pages: in the order of their pages,
    /// in document order within a page, so that a note a float moved is
    /// numbered where it is set (D-80-8); and from 1 on each page where
    /// footnotes are numbered per page. A footnote whose counter an element
    /// restarted is numbered 1. Footnotes on no known page count on from
    /// the one before, so before any page is known they keep their
    /// numbers in document order.
    fn number_footnotes(&mut self, numbers: &PageNumbers) {
        // The references to each footnote, found once.
        let mut refs: HashMap<Location, Vec<usize>> = HashMap::new();
        for (i, r) in self.references.iter().enumerate() {
            if r.page.is_none()
                && let Some(target) = r.target
            {
                refs.entry(target.location).or_default().push(i);
            }
        }
        // Each footnote's page, or the last page known before it.
        let mut known = None;
        let mut order: Vec<(Option<u32>, usize)> = (0..self.footnotes.len())
            .map(|i| {
                let page = numbers
                    .page(self.footnotes[i].location)
                    .map(|page| page.place)
                    .or(known);
                known = page;
                (page, i)
            })
            .collect();
        if self.footnotes_in_floats {
            order.sort_by_key(|&(page, i)| (page, i));
        }
        let mut previous: Option<(Option<u32>, u64)> = None;
        for (page, i) in order {
            let footnote = &self.footnotes[i];
            // An element restarted its counter at a footnote after the
            // first whose value in document order is 1.
            let restarted = i > 0 && footnote.value == 1;
            let value = match previous {
                Some((before, n)) if (before == page || !self.footnotes_per_page) && !restarted => {
                    n + 1
                }
                _ => 1,
            };
            previous = Some((page, value));
            let target = Target::element(footnote.location);
            let number = footnote.pattern.as_ref().map(|p| p.format(&[value]));
            let numbered = footnote.numbered_marker;
            if let Some(&n) = self.index.numbers.get(&target) {
                let entry = &mut self.numbers.make_mut()[n];
                // A reference to the footnote shows its number as the
                // footnote does: the number, after its supplement if any.
                let shown = |values: &[u64]| shown(footnote.pattern.as_ref(), values);
                let (old, new) = (shown(&entry.values), shown(&[value]));
                entry.values = EcoVec::from([value]);
                entry.number = number.clone();
                // A footnote has no reference word, so its references
                // end with the number.
                if old != new
                    && let Some(indices) = refs.get(&footnote.location)
                {
                    let references = self.references.make_mut();
                    for &r in indices {
                        let r = &mut references[r];
                        if let Some(prefix) = r.text.strip_suffix(old.as_str()) {
                            r.text = eco_format!("{prefix}{new}");
                        }
                    }
                }
            }
            if numbered
                && let Some(number) = number
                && let Some(&m) = self.index.markers.get(&footnote.location)
            {
                self.markers.make_mut()[m].text = eco_format!("{number}{NBSP}");
            }
        }
    }

    /// Whether this resolution numbers, marks and resolves every instance
    /// that `other` does: what the live runtime's world scoped to a slide
    /// checks of the deck's resolution against that of the slide's own
    /// content, which a region at new values may add to (SPEC §10.6).
    pub fn covers(&self, other: &Resolution) -> bool {
        other
            .numbers
            .iter()
            .all(|n| self.index.numbers.contains_key(&n.target))
            && other
                .markers
                .iter()
                .all(|m| self.index.markers.contains_key(&m.location))
            && other
                .references
                .iter()
                .all(|r| self.index.references.contains_key(&r.location))
            && other
                .queries
                .iter()
                .all(|q| self.index.queries.contains_key(&q.location))
            && other
                .reference_texts
                .iter()
                .all(|(at, _)| self.index.reference_texts.contains_key(at))
            && other
                .footnotes
                .iter()
                .all(|f| self.footnotes.iter().any(|g| g.location == f.location))
    }

    fn reindex(&mut self) {
        let mut index = Index::default();
        for (i, n) in self.numbers.iter().enumerate() {
            index.numbers.entry(n.target).or_insert(i);
            index.first.entry(n.target.location).or_insert(i);
        }
        for (i, m) in self.markers.iter().enumerate() {
            index.markers.entry(m.location).or_insert(i);
        }
        for (i, l) in self.labels.iter().enumerate() {
            index.labels.entry(l.label.clone()).or_insert(i);
        }
        for (i, r) in self.references.iter().enumerate() {
            index.references.entry(r.location).or_insert(i);
        }
        for (i, q) in self.queries.iter().enumerate() {
            index.queries.entry(q.location).or_insert(i);
        }
        index.left_out = self.left_out.iter().copied().collect();
        for (i, (at, _)) in self.reference_texts.iter().enumerate() {
            index.reference_texts.entry(*at).or_insert(i);
        }
        for (i, (at, _)) in self.reference_lists.iter().enumerate() {
            index.reference_lists.entry(*at).or_insert(i);
        }
        self.index = index;
    }
}

/// Resolves the counters, markers, labels and references of a build's
/// styled tree, which a stage before may have dropped nodes from: an
/// element without a node is not counted, and its label names nothing.
/// Reports references that do not resolve.
pub fn resolve_tree(db: &dyn Db, build: Build<'_>, styled: &Styled) -> Resolution {
    resolve_with(db, build, styled, None)
}

/// Resolves a deck's tree as [`resolve_tree`] does, except its page-number
/// references (D-1447-1): a deck has slides, not pages, so a reference to
/// a target on a slide shows the slide's number after the word `slide` in
/// its language (*slide 3*, *slajd 3*), or after its supplement; and a
/// reference to a target on no slide, such as a formula sheet among the
/// handout notes, shows what the reference's normal form shows (*Equation
/// (1)*), with a warning that front ends show only with every layout
/// diagnostic ([`PAGE_REF_OFF_SLIDES`]). Neither is a page reference that
/// waits for layout. `slides` are the deck's, and `sequenced` its
/// sequenced tree, whose slides' blocks hold the elements on them.
pub fn resolve_deck(
    db: &dyn Db,
    build: Build<'_>,
    styled: &Styled,
    sequenced: &StyledNode,
    slides: &crate::pipeline::slides::Slides,
) -> Resolution {
    resolve_with(db, build, styled, Some(slide_numbers(sequenced, slides)))
}

/// The code of the warning at a page-number reference in a deck to a
/// target on no slide, which shows the reference's normal form instead
/// (D-1447-1). Front ends show it only with every layout diagnostic, as
/// `folio check --layout` asks ([`crate::layout::DETAIL_CODES`]).
pub const PAGE_REF_OFF_SLIDES: &str = "page-ref-off-slides";

/// The slide, counted from 1, of each element instance in the sequenced
/// tree of a deck that stands on a slide: the `#slide` element or the
/// element that starts it, and every element inside its blocks.
fn slide_numbers(
    sequenced: &StyledNode,
    slides: &crate::pipeline::slides::Slides,
) -> HashMap<Location, u32> {
    let mut starts: HashMap<Location, u32> = HashMap::new();
    for (i, slide) in slides.slides.iter().enumerate() {
        let n = u32::try_from(i + 1).unwrap_or(u32::MAX);
        starts.entry(slide.start).or_insert(n);
        for block in &slide.blocks {
            starts.entry(*block).or_insert(n);
        }
    }
    fn walk(
        node: &StyledNode,
        slide: Option<u32>,
        starts: &HashMap<Location, u32>,
        out: &mut HashMap<Location, u32>,
    ) {
        let slide = starts.get(&node.location).copied().or(slide);
        if let Some(n) = slide {
            out.entry(node.location).or_insert(n);
        }
        for child in &node.children {
            walk(child, slide, starts, out);
        }
    }
    let mut out = HashMap::new();
    walk(sequenced, None, &starts, &mut out);
    out
}

fn resolve_with(
    db: &dyn Db,
    build: Build<'_>,
    styled: &Styled,
    slide_numbers: Option<HashMap<Location, u32>>,
) -> Resolution {
    let Some(root) = crate::pipeline::counted_root(db, build) else {
        return Resolution::default();
    };
    let mut walk = Walk::new(db, build, &styled.properties);
    walk.slide_numbers = slide_numbers;
    walk.shared = shared(db, build, &mut walk);
    walk.out.footnotes_per_page = page_resets(db, build, styled);
    if walk.out.footnotes_per_page {
        shared_per_page(db, build, &mut walk);
    }
    walk.find_chapters(root, &styled.root);
    walk.element(root, &styled.root);
    // A numbering group that shares footnotes numbers them on its common
    // tree, in document order, in every variant alike (D-80-8).
    if walk.out.footnotes_in_floats && shares_footnotes(db, build, &mut walk) {
        walk.out.footnotes_in_floats = false;
    }
    // Footnotes in what is collected are numbered where they are printed
    // (SPEC §6.2), as those a float moves are, unless a group shares them.
    let moved = crate::pipeline::select(db, build.base(db))
        .as_ref()
        .is_some_and(crate::pipeline::Selected::collects)
        && !walk.out.footnotes.is_empty()
        && !shares_footnotes(db, build, &mut walk)
        && crate::pipeline::selected_root(db, build).is_some_and(|root| walk.out.print_order(root));
    walk.out.footnotes_in_floats |= moved;
    // Numbers and labels are looked up as references resolve.
    // Reference text first: a supplement shows a citation's text (#495).
    walk.references_text(&styled.root.style);
    walk.out.reindex();
    walk.references();
    // Titles show the references' and citations' text.
    walk.out.reindex();
    walk.queries(root, &styled.root);
    let mut out = walk.out;
    if !out.nested.is_empty() || !out.paged_values.is_empty() {
        out.languages = Some(Arc::new(languages(db, build).clone()));
    }
    out.reindex();
    if moved {
        out.number_footnotes(&PageNumbers::default());
    }
    out
}

/// Counts the common tree of a numbering group (SPEC §6.1;
/// [`crate::variants::common`]): every counter's values for each counted
/// instance. It reports nothing: what the tree holds is reported by the
/// builds of the variants that show it.
pub fn count_common(
    db: &dyn Db,
    build: Build<'_>,
    root: &Element,
    styled: &StyledNode,
) -> Vec<Number> {
    let Some(selected) = crate::pipeline::select(db, build).as_ref() else {
        return Vec::new();
    };
    let mut walk = Walk::new(db, build, &selected.styled.properties);
    walk.quiet = true;
    walk.find_chapters(root, styled);
    walk.element(root, styled);
    walk.out.numbers.into_iter().collect()
}

/// The counters a build shares with the other variants of its numbering
/// group, with the values the group's common tree gives them; `None` when
/// it shares none. Reports a shared counter that names no counter, at its
/// name in the manifest.
fn shared(db: &dyn Db, build: Build<'_>, walk: &mut Walk<'_>) -> Option<Shared> {
    let group_build = crate::variants::common::group_build(db, build)?;
    let project = build.project(db);
    let variant = build.variant(db).as_ref()?;
    let group = project.manifest(db).numbering_group(variant.as_str())?;
    if group.shared_counters.is_empty() {
        return None;
    }
    let mut counters = HashSet::new();
    for name in &group.shared_counters {
        let written: EcoString = name.v.to_string().into();
        match walk.counter_key(&written) {
            Ok(key) => {
                counters.insert(key);
            }
            Err(_) => diag::report(
                db,
                Diagnostic::warning(
                    name.span,
                    eco_format!(
                        "there is no counter `{written}`, so numbering group `{}` cannot share it",
                        group.name.v
                    ),
                )
                .with_hint(
                    "counters are named after the elements they number, such as `figure` or a \
                     component's `question`, and display equations are counted by `equation`",
                ),
            ),
        }
    }
    if counters.is_empty() {
        return None;
    }
    // A variant of the group that cannot be styled reports so in its own
    // build; meanwhile each variant counts its own content.
    let common = crate::variants::common::common_numbers(db, group_build).as_ref()?;
    Some(Shared {
        counters,
        values: common.numbers.iter().cloned().collect(),
    })
}

/// The counters a build shares with its numbering group, and the values
/// the group's common tree gives each counted instance.
struct Shared {
    counters: HashSet<EcoString>,
    values: crate::hash::FastMap<Target, CommonNumber>,
}

/// Whether `counter-reset` on `page` restarts the footnotes on every page.
/// Reports the other counters it names, which do not restart per page.
fn page_resets(db: &dyn Db, build: Build<'_>, styled: &Styled) -> bool {
    let props = &styled.properties;
    let names: Vec<EcoString> = match styled.page.value(props, props.builtin("counter-reset")) {
        None | Some(StyleValue::None) => return false,
        Some(StyleValue::Array(items)) => items.iter().filter_map(counter_name).collect(),
        Some(value) => counter_name(value).into_iter().collect(),
    };
    let mut footnotes = false;
    for name in names {
        if name == "footnote" {
            footnotes = true;
            continue;
        }
        diag::report(
            db,
            Diagnostic::warning(
                page_reset_span(db, build),
                eco_format!("only footnotes are numbered per page, so `{name}` does not restart on each page"),
            )
            .with_hint(
                "restart other counters at the elements that start their sections, such as \
                 `heading[level=1] { counter-reset: figure; }`",
            ),
        );
    }
    footnotes
}

/// Warns that footnotes numbered per page are not shared with the build's
/// numbering group, though it names `footnote` among its shared counters:
/// the pages of each variant differ, so per-page numbering wins, and each
/// variant numbers its footnotes by its own pages (#606). The common tree,
/// which shared counters count, is on no page.
/// Whether the build's numbering group shares the counter `footnote`, by
/// the manifest.
fn shares_footnotes(db: &dyn Db, build: Build<'_>, walk: &mut Walk<'_>) -> bool {
    let project = build.project(db);
    build
        .variant(db)
        .as_ref()
        .and_then(|v| project.manifest(db).numbering_group(v.as_str()))
        .is_some_and(|group| {
            group.shared_counters.iter().any(|name| {
                walk.counter_key(&name.v.to_string())
                    .is_ok_and(|k| k == "footnote")
            })
        })
}

fn shared_per_page(db: &dyn Db, build: Build<'_>, walk: &mut Walk<'_>) {
    let project = build.project(db);
    let Some(group) = build
        .variant(db)
        .as_ref()
        .and_then(|v| project.manifest(db).numbering_group(v.as_str()))
    else {
        return;
    };
    // By the manifest, not by what the group could share: a variant that
    // cannot be styled leaves the build sharing nothing, but footnotes are
    // still numbered per page. `footnote` is a built-in counter, its own
    // key.
    let Some(name) = group.shared_counters.iter().find(|name| {
        walk.counter_key(&name.v.to_string())
            .is_ok_and(|k| k == "footnote")
    }) else {
        return;
    };
    let message = eco_format!(
        "footnotes are numbered per page, so numbering group `{}` does not share them: \
         each variant numbers them by its own pages",
        group.name.v
    );
    let reset = page_reset_span(db, build);
    let diagnostic = if reset.is_detached() {
        Diagnostic::warning(name.span, message)
    } else {
        Diagnostic::warning(reset, message).with_related(name.span, "shared here")
    };
    diag::report(
        db,
        diagnostic.with_hint(
            "leave `footnote` out of `shared-counters`, or number footnotes through the document",
        ),
    );
}

/// Where the `counter-reset` that applies to `page` is declared: the last
/// rule that matches the page and declares it, as the style stage matches
/// them.
fn page_reset_span(db: &dyn Db, build: Build<'_>) -> Span {
    let cascade = crate::style::cascade(db, build.base(db));
    let reset = cascade.properties.builtin("counter-reset");
    let page = crate::style::NodeView {
        subject: crate::style::Subject {
            name: NodeName::Page,
            classes: EcoVec::new(),
            label: None,
            fields: EcoVec::new(),
        },
        pos: crate::style::Position::default(),
        prev: EcoVec::new(),
        children: EcoVec::new(),
    };
    cascade
        .rules
        .iter()
        .filter(|rule| rule.selector.matches(&[&page]))
        .flat_map(|rule| &rule.declarations)
        .rfind(|decl| decl.prop == reset)
        .map_or_else(Span::detached, |decl| decl.span)
}

/// The property ids the walk reads.
struct Ids {
    numbering: PropId,
    counter_reset: PropId,
    counters_within: PropId,
    marker: PropId,
    ref_format: PropId,
    lang: PropId,
    decimal_marker: PropId,
    title_stop: PropId,
    display: PropId,
}

impl Ids {
    fn new(props: &Properties) -> Self {
        Self {
            numbering: props.builtin("numbering"),
            counter_reset: props.builtin("counter-reset"),
            counters_within: props.builtin("counters-within"),
            marker: props.builtin("marker"),
            ref_format: props.builtin("ref-format"),
            lang: props.builtin("lang"),
            decimal_marker: props.builtin("decimal-marker"),
            title_stop: props.builtin("title-stop"),
            display: props.builtin("display"),
        }
    }
}

/// What the walk knows of an element's schema.
#[derive(Clone)]
struct Counted {
    /// Its counter, if it has one.
    counter: Option<CounterDecl>,
    /// Its reference key, if it has one.
    ref_key: Option<Name>,
}

/// A counter's state.
#[derive(Debug, Clone, Default)]
struct Counter {
    /// The values of the instance it was last restarted within.
    prefix: EcoVec<u64>,
    /// Its own values: one, or one per level for headings.
    values: Vec<u64>,
    /// The element `counters-within` counts it in, whose values the prefix
    /// is.
    chapter: Option<CountedIn>,
    /// How many times it was restarted `within` an element, so that a
    /// scope that closes after a restart inside it keeps the restart.
    restarts: u64,
}

/// The element that `counters-within` counts a counter in.
#[derive(Debug, Clone)]
struct CountedIn {
    location: Location,
    /// The pattern the element's number is formatted with.
    pattern: Option<Pattern>,
}

/// A counter that `counters-within` counts within an element.
#[derive(Debug, Clone)]
struct Chaptered {
    counter: EcoString,
    /// The counter of the element.
    within: EcoString,
    /// The level of a heading it is counted within.
    levels: usize,
    /// The element's own `numbering`.
    pattern: Option<Pattern>,
}

/// A counter declared `within` an element, and its name.
pub(crate) struct WithinDecl {
    pub counter: EcoString,
    within: Within,
}

/// A counter scoped to an element, and its name.
pub(crate) struct ScopeDecl {
    pub counter: EcoString,
    pub scope: QualifiedName,
}

/// A reference waiting for every label of the tree.
#[derive(Clone)]
struct PendingRef {
    location: Location,
    label: EcoString,
    span: Span,
    /// The supplement as written, with the number format of the
    /// reference's language.
    written: Option<(Content, NumberFormat)>,
    /// The supplement's text ([`supplement_text`]), once references
    /// resolve.
    supplement: Option<EcoString>,
    lang: Lang,
    /// Whether it refers to its target's page.
    page: bool,
    /// Whether it is in content that a space only measures (SPEC §6.3):
    /// it shows what it would where the content is shown, and reports
    /// nothing.
    quiet: bool,
}

struct Walk<'a> {
    db: &'a dyn Db,
    build: Build<'a>,
    props: &'a Properties,
    ids: Ids,
    default_lang: Lang,
    /// The counters declared `within` an element.
    within: Vec<WithinDecl>,
    /// The counters scoped to elements.
    scopes: Vec<ScopeDecl>,
    /// The counters, by name. Never iterated.
    counters: HashMap<EcoString, Counter>,
    /// The item counters of the enums being walked, innermost last, with
    /// each enum's `numbering`, which its items take where they have none.
    lists: Vec<(u64, Option<Pattern>)>,
    /// The labels already taken.
    seen: HashSet<EcoString>,
    /// What the walk knows of each element's schema.
    schemas: HashMap<QualifiedName, Counted>,
    /// The counters that `counters-within` counts within an element, each
    /// with the element it does last, in the order it names them.
    chaptered: Vec<Chaptered>,
    /// The last element numbered, with the pattern its number was formatted
    /// with.
    last_pattern: Option<(Location, Option<Pattern>)>,
    /// The counter each name in `counter-reset` and `counters-within`
    /// resolved to, or why not.
    counter_keys: HashMap<EcoString, Result<EcoString, EcoString>>,
    /// What has been reported, so that each is reported once per build.
    reported: HashSet<EcoString>,
    out: Resolution,
    refs: Vec<PendingRef>,
    /// The components' reference-text elements (D-1586-1).
    reference_elements: reference::Elements,
    /// Their instances, set once the tree is walked.
    pending_references: Vec<reference::Pending>,
    /// The style of each target, for its `ref-format`.
    styles: HashMap<Location, ComputedStyle>,
    /// The pattern each labelled element instance was numbered with, where
    /// it has one: its own `numbering`, or, for an item, its enum's. A
    /// reference shows the number as the target does.
    patterns: HashMap<Location, Pattern>,
    /// The counters shared with the build's numbering group, whose values
    /// come from the group's common tree.
    shared: Option<Shared>,
    /// Whether the walk reports nothing: the walk of a common tree.
    quiet: bool,
    /// The queries waiting for the whole tree.
    pending_queries: Vec<query::Pending>,
    /// The spaces of `hidden` and `space` whose content layout
    /// measures, by element instance and part (SPEC §6.3).
    spaces: HashMap<(Location, Option<Name>), &'a Space>,
    /// Whether the walk is in content that a space only measures, which
    /// reports nothing.
    measuring: bool,
    /// The labels of that content, which only its own references see.
    measured_labels: Vec<Labelled>,
    /// The elements of components' aggregates (D-72-1), by qualified name.
    aggregates: HashSet<QualifiedName>,
    /// How many floats that may leave the flow the walk is in (D-80-8).
    in_float: usize,
    /// How many cells, footnotes and floats the walk is in, where a float
    /// stays in the flow.
    held: usize,
    /// Whether the walk is in a reference's supplement, whose footnotes are
    /// left out (SPEC §7.8, D-350-1).
    in_supplement: bool,
    /// The labels in the footnotes left out, which references find nothing
    /// for.
    /// The labels in footnotes, notes and floats left out, each with the
    /// name of the element left out.
    left_out_labels: HashMap<EcoString, QualifiedName>,
    /// In a deck, the slide each element instance on a slide stands on,
    /// counted from 1, which its page-number references show instead of a
    /// page ([`resolve_deck`], D-1447-1); `None` for a build of pages.
    slide_numbers: Option<HashMap<Location, u32>>,
    /// The footnotes empty as written, found when first needed.
    written_empty: Option<HashSet<Location>>,
}

/// The elements of the components' aggregates (D-72-1), by qualified
/// name.
fn aggregate_elements(db: &dyn Db, build: Build<'_>) -> HashSet<QualifiedName> {
    let Some(host) = component_host(db, build.project(db)).as_ref() else {
        return HashSet::new();
    };
    host.components()
        .flat_map(|c| {
            let namespace = c.manifest.namespace();
            c.declarations
                .aggregates
                .iter()
                .map(move |a| QualifiedName::qualified(namespace.clone(), a.name.clone()))
        })
        .collect()
}

/// The counters that components' elements declare `within` another
/// element. No built-in element's counter is.
pub(crate) fn within_decls(db: &dyn Db, build: Build<'_>) -> Vec<WithinDecl> {
    let Some(host) = component_host(db, build.project(db)).as_ref() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for component in host.components() {
        let namespace = component.manifest.namespace();
        for element in &component.declarations.elements {
            if let Some(CounterDecl {
                within: Some(within),
                ..
            }) = &element.counter
            {
                let name = QualifiedName::qualified(namespace.clone(), element.name.clone());
                out.push(WithinDecl {
                    counter: name.to_string().into(),
                    within: Within::new(
                        own(component, &within.element),
                        within.fields.iter().cloned(),
                    ),
                });
            }
        }
    }
    out
}

/// An element name in a component's counter declaration as the document
/// tree names the element: an unqualified name of one of the component's
/// own elements qualified with its namespace, and any other name, a
/// built-in element's or another component's qualified one, as written.
fn own(component: &Registered, name: &QualifiedName) -> QualifiedName {
    if name.namespace.is_none() && component.element(name.name.as_str()).is_some() {
        return QualifiedName::qualified(component.manifest.namespace(), name.name.clone());
    }
    name.clone()
}

/// The counters that components' elements declare scoped to elements. No
/// built-in element's counter is: an `enum`'s items are counted within it
/// by the walk itself.
pub(crate) fn scope_decls(db: &dyn Db, build: Build<'_>) -> Vec<ScopeDecl> {
    let Some(host) = component_host(db, build.project(db)).as_ref() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for component in host.components() {
        let namespace = component.manifest.namespace();
        for element in &component.declarations.elements {
            let Some(counter) = &element.counter else {
                continue;
            };
            let name = QualifiedName::qualified(namespace.clone(), element.name.clone());
            for scope in &counter.scope {
                out.push(ScopeDecl {
                    counter: name.to_string().into(),
                    scope: own(component, scope),
                });
            }
        }
    }
    out
}

impl<'a> Walk<'a> {
    fn new(db: &'a dyn Db, build: Build<'a>, props: &'a Properties) -> Self {
        let default_lang = Lang::new(build.project(db).manifest(db).project.lang.v.as_str())
            .unwrap_or_else(Lang::english);
        Self {
            db,
            build,
            props,
            ids: Ids::new(props),
            default_lang,
            within: within_decls(db, build),
            scopes: scope_decls(db, build),
            counters: HashMap::new(),
            lists: Vec::new(),
            seen: HashSet::new(),
            schemas: HashMap::new(),
            chaptered: Vec::new(),
            last_pattern: None,
            counter_keys: HashMap::new(),
            reported: HashSet::new(),
            out: Resolution::default(),
            refs: Vec::new(),
            reference_elements: reference::Elements::of(db, build),
            pending_references: Vec::new(),
            styles: HashMap::new(),
            patterns: HashMap::new(),
            shared: None,
            quiet: false,
            pending_queries: Vec::new(),
            spaces: crate::pipeline::select(db, build.base(db))
                .as_ref()
                .map(|selected| {
                    selected
                        .spaces
                        .iter()
                        .filter(|space| space.measure.is_some())
                        .map(|space| ((space.location, space.part.clone()), space))
                        .collect()
                })
                .unwrap_or_default(),
            measuring: false,
            measured_labels: Vec::new(),
            aggregates: aggregate_elements(db, build),
            in_supplement: false,
            in_float: 0,
            held: 0,
            left_out_labels: HashMap::new(),
            slide_numbers: None,
            written_empty: None,
        }
    }

    /// The number the common tree gives a target of a shared counter.
    fn shared_number(&self, counter: &str, target: Target) -> Option<&CommonNumber> {
        self.shared
            .as_ref()
            .filter(|shared| shared.counters.contains(counter))
            .and_then(|shared| shared.values.get(&target))
            .filter(|number| number.counter == counter)
    }

    /// The values the common tree gives a target of a shared counter, in
    /// place of `own`, the values the build's own tree gives it.
    fn shared_values(&self, counter: &str, target: Target, own: EcoVec<u64>) -> EcoVec<u64> {
        self.shared_number(counter, target)
            .map_or(own, |number| number.values.clone())
    }
}

impl Walk<'_> {
    fn element(&mut self, element: &Element, node: &StyledNode) {
        // A note or float in a reference's supplement, which shows its text
        // in a line, is left out with a warning, and takes no number (SPEC
        // §4.5, D-495-1), as a footnote is (D-350-1).
        if self.in_supplement
            && !is_builtin(&element.name, "footnote")
            && matches!(element.kind, ElementKind::Note | ElementKind::Float)
        {
            let what = a_element(&element.name);
            self.report_once(
                eco_format!("note-left-out:{:?}", element.location),
                Diagnostic::warning(
                    element.span,
                    eco_format!("{what} in a reference's supplement is left out"),
                )
                .with_hint(eco_format!(
                    "put the `{}` after the reference",
                    element.name
                )),
            );
            self.out.left_out.push(element.location);
            if !self.measuring {
                self.left_out_labels(element);
            }
            return;
        }
        // A footnote that would show nothing, or that stands in a
        // reference's supplement, is left out with a warning, and takes no
        // number (SPEC §7.8, D-350-1).
        if is_builtin(&element.name, "footnote") {
            // A footnote emptied only by the variant's selection (its text
            // is for another variant) is not left out: it is empty as the
            // variant shows it, not as written.
            let why = if self.in_supplement {
                Some((
                    "a footnote in a reference's supplement is left out",
                    "put the footnote after the reference",
                ))
            } else if empty_footnote(element) && self.written_empty(element.location) {
                Some((
                    "an empty footnote is left out",
                    "write its text in it, or remove it",
                ))
            } else {
                None
            };
            if let Some((message, hint)) = why {
                self.report_once(
                    eco_format!("footnote-left-out:{:?}", element.location),
                    Diagnostic::warning(element.span, message).with_hint(hint),
                );
                // Measured content is laid out for its space too.
                self.out.left_out.push(element.location);
                // Labels in measured content are hidden by the variant,
                // which `missing` says.
                if !self.measuring {
                    self.left_out_labels(element);
                }
                return;
            }
        }
        self.visit(element, node);
        let scoped = self.open_scopes(element);
        let list = is_builtin(&element.name, "enum");
        if list {
            let pattern = self.pattern(&node.style);
            self.lists.push((0, pattern));
        }
        // A float that may leave the flow, as layout lets it (SPEC §7.5):
        // one of the document's own flow, not in a cell, a note, another
        // float or measured content, placed `auto`, `top`, `bottom`, `wrap` or
        // `page`. Its notes go where it is placed.
        let role = crate::text::layout_role(element, &node.style, self.props);
        let kept = is_builtin(&element.name, "cell")
            || is_builtin(&element.name, "footnote")
            || role == crate::text::LayoutRole::Margin;
        let leaves = match node
            .style
            .value(self.props, self.props.builtin("placement"))
        {
            None | Some(StyleValue::Auto) => true,
            Some(StyleValue::Keyword(k)) => {
                matches!(k.as_str(), "float" | "top" | "bottom" | "page" | "wrap")
            }
            Some(_) => false,
        };
        let float =
            role == crate::text::LayoutRole::Float && self.held == 0 && !self.measuring && leaves;
        let holds =
            kept || role == crate::text::LayoutRole::Float || element.kind == ElementKind::Float;
        self.in_float += usize::from(float);
        self.held += usize::from(holds);
        // What a block of its template measures is counted before the
        // fields after it (D-880-1).
        let mut kept = self.kept_nodes(element.location, node);
        for (child, child_node) in styled_children(element, node) {
            let field = match child {
                Child::Element(_) => folio_component::BODY,
                Child::Part(name, _) => name,
            };
            self.measured_nodes(&mut kept, Some(field));
            match child {
                Child::Element(child) => self.element(child, child_node),
                Child::Part(name, content) => {
                    let supplement = is_builtin(&element.name, "ref") && name == "supplement";
                    let outer = self.in_supplement;
                    self.in_supplement = outer || supplement;
                    let mut kids = StyledChildren::new(child_node);
                    for child in content_elements(content) {
                        if let Some(child_node) = kids.element(child) {
                            self.element(child, child_node);
                        }
                    }
                    self.in_supplement = outer;
                    self.measured(element.location, Name::new(name));
                }
            }
        }
        self.measured_nodes(&mut kept, None);
        self.in_float -= usize::from(float);
        self.held -= usize::from(holds);
        self.measured(element.location, None);
        if list {
            self.lists.pop();
        }
        self.close_scopes(scoped);
    }

    /// The blocks of an element's render template that keep a space and
    /// measure what they place, by the location and part of each.
    fn kept_nodes(&self, element: Location, node: &StyledNode) -> Vec<(Location, Option<Name>)> {
        let Some(expansion) = node.template.as_ref().filter(|t| t.withheld.is_some()) else {
            return Vec::new();
        };
        self.kept_blocks(element, &expansion.spaces())
    }

    fn kept_blocks(
        &self,
        element: Location,
        blocks: &[crate::style::TemplateBlock],
    ) -> Vec<(Location, Option<Name>)> {
        let key = |block: &crate::style::TemplateBlock| {
            let at = block.space?.location(element);
            Some((at, Name::new(block.kind.part())))
        };
        let keys = blocks.iter().filter_map(key);
        keys.filter(|key| self.spaces.contains_key(key)).collect()
    }

    /// Resolves what the blocks `kept` measure that comes before the field
    /// `field` of their element, or all that is left with `None`, and takes
    /// them off `kept`.
    fn measured_nodes(&mut self, kept: &mut Vec<(Location, Option<Name>)>, field: Option<&str>) {
        let due = |key: &(Location, Option<Name>)| {
            let Some(Measure::Node(node)) = self.spaces.get(key).and_then(|s| s.measure.as_ref())
            else {
                return true;
            };
            field.is_none_or(|field| node.before.iter().any(|f| f == field))
        };
        let (now, later) = std::mem::take(kept).into_iter().partition(due);
        *kept = later;
        let now: Vec<_> = now;
        for (location, part) in now {
            self.measured(location, part);
        }
    }

    /// Resolves the content that the space of an element instance, or of
    /// its part, measures (SPEC §6.3), as where it is shown: its counters
    /// go on from those of the space, so that its markers and references
    /// have the text they would have there. The rest of the document does
    /// not count it: the counters, lists and labels are restored after
    /// it, its footnotes are not numbered and of its queries only those of
    /// entries answered, its labels are seen only by references in measured
    /// content, and it reports nothing.
    fn measured(&mut self, location: Location, part: Option<Name>) {
        // A numbering group's common tree holds the content where a
        // variant shows it, so it is counted there already.
        if self.quiet {
            return;
        }
        let Some(measure) = self
            .spaces
            .get(&(location, part))
            .and_then(|space| space.measure.as_ref())
        else {
            return;
        };
        let counters = self.counters.clone();
        let chaptered = self.chaptered.clone();
        let lists = self.lists.clone();
        let seen = self.seen.clone();
        let (labels, footnotes, refs, queries, references) = (
            self.out.labels.len(),
            self.out.footnotes.len(),
            self.refs.len(),
            self.pending_queries.len(),
            self.pending_references.len(),
        );
        let measuring = std::mem::replace(&mut self.measuring, true);
        // The space's own element was counted where it stands; only what
        // it held is walked.
        let whole = match measure {
            Measure::Element(shown, node) => Some((shown, node)),
            Measure::Node(measured) => Some((&measured.element, &measured.node)),
            Measure::Part(..) => None,
        };
        let (content, node): (Vec<&Element>, &StyledNode) = match (measure, whole) {
            (_, Some((shown, node))) => {
                let mut kept = match measure {
                    Measure::Node(measured) => {
                        let mut inner = Vec::new();
                        crate::style::spaces_in(&measured.block.children, &mut inner);
                        self.kept_blocks(shown.location, &inner)
                    }
                    _ => self.kept_nodes(shown.location, node),
                };
                let children = styled_children(shown, node);
                for (child, child_node) in children {
                    let field = match child {
                        Child::Element(_) => folio_component::BODY,
                        Child::Part(name, _) => name,
                    };
                    self.measured_nodes(&mut kept, Some(field));
                    match child {
                        Child::Element(child) => self.element(child, child_node),
                        Child::Part(name, content) => {
                            let mut kids = StyledChildren::new(child_node);
                            for child in content_elements(content) {
                                if let Some(child_node) = kids.element(child) {
                                    self.element(child, child_node);
                                }
                            }
                            self.measured(shown.location, Name::new(name));
                        }
                    }
                }
                self.measured_nodes(&mut kept, None);
                (Vec::new(), node)
            }
            (Measure::Part(content, node), _) => (content_elements(content).collect(), node),
            _ => return,
        };
        let mut kids = StyledChildren::new(node);
        for child in content {
            if let Some(child_node) = kids.element(child) {
                self.element(child, child_node);
            }
        }
        self.measuring = measuring;
        self.measured_labels
            .extend(self.out.labels[labels..].iter().cloned());
        self.out.labels.truncate(labels);
        self.out.footnotes.truncate(footnotes);
        // Its queries are not answered: their text is left out of what
        // layout measures. But those of the entry of a list or a collection
        // are, which read only what the entry is of, as a hidden line
        // *Question 3(b)* takes the room of its number.
        let measured = self.pending_queries.split_off(queries);
        self.pending_queries
            .extend(measured.into_iter().filter(|q| {
                matches!(
                    q.kind,
                    query::Kind::Value { .. } | query::Kind::FullNumber { .. }
                )
            }));
        for r in &mut self.refs[refs..] {
            r.quiet = true;
        }
        for p in &mut self.pending_references[references..] {
            p.measured = true;
        }
        self.counters = counters;
        self.chaptered = chaptered;
        self.lists = lists;
        self.seen = seen;
    }

    /// Opens a new level of each counter scoped to an element, after the
    /// element itself has stepped them, and returns what to restore when
    /// its subtree ends: each counter's state before, or `None` where it
    /// had none.
    fn open_scopes(&mut self, element: &Element) -> Vec<(EcoString, Option<Counter>)> {
        let mut saved: Vec<(EcoString, Option<Counter>)> = Vec::new();
        for decl in &self.scopes {
            if decl.scope != element.name || saved.iter().any(|(name, _)| *name == decl.counter) {
                continue;
            }
            let before = self.counters.get(&decl.counter).cloned();
            // The new level keeps the values of the instance the counter
            // was restarted `within`.
            let opened = Counter {
                values: Vec::new(),
                ..before.clone().unwrap_or_default()
            };
            self.counters.insert(decl.counter.clone(), opened);
            saved.push((decl.counter.clone(), before));
        }
        saved
    }

    /// Restores the counters an element's subtree opened levels of. A
    /// counter restarted `within` an element inside the subtree keeps the
    /// restart: restarts go in document order, through scopes.
    fn close_scopes(&mut self, saved: Vec<(EcoString, Option<Counter>)>) {
        for (name, before) in saved {
            let restarted = self
                .counters
                .get(&name)
                .filter(|now| now.restarts != before.as_ref().map_or(0, |c| c.restarts))
                .map(|now| Counter {
                    values: Vec::new(),
                    ..now.clone()
                });
            match restarted.or(before) {
                Some(counter) => self.counters.insert(name, counter),
                None => self.counters.remove(&name),
            };
        }
    }

    /// Counts an element, records its label and marker, and takes its
    /// references.
    fn visit(&mut self, element: &Element, node: &StyledNode) {
        let style = &node.style;
        self.reset(element, style);

        let counted = self.counted(&element.name);
        let mut numbered = false;
        if is_builtin(&element.name, "math") {
            numbered = self.equation(element, node);
        } else if is_builtin(&element.name, "enum-item") {
            let next = match element.field("number") {
                Some(Value::Int(n)) => u64::try_from(*n).unwrap_or(0),
                _ => self.lists.last().map_or(1, |(n, _)| n + 1),
            };
            if let Some((count, _)) = self.lists.last_mut() {
                *count = next;
            }
            let values = EcoVec::from([next]);
            // An item takes its enum's pattern where it has none.
            let pattern = self
                .pattern(style)
                .or_else(|| self.lists.last().and_then(|(_, p)| p.clone()));
            self.number(element, "enum-item".into(), values, pattern.as_ref());
            numbered = true;
        } else if counted.counter.is_some() {
            // Sidenotes, unmarked unless a stylesheet numbers them, have a
            // counter of their own (D-81-2).
            let name = counter_of(&element.name);
            let values = self.step(&name, element);
            let values = self.shared_values(&name, Target::element(element.location), values);
            let pattern = self.pattern(style);
            self.number(element, name, values, pattern.as_ref());
            numbered = true;
        } else if self.pattern(style).is_some() && !is_list(&element.name) {
            self.report_once(
                eco_format!("numbering:{}", element.name),
                Diagnostic::warning(
                    element.span,
                    eco_format!(
                        "`{}` has no counter, so its `numbering` has no effect",
                        element.name
                    ),
                )
                .with_hint(
                    "headings, figures, equations, notes and the items of `+` lists are numbered",
                ),
            );
        }

        if let Some(label) = &element.label
            && self.seen.insert(label.clone())
        {
            // A written section is referred to as the heading it starts
            // with (SPEC §4.2, #1251): its number, title and page.
            match adopted_heading(element, node) {
                Some((heading, heading_node)) => {
                    let replaced = replaces(heading_node, self.props, self.ids.display);
                    self.out.labels.push(Labelled {
                        label: label.clone(),
                        target: Target::element(heading.location),
                        element: heading.name.clone(),
                        span: element.span,
                        replaced,
                    });
                }
                None => self.label(
                    label.clone(),
                    Target::element(element.location),
                    element,
                    node,
                ),
            }
        }
        if numbered || element.label.is_some() {
            self.styles.insert(element.location, style.clone());
        }
        let markers = self.out.markers.len();
        self.marker(element, node, numbered, &counted);
        if is_builtin(&element.name, "footnote")
            && let Some(number) = self.out.numbers.last()
            && number.target.location == element.location
        {
            let marker = self.out.markers.get(markers);
            let numbered_marker = marker.is_some()
                && !matches!(
                    style.value(self.props, self.ids.marker),
                    Some(StyleValue::Str(_))
                );
            self.out.footnotes_in_floats |= self.in_float > 0;
            self.out.footnotes.push(Footnote {
                location: element.location,
                value: number.values.last().copied().unwrap_or(1),
                pattern: self.pattern(style),
                numbered_marker,
                span: element.span,
            });
        }
        self.restart_within(element);
        self.count_within(element, style);

        self.query(element, style);

        self.take_reference_text(element);

        if is_builtin(&element.name, "ref")
            && let Some(Value::Label(label)) = element.field("target")
        {
            let format = locale::number_format(
                &self.lang(style),
                style.value(self.props, self.ids.decimal_marker),
            );
            // Its text is written once references resolve, as a nested
            // reference shows its own (#495).
            let written = match element.field("supplement") {
                Some(Value::Content(content)) => Some((content.clone(), format)),
                _ => None,
            };
            self.refs.push(PendingRef {
                location: element.location,
                label: label.clone(),
                span: element.span,
                written,
                supplement: None,
                lang: self.lang(style),
                page: is_page_form(element),
                quiet: self.measuring,
            });
        }
    }

    /// Takes a query element, to resolve once the whole tree is walked.
    fn query(&mut self, element: &Element, style: &ComputedStyle) {
        let list = is_builtin(&element.name, "outline") || is_builtin(&element.name, "list-of");
        let total = is_builtin(&element.name, "total");
        if let Some(word) = collected::full_number(element) {
            self.full_number_query(element, style, word);
            return;
        }
        if is_builtin(&element.name, LIST_VALUE) {
            self.value_query(element, style);
            return;
        }
        if !list && !total {
            self.aggregate_query(element, style);
            return;
        }
        // The document made the entries of a list with a body, which show
        // their instances themselves (D-1328-1).
        if list && listed::is_listing(element) {
            return;
        }
        let Some(Value::Str(target)) = element.field("target") else {
            return;
        };
        let kind = if total {
            let Some(Value::Str(field)) = element.field("field") else {
                return;
            };
            let marker = locale::number_format(
                &self.lang(style),
                style.value(self.props, self.ids.decimal_marker),
            )
            .decimal_marker;
            query::Kind::Total {
                field: field.clone(),
                marker,
            }
        } else {
            let keep = matches!(
                style.value(self.props, self.ids.title_stop),
                Some(StyleValue::Keyword(k)) if k.as_str() == "keep"
            );
            query::Kind::List {
                drop_stop: !keep,
                number: locale::number_format(
                    &self.lang(style),
                    style.value(self.props, self.ids.decimal_marker),
                ),
            }
        };
        self.pending_queries.push(query::Pending {
            location: element.location,
            span: element.span,
            quiet: self.measuring,
            target: target.clone(),
            kind,
        });
    }

    /// Takes a `counter()`, `term()` or `field(..)` of an entry of a list
    /// (D-1328-1), to resolve once the whole tree is walked.
    fn value_query(&mut self, element: &Element, style: &ComputedStyle) {
        let (target, instance) = match listed::value_instance(element) {
            Some((target, n)) => (target, query::Instance::Number(n)),
            // Of an entry of a collection, its numbered element.
            None => match self.numbered(element).and_then(|n| n.links.last()) {
                Some(link) => (
                    link.element.to_string().into(),
                    query::Instance::At(link.location),
                ),
                None => return,
            },
        };
        let Some(name) = QualifiedName::new(&target) else {
            return;
        };
        let lang = self.lang(style);
        let show = match (element.field("show"), element.field("field")) {
            (_, Some(Value::Str(field))) => {
                let words = self.count_words(element, &name, &lang);
                query::ListValue::Field(field.clone(), words)
            }
            (Some(Value::Str(show)), _) if show == "term" => {
                let counted = self.counted(&name);
                let word = self.word(&name, &counted, &lang);
                query::ListValue::Term(word.map(|(word, _)| capitalise(&word)).unwrap_or_default())
            }
            _ => query::ListValue::Counter,
        };
        let number = locale::number_format(&lang, style.value(self.props, self.ids.decimal_marker));
        self.pending_queries.push(query::Pending {
            location: element.location,
            span: element.span,
            quiet: self.measuring,
            target,
            kind: query::Kind::Value {
                instance,
                show,
                number,
                lang,
            },
        });
    }

    /// The words that a `field(..)` of an entry gives for its number
    /// (D-2257-1), of an instance of `target`. One that is the key of a word
    /// of the instance's component, or `namespace.key` of another's, is that
    /// word in the language of the text; any other is itself.
    fn count_words(
        &self,
        element: &Element,
        target: &QualifiedName,
        lang: &Lang,
    ) -> Option<query::CountWords> {
        let host = component_host(self.db, self.build.project(self.db)).as_ref();
        let word = |form: &str| {
            let Some(Value::Str(text)) = element.field(form) else {
                return None;
            };
            let (namespace, key) = match text.split_once('.') {
                Some((namespace, key)) => (Some(namespace), key),
                None => (target.namespace.as_ref().map(Name::as_str), text.as_str()),
            };
            let word = namespace.and_then(|namespace| {
                let mut components = host?.components();
                let component =
                    components.find(|c| c.manifest.namespace().as_str() == namespace)?;
                // A key of the core's words alone, such as `page`, is text.
                let mut own = component.declarations.locale_strings.iter();
                own.any(|s| s.key.as_str() == key)
                    .then(|| locale::component_word(component, lang, key))?
            });
            Some(word.map_or_else(|| text.clone(), |word| word.text.into()))
        };
        Some(query::CountWords {
            one: word("one")?,
            few: word("few"),
            many: word("many")?,
        })
    }

    /// The numbered element that an element in an entry of a collection
    /// shows something of.
    fn numbered(&self, element: &Element) -> Option<&Numbered> {
        crate::pipeline::select(self.db, self.build.base(self.db))
            .as_ref()?
            .numbered
            .iter()
            .find(|n| n.location == element.location)
    }

    /// Takes the full number of an entry of a collection (D-1335-1), after
    /// its word where `word`, to resolve once the whole tree is walked.
    fn full_number_query(&mut self, element: &Element, style: &ComputedStyle, word: bool) {
        let Some(links) = self.numbered(element).map(|n| n.links.clone()) else {
            return;
        };
        let lang = self.lang(style);
        let word = links.first().filter(|_| word).and_then(|first| {
            let counted = self.counted(&first.element);
            self.word(&first.element, &counted, &lang)
        });
        self.pending_queries.push(query::Pending {
            location: element.location,
            span: element.span,
            quiet: self.measuring,
            target: EcoString::new(),
            kind: query::Kind::FullNumber {
                word: word.map(|(word, _)| capitalise(&word)),
                links,
            },
        });
    }

    /// The word and full number of an entry of a collection: the number of
    /// the outermost element of `links` as a reference shows it, then those
    /// inside it as they are printed (*Question 3(b)(ii)*).
    fn full_number(&self, word: Option<&EcoString>, links: &[Link]) -> EcoString {
        let mut out = EcoString::new();
        for link in links {
            let Some(number) = self.out.number(Target::element(link.location)) else {
                continue;
            };
            // With its chapter's number, unless that is one of those before.
            let before = number.chapter.as_ref().filter(|chapter| {
                let mut before = links.iter().take_while(|l| l.location != link.location);
                before.any(|l| l.location == chapter.location)
            });
            let own = if let Some(chapter) = before {
                link.pattern
                    .alone()
                    .format(&number.values[chapter.levels..])
            } else {
                let pattern = number.within(Some(&link.pattern));
                let pattern = pattern.as_ref().unwrap_or(&link.pattern);
                if out.is_empty() && word.is_some() {
                    shown(Some(pattern), &number.values)
                } else {
                    pattern.format(&number.values)
                }
            };
            let own = own.trim().trim_end_matches('.');
            // `3` and `1` are 3.1, not 31.
            if out.ends_with(char::is_alphanumeric) && own.starts_with(char::is_alphanumeric) {
                out.push('.');
            }
            out.push_str(own);
        }
        match word {
            Some(word) if !out.is_empty() => eco_format!("{word}{NBSP}{out}"),
            _ => out,
        }
    }

    /// What an element of an entry of a list shows of the instance the
    /// entry is for: `element` as the variant shows it, and `written` as
    /// it was before Select, which computed fields are computed from. Also
    /// gives what a layout pass may change it from.
    fn list_value(
        &mut self,
        (element, written): (&Element, &Element),
        span: Span,
        show: &query::ListValue,
        number: NumberFormat,
        lang: &Lang,
    ) -> (EcoVec<TitlePiece>, Option<PagedSource>) {
        let (field, words) = match show {
            query::ListValue::Counter => {
                let text = self.out.counter_text(element.location).unwrap_or_default();
                let paged = is_builtin(&element.name, "footnote")
                    .then_some(PagedSource::Counter(element.location));
                return (text_pieces(text), paged);
            }
            query::ListValue::Term(word) => return (text_pieces(word.clone()), None),
            query::ListValue::Field(field, words) => (field, words),
        };
        // What the nodes of its own template hide (D-880-1).
        let selected = crate::pipeline::select(self.db, self.build.base(self.db)).as_ref();
        let withheld = selected.into_iter().flat_map(|s| &s.withheld);
        for of in withheld.filter(|of| of.location == element.location) {
            if of.fields.iter().any(|name| name.as_str() == field.as_str()) {
                return Default::default();
            }
            let title = match written.field("caption") {
                Some(Value::Content(_)) => "caption",
                _ => folio_component::BODY,
            };
            if let WithheldTitle::Replaced(text) = &of.title
                && field == title
            {
                return (text_pieces(text.clone()), None);
            }
        }
        let project = self.build.project(self.db);
        let value = match element.field(field) {
            Some(value) => value.clone(),
            None => {
                let computed = Name::new(field.as_str())
                    .map(|name| {
                        crate::aggregate::computed_fields(self.db, self.build, written, &[name])
                    })
                    .unwrap_or_default();
                match computed.into_iter().next() {
                    Some((_, value)) => value,
                    None => {
                        let computed =
                            crate::aggregate::computed_names(self.db, project, &element.name);
                        if let Some(schema) = schema(self.db, project, &element.name)
                            && !query::has_field(schema, field)
                            && !computed.contains(&field.as_str())
                        {
                            let mut fields: Vec<&str> =
                                schema.fields.iter().map(|f| f.name.as_str()).collect();
                            fields.extend(computed);
                            self.report_once(
                                eco_format!("list-field:{span:?}"),
                                query::no_field(
                                    span,
                                    &element.name,
                                    &fields,
                                    field,
                                    "this shows nothing",
                                ),
                            );
                        }
                        return Default::default();
                    }
                }
            }
        };
        if let Some(words) = words.as_ref().filter(|_| value != Value::None) {
            if let Some(text) = words.count(&value, number.decimal_marker, lang) {
                return (text_pieces(text), None);
            }
            self.report_once(
                eco_format!("list-field:{span:?}"),
                query::no_number(span, &element.name, field),
            );
        }
        let Value::Content(content) = &value else {
            if query::holds_content(&value) {
                self.report_once(
                    eco_format!("list-field:{span:?}"),
                    query::content_in_value(span, &element.name, field),
                );
                return Default::default();
            }
            let text = query::show_value(&value, number.decimal_marker, lang);
            return (text_pieces(text), None);
        };
        let title = {
            let shown = |element: &Element| shown_text(&self.out, element);
            query::read(
                content.nodes(),
                &TextPlace::new(element.location, field),
                &query::TitleReader {
                    shown: &shown,
                    number,
                    quotes: &|at| languages(self.db, self.build).quotes(at),
                },
            )
        };
        for image in title.no_alt {
            self.report_once(
                eco_format!("image-without-alt:{image:?}"),
                query::image_without_alt(image),
            );
        }
        let paged = query::holds_reference(content).then(|| {
            PagedSource::Content(content.clone(), number, element.location, field.clone())
        });
        (title.pieces.into_iter().collect(), paged)
    }

    /// Takes the element of a component's aggregate (D-72-1), to resolve
    /// once the whole tree is walked.
    fn aggregate_query(&mut self, element: &Element, style: &ComputedStyle) {
        let Some(namespace) = &element.name.namespace else {
            return;
        };
        if !self.aggregates.contains(&element.name) {
            return;
        }
        let marker = locale::number_format(
            &self.lang(style),
            style.value(self.props, self.ids.decimal_marker),
        )
        .decimal_marker;
        self.pending_queries.push(query::Pending {
            location: element.location,
            span: element.span,
            quiet: self.measuring,
            target: element.name.to_string().into(),
            kind: query::Kind::Aggregate {
                namespace: namespace.clone(),
                name: element.name.name.clone(),
                marker,
            },
        });
    }

    /// Resolves the queries the walk took (SPEC §4.5): the entries of
    /// outlines and figure lists from `root`, the variant's own tree, with
    /// the markers the walk set; totals from the numbering group's common
    /// tree, or from `root` outside a group.
    fn queries(&mut self, root: &Element, styled: &StyledNode) {
        let pending = std::mem::take(&mut self.pending_queries);
        if pending.is_empty() {
            return;
        }
        let group = crate::variants::common::group_build(self.db, self.build);
        // Only totals and aggregates read the group's common tree; outlines
        // and figure lists read the variant's own. So Resolve makes the
        // common tree, which selects the group's other variants, only for
        // a build that totals: what their Style and Select report is no
        // part of a build that only lists (#949).
        let totals = pending.iter().any(|q| {
            matches!(
                q.kind,
                query::Kind::Total { .. } | query::Kind::Aggregate { .. }
            )
        });
        let common = group
            .filter(|_| totals)
            .and_then(|group| crate::variants::common::common_tree(self.db, group).as_ref());
        // Only the instances the build styled are shown, so only they are
        // listed.
        let mut shown = HashSet::new();
        let mut stands: HashMap<Location, EcoString> = HashMap::new();
        if pending
            .iter()
            .any(|q| matches!(q.kind, query::Kind::List { .. }))
        {
            fn collect(node: &StyledNode, out: &mut HashSet<Location>) {
                out.insert(node.location);
                for child in &node.children {
                    collect(child, out);
                }
            }
            collect(styled, &mut shown);
            // What `hidden` and `space` keep is a block without its
            // content, which the variant does not show either (SPEC §6.4),
            // and an element whose caption they keep so has no title to
            // list, nor the marker the caption shows.
            if let Some(selected) = crate::pipeline::select(self.db, self.build.base(self.db)) {
                for space in selected
                    .spaces
                    .iter()
                    .filter(|s| s.part.as_ref().is_none_or(|p| p.as_str() == "caption"))
                {
                    shown.remove(&space.location);
                }
                // So has one whose title a node of its template withholds,
                // unless a placeholder's text stands for it (D-880-1).
                for of in &selected.withheld {
                    match &of.title {
                        WithheldTitle::Shown => {}
                        WithheldTitle::Hidden => {
                            shown.remove(&of.location);
                        }
                        WithheldTitle::Replaced(text) => {
                            stands.insert(of.location, text.clone());
                        }
                    }
                }
            }
        }
        // What the entries of the document's lists and collections hold,
        // which those made here add to, and whether that is too much, so
        // that none shows anything (D-1803-1).
        let mut size = crate::pipeline::select(self.db, self.build.base(self.db))
            .as_ref()
            .map_or_else(Default::default, |selected| selected.entries);
        let mut too_long = false;
        // The instances that the entries of lists name, by their numbers in
        // the whole document, as the variant shows them.
        let wanted: HashSet<EcoString> = pending
            .iter()
            .filter(|q| matches!(q.kind, query::Kind::Value { .. }))
            .map(|q| q.target.clone())
            .collect();
        let mut listed: HashMap<EcoString, Vec<&Element>> = HashMap::new();
        let mut in_root: HashMap<Location, &Element> = HashMap::new();
        if !wanted.is_empty()
            && let Some(doc) = document(
                self.db,
                self.build.project(self.db),
                self.build.variant(self.db).clone(),
                self.build.version(self.db).clone(),
            )
        {
            listed = listed::instances(&doc.root, &wanted);
            for name in &wanted {
                for element in query::instances(root, name) {
                    in_root.insert(element.location, element);
                }
            }
        }
        // What entries show comes first, as a title of an outline may hold
        // it: `#list-of(question)[= #term() #counter()]`.
        let mut values: HashMap<Location, EcoVec<TitlePiece>> = HashMap::new();
        for (i, q) in pending.iter().enumerate() {
            if let query::Kind::FullNumber { word, links } = &q.kind {
                values.insert(
                    q.location,
                    text_pieces(self.full_number(word.as_ref(), links)),
                );
            }
            let query::Kind::Value {
                instance,
                show,
                number,
                lang,
            } = &q.kind
            else {
                continue;
            };
            if too_long {
                break;
            }
            // An instance the variant does not show has no entry but in
            // content that is only measured.
            let written = listed.get(&q.target).and_then(|list| match instance {
                query::Instance::Number(n) => list.get(*n),
                query::Instance::At(at) => list.iter().find(|e| e.location == *at),
            });
            let pieces = match written.and_then(|w| Some((*in_root.get(&w.location)?, *w))) {
                Some(pair) => {
                    let measuring = std::mem::replace(&mut self.measuring, q.quiet);
                    let (pieces, paged) = self.list_value(pair, q.span, show, *number, lang);
                    self.measuring = measuring;
                    self.out
                        .paged_values
                        .extend(paged.map(|source| PagedValue { query: i, source }));
                    pieces
                }
                None => EcoVec::new(),
            };
            if !size.add(query::placed_size(&pieces)) {
                self.report_once("entries-too-long".into(), listed::too_long(q.span));
                too_long = true;
            }
            values.insert(q.location, pieces);
        }
        // An outline lists what is printed, in the order it is printed in.
        let printed = crate::pipeline::selected_root(self.db, self.build).unwrap_or(root);
        let mut out = Vec::with_capacity(pending.len());
        // The entries of each list, made once for all that are alike, and
        // what they hold.
        let mut lists: HashMap<_, (EcoVec<Entry>, u64)> = HashMap::new();
        for q in pending {
            let result = match &q.kind {
                query::Kind::List { .. } if too_long => QueryResult::List(EcoVec::new()),
                query::Kind::List { drop_stop, number } => {
                    let key = (q.target.clone(), *drop_stop, *number);
                    if !lists.contains_key(&key) {
                        let resolution = &self.out;
                        let text = |element: &Element| {
                            values
                                .get(&element.location)
                                .map(|pieces| pieces_text(pieces))
                                .or_else(|| shown_text(resolution, element))
                        };
                        let reader = query::TitleReader {
                            shown: &text,
                            number: *number,
                            quotes: &|at| languages(self.db, self.build).quotes(at),
                        };
                        let mut no_alt = Vec::new();
                        let entries: EcoVec<Entry> = query::instances(printed, &q.target)
                            .into_iter()
                            .filter(|element| shown.contains(&element.location))
                            .filter_map(|element| {
                                let marker = resolution.marker(element.location).and_then(|m| {
                                    // A marker in a part other than the caption
                                    // is not the entry's.
                                    (m.part.is_none()
                                        || m.part.as_ref().is_some_and(|p| p.as_str() == "caption"))
                                    .then(|| m.text.clone())
                                });
                                let query::Title {
                                    pieces: title,
                                    no_alt: images,
                                } = match stands.get(&element.location) {
                                    Some(text) => query::Title::of_text(text),
                                    None => query::title(element, &reader),
                                };
                                let title = if *drop_stop {
                                    query::drop_stop(title)
                                } else {
                                    title
                                };
                                // An instance with neither, such as a figure
                                // without a caption, has nothing to list.
                                if marker.is_none() && title.is_empty() {
                                    return None;
                                }
                                no_alt.extend(images);
                                Some(Entry {
                                    target: element.location,
                                    level: query::level(element),
                                    marker,
                                    title: title.into(),
                                    page: UNRESOLVED.into(),
                                })
                            })
                            .collect();
                        for span in no_alt {
                            self.report_once(
                                eco_format!("image-without-alt:{span:?}"),
                                query::image_without_alt(span),
                            );
                        }
                        let bytes = entries.iter().map(Entry::placed_size).sum();
                        lists.insert(key.clone(), (entries, bytes));
                    }
                    let (entries, bytes) = &lists[&key];
                    if !size.add(*bytes) {
                        self.report_once("entries-too-long".into(), listed::too_long(q.span));
                        too_long = true;
                    }
                    QueryResult::List(entries.clone())
                }
                query::Kind::Value { .. } | query::Kind::FullNumber { .. } => {
                    QueryResult::Value(values.get(&q.location).cloned().unwrap_or_default())
                }
                query::Kind::Aggregate {
                    namespace,
                    name,
                    marker,
                } => {
                    self.warn_group_unavailable(group.is_some() && common.is_none(), q.span);
                    let value = crate::aggregate::aggregate(
                        self.db,
                        self.build,
                        namespace.clone(),
                        name.clone(),
                    );
                    match value.as_ref().and_then(|v| query::show(v, *marker)) {
                        Some(text) => QueryResult::Total(text),
                        None => {
                            let qualified =
                                QualifiedName::qualified(namespace.clone(), name.clone());
                            self.report(query::no_value(q.span, &qualified));
                            QueryResult::Total(UNRESOLVED.into())
                        }
                    }
                }
                query::Kind::Total { field, marker } => {
                    self.warn_group_unavailable(group.is_some() && common.is_none(), q.span);
                    let tree = common.map_or(root, |c| &c.root);
                    let (sum, wrong) = query::sum(query::instances(tree, &q.target), field);
                    // A field the element does not have is 0 everywhere,
                    // which is more likely a slip than meant (#606).
                    let project = self.build.project(self.db);
                    if let Some(name) = QualifiedName::new(&q.target)
                        && let Some(schema) = schema(self.db, project, &name)
                        && !query::has_field(schema, field)
                    {
                        self.report(query::unknown_field(q.span, &name, schema, field));
                    } else if let Some(element) = wrong {
                        self.report(query::not_a_number(q.span, field, element));
                    }
                    QueryResult::Total(query::format(sum, *marker))
                }
            };
            out.push(Query {
                location: q.location,
                result,
            });
        }
        if too_long {
            for query in &mut out {
                match &mut query.result {
                    QueryResult::List(entries) => entries.clear(),
                    QueryResult::Value(pieces) => pieces.clear(),
                    QueryResult::Total(_) => {}
                }
            }
            self.out.paged_values = Default::default();
        }
        self.out.queries = out.into_iter().collect();
    }

    /// Warns at a total or aggregate that counts only what its variant
    /// shows, as its numbering group's common tree could not be made.
    fn warn_group_unavailable(&mut self, unavailable: bool, span: Span) {
        if !unavailable {
            return;
        }
        let Some(variant) = self.build.variant(self.db) else {
            return;
        };
        let manifest = self.build.project(self.db).manifest(self.db);
        if let Some(decl) = manifest.numbering_group(variant.as_str()) {
            let name = decl.name.v.to_string();
            self.report(query::group_unavailable(span, &name));
        }
    }

    fn label(&mut self, label: EcoString, target: Target, element: &Element, node: &StyledNode) {
        let replaced = replaces(node, self.props, self.ids.display);
        self.out.labels.push(Labelled {
            label,
            target,
            element: element.name.clone(),
            span: element.span,
            replaced,
        });
    }

    /// Numbers a display equation: once, or on each line that has a label.
    /// Returns whether it was numbered.
    fn equation(&mut self, element: &Element, node: &StyledNode) -> bool {
        let style = &node.style;
        if element.kind != ElementKind::Block {
            return false;
        }
        let pattern = self.pattern(style);
        let lines: Vec<(u32, EcoString)> = match element.field("tree") {
            Some(Value::Math(formula)) => formula
                .lines()
                .iter()
                .enumerate()
                .filter_map(|(i, line)| {
                    let label = line.label.as_ref()?;
                    Some((u32::try_from(i).ok()?, label.name.clone()))
                })
                .collect(),
            _ => Vec::new(),
        };
        let name = EcoString::from("equation");
        if lines.is_empty() {
            let values = self.step(&name, element);
            let values = self.shared_values(&name, Target::element(element.location), values);
            self.number(element, name, values, pattern.as_ref());
            return true;
        }
        for (line, label) in lines {
            let values = self.step(&name, element);
            let target = Target {
                location: element.location,
                line: Some(line),
            };
            let values = self.shared_values(&name, target, values);
            let at = (target, element.span);
            self.push_number(at, name.clone(), values, pattern.as_ref(), true);
            if self.seen.insert(label.clone()) {
                self.label(label, target, element, node);
            }
        }
        true
    }

    fn number(
        &mut self,
        element: &Element,
        counter: EcoString,
        values: EcoVec<u64>,
        pattern: Option<&Pattern>,
    ) {
        let at = (Target::element(element.location), element.span);
        // Only a labelled element can be referred to.
        self.push_number(at, counter, values, pattern, element.label.is_some());
    }

    /// Records a number, formatted by the pattern of its element and, where
    /// `labelled`, kept with it for the references to it.
    fn push_number(
        &mut self,
        (target, span): (Target, Span),
        counter: EcoString,
        values: EcoVec<u64>,
        pattern: Option<&Pattern>,
        labelled: bool,
    ) {
        // The values before its own are its chapter's.
        let own = self
            .counters
            .get(&counter)
            .and_then(|c| c.chapter.as_ref())
            .zip(values.len().checked_sub(1).filter(|levels| *levels > 0))
            .map(|(chapter, levels)| Chapter {
                location: chapter.location,
                levels,
                text: shown(chapter.pattern.as_ref(), &values[..levels]),
            });
        // A shared counter's chapter is the numbering group's, whose values
        // show by this variant's pattern where the variant shows it.
        let shared = self
            .shared_number(&counter, target)
            .map(|number| number.chapter.clone());
        let chapter = match shared {
            Some(chapter) => match (own, chapter) {
                (Some(own), Some(shared)) if own.location == shared.location => {
                    let here = self.counters.get(&counter).map(|c| &c.prefix[..]);
                    if here != Some(&values[..own.levels]) {
                        self.report_once(
                            eco_format!("chapter-not-shared:{counter}"),
                            Diagnostic::warning(
                                span,
                                eco_format!(
                                    "the chapter of this number is {} in its numbering group, but \
                                     has another number in this variant",
                                    own.text
                                ),
                            )
                            .with_hint(eco_format!(
                                "share the counter of the chapters too, such as `heading`, beside \
                                 `{counter}` in `shared-counters`"
                            )),
                        );
                    }
                    Some(own)
                }
                (_, shared) => shared,
            },
            None => own,
        };
        let mut number = Number {
            target,
            counter,
            values,
            number: None,
            chapter,
        };
        let within = number.within(pattern);
        // A pattern without a counting symbol is shown as written.
        number.number = pattern.map(|own| match (&within, own.counts()) {
            (Some(within), true) => within.format(&number.values),
            _ => own.format(&number.values),
        });
        if labelled && let Some(within) = &within {
            self.patterns.insert(target.location, within.clone());
        }
        self.last_pattern = Some((target.location, within));
        self.out.numbers.push(number);
    }

    /// Steps a counter for an element and returns its values.
    fn step(&mut self, name: &EcoString, element: &Element) -> EcoVec<u64> {
        let counter = self.counters.entry(name.clone()).or_default();
        if is_builtin(&element.name, "heading") {
            let level = heading_level(element);
            counter.values.resize(level, 0);
            counter.values[level - 1] += 1;
        } else {
            match counter.values.first_mut() {
                Some(n) => *n += 1,
                None => counter.values.push(1),
            }
        }
        counter
            .prefix
            .iter()
            .chain(&counter.values)
            .copied()
            .collect()
    }

    /// Restarts the counters an element's `counter-reset` names.
    fn reset(&mut self, element: &Element, style: &ComputedStyle) {
        let property = ("counter-reset", self.ids.counter_reset);
        for key in self.named_counters(element, style, property) {
            // A counter restarted `within` an element keeps its values.
            self.counters.entry(key).or_default().values.clear();
        }
    }

    /// The counters that a property of an element names, `counter-reset` or
    /// `counters-within`, with a warning at a name that is no counter's.
    fn named_counters(
        &mut self,
        element: &Element,
        style: &ComputedStyle,
        (property, id): (&str, PropId),
    ) -> Vec<EcoString> {
        let names: Vec<EcoString> = match style.value(self.props, id) {
            None | Some(StyleValue::None) => return Vec::new(),
            Some(StyleValue::Array(items)) => items.iter().filter_map(counter_name).collect(),
            Some(value) => counter_name(value).into_iter().collect(),
        };
        let mut keys = Vec::new();
        for name in names {
            let key = match self.counter_keys.get(&name).cloned() {
                Some(key) => key,
                None => {
                    let key = self.counter_key(&name);
                    self.counter_keys.insert(name.clone(), key.clone());
                    key
                }
            };
            match key {
                Ok(key) => keys.push(key),
                Err(reason) => {
                    let effect = match property {
                        "counter-reset" => "does not restart it",
                        _ => "does not count it",
                    };
                    self.report_once(
                        eco_format!("{property}:{name}"),
                        Diagnostic::warning(
                            element.span,
                            eco_format!("{reason}, so `{property}` {effect}"),
                        )
                        .with_hint(
                            "counters are named after the elements they number, such as `figure` \
                             or a component's `question`, and display equations are counted by \
                             `equation`",
                        ),
                    );
                }
            }
        }
        keys
    }

    /// Counts the counters an element's `counters-within` names within it
    /// (SPEC §4.5, D-1007-1): they restart, and their numbers start with the
    /// element's. A heading of a level above the one a counter is counted
    /// within starts a chapter without such a heading yet, whose number is 0
    /// as a skipped level's is.
    fn count_within(&mut self, element: &Element, style: &ComputedStyle) {
        let own = self
            .out
            .numbers
            .last()
            .filter(|n| n.target.location == element.location)
            .map(|n| (n.counter.clone(), n.values.clone()));
        if is_builtin(&element.name, "heading")
            && let Some((_, values)) = &own
        {
            for i in 0..self.chaptered.len() {
                let Chaptered {
                    counter,
                    within,
                    levels,
                    ..
                } = &self.chaptered[i];
                if within == "heading" && values.len() < *levels {
                    let skipped = std::iter::repeat_n(0, levels - values.len());
                    let values = values.iter().copied().chain(skipped).collect();
                    let counter = counter.clone();
                    self.start_within(counter, values, self.counted_in(element), &mut Vec::new());
                }
            }
        }
        let property = ("counters-within", self.ids.counters_within);
        let names = self.named_counters(element, style, property);
        if names.is_empty() {
            return;
        }
        let Some((own, values)) = own else {
            self.report_once(
                eco_format!("counters-within-unnumbered:{}", element.name),
                Diagnostic::warning(
                    element.span,
                    eco_format!(
                        "`{}` has no counter, so `counters-within` counts nothing within it",
                        element.name
                    ),
                )
                .with_hint(
                    "set it on an element that is counted, such as a chapter's heading: \
                     `heading[level=1] { counters-within: figure; }`",
                ),
            );
            return;
        };
        let pattern = self.pattern(style);
        for name in names {
            match self.cannot_count(&name, &own) {
                None => {
                    self.set_chaptered(Chaptered {
                        counter: name.clone(),
                        within: own.clone(),
                        levels: values.len(),
                        pattern: pattern.clone(),
                    });
                    self.start_within(
                        name,
                        values.clone(),
                        self.counted_in(element),
                        &mut Vec::new(),
                    );
                }
                Some((message, hint)) => self.report_once(
                    eco_format!("counters-within:{own}:{name}"),
                    Diagnostic::warning(element.span, message).with_hint(hint),
                ),
            }
        }
    }

    /// Why `counters-within` on an element counted by `own` cannot count
    /// `name` within it, and what to do instead; `None` where it can.
    fn cannot_count(&self, name: &EcoString, own: &EcoString) -> Option<(EcoString, &'static str)> {
        // Headings count by level, and footnotes by page or in the order
        // they are printed.
        if matches!(name.as_str(), "heading" | "footnote") {
            return Some((
                eco_format!("`counters-within` does not count `{name}` within an element"),
                "`counter-reset` restarts it at one",
            ));
        }
        if name == own {
            return Some((
                eco_format!("`{name}` cannot be counted within itself"),
                "name the counters of the elements inside it, such as `figure`",
            ));
        }
        self.is_within(own, name).then(|| {
            (
                eco_format!(
                    "`{own}` is counted within `{name}`, so `{name}` cannot be counted within it"
                ),
                "name the counter in one of the two only",
            )
        })
    }

    /// Whether `counter` is counted within an element that `other` counts,
    /// by `counters-within` or by its declaration, directly or through
    /// others.
    fn is_within(&self, counter: &str, other: &str) -> bool {
        let mut seen: Vec<EcoString> = vec![counter.into()];
        let mut next = 0;
        while let Some(counter) = seen.get(next).cloned() {
            next += 1;
            let chaptered = self
                .chaptered
                .iter()
                .filter(|c| c.counter == counter)
                .map(|c| c.within.clone());
            let declared = self
                .within
                .iter()
                .filter(|d| d.counter == counter)
                .map(|d| counter_of(&d.within.element));
            for around in chaptered.chain(declared) {
                if around == other {
                    return true;
                }
                if !seen.contains(&around) {
                    seen.push(around);
                }
            }
        }
        false
    }

    /// Notes what a counter is counted within from here on.
    fn set_chaptered(&mut self, chaptered: Chaptered) {
        match self
            .chaptered
            .iter_mut()
            .find(|c| c.counter == chaptered.counter)
        {
            Some(entry) => *entry = chaptered,
            None => self.chaptered.push(chaptered),
        }
    }

    /// The element just numbered, as what a counter is counted within.
    fn counted_in(&self, element: &Element) -> CountedIn {
        let pattern = self
            .last_pattern
            .as_ref()
            .filter(|(location, _)| *location == element.location)
            .and_then(|(_, pattern)| pattern.clone());
        CountedIn {
            location: element.location,
            pattern,
        }
    }

    /// Restarts a counter within a chapter with the number `values`, and
    /// with it the counters counted within its own elements, of which the
    /// chapter has none yet.
    /// `started` holds the counters restarted with it already, in case
    /// declarations count two within each other.
    fn start_within(
        &mut self,
        name: EcoString,
        values: EcoVec<u64>,
        chapter: CountedIn,
        started: &mut Vec<EcoString>,
    ) {
        started.push(name.clone());
        let text = shown(chapter.pattern.as_ref(), &values);
        let within = |pattern| within_chapter(pattern, values.len(), &text);
        let chaptered = |counter: &EcoString| self.chaptered.iter().any(|c| c.counter == *counter);
        let mut inner: Vec<(EcoString, Pattern)> = self
            .chaptered
            .iter()
            .filter(|c| c.within == name)
            .map(|c| (c.counter.clone(), within(c.pattern.as_ref())))
            .collect();
        inner.extend(
            self.within
                .iter()
                .filter(|d| counter_of(&d.within.element) == name && !chaptered(&d.counter))
                .map(|d| (d.counter.clone(), within(None))),
        );
        inner.retain(|(counter, _)| !started.contains(counter));
        for (name, pattern) in inner {
            let mut values = values.clone();
            values.push(0);
            let chapter = CountedIn {
                location: chapter.location,
                pattern: Some(pattern),
            };
            self.start_within(name, values, chapter, started);
        }
        let counter = self.counters.entry(name).or_default();
        *counter = Counter {
            prefix: values,
            values: Vec::new(),
            chapter: Some(chapter),
            restarts: counter.restarts + 1,
        };
    }

    /// Finds what the stylesheets count within what before the walk, so that
    /// the first chapter, like those after it, has a section 0 until its
    /// first section. A rule in the content alone is found as the walk
    /// reaches it.
    fn find_chapters(&mut self, root: &Element, node: &StyledNode) {
        let property = self.ids.counters_within;
        let declared = crate::style::cascade(self.db, self.build.base(self.db))
            .rules
            .iter()
            .flat_map(|rule| &rule.declarations)
            .any(|decl| decl.prop == property);
        if declared {
            self.find_chapters_in(root, node);
        }
    }

    fn find_chapters_in(&mut self, element: &Element, node: &StyledNode) {
        let names: Vec<EcoString> = match node.style.value(self.props, self.ids.counters_within) {
            None | Some(StyleValue::None) => Vec::new(),
            Some(StyleValue::Array(items)) => items.iter().filter_map(counter_name).collect(),
            Some(value) => counter_name(value).into_iter().collect(),
        };
        if !names.is_empty()
            && (is_builtin(&element.name, "math") || self.counted(&element.name).counter.is_some())
        {
            let own = counter_of(&element.name);
            for name in names {
                let Ok(name) = self.counter_key(&name) else {
                    continue;
                };
                let known = self.chaptered.iter().any(|c| c.counter == name);
                if known || self.cannot_count(&name, &own).is_some() {
                    continue;
                }
                self.chaptered.push(Chaptered {
                    counter: name,
                    within: own.clone(),
                    levels: heading_level(element),
                    pattern: self.pattern(&node.style),
                });
            }
        }
        for (child, child_node) in styled_children(element, node) {
            match child {
                Child::Element(child) => self.find_chapters_in(child, child_node),
                Child::Part(_, content) => {
                    let mut kids = StyledChildren::new(child_node);
                    for child in content_elements(content) {
                        if let Some(child_node) = kids.element(child) {
                            self.find_chapters_in(child, child_node);
                        }
                    }
                }
            }
        }
    }

    /// Restarts the counters declared `within` an element, with its values
    /// before theirs.
    fn restart_within(&mut self, element: &Element) {
        if self.within.is_empty() {
            return;
        }
        let own = self
            .out
            .numbers
            .last()
            .filter(|n| n.target.location == element.location);
        let values = own.map(|n| n.values.clone()).unwrap_or_default();
        // Where `counters-within` counts the element in a chapter, what is
        // declared within it shows its number whole.
        let chapter = own
            .filter(|n| n.chapter.is_some())
            .map(|_| self.counted_in(element));
        for decl in &self.within {
            if decl.within.element == element.name && fields_match(&decl.within, element) {
                let restarts = self.counters.get(&decl.counter).map_or(0, |c| c.restarts);
                self.counters.insert(
                    decl.counter.clone(),
                    Counter {
                        prefix: values.clone(),
                        values: Vec::new(),
                        chapter: chapter.clone(),
                        restarts: restarts + 1,
                    },
                );
            }
        }
    }

    /// The counter a name in `counter-reset` or `counters-within` names: a built-in one, or that
    /// of an element a component declares with one, named qualified or not.
    /// An unqualified name resolves as element names do, through the
    /// lockfile's bindings (SPEC §3.6). Fails with the start of the warning's message.
    fn counter_key(&mut self, name: &str) -> Result<EcoString, EcoString> {
        // Margin figures count with the figures (D-81-5).
        if name == "marginfigure" {
            return Ok("figure".into());
        }
        if BUILTIN_COUNTERS.contains(&name) {
            return Ok(name.into());
        }
        let no_counter = || eco_format!("there is no counter `{name}`");
        let Some(written) = QualifiedName::new(name) else {
            return Err(no_counter());
        };
        let Some(host) = component_host(self.db, self.build.project(self.db)).as_ref() else {
            return Err(no_counter());
        };
        let qualified = match host.element(&written) {
            Ok(resolved) => QualifiedName::qualified(
                resolved.component.manifest.namespace(),
                resolved.item.name.clone(),
            ),
            Err(error) => {
                return Err(match error.reason {
                    Reason::Ambiguous(_) | Reason::StaleBinding(_) => eco_format!("{error}"),
                    _ => no_counter(),
                });
            }
        };
        if self.counted(&qualified).counter.is_none() {
            return Err(no_counter());
        }
        Ok(qualified.to_string().into())
    }

    /// Sets the marker of an element: its number before its content, a
    /// figure's word and number before its caption, or the string of its
    /// `marker`.
    fn marker(&mut self, element: &Element, node: &StyledNode, numbered: bool, counted: &Counted) {
        let style = &node.style;
        let figure =
            is_builtin(&element.name, "figure") || is_builtin(&element.name, "marginfigure");
        let part = figure.then(|| Name::new("caption").expect("an identifier"));
        let text = match style.value(self.props, self.ids.marker) {
            Some(StyleValue::None) => return,
            Some(StyleValue::Str(text)) => eco_format!("{text}{NBSP}"),
            _ => {
                // Equations are numbered by maths layout, at the line.
                if !numbered || is_builtin(&element.name, "math") {
                    return;
                }
                let Some(number) = self.out.numbers.last().and_then(|n| n.number.clone()) else {
                    return;
                };
                if figure {
                    let lang = self.lang(style);
                    // A caption starts a sentence: `Rys. 1: ..`.
                    match self.word(&element.name, counted, &lang) {
                        Some((word, _)) => eco_format!("{}{NBSP}{number}: ", capitalise(&word)),
                        None => eco_format!("{number}: "),
                    }
                } else {
                    eco_format!("{number}{NBSP}")
                }
            }
        };
        if figure && !matches!(element.field("caption"), Some(Value::Content(_))) {
            return;
        }
        // A marker its part leaves out (D-2050-1): text in a line keeps no
        // space, so the modes that would keep one leave it out too.
        let owner = match &part {
            None => Some(node),
            Some(part) => node
                .children
                .iter()
                .find(|child| matches!(&child.name, NodeName::Part(name) if name == part)),
        };
        if owner.is_some_and(|owner| {
            let marker = owner.marker_style();
            *marker != owner.style && !is_shown(marker, self.props)
        }) {
            return;
        }
        self.out.markers.push(Marker {
            location: element.location,
            text,
            part,
        });
    }

    /// Resolves the references, once every label is known. A reference
    /// in another's supplement comes after it, so where a supplement holds
    /// one, the references are first resolved from the last to the first
    /// without reporting anything, for the supplements' text (#495); then
    /// in document order.
    fn references(&mut self) {
        let refs = std::mem::take(&mut self.refs);
        let mut texts: HashMap<Location, EcoString> = HashMap::new();
        if refs
            .iter()
            .any(|r| r.written.as_ref().is_some_and(|(c, _)| holds_ref(c)))
        {
            for r in refs.iter().rev() {
                let (reference, _) = self.reference(r.clone(), &texts, true);
                texts.insert(reference.location, reference.text);
            }
        }
        let mut resolved = Vec::with_capacity(refs.len());
        let mut nested = EcoVec::new();
        for r in refs {
            let written = r.written.clone().filter(|(c, _)| holds_ref(c));
            let (reference, supplement) = self.reference(r, &texts, false);
            if let (Some((content, format)), Some(text)) = (written, supplement) {
                nested.push(Nested {
                    index: resolved.len(),
                    content,
                    format,
                    text,
                });
            }
            resolved.push(reference);
        }
        self.out.nested = nested;
        self.measuring = false;
        self.out.references = resolved.into_iter().collect();
    }

    /// Resolves a reference, its supplement's nested references showing
    /// the text in `texts`, and gives its supplement's text. Reports
    /// nothing when `silent`.
    fn reference(
        &mut self,
        mut r: PendingRef,
        texts: &HashMap<Location, EcoString>,
        silent: bool,
    ) -> (Reference, Option<EcoString>) {
        if let Some((content, format)) = &r.written {
            let quotes = |at: &TextPlace<'_>| languages(self.db, self.build).quotes(at);
            let (text, no_alt) =
                supplement_text(content, r.location, *format, texts, &self.out, &quotes);
            r.supplement = Some(text);
            if !silent && !r.quiet {
                for span in no_alt {
                    self.report_once(
                        eco_format!("image-without-alt:{span:?}"),
                        query::image_without_alt(span),
                    );
                }
            }
        }
        // A reference in measured content also sees the labels there.
        let labelled = self.out.label(&r.label).cloned().or_else(|| {
            self.measured_labels
                .iter()
                .find(|l| r.quiet && l.label == r.label)
                .cloned()
        });
        let mut page = r.page.then(|| self.page_word(&r));
        self.measuring = r.quiet || silent;
        let (target, text) = match labelled {
            None => {
                if !r.quiet && !silent {
                    self.missing(&r);
                }
                (None, EcoString::from(UNRESOLVED))
            }
            // In a deck, a page-number reference shows a slide, or its
            // normal form (D-1447-1).
            Some(labelled) if page.is_some() && self.slide_numbers.is_some() => {
                page = None;
                (
                    Some(labelled.target),
                    self.deck_page_reference(&r, &labelled),
                )
            }
            // The page is set once a pass has measured it.
            Some(labelled) if page.is_some() => (Some(labelled.target), UNRESOLVED.into()),
            Some(labelled) => (Some(labelled.target), self.reference_text(&r, &labelled)),
        };
        let reference = Reference {
            location: r.location,
            label: r.label,
            target,
            text,
            page,
            span: r.span,
        };
        (reference, r.supplement)
    }

    /// The text of a reference to a label that names something.
    fn reference_text(&mut self, r: &PendingRef, labelled: &Labelled) -> EcoString {
        let number = self.out.number(labelled.target).cloned();
        if number.is_none() && is_builtin(&labelled.element, "section") {
            self.report(
                Diagnostic::warning(
                    r.span,
                    eco_format!(
                        "`<{}>` names a section that shows no heading here, so the reference \
                         has no number to show",
                        r.label
                    ),
                )
                .with_hint(
                    "a written section is referred to as the heading it starts with: this one \
                     starts with none, or this variant leaves its heading out",
                ),
            );
            return UNRESOLVED.into();
        }
        let Some(number) = number else {
            self.report(
                Diagnostic::warning(
                    r.span,
                    eco_format!(
                        "`<{}>` names {}, which is not numbered, so the reference has no number to show",
                        r.label,
                        a_element(&labelled.element)
                    ),
                )
                .with_hint(
                    "refer to a heading, figure, equation, note or item of a `+` list, \
                     which are numbered",
                ),
            );
            return UNRESOLVED.into();
        };
        let style = self.styles.get(&labelled.target.location).cloned();
        // The pattern the target was numbered with: an item's own, or its
        // enum's (#325).
        let pattern = self.patterns.get(&labelled.target.location);
        let shown = shown(pattern, &number.values);
        let number_only = matches!(
            style.as_ref().and_then(|s| s.value(self.props, self.ids.ref_format)),
            Some(StyleValue::Keyword(k)) if k.as_str() == "number"
        );
        if let Some(supplement) = &r.supplement {
            return if supplement.is_empty() {
                shown
            } else {
                eco_format!("{supplement}{NBSP}{shown}")
            };
        }
        if number_only {
            return shown;
        }
        let counted = self.counted(&labelled.element);
        match self.word(&labelled.element, &counted, &r.lang) {
            Some((word, true)) => eco_format!("{word}{NBSP}({shown})"),
            Some((word, false)) => eco_format!("{word}{NBSP}{shown}"),
            None => shown,
        }
    }

    /// The text of a page-number reference in a deck (D-1447-1): its
    /// target's slide after its word, or, for a target on no slide, the
    /// reference's normal form, with a warning.
    fn deck_page_reference(&mut self, r: &PendingRef, labelled: &Labelled) -> EcoString {
        let slide = self
            .slide_numbers
            .as_ref()
            .and_then(|slides| slides.get(&labelled.target.location))
            .copied();
        if let Some(slide) = slide {
            let word = match &r.supplement {
                Some(supplement) => supplement.clone(),
                None => locale::word(&r.lang, "slide")
                    .map(|w| w.text.into())
                    .unwrap_or_default(),
            };
            return if word.is_empty() {
                eco_format!("{slide}")
            } else {
                eco_format!("{word}{NBSP}{slide}")
            };
        }
        // The normal form, as `form: "normal"` writes it: the supplement,
        // written for a page, is left out.
        let normal = PendingRef {
            supplement: None,
            page: false,
            ..r.clone()
        };
        let text = self.reference_text(&normal, labelled);
        self.report(
            Diagnostic::warning(
                r.span,
                eco_format!(
                    "`<{}>` is on no slide, so this page reference in a deck shows \
                     the reference's normal form, `{text}`",
                    r.label
                ),
            )
            .with_code(PAGE_REF_OFF_SLIDES)
            .with_hint(
                "a deck has slides, not pages: a page reference shows the slide its \
                 target stands on; refer to it without `form: \"page\"` to say so plainly",
            ),
        );
        text
    }

    /// The word before the page number of a page-number reference: its
    /// supplement, or the reference word for a page in its language.
    fn page_word(&self, r: &PendingRef) -> EcoString {
        if let Some(supplement) = &r.supplement {
            return supplement.clone();
        }
        locale::word(&r.lang, "page")
            .map(|w| w.text.into())
            .unwrap_or_default()
    }

    /// Notes the labels in an element left out, and its name.
    fn left_out_labels(&mut self, element: &Element) {
        let mut labels = HashSet::new();
        collect_labels(element, &mut labels);
        for label in labels {
            self.left_out_labels
                .entry(label)
                .or_insert_with(|| element.name.clone());
        }
    }

    /// Reports a reference to a label that no element of the build has.
    fn missing(&mut self, r: &PendingRef) {
        if let Some(name) = self.left_out_labels.get(&r.label) {
            // A footnote's words are as they were before other notes were
            // left out too (D-350-1).
            let (what, hint) = if is_builtin(name, "footnote") {
                (
                    EcoString::from("a footnote"),
                    EcoString::from("give the footnote its text, or remove the reference"),
                )
            } else {
                (
                    a_element(name),
                    eco_format!(
                        "put the `{name}` after the reference that holds it, or remove this reference"
                    ),
                )
            };
            diag::report(
                self.db,
                Diagnostic::warning(
                    r.span,
                    eco_format!(
                        "`<{}>` is in {what} that is left out, so the reference has nothing to \
                         refer to",
                        r.label
                    ),
                )
                .with_hint(hint),
            );
            return;
        }
        if let Some(hidden) = self.hidden(&r.label) {
            let project = self.build.project(self.db);
            let strict = project.manifest(self.db).formatting.mode.v
                == crate::project::FormattingMode::Strict;
            let message = eco_format!(
                "`<{}>` names {} that {} does not show, so the reference has nothing to refer to",
                r.label,
                a_element(&hidden),
                match self.build.variant(self.db) {
                    Some(variant) => eco_format!("variant `{variant}`"),
                    None => "the document".into(),
                },
            );
            let diagnostic = if strict {
                Diagnostic::error(r.span, message)
            } else {
                Diagnostic::warning(r.span, message)
            };
            diag::report_shown(
                self.db,
                self.build,
                diagnostic.with_code("reference-hidden").with_hint(
                    "show the element in this variant, or hide the reference with it, as in \
                     `#in-variant(\"markscheme\")[see @label]`",
                ),
            );
            return;
        }
        let labels: Vec<&str> = self.out.labels.iter().map(|l| l.label.as_str()).collect();
        let diagnostic = Diagnostic::warning(
            r.span,
            eco_format!(
                "no element has the label `<{}>`, so the reference has nothing to refer to",
                r.label
            ),
        );
        let diagnostic = match folio_component::suggest(&r.label, &labels) {
            Some(close) => diagnostic.with_hint(eco_format!("did you mean `<{close}>`?")),
            None => diagnostic
                .with_hint("label the element the reference means, such as `= Forces <forces>`"),
        };
        diag::report(self.db, diagnostic);
    }

    /// The name of the element with a label that the variant does not
    /// show (SPEC §4.5): one that its document tree has but Select left
    /// out. `None` if no element of the document tree has the label.
    fn hidden(&self, label: &str) -> Option<QualifiedName> {
        fn find(element: &Element, label: &str) -> Option<QualifiedName> {
            if element.label.as_deref() == Some(label) {
                return Some(element.name.clone());
            }
            element.fields.iter().find_map(|(_, value)| match value {
                Value::Content(content) => content.nodes().iter().find_map(|node| match node {
                    Node::Element(child) => find(child, label),
                    _ => None,
                }),
                _ => None,
            })
        }
        let project = self.build.project(self.db);
        let doc = document(
            self.db,
            project,
            self.build.variant(self.db).clone(),
            self.build.version(self.db).clone(),
        )
        .as_ref()?;
        find(&doc.root, label)
    }

    /// Whether the footnote at `location` is empty as written, in the
    /// document tree before the variant's selection (SPEC §6.2). The
    /// footnotes empty as written are found once per walk.
    fn written_empty(&mut self, location: Location) -> bool {
        fn find(element: &Element, out: &mut HashSet<Location>) {
            if is_builtin(&element.name, "footnote") && empty_footnote(element) {
                out.insert(element.location);
            }
            for (_, value) in element.fields.iter() {
                if let Value::Content(content) = value {
                    for node in content.nodes() {
                        if let Node::Element(child) = node {
                            find(child, out);
                        }
                    }
                }
            }
        }
        if self.written_empty.is_none() {
            let project = self.build.project(self.db);
            let mut empty = HashSet::new();
            if let Some(doc) = document(
                self.db,
                project,
                self.build.variant(self.db).clone(),
                self.build.version(self.db).clone(),
            )
            .as_ref()
            {
                find(&doc.root, &mut empty);
            }
            self.written_empty = Some(empty);
        }
        self.written_empty
            .as_ref()
            .is_some_and(|empty| empty.contains(&location))
    }

    /// The reference word of an element in a language, and whether its
    /// number is set in brackets, or `None` if it has
    /// no reference key.
    fn word(
        &mut self,
        name: &QualifiedName,
        counted: &Counted,
        lang: &Lang,
    ) -> Option<(EcoString, bool)> {
        let key = if is_builtin(name, "math") {
            "equation"
        } else {
            counted.ref_key.as_ref()?.as_str()
        };
        if name.namespace.is_none() {
            return locale::word(lang, key).map(|w| (w.text.into(), w.brackets));
        }
        let host = component_host(self.db, self.build.project(self.db)).as_ref()?;
        let component = host.element(name).ok()?.component;
        locale::component_word(component, lang, key).map(|w| (w.text.into(), w.brackets))
    }

    /// The pattern of a style's `numbering`, if it is not `none`.
    fn pattern(&self, style: &ComputedStyle) -> Option<Pattern> {
        match style.value(self.props, self.ids.numbering) {
            Some(StyleValue::Str(text)) => Some(Pattern::parse(text)),
            _ => None,
        }
    }

    /// The language text in a style is set in.
    fn lang(&self, style: &ComputedStyle) -> Lang {
        match style.value(self.props, self.ids.lang) {
            Some(StyleValue::Str(tag)) => {
                Lang::new(tag).unwrap_or_else(|| self.default_lang.clone())
            }
            _ => self.default_lang.clone(),
        }
    }

    /// Takes an instance of a component's reference-text element, such as
    /// a citation or a bibliography, to set once the whole tree is walked
    /// (D-1586-1).
    fn take_reference_text(&mut self, element: &Element) {
        if self.quiet {
            return;
        }
        let Some((decl, _)) = self.reference_elements.get(&element.name) else {
            return;
        };
        self.pending_references.push(reference::Pending {
            decl,
            instance: crate::eval::instance_view(element),
            span: element.span,
            measured: self.measuring,
        });
    }

    /// Sets the text of the components' reference-text elements, in the
    /// language and with the property values of the document's root.
    fn references_text(&mut self, root: &ComputedStyle) {
        self.out.reference_elements = self.reference_elements.names();
        if self.reference_elements.is_empty() {
            return;
        }
        let lang = self.lang(root);
        let (texts, lists) = reference::resolve(
            self.db,
            self.build,
            &self.reference_elements,
            &self.pending_references,
            root,
            self.props,
            lang.as_str(),
        );
        self.out.reference_texts = texts;
        self.out.reference_lists = lists;
    }

    /// What the walk needs of an element's schema.
    fn counted(&mut self, name: &QualifiedName) -> Counted {
        if let Some(counted) = self.schemas.get(name) {
            return counted.clone();
        }
        let schema = schema(self.db, self.build.project(self.db), name);
        let counted = Counted {
            counter: schema.and_then(|s| s.counter.clone()),
            ref_key: schema.and_then(|s| s.ref_key.clone()),
        };
        self.schemas.insert(name.clone(), counted.clone());
        counted
    }

    fn report(&self, diagnostic: Diagnostic) {
        if !self.quiet && !self.measuring {
            diag::report(self.db, diagnostic);
        }
    }

    fn report_once(&mut self, key: EcoString, diagnostic: Diagnostic) {
        if !self.quiet && !self.measuring && self.reported.insert(key) {
            diag::report(self.db, diagnostic);
        }
    }
}

/// Whether a footnote holds nothing to show: no body, or one of spaces,
/// breaks and empty text only, in paragraphs or not (SPEC §7.8, D-350-1).
/// Such a footnote is left out: it takes no number, and the text stage
/// sets no marker for it.
pub(crate) fn empty_footnote(element: &Element) -> bool {
    match element.field(folio_component::BODY) {
        Some(Value::Content(body)) => shows_nothing(body),
        _ => true,
    }
}

/// Whether content shows nothing: spaces, breaks, text of white space, and
/// paragraphs of those.
fn shows_nothing(content: &Content) -> bool {
    content.nodes().iter().all(|node| match node {
        Node::Space(_) | Node::Linebreak(_) | Node::Parbreak(_) => true,
        Node::Text { text, .. } => text.trim().is_empty(),
        Node::Slot(slot) => shows_nothing(&slot.body),
        Node::Rule(_) => true,
        Node::Element(element) if is_builtin(&element.name, "paragraph") => {
            match element.field(folio_component::BODY) {
                Some(Value::Content(body)) => shows_nothing(body),
                _ => true,
            }
        }
        _ => false,
    })
}

/// Whether the variant replaces the content of the element of a styled
/// node, or of one of its parts, as Select does (SPEC §6.3): `hidden`,
/// `space` and a placeholder of a text. Its label's name then
/// reaches no output (D-606-1). `display` is the property's id.
pub fn replaces(node: &StyledNode, props: &Properties, display: PropId) -> bool {
    let own = match node.style.value(props, display) {
        Some(StyleValue::Keyword(mode)) => matches!(mode.as_str(), "hidden" | "space"),
        Some(StyleValue::Call(name, args)) => {
            name.as_str() == "placeholder" && matches!(&args[..], [StyleValue::Str(_)])
        }
        _ => false,
    };
    // Its parts, and theirs: a part is the element's however deep. Its
    // marker is none of its content.
    own || node.children.iter().any(|child| {
        matches!(&child.name, NodeName::Part(name) if name.as_str() != crate::style::MARKER_PART)
            && replaces(child, props, display)
    })
}

/// The text of a reference's supplement (SPEC §4.5), as an outline's
/// title reads content ([`query::plain_title`]): a nested reference shows
/// its text, from `texts`, a citation its text, a formula its reading, and
/// notes and floats, which Resolve leaves out with a warning (D-350-1,
/// D-495-1), nothing, the spaces around them making one. A number a
/// script shows is written in `format`, and a quotation mark as `quotes`
/// gives those of its place, for the reference at `location`. Also gives the images without
/// `alt` text it shows nothing for.
fn supplement_text(
    content: &Content,
    location: Location,
    format: NumberFormat,
    texts: &HashMap<Location, EcoString>,
    resolution: &Resolution,
    quotes: &dyn Fn(&TextPlace<'_>) -> folio_text::Quotes,
) -> (EcoString, Vec<Span>) {
    let shown = |element: &Element| {
        if let Some(text) = resolution.reference_text(element) {
            return Some(text.into());
        }
        is_builtin(&element.name, "ref").then(|| {
            texts
                .get(&element.location)
                .cloned()
                .unwrap_or_else(|| UNRESOLVED.into())
        })
    };
    let reader = query::TitleReader {
        shown: &shown,
        number: format,
        quotes,
    };
    let at = TextPlace::new(location, "supplement");
    query::plain_title(content.nodes(), &at, &reader)
}

/// Whether content holds a reference, at any depth.
fn holds_ref(content: &Content) -> bool {
    content.nodes().iter().any(|node| match node {
        Node::Element(element) => {
            is_builtin(&element.name, "ref")
                || element.fields.iter().any(|(_, value)| match value {
                    Value::Content(inner) => holds_ref(inner),
                    _ => false,
                })
        }
        Node::Slot(slot) => holds_ref(&slot.body),
        _ => false,
    })
}

/// The labels of an element and of every element inside it.
fn collect_labels(element: &Element, out: &mut HashSet<EcoString>) {
    if let Some(label) = &element.label {
        out.insert(label.clone());
    }
    // The labels of a display's lines.
    if let Some(Value::Math(formula)) = element.field("tree") {
        for line in formula.lines() {
            if let Some(label) = &line.label {
                out.insert(label.name.clone());
            }
        }
    }
    for (_, value) in element.fields.iter() {
        if let Value::Content(content) = value {
            for node in content.nodes() {
                match node {
                    Node::Element(child) => collect_labels(child, out),
                    Node::Slot(slot) => {
                        for node in slot.body.nodes() {
                            if let Node::Element(child) = node {
                                collect_labels(child, out);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

/// A number as a reference shows it: formatted by the pattern its element
/// was numbered with, without the pattern's text before and after. An
/// element without a pattern, or with one that shows no values, still has
/// its counter's values, shown as `1.1` would.
fn shown(pattern: Option<&Pattern>, values: &[u64]) -> EcoString {
    match pattern.filter(|p| p.counts()) {
        Some(pattern) => pattern.format_trimmed(values),
        None => Pattern::parse("1.1").format(values),
    }
}

/// The pattern of what is counted within a chapter whose number, of so many
/// levels, shows as `text`: its own, or one as `1.1` without one that counts.
fn within_chapter(own: Option<&Pattern>, levels: usize, text: &str) -> Pattern {
    match own.filter(|p| p.counts()) {
        Some(own) => own.within(levels, text),
        None => Pattern::parse("1.1").within(levels, text),
    }
}

/// The counter of a counted element: margin figures count with the figures
/// (D-81-5), and a formula is counted by `equation`.
fn counter_of(element: &QualifiedName) -> EcoString {
    if is_builtin(element, "marginfigure") {
        "figure".into()
    } else if is_builtin(element, "math") {
        "equation".into()
    } else {
        element.to_string().into()
    }
}

/// The level of a heading; 1 for any other element.
fn heading_level(element: &Element) -> usize {
    match element.field("level") {
        Some(Value::Int(n)) if is_builtin(&element.name, "heading") => {
            usize::try_from(*n).unwrap_or(1).clamp(1, 64)
        }
        _ => 1,
    }
}

/// The names of the built-in counters that `counter-reset` and
/// `counters-within` can name.
const BUILTIN_COUNTERS: &[&str] = &["heading", "figure", "footnote", "sidenote", "equation"];

/// A word with its first letter in upper case, to start a sentence.
fn capitalise(word: &str) -> EcoString {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => EcoString::new(),
    }
}

/// The name of a counter in a value of `counter-reset` or
/// `counters-within`.
fn counter_name(value: &StyleValue) -> Option<EcoString> {
    match value {
        StyleValue::Keyword(name) => Some(name.as_str().into()),
        StyleValue::Str(name) => Some(name.clone()),
        _ => None,
    }
}

/// Whether an element has the field values a `within` asks for.
fn fields_match(within: &Within, element: &Element) -> bool {
    within
        .fields
        .iter()
        .all(|(name, want)| match (element.field(name.as_str()), want) {
            (Some(Value::Int(a)), StyleValue::Int(b)) => a == b,
            (Some(Value::Bool(a)), StyleValue::Bool(b)) => a == b,
            (Some(Value::Str(a)), StyleValue::Str(b)) => a == b,
            (Some(Value::Str(a)), StyleValue::Keyword(b)) => a.as_str() == b.as_str(),
            _ => false,
        })
}

/// An element's name with its article, for messages: `a heading`, `an
/// emph`.
fn a_element(name: &QualifiedName) -> EcoString {
    let text = name.to_string();
    let vowel = text.chars().next().is_some_and(|c| "aeiou".contains(c));
    eco_format!("{} `{text}`", if vowel { "an" } else { "a" })
}

/// Whether an element is the built-in element of a name.
fn is_builtin(name: &QualifiedName, builtin: &str) -> bool {
    name.namespace.is_none() && name.name.as_str() == builtin
}

/// Whether a `ref` element refers to its target's page rather than its
/// number.
fn is_page_form(element: &Element) -> bool {
    matches!(element.field("form"), Some(Value::Str(form)) if form.as_str() == "page")
}

/// Whether an element is a list, whose `numbering` its items take.
fn is_list(name: &QualifiedName) -> bool {
    ["list", "enum", "terms"]
        .iter()
        .any(|list| is_builtin(name, list))
}

/// The heading a written section starts with, and its styled node, as the
/// variant shows them: what a reference to the section's label names
/// (SPEC §4.2, #1251).
fn adopted_heading<'a>(
    element: &'a Element,
    node: &'a StyledNode,
) -> Option<(&'a Element, &'a StyledNode)> {
    if !is_builtin(&element.name, "section") {
        return None;
    }
    let Some(Value::Content(body)) = element.field(folio_component::BODY) else {
        return None;
    };
    let first = body
        .nodes()
        .iter()
        .find(|n| !matches!(n, Node::Rule(_) | Node::Space(_) | Node::Parbreak(_)))?;
    let Node::Element(heading) = first else {
        return None;
    };
    if !is_builtin(&heading.name, "heading") {
        return None;
    }
    let heading_node = node
        .children
        .iter()
        .find(|child| child.location == heading.location)?;
    Some((heading, heading_node))
}
