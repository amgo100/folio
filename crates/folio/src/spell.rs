//! Spell checking of a build's text (SPEC §12.4, #148), with the
//! dictionaries of `folio_spell`.
//!
//! A build's paragraphs, as the text stage collects them before shaping,
//! give each run of text its language from `lang` and each range of text
//! the source node it is: the words of a run whose dictionary does not
//! have them are [`Misspelling`]s, at the bytes of the file where they
//! are written. Only text written as it is shows (a text node of markup,
//! or the text of a string literal shown where it is written) is checked: what a stylesheet or
//! a component writes (numbers, markers, words of templates), `raw`
//! elements, formulas, references and labels are not, nor a word that
//! markup cuts in two (`#strong[re]ceived`).
//!
//! Checking reads no layout and runs apart from a compile: an editor asks
//! for it after the pages of an edit are shown, so it never holds up
//! typing, and a `folio_spell::Checker` kept across edits checks only
//! the words it has not seen. [`marks`] places a squiggle under each
//! misspelling a page shows, and [`correct`] makes a suggestion the edit
//! of a transaction.
//!
//! The checker holds the dictionaries: the host loads those of the
//! languages it wants (`folio_spell::Checker::load`), and text in a
//! language without one is not checked (D-1587-1).
//!
//! ```
//! use folio::{Target, World};
//!
//! let mut world = World::new(
//!     "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\nlang = \"en-GB\"\n",
//! )
//! .unwrap();
//! world.set_source("main.fol", "The wave recieved energy, `teh` raw.\n").unwrap();
//! let checker = folio_spell::Checker::new();
//! # let dictionaries = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dictionaries");
//! checker.load_files(&dictionaries, "en-GB").unwrap();
//! let found = folio::spell::misspellings(&world, &checker, Target::Pdf, None, None).unwrap();
//! let words: Vec<_> = found.iter().map(|m| m.word.as_str()).collect();
//! // The word in `raw` is not checked.
//! assert_eq!(words, ["recieved"]);
//! ```

use std::ops::Range;

use ecow::EcoString;
use folio_syntax::{LinkedNode, Side, Source, SyntaxKind};

use crate::span_map::text_range;
use crate::span_map::{Found, Index};
use crate::{Failed, Name, Target, World};

/// A word that the dictionary of its language does not have.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Misspelling {
    /// The project path of the file it is written in.
    pub path: EcoString,
    /// The bytes of the file it is written at.
    pub bytes: Range<usize>,
    /// The word.
    pub word: EcoString,
    /// The language of its text, as `lang` gives it.
    pub lang: EcoString,
}

/// The misspellings of a build's text, in the order of its paragraphs, each
/// place once; empty where the document cannot be styled. Fails as the
/// stages do. Only the languages `checker` has a dictionary for are checked.
pub fn misspellings(
    world: &World,
    checker: &folio_spell::Checker,
    target: Target,
    variant: Option<&Name>,
    version: Option<&Name>,
) -> Result<Vec<Misspelling>, Failed> {
    let collected = crate::stage(world, || {
        let db = world.db();
        let build = folio_core::db::Build::versioned(
            db,
            world.project(),
            target,
            variant.cloned(),
            version.cloned(),
        );
        folio_core::text::collect_text(db, build).clone()
    })?;
    let Some(collected) = collected else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    let mut seen = std::collections::HashSet::new();
    // Whether each language has a dictionary.
    let mut languages = std::collections::HashMap::new();
    for paragraph in &collected.paragraphs {
        let text = paragraph.paragraph.text.as_str();
        let segments = &paragraph.paragraph.segments;
        for word in folio_spell::words(text) {
            // The language of the run the word is in: a word that crosses
            // into another language, or into an object, is not checked.
            let mut covering = segments
                .iter()
                .filter(|s| s.range.start < word.end && word.start < s.range.end);
            let Some(first) = covering.next() else {
                continue;
            };
            let text_run =
                |s: &folio_text::Segment| matches!(s.kind, folio_text::SegmentKind::Text { .. });
            if !text_run(first) || covering.any(|s| !text_run(s) || s.lang != first.lang) {
                continue;
            }
            let Some(lang) = &first.lang else {
                continue;
            };
            let lang = lang.as_str();
            let checked = *languages
                .entry(lang)
                .or_insert_with(|| checker.dictionary_for(lang).is_some());
            if !checked {
                continue;
            }
            // The source node that has the whole word as it is written.
            let Some(source) = paragraph
                .sources
                .iter()
                .find(|s| s.range.start <= word.start && word.end <= s.range.end)
            else {
                continue;
            };
            if source.within.len() != source.range.len() {
                continue;
            }
            let shown = &text[word.clone()];
            if checker.check(lang, shown) {
                continue;
            }
            let Some(place) = written(world, source, &word, shown) else {
                continue;
            };
            if seen.insert(place.clone()) {
                found.push(Misspelling {
                    path: place.0,
                    bytes: place.1,
                    word: shown.into(),
                    lang: lang.into(),
                });
            }
        }
    }
    Ok(found)
}

/// Where in its file a word of a paragraph is written: in a text node of
/// markup or a string, as it is shown.
fn written(
    world: &World,
    source: &folio_core::text::TextSource,
    word: &Range<usize>,
    shown: &str,
) -> Option<(EcoString, Range<usize>)> {
    let node = source.span;
    let id = node.id()?;
    let file = <World as crate::diag::Files>::source(world, id)?;
    let kind = file.find(node)?.kind();
    if !matches!(kind, SyntaxKind::Text | SyntaxKind::Str) {
        return None;
    }
    let within = source.within.start + (word.start - source.range.start)
        ..source.within.start + (word.end - source.range.start);
    let bytes = text_range(&file, node, within)?;
    (file.text().get(bytes.clone())? == shown)
        .then(|| Some((<World as crate::diag::Files>::path(world, id)?, bytes)))
        .flatten()
}

/// The squiggles under the misspellings that page `page` shows, through
/// `index`, made from the same pages.
pub fn marks(index: &Index, misspellings: &[Misspelling], page: usize) -> Vec<folio_render::Mark> {
    let mut marks = Vec::new();
    for misspelling in misspellings {
        marks.extend(
            index
                .find(&misspelling.path, misspelling.bytes.clone())
                .into_iter()
                .filter(|found| found.page == page)
                .map(|Found { pos, size, .. }| folio_render::Mark::Misspelling {
                    rect: folio_render::Rect {
                        x: pos.x.to_pt() as f32,
                        y: pos.y.to_pt() as f32,
                        width: size.width.to_pt() as f32,
                        height: size.height.to_pt() as f32,
                    },
                }),
        );
    }
    marks
}

/// Replaces a misspelling with a suggestion in a transaction on its file's
/// buffer ([`crate::edit::Editor::transact`]): in markup, its bytes removed
/// and the suggestion inserted as plain text, escaped where markup would
/// read it; in a string, the suggestion written over it, escaped for the
/// string ([`replacement`]).
pub fn correct(
    transaction: &mut folio_edit::Transaction<'_>,
    misspelling: &Misspelling,
    suggestion: &str,
) -> Result<(), folio_edit::EditError> {
    match replacement(transaction.source(), misspelling.bytes.start, suggestion) {
        Some(escaped) => transaction.edit_source(misspelling.bytes.clone(), &escaped),
        None => {
            transaction.edit_source(misspelling.bytes.clone(), "")?;
            transaction.insert_text(misspelling.bytes.start, suggestion)
        }
    }
}

/// For a word written at `offset` of `source` in a string literal, the
/// suggestion as that string writes it, with `\` and `"` escaped; `None`
/// for a word in markup.
pub fn replacement(source: &Source, offset: usize, suggestion: &str) -> Option<String> {
    let root = LinkedNode::new(source.root());
    let leaf = root.leaf_at(offset + 1, Side::Before)?;
    (leaf.kind() == SyntaxKind::Str).then(|| {
        suggestion
            .chars()
            .flat_map(|c| match c {
                '\\' | '"' => vec!['\\', c],
                '\n' => vec!['\\', 'n'],
                c => vec![c],
            })
            .collect()
    })
}
