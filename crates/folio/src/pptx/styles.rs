//! Text formatting as a deck writes it: run styles, and the theme's
//! fonts.

use folio_component::Value;
use folio_core::style::{ComputedStyle, Properties};
use folio_ooxml::deck::{Color, FontRef, TextStyle};
use folio_ooxml::theme::Rgb;

/// The base style with only its font and colour: what a title inherits
/// from the document beside its own placeholder's style.
pub(super) fn body_master_plain(base: &TextStyle) -> TextStyle {
    TextStyle {
        font: base.font.clone(),
        color: base.color,
        ..TextStyle::default()
    }
}

/// The theme's fonts, which runs in them refer to by slot.
pub(super) struct ThemeFonts {
    pub major: String,
    pub minor: String,
}

impl ThemeFonts {
    /// The family a font refers to, where it is known: a theme slot's
    /// font, or a family by name.
    pub(super) fn family(&self, font: Option<&FontRef>) -> Option<String> {
        let family = match font? {
            FontRef::Major => &self.major,
            FontRef::Minor => &self.minor,
            FontRef::Family(family) => family,
        };
        (!family.is_empty()).then(|| family.clone())
    }

    pub(super) fn refer(&self, style: &TextStyle) -> TextStyle {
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

pub(super) fn family(style: &TextStyle) -> Option<String> {
    match &style.font {
        Some(FontRef::Family(family)) => Some(family.clone()),
        _ => None,
    }
}

/// What `style` says that `base` does not.
pub(super) fn diff(style: &TextStyle, base: &TextStyle) -> TextStyle {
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
        hidden: style.hidden,
        spacing: style.spacing,
        baseline: style.baseline,
        highlight: style.highlight,
        caps: (style.caps.unwrap_or(false) != base.caps.unwrap_or(false))
            .then_some(style.caps)
            .flatten(),
    }
}

/// How far a unit's power is raised, in thousandths of a percent of the
/// text's size: PowerPoint's own superscript.
pub(super) const SUPERSCRIPT: i32 = 30_000;

/// How far lowered text is lowered: PowerPoint's own subscript.
const SUBSCRIPT: i32 = -25_000;

/// The formatting a computed style gives text.
pub(crate) fn run_style(props: &Properties, style: &ComputedStyle) -> TextStyle {
    let value = |name: &str| style.value(props, props.builtin(name));
    values_style(&|name| value(name).cloned())
}

/// The formatting of text that a lookup of property values gives.
pub(super) fn values_style(value: &dyn Fn(&str) -> Option<Value>) -> TextStyle {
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
    // Raised and lowered text, such as a footnote's mark, as PowerPoint's
    // superscript and subscript, as Word's (#1073).
    let baseline = match value("baseline-shift") {
        Some(Value::Length(shift)) if shift.to_pt() > 0.0 => Some(SUPERSCRIPT),
        Some(Value::Length(shift)) if shift.to_pt() < 0.0 => Some(SUBSCRIPT),
        _ => None,
    };
    // PowerPoint shows capitals itself; small letters are written so
    // (D-1339-1).
    let caps = match value("text-transform") {
        Some(Value::Keyword(k)) => Some(k.as_str() == "uppercase"),
        _ => None,
    };
    TextStyle {
        font,
        size,
        color,
        bold,
        italic,
        hidden: false,
        spacing: None,
        baseline,
        highlight: None,
        caps,
    }
}

/// A colour as the deck writer takes it: a fixed one, which
/// `finish::scheme_colors` turns into a theme slot where one is mapped.
pub(super) fn rgb_color(c: folio_component::Color) -> Color {
    Color::Rgb(Rgb(c.r, c.g, c.b))
}
