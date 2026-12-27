//! Slides taller than their page (SPEC §11.3): layout sets what does not fit
//! a slide on another page, but a PowerPoint slide is one, on which a
//! picture taller than the room below its text would cover the text and run
//! past the slide's foot. Such a slide is set as one page here, its pictures
//! as much smaller as makes it fit, or where that would leave too little of
//! them, its pictures and its text (#1797).

use std::collections::{BTreeMap, HashMap, HashSet};

use folio_component::{Abs, Location};
use folio_core::style::ComputedStyle;
use folio_core::text::CollectedParagraph;
use folio_ooxml::deck::{Frame, Shrink};

use super::EMU_PER_PT;
use super::extents::{Boxes, Extents};
use super::fit::{INSET_X, INSET_Y, Overflow, line_share};
use super::matched::Draft;
use super::place::{Free, FreeKind};
use super::seat::TEXT_SLACK;

/// The boxes of a build, the extents of its text and the lines of blocks.
type Set<'a> = (&'a mut Boxes, &'a mut Extents);
/// Those of the steps laid out by themselves, by slide and step.
type Steps<'a> = (
    &'a mut HashMap<(usize, u32), Boxes>,
    &'a mut HashMap<(usize, u32), Extents>,
);

/// The smallest share of its size a picture is made: below it, it would show
/// too little, and the slide stays as it is.
const LEAST_SHARE: f64 = 0.3;

/// The pictures made smaller, with their slides and the share of their size
/// they keep, and what the text of the other slides set as one page takes, by
/// slide.
#[derive(Default)]
pub(super) struct Smaller {
    pub(super) pictures: Vec<(Location, usize, f64)>,
    pub(super) text: HashMap<usize, LaidFor>,
}

/// What the page a tall slide is set as is laid out for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum LaidFor {
    /// Its text shrunk so.
    Shrunk(Shrink),
    /// The slides it is split into, each with the pictures in its text.
    Parts,
}

/// What share of its height text shrunk in PowerPoint keeps, its lines
/// `percent` of single spacing apart, in thousandths.
pub(super) fn height_share(shrunk: Shrink, percent: u32) -> f64 {
    f64::from(shrunk.font_scale) / 100_000.0 * line_share(shrunk.line_reduction, percent)
}

/// The space kept where a page of the slide ended, 12pt in EMU.
const JOIN: i64 = 152_400;

/// Sets the slides that overflow their page, and have pictures, on one page
/// each, a smaller picture keeping its alignment: `before` gives the share of
/// the width it loses that is before it, `in_lines` those of images in lines
/// ([`in_lines`]), and `above` how far below a block's top its first line
/// starts in PowerPoint, at the top of a page or not, and `percent` the
/// spacing of the lines of a slide's text. Where the pictures alone would be too small, and `slide-overflow` lets the text
/// shrink, both are made smaller by one ratio; where it may not shrink that
/// far, the slide is split, and only a picture taller than a slide is.
pub(super) fn fit_pictures(
    drafts: &[Draft],
    scale: (f64, f64),
    (boxes, extents): Set<'_>,
    (step_boxes, step_extents): Steps<'_>,
    (in_text, opened): (
        &HashSet<Location>,
        &HashMap<Location, [Option<Location>; 2]>,
    ),
    (before, in_lines, above): (
        impl Fn(Location) -> f64,
        impl Fn(&Extents) -> HashMap<Location, f64>,
        impl Fn(Location, bool) -> i64,
    ),
    percent: impl Fn(&HashSet<Location>) -> u32,
) -> Smaller {
    let mut out = Smaller::default();
    for steps in drafts.chunk_by(|a, b| a.group == b.group) {
        // Text on the lines of which shapes stand is where its lines are, and
        // text in a box where the box is; a picture's own box goes with it.
        let plain = |d: &Draft| {
            // Ruled lines alone move with their block, whole on its page and
            // with no picture among them.
            let moves = |f: &Free, extents: &Extents| {
                let boxes = |l: &Location| extents.get(l).map_or(&[][..], |e| e.as_slice());
                let [(page, own)] = boxes(&f.location) else {
                    return boxes(&f.location).is_empty();
                };
                let others = d.free.iter().filter(|o| !o.under_text());
                !others
                    .flat_map(|o| boxes(&o.location))
                    .any(|(on, o)| on == page && o.y < own.y + own.height && own.y < o.y + o.height)
            };
            let moves = |f: &Free| {
                moves(f, extents)
                    && (step_extents.get(&(d.group, d.step))).is_none_or(|step| moves(f, step))
            };
            let holds_text = |f: &Free| {
                let own = |o: &Free| o.location == f.location && !o.under_text();
                match &f.kind {
                    FreeKind::Backdrop(b) if b.only_lines() && moves(f) => false,
                    FreeKind::Backdrop(_) => !d.free.iter().any(own),
                    _ => f.under_text() || in_text.contains(&f.location),
                }
            };
            d.areas.is_empty() && d.title_in.is_none() && !d.free.iter().any(holds_text)
        };
        let Some(first) = steps.first().filter(|_| steps.iter().all(plain)) else {
            continue;
        };
        let end = first.body_frame.y + first.body_frame.height;
        let end = (end as f64 / scale.1) as i64;
        let texts: HashSet<Location> = steps.iter().flat_map(|d| d.owners.clone()).collect();
        let mut pictures: HashSet<Location> = steps
            .iter()
            .flat_map(|d| &d.free)
            .filter(|f| {
                matches!(
                    f.kind,
                    FreeKind::Picture(..) | FreeKind::Laid { math: None, .. } | FreeKind::Native(_)
                )
            })
            .map(|f| f.location)
            .filter(|l| !texts.contains(l))
            .collect();
        if pictures.is_empty() {
            continue;
        }
        let all: HashSet<Location> = steps
            .iter()
            .flat_map(|d| {
                let free = d.free.iter().flat_map(Free::placed_at);
                d.measured().chain(free).collect::<Vec<_>>()
            })
            .collect();
        // With the text of its grids and grouped elements.
        let all_texts: HashSet<Location> = steps
            .iter()
            .flat_map(|d| &d.free)
            .flat_map(|f| match &f.kind {
                FreeKind::Cells(cells) => cells.owners().collect(),
                FreeKind::Group(grouped) => grouped.owners().collect(),
                _ => Vec::new(),
            })
            .chain(texts.iter().copied())
            .collect();
        let of = Of {
            all: &all,
            before: &before,
            in_lines: &in_lines,
            above: &above,
            opened,
            texts: &texts,
            end,
            margin: first.fitting.margin,
            width: ((first.body_frame.width - 2 * INSET_X) as f64 / scale.0) as i64,
        };
        // What layout makes of the whole slide, then of each step laid out
        // by itself: its pictures are one size on every step.
        let own = |step: &Draft| (step.group, step.step);
        // Not one with text beside it on any step.
        let laid = steps.iter().filter_map(|step| step_extents.get(&own(step)));
        let beside: Vec<Location> = laid
            .chain(std::iter::once(&*extents))
            .flat_map(|extents| of.beside(&pictures, &all_texts, extents))
            .collect();
        pictures.retain(|l| !beside.contains(l));
        let mut fold = Fold::of(&of, &pictures, extents);
        let folds: Vec<Option<Fold<'_>>> = steps
            .iter()
            .map(|step| Some(Fold::of(&of, &pictures, step_extents.get(&own(step))?)))
            .collect();
        let every = || std::iter::once(&fold).chain(folds.iter().flatten());
        // A step without pictures is as it is.
        let share = every().filter_map(|f| f.share).reduce(f64::min);
        let overflows = every().any(|f| f.overflows);
        let Some(share) = share.filter(|_| overflows) else {
            continue;
        };
        let (share, text) = match share >= LEAST_SHARE {
            true => (share, None),
            false => {
                // Only where nothing but pictures stands in the text.
                let mut free = steps.iter().flat_map(|d| &d.free);
                let ratio = every().map(|f| f.ratio).fold(1.0, f64::min);
                if !free.all(|f| pictures.contains(&f.location)) {
                    continue;
                }
                let alone = every().map(|f| f.alone).fold(1.0, f64::min);
                let shrunk = first.fitting.shrinks_to(ratio, percent(&texts));
                match (shrunk, first.fitting.overflow) {
                    (Some(shrunk), _) if ratio >= LEAST_SHARE => {
                        (ratio, Some(LaidFor::Shrunk(shrunk)))
                    }
                    (_, Overflow::Auto | Overflow::Split)
                        if alone >= LEAST_SHARE
                            && steps.iter().all(|step| step.captions.is_empty()) =>
                    {
                        (alone, Some(LaidFor::Parts))
                    }
                    _ => continue,
                }
            }
        };
        out.text.extend(text.map(|text| (first.group, text)));
        let text = match text {
            Some(LaidFor::Shrunk(shrunk)) => height_share(shrunk, percent(&texts)),
            _ => 1.0,
        };
        (fold.share, fold.text) = (Some(share), text);
        fold.apply(&of, boxes, extents, scale);
        for (step, own_fold) in steps.iter().zip(folds) {
            let at = own(step);
            if let (Some(mut fold), Some(extents), Some(boxes)) =
                (own_fold, step_extents.get_mut(&at), step_boxes.get_mut(&at))
            {
                (fold.share, fold.text) = (Some(share), text);
                fold.apply(&of, boxes, extents, scale);
            }
        }
        let mut made: Vec<Location> = Vec::new();
        for free in steps.iter().flat_map(|d| &d.free) {
            let shrunk = share < 1.0 && pictures.contains(&free.location);
            if shrunk && !made.contains(&free.location) {
                made.push(free.location);
            }
        }
        out.pictures
            .extend(made.into_iter().map(|l| (l, first.group, share)));
    }
    out
}

/// The share of the width each image loses that is before it, where it is made
/// smaller: the images of a line keep the alignment of their paragraph
/// together, `shift` of what the line loses being before it, so that they
/// stand as far apart as their size makes them (#1842). For two images of a
/// line it may be less than 0 or more than 1.
pub(super) fn in_lines(
    paragraphs: &[CollectedParagraph],
    extents: &Extents,
    shift: impl Fn(&ComputedStyle) -> f64,
) -> HashMap<Location, f64> {
    let mut out = HashMap::new();
    for paragraph in paragraphs {
        let images: Vec<(Location, usize, Frame)> = paragraph
            .objects
            .iter()
            .filter(|object| object.image.is_some())
            .filter_map(|object| {
                let (page, frame) = extents.get(&object.location)?.first()?;
                Some((object.location, *page, *frame))
            })
            .collect();
        if images.is_empty() {
            continue;
        }
        let shift = shift(&paragraph.style);
        for (location, page, own) in &images {
            // Those of its line are beside it for half the height of the
            // lower one or more.
            let beside = images.iter().filter(|(_, on, f)| {
                let shared = (own.y + own.height).min(f.y + f.height) - own.y.max(f.y);
                on == page && 2 * shared >= own.height.min(f.height)
            });
            let (left, right) = beside.fold((own.x, own.x + own.width), |(left, right), f| {
                (left.min(f.2.x), right.max(f.2.x + f.2.width))
            });
            let kept = left as f64 + (right - left) as f64 * shift;
            out.insert(*location, (kept - own.x as f64) / own.width.max(1) as f64);
        }
    }
    out
}

/// What a slide holds.
struct Of<'a> {
    all: &'a HashSet<Location>,
    before: &'a dyn Fn(Location) -> f64,
    in_lines: &'a dyn Fn(&Extents) -> HashMap<Location, f64>,
    above: &'a dyn Fn(Location, bool) -> i64,
    /// The blocks whose text the picture that opens them stands above.
    opened: &'a HashMap<Location, [Option<Location>; 2]>,
    /// The blocks of its text.
    texts: &'a HashSet<Location>,
    /// Where its body ends down the page, in EMU, and the share of its room
    /// kept free (`slide-fit-margin`).
    end: i64,
    margin: f64,
    /// How wide the text is in its placeholder, which takes more lines there
    /// where layout sets it wider.
    width: i64,
}

/// How a slide's pages become one.
struct Fold<'a> {
    /// How far down each page moves, and its first page.
    pages: BTreeMap<usize, i64>,
    /// The stretches down the one page that pictures take, before they are
    /// made smaller.
    stretches: Vec<(i64, i64)>,
    /// The slide's pictures.
    pictures: &'a HashSet<Location>,
    /// What share of their size they keep: 1 on a slide that fits its page,
    /// 0 where no smaller picture would make it fit, `None` without any.
    share: Option<f64>,
    /// What share of its height the rest keeps, and where down the one page
    /// the first of either is.
    text: f64,
    origin: i64,
    /// The one share of its size at which all of it would fit its page.
    ratio: f64,
    /// The share at which each block of its text fits a slide with the
    /// pictures down to the next.
    alone: f64,
    /// Whether the slide does not fit its page.
    overflows: bool,
}

impl Of<'_> {
    /// The pictures with text of the slide, `texts`, in them or beside them.
    fn beside(
        &self,
        pictures: &HashSet<Location>,
        texts: &HashSet<Location>,
        extents: &Extents,
    ) -> Vec<Location> {
        let boxes = |l: &Location| extents.get(l).map_or(&[][..], |e| e.as_slice());
        let has_text = |picture: &&Location| {
            let Some((page, f)) = boxes(picture).first() else {
                return false;
            };
            let (from, to) = (f.y, f.y + f.height);
            texts.iter().any(|text| {
                // A figure's caption stands below the picture that opens it,
                // though its box holds both.
                if self
                    .opened
                    .get(picture)
                    .is_some_and(|o| o.contains(&Some(*text)))
                {
                    return false;
                }
                let own = boxes(text);
                let whole = own.iter().all(|(on, _)| on == page);
                own.iter().filter(|(on, _)| on == page).any(|(_, b)| {
                    let (a, b) = (b.y, b.y + b.height);
                    match extents.first_lines.get(text) {
                        // Its lines above or below what its box holds.
                        Some(line) if a <= from && to <= b && whole => {
                            line.baseline < to && line.baseline + line.reach > from
                        }
                        _ => a + TEXT_SLACK < to && from < b - TEXT_SLACK,
                    }
                })
            })
        };
        pictures.iter().filter(has_text).copied().collect()
    }
}

impl<'a> Fold<'a> {
    fn of(of: &Of<'_>, pictures: &'a HashSet<Location>, extents: &Extents) -> Self {
        let boxes = |l: &Location| extents.get(l).map_or(&[][..], |e| e.as_slice());
        // Each page's stretch of content.
        let mut ends: BTreeMap<usize, (i64, i64)> = BTreeMap::new();
        for (page, f) in of.all.iter().flat_map(boxes) {
            let end = ends.entry(*page).or_insert((f.y, f.y + f.height));
            *end = (end.0.min(f.y), end.1.max(f.y + f.height));
        }
        let mut pages = BTreeMap::new();
        let mut reached: Option<i64> = None;
        for (page, (top, bottom)) in &ends {
            let down = reached.map_or(0, |reached| reached + JOIN - top);
            pages.insert(*page, down);
            reached = Some(bottom + down);
        }
        // The body starts where its text does, and is fitted as any is.
        let start = of
            .texts
            .iter()
            .filter_map(|l| {
                let (page, f) = boxes(l).first()?;
                // Below half its leading, where PowerPoint's first line is,
                // which layout leaves out at the top of a page.
                let opens = ends.get(page).is_some_and(|(top, _)| f.y <= *top);
                // A one-column set leaves it out too (D-1344-3).
                let opens = opens || extents.unled.contains(l);
                Some((*page, f.y, (of.above)(*l, opens)))
            })
            .min()
            .filter(|(page, ..)| Some(page) == ends.keys().next());
        let opens = start.map(|(_, y, above)| y + above);
        let (start, above) = start.map_or((0, 0), |(_, y, above)| (y, above));
        // A point is left for what rounding adds. The text does without the
        // half leading too.
        let mut room =
            (of.end - start - above - INSET_Y - 12_700).max(0) as f64 * (1.0 - of.margin);
        // As the text is measured in its placeholder ([`measure_in`]).
        let widest = of.texts.iter().flat_map(boxes).map(|(_, f)| f.width).max();
        if let Some(widest) = widest.filter(|w| *w > of.width) {
            room *= of.width.max(1) as f64 / widest as f64;
        }
        // Only what overflows the page is made to fit.
        let reached = reached.unwrap_or(0);
        let overflows = pages.len() > 1 || reached > of.end + TEXT_SLACK;
        let over = reached - (start + above + room as i64);
        let place = |(page, f): &(usize, Frame)| {
            let y = f.y + pages[page];
            (y, y + f.height)
        };
        let mut stretches: Vec<(i64, i64)> = pictures
            .iter()
            .filter_map(|l| boxes(l).first().map(place))
            .collect();
        stretches.sort_unstable();
        let mut merged: Vec<(i64, i64)> = Vec::with_capacity(stretches.len());
        for (from, to) in stretches {
            match merged.last_mut() {
                Some(last) if from <= last.1 => last.1 = last.1.max(to),
                _ => merged.push((from, to)),
            }
        }
        let height: i64 = merged.iter().map(|(from, to)| to - from).sum();
        // All of it is from the first text or the first picture on.
        let first = merged.first().map(|(from, _)| *from);
        let origin = opens.into_iter().chain(first).min().unwrap_or(0);
        let whole = room + (start + above - origin) as f64;
        let ratio = whole / (reached - origin).max(1) as f64;
        // Each block of the text with the pictures down to the next, and the
        // first with those above it, which share its slide.
        let mut tops: Vec<i64> = of
            .texts
            .iter()
            .filter_map(|l| boxes(l).first().map(place))
            .map(|(top, _)| top)
            .chain([reached])
            .collect();
        tops.sort_unstable();
        tops[0] = origin;
        let mut alone = 1.0_f64;
        for block in tops.windows(2) {
            let within = |(from, to): &(i64, i64)| (to.min(&block[1]) - from.max(&block[0])).max(0);
            let taken: i64 = merged.iter().map(within).sum();
            if taken > 0 {
                let text = block[1] - block[0] - taken;
                alone = alone.min((room.min(whole) - text as f64) / taken as f64);
            }
        }
        let share = (height > 0).then(|| match overflows {
            false => 1.0,
            true => ((height - over) as f64 / height as f64).clamp(0.0, 1.0),
        });
        Self {
            pages,
            stretches: merged,
            pictures,
            share,
            text: 1.0,
            origin,
            ratio: ratio.clamp(0.0, 1.0),
            alone,
            overflows,
        }
    }

    fn share(&self) -> f64 {
        self.share.unwrap_or(1.0)
    }

    /// Where a place on a page of the slide is on its one page.
    fn down(&self, page: usize, y: i64) -> i64 {
        let y = y + self.pages.get(&page).copied().unwrap_or(0);
        let taken: i64 = self
            .stretches
            .iter()
            .map(|(from, to)| (y.min(*to) - from).max(0))
            .sum();
        let rest = (y - self.origin).max(0) - taken;
        let less = taken as f64 * (1.0 - self.share()) + rest as f64 * (1.0 - self.text);
        y - less.round() as i64
    }

    fn apply(&self, of: &Of<'_>, boxes: &mut Boxes, extents: &mut Extents, scale: (f64, f64)) {
        let one = self.pages.keys().next().copied().unwrap_or(0);
        // As the images stand on these pages: a step may leave some out.
        let in_lines = (of.in_lines)(extents);
        for location in of.all {
            let Some(own) = extents.boxes.get_mut(location) else {
                continue;
            };
            let mut broken = false;
            let Some((first, before)) = own.first().copied() else {
                continue;
            };
            let smaller = self.pictures.contains(location);
            let beside = in_lines.get(location).copied();
            let beside = beside.unwrap_or_else(|| (of.before)(*location));
            // The box of a part of a broken block that holds its first line,
            // as a figure's caption does under all else the figure holds.
            let line = extents.first_lines.get(location).copied();
            let part = own.iter().enumerate().skip(1).position(|(i, (page, f))| {
                let holds = |y: i64| f.y <= y && y <= f.y + f.height;
                let inside = |(on, o): &(usize, Frame)| {
                    on == page && o.y <= f.y && f.y + f.height <= o.y + o.height
                };
                own[..i].iter().any(inside)
                    && line.is_some_and(|l| {
                        l.page == *page && holds(l.baseline) && holds(l.baseline + l.reach)
                    })
            });
            let part = part.map(|at| at + 1);
            for (page, f) in own.iter_mut() {
                let bottom = self.down(*page, f.y + f.height);
                f.y = self.down(*page, f.y);
                f.height = bottom - f.y;
                if smaller {
                    let width = (f.width as f64 * self.share()).round() as i64;
                    f.x += ((f.width - width) as f64 * beside).round() as i64;
                    f.width = width;
                }
                broken |= *page != first;
                *page = one;
            }
            // One that layout broke is whole now: its box holds all its parts,
            // and its first line says no more where the last is, but for a
            // part that is whole.
            if broken {
                let part = part.map(|at| own[at]);
                let whole = own.drain(..).reduce(|(page, a), (_, b)| {
                    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
                    let width = (a.x + a.width).max(b.x + b.width) - x;
                    let height = (a.y + a.height).max(b.y + b.height) - y;
                    let joined = Frame {
                        x,
                        y,
                        width,
                        height,
                    };
                    (page, joined)
                });
                own.extend(whole);
                own.extend(part);
                if part.is_none() {
                    extents.first_lines.remove(location);
                }
            }
            let after = own[0].1;
            if let Some(line) = extents.first_lines.get_mut(location) {
                let last = self.down(line.page, line.baseline + line.reach);
                line.baseline = self.down(line.page, line.baseline);
                line.reach = last - line.baseline;
                line.page = one;
            }
            if let Some((origin, size, _)) = boxes.get_mut(location) {
                let pt = |v: i64| v as f64 / EMU_PER_PT;
                origin.y += Abs::pt(pt(after.y - before.y)) * scale.1;
                size.height += Abs::pt(pt(after.height - before.height)) * scale.1;
                if smaller {
                    origin.x += size.width * ((1.0 - self.share()) * beside);
                    size.width = size.width * self.share();
                }
            }
        }
    }
}
