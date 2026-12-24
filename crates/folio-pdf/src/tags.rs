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
//! For PDF/UA-2 the elements that destinations lead to have ids, a
//! footnote's `Reference` and its note name each other, and a formula with
//! MathML ([`Tag::math`]) holds a `math` element whose tokens hold its
//! glyphs, each found by its source and text ([`Tagger::math`]).
//!
//! A heading is `H1` to `H6` by the sections around it, so levels never
//! skip, as PDF/UA-1 asks (§7.4.2), whatever levels the source wrote.

use std::collections::HashMap;
use std::num::{NonZeroU16, NonZeroU64};

use ecow::EcoString;
use folio_component::{Abs, Location, Point, SourceRef};
use folio_math::mathml::{Body, Element, Piece, plain};
use krilla::destination::XyzDestination;
use krilla::embed::{AssociationKind, EmbeddedFile, MimeType};
use krilla::outline::{Outline, OutlineNode};
use krilla::tagging::{
    Identifier, ListNumbering, Node, NoteType, TableHeaderScope, Tag as KTag, TagGroup, TagId,
    TagKind, TagTree,
};

use crate::{Destination, ListKind, Role, Tag, is_private, pt};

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
    /// The node that the mark of a continued footnote is being drawn in,
    /// with the `P` of the text it held directly before ([`Self::mark`]).
    marking: Option<(usize, Option<usize>)>,
    /// The headings, as they are drawn.
    headings: Vec<Heading>,
    /// The sources of headings with content but no text, which cannot
    /// have a title.
    untitled: Vec<SourceRef>,
    /// The sources of figures with content but no alternate description.
    undescribed: Vec<SourceRef>,
    /// For PDF/UA-2, the formulas with content but no MathML.
    unmathed: Vec<SourceRef>,
    /// For PDF/UA-2, the figures whose descriptions have a character of a
    /// private use area, and the character.
    private: Vec<(SourceRef, char)>,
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
    /// What PDF/UA-2 asks for besides, or `None` for PDF/UA-1.
    named: Option<Named<'a>>,
}

/// What the tagger notes for PDF/UA-2: the elements that others name, and
/// the tokens of the formulas.
#[derive(Default)]
struct Named<'a> {
    /// The document's destinations.
    destinations: &'a [Destination],
    /// The node of the first box of each element instance that a
    /// destination is at, and of its first glyphs.
    arrived: HashMap<Location, (Option<usize>, Option<usize>)>,
    /// The node that the first content of each page is in.
    first: HashMap<usize, usize>,
    /// The nodes that hold a marker of a footnote's anchor, in order, each
    /// with the footnote.
    references: Vec<(Location, usize)>,
    /// The tokens of each formula with MathML, by its node.
    formulas: HashMap<usize, Tokens>,
}

/// The tokens of a formula's MathML, as its glyphs are drawn. They are
/// numbered in document order.
#[derive(Default)]
struct Tokens {
    /// The pieces of each source not drawn yet, in the order math layout
    /// draws them: the token, or `None` for what shows the structure, and
    /// the text its glyph run shows, or `None` for a line.
    waiting: HashMap<SourceRef, Vec<Waiting>>,
    /// The content of each token.
    content: Vec<Vec<Identifier>>,
    /// Whether each is an accent, or what else grows only across.
    marks: Vec<bool>,
    /// The glyph run drawn last, and its token, if it is of one.
    last: Option<(MathRun, Option<usize>)>,
}

/// A piece of a formula not drawn yet: its token and its text.
type Waiting = (Option<usize>, Option<EcoString>);

/// A glyph run of a formula.
#[derive(Debug, Clone)]
pub(crate) struct MathRun {
    /// The node it names.
    pub(crate) source: SourceRef,
    /// The text it shows.
    pub(crate) text: EcoString,
    /// Whether it has no advance, as the parts of a tall delimiter have
    /// none.
    pub(crate) part: bool,
    /// Its font size.
    pub(crate) size: Abs,
    /// Its place on the page.
    pub(crate) at: Point,
}

impl MathRun {
    /// Whether it may be the part of a tall delimiter that follows the part
    /// `last`: the same text of the same node in the same size, straight
    /// above or below it.
    fn stacks_on(&self, last: &Self) -> bool {
        self.part
            && last.part
            && self.source == last.source
            && self.text == last.text
            && self.size == last.size
            && self.at.x == last.at.x
    }
}

/// What a glyph run or a line drawn in a formula is.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub(crate) enum InMath {
    /// It is in no formula with MathML.
    No,
    /// Content of a token of the formula, by its number.
    Token(usize),
    /// What shows the formula's structure and is no character of it, such
    /// as a radical sign: an artifact, as the MathML says it.
    Structure,
}

/// What the tagger gives: the tag tree, the headings for the outline, and
/// the nodes PDF/UA-1 does not allow as they are.
pub(crate) struct Finished {
    pub(crate) tree: TagTree,
    /// For PDF/UA-2, the element of each destination, by its index in
    /// [`Navigation::destinations`](crate::Navigation::destinations).
    pub(crate) destinations: HashMap<usize, TagId>,
    /// For PDF/UA-2, the element that the first content of each page is in.
    pub(crate) pages: HashMap<usize, TagId>,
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
    /// For PDF/UA-2, formulas with content but no MathML.
    pub(crate) unmathed: Vec<SourceRef>,
    /// For PDF/UA-2, the figures whose descriptions have a character of a
    /// private use area, and the character.
    pub(crate) private: Vec<(SourceRef, char)>,
    /// Elements that stand where PDF does not allow them ([`Place`]),
    /// such as a paragraph in a table's row: the element's source, or
    /// that of the element around it.
    pub(crate) misplaced: Vec<SourceRef>,
}

impl Missing {
    /// Whether the document fails its standard in a way that krilla's
    /// validator does not check.
    pub(crate) fn unchecked(&self) -> bool {
        !self.misplaced.is_empty() || !self.unmathed.is_empty() || !self.private.is_empty()
    }
}

/// A heading for the outline.
#[derive(Debug, Clone)]
pub(crate) struct Heading {
    pub(crate) level: u16,
    pub(crate) text: EcoString,
    pub(crate) page: usize,
    /// Its top on the page.
    pub(crate) top: f32,
    /// Its node.
    node: usize,
    /// For PDF/UA-2, its structure element, once the tree is made.
    element: Option<TagId>,
}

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
    /// The id it is written with, where another element, a destination or
    /// the outline names it.
    id: Option<TagId>,
    /// The ids of the elements it refers to.
    refs: Vec<TagId>,
    /// For PDF/UA-2, the source of the element it is or is in, by which
    /// [`misnested`] names it.
    source: Option<NonZeroU64>,
    /// The content of the tokens of its MathML, for a formula that has it.
    tokens: Option<Vec<Vec<Identifier>>>,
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

    /// A tagger for a document of the structure `root`, for PDF/UA-2 with
    /// its `destinations`, or `None` for PDF/UA-1.
    pub(crate) fn new(root: &'a Tag, destinations: Option<&'a [Destination]>) -> Self {
        let mut tagger = Self {
            nodes: Vec::new(),
            page: 0,
            leading: true,
            marking: None,
            headings: Vec::new(),
            untitled: Vec::new(),
            undescribed: Vec::new(),
            unmathed: Vec::new(),
            private: Vec::new(),
            links: Vec::new(),
            link_objects: HashMap::new(),
            feet: HashMap::new(),
            notes: HashMap::new(),
            note_pages: HashMap::new(),
            reference: None,
            anchors: HashMap::new(),
            float_paths: HashMap::new(),
            named: destinations.map(|destinations| Named {
                destinations,
                arrived: destinations
                    .iter()
                    .filter(|d| !d.location.source.is_detached())
                    .map(|d| (d.location, (None, None)))
                    .collect(),
                ..Named::default()
            }),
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
            id: None,
            refs: Vec::new(),
            source: None,
            tokens: None,
        });
        let node = self.nodes.len() - 1;
        if let Some(named) = &mut self.named
            && let Kind::Input(tag) = kind
            && let Some(math) = &tag.math
        {
            named.formulas.insert(node, Tokens::new(math));
        }
        node
    }

    /// Whether [`Self::arrive`] needs to know of glyphs.
    pub(crate) fn awaits(&self) -> bool {
        self.named.as_ref().is_some_and(|n| !n.arrived.is_empty())
    }

    /// Notes that a box of the element instance at `location`, or without
    /// `boxed` a glyph of it, is drawn in `node`, for the destinations at
    /// it.
    pub(crate) fn arrive(&mut self, location: Location, node: usize, boxed: bool) {
        if let Some(named) = &mut self.named
            && let Some((first_box, first_glyph)) = named.arrived.get_mut(&location)
        {
            let slot = if boxed { first_box } else { first_glyph };
            slot.get_or_insert(node);
        }
    }

    /// What a glyph run, or a line of `source`, is in the formula `node`:
    /// the first token not drawn yet that has it takes it. A tall
    /// delimiter's parts are one token's: math layout draws them one after
    /// the other from its foot up, each without an advance.
    pub(crate) fn math(&mut self, node: usize, source: SourceRef, run: Option<MathRun>) -> InMath {
        let Some(tokens) = self.named.as_mut().and_then(|n| n.formulas.get_mut(&node)) else {
            return InMath::No;
        };
        let text = run.as_ref().map(|run| plain(&run.text));
        let part_of = |upward: bool| match (&tokens.last, &run) {
            (Some((last, token)), Some(run))
                if run.stacks_on(last)
                    && token.is_none_or(|token| !tokens.marks[token])
                    && (!upward || run.at.y < last.at.y) =>
            {
                Some(*token)
            }
            _ => None,
        };
        let part = part_of(true);
        let next = || {
            let waiting = tokens.waiting.get_mut(&source)?;
            let at = waiting.iter().position(|(_, t)| *t == text)?;
            Some(waiting.remove(at).0)
        };
        let token = part
            .or_else(next)
            .or_else(|| part_of(false))
            .unwrap_or(None);
        tokens.last = run.map(|run| (run, token));
        let Some(token) = token else {
            // A formula may show nothing else: a root over a blank.
            self.note_heading(node);
            if let Some(named) = &mut self.named {
                named.first.entry(self.page).or_insert(node);
            }
            return InMath::Structure;
        };
        InMath::Token(token)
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
        // Text the node holds directly goes on where it was before the mark.
        if let Some((node, text)) = self.marking.take() {
            self.nodes[node].text = text;
        }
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
        self.content(label, id, None, None, None);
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
        token: Option<usize>,
    ) {
        let target = self.text_target(node);
        self.note_heading(target);
        self.note_figure(target);
        if let Some(named) = &mut self.named {
            named.first.entry(self.page).or_insert(target);
        }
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
                    self.refer(anchor, r);
                    r
                }
            };
            self.nodes[reference].kids.push(Kid::Content(id));
            return;
        }
        let Some(link) = link else {
            self.hold(target, id, token);
            return;
        };
        if self.links.len() <= link {
            self.links.resize(link + 1, None);
        }
        // A formula or an image inside a link's text keeps its content in
        // its own node, whose alternate description reads it, which the
        // `Link` takes in, so that the tree keeps the order of the text.
        if is_object(self.nodes[target].kind) {
            self.link_object(target, link);
            self.hold(target, id, token);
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
        if let Some(anchor) = anchor {
            self.refer(anchor, out);
        }
    }

    /// Notes that the formula or image `node` is in the text of run `link`,
    /// whose `Link` takes it in, whatever it shows: a fraction of blanks is
    /// only lines, which are no content, and is a link's area all the same.
    pub(crate) fn link_object(&mut self, node: usize, link: usize) {
        let objects = self.link_objects.entry(link).or_default();
        if !objects.contains(&node) {
            objects.push(node);
            if let Some(out) = self.links.get(link).copied().flatten() {
                self.adopt(link, out);
            }
        }
    }

    /// Adds content to `target`, or to a token of its MathML.
    fn hold(&mut self, target: usize, id: Identifier, token: Option<usize>) {
        let tokens = self
            .named
            .as_mut()
            .and_then(|n| n.formulas.get_mut(&target));
        match (token, tokens) {
            (Some(token), Some(tokens)) => tokens.content[token].push(id),
            _ => self.nodes[target].kids.push(Kid::Content(id)),
        }
    }

    /// Notes that `node` holds a marker of the footnote's anchor.
    fn refer(&mut self, footnote: Location, node: usize) {
        if let Some(named) = &mut self.named
            && !named.references.contains(&(footnote, node))
        {
            named.references.push((footnote, node));
        }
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
        // A table is written only where it shows something: an area does.
        self.note_heading(out);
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
                        self.headings.push(Heading {
                            level,
                            text: text.clone(),
                            page,
                            top: y,
                            node,
                            element: None,
                        });
                    }
                    _ => self.untitled.push(tag.source),
                }
            }
        }
    }

    /// Notes a figure without an alternate description, or for PDF/UA-2 a
    /// formula without MathML, when `target`, which content is about to be
    /// added to, is one that shows nothing yet.
    fn note_figure(&mut self, target: usize) {
        let out = &self.nodes[target];
        if self.named.is_some()
            && let Kind::Input(tag) = out.kind
            && tag.role == Role::Formula
            && tag.math.is_none()
            && out.kids.is_empty()
        {
            self.unmathed.push(tag.source);
        }
        if self.named.is_some()
            && let Kind::Input(tag) = out.kind
            && tag.role == Role::Figure
            && out.kids.is_empty()
            && let Some(c) = tag
                .text
                .iter()
                .flat_map(|t| t.chars())
                .find(|&c| is_private(c))
        {
            self.private.push((tag.source, c));
        }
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

    /// Has the mark of a continued footnote, drawn next in `node`, go in a
    /// `P` of its own where the text `node` holds directly is not the last
    /// thing before it (SPEC §7.8): it stands where its page goes on, not
    /// with text from before a table. All the runs of the mark go in it,
    /// until the walk passes other content ([`Self::advance`]).
    pub(crate) fn mark(&mut self, node: usize) {
        if self.marking.is_some() {
            return;
        }
        let text = self.nodes[node].text;
        self.marking = Some((node, text));
        let last = text.is_some_and(|text| {
            let parent = self.nodes[text].parent;
            parent.is_some_and(|parent| self.is_last(parent, text))
        });
        if !last {
            self.nodes[node].text = None;
        }
    }

    /// The tag tree, in the document's language, the headings for the
    /// outline, and what PDF/UA-1 does not allow in it.
    pub(crate) fn finish(
        mut self,
        lang: Option<&str>,
        page_of: &dyn Fn(&str) -> Option<usize>,
    ) -> Finished {
        let mut tree = TagTree::new().with_lang(lang.map(String::from));
        let ua2 = self.named.is_some();
        self.order_headings();
        let (destinations, pages) = self.name(page_of);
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
        if ua2 {
            tree.children = lift(std::mem::take(&mut tree.children));
            misnested(&tree, &mut misplaced);
        }
        Finished {
            tree,
            destinations,
            pages,
            headings: self.headings,
            missing: Missing {
                untitled: self.untitled,
                undescribed: self.undescribed,
                unmathed: self.unmathed,
                private: self.private,
                misplaced,
            },
        }
    }
}

impl<'a> Tagger<'a> {
    /// Puts the headings in the order of the tree, which their bookmarks
    /// follow: a slide's areas, and floats, are drawn in another (SPEC
    /// §7.5, §11.3).
    fn order_headings(&mut self) {
        if self.headings.len() < 2 {
            return;
        }
        let mut order = vec![usize::MAX; self.nodes.len()];
        let mut next = 0;
        let mut waiting = vec![Self::TOP];
        while let Some(node) = waiting.pop() {
            order[node] = next;
            next += 1;
            let kids = self.nodes[node].kids.iter().rev();
            waiting.extend(kids.filter_map(|kid| match kid {
                Kid::Node(node) => Some(*node),
                _ => None,
            }));
        }
        self.headings.sort_by_key(|heading| order[heading.node]);
    }

    /// For PDF/UA-2, gives ids to the elements that destinations and
    /// headings lead to, makes footnotes and their references name each
    /// other, and hands the formulas the content of their tokens. Returns
    /// the element of each destination and of the first content of each
    /// page.
    fn name(
        &mut self,
        page_of: &dyn Fn(&str) -> Option<usize>,
    ) -> (HashMap<usize, TagId>, HashMap<usize, TagId>) {
        let Some(mut named) = self.named.take() else {
            return Default::default();
        };
        // A node comes after the one it was made in, if not after the `Link`
        // that took it in.
        for node in 0..self.nodes.len() {
            let own = source_of(&self.nodes[node].kind).and_then(|s| NonZeroU64::new(s.0));
            let around = self.nodes[node].parent.and_then(|p| self.nodes[p].source);
            self.nodes[node].source = own.or(around);
        }
        for (node, tokens) in named.formulas.drain() {
            self.nodes[node].tokens = Some(tokens.content);
        }
        let mut headings = std::mem::take(&mut self.headings);
        for heading in &mut headings {
            heading.element = Some(self.identify(heading.node));
        }
        self.headings = headings;
        for &(footnote, reference) in &named.references {
            let Some(&note) = self.notes.get(&footnote) else {
                continue;
            };
            if self.nodes[note].shows {
                let (from, to) = (self.identify(reference), self.identify(note));
                self.nodes[reference].refs.push(to);
                self.nodes[note].refs.push(from);
            }
        }
        let pages: HashMap<usize, TagId> = named
            .first
            .iter()
            .map(|(&page, &node)| (page, self.identify(node)))
            .collect();
        let mut destinations = HashMap::new();
        for (i, destination) in named.destinations.iter().enumerate() {
            let arrived = named.arrived.get(&destination.location);
            let node = arrived.and_then(|&(boxed, glyph)| boxed.or(glyph));
            let element = node
                .and_then(|node| self.shown(node))
                .map(|node| self.identify(node))
                // One whose element shows none, nor any around it, leads to
                // the first content of its page.
                .or_else(|| first_from(&pages, page_of(&destination.name).unwrap_or(0)));
            destinations.extend(element.map(|element| (i, element)));
        }
        (destinations, pages)
    }

    /// The innermost node of the tree written that `node` is, or is in.
    fn shown(&self, node: usize) -> Option<usize> {
        let mut at = Some(node);
        while let Some(n) = at {
            let out = &self.nodes[n];
            // The document's own element has no node of its own.
            let written = match out.kind {
                Kind::Top => false,
                Kind::Input(tag) => tag.role != Role::Document,
                _ => true,
            };
            if written && out.shows {
                return Some(n);
            }
            at = out.parent;
        }
        None
    }

    /// The id of a node of the tree written.
    fn identify(&mut self, node: usize) -> TagId {
        self.nodes[node]
            .id
            .get_or_insert_with(|| TagId::from(format!("e{node}").into_bytes()))
            .clone()
    }
}

impl Tokens {
    fn new(root: &Element) -> Self {
        let mut tokens = Self::default();
        let count = root.tokens();
        tokens.content.resize_with(count, Vec::new);
        tokens.marks.resize(count, false);
        for Piece { token, drawn } in root.drawing_order() {
            if let Some((index, token)) = token {
                tokens.marks[index] = token.mark;
            }
            let source = match drawn.span.is_detached() {
                true => SourceRef::DETACHED,
                false => SourceRef(drawn.span.into_raw().get()),
            };
            let text = drawn.text.as_deref().map(plain);
            let waiting = tokens.waiting.entry(source).or_default();
            waiting.push((token.map(|(index, _)| index), text));
        }
        tokens
    }
}

/// `nodes` with the blocks that a paragraph holds, such as a figure
/// anchored in its text, after it, as PDF 2.0 has none in a `P`: its text
/// is read whole and then they are. A paragraph of nothing else, such as
/// an input's on a slide, is a `Div` around them.
fn lift(nodes: Vec<Node>) -> Vec<Node> {
    let is_block = |node: &Node| {
        matches!(node, Node::Group(group) if matches!(group.tag, TagKind::Div(_))
            || !allows(Some(&KTag::P.into()), &group.tag))
    };
    let mut out = Vec::with_capacity(nodes.len());
    for node in nodes {
        let Node::Group(mut group) = node else {
            out.push(node);
            continue;
        };
        group.children = lift(group.children);
        let mut blocks = Vec::new();
        if matches!(group.tag, TagKind::P(_)) && group.children.iter().any(is_block) {
            if group.children.iter().all(is_block) {
                let mut tag = TagKind::from(KTag::Div);
                tag.set_id(group.tag.id().cloned());
                tag.set_location(group.tag.location());
                group.tag = tag;
            } else {
                (blocks, group.children) = group.children.into_iter().partition(is_block);
            }
        }
        out.push(group.into());
        out.extend(blocks);
    }
    out
}

/// Notes the elements that stand where PDF 2.0 does not allow them (ISO/TS
/// 32005, which PDF/UA-2 asks to be followed), beside those [`check`]
/// finds: each at its source. A `Div` is looked through, as what it holds
/// stands in the element around it, too.
fn misnested(tree: &TagTree, misplaced: &mut Vec<SourceRef>) {
    fn note(tag: &TagKind, misplaced: &mut Vec<SourceRef>) {
        let source = tag
            .location()
            .map_or(SourceRef::DETACHED, |l| SourceRef(l.get()));
        if !misplaced.contains(&source) {
            misplaced.push(source);
        }
    }
    /// The elements in `nodes`, or `None` for content, with those in a
    /// `Div` in its place.
    fn flat<'t>(nodes: &'t [Node], out: &mut Vec<Option<&'t TagGroup>>) {
        for node in nodes {
            match node {
                Node::Group(group) if matches!(group.tag, TagKind::Div(_)) => {
                    flat(&group.children, out);
                }
                Node::Group(group) => out.push(Some(group)),
                Node::Leaf(_) => out.push(None),
            }
        }
    }
    fn walk(parent: Option<&TagKind>, nodes: &[Node], misplaced: &mut Vec<SourceRef>) {
        // What holds text alone holds no `Div` either.
        for node in nodes {
            if let Node::Group(group) = node
                && matches!(group.tag, TagKind::Div(_))
                && parent.is_some_and(is_inline)
            {
                note(&group.tag, misplaced);
            }
        }
        let mut kids = Vec::new();
        flat(nodes, &mut kids);
        let last = kids.len().saturating_sub(1);
        for (i, group) in kids.iter().enumerate() {
            let Some(group) = group else { continue };
            // A caption is the first or the last of its element, alone.
            let caption =
                |g: &Option<&TagGroup>| g.is_some_and(|g| matches!(g.tag, TagKind::Caption(_)));
            let misplaced_caption = caption(&kids[i])
                && ((i != 0 && i != last) || kids.iter().filter(|g| caption(g)).count() > 1);
            if misplaced_caption || !allows(parent, &group.tag) {
                note(&group.tag, misplaced);
            }
            // MathML has rules of its own, which `folio_math` keeps.
            if !matches!(group.tag, TagKind::MathML(_)) {
                walk(Some(&group.tag), &group.children, misplaced);
            }
        }
    }
    walk(None, &tree.children, misplaced);
}

/// Whether an element holds text and what stands in a line of it.
fn is_inline(tag: &TagKind) -> bool {
    matches!(
        tag,
        TagKind::P(_) | TagKind::Hn(_) | TagKind::Lbl(_) | TagKind::Reference(_)
    )
}

/// Whether ISO/TS 32005 allows a `child` in a `parent`, or without one in
/// the document, of the elements Folio writes. [`check`] knows the parts of
/// tables and lists.
fn allows(parent: Option<&TagKind>, child: &TagKind) -> bool {
    use TagKind as T;
    let Some(parent) = parent else {
        return !matches!(child, T::Caption(_) | T::Lbl(_) | T::Reference(_));
    };
    let block = matches!(
        child,
        T::Caption(_) | T::Hn(_) | T::P(_) | T::Section(_) | T::Title(_)
    );
    match parent {
        T::Section(_) => !matches!(child, T::Reference(_)),
        T::P(_) => !block,
        T::Hn(_) => {
            !matches!(child, T::L(_) | T::Table(_)) && (!block || matches!(child, T::Section(_)))
        }
        T::Lbl(_) => !block && !matches!(child, T::L(_) | T::Table(_) | T::Lbl(_)),
        T::Code(_) => {
            !block
                && !matches!(
                    child,
                    T::L(_) | T::Table(_) | T::Lbl(_) | T::Code(_) | T::Figure(_) | T::Formula(_)
                )
        }
        T::Reference(_) => {
            !block
                && !matches!(
                    child,
                    T::L(_) | T::Table(_) | T::Code(_) | T::Formula(_) | T::Reference(_)
                )
        }
        T::TH(_) | T::TD(_) | T::Caption(_) => !matches!(child, T::Caption(_) | T::Title(_)),
        T::LBody(_) => !matches!(child, T::Lbl(_) | T::Title(_)),
        T::Note(_) => !matches!(child, T::Hn(_) | T::Title(_)),
        T::Figure(_) => !matches!(child, T::Title(_)),
        T::Formula(_) => !matches!(child, T::Section(_) | T::Title(_)),
        T::Title(_) => !matches!(child, T::Hn(_) | T::Section(_) | T::Title(_)),
        T::Link(_) => !matches!(child, T::Link(_)),
        _ => true,
    }
}

/// The structure element of an element of MathML, with those it holds. Each
/// token takes the next of `content`, and has its characters as its actual
/// text: its glyphs are of a mathematical alphabet, or the parts of one
/// character. An element without content stays, as the place of an element
/// among its siblings says what it is.
fn math_group(element: &Element, content: &mut impl Iterator<Item = Vec<Identifier>>) -> TagGroup {
    let attributes: Vec<(String, String)> = element
        .attributes
        .iter()
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .collect();
    let tag = KTag::MathML(element.name.to_string())
        .with_attributes((!attributes.is_empty()).then_some(attributes));
    match &element.body {
        Body::Elements(children) => {
            let children = children
                .iter()
                .map(|child| math_group(child, content).into())
                .collect();
            TagGroup::with_children(tag, children)
        }
        Body::Token(token) => {
            let content = content.next().unwrap_or_default();
            TagGroup::with_children(
                tag.with_actual_text(Some(token.text.to_string())),
                content.into_iter().map(Node::Leaf).collect(),
            )
        }
    }
}

/// The MathML of a formula as a file associated with its element.
fn math_file(xml: String) -> EmbeddedFile {
    EmbeddedFile {
        path: "formula.mml".into(),
        mime_type: MimeType::new("application/mathml+xml"),
        description: Some("The formula in MathML".into()),
        association_kind: AssociationKind::Supplement,
        data: xml.into_bytes().into(),
        modification_date: None,
        compress: None,
        location: None,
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
    mut out: Out<'_>,
    around: Option<SourceRef>,
    nodes: &mut [Option<Out<'_>>],
    misplaced: &mut Vec<SourceRef>,
) -> Option<TagGroup> {
    let parent = (place(&out.kind), source_of(&out.kind).or(around));
    // A table that shows nothing is left out with its cells.
    if parent.0 == Place::Table && !out.shows {
        return None;
    }
    // Nodes nest as deep as content does, on threads with small stacks, so
    // what is made of each is left to a function that does not recurse, and
    // the loop is a plain one, which takes no frames of its own.
    let mut children = Vec::with_capacity(out.kids.len());
    for kid in std::mem::take(&mut out.kids) {
        children.extend(kid_node(kid, parent, nodes, misplaced));
    }
    tag_group(out, children)
}

/// The node `out` with what its kids gave, for [`group`].
#[inline(never)]
fn tag_group(out: Out<'_>, mut children: Vec<Node>) -> Option<TagGroup> {
    let cell = place(&out.kind) == Place::Cell;
    let math = match (out.kind, out.tokens) {
        (Kind::Input(tag), Some(tokens)) if out.shows => tag.math.as_ref().zip(Some(tokens)),
        _ => None,
    };
    let mut tag: TagKind = match out.kind {
        Kind::Top => KTag::Div.into(),
        Kind::Text => KTag::P.into(),
        Kind::ListBody => KTag::LBody.into(),
        Kind::ListLabel => KTag::Lbl.into(),
        Kind::Link => KTag::Link.into(),
        Kind::Reference => KTag::Reference.into(),
        Kind::Input(tag) => match tag.role {
            Role::Document | Role::Group => KTag::Div.into(),
            Role::Title => KTag::Title.into(),
            Role::Section | Role::Captioned => KTag::Section.into(),
            Role::Heading => {
                let level = NonZeroU16::new(out.sections.clamp(1, 6)).expect("at least one");
                let title = tag.text.as_ref().map(|t| t.to_string());
                KTag::Hn(level, title).into()
            }
            Role::Paragraph => KTag::P.into(),
            Role::List(kind) => KTag::L(match kind {
                ListKind::Bulleted => ListNumbering::Disc,
                ListKind::Numbered => ListNumbering::Decimal,
                ListKind::Terms => ListNumbering::Description,
            })
            .into(),
            Role::ListItem => KTag::LI.into(),
            Role::Label => KTag::Lbl.into(),
            Role::Caption => KTag::Caption.into(),
            Role::Note => KTag::Note
                .with_note_type(Some(if tag.foot && !tag.margin {
                    NoteType::Footnote
                } else {
                    NoteType::None
                }))
                .into(),
            Role::Code => KTag::Code.into(),
            // Readers read an alternate description in place of MathML.
            Role::Formula if math.is_some() => KTag::Formula(None).into(),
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
    if out.id.is_some() {
        tag.set_id(out.id);
    }
    if out.source.is_some() {
        tag.set_location(out.source);
    }
    let mut files = Vec::new();
    if let Some((math, tokens)) = math {
        children.insert(0, math_group(math, &mut tokens.into_iter()).into());
        files.push(math_file(math.to_xml()));
    }
    (cell || !children.is_empty()).then(|| {
        TagGroup::with_children(tag, children)
            .with_refs(out.refs)
            .with_files(files)
    })
}

/// The first content of `page`, or else of the first page after it with any,
/// or of the last before it.
fn first_from(pages: &HashMap<usize, TagId>, page: usize) -> Option<TagId> {
    let nearest = pages
        .keys()
        .min_by_key(|&&p| (p < page, p.abs_diff(page)))?;
    pages.get(nearest).cloned()
}

/// The outline: a bookmark for each heading, nested by level, and one for
/// each of `groups` before the headings on its pages, which it holds: a
/// heading is a level deeper for each group whose pages hold its page.
pub(crate) fn outline(
    headings: Vec<Heading>,
    groups: &[crate::BookmarkGroup],
    pages: &HashMap<usize, TagId>,
) -> Outline {
    // The groups, each before the first heading on or after its first
    // page, then the headings, each as deep as the groups that hold it.
    let mut groups: Vec<&crate::BookmarkGroup> =
        groups.iter().filter(|g| !g.pages.is_empty()).collect();
    groups.sort_by_key(|g| (g.pages.start, g.level));
    // The bookmark of a group: at the top of its first page.
    let bookmark = |group: &crate::BookmarkGroup| {
        let page = group.pages.start;
        Heading {
            level: group.level.max(1),
            text: group.title.clone(),
            page,
            top: 0.0,
            node: Tagger::TOP,
            element: first_from(pages, page),
        }
    };
    let mut marks: Vec<Heading> = Vec::with_capacity(headings.len() + groups.len());
    let mut waiting = groups.iter().peekable();
    for mut heading in headings {
        let page = heading.page;
        while let Some(group) = waiting.next_if(|g| g.pages.start <= page) {
            marks.push(bookmark(group));
        }
        let held = groups.iter().filter(|g| g.pages.contains(&page)).count();
        let held = u16::try_from(held).unwrap_or(u16::MAX);
        heading.level = heading.level.saturating_add(held);
        marks.push(heading);
    }
    for group in waiting {
        marks.push(bookmark(group));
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
    for heading in headings {
        let level = heading.level;
        while open.last().is_some_and(|(l, _)| *l >= level) {
            close(&mut open, &mut outline);
        }
        let destination =
            XyzDestination::new(heading.page, krilla::geom::Point::from_xy(0.0, heading.top))
                .with_element(heading.element);
        open.push((
            level,
            OutlineNode::new(heading.text.to_string(), destination),
        ));
    }
    while !open.is_empty() {
        close(&mut open, &mut outline);
    }
    outline
}
