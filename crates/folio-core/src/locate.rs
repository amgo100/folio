//! Locations: the identity of each element instance in a build (SPEC §1.5,
//! §2.3).
//!
//! An element carries the span of the markup or call that made it, and
//! spans are not unique: every iteration of a loop, and every call of a
//! closure, makes elements with the same span. The document model gives
//! every element of the document tree a [`Location`] instead: its span and
//! a key of its [`Origin`], the loop iterations and closure calls that made
//! it (SPEC §2.3, §6.1). Instances with the same span and origin, such as
//! content inserted twice, are told apart by a number counted in document
//! order. An instance keeps its location across an edit that leaves its
//! span and origin alone: inserting a paragraph or a call elsewhere changes
//! no other location, and the instance that one iteration of a loop makes
//! has the same location in every variant that runs the iteration.
//!
//! The styled tree, the text stage's blocks and paragraphs, and the boxes of
//! layout carry the location of the element they come from. Stages that
//! read the document tree beside a later tree pair the two by location
//! ([`StyledChildren`]), not by position, so a stage that drops nodes
//! (Select) or adds them (Resolve's generated text) does not shift the
//! styles of the nodes after them.
//!
//! Locations are built from span numbers, which a reparse may change, so
//! they are for comparing within one revision and across edits, never for
//! ordering or for output (SPEC §2.4). Node identity across reparses, which
//! the editor keeps, is another thing: [`folio_syntax::NodeIds`].

use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};

use ecow::EcoString;
use folio_component::Name;
use folio_syntax::Span;

use crate::eval::{Element, LONG, Value, kept_hash, long_hash};
use crate::span_map::source_ref;
use crate::style::{NodeName, StyledNode};

pub use folio_component::Location;

/// What made an element: evaluation, or the document model, which makes
/// paragraphs, lists and sections with the span of their first node or
/// heading. Each is counted apart, so a paragraph's location does not
/// depend on the elements that share its span, nor a section's on how many
/// headings its body holds.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Made {
    /// An element of evaluated content.
    Evaluated = 0,
    /// A paragraph of the document model.
    Paragraph = 1,
    /// A list of the document model.
    List = 2,
    /// A section of the document model.
    Section = 3,
}

/// The origin of an element instance: the loop iterations and closure
/// calls that made it, from the outermost inward (SPEC §2.3, §6.1).
/// Content made outside any loop or call has the root origin.
///
/// An origin has two parts. Its key names the iterations by their loops
/// and indices and the calls by their sites: it is what a location is
/// built from, so that iteration `i` of a loop pairs across the variants
/// of a numbering group. Its items fingerprint what those iterations
/// iterated over: two instances with one key whose items differ were made
/// from different items, so they cannot share numbering
/// ([`crate::variants`]).
///
/// Evaluation gives an element the origin of the iterations it is made in
/// ([`Origin::within`]). A closure call is memoised apart from its call
/// site, so what it makes is *open*: made relative to the call, and
/// anchored at its call site when the call returns ([`Origin::anchor`]).
/// The document model gives an element inside another's content the
/// origin of the element around it as well ([`Origin::nested`]). Both
/// parts are hashes, mixed by a fixed function so that they are the same
/// on every platform and in every process; like the spans they are made
/// from, they are compared, never written to output.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Origin {
    /// The key, with [`Self::OPEN_BIT`] set for an open origin.
    key: u64,
    /// The items' fingerprint in the low [`Self::MARK_SHIFT`] bits and,
    /// above them, the mark of an open origin passed into a call: the call
    /// depth of the call that made it ([`Self::passed_in`]), or `0` (#401).
    /// The mark is not part of a location; it shares the word so that an
    /// origin stays two words, which a content node's size counts on. A
    /// mark left on content that anchoring does not reach outlives the
    /// call that made it, so a call deeper than that one may take it as
    /// still live and leave the content to the call around it (§16.1).
    items: u64,
}

impl Origin {
    /// The origin of content made outside any loop or call.
    pub const ROOT: Self = Self { key: 0, items: 0 };

    /// The origin of content made by a closure call, relative to the call,
    /// before the call returns.
    pub const OPEN: Self = Self {
        key: Self::OPEN_BIT,
        items: 0,
    };

    /// The bit of the key that marks an open origin.
    const OPEN_BIT: u64 = 1 << 63;

    /// Where the mark ([`Self::mark`]) starts in the items word; the bits
    /// below hold the fingerprint.
    const MARK_SHIFT: u32 = 48;

    /// The bits of the items word that hold the fingerprint.
    const FINGERPRINT: u64 = (1 << Self::MARK_SHIFT) - 1;

    /// The fingerprint of the items, without the mark.
    fn fingerprint(self) -> u64 {
        self.items & Self::FINGERPRINT
    }

    /// The call depth of the call that made the element and passed it into
    /// a call, or `0` when it is not marked ([`Self::passed_in`]).
    fn mark(self) -> u64 {
        self.items >> Self::MARK_SHIFT
    }

    /// The key without the open bit.
    fn bare(self) -> u64 {
        self.key & !Self::OPEN_BIT
    }

    /// Whether the origin is open: made by a closure call that has not
    /// returned yet.
    pub fn is_open(self) -> bool {
        self.key & Self::OPEN_BIT != 0
    }

    /// An origin of `key` and `items`, open as `open` is.
    fn make(key: u64, items: u64, open: bool) -> Self {
        let key = (key & !Self::OPEN_BIT).max(1);
        Self {
            key: if open { key | Self::OPEN_BIT } else { key },
            items: items & Self::FINGERPRINT,
        }
    }

    /// The origin of what is made in `frame` at this origin: the frame
    /// comes after the frames already recorded.
    #[must_use]
    pub fn within(self, frame: Frame) -> Self {
        Self::make(
            pair(self.bare(), frame.key()),
            pair(self.fingerprint(), frame.item()),
            self.is_open(),
        )
    }

    /// The origin of what a closure call made at this open origin, once
    /// the call returns at `site` to code at the origin `at`, without a
    /// mark.
    #[must_use]
    pub fn anchor(self, at: Self, site: Span) -> Self {
        let call = at.within(Frame::Call { span: site });
        Self::make(
            pair(call.bare(), self.bare()),
            pair(call.fingerprint(), self.fingerprint()),
            at.is_open(),
        )
    }

    /// Whether a call evaluated at call depth `depth` takes an element of
    /// this origin that it returns as its own, to anchor
    /// ([`Self::anchor`]): an open element not marked by a call around it
    /// ([`Self::passed_in`]). A call returns what it was given, or reached
    /// by capture, unchanged; a mark left by a call that has returned is
    /// as deep as the returning call or deeper, and is not one.
    pub fn is_made_by(self, depth: u32) -> bool {
        self.is_open() && !(1..u64::from(depth)).contains(&self.mark())
    }

    /// The origin of an element passed into a closure call by code at call
    /// depth `depth`, which is `1` or more: an open element is marked as
    /// made by the call at that depth, unless a call around that one marked
    /// it ([`Self::is_made_by`]). Any other origin is as it was.
    #[must_use]
    pub fn passed_in(self, depth: u32) -> Self {
        if !self.is_open() || (1..=u64::from(depth)).contains(&self.mark()) {
            return self;
        }
        let mark = u64::from(depth).min(u64::MAX >> Self::MARK_SHIFT);
        Self {
            items: self.fingerprint() | (mark << Self::MARK_SHIFT),
            ..self
        }
    }

    /// Whether [`Self::passed_in`] at `depth` would mark the origin.
    pub fn would_mark(self, depth: u32) -> bool {
        self.passed_in(depth) != self
    }

    /// The origin of an element whose own origin is `own`, inside the
    /// content of an element whose origin is `self`.
    #[must_use]
    pub fn nested(self, own: Self) -> Self {
        if own.bare() == 0 && own.fingerprint() == 0 {
            self
        } else if self.bare() == 0 && self.fingerprint() == 0 {
            Self::make(own.bare(), own.fingerprint(), false)
        } else {
            Self::make(
                pair(self.bare(), own.bare()),
                pair(self.fingerprint(), own.fingerprint()),
                false,
            )
        }
    }

    /// The fingerprint of the items its iterations iterated over: the low
    /// 48 bits of their pairing, the bits the mark leaves. Two origins
    /// made from different items share it with a chance of 2^-48.
    pub fn items(self) -> u64 {
        self.fingerprint()
    }

    /// Whether two origins name the same loop iterations and calls, open
    /// alike, whatever items they iterated over: the part of an origin a
    /// location is built from. The editor finds which iteration made an
    /// instance by building the origins of the iterations around it and
    /// comparing them with this (SPEC §12.4).
    pub fn same_frames(self, other: Self) -> bool {
        self.key == other.key
    }

    /// The key a location is built from, `0` for the root.
    pub(crate) fn key(self) -> u64 {
        self.bare()
    }
}

/// One step of an instance's [`Origin`]: an iteration of a loop or a call
/// of a closure.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum Frame {
    /// An iteration of a loop, counted from 0: of a `for` or `while` loop,
    /// at its span, or of a function that calls a closure for each item,
    /// at the call.
    Iteration {
        /// The loop or the call.
        span: Span,
        /// Which iteration.
        index: u64,
        /// A fingerprint of the item it iterates over, or its index for a
        /// loop over no items.
        item: u64,
    },
    /// A call of a closure, at its call site.
    Call {
        /// The call site.
        span: Span,
    },
}

impl Frame {
    /// The frame's key: its loop or call site, and its index.
    fn key(self) -> u64 {
        match self {
            Self::Iteration { span, index, .. } => pair(pair(1, span.into_raw().get()), index),
            Self::Call { span } => pair(2, span.into_raw().get()),
        }
    }

    /// The item it iterates over, or `0` for a call.
    fn item(self) -> u64 {
        match self {
            Self::Iteration { item, .. } => item,
            Self::Call { .. } => 0,
        }
    }
}

/// The fingerprints of the items one loop iterates over, for
/// [`Frame::Iteration`].
///
/// A long string is read once however many items hold it
/// (`(s,) * 60000`), known by the address of its storage. So one
/// `ItemKeys` serves one loop alone: its items are all there before the
/// first is asked for, and none that is still to come has changed or moved.
#[derive(Default)]
pub(crate) struct ItemKeys {
    texts: HashMap<(usize, usize), u64>,
}

impl ItemKeys {
    /// The fingerprint of an item: its data, not what a variant may make
    /// otherwise while the item stays the same. Content held in the item's
    /// data counts alike, and so does `none` (an answer that is content in
    /// the mark scheme and `none` in the exam), as does an item that is
    /// content itself, whose elements keep the locations they were made
    /// with. Functions, arguments and modules count by their kind alone,
    /// since a closure may capture what a variant sets. It walks at most a
    /// few hundred values of the item, so that a large item costs little,
    /// and is compared within one process, never written out.
    pub(crate) fn key(&mut self, item: &Value) -> u64 {
        let mut hasher = crate::hash::keyed();
        self.walk(item, &mut hasher, &mut 256);
        hasher.finish()
    }

    fn walk(&mut self, value: &Value, hasher: &mut impl Hasher, budget: &mut u32) {
        if *budget == 0 {
            return;
        }
        *budget -= 1;
        match value {
            Value::Content(_) | Value::None => 0u8.hash(hasher),
            Value::Array(items) => {
                1u8.hash(hasher);
                items.len().hash(hasher);
                for item in items.iter() {
                    self.walk(item, hasher, budget);
                }
            }
            Value::Dict(dict) => {
                2u8.hash(hasher);
                dict.len().hash(hasher);
                for (key, item) in dict.iter() {
                    self.text(key, hasher);
                    self.walk(item, hasher, budget);
                }
            }
            Value::Func(_) | Value::Args(_) | Value::Module(_) => {
                4u8.hash(hasher);
                value.type_name().hash(hasher);
            }
            Value::Str(text) | Value::Label(text) | Value::Token(text) => {
                5u8.hash(hasher);
                value.type_name().hash(hasher);
                self.text(text, hasher);
            }
            other => {
                3u8.hash(hasher);
                other.hash(hasher);
            }
        }
    }

    fn text(&mut self, text: &EcoString, hasher: &mut impl Hasher) {
        if (text.len() as u64) < LONG {
            text.hash(hasher);
            return;
        }
        let at = (text.as_ptr() as usize, text.len());
        let hash = self.texts.entry(at).or_insert_with(|| {
            // A string that was passed to a call was read there.
            kept_hash(text).unwrap_or_else(|| long_hash(text))
        });
        hash.hash(hasher);
    }
}

/// A location of something an element's render template makes for it,
/// told apart from the element's own and from each other's by `key`.
pub(crate) fn derived(location: Location, key: u64) -> Location {
    Location {
        source: location.source,
        instance: pair(location.instance, key),
    }
}

/// Mixes a word into a key: SplitMix64's finaliser of the two, a
/// bijection of the word for a given state, so different words give
/// different keys for one state.
fn mix(state: u64, word: u64) -> u64 {
    let mut z = (state ^ word).wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// A key of an ordered pair: the first word mixed before the second, so
/// that a pair of equal words, or the same words in the other order, does
/// not cancel out as in a plain [`mix`] of the two.
fn pair(first: u64, second: u64) -> u64 {
    mix(mix(0x243f_6a88_85a3_08d3, first), second)
}

/// Gives the element instances of one document tree their locations.
#[derive(Debug, Default)]
pub(crate) struct Locator {
    /// How many instances each span has made so far from each origin, by
    /// what made them. It is never iterated, so its order does not matter.
    made: BTreeMap<(u64, Made, u64), u64>,
}

/// What a [`Locator`] counted: each key it counted with the count it
/// reached, in key order.
pub(crate) type Counted = Vec<((u64, Made, u64), u64)>;

impl Locator {
    /// What this locator counted, for [`Self::adopt`].
    pub(crate) fn counted(self) -> Counted {
        self.made.into_iter().collect()
    }

    /// Takes over what another locator counted from a fresh start, when
    /// this one has counted none of its keys: the instances the other
    /// numbered then have the numbers this one would give them, as each
    /// count starts where a fresh one does, and the instances after them
    /// are numbered as if this one had counted them. Returns whether it
    /// took them; it changes nothing otherwise. The document model locates
    /// a block once this way and finds it again after an edit (#647).
    pub(crate) fn adopt(&mut self, counted: &Counted) -> bool {
        if counted.iter().any(|(key, _)| self.made.contains_key(key)) {
            return false;
        }
        self.made.extend(counted.iter().copied());
        true
    }

    /// The most an instance number of the root origin counts to: below the
    /// bit that marks a key of another origin, and far beyond evaluation's
    /// step and memory limits.
    const COUNT: u64 = (1 << 60) - 1;

    /// The bit that marks the key of an origin other than the root, so that
    /// no such key equals a number counted from the root.
    const KEYED: u64 = 1 << 61;

    /// The location of the next instance that `made` makes from `span`, at
    /// `origin`.
    ///
    /// The instance is what made it in its top two bits and, below them,
    /// the number of instances that the span made before it from the same
    /// origin: as it is for the root origin, and mixed with the origin's
    /// key under [`Self::KEYED`] for any other. Elements without a span
    /// are counted from `1`, so that none of them is
    /// [`Location::DETACHED`].
    pub(crate) fn locate(&mut self, span: Span, made: Made, origin: Origin) -> Location {
        let first = u64::from(span.is_detached());
        let count = self
            .made
            .entry((span.into_raw().get(), made, origin.key()))
            .or_insert(first);
        let n = *count;
        *count = n.saturating_add(1).min(Self::COUNT);
        let number = if origin.key() == 0 {
            n
        } else {
            Self::KEYED | (mix(origin.key(), n) & Self::COUNT)
        };
        Location {
            source: source_ref(span),
            instance: ((made as u64) << 62) | number,
        }
    }
}

/// The styled nodes of a node's children, looked up by the elements and
/// parts of the document tree they style.
///
/// Elements are found by location and parts by name. A child that a later
/// stage removed has no node, and a node that a later stage added, such as
/// generated text, styles no element of the document tree, so neither
/// shifts the others. A lookup costs one step when the children are looked
/// up in order and a later stage changed nothing between them, and a hash
/// lookup otherwise.
#[derive(Debug, Clone)]
pub struct StyledChildren<'a> {
    nodes: &'a [StyledNode],
    /// Where the next lookup starts.
    at: usize,
    /// The index of each element's node, made at the first lookup that
    /// does not find its node next. Locations are unique in the document
    /// tree, so each names one node.
    index: Option<HashMap<Location, usize>>,
}

impl<'a> StyledChildren<'a> {
    /// The children of `node`.
    pub fn new(node: &'a StyledNode) -> Self {
        Self {
            nodes: &node.children,
            at: 0,
            index: None,
        }
    }

    /// The styled node of a child element, or `None` if it has none.
    pub fn element(&mut self, element: &Element) -> Option<&'a StyledNode> {
        // Parts may come between the elements of the body.
        while self
            .nodes
            .get(self.at)
            .is_some_and(|node| matches!(node.name, NodeName::Part(_)))
        {
            self.at += 1;
        }
        let next = self.nodes.get(self.at).is_some_and(|node| {
            node.location == element.location && matches!(node.name, NodeName::Element(_))
        });
        let i = if next {
            self.at
        } else {
            let nodes = self.nodes;
            let index = self.index.get_or_insert_with(|| {
                let mut index = HashMap::new();
                for (i, node) in nodes.iter().enumerate() {
                    if matches!(node.name, NodeName::Element(_)) {
                        index.entry(node.location).or_insert(i);
                    }
                }
                index
            });
            *index.get(&element.location)?
        };
        self.at = i + 1;
        Some(&self.nodes[i])
    }

    /// The styled node of the part `name` (a content field other than the
    /// body), or `None` if it has none.
    pub fn part(&mut self, name: &Name) -> Option<&'a StyledNode> {
        let is = |node: &StyledNode| matches!(&node.name, NodeName::Part(n) if n == name);
        // An element has few parts, so they are searched for.
        let start = self.at.min(self.nodes.len());
        let (before, after) = self.nodes.split_at(start);
        let i = after
            .iter()
            .position(is)
            .map(|i| start + i)
            .or_else(|| before.iter().position(is))?;
        self.at = i + 1;
        Some(&self.nodes[i])
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use super::*;

    #[test]
    fn repeated_spans_get_distinct_instances() {
        let span = |n: u64| Span::from_raw(NonZeroU64::new((1 << 48) | n).unwrap());
        let (a, b) = (span(2), span(3));
        let root = Origin::ROOT;
        let mut locator = Locator::default();
        let first = locator.locate(a, Made::Evaluated, root);
        let other = locator.locate(b, Made::Evaluated, root);
        let paragraph = locator.locate(a, Made::Paragraph, root);
        let second = locator.locate(a, Made::Evaluated, root);
        assert_eq!(first.source, second.source);
        assert_eq!((first.instance, second.instance), (0, 1));
        assert_eq!(other.instance, 0);
        assert_ne!(first, second);
        // What the model makes is counted apart.
        assert_eq!(paragraph.instance, 1 << 62);
        assert_ne!(paragraph, first);
        // No element is detached.
        let detached = locator.locate(Span::detached(), Made::Evaluated, root);
        assert_ne!(detached, Location::DETACHED);
    }

    /// A locator takes over what another counted from a fresh start only
    /// when none of its keys was counted here, and changes nothing when it
    /// does not; after it does, it numbers as if it had counted them (#647).
    #[test]
    fn adopting_counts_numbers_as_counting_in_place() {
        let span = |n: u64| Span::from_raw(NonZeroU64::new((1 << 48) | n).unwrap());
        let (a, b, c) = (span(2), span(3), span(4));
        let root = Origin::ROOT;
        // A block with `b` twice, counted on its own.
        let mut block = Locator::default();
        block.locate(b, Made::Evaluated, root);
        block.locate(b, Made::Evaluated, root);
        let counted = block.counted();

        // In place: `a`, the block, then `b` and `c` again.
        let mut in_place = Locator::default();
        in_place.locate(a, Made::Evaluated, root);
        in_place.locate(b, Made::Evaluated, root);
        in_place.locate(b, Made::Evaluated, root);
        let after = [b, c].map(|s| in_place.locate(s, Made::Evaluated, root));

        let mut adopting = Locator::default();
        adopting.locate(a, Made::Evaluated, root);
        assert!(adopting.adopt(&counted));
        let adopted = [b, c].map(|s| adopting.locate(s, Made::Evaluated, root));
        assert_eq!(adopted, after);
        assert_eq!(adopted[0].instance, 2);

        // A locator that counted `b` already refuses, and is unchanged.
        let mut refusing = Locator::default();
        refusing.locate(b, Made::Evaluated, root);
        assert!(!refusing.adopt(&counted));
        assert_eq!(refusing.locate(b, Made::Evaluated, root).instance, 1);
        assert_eq!(refusing.locate(c, Made::Evaluated, root).instance, 0);
    }

    #[test]
    fn origins_are_counted_apart() {
        let span = Span::from_raw(NonZeroU64::new((1 << 48) | 2).unwrap());
        let call = |n: u64| Frame::Call {
            span: Span::from_raw(NonZeroU64::new((1 << 48) | n).unwrap()),
        };
        let (x, y) = (Origin::ROOT.within(call(7)), Origin::ROOT.within(call(8)));
        // Two orders of the same instances: an origin's instances do not
        // depend on another origin's.
        let mut one = Locator::default();
        let a = one.locate(span, Made::Evaluated, x);
        let b = one.locate(span, Made::Evaluated, y);
        let mut two = Locator::default();
        let root = two.locate(span, Made::Evaluated, Origin::ROOT);
        let b2 = two.locate(span, Made::Evaluated, y);
        let a2 = two.locate(span, Made::Evaluated, x);
        assert_eq!((a, b), (a2, b2));
        assert_ne!(a, b);
        assert_eq!(root.instance, 0);
        for location in [a, b] {
            assert_ne!(location.instance & Locator::KEYED, 0);
        }
        // A second instance of one origin is told apart by its number.
        let again = one.locate(span, Made::Evaluated, x);
        assert_ne!(again, a);
    }

    #[test]
    fn frames_compose() {
        let span = |n: u64| Span::from_raw(NonZeroU64::new((1 << 48) | n).unwrap());
        let iteration = |index| Frame::Iteration {
            span: span(4),
            index,
            item: index,
        };
        let root = Origin::ROOT;
        assert_ne!(root.within(iteration(0)), root);
        assert_ne!(root.within(iteration(0)), root.within(iteration(1)));
        // The order of frames counts.
        let call = Frame::Call { span: span(5) };
        assert_ne!(
            root.within(iteration(0)).within(call),
            root.within(call).within(iteration(0))
        );
        // Nesting under the root, or the root under anything, changes
        // nothing.
        let x = root.within(call);
        let y = root.within(iteration(0));
        assert_eq!(root.nested(x), x);
        assert_eq!(x.nested(root), x);
        // An origin nested in itself keeps what tells it apart.
        assert_ne!(x.nested(x), x);
        assert_ne!(x.nested(x), y.nested(y));
        assert_ne!(x.nested(y), y.nested(x));
    }
}
