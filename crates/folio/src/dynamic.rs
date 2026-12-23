//! A dynamic element that its package draws in Office files (SPEC §10.5,
//! D-1641-1), such as a slide's timer, as shapes placed from Folio's layout.
//!
//! Word and PowerPoint take it from the same parts: the boxes its blocks
//! draw (a background, a border), the primitives of its drawing, and the
//! text of its paragraphs, each line of text where layout sets it. In its
//! first state they are one group of shapes ([`Dynamic::drawing`]).
//! PowerPoint takes the parts of the other states too ([`Dynamic::parts`]
//! of a [`Scene`]) and plays what changes between them
//! (`crate::pptx::clock`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use ecow::EcoString;
use folio_component::{Abs, Fragment, FragmentItem, Location, Paint, Point, Value};
use folio_core::layout::resolved::{ResolvedDrawing, ResolvedLabel};
use folio_core::runtime::Scene;
use folio_core::style::Properties;
use folio_core::text::{Collected, TextBlock, TextDrawing, TextFlow, TextObject};
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::shapes::{self, Drawing, Item, Label, Piece, TextAlign, Uncovered};
use folio_syntax::Span;

use crate::office_shapes::{Names, emu, item_shapes, mark_shape, rgba, shape_name};

/// What [`Dynamic::of`] asks of the writer whose file the element is for.
pub(crate) trait Host {
    /// The id of a node and instance in the writer's provenance log.
    fn id(&mut self, span: Span, location: Location) -> ProvenanceId;
    /// The ids of a drawing's primitives and the text of its labels, by
    /// paragraph.
    fn drawing(&mut self, object: &TextObject, drawing: &TextDrawing) -> DrawingParts;
    /// A paragraph's text as runs and formulas; `None` for one that holds
    /// what a text box cannot.
    fn pieces(&mut self, paragraph: usize) -> Option<Vec<Piece>>;
}

/// The ids of a drawing's primitives, by node and instance.
type Ids = HashMap<(Span, Location), ProvenanceId>;
/// The text of labels, by their paragraphs.
type Texts = HashMap<usize, Option<Vec<Piece>>>;
/// What [`Host::drawing`] gives.
pub(crate) type DrawingParts = (Ids, Texts);
/// The drawings of dynamic elements as layout resolved them, by location.
pub(crate) type Drawn = HashMap<Location, Arc<ResolvedDrawing>>;

/// A dynamic element, with what its writer knows of it before layout places it.
#[derive(Debug, Clone)]
pub(crate) struct Dynamic {
    /// Its element's name, which names its shapes.
    pub name: String,
    /// Its description: its text at the start.
    pub alt: String,
    /// Its own provenance.
    pub id: ProvenanceId,
    ids: Ids,
    labels: Texts,
    /// Its blocks by instance: their names and provenance.
    blocks: HashMap<Location, (String, ProvenanceId)>,
    /// The text of its paragraphs, by the block each is the content of.
    texts: HashMap<Location, Text>,
    /// The drawings in its blocks.
    pub drawings: HashSet<Location>,
    /// The inline formulas in its text, which their labels write.
    formulas: HashSet<Location>,
    /// The elements in it that it hides as it starts, by location
    /// ([`folio_core::runtime::hidden_at_start`]).
    hidden: HashSet<Location>,
    /// What it holds that shapes cannot show, which makes it its picture.
    uncovered: Option<Uncovered>,
}

/// A paragraph of a dynamic element outside its drawings.
#[derive(Debug, Clone)]
struct Text {
    pieces: Vec<Piece>,
    /// How far its text stands inside its block's box: left, top, right and
    /// bottom, in EMU.
    padding: [i64; 4],
    align: TextAlign,
}

/// Which part of a dynamic element some of its shapes are, the same in each of its
/// states.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Key {
    /// The `n`th shape that a block's box draws.
    Box(Location, usize),
    /// A block's text.
    Text(Location),
    /// A primitive of a drawing, by its element and classes, and which of
    /// those the state shows it is: a package's drawing is drawn once for
    /// each state, each time as primitives of its own.
    Primitive(Location, EcoString, usize),
}

/// A part of a dynamic element: its shapes, in EMU from the top-left corner of the
/// element's box.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Part {
    pub key: Key,
    /// For a primitive of a drawing, its index in the drawing.
    pub index: usize,
    pub items: Vec<Item>,
}

impl Dynamic {
    /// The element of a block element, from the blocks and paragraphs the
    /// text stage collected in it, with those of `hidden` out of view as it
    /// starts.
    pub(crate) fn of(
        props: &Properties,
        collected: &Collected,
        block: &TextBlock,
        hidden: &HashSet<Location>,
        host: &mut dyn Host,
    ) -> Self {
        let id = host.id(block.span, block.location);
        let mut dynamic = Self {
            name: block.element.name.to_string(),
            alt: String::new(),
            id,
            ids: HashMap::new(),
            labels: HashMap::new(),
            blocks: HashMap::new(),
            texts: HashMap::new(),
            drawings: HashSet::new(),
            formulas: HashSet::new(),
            hidden: hidden.clone(),
            uncovered: None,
        };
        dynamic.block(props, collected, block, host);
        dynamic
    }

    fn block(
        &mut self,
        props: &Properties,
        collected: &Collected,
        block: &TextBlock,
        host: &mut dyn Host,
    ) {
        let id = host.id(block.span, block.location);
        self.blocks
            .entry(block.location)
            .or_insert_with(|| (block.element.to_string(), id));
        if block.table.is_some() {
            self.cannot("a table in it", id);
        }
        if block.backdrop.is_some() {
            self.cannot("a backdrop in it", id);
        }
        if block.part.is_none()
            && collected
                .maths
                .iter()
                .any(|m| m.display && m.location == block.location)
        {
            self.cannot("a display formula in it", id);
        }
        for child in &block.children {
            match child {
                // One in the margin stands outside its box.
                TextFlow::Block(child) if child.margin => {}
                TextFlow::Block(child) => self.block(props, collected, child, host),
                TextFlow::Paragraph(index) => {
                    self.paragraph(props, collected, (block, id), *index, host);
                }
            }
        }
    }

    fn paragraph(
        &mut self,
        props: &Properties,
        collected: &Collected,
        (block, id): (&TextBlock, ProvenanceId),
        index: usize,
        host: &mut dyn Host,
    ) {
        let Some(paragraph) = collected.paragraphs.get(index) else {
            return;
        };
        let blank = |c: char| c.is_whitespace() || c == '\u{fffc}';
        // A paragraph of a drawing alone.
        if let [object] = paragraph.objects.as_slice()
            && let Some(drawing) = object.drawing.as_deref()
            && paragraph.paragraph.text.chars().all(blank)
        {
            let (ids, labels) = host.drawing(object, drawing);
            self.ids.extend(ids);
            self.labels.extend(labels);
            self.drawings.insert(object.location);
            if !self.hidden.contains(&object.location) && !self.hidden.contains(&block.location) {
                self.say(drawing.alt.as_deref().unwrap_or(""));
            }
            return;
        }
        if paragraph.objects.is_empty() && paragraph.paragraph.text.chars().all(blank) {
            return;
        }
        if !self.hidden.contains(&block.location) {
            self.say(&paragraph.paragraph.text);
        }
        let formulas = paragraph.objects.iter().filter(|o| o.math.is_some());
        self.formulas.extend(formulas.map(|o| o.location));
        if !paragraph.boxes.is_empty() {
            self.cannot("the box of an inline element in its text", id);
        }
        let Some(pieces) = host.pieces(index) else {
            self.cannot("text holding an image", id);
            return;
        };
        let boxed = folio_core::layout::BlockBox::for_office(&block.style, props, block.span);
        let side = |border: &Option<folio_component::Stroke>, padding| {
            emu(padding) + border.as_ref().map_or(0, |s| emu(s.thickness))
        };
        let (b, p) = (&boxed.border, &boxed.padding);
        let text = Text {
            pieces,
            padding: [
                side(&b.left, p.left),
                side(&b.top, p.top),
                side(&b.right, p.right),
                side(&b.bottom, p.bottom),
            ],
            align: match block.style.value(props, props.builtin("align")) {
                Some(Value::Keyword(k)) if k.as_str() == "center" => TextAlign::Center,
                Some(Value::Keyword(k)) if matches!(k.as_str(), "end" | "right") => TextAlign::End,
                _ => TextAlign::Start,
            },
        };
        // Two texts of one box, such as an element's own and its part's,
        // which its box does not tell apart.
        if self.texts.insert(block.location, text).is_some() {
            self.cannot("a block with several texts in it", id);
        }
    }

    fn say(&mut self, text: &str) {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if !text.is_empty() {
            if !self.alt.is_empty() {
                self.alt.push_str(". ");
            }
            self.alt.push_str(&text);
        }
    }

    fn cannot(&mut self, reason: &str, provenance: ProvenanceId) {
        self.uncovered.get_or_insert_with(|| Uncovered {
            reason: reason.into(),
            provenance,
        });
    }

    /// Its parts, back to front, from its laid-out box: as it starts, or in
    /// a scene, its drawings then those the scene has and its boxes those the
    /// scene repainted. A primitive the state does not show has no part.
    pub(crate) fn parts(
        &self,
        fragment: &Fragment,
        drawn: &Drawn,
        scene: Option<&Scene>,
    ) -> Vec<Part> {
        let mut walk = Walk {
            dynamic: self,
            plain: fragment,
            drawn,
            scene,
            boxes: HashMap::new(),
            parts: Vec::new(),
        };
        let fragment = scene.map_or(fragment, |s| &s.fragment);
        walk.group(fragment, Point::zero(), Location::DETACHED, &mut None);
        walk.parts
    }

    /// Its start state as one group of shapes in its laid-out box; an error,
    /// for the export report, where shapes cannot show it.
    pub(crate) fn drawing(
        &self,
        fragment: &Fragment,
        drawn: &Drawn,
    ) -> Result<Drawing, shapes::Fallback> {
        let fallback = |uncovered| shapes::Fallback {
            element: self.name.clone(),
            uncovered,
        };
        if let Some(uncovered) = &self.uncovered {
            return Err(fallback(uncovered.clone()));
        }
        let parts = self.parts(fragment, drawn, None);
        // Each slice of a text has only some of its lines.
        let mut texts = HashSet::new();
        if parts
            .iter()
            .any(|p| matches!(&p.key, Key::Text(at) if !texts.insert(*at)))
        {
            return Err(fallback(Uncovered {
                reason: "a text that goes on to the next page".into(),
                provenance: self.id,
            }));
        }
        let drawing = self.grouped(fragment, parts.into_iter().flat_map(|p| p.items).collect());
        match shapes::coverage(&drawing) {
            Ok(()) => Ok(drawing),
            Err(uncovered) => Err(fallback(uncovered)),
        }
    }

    /// [`Self::drawing`] with a frame that shows nothing, as large as the
    /// box, behind its shapes: the group stands in a line of text, and an
    /// application that takes a group's size from its shapes keeps their
    /// places.
    pub(crate) fn framed(
        &self,
        fragment: &Fragment,
        drawn: &Drawn,
    ) -> Result<Drawing, shapes::Fallback> {
        let mut drawing = self.drawing(fragment, drawn)?;
        // Room at both sides of a line of its own, which not every
        // application keeps whole where the reader's font is wider.
        let width = drawing.width;
        for item in &mut drawing.items {
            if let Item::Label(label) = item
                && label.align != TextAlign::Start
                && !label.wraps
            {
                // Within the frame, with the room the writer gives it too
                // (half its line's height), or an application that takes
                // the group's size from its shapes would squeeze them.
                let left = label.at.0 - label.height / 2;
                let right = width - label.at.0 - label.width - label.height / 2;
                let free = match label.align {
                    TextAlign::End => left / 2,
                    _ => left.min(right),
                };
                let room = (label.width / 2).min(free).max(0);
                label.at.0 -= match label.align {
                    TextAlign::End => 2 * room,
                    _ => room,
                };
                label.width += 2 * room;
            }
        }
        let frame = shapes::Shape {
            name: "frame".into(),
            geometry: shapes::Geometry::Preset {
                kind: shapes::Preset::Rect,
                at: (0, 0),
                width: drawing.width,
                height: drawing.height,
            },
            fill: None,
            line: None,
            text: None,
            provenance: self.id,
        };
        drawing.items.insert(0, Item::Shape(frame));
        Ok(drawing)
    }

    /// Some of its shapes as a group the size of its laid-out box.
    pub(crate) fn grouped(&self, fragment: &Fragment, items: Vec<Item>) -> Drawing {
        Drawing {
            width: emu(fragment.size.width),
            height: emu(fragment.size.height),
            name: format!("Folio: {}", self.name),
            alt: self.alt.clone(),
            items,
            provenance: self.id,
        }
    }
}

/// A walk of a dynamic element's laid-out box.
struct Walk<'a> {
    dynamic: &'a Dynamic,
    /// Its box as laid out.
    plain: &'a Fragment,
    drawn: &'a Drawn,
    scene: Option<&'a Scene>,
    /// How many shapes each block's box has drawn.
    boxes: HashMap<Location, usize>,
    parts: Vec<Part>,
}

/// The lines of a block's text on its box, in points: how far it reaches
/// along them, and their baselines, each with the reach of the largest run
/// on it, whose baseline it is.
#[derive(Default)]
struct Lines {
    x: Option<(f64, f64)>,
    baselines: Vec<(f64, f64)>,
}

impl Lines {
    /// Takes in what is `width` wide at `x`, on a baseline at `y`: another
    /// line where none is within `reach` of it, in points.
    fn take(&mut self, x: Abs, width: Abs, y: Abs, reach: f64) {
        let (x0, x1) = (x.to_pt(), (x + width).to_pt());
        let (a, b) = self.x.unwrap_or((x0, x1));
        self.x = Some((a.min(x0), b.max(x1)));
        let y = y.to_pt();
        // A raised run at the line's start comes before the line's own.
        let on = |(b, r): &&mut (f64, f64)| (*b - y).abs() < reach.max(*r);
        match self.baselines.iter_mut().find(on) {
            Some(line) if reach > line.1 => *line = (y, reach),
            Some(_) => {}
            None => self.baselines.push((y, reach)),
        }
    }
}

impl Walk<'_> {
    /// Whether the state hides an element, by its instance.
    fn hidden(&self, location: Location) -> bool {
        match self.scene {
            Some(scene) => scene.hidden.contains(&location),
            None => self.dynamic.hidden.contains(&location),
        }
    }

    /// Walks a group at `at`, of the instance `around` where it names none.
    /// `lines` are those of the text whose block holds it.
    fn group(
        &mut self,
        fragment: &Fragment,
        at: Point,
        around: Location,
        lines: &mut Option<Lines>,
    ) {
        let own = match fragment.location() {
            Location::DETACHED => around,
            own => own,
        };
        if self.hidden(own) {
            return;
        }
        // The box of a drawing is the innermost of its instance, as the block
        // around it may share it.
        if self.dynamic.drawings.contains(&own) && !holds(fragment, own) {
            self.primitives(own, at);
            return;
        }
        let text = (own != around)
            .then(|| self.dynamic.texts.get(&own))
            .flatten();
        let mut inner = text.map(|_| Lines::default());
        let lines = if text.is_some() { &mut inner } else { lines };
        for (pos, item) in &fragment.items {
            let pos = at + *pos;
            match item {
                // A formula in the text, whose rules are the label's.
                FragmentItem::Group(group) if self.dynamic.formulas.contains(&group.location()) => {
                    if let Some(lines) = lines {
                        let y = pos.y + group.first_baseline;
                        let reach = group.size.height.to_pt() * 0.6;
                        lines.take(pos.x, group.size.width, y, reach);
                    }
                }
                FragmentItem::Group(group) => self.group(group, pos, own, lines),
                FragmentItem::Shape { shape, .. } => {
                    let nth = self.boxes.entry(own).or_insert(0);
                    let key = Key::Box(own, *nth);
                    *nth += 1;
                    let (name, id) = match self.dynamic.blocks.get(&own) {
                        Some((name, id)) => (name.clone(), *id),
                        None => (self.dynamic.name.clone(), self.dynamic.id),
                    };
                    let made =
                        mark_shape(shape, name, id, &|p| (emu(pos.x + p.x), emu(pos.y + p.y)));
                    if let Some(made) = made {
                        self.parts.push(Part {
                            key,
                            index: 0,
                            items: vec![Item::Shape(made)],
                        });
                    }
                }
                FragmentItem::Text(run) => {
                    if let Some(lines) = lines {
                        // A raised run is on the line it is raised from.
                        lines.take(pos.x, run.width(), pos.y, run.size.to_pt() * 0.6);
                    }
                }
                _ => {}
            }
        }
        if let Some(text) = text
            && let Some(lines) = inner
            && let Some((x0, x1)) = lines.x
        {
            let [left, top, right, bottom] = text.padding;
            let (x, y) = (emu(at.x), emu(at.y));
            let (width, height) = (emu(fragment.size.width), emu(fragment.size.height));
            // A line of its own as wide as it is; several break in the
            // width layout gave them.
            let wraps = lines.baselines.len() > 1;
            let (x, width) = match wraps {
                true => (x + left, width - left - right),
                false => {
                    let pt = |v: f64| emu(Abs::pt(v));
                    (pt(x0), pt(x1) - pt(x0))
                }
            };
            let mut pieces = text.pieces.clone();
            if self.scene.is_some()
                && let Some(plain) = find(self.plain, own)
            {
                recolour(&mut pieces, paint(&plain.items), paint(&fragment.items));
            }
            let (name, id) = &self.dynamic.blocks[&own];
            self.parts.push(Part {
                key: Key::Text(own),
                index: 0,
                items: vec![Item::Label(Label {
                    name: format!("{name} text"),
                    at: (x, y + top),
                    width: width.max(1),
                    height: (height - top - bottom).max(1),
                    pieces,
                    wraps,
                    align: text.align,
                    turns: 0,
                    baseline: match lines.baselines.as_slice() {
                        [(line, _)] => emu(Abs::pt(*line)) - y - top,
                        _ => 0,
                    },
                    pitch: 0,
                    stands: shapes::Stands::Beside,
                    provenance: *id,
                })],
            });
        }
    }

    /// The primitives of a drawing whose box stands at `at`.
    fn primitives(&mut self, of: Location, at: Point) {
        let Some(plain) = self.drawn.get(&of) else {
            return;
        };
        let scene = self.scene.and_then(|s| s.drawings.get(&of));
        // Its labels name the paragraphs of the build whose text the shapes
        // write, in the same order.
        let again = scene.map(|scene| {
            let mut drawing = scene.drawing.clone();
            for (label, plain) in drawing
                .labels
                .make_mut()
                .iter_mut()
                .zip(plain.labels.iter())
            {
                label.paragraph = plain.paragraph;
            }
            drawing
        });
        let texts: HashMap<usize, &EcoString> = scene
            .into_iter()
            .flat_map(|s| &s.texts)
            .filter_map(|(i, text)| Some((plain.labels.get(*i)?.paragraph, text)))
            .collect();
        let drawing = again.as_ref().unwrap_or(plain);
        let shift = scene.map_or(Point::zero(), |s| s.shift);
        // A drawing's points are from the start of its baseline, at the foot
        // of its box as laid out.
        let origin = Point::new(at.x + shift.x, at.y + shift.y + plain.size.height);
        let dynamic = self.dynamic;
        let mut id = |span, location| {
            dynamic
                .ids
                .get(&(span, location))
                .copied()
                .unwrap_or(dynamic.id)
        };
        let mut label = |label: &ResolvedLabel| {
            let mut pieces = dynamic.labels.get(&label.paragraph).cloned().flatten()?;
            if let Some(text) = texts.get(&label.paragraph) {
                // Its text alone changes, in the look it starts in.
                pieces.truncate(1);
                match pieces.first_mut() {
                    Some(Piece::Run { text: old, .. }) => *old = text.to_string(),
                    _ => return None,
                }
            }
            // In the colour of its state.
            if scene.is_some()
                && let Some(was) = plain.labels.iter().find(|l| l.paragraph == label.paragraph)
            {
                recolour(&mut pieces, paint(&was.items), paint(&label.items));
            }
            Some(pieces)
        };
        let mut names = Names {
            id: &mut id,
            label: &mut label,
        };
        let place = |p: Point| (emu(p.x + origin.x), emu(p.y + origin.y));
        let mut seen: HashMap<EcoString, usize> = HashMap::new();
        for (index, item) in drawing.items.iter().enumerate() {
            if self.hidden(item.provenance.location) {
                continue;
            }
            let mut items = item_shapes(drawing, index, &place, &mut names);
            if items.is_empty() {
                continue;
            }
            // Set about the middle of their places, so that a font in the
            // place of one the reader lacks stays centred in the drawing.
            for item in &mut items {
                if let Item::Label(label) = item {
                    label.align = TextAlign::Center;
                }
            }
            let name = EcoString::from(shape_name(item));
            let nth = seen.entry(name.clone()).or_insert(0);
            self.parts.push(Part {
                key: Key::Primitive(of, name, *nth),
                index,
                items,
            });
            *nth += 1;
        }
    }
}

/// Whether a group inside `fragment` is of the instance `location`.
fn holds(fragment: &Fragment, location: Location) -> bool {
    fragment.items.iter().any(|(_, item)| match item {
        FragmentItem::Group(group) => group.location() == location || holds(group, location),
        _ => false,
    })
}

/// The outermost group of the instance `location` inside `fragment`.
fn find(fragment: &Fragment, location: Location) -> Option<&Fragment> {
    if fragment.location() == location {
        return Some(fragment);
    }
    fragment.items.iter().find_map(|(_, item)| match item {
        FragmentItem::Group(group) => find(group, location),
        _ => None,
    })
}

/// The paint of the first glyphs of some items.
fn paint(items: &[(Point, FragmentItem)]) -> Option<&Paint> {
    items.iter().find_map(|(_, item)| match item {
        FragmentItem::Text(run) => Some(&run.fill),
        FragmentItem::Group(group) => paint(&group.items),
        _ => None,
    })
}

/// Paints the text that is in the colour `was` in the colour `is`.
fn recolour(pieces: &mut [Piece], was: Option<&Paint>, is: Option<&Paint>) {
    let (Some(was), Some(is)) = (was, is) else {
        return;
    };
    let (was, is) = (rgba(was).rgb, rgba(is).rgb);
    for piece in pieces {
        let (Piece::Run { look, .. } | Piece::Math { look, .. }) = piece;
        if look.color == was {
            look.color = is;
        }
    }
}
