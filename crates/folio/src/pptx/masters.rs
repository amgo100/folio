//! What most slides of a master share, written once on the master: the
//! places, spacing and look of their titles and text.

use std::collections::BTreeMap;

use folio_component::Abs;
use folio_ooxml::deck::{
    BULLET, Bullet, DeckRun, DeckSlide, Frame, Layout, Master, PlaceholderKind, TextBody, TextStyle,
};

use super::lines::{EXACT_DROP, SINGLE, percent_share};
use super::native;
use super::seat::{OPENS, TEXT_SLACK};
use super::styles::diff;
use crate::office_shapes::emu;

/// Says that a text stands at the top of its box where the slide's layout
/// aligns its placeholder's text (D-1969-1), which it would follow.
pub(super) fn top_against_layout(slide: &mut DeckSlide, layouts: &[Layout]) {
    let Some(layout) = layouts.get(slide.layout) else {
        return;
    };
    let aligns = |kind: &PlaceholderKind| {
        let mut own = layout.placeholders.iter().filter(|p| p.kind == *kind);
        own.any(|p| p.anchor.is_some())
    };
    let areas = slide.areas.iter_mut().map(|area| {
        let kind = PlaceholderKind::Other(area.name.clone());
        (kind, &mut area.body)
    });
    let title = slide.title.as_mut().map(|t| (PlaceholderKind::Title, t));
    let body = slide.body.as_mut().map(|b| (PlaceholderKind::Body, b));
    for (kind, text) in title.into_iter().chain(body).chain(areas) {
        if text.anchor.is_none() && aligns(&kind) {
            text.anchor = Some(folio_ooxml::deck::Anchor::Top);
        }
    }
}

/// How much higher than each layout says the text of its placeholder of `kind`
/// starts on most of its slides under the `master`th
/// master, in EMU (D-1969-1), whose slides follow that layout then: the others
/// keep boxes of their own. Body text below something else, such as a picture,
/// starts where that ends, and says nothing of its layout, nor does text on a
/// slide that has no title above it. A layout without
/// slides takes what most of the master's do, where that is about where their
/// layouts say, but for the room that a title's line spacing leaves above it,
/// at the master's title size `size` where its text has none. `own` is where
/// the text stands in a deck without layouts.
pub(super) fn raises(
    kind: &PlaceholderKind,
    slides: &mut [DeckSlide],
    layouts: &[Layout],
    (own, size): (Option<Frame>, Option<u32>),
    master: usize,
) -> Vec<folio_ooxml::deck::Raise> {
    let title = *kind == PlaceholderKind::Title;
    let area = |slide: &DeckSlide| match kind {
        PlaceholderKind::Other(name) => {
            (slide.areas.iter()).position(|area| area.name == *name && area.placeholder.is_some())
        }
        _ => None,
    };
    let text = |slide: &DeckSlide| {
        let text = match kind {
            PlaceholderKind::Title => slide.title.as_ref(),
            PlaceholderKind::Body => slide.body.as_ref(),
            _ => area(slide).map(|n| &slide.areas[n].body),
        };
        text.map(|text| (text.anchor, text.grows))
    };
    let top = |anchor| matches!(anchor, None | Some(folio_ooxml::deck::Anchor::Top));
    let placed = |slide: &DeckSlide| match kind {
        PlaceholderKind::Title => slide.title_frame,
        PlaceholderKind::Body => slide.body_frame,
        _ => (area(slide).map(|n| &slide.areas[n]))
            .filter(|area| area.moved)
            .map(|area| area.frame),
    };
    let foot = |f: Frame| f.y + f.height;
    let laid = |layout: usize| match layouts.get(layout) {
        Some(layout) => layout.frame(kind),
        None => own,
    };
    let raise = |slide: &DeckSlide| {
        let (anchor, grows) = text(slide)?;
        let laid = laid(slide.layout)?;
        let set = match placed(slide) {
            // Not body text in a box as tall as its columns (D-1902-1) or one
            // that the slide aligns.
            Some(set) if title || (!grows && top(anchor)) => set,
            // One without a box of its own stands where the layout says.
            None if !grows && top(anchor) => laid,
            _ => return None,
        };
        // Nor a text in another place, such as another area.
        let alike = (set.x, set.width, foot(set)) == (laid.x, laid.width, foot(laid));
        alike.then_some(laid.y - set.y)
    };
    let below_others = |slide: &DeckSlide| {
        let pictures = slide.pictures.iter().map(|(_, frame)| *frame);
        let mut others = slide.shapes.iter().map(native::frame_of).chain(pictures);
        !title
            && placed(slide).is_some_and(|set| {
                others.any(|f| f.y < set.y && f.x < set.x + set.width && set.x < f.x + f.width)
            })
    };
    // The least of those as common.
    let most = |raises: &mut dyn Iterator<Item = i64>| {
        let mut counts: BTreeMap<i64, usize> = BTreeMap::new();
        for raise in raises {
            *counts.entry(raise).or_default() += 1;
        }
        let common = counts
            .into_iter()
            .max_by_key(|(raise, count)| (*count, std::cmp::Reverse(raise.abs())));
        common.map(|(raise, _)| raise)
    };
    let of_master = |slide: &&DeckSlide| slide.master == master && text(slide).is_some();
    // Text on a slide without the title its layout has a place for starts
    // where the title would be.
    let untitled = |slide: &DeckSlide| {
        let layout = layouts.get(slide.layout);
        !title
            && slide.title.is_none()
            && layout.is_none_or(|l| l.frame(&PlaceholderKind::Title).is_some())
    };
    let says = |slide: &&DeckSlide| of_master(slide) && !below_others(slide) && !untitled(slide);
    // What a title's first line has above it for its spacing.
    let spaced = |slide: &DeckSlide| {
        let line = slide.title.as_ref().filter(|_| title);
        let line = line.and_then(|text| text.paragraphs.first());
        let Some((line, percent)) = line.and_then(|line| Some((line, line.line_percent?))) else {
            return 0;
        };
        let sizes = line.runs.iter().filter_map(|run| run.style.size.or(size));
        let single = 1.2 * f64::from(sizes.max().unwrap_or(0)) / 100.0;
        emu(Abs::pt(
            EXACT_DROP * single * (percent_share(percent) - 1.0),
        ))
    };
    let near = most(
        &mut (slides.iter().filter(says))
            .filter_map(|slide| Some((raise(slide)?, spaced(slide))))
            .filter(|(raise, spaced)| (raise - spaced).abs() <= OPENS)
            .map(|(raise, _)| raise),
    );
    let raises: Vec<i64> = (0..layouts.len().max(1))
        .map(|n| {
            // One whose rule aligns its text sets it in its own area.
            let placeholders = layouts.get(n).map(|l| l.placeholders.iter());
            let mut aligned = placeholders
                .into_iter()
                .flatten()
                .filter(|p| p.kind == *kind);
            if aligned.any(|p| p.anchor.is_some()) {
                return 0;
            }
            let on = || slides.iter().filter(says).filter(|s| s.layout == n);
            match slides.iter().filter(of_master).any(|s| s.layout == n) {
                true => most(&mut on().filter_map(raise)),
                false => near,
            }
            .unwrap_or(0)
        })
        .collect();
    for slide in slides.iter_mut().filter(|s| s.master == master) {
        let common = raises.get(slide.layout).copied().unwrap_or(0);
        let frame = if raise(slide).is_some_and(|own| (own - common).abs() <= TEXT_SLACK) {
            None
        } else if common != 0
            && placed(slide).is_none()
            && let Some((anchor, _)) = text(slide)
            && (!title || !top(anchor))
        {
            // A title that PowerPoint aligns, and body text in its layout's
            // place, stand so in the layout's own area.
            laid(slide.layout)
        } else {
            continue;
        };
        match kind {
            PlaceholderKind::Title => slide.title_frame = frame,
            PlaceholderKind::Body => slide.body_frame = frame,
            _ => {
                if let Some(n) = area(slide) {
                    slide.areas[n].moved = frame.is_some();
                }
            }
        }
    }
    (raises.into_iter().enumerate())
        .filter(|(_, by)| *by != 0)
        .map(|(layout, by)| folio_ooxml::deck::Raise {
            layout,
            kind: kind.clone(),
            by,
        })
        .collect()
}

/// The body text on the slides of the `master`th master that takes its style
/// from it.
pub(super) fn body_texts<'a>(
    slides: &'a mut [DeckSlide],
    layouts: &'a [Layout],
    master: usize,
) -> Vec<&'a mut TextBody> {
    slides
        .iter_mut()
        .filter(|slide| slide.master == master)
        .flat_map(|slide| {
            // Text in a box of its own does not follow the master.
            let layout = layouts.get(slide.layout);
            let follows = layout.is_none_or(|l| l.frame(&PlaceholderKind::Body).is_some());
            let areas = slide.areas.iter_mut();
            let held = areas.filter(|area| area.placeholder.is_some());
            let body = slide.body.iter_mut().filter(move |_| follows);
            body.chain(held.map(|area| &mut area.body))
        })
        .collect()
}

/// The spacing of the lines of most paragraphs of the body `texts` of a
/// master's slides that are not in single spacing, in thousandths of a percent
/// of it, taken off those that have it; `None` where all are. The others say
/// theirs, single spacing too.
pub(super) fn common_lines(mut texts: Vec<&mut TextBody>) -> Option<u32> {
    let mut counts: BTreeMap<u32, usize> = BTreeMap::new();
    let paragraphs = texts.iter().flat_map(|text| &text.paragraphs);
    for paragraph in paragraphs.filter(|p| p.line_spacing.is_none()) {
        let percent = paragraph.line_percent.unwrap_or(SINGLE);
        *counts.entry(percent).or_default() += 1;
    }
    // New text takes it: not the single spacing of paragraphs with formulas,
    // unless all have it. The smallest of those as common.
    let (common, _) = counts
        .into_iter()
        .max_by_key(|(percent, count)| (*percent != SINGLE, *count, std::cmp::Reverse(*percent)))?;
    for paragraph in texts.iter_mut().flat_map(|text| &mut text.paragraphs) {
        let percent = paragraph.line_percent.unwrap_or(SINGLE);
        paragraph.line_percent = (percent != common).then_some(percent);
    }
    (common != SINGLE).then_some(common)
}

/// Gives the title style of the `n`th master the spacing most of its slides'
/// titles have, and a layout's title what most of its own have where that is
/// another, and takes both off the titles (D-2014-1). As in [`title_looks`],
/// which gave the styles their sizes, each slide of the document counts once
/// (`groups`), and a title that mixes two spacings does not count; of two as
/// common, it is the one of titles in the style's size.
pub(super) fn title_lines(
    master: &mut Master,
    slides: &mut [DeckSlide],
    layouts: &[Layout],
    groups: &[(usize, std::ops::Range<usize>, usize)],
    n: usize,
) {
    use folio_ooxml::deck::LayoutTitle;
    let count = layouts.len().max(1);
    let own_size = |layout| {
        let own = master.layout_titles.iter().find(|own| own.layout == layout);
        own.and_then(|own| own.style.size).or(master.title.size)
    };
    let sizes: Vec<Option<u32>> = (0..count).map(own_size).collect();
    // A title in a box of its own does not follow the master.
    let follows = |slide: &DeckSlide| {
        let layout = layouts.get(slide.layout);
        slide.master == n && layout.is_none_or(|l| l.frame(&PlaceholderKind::Title).is_some())
    };
    // Each title's layout, spacing and size.
    let counted: Vec<(usize, u32, Option<u32>)> = groups
        .iter()
        .filter_map(|(_, range, _)| {
            let mut slides = slides.get(range.clone())?.iter();
            let slide = slides.find(|s| s.title.is_some())?;
            let title = slide.title.as_ref().filter(|_| follows(slide))?;
            let paragraphs = title.paragraphs.iter();
            // Not the single spacing of titles with formulas.
            let mut spaced = paragraphs.filter_map(|p| {
                let percent = p.line_percent.filter(|percent| *percent != SINGLE)?;
                p.line_spacing.is_none().then_some((p, percent))
            });
            let (first, percent) = spaced.next()?;
            let size = first.runs.first().and_then(|run| run.style.size);
            let size = size.or(sizes.get(slide.layout).copied().flatten());
            let alike = spaced.all(|(_, other)| other == percent);
            alike.then_some((slide.layout, percent, size))
        })
        .collect();
    let most = |on: Option<usize>, size: Option<u32>| {
        let mut counts: BTreeMap<u32, (usize, usize)> = BTreeMap::new();
        for (layout, percent, own) in &counted {
            if on.is_none_or(|on| on == *layout) {
                let (all, sized) = counts.entry(*percent).or_default();
                *all += 1;
                *sized += usize::from(*own == size);
            }
        }
        let common = counts
            .into_iter()
            .max_by_key(|(percent, count)| (*count, std::cmp::Reverse(*percent)));
        common.map(|(percent, _)| percent)
    };
    let common = most(None, master.title.size);
    let looks: Vec<Option<u32>> = (0..count)
        .map(|layout| most(Some(layout), sizes[layout]).or(common))
        .collect();
    for slide in slides.iter_mut().filter(|s| follows(s)) {
        let style = looks.get(slide.layout).copied().flatten().or(common);
        let paragraphs = slide.title.iter_mut().flat_map(|t| &mut t.paragraphs);
        for paragraph in paragraphs.filter(|p| p.line_spacing.is_none()) {
            let percent = paragraph.line_percent.unwrap_or(SINGLE);
            paragraph.line_percent = (percent != style.unwrap_or(SINGLE)).then_some(percent);
        }
    }
    master.title_line_percent = common;
    for (layout, percent) in looks.into_iter().enumerate() {
        let Some(percent) = percent.filter(|_| percent != common) else {
            continue;
        };
        let titles = &mut master.layout_titles;
        match titles.iter_mut().find(|own| own.layout == layout) {
            Some(own) => own.line_percent = Some(percent),
            None => titles.push(LayoutTitle {
                layout,
                style: TextStyle::default(),
                align: None,
                line_percent: Some(percent),
            }),
        }
    }
}

/// The bullets of most list items of each level in the body `texts` of a
/// master's slides, where they are not [`BULLET`], taken off the items that
/// have them: the others say theirs. `on_template` the levels' bullets are
/// the template's, and no item says another.
pub(super) fn common_bullets(
    mut texts: Vec<&mut TextBody>,
    on_template: bool,
) -> Vec<Option<String>> {
    let mut counts: BTreeMap<(usize, Option<String>), usize> = BTreeMap::new();
    let items = |text: &&mut TextBody| -> Vec<(usize, Option<String>)> {
        let own = text.paragraphs.iter();
        let own = own
            .filter(|p| p.bullet == Bullet::Inherit && !(p.runs.is_empty() && p.math.is_empty()));
        own.map(|p| (usize::from(p.level), p.marker.sign.clone()))
            .collect()
    };
    for item in texts.iter().flat_map(items) {
        *counts.entry(item).or_default() += 1;
    }
    let mut most: BTreeMap<usize, (usize, Option<String>)> = BTreeMap::new();
    if !on_template {
        for ((level, sign), count) in counts {
            let own = most.entry(level).or_default();
            // Of two as common, the first in order.
            if count > own.0 {
                *own = (count, sign);
            }
        }
    }
    let levels = most.keys().max().map_or(0, |level| level + 1);
    let mut out: Vec<Option<String>> = vec![None; levels];
    for (level, (_, sign)) in most {
        out[level] = sign;
    }
    for paragraph in texts.iter_mut().flat_map(|text| &mut text.paragraphs) {
        if paragraph.bullet != Bullet::Inherit {
            continue;
        }
        let of_master = out.get(usize::from(paragraph.level)).cloned().flatten();
        let own = paragraph.marker.sign.take();
        if own != of_master && !on_template {
            paragraph.marker.sign = own.or_else(|| Some(BULLET.to_owned()));
        }
    }
    if out.iter().all(Option::is_none) {
        out.clear();
    }
    out
}

/// The space above most paragraphs of the body text on the slides of the
/// `master`th master, in hundredths of a point, taken off those that have
/// it; `None` where most have none.
pub(super) fn common_space(
    slides: &mut [DeckSlide],
    layouts: &[Layout],
    master: usize,
) -> Option<u32> {
    let mut counts: BTreeMap<u32, usize> = BTreeMap::new();
    let mut texts = body_texts(slides, layouts, master);
    let paragraphs = |text: &&mut TextBody| -> Vec<u32> {
        let written = text.paragraphs.iter().filter(|p| p.space_before.is_none());
        written.filter_map(|p| p.own_space).collect()
    };
    for space in texts.iter().flat_map(paragraphs) {
        *counts.entry(space).or_default() += 1;
    }
    // The smallest of those as common.
    let (common, _) = counts
        .into_iter()
        .max_by_key(|(space, count)| (*count, std::cmp::Reverse(*space)))?;
    for paragraph in texts.iter_mut().flat_map(|text| &mut text.paragraphs) {
        if paragraph.own_space == Some(common) {
            paragraph.own_space = None;
        }
    }
    (common > 0).then_some(common)
}

/// A title's look, the properties its master and layout may hold for it: the
/// font, size, colour, weight, italics and capitals, all said, and the
/// alignment.
type TitleLook = (TextStyle, folio_ooxml::deck::Align);

/// Gives the title style of the `master`th master what most of its slides'
/// titles have, and a layout's title what most of its own have beyond that,
/// and takes both off the titles, which say only what differs (D-1996-1): a
/// slide added in PowerPoint then has a title as the deck's own, and a change
/// of the master reaches them. Each slide of the document counts once, by the
/// first of the slides it makes (`groups`). `align` is how the master says
/// its titles are aligned.
pub(super) fn title_looks(
    (master, align): (&mut Master, folio_ooxml::deck::Align),
    slides: &mut [DeckSlide],
    layouts: &[Layout],
    groups: &[(usize, std::ops::Range<usize>, usize)],
    n: usize,
) {
    use folio_ooxml::deck::{Align, LayoutTitle};
    // A title in a text box of its own takes the master's style, which the
    // writer repeats on it, but no alignment and nothing of a layout.
    let follows = |slide: &DeckSlide| {
        let layout = layouts.get(slide.layout);
        layout.is_none_or(|l| l.frame(&PlaceholderKind::Title).is_some())
    };
    let declared: TitleLook = (all_said(&master.title_on(0)), align);
    let counted: Vec<(usize, Vec<TitleLook>)> = groups
        .iter()
        .filter_map(|(_, range, _)| {
            slides
                .get(range.clone())?
                .iter()
                .find(|s| s.title.is_some())
        })
        .filter(|slide| slide.master == n && follows(slide))
        .map(|slide| {
            let paragraphs = slide.title.iter().flat_map(|title| &title.paragraphs);
            let runs = paragraphs.flat_map(|p| {
                let align = p.align.unwrap_or(Align::Start);
                // Not a space that keeps room for something.
                let text = p.runs.iter().filter(|run| !run.text.trim().is_empty());
                text.map(move |run| (run, align))
            });
            let look =
                |(run, align): (&DeckRun, _)| (all_said(&run.style.over(&declared.0)), align);
            (slide.layout, runs.map(look).collect())
        })
        .collect();
    let all: Vec<&[TitleLook]> = counted.iter().map(|(_, title)| &**title).collect();
    let common = common_look(&all, &declared);
    // Only what the master's style does not say already.
    master.title = diff(&common.0, &declared.0).over(&master.title);
    master.title_align = (common.1 != Align::Start).then_some(common.1);
    let looks: Vec<TitleLook> = (0..layouts.len().max(1))
        .map(|layout| {
            let own = counted.iter().filter(|(on, _)| *on == layout);
            let own: Vec<&[TitleLook]> = own.map(|(_, title)| &**title).collect();
            common_look(&own, &common)
        })
        .collect();
    master.layout_titles = looks
        .iter()
        .enumerate()
        .filter(|(_, look)| **look != common)
        .map(|(layout, look)| LayoutTitle {
            layout,
            style: diff(&look.0, &common.0),
            align: (look.1 != common.1).then_some(look.1),
            line_percent: None,
        })
        .collect();
    for slide in slides.iter_mut().filter(|s| s.master == n) {
        let follows = follows(slide);
        let look = looks.get(slide.layout).filter(|_| follows);
        let (style, align) = look.unwrap_or(&common);
        for paragraph in slide.title.iter_mut().flat_map(|t| &mut t.paragraphs) {
            for run in &mut paragraph.runs {
                run.style = diff(&all_said(&run.style.over(&declared.0)), style);
            }
            for math in &mut paragraph.math {
                // A formula in bold text or in capitals stays as it is.
                let off = |on: Option<bool>| (on == Some(true)).then_some(false);
                math.style.bold = math.style.bold.or(off(style.bold));
                math.style.caps = math.style.caps.or(off(style.caps));
            }
            if !follows {
                continue;
            }
            let own = paragraph.align.unwrap_or(Align::Start);
            paragraph.align = (own != *align).then_some(own);
            // The master's title style has no marker and no indent.
            if paragraph.bullet == Bullet::None
                && paragraph.level == 0
                && paragraph.hang.is_none()
                && paragraph.inset.0 <= 0
                && !paragraph.hidden
            {
                paragraph.bullet = Bullet::Inherit;
            }
        }
    }
}

/// `style` with what it leaves out said: not bold, not italic, no capitals.
fn all_said(style: &TextStyle) -> TextStyle {
    TextStyle {
        bold: Some(style.bold == Some(true)),
        italic: Some(style.italic == Some(true)),
        caps: Some(style.caps == Some(true)),
        ..style.clone()
    }
}

/// For each property of a look, what most of `titles` have, each the looks of
/// its runs, those with one value in all of them: `base`'s where as many have
/// it, else the first of those as common.
fn common_look(titles: &[&[TitleLook]], base: &TitleLook) -> TitleLook {
    fn most<T: PartialEq + Clone>(
        titles: &[&[TitleLook]],
        base: &TitleLook,
        of: impl Fn(&TitleLook) -> &T,
    ) -> T {
        let mut counts: Vec<(&T, usize)> = vec![(of(base), 0)];
        for title in titles {
            let Some(value) = title.first().map(&of) else {
                continue;
            };
            if title.iter().any(|look| of(look) != value) {
                continue;
            }
            match counts.iter_mut().find(|(other, _)| *other == value) {
                Some((_, count)) => *count += 1,
                None => counts.push((value, 1)),
            }
        }
        let most = counts.iter().map(|(_, count)| *count).max();
        let found = counts.iter().find(|(_, count)| Some(*count) == most);
        found.map_or_else(|| of(base).clone(), |(value, _)| (*value).clone())
    }
    let style = TextStyle {
        font: most(titles, base, |(style, _)| &style.font),
        size: most(titles, base, |(style, _)| &style.size),
        color: most(titles, base, |(style, _)| &style.color),
        bold: most(titles, base, |(style, _)| &style.bold),
        italic: most(titles, base, |(style, _)| &style.italic),
        caps: most(titles, base, |(style, _)| &style.caps),
        ..base.0.clone()
    };
    (style, most(titles, base, |(_, align)| align))
}
