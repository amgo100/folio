//! The content tree: what evaluating markup produces (SPEC §2.1).
//!
//! Content is a sequence of [`Node`]s: text, spaces and breaks, and
//! [`Element`] instances with typed fields. Markup produces built-in
//! elements with the names of SPEC §4.2 (`heading`, `strong`, `raw`,
//! `list-item`…); element calls produce instances of built-in or component
//! elements. Either way the instance is checked against its schema when it
//! is made, so its fields have their declared types and defaults. Grouping
//! inline content into paragraphs and list items into lists, and opening
//! sections at headings, belong to the document model
//! ([`crate::model`]), which reads this tree.

use std::fmt::{self, Debug, Formatter, Write};
use std::hash::{Hash, Hasher};

use ecow::{EcoString, EcoVec};
use folio_component::{ElementKind, Location, Name, QualifiedName};
use folio_syntax::{Span, SyntaxNode};

use super::value::{
    Dict, Equality, LazyHash, NODE, TooLong, Value, caches_hash, compare_once, hash_text,
    same_key_text, write_str_repr,
};
use crate::locate::Origin;
use crate::style::{Languages, TextPlace};

/// A sequence of content nodes.
///
/// It caches its depth ([`Content::depth`]), what its nodes hold
/// (`Content::placed_size`), and its hash when it holds content that holds
/// other content or is long. Equality, hashing and debug output are
/// those of its nodes.
#[derive(Clone, Default)]
pub struct Content {
    nodes: EcoVec<Node>,
    depth: u32,
    held: u64,
    hash: LazyHash,
}

impl Content {
    /// No content.
    pub fn new() -> Self {
        Self::default()
    }

    /// Content of one node.
    pub fn node(node: Node) -> Self {
        let (depth, held) = (node.depth(), node.held());
        Self {
            depth,
            held,
            nodes: EcoVec::from([node]),
            hash: LazyHash::new(caches_hash(depth, NODE.saturating_add(held))),
        }
    }

    /// The nodes, in order.
    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    /// How deeply the content nests: as deeply as its deepest node. Text,
    /// spaces and breaks are `0` deep, and an element or a slot one more
    /// than its deepest field or its body ([`Value::depth`]). Nested
    /// elements are therefore as deep as they nest: `strong[*x*]` is 2
    /// deep.
    pub fn depth(&self) -> u32 {
        self.depth
    }

    /// What placing the content costs, in the bytes counted against the
    /// memory limit: its nodes, their text, and what its elements hold,
    /// each as often as it occurs (D-1782-1). Content shares its parts, so
    /// it can hold far more than the memory it takes, but the stages after
    /// evaluation walk, copy and set it for each place. Cached, so this
    /// takes constant time.
    pub(crate) fn placed_size(&self) -> u64 {
        (NODE * self.len() as u64).saturating_add(self.held)
    }

    /// The number of nodes at the top level.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Whether there are no nodes.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// Appends the nodes of other content.
    pub(crate) fn extend(&mut self, other: Content) {
        if self.nodes.is_empty() {
            *self = other;
        } else {
            self.depth = self.depth.max(other.depth);
            self.held = self.held.saturating_add(other.held);
            self.nodes.extend(other.nodes);
            self.changed();
        }
    }

    /// Forgets the hash after a change.
    fn changed(&mut self) {
        self.hash.reset(self.caches_hash());
    }

    /// Whether the content caches its hash, and is compared once with other
    /// content ([`compare_once`]).
    fn caches_hash(&self) -> bool {
        caches_hash(self.depth, self.placed_size())
    }

    /// The element this content is, if it is one element.
    pub fn as_element(&self) -> Option<&Element> {
        match self.nodes.as_slice() {
            [Node::Element(element)] => Some(element),
            _ => None,
        }
    }

    /// Removes spaces at the end.
    pub(crate) fn trim_end_spaces(&mut self) {
        while matches!(self.nodes.last(), Some(Node::Space(_))) {
            self.nodes.pop();
            self.changed();
        }
    }

    /// The last element, skipping spaces, to attach a label to. Only its
    /// label may be changed, since the content caches its depth and what it holds. A number
    /// a script shows stands for its text, and takes no label.
    pub(crate) fn last_element_mut(&mut self) -> Option<&mut Element> {
        let index = self
            .nodes
            .iter()
            .rposition(|node| !matches!(node, Node::Space(_)))?;
        match &self.nodes[index] {
            Node::Element(element) if !is_script_value(element) => {}
            _ => return None,
        }
        self.changed();
        match &mut self.nodes.make_mut()[index] {
            Node::Element(element) => Some(element),
            _ => None,
        }
    }

    /// Its elements at the top level, to change. Only their locations may
    /// be changed, since the content caches its depth and what it holds.
    pub(crate) fn elements_mut(&mut self) -> impl Iterator<Item = &mut Element> {
        self.changed();
        self.nodes
            .make_mut()
            .iter_mut()
            .filter_map(|node| match node {
                Node::Element(element) => Some(element),
                _ => None,
            })
    }

    /// Whether two contents are equal but for the origins of their
    /// elements, as `==` compares content: the loop iteration or call that
    /// made content does not make it other content, though it gives its
    /// elements other locations.
    pub(crate) fn same_but_origins(&self, other: &Self) -> bool {
        if self.nodes.as_ptr() == other.nodes.as_ptr() && self.len() == other.len() {
            return true;
        }
        if self.len() != other.len() {
            return false;
        }
        compare_once(
            self.nodes.as_ptr() as usize,
            other.nodes.as_ptr() as usize,
            Equality::ButOrigins,
            || {
                self.nodes
                    .iter()
                    .zip(other.nodes.iter())
                    .all(|(a, b)| match (a, b) {
                        (Node::Element(a), Node::Element(b)) => {
                            a.name == b.name
                                && a.kind == b.kind
                                && same_label(a.label.as_ref(), b.label.as_ref())
                                && a.span == b.span
                                && a.location == b.location
                                && dicts_same_but_origins(&a.fields, &b.fields)
                        }
                        (Node::Slot(a), Node::Slot(b)) => {
                            a.parent == b.parent
                                && a.name == b.name
                                && a.span == b.span
                                && a.body.same_but_origins(&b.body)
                        }
                        (a, b) => a == b,
                    })
            },
        )
    }

    /// Whether the content holds an element whose origin meets `test` at
    /// the top level, or in a slot's body: where anchoring reaches.
    fn reaches(&self, test: &impl Fn(Origin) -> bool) -> bool {
        self.nodes.iter().any(|node| match node {
            Node::Element(element) => test(element.origin),
            Node::Slot(slot) => slot.body.reaches(test),
            _ => false,
        })
    }

    /// Changes the origins of the elements at the top level, and those of
    /// its slots' bodies, that meet `test`, copying nothing when none does.
    fn change_reached(
        &mut self,
        test: &impl Fn(Origin) -> bool,
        change: &impl Fn(Origin) -> Origin,
    ) {
        if self.reaches(test) {
            self.change_known(test, change);
        }
    }

    /// [`Content::change_reached`] of content known to hold an element
    /// that meets `test`, which it does not look for again.
    fn change_known(&mut self, test: &impl Fn(Origin) -> bool, change: &impl Fn(Origin) -> Origin) {
        self.changed();
        for node in self.nodes.make_mut() {
            match node {
                Node::Element(element) if test(element.origin) => {
                    element.origin = change(element.origin);
                }
                Node::Slot(slot) => slot.body.change_reached(test, change),
                _ => {}
            }
        }
    }

    /// Anchors what a closure call evaluated at call depth `depth` made, at
    /// the call site `site` in code at the origin `at` (`Origin::anchor`):
    /// the open elements at the top level, and those of its slots' bodies.
    /// Elements inside them take their origin from the element around them
    /// when the document model locates them (`Origin::nested`). Elements
    /// the call was given keep their origins: those made outside any open
    /// call are not open, and those made by a call around it that has not
    /// returned are marked with that call's depth ([`Content::pass_in`]),
    /// so the call does not take them as its own, whether it was given
    /// them or reached them by capture (#401; `Origin::is_made_by`).
    /// Anchoring costs one step per node at the top level, however deeply
    /// the content nests.
    pub(crate) fn anchor(&mut self, at: Origin, site: Span, depth: u32) {
        self.change_reached(&|origin| origin.is_made_by(depth), &|origin| {
            origin.anchor(at, site)
        });
    }

    /// Marks the open elements at the top level, and those of its slots'
    /// bodies, as made by the call at `depth` that passes them into a
    /// closure call (`Origin::passed_in`), so that the call does not
    /// anchor them as its own when it returns them. It reaches what
    /// [`Content::anchor`] reaches.
    pub(crate) fn pass_in(&mut self, depth: u32) {
        self.change_reached(&|origin| origin.would_mark(depth), &|origin| {
            origin.passed_in(depth)
        });
    }

    /// The text of the content without markup, as a test or a lint reads
    /// it: text and the bodies of elements, with spaces and breaks as one
    /// space.
    pub fn plain_text(&self) -> EcoString {
        let mut out = Reading::default();
        self.write_plain(None, &|_| false, &mut out);
        out.finish()
    }

    /// [`Content::plain_text`] as a reader sees it, with quotation marks in
    /// the form of their language (SPEC §7.2, D-1858-1). The content is
    /// `at`.
    pub fn shown_text(&self, languages: &Languages, at: &TextPlace<'_>) -> EcoString {
        self.shown_text_without(languages, at, &|_| false)
    }

    /// [`Content::shown_text`] without the elements that `skipped` holds
    /// of.
    pub(crate) fn shown_text_without(
        &self,
        languages: &Languages,
        at: &TextPlace<'_>,
        skipped: &dyn Fn(&Element) -> bool,
    ) -> EcoString {
        let mut out = Reading::default();
        self.write_plain(Some((languages, at)), skipped, &mut out);
        out.finish()
    }

    /// Writes the plain text, with quotation marks as markup writes them
    /// where no languages are given.
    fn write_plain(
        &self,
        languages: Option<(&Languages, &TextPlace<'_>)>,
        skipped: &dyn Fn(&Element) -> bool,
        out: &mut Reading,
    ) {
        for node in read_nodes(&self.nodes) {
            match node {
                Node::Text { text, .. } => out.push(text),
                Node::Space(_) | Node::Linebreak(_) | Node::Parbreak(_) => out.push(" "),
                Node::Quote { double, .. } => match languages {
                    Some((languages, at)) => out.quote(languages.quotes(at), *double),
                    None => out.push(if *double { "\"" } else { "'" }),
                },
                Node::Element(element) if skipped(element) => out.anchor(),
                Node::Element(element) => {
                    // A formula's `numbers` are numbers in its tree, which
                    // plain text leaves out (D-660-1).
                    let math =
                        element.name.namespace.is_none() && element.name.name.as_str() == "math";
                    let line = out.enter(element);
                    let mut first = true;
                    for (key, value) in element.fields.iter() {
                        if let Value::Content(body) = value
                            && !(math && key == "numbers")
                        {
                            // Another field's text starts anew.
                            if !std::mem::take(&mut first) {
                                out.end();
                            }
                            match languages {
                                Some((languages, at)) => {
                                    let within = at.inside(element.location, key);
                                    body.write_plain(Some((languages, &within)), skipped, out);
                                }
                                None => body.write_plain(None, skipped, out),
                            }
                        }
                    }
                    out.leave(element, line);
                }
                Node::Slot(slot) => slot.body.write_plain(languages, skipped, out),
                Node::Rule(_) => {}
            }
        }
    }

    /// The text of the content as a reader takes it in, for the metadata of
    /// a document when the text stage has not set it (SPEC §11.1): as
    /// [`Content::plain_text`] gives it, but with quotation marks in the
    /// form of their language, an element that shows text Resolve gave it (a
    /// reference, a citation, a total) as that text, a formula as its math
    /// tree's reading ([`folio_math::Formula::reading`]), an image as its
    /// `alt` text, a link as its body or else its address
    /// (`link_address`), code as its text and a number a script shows as the text
    /// stage writes it, each as [`Reader`] says; an element that is not
    /// inline, such as a note, which shows only its anchor, or a float, is
    /// left out, and an inline element shows its body. It is what the text
    /// of a shown block reads as, so that one field reads the same whether
    /// it is shown or not, as far as content without its styles can: it
    /// reads in one number format, and without what render
    /// templates add.
    pub fn reading(&self, reader: &Reader<'_>, at: &TextPlace<'_>) -> EcoString {
        let mut out = Reading::default();
        self.write_reading(reader, at, &mut out);
        out.finish()
    }

    /// The content as [`Content::reading`] reads it, in runs that keep what
    /// plain text loses: emphasis, code, links, formulas and line breaks,
    /// each of these a line feed.
    pub fn reading_runs(&self, reader: &Reader<'_>, at: &TextPlace<'_>) -> Vec<Run> {
        let mut out = Reading {
            runs: Some(Runs::default()),
            ..Reading::default()
        };
        self.write_reading(reader, at, &mut out);
        out.end();
        out.runs.map(|runs| runs.done).unwrap_or_default()
    }

    fn write_reading(&self, reader: &Reader<'_>, at: &TextPlace<'_>, out: &mut Reading) {
        for node in read_nodes(&self.nodes) {
            match node {
                Node::Text { text, .. } => out.push(text),
                Node::Linebreak(_) if out.runs.is_some() => out.push("\n"),
                Node::Space(_) | Node::Linebreak(_) | Node::Parbreak(_) => out.push(" "),
                Node::Quote { double, .. } => out.quote((reader.quotes)(at), *double),
                Node::Element(element) => element_reading(element, reader, at, out),
                // The text stage sets no slot in a line.
                Node::Slot(_) | Node::Rule(_) => {}
            }
        }
    }

    /// A compact description of the tree, for snapshot tests and debugging:
    /// `[heading(level: 2, body: [Forces]) <sec>, parbreak, "A ball"]`.
    pub fn repr(&self) -> EcoString {
        let mut out = EcoString::new();
        let _ = self.write_repr(&mut out, usize::MAX);
        out
    }

    /// Writes [`Content::repr`] to `out`, or fails as soon as `out` is
    /// longer than `limit` bytes ([`Value::repr_within`]).
    pub(crate) fn write_repr(&self, out: &mut EcoString, limit: usize) -> Result<(), TooLong> {
        out.push('[');
        for (i, node) in self.nodes.iter().enumerate() {
            if out.len() > limit {
                return Err(TooLong);
            }
            if i > 0 {
                out.push_str(", ");
            }
            match node {
                Node::Text { text, .. } => write_str_repr(out, text, limit)?,
                Node::Space(_) => out.push_str("space"),
                Node::Linebreak(_) => out.push_str("linebreak"),
                Node::Parbreak(_) => out.push_str("parbreak"),
                Node::Quote { double: true, .. } => out.push_str("quote(double)"),
                Node::Quote { double: false, .. } => out.push_str("quote(single)"),
                Node::Element(element) => {
                    write!(out, "{}(", element.name).unwrap();
                    for (j, (key, value)) in element.fields.iter().enumerate() {
                        if j > 0 {
                            out.push_str(", ");
                        }
                        write!(out, "{key}: ").unwrap();
                        value.write_repr(out, limit)?;
                    }
                    out.push(')');
                    if let Some(label) = &element.label {
                        write!(out, " <{label}>").unwrap();
                    }
                }
                Node::Slot(slot) => {
                    write!(out, "slot {}(", slot.name).unwrap();
                    slot.body.write_repr(out, limit)?;
                    out.push(')');
                }
                Node::Rule(_) => out.push_str("rule"),
            }
        }
        out.push(']');
        if out.len() > limit {
            return Err(TooLong);
        }
        Ok(())
    }
}

impl FromIterator<Node> for Content {
    fn from_iter<T: IntoIterator<Item = Node>>(iter: T) -> Self {
        let nodes: EcoVec<Node> = iter.into_iter().collect();
        let (depth, held) = nodes.iter().fold((0, 0u64), |(depth, held), node| {
            (depth.max(node.depth()), held.saturating_add(node.held()))
        });
        let size = (NODE * nodes.len() as u64).saturating_add(held);
        Self {
            nodes,
            depth,
            held,
            hash: LazyHash::new(caches_hash(depth, size)),
        }
    }
}

impl PartialEq for Content {
    fn eq(&self, other: &Self) -> bool {
        let same = self.nodes.as_ptr() == other.nodes.as_ptr() && self.len() == other.len();
        if same || self.len() != other.len() || self.hash.differ(&other.hash) {
            return same;
        }
        if !self.caches_hash() {
            return self.nodes == other.nodes;
        }
        compare_once(
            self.nodes.as_ptr() as usize,
            other.nodes.as_ptr() as usize,
            Equality::Strict,
            || self.nodes == other.nodes,
        )
    }
}

impl Eq for Content {}

impl Hash for Content {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.hash
            .write(state, |mut state| self.nodes.hash(&mut state));
    }
}

impl Debug for Content {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Content").field(&self.nodes).finish()
    }
}

/// Whether two values are equal but for the origins of the elements of the
/// content they hold ([`Content::same_but_origins`]).
pub(crate) fn same_but_origins(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Content(a), Value::Content(b)) => a.same_but_origins(b),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len()
                && compare_once(a.storage(), b.storage(), Equality::ButOrigins, || {
                    a.iter().zip(b.iter()).all(|(a, b)| same_but_origins(a, b))
                })
        }
        (Value::Dict(a), Value::Dict(b)) => dicts_same_but_origins(a, b),
        (a, b) => a == b,
    }
}

/// Whether two dictionaries are equal but for the origins of the elements
/// of the content they hold.
fn dicts_same_but_origins(a: &Dict, b: &Dict) -> bool {
    a.len() == b.len()
        && compare_once(a.storage(), b.storage(), Equality::ButOrigins, || {
            a.iter()
                .zip(b.iter())
                .all(|((ka, va), (kb, vb))| ka == kb && same_but_origins(va, vb))
        })
}

/// Marks the open content in a value passed into a closure call by code
/// at call depth `depth` ([`Content::pass_in`]): content, and the content
/// of arrays and dictionaries, as [`anchor`] reaches it. Copies nothing
/// that it does not mark.
pub(crate) fn pass_in(value: &mut Value, depth: u32) {
    let marked = |origin: Origin| origin.would_mark(depth);
    let marks = |item: &Value| matches!(item, Value::Content(c) if c.reaches(&marked));
    // An item `marks` found content to mark in.
    let known = |item: &mut Value| {
        if let Value::Content(content) = item {
            content.change_known(&marked, &|origin| origin.passed_in(depth));
        }
    };
    match value {
        Value::Content(content) => content.pass_in(depth),
        Value::Array(array) => {
            for i in 0..array.len() {
                if marks(&array[i]) {
                    array.update(i, known);
                }
            }
        }
        Value::Dict(dict) => {
            let keys: Vec<EcoString> = dict
                .iter()
                .filter(|(_, v)| marks(v))
                .map(|(k, _)| k.clone())
                .collect();
            for key in keys {
                dict.update(&key, false, known);
            }
        }
        _ => {}
    }
}

/// Whether [`pass_in`] at `depth` would mark any of a value's content.
pub(crate) fn would_mark(value: &Value, depth: u32) -> bool {
    let marks = |item: &Value| matches!(item, Value::Content(c) if c.reaches(&|origin| origin.would_mark(depth)));
    match value {
        Value::Content(_) => marks(value),
        Value::Array(array) => array.iter().any(marks),
        Value::Dict(dict) => dict.iter().any(|(_, item)| marks(item)),
        _ => false,
    }
}

/// Anchors what a closure call evaluated at call depth `depth` made in
/// the value it returned, at the call site `site` in code at the origin
/// `at` ([`Content::anchor`]): the content it is, or that an array or
/// dictionary holds as an item. Content nested deeper in data is not
/// anchored, so that a call returning a large table pays nothing for it;
/// its instances are told apart by number.
pub(crate) fn anchor(value: &mut Value, at: Origin, site: Span, depth: u32) {
    let made = |origin: Origin| origin.is_made_by(depth);
    let anchors = |item: &Value| matches!(item, Value::Content(c) if c.reaches(&made));
    // An item `anchors` found content to anchor in.
    let known = |item: &mut Value| {
        if let Value::Content(content) = item {
            content.change_known(&made, &|origin| origin.anchor(at, site));
        }
    };
    match value {
        Value::Content(content) => content.anchor(at, site, depth),
        Value::Array(array) => {
            for i in 0..array.len() {
                if anchors(&array[i]) {
                    array.update(i, known);
                }
            }
        }
        Value::Dict(dict) => {
            let keys: Vec<EcoString> = dict
                .iter()
                .filter(|(_, v)| anchors(v))
                .map(|(k, _)| k.clone())
                .collect();
            for key in keys {
                dict.update(&key, false, known);
            }
        }
        _ => {}
    }
}

/// A node of the content tree.
#[derive(Debug, Clone)]
pub enum Node {
    /// A run of text.
    Text {
        /// The text.
        text: EcoString,
        /// Where it came from.
        span: Span,
    },
    /// A space between words, with the whitespace it was written as.
    Space(Span),
    /// A forced line break: `\`.
    Linebreak(Span),
    /// A paragraph break: a blank line.
    Parbreak(Span),
    /// A quotation mark that the target language's quotes replace.
    Quote {
        /// Whether it is a double quotation mark.
        double: bool,
        /// The mark as written.
        span: Span,
    },
    /// An element instance.
    Element(Element),
    /// A slot's sub-block, `#statement[..]`, on its way into the body of
    /// the element that declares the slot (SPEC §4.3). That element stores
    /// it as a field, so it occurs in no finished element.
    Slot(Slot),
    /// A scoped rule (`#rule question { .. }`, SPEC §5.4), kept as syntax
    /// for the style stage. It applies to the enclosing element.
    Rule(SyntaxNode),
}

impl PartialEq for Node {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Text { text: a, span }, Self::Text { text: b, span: at }) => {
                span == at && same_key_text(a, b)
            }
            (Self::Space(a), Self::Space(b))
            | (Self::Linebreak(a), Self::Linebreak(b))
            | (Self::Parbreak(a), Self::Parbreak(b)) => a == b,
            (
                Self::Quote { double, span },
                Self::Quote {
                    double: other,
                    span: at,
                },
            ) => double == other && span == at,
            (Self::Element(a), Self::Element(b)) => a == b,
            (Self::Slot(a), Self::Slot(b)) => a == b,
            (Self::Rule(a), Self::Rule(b)) => a == b,
            // Every variant is listed, so that a new one is not forgotten
            // above.
            (
                Self::Text { .. }
                | Self::Space(_)
                | Self::Linebreak(_)
                | Self::Parbreak(_)
                | Self::Quote { .. }
                | Self::Element(_)
                | Self::Slot(_)
                | Self::Rule(_),
                _,
            ) => false,
        }
    }
}

impl Eq for Node {}

impl Hash for Node {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match self {
            Self::Text { text, span } => {
                hash_text(text, state);
                span.hash(state);
            }
            Self::Space(span) | Self::Linebreak(span) | Self::Parbreak(span) => span.hash(state),
            Self::Quote { double, span } => {
                double.hash(state);
                span.hash(state);
            }
            Self::Element(element) => element.hash(state),
            Self::Slot(slot) => slot.hash(state),
            Self::Rule(rule) => rule.hash(state),
        }
    }
}

impl Node {
    /// How deeply the node nests: one more than an element's deepest field
    /// or a slot's body, and `0` for any other node.
    pub fn depth(&self) -> u32 {
        match self {
            Self::Element(element) => element.fields.depth(),
            Self::Slot(slot) => slot.body.depth().saturating_add(1),
            _ => 0,
        }
    }

    /// Where the node was made, if it records it.
    pub(crate) fn span(&self) -> Option<Span> {
        match self {
            Self::Text { span, .. } => Some(*span),
            Self::Element(element) => Some(element.span),
            Self::Slot(slot) => Some(slot.span),
            Self::Rule(rule) => Some(rule.span()),
            Self::Space(_) | Self::Linebreak(_) | Self::Parbreak(_) | Self::Quote { .. } => None,
        }
    }

    /// What the node holds, which placing it costs beside the node itself
    /// ([`Content::placed_size`]): text, or what an element's fields or a
    /// slot's body hold.
    fn held(&self) -> u64 {
        match self {
            Self::Text { text, .. } => text.len() as u64,
            Self::Element(element) => element.held(),
            Self::Slot(slot) => slot.body.placed_size(),
            _ => 0,
        }
    }
}

impl PartialEq for Element {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            name,
            kind,
            fields,
            label,
            span,
            location,
            origin,
        } = self;
        *name == other.name
            && *kind == other.kind
            && *span == other.span
            && *location == other.location
            && *origin == other.origin
            && same_label(label.as_ref(), other.label.as_ref())
            && *fields == other.fields
    }
}

impl Eq for Element {}

impl Hash for Element {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let Self {
            name,
            kind,
            fields,
            label,
            span,
            location,
            origin,
        } = self;
        name.hash(state);
        kind.hash(state);
        fields.hash(state);
        label.is_some().hash(state);
        if let Some(label) = label {
            hash_text(label, state);
        }
        span.hash(state);
        location.hash(state);
        origin.hash(state);
    }
}

/// Whether two labels are equal; a script can make a long one (`id: s`).
fn same_label(a: Option<&EcoString>, b: Option<&EcoString>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => same_key_text(a, b),
        (a, b) => a.is_none() && b.is_none(),
    }
}

impl Element {
    /// What the element holds, which placing it costs beside its node.
    fn held(&self) -> u64 {
        self.fields.placed_size()
    }

    /// What placing the element costs, as [`Content::placed_size`] counts
    /// it.
    pub(crate) fn placed_size(&self) -> u64 {
        NODE.saturating_add(self.held())
    }
}

/// A slot's sub-block: `#solution[..]` in the body of `#example[..]`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Slot {
    /// The element whose slot it fills.
    pub parent: QualifiedName,
    /// The slot.
    pub name: Name,
    /// Its content.
    pub body: Content,
    /// Where it was made.
    pub span: Span,
}

/// An element instance: a name, a kind, typed fields and an optional
/// label.
#[derive(Debug, Clone)]
pub struct Element {
    /// The element: a built-in name such as `heading`, or a component
    /// element, qualified with its component's namespace (`exam.question`).
    pub name: QualifiedName,
    /// How layout treats this instance: its schema's kind, except that
    /// `raw` and `math` are blocks when their `block` field is true.
    pub kind: ElementKind,
    /// The fields given, and the defaults of the declared fields that were
    /// not given and do not default to `none`, in the schema's canonical
    /// order whatever order a call gave them in (SPEC §4.3): the
    /// positional fields, with the body where they place it, the other
    /// declared fields, the body if they do not place it, then the
    /// universal fields. The body is the field `body`, and the content of
    /// each slot a field of the slot's name, in the slots' order. A field
    /// limited to a variant or target is stored under its name and scope,
    /// `override@markscheme`, after the field without one. Universal fields
    /// are stored only when given; `class` as an array of names, and `id`
    /// as the label.
    pub fields: Dict,
    /// The label written after it: `fig:ball` for `<fig:ball>`.
    pub label: Option<EcoString>,
    /// Where it was made: the markup or the call.
    pub span: Span,
    /// Which instance of the document tree it is (SPEC §1.5): the document
    /// model gives every element of the tree its location
    /// ([`crate::locate`]); evaluated content, which one call may place
    /// several times, has none yet ([`Location::DETACHED`]).
    pub location: Location,
    /// The loop iterations and closure calls that made it, as evaluation
    /// recorded them (`Content::stamp`); the document model builds its
    /// location from it.
    pub origin: Origin,
}

impl Element {
    /// The value of a field.
    pub fn field(&self, name: &str) -> Option<&Value> {
        self.fields.get(name)
    }
}

/// The nodes of content as a reader of its text takes them: without the
/// spaces beside a horizontal space, which are part of it (SPEC §4.2,
/// D-1345-2).
pub fn read_nodes(nodes: &[Node]) -> impl Iterator<Item = &Node> {
    let is_gap = |i: Option<usize>| {
        matches!(
            i.and_then(|i| nodes.get(i)),
            Some(Node::Element(e)) if e.name.namespace.is_none() && e.name.name.as_str() == HSPACE
        )
    };
    nodes
        .iter()
        .enumerate()
        .filter(move |(i, node)| {
            !matches!(node, Node::Space(_)) || !(is_gap(i.checked_sub(1)) || is_gap(Some(i + 1)))
        })
        .map(|(_, node)| node)
}

/// The name of the element of a horizontal space, `#h(18pt)` (SPEC §4.2).
pub(crate) const HSPACE: &str = "h";

/// The name of the element a number a script shows in markup becomes
/// (SPEC §4.4, D-575-2), which the text stage writes in the language of
/// its text.
pub(crate) const SCRIPT_NUMBER: &str = "script-number";

/// The name of the element a date a script shows in markup becomes (SPEC
/// §4.4, #716), which the text stage writes in the language of its text.
pub(crate) const SCRIPT_DATE: &str = "script-date";

/// Whether an element is a number or a date a script shows
/// ([`SCRIPT_NUMBER`], [`SCRIPT_DATE`]): it stands for its text.
pub(crate) fn is_script_value(element: &Element) -> bool {
    element.name.namespace.is_none()
        && matches!(element.name.name.as_str(), SCRIPT_NUMBER | SCRIPT_DATE)
}

/// The date a `script-date` element shows, if it is one.
pub(crate) fn script_date(element: &Element) -> Option<crate::project::Date> {
    if !(element.name.namespace.is_none() && element.name.name.as_str() == SCRIPT_DATE) {
        return None;
    }
    match element.field("value") {
        Some(Value::Str(text)) => crate::project::Date::parse(text),
        _ => None,
    }
}

/// Whether an element is a number a script shows ([`SCRIPT_NUMBER`]).
pub(crate) fn is_script_number(element: &Element) -> bool {
    element.name.namespace.is_none() && element.name.name.as_str() == SCRIPT_NUMBER
}

/// How [`Content::reading`] reads what the text stage would set.
pub struct Reader<'a> {
    /// How numbers read: in formulas and those a script shows.
    pub number: folio_math::NumberFormat,
    /// The quotation marks of the text at a place.
    pub quotes: &'a dyn Fn(&TextPlace<'_>) -> folio_text::Quotes,
    /// The text of an element that shows text of its own, such as a
    /// reference's, which Resolve gave it.
    pub shown: &'a dyn Fn(&Element) -> Option<EcoString>,
}

impl Debug for Reader<'_> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reader")
            .field("number", &self.number)
            .finish_non_exhaustive()
    }
}

/// The text a reading has written, whose quotation marks open and close as
/// the text stage would set them: a formula, an image and a note's anchor
/// are each the object character there.
#[derive(Default)]
struct Reading {
    text: EcoString,
    marks: folio_text::QuoteReader,
    /// The text in runs, for [`Content::reading_runs`], which then is not in
    /// `text`.
    runs: Option<Runs>,
}

/// A run of text of one format, or a formula ([`Content::reading_runs`]).
#[derive(Debug, Clone, Default, Eq, PartialEq)]
pub struct Run {
    /// Its text; a formula's reading.
    pub text: EcoString,
    /// Whether it is in a `strong` element.
    pub strong: bool,
    /// Whether it is in an `emph` element.
    pub emph: bool,
    /// Whether it is code.
    pub code: bool,
    /// The address of the link it is in.
    pub link: Option<EcoString>,
    /// The `math` element it is.
    pub formula: Option<Element>,
}

/// The runs a reading has written.
#[derive(Default)]
struct Runs {
    done: Vec<Run>,
    /// The format of what is written next, a run without text.
    format: Run,
    /// That of the quotation mark that waits for what follows it.
    waiting: Run,
}

impl Runs {
    fn write(&mut self, text: &str, format: Run) {
        match self.done.last_mut() {
            _ if text.is_empty() => {}
            Some(last)
                if last.formula.is_none()
                    && format.formula.is_none()
                    && (last.strong, last.emph, last.code)
                        == (format.strong, format.emph, format.code)
                    && last.link == format.link =>
            {
                last.text.push_str(text);
            }
            _ => self.done.push(Run {
                text: text.into(),
                ..format
            }),
        }
    }
}

impl Reading {
    /// Writes a quotation mark that waited.
    fn mark(&mut self, mark: Option<char>) {
        let Some(mark) = mark else { return };
        match &mut self.runs {
            Some(runs) => {
                let format = runs.waiting.clone();
                runs.write(mark.encode_utf8(&mut [0; 4]), format);
            }
            None => self.text.push(mark),
        }
    }

    fn write(&mut self, text: &str) {
        match &mut self.runs {
            Some(runs) => {
                let format = runs.format.clone();
                runs.write(text, format);
            }
            None => self.text.push_str(text),
        }
    }

    fn quote(&mut self, quotes: folio_text::Quotes, double: bool) {
        let mark = self.marks.quote(quotes, double);
        self.mark(mark);
        if let Some(runs) = &mut self.runs {
            runs.waiting = runs.format.clone();
        }
    }

    fn push(&mut self, text: &str) {
        let mark = self.marks.text(text);
        self.mark(mark);
        self.write(text);
    }

    /// Writes what an object reads as.
    fn object(&mut self, text: &str) {
        let mark = self.marks.object();
        self.mark(mark);
        self.write(text);
    }

    /// Writes a formula, which reads as `text`.
    fn formula(&mut self, element: &Element, text: &str) {
        let mark = self.marks.object();
        self.mark(mark);
        match &mut self.runs {
            Some(runs) => {
                let formula = Some(element.clone());
                let text = text.into();
                let format = runs.format.clone();
                runs.done.push(Run {
                    text,
                    formula,
                    ..format
                });
            }
            None => self.text.push_str(text),
        }
    }

    /// Takes on the format an element gives its text; gives the one around
    /// it, to return to.
    fn format(&mut self, element: &Element) -> Option<Run> {
        let runs = self.runs.as_mut()?;
        if element.name.namespace.is_some() {
            return None;
        }
        let around = runs.format.clone();
        match element.name.name.as_str() {
            "strong" => runs.format.strong = true,
            "emph" => runs.format.emph = true,
            "raw" => runs.format.code = true,
            "link" => {
                if let Some(Value::Str(dest)) = element.field("dest") {
                    runs.format.link = Some(dest.clone());
                }
            }
            _ => return None,
        }
        Some(around)
    }

    /// Notes a note's anchor, which reads as nothing.
    fn anchor(&mut self) {
        let mark = self.marks.anchor();
        self.mark(mark);
    }

    /// Starts an element whose fields are read; gives the state of the line
    /// around a note, for [`Reading::leave`].
    fn enter(&mut self, element: &Element) -> Option<folio_text::QuoteReader> {
        let (mark, line) = enter(&mut self.marks, element);
        self.mark(mark);
        line
    }

    /// Ends an element whose fields were read.
    fn leave(&mut self, element: &Element, line: Option<folio_text::QuoteReader>) {
        let mark = leave(&mut self.marks, element, line);
        self.mark(mark);
    }

    /// Ends the text written so far; what follows starts another.
    fn end(&mut self) {
        let mark = self.marks.end();
        self.mark(mark);
    }

    fn finish(mut self) -> EcoString {
        self.end();
        self.text
    }
}

/// Writes the reading of an element ([`Content::reading`]), as the text
/// stage sets it in a line: an element that is not inline, such as a note,
/// a float or a block, has no text there, and a display is a block of its
/// own; an inline element shows its body.
fn element_reading(element: &Element, reader: &Reader<'_>, at: &TextPlace<'_>, out: &mut Reading) {
    let around = out.format(element);
    write_element(element, reader, at, out);
    if let (Some(around), Some(runs)) = (around, &mut out.runs) {
        runs.format = around;
    }
}

/// [`element_reading`] in the format around it.
fn write_element(element: &Element, reader: &Reader<'_>, at: &TextPlace<'_>, out: &mut Reading) {
    let builtin =
        |name: &str| element.name.namespace.is_none() && element.name.name.as_str() == name;
    if element.kind == ElementKind::Note {
        // Its anchor stands in the line, but what follows it reads as if it
        // did not (SPEC §7.2, D-1833-1).
        out.anchor();
        return;
    }
    // Evaluation makes a display, and a block of code, a block.
    if element.kind != ElementKind::Inline {
        return;
    }
    if let Some(text) = (reader.shown)(element) {
        out.push(&text);
        return;
    }
    // A number a script shows, which also has a body, for plain text.
    if let Some(value) = script_number(element) {
        out.push(&crate::locale::number_text(&value, &reader.number));
        return;
    }
    // A link reads as it shows: its body, or else its address (SPEC §11.1).
    if let Some(address) = link_address(element) {
        out.push(address);
        return;
    }
    // Code without the line breaks at its end, as the text stage sets it.
    if builtin("raw")
        && let Some(Value::Str(text)) = element.field("text")
    {
        out.push(text.trim_end_matches('\n'));
        return;
    }
    if let Some(Value::Content(body)) = element.field("body") {
        body.write_reading(reader, &at.inside(element.location, "body"), out);
        return;
    }
    // An element that Select replaced by a placeholder shows its body, as
    // above; one without a body shows its formula or `alt` text.
    if builtin("math")
        && let Some(Value::Math(formula)) = element.field("tree")
    {
        out.formula(element, formula.reading(&reader.number).trim());
    } else if builtin("image") || builtin("icon") {
        match element.field("alt") {
            Some(Value::Str(alt)) => out.object(alt),
            _ => out.object(""),
        }
    } else if is_object(element) {
        out.object("");
    }
}

/// Tells the reader of a text's quotation marks that an element starts whose
/// fields of content are read next, each a text of its own where it is not a
/// part of the line around it: a note, a block, or what an element shows in
/// place of itself, as a reference's supplement. Gives the mark that waited,
/// and the state of the line around a note, for [`leave`].
pub fn enter(
    marks: &mut folio_text::QuoteReader,
    element: &Element,
) -> (Option<char>, Option<folio_text::QuoteReader>) {
    if crate::model::is_block(element.kind) {
        (marks.end(), None)
    } else if element.kind != ElementKind::Inline {
        let (mark, line) = marks.aside();
        (mark, Some(line))
    } else if is_object(element) {
        let mark = marks.object();
        marks.end();
        (mark, None)
    } else {
        (None, None)
    }
}

/// Tells the reader that the element ends, with what [`enter`] gave; gives
/// the mark that waited.
pub fn leave(
    marks: &mut folio_text::QuoteReader,
    element: &Element,
    line: Option<folio_text::QuoteReader>,
) -> Option<char> {
    if let Some(line) = line {
        let mark = marks.end();
        *marks = line;
        mark
    } else if crate::model::is_block(element.kind) {
        marks.end()
    } else if is_object(element) {
        let mark = marks.end();
        marks.object();
        mark
    } else {
        None
    }
}

/// Whether an element shows something in its line that is no text of its
/// fields of content: a formula, an image, code, a reference, an address or
/// what a component gives. A quotation mark after it closes (SPEC §7.2,
/// D-1853-1), also where plain text leaves it out.
pub(crate) fn is_object(element: &Element) -> bool {
    if element.kind != ElementKind::Inline {
        return false;
    }
    if element.name.namespace.is_none() {
        match element.name.name.as_str() {
            "math" => return true,
            "image" | "icon" | "raw" | "ref" | "total" | "link" => {}
            _ => return false,
        }
    }
    // A reference's supplement is only a part of what it shows.
    element.name.name.as_str() == "ref"
        || !element
            .fields
            .iter()
            .any(|(_, value)| matches!(value, Value::Content(body) if !body.is_empty()))
}

/// The address a built-in `link` element shows, which it does where it has
/// no text of its own (SPEC §11.1); `None` for one with text, and for any
/// other element.
pub(crate) fn link_address(element: &Element) -> Option<&EcoString> {
    if element.name.namespace.is_some() || element.name.name.as_str() != "link" {
        return None;
    }
    if matches!(element.field("body"), Some(Value::Content(body)) if !body.is_empty()) {
        return None;
    }
    match element.field("dest") {
        Some(Value::Str(address)) => Some(address),
        _ => None,
    }
}

/// The number a script shows, if the element is one.
pub(crate) fn script_number(element: &Element) -> Option<folio_math::Number> {
    if !is_script_number(element) {
        return None;
    }
    match element.field("value") {
        Some(Value::Str(literal)) => folio_math::Number::parse(literal).ok(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Content holding `inner` twice, each time in a `strong` element.
    fn doubled(inner: &Content) -> Content {
        let strong = |body: &Content| {
            let mut fields = Dict::new();
            fields.insert("body".into(), Value::Content(body.clone()));
            Node::Element(Element {
                name: QualifiedName::unqualified(Name::new("strong").unwrap()),
                kind: ElementKind::Inline,
                fields,
                label: None,
                span: Span::detached(),
                location: Location::DETACHED,
                origin: Origin::ROOT,
            })
        };
        [strong(inner), strong(inner)].into_iter().collect()
    }

    #[test]
    fn anchoring_reaches_open_top_level_elements_only() {
        let leaf = Content::node(Node::Text {
            text: "x".into(),
            span: Span::detached(),
        });
        // Content a call made: its elements are open.
        let mut made = doubled(&doubled(&leaf));
        for element in made.elements_mut() {
            element.origin = Origin::OPEN;
        }
        // An argument it was given, made before the call.
        let given = doubled(&leaf);
        let mut value = Value::Array(
            [
                Value::Content(made.clone()),
                Value::Content(given.clone()),
                Value::Int(1),
            ]
            .into(),
        );
        anchor(&mut value, Origin::ROOT, Span::detached(), 1);
        let Value::Array(array) = &value else {
            unreachable!()
        };
        let origins = |value: &Value| -> Vec<Origin> {
            let Value::Content(content) = value else {
                unreachable!()
            };
            content
                .nodes()
                .iter()
                .filter_map(|node| match node {
                    Node::Element(element) => Some(element.origin),
                    _ => None,
                })
                .collect()
        };
        let anchored = Origin::OPEN.anchor(Origin::ROOT, Span::detached());
        assert!(!anchored.is_open());
        assert_eq!(origins(&array[0]), [anchored, anchored]);
        // What it was given is left alone, and so are the elements inside.
        assert_eq!(array[1], Value::Content(given));
        let Value::Content(first) = &array[0] else {
            unreachable!()
        };
        let Node::Element(first) = &first.nodes()[0] else {
            unreachable!()
        };
        let Some(Value::Content(inner)) = first.field("body") else {
            unreachable!()
        };
        assert_eq!(
            inner
                .nodes()
                .iter()
                .filter(|n| matches!(n, Node::Element(_)))
                .count(),
            2
        );
    }

    #[test]
    fn placing_content_counts_shared_parts_as_often_as_they_occur() {
        let text = Content::node(Node::Text {
            text: "x".repeat(100).into(),
            span: Span::detached(),
        });
        assert_eq!(text.placed_size(), NODE + 100);
        // Two elements that hold it, made at once and one after the other.
        let twice = doubled(&text);
        assert_eq!(twice.placed_size(), 4 * NODE + 200);
        let mut joined = text.clone();
        joined.extend(twice.clone());
        joined.extend(text);
        assert_eq!(joined.placed_size(), 6 * NODE + 400);
        // More than can be counted.
        let mut deep = twice;
        for _ in 0..80 {
            deep = doubled(&deep);
        }
        assert!(Value::Content(deep).placed_size() == super::super::value::MAX_PLACED);
    }

    #[test]
    fn content_built_alike_compares_once_per_part() {
        // Two contents built apart, each a tree of 2^60 elements.
        let text = |t: &str| {
            Content::node(Node::Text {
                text: t.into(),
                span: Span::detached(),
            })
        };
        let (mut a, mut b, mut c) = (text("x"), text("x"), text("y"));
        for _ in 0..60 {
            a = doubled(&a);
            b = doubled(&b);
            c = doubled(&c);
        }
        assert_eq!(a, b);
        assert_ne!(a, c);
        // A label changes the content, and its hash with it.
        let hash = |content: &Content| {
            let mut state = std::hash::DefaultHasher::new();
            content.hash(&mut state);
            state.finish()
        };
        let before = hash(&b);
        b.last_element_mut().unwrap().label = Some("l".into());
        assert_ne!(hash(&b), before);
        assert_ne!(a, b);
    }
}
