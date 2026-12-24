//! Selectors (SPEC §5.1): compiled selectors, their specificity, what they
//! need to see of the document, and matching.
//!
//! Matching does not walk the document. It sees a node through a
//! [`NodeView`]: the node's name, classes, label and tested fields, and only
//! as much of its position, siblings and children as the build's rules use
//! ([`Needs`]). Ancestors are seen through views of their own. Two nodes
//! with equal views and equal ancestor views match the same rules, so the
//! style stage matches a node again only when its view changes: after an
//! insertion that is the inserted node, and the siblings whose position or
//! previous siblings some rule tests (SPEC §5.1).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use ecow::{EcoString, EcoVec};
use folio_component::{Name, QualifiedName};

use crate::eval::{self, ops};

pub use folio_syntax::ast::{AttrOp, Combinator};

/// The name a node has for selectors.
#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum NodeName {
    /// An element: a built-in name, or a component element qualified with
    /// its namespace.
    Element(QualifiedName),
    /// A part of an element: the content of a slot or of a content field
    /// other than the body, such as `solution` in `example > solution`.
    Part(Name),
    /// A page master: `page`.
    Page,
}

/// What selectors see of a node itself.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Subject {
    /// Its name.
    pub name: NodeName,
    /// Its classes.
    pub classes: EcoVec<EcoString>,
    /// Its label.
    pub label: Option<EcoString>,
    /// The fields that attribute tests of the build's rules name, sorted by
    /// name; a field that is not set is left out.
    pub fields: EcoVec<(EcoString, Attr)>,
}

/// The value of a field as attribute tests see it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum Attr {
    /// A number, string, boolean or label.
    Value(eval::Value),
    /// Content, arrays and other values that tests can only find set.
    Set,
}

impl Attr {
    /// The field's value as attribute tests see it, or `None` if it counts
    /// as not set.
    pub fn of(value: &eval::Value) -> Option<Self> {
        use eval::Value as V;
        Some(match value {
            V::None => return None,
            V::Bool(_) | V::Int(_) | V::Float(_) | V::Str(_) | V::Ratio(_) | V::Length(_) => {
                Self::Value(value.clone())
            }
            V::Label(label) => Self::Value(V::Str(label.clone())),
            V::Content(content) if content.is_empty() => return None,
            _ => Self::Set,
        })
    }
}

/// A node's position among its siblings, as far as rules test it.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub struct Position {
    /// Whether it is the first element among its siblings: `:first`.
    pub first: bool,
    /// Whether it is the last: `:last`.
    pub last: bool,
    /// Its position from 1: `:nth(n)`.
    pub index: u32,
    /// Its place in a table: `:nth-col(n)`, `:nth-row(n)`, `:header`.
    pub cell: CellPlace,
    /// Whether it is a left-hand page: `page:left` (SPEC §7.1).
    pub left: bool,
    /// Whether it is a right-hand page: `page:right`.
    pub right: bool,
}

/// Where a block of a grid starts, as far as rules test it. A node that has
/// no place, outside a table or not placed by layout, has 0 and `None`.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub struct CellPlace {
    /// Its column, from 1: `:nth-col(n)`.
    pub column: u32,
    /// Its row, from 1, header rows counted: `:nth-row(n)`.
    pub row: u32,
    /// Whether that is a header row: `:header`.
    pub header: Option<bool>,
}

/// What matching sees of a node (see the module documentation).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct NodeView {
    /// The node itself.
    pub subject: Subject,
    /// Its position, with only the parts that rules test.
    pub pos: Position,
    /// Its previous siblings, nearest first, as far back as `+` chains
    /// reach.
    pub prev: EcoVec<NodeView>,
    /// Its direct children, if a `:has` rule may test them.
    pub children: EcoVec<Subject>,
}

/// What rules need to see of a node beyond its subject: in the compound
/// they style (the subject), or in the compounds before it (the context:
/// ancestors and previous siblings).
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub struct Need {
    /// `:first`.
    pub first: bool,
    /// `:last`.
    pub last: bool,
    /// `:nth(n)`.
    pub index: bool,
    /// `:nth-col(n)`.
    pub column: bool,
    /// `:nth-row(n)`.
    pub row: bool,
    /// `:header`.
    pub header: bool,
    /// How many previous siblings `+` chains look at.
    pub prev: usize,
    /// `:has(..)`.
    pub children: bool,
}

impl Need {
    /// Whether any rule depends on siblings here: an insertion then
    /// changes the views of the siblings of the inserted node (SPEC §5.1).
    pub fn has_sibling_dependencies(&self) -> bool {
        self.last || self.index || self.cell() || self.prev > 0 || self.first
    }

    /// Whether any rule tests a node's place in a table here.
    fn cell(&self) -> bool {
        self.column || self.row || self.header
    }

    /// The parts of a place in a table this need keeps.
    pub fn place(&self, full: CellPlace) -> CellPlace {
        CellPlace {
            column: if self.column { full.column } else { 0 },
            row: if self.row { full.row } else { 0 },
            header: full.header.filter(|_| self.header),
        }
    }

    fn union(self, other: Self) -> Self {
        Self {
            first: self.first || other.first,
            last: self.last || other.last,
            index: self.index || other.index,
            column: self.column || other.column,
            row: self.row || other.row,
            header: self.header || other.header,
            prev: self.prev.max(other.prev),
            children: self.children || other.children,
        }
    }

    /// The parts of a position this need keeps.
    pub fn position(&self, full: Position) -> Position {
        Position {
            first: self.first && full.first,
            last: self.last && full.last,
            index: if self.index { full.index } else { 0 },
            cell: self.place(full.cell),
            // Elements are on no side.
            left: false,
            right: false,
        }
    }
}

/// What a set of rules needs to see of nodes, by the nodes' names: a
/// compound that names an element adds what it tests only to the views of
/// nodes of that name. `heading[level=1]` makes headings show their level
/// and no other node; `heading + paragraph` makes paragraphs show their
/// previous sibling, as subjects, and headings what the rule tests of
/// them, as context.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Needs {
    /// What compounds without a name need, of every node.
    any: NameNeeds,
    /// What nodes of a name need: what compounds of that name need, and
    /// what compounds without a name do.
    named: BTreeMap<NodeName, NameNeeds>,
}

/// What a set of rules needs to see of the nodes of one name.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct NameNeeds {
    /// As the node being styled.
    pub subject: Need,
    /// As an ancestor or a previous sibling.
    pub context: Need,
    /// The fields attribute tests name.
    pub fields: BTreeSet<EcoString>,
}

/// The part a node plays for a selector.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum Role {
    /// The node being styled.
    Subject,
    /// An ancestor or a previous sibling of it.
    Context,
}

impl NameNeeds {
    /// What a node needs in a role.
    pub fn need(&self, role: Role) -> &Need {
        match role {
            Role::Subject => &self.subject,
            Role::Context => &self.context,
        }
    }

    fn extend(&mut self, other: &Self) {
        self.subject = self.subject.union(other.subject);
        self.context = self.context.union(other.context);
        self.fields.extend(other.fields.iter().cloned());
    }
}

impl Needs {
    /// Whether any rule tests a node's place in a table (`:nth-col(n)`,
    /// `:nth-row(n)`, `:header`), so that grids' blocks need placing.
    pub fn any_cell(&self) -> bool {
        std::iter::once(&self.any)
            .chain(self.named.values())
            .any(|needs| needs.subject.cell() || needs.context.cell())
    }

    /// What the rules need to see of a node of a name.
    pub fn of(&self, name: &NodeName) -> &NameNeeds {
        self.named.get(name).unwrap_or(&self.any)
    }

    /// Adds what a selector needs.
    pub fn add(&mut self, selector: &Selector) {
        let last = selector.steps.len() - 1;
        let mut run = 0;
        for (i, (combinator, compound)) in selector.steps.iter().enumerate() {
            run = match combinator {
                Some(Combinator::NextSibling) => run + 1,
                _ => 0,
            };
            let ends_segment = selector
                .steps
                .get(i + 1)
                .is_none_or(|(c, _)| *c != Some(Combinator::NextSibling));
            let mut add = NameNeeds::default();
            let need = compound.need();
            if i == last {
                add.subject = need;
                add.subject.prev = run;
            } else {
                add.context = need;
                if ends_segment {
                    add.context.prev = run;
                }
            }
            compound.own_fields(&mut add.fields);
            self.add_for(compound.name.as_ref(), &add);
            // The children that `:has` tests are seen with the fields its
            // compounds name, as nodes of their own names.
            for inner in compound.has_children() {
                let mut add = NameNeeds::default();
                inner.own_fields(&mut add.fields);
                self.add_for(inner.name.as_ref(), &add);
            }
        }
    }

    /// Adds what the nodes of a name need, or every node for `None`.
    fn add_for(&mut self, name: Option<&NodeName>, add: &NameNeeds) {
        match name {
            Some(name) => self
                .named
                .entry(name.clone())
                .or_insert_with(|| self.any.clone())
                .extend(add),
            None => {
                self.any.extend(add);
                for needs in self.named.values_mut() {
                    needs.extend(add);
                }
            }
        }
    }

    /// Adds what another set needs.
    pub fn extend(&mut self, other: &Self) {
        self.add_for(None, &other.any);
        for (name, needs) in &other.named {
            self.add_for(Some(name), needs);
        }
    }
}

/// A compiled selector: compound selectors joined by combinators.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Selector {
    /// The compounds from left to right, each with the combinator that
    /// joins it to the one before (`None` for the first).
    pub steps: EcoVec<(Option<Combinator>, Compound)>,
}

/// The specificity of a selector: ids, then classes, attribute tests and
/// pseudo-classes, then element names (SPEC §5.1). Each count saturates
/// at `u16::MAX`.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Specificity(pub u16, pub u16, pub u16);

impl Selector {
    /// The selector's specificity.
    pub fn specificity(&self) -> Specificity {
        let mut out = Specificity::default();
        for (_, compound) in &self.steps {
            compound.add_specificity(&mut out);
        }
        out
    }

    /// The compound that the selector styles.
    pub fn subject(&self) -> &Compound {
        &self.steps.last().expect("a selector has a compound").1
    }

    /// Whether the selector matches the node whose view is `chain[0]`, with
    /// the views of its ancestors after it, nearest first.
    ///
    /// Matching is polynomial in the chain's length: a descendant
    /// combinator tries each ancestor, and a place in the chain where the
    /// compounds up to some step failed to match is remembered, so another
    /// way of reaching it from a later step does not try it again.
    pub fn matches(&self, chain: &[&NodeView]) -> bool {
        !chain.is_empty()
            && self.match_at(
                self.steps.len() - 1,
                At {
                    level: 0,
                    offset: 0,
                },
                chain,
                &mut Failures::default(),
            )
    }

    fn match_at(&self, i: usize, at: At, chain: &[&NodeView], failed: &mut Failures) -> bool {
        let (combinator, compound) = &self.steps[i];
        if failed.contains(i, at) {
            return false;
        }
        let Some(view) = at.view(chain) else {
            return false;
        };
        if !compound.matches(view) {
            return false;
        }
        if i == 0 {
            return true;
        }
        let found = match combinator.expect("compounds after the first have a combinator") {
            Combinator::Child => at
                .parent(chain)
                .is_some_and(|p| self.match_at(i - 1, p, chain, failed)),
            Combinator::Descendant => {
                let mut ancestor = at.parent(chain);
                let mut found = false;
                while let Some(p) = ancestor {
                    if self.match_at(i - 1, p, chain, failed) {
                        found = true;
                        break;
                    }
                    ancestor = p.parent(chain);
                }
                found
            }
            Combinator::NextSibling => at
                .prev(chain)
                .is_some_and(|p| self.match_at(i - 1, p, chain, failed)),
        };
        // Only a compound that a descendant combinator joins to the next
        // can be reached from more than one place, so only its failures
        // are worth remembering: through `>` and `+` each place has one
        // way in, and that way in is remembered if it can recur.
        if !found
            && self
                .steps
                .get(i + 1)
                .is_some_and(|(c, _)| *c == Some(Combinator::Descendant))
        {
            failed.insert(i, at);
        }
        found
    }
}

/// A compound of a selector whose node a rule on component states asks
/// for ([`Selector::ways`]): the compound at step `step`, or the child
/// that its pseudo-class `has`, a `:has(..)` by index, tests.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct Asked {
    /// The step, from the left.
    pub step: usize,
    /// The `:has(..)` among the compound's pseudo-classes, whose child is
    /// asked for in place of the compound's own node.
    pub has: Option<usize>,
}

/// The node an [`Asked`] compound took in one way of matching a selector.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Spot {
    /// Which of the compounds asked for, by index.
    pub asked: usize,
    /// How many levels above the node matched.
    pub level: usize,
    /// How many siblings before the node of that level, as `+` counts them.
    pub offset: usize,
    /// For the child of a `:has(..)`, which one of the children it tests.
    pub child: Option<usize>,
}

/// The ways a selector matches a node ([`Selector::ways`]), each with the
/// spots its compounds took, and whether there were more than the limit.
pub type Ways = (Vec<Vec<Spot>>, bool);

impl Selector {
    /// Every way the selector matches the node whose view is `chain[0]`
    /// ([`matches`](Self::matches)), told apart by the nodes that the
    /// compounds `asked` take: at most `limit` of them. Two ways that differ
    /// only in what another compound takes are one.
    ///
    /// The ways up to a step at a place are found once, so where no
    /// compound asked for takes more than one node this costs no more than
    /// matching does.
    pub fn ways(&self, chain: &[&NodeView], asked: &[Asked], limit: usize) -> Ways {
        let mut search = WaySearch {
            selector: self,
            chain,
            asked,
            limit,
            found: HashMap::new(),
            more: false,
        };
        let subject = At {
            level: 0,
            offset: 0,
        };
        let ways = search.at(self.steps.len() - 1, subject);
        (ways.iter().cloned().collect(), search.more)
    }
}

/// The ways up to a step at a place, shared by the places that lead to it.
type FoundWays = Rc<BTreeSet<Vec<Spot>>>;

/// The search of [`Selector::ways`].
struct WaySearch<'a> {
    selector: &'a Selector,
    chain: &'a [&'a NodeView],
    asked: &'a [Asked],
    limit: usize,
    /// The ways up to each step at each place tried.
    found: HashMap<(usize, usize, usize), FoundWays>,
    /// Whether some place had more ways than the limit.
    more: bool,
}

impl WaySearch<'_> {
    /// The ways the compounds up to step `i` match with it at `at`.
    fn at(&mut self, i: usize, at: At) -> FoundWays {
        let key = (i, at.level, at.offset);
        if let Some(found) = self.found.get(&key) {
            return found.clone();
        }
        let found = Rc::new(self.search(i, at));
        self.found.insert(key, found.clone());
        found
    }

    fn search(&mut self, i: usize, at: At) -> BTreeSet<Vec<Spot>> {
        let (combinator, compound) = &self.selector.steps[i];
        let Some(view) = at.view(self.chain).filter(|view| compound.matches(view)) else {
            return BTreeSet::new();
        };
        let mut ways = BTreeSet::new();
        match combinator.filter(|_| i > 0) {
            None => {
                ways.insert(Vec::new());
            }
            Some(Combinator::Child) => {
                if let Some(parent) = at.parent(self.chain) {
                    ways.extend(self.at(i - 1, parent).iter().cloned());
                }
            }
            Some(Combinator::Descendant) => {
                let mut ancestor = at.parent(self.chain);
                while let Some(place) = ancestor {
                    ways.extend(self.at(i - 1, place).iter().cloned());
                    ancestor = place.parent(self.chain);
                }
            }
            Some(Combinator::NextSibling) => {
                if let Some(prev) = at.prev(self.chain) {
                    ways.extend(self.at(i - 1, prev).iter().cloned());
                }
            }
        }
        for (index, asked) in self.asked.iter().enumerate() {
            if asked.step != i || ways.is_empty() {
                continue;
            }
            let children: Vec<Option<usize>> = match asked.has {
                None => vec![None],
                Some(has) => {
                    let Some(Pseudo::Has(inner)) = compound.pseudos.get(has) else {
                        continue;
                    };
                    let children = view.children.iter().enumerate();
                    children
                        .filter(|(_, child)| inner.matches_child(child))
                        .map(|(c, _)| Some(c))
                        .collect()
                }
            };
            let mut longer = BTreeSet::new();
            'all: for way in &ways {
                for &child in &children {
                    if longer.len() == self.limit {
                        self.more = true;
                        break 'all;
                    }
                    let mut way = way.clone();
                    way.push(Spot {
                        asked: index,
                        level: at.level,
                        offset: at.offset,
                        child,
                    });
                    longer.insert(way);
                }
            }
            ways = longer;
        }
        while ways.len() > self.limit {
            self.more = true;
            ways.pop_last();
        }
        ways
    }
}

/// The places in a chain of views from which the compounds up to a step
/// failed to match although the step's own compound matched there:
/// `(step, level, offset)`. Only a selector with a descendant combinator
/// before its third compound, or a later one, records any, so the set is
/// allocated only when it is first needed.
#[derive(Default)]
struct Failures(Option<HashSet<(usize, usize, usize)>>);

impl Failures {
    fn contains(&self, i: usize, at: At) -> bool {
        self.0
            .as_ref()
            .is_some_and(|set| set.contains(&(i, at.level, at.offset)))
    }

    fn insert(&mut self, i: usize, at: At) {
        self.0
            .get_or_insert_with(HashSet::new)
            .insert((i, at.level, at.offset));
    }
}

/// A place in a chain of views: an ancestor level, and a previous sibling
/// of the node at that level (0 for the node itself).
#[derive(Debug, Copy, Clone)]
struct At {
    level: usize,
    offset: usize,
}

impl At {
    fn view<'a>(self, chain: &[&'a NodeView]) -> Option<&'a NodeView> {
        let node = chain.get(self.level)?;
        match self.offset {
            0 => Some(node),
            k => node.prev.get(k - 1),
        }
    }

    fn parent(self, chain: &[&NodeView]) -> Option<Self> {
        (self.level + 1 < chain.len()).then_some(Self {
            level: self.level + 1,
            offset: 0,
        })
    }

    fn prev(self, chain: &[&NodeView]) -> Option<Self> {
        let node = chain.get(self.level)?;
        (self.offset < node.prev.len()).then_some(Self {
            level: self.level,
            offset: self.offset + 1,
        })
    }
}

/// A compound selector: `heading[level=1]:first`.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Compound {
    /// The name, if the compound has one.
    pub name: Option<NodeName>,
    /// Classes the node must have.
    pub classes: EcoVec<EcoString>,
    /// The label the node must have: `#{fig:ball}`.
    pub label: Option<EcoString>,
    /// Attribute tests.
    pub attrs: EcoVec<AttrTest>,
    /// Structural pseudo-classes.
    pub pseudos: EcoVec<Pseudo>,
}

/// An attribute test: `[level=1]`, `[marks>3]`, `[title]`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct AttrTest {
    /// The field.
    pub field: EcoString,
    /// The comparison and the value compared with; `None` tests that the
    /// field is set.
    pub test: Option<(AttrOp, eval::Value)>,
}

/// A structural pseudo-class.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum Pseudo {
    /// `:first`.
    First,
    /// `:last`.
    Last,
    /// `:nth(n)`, from 1.
    Nth(u32),
    /// `:nth-col(n)`, from 1.
    NthCol(u32),
    /// `:nth-row(n)`, from 1.
    NthRow(u32),
    /// `:header`: in a table's header rows.
    Header,
    /// `:has(child)`: a direct child matches the compound, whose only
    /// pseudo-classes are `:not` of compounds without any.
    Has(Box<Compound>),
    /// `:not(compound)`: the node does not match the compound, which holds
    /// no `:not` of its own (D-1342-1).
    Not(Box<Compound>),
    /// `:left`: a left-hand page (SPEC §7.1).
    Left,
    /// `:right`: a right-hand page.
    Right,
}

impl Compound {
    fn need(&self) -> Need {
        let mut need = Need::default();
        for pseudo in &self.pseudos {
            match pseudo {
                Pseudo::First => need.first = true,
                Pseudo::Last => need.last = true,
                Pseudo::Nth(_) => need.index = true,
                Pseudo::NthCol(_) => need.column = true,
                Pseudo::NthRow(_) => need.row = true,
                Pseudo::Header => need.header = true,
                Pseudo::Has(_) => need.children = true,
                // What `:not` tests, the node sees as if tested itself.
                Pseudo::Not(inner) => need = need.union(inner.need()),
                // Only pages are on a side, and their views say which.
                Pseudo::Left | Pseudo::Right => {}
            }
        }
        need
    }

    /// The fields the compound's own attribute tests name, and those of
    /// its `:not`, which tests the same node, without those of `:has`.
    fn own_fields(&self, out: &mut BTreeSet<EcoString>) {
        out.extend(self.attrs.iter().map(|a| a.field.clone()));
        for pseudo in &self.pseudos {
            if let Pseudo::Not(inner) = pseudo {
                inner.own_fields(out);
            }
        }
    }

    /// The compounds of the compound's `:has`, and of the `:has` in its
    /// `:not`, which test the node's children.
    fn has_children(&self) -> impl Iterator<Item = &Compound> {
        self.pseudos.iter().flat_map(|pseudo| {
            let (own, negated): (Option<&Compound>, Option<&Compound>) = match pseudo {
                Pseudo::Has(inner) => (Some(inner), None),
                Pseudo::Not(inner) => (None, Some(inner)),
                _ => (None, None),
            };
            own.into_iter().chain(
                negated
                    .into_iter()
                    .flat_map(|n| n.pseudos.iter())
                    .filter_map(|p| match p {
                        Pseudo::Has(inner) => Some(&**inner),
                        _ => None,
                    }),
            )
        })
    }

    fn add_specificity(&self, out: &mut Specificity) {
        // Each count saturates, so that a generated selector with more
        // than 65,535 classes neither overflows nor wraps to a low
        // specificity (SPEC §5.1).
        let count = |n: usize| u16::try_from(n).unwrap_or(u16::MAX);
        if self.label.is_some() {
            out.0 = out.0.saturating_add(1);
        }
        out.1 = out
            .1
            .saturating_add(count(self.classes.len().saturating_add(self.attrs.len())));
        if self.name.is_some() {
            out.2 = out.2.saturating_add(1);
        }
        for pseudo in &self.pseudos {
            match pseudo {
                // `:has` and `:not` count as their arguments do, as in
                // CSS.
                Pseudo::Has(inner) | Pseudo::Not(inner) => inner.add_specificity(out),
                _ => out.1 = out.1.saturating_add(1),
            }
        }
    }

    /// The compounds of the compound's `:not`, which test the same node.
    pub(crate) fn negated(&self) -> impl Iterator<Item = &Compound> {
        self.pseudos.iter().filter_map(|pseudo| match pseudo {
            Pseudo::Not(inner) => Some(&**inner),
            _ => None,
        })
    }

    /// The classes the compound tests, those its `:not` leave out too.
    pub(crate) fn tested_classes(&self) -> impl Iterator<Item = &EcoString> {
        self.classes
            .iter()
            .chain(self.negated().flat_map(|inner| &inner.classes))
    }

    /// Whether the compound, which matches pages, tells one from another:
    /// by a master's name, as the first or by its side, in a `:not` too.
    pub(crate) fn tells_pages_apart(&self) -> bool {
        !self.classes.is_empty()
            || self.pseudos.iter().any(|pseudo| match pseudo {
                Pseudo::Not(inner) => {
                    matches!(inner.name, None | Some(NodeName::Page)) && inner.tells_pages_apart()
                }
                Pseudo::First | Pseudo::Left | Pseudo::Right => true,
                // The same of every page.
                Pseudo::Last
                | Pseudo::Nth(_)
                | Pseudo::NthCol(_)
                | Pseudo::NthRow(_)
                | Pseudo::Header
                | Pseudo::Has(_) => false,
            })
    }

    /// Whether the compound matches a node.
    fn matches(&self, view: &NodeView) -> bool {
        self.matches_placed(view, false)
    }

    /// [`matches`](Self::matches), where a node without a place in a
    /// table passes `:nth-col(n)`, `:nth-row(n)` and `:header` if
    /// `unplaced`. The compound of a `:not` is tested so:
    /// `:not(:nth-col(2))` matches what is in another column, and neither
    /// a node outside a table nor a cell that layout has not placed, whose
    /// `display` decides whether it takes a place at all (D-1342-1).
    fn matches_placed(&self, view: &NodeView, unplaced: bool) -> bool {
        let at = |place: u32, n: u32| place == n || (unplaced && place == 0);
        self.matches_subject(&view.subject)
            && self.pseudos.iter().all(|pseudo| match pseudo {
                Pseudo::First => view.pos.first,
                Pseudo::Last => view.pos.last,
                Pseudo::Nth(n) => view.pos.index == *n,
                Pseudo::NthCol(n) => at(view.pos.cell.column, *n),
                Pseudo::NthRow(n) => at(view.pos.cell.row, *n),
                Pseudo::Header => view.pos.cell.header.unwrap_or(unplaced),
                Pseudo::Has(inner) => view.children.iter().any(|c| inner.matches_child(c)),
                Pseudo::Not(inner) => !inner.matches_placed(view, true),
                Pseudo::Left => view.pos.left,
                Pseudo::Right => view.pos.right,
            })
    }

    /// Whether the compound of a `:has` matches a child, which is seen
    /// without its position or children: its only pseudo-classes are
    /// `:not` of a compound without any (`:has(part:not(.easy))`).
    fn matches_child(&self, child: &Subject) -> bool {
        self.matches_subject(child)
            && self.pseudos.iter().all(|pseudo| match pseudo {
                Pseudo::Not(inner) => !inner.matches_subject(child),
                _ => false,
            })
    }

    /// Whether the compound matches a node, apart from its pseudo-classes.
    fn matches_subject(&self, subject: &Subject) -> bool {
        self.name.as_ref().is_none_or(|n| *n == subject.name)
            && self
                .label
                .as_ref()
                .is_none_or(|l| Some(l) == subject.label.as_ref())
            && self.classes.iter().all(|c| subject.classes.contains(c))
            && self.attrs.iter().all(|a| a.matches(subject))
    }
}

impl AttrTest {
    fn matches(&self, subject: &Subject) -> bool {
        let value = subject
            .fields
            .binary_search_by(|(f, _)| f.as_str().cmp(&self.field))
            .ok()
            .map(|i| &subject.fields[i].1);
        let Some(value) = value else {
            return matches!(self.test, Some((AttrOp::Neq, _)));
        };
        let Some((op, expected)) = &self.test else {
            return true;
        };
        let Attr::Value(value) = value else {
            return *op == AttrOp::Neq;
        };
        match op {
            AttrOp::Eq => ops::equal(value, expected),
            AttrOp::Neq => !ops::equal(value, expected),
            AttrOp::Lt => ops::compare(value, expected).is_ok_and(|o| o.is_lt()),
            AttrOp::Leq => ops::compare(value, expected).is_ok_and(|o| o.is_le()),
            AttrOp::Gt => ops::compare(value, expected).is_ok_and(|o| o.is_gt()),
            AttrOp::Geq => ops::compare(value, expected).is_ok_and(|o| o.is_ge()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn el(name: &str) -> NodeName {
        NodeName::Element(QualifiedName::unqualified(Name::new(name).unwrap()))
    }

    fn compound(name: &str) -> Compound {
        Compound {
            name: Some(el(name)),
            ..Compound::default()
        }
    }

    fn subject(name: &str) -> Subject {
        Subject {
            name: el(name),
            classes: EcoVec::new(),
            label: None,
            fields: EcoVec::new(),
        }
    }

    fn view(name: &str) -> NodeView {
        NodeView {
            subject: subject(name),
            pos: Position::default(),
            prev: EcoVec::new(),
            children: EcoVec::new(),
        }
    }

    fn selector(steps: &[(Option<Combinator>, Compound)]) -> Selector {
        Selector {
            steps: steps.iter().cloned().collect(),
        }
    }

    #[test]
    fn combinators() {
        use Combinator::*;
        let doc = view("doc");
        let section = view("section");
        let mut paragraph = view("paragraph");
        paragraph.prev.push(view("heading"));

        let descendant = selector(&[
            (None, compound("doc")),
            (Some(Descendant), compound("paragraph")),
        ]);
        assert!(descendant.matches(&[&paragraph, &section, &doc]));
        let child = selector(&[
            (None, compound("doc")),
            (Some(Child), compound("paragraph")),
        ]);
        assert!(!child.matches(&[&paragraph, &section, &doc]));
        let sibling = selector(&[
            (None, compound("heading")),
            (Some(NextSibling), compound("paragraph")),
        ]);
        assert!(sibling.matches(&[&paragraph, &section, &doc]));
        // The heading's parent is the paragraph's.
        let scoped = selector(&[
            (None, compound("section")),
            (Some(Child), compound("heading")),
            (Some(NextSibling), compound("paragraph")),
        ]);
        assert!(scoped.matches(&[&paragraph, &section, &doc]));
        assert_eq!(scoped.specificity(), Specificity(0, 0, 3));

        let mut needs = Needs::default();
        needs.add(&scoped);
        let of_paragraph = needs.of(&el("paragraph"));
        assert_eq!(of_paragraph.subject.prev, 1);
        assert_eq!(of_paragraph.context.prev, 0);
        assert!(of_paragraph.subject.has_sibling_dependencies());
        // Only paragraphs see their previous siblings.
        assert_eq!(needs.of(&el("heading")).subject.prev, 0);
        assert_eq!(needs.of(&el("list")), &NameNeeds::default());
        let mut needs = Needs::default();
        needs.add(&descendant);
        let of_paragraph = needs.of(&el("paragraph"));
        assert!(!of_paragraph.subject.has_sibling_dependencies());
        assert!(!of_paragraph.context.has_sibling_dependencies());
    }

    /// Every way of matching is found, told apart by what the compounds
    /// asked for take alone.
    #[test]
    fn ways() {
        use Combinator::*;
        let mut paragraph = view("paragraph");
        let mut before = view("paragraph");
        before.children = ["strong", "lamp", "lamp"]
            .map(subject)
            .into_iter()
            .collect();
        paragraph.prev.push(before);
        let (inner, outer) = (view("section"), view("section"));
        let doc = view("doc");
        let chain = [&paragraph, &inner, &outer, &doc];

        let mut has = compound("paragraph");
        has.pseudos.push(Pseudo::Has(Box::new(compound("lamp"))));
        let rule = selector(&[
            (None, compound("section")),
            (Some(Descendant), has),
            (Some(NextSibling), compound("paragraph")),
        ]);
        let lamp = Asked {
            step: 1,
            has: Some(0),
        };
        let section = Asked { step: 0, has: None };
        let spot = |asked, level, offset, child| Spot {
            asked,
            level,
            offset,
            child,
        };
        // Either lamp, whichever section is around them.
        assert_eq!(
            rule.ways(&chain, &[lamp], 10),
            (
                vec![vec![spot(0, 0, 1, Some(1))], vec![spot(0, 0, 1, Some(2))]],
                false
            )
        );
        let (all, more) = rule.ways(&chain, &[section, lamp], 10);
        assert_eq!((all.len(), more), (4, false));
        let (some, more) = rule.ways(&chain, &[section, lamp], 3);
        assert_eq!((some.len(), more), (3, true));
        assert_eq!(rule.ways(&chain, &[], 10), (vec![Vec::new()], false));
        assert_eq!(rule.ways(&chain[1..], &[lamp], 10), (Vec::new(), false));
    }

    #[test]
    fn needs_by_name() {
        use Combinator::*;
        let mut level = compound("heading");
        level.attrs.push(AttrTest {
            field: "level".into(),
            test: Some((AttrOp::Eq, eval::Value::Int(1))),
        });
        let mut first = Compound::default();
        first.classes.push("x".into());
        first.pseudos.push(Pseudo::First);
        let mut has = compound("figure");
        let mut marked = compound("strong");
        marked.attrs.push(AttrTest {
            field: "marks".into(),
            test: None,
        });
        has.pseudos.push(Pseudo::Has(Box::new(marked)));

        let mut needs = Needs::default();
        needs.add(&selector(&[(None, level)]));
        needs.add(&selector(&[(None, has)]));
        fn fields(needs: &Needs, name: &str) -> Vec<String> {
            needs
                .of(&el(name))
                .fields
                .iter()
                .map(|f| f.to_string())
                .collect()
        }
        assert_eq!(fields(&needs, "heading"), ["level"]);
        assert_eq!(fields(&needs, "strong"), ["marks"]);
        assert!(fields(&needs, "paragraph").is_empty());
        assert!(needs.of(&el("figure")).subject.children);
        assert!(!needs.of(&el("heading")).subject.children);

        // A compound without a name tests every node, whether its name
        // was seen before or after it.
        needs.add(&selector(&[
            (None, first),
            (Some(Descendant), compound("paragraph")),
        ]));
        for name in ["heading", "strong", "paragraph", "section"] {
            assert!(needs.of(&el(name)).context.first, "{name}");
        }
        assert!(!needs.of(&el("paragraph")).subject.first);
        assert_eq!(fields(&needs, "heading"), ["level"]);
    }

    #[test]
    fn pseudo_classes_and_attributes() {
        let mut heading = view("heading");
        heading.pos = Position {
            first: true,
            last: false,
            index: 1,
            ..Position::default()
        };
        heading
            .subject
            .fields
            .push(("level".into(), Attr::Value(eval::Value::Int(2))));
        heading.children.push(subject("strong"));

        let mut c = compound("heading");
        c.pseudos.push(Pseudo::First);
        c.attrs.push(AttrTest {
            field: "level".into(),
            test: Some((AttrOp::Gt, eval::Value::Int(1))),
        });
        assert!(c.matches(&heading));
        assert_eq!(
            selector(&[(None, c.clone())]).specificity(),
            Specificity(0, 2, 1)
        );
        c.pseudos.push(Pseudo::Nth(2));
        assert!(!c.matches(&heading));

        let mut has = compound("heading");
        has.pseudos.push(Pseudo::Has(Box::new(compound("strong"))));
        assert!(has.matches(&heading));
        assert_eq!(selector(&[(None, has)]).specificity(), Specificity(0, 0, 2));

        let mut unset = compound("heading");
        unset.attrs.push(AttrTest {
            field: "title".into(),
            test: None,
        });
        assert!(!unset.matches(&heading));
    }

    #[test]
    fn negation() {
        let mut heading = view("heading");
        heading.pos.first = true;
        heading
            .subject
            .fields
            .push(("level".into(), Attr::Value(eval::Value::Int(2))));
        heading.children.push(subject("strong"));
        let not = |inner: Compound| {
            let mut c = compound("heading");
            c.pseudos.push(Pseudo::Not(Box::new(inner)));
            c
        };
        let first = Compound {
            pseudos: EcoVec::from([Pseudo::First]),
            ..Compound::default()
        };
        assert!(!not(first.clone()).matches(&heading));
        assert!(not(compound("paragraph")).matches(&heading));
        let mut has = Compound::default();
        has.pseudos.push(Pseudo::Has(Box::new(compound("strong"))));
        assert!(!not(has.clone()).matches(&heading));
        // Specificity is the argument's, as in CSS.
        assert_eq!(
            selector(&[(None, not(first.clone()))]).specificity(),
            Specificity(0, 1, 1)
        );
        assert_eq!(
            selector(&[(None, not(compound("paragraph")))]).specificity(),
            Specificity(0, 0, 2)
        );
        // A `:has` child may be tested by a `:not` of what it is.
        let mut plain = compound("strong");
        plain.pseudos.push(Pseudo::Not(Box::new(Compound {
            classes: EcoVec::from(["x".into()]),
            ..Compound::default()
        })));
        let mut has_plain = compound("heading");
        has_plain.pseudos.push(Pseudo::Has(Box::new(plain)));
        assert!(has_plain.matches(&heading));
        heading.children.make_mut()[0].classes.push("x".into());
        assert!(!has_plain.matches(&heading));

        // What `:not` tests, the subject's view shows: its position, its
        // children and the fields of its attribute tests, and the fields
        // of a `:has` inside it, by the child's name.
        let mut level = Compound::default();
        level.attrs.push(AttrTest {
            field: "level".into(),
            test: Some((AttrOp::Eq, eval::Value::Int(1))),
        });
        let mut marked = compound("strong");
        marked.attrs.push(AttrTest {
            field: "marks".into(),
            test: None,
        });
        let mut has_marked = Compound::default();
        has_marked.pseudos.push(Pseudo::Has(Box::new(marked)));
        let mut needs = Needs::default();
        needs.add(&selector(&[(None, not(first))]));
        needs.add(&selector(&[(None, not(level))]));
        needs.add(&selector(&[(None, not(has_marked))]));
        let of_heading = needs.of(&el("heading"));
        assert!(of_heading.subject.first && of_heading.subject.children);
        assert!(of_heading.fields.contains("level"));
        assert!(needs.of(&el("strong")).fields.contains("marks"));
        assert!(!needs.of(&el("paragraph")).subject.first);
    }

    #[test]
    fn descendant_chains_do_not_backtrack_exponentially() {
        use Combinator::*;
        // `figure list-item … (13×) paragraph` against a paragraph in 28
        // nested list items, with no figure among them: without the memo
        // of failed places this tries every way of choosing 13 ancestors
        // out of 28, some 37 million.
        let paragraph = view("paragraph");
        let item = view("list-item");
        let doc = view("doc");
        let mut chain = vec![&paragraph];
        chain.extend(std::iter::repeat_n(&item, 28));
        chain.push(&doc);
        let mut steps = vec![(None, compound("figure"))];
        steps.extend(std::iter::repeat_n(
            (Some(Descendant), compound("list-item")),
            13,
        ));
        steps.push((Some(Descendant), compound("paragraph")));
        assert!(!selector(&steps).matches(&chain));
        // The same chain with `doc` first matches.
        steps[0].1 = compound("doc");
        assert!(selector(&steps).matches(&chain));
        // Asking for one list item more than the chain has fails, after
        // trying each place once.
        let mut steps = vec![(None, compound("doc"))];
        steps.extend(std::iter::repeat_n(
            (Some(Descendant), compound("list-item")),
            29,
        ));
        steps.push((Some(Descendant), compound("paragraph")));
        assert!(!selector(&steps).matches(&chain));
        steps.remove(1);
        assert!(selector(&steps).matches(&chain));
    }

    #[test]
    fn specificity_saturates() {
        let mut classes = compound("strong");
        classes.classes = std::iter::repeat_n(EcoString::from("a"), 65_536).collect();
        // One compound: the count does not wrap to 0.
        assert_eq!(
            selector(&[(None, classes.clone())]).specificity(),
            Specificity(0, u16::MAX, 1)
        );
        assert!(
            selector(&[(None, classes.clone())]).specificity()
                > selector(&[(None, compound("strong"))]).specificity()
        );
        // Several compounds: the sum does not overflow.
        let mut half = compound("paragraph");
        half.classes = std::iter::repeat_n(EcoString::from("a"), 40_000).collect();
        let sum = selector(&[
            (None, half),
            (Some(Combinator::Descendant), classes.clone()),
        ])
        .specificity();
        assert_eq!(sum, Specificity(0, u16::MAX, 2));
        // Through `:not` too.
        let mut not = compound("strong");
        not.pseudos.push(Pseudo::Not(Box::new(classes.clone())));
        not.pseudos.push(Pseudo::Not(Box::new(classes)));
        assert_eq!(
            selector(&[(None, not)]).specificity(),
            Specificity(0, u16::MAX, 3)
        );
    }
}
