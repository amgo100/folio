//! The fonts that text in SVG images is set in (SPEC §11.1).
//!
//! An SVG drawing names its fonts by family, and `usvg` lays its text out
//! with the faces of a font database. That database holds only the faces a
//! project pins (bundled, in its font directory, or locked in `folio.lock`),
//! never the machine's other fonts, so that output does not depend on the
//! machine (SPEC §2.4). A drawing's text is set in the families it names
//! where the project has them, by any name Folio knows their faces by,
//! else in the document's font: every generic family (`serif`,
//! `sans-serif`, …) and a drawing that names no family resolve to the
//! first family of the document's `font`. A character no
//! such face has falls back to the first face, in the order given, that
//! has it. The text is drawn as outlines, as the figure's alt text carries
//! its meaning.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::{self, Debug, Formatter};
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use ecow::{EcoString, eco_format};
use folio_fonts::Font;
use usvg::fontdb;

/// The fonts that text in SVG images is set in. The font database is
/// built the first time an SVG drawing is parsed with it, so a document
/// without SVG images pays nothing for it.
#[derive(Clone)]
pub struct SvgFonts {
    /// The faces, in the order fallback tries them.
    faces: Vec<Font>,
    /// The family that generic families and unnamed text resolve to.
    family: Option<EcoString>,
    /// The names of the faces, as the caller gave them.
    names: Vec<EcoString>,
    /// The database of the faces, once built.
    db: Arc<OnceLock<Built>>,
}

/// The font database of a set of faces, the faces it could read, and the
/// family that generic families and unnamed text resolve to, as the
/// database names it.
struct Built {
    db: Arc<fontdb::Database>,
    loaded: Vec<Font>,
    family: Option<String>,
}

impl SvgFonts {
    /// No fonts: text in SVG images is not drawn.
    pub fn none() -> Self {
        Self::new([], None)
    }

    /// The fonts of a project: `faces` are the faces it pins, each with a
    /// name that identifies it (such as its PostScript name and where its
    /// file is), in the order fallback tries them, and `family` is the first
    /// family of the document's `font`. Faces with bitmap or SVG colour
    /// glyphs are left out (see [`is_bitmap_or_svg_colour`]); `COLR` faces
    /// set text as the others do, their glyphs drawn in colour.
    pub fn new(faces: impl IntoIterator<Item = (EcoString, Font)>, family: Option<&str>) -> Self {
        let (names, faces) = faces
            .into_iter()
            .filter(|(_, font)| !is_bitmap_or_svg_colour(font))
            .unzip();
        Self {
            faces,
            family: family.map(EcoString::from),
            names,
            db: Arc::default(),
        }
    }

    /// Whether it has no faces that could be read, so that no text can be
    /// drawn.
    pub fn is_empty(&self) -> bool {
        self.faces.is_empty() || self.built().loaded.is_empty()
    }

    /// The font database of the faces, with every generic family set to
    /// the family of the document's `font`, for a renderer that draws SVG
    /// drawings as this writer does (`folio_render::Fonts::svg_fonts`).
    pub fn database(&self) -> Arc<fontdb::Database> {
        self.db().clone()
    }

    /// The font database of the faces.
    fn db(&self) -> &Arc<fontdb::Database> {
        &self.built().db
    }

    /// The font database of the faces and the faces it could read.
    fn built(&self) -> &Built {
        self.db.get_or_init(|| {
            let mut db = fontdb::Database::new();
            let mut loaded = Vec::new();
            for font in &self.faces {
                // Each file is read in a database of its own, as a
                // collection loads every face and only the one given is
                // kept, in the order of the faces.
                let mut scratch = fontdb::Database::new();
                let data: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(font.data().clone());
                scratch.load_font_source(fontdb::Source::Binary(data));
                let kept: Vec<fontdb::FaceInfo> = scratch
                    .faces()
                    .filter(|face| face.index == font.index())
                    .cloned()
                    .collect();
                if !kept.is_empty() {
                    loaded.push(font.clone());
                }
                for mut face in kept {
                    add_names(&mut face, font);
                    db.push_face_info(face);
                }
            }
            let family = self
                .family
                .as_ref()
                .map(|family| database_family(&db, family));
            if let Some(family) = &family {
                db.set_serif_family(family.as_str());
                db.set_sans_serif_family(family.as_str());
                db.set_cursive_family(family.as_str());
                db.set_fantasy_family(family.as_str());
                db.set_monospace_family(family.as_str());
            }
            Built {
                db: Arc::new(db),
                loaded,
                family,
            }
        })
    }

    /// Why an SVG drawing with its text in these fonts is not drawn: its
    /// filters, those on its text among them, take more work than Folio
    /// does, or its text, copied by its patterns, makes it larger than Folio
    /// reads (SPEC §14.3). `None` for a drawing that is, or is no SVG.
    pub fn refuses(&self, svg: &[u8]) -> Option<EcoString> {
        let tree = match usvg::Tree::from_data(svg, &self.options()) {
            Ok(tree) => tree,
            Err(e @ usvg::Error::TooMuchWork) => return Some(eco_format!("{e}")),
            Err(_) => return None,
        };
        (!resvg::TreeFilterWork::fits(&tree)).then(|| resvg::TOO_MUCH_WORK.into())
    }

    /// The characters of an SVG drawing's text that are not drawn, in the
    /// order of their first use. A text that finds no face to be set in
    /// (none of its families and not the document's `font` is among the
    /// faces) is not drawn: the drawing is then laid out a second time with
    /// such text set in the first face, which tells the text `usvg` would
    /// lay out. A character is missing when the drawing lays it out fewer
    /// times than that layout does (its text found no face), or when it
    /// shows it with a missing glyph and no face has it. Whitespace,
    /// control characters and characters that are drawn as nothing
    /// (Unicode's default ignorable code points) are left out.
    pub fn missing(&self, svg: &[u8]) -> Vec<char> {
        let Some(first) = self.db().faces().next().map(|face| face.id) else {
            return Vec::new();
        };
        // Whether some text found no face.
        let unset = Arc::new(AtomicBool::new(false));
        let mut options = self.options();
        let flag = unset.clone();
        options.font_resolver.select_font = Box::new(move |font, db| {
            let found = select_font(font, db);
            if found.is_none() {
                flag.store(true, Ordering::Relaxed);
            }
            found
        });
        let Ok(drawn) = usvg::Tree::from_data(svg, &options) else {
            return Vec::new();
        };
        let mut shown = Glyphs::default();
        shown.read(drawn.root());
        let laid = if unset.load(Ordering::Relaxed) {
            let mut options = self.options();
            options.font_resolver.select_font =
                Box::new(move |font, db| select_font(font, db).or(Some(first)));
            let Ok(tree) = usvg::Tree::from_data(svg, &options) else {
                return Vec::new();
            };
            let mut laid = Glyphs::default();
            laid.read(tree.root());
            laid
        } else {
            shown.clone()
        };
        let mut missing = Vec::new();
        for &c in &laid.order {
            let count = |glyphs: &Glyphs| glyphs.all.get(&c).copied().unwrap_or(0);
            let lost = count(&shown) < count(&laid)
                || (shown.notdef.contains(&c)
                    && !self.built().loaded.iter().any(|f| f.has_char(c)));
            if lost {
                missing.push(c);
            }
        }
        missing
    }

    /// The options `usvg` parses an SVG drawing with: these fonts, and
    /// images read only from `data:` URLs (SPEC §14.3).
    pub(crate) fn options(&self) -> usvg::Options<'static> {
        usvg::Options {
            image_href_resolver: usvg::ImageHrefResolver {
                resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
                resolve_string: Box::new(|_, _| None),
            },
            font_family: self
                .built()
                .family
                .clone()
                .unwrap_or_else(|| usvg::Options::default().font_family),
            fontdb: self.db().clone(),
            font_resolver: usvg::FontResolver {
                select_font: Box::new(|font, db| select_font(font, db)),
                ..usvg::FontResolver::default()
            },
            ..usvg::Options::default()
        }
    }
}

/// A family name folded as font lookup folds it: trimmed and in lower
/// case.
fn fold(name: &str) -> String {
    name.trim().to_lowercase()
}

/// The face `usvg` sets a span of text in, as its default selector
/// chooses it, but with the families a drawing names compared with the
/// faces' names as font lookup compares them, without regard to case or
/// the spaces around them (#682): each family folded, which every face
/// answers to as well ([`add_names`]), so that the closest weight, style
/// and stretch is chosen among all the faces of the family however their
/// names are spelt, then as the drawing writes it (which matters only to
/// a database whose faces lack their folded names, as `folio-render` may
/// be given); the document's font follows them all. `folio-render` sets SVG text with the same selector
/// (`image::select_font`), so that the preview shows what the PDF shows.
fn select_font(font: &usvg::Font, db: &Arc<fontdb::Database>) -> Option<fontdb::ID> {
    // The folded names of the drawing's families, in order.
    let folded: Vec<String> = font
        .families()
        .iter()
        .map(|family| match family {
            usvg::FontFamily::Named(name) => fold(name),
            _ => String::new(),
        })
        .collect();
    let mut families: Vec<fontdb::Family<'_>> = Vec::new();
    for (family, folded) in font.families().iter().zip(&folded) {
        match family {
            usvg::FontFamily::Serif => families.push(fontdb::Family::Serif),
            usvg::FontFamily::SansSerif => families.push(fontdb::Family::SansSerif),
            usvg::FontFamily::Cursive => families.push(fontdb::Family::Cursive),
            usvg::FontFamily::Fantasy => families.push(fontdb::Family::Fantasy),
            usvg::FontFamily::Monospace => families.push(fontdb::Family::Monospace),
            usvg::FontFamily::Named(name) => {
                families.push(fontdb::Family::Name(folded));
                if name != folded {
                    families.push(fontdb::Family::Name(name));
                }
            }
        }
    }
    families.push(fontdb::Family::Serif);
    let stretch = match font.stretch() {
        usvg::FontStretch::UltraCondensed => fontdb::Stretch::UltraCondensed,
        usvg::FontStretch::ExtraCondensed => fontdb::Stretch::ExtraCondensed,
        usvg::FontStretch::Condensed => fontdb::Stretch::Condensed,
        usvg::FontStretch::SemiCondensed => fontdb::Stretch::SemiCondensed,
        usvg::FontStretch::Normal => fontdb::Stretch::Normal,
        usvg::FontStretch::SemiExpanded => fontdb::Stretch::SemiExpanded,
        usvg::FontStretch::Expanded => fontdb::Stretch::Expanded,
        usvg::FontStretch::ExtraExpanded => fontdb::Stretch::ExtraExpanded,
        usvg::FontStretch::UltraExpanded => fontdb::Stretch::UltraExpanded,
    };
    let style = match font.style() {
        usvg::FontStyle::Normal => fontdb::Style::Normal,
        usvg::FontStyle::Italic => fontdb::Style::Italic,
        usvg::FontStyle::Oblique => fontdb::Style::Oblique,
    };
    db.query(&fontdb::Query {
        families: &families,
        weight: fontdb::Weight(font.weight()),
        stretch,
        style,
    })
}

/// Adds to the names a face of the font database answers to every family
/// name Folio knows its font by ([`folio_fonts::FontInfo::families`]),
/// after the database's own, so that a drawing that names a family as
/// stylesheets write it (`New Computer Modern`), or by its legacy name
/// (`Foo Light`), finds the face its name table calls otherwise
/// (`NewComputerModern10`, `Foo`). Then every name folded
/// ([`fold`]): fontdb compares names exactly, and [`select_font`] asks
/// for a drawing's names folded, so that all the faces of a family are
/// one family however their names are spelt, as in font lookup.
fn add_names(face: &mut fontdb::FaceInfo, font: &Font) {
    let push = |face: &mut fontdb::FaceInfo, name: String| {
        if !face.families.iter().any(|(known, _)| *known == name) {
            face.families
                .push((name, fontdb::Language::English_UnitedStates));
        }
    };
    for name in &font.info().families {
        push(face, name.to_string());
    }
    let folded: Vec<String> = face.families.iter().map(|(name, _)| fold(name)).collect();
    for name in folded {
        push(face, name);
    }
}

/// The name the font database knows `family`, a family of the document's
/// `font`, by: the family folded ([`fold`]), which every face that
/// answers to the family answers to too ([`add_names`]), so that the
/// closest face is chosen among all of them, as in font lookup. Else the
/// family as written, which no face has: text set in it is not drawn,
/// with a warning.
fn database_family(db: &fontdb::Database, family: &str) -> String {
    let folded = fold(family);
    let known = db
        .faces()
        .any(|face| face.families.iter().any(|(name, _)| *name == folded));
    if known { folded } else { family.to_owned() }
}

/// The font families an SVG drawing names, in the order they appear:
/// in `font-family` attributes, and in the `font-family` declarations of
/// `style` attributes and `<style>` sheets, without quotes, comments or
/// `!important`. Families named only in a `font` shorthand are not found.
pub fn svg_families(svg: &[u8]) -> Vec<String> {
    let options = usvg::roxmltree::ParsingOptions {
        allow_dtd: true,
        ..usvg::roxmltree::ParsingOptions::default()
    };
    let Some(document) = std::str::from_utf8(svg)
        .ok()
        .and_then(|svg| usvg::roxmltree::Document::parse_with_options(svg, options).ok())
    else {
        return Vec::new();
    };
    let mut families = Families::default();
    for node in document.descendants().filter(|node| node.is_element()) {
        if let Some(list) = node.attribute("font-family") {
            family_list(list, &mut families);
        }
        if let Some(style) = node.attribute("style") {
            declared_families(style, &mut families);
        }
        if node.tag_name().name() == "style" {
            // Its own text only: a `<style>` inside it is met by itself.
            for text in node.children().filter(|n| n.is_text()) {
                declared_families(text.text().unwrap_or_default(), &mut families);
            }
        }
    }
    families.names
}

/// Family names, each once, in the order they are added.
#[derive(Default)]
struct Families {
    names: Vec<String>,
    seen: HashSet<String>,
}

impl Families {
    fn add(&mut self, name: &str) {
        if !self.seen.contains(name) {
            self.seen.insert(name.to_owned());
            self.names.push(name.to_owned());
        }
    }
}

/// Adds the families of the `font-family` declarations in CSS.
fn declared_families(css: &str, out: &mut Families) {
    let css = without_font_faces(&strip_comments(css));
    let lower = css.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = lower[from..].find("font-family") {
        let begin = from + at;
        let start = begin + "font-family".len();
        from = start;
        // Only a declaration's own name, not part of another's.
        let starts = lower[..begin]
            .chars()
            .next_back()
            .is_none_or(|c| c.is_whitespace() || c == ';' || c == '{');
        let after = css[start..].trim_start();
        let Some(value) = after.strip_prefix(':').filter(|_| starts) else {
            continue;
        };
        let end = outside_quotes(value, |c| c == ';' || c == '}').unwrap_or(value.len());
        // On from the end of the value, so that each is read once.
        from = css.len() - value.len() + end;
        let mut value = value[..end].trim();
        if let Some(bang) = value.rfind('!')
            && value[bang + 1..].trim().eq_ignore_ascii_case("important")
        {
            value = value[..bang].trim_end();
        }
        family_list(value, out);
    }
}

/// CSS without its `@font-face` rules, whose `font-family` names a web
/// font rather than a family text is set in.
fn without_font_faces(css: &str) -> String {
    let lower = css.to_ascii_lowercase();
    let mut out = String::with_capacity(css.len());
    let mut from = 0;
    while let Some(at) = lower[from..].find("@font-face") {
        let at = from + at;
        out.push_str(&css[from..at]);
        from = match outside_quotes(&css[at..], |c| c == '}') {
            Some(end) => at + end + 1,
            None => css.len(),
        };
    }
    out.push_str(&css[from..]);
    out
}

/// The byte index of the first character of `text` outside quotes that
/// `stop` accepts. A backslash escapes the character after it, and a quote
/// left open ends at the end of its line, as in CSS.
fn outside_quotes(text: &str, stop: impl Fn(char) -> bool) -> Option<usize> {
    let mut quote = None;
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match quote {
            _ if c == '\\' => escaped = true,
            Some(_) if c == '\n' => quote = None,
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if stop(c) => return Some(i),
            None => {}
        }
    }
    None
}

/// CSS with its `/* … */` comments taken out.
fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(at) = comment_start(rest) {
        out.push_str(&rest[..at]);
        rest = rest[at + 2..]
            .split_once("*/")
            .map_or("", |(_, after)| after);
    }
    out.push_str(rest);
    out
}

/// The byte index of the first `/*` of CSS outside quotes.
fn comment_start(css: &str) -> Option<usize> {
    let mut from = 0;
    loop {
        let at = from + outside_quotes(&css[from..], |c| c == '/')?;
        if css[at..].starts_with("/*") {
            return Some(at);
        }
        from = at + 1;
    }
}

/// Adds the families of a comma-separated list, where a quoted name may
/// hold commas.
fn family_list(list: &str, out: &mut Families) {
    let mut names = Vec::new();
    let mut name = String::new();
    let mut quote = None;
    let mut chars = list.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            name.extend(chars.next());
            continue;
        }
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), _) if c == q => quote = None,
            (None, ',') => names.push(std::mem::take(&mut name)),
            _ => name.push(c),
        }
    }
    names.push(name);
    for name in names {
        let name = name.trim();
        if !name.is_empty() {
            out.add(name);
        }
    }
}

/// The characters of a drawing's laid-out glyphs: how many times each is
/// laid out by some glyph, those shown by a missing glyph, and their order
/// of first use. Whitespace, control characters and default ignorable code
/// points are left out.
#[derive(Debug, Default, Clone)]
struct Glyphs {
    all: BTreeMap<char, usize>,
    notdef: BTreeSet<char>,
    order: Vec<char>,
}

impl Glyphs {
    /// Reads the glyphs of a group, its nested drawings included.
    fn read(&mut self, group: &usvg::Group) {
        for node in group.children() {
            match node {
                usvg::Node::Group(inner) => self.read(inner),
                usvg::Node::Text(text) => {
                    for span in text.layouted() {
                        for glyph in &span.positioned_glyphs {
                            self.glyph(glyph.id.0 != 0, &glyph.text);
                        }
                    }
                }
                _ => {}
            }
            node.subroots(|sub| self.read(sub));
        }
    }

    /// Notes the characters of a glyph's cluster.
    fn glyph(&mut self, drawn: bool, text: &str) {
        for c in text.chars() {
            if c.is_whitespace() || c.is_control() || ignorable(c) {
                continue;
            }
            let all = self.all.entry(c).or_insert(0);
            if *all == 0 {
                self.order.push(c);
            }
            *all += 1;
            if !drawn {
                self.notdef.insert(c);
            }
        }
    }
}

/// Whether a character is a default ignorable code point of Unicode,
/// which a font draws as nothing: soft hyphens, joiners, bidi controls,
/// variation selectors, tags and their reserved neighbours.
fn ignorable(c: char) -> bool {
    matches!(
        u32::from(c),
        0xAD | 0x34F
            | 0x61C
            | 0x115F..=0x1160
            | 0x17B4..=0x17B5
            | 0x180B..=0x180F
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x206F
            | 0x3164
            | 0xFE00..=0xFE0F
            | 0xFEFF
            | 0xFFA0
            | 0xFFF0..=0xFFF8
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0000..=0xE0FFF
    )
}

/// Whether a face draws colour glyphs as bitmaps or SVG drawings: it has
/// a `CBDT`, `sbix` or `SVG ` table, or plain bitmaps (`EBDT`, `bdat`) and
/// no outlines (`glyf`, `CFF `, `CFF2`). Such faces are left out of SVG text:
/// Folio's copy of `usvg` draws no bitmap or SVG glyphs, whose bitmaps
/// would escape the limits that figures' rasters are held to and whose
/// drawings could name other files (SPEC §14.3), and these faces often
/// have no outlines to draw instead. `COLR` faces, whose glyphs are
/// outlines in colour, are kept.
pub fn is_bitmap_or_svg_colour(font: &Font) -> bool {
    has_colour_table(font.data(), font.index()).unwrap_or(false)
}

/// Whether the face at `index` of a font file has a bitmap or SVG colour
/// table, read from the file's table directory; `None` when the file is
/// not readable as one.
fn has_colour_table(data: &[u8], index: u32) -> Option<bool> {
    let u32_at = |at: usize| -> Option<u32> {
        Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
    };
    let u16_at = |at: usize| -> Option<u16> {
        Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
    };
    // A collection lists the offset of each face's directory.
    let start = if data.get(0..4)? == b"ttcf" {
        if index >= u32_at(8)? {
            return None;
        }
        usize::try_from(u32_at(12 + 4 * usize::try_from(index).ok()?)?).ok()?
    } else {
        0
    };
    let tables = usize::from(u16_at(start + 4)?);
    let tags: Vec<&[u8]> = (0..tables)
        .filter_map(|i| data.get(start + 12 + 16 * i..start + 16 + 16 * i))
        .collect();
    let has = |names: &[&[u8; 4]]| tags.iter().any(|tag| names.iter().any(|n| *tag == &n[..]));
    // Colour bitmaps or drawings, or bitmaps (`EBDT`, `bdat`) with no
    // outlines to draw instead.
    Some(
        has(&[b"CBDT", b"sbix", b"SVG "])
            || (has(&[b"EBDT", b"bdat"]) && !has(&[b"glyf", b"CFF ", b"CFF2"])),
    )
}

impl Debug for SvgFonts {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.debug_struct("SvgFonts")
            .field("family", &self.family)
            .field("faces", &self.names)
            .finish()
    }
}

/// Fonts are equal when their faces are, file bytes included, so that a
/// font file changed under the same name is another set of fonts.
impl PartialEq for SvgFonts {
    fn eq(&self, other: &Self) -> bool {
        self.family == other.family && self.names == other.names && self.faces == other.faces
    }
}

impl Eq for SvgFonts {}

impl Hash for SvgFonts {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.family.hash(state);
        self.names.hash(state);
        self.faces.hash(state);
    }
}

#[cfg(test)]
mod tests {
    use folio_fonts::bundled;

    use super::*;

    /// A font file's table directory naming `tags`, with no tables behind
    /// them.
    fn directory(tags: &[&[u8; 4]]) -> Vec<u8> {
        let mut out = vec![0, 1, 0, 0];
        out.extend(u16::try_from(tags.len()).unwrap().to_be_bytes());
        out.extend([0; 6]);
        for tag in tags {
            out.extend(*tag);
            out.extend([0; 12]);
        }
        out
    }

    /// The faces of the glyphs of a group's text, nested drawings included.
    fn collect_fonts(group: &usvg::Group, out: &mut Vec<fontdb::ID>) {
        for node in group.children() {
            match node {
                usvg::Node::Group(inner) => collect_fonts(inner, out),
                usvg::Node::Text(text) => out.extend(
                    text.layouted()
                        .iter()
                        .flat_map(|span| &span.positioned_glyphs)
                        .map(|glyph| glyph.font),
                ),
                _ => {}
            }
        }
    }

    #[test]
    fn colour_tables_are_found() {
        assert_eq!(
            has_colour_table(&directory(&[b"cmap", b"glyf"]), 0),
            Some(false)
        );
        assert_eq!(
            has_colour_table(&directory(&[b"cmap", b"COLR"]), 0),
            Some(false)
        );
        assert_eq!(
            has_colour_table(&directory(&[b"cmap", b"CBDT"]), 0),
            Some(true)
        );
        assert_eq!(has_colour_table(&directory(&[b"SVG "]), 0), Some(true));
        // Plain bitmaps are left out only without outlines to draw instead.
        assert_eq!(
            has_colour_table(&directory(&[b"EBDT", b"EBLC", b"cmap"]), 0),
            Some(true)
        );
        assert_eq!(
            has_colour_table(&directory(&[b"EBDT", b"EBLC", b"cmap", b"glyf"]), 0),
            Some(false)
        );
        assert_eq!(
            has_colour_table(&directory(&[b"bdat", b"cmap"]), 0),
            Some(true)
        );
        assert_eq!(has_colour_table(b"no", 0), None);
        // A collection names each face's directory.
        let face = directory(&[b"sbix"]);
        let mut collection = b"ttcf\0\x01\0\0\0\0\0\x01\0\0\0\x10".to_vec();
        collection.extend(face);
        assert_eq!(has_colour_table(&collection, 0), Some(true));
        assert_eq!(has_colour_table(&collection, 1), None);
    }

    #[test]
    fn bundled_faces_set_svg_text() {
        let faces: Vec<(EcoString, Font)> = bundled()
            .iter()
            .flat_map(|family| family.faces().map(<[Font]>::to_vec).unwrap_or_default())
            .map(|font| (font.info().postscript_name.clone(), font))
            .collect();
        assert!(faces.iter().all(|(_, font)| !is_bitmap_or_svg_colour(font)));
        let fonts = SvgFonts::new(faces.clone(), Some("Source Serif 4"));
        assert!(!fonts.is_empty());
        assert_eq!(fonts.db().len(), faces.len());
        let options = fonts.options();
        assert_eq!(options.font_family, "source serif 4");
        assert_eq!(
            fonts.db().family_name(&fontdb::Family::SansSerif),
            "source serif 4"
        );
        // Equal sets of faces are equal; another family is not.
        assert_eq!(fonts, SvgFonts::new(faces.clone(), Some("Source Serif 4")));
        assert_ne!(fonts, SvgFonts::new(faces.clone(), Some("Source Sans 3")));
        assert!(SvgFonts::none().is_empty());
        // A family that the faces' name tables call otherwise is one of
        // the names the faces answer to (#568, #626).
        let modern = SvgFonts::new(faces.clone(), Some("new computer modern"));
        let named = modern.options().font_family;
        assert_eq!(named, "new computer modern");
        assert_eq!(modern.db().family_name(&fontdb::Family::Serif), named);
        // A drawing that names a family as stylesheets write it is set in
        // its faces, not in the document's font (#626).
        let serif = SvgFonts::new(faces, Some("Source Serif 4"));
        let face_of = |fonts: &SvgFonts, svg: &str| {
            let tree = usvg::Tree::from_data(svg.as_bytes(), &fonts.options()).unwrap();
            let mut ids = Vec::new();
            collect_fonts(tree.root(), &mut ids);
            ids.iter()
                .map(|&id| fonts.db().face(id).unwrap().post_script_name.clone())
                .collect::<Vec<_>>()
        };
        let drawn = face_of(
            &serif,
            "<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'>\
             <text y='8' font-family='New Computer Modern'>F</text></svg>",
        );
        assert_eq!(drawn.len(), 1);
        assert!(drawn[0].starts_with("NewCM10-"), "{drawn:?}");
        // Whatever its case, and with spaces around it (#682).
        let drawn = face_of(
            &serif,
            "<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'>\
             <text y='8' font-family=' new computer MODERN , serif'>F</text></svg>",
        );
        assert!(drawn[0].starts_with("NewCM10-"), "{drawn:?}");
        // Text in a family that the faces name in another case is not
        // missing.
        let lower = "<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'>\
                     <text y='8' font-family=\"'source sans 3'\">Fx</text></svg>";
        let elsewhere_lower = SvgFonts::new(
            bundled()
                .iter()
                .flat_map(|family| family.faces().map(<[Font]>::to_vec).unwrap_or_default())
                .map(|font| (font.info().postscript_name.clone(), font)),
            Some("Nope"),
        );
        assert!(elsewhere_lower.missing(lower.as_bytes()).is_empty());
        let unnamed = "<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'>\
                       <text y='8'>Fx</text><text font-family='serif'>Fx</text></svg>";
        assert!(modern.missing(unnamed.as_bytes()).is_empty());
        // Text no face has is found; text a face has is not.
        let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'>\
                   <text y='8'>F \u{529b}</text></svg>";
        let fonts = SvgFonts::new(
            bundled()
                .iter()
                .flat_map(|family| family.faces().map(<[Font]>::to_vec).unwrap_or_default())
                .map(|font| (font.info().postscript_name.clone(), font)),
            Some("Source Serif 4"),
        );
        assert_eq!(fonts.missing(svg.as_bytes()), ['\u{529b}']);
        assert_eq!(
            svg_families(
                b"<!DOCTYPE svg><svg xmlns='http://www.w3.org/2000/svg'>\
                  <style>@font-face { font-family: W; src: url(w) }\
                  @font-face { font-family: V; src: url('v}/*') }\
                  text { font-family: 'D, E' /* x */ ! Important; --my-font-family: Z }</style>\
                  <text font-family=\"'A B', serif\"/>\
                  <g style='fill: red; font-family: C'/>\
                  <g style=\"font-family: 'X;Y', serif\"/>\
                  <g style=\"font-family: 'It\\'s'; fill: red\"/></svg>"
            ),
            ["D, E", "A B", "serif", "C", "X;Y", "It's"]
        );
        // Text in a branch of a switch that is not drawn is not missing;
        // a family the project lacks falls back to the document's.
        let switch = "<svg xmlns='http://www.w3.org/2000/svg'><switch><g/>\
                      <text>\u{529b}</text></switch><text font-family='Nope'>Fx</text></svg>";
        assert!(fonts.missing(switch.as_bytes()).is_empty());
        // Text whose families and the document's are not among the faces
        // is not drawn.
        let elsewhere = SvgFonts::new(
            bundled()
                .iter()
                .flat_map(|family| family.faces().map(<[Font]>::to_vec).unwrap_or_default())
                .map(|font| (font.info().postscript_name.clone(), font)),
            Some("Nope"),
        );
        assert_eq!(elsewhere.missing(switch.as_bytes()), ['F', 'x']);
        // Text drawn in one place does not stand for the same text not
        // drawn in another.
        let twice = "<svg xmlns='http://www.w3.org/2000/svg'>\
                     <text font-family=\"'Source Sans 3'\">Fx</text><text>Fx</text></svg>";
        assert_eq!(elsewhere.missing(twice.as_bytes()), ['F', 'x']);
        let named = "<svg xmlns='http://www.w3.org/2000/svg'>\
                     <text font-family=\"'Source Sans 3'\">Fx</text></svg>";
        assert_eq!(elsewhere.missing(named.as_bytes()), Vec::<char>::new());
        // A soft hyphen draws nothing, so it is not missing.
        let soft = "<svg xmlns='http://www.w3.org/2000/svg'><text y='8'>a\u{ad}b</text></svg>";
        assert!(fonts.missing(soft.as_bytes()).is_empty());
        // Without faces nothing is missing, as nothing is laid out.
        assert!(SvgFonts::none().missing(svg.as_bytes()).is_empty());
        assert!(
            fonts
                .missing(b"<svg xmlns='http://www.w3.org/2000/svg'/>")
                .is_empty()
        );
    }
    /// The bundled faces, in a document in Source Serif 4.
    fn bundled_fonts() -> SvgFonts {
        SvgFonts::new(
            bundled()
                .iter()
                .flat_map(|family| family.faces().map(<[Font]>::to_vec).unwrap_or_default())
                .map(|font| (font.info().postscript_name.clone(), font)),
            Some("Source Serif 4"),
        )
    }

    /// The text of a drawing's glyphs, in the order they are set.
    fn glyph_text(fonts: &SvgFonts, text: &str) -> String {
        fn read(group: &usvg::Group, out: &mut String) {
            for node in group.children() {
                match node {
                    usvg::Node::Group(inner) => read(inner, out),
                    usvg::Node::Text(text) => out.extend(
                        text.layouted()
                            .iter()
                            .flat_map(|span| &span.positioned_glyphs)
                            .map(|glyph| glyph.text.as_str()),
                    ),
                    _ => {}
                }
            }
        }
        let svg = format!(
            "<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'>\
             <text y='8' font-family='New Computer Modern'>{text}</text></svg>"
        );
        let tree = usvg::Tree::from_data(svg.as_bytes(), &fonts.options()).unwrap();
        let mut out = String::new();
        read(tree.root(), &mut out);
        out
    }

    /// A span's font may join letters that the font of the text around it
    /// does not, or the other way round: each letter is set once (#1865).
    #[test]
    fn spans_in_other_fonts_keep_their_letters() {
        let fonts = bundled_fonts();
        let families = [
            "New Computer Modern",
            "Source Serif 4",
            "Source Sans 3",
            "STIX Two Text",
            "Source Code Pro",
        ];
        for text in [
            "office",
            "e\u{301}",
            "ffi",
            "xe\u{301}\u{323}",
            "fi e\u{301} fl",
        ] {
            for family in families {
                for other in families {
                    let spans = format!(
                        "{text}<tspan font-family='{family}'>{text}</tspan>{text}\
                         <tspan font-family='{other}'>{text}</tspan>"
                    );
                    let set = glyph_text(&fonts, &spans);
                    assert_eq!(set, text.repeat(4), "{family}, {other}");
                }
            }
        }
        // A span that ends inside letters another font joins.
        let set = glyph_text(&fonts, "of<tspan font-family='Source Sans 3'>fi</tspan>ce");
        assert_eq!(set, "office");
    }

    /// Families are read in time that grows with the drawing, however its
    /// style sheets are nested, end or repeat (#1865).
    #[test]
    fn families_of_long_drawings() {
        let start = std::time::Instant::now();
        let families = |body: &str| {
            svg_families(format!("<svg xmlns='http://www.w3.org/2000/svg'>{body}</svg>").as_bytes())
        };
        let nested = format!(
            "{}*{{font-family:A}}{}",
            "<style>".repeat(80_000),
            "</style>".repeat(80_000)
        );
        assert_eq!(families(&nested), ["A"]);
        assert_eq!(
            families(
                "<style>a{font-family:A}<style>b{font-family:B}</style>c{font-family:C}</style>"
            ),
            ["A", "C", "B"]
        );
        let endless = format!("<style>a{{{}</style>", "font-family:".repeat(80_000));
        assert_eq!(families(&endless).len(), 1);
        let many: String = (0..80_000)
            .map(|i| format!("<g font-family='F{i}'/>"))
            .collect();
        assert_eq!(families(&many).len(), 80_000);
        assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
    }

    /// Long texts are laid out in time that grows with their length, in one
    /// span or many, along a path or not; texts whose every span shapes all
    /// of a long text again are refused (#1865).
    #[test]
    fn long_texts() {
        let start = std::time::Instant::now();
        let fonts = bundled_fonts();
        let refuses = |defs: &str, body: &str| {
            let svg = format!(
                "<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'>\
                 <defs>{defs}</defs>{body}</svg>"
            );
            fonts.refuses(svg.as_bytes())
        };
        let words = "Lorem ipsum ".repeat(40_000);
        assert_eq!(refuses("", &format!("<text>{words}</text>")), None);
        let words = "Lorem ipsum ".repeat(10_000);
        let stretched = format!("<text textLength='900'>{words}</text>");
        assert_eq!(refuses("", &stretched), None);
        let path = format!("<path id='p' d='M0 0{}'/>", "l9 9l9-9".repeat(10_000));
        let along = format!("<text><textPath href='#p'>{words}</textPath></text>");
        assert_eq!(refuses(&path, &along), None);

        // A chunk for each letter, each of which looks for its place.
        let placed = |x: &str| {
            let (xs, letters) = (x.repeat(5_000), "a".repeat(5_000));
            format!("<text x='{xs}'><textPath href='#p'>{letters}</textPath></text>")
        };
        assert_eq!(refuses(&path, &placed("0 ")), None);
        assert!(refuses(&path, &placed("1e9 ")).is_some_and(|why| why.contains("too many ways")));

        // Where no number is fine enough for the scale, or the curve is as
        // long as numbers go.
        for (scale, size) in [("1e18", "90"), ("1e30", "90"), ("1", "9e20"), ("1", "9e30")] {
            let curve = format!("<path id='p' d='M0 0c0 {size} {size} {size} {size} 0'/>");
            let text = "<text font-size='5'><textPath href='#p'>ab</textPath></text>";
            let scaled = format!("<g transform='scale({scale})'>{text}</g>");
            assert_eq!(refuses(&curve, &scaled), None);
        }

        let families = ["Source Serif 4", "Source Sans 3", "STIX Two Text"];
        let spans: String = (0..10_000)
            .map(|i| {
                let (family, size) = (families[i % 3], 10 + i % 7);
                format!("<tspan font-family='{family}' font-size='{size}'>Lorem ipsum </tspan>")
            })
            .collect();
        let decorated = format!("<text text-decoration='underline'>{spans}</text>");
        assert_eq!(refuses("", &decorated), None);

        let shifted: String = (0..10_000)
            .map(|i| format!("<tspan baseline-shift='{i}'>Lorem ipsum </tspan>"))
            .collect();
        assert_eq!(refuses("", &format!("<text>{shifted}</text>")), None);
        // Down the page, the bounds of the text are found again for each.
        let down = format!("<text writing-mode='tb'>{shifted}</text>");
        assert!(refuses("", &down).is_some_and(|why| why.contains("set in too many ways")));
        assert!(start.elapsed().as_secs() < 60, "{:?}", start.elapsed());
    }
}
