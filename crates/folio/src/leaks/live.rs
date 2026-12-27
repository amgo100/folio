//! The leak check of a live build (#138): what its clients are sent.

use ecow::{EcoVec, eco_format};
use folio_component::{Location, SourceRef};
use folio_core::db::{Build, Db};
use folio_core::diag::Diagnostic;
use folio_core::span_map::span;
use folio_syntax::Span;

use super::LEAK_UNSEARCHED;
use super::found::Found;
use super::hidden::Hidden;
use super::office::exported_boxes;
use super::search::{normalise, search_in};

/// The leak check of a live build (#138): what `folio present` sends its
/// clients ([`crate::live::sent`]). Every box it sends (each step of each
/// slide, the frames of its animations, the pages painted for its dynamic
/// elements) is checked by provenance as a PDF's pages are, and the text
/// a client receives is searched: the text of each glyph run of each
/// display list, as the wire format carries it, and the text sent as text
/// (titles, speaker notes, section headings, the accessible mirror's).
pub(super) fn live_leaks(db: &dyn Db, build: Build<'_>) -> Option<EcoVec<Diagnostic>> {
    let hidden = Hidden::of(db, build)?;
    if hidden.is_empty() {
        return Some(EcoVec::new());
    }
    let variant = build.variant(db).clone();
    let mut found = Found::of(variant.as_ref().map(|v| v.as_str()), LIVE);
    let sent = crate::live::sent::sent(db, build)?;
    let allow: Vec<String> = build
        .project(db)
        .manifest(db)
        .leaks
        .allow
        .iter()
        .map(|phrase| normalise(&phrase.v))
        .collect();
    found.files = Some((db, build.project(db)));
    check_sent(&hidden, &sent, &allow, &mut found);
    for at in &sent.unlaid {
        found.diagnostics.push(
            Diagnostic::warning(
                *at,
                eco_format!(
                    "this slide of {} was not checked for leaks, as it could not be laid out",
                    found.variant
                ),
            )
            .with_code(LEAK_UNSEARCHED),
        );
    }
    Some(found.diagnostics)
}

/// What a live presentation is called in a message.
pub(super) const LIVE: &str = "live presentation";

/// Checks what a live presentation sends its clients for what `hidden`
/// holds; `allow` as for [`search`](super::search::search).
pub(super) fn check_sent(
    hidden: &Hidden,
    sent: &crate::live::sent::Sent,
    allow: &[String],
    found: &mut Found<'_>,
) {
    let instance = |location: Location| -> Option<Span> {
        (location != Location::DETACHED && hidden.locations.contains(&location))
            .then(|| span(location.source))
    };
    let node = |source: SourceRef| -> Option<Span> {
        (!source.is_detached() && hidden.sources.contains(&source)).then(|| span(source))
    };
    let mut pages = Vec::with_capacity(sent.boxes.len());
    for (fragment, what) in &sent.boxes {
        found.sending = what;
        exported_boxes(
            hidden,
            std::slice::from_ref(fragment),
            &instance,
            &node,
            found,
        );
        pages.push(list_text(&folio_render::DisplayList::from_fragment(
            fragment,
        )));
    }
    search_in(hidden, &pages, &sent.strings, allow, found);
}

/// The text a client receives in a display list: the text of each of its
/// glyph runs, as the wire format carries it, each line on a line of its
/// own, and the runs of a line joined, with a space between two that stand
/// apart, as cells or columns do.
pub(super) fn list_text(list: &folio_render::DisplayList) -> String {
    let mut text = String::new();
    // The baseline of the last run and where it ends.
    let mut last: Option<(f32, f32)> = None;
    for item in &list.items {
        let folio_render::Command::Glyphs(glyphs) = &item.command else {
            continue;
        };
        let (x, y) = (glyphs.origin.x, glyphs.origin.y);
        match last {
            Some((baseline, end)) if baseline == y => {
                // A run that starts before the last ends, or past a gap
                // of a quarter of an em, stands apart.
                if x < end - 0.01 || x > end + glyphs.size / 4.0 {
                    text.push(' ');
                }
            }
            _ => text.push('\n'),
        }
        let width: f32 = glyphs.glyphs.iter().map(|g| g.advance).sum();
        last = Some((y, x + width));
        text.push_str(&glyphs.text);
    }
    text
}
