//! The accessible mirror of a build's pages (SPEC §12.4, #164): what a
//! screen reader reads of each page an editor shows, built from the same
//! semantic structure the PDF writer tags (§11.1), not from the pixels.
//!
//! Each page's mirror is a list of nodes in the order the page draws
//! them: headings with their level, paragraphs, list items, captions,
//! notes, code, table cells, figures with their alt text and formulas with
//! their reading. Each node has the text the page shows of it (a block
//! broken across pages has a node on each page, with what that page
//! shows) and where its element is written, so that an editor can tell a
//! screen reader which node the caret is in. Copies of content shown
//! elsewhere (a table's repeated header rows) are left out; text that no
//! node of the structure holds, such as a page's header and footer, is a
//! node of the role `text`.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use ecow::EcoString;
use folio_component::{Abs, Fragment, FragmentItem, Location, Point};
use folio_core::span_map::span;
use folio_pdf::{Role, Tag};

use crate::diag::Files;
use crate::{Failed, Name, Target, World};

/// What a node of a page's mirror is.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum MirrorRole {
    /// The document's title as shown.
    Title,
    /// A heading, with its level from 1.
    Heading(u8),
    /// A paragraph.
    Paragraph,
    /// The first paragraph of a list item (its marker included), with how
    /// deeply the list is nested, from 1.
    ListItem(u8),
    /// A caption.
    Caption,
    /// A note, such as a footnote.
    Note,
    /// A block of code.
    Code,
    /// A cell of a table's header rows.
    ColumnHeader,
    /// Any other cell of a table.
    Cell,
    /// An image or drawing, read by its alt text.
    Figure,
    /// A display formula, read by its reading.
    Formula,
    /// Text that no node of the structure holds, such as a page's header.
    Text,
}

impl MirrorRole {
    /// The role's name: `heading`, `paragraph`, `listitem` and so on.
    pub fn name(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Heading(_) => "heading",
            Self::Paragraph => "paragraph",
            Self::ListItem(_) => "listitem",
            Self::Caption => "caption",
            Self::Note => "note",
            Self::Code => "code",
            Self::ColumnHeader => "columnheader",
            Self::Cell => "cell",
            Self::Figure => "figure",
            Self::Formula => "formula",
            Self::Text => "text",
        }
    }

    /// A heading's level or a list item's depth.
    pub fn level(self) -> Option<u8> {
        match self {
            Self::Heading(level) | Self::ListItem(level) => Some(level),
            _ => None,
        }
    }
}

/// A node of a page's mirror.
#[derive(Debug, Clone, PartialEq)]
pub struct MirrorNode {
    /// What it is.
    pub role: MirrorRole,
    /// What a screen reader reads: the text the page shows of it, a
    /// figure's alt text or a formula's reading. Empty for a figure
    /// without alt text.
    pub text: String,
    /// Where its element is written: a file and its bytes, or `None`.
    pub place: Option<(EcoString, Range<usize>)>,
}

/// The accessible mirror of a build's pages.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mirror {
    /// Each page's nodes, in the order the page draws them.
    pub pages: Vec<Vec<MirrorNode>>,
}

/// What the structure says of an element instance.
#[derive(Debug, Copy, Clone)]
struct Info<'a> {
    role: Option<MirrorRole>,
    /// The alternate text of a figure or formula.
    alt: Option<&'a str>,
    /// Whether its descendants are read through it (a figure or a formula,
    /// read by its text).
    whole: bool,
}

/// The structure's nodes by location.
fn index<'a>(
    tag: &'a Tag,
    sections: u8,
    lists: u8,
    in_item: bool,
    out: &mut HashMap<Location, Info<'a>>,
) {
    let location = Location {
        source: tag.source,
        instance: tag.instance,
    };
    let (role, whole) = match tag.role {
        Role::Title => (Some(MirrorRole::Title), false),
        Role::Heading => (Some(MirrorRole::Heading(sections.clamp(1, 6))), false),
        Role::Paragraph if in_item => (Some(MirrorRole::ListItem(lists.max(1))), false),
        Role::Paragraph => (Some(MirrorRole::Paragraph), false),
        Role::Caption => (Some(MirrorRole::Caption), false),
        Role::Note => (Some(MirrorRole::Note), false),
        Role::Code => (Some(MirrorRole::Code), false),
        Role::TableHeader(_) => (Some(MirrorRole::ColumnHeader), false),
        Role::TableCell(_) => (Some(MirrorRole::Cell), false),
        Role::Figure => (Some(MirrorRole::Figure), true),
        Role::Formula => (Some(MirrorRole::Formula), true),
        _ => (None, false),
    };
    let info = Info {
        role,
        alt: tag.text.as_deref(),
        whole,
    };
    // A part's boxes carry their element's location (the title's, the
    // document's): a node that reads as something wins over one that
    // does not, else the first, outermost, keeps it.
    match out.get(&location) {
        Some(found) if found.role.is_some() || role.is_none() => {}
        _ => {
            out.insert(location, info);
        }
    }
    let sections = sections + u8::from(tag.role == Role::Section);
    let lists = lists + u8::from(matches!(tag.role, Role::List(_)));
    // Only an item's first paragraph reads as the item; the rest are
    // paragraphs of it.
    let mut first = tag.role == Role::ListItem;
    for child in &tag.children {
        let item = first && child.role == Role::Paragraph;
        if item {
            first = false;
        }
        index(child, sections, lists, item, out);
    }
}

/// The node being read, by its place in the page's list.
struct Reader<'a, 'w> {
    world: &'w World,
    info: &'a HashMap<Location, Info<'a>>,
    nodes: Vec<MirrorNode>,
    /// Which node each location's text goes to on this page.
    open: HashMap<Location, usize>,
    /// The baseline of the last run read into each node, to space lines.
    last: HashMap<usize, Abs>,
    /// The baseline of the first run read into each node.
    first: HashMap<usize, Abs>,
    /// The nodes whose text ends with a hyphen a line break inserted.
    broken: HashSet<usize>,
    /// The figures and formulas read.
    seen: HashSet<Location>,
    /// Whether an earlier page read the title.
    titled: bool,
}

impl Reader<'_, '_> {
    fn place(&self, location: Location) -> Option<(EcoString, Range<usize>)> {
        if location.source.is_detached() {
            return None;
        }
        let span = span(location.source);
        let id = span.id()?;
        let path = Files::path(self.world, id)?;
        let source = self.world.source(&path)?;
        let range = source.find(span)?.range();
        Some((path, range))
    }

    /// The node of `location` on this page, made the first time.
    fn node(&mut self, location: Location, role: MirrorRole) -> usize {
        if let Some(&at) = self.open.get(&location) {
            return at;
        }
        let place = self.place(location);
        self.nodes.push(MirrorNode {
            role,
            text: String::new(),
            place,
        });
        let at = self.nodes.len() - 1;
        self.open.insert(location, at);
        at
    }

    /// Adds text to a node: a space first where it starts a new line.
    /// `hyphenated` says that the text ends with a hyphen a line break
    /// inserted, which the next line's text takes away.
    fn add(&mut self, at: usize, text: &str, baseline: Option<Abs>, hyphenated: bool) {
        let broken = self.broken.remove(&at);
        let node = &mut self.nodes[at];
        let new_line = match (baseline, self.last.get(&at)) {
            (Some(b), Some(&last)) => (b - last).to_pt().abs() > 0.5,
            _ => false,
        };
        if !node.text.is_empty() && !node.text.ends_with(char::is_whitespace) {
            if new_line && broken && !text.starts_with(char::is_whitespace) {
                // The word goes on past the line's inserted hyphen.
                node.text.pop();
            } else if new_line && !text.starts_with(char::is_whitespace) {
                node.text.push(' ');
            }
        }
        node.text.push_str(text);
        if hyphenated && text.ends_with(['-', '\u{2010}']) {
            self.broken.insert(at);
        }
        if let Some(b) = baseline {
            self.last.insert(at, b);
            self.first.entry(at).or_insert(b);
        }
    }

    /// The page's nodes, with a label beside the next node read as that
    /// node's start: one line of text no node holds, or a lone cell (a
    /// template's badge), that ends level with the line the next node
    /// starts on, such as a question's number or a part's letter beside
    /// its first paragraph. Cells beside cells stay a table's.
    fn finish(self) -> Vec<MirrorNode> {
        /// How far apart two baselines of one line may be, for text of
        /// different sizes.
        const LEVEL: f64 = 3.0;
        let labels = |role: MirrorRole| matches!(role, MirrorRole::Text | MirrorRole::Cell);
        let takes = |role: MirrorRole| {
            !matches!(
                role,
                MirrorRole::Cell
                    | MirrorRole::ColumnHeader
                    | MirrorRole::Figure
                    | MirrorRole::Formula
            )
        };
        let roles: Vec<MirrorRole> = self.nodes.iter().map(|n| n.role).collect();
        let mut out: Vec<MirrorNode> = Vec::with_capacity(self.nodes.len());
        let mut label: Option<String> = None;
        for (i, mut node) in self.nodes.into_iter().enumerate() {
            if let Some(text) = label.take() {
                node.text = format!("{} {}", text.trim(), node.text.trim_start());
            }
            let one_line = self.first.get(&i) == self.last.get(&i);
            let level = match (self.last.get(&i), self.first.get(&(i + 1))) {
                (Some(&a), Some(&b)) => (a - b).to_pt().abs() <= LEVEL,
                _ => false,
            };
            let before =
                i == 0 || !matches!(roles[i - 1], MirrorRole::Cell | MirrorRole::ColumnHeader);
            if labels(node.role)
                && one_line
                && level
                && before
                && roles.get(i + 1).is_some_and(|&r| takes(r))
                && !node.text.trim().is_empty()
            {
                label = Some(node.text);
                continue;
            }
            out.push(node);
        }
        out
    }

    /// The innermost location on `stack` the structure reads as text.
    fn reading(&self, stack: &[Location]) -> Option<(Location, MirrorRole)> {
        stack.iter().rev().find_map(|&location| {
            let info = self.info.get(&location)?;
            let role = info.role?;
            // The title shares the document's location with whatever the
            // document holds directly, such as a template's text: it reads
            // as the title only first on its page, until another node has
            // text.
            if role == MirrorRole::Title {
                let first = match self.open.get(&location) {
                    Some(&i) => i + 1 == self.nodes.len(),
                    // Text no node holds, such as a header's, does not
                    // come before the title.
                    None => !self.titled && self.nodes.iter().all(|n| n.role == MirrorRole::Text),
                };
                if !first {
                    return None;
                }
            }
            Some((location, role))
        })
    }

    fn read(&mut self, fragment: &Fragment, origin: Point, stack: &mut Vec<Location>) {
        if fragment.artifact {
            return;
        }
        let location = fragment.location();
        if let Some(info) = self.info.get(&location).copied()
            && info.whole
        {
            // A formula or figure drawn as more than one box reads once.
            if !self.seen.insert(location) {
                return;
            }
            let role = info.role.unwrap_or(MirrorRole::Figure);
            let alt = info.alt.unwrap_or("").trim().to_owned();
            // An inline formula reads in its paragraph; a display or a
            // figure is a node of its own.
            match (role, self.reading(stack)) {
                (MirrorRole::Formula, Some((outer, outer_role)))
                    if !matches!(outer_role, MirrorRole::Figure | MirrorRole::Formula) =>
                {
                    let at = self.node(outer, outer_role);
                    // On the line of its first glyph, so that the text
                    // after it on that line follows without a space.
                    self.add(at, &alt, first_baseline(fragment, origin), false);
                }
                _ => {
                    let at = self.node(location, role);
                    if self.nodes[at].text.is_empty() {
                        self.nodes[at].text = alt;
                    }
                }
            }
            return;
        }
        let pushed = !location.source.is_detached();
        if pushed {
            stack.push(location);
        }
        for (pos, item) in fragment.items.iter() {
            let at = origin + *pos;
            match item {
                FragmentItem::Group(inner) => self.read(inner, at, stack),
                FragmentItem::Text(run) => {
                    if run.text.is_empty() {
                        continue;
                    }
                    let (location, role) = self
                        .reading(stack)
                        .unwrap_or((Location::DETACHED, MirrorRole::Text));
                    // Text no node holds: a node for each line of it.
                    let at_node = if location.source.is_detached() {
                        let previous = self.nodes.len().checked_sub(1).filter(|&i| {
                            self.nodes[i].role == MirrorRole::Text
                                && self
                                    .last
                                    .get(&i)
                                    .is_some_and(|&b| (b - at.y).to_pt().abs() <= 0.5)
                        });
                        previous.unwrap_or_else(|| {
                            self.nodes.push(MirrorNode {
                                role: MirrorRole::Text,
                                text: String::new(),
                                place: None,
                            });
                            self.nodes.len() - 1
                        })
                    } else {
                        self.node(location, role)
                    };
                    // A hyphen a line break inserts shows no text of its node.
                    let hyphenated = run.glyphs.last().is_some_and(|g| g.source.1.is_empty());
                    self.add(at_node, run.text.as_str(), Some(at.y), hyphenated);
                }
                _ => {}
            }
        }
        if pushed {
            stack.pop();
        }
    }
}

/// The baseline of the first glyph run of `fragment` at `origin`.
fn first_baseline(fragment: &Fragment, origin: Point) -> Option<Abs> {
    fragment.items.iter().find_map(|(pos, item)| match item {
        FragmentItem::Text(_) => Some((origin + *pos).y),
        FragmentItem::Group(inner) => first_baseline(inner, origin + *pos),
        _ => None,
    })
}

/// The mirror of `fragments`, the pages of a build of `world`, read
/// through the build's structure.
pub fn mirror(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    version: Option<&Name>,
    fragments: &[&Fragment],
) -> Result<Mirror, Failed> {
    crate::stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::versioned(
            db,
            world.project(),
            target,
            variant.cloned(),
            version.cloned(),
        );
        let input = crate::pipeline::pdf_input(db, build).as_ref();
        let mut info = HashMap::new();
        if let Some(input) = input {
            index(&input.structure, 0, 0, false, &mut info);
        }
        let mut titled = false;
        let pages = fragments
            .iter()
            .map(|fragment| {
                let mut reader = Reader {
                    world,
                    info: &info,
                    nodes: Vec::new(),
                    open: HashMap::new(),
                    last: HashMap::new(),
                    first: HashMap::new(),
                    broken: HashSet::new(),
                    seen: HashSet::new(),
                    titled,
                };
                reader.read(fragment, Point::zero(), &mut Vec::new());
                let mut nodes = reader.finish();
                for node in &mut nodes {
                    node.text = node.text.trim().to_owned();
                }
                nodes.retain(|n| !n.text.is_empty() || n.role == MirrorRole::Figure);
                titled |= nodes.iter().any(|n| n.role == MirrorRole::Title);
                nodes
            })
            .collect();
        Mirror { pages }
    })
}

impl Mirror {
    /// A page's nodes as JSON: `[{ role, level, text, place: { path,
    /// start, end } | null }]`, or `null` past the last page.
    pub fn page_json(&self, page: usize) -> serde_json::Value {
        let Some(nodes) = self.pages.get(page) else {
            return serde_json::Value::Null;
        };
        serde_json::Value::Array(
            nodes
                .iter()
                .map(|node| {
                    serde_json::json!({
                        "role": node.role.name(),
                        "level": node.role.level(),
                        "text": node.text,
                        "place": node.place.as_ref().map(|(path, range)| serde_json::json!({
                            "path": path.as_str(),
                            "start": range.start,
                            "end": range.end,
                        })),
                    })
                })
                .collect(),
        )
    }
}
