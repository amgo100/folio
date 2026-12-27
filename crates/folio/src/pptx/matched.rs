//! The deck that looks as the PDF does (`office = "match-pdf"`, SPEC
//! §11.3): each step's slide with its content placed where Folio's layout
//! has it, and the steps PowerPoint can animate joined into one slide.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use ecow::{EcoString, eco_format};
use folio_component::{Location, SourceRef, Value};
use folio_core::diag::{self, Diagnostic};
use folio_core::layout::AlignContent;
use folio_core::pipeline::slides::Slide;
use folio_core::style::ComputedStyle;
use folio_core::text::{TextFlow, collect_text};
use folio_ooxml::deck::{AreaText, Color, DeckSlide, Frame, PlaceholderKind, TextBody, TextStyle};
use folio_ooxml::report::SplitReason;
use folio_ooxml::theme::ColorSlot;
use folio_syntax::Span;

use super::cx::Cx;
use super::extents::{Boxes, Extents, Marks, Raised, boxes, margin_blocks, raised};
use super::figures::{Caption, holds_text, holds_words, paragraphs_of, report_long_caption};
use super::finish::{MadeSlides, finish};
use super::fit::{Fitting, INSET_X, INSET_Y, Kept, fit, fit_area, kept_rooms, lowered};
use super::inline_boxes::{InlineParts, inline_parts};
use super::lines::{LineSet, SINGLE, leading_of, line_sets_of, most_percent, pitch_of};
use super::looks::Look;
use super::measured::{
    Inside, Measured, inner_extents, natural_spaces, rounded_space, title_spaces,
};
use super::place::{Drawings, Free, FreeKind, place, shown_steps, with_paragraphs_of};
use super::placeholders::{
    area_frame, area_places, default_body, default_frame, stand_in, title_part,
};
use super::seat::{
    Lift, Seat, TEXT_SLACK, across, anchor, hang_items, lowest, text_across, title_above,
};
use super::setup::Setup;
use super::steps::{Shown, StepView};
use super::styles::{rgb_color, run_style};
use super::table::grid_overflows;
use super::{
    EMU_PER_PT, Made, Unplayed, clock, columns, coverage, flipbook, grid, motion, native, parts,
    refit, ruled, samples, tall,
};
use crate::dynamic::Drawn;
use crate::office_shapes::emu;

/// A slide being made: its parts before free content is placed and its
/// body fitted to its placeholder.
pub(super) struct Draft {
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
    pub(super) fn title_size(&self, sizes: &[Option<u32>]) -> Option<u32> {
        match self.own_title {
            Some(_) => None,
            None => sizes.get(self.out.master).copied().flatten(),
        }
    }

    /// The blocks of all its text's paragraphs, the body's first.
    fn blocks(&self) -> impl Iterator<Item = &Location> {
        self.owners
            .iter()
            .chain(self.areas.iter().flat_map(|part| &part.owners))
    }

    /// What layout measures of it: its text's blocks and what leaves them.
    pub(super) fn measured(&self) -> impl Iterator<Item = Location> {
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
    fn parts(&self) -> impl Iterator<Item = (Option<usize>, &[Location], bool)> {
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
    fn grouped_owners(&self) -> impl Iterator<Item = Location> + '_ {
        self.free.iter().flat_map(|f| match &f.kind {
            FreeKind::Group(grouped) => grouped.owners().collect(),
            _ => Vec::new(),
        })
    }

    /// The blocks that hold the text of its grids' cells.
    fn cell_owners(&self) -> impl Iterator<Item = Location> + '_ {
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
pub(super) struct Part {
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

/// The deck, with only those of its slides that `wanted_slide` names by
/// their index.
pub(super) fn deck<'a>(
    mut cx: Cx<'a>,
    setup: Setup<'a>,
    wanted_slide: &dyn Fn(usize) -> bool,
) -> Made {
    let Setup {
        styled,
        sheet,
        slides,
        master,
        others,
        template,
        layouts,
        layout_index,
        frames,
        fonts,
        notes_font,
        note_elements,
        step_styles,
        ..
    } = &setup;
    let (size, scale) = (setup.size, setup.scale);
    let (db, build, props, collected) = (cx.db, cx.build, cx.props, cx.collected);
    let on_template = template.is_some();
    // The colour of body text that sets none on a slide master: the
    // master's, or on Folio's own masters without one the theme's text
    // colour. A template's placeholders set their own, unknown to Folio.
    let body_text = |body: &TextStyle| match on_template {
        true => None,
        false => body.color.or(Some(Color::Scheme(ColorSlot::Dark1))),
    };
    let mut matcher = template
        .as_ref()
        .map(|_| crate::pptx_template::Matcher::new(layouts, &sheet.layouts));
    let mut layout_of = |name: Option<&EcoString>| match &mut matcher {
        Some(matcher) => matcher.index(db, name),
        None => name
            .and_then(|name| layout_index.get(name).copied())
            .unwrap_or(0),
    };
    // The blocks in the margin, with all they hold.
    let mut in_margin = HashSet::new();
    margin_blocks(&collected.root, false, &mut in_margin);
    let mut deck_slides = Vec::with_capacity(slides.slides.len());
    // The background of the deck's master, under what has none of its own,
    // and the slide masters other than the deck's already warned of.
    let master_under = cx.slide.under;
    let mut master_warned: HashSet<EcoString> = HashSet::new();
    // The speaker notes of slides that are no slides, waiting for one.
    let mut carried: Vec<Location> = Vec::new();
    // Where the last slide's first step slide is.
    // The figures that picture placeholders hold whole, with their pictures.
    let mut vacated: HashSet<Location> = HashSet::new();
    let mut last_slide = 0;
    // The slides a step of which changes a drawing on them (#1269).
    let mut changed: HashSet<usize> = HashSet::new();
    // The last slide that held nothing but notes, for a slide of their own
    // where no slide takes them.
    let mut notes_from: Option<(usize, &Slide)> = None;
    // Whether the last slide is not wanted.
    let mut left_out = false;
    for (index, slide) in slides.slides.iter().enumerate() {
        // A slide that holds nothing, such as an empty `#slide` or one of
        // speaker notes alone, is no slide, as it is no page of the PDF
        // slides.
        if slide.blocks.is_empty() && slide.title.is_none() && slide.pictures.is_empty() {
            // Its speaker notes go with the next slide that is one.
            if !slide.notes.is_empty() {
                notes_from = Some((index, slide));
            }
            carried.extend(slide.notes.iter().copied());
            continue;
        }
        // The notes it would take are left out with it.
        left_out = !wanted_slide(index);
        if left_out {
            carried.clear();
            continue;
        }
        let layout = layout_of(slide.layout.as_ref());
        let deck_layout = layouts.get(layout);
        // The stylesheets' own, and what stands in its areas where the
        // slide is set by them (D-1640-1).
        let named = slide.layout.as_ref();
        let sheet_layout = named
            .and_then(|name| sheet.layouts.iter().rfind(|l| l.name == *name))
            .or(sheet.layouts.first());
        let placing = slide.areas.as_deref();
        // The area each block stands in, with what the block holds.
        let mut within: HashMap<Location, usize> = HashMap::new();
        for (block, area) in placing.iter().flat_map(|a| &a.blocks) {
            if let Some(block) = cx.blocks.get(block) {
                stand_in(block, *area, &mut within);
            }
        }
        // Where not `body`.
        let area_of = |l: &Location| {
            let area = within.get(l).copied();
            area.filter(|&area| placing.is_some_and(|a| a.body() != Some(area)))
        };
        // Its slide master (SPEC §11.3, #1321): the deck's, or another one
        // the stylesheets define, with its text styles and background.
        let other = slide
            .master
            .as_ref()
            .filter(|name| Some(*name) != slides.master.as_ref());
        let slide_master = other.and_then(|name| others.iter().position(|(n, _)| n == name));
        if let Some(master) = other
            && slide_master.is_none()
            && master_warned.insert(master.clone())
        {
            diag::report(
                db,
                Diagnostic::warning(
                    slide.span,
                    eco_format!(
                        "a PowerPoint template's master is every slide's, so this slide is on \
                         it, not on `{master}`"
                    ),
                )
                .with_code("pptx-slide-master"),
            );
        }
        let (slide_title, slide_body, master_background) = match slide_master {
            Some(k) => (
                &others[k].1.title,
                &others[k].1.body,
                others[k].1.background,
            ),
            None => (&master.title, &master.body, None),
        };
        let slide_background = slide.background.map(rgb_color);
        cx.slide.under = match slide_background.or(master_background) {
            Some(Color::Rgb(rgb)) => rgb,
            _ => master_under,
        };
        cx.matched.unders.insert(index, cx.slide.under);
        // Speaker notes: plain text of the selected tree, which keeps them,
        // the same on every slide a slide's steps split into.
        let notes_of: Vec<Location> = carried
            .drain(..)
            .chain(slide.notes.iter().copied())
            .collect();
        // A slide of several steps is a slide per step, which look like
        // one animated slide (SPEC §10.4).
        let steps = slide.steps.max(1);
        last_slide = deck_slides.len();
        cx.slide.cell_base = template.is_none().then(|| slide_body.clone());
        cx.slide.changed = match steps > 1 {
            true => grid::Changed::new(
                slide,
                step_styles.as_ref().and_then(|s| s.slides.get(index)),
                &cx.parents,
            ),
            false => grid::Changed::default(),
        };
        cx.matched.ruled_steps = step_styles
            .as_ref()
            .and_then(|s| s.slides.get(index))
            .into_iter()
            .flat_map(|s| s.steps.iter().flat_map(|step| &step.restyled))
            .filter(|(_, style)| ruled::has_lines(props, style, slide.span))
            .map(|(location, _)| *location)
            .collect();
        cx.matched.relined = step_styles
            .as_ref()
            .and_then(|s| s.slides.get(index))
            .into_iter()
            .flat_map(|s| s.steps.iter().flat_map(|step| &step.restyled))
            .filter(|(location, style)| {
                let block = cx.blocks.get(location);
                block.is_some_and(|b| ruled::relines(props, [&b.style, style], b.span))
            })
            .map(|(location, _)| *location)
            .collect();
        cx.matched.boxed_steps = step_styles
            .as_ref()
            .and_then(|s| s.slides.get(index))
            .into_iter()
            .flat_map(|s| s.steps.iter().flat_map(|step| &step.restyled))
            .filter(|(_, style)| {
                let look = Look::styled(props, style, slide.span, cx.slide.under);
                look.fill.is_some() || look.borders.iter().any(Option::is_some)
            })
            .map(|(location, _)| *location)
            .collect();
        let placeholders: Vec<Frame> = deck_layout.map_or_else(Vec::new, |l| {
            l.placeholders
                .iter()
                .filter(|p| p.kind == PlaceholderKind::Picture)
                .map(|p| p.frame)
                .collect()
        });
        let step_view = |step: u32| {
            (steps > 1).then(|| {
                let styles = step_styles
                    .as_ref()
                    .and_then(|s| s.slides.get(index))
                    .and_then(|s| s.steps.get(step as usize - 1));
                StepView::new(slide, step, styles)
            })
        };
        // The slide's pictures, but for those in the margin, shapes there with
        // their captions, and for a figure in another one, whose images are
        // the outer one's.
        let figures: Vec<Location> = (slide.pictures.iter().copied())
            .filter(|l| !in_margin.contains(l) && !cx.stands_in_one(*l, &slide.pictures))
            .collect();
        // The figures of one picture that a placeholder holds on every step
        // that shows them.
        let mut holding: HashMap<Location, bool> = HashMap::new();
        cx.matched.roomless.clear();
        let mut loose: HashSet<Location> = HashSet::new();
        for step in (1..=steps).filter(|_| !placeholders.is_empty() && placing.is_none()) {
            cx.slide.step = step_view(step);
            let mut held = 0;
            for location in &figures {
                let Some(block) = cx.blocks.get(location).copied() else {
                    continue;
                };
                let mut pictures = Vec::new();
                cx.images(block, &mut pictures);
                let alone = pictures.len() == 1;
                let shows = matches!(cx.shown(*location), Shown::Visible(_))
                    && holds_words(block, collected);
                for (picture, _) in pictures {
                    if !matches!(cx.shown(picture), Shown::Visible(_)) {
                        // A caption shown before its picture has none to
                        // stand under.
                        if shows {
                            holding.insert(*location, false);
                        }
                        continue;
                    }
                    let holds = held < placeholders.len();
                    held += usize::from(holds);
                    match holds {
                        true => cx.matched.roomless.insert(picture),
                        false => loose.insert(picture),
                    };
                    *holding.entry(*location).or_insert(alone) &= holds;
                }
            }
        }
        // One that stands where layout sets it on another step keeps its
        // room, and so does one in a line with an image that no placeholder
        // holds.
        cx.matched.roomless.retain(|l| !loose.contains(l));
        if !cx.matched.roomless.is_empty() {
            for location in &figures {
                if let Some(block) = cx.blocks.get(location).copied() {
                    cx.keep_shared_rooms(block);
                }
            }
        }
        for step in 1..=steps {
            cx.slide.step = step_view(step);
            let mut out = DeckSlide::new(layout);
            out.background = slide_background;
            out.master = slide_master.map_or(0, |k| k + 1);
            let own_frames = frames.get(out.master);
            let body_frame = deck_layout
                .and_then(|l| l.frame(&PlaceholderKind::Body))
                .or(own_frames.map(|[_, body]| *body))
                .unwrap_or_else(|| default_body(size));
            let mut free = Vec::new();
            let mut pictured = Vec::new();

            cx.slide.skip.clear();
            cx.slide.pictures.clear();
            cx.matched.drawn.clear();
            cx.matched.over.clear();
            // The title: the element with `slide-role: title`, or where no
            // element has it, the first part of a template that does, such
            // as the exam's question on slides (SPEC §13.1).
            cx.title.part = None;
            // On a slide set by areas without such an element, the first
            // that names the area `title`.
            let title = slide.title.or_else(|| {
                let areas = placing?;
                let area = areas
                    .areas
                    .iter()
                    .position(|a| a.name.as_str() == "title")?;
                areas
                    .blocks
                    .iter()
                    .find(|(l, a)| *a == area && !slide.pictures.contains(l))
                    .map(|(l, _)| *l)
            });
            // The area its title stands in, and whether anything else does.
            let titled = title.and_then(|title| {
                let areas = placing?;
                let at = areas.of(title)?;
                let mut blocks = areas.blocks.iter();
                let shared = blocks.any(|(l, area)| *area == at && *l != title);
                Some((at, &areas.areas[at], shared))
            });
            let moved_title = titled
                .filter(|(_, area, _)| area.name.as_str() != "title")
                .and_then(|(_, area, _)| area_frame(sheet_layout?, area.name.as_str(), size));
            out.title_frame = moved_title;
            // The block that holds each of its paragraphs: one of those it is
            // made of, or itself.
            let mut title_owners = Vec::new();
            let title_block = match title {
                Some(title) => cx.blocks.get(&title).copied(),
                // Only the `#slide` or the first block it holds gives one,
                // so a second question on a slide keeps its own heading.
                None => {
                    let part = cx.blocks.get(&slide.start).and_then(|b| {
                        title_part(b, props).or_else(|| {
                            b.children
                                .iter()
                                .find_map(|child| match child {
                                    TextFlow::Block(first) if first.part.is_none() => Some(first),
                                    _ => None,
                                })
                                .and_then(|first| title_part(first, props))
                        })
                    });
                    cx.title.part = part;
                    part
                }
            };
            if let Some(block) = title_block {
                let mut body = TextBody::default();
                // The title part itself, which the body leaves out.
                let part = cx.title.part.take();
                // On a template, whose master's title look Folio does not
                // know, the title keeps only what its runs say beyond the
                // title's own style: its emphasis (D-903-2).
                let title_base = match &template {
                    Some(_) => fonts.refer(&run_style(props, &block.style)),
                    None => slide_title.clone(),
                };
                if part.is_some() {
                    cx.title.font = Some(match &template {
                        Some(_) => None,
                        None => fonts.family(slide_title.font.as_ref()),
                    });
                }
                let grouped = cx.grouping.owners.replace(Vec::new());
                // A template's own title placeholder keeps its indents.
                cx.title.insets = (part.is_none() && template.is_none()).then(HashMap::new);
                cx.block(block, &title_base, fonts, 0, &mut body, &mut free, false);
                title_owners =
                    std::mem::replace(&mut cx.grouping.owners, grouped).unwrap_or_default();
                cx.title.font = None;
                // Its text stands inside the padding around it, as in layout
                // (#2014).
                let insets = cx.title.insets.take().unwrap_or_default();
                let x = |v: i64| (v as f64 * scale.0).round() as i64;
                let past = |inset: i64| if inset > TEXT_SLACK { inset } else { 0 };
                for (paragraph, owner) in body.paragraphs.iter_mut().zip(&title_owners) {
                    if let Some((left, right)) = insets.get(owner) {
                        paragraph.inset = (past(x(*left)), past(x(*right)));
                    }
                }
                // A template's part takes the font, size and colour of the
                // text around it; as a title it takes the master's title
                // look, keeping only its own emphasis and a unit's raised
                // powers.
                if part.is_some() {
                    for run in body.paragraphs.iter_mut().flat_map(|p| &mut p.runs) {
                        run.style = TextStyle {
                            bold: run.style.bold,
                            italic: run.style.italic,
                            caps: run.style.caps,
                            hidden: run.style.hidden,
                            baseline: run.style.baseline,
                            // The room kept for an icon (D-1642-3), and
                            // a horizontal space (D-1345-4), in the size
                            // its spacing makes up the width at.
                            spacing: run.style.spacing,
                            size: run.style.size.filter(|_| {
                                run.style.spacing.is_some() && run.text.trim().is_empty()
                            }),
                            ..TextStyle::default()
                        };
                    }
                }
                cx.title.part = part;
                // PowerPoint centres a title in its placeholder; layout sets
                // one that shares its area, or has another's, at its top.
                if let Some((_, area, shared)) = titled {
                    body.anchor = match anchor(area.align) {
                        _ if shared => Some(folio_ooxml::deck::Anchor::Top),
                        None if moved_title.is_some() => Some(folio_ooxml::deck::Anchor::Top),
                        anchor => anchor,
                    };
                }
                // What stands in the area `title` may hold no text.
                if slide.title.is_some() || title.is_none() || !body.is_empty() {
                    out.title = Some(body);
                }
            }
            // Pictures: into the layout's picture placeholders, or placed
            // with the slide's other content where it has none.
            // The figures whose captions stand there with their pictures
            // (D-1734-1).
            let mut captioned: Vec<Location> = Vec::new();
            let mut captions: Vec<Caption> = Vec::new();
            // A picture without an image (a drawing, a formula, a table) is
            // written as the body writes it.
            let mut with_images = Vec::new();
            let mut placed = Vec::new();
            // Of what leaves the text, what stands in an area.
            let mut in_areas: Vec<(usize, Location, bool)> = Vec::new();
            // Whether an image stands in a grid's cell.
            let mut over_cells = false;
            for location in &figures {
                if let Some(block) = cx.blocks.get(location).copied() {
                    // One that holds more than its images and its caption,
                    // such as words beside an image, is written as the body
                    // writes any figure, but for the images drawn here
                    // (#1772).
                    let mixed = cx.writes_text(block) && cx.holds_more(block);
                    let area = area_of(location);
                    // On a slide set by areas, a picture without a caption
                    // alone in the area `picture`: others stand where
                    // layout sets them, with what is beside them, and so
                    // does one that starts as high as its row (D-2059-1).
                    let fills = match (placing, area) {
                        (Some(areas), Some(area)) => {
                            areas.areas[area].name.as_str() == "picture"
                                && !areas.in_row(area)
                                && areas.of(*location) == Some(area)
                                && areas.blocks.iter().filter(|(_, a)| *a == area).count() == 1
                                && !holds_text(block, collected)
                                && !mixed
                        }
                        (Some(_), None) => false,
                        (None, _) => true,
                    };
                    let mut pictures = Vec::new();
                    cx.images(block, &mut pictures);
                    let mut in_cells = HashSet::new();
                    cx.cell_images(block, cx.stands_in_cell(block), &mut in_cells);
                    over_cells |= !in_cells.is_empty();
                    if !pictures.is_empty() && !mixed {
                        with_images.push(*location);
                    }
                    let held = holding.get(location) == Some(&true);
                    let whole = held && cx.stands_free(block);
                    let caption = match whole {
                        true => cx.caption_of(block),
                        false => Vec::new(),
                    };
                    if !caption.is_empty() {
                        captioned.push(*location);
                    }
                    // A figure that goes to the placeholders whole leaves
                    // no room in the text.
                    if whole && !mixed && (!caption.is_empty() || !holds_words(block, collected)) {
                        vacated.insert(*location);
                        vacated.extend(pictures.iter().map(|(l, _)| *l));
                    }
                    // Nor does an image that a placeholder holds of one that
                    // stays in the text.
                    if mixed {
                        let held = pictures.iter().map(|(l, _)| *l);
                        vacated.extend(held.filter(|l| cx.matched.roomless.contains(l)));
                    }
                    // The boxes of missing images in cells stand over the
                    // table too, as it holds none.
                    if mixed {
                        for object in cx.missing_in(block, &in_cells) {
                            let location = object.location;
                            cx.matched.over.insert(location);
                            let shown = matches!(cx.shown(location), Shown::Visible(_));
                            if let Some(area) = area {
                                in_areas.push((area, location, shown));
                            }
                            if !shown {
                                placed.push(location);
                            } else if let Some(missing) = cx.missing(object, fonts) {
                                cx.matched.drawn.insert(location);
                                let around = [None, Some(block.location)];
                                cx.measuring.opened.entry(location).or_insert(around);
                                free.push(Free {
                                    location,
                                    kind: FreeKind::Native(Box::new(missing)),
                                });
                            }
                        }
                    }
                    for (location, picture) in pictures {
                        // A picture a step does not show is left off its slide.
                        let shown = matches!(cx.shown(location), Shown::Visible(_));
                        let place = placeholders.get(out.pictures.len()).copied();
                        let place = place.filter(|_| shown && fills);
                        let holds = place.is_some();
                        // One that a step hides keeps its place.
                        if in_cells.contains(&location) && !cx.matched.roomless.contains(&location)
                        {
                            cx.matched.over.insert(location);
                        }
                        if mixed && !holds && !in_cells.contains(&location) {
                            continue;
                        }
                        if mixed && shown {
                            cx.matched.drawn.insert(location);
                        }
                        if let Some(area) = area {
                            in_areas.push((area, location, shown && !holds));
                        }
                        if !shown {
                            placed.push(location);
                            continue;
                        }
                        if let Some(place) = place {
                            placed.push(location);
                            pictured.push(location);
                            if !caption.is_empty() {
                                captions.push(Caption {
                                    location: caption[0].location,
                                    body: cx.caption(&caption, fonts, &mut free),
                                    paragraphs: caption
                                        .iter()
                                        .flat_map(|b| paragraphs_of(b))
                                        .collect(),
                                    align: grid::alignment(props, &caption[0].style),
                                    picture: out.pictures.len(),
                                });
                            }
                            out.pictures.push((picture, place));
                        } else {
                            // Its caption stands below it.
                            let around = [None, Some(block.location)];
                            cx.measuring.opened.entry(location).or_insert(around);
                            free.push(Free {
                                location,
                                kind: FreeKind::Picture(picture, None),
                            });
                        }
                    }
                }
            }
            // The body: every other block of the slide, each paragraph
            // with the block it is the content of, whose box measures it.
            let mut body = TextBody::default();
            cx.slide.skip = title
                .iter()
                .chain(&with_images)
                .chain(placing.iter().flat_map(|a| a.blocks.iter().map(|(l, _)| l)))
                .copied()
                .collect();
            cx.slide.pictures = with_images
                .iter()
                .filter(|l| !captioned.contains(l))
                .copied()
                .collect();
            // Without the figures whose captions leave it with their
            // pictures. On a slide set by areas, what stands in none and in
            // the area `body`: not the blocks of a section that stands in one
            // whole, which the slide lists in its place (#2060).
            let flowing: Vec<Location> = slide
                .blocks
                .iter()
                .filter(|l| !within.contains_key(*l))
                .chain(placing.iter().flat_map(|a| {
                    let blocks = a.blocks.iter();
                    blocks
                        .filter(|(_, at)| Some(*at) == a.body())
                        .map(|(l, _)| l)
                }))
                .copied()
                .filter(|l| !captioned.contains(l))
                .collect();
            let pictures = free.len();
            let spacers = (cx.matched.spacers, cx.matched.behind);
            let owners = cx.text(&flowing, title, (slide_body, fonts), &mut body, &mut free);
            if !body.is_empty() {
                out.body = Some(body);
            }
            let away: Vec<Location> = cx.gathered.away.drain(..).collect();
            // The title leaves the text of its own area, which stands clear
            // of it as of what layout places there.
            let title_in = |area: Option<usize>| match titled {
                Some((at, _, shared)) => {
                    let at = Some(at).filter(|at| placing.and_then(|a| a.body()) != Some(*at));
                    title.filter(|_| shared && at == area)
                }
                None => None,
            };
            let laid: Vec<Location> = free
                .iter()
                // A box the text stands in is behind it.
                .filter(|f| !cx.holds_text(f))
                .map(|f| f.location)
                .filter(|l| !in_areas.iter().any(|(_, at, _)| at == l))
                // A picture among words stands on its line (D-1642-3).
                .filter(|l| !cx.matched.in_text.contains(l))
                // One in the margin stands beside the text, not above it.
                .filter(|l| !cx.matched.beside.contains(l))
                .chain(title_in(None))
                .collect();
            let lined = (cx.matched.spacers, cx.matched.behind) != spacers
                || free.iter().any(Free::under_text);
            cx.report_rooms(lined);
            // Each other area's text, in its placeholder.
            let mut parts = Vec::new();
            for (n, area) in placing.iter().flat_map(|a| a.areas.iter().enumerate()) {
                let blocks: Vec<Location> = placing
                    .iter()
                    .flat_map(|a| &a.blocks)
                    .filter(|(l, at)| *at == n && area_of(l) == Some(n))
                    .map(|(l, _)| *l)
                    .collect();
                if blocks.is_empty() {
                    continue;
                }
                let mut text = TextBody::default();
                let before = free.len();
                let spacers = (cx.matched.spacers, cx.matched.behind);
                let owners = cx.text(&blocks, title, (slide_body, fonts), &mut text, &mut free);
                let away: Vec<Location> = cx.gathered.away.drain(..).collect();
                if text.is_empty() {
                    continue;
                }
                let own = &free[before..];
                let pictures = in_areas.iter().filter(|(at, ..)| *at == n);
                let laid: Vec<Location> = pictures
                    .clone()
                    .filter(|(.., free)| *free)
                    .map(|(_, l, _)| *l)
                    .chain(
                        own.iter()
                            .filter(|f| !cx.holds_text(f))
                            .map(|f| f.location)
                            .filter(|l| {
                                !cx.matched.in_text.contains(l) && !cx.matched.beside.contains(l)
                            }),
                    )
                    .chain(title_in(Some(n)))
                    .collect();
                let lined = (cx.matched.spacers, cx.matched.behind) != spacers
                    || own.iter().any(Free::under_text);
                cx.report_rooms(lined);
                parts.push(Part {
                    area: n,
                    owners,
                    elsewhere: away
                        .into_iter()
                        .chain(pictures.map(|(_, l, _)| *l))
                        .chain(
                            with_images
                                .iter()
                                .filter(|l| area_of(l) == Some(n))
                                .copied(),
                        )
                        .chain(laid.iter().copied())
                        .filter(|l| !cx.matched.beside.contains(l))
                        .collect(),
                    laid,
                    lined,
                });
                out.areas.push(AreaText {
                    name: area.name.to_string(),
                    // Found once every step is made, below.
                    placeholder: None,
                    frame: body_frame,
                    moved: true,
                    body: text,
                });
            }
            // The slide's pictures above the boxes of a grid that holds them,
            // or its table, whose cells' fill would cover them.
            if free[pictures..].iter().any(|f| match f.kind {
                FreeKind::Cells(_) => true,
                FreeKind::Table(..) => over_cells,
                _ => false,
            }) {
                free.rotate_left(pictures);
            }
            let notes = cx.notes(note_elements, &notes_of, notes_font.as_deref());
            if !notes.is_empty() {
                out.notes = Some(notes);
            }
            // What leaves the body, whose boxes are not its text's; what
            // stands in the margin takes none of its room.
            let elsewhere = placed
                .into_iter()
                .filter(|l| !in_areas.iter().any(|(_, at, _)| at == l))
                .chain(title.filter(|_| titled.is_none()))
                .chain(away)
                .chain(with_images.iter().filter(|l| area_of(l).is_none()).copied())
                .chain(laid.iter().copied())
                .filter(|l| !cx.matched.beside.contains(l))
                .collect();
            deck_slides.push(Draft {
                out,
                title: title_block.map(|block| block.location),
                title_owners,
                pictured,
                captions,
                elsewhere,
                free,
                laid,
                lined,
                areas: parts,
                body_frame,
                title_in: titled
                    .map(|_| (moved_title, title.filter(|_| titled.is_some_and(|t| t.2)))),
                own_title: title,
                title_frame: moved_title
                    .or_else(|| deck_layout.and_then(|l| l.frame(&PlaceholderKind::Title)))
                    .or(own_frames.map(|[title, _]| *title))
                    .unwrap_or_else(|| default_frame(size, &PlaceholderKind::Title)),
                owners,
                fitting: Fitting::of(
                    props,
                    &styled.root.style,
                    cx.blocks.get(&slide.start).map(|b| &b.style),
                ),
                span: slide.span,
                group: index,
                step: cx.slide.step.as_ref().map_or(0, |step| step.number),
                text: body_text(slide_body),
            });
        }
        cx.slide.step = None;
        // The placeholder of each area on the slide's layout, or, on a
        // template's that lacks it, a text box where the area is.
        if let Some(areas) = placing {
            let drafts = &mut deck_slides[last_slide..];
            let flows = sheet_layout.is_some_and(|l| l.area("body").is_some())
                || drafts.iter().any(|d| d.out.body.is_some());
            let on = template
                .as_ref()
                .and_then(|(_, read)| Some((&**read, read.layouts.get(layout)?)));
            let places = area_places(on, deck_layout, sheet_layout, flows);
            let mut reported = HashSet::new();
            for draft in drafts {
                for (text, part) in draft.out.areas.iter_mut().zip(&draft.areas) {
                    if let Some((placeholder, frame)) = places.get(&text.name) {
                        text.placeholder = Some(placeholder.clone());
                        text.frame = *frame;
                        text.moved = false;
                        continue;
                    }
                    if let Some(frame) = sheet_layout.and_then(|l| area_frame(l, &text.name, size))
                    {
                        text.frame = frame;
                    }
                    if reported.insert(part.area)
                        && let Some((block, _)) =
                            areas.blocks.iter().find(|(_, area)| *area == part.area)
                    {
                        let span = cx.blocks.get(block).map_or(slide.span, |b| b.span);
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
            }
        }
        // So are those of an aligned slide, whose content stands where its
        // last step sets it (SPEC §11.3, D-1634-1).
        let aligned = slide.steps > 1 && slide.aligns();
        // And of one a step of which restyles ruled lines.
        let ruled = !cx.matched.relined.is_empty();
        if std::mem::take(&mut cx.slide.changes) || aligned || ruled {
            changed.insert(index);
        }
    }
    if left_out {
        carried.clear();
    }
    // Notes after the last slide go with it: with each slide its steps
    // split into. Where no slide holds anything, they go on a slide of
    // their own, blank but for them, rather than nowhere (#921).
    if !carried.is_empty()
        && deck_slides.is_empty()
        && let Some((index, slide)) = notes_from
    {
        // On the layout the slide asked for.
        let layout = layout_of(slide.layout.as_ref());
        deck_slides.push(Draft {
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
            body_frame: layouts
                .get(layout)
                .and_then(|l| l.frame(&PlaceholderKind::Body))
                .or(frames.first().map(|[_, body]| *body))
                .unwrap_or_else(|| default_body(size)),
            title_in: None,
            own_title: None,
            title_frame: frames.first().map_or_else(
                || default_frame(size, &PlaceholderKind::Title),
                |[title, _]| *title,
            ),
            owners: Vec::new(),
            fitting: Fitting::of(props, &styled.root.style, None),
            span: slide.span,
            group: index,
            step: 0,
            text: body_text(&master.body),
        });
        last_slide = 0;
    }
    if !carried.is_empty() {
        for made in &mut deck_slides[last_slide..] {
            let more = cx.notes(note_elements, &carried, notes_font.as_deref());
            made.out
                .notes
                .get_or_insert_with(TextBody::default)
                .paragraphs
                .extend(more.paragraphs);
        }
    }

    // Free content goes where Folio's layout of the slides puts it
    // (D-92-2): the build is laid out only when a slide has some.
    // A table's cells too, whose boxes size its tracks.
    let wanted: HashSet<Location> = deck_slides
        .iter()
        .flat_map(|made| made.free.iter())
        .flat_map(Free::placed_at)
        .collect();
    // And the blocks of the body's paragraphs, which measure whether the
    // body fits its placeholder (SPEC §11.3): only where they are.
    let measured: HashSet<Location> = deck_slides.iter().flat_map(Draft::measured).collect();
    // The nodes of the inline boxes drawn as shapes (SPEC §7.2).
    let inline_wanted: HashSet<SourceRef> = deck_slides
        .iter()
        .flat_map(|made| made.free.iter())
        .filter_map(|f| match &f.kind {
            FreeKind::Inline(boxed) | FreeKind::OverInline(boxed) => Some(boxed.source),
            _ => None,
        })
        .collect();
    // How far down layout moves the content of each aligned slide, by its
    // index, where it has several, its step, and its area where not `body`,
    // in EMU on the slide.
    let mut moves: HashMap<(usize, u32, Option<usize>), i64> = HashMap::new();
    let mut note_moves = |pages: &folio_core::layout::Pages, only: Option<(usize, u32)>| {
        for aligned in &pages.aligned {
            let Some(group) = slides.slides.iter().position(|s| s.start == aligned.slide) else {
                continue;
            };
            let step = match only {
                None => 0,
                Some((of, step)) if of == group => step,
                Some(_) => continue,
            };
            // A row at the top (`align-areas: start`) is where Folio's own
            // placeholders set it; a template's may set each text elsewhere.
            let areas = slides.slides[group].areas.as_deref();
            let at = areas.zip(aligned.area.as_ref());
            let placed = at.and_then(|(set, name)| set.areas.iter().find(|a| a.name == *name));
            if placed.is_some_and(|a| a.align == AlignContent::Start) && !on_template {
                continue;
            }
            let moved = (aligned.moved.to_pt() * EMU_PER_PT * scale.1).round() as i64;
            let area = aligned.area.as_ref().and_then(|name| {
                let areas = slides.slides[group].areas.as_deref()?;
                let area = areas.areas.iter().position(|a| a.name == *name)?;
                (Some(area) != areas.body()).then_some(area)
            });
            moves.insert((group, step, area), moved);
        }
    };
    let mut marks = Marks {
        markers: &cx.measuring.markers,
        led: HashSet::new(),
        footed: HashSet::new(),
        columned: HashSet::new(),
    };
    marks.add(&collected.root, props);
    let (mut boxes, mut extents, inline) = match wanted.is_empty() && measured.is_empty() {
        true => Default::default(),
        false => {
            // The last layout pass of the page-number fixpoint, which lays
            // the build out for measurement and reports nothing (SPEC
            // §2.3); the PPTX build itself reports no layout warnings.
            let settled = folio_core::pipeline::settle(db, build).clone();
            // A sample's build keeps its sample (SPEC §10.6).
            let pass = build.pass_of(db, settled);
            folio_core::layout::pages(db, pass)
                .as_ref()
                .map(|pages| {
                    note_moves(pages, None);
                    let raised = raised(db, pass);
                    let (boxes, extents) = boxes(pages, &wanted, &measured, &marks, &raised, scale);
                    let inline = match inline_wanted.is_empty() {
                        true => InlineParts::new(),
                        false => inline_parts(pages, &inline_wanted, scale),
                    };
                    (boxes, extents, inline)
                })
                .unwrap_or_default()
        }
    };
    // The drawings written as shapes, as the same layout pass resolved
    // them (SPEC §9.4).
    let natives: Vec<Location> = deck_slides
        .iter()
        .flat_map(|made| made.free.iter())
        .flat_map(|f| match &f.kind {
            FreeKind::Native(_) => vec![f.location],
            FreeKind::Dynamic(dynamic) => dynamic.drawings.iter().copied().collect(),
            _ => Vec::new(),
        })
        .collect();
    let mut drawings: Drawings = match natives.is_empty() {
        true => Drawings::new(),
        false => {
            let settled = folio_core::pipeline::settle(db, build).clone();
            let pass = build.pass_of(db, settled);
            natives
                .iter()
                .filter_map(|l| {
                    let drawing = folio_core::layout::placed_drawing(db, pass, *l)?;
                    Some(((*l, 0), drawing.clone()))
                })
                .collect()
        }
    };
    // Text that starts with another block on another step stands where that
    // step's pages set it: the build's own layout sets the blocks one below
    // the other (D-1969-1).
    if !on_template {
        let mut starts: HashMap<(usize, Option<usize>), Location> = HashMap::new();
        for made in &deck_slides {
            for (area, owners, _) in made.parts() {
                if let Some(first) = owners.first()
                    && starts.entry((made.group, area)).or_insert(*first) != first
                {
                    changed.insert(made.group);
                }
            }
        }
    }
    // The slides a step of which changes a drawing on them place their
    // free content from the step's pages as PDF shows them, and write their
    // native drawings as the step's build resolves them (SPEC §10.4,
    // #1262, #1269): what the step leaves out is not there, what it hides
    // is left out of the pictures with its space kept, and its alerts and
    // `:step` rules apply. Only those slides' steps are laid out.
    let mut step_boxes: HashMap<(usize, u32), Boxes> = HashMap::new();
    let mut step_inline: HashMap<(usize, u32), InlineParts> = HashMap::new();
    // And their text's blocks, so that each step's body starts below that
    // step's own pictures (D-907-1, #1274).
    let mut step_extents: HashMap<(usize, u32), Extents> = HashMap::new();
    if deck_slides
        .iter()
        .any(|made| made.step != 0 && changed.contains(&made.group))
    {
        let settled = folio_core::pipeline::settle(db, build).clone();
        let pass = build.pass_of(db, settled);
        let plain = folio_core::layout::pages(db, pass).as_ref();
        let steps = deck_slides.iter().filter(|m| changed.contains(&m.group));
        let steps: BTreeSet<u32> = steps.map(|m| m.step).collect();
        for &step in steps.iter().filter(|&&step| step != 0) {
            folio_core::layout::check_fitted_step(db, pass, step);
        }
        for made in deck_slides
            .iter()
            .filter(|made| made.step != 0 && changed.contains(&made.group))
        {
            let wanted: HashSet<Location> = made.free.iter().flat_map(Free::placed_at).collect();
            // Where the step cannot be laid out, the slide keeps the
            // build's own layout.
            let (Some(plain), Some(pages)) = (
                plain,
                folio_core::layout::slide_step_pages(db, pass, made.group, made.step),
            ) else {
                continue;
            };
            let mut on = plain.clone();
            on.pages = pages.into_iter().collect();
            let wanted_extents: HashSet<Location> = made.measured().collect();
            step_boxes.insert(
                (made.group, made.step),
                self::boxes(&on, &wanted, &HashSet::new(), &marks, &Raised::new(), scale).0,
            );
            // And the inline boxes on the step's pages, all of them this
            // slide's.
            if !inline_wanted.is_empty() {
                step_inline.insert(
                    (made.group, made.step),
                    inline_parts(&on, &inline_wanted, scale),
                );
            }
            // Measured on the step build's own pages, before what the
            // step hides is left out of them: a picture it hides keeps its
            // space there, as on its PDF step page.
            let at = pass.base(db).with_step(db, made.step);
            if let Some(laid) = folio_core::layout::pages(db, at).as_ref() {
                note_moves(laid, Some((made.group, made.step)));
                let measured: HashSet<Location> =
                    wanted.iter().chain(&wanted_extents).copied().collect();
                let raised = raised(db, at);
                step_extents.insert(
                    (made.group, made.step),
                    self::boxes(laid, &HashSet::new(), &measured, &marks, &raised, scale).1,
                );
            }
            let stepped = build.base(db).with_step(db, made.step);
            if let Some(step_text) = collect_text(db, stepped).as_ref() {
                let natives = made.free.iter().flat_map(|f| match &f.kind {
                    FreeKind::Native(_) => vec![f.location],
                    FreeKind::Dynamic(dynamic) => dynamic.drawings.iter().copied().collect(),
                    _ => Vec::new(),
                });
                for location in natives {
                    if let (Some(drawing), Some(plain)) = (
                        folio_core::layout::placed_drawing(db, stepped, location),
                        drawings.get(&(location, 0)),
                    ) {
                        let drawing = with_paragraphs_of(drawing, step_text, plain, collected);
                        drawings.insert((location, made.step), std::sync::Arc::new(drawing));
                    }
                }
            }
        }
    }
    // How the lines of each block stand in Folio's layout, for what a deck
    // sets by them in PowerPoint (SPEC §7.2, §11.3): on a template, only
    // where shapes stand on lines or layout places anything beside text.
    let mut line_sets: HashMap<Location, LineSet> = {
        // The spaces between paragraphs, which a template sets itself, are
        // measured between those lines (#1960).
        let lined = |made: &Draft| {
            made.lined || made.areas.iter().any(|part| part.lined) || !made.free.is_empty()
        };
        let wanted = !on_template || deck_slides.iter().any(lined);
        let settled = wanted.then(|| folio_core::pipeline::settle(db, build).clone());
        let set = settled.and_then(|s| {
            let pass = build.pass_of(db, s);
            let lines = folio_core::layout::lines(db, pass).as_ref()?;
            Some((lines, folio_core::text::text(db, pass).as_ref()?))
        });
        set.map_or_else(HashMap::new, |(lines, text)| {
            line_sets_of(&cx, (lines, text), scale, on_template)
        })
    };
    // PowerPoint sets text in a placeholder across it, but for the padding
    // of a box drawn behind it: not for what layout leaves beside a block
    // without one.
    for made in deck_slides
        .iter()
        .filter(|made| !on_template && !made.lined)
    {
        let body = made.out.body.iter().map(|body| (body, made.body_frame));
        let body = body.map(|(body, frame)| (body, frame, &made.owners));
        let areas = made.out.areas.iter().zip(&made.areas);
        let areas = areas.filter(|(_, part)| !part.lined);
        let areas = areas.map(|(area, part)| (&area.body, area.frame, &part.owners));
        for (text, frame, owners) in body.chain(areas) {
            if text.columns.is_some() || text.paragraphs.len() != owners.len() {
                continue;
            }
            for (paragraph, owner) in text.paragraphs.iter().zip(owners) {
                if paragraph.level > 0 || paragraph.hang.is_some() {
                    continue;
                }
                let sides = 2 * INSET_X + paragraph.inset.0 + paragraph.inset.1;
                let width = (frame.width - sides) as f64 / EMU_PER_PT / scale.0;
                if let Some(set) = line_sets.get_mut(owner) {
                    set.slot = set.slot.max(width);
                }
            }
        }
    }
    // Text that PowerPoint breaks into more lines than layout does keeps its
    // height beside what layout places, which it would run into: on every
    // step alike.
    let placed: HashSet<usize> = deck_slides
        .iter()
        .filter(|made| {
            made.free
                .iter()
                .any(|f| !matches!(f.kind, FreeKind::Inline(_)))
        })
        .map(|made| made.group)
        .collect();
    let beside: HashSet<Location> = deck_slides
        .iter()
        .filter(|made| placed.contains(&made.group))
        .flat_map(|made| {
            let groups = made.free.iter().filter_map(|f| match &f.kind {
                FreeKind::Group(group) => Some(group.owners()),
                _ => None,
            });
            let groups = groups.flatten();
            made.blocks()
                .copied()
                .chain(made.cell_owners())
                .chain(groups)
        })
        .collect();
    for owner in &beside {
        if let Some(set) = line_sets.get_mut(owner)
            // Not in columns, whose lines are broken at another width.
            && (extents.first_lines.get(owner)).is_some_and(|f| set.count(f) == set.heights.len())
        {
            set.keep_height();
        }
    }
    // A slide taller than its page, whose pictures would run past its foot.
    let shift = |style: &ComputedStyle| match grid::alignment(props, style) {
        Some(folio_ooxml::deck::Align::Center) => 0.5,
        Some(folio_ooxml::deck::Align::End) => 1.0,
        _ => 0.0,
    };
    let before = |picture: Location| {
        let block = cx.blocks.get(&picture);
        block.map_or(0.0, |block| shift(&block.style))
    };
    let in_lines = |extents: &Extents| tall::in_lines(&collected.paragraphs, extents, shift);
    let smaller = tall::fit_pictures(
        &deck_slides,
        scale,
        (&mut boxes, &mut extents),
        (&mut step_boxes, &mut step_extents),
        (&cx.matched.in_text, &cx.measuring.opened),
        (before, in_lines, |text, opens| {
            let block = cx.blocks.get(&text);
            let leading = block.map_or(0, |b| leading_of(cx.render.exporter.fonts, props, b));
            let half = if opens { 0 } else { leading / 2 };
            half + line_sets.get(&text).map_or(0, LineSet::lower)
        }),
        |texts| {
            most_percent(
                texts
                    .iter()
                    .filter_map(|l| line_sets.get(l))
                    .map(|s| s.percent),
            )
        },
    );
    // Their drawings are drawn again at that size, their text at its own.
    refit::redraw(
        db,
        build,
        &smaller.pictures,
        (&mut boxes, &mut step_boxes),
        &before,
    );
    // The text shrunk with them, as PowerPoint sets it then.
    let laid_for = smaller.text;
    let mut shrunk_blocks: HashMap<Location, f64> = HashMap::new();
    for made in &deck_slides {
        let Some(&tall::LaidFor::Shrunk(shrunk)) = laid_for.get(&made.group) else {
            continue;
        };
        let width = (made.body_frame.width - 2 * INSET_X) as f64 / scale.0;
        for owner in &made.owners {
            let percent = line_sets.get(owner).map_or(SINGLE, |set| set.percent);
            let share = tall::height_share(shrunk, percent);
            if shrunk_blocks.insert(*owner, share).is_some() {
                continue;
            }
            let Some(set) = line_sets.get_mut(owner) else {
                continue;
            };
            let every = std::iter::once(&mut extents).chain(step_extents.values_mut());
            let mut laid = every.filter_map(|e| {
                let own = e.boxes.get(owner)?.first()?.1.width;
                Some((own, e.first_lines.get_mut(owner)?))
            });
            let Some((own, first)) = laid.next() else {
                continue;
            };
            let reach = set.shrink(shrunk, width.min(own as f64));
            first.reach = reach;
            laid.for_each(|(_, first)| first.reach = reach);
        }
    }
    for (location, group, share) in smaller.pictures {
        // A drawing written as shapes is its picture here; the box of a
        // missing image is made smaller, its words at their own size.
        let drafts = deck_slides.iter_mut().filter(|made| made.group == group);
        for item in drafts.flat_map(|made| &mut made.free) {
            if item.location == location
                && let FreeKind::Native(native) = &mut item.kind
            {
                if native.missing.is_some() {
                    native.share = share;
                    continue;
                }
                item.kind = FreeKind::Laid {
                    alt: native.alt.clone(),
                    provenance: native.id,
                    math: None,
                };
            }
        }
        let span = cx.blocks.get(&location).map_or_else(
            || {
                slides
                    .slides
                    .get(group)
                    .map_or(Span::detached(), |s| s.span)
            },
            |block| block.span,
        );
        let element = cx.element_name(location).unwrap_or_default();
        let at = cx.id(span, location);
        cx.report.direct.push(folio_ooxml::docx::Direct {
            property: "width".to_owned(),
            element,
            reason: folio_ooxml::report::DirectReason::FittedToSlide,
            at,
        });
    }
    // Drawings written as shapes whose animation plays a flipbook show
    // its state at `from` before its start (SPEC §10.3).
    // A change of one of those drawings splits its slide, so that the
    // flipbook's split slides start there.
    let flipbooks = flipbook::before_planning(db, build, &deck_slides, &mut drawings);
    // The boxes behind text that is on another slide or page than they are.
    let mut left_boxes: Vec<Location> = Vec::new();
    // The dynamic elements the deck is to play, by their slides,
    // and what their states restyle (SPEC §10.5).
    let played = build.played(db).clone();
    let playing: Vec<(usize, Location)> = match &played {
        None => Vec::new(),
        Some(played) => folio_core::runtime::sites(db, build)
            .into_iter()
            .map(|site| (site.slide, site.element.location))
            .filter(|(_, at)| played.plays.contains(at))
            .collect(),
    };
    let restyled = folio_core::runtime::restyled_by(db, build);
    let mut unplayed = Unplayed::default();
    let mut fitted = Vec::with_capacity(deck_slides.len());
    let mut groups = Vec::new();
    // What the step planner made of each slide's steps, for the animation
    // coverage (#127).
    let mut plannings = Vec::new();
    // The steps each slide the planner joined shows, and each slide of a
    // split one, by its index.
    let mut shown: HashMap<usize, std::ops::RangeInclusive<u32>> = HashMap::new();
    // How much shorter PowerPoint sets each block's lines than Folio does:
    // its single spacing is about 1.2 times the font's size, where Folio's
    // lines are as tall as their text and `leading` apart (D-1432-1). Not
    // where its lines are given layout's distance (D-1960-1).
    let tighter: HashMap<Location, f64> = deck_slides
        .iter()
        .flat_map(|made| made.blocks().copied().chain(made.cell_owners()))
        .filter_map(|owner| {
            let block = cx.blocks.get(&owner)?;
            let length = |name: &str| match block.style.value(props, props.builtin(name)) {
                Some(Value::Length(l)) => Some(l.to_pt()),
                _ => None,
            };
            let size = length("font-size")?;
            let line =
                folio_core::layout::text_line_box(cx.render.exporter.fonts, &block.style, props);
            let single = 1.2 * size;
            let pitch = match line.set {
                Some(_) => line.height().to_pt(),
                None => single + line.leading.to_pt().max(0.0),
            };
            (single > 0.0 && pitch > 0.0).then(|| (owner, single / pitch))
        })
        .collect();
    // How tall a line of each block is in PowerPoint's single spacing.
    let singles: HashMap<Location, i64> = tighter
        .keys()
        .filter_map(|owner| {
            let block = cx.blocks.get(owner)?;
            match block.style.value(props, props.builtin("font-size")) {
                Some(Value::Length(size)) => Some((*owner, emu(*size * 1.2))),
                _ => None,
            }
        })
        .collect();
    // The leading of each block's lines, which Folio sets half above and
    // half below each and PowerPoint's single spacing leaves out: part of
    // the space between two blocks.
    let leadings: HashMap<Location, i64> = deck_slides
        .iter()
        .flat_map(|made| made.blocks().copied().chain(made.grouped_owners()))
        .filter_map(|owner| {
            let leading =
                leading_of(cx.render.exporter.fonts, props, cx.blocks.get(&owner)?) as f64;
            let share = shrunk_blocks.get(&owner).copied().unwrap_or(1.0);
            Some((owner, (leading * share).round() as i64))
        })
        .collect();
    // Where the text of each block stands in its box.
    let insides: HashMap<Location, Inside> = deck_slides
        .iter()
        .flat_map(|made| made.blocks().copied().chain(made.grouped_owners()))
        .flat_map(|owner| std::iter::once(owner).chain(cx.measuring.boxed_in.get(&owner).copied()))
        .filter_map(|at| {
            let block = cx.blocks.get(&at)?;
            let pitch = pitch_of(cx.render.exporter.fonts, props, block);
            let inside = Inside::of(props, block, cx.matched.around.contains(&at), pitch);
            Some((at, inside))
        })
        .collect();
    let inner = inner_extents(&extents, &insides);
    // Where the content of each page starts.
    let mut tops: HashMap<usize, i64> = HashMap::new();
    for (page, f) in extents.values().flatten() {
        let top = tops.entry(*page).or_insert(f.y);
        *top = f.y.min(*top);
    }
    // And that of each area of a slide, by the blocks of its text: an area
    // starts as a page does (D-1977-1).
    let mut area_tops: HashMap<(Location, usize), i64> = HashMap::new();
    for made in &deck_slides {
        let by_areas = slides.slides.get(made.group);
        if by_areas.is_none_or(|slide| slide.areas.is_none()) {
            continue;
        }
        let body = (&made.owners, &made.elsewhere);
        let areas = made
            .areas
            .iter()
            .map(|part| (&part.owners, &part.elsewhere));
        for (owners, elsewhere) in std::iter::once(body).chain(areas) {
            let mut firsts: HashMap<usize, i64> = HashMap::new();
            let blocks = owners.iter().chain(elsewhere);
            for (page, f) in blocks.filter_map(|l| extents.get(l)).flatten() {
                let top = firsts.entry(*page).or_insert(f.y);
                *top = f.y.min(*top);
            }
            for owner in owners {
                area_tops.extend(firsts.iter().map(|(page, top)| ((*owner, *page), *top)));
            }
        }
    }
    let step_inner: HashMap<(usize, u32), Extents> = step_extents
        .iter()
        .map(|(at, extents)| (*at, inner_extents(extents, &insides)))
        .collect();
    // The blocks of each text on any step, and what leaves it, by its slide
    // and its area; the space layout keeps above each block, and the sides
    // of each text, alike on every step.
    let mut whole: BTreeMap<(usize, Option<usize>), [Vec<Location>; 2]> = BTreeMap::new();
    // The blocks whose text is aligned.
    let mut aligned_text: HashSet<Location> = HashSet::new();
    for made in &deck_slides {
        let areas = made.areas.iter().zip(&made.out.areas);
        let texts = areas.map(|(part, text)| {
            (
                Some(part.area),
                &part.owners,
                &part.elsewhere,
                Some(&text.body),
            )
        });
        let body = (None, &made.owners, &made.elsewhere, made.out.body.as_ref());
        for (area, owners, elsewhere, text) in std::iter::once(body).chain(texts) {
            let paragraphs = text.map_or(&[][..], |t| &t.paragraphs);
            for (paragraph, owner) in paragraphs.iter().zip(owners) {
                if paragraph.align.is_some() {
                    aligned_text.insert(*owner);
                }
            }
            let of = whole.entry((made.group, area)).or_default();
            for (of, more) in of.iter_mut().zip([owners, elsewhere]) {
                for location in more {
                    if !of.contains(location) {
                        of.push(*location);
                    }
                }
            }
        }
    }
    // How far in from its list the text of each block with hanging markers
    // stands: as its box does, and what `inner` leaves out of that.
    let list_insets: HashMap<Location, i64> = cx
        .matched
        .list_insets
        .iter()
        .filter_map(|(owner, inset)| {
            let left = |extents: &Extents| Some(extents.get(owner)?.first()?.1.x);
            Some((*owner, inset + left(&inner)? - left(&extents)?))
        })
        .collect();
    let mut spaces: HashMap<Location, i64> = HashMap::new();
    let mut sides: HashMap<(usize, Option<usize>), (i64, i64)> = HashMap::new();
    for (at, [owners, elsewhere]) in &whole {
        // Folio does not know how far apart a template sets paragraphs, and
        // leaves them to it.
        if !on_template {
            spaces.extend(natural_spaces(
                owners, elsewhere, &inner, &leadings, &line_sets,
            ));
        }
        let x = |v: i64| (v as f64 * scale.0).round() as i64;
        let across = owners.iter().filter_map(|owner| {
            let around = cx.measuring.boxed_in.get(owner).unwrap_or(owner);
            let (_, f) = inner.get(around)?.first()?;
            // PowerPoint may set a line a little wider than Folio does,
            // which a box as wide as its text would break.
            let right = match cx.measuring.fitted.contains(around) && !aligned_text.contains(owner)
            {
                true => size.0,
                false => x(f.x + f.width),
            };
            // A text that is only a list starts where the list does, so that
            // its markers are inside the frame and its items as far in as
            // the slide master's levels (#1896).
            let list = list_insets.get(owner).zip(inner.get(owner)?.first());
            let left = list.map_or(f.x, |(inset, (_, own))| f.x.min(own.x - inset));
            Some((x(left), right))
        });
        if let Some(of) = across.reduce(|(a, b), (c, d)| (a.min(c), b.max(d))) {
            sides.insert(*at, of);
        }
    }
    // Text that shapes stand on or behind, or that content layout places is
    // beside, keeps layout's places, the room of the figures between it with
    // them.
    let placed = |made: &&Draft| made.lined || !made.laid.is_empty();
    for made in deck_slides.iter().filter(placed) {
        vacated.retain(|l| !made.elsewhere.contains(l));
    }
    let measured = Measured {
        extents: &inner,
        opened: &cx.measuring.opened,
        natural: on_template,
        tighter: &tighter,
        singles: &singles,
        leadings: &leadings,
        tops: &tops,
        area_tops: &area_tops,
        exact: &[],
        line_sets: &line_sets,
        scale: scale.1,
        keep_room: true,
        spaces: (!on_template).then_some(&spaces),
        vacated: &vacated,
        boxed_in: &cx.measuring.boxed_in,
        list_insets: &list_insets,
        fitted: &cx.measuring.fitted,
    };
    // The lines and the paragraphs of a title as far apart as layout sets
    // them (#2014).
    let title_sizes: Vec<Option<u32>> = std::iter::once(master.title.size)
        .chain(others.iter().map(|(_, m)| m.title.size))
        .collect();
    if !on_template {
        let above = title_spaces(&deck_slides, &extents, &line_sets, &title_sizes, |owner| {
            let block = cx.blocks.get(&owner)?;
            let leading = leading_of(cx.render.exporter.fonts, props, block);
            let pitch = pitch_of(cx.render.exporter.fonts, props, block);
            Some((Inside::of(props, block, false, pitch), leading))
        });
        for (made, spaces) in deck_slides.iter_mut().zip(above) {
            let size = made.title_size(&title_sizes);
            let paragraphs = made.out.title.iter_mut().flat_map(|t| &mut t.paragraphs);
            for ((paragraph, owner), space) in paragraphs.zip(&made.title_owners).zip(spaces) {
                paragraph.own_space = space.map(|space| rounded_space(space, scale));
                let set = line_sets.get(owner).map(|set| set.resized(size));
                let percent = set.map(|set| set.percent);
                paragraph.line_percent = percent.filter(|percent| *percent != SINGLE);
            }
        }
    }
    // The slides whose text PowerPoint's own anchor would not set where
    // layout does on every step: those that place content beside their text
    // on any step, and those whose steps hold different paragraphs. Each
    // with its area, `None` for the body.
    let mut uneven: HashSet<(usize, Option<usize>)> = deck_slides
        .iter()
        .flat_map(|made| {
            let beside = made.parts().filter(|(.., beside)| *beside);
            beside.map(|(area, ..)| (made.group, area))
        })
        .collect();
    // A step that shows none of a text sets none of it elsewhere.
    let mut texts: HashMap<(usize, Option<usize>), &[Location]> = HashMap::new();
    for made in &deck_slides {
        for (area, owners, _) in made.parts().filter(|(_, owners, _)| !owners.is_empty()) {
            if *texts.entry((made.group, area)).or_insert(owners) != owners {
                uneven.insert((made.group, area));
            }
        }
    }
    // And those whose areas start at one height (`align-areas`, D-2059-1),
    // where PowerPoint, or a template's placeholders, would align each by
    // itself.
    for made in &deck_slides {
        let Some(areas) = slides.slides.get(made.group).and_then(|s| s.areas.as_ref()) else {
            continue;
        };
        for (n, _) in areas
            .areas
            .iter()
            .enumerate()
            .filter(|(n, _)| areas.in_row(*n))
        {
            uneven.insert((made.group, (Some(n) != areas.body()).then_some(n)));
        }
    }
    // The slides whose text stands where layout aligns it, for the export
    // report.
    let mut fixed: Vec<&Slide> = Vec::new();
    // The grids written as shapes already warned of as too tall.
    let mut overflowing: HashSet<Span> = HashSet::new();
    // The lines of the captions that stand under pictures in placeholders.
    let caption_lines = deck_slides
        .iter()
        .any(|made| !made.captions.is_empty())
        .then(|| {
            let settled = folio_core::pipeline::settle(db, build).clone();
            folio_core::layout::lines(db, build.pass_of(db, settled))
        });
    // Those too long for their places, already reported.
    let mut long_captions: HashSet<Location> = HashSet::new();
    // Where a template's placeholders set their text.
    let anchors = |slide: &DeckSlide, area: Option<usize>| {
        let (_, read) = template.as_ref()?;
        let idx = match area {
            Some(n) => Some(slide.areas.get(n)?.placeholder.as_ref()?.idx),
            None => None,
        };
        read.anchor(read.layouts.get(slide.layout)?, idx)
    };
    // The slides of one source slide's steps are fitted together.
    let mut drafts = deck_slides.into_iter().peekable();
    while let Some(first) = drafts.next() {
        let group = first.group;
        let made: Vec<Draft> = std::iter::once(first)
            .chain(std::iter::from_fn(|| drafts.next_if(|d| d.group == group)))
            .collect();
        let first = &made[0];
        // Its title's place is read from the first step that has one.
        let titled = (made.iter()).find(|d| d.out.title.is_some());
        let titled = titled.unwrap_or(first);
        let (moved_title, shared_title) = titled.title_in.unwrap_or_default();
        let title_at = titled.own_title;
        let title_size = titled.title_size(&title_sizes);
        // Text stands where layout sets it, but in its placeholder on a
        // template and beside the placeholder of a picture, which layout set
        // in the text.
        let beside_picture = (slides.slides.get(first.group))
            .is_some_and(|s| s.areas.is_none() && !s.pictures.is_empty())
            && layouts.get(first.out.layout).is_some_and(|l| {
                (l.placeholders.iter()).any(|p| p.kind == PlaceholderKind::Picture)
            });
        let alone = !on_template && !beside_picture;
        // A title at the top of its box stands where layout sets it
        // (D-1969-1); one its area's rule aligns stands where PowerPoint's
        // anchor puts it, as on a template, whose placeholder is its own.
        // One that layout sets below a picture, which leaves for its own
        // placeholder, stays in its own too.
        let below_picture = beside_picture
            && title_at
                .and_then(|title| extents.get(&title)?.first())
                .zip(slides.slides.get(group))
                .is_some_and(|((page, title), slide)| {
                    let pictures = slide.pictures.iter();
                    let boxes = pictures.filter_map(|p| extents.get(p)?.first());
                    boxes.into_iter().any(|(on, f)| (on, f.y) < (page, title.y))
                });
        let title_starts = !on_template
            && !below_picture
            && titled.out.title.as_ref().is_some_and(|title| {
                matches!(title.anchor, None | Some(folio_ooxml::deck::Anchor::Top))
            });
        let title_line = titled.title_owners.first().copied();
        let title_line = title_line.or(titled.title).filter(|_| title_starts);
        let title_owners = made.iter().flat_map(|made| &made.title_owners);
        let title_owners: Vec<Location> = title_owners.copied().collect();
        let (first_frame, title_frame, fitting, span, text) = (
            first.body_frame,
            titled.title_frame,
            first.fitting,
            first.span,
            first.text,
        );
        let mut frame = first_frame;
        let mut steps = Vec::new();
        // The body starts below the pictures above all its text, on every
        // step at the lowest place a step needs (D-907-1); on a slide whose
        // steps change a drawing, each step below its own pictures, as its
        // step page sets its text (#1274).
        let mut own_lifts: Vec<Option<Lift>> = Vec::new();
        // And each area's text, by its area: its step, its place among the
        // step's areas and its lift.
        let mut area_lifts: BTreeMap<usize, Vec<(usize, usize, Lift)>> = BTreeMap::new();
        let mut placed_areas: HashSet<usize> = HashSet::new();
        // Whether its text stands where layout aligns it, rather than as
        // PowerPoint anchors it.
        let mut placed_text = false;
        // Whether every step with a body has its own step layout.
        let mut stepped = true;
        // The element of each shape each step places, for the planner.
        let mut placements = Vec::new();
        // And the number of each step, its title and pictures, whether shapes
        // stand on its body's lines, and its areas' texts.
        let mut numbers = Vec::new();
        let mut step_lined: Vec<bool> = Vec::new();
        let mut step_laid: Vec<Vec<Location>> = Vec::new();
        let mut step_parts: Vec<Vec<Part>> = Vec::new();
        for made in made {
            let Draft {
                mut out,
                title,
                pictured,
                captions,
                mut free,
                body_frame,
                owners,
                elsewhere,
                laid,
                lined,
                areas,
                step,
                ..
            } = made;
            // A box layout sets on a later page of the slide, in part or
            // whole, has no place on the one slide PowerPoint has.
            let at = step_extents.get(&(group, step)).unwrap_or(&extents);
            let page = |l: Location| at.get(&l)?.first().map(|(page, _)| *page);
            let last_page = |l: Location| at.get(&l)?.last().map(|(page, _)| *page);
            let all = owners.iter().chain(areas.iter().flat_map(|a| &a.owners));
            let all = all.copied().chain(free.iter().map(|f| f.location));
            let first_page = all.filter_map(page).min();
            free.retain(|item| {
                let on = !matches!(item.kind, FreeKind::Backdrop(_))
                    || last_page(item.location).is_none_or(|p| Some(p) == first_page);
                if !on {
                    left_boxes.push(item.location);
                }
                on
            });
            for item in &free {
                let of = match &item.kind {
                    FreeKind::Group(grouped) => &grouped.ruled[..],
                    FreeKind::Backdrop(b) | FreeKind::Over(b) => &b.ruled[..],
                    _ => &[],
                };
                let whole = page(item.location);
                let cut = of.iter().filter(|r| last_page(r.location()) != whole);
                cx.report.lines_cut.extend(cut.map(ruled::Ruled::id));
            }
            // Text alone that layout sets on a later page than the title's
            // has no place below it.
            let below_title = |owners: &[Location]| {
                let text = owners.iter().filter_map(|o| page(*o)).min();
                title.and_then(page).is_none_or(|on| text == Some(on))
            };
            let mut own_lift = None;
            let align = slides
                .slides
                .get(group)
                .map_or(AlignContent::Start, |s| s.align_content);
            // The boxes of a grid's cells as they are.
            let outer = Measured {
                extents: step_extents.get(&(group, step)).unwrap_or(&extents),
                spaces: None,
                ..measured
            };
            let measured = match step_inner.get(&(group, step)) {
                Some(extents) => Measured {
                    extents,
                    ..measured
                },
                None => {
                    stepped &= out.body.is_none() && areas.is_empty();
                    measured
                }
            };
            // Where layout aligns the slide's content (SPEC §11.3,
            // D-1634-2): how far down it moves it.
            let moved_in = |area| {
                let moved = moves.get(&(group, step, area)).copied();
                moved.map(|moved| (moved, uneven.contains(&(group, area))))
            };
            let pad = |at: Location| match cx.blocks.get(&at) {
                Some(block) => Look::of(props, block, master_under).padding,
                None => [0; 4],
            };
            for span in grid::settle(&mut free, outer, scale, &pad) {
                if !overflowing.insert(span) {
                    continue;
                }
                grid_overflows(db, span);
            }
            if !on_template {
                for item in &mut free {
                    if let FreeKind::Group(grouped) = &mut item.kind {
                        grouped.space(item.location, measured, scale);
                    }
                }
            }
            if let Some(body) = &mut out.body {
                let part = Seat {
                    owners: &owners,
                    laid: &laid,
                    elsewhere: &elsewhere,
                    lined,
                    sides: sides.get(&(group, None)).copied(),
                    align,
                    moved: moved_in(None),
                    alone: alone && below_title(&owners),
                };
                own_lift = Some(part.set(body, body_frame, measured, scale));
                placed_text |= moved_in(None).is_some_and(|(_, uneven)| uneven);
            }
            for (n, (text, part)) in out.areas.iter_mut().zip(&areas).enumerate() {
                let align = slides
                    .slides
                    .get(group)
                    .and_then(|s| s.areas.as_ref()?.areas.get(part.area))
                    .map_or(AlignContent::Start, |a| a.align);
                let seat = Seat {
                    owners: &part.owners,
                    laid: &part.laid,
                    elsewhere: &part.elsewhere,
                    lined: part.lined,
                    sides: sides.get(&(group, Some(part.area))).copied(),
                    align,
                    moved: moved_in(Some(part.area)),
                    alone: alone && below_title(&part.owners),
                };
                let lift = seat.set(&mut text.body, text.frame, measured, scale);
                if seat.moved.is_some_and(|(_, uneven)| uneven) {
                    placed_areas.insert(part.area);
                }
                let lifts = area_lifts.entry(part.area).or_default();
                lifts.push((steps.len(), n, lift));
            }
            own_lifts.push(own_lift);
            let cells: Vec<Location> = free.iter().flat_map(Free::measured).collect();
            let mut placed = place(
                &mut out,
                free,
                body_frame,
                (&boxes, step_boxes.get(&(group, step))),
                (&drawings, step),
                match step_inline.get(&(group, step)) {
                    Some(parts) => (parts, None),
                    // The slide's page of the build's own layout.
                    None => (
                        &inline,
                        Some(
                            owners
                                .iter()
                                .chain(areas.iter().flat_map(|part| &part.owners))
                                .chain(&cells)
                                .find_map(|o| extents.get(o)?.first().map(|(page, _)| *page))
                                .unwrap_or(usize::MAX),
                        ),
                    ),
                },
                scale,
                &mut cx.render,
            );
            for caption in captions {
                placed.note(&out, Some(caption.location));
                let location = caption.location;
                let lines = |index: usize| {
                    let laid = caption_lines.and_then(|l| l.as_ref())?;
                    let text = &collected.paragraphs.get(index)?.paragraph.text;
                    Some((text.as_str(), &**laid.paragraphs.get(index)?))
                };
                if let Some(ratio) = caption.set(&mut out, lines, fitting)
                    && long_captions.insert(location)
                {
                    report_long_caption(db, ratio, fitting, span);
                }
                placed.note(&out, None);
            }
            placements.push(placed);
            numbers.push((step, title, pictured));
            step_lined.push(lined);
            step_laid.push(laid);
            steps.push((out, owners, elsewhere));
            step_parts.push(areas);
        }
        let lifts: Vec<Lift> = own_lifts.iter().flatten().copied().collect();
        // The highest of what must stand clear of the title: a lifted body,
        // on any step, and where its text starts.
        let mut highest: Option<i64> = None;
        let mut text_top: Option<i64> = None;
        if let Some(lifted) = lowest(&lifts) {
            for ((out, ..), own) in steps.iter_mut().zip(&own_lifts) {
                if let Some(own) = own {
                    out.body_frame = own.frame(stepped, lifted);
                }
            }
            // Fitted to the smallest frame a step gives its body.
            frame = steps
                .iter()
                .filter(|(out, ..)| out.body.is_some())
                .map(|(out, ..)| out.body_frame.unwrap_or(first_frame))
                .max_by_key(|f| f.y)
                .unwrap_or(lifted);
            // The title clear of the highest body a step has, on every
            // step alike, so that the steps still look like one slide.
            // Not a title beside the body.
            if across(text_across(title_frame), text_across(first_frame)) {
                let bodies = || steps.iter().filter(|(out, ..)| out.body.is_some());
                // Its box starts higher by what its first line has above its
                // text, which shows nothing.
                let top = |own: Frame, owners: &[Location]| {
                    let set = owners.first().and_then(|owner| line_sets.get(owner));
                    let set = set.filter(|_| !on_template);
                    own.y + (set.map_or(0, LineSet::blank) as f64 * scale.1) as i64
                };
                // In its placeholder, its text, as its box may reach into
                // the title's.
                highest = bodies()
                    .map(|(out, owners, _)| match out.body_frame {
                        Some(own) => top(own, owners),
                        None => first_frame.y + INSET_Y,
                    })
                    .min();
                text_top = bodies()
                    .map(|(out, owners, _)| match out.body_frame {
                        Some(own) => top(own, owners) + INSET_Y,
                        None => first_frame.y + INSET_Y,
                    })
                    .min();
            }
        }
        // And what layout sets below the title, which stands where layout
        // sets it while the title stands where the master does.
        let y = |v: i64| (v as f64 * scale.1).round() as i64;
        let laid_title = title_at
            .and_then(|title| extents.get(&title)?.first().copied())
            .map(|(_, f)| (y(f.y + f.height), y(f.height)));
        let below = laid_title.map_or(title_frame.y + 1, |(foot, _)| foot - TEXT_SLACK);
        let shapes = steps
            .iter()
            .flat_map(|(out, ..)| out.shapes.iter().chain(&out.behind))
            .map(native::frame_of)
            .filter(|f| across(text_across(title_frame), *f) && f.y >= below)
            .map(|f| f.y)
            .min();
        let next = shapes.into_iter().chain(text_top).min();
        let highest = shapes.into_iter().chain(highest).min();
        // Its lines, the first on layout's baseline.
        let set_title = title_line.and_then(|title| {
            let (page, top, foot) = measured.title_lines(title, title_size)?;
            // Down to the foot of its last paragraph on any step.
            let feet = title_owners
                .iter()
                .filter_map(|owner| measured.title_lines(*owner, title_size))
                .filter(|(on, ..)| *on == page)
                .map(|(.., foot)| foot);
            let foot = feet.fold(foot, i64::max);
            let (top, foot) = (y(top), y(foot));
            if title_at.is_some() {
                return Some((top, foot));
            }
            // One in another size than layout's, and so taller, ends above
            // what follows it, a shape's box or the body's text, and stays
            // on the slide.
            let blank = measured.title_blank(title, title_size);
            let past = next
                .map_or(0, |next| (foot - next).max(0))
                .min(top + y(blank));
            Some((top - past, foot - past))
        });
        // As tall as layout sets it, where it takes several lines.
        let least = match (laid_title, set_title) {
            (Some((_, height)), Some((top, foot))) => height.max(foot - top) + 2 * INSET_Y,
            (Some((_, height)), None) => height + 2 * INSET_Y,
            (None, Some((top, foot))) => foot - top + 2 * INSET_Y,
            (None, None) => 0,
        };
        // A title set by its first line is clear of what follows it, as in
        // layout, without a shorter box.
        let highest = highest.filter(|_| set_title.is_none());
        if let Some(title) = highest.and_then(|top| title_above(title_frame, top, least)) {
            for (out, ..) in &mut steps {
                if out.title.is_some() {
                    out.title_frame = Some(title);
                }
            }
        }
        // Text that layout moved down is fitted to the room it had above,
        // and its frame ends where its placeholder does: a template's, whose
        // text may reach its foot, the inset below it.
        let past_foot = if on_template { INSET_Y } else { 0 };
        if placed_text {
            let foot = first_frame.y + first_frame.height + past_foot;
            for (out, ..) in &mut steps {
                if let Some(at) = &mut out.body_frame {
                    at.height = at.height.min(foot - at.y);
                }
            }
        }
        // The boxes of ruled lines behind its text, each with the area it
        // stands in, and the room each text keeps for what stands there.
        let set = slides.slides.get(group).and_then(|s| s.areas.as_deref());
        let body_area = set.and_then(|areas| areas.body());
        let mut within = HashMap::new();
        for (block, area) in set.into_iter().flat_map(|areas| &areas.blocks) {
            if let Some(block) = cx.blocks.get(block) {
                stand_in(block, *area, &mut within);
            }
        }
        let ruled: HashMap<Location, Option<usize>> = placements
            .iter()
            .flat_map(|placed| placed.behind.iter().flatten())
            .filter(|location| cx.matched.ruled_boxes.contains_key(location))
            .map(|location| (*location, within.get(location).copied().or(body_area)))
            .collect();
        let lines = |area: Option<usize>| ruled.values().any(|of| *of == area);
        let rooms: Vec<Vec<(Option<usize>, Vec<bool>)>> = steps
            .iter()
            .zip(&step_parts)
            .map(|((out, ..), parts)| {
                let areas = parts.iter().map(|part| Some(part.area));
                areas.chain([body_area]).zip(kept_rooms(out)).collect()
            })
            .collect();
        // The areas' texts likewise, each in its own area, and shrunk to
        // it where they are too long.
        for (area, lifts) in &area_lifts {
            let own: Vec<Lift> = lifts.iter().map(|(.., lift)| *lift).collect();
            // The foot of each step's area.
            let mut feet = Vec::with_capacity(lifts.len());
            for &(at, n, own_lift) in lifts {
                let text = &mut steps[at].0.areas[n];
                // A template's own placeholder, or a box as large as the
                // area and its insets.
                let past = text.placeholder.as_ref().map_or(0, |_| past_foot);
                feet.push(text.frame.y + text.frame.height + past);
                if let Some(frame) = lowest(&own).and_then(|l| own_lift.frame(stepped, l)) {
                    text.frame = frame;
                    text.moved = true;
                }
            }
            let texts: Vec<(usize, usize)> = lifts.iter().map(|&(at, n, _)| (at, n)).collect();
            fit_area(
                db,
                &mut steps,
                &step_parts,
                &texts,
                (fitting, lines(Some(*area)), own.contains(&Lift::There)),
                span,
                measured,
            );
            // Fitted to the room it had above, as the body is.
            if placed_areas.contains(area) {
                for (&(at, n, _), foot) in lifts.iter().zip(feet) {
                    let frame = &mut steps[at].0.areas[n].frame;
                    frame.height = frame.height.min(foot - frame.y);
                }
            }
        }
        // The list items of the texts shapes stand on hang from where
        // layout sets them, now that their frames are known.
        for (at, (out, owners, _)) in steps.iter_mut().enumerate() {
            let measured = Measured {
                extents: step_inner
                    .get(&(group, numbers[at].0))
                    .unwrap_or(measured.extents),
                ..measured
            };
            if step_lined[at]
                && let Some(body) = &mut out.body
            {
                let frame = out.body_frame.unwrap_or(first_frame);
                let across = (frame.x + INSET_X, frame.width - 2 * INSET_X);
                hang_items(body, owners, across, measured, scale);
            }
            for (text, part) in out.areas.iter_mut().zip(&step_parts[at]) {
                if part.lined {
                    let across = (text.frame.x + INSET_X, text.frame.width - 2 * INSET_X);
                    hang_items(&mut text.body, &part.owners, across, measured, scale);
                }
            }
        }
        // A title that shares its area stands where layout sets it.
        let own_title = shared_title
            .and_then(|title| extents.get(&title)?.first().copied())
            .map(|(_, laid)| {
                let down = |v: i64| (v as f64 * scale.1).round() as i64;
                Frame {
                    y: down(laid.y) - INSET_Y,
                    height: down(laid.height) + 2 * INSET_Y,
                    ..title_frame
                }
            })
            .or(moved_title);
        // Its first line on layout's baseline, down to its box's foot. A
        // slide that needs no box of its own for that follows its master
        // ([`raises`]).
        let set_title = set_title.map(|(top, _)| {
            let within = own_title.unwrap_or(title_frame);
            let y = top - INSET_Y;
            Frame {
                y,
                height: (within.y + within.height - y).max(least).max(2 * INSET_Y),
                ..within
            }
        });
        let own_title = set_title.or(own_title);
        if let Some(own_title) = own_title {
            for (out, ..) in &mut steps {
                if out.title.is_some()
                    && (set_title.is_some() || shared_title.is_some() || out.title_frame.is_none())
                {
                    out.title_frame = Some(own_title);
                }
            }
        }
        // What the slides of a slide split by its text's length keep: its
        // title's place, and its body's below a title in the same area.
        let body_shared = shared_title.is_some()
            && slides
                .slides
                .get(group)
                .and_then(|s| s.areas.as_deref())
                .zip(shared_title)
                .is_some_and(|(areas, title)| areas.of(title) == areas.body());
        // Text with nothing beside it starts as high on each of them,
        // but where layout aligned them all together.
        let text_alone = alone
            && !placed_text
            && lowest(&lifts).is_some()
            && step_laid.iter().all(Vec::is_empty)
            && !step_lined.contains(&true);
        let keeps_body = body_shared || text_alone;
        // Below the title, not below shapes that take most of the room, which
        // the later slides do not have (#2082).
        let rest = match own_title.filter(|_| body_shared && !text_alone) {
            Some(title) => {
                let y = title.y + title.height - INSET_Y;
                let below = lowered(first_frame, y - first_frame.y);
                match 2 * frame.height < below.height {
                    true => below,
                    false => frame,
                }
            }
            None => frame,
        };
        let kept = Kept {
            title: own_title,
            body: keeps_body.then_some(rest),
            lines: lines(body_area),
            there: lifts.contains(&Lift::There),
        };
        if placed_text || !placed_areas.is_empty() {
            fixed.extend(slides.slides.get(group));
        }
        // How tall the columns of the texts in columns are, whose boxes
        // follow them (D-1902-1).
        let mut tops: HashMap<Option<usize>, columns::Tops> = HashMap::new();
        let in_columns =
            |steps: &[(DeckSlide, Vec<Location>, _)],
             mut read: Option<&mut HashMap<Option<usize>, columns::Tops>>| {
                let mut heights = columns::Heights::new();
                for (at, (out, owners, _)) in steps.iter().enumerate() {
                    let step = numbers[at].0;
                    let measured = Measured {
                        extents: step_inner.get(&(group, step)).unwrap_or(measured.extents),
                        ..measured
                    };
                    let body = out.body.as_ref();
                    let body = body.map(|b| (None, b, &**owners, &*step_laid[at]));
                    let areas = out.areas.iter().zip(&step_parts[at]).map(|(text, part)| {
                        (Some(part.area), &text.body, &*part.owners, &*part.laid)
                    });
                    for (area, text, owners, laid) in body.into_iter().chain(areas) {
                        if text.grows {
                            let height = columns::tallest(text, owners, laid, measured, scale);
                            heights.insert((step, area), height);
                            if let Some(tops) = &mut read {
                                tops.entry(area).or_default().add(text, owners, measured);
                            }
                        }
                    }
                }
                heights
            };
        let heights = in_columns(&steps, Some(&mut tops));
        // Not in a box that stays tall, whose first column holds them all.
        tops.retain(|area, _| heights.iter().all(|((_, of), h)| of != area || h.is_some()));
        for ((out, owners, _), parts) in steps.iter_mut().zip(&step_parts) {
            if let (Some(text), Some(tops)) = (&mut out.body, tops.get(&None)) {
                tops.space(text, owners);
            }
            for (text, part) in out.areas.iter_mut().zip(parts) {
                if let Some(tops) = tops.get(&Some(part.area)) {
                    tops.space(&mut text.body, &part.owners);
                }
            }
        }
        // With the spaces just given.
        let heights = in_columns(&steps, None);
        let step_areas: Vec<Vec<usize>> = step_parts
            .iter()
            .map(|parts| parts.iter().map(|part| part.area).collect())
            .collect();
        let start = fitted.len();
        let owners_of: Vec<Vec<Location>> = steps.iter().map(|(_, o, _)| o.clone()).collect();
        let later = fit(
            db,
            steps,
            [frame, if keeps_body { rest } else { first_frame }],
            kept,
            (fitting, laid_for.get(&group).copied()),
            span,
            measured,
            &mut fitted,
        );
        // Text too long for its placeholder even shrunk keeps no room, so
        // that it would stand across the lines.
        let mut closed: HashSet<Option<usize>> = HashSet::new();
        for (slide, before) in fitted[start..].iter().zip(&rooms) {
            for ((area, before), after) in before.iter().zip(kept_rooms(slide)) {
                if before
                    .iter()
                    .zip(after)
                    .any(|(before, after)| *before && !after)
                {
                    closed.insert(*area);
                }
            }
        }
        closed.retain(|area| lines(*area));
        // The first part of a split slide keeps its boxes but for those of
        // text that a later part holds, or that stand below where it starts.
        if !later.is_empty() || !closed.is_empty() {
            let at = |l: &Location| extents.get(l)?.first().copied();
            let from = later
                .iter()
                .filter_map(at)
                .min_by_key(|(page, f)| (*page, f.y));
            // Whether a box goes with a later part.
            let gone = |location: &Location| {
                let holds = || {
                    later.iter().any(|text| {
                        std::iter::successors(Some(text), |l| cx.parents.get(l))
                            .any(|l| l == location)
                    })
                };
                let below = || {
                    let area = within.get(location).copied().or(body_area);
                    area == body_area
                        && from
                            .zip(at(location))
                            .is_some_and(|((page, text), (on, own))| {
                                across(text, own) && (on, own.y) >= (page, text.y)
                            })
                };
                cx.matched.around.contains(location) && (holds() || below())
            };
            // Whether its ruled lines would stand under other text.
            let crossed = |location: &Location| {
                let area = ruled.get(location);
                area.is_some_and(|area| closed.contains(area))
            };
            let mut unlined: Vec<Location> = Vec::new();
            for (slide, placed) in fitted[start..].iter_mut().zip(&mut placements) {
                let mut kept = Vec::new();
                let mut at = placed.behind.iter();
                slide.behind.retain_mut(|shape| {
                    let at = at.next().copied().flatten();
                    let crossed = at.filter(|at| crossed(at) && !gone(at));
                    unlined.extend(crossed);
                    // The rest of its box stays.
                    if crossed.is_some() && !ruled::without_lines(shape) {
                        left_boxes.extend(crossed);
                        return false;
                    }
                    let of = at.filter(gone);
                    left_boxes.extend(of);
                    if of.is_none() {
                        kept.push(at);
                    }
                    of.is_none()
                });
                placed.behind = kept;
            }
            let ids = unlined.iter().filter_map(|l| cx.matched.ruled_boxes.get(l));
            cx.report.lines_cut.extend(ids.flatten().cloned());
        }
        let source = slides.slides.get(group);
        // The steps PowerPoint can show on one slide are one slide with a
        // click build sequence (SPEC §10.4), where `slide-overflow` has
        // not split them and they have no sample slides after them, which
        // a sample's deck takes by its step (SPEC §10.6).
        let overflowed = fitted.len() - start != owners_of.len();
        // A slide split by its text's length holds other text than was
        // measured, and its boxes stay as tall as they are. The steps have
        // one height until the planner has said which share a slide.
        for (slide, areas) in fitted[start..].iter_mut().zip(&step_areas) {
            if !overflowed {
                columns::grow_all(slide, first_frame, areas, &heights, &anchors);
            }
        }
        if overflowed {
            for slide in &mut fitted[start..] {
                let areas = slide.areas.iter_mut().map(|area| &mut area.body);
                slide
                    .body
                    .iter_mut()
                    .chain(areas)
                    .for_each(|text| text.grows = false);
            }
        }
        let step_numbers: Vec<u32> = numbers.iter().map(|(step, ..)| *step).collect();
        let sampled = || {
            build.sample(db).is_some()
                || source.is_some_and(|s| !folio_core::live::sample_pages(db, build, s).is_empty())
        };
        // The dynamic elements it plays, and what they restyle.
        let plays_here: HashSet<Location> = playing
            .iter()
            .filter(|(slide, _)| *slide == group)
            .map(|(_, at)| *at)
            .collect();
        let restyled_here: Vec<Location> = restyled
            .iter()
            .filter(|(play, _)| plays_here.contains(play))
            .map(|(_, target)| *target)
            .collect();
        // Each part of a split slide has a slide for the steps that show
        // something new on it (D-2128-1); a sample's deck keeps them all, by
        // whose place its slides are found.
        let mut apart: Vec<u32> = step_numbers.iter().skip(1).copied().collect();
        if overflowed && owners_of.len() > 1 && build.sample(db).is_none() {
            let starts = parts::starts(db, build);
            let made = fitted.split_off(start);
            let seen = parts::seen(made, &step_numbers, &starts, &cx.log.provenance);
            apart = seen.iter().skip(1).map(|(_, step)| *step).collect();
            for (slide, step) in seen {
                shown.insert(fitted.len(), step..=step);
                fitted.push(slide);
            }
        } else if overflowed {
            let steps = step_numbers.iter().cycle().map(|step| (*step).max(1));
            apart = steps.take(fitted.len() - start).skip(1).collect();
        }
        // What the coverage says of the slide where the planner does not
        // join its steps (#127).
        let mut planning = match () {
            _ if overflowed => coverage::Planning::Apart(SplitReason::Overflow, apart),
            _ if owners_of.len() < 2 => coverage::Planning::One,
            _ if sampled() => coverage::Planning::Apart(SplitReason::Samples, apart),
            _ => coverage::Planning::Planned,
        };
        if let Some(source) = source
            && matches!(planning, coverage::Planning::Planned)
        {
            let made = fitted
                .drain(start..)
                .zip(owners_of)
                .zip(step_parts)
                .zip(placements)
                .zip(numbers)
                .map(
                    |((((slide, owners), parts), placed), (step, title, pictured))| native::Made {
                        slide,
                        title,
                        pictures: pictured,
                        owners,
                        areas: parts.into_iter().map(|p| (p.area, p.owners)).collect(),
                        placed,
                        alerted: source.state(step).alerted,
                        step,
                    },
                )
                .collect();
            let controls = native::Controls {
                controls: &source.controls,
                parents: &cx.parents,
                text,
                flipbooks: &flipbooks,
                restyled: &restyled_here,
                copies: true,
            };
            let causes: Vec<_> = source.moments.iter().map(|m| m.cause).collect();
            let moments = native::Moments {
                causes: &causes,
                plays: &plays_here,
            };
            let joined = native::join(made, &moments, &controls);
            for (slide, steps) in joined.slides {
                shown.insert(fitted.len(), steps);
                fitted.push(slide);
            }
            if !joined.timed.is_empty()
                && let Some(last) = fitted.last_mut()
            {
                last.timelines.push(clock::waiting(joined.timed));
            }
            if let Some(last) = fitted.last_mut() {
                for (on, clicks) in joined.clicked {
                    // One that is not among the slide's shapes does not
                    // play (`clock::apply`).
                    let own = clock::index_of(last, on, &cx.log.provenance);
                    last.interactive
                        .extend(own.map(|own| clock::waiting_clicks(own, clicks)));
                }
            }
            // And the backdrops a moment would draw another way.
            for at in &cx.matched.redrawn {
                unplayed.targets.extend(cx.related(*at, &restyled_here));
            }
            for culprit in joined.unplayed {
                let targets = culprit.map(|at| cx.related(at, &restyled_here));
                match targets.filter(|targets| !targets.is_empty()) {
                    Some(targets) => unplayed.targets.extend(targets),
                    // Whose change it is, nothing says: any of them.
                    None if !restyled_here.is_empty() => {
                        unplayed.targets.extend(&restyled_here);
                    }
                    None => unplayed.plays.extend(plays_here.iter().copied()),
                }
            }
            planning = coverage::Planning::Joined(joined.planned);
        } else if source.is_some_and(|s| !s.moments.is_empty()) {
            // Its steps are slides of their own, which no clock spans.
            unplayed.plays.extend(plays_here.iter().copied());
        }
        if !overflowed {
            for (at, slide) in fitted.iter_mut().enumerate().skip(start) {
                let own = step_numbers.get(at - start).map(|step| *step..=*step);
                let Some(steps) = shown.get(&at).cloned().or(own) else {
                    continue;
                };
                // Its areas are those of all its steps, in order.
                let areas = step_numbers.iter().zip(&step_areas);
                let areas = areas.filter(|(step, _)| steps.contains(step));
                let areas: BTreeSet<usize> = areas.flat_map(|(_, a)| a).copied().collect();
                let areas: Vec<usize> = areas.into_iter().collect();
                columns::settle(slide, &areas, &heights, steps, &anchors);
            }
        }
        let steps = source.map_or(1, Slide::last_step) as usize;
        groups.push((group, start..fitted.len(), steps));
        plannings.push(coverage::Recorded {
            group,
            planning,
            samples: 0,
        });
    }
    for location in left_boxes {
        cx.leave_box(location);
    }
    for slide in fixed {
        let at = cx.id(slide.span, slide.start);
        cx.report.direct.push(folio_ooxml::docx::Direct {
            property: "align-content".to_owned(),
            element: "slide".to_owned(),
            reason: folio_ooxml::report::DirectReason::FixedPlace,
            at,
        });
    }
    // The motion paths of continuous animations (SPEC §10.3), on the
    // slides of each source slide's steps.
    let shown = shown_steps(&groups, fitted.len(), &shown);
    motion::apply(
        db,
        build,
        &mut fitted,
        &groups,
        &shown,
        (&boxes, size),
        &mut motion::Cx {
            provenance: &mut cx.log.provenance,
            render: &mut cx.render,
        },
    );
    // The dynamic elements (SPEC §10.5).
    let drawn: Drawn = drawings
        .iter()
        .filter(|((_, step), _)| *step == 0)
        .map(|((location, _), drawing)| (*location, drawing.clone()))
        .collect();
    let split = flipbook::split(db, build, &fitted, &groups, &shown, &cx.log.provenance);
    let dynamics = clock::apply(
        db,
        build,
        &mut fitted,
        &groups,
        &shown,
        &clock::Cx {
            provenance: &cx.log.provenance,
            dynamics: &cx.log.dynamics,
            boxes: &boxes,
            drawn: &drawn,
            restyled: &restyled,
            split: &split,
        },
        &mut unplayed.plays,
    );
    // And the flipbooks of their sampled frames (SPEC §10.3).
    let fitted = flipbook::apply(
        db,
        build,
        fitted,
        &mut groups,
        &shown,
        &boxes,
        &mut motion::Cx {
            provenance: &mut cx.log.provenance,
            render: &mut cx.render,
        },
    );
    // A slide of each sample of its live regions after its steps (SPEC
    // §10.6).
    let unsampled: Vec<usize> = groups.iter().map(|(_, range, _)| range.len()).collect();
    let deck_slides = samples::insert(
        db,
        build,
        slides,
        fitted,
        &mut groups,
        &mut samples::Joined {
            provenance: &mut cx.log.provenance,
            exported: &mut cx.render.exporter.exported,
            pieces: &mut cx.log.pieces,
            stepped: &mut cx.log.stepped,
        },
    );
    // The sample slides each slide's live regions added, for the
    // animation coverage.
    for (recorded, ((_, range, _), before)) in
        plannings.iter_mut().zip(groups.iter().zip(&unsampled))
    {
        recorded.samples = range.len().saturating_sub(*before) as u32;
    }
    let made = MadeSlides {
        slides: deck_slides,
        groups,
        plannings,
        dynamics,
        unplayed,
        played,
        bases: Vec::new(),
    };
    finish(cx, setup, made)
}
