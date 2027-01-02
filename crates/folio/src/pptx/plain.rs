//! Easy-to-edit PowerPoint slides (SPEC §11.5): the slides of a deck made of
//! ordinary placeholders, tables, pictures and text boxes, for someone to go
//! on editing, not to match the PDF.
//!
//! The walk is [`Cx::block`]'s, which this module has write its boxes,
//! grids and notes another way ([`Cx::plain_block`]): it gives the items of
//! each region of a slide in the order of the document ([`Item`]). They are
//! then stacked in the region ([`arrange`]), each in a placeholder of a
//! layout for slides arranged alike ([`layouts`]). Folio's layout of the
//! slides gives only how large pictures and tables are.
//!
//! A slide's steps are clicks with PowerPoint's own effects where it has
//! them; a step they cannot show is a slide of its own.

use std::collections::{BTreeSet, HashMap, HashSet};

use ecow::EcoString;
use folio_component::{Location, Mapping, Value};
use folio_core::diag::{self, Diagnostic};
use folio_core::eval::Element;
use folio_core::pipeline::slides::{Slide, SlideLayout, SlideSheet, Slides};
use folio_core::pipeline::steps::{Effect, SlideSteps, StepControl, StepSet, StepStyles};
use folio_core::style::Styled;
use folio_core::text::{TableRole, TextBlock, TextFlow, collect_text};
use folio_ooxml::content::PictureShape;
use folio_ooxml::deck::{
    Align, AreaPlaceholder, AreaText, Bar, Bullet, Color, DeckRun, DeckSlide, Frame, Layout,
    LayoutPlaceholder, Master, Outline, Paragraph, PlaceholderKind, Shape, Shrink, Table,
    TableCell, TextBody, TextStyle,
};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::report::SplitReason;
use folio_ooxml::template::{Template, TemplateLayout};
use folio_ooxml::theme::{ColorSlot, Rgb};
use folio_syntax::Span;

use super::blocks::Setting;
use super::boxed::{BlockId, block_id};
use super::cx::Cx;
use super::drawings::math_tabs;
use super::extents::{Boxes, Extents, Marks, Raised, boxes, has_words, raised};
use super::finish::{MadeSlides, finish};
use super::fit::{
    Fitting, INSET_X, INSET_Y, Overflow, WHOLE, report_shrunk, shrink_text, shrinking,
};
use super::inline_boxes::InlineParts;
use super::lines::{
    EXACT_DROP, LineSet, SINGLE, leading_of, line_sets_of, most_percent, percent_for, percent_of,
    pitch_of,
};
use super::looks::Look;
use super::measured::{Measured, space_points};
use super::notes::{self, StagedNotes};
use super::place::{Drawings, Free, FreeKind, LaidOut, place, with_paragraphs_of};
use super::placeholders::{
    area_frame, area_places, default_body, default_frame, frame_of_area, stand_in, title_part,
};
use super::setup::Setup;
use super::steps::{Shown, StepView};
use super::styles::{ThemeFonts, rgb_color, run_style};
use super::table::grid_overflows;
use super::videos;
use super::{EMU_PER_PT, Made, Unplayed, coverage, grid, native, parts};
use crate::office_shapes::{emu, emu_pt};

use arrange::{Node, Page, Slot, Sort, What};
use layouts::Layouts;

mod arrange;
mod layouts;
mod tables;

/// The smallest scale `slide-overflow: auto` shrinks text to before it splits
/// the slide: smaller text is hard to read, and a person would start another.
const LEAST_TEXT: f64 = 0.8;

/// What the walk of the text keeps.
#[derive(Default)]
pub(super) struct State {
    /// What the region being written holds that is not its text, each with
    /// the number of the text's paragraphs before it.
    marks: Vec<(usize, Item)>,
    /// Whether each of the text's paragraphs is of a figure's caption.
    captions: Vec<Captions>,
    /// The space the blocks since the last paragraph ask for, in EMU of
    /// layout's.
    gap: i64,
    /// The slide's margin notes and footnotes.
    foot: Vec<Item>,
    /// The blocks whose box is written, or left out.
    open: Vec<BlockId>,
    /// How many boxes the text written now is in.
    boxed: usize,
    /// The colour of a fill that is left out, which its text takes where it
    /// was light on dark.
    ink: Option<Color>,
    /// The colour of the text of the slide's master.
    color: Option<Color>,
    /// The theme's text colour, where the theme is the deck's own.
    dark: Option<Color>,
    /// The colour behind the outermost box that the text written now is in.
    outside: Option<Rgb>,
    /// Whether what is written now is in the cells of a grid that
    /// `pptx-grid` asks to be shapes, which stand where layout has them.
    placed: bool,
    /// The grids too tall for their slide that are reported.
    tall: HashSet<Span>,
    scale: (f64, f64),
}

/// What of a figure's caption a paragraph is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Captions {
    #[default]
    Nothing,
    /// One that stands above what it names.
    Above,
    Below,
}

/// A part of a region of a slide, in the order of the document.
enum Item {
    /// A paragraph, the block it is of and what of a caption it is.
    Text(Box<Paragraph>, Location, Captions),
    /// A picture, a table or a drawing.
    Free(Free, Align),
    /// A grid as shapes, and what stands in its cells, at the places layout
    /// gives them.
    Grid(Location, Vec<Free>),
    /// A box with its text.
    Callout(Box<Callout>),
    /// What stands side by side: each column with the grid's cells whose
    /// widths together are its own.
    Row(Vec<(Vec<Location>, Vec<Item>)>),
}

/// A box as one shape with its text.
#[derive(Clone)]
struct Callout {
    at: Location,
    name: String,
    look: Look,
    body: TextBody,
    /// The share of a line of single spacing below its baseline.
    below: f64,
    /// Whether it is a cell of a layout grid, as tall as its row where
    /// nothing stands below it in the cell.
    level: bool,
}

/// What an element's shapes are known by from step to step: the element and
/// which of its shapes.
type Key = (Location, usize);

/// A shape of a step, with the size it has in Folio's layout.
#[derive(Clone)]
enum Object {
    Shape(Shape, Align),
    Table(Box<tables::Sized>),
    Callout(Callout),
    /// Shapes that keep their places by each other, each with its element,
    /// and the box around them.
    Together(Vec<(Location, Shape)>, Frame),
}

/// A region of a slide: a stretch of it whose items are stacked.
struct Region {
    /// Its placeholder in the slide's own layout.
    kind: PlaceholderKind,
    frame: Frame,
    nodes: Vec<Node>,
    columns: Option<folio_ooxml::deck::TextColumns>,
}

/// A step of a slide as the walk gives it.
struct Walked {
    title: Option<TextBody>,
    title_at: Option<Location>,
    /// The frame of the title where it is in another area.
    title_frame: Option<Frame>,
    regions: Vec<Region>,
    foot: Vec<Node>,
    /// The paragraphs, in the order of the regions, and their blocks.
    texts: Vec<(Paragraph, Location)>,
    objects: HashMap<Key, Object>,
}

/// What the slides are made of.
#[derive(Clone, Copy)]
struct Of<'a, 'b> {
    styled: &'a Styled,
    sheet: &'a SlideSheet,
    slides: &'b Slides,
    frames: &'b [[Frame; 2]],
    layout_index: &'b HashMap<EcoString, usize>,
    /// The layouts, the template's where there is one.
    declared: &'b [Layout],
    others: &'b [(EcoString, Master)],
    master: &'b Master,
    fonts: &'b ThemeFonts,
    notes_font: Option<&'b str>,
    note_elements: &'b HashMap<Location, &'a Element>,
    step_styles: Option<&'b std::sync::Arc<StepStyles>>,
    template: Option<&'b Template>,
    size: (i64, i64),
    scale: (f64, f64),
}

/// The slides, as [`Made`] has them.
struct Built {
    slides: Vec<DeckSlide>,
    groups: Vec<(usize, std::ops::Range<usize>, usize)>,
    plannings: Vec<coverage::Recorded>,
    layouts: Vec<Layout>,
    /// The declared layout each of the layouts comes from, by its place.
    bases: Vec<usize>,
}

/// Where Folio's layout sets what is not text.
#[derive(Default)]
struct Measures {
    boxes: Boxes,
    /// Those of the steps that change a drawing, by slide and step.
    stepped: HashMap<(usize, u32), Boxes>,
    drawings: Drawings,
    /// Where the text in the cells of grids written as shapes stands.
    extents: Extents,
    line_sets: HashMap<Location, LineSet>,
    /// The leading of its lines, in EMU.
    leadings: HashMap<Location, i64>,
    /// How wide the text in the cells of tables is.
    words: tables::Words,
}

/// The slide being written.
#[derive(Clone, Copy)]
struct Source<'s> {
    slide: &'s Slide,
    index: usize,
    /// Its layout, by its place among the deck's.
    layout: usize,
    /// Its master, likewise.
    master: usize,
}

/// The deck.
pub(super) fn deck<'a>(mut cx: Cx<'a>, setup: Setup<'a>) -> Made {
    cx.parents = folio_core::mapping::parents_of(setup.root);
    let made = slides(
        &mut cx,
        Of {
            styled: setup.styled,
            sheet: setup.sheet,
            slides: &setup.slides,
            frames: &setup.frames,
            layout_index: &setup.layout_index,
            declared: &setup.layouts,
            others: &setup.others,
            master: &setup.master,
            fonts: &setup.fonts,
            notes_font: setup.notes_font.as_deref(),
            note_elements: &setup.note_elements,
            step_styles: setup.step_styles.as_ref(),
            template: setup.template.as_ref().map(|(_, read)| &**read),
            size: setup.size,
            scale: setup.scale,
        },
        setup.layouts.clone(),
    );
    let setup = Setup {
        layouts: made.layouts,
        frames: Vec::new(),
        ..setup
    };
    let made = MadeSlides {
        slides: made.slides,
        groups: made.groups,
        plannings: made.plannings,
        dynamics: Default::default(),
        unplayed: Unplayed::default(),
        played: None,
        bases: made.bases,
    };
    finish(cx, setup, made)
}

/// Makes the deck's slides.
fn slides<'a>(cx: &mut Cx<'a>, of: Of<'a, '_>, declared: Vec<Layout>) -> Built {
    // A template's own theme is not read here.
    let dark = of.template.is_none().then(|| {
        let mut slots = cx.doc.slots.iter();
        let mapped = slots.find(|(slot, _)| *slot == ColorSlot::Dark1);
        Color::Rgb(mapped.map_or(Rgb(0, 0, 0), |(_, rgb)| *rgb))
    });
    cx.plain = Some(Box::new(State {
        scale: of.scale,
        dark,
        ..State::default()
    }));
    let mut layouts = Layouts::new(declared, of.frames, of.size, of.template.is_some());
    let mut matcher = of
        .template
        .map(|_| crate::pptx_template::Matcher::new(of.declared, &of.sheet.layouts));
    // Speaker notes of slides that hold nothing else go with the next.
    let mut carried = StagedNotes::new();
    let mut sources = Vec::new();
    for (index, slide) in of.slides.slides.iter().enumerate() {
        if slide.is_empty() {
            carried.extend(slide.notes.iter().map(|note| (*note, None)));
            continue;
        }
        let name = slide.layout.as_ref();
        let layout = match &mut matcher {
            Some(matcher) => matcher.index(cx.db, name),
            None => name
                .and_then(|name| of.layout_index.get(name).copied())
                .unwrap_or(0),
        };
        let other = slide.master.as_ref();
        let other = other.filter(|name| Some(*name) != of.slides.master.as_ref());
        let master = other.and_then(|name| of.others.iter().position(|(n, _)| n == name));
        let notes: StagedNotes = carried.drain(..).chain(notes::staged(slide)).collect();
        let source = Source {
            slide,
            index,
            layout,
            master: master.map_or(0, |k| k + 1),
        };
        sources.push((source, notes));
    }
    if let Some((_, notes)) = sources.last_mut() {
        notes.append(&mut carried);
    }
    let measures = measure(cx, &of, &sources);
    for (source, _) in &sources {
        report_areas(cx, &of, *source);
    }

    let mut out = Built {
        slides: Vec::new(),
        groups: Vec::new(),
        plannings: Vec::new(),
        layouts: Vec::new(),
        bases: Vec::new(),
    };
    for (source, notes) in &sources {
        cx.db.unwind_if_revision_cancelled();
        let slide = source.slide;
        let last = slide.last_step().max(1);
        cx.slide.changed = changed(cx, &of, *source);
        let start = out.slides.len();
        let mut maker = Maker {
            of: &of,
            source: *source,
            measures: &measures,
            layouts: &mut layouts,
            planned: native::Planned::default(),
            controls: controls(slide),
            notes,
            styles: of.step_styles.and_then(|all| all.slides.get(source.index)),
            shrunk: None,
        };
        let mut runs = Vec::new();
        for (n, steps) in segments(slide, last).into_iter().enumerate() {
            let first = *steps.start();
            let black = slide.is_black(first);
            if n > 0 {
                let reason = match black || slide.is_black(first - 1) {
                    true => SplitReason::Black,
                    false => SplitReason::Moved,
                };
                maker.planned.splits.push((first, reason, None));
            }
            runs.extend(match black {
                true => maker.black(cx, steps),
                false => maker.segment(cx, steps),
            });
        }
        out.slides.extend(parts::woven(runs));
        if let Some(shrunk) = maker.shrunk {
            report_shrunk(cx.db, shrunk, slide.span);
        }
        let planning = match last {
            1 => coverage::Planning::One,
            _ => coverage::Planning::Joined(maker.planned),
        };
        let range = start..out.slides.len();
        out.plannings.push(coverage::Recorded {
            group: source.index,
            planning,
            samples: 0,
        });
        out.groups.push((source.index, range, last as usize));
    }
    cx.slide.step = None;
    // Where no slide holds anything, the speaker notes have one of their own.
    if out.slides.is_empty()
        && !carried.is_empty()
        && let Some(last) = of.slides.slides.len().checked_sub(1)
    {
        let mut blank = DeckSlide::new(0);
        blank.notes = Some(cx.notes(of.note_elements, &carried, &(1..=1), of.notes_font));
        out.slides.push(blank);
        out.groups.push((last, 0..1, 1));
        out.plannings.push(coverage::Recorded {
            group: last,
            planning: coverage::Planning::One,
            samples: 0,
        });
    }
    (out.layouts, out.bases) = layouts.finish(&mut out.slides);
    out
}

/// The emphasis an easy-to-edit file shows for an alert's: a colour, or bold.
fn simple_emphasis(effect: &mut Option<Effect>) {
    simple(effect, &["color", "bold", "none"], "bold");
}

/// Puts an effect in place of one not `known`.
fn simple(effect: &mut Option<Effect>, known: &[&str], instead: &str) {
    if let Some(effect) = effect
        && !known.contains(&effect.name.as_str())
        && let Some(name) = folio_component::Name::new(instead)
    {
        effect.name = name;
        effect.args = Default::default();
    }
}

/// A slide's step controls, with the effects an easy-to-edit file plays: an
/// element appears or fades, and text is coloured or bold.
fn controls(slide: &Slide) -> Vec<StepControl> {
    let mut controls = slide.controls.to_vec();
    for control in &mut controls {
        let effects = &mut control.effects;
        simple(&mut effects.entrance, &["appear", "fade", "none"], "fade");
        simple(
            &mut effects.exit,
            &["appear", "disappear", "fade", "none"],
            "fade",
        );
        simple_emphasis(&mut effects.emphasis);
    }
    controls
}

/// The runs of a slide's steps that one arrangement of it can show: what
/// leaves makes room for what comes after it on another slide. A black step
/// is a run of its own.
fn segments(slide: &Slide, last: u32) -> Vec<std::ops::RangeInclusive<u32>> {
    let gone = |step: u32| -> HashSet<Location> {
        let state = slide.state(step);
        let pauses = state.pauses.into_iter();
        (state.absent.into_iter().chain(state.hidden))
            .chain(pauses)
            .collect()
    };
    let mut out = Vec::new();
    let mut start = 1;
    let mut left = false;
    let mut before = gone(1);
    for step in 2..=last {
        let now = gone(step);
        if slide.is_black(step) || slide.is_black(step - 1) {
            out.push(start..=step - 1);
            (start, left, before) = (step, false, now);
            continue;
        }
        left |= now.iter().any(|l| !before.contains(l));
        let comes = left && before.iter().any(|l| !now.contains(l));
        if comes {
            out.push(start..=step - 1);
            (start, left) = (step, false);
        }
        before = now;
    }
    out.push(start..=last);
    out
}

/// Where layout sets everything of the slides that is not text, from a walk
/// of each slide and its steps.
fn measure<'a>(
    cx: &mut Cx<'a>,
    of: &Of<'a, '_>,
    sources: &[(Source<'_>, StagedNotes)],
) -> Measures {
    let mut wanted: HashSet<Location> = HashSet::new();
    let mut natives: HashSet<Location> = HashSet::new();
    let mut texts: HashSet<Location> = HashSet::new();
    let mut cells: HashSet<Location> = HashSet::new();
    // The steps that change a drawing, with what they place.
    let mut changing: Vec<(usize, u32, HashSet<Location>)> = Vec::new();
    for (source, _) in sources {
        cx.slide.step = None;
        cx.slide.changed = changed(cx, of, *source);
        let placed = placed_by(cx, of, *source);
        let own = placed.boxes;
        wanted.extend(own.iter().copied());
        natives.extend(placed.drawn);
        texts.extend(placed.texts);
        cells.extend(placed.cells);
        let last = source.slide.last_step();
        if last < 2 {
            continue;
        }
        cx.slide.changes = false;
        let lit = || (1..=last).filter(|step| !source.slide.is_black(*step));
        for step in lit() {
            cx.slide.step = Some(view(of, *source, step));
            placed_by(cx, of, *source);
        }
        if std::mem::take(&mut cx.slide.changes) {
            changing.extend(lit().map(|step| (source.index, step, own.clone())));
        }
    }
    cx.slide.step = None;
    let mut out = Measures::default();
    let (db, build) = (cx.db, cx.build);
    if wanted.is_empty() {
        return out;
    }
    let settled = folio_core::pipeline::settle(db, build).clone();
    let pass = build.pass_of(db, settled);
    let Some(pages) = folio_core::layout::pages(db, pass).as_ref() else {
        return out;
    };
    let mut marks = Marks {
        markers: &cx.measuring.markers,
        led: HashSet::new(),
        footed: HashSet::new(),
        columned: HashSet::new(),
    };
    // What only the text in grids' cells needs.
    let (none, mut raised) = (HashSet::new(), Raised::new());
    if !texts.is_empty() {
        marks.add(&cx.collected.root, cx.props);
        raised = self::raised(db, pass);
        out.leadings = texts
            .iter()
            .filter_map(|at| {
                let block = cx.blocks.get(at)?;
                Some((*at, leading_of(cx.render.exporter.fonts, cx.props, block)))
            })
            .collect();
    }
    (out.boxes, out.extents) = boxes(pages, &wanted, &texts, &marks, &raised, of.scale);
    if !texts.is_empty()
        && let Some(lines) = folio_core::layout::lines(db, pass).as_ref()
        && let Some(text) = folio_core::text::text(db, pass).as_ref()
    {
        out.line_sets = line_sets_of(cx, (lines, text), of.scale, of.template.is_some());
    }
    if !cells.is_empty()
        && let Some(lines) = folio_core::layout::lines(db, pass).as_ref()
        && let Some(text) = folio_core::text::text(db, pass).as_ref()
    {
        out.words = tables::words(cx, &cells, (lines, text));
    }
    for at in natives {
        if let Some(drawing) = folio_core::layout::placed_drawing(db, pass, at) {
            out.drawings.insert((at, 0), drawing.clone());
        }
    }
    let steps: BTreeSet<u32> = changing.iter().map(|(_, step, _)| *step).collect();
    for step in steps {
        folio_core::layout::check_fitted_step(db, pass, step);
    }
    for (index, step, wanted) in changing {
        let Some(own) = folio_core::layout::slide_step_pages(db, pass, index, step) else {
            continue;
        };
        let mut on = pages.clone();
        on.pages = own.into_iter().collect();
        let own = boxes(&on, &wanted, &none, &marks, &raised, of.scale).0;
        out.stepped.insert((index, step), own);
        let build = build.base(db).with_step(db, step);
        let Some(text) = collect_text(db, build).as_ref() else {
            continue;
        };
        for at in wanted {
            if let Some(drawing) = folio_core::layout::placed_drawing(db, build, at)
                && let Some(plain) = out.drawings.get(&(at, 0))
            {
                let drawing = with_paragraphs_of(drawing, text, plain, cx.collected);
                let drawing = std::sync::Arc::new(drawing);
                out.drawings.insert((at, step), drawing);
            }
        }
    }
    out
}

/// What a step of a slide needs of Folio's layout.
#[derive(Default)]
struct Wanted {
    /// The elements whose boxes it needs.
    boxes: HashSet<Location>,
    /// The drawings among them that are written as shapes.
    drawn: HashSet<Location>,
    /// Those that place the text of the cells of grids written as shapes.
    texts: HashSet<Location>,
    /// The blocks of the text in the cells of tables.
    cells: HashSet<Location>,
}

impl Wanted {
    fn add(&mut self, items: &[Item]) {
        for item in items {
            match item {
                Item::Text(..) | Item::Callout(_) => {}
                Item::Free(free, _) => self.free(free),
                Item::Grid(grid, held) => {
                    self.boxes.insert(*grid);
                    for free in held {
                        self.free(free);
                        self.texts.extend(free.measured());
                    }
                }
                Item::Row(columns) => {
                    for (cells, items) in columns {
                        self.boxes.extend(cells.iter().copied());
                        self.add(items);
                    }
                }
            }
        }
    }

    fn free(&mut self, free: &Free) {
        self.boxes.extend(free.placed_at());
        if let FreeKind::Table(_, cells) = &free.kind {
            let owners = cells.places.iter().flat_map(|place| &place.owners);
            self.cells.extend(owners.copied());
        }
        if matches!(free.kind, FreeKind::Native(_)) {
            self.drawn.insert(free.location);
        }
    }
}

/// What a slide's step needs of layout.
fn placed_by<'a>(cx: &mut Cx<'a>, of: &Of<'a, '_>, source: Source<'_>) -> Wanted {
    let mut wanted = Wanted::default();
    let raw = walk(cx, of, source);
    for region in raw.regions.iter().map(|r| &r.items).chain([&raw.foot]) {
        wanted.add(region);
    }
    wanted
}

impl<'a, 'b> Of<'a, 'b> {
    /// The stylesheet's layout of a slide.
    fn sheet_layout(&self, slide: &Slide) -> Option<&'a SlideLayout> {
        let named = slide.layout.as_ref();
        let named = named.and_then(|name| self.sheet.layouts.iter().rfind(|l| l.name == *name));
        named.or(self.sheet.layouts.first())
    }

    /// The template's layout a slide is on.
    fn on(&self, source: Source<'_>) -> Option<(&'b Template, &'b TemplateLayout)> {
        let template = self.template?;
        Some((template, template.layouts.get(source.layout)?))
    }

    /// The placeholders of the template that a slide's areas fill, each with
    /// its frame.
    fn template_areas(&self, source: Source<'_>) -> HashMap<String, (AreaPlaceholder, Frame)> {
        let Some(on) = self.on(source) else {
            return HashMap::new();
        };
        let sheet = self.sheet_layout(source.slide);
        let areas = source.slide.areas.as_deref();
        let own = |l: &Location| areas.is_some_and(|a| a.blocks.iter().any(|(b, _)| b == l));
        let flows = sheet.is_some_and(|l| l.area("body").is_some())
            || source.slide.blocks.iter().any(|l| !own(l));
        area_places(Some(on), None, sheet, flows)
    }
}

/// Lists in the export report the areas of a slide that its template has no
/// placeholder for, whose text is in text boxes.
fn report_areas(cx: &mut Cx<'_>, of: &Of<'_, '_>, source: Source<'_>) {
    let (Some(_), Some(areas)) = (of.template, source.slide.areas.as_deref()) else {
        return;
    };
    let places = of.template_areas(source);
    for (n, area) in areas.areas.iter().enumerate() {
        let name = area.name.as_str();
        if matches!(name, "title" | "body" | "picture") || places.contains_key(name) {
            continue;
        }
        let Some((block, _)) = areas.blocks.iter().find(|(_, at)| *at == n) else {
            continue;
        };
        let span = cx.blocks.get(block).map_or(source.slide.span, |b| b.span);
        let element = cx.element_name(*block).unwrap_or_default();
        let at = cx.id(span, *block);
        cx.report.direct.push(folio_ooxml::docx::Direct {
            property: "slide-area".to_owned(),
            element,
            reason: folio_ooxml::report::DirectReason::FixedPlace,
            at,
        });
    }
}

/// What a step of a slide shows, as Folio has it.
fn view(of: &Of<'_, '_>, source: Source<'_>, step: u32) -> StepView {
    let styles = of
        .step_styles
        .and_then(|s| s.slides.get(source.index))
        .and_then(|s| s.steps.get(step as usize - 1));
    let mut view = StepView::new(source.slide, step, styles);
    view.alerted.values_mut().for_each(simple_emphasis);
    view
}

/// What the steps of a slide change, which the writing of its grids reads.
fn changed(cx: &Cx<'_>, of: &Of<'_, '_>, source: Source<'_>) -> grid::Changed {
    if source.slide.last_step() < 2 {
        return grid::Changed::default();
    }
    let styles = of.step_styles.and_then(|s| s.slides.get(source.index));
    grid::Changed::new(source.slide, styles, &cx.parents)
}

/// The items of a region before they are measured.
struct RawRegion {
    kind: PlaceholderKind,
    frame: Frame,
    items: Vec<Item>,
    columns: Option<folio_ooxml::deck::TextColumns>,
}

/// A slide's step before its pictures are sized.
struct Raw {
    title: Option<TextBody>,
    title_at: Option<Location>,
    title_frame: Option<Frame>,
    regions: Vec<RawRegion>,
    foot: Vec<Item>,
}

/// The items of a slide on the step that
/// [`OnSlide::step`](super::cx::OnSlide::step) shows.
fn walk<'a>(cx: &mut Cx<'a>, of: &Of<'a, '_>, source: Source<'_>) -> Raw {
    let Source { slide, .. } = source;
    let props = cx.props;
    let style = match source.master {
        0 => of.master,
        k => &of.others[k - 1].1,
    };
    let background = slide.background.map(rgb_color).or(style.background);
    cx.slide.under = match background {
        Some(Color::Rgb(rgb)) => rgb,
        _ => Rgb(0xff, 0xff, 0xff),
    };
    cx.slide.cell_base = of.template.is_none().then(|| style.body.clone());
    cx.plain_state().color = style.body.color;
    cx.slide.skip.clear();
    cx.slide.pictures.clear();
    let sheet_layout = of.sheet_layout(slide);
    // A template's placeholders are where its layout has them.
    let template_areas = of.template_areas(source);
    let template_body = of.on(source).and_then(|_| {
        let layout = of.declared.get(source.layout)?;
        layout.frame(&PlaceholderKind::Body)
    });
    let placing = slide.areas.as_deref();
    let named = |at: usize| placing.map(|a| a.areas[at].name.as_str());

    // The title: the element whose role it is, the first in the area
    // `title`, or the part of a template that has the role.
    let title = slide.title.or_else(|| {
        let areas = placing?;
        let at = areas
            .areas
            .iter()
            .position(|a| a.name.as_str() == "title")?;
        let mut blocks = areas.blocks.iter();
        let first = blocks.find(|(l, a)| *a == at && !slide.pictures.contains(l))?;
        Some(first.0)
    });
    cx.title.part = None;
    let mut title_block = title.and_then(|title| cx.blocks.get(&title).copied());
    let mut part = None;
    if title.is_none() {
        part = cx.blocks.get(&slide.start).and_then(|b| {
            title_part(b, props).or_else(|| {
                let first = b.children.iter().find_map(|child| match child {
                    TextFlow::Block(first) if first.part.is_none() => Some(first),
                    _ => None,
                });
                first.and_then(|first| title_part(first, props))
            })
        });
        title_block = part;
    }
    let mut free = Vec::new();
    let mut made_title = None;
    if let Some(block) = title_block {
        let base = match of.template {
            Some(_) => of.fonts.refer(&run_style(props, &block.style)),
            None => style.title.clone(),
        };
        if part.is_some() {
            cx.title.font = Some(match of.template {
                Some(_) => None,
                None => of.fonts.family(style.title.font.as_ref()),
            });
        }
        let mut body = TextBody::default();
        let grouped = cx.grouping.owners.replace(Vec::new());
        cx.block(block, &base, of.fonts, 0, &mut body, &mut free, false);
        cx.grouping.owners = grouped;
        cx.title.font = None;
        if part.is_some() {
            // It takes the master's title look, but for its emphasis.
            for run in body.paragraphs.iter_mut().flat_map(|p| &mut p.runs) {
                run.style = TextStyle {
                    bold: run.style.bold,
                    italic: run.style.italic,
                    caps: run.style.caps,
                    hidden: run.style.hidden,
                    baseline: run.style.baseline,
                    ..TextStyle::default()
                };
            }
        }
        for paragraph in &mut body.paragraphs {
            paragraph.own_space = None;
        }
        made_title = (!body.is_empty() || slide.title.is_some()).then_some(body);
    }
    cx.title.part = part;
    let title_area = title
        .zip(placing)
        .and_then(|(title, areas)| areas.of(title));
    let title_frame = title_area
        .and_then(named)
        .filter(|name| *name != "title")
        .and_then(|name| area_frame(sheet_layout?, name, of.size));

    // The regions, each with the blocks it holds.
    let style_of = (&style.body, of.fonts);
    let mut regions = Vec::new();
    let own = |kind: &PlaceholderKind| {
        let layout = match of.template {
            Some(_) => None,
            None => sheet_layout,
        }?;
        let name = match kind {
            PlaceholderKind::Body => "body",
            PlaceholderKind::Other(name) => name,
            _ => return None,
        };
        area_frame(layout, name, of.size)
    };
    let frames = of.frames.get(source.master).or(of.frames.first());
    let body_frame = template_body
        .or_else(|| own(&PlaceholderKind::Body))
        .or_else(|| sheet_layout.and_then(|l| area_frame(l, "body", of.size)))
        .or(frames.map(|[_, body]| *body))
        .unwrap_or_else(|| default_body(of.size));
    let mut region = |cx: &mut Cx<'a>, kind, frame, blocks: &[Location], first: Vec<Free>| {
        let (mut items, columns) = cx.plain_region(blocks, title, style_of);
        let at = 0;
        items.splice(
            at..at,
            (first.into_iter()).map(|free| Item::Free(free, Align::Start)),
        );
        if !items.is_empty() {
            regions.push(RawRegion {
                kind,
                frame,
                items,
                columns,
            });
        }
    };
    cx.slide.skip.extend(title);
    match placing {
        Some(areas) => {
            cx.slide.skip.extend(areas.blocks.iter().map(|(l, _)| *l));
            // What stands in an area: not what holds the areas' blocks.
            let mut within = HashMap::new();
            for (block, area) in &areas.blocks {
                if let Some(block) = cx.blocks.get(block) {
                    stand_in(block, *area, &mut within);
                }
            }
            let loose = slide.blocks.iter().filter(|l| !within.contains_key(*l));
            let loose: Vec<Location> = loose.copied().collect();
            let mut flowed = false;
            for (n, area) in areas.areas.iter().enumerate() {
                let name = area.name.as_str();
                let own = areas.blocks.iter().filter(|(_, at)| *at == n);
                let own = own.map(|(l, _)| *l);
                let blocks: Vec<Location> = match name {
                    "body" => loose.iter().copied().chain(own).collect(),
                    _ => own.collect(),
                };
                flowed |= name == "body";
                let kind = match name {
                    "title" => PlaceholderKind::Other("Text".into()),
                    "body" => PlaceholderKind::Body,
                    "picture" => PlaceholderKind::Picture,
                    name => PlaceholderKind::Other(name.into()),
                };
                let frame = match (template_areas.get(name), name) {
                    (Some((_, frame)), _) => Some(*frame),
                    (None, "body") if template_body.is_some() => template_body,
                    // A picture's place is its area, without a text's margins.
                    (None, "picture") => (sheet_layout.and_then(|l| l.area(name)))
                        .map(|area| frame_of_area(area, of.size))
                        .or(Some(Frame {
                            x: body_frame.x + INSET_X,
                            width: (body_frame.width - 2 * INSET_X).max(1),
                            ..body_frame
                        })),
                    _ => sheet_layout.and_then(|l| area_frame(l, name, of.size)),
                };
                region(cx, kind, frame.unwrap_or(body_frame), &blocks, Vec::new());
            }
            if !flowed || !free.is_empty() {
                let blocks = if flowed { &[][..] } else { &loose };
                region(cx, PlaceholderKind::Body, body_frame, blocks, free);
            }
        }
        None => {
            // The first pictures of the slide in its layout's picture
            // placeholders, with their captions.
            let places: Vec<Frame> = match of.on(source) {
                Some((template, layout)) => (template.pictures(layout).into_iter())
                    .filter_map(|p| template.frame(p))
                    .collect(),
                None => sheet_layout
                    .iter()
                    .flat_map(|l| &l.areas)
                    .filter(|area| area.name.as_str() == "picture")
                    .map(|area| frame_of_area(area, of.size))
                    .collect(),
            };
            let mut pictures: Vec<Location> = Vec::new();
            for picture in &slide.pictures {
                // One that no step here shows leaves its place to the next.
                if cx.stands_in_one(*picture, &slide.pictures)
                    || cx.shown(*picture) == Shown::Absent
                {
                    continue;
                }
                let block = match cx.blocks.contains_key(picture) {
                    true => Some(*picture),
                    false => cx.paragraph_of(*picture, &slide.blocks),
                };
                let block = block.filter(|l| cx.blocks.get(l).is_some_and(|b| !b.margin));
                pictures.extend(block.filter(|l| !pictures.contains(l)));
            }
            pictures.truncate(places.len());
            for (picture, frame) in pictures.iter().zip(places) {
                let kind = PlaceholderKind::Picture;
                region(cx, kind, frame, std::slice::from_ref(picture), Vec::new());
            }
            cx.slide.skip.extend(pictures.iter().copied());
            let left = slide.blocks.iter().filter(|l| !pictures.contains(l));
            let blocks: Vec<Location> = left.copied().collect();
            region(cx, PlaceholderKind::Body, body_frame, &blocks, free);
        }
    }
    cx.title.part = None;
    let foot = cx.plain.as_mut().map(|s| std::mem::take(&mut s.foot));
    Raw {
        title: made_title,
        title_at: title_block.map(|b| b.location),
        title_frame,
        regions,
        foot: foot.unwrap_or_default(),
    }
}

/// What a slide shows first and last ([`parts::Part::first`]).
type Looks = [Option<DeckSlide>; 2];

/// Makes the slides of one of the document's.
struct Maker<'m, 'a, 'b> {
    of: &'m Of<'a, 'b>,
    source: Source<'m>,
    measures: &'m Measures,
    layouts: &'m mut Layouts,
    planned: native::Planned,
    controls: Vec<StepControl>,
    /// Its speaker notes, with their steps.
    notes: &'m [(Location, Option<StepSet>)],
    /// What its steps restyle.
    styles: Option<&'m SlideSteps>,
    /// How far the smallest of its text is shrunk.
    shrunk: Option<Shrink>,
}

impl<'a> Maker<'_, 'a, '_> {
    /// The step of `steps`, one arrangement of the slide, or with `None` the
    /// arrangement itself: all that any of them shows.
    fn view(&self, steps: &std::ops::RangeInclusive<u32>, step: Option<u32>) -> Option<StepView> {
        let slide = self.source.slide;
        if slide.last_step() < 2 {
            return None;
        }
        // What none of them shows is not there; what others show keeps its
        // place.
        let hidden = |step: u32| -> HashSet<Location> {
            let state = slide.state(step);
            state.absent.into_iter().chain(state.hidden).collect()
        };
        let mut gone = hidden(*steps.start());
        for step in steps.clone().skip(1) {
            let own = hidden(step);
            gone.retain(|l| own.contains(l));
        }
        let mut cut: Vec<Location> = slide.state(*steps.start()).pauses.into_iter().collect();
        for step in steps.clone().skip(1) {
            let own = slide.state(step).pauses;
            cut.retain(|l| own.contains(l));
        }
        let mut view = view(self.of, self.source, step.unwrap_or(*steps.end()));
        view.hidden = match step {
            Some(step) => hidden(step).difference(&gone).copied().collect(),
            None => HashSet::new(),
        };
        view.absent = gone;
        match step {
            Some(_) => view.pauses.retain(|l| !cut.contains(l)),
            None => {
                view.pauses.clear();
                view.alerted.clear();
                view.restyled.clear();
                view.parts.clear();
            }
        }
        view.cut = cut;
        Some(view)
    }

    /// The step shown, its pictures sized as layout has them.
    fn walked(&self, cx: &mut Cx<'a>, view: Option<StepView>, step: Option<u32>) -> Walked {
        cx.slide.step = view;
        let raw = walk(cx, self.of, self.source);
        let mut out = Walked {
            title: raw.title,
            title_at: raw.title_at,
            title_frame: raw.title_frame,
            regions: Vec::new(),
            foot: Vec::new(),
            texts: Vec::new(),
            objects: HashMap::new(),
        };
        for region in raw.regions {
            let nodes = self.nodes(cx, region.items, step, &mut out);
            out.regions.push(Region {
                kind: region.kind,
                frame: region.frame,
                nodes,
                columns: region.columns,
            });
        }
        let foot = self.nodes(cx, raw.foot, step, &mut out);
        out.foot = foot;
        out
    }

    /// Sorts items into the step's texts and shapes.
    fn nodes(
        &self,
        cx: &mut Cx<'a>,
        items: Vec<Item>,
        step: Option<u32>,
        out: &mut Walked,
    ) -> Vec<Node> {
        let mut nodes: Vec<Node> = Vec::new();
        for item in items {
            match item {
                Item::Text(paragraph, owner, caption) => {
                    let n = out.texts.len();
                    out.texts.push((*paragraph, owner));
                    match nodes.last_mut() {
                        Some(Node::Text(texts, own)) if *own == caption => texts.push(n),
                        _ => nodes.push(Node::Text(vec![n], caption)),
                    }
                }
                Item::Callout(callout) => {
                    let key = out.key(callout.at);
                    nodes.push(Node::Object(key));
                    out.objects.insert(key, Object::Callout(*callout));
                }
                Item::Free(free, align) => {
                    let at = free.location;
                    let owners = match &free.kind {
                        FreeKind::Table(_, cells) => tables::owners(cells),
                        _ => Vec::new(),
                    };
                    for shape in self.sized(cx, free, step) {
                        let key = out.key(at);
                        nodes.push(Node::Object(key));
                        let object = match shape {
                            Shape::Table { .. } => {
                                let mut table = tables::Sized::new(cx, shape, align, at);
                                table.measure(cx, &owners, &self.measures.words);
                                Object::Table(Box::new(table))
                            }
                            shape => Object::Shape(shape, align),
                        };
                        out.objects.insert(key, object);
                    }
                }
                Item::Grid(at, held) => {
                    if let Some(grid) = self.together(cx, at, held, step) {
                        let key = out.key(at);
                        nodes.push(Node::Object(key));
                        out.objects.insert(key, grid);
                    }
                }
                Item::Row(columns) => {
                    let width = |cells: &[Location]| -> f64 {
                        let own = cells.iter().map(|cell| {
                            let own = self.measures.boxes.get(cell);
                            own.map_or(1.0, |(_, size, _)| size.width.to_pt().max(1.0))
                        });
                        own.sum()
                    };
                    let columns = columns
                        .into_iter()
                        .map(|(cells, items)| (width(&cells), self.nodes(cx, items, step, out)))
                        .collect();
                    nodes.push(Node::Row(columns));
                }
            }
        }
        nodes
    }

    /// The shapes of a picture, a table or a drawing at the size Folio's
    /// layout gives it, a table's cells with the padding they declare.
    fn sized(&self, cx: &mut Cx<'a>, free: Free, step: Option<u32>) -> Vec<Shape> {
        let padding: Vec<(usize, usize, [i64; 4])> = match &free.kind {
            FreeKind::Table(_, cells) => (cells.places.iter())
                .map(|p| {
                    let (l, r) = p.insets;
                    let (t, b) = p.heads;
                    (p.row, p.col, [emu(l), emu(t), emu(r), emu(b)])
                })
                .collect(),
            _ => Vec::new(),
        };
        let mut scratch = DeckSlide::new(0);
        let measures = self.measures;
        let at = (self.source.index, step.unwrap_or(0));
        place(
            &mut scratch,
            vec![free],
            default_body(self.of.size),
            &LaidOut {
                boxes: &measures.boxes,
                stepped: measures.stepped.get(&at),
                drawings: &measures.drawings,
                step: at.1,
                inline: &InlineParts::new(),
                page: None,
                scale: self.of.scale,
            },
            &mut cx.render,
        );
        for shape in &mut scratch.shapes {
            let Shape::Table { table, .. } = shape else {
                continue;
            };
            for (row, col, own) in &padding {
                let cell = table.rows.get_mut(*row).and_then(|(_, r)| r.get_mut(*col));
                if let Some(TableCell::Cell {
                    top,
                    bottom,
                    left,
                    right,
                    ..
                }) = cell
                {
                    // PowerPoint's own margins where none is declared.
                    let some = |v: i64| (v > 0).then_some(v);
                    (*left, *top) = (some(own[0]), some(own[1]));
                    (*right, *bottom) = (some(own[2]), some(own[3]));
                }
            }
        }
        scratch.shapes
    }

    /// A grid as shapes and what stands in its cells, the text where layout
    /// has it; `None` where nothing of it shows.
    fn together(
        &self,
        cx: &mut Cx<'a>,
        grid: Location,
        mut held: Vec<Free>,
        step: Option<u32>,
    ) -> Option<Object> {
        let under = cx.slide.under;
        let pad = |at: Location| match cx.blocks.get(&at) {
            Some(block) => Look::of(cx.props, block, under).padding,
            None => [0; 4],
        };
        let measures = self.measures;
        let measured = Measured {
            extents: &measures.extents,
            opened: &cx.measuring.opened,
            natural: false,
            tighter: &HashMap::new(),
            singles: &HashMap::new(),
            leadings: &measures.leadings,
            tops: &HashMap::new(),
            area_tops: &HashMap::new(),
            exact: &[],
            line_sets: &measures.line_sets,
            scale: self.of.scale.1,
            keep_room: true,
            spaces: None,
            vacated: &HashSet::new(),
            boxed_in: &cx.measuring.boxed_in,
            list_insets: &HashMap::new(),
            fitted: &cx.measuring.fitted,
        };
        let broken = grid::settle(&mut held, measured, self.of.scale, &pad);
        for free in &mut held {
            match &mut free.kind {
                FreeKind::Group(grouped) => {
                    grouped.space(free.location, measured, self.of.scale);
                }
                FreeKind::Cells(cells) => cells.wider = true,
                _ => {}
            }
        }
        // The spacing of its lines, in the steps of the rest of the slide.
        for (body, owners) in held.iter_mut().flat_map(Free::texts_mut) {
            for (paragraph, owner) in body.paragraphs.iter_mut().zip(owners) {
                paragraph.line_percent = match measures.line_sets.contains_key(owner) {
                    true => paragraph.line_percent.and_then(in_steps),
                    false => cx.blocks.get(owner).and_then(|b| cx.plain_percent(b)),
                };
            }
        }
        for span in broken {
            if cx.plain_state().tall.insert(span) {
                grid_overflows(cx.db, span);
            }
        }
        let mut scratch = DeckSlide::new(0);
        let at = (self.source.index, step.unwrap_or(0));
        // What is not there on a step moves the grid on the step's page, but
        // not on the slide.
        let stepped = measures.stepped.get(&at).map(|own| {
            let mut own = own.clone();
            if let (Some(whole), Some(here)) = (measures.boxes.get(&grid), own.get(&grid)) {
                let (x, y) = (whole.0.x - here.0.x, whole.0.y - here.0.y);
                for (corner, ..) in own.values_mut() {
                    (corner.x, corner.y) = (corner.x + x, corner.y + y);
                }
            }
            own
        });
        let mut placed = place(
            &mut scratch,
            held,
            default_body(self.of.size),
            &LaidOut {
                boxes: &measures.boxes,
                stepped: stepped.as_ref(),
                drawings: &measures.drawings,
                step: at.1,
                inline: &InlineParts::new(),
                page: None,
                scale: self.of.scale,
            },
            &mut cx.render,
        );
        placed.note(&scratch, None);
        let shapes = scratch.behind.into_iter().zip(placed.behind);
        let shapes = shapes.chain(scratch.shapes.into_iter().zip(placed.shapes));
        let shapes: Vec<_> = shapes
            .map(|(shape, of)| (of.unwrap_or(grid), shape))
            .collect();
        let around = shapes.iter().map(|(_, s)| native::frame_of(s));
        let around = around.reduce(|a, b| {
            let (x, y) = (a.x.min(b.x), a.y.min(b.y));
            Frame {
                x,
                y,
                width: (a.x + a.width).max(b.x + b.width) - x,
                height: (a.y + a.height).max(b.y + b.height) - y,
            }
        })?;
        Some(Object::Together(shapes, around))
    }

    /// The slide of a black step, `steps` being that one alone.
    fn black(
        &self,
        cx: &mut Cx<'a>,
        steps: std::ops::RangeInclusive<u32>,
    ) -> Vec<Vec<parts::Part>> {
        let own = DeckSlide::black(self.source.layout, self.source.master);
        let look = Some(native::plain(&own));
        let mut slides = [(own, *steps.start())];
        self.note(cx, &mut slides, *steps.end());
        vec![vec![parts::Part {
            slides: slides.into_iter().map(|(slide, _)| slide).collect(),
            first: look.clone(),
            last: look,
            noted: false,
        }]]
    }

    /// The slides of steps that one arrangement shows, and where it cannot,
    /// of shorter runs of them: each run the parts it takes.
    fn segment(
        &mut self,
        cx: &mut Cx<'a>,
        steps: std::ops::RangeInclusive<u32>,
    ) -> Vec<Vec<parts::Part>> {
        let single = steps.start() == steps.end();
        let first = *steps.start();
        let mut walks: Vec<(u32, Walked)> = Vec::new();
        for step in steps.clone() {
            let view = self.view(&steps, Some(step));
            walks.push((step, self.walked(cx, view, Some(step))));
        }
        let whole;
        let full = match single {
            true => &walks[0].1,
            false => {
                let view = self.view(&steps, None);
                whole = self.walked(cx, view, None);
                // A step that has other text is a slide of its own.
                let alike = |walk: &Walked| {
                    let owners = |w: &Walked| w.texts.iter().map(|t| t.1).collect::<Vec<_>>();
                    owners(walk) == owners(&whole) && walk.title.is_some() == whole.title.is_some()
                };
                if !walks.iter().all(|(_, walk)| alike(walk)) {
                    return self.apart(cx, steps.map(|step| step..=step).collect());
                }
                &whole
            }
        };
        let start = cx.blocks.get(&self.source.slide.start).map(|b| &b.style);
        let fitting = Fitting {
            least: LEAST_TEXT,
            ..Fitting::of(cx.props, &self.of.styled.root.style, start)
        };
        let body_size = self.master().body.size;
        let arranged = arrange::pages(full, (self.of.size, body_size), fitting);
        if arranged.error {
            diag::report(
                cx.db,
                Diagnostic::error(
                    self.source.slide.span,
                    "the text of this slide does not fit it",
                )
                .with_hint("shorten it, or set `slide-overflow: shrink` on the slide (SPEC §11.3)"),
            );
        }
        for page in &arranged.pages {
            for slot in &page.slots {
                if let What::Text {
                    shrink: Some(own), ..
                } = &slot.what
                    && self.shrunk.is_none_or(|s| own.font_scale < s.font_scale)
                {
                    self.shrunk = Some(*own);
                }
            }
        }
        let mut runs = Vec::new();
        let mut starts = BTreeSet::from([first]);
        let mut planned = native::Planned::default();
        let paged = arranged.pages.len() > 1;
        // A step that changes only the speaker notes starts other slides of
        // the same arrangement.
        let chunks: Vec<_> = walks.chunk_by(|_, (step, _)| !self.stays(*step)).collect();
        for walks in chunks {
            let (Some((own, _)), Some((end, _))) = (walks.first(), walks.last()) else {
                continue;
            };
            let noted = notes::changes_at(self.source.slide, *own);
            if *own != first {
                planned.splits.push((*own, SplitReason::Still, None));
            }
            let mut out = Vec::new();
            for (n, page) in arranged.pages.iter().enumerate() {
                let (mut slides, [first, last], joined) =
                    self.page(cx, page, full, walks, paged.then_some(n));
                self.note(cx, &mut slides, *end);
                planned.splits.extend(joined.splits);
                planned.swaps += joined.swaps;
                starts.extend(slides.iter().map(|(_, first)| *first));
                let slides = slides.into_iter().map(|(slide, _)| slide).collect();
                out.push(parts::Part {
                    slides,
                    first,
                    last,
                    noted,
                });
            }
            runs.push(out);
        }
        starts.retain(|step| *step == first || !self.stays(*step));
        // Steps that take several slides go through them one after the other,
        // not through all of them for each run of steps (D-2128-1).
        if starts.len() > 1 && !single && !paged {
            let starts: Vec<u32> = starts.into_iter().collect();
            let ends = starts.iter().skip(1).map(|s| s - 1).chain([*steps.end()]);
            let parts: Vec<_> = starts.iter().zip(ends).map(|(s, e)| *s..=e).collect();
            planned
                .splits
                .retain(|(_, reason, _)| *reason != SplitReason::Still);
            self.planned.splits.extend(planned.splits);
            return self.apart_joined(cx, parts);
        }
        self.planned.swaps += planned.swaps;
        planned
            .splits
            .retain(|(_, reason, _)| paged || *reason == SplitReason::Still);
        self.planned.splits.extend(planned.splits);
        runs
    }

    /// Whether only the speaker notes change at step `step` of the slide: it
    /// then is a slide of its own, as nothing plays on a click into it.
    fn stays(&self, step: u32) -> bool {
        let slide = self.source.slide;
        let style = |step: u32| {
            let own = self.styles?.steps.get(step as usize - 1)?;
            Some((&own.restyled, &own.parts))
        };
        step > 1
            && notes::changes_at(slide, step)
            && slide.state(step) == slide.state(step - 1)
            && style(step) == style(step - 1)
    }

    /// Writes the speaker notes of the steps that each of a page's slides
    /// shows, up to `end`, which is the last of them.
    fn note(&self, cx: &mut Cx<'a>, slides: &mut [(DeckSlide, u32)], end: u32) {
        let mut next = end + 1;
        for (slide, first) in slides.iter_mut().rev() {
            let steps = *first..=(next - 1).max(*first);
            let notes = cx.notes(
                self.of.note_elements,
                self.notes,
                &steps,
                self.of.notes_font,
            );
            slide.notes = (!notes.is_empty()).then_some(notes);
            next = *first;
        }
    }

    /// The slides of runs of steps that no one slide shows.
    fn apart(
        &mut self,
        cx: &mut Cx<'a>,
        parts: Vec<std::ops::RangeInclusive<u32>>,
    ) -> Vec<Vec<parts::Part>> {
        for part in parts.iter().skip(1) {
            let reason = match self.stays(*part.start()) {
                true => SplitReason::Still,
                false => SplitReason::Partial,
            };
            let split = (*part.start(), reason, None);
            self.planned.splits.push(split);
        }
        self.apart_joined(cx, parts)
    }

    /// [`Self::apart`], the reasons noted.
    fn apart_joined(
        &mut self,
        cx: &mut Cx<'a>,
        parts: Vec<std::ops::RangeInclusive<u32>>,
    ) -> Vec<Vec<parts::Part>> {
        let parts = parts.into_iter();
        parts.flat_map(|part| self.segment(cx, part)).collect()
    }

    /// The slide's master.
    fn master(&self) -> &Master {
        match self.source.master {
            0 => self.of.master,
            k => &self.of.others[k - 1].1,
        }
    }

    /// The slides of a page of the arrangement, each with the step it shows
    /// first: one, with a click for each step that changes it, where
    /// PowerPoint can show them so; with what it shows first and last. One of
    /// several, by its place `part`, starts with the first step that shows
    /// something on it.
    fn page(
        &mut self,
        cx: &mut Cx<'a>,
        page: &Page,
        full: &Walked,
        walks: &[(u32, Walked)],
        part: Option<usize>,
    ) -> (Vec<(DeckSlide, u32)>, Looks, native::Planned) {
        let needed: Vec<_> = page
            .slots
            .iter()
            .filter_map(|slot| {
                Some(layouts::Needed {
                    kind: slot.kind.clone()?,
                    frame: placeholder_frame(slot, full),
                    align: self.aligned(slot, full),
                    shape: placeholder_shape(slot, full),
                })
            })
            .collect();
        let layout = self
            .layouts
            .of((self.source.layout, self.source.master), &needed);
        // The pictures and tables that fill placeholders, by their frames.
        let mut counts = [0u32; 2];
        let mut fills: Vec<(Key, u32)> = Vec::new();
        // A template has those of its own layouts alone, which are pictures'.
        let on_template = self.of.template.is_some();
        for slot in &page.slots {
            if let What::Object(key, sort @ (Sort::Picture | Sort::Table)) = &slot.what
                && (!on_template || slot.fills && *sort == Sort::Picture)
            {
                let count = &mut counts[usize::from(*sort == Sort::Table)];
                fills.push((*key, *count));
                *count += 1;
            }
        }
        let later = part.is_some_and(|n| n > 0);
        let title = walks.last().and_then(|(_, walk)| walk.title.clone());
        let title = title.map(|title| TextBody {
            anchor: None,
            ..title
        });
        let mut made: Vec<native::Made> = Vec::new();
        let mut last: Option<DeckSlide> = None;
        for (step, walk) in walks {
            let mut own = self.made(cx, (page, layout), full, (*step, walk));
            if later {
                if made.is_empty() && parts::blank(&own.slide) {
                    continue;
                }
                // The first has shown its title change; here it stands as the
                // last step has it.
                own.slide.title.clone_from(&title);
                own.title = None;
            }
            // A step that changes nothing here is no click.
            let look = native::plain(&own.slide);
            if last.as_ref() != Some(&look) {
                last = Some(look);
                made.push(own);
            }
        }
        let frames: Vec<(Frame, u32, bool)> = {
            let first = |key: &Key| page.slots.iter().find(|s| s.what.is(key));
            fills
                .iter()
                .filter_map(|(key, n)| {
                    let slot = first(key)?;
                    let object = full.objects.get(key)?;
                    let table = matches!(object, Object::Table(_));
                    Some((arrange::object_frame(object, slot), *n, table))
                })
                .collect()
        };
        let fill = |slide: &mut DeckSlide| {
            let mut left = frames.clone();
            for (n, shape) in slide.shapes.iter().enumerate() {
                let table = match shape {
                    Shape::Picture { .. } => false,
                    Shape::Table { .. } => true,
                    _ => continue,
                };
                let at = native::frame_of(shape);
                let own = left.iter().position(|(f, _, t)| *f == at && *t == table);
                if let Some(own) = own {
                    slide.fills.push((n, left.remove(own).1));
                }
            }
        };
        let steps: Vec<u32> = made.iter().map(|m| m.step).collect();
        let (videos, log) = (&cx.doc.videos, &cx.log.provenance);
        // The steps after these have slides of their own, but for a last one
        // that changes nothing.
        let end = walks.last().map_or(1, |(step, _)| *step);
        let end = match end < self.source.slide.last_step() {
            true => end,
            false => u32::MAX,
        };
        let look = |made: Option<&native::Made>| parts::look(&made?.slide, part.unwrap_or(0));
        let looks = [look(made.first()), look(made.last())];
        if made.len() < 2 {
            let slides = made.into_iter().zip(steps);
            let slides = slides.map(|(made, step)| {
                let mut slide = made.slide;
                fill(&mut slide);
                let shown = videos::Steps {
                    clicks: vec![step],
                    last: end,
                };
                let shown = videos::add_clicks(videos, &mut slide, shown, log);
                videos::apply(videos, &mut slide, &shown, log);
                (slide, step)
            });
            return (slides.collect(), looks, native::Planned::default());
        }
        let body = self.master().body.color;
        let text = match self.of.template {
            Some(_) => None,
            None => body.or(Some(Color::Scheme(ColorSlot::Dark1))),
        };
        let none = HashSet::new();
        let controls = native::Controls {
            controls: &self.controls,
            parents: &cx.parents,
            text,
            flipbooks: &none,
            restyled: &[],
            copies: false,
        };
        let moments = native::Moments {
            causes: &[],
            plays: &none,
        };
        let mut joined = native::join(made, &moments, &controls);
        // The planner counts the steps it is given, from 1.
        let of = |step: u32| {
            let at = (step as usize).saturating_sub(1);
            steps.get(at).copied().unwrap_or(steps[0])
        };
        for (step, ..) in &mut joined.planned.splits {
            *step = of(*step);
        }
        let slides = joined.slides.into_iter().map(|(mut slide, shown)| {
            fill(&mut slide);
            let next = steps.get(*shown.end() as usize);
            let clicks = videos::Steps {
                clicks: shown.clone().map(of).collect(),
                last: next.map_or(end, |next| next - 1),
            };
            let clicks = videos::add_clicks(videos, &mut slide, clicks, log);
            videos::apply(videos, &mut slide, &clicks, log);
            (slide, of(*shown.start()))
        });
        (slides.collect(), looks, joined.planned)
    }

    /// How the text of a slot is aligned, where all of it is alike, which its
    /// placeholder on a layout of the deck's own then says: a new slide's
    /// text stands alike, and this one's when the slide is reset. A display
    /// formula says so itself.
    fn aligned(&self, slot: &Slot, full: &Walked) -> Option<Align> {
        let What::Text { texts, .. } = &slot.what else {
            return None;
        };
        if self.of.template.is_some() || slot.kind.is_none() {
            return None;
        }
        let own = texts.iter().filter_map(|at| full.texts.get(*at));
        let mut own = own.map(|(p, _)| p).filter(|p| !displays(p));
        let first = own.next()?.align?;
        own.all(|p| p.align == Some(first)).then_some(first)
    }

    /// A step's slide, as the planner takes it.
    fn made(
        &self,
        cx: &Cx<'a>,
        (page, layout): (&Page, usize),
        full: &Walked,
        (step, walk): (u32, &Walked),
    ) -> native::Made {
        let source = self.source;
        let mut slide = DeckSlide::new(layout);
        slide.master = source.master;
        slide.background = source.slide.background.map(rgb_color);
        slide.title = walk.title.clone();
        if let Some(title) = &mut slide.title {
            // Where its layout puts it.
            title.anchor = None;
        }
        slide.title_frame = full.title_frame;
        let template_areas = self.of.template_areas(source);
        let template_body = (self.of.on(source))
            .and_then(|_| self.of.declared.get(layout)?.frame(&PlaceholderKind::Body));
        let mut owners = Vec::new();
        let mut areas = Vec::new();
        let mut placed = native::Placed::default();
        for (n, slot) in page.slots.iter().enumerate() {
            match &slot.what {
                What::Text {
                    texts,
                    shrink,
                    columns,
                } => {
                    let mut body = TextBody {
                        columns: *columns,
                        ..TextBody::default()
                    };
                    let mut own = Vec::new();
                    for &at in texts {
                        let Some((paragraph, owner)) = walk.texts.get(at) else {
                            continue;
                        };
                        body.paragraphs.push(paragraph.clone());
                        own.push(*owner);
                    }
                    if let Some(first) = body.paragraphs.first_mut() {
                        first.own_space = None;
                    }
                    let mut body = math_tabs(body, slot.frame);
                    if let Some(shrunk) = shrink {
                        let percent = percent_of(&body);
                        shrink_text(&mut body, *shrunk, percent);
                    }
                    if self.of.template.is_none() {
                        let aligned = self.aligned(slot, full);
                        for paragraph in &mut body.paragraphs {
                            of_master(paragraph);
                            as_display(paragraph);
                            as_master(paragraph, &self.master().body);
                            // As this step has it, which may not be as all do.
                            let own = paragraph.align.or(aligned.and(Some(Align::Start)));
                            paragraph.align = own.filter(|_| own != aligned);
                        }
                    }
                    if slot.kind == Some(PlaceholderKind::Body) && slide.body.is_none() {
                        slide.body = Some(body);
                        // Moved only where it shares its place.
                        slide.body_frame = (self.of.template)
                            .filter(|_| template_body != Some(slot.frame))
                            .map(|_| slot.frame);
                        owners = own;
                    } else {
                        let name = match &slot.kind {
                            Some(PlaceholderKind::Other(name)) => name.clone(),
                            _ => "Text".to_owned(),
                        };
                        let place = match template_areas.get(&name) {
                            Some((place, own)) => Some((place.clone(), *own == slot.frame)),
                            None => self.layouts.area(layout, &name, slot.frame),
                        };
                        slide.areas.push(AreaText {
                            name,
                            moved: !place.as_ref().is_some_and(|(_, own)| *own),
                            placeholder: place.map(|(place, _)| place),
                            frame: slot.frame,
                            body,
                        });
                        areas.push((n, own));
                    }
                }
                What::Object(key, _) => {
                    let Some(object) = walk.objects.get(key) else {
                        continue;
                    };
                    let sized = full.objects.get(key).unwrap_or(object);
                    let frame = arrange::object_frame(sized, slot);
                    if let Object::Together(shapes, _) = object {
                        for (at, shape) in arrange::together(shapes, sized, frame) {
                            slide.shapes.push(shape);
                            placed.shapes.push(Some(at));
                        }
                        continue;
                    }
                    slide
                        .shapes
                        .push(arrange::shape(object, sized, frame, slot.level));
                    placed.shapes.push(Some(key.0));
                }
            }
        }
        let alerted = match &cx.slide.step {
            Some(_) => source.slide.state(step).alerted,
            None => Default::default(),
        };
        native::Made {
            slide,
            title: walk.title_at,
            pictures: Vec::new(),
            owners,
            areas,
            placed,
            alerted,
            step,
        }
    }
}

/// Gives a paragraph of a placeholder the level of the deck's own master
/// that it stands at ([`folio_ooxml::deck::Deck::editable`]): plain text the
/// first, which needs nothing said, and a list's the ones after it.
fn of_master(paragraph: &mut Paragraph) {
    let listed = paragraph.level > 0 || paragraph.level_hang.is_some();
    match paragraph.bullet {
        Bullet::None if !listed => {
            if paragraph.hang.is_none() && paragraph.inset.0 <= 0 {
                paragraph.bullet = Bullet::Inherit;
            }
        }
        _ => paragraph.level = (paragraph.level + 1).min(8),
    }
}

/// Leaves the size and colour of a paragraph's formulas, and of their
/// numbers, to the master where they are its text's, so that a change there
/// reaches them too. A formula in the line that is set larger than its text
/// says its size.
fn as_master(paragraph: &mut Paragraph, text: &TextStyle) {
    let runs = paragraph.runs.iter_mut().map(|run| (&mut run.style, true));
    let math = (paragraph.math.iter_mut()).map(|m| (&mut m.style, m.math.enlarge.is_none()));
    for (style, sized) in runs.chain(math) {
        style.size = style.size.filter(|own| !sized || Some(*own) != text.size);
        style.color = style.color.filter(|own| Some(*own) != text.color);
    }
}

/// Whether a paragraph is a centred line that holds one formula and nothing
/// else.
fn displays(paragraph: &Paragraph) -> bool {
    paragraph.math.len() == 1
        && paragraph.align == Some(Align::Center)
        && paragraph.runs.iter().all(|run| run.text.trim().is_empty())
}

/// Makes a centred line that holds one formula and nothing else a display
/// formula, as PowerPoint makes it for whoever types one there.
fn as_display(paragraph: &mut Paragraph) {
    if displays(paragraph)
        && let [math] = &mut paragraph.math[..]
    {
        paragraph.runs.clear();
        math.at = 0;
        math.math.display = true;
        math.math.enlarge = None;
        math.math.paragraph = true;
    }
}

impl Walked {
    /// The key of the next shape of an element.
    fn key(&self, at: Location) -> Key {
        let taken = |n: &usize| self.objects.contains_key(&(at, *n));
        (at, (0..).find(|n| !taken(n)).unwrap_or(0))
    }
}

impl<'a> Cx<'a> {
    /// The items of a region of a slide that holds `blocks`, and the columns
    /// its text is in.
    fn plain_region(
        &mut self,
        blocks: &[Location],
        title: Option<Location>,
        style: (&TextStyle, &ThemeFonts),
    ) -> (Vec<Item>, Option<folio_ooxml::deck::TextColumns>) {
        let (mut body, mut free) = (TextBody::default(), Vec::new());
        self.plain_state().gap = 0;
        let owners = self.text(blocks, title, style, &mut body, &mut free);
        self.gathered.away.clear();
        let columns = body.columns.take();
        (self.plain_items(body, owners, free), columns)
    }

    /// Whether what is written now takes the forms of an easy-to-edit slide,
    /// not in a grid's cells, which stand where layout has them.
    pub(super) fn is_plain(&self) -> bool {
        self.plain.as_ref().is_some_and(|state| !state.placed)
    }

    /// The colour that text takes for a fill that is left out, taken away
    /// where it stands on a fill `of_its_own`, until
    /// [`Self::plain_ink_back`].
    pub(super) fn plain_ink(&mut self, of_its_own: bool) -> Option<Color> {
        (self.plain.as_mut().filter(|_| of_its_own)).and_then(|state| state.ink.take())
    }

    pub(super) fn plain_ink_back(&mut self, ink: Option<Color>) {
        if let Some(state) = self.plain.as_mut().filter(|_| ink.is_some()) {
            state.ink = ink;
        }
    }

    fn plain_state(&mut self) -> &mut State {
        self.plain.get_or_insert_default()
    }

    /// The items a walk gave: its paragraphs and what stands between them.
    fn plain_items(&mut self, body: TextBody, owners: Vec<Location>, free: Vec<Free>) -> Vec<Item> {
        let state = self.plain_state();
        let marks = std::mem::take(&mut state.marks);
        let captions = std::mem::take(&mut state.captions);
        let mut out = Vec::new();
        let mut marks = marks.into_iter().peekable();
        for (n, (paragraph, owner)) in body.paragraphs.into_iter().zip(owners).enumerate() {
            while let Some((_, item)) = marks.next_if(|(at, _)| *at <= n) {
                out.push(item);
            }
            let caption = captions.get(n).copied().unwrap_or_default();
            out.push(Item::Text(Box::new(paragraph), owner, caption));
        }
        out.extend(marks.map(|(_, item)| item));
        out.extend((free.into_iter()).map(|free| Item::Free(free, Align::Start)));
        out
    }

    /// The items that `write` writes, a region of their own in the text
    /// around them.
    fn plain_flow(
        &mut self,
        write: impl FnOnce(&mut Self, &mut TextBody, &mut Vec<Free>),
    ) -> Vec<Item> {
        let state = self.plain_state();
        let marks = std::mem::take(&mut state.marks);
        let captions = std::mem::take(&mut state.captions);
        let gap = std::mem::take(&mut state.gap);
        let owners = self.gathered.owners.replace(Vec::new());
        let columns = std::mem::take(&mut self.gathered.owner_columns);
        let around = self.walk.columns.take();
        let pending = self.walk.pending.take();
        let in_cell = std::mem::take(&mut self.walk.in_cell);
        let (mut body, mut free) = (TextBody::default(), Vec::new());
        write(self, &mut body, &mut free);
        self.walk.in_cell = in_cell;
        self.walk.pending = pending;
        self.walk.columns = around;
        self.gathered.owner_columns = columns;
        let own = std::mem::replace(&mut self.gathered.owners, owners).unwrap_or_default();
        let out = self.plain_items(body, own, free);
        let state = self.plain_state();
        (state.marks, state.captions, state.gap) = (marks, captions, gap);
        out
    }

    /// Notes the space a block asks for above it.
    pub(super) fn plain_enters(&mut self, block: &TextBlock) {
        if self.is_plain() {
            let space = emu(self.box_of(block).space_before);
            let state = self.plain_state();
            state.gap = state.gap.max(space);
        }
    }

    /// Notes the space a block asks for below it, and where the pictures and
    /// tables it wrote stand in the text.
    pub(super) fn plain_leaves(
        &mut self,
        block: &TextBlock,
        body: &TextBody,
        free: &mut Vec<Free>,
    ) {
        if !self.is_plain() {
            return;
        }
        let space = emu(self.box_of(block).space_after);
        let align = match block.style.value(self.props, self.props.builtin("align")) {
            Some(Value::Keyword(k)) if k.as_str() == "center" => Align::Center,
            Some(Value::Keyword(k)) if matches!(k.as_str(), "end" | "right") => Align::End,
            _ => Align::Start,
        };
        let on_slide = self.gathered.owners.is_some();
        let at = body.paragraphs.len();
        let state = self.plain_state();
        state.gap = state.gap.max(space);
        if on_slide {
            let free = free.drain(..).map(|free| (at, Item::Free(free, align)));
            state.marks.extend(free);
        }
    }

    /// The line spacing of a block's text, where it is not single.
    fn plain_percent(&self, block: &TextBlock) -> Option<u32> {
        let size = match (block.style).value(self.props, self.props.builtin("font-size")) {
            Some(Value::Length(size)) => size.to_pt(),
            _ => 0.0,
        };
        let pitch = pitch_of(self.doc.faces, self.props, block) as f64 / EMU_PER_PT;
        in_steps(percent_for(pitch, size.max(1.0) * 1.2))
    }

    /// Gives a paragraph the space and line spacing its blocks declare;
    /// `first` says that nothing is above it.
    pub(super) fn plain_paragraph(&mut self, mut paragraph: Paragraph, first: bool) -> Paragraph {
        if self.plain.is_none() {
            return paragraph;
        }
        if let Some(block) = self.walk.enclosing_blocks.last() {
            paragraph.line_percent = self.plain_percent(block);
        }
        let is_caption = |b: &TextBlock| b.part.as_ref().is_some_and(|p| p.as_str() == "caption");
        let blocks = &self.walk.enclosing_blocks;
        let caption = match blocks.iter().rposition(|b| is_caption(b)) {
            None => Captions::Nothing,
            Some(at) => {
                let figure = at.checked_sub(1).and_then(|n| blocks[n].children.first());
                match figure {
                    Some(TextFlow::Block(first)) if is_caption(first) => Captions::Above,
                    _ => Captions::Below,
                }
            }
        };
        let on_slide = self.gathered.owners.is_some();
        let state = self.plain_state();
        // In a grid's cell layout says how far apart they are.
        if !state.placed {
            let gap = std::mem::take(&mut state.gap);
            let space = (space_points(gap, state.scale) + 5) / 10 * 10;
            paragraph.own_space = (!first).then_some(space);
            if on_slide {
                state.captions.push(caption);
            }
        }
        // Light text on a dark fill that is not drawn takes its colour.
        if let Some(ink) = state.ink {
            let runs = paragraph.runs.iter_mut().map(|r| &mut r.style.color);
            let maths = paragraph.math.iter_mut().map(|m| &mut m.style.color);
            for color in runs.chain(maths).filter(|c| c.is_none_or(|c| !dark(c))) {
                *color = Some(ink);
            }
        }
        paragraph
    }

    /// Writes a display formula as paragraphs of the text.
    pub(super) fn plain_math(
        &mut self,
        text: TextBody,
        math: &folio_core::text::TextMath,
        body: &mut TextBody,
    ) {
        let reading = math.formula.reading(&math.settings.number);
        self.piece(math.span, math.location, &reading);
        self.piece(Span::detached(), Location::DETACHED, "");
        for mut paragraph in text.paragraphs {
            if self.walk.hiding > 0 {
                paragraph.hidden = true;
                for run in &mut paragraph.runs {
                    run.style.hidden = true;
                }
                for math in &mut paragraph.math {
                    math.style.hidden = true;
                }
            }
            self.push(body, paragraph, math.location);
        }
    }

    /// Writes a margin note or a footnote at the slide's foot.
    pub(super) fn plain_note(&mut self, note: &'a TextBlock, base: &TextStyle, fonts: &ThemeFonts) {
        let open = block_id(note);
        let state = self.plain_state();
        state.open.push(open);
        let placed = std::mem::take(&mut state.placed);
        let grouped = self.grouping.owners.take();
        let items = self.plain_flow(|cx, body, free| {
            cx.block(note, base, fonts, 0, body, free, true);
        });
        self.grouping.owners = grouped;
        let state = self.plain_state();
        state.open.pop();
        state.placed = placed;
        state.foot.extend(items);
    }

    /// Whether a picture among words is an icon, no taller than its line,
    /// rather than one the words stand beside.
    pub(super) fn plain_small(&self, object: &folio_core::text::TextObject) -> bool {
        (self.walk.enclosing_blocks.last()).is_none_or(|block| self.is_icon(object, block))
    }

    fn is_icon(&self, object: &folio_core::text::TextObject, block: &TextBlock) -> bool {
        let size = block
            .style
            .value(self.props, self.props.builtin("font-size"));
        let size = match size {
            Some(Value::Length(size)) => size.to_pt(),
            _ => 0.0,
        };
        let Some(image) = &object.image else {
            return false;
        };
        let width = match &image.width {
            Value::Length(width) => *width,
            _ => {
                (self.doc.widths.get(&object.location).copied()).unwrap_or(image.loaded.size.width)
            }
        };
        let natural = image.loaded.size;
        let ratio = natural.height.to_pt() / natural.width.to_pt().max(1.0);
        width.to_pt() * ratio <= 1.6 * size
    }

    /// Reports a picture among words, which a line of PowerPoint's text
    /// cannot hold.
    pub(super) fn plain_leaves_picture(
        &mut self,
        object: &folio_core::text::TextObject,
        shown: Shown,
    ) {
        let place = (object.span, object.location);
        if object.spacer.is_none()
            && matches!(shown, Shown::Visible(_))
            && self.render.reported_boxes.insert(place)
        {
            let at = self.id(object.span, object.location);
            let entry = ("image", object.element.to_string(), at);
            self.render.unsupported.push(entry);
        }
    }

    /// Whether a grid holds what no cell of a PowerPoint table can: a
    /// picture, a drawing, or another grid.
    fn plain_apart(&self, block: &TextBlock) -> bool {
        block.children.iter().any(|child| match child {
            TextFlow::Paragraph(index) => {
                let paragraph = &self.collected.paragraphs[*index];
                let words = has_words(&paragraph.paragraph.text);
                (paragraph.objects.iter()).any(|o| {
                    let image = o.image.is_some() && !(words && self.is_icon(o, block));
                    image || o.drawing.is_some()
                })
            }
            TextFlow::Block(child) => {
                matches!(child.table, Some(TableRole::Grid { .. }))
                    || matches!(self.mapping(&child.location), Some(Mapping::Picture))
                    || self.doc.shaped.contains(&child.location)
                    || self.plain_apart(child)
            }
        })
    }

    /// Writes a block that an easy-to-edit slide has another way than one
    /// that matches the PDF; `false` for one written alike.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn plain_block(
        &mut self,
        block: &'a TextBlock,
        base: &TextStyle,
        fonts: &ThemeFonts,
        (depth, lists): (u8, bool),
        body: &mut TextBody,
        free: &mut Vec<Free>,
    ) -> bool {
        let own = block.part.is_none();
        if own && self.slide.skip.contains(&block.location) {
            return false;
        }
        let id = block_id(block);
        if self.plain_state().open.contains(&id) {
            return false;
        }
        let on_slide = self.gathered.owners.is_some();
        // In the margin: with the notes.
        if own && block.margin {
            self.plain_note(block, base, fonts);
            return true;
        }
        let placed = self.plain_state().placed;
        if !placed && let Some(TableRole::Grid { layout, .. }) = block.table {
            // `pptx-grid` says what it is written as.
            let asked = block
                .style
                .value(self.props, self.props.builtin("pptx-grid"));
            let asked = match asked {
                // No cell of a table holds a picture.
                Some(Value::Keyword(k)) if k.as_str() == "table" => !self.plain_apart(block),
                Some(Value::Keyword(k)) => k.as_str() != "auto",
                _ => false,
            };
            if !asked && on_slide && block.part.is_some() {
                let (cells, .., rows) = self.grid_cells(block);
                let boxed = self.plain_state().boxed > 0;
                if boxed || rows == 1 && !self.plain_apart(block) {
                    // What a template sets side by side is a line of text.
                    self.plain_line(&cells, base, fonts, body);
                    return true;
                }
            }
            // One in a box stands below it, off its fill, but for a layout
            // grid of one column, which is text in it.
            let inside = layout && !asked && self.grid_cells(block).2 == 1;
            let outside = (self.plain_state().outside)
                .filter(|_| on_slide && !inside && self.walk.hiding == 0);
            let under = self.slide.under;
            let ink = self.plain_state().ink;
            if let Some(outside) = outside {
                let (fill, light) = (Color::Rgb(under), !dark(Color::Rgb(outside)));
                self.slide.under = outside;
                self.plain_state().ink = ink.or((light && dark(fill)).then_some(fill));
            }
            let written = if asked && on_slide && self.as_shapes(block).is_some() {
                self.plain_shapes(block, fonts, body);
                true
            } else if asked || !on_slide || !(layout || self.plain_apart(block)) {
                self.plain_table(block, fonts, free, asked)
            } else {
                self.plain_columns(block, base, fonts, (depth, lists), body, free);
                true
            };
            if outside.is_some() {
                self.slide.under = under;
                self.plain_state().ink = ink;
            }
            return written;
        }
        if !placed && matches!(block.table, Some(TableRole::Cell(_))) {
            // One of a layout grid with a box of its own is that box.
            let around = self.walk.enclosing_blocks.iter().nth_back(1);
            if on_slide
                && around
                    .is_some_and(|b| matches!(b.table, Some(TableRole::Grid { layout: true, .. })))
            {
                return self.plain_boxed(block, base, fonts, (depth, lists), body, free);
            }
            // Text on a fill of the cell's own keeps its colour.
            if self.plain_state().ink.is_none()
                || self.look_of(block, self.slide.under).fill.is_none()
            {
                return false;
            }
            let state = self.plain_state();
            let ink = state.ink.take();
            state.open.push(id);
            self.block_inner(
                block,
                Setting {
                    base,
                    fonts,
                    depth,
                    lists,
                },
                body,
                free,
            );
            let state = self.plain_state();
            state.open.pop();
            state.ink = ink;
            return true;
        }
        // An element a package draws stands still.
        if own && on_slide && self.doc.shaped.contains(&block.location) {
            if self.walk.hiding == 0 {
                let provenance = self.id(block.span, block.location);
                free.push(Free {
                    location: block.location,
                    kind: FreeKind::Laid {
                        alt: block.element.to_string(),
                        provenance,
                        math: None,
                    },
                });
            }
            return true;
        }
        if placed {
            // Text on a fill drawn in the cell keeps its colour.
            let filled = self.plain_state().ink.is_some()
                && (block.backdrop.is_some()
                    || self.look_of(block, self.slide.under).fill.is_some());
            if !filled {
                return false;
            }
            let state = self.plain_state();
            let ink = state.ink.take();
            state.open.push(id);
            self.block_inner(
                block,
                Setting {
                    base,
                    fonts,
                    depth,
                    lists,
                },
                body,
                free,
            );
            let state = self.plain_state();
            state.open.pop();
            state.ink = ink;
            return true;
        }
        if self.walk.hiding == 0 && own && block.backdrop.is_some() {
            self.leaves_out("backdrop", block);
        }
        self.plain_boxed(block, base, fonts, (depth, lists), body, free)
    }

    /// Writes a grid as shapes, where `pptx-grid` asks for them: each cell
    /// where layout has it, with what stands in it.
    fn plain_shapes(&mut self, block: &'a TextBlock, fonts: &ThemeFonts, body: &TextBody) {
        let (Some(TableRole::Grid { header_rows, .. }), 0) = (&block.table, self.walk.hiding)
        else {
            return;
        };
        self.plain_state().placed = true;
        // Its cells are no text of what it stands in.
        let around = (
            self.grouping.marks_in.take(),
            self.grouping.row_cells.take(),
        );
        let mut held = Vec::new();
        self.grid_shapes(block, *header_rows, None, fonts, &mut held);
        (self.grouping.marks_in, self.grouping.row_cells) = around;
        for free in &mut held {
            if let FreeKind::Table(table, _) = &mut free.kind {
                let block = self.blocks.get(&free.location).copied();
                table.ruled = block.is_some_and(|block| self.has_plain_lines(block));
                if table.header {
                    self.plain_header(table);
                }
            }
        }
        let state = self.plain_state();
        state.placed = false;
        let at = body.paragraphs.len();
        state.marks.push((at, Item::Grid(block.location, held)));
    }

    /// Writes a grid as a table.
    fn plain_table(
        &mut self,
        block: &'a TextBlock,
        fonts: &ThemeFonts,
        free: &mut Vec<Free>,
        asked: bool,
    ) -> bool {
        // As shapes, where asked, as any deck has it.
        if asked && self.as_shapes(block).is_some() {
            return false;
        }
        if self.walk.hiding == 0
            && let Some(TableRole::Grid { header_rows, .. }) = &block.table
        {
            let fills = self.lone_boxes(block);
            let (mut table, cells) = self.table(block, *header_rows, fonts);
            for cell in table.rows.iter_mut().flat_map(|(_, cells)| cells) {
                if let TableCell::Cell { body, .. } = cell {
                    under_items(body);
                }
            }
            table.ruled = self.has_plain_lines(block);
            if table.header {
                self.plain_header(&mut table);
            }
            for (at, (row, column), color) in fills {
                // A cell placed over another is not in the table.
                if !cells.places.iter().any(|place| place.at == at) {
                    continue;
                }
                let cell = table.rows.get_mut(row).and_then(|(_, r)| r.get_mut(column));
                if let Some(TableCell::Cell { fill, .. }) = cell {
                    *fill = Some(color);
                }
            }
            free.push(Free {
                location: block.location,
                kind: FreeKind::Table(table, cells),
            });
        }
        true
    }

    /// Whether a block holds another with a box, a template's among them.
    fn holds_box(&self, block: &TextBlock) -> bool {
        block.children.iter().any(|child| match child {
            TextFlow::Block(child) => {
                let look = self.look_of(child, self.slide.under);
                let [_, right, _, left] = look.borders;
                let drawn = look.fill.is_some() || right.is_some() || left.is_some();
                drawn || self.holds_box(child)
            }
            TextFlow::Paragraph(_) => false,
        })
    }

    /// Whether a table looks as Folio's base stylesheet has it: a thin line
    /// above and below it and below its header row, and no other line or fill
    /// (D-2228-4).
    fn has_plain_lines(&self, block: &TextBlock) -> bool {
        let own = self.look_of(block, self.slide.under);
        let line = |width: f64| {
            Some(Outline {
                color: Color::Rgb(Rgb(0, 0, 0)),
                width: emu(folio_component::Abs::pt(width)),
                dash: None,
            })
        };
        let header = block
            .style
            .value(self.props, self.props.builtin("header-rule"));
        let header = header.and_then(|v| folio_component::Stroke::from_border(v, None));
        let (cells, ..) = self.grid_cells(block);
        // The table style's line is below the first row alone.
        let headed = matches!(
            block.table,
            Some(TableRole::Grid {
                header_rows: 0 | 1,
                ..
            })
        );
        headed
            && own.fill.is_none()
            && own.borders == [line(0.8), None, line(0.8), None]
            && Look::outline(&header, self.slide.under) == line(0.4)
            && !(cells.iter()).any(|cell| self.look_of(cell, self.slide.under).draws())
    }

    /// The cells of a table that hold a filled box and nothing else, which
    /// take its fill where the step shows it, with their places (D-2201-1).
    fn lone_boxes(&mut self, block: &'a TextBlock) -> Vec<(Location, (usize, usize), Color)> {
        let (cells, places, ..) = self.grid_cells(block);
        let mut fills = Vec::new();
        for (cell, place) in cells.iter().zip(&places) {
            let [TextFlow::Block(held)] = cell.children.as_slice() else {
                continue;
            };
            let shown = |at| matches!(self.shown(at), Shown::Visible(_));
            if held.part.is_some()
                || held.table.is_some()
                || !shown(cell.location)
                || !shown(held.location)
            {
                continue;
            }
            let look = self.look_of(held, self.slide.under);
            let Some(fill) = look.fill else {
                continue;
            };
            self.grouping.inner_drawn.insert(block_id(held));
            if look.borders.iter().any(Option::is_some) {
                self.leaves_out("border", held);
            }
            fills.push((cell.location, (place.row, place.column), fill));
        }
        fills
    }

    /// Leaves the look of a table's header row to PowerPoint's table style,
    /// whose letters go with its fill, but for a colour other than the
    /// text's around it and bold letters. A style without a fill has black
    /// letters, so there any other colour stays.
    fn plain_header(&mut self, table: &mut Table) {
        // That of a fill left out is the text's around it too.
        let state = self.plain_state();
        let ruled = table.ruled;
        let usual = match ruled {
            true => [state.dark, None],
            false => [state.color, state.ink],
        };
        let plain = |style: &mut TextStyle| {
            style.color = style.color.filter(|color| !usual.contains(&Some(*color)));
            // The style's header is bold.
            style.bold = match ruled {
                true => Some(style.bold == Some(true)),
                false => style.bold.filter(|bold| *bold),
            };
        };
        let Some((_, cells)) = table.rows.first_mut() else {
            return;
        };
        for cell in cells {
            let TableCell::Cell { body, .. } = cell else {
                continue;
            };
            for paragraph in &mut body.paragraphs {
                paragraph.runs.iter_mut().for_each(|r| plain(&mut r.style));
                paragraph.math.iter_mut().for_each(|m| plain(&mut m.style));
            }
        }
    }

    /// Writes a grid that lays out its cells, or a table that holds
    /// pictures: each of its rows as columns side by side. A cell of a
    /// layout grid with a fill or a border at its sides is a box of its own
    /// (D-2201-1), and one of a single column is the text it holds.
    fn plain_columns(
        &mut self,
        block: &'a TextBlock,
        base: &TextStyle,
        fonts: &ThemeFonts,
        (depth, lists): (u8, bool),
        body: &mut TextBody,
        free: &mut Vec<Free>,
    ) {
        let layout = matches!(block.table, Some(TableRole::Grid { layout: true, .. }));
        let own = self.look_of(block, self.slide.under);
        if layout && self.walk.hiding == 0 {
            for (drawn, property) in [
                (own.fill.is_some(), "background"),
                (own.borders.iter().any(Option::is_some), "border"),
                (block.backdrop.is_some(), "backdrop"),
            ] {
                if drawn {
                    self.leaves_out(property, block);
                }
            }
        }
        // Text that is light on the fill left out takes its colour.
        let under = Color::Rgb(self.slide.under);
        let ink = self.plain_state().ink;
        if !dark(under)
            && let Some(fill) = own.fill.filter(|fill| dark(*fill))
        {
            self.plain_state().ink = Some(fill);
        }
        let (cells, places, count, rows) = self.grid_cells(block);
        if layout && count == 1 {
            // Nothing stands beside anything: text around it goes on.
            let mut own: Vec<_> = cells.iter().zip(&places).collect();
            own.sort_by_key(|(_, place)| place.row);
            for (cell, _) in own {
                self.block(cell, base, fonts, depth, body, free, lists);
            }
            self.plain_state().ink = ink;
            return;
        }
        // A cell of each column alone, which says how wide it is.
        let alone: Vec<Option<Location>> = (0..count)
            .map(|column| {
                let mut own = cells.iter().zip(&places);
                own.find(|(_, p)| p.column == column && p.colspan == 1)
                    .map(|(cell, _)| cell.location)
            })
            .collect();
        for row in 0..rows {
            let mut columns = Vec::new();
            let mut column = 0;
            while column < count {
                // The cell that starts here, and any placed over it.
                let mut here = Vec::new();
                let mut end = column + 1;
                let mut at = column;
                while at < end {
                    let own = cells.iter().zip(&places);
                    for (cell, place) in own.filter(|(_, p)| p.row == row && p.column == at) {
                        end = end.max(at + place.colspan).min(count);
                        here.push(*cell);
                    }
                    if here.is_empty() {
                        break;
                    }
                    at += 1;
                }
                let Some(first) = here.first() else {
                    // Nothing, or a cell from a row above.
                    if let Some(own) = alone[column] {
                        columns.push((vec![own], Vec::new()));
                    }
                    column += 1;
                    continue;
                };
                let mut items = Vec::new();
                for cell in &here {
                    items.extend(self.plain_flow(|cx, body, free| {
                        cx.block(cell, base, fonts, 0, body, free, true);
                    }));
                }
                let own: Option<Vec<Location>> = alone[column..end].iter().copied().collect();
                columns.push((own.unwrap_or_else(|| vec![first.location]), items));
                column = end;
            }
            if columns.iter().any(|(_, items)| !items.is_empty()) {
                let at = body.paragraphs.len();
                self.plain_state().marks.push((at, Item::Row(columns)));
            }
        }
        self.plain_state().ink = ink;
    }

    /// Writes the cells of a template's grid as a line of text, or where
    /// one holds more than a line, one below another.
    fn plain_line(
        &mut self,
        cells: &[&'a TextBlock],
        base: &TextStyle,
        fonts: &ThemeFonts,
        body: &TextBody,
    ) {
        let mut out: Vec<Item> = Vec::new();
        let mut joins = true;
        for cell in cells {
            let items = self.plain_flow(|cx, body, free| {
                cx.block(cell, base, fonts, 0, body, free, true);
            });
            joins &= match items.as_slice() {
                [] => true,
                [Item::Text(paragraph, ..)] => paragraph.bullet == Bullet::None,
                _ => false,
            };
            out.extend(items);
        }
        if joins && out.len() > 1 {
            let provenance = self.id(Span::detached(), Location::DETACHED);
            let mut own = out.into_iter();
            let mut line = own.next();
            for item in own {
                if let (Some(Item::Text(line, ..)), Item::Text(next, ..)) = (&mut line, item) {
                    join(line, *next, provenance);
                }
            }
            out = line.into_iter().collect();
        }
        let at = body.paragraphs.len();
        let state = self.plain_state();
        let gap = std::mem::take(&mut state.gap);
        if let Some(Item::Text(first, ..)) = out.first_mut()
            && at > 0
        {
            first.own_space = Some((space_points(gap, state.scale) + 5) / 10 * 10);
        }
        state.marks.extend(out.into_iter().map(|item| (at, item)));
    }

    /// Writes a block with a box of its own, or that its template draws: one
    /// shape with the text, and below it what a shape cannot hold.
    fn plain_boxed(
        &mut self,
        block: &'a TextBlock,
        base: &TextStyle,
        fonts: &ThemeFonts,
        (depth, lists): (u8, bool),
        body: &mut TextBody,
        free: &mut Vec<Free>,
    ) -> bool {
        if self.box_of(block).is_slide() || block.run_in.is_some() {
            return false;
        }
        let own = block.part.is_none();
        let mut look = self.look_of(block, self.slide.under);
        // One whose template draws the box: around what it holds.
        if own
            && !look.draws()
            && self.grouped_as(block).is_some()
            && let Some(part) = self.part_box(block)
            // A header's fill is behind the header alone.
            && !(part.part.as_ref())
                .is_some_and(|p| p.as_str() == folio_core::style::HEADER_PART)
        {
            look = self.look_of(part, self.slide.under);
        }
        // A line above or below text without a fill makes no box of it: it
        // stays in its placeholder, and the line is left out (D-2228-3).
        let [_, right, _, left] = look.borders;
        let sides = right.is_some() || left.is_some();
        // Nor does one beside text that holds a box, which would be lost.
        let shows = look.fill.is_some()
            || look.outline_all_round().is_some()
            || sides && !self.holds_box(block);
        let boxed = self.plain_state().boxed;
        if !own || !shows || boxed > 0 || self.gathered.owners.is_none() {
            // Its fill is left out: text that was light on it takes it.
            let under = Color::Rgb(self.slide.under);
            let dark = look.fill.filter(|fill| dark(*fill) && *fill != under);
            if dark.is_none() || (own && shows && self.gathered.owners.is_none()) {
                return false;
            }
            let id = block_id(block);
            let state = self.plain_state();
            let ink = state.ink;
            if !self::dark(under) {
                state.ink = dark;
            }
            state.open.push(id);
            self.box_left_out(block);
            self.block_inner(
                block,
                Setting {
                    base,
                    fonts,
                    depth,
                    lists,
                },
                body,
                free,
            );
            let state = self.plain_state();
            state.open.pop();
            state.ink = ink;
            return true;
        }
        let filled = match look.fill {
            Some(Color::Rgb(rgb)) => rgb,
            _ => self.slide.under,
        };
        let under = std::mem::replace(&mut self.slide.under, filled);
        let id = block_id(block);
        let state = self.plain_state();
        state.open.push(id);
        state.boxed += 1;
        let outside = state.outside;
        state.outside.get_or_insert(under);
        let ink = state.ink.take();
        let drawn = std::mem::replace(&mut self.grouping.inner_drawn, HashSet::from([id]));
        let plain = TextStyle::default();
        let items = self.plain_flow(|cx, body, free| {
            let set = Setting {
                base: &plain,
                fonts,
                depth: 0,
                lists: true,
            };
            cx.block_inner(block, set, body, free);
            cx.plain_leaves(block, body, free);
        });
        self.grouping.inner_drawn = drawn;
        self.slide.under = under;
        let state = self.plain_state();
        state.open.pop();
        state.boxed -= 1;
        state.outside = outside;
        state.ink = ink;
        let mut text = TextBody::default();
        let mut others = Vec::new();
        for item in items {
            match item {
                Item::Text(paragraph, ..) => text.paragraphs.push(*paragraph),
                item => others.push(item),
            }
        }
        let hidden = self.walk.hiding > 0;
        let at = body.paragraphs.len();
        if text.is_empty() {
            // Nothing for a shape to hold: its content without the box.
            self.grouping.inner_drawn.remove(&id);
            self.box_left_out(block);
        } else if !hidden {
            if let Some(first) = text.paragraphs.first_mut() {
                first.own_space = None;
            }
            under_items(&mut text);
            let fonts = self.render.exporter.fonts;
            let font = crate::office_shapes::text_font(self.props, &block.style, fonts);
            let font = font.filter(|font| font.office_spacing() > 0.0);
            let below = font.map_or(1.0 - EXACT_DROP, |font| {
                font.office_descent() / font.office_spacing()
            });
            let callout = Callout {
                at: block.location,
                name: callout_name(block),
                look,
                body: text,
                below,
                level: block.table.is_some(),
            };
            let item = Item::Callout(Box::new(callout));
            self.plain_state().marks.push((at, item));
        }
        let state = self.plain_state();
        state
            .marks
            .extend(others.into_iter().map(|item| (at, item)));
        true
    }
}

/// Sets the later paragraphs of list items in a text box or a table's cell
/// under the text of their items, which no master's level does there.
fn under_items(body: &mut TextBody) {
    // Where the text of the last item of each level starts.
    let mut starts: HashMap<u8, i64> = HashMap::new();
    for paragraph in &mut body.paragraphs {
        let level = paragraph.level.min(8);
        match (paragraph.bullet, paragraph.hang) {
            (Bullet::None, Some((start, _))) => {
                starts.insert(level, start);
            }
            (Bullet::None, None) if paragraph.level_hang.is_some() => {
                let start = starts.get(&level).copied();
                paragraph.hang = Some((start.unwrap_or_else(|| list_indent(level)), 0));
            }
            (Bullet::None, None) => {}
            _ => {
                starts.insert(level, list_indent(level));
            }
        }
    }
}

/// How far in the text of a list's `level` starts in a text box or a table's
/// cell.
fn list_indent(level: u8) -> i64 {
    i64::from(level) * 457_200 + 342_900
}

/// A line spacing to 5%, as PowerPoint's own styles have it, where it is not
/// single.
fn in_steps(percent: u32) -> Option<u32> {
    let percent = (percent + 2_500) / 5_000 * 5_000;
    (percent != SINGLE).then_some(percent.max(5_000))
}

/// Adds a paragraph to the end of another's line, after a space.
fn join(line: &mut Paragraph, next: Paragraph, provenance: ProvenanceId) {
    if line.runs.is_empty() && line.math.is_empty() {
        *line = next;
        return;
    }
    if next.runs.is_empty() && next.math.is_empty() {
        return;
    }
    line.runs.push(DeckRun {
        text: " ".into(),
        style: TextStyle {
            hidden: line.hidden && next.hidden,
            ..TextStyle::default()
        },
        provenance,
    });
    line.hidden &= next.hidden;
    let before = line.runs.len();
    line.runs.extend(next.runs);
    line.math.extend(next.math.into_iter().map(|mut math| {
        math.at += before;
        math
    }));
}

/// Where the placeholder of what is in a slot stands on a layout of the
/// deck's own: a picture's as large as the picture, as PowerPoint centres a
/// smaller one in its placeholder when the slide is reset, but one that
/// fills a place of its layout, where it stands so already.
fn placeholder_frame(slot: &Slot, full: &Walked) -> Frame {
    match &slot.what {
        What::Object(key, Sort::Picture) if !slot.fills => {
            (full.objects.get(key)).map_or(slot.frame, |object| arrange::object_frame(object, slot))
        }
        _ => slot.frame,
    }
}

/// The outline of the picture in a slot, where its corners are rounded, at
/// the size of its placeholder: pictures of all sizes that fill a place of
/// their layout share one.
fn placeholder_shape(slot: &Slot, full: &Walked) -> Option<PictureShape> {
    let What::Object(key, Sort::Picture) = &slot.what else {
        return None;
    };
    let Object::Shape(Shape::Picture { picture, .. }, _) = full.objects.get(key)? else {
        return None;
    };
    let frame = placeholder_frame(slot, full);
    (picture.clip.as_ref()?).shape_at(frame.width, frame.height)
}

/// What a box is called in PowerPoint's selection pane.
fn callout_name(block: &TextBlock) -> String {
    let name = block.element.name.as_str();
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "Box".to_owned(),
    }
}

/// Whether light text is read on a colour better than dark.
fn dark(color: Color) -> bool {
    match color {
        Color::Rgb(Rgb(r, g, b)) => {
            u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114 < 128_000
        }
        Color::Scheme(_) => false,
    }
}
