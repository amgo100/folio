//! What making a deck reads and gathers ([`Cx`]), whichever kind it is.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use ecow::EcoString;
use folio_component::{Abs, Location, Mapping};
use folio_core::db::{Build, Db};
use folio_core::diag::{self, Diagnostic};
use folio_core::mapping::ComponentExports;
use folio_core::resolve::Resolution;
use folio_core::style::Properties;
use folio_core::text::{Collected, TextBlock};
use folio_ooxml::deck::{Bullet, InlineMath, TextStyle};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::theme::{ColorSlot, Rgb};
use folio_syntax::Span;

use super::boxed::{BlockId, Mark, RowCell};
use super::steps::{PartStyles, StepView};
use super::styles::ThemeFonts;
use super::{Piece, clock, grid, native, plain, ruled};
use crate::dynamic;
use crate::formulas::Formulas;
use crate::office_pictures::Exporter;

/// What making a deck reads and gathers.
pub(super) struct Cx<'a> {
    pub db: &'a dyn Db,
    pub build: Build<'a>,
    pub props: &'a Properties,
    pub collected: &'a Collected,
    /// Each element's own block, not its parts'.
    pub blocks: HashMap<Location, &'a TextBlock>,
    /// What exports boxes and images as pictures.
    pub render: Render<'a>,
    /// Each element's parent in the document tree, for what a step shows
    /// of what an element holds.
    pub parents: HashMap<Location, Location>,
    /// Whether the deck is made on a template, whose fonts Folio does not
    /// know.
    pub on_template: bool,
    pub doc: Document<'a>,
    pub log: Log,
    pub report: Reported,
    pub slide: OnSlide,
    pub title: Title<'a>,
    pub walk: Walk<'a>,
    pub gathered: Gathered,
    pub grouping: Grouping,
    pub measuring: Measuring,
    pub matched: Matching<'a>,
    /// What the walk of an easy-to-edit deck keeps (SPEC §11.5); `None` for
    /// one that matches the PDF.
    pub plain: Option<Box<plain::State>>,
}

/// What a deck reads of its document, alike for every slide.
pub(super) struct Document<'a> {
    /// Its formulas by element instance.
    pub formulas: Formulas<'a>,
    pub resolution: &'a Resolution,
    /// The output components give for the instances they map to PPTX
    /// themselves (D-92-1).
    pub exports: Option<&'a ComponentExports>,
    /// What each instance of a component's element becomes (SPEC §3.5).
    pub mappings: Option<&'a folio_core::mapping::TargetMappings>,
    /// The fallback of each instance whose component declares output of its
    /// own for PowerPoint and gives none.
    pub fallbacks: HashMap<Location, Mapping>,
    /// The slots of the theme that `@export theme` maps, with their colours.
    pub slots: Rc<[(ColorSlot, Rgb)]>,
    /// The column sets that layout sets as one column.
    pub one_column: crate::one_column::OneColumn<'a>,
    /// The widths on the slide of the images sized by their lines, or by
    /// their natural width, that stand beside words
    /// ([`super::extents::widths_beside_words`]).
    pub widths: HashMap<Location, Abs>,
    /// The styled tree, whose elements' names the export report reads.
    pub styled_root: &'a folio_core::style::StyledNode,
    /// Each element's name by its location, made the first time the
    /// export report needs one.
    pub names: OnceCell<HashMap<Location, String>>,
    /// The styles of each element's markers and trailer that differ from
    /// the text's around them, with their places below it, made the first
    /// time a step needs them.
    pub part_styles: OnceCell<PartStyles>,
    /// The number format of the document's text, for the formulas of the
    /// speaker notes.
    pub number: folio_math::NumberFormat,
    /// The faces the project can use, whose coverage chooses the spaces of
    /// a quantity's text.
    pub faces: &'a folio_core::fonts::Fonts,
    /// The block elements whose states follow a clock (SPEC §10.5).
    pub shaped: HashSet<Location>,
    /// What those that play by time hide of themselves as they start.
    pub hidden_at_start: HashSet<Location>,
    /// The online videos, by the picture each shows (SPEC §13.10).
    pub videos: super::videos::Videos,
}

/// What the leak check, the embedded fonts and the animation coverage read of
/// what is written ([`super::Made`]).
#[derive(Default)]
pub(super) struct Log {
    /// Each provenance id's source node and element instance
    /// ([`super::Made::provenance`]).
    pub provenance: Vec<(Span, Location)>,
    /// The text of the runs made, piece by piece ([`super::Made::pieces`]).
    pub pieces: Vec<Piece>,
    /// The text of runs a step restyles ([`super::Made::stepped`]).
    pub stepped: Vec<crate::docx::embed::Extra>,
    /// The dynamic elements made of [`Document::shaped`], as the last step
    /// that shows each does.
    pub dynamics: clock::Dynamics,
}

/// What is noted for the export report, and the warnings given once.
#[derive(Default)]
pub(super) struct Reported {
    /// The warnings given ([`Cx::warn_once`]).
    pub warned: HashSet<&'static str>,
    /// The aligned blocks whose room is left out, noted for the export
    /// report.
    pub left_out: HashSet<Location>,
    /// The elements noted for the export report as having a box that is
    /// not drawn.
    pub boxes_left_out: HashSet<Location>,
    /// The blocks whose ruled lines (`rule-lines`) the export report says
    /// are left out.
    pub lines_left_out: HashSet<(Location, Option<crate::Name>)>,
    /// The blocks whose ruled lines a slide is to draw, with their elements.
    pub lines_drawn: HashMap<ruled::RuledId, (String, ProvenanceId)>,
    /// Those of them whose lines layout sets on more pages than the slide has.
    pub lines_cut: HashSet<ruled::RuledId>,
    /// What the slides hold as fixed text, for the export report.
    pub direct: Vec<folio_ooxml::docx::Direct>,
    /// The grids written as shapes, for the export report, and where they
    /// are, so that a grid on several steps is one.
    pub grids: Vec<folio_ooxml::deck::GridShapes>,
    pub grids_seen: HashSet<Location>,
}

/// The slide being written, on the step it shows.
pub(super) struct OnSlide {
    /// The blocks the body leaves out: the slide's title and pictures,
    /// which have places of their own. A picture's parts, such as its
    /// caption, stay in the body.
    pub skip: HashSet<Location>,
    /// The slide's pictures, whose parts the body keeps.
    pub pictures: HashSet<Location>,
    /// The step being written, for a slide split into a slide per step
    /// (SPEC §10.4).
    pub step: Option<StepView>,
    /// Whether a step of the slide being written changes a drawing on it,
    /// which then takes its place and look from the step's pages (#1269).
    pub changes: bool,
    /// The colour of the slides, which translucent fills show over.
    pub under: Rgb,
    /// What the steps of the slide being written change, which a grid
    /// written as shapes keeps apart.
    pub changed: grid::Changed,
    /// The style of body text on the slide being written, which the text
    /// of a grid's shapes takes; `None` on a template, whose styles Folio
    /// does not know.
    pub cell_base: Option<TextStyle>,
}

/// The slide's title.
#[derive(Default)]
pub(super) struct Title<'a> {
    /// The part of a template that is the slide's title, which its body
    /// leaves out.
    pub part: Option<&'a TextBlock>,
    /// While a template's part is written as the slide's title, the
    /// family its runs take: the master's title font, or `None` where a
    /// template's master sets one Folio does not know.
    pub font: Option<Option<String>>,
    /// While an element is written as the slide's title, how far in from the
    /// sides of its box the text of each block in it stands, in EMU of layout's
    /// page.
    pub insets: Option<HashMap<Location, (i64, i64)>>,
}

/// Where the walk over the text's blocks is.
#[derive(Default)]
pub(super) struct Walk<'a> {
    /// The marker of a list item that waits for the item's first
    /// paragraph: the bullet, the item's level and the marker's text.
    pub pending: Option<(Bullet, u8, Option<EcoString>)>,
    /// How deep the blocks being written lie inside a block a step hides.
    pub hiding: u32,
    /// Whether the text being written is a cell's of a grid written as
    /// shapes, beside which layout sets no margin note (SPEC §7.6).
    pub in_cell: bool,
    /// The columns of the column set or spanning block the blocks being
    /// written stand in (SPEC §13.2), `None` for one column.
    pub columns: Option<folio_ooxml::docx::Columns>,
    /// The blocks being written, outermost first.
    pub enclosing: Vec<Location>,
    /// The same blocks, where the text of hanging markers starts is read
    /// from (SPEC §4.5).
    pub enclosing_blocks: Vec<&'a TextBlock>,
    /// Their elements' names, for the export report.
    pub enclosing_names: Vec<String>,
    /// The formulas of the paragraph [`Cx::runs`] writes now, which go
    /// with its runs into its [`folio_ooxml::deck::Paragraph`] (SPEC §8.3).
    pub inline_math: Vec<InlineMath>,
}

/// What is gathered beside the text being written, the slide's body or an
/// area's.
#[derive(Default)]
pub(super) struct Gathered {
    /// While the slide's body is written, the block each of its paragraphs
    /// is the content of, whose box measures it (SPEC §11.3).
    pub owners: Option<Vec<Location>>,
    /// While the slide's body is written, the columns each of its
    /// paragraphs stands in, beside [`Self::owners`].
    pub owner_columns: Vec<Option<folio_ooxml::docx::Columns>>,
    /// The span of the first column set of the slide's body.
    pub set_span: Option<Span>,
    /// Whether a column set of the slide's body fills its columns in order
    /// rather than evenly, as PowerPoint does in a tall text box.
    pub in_order: bool,
    /// While the slide's body is written, the blocks a step leaves out or
    /// hides without a place in the body: their boxes are not its text's.
    pub away: Vec<Location>,
    /// The aligned blocks of the text being written, whose room is left out
    /// unless the text is set where layout sets it: their instance, node
    /// and element.
    pub rooms: Vec<(Location, Span, String)>,
}

/// The text of an element written as grouped shapes, or as a shape with boxes
/// inside it.
#[derive(Default)]
pub(super) struct Grouping {
    /// Whether the blocks being written are those of grouped shapes, in
    /// which a template's row is a line of text, its cells side by side.
    pub on: bool,
    /// Where a row in a grouped element's text writes each cell's text as a
    /// text box of its own, set in its cell (#1689): the cells.
    pub row_cells: Option<Vec<RowCell>>,
    /// In a text with boxes inside it, where the blocks met in what is being
    /// written start and end ([`super::boxed::BoxedText::marks`]).
    pub marks_in: Option<Vec<(usize, Mark)>>,
    /// The blocks whose boxes a text with boxes inside it draws.
    pub inner_drawn: HashSet<BlockId>,
    /// While a grouped element's text is written, the blocks in it whose
    /// ruled lines its group draws.
    pub lines: Option<Vec<ruled::Ruled>>,
    /// While a grouped element's text is written, the block each of its
    /// paragraphs is the content of.
    pub owners: Option<Vec<Location>>,
}

/// What the walk notes of the blocks it writes, by which their text is
/// measured in Folio's layout.
#[derive(Default)]
pub(super) struct Measuring {
    /// The block each inline picture placed with the free content is in,
    /// and the block around that.
    pub opened: HashMap<Location, [Option<Location>; 2]>,
    /// The innermost element whose box is drawn behind its text
    /// ([`Matching::around`]) around each block of a slide's text.
    pub boxed_in: HashMap<Location, Location>,
    /// The elements whose box is as wide as their text.
    pub fitted: HashSet<Location>,
    /// The marker of each list item that PowerPoint sets as its own bullet
    /// or number, by the block whose text it starts.
    pub markers: HashMap<Location, EcoString>,
}

/// What only a deck that matches the PDF reads ([`super::matched`]); an
/// easy-to-edit one keeps [`plain::State`] instead.
#[derive(Default)]
pub(super) struct Matching<'a> {
    /// The elements that a moment restyles in what their backdrop inherits,
    /// which keeps its look.
    pub redrawn: HashSet<Location>,
    /// The elements a step or moment of the slide gives a box of their own.
    pub boxed_steps: HashSet<Location>,
    /// The elements whose ruled lines some step's restyling shows, and those it
    /// gives other lines.
    pub ruled_steps: HashSet<Location>,
    pub relined: HashSet<Location>,
    /// The blocks whose ruled lines the shapes behind an element's text
    /// draw, by the element.
    pub ruled_boxes: HashMap<Location, HashSet<ruled::RuledId>>,
    /// What the backdrop of each element inherits on the last step written.
    pub graphics: HashMap<Location, std::sync::Arc<folio_core::style::PropertyGroup>>,
    /// The colour of each slide written ([`OnSlide::under`]), by its index
    /// in the build's.
    pub unders: HashMap<usize, Rgb>,
    /// The free content of notes and blocks in the margin (SPEC §7.6),
    /// which stand beside the slide's text.
    pub beside: HashSet<Location>,
    /// The elements whose own box, or backdrop, is drawn behind the text
    /// that stands in it (SPEC §11.3).
    pub around: HashSet<Location>,
    /// How many times one of [`Self::around`] was met, on steps that hide it too.
    pub behind: usize,
    /// How far in from the start of the outermost list around it, in its
    /// column, the box of each block with hanging markers starts, in EMU.
    pub list_insets: HashMap<Location, i64>,
    /// The pictures among words, such as icons, placed over the text where
    /// layout sets them (D-1642-3): a slide with one sets its text where
    /// layout does, as a slide with inline boxes' shapes does.
    pub in_text: HashSet<Location>,
    /// The images of figures with words beside them that are on the step's
    /// slide before its text is written: in picture placeholders, or over
    /// tables (#1772).
    pub drawn: HashSet<Location>,
    /// The images of figures that stand over grids' cells on the step's slide,
    /// those it hides included.
    pub over: HashSet<Location>,
    /// The images that a picture placeholder holds on each step of the slide
    /// that shows them, which keep no room in their lines on any.
    pub roomless: HashSet<Location>,
    /// How many no-break spaces have kept a picture's width in a line, by
    /// which a slide knows it sets its text where layout does (D-1642-3).
    pub spacers: usize,
    /// The first paragraph of each block or part written as text, by the
    /// block its paragraphs are owned by, with the block that styles it.
    pub first_paragraphs: HashMap<Location, (usize, &'a TextBlock)>,
}

/// What makes a deck's dynamic elements of its blocks.
pub(super) struct DynamicHost<'c, 'a, 'f> {
    pub cx: &'c mut Cx<'a>,
    pub fonts: &'f ThemeFonts,
}

impl dynamic::Host for DynamicHost<'_, '_, '_> {
    fn id(&mut self, span: Span, location: Location) -> ProvenanceId {
        self.cx.id(span, location)
    }

    fn drawing(
        &mut self,
        object: &folio_core::text::TextObject,
        drawing: &folio_core::text::TextDrawing,
    ) -> dynamic::DrawingParts {
        let id = self.cx.id(object.span, object.location);
        // A step that changes it lays its slide out anew, as any drawing.
        self.cx.slide.changes |= self.cx.step_changes(drawing);
        let native = self
            .cx
            .native(object, drawing, id, String::new(), self.fonts);
        (native.ids, native.labels)
    }

    fn pieces(&mut self, paragraph: usize) -> Option<Vec<folio_ooxml::shapes::Piece>> {
        self.cx.label_pieces(paragraph, self.fonts)
    }
}

impl<'a> Cx<'a> {
    /// How the instance at `location` of a component's element is written
    /// (SPEC §3.5): its target mapping, or for one its component maps
    /// itself without output of its own, the fallback it declares.
    pub(super) fn mapping(&self, location: &Location) -> Option<Mapping> {
        let fallback = self.doc.fallbacks.get(location).copied();
        fallback.or_else(|| self.doc.mappings.and_then(|m| m.get(location)))
    }

    pub(super) fn id(&mut self, span: Span, location: Location) -> ProvenanceId {
        // The same source as the last run's is the same id, so that runs
        // formatted alike join.
        if self.log.provenance.last() != Some(&(span, location)) {
            self.log.provenance.push((span, location));
        }
        ProvenanceId(self.log.provenance.len() as u32 - 1)
    }

    /// Notes a piece of text a run holds that names `source` as a whole,
    /// such as a formula's reading or a component's text
    /// ([`super::Made::pieces`]); a detached source stands for text that names no
    /// node, which the leak check counts as not shown.
    pub(super) fn piece(&mut self, source: Span, location: Location, text: &str) {
        self.log.pieces.push(Piece {
            source,
            location,
            within: 0..usize::MAX,
            exact: false,
            text: text.into(),
        });
    }

    /// Those of `of` that are an element, hold it or are in it: the elements
    /// whose restyling may be a change of it.
    pub(super) fn related(&self, element: Location, of: &[Location]) -> Vec<Location> {
        let within = |inner: Location, outer: Location| {
            let mut at = Some(inner);
            // A tree, so the walk ends at the root; bounded all the same.
            for _ in 0..=self.parents.len() {
                match at {
                    Some(here) if native::same_element(here, outer) => return true,
                    Some(here) => at = self.parents.get(&here).copied(),
                    None => return false,
                }
            }
            false
        };
        of.iter()
            .copied()
            .filter(|&at| within(element, at) || within(at, element))
            .collect()
    }

    /// The name of the element at `location`, for the export report.
    pub(super) fn element_name(&self, location: Location) -> Option<String> {
        fn walk(node: &folio_core::style::StyledNode, out: &mut HashMap<Location, String>) {
            if let folio_core::style::NodeName::Element(name) = &node.name
                && node.location != Location::DETACHED
            {
                out.entry(node.location).or_insert_with(|| name.to_string());
            }
            for child in &node.children {
                walk(child, out);
            }
        }
        self.doc
            .names
            .get_or_init(|| {
                let mut out = HashMap::new();
                walk(self.doc.styled_root, &mut out);
                out
            })
            .get(&location)
            .cloned()
    }

    pub(super) fn warn_once(&mut self, key: &'static str, span: Span, message: EcoString) {
        if self.report.warned.insert(key) {
            diag::report(self.db, Diagnostic::warning(span, message));
        }
    }
}

/// What exports boxes and images as pictures, and what the slides' shapes
/// leave for the export report.
pub(super) struct Render<'a> {
    /// Its boxes exported are [`super::Made::exported`].
    pub exporter: Exporter<'a>,
    /// The backdrops written as pictures where they could not be shapes,
    /// for the export report.
    pub pictures: Vec<folio_ooxml::shapes::Fallback>,
    /// The inline boxes drawn as shapes, by element, for the export
    /// report.
    pub placed: Vec<(String, ProvenanceId)>,
    /// The pictures placed over a slide's text, such as icons (D-1642-3).
    pub over_text: Vec<(String, ProvenanceId)>,
    /// What PowerPoint cannot express: the property, its element and
    /// where, for the export report.
    pub unsupported: Vec<(&'static str, String, ProvenanceId)>,
    /// The blocks whose ruled lines a slide has.
    pub ruled: HashSet<ruled::RuledId>,
    /// The inline boxes and bold formulas reported, which each step's slide
    /// meets again.
    pub reported_boxes: HashSet<(Span, Location)>,
}

impl<'a> Render<'a> {
    pub(super) fn new(db: &'a dyn Db, build: Build<'a>) -> Self {
        Self {
            exporter: Exporter::new(db, build),
            pictures: Vec::new(),
            placed: Vec::new(),
            over_text: Vec::new(),
            unsupported: Vec::new(),
            ruled: HashSet::new(),
            reported_boxes: HashSet::new(),
        }
    }
}
