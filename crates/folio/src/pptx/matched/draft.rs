//! The slides of a PDF-matching deck as drafts: each step's text, title,
//! pictures and free content, before any of it is placed where Folio's layout
//! has it.

use std::collections::{HashMap, HashSet};

use ecow::{EcoString, eco_format};
use folio_component::Location;
use folio_core::diag::{self, Diagnostic};
use folio_core::pipeline::slides::{PlacedArea, Slide, SlideAreas, SlideLayout};
use folio_core::pipeline::steps::SlideSteps;
use folio_core::style::ComputedStyle;
use folio_core::text::{TextBlock, TextFlow};
use folio_ooxml::deck::{
    Anchor, AreaText, Color, DeckRun, DeckSlide, Frame, Layout, PlaceholderKind, TextBody,
    TextStyle,
};
use folio_ooxml::theme::{ColorSlot, Rgb};
use folio_syntax::Span;

use super::super::cx::Cx;
use super::super::extents::margin_blocks;
use super::super::figures::{Caption, holds_text, holds_words, paragraphs_of};
use super::super::fit::Fitting;
use super::super::looks::Look;
use super::super::notes::{self, StagedNotes};
use super::super::place::{Free, FreeKind};
use super::super::placeholders::{
    area_frame, area_places, default_body, default_frame, stand_in, title_part,
};
use super::super::seat::{TEXT_SLACK, anchor};
use super::super::setup::Setup;
use super::super::steps::{Shown, StepView};
use super::super::styles::{rgb_color, run_style};
use super::super::{grid, ruled};
use crate::pptx_template::Matcher;

/// A slide being made: its parts before free content is placed and its
/// body fitted to its placeholder.
pub(in super::super) struct Draft {
    pub out: DeckSlide,
    /// The element that is its title, or whose part is.
    pub title: Option<Location>,
    /// The block each paragraph of the title is the content of.
    pub title_owners: Vec<Location>,
    /// The elements in its picture placeholders.
    pub pictured: Vec<Location>,
    /// The captions that stand under them.
    pub captions: Vec<Caption>,
    pub free: Vec<Free>,
    pub body_frame: Frame,
    /// The frame of its layout's title placeholder, or of the text box
    /// that stands for it.
    pub title_frame: Frame,
    /// On a slide set by areas, the frame of the title's area where it is
    /// not `title`, and the title where its area holds more than it.
    pub title_in: Option<(Option<Frame>, Option<Location>)>,
    /// The title where an element is one, not a part of a template, whose
    /// box is its element's.
    pub own_title: Option<Location>,
    /// The block each body paragraph is the content of.
    pub owners: Vec<Location>,
    /// The pictures, tables and formulas that leave the body.
    pub elsewhere: Vec<Location>,
    /// Those of [`Self::free`] that leave the body, not another area.
    pub laid: Vec<Location>,
    /// Whether shapes stand on the body's lines (SPEC §7.2).
    pub lined: bool,
    /// The texts of the slide's other areas, as [`DeckSlide::areas`].
    pub areas: Vec<Part>,
    pub fitting: Fitting,
    pub span: Span,
    /// The index of the source slide, whose steps are fitted together.
    pub group: usize,
    /// The step of the slide it is, where the slide has several; else 0.
    pub step: u32,
    /// The colour of its body text that sets none, where Folio knows it.
    pub text: Option<Color>,
}

impl Draft {
    /// The font size of its title, in hundredths of a point, where that is not
    /// layout's: the part of an element that a template makes the title takes
    /// that of its slide's master, of which `sizes` has each one's.
    pub(in super::super) fn title_size(&self, sizes: &[Option<u32>]) -> Option<u32> {
        match self.own_title {
            Some(_) => None,
            None => sizes.get(self.out.master).copied().flatten(),
        }
    }

    /// The blocks of all its text's paragraphs, the body's first.
    pub(super) fn blocks(&self) -> impl Iterator<Item = &Location> {
        self.owners
            .iter()
            .chain(self.areas.iter().flat_map(|part| &part.owners))
    }

    /// What layout measures of it: its text's blocks and what leaves them.
    pub(in super::super) fn measured(&self) -> impl Iterator<Item = Location> {
        self.blocks()
            .chain(&self.elsewhere)
            .chain(self.areas.iter().flat_map(|part| &part.elsewhere))
            .copied()
            .chain(self.title)
            .chain(self.title_owners.iter().copied())
            .chain(self.own_title)
            .chain(self.free.iter().flat_map(Free::measured))
    }

    /// Its text's parts: the body, `None`, and each area, with the block of
    /// each paragraph and whether layout places anything beside the text.
    pub(super) fn parts(&self) -> impl Iterator<Item = (Option<usize>, &[Location], bool)> {
        std::iter::once((None, &self.owners[..], !self.laid.is_empty() || self.lined)).chain(
            self.areas.iter().map(|part| {
                (
                    Some(part.area),
                    &part.owners[..],
                    !part.laid.is_empty() || part.lined,
                )
            }),
        )
    }

    /// The blocks that hold the text of its grouped elements.
    pub(super) fn grouped_owners(&self) -> impl Iterator<Item = Location> + '_ {
        self.free.iter().flat_map(|f| match &f.kind {
            FreeKind::Group(grouped) => grouped.owners().collect(),
            _ => Vec::new(),
        })
    }

    /// The blocks that hold the text of its grids' cells.
    pub(super) fn cell_owners(&self) -> impl Iterator<Item = Location> + '_ {
        self.free.iter().flat_map(|f| match &f.kind {
            FreeKind::Cells(cells) => cells.owners().collect(),
            FreeKind::Table(_, cells) => {
                let owners = cells.places.iter().flat_map(|c| &c.owners);
                owners.copied().collect()
            }
            _ => Vec::new(),
        })
    }
}

/// The text of an area of a slide other than its body (SPEC §11.3,
/// D-1640-1), as a step makes it.
pub(in super::super) struct Part {
    /// The area, as an index in the slide's areas.
    pub area: usize,
    /// The block each of its paragraphs is the content of.
    pub owners: Vec<Location>,
    /// The pictures, tables and formulas that leave it.
    pub elsewhere: Vec<Location>,
    /// Those of them layout places, not in a placeholder.
    pub laid: Vec<Location>,
    /// Whether shapes stand on its lines (SPEC §7.2).
    pub lined: bool,
}

/// The slides of a deck as drafts, a slide per step, and what their walk
/// notes for placing them.
pub(super) struct Drafts {
    pub slides: Vec<Draft>,
    /// The slides a step of which changes a drawing on them (#1269), or moves
    /// what stands on it another way.
    pub changed: HashSet<usize>,
    /// The figures that picture placeholders hold whole, with their pictures.
    pub vacated: HashSet<Location>,
    /// The speaker notes of each slide drafted, by its index, with those of
    /// the slides of notes alone beside it.
    pub notes: HashMap<usize, StagedNotes>,
}

/// Drafts the slides that `wanted_slide` names by their index.
pub(super) fn drafts<'a>(
    cx: &mut Cx<'a>,
    setup: &Setup<'a>,
    wanted_slide: &dyn Fn(usize) -> bool,
) -> Drafts {
    // The blocks in the margin, with all they hold.
    let mut in_margin = HashSet::new();
    margin_blocks(&cx.collected.root, false, &mut in_margin);
    let mut drafter = Drafter {
        matcher: (setup.template.as_ref())
            .map(|_| Matcher::new(&setup.layouts, &setup.sheet.layouts)),
        in_margin,
        under: cx.slide.under,
        warned: HashSet::new(),
        made: Drafts {
            slides: Vec::with_capacity(setup.slides.slides.len()),
            changed: HashSet::new(),
            vacated: HashSet::new(),
            notes: HashMap::new(),
        },
        cx,
        setup,
    };
    // The speaker notes of slides that are no slides, waiting for one.
    let mut carried = StagedNotes::new();
    // The last slide that is one.
    let mut last_slide = None;
    // The last slide that held nothing but notes, for a slide of their own
    // where no slide takes them.
    let mut notes_from: Option<(usize, &Slide)> = None;
    // Whether the last slide is not wanted.
    let mut left_out = false;
    for (index, slide) in setup.slides.slides.iter().enumerate() {
        // A slide that holds nothing, such as an empty `#slide` or one of
        // speaker notes alone, is no slide, as it is no page of the PDF
        // slides.
        if slide.is_empty() {
            // Its speaker notes go with the next slide that is one.
            if !slide.notes.is_empty() {
                notes_from = Some((index, slide));
            }
            carried.extend(slide.notes.iter().map(|note| (*note, None)));
            continue;
        }
        let mut notes = std::mem::take(&mut carried);
        // The notes it would take are left out with it.
        left_out = !wanted_slide(index);
        if !left_out {
            notes.extend(notes::staged(slide));
            last_slide = Some(index);
            drafter.made.notes.insert(index, notes);
            drafter.slide(index, slide);
        }
    }
    // Notes after the last slide go with it: with each slide its steps split
    // into.
    if !left_out {
        drafter.last_notes(carried, notes_from, last_slide);
    }
    drafter.made
}

/// Drafts slides ([`drafts`]).
struct Drafter<'d, 'a> {
    cx: &'d mut Cx<'a>,
    setup: &'d Setup<'a>,
    /// On a template, what finds a slide's layout among its own.
    matcher: Option<Matcher<'d>>,
    in_margin: HashSet<Location>,
    /// The background of the deck's master, under what has none of its own.
    under: Rgb,
    /// The slide masters other than the deck's already warned of.
    warned: HashSet<EcoString>,
    made: Drafts,
}

/// A slide of the build, with what its steps share.
struct Source<'s> {
    index: usize,
    slide: &'s Slide,
    /// Its place among the deck's layouts, and that layout.
    layout: usize,
    deck_layout: Option<&'s Layout>,
    /// The stylesheets' own layout, and what stands in its areas where the
    /// slide is set by them (D-1640-1).
    sheet_layout: Option<&'s SlideLayout>,
    placing: Option<&'s SlideAreas>,
    /// The area each block stands in, with what the block holds.
    within: HashMap<Location, usize>,
    /// The slide master it is on, by its place among those of the deck, and
    /// the master's text styles.
    master: usize,
    title_style: &'s TextStyle,
    body_style: &'s TextStyle,
    background: Option<Color>,
    /// The frames of its layout's picture placeholders.
    placeholders: Vec<Frame>,
    figures: Vec<Location>,
    /// The figures of one picture, each with whether a placeholder holds it
    /// on every step that shows it.
    holding: HashMap<Location, bool>,
    styles: Option<&'s SlideSteps>,
}

impl Source<'_> {
    /// How many slides its steps are: one each, which look like one animated
    /// slide (SPEC §10.4).
    fn steps(&self) -> u32 {
        self.slide.steps.max(1)
    }

    fn step(&self, step: u32) -> Option<StepView> {
        (self.steps() > 1).then(|| {
            let styles = self.styles.and_then(|s| s.steps.get(step as usize - 1));
            StepView::new(self.slide, step, styles)
        })
    }

    /// The elements a step restyles, with their style there.
    fn restyled(&self) -> impl Iterator<Item = &(Location, ComputedStyle)> {
        let steps = self.styles.into_iter().flat_map(|s| &s.steps);
        steps.flat_map(|step| &step.restyled)
    }

    /// The area a block stands in, where that is not `body`.
    fn area_of(&self, block: Location) -> Option<usize> {
        let area = self.within.get(&block).copied()?;
        (self.placing?.body() != Some(area)).then_some(area)
    }

    /// The blocks that stand in areas, with the area of each.
    fn placed(&self) -> impl Iterator<Item = &(Location, usize)> {
        self.placing.iter().flat_map(|areas| &areas.blocks)
    }

    /// The element that is its title: that with `slide-role: title`, or on a
    /// slide set by areas without one, the first that names the area `title`.
    fn title(&self) -> Option<Location> {
        self.slide.title.or_else(|| {
            let named = |a: &PlacedArea| a.name.as_str() == "title";
            let area = self.placing?.areas.iter().position(named)?;
            let pictures = &self.slide.pictures;
            let mut blocks = self.placed();
            let title = blocks.find(|(l, a)| *a == area && !pictures.contains(l));
            title.map(|(l, _)| *l)
        })
    }
}

/// The title of a slide on one of its steps.
struct Titled<'s, 'a> {
    /// The element, where one is.
    element: Option<Location>,
    /// The block that is it: the element's, or a template's part.
    block: Option<&'a TextBlock>,
    /// The block that holds each of its paragraphs: one of those it is made
    /// of, or itself.
    owners: Vec<Location>,
    /// The area it stands in, and whether anything else does.
    area: Option<(usize, &'s PlacedArea, bool)>,
    /// The frame of that area where it is not `title`.
    moved: Option<Frame>,
}

impl Titled<'_, '_> {
    /// The title where it leaves the text of the area it stands in, `None`
    /// for `body`, which stands clear of it as of what layout places there.
    fn beside(&self, area: Option<usize>, source: &Source<'_>) -> Option<Location> {
        let (at, _, shared) = self.area?;
        let at = Some(at).filter(|at| source.placing.and_then(|a| a.body()) != Some(*at));
        self.element.filter(|_| shared && at == area)
    }
}

/// What the pictures of a slide become on one of its steps.
#[derive(Default)]
struct Pictures {
    /// Those in placeholders.
    held: Vec<Location>,
    captions: Vec<Caption>,
    /// The figures whose captions stand there with their pictures
    /// (D-1734-1).
    captioned: Vec<Location>,
    /// The figures with images; one without (a drawing, a formula, a table)
    /// is written as the body writes it.
    with_images: Vec<Location>,
    /// The images that leave the text and are no free content.
    placed: Vec<Location>,
    /// Of what leaves the text, what stands in an area, and whether it is
    /// free content.
    in_areas: Vec<(usize, Location, bool)>,
    /// Whether an image stands in a grid's cell.
    over_cells: bool,
}

impl<'d, 'a> Drafter<'d, 'a> {
    /// Drafts a slide, on each of its steps.
    fn slide(&mut self, index: usize, slide: &'d Slide) {
        if slide.flat_step().is_none() {
            // Its steps are black slides (`#blackout`), whatever it holds.
            for step in 1..=slide.steps.max(1) {
                let mut draft = self.blank(index, slide);
                draft.step = if slide.steps > 1 { step } else { 0 };
                self.made.slides.push(draft);
            }
            return;
        }
        let mut source = self.source(index, slide);
        self.start(&source);
        self.hold_pictures(&mut source);
        let first = self.made.slides.len();
        for step in 1..=source.steps() {
            // A black step is drafted as the one before it, for the others to
            // be fitted with, and is a black slide in the end.
            self.cx.slide.step = source.step(slide.lit_step(step).unwrap_or(step));
            let mut draft = self.step(&source);
            if draft.step > 0 {
                draft.step = step;
            }
            self.made.slides.push(draft);
        }
        self.cx.slide.step = None;
        self.place_areas(&source, first);
        // An aligned slide's content stands where its last step sets it
        // (SPEC §11.3, D-1634-1), so its steps too are placed from their own
        // pages.
        let aligned = slide.steps > 1 && slide.aligns();
        // And so are those of one a step of which restyles ruled lines.
        let ruled = !self.cx.matched.relined.is_empty();
        if std::mem::take(&mut self.cx.slide.changes) || aligned || ruled {
            self.made.changed.insert(index);
        }
    }

    /// The deck's layout a slide asks for.
    fn layout(&mut self, slide: &Slide) -> usize {
        let name = slide.layout.as_ref();
        match &mut self.matcher {
            Some(matcher) => matcher.index(self.cx.db, name),
            None => name
                .and_then(|name| self.setup.layout_index.get(name).copied())
                .unwrap_or(0),
        }
    }

    /// The slide master a slide is on (SPEC §11.3, #1321), by its place among
    /// the deck's: the first, or another one the stylesheets define, with its
    /// text styles and background.
    fn master(&mut self, slide: &Slide) -> usize {
        let main = self.setup.slides.master.as_ref();
        let Some(name) = slide.master.as_ref().filter(|name| Some(*name) != main) else {
            return 0;
        };
        let place = self.setup.others.iter().position(|(n, _)| n == name);
        if place.is_none() && self.warned.insert(name.clone()) {
            diag::report(
                self.cx.db,
                Diagnostic::warning(
                    slide.span,
                    eco_format!(
                        "a PowerPoint template's master is every slide's, so this slide is on \
                         it, not on `{name}`"
                    ),
                )
                .with_code("pptx-slide-master"),
            );
        }
        place.map_or(0, |k| k + 1)
    }

    fn source(&mut self, index: usize, slide: &'d Slide) -> Source<'d> {
        let setup = self.setup;
        let layout = self.layout(slide);
        let deck_layout = setup.layouts.get(layout);
        let layouts = &setup.sheet.layouts;
        let named = slide.layout.as_ref();
        let named = named.and_then(|name| layouts.iter().rfind(|l| l.name == *name));
        let placing = slide.areas.as_deref();
        let mut within: HashMap<Location, usize> = HashMap::new();
        for (block, area) in placing.iter().flat_map(|a| &a.blocks) {
            if let Some(block) = self.cx.blocks.get(block) {
                stand_in(block, *area, &mut within);
            }
        }
        let master = self.master(slide);
        let of = match master {
            0 => &setup.master,
            k => &setup.others[k - 1].1,
        };
        // Pictures but for those in the margin, shapes there with their
        // captions, and for a figure in another one, whose images are the
        // outer one's.
        let figures = (slide.pictures.iter().copied())
            .filter(|l| !self.in_margin.contains(l) && !self.cx.stands_in_one(*l, &slide.pictures))
            .collect();
        let placeholders = deck_layout.iter().flat_map(|l| &l.placeholders);
        let placeholders = placeholders.filter(|p| p.kind == PlaceholderKind::Picture);
        let styles = setup.step_styles.as_ref();
        Source {
            index,
            slide,
            layout,
            deck_layout,
            sheet_layout: named.or(layouts.first()),
            placing,
            within,
            master,
            title_style: &of.title,
            body_style: &of.body,
            background: slide.background.map(rgb_color),
            placeholders: placeholders.map(|p| p.frame).collect(),
            figures,
            holding: HashMap::new(),
            styles: styles.and_then(|s| s.slides.get(index)),
        }
    }

    /// Tells the walk of a slide: what is behind its text, and what its steps
    /// change.
    fn start(&mut self, source: &Source<'_>) {
        let props = self.cx.props;
        let cx = &mut *self.cx;
        let span = source.slide.span;
        // The deck's own master's is under it already.
        let master = match source.master {
            0 => None,
            k => self.setup.others[k - 1].1.background,
        };
        cx.slide.under = match source.background.or(master) {
            Some(Color::Rgb(rgb)) => rgb,
            _ => self.under,
        };
        cx.matched.unders.insert(source.index, cx.slide.under);
        let known = self.setup.template.is_none();
        cx.slide.cell_base = known.then(|| source.body_style.clone());
        cx.slide.changed = match source.steps() > 1 {
            true => grid::Changed::new(source.slide, source.styles, &cx.parents),
            false => grid::Changed::default(),
        };
        let lined = source.restyled();
        let lined = lined.filter(|(_, style)| ruled::has_lines(props, style, span));
        cx.matched.ruled_steps = lined.map(|(location, _)| *location).collect();
        let relined = source.restyled().filter(|(location, style)| {
            let block = cx.blocks.get(location);
            block.is_some_and(|b| ruled::relines(props, [&b.style, style], b.span))
        });
        cx.matched.relined = relined.map(|(location, _)| *location).collect();
        let boxed = source.restyled().filter(|(_, style)| {
            let look = Look::styled(props, style, span, cx.slide.under);
            look.fill.is_some() || look.borders.iter().any(Option::is_some)
        });
        cx.matched.boxed_steps = boxed.map(|(location, _)| *location).collect();
    }

    /// Finds which of a slide's pictures its placeholders hold on every step
    /// that shows them: these leave no room in the text.
    fn hold_pictures(&mut self, source: &mut Source<'_>) {
        let cx = &mut *self.cx;
        cx.matched.roomless.clear();
        if source.placeholders.is_empty() || source.placing.is_some() {
            return;
        }
        let mut loose: HashSet<Location> = HashSet::new();
        for step in (1..=source.steps()).filter(|step| !source.slide.is_black(*step)) {
            cx.slide.step = source.step(step);
            let mut held = 0;
            for location in &source.figures {
                let Some(block) = cx.blocks.get(location).copied() else {
                    continue;
                };
                let mut pictures = Vec::new();
                cx.images(block, &mut pictures);
                let alone = pictures.len() == 1;
                let shows = matches!(cx.shown(*location), Shown::Visible(_))
                    && holds_words(block, cx.collected);
                for (picture, _) in pictures {
                    if !matches!(cx.shown(picture), Shown::Visible(_)) {
                        // A caption shown before its picture has none to
                        // stand under.
                        if shows {
                            source.holding.insert(*location, false);
                        }
                        continue;
                    }
                    let holds = held < source.placeholders.len();
                    held += usize::from(holds);
                    match holds {
                        true => cx.matched.roomless.insert(picture),
                        false => loose.insert(picture),
                    };
                    *source.holding.entry(*location).or_insert(alone) &= holds;
                }
            }
        }
        // One that stands where layout sets it on another step keeps its
        // room, and so does one in a line with an image that no placeholder
        // holds.
        cx.matched.roomless.retain(|l| !loose.contains(l));
        if !cx.matched.roomless.is_empty() {
            for location in &source.figures {
                if let Some(block) = cx.blocks.get(location).copied() {
                    cx.keep_shared_rooms(block);
                }
            }
        }
    }

    /// Drafts a slide on the step the walk shows ([`OnSlide::step`]).
    ///
    /// [`OnSlide::step`]: super::super::cx::OnSlide::step
    fn step(&mut self, source: &Source<'_>) -> Draft {
        let setup = self.setup;
        let mut out = DeckSlide::new(source.layout);
        out.background = source.background;
        out.master = source.master;
        let [title_frame, body_frame] = self.frames(source);
        self.cx.slide.skip.clear();
        self.cx.slide.pictures.clear();
        self.cx.matched.drawn.clear();
        self.cx.matched.over.clear();
        let mut free = Vec::new();
        let title = self.title(source, &mut out, &mut free);
        let mut pictures = Pictures::default();
        for location in &source.figures {
            if let Some(block) = self.cx.blocks.get(location).copied() {
                self.figure(source, block, &mut out, &mut free, &mut pictures);
            }
        }
        let before = free.len();
        let body = self.body(source, &title, &pictures, &mut free);
        if !body.text.is_empty() {
            out.body = Some(body.text);
        }
        let mut areas = Vec::new();
        for (n, area) in source
            .placing
            .iter()
            .flat_map(|a| a.areas.iter().enumerate())
        {
            if let Some((part, text)) = self.area(source, n, &title, &pictures, &mut free) {
                areas.push(part);
                out.areas.push(AreaText {
                    name: area.name.to_string(),
                    // Found once every step is made ([`Self::place_areas`]).
                    placeholder: None,
                    frame: body_frame,
                    moved: true,
                    body: text,
                });
            }
        }
        // The slide's pictures above the boxes of a grid that holds them, or
        // its table, whose cells' fill would cover them.
        if free[before..].iter().any(|f| match f.kind {
            FreeKind::Cells(_) => true,
            FreeKind::Table(..) => pictures.over_cells,
            _ => false,
        }) {
            free.rotate_left(before);
        }
        let start = self.cx.blocks.get(&source.slide.start);
        Draft {
            out,
            title: title.block.map(|block| block.location),
            title_owners: title.owners,
            pictured: pictures.held,
            captions: pictures.captions,
            elsewhere: body.elsewhere,
            free,
            laid: body.laid,
            lined: body.lined,
            areas,
            body_frame,
            title_in: (title.area)
                .map(|(.., shared)| (title.moved, title.element.filter(|_| shared))),
            own_title: title.element,
            title_frame: title.moved.unwrap_or(title_frame),
            owners: body.owners,
            fitting: Fitting::of(
                self.cx.props,
                &setup.styled.root.style,
                start.map(|b| &b.style),
            ),
            span: source.slide.span,
            group: source.index,
            step: self.cx.slide.step.as_ref().map_or(0, |step| step.number),
            text: self.body_color(source.body_style),
        }
    }

    /// The frames of a slide's title and body: those of its layout's
    /// placeholders, or of the text boxes that stand for them.
    fn frames(&self, source: &Source<'_>) -> [Frame; 2] {
        let own = self.setup.frames.get(source.master);
        let of = |kind| source.deck_layout.and_then(|l| l.frame(kind));
        let size = self.setup.size;
        [
            of(&PlaceholderKind::Title)
                .or(own.map(|[title, _]| *title))
                .unwrap_or_else(|| default_frame(size, &PlaceholderKind::Title)),
            of(&PlaceholderKind::Body)
                .or(own.map(|[_, body]| *body))
                .unwrap_or_else(|| default_body(size)),
        ]
    }

    /// The colour of body text that sets none on a slide master: the
    /// master's, or on Folio's own masters without one the theme's text
    /// colour. A template's placeholders set their own, unknown to Folio.
    fn body_color(&self, body: &TextStyle) -> Option<Color> {
        let own = body.color.or(Some(Color::Scheme(ColorSlot::Dark1)));
        own.filter(|_| self.setup.template.is_none())
    }

    /// Writes the title: the element with `slide-role: title`, or where no
    /// element has it, the first part of a template that does, such as the
    /// exam's question on slides (SPEC §13.1).
    fn title<'s>(
        &mut self,
        source: &Source<'s>,
        out: &mut DeckSlide,
        free: &mut Vec<Free>,
    ) -> Titled<'s, 'a> {
        let element = source.title();
        let area = element.and_then(|title| {
            let areas = source.placing?;
            let at = areas.of(title)?;
            let mut blocks = areas.blocks.iter();
            let shared = blocks.any(|(l, area)| *area == at && *l != title);
            Some((at, &areas.areas[at], shared))
        });
        let moved = area
            .filter(|(_, area, _)| area.name.as_str() != "title")
            .and_then(|(_, area, _)| {
                area_frame(source.sheet_layout?, area.name.as_str(), self.setup.size)
            });
        out.title_frame = moved;
        self.cx.title.part = match element {
            Some(_) => None,
            None => self.template_title(source.slide),
        };
        let block = match element {
            Some(title) => self.cx.blocks.get(&title).copied(),
            None => self.cx.title.part,
        };
        let mut titled = Titled {
            element,
            block,
            owners: Vec::new(),
            area,
            moved,
        };
        let Some(block) = block else {
            return titled;
        };
        let mut body = self.title_text(source, block, &mut titled.owners, free);
        // PowerPoint centres a title in its placeholder; layout sets one that
        // shares its area, or has another's, at its top.
        if let Some((_, area, shared)) = area {
            body.anchor = match anchor(area.align) {
                _ if shared => Some(Anchor::Top),
                None if moved.is_some() => Some(Anchor::Top),
                anchor => anchor,
            };
        }
        // What stands in the area `title` may hold no text.
        if source.slide.title.is_some() || element.is_none() || !body.is_empty() {
            out.title = Some(body);
        }
        titled
    }

    /// The part of a template that is a slide's title. Only the `#slide` or
    /// the first block it holds gives one, so a second question on a slide
    /// keeps its own heading.
    fn template_title(&self, slide: &Slide) -> Option<&'a TextBlock> {
        let props = self.cx.props;
        let start: &'a TextBlock = self.cx.blocks.get(&slide.start).copied()?;
        title_part(start, props).or_else(|| {
            let first = start.children.iter().find_map(|child| match child {
                TextFlow::Block(first) if first.part.is_none() => Some(first),
                _ => None,
            });
            title_part(first?, props)
        })
    }

    /// The text of a slide's title `block`, and the block of each of its
    /// paragraphs.
    fn title_text(
        &mut self,
        source: &Source<'_>,
        block: &'a TextBlock,
        owners: &mut Vec<Location>,
        free: &mut Vec<Free>,
    ) -> TextBody {
        let (cx, setup) = (&mut *self.cx, self.setup);
        let fonts = &setup.fonts;
        let on_template = setup.template.is_some();
        // The title part itself, which the body leaves out.
        let part = cx.title.part.take();
        // On a template, whose master's title look Folio does not know, the
        // title keeps only what its runs say beyond the title's own style:
        // its emphasis (D-903-2).
        let base = match on_template {
            true => fonts.refer(&run_style(cx.props, &block.style)),
            false => source.title_style.clone(),
        };
        if part.is_some() {
            cx.title.font = Some(match on_template {
                true => None,
                false => fonts.family(source.title_style.font.as_ref()),
            });
        }
        let mut body = TextBody::default();
        let grouped = cx.grouping.owners.replace(Vec::new());
        // A template's own title placeholder keeps its indents.
        cx.title.insets = (part.is_none() && !on_template).then(HashMap::new);
        cx.block(block, &base, fonts, 0, &mut body, free, false);
        *owners = std::mem::replace(&mut cx.grouping.owners, grouped).unwrap_or_default();
        cx.title.font = None;
        // Its text stands inside the padding around it, as in layout (#2014).
        let insets = cx.title.insets.take().unwrap_or_default();
        let x = |v: i64| (v as f64 * setup.scale.0).round() as i64;
        let past = |inset: i64| if inset > TEXT_SLACK { inset } else { 0 };
        for (paragraph, owner) in body.paragraphs.iter_mut().zip(&*owners) {
            if let Some((left, right)) = insets.get(owner) {
                paragraph.inset = (past(x(*left)), past(x(*right)));
            }
        }
        if part.is_some() {
            for run in body.paragraphs.iter_mut().flat_map(|p| &mut p.runs) {
                run.style = title_look(run);
            }
        }
        cx.title.part = part;
        body
    }

    /// Places the pictures of a figure: into the layout's picture
    /// placeholders, or with the slide's other content where it has none.
    fn figure(
        &mut self,
        source: &Source<'_>,
        block: &'a TextBlock,
        out: &mut DeckSlide,
        free: &mut Vec<Free>,
        made: &mut Pictures,
    ) {
        let cx = &mut *self.cx;
        let fonts = &self.setup.fonts;
        let figure = block.location;
        // One that holds more than its images and its caption, such as words
        // beside an image, is written as the body writes any figure, but for
        // the images drawn here (#1772).
        let mixed = cx.writes_text(block) && cx.holds_more(block);
        let area = source.area_of(figure);
        // On a slide set by areas, a picture without a caption alone in the
        // area `picture`: others stand where layout sets them, with what is
        // beside them, and so does one that starts as high as its row
        // (D-2059-1).
        let fills = match (source.placing, area) {
            (Some(areas), Some(area)) => {
                areas.areas[area].name.as_str() == "picture"
                    && !areas.in_row(area)
                    && areas.of(figure) == Some(area)
                    && areas.blocks.iter().filter(|(_, a)| *a == area).count() == 1
                    && !holds_text(block, cx.collected)
                    && !mixed
            }
            (Some(_), None) => false,
            (None, _) => true,
        };
        let mut pictures = Vec::new();
        cx.images(block, &mut pictures);
        let mut in_cells = HashSet::new();
        cx.cell_images(block, cx.stands_in_cell(block), &mut in_cells);
        made.over_cells |= !in_cells.is_empty();
        if !pictures.is_empty() && !mixed {
            made.with_images.push(figure);
        }
        let whole = source.holding.get(&figure) == Some(&true) && cx.stands_free(block);
        let caption = match whole {
            true => cx.caption_of(block),
            false => Vec::new(),
        };
        if !caption.is_empty() {
            made.captioned.push(figure);
        }
        // A figure that goes to the placeholders whole leaves no room in the
        // text.
        let vacated = &mut self.made.vacated;
        if whole && !mixed && (!caption.is_empty() || !holds_words(block, cx.collected)) {
            vacated.insert(figure);
            vacated.extend(pictures.iter().map(|(l, _)| *l));
        }
        if mixed {
            // Nor does an image that a placeholder holds of one that stays in
            // the text.
            let held = pictures.iter().map(|(l, _)| *l);
            vacated.extend(held.filter(|l| cx.matched.roomless.contains(l)));
            self.missing_in_cells(block, area, &in_cells, free, made);
        }
        let cx = &mut *self.cx;
        let around = [None, Some(figure)];
        for (location, picture) in pictures {
            // A picture a step does not show is left off its slide.
            let shown = matches!(cx.shown(location), Shown::Visible(_));
            let place = source.placeholders.get(out.pictures.len()).copied();
            let place = place.filter(|_| shown && fills);
            // One that a step hides keeps its place.
            if in_cells.contains(&location) && !cx.matched.roomless.contains(&location) {
                cx.matched.over.insert(location);
            }
            if mixed && place.is_none() && !in_cells.contains(&location) {
                continue;
            }
            if mixed && shown {
                cx.matched.drawn.insert(location);
            }
            if let Some(area) = area {
                let goes = shown && place.is_none();
                made.in_areas.push((area, location, goes));
            }
            if !shown {
                made.placed.push(location);
                continue;
            }
            let Some(place) = place else {
                // Its caption stands below it.
                cx.measuring.opened.entry(location).or_insert(around);
                free.push(Free {
                    location,
                    kind: FreeKind::Picture(picture, None),
                });
                continue;
            };
            made.placed.push(location);
            made.held.push(location);
            if let Some(first) = caption.first() {
                made.captions.push(Caption {
                    location: first.location,
                    body: cx.caption(&caption, fonts, free),
                    paragraphs: caption.iter().flat_map(|b| paragraphs_of(b)).collect(),
                    align: grid::alignment(cx.props, &first.style),
                    picture: out.pictures.len(),
                });
            }
            out.pictures.push((picture, place));
        }
    }

    /// Places a figure's cameras and the boxes of its missing images in cells, which stand
    /// over the table too, as it holds none.
    fn missing_in_cells(
        &mut self,
        block: &TextBlock,
        area: Option<usize>,
        in_cells: &HashSet<Location>,
        free: &mut Vec<Free>,
        made: &mut Pictures,
    ) {
        let cx = &mut *self.cx;
        for object in cx.missing_in(block, in_cells) {
            let location = object.location;
            cx.matched.over.insert(location);
            let shown = matches!(cx.shown(location), Shown::Visible(_));
            if let Some(area) = area {
                made.in_areas.push((area, location, shown));
            }
            if !shown {
                made.placed.push(location);
            } else if let Some(kind) = cx.free_image(object, &self.setup.fonts) {
                cx.matched.drawn.insert(location);
                let around = [None, Some(block.location)];
                cx.measuring.opened.entry(location).or_insert(around);
                free.push(Free { location, kind });
            }
        }
    }

    /// Writes the text of `blocks` in the style of the slide's body.
    fn text(
        &mut self,
        source: &Source<'_>,
        blocks: &[Location],
        title: Option<Location>,
        free: &mut Vec<Free>,
    ) -> Text {
        let cx = &mut *self.cx;
        let mut text = TextBody::default();
        let before = (cx.matched.spacers, cx.matched.behind);
        let set = (source.body_style, &self.setup.fonts);
        let owners = cx.text(blocks, title, set, &mut text, free);
        let away = cx.gathered.away.drain(..).collect();
        Text {
            text,
            owners,
            away,
            stands: (cx.matched.spacers, cx.matched.behind) != before,
        }
    }

    /// Writes the body: every other block of the slide, each paragraph with
    /// the block it is the content of, whose box measures it.
    fn body(
        &mut self,
        source: &Source<'_>,
        title: &Titled<'_, '_>,
        pictures: &Pictures,
        free: &mut Vec<Free>,
    ) -> Body {
        let with_images = &pictures.with_images;
        let captioned = |l: &Location| pictures.captioned.contains(l);
        self.cx.slide.skip = (title.element.iter())
            .chain(with_images)
            .chain(source.placed().map(|(l, _)| l))
            .copied()
            .collect();
        let uncaptioned = with_images.iter().filter(|l| !captioned(l));
        self.cx.slide.pictures = uncaptioned.copied().collect();
        // Without the figures whose captions leave it with their pictures. On
        // a slide set by areas, what stands in none and in the area `body`:
        // not the blocks of a section that stands in one whole, which the
        // slide lists in its place (#2060).
        let body = source.placing.and_then(|areas| areas.body());
        let in_body = source.placed().filter(|(_, at)| Some(*at) == body);
        let loose = source.slide.blocks.iter();
        let flowing: Vec<Location> = loose
            .filter(|l| !source.within.contains_key(*l))
            .chain(in_body.map(|(l, _)| l))
            .filter(|l| !captioned(l))
            .copied()
            .collect();
        let made = self.text(source, &flowing, title.element, free);
        let cx = &mut *self.cx;
        let in_area = |l: &Location| pictures.in_areas.iter().any(|(_, at, _)| at == l);
        let laid: Vec<Location> = free
            .iter()
            // A box the text stands in is behind it.
            .filter(|f| !cx.holds_text(f))
            .map(|f| f.location)
            .filter(|l| !in_area(l))
            // A picture among words stands on its line (D-1642-3).
            .filter(|l| !cx.matched.in_text.contains(l))
            // One in the margin stands beside the text, not above it.
            .filter(|l| !cx.matched.beside.contains(l))
            .chain(title.beside(None, source))
            .collect();
        let lined = made.stands || free.iter().any(Free::under_text);
        cx.report_rooms(lined);
        // What leaves the body, whose boxes are not its text's; what stands
        // in the margin takes none of its room.
        let outside = with_images.iter().filter(|l| source.area_of(**l).is_none());
        let elsewhere = (pictures.placed.iter().filter(|l| !in_area(l)))
            .chain(title.element.iter().filter(|_| title.area.is_none()))
            .chain(&made.away)
            .chain(outside)
            .chain(&laid)
            .copied()
            .filter(|l| !cx.matched.beside.contains(l))
            .collect();
        Body {
            text: made.text,
            owners: made.owners,
            elsewhere,
            laid,
            lined,
        }
    }

    /// Writes the text of the area `n`, in its own placeholder; `None` where
    /// it has none.
    fn area(
        &mut self,
        source: &Source<'_>,
        n: usize,
        title: &Titled<'_, '_>,
        pictures: &Pictures,
        free: &mut Vec<Free>,
    ) -> Option<(Part, TextBody)> {
        let placed = source.placed();
        let blocks: Vec<Location> = placed
            .filter(|(l, at)| *at == n && source.area_of(*l) == Some(n))
            .map(|(l, _)| *l)
            .collect();
        if blocks.is_empty() {
            return None;
        }
        let before = free.len();
        let made = self.text(source, &blocks, title.element, free);
        if made.text.is_empty() {
            return None;
        }
        let cx = &mut *self.cx;
        let own = &free[before..];
        let in_area = pictures.in_areas.iter().filter(|(at, ..)| *at == n);
        let laid: Vec<Location> = in_area
            .clone()
            .filter(|(.., free)| *free)
            .map(|(_, l, _)| *l)
            .chain(
                own.iter()
                    .filter(|f| !cx.holds_text(f))
                    .map(|f| f.location)
                    .filter(|l| !cx.matched.in_text.contains(l) && !cx.matched.beside.contains(l)),
            )
            .chain(title.beside(Some(n), source))
            .collect();
        let lined = made.stands || own.iter().any(Free::under_text);
        cx.report_rooms(lined);
        let with_images = pictures.with_images.iter();
        let elsewhere = (made.away.iter())
            .chain(in_area.map(|(_, l, _)| l))
            .chain(with_images.filter(|l| source.area_of(**l) == Some(n)))
            .chain(&laid)
            .copied()
            .filter(|l| !cx.matched.beside.contains(l))
            .collect();
        let part = Part {
            area: n,
            owners: made.owners,
            elsewhere,
            laid,
            lined,
        };
        Some((part, made.text))
    }

    /// Finds the placeholder of each area on the layout of a slide, whose
    /// steps are the drafts from `first`, or, on a template's that lacks it,
    /// a text box where the area is.
    fn place_areas(&mut self, source: &Source<'_>, first: usize) {
        let Some(areas) = source.placing else {
            return;
        };
        let setup = self.setup;
        let drafts = &mut self.made.slides[first..];
        let sheet_layout = source.sheet_layout;
        let flows = sheet_layout.is_some_and(|l| l.area("body").is_some())
            || drafts.iter().any(|d| d.out.body.is_some());
        let on = (setup.template.as_ref())
            .and_then(|(_, read)| Some((&**read, read.layouts.get(source.layout)?)));
        let places = area_places(on, source.deck_layout, sheet_layout, flows);
        let mut reported = HashSet::new();
        for draft in drafts {
            for (text, part) in draft.out.areas.iter_mut().zip(&draft.areas) {
                if let Some((placeholder, frame)) = places.get(&text.name) {
                    text.placeholder = Some(placeholder.clone());
                    text.frame = *frame;
                    text.moved = false;
                    continue;
                }
                let own = sheet_layout.and_then(|l| area_frame(l, &text.name, setup.size));
                if let Some(frame) = own {
                    text.frame = frame;
                }
                if reported.insert(part.area)
                    && let Some((block, _)) =
                        areas.blocks.iter().find(|(_, area)| *area == part.area)
                {
                    let block_of = self.cx.blocks.get(block);
                    let span = block_of.map_or(source.slide.span, |b| b.span);
                    let element = self.cx.element_name(*block).unwrap_or_default();
                    let at = self.cx.id(span, *block);
                    self.cx.report.direct.push(folio_ooxml::docx::Direct {
                        property: "slide-area".to_owned(),
                        element,
                        reason: folio_ooxml::report::DirectReason::FixedPlace,
                        at,
                    });
                }
            }
        }
    }

    /// Gives the speaker notes after the last slide that is one to it. Where
    /// no slide holds anything, they go on a slide of their own, blank but
    /// for them, rather than nowhere (#921): that of the last one with notes,
    /// `from`.
    fn last_notes(
        &mut self,
        notes: StagedNotes,
        from: Option<(usize, &Slide)>,
        last: Option<usize>,
    ) {
        if notes.is_empty() {
            return;
        }
        let blank = from.filter(|_| self.made.slides.is_empty());
        if let Some((index, slide)) = blank {
            let blank = self.blank(index, slide);
            self.made.slides.push(blank);
        }
        let index = blank.map(|(index, _)| index).or(last);
        if let Some(index) = index {
            self.made.notes.entry(index).or_default().extend(notes);
        }
    }

    /// The draft of a slide that holds nothing, on the layout it asked for.
    fn blank(&mut self, index: usize, slide: &Slide) -> Draft {
        let setup = self.setup;
        let layout = self.layout(slide);
        let frames = setup.frames.first();
        let body = setup.layouts.get(layout);
        let body = body.and_then(|l| l.frame(&PlaceholderKind::Body));
        Draft {
            out: DeckSlide::new(layout),
            title: None,
            title_owners: Vec::new(),
            pictured: Vec::new(),
            captions: Vec::new(),
            elsewhere: Vec::new(),
            free: Vec::new(),
            laid: Vec::new(),
            lined: false,
            areas: Vec::new(),
            body_frame: body
                .or(frames.map(|[_, body]| *body))
                .unwrap_or_else(|| default_body(setup.size)),
            title_in: None,
            own_title: None,
            title_frame: frames.map_or_else(
                || default_frame(setup.size, &PlaceholderKind::Title),
                |[title, _]| *title,
            ),
            owners: Vec::new(),
            fitting: Fitting::of(self.cx.props, &setup.styled.root.style, None),
            span: slide.span,
            group: index,
            step: 0,
            text: self.body_color(&setup.master.body),
        }
    }
}

/// Text the walk has written.
struct Text {
    text: TextBody,
    /// The block each of its paragraphs is the content of.
    owners: Vec<Location>,
    /// What a step leaves out of it.
    away: Vec<Location>,
    /// Whether pictures or boxes stand on its lines.
    stands: bool,
}

/// The body of a slide, whose parts are [`Draft`]'s.
struct Body {
    text: TextBody,
    owners: Vec<Location>,
    elsewhere: Vec<Location>,
    laid: Vec<Location>,
    lined: bool,
}

/// The look a run of a template's part has as a title. The part takes the
/// font, size and colour of the text around it; as a title it takes the
/// master's title look, keeping only its own emphasis and a unit's raised
/// powers.
fn title_look(run: &DeckRun) -> TextStyle {
    let style = &run.style;
    TextStyle {
        bold: style.bold,
        italic: style.italic,
        caps: style.caps,
        hidden: style.hidden,
        baseline: style.baseline,
        // The room kept for an icon (D-1642-3), and a horizontal space
        // (D-1345-4), in the size its spacing makes up the width at.
        spacing: style.spacing,
        size: (style.size).filter(|_| style.spacing.is_some() && run.text.trim().is_empty()),
        ..TextStyle::default()
    }
}
