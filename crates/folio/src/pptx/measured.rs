//! Where the text of a slide stands in Folio's layout, and the spaces
//! between its paragraphs.

use std::collections::{BTreeMap, HashMap, HashSet};

use folio_component::{Abs, Location};
use folio_core::layout::AlignContent;
use folio_core::style::Properties;
use folio_core::text::{TextBlock, TextFlow};
use folio_ooxml::deck::{Frame, Shrink, TextBody};
use folio_ooxml::theme::Rgb;

use super::extents::{Extents, FirstLine};
use super::fit::{TooTall, line_share, shrinking};
use super::lines::{LineSet, SINGLE, TextLine, Whole};
use super::looks::Look;
use super::matched::Draft;
use super::seat::{OPENS, TEXT_SLACK, across, laid_within};
use super::{EMU_PER_PT, tall};
use crate::office_shapes::emu;

/// Every box of the settled layout pass, with its page.
#[derive(Clone, Copy)]
pub(super) struct Measured<'a> {
    pub extents: &'a Extents,
    /// The blocks each inline picture is in, which it opens where it
    /// stands at the block's top.
    pub opened: &'a HashMap<Location, [Option<Location>; 2]>,
    /// Whether its lines have PowerPoint's single spacing, as on a template
    /// and in the cells of a table, rather than layout's ([`LineSet::percent`]).
    pub natural: bool,
    /// The share of its height in Folio's layout that each block's text
    /// takes in PowerPoint's single spacing.
    pub tighter: &'a HashMap<Location, f64>,
    /// How tall a line of each block is in PowerPoint's single spacing, in
    /// EMU.
    pub singles: &'a HashMap<Location, i64>,
    /// The leading of each block's lines, half of which layout sets above
    /// its first.
    pub leadings: &'a HashMap<Location, i64>,
    /// Where the content of each page starts: layout leaves out half the
    /// leading above a line there, on the deck's first slide too
    /// (D-1957-1).
    pub tops: &'a HashMap<usize, i64>,
    /// Where the content of its area starts on each page, for the blocks of
    /// a slide set by areas, each of which leaves it out too (D-1977-1).
    pub area_tops: &'a HashMap<(Location, usize), i64>,
    /// Whether each of the text's paragraphs has its lines as far apart as
    /// layout has them, their leading with them; empty where none has.
    pub exact: &'a [bool],
    /// How each block's lines stand in Folio's layout, where shapes stand
    /// on lines.
    pub line_sets: &'a HashMap<Location, LineSet>,
    /// How many times the size of layout's page the slide is down it.
    pub scale: f64,
    /// Whether fitting counts the room paragraphs keep for what layout
    /// sets between them ([`Self::gaps`]).
    pub keep_room: bool,
    /// The space kept above each block below another, in EMU, where
    /// the deck writes it ([`natural_spaces`]).
    pub spaces: Option<&'a HashMap<Location, i64>>,
    /// The figures that picture placeholders hold whole, and their
    /// pictures: the text around them closes up.
    pub vacated: &'a HashSet<Location>,
    /// The box drawn behind the text of each block that stands in one, and
    /// which of them are as wide as their text.
    pub boxed_in: &'a HashMap<Location, Location>,
    pub fitted: &'a HashSet<Location>,
    /// How far in from the start of its list, in its column, the text of
    /// each block with hanging markers stands, in EMU.
    pub list_insets: &'a HashMap<Location, i64>,
}

/// Where a block's text stands in its box ([`inner_extents`]).
pub(super) struct Inside {
    /// Its borders and padding: left, top, right, bottom. Either side only
    /// for one whose box is drawn, as PowerPoint indents lists itself.
    padding: [i64; 4],
    /// Where its lines stand in a box taller than they are, where they are
    /// all it holds.
    align: AlignContent,
    /// How tall a line is in PowerPoint.
    pitch: i64,
}

impl Inside {
    pub(super) fn of(props: &Properties, block: &TextBlock, drawn: bool, pitch: i64) -> Self {
        let [left, top, right, bottom] = Look::of(props, block, Rgb(0xff, 0xff, 0xff)).padding;
        let boxed = folio_core::layout::BlockBox::for_office(&block.style, props, block.span);
        let alone = block
            .children
            .iter()
            .all(|child| matches!(child, TextFlow::Paragraph(_)));
        Self {
            padding: match drawn {
                true => [left, top, right, bottom],
                false => [0, top, 0, bottom],
            },
            align: match alone && boxed.min_height > Abs::zero() {
                true => boxed.align_content,
                false => AlignContent::Start,
            },
            pitch,
        }
    }
}

/// The boxes of `extents` with those of text less what stands around the
/// text: the borders and padding of its block, and the room above and
/// below its lines (`baselines`) in a block that places them by
/// `align-content`.
pub(super) fn inner_extents(extents: &Extents, insides: &HashMap<Location, Inside>) -> Extents {
    let mut out = extents.clone();
    for (location, inside) in insides {
        let Some(boxes) = out.boxes.get_mut(location) else {
            continue;
        };
        let broken = boxes.windows(2).any(|w| w[0].0 != w[1].0);
        let Some((_, frame)) = boxes.first_mut() else {
            continue;
        };
        let [left, top, right, bottom] = inside.padding;
        let bottom = if broken { 0 } else { bottom };
        frame.x += left;
        frame.y += top;
        frame.width = (frame.width - left - right).max(0);
        frame.height = (frame.height - top - bottom).max(0);
        let Some(line) = out.first_lines.get(location).filter(|_| !broken) else {
            continue;
        };
        let height = line.reach + inside.pitch;
        let free = frame.height - height;
        if free > 0 && inside.align != AlignContent::Start {
            frame.y += match inside.align {
                AlignContent::Center => free / 2,
                _ => free,
            };
            frame.height = height;
        }
    }
    out
}

/// Where the part of a block that holds its own text starts on a page whose
/// box of the block is `frame`, if other text of `owners` stands in the
/// block above it, as words in a figure do above its caption (#1772).
fn own_part(
    extents: &Extents,
    owners: &[Location],
    owner: Location,
    page: usize,
    frame: Frame,
) -> Option<i64> {
    let on_page = |l: &Location| {
        let boxes = extents.get(l).map_or(&[][..], |e| e.as_slice());
        boxes.iter().filter(|(p, _)| *p == page).map(|(_, f)| *f)
    };
    let line = extents
        .first_lines
        .get(&owner)
        .filter(|f| f.page == page)?
        .baseline;
    let part = on_page(&owner)
        .filter(|f| f.y > frame.y && f.y <= line && line <= f.y + f.height)
        .map(|f| f.y)
        .max()?;
    owners
        .iter()
        .filter(|o| **o != owner)
        .flat_map(on_page)
        .any(|f| f.y >= frame.y && f.y + f.height <= part && f.height > 0)
        .then_some(part)
}

/// The space PowerPoint keeps above each block of a text, in EMU, but for the
/// topmost, for its first line to stand as far below the last line before it
/// as in layout: down from the foot of what is nearest above it, another
/// block or something that leaves the text (`elsewhere`), on its page, with
/// the half of its lines' leading (`leadings`) above its first line and,
/// below another block, the half below that one's last, corrected by how
/// much PowerPoint's lines take beyond layout's there (`line_sets`, #1960).
pub(super) fn natural_spaces(
    owners: &[Location],
    elsewhere: &[Location],
    extents: &Extents,
    leadings: &HashMap<Location, i64>,
    line_sets: &HashMap<Location, LineSet>,
) -> Vec<(Location, i64)> {
    let half = |l: &Location| leadings.get(l).map_or(0, |leading| leading / 2);
    // What leaves the text has no line of PowerPoint's in it.
    let under = |l: &Location| {
        let set = line_sets.get(l).filter(|_| owners.contains(l));
        // The leading below a set's last line is below its box already.
        let half = match extents.unled_below.contains(l) {
            true => 0,
            false => half(l),
        };
        half - set.map_or(0, LineSet::deeper)
    };
    let boxes = |l: &Location| extents.get(l).map_or(&[][..], |e| e.as_slice());
    let first = |l: &Location| boxes(l).first().copied();
    let topmost = owners
        .iter()
        .filter_map(|o| first(o).map(|(page, f)| (page, f.y)))
        .min();
    let mut out: Vec<(Location, i64)> = Vec::with_capacity(owners.len());
    for (i, owner) in owners.iter().enumerate() {
        if owners[..i].contains(owner) {
            continue;
        }
        let Some((page, mut frame)) = first(owner) else {
            continue;
        };
        if let Some(part) = own_part(extents, owners, *owner, page, frame) {
            frame.y = part;
        }
        if topmost == Some((page, frame.y)) {
            continue;
        }
        let foot = owners
            .iter()
            .chain(elsewhere)
            .filter(|l| *l != owner)
            .flat_map(|l| boxes(l).iter().map(move |(p, f)| (l, p, f)))
            .filter(|(_, p, f)| **p == page && across(**f, frame))
            .map(|(l, _, f)| (f.y + f.height, under(l)))
            .filter(|(foot, _)| *foot <= frame.y + TEXT_SLACK)
            .max();
        // The leading above a set's first line is above its box already.
        let above = match extents.unled.contains(owner) {
            true => 0,
            false => half(owner),
        } + line_sets.get(owner).map_or(0, LineSet::lower);
        let space = match foot {
            Some((foot, below)) => ((frame.y - foot).max(0) + below + above).max(0),
            // Layout drops the space at the top of the pages after the
            // first, which are one slide here.
            None => match out.last() {
                Some((_, last)) if topmost.is_some_and(|(first, _)| page > first) => *last,
                _ => above.max(0),
            },
        };
        out.push((*owner, space));
    }
    out
}

/// The space PowerPoint keeps above each paragraph of each slide's title, in
/// EMU, as [`natural_spaces`] has it for body text, on every step of a slide
/// alike. A template's part has the title size of its slide's master
/// (`sizes`). `inside` says how a block's text stands in its box, and its
/// leading.
pub(super) fn title_spaces(
    slides: &[Draft],
    extents: &Extents,
    line_sets: &HashMap<Location, LineSet>,
    sizes: &[Option<u32>],
    inside: impl Fn(Location) -> Option<(Inside, i64)>,
) -> Vec<Vec<Option<i64>>> {
    // The blocks of each title on any step.
    let mut whole: BTreeMap<usize, Vec<Location>> = BTreeMap::new();
    for made in slides {
        let of = whole.entry(made.group).or_default();
        for owner in &made.title_owners {
            if !of.contains(owner) {
                of.push(*owner);
            }
        }
    }
    let mut spaces: HashMap<(usize, Location), i64> = HashMap::new();
    for made in slides {
        // Once a slide, and only for a title of several blocks.
        let Some(owners) = whole.remove(&made.group).filter(|of| of.len() > 1) else {
            continue;
        };
        let size = made.title_size(sizes);
        let mut own = Extents::default();
        let (mut insides, mut leadings) = (HashMap::new(), HashMap::new());
        let mut sets = HashMap::new();
        for owner in &owners {
            if let Some(boxes) = extents.boxes.get(owner) {
                own.boxes.insert(*owner, boxes.clone());
            }
            if let Some(line) = extents.first_lines.get(owner) {
                own.first_lines.insert(*owner, *line);
            }
            if extents.unled.contains(owner) {
                own.unled.insert(*owner);
            }
            if extents.unled_below.contains(owner) {
                own.unled_below.insert(*owner);
            }
            if let Some((inside, leading)) = inside(*owner) {
                insides.insert(*owner, inside);
                leadings.insert(*owner, leading);
            }
            if let Some(set) = line_sets.get(owner) {
                sets.insert(*owner, set.resized(size));
            }
        }
        let inner = inner_extents(&own, &insides);
        for (owner, space) in natural_spaces(&owners, &[], &inner, &leadings, &sets) {
            spaces.insert((made.group, owner), space);
        }
    }
    slides
        .iter()
        .map(|made| {
            let owners = &made.title_owners;
            let space = |(i, owner): (usize, &Location)| {
                let space = spaces.get(&(made.group, *owner)).copied();
                space.filter(|space| *space > 0 && !owners[..i].contains(owner))
            };
            owners.iter().enumerate().map(space).collect()
        })
        .collect()
}

/// A space above a paragraph in hundredths of a point, to a tenth of one.
pub(super) fn rounded_space(emu: i64, scale: (f64, f64)) -> u32 {
    space_points(emu, scale).saturating_add(5) / 10 * 10
}

impl Measured<'_> {
    /// The part of a block's leading that layout sets above its first line
    /// and PowerPoint does not, its text starting at `top` on `page`.
    fn half_leading(&self, owner: &Location, page: usize, top: i64) -> i64 {
        let first = self.area_tops.get(&(*owner, page));
        let first = first.or_else(|| self.tops.get(&page));
        if first.is_some_and(|first| top <= *first) || self.extents.unled.contains(owner) {
            return 0;
        }
        self.leadings.get(owner).map_or(0, |leading| leading / 2)
    }

    /// Whether the lines of the text's `i`th paragraph are set exactly as
    /// far apart as layout has them.
    pub(super) fn is_exact(&self, i: usize) -> bool {
        self.exact.get(i).copied().unwrap_or(false)
    }

    /// Where a text starts, on its first page, beside what is laid out
    /// (`laid`): the page, the top of its first block's text, and how far
    /// below it PowerPoint's line starts, below its leading there, and how
    /// much of that line is above its text ([`Self::blank`]).
    /// Layout's baselines say where it starts, where they are known.
    pub(super) fn start(
        &self,
        owners: &[Location],
        laid: &[(Location, usize, Frame)],
    ) -> Option<(usize, i64, i64, i64)> {
        let boxes = |l: &Location| self.extents.get(l).map_or(&[][..], |e| e.as_slice());
        owners
            .iter()
            .enumerate()
            .flat_map(|(i, o)| boxes(o).iter().map(move |(p, f)| (i, *o, *p, *f)))
            .map(|(i, owner, page, f)| {
                // Shapes on its lines meet them where its baselines are.
                let exact = self.on_lines(owner).filter(|_| self.is_exact(i));
                if let Some((_, top, _)) = exact.filter(|(p, ..)| *p == page) {
                    return (page, top, 0, 0);
                }
                let top = self.text_top(owners, owner, page, f, laid);
                let line = self.on_first_line(owner).filter(|_| !self.is_exact(i));
                let above = match line.filter(|(p, ..)| *p == page) {
                    // Clear of what opens its block, such as an image on
                    // its line.
                    Some((_, line, _)) if top > f.y => (line - top).max(-self.blank(owner)),
                    Some((_, line, _)) => line - top,
                    None if self.is_exact(i) => 0,
                    None => self.half_leading(&owner, page, top),
                };
                let blank = if self.is_exact(i) {
                    0
                } else {
                    self.blank(owner)
                };
                (page, top, above, blank)
            })
            .min_by_key(|(page, top, ..)| (*page, *top))
    }

    /// How far apart the lines of a block stand on its first page, in
    /// points, with where they start and how they are set.
    fn lines_of(&self, owner: Location) -> Option<(f64, &FirstLine, &LineSet)> {
        let set = self.line_sets.get(&owner)?;
        let first = self.extents.first_lines.get(&owner)?;
        let reach = first.reach as f64 / EMU_PER_PT;
        Some((set.pitch(reach, set.count(first)), first, set))
    }

    /// The line of the blocks `owners` that lacks the most room to stay
    /// whole in PowerPoint.
    pub(super) fn whole(&self, owners: &[Location]) -> Option<Whole> {
        Whole::most(owners.iter().filter_map(|o| self.line_sets.get(o)?.whole))
    }

    /// The exact line spacing of a block's text on a slide, in hundredths
    /// of a point, which sets its lines as far apart as layout does.
    pub(super) fn line_spacing(&self, owner: Location) -> Option<u32> {
        let (pitch, _, set) = self.lines_of(owner)?;
        Some(set.spacing(pitch))
    }

    /// The spacing of a block's lines, in thousandths of a percent of
    /// PowerPoint's single spacing.
    pub(super) fn percent(&self, owner: Location) -> u32 {
        let set = self.line_sets.get(&owner).filter(|_| !self.natural);
        set.map_or(SINGLE, |set| set.percent)
    }

    /// That spacing for a paragraph of the block, where the deck sets it.
    pub(super) fn line_percent(&self, owner: Location) -> Option<u32> {
        (!self.natural).then(|| self.percent(owner))
    }

    /// The share of its height in Folio's layout that a block's text takes
    /// in PowerPoint, by its lines' spacing.
    pub(super) fn tighter(&self, owner: Location) -> f64 {
        match self.line_sets.contains_key(&owner) && !self.natural {
            true => 1.0,
            false => self.tighter.get(&owner).copied().unwrap_or(1.0),
        }
    }

    /// How much less of its height the last line of a block takes at the end
    /// of a text in PowerPoint, in EMU of layout's page.
    pub(super) fn cut(&self, owner: Location) -> i64 {
        let set = self.line_sets.get(&owner).filter(|_| !self.natural);
        set.map_or(0, LineSet::cut)
    }

    /// Whether a text is one line of one block.
    pub(super) fn is_one_line(&self, owners: &[Location]) -> bool {
        let [owner] = owners else {
            return false;
        };
        let set = self.line_sets.get(owner);
        set.is_some_and(|set| set.heights.len() == 1 && set.more == 0)
    }

    /// How much higher than its text the first line of a text reaches in
    /// single spacing for a fraction in it, in EMU of layout's page, where one
    /// of its wrapped blocks holds a tall formula ([`LineSet::grows`]).
    pub(super) fn grows(&self, owners: &[Location]) -> Option<i64> {
        let sets = owners.iter().map(|owner| self.line_sets.get(owner));
        let mut rises = sets.map(|set| set.and_then(|set| set.grows));
        let first = rises.next()?;
        let any = first.is_some() || rises.any(|rise| rise.is_some());
        any.then(|| emu(Abs::pt(first.unwrap_or(0.0))))
    }

    /// How far above a block's text its first line starts in PowerPoint
    /// ([`LineSet::blank`]).
    pub(super) fn blank(&self, owner: Location) -> i64 {
        let set = self.line_sets.get(&owner).filter(|_| !self.natural);
        set.map_or(0, LineSet::blank)
    }

    /// How far below the top of a block's text its first line starts in
    /// PowerPoint ([`LineSet::lower`]), on the slide.
    pub(super) fn lower(&self, owner: Location) -> i64 {
        let set = self.line_sets.get(&owner).filter(|_| !self.natural);
        set.map_or(0, |set| (set.lower() as f64 * self.scale).round() as i64)
    }

    /// How tall PowerPoint sets a text of blocks at layout's width, in EMU,
    /// shrunk with others whose lines are at most `percent` of single
    /// spacing apart, with where each paragraph starts: `None` where its
    /// lines are not known, or not all as layout first broke them.
    pub(super) fn tall(
        &self,
        text: &TextBody,
        owners: &[Location],
        (shrunk, percent): (Shrink, u32),
    ) -> Option<(Vec<i64>, i64)> {
        if self.natural || text.columns.is_some() || text.paragraphs.len() != owners.len() {
            return None;
        }
        let share = tall::height_share(shrunk, percent);
        let mut total = 0.0;
        let mut starts = Vec::with_capacity(owners.len());
        for (i, (paragraph, owner)) in text.paragraphs.iter().zip(owners).enumerate() {
            let set = self.line_sets.get(owner)?;
            let first = self.extents.first_lines.get(owner)?;
            // One that layout breaks across pages is all of its lines, but
            // not one it breaks between columns, which are narrower.
            let boxes = self.extents.get(owner);
            let paged = boxes.is_some_and(|boxes| {
                boxes.len() > 1 && boxes.windows(2).all(|two| two[0].0 != two[1].0)
            });
            let known = !set.pieces.is_empty()
                && (set.count(first) == set.heights.len() || paged)
                && paragraph.math.is_empty()
                && paragraph.line_spacing.is_none()
                && !owners[..i].contains(owner);
            if !known {
                return None;
            }
            let points = |space: Option<u32>| f64::from(space.unwrap_or(0)) / 100.0;
            if i > 0 {
                total += match paragraph.space_before {
                    Some(_) => points(paragraph.space_before),
                    None => points(paragraph.own_space) * share,
                };
            }
            starts.push(emu(Abs::pt(total)));
            total += set.shrunk_height(shrunk) * self.scale;
        }
        Some((starts, emu(Abs::pt(total))))
    }

    /// How much less room the first line of a text has above it where the
    /// text is shrunk, so that a text set `lifted` where layout has it must
    /// start lower by that.
    pub(super) fn sinks(&self, text: &TextBody, owners: &[Location], shrunk: Shrink) -> i64 {
        let set = owners.first().and_then(|owner| self.line_sets.get(owner));
        let first = text.paragraphs.first();
        let plain = first.is_some_and(|p| p.line_spacing.is_none());
        match set.filter(|_| plain && !self.natural && text.paragraphs.len() == owners.len()) {
            Some(set) => {
                let sinks = (set.blank() - set.shrunk_blank(shrunk)).max(0);
                (sinks as f64 * self.scale).round() as i64
            }
            None => 0,
        }
    }

    /// The share of their height that `texts` shrink to for all of them to be
    /// `available` tall: the largest at which their words take few enough
    /// lines, where those are known, else the largest up to `ratio`, that of
    /// the heights, at which each fits.
    pub(super) fn shrunk_to(
        &self,
        texts: &[TooTall<'_>],
        available: i64,
        ratio: f64,
        percent: u32,
    ) -> f64 {
        let sinks = |of: &TooTall<'_>, shrunk| match of.lifted {
            true => self.sinks(of.text, of.owners, shrunk),
            false => 0,
        };
        let fits = |ratio: f64| {
            let shrunk = shrinking(ratio, percent);
            texts.iter().try_fold(true, |fits, of| {
                let (_, tall) = self.tall(of.text, of.owners, (shrunk, percent))?;
                Some(fits && tall + sinks(of, shrunk) <= available)
            })
        };
        let steps = || (1..=80).rev().map(|step| f64::from(step) / 80.0);
        for ratio in steps() {
            match fits(ratio) {
                Some(true) => return ratio,
                Some(false) => {}
                None => break,
            }
        }
        // PowerPoint's whole sizes may be larger than the scale says, and a
        // text that starts lower has less room (#1969).
        let holds = |ratio: f64| {
            let shrunk = shrinking(ratio, percent);
            let lines = line_share(shrunk.line_reduction, percent);
            texts.iter().all(|of| {
                let kept = of.kept();
                let share = self.shrunk_share(of.owners, shrunk) * lines;
                let tall = ((of.needed - kept) as f64 * share).floor() as i64 + kept;
                tall + sinks(of, shrunk) <= available
            })
        };
        let smaller = steps().filter(|at| *at < ratio);
        let mut steps = std::iter::once(ratio).chain(smaller);
        steps.find(|at| holds(*at)).unwrap_or(ratio)
    }

    /// The share of its size that PowerPoint sets the text of blocks at where
    /// it is shrunk ([`LineSet::shrunk_font`]), by how tall each block is.
    fn shrunk_share(&self, owners: &[Location], shrunk: Shrink) -> f64 {
        // A block written as several paragraphs counts once.
        let mut seen = HashSet::new();
        let blocks = owners.iter().filter(|owner| seen.insert(**owner));
        let sets = blocks.filter_map(|owner| self.line_sets.get(owner));
        let (share, tall) = sets.fold((0.0, 0.0), |(share, tall), set| {
            let height = set.baselines.len() as f64 * set.pitch;
            (share + height * set.shrunk_font(shrunk), tall + height)
        });
        match tall > 0.0 {
            true => share / tall,
            false => f64::from(shrunk.font_scale) / 100_000.0,
        }
    }

    /// Where PowerPoint's text of a block starts and ends down layout's
    /// page, in EMU, for its lines, set exactly as far apart as layout
    /// sets them, to stand on layout's baselines: with its page.
    pub(super) fn on_lines(&self, owner: Location) -> Option<(usize, i64, i64)> {
        let (pitch, first, set) = self.lines_of(owner)?;
        let drop = set.drop(pitch);
        let above = emu(Abs::pt(pitch * drop));
        let below = first.reach + emu(Abs::pt(pitch * (1.0 - drop)));
        Some((first.page, first.baseline - above, first.baseline + below))
    }

    /// Where PowerPoint's text of a block starts and ends down layout's
    /// page, in EMU, for its first line, in PowerPoint's own spacing or at
    /// the percentage of it the deck sets, to stand on layout's baseline:
    /// with its page. A line is as much taller there as an object in it
    /// makes it in layout, times that percentage.
    pub(super) fn on_first_line(&self, owner: Location) -> Option<(usize, i64, i64)> {
        let set = self.line_sets.get(&owner)?;
        let first = self.extents.first_lines.get(&owner)?;
        let points = |pt: f64| emu(Abs::pt(pt));
        if let Some((drop, lines)) = set.of_lines(set.count(first)).filter(|_| !self.natural) {
            let top = first.baseline - points(drop);
            return Some((first.page, top, top + points(lines)));
        }
        let (single, drop) = set.first.single(set.scale);
        let (after, _) = set.rest.single(set.scale);
        let more = set.count(first).saturating_sub(1);
        // What tall objects and larger text add to the lines after the first.
        let evenly = match more {
            0 => 0,
            _ => {
                let (from, to) = (set.first.descent, set.rest.ascent);
                let between = (more - 1) as f64 * set.rest.height();
                points(from + between + to + more as f64 * set.leading)
            }
        };
        let taller = (first.reach - evenly).max(0) + points(set.lowered);
        let top = first.baseline - points(set.raised + drop + set.grown);
        let foot = first.baseline + points(single - drop + more as f64 * after) + taller;
        Some((first.page, top, foot))
    }

    /// How far below where layout starts the first line of a block's text
    /// PowerPoint's text starts for [`Self::on_first_line`], in EMU: where
    /// the line opens its page, and below the half leading over it
    /// elsewhere.
    pub(super) fn lift(&self, owner: Location) -> Option<(i64, i64)> {
        let (_, top, _) = self.on_first_line(owner)?;
        let ascent = self.line_sets.get(&owner)?.first.ascent;
        let line = self.extents.first_lines.get(&owner)?.baseline - emu(Abs::pt(ascent));
        let half = emu(Abs::pt(self.line_sets.get(&owner)?.leading / 2.0));
        Some((top - line, top - line + half))
    }

    /// Where the line of a block that is a formula alone starts and ends down
    /// layout's page in PowerPoint, as [`Self::on_first_line`].
    pub(super) fn on_lone(&self, owner: Location) -> Option<(usize, i64, i64)> {
        let (above, below) = self.line_sets.get(&owner)?.lone?;
        let down = self.extents.lone.get(&owner)?;
        let (page, frame) = self.extents.get(&owner)?.first()?;
        let baseline = frame.y + down;
        let points = |pt: f64| emu(Abs::pt(pt));
        Some((*page, baseline - points(above), baseline + points(below)))
    }

    /// Where PowerPoint's text of a title starts and ends down layout's page,
    /// as [`Self::on_first_line`], in the font size `size`, in hundredths of
    /// a point, where that is not layout's.
    pub(super) fn title_lines(
        &self,
        title: Location,
        size: Option<u32>,
    ) -> Option<(usize, i64, i64)> {
        let Some(size) = size else {
            return self.on_first_line(title);
        };
        let single = Measured {
            natural: true,
            ..*self
        };
        let (page, top, foot) = single.on_first_line(title)?;
        let set = self.line_sets.get(&title)?;
        let text = TextLine {
            size: f64::from(size) / 100.0,
            ..set.first
        };
        let ((line, drop), (own, own_drop)) = (set.first.single(set.scale), text.single(set.scale));
        let points = |pt: f64| emu(Abs::pt(pt));
        // Every line is as much taller, and larger words may take more.
        let count = set.count(self.extents.first_lines.get(&title)?).max(1);
        let lines = match set.first.size > 0.0 && text.size > set.first.size {
            true => set.breaks(text.size / set.first.size).max(count),
            false => count,
        };
        let below = (own - own_drop) - (line - drop)
            + (count - 1) as f64 * (own - line)
            + (lines - count) as f64 * own;
        let resized = set.resized(Some(size));
        if let Some((drop, tall)) = resized.of_lines(count).filter(|_| !self.natural) {
            let more = (lines - count) as f64 * resized.rest.spaced(set.scale, resized.percent);
            let top = self.extents.first_lines.get(&title)?.baseline - points(drop);
            return Some((page, top, top + points(tall + more)));
        }
        Some((page, top - points(own_drop - drop), foot + points(below)))
    }

    /// How far below the top of its first line the text of such a title starts,
    /// in EMU of layout's page: room that shows nothing.
    pub(super) fn title_blank(&self, title: Location, size: Option<u32>) -> i64 {
        let Some(set) = self.line_sets.get(&title) else {
            return 0;
        };
        let resized = set.resized(size);
        let drop = match resized.of_lines(1).filter(|_| !self.natural) {
            Some((drop, _)) => drop,
            None => resized.first.single(resized.scale).1,
        };
        let larger = resized.first.size / set.first.size.max(1.0);
        emu(Abs::pt(drop - set.first.ascent * larger - set.raised)).max(0)
    }

    /// Where a column set starts across a slide and how wide it is, in EMU,
    /// from the boxes of the blocks in it, which may start further in than
    /// their column does, as list items do.
    pub(super) fn column_set(
        &self,
        owners: &[Location],
        columns: folio_ooxml::deck::TextColumns,
        scale: (f64, f64),
    ) -> Option<(i64, i64)> {
        let x = |v: i64| (v as f64 * scale.0).round() as i64;
        let boxes: Vec<(i64, i64)> = owners
            .iter()
            .filter_map(|o| self.extents.get(o)?.first())
            .map(|(_, f)| (x(f.x), x(f.x + f.width)))
            .collect();
        // A step whose set is one column (D-1344-3) on a slide that has it
        // in columns on others: the text is as wide as the set.
        let sets: Option<Vec<(i64, i64)>> = (owners.iter())
            .map(|o| self.extents.single.get(o).copied())
            .collect();
        if let Some(sets) = sets.filter(|sets| !sets.is_empty()) {
            let left = sets.iter().map(|(l, _)| *l).min()?;
            let right = sets.iter().map(|(_, r)| *r).max()?;
            return Some((x(left), x(right) - x(left)));
        }
        let near = |a: i64, b: i64| (a - b).abs() <= TEXT_SLACK;
        let first = *boxes.iter().min_by_key(|(l, r)| (*l, -*r))?;
        let next = boxes.iter().filter(|(l, _)| *l >= first.1);
        let next = next.min_by_key(|(l, r)| (*l, -*r));
        let (left, width) = match next {
            // Boxes alike in both columns, such as a list's items: they are
            // as far apart as the columns are, and end where those do.
            Some(next) if near(next.0 - first.0, next.1 - first.1) => {
                let width = next.0 - first.0 - columns.space;
                (first.1 - width, width)
            }
            // Else the widest is as wide as its column.
            // An item's list is, its gutters with it (#1896).
            _ => {
                let lists = owners.iter().filter_map(|o| {
                    let (_, f) = self.extents.get(o)?.first()?;
                    let inset = self.list_insets.get(o).copied().unwrap_or(0);
                    Some((x(f.x - inset), x(f.x + f.width)))
                });
                let lists: Vec<(i64, i64)> = lists.collect();
                let first = lists.iter().map(|(l, _)| *l).min()?;
                let widest = *lists.iter().max_by_key(|(l, r)| (r - l, -*l))?;
                let width = widest.1 - widest.0;
                let step = (width + columns.space).max(1);
                // To the nearest column, past any indent.
                let at = (widest.0 - first + step / 2) / step;
                (widest.0 - at * step, width)
            }
        };
        let count = i64::from(columns.count.max(1));
        Some((left, width * count + columns.space * (count - 1)))
    }

    /// Where the text of a block starts on a page whose box of it is
    /// `frame`: at its top, or below what is laid out at its top and opens
    /// it, such as the picture of a figure whose caption is its text. Where
    /// other text of `owners` stands in the block above its own, as words in
    /// a figure above its caption do, at the top of the part that holds its
    /// own (#1772).
    pub(super) fn text_top(
        &self,
        owners: &[Location],
        owner: Location,
        page: usize,
        frame: Frame,
        laid: &[(Location, usize, Frame)],
    ) -> i64 {
        let mut top = frame.y;
        while let Some(below) = laid
            .iter()
            .filter(|(l, p, b)| {
                self.opened.get(l).is_some_and(|o| o.contains(&Some(owner)))
                    && *p == page
                    && b.y <= top + OPENS
                    && b.y + b.height > top
            })
            .map(|(_, _, b)| b.y + b.height)
            .max()
        {
            top = below;
        }
        let part = own_part(self.extents, owners, owner, page, frame);
        part.map_or(top, |part| part.max(top))
    }

    /// The boxes of what leaves the body (`elsewhere`), with their pages.
    pub(super) fn laid(
        &self,
        owners: &[Location],
        elsewhere: &[Location],
    ) -> Vec<(Location, usize, Frame)> {
        elsewhere
            .iter()
            .filter(|l| !owners.contains(l))
            .flat_map(|l| {
                self.extents
                    .get(l)
                    .map_or(&[][..], |e| e.as_slice())
                    .iter()
                    .map(move |(p, f)| (*l, *p, *f))
            })
            .filter(|(_, _, f)| f.height > 0)
            .collect()
    }

    /// Whether text of `owners` stands level with a box on a page: the lines
    /// of a block of one paragraph, else the block's box, share more than
    /// half the height of the lower of the two with it.
    fn beside(&self, owners: &[Location], page: usize, frame: Frame) -> bool {
        let level = |top: i64, foot: i64| {
            let shared = foot.min(frame.y + frame.height) - top.max(frame.y);
            2 * shared > (foot - top).min(frame.height)
        };
        owners.iter().any(|owner| {
            let alone = owners.iter().filter(|o| *o == owner).count() == 1;
            match self.on_first_line(*owner).filter(|_| alone) {
                Some((on, top, foot)) => on == page && level(top, foot),
                None => self
                    .extents
                    .get(owner)
                    .into_iter()
                    .flatten()
                    .any(|(on, f)| *on == page && level(f.y, f.y + f.height)),
            }
        })
    }

    /// For each body paragraph that starts a block, where layout sets
    /// something that leaves the body (`elsewhere`: a display formula, a
    /// drawing, a figure's picture, a table) between the text of the block
    /// before and its own: `(page, from, to)` in EMU down the page, from
    /// where the text of the block before ends, its laid-out content below
    /// its text left out, to where its own text starts. That is the room
    /// the paragraph keeps before it in PowerPoint, so that its text stands
    /// clear of what layout sets there, as on the PDF slide (D-1432-1).
    /// `None` for the first paragraph, for a later paragraph of the same
    /// block and where nothing stands between. Last, where the text of the
    /// block before starts: what is laid out from there to `to` takes
    /// room in the body.
    #[allow(clippy::type_complexity)]
    pub(super) fn gaps(
        &self,
        owners: &[Location],
        elsewhere: &[Location],
    ) -> Vec<Option<(usize, i64, i64, i64)>> {
        let boxes = |l: &Location| self.extents.get(l).map_or(&[][..], |e| e.as_slice());
        // What is laid out across the text's column, not beside it.
        let column = owners
            .iter()
            .flat_map(boxes)
            .fold(None, |c: Option<(i64, i64)>, (_, f)| {
                let (from, to) = c.unwrap_or((f.x, f.x + f.width));
                Some((from.min(f.x), to.max(f.x + f.width)))
            });
        let Some((left, right)) = column else {
            return vec![None; owners.len()];
        };
        let laid: Vec<(Location, usize, Frame)> = self
            .laid(owners, elsewhere)
            .into_iter()
            .filter(|(l, ..)| !self.vacated.contains(l))
            .filter(|(l, page, f)| {
                // An image in a line of the text is under it.
                let block = self.opened.get(l).and_then(|o| o[0]);
                if block.is_some_and(|block| owners.contains(&block)) {
                    return true;
                }
                // What is wholly beside the text's middle half may stand
                // beside a block of the text; where it stands beside none,
                // it is between two, however narrow it is (#1787).
                let quarter = (right - left) / 4;
                f.x < right - quarter && f.x + f.width > left + quarter
                    || f.x < right && f.x + f.width > left && !self.beside(owners, *page, *f)
            })
            .collect();
        let mut out = vec![None; owners.len()];
        // Each run of paragraphs of one block: its first paragraph, its
        // block, and where its text starts and its box ends, on the page
        // the text starts on. A block whose paragraphs are not in one run
        // is measured by its first.
        let mut runs: Vec<(usize, Location, i64, i64)> = Vec::new();
        let mut page = None;
        for (i, owner) in owners.iter().enumerate() {
            if owners[..i].contains(owner) {
                continue;
            }
            let Some((on, frame)) = boxes(owner).first().copied() else {
                continue;
            };
            if *page.get_or_insert(on) != on {
                continue;
            }
            let bottom = boxes(owner)
                .iter()
                .filter(|(p, _)| *p == on)
                .map(|(_, f)| f.y + f.height)
                .max()
                .unwrap_or(frame.y);
            runs.push((
                i,
                *owner,
                self.text_top(owners, *owner, on, frame, &laid),
                bottom,
            ));
        }
        let Some(page) = page else {
            return out;
        };
        // Where PowerPoint's text has reached, in layout's place down the
        // page: it sets the paragraphs of a block one after another, with
        // the spaces between blocks that the deck writes, and its lines
        // closer than Folio's, so the text before what is laid out may end
        // above where layout ends it. The paragraph after takes the room down to its
        // place in layout.
        let mut reached = None;
        for (k, (i, owner, top, bottom)) in runs.iter().enumerate() {
            // Its text, to its box's foot or the next block's top, less what
            // is laid out in it, as tall as PowerPoint sets it.
            let end = runs
                .get(k + 1)
                .map_or(*bottom, |next| (*bottom).min(next.2));
            let height = (end - top - laid_within(&laid, page, *top, end)).max(0);
            let exact = self.is_exact(*i);
            let tighter = if exact { 1.0 } else { self.tighter(*owner) };
            let height = (height as f64 * tighter) as i64;
            let space = self.spaces.and_then(|s| s.get(owner)).copied();
            let set = self
                .on_first_line(*owner)
                .filter(|(p, ..)| !exact && *p == page);
            // Not the lines of one paragraph for a block of several.
            let alone = owners.iter().filter(|o| *o == owner).count() == 1;
            let height = match set.filter(|_| alone) {
                Some((_, top, foot)) => foot - top,
                None => height,
            };
            let line = match (exact, set) {
                (true, _) => *top,
                // Clear of what opens its block, as where the text starts.
                (_, Some((_, line, _))) if boxes(owner).iter().any(|(_, f)| *top > f.y) => {
                    line.max(*top - self.blank(*owner))
                }
                (_, Some((_, line, _))) => line,
                _ => top + self.half_leading(owner, page, *top),
            };
            let Some(at) = reached else {
                reached = Some(line + height);
                continue;
            };
            let (_, _, before_top, _) = runs[k - 1];
            if laid_within(&laid, page, before_top, *top) > TEXT_SLACK && line > at {
                out[*i] = Some((page, at, line, before_top));
                reached = Some(line + height);
            } else {
                reached = Some(at + space.unwrap_or(0) + height);
            }
        }
        out
    }

    /// Where each body paragraph starts in Folio's layout of the slide, in
    /// EMU down its text, and how tall the text is, from the boxes of the
    /// blocks the paragraphs are the content of: on each page, from the
    /// top of the first of them to the foot of the last, less what lies
    /// between but leaves the body (`elsewhere`: a picture in a figure
    /// whose caption is a paragraph, a display formula in a block), the
    /// pages one after another. Also the width layout set the text at, the
    /// widest of the blocks. A paragraph whose block has no box starts
    /// where the one before it does.
    pub(super) fn measure(
        &self,
        owners: &[Location],
        elsewhere: &[Location],
    ) -> (Vec<i64>, i64, i64) {
        let boxes = |l: &Location| self.extents.get(l).map_or(&[][..], |e| e.as_slice());
        // Each page's stretch of text.
        let mut stretches: BTreeMap<usize, (i64, i64)> = BTreeMap::new();
        let mut width = 0;
        for (page, frame) in owners.iter().flat_map(boxes) {
            width = width.max(frame.width);
            let stretch = stretches
                .entry(*page)
                .or_insert((frame.y, frame.y + frame.height));
            stretch.0 = stretch.0.min(frame.y);
            stretch.1 = stretch.1.max(frame.y + frame.height);
        }
        // What leaves the body, within each page's stretch, merged.
        let mut away: BTreeMap<usize, Vec<(i64, i64)>> = BTreeMap::new();
        // A block whose paragraphs are the body's stays, though a part of
        // it leaves (a component's table, a block's display formula).
        // What stands between two paragraphs, which the second keeps room
        // for, stays too ([`Self::gaps`]).
        // Its line may start above what stands there ([`Self::blank`]).
        let gaps: Vec<(usize, i64, i64, i64)> = match self.keep_room {
            true => (self.gaps(owners, elsewhere).into_iter().zip(owners))
                .filter_map(|(gap, owner)| {
                    let (page, from, to, start) = gap?;
                    Some((page, from, to + self.blank(*owner), start))
                })
                .collect(),
            false => Vec::new(),
        };
        let kept = |page: usize, frame: &Frame| {
            gaps.iter().any(|(p, _, to, start)| {
                *p == page && frame.y >= *start && frame.y + frame.height <= to + TEXT_SLACK
            })
        };
        let elsewhere = elsewhere.iter().filter(|l| !owners.contains(l));
        for (page, frame) in elsewhere.flat_map(boxes) {
            if kept(*page, frame) {
                continue;
            }
            if let Some((top, bottom)) = stretches.get(page) {
                let cut = (frame.y.max(*top), (frame.y + frame.height).min(*bottom));
                if cut.1 > cut.0 {
                    away.entry(*page).or_default().push(cut);
                }
            }
        }
        for cuts in away.values_mut() {
            cuts.sort_unstable();
            let mut merged: Vec<(i64, i64)> = Vec::with_capacity(cuts.len());
            for (top, bottom) in cuts.drain(..) {
                match merged.last_mut() {
                    Some(last) if top <= last.1 => last.1 = last.1.max(bottom),
                    _ => merged.push((top, bottom)),
                }
            }
            *cuts = merged;
        }
        // A place on a page as a distance down the text.
        let taken_above = |page: usize, y: i64| -> i64 {
            away.get(&page).map_or(0, |cuts| {
                cuts.iter()
                    .map(|(top, bottom)| (y.min(*bottom) - top).max(0))
                    .sum()
            })
        };
        let mut base = BTreeMap::new();
        let mut total = 0;
        for (page, (top, bottom)) in &stretches {
            base.insert(*page, total);
            total += bottom - top - taken_above(*page, *bottom);
        }
        let down = |page: usize, y: i64| -> i64 {
            let (top, _) = stretches[&page];
            base[&page] + (y - top) - taken_above(page, y)
        };
        let mut starts = Vec::with_capacity(owners.len());
        let mut last = 0;
        for owner in owners {
            if let Some((page, frame)) = boxes(owner).first() {
                last = last.max(down(*page, frame.y));
            }
            starts.push(last);
        }
        (starts, total, width)
    }
}

/// A distance in layout's EMU as a paragraph's space, in hundredths of a
/// point, as `boxes` scales it.
pub(super) fn space_points(emu: i64, scale: (f64, f64)) -> u32 {
    (emu.max(0) as f64 * scale.1 / 127.0).round() as u32
}
