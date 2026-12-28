//! The page loop: a build's flow set on pages, one after another
//! ([`build_pages`]).
//!
//! [`PageBuilder`] holds what a page passes on to the next. For each page the
//! loop prepares it on its master ([`Setup`]), breaks it, through the page
//! cache or by looking at the pages after it ([`PageBuilder::break_page`]),
//! finishes it with its margin notes, backdrop and furniture
//! ([`PageBuilder::finish_page`]), and goes on from where it ends
//! ([`PageBuilder::go_on`]). Only the layout part of the flow state
//! ([`LayoutPart`]) decides where the next page starts and breaks.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use ecow::{EcoString, EcoVec};
use folio_component::{Fragment, Point};
use folio_syntax::Span;

use super::cache::{PageCache, RunPage};
use super::dress::{Dresser, RunningMarks, Sheet, dress};
use super::filled::{Filled, inside, paragraph_at};
use super::lookahead::{self, Lookahead, Runs, Start};
use super::margin::{Column, MarginNotes};
use super::number::PageCounts;
use super::placements::{FirstPlaced, NoteReports, Placements};
use super::setup::{Setup, master_at};
use super::slices::slice_backdrops;
use super::{
    Aligned, Furniture, Input, LayoutPart, LineRef, Page, PageOut, PageRequest, Pages, Regions,
    State, assemble, content_hash, mixed, run,
};
use crate::hash::Fx;
use crate::layout::cache::Cache;
use crate::layout::flow::{Caches, Flow, Leaf};
use crate::layout::masters_vary;
use crate::layout::paragraph::ParagraphLayout;
use crate::resolve::PageNumbers;

/// What a page reports: the page, and the paragraphs, by index into the
/// build's text, whose lines it broke.
pub(super) type Notes<'a> = dyn FnMut(&PageOut, &[(usize, &ParagraphLayout)]) + 'a;

/// Makes a page cache forget the pages no call has asked for in a while
/// when it is dropped, however the call of the page builder that holds it
/// ends.
struct Sweep<'a> {
    cache: &'a PageCache,
    now: u64,
    /// Whether the call is one that sweeps: a call that lays out the first
    /// pages only forgets nothing.
    on: bool,
}

impl Drop for Sweep<'_> {
    fn drop(&mut self) {
        if self.on {
            self.cache.sweep(self.now);
        }
    }
}

/// Builds the pages, through the page with index `last` when it is given,
/// calling `check` before each page, before each block of the flows it
/// builds and between the paragraphs it breaks, which may unwind, and
/// `notes` with each page and the paragraphs, by index, whose lines it
/// reports; with whether the pages are all the build's.
pub(super) fn build_pages(
    input: &Input<'_>,
    layout_cache: &Cache,
    cache: &PageCache,
    regions: Regions<'_>,
    last: Option<usize>,
    check: &mut dyn FnMut(),
    notes: &mut Notes<'_>,
) -> (Pages, bool, Placements) {
    // The first pages are laid out on the clock of the `pages` call before
    // them, and forget nothing, so that they do not age the pages that only
    // the `pages` calls ask for.
    let now = match last {
        None => cache.tick(),
        Some(_) => cache.now(),
    };
    // The cache forgets what it would have however the call ends: an
    // edit that stops it, or a panic, unwinds through the guard (#261).
    let _sweep = Sweep {
        cache,
        now,
        on: last.is_none(),
    };
    let caches = Caches {
        cache: layout_cache,
        shared: &cache.shared,
        now,
        containers: input.containers,
    };
    let runs = Runs::new(cache.runs());
    let known = run::Known::default();
    let ahead = Lookahead::new(cache, caches, &runs, &known);
    let mut builder = PageBuilder::new(input, regions, cache, caches, &runs, ahead, check);
    let mut complete = true;
    while let Some(start) = builder.next_start(check) {
        let at = builder.built.pages.len();
        let furniture = Furniture::of(at, master_at(&start.flow, start.part.state.item));
        // A count needs every page (D-1330-1).
        if !builder.dresser.counts && last.is_some_and(|last| at > last) {
            builder.cut_short(&furniture);
            complete = false;
            break;
        }
        if needs_blank(&start, at) {
            builder.add_blank(false);
            // The page after it may have another master, and so another
            // flow.
            builder.layout = start.part;
            continue;
        }
        let out = builder.break_page(&start, &furniture, check);
        builder.finish_page(&start, furniture, &out, notes);
        builder.go_on(&start, &out);
    }
    if complete {
        builder.pad();
    }
    // A run cut short by `last` is not followed: the full run of the same
    // build comes after it.
    if last.is_none() {
        cache.record(std::mem::take(&mut builder.run));
    }
    let (pages, placements) = builder.finish(complete);
    (pages, complete, placements)
}

/// The pages built so far.
pub(super) struct Built {
    pub(super) pages: EcoVec<Page>,
    /// The hash of what each shows ([`Pages::hashes`]).
    hashes: EcoVec<u64>,
    /// The slices of broken blocks whose backdrops wait for every page, by
    /// the page they are on (SPEC §5.3).
    sliced: Vec<(usize, EcoVec<assemble::Slice>)>,
    /// The hash of the faces, which glyph runs name their fonts by index
    /// into: they are part of what every page shows.
    faces: u64,
}

impl Built {
    /// Adds a page whose content has the hash `hash`.
    fn push(&mut self, page: Page, hash: u64) {
        self.hashes.push(mixed(hash, self.faces));
        self.pages.push(page);
    }

    /// Draws `drawn` over page `page`, at `at`, and mixes it into the page's
    /// hash; the page, if there is one.
    pub(super) fn draw(&mut self, page: usize, at: Point, drawn: Fragment) -> Option<&mut Page> {
        let hash = self.hashes.make_mut().get_mut(page)?;
        let page = self.pages.make_mut().get_mut(page)?;
        *hash = mixed(*hash, content_hash(&drawn));
        page.fragment.push_fragment(at, drawn);
        Some(page)
    }
}

/// The pages of a build being built, and what each passes on to the next.
struct PageBuilder<'a, 'f> {
    input: &'a Input<'f>,
    regions: Regions<'a>,
    cache: &'a PageCache,
    caches: Caches<'a>,
    /// The masters, and the flows in their bodies.
    setup: Setup<'a>,

    // The layout part: where the next page starts.
    layout: LayoutPart,
    /// The index of the flow it stands in.
    current: usize,

    // Breaking: earlier runs to follow, and the search over the pages ahead.
    runs: &'a Runs,
    ahead: Lookahead<'a>,
    /// Whether the search may be used: test hooks that change a page by its
    /// lines or its number lay it out alone.
    look_ahead: bool,
    /// The page that an earlier run had after the last page, tried first.
    follow: Option<RunPage>,
    /// The pages of this run, for the runs after it.
    run: Vec<RunPage>,

    // The furniture part: what dresses the pages, and moves no break.
    dresser: Dresser<'a, 'f>,
    marks: RunningMarks,
    /// The number of each page (D-881-1).
    numbers: PageCounts,
    margin: MarginNotes<'a>,

    // What is built, and what it reports.
    built: Built,
    aligned: EcoVec<Aligned>,
    /// The blocks that ask for a margin column their page does not have
    /// (SPEC §7.1).
    unextended: Vec<Span>,
    /// Where pages made no progress (#836).
    stuck: Vec<Span>,
    notes: NoteReports<'a>,
    placed: FirstPlaced,
}

impl<'a, 'f> PageBuilder<'a, 'f> {
    fn new(
        input: &'a Input<'f>,
        regions: Regions<'a>,
        cache: &'a PageCache,
        caches: Caches<'a>,
        runs: &'a Runs,
        ahead: Lookahead<'a>,
        check: &mut dyn FnMut(),
    ) -> Self {
        let mut faces = Fx::default();
        input.fonts.faces().hash(&mut faces);
        Self {
            input,
            regions,
            cache,
            caches,
            dresser: Dresser::new(input, caches),
            setup: Setup::new(input, caches, regions, check),
            layout: LayoutPart::START,
            current: 0,
            runs,
            ahead,
            look_ahead: input.look_ahead && regions.reserve.is_none() && regions.stall.is_none(),
            follow: None,
            run: Vec::new(),
            marks: RunningMarks::default(),
            numbers: PageCounts::default(),
            margin: MarginNotes::default(),
            built: Built {
                pages: EcoVec::new(),
                hashes: EcoVec::new(),
                sliced: Vec::new(),
                faces: faces.finish(),
            },
            aligned: EcoVec::new(),
            unextended: Vec::new(),
            stuck: Vec::new(),
            notes: NoteReports::new(input.text, input.props, input.containers),
            placed: FirstPlaced::new(masters_vary(input.styled, input.props)),
        }
    }

    /// The next page, prepared, or `None` where the flow has ended and
    /// nothing waits.
    fn next_start(&mut self, check: &mut dyn FnMut()) -> Option<Start> {
        let part = std::mem::replace(&mut self.layout, LayoutPart::START);
        let n = self.built.pages.len();
        let start = self.setup.prepare(n, self.current, part, check);
        self.current = start.at;
        let LayoutPart {
            state,
            queue,
            floats,
        } = &start.part;
        let ended = state.item >= start.flow.items.len() && queue.is_empty() && floats.is_empty();
        (!ended).then_some(start)
    }

    /// Finds where the page that starts at `start` ends.
    fn break_page(
        &mut self,
        start: &Start,
        furniture: &Furniture,
        check: &mut dyn FnMut(),
    ) -> Arc<PageOut> {
        let ahead = self.look_ahead && self.setup.masters.looks_ahead(furniture.master.as_ref());
        let broken = if ahead {
            let (n, setup) = (self.built.pages.len(), &mut self.setup);
            let mut prepare = |n: usize, at: usize, part| setup.prepare(n, at, part, &mut *check);
            (self.ahead).page(n, start, self.follow.as_ref(), &mut prepare)
        } else {
            self.break_alone(start)
        };
        let out = broken.out.clone();
        self.follow = self.runs.after(&out).cloned();
        self.run.push(broken);
        out
    }

    /// Breaks a page at its forward end, through the page cache, with what
    /// the pages of a deck and test hooks ask of it.
    fn break_alone(&self, start: &Start) -> RunPage {
        let flow = &*start.flow;
        let LayoutPart {
            state,
            queue,
            floats,
        } = &start.part;
        let reserve = self.regions.reserve.map(|f| {
            move |item: usize, line: usize| {
                f(LineRef {
                    paragraph: paragraph_at(flow, item),
                    line,
                })
            }
        });
        let slides = self.input.slides;
        let page = PageRequest {
            reserve: (reserve.as_ref()).map(|f| f as &dyn Fn(usize, usize) -> folio_component::Abs),
            // The first slide of a deck starts as the slides after it do,
            // whose page break drops the space above them (D-1957-1).
            drops_start: self.input.deck.is_some()
                && *state == State::START
                && queue.is_empty()
                && floats.is_empty(),
            align: slides.and_then(|slides| {
                run::SlideAlign::of(flow, state.item, start.master.body_area, slides)
            }),
            area_tops: slides
                .map(|slides| run::area_tops(flow, state.item, slides))
                .unwrap_or_default(),
            ..(start.frame).request(flow, self.caches, None, &start.part)
        };
        self.cache.page(&page, self.follow.as_ref())
    }

    /// Finishes the page `out`, which starts at `start`: sets its margin
    /// notes, dresses it and adds it to the pages, with what it reports.
    fn finish_page(
        &mut self,
        start: &Start,
        furniture: Furniture,
        out: &PageOut,
        notes: &mut Notes<'_>,
    ) {
        let at = self.built.pages.len();
        let master = start.master;
        let style = self.setup.masters.style(&furniture);
        let filled = Filled {
            flow: &start.flow,
            state: &start.part.state,
            out,
        };
        self.aligned.extend(out.aligned.iter().cloned());
        self.unextended.extend(out.unextended.iter().copied());
        let rebroken = filled.rebroken();
        notes(out, &rebroken);
        self.notes.keep(&out.reported);

        // The number as `page-number()` prints it, and as the markers of
        // margin notes moved on to the page name it.
        let number = (self.numbers).next(self.setup.masters.numbering(&style.page), false);
        let printed = number.label();
        let last = filled.is_last();
        let mut fragment = dress(&out.fragment, self.input.text.root.location, &master);
        let column = master.margin_column().map(|rect| Column {
            rect,
            page: at,
            master: &master,
            frame: &start.frame,
            style: &style.page,
            last,
        });
        let hash = self.set_margin(out, column, &printed, &mut fragment);
        self.margin.no_part.extend(filled.wraps_without_part());

        let set = self.marks.set_on(&filled);
        let view = (self.marks.view(at + 1, &set))
            .with_label(printed)
            .with_last(last)
            .with_lang(self.dresser.lang.clone())
            .with_open(filled.open());
        let sheet = Sheet {
            view,
            master,
            style,
            blank: false,
        };
        let dressed = self.dresser.dress(&mut fragment, hash, sheet);
        self.marks.carry(set);
        self.placed.add(self.current, &filled);

        let top = master.body.origin.y;
        let page = Page {
            fragment,
            lines: filled.lines(),
            contained: filled.contained(),
            baselines: out.baselines.iter().map(|&b| top + b).collect(),
            rebroken: rebroken.iter().map(|(p, _)| *p).collect(),
            beside: filled.beside(),
            regions: dressed.regions,
            master_name: furniture.master,
            number,
            master,
            furniture: dressed.furniture,
            backdrop: style.backdrop.clone(),
            whole: None,
        };
        self.built.push(page, dressed.hash);
        if !out.slices.is_empty() {
            self.built.sliced.push((at, out.slices.clone()));
        }
    }

    /// Sets the margin notes of the page `out` in its margin column, if it
    /// has one (SPEC §7.6): those moved on from the pages before, whose
    /// markers there then name this page, numbered `printed`, and those
    /// anchored on it. Gives the hash of the page's body with them.
    fn set_margin(
        &mut self,
        out: &PageOut,
        column: Option<Column<'_, 'a>>,
        printed: &str,
        fragment: &mut Fragment,
    ) -> u64 {
        let width = column.as_ref().map(|c| c.rect.size.width);
        let anchored = self.margin.sort(out, width);
        let Some(column) = column.filter(|_| !anchored.is_empty() || self.margin.waits()) else {
            return out.hash;
        };
        let mut set = self.margin.set(&anchored, out, &column, self.caches);
        let mut hash = Fx::default();
        hash.write_u64(out.hash);
        if let Some(group) = set.group.take() {
            hash.write_u64(content_hash(&group));
            fragment.push_fragment(column.rect.origin, group);
        }
        for marker in self.margin.release(&set) {
            self.dresser.mark(&mut self.built, &marker, printed);
        }
        self.notes.keep(&set.reported);
        self.margin.go_on(set, out, &column);
        hash.finish()
    }

    /// Goes on from where the page `out`, which starts at `start`, ends. A
    /// page that leaves where it started as it was would be followed by the
    /// same page without end, a mistake of the page builder (#836): layout
    /// then leaves out what it is stuck on, and reports it there.
    fn go_on(&mut self, start: &Start, out: &PageOut) {
        let stalls = |stall: &dyn Fn(usize) -> bool| stall(self.built.pages.len() - 1);
        self.layout = match self.regions.stall.is_some_and(stalls) {
            true => start.part.clone(),
            false => lookahead::after(&start.part, out),
        };
        if !progressed(&start.part, &self.layout) {
            let span = leave_out(&start.flow, &mut self.layout);
            self.stuck.push(span.unwrap_or_else(Span::detached));
        }
    }

    /// Adds a page of the `blank` master, which pads the document; `last`
    /// where it stands after the end of the content.
    fn add_blank(&mut self, last: bool) {
        let at = self.built.pages.len();
        let furniture = Furniture::of(at, Some(&EcoString::inline("blank")));
        let master = self.setup.masters.of(&furniture);
        let style = self.setup.masters.style(&furniture);
        let number = (self.numbers).next(self.setup.masters.numbering(&style.page), true);
        let body = Fragment::new(master.body.size);
        let mut fragment = dress(&body, self.input.text.root.location, &master);
        let view = (self.marks.view(at + 1, &[]))
            .with_label(number.label())
            .with_last(last)
            .with_lang(self.dresser.lang.clone());
        let sheet = Sheet {
            view,
            master,
            style,
            blank: true,
        };
        let hash = content_hash(&body);
        let dressed = self.dresser.dress(&mut fragment, hash, sheet);
        let page = Page {
            fragment,
            lines: EcoVec::new(),
            contained: EcoVec::new(),
            master,
            baselines: EcoVec::new(),
            rebroken: EcoVec::new(),
            beside: EcoVec::new(),
            regions: dressed.regions,
            master_name: furniture.master,
            number,
            furniture: dressed.furniture,
            backdrop: style.backdrop.clone(),
            whole: None,
        };
        self.built.push(page, dressed.hash);
    }

    /// Pads the document to a multiple of `page-count-multiple` pages, with
    /// pages of the `blank` master.
    fn pad(&mut self) {
        let multiple = self.setup.masters.count_multiple();
        while !self.built.pages.len().is_multiple_of(multiple) {
            self.add_blank(true);
        }
    }

    /// Ends the pages before `next`. The markers of notes moved on name that
    /// page, which sets them when it has a margin column, as the whole run
    /// finds.
    fn cut_short(&mut self, next: &Furniture) {
        let masters = &self.setup.masters;
        let numbering = masters.numbering(&masters.style(next).page);
        let next = self.numbers.next(numbering, false).label();
        for marker in &self.margin.markers {
            self.dresser.mark(&mut self.built, marker, &next);
        }
    }

    /// The pages once all are built, or, where they are not `complete`, the
    /// first: draws what waited for them, and gives what they report.
    fn finish(mut self, complete: bool) -> (Pages, Placements) {
        self.dresser.furnish_counted(&self.numbers, &mut self.built);
        let Built {
            mut pages,
            mut hashes,
            sliced,
            ..
        } = self.built;
        slice_backdrops(&mut pages, &mut hashes, &sliced);
        if let Some(out) = self.regions.stuck {
            out.borrow_mut().extend(self.stuck.iter().copied());
        }
        let flows = self.setup.into_flows();
        let (_, default) = &flows.all[0];
        let mut rooms = EcoVec::new();
        default.all_rooms(&mut rooms);
        let pages = Pages {
            master: self.input.master,
            pages,
            hashes,
            page_refs: PageNumbers::default(),
            spaces: default.spaces.clone(),
            rooms,
            aligned: self.aligned,
            labels: EcoVec::new(),
            transitions: EcoVec::new(),
        };
        let placed = (self.placed.into_placed().into_iter().zip(&flows.all))
            .map(|((paragraphs, blocks), (size, _))| (size.width, paragraphs, blocks))
            .collect();
        let placements = Placements {
            placed,
            brokens: flows.brokens,
            // Margin notes moved on past the last page with a margin column
            // are not placed (SPEC §7.6).
            margin_lost: match complete {
                true => self.margin.lost(),
                false => Vec::new(),
            },
            margin_overflow: self.margin.overflow,
            stuck: self.stuck,
            note_lines: self.notes.lines,
            note_displays: self.notes.displays,
            margin_overfull: self.margin.overfull,
            margin_errors: self.margin.errors,
            margin_displaced: self.margin.displaced,
            margin_no_part: self.margin.no_part,
            unextended: self.unextended,
        };
        (pages, placements)
    }
}

/// Whether a page of the `blank` master pads the document before the page
/// `start`, which would have the index `at`: where the leaf it starts at asks
/// for a page of the other parity (`break-before: odd-page`, `even-page`).
fn needs_blank(start: &Start, at: usize) -> bool {
    let state = &start.part.state;
    *state != State::START
        && !inside(state)
        && (start.flow.boundary(state.item).parity).is_some_and(|odd| at.is_multiple_of(2) != odd)
}

/// Whether a page that starts at `start` and leaves `next` made progress: in
/// the flow, the notes carried or the floats waiting. A float waiting one
/// more page counts only until its `max-defer` forces a page of floats.
/// Pages in flows of other widths, where a master changes, are each compared
/// in their own flow.
fn progressed(start: &LayoutPart, next: &LayoutPart) -> bool {
    let floats_moved = next.floats.len() != start.floats.len()
        || (next.floats.iter().zip(&start.floats)).any(|(a, b)| a.float != b.float);
    let deferring =
        next.floats != start.floats && next.floats.iter().any(|w| w.waited <= w.float.max_defer);
    // How tall a container was so far says nothing of where it stands.
    let moved = State {
        sets: start.state.sets.clone(),
        ..next.state.clone()
    } != start.state;
    moved || next.queue != start.queue || floats_moved || deferring
}

/// Leaves out what a page that made no progress is stuck on, and gives where
/// that is in a source. In the flow, that is the leaf it stands at: a page
/// must place its first leaf, and the notes it carries are placed with it, so
/// the leaf is what failed. At the end of the flow, it is the first note
/// carried, else the first float waiting, one a page, so that the others are
/// placed once it is gone. Each such page removes something, so layout ends.
fn leave_out(flow: &Flow, layout: &mut LayoutPart) -> Option<Span> {
    let LayoutPart {
        state,
        queue,
        floats,
    } = layout;
    if let Some(item) = flow.items.get(state.item) {
        *state = State {
            item: state.item + 1,
            ..State::START
        };
        // At the grid of a band, or else the innermost block around the leaf,
        // that has a place in a source: a render template's grid has none.
        let band = match &item.leaf {
            Leaf::Band(band) => Some(band.span),
            _ => None,
        };
        band.into_iter()
            .chain(item.stack.iter().rev().map(|(block, _)| block.span))
            .find(|span| !span.is_detached())
    } else if !queue.is_empty() {
        Some(queue.remove(0).note.span)
    } else if !floats.is_empty() {
        Some(floats.remove(0).float.span)
    } else {
        // Not reached: a page is laid out only while the flow, the notes or
        // the floats hold something, and a page that made no progress left
        // them as it found them.
        None
    }
}
