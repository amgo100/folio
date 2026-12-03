//! What the stylesheets map to the Office theme (SPEC §11.2): `@export
//! theme { accent1: $accent; major-font: $heading-font; }`, its twelve
//! colour slots and two fonts, which the Office writers write as the
//! theme of the file, so that a theme change in Office restyles what they
//! colour or set in those fonts.

use ecow::{EcoString, EcoVec};
use folio_component::Color;

/// The colour slots of the Office theme, by the names `@export theme`
/// gives them, which are DrawingML's.
pub const COLOR_SLOTS: [&str; 12] = [
    "dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6",
    "hlink", "folHlink",
];

/// The font slots of the Office theme: headings and body text.
pub const FONT_SLOTS: [&str; 2] = ["major-font", "minor-font"];

/// The theme the build's stylesheets export: each slot they map, the last
/// mapping in cascade order winning.
#[derive(Debug, Default, Clone, PartialEq, Eq, Hash)]
pub struct ExportTheme {
    /// The colour slots mapped, each once, by the name of
    /// [`COLOR_SLOTS`], in the order first mapped.
    pub colors: EcoVec<(EcoString, Color)>,
    /// The heading font, by family.
    pub major_font: Option<EcoString>,
    /// The body font, by family.
    pub minor_font: Option<EcoString>,
}

impl ExportTheme {
    /// The colour a slot is mapped to, by its name (ASCII case aside).
    pub fn color(&self, slot: &str) -> Option<Color> {
        self.colors
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(slot))
            .map(|(_, color)| *color)
    }

    /// Maps a colour slot, by its name as [`COLOR_SLOTS`] spells it.
    pub(super) fn set_color(&mut self, slot: &str, color: Color) {
        match self
            .colors
            .make_mut()
            .iter_mut()
            .find(|(name, _)| name == slot)
        {
            Some(entry) => entry.1 = color,
            None => self.colors.push((slot.into(), color)),
        }
    }

    /// Whether the stylesheets map nothing.
    pub fn is_empty(&self) -> bool {
        self.colors.is_empty() && self.major_font.is_none() && self.minor_font.is_none()
    }
}

/// The colour slot a name names, ASCII case aside, as [`COLOR_SLOTS`]
/// spells it.
pub(super) fn color_slot(name: &str) -> Option<&'static str> {
    COLOR_SLOTS
        .into_iter()
        .find(|slot| slot.eq_ignore_ascii_case(name))
}
