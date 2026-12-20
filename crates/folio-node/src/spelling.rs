//! Spell checking of a build for an editor (SPEC §12.4, #148): the words
//! the dictionaries of their languages do not have, where they are
//! written, their suggestions, and a suggestion as a transaction's
//! operations ([`crate::edit::Op`]).
//!
//! Checking runs apart from compiles, as a job off the host's thread
//! ([`Host::spelling_job`]) that an edit cancels, so an editor asks for it
//! after it has shown an edit's pages and typing never waits for it. One
//! checker serves every project of the process and keeps what it found for
//! each word, so checking again after an edit looks up only new words.
//!
//! Built without the Cargo feature `spell` (D-1565-1), the addon carries no
//! dictionaries: a check finds nothing, a word has no suggestions, and
//! `version().features` does not list `spell`.

#[cfg(feature = "spell")]
use std::sync::LazyLock;

use folio::spell::Misspelling;
use folio::{Name, Target, World};
#[cfg(feature = "spell")]
use folio_spell::Checker;

#[cfg(feature = "spell")]
use crate::host::failed;
use crate::host::{Host, HostError, HostResult};
use crate::jobs::{Cancel, Waiting};

/// The checker every project shares.
#[cfg(feature = "spell")]
static CHECKER: LazyLock<Checker> = LazyLock::new(Checker::new);

/// The build's key from its names; every target's text is checked.
fn names(
    target: &str,
    variant: Option<&str>,
    version: Option<&str>,
) -> HostResult<(Target, Option<Name>, Option<Name>)> {
    let key = Host::build_key(variant, target, version)?;
    Ok((key.target, key.variant, key.version))
}

#[cfg(feature = "spell")]
fn check(
    world: &World,
    target: Target,
    variant: Option<&Name>,
    version: Option<&Name>,
) -> HostResult<Vec<Misspelling>> {
    folio::spell::misspellings(world, &CHECKER, target, variant, version).map_err(failed)
}

/// Without dictionaries, nothing is misspelt.
#[cfg(not(feature = "spell"))]
fn check(
    _world: &World,
    _target: Target,
    _variant: Option<&Name>,
    _version: Option<&Name>,
) -> HostResult<Vec<Misspelling>> {
    Ok(Vec::new())
}

/// The suggestions for `word` in language `lang`, best first; none for a
/// language without a dictionary, and none in an addon built without
/// `spell`.
pub fn suggest(lang: &str, word: &str) -> Vec<String> {
    #[cfg(feature = "spell")]
    return CHECKER.suggest(lang, word);
    #[cfg(not(feature = "spell"))]
    {
        let _ = (lang, word);
        Vec::new()
    }
}

/// The operations of a transaction that replaces a misspelling's bytes
/// (`start..end`) with `suggestion`: the bytes removed, then the
/// suggestion inserted as plain text, escaped where markup would read it,
/// as `Editor.transact` takes them. They hold no path: the host runs them
/// on the misspelling's file, which [`Host::correction`] checks.
pub fn correction(start: usize, end: usize, suggestion: &str) -> HostResult<serde_json::Value> {
    if end < start {
        return Err(HostError("a misspelling ends before it starts".into()));
    }
    Ok(serde_json::json!([
        { "op": "editSource", "range": { "start": start, "end": end }, "text": "" },
        { "op": "insertText", "at": start, "text": suggestion },
    ]))
}

impl Host {
    /// The operations that correct a misspelling ([`correction`]; in a
    /// string, one edit that writes the suggestion escaped for it), once the
    /// project's source at `path` still has `word` at `start..end`: a
    /// misspelling found before an edit that moved or changed it is
    /// refused, so the operations never cut into other text.
    pub fn correction(
        &self,
        path: &str,
        start: usize,
        end: usize,
        word: &str,
        suggestion: &str,
    ) -> HostResult<serde_json::Value> {
        let source = self
            .world()
            .source(path)
            .ok_or_else(|| HostError(format!("the project has no source `{path}`")))?;
        if source.text().get(start..end) != Some(word) {
            return Err(HostError(format!(
                "`{word}` is no longer at bytes {start}..{end} of `{path}`: check the spelling again"
            )));
        }
        match folio::spell::replacement(&source, start, suggestion) {
            // In a string: the suggestion written over the word, escaped
            // for the string.
            Some(escaped) => Ok(serde_json::json!([
                { "op": "editSource", "range": { "start": start, "end": end }, "text": escaped },
            ])),
            None => correction(start, end, suggestion),
        }
    }

    /// The misspellings of a build's text ([`folio::spell::misspellings`]).
    pub fn spelling(
        &self,
        target: &str,
        variant: Option<&str>,
        version: Option<&str>,
    ) -> HostResult<Vec<Misspelling>> {
        let (target, variant, version) = names(target, variant, version)?;
        check(self.world(), target, variant.as_ref(), version.as_ref())
    }

    /// A job that checks a build's spelling ([`Host::spelling`]) on any
    /// thread, cancelled as [`crate::jobs`] describes.
    pub fn spelling_job(
        &mut self,
        target: &str,
        variant: Option<&str>,
        version: Option<&str>,
    ) -> HostResult<SpellingJob> {
        let (target, variant, version) = names(target, variant, version)?;
        Ok(SpellingJob {
            waiting: Waiting::new(self),
            target,
            variant,
            version,
        })
    }
}

/// A build's spelling, checked off the host's thread ([`Host::spelling_job`]).
#[derive(Debug)]
pub struct SpellingJob {
    waiting: Waiting,
    target: Target,
    variant: Option<Name>,
    version: Option<Name>,
}

impl SpellingJob {
    /// What cancels it.
    pub fn cancel(&self) -> Cancel {
        self.waiting.cancel()
    }

    /// Checks the build, as [`Host::spelling`] does, and gives the
    /// project's handle up before it answers.
    pub fn run(self) -> HostResult<Vec<Misspelling>> {
        let world = self.waiting.start()?;
        let result = check(
            &world,
            self.target,
            self.variant.as_ref(),
            self.version.as_ref(),
        );
        drop(world);
        self.waiting.answer(result)
    }
}
