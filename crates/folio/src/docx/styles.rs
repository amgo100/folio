//! The style mapping (SPEC §11.2): the paragraph and character styles a
//! document's text takes, the document's defaults, and the formatting
//! computed styles give.
//!
//! Paragraphs are grouped by their *source*, the export name of their
//! nearest block that has one (or Word's built-in heading, title or
//! footnote style), and by the *signature* of their computed style: the
//! text and paragraph formatting the style gives. The most common
//! signature of a source is its main style, named as the source is
//! ("Question"); each other signature is a style "Question 2", … based on
//! the main one and recording only what differs from it. A main style is
//! based on the main style of the nearest exported ancestor its instances
//! have, and records only what differs from that. Runs in an inline
//! element with an export name are grouped alike into character styles,
//! whose signature is what the element changes of the text around it.
//!
//! Formatting that comes from a content override (SPEC §5.4: an
//! `override` field, a `#styled` span or block, or a scoped rule) does not
//! make styles: its fields of a signature take the main style's, and the
//! text says the override as direct formatting. Whatever a run or a
//! paragraph says beyond its styles is direct formatting, which the export
//! report lists with why.

use std::collections::{HashMap, HashSet};

use folio_component::{Abs, Location, Value};
use folio_core::style::{ComputedStyle, Properties};
use folio_core::text::TextBlock;
use folio_ooxml::docx::{
    Align, BuiltinStyle, Color, Defaults, FontRef, ParagraphFormat, ParagraphStyle, RunFormat,
    VertAlign,
};
use folio_ooxml::report::DirectReason;
use folio_ooxml::theme::{ColorSlot, Rgb};

/// Twentieths of a point.
pub(super) fn twips(abs: Abs) -> u32 {
    (abs.to_pt() * 20.0).round().clamp(0.0, 31_680.0) as u32
}

/// Points from twentieths of a point.
pub(super) fn points(twips: u32) -> Abs {
    Abs::pt(f64::from(twips) / 20.0)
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
        style: None,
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
        keep_next: matches!(value("keep-with-next"), Some(Value::Bool(true))).then_some(true),
        keep_lines: matches!(value("keep-together"), Some(Value::Bool(true))).then_some(true),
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
        // The name of a built-in style is that style, so that Word's
        // navigation pane and contents read it.
        return Some(match builtin_named(&name) {
            Some(builtin) => StyleSource::Builtin(builtin),
            None => StyleSource::Named(name),
        });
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

/// The built-in style an export name names: `Title`, `Heading 1` …
/// `Heading 9` and `Footnote Text`, by their English names in any case.
fn builtin_named(name: &str) -> Option<BuiltinStyle> {
    let builtins = [BuiltinStyle::Title, BuiltinStyle::FootnoteText]
        .into_iter()
        .chain((1..=9).map(BuiltinStyle::Heading));
    for builtin in builtins {
        if name.eq_ignore_ascii_case(&builtin.name())
            || name.eq_ignore_ascii_case(&builtin.display_name())
        {
            return Some(builtin);
        }
    }
    None
}

/// The fields of a signature, as bits: those a content override sets
/// are masked.
pub(super) type Mask = u16;

const FONT: Mask = 1;
const SIZE: Mask = 1 << 1;
const COLOR: Mask = 1 << 2;
const BOLD: Mask = 1 << 3;
const ITALIC: Mask = 1 << 4;
const SPACE_BEFORE: Mask = 1 << 5;
const SPACE_AFTER: Mask = 1 << 6;
const ALIGN: Mask = 1 << 7;
const KEEP_NEXT: Mask = 1 << 8;
const KEEP_LINES: Mask = 1 << 9;
const VERT: Mask = 1 << 10;

/// The fields of a signature that a property sets.
pub(super) fn mask_of(property: &str) -> Mask {
    match property {
        "font" => FONT,
        "font-size" => SIZE,
        "color" => COLOR,
        "font-weight" => BOLD,
        "font-style" => ITALIC,
        "space-before" => SPACE_BEFORE,
        "space-after" => SPACE_AFTER,
        "align" | "justify" => ALIGN,
        "keep-with-next" => KEEP_NEXT,
        "keep-together" => KEEP_LINES,
        "baseline-shift" => VERT,
        _ => 0,
    }
}

/// What a paragraph's computed style gives it: its text's formatting and
/// its own, each complete, so that a style based on another says every
/// field that differs, off and zero included.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Signature {
    pub(super) run: RunFormat,
    pub(super) paragraph: ParagraphFormat,
}

impl Signature {
    /// The signature of a computed style's text and paragraph formatting.
    pub(super) fn new(run: &RunFormat, paragraph: &ParagraphFormat, defaults: &Defaults) -> Self {
        Self {
            run: complete_run(run, defaults),
            paragraph: complete_paragraph(paragraph, defaults),
        }
    }

    /// The signature of the document's defaults, which `Normal` has.
    fn defaults(defaults: &Defaults) -> Self {
        Self::new(&RunFormat::default(), &ParagraphFormat::default(), defaults)
    }

    /// `self` with the fields `mask` names taken from `from`.
    fn masked(&self, mask: Mask, from: &Self) -> Self {
        let mut out = self.clone();
        out.run = masked_run(&self.run, mask, &from.run);
        let (p, f) = (&mut out.paragraph, &from.paragraph);
        if mask & SPACE_BEFORE != 0 {
            p.space_before = f.space_before;
        }
        if mask & SPACE_AFTER != 0 {
            p.space_after = f.space_after;
        }
        if mask & ALIGN != 0 {
            p.align = f.align;
        }
        if mask & KEEP_NEXT != 0 {
            p.keep_next = f.keep_next;
        }
        if mask & KEEP_LINES != 0 {
            p.keep_lines = f.keep_lines;
        }
        out
    }
}

/// `run` with the fields `mask` names taken from `from`.
fn masked_run(run: &RunFormat, mask: Mask, from: &RunFormat) -> RunFormat {
    let mut out = run.clone();
    if mask & FONT != 0 {
        out.font = from.font.clone();
    }
    if mask & SIZE != 0 {
        out.size = from.size;
    }
    if mask & COLOR != 0 {
        out.color = from.color;
    }
    if mask & BOLD != 0 {
        out.bold = from.bold;
    }
    if mask & ITALIC != 0 {
        out.italic = from.italic;
    }
    if mask & VERT != 0 {
        out.vert = from.vert;
    }
    out
}

/// Text formatting with every field the defaults leave said: black as
/// Word's automatic colour (`None`), and bold and italic on or off.
pub(super) fn complete_run(run: &RunFormat, defaults: &Defaults) -> RunFormat {
    let mut out = run.or(&defaults.run);
    out.style = None;
    if out.color == Some(Color::Rgb(Rgb(0, 0, 0))) {
        out.color = None;
    }
    out.bold = Some(out.bold.unwrap_or(false));
    out.italic = Some(out.italic.unwrap_or(false));
    out
}

/// A paragraph's style formatting with every field said: no space, the
/// default alignment, no keeps. What styles do not hold (indents, ruled
/// lines, tabs, breaks) is left out.
fn complete_paragraph(paragraph: &ParagraphFormat, defaults: &Defaults) -> ParagraphFormat {
    ParagraphFormat {
        keep_next: Some(paragraph.keep_next.unwrap_or(false)),
        keep_lines: Some(paragraph.keep_lines.unwrap_or(false)),
        space_before: Some(paragraph.space_before.unwrap_or(0)),
        space_after: Some(paragraph.space_after.unwrap_or(0)),
        align: Some(
            paragraph
                .align
                .or(defaults.paragraph.align)
                .unwrap_or(Align::Start),
        ),
        outline_level: paragraph.outline_level,
        ..ParagraphFormat::default()
    }
}

/// What complete text formatting `mine` says that `base` does not: each
/// field that differs, black where `base` has a colour and `mine` has
/// Word's automatic one.
pub(super) fn run_diff(mine: &RunFormat, base: &RunFormat) -> RunFormat {
    fn differs<T: PartialEq + Clone>(mine: &Option<T>, base: &Option<T>) -> Option<T> {
        (mine != base).then(|| mine.clone()).flatten()
    }
    RunFormat {
        style: None,
        font: differs(&mine.font, &base.font),
        size: differs(&mine.size, &base.size),
        color: match (mine.color, base.color) {
            (None, Some(_)) => Some(Color::Rgb(Rgb(0, 0, 0))),
            (mine, base) => differs(&mine, &base),
        },
        bold: differs(
            &Some(mine.bold.unwrap_or(false)),
            &Some(base.bold.unwrap_or(false)),
        ),
        italic: differs(
            &Some(mine.italic.unwrap_or(false)),
            &Some(base.italic.unwrap_or(false)),
        ),
        vert: differs(&mine.vert, &base.vert),
    }
}

/// What a partial text formatting `mine` sets that `base` does not have:
/// a character style records what its element changes, and cannot unset
/// what a style it is based on sets.
fn partial_diff(mine: &RunFormat, base: &RunFormat) -> RunFormat {
    fn set<T: PartialEq + Clone>(mine: &Option<T>, base: &Option<T>) -> Option<T> {
        mine.as_ref().filter(|m| base.as_ref() != Some(*m)).cloned()
    }
    RunFormat {
        style: None,
        font: set(&mine.font, &base.font),
        size: set(&mine.size, &base.size),
        color: set(&mine.color, &base.color),
        bold: set(&mine.bold, &base.bold),
        italic: set(&mine.italic, &base.italic),
        vert: None,
    }
}

/// What complete paragraph formatting `mine` says that `base` does not:
/// each field that differs, body text where `base` has an outline level.
fn paragraph_diff(mine: &ParagraphFormat, base: &ParagraphFormat) -> ParagraphFormat {
    fn differs<T: PartialEq + Clone>(mine: &Option<T>, base: &Option<T>) -> Option<T> {
        (mine != base).then(|| mine.clone()).flatten()
    }
    let level = |p: &ParagraphFormat| p.outline_level.unwrap_or(9);
    ParagraphFormat {
        keep_next: differs(&mine.keep_next, &base.keep_next),
        keep_lines: differs(&mine.keep_lines, &base.keep_lines),
        space_before: differs(&mine.space_before, &base.space_before),
        space_after: differs(&mine.space_after, &base.space_after),
        align: differs(&mine.align, &base.align),
        outline_level: (level(mine) != level(base)).then_some(level(mine)),
        ..ParagraphFormat::default()
    }
}

/// The text formatting a run in a paragraph style of formatting `para`
/// and a character style of formatting `character` takes. Bold and
/// italic in a character style toggle the paragraph style's (ECMA-376
/// §17.7.3), so a run that says what it wants directly is right whether
/// Word toggles them or not.
fn in_styles(para: &RunFormat, character: Option<&RunFormat>) -> RunFormat {
    let Some(character) = character else {
        return para.clone();
    };
    let toggle = |p: Option<bool>, c: Option<bool>| Some(p.unwrap_or(false) ^ c.unwrap_or(false));
    RunFormat {
        style: None,
        font: character.font.clone().or_else(|| para.font.clone()),
        size: character.size.or(para.size),
        color: character.color.or(para.color),
        bold: toggle(para.bold, character.bold),
        italic: toggle(para.italic, character.italic),
        vert: character.vert.or(para.vert),
    }
}

/// The properties a run's direct formatting sets, each with its field.
fn run_fields(run: &RunFormat) -> Vec<(&'static str, Mask)> {
    let mut out = Vec::new();
    for (set, name, mask) in [
        (run.font.is_some(), "font", FONT),
        (run.size.is_some(), "font-size", SIZE),
        (run.color.is_some(), "color", COLOR),
        (run.bold.is_some(), "font-weight", BOLD),
        (run.italic.is_some(), "font-style", ITALIC),
        (run.vert.is_some(), "baseline-shift", VERT),
    ] {
        if set {
            out.push((name, mask));
        }
    }
    out
}

/// The properties a paragraph's direct formatting sets of what styles
/// hold, each with its field.
fn paragraph_fields(paragraph: &ParagraphFormat) -> Vec<(&'static str, Mask)> {
    let mut out = Vec::new();
    for (set, name, mask) in [
        (
            paragraph.space_before.is_some(),
            "space-before",
            SPACE_BEFORE,
        ),
        (paragraph.space_after.is_some(), "space-after", SPACE_AFTER),
        (paragraph.align.is_some(), "align", ALIGN),
        (paragraph.keep_next.is_some(), "keep-with-next", KEEP_NEXT),
        (paragraph.keep_lines.is_some(), "keep-together", KEEP_LINES),
    ] {
        if set {
            out.push((name, mask));
        }
    }
    out
}

/// Why a property is formatted directly: a content override where it is
/// masked, else `otherwise`, except a raised or lowered run, which no
/// style says.
pub(super) fn reason(mask: Mask, field: Mask, otherwise: DirectReason) -> DirectReason {
    if mask & field != 0 {
        DirectReason::ContentOverride
    } else if field == VERT {
        DirectReason::NoStyleEquivalent
    } else {
        otherwise
    }
}

/// A paragraph that takes a style of a source.
#[derive(Debug, Clone)]
struct ParagraphUse {
    source: StyleSource,
    signature: Signature,
    mask: Mask,
    /// The source of its nearest exported ancestor, other than its own.
    ancestor: Option<StyleSource>,
}

/// An instance of an inline element with an export name.
#[derive(Debug, Clone)]
struct CharacterUse {
    name: String,
    /// What it changes of the text around it.
    signature: RunFormat,
    mask: Mask,
    /// The export name of its nearest exported inline ancestor, other
    /// than its own.
    ancestor: Option<String>,
}

/// The prefix of the provisional id a paragraph's draft takes until the
/// styles are made: no style id has it, as ids are letters and digits.
const PROVISIONAL: char = '\u{1}';

/// The styles a document's text takes, gathered as the body is written and
/// made once every paragraph and run is known ([`Styles::make`]).
#[derive(Debug, Default)]
pub(super) struct Styles {
    paragraphs: Vec<ParagraphUse>,
    characters: Vec<CharacterUse>,
    character_at: HashMap<Location, usize>,
}

impl Styles {
    /// Notes a paragraph of a source and signature, and returns the
    /// provisional id its draft takes.
    pub(super) fn paragraph(
        &mut self,
        source: StyleSource,
        signature: Signature,
        mask: Mask,
        ancestor: Option<StyleSource>,
    ) -> String {
        let ancestor = ancestor.filter(|a| *a != source);
        self.paragraphs.push(ParagraphUse {
            source,
            signature,
            mask,
            ancestor,
        });
        format!("{PROVISIONAL}{}", self.paragraphs.len() - 1)
    }

    /// Notes the instance at `location` of an inline element with an
    /// export name, once, and returns its index.
    pub(super) fn character(
        &mut self,
        location: Location,
        name: &str,
        signature: RunFormat,
        mask: Mask,
        ancestor: Option<String>,
    ) -> usize {
        if let Some(&index) = self.character_at.get(&location) {
            return index;
        }
        let index = self.characters.len();
        self.characters.push(CharacterUse {
            name: name.to_owned(),
            signature,
            mask,
            ancestor: ancestor.filter(|a| a != name),
        });
        self.character_at.insert(location, index);
        index
    }

    /// Makes the styles: per source, the main style and its variants, in
    /// the order sources are first used, their ids and names unique.
    pub(super) fn make(&self, defaults: &Defaults) -> Made {
        let mut names = Names::default();
        let normal = Signature::defaults(defaults);

        // Paragraph styles.
        let paragraph_sources = first_used(self.paragraphs.iter().map(|p| &p.source));
        let mut groups: Vec<Group<StyleSource, Signature>> = Vec::new();
        let mut paragraph_group = vec![0; self.paragraphs.len()];
        for source in &paragraph_sources {
            let uses: Vec<usize> = (0..self.paragraphs.len())
                .filter(|&i| self.paragraphs[i].source == *source)
                .collect();
            let main = most_common(
                uses.iter()
                    .filter(|&&i| self.paragraphs[i].mask == 0)
                    .map(|&i| &self.paragraphs[i].signature),
            )
            .unwrap_or(&self.paragraphs[uses[0]].signature)
            .clone();
            let first = groups.len();
            for &i in &uses {
                let used = &self.paragraphs[i];
                let signature = used.signature.masked(used.mask, &main);
                paragraph_group[i] = group_of(&mut groups, first, source, signature, &main);
            }
        }
        // Main styles first, so that export names keep their own names.
        for group in groups.iter_mut().filter(|g| g.main) {
            let (id, name) = match &group.source {
                StyleSource::Builtin(builtin) => (builtin.id(), builtin.name()),
                // A name another style has, in any case, is numbered.
                StyleSource::Named(name) if names.has_name(name) => names.numbered(name),
                StyleSource::Named(name) => {
                    let id = names.id(&folio_ooxml::docx::styles::style_id(name));
                    (id, name.clone())
                }
            };
            names.take(&id, &name);
            group.id = id;
            group.name = name;
        }
        for i in 0..groups.len() {
            if groups[i].main {
                continue;
            }
            let base = match &groups[i].source {
                StyleSource::Builtin(builtin) => builtin.display_name(),
                StyleSource::Named(name) => name.clone(),
            };
            let (id, name) = names.numbered(&base);
            groups[i].id = id;
            groups[i].name = name;
        }
        // What each main style is based on: the main style of the nearest
        // exported ancestor its paragraphs have most, unless that would
        // make a loop.
        let mut based: HashMap<StyleSource, StyleSource> = HashMap::new();
        for source in &paragraph_sources {
            let ancestors = self
                .paragraphs
                .iter()
                .filter(|p| p.source == *source)
                .filter_map(|p| p.ancestor.as_ref());
            if let Some(ancestor) = most_common(ancestors) {
                let mut at = Some(ancestor);
                let mut looped = false;
                while let Some(up) = at {
                    if up == source {
                        looped = true;
                        break;
                    }
                    at = based.get(up);
                }
                if !looped {
                    based.insert(source.clone(), ancestor.clone());
                }
            }
        }
        let main_of =
            |source: &StyleSource| groups.iter().position(|g| g.main && g.source == *source);
        let mut styles = Vec::new();
        for group in &groups {
            let mut style = ParagraphStyle::new(&group.id, &group.name);
            let base = match group.main {
                true => based.get(&group.source).and_then(|s| main_of(s)),
                false => main_of(&group.source),
            };
            let base_signature = base.map_or(&normal, |b| &groups[b].signature);
            style.based_on = base.map(|b| groups[b].id.clone());
            style.run = run_diff(&group.signature.run, &base_signature.run);
            style.run.vert = None;
            style.paragraph = paragraph_diff(&group.signature.paragraph, &base_signature.paragraph);
            styles.push(style);
        }

        // Character styles.
        let character_sources = first_used(self.characters.iter().map(|c| &c.name));
        let mut characters: Vec<Group<String, RunFormat>> = Vec::new();
        let mut character_group = vec![0; self.characters.len()];
        for name in &character_sources {
            let uses: Vec<usize> = (0..self.characters.len())
                .filter(|&i| self.characters[i].name == *name)
                .collect();
            let main = most_common(
                uses.iter()
                    .filter(|&&i| self.characters[i].mask == 0)
                    .map(|&i| &self.characters[i].signature),
            )
            .unwrap_or(&self.characters[uses[0]].signature)
            .clone();
            let first = characters.len();
            for &i in &uses {
                let used = &self.characters[i];
                let signature = masked_run(&used.signature, used.mask, &main);
                character_group[i] = group_of(&mut characters, first, name, signature, &main);
            }
        }
        for group in characters.iter_mut().filter(|g| g.main) {
            let id = names.id(&folio_ooxml::docx::styles::style_id(&group.source));
            let name = match names.has_name(&group.source) {
                true => names.numbered(&group.source).1,
                false => group.source.clone(),
            };
            names.take(&id, &name);
            group.id = id;
            group.name = name;
        }
        for i in 0..characters.len() {
            if !characters[i].main {
                let (id, name) = names.numbered(&characters[i].source);
                characters[i].id = id;
                characters[i].name = name;
            }
        }
        let mut based: HashMap<&String, &String> = HashMap::new();
        for name in &character_sources {
            let ancestors = self
                .characters
                .iter()
                .filter(|c| c.name == **name)
                .filter_map(|c| c.ancestor.as_ref());
            if let Some(ancestor) = most_common(ancestors) {
                let mut at = Some(ancestor);
                let mut looped = false;
                while let Some(up) = at {
                    if up == name {
                        looped = true;
                        break;
                    }
                    at = based.get(up).copied();
                }
                if !looped {
                    based.insert(name, ancestor);
                }
            }
        }
        let main_of = |name: &String| characters.iter().position(|g| g.main && g.source == *name);
        let bases: Vec<Option<usize>> = characters
            .iter()
            .map(|group| match group.main {
                true => based.get(&group.source).and_then(|s| main_of(s)),
                false => main_of(&group.source),
            })
            .collect();
        // What each character style records, and the formatting it gives
        // with the styles it is based on, bases first.
        let mut recorded: Vec<Option<RunFormat>> = vec![None; characters.len()];
        let mut effective: Vec<Option<RunFormat>> = vec![None; characters.len()];
        for i in 0..characters.len() {
            let mut chain = vec![i];
            while let Some(base) = bases[*chain.last().expect("not empty")] {
                if effective[base].is_some() || chain.contains(&base) {
                    break;
                }
                chain.push(base);
            }
            for &at in chain.iter().rev() {
                if effective[at].is_some() {
                    continue;
                }
                let base = bases[at]
                    .and_then(|b| effective[b].clone())
                    .unwrap_or_default();
                let own = partial_diff(&characters[at].signature, &base);
                effective[at] = Some(own.or(&base));
                recorded[at] = Some(own);
            }
        }
        let mut character_styles = Vec::new();
        for (i, group) in characters.iter().enumerate() {
            let mut style = ParagraphStyle::character(&group.id, &group.name);
            style.based_on = bases[i].map(|b| characters[b].id.clone());
            style.run = recorded[i].clone().unwrap_or_default();
            character_styles.push(style);
        }
        styles.extend(character_styles);

        Made {
            styles,
            paragraph_style: paragraph_group
                .iter()
                .map(|&g| (groups[g].id.clone(), groups[g].signature.clone()))
                .collect(),
            paragraph_signature: self
                .paragraphs
                .iter()
                .map(|p| p.signature.clone())
                .collect(),
            paragraph_mask: self.paragraphs.iter().map(|p| p.mask).collect(),
            character_style: character_group
                .iter()
                .map(|&g| {
                    (
                        characters[g].id.clone(),
                        effective[g].clone().unwrap_or_default(),
                    )
                })
                .collect(),
            normal: normal.run,
        }
    }
}

/// A style of a source: its signature, and whether it is the main one.
#[derive(Debug)]
struct Group<S, G> {
    source: S,
    signature: G,
    main: bool,
    id: String,
    name: String,
}

/// The group of a source's signature among its groups (from `first`),
/// made when it is the first of its signature.
fn group_of<S: Clone, G: Clone + PartialEq>(
    groups: &mut Vec<Group<S, G>>,
    first: usize,
    source: &S,
    signature: G,
    main: &G,
) -> usize {
    if let Some(found) = groups[first..]
        .iter()
        .position(|g| g.signature == signature)
    {
        return first + found;
    }
    // The main group comes first among its source's, whatever is used
    // first, so that its variants are numbered after it.
    let is_main = signature == *main;
    groups.push(Group {
        source: source.clone(),
        signature,
        main: is_main,
        id: String::new(),
        name: String::new(),
    });
    groups.len() - 1
}

/// The distinct items, in the order first met.
fn first_used<'a, T: Eq + std::hash::Hash + Clone + 'a>(
    items: impl Iterator<Item = &'a T>,
) -> Vec<T> {
    let mut seen = HashSet::new();
    items.filter(|i| seen.insert(*i)).cloned().collect()
}

/// The item met most often, the first met of those tied.
fn most_common<'a, T: Eq + 'a>(items: impl Iterator<Item = &'a T>) -> Option<&'a T> {
    let mut counts: Vec<(&T, usize)> = Vec::new();
    for item in items {
        match counts.iter_mut().find(|(i, _)| *i == item) {
            Some((_, n)) => *n += 1,
            None => counts.push((item, 1)),
        }
    }
    let mut best: Option<(&T, usize)> = None;
    for (item, n) in counts {
        if best.is_none_or(|(_, m)| n > m) {
            best = Some((item, n));
        }
    }
    best.map(|(item, _)| item)
}

/// The style ids and names taken, so that each style has its own: Word
/// compares names without regard to case.
#[derive(Debug)]
struct Names {
    ids: HashSet<String>,
    names: HashSet<String>,
}

impl Default for Names {
    fn default() -> Self {
        let mut names = Self {
            ids: HashSet::new(),
            names: HashSet::new(),
        };
        names.take("Normal", "Normal");
        names.take("DefaultParagraphFont", "Default Paragraph Font");
        names
    }
}

impl Names {
    fn take(&mut self, id: &str, name: &str) {
        self.ids.insert(id.to_owned());
        self.names.insert(name.to_lowercase());
    }

    fn has_name(&self, name: &str) -> bool {
        self.names.contains(&name.to_lowercase())
    }

    /// An id from `base` that no style has and no built-in style is,
    /// numbered where it would be.
    fn id(&self, base: &str) -> String {
        let taken = |id: &str| self.ids.contains(id) || BuiltinStyle::from_id(id).is_some();
        let mut id = base.to_owned();
        let mut n = 2;
        while taken(&id) {
            id = format!("{base}{n}");
            n += 1;
        }
        id
    }

    /// The first name `base 2`, `base 3`, … whose name and id are free,
    /// taken.
    fn numbered(&mut self, base: &str) -> (String, String) {
        let mut n = 2;
        loop {
            let name = format!("{base} {n}");
            let id = folio_ooxml::docx::styles::style_id(&name);
            let free = !self.has_name(&name)
                && !self.ids.contains(&id)
                && BuiltinStyle::from_id(&id).is_none();
            if free {
                self.take(&id, &name);
                return (id, name);
            }
            n += 1;
        }
    }
}

/// The styles made, and the style each paragraph and run noted takes.
#[derive(Debug)]
pub(super) struct Made {
    /// The paragraph styles, then the character styles.
    pub(super) styles: Vec<ParagraphStyle>,
    /// Each noted paragraph's style id, and the formatting the style
    /// gives.
    paragraph_style: Vec<(String, Signature)>,
    /// Each noted paragraph's own signature.
    paragraph_signature: Vec<Signature>,
    paragraph_mask: Vec<Mask>,
    /// Each noted inline element's character style id, and the text
    /// formatting the style gives over its paragraph's.
    character_style: Vec<(String, RunFormat)>,
    /// The text formatting of `Normal`.
    normal: RunFormat,
}

impl Made {
    /// The style a draft's style id stands for, the text formatting it
    /// gives, and the paragraph formatting the paragraph says beyond it
    /// with the reasons, by property; an id that is no provisional one
    /// stands for itself.
    pub(super) fn paragraph(
        &self,
        id: &str,
    ) -> (
        String,
        Option<RunFormat>,
        ParagraphFormat,
        Vec<(&'static str, DirectReason)>,
    ) {
        let Some(index) = id
            .strip_prefix(PROVISIONAL)
            .and_then(|n| n.parse::<usize>().ok())
        else {
            return (id.to_owned(), None, ParagraphFormat::default(), Vec::new());
        };
        let (style, signature) = &self.paragraph_style[index];
        let own = &self.paragraph_signature[index];
        let mask = self.paragraph_mask[index];
        let mut direct = paragraph_diff(&own.paragraph, &signature.paragraph);
        direct.outline_level = None;
        let reasons = paragraph_fields(&direct)
            .into_iter()
            .map(|(name, field)| (name, reason(mask, field, DirectReason::NoStyleEquivalent)))
            .collect();
        (style.clone(), Some(signature.run.clone()), direct, reasons)
    }

    /// A run's direct formatting in its paragraph's style (text formatting
    /// `para`, `Normal`'s where `None`) and its inline element's
    /// character style: its character style's id and what its complete
    /// formatting `run` says beyond the styles, with the reason for each
    /// property.
    pub(super) fn run(
        &self,
        run: &RunFormat,
        para: Option<&RunFormat>,
        character: Option<usize>,
        mask: Mask,
        otherwise: DirectReason,
    ) -> (RunFormat, Vec<(&'static str, DirectReason)>) {
        let para = para.unwrap_or(&self.normal);
        let character = character.map(|c| &self.character_style[c]);
        let expected = in_styles(para, character.map(|(_, f)| f));
        let mut direct = run_diff(run, &expected);
        let reasons = run_fields(&direct)
            .into_iter()
            .map(|(name, field)| (name, reason(mask, field, otherwise)))
            .collect();
        direct.style = character.map(|(id, _)| id.clone());
        (direct, reasons)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str) -> StyleSource {
        StyleSource::Named(name.to_owned())
    }

    fn sized(size: u32, defaults: &Defaults) -> Signature {
        let run = RunFormat {
            size: Some(size),
            ..RunFormat::default()
        };
        Signature::new(&run, &ParagraphFormat::default(), defaults)
    }

    #[test]
    fn the_most_common_signature_is_the_main_style() {
        let defaults = Defaults::default();
        let mut styles = Styles::default();
        let ids: Vec<String> = [24, 20, 20]
            .into_iter()
            .map(|size| styles.paragraph(named("Question"), sized(size, &defaults), 0, None))
            .collect();
        let made = styles.make(&defaults);
        let names: Vec<(&str, &str, Option<&str>)> = made
            .styles
            .iter()
            .map(|s| (s.id.as_str(), s.name.as_str(), s.based_on.as_deref()))
            .collect();
        // The first used is listed first, but the most common is the main.
        assert_eq!(
            names,
            [
                ("Question2", "Question 2", Some("Question")),
                ("Question", "Question", None),
            ]
        );
        assert_eq!(made.paragraph(&ids[0]).0, "Question2");
        assert_eq!(made.paragraph(&ids[1]).0, "Question");
        // The variant records only its size.
        assert_eq!(
            made.styles[0].run,
            RunFormat {
                size: Some(24),
                ..RunFormat::default()
            }
        );
        assert!(made.styles[0].paragraph.is_empty());
    }

    #[test]
    fn a_tie_goes_to_the_first_used_and_names_stay_unique() {
        let defaults = Defaults::default();
        let mut styles = Styles::default();
        // An export name that is a variant's name already.
        styles.paragraph(named("Question 2"), sized(30, &defaults), 0, None);
        styles.paragraph(named("Question"), sized(24, &defaults), 0, None);
        styles.paragraph(named("Question"), sized(20, &defaults), 0, None);
        let made = styles.make(&defaults);
        let names: Vec<&str> = made.styles.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Question 2", "Question", "Question 3"]);
        assert_eq!(made.styles[2].based_on.as_deref(), Some("Question"));
    }

    #[test]
    fn names_differ_in_more_than_case() {
        let defaults = Defaults::default();
        let mut styles = Styles::default();
        styles.paragraph(named("Question"), sized(24, &defaults), 0, None);
        styles.paragraph(named("question"), sized(24, &defaults), 0, None);
        styles.paragraph(named("Normal"), sized(24, &defaults), 0, None);
        let made = styles.make(&defaults);
        let names: Vec<(&str, &str)> = made
            .styles
            .iter()
            .map(|s| (s.id.as_str(), s.name.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("Question", "Question"),
                ("question2", "question 2"),
                ("Normal2", "Normal 2"),
            ]
        );
    }

    #[test]
    fn based_on_follows_ancestors_without_loops() {
        let defaults = Defaults::default();
        let mut styles = Styles::default();
        styles.paragraph(named("A"), sized(24, &defaults), 0, Some(named("B")));
        styles.paragraph(named("B"), sized(20, &defaults), 0, Some(named("A")));
        styles.paragraph(named("C"), sized(20, &defaults), 0, Some(named("B")));
        let made = styles.make(&defaults);
        let based: Vec<Option<&str>> = made.styles.iter().map(|s| s.based_on.as_deref()).collect();
        assert_eq!(based, [Some("B"), None, Some("B")]);
        // C has B's size, so records nothing of its own.
        assert!(made.styles[2].run.is_empty());
    }

    #[test]
    fn overridden_fields_take_the_main_style_and_stay_direct() {
        let defaults = Defaults::default();
        let mut styles = Styles::default();
        styles.paragraph(named("Q"), sized(24, &defaults), 0, None);
        let overridden = styles.paragraph(named("Q"), sized(30, &defaults), SIZE, None);
        let made = styles.make(&defaults);
        assert_eq!(made.styles.len(), 1);
        let (id, para, _, _) = made.paragraph(&overridden);
        assert_eq!(id, "Q");
        let run = complete_run(
            &RunFormat {
                size: Some(30),
                vert: Some(VertAlign::Superscript),
                ..RunFormat::default()
            },
            &defaults,
        );
        let (direct, reasons) = made.run(
            &run,
            para.as_ref(),
            None,
            SIZE,
            DirectReason::NoStyleEquivalent,
        );
        assert_eq!(direct.size, Some(30));
        assert_eq!(
            reasons,
            [
                ("font-size", DirectReason::ContentOverride),
                ("baseline-shift", DirectReason::NoStyleEquivalent),
            ]
        );
    }

    #[test]
    fn character_styles_record_what_their_element_changes() {
        let defaults = Defaults::default();
        let mut styles = Styles::default();
        let bold = RunFormat {
            bold: Some(true),
            ..RunFormat::default()
        };
        let key = styles.character(Location::DETACHED, "Key Term", bold.clone(), 0, None);
        let made = styles.make(&defaults);
        assert_eq!(made.styles.len(), 1);
        assert_eq!(
            made.styles[0].kind,
            folio_ooxml::docx::styles::StyleKind::Character
        );
        assert_eq!(made.styles[0].run, bold);
        // Bold text in it says nothing beyond the style.
        let run = complete_run(&bold, &defaults);
        let (direct, reasons) = made.run(&run, None, Some(key), 0, DirectReason::NoExportName);
        assert_eq!(direct.style.as_deref(), Some("KeyTerm"));
        assert!(reasons.is_empty());
        assert!(
            RunFormat {
                style: None,
                ..direct
            }
            .is_empty()
        );
    }
}
