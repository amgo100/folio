//! The style mapping (SPEC §11.2): the paragraph style each paragraph
//! takes, the styles made, the document's defaults, and the formatting
//! computed styles give.
//!
//! Until #106 groups paragraphs by export name and computed-style
//! signature, each export name is one style, defined by the first
//! paragraph that takes it; a heading takes Word's built-in heading style
//! of its level and the document's title the built-in `Title`, both
//! restyled to look as Folio's stylesheets make them. A paragraph takes
//! the style of its nearest block that gives one. What a paragraph's text
//! says beyond its style is direct formatting, which the export report
//! lists.

use std::collections::HashMap;

use folio_component::{Abs, Location, Value};
use folio_core::style::{ComputedStyle, Properties};
use folio_core::text::TextBlock;
use folio_ooxml::docx::{
    Align, BuiltinStyle, Color, Defaults, FontRef, ParagraphFormat, ParagraphStyle, RunFormat,
    VertAlign,
};
use folio_ooxml::theme::{ColorSlot, Rgb};

/// Twentieths of a point.
pub(super) fn twips(abs: Abs) -> u32 {
    (abs.to_pt() * 20.0).round().clamp(0.0, 31_680.0) as u32
}

/// Points from twentieths of a point.
pub(super) fn points(twips: u32) -> Abs {
    Abs::pt(f64::from(twips) / 20.0)
}

/// What `run` says beyond `base`, black being Word's automatic colour
/// where `base` says no colour.
pub(super) fn beyond(run: &RunFormat, base: &RunFormat) -> RunFormat {
    let mut run = run.clone();
    if base.color.is_none() && run.color == Some(Color::Rgb(Rgb(0, 0, 0))) {
        run.color = None;
    }
    run.beyond(base)
}

/// What a paragraph's style comes from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum StyleSource {
    /// Word's built-in style.
    Builtin(BuiltinStyle),
    /// An `export-name`.
    Named(String),
}

/// The theme's fonts and mapped colours, which formatting refers to.
#[derive(Debug, Clone, Default)]
pub(super) struct ThemeRefs {
    /// The heading font's family.
    pub(super) major: String,
    /// The body font's family.
    pub(super) minor: String,
    /// The colour slots `@export theme` maps, with their colours.
    pub(super) colors: Vec<(ColorSlot, Rgb)>,
}

impl ThemeRefs {
    fn font(&self, family: &str) -> FontRef {
        if family == self.minor {
            FontRef::Minor
        } else if family == self.major {
            FontRef::Major
        } else {
            FontRef::Family(family.to_owned())
        }
    }

    fn color(&self, rgb: Rgb) -> Color {
        match self.colors.iter().find(|(_, c)| *c == rgb) {
            Some((slot, rgb)) => Color::Scheme(*slot, *rgb),
            None => Color::Rgb(rgb),
        }
    }
}

/// The first family of a computed style's `font`.
pub(super) fn family(props: &Properties, style: &ComputedStyle) -> Option<String> {
    match style.value(props, props.builtin("font"))? {
        Value::Array(families) => families.iter().find_map(|f| match f {
            Value::Str(s) => Some(s.to_string()),
            _ => None,
        }),
        Value::Str(s) => Some(s.to_string()),
        _ => None,
    }
}

/// The formatting a computed style gives text.
pub(super) fn run_format(
    props: &Properties,
    style: &ComputedStyle,
    theme: &ThemeRefs,
) -> RunFormat {
    let value = |name: &str| style.value(props, props.builtin(name));
    let size = match value("font-size") {
        Some(Value::Length(size)) => Some((size.to_pt() * 2.0).round().clamp(2.0, 3_276.0) as u32),
        _ => None,
    };
    let color = match value("color") {
        Some(Value::Color(c)) => Some(theme.color(Rgb(c.r, c.g, c.b))),
        _ => None,
    };
    let bold = match value("font-weight") {
        Some(Value::Int(weight)) => Some(*weight >= 600),
        Some(Value::Keyword(k)) => Some(k.as_str() == "bold"),
        _ => None,
    };
    let italic = match value("font-style") {
        Some(Value::Keyword(k)) => Some(matches!(k.as_str(), "italic" | "oblique")),
        _ => None,
    };
    let vert = match value("baseline-shift") {
        Some(Value::Length(shift)) if shift.to_pt() > 0.0 => Some(VertAlign::Superscript),
        Some(Value::Length(shift)) if shift.to_pt() < 0.0 => Some(VertAlign::Subscript),
        _ => None,
    };
    RunFormat {
        font: family(props, style).map(|f| theme.font(&f)),
        size,
        color,
        bold,
        italic,
        vert,
    }
}

/// The paragraph formatting of a block's style: its space, alignment and
/// keeps.
pub(super) fn paragraph_format(props: &Properties, style: &ComputedStyle) -> ParagraphFormat {
    let value = |name: &str| style.value(props, props.builtin(name));
    let space = |name: &str| match value(name) {
        Some(Value::Length(space)) if space.to_pt() > 0.0 => Some(twips(*space)),
        _ => None,
    };
    let align = match value("align") {
        Some(Value::Keyword(k)) => match k.as_str() {
            "start" | "left" => Some(Align::Start),
            "center" => Some(Align::Center),
            "end" | "right" => Some(Align::End),
            "justify" => Some(Align::Justify),
            _ => None,
        },
        _ => None,
    };
    // Text set flush with the start and justified is Word's justified.
    let justified = matches!(value("justify"), Some(Value::Bool(true)));
    let align = match align {
        Some(Align::Start) | None if justified => Some(Align::Justify),
        align => align,
    };
    ParagraphFormat {
        keep_next: matches!(value("keep-with-next"), Some(Value::Bool(true))),
        keep_lines: matches!(value("keep-together"), Some(Value::Bool(true))),
        space_before: space("space-before"),
        space_after: space("space-after"),
        align,
        ..ParagraphFormat::default()
    }
}

/// The `export-name` of a block's style.
pub(super) fn export_name(props: &Properties, style: &ComputedStyle) -> Option<String> {
    match style.value(props, props.builtin("export-name"))? {
        Value::Str(name) if !name.trim().is_empty() => Some(name.trim().to_owned()),
        _ => None,
    }
}

/// The style a block gives the paragraphs in it, if any: its export
/// name's, or for a heading and the document's title, Word's built-in
/// one.
pub(super) fn block_style(
    props: &Properties,
    block: &TextBlock,
    headings: &HashMap<Location, u8>,
) -> Option<StyleSource> {
    if let Some(name) = export_name(props, &block.style) {
        return Some(StyleSource::Named(name));
    }
    let builtin = match block.element.namespace {
        None => block.element.name.as_str(),
        Some(_) => return None,
    };
    match (builtin, block.part.as_ref().map(|p| p.as_str())) {
        ("heading", None) => Some(StyleSource::Builtin(BuiltinStyle::Heading(
            headings.get(&block.location).copied().unwrap_or(1),
        ))),
        ("doc", Some("title")) => Some(StyleSource::Builtin(BuiltinStyle::Title)),
        _ => None,
    }
}

/// The styles a document uses, made as paragraphs first take them.
#[derive(Debug, Default)]
pub(super) struct Styles {
    /// The styles made, in the order first used.
    pub(super) styles: Vec<ParagraphStyle>,
    by_source: HashMap<StyleSource, usize>,
}

impl Styles {
    /// The id of the style of `source`, made from `run` and `paragraph`
    /// (what they say beyond the defaults) when it is first used.
    pub(super) fn id(
        &mut self,
        source: &StyleSource,
        defaults: &Defaults,
        run: impl FnOnce() -> RunFormat,
        paragraph: impl FnOnce() -> ParagraphFormat,
    ) -> String {
        if let Some(&index) = self.by_source.get(source) {
            return self.styles[index].id.clone();
        }
        let mut style = match source {
            StyleSource::Builtin(builtin) => builtin.style(),
            StyleSource::Named(name) => {
                let base = folio_ooxml::docx::styles::style_id(name);
                // An id another style has, or a built-in style's, is
                // numbered.
                let mut id = base.clone();
                let mut n = 2;
                while self.styles.iter().any(|s| s.id == id) || BuiltinStyle::from_id(&id).is_some()
                {
                    id = format!("{base}{n}");
                    n += 1;
                }
                ParagraphStyle::new(&id, name)
            }
        };
        // How Folio's stylesheets make it look, over Word's defaults: a
        // built-in style's own font and size give way to the document's
        // where Folio's style keeps those.
        let mut own = beyond(&run(), &defaults.run);
        own.vert = None;
        if own.font.is_none() && style.run.font.is_some() {
            own.font = defaults.run.font.clone();
        }
        if own.size.is_none() && style.run.size.is_some() {
            own.size = defaults.run.size;
        }
        style.run = own;
        let mut paragraph = paragraph();
        if paragraph.align == defaults.paragraph.align {
            paragraph.align = None;
        }
        style.paragraph = ParagraphFormat {
            outline_level: style.paragraph.outline_level,
            ..paragraph
        };
        let id = style.id.clone();
        self.by_source.insert(source.clone(), self.styles.len());
        self.styles.push(style);
        id
    }

    /// The text formatting a style gives, over the defaults.
    pub(super) fn run(&self, id: &str, defaults: &Defaults) -> RunFormat {
        let own = self
            .styles
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.run.clone())
            .or_else(|| BuiltinStyle::from_id(id).map(|b| b.style().run))
            .unwrap_or_default();
        own.or(&defaults.run)
    }
}
