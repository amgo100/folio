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
//! may have several on one line.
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

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::ops::Range;

use ecow::EcoString;
use folio_component::{Abs, Fragment, GlyphRun, Point, Rect, Size};
use folio_syntax::{FileId, Source};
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
}

/// How the text of a node maps to its file, found once per node.
#[derive(Clone)]
enum NodeText {
    /// It shows no text written as it is: it gives no stops.
    None,
    /// Its text is written in this file, whose node spans these bytes.
    In(FileId, Range<usize>),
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
        // grapheme and the run's baseline, to break ties.
        let mut found: Vec<(Stop, bool, Abs)> = Vec::new();
        for (page, fragment) in pages.iter().enumerate() {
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
                    let NodeText::In(file, whole) = text else {
                        continue;
                    };
                    let within = within.start as usize..within.end as usize;
                    let Some(bytes) = text_range(source, span(*node), within.clone()) else {
                        continue;
                    };
                    // A part past the node's text stands for the whole
                    // node, which is no place in its text.
                    if bytes.is_empty() || (bytes == whole && within.len() != whole.len()) {
                        continue;
                    }
                    let Some(shown) = source.text().get(bytes.clone()) else {
                        continue;
                    };
                    let next = rank.len();
                    rank.entry(file).or_insert(next);
                    let advance = g.glyph.x_advance.at(run.size);
                    let left = g.pos.x.min(g.pos.x + advance);
                    let right = g.pos.x.max(g.pos.x + advance);
                    let bounds: Vec<usize> = graphemes.segment_str(shown).collect();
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
        }

        // Reading order: by page, then file, then offset; stops at one
        // offset by line, the one before the grapheme there first, where
        // a change of direction puts the end of the grapheme before
        // elsewhere, and then across.
        found.sort_by(|(a, al, ay), (b, bl, by)| {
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
        found.dedup_by(|(b, _, _), (a, _, _)| {
            a.page == b.page
                && a.line == b.line
                && a.file == b.file
                && a.offset == b.offset
                && (a.x - b.x).to_pt().abs() < 0.01
        });
        map.stops = found.into_iter().map(|(stop, _, _)| stop).collect();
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
        let candidates = (first..self.lines.len()).rev().take(16);
        for i in candidates {
            let line = &mut self.lines[i];
            let overlap = line.bottom.min(bottom) - line.top.max(top);
            let band = (line.bottom - line.top).min(bottom - top);
            let gap = (left - line.right).max(line.left - right).max(Abs::zero());
            if overlap >= band / 2.0 && gap <= line.size.max(size) / 2.0 {
                line.top = line.top.min(top);
                line.bottom = line.bottom.max(bottom);
                line.left = line.left.min(left);
                line.right = line.right.max(right);
                line.size = line.size.max(size);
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
        });
        self.lines.len() - 1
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

    /// The stop of a line nearest `x` across it.
    fn nearest(&self, line: usize, x: Abs) -> Option<usize> {
        self.lines[line]
            .stops
            .iter()
            .copied()
            .min_by_key(|&i| (self.stops[i].x - x).max(x - self.stops[i].x))
    }

    /// The stop nearest a point of page `page`, as a click places a caret:
    /// on the line whose band holds the point, or else the nearest line,
    /// the nearest of its stops across. Lines side by side, as in columns,
    /// are told apart by how far across the point is from each.
    pub fn hit(&self, page: usize, point: Point) -> Option<usize> {
        let distance = |low: Abs, high: Abs, at: Abs| (low - at).max(at - high).max(Abs::zero());
        let line = self
            .lines
            .iter()
            .filter(|l| l.page == page && !l.stops.is_empty())
            .min_by_key(|l| {
                (
                    distance(l.top, l.bottom, point.y),
                    distance(l.left, l.right, point.x),
                )
            })?;
        let line = self.stops[*line.stops.first()?].line;
        self.nearest(line, point.x)
    }

    /// The rectangles that show the bytes `bytes` of the file at `path`
    /// selected: for each line, one for each stretch of the glyphs whose
    /// text lies in the bytes that stand next to each other, in page order
    /// and then from the top and from the left.
    pub fn selection(&self, path: &str, bytes: Range<usize>) -> Vec<Area> {
        let Some(&file) = self.paths.get(path) else {
            return Vec::new();
        };
        let mut parts: Vec<(usize, Abs, Abs)> = self
            .segments
            .iter()
            .filter(|s| s.file == file && bytes.start <= s.bytes.start && s.bytes.end <= bytes.end)
            .map(|s| (s.line, s.left, s.right))
            .collect();
        parts.sort_by_key(|&(line, left, _)| {
            let l = &self.lines[line];
            (l.page, l.top, line, left)
        });
        let mut out: Vec<(usize, Abs, Abs)> = Vec::new();
        for (line, left, right) in parts {
            match out.last_mut() {
                Some((l, _, r)) if *l == line && (left - *r).to_pt() < 0.01 => {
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
    /// each `{ page, top, bottom, left, right, size }`; `stops`, in
    /// reading order, each `{ page, line, x, file, offset, rtl }`; and
    /// `segments`, each glyph's stretch between two neighbouring stops,
    /// `{ line, file, start, end, left, right }`. Lengths are in points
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
                json!({
                    "page": l.page,
                    "top": pt(l.top),
                    "bottom": pt(l.bottom),
                    "left": pt(l.left),
                    "right": pt(l.right),
                    "size": pt(l.size),
                })
            })
            .collect();
        json!({
            "paths": paths,
            "lines": lines,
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

/// How the text of the node a glyph names maps to its file: not at all
/// where the start of its text maps to the whole node, as a marker's or an
/// escape's does.
fn node_text(source: &Source, file: FileId, node: folio_component::SourceRef) -> NodeText {
    let Some(found) = source.find(span(node)) else {
        return NodeText::None;
    };
    let whole = found.range();
    match text_range(source, span(node), 0..0) {
        Some(first) if first.is_empty() => NodeText::In(file, whole),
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
