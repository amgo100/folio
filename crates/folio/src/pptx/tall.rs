//! Slides taller than their page (SPEC §11.3): layout sets what does not fit
//! a slide on another page, but a PowerPoint slide is one, on which a
//! picture taller than the room below its text would cover the text and run
//! past the slide's foot. Such a slide is set as one page here, its pictures
//! as much smaller as makes it fit.

use super::*;

/// The boxes of a build, the extents of its text and the lines of blocks.
type Set<'a> = (&'a mut Boxes, &'a mut Extents, &'a mut Baselines);
/// Those of the steps laid out by themselves, by slide and step.
type Steps<'a> = (
    &'a mut HashMap<(usize, u32), Boxes>,
    &'a mut HashMap<(usize, u32), (Extents, Baselines)>,
);

/// The smallest share of its size a picture is made: below it, it would show
/// too little, and the slide stays as it is.
const LEAST_SHARE: f64 = 0.3;

/// The space kept where a page of the slide ended, 12pt in EMU.
const JOIN: i64 = 152_400;

/// Sets the slides that overflow their page, and have pictures, on one page
/// each, a smaller picture keeping its alignment: `before` gives the share of
/// the width it loses that is before it. Gives the pictures it made smaller,
/// with their slides.
pub(super) fn fit_pictures(
    drafts: &[Draft],
    scale: (f64, f64),
    (boxes, extents, baselines): Set<'_>,
    (step_boxes, step_extents): Steps<'_>,
    in_text: &HashSet<Location>,
    before: impl Fn(Location) -> f64,
) -> Vec<(Location, usize)> {
    let mut out = Vec::new();
    for steps in drafts.chunk_by(|a, b| a.group == b.group) {
        // Text on the lines of which shapes stand is where its lines are.
        let plain = |d: &Draft| {
            let on_lines =
                |f: &Free| matches!(f.kind, FreeKind::Inline(_)) || in_text.contains(&f.location);
            d.areas.is_empty() && d.title_in.is_none() && !d.free.iter().any(on_lines)
        };
        let Some(first) = steps.first().filter(|_| steps.iter().all(plain)) else {
            continue;
        };
        let end = first.body_frame.y + first.body_frame.height;
        let end = (end as f64 / scale.1) as i64;
        let texts: HashSet<Location> = steps.iter().flat_map(|d| d.owners.clone()).collect();
        let pictures: HashSet<Location> = steps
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
        let of = Of {
            all: &all,
            pictures: &pictures,
            before: &before,
            texts: &texts,
            end,
            margin: first.fitting.margin,
            width: ((first.body_frame.width - 2 * INSET_X) as f64 / scale.0) as i64,
        };
        // What layout makes of the whole slide, then of each step laid out
        // by itself: its pictures are one size on every step.
        let own = |step: &Draft| (step.group, step.step);
        let mut fold = Fold::of(&of, extents, baselines);
        let mut folds: Vec<Option<Fold>> = Vec::with_capacity(steps.len());
        for step in steps {
            let laid = step_extents.get(&own(step));
            folds.push(laid.map(|(extents, lines)| Fold::of(&of, extents, lines)));
        }
        let every = || std::iter::once(&fold).chain(folds.iter().flatten());
        let share = every().map(|f| f.share).fold(1.0, f64::min);
        if share < LEAST_SHARE || !every().any(|f| f.overflows) {
            continue;
        }
        fold.share = share;
        fold.apply(&of, boxes, extents, baselines, scale);
        for (step, own_fold) in steps.iter().zip(folds) {
            let at = own(step);
            if let (Some(mut fold), Some((extents, baselines)), Some(boxes)) =
                (own_fold, step_extents.get_mut(&at), step_boxes.get_mut(&at))
            {
                fold.share = share;
                fold.apply(&of, boxes, extents, baselines, scale);
            }
        }
        let mut made: Vec<Location> = Vec::new();
        for free in steps.iter().flat_map(|d| &d.free) {
            let shrunk = share < 1.0 && fold.shrinks(free.location);
            if shrunk && !made.contains(&free.location) {
                made.push(free.location);
            }
        }
        out.extend(made.into_iter().map(|l| (l, first.group)));
    }
    out
}

/// What a slide holds.
struct Of<'a> {
    all: &'a HashSet<Location>,
    pictures: &'a HashSet<Location>,
    before: &'a dyn Fn(Location) -> f64,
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
struct Fold {
    /// How far down each page moves, and its first page.
    pages: BTreeMap<usize, i64>,
    /// The stretches down the one page that pictures take, before they are
    /// made smaller.
    stretches: Vec<(i64, i64)>,
    /// The pictures in them.
    pictures: HashSet<Location>,
    /// What share of their size they keep: 1 on a slide that fits its page,
    /// 0 where no smaller picture would make it fit.
    share: f64,
    /// Whether the slide does not fit its page.
    overflows: bool,
}

impl Fold {
    fn of(of: &Of<'_>, extents: &Extents, baselines: &Baselines) -> Self {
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
            .filter_map(|l| boxes(l).first())
            .map(|(page, f)| (*page, f.y))
            .min()
            .filter(|(page, _)| Some(page) == ends.keys().next())
            .map_or(0, |(_, y)| y);
        // A point is left for what rounding adds.
        let mut room = (of.end - start - INSET_Y - 12_700).max(0) as f64 * (1.0 - of.margin);
        // As the text is measured in its placeholder ([`measure_in`]).
        let widest = of.texts.iter().flat_map(boxes).map(|(_, f)| f.width).max();
        if let Some(widest) = widest.filter(|w| *w > of.width) {
            room *= of.width.max(1) as f64 / widest as f64;
        }
        // Only what overflows the page is made to fit.
        let reached = reached.unwrap_or(0);
        let overflows = pages.len() > 1 || reached > of.end + TEXT_SLACK;
        let over = reached - (start + room as i64);
        let place = |(page, f): &(usize, Frame)| {
            let y = f.y + pages[page];
            (y, y + f.height)
        };
        let texts: Vec<(Location, (i64, i64))> = of
            .texts
            .iter()
            .flat_map(|l| boxes(l).iter().map(|b| (*l, place(b))))
            .collect();
        let mut pictures = HashSet::new();
        let mut stretches: Vec<(i64, i64)> = Vec::new();
        for location in of.pictures {
            // Not one with text of the slide in it or beside it.
            let Some((from, to)) = boxes(location).first().map(place) else {
                continue;
            };
            let page = boxes(location).first().map(|(page, _)| *page);
            let beside = texts.iter().any(|(text, (a, b))| {
                // A figure's box holds its picture and its caption's lines,
                // which stand above or below the picture.
                // One it shares no page with is on another part of the box.
                if *a <= from && to <= *b && boxes(text).len() > 1 {
                    return false;
                }
                if *a <= from
                    && to <= *b
                    && let Some((first, last)) = baselines.get(text)
                {
                    let moved = page.map_or(0, |page| pages[&page]);
                    return first + moved < to && last + moved > from;
                }
                a + TEXT_SLACK < to && from < b - TEXT_SLACK
            });
            if beside {
                continue;
            }
            pictures.insert(*location);
            stretches.push((from, to));
        }
        stretches.sort_unstable();
        let mut merged: Vec<(i64, i64)> = Vec::with_capacity(stretches.len());
        for (from, to) in stretches {
            match merged.last_mut() {
                Some(last) if from <= last.1 => last.1 = last.1.max(to),
                _ => merged.push((from, to)),
            }
        }
        let height: i64 = merged.iter().map(|(from, to)| to - from).sum();
        let share = match overflows {
            false => 1.0,
            true if height <= 0 => 0.0,
            true => ((height - over) as f64 / height as f64).clamp(0.0, 1.0),
        };
        Self {
            pages,
            stretches: merged,
            pictures,
            share,
            overflows,
        }
    }

    fn shrinks(&self, location: Location) -> bool {
        self.pictures.contains(&location)
    }

    /// Where a place on a page of the slide is on its one page.
    fn down(&self, page: usize, y: i64) -> i64 {
        let y = y + self.pages.get(&page).copied().unwrap_or(0);
        let taken: i64 = self
            .stretches
            .iter()
            .map(|(from, to)| (y.min(*to) - from).max(0))
            .sum();
        y - (taken as f64 * (1.0 - self.share)).round() as i64
    }

    fn apply(
        &self,
        of: &Of<'_>,
        boxes: &mut Boxes,
        extents: &mut Extents,
        baselines: &mut Baselines,
        scale: (f64, f64),
    ) {
        let one = self.pages.keys().next().copied().unwrap_or(0);
        for location in of.all {
            let Some(own) = extents.get_mut(location) else {
                continue;
            };
            let Some((page, before)) = own.first().copied() else {
                continue;
            };
            let smaller = self.shrinks(*location);
            let beside = (of.before)(*location);
            for (page, f) in own.iter_mut() {
                let bottom = self.down(*page, f.y + f.height);
                f.y = self.down(*page, f.y);
                f.height = bottom - f.y;
                if smaller {
                    let width = (f.width as f64 * self.share).round() as i64;
                    f.x += ((f.width - width) as f64 * beside).round() as i64;
                    f.width = width;
                }
                *page = one;
            }
            let after = own[0].1;
            if let Some((first, last)) = baselines.get_mut(location) {
                *first = self.down(page, *first);
                *last = self.down(page, *last);
            }
            if let Some((origin, size, _)) = boxes.get_mut(location) {
                let pt = |v: i64| v as f64 / EMU_PER_PT;
                origin.y += Abs::pt(pt(after.y - before.y)) * scale.1;
                size.height += Abs::pt(pt(after.height - before.height)) * scale.1;
                if smaller {
                    origin.x += size.width * ((1.0 - self.share) * beside);
                    size.width = size.width * self.share;
                }
            }
        }
    }
}
