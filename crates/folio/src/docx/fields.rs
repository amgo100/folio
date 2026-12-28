//! Fields (SPEC §11.2): figure numbers are `SEQ` fields with Folio's
//! numbers as their cached results, written by [`super::numbering`]
//! (`seq_field`, which a display equation's number calls too), with
//! [`folio_ooxml::docx::fields::seq`]. Cross-references and contents are
//! bookmarks with `REF`, `PAGEREF` and `TOC` fields (#108), written here:
//!
//! - **Bookmarks**: each label the build shows, and not as content it
//!   replaces, names a bookmark at the first paragraph its element writes,
//!   as the leak check compares labels and bookmarks' names (letters,
//!   digits and underscores, at most 40, other characters `_`). Each
//!   element an outline or list names takes a hidden `_Toc` bookmark for
//!   that outline or list too, around its label's, which only its entry
//!   there names: Word deletes the bookmarks a `TOC` field's entries name
//!   when it makes the entries again, and a label's would leave its
//!   references without their target (#1735). A captioned figure's bookmark holds its caption's `SEQ` field, so that
//!   a `REF` to it shows the number, as a display equation's and its
//!   numbered lines' hold theirs; a line of a numbered equation array
//!   has its bookmark around its number in its row (#1040); any other
//!   holds its first paragraph.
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
//!   `PAGEREF` field after a tab to a right stop with dot leaders, as Word
//!   sets contents without a `\p` switch (D-1063-1), where
//!   Word's field would collect the entries Folio lists: every heading
//!   written at its level, every caption with its `SEQ` field, and no
//!   other paragraph or field the field would collect; otherwise the
//!   entries stay, as links, without the field. Another outline or list
//!   stays its paragraphs of text.
//!
//! Each field caches what Folio computed: the reference's text and the
//! page numbers of Folio's layout of the build, used only for measurement
//! (SPEC §2.3). Only `TOC` fields are flagged for Word to update on
//! opening (`w:dirty`); Word refreshes page references itself when it
//! paginates, and the numbers of `REF` and `SEQ` fields are Folio's
//! (#1103, [`folio_ooxml::docx::fields`]).

use std::collections::{HashMap, HashSet};

use folio_component::Location;
use folio_core::resolve::{NBSP, PageRef, QueryResult, Resolution, Target, TitlePiece};
use folio_core::text::{CollectedParagraph, TextBlock};
use folio_ooxml::docx::fields::{self as field, Contents, Mark};
use folio_ooxml::docx::{BuiltinStyle, Inline, ParagraphFormat, Run, RunFormat};

use super::Cx;
use super::body::{Draft, Item};
use super::numbering::Start;
use crate::leaks::bookmark_name;

/// What starts the provisional instruction of a field to a bookmark,
/// before [`finish`] knows what the bookmark holds.
const PROVISIONAL: &str = "\u{1}bookmark:";

/// What starts the provisional instruction of a `TOC` field, before
/// [`finish`] knows whether Word would collect its entries as Folio lists
/// them.
const CONTENTS: &str = "\u{1}contents:";

/// What the bookmarks and the fields that name them keep track of.
#[derive(Debug, Default)]
pub(super) struct State {
    /// The bookmark's name of each target that has one.
    names: HashMap<Target, String>,
    /// The hidden bookmarks of each element that outlines and lists name:
    /// one for each outline or list, by its location, which only its
    /// entry names.
    listed: HashMap<Location, Vec<(Location, String)>>,
    /// The element instances that have bookmarks.
    wanted: HashSet<Location>,
    /// The instances whose number is their caption's: their bookmark is
    /// placed in the caption.
    captioned: HashSet<Location>,
    /// What each bookmark placed holds, by name.
    placed: HashMap<String, Placed>,
    /// The fields whose instructions wait for [`finish`].
    pending: Vec<Pending>,
    /// The `TOC` fields whose instructions wait for [`finish`]: what they
    /// collect, and the target, bookmark and level of each entry.
    contents: Vec<(Contents, Vec<Listed>, std::ops::Range<usize>)>,
    /// The drafts of the entries of the `TOC` fields kept, which Word
    /// writes again: no float is anchored there.
    entries: HashSet<usize>,
    /// The outline level (from 1) of each element whose paragraphs Word
    /// gives one, which a `TOC \o` field collects.
    outlined: HashMap<Location, u8>,
    /// The elements whose numbers are `SEQ` fields, by the fields'
    /// identifier, which a `TOC \c` field collects.
    sequences: HashMap<String, HashSet<Location>>,
    /// The bookmarks written so far.
    ids: u32,
}

/// An entry of an outline or list.
#[derive(Debug, Clone)]
struct Listed {
    target: Location,
    name: Option<String>,
    level: u32,
}

/// The id of the first bookmark: above those Word gives the bookmarks of
/// a template's headers and footers, which it numbers from 0, so that the
/// document's ids stay unique.
const FIRST_ID: u32 = 1 << 20;

/// What a bookmark holds, and the outline level of its paragraph.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Placed {
    kind: Holds,
    /// The outline level (from 1) Word gives the paragraph of a heading's
    /// bookmark, which a `TOC \o` field collects it by.
    level: Option<u8>,
    /// Whether its paragraph is in a text box or a note, where a `TOC`
    /// field collects nothing.
    boxed: bool,
}

/// What a bookmark holds.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Holds {
    /// A `SEQ` field, and its result: the number a `REF` to it shows.
    Seq { result: String },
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
    /// How many of the reference's runs stand before and after the
    /// field, which a link takes in as well.
    before: usize,
    after: usize,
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
    /// outlines and lists, one for each outline or list.
    pub(super) fn new(resolution: Option<&Resolution>) -> Self {
        let mut state = Self {
            ids: FIRST_ID,
            ..Self::default()
        };
        let Some(resolution) = resolution else {
            return state;
        };
        let mut taken = HashSet::new();
        let mut refs = 0;
        for labelled in resolution.labels.iter().filter(|l| !l.replaced) {
            let name = unique(bookmark_name(&labelled.label), &mut taken, &mut refs);
            state.names.insert(labelled.target, name);
            state.wanted.insert(labelled.target.location);
        }
        let mut toc = 0;
        for query in &resolution.queries {
            let QueryResult::List(entries) = &query.result else {
                continue;
            };
            for entry in entries {
                toc += 1;
                let name = unique(format!("_Toc{toc}"), &mut taken, &mut refs);
                let listed = state.listed.entry(entry.target).or_default();
                listed.push((query.location, name));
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

    /// The bookmark of `target` that the entry of the outline or list at
    /// `list` names.
    fn entry(&self, list: Location, target: Location) -> Option<&String> {
        let listed = self.listed.get(&target)?;
        listed.iter().find(|(l, _)| *l == list).map(|(_, n)| n)
    }

    /// Notes a field to a bookmark, and returns its provisional
    /// instruction.
    fn pending(&mut self, pending: Pending) -> String {
        self.pending.push(pending);
        format!("{PROVISIONAL}{}", self.pending.len() - 1)
    }
}

/// A name no bookmark of the document has, without regard to case, as
/// Word compares them: `name`, or else a hidden `_Ref` name numbered by
/// `refs`, which no label's name can be mistaken for by the leak check
/// as a name with a number after it could.
fn unique(name: String, taken: &mut HashSet<String>, refs: &mut u32) -> String {
    let mut candidate = name;
    while !taken.insert(candidate.to_lowercase()) {
        *refs += 1;
        candidate = format!("_Ref{refs}");
    }
    candidate
}

/// Where `number` stands in `text` as a whole number, not part of a
/// longer one or of a word: the last such place.
fn find_number(text: &str, number: &str) -> Option<usize> {
    text.rmatch_indices(number).map(|(at, _)| at).find(|&at| {
        let before = text[..at].chars().next_back();
        let after = text[at + number.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    })
}

/// The drafts of the entries of the `TOC` fields kept, which Word
/// writes again when it updates them: no float is anchored there.
pub(super) fn entries(cx: &Cx<'_>) -> HashSet<usize> {
    cx.fields.entries.clone()
}

/// Whether the inline element at `at` is `of` or inside it.
fn within(cx: &Cx<'_>, mut at: Location, of: Location) -> bool {
    for _ in 0..256 {
        if at == of {
            return true;
        }
        match cx.inline.get(&at).and_then(|node| node.parent) {
            Some(parent) => at = parent,
            None => return false,
        }
    }
    false
}

/// The element instance a provenance id names.
pub(super) fn location_of(
    cx: &Cx<'_>,
    provenance: folio_ooxml::provenance::ProvenanceId,
) -> Location {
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
    for item in items.iter() {
        if let Item::Inline(Inline::Field(field)) = item {
            let location = location_of(cx, field.provenance);
            note_sequence(cx, resolution, Target::element(location));
        }
    }
}

/// Puts the `number` after the word `term` in the text of `items` in a
/// field. `false` where no run holds them.
pub(super) fn number(items: &mut Vec<Item>, term: &str, number: &str, instruction: String) -> bool {
    let found = items.iter().enumerate().find_map(|(i, item)| {
        let Item::Styled { run, .. } = item else {
            return None;
        };
        let after_term = |at: &usize| {
            let (before, after) = (&run.text[..*at], &run.text[at + number.len()..]);
            before.trim_end().ends_with(term) && !after.starts_with(char::is_alphanumeric)
        };
        let mut places = run.text.match_indices(number).map(|(at, _)| at);
        Some((i, places.find(after_term)?))
    });
    let Some((i, at)) = found else {
        return false;
    };
    let item = items.remove(i);
    let piece = |range: std::ops::Range<usize>| {
        let mut piece = item.clone();
        if let Item::Styled { run, .. } = &mut piece {
            run.text = run.text[range].to_owned();
        }
        piece
    };
    let end = at + number.len();
    let Item::Styled { run, .. } = &item else {
        return false;
    };
    let mut pieces = Vec::new();
    if at > 0 {
        pieces.push(piece(0..at));
    }
    pieces.extend([begin(instruction), piece(at..end), self::end()]);
    if end < run.text.len() {
        pieces.push(piece(end..run.text.len()));
    }
    items.splice(i..i, pieces);
    true
}

/// Notes the outline level (from 0) Word gives a paragraph whose style
/// the block at `location` gives, as the body's styles set it.
pub(super) fn note_outline(cx: &mut Cx<'_>, location: Location, level: Option<u8>) {
    if let Some(level) = level.filter(|l| *l < 9) {
        cx.fields.outlined.entry(location).or_insert(level + 1);
    }
}

/// Notes the element whose number a `SEQ` field shows, by the field's
/// identifier.
fn note_sequence(cx: &mut Cx<'_>, resolution: &Resolution, target: Target) {
    if let Some(number) = resolution.number(target) {
        cx.fields
            .sequences
            .entry(super::numbering::identifier(&number.counter))
            .or_default()
            .insert(target.location);
    }
}

/// The runs of each reference's text, as the text stage set it, made a
/// field: the run that holds its number split into the text around the
/// number and the number, which the field shows; or, where none holds it
/// whole, all of them a link.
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
        // The runs of the reference's text, those of elements inside it
        // (its supplement's) included.
        let mut j = i + 1;
        while matches!(&items.get(j), Some(Item::Styled { run, .. }) if within(cx, location_of(cx, run.provenance), location))
        {
            j += 1;
        }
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
            i = j;
            continue;
        };
        let texts: Vec<&str> = items[i..j]
            .iter()
            .map(|item| match item {
                Item::Styled { run, .. } => run.text.as_str(),
                _ => "",
            })
            .collect();
        let text: String = texts.concat();
        // Word would give another number (D-881-1).
        let unnumbered = reference.page.is_some()
            && reference
                .target
                .and_then(|t| resolution.pages.page(t.location))
                .is_some_and(|page| numbered_apart(cx, page));
        let (kind, range) = match &reference.page {
            Some(_) if unnumbered => (Kind::Link, 0..text.len()),
            Some(word) if word.is_empty() => (Kind::Page, 0..text.len()),
            Some(word) => {
                let lead = format!("{word}{NBSP}");
                match text.starts_with(&lead) {
                    true => (Kind::Page, lead.len()..text.len()),
                    false => (Kind::Link, 0..text.len()),
                }
            }
            None => {
                // The number as its pattern writes it (`(2)`), else its
                // value without the pattern's marks around it (`2`), as
                // a reference may show it.
                let number = reference
                    .target
                    .and_then(|t| resolution.number(t))
                    .and_then(|n| n.number.clone())
                    .unwrap_or_default();
                let bare = number.trim_matches(|c: char| !c.is_alphanumeric());
                let found = [number.as_str(), bare]
                    .into_iter()
                    .filter(|n| !n.is_empty())
                    .find_map(|n| find_number(&text, n).map(|at| (n.to_owned(), at)));
                match found {
                    Some((number, at)) => {
                        let end = at + number.len();
                        (Kind::Number(number), at..end)
                    }
                    None => (Kind::Link, 0..text.len()),
                }
            }
        };
        if text.is_empty() {
            i = j;
            continue;
        }
        // The run that holds the range whole, and where it starts.
        let mut offset = 0;
        let holder = texts.iter().enumerate().find_map(|(k, t)| {
            let at = offset;
            offset += t.len();
            (at <= range.start && range.end <= at + t.len() && !range.is_empty()).then_some((k, at))
        });
        let (kind, holder) = match holder {
            Some(found) => (kind, Some(found)),
            None => (Kind::Link, None),
        };
        let mut replaced: Vec<Item> = Vec::new();
        let (before, after);
        match holder {
            Some((k, at)) => {
                let piece = |part: &str| match &items[i + k] {
                    Item::Styled {
                        run,
                        math,
                        character,
                        mask,
                        otherwise,
                        element,
                    } => Item::Styled {
                        run: Run {
                            text: part.to_owned(),
                            ..run.clone()
                        },
                        math: math.clone(),
                        character: *character,
                        mask: *mask,
                        otherwise: *otherwise,
                        element: element.clone(),
                    },
                    _ => unreachable!("a reference's run"),
                };
                let own = texts[k];
                let (from, to) = (range.start - at, range.end - at);
                let (head, middle, tail) = (&own[..from], &own[from..to], &own[to..]);
                before = k + usize::from(!head.is_empty());
                after = (texts.len() - 1 - k) + usize::from(!tail.is_empty());
                let instruction = cx.fields.pending(Pending {
                    name,
                    kind,
                    before,
                    after,
                });
                replaced.extend(items[i..i + k].iter().cloned());
                if !head.is_empty() {
                    replaced.push(piece(head));
                }
                replaced.push(begin(instruction));
                replaced.push(piece(middle));
                replaced.push(end());
                if !tail.is_empty() {
                    replaced.push(piece(tail));
                }
                replaced.extend(items[i + k + 1..j].iter().cloned());
            }
            None => {
                before = 0;
                after = 0;
                let instruction = cx.fields.pending(Pending {
                    name,
                    kind,
                    before,
                    after,
                });
                replaced.push(begin(instruction));
                replaced.extend(items[i..j].iter().cloned());
                replaced.push(end());
            }
        }
        let count = replaced.len();
        items.splice(i..j, replaced);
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
    // The element whose number is the paragraph's label: the innermost
    // with a marker of its own.
    let numbered = start
        .numbered
        .then(|| {
            candidates
                .iter()
                .rev()
                .copied()
                .find(|l| resolution.marker(*l).is_some_and(|m| m.part.is_none()))
        })
        .flatten();
    let mut seen = HashSet::new();
    for location in candidates {
        if !seen.insert(location) || !cx.fields.wanted.contains(&location) {
            continue;
        }
        // A display equation's is placed with it ([`display`]).
        if cx.formulas.display(location).is_some() {
            continue;
        }
        // Its label's, and around it those the entries of outlines and
        // lists name, as Word sets its own.
        let own = cx.fields.names.get(&Target::element(location));
        let listed = cx.fields.listed.get(&location).into_iter().flatten();
        let names: Vec<String> = own
            .into_iter()
            .chain(listed.map(|(_, name)| name))
            .filter(|name| !cx.fields.placed.contains_key(*name))
            .cloned()
            .collect();
        if names.is_empty() {
            continue;
        }
        let mut range = 0..items.len();
        let mut placed = Holds::Paragraph;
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
                let (number, result) = number_fields(items, at);
                placed = Holds::Seq { result };
                range = number;
            }
        } else if numbered == Some(location)
            && let Some(marker) = resolution.marker(location).filter(|m| m.part.is_none())
        {
            placed = Holds::Item {
                label: marker
                    .text
                    .trim_matches(|c: char| c.is_whitespace() || c == NBSP)
                    .to_owned(),
            };
        }
        let level = cx.fields.outlined.get(&location).copied();
        let boxed = cx.render.floats.open > 0 || cx.note_style;
        for name in names {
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
            range.end += 2;
            cx.fields.placed.insert(
                name,
                Placed {
                    kind: placed.clone(),
                    level,
                    boxed,
                },
            );
        }
    }
}

/// The items of a figure's or an equation's number, whose first field is at
/// `at`, and what they show together: its `SEQ` field, or its chapter's
/// number, the text between them and the `SEQ` field.
fn number_fields(items: &[Item], at: usize) -> (std::ops::Range<usize>, String) {
    let chapter =
        matches!(&items[at], Item::Inline(Inline::Field(f)) if super::numbering::is_chapter(f));
    let range = at..at + if chapter { 3 } else { 1 };
    let result = items[range.clone()]
        .iter()
        .map(|item| match item {
            Item::Inline(Inline::Field(field)) => field.result.as_str(),
            Item::Inline(Inline::Run(run)) => run.text.as_str(),
            _ => "",
        })
        .collect();
    (range, result)
}

/// Places the bookmarks of a display equation and its lines in the
/// paragraphs `drafts` that hold its lines, in order: a line's, and the
/// equation's in its first, around its number's `SEQ` field where it has
/// one; and where its lines are one numbered equation array, each line's
/// around its number in its row.
pub(super) fn display(cx: &mut Cx<'_>, location: Location, drafts: std::ops::Range<usize>) {
    if let Some(resolution) = folio_core::pipeline::resolution(cx.db, cx.build) {
        let numbered = cx.drafts[drafts.clone()].iter().any(|d| {
            d.items.iter().any(|item| {
                matches!(item, Item::Inline(Inline::Field(f)) if location_of(cx, f.provenance) == location)
            })
        });
        if numbered {
            note_sequence(cx, resolution, Target::element(location));
        }
    }
    // Lines numbered in one equation array (#1025): each line's bookmark
    // around its number in its row, a link's target, as the number is
    // text there (#1040).
    if let [draft] = drafts.clone().collect::<Vec<_>>()[..] {
        let array = cx.drafts[draft].items.iter().position(
            |item| matches!(item, Item::Inline(Inline::Math(m)) if !m.numbers.is_empty()),
        );
        if let Some(at) = array {
            let count = match &cx.drafts[draft].items[at] {
                Item::Inline(Inline::Math(m)) => m.numbers.len(),
                _ => 0,
            };
            for i in 0..count {
                let target = Target {
                    location,
                    line: u32::try_from(i).ok(),
                };
                let Some(name) = cx.fields.names.get(&target).cloned() else {
                    continue;
                };
                if cx.fields.placed.contains_key(&name) {
                    continue;
                }
                let Item::Inline(Inline::Math(math)) = &mut cx.drafts[draft].items[at] else {
                    continue;
                };
                let Some(number) = math.numbers.get_mut(i).and_then(Option::as_mut) else {
                    continue;
                };
                let id = cx.fields.ids;
                cx.fields.ids += 1;
                number.bookmark = Some((id, name.clone()));
                let boxed = cx.render.floats.open > 0 || cx.note_style;
                cx.fields.placed.insert(
                    name,
                    Placed {
                        kind: Holds::Paragraph,
                        level: None,
                        boxed,
                    },
                );
            }
        }
    }
    let lines = drafts.len();
    for (i, draft) in drafts.enumerate() {
        let line = u32::try_from(i).ok();
        let mut targets = Vec::new();
        if i == 0 {
            targets.push(Target {
                location,
                line: None,
            });
        }
        if lines > 1 || i == 0 {
            targets.push(Target { location, line });
        }
        for target in targets {
            let Some(name) = cx.fields.names.get(&target).cloned() else {
                continue;
            };
            if cx.fields.placed.contains_key(&name) {
                continue;
            }
            let seq = cx.drafts[draft].items.iter().position(|item| {
                matches!(item, Item::Inline(Inline::Field(f)) if location_of(cx, f.provenance) == location)
            });
            let items = &mut cx.drafts[draft].items;
            let (range, kind) = match seq {
                Some(at) => {
                    let (number, result) = number_fields(items, at);
                    (number, Holds::Seq { result })
                }
                None => (0..items.len(), Holds::Paragraph),
            };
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
            let boxed = cx.render.floats.open > 0 || cx.note_style;
            cx.fields.placed.insert(
                name,
                Placed {
                    kind,
                    level: None,
                    boxed,
                },
            );
        }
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
    // A footnote's paragraphs are outside the body's flow.
    if (!outline && !builtin("list-of")) || cx.note_style {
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
            // A Word template's styles, which the document's reuse by
            // name, may have outline levels of their own (D-111-1).
            let template = cx
                .collected
                .root
                .style
                .value(cx.props, cx.props.builtin("docx-template"));
            if matches!(template, Some(folio_component::Value::Str(_))) {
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
    // Word would give such a page another number (D-881-1).
    if (entries.iter())
        .any(|e| (resolution.pages.page(e.target)).is_some_and(|page| numbered_apart(cx, page)))
    {
        return false;
    }
    let provenance = cx.id(block.span, block.location);
    let last = entries.len() - 1;
    let sides = cx.place.sides(false);
    // The page numbers' tab stop, at the end of the text: in a table's
    // cell, the cell's width, as Word measures tab stops from the margin.
    let tab = cx
        .page
        .text_width()
        .min(super::styles::twips(cx.width + cx.place.beside()))
        .saturating_sub(u32::try_from(sides.1).unwrap_or(0))
        .max(1);
    let first_draft = cx.drafts.len();
    // The entries' styles are Word's for them, in the outline's look, among
    // the blocks around it, which give the first and last their page
    // break, spaces and keeps (SPEC §11.2), as a heading's style is Word's
    // heading's.
    let run = super::styles::run_format(cx.props, &block.style, &cx.refs);
    let line = super::styles::line_height(cx.props, &block.style, cx.faces);
    let look = ParagraphFormat {
        align: super::styles::paragraph_format(cx.props, &block.style).align,
        first_line: super::styles::first_line(cx.props, &block.style),
        indent_start: Some(sides.0),
        indent_end: Some(sides.1),
        ..ParagraphFormat::default()
    };
    let bold = run.bold == Some(true);
    for (k, entry) in entries.iter().enumerate() {
        let builtin = match &what {
            Contents::Headings(_) => BuiltinStyle::Toc(entry.level.clamp(1, 9) as u8),
            Contents::Sequence(_) => BuiltinStyle::TableOfFigures,
        };
        let formula = |piece: &TitlePiece| matches!(piece, TitlePiece::Formula { .. });
        let look = ParagraphFormat {
            line: Some(match entry.title.iter().any(formula) {
                true => line.at_least(),
                false => line.lines(),
            }),
            ..look.clone()
        };
        let signature = super::styles::Signature::new(&run, &look, &cx.defaults);
        let flow = super::styles::flow(
            cx.props,
            &cx.enclosing,
            cx.enclosing.len().checked_sub(1),
            cx.cell,
            None,
        );
        let style = cx.styles.body_paragraph(
            super::styles::StyleSource::Builtin(builtin),
            signature,
            0,
            None,
            flow,
        );
        let mut items = Vec::new();
        if k == 0 {
            // The outline's own label's bookmark, before its field.
            let own = Target::element(block.location);
            if let Some(name) = cx.fields.names.get(&own).cloned()
                && !cx.fields.placed.contains_key(&name)
            {
                let id = cx.fields.ids;
                cx.fields.ids += 1;
                items.push(Item::Inline(Inline::Mark(Mark::BookmarkStart {
                    id,
                    name: name.clone(),
                })));
                items.push(Item::Inline(Inline::Mark(Mark::BookmarkEnd { id })));
                cx.fields.placed.insert(
                    name,
                    Placed {
                        kind: Holds::Paragraph,
                        level: None,
                        boxed: false,
                    },
                );
            }
            items.push(begin(format!("{CONTENTS}{}", cx.fields.contents.len())));
        }
        let run = |text: &str| Item::Inline(Inline::Run(Run::new(text, provenance)));
        // Its marker, its title with its formulas as Office Math, and the
        // tab before its page, flush right after dot leaders as Word sets
        // contents (D-1063-1), where PDF has a comma.
        let mut title = vec![run(entry.marker.as_deref().unwrap_or(""))];
        for piece in &entry.title {
            match piece {
                TitlePiece::Text(text) => title.push(run(text)),
                TitlePiece::Formula { math, reading } => {
                    let formula = (cx.formulas.at(block.location))
                        .map(|(_, m)| m)
                        .find(|m| m.span == math.span)
                        .filter(|m| folio_ooxml::omml::fits(&m.formula));
                    title.push(match formula {
                        Some(m) => Item::Inline(Inline::Math(super::body::math_run(
                            folio_ooxml::omml::Math {
                                formula: m.formula.clone(),
                                number: m.settings.number,
                                vector: m.settings.vector,
                                bold: m.settings.bold,
                                line: None,
                                display: false,
                                enlarge: super::body::enlarge(m),
                                upright_text: false,
                                paragraph: false,
                                provenance,
                            },
                            bold,
                        ))),
                        None => run(reading),
                    });
                }
            }
        }
        title.push(run("\t"));
        title.retain(|item| !matches!(item, Item::Inline(Inline::Run(r)) if r.text.is_empty()));
        match cx.fields.entry(block.location, entry.target).cloned() {
            Some(name) => {
                let link = cx.fields.pending(Pending {
                    name: name.clone(),
                    kind: Kind::Link,
                    before: 0,
                    after: 0,
                });
                let page = cx.fields.pending(Pending {
                    name,
                    kind: Kind::Page,
                    before: 0,
                    after: 0,
                });
                items.push(begin(link));
                items.extend(title);
                items.extend([begin(page), run(&entry.page), end(), end()]);
            }
            None => {
                items.extend(title);
                items.push(run(&entry.page));
            }
        }
        if k == last {
            items.push(end());
        }
        cx.drafts.push(Draft {
            style,
            format: ParagraphFormat {
                end_tab: Some(tab),
                end_tab_dots: true,
                ..ParagraphFormat::default()
            },
            items,
        });
    }
    let drafts = first_draft..cx.drafts.len();
    let listed = entries
        .iter()
        .map(|e| Listed {
            target: e.target,
            name: cx.fields.entry(block.location, e.target).cloned(),
            level: e.level,
        })
        .collect();
    cx.fields.contents.push((what, listed, drafts));
    true
}

/// Whether Word's `TOC` field collects the entries Folio lists and no
/// others: each entry's bookmark was placed, a heading's in a paragraph
/// of its level, a captioned element's around its `SEQ` field; and no
/// other element has a paragraph of an outline level in the field's
/// range, or a `SEQ` field of its sequence.
fn collects(state: &State, what: &Contents, entries: &[Listed]) -> bool {
    let found = entries.iter().all(|entry| {
        let Some(placed) = entry.name.as_ref().and_then(|n| state.placed.get(n)) else {
            return false;
        };
        match what {
            Contents::Headings(_) => {
                !placed.boxed && placed.level.map(u32::from) == Some(entry.level)
            }
            Contents::Sequence(_) => !placed.boxed && matches!(placed.kind, Holds::Seq { .. }),
        }
    });
    let listed: HashSet<Location> = entries.iter().map(|e| e.target).collect();
    let only = match what {
        Contents::Headings(deepest) => state
            .outlined
            .iter()
            .all(|(location, level)| level > deepest || listed.contains(location)),
        Contents::Sequence(identifier) => state
            .sequences
            .get(identifier)
            .is_none_or(|numbered| numbered.is_subset(&listed)),
    };
    found && only
}

/// Gives each `TOC` field its instruction where Word would collect its
/// entries as Folio lists them, and otherwise leaves the field out, its
/// entries staying paragraphs of links.
fn finish_contents(cx: &mut Cx<'_>) {
    if cx.fields.contents.is_empty() {
        return;
    }
    let kept: Vec<bool> = {
        let state = &cx.fields;
        state
            .contents
            .iter()
            .map(|(what, entries, _)| collects(state, what, entries))
            .collect()
    };
    let entries: HashSet<usize> = cx
        .fields
        .contents
        .iter()
        .zip(&kept)
        .filter(|(_, kept)| **kept)
        .flat_map(|((_, _, drafts), _)| drafts.clone())
        .collect();
    cx.fields.entries = entries;
    let state = &cx.fields;
    // Whether each open field's end is left out.
    let mut open: Vec<bool> = Vec::new();
    for draft in &mut cx.drafts {
        let mut i = 0;
        while i < draft.items.len() {
            match &mut draft.items[i] {
                Item::Inline(Inline::Mark(Mark::FieldBegin { instruction, .. })) => {
                    let index = instruction
                        .strip_prefix(CONTENTS)
                        .and_then(|n| n.parse::<usize>().ok());
                    match index.and_then(|n| state.contents.get(n).map(|c| (c, kept[n]))) {
                        Some(((what, _, _), true)) => {
                            *instruction = field::contents(what);
                            open.push(false);
                        }
                        Some(_) => {
                            draft.items.remove(i);
                            open.push(true);
                            continue;
                        }
                        None => open.push(false),
                    }
                }
                Item::Inline(Inline::Mark(Mark::FieldEnd { .. })) => {
                    let left_out = open.pop() == Some(true);
                    if left_out {
                        draft.items.remove(i);
                        continue;
                    }
                    i += 1;
                    continue;
                }
                _ => {}
            }
            i += 1;
        }
    }
}

/// Gives each field to a bookmark its instruction, by what the bookmark
/// holds: a field to a bookmark the document does not have is left out,
/// its result staying as text.
pub(super) fn finish(cx: &mut Cx<'_>) {
    finish_contents(cx);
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
            let holds = state.placed.get(&pending.name).map(|p| &p.kind);
            let (instruction, widen) = match (holds, &pending.kind) {
                (None, _) => (None, false),
                (Some(_), Kind::Page) => (Some(field::page_reference(&pending.name)), false),
                (Some(_), Kind::Link) => (Some(field::link(&pending.name)), false),
                (Some(Holds::Seq { result }), Kind::Number(number)) if result == number => {
                    (Some(field::reference(&pending.name, false)), false)
                }
                // Word's `\n` leaves out a label's final full stop, so it
                // shows Folio's number where the label is that number with
                // or without one.
                (Some(Holds::Item { label }), Kind::Number(number))
                    if label.strip_suffix('.').unwrap_or(label) == number
                        && !number.ends_with('.') =>
                {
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
                        if let Some(end) = end {
                            let to = (end + pending.after).min(draft.items.len() - 1);
                            let mark = draft.items.remove(end);
                            draft.items.insert(to, mark);
                        }
                        let to = i.saturating_sub(pending.before);
                        let mark = draft.items.remove(i);
                        draft.items.insert(to, mark);
                        i = to;
                    }
                    i += 1;
                }
            }
        }
    }
}

/// Whether Word's fields give a page another number than it has: one
/// without a number, or a first page numbered apart from its section.
fn numbered_apart(cx: &Cx<'_>, page: &PageRef) -> bool {
    page.label.is_empty() || (page.place == 1 && super::sections::first_page_apart(cx))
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
    use crate::leaks::MAX_BOOKMARK_NAME;

    #[test]
    fn labels_name_bookmarks_as_the_leak_check_compares_them() {
        assert_eq!(bookmark_name("fig:parts"), "fig_parts");
        assert_eq!(bookmark_name("eq.v-2"), "eq_v_2");
        assert_eq!(bookmark_name("2nd"), "_2nd");
        assert_eq!(bookmark_name(&"a".repeat(50)).len(), MAX_BOOKMARK_NAME);
    }

    #[test]
    fn names_are_unique_without_regard_to_case() {
        let (mut taken, mut refs) = (HashSet::new(), 0);
        assert_eq!(unique("fig_a".into(), &mut taken, &mut refs), "fig_a");
        assert_eq!(unique("Fig_A".into(), &mut taken, &mut refs), "_Ref1");
        assert_eq!(unique("fig_a".into(), &mut taken, &mut refs), "_Ref2");
    }

    #[test]
    fn numbers_are_found_whole() {
        assert_eq!(find_number("Figure 1, page 11", "1"), Some(7));
        assert_eq!(find_number("Question 12", "1"), None);
        assert_eq!(find_number("Section 2.1", "2.1"), Some(8));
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
