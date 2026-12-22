//! The theme part shared by DOCX and PPTX (SPEC §11.2, §11.3): twelve
//! colour slots and two fonts, which a stylesheet maps tokens to with
//! `@export theme { accent1: $accent; major-font: $heading-font; }`.
//!
//! Reading that rule is the writers' job; this module takes the theme as
//! typed values and writes `theme1.xml`.

use std::fmt;

use crate::xml::XmlWriter;

/// An sRGB colour, as DrawingML's `srgbClr` writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// The colour as six upper-case hexadecimal digits (`2563EB`).
    pub fn hex(self) -> String {
        format!("{:02X}{:02X}{:02X}", self.0, self.1, self.2)
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.hex())
    }
}

/// The colour slots of a theme, in the order its colour scheme lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ColorSlot {
    /// Dark 1, the default text colour (`dk1`).
    Dark1,
    /// Light 1, the default background (`lt1`).
    Light1,
    /// Dark 2 (`dk2`).
    Dark2,
    /// Light 2 (`lt2`).
    Light2,
    /// Accent 1 (`accent1`).
    Accent1,
    /// Accent 2 (`accent2`).
    Accent2,
    /// Accent 3 (`accent3`).
    Accent3,
    /// Accent 4 (`accent4`).
    Accent4,
    /// Accent 5 (`accent5`).
    Accent5,
    /// Accent 6 (`accent6`).
    Accent6,
    /// Hyperlinks (`hlink`).
    Hyperlink,
    /// Followed hyperlinks (`folHlink`).
    FollowedHyperlink,
}

impl ColorSlot {
    /// Every slot, in scheme order.
    pub const ALL: [Self; 12] = [
        Self::Dark1,
        Self::Light1,
        Self::Dark2,
        Self::Light2,
        Self::Accent1,
        Self::Accent2,
        Self::Accent3,
        Self::Accent4,
        Self::Accent5,
        Self::Accent6,
        Self::Hyperlink,
        Self::FollowedHyperlink,
    ];

    /// The slot's element name in DrawingML (`dk1`, `accent1`, `folHlink`),
    /// which `@export theme` also uses as the slot's name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Dark1 => "dk1",
            Self::Light1 => "lt1",
            Self::Dark2 => "dk2",
            Self::Light2 => "lt2",
            Self::Accent1 => "accent1",
            Self::Accent2 => "accent2",
            Self::Accent3 => "accent3",
            Self::Accent4 => "accent4",
            Self::Accent5 => "accent5",
            Self::Accent6 => "accent6",
            Self::Hyperlink => "hlink",
            Self::FollowedHyperlink => "folHlink",
        }
    }

    /// The name a colour refers to it by (`a:schemeClr`): the colour map's
    /// for the dark and light slots, which the master maps to them.
    pub(crate) fn reference(self) -> &'static str {
        match self {
            Self::Dark1 => "tx1",
            Self::Light1 => "bg1",
            Self::Dark2 => "tx2",
            Self::Light2 => "bg2",
            other => other.name(),
        }
    }

    /// The slot a name gives, as [`ColorSlot::name`] writes it, without
    /// regard to ASCII case.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|slot| slot.name().eq_ignore_ascii_case(name))
    }
}

/// The two font slots of a theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontSlot {
    /// Headings (`majorFont`, `major-font` in `@export theme`).
    Major,
    /// Body text (`minorFont`, `minor-font`).
    Minor,
}

impl FontSlot {
    /// The slot a name of `@export theme` gives (`major-font`,
    /// `minor-font`).
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "major-font" => Some(Self::Major),
            "minor-font" => Some(Self::Minor),
            _ => None,
        }
    }
}

/// A theme: a name, twelve colours and two fonts.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Theme {
    /// The theme's name, which Office shows in its theme gallery.
    pub name: String,
    colors: [Rgb; 12],
    major_font: String,
    minor_font: String,
}

impl Default for Theme {
    /// Office's own theme of 2013–2022 (Calibri Light and Calibri), which
    /// the slots a stylesheet does not map keep.
    fn default() -> Self {
        Self {
            name: "Office Theme".to_owned(),
            colors: [
                Rgb(0x00, 0x00, 0x00),
                Rgb(0xFF, 0xFF, 0xFF),
                Rgb(0x44, 0x54, 0x6A),
                Rgb(0xE7, 0xE6, 0xE6),
                Rgb(0x44, 0x72, 0xC4),
                Rgb(0xED, 0x7D, 0x31),
                Rgb(0xA5, 0xA5, 0xA5),
                Rgb(0xFF, 0xC0, 0x00),
                Rgb(0x5B, 0x9B, 0xD5),
                Rgb(0x70, 0xAD, 0x47),
                Rgb(0x05, 0x63, 0xC1),
                Rgb(0x95, 0x4F, 0x72),
            ],
            major_font: "Calibri Light".to_owned(),
            minor_font: "Calibri".to_owned(),
        }
    }
}

impl Theme {
    /// The colour of a slot.
    pub fn color(&self, slot: ColorSlot) -> Rgb {
        self.colors[slot as usize]
    }

    /// Sets the colour of a slot.
    pub fn set_color(&mut self, slot: ColorSlot, color: Rgb) {
        self.colors[slot as usize] = color;
    }

    /// The family of a font slot.
    pub fn font(&self, slot: FontSlot) -> &str {
        match slot {
            FontSlot::Major => &self.major_font,
            FontSlot::Minor => &self.minor_font,
        }
    }

    /// Sets the family of a font slot.
    pub fn set_font(&mut self, slot: FontSlot, family: &str) {
        match slot {
            FontSlot::Major => self.major_font = family.to_owned(),
            FontSlot::Minor => self.minor_font = family.to_owned(),
        }
    }

    /// The theme part (`theme1.xml`). Its format scheme is the plain one
    /// Office needs to open the part, three styles of each kind in the
    /// placeholder colour.
    pub fn to_xml(&self) -> Vec<u8> {
        let mut w = XmlWriter::new();
        w.start(
            "a:theme",
            &[("xmlns:a", crate::ns::DRAWINGML), ("name", &self.name)],
        );
        w.start("a:themeElements", &[]);
        w.start("a:clrScheme", &[("name", &self.name)]);
        for slot in ColorSlot::ALL {
            let name = format!("a:{}", slot.name());
            w.start(&name, &[]);
            w.empty("a:srgbClr", &[("val", &self.color(slot).hex())]);
            w.end(&name);
        }
        w.end("a:clrScheme");
        w.start("a:fontScheme", &[("name", &self.name)]);
        for (element, family) in [
            ("a:majorFont", &self.major_font),
            ("a:minorFont", &self.minor_font),
        ] {
            w.start(element, &[]);
            w.empty("a:latin", &[("typeface", family)]);
            w.empty("a:ea", &[("typeface", "")]);
            w.empty("a:cs", &[("typeface", "")]);
            w.end(element);
        }
        w.end("a:fontScheme");
        w.raw(FORMAT_SCHEME);
        w.end("a:themeElements");
        w.end("a:theme");
        w.finish()
    }
}

/// The format scheme: fills, lines, effects and background fills, three of
/// each, as the fixtures of `tests/office` that Office opened write them.
const FORMAT_SCHEME: &str = concat!(
    r#"<a:fmtScheme name="Folio"><a:fillStyleLst>"#,
    r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#,
    r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#,
    r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#,
    r#"</a:fillStyleLst><a:lnStyleLst>"#,
    r#"<a:ln w="6350"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln>"#,
    r#"<a:ln w="12700"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln>"#,
    r#"<a:ln w="19050"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln>"#,
    r#"</a:lnStyleLst><a:effectStyleLst>"#,
    r#"<a:effectStyle><a:effectLst/></a:effectStyle>"#,
    r#"<a:effectStyle><a:effectLst/></a:effectStyle>"#,
    r#"<a:effectStyle><a:effectLst/></a:effectStyle>"#,
    r#"</a:effectStyleLst><a:bgFillStyleLst>"#,
    r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#,
    r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#,
    r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#,
    r#"</a:bgFillStyleLst></a:fmtScheme>"#,
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_by_name() {
        assert_eq!(ColorSlot::from_name("accent1"), Some(ColorSlot::Accent1));
        assert_eq!(
            ColorSlot::from_name("FOLHLINK"),
            Some(ColorSlot::FollowedHyperlink)
        );
        assert_eq!(ColorSlot::from_name("accent7"), None);
        assert_eq!(FontSlot::from_name("major-font"), Some(FontSlot::Major));
        assert_eq!(FontSlot::from_name("body-font"), None);
    }

    #[test]
    fn writes_slots() {
        let mut theme = Theme::default();
        theme.set_color(ColorSlot::Accent1, Rgb(0x25, 0x63, 0xEB));
        theme.set_font(FontSlot::Major, "Source Sans 3");
        let xml = String::from_utf8(theme.to_xml()).unwrap();
        assert!(xml.contains(r#"<a:accent1><a:srgbClr val="2563EB"/></a:accent1>"#));
        assert!(xml.contains(r#"<a:majorFont><a:latin typeface="Source Sans 3"/>"#));
    }
}
