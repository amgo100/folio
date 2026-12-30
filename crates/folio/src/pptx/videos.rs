//! Online videos in PowerPoint (SPEC §11.3, D-2249-2): the picture that a
//! `#video` shows (SPEC §13.10) plays the video in the site's own player
//! where it stands, as *Insert, Online Videos* makes one. A click on it
//! plays it, and so does the step it starts on.

use std::collections::{BTreeSet, HashMap};

use ecow::{EcoString, eco_format};
use folio_component::{Embed, Location, Value};
use folio_core::runtime::{EmbedPicture, StartSite};
use folio_ooxml::deck::effects::Target;
use folio_ooxml::deck::motion::Begin;
use folio_ooxml::deck::video::Video;
use folio_ooxml::deck::{DeckSlide, Shape};
use folio_ooxml::media::Image;
use folio_syntax::Span;

/// The videos of a build, by the picture each shows.
pub(super) type Videos = HashMap<Location, OnlineVideo>;

/// An online video of a build.
pub(super) struct OnlineVideo {
    /// The address of its site's player.
    address: EcoString,
    start: Option<StartSite>,
}

/// The videos among a build's elements with embeds.
pub(super) fn videos(embeds: Vec<EmbedPicture>) -> Videos {
    let video = |embed: EmbedPicture| {
        let address = address(&embed.embed)?;
        let start = embed.start;
        Some((embed.picture, OnlineVideo { address, start }))
    };
    embeds.into_iter().filter_map(video).collect()
}

/// The address of the player of a video, as PowerPoint takes it.
fn address(embed: &Embed) -> Option<EcoString> {
    let field = |name: &str| {
        let mut fields = embed.fields.iter();
        fields.find(|(n, _)| n.as_str() == name).map(|(_, v)| v)
    };
    let word = |name: &str| match field(name) {
        Some(Value::Str(word)) => Some(word),
        _ => None,
    };
    // In whole seconds.
    let time = |name: &str| match field(name) {
        Some(Value::Number(seconds)) if seconds.get() > 0.0 => Some(seconds.get()),
        _ => None,
    };
    if embed.kind.as_str() != "video" {
        return None;
    }
    let id = word("id")?;
    Some(match word("site")?.as_str() {
        "youtube" => {
            let mut address = eco_format!("https://www.youtube.com/embed/{id}?feature=oembed");
            for (name, time) in [("start", time("from")), ("end", time("to"))] {
                if let Some(time) = time {
                    address.push_str(&format!("&{name}={time}"));
                }
            }
            address
        }
        "vimeo" => {
            let mut address = eco_format!("https://player.vimeo.com/video/{id}");
            if let Some(key) = word("key") {
                address.push_str(&format!("?h={key}"));
            }
            if let Some(from) = time("from") {
                address.push_str(&format!("#t={from}s"));
            }
            address
        }
        _ => return None,
    })
}

/// The steps of its source slide that a slide shows.
pub(super) struct Steps {
    /// The one it starts at, then the one each click brings.
    pub clicks: Vec<u32>,
    /// The last before the next slide.
    pub last: u32,
}

/// Gives a slide the click of each step that only starts a video, before
/// what plays on the slide counts its clicks.
pub(super) fn add_clicks(
    videos: &Videos,
    slide: &mut DeckSlide,
    mut steps: Steps,
    log: &[(Span, Location)],
) -> Steps {
    if videos.is_empty() {
        return steps;
    }
    let pictures = slide.pictures.iter().map(|(picture, _)| picture);
    let shapes = slide.shapes.iter().filter_map(|shape| match shape {
        Shape::Picture { picture, .. } => Some(picture),
        _ => None,
    });
    let starts = pictures.chain(shapes).filter_map(|picture| {
        let (_, at) = log.get(picture.provenance.0 as usize)?;
        match videos.get(at)?.start {
            Some(StartSite::Step(step)) => Some(step),
            _ => None,
        }
    });
    for step in starts.collect::<BTreeSet<u32>>() {
        let first = steps.clicks.first().copied().unwrap_or(u32::MAX);
        if !(first..=steps.last).contains(&step) {
            continue;
        }
        if let Err(click) = steps.clicks.binary_search(&step) {
            let clicks = &mut slide.animation.clicks;
            clicks.insert((click - 1).min(clicks.len()), Vec::new());
            steps.clicks.insert(click, step);
        }
    }
    steps
}

/// Has the pictures of `videos` on a slide play them, on the clicks of `steps`
/// ([`add_clicks`]), where `log` is the deck's provenance, by id.
pub(super) fn apply(
    videos: &Videos,
    slide: &mut DeckSlide,
    steps: &Steps,
    log: &[(Span, Location)],
) {
    if videos.is_empty() {
        return;
    }
    let mut found = Vec::new();
    let pictures = slide.pictures.iter_mut().enumerate();
    let pictures = pictures.map(|(n, (picture, _))| (Target::Picture(n), picture));
    let shapes = slide.shapes.iter_mut().enumerate();
    let shapes = shapes.filter_map(|(n, shape)| match shape {
        Shape::Picture { picture, .. } => Some((Target::Shape(n), picture)),
        _ => None,
    });
    for (target, picture) in pictures.chain(shapes) {
        let location = log.get(picture.provenance.0 as usize).map(|(_, at)| at);
        let Some((at, video)) = location.and_then(|at| videos.get_key_value(at)) else {
            continue;
        };
        // PowerPoint's own are rasters.
        if let Image::Svg { fallback, .. } = &picture.image {
            picture.image = Image::Png(fallback.bytes().to_vec());
        }
        found.push((target, *at, video));
    }
    let first = slide.videos.len();
    let mut shows = Vec::new();
    for (target, at, video) in found {
        let begin = match video.start {
            Some(StartSite::Step(step)) => begin(slide, target, step, steps),
            _ => None,
        };
        slide.videos.push(Video {
            target,
            address: video.address.to_string(),
            begin,
        });
        shows.push(at);
    }
    // A picture that a step restyles is there once for each look. The one in
    // view first plays the video.
    let made = &mut slide.videos[first..];
    let click = |video: &Video| video.begin.map(|Begin::Click(n)| n);
    for n in 0..made.len() {
        let own = click(&made[n]);
        let sooner = |other: usize| {
            let order = (click(&made[other]), other) < (own, n);
            order && shows[other] == shows[n] && click(&made[other]).is_some()
        };
        if own.is_some() && (0..made.len()).any(sooner) {
            made[n].begin = None;
        }
    }
}

/// The click of a slide that starts a video at `step`, 0 for the slide
/// itself; `None` where it starts on another slide, or is not in view.
fn begin(slide: &DeckSlide, target: Target, step: u32, steps: &Steps) -> Option<Begin> {
    let click = steps.clicks.binary_search(&step).ok()?;
    let click = (click as u32).max(super::flipbook::entering(slide, target));
    super::motion::visible(slide, target, click).then_some(Begin::Click(click))
}
