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
//!   table style, images pictures, both placed in the slide's body area.
//!   Text outside a placeholder is formatted directly, in the theme's
//!   fonts where it uses them.
//! - **Theme**: the master's title and body fonts are the theme's heading
//!   and body fonts.
//!
//! The text is the text stage's ([`collect_text`]): generated text, such
//! as numbers and references, is in it, and list markers become
//! PowerPoint's own bullets and numbers.

use std::collections::HashMap;

use ecow::{EcoString, eco_format};
use folio_component::{Abs, ImageFormat, Location, Value};
use folio_core::db::{Build, Db};
use folio_core::diag::{self, Diagnostic};
use folio_core::eval::{Content, Element, Node};
use folio_core::pipeline::slides::{Slide, SlideLayout, SlideMaster, Slides};
use folio_core::pipeline::{resolution, selected_root, sequence, step_styled};
use folio_core::resolve::Resolution;
use folio_core::style::{ComputedStyle, DeclValue, Properties, Styled, compute};
use folio_core::text::{
    Collected, CollectedParagraph, TableRole, TextBlock, TextFlow, collect_text,
};
use folio_ooxml::deck::{
    Bullet, Color, Deck, DeckPicture, DeckRun, DeckSlide, FontRef, Frame, Layout,
    LayoutPlaceholder, Master, Paragraph, PlaceholderKind, Shape, Table, TableCell, TextBody,
    TextStyle,
};
use folio_ooxml::media::Image;
use folio_ooxml::provenance::ProvenanceId;
use folio_ooxml::theme::{FontSlot, Rgb, Theme};
use folio_syntax::Span;

/// EMU per point.
const EMU_PER_PT: f64 = 12_700.0;

/// A deck and the element instance each provenance id names.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Made {
    pub deck: Deck,
    /// Each [`ProvenanceId`]'s source node and element instance.
    pub provenance: Vec<(Span, Location)>,
}

fn emu(abs: Abs) -> i64 {
    (abs.to_pt() * EMU_PER_PT).round() as i64
}

/// Makes the deck of a build of the PPTX target, or `None` when the
/// document could not be styled.
pub(crate) fn deck(db: &dyn Db, build: Build<'_>) -> Option<Made> {
    let sequenced = sequence(db, build).as_ref()?;
    let styled = step_styled(db, build)?;
    let collected = collect_text(db, build).as_ref()?;
    let resolution = resolution(db, build)?;
    let root = selected_root(db, build)?;
    let props = &*styled.properties;
    let sheet = &styled.slides;

    let mut cx = Cx {
        db,
        props,
        collected,
        resolution,
        provenance: Vec::new(),
        warned: Default::default(),
        blocks: HashMap::new(),
        skip: Default::default(),
        pictures: Default::default(),
        pending: None,
    };
    index_blocks(&collected.root, &mut cx.blocks);

    let root_size = match styled.root.style.value(props, props.builtin("font-size")) {
        Some(Value::Length(size)) => *size,
        _ => Abs::pt(11.0),
    };
    let slides: Slides = match &sequenced.slides {
        Some(slides) => (**slides).clone(),
        None => {
            // Nothing starts a slide: the whole document is one slide.
            diag::report(
                db,
                Diagnostic::warning(
                    styled.root.span,
                    "nothing in this document starts a slide, so the presentation has one slide",
                )
                .with_hint(
                    "split the document into slides with `#slide[..]` or a `slide-break` rule \
                     on `doc` (SPEC §11.3)",
                ),
            );
            one_slide(collected)
        }
    };
    let size = (emu(slides.size.width), emu(slides.size.height));

    // The master's text styles and the theme's fonts.
    let base = run_style(props, &styled.root.style);
    let master_decl = sheet.master();
    let (title_style, body_style) = match master_decl {
        Some(master) => (
            placeholder_style(props, master, "title", root_size),
            placeholder_style(props, master, "body", root_size),
        ),
        None => (TextStyle::default(), TextStyle::default()),
    };
    let mut theme = Theme::default();
    let minor = family(&body_style).or_else(|| family(&base));
    let major = family(&title_style).or_else(|| minor.clone());
    if let Some(minor) = &minor {
        theme.set_font(FontSlot::Minor, minor);
    }
    if let Some(major) = &major {
        theme.set_font(FontSlot::Major, major);
    }
    theme.name = master_decl
        .map(|m| m.name.to_string())
        .unwrap_or_else(|| "Folio".to_owned());
    let fonts = ThemeFonts {
        major: theme.font(FontSlot::Major).to_owned(),
        minor: theme.font(FontSlot::Minor).to_owned(),
    };
    // The master's styles as the writer reads them: the body's from the
    // document's own style where the master says nothing, as the body
    // placeholder styles the document (§11.3).
    let body_master = fonts.refer(&merge(&body_style, &base));
    let title_master = fonts.refer(&merge(&title_style, &body_master_plain(&base)));
    let master = Master {
        name: master_decl
            .map(|m| m.name.to_string())
            .unwrap_or_else(|| "Folio".to_owned()),
        background: master_decl.and_then(|m| background(props, m, root_size)),
        title: title_master.clone(),
        body: body_master.clone(),
    };

    // The layouts, by name, the last definition of each name winning.
    let (layouts, layout_index) = layouts(&sheet.layouts, size);

    let mut deck_slides = Vec::with_capacity(slides.slides.len());
    for slide in &slides.slides {
        // A slide that holds nothing, such as the one before a document's
        // first slide break when nothing stands there, is no slide, as it
        // is no page of the PDF slides.
        if slide.blocks.is_empty() && slide.title.is_none() && slide.pictures.is_empty() {
            continue;
        }
        let layout = slide
            .layout
            .as_ref()
            .and_then(|name| layout_index.get(name).copied())
            .unwrap_or(0);
        let deck_layout = layouts.get(layout);
        let mut out = DeckSlide::new(layout);
        let body_frame = deck_layout
            .and_then(|l| l.frame(&PlaceholderKind::Body))
            .unwrap_or_else(|| default_body(size));
        let mut free = Vec::new();

        cx.skip.clear();
        cx.pictures.clear();
        // The title.
        if let Some(title) = slide.title
            && let Some(block) = cx.blocks.get(&title).copied()
        {
            let mut body = TextBody::default();
            cx.block(block, &title_master, &fonts, 0, &mut body, &mut free, false);
            out.title = Some(body);
        }
        // Pictures: into the layout's picture placeholders, or placed
        // with the slide's other content where it has none.
        let placeholders = deck_layout.map_or(0, |l| {
            l.placeholders
                .iter()
                .filter(|p| p.kind == PlaceholderKind::Picture)
                .count()
        });
        for location in &slide.pictures {
            if let Some(block) = cx.blocks.get(location).copied() {
                let mut pictures = Vec::new();
                cx.images(block, &mut pictures);
                for picture in pictures {
                    if out.pictures.len() < placeholders {
                        out.pictures.push((picture, body_frame));
                    } else {
                        free.push(Free::Picture(picture));
                    }
                }
            }
        }
        // The body: every other block of the slide.
        let mut body = TextBody::default();
        cx.skip = slide.title.iter().chain(&slide.pictures).copied().collect();
        cx.pictures = slide.pictures.iter().copied().collect();
        for location in &slide.blocks {
            if let Some(block) = cx.blocks.get(location).copied() {
                cx.block(block, &body_master, &fonts, 0, &mut body, &mut free, true);
            }
        }
        if !body.is_empty() {
            out.body = Some(body);
        }
        // Speaker notes: plain text of the selected tree, which keeps them.
        let mut notes = TextBody::default();
        for location in &slide.notes {
            if let Some(element) = find_element(root, *location) {
                let id = cx.id(element.span, element.location);
                let mut text = String::new();
                plain_text(element, &mut text);
                let text = text.trim();
                if !text.is_empty() {
                    notes.paragraphs.push(Paragraph::new(vec![DeckRun {
                        text: text.to_owned(),
                        style: TextStyle::default(),
                        provenance: id,
                    }]));
                }
            }
        }
        if !notes.is_empty() {
            out.notes = Some(notes);
        }
        place(&mut out, free, body_frame);
        deck_slides.push(out);
    }

    let language = lang(db, build, styled, props);
    Some(Made {
        deck: Deck {
            theme,
            language,
            size,
            master,
            layouts,
            slides: deck_slides,
        },
        provenance: cx.provenance,
    })
}

/// The base style with only its font: what a title inherits from the body
/// beside its own placeholder's style.
fn body_master_plain(base: &TextStyle) -> TextStyle {
    TextStyle {
        font: base.font.clone(),
        color: base.color,
        ..TextStyle::default()
    }
}

/// The language of the document's text: the root's `lang`, else the
/// manifest's.
fn lang(db: &dyn Db, build: Build<'_>, styled: &Styled, props: &Properties) -> String {
    if let Some(Value::Str(lang)) = styled.root.style.value(props, props.builtin("lang")) {
        return lang.to_string();
    }
    build.project(db).manifest(db).project.lang.v.to_string()
}

/// The theme's fonts, which runs in them refer to by slot.
struct ThemeFonts {
    major: String,
    minor: String,
}

impl ThemeFonts {
    fn refer(&self, style: &TextStyle) -> TextStyle {
        let mut style = style.clone();
        if let Some(FontRef::Family(family)) = &style.font {
            if *family == self.minor {
                style.font = Some(FontRef::Minor);
            } else if *family == self.major {
                style.font = Some(FontRef::Major);
            }
        }
        style
    }
}

fn family(style: &TextStyle) -> Option<String> {
    match &style.font {
        Some(FontRef::Family(family)) => Some(family.clone()),
        _ => None,
    }
}

/// `over` where it says something, else `base`.
fn merge(over: &TextStyle, base: &TextStyle) -> TextStyle {
    TextStyle {
        font: over.font.clone().or_else(|| base.font.clone()),
        size: over.size.or(base.size),
        color: over.color.or(base.color),
        bold: over.bold.or(base.bold),
        italic: over.italic.or(base.italic),
    }
}

/// What `style` says that `base` does not.
fn diff(style: &TextStyle, base: &TextStyle) -> TextStyle {
    TextStyle {
        font: (style.font != base.font)
            .then(|| style.font.clone())
            .flatten(),
        size: (style.size != base.size).then_some(style.size).flatten(),
        color: (style.color != base.color).then_some(style.color).flatten(),
        bold: (style.bold.unwrap_or(false) != base.bold.unwrap_or(false))
            .then_some(style.bold)
            .flatten(),
        italic: (style.italic.unwrap_or(false) != base.italic.unwrap_or(false))
            .then_some(style.italic)
            .flatten(),
    }
}

/// The formatting a computed style gives text.
fn run_style(props: &Properties, style: &ComputedStyle) -> TextStyle {
    let value = |name: &str| style.value(props, props.builtin(name));
    values_style(&|name| value(name).cloned())
}

/// The formatting of text that a lookup of property values gives.
fn values_style(value: &dyn Fn(&str) -> Option<Value>) -> TextStyle {
    let font = match value("font") {
        Some(Value::Array(families)) => families.iter().find_map(|f| match f {
            Value::Str(s) => Some(FontRef::Family(s.to_string())),
            _ => None,
        }),
        Some(Value::Str(s)) => Some(FontRef::Family(s.to_string())),
        _ => None,
    };
    let size = match value("font-size") {
        Some(Value::Length(size)) => {
            Some((size.to_pt() * 100.0).round().clamp(100.0, 400_000.0) as u32)
        }
        _ => None,
    };
    let color = match value("color") {
        Some(Value::Color(c)) => Some(Color::Rgb(Rgb(c.r, c.g, c.b))),
        _ => None,
    };
    let bold = match value("font-weight") {
        Some(Value::Int(weight)) => Some(weight >= 600),
        Some(Value::Keyword(k)) => Some(k.as_str() == "bold"),
        _ => None,
    };
    let italic = match value("font-style") {
        Some(Value::Keyword(k)) => Some(matches!(k.as_str(), "italic" | "oblique")),
        _ => None,
    };
    TextStyle {
        font,
        size,
        color,
        bold,
        italic,
    }
}

/// The values of a placeholder's declarations, computed at the document's
/// font size.
fn placeholder_style(props: &Properties, master: &SlideMaster, name: &str, size: Abs) -> TextStyle {
    let Some(placeholder) = master.placeholder(name) else {
        return TextStyle::default();
    };
    let values: HashMap<String, Value> = placeholder
        .declarations
        .iter()
        .filter_map(|decl| match &decl.value {
            DeclValue::Value(declared) => compute(declared, size)
                .ok()
                .map(|v| (props.get(decl.prop).name.name.to_string(), v)),
            DeclValue::Template(_) => None,
        })
        .collect();
    values_style(&|name| values.get(name).cloned())
}

/// The master's `background`, where it is a colour.
fn background(props: &Properties, master: &SlideMaster, size: Abs) -> Option<Color> {
    master.declarations.iter().rev().find_map(|decl| {
        if props.get(decl.prop).name.name.as_str() != "background" {
            return None;
        }
        match &decl.value {
            DeclValue::Value(declared) => match compute(declared, size).ok()? {
                Value::Color(c) => Some(Color::Rgb(Rgb(c.r, c.g, c.b))),
                _ => None,
            },
            DeclValue::Template(_) => None,
        }
    })
}

/// The body area of a slide whose layout gives none: PowerPoint's.
fn default_body(size: (i64, i64)) -> Frame {
    Deck {
        size,
        ..Deck::default()
    }
    .default_frame(&PlaceholderKind::Body)
}

/// The deck's layouts from the stylesheets', the last definition of each
/// name winning, in the order each name first appears, and where each
/// name is.
fn layouts(sheet: &[SlideLayout], size: (i64, i64)) -> (Vec<Layout>, HashMap<EcoString, usize>) {
    let mut index: HashMap<EcoString, usize> = HashMap::new();
    let mut out: Vec<Layout> = Vec::new();
    for layout in sheet {
        let placeholders = layout
            .areas
            .iter()
            .map(|area| {
                let fraction = |s: f64, side: i64| (s * side as f64).round() as i64;
                LayoutPlaceholder {
                    kind: match area.name.as_str() {
                        "title" => PlaceholderKind::Title,
                        "body" => PlaceholderKind::Body,
                        "picture" => PlaceholderKind::Picture,
                        other => PlaceholderKind::Other(other.to_owned()),
                    },
                    frame: Frame {
                        x: fraction(area.x.get(), size.0),
                        y: fraction(area.y.get(), size.1),
                        width: fraction(area.width.get(), size.0),
                        height: fraction(area.height.get(), size.1),
                    },
                }
            })
            .collect();
        let made = Layout {
            name: layout.name.to_string(),
            placeholders,
        };
        match index.get(&layout.name) {
            Some(&i) => out[i] = made,
            None => {
                index.insert(layout.name.clone(), out.len());
                out.push(made);
            }
        }
    }
    (out, index)
}

/// The slides of a document that nothing splits: one, of every top-level
/// block.
fn one_slide(collected: &Collected) -> Slides {
    let blocks = collected
        .root
        .children
        .iter()
        .filter_map(|child| match child {
            TextFlow::Block(block) => Some(block.location),
            TextFlow::Paragraph(_) => None,
        })
        .collect();
    Slides {
        master: None,
        size: folio_core::pipeline::slides::DEFAULT_SLIDE_SIZE,
        slides: [Slide {
            start: collected.root.location,
            span: collected.root.span,
            element: false,
            blocks,
            layout: None,
            title: None,
            pictures: Default::default(),
            notes: Default::default(),
            steps: 1,
        }]
        .into_iter()
        .collect(),
    }
}

/// Indexes every element's own block (not its parts') by its location.
fn index_blocks<'a>(block: &'a TextBlock, index: &mut HashMap<Location, &'a TextBlock>) {
    if block.part.is_none() {
        index.entry(block.location).or_insert(block);
    }
    for child in &block.children {
        if let TextFlow::Block(child) = child {
            index_blocks(child, index);
        }
    }
}

/// The element of a location in a document tree.
fn find_element(element: &Element, location: Location) -> Option<&Element> {
    if element.location == location {
        return Some(element);
    }
    for (_, value) in element.fields.iter() {
        if let Some(found) = find_in_value(value, location) {
            return Some(found);
        }
    }
    None
}

fn find_in_value(value: &folio_core::eval::Value, location: Location) -> Option<&Element> {
    match value {
        folio_core::eval::Value::Content(content) => find_in_content(content, location),
        folio_core::eval::Value::Array(items) => {
            items.iter().find_map(|v| find_in_value(v, location))
        }
        _ => None,
    }
}

fn find_in_content(content: &Content, location: Location) -> Option<&Element> {
    content.nodes().iter().find_map(|node| match node {
        Node::Element(element) => find_element(element, location),
        _ => None,
    })
}

/// The text of an element's content, with spaces and line breaks, for
/// speaker notes.
fn plain_text(element: &Element, out: &mut String) {
    for (_, value) in element.fields.iter() {
        plain_value(value, out);
    }
}

fn plain_value(value: &folio_core::eval::Value, out: &mut String) {
    match value {
        folio_core::eval::Value::Content(content) => {
            for node in content.nodes() {
                match node {
                    Node::Text { text, .. } => out.push_str(text),
                    Node::Space(_) => out.push(' '),
                    Node::Linebreak(_) => out.push('\n'),
                    Node::Parbreak(_) => out.push('\n'),
                    Node::Quote { double, .. } => out.push(if *double { '"' } else { '\'' }),
                    Node::Element(element) => plain_text(element, out),
                    _ => {}
                }
            }
        }
        folio_core::eval::Value::Array(items) => items.iter().for_each(|v| plain_value(v, out)),
        _ => {}
    }
}

/// What making a deck reads and gathers.
struct Cx<'a> {
    db: &'a dyn Db,
    props: &'a Properties,
    collected: &'a Collected,
    resolution: &'a Resolution,
    provenance: Vec<(Span, Location)>,
    warned: std::collections::HashSet<&'static str>,
    blocks: HashMap<Location, &'a TextBlock>,
    /// The blocks the body leaves out: the slide's title and pictures,
    /// which have places of their own. A picture's parts, such as its
    /// caption, stay in the body.
    skip: std::collections::HashSet<Location>,
    /// The slide's pictures, whose parts the body keeps.
    pictures: std::collections::HashSet<Location>,
    /// The marker of a list item that waits for the item's first
    /// paragraph: the bullet, the item's level and the marker's text.
    pending: Option<(Bullet, u8, Option<EcoString>)>,
}

/// Content of a slide that goes in no placeholder: placed after the text.
enum Free {
    Table(Table),
    Picture(DeckPicture),
}

impl<'a> Cx<'a> {
    fn id(&mut self, span: Span, location: Location) -> ProvenanceId {
        self.provenance.push((span, location));
        ProvenanceId(self.provenance.len() as u32 - 1)
    }

    fn warn_once(&mut self, key: &'static str, span: Span, message: EcoString) {
        if self.warned.insert(key) {
            diag::report(self.db, Diagnostic::warning(span, message));
        }
    }

    /// The paragraphs of a block, at a list depth, into a text body;
    /// tables and images into `free`.
    #[allow(clippy::too_many_arguments)]
    fn block(
        &mut self,
        block: &'a TextBlock,
        base: &TextStyle,
        fonts: &ThemeFonts,
        depth: u8,
        body: &mut TextBody,
        free: &mut Vec<Free>,
        lists: bool,
    ) {
        if let Some(TableRole::Grid { header_rows }) = &block.table {
            let table = self.table(block, *header_rows, fonts);
            free.push(Free::Table(table));
            return;
        }
        if block.part.is_none() && self.skip.contains(&block.location) {
            if self.pictures.contains(&block.location) {
                for child in &block.children {
                    if let TextFlow::Block(part) = child
                        && part.part.is_some()
                    {
                        self.block(part, base, fonts, depth, body, free, lists);
                    }
                }
            }
            return;
        }
        let element = block.element.name.as_str();
        let item = block.part.is_none()
            && lists
            && matches!(element, "list-item" | "enum-item" | "term-item");
        if item {
            // The item's first paragraph, wherever it is in the item, takes
            // its marker as PowerPoint's bullet or number.
            let bullet = match element {
                "enum-item" => Bullet::Number(self.number(block)),
                "list-item" => Bullet::Inherit,
                _ => Bullet::None,
            };
            let marker = self
                .resolution
                .marker(block.location)
                .filter(|m| m.part.is_none())
                .map(|m| m.text.clone());
            self.pending = Some((bullet, depth, marker));
        }
        let child_depth = if item { depth + 1 } else { depth };
        for child in &block.children {
            match child {
                TextFlow::Paragraph(index) => {
                    let paragraph = &self.collected.paragraphs[*index];
                    let (bullet, level, strip) = match self.pending.take() {
                        Some((bullet, level, marker)) => (bullet, level, marker),
                        // Prose, or a later paragraph of an item: unmarked.
                        None => (Bullet::None, 0, None),
                    };
                    let runs = self.runs(paragraph, base, fonts, strip.as_deref(), free);
                    if !runs.is_empty() || bullet != Bullet::None {
                        body.paragraphs.push(Paragraph {
                            runs,
                            level,
                            bullet,
                            align: None,
                        });
                    }
                }
                TextFlow::Block(child) => {
                    self.block(child, base, fonts, child_depth, body, free, lists);
                }
            }
        }
        if item {
            // An item without a paragraph leaves no marker waiting.
            self.pending = None;
        }
        // A display formula of the block, as its reading.
        if let Some(math) = self
            .collected
            .maths
            .iter()
            .find(|m| m.display && m.location == block.location && block.part.is_none())
        {
            let id = self.id(math.span, math.location);
            self.warn_once(
                "display-math",
                math.span,
                "PowerPoint gets display formulas as their reading until it gets editable \
                 equations"
                    .into(),
            );
            body.paragraphs.push(Paragraph {
                align: Some(folio_ooxml::deck::Align::Center),
                ..Paragraph::new(vec![DeckRun {
                    text: math.formula.reading(&math.settings.number),
                    style: TextStyle {
                        italic: Some(true),
                        ..TextStyle::default()
                    },
                    provenance: id,
                }])
            });
        }
    }

    /// The number of an enum item: its marker's number, where it is one.
    fn number(&self, block: &TextBlock) -> u32 {
        self.resolution
            .marker(block.location)
            .and_then(|m| {
                let digits: String = m.text.chars().filter(char::is_ascii_digit).collect();
                digits.parse().ok()
            })
            .unwrap_or(1)
    }

    /// The images of a block's paragraphs, as pictures.
    fn images(&mut self, block: &TextBlock, out: &mut Vec<DeckPicture>) {
        for child in &block.children {
            match child {
                TextFlow::Paragraph(index) => {
                    let paragraph = &self.collected.paragraphs[*index];
                    for object in &paragraph.objects {
                        if let Some(image) = &object.image
                            && let Some(picture) = self.picture(object.span, object.location, image)
                        {
                            out.push(picture);
                        }
                    }
                }
                TextFlow::Block(child) => self.images(child, out),
            }
        }
    }

    fn picture(
        &mut self,
        span: Span,
        location: Location,
        image: &folio_core::text::TextImage,
    ) -> Option<DeckPicture> {
        let loaded = &image.loaded;
        let bytes = loaded.image.bytes().to_vec();
        let upright = loaded.image.orientation() == folio_component::Orientation::Normal;
        let stored = match loaded.image.format() {
            ImageFormat::Png => Image::Png(bytes),
            ImageFormat::Jpeg if upright => Image::Jpeg(bytes),
            other => match office_image(&loaded.image, loaded.size) {
                Some(image) => image,
                None => {
                    self.warn_once(
                        "image-format",
                        span,
                        eco_format!(
                            "this {} image cannot be converted for PowerPoint, so it is left out",
                            other.name()
                        ),
                    );
                    return None;
                }
            },
        };
        let id = self.id(span, location);
        Some(DeckPicture {
            image: stored,
            width: emu(loaded.size.width),
            height: emu(loaded.size.height),
            alt: image.alt.as_deref().unwrap_or("").to_owned(),
            provenance: id,
        })
    }

    /// The runs of a paragraph, formatted as they differ from `base`;
    /// images go to `free` and inline formulas are their reading. A list
    /// item's marker, which PowerPoint sets itself, is left out.
    fn runs(
        &mut self,
        paragraph: &CollectedParagraph,
        base: &TextStyle,
        fonts: &ThemeFonts,
        marker: Option<&str>,
        free: &mut Vec<Free>,
    ) -> Vec<DeckRun> {
        let text = paragraph.paragraph.text.as_str();
        let mut skip = match marker {
            Some(marker) if text.starts_with(marker) => marker.len(),
            Some(marker) if text.starts_with(marker.trim_end()) => marker.trim_end().len(),
            _ => 0,
        };
        let mut runs: Vec<DeckRun> = Vec::new();
        let mut seen_math: Vec<usize> = Vec::new();
        for (segment, style) in paragraph
            .paragraph
            .segments
            .iter()
            .zip(paragraph.segments.iter())
        {
            let range = segment.range.clone();
            let start = range.start.max(skip.min(range.end));
            if skip > range.start {
                skip = skip.max(range.start);
            }
            match &segment.kind {
                folio_text::SegmentKind::Object => {
                    for object in paragraph
                        .objects
                        .iter()
                        .filter(|o| o.at >= range.start && o.at < range.end)
                    {
                        if let Some(image) = &object.image {
                            if let Some(picture) = self.picture(object.span, object.location, image)
                            {
                                free.push(Free::Picture(picture));
                            }
                        } else if let Some(chunk) = object.math
                            && !seen_math.contains(&chunk.formula)
                        {
                            seen_math.push(chunk.formula);
                            let math = &self.collected.maths[chunk.formula];
                            let id = self.id(math.span, math.location);
                            self.warn_once(
                                "inline-math",
                                math.span,
                                "PowerPoint gets inline formulas as their reading until it gets \
                                 editable equations"
                                    .into(),
                            );
                            let style = fonts.refer(&run_style(self.props, &style.style));
                            push_run(
                                &mut runs,
                                DeckRun {
                                    text: math.formula.reading(&math.settings.number),
                                    style: diff(
                                        &TextStyle {
                                            italic: Some(true),
                                            ..style
                                        },
                                        base,
                                    ),
                                    provenance: id,
                                },
                            );
                        } else if object.drawing.is_some() {
                            self.warn_once(
                                "drawing",
                                object.span,
                                "drawings are not written to PowerPoint yet, so this one is left \
                                 out"
                                .into(),
                            );
                        }
                    }
                }
                folio_text::SegmentKind::Text { .. } => {
                    if start >= range.end {
                        continue;
                    }
                    let piece: String = text[start..range.end]
                        .chars()
                        .filter(|c| *c != folio_text::OBJECT)
                        .map(|c| if c == '\u{2028}' { '\n' } else { c })
                        .collect();
                    if piece.is_empty() {
                        continue;
                    }
                    // The innermost instance the text is in, for provenance.
                    let location = paragraph
                        .sources
                        .iter()
                        .find(|s| s.range.start <= start && start < s.range.end)
                        .map(|s| s.location)
                        .filter(|l| *l != Location::DETACHED)
                        .unwrap_or(paragraph.location);
                    let id = self.id(paragraph.span, location);
                    let style = diff(&fonts.refer(&run_style(self.props, &style.style)), base);
                    push_run(
                        &mut runs,
                        DeckRun {
                            text: piece,
                            style,
                            provenance: id,
                        },
                    );
                }
            }
        }
        // A footnote anchor's marker, where a note is not shown, leaves
        // trailing spaces; PowerPoint's text needs no trailing space.
        if let Some(last) = runs.last_mut() {
            let trimmed = last.text.trim_end().len();
            last.text.truncate(trimmed);
            if last.text.is_empty() {
                runs.pop();
            }
        }
        runs
    }

    /// A grid as a table.
    fn table(&mut self, block: &'a TextBlock, header_rows: usize, fonts: &ThemeFonts) -> Table {
        // Cells in order, placed row by row with their spans.
        let cells: Vec<&TextBlock> = block
            .children
            .iter()
            .filter_map(|c| match c {
                TextFlow::Block(b) if matches!(b.table, Some(TableRole::Cell(_))) => Some(b),
                _ => None,
            })
            .collect();
        let columns = match block
            .style
            .value(self.props, self.props.builtin("column-tracks"))
        {
            Some(Value::Array(tracks)) => tracks.len().max(1),
            _ => 0,
        };
        let spans: Vec<(usize, usize)> = cells
            .iter()
            .map(|c| match &c.table {
                Some(TableRole::Cell(spec)) => (spec.colspan.max(1), spec.rowspan.max(1)),
                _ => (1, 1),
            })
            .collect();
        let columns = if columns == 0 {
            spans.iter().map(|s| s.0).max().unwrap_or(1).max(1)
        } else {
            columns
        };
        let columns = columns.min(folio_core::text::MAX_TRACKS);
        // Place cells: a grid of occupied places.
        let mut grid: Vec<Vec<Option<TableCell>>> = Vec::new();
        let (mut row, mut col) = (0usize, 0usize);
        let base = TextStyle::default();
        for (cell, (colspan, rowspan)) in cells.iter().zip(&spans) {
            let colspan = (*colspan).min(columns);
            loop {
                while grid.len() <= row {
                    grid.push(vec![None; columns]);
                }
                if col + colspan > columns {
                    row += 1;
                    col = 0;
                    continue;
                }
                if (col..col + colspan).all(|c| grid[row][c].is_none()) {
                    break;
                }
                col += 1;
            }
            let mut body = TextBody::default();
            let mut free = Vec::new();
            self.block(cell, &base, fonts, 0, &mut body, &mut free, true);
            for r in row..row + rowspan {
                while grid.len() <= r {
                    grid.push(vec![None; columns]);
                }
                for c in col..col + colspan {
                    grid[r][c] = Some(TableCell::Covered {
                        horizontal: c > col,
                        vertical: r > row,
                    });
                }
            }
            grid[row][col] = Some(TableCell::Cell {
                body,
                colspan: colspan as u32,
                rowspan: *rowspan as u32,
            });
            col += colspan;
        }
        let rows = grid
            .into_iter()
            .map(|cells| {
                (
                    370_840,
                    cells
                        .into_iter()
                        .map(|c| {
                            c.unwrap_or(TableCell::Cell {
                                body: TextBody::default(),
                                colspan: 1,
                                rowspan: 1,
                            })
                        })
                        .collect(),
                )
            })
            .collect();
        Table {
            columns: vec![0; columns],
            rows,
            header: header_rows > 0,
        }
    }
}

/// Adds a run, joining it to the last where they are formatted alike.
fn push_run(runs: &mut Vec<DeckRun>, run: DeckRun) {
    if let Some(last) = runs.last_mut()
        && last.style == run.style
        && last.provenance == run.provenance
    {
        last.text.push_str(&run.text);
        return;
    }
    runs.push(run);
}

/// Places a slide's free content in its body area: below nothing when the
/// slide has no body text, else in the right half of it beside the text;
/// each item a share of the height, as wide as it fits.
fn place(slide: &mut DeckSlide, free: Vec<Free>, body: Frame) {
    if free.is_empty() {
        return;
    }
    let area = if slide.body.is_some() {
        Frame {
            x: body.x + body.width / 2,
            width: body.width / 2,
            ..body
        }
    } else {
        body
    };
    let n = free.len() as i64;
    let share = area.height / n;
    for (i, item) in free.into_iter().enumerate() {
        let cell = Frame {
            y: area.y + share * i as i64,
            height: share,
            ..area
        };
        match item {
            Free::Picture(picture) => {
                let frame = folio_ooxml::deck::fit(&picture, cell);
                slide.shapes.push(Shape::Picture { frame, picture });
            }
            Free::Table(mut table) => {
                let columns = table.columns.len().max(1) as i64;
                for width in &mut table.columns {
                    *width = cell.width / columns;
                }
                let rows = table.rows.len().max(1) as i64;
                let height = (cell.height / rows).min(370_840);
                for row in &mut table.rows {
                    row.0 = height;
                }
                slide.shapes.push(Shape::Table {
                    frame: Frame {
                        height: height * rows,
                        ..cell
                    },
                    table,
                });
            }
        }
    }
}

/// An image PowerPoint does not read as it is (WebP, GIF, SVG, PDF, or a
/// JPEG to turn), drawn as an SVG drawing with a PNG fallback by
/// `folio-render`, at its natural size.
fn office_image(image: &folio_component::Image, size: folio_component::Size) -> Option<Image> {
    use folio_component::{Fragment, FragmentItem, ImageBox, Point};
    let mut fragment = Fragment::new(size);
    fragment.items.push((
        Point::zero(),
        FragmentItem::Image(ImageBox::new(size, image.clone(), Location::DETACHED)),
    ));
    let fonts: Vec<folio_render::FontBytes<'_>> = Vec::new();
    let mut outlines = folio_render::Outlines::default();
    let exported = folio_render::export(
        &fragment,
        None,
        &fonts,
        &mut outlines,
        &folio_render::ExportOptions::default(),
    )
    .ok()?;
    Some(Image::Svg {
        svg: exported.svg,
        fallback: exported.png,
    })
}
