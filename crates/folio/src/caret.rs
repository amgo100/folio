//! Caret placement, hit-testing and selection on laid-out pages (SPEC §12.4,
//! "Page view"), from the span maps of their glyphs ([`span_map`]).
//!
//! A [`CaretMap`] lists every place on the pages where a caret can stand:
//! a *caret stop* at each grapheme boundary of the text that glyphs show
//! where it is written as it is in a file (a text node's text, a string's
//! text between its quotes, a `raw` element's lines), so that a stop maps
//! to one byte offset of one file and back. A ligature has a stop at each
//! boundary of the graphemes it shows: where its font's GDEF table puts
//! its carets, for a map made [`with_fonts`](CaretMap::with_fonts), or else
//! with its advance split evenly between them, as editors place a caret
//! inside a ligature whose font gives no caret positions. Right-to-left text places each stop on the side of its
//! grapheme where reading starts, so a caret moves leftwards through it
//! as its offset grows; where a right-to-left run meets a left-to-right
//! one, the offset where they meet has a stop on each, as browsers draw
//! the two places such a caret may be. Glyphs that stand for a whole
//! element (a list item's marker, a heading's number, an escape) and the
//! hyphens a break inserts give no stops: no source text is written there.
//! Whitespace written between two nodes, which a paragraph shows as one
//! space, has a stop at each end that stands apart from the text beside
//! it, so a caret stands before and after an inline formula, whose symbols
//! give no stops, and passes over it in one step. A selection over the
//! whole of a node shown as something other than its text, such as a
//! formula's symbol or an escape, covers its glyphs.
//!
//! The stops are in *reading order*: page by page, and on each page in the
//! order of the source they show, which is document order, the order in
//! which the PDF writer's structure tree reads the page (SPEC §11.1). So
//! the caret moves through a page's columns one after the other, into a
//! float where the float's anchor is written, and on to the next page,
//! wherever the page builder placed each of them. The files a page shows
//! are read in the order they first appear in the pages, so a running
//! header written in a stylesheet comes before the body.
//!
//! The stops of a page are grouped into *lines*: the glyph runs that share
//! a baseline band (a superscript joins the line it is raised in) and
//! stand within half a font size of each other, so that the lines of two
//! columns side by side stay apart. A caret is as tall as its line, and a
//! selection is a rectangle per line for each stretch of glyphs it covers
//! that stand next to each other, so a selection over mixed-direction text
//! may have several on one line. A run joins a line whose band holds its
//! baseline too, so a formula's raised radical stays on its line.
//! [`next`](CaretMap::next) and [`prev`](CaretMap::prev) go in reading
//! order; [`right`](CaretMap::right) and [`left`](CaretMap::left) across
//! the line as the eye sees it, as arrow keys move a caret through
//! mixed-direction text.
//!
//! ```
//! use folio::{Target, World, caret::CaretMap};
//!
//! let mut world = World::new(
//!     "[project]\nentry = \"main.fol\"\nedition = \"2027\"\ncompiler = \"0.0.0\"\n",
//! )
//! .unwrap();
//! world.set_source("main.fol", "A *bold* claim.\n").unwrap();
//! let pages = folio::pages(&world, Target::Pdf, None).unwrap().unwrap();
//! let fragments: Vec<_> = pages.pages.iter().map(|p| &p.fragment).collect();
//! let map = CaretMap::new(&world, &fragments);
//!
//! // The caret between `b` and `o`, and back from where it is drawn.
//! let stop = map.at("main.fol", 4).unwrap();
//! let caret = map.caret(stop).unwrap();
//! let hit = map.hit(caret.page, caret.pos).unwrap();
//! assert_eq!(map.stop(hit).unwrap().offset, 4);
//! // The next stop in reading order is after `o`.
//! assert_eq!(map.stop(map.next(stop).unwrap()).unwrap().offset, 5);
//! ```
//!
//! [`span_map`]: crate::span_map

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use ecow::EcoString;
use folio_component::{Abs, Fragment, GlyphRun, Point, Rect, Size};
use folio_syntax::{FileId, LinkedNode, Source, SyntaxKind};
use icu_segmenter::GraphemeClusterSegmenter;

use crate::Fonts;
use crate::diag::Files;
use crate::span_map::{glyphs, span, text_range};

/// A place where a caret can stand, from [`CaretMap::stop`].
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct Stop {
    /// The index of the page, among those the map was made from.
    pub page: usize,
    /// The line it is on, an index into the map's lines.
    pub line: usize,
    /// Where the caret is drawn across the page, from its left edge.
    pub x: Abs,
    /// The file whose text it is in.
    pub file: FileId,
    /// The byte offset in the file's text, at a grapheme boundary.
    pub offset: usize,
    /// Whether the text around it runs right to left.
    pub rtl: bool,
}

/// Where a caret is drawn, from [`CaretMap::caret`].
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct Caret {
    /// The index of the page.
    pub page: usize,
    /// The top of the caret, from the page's top-left corner.
    pub pos: Point,
    /// The caret's height: its line's.
    pub height: Abs,
}

/// A rectangle of a selection, from [`CaretMap::selection`].
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct Area {
    /// The index of the page.
    pub page: usize,
    /// The rectangle, from the page's top-left corner.
    pub rect: Rect,
}

/// A line of a page: runs of glyphs that share a baseline band.
#[derive(Debug, Clone, PartialEq)]
struct Line {
    page: usize,
    top: Abs,
    bottom: Abs,
    left: Abs,
    right: Abs,
    /// The largest font size of its runs.
    size: Abs,
    /// Its stops, as indices into the map's stops, in reading order.
    stops: Vec<usize>,
    /// Whether all its glyphs are inside artifacts (a repeated header row,
    /// furniture), whose text is written for another place; a line with
    /// a decorative drawing in it (a badge) is the document's own.
    artifact: bool,
    /// For the line of an empty table cell's one stop, which ends no line
    /// of text, the cell's box, where a click finds it.
    cell: Option<Rect>,
}

/// The stretch of a glyph between two neighbouring stops.
#[derive(Debug, Clone)]
struct Segment {
    line: usize,
    file: FileId,
    bytes: Range<usize>,
    left: Abs,
    right: Abs,
}

/// The caret stops, lines and glyph segments of laid-out pages. It holds
/// no reference to the pages or the files: build it against the files the
/// pages were made from, before the next edit.
#[derive(Debug, Clone, Default)]
pub struct CaretMap {
    stops: Vec<Stop>,
    lines: Vec<Line>,
    segments: Vec<Segment>,
    paths: HashMap<EcoString, FileId>,
    names: HashMap<FileId, EcoString>,
    /// The boxes of table cells that hold text, by page: a click in one
    /// stays out of the empty cells beside it.
    cells: Vec<(usize, Rect)>,
}

/// How the text of a node maps to its file, found once per node.
#[derive(Clone)]
enum NodeText {
    /// It shows no text written as it is: it gives no stops.
    None,
    /// Its text is written in this file, whose node spans these bytes.
    In(FileId, Range<usize>),
    /// It is written in this file over these bytes, but not as it is
    /// shown, as a formula's symbols or an escape: no place inside it is a
    /// stop, but a selection over all of it covers its glyphs.
    Atom(FileId, Range<usize>),
    /// It is the whitespace between two other nodes, shown as one space
    /// however it is written: one grapheme over these bytes of the file.
    Space(FileId, Range<usize>),
}

impl CaretMap {
    /// The caret stops of the pages, against the files they were made
    /// from, each ligature split evenly between its graphemes.
    pub fn new(files: &dyn Files, pages: &[&Fragment]) -> Self {
        Self::build(files, pages, None)
    }

    /// The caret stops of the pages, as [`new`](Self::new) finds them,
    /// with the stops inside a ligature where the font's GDEF table puts
    /// its carets ([`Font::ligature_carets`]) when it gives one for each
    /// boundary of the graphemes the ligature shows, as editors place a
    /// caret inside a ligature. `fonts` are those the pages were laid out
    /// with ([`crate::fonts`]), whose faces the glyph runs name by index.
    ///
    /// [`Font::ligature_carets`]: folio_fonts::Font::ligature_carets
    pub fn with_fonts(files: &dyn Files, pages: &[&Fragment], fonts: &Fonts) -> Self {
        Self::build(files, pages, Some(fonts))
    }

    fn build(files: &dyn Files, pages: &[&Fragment], fonts: Option<&Fonts>) -> Self {
        let graphemes = GraphemeClusterSegmenter::new();
        let mut carets = LigatureCarets::new(fonts);
        let mut map = Self::default();
        let mut sources: HashMap<FileId, Source> = HashMap::new();
        let mut nodes: HashMap<u64, NodeText> = HashMap::new();
        // The order in which files first appear, which orders a page's
        // stops by file before offset.
        let mut rank: HashMap<FileId, usize> = HashMap::new();
        // Stops before sorting, with whether each is at the start of a
        // grapheme and the run's baseline, to break ties, and whether it is
        // an edge of whitespace between two nodes.
        let mut found: Vec<(Stop, bool, Abs, bool)> = Vec::new();
        // Whether a file has a grid's cells in it, and what each group's
        // node is, as tables go: found once each, as the map is made at
        // every keystroke.
        let mut grids: HashMap<FileId, bool> = HashMap::new();
        let mut kinds: HashMap<folio_component::SourceRef, Option<Cell>> = HashMap::new();
        for (page, fragment) in pages.iter().enumerate() {
            let first_found = found.len();
            // The empty table cells of the page given a stop.
            let mut cells_seen = HashSet::new();
            let placed = glyphs(fragment);
            let mut start = 0;
            // The page's lines start here in `map.lines`.
            let first_line = map.lines.len();
            while start < placed.len() {
                let run = placed[start].run;
                let mut end = start + 1;
                while end < placed.len() && std::ptr::eq(placed[end].run, run) {
                    end += 1;
                }
                let origin = placed[start].pos;
                let line = map.line_for(page, first_line, run, origin, &placed[start..end]);
                let rtl = is_rtl(run);
                for g in &placed[start..end] {
                    let (node, within) = &g.glyph.source;
                    if node.is_detached() || within.is_empty() {
                        continue;
                    }
                    let Some(id) = span(*node).id() else {
                        continue;
                    };
                    let source = match sources.entry(id) {
                        Entry::Occupied(entry) => entry.into_mut(),
                        Entry::Vacant(entry) => {
                            let (Some(source), Some(path)) = (files.source(id), files.path(id))
                            else {
                                continue;
                            };
                            map.paths.insert(path.clone(), id);
                            map.names.insert(id, path);
                            entry.insert(source)
                        }
                    };
                    let text = nodes
                        .entry(node.0)
                        .or_insert_with(|| node_text(source, id, *node))
                        .clone();
                    let spacer = matches!(text, NodeText::Space(..));
                    let (file, bytes, bounds) = match text {
                        NodeText::None => continue,
                        NodeText::Atom(file, whole) => {
                            let advance = g.glyph.x_advance.at(run.size);
                            map.segments.push(Segment {
                                line,
                                file,
                                bytes: whole,
                                left: g.pos.x.min(g.pos.x + advance),
                                right: g.pos.x.max(g.pos.x + advance),
                            });
                            continue;
                        }
                        NodeText::Space(file, whole) => {
                            let n = whole.len();
                            (file, whole, vec![0, n])
                        }
                        NodeText::In(file, whole) => {
                            let within = within.start as usize..within.end as usize;
                            let Some(bytes) = text_range(source, span(*node), within.clone())
                            else {
                                continue;
                            };
                            // A part past the node's text stands for the
                            // whole node, which is no place in its text.
                            if bytes.is_empty() || (bytes == whole && within.len() != whole.len()) {
                                continue;
                            }
                            let Some(shown) = source.text().get(bytes.clone()) else {
                                continue;
                            };
                            (file, bytes, graphemes.segment_str(shown).collect())
                        }
                    };
                    let next = rank.len();
                    rank.entry(file).or_insert(next);
                    let advance = g.glyph.x_advance.at(run.size);
                    let left = g.pos.x.min(g.pos.x + advance);
                    let right = g.pos.x.max(g.pos.x + advance);
                    let n = bounds.len().saturating_sub(1).max(1);
                    // Where the font puts a ligature's carets, from its
                    // left edge, one per inner boundary in reading order.
                    let inner = (n > 1)
                        .then(|| carets.of(run, g.glyph.id, n - 1, rtl))
                        .flatten();
                    let x_at = |k: usize| {
                        if let Some(inner) = &inner
                            && 0 < k
                            && k < n
                        {
                            return (left + inner[k - 1]).clamp(left, right);
                        }
                        let part = (right - left) * (k as f64 / n as f64);
                        if rtl { right - part } else { left + part }
                    };
                    for (k, &b) in bounds.iter().enumerate() {
                        found.push((
                            Stop {
                                page,
                                line,
                                x: x_at(k),
                                file,
                                offset: bytes.start + b,
                                rtl,
                            },
                            k + 1 < bounds.len(),
                            origin.y,
                            spacer,
                        ));
                    }
                    for (k, pair) in bounds.windows(2).enumerate() {
                        let (a, b) = (x_at(k), x_at(k + 1));
                        map.segments.push(Segment {
                            line,
                            file,
                            bytes: bytes.start + pair[0]..bytes.start + pair[1],
                            left: a.min(b),
                            right: a.max(b),
                        });
                    }
                }
                start = end;
            }
            // An empty table cell shows no glyph: a stop of its own where
            // typing writes the cell's text (#150, #160).
            let text_found = found.len();
            let mut cells = Vec::new();
            let whole = Rect::new(Point::zero(), fragment.size);
            group_boxes(fragment, Point::zero(), whole, &mut cells);
            for (node, instance, rect, row) in cells {
                if cells_seen.contains(&(node, instance)) {
                    // The same cell again: a box inside the cell's naming
                    // it too. Its first box has the stop.
                    continue;
                }
                let Some(id) = span(node).id() else {
                    continue;
                };
                let kind = match kinds.get(&node) {
                    Some(kind) => *kind,
                    None => {
                        let source = match sources.entry(id) {
                            Entry::Occupied(entry) => entry.into_mut(),
                            Entry::Vacant(entry) => {
                                let (Some(source), Some(path)) = (files.source(id), files.path(id))
                                else {
                                    continue;
                                };
                                map.paths.insert(path.clone(), id);
                                map.names.insert(id, path);
                                entry.insert(source)
                            }
                        };
                        let has_grid = *grids
                            .entry(id)
                            .or_insert_with(|| source.text().contains("grid"));
                        let kind = if has_grid {
                            table_cell(source, node)
                        } else {
                            None
                        };
                        kinds.insert(node, kind);
                        kind
                    }
                };
                let offset = match kind {
                    Some(Cell::Empty(offset)) => offset,
                    Some(Cell::Filled) => {
                        map.cells.push((page, rect));
                        continue;
                    }
                    None => continue,
                };
                if found[first_found..text_found]
                    .iter()
                    .any(|(stop, ..)| stop.file == id && stop.offset == offset)
                {
                    // Text already stands there: a cell of no width
                    // after another's last letter.
                    continue;
                }
                let next = rank.len();
                rank.entry(id).or_insert(next);
                cells_seen.insert((node, instance));
                let (line, rtl, x) = map.empty_cell_line(page, first_line, rect, row, |line| {
                    // The line's first stop in reading order.
                    found[first_found..]
                        .iter()
                        .filter(|(stop, ..)| stop.line == line)
                        .min_by_key(|(stop, ..)| (rank.get(&stop.file), stop.offset))
                        .is_some_and(|(stop, ..)| stop.rtl)
                });
                let size = map.lines[line].size;
                let baseline = map.lines[line].bottom - size / 4.0;
                found.push((
                    Stop {
                        page,
                        line,
                        x,
                        file: id,
                        offset,
                        rtl,
                    },
                    true,
                    baseline,
                    false,
                ));
            }
        }

        // Reading order: by page, then file, then offset; stops at one
        // offset by line, the one before the grapheme there first, where
        // a change of direction puts the end of the grapheme before
        // elsewhere, and then across.
        found.sort_by(|(a, al, ay, _), (b, bl, by, _)| {
            let key = |s: &Stop, leading: bool, y: Abs| {
                (
                    s.page,
                    rank[&s.file],
                    s.offset,
                    map.lines[s.line].top,
                    !leading,
                    y,
                    s.x,
                )
            };
            key(a, *al, *ay).cmp(&key(b, *bl, *by))
        });
        // The end of one glyph and the start of the next are one stop.
        found.dedup_by(|(b, _, _, bs), (a, _, _, a_spacer)| {
            let same = a.page == b.page
                && a.line == b.line
                && a.file == b.file
                && a.offset == b.offset
                && (a.x - b.x).to_pt().abs() < 0.01;
            if same {
                *a_spacer &= *bs;
            }
            same
        });
        // The edges of whitespace between nodes are stops only where they
        // stand apart from the text beside them, as beside an inline
        // formula: where they stand at the same place as a neighbouring
        // stop of text, as before the `*` of strong text, the caret would
        // seem not to move as it passed from one to the other.
        let beside_text = |i: usize, j: Option<usize>| {
            let (a, b) = (&found[i].0, j.and_then(|j| found.get(j)));
            b.is_some_and(|(b, _, _, spacer)| {
                !spacer && a.page == b.page && a.line == b.line && (a.x - b.x).to_pt().abs() < 0.01
            })
        };
        let keep: Vec<bool> = (0..found.len())
            .map(|i| {
                !found[i].3 || !(beside_text(i, i.checked_sub(1)) || beside_text(i, Some(i + 1)))
            })
            .collect();
        map.stops = found
            .into_iter()
            .zip(keep)
            .filter_map(|((stop, _, _, _), keep)| keep.then_some(stop))
            .collect();
        for (i, stop) in map.stops.iter().enumerate() {
            map.lines[stop.line].stops.push(i);
        }
        map
    }

    /// The line that a run of glyphs at `origin` on `page` joins, made
    /// where it joins none of the page's lines from `first` on.
    fn line_for(
        &mut self,
        page: usize,
        first: usize,
        run: &GlyphRun,
        origin: Point,
        placed: &[crate::span_map::Placed<'_>],
    ) -> usize {
        let size = run.size;
        let top = origin.y - size;
        let bottom = origin.y + size / 4.0;
        let (mut left, mut right) = (origin.x, origin.x);
        for g in placed {
            let advance = g.glyph.x_advance.at(size);
            left = left.min(g.pos.x.min(g.pos.x + advance));
            right = right.max(g.pos.x.max(g.pos.x + advance));
        }
        // Lines are made in painting order, so a run mostly joins one of
        // the last few.
        let artifact = placed.iter().all(|g| g.artifact);
        let candidates = (first..self.lines.len()).rev().take(16);
        for i in candidates {
            let line = &mut self.lines[i];
            let overlap = line.bottom.min(bottom) - line.top.max(top);
            let band = (line.bottom - line.top).min(bottom - top);
            let gap = (left - line.right).max(line.left - right).max(Abs::zero());
            // A run joins a line whose band it mostly shares, or whose band
            // holds its baseline: a radical or a tall delimiter of an inline
            // formula stands raised on a baseline of its own, its band
            // reaching above the line's.
            let shares = overlap >= band / 2.0 || (line.top <= origin.y && origin.y <= line.bottom);
            if shares && gap <= line.size.max(size) / 2.0 {
                line.top = line.top.min(top);
                line.bottom = line.bottom.max(bottom);
                line.left = line.left.min(left);
                line.right = line.right.max(right);
                line.size = line.size.max(size);
                line.artifact &= artifact;
                return i;
            }
        }
        self.lines.push(Line {
            page,
            top,
            bottom,
            left,
            right,
            size,
            stops: Vec::new(),
            artifact,
            cell: None,
        });
        self.lines.len() - 1
    }

    /// A line of its own for an empty cell's stop at `x`, in its box on
    /// `page`, which it keeps, so that a click anywhere in the cell finds
    /// it:
    /// as high as the text of a line of the page's from `first` on beside
    /// it within `row`, the box around the cell's (another cell of its
    /// row, whose middle is within the box's height), or a 10pt line below
    /// the top of the box. With the line, whether the row reads right to
    /// left, as the line beside it does by `rtl`, the direction of a
    /// line's first stop.
    fn empty_cell_line(
        &mut self,
        page: usize,
        first: usize,
        rect: Rect,
        row: Rect,
        rtl: impl Fn(usize) -> bool,
    ) -> (usize, bool, Abs) {
        let (top, bottom) = (rect.origin.y, rect.origin.y + rect.size.height);
        let (left, right) = (rect.origin.x, rect.origin.x + rect.size.width);
        let beside = (first..self.lines.len())
            .filter(|&i| {
                let l = &self.lines[i];
                let middle = (l.top + l.bottom) / 2.0;
                l.page == page
                    && l.cell.is_none()
                    && top <= middle
                    && middle <= bottom
                    && (l.right <= left || l.left >= right)
                    && row.origin.x <= l.left
                    && l.right <= row.origin.x + row.size.width
            })
            .min_by_key(|&i| ((self.lines[i].top - top).to_pt().abs() * 64.0) as i64);
        let (line_top, line_bottom, size, rtl) = match beside {
            Some(i) => {
                let l = &self.lines[i];
                (l.top, l.bottom, l.size, rtl(i))
            }
            None => {
                let size = Abs::pt(10.0).min(rect.size.height);
                let top = top + size / 4.0;
                // A row of empty cells reads as the page's nearest line.
                let nearest = (first..self.lines.len())
                    .filter(|&i| self.lines[i].page == page && self.lines[i].cell.is_none())
                    .min_by_key(|&i| {
                        let l = &self.lines[i];
                        let middle = (l.top + l.bottom) / 2.0;
                        let cell = rect.origin.y + rect.size.height / 2.0;
                        ((middle - cell).to_pt().abs() * 64.0) as i64
                    });
                (
                    top,
                    top + size + size / 4.0,
                    size,
                    nearest.is_some_and(&rtl),
                )
            }
        };
        let inset = (size / 2.0).min(rect.size.width / 2.0);
        let x = if rtl { right - inset } else { left + inset };
        self.lines.push(Line {
            page,
            top: line_top,
            bottom: line_bottom,
            left: x,
            right: x,
            size,
            stops: Vec::new(),
            artifact: false,
            cell: Some(rect),
        });
        (self.lines.len() - 1, rtl, x)
    }

    /// How many stops there are.
    pub fn len(&self) -> usize {
        self.stops.len()
    }

    /// Whether the pages show no text a caret can stand in.
    pub fn is_empty(&self) -> bool {
        self.stops.is_empty()
    }

    /// Every stop, in reading order: a stop's index is its place in it.
    pub fn stops(&self) -> &[Stop] {
        &self.stops
    }

    /// The stop at `index` in reading order.
    pub fn stop(&self, index: usize) -> Option<&Stop> {
        self.stops.get(index)
    }

    /// The project path of a stop's file, as [`Files::path`] gives it.
    pub fn path(&self, stop: &Stop) -> Option<&str> {
        self.names.get(&stop.file).map(EcoString::as_str)
    }

    /// Where the caret at stop `index` is drawn: as tall as its line.
    pub fn caret(&self, index: usize) -> Option<Caret> {
        let stop = self.stops.get(index)?;
        let line = &self.lines[stop.line];
        Some(Caret {
            page: stop.page,
            pos: Point::new(stop.x, line.top),
            height: line.bottom - line.top,
        })
    }

    /// The stop at byte `offset` of the file at `path`, the first in
    /// reading order where several stand there: the end of a line before
    /// the start of the next after a hyphen, and beside the grapheme that
    /// starts there before the end of the one before it where the
    /// direction changes between them. `None` where no glyph shows text written there, as in
    /// markup or between paragraphs.
    pub fn at(&self, path: &str, offset: usize) -> Option<usize> {
        let file = *self.paths.get(path)?;
        self.stops
            .iter()
            .position(|s| s.file == file && s.offset == offset)
    }

    /// The stop after `index` in reading order: across columns, floats and
    /// pages as the [module](self) describes.
    pub fn next(&self, index: usize) -> Option<usize> {
        (index + 1 < self.stops.len()).then_some(index + 1)
    }

    /// The stop before `index` in reading order.
    pub fn prev(&self, index: usize) -> Option<usize> {
        index.checked_sub(1).filter(|_| index <= self.stops.len())
    }

    /// The stop on the line after the line of stop `index` in reading
    /// order, nearest `x` across it: where the caret goes down a line,
    /// keeping the place across it had (`x`) when it started going up or
    /// down. From the last line of a column it goes to the first of the
    /// next column, and from the last of a page to the first of the next.
    /// The line after is that of the stop after the line's last: a line's
    /// stops follow each other in reading order, since its text is one
    /// stretch of source, except where a function writes text of its
    /// definition into it.
    pub fn down(&self, index: usize, x: Abs) -> Option<usize> {
        let line = &self.lines[self.stops.get(index)?.line];
        let next = *line.stops.last()? + 1;
        self.nearest(self.stops.get(next)?.line, x)
    }

    /// The stop on the line before the line of stop `index` in reading
    /// order, nearest `x` across it, as [`down`](Self::down) goes down.
    pub fn up(&self, index: usize, x: Abs) -> Option<usize> {
        let line = &self.lines[self.stops.get(index)?.line];
        let before = line.stops.first()?.checked_sub(1)?;
        self.nearest(self.stops[before].line, x)
    }

    /// The stop to the right of stop `index` as the eye sees it, where the
    /// Right arrow key moves a caret: the nearest stop of its line that
    /// stands further right, whichever way the text around runs, so that
    /// in mixed-direction text it moves steadily across the line rather
    /// than jumping at each change of direction. From the right end of a
    /// line it goes to the left end of the line after it in reading order
    /// where the line reads left to right (its first stop's direction), and
    /// of the line before it where it reads right to left.
    pub fn right(&self, index: usize) -> Option<usize> {
        self.across(index, true)
    }

    /// The stop to the left of stop `index` as the eye sees it, where the
    /// Left arrow key moves a caret, as [`right`](Self::right) moves right.
    /// From the left end of a line it goes to the right end of the line
    /// before it where the line reads left to right, and of the line after
    /// it where it reads right to left.
    pub fn left(&self, index: usize) -> Option<usize> {
        self.across(index, false)
    }

    /// The nearest stop across from stop `index`, rightwards or leftwards,
    /// or the end of the neighbouring line it enters there.
    fn across(&self, index: usize, rightwards: bool) -> Option<usize> {
        let stop = self.stops.get(index)?;
        let line = &self.lines[stop.line];
        // Stops a hair apart (a direction change, a zero-width glyph) count
        // as one place, so a key press always moves the caret visibly.
        let gap = Abs::pt(0.01);
        let beyond = |i: &usize| {
            let x = self.stops[*i].x;
            if rightwards {
                x > stop.x + gap
            } else {
                x < stop.x - gap
            }
        };
        let near = line.stops.iter().copied().filter(beyond).min_by(|&a, &b| {
            let (a, b) = (self.stops[a].x, self.stops[b].x);
            if rightwards { a.cmp(&b) } else { b.cmp(&a) }
        });
        if near.is_some() {
            return near;
        }
        // The neighbouring line: on in reading order where the key points
        // the way the line reads.
        let rtl = self.stops[*line.stops.first()?].rtl;
        let neighbour = if rightwards != rtl {
            self.stops.get(*line.stops.last()? + 1)?.line
        } else {
            self.stops[line.stops.first()?.checked_sub(1)?].line
        };
        // Entered from the side the caret leaves by: its left end going
        // right, its right end going left; the first in reading order of
        // the stops that stand there.
        let edge = |i: &usize| self.stops[*i].x;
        let stops = self.lines[neighbour].stops.iter().copied();
        if rightwards {
            stops.min_by_key(edge)
        } else {
            stops.max_by(|a, b| edge(a).cmp(&edge(b)).then(b.cmp(a)))
        }
    }

    /// The stop of a line nearest `x` across it.
    fn nearest(&self, line: usize, x: Abs) -> Option<usize> {
        self.lines[line]
            .stops
            .iter()
            .copied()
            .min_by_key(|&i| (self.stops[i].x - x).max(x - self.stops[i].x))
    }

    /// The stop nearest a point of page `page`, as a click places a caret:
    /// on the line whose band holds the point (an empty table cell's line,
    /// a point anywhere in its box, and none in the box of a cell that
    /// holds text), or else the nearest line,
    /// the nearest of its stops across. Lines side by side, as in columns,
    /// are told apart by how far across the point is from each.
    pub fn hit(&self, page: usize, point: Point) -> Option<usize> {
        let distance = |low: Abs, high: Abs, at: Abs| (low - at).max(at - high).max(Abs::zero());
        let inside = |cell: Rect| {
            cell.origin.x <= point.x
                && point.x <= cell.origin.x + cell.size.width
                && cell.origin.y <= point.y
                && point.y <= cell.origin.y + cell.size.height
        };
        let in_filled = self
            .cells
            .iter()
            .any(|&(p, cell)| p == page && inside(cell));
        let line = self
            .lines
            .iter()
            .filter(|l| l.page == page && !l.stops.is_empty())
            .min_by_key(|l| {
                // An empty cell's line takes a click anywhere in its box.
                match l.cell {
                    Some(cell) if inside(cell) => return (Abs::zero(), Abs::zero()),
                    // A click in the blank of a cell that holds text stays
                    // in that cell.
                    Some(_) if in_filled => return (Abs::inf(), Abs::zero()),
                    // Elsewhere, by how far the box is.
                    Some(cell) => {
                        return (
                            distance(cell.origin.y, cell.origin.y + cell.size.height, point.y),
                            distance(cell.origin.x, cell.origin.x + cell.size.width, point.x),
                        );
                    }
                    None => {}
                }
                (
                    distance(l.top, l.bottom, point.y),
                    distance(l.left, l.right, point.x),
                )
            })?;
        let line = self.stops[*line.stops.first()?].line;
        self.nearest(line, point.x)
    }

    /// The lines of page `page` whose middle stands within `within` (a
    /// page's body, which leaves out the lines of its margin column and
    /// its furniture), and that show no artifact, such as a header row
    /// repeated from an earlier page, each as its box and the last of its
    /// stops in reading order, top to bottom.
    pub fn line_ends(&self, page: usize, within: Rect) -> Vec<(Rect, usize)> {
        let inside = |x: Abs, y: Abs| {
            within.origin.x <= x
                && x <= within.origin.x + within.size.width
                && within.origin.y <= y
                && y <= within.origin.y + within.size.height
        };
        self.lines
            .iter()
            .filter(|l| {
                l.page == page
                    && !l.artifact
                    && l.cell.is_none()
                    && inside((l.left + l.right) / 2.0, (l.top + l.bottom) / 2.0)
            })
            .filter_map(|l| {
                let rect = Rect::new(
                    Point::new(l.left, l.top),
                    Size::new(l.right - l.left, l.bottom - l.top),
                );
                Some((rect, *l.stops.last()?))
            })
            .collect()
    }

    /// Where a caret at byte `offset` of a formula in the file at `path`
    /// is drawn, for the structural math editor (SPEC §12.4, "Editing
    /// objects"), whose caret stands between the items of a formula's
    /// slots ([`folio_edit::math::Formula`]) where text carets give none:
    /// at the left edge of the glyph whose node starts at the offset, else
    /// at the right edge of the one whose node ends there, else after the
    /// nearest glyph of the formula before it (`formula`, its bytes), as
    /// in an empty slot, which draws nothing. As tall as the glyph's line.
    pub fn math_caret(&self, path: &str, formula: Range<usize>, offset: usize) -> Option<Caret> {
        let file = *self.paths.get(path)?;
        let segments = || {
            self.segments.iter().filter(move |s| {
                s.file == file && formula.start <= s.bytes.start && s.bytes.end <= formula.end
            })
        };
        let (segment, x) = segments()
            .find(|s| s.bytes.start == offset)
            .map(|s| (s, s.left))
            .or_else(|| {
                segments()
                    .find(|s| s.bytes.end == offset)
                    .map(|s| (s, s.right))
            })
            .or_else(|| {
                segments()
                    .filter(|s| s.bytes.end <= offset)
                    .max_by_key(|s| (s.bytes.end, s.right))
                    .map(|s| (s, s.right))
            })
            .or_else(|| {
                segments()
                    .filter(|s| s.bytes.start >= offset)
                    .min_by_key(|s| (s.bytes.start, s.left))
                    .map(|s| (s, s.left))
            })?;
        let line = &self.lines[segment.line];
        Some(Caret {
            page: line.page,
            pos: Point::new(x, line.top),
            height: line.bottom - line.top,
        })
    }

    /// The byte offset in a formula nearest a point on page `page`: the
    /// edge of a glyph of the formula (`formula`, its bytes, in the file at
    /// `path`) nearest the point, its node's start at its left edge and
    /// its end at its right, as a click places the structural math
    /// editor's caret. `None` where the page shows none of the formula.
    pub fn math_hit(
        &self,
        path: &str,
        formula: Range<usize>,
        page: usize,
        point: Point,
    ) -> Option<usize> {
        let file = *self.paths.get(path)?;
        let distance = |low: Abs, high: Abs, at: Abs| (low - at).max(at - high).max(Abs::zero());
        self.segments
            .iter()
            .filter(|s| {
                s.file == file
                    && formula.start <= s.bytes.start
                    && s.bytes.end <= formula.end
                    && self.lines[s.line].page == page
            })
            .flat_map(|s| {
                let line = &self.lines[s.line];
                let dy = distance(line.top, line.bottom, point.y);
                [(s.left, s.bytes.start), (s.right, s.bytes.end)]
                    .map(|(x, offset)| ((dy, (x - point.x).max(point.x - x)), offset))
            })
            .min_by_key(|(key, _)| *key)
            .map(|(_, offset)| offset)
    }

    /// The rectangles that show the bytes `bytes` of the file at `path`
    /// selected: for each line, one for each stretch of the glyphs whose
    /// text lies in the bytes with no glyph outside them between, in page
    /// order and then from the top and from the left.
    pub fn selection(&self, path: &str, bytes: Range<usize>) -> Vec<Area> {
        let Some(&file) = self.paths.get(path) else {
            return Vec::new();
        };
        let chosen = |s: &Segment| {
            s.file == file && bytes.start <= s.bytes.start && s.bytes.end <= bytes.end
        };
        let mut parts: Vec<(usize, Abs, Abs)> = self
            .segments
            .iter()
            .filter(|s| chosen(s))
            .map(|s| (s.line, s.left, s.right))
            .collect();
        // Two stretches of a line are one rectangle where they touch, or
        // where nothing that is not selected stands between them, as the
        // space around a formula's symbols.
        let lines: HashSet<usize> = parts.iter().map(|p| p.0).collect();
        let mut others: HashMap<usize, Vec<(Abs, Abs)>> = HashMap::new();
        for s in &self.segments {
            if lines.contains(&s.line) && !chosen(s) {
                others.entry(s.line).or_default().push((s.left, s.right));
            }
        }
        let apart = |line: usize, from: Abs, to: Abs| {
            (to - from).to_pt() >= 0.01
                && others.get(&line).is_some_and(|o| {
                    o.iter()
                        .any(|&(left, right)| right > from + Abs::pt(0.01) && left < to)
                })
        };
        parts.sort_by_key(|&(line, left, _)| {
            let l = &self.lines[line];
            (l.page, l.top, line, left)
        });
        let mut out: Vec<(usize, Abs, Abs)> = Vec::new();
        for (line, left, right) in parts {
            match out.last_mut() {
                Some((l, _, r)) if *l == line && !apart(line, *r, left) => {
                    *r = (*r).max(right);
                }
                _ => out.push((line, left, right)),
            }
        }
        out.into_iter()
            .map(|(line, left, right)| {
                let l = &self.lines[line];
                Area {
                    page: l.page,
                    rect: Rect::new(
                        Point::new(left, l.top),
                        Size::new(right - left, l.bottom - l.top),
                    ),
                }
            })
            .collect()
    }
}

impl CaretMap {
    /// The map as data, for an editor that moves the caret on its own side
    /// of a process boundary at every key (SPEC §12.4): `paths`, the
    /// project paths of its files in the order they first appear; `lines`,
    /// each `{ page, top, bottom, left, right, size }` and, for an empty
    /// table cell's line, `cell`, its box as `[left, top, right, bottom]`;
    /// `stops`, in reading order, each `{ page, line, x, file, offset, rtl }`;
    /// `segments`, each glyph's stretch between two neighbouring stops,
    /// `{ line, file, start, end, left, right }`; and `cells`, the boxes of
    /// table cells that hold text, each `{ page, box }` as a line's
    /// `cell`. Lengths are in points
    /// from the page's top-left corner, `file` is an index into `paths`,
    /// `line` into `lines`, and `offset`, `start` and `end` are byte
    /// offsets in the file's text. What [`next`](Self::next),
    /// [`up`](Self::up), [`hit`](Self::hit) and the others answer can be
    /// computed from it alone, as they compute it.
    pub fn to_json(&self) -> serde_json::Value {
        use serde_json::json;
        let pt = |abs: Abs| abs.to_pt();
        let mut files: HashMap<FileId, usize> = HashMap::new();
        let mut paths: Vec<&str> = Vec::new();
        let mut index = |file: FileId| {
            *files.entry(file).or_insert_with(|| {
                paths.push(self.names.get(&file).map_or("", EcoString::as_str));
                paths.len() - 1
            })
        };
        let stops: Vec<serde_json::Value> = self
            .stops
            .iter()
            .map(|s| {
                json!({
                    "page": s.page,
                    "line": s.line,
                    "x": pt(s.x),
                    "file": index(s.file),
                    "offset": s.offset,
                    "rtl": s.rtl,
                })
            })
            .collect();
        let segments: Vec<serde_json::Value> = self
            .segments
            .iter()
            .map(|s| {
                json!({
                    "line": s.line,
                    "file": index(s.file),
                    "start": s.bytes.start,
                    "end": s.bytes.end,
                    "left": pt(s.left),
                    "right": pt(s.right),
                })
            })
            .collect();
        let lines: Vec<serde_json::Value> = self
            .lines
            .iter()
            .map(|l| {
                let mut line = json!({
                    "page": l.page,
                    "top": pt(l.top),
                    "bottom": pt(l.bottom),
                    "left": pt(l.left),
                    "right": pt(l.right),
                    "size": pt(l.size),
                });
                if let Some(cell) = l.cell {
                    line["cell"] = json!([
                        pt(cell.origin.x),
                        pt(cell.origin.y),
                        pt(cell.origin.x + cell.size.width),
                        pt(cell.origin.y + cell.size.height),
                    ]);
                }
                line
            })
            .collect();
        let cells: Vec<serde_json::Value> = self
            .cells
            .iter()
            .map(|&(page, cell)| {
                json!({
                    "page": page,
                    "box": [
                        pt(cell.origin.x),
                        pt(cell.origin.y),
                        pt(cell.origin.x + cell.size.width),
                        pt(cell.origin.y + cell.size.height),
                    ],
                })
            })
            .collect();
        json!({
            "paths": paths,
            "lines": lines,
            "cells": cells,
            "stops": stops,
            "segments": segments,
        })
    }
}

impl CaretMap {
    /// The editor's overlay of page `page` (SPEC §12.4): the caret at
    /// stop `caret`, where that stop is on the page, then the rectangles of
    /// the selection of bytes `selection.1` of the file at `selection.0`
    /// that are on the page, as [`selection`](Self::selection) gives them.
    /// The selection is painted first, so the caret stays on top.
    pub fn overlay(
        &self,
        page: usize,
        caret: Option<usize>,
        selection: Option<(&str, Range<usize>)>,
    ) -> folio_render::Overlay {
        let pt = |abs: Abs| abs.to_pt() as f32;
        let mut marks = Vec::new();
        if let Some((path, bytes)) = selection {
            marks.extend(
                self.selection(path, bytes)
                    .into_iter()
                    .filter(|area| area.page == page)
                    .map(|area| {
                        folio_render::Mark::Selection(folio_render::Rect {
                            x: pt(area.rect.origin.x),
                            y: pt(area.rect.origin.y),
                            width: pt(area.rect.size.width),
                            height: pt(area.rect.size.height),
                        })
                    }),
            );
        }
        if let Some(caret) = caret.and_then(|index| self.caret(index))
            && caret.page == page
        {
            marks.push(folio_render::Mark::Caret {
                x: pt(caret.pos.x),
                y: pt(caret.pos.y),
                height: pt(caret.height),
            });
        }
        folio_render::Overlay { marks }
    }
}

/// The caret positions of ligatures from their fonts' GDEF tables, read
/// once per glyph.
struct LigatureCarets<'a> {
    fonts: Option<&'a Fonts>,
    /// Each face read, by index, with its units per em.
    faces: HashMap<u32, Option<(folio_fonts::Font, f64)>>,
    /// The carets of each glyph of a face, in font units.
    glyphs: HashMap<(u32, u16), Option<Vec<i16>>>,
}

impl<'a> LigatureCarets<'a> {
    fn new(fonts: Option<&'a Fonts>) -> Self {
        Self {
            fonts,
            faces: HashMap::new(),
            glyphs: HashMap::new(),
        }
    }

    /// The distance of each inner caret of ligature `glyph` of `run` from
    /// the glyph's left edge, in reading order: `count` of them, or `None`
    /// where its font gives no such carets. Right to left, the first is
    /// the rightmost.
    fn of(&mut self, run: &GlyphRun, glyph: u16, count: usize, rtl: bool) -> Option<Vec<Abs>> {
        let fonts = self.fonts?;
        let id = run.font.0;
        let (font, em) = self
            .faces
            .entry(id)
            .or_insert_with(|| {
                let face = fonts.faces().get(usize::try_from(id).ok()?)?.font()?;
                let em = f64::from(face.metrics().units_per_em.max(1));
                Some((face, em))
            })
            .as_ref()?;
        let units = self
            .glyphs
            .entry((id, glyph))
            .or_insert_with(|| font.ligature_carets(glyph))
            .as_ref()?;
        if units.len() != count {
            return None;
        }
        let at = |u: &i16| run.size * (f64::from(*u) / em);
        Some(if rtl {
            units.iter().rev().map(at).collect()
        } else {
            units.iter().map(at).collect()
        })
    }
}

/// The boxes of the groups nested in a fragment that name a node, outside
/// artifacts (a header row repeated on a later page shows text written for
/// another place), each with its instance and the box of the group around
/// it (`parent` at the top).
fn group_boxes(
    fragment: &Fragment,
    at: Point,
    parent: Rect,
    out: &mut Vec<(folio_component::SourceRef, u64, Rect, Rect)>,
) {
    for (pos, item) in &fragment.items {
        if let folio_component::FragmentItem::Group(group) = item {
            if group.artifact {
                continue;
            }
            let origin = Point::new(at.x + pos.x, at.y + pos.y);
            if !group.source.is_detached() {
                out.push((
                    group.source,
                    group.instance,
                    Rect::new(origin, group.size),
                    parent,
                ));
            }
            group_boxes(group, origin, Rect::new(origin, group.size), out);
        }
    }
}

/// A table cell a group names.
#[derive(Copy, Clone)]
enum Cell {
    /// An empty cell, where typing writes its text at this offset.
    Empty(usize),
    /// A cell that holds something.
    Filled,
}

/// Whether `node` is a table cell, and if it is empty where typing writes
/// its text: a pipe row's cell of only spaces, after the first of them
/// (`| x |`), or the brackets of an empty `#cell[]`.
fn table_cell(source: &Source, node: folio_component::SourceRef) -> Option<Cell> {
    let found = source.find(span(node))?;
    let text = source.text();
    match found.kind() {
        SyntaxKind::Markup if found.parent_kind() == Some(SyntaxKind::TableRow) => {
            if !text[found.range()].trim().is_empty() {
                return Some(Cell::Filled);
            }
            let at = found.offset();
            Some(Cell::Empty(if text[at..].starts_with(' ') {
                at + 1
            } else {
                at
            }))
        }
        SyntaxKind::FuncCall if callee_is(&found, "cell") && in_grid(&found) => {
            // Its body in brackets, as a positional argument or after the
            // parentheses; any other body (a string, `body:`) or none
            // counts as held text, with no stop.
            let block = found
                .children()
                .filter(|c| c.kind() == SyntaxKind::Args)
                .flat_map(|a| a.children().collect::<Vec<_>>())
                .find(|c| c.kind() == SyntaxKind::ContentBlock);
            let Some(block) = block else {
                return Some(Cell::Filled);
            };
            let range = block.range();
            let inner = text.get(range.start + 1..range.end.saturating_sub(1));
            Some(match inner {
                Some(inner) if inner.trim().is_empty() => Cell::Empty(range.start + 1),
                _ => Cell::Filled,
            })
        }
        _ => None,
    }
}

/// Whether `call`'s callee is the name `name`.
fn callee_is(call: &LinkedNode<'_>, name: &str) -> bool {
    call.children()
        .next()
        .is_some_and(|c| c.get().leaf_text() == name)
}

/// Whether `node` stands in the body of a `#grid(..)[..]` call, as a
/// table's `#cell[..]` does, maybe inside calls that pass a grid's cells
/// through (D-596-1): a call named `cell` elsewhere is no cell.
fn in_grid(node: &LinkedNode<'_>) -> bool {
    const THROUGH: &[&str] = &["in-variant", "except-variant"];
    let mut at = node.parent();
    while let Some(parent) = at {
        if parent.kind() == SyntaxKind::FuncCall {
            if callee_is(parent, "grid") {
                return true;
            }
            if !THROUGH.iter().any(|name| callee_is(parent, name)) {
                return false;
            }
        }
        at = parent.parent();
    }
    false
}

/// How the text of the node a glyph names maps to its file: not at all
/// where the start of its text maps to the whole node, as a marker's or an
/// escape's does.
fn node_text(source: &Source, file: FileId, node: folio_component::SourceRef) -> NodeText {
    let Some(found) = source.find(span(node)) else {
        return NodeText::None;
    };
    let whole = found.range();
    if found.kind() == SyntaxKind::Space && !whole.is_empty() {
        return NodeText::Space(file, whole);
    }
    match text_range(source, span(node), 0..0) {
        Some(first) if first.is_empty() => NodeText::In(file, whole),
        Some(_) if !whole.is_empty() => NodeText::Atom(file, whole),
        _ => NodeText::None,
    }
}

/// Whether a run's glyphs run right to left: their text goes backwards
/// across them, or the one glyph's text starts with a right-to-left
/// letter.
fn is_rtl(run: &GlyphRun) -> bool {
    match (run.glyphs.first(), run.glyphs.last()) {
        (Some(first), Some(last)) if first.range.start != last.range.start => {
            first.range.start > last.range.start
        }
        _ => run.text.chars().find_map(strong).unwrap_or(false),
    }
}

/// Whether a character is strongly right to left, left to right, or
/// neither.
fn strong(c: char) -> Option<bool> {
    use unicode_bidi::BidiClass::{AL, L, R};
    match unicode_bidi::bidi_class(c) {
        R | AL => Some(true),
        L => Some(false),
        _ => None,
    }
}
