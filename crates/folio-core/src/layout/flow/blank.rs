//! The blank leaves of hidden content and answer space (SPEC §6.3).

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use ecow::{EcoString, EcoVec};
use folio_component::{Abs, Location, Size};

use super::band::{Band, BandCell, first_baseline};
use super::boundary::{Boundary, Part, Walk};
use super::fewest::Fewest;
use super::heights::{extent, leaf_height};
use super::leaf::{Item, Leaf};
use super::notes::Note;
use super::objects::BlockObject;
use super::{Flow, GLUED, Origin, WIDOW};
use crate::hash::Fx;
use crate::layout::master::MAX_RULE_LINES;
use crate::layout::math::InRow;

/// A blank leaf of a hidden block (SPEC §6.3): a line or leaf of the
/// content it measures.
pub(in crate::layout) struct Blank {
    /// Its height.
    height: Abs,
    /// How much of that is padding and borders ([`Item::blank_top`]).
    pub(super) top: Abs,
    /// The height before it, dropped at a page break; zero for the first.
    pub(super) gap: Abs,
    /// The padding and borders before it of the blocks of the content that
    /// end there, kept at the foot of the page a break there ends (#634).
    /// Those of the blocks that start there are in its `height`, at the top
    /// of the page a break there starts, as in the content.
    pub(super) solid: Abs,
    /// What a page break before it costs.
    pub(super) penalty: f64,
    /// What it costs more where a spread ends ([`Boundary::spreads`]).
    pub(super) spreads: u32,
    /// What it costs for the blocks it falls in ([`Boundary::soft`]).
    pub(super) soft: f64,
    /// Whether a page break before it is forced.
    pub(super) forced: bool,
    /// Whether a column break before it is asked for ([`Boundary::column`]).
    pub(super) column: bool,
    /// For a forced break, the parity of the page it starts, if any.
    pub(super) parity: Option<bool>,
    /// The notes of the footnotes anchored in it, blank ([`Note::blank`]).
    notes: EcoVec<Arc<Note>>,
    /// For a band of a grid in the content, the band blank
    /// ([`blank_band`]), which breaks as the band does and repeats its
    /// header bands as blank space (#634).
    band: Option<Arc<Band>>,
    /// The named master that the leaf it stands for asks for (SPEC §7.1):
    /// that of the innermost block of the content around it with
    /// `break-before: page(name)` (#854).
    pub(super) master: Option<EcoString>,
    /// The leaf of the content it stands for, by its index there.
    pub(super) item: usize,
    /// Whether that leaf is followed by its template's closing line
    /// ([`Item::closed`]).
    pub(super) closed: bool,
    /// For a band, [`Item::fewest`] of that leaf; what the breaks between the
    /// lines of a paragraph cost is in their `penalty`.
    pub(super) fewest: EcoVec<Fewest>,
    /// Where it is the first or the last and stands for a display:
    /// [`BlockObject::in_row`] there.
    pub(super) in_row: (Option<InRow>, Option<InRow>),
    /// Where it is the first, [`BlockObject::first`].
    pub(super) first: Option<Abs>,
}

impl Blank {
    /// Its leaf: the blank band, or a box `width` wide that draws nothing,
    /// for the element at `location`.
    pub(super) fn leaf(&self, width: Abs, location: Location) -> Leaf {
        if let Some(band) = &self.band {
            return Leaf::Band(band.clone());
        }
        Leaf::Box(Arc::new(BlockObject {
            size: Size::new(width, self.height),
            location,
            content: Some(EcoVec::new()),
            baselines: None,
            display: None,
            in_row: self.in_row,
            first: self.first,
            rule: None,
            notes: self.notes.clone(),
            spare: None,
        }))
    }
}

/// The notes of the footnotes anchored in `leaf`, in order, blank
/// ([`Note::blank`]): those of a paragraph's lines, of a band's cells, or
/// those a blank leaf already holds.
pub(super) fn blank_notes(leaf: &Leaf, out: &mut EcoVec<Arc<Note>>) {
    match leaf {
        Leaf::Paragraph(paragraph) => {
            out.extend(paragraph.notes.iter().map(|a| Note::blank(&a.note)));
        }
        Leaf::Box(object) => out.extend(object.notes.iter().cloned()),
        Leaf::Band(band) => {
            for cell in &band.cells {
                for item in &cell.flow.items {
                    blank_notes(&item.leaf, out);
                }
            }
        }
        Leaf::Container(leaf) => {
            for item in &leaf.flow.items {
                blank_notes(&item.leaf, out);
            }
        }
        Leaf::Empty => {}
    }
}

/// The blank leaves that stand for a measured flow: one per line of each
/// paragraph and one per other leaf, with the leading and spaces between
/// them and what a page break between them costs; the first holds what
/// lies above the first leaf inside the flow's box, the last what lies
/// below the last, but for the spaces that collapse through its edges
/// ([`extent`]).
pub(super) fn blanks_of(flow: &Flow, location: Location) -> Blanks {
    let (before, _, after) = extent(flow);
    let mut out: Vec<Blank> = Vec::new();
    // The blank header bands of the flow's grids, made once each and shared
    // by the bands that set them again, as the shown grid shares them.
    let mut headers: HashMap<usize, Arc<Band>> = HashMap::new();
    for (i, item) in flow.items.iter().enumerate() {
        // What lies before the leaf in the content: the padding and borders
        // of the blocks that end there, kept at the foot of a page that a
        // break there ends, those of the blocks that start, kept at the top
        // of the next, and the rest, dropped (#634).
        let (gap, solid, top, penalty, spreads, soft, forced, column, parity) = match i {
            0 => (
                Abs::zero(),
                Abs::zero(),
                Abs::zero(),
                0.0,
                0,
                0.0,
                false,
                false,
                None,
            ),
            _ => {
                let b = &item.before;
                let bottom = b.walk(Walk::Bottom, |_, _| {});
                let top = b.walk(Walk::Top, |_, _| {});
                let gap = (b.gap() - bottom - top).max(Abs::zero());
                (
                    gap, bottom, top, b.penalty, b.spreads, b.soft, b.forced, b.column, b.parity,
                )
            }
        };
        let from = out.len();
        match &item.leaf {
            Leaf::Paragraph(paragraph) => {
                let lines = &paragraph.layout.lines;
                if lines.is_empty() {
                    // A paragraph with no lines keeps what lies before it.
                    out.push(Blank {
                        height: top,
                        top,
                        gap,
                        solid,
                        penalty,
                        spreads,
                        soft,
                        forced,
                        column,
                        parity,
                        notes: EcoVec::new(),
                        band: None,
                        master: None,
                        item: 0,
                        closed: false,
                        fewest: EcoVec::new(),
                        in_row: (None, None),
                        first: None,
                    });
                }
                for (l, line) in lines.iter().enumerate() {
                    let height = line.ascent + line.descent;
                    // The notes anchored in the line, as the page builder
                    // finds them in a shown paragraph's lines.
                    let range = &line.range;
                    let notes = paragraph
                        .notes
                        .iter()
                        .filter(|a| {
                            let at = a.range.start;
                            range.start <= at && (at < range.end || at == range.start)
                        })
                        .map(|a| Note::blank(&a.note))
                        .collect();
                    if l == 0 {
                        out.push(Blank {
                            height: height + top,
                            top,
                            gap,
                            solid,
                            penalty,
                            spreads,
                            soft,
                            forced,
                            column,
                            parity,
                            notes,
                            band: None,
                            master: None,
                            item: 0,
                            closed: false,
                            fewest: EcoVec::new(),
                            in_row: (None, None),
                            first: None,
                        });
                    } else {
                        let between = item.between(paragraph, l);
                        out.push(Blank {
                            height,
                            top: Abs::zero(),
                            gap: between.gap(),
                            solid: Abs::zero(),
                            penalty: between.penalty,
                            spreads: between.spreads,
                            soft: between.soft,
                            forced: false,
                            column: false,
                            parity: None,
                            notes,
                            band: None,
                            master: None,
                            item: 0,
                            closed: false,
                            fewest: EcoVec::new(),
                            in_row: (None, None),
                            first: None,
                        });
                    }
                }
            }
            Leaf::Band(band) => {
                // The padding and borders of the blocks that start before
                // the band, such as a grid's top border, stand above it.
                // The content has no break between them and the band, so
                // one here costs more than any break the content has.
                let (gap, solid, penalty) = if top != Abs::zero() {
                    out.push(Blank {
                        height: top,
                        top,
                        gap,
                        solid,
                        penalty,
                        spreads,
                        soft,
                        forced,
                        column,
                        parity,
                        notes: EcoVec::new(),
                        band: None,
                        master: None,
                        item: 0,
                        closed: false,
                        fewest: EcoVec::new(),
                        in_row: (None, None),
                        first: None,
                    });
                    (Abs::zero(), Abs::zero(), GLUED)
                } else {
                    (gap, solid, penalty)
                };
                out.push(Blank {
                    height: band.height,
                    top: Abs::zero(),
                    gap,
                    solid,
                    penalty,
                    spreads,
                    soft,
                    forced: forced && top == Abs::zero(),
                    column: column && top == Abs::zero(),
                    parity: if top == Abs::zero() { parity } else { None },
                    notes: EcoVec::new(),
                    band: Some(blank_band(band, location, &mut headers)),
                    master: None,
                    item: 0,
                    closed: false,
                    fewest: EcoVec::new(),
                    in_row: (None, None),
                    first: None,
                });
            }
            leaf => {
                let mut notes = EcoVec::new();
                blank_notes(leaf, &mut notes);
                out.push(Blank {
                    height: leaf_height(leaf) + top,
                    top,
                    gap,
                    solid,
                    penalty,
                    spreads,
                    soft,
                    forced,
                    column,
                    parity,
                    notes,
                    band: None,
                    master: None,
                    item: 0,
                    closed: false,
                    fewest: EcoVec::new(),
                    in_row: (None, None),
                    first: None,
                });
            }
        }
        for blank in &mut out[from..] {
            blank.item = i;
            blank.master = item.master().cloned();
            blank.closed = item.closed;
            if blank.band.is_some() {
                blank.fewest = item.fewest.clone();
            }
        }
    }
    if out.is_empty() {
        out.push(Blank {
            height: Abs::zero(),
            top: Abs::zero(),
            gap: Abs::zero(),
            solid: Abs::zero(),
            penalty: 0.0,
            spreads: 0,
            soft: 0.0,
            forced: false,
            column: false,
            parity: None,
            notes: EcoVec::new(),
            band: None,
            master: None,
            item: 0,
            closed: false,
            fewest: EcoVec::new(),
            in_row: (None, None),
            first: None,
        });
    }
    // A display at an end of the content stands in a row with one next to
    // the content, as it would be shown.
    let shown = |item: &&Item| !matches!(item.leaf, Leaf::Empty);
    let end = |item: Option<&Item>| match item.map(|item| &item.leaf) {
        Some(Leaf::Box(object)) => object.in_row,
        _ => (None, None),
    };
    let framed = |parts: &mut dyn Iterator<Item = &Part>| {
        // The display's own padding and border come first.
        let mut insets = parts.filter_map(|part| match part {
            Part::Solid(inset) => Some(*inset),
            _ => None,
        });
        insets.next();
        insets.any(|inset| inset != Abs::zero())
    };
    if !framed(&mut flow.boundary(0).parts.iter().rev())
        && let Some(first) = out.first_mut()
    {
        first.in_row.0 = end(flow.items.iter().find(shown)).0;
    }
    if !framed(&mut flow.end.parts.iter())
        && let Some(last) = out.last_mut()
    {
        last.in_row.1 = end(flow.items.iter().rfind(shown)).1;
    }
    if let (Some(first), Some(item)) = (out.first_mut(), flow.items.first()) {
        first.first = first_baseline(item, 0);
    }
    // What lies inside the flow's box above its first leaf and below its
    // last: its padding and borders, the spaces and leading inside them,
    // which the blank leaves' boundaries hold as the content's do, so that
    // a page break there drops and keeps what it would drop and keep in
    // the content. The boxes inside are left out, as nothing is drawn.
    let inside = |parts: &[Part]| -> Vec<Part> {
        parts
            .iter()
            .filter(|p| !matches!(p, Part::Open(..) | Part::Close))
            .cloned()
            .collect()
    };
    let first = flow.boundary(0);
    let open = first
        .parts
        .iter()
        .position(|p| matches!(p, Part::Open(..)))
        .map_or(first.parts.len(), |i| i + 1);
    let close = flow
        .end
        .parts
        .iter()
        .rposition(|p| matches!(p, Part::Close))
        .unwrap_or(0);
    Blanks {
        head: inside(&first.parts[open..]),
        head_gap: (first.gap() - before).max(Abs::zero()),
        leaves: out,
        foot: inside(&flow.end.parts[..close]),
        foot_gap: (flow.end.gap() - after).max(Abs::zero()),
        notes: EcoVec::new(),
        cell: None,
        first_break: None,
    }
}

/// A band of hidden content, blank (#634): its cells' flows blank
/// ([`blank_flow`]), and its header bands too, so that it breaks as the band
/// does, and a page that continues its grid starts with the header bands'
/// space, but draws nothing: no boxes, no header rule, and no page breaks
/// that its blocks asked for to report.
fn blank_band(
    band: &Arc<Band>,
    location: Location,
    headers: &mut HashMap<usize, Arc<Band>>,
) -> Arc<Band> {
    let key = Arc::as_ptr(band) as usize;
    if let Some(blank) = headers.get(&key) {
        return blank.clone();
    }
    let cells = band
        .cells
        .iter()
        .map(|cell| BandCell {
            flow: blank_flow(&cell.flow, location),
            top: cell.top,
            bottom: cell.bottom,
            last: cell.last,
            outer: cell.outer,
            corners: cell.corners,
        })
        .collect();
    let mut out = Band {
        cells,
        height: band.height,
        breakable: band.breakable,
        rows: band.rows,
        step: band.step,
        span: band.span,
        header: band.header,
        headers: band
            .headers
            .iter()
            .map(|h| blank_band(h, location, headers))
            .collect(),
        rule: None,
        dropped: EcoVec::new(),
        areas: band.areas.clone(),
        x: band.x,
        width: band.width,
        overflow: Abs::zero(),
        columns: Abs::zero(),
        starts: true,
        others: EcoVec::new(),
        hash: 0,
    };
    let mut hasher = Fx::default();
    out.hash(&mut hasher);
    out.hash = hasher.finish();
    let out = Arc::new(out);
    if band.header {
        headers.insert(key, out.clone());
    }
    out
}

/// The flow of a cell of hidden content, blank: its blank leaves
/// ([`blanks_of`]) without its boxes, the padding and borders inside its
/// own box above the first and below the last, as the cell's flow has them.
fn blank_flow(flow: &Flow, location: Location) -> Flow {
    let width = flow
        .items
        .first()
        .and_then(|item| item.stack.first())
        .map_or(Abs::zero(), |(b, _)| b.content().1);
    let blanks = blanks_of(flow, location);
    let items: Vec<Item> = blanks
        .leaves
        .iter()
        .enumerate()
        .map(|(i, blank)| {
            let mut before = Boundary::default();
            if i == 0 {
                before.parts.extend(blanks.head.iter().cloned());
            } else {
                if blank.solid != Abs::zero() {
                    before.parts.push(Part::Solid(blank.solid));
                }
                before.parts.push(Part::Lead(blank.gap));
                before.penalty = blank.penalty;
                before.spreads = blank.spreads;
                before.soft = blank.soft;
                before.forced = blank.forced;
                before.column = blank.column;
                before.parity = blank.parity;
            }
            Item {
                before,
                leaf: blank.leaf(width, location),
                stack: EcoVec::new(),
                inside: Boundary::default(),
                floats: EcoVec::new(),
                wraps: EcoVec::new(),
                beside: EcoVec::new(),
                clears: false,
                blank: None,
                blank_top: blank.top,
                over: None,
                closed: blank.closed,
                fewest: blank.fewest.clone(),
            }
        })
        .collect();
    let origins = vec![Origin::Empty; items.len()];
    Flow {
        items,
        end: Boundary {
            parts: blanks.foot.iter().cloned().collect(),
            ..Boundary::default()
        },
        origins,
        cells: Vec::new(),
        spaces: EcoVec::new(),
        rooms: EcoVec::new(),
        marks: Vec::new(),
        floats: EcoVec::new(),
        beside: EcoVec::new(),
    }
}

/// The blank leaves of answer space that may break across pages (SPEC
/// §6.3): `height` in slices `spacing` tall, but no taller than the body,
/// `body`, the last what is left, where a break that leaves fewer than two
/// on either side costs [`WIDOW`], as between ruled lines with
/// `rule-breakable: true`. Past [`MAX_RULE_LINES`] slices, the space is
/// cut short.
///
/// Where content lies over the first `above` of it (`display: overlay`),
/// the leaves are the rest of it: the space breaks where it would without
/// the content, at the same costs.
pub(super) fn slices(height: Abs, above: Abs, spacing: Abs, body: Abs) -> Blanks {
    let spacing = spacing.min(body).max(Abs::pt(1.0));
    // A height a whole number of slices tall is that many, not one more.
    let slices = height.to_pt() / spacing.to_pt() - 1e-9;
    let count = (slices.ceil().max(1.0) as usize).min(MAX_RULE_LINES);
    let first = (above.to_pt() / spacing.to_pt() + 1e-9).floor().max(0.0) as usize;
    let leaves = (first..count)
        .map(|i| {
            let below = spacing * i as f64;
            let covered = (above - below).max(Abs::zero());
            let mut penalty = 0.0;
            if (i > 0 || covered > Abs::zero()) && i < 2 {
                penalty += WIDOW;
            }
            if i > 0 && count - i < 2 {
                penalty += WIDOW;
            }
            let slice = if i + 1 == count {
                (height - below).max(Abs::zero()).min(spacing)
            } else {
                spacing
            };
            Blank {
                height: (slice - covered).max(Abs::zero()),
                top: Abs::zero(),
                gap: Abs::zero(),
                solid: Abs::zero(),
                penalty,
                spreads: 0,
                soft: 0.0,
                forced: false,
                column: false,
                parity: None,
                notes: EcoVec::new(),
                band: None,
                master: None,
                item: 0,
                closed: false,
                fewest: EcoVec::new(),
                in_row: (None, None),
                first: None,
            }
        })
        .collect();
    Blanks {
        leaves,
        ..Blanks::default()
    }
}

/// The blank leaves of a hidden block (SPEC §6.3), with what lies above
/// the first and below the last inside the content's box.
#[derive(Default)]
pub(in crate::layout) struct Blanks {
    /// What lies inside the box above the first leaf: padding, borders,
    /// spaces and leading, without the boxes.
    pub(super) head: Vec<Part>,
    /// How tall that is, with the spaces that collapse through the box's
    /// top left out.
    pub(super) head_gap: Abs,
    pub(super) leaves: Vec<Blank>,
    /// What lies inside the box below the last leaf.
    pub(super) foot: Vec<Part>,
    /// How tall that is, with the spaces that collapse through the box's
    /// bottom left out.
    foot_gap: Abs,
    /// For a hidden cell, which is a box as tall as its content, the notes
    /// of the footnotes anchored in the content, blank ([`Note::blank`]).
    pub(super) notes: EcoVec<Arc<Note>>,
    /// For a hidden cell, how tall its content is without its `min-height`,
    /// and its [`BlockObject::first`].
    pub(super) cell: Option<(Abs, Option<Abs>)>,
    /// For a hidden block that names a master, the page break that its
    /// content's first block asks for, with its parity, which its own box
    /// cannot hold (#854).
    pub(super) first_break: Option<Option<bool>>,
}

impl Blanks {
    /// How tall they are, with what lies between them.
    pub(super) fn height(&self) -> Abs {
        let mut sum = self.head_gap + self.foot_gap;
        for (i, b) in self.leaves.iter().enumerate() {
            if i > 0 {
                sum += b.solid + b.gap;
            }
            sum += b.height;
        }
        sum
    }
}
