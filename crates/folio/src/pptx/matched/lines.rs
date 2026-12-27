//! How the lines of a PDF-matching deck's text stand in Folio's layout, and
//! the slides whose text and pictures are made smaller to fit one page.

use std::collections::{HashMap, HashSet};

use folio_component::Location;
use folio_core::style::ComputedStyle;
use folio_ooxml::deck::{Align, TextBody};
use folio_syntax::Span;

use super::super::cx::Cx;
use super::super::extents::Extents;
use super::super::fit::INSET_X;
use super::super::flipbook::laid_pass;
use super::super::lines::{LineSet, SINGLE, leading_of, line_sets_of, most_percent};
use super::super::place::FreeKind;
use super::super::setup::Setup;
use super::super::{EMU_PER_PT, grid, refit, tall};
use super::draft::Draft;
use super::layout::LaidSlides;

/// How the lines of each block stand, for what a deck sets by them in
/// PowerPoint (SPEC §7.2, §11.3).
pub(super) type LineSets = HashMap<Location, LineSet>;

/// Reads how the lines of the drafts' text stand: on a template, only where
/// shapes stand on lines or layout places anything beside text.
pub(super) fn line_sets(
    cx: &Cx<'_>,
    setup: &Setup<'_>,
    slides: &[Draft],
    laid: &LaidSlides,
) -> LineSets {
    let on_template = setup.template.is_some();
    // The spaces between paragraphs, which a template sets itself, are
    // measured between those lines (#1960).
    let lined = |made: &Draft| {
        made.lined || made.areas.iter().any(|part| part.lined) || !made.free.is_empty()
    };
    if on_template && !slides.iter().any(lined) {
        return LineSets::new();
    }
    let pass = laid_pass(cx.db, cx.build);
    let lines = folio_core::layout::lines(cx.db, pass).as_ref();
    let text = folio_core::text::text(cx.db, pass).as_ref();
    let Some((lines, text)) = lines.zip(text) else {
        return LineSets::new();
    };
    let mut sets = line_sets_of(cx, (lines, text), setup.scale, on_template);
    if !on_template {
        widen(&mut sets, slides, setup.scale.0);
    }
    keep_heights(&mut sets, slides, &laid.extents);
    sets
}

/// Gives the lines of each block the width PowerPoint has for them: it sets
/// text in a placeholder across it, but for the padding of a box drawn behind
/// it, not for what layout leaves beside a block without one.
fn widen(sets: &mut LineSets, slides: &[Draft], scale: f64) {
    let mut widen = |text: &TextBody, width: i64, owners: &[Location]| {
        if text.columns.is_some() || text.paragraphs.len() != owners.len() {
            return;
        }
        for (paragraph, owner) in text.paragraphs.iter().zip(owners) {
            if paragraph.level > 0 || paragraph.hang.is_some() {
                continue;
            }
            let sides = 2 * INSET_X + paragraph.inset.0 + paragraph.inset.1;
            let width = (width - sides) as f64 / EMU_PER_PT / scale;
            if let Some(set) = sets.get_mut(owner) {
                set.slot = set.slot.max(width);
            }
        }
    };
    for made in slides.iter().filter(|made| !made.lined) {
        if let Some(body) = &made.out.body {
            widen(body, made.body_frame.width, &made.owners);
        }
        let areas = made.out.areas.iter().zip(&made.areas);
        for (area, part) in areas.filter(|(_, part)| !part.lined) {
            widen(&area.body, area.frame.width, &part.owners);
        }
    }
}

/// Keeps the height of text that PowerPoint breaks into more lines than
/// layout does beside what layout places, which it would run into: on every
/// step alike.
fn keep_heights(sets: &mut LineSets, slides: &[Draft], extents: &Extents) {
    let places = |made: &&Draft| {
        let mut free = made.free.iter();
        free.any(|f| !matches!(f.kind, FreeKind::Inline(_)))
    };
    let placed: HashSet<usize> = slides.iter().filter(places).map(|m| m.group).collect();
    let beside: HashSet<Location> = slides
        .iter()
        .filter(|made| placed.contains(&made.group))
        .flat_map(|made| {
            let groups = made.grouped_owners();
            made.blocks()
                .copied()
                .chain(made.cell_owners())
                .chain(groups)
        })
        .collect();
    for owner in &beside {
        if let Some(set) = sets.get_mut(owner)
            // Not in columns, whose lines are broken at another width.
            && (extents.first_lines.get(owner)).is_some_and(|f| set.count(f) == set.heights.len())
        {
            set.keep_height();
        }
    }
}

/// What the slides taller than their page are laid out for.
pub(super) struct Shrunk {
    pub laid_for: HashMap<usize, tall::LaidFor>,
    /// The share of its height that each block of shrunk text keeps.
    pub blocks: HashMap<Location, f64>,
}

/// Makes the pictures of slides taller than their page smaller, which would
/// run past its foot, and their text with them where it has to.
pub(super) fn shrink(
    cx: &mut Cx<'_>,
    setup: &Setup<'_>,
    slides: &mut [Draft],
    laid: &mut LaidSlides,
    sets: &mut LineSets,
) -> Shrunk {
    let (props, collected) = (cx.props, cx.collected);
    let shift = |style: &ComputedStyle| match grid::alignment(props, style) {
        Some(Align::Center) => 0.5,
        Some(Align::End) => 1.0,
        _ => 0.0,
    };
    let before = |picture: Location| {
        let block = cx.blocks.get(&picture);
        block.map_or(0.0, |block| shift(&block.style))
    };
    let in_lines = |extents: &Extents| tall::in_lines(&collected.paragraphs, extents, shift);
    let smaller = tall::fit_pictures(
        slides,
        setup.scale,
        (&mut laid.boxes, &mut laid.extents),
        (&mut laid.step_boxes, &mut laid.step_extents),
        (&cx.matched.in_text, &cx.measuring.opened),
        (before, in_lines, |text, opens| {
            let block = cx.blocks.get(&text);
            let leading = block.map_or(0, |b| leading_of(cx.render.exporter.fonts, props, b));
            let half = if opens { 0 } else { leading / 2 };
            half + sets.get(&text).map_or(0, LineSet::lower)
        }),
        |texts| {
            let sets = texts.iter().filter_map(|l| sets.get(l));
            most_percent(sets.map(|s| s.percent))
        },
    );
    // Their drawings are drawn again at that size, their text at its own.
    refit::redraw(
        cx.db,
        cx.build,
        &smaller.pictures,
        (&mut laid.boxes, &mut laid.step_boxes),
        &before,
    );
    let blocks = shrink_text(&smaller.text, slides, laid, sets, setup.scale.0);
    for (location, group, share) in smaller.pictures {
        share_picture(slides, location, group, share);
        report_smaller(cx, setup, location, group);
    }
    Shrunk {
        laid_for: smaller.text,
        blocks,
    }
}

/// Sets the lines of the text shrunk with its pictures as PowerPoint sets it
/// then, and gives the share of its height each of its blocks keeps.
fn shrink_text(
    laid_for: &HashMap<usize, tall::LaidFor>,
    slides: &[Draft],
    laid: &mut LaidSlides,
    sets: &mut LineSets,
    scale: f64,
) -> HashMap<Location, f64> {
    let mut blocks: HashMap<Location, f64> = HashMap::new();
    for made in slides {
        let Some(&tall::LaidFor::Shrunk(shrunk)) = laid_for.get(&made.group) else {
            continue;
        };
        let width = (made.body_frame.width - 2 * INSET_X) as f64 / scale;
        for owner in &made.owners {
            let percent = sets.get(owner).map_or(SINGLE, |set| set.percent);
            let share = tall::height_share(shrunk, percent);
            if blocks.insert(*owner, share).is_some() {
                continue;
            }
            let Some(set) = sets.get_mut(owner) else {
                continue;
            };
            let steps = laid.step_extents.values_mut();
            let mut every = std::iter::once(&mut laid.extents)
                .chain(steps)
                .filter_map(|e| {
                    let own = e.boxes.get(owner)?.first()?.1.width;
                    Some((own, e.first_lines.get_mut(owner)?))
                });
            let Some((own, first)) = every.next() else {
                continue;
            };
            let reach = set.shrink(shrunk, width.min(own as f64));
            first.reach = reach;
            every.for_each(|(_, first)| first.reach = reach);
        }
    }
    blocks
}

/// Writes a picture made smaller, to `share` of its size, on the slides of
/// `group`: a drawing written as shapes is its picture there; the box of a
/// missing image is made smaller, its words at their own size.
fn share_picture(slides: &mut [Draft], location: Location, group: usize, share: f64) {
    let drafts = slides.iter_mut().filter(|made| made.group == group);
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
}

/// Notes a picture made smaller for the export report.
fn report_smaller(cx: &mut Cx<'_>, setup: &Setup<'_>, location: Location, group: usize) {
    let slide = setup.slides.slides.get(group);
    let block = cx.blocks.get(&location).map(|block| block.span);
    let span = block.or(slide.map(|s| s.span));
    let element = cx.element_name(location).unwrap_or_default();
    let at = cx.id(span.unwrap_or(Span::detached()), location);
    cx.report.direct.push(folio_ooxml::docx::Direct {
        property: "width".to_owned(),
        element,
        reason: folio_ooxml::report::DirectReason::FittedToSlide,
        at,
    });
}
