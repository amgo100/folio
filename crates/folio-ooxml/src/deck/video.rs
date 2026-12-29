//! Online videos (SPEC §11.3, D-2249-2), as PowerPoint's *Insert, Online
//! Videos* writes them: a picture that names the address of the site's
//! player, which PowerPoint shows in the picture's place when it is clicked
//! or its slide's build sequence starts it.
//!
//! In the slide's `p:timing` a video has a media node, a sequence of its own
//! that a click on it plays and pauses, and where it starts by itself a
//! command in the main sequence, on its click or as the slide comes in.

use super::effects::{Ids, Target, start_at};
use super::motion::Begin;
use crate::xml::XmlWriter;

/// An online video that a picture of a slide plays.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Video {
    /// The picture.
    pub target: Target,
    /// The address of the site's player.
    pub address: String,
    /// What starts it, beside a click on it.
    pub begin: Option<Begin>,
}

/// What a command to a video is, as PowerPoint numbers its media effects.
#[derive(Clone, Copy)]
enum Command {
    Play,
    Toggle,
}

/// The effect that starts the video of the shape `shape`, in a stage of the
/// main sequence. `node` is its node type.
pub(super) fn write_play(w: &mut XmlWriter, ids: &mut Ids, shape: u32, node: &str) {
    write_command(w, ids, shape, Command::Play, node);
}

fn write_command(w: &mut XmlWriter, ids: &mut Ids, shape: u32, command: Command, node: &str) {
    let (preset, call) = match command {
        Command::Play => ("1", "playFrom(0.0)"),
        Command::Toggle => ("2", "togglePause"),
    };
    w.start("p:par", &[]);
    let stage = ids.next();
    w.start("p:cTn", &[("id", &stage), ("fill", "hold")]);
    start_at(w, "0");
    w.start("p:childTnLst", &[]);
    w.start("p:par", &[]);
    let effect = ids.next();
    w.start(
        "p:cTn",
        &[
            ("id", &effect),
            ("presetID", preset),
            ("presetClass", "mediacall"),
            ("presetSubtype", "0"),
            ("fill", "hold"),
            ("nodeType", node),
        ],
    );
    start_at(w, "0");
    w.start("p:childTnLst", &[]);
    w.start("p:cmd", &[("type", "call"), ("cmd", call)]);
    w.start("p:cBhvr", &[]);
    let behaviour = ids.next();
    w.empty(
        "p:cTn",
        &[("id", &behaviour), ("dur", "1"), ("fill", "hold")],
    );
    write_target(w, shape);
    w.end("p:cBhvr");
    w.end("p:cmd");
    w.end("p:childTnLst");
    w.end("p:cTn");
    w.end("p:par");
    w.end("p:childTnLst");
    w.end("p:cTn");
    w.end("p:par");
}

fn write_target(w: &mut XmlWriter, shape: u32) {
    w.start("p:tgtEl", &[]);
    w.empty("p:spTgt", &[("spid", &shape.to_string())]);
    w.end("p:tgtEl");
}

/// The media node of the video of the shape `shape`.
pub(super) fn write_node(w: &mut XmlWriter, ids: &mut Ids, shape: u32) {
    w.start("p:video", &[]);
    w.start("p:cMediaNode", &[("vol", "80000")]);
    let id = ids.next();
    w.start("p:cTn", &[("id", &id), ("fill", "hold"), ("display", "0")]);
    start_at(w, "indefinite");
    w.end("p:cTn");
    write_target(w, shape);
    w.end("p:cMediaNode");
    w.end("p:video");
}

/// The sequence in which a click on a video plays it, and the next pauses
/// it.
pub(super) fn write_toggle(w: &mut XmlWriter, ids: &mut Ids, shape: u32) {
    let on_click = |w: &mut XmlWriter, list: &str| {
        w.start(list, &[]);
        w.start("p:cond", &[("evt", "onClick"), ("delay", "0")]);
        write_target(w, shape);
        w.end("p:cond");
        w.end(list);
    };
    w.start("p:seq", &[("concurrent", "1"), ("nextAc", "seek")]);
    let id = ids.next();
    w.start(
        "p:cTn",
        &[
            ("id", &id),
            // A click after the pause plays it on.
            ("restart", "whenNotActive"),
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
    w.start("p:par", &[]);
    let id = ids.next();
    w.start("p:cTn", &[("id", &id), ("fill", "hold")]);
    start_at(w, "0");
    w.start("p:childTnLst", &[]);
    write_command(w, ids, shape, Command::Toggle, "clickEffect");
    w.end("p:childTnLst");
    w.end("p:cTn");
    w.end("p:par");
    w.end("p:childTnLst");
    w.end("p:cTn");
    on_click(w, "p:nextCondLst");
    w.end("p:seq");
}
