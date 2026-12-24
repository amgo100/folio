//! The line-break cache (SPEC §2.3): each paragraph's lines, keyed on its
//! content, the style values the paragraph builder reads, and the
//! sequence of its line widths.

use std::any::Any;
use std::collections::HashMap;
use std::fmt::{self, Debug, Formatter};
use std::hash::{BuildHasherDefault, Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

use ecow::{EcoString, EcoVec};
use folio_component::{Abs, FontId, Fragment, FragmentItem};
use folio_fonts::Font;
use folio_math::Formula;
use folio_math::layout::{DisplayMath, InlineMath, MathFont, MathOptions, SetText};
use folio_syntax::Span;
use folio_text::{Glyph, Lang, Paragraph, Segment, SegmentKind, Shaped, TextFont};

use super::flow::Alone;
use super::grid::{GridKey, GridLayout};
use super::linebreak::Deadline;
use super::math::LaidImage;
use super::paragraph::{
    BoxMetrics, LineSlot, Measures, ObjectMetrics, ParagraphInput, ParagraphLayout, ParagraphStyle,
    SegmentMetrics, hyphen_glyphs, layout_paragraph, measure_paragraph,
};
use crate::diag::Diagnostic;
use crate::hash::Fx;
use crate::text::TextDrawing;

/// How many calls of [`Cache::layout_all`] a paragraph's lines are kept
/// without being asked for.
const MAX_AGE: u64 = 32;

/// How many Office documents ([`Cache::exporting`]) an export is kept
/// without being asked for: the builds of several revisions of a project
/// with a few variants and versions, each a document, while the pictures
/// an edit replaced are not kept for long.
const MAX_EXPORT_AGE: u64 = 64;

/// Paragraphs broken into lines, memoised.
///
/// The key is what decides the breaks: the paragraph's content (its text,
/// fonts, languages and break opportunities, [`Paragraph`]), the values
/// the paragraph builder reads from its computed styles
/// ([`ParagraphStyle`], [`SegmentMetrics`]), the sizes of its inline
/// objects (widths, ascents, descents and baseline shifts), and the sequence of its line widths. Slot offsets are not part
/// of it: they move lines without changing their breaks, so lines are
/// placed relative to their slots. A paint-only style change, or a move of
/// a paragraph to a place with the same widths, therefore finds its lines
/// here.
///
/// Only total fit's breaks are kept: a paragraph broken greedily because
/// total fit ran out of time is broken again when asked next.
///
/// Calls of [`layout_all`](Self::layout_all) may run at once, as the
/// builds of several variants do: a paragraph another call is breaking is
/// waited for rather than broken again, as the text cache waits for
/// shaping (#859). Breaking is pure, so the lines are the same whichever
/// call broke them.
#[derive(Default)]
pub struct Cache {
    entries: Mutex<HashMap<Key, Entry>>,
    /// The paragraphs a call of `layout_all` is breaking, which other calls
    /// wait for. Locked only while `entries` is, so the two agree.
    pending: Mutex<HashMap<Key, Arc<Pending>>>,
    /// Counts the calls of `layout_all`.
    clock: AtomicU64,
    /// The clock when the cache last forgot paragraphs.
    evicted: AtomicU64,
    hits: AtomicU64,
    misses: AtomicU64,
    /// The glyphs of hyphens, by the font, features and language they are
    /// set in, and the hyphen, with the clock when each was last asked for.
    /// They are forgotten like paragraphs, so that the fonts they hold can
    /// be dropped by the text cache too.
    hyphens: Mutex<HashMap<HyphenKey, (Hyphen, u64)>>,
    /// Formulas laid out (SPEC §8.2), by their tree and what they are set
    /// with, forgotten like paragraphs.
    maths: Mutex<HashMap<MathKey, (CachedMath, u64)>>,
    /// Equations' numbers set, by their text, options and source.
    numbers: Mutex<HashMap<NumberKey, (Option<SetText>, u64)>>,
    /// The math fonts, by their face, each read once.
    math_fonts: Mutex<HashMap<(usize, Font), (MathFont, u64)>>,
    /// Paragraphs' min-content and max-content widths (SPEC §7.4), keyed
    /// as their lines are but without widths, forgotten like paragraphs.
    measures: Mutex<HashMap<Key, (Measures, u64)>>,
    /// Grids laid out (SPEC §7.4), by what their layout depends on (#831),
    /// forgotten like paragraphs.
    grids: GridMemo,
    /// Drawings laid out (SPEC §9.4), each as a unit, by the drawing and
    /// its labels set, forgotten like paragraphs.
    drawings: Mutex<HashMap<DrawingKey, (LaidDrawing, u64), BuildHasherDefault<Fx>>>,
    drawing_hits: AtomicU64,
    drawing_misses: AtomicU64,
    /// Boxes exported as pictures for Office files (SPEC §9.4), by
    /// everything the export reads, forgotten like paragraphs.
    exports: ExportMemo,
    /// Counts the documents exports were made for ([`Cache::exporting`]),
    /// the clock exports are forgotten by: the paragraph clock ticks for
    /// each pass of each build, too often for a picture that one build
    /// of several exports.
    export_clock: AtomicU64,
    /// The export clock when the cache last forgot exports.
    export_evicted: AtomicU64,
}

/// A box to export as a picture for an Office file (SPEC §9.4), with what
/// the export reads besides the fonts of text in SVG images: its
/// description, the export's options and the faces its glyph runs name,
/// whose outlines it draws ([`Cache::export`]).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct ExportKey {
    /// The box.
    pub fragment: Fragment,
    /// Its description, or `None` for none.
    pub alt: Option<EcoString>,
    /// The export's options, as the writer encodes them.
    pub options: (u32, bool),
    /// The faces the box's glyph runs name ([`ExportKey::faces_named`]),
    /// each by its id and the face the writer draws for it, or `None` for
    /// none.
    pub faces: Vec<(FontId, Option<Font>)>,
}

impl ExportKey {
    /// Whether exporting a box reads the fonts of text in SVG images: it
    /// has an SVG image, or an item of a kind this does not know. Other
    /// images, PDF figures among them, are drawn without them.
    pub fn reads_svg_fonts(fragment: &Fragment) -> bool {
        fragment.items.iter().any(|(_, item)| match item {
            FragmentItem::Group(group) => Self::reads_svg_fonts(group),
            FragmentItem::Image(image) => image.image.format() == folio_component::ImageFormat::Svg,
            FragmentItem::Text(_) | FragmentItem::Shape { .. } | FragmentItem::Object(_) => false,
            _ => true,
        })
    }

    /// The fonts a box's glyph runs name, each once, in order.
    pub fn faces_named(fragment: &Fragment) -> Vec<FontId> {
        fn walk(fragment: &Fragment, out: &mut Vec<FontId>) {
            for (_, item) in &fragment.items {
                match item {
                    FragmentItem::Group(group) => walk(group, out),
                    FragmentItem::Text(run) => out.push(run.font),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(fragment, &mut out);
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// A box exported ([`Cache::export`]): its SVG drawing and PNG fallback,
/// or `None` where it cannot be exported.
pub type Exported = Option<Arc<(Vec<u8>, LaterBytes)>>;

/// Bytes made when they are first read, on any thread, and kept, or the
/// message of the panic that making them ended in: the fallback of a box
/// exported, which the writers have made in the background (D-1907-2).
pub type LaterBytes = Arc<LazyLock<MadeBytes, Box<dyn FnOnce() -> MadeBytes + Send>>>;

/// What making [`LaterBytes`] gave.
pub type MadeBytes = Result<Vec<u8>, String>;

/// The fonts of text in SVG images that an export read, by identity: the
/// font database the writer was given, or `None` for none.
pub type SvgFontsRead = Option<Arc<dyn Any + Send + Sync>>;

/// Boxes exported, by everything their export reads but the fonts of text
/// in SVG images: each export kept, with the clock when it was last asked
/// for.
type ExportMemo = Mutex<HashMap<ExportKey, (Vec<CachedExport>, u64), BuildHasherDefault<Fx>>>;

/// How many exports of one box, each with other fonts of text in SVG
/// images, the cache keeps: as many as a project's builds could give it.
const MAX_SVG_FONTS: usize = 4;

/// An export kept, with the fonts of text in SVG images it read, if it read
/// any: it is the export of a later build only where that build has the
/// same font database.
#[derive(Clone)]
struct CachedExport {
    exported: Exported,
    svg_fonts: Option<SvgFontsRead>,
}

/// A drawing and its labels set on their own lines, by the index of their
/// paragraphs: what its layout depends on.
#[derive(Clone, Eq, PartialEq, Hash)]
struct DrawingKey {
    drawing: TextDrawing,
    labels: Vec<(usize, Option<Alone>)>,
}

/// Whether two exports read the same fonts of text in SVG images: none, or
/// the same font database.
fn same_read(a: &Option<SvgFontsRead>, b: &Option<SvgFontsRead>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => same_fonts(a, b),
        _ => false,
    }
}

/// Whether two font databases are the same one. The cache keeps the one an
/// export read alive, so another cannot take its place in memory.
fn same_fonts(a: &SvgFontsRead, b: &SvgFontsRead) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => std::ptr::addr_eq(Arc::as_ptr(a), Arc::as_ptr(b)),
        _ => false,
    }
}

/// A drawing laid out, with the warnings its layout gives.
pub(super) type LaidDrawing = (LaidImage, Vec<Diagnostic>);

/// Grids laid out, by a fingerprint of their keys, each with the clock
/// when it was last asked for.
type GridMemo = Mutex<HashMap<u64, Vec<(GridKey, GridLayout, u64)>>>;

/// An equation's number: its text, what it is set with, and its source.
type NumberKey = (EcoString, MathOptions, Span);

/// A formula and what it is set with.
#[derive(Clone, Eq, PartialEq, Hash)]
struct MathKey {
    formula: Formula,
    options: MathOptions,
    display: bool,
}

/// A formula laid out.
#[derive(Debug, Clone)]
pub(super) enum CachedMath {
    /// Inline, in chunks.
    Inline(Arc<InlineMath>),
    /// A display.
    Display(Arc<DisplayMath>),
}

/// A hyphen in a font, with features and a language.
type HyphenKey = (SegmentKind, Option<Lang>, char);

/// The glyphs of a hyphen and the units per em they are measured in.
pub(super) type Hyphen = Option<(EcoVec<Glyph>, u16)>;

/// What decides a paragraph's breaks, with its hash, computed once: the
/// maps that a key is looked up in hash only that.
#[derive(Clone)]
struct Key {
    hash: u64,
    data: KeyData,
}

#[derive(Clone, Eq, PartialEq, Hash)]
struct KeyData {
    paragraph: Paragraph,
    style: ParagraphStyle,
    segments: EcoVec<SegmentMetrics>,
    objects: EcoVec<ObjectMetrics>,
    boxes: EcoVec<BoxMetrics>,
    widths: EcoVec<Abs>,
}

impl Key {
    fn new(input: &ParagraphInput<'_>, slots: &[LineSlot]) -> Self {
        let data = KeyData {
            paragraph: input.shaped.paragraph.clone(),
            style: input.style,
            segments: input.segments.clone(),
            objects: input.objects.clone(),
            boxes: input.boxes.clone(),
            widths: slots.iter().map(|s| s.width).collect(),
        };
        let mut hasher = Fx::default();
        data.hash(&mut hasher);
        Self {
            hash: hasher.finish(),
            data,
        }
    }
}

impl Hash for Key {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.hash);
    }
}

impl PartialEq for Key {
    fn eq(&self, other: &Self) -> bool {
        self.hash == other.hash && self.data == other.data
    }
}

impl Eq for Key {}

/// A paragraph to break on another thread: what its input borrows, owned.
struct Job {
    key: Key,
    shaped: Shaped,
    slots: Vec<LineSlot>,
}

impl Job {
    fn run(&self) -> ParagraphLayout {
        let input = ParagraphInput {
            shaped: &self.shaped,
            style: self.key.data.style,
            segments: self.key.data.segments.clone(),
            objects: self.key.data.objects.clone(),
            boxes: self.key.data.boxes.clone(),
        };
        layout_paragraph(&input, &self.slots, None)
    }
}

/// How long a call waits for another call's paragraph before it checks
/// for cancellation again (SPEC §2.3).
const WAIT_SLICE: Duration = Duration::from_millis(5);

/// A paragraph a call is breaking, which other calls wait for.
#[derive(Default)]
struct Pending {
    state: Mutex<Breaking>,
    done: Condvar,
}

/// How a pending paragraph stands.
#[derive(Default)]
enum Breaking {
    /// Its call is breaking it.
    #[default]
    Running,
    /// Broken.
    Done(Arc<ParagraphLayout>),
    /// Its call stopped before breaking it, by unwinding: whoever waits
    /// for it breaks it.
    Abandoned,
}

impl Pending {
    /// Ends the wait with `state`, waking every waiter.
    fn finish(&self, state: Breaking) {
        *lock(&self.state) = state;
        self.done.notify_all();
    }

    /// Waits until the paragraph is broken, or abandoned (`None`), calling
    /// `check` every few milliseconds meanwhile, which may unwind.
    fn wait(&self, check: &mut dyn FnMut()) -> Option<Arc<ParagraphLayout>> {
        let mut state = lock(&self.state);
        loop {
            match &*state {
                Breaking::Running => {
                    let (next, timeout) = self
                        .done
                        .wait_timeout(state, WAIT_SLICE)
                        .unwrap_or_else(|e| e.into_inner());
                    state = next;
                    if timeout.timed_out() && matches!(*state, Breaking::Running) {
                        // Not while holding the state's lock: `check` may
                        // unwind.
                        drop(state);
                        check();
                        state = lock(&self.state);
                    }
                }
                Breaking::Done(layout) => return Some(layout.clone()),
                Breaking::Abandoned => return None,
            }
        }
    }
}

/// The paragraphs a call has entered as pending and not yet broken. When
/// the call stops early, by unwinding, they are abandoned, so that no
/// other call waits for them for ever.
struct Claimed<'a> {
    cache: &'a Cache,
    claims: HashMap<Key, Arc<Pending>>,
}

impl Drop for Claimed<'_> {
    fn drop(&mut self) {
        if self.claims.is_empty() {
            return;
        }
        let _entries = lock(&self.cache.entries);
        let mut pending = lock(&self.cache.pending);
        for (key, claim) in self.claims.drain() {
            if pending.get(&key).is_some_and(|p| Arc::ptr_eq(p, &claim)) {
                pending.remove(&key);
            }
            claim.finish(Breaking::Abandoned);
        }
    }
}

struct Entry {
    layout: Arc<ParagraphLayout>,
    /// The clock when it was last asked for.
    used: u64,
}

/// How often the cache had a paragraph's lines.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub struct Stats {
    /// Paragraphs whose lines were in the cache.
    pub hits: u64,
    /// Paragraphs that were broken.
    pub misses: u64,
}

impl Cache {
    /// An empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// The lines of a paragraph in slots: memoised, or broken now. Total
    /// fit runs until `deadline`; a paragraph broken greedily after it is
    /// returned but not kept. Line positions are relative to the slots
    /// ([`ParagraphLayout`]). Unlike [`layout_all`](Self::layout_all), it
    /// does not wait for a call that is breaking the paragraph: it breaks
    /// it too, and keeps the first lines.
    ///
    /// # Panics
    ///
    /// When `slots` is empty, or the input has fewer segment metrics than
    /// the paragraph has segments.
    pub fn layout(
        &self,
        input: &ParagraphInput<'_>,
        slots: &[LineSlot],
        deadline: Option<Deadline<'_>>,
    ) -> Arc<ParagraphLayout> {
        let now = self.clock.load(Ordering::Relaxed);
        let key = Key::new(input, slots);
        if let Some(entry) = lock(&self.entries).get_mut(&key) {
            entry.used = now;
            self.hits.fetch_add(1, Ordering::Relaxed);
            return entry.layout.clone();
        }
        self.misses.fetch_add(1, Ordering::Relaxed);
        let layout = Arc::new(layout_paragraph(input, slots, deadline));
        if !layout.optimal {
            return layout;
        }
        lock(&self.entries)
            .entry(key)
            .or_insert(Entry { layout, used: now })
            .layout
            .clone()
    }

    /// The lines of paragraphs, each in its slots and memoised, without a
    /// deadline; then forgets the paragraphs that no call has asked for in
    /// a while.
    ///
    /// # Panics
    ///
    /// When a paragraph's slots are empty, or an input has fewer segment
    /// metrics than its paragraph has segments.
    pub fn layout_all(
        &self,
        paragraphs: &[(ParagraphInput<'_>, &[LineSlot])],
    ) -> Vec<Arc<ParagraphLayout>> {
        self.layout_all_checked(paragraphs, &mut || {})
    }

    /// The lines of paragraphs as [`layout_all`](Self::layout_all) gives
    /// them, calling `check` on the caller's thread after each paragraph
    /// it breaks or waited for, and every few milliseconds while it waits
    /// for another call.
    ///
    /// The paragraphs not in the cache are broken in parallel, on the
    /// threads that shape paragraphs ([`folio_text::Cache::parallel`]),
    /// and each result is put in its paragraph's place, so the lines do
    /// not depend on how the work was scheduled (SPEC §2.4). `check` may
    /// unwind, as a database query that its revision has cancelled does
    /// (SPEC §2.3): the paragraphs whose lines it has not yet been handed
    /// are then dropped, and those it has are kept in the cache for the
    /// next call. Paragraphs it had claimed and not broken are abandoned:
    /// a call waiting for them breaks them itself, in a further round.
    ///
    /// # Panics
    ///
    /// When a paragraph's slots are empty, an input has fewer segment
    /// metrics than its paragraph has segments, or `check` panics.
    pub fn layout_all_checked(
        &self,
        paragraphs: &[(ParagraphInput<'_>, &[LineSlot])],
        check: &mut dyn FnMut(),
    ) -> Vec<Arc<ParagraphLayout>> {
        let now = self.clock.fetch_add(1, Ordering::Relaxed) + 1;
        let mut out: Vec<Option<Arc<ParagraphLayout>>> = vec![None; paragraphs.len()];
        // The keys are made before the cache is locked, which the builds
        // compiling in parallel share.
        let keys: Vec<Key> = paragraphs
            .iter()
            .map(|(input, slots)| Key::new(input, slots))
            .collect();
        // The paragraphs not yet had, by index: all at first, then those
        // whose breaking another call abandoned.
        let mut left: Vec<usize> = (0..paragraphs.len()).collect();
        while !left.is_empty() {
            left = self.round(paragraphs, &keys, &left, &mut out, now, check);
        }

        // Every eighth call, counted from the last that forgot: a call that
        // a cancelled query left unfinished does not skip it.
        let last = self.evicted.load(Ordering::Relaxed);
        if now >= last + 8
            && self
                .evicted
                .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            lock(&self.entries).retain(|_, entry| entry.used + MAX_AGE >= now);
            lock(&self.hyphens).retain(|_, (_, used)| *used + MAX_AGE >= now);
            lock(&self.maths).retain(|_, (_, used)| *used + MAX_AGE >= now);
            lock(&self.numbers).retain(|_, (_, used)| *used + MAX_AGE >= now);
            lock(&self.math_fonts).retain(|_, (_, used)| *used + MAX_AGE >= now);
            lock(&self.measures).retain(|_, (_, used)| *used + MAX_AGE >= now);
            lock(&self.drawings).retain(|_, (_, used)| *used + MAX_AGE >= now);
            let mut grids = lock(&self.grids);
            for bucket in grids.values_mut() {
                bucket.retain(|(_, _, used)| *used + MAX_AGE >= now);
            }
            grids.retain(|_, bucket| !bucket.is_empty());
        }
        out.into_iter()
            .map(|layout| layout.expect("every paragraph is broken"))
            .collect()
    }

    /// One round of [`layout_all_checked`](Self::layout_all_checked) over
    /// the paragraphs at `left`: takes those in the cache, claims and
    /// breaks those that no call is breaking, then waits for those that
    /// another call is. Returns the paragraphs whose call stopped before
    /// breaking them, for the next round.
    fn round(
        &self,
        paragraphs: &[(ParagraphInput<'_>, &[LineSlot])],
        keys: &[Key],
        left: &[usize],
        out: &mut [Option<Arc<ParagraphLayout>>],
        now: u64,
        check: &mut dyn FnMut(),
    ) -> Vec<usize> {
        // The paragraphs to break, each once, with where their lines go;
        // and those another call is breaking, to wait for.
        let mut misses: Vec<Job> = Vec::new();
        let mut targets: Vec<Vec<usize>> = Vec::new();
        let mut waits: Vec<(Arc<Pending>, Vec<usize>)> = Vec::new();
        let mut claimed = Claimed {
            cache: self,
            claims: HashMap::new(),
        };
        {
            let mut entries = lock(&self.entries);
            let mut pending = lock(&self.pending);
            let mut missing: HashMap<&Key, usize> = HashMap::new();
            let mut waiting: HashMap<&Key, usize> = HashMap::new();
            for &i in left {
                let ((input, slots), key) = (&paragraphs[i], &keys[i]);
                if let Some(entry) = entries.get_mut(key) {
                    entry.used = entry.used.max(now);
                    self.hits.fetch_add(1, Ordering::Relaxed);
                    out[i] = Some(entry.layout.clone());
                } else if let Some(&m) = missing.get(key) {
                    // Broken once; counted when its lines are.
                    targets[m].push(i);
                } else if let Some(&w) = waiting.get(key) {
                    waits[w].1.push(i);
                } else if let Some(other) = pending.get(key) {
                    waiting.insert(key, waits.len());
                    waits.push((other.clone(), vec![i]));
                } else {
                    let claim = Arc::new(Pending::default());
                    pending.insert(key.clone(), claim.clone());
                    claimed.claims.insert(key.clone(), claim);
                    missing.insert(key, misses.len());
                    misses.push(Job {
                        key: key.clone(),
                        shaped: input.shaped.clone(),
                        slots: slots.to_vec(),
                    });
                    targets.push(vec![i]);
                }
            }
        }

        folio_text::Cache::parallel(misses, Job::run, &mut |m, job, layout| {
            // The first paragraph was broken; the others with its key are
            // found in the cache, as they would be one after another, when
            // its lines are kept.
            let (found, broken) = if layout.optimal {
                (targets[m].len() - 1, 1)
            } else {
                (0, targets[m].len())
            };
            self.hits.fetch_add(found as u64, Ordering::Relaxed);
            self.misses.fetch_add(broken as u64, Ordering::Relaxed);
            let claim = claimed.claims.remove(&job.key);
            let layout = Arc::new(layout);
            let layout = {
                let mut entries = lock(&self.entries);
                let layout = if layout.optimal {
                    let entry = entries
                        .entry(job.key.clone())
                        .or_insert(Entry { layout, used: now });
                    entry.used = entry.used.max(now);
                    entry.layout.clone()
                } else {
                    layout
                };
                let mut pending = lock(&self.pending);
                if let Some(claim) = &claim
                    && pending.get(&job.key).is_some_and(|p| Arc::ptr_eq(p, claim))
                {
                    pending.remove(&job.key);
                }
                layout
            };
            if let Some(claim) = claim {
                claim.finish(Breaking::Done(layout.clone()));
            }
            for &i in &targets[m] {
                out[i] = Some(layout.clone());
            }
            check();
        });

        // The paragraphs other calls were breaking: their lines, or, where
        // a call stopped before breaking one, another round. They are
        // waited for in order, so one abandoned early is noticed after the
        // waits before it.
        let mut abandoned = Vec::new();
        for (other, at) in waits {
            match other.wait(check) {
                Some(layout) => {
                    if let Some(entry) = lock(&self.entries).get_mut(&keys[at[0]]) {
                        entry.used = entry.used.max(now);
                    }
                    // Counted as the breaking call counts them: lines it
                    // kept are found, greedy ones are broken again later.
                    let counter = if layout.optimal {
                        &self.hits
                    } else {
                        &self.misses
                    };
                    counter.fetch_add(at.len() as u64, Ordering::Relaxed);
                    for i in at {
                        out[i] = Some(layout.clone());
                    }
                }
                None => abandoned.extend(at),
            }
            check();
        }
        abandoned
    }

    /// The number of paragraphs that calls are breaking now.
    pub fn breaking(&self) -> usize {
        let _entries = lock(&self.entries);
        lock(&self.pending).len()
    }

    /// A paragraph's min-content and max-content widths
    /// ([`measure_paragraph`]), memoised with its content and the style
    /// values the paragraph builder reads (SPEC §7.4).
    pub fn measures(&self, input: &ParagraphInput<'_>) -> Measures {
        let now = self.clock.load(Ordering::Relaxed);
        let key = Key::new(input, &[]);
        if let Some((found, used)) = lock(&self.measures).get_mut(&key) {
            *used = now;
            return *found;
        }
        let measured = measure_paragraph(input);
        lock(&self.measures).insert(key, (measured, now));
        measured
    }

    /// The layout of a grid an earlier build laid out with what `key`
    /// holds, if one did (#831).
    pub(super) fn grid(&self, key: &GridKey) -> Option<GridLayout> {
        let now = self.clock.load(Ordering::Relaxed);
        let mut grids = lock(&self.grids);
        let (_, layout, used) = grids
            .get_mut(&key.fingerprint())?
            .iter_mut()
            .find(|(k, _, _)| k == key)?;
        *used = now;
        Some(layout.clone())
    }

    /// Keeps a grid's layout with what it depends on (#831).
    pub(super) fn keep_grid(&self, key: GridKey, layout: GridLayout) {
        let now = self.clock.load(Ordering::Relaxed);
        let mut grids = lock(&self.grids);
        let bucket = grids.entry(key.fingerprint()).or_default();
        bucket.retain(|(k, _, _)| *k != key);
        bucket.push((key, layout, now));
    }

    /// The glyphs of a hyphen `c` in a segment's font, features and
    /// language ([`hyphen_glyphs`]), shaped once per world.
    pub(super) fn hyphen(&self, segment: &Segment, c: char) -> Hyphen {
        let now = self.clock.load(Ordering::Relaxed);
        let key = (segment.kind.clone(), segment.lang.clone(), c);
        if let Some((found, used)) = lock(&self.hyphens).get_mut(&key) {
            *used = now;
            return found.clone();
        }
        let glyphs = hyphen_glyphs(segment, c);
        lock(&self.hyphens).insert(key, (glyphs.clone(), now));
        glyphs
    }

    /// A formula laid out by `lay_out`, once per world for its tree and
    /// options.
    pub(super) fn math(
        &self,
        formula: &Formula,
        options: &MathOptions,
        display: bool,
        lay_out: impl FnOnce() -> CachedMath,
    ) -> CachedMath {
        let now = self.clock.load(Ordering::Relaxed);
        let key = MathKey {
            formula: formula.clone(),
            options: options.clone(),
            display,
        };
        if let Some((found, used)) = lock(&self.maths).get_mut(&key) {
            *used = now;
            return found.clone();
        }
        let laid = lay_out();
        lock(&self.maths)
            .entry(key)
            .or_insert((laid, now))
            .0
            .clone()
    }

    /// A drawing laid out by `lay_out`, once per world for the drawing and
    /// its labels set (`labels`, by their paragraphs' indices), with the
    /// warnings its layout gives (SPEC §9.4).
    pub(super) fn drawing(
        &self,
        drawing: &TextDrawing,
        labels: Vec<(usize, Option<Alone>)>,
        lay_out: impl FnOnce() -> LaidDrawing,
    ) -> LaidDrawing {
        let now = self.clock.load(Ordering::Relaxed);
        let key = DrawingKey {
            drawing: drawing.clone(),
            labels,
        };
        if let Some((found, used)) = lock(&self.drawings).get_mut(&key) {
            *used = now;
            self.drawing_hits.fetch_add(1, Ordering::Relaxed);
            return found.clone();
        }
        self.drawing_misses.fetch_add(1, Ordering::Relaxed);
        let laid = lay_out();
        lock(&self.drawings)
            .entry(key)
            .or_insert((laid, now))
            .0
            .clone()
    }

    /// Starts the exports of a document for an Office file: exports not
    /// asked for in the last 64 documents are forgotten, every eighth
    /// document.
    pub fn exporting(&self) {
        let now = self.export_clock.fetch_add(1, Ordering::Relaxed) + 1;
        let last = self.export_evicted.load(Ordering::Relaxed);
        if now >= last + 8
            && self
                .export_evicted
                .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            lock(&self.exports).retain(|_, (_, used)| *used + MAX_EXPORT_AGE >= now);
        }
    }

    /// A box exported as a picture by `export`, once per world for
    /// everything the export reads (SPEC §9.4): the key, and, for a box
    /// with an SVG image ([`ExportKey::reads_svg_fonts`]), the fonts of
    /// text in SVG images it is exported with, `read`, which the writer
    /// gives the export and no others. An export is stamped with the clock
    /// when last asked for, so that it outlives the documents that ask.
    pub fn export(
        &self,
        key: ExportKey,
        read: Option<SvgFontsRead>,
        export: impl FnOnce() -> Exported,
    ) -> Exported {
        let now = self.export_clock.load(Ordering::Relaxed);
        if let Some((kept, used)) = lock(&self.exports).get_mut(&key)
            && let Some(at) = kept
                .iter()
                .position(|found| same_read(&found.svg_fonts, &read))
        {
            *used = now;
            // The exports of a box are kept in the order last asked for.
            let found = kept.remove(at);
            let exported = found.exported.clone();
            kept.push(found);
            return exported;
        }
        let exported = export();
        let mut exports = lock(&self.exports);
        let now = self.export_clock.load(Ordering::Relaxed);
        let (kept, used) = exports.entry(key).or_insert_with(|| (Vec::new(), now));
        *used = now;
        kept.retain(|found| !same_read(&found.svg_fonts, &read));
        if kept.len() >= MAX_SVG_FONTS {
            kept.remove(0);
        }
        kept.push(CachedExport {
            exported: exported.clone(),
            svg_fonts: read,
        });
        exported
    }

    /// How often the cache had a drawing laid out since it was made:
    /// `hits` the drawings it had, `misses` those it laid out.
    pub fn drawing_stats(&self) -> Stats {
        Stats {
            hits: self.drawing_hits.load(Ordering::Relaxed),
            misses: self.drawing_misses.load(Ordering::Relaxed),
        }
    }

    /// An equation's number set by `set`, once per world for its text,
    /// options and source.
    pub(super) fn number(
        &self,
        text: &EcoString,
        options: &MathOptions,
        span: Span,
        set: impl FnOnce() -> Option<SetText>,
    ) -> Option<SetText> {
        let now = self.clock.load(Ordering::Relaxed);
        let key = (text.clone(), options.clone(), span);
        if let Some((found, used)) = lock(&self.numbers).get_mut(&key) {
            *used = now;
            return found.clone();
        }
        let laid = set();
        lock(&self.numbers).insert(key, (laid.clone(), now));
        laid
    }

    /// The math font of face `face` of a build, which is `font`, shaped
    /// through `text`; read once per world.
    pub(super) fn math_font(&self, face: usize, font: &Font, text: TextFont) -> Option<MathFont> {
        let now = self.clock.load(Ordering::Relaxed);
        let key = (face, font.clone());
        if let Some((found, used)) = lock(&self.math_fonts).get_mut(&key) {
            *used = now;
            return Some(found.clone());
        }
        let data: folio_math::layout::FontBytes = Arc::new(font.data().clone());
        let math = MathFont::new(data, font.index(), text, super::math::font_id(face))?;
        lock(&self.math_fonts).insert(key, (math.clone(), now));
        Some(math)
    }

    /// How often the cache had a paragraph's lines since it was made.
    pub fn stats(&self) -> Stats {
        Stats {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
        }
    }

    /// The number of paragraphs held.
    pub fn len(&self) -> usize {
        lock(&self.entries).len()
    }

    /// The number of hyphens held.
    pub fn hyphens(&self) -> usize {
        lock(&self.hyphens).len()
    }

    /// Whether no paragraph is held.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Debug for Cache {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("Cache")
            .field("paragraphs", &self.len())
            .field("stats", &self.stats())
            .finish()
    }
}

/// Locks a mutex. A thread that panicked while holding it left its map
/// whole: each insertion or removal is one call.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A paragraph of one object, whose height [`object_input`] sets, so
    /// that each height is a key of its own.
    fn object_paragraph() -> Shaped {
        folio_text::shape(&Paragraph {
            text: "\u{FFFC}".into(),
            segments: EcoVec::from([Segment {
                range: 0..3,
                kind: SegmentKind::Object,
                lang: None,
                hyphenate: false,
                anchor: false,
            }]),
        })
    }

    fn object_input(shaped: &Shaped, ascent: f64) -> ParagraphInput<'_> {
        ParagraphInput {
            shaped,
            style: ParagraphStyle {
                leading: Abs::pt(2.0),
                strut: None,
                indent: Abs::zero(),
                align: super::super::Align::Start,
                justify: false,
                protrusion: false,
                font_size: Abs::pt(10.0),
                hang: None,
                hung_from: None,
                looser: false,
                from: None,
            },
            segments: EcoVec::from([SegmentMetrics {
                size: Abs::pt(10.0),
                tracking: Abs::zero(),
                ascent: Abs::pt(8.0),
                descent: Abs::pt(2.0),
                shift: Abs::zero(),
                cap_height: Abs::pt(7.0),
                x_height: Abs::pt(5.0),
                gap: None,
            }]),
            objects: EcoVec::from([ObjectMetrics {
                width: Abs::pt(20.0),
                ascent: Abs::pt(ascent),
                descent: Abs::pt(3.0),
                shift: Abs::zero(),
                after: None,
                binds: false,
                place: None,
            }]),
            boxes: EcoVec::new(),
        }
    }

    const SLOTS: [LineSlot; 1] = [LineSlot {
        offset: Abs::zero(),
        width: Abs::pt(100.0),
    }];

    /// Calls that break the same paragraphs at once break each once (#859):
    /// the others wait for its lines, and all get what one call alone gets.
    #[test]
    fn calls_at_once_break_each_paragraph_once() {
        const COUNT: usize = 300;
        let cache = Arc::new(Cache::new());
        let start = Arc::new(std::sync::Barrier::new(3));
        let calls: Vec<_> = (0..3)
            .map(|_| {
                let (cache, start) = (cache.clone(), start.clone());
                std::thread::spawn(move || {
                    let shaped = object_paragraph();
                    let inputs: Vec<_> = (0..COUNT)
                        .map(|i| (object_input(&shaped, 5.0 + i as f64), &SLOTS[..]))
                        .collect();
                    start.wait();
                    cache
                        .layout_all(&inputs)
                        .iter()
                        .map(|l| l.lines[0].ascent)
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let results: Vec<_> = calls.into_iter().map(|c| c.join().unwrap()).collect();
        for result in &results {
            assert_eq!(result, &results[0]);
        }
        assert_eq!(results[0][299], Abs::pt(304.0));
        assert_eq!(
            cache.stats(),
            Stats {
                hits: 2 * COUNT as u64,
                misses: COUNT as u64
            }
        );
        assert_eq!(cache.breaking(), 0);
    }

    /// A call whose check unwinds abandons what it had not broken; a call
    /// waiting for those paragraphs breaks them itself. A call cancelled
    /// while it waits unwinds too, and leaves nothing pending.
    #[test]
    fn calls_that_stop_leave_nothing_to_wait_for() {
        use std::sync::mpsc;
        use std::time::Duration;
        const COUNT: usize = 400;
        for waiter_cancelled in [false, true] {
            let cache = Arc::new(Cache::new());
            let (claimed, started) = mpsc::channel();
            let (go_on, release) = mpsc::channel::<()>();
            let first = {
                let cache = cache.clone();
                std::thread::spawn(move || {
                    let shaped = object_paragraph();
                    let inputs: Vec<_> = (0..COUNT)
                        .map(|i| (object_input(&shaped, 5.0 + i as f64), &SLOTS[..]))
                        .collect();
                    let mut told = false;
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        cache.layout_all_checked(&inputs, &mut || {
                            if !told {
                                told = true;
                                claimed.send(()).unwrap();
                                let _ = release.recv_timeout(Duration::from_secs(10));
                                if !waiter_cancelled {
                                    panic!("cancelled");
                                }
                            }
                        })
                    }))
                    .is_ok()
                })
            };
            started.recv().unwrap();
            let second = {
                let cache = cache.clone();
                std::thread::spawn(move || {
                    let shaped = object_paragraph();
                    let inputs: Vec<_> = (0..COUNT)
                        .map(|i| (object_input(&shaped, 5.0 + i as f64), &SLOTS[..]))
                        .collect();
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        cache.layout_all_checked(&inputs, &mut || {
                            if waiter_cancelled {
                                panic!("cancelled");
                            }
                        })
                    }))
                    .map(|lines| lines.len())
                })
            };
            if waiter_cancelled {
                // The waiter unwinds at its first check, while the first
                // call still holds its paragraphs.
                assert!(second.join().unwrap().is_err());
                go_on.send(()).unwrap();
                assert!(first.join().unwrap(), "the first call finishes");
            } else {
                std::thread::sleep(Duration::from_millis(200));
                assert!(cache.breaking() > 0, "the first call holds its paragraphs");
                go_on.send(()).unwrap();
                assert!(!first.join().unwrap(), "the first call stops");
                assert_eq!(second.join().unwrap().unwrap(), COUNT);
            }
            assert_eq!(cache.breaking(), 0);
        }
    }

    /// Objects' heights are part of the key: a paragraph with a taller
    /// object is broken again, and its line is taller, though every width
    /// is the same.
    #[test]
    fn keys_hold_object_heights() {
        let shaped = folio_text::shape(&Paragraph {
            text: "\u{FFFC}".into(),
            segments: EcoVec::from([Segment {
                range: 0..3,
                kind: SegmentKind::Object,
                lang: None,
                hyphenate: false,
                anchor: false,
            }]),
        });
        let input = |ascent: f64| ParagraphInput {
            shaped: &shaped,
            style: ParagraphStyle {
                leading: Abs::pt(2.0),
                strut: None,
                indent: Abs::zero(),
                align: super::super::Align::Start,
                justify: false,
                protrusion: false,
                font_size: Abs::pt(10.0),
                hang: None,
                hung_from: None,
                looser: false,
                from: None,
            },
            segments: EcoVec::from([SegmentMetrics {
                size: Abs::pt(10.0),
                tracking: Abs::zero(),
                ascent: Abs::pt(8.0),
                descent: Abs::pt(2.0),
                shift: Abs::zero(),
                cap_height: Abs::pt(7.0),
                x_height: Abs::pt(5.0),
                gap: None,
            }]),
            objects: EcoVec::from([ObjectMetrics {
                width: Abs::pt(20.0),
                ascent: Abs::pt(ascent),
                descent: Abs::pt(3.0),
                shift: Abs::zero(),
                after: None,
                binds: false,
                place: None,
            }]),
            boxes: EcoVec::new(),
        };
        let slots = [LineSlot {
            offset: Abs::zero(),
            width: Abs::pt(100.0),
        }];
        let cache = Cache::new();
        let short = cache.layout(&input(5.0), &slots, None);
        let tall = cache.layout(&input(30.0), &slots, None);
        assert_eq!(cache.stats(), Stats { hits: 0, misses: 2 });
        assert_eq!(short.lines[0].ascent, Abs::pt(8.0));
        assert_eq!(tall.lines[0].ascent, Abs::pt(30.0));
        assert_eq!(tall.lines[0].descent, Abs::pt(3.0));
        assert_eq!(tall.lines[0].width, Abs::pt(20.0));
        cache.layout(&input(30.0), &slots, None);
        assert_eq!(cache.stats().hits, 1);
    }

    /// Hyphens that no layout asks for are forgotten like paragraphs, so
    /// that the fonts they hold are not kept for ever.
    #[test]
    fn forgets_hyphens() {
        let cache = Cache::new();
        let segment = |_| Segment {
            range: 0..1,
            kind: SegmentKind::Object,
            lang: None,
            hyphenate: true,
            anchor: false,
        };
        cache.hyphen(&segment(()), '-');
        cache.hyphen(&segment(()), '\u{2010}');
        assert_eq!(cache.hyphens(), 2);
        for _ in 0..MAX_AGE {
            cache.layout_all(&[]);
            // One hyphen is asked for on every layout.
            cache.hyphen(&segment(()), '-');
        }
        for _ in 0..8 {
            cache.layout_all(&[]);
            cache.hyphen(&segment(()), '-');
        }
        assert_eq!(cache.hyphens(), 1);
    }

    /// A box with nothing in it, for the export cache.
    fn export_key(width: f64) -> ExportKey {
        ExportKey {
            fragment: Fragment::new(folio_component::Size::new(Abs::pt(width), Abs::pt(10.0))),
            alt: None,
            options: (0, false),
            faces: Vec::new(),
        }
    }

    /// Exports `key` through `cache` for a document, and answers whether
    /// it was exported again, `svg` the fonts of text in SVG images.
    fn exported(cache: &Cache, key: ExportKey, svg: &SvgFontsRead) -> bool {
        let mut made = false;
        let read = ExportKey::reads_svg_fonts(&key.fragment).then(|| svg.clone());
        cache.export(key, read, || {
            made = true;
            None
        });
        made
    }

    /// Exports are forgotten by documents, not by layouts: a box that no
    /// document asks for in [`MAX_EXPORT_AGE`] documents is exported again.
    #[test]
    fn forgets_exports_by_documents() {
        let cache = Cache::new();
        cache.exporting();
        assert!(exported(&cache, export_key(1.0), &None));
        for _ in 0..100 {
            cache.layout_all(&[]);
        }
        assert!(!exported(&cache, export_key(1.0), &None));
        for _ in 0..MAX_EXPORT_AGE + 8 {
            cache.exporting();
        }
        assert!(exported(&cache, export_key(1.0), &None));
    }

    /// A box without SVG images does not depend on the fonts of
    /// text in SVG images, which the writers give every image; one with
    /// an SVG image keeps an export per font database.
    #[test]
    fn exports_depend_on_svg_fonts_only_through_svg_images() {
        use folio_component::{Image, ImageBox, ImageFormat, Location, Point};
        let cache = Cache::new();
        let fonts = |n: u8| -> SvgFontsRead { Some(Arc::new(n)) };
        let (a, b) = (fonts(1), fonts(2));
        assert!(exported(&cache, export_key(1.0), &a));
        assert!(!exported(&cache, export_key(1.0), &b));

        let mut key = export_key(2.0);
        let size = key.fragment.size;
        let svg = Image::new(Arc::from(&b"<svg/>"[..]), ImageFormat::Svg);
        key.fragment.items.push((
            Point::zero(),
            FragmentItem::Image(ImageBox::new(size, svg, Location::DETACHED)),
        ));
        assert!(exported(&cache, key.clone(), &a));
        assert!(exported(&cache, key.clone(), &b));
        assert!(!exported(&cache, key.clone(), &a));
        assert!(!exported(&cache, key, &b));
    }
}
