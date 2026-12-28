//! The footnotes and margin notes anchored in a flow, and how margin notes
//! stand level with it (SPEC §7.6, §7.8).

use std::cell::Cell;
use std::hash::Hash;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use ecow::EcoVec;
use folio_component::{Abs, Location, Name};
use folio_syntax::Span;

use super::Flow;
use super::leaf::Leaf;
use super::objects::BlockObject;
use super::paragraph::ParagraphInfo;
use crate::layout::paragraph::text_heights;

/// A footnote anchored in a paragraph: where its anchor is, and its note.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct Anchor {
    /// The bytes of the paragraph's text that the anchor is.
    pub range: Range<usize>,
    /// The note.
    pub note: Arc<Note>,
}

/// A footnote's note: the flow of its blocks, which the page builder
/// places at the foot of the page of its anchor (SPEC §7.8). It does not
/// depend on where in the document the note is, so that the pages that
/// show it can be found in the page cache wherever an edit moved it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct Note {
    /// The `footnote` element instance.
    pub location: Location,
    /// Where it was made.
    pub span: Span,
    /// Its blocks flattened, the footnote's own block the outermost.
    pub flow: Flow,
    /// The width of the body its flow was built for: that of the page it
    /// is anchored on, which the page that sets it may differ from.
    pub body: Abs,
    /// The mark that starts the part of it that runs onto the next page,
    /// a paragraph of one line (*(cont.)*), if it has one.
    pub mark: Option<Arc<ParagraphInfo>>,
    /// Whether it is the note of hidden content (SPEC §6.3), which takes
    /// the space at the page's foot that the note would, but draws
    /// nothing.
    pub blank: bool,
    /// For a sidenote, what places it in the margin column (SPEC §7.6);
    /// `None` for a footnote.
    pub margin: Option<MarginRules>,
    /// The part its `align-point: baseline(..)` names, where it has none
    /// of that name.
    pub no_part: Option<Name>,
}

/// A part sought in the flow of an element: the element's instance, the
/// part's name, and the leaves found.
pub(super) type SoughtPart = (Location, Name, Rc<Cell<Option<(usize, usize)>>>);

/// The point of an element that is level with a point of what it stands
/// beside (`align-point`, SPEC §7.1, D-965-2).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) enum AlignPoint {
    /// The first baseline, or, between two blocks, the top where either
    /// side is not text ([`Beside::level`]). A margin figure that starts
    /// with a picture has [`Top`](Self::Top) instead (D-965-1).
    Auto,
    /// The top edge.
    Top,
    /// The middle.
    Center,
    /// The bottom edge.
    Bottom,
    /// The first baseline.
    Baseline,
    /// The first baseline of a part, whose leaves are these of the
    /// element's flow.
    Part(usize, usize),
}

/// The heights of a line, or of another leaf, that the points of an element
/// beside it are level with (SPEC §7.1), from the top of the body.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct Level {
    /// The top of the line's capitals.
    pub top: Abs,
    /// Half the height of an "x" above the baseline.
    pub middle: Abs,
    /// The baseline.
    pub baseline: Abs,
    /// Whether it has a line of text; else a note whose `align-point` is
    /// `auto` stands by its top.
    pub text: bool,
}

impl Level {
    /// A line known by its baseline alone.
    pub(in crate::layout) fn flat(y: Abs) -> Self {
        Self {
            top: y,
            middle: y,
            baseline: y,
            text: true,
        }
    }

    /// Line `line` of `info`, whose top is at `y`: the paragraph as it is
    /// placed, whose pictures may have another size than in the flow.
    pub(in crate::layout) fn line(info: &ParagraphInfo, line: usize, y: Abs) -> Self {
        let line = &info.layout.lines[line];
        let baseline = y + line.ascent;
        let range = line.range.start..line.content_end;
        let paragraph = &info.shaped.paragraph;
        let segments = &paragraph.segments;
        let heights =
            |raised: bool| text_heights(&paragraph.text, segments, &info.metrics, &range, raised);
        let level = heights(false);
        // A picture's line, whatever raised marks stand by it, has the edges
        // of the tallest picture, which spaces beside it may rise above.
        if level.is_none()
            && !info.has_formula(&range)
            && let Some(picture) = info.picture(&range)
        {
            // Raised text is what the picture's own `align-point` goes by.
            let picture = picture.beside(line.heights);
            let top = baseline - picture.ascent - picture.shift;
            return Self {
                top,
                middle: top + picture.ascent / 2.0,
                baseline,
                text: false,
            };
        }
        // A line that is a formula alone, or empty, has the heights of the
        // text it stands in.
        let (cap_height, x_height) = level.or_else(|| heights(true)).unwrap_or_else(|| {
            let i = segments.partition_point(|s| s.range.end <= range.start);
            let m = info.metrics.get(i).or(info.metrics.last());
            m.map_or((Abs::zero(), Abs::zero()), |m| (m.cap_height, m.x_height))
        });
        Self {
            top: baseline - cap_height,
            middle: baseline - x_height / 2.0,
            baseline,
            text: true,
        }
    }

    /// A leaf that is not a line of text, `height` tall from `y`: its first
    /// baseline is `first` below its top, or else its foot.
    pub(in crate::layout) fn boxed(y: Abs, height: Abs, first: Option<Abs>) -> Self {
        Self {
            top: y,
            middle: y + height / 2.0,
            baseline: y + first.unwrap_or(height),
            text: first.is_some(),
        }
    }

    /// Where it counts as standing: its baseline, or its top where it has
    /// no line of text.
    pub(in crate::layout) fn place(self) -> Abs {
        if self.text { self.baseline } else { self.top }
    }

    /// The same heights `y` lower.
    pub(in crate::layout) fn lowered(self, y: Abs) -> Self {
        Self {
            top: y + self.top,
            middle: y + self.middle,
            baseline: y + self.baseline,
            text: self.text,
        }
    }

    /// The height that `point` is level with.
    pub(in crate::layout) fn at(self, point: AlignPoint) -> Abs {
        match point {
            AlignPoint::Top => self.top,
            AlignPoint::Center => self.middle,
            AlignPoint::Auto | AlignPoint::Bottom | AlignPoint::Baseline | AlignPoint::Part(..) => {
                self.baseline
            }
        }
    }
}

/// What places a margin note in the margin column (SPEC §7.6): how far
/// above its anchor's line it may move (`note-max-raise`), and the
/// narrowest column it is set in (`note-min-width`), below which it is an
/// error (D-81-1).
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct MarginRules {
    /// The point of it that is level with what it stands beside.
    pub point: AlignPoint,
    pub max_raise: Abs,
    pub min_width: Abs,
    /// Whether it is a margin figure, which is an error where it is
    /// taller than its page's whole margin column (D-852-1).
    pub figure: bool,
    /// How far a margin figure reaches into the body (`bleed: body 20mm`),
    /// with the text beside it wrapping around it (SPEC §7.6, D-82-4).
    pub bleed: Abs,
    /// The space between the part in the body and the text beside it.
    pub gap: Abs,
}

impl Note {
    /// The note as hidden content keeps it: as tall, and drawn as nothing.
    pub(super) fn blank(note: &Arc<Note>) -> Arc<Note> {
        if note.blank {
            return note.clone();
        }
        Arc::new(Note {
            blank: true,
            ..(**note).clone()
        })
    }
}

/// A block that stands in the margin beside the flow it is written in
/// (`placement: margin`, SPEC §7.6), between two leaves.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub(in crate::layout) struct Beside {
    /// Its content, set as a margin note's.
    pub note: Arc<Note>,
    /// Whether it ends its parent's content, and so is level with the last
    /// line of the leaf before it rather than the first line after it.
    pub after: bool,
}

impl Beside {
    /// Sets how it stands level with the leaf beside it, whose line there
    /// is of text alone where `plain`, unless its `align-point` says: by
    /// their baselines where both start with text, else by their tops, as a
    /// picture's baseline is its foot.
    pub(super) fn level(&mut self, plain: bool) {
        let auto = |m: MarginRules| m.point == AlignPoint::Auto;
        if (plain && starts_with_text(&self.note.flow)) || !self.note.margin.is_some_and(auto) {
            return;
        }
        let mut note = (*self.note).clone();
        if let Some(rules) = &mut note.margin {
            rules.point = AlignPoint::Top;
        }
        self.note = Arc::new(note);
    }
}

/// Whether `flow` starts with text: a paragraph with no picture or drawing
/// before its first words. A picture after them does not count, as which
/// line it is on depends on the width a note is set at.
pub(super) fn starts_with_text(flow: &Flow) -> bool {
    flow.items.first().is_some_and(|item| match &item.leaf {
        Leaf::Paragraph(info) => {
            let text = info.shaped.text();
            // Anchors before them draw nothing.
            let words = (info.shaped.paragraph).after_anchors(text.len() - text.trim_start().len());
            let first = info.objects.iter().find(|o| o.at >= words);
            !first.is_some_and(|o| o.at == words && o.is_picture())
        }
        _ => false,
    })
}

/// Moves the notes anchored in `flow` or beside its leaves, through the cells of its grids, to
/// `out` in the order of their anchors, so that the flow anchors none.
pub(super) fn take_notes(flow: &mut Flow, out: &mut EcoVec<Arc<Note>>) {
    for item in &mut flow.items {
        out.extend(std::mem::take(&mut item.beside).into_iter().map(|b| b.note));
        match &mut item.leaf {
            Leaf::Paragraph(p) if !p.notes.is_empty() => {
                out.extend(p.notes.iter().map(|a| a.note.clone()));
                *p = Arc::new(ParagraphInfo {
                    notes: EcoVec::new(),
                    ..(**p).clone()
                });
            }
            Leaf::Box(o) if !o.notes.is_empty() => {
                out.extend(o.notes.iter().cloned());
                *o = Arc::new(BlockObject {
                    notes: EcoVec::new(),
                    ..(**o).clone()
                });
            }
            Leaf::Band(band) => {
                if let Some(taken) = band.without_notes(out) {
                    *band = Arc::new(taken);
                }
            }
            _ => {}
        }
    }
    out.extend(std::mem::take(&mut flow.beside).into_iter().map(|b| b.note));
}
