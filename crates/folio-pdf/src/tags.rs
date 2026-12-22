//! The structure tree and the outline (SPEC §11.1): which structure element
//! each glyph run is content of, and the bookmarks of headings.
//!
//! The writer walks each page's fragments in painting order. A group is a
//! box of a node of the [`Tag`] tree: of a child of the node whose box
//! holds it, found by its location (source and instance) among the
//! children not yet entered, in document order (a footnote's note, whose box
//! comes after its anchor's line, also among those before the last child
//! entered, which leaves that child the last entered); or, at the top of a page,
//! the child last entered if the group has its location, which continues
//! from the page before. The instance tells apart the blocks that a loop
//! or the calls of a closure make from one source. A group that matches
//! no child, such as a page's body region, belongs to the node around it.
//!
//! The tree written follows the input with five kinds of elements added: a
//! `P` around text that a node holds directly where PDF expects no text
//! (in a `Sect` or `Div`), the `LBody` of a list item, around all it
//! holds but its label, the `Lbl` of a list item, around its markers:
//! the glyphs at the start of its first paragraph that name the item's
//! source, or the box layout sets them in beside a display that starts it
//! (SPEC §4.5, D-326-1), and a `Link`
//! around the text of each link, with its annotations (one for each page it
//! is on) first, as PDF/UA-1 asks (§7.18.5), and a `Reference` around the
//! marker of each footnote's anchor, in the text around it, with the
//! footnote's `Note` right after it (SPEC §7.8).
//!
//! The markers of a list item set beside a display are drawn in a box
//! without a source inside the display's: the tagger takes that box for
//! the item's `Lbl`, before its `LBody`, so that the number is not part of
//! the `Formula` (#407), or, outside a list item, for a `P` before the
//! display. Its equation numbers are drawn in boxes without a source after
//! the formula (the lead's box comes first, empty where the display has no
//! lead): the tagger reads them after the `Formula`, in the element around
//! it where that holds text, such as a paragraph or a table's cell, else in
//! a `P` of their own right after it (#658).
//!
//! A heading is `H1` to `H6` by the sections around it, so levels never
//! skip, as PDF/UA-1 asks (§7.4.2), whatever levels the source wrote.

use std::collections::HashMap;
use std::num::NonZeroU16;

use ecow::EcoString;
use folio_component::{Abs, Location, SourceRef};
use krilla::destination::XyzDestination;
use krilla::outline::{Outline, OutlineNode};
use krilla::tagging::{
    Identifier, ListNumbering, Node, TableHeaderScope, Tag as KTag, TagGroup, TagKind, TagTree,
};

use crate::{ListKind, Role, Tag, pt};

/// Builds the structure tree as the pages are drawn.
pub(crate) struct Tagger<'a> {
    /// The nodes of the tree written, the top first.
    nodes: Vec<Out<'a>>,
    /// The page being drawn.
    page: usize,
    /// Whether nothing has been drawn on the page yet but the boxes around
    /// the current one, so that a box may continue one from the page
    /// before.
    leading: bool,
    /// The headings, in order.
    headings: Vec<Heading>,
    /// The sources of headings with content but no text, which cannot
    /// have a title.
    untitled: Vec<SourceRef>,
    /// The sources of figures with content but no alternate description.
    undescribed: Vec<SourceRef>,
    /// The `Link` node of each run of a link's glyphs, by the run's index.
    links: Vec<Option<usize>>,
    /// The nodes of the inline formulas and images that hold content of
    /// each run, which its `Link` takes in where they come right before
    /// or after it.
    link_objects: HashMap<usize, Vec<usize>>,
    /// The nodes of the input that are footnotes' notes ([`Tag::foot`]),
    /// by source, with their instances.
    feet: HashMap<SourceRef, Vec<u64>>,
    /// The node written for each footnote's note entered, by its location,
    /// with the page it was entered on: a box of the note on a later page
    /// continues it.
    notes: HashMap<Location, usize>,
    /// The page each note in [`Self::notes`] was entered on, by its node.
    note_pages: HashMap<usize, usize>,
    /// The `Reference` written last, with the footnote whose anchor's
    /// marker it holds: the next piece of the same marker goes in it while
    /// nothing has been added after it.
    reference: Option<(Location, usize)>,
    /// The `Reference` of each footnote's anchor, by the footnote's
    /// location: its `Note` goes right after it.
    anchors: HashMap<Location, usize>,
    /// The nodes of the input around each float ([`Tag::float`]), the
    /// float's own last, by its location, so that a float's box finds its
    /// way down the tree without searching it.
    float_paths: HashMap<Location, Vec<&'a Tag>>,
}

/// What the tagger gives: the tag tree, the headings for the outline, and
/// the nodes PDF/UA-1 does not allow as they are.
pub(crate) struct Finished {
    pub(crate) tree: TagTree,
    pub(crate) headings: Vec<Heading>,
    pub(crate) missing: Missing,
}

/// The nodes of a tag tree that lack what PDF/UA-1 asks of them, by their
/// sources, which krilla's validator does not name.
#[derive(Debug, Clone, Default)]
pub(crate) struct Missing {
    /// Headings with content but no text.
    pub(crate) untitled: Vec<SourceRef>,
    /// Figures with content but no alternate description.
    pub(crate) undescribed: Vec<SourceRef>,
    /// Elements that stand where PDF does not allow them ([`Place`]),
    /// such as a paragraph in a table's row: the element's source, or
    /// that of the element around it.
    pub(crate) misplaced: Vec<SourceRef>,
}

/// A heading for the outline: its level, text, page and top.
pub(crate) type Heading = (u16, EcoString, usize, f32);

/// A node of the tree being written.
struct Out<'a> {
    kind: Kind<'a>,
    /// What it holds, in order.
    kids: Vec<Kid>,
    /// The nodes of the input it can hold: the children of its input node.
    children: &'a [Tag],
    /// The child it entered last, by index into `children`.
    cursor: Option<usize>,
    /// The node written for each child entered.
    entered: Vec<Option<usize>>,
    /// The `P` that holds the text it holds directly, if it needs one.
    text: Option<usize>,
    /// The `LBody` of a list item.
    body: Option<usize>,
    /// The `Lbl` of a list item, around its markers, or for a display
    /// outside a list item, the `P` of its lead.
    label: Option<usize>,
    /// For a display, whether its lead has been entered.
    led: bool,
    /// Whether it was opened out of reading order, for a float drawn
    /// before it: its own boxes, met later in reading order, continue it
    /// (#791).
    early: bool,
    /// For a float, whether a box of it was drawn out of the flow: in a
    /// region of the page, beside the document's box (SPEC §7.5).
    moved: bool,
    /// For a display, the `P` of its equation numbers.
    number: Option<usize>,
    /// For a list item whose marker ([`Tag::text`]) its `Lbl` is still
    /// taking, how many of its bytes it has taken; `None` for any other
    /// node, and once the marker is whole or the text drawn departs from
    /// it.
    marker: Option<usize>,
    /// How many sections it is in, itself included.
    sections: u16,
    /// For a heading with text, where its first box is: its page and top.
    top: Option<(usize, f32)>,
    /// The node it is a kid of, if any.
    parent: Option<usize>,
    /// Whether it or a node inside it holds content, so that it is in the
    /// tree written.
    shows: bool,
}

/// What a node written is.
#[derive(Copy, Clone)]
enum Kind<'a> {
    /// The node above the document's, which pages and their regions are
    /// boxes of.
    Top,
    /// A node of the input.
    Input(&'a Tag),
    /// A paragraph around text that its parent holds directly.
    Text,
    /// The body of a list item.
    ListBody,
    /// The label of a list item, around its markers.
    ListLabel,
    /// A link: its annotations and the content they cover.
    Link,
    /// The marker of a footnote's anchor.
    Reference,
}

enum Kid {
    Node(usize),
    Content(Identifier),
    /// An annotation, which a `Link` holds.
    Annotation(Identifier),
}

impl<'a> Tagger<'a> {
    /// The node above the document's.
    pub(crate) const TOP: usize = 0;

    pub(crate) fn new(root: &'a Tag) -> Self {
        let mut tagger = Self {
            nodes: Vec::new(),
            page: 0,
            leading: true,
            headings: Vec::new(),
            untitled: Vec::new(),
            undescribed: Vec::new(),
            links: Vec::new(),
            link_objects: HashMap::new(),
            feet: HashMap::new(),
            notes: HashMap::new(),
            note_pages: HashMap::new(),
            reference: None,
            anchors: HashMap::new(),
            float_paths: HashMap::new(),
        };
        fn feet(tag: &Tag, out: &mut HashMap<SourceRef, Vec<u64>>) {
            if tag.foot {
                out.entry(tag.source).or_default().push(tag.instance);
            }
            for child in &tag.children {
                feet(child, out);
            }
        }
        feet(root, &mut tagger.feet);
        fn floats<'t>(
            tag: &'t Tag,
            path: &mut Vec<&'t Tag>,
            paths: &mut HashMap<Location, Vec<&'t Tag>>,
        ) {
            path.push(tag);
            if tag.float {
                let location = Location {
                    source: tag.source,
                    instance: tag.instance,
                };
                paths.entry(location).or_insert_with(|| path.clone());
            }
            for child in &tag.children {
                floats(child, path, paths);
            }
            path.pop();
        }
        floats(root, &mut Vec::new(), &mut tagger.float_paths);
        tagger.push(Kind::Top, std::slice::from_ref(root), 0, None);
        tagger
    }

    fn push(
        &mut self,
        kind: Kind<'a>,
        children: &'a [Tag],
        sections: u16,
        parent: Option<usize>,
    ) -> usize {
        self.nodes.push(Out {
            kind,
            kids: Vec::new(),
            children,
            cursor: None,
            entered: vec![None; children.len()],
            text: None,
            body: None,
            label: None,
            led: false,
            early: false,
            moved: false,
            number: None,
            marker: match kind {
                Kind::Input(tag) if is_marked(tag) => Some(0),
                _ => None,
            },
            sections,
            top: None,
            parent,
            shows: false,
        });
        self.nodes.len() - 1
    }

    /// Starts a page.
    pub(crate) fn start_page(&mut self, page: usize) {
        self.page = page;
        self.leading = true;
    }

    /// Starts drawing a box of the footnote's note `node`, after the rest
    /// of the page. What is left of a note from a page before starts as at
    /// the top of a page, so its first box continues the note's last and
    /// the paragraph it broke in goes on (SPEC §7.8).
    pub(crate) fn start_note(&mut self, node: usize) {
        self.leading = self
            .note_pages
            .get(&node)
            .is_some_and(|&page| page < self.page);
    }

    /// Notes that the walk has passed content or the end of a box, so the
    /// boxes that follow on the page start there.
    pub(crate) fn advance(&mut self) {
        self.leading = false;
    }

    /// Whether nothing but the boxes around the current one has been drawn
    /// on the page yet ([`Self::advance`]).
    pub(crate) fn leading(&self) -> bool {
        self.leading
    }

    /// Sets whether the boxes that follow start at the top of the page: as
    /// they did before a float drawn there, which the content of the page
    /// before goes on after (#791).
    pub(crate) fn set_leading(&mut self, leading: bool) {
        self.leading = leading;
    }

    /// Whether `node` was opened early, out of reading order, for a float
    /// drawn before it ([`Self::early`]).
    fn is_early(&self, node: usize) -> bool {
        self.nodes[node].early
    }

    /// Whether `node` is a float ([`Tag::float`]).
    pub(crate) fn is_float(&self, node: usize) -> bool {
        matches!(self.nodes[node].kind, Kind::Input(tag) if tag.float)
    }

    /// The node a group of the element instance at `location` within a
    /// box of `node` is a box of, with its top at `y` on the page.
    pub(crate) fn enter(&mut self, node: usize, location: Location, y: Abs) -> usize {
        // A box without a source in a display's is its lead, the markers of
        // the element it starts (SPEC §4.5, D-326-1), or an equation number
        // (SPEC §8.2, #658). Math layout draws only glyphs and shapes, so
        // these are the only such boxes there. It draws the lead first, an
        // empty one where a display with numbers has none, and the numbers
        // after the formula, so the first such box is the lead.
        if location == Location::DETACHED
            && let Kind::Input(tag) = self.nodes[node].kind
            && tag.role == Role::Formula
        {
            let out = &mut self.nodes[node];
            if out.led {
                return self.number(node);
            }
            out.led = true;
            return self.lead(node);
        }
        // A float may be drawn anywhere: its box is found by its location
        // among all the node holds, not only after its cursor, and entered
        // without moving the cursor, so the content around it in reading
        // order is still found where it is drawn (SPEC §7.5, #791).
        // A float drawn in a box that does not hold it is found from the
        // top of the tree.
        // A box of the float's own element drawn inside its box, such as its
        // caption, is a part found as other boxes are.
        let inside = matches!(self.nodes[node].kind, Kind::Input(tag) if is_box_of(tag, location));
        if self.is_float_box(location)
            && !inside
            && let Some(entered) = self
                .enter_float(node, location, y)
                .or_else(|| self.enter_float(0, location, y))
        {
            return entered;
        }
        // What is left of a note on a later page is drawn in the body, not
        // in its anchor's paragraph: it continues the note entered before,
        // its first box at the top of the note (SPEC §7.8).
        if let Some(&note) = self.notes.get(&location)
            && self
                .note_pages
                .get(&note)
                .is_some_and(|&page| page < self.page)
            && note != node
        {
            return note;
        }
        let out = &self.nodes[node];
        let children = out.children;
        // A box continues the node last entered at the top of a page, and
        // a formula's next chunk, on a later line, continues the formula.
        if let Some(last) = out.cursor
            && (self.leading || children[last].role == Role::Formula)
            && is_box_of(&children[last], location)
            && let Some(entered) = out.entered[last]
        {
            return entered;
        }
        let from = out.cursor.map_or(0, |last| last + 1);
        let found = children[from..]
            .iter()
            .position(|child| is_box_of(child, location))
            .map(|i| from + i);
        // A node without a box, such as a row of a table, is entered for a
        // box of a node it holds, among the nodes from the current one on:
        // the one entered before, as the cells of a row broken across pages
        // continue it, or a new one (SPEC §7.4).
        if found.is_none() {
            let rows = out.cursor.unwrap_or(0);
            let row = children[rows..]
                .iter()
                .position(|child| through(child, location))
                .map(|i| rows + i);
            if let Some(index) = row {
                let entered = match self.nodes[node].entered[index] {
                    Some(entered) => {
                        self.nodes[node].cursor = Some(index);
                        entered
                    }
                    None => self.open(node, index, true, y),
                };
                return self.enter_cell(entered, location, y);
            }
        }
        let out = &self.nodes[node];
        // A footnote's box comes after its anchor's line, whose formulas
        // after the anchor the cursor has passed: it is found among the
        // notes not yet entered before the cursor too, and leaves the
        // cursor where it is (SPEC §7.8).
        let behind = || {
            children[..from].iter().enumerate().position(|(i, child)| {
                child.foot && out.entered[i].is_none() && is_box_of(child, location)
            })
        };
        // A child opened out of reading order for a float drawn before it
        // goes on in the node opened then.
        if let Some(index) = found
            && let Some(entered) = self.nodes[node].entered[index]
            && self.nodes[entered].early
        {
            self.nodes[node].cursor = Some(index);
            return entered;
        }
        // A box of a child behind the cursor, as a deck's later step page
        // draws the slide's content that a copy page went past with what it
        // showed last (SPEC §11.1, #913): one entered before goes on in its
        // node, and one not yet entered opens without moving the cursor,
        // in document order.
        let earlier = || {
            children[..from]
                .iter()
                .position(|child| is_box_of(child, location))
        };
        let (index, moves) = match found {
            Some(index) => (index, true),
            None => match behind() {
                Some(index) => (index, false),
                None if let Some(index) = earlier() => match self.nodes[node].entered[index] {
                    Some(entered) => return entered,
                    None => (index, false),
                },
                None => {
                    // A note anchored deeper than its box is drawn, as in a
                    // cell of a table, is found through the nodes entered
                    // that hold it (SPEC §7.4).
                    if self.is_foot_box(location)
                        && let Some(inner) =
                            children
                                .iter()
                                .zip(&out.entered)
                                .find_map(|(child, entered)| {
                                    entered.filter(|_| {
                                        !is_box_of(child, location) && holds(child, location)
                                    })
                                })
                    {
                        return self.enter(inner, location, y);
                    }
                    return node;
                }
            },
        };
        self.open(node, index, moves, y)
    }

    /// The node the lead of the display `formula` is content of, read
    /// before the formula: the `Lbl` of the list item around it, before
    /// the item's `LBody`, or a `P` before the display in the node around
    /// it, such as an exam part's.
    fn lead(&mut self, formula: usize) -> usize {
        let Some(parent) = self.nodes[formula].parent else {
            return formula;
        };
        let item = match self.nodes[parent].kind {
            Kind::ListBody => self.nodes[parent].parent,
            _ => Some(parent),
        };
        if let Some(item) = item
            && matches!(self.nodes[item].kind, Kind::Input(tag) if tag.role == Role::ListItem)
        {
            return self.list_label(item);
        }
        // The `P` of a display's lead, kept as the formula's own label.
        if let Some(text) = self.nodes[formula].label {
            return text;
        }
        let sections = self.nodes[parent].sections;
        let text = self.push(Kind::Text, &[], sections, Some(parent));
        let kids = &mut self.nodes[parent].kids;
        let at = kids
            .iter()
            .position(|kid| matches!(kid, Kid::Node(n) if *n == formula))
            .unwrap_or(kids.len());
        kids.insert(at, Kid::Node(text));
        self.nodes[formula].label = Some(text);
        text
    }

    /// The node the equation numbers of the display `formula` are content
    /// of, read after the formula, so that they are not part of the
    /// `Formula`, whose alternate description does not read them (SPEC
    /// §11.1, #658): the element around it where that holds text, such as
    /// a paragraph or a table's cell, else a `P` right after the formula.
    /// In a `Figure`, whose alternate description stands for all it holds,
    /// they are its content, as the formula is.
    fn number(&mut self, formula: usize) -> usize {
        let Some(parent) = self.nodes[formula].parent else {
            return formula;
        };
        if holds_text(self.nodes[parent].kind) {
            return parent;
        }
        if let Some(number) = self.nodes[formula].number {
            return number;
        }
        let sections = self.nodes[parent].sections;
        let text = self.push(Kind::Text, &[], sections, Some(parent));
        let kids = &mut self.nodes[parent].kids;
        let at = kids
            .iter()
            .position(|kid| matches!(kid, Kid::Node(n) if *n == formula))
            .map_or(kids.len(), |i| i + 1);
        kids.insert(at, Kid::Node(text));
        self.nodes[formula].number = Some(text);
        text
    }

    /// The list items around `node` whose markers its text may start
    /// with, by their sources: those whose marker is not yet whole
    /// ([`Self::take_marker`]). The text stage sets an item's marker at the start of its
    /// first paragraph, with the item's source (SPEC §4.5). Most runs are
    /// in no such item, and the walk allocates nothing for them.
    pub(crate) fn marked_items(&self, node: usize) -> Vec<(SourceRef, usize)> {
        let mut items = Vec::new();
        let mut at = Some(node);
        while let Some(n) = at {
            let out = &self.nodes[n];
            if out.marker.is_some()
                && let Kind::Input(tag) = out.kind
            {
                items.push((tag.source, n));
            }
            at = out.parent;
        }
        items
    }

    /// Whether a glyph of the list item `item`'s source showing `text` is
    /// part of its marker: the glyphs that continue the marker's text, from
    /// its start, are, until it is whole. The first that does not ends the
    /// marker, so that text the item's template sets, or text without a
    /// node of its own, after a marker or in place of one, stays out of the
    /// `Lbl`.
    pub(crate) fn take_marker(&mut self, item: usize, text: &str) -> bool {
        let Kind::Input(tag) = self.nodes[item].kind else {
            return false;
        };
        let out = &mut self.nodes[item];
        let Some(taken) = out.marker else {
            return false;
        };
        let marker = tag.text.as_deref().unwrap_or_default();
        let rest = marker.get(taken..).unwrap_or_default();
        if text.is_empty() || !rest.starts_with(text) {
            out.marker = None;
            return false;
        }
        let taken = taken + text.len();
        out.marker = (taken < marker.len()).then_some(taken);
        true
    }

    /// Adds content of the marker of the list item `item`, from
    /// [`Self::marked_items`], to the item's `Lbl` (SPEC §11.1).
    pub(crate) fn marker(&mut self, item: usize, id: Identifier) {
        let label = self.list_label(item);
        self.content(label, id, None, None);
    }

    /// The `Lbl` of the list item `item`, opened before its `LBody`.
    fn list_label(&mut self, item: usize) -> usize {
        if let Some(label) = self.nodes[item].label {
            return label;
        }
        let sections = self.nodes[item].sections;
        let label = self.push(Kind::ListLabel, &[], sections, Some(item));
        let body = self.nodes[item].body;
        let kids = &mut self.nodes[item].kids;
        let at = kids
            .iter()
            .position(|kid| matches!(kid, Kid::Node(n) if Some(*n) == body))
            .unwrap_or(kids.len());
        kids.insert(at, Kid::Node(label));
        self.nodes[item].label = Some(label);
        label
    }

    /// The node of a cell of the row `row`: the one entered before, as the
    /// cells of a row broken across pages continue on the next, or a new
    /// one.
    fn enter_cell(&mut self, row: usize, location: Location, y: Abs) -> usize {
        let out = &self.nodes[row];
        if let Some(index) = out
            .children
            .iter()
            .position(|cell| is_box_of(cell, location))
        {
            let entered = match out.entered[index] {
                Some(entered) => entered,
                None => self.open(row, index, true, y),
            };
            // The top of a cell's part of a row is the top of a page for
            // the boxes in it: a block broken across pages continues there.
            self.leading = true;
            return entered;
        }
        self.enter(row, location, y)
    }

    /// Opens a node for child `index` of `node`, in document order; `moves`
    /// moves the cursor of `node` to it.
    fn open(&mut self, node: usize, index: usize, moves: bool, y: Abs) -> usize {
        let out = &self.nodes[node];
        let children = out.children;
        let tag = &children[index];
        let sections = out.sections + u16::from(tag.role == Role::Section);
        // A note goes right after its anchor's `Reference`, in the node
        // that holds it, such as the `P` of text a `Div` holds directly, so
        // that it is read where it is anchored, before the rest of the
        // anchor's line.
        let location = Location {
            source: tag.source,
            instance: tag.instance,
        };
        let reference = tag
            .foot
            .then(|| self.anchors.get(&location))
            .flatten()
            .and_then(|&r| Some((self.nodes[r].parent?, r)));
        let parent = match reference {
            Some((holder, _)) => holder,
            None => self.container(node, tag.role),
        };
        let child = self.push(Kind::Input(tag), &tag.children, sections, Some(parent));
        // A note found behind the cursor goes before the nodes entered
        // after it in document order, so the tree keeps the source's order;
        // so does a node opened after a float that comes later in document
        // order but was drawn first, at the top of the page (#791).
        let later: Vec<usize> = self.nodes[node].entered[index + 1..]
            .iter()
            .flatten()
            .copied()
            .collect();
        // A node entered later that a `Link` took in (a formula in a link's
        // text) stands for that `Link`, which the note follows, as it
        // follows the text around a marker in a link (SPEC §11.1).
        let lifted: Vec<(usize, bool)> = later
            .iter()
            .filter_map(|&l| {
                let mut n = l;
                while self.nodes[n].parent != Some(parent) {
                    n = self.nodes[n].parent?;
                }
                Some((n, n != l && matches!(self.nodes[n].kind, Kind::Link)))
            })
            .collect();
        // Moving on, a node goes after what is entered, unless what comes
        // after it in document order is a float or a node opened early for
        // one, drawn before it (#791).
        let before_early = later.iter().any(|&n| self.is_float(n) || self.is_early(n));
        let reference = reference.map(|(_, r)| r);
        let kids = &mut self.nodes[parent].kids;
        let after = reference.and_then(|r| {
            kids.iter()
                .position(|kid| matches!(kid, Kid::Node(n) if *n == r))
                .map(|i| i + 1)
        });
        let at = after.unwrap_or_else(|| {
            kids.iter()
                .enumerate()
                .find_map(|(i, kid)| match kid {
                    Kid::Node(n) => lifted
                        .iter()
                        .find(|(m, _)| m == n)
                        .map(|&(_, link)| i + usize::from(link)),
                    _ => None,
                })
                .filter(|_| !moves || before_early)
                .unwrap_or(kids.len())
        });
        kids.insert(at, Kid::Node(child));
        let out = &mut self.nodes[node];
        if moves {
            out.cursor = Some(index);
        }
        out.entered[index] = Some(child);
        if tag.foot {
            self.notes.insert(location, child);
            self.note_pages.insert(child, self.page);
        }
        if tag.role == Role::Heading {
            self.nodes[child].top = Some((self.page, pt(y)));
        }
        child
    }

    /// Whether `node` is a footnote's note ([`Tag::foot`]), whose boxes are
    /// drawn after the rest of their page.
    pub(crate) fn is_foot(&self, node: usize) -> bool {
        matches!(self.nodes[node].kind, Kind::Input(tag) if tag.foot)
    }

    /// Whether `node` is that of an inline formula or image.
    pub(crate) fn is_object(&self, node: usize) -> bool {
        is_object(self.nodes[node].kind)
    }

    /// Whether `node` is a `Figure`: an image, or a drawing, whose lines
    /// and fills are its content (SPEC §9.4).
    pub(crate) fn is_figure(&self, node: usize) -> bool {
        matches!(self.nodes[node].kind, Kind::Input(tag) if tag.role == Role::Figure)
    }

    /// Records that a box of the float `node` was drawn out of the flow,
    /// in a region of the page beside the document's box (SPEC §7.5).
    pub(crate) fn set_moved(&mut self, node: usize) {
        self.nodes[node].moved = true;
    }

    /// Whether `node` is inside a float drawn out of the flow
    /// ([`Self::set_moved`]): a footnote's note anchored there is drawn in
    /// the body after it, before the page's furniture (SPEC §7.8,
    /// D-80-4), not with the notes drawn last.
    pub(crate) fn in_moved_float(&self, node: usize) -> bool {
        let mut at = Some(node);
        while let Some(n) = at {
            if self.nodes[n].moved {
                return true;
            }
            at = self.nodes[n].parent;
        }
        false
    }

    /// Whether a box of the element instance at `location` is a float's
    /// ([`Tag::float`]).
    pub(crate) fn is_float_box(&self, location: Location) -> bool {
        self.float_paths.contains_key(&location)
    }

    /// The node of the float at `location` drawn in a box of `node`, which
    /// holds it at any depth: the nodes around it are entered as they
    /// were, or opened without moving their parents' cursors, in document
    /// order, and continue when their own boxes come (#791). `None` when
    /// `node` does not hold it.
    fn enter_float(&mut self, node: usize, location: Location, y: Abs) -> Option<usize> {
        let children = self.nodes[node].children;
        let path = self.float_paths.get(&location)?;
        let index = children
            .iter()
            .position(|child| path.iter().any(|on| std::ptr::eq(*on, child)))?;
        let child = match self.nodes[node].entered[index] {
            Some(entered) => entered,
            None => {
                let opened = self.open(node, index, false, y);
                self.nodes[opened].early = true;
                opened
            }
        };
        if is_box_of(&children[index], location) {
            return Some(child);
        }
        self.enter_float(child, location, y)
    }

    /// Whether a box of the element instance at `location` is a footnote's
    /// note, whether or not its node could be entered.
    pub(crate) fn is_foot_box(&self, location: Location) -> bool {
        self.feet
            .get(&location.source)
            .is_some_and(|instances| instances.contains(&location.instance))
    }

    /// Whether a glyph of `source` from the element instance `instance`,
    /// drawn in a box of `node`, is the marker of that footnote's anchor:
    /// a glyph of a footnote's own source and instance, which the text
    /// stage names on every glyph of a marker, outside its note.
    pub(crate) fn anchor(&self, node: usize, source: SourceRef, instance: Location) -> bool {
        if instance.source != source || !self.is_foot_box(instance) {
            return false;
        }
        // The marker before a note's text is the note's own.
        let mut at = Some(node);
        while let Some(n) = at {
            if self.is_foot(n) {
                return false;
            }
            at = self.nodes[n].parent;
        }
        true
    }

    /// Whether the `Reference` `r` of the footnote `anchor` is the last
    /// thing `holder` holds but the footnote's `Note`, so that the next
    /// piece of the anchor's marker goes on in it.
    fn continues(&self, holder: usize, r: usize, anchor: Location) -> bool {
        let note = self.notes.get(&anchor).copied();
        let kids = &self.nodes[holder].kids;
        let is = |kid: Option<&Kid>, node: Option<usize>| matches!((kid, node), (Some(Kid::Node(n)), Some(m)) if *n == m);
        let len = kids.len();
        is(kids.last(), Some(r))
            || (len >= 2 && is(kids.last(), note) && is(kids.get(len - 2), Some(r)))
    }

    /// Adds marked content to `node`: to the `Link` of run `link` in it,
    /// if it is a link's text, or to the `Reference` of the footnote
    /// `anchor`, if it is the marker of its anchor.
    pub(crate) fn content(
        &mut self,
        node: usize,
        id: Identifier,
        link: Option<usize>,
        anchor: Option<Location>,
    ) {
        let target = self.text_target(node);
        self.note_heading(target);
        self.note_figure(target);
        if link.is_none()
            && let Some(anchor) = anchor
        {
            let reference = match self.reference {
                Some((at, r)) if at == anchor && self.continues(target, r, at) => r,
                _ => {
                    let sections = self.nodes[target].sections;
                    let r = self.push(Kind::Reference, &[], sections, Some(target));
                    self.nodes[target].kids.push(Kid::Node(r));
                    self.reference = Some((anchor, r));
                    self.anchors.insert(anchor, r);
                    r
                }
            };
            self.nodes[reference].kids.push(Kid::Content(id));
            return;
        }
        let Some(link) = link else {
            self.nodes[target].kids.push(Kid::Content(id));
            return;
        };
        if self.links.len() <= link {
            self.links.resize(link + 1, None);
        }
        // A formula or an image inside a link's text keeps its content in
        // its own node, whose alternate description reads it, which the
        // `Link` takes in, so that the tree keeps the order of the text.
        if is_object(self.nodes[target].kind) {
            let objects = self.link_objects.entry(link).or_default();
            if !objects.contains(&target) {
                objects.push(target);
                if let Some(out) = self.links[link] {
                    self.adopt(link, out);
                }
            }
            self.nodes[target].kids.push(Kid::Content(id));
            return;
        }
        // The run's `Link` takes its text while nothing but footnotes, which
        // follow the text around their anchors, came after it; else a new
        // one does, which takes its annotations from then on.
        let out = match self.links[link] {
            Some(out) if self.nodes[out].parent == Some(target) && self.is_last(target, out) => out,
            _ => self.link_node(link, target),
        };
        self.nodes[out].kids.push(Kid::Content(id));
    }

    /// Whether `out` is the last kid of `parent` but footnotes' notes.
    fn is_last(&self, parent: usize, out: usize) -> bool {
        for kid in self.nodes[parent].kids.iter().rev() {
            match kid {
                Kid::Node(n) if *n == out => return true,
                Kid::Node(n) if self.is_foot(*n) => {}
                _ => return false,
            }
        }
        false
    }

    /// Makes the `Link` of run `link` as the last kid of `target`, taking in
    /// the run's formulas and images right before it.
    fn link_node(&mut self, link: usize, target: usize) -> usize {
        let sections = self.nodes[target].sections;
        let out = self.push(Kind::Link, &[], sections, Some(target));
        self.nodes[target].kids.push(Kid::Node(out));
        self.links[link] = Some(out);
        self.adopt(link, out);
        out
    }

    /// Moves into the `Link` `out` the formulas and images of run `link`
    /// that are kids of its parent right before or after it, but for
    /// footnotes' notes between: those set in its text just before or
    /// after the text it holds.
    fn adopt(&mut self, link: usize, out: usize) {
        let Some(objects) = self.link_objects.get(&link) else {
            return;
        };
        let Some(parent) = self.nodes[out].parent else {
            return;
        };
        let objects = objects.clone();
        let kids = &self.nodes[parent].kids;
        let Some(at) = kids
            .iter()
            .position(|kid| matches!(kid, Kid::Node(n) if *n == out))
        else {
            return;
        };
        let is_object = |kid: &Kid| matches!(kid, Kid::Node(n) if objects.contains(n));
        let is_note = |kid: &Kid| matches!(kid, Kid::Node(n) if self.is_foot(*n));
        let mut before = Vec::new();
        for (i, kid) in kids[..at].iter().enumerate().rev() {
            if is_object(kid) {
                before.push(i);
            } else if !is_note(kid) {
                break;
            }
        }
        let mut after = Vec::new();
        for (i, kid) in kids.iter().enumerate().skip(at + 1) {
            if is_object(kid) {
                after.push(i);
            } else if !is_note(kid) {
                break;
            }
        }
        // Remove from the end, so that the indices before stay right.
        let mut taken_after = Vec::new();
        for &i in after.iter().rev() {
            if let Kid::Node(n) = self.nodes[parent].kids.remove(i) {
                taken_after.push(n);
            }
        }
        let mut taken_before = Vec::new();
        for &i in &before {
            if let Kid::Node(n) = self.nodes[parent].kids.remove(i) {
                taken_before.push(n);
            }
        }
        taken_before.reverse();
        taken_after.reverse();
        let first = self.nodes[out]
            .kids
            .iter()
            .position(|kid| !matches!(kid, Kid::Annotation(_)))
            .unwrap_or(self.nodes[out].kids.len());
        for (i, &n) in taken_before.iter().enumerate() {
            self.nodes[out].kids.insert(first + i, Kid::Node(n));
            self.nodes[n].parent = Some(out);
        }
        for &n in &taken_after {
            self.nodes[out].kids.push(Kid::Node(n));
            self.nodes[n].parent = Some(out);
        }
    }

    /// Adds an annotation of run `link` to its `Link`, after the
    /// annotations it has, before its content.
    pub(crate) fn annotation(&mut self, link: usize, id: Identifier) {
        // A link that is only formulas or images has its `Link` around
        // them, for its annotations.
        if self.links.get(link).copied().flatten().is_none()
            && let Some(&object) = self.link_objects.get(&link).and_then(|o| o.first())
            && let Some(parent) = self.nodes[object].parent
        {
            if self.links.len() <= link {
                self.links.resize(link + 1, None);
            }
            // Where its first formula or image is, which it takes in.
            let sections = self.nodes[parent].sections;
            let out = self.push(Kind::Link, &[], sections, Some(parent));
            let kids = &mut self.nodes[parent].kids;
            let at = kids
                .iter()
                .position(|kid| matches!(kid, Kid::Node(n) if *n == object))
                .unwrap_or(kids.len());
            kids.insert(at, Kid::Node(out));
            self.links[link] = Some(out);
            self.adopt(link, out);
        }
        let Some(Some(out)) = self.links.get(link).copied() else {
            return;
        };
        let kids = &mut self.nodes[out].kids;
        let at = kids
            .iter()
            .position(|kid| !matches!(kid, Kid::Annotation(_)))
            .unwrap_or(kids.len());
        kids.insert(at, Kid::Annotation(id));
    }

    /// Notes the headings for the outline that `target`, which content is
    /// about to be added to, shows for the first time: `target` itself or
    /// a node around it, such as the heading around a formula or an image.
    /// A heading is in the outline once it shows something, as it is in
    /// the tree only then; without text, it cannot have a title.
    fn note_heading(&mut self, target: usize) {
        let mut at = Some(target);
        // The nodes around one that shows show too, so the walk stops at
        // the first that does.
        while let Some(node) = at {
            let out = &mut self.nodes[node];
            if out.shows {
                break;
            }
            out.shows = true;
            at = out.parent;
            if let Kind::Input(tag) = out.kind
                && tag.role == Role::Heading
            {
                match (tag.text.as_ref().filter(|t| !t.is_empty()), out.top) {
                    (Some(text), Some((page, y))) => {
                        let level = out.sections.clamp(1, 6);
                        self.headings.push((level, text.clone(), page, y));
                    }
                    _ => self.untitled.push(tag.source),
                }
            }
        }
    }

    /// Notes a figure without an alternate description when `target`,
    /// which content is about to be added to, is one that shows nothing
    /// yet.
    fn note_figure(&mut self, target: usize) {
        let out = &self.nodes[target];
        if let Kind::Input(tag) = out.kind
            && tag.role == Role::Figure
            && out.kids.is_empty()
            && tag.text.as_ref().is_none_or(|t| t.trim().is_empty())
        {
            self.undescribed.push(tag.source);
        }
    }

    /// Where a child of `role` of a node goes: into the node, or for a
    /// list item's body, into its `LBody`.
    fn container(&mut self, node: usize, role: Role) -> usize {
        let Kind::Input(tag) = self.nodes[node].kind else {
            return node;
        };
        if tag.role != Role::ListItem || role == Role::Label {
            return node;
        }
        if let Some(body) = self.nodes[node].body {
            return body;
        }
        let sections = self.nodes[node].sections;
        let body = self.push(Kind::ListBody, &[], sections, Some(node));
        self.nodes[node].kids.push(Kid::Node(body));
        self.nodes[node].body = Some(body);
        body
    }

    /// Where text that `node` holds directly goes: into the node if PDF
    /// allows text there, else into a `P` of its own.
    fn text_target(&mut self, node: usize) -> usize {
        if holds_text(self.nodes[node].kind) {
            return node;
        }
        if let Some(text) = self.nodes[node].text {
            return text;
        }
        let parent = self.container(node, Role::Paragraph);
        let sections = self.nodes[node].sections;
        let text = self.push(Kind::Text, &[], sections, Some(parent));
        self.nodes[parent].kids.push(Kid::Node(text));
        self.nodes[node].text = Some(text);
        text
    }

    /// The tag tree, in the document's language, the headings for the
    /// outline, and what PDF/UA-1 does not allow in it.
    pub(crate) fn finish(self, lang: Option<&str>) -> Finished {
        let mut tree = TagTree::new().with_lang(lang.map(String::from));
        let mut taken: Vec<Option<Out<'a>>> = self.nodes.into_iter().map(Some).collect();
        let mut misplaced = Vec::new();
        let top = Place::Other;
        // The document's node is the tree's root `Document`; content the
        // top holds directly (none, from the page builder) goes in a `P`.
        for kid in take(&mut taken, Self::TOP).kids {
            match kid {
                Kid::Node(node) => {
                    let out = take(&mut taken, node);
                    if let Kind::Input(tag) = out.kind
                        && tag.role == Role::Document
                    {
                        let parent = (top, Some(tag.source));
                        for kid in out.kids {
                            if let Some(node) = kid_node(kid, parent, &mut taken, &mut misplaced) {
                                tree.push(node);
                            }
                        }
                    } else {
                        let at = place(&out.kind);
                        let source = source_of(&out.kind);
                        if let Some(group) = group(out, None, &mut taken, &mut misplaced) {
                            check(top, at, None, source, &mut misplaced);
                            tree.push(group);
                        }
                    }
                }
                Kid::Content(id) | Kid::Annotation(id) => {
                    tree.push(TagGroup::with_children(KTag::P, vec![id.into()]));
                }
            }
        }
        Finished {
            tree,
            headings: self.headings,
            missing: Missing {
                untitled: self.untitled,
                undescribed: self.undescribed,
                misplaced,
            },
        }
    }
}

/// Whether a box of the element instance at `location` is a box of a node
/// that `tag`, a node without a box, holds, directly or through other
/// nodes without boxes.
fn through(tag: &Tag, location: Location) -> bool {
    tag.boxless
        && tag
            .children
            .iter()
            .any(|child| is_box_of(child, location) || through(child, location))
}

/// A cell's span as PDF writes it: only where it is more than one.
fn span_of(n: u32) -> Option<std::num::NonZeroU32> {
    std::num::NonZeroU32::new(n).filter(|n| n.get() > 1)
}

/// Whether a tag or one of its descendants is a box of the element
/// instance at `location`.
fn holds(tag: &Tag, location: Location) -> bool {
    is_box_of(tag, location) || tag.children.iter().any(|c| holds(c, location))
}

/// Whether a node is that of an inline formula or image, whose content
/// its alternate description reads.
fn is_object(kind: Kind<'_>) -> bool {
    matches!(kind, Kind::Input(tag) if matches!(tag.role, Role::Formula | Role::Figure))
}

/// Whether PDF allows text directly in a node of a kind.
fn holds_text(kind: Kind<'_>) -> bool {
    match kind {
        Kind::Text | Kind::ListLabel => true,
        Kind::Input(tag) => matches!(
            tag.role,
            Role::Title
                | Role::Heading
                | Role::Paragraph
                | Role::Label
                | Role::Caption
                | Role::Code
                | Role::Formula
                | Role::Figure
                | Role::TableHeader(_)
                | Role::TableCell(_)
        ),
        Kind::Top | Kind::ListBody | Kind::Link | Kind::Reference => false,
    }
}

/// Whether a node is a list item whose marker is its `Lbl`: any but a
/// term list's, whose term is its label.
fn is_marked(tag: &Tag) -> bool {
    tag.role == Role::ListItem
        && tag.text.as_ref().is_some_and(|t| !t.is_empty())
        && !tag.children.iter().any(|c| c.role == Role::Label)
}

/// Whether a group of the element instance at `location` is a box of
/// `tag`: they name the same source and the same instance.
fn is_box_of(tag: &Tag, location: Location) -> bool {
    tag.source == location.source && tag.instance == location.instance
}

fn take<'a>(nodes: &mut [Option<Out<'a>>], index: usize) -> Out<'a> {
    nodes[index].take().expect("a node is written once")
}

/// What PDF allows around and inside a structure element: tables hold
/// rows, rows cells, lists items and items their labels and bodies (ISO
/// 32000-1 §14.8.4.3, which PDF/UA-1 §7.2 asks to be followed).
#[derive(Copy, Clone, Eq, PartialEq)]
enum Place {
    /// A `Table`, which holds rows and a caption.
    Table,
    /// A `TR`, which holds cells.
    Row,
    /// A `TH` or `TD`, in a row.
    Cell,
    /// An `L`, which holds items, lists and a caption.
    List,
    /// An `LI`, in a list, which holds a label and a body.
    Item,
    /// An `Lbl` or `LBody`, in an item.
    ItemPart,
    /// A `Caption`, which a table or list may hold.
    Caption,
    /// Marked content or an annotation.
    Content,
    /// Any other element.
    Other,
}

/// What a node written is, for [`check`].
fn place(kind: &Kind<'_>) -> Place {
    match kind {
        Kind::ListBody | Kind::ListLabel => Place::ItemPart,
        Kind::Top | Kind::Text | Kind::Link | Kind::Reference => Place::Other,
        Kind::Input(tag) => match tag.role {
            Role::Table => Place::Table,
            Role::TableRow => Place::Row,
            Role::TableHeader(_) | Role::TableCell(_) => Place::Cell,
            Role::List(_) => Place::List,
            Role::ListItem => Place::Item,
            Role::Label => Place::ItemPart,
            Role::Caption => Place::Caption,
            _ => Place::Other,
        },
    }
}

/// The source of a node written for an element of the input.
fn source_of(kind: &Kind<'_>) -> Option<SourceRef> {
    match kind {
        Kind::Input(tag) => Some(tag.source),
        _ => None,
    }
}

/// Notes a node that stands where PDF does not allow it, a `child` in a
/// `parent`, at its source or, without one, its parent's.
fn check(
    parent: Place,
    child: Place,
    parent_source: Option<SourceRef>,
    child_source: Option<SourceRef>,
    misplaced: &mut Vec<SourceRef>,
) {
    let inside = match parent {
        Place::Table => matches!(child, Place::Row | Place::Caption),
        Place::Row => child == Place::Cell,
        Place::List => matches!(child, Place::Item | Place::List | Place::Caption),
        Place::Item => child == Place::ItemPart,
        _ => true,
    };
    let around = match child {
        Place::Row => parent == Place::Table,
        Place::Cell => parent == Place::Row,
        Place::Item => parent == Place::List,
        Place::ItemPart => parent == Place::Item,
        _ => true,
    };
    if !(inside && around) {
        let source = child_source
            .or(parent_source)
            .unwrap_or(SourceRef::DETACHED);
        if !misplaced.contains(&source) {
            misplaced.push(source);
        }
    }
}

/// A kid of a node, which is `parent` with its source or that of the
/// nearest node around it with one, as a node of the tree, or `None` if
/// it holds nothing.
fn kid_node(
    kid: Kid,
    parent: (Place, Option<SourceRef>),
    nodes: &mut [Option<Out<'_>>],
    misplaced: &mut Vec<SourceRef>,
) -> Option<Node> {
    let (at, source, node) = match kid {
        Kid::Node(index) => {
            let out = take(nodes, index);
            let (at, source) = (place(&out.kind), source_of(&out.kind));
            let inside = group(out, parent.1, nodes, misplaced)?;
            (at, source, Node::Group(inside))
        }
        Kid::Content(id) | Kid::Annotation(id) => (Place::Content, None, Node::Leaf(id)),
    };
    check(parent.0, at, parent.1, source, misplaced);
    Some(node)
}

/// A node as a tag group, or `None` if it holds nothing, but for a cell of
/// a table that shows something: without it, its row would have fewer
/// columns than the others (#1708). `around` is the
/// source of the nearest node around it that has one, where what stands
/// misplaced in a node without a source is reported.
fn group(
    out: Out<'_>,
    around: Option<SourceRef>,
    nodes: &mut [Option<Out<'_>>],
    misplaced: &mut Vec<SourceRef>,
) -> Option<TagGroup> {
    let parent = (place(&out.kind), source_of(&out.kind).or(around));
    // A table that shows nothing is left out with its cells.
    if parent.0 == Place::Table && !out.shows {
        return None;
    }
    let cell = parent.0 == Place::Cell;
    let tag: TagKind = match out.kind {
        Kind::Top => KTag::Div.into(),
        Kind::Text => KTag::P.into(),
        Kind::ListBody => KTag::LBody.into(),
        Kind::ListLabel => KTag::Lbl.into(),
        Kind::Link => KTag::Link.into(),
        Kind::Reference => KTag::Reference.into(),
        Kind::Input(tag) => match tag.role {
            Role::Document | Role::Group => KTag::Div.into(),
            Role::Title => KTag::Title.into(),
            Role::Section => KTag::Section.into(),
            Role::Heading => {
                let level = NonZeroU16::new(out.sections.clamp(1, 6)).expect("at least one");
                let title = tag.text.as_ref().map(|t| t.to_string());
                KTag::Hn(level, title).into()
            }
            Role::Paragraph => KTag::P.into(),
            Role::List(kind) => KTag::L(match kind {
                ListKind::Bulleted => ListNumbering::Disc,
                ListKind::Numbered => ListNumbering::Decimal,
                ListKind::Terms => ListNumbering::None,
            })
            .into(),
            Role::ListItem => KTag::LI.into(),
            Role::Label => KTag::Lbl.into(),
            Role::Caption => KTag::Caption.into(),
            Role::Note => KTag::Note.into(),
            Role::Code => KTag::Code.into(),
            Role::Formula => KTag::Formula(tag.text.as_ref().map(|t| t.to_string())).into(),
            Role::Figure => KTag::Figure(tag.text.as_ref().map(|t| t.to_string())).into(),
            Role::Table => KTag::Table.into(),
            Role::TableRow => KTag::TR.into(),
            Role::TableHeader(span) => KTag::TH(TableHeaderScope::Column)
                .with_row_span(span_of(span.rows))
                .with_col_span(span_of(span.columns))
                .into(),
            Role::TableCell(span) => KTag::TD
                .with_row_span(span_of(span.rows))
                .with_col_span(span_of(span.columns))
                .into(),
        },
    };
    let children: Vec<Node> = out
        .kids
        .into_iter()
        .filter_map(|kid| kid_node(kid, parent, nodes, misplaced))
        .collect();
    (cell || !children.is_empty()).then(|| TagGroup::with_children(tag, children))
}

/// The outline: a bookmark for each heading, nested by level, and one for
/// each of `groups` before the headings on its pages, which it holds: a
/// heading is a level deeper for each group whose pages hold its page.
pub(crate) fn outline(headings: Vec<Heading>, groups: &[crate::BookmarkGroup]) -> Outline {
    // The groups, each before the first heading on or after its first
    // page, then the headings, each as deep as the groups that hold it.
    let mut groups: Vec<&crate::BookmarkGroup> =
        groups.iter().filter(|g| !g.pages.is_empty()).collect();
    groups.sort_by_key(|g| (g.pages.start, g.level));
    let mut marks: Vec<Heading> = Vec::with_capacity(headings.len() + groups.len());
    let mut waiting = groups.iter().peekable();
    for (level, text, page, y) in headings {
        while let Some(group) = waiting.next_if(|g| g.pages.start <= page) {
            marks.push((
                group.level.max(1),
                group.title.clone(),
                group.pages.start,
                0.0,
            ));
        }
        let held = groups.iter().filter(|g| g.pages.contains(&page)).count();
        let level = level.saturating_add(u16::try_from(held).unwrap_or(u16::MAX));
        marks.push((level, text, page, y));
    }
    for group in waiting {
        marks.push((
            group.level.max(1),
            group.title.clone(),
            group.pages.start,
            0.0,
        ));
    }
    let headings = marks;
    let mut outline = Outline::new();
    // The open bookmarks, outermost first.
    let mut open: Vec<(u16, OutlineNode)> = Vec::new();
    let close = |open: &mut Vec<(u16, OutlineNode)>, outline: &mut Outline| {
        let (_, node) = open.pop().expect("a bookmark is open");
        match open.last_mut() {
            Some((_, parent)) => parent.push_child(node),
            None => outline.push_child(node),
        }
    };
    for (level, text, page, y) in headings {
        while open.last().is_some_and(|(l, _)| *l >= level) {
            close(&mut open, &mut outline);
        }
        let destination = XyzDestination::new(page, krilla::geom::Point::from_xy(0.0, y));
        open.push((level, OutlineNode::new(text.to_string(), destination)));
    }
    while !open.is_empty() {
        close(&mut open, &mut outline);
    }
    outline
}
