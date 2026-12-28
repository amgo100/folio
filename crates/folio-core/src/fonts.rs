//! The font stage (SPEC §2.4, §2.5): which faces a project can use, whether
//! they pin its output, fallback, and the checks a build makes of the fonts
//! its text is set in.
//!
//! - **Faces** ([`fonts()`]): the project's font directory, those of its
//!   packages ([`package_fonts`]), the bundled families, the font cache's
//!   files for `folio.lock`, and the faces installed on the machine. Each
//!   face records what pins it ([`Pin`]): the project, a package, the
//!   compiler version, or a lock by hash. A system face that the lockfile
//!   does not lock pins nothing.
//! - **Locking**: every `[[font]]` of `folio.lock` must be found with the
//!   hash it is locked by. A missing locked font, or one whose file has a
//!   different hash, is an error at its entry.
//! - **Lookup and fallback** ([`Fonts::select`], [`Fonts::resolve`]): a
//!   family is looked up among pinned faces first, and among unpinned
//!   system faces only when no pinned face has it. Text is split into runs
//!   of one script, and each run is set in the first font of the `font`
//!   chain that has all its characters, or character by character in the
//!   first that has each.
//! - **Checks** ([`check_fonts`]), of the segments the text stage sets, so
//!   of every character a build draws: a family that no face has is a warning;
//!   a character that no font of the chain has is an error, never a silent
//!   empty box; an unpinned system font is allowed in watch mode, a warning
//!   in a build and an error in a CI build or with strict formatting; italic
//!   or bold text set in a face that is neither is a warning, and an error
//!   where an unpinned font is; and a font whose licence forbids embedding
//!   is an error in a PDF build.
//!
//! The fonts are inputs of the query database ([`Project`]); the files are
//! parsed once per process ([`FontFile::faces`]), so every compile and every
//! revision shares them.

use crate::style::builtin_id;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{Target, Value};
use folio_fonts::{
    FaceKey, Font, FontBook, FontData, FontFile, FontOrigin, FontStyle, FontVariant,
    PROJECT_FONT_DIR, SystemFont, is_font_path,
};
use folio_syntax::{DiagSpan, Span};
use folio_text::SegmentKind;

use crate::db::{Build, BuildMode, DataFile, Db, FileKind, Project, data_file, report_read};
use crate::diag::{self, Diagnostic};
use crate::locate::Location;
use crate::package::{package_root, served_root};
use crate::pipeline::step_styled;
use crate::project::{ComponentSource, FormattingMode, LockedFont, ProjectPath};
use crate::style::{ComputedStyle, Properties};
use crate::text::{CollectedParagraph, collect_text};

/// What pins a face, so that a build with it gives the same output on
/// another machine (SPEC §2.4).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum Pin {
    /// It is bundled with the compiler, which the project pins.
    Bundled,
    /// It is in the project's font directory.
    Project,
    /// It is in the font directory of a package the project declares, which
    /// `folio.lock` pins by the hash of its files.
    Package,
    /// `folio.lock` locks it by the hash of its file.
    Locked,
    /// Nothing: it is a system font that `folio.lock` does not lock.
    Unpinned,
}

/// A face a project can use.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Face {
    /// Where its file is.
    pub origin: FontOrigin,
    /// Its family, as stylesheets name it.
    pub family: EcoString,
    /// Its PostScript name.
    pub postscript_name: EcoString,
    /// What pins it.
    pub pin: Pin,
    source: Source,
}

#[derive(Debug, Clone, Eq, PartialEq, Hash)]
enum Source {
    Loaded(Font),
    /// A system face, read on first use.
    System(SystemFace),
}

impl Face {
    /// The face, read from its file if it is a system face that the world
    /// has not read yet. `None` when the file cannot be read.
    pub fn font(&self) -> Option<Font> {
        match &self.source {
            Source::Loaded(font) => Some(font.clone()),
            // A failed read is kept too, so that every query of a build
            // agrees on the face.
            Source::System(system) => system.read.get_or_init(|| system.font.load().ok()).clone(),
        }
    }
}

/// A system face and what reading its file gave, once it has been read.
#[derive(Debug, Clone)]
struct SystemFace {
    font: SystemFont,
    read: Arc<OnceLock<Option<Font>>>,
}

/// Equal when the faces are and they share what reading them gave, as the
/// faces of one [`SystemFaces`] do; a face of the store that replaced it is
/// not equal, so the queries that hold it are not kept.
impl PartialEq for SystemFace {
    fn eq(&self, other: &Self) -> bool {
        self.font == other.font && Arc::ptr_eq(&self.read, &other.read)
    }
}

impl Eq for SystemFace {}

impl Hash for SystemFace {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.font.hash(state);
    }
}

/// What a world has read of the system faces its documents use: each face's
/// file is read at most once, on first use, and a failed read is kept too, and every query and every
/// revision sees what that read gave, until the host sets the system fonts
/// again. A file that changes on disk meanwhile therefore cannot make two
/// queries of one build disagree; reading it is not a tracked input.
#[derive(Default)]
pub struct SystemFaces {
    read: Mutex<HashMap<SystemFont, Arc<OnceLock<Option<Font>>>>>,
}

impl SystemFaces {
    /// The cell that holds what reading a face gave.
    fn cell(&self, font: &SystemFont) -> Arc<OnceLock<Option<Font>>> {
        let mut read = self.read.lock().unwrap_or_else(PoisonError::into_inner);
        read.entry(font.clone()).or_default().clone()
    }

    /// The number of faces that have been asked for.
    pub fn len(&self) -> usize {
        self.read
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// Whether no face has been asked for.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl std::fmt::Debug for SystemFaces {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SystemFaces")
            .field("faces", &self.len())
            .finish()
    }
}

/// The faces a project can use, indexed by family.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Fonts {
    faces: EcoVec<Face>,
    /// Pinned faces, by their index in the book.
    pinned: FontBook,
    pinned_faces: Vec<usize>,
    /// Unpinned system faces.
    system: FontBook,
    system_faces: Vec<usize>,
    /// The faces `folio.lock` locks, then the unpinned system faces: what a
    /// family that nothing else pins has on this machine.
    installed: FontBook,
    installed_faces: Vec<usize>,
}

/// One run of text set in one face, or in none when no font of the chain
/// has its characters.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct FontRun {
    /// The run's byte range in the text.
    pub range: Range<usize>,
    /// The index of its face in [`Fonts::faces`].
    pub face: Option<usize>,
}

impl Fonts {
    /// Every face: the project's, its packages', bundled, locked, then
    /// unpinned system faces.
    pub fn faces(&self) -> &[Face] {
        &self.faces
    }

    /// Whether any face has a family name, compared without regard to case.
    pub fn contains_family(&self, family: &str) -> bool {
        self.pinned.contains_family(family) || self.system.contains_family(family)
    }

    /// The face of a family closest to a variant, as an index into
    /// [`Self::faces`]. Pinned faces are preferred: a system face is chosen
    /// only for a family no pinned face has.
    pub fn select(&self, family: &str, variant: FontVariant) -> Option<usize> {
        if let Some(i) = self.pinned.select(family, variant) {
            return Some(self.pinned_faces[i]);
        }
        self.system
            .select(family, variant)
            .map(|i| self.system_faces[i])
    }

    /// The faces formulas set with a `math-font` chain are set in (SPEC
    /// §8.2): that of its first available family, else New Computer Modern
    /// Math, and for bold formulas also the family's bold face where it has
    /// one, beside the regular one, which sets equation numbers and formulas
    /// the bold face lacks a sign of.
    pub(crate) fn math_faces(&self, families: &[EcoString], bold: bool) -> Vec<usize> {
        let found = chosen_family(self, families).or_else(|| {
            let face = self.select(MATH_FONT, FontVariant::default())?;
            Some((face, MATH_FONT.into()))
        });
        let Some((face, family)) = found else {
            return Vec::new();
        };
        let heavy = bold.then(|| self.bold_math_face(&family, face)).flatten();
        [face].into_iter().chain(heavy).collect()
    }

    /// The upright bold face of a math family whose regular face is
    /// `regular`, where it has one that sets maths as well: bold formulas are
    /// set in it, every sign of them bold (SPEC §8.2, D-2056-1).
    pub(crate) fn bold_math_face(&self, family: &str, regular: usize) -> Option<usize> {
        self.bolder_math_face(self.select(family, BOLD_MATH), regular)
    }

    /// The face `found` for the bold of a math family, where it is bold and
    /// sets maths as well as the `regular` one.
    fn bolder_math_face(&self, found: Option<usize>, regular: usize) -> Option<usize> {
        let face = found.filter(|&face| face != regular)?;
        let info = |face: usize| Some(self.faces[face].font()?.info().clone());
        let (heavy, regular) = (info(face)?, info(regular)?);
        let fits = heavy.variant.weight >= BOLD
            && heavy.variant.style == FontStyle::Normal
            && heavy.math >= regular.math;
        fits.then_some(face)
    }

    /// The face [`Self::select`] would give if `folio.lock` did not lock the
    /// family: where that is a locked face, the closest of the locked and
    /// the unpinned system faces, a locked one where two are equally close.
    /// `folio fonts lock` locks it, so that a family locked with one face
    /// gets the others a document comes to need (#2055).
    pub fn select_unlocked(&self, family: &str, variant: FontVariant) -> Option<usize> {
        let chosen = self.select(family, variant)?;
        if self.faces[chosen].pin != Pin::Locked {
            return Some(chosen);
        }
        self.select_installed(family, variant)
    }

    /// The closest of the locked and the unpinned system faces of a family.
    fn select_installed(&self, family: &str, variant: FontVariant) -> Option<usize> {
        self.installed
            .select(family, variant)
            .map(|i| self.installed_faces[i])
    }

    /// Adds a face, after those looked up before it.
    fn push(&mut self, key: &FaceKey, face: Face) {
        let index = self.faces.len();
        if face.pin == Pin::Unpinned {
            self.system.push(key);
            self.system_faces.push(index);
        } else {
            self.pinned.push(key);
            self.pinned_faces.push(index);
        }
        if matches!(face.pin, Pin::Locked | Pin::Unpinned) {
            self.installed.push(key);
            self.installed_faces.push(index);
        }
        self.faces.push(face);
    }

    /// Every face that has a family name, among all the names a face has, as
    /// indices into [`Self::faces`], in order.
    pub fn family(&self, family: &str) -> Vec<usize> {
        let pinned = self.pinned.family(family).iter();
        let system = self.system.family(family).iter();
        pinned
            .map(|&i| self.pinned_faces[i])
            .chain(system.map(|&i| self.system_faces[i]))
            .collect()
    }

    /// The family names faces have, in the case the fonts write them.
    pub fn family_names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.faces.iter().map(|f| f.family.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        names
    }

    /// Splits text into runs set in one face each (SPEC §2.5). Each cluster
    /// is set in the first face of `chain` that has all its characters, so
    /// only the characters the first face lacks take a later one; clusters
    /// set in one face join in one run. A cluster is a character with the
    /// combining marks and invisible joiners after it, or, in a script
    /// whose letters join or combine (all but Latin, Greek, Cyrillic,
    /// Armenian, Georgian, the Han ideographs, kana, Bopomofo and Yi), a
    /// word of that script. A cluster no face has
    /// whole is set in the first face that has all its characters any face
    /// has, and the characters that face lacks each in the first face that
    /// has it. Whitespace and invisible formatting characters need no glyph:
    /// they take the face of the clusters around them, and between two
    /// faces the one earlier in the chain. `chain` holds indices into
    /// [`Self::faces`]; text no face has is a run with none.
    pub fn resolve(&self, chain: &[usize], text: &str) -> Vec<FontRun> {
        let fonts: Vec<Option<Font>> = chain.iter().map(|&i| self.faces[i].font()).collect();
        runs_in(&fonts, text)
            .into_iter()
            .map(|(range, k)| FontRun {
                range,
                face: k.map(|k| chain[k]),
            })
            .collect()
    }

    /// [`Self::resolve`], memoised in `cache` by the fonts of the chain and
    /// the text: an edit resolves again only the text it changed (#409).
    pub fn resolve_cached(&self, cache: &RunCache, chain: &[usize], text: &str) -> Vec<FontRun> {
        let key = RunKey {
            fonts: chain.iter().map(|&i| self.faces[i].font()).collect(),
            text: text.into(),
        };
        let now = cache.clock.load(Ordering::Relaxed);
        let found = lock(&cache.entries).get_mut(&key).map(|(runs, used)| {
            *used = now;
            runs.clone()
        });
        let runs = found.unwrap_or_else(|| {
            let runs: Arc<[(Range<usize>, Option<usize>)]> = runs_in(&key.fonts, text).into();
            lock(&cache.entries).insert(key, (runs.clone(), now));
            runs
        });
        runs.iter()
            .map(|(range, k)| FontRun {
                range: range.clone(),
                face: k.map(|k| chain[k]),
            })
            .collect()
    }
}

/// Font runs memoised by the fonts they choose among and the text
/// ([`Fonts::resolve_cached`]), shared by every handle of the database.
/// Resolving is a pure function of its key, so the cache holds no state
/// that queries could observe besides its results. Runs not asked for in
/// 256 calls of [`RunCache::tick`], one for each build's collection of
/// text, are forgotten at the next check, every 32 calls: a project of
/// many variants and targets collects its text several dozen times per
/// edit.
#[derive(Debug, Default)]
pub struct RunCache {
    entries: Mutex<crate::hash::FastMap<RunKey, (RunsAt, u64)>>,
    clock: AtomicU64,
}

/// Runs by their byte range and the position in the chain of their font.
type RunsAt = Arc<[(Range<usize>, Option<usize>)]>;

/// How many ticks a run may go unused before the cache forgets it.
const RUN_MAX_AGE: u64 = 256;

/// The key of [`RunCache`]: the fonts of a chain, in order, and the text.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
struct RunKey {
    fonts: Vec<Option<Font>>,
    text: EcoString,
}

impl RunCache {
    /// Advances the cache's clock, once for each collection of a build's
    /// text, and every 32nd tick forgets the runs not asked for lately.
    pub fn tick(&self) {
        let now = self.clock.fetch_add(1, Ordering::Relaxed) + 1;
        if now.is_multiple_of(32) {
            lock(&self.entries).retain(|_, (_, used)| *used + RUN_MAX_AGE >= now);
        }
    }

    /// The number of texts it holds runs for.
    pub fn len(&self) -> usize {
        lock(&self.entries).len()
    }

    /// Whether it holds no runs.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Splits text into runs set in one font each, as [`Fonts::resolve`]
/// does, with each run's font as its position in `fonts`.
fn runs_in(fonts: &[Option<Font>], text: &str) -> Vec<(Range<usize>, Option<usize>)> {
    use folio_text::Script;
    let has = |k: usize, c: char| fonts[k].as_ref().is_some_and(|f| f.has_char(c));
    // Most text is set in the first font alone, which every cluster is
    // looked for in first and which gaps take from those around them.
    if !text.is_empty() && !fonts.is_empty() && text.chars().all(|c| has(0, c) || ignorable(c)) {
        return vec![(0..text.len(), Some(0))];
    }
    // The clusters, and the stretches of ignorable characters between
    // them, whose font is chosen from the clusters around them.
    let mut units: Vec<(Range<usize>, Unit)> = Vec::new();
    for (i, c) in text.char_indices() {
        let end = i + c.len_utf8();
        let script = Script::from(c);
        let word = (!simple_script(script)).then_some(script);
        match units.last_mut() {
            // A combining mark, or an invisible joiner or selector, stays
            // in the cluster of the character before it.
            Some((range, Unit::Cluster(_))) if script == Script::Inherited => range.end = end,
            // So do the character after a zero-width joiner, an emoji
            // modifier, and the second of a pair of regional indicators.
            Some((range, Unit::Cluster(_))) if continues(&text[range.clone()], c) => {
                range.end = end
            }
            // And a tatweel, which stretches the joining of a word.
            Some((range, Unit::Cluster(Some(_)))) if c == '\u{640}' => range.end = end,
            // So does a letter of a word in a script whose letters join or
            // combine.
            Some((range, Unit::Cluster(Some(s)))) if word == Some(*s) => range.end = end,
            Some((range, Unit::Gap)) if ignorable(c) => range.end = end,
            _ if ignorable(c) => units.push((i..end, Unit::Gap)),
            _ => units.push((i..end, Unit::Cluster(word))),
        }
    }
    let first_with = |c: char| (0..fonts.len()).find(|&k| has(k, c));
    // Each cluster in the first font that has all its characters; one that
    // no font has whole, character by character, so that only what no font
    // has goes without. Gaps have no font yet.
    let mut faces: Vec<(Range<usize>, Option<Option<usize>>)> = Vec::new();
    for (range, unit) in units {
        if unit == Unit::Gap {
            faces.push((range, None));
            continue;
        }
        let chars = || text[range.clone()].chars().filter(|&c| !ignorable(c));
        if let Some(k) = (0..fonts.len()).find(|&k| chars().all(|c| has(k, c))) {
            faces.push((range, Some(Some(k))));
            continue;
        }
        // The first font that has every character some font has; only the
        // characters it lacks take another, so that a word changes font as
        // little as it can. Invisible characters stay with the character
        // before them.
        let best =
            (0..fonts.len()).find(|&k| chars().all(|c| has(k, c) || first_with(c).is_none()));
        let mut start = range.start;
        let mut face = None;
        for (i, c) in text[range.clone()].char_indices() {
            let i = range.start + i;
            if ignorable(c) {
                continue;
            }
            let here = best.filter(|&k| has(k, c)).or_else(|| first_with(c));
            if i > start && here != face {
                faces.push((start..i, Some(face)));
                start = i;
            }
            face = here;
        }
        faces.push((start..range.end, Some(face)));
    }
    if faces.iter().all(|(_, face)| face.is_none()) {
        // Nothing that needs a glyph: all of it in the first font, if any.
        return if text.is_empty() {
            Vec::new()
        } else {
            vec![(0..text.len(), (!fonts.is_empty()).then_some(0))]
        };
    }
    let mut out: Vec<(Range<usize>, Option<usize>)> = Vec::new();
    let mut push = |range: Range<usize>, face: Option<usize>| match out.last_mut() {
        Some((last, at)) if *at == face && last.end == range.start => last.end = range.end,
        _ => out.push((range, face)),
    };
    for (n, (range, face)) in faces.iter().enumerate() {
        let face = face.unwrap_or_else(|| {
            // A gap takes the font of the clusters around it; between two
            // fonts, the one earlier in the chain, so that the spaces
            // around a symbol set in a fallback stay in the main font.
            let before = faces[..n].iter().rev().find_map(|(_, f)| *f);
            let after = faces[n + 1..].iter().find_map(|(_, f)| *f);
            match (before, after) {
                (Some(a), Some(b)) => earlier(a, b),
                (Some(f), None) | (None, Some(f)) => f,
                (None, None) => None,
            }
        });
        push(range.clone(), face);
    }
    out
}

/// What a stretch of text is to font fallback.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Unit {
    /// A character with the combining marks and invisible joiners after
    /// it, set in one font; in a script whose letters join or combine, a
    /// word of that script, with the script.
    Cluster(Option<folio_text::Script>),
    /// Whitespace and invisible formatting characters, which need no
    /// glyph.
    Gap,
}

/// Whether the letters of a script are shaped one by one, so that a font
/// may change between two of them without breaking a word's shape: Latin,
/// Greek, Cyrillic, Armenian, Georgian, the Han ideographs, kana, Bopomofo
/// and Yi, and characters of no script (symbols, punctuation, digits). Letters of other scripts join (Arabic),
/// form conjuncts and take marks of their own (Devanagari, Hebrew points,
/// Thai) or compose syllables (Hangul jamo), so a word of them is set in
/// one font.
fn simple_script(script: folio_text::Script) -> bool {
    use folio_text::Script;
    matches!(
        script,
        Script::Latin
            | Script::Greek
            | Script::Cyrillic
            | Script::Armenian
            | Script::Georgian
            | Script::Han
            | Script::Hiragana
            | Script::Katakana
            | Script::Bopomofo
            | Script::Yi
            | Script::Common
            | Script::Inherited
            | Script::Unknown
    )
}

/// Whether a character continues the cluster before it although it is
/// a character of its own: the character after a zero-width joiner, an
/// emoji modifier, or the second of a pair of regional indicators.
fn continues(cluster: &str, c: char) -> bool {
    let regional = |c: char| matches!(c, '\u{1F1E6}'..='\u{1F1FF}');
    cluster.ends_with('\u{200D}')
        || matches!(c, '\u{1F3FB}'..='\u{1F3FF}')
        || (regional(c) && cluster.chars().count() == 1 && cluster.chars().all(regional))
}

/// Of two fonts by their position in a chain, the earlier; none, for text
/// no font has, comes last.
fn earlier(a: Option<usize>, b: Option<usize>) -> Option<usize> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(f), None) | (None, Some(f)) => Some(f),
        (None, None) => None,
    }
}

/// Whether a character is drawn without a glyph of its own: whitespace,
/// controls and invisible formatting characters.
pub(crate) fn ignorable(c: char) -> bool {
    c.is_whitespace()
        || c.is_control()
        || matches!(
            c,
            '\u{AD}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FEFF}'
                | '\u{E0100}'..='\u{E01EF}'
        )
}

/// A face found in a file, before the lockfile is checked.
struct Candidate {
    file: FontFile,
    font: Font,
    pin: Pin,
    /// The package that carries it, by its place in the declarations.
    package: Option<usize>,
}

/// The font files a package carries: those in its `fonts` directory and the
/// directories under it, in the order of their paths (SPEC §2.5, D-2045-1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PackageFonts {
    /// The package's name, where the project declares it.
    pub name: crate::project::Spanned<crate::project::ComponentName>,
    /// Its font files.
    pub files: EcoVec<FontFile>,
}

/// The fonts of the packages a project declares, by path or served by the
/// host, in declaration order, without those that carry none. The files are
/// data files of the world under the package's root, as its others are, so
/// every host that reads a package has them, and the package's hash in
/// `folio.lock` covers them.
#[salsa::tracked(returns(ref))]
pub fn package_fonts(db: &dyn Db, project: Project) -> EcoVec<PackageFonts> {
    let files = project.files(db);
    let mut out = EcoVec::new();
    for decl in &project.manifest(db).components.declared {
        // A native component of the name stands for the package.
        if project.components(db).get(decl.name.v.as_str()).is_some() {
            continue;
        }
        let root = match &decl.source {
            ComponentSource::Path(path) => package_root(&decl.name.v, &path.v),
            ComponentSource::Version(_) => served_root(&decl.name.v),
        };
        let Some(root) = root else { continue };
        let dir = eco_format!("{}/{PROJECT_FONT_DIR}/", root.as_str());
        let mut paths: Vec<&ProjectPath> = files
            .keys()
            .filter(|path| path.as_str().starts_with(dir.as_str()) && is_font_path(path.as_str()))
            .collect();
        paths.sort_by_key(|path| path.as_str());
        let fonts: EcoVec<FontFile> = paths
            .into_iter()
            .filter_map(|path| {
                report_read(db, path.clone(), FileKind::Data);
                data_file(db, project, path.clone())
            })
            .map(|file| package_font(db, file).clone())
            .collect();
        if !fonts.is_empty() {
            out.push(PackageFonts {
                name: decl.name.clone(),
                files: fonts,
            });
        }
    }
    out
}

/// A data file of a package as a font file, made once while its contents
/// stay the same, so that its faces are parsed once.
#[salsa::tracked]
fn package_font(db: &dyn Db, file: DataFile) -> FontFile {
    FontFile::new(
        FontOrigin::Package(file.path(db).as_str().into()),
        FontData::from_owner(file.bytes(db).clone()),
    )
}

/// Warns where two packages carry the same face, of one family, weight,
/// style and width, in different files: the one declared first is used.
/// Nothing is said where the project's own fonts have the face, which then
/// is used and settles it.
fn check_shared(db: &dyn Db, packages: &[PackageFonts], candidates: &[Candidate]) {
    let key = |c: &Candidate| {
        let info = c.font.info();
        (info.family.to_lowercase(), info.variant)
    };
    let mut first: HashMap<_, &Candidate> = HashMap::new();
    let mut said: HashSet<(usize, usize, EcoString)> = HashSet::new();
    for candidate in candidates {
        let Some(package) = candidate.package else {
            if candidate.pin == Pin::Project {
                first.entry(key(candidate)).or_insert(candidate);
            }
            continue;
        };
        let used = *first.entry(key(candidate)).or_insert(candidate);
        let Some(by) = used.package.filter(|&by| by != package) else {
            continue;
        };
        if used.file.data() == candidate.file.data()
            || !said.insert((by, package, key(candidate).0))
        {
            continue;
        }
        let info = candidate.font.info();
        diag::report(
            db,
            Diagnostic::warning(
                packages[package].name.span,
                eco_format!(
                    "packages `{}` and `{}` carry different files of the font family `{}`",
                    packages[by].name.v,
                    packages[package].name.v,
                    info.family
                ),
            )
            .with_code("font-clash")
            .with_related(
                packages[by].name.span,
                "its files are used where both have a face",
            )
            .with_hint(
                "declare the package whose files you want first, or put them in the project's \
                 `fonts` directory",
            ),
        );
    }
}

/// The faces a project can use. Reports the files that hold no font and
/// the fonts of `folio.lock` that are missing or do not have their locked
/// hash.
#[salsa::tracked(returns(ref))]
pub fn fonts(db: &dyn Db, project: Project) -> Fonts {
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut add = |file: &FontFile, package: Option<usize>| {
        let pin = match file.origin() {
            FontOrigin::Bundled(_) => Pin::Bundled,
            FontOrigin::Project(_) => Pin::Project,
            FontOrigin::Package(_) => Pin::Package,
            // Pinned only once the lockfile is found to lock them.
            FontOrigin::Cache | FontOrigin::System(_) => Pin::Unpinned,
        };
        match file.faces() {
            Ok(faces) => candidates.extend(faces.iter().map(|font| Candidate {
                file: file.clone(),
                font: font.clone(),
                pin,
                package,
            })),
            Err(error) => diag::report(
                db,
                Diagnostic::warning(
                    DiagSpan::detached(),
                    eco_format!("{} is not used: {error}", file.origin()),
                ),
            ),
        }
    };
    // Among equally close faces the first is chosen, so this is the order
    // of precedence (D-2045-1).
    let packages = package_fonts(db, project);
    let own = |file: &&FontFile| matches!(file.origin(), FontOrigin::Project(_));
    for file in project.fonts(db).iter().filter(own) {
        add(file, None);
    }
    for (i, package) in packages.iter().enumerate() {
        for file in &package.files {
            add(file, Some(i));
        }
    }
    for file in project.bundled_fonts(db) {
        add(file, None);
    }
    for file in project.fonts(db).iter().filter(|file| !own(file)) {
        add(file, None);
    }
    check_shared(db, packages, &candidates);

    let system = project.system_fonts(db);
    let mut taken = vec![false; system.len()];
    for locked in &project.lockfile(db).fonts {
        check_locked(db, locked, &mut candidates, system, &mut taken);
    }

    let mut out = Fonts::default();
    for candidate in candidates {
        // A cache file that no lock asks for is not the project's.
        if candidate.pin == Pin::Unpinned && candidate.file.origin() == &FontOrigin::Cache {
            continue;
        }
        let info = candidate.font.info();
        let face = Face {
            origin: candidate.file.origin().clone(),
            family: info.family.clone(),
            postscript_name: info.postscript_name.clone(),
            pin: candidate.pin,
            source: Source::Loaded(candidate.font.clone()),
        };
        out.push(&FaceKey::from(info), face);
    }
    for (font, _) in system.iter().zip(&taken).filter(|(_, taken)| !**taken) {
        let face = Face {
            origin: FontOrigin::System(font.path.clone()),
            family: font.key.families.first().cloned().unwrap_or_default(),
            postscript_name: font.postscript_name.clone(),
            pin: Pin::Unpinned,
            source: Source::System(SystemFace {
                font: font.clone(),
                read: db.system_faces().cell(font),
            }),
        };
        out.push(&font.key, face);
    }
    out
}

/// Finds the face a `[[font]]` of `folio.lock` locks and marks it locked,
/// or reports why it is missing.
fn check_locked(
    db: &dyn Db,
    locked: &LockedFont,
    candidates: &mut Vec<Candidate>,
    system: &[SystemFont],
    taken: &mut [bool],
) {
    let name = &locked.postscript_name.v;
    let want = locked.hash.v.0;
    // Files that have the face, but with another hash.
    let mut changed: Vec<(FontOrigin, folio_fonts::FontHash)> = Vec::new();
    let mut found = false;
    for candidate in candidates.iter_mut() {
        if candidate.font.info().postscript_name != *name {
            continue;
        }
        let hash = candidate.file.hash();
        if hash.0 == want {
            found = true;
            if candidate.pin == Pin::Unpinned {
                candidate.pin = Pin::Locked;
            }
        } else {
            changed.push((candidate.file.origin().clone(), hash));
        }
    }
    if !found {
        // A locked system font: read the files of the faces of that name.
        for (i, font) in system.iter().enumerate() {
            if font.postscript_name != *name {
                continue;
            }
            let Ok(file) = font.file() else { continue };
            let hash = file.hash();
            if hash.0 != want {
                changed.push((file.origin().clone(), hash));
                continue;
            }
            if let Ok(face) = font.load() {
                taken[i] = true;
                found = true;
                candidates.push(Candidate {
                    file,
                    font: face,
                    pin: Pin::Locked,
                    package: None,
                });
                break;
            }
        }
    }
    if found {
        return;
    }
    let diagnostic = match changed.first() {
        Some((origin, hash)) => Diagnostic::error(
            locked.hash.span,
            eco_format!("the font `{name}` does not have the hash it is locked by"),
        )
        .with_hint(eco_format!(
            "`folio.lock` locks {}, but {origin} has {hash}",
            locked.hash.v
        ))
        .with_hint(if *origin == FontOrigin::Cache {
            // The cache finds a file by the hash it is locked by, so
            // locking the other hash would not find it.
            eco_format!(
                "the font cache file `fonts/{}` in {CACHE_DIR} holds another file: \
                 replace it with the locked file, or delete it",
                folio_fonts::FontHash(want).hex()
            )
        } else if matches!(origin, FontOrigin::System(_)) {
            "the file changed since it was locked: restore the locked file, or lock the \
             installed one with `folio fonts lock --update`"
                .into()
        } else {
            "the file changed since it was locked: restore the locked file, or lock the new one"
                .into()
        }),
        None => Diagnostic::error(
            locked.postscript_name.span,
            eco_format!(
                "the locked font `{name}` (family `{}`) is not available",
                locked.family.v
            ),
        )
        .with_hint(eco_format!(
            "put its file in the project's `fonts` directory, or copy it into the font cache \
             as `fonts/{}` in {CACHE_DIR}; `folio fonts lock`, run on a machine that has the \
             font, stores it there",
            folio_fonts::FontHash(locked.hash.v.0).hex()
        )),
    };
    diag::report(db, diagnostic);
}

/// Where the font cache is, for hints that say where to put a file: its
/// directory is `fonts` in this one (`folio_fonts::cache_root`).
const CACHE_DIR: &str = "Folio's cache directory (`$FOLIO_CACHE_DIR`, by default `folio` in the user's cache directory)";

/// The fonts a node's text asks for: the family chain and the variant.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(crate) struct Request {
    pub(crate) families: EcoVec<EcoString>,
    pub(crate) variant: FontVariant,
}

impl Request {
    pub(crate) fn of(style: &ComputedStyle, props: &Properties) -> Self {
        let families = match style.value(props, builtin_id!("font")) {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|v| match v {
                    Value::Str(s) => Some(s.clone()),
                    _ => None,
                })
                .collect(),
            Some(Value::Str(s)) => EcoVec::from([s.clone()]),
            _ => EcoVec::new(),
        };
        let weight = match style.value(props, builtin_id!("font-weight")) {
            Some(Value::Int(n)) => u16::try_from((*n).clamp(1, 1000)).unwrap_or(400),
            Some(Value::Keyword(k)) if k.as_str() == "bold" => 700,
            _ => 400,
        };
        let style = match style.value(props, builtin_id!("font-style")) {
            Some(Value::Keyword(k)) if k.as_str() == "italic" => FontStyle::Italic,
            Some(Value::Keyword(k)) if k.as_str() == "oblique" => FontStyle::Oblique,
            _ => FontStyle::Normal,
        };
        Self {
            families,
            variant: FontVariant {
                weight,
                style,
                stretch: 1000,
            },
        }
    }
}

/// Checks the fonts a build's text is set in: reports families that no
/// face has, characters that no font of their chain has, unpinned system
/// fonts as the build mode says, and fonts that forbid embedding in a PDF.
///
/// It reads the segments of the text stage ([`collect_text`]), so it sees every
/// character the build sets, whatever made it: markup's text, the text of
/// `raw`, a link's destination shown as text, the quotation marks of the
/// text's language.
#[salsa::tracked]
pub fn check_fonts(db: &dyn Db, build: Build<'_>) {
    let project = build.project(db);
    let Some(styled) = step_styled(db, build) else {
        return;
    };
    let Some(text) = collect_text(db, build) else {
        return;
    };
    let fonts = fonts(db, project);
    let props = &styled.properties;
    let strict = project.manifest(db).formatting.mode.v == FormattingMode::Strict;
    let mode = *project.mode(db);
    let pdf = build.target(db) == Target::Pdf;

    let mut chains: crate::hash::FastMap<Request, EcoVec<usize>> = crate::hash::FastMap::default();
    let mut unknown: HashSet<EcoString> = HashSet::new();
    // The requests whose families were checked, and the faces.
    let mut checked: HashSet<Request> = HashSet::new();
    let mut used: HashSet<usize> = HashSet::new();
    let mut plain: HashSet<(usize, Lost)> = HashSet::new();
    // Requests and faces met only at segments of spaces and invisible
    // characters so far, with where. They are checked there only if no
    // text with a glyph to draw asks for them, so a diagnostic points at
    // text rather than at a blank where it can.
    let mut blank_requests: Vec<(Request, (Span, Location))> = Vec::new();
    let mut blank_faces: Vec<(usize, Span)> = Vec::new();
    let mut check_request =
        |request: &Request, chain: &[usize], (span, location): (Span, Location)| {
            for family in &request.families {
                if fonts.select(family, request.variant).is_none()
                    && unknown.insert(family.to_lowercase())
                {
                    report_unknown(db, build, fonts, family, span, location);
                }
            }
            if chain.is_empty() {
                report_no_chain(db, request, span);
            }
        };
    // The words in the boxes of missing images (SPEC §7.2): descriptions,
    // which nothing sets once the image is there. A character no font has
    // is no fault in them.
    let placeholders: HashSet<usize> = text
        .paragraphs
        .iter()
        .flat_map(|p| &p.objects)
        .filter_map(|o| o.placeholder.as_ref())
        .map(|p| p.paragraph)
        .collect();
    for (index, paragraph) in text.paragraphs.iter().enumerate() {
        let string = paragraph.paragraph.text.as_str();
        let segments = &paragraph.paragraph.segments;
        // The characters no font has, by chain and by the source node they
        // are the text of, in order.
        let mut missing: Vec<(EcoVec<usize>, Span, Vec<char>)> = Vec::new();
        let mut groups: HashMap<(EcoVec<usize>, Span), usize> = HashMap::new();
        for (segment, info) in segments.iter().zip(&paragraph.segments) {
            if !matches!(segment.kind, SegmentKind::Text { .. }) {
                continue;
            }
            let range = segment.range.clone();
            let span = || segment_span(paragraph, string, range.clone());
            let place = || segment_place(paragraph, string, range.clone());
            let request = Request::of(&info.style, props);
            let chain = chains
                .entry(request.clone())
                .or_insert_with(|| {
                    request
                        .families
                        .iter()
                        .filter_map(|family| fonts.select(family, request.variant))
                        .collect()
                })
                .clone();
            // Spaces need no glyph but are set in a face all the same,
            // which gives their width; without one, layout drops them.
            let visible = string[range.clone()].chars().any(|c| !ignorable(c));
            if !checked.contains(&request) {
                if visible {
                    checked.insert(request.clone());
                    check_request(&request, &chain, place());
                } else if !blank_requests.iter().any(|(r, _)| *r == request) {
                    blank_requests.push((request.clone(), place()));
                }
            }
            if chain.is_empty() {
                continue;
            }
            if let Some(face) = info.face
                && let Some(lost) = lost_look(fonts, &request, &chain, face, &string[range.clone()])
                && plain.insert((face, lost))
            {
                report_lost_look(db, fonts, &request, face, lost, span(), mode, strict);
            }
            match info.face {
                Some(face) if !used.contains(&face) => {
                    if visible {
                        used.insert(face);
                        check_face(db, &fonts.faces[face], span(), mode, strict, pdf);
                    } else if !blank_faces.iter().any(|(f, _)| *f == face) {
                        blank_faces.push((face, span()));
                    }
                }
                Some(_) => {}
                None => {
                    for (i, c) in string[range.clone()].char_indices() {
                        if ignorable(c) {
                            continue;
                        }
                        let at = source_span(paragraph, range.start + i).unwrap_or(paragraph.span);
                        let group = *groups.entry((chain.clone(), at)).or_insert_with(|| {
                            missing.push((chain.clone(), at, Vec::new()));
                            missing.len() - 1
                        });
                        let chars = &mut missing[group].2;
                        if !chars.contains(&c) {
                            chars.push(c);
                        }
                    }
                }
            }
        }
        // Letters set in another case than written (D-1339-1) are shaped
        // in the face the written letters chose, which may lack them.
        for (segment, info) in segments.iter().zip(&paragraph.segments) {
            let (SegmentKind::Text { case, .. }, Some(face)) = (&segment.kind, info.face) else {
                continue;
            };
            if *case == folio_text::Case::AsWritten {
                continue;
            }
            let Some(font) = fonts.faces[face].font() else {
                continue;
            };
            let chain = &chains[&Request::of(&info.style, props)];
            let range = segment.range.clone();
            folio_text::case::map_range(string, range, *case, segment.lang.as_ref(), |c, at| {
                if ignorable(c) || font.has_char(c) {
                    return;
                }
                let at = source_span(paragraph, at).unwrap_or(paragraph.span);
                let group = *groups.entry((chain.clone(), at)).or_insert_with(|| {
                    missing.push((chain.clone(), at, Vec::new()));
                    missing.len() - 1
                });
                let chars = &mut missing[group].2;
                if !chars.contains(&c) {
                    chars.push(c);
                }
            });
        }
        if !placeholders.contains(&index) {
            for (chain, span, chars) in missing {
                report_missing(db, fonts, &chain, &chars, span);
            }
        }
    }
    for (request, place) in blank_requests {
        if !checked.contains(&request) {
            check_request(&request, &chains[&request], place);
        }
    }
    for (face, span) in blank_faces {
        if !used.contains(&face) {
            check_face(db, &fonts.faces[face], span, mode, strict, pdf);
        }
    }
    // The faces formulas are set in, each at the first formula set in it,
    // where Folio lays formulas out (SPEC §8.2): checked as the faces of
    // text are.
    if matches!(build.target(db), Target::Pdf | Target::Live) {
        for math in &text.maths {
            for face in fonts.math_faces(&math.settings.families, math.settings.bold) {
                if used.insert(face) {
                    check_face(db, &fonts.faces[face], math.span, mode, strict, pdf);
                }
            }
        }
    }
}

/// Checks the fonts a label of a page's backdrop is set in (SPEC §7.1), which
/// is no text of the document that [`check_fonts`] reads: the diagnostics
/// are those of text, at `span`, the label.
pub(crate) fn check_label(
    db: &dyn Db,
    build: Build<'_>,
    props: &Properties,
    text: &crate::text::Text,
    span: Span,
) {
    let project = build.project(db);
    let fonts = fonts(db, project);
    let strict = project.manifest(db).formatting.mode.v == FormattingMode::Strict;
    let mode = *project.mode(db);
    let pdf = build.target(db) == Target::Pdf;
    let mut checked: HashSet<Request> = HashSet::new();
    let mut used: HashSet<usize> = HashSet::new();
    let mut plain: HashSet<(usize, Lost)> = HashSet::new();
    for paragraph in &text.paragraphs {
        let written = &paragraph.shaped.paragraph;
        let mut missing: Vec<char> = Vec::new();
        let mut tried: EcoVec<usize> = EcoVec::new();
        for (segment, info) in written.segments.iter().zip(&paragraph.segments) {
            if !matches!(segment.kind, SegmentKind::Text { .. }) {
                continue;
            }
            let request = Request::of(&info.style, props);
            let chain: EcoVec<usize> = request
                .families
                .iter()
                .filter_map(|family| fonts.select(family, request.variant))
                .collect();
            if checked.insert(request.clone()) {
                for family in &request.families {
                    if fonts.select(family, request.variant).is_none() {
                        report_unknown(db, build, fonts, family, span, Location::DETACHED);
                    }
                }
                if chain.is_empty() {
                    report_no_chain(db, &request, span);
                }
            }
            if let Some(face) = info.face
                && let string = &written.text[segment.range.clone()]
                && let Some(lost) = lost_look(fonts, &request, &chain, face, string)
                && plain.insert((face, lost))
            {
                report_lost_look(db, fonts, &request, face, lost, span, mode, strict);
            }
            match info.face {
                Some(face) if used.insert(face) => {
                    check_face(db, &fonts.faces[face], span, mode, strict, pdf);
                }
                None if !chain.is_empty() => {
                    for c in written.text[segment.range.clone()].chars() {
                        if !ignorable(c) && !missing.contains(&c) {
                            missing.push(c);
                        }
                    }
                    tried = chain;
                }
                _ => {}
            }
        }
        // Letters set in another case than written, as in `check_fonts`.
        for (segment, info) in written.segments.iter().zip(&paragraph.segments) {
            let (SegmentKind::Text { case, .. }, Some(face)) = (&segment.kind, info.face) else {
                continue;
            };
            let Some(font) = fonts.faces[face].font() else {
                continue;
            };
            if *case == folio_text::Case::AsWritten {
                continue;
            }
            folio_text::case::map_range(
                &written.text,
                segment.range.clone(),
                *case,
                segment.lang.as_ref(),
                |c, _| {
                    if !ignorable(c) && !font.has_char(c) && !missing.contains(&c) {
                        missing.push(c);
                        tried = EcoVec::from([face]);
                    }
                },
            );
        }
        if !missing.is_empty() {
            report_missing(db, fonts, &tried, &missing, span);
        }
    }
}

/// Calls `f` with the text of each label of the backdrops of a build's page
/// masters (SPEC §7.1), those of the slides a handout shows among them, and
/// the properties its styles are read with: no text of the document holds
/// them.
fn for_each_backdrop_label(
    db: &dyn Db,
    build: Build<'_>,
    mut f: impl FnMut(&Properties, &crate::text::Text),
) {
    for build in [build, build.deck_of_handout(db)] {
        let Some(styled) = step_styled(db, build) else {
            continue;
        };
        let backdrops = styled.masters.iter().filter_map(|m| m.backdrop.clone());
        for backdrop in backdrops.collect::<HashSet<_>>() {
            let key = crate::text::PageBackdropKey::new(db, build, backdrop);
            let Some(backdrop) = crate::text::text_page_backdrop(db, key) else {
                continue;
            };
            let sets = backdrop.items.iter().filter_map(|item| item.label.as_ref());
            for set in sets.filter_map(|label| label.set.as_ref()) {
                f(&styled.properties, set);
            }
        }
    }
}

/// The faces, as indices into [`Fonts::faces`], that a build would set its
/// text, its formulas and the labels of its page backdrops in if
/// `folio.lock` locked none of their families
/// ([`Fonts::select_unlocked`]): what `folio fonts lock` locks. `None` when
/// the document could not be styled.
pub fn faces_to_lock(db: &dyn Db, build: Build<'_>) -> Option<BTreeSet<usize>> {
    let fonts = fonts(db, build.project(db));
    let styled = step_styled(db, build)?;
    let text = collect_text(db, build).as_ref()?;
    let mut out = BTreeSet::new();
    let mut add = |request: Request, text: &str| {
        let chain: Vec<usize> = request
            .families
            .iter()
            .filter_map(|family| fonts.select_unlocked(family, request.variant))
            .collect();
        let runs = fonts.resolve_cached(db.font_runs(), &chain, text);
        out.extend(runs.into_iter().filter_map(|run| run.face));
    };
    for paragraph in &text.paragraphs {
        let written = &paragraph.paragraph;
        for (segment, info) in written.segments.iter().zip(&paragraph.segments) {
            if matches!(segment.kind, SegmentKind::Text { .. }) {
                let request = Request::of(&info.style, &styled.properties);
                add(request, &written.text[segment.range.clone()]);
            }
        }
    }
    for_each_backdrop_label(db, build, |props, set| {
        for paragraph in &set.paragraphs {
            let written = &paragraph.shaped.paragraph;
            for (segment, info) in written.segments.iter().zip(&paragraph.segments) {
                if matches!(segment.kind, SegmentKind::Text { .. }) {
                    let request = Request::of(&info.style, props);
                    add(request, &written.text[segment.range.clone()]);
                }
            }
        }
    });
    // Formulas are set in the first available family of their `math-font`
    // chain, bold ones in its bold face, beside the regular one
    // ([`Fonts::math_faces`], SPEC §8.2).
    for math in &text.maths {
        let found = math.settings.families.iter().find_map(|family| {
            let face = fonts.select_unlocked(family, FontVariant::default())?;
            Some((family, face))
        });
        let Some((family, face)) = found else {
            continue;
        };
        out.insert(face);
        if math.settings.bold {
            let bold = fonts.select_unlocked(family, BOLD_MATH);
            out.extend(fonts.bolder_math_face(bold, face));
        }
    }
    Some(out)
}

/// The source whose text a byte of a paragraph's text is, if any. The
/// sources are in order and do not overlap.
fn source_at(paragraph: &CollectedParagraph, at: usize) -> Option<&crate::text::TextSource> {
    let sources = &paragraph.sources;
    let i = sources.partition_point(|s| s.range.end <= at);
    sources.get(i).filter(|s| s.range.contains(&at))
}

/// The source node whose text a byte of a paragraph's text is, if any.
fn source_span(paragraph: &CollectedParagraph, at: usize) -> Option<Span> {
    source_at(paragraph, at).map(|s| s.span)
}

/// Where to report a problem with a segment of a paragraph: the source of
/// its first character that has a glyph, else of its first character, else
/// the element whose content the paragraph is.
fn segment_span(paragraph: &CollectedParagraph, text: &str, range: Range<usize>) -> Span {
    segment_place(paragraph, text, range).0
}

/// [`segment_span`], with the location of the element whose text it is.
fn segment_place(
    paragraph: &CollectedParagraph,
    text: &str,
    range: Range<usize>,
) -> (Span, Location) {
    let found = text[range.clone()]
        .char_indices()
        .find(|&(_, c)| !ignorable(c))
        .and_then(|(i, _)| source_at(paragraph, range.start + i))
        .or_else(|| source_at(paragraph, range.start));
    match found {
        // Text of the paragraph's own element has no location of its own.
        Some(source) if source.location != Location::DETACHED => (source.span, source.location),
        Some(source) => (source.span, paragraph.location),
        None => (paragraph.span, paragraph.location),
    }
}

/// Reports a `font` chain of which no family is available, once per chain
/// rather than for every character set in it.
fn report_no_chain(db: &dyn Db, request: &Request, span: Span) {
    let names: Vec<String> = request.families.iter().map(|f| format!("`{f}`")).collect();
    let message = if names.is_empty() {
        EcoString::from("the text has no font: `font` names no family")
    } else {
        eco_format!(
            "no font of the `font` chain is available: {}",
            names.join(", ")
        )
    };
    diag::report(
        db,
        Diagnostic::error(span, message).with_hint(
            "name an available family in `font`, such as the bundled `New Computer Modern`",
        ),
    );
}

fn report_unknown(
    db: &dyn Db,
    build: Build<'_>,
    fonts: &Fonts,
    family: &str,
    span: Span,
    location: Location,
) {
    // At the family in the declaration that set the text's `font`, with
    // the text beside it (#600, #788). Where that declaration does not name
    // the family, the text's font came another way the record does not
    // follow (a part's or a note's style, a value the style left out, a
    // sheet compiled ahead of time), and the first declaration of a rule
    // that applies to the build and names it stands in: never one of
    // another variant's or target's rules.
    // A recorded declaration that names the family only through a token
    // (`font: $mono`) is the place where no rule names it as a string.
    let recorded = crate::style::font_declaration(db, build, location);
    let declared = recorded
        .and_then(|declaration| family_in(db, build, declaration, family))
        .or_else(|| family_declaration(db, build, family))
        .or(recorded.filter(|span| !span.is_detached()));
    let mut diagnostic = match declared {
        Some(declared) => Diagnostic::warning(
            declared,
            eco_format!("the font family `{family}` is not available"),
        )
        .with_related(span, "text set in it"),
        None => Diagnostic::warning(
            span,
            eco_format!("the font family `{family}` is not available"),
        ),
    };
    let names = fonts.family_names();
    let lower: Vec<String> = names.iter().map(|n| n.to_lowercase()).collect();
    let refs: Vec<&str> = lower.iter().map(String::as_str).collect();
    diagnostic = match folio_component::suggest(&family.to_lowercase(), &refs) {
        Some(close) => {
            let i = refs.iter().position(|r| *r == close).unwrap_or(0);
            diagnostic.with_hint(eco_format!("did you mean `{}`?", names[i]))
        }
        None => diagnostic.with_hint(
            "put the font in the project's `fonts` directory, or use a bundled family such as `Source Serif 4`",
        ),
    };
    diag::report(db, diagnostic);
}

/// The string naming `family` in the declaration of span `declaration`, in
/// one of the files the build read.
fn family_in(db: &dyn Db, build: Build<'_>, declaration: Span, family: &str) -> Option<Span> {
    fn within(node: &folio_syntax::SyntaxNode, span: Span) -> Option<&folio_syntax::SyntaxNode> {
        if node.span() == span {
            return Some(node);
        }
        node.children().find_map(|child| within(child, span))
    }
    let id = declaration.id()?;
    crate::db::styling_files(db, build)
        .iter()
        .filter(|file| file.source(db).id() == id)
        .find_map(|file| {
            let source = file.source(db);
            let node = within(source.root(), declaration)?;
            find(node, family, true)
        })
}

/// Where a `font` declaration of a rule that applies to the build names
/// `family`, as a string: the first, lowest priority first. Each file is
/// walked once.
fn family_declaration(db: &dyn Db, build: Build<'_>, family: &str) -> Option<Span> {
    fn collect(
        node: &folio_syntax::SyntaxNode,
        wanted: &HashSet<Span>,
        out: &mut HashMap<Span, folio_syntax::SyntaxNode>,
    ) {
        if wanted.contains(&node.span()) {
            out.insert(node.span(), node.clone());
            return;
        }
        for child in node.children() {
            collect(child, wanted, out);
        }
    }
    let cascade = crate::style::cascade(db, build);
    let font = builtin_id!("font");
    let spans: Vec<Span> = cascade
        .rules
        .iter()
        .flat_map(|rule| &rule.declarations)
        .filter(|decl| decl.prop == font && !decl.span.is_detached())
        .map(|decl| decl.span)
        .collect();
    if spans.is_empty() {
        return None;
    }
    let wanted: HashSet<Span> = spans.iter().copied().collect();
    let ids: HashSet<_> = spans.iter().filter_map(|span| span.id()).collect();
    let mut nodes = HashMap::new();
    for file in crate::db::styling_files(db, build) {
        let source = file.source(db);
        if ids.contains(&source.id()) {
            collect(source.root(), &wanted, &mut nodes);
        }
    }
    spans
        .iter()
        .filter_map(|span| nodes.get(span))
        .find_map(|node| find(node, family, true))
}

/// The string naming `family` in a `font` declaration under `node`, or in
/// `node` where `in_font`.
fn find(node: &folio_syntax::SyntaxNode, family: &str, in_font: bool) -> Option<Span> {
    use folio_syntax::SyntaxKind;
    let in_font = in_font
        || (node.kind() == SyntaxKind::Declaration
            && node
                .children()
                .find(|child| !child.kind().is_trivia())
                .is_some_and(|name| name.full_text().as_str() == "font"));
    if in_font && node.kind() == SyntaxKind::Str {
        let text = node.full_text();
        let value = text.trim_matches('"');
        if value.eq_ignore_ascii_case(family) {
            return Some(node.span());
        }
    }
    node.children()
        .find_map(|child| find(child, family, in_font))
}

fn report_missing(db: &dyn Db, fonts: &Fonts, chain: &[usize], missing: &[char], span: Span) {
    const SHOWN: usize = 5;
    let mut list: Vec<String> = missing
        .iter()
        .take(SHOWN)
        .map(|c| format!("`{c}` (U+{:04X})", u32::from(*c)))
        .collect();
    if missing.len() > SHOWN {
        list.push(format!("{} more", missing.len() - SHOWN));
    }
    let tried: Vec<String> = chain
        .iter()
        .map(|&i| format!("`{}`", fonts.faces[i].postscript_name))
        .collect();
    let (glyph, has) = if missing.len() == 1 {
        ("a glyph", "it")
    } else {
        ("glyphs", "them")
    };
    diag::report(
        db,
        Diagnostic::error(
            span,
            eco_format!(
                "no font of the `font` chain has {glyph} for {}",
                list.join(", ")
            ),
        )
        .with_hint(eco_format!("the fonts tried are {}", tried.join(", ")))
        .with_hint(eco_format!(
            "add a font that has {has} to `font` in a stylesheet"
        )),
    );
}

/// Reports what a face that text is set in costs the build: an unpinned
/// system font as the mode says, a font that forbids embedding in a PDF.
/// Watch mode keeps no output, so a system font is allowed there even with
/// strict formatting; the strict build that writes output reports it.
fn check_face(db: &dyn Db, face: &Face, span: Span, mode: BuildMode, strict: bool, pdf: bool) {
    if face.pin == Pin::Unpinned && mode != BuildMode::Watch {
        let message = eco_format!(
            "`{}` is a system font, so the output depends on this machine",
            face.postscript_name
        );
        let diagnostic = if mode == BuildMode::Ci || strict {
            Diagnostic::error(span, message)
        } else {
            Diagnostic::warning(span, message)
        };
        diag::report(
            db,
            diagnostic
                .with_hint(eco_format!(
                    "{} is not locked: `folio fonts lock` locks it in `folio.lock` (family \
                     `{}`, postscript-name `{}` and the `sha256:` hash of its file) and stores \
                     the file in the font cache; or put the file in the project's `fonts` \
                     directory",
                    face.origin,
                    face.family,
                    face.postscript_name
                ))
                .with_hint(eco_format!(
                    "a locked font is found among the system fonts, or, on a machine that \
                     does not have it, in the font cache as `fonts/<the hash's 64 hex digits>` \
                     in {CACHE_DIR}"
                )),
        );
    }
    if pdf
        && let Some(font) = face.font()
        && !font.info().embedding.allows_embedding()
    {
        diag::report(
            db,
            Diagnostic::error(
                span,
                eco_format!(
                    "the licence of `{}` forbids embedding it, so a PDF cannot use it",
                    face.postscript_name
                ),
            )
            .with_hint("choose another font for this text"),
        );
    }
}

/// What a face lacks of the look its text asks for.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
struct Lost {
    italic: bool,
    bold: bool,
}

impl Lost {
    /// What a face of variant `have` lacks of `want`: a slant, or a weight
    /// of 600 (semibold) or more. `None` when it lacks neither.
    fn of(have: FontVariant, want: FontVariant) -> Option<Self> {
        let lost = Self {
            italic: want.style != FontStyle::Normal && have.style == FontStyle::Normal,
            bold: want.weight >= 600 && have.weight < 600,
        };
        (lost.italic || lost.bold).then_some(lost)
    }

    /// What it lacks, in words.
    fn words(self) -> &'static str {
        match (self.italic, self.bold) {
            (true, true) => "bold italic",
            (true, false) => "italic",
            _ => "bold",
        }
    }
}

/// What the text of a segment loses in the face it is set in (#2055):
/// `None` where the face has the look `request` asks for, where the text has
/// no letter or digit, and where it is a character that [`SYMBOL_FONT`],
/// which has one face, stands in for.
fn lost_look(
    fonts: &Fonts,
    request: &Request,
    chain: &[usize],
    face: usize,
    text: &str,
) -> Option<Lost> {
    let want = request.variant;
    // Most text asks for neither, so the face is not read for it.
    if want.style == FontStyle::Normal && want.weight < 600 {
        return None;
    }
    if !text.chars().any(char::is_alphanumeric) {
        return None;
    }
    if chain.first() != Some(&face) && fonts.faces[face].family == SYMBOL_FONT {
        return None;
    }
    Lost::of(fonts.faces[face].font()?.info().variant, want)
}

/// Reports italic or bold text that is set in a face that is neither
/// (#2055), with what to do: lock the face that this machine has, or add a
/// file of one.
#[expect(clippy::too_many_arguments, reason = "one place and its context")]
fn report_lost_look(
    db: &dyn Db,
    fonts: &Fonts,
    request: &Request,
    face: usize,
    lost: Lost,
    span: Span,
    mode: BuildMode,
    strict: bool,
) {
    let set = &fonts.faces[face];
    // The family as the stylesheet names it, under which lookup found the
    // face.
    let family = request
        .families
        .iter()
        .find(|family| fonts.select(family, request.variant) == Some(face))
        .unwrap_or(&set.family);
    let message = eco_format!(
        "this text is {look}, but `{}`, the closest face of `{family}`, is not, so it is not \
         set {look}",
        set.postscript_name,
        look = lost.words(),
    );
    let diagnostic = if mode != BuildMode::Watch && (mode == BuildMode::Ci || strict) {
        Diagnostic::error(span, message)
    } else {
        Diagnostic::warning(span, message)
    };
    // A face installed here that has the look and that `folio fonts lock`
    // locks, which skips one that forbids embedding: the lock lacks it, or
    // the project's or a package's fonts do.
    let installed = fonts
        .select_installed(family, request.variant)
        .filter(|&i| i != face)
        .filter(|&i| {
            fonts.faces[i].font().is_some_and(|font| {
                let info = font.info();
                info.embedding.allows_embedding()
                    && Lost::of(info.variant, request.variant).is_none()
            })
        });
    let hint = match installed {
        Some(i) => {
            let command = match set.pin {
                Pin::Locked => EcoString::from("folio fonts lock"),
                _ => eco_format!("folio fonts lock \"{family}\""),
            };
            eco_format!(
                "this machine has `{}`: `{command}` locks it in `folio.lock`",
                fonts.faces[i].postscript_name
            )
        }
        None => eco_format!(
            "Folio finds no {} face of `{family}`: put its file in the project's `fonts` \
             directory, or give the text another `font`, or a `font-style` and `font-weight` \
             that the family has",
            lost.words()
        ),
    };
    diag::report(db, diagnostic.with_code("font-look").with_hint(hint));
}

/// The bundled family that ends the initial `font` chain and the chains
/// of the `folio new` templates, so that the common symbols the text faces
/// lack (`≤`, `≈`, `′`, `→`, arrows, operators, shapes, ticks and boxes)
/// are set without a build error (SPEC §2.5). Of the bundled faces it
/// covers most of these blocks.
pub const SYMBOL_FONT: &str = "STIX Two Math";

/// The family formulas are set in when no family of `math-font` is
/// available, and the property's initial value (SPEC §8.2). It is bundled,
/// so every build has it.
pub const MATH_FONT: &str = "New Computer Modern Math";

/// The face of the first family of a `math-font` chain that the build has,
/// with the family, as an index into [`Fonts::faces`].
pub(crate) fn chosen_family(fonts: &Fonts, families: &[EcoString]) -> Option<(usize, EcoString)> {
    let variant = FontVariant::default();
    families
        .iter()
        .find_map(|family| Some((fonts.select(family, variant)?, family.clone())))
}

/// The least weight that is bold: of the text formulas follow, and of the
/// face of a math font that sets bold formulas (SPEC §8.2, D-2056-1).
pub(crate) const BOLD: u16 = 600;

/// What the bold face of a math font is looked up by.
const BOLD_MATH: FontVariant = FontVariant {
    weight: 700,
    ..FontVariant::NORMAL
};

#[cfg(test)]
mod tests {
    use super::*;

    /// Bundled faces, in the order the files give them.
    fn bundled_fonts() -> Fonts {
        let faces = folio_fonts::bundled()
            .iter()
            .flat_map(|file| file.faces().expect("bundled fonts parse").to_vec())
            .map(|font| Face {
                origin: FontOrigin::Bundled("test".into()),
                family: "test".into(),
                postscript_name: "test".into(),
                pin: Pin::Bundled,
                source: Source::Loaded(font),
            })
            .collect();
        Fonts {
            faces,
            ..Fonts::default()
        }
    }

    /// The index among [`bundled_fonts`] of the first face of a bundled
    /// file.
    fn bundled(file: &str) -> usize {
        let mut at = 0;
        for f in folio_fonts::bundled() {
            if f.origin().to_string().contains(file) {
                return at;
            }
            at += f.faces().expect("bundled fonts parse").len();
        }
        panic!("no bundled file {file}");
    }

    /// The runs of a text as (text, position in the chain).
    fn runs<'a>(fonts: &Fonts, chain: &[usize], text: &'a str) -> Vec<(&'a str, Option<usize>)> {
        fonts
            .resolve(chain, text)
            .into_iter()
            .map(|run| {
                let k = run
                    .face
                    .map(|f| chain.iter().position(|&c| c == f).unwrap());
                (&text[run.range], k)
            })
            .collect()
    }

    #[test]
    fn only_missing_characters_fall_back() {
        let fonts = bundled_fonts();
        let chain = [bundled("STIXTwoText-Regular"), bundled("STIXTwoMath")];
        // One symbol the first face lacks leaves the sentence in it, the
        // spaces around the symbol included (#576).
        assert_eq!(
            runs(&fonts, &chain, "Tick if A ≤ B holds."),
            [
                ("Tick if A ", Some(0)),
                ("≤", Some(1)),
                (" B holds.", Some(0))
            ]
        );
        // Symbols side by side in the fallback share its run and the space
        // between them.
        assert_eq!(
            runs(&fonts, &chain, "a → ≈ b"),
            [("a ", Some(0)), ("→ ≈", Some(1)), (" b", Some(0))]
        );
        // Text all in the first face is one run, and so is text of spaces.
        assert_eq!(
            runs(&fonts, &chain, "Forces, αβγ."),
            [("Forces, αβγ.", Some(0))]
        );
        assert_eq!(runs(&fonts, &chain, " \t"), [(" \t", Some(0))]);
        assert_eq!(runs(&fonts, &chain, ""), []);
        // A character no face has is a run of its own with none, and the
        // spaces beside it stay in the face around them.
        assert_eq!(
            runs(&fonts, &chain, "x \u{10FFFD} y"),
            [("x ", Some(0)), ("\u{10FFFD}", None), (" y", Some(0))]
        );
        // Leading and trailing spaces take the face of the text they touch.
        assert_eq!(runs(&fonts, &chain, " ≤ "), [(" ≤ ", Some(1))]);
    }

    #[test]
    fn clusters_stay_in_one_face() {
        let fonts = bundled_fonts();
        let chain = [bundled("STIXTwoText-Regular"), bundled("STIXTwoMath")];
        let has = |k: usize, c: char| fonts.faces()[chain[k]].font().unwrap().has_char(c);
        // A combining mark the first face lacks takes its base with it to
        // the face that has both.
        let mark = ('\u{300}'..='\u{36F}')
            .chain('\u{20D0}'..='\u{20FF}')
            .find(|&c| !has(0, c) && has(1, c))
            .expect("a mark only the second face has");
        assert!(has(0, 'v') && has(1, 'v'));
        let text = format!("a v{mark} b");
        assert_eq!(
            runs(&fonts, &chain, &text),
            [
                ("a ", Some(0)),
                (&text[2..3 + mark.len_utf8()], Some(1)),
                (" b", Some(0))
            ]
        );
        // A mark the first face has stays with its base there.
        assert_eq!(runs(&fonts, &chain, "e\u{301}"), [("e\u{301}", Some(0))]);
    }

    #[test]
    fn a_cluster_no_face_has_whole_falls_back_by_character() {
        let fonts = bundled_fonts();
        let chain = [bundled("SourceCodePro-Regular"), bundled("NewCMMath")];
        let has = |k: usize, c: char| fonts.faces()[chain[k]].font().unwrap().has_char(c);
        let base = 'ж';
        assert!(has(0, base) && !has(1, base));
        let mark = ('\u{300}'..='\u{36F}')
            .chain('\u{20D0}'..='\u{20FF}')
            .find(|&c| !has(0, c) && has(1, c))
            .expect("a mark only the second face has");
        // Only the mark takes the second face; the letter, which the
        // first face has, is not reported missing.
        let text = format!("{base}{mark}");
        let at = base.len_utf8();
        assert_eq!(
            runs(&fonts, &chain, &text),
            [(&text[..at], Some(0)), (&text[at..], Some(1))]
        );
    }

    #[test]
    fn a_word_of_a_script_that_combines_stays_in_one_face() {
        let fonts = bundled_fonts();
        let chain = [bundled("SourceSerif4-Regular"), bundled("NewCM10-Regular")];
        // Hebrew points are of the Hebrew script, not combining marks of
        // any script: the pointed word is one run.
        let text = "Peace, שָׁלוֹם, is a word.";
        assert_eq!(
            runs(&fonts, &chain, text),
            [
                ("Peace, ", Some(0)),
                ("שָׁלוֹם", Some(1)),
                (", is a word.", Some(0))
            ]
        );
        assert!(!simple_script(folio_text::Script::Arabic));
        assert!(!simple_script(folio_text::Script::Devanagari));
        assert!(simple_script(folio_text::Script::Latin));
        // Text without spaces between words falls back by character.
        assert!(simple_script(folio_text::Script::Han));
        assert!(simple_script(folio_text::Script::Hiragana));
    }

    #[test]
    fn emoji_sequences_and_flags_are_one_cluster() {
        assert!(continues("👩\u{200D}", '🔬'));
        assert!(continues("👍", '\u{1F3FD}'));
        assert!(continues("🇵", '🇱'));
        assert!(!continues("🇵🇱", '🇩'));
        assert!(!continues("a", 'b'));
    }

    #[test]
    fn cached_runs_are_resolved_runs() {
        let fonts = bundled_fonts();
        let count = fonts.faces().len();
        assert!(count >= 3, "{count} bundled faces");
        let cache = RunCache::default();
        let text = "Abc, αβγ. Def ∫ 中文 \u{10FFFD}";
        // A chain in another order, then the first again, from the cache.
        let chains: [&[usize]; 3] = [&[0, 1, 2], &[2, 0, 1], &[0, 1, 2]];
        for chain in chains {
            assert_eq!(
                fonts.resolve_cached(&cache, chain, text),
                fonts.resolve(chain, text),
                "{chain:?}"
            );
        }
        assert_eq!(cache.len(), 2);
        // Runs not asked for in 256 ticks are forgotten at the next check.
        for _ in 0..288 {
            cache.tick();
        }
        assert!(cache.is_empty());
    }
}
