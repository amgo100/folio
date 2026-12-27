//! Where the title of a slide of a PDF-matching deck stands.

use folio_component::Location;
use folio_ooxml::deck::{Anchor, Frame};

use super::super::fit::INSET_Y;
use super::super::native;
use super::super::seat::{TEXT_SLACK, across, text_across, title_above};
use super::draft::Draft;
use super::seated::{Bodies, Seated};
use super::slides::Fitter;

/// The title of a source slide's steps, read from the first that has one.
pub(super) struct TitleOf {
    /// The frame of its placeholder.
    pub frame: Frame,
    /// Its frame in its area, and the title where it shares its area
    /// ([`Draft::title_in`]).
    moved: Option<Frame>,
    pub shared: Option<Location>,
    /// The title that layout sets.
    at: Option<Location>,
    /// The size it has, where that is not layout's.
    size: Option<u32>,
    /// The block of its first line, where it stands where layout sets it.
    line: Option<Location>,
    /// The blocks of its paragraphs on any step.
    owners: Vec<Location>,
}

impl Fitter<'_, '_> {
    /// Reads the title of a slide from the drafts of its steps.
    pub(super) fn title_of(&self, made: &[Draft], beside_picture: bool) -> TitleOf {
        let titled = made.iter().find(|d| d.out.title.is_some());
        let titled = titled.unwrap_or(&made[0]);
        let (moved, shared) = titled.title_in.unwrap_or_default();
        let at = titled.own_title;
        // A title at the top of its box stands where layout sets it
        // (D-1969-1); one its area's rule aligns stands where PowerPoint's
        // anchor puts it, as on a template, whose placeholder is its own. One
        // that layout sets below a picture, which leaves for its own
        // placeholder, stays in its own too.
        let starts = self.setup.template.is_none()
            && !(beside_picture && self.below_picture(titled.group, at))
            && titled
                .out
                .title
                .as_ref()
                .is_some_and(|title| matches!(title.anchor, None | Some(Anchor::Top)));
        let line = titled.title_owners.first().copied().or(titled.title);
        let owners = made.iter().flat_map(|made| &made.title_owners);
        TitleOf {
            frame: titled.title_frame,
            moved,
            shared,
            at,
            size: titled.title_size(&self.title_sizes),
            line: line.filter(|_| starts),
            owners: owners.copied().collect(),
        }
    }

    /// Whether layout sets a slide's title below one of its pictures.
    fn below_picture(&self, group: usize, title: Option<Location>) -> bool {
        let extents = &self.laid.extents;
        title
            .and_then(|title| extents.get(&title)?.first())
            .zip(self.setup.slides.slides.get(group))
            .is_some_and(|((page, title), slide)| {
                let pictures = slide.pictures.iter();
                let mut boxes = pictures.filter_map(|p| extents.get(p)?.first());
                boxes.any(|(on, f)| (on, f.y) < (page, title.y))
            })
    }

    /// Sets a slide's title clear of what follows it, or where layout does,
    /// on every step alike; the frame of its own it then has, if it has one.
    pub(super) fn set_title(&self, seated: &mut Seated, bodies: &Bodies) -> Option<Frame> {
        let y = |v: i64| (v as f64 * self.setup.scale.1).round() as i64;
        let title = &seated.title;
        let box_of = |title: Location| self.laid.extents.get(&title)?.first().copied();
        // Where layout sets the title, its foot and its height, while the
        // title stands where the master does.
        let laid = title.at.and_then(box_of);
        let laid = laid.map(|(_, f)| (y(f.y + f.height), y(f.height)));
        // The shapes that layout sets below it.
        let below = laid.map_or(title.frame.y + 1, |(foot, _)| foot - TEXT_SLACK);
        let shapes = seated
            .slides
            .iter()
            .flat_map(|(out, ..)| out.shapes.iter().chain(&out.behind))
            .map(native::frame_of)
            .filter(|f| across(text_across(title.frame), *f) && f.y >= below)
            .map(|f| f.y)
            .min();
        let next = shapes.into_iter().chain(bodies.text_top).min();
        let highest = shapes.into_iter().chain(bodies.highest).min();
        let set = self.title_lines(title, next);
        // As tall as layout sets it, where it takes several lines.
        let least = match (laid, set) {
            (Some((_, height)), Some((top, foot))) => height.max(foot - top) + 2 * INSET_Y,
            (Some((_, height)), None) => height + 2 * INSET_Y,
            (None, Some((top, foot))) => foot - top + 2 * INSET_Y,
            (None, None) => 0,
        };
        // A title set by its first line is clear of what follows it, as in
        // layout, without a shorter box.
        let highest = highest.filter(|_| set.is_none());
        let above = highest.and_then(|top| title_above(title.frame, top, least));
        // One that shares its area stands where layout sets it.
        let shared = title.shared.and_then(box_of).map(|(_, laid)| Frame {
            y: y(laid.y) - INSET_Y,
            height: y(laid.height) + 2 * INSET_Y,
            ..title.frame
        });
        let own = shared.or(title.moved);
        // Its first line on layout's baseline, down to its box's foot. A slide
        // that needs no box of its own for that follows its master
        // ([`super::super::finish`]).
        let set = set.map(|(top, _)| {
            let within = own.unwrap_or(title.frame);
            let y = top - INSET_Y;
            Frame {
                y,
                height: (within.y + within.height - y).max(least).max(2 * INSET_Y),
                ..within
            }
        });
        let own = set.or(own);
        let wins = set.is_some() || title.shared.is_some();
        for (out, ..) in &mut seated.slides {
            if out.title.is_some() {
                let given = above.or(out.title_frame);
                out.title_frame = match own {
                    Some(own) if wins || given.is_none() => Some(own),
                    _ => given,
                };
            }
        }
        own
    }

    /// Where the lines of a title that stands where layout sets it start and
    /// end on the slide, the first on layout's baseline; `next` is where what
    /// follows it starts.
    fn title_lines(&self, title: &TitleOf, next: Option<i64>) -> Option<(i64, i64)> {
        let measured = self.texts.measured();
        let y = |v: i64| (v as f64 * self.setup.scale.1).round() as i64;
        let line = title.line?;
        let (page, top, foot) = measured.title_lines(line, title.size)?;
        // Down to the foot of its last paragraph on any step.
        let owners = title.owners.iter();
        let feet = owners
            .filter_map(|owner| measured.title_lines(*owner, title.size))
            .filter(|(on, ..)| *on == page)
            .map(|(.., foot)| foot);
        let foot = feet.fold(foot, i64::max);
        let (top, foot) = (y(top), y(foot));
        if title.at.is_some() {
            return Some((top, foot));
        }
        // One in another size than layout's, and so taller, ends above what
        // follows it, a shape's box or the body's text, and stays on the
        // slide.
        let blank = measured.title_blank(line, title.size);
        let past = next
            .map_or(0, |next| (foot - next).max(0))
            .min(top + y(blank));
        Some((top - past, foot - past))
    }
}
