//! The export report (SPEC §2.5, §5.5, §11.2): what a DOCX or PPTX file
//! could not say as Office says it.
//!
//! A writer collects eight kinds of item: properties with no Office
//! equivalent, which the file leaves out; direct formatting it had to use;
//! drawings asked for as shapes and written as pictures, with why; block
//! decorations a Word file draws as Folio's pages set them; grids a
//! PowerPoint file holds as shapes, not tables; the
//! fonts the file's recipients need; and, for DOCX, where each of the
//! document's styles landed (the mapping report of SPEC §11.2): defined
//! by Folio, or reused from the document's Word template. Items are kept
//! once each, in the order first reported, so the report is the same on
//! every run. A ninth kind, how PowerPoint plays a slide's steps and
//! animations ([`Coverage`], SPEC §11.3), the `folio` crate adds to a
//! PPTX build's report from the deck it gives the writer.

use std::collections::BTreeMap;

use crate::provenance::ProvenanceId;

/// Why a writer formatted content directly rather than through a style.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum DirectReason {
    /// A content override in local mode (SPEC §5.4).
    ContentOverride,
    /// The property has no Word style or PowerPoint placeholder equivalent
    /// (anchors, table widths, section settings, a paragraph's numbering
    /// reference).
    NoStyleEquivalent,
    /// The element that sets the property has no `export-name`, so no
    /// style of its own (SPEC §11.2): giving it one in a stylesheet makes
    /// the formatting a style.
    NoExportName,
    /// Office has no property for it, so the file holds the text it shows,
    /// which does not follow edits in Office: letters in `lowercase`
    /// (D-1339-1), a slide count (D-1330-1), a page count or number that no
    /// field of Word's gives (D-881-1).
    FixedText,
    /// Office has no property for it, so the file holds the place or the
    /// space Folio's layout gives, which does not follow edits in Office:
    /// content placed in a taller box (`align-content`, D-1634-2).
    FixedPlace,
    /// The content is taller than the room its slide has, so it is written
    /// smaller than the property makes it, to fit (SPEC §11.3).
    FittedToSlide,
}

/// What a style of the mapping report styles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum ReportStyleKind {
    /// Paragraphs.
    Paragraph,
    /// Runs.
    Character,
    /// Tables.
    Table,
}

/// Where a style of the mapping report landed (SPEC §11.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum StyleOrigin {
    /// Folio defines it in the file.
    Folio,
    /// The document's Word template has a style of its name, which the
    /// file reuses in its place.
    Template,
}

/// One item of the report.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ReportItem {
    /// A property that Office cannot express, left out of the file.
    Unsupported {
        /// The property's name, as stylesheets write it.
        property: String,
        /// The element it was set on.
        element: String,
        /// How many times it was left out.
        count: u32,
        /// Where it was first met with a known source.
        first: Option<ProvenanceId>,
    },
    /// A property written as direct formatting.
    Direct {
        /// The property's name.
        property: String,
        /// The element it was set on.
        element: String,
        /// Why it is direct.
        reason: DirectReason,
        /// How many times.
        count: u32,
        /// Where it was first met with a known source.
        first: Option<ProvenanceId>,
    },
    /// Where one of the document's styles landed (the mapping report,
    /// SPEC §11.2).
    Style {
        /// The style's name, as the document's export names give it.
        name: String,
        /// What it styles.
        kind: ReportStyleKind,
        /// Whether Folio defines it or the template's style is reused.
        origin: StyleOrigin,
        /// Its id in the file: the template's style's, for a reused one.
        id: String,
        /// The id of the style it is based on in the file, if any.
        based_on: Option<String>,
        /// For a style Folio defines, the properties it records beyond
        /// the style it is based on; for a reused one, the properties
        /// whose values in the document's stylesheets differ from the
        /// template's, which the file shows as the template has them. As
        /// stylesheets name them.
        differences: Vec<String>,
    },
    /// A drawing asked for as editable shapes (SPEC §9.4) and written as
    /// its picture, because it holds something the shapes writer cannot
    /// express ([`crate::shapes::coverage`]).
    Picture {
        /// The drawing's element.
        element: String,
        /// Why, as the writer's check says it.
        reason: String,
        /// How many drawings, for this element and reason.
        count: u32,
        /// Where it was first met with a known source.
        first: Option<ProvenanceId>,
    },
    /// A block decoration a Word file draws as Folio's pages set it
    /// (SPEC §5.3, §11.2, D-1241-1): a group per slice of the element's
    /// box, sized and broken where Folio's layout breaks it, anchored at
    /// its paragraphs. Word neither grows nor splits it, so the frame
    /// follows Folio's pages and can drift from the text after edits in
    /// Word. One per element, with how many blocks.
    FromPages {
        /// The decorated element.
        element: String,
        /// How many blocks of it.
        count: u32,
        /// Where the first was met with a known source.
        first: Option<ProvenanceId>,
    },
    /// A block over the ruled lines of its answer space (`display:
    /// overlay`, SPEC §6.3), which a Word file holds as a paragraph for
    /// each of its lines: its words do not wrap from one to the next once
    /// they are edited in Word. One per element, with how many blocks.
    FixedLines {
        /// The element.
        element: String,
        /// How many blocks of it.
        count: u32,
        /// Where the first was met with a known source.
        first: Option<ProvenanceId>,
    },
    /// A grid a PowerPoint file holds as shapes, a text box for each cell
    /// where Folio's layout sets it, not as a table (SPEC §11.3, #1639).
    /// One per grid.
    Grid {
        /// The element in a cell that a PowerPoint table cannot hold;
        /// `None` where `pptx-grid: shapes` asks for shapes.
        holds: Option<String>,
        /// Whether its cells are shapes of their own, not one group,
        /// because a step changes what the grid holds and PowerPoint plays
        /// no effect on a part of a group.
        ungrouped: bool,
        /// Where it comes from.
        first: Option<ProvenanceId>,
    },
    /// An inline element's box a PowerPoint file draws as a shape where
    /// Folio's layout sets it (SPEC §7.2, §11.3): its border, which a run
    /// cannot have. Slide text does not break again unless it is edited,
    /// so the shape stays behind its text until then. One per element,
    /// with how many boxes.
    Placed {
        /// The element.
        element: String,
        /// How many boxes of it.
        count: u32,
        /// Where the first was met with a known source.
        first: Option<ProvenanceId>,
    },
    /// A picture a PowerPoint file places over a slide's text where
    /// Folio's layout sets it, as a run cannot hold it, such as an icon
    /// beside words (SPEC §7.2, §11.3, D-1642-3), with a space of its width
    /// kept in the text. It stays over its place until the text is edited.
    /// One per element, with how many pictures.
    OverText {
        /// The element.
        element: String,
        /// How many pictures of it.
        count: u32,
        /// Where the first was met with a known source.
        first: Option<ProvenanceId>,
    },
    /// A font the file uses, which recipients need unless it is embedded.
    Font {
        /// The family.
        family: String,
        /// Whether the file embeds it (SPEC §2.5).
        embedded: bool,
    },
    /// How PowerPoint plays one slide's steps and animations (SPEC §10.4,
    /// §11.3): the PPTX build's animation coverage, which the Office
    /// writer does not report itself; the `folio` crate adds it.
    Animation(Coverage),
}

/// How PowerPoint plays a slide's steps and animations (SPEC §10.4,
/// §11.3, #127): natively on one PowerPoint slide, as split slides, as a
/// flipbook, or not at all. One per slide of a deck that has more than one
/// step, a transition, a continuous animation, a dynamic element or a live
/// region.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Coverage {
    /// The slide's number in the build's deck, from 1, as its PDF step
    /// pages number it.
    pub slide: u32,
    /// The number in the PowerPoint file, from 1, of the first slide it
    /// makes: after the splits, frame slides and samples of the slides
    /// before it, past its own number.
    pub powerpoint_slide: u32,
    /// Its title's text, where it has one.
    pub title: Option<String>,
    /// How many steps it has (SPEC §10.1).
    pub steps: u32,
    /// How many PowerPoint slides it makes: one, and one more for each
    /// split, each split frame of a flipbook, each part `slide-overflow`
    /// splits it into and each sample of its live regions.
    pub slides: u32,
    /// The clicks of its build sequences: the step changes PowerPoint
    /// plays on a slide, not by moving to the next one.
    pub clicks: u32,
    /// The native effects of its build sequences, by class and preset, in
    /// the order first met: entrances, exits and emphasis effects, with
    /// the two halves of each swap and the effects that bring the moving
    /// pictures of motion paths into view, as PowerPoint's animation pane
    /// lists them; the motion paths and flipbooks are not among them.
    pub effects: Vec<EffectCount>,
    /// The swaps among them: a paint change with no native effect, played
    /// as a copy of the shape fading in as the shape fades out.
    pub swaps: u32,
    /// Each PowerPoint slide of its steps after the first, in order: the
    /// step changes that start a slide of their own, and the parts after
    /// the first of each step that `slide-overflow` splits. Frame slides
    /// and sample slides are counted apart.
    pub splits: Vec<Split>,
    /// The motion paths of its continuous animations (SPEC §10.3): one per
    /// group of primitives that moves alike.
    pub motions: u32,
    /// The flipbooks of sampled frames played on one slide, a picture per
    /// frame.
    pub flipbooks: u32,
    /// The dynamic elements played on one slide (SPEC §10.5), whose timed effects are
    /// among [`Self::effects`].
    pub timed: u32,
    /// The dynamic elements that clicks on them play on one slide (SPEC
    /// §10.5), whose effects are among [`Self::effects`].
    pub interactive: u32,
    /// The slides of flipbooks of drawings written as shapes, a slide per
    /// frame that PowerPoint moves on from by itself (`advTm`).
    pub frame_slides: u32,
    /// The slides of its live regions' samples (SPEC §10.6).
    pub samples: u32,
    /// Its transition, as PowerPoint names the one the file writes: `Cut`,
    /// `Fade`, `Wipe`, `Cover` or `Zoom`.
    pub transition: Option<String>,
    /// What PowerPoint does not play: its continuous animations, then its
    /// dynamic elements, then its live regions, each in document order.
    pub still: Vec<Still>,
}

impl Coverage {
    /// The coverage of a slide numbered `slide`, of `steps` steps, that
    /// plays nothing yet.
    pub fn new(slide: u32, steps: u32) -> Self {
        Self {
            slide,
            steps,
            slides: 1,
            ..Self::default()
        }
    }

    /// How many native effects it has, of any class.
    pub fn effect_count(&self) -> u32 {
        self.effects.iter().map(|e| e.count).sum()
    }

    /// Counts a native effect of a class and preset.
    pub fn effect(&mut self, class: &str, preset: &str) {
        match self
            .effects
            .iter_mut()
            .find(|e| e.class == class && e.preset == preset)
        {
            Some(found) => found.count += 1,
            None => self.effects.push(EffectCount {
                class: class.to_owned(),
                preset: preset.to_owned(),
                count: 1,
            }),
        }
    }
}

/// How many native effects of one class and preset a slide plays
/// ([`Coverage::effects`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct EffectCount {
    /// `entrance`, `exit` or `emphasis`.
    pub class: String,
    /// PowerPoint's name of the preset: `Appear`, `Fade`, `Wipe`, `Fly`,
    /// `Zoom`, `Change Font Color`, `Bold Reveal`, `Grow/Shrink` or
    /// `Pulse` (`Disappear` and `Fly Out` for the exits of `appear` and
    /// `fly-in`).
    pub preset: String,
    /// How many.
    pub count: u32,
}

/// A step change that starts a PowerPoint slide of its own
/// ([`Coverage::splits`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Split {
    /// The step the new slide shows, from 1: from 2 for a step change,
    /// and any step for a part `slide-overflow` splits off.
    pub step: u32,
    /// Why.
    pub reason: SplitReason,
    /// What the step planner split for, where it names one: the title,
    /// the body, a paragraph or picture by its number, or an element's
    /// shape by the element's name.
    pub object: Option<String>,
}

impl Split {
    /// A split at `step`, for `reason`, of `object`.
    pub fn new(step: u32, reason: SplitReason, object: Option<String>) -> Self {
        Self {
            step,
            reason,
            object,
        }
    }
}

/// Why a step starts a PowerPoint slide of its own (SPEC §10.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum SplitReason {
    /// An object present before moves or is resized.
    Moved,
    /// The change reaches part of an object only, such as the text after a
    /// pause in a paragraph.
    Partial,
    /// The change needs an effect the writer does not write: a swap of a
    /// placeholder, an emphasis nothing undoes, or an effect on a group of
    /// DrawingML shapes (#1402).
    Unsupported,
    /// Nothing in view changes, and a click must play something.
    Still,
    /// `slide-overflow` splits the slide into parts: each part, and each
    /// step, is a slide of its own.
    Overflow,
    /// The slide's live regions have sample slides after its steps (SPEC
    /// §10.6), which follow each step as a slide of its own.
    Samples,
    /// The screen goes black (`#blackout`) or comes back (SPEC §10.1).
    Black,
}

/// Something on a slide that PowerPoint does not play ([`Coverage::still`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Still {
    /// The element: `animate`, a dynamic element such as a package's `score` or
    /// `slider`, or `live`.
    pub element: String,
    /// Why.
    pub reason: StillReason,
}

impl Still {
    /// Something of `element` that PowerPoint does not play, for `reason`.
    pub fn new(element: &str, reason: StillReason) -> Self {
        Self {
            element: element.to_owned(),
            reason,
        }
    }
}

/// Why PowerPoint does not play something ([`Still`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub enum StillReason {
    /// A continuous animation that starts on a click on it, a press of
    /// another element or the presenter's start key, for which PowerPoint's
    /// build sequence has no place: its final state.
    Start,
    /// A continuous animation that starts on a step, shown in its final
    /// state: it is neither a translation of a picture, which motion paths
    /// show, nor sampled into frames (`animation-frames`), or a step of
    /// its slide changes its drawing.
    FinalState,
    /// A dynamic element (SPEC §10.5), shown as its static fallback.
    Fallback,
    /// A live region (SPEC §10.6), shown as its static rendering.
    Live,
    /// A dynamic element (SPEC §10.5) that a click would follow on its slide, which
    /// ends what PowerPoint is playing: its start state.
    Clicks,
    /// What of a dynamic element that plays follows its clock in no native effect,
    /// such as its figures: as it starts, until its time is up.
    Figures,
    /// An element that a dynamic element's states restyle (SPEC §10.5) in a way
    /// no native effect plays, or on another slide: as the static state has it.
    Restyled,
}

/// The report of one written file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExportReport {
    items: Vec<ReportItem>,
    index: BTreeMap<(u8, String, String, u8), usize>,
}

impl ExportReport {
    /// An empty report.
    pub fn new() -> Self {
        Self::default()
    }

    /// Reports a property left out because Office cannot express it. Its
    /// place is the first one given that is not `None`; so for
    /// [`Self::direct`].
    pub fn unsupported(&mut self, property: &str, element: &str, at: Option<ProvenanceId>) {
        let key = (0, property.to_owned(), element.to_owned(), 0);
        match self.index.get(&key) {
            Some(&i) => {
                if let ReportItem::Unsupported { count, first, .. } = &mut self.items[i] {
                    *count += 1;
                    // Where it was first met with a known source.
                    if first.is_none() {
                        *first = at;
                    }
                }
            }
            None => self.push(
                key,
                ReportItem::Unsupported {
                    property: property.to_owned(),
                    element: element.to_owned(),
                    count: 1,
                    first: at,
                },
            ),
        }
    }

    /// Reports a property written as direct formatting.
    pub fn direct(
        &mut self,
        property: &str,
        element: &str,
        reason: DirectReason,
        at: Option<ProvenanceId>,
    ) {
        let key = (1, property.to_owned(), element.to_owned(), reason as u8);
        match self.index.get(&key) {
            Some(&i) => {
                if let ReportItem::Direct { count, first, .. } = &mut self.items[i] {
                    *count += 1;
                    // Where it was first met with a known source.
                    if first.is_none() {
                        *first = at;
                    }
                }
            }
            None => self.push(
                key,
                ReportItem::Direct {
                    property: property.to_owned(),
                    element: element.to_owned(),
                    reason,
                    count: 1,
                    first: at,
                },
            ),
        }
    }

    /// Reports a drawing written as its picture where shapes were asked
    /// for, and why: the [`crate::shapes::Uncovered`] reason of its
    /// check, at its provenance.
    pub fn picture(&mut self, element: &str, reason: &str, at: Option<ProvenanceId>) {
        let key = (4, element.to_owned(), reason.to_owned(), 0);
        match self.index.get(&key) {
            Some(&i) => {
                if let ReportItem::Picture { count, first, .. } = &mut self.items[i] {
                    *count += 1;
                    if first.is_none() {
                        *first = at;
                    }
                }
            }
            None => self.push(
                key,
                ReportItem::Picture {
                    element: element.to_owned(),
                    reason: reason.to_owned(),
                    count: 1,
                    first: at,
                },
            ),
        }
    }

    /// Reports a decorated block whose Word frame is placed from Folio's
    /// pages ([`ReportItem::FromPages`]), counted per element.
    pub fn from_pages(&mut self, element: &str, at: Option<ProvenanceId>) {
        self.counted(5, element, at, |element, first| ReportItem::FromPages {
            element,
            count: 1,
            first,
        });
    }

    /// Reports a block whose lines do not wrap in Word
    /// ([`ReportItem::FixedLines`]), counted per element.
    pub fn fixed_lines(&mut self, element: &str, at: Option<ProvenanceId>) {
        self.counted(8, element, at, |element, first| ReportItem::FixedLines {
            element,
            count: 1,
            first,
        });
    }

    /// Reports an inline box drawn as a shape where Folio's layout sets
    /// it ([`ReportItem::Placed`]), counted per element.
    pub fn placed(&mut self, element: &str, at: Option<ProvenanceId>) {
        self.counted(7, element, at, |element, first| ReportItem::Placed {
            element,
            count: 1,
            first,
        });
    }

    /// Reports a picture placed over a slide's text where Folio's layout
    /// sets it ([`ReportItem::OverText`]), counted per element.
    pub fn over_text(&mut self, element: &str, at: Option<ProvenanceId>) {
        self.counted(8, element, at, |element, first| ReportItem::OverText {
            element,
            count: 1,
            first,
        });
    }

    /// Counts an item of an element under `kind`, or adds the item `new`
    /// makes.
    fn counted(
        &mut self,
        kind: u8,
        element: &str,
        at: Option<ProvenanceId>,
        new: impl FnOnce(String, Option<ProvenanceId>) -> ReportItem,
    ) {
        let key = (kind, element.to_owned(), String::new(), 0);
        match self.index.get(&key) {
            Some(&i) => {
                if let ReportItem::FromPages { count, first, .. }
                | ReportItem::FixedLines { count, first, .. }
                | ReportItem::Placed { count, first, .. }
                | ReportItem::OverText { count, first, .. } = &mut self.items[i]
                {
                    *count += 1;
                    if first.is_none() {
                        *first = at;
                    }
                }
            }
            None => self.push(key, new(element.to_owned(), at)),
        }
    }

    /// Reports a grid written as shapes ([`ReportItem::Grid`]).
    pub fn grid(&mut self, holds: Option<&str>, ungrouped: bool, at: ProvenanceId) {
        let key = (8, at.0.to_string(), String::new(), 0);
        if self.index.contains_key(&key) {
            return;
        }
        self.push(
            key,
            ReportItem::Grid {
                holds: holds.map(str::to_owned),
                ungrouped,
                first: Some(at),
            },
        );
    }

    /// Reports a font the file uses. A font reported as embedded once stays
    /// embedded.
    pub fn font(&mut self, family: &str, embedded: bool) {
        let key = (2, family.to_owned(), String::new(), 0);
        match self.index.get(&key) {
            Some(&i) => {
                if let ReportItem::Font { embedded: e, .. } = &mut self.items[i] {
                    *e |= embedded;
                }
            }
            None => self.push(
                key,
                ReportItem::Font {
                    family: family.to_owned(),
                    embedded,
                },
            ),
        }
    }

    /// Reports where one of the document's styles landed. A style is
    /// reported once, by kind and name.
    pub fn style(
        &mut self,
        name: &str,
        kind: ReportStyleKind,
        origin: StyleOrigin,
        id: &str,
        based_on: Option<String>,
        differences: Vec<String>,
    ) {
        let key = (3, name.to_owned(), String::new(), kind as u8);
        if self.index.contains_key(&key) {
            return;
        }
        self.push(
            key,
            ReportItem::Style {
                name: name.to_owned(),
                kind,
                origin,
                id: id.to_owned(),
                based_on,
                differences,
            },
        );
    }

    /// The mapping report: where each of the document's styles landed, in
    /// the order reported.
    pub fn styles(&self) -> impl Iterator<Item = &ReportItem> {
        self.items
            .iter()
            .filter(|item| matches!(item, ReportItem::Style { .. }))
    }

    fn push(&mut self, key: (u8, String, String, u8), item: ReportItem) {
        self.index.insert(key, self.items.len());
        self.items.push(item);
    }

    /// The items, in the order first reported.
    pub fn items(&self) -> &[ReportItem] {
        &self.items
    }

    /// The families recipients need: those the file uses and does not
    /// embed, in the order first reported.
    pub fn fonts_needed(&self) -> impl Iterator<Item = &str> {
        self.items.iter().filter_map(|item| match item {
            ReportItem::Font {
                family,
                embedded: false,
            } => Some(family.as_str()),
            _ => None,
        })
    }

    /// Whether the report has no item.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_each_item_once() {
        let mut r = ExportReport::new();
        r.unsupported("baseline-grid", "page", None);
        r.unsupported("baseline-grid", "page", Some(ProvenanceId(4)));
        r.unsupported("baseline-grid", "page", Some(ProvenanceId(9)));
        r.direct(
            "numbering",
            "question",
            DirectReason::NoStyleEquivalent,
            None,
        );
        r.font("Calibri", false);
        r.font("Source Sans 3", false);
        r.font("Source Sans 3", true);
        assert_eq!(r.items().len(), 4);
        assert_eq!(
            r.items()[0],
            ReportItem::Unsupported {
                property: "baseline-grid".into(),
                element: "page".into(),
                count: 3,
                first: Some(ProvenanceId(4)),
            }
        );
        assert_eq!(r.fonts_needed().collect::<Vec<_>>(), ["Calibri"]);
    }

    #[test]
    fn counts_frames_from_pages_per_element() {
        let mut r = ExportReport::new();
        r.from_pages("callout", None);
        r.from_pages("callout", Some(ProvenanceId(2)));
        r.from_pages("aside", Some(ProvenanceId(4)));
        assert_eq!(
            r.items(),
            [
                ReportItem::FromPages {
                    element: "callout".into(),
                    count: 2,
                    first: Some(ProvenanceId(2)),
                },
                ReportItem::FromPages {
                    element: "aside".into(),
                    count: 1,
                    first: Some(ProvenanceId(4)),
                },
            ]
        );
    }

    #[test]
    fn keeps_each_grid_written_as_shapes_once() {
        let mut r = ExportReport::new();
        r.grid(Some("image"), false, ProvenanceId(3));
        r.grid(Some("image"), false, ProvenanceId(3));
        r.grid(None, true, ProvenanceId(5));
        let item = |holds: Option<&str>, ungrouped, at| ReportItem::Grid {
            holds: holds.map(str::to_owned),
            ungrouped,
            first: Some(ProvenanceId(at)),
        };
        assert_eq!(
            r.items(),
            [item(Some("image"), false, 3), item(None, true, 5)]
        );
    }

    #[test]
    fn keeps_a_picture_for_shapes_once_per_element_and_reason() {
        let mut r = ExportReport::new();
        let why = "a label holding an image";
        r.picture("draw", why, None);
        r.picture("draw", why, Some(ProvenanceId(3)));
        r.picture("plot", why, Some(ProvenanceId(5)));
        assert_eq!(
            r.items(),
            [
                ReportItem::Picture {
                    element: "draw".into(),
                    reason: why.into(),
                    count: 2,
                    first: Some(ProvenanceId(3)),
                },
                ReportItem::Picture {
                    element: "plot".into(),
                    reason: why.into(),
                    count: 1,
                    first: Some(ProvenanceId(5)),
                },
            ]
        );
    }
}
