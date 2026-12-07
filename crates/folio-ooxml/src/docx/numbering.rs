//! `numbering.xml` (SPEC §11.2): multi-level lists ([`AbstractList`]),
//! the instances of them that paragraphs name ([`Instance`]), each with
//! the start overrides a numbering group's gaps need, and the reference a
//! paragraph or style makes to one ([`NumRef`]).
//!
//! Numbers Word draws itself: a paragraph that names an instance and a
//! level shows the level's label before its text, counted by Word as
//! §11.2 and the verified fixture of `tests/office` describe it.

use crate::xml::XmlWriter;

use super::body::Paragraph;
use super::drawing::Floated;
use super::styles::RunFormat;
use super::{Block, Inline};

/// The indent of a list's items for each level they are nested, in
/// twentieths of a point (a quarter of an inch).
pub const LIST_INDENT: i32 = 360;

/// The lists of a document and their instances.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Numbering {
    /// The multi-level lists (`w:abstractNum`), each with its id.
    pub lists: Vec<AbstractList>,
    /// The instances paragraphs name (`w:num`), each with its id.
    pub instances: Vec<Instance>,
}

impl Numbering {
    /// Whether it has no list.
    pub fn is_empty(&self) -> bool {
        self.lists.is_empty() && self.instances.is_empty()
    }

    /// Writes `numbering.xml`.
    pub fn to_xml(&self) -> Vec<u8> {
        let mut w = XmlWriter::new();
        w.start("w:numbering", &[("xmlns:w", crate::ns::WORDML)]);
        self.write_lists(&mut w);
        self.write_instances(&mut w);
        w.end("w:numbering");
        w.finish()
    }

    /// Writes the `w:abstractNum` elements, which come first in the part.
    pub(crate) fn write_lists(&self, w: &mut XmlWriter) {
        for list in &self.lists {
            list.write(w);
        }
    }

    /// Writes the `w:num` elements, which follow the lists.
    pub(crate) fn write_instances(&self, w: &mut XmlWriter) {
        for instance in &self.instances {
            instance.write(w);
        }
    }

    /// Moves every id up: the lists' by `lists` and the instances' by
    /// `instances`, for a document whose template has lists of its own.
    pub(crate) fn shift(&mut self, lists: u32, instances: u32) {
        for list in &mut self.lists {
            list.id += lists;
        }
        for instance in &mut self.instances {
            instance.id += instances;
            instance.list += lists;
        }
    }
}

/// A multi-level list: how each level's number looks.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AbstractList {
    /// Its id (`w:abstractNumId`).
    pub id: u32,
    /// Its name, as Word's list dialogs show it.
    pub name: String,
    /// Its levels, from 0, at most nine.
    pub levels: Vec<Level>,
}

impl AbstractList {
    fn write(&self, w: &mut XmlWriter) {
        w.start(
            "w:abstractNum",
            &[("w:abstractNumId", &self.id.to_string())],
        );
        w.empty("w:multiLevelType", &[("w:val", "multilevel")]);
        if !self.name.is_empty() {
            w.empty("w:name", &[("w:val", &self.name)]);
        }
        for (index, level) in self.levels.iter().enumerate().take(9) {
            level.write(w, index as u8);
        }
        w.end("w:abstractNum");
    }
}

/// How a level's number looks.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Level {
    /// The number format of the level's own value.
    pub format: NumFormat,
    /// The label: text with `%1` … `%9` for the values of the levels, as
    /// Word's `w:lvlText` has it (`%1.%2.`, `(%2)`), or the bullet.
    pub text: String,
    /// The value its first item has.
    pub start: u32,
    /// The paragraph style linked to the level, whose paragraphs are its
    /// items.
    pub style: Option<String>,
    /// What stands between the label and the text.
    pub suffix: Suffix,
    /// The indent of its paragraphs from the start and how far the first
    /// line hangs back from it, in twentieths of a point; `None` for the
    /// paragraph's own.
    pub indent: Option<(i32, i32)>,
    /// The formatting of the label beyond its paragraph's.
    pub run: RunFormat,
}

impl Level {
    fn write(&self, w: &mut XmlWriter, index: u8) {
        w.start("w:lvl", &[("w:ilvl", &index.to_string())]);
        w.empty("w:start", &[("w:val", &self.start.to_string())]);
        w.empty("w:numFmt", &[("w:val", self.format.value())]);
        if let Some(style) = &self.style {
            w.empty("w:pStyle", &[("w:val", style)]);
        }
        match self.suffix {
            Suffix::Tab => {}
            Suffix::Space => w.empty("w:suff", &[("w:val", "space")]),
            Suffix::Nothing => w.empty("w:suff", &[("w:val", "nothing")]),
        }
        w.empty("w:lvlText", &[("w:val", &self.text)]);
        w.empty("w:lvlJc", &[("w:val", "left")]);
        if let Some((left, hanging)) = self.indent {
            w.start("w:pPr", &[]);
            w.empty(
                "w:ind",
                &[
                    ("w:left", &left.to_string()),
                    ("w:hanging", &hanging.to_string()),
                ],
            );
            w.end("w:pPr");
        }
        if !self.run.is_empty() {
            self.run.write(w, None);
        }
        w.end("w:lvl");
    }
}

/// A level's number format (`w:numFmt`): the counting systems of Folio's
/// numbering patterns that Word has as well.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub enum NumFormat {
    /// 1, 2, 3.
    Decimal,
    /// a, b, c.
    LowerLetter,
    /// A, B, C.
    UpperLetter,
    /// i, ii, iii.
    LowerRoman,
    /// I, II, III.
    UpperRoman,
    /// The same text for every item.
    Bullet,
}

impl NumFormat {
    /// Its value of `w:numFmt`.
    pub fn value(self) -> &'static str {
        match self {
            Self::Decimal => "decimal",
            Self::LowerLetter => "lowerLetter",
            Self::UpperLetter => "upperLetter",
            Self::LowerRoman => "lowerRoman",
            Self::UpperRoman => "upperRoman",
            Self::Bullet => "bullet",
        }
    }

    /// The switch a field's result takes in this format (`\* roman`), or
    /// `None` for a bullet.
    pub fn field_switch(self) -> Option<&'static str> {
        Some(match self {
            Self::Decimal => "ARABIC",
            Self::LowerLetter => "alphabetic",
            Self::UpperLetter => "ALPHABETIC",
            Self::LowerRoman => "roman",
            Self::UpperRoman => "ROMAN",
            Self::Bullet => return None,
        })
    }

    /// A value as Word shows it in this format, where Word and Folio show
    /// it alike: letters to z and roman numerals to 3999, as Word's
    /// letters past z repeat (aa, bb) where Folio's count on (aa, ab).
    pub fn format(self, value: u64) -> Option<String> {
        match self {
            Self::Decimal => Some(value.to_string()),
            Self::LowerLetter | Self::UpperLetter if (1..=26).contains(&value) => {
                let base = if self == Self::LowerLetter {
                    b'a'
                } else {
                    b'A'
                };
                Some(char::from(base + (value - 1) as u8).to_string())
            }
            Self::LowerRoman | Self::UpperRoman if (1..4000).contains(&value) => {
                let roman = roman(value);
                Some(match self {
                    Self::LowerRoman => roman.to_lowercase(),
                    _ => roman,
                })
            }
            _ => None,
        }
    }
}

/// `n` in roman numerals.
fn roman(mut n: u64) -> String {
    const TABLE: [(u64, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut out = String::new();
    for (value, letters) in TABLE {
        while n >= value {
            out.push_str(letters);
            n -= value;
        }
    }
    out
}

/// What stands between a label and the text (`w:suff`).
#[derive(Debug, Copy, Clone, Default, PartialEq, Eq, Hash)]
pub enum Suffix {
    /// A tab, to the text's indent where the label hangs.
    #[default]
    Tab,
    /// A space.
    Space,
    /// Nothing: the label alone, as a number in a cell of its own.
    Nothing,
}

/// An instance of a list (`w:num`): the paragraphs that name it count
/// together, from the starts its overrides give.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Instance {
    /// Its id (`w:numId`), from 1.
    pub id: u32,
    /// The id of its list.
    pub list: u32,
    /// The levels whose start it overrides (`w:startOverride`), with
    /// their starts, in order of level.
    pub starts: Vec<(u8, u32)>,
}

impl Instance {
    fn write(&self, w: &mut XmlWriter) {
        w.start("w:num", &[("w:numId", &self.id.to_string())]);
        w.empty("w:abstractNumId", &[("w:val", &self.list.to_string())]);
        for (level, start) in &self.starts {
            w.start("w:lvlOverride", &[("w:ilvl", &level.to_string())]);
            w.empty("w:startOverride", &[("w:val", &start.to_string())]);
            w.end("w:lvlOverride");
        }
        w.end("w:num");
    }
}

/// A paragraph's or a style's numbering (`w:numPr`): an instance and a
/// level of its list.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash)]
pub struct NumRef {
    /// The instance's id.
    pub instance: u32,
    /// The level, from 0.
    pub level: u8,
}

impl NumRef {
    pub(crate) fn write(&self, w: &mut XmlWriter) {
        w.start("w:numPr", &[]);
        w.empty("w:ilvl", &[("w:val", &self.level.min(8).to_string())]);
        w.empty("w:numId", &[("w:val", &self.instance.to_string())]);
        w.end("w:numPr");
    }
}

/// Calls `f` on every paragraph of blocks, in document order: those of
/// tables' cells and of the text boxes anchored in paragraphs included,
/// with whether it is in a text box, whose story Word counts apart from
/// the body's.
pub fn paragraphs_mut(blocks: &mut [Block], f: &mut dyn FnMut(&mut Paragraph, bool)) {
    fn walk(blocks: &mut [Block], boxed: bool, f: &mut dyn FnMut(&mut Paragraph, bool)) {
        for block in blocks {
            match block {
                Block::Paragraph(paragraph) => {
                    f(paragraph, boxed);
                    for inline in &mut paragraph.content {
                        if let Inline::Anchored(anchored) = inline
                            && let Floated::TextBox(inner) = &mut anchored.content
                        {
                            walk(inner, true, f);
                        }
                    }
                }
                Block::Table(table) => {
                    for row in &mut table.rows {
                        for cell in &mut row.cells {
                            walk(&mut cell.content, boxed, f);
                        }
                    }
                }
            }
        }
    }
    walk(blocks, false, f);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_come_before_instances() {
        let numbering = Numbering {
            lists: vec![AbstractList {
                id: 0,
                name: "Questions".into(),
                levels: vec![Level {
                    format: NumFormat::Decimal,
                    text: "%1".into(),
                    start: 1,
                    style: Some("Question".into()),
                    suffix: Suffix::Nothing,
                    indent: None,
                    run: RunFormat::default(),
                }],
            }],
            instances: vec![
                Instance {
                    id: 1,
                    list: 0,
                    starts: vec![],
                },
                Instance {
                    id: 2,
                    list: 0,
                    starts: vec![(0, 4)],
                },
            ],
        };
        let xml = String::from_utf8(numbering.to_xml()).unwrap();
        let list = xml.find("<w:abstractNum ").unwrap();
        let num = xml.find("<w:num ").unwrap();
        assert!(list < num);
        assert!(xml.contains(r#"<w:lvlOverride w:ilvl="0"><w:startOverride w:val="4"/>"#));
        assert!(xml.contains(r#"<w:suff w:val="nothing"/>"#));
    }

    #[test]
    fn formats_as_word_does() {
        assert_eq!(NumFormat::LowerLetter.format(3).as_deref(), Some("c"));
        assert_eq!(NumFormat::LowerLetter.format(28), None);
        assert_eq!(NumFormat::UpperRoman.format(14).as_deref(), Some("XIV"));
        assert_eq!(NumFormat::LowerRoman.format(4).as_deref(), Some("iv"));
        assert_eq!(NumFormat::Bullet.format(1), None);
    }
}
