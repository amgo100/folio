//! Fields (SPEC §11.2): figure numbers are `SEQ` fields with Folio's
//! numbers as their cached results, written by [`super::numbering`]
//! (`seq_field`, which a display equation's number calls too), with
//! [`folio_ooxml::docx::fields::seq`]. Cross-references and contents are
//! bookmarks with `REF`, `PAGEREF` and `TOC` fields (#108), written here:
//!
//! - **Bookmarks**: each label the build shows, and not as content it
//!   replaces, names a bookmark at the first paragraph its element writes,
//!   as the leak check compares labels and bookmarks' names (letters,
//!   digits and underscores, at most 40, other characters `_`); a heading
//!   an outline lists without a label takes a hidden `_Toc` bookmark. A
//!   captioned figure's bookmark holds its caption's `SEQ` field, so that
//!   a `REF` to it shows the number; any other holds its first paragraph.
//! - **References**: a reference to a number is its text with the number
//!   a `REF` field: of the bookmark around a `SEQ` field (`REF fig_a \h`),
//!   or of a list item's paragraph (`REF q_ball \n \h`), where Word's
//!   field shows the number Folio shows; elsewhere the whole reference is
//!   a `HYPERLINK` field to the bookmark. A page reference's page number
//!   is a `PAGEREF` field. A reference whose target has no bookmark in the
//!   document stays text.
//! - **Contents**: `#outline` of headings is a `TOC` field over the
//!   headings' outline levels, and `#list-of` a `TOC \c` field over the
//!   `SEQ` sequence of its elements' counter, each entry a hyperlink to
//!   its target in Word's `TOC 1…9` or `Table of Figures` style, its page a
//!   `PAGEREF` field after `, ` (D-65-1, the field's `\p` switch). Another
//!   outline or list stays its paragraphs of text.
//!
//! Each field caches what Folio computed: the reference's text and the
//! page numbers of Folio's layout of the build, used only for measurement
//! (SPEC §2.3). The document asks Word to update them on opening
//! (`w:updateFields`, [`folio_ooxml::docx::fields`]).

use std::collections::{HashMap, HashSet};

use folio_component::Location;
use folio_core::resolve::{NBSP, QueryResult, Resolution, Target};
use folio_core::text::{CollectedParagraph, TextBlock};
use folio_ooxml::docx::fields::{self as field, Contents, Mark};
use folio_ooxml::docx::{BuiltinStyle, Inline, ParagraphFormat, Run, RunFormat};

use super::Cx;
use super::body::{Draft, Item};
use super::numbering::Start;

/// What starts the provisional instruction of a field to a bookmark,
/// before [`finish`] knows what the bookmark holds.
const PROVISIONAL: &str = "\u{1}bookmark:";

/// The longest bookmark name Word keeps.
const MAX_NAME: usize = 40;

/// What the bookmarks and the fields that name them keep track of.
#[derive(Debug, Default)]
pub(super) struct State {
    /// The bookmark's name of each target that has one.
    names: HashMap<Target, String>,
    /// The element instances that have bookmarks.
    wanted: HashSet<Location>,
    /// The instances whose number is their caption's: their bookmark is
    /// placed in the caption.
    captioned: HashSet<Location>,
    /// What each bookmark placed holds, by name.
    placed: HashMap<String, Placed>,
    /// The fields whose instructions wait for [`finish`].
    pending: Vec<Pending>,
    /// The bookmarks written so far.
    ids: u32,
}

/// What a bookmark holds.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Placed {
    /// A `SEQ` field; whether its result is the whole of Folio's number.
    Seq { whole: bool },
    /// The paragraph of a list item, whose label is this.
    Item { label: String },
    /// A paragraph.
    Paragraph,
}

/// A field to a bookmark, whose instruction waits for what the bookmark
/// holds.
#[derive(Debug, Clone)]
struct Pending {
    name: String,
    kind: Kind,
    /// Whether text of the reference stands before and after the field,
    /// which a link takes in as well.
    before: bool,
    after: bool,
}

#[derive(Debug, Clone)]
enum Kind {
    /// A number, as Folio shows it.
    Number(String),
    /// A page number.
    Page,
    /// A link.
    Link,
}

impl State {
    /// The bookmarks of a build: of its labels, and of the targets of its
    /// outlines and lists without one.
    pub(super) fn new(resolution: Option<&Resolution>) -> Self {
        let mut state = Self::default();
        let Some(resolution) = resolution else {
            return state;
        };
        let mut taken = HashSet::new();
        for labelled in resolution.labels.iter().filter(|l| !l.replaced) {
            let name = unique(bookmark_name(&labelled.label), &mut taken);
            state.names.insert(labelled.target, name);
            state.wanted.insert(labelled.target.location);
        }
        let mut toc = 0;
        for query in &resolution.queries {
            let QueryResult::List(entries) = &query.result else {
                continue;
            };
            for entry in entries {
                let target = Target::element(entry.target);
                if state.names.contains_key(&target) {
                    continue;
                }
                toc += 1;
                let name = unique(format!("_Toc{toc}"), &mut taken);
                state.names.insert(target, name);
                state.wanted.insert(entry.target);
            }
        }
        state.captioned = resolution
            .markers
            .iter()
            .filter(|m| m.part.is_some())
            .map(|m| m.location)
            .collect();
        state
    }

    /// Notes a field to a bookmark, and returns its provisional
    /// instruction.
    fn pending(&mut self, pending: Pending) -> String {
        self.pending.push(pending);
        format!("{PROVISIONAL}{}", self.pending.len() - 1)
    }
}

/// A label as a bookmark's name (SPEC §6.4): letters, digits and
/// underscores, each other character an underscore, at most 40, starting
/// with an underscore where the label does not start with a letter, which
/// a Word bookmark's name must.
fn bookmark_name(label: &str) -> String {
    let mut name: String = label
        .chars()
        .map(|c| match c.is_alphanumeric() {
            true => c,
            false => '_',
        })
        .collect();
    if !name.starts_with(char::is_alphabetic) {
        name.insert(0, '_');
    }
    name.chars().take(MAX_NAME).collect()
}

/// A name no bookmark of the document has, without regard to case, as
/// Word compares them: `name`, or it with a number after it.
fn unique(name: String, taken: &mut HashSet<String>) -> String {
    let mut candidate = name.clone();
    let mut n = 1;
    while !taken.insert(candidate.to_lowercase()) {
        n += 1;
        let suffix = format!("_{n}");
        let keep = MAX_NAME.saturating_sub(suffix.chars().count());
        candidate = name.chars().take(keep).collect::<String>() + &suffix;
    }
    candidate
}

/// The element instance a provenance id names.
fn location_of(cx: &Cx<'_>, provenance: folio_ooxml::provenance::ProvenanceId) -> Location {
    cx.provenance
        .get(provenance.0 as usize)
        .map_or(Location::DETACHED, |(_, location)| *location)
}

fn begin(instruction: String) -> Item {
    Item::Inline(Inline::Mark(Mark::FieldBegin {
        instruction,
        format: RunFormat::default(),
    }))
}

fn end() -> Item {
    Item::Inline(Inline::Mark(Mark::FieldEnd {
        format: RunFormat::default(),
    }))
}

/// Makes the references of a paragraph about to be written fields, and
/// places the bookmarks of the elements it is the first written paragraph
/// of.
pub(super) fn paragraph(
    cx: &mut Cx<'_>,
    paragraph: &CollectedParagraph,
    start: &Start,
    items: &mut Vec<Item>,
) {
    let Some(resolution) = folio_core::pipeline::resolution(cx.db, cx.build) else {
        return;
    };
    references(cx, resolution, items);
    bookmarks(cx, resolution, paragraph, start, items);
}

/// Each run of a reference's text, as the text stage set it, split into
/// the text around its number and the number, which a field shows.
fn references(cx: &mut Cx<'_>, resolution: &Resolution, items: &mut Vec<Item>) {
    let mut i = 0;
    while i < items.len() {
        let Item::Styled { run, .. } = &items[i] else {
            i += 1;
            continue;
        };
        let location = location_of(cx, run.provenance);
        let Some(reference) = resolution.reference(location) else {
            i += 1;
            continue;
        };
        // The label's name reaches no output where the target is
        // replaced (D-606-1).
        let name = reference
            .target
            .filter(|_| {
                !resolution
                    .label(&reference.label)
                    .is_some_and(|l| l.replaced)
            })
            .and_then(|target| cx.fields.names.get(&target).cloned());
        let Some(name) = name else {
            i += 1;
            continue;
        };
        let text = run.text.clone();
        let (kind, range) = match &reference.page {
            Some(word) if word.is_empty() => (Kind::Page, 0..text.len()),
            Some(word) => {
                let lead = format!("{word}{NBSP}");
                match text.starts_with(&lead) {
                    true => (Kind::Page, lead.len()..text.len()),
                    false => (Kind::Link, 0..text.len()),
                }
            }
            None => {
                let number = reference
                    .target
                    .and_then(|t| resolution.number(t))
                    .and_then(|n| n.number.clone());
                match number.and_then(|n| text.rfind(n.as_str()).map(|at| (n, at))) {
                    Some((number, at)) => (Kind::Number(number.to_string()), at..at + number.len()),
                    None => (Kind::Link, 0..text.len()),
                }
            }
        };
        if range.is_empty() {
            i += 1;
            continue;
        }
        let piece = |items: &[Item], part: &str| match &items[i] {
            Item::Styled {
                run,
                character,
                mask,
                otherwise,
                element,
            } => Item::Styled {
                run: Run {
                    text: part.to_owned(),
                    ..run.clone()
                },
                character: *character,
                mask: *mask,
                otherwise: *otherwise,
                element: element.clone(),
            },
            _ => unreachable!("a reference's run"),
        };
        let (before, after) = (&text[..range.start], &text[range.end..]);
        let instruction = cx.fields.pending(Pending {
            name,
            kind,
            before: !before.is_empty(),
            after: !after.is_empty(),
        });
        let mut replaced = Vec::new();
        if !before.is_empty() {
            replaced.push(piece(items, before));
        }
        replaced.push(begin(instruction));
        replaced.push(piece(items, &text[range.clone()]));
        replaced.push(end());
        if !after.is_empty() {
            replaced.push(piece(items, after));
        }
        let count = replaced.len();
        items.splice(i..=i, replaced);
        i += count;
    }
}

/// Places the bookmarks of the elements a paragraph is the first written
/// paragraph of; a captioned element's in its caption, around the field
/// of its number where it has one.
fn bookmarks(
    cx: &mut Cx<'_>,
    resolution: &Resolution,
    paragraph: &CollectedParagraph,
    start: &Start,
    items: &mut Vec<Item>,
) {
    let mut candidates: Vec<Location> = cx
        .enclosing
        .iter()
        .filter(|b| b.part.is_none())
        .map(|b| b.location)
        .collect();
    candidates.push(paragraph.location);
    let mut seen = HashSet::new();
    for location in candidates {
        if !seen.insert(location) || !cx.fields.wanted.contains(&location) {
            continue;
        }
        let target = Target::element(location);
        let Some(name) = cx.fields.names.get(&target).cloned() else {
            continue;
        };
        if cx.fields.placed.contains_key(&name) {
            continue;
        }
        let mut range = 0..items.len();
        let mut placed = Placed::Paragraph;
        if cx.fields.captioned.contains(&location) {
            let in_caption = cx
                .enclosing
                .iter()
                .any(|b| b.location == location && b.part.is_some());
            if !in_caption {
                continue;
            }
            let seq = items.iter().position(|item| {
                matches!(item, Item::Inline(Inline::Field(f)) if location_of(cx, f.provenance) == location)
            });
            if let Some(at) = seq {
                let Item::Inline(Inline::Field(seq)) = &items[at] else {
                    unreachable!("a field");
                };
                let number = resolution.number(target).and_then(|n| n.number.clone());
                placed = Placed::Seq {
                    whole: number.as_deref() == Some(seq.result.as_str()),
                };
                range = at..at + 1;
            }
        } else if start.numbered
            && let Some(marker) = resolution.marker(location).filter(|m| m.part.is_none())
        {
            placed = Placed::Item {
                label: marker
                    .text
                    .trim_matches(|c: char| c.is_whitespace() || c == NBSP)
                    .to_owned(),
            };
        }
        let id = cx.fields.ids;
        cx.fields.ids += 1;
        items.insert(
            range.end,
            Item::Inline(Inline::Mark(Mark::BookmarkEnd { id })),
        );
        items.insert(
            range.start,
            Item::Inline(Inline::Mark(Mark::BookmarkStart {
                id,
                name: name.clone(),
            })),
        );
        cx.fields.placed.insert(name, placed);
    }
}

/// Writes an outline of headings or a list of an element numbered by a
/// `SEQ` sequence as a `TOC` field, its entries the field's result;
/// `false` for any other block, and for an outline or list Word's field
/// would not collect as Folio does.
pub(super) fn contents(cx: &mut Cx<'_>, block: &TextBlock) -> bool {
    let builtin = |name: &str| {
        block.part.is_none()
            && block.element.namespace.is_none()
            && block.element.name.as_str() == name
    };
    let outline = builtin("outline");
    if !outline && !builtin("list-of") {
        return false;
    }
    let Some(resolution) = folio_core::pipeline::resolution(cx.db, cx.build) else {
        return false;
    };
    let Some(QueryResult::List(entries)) = resolution.query(block.location).map(|q| &q.result)
    else {
        return false;
    };
    if entries.is_empty() {
        return false;
    }
    let what = match outline {
        // Word's field collects the paragraphs of outline levels, which
        // only headings have.
        true => {
            if !entries.iter().all(|e| cx.headings.contains_key(&e.target)) {
                return false;
            }
            let deepest = entries.iter().map(|e| e.level).max().unwrap_or(1);
            Contents::Headings(deepest.clamp(1, 9) as u8)
        }
        // Word's field collects the paragraphs with the sequence's `SEQ`
        // fields: the captions.
        false => {
            let counters: HashSet<&str> = entries
                .iter()
                .filter_map(|e| resolution.number(Target::element(e.target)))
                .map(|n| n.counter.as_str())
                .collect();
            let numbered = entries
                .iter()
                .all(|e| cx.fields.captioned.contains(&e.target));
            match counters.iter().next() {
                Some(counter) if counters.len() == 1 && numbered => {
                    Contents::Sequence(super::numbering::identifier(counter))
                }
                _ => return false,
            }
        }
    };
    let provenance = cx.id(block.span, block.location);
    let last = entries.len() - 1;
    for (k, entry) in entries.iter().enumerate() {
        let style = match &what {
            Contents::Headings(_) => BuiltinStyle::Toc(entry.level.clamp(1, 9) as u8),
            Contents::Sequence(_) => BuiltinStyle::TableOfFigures,
        };
        let mut items = Vec::new();
        if k == 0 {
            items.push(begin(field::contents(&what, ", ")));
        }
        let text = format!(
            "{}{}, ",
            entry.marker.as_deref().unwrap_or(""),
            entry.title_text()
        );
        let run = |text: &str| Item::Inline(Inline::Run(Run::new(text, provenance)));
        match cx.fields.names.get(&Target::element(entry.target)).cloned() {
            Some(name) => {
                let link = cx.fields.pending(Pending {
                    name: name.clone(),
                    kind: Kind::Link,
                    before: false,
                    after: false,
                });
                let page = cx.fields.pending(Pending {
                    name,
                    kind: Kind::Page,
                    before: false,
                    after: false,
                });
                items.extend([
                    begin(link),
                    run(&text),
                    begin(page),
                    run(&entry.page),
                    end(),
                    end(),
                ]);
            }
            None => items.push(run(&format!("{text}{}", entry.page))),
        }
        if k == last {
            items.push(end());
        }
        cx.drafts.push(Draft {
            style: style.id(),
            format: ParagraphFormat::default(),
            items,
        });
    }
    true
}

/// Gives each field to a bookmark its instruction, by what the bookmark
/// holds: a field to a bookmark the document does not have is left out,
/// its result staying as text.
pub(super) fn finish(cx: &mut Cx<'_>) {
    let state = &cx.fields;
    if state.pending.is_empty() {
        return;
    }
    for draft in &mut cx.drafts {
        let mut i = 0;
        while i < draft.items.len() {
            let index = match &draft.items[i] {
                Item::Inline(Inline::Mark(Mark::FieldBegin { instruction, .. })) => instruction
                    .strip_prefix(PROVISIONAL)
                    .and_then(|n| n.parse::<usize>().ok()),
                _ => None,
            };
            let Some(pending) = index.and_then(|n| state.pending.get(n)) else {
                i += 1;
                continue;
            };
            let end = matching_end(&draft.items, i);
            let (instruction, widen) = match (state.placed.get(&pending.name), &pending.kind) {
                (None, _) => (None, false),
                (Some(_), Kind::Page) => (Some(field::page_reference(&pending.name)), false),
                (Some(_), Kind::Link) => (Some(field::link(&pending.name)), false),
                (Some(Placed::Seq { whole: true }), Kind::Number(_)) => {
                    (Some(field::reference(&pending.name, false)), false)
                }
                (Some(Placed::Item { label }), Kind::Number(number)) if label == number => {
                    (Some(field::reference(&pending.name, true)), false)
                }
                (Some(_), Kind::Number(_)) => (Some(field::link(&pending.name)), true),
            };
            match instruction {
                None => {
                    // The result alone, as text.
                    if let Some(end) = end {
                        draft.items.remove(end);
                    }
                    draft.items.remove(i);
                }
                Some(instruction) => {
                    if let Item::Inline(Inline::Mark(Mark::FieldBegin {
                        instruction: at, ..
                    })) = &mut draft.items[i]
                    {
                        *at = instruction;
                    }
                    // A link takes in the reference's text around its
                    // number.
                    if widen {
                        if let Some(end) = end
                            && pending.after
                            && end + 1 < draft.items.len()
                        {
                            draft.items.swap(end, end + 1);
                        }
                        if pending.before && i > 0 {
                            draft.items.swap(i - 1, i);
                            i -= 1;
                        }
                    }
                    i += 1;
                }
            }
        }
    }
}

/// The end of the field that begins at `begin`, past the fields inside it.
fn matching_end(items: &[Item], begin: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (at, item) in items.iter().enumerate().skip(begin) {
        match item {
            Item::Inline(Inline::Mark(Mark::FieldBegin { .. })) => depth += 1,
            Item::Inline(Inline::Mark(Mark::FieldEnd { .. })) => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_name_bookmarks_as_the_leak_check_compares_them() {
        assert_eq!(bookmark_name("fig:parts"), "fig_parts");
        assert_eq!(bookmark_name("eq.v-2"), "eq_v_2");
        assert_eq!(bookmark_name("2nd"), "_2nd");
        assert_eq!(bookmark_name(&"a".repeat(50)).len(), MAX_NAME);
    }

    #[test]
    fn names_are_unique_without_regard_to_case() {
        let mut taken = HashSet::new();
        assert_eq!(unique("fig_a".into(), &mut taken), "fig_a");
        assert_eq!(unique("Fig_A".into(), &mut taken), "Fig_A_2");
        assert_eq!(unique("fig_a".into(), &mut taken), "fig_a_3");
        let long = "b".repeat(MAX_NAME);
        assert_eq!(unique(long.clone(), &mut taken), long);
        let again = unique(long, &mut taken);
        assert_eq!(again.chars().count(), MAX_NAME);
        assert!(again.ends_with("_2"));
    }

    #[test]
    fn a_field_ends_past_the_fields_inside_it() {
        let items = vec![
            begin("HYPERLINK".into()),
            begin("PAGEREF".into()),
            end(),
            end(),
        ];
        assert_eq!(matching_end(&items, 0), Some(3));
        assert_eq!(matching_end(&items, 1), Some(2));
    }
}
