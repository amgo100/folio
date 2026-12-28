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
//! give no stops, and passes over it in one step. Where no text beside the
//! formula gives them, as at either end of a paragraph, the formula has
//! these stops itself. A selection over the
//! whole of a node shown as something other than its text, such as a
//! formula's symbol or an escape, covers its glyphs.
//!
//! An empty table cell and, on a map made with the build's [`Bodies`], the
//! empty body of an element that has a box on the page (a mark scheme's
//! empty answer) show no text: each has a stop of its own in its box,
//! where typing writes its text. The box of an element whose content the
//! variant leaves out but keeps the space of (a paper's answer space) has
//! none, and a point in it hits no stop (D-2041-1).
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

use std::cmp::Reverse;
use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use ecow::EcoString;
use folio_component::{
    Abs, BODY, ElementSchema, Fragment, FragmentItem, Glyph, GlyphRun, Location, Point,
    QualifiedName, Rect, Size, SourceRef, Target,
};
use folio_core::db::Build;
use folio_core::eval::{Element, Node, Value};
use folio_core::style::StyledNode;
use folio_edit::{given_by_name, may_be_content};
use folio_syntax::{FileId, LinkedNode, Source, SyntaxKind};
use icu_segmenter::GraphemeClusterSegmenter;

use crate::diag::Files;
use crate::span_map::{Index, NodeMap, glyphs, inline_formula, span};
use crate::{Failed, Fonts, Name, World};

mod rows;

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

/// Where a table cell that a page shows is written.
#[derive(Debug, Clone, PartialEq)]
struct CellPlace {
    page: usize,
    file: FileId,
    /// The bytes a caret in the cell stands in: between its pipes, or in
    /// the brackets of its `#cell[..]`, the spaces at its ends included.
    bytes: Range<usize>,
    /// Where the call of its grid starts, which tells its table.
    grid: usize,
}

/// The part of a table on a page or in one of its columns of text.
#[derive(Debug, Clone, PartialEq)]
struct TablePart {
    page: usize,
    rect: Rect,
    /// Where the table is written, one place for all the copies that a loop
    /// or a name makes of it.
    file: FileId,
    bytes: Range<usize>,
    /// Which of those copies it is of.
    copy: u64,
}

/// The box on a page of a table cell that holds text.
#[derive(Debug, Clone, PartialEq)]
struct CellBox {
    page: usize,
    rect: Rect,
    /// The part of its table that holds it, an index into the map's.
    table: Option<usize>,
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
    /// For the line of the one stop of an empty table cell or body, which
    /// ends no line of text, its box, where a click finds it.
    cell: Option<Rect>,
    /// The part of its table that holds an empty cell with this line.
    table: Option<usize>,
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
    cells: Vec<CellBox>,
    /// The parts of the pages' tables, by page, a table's in its order.
    tables: Vec<TablePart>,
    /// The boxes that keep the space of content the variant leaves out, by
    /// page: a click in one finds no stop.
    spaces: Vec<(usize, Rect)>,
    /// Where the table cells of each page are written, those that hold text
    /// and empty ones, for Tab to move the caret from one to the next.
    places: Vec<CellPlace>,
}

/// What a build's elements without text of their own on its pages are to a
/// caret, for the maps of those pages: the elements whose body is there to
/// type in, and those whose content the variant leaves out. Take it from
/// the build the pages are of, before the next edit.
#[derive(Debug, Clone, Default)]
pub struct Bodies {
    /// The elements shown whose body has nothing in it, with their schemas,
    /// by which a map finds the body's empty `[]` in the source.
    empty: HashMap<Location, Arc<ElementSchema>>,
    /// The elements whose content `display: hidden`, `space` or
    /// `placeholder(..)` leaves out, with a box in its place.
    closed: HashSet<Location>,
}

impl Bodies {
    /// Those of a version of a variant for a target; with `ghosts`, of the
    /// build that shows what the variant hides ([`crate::ghosts`]). None
    /// where the build fails before its content is selected. Fails as
    /// [`crate::pages_versioned`] does.
    pub fn new(
        world: &World,
        target: Target,
        variant: Option<&Name>,
        version: Option<&Name>,
        ghosts: bool,
    ) -> Result<Self, Failed> {
        crate::stage(world, || {
            let db = world.db();
            let project = world.project();
            let mut build =
                Build::versioned(db, project, target, variant.cloned(), version.cloned());
            if ghosts {
                build = build.with_ghosts(db);
            }
            let mut bodies = Self::default();
            let Some(selected) = folio_core::pipeline::select(db, build) else {
                return bodies;
            };
            let mut elements = HashSet::new();
            let mut bare = Vec::new();
            if let Some(root) = folio_core::pipeline::selected_root(db, build) {
                walk(root, &mut elements, &mut bare);
            }
            // The space of a part has the location of its element, which
            // may show the rest, and that of a template's block its own.
            bodies.closed.extend(
                selected
                    .spaces
                    .iter()
                    .filter(|s| s.part.is_none() || !elements.contains(&s.location))
                    .map(|s| s.location),
            );
            bodies.closed.extend(selected.replaced.iter().copied());
            let mut unplaced = HashSet::new();
            leave_body_out(&selected.styled.root, &mut unplaced);
            let mut schemas: HashMap<&QualifiedName, Option<Arc<ElementSchema>>> = HashMap::new();
            for element in bare {
                let at = element.location;
                if bodies.closed.contains(&at) || unplaced.contains(&at) {
                    continue;
                }
                let schema = schemas.entry(&element.name).or_insert_with(|| {
                    folio_core::model::schema(db, project, &element.name)
                        .cloned()
                        .map(Arc::new)
                });
                if let Some(schema) = schema {
                    bodies.empty.insert(at, schema.clone());
                }
            }
            bodies
        })
    }

    /// Takes the new numbers a reparse gave the nodes that name elements.
    pub(crate) fn renumber(&mut self, renumbered: &HashMap<SourceRef, SourceRef>) {
        let new = |at: &Location| {
            let source = *renumbered.get(&at.source)?;
            Some((*at, Location { source, ..*at }))
        };
        let moved: Vec<_> = self.closed.iter().filter_map(new).collect();
        for (old, _) in &moved {
            self.closed.remove(old);
        }
        self.closed.extend(moved.into_iter().map(|(_, at)| at));
        let moved: Vec<_> = self.empty.keys().filter_map(new).collect();
        let moved: Vec<_> = moved
            .into_iter()
            .filter_map(|(old, at)| Some((at, self.empty.remove(&old)?)))
            .collect();
        self.empty.extend(moved);
    }
}

/// Adds to `bare` the elements with an empty body among `element` and those
/// in it, and to `elements` where they all are.
fn walk<'a>(element: &'a Element, elements: &mut HashSet<Location>, bare: &mut Vec<&'a Element>) {
    elements.insert(element.location);
    // A drawing and a table hold primitives and cells, not text.
    let textless = element.name.namespace.is_none()
        && matches!(element.name.name.as_str(), "draw" | "group" | "grid");
    for (name, value) in element.fields.iter() {
        let Value::Content(content) = value else {
            continue;
        };
        let mut empty = !textless && name.as_str() == BODY;
        for node in content.nodes() {
            match node {
                Node::Element(child) => {
                    empty = false;
                    walk(child, elements, bare);
                }
                Node::Space(_) | Node::Parbreak(_) => {}
                _ => empty = false,
            }
        }
        if empty {
            bare.push(element);
        }
    }
}

/// How the text of a node maps to its file, found once per node.
enum NodeText {
    /// It shows no text written as it is: it gives no stops.
    None,
    /// Its text is written in this file, as the map says.
    In(NodeMap),
    /// It is written in this file over these bytes, but not as it is
    /// shown, as a formula's symbols or an escape: no place inside it is a
    /// stop, but a selection over all of it covers its glyphs.
    Atom(Range<usize>),
    /// It is the whitespace between two other nodes, shown as one space
    /// however it is written: one grapheme over these bytes of the file.
    Space(Range<usize>),
}

impl CaretMap {
    /// The caret stops of the pages, against the files they were made
    /// from, each ligature split evenly between its graphemes.
    pub fn new(files: &dyn Files, pages: &[&Fragment]) -> Self {
        Self::build(files, pages, None, &Bodies::default())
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
        Self::build(files, pages, Some(fonts), &Bodies::default())
    }

    /// The caret stops of the pages, as [`with_fonts`](Self::with_fonts)
    /// finds them, with those of the empty bodies of `bodies`, which must
    /// be of the build the pages are.
    pub fn with_bodies(
        files: &dyn Files,
        pages: &[&Fragment],
        fonts: &Fonts,
        bodies: &Bodies,
    ) -> Self {
        Self::build(files, pages, Some(fonts), bodies)
    }

    fn build(
        files: &dyn Files,
        pages: &[&Fragment],
        fonts: Option<&Fonts>,
        bodies: &Bodies,
    ) -> Self {
        let mut builder = Builder::new(files, fonts, bodies);
        let mut map = Self::default();
        for (page, fragment) in pages.iter().enumerate() {
            builder.rank(fragment);
            let beside = [page.checked_sub(1), Some(page + 1)]
                .map(|at| at.and_then(|at| pages.get(at)).copied());
            map.append(builder.page(page, fragment, beside));
        }
        map
    }

    /// Adds the map of a page after the pages of this one.
    fn append(&mut self, page: Self) {
        let (lines, stops) = (self.lines.len(), self.stops.len());
        let tables = self.tables.len();
        self.lines.extend(page.lines.into_iter().map(|mut line| {
            line.table = line.table.map(|table| table + tables);
            line.stops.iter_mut().for_each(|stop| *stop += stops);
            line
        }));
        self.stops.extend(page.stops.into_iter().map(|mut stop| {
            stop.line += lines;
            stop
        }));
        self.segments
            .extend(page.segments.into_iter().map(|mut segment| {
                segment.line += lines;
                segment
            }));
        self.paths.extend(page.paths);
        self.names.extend(page.names);
        self.cells.extend(page.cells.into_iter().map(|mut cell| {
            cell.table = cell.table.map(|table| table + tables);
            cell
        }));
        self.tables.extend(page.tables);
        self.spaces.extend(page.spaces);
        self.places.extend(page.places);
    }

    /// Notes that `part` of a table holds a cell: its index.
    fn table_part(&mut self, part: TablePart) -> usize {
        // Its cells follow each other, but for those of tables in them.
        let at = self.tables.iter().rposition(|t| *t == part);
        at.unwrap_or_else(|| {
            self.tables.push(part);
            self.tables.len() - 1
        })
    }

    /// Notes that the map shows text of file `id`, which `builder` read.
    fn see(&mut self, builder: &mut Builder<'_>, id: FileId) {
        if let Entry::Vacant(entry) = self.names.entry(id)
            && let Some(Read { path, .. }) = builder.file(id)
        {
            entry.insert(path.clone());
            self.paths.insert(path.clone(), id);
        }
    }

    /// The line that a run of glyphs at `origin` on `page`, the map's one
    /// page, joins, made where it joins none of the page's lines.
    fn line_for(
        &mut self,
        page: usize,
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
        let candidates = (0..self.lines.len()).rev().take(16);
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
            table: None,
        });
        self.lines.len() - 1
    }

    /// Makes one line of those of the text beside `piece`, with the stops
    /// `found` on them: the parts of a fraction may be too far apart to
    /// share a line, or too far from the baseline of the text. The lines of
    /// the stops before the formula and after it, and their baseline.
    fn join_formula(
        &mut self,
        piece: &FormulaPiece,
        found: &mut [(Stop, bool, Abs, bool)],
    ) -> ([usize; 2], Abs) {
        let near = Abs::pt(1.0);
        let (high, low) = (piece.baselines.0 - near, piece.baselines.1 + near);
        // The lines of text it stands in, each with its baseline. Words in
        // the formula keep the lines they are on.
        let mut text: Vec<(usize, Abs)> = Vec::new();
        let mut words: Vec<Stop> = Vec::new();
        for &(stop, _, baseline, _) in found.iter() {
            let line = &self.lines[stop.line];
            let gap = (piece.left - line.right).max(line.left - piece.right);
            let own = stop.file == piece.file
                && piece.bytes.start < stop.offset
                && stop.offset < piece.bytes.end;
            if own && piece.lines.contains(&stop.line) {
                words.push(stop);
            } else if !own
                && high <= baseline
                && baseline <= low
                && gap <= line.size / 2.0
                && !text.iter().any(|&(l, _)| l == stop.line)
            {
                text.push((stop.line, baseline));
            }
        }
        let Some(&(home, baseline)) = text.first() else {
            let middle = (piece.baselines.0 + piece.baselines.1) / 2.0;
            let first = words.iter().min_by_key(|s| s.offset);
            let last = words.iter().max_by_key(|s| s.offset);
            if let (Some(first), Some(last)) = (first, last) {
                return ([first.line, last.line], middle);
            }
            let own = piece.lines.iter().copied();
            let home = own.max_by_key(|&l| self.lines[l].size).unwrap_or_default();
            let line = &mut self.lines[home];
            line.top = line.top.min(piece.top);
            line.bottom = line.bottom.max(piece.bottom);
            line.left = line.left.min(piece.left);
            line.right = line.right.max(piece.right);
            return ([home; 2], middle);
        };
        for &(other, _) in text.iter().skip(1) {
            let Line {
                top,
                bottom,
                left,
                right,
                size,
                artifact,
                ..
            } = self.lines[other];
            let line = &mut self.lines[home];
            line.top = line.top.min(top);
            line.bottom = line.bottom.max(bottom);
            line.left = line.left.min(left);
            line.right = line.right.max(right);
            line.size = line.size.max(size);
            line.artifact &= artifact;
            for (stop, ..) in found.iter_mut().filter(|(s, ..)| s.line == other) {
                stop.line = home;
            }
            for segment in self.segments.iter_mut().filter(|s| s.line == other) {
                segment.line = home;
            }
        }
        let line = &mut self.lines[home];
        line.left = line.left.min(piece.left);
        line.right = line.right.max(piece.right);
        ([home; 2], baseline)
    }

    /// A line of its own for an empty cell's or body's stop at `x`, in its box on
    /// `page`, which it keeps, so that a click anywhere in the cell finds
    /// it:
    /// as high as the text of a line of the page's beside
    /// it within `row`, the box around the cell's (another cell of its
    /// row, whose middle is within the box's height), or a 10pt line below
    /// the top of the box. With the line, whether the row reads right to
    /// left, as the line beside it does by `rtl`, the direction of a
    /// line's first stop.
    fn empty_cell_line(
        &mut self,
        page: usize,
        rect: Rect,
        row: Rect,
        rtl: impl Fn(usize) -> bool,
    ) -> (usize, bool, Abs) {
        let (top, bottom) = (rect.origin.y, rect.origin.y + rect.size.height);
        let (left, right) = (rect.origin.x, rect.origin.x + rect.size.width);
        let beside = (0..self.lines.len())
            .filter(|&i| {
                let l = &self.lines[i];
                let middle = (l.top + l.bottom) / 2.0;
                l.cell.is_none()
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
                let whole = rect.size.height;
                // A body below its element's header has a box of no height.
                let below = whole == Abs::zero();
                let size = Abs::pt(10.0);
                let size = if below { size } else { size.min(whole) };
                let height = size + size / 4.0;
                // In a box lower than the line (an empty answer's, of its
                // padding alone) about its middle.
                let inset = if below {
                    Abs::zero()
                } else {
                    (size / 4.0).min((whole - height) / 2.0)
                };
                let top = top + inset;
                // A row of empty cells reads as the page's nearest line.
                let nearest = (0..self.lines.len())
                    .filter(|&i| self.lines[i].cell.is_none())
                    .min_by_key(|&i| {
                        let l = &self.lines[i];
                        let middle = (l.top + l.bottom) / 2.0;
                        let cell = rect.origin.y + rect.size.height / 2.0;
                        ((middle - cell).to_pt().abs() * 64.0) as i64
                    });
                (top, top + height, size, nearest.is_some_and(&rtl))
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
            table: None,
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
    ///
    /// In a table it goes down the cell and then to the cell under it, on
    /// the next page too, and from the last row to what follows the table;
    /// it enters a table in the cell of the first row under `x`.
    pub fn down(&self, index: usize, x: Abs) -> Option<usize> {
        self.vertical(index, x, true)
    }

    /// The stop on the line before the line of stop `index` in reading
    /// order, nearest `x` across it, as [`down`](Self::down) goes down.
    pub fn up(&self, index: usize, x: Abs) -> Option<usize> {
        self.vertical(index, x, false)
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
    /// on the line whose band holds the point (an empty table cell's or
    /// body's line, a point anywhere in its box, and none in the box of a
    /// cell that holds text), or else the nearest line,
    /// the nearest of its stops across. `None` in a box that keeps the
    /// space of content the variant leaves out, off any line in it: text
    /// typed there is not of the text beside it. Lines side by side, as in columns,
    /// are told apart by how far across the point is from each.
    pub fn hit(&self, page: usize, point: Point) -> Option<usize> {
        let distance = |low: Abs, high: Abs, at: Abs| (low - at).max(at - high).max(Abs::zero());
        let inside = |cell: Rect| holds(cell, point);
        // Where the innermost cell that holds the point holds an empty body
        // too, only the lines in it take the click.
        let own = self
            .cells
            .iter()
            .filter(|c| c.page == page && inside(c.rect))
            .map(|c| c.rect)
            .min_by_key(|cell| {
                // Sizes that differ by rounding alone are equal, here and
                // in the editor, which knows the edges.
                let size = |s: Abs| (s.to_pt() * 1000.0).round() as i64;
                (size(cell.size.height), size(cell.size.width))
            })
            .filter(|&cell| {
                self.lines
                    .iter()
                    .any(|l| l.page == page && l.cell.is_some_and(|b| within(b, cell)))
            });
        let in_filled = self.cells.iter().any(|c| c.page == page && inside(c.rect));
        let line = self
            .lines
            .iter()
            .filter(|l| l.page == page && !l.stops.is_empty())
            .filter(|l| {
                let Some(own) = own else { return true };
                match l.cell {
                    Some(body) => within(body, own),
                    // A long word's line may reach past the cell.
                    None => {
                        let middle = (l.top + l.bottom) / 2.0;
                        l.left <= own.origin.x + own.size.width
                            && own.origin.x <= l.right
                            && own.origin.y <= middle
                            && middle <= own.origin.y + own.size.height
                    }
                }
            })
            .map(|l| {
                // An empty cell's line takes a click anywhere in its box.
                match l.cell {
                    Some(cell) if inside(cell) => return ((Abs::zero(), Abs::zero()), l),
                    // A click in the blank of a cell that holds text stays
                    // in that cell.
                    Some(_) if in_filled && own.is_none() => return ((Abs::inf(), Abs::zero()), l),
                    // Elsewhere, by how far the box is.
                    Some(cell) => {
                        let far = (
                            distance(cell.origin.y, cell.origin.y + cell.size.height, point.y),
                            distance(cell.origin.x, cell.origin.x + cell.size.width, point.x),
                        );
                        return (far, l);
                    }
                    None => {}
                }
                let far = (
                    distance(l.top, l.bottom, point.y),
                    distance(l.left, l.right, point.x),
                );
                (far, l)
            })
            .min_by_key(|&(far, _)| far)?;
        let (far, line) = line;
        if far != (Abs::zero(), Abs::zero()) && self.in_space(page, point) {
            return None;
        }
        let line = self.stops[*line.stops.first()?].line;
        self.nearest(line, point.x)
    }

    /// Whether a point of page `page` is in a box that keeps the space of
    /// content the variant leaves out.
    fn in_space(&self, page: usize, point: Point) -> bool {
        self.spaces
            .iter()
            .any(|&(p, space)| p == page && holds(space, point))
    }

    /// The lines of page `page` whose middle stands within `within` (a
    /// page's body, which leaves out the lines of its margin column and
    /// its furniture), and that show no artifact, such as a header row
    /// repeated from an earlier page, each as its box and the last of its
    /// stops in reading order, top to bottom.
    pub fn line_ends(&self, page: usize, within: Rect) -> Vec<(Rect, usize)> {
        let inside = |x: Abs, y: Abs| holds(within, Point::new(x, y));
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
                    // The first of equals, as above: a formula made more
                    // than once has the caret in its first copy.
                    .min_by_key(|s| Reverse((s.bytes.end, s.right)))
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
    /// table cell's or body's line, `cell`, its box as `[left, top, right, bottom]`;
    /// `stops`, in reading order, each `{ page, line, x, file, offset, rtl }`;
    /// `segments`, each glyph's stretch between two neighbouring stops,
    /// `{ line, file, start, end, left, right }`; `cells`, the boxes of
    /// table cells that hold text, each `{ page, box }` as a line's
    /// `cell`; `spaces`, likewise, those that keep the space of content the
    /// variant leaves out; and `places`, where each table cell is written,
    /// `{ page, file, start, end, grid }`: the bytes between its pipes or
    /// brackets, and where the call of its grid starts. Lengths are in points
    /// from the page's top-left corner, `file` is an index into `paths`,
    /// `line` into `lines`, and `offset`, `start` and `end` are byte
    /// offsets in the file's text. What [`next`](Self::next),
    /// [`up`](Self::up), [`hit`](Self::hit) and the others answer can be
    /// computed from it alone, as they compute it.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(data(&[self])).expect("numbers and strings")
    }
}

/// The map as [`CaretMap::to_json`] writes it.
#[derive(serde::Serialize)]
struct Data<'a> {
    paths: Vec<&'a str>,
    lines: Vec<LineData>,
    cells: Vec<CellData>,
    tables: Vec<TableData>,
    spaces: Vec<CellData>,
    places: Vec<PlaceData>,
    stops: Vec<StopData>,
    segments: Vec<SegmentData>,
}

#[derive(serde::Serialize)]
struct LineData {
    page: usize,
    top: f64,
    bottom: f64,
    left: f64,
    right: f64,
    size: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    cell: Option<[f64; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    table: Option<usize>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    artifact: bool,
}

#[derive(serde::Serialize)]
struct CellData {
    page: usize,
    r#box: [f64; 4],
    #[serde(skip_serializing_if = "Option::is_none")]
    table: Option<usize>,
}

#[derive(serde::Serialize)]
struct TableData {
    page: usize,
    r#box: [f64; 4],
    file: usize,
    start: usize,
    end: usize,
    /// As text, since it may be longer than the whole numbers of JSON.
    copy: String,
}

#[derive(serde::Serialize)]
struct PlaceData {
    page: usize,
    file: usize,
    start: usize,
    end: usize,
    grid: usize,
}

#[derive(serde::Serialize)]
struct StopData {
    page: usize,
    line: usize,
    x: f64,
    file: usize,
    offset: usize,
    rtl: bool,
}

#[derive(serde::Serialize)]
struct SegmentData {
    line: usize,
    file: usize,
    start: usize,
    end: usize,
    left: f64,
    right: f64,
}

/// The maps of successive pages as one.
fn data<'a>(maps: &[&'a CaretMap]) -> Data<'a> {
    let edges = |rect: Rect| {
        [
            rect.origin.x.to_pt(),
            rect.origin.y.to_pt(),
            (rect.origin.x + rect.size.width).to_pt(),
            (rect.origin.y + rect.size.height).to_pt(),
        ]
    };
    let mut data = Data {
        paths: Vec::new(),
        lines: Vec::new(),
        cells: Vec::new(),
        tables: Vec::new(),
        spaces: Vec::new(),
        places: Vec::new(),
        stops: Vec::new(),
        segments: Vec::new(),
    };
    let mut files: HashMap<FileId, usize> = HashMap::new();
    // The files in the order of the stops of all the maps, then of the
    // glyphs and cells that give none.
    let mut paths = Vec::new();
    let mut index = |map: &'a CaretMap, file: FileId| {
        *files.entry(file).or_insert_with(|| {
            paths.push(map.names.get(&file).map_or("", EcoString::as_str));
            paths.len() - 1
        })
    };
    let mut first = 0;
    for map in maps {
        data.stops.extend(map.stops.iter().map(|s| StopData {
            page: s.page,
            line: first + s.line,
            x: s.x.to_pt(),
            file: index(map, s.file),
            offset: s.offset,
            rtl: s.rtl,
        }));
        first += map.lines.len();
    }
    let mut first = 0;
    for map in maps {
        data.segments
            .extend(map.segments.iter().map(|s| SegmentData {
                line: first + s.line,
                file: index(map, s.file),
                start: s.bytes.start,
                end: s.bytes.end,
                left: s.left.to_pt(),
                right: s.right.to_pt(),
            }));
        first += map.lines.len();
        let tables = data.tables.len();
        data.lines.extend(map.lines.iter().map(|l| LineData {
            page: l.page,
            top: l.top.to_pt(),
            bottom: l.bottom.to_pt(),
            left: l.left.to_pt(),
            right: l.right.to_pt(),
            size: l.size.to_pt(),
            cell: l.cell.map(edges),
            table: l.table.map(|table| tables + table),
            artifact: l.artifact,
        }));
        data.cells.extend(map.cells.iter().map(|c| CellData {
            page: c.page,
            r#box: edges(c.rect),
            table: c.table.map(|table| tables + table),
        }));
        data.tables.extend(map.tables.iter().map(|t| TableData {
            page: t.page,
            r#box: edges(t.rect),
            file: index(map, t.file),
            start: t.bytes.start,
            end: t.bytes.end,
            copy: format!("{:x}", t.copy),
        }));
        data.spaces
            .extend(map.spaces.iter().map(|&(page, rect)| CellData {
                page,
                r#box: edges(rect),
                table: None,
            }));
        data.places.extend(map.places.iter().map(|c| PlaceData {
            page: c.page,
            file: index(map, c.file),
            start: c.bytes.start,
            end: c.bytes.end,
            grid: c.grid,
        }));
    }
    data.paths = paths;
    data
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

/// The caret maps of a build's pages, each made when it is first asked for
/// (#1906): an editor needs the pages in view, not the hundred around them.
/// The map of a page is that page's part of the [`CaretMap`] of all pages.
///
/// It shares the pages, their files and fonts with what they were made
/// from, so it answers for them after the world has been edited.
#[derive(Clone)]
pub struct CaretPages {
    pages: Arc<Vec<Fragment>>,
    index: Arc<Index>,
    fonts: Fonts,
    bodies: Bodies,
    /// The order in which files first appear in the pages.
    rank: HashMap<FileId, usize>,
    maps: Vec<OnceLock<CaretMap>>,
}

impl std::fmt::Debug for CaretPages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let made = self.maps.iter().filter(|m| m.get().is_some()).count();
        f.debug_struct("CaretPages")
            .field("pages", &self.maps.len())
            .field("made", &made)
            .finish()
    }
}

/// The pages whose caret maps an editor asks for ([`CaretPages::wanted`]).
/// Each field adds pages.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CaretRequest {
    /// These pages.
    pub pages: Vec<usize>,
    /// The page of the first stop in reading order at this byte offset of
    /// a file, or where none stands there of the nearest stop after it, or
    /// else of the last before it.
    pub at: Option<CaretPlace>,
    /// Every page that shows text between these bytes of a file.
    pub range: Option<CaretRange>,
    /// The nearest page with a stop before this page and the nearest after
    /// it, where a caret that leaves the page goes, and the page itself.
    pub around: Option<usize>,
    /// The page of the first stop of the file at this path.
    pub file: Option<String>,
    /// The first page with a stop.
    pub first: bool,
    /// The last page with a stop.
    pub last: bool,
    /// Pages to leave out of the answer, as the editor has their maps.
    pub have: Vec<usize>,
}

/// A place in a file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CaretPlace {
    /// The file's project path.
    pub path: String,
    /// A byte offset in its text.
    pub offset: usize,
}

/// A range of a file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CaretRange {
    /// The file's project path.
    pub path: String,
    /// The first byte.
    pub start: usize,
    /// The byte after the last.
    pub end: usize,
}

impl CaretPages {
    /// The caret maps of `pages`, none of them made yet. `index` is the
    /// pages' index, whose files the maps are made against, and `fonts`
    /// are those the pages were laid out with. `bodies` are their build's.
    pub fn new(pages: Arc<Vec<Fragment>>, index: Arc<Index>, fonts: Fonts, bodies: Bodies) -> Self {
        let mut builder = Builder::new(&*index, None, &bodies);
        for page in pages.iter() {
            // Mostly the first pages show every file.
            if builder.rank.len() == index.files() {
                break;
            }
            builder.rank(page);
        }
        let rank = builder.rank;
        let maps = pages.iter().map(|_| OnceLock::new()).collect();
        Self {
            pages,
            index,
            fonts,
            bodies,
            rank,
            maps,
        }
    }

    /// The pages before and after page `page`.
    fn beside(&self, page: usize) -> [Option<&Fragment>; 2] {
        [page.checked_sub(1), Some(page + 1)].map(|at| self.pages.get(at?))
    }

    /// The map of page `page`, its stops and lines counted from the page's
    /// first, or `None` where there is no such page.
    pub fn page(&self, page: usize) -> Option<&CaretMap> {
        let fragment = self.pages.get(page)?;
        Some(self.maps[page].get_or_init(|| {
            let mut builder = Builder::new(&*self.index, Some(&self.fonts), &self.bodies);
            builder.rank.clone_from(&self.rank);
            builder.page(page, fragment, self.beside(page))
        }))
    }

    /// The map of all the pages as data ([`CaretMap::to_json`]), which it
    /// makes but does not keep.
    pub fn to_json(&self) -> serde_json::Value {
        let mut builder = Builder::new(&*self.index, Some(&self.fonts), &self.bodies);
        builder.rank.clone_from(&self.rank);
        let maps: Vec<CaretMap> = self
            .pages
            .iter()
            .enumerate()
            .map(|(page, fragment)| builder.page(page, fragment, self.beside(page)))
            .collect();
        serde_json::to_value(data(&maps.iter().collect::<Vec<_>>())).expect("numbers and strings")
    }

    /// The pages `request` asks for, in order, without those it has.
    pub fn wanted(&self, request: &CaretRequest) -> Vec<usize> {
        let has_stop = |&page: &usize| self.page(page).is_some_and(|map| !map.is_empty());
        let count = self.pages.len();
        let mut pages: BTreeSet<usize> = request.pages.iter().copied().collect();
        if let Some(at) = &request.at {
            pages.extend(self.page_at(&at.path, at.offset));
        }
        if let Some(range) = &request.range {
            let shown = self.index.shown(&range.path);
            pages.extend(
                shown
                    .filter(|(_, bytes)| range.start <= bytes.end && bytes.start <= range.end)
                    .map(|(page, _)| page),
            );
        }
        if let Some(page) = request.around.filter(|&page| page < count) {
            pages.insert(page);
            pages.extend((0..page).rev().find(has_stop));
            pages.extend((page + 1..count).find(has_stop));
        }
        if let Some(path) = &request.file {
            let shown: BTreeSet<usize> = self.index.shown(path).map(|(page, _)| page).collect();
            pages.extend(shown.into_iter().find(|&page| {
                self.page(page).is_some_and(|map| {
                    map.paths
                        .get(path.as_str())
                        .is_some_and(|&file| map.stops.iter().any(|s| s.file == file))
                })
            }));
        }
        if request.first {
            pages.extend((0..count).find(has_stop));
        }
        if request.last {
            pages.extend((0..count).rev().find(has_stop));
        }
        pages.retain(|page| *page < count && !request.have.contains(page));
        pages.into_iter().collect()
    }

    /// The caret maps of the pages `request` asks for, as JSON text: one
    /// map of them all, as [`CaretMap::to_json`] writes it, with `pages`,
    /// the pages it is of, those without a stop among them.
    pub fn answer(&self, request: &CaretRequest) -> String {
        #[derive(serde::Serialize)]
        struct Answer<'a> {
            pages: &'a [usize],
            #[serde(flatten)]
            data: Data<'a>,
        }
        let pages = self.wanted(request);
        let maps: Vec<&CaretMap> = pages.iter().filter_map(|&page| self.page(page)).collect();
        serde_json::to_string(&Answer {
            pages: &pages,
            data: data(&maps),
        })
        .expect("numbers and strings")
    }

    /// The page of the stop at `offset` of the file at `path`, or of the
    /// one nearest it ([`CaretRequest::at`]).
    fn page_at(&self, path: &str, offset: usize) -> Option<usize> {
        // A node's stops lie within its bytes, or at the ends of the inline
        // formula it is in, so the nodes nearest the
        // offset are looked at first, until none left can be nearer.
        let mut after: Vec<(usize, usize)> = Vec::new();
        let mut before: Vec<(usize, usize)> = Vec::new();
        for (page, bytes) in self.index.shown(path) {
            // Neighbouring glyphs mostly name the same node.
            let near = (bytes.start.max(offset), page);
            if bytes.end >= offset && after.last() != Some(&near) {
                after.push(near);
            }
            let near = (bytes.end.min(offset), page);
            if bytes.start < offset && before.last() != Some(&near) {
                before.push(near);
            }
        }
        let stops = |page: usize| {
            let map = self.page(page);
            let file = map.and_then(|map| map.paths.get(path).copied());
            map.into_iter()
                .flat_map(|map| &map.stops)
                .filter(move |stop| Some(stop.file) == file)
                .map(|stop| stop.offset)
        };
        after.sort_unstable();
        after.dedup();
        let mut best: Option<(usize, usize)> = None;
        for (bound, page) in after {
            if best.is_some_and(|best| best <= (bound, page)) {
                break;
            }
            let near = stops(page).filter(|&at| at >= offset).min();
            best = best.into_iter().chain(near.map(|at| (at, page))).min();
        }
        if let Some((_, page)) = best {
            return Some(page);
        }
        before.sort_unstable();
        before.dedup();
        for (bound, page) in before.into_iter().rev() {
            if best.is_some_and(|best| best >= (bound, page)) {
                break;
            }
            let near = stops(page).filter(|&at| at < offset).max();
            best = best.into_iter().chain(near.map(|at| (at, page))).max();
        }
        best.map(|(_, page)| page)
    }
}

/// Makes the maps of pages one by one, keeping what it finds out about the
/// nodes and files they show.
struct Builder<'a> {
    files: &'a dyn Files,
    graphemes: icu_segmenter::GraphemeClusterSegmenterBorrowed<'static>,
    carets: LigatureCarets<'a>,
    /// The files read; `None` for one not among `files`.
    sources: HashMap<FileId, Option<Read>>,
    nodes: HashMap<u64, NodeText>,
    /// The bytes of the inline formula around each node, where markup
    /// writes one, with those of the node.
    formulas: HashMap<u64, Option<InlineFormula>>,
    /// The order in which files first appear in the pages, which orders a
    /// page's stops by file before offset.
    rank: HashMap<FileId, usize>,
    /// What each group's node is, as tables go.
    kinds: HashMap<SourceRef, Option<TableCell>>,
    /// The bytes of the nodes that write tables.
    places: HashMap<SourceRef, Option<Range<usize>>>,
    /// The elements of the pages' build that show no text of their own.
    bodies: &'a Bodies,
}

/// The bytes of an inline formula and those of a node in it.
type InlineFormula = (Range<usize>, Range<usize>);

/// A file that pages show.
struct Read {
    source: Source,
    path: EcoString,
    /// Whether it may have a grid's cells in it.
    tables: bool,
}

/// The glyphs of an inline formula on one line of text. The parts of a
/// fraction may be on several lines of the map until
/// [`CaretMap::join_formula`] makes them one.
struct FormulaPiece {
    lines: Vec<usize>,
    file: FileId,
    /// Which of the copies that a loop or a name makes of it.
    copy: u64,
    /// The formula, its dollars included.
    bytes: Range<usize>,
    /// From the first of the nodes these glyphs show to the last.
    shown: Range<usize>,
    left: Abs,
    right: Abs,
    /// The highest and the lowest of the baselines of its glyphs.
    baselines: (Abs, Abs),
    /// The band of its glyphs.
    top: Abs,
    bottom: Abs,
}

/// The text a glyph shows.
enum Shown {
    /// All of a node that is not written as it is shown, at these bytes.
    Atom(FileId, Range<usize>),
    /// Text at these bytes, with its grapheme boundaries from their start.
    Text {
        file: FileId,
        bytes: Range<usize>,
        bounds: Vec<usize>,
        /// Whether it is the whitespace between two nodes.
        spacer: bool,
    },
}

impl<'a> Builder<'a> {
    fn new(files: &'a dyn Files, fonts: Option<&'a Fonts>, bodies: &'a Bodies) -> Self {
        Self {
            files,
            bodies,
            graphemes: GraphemeClusterSegmenter::new(),
            carets: LigatureCarets::new(fonts),
            sources: HashMap::new(),
            nodes: HashMap::new(),
            formulas: HashMap::new(),
            rank: HashMap::new(),
            kinds: HashMap::new(),
            places: HashMap::new(),
        }
    }

    /// The file `id`.
    fn file(&mut self, id: FileId) -> Option<&Read> {
        let files = self.files;
        self.sources
            .entry(id)
            .or_insert_with(|| {
                let source = files.source(id)?;
                Some(Read {
                    path: files.path(id)?,
                    tables: source.text().contains("grid"),
                    source,
                })
            })
            .as_ref()
    }

    /// The text that glyph `glyph` shows, or `None` where it shows none
    /// that is written in a file.
    fn shown(&mut self, glyph: &Glyph) -> Option<Shown> {
        let (node, within) = &glyph.source;
        if node.is_detached() || within.is_empty() {
            return None;
        }
        let id = span(*node).id()?;
        let source = &self.file(id)?.source.clone();
        let text = self
            .nodes
            .entry(node.0)
            .or_insert_with(|| node_text(source, *node));
        match text {
            NodeText::None => None,
            NodeText::Atom(whole) => Some(Shown::Atom(id, whole.clone())),
            NodeText::Space(whole) => Some(Shown::Text {
                file: id,
                bytes: whole.clone(),
                bounds: vec![0, whole.len()],
                spacer: true,
            }),
            NodeText::In(node) => {
                let within = within.start as usize..within.end as usize;
                let bytes = node.range(source, within.clone());
                let whole = node.whole();
                // A part past the node's text stands for the whole node,
                // which is no place in its text.
                if bytes.is_empty() || (bytes == *whole && within.len() != whole.len()) {
                    return None;
                }
                let shown = source.text().get(bytes.clone())?;
                Some(Shown::Text {
                    file: id,
                    bounds: self.graphemes.segment_str(shown).collect(),
                    bytes,
                    spacer: false,
                })
            }
        }
    }

    /// The inline formula that `glyph` is of, where markup writes it: its
    /// file, its bytes and those of the glyph's node.
    fn formula(&mut self, glyph: &Glyph) -> Option<(FileId, Range<usize>, Range<usize>)> {
        let node = glyph.source.0;
        let id = span(node).id()?;
        if !self.formulas.contains_key(&node.0) {
            let around = inline_formula(&self.file(id)?.source, node);
            self.formulas.insert(node.0, around);
        }
        let (formula, own) = self.formulas[&node.0].clone()?;
        Some((id, formula, own))
    }

    /// The file and the bytes of `node`.
    fn place(&mut self, node: SourceRef) -> Option<(FileId, Range<usize>)> {
        let id = span(node).id()?;
        if let Some(bytes) = self.places.get(&node) {
            return Some((id, bytes.clone()?));
        }
        let bytes = self.file(id).and_then(|read| {
            let found = read.source.find(span(node))?;
            Some(found.range())
        });
        self.places.insert(node, bytes.clone());
        Some((id, bytes?))
    }

    /// What the group that names `node` is, as tables go.
    fn cell(&mut self, node: SourceRef) -> Option<TableCell> {
        if let Some(kind) = self.kinds.get(&node) {
            return kind.clone();
        }
        let file = self.file(span(node).id()?)?;
        let kind = file
            .tables
            .then(|| table_cell(&file.source, node))
            .flatten();
        self.kinds.insert(node, kind.clone());
        kind
    }

    /// The empty bodies on a page laid out as `fragment`, outside tables'
    /// empty cells: each with its element's node, the offset where typing
    /// writes its text, the box to do it in and the box around that one.
    fn empty_bodies(&mut self, fragment: &Fragment) -> Vec<(SourceRef, usize, Rect, Rect)> {
        if self.bodies.empty.is_empty() {
            return Vec::new();
        }
        let mut found = Vec::new();
        let page = Rect::new(Point::zero(), fragment.size);
        outer_boxes(
            fragment,
            Point::zero(),
            page,
            &|at| self.bodies.empty.contains_key(at),
            &mut found,
        );
        let mut out = Vec::new();
        for (group, rect, around) in found {
            if self.cell(group.source).is_some() {
                continue;
            }
            let bodies = self.bodies;
            let Some(offset) = bodies.empty.get(&group.location()).and_then(|schema| {
                let file = self.file(span(group.source).id()?)?;
                empty_body(&file.source, group.source, schema)
            }) else {
                continue;
            };
            let mut best = None;
            let written = self.body_box(group, group.source, rect, around, 0, &mut best);
            let Some((key, mut rect, around)) = best else {
                continue;
            };
            if written && !key.0 {
                // Every box shows text written elsewhere, as a header's
                // title: clicks there are that text's, and the body starts
                // below it.
                rect = Rect::new(
                    Point::new(rect.origin.x, rect.origin.y + rect.size.height),
                    Size::new(rect.size.width, Abs::zero()),
                );
            }
            out.push((group.source, offset, rect, around));
        }
        out
    }

    /// Looks for the box where the body of `group`'s element would stand
    /// among `group`, at `rect`, and the boxes in it that name `node`, the
    /// element's: one without written text, then one without any (a
    /// number's cell has some), then the innermost, then the widest.
    /// Returns whether `group` shows written text.
    fn body_box(
        &mut self,
        group: &Fragment,
        node: SourceRef,
        rect: Rect,
        around: Rect,
        depth: usize,
        best: &mut Option<BodyBox>,
    ) -> bool {
        let shown = glyphs(group);
        let written = shown
            .iter()
            .any(|g| matches!(self.shown(g.glyph), Some(Shown::Text { .. })));
        if group.source == node && rect.size.width > Abs::zero() && rect.size.height > Abs::zero() {
            let key = (!written, shown.is_empty(), depth, rect.size.width);
            if best.as_ref().is_none_or(|(held, ..)| key > *held) {
                *best = Some((key, rect, around));
            }
        }
        for (pos, item) in &group.items {
            if let FragmentItem::Group(inner) = item
                && !inner.artifact
                && !self.bodies.closed.contains(&inner.location())
            {
                let origin = Point::new(rect.origin.x + pos.x, rect.origin.y + pos.y);
                let inside = Rect::new(origin, inner.size);
                self.body_box(inner, node, inside, rect, depth + 1, best);
            }
        }
        written
    }

    /// Ranks the files that `fragment` gives stops of after those of the
    /// pages ranked before it.
    fn rank(&mut self, fragment: &Fragment) {
        // Few pages show a file no page before showed, so only the glyphs
        // and boxes of files without a rank are looked at closely.
        for placed in glyphs(fragment) {
            let Some(id) = span(placed.glyph.source.0).id() else {
                continue;
            };
            if !self.rank.contains_key(&id)
                && (matches!(self.shown(placed.glyph), Some(Shown::Text { .. }))
                    || self.formula(placed.glyph).is_some())
            {
                self.rank.insert(id, self.rank.len());
            }
        }
        let mut boxes = Vec::new();
        let whole = Rect::new(Point::zero(), fragment.size);
        group_boxes(fragment, Point::zero(), whole, &mut boxes);
        for (group, ..) in boxes {
            let node = group.source;
            let Some(id) = span(node).id() else {
                continue;
            };
            if !self.rank.contains_key(&id)
                && self.cell(node).is_some_and(|cell| cell.empty.is_some())
            {
                self.rank.insert(id, self.rank.len());
            }
        }
        for (node, ..) in self.empty_bodies(fragment) {
            if let Some(id) = span(node).id()
                && !self.rank.contains_key(&id)
            {
                self.rank.insert(id, self.rank.len());
            }
        }
    }

    /// Whether `piece` of an inline formula on another page goes on in
    /// `fragment`, the page before that one or after it.
    fn goes_on(
        &mut self,
        piece: &FormulaPiece,
        (fragment, after): (Option<&Fragment>, bool),
    ) -> bool {
        let rest = if after {
            piece.shown.end..piece.bytes.end
        } else {
            piece.bytes.start..piece.shown.start
        };
        // Only where the page leaves something of the formula out.
        let left_out = |read: &Read| {
            let text = read.source.text().get(rest);
            text.is_some_and(|t| t.contains(|c: char| c != '$' && !c.is_whitespace()))
        };
        if !self.file(piece.file).is_some_and(left_out) {
            return false;
        }
        fragment.is_some_and(|fragment| {
            glyphs(fragment).iter().any(|g| {
                g.fragment.instance == piece.copy
                    && self
                        .formula(g.glyph)
                        .is_some_and(|(file, bytes, _)| file == piece.file && bytes == piece.bytes)
            })
        })
    }

    /// The map of page `page`, laid out as `fragment`, whose files are
    /// ranked, between the pages `before` and `after`.
    fn page(
        &mut self,
        page: usize,
        fragment: &Fragment,
        [before, after]: [Option<&Fragment>; 2],
    ) -> CaretMap {
        let (before, after) = ((before, false), (after, true));
        let mut map = CaretMap::default();
        // Stops before sorting, with whether each is at the start of a
        // grapheme and the run's baseline, to break ties, and whether it is
        // an edge of whitespace between two nodes.
        let mut found: Vec<(Stop, bool, Abs, bool)> = Vec::new();
        // The inline formulas, line by line, each with the box of its last
        // glyph.
        let mut pieces: Vec<(*const Fragment, FormulaPiece)> = Vec::new();
        // The empty table cells of the page given a stop.
        let mut cells_seen = HashSet::new();
        let mut places_seen = HashSet::new();
        let placed = glyphs(fragment);
        let mut start = 0;
        while start < placed.len() {
            let run = placed[start].run;
            let mut end = start + 1;
            while end < placed.len() && std::ptr::eq(placed[end].run, run) {
                end += 1;
            }
            let origin = placed[start].pos;
            let line = map.line_for(page, run, origin, &placed[start..end]);
            let rtl = is_rtl(run);
            for g in &placed[start..end] {
                let advance = g.glyph.x_advance.at(run.size);
                let left = g.pos.x.min(g.pos.x + advance);
                let right = g.pos.x.max(g.pos.x + advance);
                if let Some((file, bytes, own)) = self.formula(g.glyph) {
                    map.see(self, file);
                    let (top, bottom) = (origin.y - run.size, origin.y + run.size / 4.0);
                    // Glyphs of one box are on one line of text, and so are
                    // boxes whose bands mostly share their height.
                    let boxed: *const Fragment = g.fragment;
                    let copy = g.fragment.instance;
                    let at = pieces.iter().rposition(|(b, p)| {
                        let overlap = p.bottom.min(bottom) - p.top.max(top);
                        let band = (p.bottom - p.top).min(bottom - top);
                        (p.file, p.copy) == (file, copy)
                            && p.bytes == bytes
                            && (std::ptr::eq(*b, boxed) || overlap >= band / 2.0)
                    });
                    if let Some(at) = at {
                        let (b, p) = &mut pieces[at];
                        *b = boxed;
                        if !p.lines.contains(&line) {
                            p.lines.push(line);
                        }
                        p.left = p.left.min(left);
                        p.right = p.right.max(right);
                        p.shown = p.shown.start.min(own.start)..p.shown.end.max(own.end);
                        p.baselines.0 = p.baselines.0.min(origin.y);
                        p.baselines.1 = p.baselines.1.max(origin.y);
                        p.top = p.top.min(top);
                        p.bottom = p.bottom.max(bottom);
                    } else {
                        let piece = FormulaPiece {
                            lines: vec![line],
                            file,
                            copy,
                            bytes,
                            shown: own,
                            left,
                            right,
                            baselines: (origin.y, origin.y),
                            top,
                            bottom,
                        };
                        pieces.push((boxed, piece));
                    }
                }
                let (file, bytes, bounds, spacer) = match self.shown(g.glyph) {
                    None => continue,
                    Some(Shown::Atom(file, bytes)) => {
                        map.see(self, file);
                        map.segments.push(Segment {
                            line,
                            file,
                            bytes,
                            left,
                            right,
                        });
                        continue;
                    }
                    Some(Shown::Text {
                        file,
                        bytes,
                        bounds,
                        spacer,
                    }) => (file, bytes, bounds, spacer),
                };
                map.see(self, file);
                let n = bounds.len().saturating_sub(1).max(1);
                // Where the font puts a ligature's carets, from its
                // left edge, one per inner boundary in reading order.
                let inner = (n > 1)
                    .then(|| self.carets.of(run, g.glyph.id, n - 1, rtl))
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
        // The symbols of an inline formula give no stops. It has one at
        // each end, where the text beside it gives none: the formula starts
        // or ends its paragraph, its cell or its line (#2027).
        for (_, piece) in &pieces {
            let same = || {
                let all = pieces.iter().map(|(_, p)| p);
                all.filter(|p| {
                    (p.file, p.copy) == (piece.file, piece.copy) && p.bytes == piece.bytes
                })
            };
            let start = same().map(|p| p.shown.start).min();
            let end = same().map(|p| p.shown.end).max();
            let starts = start == Some(piece.shown.start) && !self.goes_on(piece, before);
            let ends_here = end == Some(piece.shown.end) && !self.goes_on(piece, after);
            let (lines, baseline) = map.join_formula(piece, &mut found);
            // A formula alone on its line reads as the page's nearest text.
            let away = |s: &Stop| {
                let l = &map.lines[s.line];
                (l.top - piece.bottom).max(piece.top - l.bottom)
            };
            let near = || found.iter().min_by_key(|(s, ..)| away(s));
            let mut on_line = found.iter().filter(|(s, ..)| lines.contains(&s.line));
            let rtl = on_line.next().or_else(near).is_some_and(|(s, ..)| s.rtl);
            let mut ends = Vec::new();
            for (at_start, offset, here) in [
                (true, piece.bytes.start, starts),
                (false, piece.bytes.end, ends_here),
            ] {
                let line = lines[usize::from(!at_start)];
                let x = if at_start == rtl {
                    piece.right
                } else {
                    piece.left
                };
                // The text beside this copy of the formula, not another's.
                let reach = (map.lines[line].size / 2.0).min((piece.right - piece.left) * 0.75);
                let given = found.iter().any(|(s, ..)| {
                    (s.line, s.file, s.offset) == (line, piece.file, offset)
                        && (s.x - x).max(x - s.x) <= reach
                });
                if here && !given {
                    let stop = Stop {
                        page,
                        line,
                        x,
                        file: piece.file,
                        offset,
                        rtl,
                    };
                    ends.push((stop, at_start, baseline, true));
                }
            }
            found.extend(ends);
        }
        // An empty table cell shows no glyph: a stop of its own where
        // typing writes the cell's text (#150, #160).
        let text_found = found.len();
        let mut empty = Vec::new();
        let mut cells = Vec::new();
        let whole = Rect::new(Point::zero(), fragment.size);
        group_boxes(fragment, Point::zero(), whole, &mut cells);
        for (group, rect, around, row) in cells {
            let (node, instance) = (group.source, group.instance);
            if cells_seen.contains(&(node, instance)) {
                // The same cell again: a box inside the cell's naming
                // it too. Its first box has the stop.
                continue;
            }
            let Some(id) = span(node).id() else {
                continue;
            };
            let Some(cell) = self.cell(node) else {
                continue;
            };
            // Layout sets the cells in the box of their table's part. A box
            // inside the cell's that names it too is none of them.
            let table = if around.source == node {
                None
            } else {
                self.place(around.source).map(|(file, bytes)| {
                    map.see(self, file);
                    map.table_part(TablePart {
                        page,
                        rect: row,
                        file,
                        bytes,
                        copy: around.instance,
                    })
                })
            };
            // Once, though a loop shows the cell in each of its rows.
            if let Some(grid) = cell.grid
                && places_seen.insert((id, cell.bytes.start))
            {
                map.see(self, id);
                map.places.push(CellPlace {
                    page,
                    file: id,
                    bytes: cell.bytes,
                    grid,
                });
            }
            let Some(offset) = cell.empty else {
                map.cells.push(CellBox { page, rect, table });
                continue;
            };
            if found[..text_found]
                .iter()
                .any(|(stop, ..)| stop.file == id && stop.offset == offset)
            {
                // Text already stands there: a cell of no width
                // after another's last letter.
                continue;
            }
            cells_seen.insert((node, instance));
            empty.push((id, offset, rect, row, table));
        }
        // So has the empty body of an element with a box (D-2041-1).
        for (node, offset, rect, around) in self.empty_bodies(fragment) {
            if let Some(id) = span(node).id() {
                empty.push((id, offset, rect, around, None));
            }
        }
        let mut spaces = Vec::new();
        if !self.bodies.closed.is_empty() {
            outer_boxes(
                fragment,
                Point::zero(),
                whole,
                &|at| self.bodies.closed.contains(at),
                &mut spaces,
            );
        }
        map.spaces
            .extend(spaces.into_iter().map(|(_, rect, _)| (page, rect)));
        for (id, offset, rect, row, table) in empty {
            map.see(self, id);
            let (line, rtl, x) = map.empty_cell_line(page, rect, row, |line| {
                // The line's first stop in reading order.
                found
                    .iter()
                    .filter(|(stop, ..)| stop.line == line)
                    .min_by_key(|(stop, ..)| (self.rank.get(&stop.file), stop.offset))
                    .is_some_and(|(stop, ..)| stop.rtl)
            });
            map.lines[line].table = table;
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

        // Reading order: by file, then offset; stops at one
        // offset by line, the one before the grapheme there first, where
        // a change of direction puts the end of the grapheme before
        // elsewhere, and then across.
        found.sort_by(|(a, al, ay, _), (b, bl, by, _)| {
            let key = |s: &Stop, leading: bool, y: Abs| {
                (
                    self.rank[&s.file],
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
            let same = a.line == b.line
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
                !spacer && a.line == b.line && (a.x - b.x).to_pt().abs() < 0.01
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
/// another place), each with its box, and the group around it with its own
/// (`parent` at the top).
fn group_boxes<'a>(
    fragment: &'a Fragment,
    at: Point,
    parent: Rect,
    out: &mut Vec<(&'a Fragment, Rect, &'a Fragment, Rect)>,
) {
    for (pos, item) in &fragment.items {
        if let FragmentItem::Group(group) = item {
            if group.artifact {
                continue;
            }
            let origin = Point::new(at.x + pos.x, at.y + pos.y);
            if !group.source.is_detached() {
                out.push((group, Rect::new(origin, group.size), fragment, parent));
            }
            group_boxes(group, origin, Rect::new(origin, group.size), out);
        }
    }
}

/// Adds to `out` the elements in `node` whose render template doesn't show
/// their body, so that text typed in it would show nowhere.
fn leave_body_out(node: &StyledNode, out: &mut HashSet<Location>) {
    if let Some(template) = &node.template
        && template.placed().is_some()
        && !template
            .shown_placements()
            .iter()
            .any(|(name, only)| only.is_none() && name.as_str() == BODY)
    {
        out.insert(node.location);
    }
    for child in &node.children {
        leave_body_out(child, out);
    }
}

/// A box an empty body could stand in ([`Builder::body_box`]), with what
/// chooses between them and the box around it.
type BodyBox = ((bool, bool, usize, Abs), Rect, Rect);

/// The outermost groups in a fragment, outside artifacts, that name an
/// element `named` holds for, each with its box and the box around it.
fn outer_boxes<'f>(
    fragment: &'f Fragment,
    at: Point,
    parent: Rect,
    named: &dyn Fn(&Location) -> bool,
    out: &mut Vec<(&'f Fragment, Rect, Rect)>,
) {
    for (pos, item) in &fragment.items {
        if let FragmentItem::Group(group) = item
            && !group.artifact
        {
            let origin = Point::new(at.x + pos.x, at.y + pos.y);
            let rect = Rect::new(origin, group.size);
            if named(&group.location()) {
                out.push((group, rect, parent));
            } else {
                outer_boxes(group, origin, rect, named, out);
            }
        }
    }
}

/// Whether a rectangle stands in another, but for a hair of rounding.
fn within(rect: Rect, outer: Rect) -> bool {
    let slack = Abs::pt(0.01);
    outer.origin.x - slack <= rect.origin.x
        && rect.origin.x + rect.size.width <= outer.origin.x + outer.size.width + slack
        && outer.origin.y - slack <= rect.origin.y
        && rect.origin.y + rect.size.height <= outer.origin.y + outer.size.height + slack
}

/// Whether a rectangle holds a point, its edges included.
fn holds(rect: Rect, point: Point) -> bool {
    rect.origin.x <= point.x
        && point.x <= rect.origin.x + rect.size.width
        && rect.origin.y <= point.y
        && point.y <= rect.origin.y + rect.size.height
}

/// Where typing writes the body of the element of `schema` that the call
/// `node` makes, where that body is written empty: in the brackets after
/// the call's parentheses that evaluation gives to the body, with nothing
/// but spaces in them: after these, where a space or a break typed first
/// leaves the caret.
fn empty_body(source: &Source, node: SourceRef, schema: &ElementSchema) -> Option<usize> {
    let found = source.find(span(node))?;
    if found.kind() != SyntaxKind::FuncCall {
        return None;
    }
    let args = found.children().find(|c| c.kind() == SyntaxKind::Args)?;
    let mut named = Vec::new();
    // The arguments by position, each with whether it may be content.
    let mut given = Vec::new();
    let mut closed = false;
    for arg in args.children() {
        match arg.kind() {
            SyntaxKind::Spread => return None,
            SyntaxKind::Named => {
                // `override@exam:` names no field.
                if arg.children().all(|c| c.kind() != SyntaxKind::At) {
                    named.extend(arg.children().next().map(|c| c.get().full_text()));
                }
            }
            SyntaxKind::RightParen => closed = true,
            SyntaxKind::LeftParen | SyntaxKind::Comma => {}
            kind if kind.is_trivia() => {}
            kind => {
                let block = kind == SyntaxKind::ContentBlock;
                let after = closed || args.children().next()?.kind() == SyntaxKind::ContentBlock;
                given.push((arg.range(), may_be_content(arg.get()), block && after));
            }
        }
    }
    let named: Vec<&str> = named.iter().map(EcoString::as_str).collect();
    let content: Vec<bool> = given.iter().map(|&(_, content, _)| content).collect();
    let bound = schema.bind_positional(&given_by_name(schema, named), &content);
    let body = bound.iter().position(|field| *field == Some(BODY))?;
    let (range, _, true) = given.get(body)? else {
        return None;
    };
    let end = range.end.checked_sub(1)?;
    let inner = source.text().get(range.start + 1..end)?;
    inner.trim().is_empty().then_some(end)
}

/// A table cell a group names.
#[derive(Debug, Clone)]
struct TableCell {
    /// The bytes a caret in it stands in, as [`CellPlace::bytes`].
    bytes: Range<usize>,
    /// Where the call of its grid starts, where the file writes it around
    /// the cell.
    grid: Option<usize>,
    /// For an empty cell, where typing writes its text.
    empty: Option<usize>,
}

/// Whether `node` is a table cell, and if it is empty where typing writes
/// its text: a pipe row's cell of only spaces, after the first of them
/// (`| x |`), or the brackets of an empty `#cell[]`.
fn table_cell(source: &Source, node: SourceRef) -> Option<TableCell> {
    let found = source.find(span(node))?;
    let text = source.text();
    match found.kind() {
        SyntaxKind::Markup if found.parent_kind() == Some(SyntaxKind::TableRow) => {
            let at = found.offset();
            let empty = text[found.range()].trim().is_empty();
            // From the pipe before it to the pipe after it, or the end of a
            // row written without a closing pipe: the row's own spaces.
            let row = found.parent()?.range();
            let blank = |c: char| c == ' ' || c == '\t';
            let before = &text[row.start..at];
            let start = at - (before.len() - before.trim_end_matches(blank).len());
            let after = &text[found.range().end..];
            let end = text.len() - after.trim_start_matches(blank).len();
            Some(TableCell {
                bytes: start..end,
                grid: grid_around(&found),
                empty: empty.then(|| at + usize::from(text[at..].starts_with(' '))),
            })
        }
        SyntaxKind::FuncCall if callee_is(&found, "cell") => {
            let grid = Some(grid_around(&found)?);
            // Its body in brackets, as a positional argument or after the
            // parentheses; any other body (a string, `body:`) or none
            // counts as held text, with no stop.
            let block = found
                .children()
                .filter(|c| c.kind() == SyntaxKind::Args)
                .flat_map(|a| a.children().collect::<Vec<_>>())
                .find(|c| c.kind() == SyntaxKind::ContentBlock);
            let Some(block) = block else {
                return Some(TableCell {
                    bytes: found.range(),
                    grid,
                    empty: None,
                });
            };
            let range = block.range();
            let bytes = range.start + 1..range.end.saturating_sub(1);
            let empty = text
                .get(bytes.clone())
                .is_some_and(|inner| inner.trim().is_empty());
            Some(TableCell {
                empty: empty.then_some(bytes.start),
                bytes,
                grid,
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

/// Where the `#grid(..)[..]` call starts whose body `node` stands in, as a
/// table's rows and `#cell[..]` do, maybe inside calls that pass a grid's
/// cells through (D-596-1): a call named `cell` elsewhere is no cell.
fn grid_around(node: &LinkedNode<'_>) -> Option<usize> {
    const THROUGH: &[&str] = &["in-variant", "except-variant"];
    let mut at = node.parent();
    while let Some(parent) = at {
        if parent.kind() == SyntaxKind::FuncCall {
            if callee_is(parent, "grid") {
                return Some(parent.offset());
            }
            if !THROUGH.iter().any(|name| callee_is(parent, name)) {
                return None;
            }
        }
        at = parent.parent();
    }
    None
}

/// How the text of the node a glyph names maps to its file: not at all
/// where the start of its text maps to the whole node, as a marker's or an
/// escape's does.
fn node_text(source: &Source, node: SourceRef) -> NodeText {
    let Some(found) = source.find(span(node)) else {
        return NodeText::None;
    };
    let whole = found.range();
    if found.kind() == SyntaxKind::Space && !whole.is_empty() {
        return NodeText::Space(whole);
    }
    let map = NodeMap::new(source, &found);
    if map.range(source, 0..0).is_empty() {
        NodeText::In(map)
    } else {
        NodeText::Atom(whole)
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
