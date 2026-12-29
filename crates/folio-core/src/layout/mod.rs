//! The layout stage (SPEC §7): the paragraph builder of §7.2, which breaks
//! shaped paragraphs into lines, and the page builder of §7.1, which breaks
//! a build's blocks and lines into pages of fragments.
//!
//! - **Line breaking** ([`linebreak`]): Knuth–Plass total fit over each
//!   paragraph's break opportunities, with a width per line index (the last
//!   repeating), so the irregular shapes of text wrap (§7.7) need no other
//!   algorithm. It runs in TeX's passes: without hyphenation, with it, and
//!   a final pass that breaks any paragraph, preferring loose lines to
//!   overfull ones. Past a deadline, total fit gives way to first fit,
//!   which the editor's typing path uses (§7.2).
//! - **Paragraph properties**: `leading` (the space between one line's
//!   descent and the next line's ascent), `indent` (of the first line),
//!   `align` (of lines that are not stretched: ragged ones and a justified
//!   paragraph's last), `justify`, and `protrusion`, which hangs
//!   punctuation and hyphens into the margin. `hyphenate` decides which
//!   hyphenation points the text stage finds.
//! - **The cache** ([`Cache`]): each paragraph's lines, keyed on its
//!   content, the style values the builder reads, and its line widths
//!   (SPEC §2.3). It is shared by every handle of the database, so an edit
//!   re-breaks only the paragraphs it changed.
//! - **Diagnostics**: overfull and underfull lines, at the source of the
//!   text they end with (§7.9). Each layout diagnostic has a code; those
//!   in [`DETAIL_CODES`] are shown only on request (`folio check
//!   --layout`), the others always.
//!
//! The [`lines()`] query breaks each of a build's paragraphs, in parallel,
//! at the content width of its block: the default page master's body less
//! the padding and borders of the blocks around it. It breaks by total
//! fit, without a deadline, so that its result is deterministic (§2.4).
//! The page builder reads its lines wherever a region has those widths.
//!
//! The page builder ([`pages()`]) works on one master with one body
//! region, and places figures in the flow where they stand:
//!
//! - **The flow**: the build's blocks and paragraphs flattened into leaves
//!   (paragraphs, and blocks without them) and the boundaries between
//!   them, which hold the blocks' spaces, padding and borders, and the
//!   cost of a page break there. Spaces collapse where they meet and are
//!   dropped at a page break; a block broken across pages is sliced.
//! - **Regions**: the page builder breaks each paragraph into lines at the
//!   width of the region it starts in, through the line-break cache, and a
//!   paragraph that continues on the next page keeps those breaks. Each
//!   page is laid out in the body of its master ([`PageMaster::region`]):
//!   the flow is built once for each body size the masters have, with its
//!   tables, measured spaces and `min-height` sized in that body, and a
//!   page starts at the same leaf of its master's flow. The height left
//!   for the flow can shrink as a page is filled, as footnotes make it;
//!   [`Regions`] holds test hooks that choose a page's master, vary its
//!   width and reserve space at its foot.
//! - **Breaking**: front to back, each page at its cheapest break, or in a
//!   PDF where it and the pages after it cost the least together, where
//!   a break costs how empty it leaves the page plus the penalties of the
//!   widow, orphan and keep constraints it goes against ([`WIDOW`],
//!   [`KEEP`], [`UNBREAKABLE`]); `break-before` forces one. Constraints are
//!   costs, not rules: the least-bad page wins, and the constraints it
//!   relaxes are warnings (§7.2).
//! - **Spaces** (SPEC §6.3): a block whose content `hidden` or
//!   `space` left out is sized from the content it measures, whose
//!   flow is built at the block's width and discarded: hidden content
//!   keeps that height with nothing drawn; answer space keeps its box and
//!   takes its ruled lines, its `space-height`, or the content's height
//!   times `space-allowance`, all times `space-scale`, whole, or, with
//!   `space-breakable: true`, in slices a page break may fall between.
//!   [`Pages::spaces`] holds the heights, which the Office writers will take.
//! - **Fragments**: each page a [`Fragment`](folio_component::Fragment)
//!   of the master's size, holding its body, which holds a fragment for
//!   each block with its background, borders, glyph runs, baselines and
//!   keep data.
//! - **The page cache** ([`PageCache`]): each page, keyed on the master,
//!   its region, the state coming into it (where it starts in the flow,
//!   which may be inside a paragraph) and the leaves and boundaries its
//!   builder read, so an edit re-breaks only the pages whose content it
//!   changed (§2.3).
//! - **The first pages** ([`pages_through`]): the pages through a given
//!   one, made as [`pages()`] makes them through the same page cache, for
//!   the preview, which lays out the visible pages before the rest
//!   (§12.2).
//!
//! This is the stage that becomes `folio-layout` (SPEC §2.2) once its
//! interface settles.

mod cache;
mod container;
mod cut;
mod flow;
mod footnote;
pub use self::footnote::{
    RULE_ABOVE as NOTE_RULE_ABOVE, SKIP as NOTE_SKIP, rule_length as note_rule_length,
};
mod furniture;
pub use self::furniture::{DrawnFurniture, FurniturePart, PartAlign, PieceBox, drawn_furniture};
mod grid;
mod inline;
pub mod linebreak;
mod master;
mod math;
mod overlay;
mod page;
mod page_backdrop;
mod paragraph;

mod set;
pub mod typing;

use crate::db::component_host;
pub(crate) use container::Containers;
pub(crate) use flow::draws_no_box;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use ecow::{EcoVec, eco_format};
use folio_component::{Abs, Location, Name, QualifiedName, Value};
use folio_syntax::{DiagSpan, SubRange};

pub use self::cache::{Cache, ExportKey, Exported, LaterBytes, MadeBytes, Stats, SvgFontsRead};
pub use self::flow::in_body;
pub use self::flow::{BoxText, FlowStats, KEEP, UNBREAKABLE, WIDOW, is_trailer};
pub use self::grid::{GridLayout, Grow, Place, Track, parse_tracks, place, size_tracks};
pub use self::inline::draws_box;
pub(crate) use self::inline::paints_box;
pub use self::linebreak::{Clock, Deadline, SystemClock};
pub(crate) use self::master::radii;
pub use self::master::{
    AlignContent, BaselineGrid, BlockBox, BreakBefore, Extend, GridAlign, GridSnap, MAX_RULE_LINES,
    PageMaster, Radius, Region, Rules, Sides,
};
pub(crate) use self::math::aspect_ratio;
use self::math::maths;
pub(crate) use self::math::{ChangedLabel, redraw, relook, resolve_again};
pub use self::math::{
    Display, InRow, LaidMath, Maths, Number, image_radii, image_size, image_view, in_row,
};
pub use self::math::{
    MAX_BACKDROP_STACK, Refit, backdrop as backdrop_items, backdrop_slice as backdrop_slice_items,
    background_grid, clip_below, drawing_items, grid_slice, refitted, resolve_backdrop, resolved,
    scaled, trim_grid,
};
pub(crate) use self::page::StepHides;
pub(crate) use self::page::redecorated;
pub(crate) use self::page::without;
pub use self::page::{
    Aligned, BesideLine, FILL, FirstPages, HandoutSlides, LineRef, MAX_ANSWER_SCALE, Overlaid,
    Page, PageCache, PageNumber, PageStats, Pages, Regions, Room, SINGLE_LETTER_STEPS, SizeBlock,
    SizeObject, SlideFields, SlideFurniture, SlideLabel, SpaceHeight, check_fitted,
    check_fitted_step, deck_pages, doc_fields, handout_slides, page_backdrop_pieces, pages,
    pages_through, paginate, placed_drawing, placed_slide, placed_states, rounded_shapes,
    ruled_lines, slide_furniture, slide_starts, slide_step_pages,
};
pub use self::page_backdrop::{
    PageBackdropLabel, PageBackdropPiece, PlacedPageBackdrop, ReservedRegion,
};
pub use self::paragraph::{
    Align, BoxMetrics, Hang, Line, LineSlot, Measures, ObjectBreak, ObjectMetrics, ParagraphInput,
    ParagraphLayout, ParagraphStyle, Piece, SegmentMetrics, layout_paragraph, measure_paragraph,
    object_offsets, pieces,
};

/// The objects the [`Regions::object`] hook sizes, here so that the test
/// hooks' types are all in this module.
pub use crate::text::TextObject;

pub use crate::fonts::MATH_FONT;

pub(crate) use crate::style::builtin;

use crate::db::{Build, Db, Project};
use crate::diag::{self, Diagnostic};
use crate::fonts::{Fonts, Request, fonts};
use crate::pipeline::step_styled;
use crate::style::{ComputedStyle, Properties};
use crate::text::{TableRole, Text, TextBlock, TextFlow, TextParagraph, TextSource, text};

/// How long total fit may take for a paragraph on the editor's typing path
/// before the paragraph is broken greedily instead (SPEC §7.2): pass
/// [`Deadline::after`]`(clock, TYPING_BUDGET)` as the deadline of
/// [`Cache::layout`], by a [`Clock`] of the host's ([`SystemClock`] where
/// the process has one). Greedy breaks are not cached, so the paragraph gets
/// total fit's breaks when it is next laid out without a deadline.
pub const TYPING_BUDGET: Duration = Duration::from_millis(5);

/// The paragraphs of a build broken into lines, in document order.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Lines {
    /// The width of the default page master's body.
    pub width: Abs,
    /// The paragraphs, in the order of the build's [`Text`],
    /// each shared with every build and revision that breaks an equal
    /// paragraph in the same width.
    pub paragraphs: EcoVec<Arc<ParagraphLayout>>,
    /// The slot of each paragraph's lines: the content width of the block
    /// whose content it is, and where that starts from the left of the
    /// body. A line's `x` is relative to its slot.
    pub slots: EcoVec<LineSlot>,
    /// The build's formulas laid out ([`Maths`]): the paragraphs were
    /// broken with their inline formulas' sizes, and the page builder
    /// draws them and sizes the blocks of displays.
    pub maths: Maths,
    /// The build's grids laid out in the body's width (SPEC §7.4): where
    /// their cells stand and how wide their columns are. The slots of the
    /// paragraphs in their cells are the cells' widths.
    pub grids: EcoVec<GridLayout>,
}

/// The paragraphs of a build broken into lines of the body's width, or
/// `None` when the document could not be styled. Reports overfull and
/// underfull lines, except for a layout pass of the page-number fixpoint
/// ([`Build::is_pass`]) and where the masters' bodies differ in width,
/// where [`pages()`] reports each at the width of the body it is placed in.
#[salsa::tracked(returns(ref))]
pub fn lines(db: &dyn Db, build: Build<'_>) -> Option<Lines> {
    let text = text(db, build).as_ref()?;
    let styled = step_styled(db, build)?;
    let props = &styled.properties;
    let width = PageMaster::of(&styled.page, props).body.size.width;
    let broken = broken_at(db, build, width, flow::GridRegions::Pages)?;
    // A layout pass of the page-number fixpoint reports nothing: the build
    // reports its own lines (`crate::pipeline::settle`). Where the masters'
    // bodies differ in width, the page builder reports each paragraph,
    // grid and display at the width of the body it is laid out in (#690).
    if !build.is_pass(db) && !masters_vary(styled, props) {
        let host = component_host(db, build.project(db));
        let containers = Containers::new(host.as_ref(), styled, build.target(db));
        let in_notes = PlacedInNotes::of(text, props, &containers);
        let extended = Extended::of(text, props, &containers);
        report_broken(
            db,
            build.project(db),
            props,
            text,
            &broken,
            &|i| !in_notes.paragraphs.contains(&i) && !extended.paragraphs.contains(&i),
            &|l| !in_notes.blocks.contains(&l) && !extended.grids.contains(&l),
        );
    }
    Some(broken.lines)
}

/// The paragraphs of a build broken into lines, and its grids laid out, in
/// a region `width` wide, such as the body of a master or a column of a
/// column set, each grid outside cells in all of its block's width there:
/// [`lines()`] where that is the default master's width and no grid stands
/// in a narrower region. Reports nothing.
pub fn lines_in<'db>(db: &'db dyn Db, build: Build<'db>, width: Abs) -> Option<&'db Lines> {
    let default = lines(db, build).as_ref()?;
    // A grid in a column is laid out there in the column's width already.
    if default.width == width && !default.grids.iter().any(|g| g.narrowed) {
        return Some(default);
    }
    lines_of_width(db, build, width).as_ref()
}

/// [`lines_in`] for a width that is not the default master's, kept per
/// build and width. The line-break cache holds what the page builder broke
/// at that width.
#[salsa::tracked(returns(ref))]
fn lines_of_width(db: &dyn Db, build: Build<'_>, width: Abs) -> Option<Lines> {
    broken_at(db, build, width, flow::GridRegions::Given).map(|broken| broken.lines)
}

/// [`lines_at`] a body `width` wide, for a build.
fn broken_at(
    db: &dyn Db,
    build: Build<'_>,
    width: Abs,
    regions: flow::GridRegions,
) -> Option<Broken> {
    let text = text(db, build).as_ref()?;
    let styled = step_styled(db, build)?;
    let host = component_host(db, build.project(db));
    let containers = Containers::new(host.as_ref(), styled, build.target(db));
    Some(lines_at(
        text,
        &styled.properties,
        fonts(db, build.project(db)),
        maths(db, build).unwrap_or_default(),
        db.layout_cache(),
        &containers,
        width,
        regions,
        &mut || db.unwind_if_revision_cancelled(),
    ))
}

/// The paragraphs of each note of `text` that the page builder reports,
/// those of `placed`, by the note's location, by index into the text. The
/// others may hold the same content, which only their place tells apart.
pub(super) fn note_paragraphs(
    text: &Text,
    placed: &PlacedInNotes,
) -> HashMap<Location, Vec<usize>> {
    let mut notes: Vec<&TextBlock> = text.notes.iter().collect();
    margin_blocks(&text.root, &mut notes);
    notes
        .into_iter()
        .map(|note| {
            let mut out = Vec::new();
            flow_paragraphs(note, &mut out);
            out.retain(|i| placed.paragraphs.contains(i));
            (note.location, out)
        })
        .collect()
}

/// Adds to `out` the blocks in `block` that stand in the margin beside its
/// flow (SPEC §7.6).
fn margin_blocks<'a>(block: &'a TextBlock, out: &mut Vec<&'a TextBlock>) {
    for child in &block.children {
        match child {
            TextFlow::Block(b) if b.margin => out.push(b),
            TextFlow::Block(b) => margin_blocks(b, out),
            TextFlow::Paragraph(_) => {}
        }
    }
}

/// The paragraphs of `block`, but for those of margin notes in it.
fn flow_paragraphs(block: &TextBlock, out: &mut Vec<usize>) {
    for child in &block.children {
        match child {
            TextFlow::Paragraph(i) => out.push(*i),
            TextFlow::Block(b) if !b.margin => flow_paragraphs(b, out),
            TextFlow::Block(_) => {}
        }
    }
}

/// What of a build's notes the page builder reports at the width it sets it
/// at: what its margin notes hold (sidenotes, margin figures and declared
/// notes; SPEC §7.6), and the tables and layout containers in its footnotes,
/// which are as wide as their page has them (D-1988-1). A margin note no
/// column sets is an error, and its lines are not reported (D-81-1).
#[derive(Default)]
pub(super) struct PlacedInNotes {
    /// The paragraphs, by index.
    pub paragraphs: HashSet<usize>,
    /// The blocks, displays among them.
    pub blocks: HashSet<Location>,
}

impl PlacedInNotes {
    pub(super) fn of(text: &Text, props: &Properties, containers: &Containers) -> Self {
        let mut out = Self::default();
        for note in &text.notes {
            out.add(note, note.margin, props, containers);
        }
        let mut blocks = Vec::new();
        margin_blocks(&text.root, &mut blocks);
        for block in blocks {
            out.add(block, true, props, containers);
        }
        out
    }

    /// Adds what `block` holds, all of it where `placed`.
    fn add(
        &mut self,
        block: &TextBlock,
        mut placed: bool,
        props: &Properties,
        containers: &Containers,
    ) {
        placed |= block.table.is_some() || containers.opened_by(&block.style, props);
        if placed {
            self.blocks.insert(block.location);
        }
        for child in &block.children {
            match child {
                TextFlow::Paragraph(i) if placed => {
                    self.paragraphs.insert(*i);
                }
                TextFlow::Block(b) if !b.margin => self.add(b, placed, props, containers),
                _ => {}
            }
        }
    }
}

/// What the body's blocks that ask for an extent (`extend`, SPEC §7.1)
/// hold: the page builder lays it out at the width of their extent on each
/// page, and reports its lines and grids there. What floats hold keeps the
/// body's width, as their blocks do.
#[derive(Default)]
pub(super) struct Extended {
    /// The paragraphs, by index, those of tables among them but in the flow
    /// of a layout container.
    pub paragraphs: HashSet<usize>,
    /// The grids of those tables, and those in the flow of any layout
    /// container the body holds: only the page knows how wide
    /// its regions are, as a column set may be one column
    /// (`column-min-lines`).
    pub grids: HashSet<Location>,
}

/// Where a block stands, for [`Extended`].
#[derive(Debug, Copy, Clone)]
struct Stand {
    /// Whether it is in a block that asks for an extent, which the page
    /// widens it with.
    extended: bool,
    /// Whether the page reports the grids there.
    page: bool,
    around: Around,
}

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
enum Around {
    /// The body's own flow, whose page opens a layout container for it
    /// where `columns` (#1120).
    Body { columns: bool },
    /// The flow of a layout container.
    Container,
    /// A cell of a grid, or a float that keeps the body's width.
    Apart,
}

impl Around {
    /// Whether the page builder sets it in a container's region.
    fn contained(self) -> bool {
        matches!(self, Self::Body { columns: true } | Self::Container)
    }
}

impl Extended {
    pub(super) fn of(text: &Text, props: &Properties, containers: &Containers) -> Self {
        let mut out = Self::default();
        let columns = containers.on_master(None).is_some();
        let body = Stand {
            extended: false,
            page: false,
            around: Around::Body { columns },
        };
        out.add(&text.root, props, containers, body);
        out
    }

    fn add(
        &mut self,
        block: &TextBlock,
        props: &Properties,
        containers: &Containers,
        mut at: Stand,
    ) {
        if block.margin {
            return;
        }
        let value = |name| block.style.value(props, builtin(props, name));
        if block.float {
            at.extended = false;
            if !at.around.contained() || flow::for_page(block, props) {
                (at.page, at.around) = (false, Around::Apart);
            }
        }
        // A block that names its master is on pages of its own.
        if let (Around::Body { .. }, Some(Value::Call(name, args))) =
            (at.around, value("break-before"))
            && name.as_str() == "page"
        {
            let on = |name: &Name| containers.on_master(Some(&name.as_str().into()));
            let columns = matches!(args.first(), Some(Value::Keyword(k)) if on(k).is_some());
            at.around = Around::Body { columns };
        }
        at.extended |=
            at.around != Around::Apart && matches!(value("extend"), Some(Value::Keyword(_)));
        if block.table.is_some() {
            let contained = at.around.contained();
            at.page |= at.extended || contained;
            // What a table in a container holds is reported as the body's.
            at.extended &= !contained;
            at.around = Around::Apart;
            if at.page && matches!(block.table, Some(TableRole::Grid { .. })) {
                self.grids.insert(block.location);
            }
        }
        // As are the lines of a container in a cell; its tables are the
        // page's.
        let mut inside = at;
        if containers.opened_by(&block.style, props) {
            inside.extended &= at.around != Around::Apart;
            (inside.page, inside.around) = (true, Around::Container);
        }
        for child in &block.children {
            match child {
                TextFlow::Paragraph(i) if inside.extended => {
                    self.paragraphs.insert(*i);
                }
                TextFlow::Paragraph(_) => {}
                TextFlow::Block(b) => {
                    // A slide's container is that of the area of its text
                    // (D-1640-1).
                    let at = match &block.areas {
                        Some(areas) if !flow::in_text_area(areas, b) => at,
                        _ => inside,
                    };
                    self.add(b, props, containers, at);
                }
            }
        }
    }
}

/// Whether the masters of a build's pages have bodies of more than one
/// width (SPEC §7.1).
pub(super) fn masters_vary(styled: &crate::style::Styled, props: &Properties) -> bool {
    let width = PageMaster::of(&styled.page, props).body.size.width;
    styled
        .masters
        .iter()
        .any(|m| PageMaster::of(&m.page, props).body.size.width != width)
}

/// Reports what lines broke at a width: overfull and underfull lines of the
/// paragraphs `paragraph` takes, by index into the build's text, and
/// overfull grids and displays whose element instances `block` takes;
/// never the content that spaces measure, which is not shown (SPEC §6.3),
/// nor the labels of drawings, which are set on lines of their own (§9.3).
pub(super) fn report_broken(
    db: &dyn Db,
    project: Project,
    props: &Properties,
    text: &Text,
    broken: &Broken,
    paragraph: &dyn Fn(usize) -> bool,
    block: &dyn Fn(Location) -> bool,
) {
    let Broken {
        lines,
        objects,
        display_widths,
    } = broken;
    // The content that spaces measure is not shown (SPEC §6.3).
    let (measured, measured_blocks) = measured_content(text);
    let labels = math::label_paragraphs(text);
    for (i, (p, layout)) in text.paragraphs.iter().zip(&lines.paragraphs).enumerate() {
        if !measured.contains(&i) && !labels.contains(&i) && paragraph(i) {
            report_lines(db, project, props, p, layout, &objects[i]);
        }
    }
    // A grid whose tracks need more than its width is overfull (SPEC
    // §7.4, §7.9).
    for grid in &lines.grids {
        if grid.overflow > Abs::zero()
            && !measured_blocks.contains(&grid.location)
            && block(grid.location)
        {
            diag::report(db, overfull_grid(grid.span, grid.overflow));
        }
    }
    // A display wider than its block is an overfull line (SPEC §7.9).
    for &(i, content) in display_widths {
        let location = text.maths[i].location;
        if measured_blocks.contains(&location) || !block(location) {
            continue;
        }
        let maths = &lines.maths;
        let Some(display) = maths.display(i) else {
            continue;
        };
        // The markers set beside it take the start of its first line.
        let lead = text.maths[i]
            .lead
            .and_then(|p| lines.paragraphs.get(p)?.lines.first().map(|l| l.width))
            .unwrap_or_default();
        let overflow = math::display_overflow(display, content, lead);
        if overflow.to_pt() > math::OVERFULL_DISPLAY {
            diag::report(db, overfull_display(text.maths[i].span, overflow));
        }
    }
}

/// The report of a display `overflow` wider than its space.
fn overfull_display(span: folio_syntax::Span, overflow: Abs) -> Diagnostic {
    Diagnostic::warning(
        span,
        eco_format!(
            "this display is overfull: {:.1}pt wider than its space",
            overflow.to_pt()
        ),
    )
    .with_code(codes::OVERFULL_LINE)
    .with_hint("break it into lines with `\\`, or align its lines at `&`")
}

/// The warning of the grid at `span`, whose columns are `overflow` wider
/// than its width.
fn overfull_grid(span: folio_syntax::Span, overflow: Abs) -> Diagnostic {
    Diagnostic::warning(
        span,
        eco_format!(
            "this grid is overfull: its columns are {:.1}pt wider than its space",
            overflow.to_pt()
        ),
    )
    .with_code(codes::OVERFULL_LINE)
    .with_hint("narrow its fixed `column-tracks`, or let its text break with `hyphenate: true`")
}

/// The paragraphs of a build's text broken into lines of a body `width`
/// wide ([`Lines`]), with its grids laid out at that width, and what the
/// reports of [`lines`] read: each paragraph's objects as it was broken
/// with them, and the widths of the blocks of displays. `check` runs
/// between paragraphs and may unwind.
#[allow(clippy::too_many_arguments)]
pub(super) fn lines_at(
    text: &Text,
    props: &Properties,
    fonts: &Fonts,
    maths: Maths,
    cache: &Cache,
    containers: &Containers,
    width: Abs,
    regions: flow::GridRegions,
    check: &mut dyn FnMut(),
) -> Broken {
    let mut metrics = FaceMetrics::new(fonts);
    let inputs: Vec<ParagraphInput<'_>> = text
        .paragraphs
        .iter()
        .map(|p| {
            let mut input = input_with(p, props, &mut metrics);
            input.objects = maths.metrics(&p.objects);
            input
        })
        .collect();
    // Grids are laid out from the measures of their cells' paragraphs:
    // their images at their natural widths, or at none where their width
    // is a ratio of their lines' (SPEC §7.4).
    let measure = |i: usize| paragraph_measures(&text.paragraphs[i], &inputs[i], cache);
    // The displays by the location of their element, each looked up once.
    let displays: HashMap<Location, usize> = text
        .maths
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, m)| m.display)
        .map(|(i, m)| (m.location, i))
        .collect();
    let display = |location: Location| {
        let i = *displays.get(&location)?;
        Some(maths.display(i)?.math.width)
    };
    let mut measurer = grid::Measurer {
        props,
        paragraph: &measure,
        display: &display,
        grids: HashMap::new(),
        memo: Some((cache, &text.paragraphs[..], &maths)),
        containers,
        measured: HashMap::new(),
        framed: Measures::default(),
        pictures: &text.pictures,
    };
    // Grids are sized from the content that their hidden cells measure,
    // as the variant that shows it sizes them (SPEC §6.3).
    let substituted;
    let (root, notes) = if text.spaces.iter().any(|s| s.measure.is_some()) {
        let spaces: HashMap<(Location, Option<Name>), &TextBlock> = text
            .spaces
            .iter()
            .filter_map(|s| Some(((s.location, s.part.clone()), s.measure.as_ref()?)))
            .collect();
        let notes: Vec<TextBlock> = text
            .notes
            .iter()
            .map(|n| with_measured(n, &spaces))
            .collect();
        substituted = (with_measured(&text.root, &spaces), notes);
        (&substituted.0, &substituted.1[..])
    } else {
        (&text.root, &text.notes[..])
    };
    let (slots, display_widths, grids) = flow::slots_with(
        root,
        notes,
        props,
        width,
        text.paragraphs.len(),
        &text.maths,
        &text.pictures,
        containers,
        regions,
        Some(&mut measurer),
    );
    let slots: EcoVec<LineSlot> = slots.into();
    // Images were sized before grids were laid out, in lines of the default
    // master's body and as wide as a grid: they are sized again in the
    // widths of their paragraphs' lines, as are the drawings that take a
    // part of them, as the page builder draws them (SPEC §7.2, D-1866-1).
    let mut inputs = inputs;
    for ((paragraph, input), slot) in text.paragraphs.iter().zip(&mut inputs).zip(&slots) {
        let maths = &maths;
        let follows = |o: &TextObject| o.image.is_some() || maths.fit(o).is_some();
        if !paragraph.objects.iter().any(follows) || input.objects.len() != paragraph.objects.len()
        {
            continue;
        }
        let indent = input.style.indent;
        input.objects = paragraph
            .objects
            .iter()
            .zip(input.objects.iter())
            .map(|(object, metrics)| in_slot(object, metrics, maths, slot.width, indent, cache))
            .collect();
    }
    // The paragraph builder places lines relative to their slots.
    let widths: Vec<[LineSlot; 1]> = slots
        .iter()
        .map(|s| {
            [LineSlot {
                offset: Abs::zero(),
                width: s.width,
            }]
        })
        .collect();
    let jobs: Vec<(ParagraphInput<'_>, &[LineSlot])> = inputs
        .into_iter()
        .zip(&widths)
        .map(|(input, slot)| (input, &slot[..]))
        .collect();
    // An edit stops the query between paragraphs (SPEC §2.3).
    let paragraphs: EcoVec<Arc<ParagraphLayout>> =
        cache.layout_all_checked(&jobs, check).into_iter().collect();

    let lines = Lines {
        width,
        paragraphs,
        slots,
        maths,
        grids: grids.into_iter().collect(),
    };
    let objects = jobs.into_iter().map(|(input, _)| input.objects).collect();
    Broken {
        lines,
        objects,
        display_widths,
    }
}

/// The measures of a paragraph whose input to the paragraph builder is
/// `input` (SPEC §7.4): its images at their natural widths, or at none
/// where their width is a ratio of their lines'. A drawing whose width is
/// such a part asks for no least width, as its lines give it one, and at
/// most for the width it was sized at before its lines were known
/// (D-1866-1).
pub(super) fn paragraph_measures(
    paragraph: &TextParagraph,
    input: &ParagraphInput<'_>,
    cache: &Cache,
) -> Measures {
    let part = |o: &TextObject| o.drawing.as_ref().is_some_and(|d| d.fraction.is_some());
    if paragraph.objects.iter().any(part) {
        let mut least = input.clone();
        let mut objects: Vec<ObjectMetrics> = input.objects.iter().copied().collect();
        for (object, metrics) in paragraph.objects.iter().zip(&mut objects) {
            if part(object) {
                *metrics = ObjectMetrics::default();
            }
        }
        least.objects = objects.into_iter().collect();
        return Measures {
            min: image_measures(paragraph, &least, cache).min,
            max: image_measures(paragraph, input, cache).max,
        };
    }
    image_measures(paragraph, input, cache)
}

/// [`paragraph_measures`] with the sizes `input` gives drawings.
fn image_measures(
    paragraph: &TextParagraph,
    input: &ParagraphInput<'_>,
    cache: &Cache,
) -> Measures {
    if !paragraph.objects.iter().any(|o| o.image.is_some()) {
        return cache.measures(input);
    }
    let mut input = input.clone();
    let mut objects: Vec<ObjectMetrics> = input.objects.iter().copied().collect();
    objects.resize(paragraph.objects.len(), ObjectMetrics::default());
    for (object, metrics) in paragraph.objects.iter().zip(&mut objects) {
        if let Some(image) = &object.image {
            *metrics = match &image.width {
                // Sized by their lines, as `math::image_size` reads them.
                Value::Ratio(_) | Value::Number(_) | Value::Int(_) => ObjectMetrics::default(),
                _ => {
                    math::laid_image(image, object.location, Abs::pt(1e6), Abs::zero(), None)
                        .metrics
                }
            };
        }
    }
    input.objects = objects.into_iter().collect();
    cache.measures(&input)
}

/// What [`lines_at`] gives.
pub(super) struct Broken {
    /// The lines.
    pub lines: Lines,
    /// The sizes of each paragraph's objects, as it was broken with them.
    pub objects: Vec<EcoVec<ObjectMetrics>>,
    /// The width of the content of each display's block, by its index
    /// into the build's formulas.
    pub display_widths: Vec<(usize, Abs)>,
}

/// The paragraphs of the content that spaces measure (SPEC §6.3), by index
/// into the build's text, and the element instances of its blocks: they
/// are laid out only to be measured.
fn measured_content(text: &Text) -> (HashSet<usize>, HashSet<Location>) {
    fn walk(block: &TextBlock, out: &mut (HashSet<usize>, HashSet<Location>)) {
        out.1.insert(block.location);
        for child in &block.children {
            match child {
                TextFlow::Paragraph(i) => {
                    out.0.insert(*i);
                }
                TextFlow::Block(b) => walk(b, out),
            }
        }
    }
    let mut out = (HashSet::new(), HashSet::new());
    for space in &text.spaces {
        if let Some(block) = &space.measure {
            walk(block, &mut out);
        }
    }
    out
}

/// `block` with each space's block holding the content it measures (SPEC
/// §6.3): what grids are sized from. It is never drawn.
pub(super) fn with_measured(
    block: &TextBlock,
    spaces: &HashMap<(Location, Option<Name>), &TextBlock>,
) -> TextBlock {
    let measure = spaces
        .get(&(block.location, block.part.clone()))
        .filter(|m| !std::ptr::eq(**m, block));
    let (children, table) = match measure {
        Some(measure) => (&measure.children, &measure.table),
        None => (&block.children, &block.table),
    };
    TextBlock {
        table: table.clone(),
        number: block.number.clone(),
        children: children
            .iter()
            .map(|child| match child {
                TextFlow::Block(b) => TextFlow::Block(with_measured(b, spaces)),
                paragraph => paragraph.clone(),
            })
            .collect(),
        ..block.clone()
    }
}

/// What the paragraph builder reads of a paragraph of the text stage: its
/// shaped text, the paragraph properties of its style, and the font size,
/// tracking and vertical metrics of each segment.
pub fn input<'a>(
    paragraph: &'a TextParagraph,
    props: &Properties,
    fonts: &Fonts,
) -> ParagraphInput<'a> {
    input_with(paragraph, props, &mut FaceMetrics::new(fonts))
}

fn input_with<'a>(
    paragraph: &'a TextParagraph,
    props: &Properties,
    metrics: &mut FaceMetrics<'_>,
) -> ParagraphInput<'a> {
    let mut style = paragraph_style(paragraph, props);
    if let Some(height) = line_height(&paragraph.style, props, style.font_size) {
        let font = metrics.reach(&paragraph.style, props, style.font_size);
        let (strut, leading) = paragraph::LineStrut::of(height, font);
        style.strut = Some(strut);
        style.leading = leading;
    }
    ParagraphInput {
        shaped: &paragraph.shaped,
        style,
        segments: (paragraph.segments.iter())
            .zip(&paragraph.shaped.paragraph.segments)
            .map(|(s, segment)| {
                let size = length(&s.style, props, "font-size");
                let heights = s
                    .face
                    .or_else(|| {
                        holds_formula(&paragraph.objects, &segment.range)
                            .then(|| metrics.text_face(&s.style, props))
                            .flatten()
                    })
                    .and_then(|face| metrics.get(face))
                    .unwrap_or(FALLBACK_HEIGHTS);
                // Raised text makes its line reach higher, lowered text
                // lower (SPEC §5.2).
                let shift = length(&s.style, props, "baseline-shift");
                SegmentMetrics {
                    size,
                    tracking: length(&s.style, props, "tracking"),
                    ascent: (size * heights.ascent + shift).max(Abs::zero()),
                    descent: (size * heights.descent - shift).max(Abs::zero()),
                    shift,
                    cap_height: size * heights.cap_height,
                    x_height: size * heights.x_height,
                    gap: s.gap,
                }
            })
            .collect(),
        objects: EcoVec::new(),
        boxes: if paragraph.boxes.is_empty() {
            EcoVec::new()
        } else {
            inline::box_metrics(&inline::boxes(paragraph, props), &paragraph.shaped)
        },
    }
}

/// Whether a segment of a paragraph's text is an inline formula: a line without
/// text that holds one is as tall as a line of text (SPEC §8.2, D-2057-1).
fn holds_formula(objects: &[TextObject], segment: &Range<usize>) -> bool {
    objects
        .get(objects.partition_point(|o| o.at < segment.start))
        .is_some_and(|o| o.at < segment.end && o.math.is_some())
}

/// The heights of a face, in ems.
#[derive(Debug, Copy, Clone)]
struct FaceHeights {
    ascent: f64,
    descent: f64,
    cap_height: f64,
    x_height: f64,
}

/// The heights of faces, each read once.
struct FaceMetrics<'a> {
    fonts: &'a Fonts,
    faces: HashMap<usize, Option<FaceHeights>>,
}

impl<'a> FaceMetrics<'a> {
    fn new(fonts: &'a Fonts) -> Self {
        Self {
            fonts,
            faces: HashMap::new(),
        }
    }

    /// The face that text in a computed style is set in: that of the first
    /// family of its `font` that the project has.
    fn text_face(&self, style: &ComputedStyle, props: &Properties) -> Option<usize> {
        let request = Request::of(style, props);
        (request.families.iter()).find_map(|f| self.fonts.select(f, request.variant))
    }

    fn get(&mut self, face: usize) -> Option<FaceHeights> {
        let fonts = self.fonts;
        *self.faces.entry(face).or_insert_with(|| {
            let font = fonts.faces()[face].font()?;
            let m = font.metrics();
            Some(FaceHeights {
                ascent: m.to_em(m.ascender),
                descent: -m.to_em(m.descender),
                cap_height: m.to_em(m.cap_height),
                x_height: m.to_em(m.x_height),
            })
        })
    }

    /// The heights of the face text in a style is set in: that of the first
    /// family of its `font` the project has.
    fn of_style(&mut self, style: &ComputedStyle, props: &Properties) -> FaceHeights {
        self.text_face(style, props)
            .and_then(|face| self.get(face))
            .unwrap_or(FALLBACK_HEIGHTS)
    }

    /// How far text of that face reaches above and below its baseline at
    /// `size`.
    fn reach(&mut self, style: &ComputedStyle, props: &Properties, size: Abs) -> (Abs, Abs) {
        let heights = self.of_style(style, props);
        (size * heights.ascent, size * heights.descent)
    }
}

/// How layout sets a line of plain text in a style, for the Office writers
/// (SPEC §7.2, §11.2, §11.3).
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct TextLineBox {
    /// How far it reaches above its baseline, without its leading.
    pub ascent: Abs,
    /// How far it reaches below it.
    pub descent: Abs,
    /// What stands between two of them, half above and half below each.
    pub leading: Abs,
    /// What `line-height` sets it by, `None` for `auto`.
    pub set: Option<LineHeightKind>,
}

/// What a `line-height` other than `auto` is.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum LineHeightKind {
    /// A number of the font size.
    Number,
    /// A length.
    Length,
}

impl TextLineBox {
    /// From one line's baseline to the next's.
    pub fn height(&self) -> Abs {
        self.ascent + self.descent + self.leading
    }
}

/// The [`TextLineBox`] of a style.
pub fn text_line_box(fonts: &Fonts, style: &ComputedStyle, props: &Properties) -> TextLineBox {
    let size = length(style, props, "font-size");
    let font = FaceMetrics::new(fonts).reach(style, props, size);
    let Some(height) = line_height(style, props, size) else {
        return TextLineBox {
            ascent: font.0,
            descent: font.1,
            leading: length(style, props, "leading"),
            set: None,
        };
    };
    let (strut, leading) = paragraph::LineStrut::of(height, font);
    TextLineBox {
        ascent: strut.ascent,
        descent: strut.descent,
        leading,
        set: match style.value(props, builtin(props, "line-height")) {
            Some(Value::Length(_)) => Some(LineHeightKind::Length),
            _ => Some(LineHeightKind::Number),
        },
    }
}

/// How far raised or lowered text of a style reaches above and below its
/// line's baseline, as a line counts it, by its capitals: zero for text that
/// is neither.
pub fn shifted_reach(fonts: &Fonts, style: &ComputedStyle, props: &Properties) -> (Abs, Abs) {
    let shift = length(style, props, "baseline-shift");
    if shift <= Abs::zero() {
        return (Abs::zero(), -shift);
    }
    let size = length(style, props, "font-size");
    let capitals = size * FaceMetrics::new(fonts).of_style(style, props).cap_height;
    (capitals + shift, Abs::zero())
}

/// How far apart `line-height` sets the lines of text `size` high (SPEC
/// §7.2): `None` for `auto`.
fn line_height(style: &ComputedStyle, props: &Properties, size: Abs) -> Option<Abs> {
    match style.value(props, builtin(props, "line-height"))? {
        Value::Length(height) => Some(*height),
        value => crate::style::number(value).map(|n| size * n),
    }
}

/// The heights of a segment without a face.
const FALLBACK_HEIGHTS: FaceHeights = FaceHeights {
    ascent: 0.8,
    descent: 0.2,
    cap_height: 0.7,
    x_height: 0.5,
};

/// Where layout sets a picture in its line by its own points (SPEC §7.1),
/// for the Office writers, which set it so by settings of their own (§11.2,
/// §11.3).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PlacedPicture {
    /// Its element.
    pub element: QualifiedName,
    /// How far its foot is above the line's baseline, or below it where
    /// negative.
    pub raise: Abs,
    /// How far to the right of the middle of its line's slot it stands, or
    /// to the left where negative, where it is centred by its own centre.
    pub aside: Abs,
    /// Whether it is all its paragraph holds.
    pub alone: bool,
    /// Its size and points as [`lines()`] sets it.
    metrics: ObjectMetrics,
    /// The heights of its line's text, where it has some.
    heights: Option<(Abs, Abs)>,
    /// What stands before it on its line, where it is centred by its own
    /// centre there, and what stands beside it at either side: an indent
    /// and the edges of inline boxes.
    beside: Option<(Abs, Abs)>,
    /// How wide its line's slot is, and the body [`lines()`] sets it in.
    slot: (Abs, Abs),
}

impl PlacedPicture {
    /// Its [`raise`](Self::raise) as an image `height` tall.
    pub fn raise_at(&self, height: Abs) -> Abs {
        let metrics = ObjectMetrics {
            ascent: height,
            ..self.metrics
        };
        metrics.placed(metrics.place).beside(self.heights).shift
    }

    /// Sets it as an image `size` large in lines `line` wide, where they are
    /// not as wide as [`lines()`] sets them: in a column, or on another page
    /// master.
    pub fn resize(&mut self, size: folio_component::Size, line: Abs) {
        self.raise = self.raise_at(size.height);
        // `metrics` stay layout's, for one Word is given more than once.
        let metrics = ObjectMetrics {
            width: size.width,
            ..self.metrics
        };
        self.center_in(&metrics, line);
    }

    /// Sets it as a drawing its lines size, with the `metrics` it has in
    /// those of its page, `line` wide.
    fn refit(&mut self, metrics: ObjectMetrics, line: Abs) {
        self.raise = metrics.beside(self.heights).shift;
        self.center_in(&metrics, line);
        self.metrics = metrics;
    }

    /// Sets it aside, with `metrics`, in lines `line` wide.
    fn center_in(&mut self, metrics: &ObjectMetrics, mut line: Abs) {
        // A block narrower than the body keeps the width layout gives it, or
        // grew as the image did, so that the picture stays in it on a wider
        // page. A block that is a share of a narrower one counts as wider
        // than it is.
        let (slot, page) = self.slot;
        if slot < page {
            let grown = metrics.width.to_pt() / self.metrics.width.to_pt().max(f64::MIN_POSITIVE);
            line = line.min(slot * grown.max(1.0));
        }
        if let Some((center, (before, beside))) = metrics.center().zip(self.beside) {
            // As layout centres a line, as far as it has room.
            let free = line - metrics.width - beside;
            let wanted = line / 2.0 - center - before;
            let shift = wanted.max(free.min(Abs::zero())).min(free.max(Abs::zero()));
            self.aside = shift - free / 2.0;
        }
    }
}

/// The `metrics` of an object, those of a picture its lines size as in lines
/// `width` wide, the first indented by `indent`.
fn in_slot(
    object: &TextObject,
    metrics: &ObjectMetrics,
    maths: &Maths,
    width: Abs,
    indent: Abs,
    cache: &Cache,
) -> ObjectMetrics {
    match (&object.image, maths.fit(object)) {
        (Some(image), _) => {
            math::laid_image(image, object.location, width, indent, metrics.place).metrics
        }
        (None, Some(fit)) => fit.at(width, indent, cache).metrics,
        (None, None) => *metrics,
    }
}

/// The pictures of a build with points of their own or an `align-point`, by
/// the location of their elements, as [`lines()`] sets them.
pub fn placed_pictures(db: &dyn Db, build: Build<'_>) -> HashMap<Location, PlacedPicture> {
    let mut out = HashMap::new();
    // Most documents name no such point.
    let named: HashSet<Location> = match crate::text::collect_text(db, build) {
        Some(collected) if !collected.points.is_empty() => {
            collected.points.iter().map(|(at, _)| *at).collect()
        }
        _ => return out,
    };
    let (Some(text), Some(lines), Some(styled)) = (
        text(db, build).as_ref(),
        lines(db, build).as_ref(),
        step_styled(db, build),
    ) else {
        return out;
    };
    for ((paragraph, laid), slot) in
        (text.paragraphs.iter().zip(&lines.paragraphs)).zip(&lines.slots)
    {
        if !paragraph
            .objects
            .iter()
            .any(|o| named.contains(&o.location))
        {
            continue;
        }
        let style = paragraph_style(paragraph, &styled.properties);
        let metrics = lines.maths.metrics(&paragraph.objects);
        for (object, metrics) in paragraph.objects.iter().zip(&metrics) {
            // An image in a cell is sized in the cell's width.
            let metrics = &in_slot(
                object,
                metrics,
                &lines.maths,
                slot.width,
                style.indent,
                db.layout_cache(),
            );
            let line = laid
                .lines
                .iter()
                .find(|line| line.range.contains(&object.at));
            let Some(line) = line.filter(|_| named.contains(&object.location)) else {
                continue;
            };
            let end = object.at + folio_text::OBJECT.len_utf8();
            let alone = line.range.start == object.at && line.content_end == end;
            // Marks hung in the margin take no room beside it.
            let shown_end = (paragraph.hung_from)
                .filter(|_| paragraph.shaped.level.is_multiple_of(2))
                .map_or(line.content_end, |from| line.content_end.min(from));
            let alone_shown = line.range.start == object.at && shown_end == end;
            let centred =
                metrics.place.is_some_and(|p| p.center.is_some()) && style.align == Align::Center;
            let mut picture = PlacedPicture {
                element: object.element.clone(),
                raise: metrics.beside(line.heights).shift,
                aside: match alone_shown && centred {
                    true => line.x - (slot.width - line.width) / 2.0,
                    false => Abs::zero(),
                },
                alone: alone && laid.lines.len() == 1,
                metrics: *metrics,
                heights: line.heights,
                slot: (slot.width, lines.width),
                beside: metrics
                    .center()
                    .filter(|_| alone_shown && centred)
                    .map(|center| {
                        let beside = line.width - metrics.width;
                        // Where it would stand with room to be centred.
                        let wanted = match line.x > (slot.width - line.width) / 2.0 {
                            true => line.x + line.off_center,
                            false => line.x - line.off_center,
                        };
                        let before = slot.width / 2.0 - center - wanted;
                        (before, beside)
                    }),
            };
            // A drawing its lines size, on a page whose lines are not as wide.
            if let Some((metrics, line)) = page::placed_metrics(db, build, object) {
                picture.refit(metrics, line);
            }
            out.insert(object.location, picture);
        }
    }
    out
}

/// How far past the end of its line the hung text of the paragraph at
/// `index` of the build's text reaches (`trailer-position: margin`, SPEC
/// §5.1), its gap included: `None` where it hangs none, as in
/// right-to-left text. A Word file sets it there (§11.2).
pub fn hung_width(db: &dyn Db, build: Build<'_>, index: usize) -> Option<Abs> {
    let text = text(db, build).as_ref()?;
    let paragraph = text.paragraphs.get(index)?;
    let start = paragraph
        .hung_from
        .filter(|_| paragraph.shaped.level.is_multiple_of(2))?;
    let props = &step_styled(db, build)?.properties;
    Some(set_width(
        paragraph,
        props,
        start..paragraph.shaped.text().len(),
    ))
}

/// How wide the first `end` bytes of the paragraph at `index` of the
/// build's text are set on one line, such as a marker and the space after
/// it: `None` in right-to-left text. A Word file sets a tab stop there
/// where they are wider than their gutter (§11.2).
pub fn marker_width(db: &dyn Db, build: Build<'_>, index: usize, end: usize) -> Option<Abs> {
    let text = text(db, build).as_ref()?;
    let paragraph = (text.paragraphs.get(index)).filter(|p| p.shaped.level.is_multiple_of(2))?;
    let props = &step_styled(db, build)?.properties;
    Some(set_width(paragraph, props, 0..end))
}

/// How wide the bytes `range` of a paragraph's text are, set as they are
/// shaped, with their tracking.
fn set_width(paragraph: &TextParagraph, props: &Properties, range: Range<usize>) -> Abs {
    let mut width = 0.0;
    for item in &paragraph.shaped.items {
        let folio_text::ItemKind::Glyphs {
            glyphs,
            units_per_em,
        } = &item.kind
        else {
            continue;
        };
        let style = &paragraph.segments[item.segment].style;
        let scale = length(style, props, "font-size").to_pt() / f64::from(*units_per_em);
        let set = glyphs
            .iter()
            .filter(|g| range.contains(&(g.cluster as usize)));
        width += set.map(|g| f64::from(g.x_advance) * scale).sum::<f64>();
    }
    let segments = paragraph.shaped.paragraph.segments.iter();
    for (segment, style) in segments.zip(&paragraph.segments) {
        let within = |at: usize| at.clamp(segment.range.start, segment.range.end);
        let (from, to) = (within(range.start), within(range.end));
        let count = paragraph.shaped.text()[from..to].chars().count();
        width += length(&style.style, props, "tracking").to_pt() * count as f64;
    }
    Abs::pt(width)
}

/// What the paragraph builder reads of a paragraph's style, and of the
/// markers that hang before it (SPEC §4.5), whose gutter its first line
/// starts in, in place of its indent. Only text that runs left to right
/// hangs them; in other text they are set in the first line. Its lines'
/// distance is that of `leading` alone: [`input_with`] sets what
/// `line-height` makes of it, which reads the font.
fn paragraph_style(paragraph: &TextParagraph, props: &Properties) -> ParagraphStyle {
    let style = &paragraph.style;
    let hang = paragraph.hang.filter(|h| {
        paragraph.shaped.level.is_multiple_of(2) && h.end <= paragraph.shaped.text().len()
    });
    let value = |name: &str| style.value(props, builtin(props, name));
    let align = match value("align") {
        Some(Value::Keyword(k)) if k.as_str() == "center" => Align::Center,
        Some(Value::Keyword(k)) if k.as_str() == "end" => Align::End,
        _ => Align::Start,
    };
    ParagraphStyle {
        leading: length(style, props, "leading"),
        strut: None,
        indent: match hang {
            Some(hang) => -hang.gutter,
            None => length(style, props, "indent"),
        },
        align,
        justify: matches!(value("justify"), Some(Value::Bool(true))),
        protrusion: matches!(value("protrusion"), Some(Value::Bool(true))),
        font_size: length(style, props, "font-size"),
        hang,
        hung_from: paragraph.hung_from,
        looser: false,
        from: None,
    }
}

use self::master::length;
pub use self::master::{HANGING_EMS, hanging};
pub(crate) use self::master::{logical as logical_padding, padding as padding_of};

/// The codes of the layout diagnostics (SPEC §7.9,
/// `docs/diagnostics-json.md`).
pub mod codes {
    /// A line wider than its space.
    pub const OVERFULL_LINE: &str = "overfull-line";
    /// A justified line stretched too far, or with nothing to stretch.
    pub const UNDERFULL_LINE: &str = "underfull-line";
    /// A page break that leaves fewer lines at a page's top than `widows`,
    /// or than the `break-min-lines` of a block.
    pub const WIDOW: &str = "widow";
    /// A page break that leaves fewer lines at a page's foot than
    /// `orphans`, or than the `break-min-lines` of a block.
    pub const ORPHAN: &str = "orphan";
    /// A page break between a block with `keep-with-next` and the next.
    pub const BROKEN_KEEP_WITH_NEXT: &str = "broken-keep-with-next";
    /// A page break inside a block with `keep-together`.
    pub const BROKEN_KEEP_TOGETHER: &str = "broken-keep-together";
    /// A block with `keep-on-spread` that runs from one spread to another
    /// (SPEC §7.1).
    pub const CROSSES_SPREAD: &str = "crosses-spread";
    /// A page break inside a block with `breakable: false`.
    pub const BROKEN_UNBREAKABLE: &str = "broken-unbreakable";
    /// Content taller than the space a page has for it.
    pub const PAGE_OVERFLOW: &str = "page-overflow";
    /// A `wrap` float that fits beside no text of its anchor's page and
    /// stands at the top of the next (SPEC §7.7).
    pub const WRAP_MOVED: &str = "wrap-moved";
    /// A margin note set below its anchor, past a block that reaches into
    /// the margin column, or after the one it is anchored in (SPEC §7.6).
    pub const NOTE_DISPLACED: &str = "note-displaced";
    /// An `align-point: baseline(<part>)` on an element without that part,
    /// which stands by its own first baseline (SPEC §7.1).
    pub const ALIGN_POINT: &str = "align-point";
    /// A picture whose own centre is not in the middle of its line, which
    /// leaves no room to move it there (SPEC §7.1).
    pub const ALIGN_CENTER_LIMITED: &str = "align-center-limited";
    /// A block whose `extend` asks for a margin column one of its pages
    /// does not have on that side, where it keeps the body's width (SPEC
    /// §7.1).
    pub const EXTEND_IGNORED: &str = "extend-ignored";
    /// A page that made no progress, a bug of the page builder: layout
    /// left out what it was stuck on to go on (#836).
    pub const LAYOUT_STUCK: &str = "layout-stuck";
}

/// The codes of the layout diagnostics that a front end shows only when
/// asked to (SPEC §7.9): underfull lines, and widow, orphan, keep and
/// unbreakable constraints that a page break relaxed, and, from Resolve,
/// a page reference in a deck to a target on no slide, which shows its
/// normal form ([`crate::resolve::PAGE_REF_OFF_SLIDES`], D-1447-1).
/// Content that runs off its line or page ([`codes::OVERFULL_LINE`],
/// [`codes::PAGE_OVERFLOW`]) is not among them: it is always shown.
pub const DETAIL_CODES: [&str; 10] = [
    codes::ALIGN_CENTER_LIMITED,
    codes::UNDERFULL_LINE,
    codes::WIDOW,
    codes::ORPHAN,
    codes::BROKEN_KEEP_WITH_NEXT,
    codes::BROKEN_KEEP_TOGETHER,
    codes::BROKEN_UNBREAKABLE,
    codes::WRAP_MOVED,
    codes::NOTE_DISPLACED,
    crate::resolve::PAGE_REF_OFF_SLIDES,
];

/// Reports a paragraph's overfull and underfull lines (SPEC §7.9).
/// `objects` holds the sizes of its objects, in order, where they are
/// known. An overfull line that an object overflows, as an inline formula
/// in parentheses or an image wider than the line, is reported at the
/// object; the hints suggest only settings that are not on already.
pub(super) fn report_lines(
    db: &dyn Db,
    project: Project,
    props: &Properties,
    paragraph: &TextParagraph,
    layout: &ParagraphLayout,
    objects: &[ObjectMetrics],
) {
    fn value<'s>(style: &'s ComputedStyle, props: &'s Properties, name: &str) -> Option<&'s Value> {
        style.value(props, builtin(props, name))
    }
    let justify = matches!(
        value(&paragraph.style, props, "justify"),
        Some(Value::Bool(true))
    );
    // Hyphenation is on where every run of the paragraph's text has it:
    // `hyphenate: auto` hyphenates justified paragraphs (SPEC §7.2).
    let hyphenate = std::iter::once(&paragraph.style)
        .chain(paragraph.segments.iter().map(|s| &s.style))
        .all(|style| match value(style, props, "hyphenate") {
            Some(Value::Bool(b)) => *b,
            _ => justify,
        });
    for line in &layout.lines {
        if line.off_center > Abs::zero()
            && let Some(object) = (paragraph.objects.iter())
                .filter(|o| o.image.is_some() || o.drawing.is_some())
                .find(|o| line.range.contains(&o.at))
        {
            diag::report(
                db,
                Diagnostic::warning(
                    object.span,
                    eco_format!(
                        "the `center` of this picture is {:.1}pt from the middle of its line, \
                         which has no room to move it further",
                        line.off_center.to_pt()
                    ),
                )
                .with_code(codes::ALIGN_CENTER_LIMITED)
                .with_hint("make the picture narrower with `width`"),
            );
        }
        if line.overflow > Abs::zero() {
            let message = eco_format!(
                "this line is overfull: {:.1}pt wider than its space",
                line.overflow.to_pt()
            );
            let (span, hint) = match overflowing_object(paragraph, line, objects) {
                Some(object) => (object.span.into(), object_hint(object)),
                None => (
                    line_span(db, project, paragraph, line),
                    if hyphenate {
                        "there is no break that fits; reword the text, or break the long word \
                         with a soft hyphen"
                    } else {
                        "there is no break that fits; allow hyphenation with \
                         `hyphenate: true`, or reword the text"
                    },
                ),
            };
            diag::report(
                db,
                Diagnostic::warning(span, message)
                    .with_code(codes::OVERFULL_LINE)
                    .with_hint(hint),
            );
        } else if line.underfull {
            let message = if line.glue.get() > 0.0 {
                let factor = line.space(Abs::pt(1.0)).to_pt();
                eco_format!(
                    "this line is underfull: its spaces are stretched to {factor:.1} \
                     times their width"
                )
            } else {
                "this line is underfull: it has no spaces to stretch to its width".into()
            };
            // Only the lines of a justified paragraph are underfull.
            let mut ways: Vec<&str> = Vec::new();
            if !hyphenate {
                ways.push("allow hyphenation with `hyphenate: true`");
            }
            ways.push("set `justify: false`");
            ways.push("reword the text");
            let hint = match ways.as_slice() {
                [only] => (*only).to_string(),
                [rest @ .., last] => format!("{}, or {last}", rest.join(", ")),
                [] => unreachable!("rewording is always a way"),
            };
            diag::report(
                db,
                Diagnostic::warning(line_span(db, project, paragraph, line), message)
                    .with_code(codes::UNDERFULL_LINE)
                    .with_hint(hint),
            );
        }
    }
}

/// The object an overfull line overflows with: the widest object on the
/// line, where it is at least as wide as the overflow and more than half
/// the line's space, so that without it the line would fit. `None` where
/// the objects' sizes are not known, or the text overflows.
fn overflowing_object<'a>(
    paragraph: &'a TextParagraph,
    line: &Line,
    objects: &[ObjectMetrics],
) -> Option<&'a TextObject> {
    let space = line.width - line.overflow;
    paragraph
        .objects
        .iter()
        .zip(objects)
        .filter(|(o, _)| line.range.start <= o.at && o.at < line.range.end)
        .max_by(|(_, a), (_, b)| a.width.cmp(&b.width))
        .filter(|(_, m)| m.width >= line.overflow && m.width > space * 0.5)
        .map(|(o, _)| o)
}

/// The hint for an object wider than its line.
fn object_hint(object: &TextObject) -> &'static str {
    if object.math.is_some() {
        "an inline formula breaks only after a relation or an operator at its top \
         level; split it into several formulas, or set it as a display"
    } else if object.image.is_some() {
        "make the image narrower with `width`"
    } else {
        "nothing on this line can break; make what it holds narrower"
    }
}

/// The source of the text a line ends with: the part of the source node
/// that is on the line where the span map can tell it
/// ([`crate::span_map::text_range`]), else the whole node; or the
/// paragraph's element when the line's text comes from no node.
fn line_span(db: &dyn Db, project: Project, paragraph: &TextParagraph, line: &Line) -> DiagSpan {
    let end = line.content_end.max(line.range.start + 1);
    let Some(source) = paragraph
        .sources
        .iter()
        .rev()
        .find(|s| s.range.start < end && line.range.start < s.range.end)
    else {
        return paragraph.span.into();
    };
    let part = line.range.start.max(source.range.start)..end.min(source.range.end);
    narrow(db, project, source, part).unwrap_or_else(|| source.span.into())
}

/// The part `part` of a paragraph's text, which starts in `source`, as a
/// sub-range of the source node it comes from.
fn narrow(
    db: &dyn Db,
    project: Project,
    source: &TextSource,
    part: Range<usize>,
) -> Option<DiagSpan> {
    let id = source.span.id()?;
    let file = project
        .sources(db)
        .values()
        .find(|f| f.source(db).id() == id)?;
    let file = file.source(db);
    let node = file.find(source.span)?.range();
    let bytes = crate::span_map::text_range(file, source.span, source.within(part))?;
    let sub = SubRange::new(bytes.start - node.start, bytes.end - node.start)?;
    Some(DiagSpan::from_span(source.span, Some(sub)))
}
