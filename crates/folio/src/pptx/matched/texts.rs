//! Where the text of a PDF-matching deck's slides stands, measured in Folio's
//! layout as PowerPoint sets it.

use std::collections::{BTreeMap, HashMap, HashSet};

use folio_component::{Location, Value};

use super::super::cx::{Cx, Measuring};
use super::super::extents::Extents;
use super::super::lines::{SINGLE, leading_of, pitch_of};
use super::super::measured::{
    Inside, Measured, inner_extents, natural_spaces, rounded_space, title_spaces,
};
use super::super::setup::Setup;
use super::draft::Draft;
use super::layout::{LaidSlides, SlideStep};
use super::lines::{LineSets, Shrunk};
use crate::office_shapes::emu;

/// A text of a slide of the build, by the slide's index: its body, `None`, or
/// that of an area.
pub(super) type TextOf = (usize, Option<usize>);

/// What the text of a deck's slides is measured by: the parts of
/// [`Measured`], which says what each is.
pub(super) struct Texts {
    pub line_sets: LineSets,
    /// Where the text of each block stands, on the build's pages and on those
    /// of steps that have their own.
    inner: Extents,
    step_inner: HashMap<SlideStep, Extents>,
    tighter: HashMap<Location, f64>,
    singles: HashMap<Location, i64>,
    leadings: HashMap<Location, i64>,
    tops: HashMap<usize, i64>,
    area_tops: HashMap<(Location, usize), i64>,
    list_insets: HashMap<Location, i64>,
    /// The space layout keeps above each block; `None` on a template: Folio
    /// does not know how far apart one sets paragraphs, and leaves them to it.
    spaces: Option<HashMap<Location, i64>>,
    /// Where each text starts and ends across its slide, alike on every step.
    pub sides: HashMap<TextOf, (i64, i64)>,
    vacated: HashSet<Location>,
    measuring: Measuring,
    scale: f64,
}

impl Texts {
    /// Measures the text of the drafts, in `laid` and by its lines; `vacated`
    /// are the figures that placeholders hold.
    pub(super) fn new(
        cx: &mut Cx<'_>,
        setup: &Setup<'_>,
        slides: &[Draft],
        laid: &LaidSlides,
        line_sets: LineSets,
        shrunk: &Shrunk,
        mut vacated: HashSet<Location>,
    ) -> Self {
        let extents = &laid.extents;
        let leadings = leadings(cx, slides, shrunk);
        let insides = insides(cx, slides);
        let inner = inner_extents(extents, &insides);
        let steps = laid.step_extents.iter();
        // How far in from its list the text of each block with hanging
        // markers stands: as its box does, and what `inner` leaves out of
        // that.
        let list_insets = cx.matched.list_insets.iter();
        let list_insets: HashMap<Location, i64> = list_insets
            .filter_map(|(owner, inset)| {
                let left = |extents: &Extents| Some(extents.get(owner)?.first()?.1.x);
                Some((*owner, inset + left(&inner)? - left(extents)?))
            })
            .collect();
        let whole = whole_texts(slides);
        let spaces = setup.template.is_none().then(|| {
            let texts = whole.values();
            texts
                .flat_map(|[owners, elsewhere]| {
                    natural_spaces(owners, elsewhere, &inner, &leadings, &line_sets)
                })
                .collect()
        });
        // Text that shapes stand on or behind, or that content layout places
        // is beside, keeps layout's places, the room of the figures between
        // it with them.
        for made in slides.iter().filter(|m| m.lined || !m.laid.is_empty()) {
            vacated.retain(|l| !made.elsewhere.contains(l));
        }
        let (tighter, singles) = line_heights(cx, slides);
        Self {
            sides: sides(cx, setup, slides, &whole, &inner, &list_insets),
            step_inner: steps
                .map(|(at, extents)| (*at, inner_extents(extents, &insides)))
                .collect(),
            tighter,
            singles,
            leadings,
            tops: page_tops(extents),
            area_tops: area_tops(setup, slides, extents),
            list_insets,
            spaces,
            vacated,
            // Nothing more is written that notes what it is measured by.
            measuring: std::mem::take(&mut cx.measuring),
            scale: setup.scale.1,
            inner,
            line_sets,
        }
    }

    /// What measures text on the build's own pages.
    pub(super) fn measured(&self) -> Measured<'_> {
        Measured {
            extents: &self.inner,
            opened: &self.measuring.opened,
            natural: self.spaces.is_none(),
            tighter: &self.tighter,
            singles: &self.singles,
            leadings: &self.leadings,
            tops: &self.tops,
            area_tops: &self.area_tops,
            exact: &[],
            line_sets: &self.line_sets,
            scale: self.scale,
            keep_room: true,
            spaces: self.spaces.as_ref(),
            vacated: &self.vacated,
            boxed_in: &self.measuring.boxed_in,
            list_insets: &self.list_insets,
            fitted: &self.measuring.fitted,
        }
    }

    /// Whether a slide's step has pages of its own.
    pub(super) fn has_step(&self, step: SlideStep) -> bool {
        self.step_inner.contains_key(&step)
    }

    /// What measures the text of a slide's step: on its own pages, or where
    /// it has none on the build's.
    pub(super) fn measured_on(&self, step: SlideStep) -> Measured<'_> {
        Measured {
            extents: self.step_inner.get(&step).unwrap_or(&self.inner),
            ..self.measured()
        }
    }
}

/// How much shorter PowerPoint sets each block's lines than Folio does, and
/// how tall one is in PowerPoint's single spacing, in EMU: that is about 1.2
/// times the font's size, where Folio's lines are as tall as their text and
/// `leading` apart (D-1432-1). Not where its lines are given layout's distance
/// (D-1960-1).
fn line_heights(cx: &Cx<'_>, slides: &[Draft]) -> (HashMap<Location, f64>, HashMap<Location, i64>) {
    let props = cx.props;
    let owners = slides.iter();
    let owners = owners.flat_map(|made| made.blocks().copied().chain(made.cell_owners()));
    let (mut tighter, mut singles) = (HashMap::new(), HashMap::new());
    for owner in owners {
        let Some(block) = cx.blocks.get(&owner) else {
            continue;
        };
        let size = block.style.value(props, props.builtin("font-size"));
        let Some(Value::Length(size)) = size else {
            continue;
        };
        let line = folio_core::layout::text_line_box(cx.render.exporter.fonts, &block.style, props);
        let single = 1.2 * size.to_pt();
        let pitch = match line.set {
            Some(_) => line.height().to_pt(),
            None => single + line.leading.to_pt().max(0.0),
        };
        if single > 0.0 && pitch > 0.0 {
            tighter.insert(owner, single / pitch);
            singles.insert(owner, emu(*size * 1.2));
        }
    }
    (tighter, singles)
}

/// The leading of each block's lines, which Folio sets half above and half
/// below each and PowerPoint's single spacing leaves out: part of the space
/// between two blocks.
fn leadings(cx: &Cx<'_>, slides: &[Draft], shrunk: &Shrunk) -> HashMap<Location, i64> {
    let owners = slides.iter();
    let owners = owners.flat_map(|made| made.blocks().copied().chain(made.grouped_owners()));
    owners
        .filter_map(|owner| {
            let block = cx.blocks.get(&owner)?;
            let leading = leading_of(cx.render.exporter.fonts, cx.props, block) as f64;
            let share = shrunk.blocks.get(&owner).copied().unwrap_or(1.0);
            Some((owner, (leading * share).round() as i64))
        })
        .collect()
}

/// Where the text of each block stands in its box.
fn insides(cx: &Cx<'_>, slides: &[Draft]) -> HashMap<Location, Inside> {
    let owners = slides.iter();
    let owners = owners.flat_map(|made| made.blocks().copied().chain(made.grouped_owners()));
    owners
        .flat_map(|owner| [Some(owner), cx.measuring.boxed_in.get(&owner).copied()])
        .flatten()
        .filter_map(|at| {
            let block = cx.blocks.get(&at)?;
            let pitch = pitch_of(cx.render.exporter.fonts, cx.props, block);
            let around = cx.matched.around.contains(&at);
            Some((at, Inside::of(cx.props, block, around, pitch)))
        })
        .collect()
}

/// Where the content of each page starts.
fn page_tops(extents: &Extents) -> HashMap<usize, i64> {
    let mut tops: HashMap<usize, i64> = HashMap::new();
    for (page, f) in extents.values().flatten() {
        let top = tops.entry(*page).or_insert(f.y);
        *top = f.y.min(*top);
    }
    tops
}

/// Where the content of each area of a slide starts, by the blocks of its
/// text: an area starts as a page does (D-1977-1).
fn area_tops(
    setup: &Setup<'_>,
    slides: &[Draft],
    extents: &Extents,
) -> HashMap<(Location, usize), i64> {
    let mut tops = HashMap::new();
    for made in slides {
        let of = setup.slides.slides.get(made.group);
        if of.is_none_or(|slide| slide.areas.is_none()) {
            continue;
        }
        let body = (&made.owners, &made.elsewhere);
        let areas = made.areas.iter();
        let areas = areas.map(|part| (&part.owners, &part.elsewhere));
        for (owners, elsewhere) in std::iter::once(body).chain(areas) {
            let mut firsts: HashMap<usize, i64> = HashMap::new();
            let blocks = owners.iter().chain(elsewhere);
            for (page, f) in blocks.filter_map(|l| extents.get(l)).flatten() {
                let top = firsts.entry(*page).or_insert(f.y);
                *top = f.y.min(*top);
            }
            for owner in owners {
                tops.extend(firsts.iter().map(|(page, top)| ((*owner, *page), *top)));
            }
        }
    }
    tops
}

/// The blocks of each text on any step, and what leaves it.
fn whole_texts(slides: &[Draft]) -> BTreeMap<TextOf, [Vec<Location>; 2]> {
    let mut whole: BTreeMap<TextOf, [Vec<Location>; 2]> = BTreeMap::new();
    for made in slides {
        let body = (None, &made.owners, &made.elsewhere);
        let areas = made.areas.iter();
        let areas = areas.map(|part| (Some(part.area), &part.owners, &part.elsewhere));
        for (area, owners, elsewhere) in std::iter::once(body).chain(areas) {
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
    whole
}

/// The blocks whose text is aligned.
fn aligned(slides: &[Draft]) -> HashSet<Location> {
    let texts = slides.iter().flat_map(|made| {
        let body = made.out.body.iter().map(|body| (body, &made.owners));
        let areas = made.out.areas.iter().zip(&made.areas);
        body.chain(areas.map(|(text, part)| (&text.body, &part.owners)))
    });
    texts
        .flat_map(|(text, owners)| text.paragraphs.iter().zip(owners))
        .filter(|(paragraph, _)| paragraph.align.is_some())
        .map(|(_, owner)| *owner)
        .collect()
}

/// Where each text starts and ends across its slide on any step.
fn sides(
    cx: &Cx<'_>,
    setup: &Setup<'_>,
    slides: &[Draft],
    whole: &BTreeMap<TextOf, [Vec<Location>; 2]>,
    inner: &Extents,
    list_insets: &HashMap<Location, i64>,
) -> HashMap<TextOf, (i64, i64)> {
    let aligned = aligned(slides);
    let x = |v: i64| (v as f64 * setup.scale.0).round() as i64;
    let mut sides = HashMap::new();
    for (at, [owners, _]) in whole {
        let across = owners.iter().filter_map(|owner| {
            let around = cx.measuring.boxed_in.get(owner).unwrap_or(owner);
            let (_, f) = inner.get(around)?.first()?;
            // PowerPoint may set a line a little wider than Folio does, which
            // a box as wide as its text would break.
            let right = match cx.measuring.fitted.contains(around) && !aligned.contains(owner) {
                true => setup.size.0,
                false => x(f.x + f.width),
            };
            // A text that is only a list starts where the list does, so that
            // its markers are inside the frame and its items as far in as the
            // slide master's levels (#1896).
            let list = list_insets.get(owner).zip(inner.get(owner)?.first());
            let left = list.map_or(f.x, |(inset, (_, own))| f.x.min(own.x - inset));
            Some((x(left), right))
        });
        if let Some(of) = across.reduce(|(a, b), (c, d)| (a.min(c), b.max(d))) {
            sides.insert(*at, of);
        }
    }
    sides
}

/// The size of the title on each of the deck's masters, where it sets one.
pub(super) fn title_sizes(setup: &Setup<'_>) -> Vec<Option<u32>> {
    let others = setup.others.iter().map(|(_, m)| m.title.size);
    std::iter::once(setup.master.title.size)
        .chain(others)
        .collect()
}

/// Sets the lines and the paragraphs of titles as far apart as layout does
/// (#2014).
pub(super) fn space_titles(
    cx: &Cx<'_>,
    setup: &Setup<'_>,
    slides: &mut [Draft],
    extents: &Extents,
    sets: &LineSets,
) {
    let sizes = title_sizes(setup);
    let above = title_spaces(slides, extents, sets, &sizes, |owner| {
        let block = cx.blocks.get(&owner)?;
        let leading = leading_of(cx.render.exporter.fonts, cx.props, block);
        let pitch = pitch_of(cx.render.exporter.fonts, cx.props, block);
        Some((Inside::of(cx.props, block, false, pitch), leading))
    });
    for (made, spaces) in slides.iter_mut().zip(above) {
        let size = made.title_size(&sizes);
        let paragraphs = made.out.title.iter_mut().flat_map(|t| &mut t.paragraphs);
        for ((paragraph, owner), space) in paragraphs.zip(&made.title_owners).zip(spaces) {
            paragraph.own_space = space.map(|space| rounded_space(space, setup.scale));
            let set = sets.get(owner).map(|set| set.resized(size));
            let percent = set.map(|set| set.percent);
            paragraph.line_percent = percent.filter(|percent| *percent != SINGLE);
        }
    }
}

/// The texts that PowerPoint's own anchor would not set where layout does on
/// every step.
pub(super) fn uneven(setup: &Setup<'_>, slides: &[Draft]) -> HashSet<TextOf> {
    let mut uneven = HashSet::new();
    let mut texts: HashMap<TextOf, &[Location]> = HashMap::new();
    for made in slides {
        for (area, owners, beside) in made.parts() {
            let at = (made.group, area);
            // Those with content beside them on any step, and those whose
            // steps hold different paragraphs. A step that shows none of a
            // text sets none of it elsewhere.
            if beside || !owners.is_empty() && *texts.entry(at).or_insert(owners) != owners {
                uneven.insert(at);
            }
        }
        // And those whose areas start at one height (`align-areas`,
        // D-2059-1), where PowerPoint, or a template's placeholders, would
        // align each by itself.
        let of = setup.slides.slides.get(made.group);
        if let Some(areas) = of.and_then(|s| s.areas.as_ref()) {
            let rows = (0..areas.areas.len()).filter(|n| areas.in_row(*n));
            uneven.extend(rows.map(|n| (made.group, (Some(n) != areas.body()).then_some(n))));
        }
    }
    uneven
}
