//! A deck a host composes from many sources, held in memory (SPEC §12.4,
//! D-1376-3, #1383): the entry file includes each source, and each source
//! is an activity, a deck section of two slides, the second built up in
//! two steps. The benchmark `recompose` (`benches/compile.rs`) and
//! `folio-testkit`'s tests lay it out as a host does, every step of every
//! slide for the live target ([`lay_out`]), after an edit to one source
//! ([`Composed::word_edit`]) or a reorder of two ([`Composed::swap`]).
//!
//! Each source labels its section's heading `<act{i}>`, the title of its
//! first slide `<q{i}>` and its second slide `<work{i}>`, which a host
//! jumps to (`folio::live::labelled_slide`).

use std::collections::BTreeMap;
use std::ops::Range;

use folio::live::Presentation;
use folio::{BuildMode, World};

use crate::corpus::Project;

/// How many sources the benchmark's deck has.
pub const SOURCES: usize = 20;

/// A deck composed from sources, in an order.
#[derive(Debug, Clone)]
pub struct Composed {
    /// The sources in the order the entry file includes them, each by its
    /// number.
    pub order: Vec<usize>,
}

/// A change to one file of a composed deck: the bytes it replaces and what
/// it puts in their place.
#[derive(Debug, Clone)]
pub struct Change {
    /// The file, relative to the project's root.
    pub path: String,
    /// The bytes it replaces.
    pub range: Range<usize>,
    /// What it puts in their place.
    pub with: String,
}

impl Composed {
    /// A deck of `n` sources in their own order.
    pub fn new(n: usize) -> Self {
        Self {
            order: (0..n).collect(),
        }
    }

    /// The project: its manifest, stylesheet, entry file and sources.
    pub fn project(&self) -> Project {
        let mut sources = BTreeMap::new();
        sources.insert("main.fol".to_string(), self.main());
        sources.insert(
            "deck.fsty".to_string(),
            "doc { font: \"Source Serif 4\"; font-size: 20pt; }\n".to_string(),
        );
        for &i in &self.order {
            sources.insert(format!("part{i}.fol"), part(i));
        }
        Project {
            name: "composed".to_string(),
            manifest: "[project]\nentry = \"main.fol\"\nedition = \"2027\"\n\
                       compiler = \"0.0.0\"\nlang = \"en\"\nstyles = [\"deck.fsty\"]\n"
                .to_string(),
            sources,
            files: BTreeMap::new(),
        }
    }

    /// A world of the project, as a host holds it in memory.
    pub fn world(&self) -> World {
        self.project().world(BuildMode::Build)
    }

    /// The entry file: an include of each source, in order.
    pub fn main(&self) -> String {
        self.order
            .iter()
            .map(|i| format!("#include \"part{i}.fol\"\n"))
            .collect()
    }

    /// An edit of a word on the first slide of source `i` that keeps its
    /// lines: "says" becomes "tells".
    pub fn word_edit(i: usize) -> Change {
        let text = part(i);
        let at = text.find("says little").expect("the source's sentence");
        Change {
            path: format!("part{i}.fol"),
            range: at..at + "says".len(),
            with: "tells".to_string(),
        }
    }

    /// Swaps the sources at places `a` and `b` of the deck: the entry file
    /// written again, as a host that recomposes it writes it.
    pub fn swap(&mut self, a: usize, b: usize) -> Change {
        let before = self.main();
        self.order.swap(a, b);
        Change {
            path: "main.fol".to_string(),
            range: 0..before.len(),
            with: self.main(),
        }
    }
}

/// Source `i`: a deck section of two slides, the second built up in two
/// steps, with an inline formula.
pub fn part(i: usize) -> String {
    format!(
        "= Activity {i} <act{i}>\n\n\
         #slide[\n  == The question of activity {i} <q{i}>\n\n  \
         The first slide of activity {i} says little about $v = u + a t$.\n]\n\n\
         #slide[\n  == Working for activity {i}\n\n  \
         A point of activity {i}.\n\n  #pause\n\n  \
         Another point of activity {i}.\n] <work{i}>\n\n"
    )
}

/// Lays out every step of every slide of the world's deck for the live
/// target, as a host that opens the deck does; the number of pages laid
/// out, a page per step of each slide. Panics when the world has no deck
/// or it cannot be laid out.
pub fn lay_out(world: &World) -> usize {
    let mut deck = Presentation::new(world, None)
        .expect("not cancelled")
        .expect("a deck");
    deck.prepare_all(world).expect("lays out");
    let mut pages = 0;
    for s in 0..deck.slides().slides.len() {
        let slide = deck.slide(s).expect("prepared");
        for step in 1..=slide.step_count() {
            pages += slide.at(step).lists.len();
        }
    }
    pages
}
