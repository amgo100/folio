//! The citations component of Folio (SPEC §13.7, D-1586-1): `#cite(<key>)`
//! cites an entry of the bibliography files that
//! `#bibliography("refs.bib")` names, and the bibliography lists the
//! entries the variant cites.
//!
//! Hayagriva sets both in a style of its bundled archive, which the
//! inherited property `citation-style` names on `doc` (D-61-3), in the
//! language of the document. Files are BibTeX (`.bib`) or CSL-JSON
//! (`.json`); a document reads one format, because hayagriva sets entries
//! of one type at a time. Folio never reads a user's CSL file (D-61-1).
//!
//! The core collects the citations and bibliographies in document order,
//! on the variant's selected tree, so a citation the variant hides is not
//! in its bibliography, and hands them to the component through the
//! reference-text extension point (SPEC §3.2). The text is plain: the
//! style's italics and bold are not kept. Scripts read a file's entries
//! with `read("refs.bib", format: "bib")` or, for CSL-JSON,
//! `format: "csl-json"` (D-61-4).
//!
//! The component depends only on `folio-component` (SPEC §2.2), and is
//! versioned with the compiler.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, LazyLock, Mutex};

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    Body, Component, ComponentManifest, ComponentName, Declarations, ElementKind, ElementSchema,
    FieldDecl, FieldType, ImportError, ImporterDecl, LintDiagnostic, Location, Name, PropertyDecl,
    PropertyType, ReferenceDecl, ReferenceInput, ReferenceSet, Target, Value,
};
use hayagriva::archive::ArchivedStyle;
use hayagriva::citationberg::json::Item;
use hayagriva::citationberg::{IndependentStyle, Locale, LocaleCode, Style};
use hayagriva::{
    BibliographyDriver, BibliographyRequest, CitationItem, CitationRequest, Entry, Rendered,
};

/// The component's name, which is also its namespace.
pub const NAME: &str = "citations";

/// The citation style where `citation-style` names none (D-61-3).
pub const DEFAULT_STYLE: &str = "ieee";

/// What an inline instance shows where nothing sets it, as an unresolved
/// reference does.
const UNRESOLVED: &str = "??";

/// The citations component.
#[derive(Debug, Default, Copy, Clone)]
pub struct Citations;

impl Citations {
    /// The citations component.
    pub fn new() -> Self {
        Self
    }
}

fn name(text: &str) -> Name {
    Name::new(text).expect("the component's names are valid")
}

impl Component for Citations {
    fn manifest(&self) -> ComponentManifest {
        let version = semver::Version::parse(env!("CARGO_PKG_VERSION"))
            .expect("the crate's version is semver");
        ComponentManifest::new(
            ComponentName::new(NAME).expect("`citations` is a component name"),
            version,
            // Citations and bibliographies are text, which every target
            // writes.
            [Target::Pdf, Target::Pptx, Target::Docx],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut declarations = Declarations::new();
        declarations.elements = schemas();
        // SPEC §4.5, D-61-3: the CSL style of citations and bibliographies,
        // by the name of a style hayagriva bundles ("ieee", "apa",
        // "chicago-author-date"), read on `doc`.
        declarations.properties = EcoVec::from([PropertyDecl::new(
            name("citation-style"),
            PropertyType::Str,
            Value::Str(DEFAULT_STYLE.into()),
        )
        .with_inherited(true)]);
        declarations.importers = EcoVec::from([
            ImporterDecl::new(name("bib")).with_extensions(["bib".into()]),
            ImporterDecl::new(name("csl-json")),
        ]);
        declarations.references = EcoVec::from([ReferenceDecl::new(
            name("citations"),
            [name("cite"), name("bibliography")],
        )
        .reading([name("citation-style")])]);
        declarations
    }

    fn import(&self, format: &str, bytes: &[u8]) -> Option<Result<Value, ImportError>> {
        let format = match format {
            "bib" => Format::Bib,
            "csl-json" => Format::Json,
            _ => return None,
        };
        Some(
            Library::parse(format, bytes)
                .map(|library| summaries(&library))
                .map_err(|err| {
                    let error = ImportError::new(err.message);
                    match err.range {
                        Some(range) => error.at(range),
                        None => error,
                    }
                }),
        )
    }

    fn references(&self, name: &str, input: &ReferenceInput) -> Option<ReferenceSet> {
        (name == "citations").then(|| resolve(input))
    }
}

/// The schemas of the component's elements (SPEC §4.5, D-61-2): `cite`,
/// inline, with the key it cites, and `bibliography`, a block, with the
/// files it reads, resolved against the file the call is written in.
pub fn schemas() -> EcoVec<ElementSchema> {
    let mut cite = ElementSchema::new(name("cite"), ElementKind::Inline);
    cite.fields = EcoVec::from([FieldDecl::required(name("key"), FieldType::Ref)]);
    cite.positional = EcoVec::from([name("key")]);
    cite.body = Body::None;
    let mut bibliography = ElementSchema::new(name("bibliography"), ElementKind::Block);
    bibliography.fields = EcoVec::from([FieldDecl::required(name("sources"), FieldType::Files)]);
    bibliography.positional = EcoVec::from([name("sources")]);
    bibliography.body = Body::None;
    EcoVec::from([cite, bibliography])
}

/// The format of a bibliography file.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
enum Format {
    /// BibTeX or BibLaTeX.
    Bib,
    /// CSL-JSON.
    Json,
}

impl Format {
    /// The format of a file by its extension: `.bib` is BibTeX, `.json`
    /// CSL-JSON.
    fn of(path: &str) -> Option<Self> {
        let ext = path
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase());
        match ext.as_deref() {
            Some("bib") => Some(Self::Bib),
            Some("json") => Some(Self::Json),
            _ => None,
        }
    }
}

/// Why a bibliography file could not be read.
#[derive(Debug, Clone)]
struct LibraryError {
    /// What is wrong.
    message: EcoString,
    /// The bytes of the file it is about, if it knows.
    range: Option<Range<usize>>,
}

impl LibraryError {
    fn new(message: impl Into<EcoString>) -> Self {
        Self {
            message: message.into(),
            range: None,
        }
    }
}

/// What a script sees of an entry (D-61-4).
#[derive(Debug, Clone)]
struct Summary {
    key: EcoString,
    /// The entry type: `article`, `book`, …
    kind: EcoString,
    title: Option<EcoString>,
    /// The authors, each given name first.
    authors: Vec<EcoString>,
    year: Option<i64>,
}

/// The entries of a file as a script sees them: an array of dictionaries
/// of `key`, `type`, `title`, `authors` (given name first) and `year`,
/// with `none` for what an entry does not give (D-61-4).
fn summaries(library: &Library) -> Value {
    let text = |t: Option<EcoString>| t.map_or(Value::None, Value::Str);
    Value::Array(
        library
            .summaries()
            .into_iter()
            .map(|entry| {
                Value::Dict(EcoVec::from([
                    (name("key"), Value::Str(entry.key)),
                    (name("type"), Value::Str(entry.kind)),
                    (name("title"), text(entry.title)),
                    (
                        name("authors"),
                        Value::Array(entry.authors.into_iter().map(Value::Str).collect()),
                    ),
                    (name("year"), entry.year.map_or(Value::None, Value::Int)),
                ]))
            })
            .collect(),
    )
}

/// The entries of a bibliography file, or of all a document's files.
#[derive(Debug, Clone)]
enum Library {
    /// BibTeX or BibLaTeX entries.
    Bib(Vec<Entry>),
    /// CSL-JSON items.
    Json(Vec<Item>),
}

impl Library {
    /// Reads a bibliography file's bytes, after any byte order mark, in a
    /// format.
    fn parse(format: Format, bytes: &[u8]) -> Result<Self, LibraryError> {
        match format {
            Format::Bib => {
                let text = std::str::from_utf8(bytes)
                    .map_err(|_| LibraryError::new("the file is not valid UTF-8 text"))?;
                let library = hayagriva::io::from_biblatex_str(text).map_err(|errors| {
                    let Some(first) = errors.into_iter().next() else {
                        return LibraryError::new("the file is not valid BibTeX");
                    };
                    let (message, range) = match first {
                        hayagriva::io::BibLaTeXError::Parse(err) => (
                            eco_format!("invalid BibTeX: {}", err.kind),
                            err.span.start..err.span.end,
                        ),
                        hayagriva::io::BibLaTeXError::Type(err) => (
                            eco_format!("invalid BibTeX field: {}", err.kind),
                            err.span.start..err.span.end,
                        ),
                    };
                    LibraryError {
                        message,
                        range: Some(range),
                    }
                })?;
                Ok(Self::Bib(library.iter().cloned().collect()))
            }
            Format::Json => {
                let items: Vec<Item> = serde_json::from_slice(bytes)
                    .map_err(|err| LibraryError::new(eco_format!("invalid CSL-JSON: {err}")))?;
                if let Some(i) = items.iter().position(|item| item.id().is_none()) {
                    return Err(LibraryError::new(eco_format!(
                        "invalid CSL-JSON: item {} has no `id`",
                        i + 1
                    )));
                }
                Ok(Self::Json(items))
            }
        }
    }

    /// The name of its format, for messages.
    fn format(&self) -> &'static str {
        match self {
            Self::Bib(_) => "BibTeX",
            Self::Json(_) => "CSL-JSON",
        }
    }

    /// The entries' keys, in the file's order.
    fn keys(&self) -> Vec<EcoString> {
        match self {
            Self::Bib(entries) => entries.iter().map(|e| e.key().into()).collect(),
            Self::Json(items) => items
                .iter()
                .map(|i| i.id().unwrap_or_default().as_ref().into())
                .collect(),
        }
    }

    /// Adds the entries of another library of the same format whose keys
    /// it does not have yet, recording each new key's index.
    fn extend(&mut self, other: Self, keys: &mut HashMap<EcoString, usize>) {
        fn add<T>(
            list: &mut Vec<T>,
            more: Vec<T>,
            new: Vec<EcoString>,
            keys: &mut HashMap<EcoString, usize>,
        ) {
            for (item, key) in more.into_iter().zip(new) {
                if let std::collections::hash_map::Entry::Vacant(slot) = keys.entry(key) {
                    slot.insert(list.len());
                    list.push(item);
                }
            }
        }
        let new = other.keys();
        match (self, other) {
            (Self::Bib(entries), Self::Bib(more)) => add(entries, more, new, keys),
            (Self::Json(items), Self::Json(more)) => add(items, more, new, keys),
            _ => {}
        }
    }

    /// What scripts see of the entries (D-61-4).
    fn summaries(&self) -> Vec<Summary> {
        match self {
            Self::Bib(entries) => entries
                .iter()
                .map(|entry| Summary {
                    key: entry.key().into(),
                    kind: serde_json::to_value(entry.entry_type())
                        .ok()
                        .and_then(|v| v.as_str().map(EcoString::from))
                        .unwrap_or_default(),
                    title: entry.title().map(|t| t.value.to_string().into()),
                    authors: entry
                        .authors()
                        .unwrap_or_default()
                        .iter()
                        .map(|p| p.given_first(false).into())
                        .collect(),
                    year: entry.date().map(|d| i64::from(d.year)),
                })
                .collect(),
            Self::Json(items) => items.iter().map(json_summary).collect(),
        }
    }
}

/// What a script sees of a CSL-JSON item.
fn json_summary(item: &Item) -> Summary {
    use hayagriva::citationberg::json::{FixedDateRange, NameValue, Value};
    let text = |name: &str| {
        item.0
            .get(name)
            .and_then(Value::to_str)
            .map(|t| EcoString::from(&*t))
    };
    let authors = match item.0.get("author") {
        Some(Value::Names(names)) => names
            .iter()
            .map(|name| match name {
                NameValue::Literal(literal) => EcoString::from(literal.literal.as_str()),
                NameValue::Item(name) => match &name.given {
                    Some(given) => eco_format!("{given} {}", name.family),
                    None => name.family.as_str().into(),
                },
            })
            .collect(),
        _ => Vec::new(),
    };
    let year = match item.0.get("issued") {
        Some(Value::Date(date)) => FixedDateRange::try_from(date.clone())
            .ok()
            .map(|range| i64::from(range.start.year)),
        _ => None,
    };
    Summary {
        key: item.id().unwrap_or_default().as_ref().into(),
        kind: text("type").unwrap_or_default(),
        title: text("title"),
        authors,
        year,
    }
}

/// The CSL locales hayagriva bundles, read once.
static LOCALES: LazyLock<Vec<Locale>> = LazyLock::new(hayagriva::archive::locales);

/// The styles of the archive read so far, by CSL id.
static STYLES: LazyLock<Mutex<Styles>> = LazyLock::new(Mutex::default);

/// Styles by CSL id, `None` for a dependent one.
type Styles = HashMap<&'static str, Option<Arc<IndependentStyle>>>;

/// The style of the archive with a name, if it has one that is
/// independent.
fn archived(name: &str) -> Option<Arc<IndependentStyle>> {
    let style = ArchivedStyle::by_name(name)?;
    let mut styles = STYLES.lock().unwrap_or_else(|e| e.into_inner());
    styles
        .entry(style.csl_id())
        .or_insert_with(|| match style.get() {
            Style::Independent(style) => Some(Arc::new(style)),
            Style::Dependent(_) => None,
        })
        .clone()
}

/// The names of the archive's styles, for suggestions.
fn style_names() -> Vec<&'static str> {
    ArchivedStyle::all()
        .iter()
        .flat_map(|style| style.names().iter().copied())
        .collect()
}

/// What a driver run gives: each citation's text, in the order asked, and
/// the bibliography's entries.
type Run = (Vec<EcoString>, Vec<EcoString>);

/// Sets citations, each a list of indices into the entries, and the
/// bibliography of what they cite. A macro, because hayagriva's entry
/// trait is not public.
macro_rules! run {
    ($entries:expr, $cites:expr, $style:expr, $locale:expr) => {{
        let entries = $entries;
        let mut driver = BibliographyDriver::new();
        for &i in $cites {
            driver.citation(CitationRequest::new(
                vec![CitationItem::with_entry(&entries[i])],
                $style,
                Some($locale.clone()),
                &LOCALES,
                None,
            ));
        }
        let rendered: Rendered = driver.finish(BibliographyRequest::new(
            $style,
            Some($locale.clone()),
            &LOCALES,
        ));
        texts(rendered)
    }};
}

/// The plain text of a driver's result.
fn texts(rendered: Rendered) -> Run {
    let citations = rendered
        .citations
        .iter()
        .map(|c| plain(&format!("{:#}", c.citation)))
        .collect();
    let entries = rendered
        .bibliography
        .map(|b| {
            b.items
                .into_iter()
                .map(|item| {
                    let first = item
                        .first_field
                        .map(|f| format!("{f:#} "))
                        .unwrap_or_default();
                    plain(&format!("{first}{:#}", item.content))
                })
                .collect()
        })
        .unwrap_or_default();
    (citations, entries)
}

/// Text with its runs of breakable white space as single spaces, trimmed.
/// No-break spaces the style sets (`pp.\u{a0}891`) are kept.
fn plain(text: &str) -> EcoString {
    let mut out = EcoString::new();
    let breakable = |c: char| c.is_whitespace() && !matches!(c, '\u{a0}' | '\u{202f}' | '\u{2007}');
    for word in text.split(breakable).filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// A `cite` instance.
struct PendingCite {
    location: Location,
    key: EcoString,
    /// Whether it is in content a space only measures (SPEC §6.3): it
    /// shows the text of a citation of its key elsewhere, and reports
    /// nothing.
    quiet: bool,
}

/// A `bibliography` instance.
struct PendingBib {
    location: Location,
    /// The project paths of its files.
    sources: Vec<EcoString>,
    quiet: bool,
}

/// A diagnostic of the component, with its code.
fn warning(code: &str, at: Location, message: impl Into<EcoString>) -> LintDiagnostic {
    LintDiagnostic::warning(name(code), at, message)
}

fn error(code: &str, at: Location, message: impl Into<EcoString>) -> LintDiagnostic {
    LintDiagnostic::error(name(code), at, message)
}

/// Sets a build's citations and bibliographies.
fn resolve(input: &ReferenceInput) -> ReferenceSet {
    let mut cites = Vec::new();
    let mut bibs = Vec::new();
    for item in &input.instances {
        let instance = &item.instance;
        match instance.name.name.as_str() {
            "cite" => {
                if let Some(Value::Str(key)) = instance.field("key") {
                    cites.push(PendingCite {
                        location: instance.location,
                        key: key.clone(),
                        quiet: item.measured,
                    });
                }
            }
            "bibliography" => {
                let sources = match instance.field("sources") {
                    Some(Value::Array(items)) => items
                        .iter()
                        .filter_map(|item| match item {
                            Value::Str(path) => Some(path.clone()),
                            _ => None,
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                bibs.push(PendingBib {
                    location: instance.location,
                    sources,
                    quiet: item.measured,
                });
            }
            _ => {}
        }
    }
    let mut out = ReferenceSet::new();
    if cites.is_empty() && bibs.is_empty() {
        return out;
    }
    // Bibliographies only measured (SPEC §6.3) report their files when no
    // other is shown: then nothing else would.
    let shown_bib = bibs.iter().any(|b| !b.quiet);
    let reports = |bib: &PendingBib| !bib.quiet || !shown_bib;

    // The files, each once, in the order the bibliographies name them.
    let mut library: Option<Library> = None;
    let mut keys: HashMap<EcoString, usize> = HashMap::new();
    let mut read: Vec<&str> = Vec::new();
    for bib in &bibs {
        for source in &bib.sources {
            if read.contains(&source.as_str()) {
                continue;
            }
            read.push(source);
            // The core checked that it exists and reported a read.
            let Some(file) = input.file(source) else {
                continue;
            };
            let parsed = match Format::of(source)
                .ok_or_else(|| {
                    LibraryError::new(
                        "a bibliography file must be BibTeX (`.bib`) or CSL-JSON (`.json`)",
                    )
                })
                .and_then(|format| Library::parse(format, &file.bytes))
            {
                Ok(parsed) => parsed,
                Err(err) => {
                    if reports(bib) {
                        out.diagnostics.push(
                            error(
                                "bibliography-file",
                                bib.location,
                                eco_format!("cannot read `{source}`: {}", err.message),
                            )
                            .with_file(source.clone(), err.range),
                        );
                    }
                    continue;
                }
            };
            match &mut library {
                None => {
                    let mut empty = match &parsed {
                        Library::Bib(_) => Library::Bib(Vec::new()),
                        Library::Json(_) => Library::Json(Vec::new()),
                    };
                    empty.extend(parsed, &mut keys);
                    library = Some(empty);
                }
                Some(first) if first.format() != parsed.format() => {
                    if reports(bib) {
                        out.diagnostics.push(
                            error(
                                "bibliography-file",
                                bib.location,
                                eco_format!(
                                    "`{source}` is {}, but the document's bibliography is {}",
                                    parsed.format(),
                                    first.format()
                                ),
                            )
                            .with_hint(
                                "write all of a document's bibliography files in one format",
                            ),
                        );
                    }
                }
                Some(first) => first.extend(parsed, &mut keys),
            }
        }
    }

    // The style, from the archive.
    let name = match input.property("citation-style") {
        Some(Value::Str(name)) => name.as_str(),
        _ => DEFAULT_STYLE,
    };
    let style = archived(name).unwrap_or_else(|| {
        let at = bibs
            .iter()
            .find(|b| reports(b))
            .map(|b| b.location)
            .or_else(|| cites.iter().find(|c| !c.quiet).map(|c| c.location));
        if let Some(at) = at {
            let names = style_names();
            let diagnostic = warning(
                "citation-style",
                at,
                eco_format!("unknown citation style `{name}`, so `{DEFAULT_STYLE}` is used"),
            );
            let diagnostic = match suggest(name, &names) {
                Some(close) => diagnostic.with_hint(eco_format!("did you mean `{close}`?")),
                None => diagnostic.with_hint(
                    "`citation-style` names a style of the bundled archive, such as `ieee`, \
                     `apa` or `chicago-author-date`",
                ),
            };
            out.diagnostics.push(diagnostic);
        }
        archived(DEFAULT_STYLE).expect("the archive has the default style")
    });
    let locale = LocaleCode(input.lang.as_str().into());

    // Unknown keys. With no file read, the file's error says enough.
    let main: Vec<&PendingCite> = cites.iter().filter(|c| !c.quiet).collect();
    if !shown_bib {
        if let Some(first) = main.first() {
            out.diagnostics.push(
                warning(
                    "citation-unknown",
                    first.location,
                    "the document cites, but has no bibliography to cite from",
                )
                .with_hint("name the files with `#bibliography(\"refs.bib\")`"),
            );
        }
    } else if library.is_some() {
        // The keys in the files' order, so that a suggestion is the same
        // in every run.
        let mut known: Vec<(&str, usize)> = keys.iter().map(|(k, &i)| (k.as_str(), i)).collect();
        known.sort_by_key(|&(_, i)| i);
        let known: Vec<&str> = known.into_iter().map(|(k, _)| k).collect();
        for cite in main.iter().filter(|c| !keys.contains_key(&c.key)) {
            let diagnostic = warning(
                "citation-unknown",
                cite.location,
                eco_format!("no bibliography entry has the key `{}`", cite.key),
            );
            let diagnostic = match suggest(&cite.key, &known) {
                Some(close) => diagnostic.with_hint(eco_format!("did you mean `<{close}>`?")),
                None => diagnostic.with_hint("add the entry to a bibliography file"),
            };
            out.diagnostics.push(diagnostic);
        }
    }

    // The citations that are shown and have an entry, set in order, then
    // the keys that only measured citations cite, set alone: they show
    // text of the width a citation takes, and are in no bibliography.
    let set: Vec<usize> = main
        .iter()
        .filter_map(|c| keys.get(&c.key).copied())
        .collect();
    let mut measured: Vec<usize> = Vec::new();
    for cite in cites.iter().filter(|c| c.quiet) {
        if let Some(&i) = keys.get(&cite.key)
            && !set.contains(&i)
            && !measured.contains(&i)
        {
            measured.push(i);
        }
    }
    let ((texts, entries), (measured_texts, _)) = match &library {
        Some(Library::Bib(list)) => (
            run!(list, &set, &style, locale),
            match measured.is_empty() {
                true => Run::default(),
                false => run!(list, &measured, &style, locale),
            },
        ),
        Some(Library::Json(list)) => (
            run!(list, &set, &style, locale),
            match measured.is_empty() {
                true => Run::default(),
                false => run!(list, &measured, &style, locale),
            },
        ),
        None => Default::default(),
    };

    // Each citation's text, in document order; a measured one shows the
    // text of the first shown citation of its key.
    let mut texts = texts.into_iter();
    let mut by_key: HashMap<&str, EcoString> = HashMap::new();
    let mut shown = Vec::with_capacity(main.len());
    for cite in &main {
        let text = match keys.contains_key(&cite.key) {
            true => texts.next().unwrap_or_else(|| UNRESOLVED.into()),
            false => UNRESOLVED.into(),
        };
        by_key
            .entry(cite.key.as_str())
            .or_insert_with(|| text.clone());
        shown.push(text);
    }
    let measured_text = |key: &str| {
        let i = keys.get(key)?;
        let at = measured.iter().position(|m| m == i)?;
        measured_texts.get(at).cloned()
    };
    let mut shown = shown.into_iter();
    for cite in &cites {
        let text = if cite.quiet {
            by_key
                .get(cite.key.as_str())
                .cloned()
                .or_else(|| measured_text(&cite.key))
        } else {
            shown.next()
        };
        out.texts
            .push((cite.location, text.unwrap_or_else(|| UNRESOLVED.into())));
    }

    let entries: EcoVec<EcoString> = entries.into_iter().collect();
    for bib in &bibs {
        out.lists.push((bib.location, entries.clone()));
    }
    out
}

/// The candidate closest to a word, if one is close enough: within a third
/// of its length in edits, case-insensitive, with `_` and `-` equal.
fn suggest<'c>(word: &str, candidates: &[&'c str]) -> Option<&'c str> {
    let limit = word.chars().count().div_ceil(3).max(1);
    candidates
        .iter()
        .map(|c| (distance(word, c), *c))
        .filter(|(d, _)| *d <= limit)
        .min_by_key(|(d, _)| *d)
        .map(|(_, c)| c)
}

/// Levenshtein distance, case-insensitive, with `_` and `-` equal.
fn distance(a: &str, b: &str) -> usize {
    let norm = |c: char| {
        if c == '_' {
            '-'
        } else {
            c.to_ascii_lowercase()
        }
    };
    let a: Vec<char> = a.chars().map(norm).collect();
    let b: Vec<char> = b.chars().map(norm).collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut row = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            row.push((prev[j] + cost).min(prev[j + 1] + 1).min(row[j] + 1));
        }
        prev = row;
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_keeps_no_break_spaces() {
        assert_eq!(
            plain("  pp.\u{a0}891–921,\n  1905 "),
            "pp.\u{a0}891–921, 1905"
        );
    }

    #[test]
    fn suggestions_are_close_names() {
        assert_eq!(suggest("iee", &["apa", "ieee"]), Some("ieee"));
        assert_eq!(suggest("harvard", &["apa", "ieee"]), None);
    }
}
