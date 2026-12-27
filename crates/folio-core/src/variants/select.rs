//! The Select stage (SPEC §2.1, §6.2, §6.3): what a variant shows of the
//! document.
//!
//! Select reads the computed `display` and `show-only` of every node of the
//! styled tree, and the conditions of `#in-variant` and `#except-variant`,
//! and makes the document tree and the styled tree that the later stages
//! read:
//!
//! - **Removed**: an element or part whose `display` is `none`, an
//!   `#in-variant` of another variant and an `#except-variant` of this one
//!   are left out of both trees, with everything they hold, so no later
//!   stage counts, sets or emits them (SPEC §6.4). A paragraph, list or
//!   section that the document model made and that holds nothing once they
//!   are gone goes too, and the spaces around a removed inline element
//!   collapse as they would had it never been written.
//! - **Replaced**: `placeholder("…")` keeps the element, which is still
//!   counted and styled, and replaces all of its content with the text.
//! - **Condensed**: `show-only: answer mark` keeps, of an element's
//!   content, the children (elements of the body, or parts) with those
//!   names, whole, and the children that hold one, condensed in the same
//!   way; text and every other child are left out.
//! - **Shown**: `block`, `inline` and `auto` show the node as it is.
//! - **Not placed**: an element shown with a render template whose body
//!   leaves out its body, a slot or a content field (SPEC §5.3) has that
//!   content left out of both trees, as `display: none` leaves it out.
//!
//! - **Spaces**: `hidden` and `space` keep a block element or part,
//!   which is still counted and styled, and leave all of its content out,
//!   as a placeholder does, so that it never reaches the output (SPEC
//!   §6.4). Layout gives the empty block its height ([`Space`]): `hidden`
//!   the height of the content it held, `space` its ruled lines,
//!   its `space-height`, or the content's height times `space-allowance`;
//!   all times `space-scale`.
//!   Where the height is the content's, Select keeps the content as the
//!   variant would show it with `display: block`, for layout to measure in
//!   a discarded layout ([`Space::measure`]). An inline element has no
//!   block to keep, so both leave its content out, with a warning.
//! - **Nodes of a render template** (D-880-1): what a block the template
//!   makes places is withheld alike where the block is shown as a space or
//!   a placeholder ([`crate::style::Expansion::withheld`]): it is taken out
//!   of both trees, and a space measures the block with what it places.
//!
//! Select copies only what changes: an element whose subtree it leaves as
//! it is keeps its content shared with the document tree, and a document
//! that nothing hides is passed on unchanged ([`Selection::root`]).

use crate::style::builtin_id;
use std::collections::{HashMap, HashSet};

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{BODY, ElementKind, Location, Name, QualifiedName, Value as Style};
use folio_syntax::Span;

use crate::db::Db;
use crate::diag::{self, Diagnostic};
use crate::eval::{Content, Element, Node, Value};
use crate::locate::StyledChildren;
use crate::model::collected::{POINT, is_collected, row};
use crate::project::Manifest;
use crate::style::{
    ComputedStyle, Expansion, HEADER_PART, MARKER_PART, MINOR_TICK_PART, NOTE_PART, NodeName,
    Placement, PropId, Properties, StyledNode, TICK_PART, TemplateBlock, VECTOR_PART, placements,
    spaces_in,
};
use crate::variants::condition;

/// What Select made of a document.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Selection {
    /// The `doc` element with what the variant does not show left out, or
    /// `None` when it shows everything, so the document tree is the
    /// selected one.
    pub root: Option<Element>,
    /// The `doc` element's node of the styled tree, with the same nodes
    /// left out.
    pub styled: StyledNode,
    /// The elements and parts whose content `hidden` or `space`
    /// replaced, in the order Select met them: inner ones, within content
    /// kept for measuring, before outer ones.
    pub spaces: EcoVec<Space>,
    /// In a build that shows what its variant hides (`select_ghosts`),
    /// the elements kept that it would leave out, outer ones before inner
    /// ones; empty in every other build.
    pub ghosts: EcoVec<Location>,
    /// The elements whose content a placeholder replaced (`display:
    /// placeholder(..)`), which keep their location with no content.
    pub replaced: EcoVec<Location>,
    /// The tree that is counted, where content is collected (SPEC §6.2):
    /// as `root` and `styled`, but with that content where it is written.
    /// `None` where it is the tree shown.
    pub counted: Option<Box<(Element, StyledNode)>>,
    /// The numbered element of each entry of a collection.
    pub numbered: EcoVec<super::collect::Numbered>,
    /// The elements in the body of a `#collected` that the variant prints,
    /// each with its copy in an entry, once for each entry.
    pub copies: EcoVec<(Location, Location)>,
    /// What the entries of the document's lists with a body and of the
    /// collections printed hold together, or `None` where nothing is
    /// collected or printed.
    pub(crate) entries: Option<crate::model::listed::EntrySize>,
    /// The problems of what is collected, and
    /// a warning for each mode that would keep the space of inline content,
    /// which is left out, as only blocks keep their space. Whoever selects
    /// for a build reports them ([`crate::diag::report_shown`]).
    pub spaceless: EcoVec<Diagnostic>,
    /// The text that is no element's content which render templates place
    /// in nodes that show none of it, and the plain fields that only those
    /// show, by instance: what the leak check looks for (D-880-1).
    pub withheld: EcoVec<WithheldText>,
}

/// Text that the nodes of an instance's render template withhold
/// ([`Selection::withheld`]).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct WithheldText {
    /// The instance.
    pub location: Location,
    /// Where it is written.
    pub span: Span,
    /// The text, node by node.
    pub text: EcoVec<EcoString>,
    /// The plain fields that no other node of the template shows.
    pub fields: EcoVec<Name>,
    /// How a list shows the title of the instance, its caption or else its
    /// body.
    pub title: WithheldTitle,
}

/// What the nodes of an instance's render template withhold of its title.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum WithheldTitle {
    /// Nothing.
    Shown,
    /// All of it: a list leaves the instance out.
    Hidden,
    /// All of it, with a placeholder's text in its place.
    Replaced(EcoString),
}

impl Selection {
    /// The elements that `root`, the selected root, shows: those in it but
    /// the ones whose content `hidden` or `space` left out.
    fn shown(&self, root: &Element, out: &mut HashSet<Location>) {
        fn walk(element: &Element, out: &mut HashSet<Location>) {
            out.insert(element.location);
            for (_, value) in element.fields.iter() {
                if let Value::Content(content) = value {
                    for node in content.nodes() {
                        if let Node::Element(child) = node {
                            walk(child, out);
                        }
                    }
                }
            }
        }
        walk(root, out);
        for space in self.spaces.iter().filter(|space| space.part.is_none()) {
            out.remove(&space.location);
        }
    }
}

/// What keeps the space of content that a variant does not show (SPEC
/// §6.3).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum SpaceKind {
    /// `display: hidden`: the space the content takes, with nothing drawn.
    Hidden,
    /// `display: space`: ruled lines or a box of a set height.
    Sized,
    /// A rendering of a live region that the overflow check measures
    /// (SPEC §10.6): measured, and taking no space.
    Measure,
}

/// An element or part whose content `hidden` or `space` replaced:
/// it stays in both trees with no content, and layout sizes its block.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Space {
    /// The element instance.
    pub location: Location,
    /// For a part, its name, and for a block that a render template makes
    /// that of its kind, `location` then being the block's own
    /// ([`crate::style::NodeSpace::location`]); `None` for the element
    /// itself.
    pub part: Option<Name>,
    /// What keeps its space.
    pub kind: SpaceKind,
    /// The content as the variant would show it with `display: block`,
    /// where the space is as tall as it: always for `hidden`, and for
    /// `space` without `rule-lines` and with `space-height: auto`.
    /// Layout measures it and draws none of it; `None` where nothing is
    /// measured, or nothing would be shown.
    pub measure: Option<Measure>,
}

/// Content that layout measures for a [`Space`], selected as the variant
/// would show it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum Measure {
    /// An element, with its styled node.
    Element(Element, StyledNode),
    /// The content of a part, with the part's styled node.
    Part(Content, StyledNode),
    /// A block of an element's render template.
    Node(Box<MeasuredNode>),
}

/// A block of a render template that layout measures, with the element
/// holding only what the block places.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct MeasuredNode {
    /// The element.
    pub element: Element,
    /// Its styled node.
    pub node: StyledNode,
    /// The block.
    pub block: TemplateBlock,
    /// The fields of content of the element that stand after the first the
    /// block places: Resolve counts the block's content before theirs.
    pub before: EcoVec<EcoString>,
}

/// Selects what a variant shows of a document (SPEC §6.2, §6.3): `root` is
/// the `doc` element of the document tree, `node` its styled node. Of each
/// live region and input, it keeps the rendering at `sample`, 0 for the
/// defaults, where it has one, and else its rendering at the defaults
/// (§10.6).
/// Reports variant conditions that name no declared variant; inline
/// content that `hidden` or `space` leaves out, as only blocks keep their
/// space, is in [`Selection::spaceless`].
pub fn select(
    db: &dyn Db,
    manifest: &Manifest,
    variant: Option<&Name>,
    props: &Properties,
    root: &Element,
    node: &StyledNode,
    sample: u32,
) -> Selection {
    let handout = is_handout(props, node);
    select_in(db, manifest, variant, props, root, node, sample, handout)
}

/// Selects what a variant shows of an element of a document that is not
/// its root, as [`select`] does: a sampled state of an animation (SPEC
/// §10.3), in a build that is a handout or not, as its root says.
#[allow(clippy::too_many_arguments)]
pub fn select_in(
    db: &dyn Db,
    manifest: &Manifest,
    variant: Option<&Name>,
    props: &Properties,
    root: &Element,
    node: &StyledNode,
    sample: u32,
    handout: bool,
) -> Selection {
    select_ghosts(
        db,
        manifest,
        variant,
        props,
        root,
        node,
        sample,
        handout,
        Unseen::None,
        None,
        None,
        None,
    )
}

/// Selects what a variant shows of an element as [`select_in`] does, or
/// with `ghosts`, for an editor that shows what the variant hides (SPEC
/// §12.4, D-153-1): an element that `display: none` leaves out, whose
/// content `display: hidden` or `display: space` leaves out, or
/// that a variant condition (`#in-variant`, `#except-variant`) does not
/// show, is kept with its content and listed in [`Selection::ghosts`]
/// where another variant shows it, its location one of `ghosts`. What no
/// variant shows, parts, placeholders, `show-only`, speaker notes a
/// handout leaves out and live regions' renderings are selected as the
/// variant shows them. `unseen` keeps the elements that `visibility:
/// hidden` hides, for a live build, whose states may show them (D-1712-1).
/// `entries` is the document, where it holds entries of
/// lists with a body: only those of instances the variant shows are kept
/// (SPEC §4.5).
#[allow(clippy::too_many_arguments)]
pub(crate) fn select_ghosts(
    db: &dyn Db,
    manifest: &Manifest,
    variant: Option<&Name>,
    props: &Properties,
    root: &Element,
    node: &StyledNode,
    sample: u32,
    handout: bool,
    unseen: Unseen<'_>,
    ghosts: Option<&HashSet<Location>>,
    entries: Option<&Element>,
    collect: Option<super::collect::Point<'_>>,
) -> Selection {
    // The entries of lists with a body whose instances the variant does
    // not show (D-1328-1): what it shows is known once all of it is
    // selected, so a document with such lists is selected twice.
    let unlisted = if let Some(document) = entries {
        let first = Select {
            quiet: true,
            unseen,
            ..Select::new(db, manifest, variant, props, sample, handout, None)
        }
        .run(root, node, collect);
        let mut shown = HashSet::new();
        first.shown(first.root.as_ref().unwrap_or(root), &mut shown);
        crate::model::listed::unlisted(document, &shown)
    } else {
        HashSet::new()
    };
    Select {
        unlisted,
        unseen,
        ..Select::new(db, manifest, variant, props, sample, handout, ghosts)
    }
    .run(root, node, collect)
}

/// What Select does with an element or part.
enum Shown {
    /// Left out.
    Removed,
    /// Its content replaced by a text.
    Placeholder(EcoString),
    /// Shown, condensed if it has `show-only`.
    Kept,
    /// Its content left out, its space kept.
    Space(SpaceKind),
    /// Left out, or its content left out with its space kept, by its
    /// variant, and kept for an editor that shows what the variant hides
    /// ([`select_ghosts`]).
    Ghost,
}

/// What Select made of an element.
pub(super) enum Out {
    /// The element as it was.
    Same,
    /// Nothing: the element is left out.
    Removed,
    /// The element with some of its content left out or replaced, and its
    /// styled node with the same nodes left out.
    Changed(Box<(Element, StyledNode)>),
}

/// The names that `show-only` keeps.
struct Only(Vec<EcoString>);

impl Only {
    /// Whether an element is one of the names: by its name, or qualified
    /// with its component's namespace (`exam.answer`).
    fn element(&self, name: &QualifiedName) -> bool {
        self.0
            .iter()
            .any(|n| n.as_str() == name.name.as_str() || *n == name.to_string())
    }

    /// Whether a part is one of the names.
    fn part(&self, name: &str) -> bool {
        self.0.iter().any(|n| n.as_str() == name)
    }

    /// Whether content holds an element of one of the names, or an element
    /// with a part of one of them, at any depth.
    fn within(&self, content: &Content) -> bool {
        content.nodes().iter().any(|node| match node {
            Node::Element(element) => self.element(&element.name) || self.holds(element),
            _ => false,
        })
    }

    /// Whether an element holds one of the names, at any depth.
    fn holds(&self, element: &Element) -> bool {
        element.fields.iter().any(|(key, value)| match value {
            Value::Content(content) => (key != BODY && self.part(key)) || self.within(content),
            _ => false,
        })
    }
}

/// The nodes that content left out or replaced, for rebuilding the styled
/// node that holds them.
#[derive(Default)]
pub(super) struct Edits {
    /// The elements left out, by location.
    pub(super) removed: HashSet<Location>,
    /// The elements replaced, by location, with their new nodes.
    pub(super) replaced: HashMap<Location, StyledNode>,
    /// The elements left out whose place others take, by location, with the
    /// nodes of those.
    pub(super) inserted: HashMap<Location, Vec<StyledNode>>,
    /// The parts left out (`None`) or replaced, by name.
    pub(super) parts: HashMap<EcoString, Option<StyledNode>>,
}

impl Edits {
    /// `node` with the edits made to its children.
    pub(super) fn apply(&self, node: &StyledNode) -> StyledNode {
        let mut children = Vec::with_capacity(node.children.len());
        for child in &node.children {
            let child = match &child.name {
                NodeName::Element(_) if let Some(inserted) = self.inserted.get(&child.location) => {
                    children.extend(inserted.iter().cloned());
                    None
                }
                NodeName::Element(_) if self.removed.contains(&child.location) => None,
                NodeName::Element(_) => {
                    Some(self.replaced.get(&child.location).unwrap_or(child).clone())
                }
                NodeName::Part(name) => match self.parts.get(name.as_str()) {
                    Some(None) => None,
                    Some(Some(new)) => Some(new.clone()),
                    None => Some(child.clone()),
                },
                NodeName::Page => Some(child.clone()),
            };
            children.extend(child);
        }
        StyledNode {
            children: children.into_iter().collect(),
            ..node.clone()
        }
    }
}

/// The elements that `visibility: hidden` hides which Select keeps, as a
/// state may show them (D-1712-1).
#[derive(Debug, Clone, Copy)]
pub(crate) enum Unseen<'a> {
    /// None, for a file that shows every element in one state.
    None,
    /// All, for a live build.
    All,
    /// Those a moment of a deck shows ([`crate::runtime::moments`]).
    Some(&'a HashSet<Location>),
}

impl Unseen<'_> {
    fn keeps(self, element: Location) -> bool {
        match self {
            Self::None => false,
            Self::All => true,
            Self::Some(kept) => kept.contains(&element),
        }
    }
}

pub(super) struct Select<'a> {
    db: &'a dyn Db,
    manifest: &'a Manifest,
    /// The value of each switch in the variant.
    switches: Vec<(Name, Name)>,
    variant: Option<&'a Name>,
    /// The sample of live regions the build shows, 0 for the defaults.
    sample: u32,
    /// Whether the live region Select is in shows its small multiples
    /// (`live-static: grid`).
    grid: bool,
    props: &'a Properties,
    display: PropId,
    show_only: PropId,
    visibility: PropId,
    collect: PropId,
    /// Whether an element shown so far is collected (SPEC §6.2).
    collects: bool,
    /// Which elements that `visibility: hidden` hides to keep.
    unseen: Unseen<'a>,
    /// Whether the build is a handout (`presentation: handout`), which
    /// leaves out speaker notes (D-1014-4).
    handout: bool,
    /// Whether to report nothing.
    quiet: bool,
    /// The blocks of lists' entries whose instances the variant does not
    /// show, which are left out ([`crate::model::listed`]).
    unlisted: HashSet<Location>,
    /// The display modes already warned of in this build.
    warned: HashSet<&'static str>,
    /// The spaces found so far.
    spaces: EcoVec<Space>,
    /// The elements other variants show, of which those this variant
    /// hides are kept ([`select_ghosts`]); `None` to keep none.
    ghosts: Option<&'a HashSet<Location>>,
    /// The elements kept that the variant hides, so far.
    ghosted: EcoVec<Location>,
    /// The elements whose content a placeholder replaced, so far.
    replaced: EcoVec<Location>,
    /// Warnings of inline content whose space nothing keeps, so far.
    spaceless: EcoVec<Diagnostic>,
    /// The text that nodes of templates withhold, so far.
    withheld: EcoVec<WithheldText>,
    /// Whether the document prints a collection.
    entries: bool,
    /// Whether what is selected is in the body of a `#collected`.
    in_entry: bool,
}

impl<'a> Select<'a> {
    fn new(
        db: &'a dyn Db,
        manifest: &'a Manifest,
        variant: Option<&'a Name>,
        props: &'a Properties,
        sample: u32,
        handout: bool,
        ghosts: Option<&'a HashSet<Location>>,
    ) -> Self {
        Self {
            db,
            manifest,
            switches: manifest.switch_values(variant),
            variant,
            sample,
            grid: false,
            props,
            display: builtin_id!("display"),
            show_only: builtin_id!("show-only"),
            visibility: builtin_id!("visibility"),
            collect: builtin_id!("collect"),
            collects: false,
            unseen: Unseen::None,
            handout,
            quiet: false,
            unlisted: HashSet::new(),
            warned: HashSet::new(),
            spaceless: EcoVec::new(),
            spaces: EcoVec::new(),
            ghosts,
            ghosted: EcoVec::new(),
            replaced: EcoVec::new(),
            withheld: EcoVec::new(),
            entries: false,
            in_entry: false,
        }
    }

    /// What withholds the nodes that the templates of a collection's
    /// entries hide ([`Self::entry`]).
    pub(super) fn of_entries(point: &super::collect::Point<'a>, props: &'a Properties) -> Self {
        let manifest = point.build.project(point.db).manifest(point.db);
        let variant = point.build.variant(point.db).as_ref();
        Self::new(point.db, manifest, variant, props, 0, false, None)
    }

    /// An element of an entry of a collection, which holds what it prints,
    /// less what the nodes of the templates in it hide (D-880-1), whose
    /// spaces it notes. The elements in `done` are the content collected,
    /// which Select went through where it is written.
    pub(super) fn entry(
        &mut self,
        element: &Element,
        node: &StyledNode,
        done: &HashSet<Location>,
    ) -> Out {
        let mut fields = None;
        let mut edits = Edits::default();
        let mut body = StyledChildren::new(node);
        let mut parts = StyledChildren::new(node);
        for (key, value) in element.fields.iter() {
            let Value::Content(content) = value else {
                continue;
            };
            let new = if key == BODY {
                self.entry_content(content, &mut body, done, &mut edits)
            } else {
                let Some(part) = Name::new(key).and_then(|name| parts.part(&name)) else {
                    continue;
                };
                self.entry_part(content, part, done).map(|(new, part)| {
                    edits.parts.insert(key.clone(), Some(part));
                    new
                })
            };
            if let Some(new) = new {
                fields
                    .get_or_insert_with(|| element.fields.clone())
                    .insert(key.clone(), Value::Content(new));
            }
        }
        let out = fields.map_or(Out::Same, |fields| {
            let element = Element {
                fields,
                ..element.clone()
            };
            Out::Changed(Box::new((element, edits.apply(node))))
        });
        self.withhold(element, node, out)
    }

    /// [`Self::entry`] of the elements of a part, whose styled node is
    /// `node`: `None` if nothing changed.
    pub(super) fn entry_part(
        &mut self,
        content: &Content,
        node: &StyledNode,
        done: &HashSet<Location>,
    ) -> Option<(Content, StyledNode)> {
        let mut edits = Edits::default();
        let mut kids = StyledChildren::new(node);
        let new = self.entry_content(content, &mut kids, done, &mut edits)?;
        Some((new, edits.apply(node)))
    }

    /// [`Self::entry`] of the elements of content: `None` if nothing
    /// changed.
    fn entry_content(
        &mut self,
        content: &Content,
        kids: &mut StyledChildren<'_>,
        done: &HashSet<Location>,
        edits: &mut Edits,
    ) -> Option<Content> {
        let mut out: Option<Vec<Node>> = None;
        for (i, node) in content.nodes().iter().enumerate() {
            let Node::Element(child) = node else {
                continue;
            };
            let Some(styled) = kids.element(child) else {
                continue;
            };
            if done.contains(&child.location) {
                continue;
            }
            if let Out::Changed(changed) = self.entry(child, styled, done) {
                let (element, styled) = *changed;
                edits.replaced.insert(child.location, styled);
                out.get_or_insert_with(|| content.nodes().to_vec())[i] = Node::Element(element);
            }
        }
        out.map(|nodes| nodes.into_iter().collect())
    }

    /// Adds what the entries' nodes hide to what Select made.
    pub(super) fn add_to(self, selection: &mut Selection) {
        selection.spaces.extend(self.spaces);
        selection.withheld.extend(self.withheld);
        selection.spaceless.extend(self.spaceless);
    }

    /// Selects an element, the root of what is selected, and moves what
    /// it collects to where `collect` prints it.
    fn run(
        mut self,
        root: &Element,
        node: &StyledNode,
        collect: Option<super::collect::Point<'_>>,
    ) -> Selection {
        self.entries = collect.is_some_and(|point| point.printed);
        let mut hidden = HashSet::new();
        if collect.is_some_and(|point| point.printed) {
            let quiet = std::mem::replace(&mut self.quiet, true);
            self.hidden_rows(root, node, &mut hidden);
            self.quiet = quiet;
        }
        let out = self.element(root, node, None);
        let collects = self.collects;
        let props = self.props;
        let mut selection = self.selection(root, node, out);
        if let Some(point) = collect
            && (collects || point.printed)
        {
            super::collect::collect(&point, props, root, hidden, &mut selection);
        }
        selection
    }

    /// The cells in the entries of the `#collected`s of grids that the
    /// variant does not show, by what the first cell of each says of the
    /// `#collected`, whatever the variant shows of the cells themselves.
    fn hidden_rows(&mut self, element: &Element, node: &StyledNode, out: &mut HashSet<Location>) {
        let children = super::collect::children(element, node);
        let mut hidden = 0;
        for (i, &(child, node)) in children.iter().enumerate() {
            let point = child
                .field(POINT)
                .and_then(|_| StyledChildren::new(node).part(&Name::new(POINT)?));
            if let (Some(Value::Content(content)), Some(part)) = (child.field(POINT), point) {
                let mut kids = StyledChildren::new(part);
                for point in super::collect::elements(content) {
                    let shown = kids.element(point).is_some_and(|node| {
                        matches!(self.shown_in_variant(Some(point), node), Shown::Kept)
                    });
                    if !shown {
                        let rest = children[i..].iter().map(|(child, _)| Some(*child));
                        hidden = i + super::collect::run(rest);
                    }
                }
            }
            if i < hidden {
                out.insert(child.location);
            }
            self.hidden_rows(child, node, out);
        }
    }

    /// What Select made of the root.
    fn selection(self, root: &Element, node: &StyledNode, out: Out) -> Selection {
        let spaces = self.spaces;
        let ghosts = self.ghosted;
        let replaced = self.replaced;
        let spaceless = self.spaceless;
        let withheld = self.withheld;
        match out {
            Out::Same => Selection {
                root: None,
                styled: node.clone(),
                spaces,
                ghosts,
                replaced,
                spaceless,
                withheld,
                counted: None,
                numbered: EcoVec::new(),
                copies: EcoVec::new(),
                entries: None,
            },
            // A variant that hides the whole document shows an empty one.
            Out::Removed => {
                let mut root = root.clone();
                let content: Vec<EcoString> = root
                    .fields
                    .iter()
                    .filter(|(_, value)| matches!(value, Value::Content(_)))
                    .map(|(key, _)| key.clone())
                    .collect();
                for key in content {
                    root.fields.remove(&key);
                }
                root.fields
                    .insert(BODY.into(), Value::Content(Content::new()));
                Selection {
                    root: Some(root),
                    styled: StyledNode {
                        children: Default::default(),
                        ..node.clone()
                    },
                    spaces,
                    ghosts,
                    replaced,
                    spaceless,
                    withheld,
                    counted: None,
                    numbered: EcoVec::new(),
                    copies: EcoVec::new(),
                    entries: None,
                }
            }
            Out::Changed(changed) => {
                let (root, styled) = *changed;
                Selection {
                    root: Some(root),
                    styled,
                    spaces,
                    ghosts,
                    replaced,
                    spaceless,
                    withheld,
                    counted: None,
                    numbered: EcoVec::new(),
                    copies: EcoVec::new(),
                    entries: None,
                }
            }
        }
    }

    /// Reports a diagnostic, unless what this makes is only looked at.
    fn report(&self, diagnostic: Diagnostic) {
        if !self.quiet {
            diag::report(self.db, diagnostic);
        }
    }

    /// Selects an element. `only` is the `show-only` of an element around
    /// it that condenses it, when the element is not one of its names.
    fn element(&mut self, element: &Element, node: &StyledNode, only: Option<&Only>) -> Out {
        match self.shown(Some(element), node) {
            Shown::Removed => return Out::Removed,
            Shown::Placeholder(text) => {
                self.replaced.push(node.location);
                return Out::Changed(Box::new((
                    placeholder(element, text),
                    placeholder_node(node),
                )));
            }
            Shown::Space(kind) => return self.space(element, node, only, kind),
            Shown::Ghost => self.ghosted.push(node.location),
            Shown::Kept => {
                self.collects |= matches!(
                    node.style.value(self.props, self.collect),
                    Some(Style::Str(_))
                );
            }
        }
        self.kept(element, node, only)
    }

    /// Keeps the block of an element whose content `hidden` or
    /// `space` leaves out, and records its [`Space`], with the
    /// content as the variant would show it where layout measures it. An
    /// inline element is left out, with a warning.
    fn space(
        &mut self,
        element: &Element,
        node: &StyledNode,
        only: Option<&Only>,
        kind: SpaceKind,
    ) -> Out {
        if !is_block(element) {
            self.warn_inline(kind, node);
            return Out::Removed;
        }
        let measure = if measures(kind, &node.style, self.props) {
            match self.kept(element, node, only) {
                Out::Same => Some(Measure::Element(element.clone(), node.clone())),
                Out::Changed(changed) => {
                    let (element, node) = *changed;
                    Some(Measure::Element(element, node))
                }
                Out::Removed => None,
            }
        } else {
            None
        };
        self.spaces.push(Space {
            location: element.location,
            part: None,
            kind,
            measure,
        });
        Out::Changed(Box::new((
            replaced(element, Content::new()),
            placeholder_node(node),
        )))
    }

    /// Selects an element that is shown, condensed if it has `show-only`
    /// or `only` condenses it.
    fn kept(&mut self, element: &Element, node: &StyledNode, only: Option<&Only>) -> Out {
        // The nodes that the templates in the body of a `#collected` hide
        // are withheld from its entries, which hold what is collected
        // ([`Self::entry`]).
        let in_entry = self.in_entry || self.entries && row(element).is_some();
        let body = in_entry || self.entries && is_collected(element);
        let outer = std::mem::replace(&mut self.in_entry, body);
        let out = self.kept_in_mode(element, node, only);
        self.in_entry = outer;
        if in_entry {
            return out;
        }
        self.withhold(element, node, out)
    }

    /// [`Self::kept`], but what the template withholds.
    fn kept_in_mode(&mut self, element: &Element, node: &StyledNode, only: Option<&Only>) -> Out {
        // A live region shown as small multiples (SPEC §10.6), whether it
        // is shown or measured for a space.
        if element.name.namespace.is_none() && element.name.name.as_str() == "live" {
            let grid = matches!(
                node.style.value(self.props, self.props.builtin("live-static")),
                Some(Style::Keyword(k)) if k.as_str() == "grid"
            );
            let outer = std::mem::replace(&mut self.grid, grid);
            let out = self.kept_inner(element, node, only);
            self.grid = outer;
            return out;
        }
        self.kept_inner(element, node, only)
    }

    /// Takes what the nodes of an element's render template withhold
    /// (SPEC §6.3, D-880-1) out of `out`, the element as Select made it,
    /// and records the space of each block that keeps one.
    fn withhold(&mut self, element: &Element, node: &StyledNode, out: Out) -> Out {
        let (mut text, mut fields) = (EcoVec::new(), EcoVec::new());
        for expansion in [&node.template, &node.trailer].into_iter().flatten() {
            let Some(withheld) = &expansion.withheld else {
                continue;
            };
            for (name, kind) in &withheld.spaceless {
                self.warn_node_in_line(name, *kind, node);
            }
            text.extend(withheld.text.iter().cloned());
            fields.extend(withheld.fields.iter().cloned());
        }
        // What the trailer hides, the template may show, and the other way
        // round.
        fields.retain(|name| {
            let mut both = [&node.template, &node.trailer].into_iter().flatten();
            !both.any(|e| e.shown_fields.contains(name))
        });
        let title = node
            .template
            .as_ref()
            .map_or(WithheldTitle::Shown, |t| withheld_title(element, t));
        if !text.is_empty() || !fields.is_empty() || title != WithheldTitle::Shown {
            self.withheld.push(WithheldText {
                location: element.location,
                span: element.span,
                text,
                fields,
                title,
            });
        }
        let Some(expansion) = node.template.as_ref().filter(|t| t.withheld.is_some()) else {
            return out;
        };
        let (full, full_node) = match out {
            Out::Removed => return Out::Removed,
            Out::Same => (element.clone(), node.clone()),
            Out::Changed(changed) => *changed,
        };
        let shown = expansion.shown_placements();
        let mut all = shown.clone();
        all.extend(
            expansion
                .withheld
                .iter()
                .flat_map(|w| w.replaced.iter().map(|(p, _)| p.clone())),
        );
        all.extend(
            expansion
                .withheld
                .iter()
                .flat_map(|w| w.held.iter().cloned()),
        );
        let blocks = expansion.spaces();
        let kept = expansion.withheld.as_ref().map_or(&[][..], |w| &w.kept[..]);
        held_placements(&blocks, kept, &mut all);
        for block in blocks {
            self.node_space(&full, &full_node, block, &all);
        }
        let (element, mut node) = holding(&full, &full_node, &shown, &all, true);
        node.template = Some(std::sync::Arc::new(Expansion::emptied(expansion)));
        Out::Changed(Box::new((element, node)))
    }

    /// Records the space of a block that the render template of `element`
    /// makes, after those of the blocks inside it where it measures them.
    /// `all` is everything the template places.
    fn node_space(
        &mut self,
        element: &Element,
        node: &StyledNode,
        mut block: TemplateBlock,
        all: &[Placement],
    ) {
        let Some(space) = block.space else {
            return;
        };
        let measure = measures(space.kind, &block.style, self.props).then(|| {
            let mut own = Vec::new();
            // A field in a held line that places a space is not in it.
            placements(&block.children, &[], &mut own);
            let mut inner = Vec::new();
            spaces_in(&block.children, &mut inner);
            for inner in inner {
                self.node_space(element, node, inner, all);
            }
            let contents = || {
                element
                    .fields
                    .iter()
                    .filter(|(_, value)| matches!(value, Value::Content(_)))
                    .map(|(key, _)| key)
            };
            let first = contents().position(|key| own.iter().any(|(n, _)| n.as_str() == key));
            let before =
                first.map_or_else(EcoVec::new, |i| contents().skip(i + 1).cloned().collect());
            let (element, node) = holding(element, node, &own, all, false);
            for child in block.children.make_mut() {
                empty_spaces(child);
            }
            Measure::Node(Box::new(MeasuredNode {
                element,
                node: StyledNode {
                    template: None,
                    trailer: None,
                    ..node
                },
                block: block.clone(),
                before,
            }))
        });
        self.spaces.push(Space {
            location: space.location(element.location),
            part: Name::new(block.kind.part()),
            kind: space.kind,
            measure,
        });
    }

    /// Warns, once per build and mode, that a node which an element's
    /// render template makes in a line is left out where a display mode
    /// asks for its space, which only blocks keep.
    fn warn_node_in_line(&mut self, name: &str, kind: SpaceKind, node: &StyledNode) {
        let (key, mode) = match kind {
            SpaceKind::Sized => ("node-space", "`display: space` makes space"),
            _ => ("node-hidden", "`hidden` keeps the space"),
        };
        if self.warned.insert(key) {
            self.spaceless.push(
                Diagnostic::warning(
                    node.span,
                    eco_format!(
                        "{mode} of blocks only, so the `{name}` that the template of this \
                         element makes in a line is left out and takes no space"
                    ),
                )
                .with_hint("hide a block around it, or leave it out with `display: none`"),
            );
        }
    }

    /// [`Self::kept`], the region's mode set.
    fn kept_inner(&mut self, element: &Element, node: &StyledNode, only: Option<&Only>) -> Out {
        let own = self.show_only(node);
        let only = own.as_ref().or(only);
        let mut fields = None;
        let mut edits = Edits::default();
        let mut body_kids = StyledChildren::new(node);
        let mut part_kids = StyledChildren::new(node);
        // What the element's render template does not place is not shown
        // (SPEC §5.3), so it is left out like content `display: none`
        // removes.
        let placed = node.template.as_ref().and_then(|t| t.placed());
        // Whether the template left the body out, so that an element the
        // document model made is kept for what the template shows.
        let mut emptied = false;
        // What the nodes in an entry of a collection leave out goes once it
        // holds what is collected ([`Self::entry`]).
        let later = |key: &EcoString| {
            let withheld = node.template.as_ref().and_then(|t| t.withheld.as_ref());
            withheld.is_some_and(|w| {
                let replaced = w.replaced.iter().map(|(placement, _)| placement);
                let mut left_out = replaced.chain(&w.held);
                left_out.any(|(name, _)| name.as_str() == key)
            })
        };
        for (key, value) in element.fields.iter() {
            let Value::Content(content) = value else {
                continue;
            };
            // What the document says of itself is for its furniture,
            // whatever its template places (D-2053-1).
            if crate::model::is_doc_own_field(&element.name, key) {
                continue;
            }
            // An inline element's template sets only content with something
            // inline in its line (blocks among it are anchored after the
            // line, as the text stage anchors them); content of blocks
            // alone is not placed at all.
            let inline_owner = placed.is_some() && element.kind == ElementKind::Inline;
            let blocks_in_line =
                inline_owner && !content.is_empty() && !crate::text::is_inline(content);
            // A part of a block shown as a space keeps its block whether
            // or not the template places it (SPEC §6.3), as `part` keeps it.
            let space = placed.is_some()
                && key != BODY
                && is_block(element)
                && Name::new(key)
                    .and_then(|name| part_kids.part(&name))
                    .is_some_and(|part| matches!(self.shown(None, part), Shown::Space(_)))
                && !in_own_space(node, key);
            if let Some(placed) = &placed
                && !content.is_empty()
                && !space
                && !(self.in_entry && later(key))
                && (blocks_in_line || !placed.iter().any(|name| name.as_str() == key.as_str()))
            {
                let fields = fields.get_or_insert_with(|| element.fields.clone());
                // Scoped rules apply to the element wherever they are
                // written, so they stay (SPEC §5.4).
                let mut rules = Vec::new();
                for child in content.nodes() {
                    match child {
                        Node::Element(child) if key == BODY => {
                            edits.removed.insert(child.location);
                        }
                        Node::Rule(_) => rules.push(child.clone()),
                        _ => {}
                    }
                }
                if key == BODY {
                    emptied = true;
                    fields.insert(key.clone(), Value::Content(tidy(rules)));
                    continue;
                }
                let part = Name::new(key).and_then(|name| part_kids.part(&name));
                // A part an inline element cannot keep the block of is
                // reported as where it is placed.
                if let Some(part) = part
                    && let Shown::Space(kind) = self.shown(None, part)
                    && !is_block(element)
                {
                    self.warn_inline(kind, part);
                }
                if rules.is_empty() {
                    edits.parts.insert(key.clone(), None);
                    fields.remove(key);
                } else {
                    if let Some(part) = part {
                        edits
                            .parts
                            .insert(key.clone(), Some(placeholder_node(part)));
                    }
                    fields.insert(key.clone(), Value::Content(tidy(rules)));
                }
                continue;
            }
            let new = if key == BODY {
                self.content(content, &mut body_kids, only, &mut edits)
                    .map(Some)
            } else {
                let Some(name) = Name::new(key) else {
                    continue;
                };
                let Some(part) = part_kids.part(&name) else {
                    // A part without a styled node is shown as it is, but
                    // `show-only` still decides whether it is kept.
                    match only {
                        Some(only) if !only.part(key) && !only.within(content) => {
                            fields
                                .get_or_insert_with(|| element.fields.clone())
                                .remove(key);
                        }
                        _ => {}
                    }
                    continue;
                };
                if in_own_space(node, key) && matches!(self.shown(None, part), Shown::Space(_)) {
                    // The block holds it with its space.
                    self.kept_part(content, part, only).map(|(new, part)| {
                        edits.parts.insert(key.clone(), Some(part));
                        Some(new)
                    })
                } else {
                    self.part(element, key, content, part, only, &mut edits)
                }
            };
            if let Some(new) = new {
                let fields = fields.get_or_insert_with(|| element.fields.clone());
                match new {
                    Some(content) => fields.insert(key.clone(), Value::Content(content)),
                    None => {
                        fields.remove(key);
                    }
                }
            }
        }
        // A formula's numbers that scripts placed are set as their
        // `script-number` elements show (D-660-1).
        if let Some(formula) = script_numbers(element, fields.as_ref()) {
            set_numbers(
                fields.get_or_insert_with(|| element.fields.clone()),
                formula,
            );
            edits.parts.insert(NUMBERS.into(), None);
        }
        // A formula's calls are set in the forms its style chooses: a unit
        // with a solidus where `units.unit-form` is `solidus` (D-1647-1).
        if let Some(formula) = call_forms(element, fields.as_ref(), node, self.props) {
            fields
                .get_or_insert_with(|| element.fields.clone())
                .insert("tree".into(), Value::Math(formula));
        }
        if let Some(fields) = &mut fields
            && let Some(rows) = self.shown_headers(element, node, &edits)
        {
            fields.insert(HEADER_ROWS.into(), Value::Int(rows));
        }
        let Some(fields) = fields else {
            return Out::Same;
        };
        // What the document model made to hold content goes when nothing
        // is left in it.
        if made(element) && is_empty(&fields) && !emptied {
            return Out::Removed;
        }
        let element = Element {
            fields,
            ..element.clone()
        };
        Out::Changed(Box::new((element, edits.apply(node))))
    }

    /// The header rows a grid shows, where a rule hides blocks of it that
    /// `edits` leaves out: those that stay of its header rows as written, so
    /// that the row after a hidden one does not become the header (SPEC
    /// §7.4, D-2049-2). `None` where nothing changes them. The blocks a
    /// variant condition leaves out are no rows of the variant's grid.
    fn shown_headers(
        &mut self,
        element: &Element,
        node: &StyledNode,
        edits: &Edits,
    ) -> Option<i64> {
        let Some(Value::Int(rows)) = element.field(HEADER_ROWS) else {
            return None;
        };
        if !is_table(element) || *rows <= 0 || edits.removed.is_empty() {
            return None;
        }
        let Some(Value::Content(body)) = element.field(BODY) else {
            return None;
        };
        let quiet = std::mem::replace(&mut self.quiet, true);
        let cells: Vec<_> = body
            .nodes()
            .iter()
            .filter_map(|child| match child {
                Node::Element(child) => Some(child),
                _ => None,
            })
            .filter(|child| self.condition(child) && !self.unlisted.contains(&child.location))
            .map(|child| {
                let shown = !edits.removed.contains(&child.location);
                (crate::style::cell_spec(child), shown)
            })
            .collect();
        self.quiet = quiet;
        if cells.iter().all(|&(_, shown)| shown) {
            return None;
        }
        let given = crate::style::column_count(&node.style, self.props);
        let written = usize::try_from(*rows).unwrap_or(0);
        i64::try_from(crate::style::shown_headers(&cells, given, written)).ok()
    }

    /// Selects a part: `None` if it is as it was, `Some(None)` if it is
    /// left out, and `Some(Some(content))` if its content changed.
    fn part(
        &mut self,
        owner: &Element,
        key: &EcoString,
        content: &Content,
        node: &StyledNode,
        only: Option<&Only>,
        edits: &mut Edits,
    ) -> Option<Option<Content>> {
        let only = match only {
            Some(only) if only.part(key) => None,
            Some(only) if only.within(content) => Some(only),
            Some(_) => {
                edits.parts.insert(key.clone(), None);
                return Some(None);
            }
            None => None,
        };
        match self.shown(None, node) {
            Shown::Removed => {
                edits.parts.insert(key.clone(), None);
                Some(None)
            }
            Shown::Placeholder(text) => {
                edits
                    .parts
                    .insert(key.clone(), Some(placeholder_node(node)));
                Some(Some(text_content(text)))
            }
            // A part of a block keeps its block, as an element does.
            Shown::Space(kind) if is_block(owner) => {
                let measure = measures(kind, &node.style, self.props).then(|| {
                    match self.kept_part(content, node, only) {
                        Some((content, node)) => Measure::Part(content, node),
                        None => Measure::Part(content.clone(), node.clone()),
                    }
                });
                self.spaces.push(Space {
                    location: owner.location,
                    part: Name::new(key),
                    kind,
                    measure,
                });
                edits
                    .parts
                    .insert(key.clone(), Some(placeholder_node(node)));
                Some(Some(Content::new()))
            }
            Shown::Space(kind) => {
                self.warn_inline(kind, node);
                edits.parts.insert(key.clone(), None);
                Some(None)
            }
            // Parts are never ghosts ([`Select::shown`]).
            Shown::Kept | Shown::Ghost => {
                let (new, node) = self.kept_part(content, node, only)?;
                edits.parts.insert(key.clone(), Some(node));
                Some(Some(new))
            }
        }
    }

    /// Selects the content of a part that is shown: `None` if it is as it
    /// was, else the content and the part's styled node.
    fn kept_part(
        &mut self,
        content: &Content,
        node: &StyledNode,
        only: Option<&Only>,
    ) -> Option<(Content, StyledNode)> {
        let own = self.show_only(node);
        let only = own.as_ref().or(only);
        let mut kids = StyledChildren::new(node);
        let mut inner = Edits::default();
        let new = self.content(content, &mut kids, only, &mut inner)?;
        Some((new, inner.apply(node)))
    }

    /// Selects the elements of content, whose styled nodes `kids` finds,
    /// and records what it changes in `edits`: `None` if nothing changed.
    /// Under `show-only`, text is left out.
    fn content(
        &mut self,
        content: &Content,
        kids: &mut StyledChildren<'_>,
        only: Option<&Only>,
        edits: &mut Edits,
    ) -> Option<Content> {
        let mut out: Vec<Node> = Vec::with_capacity(content.nodes().len());
        let mut changed = false;
        // Whether the last node was left out: the space before it goes too
        // when what follows is not a space, so that `Text #x[..].` without
        // `x` reads `Text.`.
        let mut after_removed = false;
        for node in content.nodes() {
            let kept = match node {
                Node::Element(child) => match kids.element(child) {
                    // An element that the style stage gave no node is
                    // shown as it is, if its condition and `show-only`
                    // keep it.
                    None => self.unstyled(child, only),
                    Some(child_node) => self.child(child, child_node, only, edits),
                },
                Node::Rule(_) => Some((node.clone(), false)),
                // Under `show-only`, text is left out.
                _ if only.is_some() => None,
                _ => Some((node.clone(), false)),
            };
            let Some((kept, edited)) = kept else {
                changed = true;
                after_removed = true;
                continue;
            };
            changed |= edited;
            if after_removed
                && !matches!(kept, Node::Space(_))
                && matches!(out.last(), Some(Node::Space(_)))
            {
                out.pop();
            }
            after_removed = false;
            out.push(kept);
        }
        changed.then(|| tidy(out))
    }

    /// Selects an element of content: `None` if it is left out, else the
    /// node and whether it changed. Records what it changes in `edits`.
    fn child(
        &mut self,
        child: &Element,
        node: &StyledNode,
        only: Option<&Only>,
        edits: &mut Edits,
    ) -> Option<(Node, bool)> {
        let child_only = match only {
            Some(only) if only.element(&child.name) => None,
            Some(only) if only.holds(child) => Some(only),
            Some(_) => {
                edits.removed.insert(child.location);
                return None;
            }
            None => None,
        };
        match self.element(child, node, child_only) {
            Out::Same => Some((Node::Element(child.clone()), false)),
            Out::Removed => {
                edits.removed.insert(child.location);
                None
            }
            Out::Changed(changed) => {
                let (element, styled) = *changed;
                edits.replaced.insert(child.location, styled);
                Some((Node::Element(element), true))
            }
        }
    }

    /// Selects an element without a styled node, which has no style to
    /// hide it by: it is kept if its variant condition shows it and
    /// `show-only`, if any, names it or something in it, and the
    /// conditions of the elements inside it are applied the same way.
    /// `None` if it is left out, else the node and whether it changed.
    fn unstyled(&mut self, element: &Element, only: Option<&Only>) -> Option<(Node, bool)> {
        let kept = self.condition(element)
            && only.is_none_or(|only| only.element(&element.name) || only.holds(element));
        if !kept {
            return None;
        }
        let mut fields = None;
        for (key, value) in element.fields.iter() {
            let Value::Content(content) = value else {
                continue;
            };
            let mut changed = false;
            let nodes: Vec<Node> = content
                .nodes()
                .iter()
                .filter_map(|node| match node {
                    Node::Element(child) => match self.unstyled(child, None) {
                        None => {
                            changed = true;
                            None
                        }
                        Some((new, edited)) => {
                            changed |= edited;
                            Some(new)
                        }
                    },
                    _ => Some(node.clone()),
                })
                .collect();
            if changed {
                fields
                    .get_or_insert_with(|| element.fields.clone())
                    .insert(key.clone(), Value::Content(tidy(nodes)));
            }
        }
        // A formula's numbers that scripts placed are set as shown.
        if let Some(formula) = script_numbers(element, fields.as_ref()) {
            set_numbers(
                fields.get_or_insert_with(|| element.fields.clone()),
                formula,
            );
        }
        Some(match fields {
            None => (Node::Element(element.clone()), false),
            Some(fields) => (
                Node::Element(Element {
                    fields,
                    ..element.clone()
                }),
                true,
            ),
        })
    }

    /// What Select does with an element (`None` for a part) whose styled
    /// node is `node`.
    fn shown(&mut self, element: Option<&Element>, node: &StyledNode) -> Shown {
        let shown = self.shown_in_variant(element, node);
        // An element the variant leaves out, or keeps the space of, is
        // kept with its content where the build shows what it hides
        // (D-153-1).
        let ghost = matches!(
            shown,
            Shown::Removed | Shown::Space(SpaceKind::Hidden | SpaceKind::Sized)
        ) && self
            .ghosts
            .is_some_and(|shown| shown.contains(&node.location))
            && element.is_some_and(|element| self.ghostly(element));
        if ghost { Shown::Ghost } else { shown }
    }

    /// Whether an element the variant leaves out is one that a build
    /// showing what the variant hides keeps: one that `display` or a
    /// variant condition leaves out, not a live region's rendering or a
    /// speaker note of a handout.
    fn ghostly(&self, element: &Element) -> bool {
        if crate::eval::is_check(element)
            || (element.name.namespace.is_none()
                && element.name.name.as_str() == crate::eval::RENDERING)
        {
            return false;
        }
        !(self.handout && crate::model::is_speaker(&element.name))
    }

    /// What Select does with an element (`None` for a part) whose styled
    /// node is `node`, in the variant as it shows it.
    fn shown_in_variant(&mut self, element: Option<&Element>, node: &StyledNode) -> Shown {
        if let Some(element) = element
            && !self.condition(element)
        {
            return Shown::Removed;
        }
        if element.is_some_and(|element| self.unlisted.contains(&element.location)) {
            return Shown::Removed;
        }
        // A rendering the overflow check measures, in the build it
        // measures them in alone (SPEC §10.6).
        if let Some(element) = element
            && crate::eval::is_check(element)
        {
            return match self.sample {
                crate::live::CHECKS => Shown::Space(SpaceKind::Measure),
                _ => Shown::Removed,
            };
        }
        let display = node.style.value(self.props, self.display);
        // A handout leaves out speaker notes, whatever the display mode,
        // unless a stylesheet shows them as a block or inline, which the
        // leak check reports (SPEC §6.4, D-1014-4).
        if self.handout
            && element.is_some_and(|e| crate::model::is_speaker(&e.name))
            && !matches!(display, Some(Style::Keyword(k)) if matches!(k.as_str(), "block" | "inline" | "overlay"))
        {
            return Shown::Removed;
        }
        // What `visibility: hidden` hides reaches no output that shows no
        // element in a state (D-1712-1): its space is kept as `display:
        // hidden` keeps it. A live build lays it out and leaves it out of
        // the page after; a part, which no state shows, is hidden alike.
        if matches!(display, Some(Style::Keyword(_) | Style::Auto) | None)
            && !matches!(display, Some(Style::Keyword(k)) if k.as_str() == "hidden")
            && !(element.is_some() && self.unseen.keeps(node.location))
            && crate::style::is_invisible(&node.style, self.props, self.visibility)
        {
            return Shown::Space(SpaceKind::Hidden);
        }
        match display {
            Some(Style::None) => Shown::Removed,
            Some(Style::Keyword(mode)) => match mode.as_str() {
                "hidden" => Shown::Space(SpaceKind::Hidden),
                "space" => Shown::Space(SpaceKind::Sized),
                _ => Shown::Kept,
            },
            Some(Style::Call(name, args)) if name.as_str() == "placeholder" => match &args[..] {
                [Style::Str(text)] => Shown::Placeholder(text.clone()),
                // The declaration was reported; nothing is safer than
                // showing what it was to replace.
                _ => Shown::Removed,
            },
            _ => Shown::Kept,
        }
    }

    /// Warns, once per build and mode, that the content of an inline
    /// element is left out where a display mode asks for its space, which
    /// only blocks keep.
    fn warn_inline(&mut self, kind: SpaceKind, node: &StyledNode) {
        let (mode, message, hint) = match kind {
            SpaceKind::Hidden
                if crate::style::is_invisible(&node.style, self.props, self.visibility) =>
            {
                (
                    "visibility",
                    "`visibility: hidden` keeps the space of blocks only in a file, so the \
                     content of this element, which is not a block, is left out and takes no \
                     space",
                    "hide a block around it; in `folio present` its space is kept",
                )
            }
            SpaceKind::Hidden => (
                "hidden",
                "`display: hidden` keeps the space of blocks only, so the content of this \
                 element, which is not a block, is left out and takes no space",
                "hide a block around it, or leave it out with `display: none`",
            ),
            SpaceKind::Sized => (
                "space",
                "`display: space` makes space of blocks only, so the content of this element, \
                 which is not a block, is left out and nothing takes its place",
                "give the space to a block, such as the one around it",
            ),
            // Evaluation makes every rendering it measures a block.
            SpaceKind::Measure => return,
        };
        if self.warned.insert(mode) {
            self.spaceless
                .push(Diagnostic::warning(node.span, message).with_hint(hint));
        }
    }

    /// Whether the condition of an `#in-variant` or `#except-variant`
    /// shows it in the variant; `true` for every other element. Reports a
    /// condition that names no declared variant.
    fn condition(&mut self, element: &Element) -> bool {
        if element.name.namespace.is_some() {
            return true;
        }
        if element.name.name.as_str() == crate::eval::RENDERING && !crate::eval::is_check(element) {
            // Of a region whose `live-static` is `grid`, the build of the
            // defaults shows its small multiples in place of its rendering
            // at the defaults; of any other, it never shows them.
            let multiples = crate::eval::is_grid(element);
            if self.grid && self.sample == 0 {
                return multiples;
            }
            return !multiples && crate::eval::rendering_shown(element, self.sample);
        }
        let Some((condition, inside)) = condition::condition(element) else {
            return true;
        };
        let unknown: Vec<&EcoString> = condition
            .names
            .iter()
            .filter(|name| self.manifest.variant(name).is_none())
            .collect();
        for name in &unknown {
            let declared: Vec<String> = self
                .manifest
                .variants
                .iter()
                .map(|v| format!("`{}`", v.name.v))
                .collect();
            let message = eco_format!("no variant `{name}` is declared");
            // Where it names a declared variant too, it still does something.
            let message = if unknown.len() < condition.names.len() {
                message
            } else {
                eco_format!(
                    "{message}, so this `{}` is {}",
                    element.name,
                    if inside {
                        "never shown"
                    } else {
                        "always shown"
                    }
                )
            };
            let diagnostic = Diagnostic::warning(element.span, message);
            self.report(if declared.is_empty() {
                diagnostic.with_hint("variants are declared as `[variants.<name>]` in folio.toml")
            } else {
                diagnostic.with_hint(eco_format!("the manifest declares {}", declared.join(", ")))
            });
        }
        condition.holds(&self.switches, self.variant) == inside
    }

    /// The names a node's `show-only` keeps, or `None` if it is `none`.
    fn show_only(&self, node: &StyledNode) -> Option<Only> {
        fn name(value: &Style) -> Option<EcoString> {
            match value {
                Style::Keyword(name) => Some(name.as_str().into()),
                Style::Str(name) => Some(name.clone()),
                _ => None,
            }
        }
        match node.style.value(self.props, self.show_only)? {
            Style::None => None,
            Style::Array(items) => Some(Only(items.iter().filter_map(name).collect())),
            value => Some(Only(name(value).into_iter().collect())),
        }
    }
}

/// Whether the build whose `doc` element is styled as `root` is a handout:
/// its `presentation` is `handout` (SPEC §11.3, D-1014-6).
pub fn is_handout(props: &Properties, root: &StyledNode) -> bool {
    matches!(
        root.style.value(props, builtin_id!("presentation")),
        Some(Style::Keyword(k)) if k.as_str() == "handout"
    )
}

/// Whether an element is a block, whose box `hidden` and `space`
/// keep ([`crate::model::is_block`]), but not the `doc` element.
pub(crate) fn is_block(element: &Element) -> bool {
    crate::model::is_block(element.kind)
        && !(element.name.namespace.is_none() && element.name.name.as_str() == "doc")
}

/// Whether layout measures the content of a space (SPEC §6.3): that of
/// `hidden`, and that of `space` whose height is the answer's,
/// as it has no `rule-lines` and `space-height: auto`.
pub(crate) fn measures(kind: SpaceKind, style: &ComputedStyle, props: &Properties) -> bool {
    match kind {
        SpaceKind::Hidden | SpaceKind::Measure => true,
        SpaceKind::Sized => {
            let lines = matches!(
                style.value(props, builtin_id!("rule-lines")),
                Some(Style::Int(n)) if *n > 0
            );
            let auto = matches!(
                style.value(props, builtin_id!("space-height")),
                None | Some(Style::Auto)
            );
            !lines && auto
        }
    }
}

/// Whether a part of an element that the variant shows as a space stands in
/// a node of its render template that the same rule hides, as the line
/// `header` of an entry does in a header: the node keeps the space of both.
fn in_own_space(node: &StyledNode, key: &str) -> bool {
    let withheld = node.template.as_ref().and_then(|t| t.withheld.as_ref());
    withheld.is_some_and(|w| key == HEADER_PART && !w.kept.iter().any(|name| name.as_str() == key))
}

/// What blocks whose space a render template keeps place.
fn held_placements(blocks: &[TemplateBlock], kept: &[Name], out: &mut Vec<Placement>) {
    for block in blocks {
        placements(&block.children, kept, out);
        let mut inner = Vec::new();
        spaces_in(&block.children, &mut inner);
        held_placements(&inner, kept, out);
    }
}

/// What the nodes of its template withhold of an element's title: its
/// caption, or else its body.
fn withheld_title(element: &Element, expansion: &Expansion) -> WithheldTitle {
    let Some(withheld) = &expansion.withheld else {
        return WithheldTitle::Shown;
    };
    let title = match element.field("caption") {
        Some(Value::Content(_)) => "caption",
        _ => BODY,
    };
    let is = |(name, only): &Placement| name.as_str() == title && only.is_none();
    if expansion.shown_placements().iter().any(is) {
        return WithheldTitle::Shown;
    }
    if let Some((_, text)) = withheld.replaced.iter().find(|(p, _)| is(p)) {
        return WithheldTitle::Replaced(text.clone());
    }
    let mut held = withheld.held.to_vec();
    held_placements(&expansion.spaces(), &withheld.kept, &mut held);
    match held.iter().any(is) {
        true => WithheldTitle::Hidden,
        false => WithheldTitle::Shown,
    }
}

/// Empties the blocks in a piece whose space a render template keeps.
fn empty_spaces(piece: &mut crate::style::Piece) {
    if let crate::style::Piece::Block(block) = piece {
        if block.space.is_some() {
            block.children = EcoVec::new();
        } else {
            block.children.make_mut().iter_mut().for_each(empty_spaces);
        }
    }
}

/// An element shown with a render template, holding of its content only
/// what `keep` places of `all` that the template places, with its styled
/// node. Content nothing places (that of a part whose space stands after
/// the body, and scoped rules) stays in the element itself, `own`, and is in
/// no block of the template.
fn holding(
    element: &Element,
    node: &StyledNode,
    keep: &[Placement],
    all: &[Placement],
    own: bool,
) -> (Element, StyledNode) {
    let mut fields = element.fields.clone();
    let mut edits = Edits::default();
    for (key, value) in element.fields.iter() {
        let Value::Content(content) = value else {
            continue;
        };
        let of = |placements: &[Placement]| -> Vec<Placement> {
            let named = placements
                .iter()
                .filter(|(n, _)| n.as_str() == key.as_str());
            named.cloned().collect()
        };
        let mine = of(keep);
        let others: Vec<Placement> = of(all).into_iter().filter(|p| !mine.contains(p)).collect();
        if others.is_empty() && (own || !mine.is_empty()) {
            continue;
        }
        let elements = |placements: &[Placement]| -> Vec<QualifiedName> {
            let named = placements.iter().filter_map(|(_, only)| only.clone());
            named.collect()
        };
        // A whole slot leaves out only the instances placed elsewhere; what
        // `slot(s, element)` places is those instances alone (D-478-1).
        let (names, retain) = match mine.iter().any(|(_, only)| only.is_none()) {
            true => (elements(&others), false),
            false => (elements(&mine), true),
        };
        let part = Name::new(key).filter(|_| key != BODY).and_then(|name| {
            let mut kids = StyledChildren::new(node);
            kids.part(&name)
        });
        let host = if key == BODY { Some(node) } else { part };
        let mut inner = Edits::default();
        let new = match host {
            Some(host) => sift(content, host, &names, retain, &mut inner),
            None => Some(Content::new()),
        };
        if key == BODY {
            edits.removed.extend(inner.removed);
            edits.replaced.extend(inner.replaced);
        } else if mine.is_empty() {
            edits.parts.insert(key.clone(), None);
            fields.remove(key);
            continue;
        } else if let Some(part) = part {
            edits.parts.insert(key.clone(), Some(inner.apply(part)));
        }
        if let Some(new) = new {
            fields.insert(key.clone(), Value::Content(new));
        }
    }
    let element = Element {
        fields,
        ..element.clone()
    };
    let node = edits.apply(node);
    (element, node)
}

/// Content without the instances of `names` at any depth, or with
/// `retain`, only those, in the elements that hold them, as `slot(s,
/// element)` takes them from the slot (D-478-1): not those inside an
/// element whose own template places them. `None` where it stays as it is.
/// What goes from the children of `host` is noted in `edits`.
fn sift(
    content: &Content,
    host: &StyledNode,
    names: &[QualifiedName],
    retain: bool,
    edits: &mut Edits,
) -> Option<Content> {
    let mut kids = StyledChildren::new(host);
    let mut changed = false;
    let mut out = Vec::with_capacity(content.nodes().len());
    for child in content.nodes() {
        let Node::Element(element) = child else {
            match child {
                Node::Rule(_) => out.push(child.clone()),
                _ if retain => changed = true,
                _ => out.push(child.clone()),
            }
            continue;
        };
        let Some(node) = kids.element(element) else {
            // No stage shows an element without a node.
            match retain {
                true => changed = true,
                false => out.push(child.clone()),
            }
            continue;
        };
        if names.contains(&element.name) {
            if retain {
                out.push(child.clone());
            } else {
                edits.removed.insert(element.location);
                changed = true;
            }
            continue;
        }
        let names: Vec<QualifiedName> = names
            .iter()
            .filter(|name| !crate::text::takes(node, name))
            .cloned()
            .collect();
        let mut fields = None;
        let mut inner = Edits::default();
        let mut holds = false;
        for (key, value) in element.fields.iter() {
            let Value::Content(content) = value else {
                continue;
            };
            let mut part_kids = StyledChildren::new(node);
            let part = Name::new(key)
                .filter(|_| key != BODY)
                .and_then(|name| part_kids.part(&name));
            let Some(host) = (if key == BODY { Some(node) } else { part }) else {
                continue;
            };
            let mut part_edits = Edits::default();
            let new = sift(content, host, &names, retain, &mut part_edits);
            let left = new.as_ref().unwrap_or(content);
            holds |= left.nodes().iter().any(|n| matches!(n, Node::Element(_)));
            if key == BODY {
                inner.removed.extend(part_edits.removed);
                inner.replaced.extend(part_edits.replaced);
            } else if new.is_some() {
                inner
                    .parts
                    .insert(key.clone(), Some(part_edits.apply(host)));
            }
            if let Some(new) = new {
                fields
                    .get_or_insert_with(|| element.fields.clone())
                    .insert(key.clone(), Value::Content(new));
            }
        }
        if retain && !holds {
            edits.removed.insert(element.location);
            changed = true;
            continue;
        }
        let Some(fields) = fields else {
            out.push(child.clone());
            continue;
        };
        changed = true;
        edits.replaced.insert(element.location, inner.apply(node));
        out.push(Node::Element(Element {
            fields,
            ..element.clone()
        }));
    }
    changed.then(|| tidy(out))
}

/// Whether an element is the built-in `grid`, a table.
fn is_table(element: &Element) -> bool {
    element.name.namespace.is_none() && element.name.name.as_str() == "grid"
}

/// Whether the document model made an element to hold content: a
/// paragraph, a list or a section made from a heading, not one written
/// with `#section[..]` (SPEC §4.2).
pub(super) fn made(element: &Element) -> bool {
    element.name.namespace.is_none()
        && (matches!(
            element.name.name.as_str(),
            "paragraph" | "list" | "enum" | "terms"
        ) || crate::model::is_made_section(element))
}

/// Whether fields hold no content but spaces, breaks and scoped rules.
pub(super) fn is_empty(fields: &crate::eval::Dict) -> bool {
    fields.iter().all(|(_, value)| match value {
        Value::Content(content) => content.nodes().iter().all(|node| {
            matches!(
                node,
                Node::Space(_) | Node::Parbreak(_) | Node::Linebreak(_) | Node::Rule(_)
            )
        }),
        _ => true,
    })
}

/// Content whose elements were left out, with the spaces around them
/// collapsed: none at the ends, and no two in a row, as the document model
/// leaves content it makes ([`crate::model::Document`]).
pub(super) fn tidy(nodes: Vec<Node>) -> Content {
    let mut out: Vec<Node> = Vec::with_capacity(nodes.len());
    for node in nodes {
        let space = matches!(node, Node::Space(_));
        if space && matches!(out.last(), None | Some(Node::Space(_))) {
            continue;
        }
        out.push(node);
    }
    while matches!(out.last(), Some(Node::Space(_))) {
        out.pop();
    }
    out.into_iter().collect()
}

/// Content of a placeholder's text. The text records no node, so it stands
/// for the whole element that holds it (SPEC §6.3).
fn text_content(text: EcoString) -> Content {
    Content::node(Node::Text {
        text,
        span: Span::detached(),
    })
}

/// An element with its content replaced by a text: every field of content
/// left out, and every other field a built-in element shows, and the text
/// as its body.
fn placeholder(element: &Element, text: EcoString) -> Element {
    replaced(element, text_content(text))
}

/// The formula of a `math` element with each call that has other forms
/// ([`folio_math::MathCall::forms`]) set in the form the element's
/// computed style chooses: the form whose keyword property has its value,
/// else the call's own (D-1647-1). `fields` are the element's fields as
/// Select changed them, if it did. `None` for an element that is no
/// formula, or one without such calls.
fn call_forms(
    element: &Element,
    fields: Option<&crate::eval::Dict>,
    node: &StyledNode,
    props: &Properties,
) -> Option<folio_math::Formula> {
    if element.name.namespace.is_some() || element.name.name.as_str() != "math" {
        return None;
    }
    let tree = match fields {
        Some(fields) => fields.get("tree"),
        None => element.field("tree"),
    };
    let Some(Value::Math(formula)) = tree else {
        return None;
    };
    if !formula.has_forms() {
        return None;
    }
    let mut values: HashMap<EcoString, Option<EcoString>> = HashMap::new();
    let mut value_of = |property: &EcoString| -> Option<EcoString> {
        values
            .entry(property.clone())
            .or_insert_with(|| keyword_of(&node.style, props, property))
            .clone()
    };
    Some(formula.with_forms(|call| {
        call.forms
            .iter()
            .position(|form| value_of(&form.property).as_ref() == Some(&form.value))
    }))
}

/// The computed keyword of the component property `property`, qualified
/// (`units.unit-form`), in `style`: the value that chooses a maths call's
/// form (SPEC §8.4, D-1647-1).
pub(crate) fn keyword_of(
    style: &ComputedStyle,
    props: &Properties,
    property: &str,
) -> Option<EcoString> {
    let (namespace, name) = property.split_once('.')?;
    let name = QualifiedName {
        namespace: Some(Name::new(namespace)?),
        name: Name::new(name)?,
    };
    match style.value(props, props.find(&name)?)? {
        folio_component::Value::Keyword(keyword) => Some(keyword.as_str().into()),
        _ => None,
    }
}

/// The field of a `math` element that holds a `script-number` element for
/// each number a script placed in its formula (SPEC §4.4, D-660-1).
const NUMBERS: &str = "numbers";

/// The field of a `grid` that says how many header rows it has.
const HEADER_ROWS: &str = "header-rows";

/// Gives a `math` element's fields the formula with its numbers set
/// ([`script_numbers`]). The `script-number` elements shown stay, in an
/// array rather than as content: no later stage sets them apart from the
/// formula, which a field of content would ask of the text stage (a
/// display is a formula only while it holds no content), and the leak
/// check still finds them shown where the formula shows their numbers.
fn set_numbers(fields: &mut crate::eval::Dict, formula: folio_math::Formula) {
    fields.insert("tree".into(), Value::Math(formula));
    if let Some(Value::Content(numbers)) = fields.get(NUMBERS).cloned() {
        let numbers = Value::Array([Value::Content(numbers)].into_iter().collect());
        fields.insert(NUMBERS.into(), numbers);
    }
}

/// The formula of a `math` element with the numbers scripts placed in it
/// set as their `script-number` elements show in the variant: as the
/// number where shown, as a placeholder's text where one replaces it, and
/// not at all where it is left out, so that the value reaches no output,
/// reading or later stage (SPEC §4.4, D-660-1). `fields` are the element's
/// fields as Select changed them, if it did: a `numbers` part left out as
/// a whole leaves every number out, and one a placeholder replaced puts
/// its text in each number's place. Every such number is set here, so no
/// later stage meets one. `None` for an element that is no formula, or one without
/// such numbers.
fn script_numbers(
    element: &Element,
    fields: Option<&crate::eval::Dict>,
) -> Option<folio_math::Formula> {
    if element.name.namespace.is_some() || element.name.name.as_str() != "math" {
        return None;
    }
    let Some(Value::Math(formula)) = element.field("tree") else {
        return None;
    };
    if formula.scripts().is_empty() {
        return None;
    }
    let elements = |content: Option<&Value>| -> Vec<Element> {
        match content {
            Some(Value::Content(content)) => content
                .nodes()
                .iter()
                .filter_map(|node| match node {
                    Node::Element(element) => Some(element.clone()),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        }
    };
    let written = elements(element.field(NUMBERS));
    // The field as Select left it: as written where nothing changed it,
    // and none where it left the field out as a whole, which leaves every
    // number out, so that a value is never shown where its part is hidden.
    let selected = match fields {
        None => element.field(NUMBERS),
        Some(fields) => fields.get(NUMBERS),
    };
    let shown: HashMap<Location, Element> = elements(selected)
        .into_iter()
        .map(|element| (element.location, element))
        .collect();
    // A placeholder of the whole part stands for each number.
    let part_text = match selected {
        Some(Value::Content(content)) if shown.is_empty() => {
            let text = content.plain_text();
            (!text.trim().is_empty()).then_some(text)
        }
        _ => None,
    };
    let text_node = |text: EcoString| {
        // The text is the placeholder's, not the number's source, as a
        // placeholder's text is elsewhere.
        folio_math::Node::Text(folio_math::Atom {
            text,
            class: folio_math::MathClass::Normal,
            span: Span::detached(),
        })
    };
    Some(formula.replace_scripts(|i, script| {
        let flat = || script.body.flat_nodes().to_vec();
        let Some(written) = written.get(i) else {
            return Some(flat());
        };
        Some(match shown.get(&written.location) {
            None => match &part_text {
                Some(text) => vec![text_node(text.clone())],
                None => Vec::new(),
            },
            // A placeholder left out the number's value.
            Some(shown) if shown.field("value").is_none() => {
                let text = match shown.field(BODY) {
                    Some(Value::Content(body)) => body.plain_text(),
                    _ => EcoString::new(),
                };
                vec![text_node(text)]
            }
            Some(_) => flat(),
        })
    }))
}

/// An element with every field of content, and every other field a
/// built-in element shows, left out, and `body` as its body.
fn replaced(element: &Element, body: Content) -> Element {
    let mut element = element.clone();
    let content: Vec<EcoString> = element
        .fields
        .iter()
        .filter(|(_, value)| matches!(value, Value::Content(_)))
        .map(|(key, _)| key.clone())
        .collect();
    for key in content {
        element.fields.remove(&key);
    }
    // The fields that built-in elements show other than as content: a code
    // block's text, a formula and its LaTeX source, an image and its
    // description, a link's address, a number a script shows.
    if element.name.namespace.is_none() {
        let shown: &[&str] = match element.name.name.as_str() {
            "raw" => &["text"],
            "math" => &["tree", "tex"],
            "image" | "icon" => &["path", "alt", crate::eval::MISSING],
            "link" => &["dest"],
            crate::eval::SCRIPT_NUMBER | crate::eval::SCRIPT_DATE => &["value"],
            _ => &[],
        };
        for key in shown {
            element.fields.remove(key);
        }
    }
    element.fields.insert(BODY.into(), Value::Content(body));
    element
}

/// The styled node of an element or part whose content a placeholder
/// replaced: its own style, and none of the nodes of the content it held.
/// The parts that hold the style of a formula's vectors, of a footnote's
/// note, of a marker and of an axis's ticks stay, as they are not content. Its render
/// template and trailer go too: they show nothing of a space or a
/// placeholder, and only the content measured for a space keeps them.
fn placeholder_node(node: &StyledNode) -> StyledNode {
    let children = node
        .children
        .iter()
        .filter(|child| {
            matches!(&child.name, NodeName::Part(name)
                if [NOTE_PART, VECTOR_PART, MARKER_PART, TICK_PART, MINOR_TICK_PART].contains(&name.as_str()))
        })
        .cloned()
        .collect();
    StyledNode {
        children,
        template: None,
        trailer: None,
        ..node.clone()
    }
}
