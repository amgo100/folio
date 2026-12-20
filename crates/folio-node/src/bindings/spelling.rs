//! Spell checking (`crate::spelling`) as `loadDictionary`,
//! `dictionaries`, `Project.spelling`, `Project.spellingAsync`,
//! `Project.suggest` and `Project.correction`.

use napi::Env;
use napi::Task;
use napi::bindgen_prelude::{AbortSignal, Buffer, Error, PromiseRaw, Result};
use napi_derive::napi;

use super::jobs::{Cancellable, job_error, spawn};
use super::{JsProject, js};
use crate::jobs::Cancel;
use crate::spelling::SpellingJob;

/// A word the dictionary of its language does not have
/// (`folio::spell::Misspelling`).
#[napi(object, js_name = "Misspelling")]
pub struct JsMisspelling {
    /// The project path of the file it is written in.
    pub path: String,
    /// The first byte of the file it is written at.
    pub start: u32,
    /// The byte after its last.
    pub end: u32,
    /// The word.
    pub word: String,
    /// The language of its text, as `lang` gives it.
    pub lang: String,
}

fn misspellings(found: Vec<folio::spell::Misspelling>) -> Vec<JsMisspelling> {
    let small = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    found
        .into_iter()
        .map(|m| JsMisspelling {
            path: m.path.into(),
            start: small(m.bytes.start),
            end: small(m.bytes.end),
            word: m.word.into(),
            lang: m.lang.into(),
        })
        .collect()
}

/// Loads the dictionary of a language (a BCP 47 tag such as `en-GB` or
/// `pl`) for every project, from its affix file and its word list, plain
/// or compressed with zlib (`.dic.zz`), as the package's `dictionaries`
/// folder holds them (from API 0.2.46, D-1587-1). It replaces a dictionary
/// of the same name, case ignored, and is read the first time text in its
/// language is checked. Throws where the name is not a language tag or a
/// file is not text.
#[napi(js_name = "loadDictionary")]
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn js_load_dictionary(name: String, aff: Buffer, dic: Buffer) -> Result<()> {
    crate::spelling::load_dictionary(&name, &aff, &dic).map_err(js)
}

/// The names of the dictionaries loaded, in order (from API 0.2.46).
#[napi(js_name = "dictionaries")]
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn js_dictionaries() -> Vec<String> {
    crate::spelling::dictionaries()
}

#[napi]
impl JsProject {
    /// The misspelled words of a build's text, in the order of its
    /// paragraphs: what the dictionaries of their languages, as loaded with
    /// `loadDictionary`, do not have; text in a language without one is not
    /// checked. Text a stylesheet or component
    /// writes, `raw`, formulas and labels are not checked.
    #[napi]
    pub fn spelling(
        &self,
        target: String,
        variant: Option<String>,
        version: Option<String>,
    ) -> Result<Vec<JsMisspelling>> {
        self.host
            .spelling(&target, variant.as_deref(), version.as_deref())
            .map(misspellings)
            .map_err(js)
    }

    /// The misspelled words of a build, checked off the JavaScript thread:
    /// a promise of what `spelling` answers, cancelled as `compileAsync`.
    /// An editor asks for it once it has shown an edit's pages.
    #[napi(ts_return_type = "Promise<Misspelling[]>")]
    pub fn spelling_async<'env>(
        &mut self,
        env: &'env Env,
        target: String,
        variant: Option<String>,
        version: Option<String>,
        signal: Option<AbortSignal>,
    ) -> Result<PromiseRaw<'env, Vec<JsMisspelling>>> {
        let job = self
            .host
            .spelling_job(&target, variant.as_deref(), version.as_deref())
            .map_err(js)?;
        spawn(env, Check(Some(job)), signal)
    }

    /// The suggestions for a word in a language, best first.
    #[napi]
    pub fn suggest(&self, lang: String, word: String) -> Vec<String> {
        crate::spelling::suggest(&lang, &word)
    }

    /// The operations of a transaction on the misspelling's file (its
    /// `path`) that replace it with a suggestion, as `Editor.transact`
    /// takes them. Throws where the file no longer has the word there, as
    /// after an edit since the check.
    #[napi]
    pub fn correction(
        &self,
        misspelling: JsMisspelling,
        suggestion: String,
    ) -> Result<serde_json::Value> {
        self.host
            .correction(
                &misspelling.path,
                misspelling.start as usize,
                misspelling.end as usize,
                &misspelling.word,
                &suggestion,
            )
            .map_err(js)
    }
}

/// [`SpellingJob`] as a task; `None` once it ran.
struct Check(Option<SpellingJob>);

impl Cancellable for Check {
    fn cancel(&self) -> Option<Cancel> {
        self.0.as_ref().map(SpellingJob::cancel)
    }
}

impl Task for Check {
    type Output = Vec<folio::spell::Misspelling>;
    type JsValue = Vec<JsMisspelling>;

    fn compute(&mut self) -> Result<Self::Output> {
        let job = self
            .0
            .take()
            .ok_or_else(|| Error::from_reason("the spelling was checked already"))?;
        job.run().map_err(job_error)
    }

    fn resolve(&mut self, _env: Env, found: Self::Output) -> Result<Self::JsValue> {
        Ok(misspellings(found))
    }
}
