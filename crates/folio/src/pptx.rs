//! The PPTX target's Emit stage (SPEC §11.3): a build's slides, as the
//! Sequence stage split them, made into a deck for
//! [`folio_ooxml::deck`].
//!
//! - **Master and layouts**: the build's slide master (the last its
//!   stylesheets define) is the deck's master, its `title` and `body`
//!   placeholders' declarations its text styles and its `background` the
//!   slides' background; each `slide-layout` is a layout of the same
//!   name, its areas typed placeholders (`title`, `body`, `picture`, and
//!   any other name a text placeholder of that name).
//! - **Placeholders**: a slide's title (its first element whose
//!   `slide-role` is `title`) goes into the title placeholder, its other
//!   text into the body placeholder, its pictures (`slide-role: picture`)
//!   into picture placeholders, and its speaker notes (`slide-role:
//!   notes`) into the notes page. Text in a placeholder carries only the
//!   formatting that differs from the master's, so it restyles from the
//!   master (§11.3).
//! - **Other content**: tables become PowerPoint tables in its default
//!   table style, or shapes where `pptx-grid` or their content asks
//!   (`grid`, #1639), and images pictures, placed where layout has them.
//!   Text outside a placeholder is formatted directly, in the theme's
//!   fonts where it uses them.
//! - **Theme**: the master's title and body fonts are the theme's heading
//!   and body fonts.
//!
//! The text is the text stage's ([`folio_core::text::collect_text`]):
//! generated text, such as numbers and references, is in it, and list
//! markers become PowerPoint's own bullets and numbers.
//!
//! [`mod@setup`] reads what every deck starts from. [`matched`] then makes the
//! slides that look as the PDF does, or [`plain`] the easy-to-edit ones, and
//! [`mod@finish`] ends the deck of either.

use ecow::EcoString;
use folio_component::{Fragment, Location};
use folio_core::db::{Build, Db, Played};
use folio_core::pipeline::step_styled;
use folio_core::project::OfficeMode;
use folio_ooxml::deck::Deck;
use folio_syntax::Span;

pub(crate) use styles::run_style;

mod backdrops;
mod blocks;
mod boxed;
mod clock;
mod columns;
pub(crate) mod coverage;
mod cx;
mod drawings;
mod extents;
mod figures;
mod finish;
mod fit;
mod flipbook;
mod footer;
mod furniture;
mod grid;
mod groups;
mod inline_boxes;
mod lines;
mod looks;
mod masters;
mod matched;
mod measured;
mod motion;
mod native;
mod notes;
mod parts;
mod place;
mod placeholders;
mod plain;
mod refit;
mod ruled;
mod runs;
mod samples;
mod seat;
mod setup;
mod steps;
mod styles;
mod table;
mod tall;
mod videos;
mod written;

/// EMU per point.
const EMU_PER_PT: f64 = folio_ooxml::content::EMU_PER_PT as f64;

/// A deck and the element instance each provenance id names.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Made {
    pub deck: Deck,
    /// Each [`folio_ooxml::provenance::ProvenanceId`]'s source node and
    /// element instance.
    pub provenance: Vec<(Span, Location)>,
    /// The deck's slides that each slide of the build made, by the
    /// slide's index, with its number of steps: for a slide too long for its
    /// body, the slides of each part it is split into, part by part, in a
    /// sample's deck one per step.
    pub groups: Vec<(usize, std::ops::Range<usize>, usize)>,
    /// What the step planner made of each slide's steps, by the slide's
    /// index, for the animation coverage ([`coverage`], #127).
    pub plannings: Vec<coverage::Recorded>,
    /// What PowerPoint does not play of each element (SPEC §10.5), by the
    /// element's location.
    pub dynamics: clock::Stills,
    /// The boxes of Folio's layout drawn as pictures on the slides, in
    /// order: drawings, formulas and fallbacks (D-92-2), which the leak
    /// check reads as it reads a PDF's pages (SPEC §6.4).
    pub exported: Vec<Fragment>,
    /// The text of the deck's runs, piece by piece as the text stage gives
    /// it, each with its text node, in the order made: what the leak check
    /// counts as shown where it is a shown node's text (SPEC §6.4), as it
    /// does a PDF's glyphs. A piece with no text ends a paragraph.
    pub pieces: Vec<Piece>,
    /// The text of the runs that a step sets in another family, weight or
    /// style than the text stage did, by a `:step` rule or an alert's
    /// emphasis, with what it is set in: the faces it needs (#1038).
    pub stepped: Vec<crate::docx::embed::Extra>,
    /// What of the dynamic elements it was to play (SPEC §10.5) it
    /// could not: a deck that has some is made again without
    /// ([`Self::newly_unplayed`]).
    pub unplayed: Unplayed,
    /// The dynamic elements the deck was made to play
    /// ([`Build::played`]), whose build its slides are of.
    pub played: Option<Played>,
}

/// What a deck could not play ([`Made::unplayed`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(crate) struct Unplayed {
    /// The dynamic elements themselves.
    pub plays: Vec<Location>,
    /// The elements their states restyle.
    pub targets: Vec<Location>,
}

impl Made {
    /// The dynamic elements that the deck was to play and did not, and what
    /// it was to restyle and did not, to make it again without; none where
    /// it played all it was to.
    pub(crate) fn newly_unplayed(&self) -> (Vec<Location>, Vec<Location>) {
        let Some(played) = &self.played else {
            return (Vec::new(), Vec::new());
        };
        let Unplayed { plays, targets } = &self.unplayed;
        let plays = plays.iter().filter(|at| played.plays.contains(at));
        let targets = targets.iter().filter(|at| !played.still.contains(at));
        (plays.copied().collect(), targets.copied().collect())
    }
}

/// A piece of a run's text and where it comes from ([`Made::pieces`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Piece {
    /// Its text node, or the expression or element that gave it.
    pub source: Span,
    /// The innermost element instance it is in.
    pub location: Location,
    /// The bytes of the node's text it is (`TextSource::within`).
    pub within: std::ops::Range<usize>,
    /// Whether `within` are its bytes exactly, not the bytes of a whole
    /// that the piece is a part of (a node with an escape or a smart
    /// quote, or text that names a node as a whole).
    pub exact: bool,
    /// The text.
    pub text: EcoString,
}

/// Makes the deck of a build of the PPTX target, or `None` when the
/// document could not be styled.
pub(crate) fn deck(db: &dyn Db, build: Build<'_>) -> Option<Made> {
    deck_of(db, build, &|_| true)
}

/// Whether a deck's slide master names a PowerPoint template, which spaces
/// its lines itself.
pub(crate) fn on_template(db: &dyn Db, build: Build<'_>) -> bool {
    let Some(styled) = step_styled(db, build) else {
        return false;
    };
    let props = &styled.properties;
    let named = (styled.root.style).value(props, props.builtin("slide-master"));
    let master = styled.slides.deck_master(named);
    master.is_some_and(|i| styled.slides.masters[i].template.is_some())
}

/// The deck of a build with only those of its slides that `wanted_slide`
/// names by their index.
fn deck_of(db: &dyn Db, build: Build<'_>, wanted_slide: &dyn Fn(usize) -> bool) -> Option<Made> {
    let (cx, setup) = setup::setup(db, build)?;
    Some(match crate::pipeline::office_mode(db, build) {
        OfficeMode::MatchPdf => matched::deck(cx, setup, wanted_slide),
        OfficeMode::Editable => plain::deck(cx, setup),
    })
}

#[cfg(test)]
mod tests {
    use folio_ooxml::deck::Frame;

    use super::seat::laid_within;
    use super::*;
    use crate::office_pictures::EXPORTS;
    use crate::{Target, World};

    /// A stylesheet that sets the document in `font`, but for the title,
    /// whose height places what is below it: a formula moved down its slide
    /// is laid out with other rounding, and so exported again.
    fn sheet(font: &str) -> String {
        format!("doc {{ font: \"{font}\"; }}\nheading {{ font: \"Source Serif 4\"; }}\n")
    }

    /// A deck of one slide of three steps: a formula, and an SVG image
    /// whose text is set in the project's fonts.
    fn world(font: &str) -> World {
        let mut world = World::new(
            "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
             compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"main.fsty\"]\n\n\
             [variants.deck]\ntargets = [\"pptx\"]\n",
        )
        .unwrap();
        world
            .set_source(
                "main.fol",
                "#slide[\n= Motion\n\n$ v = u + a t $\n\n\
                 #image(\"label.svg\", alt: \"A label\")\n\n\
                 First. #pause Second. #pause Third.\n]\n",
            )
            .unwrap();
        world.set_source("main.fsty", &sheet(font)).unwrap();
        world
            .set_file(
                "label.svg",
                b"<svg xmlns='http://www.w3.org/2000/svg' width='80' height='20'>\
                  <text x='2' y='15'>Speed</text></svg>"
                    .to_vec(),
            )
            .unwrap();
        world.set_office_mode(OfficeMode::MatchPdf);
        world
    }

    /// The deck of the world's build, and how many boxes its writer
    /// exported to make it.
    fn deck(world: &World) -> (Made, usize) {
        let db = world.db();
        let variant = folio_component::Name::new("deck").unwrap();
        let build = Build::new(db, world.project(), Target::Pptx, Some(variant));
        EXPORTS.with(|n| n.set(0));
        let made = crate::pipeline::pptx_made(db, build).clone().unwrap();
        (made, EXPORTS.with(|n| n.get()))
    }

    #[test]
    fn the_slides_of_a_slides_steps_export_each_picture_once() {
        let (made, exports) = deck(&world("Source Serif 4"));
        // The formula is on each of the slide's three step slides, and
        // exported for the first; so is the image.
        assert_eq!(made.deck.slides.len(), 3);
        assert_eq!(made.exported.len(), 3);
        assert_eq!(exports, 2);
    }

    #[test]
    fn an_edit_away_from_the_pictures_exports_none_again() {
        let mut world = world("Source Serif 4");
        let (before, _) = deck(&world);
        let main = "#slide[\n= Motion\n\n";
        world
            .edit_source("main.fol", main.len() - 2..main.len() - 2, " again")
            .unwrap();
        let (after, exports) = deck(&world);
        assert_ne!(before.deck, after.deck);
        assert_eq!(exports, 0);
    }

    #[test]
    fn the_fonts_of_text_in_svg_images_are_part_of_its_export() {
        let mut world = world("Source Serif 4");
        deck(&world);
        // The document's font is what text in SVG images falls back to
        // first (SPEC §11.1): the image is exported again, and only it.
        world
            .set_source("main.fsty", &sheet("Source Sans 3"))
            .unwrap();
        let (_, exports) = deck(&world);
        assert_eq!(exports, 1);
    }

    /// A nested grid and the picture in it are both laid out in the block
    /// that holds them: their room is counted once.
    #[test]
    fn what_is_laid_out_in_a_block_is_counted_once() {
        let frame = |y, height| Frame {
            x: 0,
            y,
            width: 10,
            height,
        };
        let at = Location::DETACHED;
        let laid = [
            (at, 0, frame(20, 60)),
            (at, 0, frame(30, 40)),
            (at, 0, frame(90, 30)),
            (at, 1, frame(0, 100)),
        ];
        assert_eq!(laid_within(&laid, 0, 10, 100), 70);
    }
}
