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
use folio_component::{BODY, ElementKind, Location, Name, QualifiedName, Value as Plain};
use folio_math::NumberFormat;
use folio_syntax::Span;

use crate::diag::Diagnostic;
use crate::eval::{Element, Node, Value};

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
    /// Its title: its caption, or else the text of its body.
    pub title: EcoString,
    /// The page it starts on, as the entry shows it (D-65-1), set by the
    /// page-number fixpoint like a page-number reference's
    /// ([`super::Resolution::set_pages`]); [`super::UNRESOLVED`] until a
    /// layout pass has measured it.
    pub page: EcoString,
}

impl Entry {
    /// The entry's text: its marker, its title, and its page after a
    /// separator (`2.1 Forces, 4`, D-65-1).
    pub fn text(&self) -> EcoString {
        eco_format!(
            "{}{}, {}",
            self.marker.as_deref().unwrap_or(""),
            self.title,
            self.page
        )
    }
}

/// What a query asks for, as the walk found it.
#[derive(Debug, Clone)]
pub(super) struct Pending {
    pub location: Location,
    pub span: Span,
    /// The element it reads, by qualified name.
    pub target: EcoString,
    pub kind: Kind,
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
    /// A total of a field, shown with a decimal marker.
    Total { field: EcoString, marker: char },
    /// A component's aggregate (D-72-1), shown with a decimal marker.
    Aggregate {
        namespace: Name,
        name: Name,
        marker: char,
    },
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
}

/// A title, and the images it leaves out because they have no `alt`
/// text.
pub(super) struct Title {
    /// The title, its white space collapsed and trimmed.
    pub text: EcoString,
    /// The spans of the images without `alt` text in the content the
    /// title reads, which it shows nothing for.
    pub no_alt: Vec<Span>,
}

/// The title of an entry (SPEC §4.5): its caption, or else its body, as
/// the document shows the text. A reference shows its text, a formula its
/// reading (as a PDF bookmark gives it), code its text, an image its
/// `alt` text or nothing, and notes and floats are left out; every other
/// element gives the text of its fields of content, with a space on
/// either side of a block. A body of several paragraphs or blocks gives
/// its first that shows text, cut at [`TITLE_LENGTH`] characters (D-572-1); a caption, and a
/// body of inline content such as a heading's, give all of their text.
pub(super) fn title(element: &Element, reader: &TitleReader<'_>) -> Title {
    let caption = match element.field("caption") {
        Some(Value::Content(content)) => Some(content),
        _ => None,
    };
    if let Some(content) = caption {
        return read(content.nodes(), reader);
    }
    let Some(Value::Content(body)) = element.field(BODY) else {
        return Title {
            text: EcoString::new(),
            no_alt: Vec::new(),
        };
    };
    let nodes = body.nodes();
    let splits = |node: &Node| match node {
        Node::Parbreak(_) => true,
        Node::Element(child) => is_block(child),
        _ => false,
    };
    if !nodes.iter().any(splits) {
        return read(nodes, reader);
    }
    // The body's paragraphs of inline content and its blocks, in order:
    // the first that shows text is the title.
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
        let title = read(segment, reader);
        no_alt.extend(title.no_alt);
        if !title.text.is_empty() {
            return Title {
                text: cut(title.text, TITLE_LENGTH),
                no_alt,
            };
        }
    }
    Title {
        text: EcoString::new(),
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

/// The title that nodes show, with its white space collapsed.
fn read(nodes: &[Node], reader: &TitleReader<'_>) -> Title {
    fn write(nodes: &[Node], reader: &TitleReader<'_>, out: &mut String, no_alt: &mut Vec<Span>) {
        for node in nodes {
            match node {
                Node::Text { text, .. } => out.push_str(text),
                Node::Space(_) | Node::Parbreak(_) | Node::Linebreak(_) => out.push(' '),
                Node::Quote { double, .. } => out.push(if *double { '"' } else { '\'' }),
                Node::Element(child) => {
                    if matches!(child.kind, ElementKind::Note | ElementKind::Float) {
                        continue;
                    }
                    if let Some(text) = (reader.shown)(child) {
                        out.push_str(&text);
                        continue;
                    }
                    // A formula, an image and code show what they stand
                    // for where they stand, as the text around them puts
                    // spaces; one that Select replaced by a placeholder
                    // has lost it, and shows its body as other elements do.
                    let block = is_block(child);
                    let inline = |out: &mut String, text: &str| {
                        if block {
                            out.push(' ');
                        }
                        out.push_str(text);
                        if block {
                            out.push(' ');
                        }
                    };
                    let has_content = child
                        .fields
                        .iter()
                        .any(|(_, value)| matches!(value, Value::Content(_)));
                    if builtin(child, "math") {
                        if let Some(Value::Math(formula)) = child.field("tree") {
                            inline(out, &formula.reading(&reader.number));
                            continue;
                        }
                    }
                    if builtin(child, "raw") {
                        if let Some(Value::Str(text)) = child.field("text") {
                            inline(out, text);
                            continue;
                        }
                    }
                    if builtin(child, "image") && !has_content {
                        match child.field("alt") {
                            Some(Value::Str(alt)) if !alt.trim().is_empty() => inline(out, alt),
                            _ => no_alt.push(child.span),
                        }
                        continue;
                    }
                    if block {
                        out.push(' ');
                    }
                    // As `Content::plain_text` writes it: the text of every
                    // field of content.
                    for (_, value) in child.fields.iter() {
                        if let Value::Content(inner) = value {
                            write(inner.nodes(), reader, out, no_alt);
                        }
                    }
                    if block {
                        out.push(' ');
                    }
                }
                Node::Slot(_) | Node::Rule(_) => {}
            }
        }
    }
    let mut out = String::new();
    let mut no_alt = Vec::new();
    write(nodes, reader, &mut out, &mut no_alt);
    Title {
        text: collapse(&out),
        no_alt,
    }
}

/// Text with each run of ASCII white space as one space, trimmed of all
/// white space. A no-break space inside it, such as a reference's after
/// its word, stays.
fn collapse(text: &str) -> EcoString {
    let text = text.trim();
    let mut out = EcoString::new();
    for word in text.split(|c: char| c.is_ascii_whitespace()) {
        if word.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// A title cut to at most `max` characters before an ellipsis (D-572-1):
/// at the last space at or before the cut, or at the cut where the text
/// before it holds no space, without the spaces, commas, semicolons and
/// colons before it, and with `…` after it. A title no longer than `max`
/// is shown whole.
pub(super) fn cut(title: EcoString, max: usize) -> EcoString {
    let Some((end, next)) = title.char_indices().nth(max) else {
        return title;
    };
    let head = &title[..end];
    let at = if next == ' ' {
        end
    } else {
        head.rfind(' ').filter(|&at| at > 0).unwrap_or(end)
    };
    let kept = head[..at].trim_end_matches([' ', ',', ';', ':']);
    eco_format!("{kept}…")
}

/// Whether an element is the built-in one of a name.
fn builtin(element: &Element, name: &str) -> bool {
    element.name.namespace.is_none() && element.name.name.as_str() == name
}

/// A title without the single full stop that ends it, as `title-stop:
/// drop` shows it (D-65-2): an ellipsis keeps its stops.
pub(super) fn drop_stop(title: EcoString) -> EcoString {
    match title.strip_suffix('.') {
        Some(rest) if !rest.ends_with('.') => rest.trim_end().into(),
        _ => title,
    }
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
