//! Fitting text to its placeholder (SPEC §11.3): shrinking it, and
//! splitting a slide that is too long.

use std::collections::{HashMap, HashSet};

use ecow::eco_format;
use folio_component::{Location, Value};
use folio_core::db::Db;
use folio_core::diag::{self, Diagnostic};
use folio_core::style::{ComputedStyle, Properties};
use folio_ooxml::deck::{DeckSlide, Frame, Paragraph, Shape, Shrink, TextBody};
use folio_syntax::Span;

use super::lines::{most_percent, percent_of};
use super::matched::Part;
use super::measured::Measured;
use super::{native, tall};

/// What a slide does with text too long for its body placeholder (SPEC
/// §11.3): `slide-overflow` and `slide-fit-margin`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Fitting {
    pub overflow: Overflow,
    /// The share of the placeholder's height kept free, since Folio's line
    /// breaking only estimates PowerPoint's.
    pub margin: f64,
    /// The smallest scale `auto` shrinks text to before it splits the slide.
    pub least: f64,
}

/// The values of `slide-overflow`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Overflow {
    /// Shrink the text, and split the slide where even the smallest scale
    /// does not fit (`auto`).
    Auto,
    Shrink,
    Split,
    Error,
}

/// The smallest scale `slide-overflow: auto` shrinks text to before it
/// splits the slide, where the file matches the PDF, and the smallest
/// PowerPoint is given.
const MIN_AUTO_SCALE: f64 = 0.5;
pub(super) const MIN_SCALE: f64 = 0.25;

/// The font scale below which shrinking a slide's text is warned of
/// (D-93-1).
pub(super) const WARN_SCALE: f64 = 0.7;

/// What PowerPoint keeps free inside a placeholder, above and below its
/// text and either side of it, in EMU (`bodyPr`'s default insets).
pub(super) const INSET_Y: i64 = 45_720;
pub(super) const INSET_X: i64 = 91_440;

impl Fitting {
    /// How the text of a body shrinks to `ratio` of its height, where it may
    /// shrink that far rather than split, its lines `percent` apart.
    pub(super) fn shrinks_to(self, ratio: f64, percent: u32) -> Option<Shrink> {
        let shrunk = shrinking(ratio, percent);
        let scale = f64::from(shrunk.font_scale) / 100_000.0;
        let shrinks = match self.overflow {
            Overflow::Shrink => true,
            Overflow::Auto => scale >= self.least,
            Overflow::Split | Overflow::Error => false,
        };
        shrinks.then_some(shrunk)
    }

    /// The fitting of a slide: the values on the block that starts it,
    /// which inherits them from the document.
    pub(super) fn of(
        props: &Properties,
        root: &ComputedStyle,
        start: Option<&ComputedStyle>,
    ) -> Self {
        let style = start.unwrap_or(root);
        let read = |name: &str| style.value(props, props.builtin(name)).cloned();
        let overflow = match read("slide-overflow") {
            Some(Value::Keyword(k)) => match k.as_str() {
                "shrink" => Overflow::Shrink,
                "split" => Overflow::Split,
                "error" => Overflow::Error,
                _ => Overflow::Auto,
            },
            _ => Overflow::Auto,
        };
        let margin = match read("slide-fit-margin") {
            Some(Value::Ratio(r)) if r.get().is_finite() => r.get().clamp(0.0, 0.9),
            _ => 0.05,
        };
        Self {
            overflow,
            margin,
            least: MIN_AUTO_SCALE,
        }
    }
}

/// Whether each paragraph of a text was given layout's spacing of its lines.
fn exact_lines(text: &TextBody) -> Vec<bool> {
    let lines = text.paragraphs.iter();
    lines.map(|p| p.line_spacing.is_some()).collect()
}

/// Whether each paragraph of a slide's texts, its areas' and its body's, keeps room above it for what
/// layout sets there.
pub(super) fn kept_rooms(slide: &DeckSlide) -> Vec<Vec<bool>> {
    let areas = slide.areas.iter().map(|area| &area.body);
    let kept = |b: &TextBody| {
        b.paragraphs
            .iter()
            .map(|p| p.space_before.is_some())
            .collect()
    };
    areas.chain(&slide.body).map(kept).collect()
}

/// Takes the room of what layout sets before a paragraph off it, on a slide
/// too full for it: its block's space is left, without the leading where its
/// lines have it.
fn drop_room(paragraph: &mut Paragraph) {
    let room = paragraph.space_before.take();
    if let Some((room, own)) = room.zip(paragraph.own_space)
        && paragraph.line_spacing.is_some()
    {
        paragraph.own_space = Some(own.min(room));
    }
}

/// The room text has in a frame, less the share `slide-fit-margin` keeps
/// free.
fn room(frame: Frame, fitting: Fitting) -> i64 {
    ((frame.height - 2 * INSET_Y).max(0) as f64 * (1.0 - fitting.margin)).floor() as i64
}

/// Where each paragraph of a text starts and how tall it is
/// ([`Measured::measure`]) in a frame: text set in a narrower one than
/// layout's takes more lines, in proportion. One `lifted` to where layout
/// sets its first line does without the leading above it.
fn measure_in(
    frame: Frame,
    lifted: bool,
    (owners, elsewhere): (&[Location], &[Location]),
    measured: Measured<'_>,
) -> (Vec<i64>, i64) {
    let width = (frame.width - 2 * INSET_X).max(1);
    let (mut starts, mut total, laid_width) = measured.measure(owners, elsewhere);
    // A line that starts above its text takes that room in any frame.
    let start = measured.start(owners, &measured.laid(owners, elsewhere));
    if let Some((.., above, _)) = start.filter(|(.., above, _)| lifted || *above < 0) {
        starts.iter_mut().for_each(|s| *s = (*s - above).max(0));
        total = (total - above).max(0);
    }
    // So do those of the later blocks, one of which may start a slide.
    for (i, (start, owner)) in starts.iter_mut().zip(owners).enumerate() {
        if i > 0 && !measured.is_exact(i) && !owners[..i].contains(owner) {
            *start = (*start - measured.blank(*owner)).max(0);
        }
    }
    if laid_width > width {
        let ratio = laid_width as f64 / width as f64;
        let widen = |h: i64| (h as f64 * ratio).ceil() as i64;
        starts.iter_mut().for_each(|s| *s = widen(*s));
        total = widen(total);
    }
    (starts, total)
}

/// A text that is to shrink to the room it has ([`Measured::shrunk_to`]).
pub(super) struct TooTall<'a> {
    pub text: &'a TextBody,
    pub owners: &'a [Location],
    /// Whether it starts where layout sets it.
    pub lifted: bool,
    /// How tall it is, in EMU.
    pub needed: i64,
}

impl TooTall<'_> {
    /// What its paragraphs keep between them for what layout sets there
    /// (D-1432-1), which does not shrink.
    pub(super) fn kept(&self) -> i64 {
        let spaces = self.text.paragraphs.iter().filter_map(|p| p.space_before);
        let kept: i64 = spaces.map(|space| i64::from(space) * 127).sum();
        kept.min(self.needed)
    }
}

/// Fits the text of an area, `texts` by step and place among the step's
/// areas, to its frame (SPEC §11.3): shrunk by one scale on every step, as
/// a body is, but never split, as its slide's other areas would be too.
/// `there` where the text starts where layout sets it though in the area's
/// own frame.
pub(super) fn fit_area(
    db: &dyn Db,
    steps: &mut [(DeckSlide, Vec<Location>, Vec<Location>)],
    parts: &[Vec<Part>],
    texts: &[(usize, usize)],
    (fitting, lines, there): (Fitting, bool, bool),
    span: Span,
    measured: Measured<'_>,
) {
    let texts_of = texts.iter().map(|&(at, n)| &steps[at].0.areas[n].body);
    let percent = most_percent(texts_of.map(percent_of));
    let mut ratio = 1.0_f64;
    let mut keeps = false;
    for &(at, n) in texts {
        let (text, part) = (&steps[at].0.areas[n], &parts[at][n]);
        let exact = exact_lines(&text.body);
        let measured = Measured {
            exact: &exact,
            ..measured
        };
        let of = (&part.owners[..], &part.elsewhere[..]);
        let (_, needed) = measure_in(text.frame, text.moved || there, of, measured);
        let known = measured.tall(&text.body, &part.owners, (WHOLE, percent));
        let needed = needs(known.map(|(_, tall)| tall), needed, text.frame);
        let one = TooTall {
            text: &text.body,
            owners: &part.owners,
            lifted: text.moved,
            needed,
        };
        let kept = one.kept();
        let available = room(text.frame, fitting);
        let whole = (text.frame.height - 2 * INSET_Y).max(0);
        if needed > available && !(lines && needed <= whole) {
            keeps |= kept > 0;
            let scale = shrink_scale(available - kept, needed - kept);
            ratio = ratio.min(measured.shrunk_to(&[one], available, scale, percent));
        }
    }
    if ratio >= 1.0 {
        return;
    }
    // An area too full even so keeps no room between its paragraphs, as a
    // body does not ([`fit`]).
    let least = (MIN_AUTO_SCALE * 100_000.0) as u32;
    let mut shrunk = shrinking(ratio, percent);
    if keeps && (shrunk.font_scale < least || fitting.overflow == Overflow::Error) {
        for &(at, n) in texts {
            for paragraph in &mut steps[at].0.areas[n].body.paragraphs {
                drop_room(paragraph);
            }
        }
        let measured = Measured {
            keep_room: false,
            ..measured
        };
        return fit_area(
            db,
            steps,
            parts,
            texts,
            (fitting, lines, there),
            span,
            measured,
        );
    }
    let name = texts
        .first()
        .map(|&(at, n)| steps[at].0.areas[n].name.clone())
        .unwrap_or_default();
    if fitting.overflow == Overflow::Error {
        diag::report(
            db,
            Diagnostic::error(
                span,
                eco_format!("the text of this slide's area `{name}` does not fit it"),
            )
            .with_hint("shorten it, or set `slide-overflow: shrink` on the slide (SPEC §11.3)")
            .with_code("pptx-slide-overflow"),
        );
        return;
    }
    shrunk.font_scale = shrunk.font_scale.max(least);
    if f64::from(shrunk.font_scale) / 100_000.0 < WARN_SCALE {
        diag::report(
            db,
            Diagnostic::warning(
                span,
                eco_format!(
                    "the text of this slide's area `{name}` is shrunk to {}% of its size to fit \
                     it in PowerPoint",
                    shrunk.font_scale / 1_000,
                ),
            )
            .with_hint("shorten it, or make the area taller in its `slide-layout`")
            .with_code("pptx-slide-shrunk"),
        );
    }
    for &(at, n) in texts {
        let text = &mut steps[at].0.areas[n];
        if text.moved {
            let sinks = measured.sinks(&text.body, &parts[at][n].owners, shrunk);
            text.frame = lowered(text.frame, sinks);
        }
        shrink_text(&mut text.body, shrunk, percent);
    }
}

/// The frames that the later parts of a slide `split` divides keep, where
/// not their placeholders': on a slide set by areas, its title's in another
/// area, and its body's below a title in the same area.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Kept {
    pub title: Option<Frame>,
    pub body: Option<Frame>,
    /// Whether ruled lines stand where layout sets its text, which keeps
    /// its places as long as it fits the whole placeholder.
    pub lines: bool,
    /// Whether its text starts where layout sets it though the body keeps
    /// its placeholder's frame ([`super::seat::Lift::There`]).
    pub there: bool,
}

/// Fits a slide's body text to its placeholder (SPEC §11.3) and adds its
/// slides, one per step, or the slides they are split into, to `out`: the
/// text as Folio lays it out, at the width of the placeholder, against the
/// placeholder's height less `slide-fit-margin`. The steps of a slide are
/// fitted as their tallest is: they shrink by one scale and split at the
/// same blocks, each part a slide per step, so that the steps still build
/// one slide up. The text of a slide laid out for a scale (`laid_for`), its
/// spaces with it, takes that one ([`tall`]). Gives the blocks that later
/// parts of a split slide hold.
#[allow(clippy::too_many_arguments)]
pub(super) fn fit(
    db: &dyn Db,
    steps: Vec<(DeckSlide, Vec<Location>, Vec<Location>)>,
    [frame, rest]: [Frame; 2],
    kept_frames: Kept,
    (fitting, laid_for): (Fitting, Option<tall::LaidFor>),
    span: Span,
    measured: Measured<'_>,
    out: &mut Vec<DeckSlide>,
) -> HashSet<Location> {
    if let Some(tall::LaidFor::Shrunk(shrunk)) = laid_for {
        report_shrunk(db, shrunk, span);
        for (mut slide, ..) in steps {
            if let Some(body) = &mut slide.body {
                body.shrink = Some(shrunk);
            }
            out.push(slide);
        }
        return HashSet::new();
    }
    let room = |f: Frame| room(f, fitting);
    let available = room(frame);
    let bodies = steps.iter().filter_map(|(slide, ..)| slide.body.as_ref());
    let percent = most_percent(bodies.map(percent_of));
    // Each step's paragraphs' starts and its text's height.
    let measures: Vec<Option<(Vec<i64>, i64)>> = steps
        .iter()
        .map(|(slide, owners, elsewhere)| {
            let body = slide.body.as_ref()?;
            if owners.len() != body.paragraphs.len() {
                return None;
            }
            let lifted = slide.body_frame.is_some() || kept_frames.there;
            let known = measured.tall(body, owners, (WHOLE, percent));
            let known = known.filter(|_| laid_for.is_none());
            let exact = exact_lines(body);
            let measured = Measured {
                exact: &exact,
                ..measured
            };
            let (starts, needed) = measure_in(frame, lifted, (owners, elsewhere), measured);
            Some(match known {
                Some((starts, tall)) if needs(Some(tall), needed, frame) == tall => (starts, tall),
                _ => (starts, needed),
            })
        })
        .collect();
    if laid_for == Some(tall::LaidFor::Parts) {
        return split_around(
            steps,
            measures,
            [frame, rest],
            kept_frames,
            fitting,
            measured,
            out,
        );
    }
    let needed = |i: usize| measures[i].as_ref().map_or(0, |m| m.1);
    let Some(tallest) = (0..steps.len()).max_by_key(|&i| (needed(i), usize::MAX - i)) else {
        return HashSet::new();
    };
    let most = needed(tallest);
    let whole = (frame.height - 2 * INSET_Y).max(0);
    if most <= available || (kept_frames.lines && most <= whole) {
        out.extend(steps.into_iter().map(|(slide, ..)| slide));
        return HashSet::new();
    }
    // The room the tallest step keeps between its paragraphs for what
    // layout sets there (D-1432-1), which no shrinking of its text makes
    // smaller.
    // That is the room its paragraphs keep before them, as each step's
    // own layout set it: the most any step keeps.
    let kept = steps
        .iter()
        .map(|(slide, ..)| {
            slide
                .body
                .iter()
                .flat_map(|b| &b.paragraphs)
                .filter_map(|p| p.space_before)
                .map(|space| i64::from(space) * 127)
                .sum::<i64>()
        })
        .max()
        .unwrap_or(0)
        .min(most);
    let ratio = shrink_scale(available - kept, most - kept);
    let texts: Vec<TooTall<'_>> = steps
        .iter()
        .enumerate()
        .filter_map(|(i, (slide, owners, _))| {
            Some(TooTall {
                text: slide.body.as_ref()?,
                owners,
                lifted: slide.body_frame.is_some(),
                needed: needed(i),
            })
        })
        .collect();
    let ratio = measured.shrunk_to(&texts, available, ratio, percent);
    let shrunk = shrinking(ratio, percent);
    let shrinks = fitting.shrinks_to(ratio, percent).is_some();
    // A slide too full for its text and what layout sets between its
    // paragraphs even with its text shrunk, as its PDF slide overflows
    // too, keeps no room for them rather than split around them: its text
    // is fitted as before (D-1432-1).
    if kept > 0 && (!shrinks || kept >= available || ratio < MIN_SCALE) {
        let mut steps = steps;
        for (slide, ..) in &mut steps {
            for paragraph in slide.body.iter_mut().flat_map(|b| &mut b.paragraphs) {
                drop_room(paragraph);
            }
        }
        let measured = Measured {
            keep_room: false,
            ..measured
        };
        return fit(
            db,
            steps,
            [frame, rest],
            kept_frames,
            (fitting, None),
            span,
            measured,
            out,
        );
    }
    if fitting.overflow == Overflow::Error {
        diag::report(
            db,
            Diagnostic::error(
                span,
                eco_format!(
                    "the text of this slide does not fit its placeholder: it needs {}% of \
                     the room the placeholder leaves",
                    most.saturating_mul(100) / available.max(1),
                ),
            )
            .with_hint(
                "shorten the slide, or set `slide-overflow: shrink` or `split` on it (SPEC \
                 §11.3)",
            )
            .with_code("pptx-slide-overflow"),
        );
        out.extend(steps.into_iter().map(|(slide, ..)| slide));
    } else if shrinks {
        report_shrunk(db, shrunk, span);
        for (mut slide, owners, _) in steps {
            if let Some(body) = &mut slide.body {
                let sinks = measured.sinks(body, &owners, shrunk);
                slide.body_frame = slide.body_frame.map(|frame| lowered(frame, sinks));
                shrink_text(body, shrunk, percent);
            }
            out.push(slide);
        }
    } else {
        // Parts after the first have the layout's frame, not the first's,
        // which starts below its pictures.
        return split(
            steps,
            &measures,
            tallest,
            [available, room(rest)],
            kept_frames,
            (measured, None),
            out,
        );
    }
    HashSet::new()
}

/// Warns of text shrunk so far that it is hard to read (D-93-1).
pub(super) fn report_shrunk(db: &dyn Db, shrunk: Shrink, span: Span) {
    if f64::from(shrunk.font_scale) / 100_000.0 >= WARN_SCALE {
        return;
    }
    diag::report(
        db,
        Diagnostic::warning(
            span,
            eco_format!(
                "the text of this slide is shrunk to {}% of its size to fit its placeholder in \
                 PowerPoint",
                shrunk.font_scale / 1_000,
            ),
        )
        .with_hint(
            "shorten the slide, or set `slide-overflow: split` on it to split it into slides at \
             their size (SPEC §11.3)",
        )
        .with_code("pptx-slide-shrunk"),
    );
}

/// Splits the slides of a slide's steps whose body is too long into parts
/// that each hold what fits, between blocks, as the tallest step fits
/// (`measures`: where each step's paragraphs start and how tall its text
/// is): each part a slide per step, with the slide's title and notes, the
/// first part with its pictures and shapes. A block taller than the
/// placeholder is a part of its own, shrunk to fit. Gives the blocks of the
/// parts after the first.
fn split(
    steps: Vec<(DeckSlide, Vec<Location>, Vec<Location>)>,
    measures: &[Option<(Vec<i64>, i64)>],
    tallest: usize,
    [first_room, rest_room]: [i64; 2],
    kept: Kept,
    (measured, around): (Measured<'_>, Option<Around<'_>>),
    out: &mut Vec<DeckSlide>,
) -> HashSet<Location> {
    let bodies = steps.iter().filter_map(|(slide, ..)| slide.body.as_ref());
    let percent = most_percent(bodies.map(percent_of));
    let (starts, total) = measures[tallest].clone().unwrap_or_default();
    // The part each block of the tallest step is in: a new part starts at
    // a block, not at a later paragraph of one, when what the current part
    // holds and the paragraph would not fit.
    let reference = &steps[tallest].1;
    let mut part_of: HashMap<Location, usize> = HashMap::new();
    let mut tops = vec![0];
    let mut openers: Vec<Location> = reference.first().copied().into_iter().collect();
    // How much lower than the frame the parts keep, which is the first's, one
    // that `owner` opens starts, for its text to start as high: PowerPoint has
    // more above a larger line, or one further from the next. Pictures between
    // the text have their places from the frame.
    let first_lower = openers.first().map_or(0, |first| measured.lower(*first));
    let keeps = kept.body.is_some() && around.is_none();
    let down = |owner: Location| match keeps {
        true => measured.lower(owner) - first_lower,
        false => 0,
    };
    let room = |k: usize, openers: &[Location]| match (k, openers.get(k)) {
        (0, _) => first_room,
        (_, Some(opener)) => rest_room - down(*opener),
        _ => rest_room,
    };
    for (i, owner) in reference.iter().enumerate() {
        let new_block = !part_of.contains_key(owner);
        // Where the block's run of paragraphs ends.
        let end = (i + 1..reference.len())
            .find(|&j| reference[j] != *owner)
            .map_or(total, |j| starts[j]);
        // What stands above the text takes more than half its room and leaves
        // its first block less than text that is still easy to read needs:
        // the first slide holds no text (#2082).
        if i == 0
            && around.is_none()
            && 2 * first_room < rest_room
            && (first_room as f64) < end as f64 * WARN_SCALE
        {
            tops.push(0);
            openers.push(*owner);
        }
        let top = *tops.last().expect("never empty");
        if new_block && i > 0 && end - top > room(tops.len() - 1, &openers) && starts[i] > top {
            tops.push(starts[i]);
            openers.push(*owner);
        }
        part_of.entry(*owner).or_insert(tops.len() - 1);
    }
    // The blocks only other steps show go in the part where they start in
    // their own step.
    for ((_, owners, _), measure) in steps.iter().zip(measures) {
        let Some((starts, _)) = measure else { continue };
        for (owner, start) in owners.iter().zip(starts) {
            part_of
                .entry(*owner)
                .or_insert_with(|| tops.partition_point(|t| t <= start).max(1) - 1);
        }
    }
    let heights: Vec<i64> = tops
        .iter()
        .enumerate()
        .map(|(k, top)| tops.get(k + 1).copied().unwrap_or(total) - top)
        .collect();
    // Each part's slides, with the blocks of their paragraphs.
    let mut parts: Vec<Vec<(DeckSlide, Vec<Location>)>> =
        (0..tops.len()).map(|_| Vec::new()).collect();
    let around = around.map(|around| {
        let starts = around.starts(&openers, &steps);
        (around, starts)
    });
    for (slide, owners, elsewhere) in steps {
        let DeckSlide {
            layout,
            title,
            body,
            body_frame,
            title_frame,
            areas,
            pictures,
            fills: _,
            shapes,
            behind,
            notes,
            animation: _,
            background,
            master,
            transition,
            motions: _,
            flipbooks: _,
            timelines: _,
            interactive: _,
            videos: _,
            advance: _,
            footer,
            furniture,
            furniture_drawings,
            backdrop,
            black: _,
        } = slide;
        // Every step's paragraphs go in the part of their block, never
        // back to an earlier part than the paragraph before.
        let mut bodies: Vec<Vec<Paragraph>> = (0..tops.len()).map(|_| Vec::new()).collect();
        let mut part = 0;
        // The first paragraph of each part.
        let mut firsts: Vec<Option<usize>> = vec![None; tops.len()];
        let columns = body.as_ref().and_then(|b| b.columns);
        let anchor = body.as_ref().and_then(|b| b.anchor);
        let paragraphs = body.map(|b| b.paragraphs).unwrap_or_default();
        for (i, paragraph) in paragraphs.into_iter().enumerate() {
            if let Some(owner) = owners.get(i) {
                part = part_of.get(owner).copied().unwrap_or(part).max(part);
            }
            firsts[part].get_or_insert(i);
            bodies[part].push(paragraph);
        }
        let mut held = match &around {
            Some((around, starts)) => around.parts(&shapes, starts, &firsts, (&owners, &elsewhere)),
            None => vec![PartShapes::default(); tops.len()],
        };
        for (k, mut paragraphs) in bodies.into_iter().enumerate() {
            let mut slide = DeckSlide::new(layout);
            slide.title = title.clone();
            slide.notes = notes.clone();
            slide.background = background;
            slide.master = master;
            slide.footer = footer.clone();
            slide.furniture = furniture.clone();
            slide.furniture_drawings = furniture_drawings.clone();
            slide.backdrop = backdrop.clone();
            if k == 0 {
                slide.transition = transition;
                slide.areas = areas.clone();
                slide.pictures = pictures.clone();
                slide.shapes = match around {
                    Some(_) => std::mem::take(&mut held[k].shapes),
                    None => shapes.clone(),
                };
                slide.behind = behind.clone();
                slide.body_frame = body_frame.filter(|_| !paragraphs.is_empty());
                slide.title_frame = title_frame;
            } else {
                slide.title_frame = kept.title.filter(|_| slide.title.is_some());
                let body = kept.body.filter(|_| !paragraphs.is_empty());
                let down = openers.get(k).map_or(0, |opener| down(*opener));
                slide.body_frame = body.map(|frame| lowered(frame, down));
                slide.shapes = std::mem::take(&mut held[k].shapes);
                slide.body_frame = held[k].body.or(slide.body_frame);
                // The shapes the room is for stay on the first part, or are
                // above the text of their own.
                let without = if around.is_some() {
                    1
                } else {
                    paragraphs.len()
                };
                for paragraph in paragraphs.iter_mut().take(without) {
                    drop_room(paragraph);
                }
            }
            if !paragraphs.is_empty() {
                slide.body = Some(TextBody {
                    anchor,
                    paragraphs,
                    shrink: None,
                    columns,
                    grows: false,
                });
            }
            let count = slide.body.as_ref().map_or(0, |b| b.paragraphs.len());
            let of = firsts[k].and_then(|first| owners.get(first..first + count));
            parts[k].push((slide, of.unwrap_or_default().to_vec()));
        }
    }
    for (k, part) in parts.iter_mut().enumerate() {
        let room = room(k, &openers);
        if heights[k] > room {
            shrink_part(part, (heights[k], room), percent, measured);
        }
    }
    out.extend(parts.into_iter().flatten().map(|(slide, _)| slide));
    part_of.retain(|_, part| *part > 0);
    part_of.into_keys().collect()
}

/// Shrinks the text of a part of a split slide, `needed` tall and a slide per
/// step, to the room `available` for it, by one scale on every step: by the
/// whole sizes PowerPoint sets, as text on one slide is (#2007). In a frame of
/// its own it starts where layout sets it, on every part.
fn shrink_part(
    part: &mut [(DeckSlide, Vec<Location>)],
    (needed, available): (i64, i64),
    percent: u32,
    measured: Measured<'_>,
) {
    let texts: Vec<TooTall<'_>> = part
        .iter()
        .filter_map(|(slide, owners)| {
            Some(TooTall {
                text: slide.body.as_ref()?,
                owners,
                lifted: slide.body_frame.is_some(),
                needed,
            })
        })
        .collect();
    // The room its paragraphs keep between them does not shrink; where that
    // is all there is, nothing holds the text.
    let kept = texts.iter().map(TooTall::kept).max().unwrap_or(0);
    let kept = if kept < available { kept } else { 0 };
    let ratio = shrink_scale(available - kept, needed - kept);
    let ratio = measured.shrunk_to(&texts, available, ratio, percent);
    if ratio >= 1.0 {
        return;
    }
    let shrunk = shrinking(ratio, percent);
    for (slide, owners) in part {
        if let Some(body) = &mut slide.body {
            let sinks = measured.sinks(body, owners, shrunk);
            slide.body_frame = slide.body_frame.map(|frame| lowered(frame, sinks));
            shrink_text(body, shrunk, percent);
        }
    }
}

/// Splits a tall slide set as one page ([`tall::LaidFor::Parts`]) with the
/// pictures between its text, each on the slide of the text it stands in
/// (#1797).
fn split_around(
    steps: Vec<(DeckSlide, Vec<Location>, Vec<Location>)>,
    mut measures: Vec<Option<(Vec<i64>, i64)>>,
    [frame, rest]: [Frame; 2],
    kept: Kept,
    fitting: Fitting,
    measured: Measured<'_>,
    out: &mut Vec<DeckSlide>,
) -> HashSet<Location> {
    // A picture below all the text takes room under it.
    for ((_, owners, elsewhere), measure) in steps.iter().zip(&mut measures) {
        let Some((starts, total)) = measure else {
            continue;
        };
        let last = owners.last().and_then(|o| measured.extents.get(o)?.first());
        let laid = measured.laid(owners, elsewhere);
        let foot = laid.iter().map(|(.., f)| f.y + f.height).max();
        if let (Some((_, last)), Some(foot), Some(start)) = (last, foot, starts.last()) {
            // Which its start leaves out where it is not the first block's.
            let blank = match owners.split_last() {
                Some((owner, before)) if !before.is_empty() && !before.contains(owner) => {
                    measured.blank(*owner)
                }
                _ => 0,
            };
            *total = (*total).max(start + blank + foot - last.y);
        }
    }
    let needed = |i: usize| measures[i].as_ref().map_or(0, |m| m.1);
    let Some(tallest) = (0..steps.len()).max_by_key(|&i| (needed(i), usize::MAX - i)) else {
        return HashSet::new();
    };
    let around = Around {
        measured,
        frame: kept.body.unwrap_or(rest),
        scale: measured.scale,
    };
    let room = |f: Frame| room(f, fitting);
    let rooms = [room(frame), room(rest)];
    split(
        steps,
        &measures,
        tallest,
        rooms,
        kept,
        (measured, Some(around)),
        out,
    )
}

/// Where the pictures between the text of a tall slide stand on the slides
/// it is split into.
#[derive(Clone, Copy)]
struct Around<'a> {
    measured: Measured<'a>,
    /// The frame of the text of the parts after the first.
    frame: Frame,
    /// How many times the size of layout's page the slide is down it.
    scale: f64,
}

/// The pictures of a part of a slide, and the frame of its text where they
/// stand above it.
#[derive(Clone, Default)]
struct PartShapes {
    shapes: Vec<Shape>,
    body: Option<Frame>,
}

impl Around<'_> {
    /// Where the box of a block and its first line start down its slide.
    fn start(&self, owner: Location, owners: &[Location], out: &[Location]) -> Option<(i64, i64)> {
        let y = |v: i64| (v as f64 * self.scale).round() as i64;
        let laid = self.measured.laid(owners, out);
        let (page, f) = self.measured.extents.get(&owner)?.first().copied()?;
        let top = self.measured.text_top(owners, owner, page, f, &laid);
        let line = self.measured.on_first_line(owner);
        let blank = self.measured.blank(owner);
        let line = line.map_or(top, |(_, line, _)| line.max(top - blank));
        Some((y(f.y), y(line)))
    }

    /// The part whose stretch of the slide holds a shape's middle.
    fn part(starts: &[(i64, i64)], shape: &Shape) -> usize {
        let at = native::frame_of(shape);
        let middle = at.y + at.height / 2;
        starts
            .partition_point(|(box_top, _)| *box_top <= middle)
            .max(1)
            - 1
    }

    /// Where each part starts, by the box of the block that opens it, and
    /// where the first of its text and its pictures is on any step, so that
    /// every step sets them alike.
    fn starts(
        &self,
        openers: &[Location],
        steps: &[(DeckSlide, Vec<Location>, Vec<Location>)],
    ) -> Vec<(i64, i64)> {
        let mut starts: Vec<(i64, i64)> = Vec::with_capacity(openers.len());
        for opener in openers {
            let of = steps.iter().find(|(_, owners, _)| owners.contains(opener));
            let start = of.and_then(|(_, owners, out)| self.start(*opener, owners, out));
            starts.push(start.or(starts.last().copied()).unwrap_or_default());
        }
        let mut firsts: Vec<i64> = starts.iter().map(|(_, line)| *line).collect();
        for shape in steps.iter().flat_map(|(slide, ..)| &slide.shapes) {
            if let Some(first) = firsts.get_mut(Self::part(&starts, shape)) {
                *first = (*first).min(native::frame_of(shape).y);
            }
        }
        starts
            .iter()
            .zip(firsts)
            .map(|(s, first)| (s.0, first))
            .collect()
    }

    /// The pictures of each part of a step, whose text starts at the
    /// paragraphs `firsts` of `owners`, as far from its text as layout sets
    /// them.
    fn parts(
        &self,
        shapes: &[Shape],
        starts: &[(i64, i64)],
        firsts: &[Option<usize>],
        (owners, elsewhere): (&[Location], &[Location]),
    ) -> Vec<PartShapes> {
        let mut out = vec![PartShapes::default(); firsts.len()];
        for shape in shapes {
            out[Self::part(starts, shape)].shapes.push(shape.clone());
        }
        for ((part, (_, top)), first) in out.iter_mut().zip(starts).zip(firsts).skip(1) {
            for shape in &mut part.shapes {
                let mut at = native::frame_of(shape);
                at.y += self.frame.y + INSET_Y - top;
                native::set_frame(shape, at);
            }
            let line = first.and_then(|i| self.start(owners[i], owners, elsewhere));
            let down = line.map_or(0, |(_, line)| line - top);
            part.body = (down > 0).then(|| Frame {
                y: self.frame.y + down,
                height: (self.frame.height - down).max(2 * INSET_Y),
                ..self.frame
            });
        }
        out
    }
}

/// The scale text set `needed` tall shrinks by to be `available` tall:
/// the ratio of the heights, which a list of one-line items needs. Text
/// whose lines wrap takes fewer lines when smaller, so it ends a little
/// short of the placeholder's foot, never past it.
fn shrink_scale(available: i64, needed: i64) -> f64 {
    available.max(0) as f64 / needed.max(1) as f64
}

/// How much room a text needs in a frame, of the height PowerPoint is
/// `known` to set it at and that of its boxes in layout: the smaller, as
/// `slide-fit-margin` is for what is not known, unless it is known not to
/// fit the frame.
fn needs(known: Option<i64>, laid: i64, frame: Frame) -> i64 {
    match known {
        Some(known) if known <= frame.height - 2 * INSET_Y => known.min(laid),
        Some(known) => known,
        None => laid,
    }
}

/// Text at its full size.
pub(super) const WHOLE: Shrink = Shrink {
    font_scale: 100_000,
    line_reduction: 0,
};

/// A frame whose top is `down` lower, its foot in place.
pub(super) fn lowered(frame: Frame, down: i64) -> Frame {
    Frame {
        y: frame.y + down,
        height: frame.height - down,
        ..frame
    }
}

/// Shrinks a text, with the spaces above its paragraphs, which PowerPoint
/// leaves as they are, its lines and those of the texts shrunk with it at
/// most `percent` of single spacing apart.
pub(super) fn shrink_text(text: &mut TextBody, shrunk: Shrink, percent: u32) {
    text.shrink = Some(shrunk);
    let share = tall::height_share(shrunk, percent);
    for paragraph in &mut text.paragraphs {
        if let Some(space) = &mut paragraph.own_space {
            let scaled = f64::from(*space) * share;
            *space = (scaled as u32).saturating_add(5) / 10 * 10;
        }
    }
}

/// What share of their distance lines `percent` of single spacing apart keep
/// where PowerPoint sets them closer by `reduction`, which it takes off that
/// percentage (measured, `tests/office/README.md`).
pub(super) fn line_share(reduction: u32, percent: u32) -> f64 {
    let percent = f64::from(percent.max(1));
    ((percent - f64::from(reduction)) / percent).max(0.1)
}

/// How PowerPoint shrinks text to `ratio` of its height (D-93-1): its lines
/// set closer, by 10% where it is to lose up to a fifth of its height and
/// by 20%, PowerPoint's most, where more, and its font smaller by the rest,
/// rounded down to PowerPoint's steps of 2.5% and no smaller than 25%. It
/// takes the 10% or 20% off the spacing its lines have, `percent` of single
/// spacing in thousandths.
pub(super) fn shrinking(ratio: f64, percent: u32) -> Shrink {
    let line_reduction = match ratio {
        r if r >= 0.9 => 0,
        r if r >= 0.8 => 10_000,
        _ => 20_000,
    };
    let lines = line_share(line_reduction, percent);
    let steps = (ratio / lines).clamp(MIN_SCALE, 1.0) * 40.0;
    Shrink {
        font_scale: steps.floor() as u32 * 2_500,
        line_reduction,
    }
}
