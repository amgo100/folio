//! The typing fast path for hosts (SPEC §12.4, #147): a keystroke's page
//! set again from the last layout and encoded for `@folio/viewer`, before
//! the edit reaches the world, through [`folio::typing::Typist`].
//!
//! A host makes a [`Typing`] for the build its page view shows and settles
//! it on the host's world after each full compile ([`Typing::settle`]).
//! For a keystroke, [`Typing::type_text`] answers the page the fast path
//! set again as an encoded display list (or why the edit takes the full
//! path) without changing the world, so the host can send the page to its
//! view at once. The edit then reaches the world one of two ways: through
//! the editing model, as a transaction that inserts the same text
//! ([`crate::edit`]), or through [`Typing::commit`]. Either way the host
//! runs the full incremental compile after it, takes its pages for the
//! pages below the edit once typing has paused for
//! [`folio::typing::REFLOW_PAUSE`], and settles again. A keystroke typed
//! before the world has the last one takes the full path.

use std::ops::Range;

use folio::layout::Clock;
use folio::typing::{Slow, Typed, Typist};
use serde::Serialize;

use crate::host::{Host, HostError, HostResult, target};

/// The typing fast path of one build of a host's project.
#[derive(Debug)]
pub struct Typing {
    typist: Typist,
    /// The last keystroke read, until it is committed or the next one is
    /// read.
    pending: Option<Typed>,
}

/// What a keystroke gave ([`Typing::type_text`]).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Keystroke {
    /// The page set again, as an index into the build's pages, or `None`
    /// where the edit takes the full path.
    pub page: Option<usize>,
    /// Its display list, encoded as `folio_render::wire` encodes one.
    #[serde(skip)]
    pub list: Option<Vec<u8>>,
    /// Whether its paragraph was broken by total fit; `false` where it was
    /// broken greedily, past the typing budget.
    pub optimal: bool,
    /// Why the edit takes the full path: `unsettled`, `stale`, `markup`,
    /// `notOneParagraph`, `read`, `text` or `layout`.
    pub slow: Option<&'static str>,
}

impl Typing {
    /// The fast path of a build: a target that is laid out (`pdf` or
    /// `live`) and a variant, `None` only for a project without variants.
    pub fn new(target_name: &str, variant: Option<&str>) -> HostResult<Self> {
        let target = target(target_name)?;
        let variant = variant
            .map(|v| {
                folio::Name::new(v)
                    .ok_or_else(|| HostError(format!("`{v}` is not a valid variant name")))
            })
            .transpose()?;
        Ok(Self {
            typist: Typist::new(target, variant),
            pending: None,
        })
    }

    /// Takes the host's layout of the build, after its full compile:
    /// whether the build was laid out. Like [`Self::type_text`], it waits
    /// for the last keystroke read to be in the project.
    pub fn settle(&mut self, host: &Host) -> HostResult<bool> {
        if let Some(pending) = &self.pending {
            if !pending.is_made(host.world()) {
                return Err(HostError(
                    "the last keystroke is not in the project: commit it first".into(),
                ));
            }
            self.pending = None;
        }
        self.typist
            .settle(host.world())
            .map_err(|failed| HostError(failed.to_string()))
    }

    /// Drops the last keystroke read without making it, as when the host
    /// cancels it: the typist forgets its layout, which held the keystroke,
    /// until the next [`Self::settle`].
    pub fn discard(&mut self) {
        if self.pending.take().is_some() {
            self.typist.unsettle();
        }
    }

    /// Reads a keystroke that replaces the bytes `range` of the source at
    /// `path` with `text`, and answers the page the fast path set again,
    /// without changing the world, with total fit running for the typing
    /// budget by `clock`. A keystroke read before must be in the world by
    /// now, committed or made through the editing model: otherwise this
    /// one's range, counted with it, would not be the world's, and the
    /// answer is an error, the earlier keystroke still waiting for its
    /// commit.
    pub fn type_text(
        &mut self,
        host: &Host,
        path: &str,
        range: Range<usize>,
        text: &str,
        clock: &dyn Clock,
    ) -> HostResult<Keystroke> {
        if let Some(pending) = &self.pending {
            if !pending.is_made(host.world()) {
                return Err(HostError(
                    "the last keystroke is not in the project: commit it first".into(),
                ));
            }
            self.pending = None;
        }
        let typed = self
            .typist
            .type_text(host.world(), path, range, text, clock)
            .map_err(|e| HostError(e.to_string()))?;
        let answer = match &typed.page {
            Ok(page) => Keystroke {
                page: Some(page.index),
                list: Some(folio_render::wire::encode(&page.list)),
                optimal: page.optimal,
                slow: None,
            },
            Err(slow) => Keystroke {
                page: None,
                list: None,
                optimal: false,
                slow: Some(slow_name(*slow)),
            },
        };
        self.pending = Some(typed);
        Ok(answer)
    }

    /// The caret map of the page the fast path set again for the last
    /// keystroke read, as [`folio::caret::CaretMap::to_json`] writes it,
    /// its stops at page 0 and at offsets of the source with the edit made,
    /// so that an editor moves the caret over the new text before the full
    /// layout. A host asks for it once the page is shown, so that the page
    /// does not wait for it. `None` where the keystroke took the full path,
    /// was dropped or committed, or the source changed since otherwise.
    pub fn caret(&self, host: &Host) -> Option<serde_json::Value> {
        let typed = self.pending.as_ref()?;
        self.typist
            .caret(host.world(), typed)
            .map(|map| map.to_json())
    }

    /// Makes the last keystroke read to the host's world, for a host that
    /// does not make it through the editing model; answers the range of
    /// the source's new text that was reparsed, or `None` when there is
    /// none to make or the source changed since the keystroke was read (the
    /// host then makes it again against the source as it is).
    pub fn commit(&mut self, host: &mut Host) -> HostResult<Option<Range<usize>>> {
        let Some(typed) = self.pending.take() else {
            return Ok(None);
        };
        self.typist
            .commit(host.world_mut(), typed)
            .map_err(|e| HostError(e.to_string()))
    }
}

/// The name of why an edit takes the full path, as a host reads it.
fn slow_name(slow: Slow) -> &'static str {
    match slow {
        Slow::Unsettled => "unsettled",
        Slow::Stale => "stale",
        Slow::Markup => "markup",
        Slow::NotOneParagraph => "notOneParagraph",
        Slow::Read => "read",
        Slow::Text => "text",
        Slow::Layout => "layout",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use folio::layout::SystemClock;

    const MANIFEST: &str = "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                            compiler = \"0.1.0-alpha.10\"\nlang = \"en\"\n";

    #[test]
    fn a_keystroke_answers_its_page_and_commits() {
        let mut host = Host::new(MANIFEST, None).unwrap();
        host.set_source("main.fol", "= Title\n\nSome words in a paragraph.\n")
            .unwrap();
        host.compile(None, "pdf", None).unwrap();
        let mut typing = Typing::new("pdf", None).unwrap();
        assert!(typing.settle(&host).unwrap());
        let at = "= Title\n\nSome".len();
        let clock = SystemClock::new();
        let keystroke = typing
            .type_text(&host, "main.fol", at..at, " more", &clock)
            .unwrap();
        assert_eq!(keystroke.slow, None);
        assert_eq!(keystroke.page, Some(0));
        assert!(keystroke.list.is_some_and(|list| !list.is_empty()));
        assert_eq!(keystroke.slow, None);
        // The world has the edit only once it is committed.
        assert!(
            !host
                .world()
                .source("main.fol")
                .unwrap()
                .text()
                .contains("Some more")
        );
        assert_eq!(typing.commit(&mut host).unwrap(), Some(at..at + 5));
        assert!(
            host.world()
                .source("main.fol")
                .unwrap()
                .text()
                .contains("Some more")
        );
        assert_eq!(typing.commit(&mut host).unwrap(), None);
        // Markup takes the full path.
        let keystroke = typing
            .type_text(&host, "main.fol", at..at, "*", &clock)
            .unwrap();
        assert_eq!(keystroke.slow, Some("markup"));
        // The next keystroke waits for that one's commit.
        assert!(
            typing
                .type_text(&host, "main.fol", at..at, "x", &clock)
                .is_err()
        );
        assert!(typing.settle(&host).is_err());
        // Or for it to be dropped.
        typing.discard();
        assert!(typing.settle(&host).unwrap());
        typing
            .type_text(&host, "main.fol", at..at, "*", &clock)
            .unwrap();
        assert_eq!(typing.commit(&mut host).unwrap(), Some(at..at + 1));
        assert!(
            typing
                .type_text(&host, "main.fol", at..at, "x", &clock)
                .is_ok()
        );
    }
}
