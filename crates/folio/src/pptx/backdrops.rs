//! Page backdrops in PowerPoint (SPEC §7.1, §11.3, D-1637-4): the graphics a
//! slide master draws on each of its slides, as named shapes on the
//! PowerPoint master, behind its placeholders, or on its layouts where a
//! layout's areas place them differently.

use std::collections::HashMap;

use folio_core::layout::PageMaster;
use folio_core::pipeline::slides::{SlideSheet, master_name};
use folio_core::style::MasterStyle;
use folio_ooxml::deck::{BackdropShape, Frame, Layout, MasterBackdrops};
use folio_ooxml::provenance::ProvenanceId;

use super::cx::Cx;
use crate::office_shapes::emu;

/// The shapes of the backdrops of the masters a deck writes, in the order it
/// writes them, each by its index in the sheet; `layouts` are the deck's,
/// each with the place of the one it comes from where it is not declared,
/// and `scale` is from Folio's slide to PowerPoint's. On a PowerPoint
/// template (`on_template`) the master is the template's, and a backdrop is
/// left out.
pub(super) fn backdrops(
    cx: &mut Cx<'_>,
    sheet: &SlideSheet,
    masters: &[Option<usize>],
    (layouts, bases): (&[Layout], &[usize]),
    scale: (f64, f64),
    on_template: bool,
    ids: &mut Ids,
) -> Vec<MasterBackdrops> {
    let styles = folio_core::style::slide_masters(cx.db, cx.render.exporter.build);
    if styles.iter().all(|style| style.backdrop.is_none()) {
        return Vec::new();
    }
    // The layouts as the stylesheets count them, the last of each name; a
    // deck without any writes one of its own.
    let layouts: Vec<Option<usize>> = match sheet.layouts.is_empty() {
        true => vec![None],
        false => layouts
            .iter()
            .enumerate()
            .map(|(n, own)| bases.get(n).and_then(|n| layouts.get(*n)).unwrap_or(own))
            .filter_map(|made| sheet.layouts.iter().rposition(|l| l.name == made.name))
            .map(Some)
            .collect(),
    };
    let mut out = Vec::new();
    for &master in masters {
        let named = |layout: Option<usize>| {
            let names = [false, true].map(|odd| master_name(master, layout, odd));
            styles
                .iter()
                .filter(move |s| s.name.as_ref().is_some_and(|n| names.contains(n)))
        };
        if on_template {
            if let Some(style) = named(None).find(|s| s.backdrop.is_some()) {
                omit(cx, style, sheet, master);
            }
            out.push(MasterBackdrops::default());
            continue;
        }
        let mut made = Vec::new();
        for &layout in &layouts {
            // PowerPoint's master is every slide's: it has the backdrop of
            // the slides that `page:first` and `page:left` leave alone,
            // and a slide they change has a backdrop of its own
            // ([`slide_backdrops`]).
            let Some(style) = named(layout).find(|s| !s.first && !s.left) else {
                made.push(Vec::new());
                continue;
            };
            made.push(shapes(cx, style, scale, ids));
        }
        out.push(match made.split_first() {
            Some((first, rest)) if rest.iter().all(|other| other == first) => MasterBackdrops {
                master: made.swap_remove(0),
                layouts: Vec::new(),
            },
            _ => MasterBackdrops {
                master: Vec::new(),
                layouts: made,
            },
        });
    }
    out
}

/// The backdrop of a master's slides as shapes, back to front. `ids` holds the
/// id of each node, so that the backdrops of two layouts compare equal where
/// they draw the same.
fn shapes(
    cx: &mut Cx<'_>,
    style: &MasterStyle,
    scale: (f64, f64),
    ids: &mut Ids,
) -> Vec<BackdropShape> {
    let Some(backdrop) = &style.backdrop else {
        return Vec::new();
    };
    let master = PageMaster::of(&style.page, cx.props);
    backdrop_shapes(cx, backdrop, &master, scale, ids)
}

/// The provenance id of each node a backdrop draws, so that the backdrops of
/// two layouts, or of a slide and its layout, compare equal where they
/// draw the same.
pub(super) type Ids = HashMap<(folio_syntax::Span, folio_component::Location), ProvenanceId>;

/// A backdrop of pages of `master` as shapes, back to front.
fn backdrop_shapes(
    cx: &mut Cx<'_>,
    backdrop: &std::sync::Arc<folio_core::style::PageBackdrop>,
    master: &PageMaster,
    scale: (f64, f64),
    ids: &mut Ids,
) -> Vec<BackdropShape> {
    let (db, build) = (cx.db, cx.render.exporter.build);
    let pieces =
        crate::office_backdrops::pieces(db, build, backdrop, master, &mut |span, location| {
            *ids.entry((span, location))
                .or_insert_with(|| cx.id(span, location))
        });
    let mut out = Vec::new();
    for piece in pieces {
        if folio_ooxml::shapes::coverage(&piece.drawing).is_err() {
            let provenance = piece.drawing.provenance;
            cx.render
                .unsupported
                .push(("backdrop", piece.drawing.name.clone(), provenance));
            continue;
        }
        let scaled = |abs: folio_component::Abs, by: f64| (emu(abs) as f64 * by).round() as i64;
        out.push(BackdropShape {
            frame: Frame {
                x: scaled(piece.at.x, scale.0),
                y: scaled(piece.at.y, scale.1),
                width: scaled(piece.size.width, scale.0),
                height: scaled(piece.size.height, scale.1),
            },
            drawing: piece.drawing,
        });
    }
    out
}

/// Lists a slide master's backdrop that the deck leaves out, or that it
/// writes otherwise on some slides.
fn omit(cx: &mut Cx<'_>, style: &MasterStyle, sheet: &SlideSheet, master: Option<usize>) {
    let at = style
        .backdrop
        .as_ref()
        .and_then(|backdrop| backdrop.items.first());
    let span = match (at, master) {
        (Some(item), _) => item.span,
        (None, Some(master)) => sheet.masters[master].span,
        (None, None) => folio_syntax::Span::detached(),
    };
    let provenance = cx.id(span, folio_component::Location::DETACHED);
    cx.render
        .unsupported
        .push(("backdrop", "slide-master".to_owned(), provenance));
}

/// Gives each slide of `fitted` whose page in `pages` draws another backdrop
/// than its PowerPoint master or layout, `written`, the backdrop of its own
/// (#1638): a slide in a deck section drawing its progress, one whose
/// tokens colour its backdrop, or the first slide where `page:first` changes
/// it. `groups` holds the slides each source slide
/// made, by its index in `slides`.
#[allow(clippy::too_many_arguments)]
pub(super) fn slide_backdrops(
    cx: &mut Cx<'_>,
    pages: &folio_core::layout::Pages,
    slides: &folio_core::pipeline::slides::Slides,
    fitted: &mut [folio_ooxml::deck::DeckSlide],
    groups: &[(usize, std::ops::Range<usize>, usize)],
    written: &[MasterBackdrops],
    scale: (f64, f64),
    ids: &mut Ids,
) {
    if pages.pages.iter().all(|page| page.backdrop.is_none()) {
        return;
    }
    let starts = folio_core::layout::slide_starts(pages, slides);
    for (group, range, _) in groups {
        let Some(page) = starts
            .get(*group)
            .copied()
            .flatten()
            .and_then(|p| pages.pages.get(p))
        else {
            continue;
        };
        let own = match &page.backdrop {
            Some(backdrop) => backdrop_shapes(cx, backdrop, &page.master, scale, ids),
            None => Vec::new(),
        };
        for slide in fitted.get_mut(range.clone()).into_iter().flatten() {
            let theirs = written.get(slide.master).map_or(&[][..], |backdrops| {
                match backdrops.master.is_empty() {
                    true => backdrops
                        .layouts
                        .get(slide.layout)
                        .map_or(&[][..], Vec::as_slice),
                    false => &backdrops.master,
                }
            });
            if own.as_slice() != theirs {
                slide.backdrop = Some(own.clone());
            }
        }
    }
}
