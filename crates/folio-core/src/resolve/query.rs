//! Queries (SPEC §4.5, §6.4): what an element shows that the rest of the
//! document determines.
//!
//! - `#outline(heading)` and `#list-of(figure)` list the instances of an
//!   element that the variant shows, in document order, each with its
//!   marker (*2.1*, *Figure 3:*), its title (its caption, or else its
//!   text) and, after a comma, the page it starts on, which the
//!   page-number fixpoint sets (D-65-1: `2.1 Forces, 4`). They read the
//!   variant's own tree after Select, so they never list what the variant
//!   hides.
//! - `#total(question, "marks")` sums a numeric field over the instances
//!   of an element. In a numbering group it reads the group's common tree
//!   ([`crate::variants::common`]), so a cover page and its mark scheme
//!   show the same total; elsewhere, the variant's own tree. A missing or
//!   `none` field counts as 0, and a field of another type is a warning.
//!
//! The machinery is two walks that components' aggregates (#72) and
//! `folio query` (#74) can reuse: [`instances`] finds the instances of an
//! element in a tree, and [`sum`] totals a field over them.

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    BODY, Body, ElementKind, ElementSchema, Location, Name, QualifiedName, UNIVERSAL_FIELDS,
    Value as Plain,
};
use folio_math::NumberFormat;
use folio_syntax::Span;

use crate::diag::Diagnostic;
use crate::eval::{Element, NODE, Node, Value};
use crate::style::TextPlace;

/// What a query element resolved to.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Query {
    /// The query element instance.
    pub location: Location,
    /// Its result.
    pub result: QueryResult,
}

/// The result of a query.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum QueryResult {
    /// `#total`: the sum, as it is shown.
    Total(EcoString),
    /// `#outline` and `#list-of`: the entries, in document order.
    List(EcoVec<Entry>),
    /// `counter()`, `term()` or `field(..)` in the body of a `list-of`:
    /// what it shows of its entry's instance, as text and formulas
    /// (D-1328-1).
    Value(EcoVec<TitlePiece>),
}

/// An entry of an outline or figure list.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Entry {
    /// The instance it lists.
    pub target: Location,
    /// Its level: a heading's, and 1 for every other element.
    pub level: u32,
    /// Its marker as the document shows it, with the space after it
    /// (`2.1 `, `Figure 3: `), or `None` when it shows none.
    pub marker: Option<EcoString>,
    /// Its title: its caption, or else the text of its body, as text and
    /// the formulas that stand in it.
    pub title: EcoVec<TitlePiece>,
    /// The page it starts on, as the entry shows it (D-65-1), set by the
    /// page-number fixpoint like a page-number reference's
    /// ([`super::Resolution::set_pages`]); [`super::UNRESOLVED`] until a
    /// layout pass has measured it, and empty for a page without a number
    /// (`page-numbering: none`, D-881-1).
    pub page: EcoString,
}

/// A piece of an entry's title.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum TitlePiece {
    /// Text.
    Text(EcoString),
    /// A formula, which the entry lays out as the element it lists does.
    Formula {
        /// Its `math` element.
        math: Element,
        /// Its reading, as its alternate description and a bookmark give
        /// it (`E = m c^2`).
        reading: EcoString,
    },
}

impl Entry {
    /// The entry's text: its marker, its title, and its page after a
    /// separator (`2.1 Forces, 4`, D-65-1), with its formulas as their
    /// readings.
    pub fn text(&self) -> EcoString {
        eco_format!(
            "{}{}{}",
            self.marker.as_deref().unwrap_or(""),
            self.title_text(),
            self.page_text()
        )
    }

    /// The entry's page after its separator (`, 4`), or nothing for a page
    /// without a number.
    pub fn page_text(&self) -> EcoString {
        if self.page.is_empty() {
            return EcoString::new();
        }
        eco_format!(", {}", self.page)
    }

    /// What the entry costs where it is listed, in the bytes placed
    /// content counts ([`crate::eval::Content::placed_size`]).
    pub(super) fn placed_size(&self) -> u64 {
        let marker = self.marker.as_ref().map_or(0, EcoString::len);
        NODE + marker as u64 + placed_size(&self.title)
    }

    /// The title's text, with its formulas as their readings.
    pub fn title_text(&self) -> EcoString {
        pieces_text(&self.title)
    }
}

/// What pieces cost where they are shown, in the bytes placed content
/// counts ([`crate::eval::Content::placed_size`]).
pub(super) fn placed_size(pieces: &[TitlePiece]) -> u64 {
    let sizes = pieces.iter().map(|piece| match piece {
        TitlePiece::Text(text) => NODE + text.len() as u64,
        TitlePiece::Formula { math, reading } => math.placed_size() + reading.len() as u64,
    });
    sizes.sum()
}

/// The text of pieces, with their formulas as their readings.
pub fn pieces_text(pieces: &[TitlePiece]) -> EcoString {
    let mut out = EcoString::new();
    for piece in pieces {
        match piece {
            TitlePiece::Text(text) => out.push_str(text),
            TitlePiece::Formula { reading, .. } => out.push_str(reading),
        }
    }
    out
}

/// What a query asks for, as the walk found it.
#[derive(Debug, Clone)]
pub(super) struct Pending {
    pub location: Location,
    pub span: Span,
    /// The element it reads, by qualified name.
    pub target: EcoString,
    pub kind: Kind,
    /// Whether it stands in content that is only measured, so that it
    /// reports nothing.
    pub quiet: bool,
}

#[derive(Debug, Clone)]
pub(super) enum Kind {
    /// An outline or a figure list, whether its titles drop a final full
    /// stop (`title-stop`, D-65-2), and how the numbers of their formulas
    /// read.
    List {
        drop_stop: bool,
        number: NumberFormat,
    },
    /// What an element in the body of a `list-of` or a `collected` shows of
    /// an instance.
    Value {
        instance: Instance,
        show: ListValue,
        number: NumberFormat,
        lang: folio_text::Lang,
    },
    /// The word and full number of an entry of a collection (D-1335-1): the
    /// numbered elements it is of, outermost first.
    FullNumber {
        word: Option<EcoString>,
        links: EcoVec<crate::variants::collect::Link>,
    },
    /// A total of a field, shown with a decimal marker.
    Total { field: EcoString, marker: char },
    /// A component's aggregate (D-72-1), shown with a decimal marker.
    Aggregate {
        namespace: Name,
        name: Name,
        marker: char,
    },
}

/// The instance an element of an entry shows something of.
#[derive(Debug, Clone, Copy)]
pub(super) enum Instance {
    /// By its number in document order ([`crate::model::listed`]).
    Number(usize),
    /// By its location, for an entry of a collection.
    At(Location),
}

/// What `counter()`, `term()` and `field(..)` show in the body of a
/// `list-of` (D-1328-1).
#[derive(Debug, Clone)]
pub(super) enum ListValue {
    Counter,
    /// The element's word in the language of the text.
    Term(EcoString),
    /// A field, a number with the word that agrees with it where the body
    /// gives one (D-2257-1).
    Field(EcoString, Option<CountWords>),
}

/// The forms of a word that stands after a number, in the language of the
/// text: *mark* and *marks*, or *punkt*, *punkty* and *punktów*.
#[derive(Debug, Clone)]
pub(super) struct CountWords {
    pub one: EcoString,
    pub few: Option<EcoString>,
    pub many: EcoString,
}

impl CountWords {
    /// A number as an entry shows it, a no-break space and the form that
    /// agrees with it; `None` for a value that is no number. In Polish, 2 to
    /// 4 take `few`, and so do 22 to 24 but not 12 to 14.
    pub(super) fn count(
        &self,
        value: &Value,
        marker: char,
        lang: &folio_text::Lang,
    ) -> Option<EcoString> {
        // The number as it is shown, so that 0.1 added ten times is one.
        let whole = match value {
            Value::Int(n) => Some(n.unsigned_abs()),
            Value::Float(_) => {
                let text = show_value(value, '.', lang);
                text.trim_start_matches('-').parse().ok()
            }
            _ => return None,
        };
        let word = match whole {
            Some(1) => &self.one,
            Some(n)
                if lang.primary() == "pl"
                    && matches!(n % 10, 2..=4)
                    && !matches!(n % 100, 12..=14) =>
            {
                self.few.as_ref().unwrap_or(&self.many)
            }
            _ => &self.many,
        };
        let number = show_value(value, marker, lang);
        Some(eco_format!("{number}{}{word}", super::NBSP))
    }
}

/// Whether an element is the one a query names. A query stores the
/// element's qualified name, so a built-in `figure` never matches a
/// component's `plot.figure`.
fn is(element: &Element, target: &QualifiedName) -> bool {
    element.name == *target
}

/// The instances of an element in a tree, in document order, with the
/// instances inside them. `target` is the element's qualified name, as a
/// query stores it; a name that names no element finds none.
pub fn instances<'a>(root: &'a Element, target: &str) -> Vec<&'a Element> {
    fn walk<'a>(element: &'a Element, target: &QualifiedName, out: &mut Vec<&'a Element>) {
        if is(element, target) {
            out.push(element);
        }
        for (_, value) in element.fields.iter() {
            if let Value::Content(content) = value {
                for node in content.nodes() {
                    if let Node::Element(child) = node {
                        walk(child, target, out);
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    if let Some(target) = QualifiedName::new(target) {
        walk(root, &target, &mut out);
    }
    out
}

/// The longest a title made from a body's first block is shown, in
/// characters, before it is cut (D-572-1).
pub(super) const TITLE_LENGTH: usize = 80;

/// What a title reads beyond the text of its content.
pub(super) struct TitleReader<'a> {
    /// The text of an element that shows text of its own, such as a
    /// reference's, which Resolve gave it.
    pub shown: &'a dyn Fn(&Element) -> Option<EcoString>,
    /// How the numbers of formulas read: the list's language's decimal
    /// marker.
    pub number: NumberFormat,
    /// The quotation marks of the text at a place (D-1858-1).
    pub quotes: &'a dyn Fn(&TextPlace<'_>) -> folio_text::Quotes,
}

/// A title, and the images it leaves out because they have no `alt`
/// text.
pub(super) struct Title {
    /// The title, its white space collapsed and trimmed.
    pub pieces: Vec<TitlePiece>,
    /// The spans of the images without `alt` text in the content the
    /// title reads, which it shows nothing for.
    pub no_alt: Vec<Span>,
}

impl Title {
    /// The text of a placeholder that stands for the title.
    pub(super) fn of_text(text: &EcoString) -> Self {
        let pieces = match text.trim() {
            "" => Vec::new(),
            text => vec![TitlePiece::Text(text.into())],
        };
        Title {
            pieces,
            no_alt: Vec::new(),
        }
    }

    fn empty() -> Self {
        Title {
            pieces: Vec::new(),
            no_alt: Vec::new(),
        }
    }
}

/// The title of an entry (SPEC §4.5): its caption, or else its body, as
/// the document shows it. A reference shows its text, a formula itself
/// (with its reading as its text), code its text, a link its text or else
/// its address, an image its `alt`
/// text or nothing, and notes and floats are left out; every other
/// element gives what its fields of content show, with a space on either
/// side of a block. A body of several paragraphs or blocks gives its
/// first that shows something, cut at [`TITLE_LENGTH`] characters
/// (D-572-1); a caption, and a body of inline content such as a
/// heading's, give all of theirs.
pub(super) fn title(element: &Element, reader: &TitleReader<'_>) -> Title {
    let caption = match element.field("caption") {
        Some(Value::Content(content)) => Some(content),
        _ => None,
    };
    if let Some(content) = caption {
        let at = TextPlace::new(element.location, "caption");
        return read(content.nodes(), &at, reader);
    }
    let Some(Value::Content(body)) = element.field(BODY) else {
        return Title::empty();
    };
    let at = TextPlace::new(element.location, BODY);
    let nodes = body.nodes();
    let splits = |node: &Node| match node {
        Node::Parbreak(_) => true,
        Node::Element(child) => is_block(child),
        _ => false,
    };
    if !nodes.iter().any(splits) {
        return read(nodes, &at, reader);
    }
    // The body's paragraphs of inline content and its blocks, in order:
    // the first that shows something is the title.
    let mut start = 0;
    let mut segments = Vec::new();
    for (i, node) in nodes.iter().enumerate() {
        if splits(node) {
            if start < i {
                segments.push(&nodes[start..i]);
            }
            if matches!(node, Node::Element(_)) {
                segments.push(&nodes[i..=i]);
            }
            start = i + 1;
        }
    }
    if start < nodes.len() {
        segments.push(&nodes[start..]);
    }
    // The images without `alt` text of the blocks passed over as well, as
    // they show nothing because of it.
    let mut no_alt = Vec::new();
    for segment in segments {
        let title = read(segment, &at, reader);
        no_alt.extend(title.no_alt);
        if !title.pieces.is_empty() {
            return Title {
                pieces: cut(title.pieces, TITLE_LENGTH),
                no_alt,
            };
        }
    }
    Title {
        pieces: Vec::new(),
        no_alt,
    }
}

/// Whether an element is a block of the flow, which a title sets apart by
/// spaces: a block element, and a display formula or code block. Notes
/// and floats are not: a title leaves them out.
fn is_block(element: &Element) -> bool {
    element.kind == ElementKind::Block
        || ((builtin(element, "math") || builtin(element, "raw"))
            && matches!(element.field("block"), Some(Value::Bool(true))))
}

/// The pieces of a title as they are read, text runs merged.
#[derive(Default)]
struct Pieces {
    pieces: Vec<TitlePiece>,
    no_alt: Vec<Span>,
    marks: folio_text::QuoteReader,
}

impl Pieces {
    fn text(&mut self, text: &str) {
        let mark = self.marks.text(text);
        self.mark(mark);
        self.push(text);
    }

    /// Writes a quotation mark that waited for what follows it.
    fn mark(&mut self, mark: Option<char>) {
        if let Some(mark) = mark {
            self.push(mark.encode_utf8(&mut [0; 4]));
        }
    }

    fn push(&mut self, text: &str) {
        if let Some(TitlePiece::Text(last)) = self.pieces.last_mut() {
            last.push_str(text);
        } else if !text.is_empty() {
            self.pieces.push(TitlePiece::Text(text.into()));
        }
    }

    fn write(&mut self, nodes: &[Node], at: &TextPlace<'_>, reader: &TitleReader<'_>) {
        for node in crate::eval::read_nodes(nodes) {
            match node {
                Node::Text { text, .. } => self.text(text),
                Node::Space(_) | Node::Parbreak(_) | Node::Linebreak(_) => self.text(" "),
                Node::Quote { double, .. } => {
                    let mark = self.marks.quote((reader.quotes)(at), *double);
                    self.mark(mark);
                }
                Node::Element(child) => self.element(child, at, reader),
                Node::Slot(slot) => self.write(slot.body.nodes(), at, reader),
                Node::Rule(_) => {}
            }
        }
    }

    fn element(&mut self, child: &Element, at: &TextPlace<'_>, reader: &TitleReader<'_>) {
        if matches!(child.kind, ElementKind::Note | ElementKind::Float) {
            if child.kind == ElementKind::Note {
                let mark = self.marks.anchor();
                self.mark(mark);
            }
            return;
        }
        if let Some(text) = (reader.shown)(child) {
            self.text(&text);
            return;
        }
        // A formula, an image and code stand where they are, as the text
        // around them puts spaces, and a block apart from it; one that
        // Select replaced by a placeholder has lost what it stands for,
        // and shows its body as other elements do.
        let block = is_block(child);
        if block {
            self.text(" ");
        }
        let has_content = child
            .fields
            .iter()
            .any(|(_, value)| matches!(value, Value::Content(_)));
        if builtin(child, "math")
            && let Some(Value::Math(formula)) = child.field("tree")
        {
            // An empty formula shows nothing.
            let reading = collapse(&formula.reading(&reader.number));
            if !reading.is_empty() {
                let mark = self.marks.object();
                self.mark(mark);
                self.pieces.push(TitlePiece::Formula {
                    math: child.clone(),
                    reading,
                });
            }
        } else if let Some(number) = crate::eval::script_number(child) {
            // A number a script shows, in the list's format (D-575-2).
            self.text(&crate::locale::number_text(&number, &reader.number));
        } else if builtin(child, "raw")
            && let Some(Value::Str(text)) = child.field("text")
        {
            self.text(text);
        } else if let Some(address) = crate::eval::link_address(child) {
            // A link without text shows its address (SPEC §11.1).
            self.text(address);
        } else if (builtin(child, "image") || builtin(child, "icon")) && !has_content {
            let mark = self.marks.object();
            self.mark(mark);
            match child.field("alt") {
                Some(Value::Str(alt)) if !alt.trim().is_empty() => self.push(alt),
                _ => self.no_alt.push(child.span),
            }
        } else {
            // As `Content::plain_text` writes it: the text of every field
            // of content, each a text of its own.
            if crate::eval::is_object(child) {
                let mark = self.marks.object();
                self.mark(mark);
            }
            let mut first = true;
            for (name, value) in child.fields.iter() {
                if let Value::Content(inner) = value {
                    if !std::mem::take(&mut first) {
                        let mark = self.marks.end();
                        self.mark(mark);
                    }
                    self.write(inner.nodes(), &at.inside(child.location, name), reader);
                }
            }
        }
        if block {
            self.text(" ");
        }
    }
}

/// The text of a title that nodes show ([`read`]), with its formulas as
/// their readings: a reference's supplement (#495). Also gives the images
/// without `alt` text that it shows nothing for.
pub(super) fn plain_title(
    nodes: &[Node],
    at: &TextPlace<'_>,
    reader: &TitleReader<'_>,
) -> (EcoString, Vec<Span>) {
    let title = read(nodes, at, reader);
    (pieces_text(&title.pieces), title.no_alt)
}

/// The title that nodes show, with its white space collapsed and trimmed.
pub(super) fn read(nodes: &[Node], at: &TextPlace<'_>, reader: &TitleReader<'_>) -> Title {
    let mut pieces = Pieces::default();
    pieces.write(nodes, at, reader);
    let mark = pieces.marks.end();
    pieces.mark(mark);
    let mut out = pieces.pieces;
    for piece in &mut out {
        if let TitlePiece::Text(text) = piece {
            *text = collapse_runs(text);
        }
    }
    if let Some(TitlePiece::Text(first)) = out.first_mut() {
        *first = first.trim_start().into();
    }
    if let Some(TitlePiece::Text(last)) = out.last_mut() {
        *last = last.trim_end().into();
    }
    out.retain(|piece| !matches!(piece, TitlePiece::Text(text) if text.is_empty()));
    Title {
        pieces: out,
        no_alt: pieces.no_alt,
    }
}

/// Text with each run of ASCII white space as one space. A no-break
/// space, such as a reference's after its word, stays.
fn collapse_runs(text: &str) -> EcoString {
    let mut out = EcoString::new();
    let mut space = false;
    for c in text.chars() {
        if c.is_ascii_whitespace() {
            space = true;
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(c);
    }
    if space {
        out.push(' ');
    }
    out
}

/// Text with each run of ASCII white space as one space, trimmed.
fn collapse(text: &str) -> EcoString {
    collapse_runs(text).trim().into()
}

/// The length of a piece in characters: a formula's is its reading's.
fn length(piece: &TitlePiece) -> usize {
    match piece {
        TitlePiece::Text(text) => text.chars().count(),
        TitlePiece::Formula { reading, .. } => reading.chars().count(),
    }
}

/// A title cut to at most `max` characters before an ellipsis (D-572-1),
/// a formula counting as its reading: at the last space at or before the
/// cut, or at the cut where no space comes before it, without the
/// spaces, commas, semicolons and colons before it, and with `…` after
/// it. A cut never falls inside a formula: where the cut falls in one
/// with no space before it, the title stops before it, or shows it whole
/// when it starts the title. A title no longer than `max` is shown whole.
pub(super) fn cut(pieces: Vec<TitlePiece>, max: usize) -> Vec<TitlePiece> {
    if pieces.iter().map(length).sum::<usize>() <= max {
        return pieces;
    }
    let mut used = 0;
    let mut out: Vec<TitlePiece> = Vec::new();
    let last = pieces.len() - 1;
    for (i, piece) in pieces.into_iter().enumerate() {
        let n = length(&piece);
        if used + n <= max {
            used += n;
            out.push(piece);
            continue;
        }
        match piece {
            TitlePiece::Text(text) => {
                let (end, next) = text
                    .char_indices()
                    .nth(max - used)
                    .expect("the text is longer than what is left");
                let head = &text[..end];
                if next == ' ' {
                    out.push(TitlePiece::Text(head.into()));
                } else if let Some(at) = head.rfind(' ').filter(|&at| at > 0 || !out.is_empty()) {
                    out.push(TitlePiece::Text(head[..at].into()));
                } else if !back_to_space(&mut out) {
                    out.push(TitlePiece::Text(head.into()));
                }
            }
            formula @ TitlePiece::Formula { .. } => {
                if !back_to_space(&mut out) && out.is_empty() {
                    out.push(formula);
                    // A formula that is the whole title loses nothing.
                    if i == last {
                        return out;
                    }
                }
            }
        }
        break;
    }
    if let Some(TitlePiece::Text(last)) = out.last_mut() {
        *last = last.trim_end_matches([' ', ',', ';', ':']).into();
    }
    out.retain(|piece| !matches!(piece, TitlePiece::Text(text) if text.is_empty()));
    match out.last_mut() {
        Some(TitlePiece::Text(last)) => last.push('…'),
        _ => out.push(TitlePiece::Text("…".into())),
    }
    out
}

/// Cuts the pieces kept so far at their last space, leaving out what
/// comes after it; `false`, leaving them as they are, where they hold no
/// space past their start.
fn back_to_space(out: &mut Vec<TitlePiece>) -> bool {
    for i in (0..out.len()).rev() {
        if let TitlePiece::Text(text) = &out[i]
            && let Some(at) = text.rfind(' ').filter(|&at| at > 0 || i > 0)
        {
            let kept: EcoString = text[..at].into();
            out.truncate(i);
            out.push(TitlePiece::Text(kept));
            return true;
        }
    }
    false
}

/// Whether an element is the built-in one of a name.
fn builtin(element: &Element, name: &str) -> bool {
    element.name.namespace.is_none() && element.name.name.as_str() == name
}

/// A title without the single full stop that ends it, as `title-stop:
/// drop` shows it (D-65-2): an ellipsis keeps its stops, and a title
/// that ends in a formula has none to drop.
pub(super) fn drop_stop(mut title: Vec<TitlePiece>) -> Vec<TitlePiece> {
    if let Some(TitlePiece::Text(last)) = title.last_mut()
        && let Some(rest) = last.strip_suffix('.')
        && !rest.ends_with('.')
    {
        *last = rest.trim_end().into();
        if last.is_empty() {
            title.pop();
        }
    }
    title
}

/// The level of an entry: a heading's level, and 1 for every other
/// element.
pub(super) fn level(element: &Element) -> u32 {
    match element.field("level") {
        Some(Value::Int(n)) if element.name.namespace.is_none() => {
            u32::try_from(*n).unwrap_or(1).max(1)
        }
        _ => 1,
    }
}

/// The sum of a field over instances.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sum {
    /// Every value was an integer.
    Int(i64),
    /// Some value was a float.
    Float(f64),
}

/// Sums `field` over `instances`. A missing or `none` field counts as 0.
/// The second result is the first instance whose field holds a value
/// that is no number, which counts as 0 too.
pub fn sum<'a>(
    instances: impl IntoIterator<Item = &'a Element>,
    field: &str,
) -> (Sum, Option<&'a Element>) {
    let mut int: i64 = 0;
    let mut float: Option<f64> = None;
    let mut wrong = None;
    for element in instances {
        match element.field(field) {
            None | Some(Value::None) => {}
            Some(Value::Int(n)) => match float.as_mut() {
                Some(f) => *f += *n as f64,
                // A sum too large for an integer goes on as a float.
                None => match int.checked_add(*n) {
                    Some(sum) => int = sum,
                    None => float = Some(int as f64 + *n as f64),
                },
            },
            Some(Value::Float(x)) => {
                let f = float.get_or_insert(int as f64);
                *f += x.get();
            }
            Some(_) => {
                wrong.get_or_insert(element);
            }
        }
    }
    let sum = match float {
        Some(f) => Sum::Float(f),
        None => Sum::Int(int),
    };
    (sum, wrong)
}

/// A sum as a total shows it: an integer as it is; a float rounded to
/// nine decimal places, so that the binary sum of decimals such as 0.1 and
/// 0.2 shows as 0.3, without trailing zeros, with the decimal marker.
pub fn format(sum: Sum, marker: char) -> EcoString {
    match sum {
        Sum::Int(n) => eco_format!("{n}"),
        Sum::Float(f) => {
            let text = eco_format!("{f:.9}");
            let text = if text.contains('.') {
                text.trim_end_matches('0').trim_end_matches('.')
            } else {
                text.as_str()
            };
            let text = if text == "-0" { "0" } else { text };
            text.replace('.', marker.encode_utf8(&mut [0; 4])).into()
        }
    }
}

/// An aggregate's value as the text shows it: a number as a total shows
/// it, a string as it is; `None` for a value that has no text in every
/// language, such as a boolean or a list.
pub fn show(value: &Plain, marker: char) -> Option<EcoString> {
    Some(match value {
        Plain::Int(n) => format(Sum::Int(*n), marker),
        Plain::Number(x) => format(Sum::Float(x.get()), marker),
        Plain::Str(text) => text.clone(),
        _ => return None,
    })
}

/// Whether a value that is not content holds some, in an array or a
/// dictionary. An entry shows none of it, as Select leaves out what a
/// variant hides only in the fields that are content.
pub(super) fn holds_content(value: &Value) -> bool {
    match value {
        Value::Content(_) | Value::Args(_) => true,
        Value::Array(items) => items.iter().any(holds_content),
        Value::Dict(dict) => dict.iter().any(|(_, value)| holds_content(value)),
        Value::Call(_, args) => args.iter().any(holds_content),
        _ => false,
    }
}

/// Whether content holds a reference.
pub(super) fn holds_reference(content: &crate::eval::Content) -> bool {
    content.nodes().iter().any(|node| match node {
        Node::Element(element) => {
            builtin(element, "ref")
                || element.fields.iter().any(|(_, value)| match value {
                    Value::Content(content) => holds_reference(content),
                    _ => false,
                })
        }
        Node::Slot(slot) => holds_reference(&slot.body),
        _ => false,
    })
}

/// The warning for a field that holds content in an array or dictionary,
/// which an entry of a list does not show.
pub(super) fn content_in_value(query: Span, name: &QualifiedName, field: &str) -> Diagnostic {
    Diagnostic::warning(
        query,
        eco_format!(
            "`{field}` of a `{name}` holds content in an array or dictionary, so this shows \
             nothing"
        ),
    )
    .with_hint("list a field that is content, a string or a number")
}

/// The warning for a field given a word for its number that holds none.
pub(super) fn no_number(query: Span, name: &QualifiedName, field: &str) -> Diagnostic {
    Diagnostic::warning(
        query,
        eco_format!("`{field}` of a `{name}` is no number, so this shows it without a word"),
    )
    .with_hint("leave out `one`, `few` and `many`")
}

/// A field's value as an entry of a list shows it, but for content: a
/// number as a total shows it, a string as it is, a date in the long form
/// of the text's language, and any other value as a script shows it.
/// Nothing for `none`.
pub(super) fn show_value(value: &Value, marker: char, lang: &folio_text::Lang) -> EcoString {
    match value {
        Value::None => EcoString::new(),
        Value::Str(text) => text.clone(),
        Value::Int(n) => format(Sum::Int(*n), marker),
        Value::Float(x) => format(Sum::Float(x.get()), marker),
        Value::Date(date) => {
            crate::locale::date_form(*date, lang, "long").unwrap_or_else(|| value.repr())
        }
        _ => value.repr(),
    }
}

/// The warning for an image in the content an entry's title reads that
/// has no `alt` text, so the title shows nothing for it.
pub(super) fn image_without_alt(image: Span) -> Diagnostic {
    Diagnostic::warning(
        image,
        "this image has no `alt` text, so the outline or figure list entry that lists it shows nothing for it",
    )
    .with_hint("describe the image with `alt: \"…\"`")
}

/// The warning for an aggregate that gives no value the text can show.
pub(super) fn no_value(query: Span, name: &QualifiedName) -> Diagnostic {
    Diagnostic::warning(
        query,
        eco_format!("aggregate `{name}` gives no value that can be shown, so it shows ??"),
    )
    .with_hint("its component gives no number or string for this document")
}

/// The warning for a total in a numbering group whose common tree could
/// not be made, as a variant of the group cannot be styled: it counts only
/// what its own variant shows.
pub(super) fn group_unavailable(query: Span, group: &str) -> Diagnostic {
    Diagnostic::warning(
        query,
        eco_format!(
            "a variant of numbering group `{group}` could not be styled, so this total counts \
             only what this variant shows"
        ),
    )
    .with_hint("fix the errors of the group's other variants")
}

/// Whether instances of an element may have a field: one its schema
/// declares, a slot of its body, its body where it has one, or one every
/// element has.
pub(super) fn has_field(schema: &ElementSchema, field: &str) -> bool {
    schema.field(field).is_some()
        || schema.slot(field).is_some()
        || (field == BODY && !matches!(schema.body, Body::None))
        || UNIVERSAL_FIELDS.contains(&field)
}

/// The warning for a total of a field that its element does not have, so
/// that it is 0 (#606).
pub(super) fn unknown_field(
    query: Span,
    name: &QualifiedName,
    schema: &ElementSchema,
    field: &str,
) -> Diagnostic {
    let fields: Vec<&str> = schema.fields.iter().map(|f| f.name.as_str()).collect();
    no_field(query, name, &fields, field, "this total is 0")
}

/// The warning for a field that an element does not have, among `fields`,
/// and what comes of it.
pub(super) fn no_field(
    query: Span,
    name: &QualifiedName,
    fields: &[&str],
    field: &str,
    effect: &str,
) -> Diagnostic {
    let diagnostic = Diagnostic::warning(
        query,
        eco_format!("`{name}` has no field `{field}`, so {effect}"),
    );
    match folio_component::suggest(field, fields) {
        Some(close) => diagnostic.with_hint(eco_format!("did you mean `{close}`?")),
        None if fields.is_empty() => diagnostic,
        None => {
            let fields: Vec<String> = fields.iter().map(|f| format!("`{f}`")).collect();
            diagnostic.with_hint(eco_format!("its fields are {}", fields.join(", ")))
        }
    }
}

/// The warning for a total whose field holds a value that is no number at
/// an instance.
pub(super) fn not_a_number(query: Span, field: &str, element: &Element) -> Diagnostic {
    Diagnostic::warning(
        query,
        eco_format!(
            "`{field}` of a `{}` is not a number, so this total counts it as 0",
            element.name
        ),
    )
    .with_related(element.span, "this instance's value")
    .with_hint("a total adds up a field of integers or numbers, such as `marks: 3`")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eval::{Array, Content};

    /// An entry of a list shows no value that holds content, as Select
    /// does not reach what a variant hides there.
    #[test]
    fn content_in_a_value_is_found() {
        let content = Value::Content(Content::new());
        let array = |items: Vec<Value>| Value::Array(items.into_iter().collect::<Array>());
        assert!(holds_content(&array(vec![array(vec![content])])));
        assert!(!holds_content(&array(vec![Value::Int(1)])));
    }
}
