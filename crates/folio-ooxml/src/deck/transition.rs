//! Slide transitions (SPEC §10.2, §11.3, #1294): what PowerPoint plays as
//! it moves onto a slide, written as the slide's `p:transition`.
//!
//! Each of Folio's five effects is the nearest of PowerPoint's own
//! transitions, as PDF's page transitions map them (SPEC §11.1): `appear`
//! as Cut, `fade` as Fade, `wipe` as Wipe and `fly-in` as Cover, each
//! coming from the side its argument names, and `zoom` as Zoom. The
//! duration is PowerPoint 2010's exact `p14:dur`, in `mc:AlternateContent`
//! as PowerPoint writes it, with the nearest of the three speeds of the
//! original schema (`spd`) for applications that read no `p14`; a
//! duration that is one of those speeds needs no `p14`, and a transition
//! without a duration takes PowerPoint's default speed.

use super::effects::{Preset, Side};
use crate::xml::XmlWriter;

/// The namespace of PowerPoint 2010's extensions (`p14:`).
const P14: &str = "http://schemas.microsoft.com/office/powerpoint/2010/main";

/// The markup-compatibility namespace (`mc:`).
const COMPATIBILITY: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

/// A slide's transition: an effect and how long it takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Transition {
    /// Which effect, as the entrance of that name: `wipe` and `fly-in`
    /// with the side the new slide comes from.
    pub preset: Preset,
    /// How long it takes, in milliseconds, at least 1, or `None` for
    /// PowerPoint's default speed. `appear` takes no time, whatever this
    /// says.
    pub duration: Option<u32>,
}

/// The speeds of the original schema, with the milliseconds PowerPoint
/// plays each in.
const SPEEDS: [(&str, u32); 3] = [("fast", 500), ("med", 750), ("slow", 1000)];

/// The speed nearest a duration, the faster of two as near.
fn speed(duration: u32) -> (&'static str, u32) {
    SPEEDS
        .iter()
        .copied()
        .min_by_key(|&(_, ms)| ms.abs_diff(duration))
        .unwrap_or(SPEEDS[0])
}

/// The direction PowerPoint's Wipe and Cover move in, from a side: a new
/// slide that comes from the left moves right (`r`), as PowerPoint's own
/// default, From Right, is `l`.
fn direction(side: Side) -> &'static str {
    match side {
        Side::Left => "r",
        Side::Right => "l",
        Side::Top => "d",
        Side::Bottom => "u",
    }
}

/// Writes a slide's `p:transition`, which the schema puts after its
/// `p:clrMapOvr` and before its `p:timing`: its transition, if it has one,
/// and `advance`, the milliseconds after which PowerPoint moves on to the
/// next slide by itself (`advTm`), if it does; nothing with neither.
pub(crate) fn write(w: &mut XmlWriter, transition: Option<&Transition>, advance: Option<u32>) {
    let advance = advance.map(|ms| ms.to_string());
    let advance = advance.as_deref();
    let Some(transition) = transition else {
        if advance.is_some() {
            write_one(w, None, (None, None), advance);
        }
        return;
    };
    let preset = Some(transition.preset);
    let duration = match transition.preset {
        Preset::Appear => None,
        _ => transition.duration.map(|d| d.max(1)),
    };
    let Some(duration) = duration else {
        write_one(w, preset, (None, None), advance);
        return;
    };
    let (spd, exact) = speed(duration);
    if exact == duration {
        write_one(w, preset, (Some(spd), None), advance);
        return;
    }
    let dur = duration.to_string();
    w.start("mc:AlternateContent", &[("xmlns:mc", COMPATIBILITY)]);
    w.start("mc:Choice", &[("xmlns:p14", P14), ("Requires", "p14")]);
    write_one(w, preset, (Some(spd), Some(&dur)), advance);
    w.end("mc:Choice");
    w.start("mc:Fallback", &[]);
    write_one(w, preset, (Some(spd), None), advance);
    w.end("mc:Fallback");
    w.end("mc:AlternateContent");
}

/// Writes one `p:transition`: its effect, none for a slide that only moves
/// on by itself, with its speed (none for PowerPoint's default, `fast`),
/// its exact duration in `p14:dur` where given and `advTm` where given.
fn write_one(
    w: &mut XmlWriter,
    preset: Option<Preset>,
    (spd, dur): (Option<&str>, Option<&str>),
    advance: Option<&str>,
) {
    let mut attrs = Vec::new();
    if let Some(spd) = spd.filter(|s| *s != "fast") {
        attrs.push(("spd", spd));
    }
    if let Some(advance) = advance {
        attrs.push(("advTm", advance));
    }
    if let Some(dur) = dur {
        attrs.push(("p14:dur", dur));
    }
    let Some(preset) = preset else {
        w.empty("p:transition", &attrs);
        return;
    };
    w.start("p:transition", &attrs);
    match preset {
        Preset::Appear => w.empty("p:cut", &[]),
        Preset::Fade => w.empty("p:fade", &[]),
        Preset::Wipe(side) => w.empty("p:wipe", &[("dir", direction(side))]),
        Preset::FlyIn(side) => w.empty("p:cover", &[("dir", direction(side))]),
        Preset::Zoom => w.empty("p:zoom", &[]),
        // Emphasis effects name no transition (`Preset::named` gives
        // none of them): a cut, as for `appear`.
        Preset::FontColor(_)
        | Preset::Bold
        | Preset::Grow
        | Preset::Pulse
        | Preset::Wheel
        | Preset::LineColor(_) => w.empty("p:cut", &[]),
    }
    w.end("p:transition");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn xml(preset: Preset, duration: Option<u32>) -> String {
        let mut w = XmlWriter::new();
        write(&mut w, Some(&Transition { preset, duration }), None);
        // Without the XML declaration the writer starts with.
        let text = String::from_utf8(w.finish()).unwrap();
        text.split_once('\n')
            .map(|(_, rest)| rest.to_owned())
            .unwrap()
    }

    #[test]
    fn each_effect_is_its_nearest_powerpoint_transition() {
        assert_eq!(
            xml(Preset::Appear, Some(300)),
            "<p:transition><p:cut/></p:transition>"
        );
        assert_eq!(
            xml(Preset::Fade, None),
            "<p:transition><p:fade/></p:transition>"
        );
        assert_eq!(
            xml(Preset::Wipe(Side::Left), None),
            "<p:transition><p:wipe dir=\"r\"/></p:transition>"
        );
        assert_eq!(
            xml(Preset::FlyIn(Side::Top), None),
            "<p:transition><p:cover dir=\"d\"/></p:transition>"
        );
        assert_eq!(
            xml(Preset::Zoom, None),
            "<p:transition><p:zoom/></p:transition>"
        );
    }

    #[test]
    fn a_duration_of_a_speed_is_that_speed() {
        assert_eq!(
            xml(Preset::Fade, Some(1000)),
            "<p:transition spd=\"slow\"><p:fade/></p:transition>"
        );
        assert_eq!(
            xml(Preset::Fade, Some(500)),
            "<p:transition><p:fade/></p:transition>"
        );
    }

    #[test]
    fn another_duration_is_exact_in_p14_with_the_nearest_speed_as_fallback() {
        assert_eq!(
            xml(Preset::Fade, Some(300)),
            concat!(
                "<mc:AlternateContent xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\">",
                "<mc:Choice xmlns:p14=\"http://schemas.microsoft.com/office/powerpoint/2010/main\" Requires=\"p14\">",
                "<p:transition p14:dur=\"300\"><p:fade/></p:transition></mc:Choice>",
                "<mc:Fallback><p:transition><p:fade/></p:transition></mc:Fallback></mc:AlternateContent>"
            )
        );
        assert!(
            xml(Preset::Zoom, Some(2000)).contains("<p:transition spd=\"slow\" p14:dur=\"2000\">")
        );
        assert!(
            xml(Preset::Zoom, Some(800)).contains("<p:transition spd=\"med\" p14:dur=\"800\">")
        );
    }

    #[test]
    fn a_slide_that_moves_on_by_itself_has_an_advance_time() {
        let mut w = XmlWriter::new();
        write(&mut w, None, Some(667));
        let text = String::from_utf8(w.finish()).unwrap();
        assert!(text.ends_with("<p:transition advTm=\"667\"/>"), "{text}");
        let mut w = XmlWriter::new();
        let fade = Transition {
            preset: Preset::Fade,
            duration: Some(300),
        };
        write(&mut w, Some(&fade), Some(500));
        let text = String::from_utf8(w.finish()).unwrap();
        assert!(
            text.contains("<p:transition advTm=\"500\" p14:dur=\"300\">"),
            "{text}"
        );
        assert!(
            text.contains("<p:transition advTm=\"500\"><p:fade/>"),
            "{text}"
        );
        let mut w = XmlWriter::new();
        write(&mut w, None, None);
        assert!(
            !String::from_utf8(w.finish())
                .unwrap()
                .contains("p:transition")
        );
    }

    #[test]
    fn a_speed_between_two_is_the_faster() {
        assert_eq!(speed(625), ("fast", 500));
        assert_eq!(speed(626), ("med", 750));
    }
}
