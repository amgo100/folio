//! Entrance, exit and emphasis effects as PowerPoint's click build
//! sequence (SPEC §10.2, §10.4, #1291, #1292).
//!
//! A slide's [`Animation`] is a list of clicks, each a list of effects on
//! whole shapes or whole paragraphs: the entrances, exits and emphasis
//! effects of the step planner's clicks ([`super::plan`]). They are written
//! as the slide's `p:timing`: a main sequence whose clicks each start their
//! effects together, every effect the nearest PowerPoint preset to Folio's
//! (`appear`, `fade`, `wipe`, `fly-in` and `zoom`; `color(..)`, `bold`,
//! `grow` and `pulse`) with its duration and direction, and a build list.
//! The XML follows the effects that the Office fixtures verified in
//! PowerPoint (`tests/office/generate.py`, SPEC §16.2): every effect on a
//! whole shape has a build group of its own, since PowerPoint keeps only
//! the first effect of a shared one, and the effects on a shape's
//! paragraphs share one for entrances and emphasis and one for exits,
//! built by paragraph, but for a paragraph's second entrance or exit,
//! which starts another.

use super::Color;
use crate::theme::Rgb;
use crate::xml::XmlWriter;

/// A side of the slide a `wipe` or `fly-in` comes from or goes to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Side {
    /// `from-left`, the side an effect takes where it names none, as PDF's
    /// transitions do (SPEC §11.1).
    #[default]
    Left,
    /// `from-right`.
    Right,
    /// `from-top`.
    Top,
    /// `from-bottom`.
    Bottom,
}

impl Side {
    /// The side an effect's argument names: `from-left`, `from-right`,
    /// `from-top` or `from-bottom`.
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "from-left" => Self::Left,
            "from-right" => Self::Right,
            "from-top" => Self::Top,
            "from-bottom" => Self::Bottom,
            _ => return None,
        })
    }

    /// PowerPoint's `presetSubtype` for an effect from this side.
    fn subtype(self) -> &'static str {
        match self {
            Self::Top => "1",
            Self::Right => "2",
            Self::Bottom => "4",
            Self::Left => "8",
        }
    }

    /// The filter of a wipe from this side, which PowerPoint names by
    /// the side, as the verified fixture writes Wipe From Left.
    fn wipe(self) -> &'static str {
        match self {
            Self::Left => "wipe(left)",
            Self::Right => "wipe(right)",
            Self::Top => "wipe(up)",
            Self::Bottom => "wipe(down)",
        }
    }

    /// Where a shape stands off the slide on this side, as PowerPoint's
    /// `ppt_x` and `ppt_y` formulas.
    fn off(self) -> (&'static str, &'static str) {
        match self {
            Self::Left => ("0-#ppt_w/2", "#ppt_y"),
            Self::Right => ("1+#ppt_w/2", "#ppt_y"),
            Self::Top => ("#ppt_x", "0-#ppt_h/2"),
            Self::Bottom => ("#ppt_x", "1+#ppt_h/2"),
        }
    }
}

/// One of the effects `entrance`, `exit` and `emphasis-effect` name (SPEC
/// §10.2), as a PowerPoint preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Preset {
    /// `appear`: Appear, or Disappear on exit.
    Appear,
    /// `fade`: Fade.
    Fade,
    /// `wipe(side)`: Wipe.
    Wipe(Side),
    /// `fly-in(side)`: Fly In, or Fly Out on exit.
    FlyIn(Side),
    /// `zoom`: Zoom, from or to the shape's centre, fading in or out.
    Zoom,
    /// `color(c)`: Change Font Colour, to this colour.
    FontColor(Color),
    /// `bold`: Bold Reveal, which leaves the text bold.
    Bold,
    /// `grow`: Grow/Shrink, to one and a half times the size.
    Grow,
    /// `pulse`: Pulse, which grows and fades a little and comes back.
    Pulse,
    /// Wheel with one spoke, which sweeps clockwise from the top: the ring
    /// of a dynamic element as it empties (SPEC §10.5). No Folio effect names it.
    Wheel,
    /// Line Color, to this colour: a dynamic element's ring as its state changes. No
    /// Folio effect names it.
    LineColor(Rgb),
}

impl Preset {
    /// The entrance or exit preset an effect's name and arguments give, or
    /// `None` for one that is no entrance or exit effect, or whose
    /// arguments it does not take: `wipe` and `fly-in` take a side, the
    /// others nothing.
    pub fn named(name: &str, args: &[&str]) -> Option<Self> {
        let side = || match args {
            [] => Some(Side::default()),
            [side] => Side::named(side),
            _ => None,
        };
        Some(match (name, args) {
            ("appear", []) => Self::Appear,
            ("fade", []) => Self::Fade,
            ("wipe", _) => Self::Wipe(side()?),
            ("fly-in", _) => Self::FlyIn(side()?),
            ("zoom", []) => Self::Zoom,
            _ => return None,
        })
    }

    /// PowerPoint's `presetID` and `presetSubtype`.
    fn preset(self) -> (&'static str, &'static str) {
        match self {
            Self::Appear => ("1", "0"),
            Self::Fade => ("10", "0"),
            Self::Wipe(side) => ("22", side.subtype()),
            Self::FlyIn(side) => ("2", side.subtype()),
            Self::Zoom => ("53", "16"),
            Self::FontColor(_) => ("3", "2"),
            Self::Bold => ("15", "0"),
            Self::Grow => ("6", "0"),
            Self::Pulse => ("26", "0"),
            Self::Wheel => ("21", "1"),
            Self::LineColor(_) => ("7", "2"),
        }
    }
}

/// Whether an effect brings its target into view, takes it out or
/// emphasises it in view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Class {
    /// `entrance`.
    Entrance,
    /// `exit`.
    Exit,
    /// `emphasis-effect`.
    Emphasis,
}

/// An effect, with how long it takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Effect {
    /// Entrance, exit or emphasis.
    pub class: Class,
    /// Which effect.
    pub preset: Preset,
    /// How long it takes, in milliseconds, at least 1. `appear` takes no
    /// time, and `bold` lasts, whatever this says.
    pub duration: u32,
}

impl Effect {
    /// How long an effect takes where neither it nor its element names a
    /// duration: PowerPoint's own default.
    pub const DURATION: u32 = 500;
}

/// What on a slide an effect plays on, by where the slide holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    /// The title placeholder, or the text box in its place.
    Title,
    /// The body placeholder, or the text box in its place.
    Body,
    /// The text of this index in [`super::DeckSlide::areas`].
    Area(usize),
    /// The picture of this index in [`super::DeckSlide::pictures`].
    Picture(usize),
    /// The shape of this index in [`super::DeckSlide::shapes`].
    Shape(usize),
    /// The shape of this index in [`super::DeckSlide::behind`]: a group,
    /// such as a backdrop, behind the placeholders that hold its text.
    Behind(usize),
}

/// An effect on a whole shape, or on one of its paragraphs.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Animated {
    /// The shape.
    pub target: Target,
    /// The paragraph, by its index in the shape's text, or `None` for the
    /// whole shape. A shape that is not text plays it on the whole shape.
    pub paragraph: Option<u32>,
    /// The effect.
    pub effect: Effect,
}

/// A slide's click build sequence: each click plays its effects together.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Animation {
    /// The clicks, in order.
    pub clicks: Vec<Vec<Animated>>,
}

impl Animation {
    /// Whether it plays nothing.
    pub fn is_empty(&self) -> bool {
        self.clicks.iter().all(Vec::is_empty)
    }
}

/// What kind of shape a target is written as, which decides whether its
/// paragraphs can play effects and its entry in the build list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Built {
    /// A `p:sp` with text: a placeholder or a text box.
    Text,
    /// A `p:pic`.
    Picture,
    /// A `p:graphicFrame`, such as a table: built as one object.
    Graphic,
}

impl Built {
    /// How a shape of a slide is written.
    pub(crate) fn of(shape: &super::Shape) -> Self {
        match shape {
            // With its bars, a group.
            super::Shape::Callout { bars, .. } if !bars.is_empty() => Self::Picture,
            super::Shape::Text { .. }
            | super::Shape::Math { .. }
            | super::Shape::Callout { .. } => Self::Text,
            // A group of DrawingML shapes is built as a picture: PowerPoint
            // plays effects on a whole group as on one, with a `bldP` as
            // `tests/office/pptx/group-effects.pptx` writes it (#1402).
            super::Shape::Picture { .. }
            | super::Shape::Drawing { .. }
            | super::Shape::Lone { .. }
            | super::Shape::Group { .. } => Self::Picture,
            super::Shape::Table { .. } => Self::Graphic,
        }
    }
}

/// What a slide plays beside its clicks' effects.
type Playing<'a> = (
    &'a [super::motion::Motion],
    &'a [super::flipbook::Flipbook],
    &'a [super::timeline::Timeline],
    &'a [super::interactive::Interactive],
    &'a [super::video::Video],
);

/// Writes a slide's `p:timing`, where `resolve` gives each target's shape
/// id and kind on the slide, with the motion paths of its continuous
/// animations (SPEC §10.3) beside its clicks' effects: a motion that starts
/// with the slide in a group of its own before the clicks, that PowerPoint
/// plays as the slide comes in, and one that starts with a click in that
/// click's group, playing with its effects, each as stages chained "after
/// previous" (`motion`). An
/// effect or motion on a target the slide does not hold is left out, and so
/// is a click left with none. What clicks on one shape play
/// (`interactive`) are sequences of their own after them.
pub(crate) fn write_timing(
    w: &mut XmlWriter,
    animation: &Animation,
    (motions, flipbooks, timelines, interactive, videos): Playing<'_>,
    resolve: &dyn Fn(Target) -> Option<(u32, Built)>,
) {
    use super::motion::Begin;
    // The motions that start with the click of each number, 0 for the
    // slide's start, with their shapes.
    let moving = |click: usize| -> Vec<Moving<'_>> {
        motions
            .iter()
            .filter(|m| matches!(m.begin, Begin::Click(n) if n as usize == click))
            .filter(|m| !m.segments.is_empty())
            .filter_map(|m| resolve(m.target).map(|(id, built)| (m, id, built)))
            .collect()
    };
    // And the flipbooks, with the shapes of their states: one whose
    // states are not all on the slide plays nothing.
    let flipping = |click: usize| -> Vec<Flipping<'_>> {
        flipbooks
            .iter()
            .filter(|f| matches!(f.begin, Begin::Click(n) if n as usize == click))
            .filter(|f| f.frames.len() > 1)
            .filter_map(|f| {
                let shapes = f
                    .frames
                    .iter()
                    .map(|t| resolve(*t))
                    .collect::<Option<Vec<_>>>()?;
                Some((f, shapes))
            })
            .collect()
    };
    // And the timelines, with the shape of each effect.
    let timing = |click: usize| -> Vec<Timing<'_>> {
        timelines
            .iter()
            .filter(|t| matches!(t.begin, Begin::Click(n) if n as usize == click))
            .map(|t| {
                t.effects
                    .iter()
                    .filter_map(|e| resolve(e.target).map(|(id, built)| (e, id, built)))
                    .collect::<Vec<_>>()
            })
            .filter(|effects| !effects.is_empty())
            .collect()
    };
    // And the videos' shapes.
    let playing = |click: usize| -> Vec<u32> {
        videos
            .iter()
            .filter(|v| matches!(v.begin, Some(Begin::Click(n)) if n as usize == click))
            .filter_map(|v| Some(resolve(v.target)?.0))
            .collect()
    };
    let starting = Click {
        effects: Vec::new(),
        motions: moving(0),
        flipbooks: flipping(0),
        timelines: timing(0),
        videos: playing(0),
    };
    let clicks: Vec<Click<'_>> = animation
        .clicks
        .iter()
        .enumerate()
        .map(|(k, click)| {
            let effects = click
                .iter()
                .filter_map(|a| resolve(a.target).map(|(id, built)| (a, id, built)))
                .collect::<Vec<_>>();
            Click {
                effects,
                motions: moving(k + 1),
                flipbooks: flipping(k + 1),
                timelines: timing(k + 1),
                videos: playing(k + 1),
            }
        })
        .filter(|click| !click.is_empty())
        .collect();
    let starts = !starting.is_empty();
    // The clicks on shapes of their own. A click keeps its place, so none of
    // them may be left without an effect.
    let clicked: Vec<(u32, Vec<Vec<Clicked<'_>>>)> = interactive
        .iter()
        .filter_map(|i| {
            let clicks: Vec<Vec<Clicked<'_>>> = i
                .clicks
                .iter()
                .map(|click| {
                    click
                        .iter()
                        .filter_map(|a| resolve(a.target).map(|(id, built)| (a, id, built)))
                        .collect()
                })
                .collect();
            let whole = !clicks.is_empty() && clicks.iter().all(|click| !click.is_empty());
            Some((resolve(i.trigger).filter(|_| whole)?.0, clicks))
        })
        .collect();
    let videos: Vec<u32> = videos
        .iter()
        .filter_map(|v| Some(resolve(v.target)?.0))
        .collect();
    if clicks.is_empty() && !starts && clicked.is_empty() && videos.is_empty() {
        return;
    }
    // Build groups, numbered per shape in the order they first play: one
    // per effect on a whole shape, and one per class for the effects on a
    // shape's paragraphs.
    let mut groups: Vec<Group> = Vec::new();
    let mut ids = Ids(0);
    w.start("p:timing", &[]);
    w.start("p:tnLst", &[]);
    w.start("p:par", &[]);
    let root = ids.next();
    w.start(
        "p:cTn",
        &[
            ("id", &root),
            ("dur", "indefinite"),
            ("restart", "never"),
            ("nodeType", "tmRoot"),
        ],
    );
    w.start("p:childTnLst", &[]);
    if starts || !clicks.is_empty() {
        write_main(w, &mut ids, &mut groups, &starting, &clicks);
    }
    for (trigger, clicks) in &clicked {
        write_interactive(w, &mut ids, &mut groups, *trigger, clicks);
    }
    for video in &videos {
        super::video::write_node(w, &mut ids, *video);
        super::video::write_toggle(w, &mut ids, *video);
    }
    w.end("p:childTnLst");
    w.end("p:cTn");
    w.end("p:par");
    w.end("p:tnLst");
    if groups.is_empty() {
        // Nothing but videos plays, which have none.
        w.end("p:timing");
        return;
    }
    w.start("p:bldLst", &[]);
    for (n, g) in groups.iter().enumerate() {
        let grp = groups[..n].iter().filter(|o| o.shape == g.shape).count();
        let (id, grp) = (g.shape.to_string(), grp.to_string());
        match (g.built, g.by_paragraph) {
            (Built::Graphic, _) => {
                w.start("p:bldGraphic", &[("spid", &id), ("grpId", &grp)]);
                w.empty("p:bldAsOne", &[]);
                w.end("p:bldGraphic");
            }
            (_, Some(_)) => w.empty("p:bldP", &[("spid", &id), ("grpId", &grp), ("build", "p")]),
            (_, None) => w.empty("p:bldP", &[("spid", &id), ("grpId", &grp), ("animBg", "1")]),
        }
    }
    w.end("p:bldLst");
    w.end("p:timing");
}

/// Writes the main sequence: what starts with the slide, then its clicks.
fn write_main(
    w: &mut XmlWriter,
    ids: &mut Ids,
    groups: &mut Vec<Group>,
    starting: &Click<'_>,
    clicks: &[Click<'_>],
) {
    w.start("p:seq", &[("concurrent", "1"), ("nextAc", "seek")]);
    let main = ids.next();
    w.start(
        "p:cTn",
        &[
            ("id", &main),
            ("dur", "indefinite"),
            ("nodeType", "mainSeq"),
        ],
    );
    w.start("p:childTnLst", &[]);
    // Motion that starts with the slide: a group that starts as the main
    // sequence begins, as the verified fixture writes it; flipbooks that
    // start with the slide join it.
    if !starting.is_empty() {
        w.start("p:par", &[]);
        let id = ids.next();
        w.start("p:cTn", &[("id", &id), ("fill", "hold")]);
        w.start("p:stCondLst", &[]);
        w.empty("p:cond", &[("delay", "indefinite")]);
        w.start("p:cond", &[("evt", "onBegin"), ("delay", "0")]);
        w.empty("p:tn", &[("val", &main)]);
        w.end("p:cond");
        w.end("p:stCondLst");
        w.start("p:childTnLst", &[]);
        // The first after the slide's start, the others with it.
        for (n, &(motion, shape, built)) in starting.motions.iter().enumerate() {
            let first = if n == 0 { "afterEffect" } else { "withEffect" };
            write_motion(w, ids, groups, (motion, shape, built), first);
        }
        for (n, flipping) in starting.flipbooks.iter().enumerate() {
            let first = if n == 0 && starting.motions.is_empty() {
                "afterEffect"
            } else {
                "withEffect"
            };
            write_flipbook(w, ids, groups, flipping, first);
        }
        for (n, timing) in starting.timelines.iter().enumerate() {
            let first = if n == 0 && starting.motions.is_empty() && starting.flipbooks.is_empty() {
                "afterEffect"
            } else {
                "withEffect"
            };
            write_timeline(w, ids, groups, timing, first);
        }
        for (n, video) in starting.videos.iter().enumerate() {
            let first = if n == 0 && starting.plays_only_videos() {
                "afterEffect"
            } else {
                "withEffect"
            };
            super::video::write_play(w, ids, *video, first);
        }
        w.end("p:childTnLst");
        w.end("p:cTn");
        w.end("p:par");
    }
    for click in clicks {
        let only_videos = click.plays_only_videos();
        let Click {
            effects: click,
            motions,
            flipbooks,
            timelines,
            videos,
        } = click;
        w.start("p:par", &[]);
        let id = ids.next();
        w.start("p:cTn", &[("id", &id), ("fill", "hold")]);
        start_at(w, "indefinite");
        w.start("p:childTnLst", &[]);
        if !click.is_empty() {
            write_effects(w, ids, groups, click);
        }
        // The click's motion, with its effects, or played by it alone.
        for (n, &(motion, shape, built)) in motions.iter().enumerate() {
            let first = if n == 0 && click.is_empty() {
                "clickEffect"
            } else {
                "withEffect"
            };
            write_motion(w, ids, groups, (motion, shape, built), first);
        }
        // The click's flipbooks, after them.
        for (n, flipping) in flipbooks.iter().enumerate() {
            let first = if n == 0 && click.is_empty() && motions.is_empty() {
                "clickEffect"
            } else {
                "withEffect"
            };
            write_flipbook(w, ids, groups, flipping, first);
        }
        // And its timelines.
        for (n, timing) in timelines.iter().enumerate() {
            let alone = click.is_empty() && motions.is_empty() && flipbooks.is_empty();
            let first = if n == 0 && alone {
                "clickEffect"
            } else {
                "withEffect"
            };
            write_timeline(w, ids, groups, timing, first);
        }
        // And its videos.
        for (n, video) in videos.iter().enumerate() {
            let first = if n == 0 && only_videos {
                "clickEffect"
            } else {
                "withEffect"
            };
            super::video::write_play(w, ids, *video, first);
        }
        w.end("p:childTnLst");
        w.end("p:cTn");
        w.end("p:par");
    }
    w.end("p:childTnLst");
    w.end("p:cTn");
    for (list, event) in [("p:prevCondLst", "onPrev"), ("p:nextCondLst", "onNext")] {
        w.start(list, &[]);
        w.start("p:cond", &[("evt", event), ("delay", "0")]);
        w.start("p:tgtEl", &[]);
        w.empty("p:sldTgt", &[]);
        w.end("p:tgtEl");
        w.end("p:cond");
        w.end(list);
    }
    w.end("p:seq");
}

/// Writes what clicks on the shape `trigger` play, one after another (see
/// `super::interactive`).
fn write_interactive(
    w: &mut XmlWriter,
    ids: &mut Ids,
    groups: &mut Vec<Group>,
    trigger: u32,
    clicks: &[Vec<Clicked<'_>>],
) {
    let shape = trigger.to_string();
    let on_click = |w: &mut XmlWriter, list: &str| {
        w.start(list, &[]);
        w.start("p:cond", &[("evt", "onClick"), ("delay", "0")]);
        w.start("p:tgtEl", &[]);
        w.empty("p:spTgt", &[("spid", &shape)]);
        w.end("p:tgtEl");
        w.end("p:cond");
        w.end(list);
    };
    w.start("p:seq", &[("concurrent", "1"), ("nextAc", "seek")]);
    let id = ids.next();
    w.start(
        "p:cTn",
        &[
            ("id", &id),
            // A click after the last does nothing.
            ("restart", "never"),
            ("fill", "hold"),
            ("evtFilter", "cancelBubble"),
            ("nodeType", "interactiveSeq"),
        ],
    );
    on_click(w, "p:stCondLst");
    w.start("p:endSync", &[("evt", "end"), ("delay", "0")]);
    w.empty("p:rtn", &[("val", "all")]);
    w.end("p:endSync");
    w.start("p:childTnLst", &[]);
    for (n, click) in clicks.iter().enumerate() {
        w.start("p:par", &[]);
        let id = ids.next();
        w.start("p:cTn", &[("id", &id), ("fill", "hold")]);
        // The first plays as its click starts the sequence.
        start_at(w, if n == 0 { "0" } else { "indefinite" });
        w.start("p:childTnLst", &[]);
        write_effects(w, ids, groups, click);
        w.end("p:childTnLst");
        w.end("p:cTn");
        w.end("p:par");
    }
    w.end("p:childTnLst");
    w.end("p:cTn");
    on_click(w, "p:nextCondLst");
    w.end("p:seq");
}

/// Writes the effects of a click, which play together.
fn write_effects(w: &mut XmlWriter, ids: &mut Ids, groups: &mut Vec<Group>, click: &[Clicked<'_>]) {
    w.start("p:par", &[]);
    let id = ids.next();
    w.start("p:cTn", &[("id", &id), ("fill", "hold")]);
    start_at(w, "0");
    w.start("p:childTnLst", &[]);
    for (n, &(animated, shape, built)) in click.iter().enumerate() {
        let effect = animated.effect;
        let (grp, paragraph) = group_of(groups, (shape, built), effect.class, animated.paragraph);
        let target = Element { shape, paragraph };
        let node = if n == 0 { "clickEffect" } else { "withEffect" };
        write_effect(w, ids, effect, target, grp, (node, 0));
    }
    w.end("p:childTnLst");
    w.end("p:cTn");
    w.end("p:par");
}

/// The number, among those of its shape, of the build group that an effect
/// joins or starts, and the paragraph it plays on, where the shape is text:
/// a whole shape's effect has a group of its own, and those on paragraphs one
/// per class.
fn group_of(
    groups: &mut Vec<Group>,
    (shape, built): (u32, Built),
    class: Class,
    paragraph: Option<u32>,
) -> (usize, Option<u32>) {
    let paragraph = paragraph.filter(|_| built == Built::Text);
    // Emphasis on a paragraph joins its shape's group of entrances, as the
    // verified fixture writes a colour change by paragraph.
    let emphasis = class == Class::Emphasis;
    let by_paragraph = paragraph.map(|_| match class {
        Class::Exit => Class::Exit,
        Class::Entrance | Class::Emphasis => Class::Entrance,
    });
    // A paragraph that already enters or leaves in a group starts another,
    // as a whole shape's second effect does; an emphasis joins the last
    // group its paragraph entered in, or the first.
    let fits =
        |g: &Group| by_paragraph.is_some() && g.shape == shape && g.by_paragraph == by_paragraph;
    let at = match (emphasis, paragraph) {
        (true, Some(p)) => groups
            .iter()
            .rposition(|g| fits(g) && g.paragraphs.contains(&p))
            .or_else(|| groups.iter().position(fits)),
        _ => groups
            .iter()
            .position(|g| fits(g) && !paragraph.is_some_and(|p| g.paragraphs.contains(&p))),
    };
    let at = at.unwrap_or_else(|| {
        groups.push(Group {
            shape,
            by_paragraph,
            built,
            paragraphs: Vec::new(),
        });
        groups.len() - 1
    });
    groups[at].paragraphs.extend(paragraph);
    let grp = groups[..at].iter().filter(|g| g.shape == shape).count();
    (grp, paragraph)
}

/// An effect of a click with its shape's id and build.
type Clicked<'a> = (&'a Animated, u32, Built);

/// A motion with its shape's id and build.
type Moving<'a> = (&'a super::motion::Motion, u32, Built);

/// A flipbook with the shape id and build of each of its states.
type Flipping<'a> = (&'a super::flipbook::Flipbook, Vec<(u32, Built)>);

/// A timeline's effects, each with the shape id and build of its target.
type Timing<'a> = Vec<(&'a super::timeline::Timed, u32, Built)>;

/// What one click plays.
struct Click<'a> {
    effects: Vec<Clicked<'a>>,
    motions: Vec<Moving<'a>>,
    flipbooks: Vec<Flipping<'a>>,
    timelines: Vec<Timing<'a>>,
    /// The shapes of the videos it starts.
    videos: Vec<u32>,
}

impl Click<'_> {
    /// Whether it plays nothing.
    fn is_empty(&self) -> bool {
        self.plays_only_videos() && self.videos.is_empty()
    }

    /// Whether it plays nothing but videos.
    fn plays_only_videos(&self) -> bool {
        self.effects.is_empty()
            && self.motions.is_empty()
            && self.flipbooks.is_empty()
            && self.timelines.is_empty()
    }
}

/// A timeline's effects (`super::timeline`), all in one stage that starts
/// with it, each waiting its own delay, as PowerPoint writes effects that
/// play "with previous" after a delay, each on a whole shape a build group of
/// its own. `first` is the node type of the first.
fn write_timeline(
    w: &mut XmlWriter,
    ids: &mut Ids,
    groups: &mut Vec<Group>,
    timing: &Timing<'_>,
    first: &str,
) {
    w.start("p:par", &[]);
    let stage = ids.next();
    w.start("p:cTn", &[("id", &stage), ("fill", "hold")]);
    start_at(w, "0");
    w.start("p:childTnLst", &[]);
    for (n, &(timed, shape, built)) in timing.iter().enumerate() {
        let class = timed.effect.class;
        let (grp, paragraph) = group_of(groups, (shape, built), class, timed.paragraph);
        let target = Element { shape, paragraph };
        let node = if n == 0 { first } else { "withEffect" };
        write_effect(w, ids, timed.effect, target, grp, (node, timed.at.into()));
    }
    w.end("p:childTnLst");
    w.end("p:cTn");
    w.end("p:par");
}

/// A flipbook's stages (`super::flipbook`): at each, a time after the
/// flipbook's start, a frame appears as the one before disappears, each
/// effect a build group of its own on its shape. `first` is the node type
/// of the first frame's entrance, the later frames' playing "after
/// previous".
fn write_flipbook(
    w: &mut XmlWriter,
    ids: &mut Ids,
    groups: &mut Vec<Group>,
    (flipbook, shapes): &Flipping<'_>,
    first: &str,
) {
    let shape_of = |target: Target| {
        flipbook
            .frames
            .iter()
            .position(|t| *t == target)
            .and_then(|i| shapes.get(i).copied())
    };
    let mut first_stage = true;
    for (at, coming, going) in flipbook.stages() {
        let (Some(coming), Some(going)) = (shape_of(coming), shape_of(going)) else {
            continue;
        };
        // The first stage written opens the flipbook.
        let opening = std::mem::take(&mut first_stage);
        w.start("p:par", &[]);
        let stage = ids.next();
        w.start("p:cTn", &[("id", &stage), ("fill", "hold")]);
        // The first stage starts with the flipbook and waits an interval in
        // its effects' own delay, as PowerPoint writes a delayed first
        // effect; each later one starts at its time after the flipbook's
        // start, the end of the one before (#1325).
        let (begin, delay) = if opening { (0, at) } else { (at, 0) };
        start_at(w, &begin.to_string());
        w.start("p:childTnLst", &[]);
        let node = if opening { first } else { "afterEffect" };
        let effects = [
            (coming, Class::Entrance, node),
            (going, Class::Exit, "withEffect"),
        ];
        for ((shape, built), class, node) in effects {
            let grp = groups.iter().filter(|g| g.shape == shape).count();
            groups.push(Group {
                shape,
                by_paragraph: None,
                built,
                paragraphs: Vec::new(),
            });
            let effect = Effect {
                class,
                preset: Preset::Appear,
                duration: 1,
            };
            let target = Element {
                shape,
                paragraph: None,
            };
            write_effect(w, ids, effect, target, grp, (node, delay));
        }
        w.end("p:childTnLst");
        w.end("p:cTn");
        w.end("p:par");
    }
}

/// A motion's stages (`super::motion::write_stages`), each segment a
/// build group of its own on the shape.
fn write_motion(
    w: &mut XmlWriter,
    ids: &mut Ids,
    groups: &mut Vec<Group>,
    (motion, shape, built): Moving<'_>,
    first: &str,
) {
    let mut next = || ids.next();
    let mut group = || {
        let grp = groups.iter().filter(|g| g.shape == shape).count();
        groups.push(Group {
            shape,
            by_paragraph: None,
            built,
            paragraphs: Vec::new(),
        });
        grp
    };
    super::motion::write_stages(w, motion, shape, first, &mut next, &mut group);
}

/// A build group of a shape: of one effect on the whole shape, or of the
/// effects of one class on its paragraphs.
struct Group {
    shape: u32,
    by_paragraph: Option<Class>,
    built: Built,
    /// The paragraphs whose effects it holds.
    paragraphs: Vec<u32>,
}

/// The ids of a slide's time nodes, from 1.
pub(super) struct Ids(u32);

impl Ids {
    pub(super) fn next(&mut self) -> String {
        self.0 += 1;
        self.0.to_string()
    }
}

/// What a behaviour plays on: a shape, or one of its paragraphs.
#[derive(Clone, Copy)]
struct Element {
    shape: u32,
    paragraph: Option<u32>,
}

impl Element {
    fn write(self, w: &mut XmlWriter) {
        w.start("p:tgtEl", &[]);
        let spid = self.shape.to_string();
        match self.paragraph {
            Some(p) => {
                let p = p.to_string();
                w.start("p:spTgt", &[("spid", &spid)]);
                w.start("p:txEl", &[]);
                w.empty("p:pRg", &[("st", &p), ("end", &p)]);
                w.end("p:txEl");
                w.end("p:spTgt");
            }
            None => w.empty("p:spTgt", &[("spid", &spid)]),
        }
        w.end("p:tgtEl");
    }
}

/// A time node's start condition: a delay in milliseconds, or
/// `indefinite`, which waits for a click.
pub(super) fn start_at(w: &mut XmlWriter, delay: &str) {
    w.start("p:stCondLst", &[]);
    w.empty("p:cond", &[("delay", delay)]);
    w.end("p:stCondLst");
}

/// One effect: its preset's time node, of node type `node` and starting
/// `delay` milliseconds after its stage, and the behaviours that play it.
fn write_effect(
    w: &mut XmlWriter,
    ids: &mut Ids,
    effect: Effect,
    target: Element,
    group: usize,
    (node, delay): (&str, u64),
) {
    let (preset, subtype) = effect.preset.preset();
    let class = match effect.class {
        Class::Entrance => "entr",
        Class::Exit => "exit",
        Class::Emphasis => "emph",
    };
    let grp = group.to_string();
    let id = ids.next();
    w.start("p:par", &[]);
    w.start(
        "p:cTn",
        &[
            ("id", &id),
            ("presetID", preset),
            ("presetClass", class),
            ("presetSubtype", subtype),
            ("fill", "hold"),
            ("grpId", &grp),
            ("nodeType", node),
        ],
    );
    start_at(w, &delay.to_string());
    w.start("p:childTnLst", &[]);
    let duration = effect.duration.max(1);
    let entrance = effect.class == Class::Entrance;
    if entrance {
        write_visibility(w, ids, target, "visible", 0);
    }
    match effect.preset {
        Preset::Appear => {}
        Preset::FontColor(color) => write_font_color(w, ids, target, color, duration),
        Preset::Bold => write_bold(w, ids, target),
        Preset::Grow => write_scale(w, ids, target, 150_000, duration, false),
        Preset::Pulse => {
            w.start("p:animEffect", &[("transition", "out"), ("filter", "fade")]);
            w.start("p:cBhvr", &[]);
            let id = ids.next();
            w.empty(
                "p:cTn",
                &[
                    ("id", &id),
                    ("dur", &duration.to_string()),
                    ("tmFilter", "0, 0; .2, .5; .8, .5; 1, 0"),
                ],
            );
            target.write(w);
            w.end("p:cBhvr");
            w.end("p:animEffect");
            write_scale(w, ids, target, 105_000, (duration / 2).max(1), true);
        }
        Preset::Fade => write_filter(w, ids, target, entrance, "fade", duration),
        Preset::Wheel => write_filter(w, ids, target, entrance, "wheel(1)", duration),
        Preset::LineColor(color) => write_line_color(w, ids, target, color, duration),
        Preset::Wipe(side) => write_filter(w, ids, target, entrance, side.wipe(), duration),
        Preset::FlyIn(side) => {
            let (x, y) = side.off();
            let pairs = [("ppt_x", x, "#ppt_x"), ("ppt_y", y, "#ppt_y")];
            for (attr, off, at) in pairs {
                let (from, to) = if entrance { (off, at) } else { (at, off) };
                write_anim(w, ids, target, attr, (from, to), duration, true);
            }
        }
        Preset::Zoom => {
            for (attr, full) in [("ppt_w", "#ppt_w"), ("ppt_h", "#ppt_h")] {
                let (from, to) = if entrance { ("0", full) } else { (full, "0") };
                write_anim(w, ids, target, attr, (from, to), duration, false);
            }
            write_filter(w, ids, target, entrance, "fade", duration);
        }
    }
    if effect.class == Class::Exit {
        // Hidden once the effect has played, or at once on Disappear.
        let at = match effect.preset {
            Preset::Appear => 0,
            _ => duration - 1,
        };
        write_visibility(w, ids, target, "hidden", at);
    }
    w.end("p:childTnLst");
    w.end("p:cTn");
    w.end("p:par");
}

/// Sets the target's visibility at a time in the effect.
fn write_visibility(w: &mut XmlWriter, ids: &mut Ids, target: Element, to: &str, at: u32) {
    w.start("p:set", &[]);
    w.start("p:cBhvr", &[]);
    let id = ids.next();
    w.start("p:cTn", &[("id", &id), ("dur", "1"), ("fill", "hold")]);
    start_at(w, &at.to_string());
    w.end("p:cTn");
    target.write(w);
    w.start("p:attrNameLst", &[]);
    w.text_element("p:attrName", &[], "style.visibility");
    w.end("p:attrNameLst");
    w.end("p:cBhvr");
    w.start("p:to", &[]);
    w.empty("p:strVal", &[("val", to)]);
    w.end("p:to");
    w.end("p:set");
}

/// Changes the colour of the target's text: Change Font Colour.
fn write_font_color(
    w: &mut XmlWriter,
    ids: &mut Ids,
    target: Element,
    color: Color,
    duration: u32,
) {
    w.start("p:animClr", &[("clrSpc", "rgb"), ("dir", "cw")]);
    w.start("p:cBhvr", &[("override", "childStyle")]);
    let id = ids.next();
    w.empty(
        "p:cTn",
        &[
            ("id", &id),
            ("dur", &duration.to_string()),
            ("fill", "hold"),
        ],
    );
    target.write(w);
    w.start("p:attrNameLst", &[]);
    w.text_element("p:attrName", &[], "style.color");
    w.end("p:attrNameLst");
    w.end("p:cBhvr");
    w.start("p:to", &[]);
    super::write_color(w, color);
    w.end("p:to");
    w.end("p:animClr");
}

/// Changes the colour of the target's line, turned on: Line Color.
fn write_line_color(w: &mut XmlWriter, ids: &mut Ids, target: Element, color: Rgb, duration: u32) {
    let duration = duration.to_string();
    let mut behaviour = |w: &mut XmlWriter, attribute: &str| {
        w.start("p:cBhvr", &[]);
        let id = ids.next();
        w.empty(
            "p:cTn",
            &[("id", &id), ("dur", &duration), ("fill", "hold")],
        );
        target.write(w);
        w.start("p:attrNameLst", &[]);
        w.text_element("p:attrName", &[], attribute);
        w.end("p:attrNameLst");
        w.end("p:cBhvr");
        w.start("p:to", &[]);
    };
    w.start("p:animClr", &[("clrSpc", "rgb"), ("dir", "cw")]);
    behaviour(w, "stroke.color");
    super::write_color(w, Color::Rgb(color));
    w.end("p:to");
    w.end("p:animClr");
    w.start("p:set", &[]);
    behaviour(w, "stroke.on");
    w.empty("p:strVal", &[("val", "true")]);
    w.end("p:to");
    w.end("p:set");
}

/// Makes the target's text bold for the rest of the slide: Bold Reveal.
fn write_bold(w: &mut XmlWriter, ids: &mut Ids, target: Element) {
    w.start("p:set", &[]);
    w.start("p:cBhvr", &[("override", "childStyle")]);
    let id = ids.next();
    w.empty("p:cTn", &[("id", &id), ("dur", "indefinite")]);
    target.write(w);
    w.start("p:attrNameLst", &[]);
    w.text_element("p:attrName", &[], "style.fontWeight");
    w.end("p:attrNameLst");
    w.end("p:cBhvr");
    w.start("p:to", &[]);
    w.empty("p:strVal", &[("val", "bold")]);
    w.end("p:to");
    w.end("p:set");
}

/// Scales the target by a factor in thousandths of a percent, held, or
/// back again where `back` (Pulse's half).
fn write_scale(
    w: &mut XmlWriter,
    ids: &mut Ids,
    target: Element,
    by: u32,
    duration: u32,
    back: bool,
) {
    w.start("p:animScale", &[]);
    w.start("p:cBhvr", &[]);
    let id = ids.next();
    let duration = duration.to_string();
    let mut attrs = vec![("id", id.as_str()), ("dur", duration.as_str())];
    if back {
        attrs.push(("autoRev", "1"));
    }
    attrs.push(("fill", "hold"));
    w.empty("p:cTn", &attrs);
    target.write(w);
    w.end("p:cBhvr");
    let by = by.to_string();
    w.empty("p:by", &[("x", &by), ("y", &by)]);
    w.end("p:animScale");
}

/// A transition filter that brings the target in or takes it out.
fn write_filter(
    w: &mut XmlWriter,
    ids: &mut Ids,
    target: Element,
    entrance: bool,
    filter: &str,
    duration: u32,
) {
    let transition = if entrance { "in" } else { "out" };
    w.start(
        "p:animEffect",
        &[("transition", transition), ("filter", filter)],
    );
    w.start("p:cBhvr", &[]);
    let id = ids.next();
    w.empty("p:cTn", &[("id", &id), ("dur", &duration.to_string())]);
    target.write(w);
    w.end("p:cBhvr");
    w.end("p:animEffect");
}

/// Animates one of the target's position or size attributes from one
/// value to another: a number, or one of PowerPoint's formulas. A move is
/// additive on the shape's place, as Fly In is.
fn write_anim(
    w: &mut XmlWriter,
    ids: &mut Ids,
    target: Element,
    attr: &str,
    (from, to): (&str, &str),
    duration: u32,
    additive: bool,
) {
    w.start("p:anim", &[("calcmode", "lin"), ("valueType", "num")]);
    let additive: &[(&str, &str)] = if additive {
        &[("additive", "base")]
    } else {
        &[]
    };
    w.start("p:cBhvr", additive);
    let id = ids.next();
    w.empty(
        "p:cTn",
        &[
            ("id", &id),
            ("dur", &duration.to_string()),
            ("fill", "hold"),
        ],
    );
    target.write(w);
    w.start("p:attrNameLst", &[]);
    w.text_element("p:attrName", &[], attr);
    w.end("p:attrNameLst");
    w.end("p:cBhvr");
    w.start("p:tavLst", &[]);
    for (tm, val) in [("0", from), ("100000", to)] {
        w.start("p:tav", &[("tm", tm)]);
        w.start("p:val", &[]);
        let kind = if val.parse::<f64>().is_ok() {
            "p:fltVal"
        } else {
            "p:strVal"
        };
        w.empty(kind, &[("val", val)]);
        w.end("p:val");
        w.end("p:tav");
    }
    w.end("p:tavLst");
    w.end("p:anim");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timing(animation: &Animation) -> String {
        timing_with(animation, &[])
    }

    fn timing_with(animation: &Animation, motions: &[super::super::motion::Motion]) -> String {
        let mut w = XmlWriter::new();
        let resolve = |target: Target| match target {
            Target::Title => Some((2, Built::Text)),
            Target::Body => Some((3, Built::Text)),
            Target::Picture(0) => Some((4, Built::Picture)),
            Target::Shape(0) => Some((5, Built::Graphic)),
            _ => None,
        };
        write_timing(&mut w, animation, (motions, &[], &[], &[], &[]), &resolve);
        let bytes = w.finish();
        let text = String::from_utf8(bytes).unwrap_or_default();
        text.split_once('\n')
            .map(|(_, rest)| rest.to_string())
            .unwrap_or_default()
    }

    fn effect(class: Class, preset: Preset) -> Effect {
        Effect {
            class,
            preset,
            duration: 400,
        }
    }

    fn on(target: Target, paragraph: Option<u32>, effect: Effect) -> Animated {
        Animated {
            target,
            paragraph,
            effect,
        }
    }

    #[test]
    fn names() {
        assert_eq!(Preset::named("fade", &[]), Some(Preset::Fade));
        assert_eq!(Preset::named("wipe", &[]), Some(Preset::Wipe(Side::Left)));
        assert_eq!(
            Preset::named("fly-in", &["from-bottom"]),
            Some(Preset::FlyIn(Side::Bottom))
        );
        assert_eq!(Preset::named("wipe", &["diagonal"]), None);
        assert_eq!(Preset::named("pulse", &[]), None);
        assert_eq!(Preset::named("zoom", &["from-top", "from-left"]), None);
        assert_eq!(Preset::named("wipe", &["from-top", "from-left"]), None);
        assert_eq!(Preset::named("fade", &["from-left"]), None);
    }

    #[test]
    fn nothing_to_play_writes_nothing() {
        assert_eq!(timing(&Animation::default()), "");
        // A target the slide does not hold.
        let animation = Animation {
            clicks: vec![vec![on(
                Target::Shape(9),
                None,
                effect(Class::Entrance, Preset::Fade),
            )]],
        };
        assert!(animation.clicks.len() == 1 && !animation.is_empty());
        assert_eq!(timing(&animation), "");
    }

    #[test]
    fn paragraphs_revealed_one_per_click() {
        let fade = effect(Class::Entrance, Preset::Fade);
        let animation = Animation {
            clicks: vec![
                vec![on(Target::Body, Some(1), fade)],
                vec![on(Target::Body, Some(2), fade)],
            ],
        };
        let xml = timing(&animation);
        assert_eq!(xml.matches("<p:cond delay=\"indefinite\"/>").count(), 2);
        assert_eq!(xml.matches("nodeType=\"clickEffect\"").count(), 2);
        assert!(xml.contains("<p:pRg st=\"1\" end=\"1\"/>"));
        assert!(xml.contains("<p:pRg st=\"2\" end=\"2\"/>"));
        assert!(xml.contains("<p:animEffect transition=\"in\" filter=\"fade\">"));
        assert!(xml.contains("<p:cTn id=\"7\" dur=\"400\"/>"));
        // One build group for the paragraphs of the body.
        assert!(xml.ends_with(
            "<p:bldLst><p:bldP spid=\"3\" grpId=\"0\" build=\"p\"/></p:bldLst></p:timing>"
        ));
        // Time node ids are unique, from 1.
        let ids: Vec<&str> = xml
            .split("<p:cTn id=\"")
            .skip(1)
            .filter_map(|s| s.split('"').next())
            .collect();
        let expected: Vec<String> = (1..=ids.len()).map(|n| n.to_string()).collect();
        assert_eq!(ids, expected);
    }

    #[test]
    fn effects_of_one_click_play_together() {
        let animation = Animation {
            clicks: vec![vec![
                on(
                    Target::Picture(0),
                    None,
                    effect(Class::Entrance, Preset::Zoom),
                ),
                on(Target::Title, None, effect(Class::Exit, Preset::Fade)),
            ]],
        };
        let xml = timing(&animation);
        assert_eq!(xml.matches("nodeType=\"clickEffect\"").count(), 1);
        assert_eq!(xml.matches("nodeType=\"withEffect\"").count(), 1);
        assert!(xml.contains("presetID=\"53\" presetClass=\"entr\" presetSubtype=\"16\""));
        assert!(xml.contains("presetID=\"10\" presetClass=\"exit\" presetSubtype=\"0\""));
        assert!(xml.contains("<p:attrName>ppt_w</p:attrName>"));
        // Zoom scales from nothing, a number, and fades in, not additive.
        assert!(xml.contains("<p:tav tm=\"0\"><p:val><p:fltVal val=\"0\"/>"));
        assert!(xml.contains("<p:animEffect transition=\"in\" filter=\"fade\">"));
        assert!(!xml.contains("additive"));
        // The exit hides its target once it has played.
        assert!(xml.contains(
            "<p:cond delay=\"399\"/></p:stCondLst></p:cTn><p:tgtEl><p:spTgt spid=\"2\"/></p:tgtEl><p:attrNameLst><p:attrName>style.visibility</p:attrName></p:attrNameLst></p:cBhvr><p:to><p:strVal val=\"hidden\"/>"
        ));
        // Each shape built whole has its build group.
        assert!(xml.ends_with(
            "<p:bldLst><p:bldP spid=\"4\" grpId=\"0\" animBg=\"1\"/><p:bldP spid=\"2\" grpId=\"0\" animBg=\"1\"/></p:bldLst></p:timing>"
        ));
    }

    #[test]
    fn entrance_and_exit_of_one_shape_are_two_groups() {
        let animation = Animation {
            clicks: vec![
                vec![on(
                    Target::Shape(0),
                    None,
                    effect(Class::Entrance, Preset::Appear),
                )],
                vec![on(
                    Target::Shape(0),
                    None,
                    effect(Class::Exit, Preset::Appear),
                )],
            ],
        };
        let xml = timing(&animation);
        assert!(xml.contains("presetID=\"1\" presetClass=\"entr\""));
        assert!(xml.contains("presetID=\"1\" presetClass=\"exit\""));
        assert!(xml.contains("grpId=\"1\" nodeType=\"clickEffect\""));
        assert!(xml.ends_with(
            "<p:bldLst><p:bldGraphic spid=\"5\" grpId=\"0\"><p:bldAsOne/></p:bldGraphic><p:bldGraphic spid=\"5\" grpId=\"1\"><p:bldAsOne/></p:bldGraphic></p:bldLst></p:timing>"
        ));
        // Disappear hides at once, and Appear writes no filter.
        assert!(!xml.contains("p:animEffect"));
    }

    #[test]
    fn sides() {
        let animation = Animation {
            clicks: vec![vec![
                on(
                    Target::Picture(0),
                    None,
                    effect(Class::Entrance, Preset::FlyIn(Side::Bottom)),
                ),
                on(
                    Target::Title,
                    None,
                    effect(Class::Entrance, Preset::Wipe(Side::Left)),
                ),
                on(
                    Target::Body,
                    None,
                    effect(Class::Exit, Preset::FlyIn(Side::Right)),
                ),
            ]],
        };
        let xml = timing(&animation);
        assert!(xml.contains("presetID=\"2\" presetClass=\"entr\" presetSubtype=\"4\""));
        assert!(xml.contains("<p:strVal val=\"1+#ppt_h/2\"/></p:val></p:tav><p:tav tm=\"100000\"><p:val><p:strVal val=\"#ppt_y\"/>"));
        assert!(xml.contains("presetID=\"22\" presetClass=\"entr\" presetSubtype=\"8\""));
        assert!(xml.contains("filter=\"wipe(left)\""));
        assert!(xml.contains("<p:cBhvr additive=\"base\">"));
        // Flying out to the right ends off the slide's right edge.
        assert!(xml.contains("presetID=\"2\" presetClass=\"exit\" presetSubtype=\"2\""));
        assert!(xml.contains("<p:strVal val=\"#ppt_x\"/></p:val></p:tav><p:tav tm=\"100000\"><p:val><p:strVal val=\"1+#ppt_w/2\"/>"));
    }

    #[test]
    fn every_effect_on_a_whole_shape_has_its_own_group() {
        // In, out and in again: PowerPoint would drop all but the first
        // effect of a shared group.
        let fade_in = effect(Class::Entrance, Preset::Fade);
        let fade_out = effect(Class::Exit, Preset::Fade);
        let animation = Animation {
            clicks: vec![
                vec![on(Target::Picture(0), None, fade_in)],
                vec![on(Target::Picture(0), None, fade_out)],
                vec![on(Target::Picture(0), None, fade_in)],
            ],
        };
        let xml = timing(&animation);
        for grp in 0..3 {
            assert!(xml.contains(&format!(
                "<p:bldP spid=\"4\" grpId=\"{grp}\" animBg=\"1\"/>"
            )));
        }
    }

    #[test]
    fn paragraphs_share_a_group_per_class() {
        let fade_in = effect(Class::Entrance, Preset::Fade);
        let fade_out = effect(Class::Exit, Preset::Fade);
        let animation = Animation {
            clicks: vec![
                vec![on(Target::Body, Some(0), fade_in)],
                vec![on(Target::Body, Some(1), fade_in)],
                vec![on(Target::Body, Some(0), fade_out)],
                vec![on(Target::Body, None, fade_out)],
            ],
        };
        let xml = timing(&animation);
        assert!(xml.ends_with(
            "<p:bldLst><p:bldP spid=\"3\" grpId=\"0\" build=\"p\"/><p:bldP spid=\"3\" grpId=\"1\" build=\"p\"/><p:bldP spid=\"3\" grpId=\"2\" animBg=\"1\"/></p:bldLst></p:timing>"
        ));
    }

    #[test]
    fn a_paragraph_of_a_shape_that_is_not_text_is_the_shape() {
        let animation = Animation {
            clicks: vec![vec![on(
                Target::Picture(0),
                Some(2),
                effect(Class::Entrance, Preset::Appear),
            )]],
        };
        let xml = timing(&animation);
        assert!(!xml.contains("p:txEl"));
        assert!(xml.contains("animBg=\"1\""));
    }

    #[test]
    fn a_paragraph_back_again_starts_another_group() {
        let fade_in = effect(Class::Entrance, Preset::Fade);
        let fade_out = effect(Class::Exit, Preset::Fade);
        let animation = Animation {
            clicks: vec![
                vec![on(Target::Body, Some(0), fade_in)],
                vec![on(Target::Body, Some(1), fade_in)],
                vec![on(Target::Body, Some(0), fade_out)],
                vec![on(Target::Body, Some(0), fade_in)],
            ],
        };
        let xml = timing(&animation);
        assert!(xml.ends_with(
            "<p:bldLst><p:bldP spid=\"3\" grpId=\"0\" build=\"p\"/><p:bldP spid=\"3\" grpId=\"1\" build=\"p\"/><p:bldP spid=\"3\" grpId=\"2\" build=\"p\"/></p:bldLst></p:timing>"
        ));
        assert!(xml.contains("grpId=\"2\" nodeType=\"clickEffect\""));
    }

    #[test]
    fn a_flipbook_shows_each_frame_as_the_one_before_leaves() {
        use super::super::flipbook::Flipbook;
        use super::super::motion::Begin;
        let mut w = XmlWriter::new();
        let resolve = |target: Target| match target {
            Target::Title => Some((2, Built::Text)),
            Target::Shape(n) if n < 3 => Some((10 + n as u32, Built::Picture)),
            _ => None,
        };
        let flipbook = |begin| Flipbook {
            frames: (0..3).map(Target::Shape).collect(),
            begin,
            interval: 400,
        };
        let fade = effect(Class::Entrance, Preset::Fade);
        let animation = Animation {
            clicks: vec![vec![on(Target::Title, None, fade)]],
        };
        write_timing(
            &mut w,
            &animation,
            (&[], &[flipbook(Begin::Click(1))], &[], &[], &[]),
            &resolve,
        );
        let xml = String::from_utf8(w.finish()).unwrap();
        // On the click, with the title's entrance: the state at `from`
        // stays 400 ms, then frame 1 appears as it disappears, each with
        // that delay of its own, then frame 2, 400 ms later, after
        // previous, as frame 1 disappears (#1325).
        assert_eq!(xml.matches("<p:cond delay=\"indefinite\"/>").count(), 1);
        assert_eq!(xml.matches("nodeType=\"clickEffect\"").count(), 1);
        assert_eq!(xml.matches("nodeType=\"afterEffect\"").count(), 1);
        assert!(
            xml.contains("nodeType=\"withEffect\"><p:stCondLst><p:cond delay=\"400\"/>"),
            "{xml}"
        );
        assert_eq!(xml.matches("<p:cond delay=\"400\"/>").count(), 2, "{xml}");
        assert!(xml.contains("<p:cond delay=\"800\"/>"), "{xml}");
        let entrances: Vec<&str> = xml
            .split("presetClass=\"entr\"")
            .skip(1)
            .map(|s| &s[s.find("spid=\"").unwrap() + 6..][..2])
            .collect();
        assert_eq!(entrances, ["2\"", "11", "12"]);
        let exits: Vec<&str> = xml
            .split("presetClass=\"exit\"")
            .skip(1)
            .map(|s| &s[s.find("spid=\"").unwrap() + 6..][..2])
            .collect();
        assert_eq!(exits, ["10", "11"]);
        // Each effect is a build group of its own.
        assert!(
            xml.contains("<p:bldP spid=\"11\" grpId=\"1\" animBg=\"1\"/>"),
            "{xml}"
        );
        // With the slide, it starts as the main sequence does.
        let mut w = XmlWriter::new();
        let none = Animation::default();
        write_timing(
            &mut w,
            &none,
            (&[], &[flipbook(Begin::Click(0))], &[], &[], &[]),
            &resolve,
        );
        let xml = String::from_utf8(w.finish()).unwrap();
        assert!(xml.contains("evt=\"onBegin\""), "{xml}");
        assert_eq!(xml.matches("nodeType=\"afterEffect\"").count(), 2);
        // One whose states are not all on the slide plays nothing.
        let mut w = XmlWriter::new();
        let mut far = flipbook(Begin::Click(0));
        far.frames.push(Target::Shape(7));
        write_timing(&mut w, &none, (&[], &[far], &[], &[], &[]), &resolve);
        assert!(!String::from_utf8(w.finish()).unwrap().contains("p:timing"));
    }

    #[test]
    fn a_timeline_waits_out_each_effect_from_its_start() {
        use super::super::motion::Begin;
        use super::super::timeline::{Timed, Timeline};
        let resolve = |target: Target| match target {
            Target::Shape(n) if n < 2 => Some((10 + n as u32, Built::Picture)),
            _ => None,
        };
        let timed = |at, shape, class, preset, duration| Timed {
            at,
            paragraph: None,
            target: Target::Shape(shape),
            effect: Effect {
                class,
                preset,
                duration,
            },
        };
        let blue = Preset::LineColor(Rgb(0x12, 0x34, 0x56));
        let timeline = |begin| Timeline {
            begin,
            effects: vec![
                timed(0, 0, Class::Exit, Preset::Wheel, 6000),
                timed(5000, 0, Class::Emphasis, blue, 1),
                timed(6000, 1, Class::Entrance, Preset::Appear, 1),
                // Not on the slide: it plays nothing.
                timed(6000, 9, Class::Entrance, Preset::Appear, 1),
            ],
        };
        let xml = |timeline: Timeline| {
            let mut w = XmlWriter::new();
            write_timing(
                &mut w,
                &Animation {
                    clicks: vec![vec![]],
                },
                (&[], &[], &[timeline], &[], &[]),
                &resolve,
            );
            String::from_utf8(w.finish()).unwrap()
        };
        // With the slide: one stage of three effects, their delays from its
        // start and not one from another.
        let start = xml(timeline(Begin::Click(0)));
        assert!(start.contains("evt=\"onBegin\""), "{start}");
        assert_eq!(start.matches("nodeType=\"afterEffect\"").count(), 1);
        assert_eq!(start.matches("nodeType=\"withEffect\"").count(), 2);
        for delay in ["0", "5000", "6000"] {
            assert!(
                start.contains(&format!(
                    "Effect\"><p:stCondLst><p:cond delay=\"{delay}\"/>"
                )),
                "{delay}: {start}"
            );
        }
        assert!(
            start.contains("<p:animEffect transition=\"out\" filter=\"wheel(1)\">"),
            "{start}"
        );
        assert!(start.contains("presetID=\"21\" presetClass=\"exit\" presetSubtype=\"1\""));
        assert!(start.contains("<p:attrName>stroke.color</p:attrName>"));
        assert!(start.contains("<a:srgbClr val=\"123456\"/>"));
        // Two effects of one shape are build groups of their own.
        assert!(start.contains("<p:bldP spid=\"10\" grpId=\"1\" animBg=\"1\"/>"));
        // On a click of its own.
        let click = xml(timeline(Begin::Click(1)));
        assert!(!click.contains("onBegin"));
        assert_eq!(
            click.matches("nodeType=\"clickEffect\"").count(),
            1,
            "{click}"
        );
    }

    #[test]
    fn a_video_plays_on_its_click_and_on_a_click_on_it() {
        use super::super::motion::Begin;
        use super::super::video::Video;
        let resolve = |target: Target| (target == Target::Shape(0)).then_some((7, Built::Picture));
        let xml = |begin, clicks| {
            let video = Video {
                target: Target::Shape(0),
                address: String::new(),
                begin,
            };
            let mut w = XmlWriter::new();
            let playing: Playing<'_> = (&[], &[], &[], &[], &[video]);
            write_timing(&mut w, &Animation { clicks }, playing, &resolve);
            String::from_utf8(w.finish()).unwrap()
        };
        let own = xml(None, vec![]);
        assert!(own.contains("<p:video>") && own.contains("togglePause"));
        assert!(!own.contains("mainSeq") && !own.contains("p:bldLst"));
        let first = xml(Some(Begin::Click(0)), vec![]);
        assert!(first.contains("evt=\"onBegin\"") && first.contains("playFrom(0.0)"));
        // A click that plays nothing else is one all the same.
        let click = xml(Some(Begin::Click(1)), vec![vec![]]);
        let play = "presetID=\"1\" presetClass=\"mediacall\" presetSubtype=\"0\" \
                    fill=\"hold\" nodeType=\"clickEffect\"";
        assert!(click.contains(play), "{click}");
    }

    #[test]
    fn clicks_on_a_shape_play_a_sequence_of_their_own() {
        use super::super::interactive::Interactive;
        let resolve = |target: Target| match target {
            Target::Shape(n) if n < 3 => Some((10 + n as u32, Built::Picture)),
            _ => None,
        };
        let swap = |from, to| {
            [(from, Class::Exit), (to, Class::Entrance)]
                .map(|(n, class)| on(Target::Shape(n), None, effect(class, Preset::Appear)))
                .to_vec()
        };
        let xml = |clicks| {
            let mut w = XmlWriter::new();
            let interactive = Interactive {
                trigger: Target::Shape(2),
                clicks,
            };
            let animation = Animation::default();
            write_timing(
                &mut w,
                &animation,
                (&[], &[], &[], &[interactive], &[]),
                &resolve,
            );
            String::from_utf8(w.finish()).unwrap()
        };
        let two = xml(vec![swap(0, 1), swap(1, 0)]);
        assert!(!two.contains("mainSeq"), "{two}");
        assert!(two.contains("restart=\"never\" fill=\"hold\" evtFilter=\"cancelBubble\""));
        // It starts, and goes on, by a click on the trigger.
        assert_eq!(two.matches("evt=\"onClick\"").count(), 2, "{two}");
        assert_eq!(two.matches("<p:spTgt spid=\"12\"/>").count(), 2);
        // The first click's effects play as the sequence starts.
        assert_eq!(two.matches("<p:cond delay=\"indefinite\"/>").count(), 1);
        assert_eq!(two.matches("nodeType=\"clickEffect\"").count(), 2);
        assert_eq!(two.matches("nodeType=\"withEffect\"").count(), 2);
        // A click that plays nothing would let the next come too soon.
        for clicks in [vec![], vec![swap(0, 1), vec![]], vec![swap(7, 8)]] {
            assert!(!xml(clicks).contains("p:timing"));
        }
    }

    #[test]
    fn motions_play_with_the_slide_or_a_click() {
        use super::super::motion::{Begin, Motion, Segment};
        let segment = |from: i64, to: i64| Segment {
            points: [[from, 0], [from, 1], [to, 1], [to, 0]],
            duration: 250,
        };
        let motion = |begin| Motion {
            target: Target::Picture(0),
            begin,
            segments: vec![segment(0, 10), segment(10, 20)],
        };
        // Alone, with the slide: a group that starts as the main
        // sequence does, its segments after one another.
        let xml = timing_with(&Animation::default(), &[motion(Begin::Click(0))]);
        assert!(xml.contains(
            "<p:cond delay=\"indefinite\"/><p:cond evt=\"onBegin\" delay=\"0\"><p:tn val=\"2\"/></p:cond>"
        ));
        assert_eq!(xml.matches("nodeType=\"afterEffect\"").count(), 2);
        assert!(xml.contains("<p:cond delay=\"250\"/>"));
        // Two that start with the slide play together.
        let two = timing_with(
            &Animation::default(),
            &[motion(Begin::Click(0)), motion(Begin::Click(0))],
        );
        assert_eq!(two.matches("nodeType=\"afterEffect\"").count(), 3);
        assert_eq!(two.matches("nodeType=\"withEffect\"").count(), 1);
        assert!(xml.ends_with(
            "<p:bldLst><p:bldP spid=\"4\" grpId=\"0\" animBg=\"1\"/><p:bldP spid=\"4\" grpId=\"1\" animBg=\"1\"/></p:bldLst></p:timing>"
        ));
        // With a click's effects: after them in its group, starting with
        // them; a click with nothing else plays it alone.
        let fade = effect(Class::Entrance, Preset::Fade);
        let animation = Animation {
            clicks: vec![vec![on(Target::Title, None, fade)], vec![]],
        };
        let xml = timing_with(
            &animation,
            &[motion(Begin::Click(1)), motion(Begin::Click(2))],
        );
        assert!(!xml.contains("onBegin"));
        assert_eq!(xml.matches("<p:cond delay=\"indefinite\"/>").count(), 2);
        assert_eq!(xml.matches("nodeType=\"clickEffect\"").count(), 2);
        assert_eq!(xml.matches("nodeType=\"withEffect\"").count(), 1);
        assert_eq!(xml.matches("presetClass=\"path\"").count(), 4);
        // A motion on a shape the slide does not hold plays nothing.
        let lost = Motion {
            target: Target::Shape(9),
            ..motion(Begin::Click(0))
        };
        assert_eq!(timing_with(&Animation::default(), &[lost]), "");
        // Time node ids stay unique.
        let ids: Vec<&str> = xml
            .split("<p:cTn id=\"")
            .skip(1)
            .filter_map(|s| s.split('"').next())
            .collect();
        let expected: Vec<String> = (1..=ids.len()).map(|n| n.to_string()).collect();
        assert_eq!(ids, expected);
    }

    #[test]
    fn emphasis_follows_the_fixtures() {
        use crate::theme::Rgb;
        let red = Preset::FontColor(Color::Rgb(Rgb(0xDC, 0x26, 0x26)));
        let animation = Animation {
            clicks: vec![
                vec![on(Target::Body, Some(1), effect(Class::Emphasis, red))],
                vec![on(
                    Target::Body,
                    Some(2),
                    effect(Class::Emphasis, Preset::Bold),
                )],
                vec![on(
                    Target::Picture(0),
                    None,
                    effect(Class::Emphasis, Preset::Grow),
                )],
                vec![on(
                    Target::Picture(0),
                    None,
                    effect(Class::Emphasis, Preset::Pulse),
                )],
            ],
        };
        let xml = timing(&animation);
        assert!(xml.contains("presetID=\"3\" presetClass=\"emph\" presetSubtype=\"2\""));
        assert!(xml.contains("<p:animClr clrSpc=\"rgb\" dir=\"cw\"><p:cBhvr override=\"childStyle\"><p:cTn id=\"6\" dur=\"400\" fill=\"hold\"/>"));
        assert!(xml.contains("<p:to><a:srgbClr val=\"DC2626\"/></p:to></p:animClr>"));
        assert!(xml.contains("presetID=\"15\" presetClass=\"emph\" presetSubtype=\"0\""));
        assert!(xml.contains("<p:cTn id=\"10\" dur=\"indefinite\"/>"));
        assert!(xml.contains("<p:to><p:strVal val=\"bold\"/></p:to></p:set>"));
        assert!(xml.contains("presetID=\"6\" presetClass=\"emph\""));
        assert!(xml.contains("<p:by x=\"150000\" y=\"150000\"/>"));
        assert!(xml.contains("presetID=\"26\" presetClass=\"emph\""));
        assert!(xml.contains("tmFilter=\"0, 0; .2, .5; .8, .5; 1, 0\""));
        assert!(xml.contains("dur=\"200\" autoRev=\"1\" fill=\"hold\""));
        assert!(xml.contains("<p:by x=\"105000\" y=\"105000\"/>"));
        // Nothing is shown or hidden.
        assert!(!xml.contains("style.visibility"));
        // The body's paragraphs share a group; each effect on the whole
        // picture has its own.
        assert!(xml.ends_with(
            "<p:bldLst><p:bldP spid=\"3\" grpId=\"0\" build=\"p\"/><p:bldP spid=\"4\" grpId=\"0\" animBg=\"1\"/><p:bldP spid=\"4\" grpId=\"1\" animBg=\"1\"/></p:bldLst></p:timing>"
        ));
    }

    #[test]
    fn emphasis_joins_the_group_its_paragraph_entered_in() {
        // As the verified fixture builds a paragraph's colour change.
        let fade = effect(Class::Entrance, Preset::Fade);
        let animation = Animation {
            clicks: vec![
                vec![on(Target::Body, Some(0), fade)],
                vec![on(
                    Target::Body,
                    Some(0),
                    effect(Class::Emphasis, Preset::Bold),
                )],
            ],
        };
        let xml = timing(&animation);
        assert_eq!(
            xml.matches("grpId=\"0\" nodeType=\"clickEffect\"").count(),
            2
        );
        assert!(xml.ends_with(
            "<p:bldLst><p:bldP spid=\"3\" grpId=\"0\" build=\"p\"/></p:bldLst></p:timing>"
        ));
    }
}
