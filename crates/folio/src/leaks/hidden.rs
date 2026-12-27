//! What a variant does not show: its instances, text nodes and passages.

use std::collections::{HashMap, HashSet};

use ecow::{EcoString, EcoVec};
use folio_component::{Location, Name, SourceRef};
use folio_core::db::{Build, Db};
use folio_core::eval::{Content, Element, Node, Value};
use folio_core::model::document;
use folio_core::pipeline::selected_root;
use folio_core::resolve::replaces;
use folio_core::span_map::source_ref;
use folio_core::style::{NodeName, PropId, Properties, Styled, StyledNode};
use folio_syntax::Span;

use super::fields::{
    apart, contents, replaced_field_names, shown_field, shown_field_names, shown_fields,
};
use super::provenance::{is_check, is_grid};

/// What a variant does not show: the element instances and text nodes,
/// and the text they hold.
#[derive(Debug, Default)]
pub(crate) struct Hidden {
    /// The element instances the variant does not show.
    pub(super) locations: HashSet<Location>,
    /// The text nodes (and other nodes that give text, such as a `raw`
    /// element) of which the variant shows no instance.
    pub(super) sources: HashSet<SourceRef>,
    /// The instances the variant shows whose fields shown other than as
    /// content (a formula's tree, a code block's text, an image) a
    /// placeholder, `hidden` or `space` left out
    /// ([`replaced_field_names`]): their element is kept, as a space or a
    /// placeholder, but nothing drawn from those fields may reach the
    /// output (#564). A code block's glyphs name its own node, as a
    /// placeholder's do, so only the text search finds them.
    pub(super) emptied: HashSet<Location>,
    /// The text of what the variant does not show, in passages: each
    /// hidden element instance whole, and each run of hidden text in
    /// content shown.
    pub(super) passages: Vec<Passage>,
    /// The text of what the variant shows.
    pub(super) shown: String,
    /// The nodes the variant shows: its elements and text nodes. The nodes
    /// inside a formula are never among them.
    pub(super) shown_sources: HashSet<SourceRef>,
    /// The text of each text node the variant shows: one for each instance
    /// whose text differs, as in a loop.
    pub(super) shown_texts: HashMap<SourceRef, Vec<EcoString>>,
    /// The shown elements whose text is worked out from the numbering
    /// group's common tree, which other variants' content is in: `#total`
    /// and components' aggregates. What they draw is not counted as shown.
    pub(super) common: HashSet<SourceRef>,
    /// The instances the variant keeps but whose content it replaces,
    /// shown as `hidden`, `space` or a placeholder (SPEC §6.3):
    /// their label's name, which may tell what they held, reaches no
    /// output, so no named destination may stand at one (D-606-1).
    pub(super) replaced: HashSet<Location>,
    /// The labels of the instances of [`Hidden::replaced`], which no
    /// destination or link may name.
    pub(super) replaced_labels: HashSet<EcoString>,
    /// Whether the tree walked is the variant's own document tree, the
    /// only one whose fields Select left out of the variant's (another
    /// variant may give an element a field that this one never had).
    pub(super) own: bool,
    /// Whether the walk is inside a live region's small multiples that the
    /// variant does not show: their elements are copies, judged by the
    /// text they hold, not by their locations (#1498).
    pub(super) in_grid: bool,
}

/// A passage of hidden text ([`Hidden::passages`]).
#[derive(Debug, Clone)]
pub(super) struct Passage {
    /// The node the passage starts at, or for a node with no span (text
    /// with no node, a paragraph), the innermost element around it that has
    /// one.
    pub(super) at: Span,
    /// The passage's text.
    pub(super) text: EcoString,
    /// Where the nodes its text comes from start in it, in order: each
    /// text node, or for text with no node and the fields an element shows
    /// other than as content, the innermost element with a span. A leak is
    /// reported at the node of the first word it quotes (#548), narrowed to
    /// the words where the node is a text node (#678).
    pub(super) marks: Vec<Mark>,
}

/// Where the text of a node starts in a passage ([`Passage::marks`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Mark {
    /// The byte the node's text starts at in the passage.
    pub(super) start: usize,
    /// For a text node, the byte its text ends at; `None` for an element,
    /// whose text in the passage is not the text of its node.
    pub(super) end: Option<usize>,
    /// The node.
    pub(super) node: Span,
    /// The outermost element instance around the node that the variant
    /// does not show, which hides it; detached for hidden text in content
    /// the variant shows.
    pub(super) instance: Span,
}

impl Passage {
    /// The mark of the node that the byte `offset` of the text comes from.
    pub(super) fn mark_at(&self, offset: usize) -> Mark {
        let i = self.marks.partition_point(|m| m.start <= offset);
        match i.checked_sub(1) {
            Some(i) => self.marks[i],
            None => Mark {
                start: 0,
                end: None,
                node: self.at,
                instance: Span::detached(),
            },
        }
    }
}

/// Hidden text as it is written, with the node each part comes from
/// ([`Passage::marks`]).
pub(super) struct Writing {
    text: String,
    marks: Vec<Mark>,
    /// The hidden instance being written ([`Mark::instance`]).
    instance: Span,
}

impl Default for Writing {
    fn default() -> Self {
        Self {
            text: String::new(),
            marks: Vec::new(),
            instance: Span::detached(),
        }
    }
}

impl Writing {
    /// Notes that the text written next comes from the element `node`.
    fn mark(&mut self, node: Span) {
        let mark = Mark {
            start: self.text.len(),
            end: None,
            node,
            instance: self.instance,
        };
        let same =
            |last: &Mark| last.end.is_none() && (last.node, last.instance) == (node, mark.instance);
        if node.is_detached() || self.marks.last().is_some_and(same) {
            return;
        }
        self.marks.push(mark);
    }

    /// Writes the text of the text node `node`, or of text with no node
    /// within the element `within`.
    fn text(&mut self, node: Span, within: Span, text: &str) {
        if node.is_detached() {
            self.mark(within);
        } else {
            self.marks.push(Mark {
                start: self.text.len(),
                end: Some(self.text.len() + text.len()),
                node,
                instance: self.instance,
            });
        }
        self.text.push_str(text);
    }

    /// The passage of what was written, starting at `at`, if it holds
    /// anything but spaces.
    fn passage(self, at: Span) -> Option<Passage> {
        (!self.text.trim().is_empty()).then(|| Passage {
            at,
            text: self.text.into(),
            marks: self.marks,
        })
    }
}

/// The hidden passages already noted, which another variant's tree may
/// hold again: an element instance, or a run of text by the span it is
/// placed at ([`Hidden::passages`]) and its text.
pub(super) type Seen = HashSet<(Location, Span, EcoString)>;

/// What a variant shows: the element instances and the nodes of its
/// selected tree.
#[derive(Default)]
pub(super) struct Kept {
    locations: HashSet<Location>,
    sources: HashSet<SourceRef>,
    /// The text of each text node, as [`Hidden::shown_texts`].
    texts: HashMap<SourceRef, HashSet<EcoString>>,
    /// The fields Select leaves out of an element it empties
    /// ([`replaced_field_names`]) that the selected tree keeps, by
    /// instance.
    fields: HashSet<(Location, &'static str)>,
    /// Whether speaker notes are never shown, as in a handout, even where
    /// the selected tree keeps them (D-1014-4).
    no_speaker: bool,
    /// The plain fields that an instance's template shows only in nodes the
    /// variant hides (D-880-1).
    withheld: HashMap<Location, EcoVec<Name>>,
}

impl Kept {
    /// Notes a node the variant shows. Text with no node (a placeholder's,
    /// or text a script joins with `+`) all shares
    /// [`SourceRef::DETACHED`], which is never counted as shown: such text
    /// is told shown or hidden by its text alone ([`Kept::texts`], #631).
    fn source(&mut self, source: SourceRef) {
        if !source.is_detached() {
            self.sources.insert(source);
        }
    }

    /// Whether a text node of `source` with the text `text` is one the
    /// variant does not show: its node is not shown, or is shown only with
    /// other text. Text with no node is judged by its text alone.
    fn hides(&self, source: SourceRef, text: &EcoString) -> bool {
        let other = |texts: &HashSet<EcoString>| !texts.contains(text);
        if source.is_detached() {
            return self.texts.get(&source).is_none_or(other);
        }
        !self.sources.contains(&source) || self.texts.get(&source).is_some_and(other)
    }
}

impl Hidden {
    /// What a build's variant does not show, or `None` when its document
    /// could not be styled.
    pub(crate) fn of(db: &dyn Db, build: Build<'_>) -> Option<Self> {
        let build = build.base(db);
        let shown = selected_root(db, build)?;
        // A handout shows no speaker notes, whatever its stylesheets say
        // (D-1014-4): those it shows are leaks.
        let mut kept = Kept {
            no_speaker: folio_core::pipeline::select(db, build)
                .as_ref()
                .is_some_and(|s| {
                    folio_core::variants::select::is_handout(&s.styled.properties, &s.styled.root)
                }),
            ..Kept::default()
        };
        let withheld = folio_core::pipeline::select(db, build)
            .as_ref()
            .map(|selected| &selected.withheld[..])
            .unwrap_or_default();
        for of in withheld {
            kept.withheld.insert(of.location, of.fields.clone());
        }
        let mut text = String::new();
        keep(shown, &mut kept, &mut text);
        // What the builds of a deck's samples show is the variant's too
        // (SPEC §10.6).
        for sample in folio_core::live::shown_samples(db, build) {
            if let Some(root) = selected_root(db, build.with_sample(db, sample)) {
                keep(root, &mut kept, &mut text);
            }
        }
        let mut hidden = Hidden {
            shown: text,
            ..Hidden::default()
        };
        let mut seen = HashSet::new();
        let mut walk = |root: &Element, hidden: &mut Hidden| {
            hidden.element(root, root.span, &kept, &mut seen);
        };
        // What Select leaves out of the variant's own tree.
        let project = build.project(db);
        let version = build.version(db).clone();
        if let Some(doc) =
            document(db, project, build.variant(db).clone(), version.clone()).as_ref()
        {
            hidden.own = true;
            walk(&doc.root, &mut hidden);
            hidden.own = false;
        }
        // What the other variants show.
        let manifest = project.manifest(db);
        for other in &manifest.variants {
            let name = &other.name.v;
            if Some(name) == build.variant(db).as_ref() {
                continue;
            }
            let target = other
                .targets
                .iter()
                .map(|t| t.v)
                .find(|&t| t == build.target(db))
                .or_else(|| other.targets.first().map(|t| t.v))
                .unwrap_or(build.target(db));
            let theirs = Build::versioned(db, project, target, Some(name.clone()), version.clone());
            if let Some(root) = selected_root(db, theirs) {
                walk(root, &mut hidden);
            }
        }
        // The words and plain fields in the nodes of templates it hides.
        for of in withheld {
            let texts = of.text.iter().filter(|text| !text.trim().is_empty());
            hidden.passages.extend(texts.map(|text| Passage {
                at: of.span,
                text: text.clone(),
                marks: Vec::new(),
            }));
        }
        // Moved, not copied: nothing reads the set once the trees are
        // walked.
        hidden.shown_sources = kept.sources;
        hidden.shown_texts = kept
            .texts
            .iter()
            .map(|(&source, texts)| {
                // In a fixed order, as an instance's glyphs follow one by
                // its place.
                let mut texts: Vec<EcoString> = texts.iter().cloned().collect();
                texts.sort();
                (source, texts)
            })
            .collect();
        let host = folio_core::db::component_host(db, project).as_ref();
        let aggregate = |element: &Element| match &element.name.namespace {
            None => element.name.name.as_str() == "total",
            Some(namespace) => host.is_some_and(|host| {
                host.components()
                    .find(|c| &c.manifest.namespace() == namespace)
                    .is_some_and(|c| c.aggregate_decl(element.name.name.as_str()).is_some())
            }),
        };
        common(shown, &aggregate, &mut hidden.common);
        if let Some(selected) = folio_core::pipeline::select(db, build).as_ref() {
            replaced(&selected.styled, &mut hidden.replaced);
        }
        // From the document tree, where a replaced formula still has the
        // labels of its lines.
        if !hidden.replaced.is_empty()
            && let Some(doc) =
                document(db, project, build.variant(db).clone(), version.clone()).as_ref()
        {
            labels(&doc.root, &hidden.replaced, &mut hidden.replaced_labels);
        }
        Some(hidden)
    }

    /// Whether the variant shows everything.
    pub(super) fn is_empty(&self) -> bool {
        self.locations.is_empty()
            && self.replaced.is_empty()
            && self.sources.is_empty()
            && self.emptied.is_empty()
            && self.passages.is_empty()
    }

    /// Notes what of an element the variant does not show; `seen` holds the
    /// hidden nodes already noted, which another variant's tree may hold
    /// again. `within` is the span of the innermost element around it that
    /// has one, which stands for an element with none, such as a paragraph.
    fn element(&mut self, element: &Element, within: Span, kept: &Kept, seen: &mut Seen) {
        // The renderings a live region's overflow check measures are
        // never drawn (SPEC §10.6).
        if is_check(element) {
            return;
        }
        // A region's small multiples that the variant does not show hold
        // copies of its renderings at the defaults and at its samples,
        // captioned with the inputs' values: their text is judged node by
        // node, as the renderings' own is, not as one passage, which would
        // run the captions of a cell into words the slide shows apart
        // (#1498). Text no rendering the variant shows holds stays hidden.
        if element.location != Location::DETACHED
            && !kept.locations.contains(&element.location)
            && (self.in_grid || is_grid(element))
        {
            self.locations.insert(element.location);
            let within = if element.span.is_detached() {
                within
            } else {
                element.span
            };
            let outer = std::mem::replace(&mut self.in_grid, true);
            for content in contents(element) {
                self.content(content, within, kept, seen);
            }
            self.in_grid = outer;
            return;
        }
        let within = if element.span.is_detached() {
            within
        } else {
            element.span
        };
        if element.location != Location::DETACHED && !kept.locations.contains(&element.location) {
            if seen.insert((element.location, element.span, EcoString::new())) {
                self.locations.insert(element.location);
                // An element with no span of its own names no instance:
                // `within` is a shown element's.
                let mut writing = Writing {
                    instance: element.span,
                    ..Writing::default()
                };
                self.all(element, within, kept, &mut writing);
                self.passages.extend(writing.passage(within));
            }
            return;
        }
        // Fields that a placeholder, `hidden` or `space` left out of
        // a shown element, such as a formula's.
        let dropped = |field: &'static str| {
            element.field(field).is_some() && !kept.fields.contains(&(element.location, field))
        };
        if self.own
            && element.location != Location::DETACHED
            && replaced_field_names(element).iter().any(|&f| dropped(f))
        {
            self.emptied.insert(element.location);
        }
        let mut removed = String::new();
        for &field in shown_field_names(element) {
            if dropped(field) {
                shown_field(element.field(field), &mut removed);
            }
        }
        if !removed.trim().is_empty() {
            let removed: EcoString = removed.into();
            if seen.insert((element.location, element.span, removed.clone())) {
                self.passages.push(Passage {
                    at: within,
                    text: removed,
                    marks: vec![Mark {
                        start: 0,
                        end: None,
                        node: within,
                        instance: Span::detached(),
                    }],
                });
            }
        }
        for content in contents(element) {
            self.content(content, within, kept, seen);
        }
    }

    /// Notes the hidden nodes of content of a shown element: runs of hidden
    /// text and hidden elements, each run a passage. `within` is the span of
    /// the innermost element around it that has one, where a run that
    /// starts at text with no node is placed (#631).
    fn content(&mut self, content: &Content, within: Span, kept: &Kept, seen: &mut Seen) {
        let mut run: Option<(Span, Writing)> = None;
        fn flush(run: &mut Option<(Span, Writing)>, hidden: &mut Hidden, seen: &mut Seen) {
            if let Some((at, writing)) = run.take()
                && let Some(passage) = writing.passage(at)
            {
                // Runs that start at one node, as in a loop, differ by text.
                if seen.insert((Location::DETACHED, at, passage.text.clone())) {
                    hidden.passages.push(passage);
                }
            }
        }
        for node in content.nodes() {
            match node {
                // Hidden text: of a node the variant does not show, or of
                // one it shows only with other text, as a loop's iteration
                // it leaves out, or text with no node that the variant does
                // not show (#631). Only the first is a hidden node: the
                // second's shown instances name the same, and the third
                // names none.
                Node::Text { text, span } if kept.hides(source_ref(*span), text) => {
                    let source = source_ref(*span);
                    if !source.is_detached() && !kept.sources.contains(&source) {
                        self.sources.insert(source);
                    }
                    let at = if span.is_detached() { within } else { *span };
                    let (_, writing) = run.get_or_insert_with(|| (at, Writing::default()));
                    writing.text(*span, within, text);
                }
                Node::Space(_) | Node::Linebreak(_) | Node::Parbreak(_) => {
                    if let Some((_, writing)) = &mut run {
                        writing.text.push(' ');
                    }
                }
                // A quotation mark is no letter, and splits no word.
                Node::Quote { .. } => {}
                // A hidden element joins the run of hidden text around it,
                // so that a sentence with emphasis or a formula in it is
                // searched whole.
                Node::Element(element)
                    if element.location != Location::DETACHED
                        && !kept.locations.contains(&element.location)
                        && !is_check(element)
                        && !self.in_grid
                        && !is_grid(element) =>
                {
                    self.locations.insert(element.location);
                    let at = if element.span.is_detached() {
                        within
                    } else {
                        element.span
                    };
                    let (_, writing) = run.get_or_insert_with(|| (at, Writing::default()));
                    writing.instance = element.span;
                    self.all(element, within, kept, writing);
                    writing.instance = Span::detached();
                }
                Node::Element(element) => {
                    flush(&mut run, self, seen);
                    self.element(element, within, kept, seen);
                }
                Node::Slot(slot) => {
                    flush(&mut run, self, seen);
                    self.content(&slot.body, within, kept, seen);
                }
                Node::Rule(_) => flush(&mut run, self, seen),
                Node::Text { .. } => flush(&mut run, self, seen),
            }
        }
        flush(&mut run, self, seen);
    }

    /// Notes everything of a hidden element, and writes its text. `within`
    /// is the span of the innermost element around it that has one.
    fn all(&mut self, element: &Element, within: Span, kept: &Kept, writing: &mut Writing) {
        let within = if element.span.is_detached() {
            within
        } else {
            element.span
        };
        if element.location != Location::DETACHED && !kept.locations.contains(&element.location) {
            self.locations.insert(element.location);
        }
        let own = source_ref(element.span);
        if !own.is_detached() && !kept.sources.contains(&own) {
            self.sources.insert(own);
        }
        let gap = apart(element);
        if gap {
            writing.text.push(' ');
        }
        writing.mark(within);
        shown_fields(element, &[], &mut writing.text);
        for content in contents(element) {
            self.all_content(content, within, kept, writing);
        }
        if gap {
            writing.text.push(' ');
        }
    }

    fn all_content(&mut self, content: &Content, within: Span, kept: &Kept, writing: &mut Writing) {
        for node in content.nodes() {
            match node {
                Node::Text { text: t, span } => {
                    let source = source_ref(*span);
                    if !source.is_detached() && !kept.sources.contains(&source) {
                        self.sources.insert(source);
                    }
                    writing.text(*span, within, t);
                }
                Node::Space(_) | Node::Linebreak(_) | Node::Parbreak(_) => writing.text.push(' '),
                Node::Element(element) => self.all(element, within, kept, writing),
                Node::Slot(slot) => self.all_content(&slot.body, within, kept, writing),
                Node::Quote { .. } | Node::Rule(_) => {}
            }
        }
    }
}

/// Notes the element instances of a selected styled tree whose content,
/// or a part of it, the variant replaces ([`Hidden::replaced`]).
pub(super) fn replaced(styled: &Styled, out: &mut HashSet<Location>) {
    fn walk(node: &StyledNode, props: &Properties, display: PropId, out: &mut HashSet<Location>) {
        if matches!(node.name, NodeName::Element(_)) && replaces(node, props, display) {
            out.insert(node.location);
        }
        for child in &node.children {
            walk(child, props, display, out);
        }
    }
    let props = &styled.properties;
    walk(&styled.root, props, props.builtin("display"), out);
    out.remove(&Location::DETACHED);
}

/// Notes the labels of the instances `of` in a tree and of everything
/// inside them, an equation's lines included: none of them has a
/// destination in the variant.
pub(super) fn labels(element: &Element, of: &HashSet<Location>, out: &mut HashSet<EcoString>) {
    fn walk(element: &Element, of: &HashSet<Location>, inside: bool, out: &mut HashSet<EcoString>) {
        let inside = inside || of.contains(&element.location);
        if inside {
            if let Some(label) = &element.label {
                out.insert(label.clone());
            }
            if let Some(Value::Math(formula)) = element.field("tree") {
                for line in formula.lines() {
                    if let Some(label) = &line.label {
                        out.insert(label.name.clone());
                    }
                }
            }
        }
        for content in contents(element) {
            for node in content.nodes() {
                match node {
                    Node::Element(child) => walk(child, of, inside, out),
                    Node::Slot(slot) => {
                        for node in slot.body.nodes() {
                            if let Node::Element(child) = node {
                                walk(child, of, inside, out);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    walk(element, of, false, out);
}

/// Notes what a variant's selected tree shows, and writes its text.
pub(super) fn keep(element: &Element, kept: &mut Kept, text: &mut String) {
    if kept.no_speaker && folio_core::model::is_speaker(&element.name) {
        return;
    }
    kept.locations.insert(element.location);
    kept.source(source_ref(element.span));
    for &field in replaced_field_names(element) {
        if element.field(field).is_some() {
            kept.fields.insert((element.location, field));
        }
    }
    let gap = apart(element);
    if gap {
        text.push(' ');
    }
    let withheld = kept.withheld.get(&element.location);
    shown_fields(element, withheld.map_or(&[][..], |names| &names[..]), text);
    for content in contents(element) {
        keep_content(content, kept, text);
    }
    if gap {
        text.push(' ');
    }
}

pub(super) fn keep_content(content: &Content, kept: &mut Kept, text: &mut String) {
    for node in content.nodes() {
        match node {
            Node::Text { text: t, span } => {
                kept.source(source_ref(*span));
                kept.texts
                    .entry(source_ref(*span))
                    .or_default()
                    .insert(t.clone());
                text.push_str(t);
            }
            Node::Space(_) | Node::Linebreak(_) | Node::Parbreak(_) => text.push(' '),
            Node::Element(element) => keep(element, kept, text),
            Node::Slot(slot) => keep_content(&slot.body, kept, text),
            Node::Quote { .. } | Node::Rule(_) => {}
        }
    }
}

/// Notes the elements of a tree that `aggregate` says take their text from
/// the common tree ([`Hidden::common`]).
pub(super) fn common(
    element: &Element,
    aggregate: &dyn Fn(&Element) -> bool,
    out: &mut HashSet<SourceRef>,
) {
    if aggregate(element) {
        out.insert(source_ref(element.span));
    }
    fn walk(content: &Content, aggregate: &dyn Fn(&Element) -> bool, out: &mut HashSet<SourceRef>) {
        for node in content.nodes() {
            match node {
                Node::Element(inner) => common(inner, aggregate, out),
                Node::Slot(slot) => walk(&slot.body, aggregate, out),
                _ => {}
            }
        }
    }
    for inner in contents(element) {
        walk(inner, aggregate, out);
    }
}
