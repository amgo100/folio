//! Word templates (`.dotx`, or a `.docx` used as one) for `docx-template`
//! (SPEC §11.2, D-111-1): reading one, and writing a document on it.
//!
//! The file is untrusted. It is read within the limits of a PowerPoint
//! template ([`crate::template::Limits`]): its size, the number of its
//! entries, what they unpack to and how far each is compressed, and how
//! deeply its XML nests. Only the parts a template lends are read: its
//! styles, theme and numbering, and the page setup, headers and footers of
//! its last section, with the pictures those name. The template's own text
//! is not read. A part it lends that reaches outside the document, other than
//! by a link to a web page or an email address, makes the template
//! unusable (SPEC §14.3, D-1825-1).
//!
//! A document on a template ([`DocxTemplate`]) is written so:
//!
//! - **Styles**: the template's `styles.xml` as it is, its `docDefaults`
//!   in the document's language. Each of the document's paragraph,
//!   character and table styles whose name the template has, compared
//!   without regard to case as Word compares names, is the template's: the
//!   document's own definition is left out and what named it names the
//!   template's style. The others are the document's, added after the
//!   template's under ids and names the template does not use, and based
//!   on the template's styles where they were based on a style it has.
//! - **Theme**: the template's, with its pictures, and with the colour
//!   slots and fonts the document maps itself (`@export theme`) put in.
//! - **Numbering**: the template's `numbering.xml`, which its styles and
//!   headers may name, with the pictures of its bullets, and with the
//!   document's own lists after its lists and instances under ids it does
//!   not use.
//! - **Page setup**: the template's page size where the document's
//!   stylesheets do not declare one, and its margins and header and footer
//!   distances where they declare none.
//! - **Headers and footers**: a section with no header of its own takes
//!   the template's headers, and one with no footer its footers; one with
//!   neither takes the template's first-page ones too.
//!
//! The mapping report ([`crate::report::ReportItem::Style`]) says where
//! each of the document's styles landed.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::sync::Arc;

use quick_xml::events::{BytesStart, Event};

use super::numbering::Numbering;
use super::sections::{PageSetup, Section};
use super::styles::{
    Align, BuiltinStyle, FontRef, LineHeight, ParagraphFormat, ParagraphStyle, RunFormat,
    StyleKind, style_id,
};
use super::tables::TableStyle;
use super::{Block, Docx, Inline, Paragraph};
use crate::ns;
use crate::omml::Enlarge;
use crate::opc::{Error, Package, PartId, RelId, content_type, rel_type};
use crate::outside::Check;
use crate::report::{ExportReport, ReportStyleKind, StyleOrigin};
use crate::template::{
    Archive, Limits, TemplateError, TemplatePart, TemplateRel, attr, local, relationship_id, walk,
};
use crate::theme::{ColorSlot, FontSlot, Rgb, Theme};
use crate::xml::XmlWriter;

/// Why a Word template cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DotxError {
    /// The file is not a zip file.
    NotZip,
    /// The file breaks a limit: which one.
    Limit(String),
    /// A part the template needs is missing: its name.
    Missing(String),
    /// A part could not be read or is not well-formed XML: its name.
    Malformed(String),
    /// The package holds no Word document.
    NotDocument,
    /// Its styles part is not a `w:styles` element of WordprocessingML's
    /// transitional namespace, as Word writes it: its name.
    Styles(String),
    /// A part that would be copied reaches outside the document, as a
    /// linked picture or an `INCLUDETEXT` field does, other than by a link
    /// to a web page or an email address (SPEC §14.3, D-1825-1).
    Outside {
        /// The part's name.
        part: String,
        /// What reaches outside it.
        what: String,
    },
}

impl fmt::Display for DotxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotZip => f.write_str("the template is not a Word file (no zip archive)"),
            Self::Limit(what) => write!(f, "the template is too large: {what}"),
            Self::Missing(name) => write!(f, "the template has no part `{name}`"),
            Self::Malformed(name) => write!(f, "the template's part `{name}` cannot be read"),
            Self::NotDocument => f.write_str("the template holds no Word document"),
            Self::Styles(name) => write!(
                f,
                "the template's styles (`{name}`) are not written as Word writes them"
            ),
            Self::Outside { part, what } => write!(
                f,
                "the template's part `{part}` reaches outside the document: {what}"
            ),
        }
    }
}

impl std::error::Error for DotxError {}

impl From<TemplateError> for DotxError {
    fn from(error: TemplateError) -> Self {
        match error {
            TemplateError::NotZip => Self::NotZip,
            TemplateError::Limit(what) => Self::Limit(what),
            TemplateError::Missing(name) => Self::Missing(name),
            TemplateError::Malformed(name) => Self::Malformed(name),
            TemplateError::Outside { part, what } => Self::Outside { part, what },
            _ => Self::NotDocument,
        }
    }
}

/// What a style of a template styles (`w:type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DotxStyleKind {
    /// Paragraphs.
    Paragraph,
    /// Runs.
    Character,
    /// Tables.
    Table,
    /// Lists (`numbering`).
    Numbering,
}

/// A style of a template, with the formatting Folio reads of it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DotxStyle {
    /// Its id.
    pub id: String,
    /// Its name, which Word shows and Folio matches export names with.
    pub name: String,
    /// What it styles.
    pub kind: DotxStyleKind,
    /// Whether it is the default style of its kind.
    pub default: bool,
    /// The id of the style it is based on.
    pub based_on: Option<String>,
    /// The id of the style it is linked to: a paragraph style's character
    /// style, or the other way round.
    pub link: Option<String>,
    /// Its own text formatting, as far as Folio models it.
    pub run: RunFormat,
    /// Its own text formatting, as the template writes it.
    pub look: Vec<RunProperty>,
    /// Its own paragraph formatting, as far as Folio models it.
    pub paragraph: ParagraphFormat,
    /// Its own tab stops, in twentieths of a point from the text's start.
    pub tab_stops: Vec<i32>,
}

/// A text property as a template writes it: an element of a `w:rPr`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RunProperty {
    /// The element's name, one of [`RUN_PROPERTIES`].
    name: &'static str,
    /// Its attributes in Word's own namespace, with their prefix.
    attrs: Vec<(String, String)>,
}

/// The elements of a `w:rPr` that say how text looks, in the order the
/// schema wants them.
const RUN_PROPERTIES: [&str; 33] = [
    "w:rFonts",
    "w:b",
    "w:bCs",
    "w:i",
    "w:iCs",
    "w:caps",
    "w:smallCaps",
    "w:strike",
    "w:dstrike",
    "w:outline",
    "w:shadow",
    "w:emboss",
    "w:imprint",
    "w:noProof",
    "w:snapToGrid",
    "w:vanish",
    "w:color",
    "w:spacing",
    "w:w",
    "w:kern",
    "w:position",
    "w:sz",
    "w:szCs",
    "w:highlight",
    "w:u",
    "w:effect",
    "w:bdr",
    "w:shd",
    "w:vertAlign",
    "w:rtl",
    "w:cs",
    "w:em",
    "w:lang",
];

impl RunProperty {
    /// The property an element writes, if it is one.
    fn read(start: &BytesStart<'_>) -> Option<Self> {
        let name = RUN_PROPERTIES
            .into_iter()
            .find(|n| *n == start.name().as_ref())?;
        let attrs = start
            .attributes()
            .flatten()
            .map(|a| a.key.as_ref().to_owned())
            .filter(|key| key.starts_with("w:"))
            .filter_map(|key| Some((key.clone(), attr(start, local_name(&key))?)))
            .collect();
        Some(Self { name, attrs })
    }

    /// Adds what a base style's property of the same name says beside it:
    /// the fonts of the scripts it gives none for, and the languages.
    fn merge(&mut self, base: &Self) {
        if !matches!(self.name, "w:rFonts" | "w:lang") {
            return;
        }
        // A theme's font outranks a named one, so a script this names a
        // font for either way takes neither from the base.
        let script = |key: &str| match key {
            "w:cstheme" => "w:cs".to_owned(),
            _ => key.trim_end_matches("Theme").to_owned(),
        };
        let own: Vec<String> = self.attrs.iter().map(|(k, _)| script(k)).collect();
        let more = base.attrs.iter().filter(|(k, _)| !own.contains(&script(k)));
        self.attrs.extend(more.cloned());
    }

    /// Writes the element.
    pub(crate) fn write(&self, w: &mut XmlWriter) {
        let attrs: Vec<(&str, &str)> = self
            .attrs
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        w.empty(self.name, &attrs);
    }
}

/// A template's styles part.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DotxStyles {
    /// The part's bytes.
    pub bytes: Vec<u8>,
    /// Its styles, in order.
    pub styles: Vec<DotxStyle>,
    /// Its `docDefaults` text formatting.
    pub run: RunFormat,
    /// Its `docDefaults` paragraph formatting.
    pub paragraph: ParagraphFormat,
}

impl DotxStyles {
    /// The style of a kind whose name is `name`, compared as Word compares
    /// names: without regard to case.
    pub fn named(&self, kind: DotxStyleKind, name: &str) -> Option<&DotxStyle> {
        let name = name.to_lowercase();
        self.styles
            .iter()
            .find(|s| s.kind == kind && s.name.to_lowercase() == name)
    }

    /// The style of an id.
    pub fn by_id(&self, id: &str) -> Option<&DotxStyle> {
        self.styles.iter().find(|s| s.id == id)
    }

    /// The default style of a kind.
    pub fn default_of(&self, kind: DotxStyleKind) -> Option<&DotxStyle> {
        self.styles.iter().find(|s| s.kind == kind && s.default)
    }
}

/// The headers, or the footers, of a template's last section: the name of
/// each kind's part.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct DotxFurniture {
    /// Every page's, or odd pages'.
    pub default: Option<String>,
    /// The first page's, where the section has a title page.
    pub first: Option<String>,
    /// Even pages'.
    pub even: Option<String>,
}

impl DotxFurniture {
    /// Whether it names no part.
    pub fn is_empty(&self) -> bool {
        self.default.is_none() && self.first.is_none() && self.even.is_none()
    }
}

/// What a Word template lends a document.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Dotx {
    /// Its styles part, if it has one.
    pub styles: Option<DotxStyles>,
    /// Its theme part, if it has one.
    pub theme: Option<TemplatePart>,
    /// The theme's heading and body fonts (latin typefaces).
    pub theme_fonts: Option<(String, String)>,
    /// Its numbering part, if it has one.
    pub numbering: Option<TemplatePart>,
    /// The page size and margins of its last section, if it gives them.
    pub page: Option<PageSetup>,
    /// Whether its last section's first page has its own header and
    /// footer.
    pub title_page: bool,
    /// Its last section's headers.
    pub headers: DotxFurniture,
    /// Its last section's footers.
    pub footers: DotxFurniture,
    /// The header and footer parts, and the pictures that they, the theme
    /// and the numbering name, by name.
    pub parts: BTreeMap<String, TemplatePart>,
    /// Whether the package holds macros (a `.dotm`), which are never
    /// copied.
    pub macros: bool,
    /// The parts the headers, footers, theme and numbering name that Folio
    /// does not copy, such as embedded objects and charts: their names. A
    /// writer cannot use a template with any.
    pub unsupported: Vec<String>,
}

/// Whether a relationship of a part Folio copies names one it copies too:
/// an image (hyperlinks point outside the package and are kept as they
/// are).
fn lent(rel: &TemplateRel) -> bool {
    rel.external || rel.kind.rsplit('/').next() == Some("image")
}

/// Reads a Word template.
pub fn read_dotx(file: &[u8], limits: Limits) -> Result<Dotx, DotxError> {
    let mut archive = Archive::open(file, limits)?;
    let root = archive.read("_rels/.rels")?.ok_or(DotxError::NotDocument)?;
    let root = crate::template::parse_rels(&root, "", "_rels/.rels", limits, &mut 0)?;
    let main = root
        .iter()
        .find(|r| !r.external && r.kind.ends_with("/officeDocument"))
        .ok_or(DotxError::NotDocument)?
        .target
        .clone();
    let document = archive.part(&main)?;
    let check = Check::new(limits);
    let mut dotx = Dotx {
        macros: archive.has_macros(),
        ..Dotx::default()
    };
    let mut body = false;
    let mut furniture: Vec<(bool, String, String)> = Vec::new();
    let mut page: Option<PageSetup> = None;
    let mut sized = false;
    walk(&document.bytes, &document.name, limits, |path, start, _| {
        let name = local(start);
        if path.is_empty() {
            body = name == "document";
            return;
        }
        // The body's own `w:sectPr`: the last section's.
        let in_section = path.len() == 3 && path[1] == "body" && path[2] == "sectPr";
        if !in_section {
            return;
        }
        match name {
            "headerReference" | "footerReference" => {
                if let Some(id) = relationship_id(start) {
                    let kind = attr(start, "type").unwrap_or_else(|| "default".into());
                    furniture.push((name == "headerReference", kind, id));
                }
            }
            "pgSz" => {
                let n = |k| twips_attr(start, k);
                if let (Some(w), Some(h)) = (n("w"), n("h")) {
                    let side = |v: i64| v.clamp(1_440, 31_680) as u32;
                    let page = page.get_or_insert_with(PageSetup::default);
                    page.width = side(w);
                    page.height = side(h);
                    sized = true;
                }
            }
            "pgMar" => {
                let page = page.get_or_insert_with(PageSetup::default);
                let n = |k| twips_attr(start, k).map(|v| v.unsigned_abs().min(31_680) as u32);
                if let Some(v) = n("top") {
                    page.top = v;
                }
                if let Some(v) = n("right") {
                    page.right = v;
                }
                if let Some(v) = n("bottom") {
                    page.bottom = v;
                }
                if let Some(v) = n("left") {
                    page.left = v;
                }
                if let Some(v) = n("header") {
                    page.header = v;
                }
                if let Some(v) = n("footer") {
                    page.footer = v;
                }
            }
            "titlePg" => dotx.title_page = on(start),
            _ => {}
        }
    })?;
    if !body {
        return Err(DotxError::NotDocument);
    }
    // A section that says its margins but not its size is on Word's
    // default page, which is Letter.
    if let Some(page) = &mut page
        && !sized
    {
        page.width = 12_240;
        page.height = 15_840;
    }
    dotx.page = page;

    let related = |kind: &str| {
        document
            .rels
            .iter()
            .find(|r| !r.external && r.kind.rsplit('/').next() == Some(kind))
            .map(|r| r.target.clone())
    };
    if let Some(name) = related("styles") {
        let part = archive.part(&name)?;
        dotx.styles = Some(read_styles(part, limits, &check)?);
    }
    if let Some(name) = related("theme") {
        let part = archive.part(&name)?;
        dotx.theme_fonts = theme_fonts(&part, limits)?;
        check.part(&part)?;
        dotx.theme = Some(part);
    }
    if let Some(name) = related("numbering") {
        let part = archive.part(&name)?;
        // Read to check it nests within the limits, and that the
        // document's lists can be put in after its own.
        walk(&part.bytes, &part.name, limits, |_, _, _| {})?;
        if scan_numbering(&part.bytes).is_none() {
            return Err(TemplateError::Malformed(part.name.clone()).into());
        }
        check.part(&part)?;
        dotx.numbering = Some(part);
    }

    // The headers and footers, and what they name.
    let mut queue: Vec<String> = Vec::new();
    for (header, kind, id) in furniture {
        let Some(rel) = document.rels.iter().find(|r| r.id == id && !r.external) else {
            continue;
        };
        let set = match header {
            true => &mut dotx.headers,
            false => &mut dotx.footers,
        };
        let slot = match kind.as_str() {
            "first" => &mut set.first,
            "even" => &mut set.even,
            _ => &mut set.default,
        };
        *slot = Some(rel.target.clone());
        queue.push(rel.target.clone());
    }
    let furniture_parts: BTreeSet<String> = queue.iter().cloned().collect();
    // Queues the pictures a part names, and notes what is not copied.
    let mut follow = |part: &TemplatePart, queue: &mut Vec<String>| {
        for rel in part.rels.iter().filter(|rel| !rel.external) {
            // A header is no picture too: it is read as markup alone.
            if lent(rel) && !furniture_parts.contains(&rel.target) {
                queue.push(rel.target.clone());
            } else if !dotx.unsupported.contains(&rel.target) {
                dotx.unsupported.push(rel.target.clone());
            }
        }
    };
    for part in dotx.theme.iter().chain(&dotx.numbering) {
        follow(part, &mut queue);
    }
    let mut seen = BTreeSet::new();
    while let Some(name) = queue.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        let part = archive.part(&name)?;
        if furniture_parts.contains(&name) {
            check.part(&part)?;
        } else {
            check.image(&part)?;
        }
        follow(&part, &mut queue);
        dotx.parts.insert(name, part);
    }
    dotx.unsupported.sort();
    Ok(dotx)
}

/// A twips attribute (`w:w`, `w:top`), which may be negative.
fn twips_attr(start: &BytesStart<'_>, key: &str) -> Option<i64> {
    attr(start, key).and_then(|v| v.trim().parse::<i64>().ok())
}

/// An on/off property (`<w:b/>`, `<w:b w:val="0"/>`).
fn on(start: &BytesStart<'_>) -> bool {
    !matches!(attr(start, "val").as_deref(), Some("0" | "false" | "off"))
}

/// Reads a styles part: checks its root and reads its styles.
fn read_styles(part: TemplatePart, limits: Limits, check: &Check) -> Result<DotxStyles, DotxError> {
    let mut root_ok = false;
    let mut first = true;
    let mut styles: Vec<DotxStyle> = Vec::new();
    let mut run = RunFormat::default();
    let mut paragraph = ParagraphFormat::default();
    walk(&part.bytes, &part.name, limits, |path, start, _| {
        if first {
            first = false;
            root_ok = start.name().as_ref() == "w:styles"
                && start
                    .attributes()
                    .flatten()
                    .any(|a| a.key.as_ref() == "xmlns:w" && *a.value == *ns::WORDML);
            return;
        }
        let name = local(start);
        if path.len() == 1 && name == "style" {
            let kind = match attr(start, "type").as_deref() {
                Some("character") => DotxStyleKind::Character,
                Some("table") => DotxStyleKind::Table,
                Some("numbering") => DotxStyleKind::Numbering,
                _ => DotxStyleKind::Paragraph,
            };
            styles.push(DotxStyle {
                id: attr(start, "styleId").unwrap_or_default(),
                name: String::new(),
                kind,
                default: attr(start, "default")
                    .is_some_and(|v| matches!(v.as_str(), "1" | "true" | "on")),
                based_on: None,
                link: None,
                run: RunFormat::default(),
                look: Vec::new(),
                paragraph: ParagraphFormat::default(),
                tab_stops: Vec::new(),
            });
            return;
        }
        if path.len() < 2 || path.iter().any(|p| p == "tblStylePr") {
            return;
        }
        let (run, paragraph) = match path[1].as_str() {
            "style" => match styles.last_mut() {
                Some(style) => {
                    if path.len() == 2 {
                        match name {
                            "name" => style.name = attr(start, "val").unwrap_or_default(),
                            "basedOn" => style.based_on = attr(start, "val"),
                            "link" => style.link = attr(start, "val"),
                            _ => {}
                        }
                        return;
                    }
                    if path.len() == 3
                        && path[2] == "rPr"
                        && let Some(property) = RunProperty::read(start)
                    {
                        // The last of a name written twice.
                        style.look.retain(|p| p.name != property.name);
                        style.look.push(property);
                    }
                    if let [_, _, format, tabs] = path
                        && format == "pPr"
                        && tabs == "tabs"
                        && attr(start, "val").is_none_or(|kind| kind != "clear")
                        && let Some(at) = twips_attr(start, "pos")
                    {
                        style.tab_stops.push(at.clamp(-31_680, 31_680) as i32);
                    }
                    (&mut style.run, &mut style.paragraph)
                }
                None => return,
            },
            "docDefaults" => (&mut run, &mut paragraph),
            _ => return,
        };
        match path.last().map(String::as_str) {
            Some("rPr") => read_run_property(run, name, start),
            Some("pPr") => read_paragraph_property(paragraph, name, start),
            _ => {}
        }
    })?;
    if !root_ok {
        return Err(DotxError::Styles(part.name));
    }
    check.part(&part)?;
    // The ids a writer names, and a name for a style without one.
    styles.retain(|s| !s.id.is_empty());
    for style in &mut styles {
        if style.name.is_empty() {
            style.name = style.id.clone();
        }
    }
    Ok(DotxStyles {
        bytes: part.bytes,
        styles,
        run,
        paragraph,
    })
}

/// Reads a property of a `w:rPr` into a run's format.
fn read_run_property(run: &mut RunFormat, name: &str, start: &BytesStart<'_>) {
    match name {
        "rFonts" => {
            let theme = attr(start, "asciiTheme").or_else(|| attr(start, "hAnsiTheme"));
            run.font = match theme {
                Some(t) if t.starts_with("major") => Some(FontRef::Major),
                Some(t) if t.starts_with("minor") => Some(FontRef::Minor),
                _ => attr(start, "ascii")
                    .or_else(|| attr(start, "hAnsi"))
                    .map(FontRef::Family)
                    .or(run.font.take()),
            };
        }
        "b" => run.bold = Some(on(start)),
        "i" => run.italic = Some(on(start)),
        "caps" => run.caps = Some(on(start)),
        "sz" => run.size = attr(start, "val").and_then(|v| v.parse().ok()),
        "color" => {
            // Automatic is black, and not the colour of the style's base.
            run.color = attr(start, "val")
                .and_then(|v| {
                    if v == "auto" {
                        Some(Rgb(0, 0, 0))
                    } else {
                        rgb(&v)
                    }
                })
                .map(super::styles::Color::Rgb);
        }
        _ => {}
    }
}

/// Reads a property of a `w:pPr` into a paragraph's format.
fn read_paragraph_property(paragraph: &mut ParagraphFormat, name: &str, start: &BytesStart<'_>) {
    let twips = |k| twips_attr(start, k).map(|v| v.clamp(0, 31_680) as u32);
    match name {
        "keepNext" => paragraph.keep_next = Some(on(start)),
        "keepLines" => paragraph.keep_lines = Some(on(start)),
        "pageBreakBefore" => paragraph.page_break_before = Some(on(start)),
        "spacing" => {
            if let Some(v) = twips("before") {
                paragraph.space_before = Some(v);
            }
            if let Some(v) = twips("after") {
                paragraph.space_after = Some(v);
            }
            match attr(start, "lineRule").as_deref() {
                Some("exact") => paragraph.line = twips("line").map(LineHeight::Exact),
                Some("atLeast") => paragraph.line = twips("line").map(LineHeight::AtLeast),
                // Without a rule it is a multiple too (ECMA-376 §17.3.1.33).
                Some("auto") | None => {
                    if let Some(v) = twips("line") {
                        paragraph.line = Some(LineHeight::Multiple(v));
                    }
                }
                _ => {}
            }
        }
        "ind" => {
            if let Some(v) = twips_attr(start, "left").or_else(|| twips_attr(start, "start")) {
                paragraph.indent_start = Some(v.clamp(-31_680, 31_680) as i32);
            }
            if let Some(v) = twips_attr(start, "right").or_else(|| twips_attr(start, "end")) {
                paragraph.indent_end = Some(v.clamp(-31_680, 31_680) as i32);
            }
            // The one that hangs wins (ECMA-376 §17.3.1.12).
            let hanging = twips_attr(start, "hanging").map(|v| -v);
            if let Some(v) = hanging.or_else(|| twips_attr(start, "firstLine")) {
                paragraph.first_line = Some(v.clamp(-31_680, 31_680) as i32);
            }
        }
        "jc" => {
            paragraph.align = match attr(start, "val").as_deref() {
                Some("center") => Some(Align::Center),
                Some("right" | "end") => Some(Align::End),
                Some("both" | "distribute") => Some(Align::Justify),
                Some(_) => Some(Align::Start),
                None => paragraph.align,
            };
        }
        "outlineLvl" => {
            paragraph.outline_level = attr(start, "val").and_then(|v| v.parse::<u8>().ok());
        }
        "suppressAutoHyphens" => paragraph.hyphenate = Some(!on(start)),
        _ => {}
    }
}

/// A colour written as six hexadecimal digits.
fn rgb(text: &str) -> Option<Rgb> {
    if text.len() != 6 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&text[i..i + 2], 16).ok();
    Some(Rgb(byte(0)?, byte(2)?, byte(4)?))
}

/// The heading and body fonts of a theme part.
fn theme_fonts(
    part: &TemplatePart,
    limits: Limits,
) -> Result<Option<(String, String)>, TemplateError> {
    let (mut major, mut minor) = (None, None);
    walk(&part.bytes, &part.name, limits, |path, start, _| {
        if local(start) != "latin" {
            return;
        }
        match path.last().map(String::as_str) {
            Some("majorFont") => major = attr(start, "typeface"),
            Some("minorFont") => minor = attr(start, "typeface"),
            _ => {}
        }
    })?;
    Ok(major.zip(minor))
}

/// A document's template: what the file lends, and what the document
/// says itself that replaces it (SPEC §11.2).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DocxTemplate {
    /// The template, read.
    pub dotx: Arc<Dotx>,
    /// The theme's colour slots the document maps (`@export theme`).
    pub colors: Vec<(ColorSlot, Rgb)>,
    /// The theme fonts the document maps.
    pub fonts: Vec<(FontSlot, String)>,
    /// Whether the document's stylesheets declare its page size, which
    /// the template's then does not replace.
    pub page_size: bool,
    /// Whether they declare its margins.
    pub margins: bool,
}

impl DocxTemplate {
    /// A template the document maps nothing over.
    pub fn new(dotx: Arc<Dotx>) -> Self {
        Self {
            dotx,
            colors: Vec::new(),
            fonts: Vec::new(),
            page_size: false,
            margins: false,
        }
    }
}

/// A document's styles placed on a template: what is written and how the
/// document's ids map.
#[derive(Debug, Default)]
pub(crate) struct Placed {
    /// The final id of each of the document's paragraph and character
    /// style ids.
    ids: HashMap<String, String>,
    /// The size of the text of its paragraph styles, in half-points, once
    /// those the template has are the template's, by the document's ids.
    sizes: HashMap<String, u32>,
    /// The final id of each of its table style ids.
    table_ids: HashMap<String, String>,
    /// The styles the document defines, under their final ids, names and
    /// bases.
    styles: Vec<ParagraphStyle>,
    /// The character styles it defines that are linked to a style of the
    /// template's, by the id of that style, which is written with the link
    /// back.
    links: HashMap<String, String>,
    /// The look of those styles, by their own ids: what the template's
    /// style says of text itself, as the template writes it.
    looks: HashMap<String, Vec<RunProperty>>,
    /// The table styles it defines.
    table_styles: Vec<TableStyle>,
    /// Whether the default character style must be written, which the
    /// template lacks.
    default_font: bool,
    /// Whether the document's own `Normal` is the default paragraph style,
    /// which the template lacks.
    normal_default: bool,
    /// The id of the document's `Normal` in the file.
    normal: String,
    /// The id in the file of the document's default table style, the
    /// template's where it is reused by name.
    default_table: Option<String>,
}

impl Placed {
    /// The paragraph and character styles the document defines.
    pub(crate) fn styles(&self) -> &[ParagraphStyle] {
        &self.styles
    }

    /// The table styles the document defines.
    pub(crate) fn table_styles(&self) -> &[TableStyle] {
        &self.table_styles
    }

    /// The id in the file of the document's default table style, which a
    /// table inserted in Word takes (`w:defaultTableStyle`).
    pub(crate) fn default_table(&self) -> Option<&str> {
        self.default_table.as_deref()
    }
}

/// The mapping report of a document without a template: every style is
/// the document's own.
pub(crate) fn report_own(docx: &Docx, used: &[String], report: &mut ExportReport) {
    for style in &docx.styles {
        report.style(
            &style.name,
            kind_of(style.kind),
            StyleOrigin::Folio,
            &style.id,
            base_of(style),
            own_properties(style),
        );
    }
    for id in used {
        if docx.styles.iter().any(|s| s.id == *id) {
            continue;
        }
        if let Some(builtin) = BuiltinStyle::from_id(id) {
            let style = builtin.style();
            report.style(
                &builtin.display_name(),
                ReportStyleKind::Paragraph,
                StyleOrigin::Folio,
                &style.id,
                base_of(&style),
                own_properties(&style),
            );
        }
    }
    for style in &docx.table_styles {
        report.style(
            &style.name,
            ReportStyleKind::Table,
            StyleOrigin::Folio,
            &style.id,
            None,
            Vec::new(),
        );
    }
}

fn kind_of(kind: StyleKind) -> ReportStyleKind {
    match kind {
        StyleKind::Paragraph => ReportStyleKind::Paragraph,
        StyleKind::Character => ReportStyleKind::Character,
    }
}

/// The id of the style a document's style is based on, as the file
/// writes it ([`super::styles::write_style`]): `Normal`, which is based on
/// no style, has none (#1011).
fn base_of(style: &ParagraphStyle) -> Option<String> {
    match (&style.based_on, style.kind) {
        (Some(base), _) => Some(base.clone()),
        (None, StyleKind::Character) => Some("DefaultParagraphFont".into()),
        (None, StyleKind::Paragraph) if style.id == "Normal" => None,
        (None, StyleKind::Paragraph) => Some("Normal".into()),
    }
}

/// The properties a style records, as stylesheets name them.
fn own_properties(style: &ParagraphStyle) -> Vec<String> {
    let mut out: Vec<String> = style
        .run
        .properties()
        .into_iter()
        .chain(style.paragraph.properties())
        .map(str::to_owned)
        .collect();
    out.dedup();
    out
}

/// A document prepared for writing on its template: its styles' ids
/// mapped to the template's, its page setup the template's where it does
/// not set its own, and what is written of its styles.
pub(crate) fn prepare(docx: &Docx, template: &DocxTemplate) -> (Docx, Placed, ExportReport) {
    let dotx = &template.dotx;
    let mut out = Docx {
        template: None,
        ..docx.clone()
    };
    let mut report = ExportReport::new();
    let Some(sheet) = &dotx.styles else {
        // No styles to reuse: the document's own, on the template's page,
        // theme and furniture.
        let mut used = Vec::new();
        for paragraph in docx.paragraphs() {
            if !used.contains(&paragraph.style) {
                used.push(paragraph.style.clone());
            }
        }
        report_own(docx, &used, &mut report);
        let mut placed = Placed {
            styles: docx.styles.clone(),
            table_styles: docx.table_styles.clone(),
            default_font: true,
            normal_default: true,
            default_table: docx
                .table_styles
                .iter()
                .find(|s| s.default)
                .map(|s| s.id.clone()),
            ..Placed::default()
        };
        page_setup(&mut out, template);
        shift_numbering(&mut out, &mut placed, template);
        return (out, placed, report);
    };
    let mut placed = Placed::default();
    // The ids and names in use: the template's, then those the document's
    // own styles take.
    let mut ids: BTreeSet<String> = sheet.styles.iter().map(|s| s.id.to_lowercase()).collect();
    let mut names: BTreeSet<String> = sheet.styles.iter().map(|s| s.name.to_lowercase()).collect();
    let fresh = |taken: &mut BTreeSet<String>, wanted: &str, sep: &str| -> String {
        let mut candidate = wanted.to_owned();
        let mut n = 2;
        while taken.contains(&candidate.to_lowercase()) {
            candidate = format!("{wanted}{sep}{n}");
            n += 1;
        }
        taken.insert(candidate.to_lowercase());
        candidate
    };

    // The document's paragraph and character styles, those built in that
    // its paragraphs name without defining included.
    let mut own: Vec<ParagraphStyle> = docx.styles.clone();
    if !own
        .iter()
        .any(|s| s.id == "Normal" && s.kind == StyleKind::Paragraph)
    {
        own.insert(0, BuiltinStyle::Normal.style());
    }
    for paragraph in docx.paragraphs() {
        if !own.iter().any(|s| s.id == paragraph.style)
            && let Some(builtin) = BuiltinStyle::from_id(&paragraph.style)
        {
            own.push(builtin.style());
        }
    }
    let themes = Themes::new(docx, template);
    let folio_looks: HashMap<String, (RunFormat, ParagraphFormat)> = own
        .iter()
        .map(|s| (s.id.clone(), resolve_own(&own, docx, &s.id)))
        .collect();
    let mut defined: Vec<ParagraphStyle> = Vec::new();
    for style in &own {
        let kind = match style.kind {
            StyleKind::Paragraph => DotxStyleKind::Paragraph,
            StyleKind::Character => DotxStyleKind::Character,
        };
        // A linked character style goes with its paragraph style, whatever
        // its name: where that is the template's, the one it links to, if
        // any (D-1738-1).
        let found = match (&style.link, style.kind) {
            (Some(paragraph), StyleKind::Character) => placed
                .ids
                .get(paragraph)
                .and_then(|id| sheet.by_id(id))
                .and_then(|s| sheet.by_id(s.link.as_deref()?))
                .filter(|s| s.kind == kind),
            _ => sheet.named(kind, &style.name),
        };
        if let Some(found) = found {
            placed.ids.insert(style.id.clone(), found.id.clone());
            let (run, paragraph) = &folio_looks[&style.id];
            let (t_run, t_paragraph) = resolve_template(sheet, &found.id);
            let differences = differences(
                &themes,
                (run, paragraph),
                (&t_run, &t_paragraph),
                docx.hyphenate,
            );
            report.style(
                &style.name,
                kind_of(style.kind),
                StyleOrigin::Template,
                &found.id,
                found.based_on.clone(),
                differences,
            );
        } else {
            let id = fresh(&mut ids, &style.id, "");
            let name = fresh(&mut names, &style.name, " ");
            placed.ids.insert(style.id.clone(), id.clone());
            let mut style = ParagraphStyle {
                id,
                name,
                ..style.clone()
            };
            // The two of a linked pair have one look: the template's, so
            // that the document's own base adds nothing to it.
            // `follow_chains` bases it as the template's style is based.
            if style.kind == StyleKind::Character
                && let Some(linked) = style
                    .link
                    .as_ref()
                    .and_then(|link| placed.ids.get(link))
                    .and_then(|id| sheet.by_id(id))
            {
                style.run = linked.run.clone();
                style.based_on = None;
                placed.looks.insert(style.id.clone(), own_look(linked));
            }
            defined.push(style);
        }
    }
    // The bases of the document's own styles, mapped.
    // The template's default character style, else one of the id Word
    // gives it, else one Folio adds.
    let default_font = sheet
        .default_of(DotxStyleKind::Character)
        .or_else(|| sheet.by_id("DefaultParagraphFont"))
        .map(|s| s.id.clone());
    placed.default_font = default_font.is_none();
    let normal = placed
        .ids
        .get("Normal")
        .cloned()
        .unwrap_or_else(|| "Normal".into());
    let reused = |id: &str| {
        let found = sheet.by_id(placed.ids.get(id)?)?;
        let found = resolve_template(sheet, &found.id).1;
        Some((
            found.indent_start.unwrap_or(0),
            found.indent_end.unwrap_or(0),
        ))
    };
    let on_template = |id: &str| {
        let mut id = id;
        for _ in 0..64 {
            if reused(id).is_some() {
                return true;
            }
            let base = own.iter().find(|s| s.id == id);
            let Some(base) = base.and_then(base_or_normal) else {
                break;
            };
            id = base;
        }
        false
    };
    for style in &mut defined {
        let original = style.based_on.clone();
        // On a style of the template's, whose borders and indents are its
        // own, a frame says all its sides, and one that only stands further
        // in counts from there.
        if let Some(base) = original.as_deref().filter(|id| on_template(id)) {
            style.paragraph.borders_base = None;
            if style.paragraph.borders.is_none() {
                let (as_written, there) = indents(&own, base, &reused, 0);
                if let Some(start) = &mut style.paragraph.indent_start {
                    *start = moved(*start, as_written.0, there.0);
                }
                if let Some(end) = &mut style.paragraph.indent_end {
                    *end = moved(*end, as_written.1, there.1);
                }
            }
        }
        style.based_on = match (original, style.kind) {
            (Some(base), _) => Some(placed.ids.get(&base).cloned().unwrap_or(base)),
            (None, StyleKind::Character) => default_font.clone(),
            (None, StyleKind::Paragraph) if style.id == normal => None,
            (None, StyleKind::Paragraph) => Some(normal.clone()),
        };
        if let Some(next) = &mut style.next
            && let Some(id) = placed.ids.get(next.as_str())
        {
            next.clone_from(id);
        }
        if let Some(link) = &mut style.link {
            if let Some(id) = placed.ids.get(link.as_str()) {
                link.clone_from(id);
            }
            if style.kind == StyleKind::Character && sheet.by_id(link).is_some() {
                placed.links.insert(link.clone(), style.id.clone());
            }
        }
    }
    follow_chains(sheet, &mut placed, &mut defined, |name| {
        (
            fresh(&mut ids, &style_id(name), ""),
            fresh(&mut names, name, " "),
        )
    });
    placed.sizes = own
        .iter()
        .filter(|s| s.kind == StyleKind::Paragraph)
        .map(|s| (s.id.clone(), size_on(&own, sheet, &placed.ids, &s.id)))
        .collect();
    placed.normal = normal.clone();
    placed.normal_default = sheet.default_of(DotxStyleKind::Paragraph).is_none()
        && defined.iter().any(|s| s.id == normal);
    for style in &defined {
        let original = own
            .iter()
            .find(|o| placed.ids.get(&o.id) == Some(&style.id))
            .map_or(style.name.as_str(), |o| o.name.as_str());
        report.style(
            original,
            kind_of(style.kind),
            StyleOrigin::Folio,
            &style.id,
            base_of(style),
            own_properties(style),
        );
    }
    placed.styles = defined;

    // Table styles.
    for style in &docx.table_styles {
        if let Some(found) = sheet.named(DotxStyleKind::Table, &style.name) {
            placed.table_ids.insert(style.id.clone(), found.id.clone());
            report.style(
                &style.name,
                ReportStyleKind::Table,
                StyleOrigin::Template,
                &found.id,
                found.based_on.clone(),
                Vec::new(),
            );
        } else {
            let id = fresh(&mut ids, &style.id, "");
            let name = fresh(&mut names, &style.name, " ");
            placed.table_ids.insert(style.id.clone(), id.clone());
            let default = style.default && sheet.default_of(DotxStyleKind::Table).is_none();
            report.style(
                &style.name,
                ReportStyleKind::Table,
                StyleOrigin::Folio,
                &id,
                None,
                Vec::new(),
            );
            placed.table_styles.push(TableStyle {
                id,
                name,
                default,
                ..style.clone()
            });
        }
    }

    // What names the styles names the final ids.
    remap_blocks(&mut out.body, &placed);
    for note in &mut out.footnotes {
        remap_blocks(&mut note.blocks, &placed);
    }
    for section in &mut out.sections {
        for set in [&mut section.headers, &mut section.footers] {
            for paragraphs in [&mut set.default, &mut set.first, &mut set.even] {
                for paragraph in paragraphs.iter_mut() {
                    remap_paragraph(paragraph, &placed);
                }
            }
        }
    }
    placed.default_table = docx
        .table_styles
        .iter()
        .find(|s| s.default)
        .and_then(|s| placed.table_ids.get(&s.id).cloned());
    out.styles = Vec::new();
    out.table_styles = Vec::new();
    page_setup(&mut out, template);
    shift_numbering(&mut out, &mut placed, template);
    (out, placed, report)
}

impl DocxTemplate {
    /// Gives a section's page the template's size and margins where the
    /// document does not set its own.
    pub fn set_page(&self, page: &mut PageSetup) {
        let Some(theirs) = self.dotx.page else {
            return;
        };
        if !self.page_size {
            page.width = theirs.width;
            page.height = theirs.height;
        }
        if !self.margins {
            page.top = theirs.top;
            page.right = theirs.right;
            page.bottom = theirs.bottom;
            page.left = theirs.left;
            page.header = theirs.header;
            page.footer = theirs.footer;
        }
    }

    /// The tab stops that a paragraph in the document's style `name` takes
    /// from the template's style of that name and those it is based on, or
    /// from the template's default style, in twentieths of a point.
    pub fn tab_stops(&self, name: &str) -> Vec<i32> {
        let Some(sheet) = &self.dotx.styles else {
            return Vec::new();
        };
        let kind = DotxStyleKind::Paragraph;
        let mut style = sheet.named(kind, name).or_else(|| sheet.default_of(kind));
        let mut stops = Vec::new();
        // Styles based on one another in a ring end after as many steps as
        // there are styles.
        for _ in 0..sheet.styles.len() {
            let Some(own) = style else { break };
            stops.extend(&own.tab_stops);
            style = own.based_on.as_deref().and_then(|id| sheet.by_id(id));
        }
        stops.sort_unstable();
        stops.dedup();
        stops
    }

    /// Whether a section without a header, or a footer, takes the
    /// template's.
    pub fn lends(&self, header: bool) -> bool {
        match header {
            true => !self.dotx.headers.is_empty(),
            false => !self.dotx.footers.is_empty(),
        }
    }

    /// Whether a section without a header takes headers, or a title page's
    /// footer, from the template, which it does not once it has one.
    pub fn lends_headers(&self) -> bool {
        !self.dotx.headers.is_empty() || (self.dotx.title_page && !self.dotx.footers.is_empty())
    }
}

/// The template's page size and margins where the document does not set
/// its own.
fn page_setup(docx: &mut Docx, template: &DocxTemplate) {
    template.set_page(&mut docx.page);
    for section in &mut docx.sections {
        template.set_page(&mut section.page);
    }
}

fn remap_blocks(blocks: &mut [Block], placed: &Placed) {
    for block in blocks {
        match block {
            Block::Paragraph(paragraph) => remap_paragraph(paragraph, placed),
            Block::Table(table) => {
                if let Some(id) = placed.table_ids.get(&table.style) {
                    table.style = id.clone();
                }
                for row in &mut table.rows {
                    for cell in &mut row.cells {
                        remap_blocks(&mut cell.content, placed);
                    }
                }
            }
        }
    }
}

fn remap_paragraph(paragraph: &mut Paragraph, placed: &Placed) {
    let size = placed.sizes.get(&paragraph.style).copied();
    if let Some(id) = placed.ids.get(&paragraph.style) {
        paragraph.style = id.clone();
    }
    let remap_run = |format: &mut RunFormat| {
        if let Some(style) = &mut format.style
            && let Some(id) = placed.ids.get(style.as_str())
        {
            *style = id.clone();
        }
    };
    for inline in &mut paragraph.content {
        match inline {
            Inline::Run(run) => remap_run(&mut run.format),
            Inline::Field(field) => remap_run(&mut field.format),
            Inline::Mark(
                super::fields::Mark::FieldBegin { format, .. }
                | super::fields::Mark::FieldEnd { format },
            ) => remap_run(format),
            Inline::Note(mark) => remap_run(&mut mark.format),
            Inline::FormattedPicture(_, format) => remap_run(format),
            // The larger parts of a formula go by the size its text has on
            // the template (D-1333-3).
            Inline::Math(math) => {
                if let (Some(Enlarge::Word(base)), Some(size)) = (&mut math.math.enlarge, size) {
                    *base = size;
                }
            }
            Inline::Mark(_)
            | Inline::Picture(_)
            | Inline::Drawing(_)
            | Inline::PositionTab(_)
            | Inline::ClearBreak => {}
            Inline::Anchored(anchored) => {
                if let super::drawing::Floated::TextBox(blocks) = &mut anchored.content {
                    remap_blocks(blocks, placed);
                }
            }
        }
    }
}

/// `mine` where it says something, else `base`: what a style based on
/// `base` that says `mine` formats.
fn merge_paragraph(mine: &ParagraphFormat, base: &ParagraphFormat) -> ParagraphFormat {
    let mut out = mine.clone();
    out.keep_next = out.keep_next.or(base.keep_next);
    out.keep_lines = out.keep_lines.or(base.keep_lines);
    out.page_break_before = out.page_break_before.or(base.page_break_before);
    out.space_before = out.space_before.or(base.space_before);
    out.space_after = out.space_after.or(base.space_after);
    // A style that says its line spacing says it whole.
    if out.line_exact.is_none() && out.line.is_none() {
        out.line_exact = base.line_exact;
        out.line = base.line;
    }
    out.indent_start = out.indent_start.or(base.indent_start);
    out.indent_end = out.indent_end.or(base.indent_end);
    out.first_line = out.first_line.or(base.first_line);
    out.align = out.align.or(base.align);
    out.outline_level = out.outline_level.or(base.outline_level);
    out.hyphenate = out.hyphenate.or(base.hyphenate);
    out
}

/// The look of one of the document's own styles: its chain of bases over
/// the document's defaults.
fn resolve_own(own: &[ParagraphStyle], docx: &Docx, id: &str) -> (RunFormat, ParagraphFormat) {
    let mut run = RunFormat::default();
    let mut paragraph = ParagraphFormat::default();
    let mut next = Some(id.to_owned());
    let mut seen = BTreeSet::new();
    while let Some(id) = next.take() {
        if !seen.insert(id.clone()) {
            break;
        }
        let Some(style) = own.iter().find(|s| s.id == id) else {
            break;
        };
        run = run.or(&style.run);
        paragraph = merge_paragraph(&paragraph, &style.paragraph);
        next = match (&style.based_on, style.kind) {
            (Some(base), _) => Some(base.clone()),
            (None, StyleKind::Paragraph) if style.id != "Normal" => Some("Normal".into()),
            _ => None,
        };
    }
    (
        run.or(&docx.defaults.run),
        merge_paragraph(&paragraph, &docx.defaults.paragraph),
    )
}

/// The style that one of the document's paragraph styles is based on:
/// `Normal` where it names none.
fn base_or_normal(style: &ParagraphStyle) -> Option<&str> {
    let normal = style.kind == StyleKind::Paragraph && style.id != "Normal";
    (style.based_on.as_deref()).or_else(|| normal.then_some("Normal"))
}

/// The indents from the start and the end of a style.
type Indents = (i32, i32);

/// An `indent` written for a base whose own is `written`, for one whose own
/// is `there` instead: as much further in or out, but not past the edge the
/// template sets, or the document would, where it stands less far in.
fn moved(indent: i32, written: i32, there: i32) -> i32 {
    (there + indent - written).max(there.min(indent))
}

/// The indents that the style `id` of the document's has as written, its
/// frame's sides included, and those it has once those of its bases that
/// `reused` finds in the template are the template's: a style that only
/// stands further in than its base stands as much further in than the
/// template's (D-1740-1, D-1752-1).
fn indents(
    own: &[ParagraphStyle],
    id: &str,
    reused: &dyn Fn(&str) -> Option<Indents>,
    depth: usize,
) -> (Indents, Indents) {
    let Some(style) = own.iter().find(|s| s.id == id) else {
        return Default::default();
    };
    let format = &style.paragraph;
    let (written, there) = match base_or_normal(style) {
        Some(base) if depth < 64 => indents(own, base, reused, depth + 1),
        _ => Default::default(),
    };
    let own_or = |indent: Option<i32>, written: i32, there: i32| match indent {
        Some(indent) => (indent, moved(indent, written, there)),
        None => (written, there),
    };
    let ((start, start_there), (end, end_there)) = match format.borders {
        Some(borders) => {
            let inset = borders.inset();
            let start = format.indent_start.unwrap_or(0) + inset.0;
            let end = format.indent_end.unwrap_or(0) + inset.1;
            ((start, start), (end, end))
        }
        None => (
            own_or(format.indent_start, written.0, there.0),
            own_or(format.indent_end, written.1, there.1),
        ),
    };
    ((start, end), reused(id).unwrap_or((start_there, end_there)))
}

/// The size of the text of the document's paragraph style `id`, in
/// half-points, once the styles of `ids` that the template has are the
/// template's: the template's defaults where nothing in its chain of bases
/// says one, and Word's own, 10pt, where they say none.
fn size_on(
    own: &[ParagraphStyle],
    sheet: &DotxStyles,
    ids: &HashMap<String, String>,
    id: &str,
) -> u32 {
    let mut next = Some(id);
    let mut size = None;
    for _ in 0..64 {
        let Some(id) = next.filter(|_| size.is_none()) else {
            break;
        };
        if let Some(found) = ids.get(id).and_then(|id| sheet.by_id(id)) {
            size = resolve_template(sheet, &found.id).0.size;
            break;
        }
        let style = own.iter().find(|s| s.id == id);
        size = style.and_then(|s| s.run.size);
        next = style.and_then(base_or_normal);
    }
    size.or(sheet.run.size).unwrap_or(20)
}

/// The look of a template's style: its chain of bases over the template's
/// defaults.
fn resolve_template(sheet: &DotxStyles, id: &str) -> (RunFormat, ParagraphFormat) {
    let mut run = RunFormat::default();
    let mut paragraph = ParagraphFormat::default();
    let mut next = Some(id.to_owned());
    let mut seen = BTreeSet::new();
    while let Some(id) = next.take() {
        if !seen.insert(id.clone()) {
            break;
        }
        let Some(style) = sheet.by_id(&id) else {
            break;
        };
        run = run.or(&style.run);
        paragraph = merge_paragraph(&paragraph, &style.paragraph);
        next = style.based_on.clone();
    }
    (
        run.or(&sheet.run),
        merge_paragraph(&paragraph, &sheet.paragraph),
    )
}

/// The most character styles added for a chain of a template's styles,
/// which is untrusted.
const MAX_CHAIN: usize = 64;

/// Bases each character style in `defined` that is linked to a paragraph
/// style of the template's on the character style linked to the one that
/// paragraph style is based on, below the default one: the template's own,
/// else one of `defined`, else one added to it under the id and name that
/// `take` makes of a name. Restyling any paragraph style of the chain in
/// Word then restyles what follows it (D-1738-1).
///
/// What the template's own character style lacks of its paragraph style's
/// look, as in a file Word did not write, the one based on it says itself,
/// and so does the last of [`MAX_CHAIN`] styles of all those further up.
fn follow_chains(
    sheet: &DotxStyles,
    placed: &mut Placed,
    defined: &mut Vec<ParagraphStyle>,
    mut take: impl FnMut(&str) -> (String, String),
) {
    let mut done: BTreeSet<&str> = BTreeSet::new();
    for at in 0..defined.len() {
        if defined[at].kind != StyleKind::Character {
            continue;
        }
        let link = defined[at].link.as_deref();
        let Some(mut paragraph) = link.and_then(|id| sheet.by_id(id)) else {
            continue;
        };
        let mut at = at;
        let mut seen = BTreeSet::from([paragraph.id.as_str()]);
        while done.insert(&paragraph.id) {
            let base = paragraph.based_on.as_deref().and_then(|b| sheet.by_id(b));
            let Some(base) = base.filter(|b| !b.default && seen.insert(&b.id)) else {
                break;
            };
            let own = base.link.as_deref().and_then(|id| sheet.by_id(id));
            let own = own.filter(|s| s.kind == DotxStyleKind::Character);
            if own.is_some() || seen.len() > MAX_CHAIN {
                let style = &mut defined[at];
                let (run, look) = whole_look(sheet, &base.id).unwrap_or_default();
                let (has_run, has) = own
                    .and_then(|own| whole_look(sheet, &own.id))
                    .unwrap_or_default();
                style.run = style.run.or(&run.beyond(&has_run));
                let says = placed.looks.entry(style.id.clone()).or_default();
                add_look(says, look.iter().filter(|p| !has.contains(p)));
                if let Some(own) = own {
                    style.based_on = Some(own.id.clone());
                }
                break;
            }
            let written = placed.links.get(&base.id);
            let next = match written.and_then(|id| defined.iter().position(|s| s.id == *id)) {
                Some(next) => next,
                None => {
                    let (id, name) = take(&format!("{} Char", shown_name(&base.name)));
                    let mut style = ParagraphStyle::character(&id, &name);
                    style.link = Some(base.id.clone());
                    style.run = base.run.clone();
                    // As the one it follows, until its own base is found.
                    style.based_on.clone_from(&defined[at].based_on);
                    placed.looks.insert(id.clone(), own_look(base));
                    placed.links.insert(base.id.clone(), id);
                    defined.push(style);
                    defined.len() - 1
                }
            };
            defined[at].based_on = Some(defined[next].id.clone());
            at = next;
            paragraph = base;
        }
    }
}

/// A style's name as Word shows it: `Heading 1` for `heading 1`.
fn shown_name(name: &str) -> String {
    (1..=9)
        .map(BuiltinStyle::Heading)
        .find(|s| s.name().eq_ignore_ascii_case(name))
        .map_or_else(|| name.to_owned(), BuiltinStyle::display_name)
}

/// What a style of the template's says of text itself, in the order the
/// schema wants.
fn own_look(style: &DotxStyle) -> Vec<RunProperty> {
    let mut look = style.look.clone();
    look.sort_by_key(|p| RUN_PROPERTIES.iter().position(|n| *n == p.name));
    look
}

/// What a style of the template's and those it is based on, up to
/// the default one, say of text, as Folio models it and as the template
/// writes it; `None` where the template has no such style.
fn whole_look(sheet: &DotxStyles, id: &str) -> Option<(RunFormat, Vec<RunProperty>)> {
    let mut style = sheet.by_id(id)?;
    let mut run = style.run.clone();
    let mut look = style.look.clone();
    let mut seen = BTreeSet::from([style.id.as_str()]);
    while let Some(base) = style.based_on.as_deref().and_then(|b| sheet.by_id(b))
        && !base.default
        && seen.insert(&base.id)
    {
        run = run.or(&base.run);
        add_look(&mut look, &base.look);
        style = base;
    }
    Some((run, look))
}

/// Adds to `look` what a base style says beside it, in the order the
/// schema wants.
fn add_look<'a>(look: &mut Vec<RunProperty>, base: impl IntoIterator<Item = &'a RunProperty>) {
    for property in base {
        match look.iter_mut().find(|p| p.name == property.name) {
            Some(own) => own.merge(property),
            None => look.push(property.clone()),
        }
    }
    look.sort_by_key(|p| RUN_PROPERTIES.iter().position(|n| *n == p.name));
}

/// The theme fonts the document's styles and the template's are set in.
struct Themes {
    folio: (String, String),
    template: (String, String),
}

impl Themes {
    fn new(docx: &Docx, template: &DocxTemplate) -> Self {
        let folio = (
            docx.theme.font(FontSlot::Major).to_owned(),
            docx.theme.font(FontSlot::Minor).to_owned(),
        );
        let mut theirs = template
            .dotx
            .theme_fonts
            .clone()
            .unwrap_or_else(|| folio.clone());
        for (slot, family) in &template.fonts {
            match slot {
                FontSlot::Major => theirs.0 = family.clone(),
                FontSlot::Minor => theirs.1 = family.clone(),
            }
        }
        Self {
            folio,
            template: theirs,
        }
    }
}

fn family(font: &Option<FontRef>, theme: &(String, String)) -> Option<String> {
    match font {
        Some(FontRef::Major) => Some(theme.0.clone()),
        Some(FontRef::Minor) => Some(theme.1.clone()),
        Some(FontRef::Family(family)) => Some(family.clone()),
        None => None,
    }
}

fn color(color: Option<super::styles::Color>) -> Rgb {
    match color {
        Some(super::styles::Color::Rgb(rgb) | super::styles::Color::Scheme(_, rgb)) => rgb,
        None => Rgb(0, 0, 0),
    }
}

/// The properties, as stylesheets name them, whose values in the
/// document's look of a style differ from the template's look of it;
/// `hyphenate` where Word's automatic hyphenation is on, which hyphenates
/// a paragraph unless its style says `w:suppressAutoHyphens`.
fn differences(
    themes: &Themes,
    (run, paragraph): (&RunFormat, &ParagraphFormat),
    (t_run, t_paragraph): (&RunFormat, &ParagraphFormat),
    hyphenate: bool,
) -> Vec<String> {
    let mut out = Vec::new();
    let mut check = |differs: bool, name: &str| {
        if differs && !out.iter().any(|n| n == name) {
            out.push(name.to_owned());
        }
    };
    check(
        family(&run.font, &themes.folio).map(|f| f.to_lowercase())
            != family(&t_run.font, &themes.template).map(|f| f.to_lowercase()),
        "font",
    );
    check(
        run.size.unwrap_or(20) != t_run.size.unwrap_or(20),
        "font-size",
    );
    check(color(run.color) != color(t_run.color), "color");
    check(
        run.bold.unwrap_or(false) != t_run.bold.unwrap_or(false),
        "font-weight",
    );
    check(
        run.italic.unwrap_or(false) != t_run.italic.unwrap_or(false),
        "font-style",
    );
    check(
        run.caps.unwrap_or(false) != t_run.caps.unwrap_or(false),
        "text-transform",
    );
    let flag = |v: Option<bool>| v.unwrap_or(false);
    check(
        flag(paragraph.keep_next) != flag(t_paragraph.keep_next),
        "keep-with-next",
    );
    check(
        flag(paragraph.keep_lines) != flag(t_paragraph.keep_lines),
        "keep-together",
    );
    check(
        flag(paragraph.page_break_before) != flag(t_paragraph.page_break_before),
        "break-before",
    );
    let lines = |p: &ParagraphFormat| p.line_exact.map(LineHeight::Exact).or(p.line);
    check(
        paragraph.space_before.unwrap_or(0) != t_paragraph.space_before.unwrap_or(0),
        "space-before",
    );
    check(
        paragraph.space_after.unwrap_or(0) != t_paragraph.space_after.unwrap_or(0),
        "space-after",
    );
    check(lines(paragraph) != lines(t_paragraph), "leading");
    check(
        paragraph.indent_start.unwrap_or(0) != t_paragraph.indent_start.unwrap_or(0),
        "padding-start",
    );
    check(
        paragraph.first_line.unwrap_or(0) != t_paragraph.first_line.unwrap_or(0),
        "indent",
    );
    check(
        paragraph.align.unwrap_or(Align::Start) != t_paragraph.align.unwrap_or(Align::Start),
        "align",
    );
    check(
        hyphenate && paragraph.hyphenate.unwrap_or(true) != t_paragraph.hyphenate.unwrap_or(true),
        "hyphenate",
    );
    out
}

/// Whether a style of the document's is based, through its own styles,
/// on a style of the template's that sets a heading's outline level.
fn on_heading(sheet: &DotxStyles, placed: &Placed, style: &ParagraphStyle) -> bool {
    let mut at = style;
    for _ in 0..64 {
        if at.kind != StyleKind::Paragraph || at.paragraph.outline_level.is_some() {
            return false;
        }
        let Some(base) = at.based_on.as_deref() else {
            return false;
        };
        match placed.styles.iter().find(|s| s.id == base) {
            Some(next) => at = next,
            None => {
                let (_, paragraph) = resolve_template(sheet, base);
                return paragraph.outline_level.is_some_and(|level| level < 9);
            }
        }
    }
    false
}

/// `styles.xml` on a template: the template's part, its `docDefaults` in
/// the document's language, with the document's own styles after its own,
/// each style of a list's items, as `listed` names them, its own next
/// style ([`super::styles::next_style`]).
pub(crate) fn styles_xml(
    template: &DocxTemplate,
    placed: &Placed,
    language: &str,
    listed: &[String],
) -> Option<Vec<u8>> {
    let sheet = template.dotx.styles.as_ref()?;
    let mut extra = XmlWriter::new();
    if placed.default_font {
        extra.start(
            "w:style",
            &[
                ("w:type", "character"),
                ("w:default", "1"),
                ("w:styleId", "DefaultParagraphFont"),
            ],
        );
        extra.empty("w:name", &[("w:val", "Default Paragraph Font")]);
        extra.empty("w:uiPriority", &[("w:val", "1")]);
        extra.empty("w:semiHidden", &[]);
        extra.empty("w:unhideWhenUsed", &[]);
        extra.end("w:style");
    }
    for style in &placed.styles {
        let default = placed.normal_default && style.based_on.is_none();
        // A style based on a template's heading is followed by body text,
        // as a heading's is.
        let next = match on_heading(sheet, placed, style) {
            true => "Normal",
            false => super::styles::next_style(&placed.styles, style, listed),
        };
        super::styles::write_style_next(
            &mut extra,
            style,
            default,
            next,
            placed.looks.get(&style.id).map(Vec::as_slice),
        );
    }
    super::tables::write_styles(&mut extra, &placed.table_styles);
    let mut extra = fragment(extra);
    // The writer names `Normal` as the style after each paragraph style;
    // on a template whose `Normal` has another id, that id.
    if placed.normal != "Normal" {
        extra = extra.replace(
            r#"<w:next w:val="Normal"/>"#,
            &format!(
                r#"<w:next w:val="{}"/>"#,
                quick_xml::escape::escape(placed.normal.as_str())
            ),
        );
    }
    // Whether the defaults' text formatting names a language.
    let mut named = false;
    // The link that the template's style being copied still needs, if any.
    let mut link: Option<&String> = None;
    // Whether the style being copied has been given one, which stands for
    // any of its own, such as one to a style the template lacks.
    let mut given = false;
    Some(rewrite(&sheet.bytes, |w, event, path| {
        // It goes before the first child that the schema puts after it.
        let after = match event {
            Event::Start(start) | Event::Empty(start) if path.len() == 2 => {
                (!matches!(local(start), "name" | "aliases" | "basedOn" | "next"))
                    .then(|| prefix_of(start.name().as_ref()))
            }
            Event::End(end) if path.len() == 1 => Some(prefix_of(end.name().as_ref())),
            _ => None,
        };
        if let Some(prefix) = after
            && let Some(id) = link.take()
        {
            let mut element = BytesStart::new(format!("{prefix}link"));
            element.push_attribute((format!("{prefix}val").as_str(), id.as_str()));
            let _ = w.write_event(Event::Empty(element));
            given = true;
        }
        match event {
            Event::Start(start) | Event::Empty(start)
                if given && path.len() == 2 && local(start) == "link" =>
            {
                return true;
            }
            Event::End(end)
                if given && path.len() == 2 && local_name(end.name().as_ref()) == "link" =>
            {
                return true;
            }
            _ => {}
        }
        if let Event::Start(start) = event
            && path.len() == 1
            && local(start) == "style"
        {
            given = false;
            link = attr(start, "styleId").and_then(|id| placed.links.get(&id));
        }
        match &event {
            // The document's styles go last.
            Event::End(_) if path.is_empty() => write_raw(w, &extra),
            // The document's language, where the defaults name none.
            Event::End(end)
                if !named
                    && local_name(end.name().as_ref()) == "rPr"
                    && path.len() == 3
                    && path[1] == "docDefaults"
                    && path[2] == "rPrDefault" =>
            {
                let prefix = prefix_of(end.name().as_ref());
                let mut lang = BytesStart::new(format!("{prefix}lang"));
                lang.push_attribute((format!("{prefix}val").as_str(), language));
                let _ = w.write_event(Event::Empty(lang));
            }
            // An empty `rPr` of the defaults: one with the language.
            Event::Empty(start)
                if !named
                    && local(start) == "rPr"
                    && path.len() == 3
                    && path[1] == "docDefaults"
                    && path[2] == "rPrDefault" =>
            {
                let prefix = prefix_of(start.name().as_ref());
                let _ = w.write_event(Event::Start(start.clone()));
                let mut lang = BytesStart::new(format!("{prefix}lang"));
                lang.push_attribute((format!("{prefix}val").as_str(), language));
                let _ = w.write_event(Event::Empty(lang));
                let _ = w.write_event(Event::End(start.to_end().into_owned()));
                named = true;
                return true;
            }
            // The document's language.
            Event::Start(start) | Event::Empty(start)
                if local(start) == "lang" && in_default_run(path) =>
            {
                let mut lang = BytesStart::new(start.name().as_ref().to_owned());
                for a in start.attributes().flatten() {
                    if local_name(a.key.as_ref()) != "val" {
                        lang.push_attribute(a);
                    }
                }
                let prefix = prefix_of(start.name().as_ref());
                let key = format!("{prefix}val");
                lang.push_attribute((key.as_str(), language));
                named = true;
                let event = match event {
                    Event::Start(_) => Event::Start(lang),
                    _ => Event::Empty(lang),
                };
                let _ = w.write_event(event);
                return true;
            }
            _ => {}
        }
        false
    }))
}

/// Whether an element is in `docDefaults/rPrDefault/rPr`.
fn in_default_run(path: &[String]) -> bool {
    path.len() == 4 && path[1] == "docDefaults" && path[2] == "rPrDefault" && path[3] == "rPr"
}

fn local_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn prefix_of(name: &str) -> String {
    match name.rsplit_once(':') {
        Some((prefix, _)) => format!("{prefix}:"),
        None => String::new(),
    }
}

/// The markup an [`XmlWriter`] wrote, without its XML declaration.
fn fragment(w: XmlWriter) -> String {
    let text = String::from_utf8(w.finish()).unwrap_or_default();
    match text.find("?>") {
        Some(end) => text[end + 2..].trim_start_matches('\n').to_owned(),
        None => text,
    }
}

fn write_raw(w: &mut quick_xml::Writer<Vec<u8>>, markup: &str) {
    let _ = w.write_event(Event::Text(quick_xml::events::BytesText::from_escaped(
        markup,
    )));
}

/// Copies an XML part event by event, letting `f` write an event in its
/// own way (it returns true when it has) or write something before it.
/// The part has been read within the limits already.
fn rewrite(
    bytes: &[u8],
    mut f: impl FnMut(&mut quick_xml::Writer<Vec<u8>>, &Event<'_>, &[String]) -> bool,
) -> Vec<u8> {
    let text = String::from_utf8_lossy(bytes);
    let mut reader = quick_xml::Reader::from_str(&text);
    let mut w = quick_xml::Writer::new(Vec::new());
    let mut path: Vec<String> = Vec::new();
    loop {
        let event = match reader.read_event() {
            Ok(Event::Eof) | Err(_) => break,
            Ok(event) => event,
        };
        if let Event::End(_) = &event {
            path.pop();
        }
        let done = f(&mut w, &event, &path);
        if let Event::Start(start) = &event {
            path.push(local(start).to_owned());
        }
        if !done {
            let _ = w.write_event(event);
        }
    }
    w.into_inner()
}

/// The template's theme, with the slots and fonts the document maps put
/// in; Folio's own theme where the template has none.
fn theme_xml(template: &DocxTemplate, own: &Theme) -> Vec<u8> {
    let Some(part) = &template.dotx.theme else {
        return own.to_xml();
    };
    if template.colors.is_empty() && template.fonts.is_empty() {
        return part.bytes.clone();
    }
    // The colour slot being replaced, whose content is left out.
    let mut replacing: Option<usize> = None;
    rewrite(&part.bytes, |w, event, path| {
        let in_scheme = path.last().is_some_and(|p| p == "clrScheme");
        match event {
            Event::Start(start) if in_scheme => {
                if let Some(rgb) = mapped_color(template, local(start)) {
                    let prefix = prefix_of(start.name().as_ref());
                    let _ = w.write_event(Event::Start(start.clone()));
                    let mut color = BytesStart::new(format!("{prefix}srgbClr"));
                    let hex = rgb.hex();
                    color.push_attribute(("val", hex.as_str()));
                    let _ = w.write_event(Event::Empty(color));
                    replacing = Some(path.len());
                    return true;
                }
            }
            Event::End(_) if replacing == Some(path.len()) => {
                replacing = None;
                return false;
            }
            Event::Empty(start) | Event::Start(start)
                if local(start) == "latin" && replacing.is_none() =>
            {
                let slot = match path.last().map(String::as_str) {
                    Some("majorFont") => FontSlot::Major,
                    Some("minorFont") => FontSlot::Minor,
                    _ => return false,
                };
                let Some((_, family)) = template.fonts.iter().find(|(s, _)| *s == slot) else {
                    return false;
                };
                let mut latin = BytesStart::new(start.name().as_ref().to_owned());
                for a in start.attributes().flatten() {
                    if a.key.as_ref() != "typeface" {
                        latin.push_attribute(a);
                    }
                }
                latin.push_attribute(("typeface", family.as_str()));
                let _ = w.write_event(match event {
                    Event::Start(_) => Event::Start(latin),
                    _ => Event::Empty(latin),
                });
                return true;
            }
            _ => {}
        }
        // Inside a replaced slot, nothing is copied.
        replacing.is_some_and(|depth| path.len() > depth)
    })
}

fn mapped_color(template: &DocxTemplate, name: &str) -> Option<Rgb> {
    let slot = match name {
        "dk1" => ColorSlot::Dark1,
        "lt1" => ColorSlot::Light1,
        "dk2" => ColorSlot::Dark2,
        "lt2" => ColorSlot::Light2,
        "accent1" => ColorSlot::Accent1,
        "accent2" => ColorSlot::Accent2,
        "accent3" => ColorSlot::Accent3,
        "accent4" => ColorSlot::Accent4,
        "accent5" => ColorSlot::Accent5,
        "accent6" => ColorSlot::Accent6,
        "hlink" => ColorSlot::Hyperlink,
        "folHlink" => ColorSlot::FollowedHyperlink,
        _ => return None,
    };
    template
        .colors
        .iter()
        .find(|(s, _)| *s == slot)
        .map(|(_, rgb)| *rgb)
}

/// The relationship from a document to a header part.
const HEADER_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/header";
/// The relationship from a document to a footer part.
const FOOTER_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer";
/// The relationship from a document to its numbering part.
pub(crate) const NUMBERING_REL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering";
/// The content type of a header part.
const HEADER: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml";
/// The content type of a footer part.
const FOOTER: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml";
/// The content type of a numbering part.
pub(crate) const NUMBERING: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml";

/// The template's parts in a package: each is added once, under a name of
/// the package's own in a fixed order.
#[derive(Debug, Default)]
pub(crate) struct Copied {
    /// The parts added, by how they are used and their names in the
    /// template.
    added: BTreeMap<String, PartId>,
    /// How many headers, footers and pictures were added.
    counts: [u32; 3],
}

/// Adds the theme that [`theme_xml`] gives, with the pictures the
/// template's names.
pub(crate) fn add_theme(
    pkg: &mut Package,
    document: PartId,
    template: &DocxTemplate,
    own: &Theme,
    copied: &mut Copied,
) -> Result<(), Error> {
    let xml = theme_xml(template, own);
    let id = pkg.add_part("/word/theme/theme1.xml", content_type::THEME, xml)?;
    pkg.relate(document, rel_type::THEME, id);
    match &template.dotx.theme {
        Some(part) => relate_copied(pkg, &template.dotx, id, part, copied),
        None => Ok(()),
    }
}

/// Adds the numbering part: the template's `numbering.xml`, which its
/// styles and headers may name, with the pictures of its bullets, and with
/// the document's own lists after its lists and instances, under the ids
/// [`shift_numbering`] gave them. A template whose numbering cannot be read
/// lends none.
pub(crate) fn add_numbering(
    pkg: &mut Package,
    document: PartId,
    template: &DocxTemplate,
    own: &Numbering,
    copied: &mut Copied,
) -> Result<(), Error> {
    let part = template.dotx.numbering.as_ref();
    let bytes = match part {
        Some(part) => match scan_numbering(&part.bytes) {
            Some(scan) => {
                let bytes = splice_numbering(&part.bytes, &scan, own);
                // A bullet may be a drawing, which gets an id below those
                // of the headers' drawings, past those of the body's.
                renumber_drawings(&bytes, FIRST_DRAWING - 1_000)
            }
            // Read as a template is ([`read_dotx`]), a part always scans;
            // one that does not is the template's as it is.
            None => part.bytes.clone(),
        },
        None if own.is_empty() => return Ok(()),
        None => own.to_xml(),
    };
    let id = pkg.add_part("/word/numbering.xml", NUMBERING, bytes)?;
    pkg.relate(document, NUMBERING_REL, id);
    match part {
        Some(part) => relate_copied(pkg, &template.dotx, id, part, copied),
        None => Ok(()),
    }
}

/// Where a template's lists and instances end, and the greatest ids they
/// use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NumberingScan {
    /// The greatest `w:abstractNumId`, if any.
    max_list: Option<u32>,
    /// The greatest `w:numId`, if any.
    max_instance: Option<u32>,
    /// The byte offset after which the lists end: before the first
    /// instance, or before the root's end.
    lists_end: usize,
    /// The byte offset the document's instances go in at: before the
    /// root's end tag, or before `w:numIdMacAtCleanup`, which ends the
    /// part's content.
    end: usize,
    /// Whether the root binds the prefix `w` to WordprocessingML, as the
    /// document's own lists are written.
    prefixed: bool,
}

/// Reads where a template's `numbering.xml` ends its lists and instances,
/// or `None` where it cannot be read.
fn scan_numbering(bytes: &[u8]) -> Option<NumberingScan> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut reader = quick_xml::Reader::from_str(text);
    reader.config_mut().check_end_names = true;
    let mut depth = 0usize;
    let mut scan = NumberingScan {
        max_list: None,
        max_instance: None,
        lists_end: 0,
        end: 0,
        prefixed: false,
    };
    let mut first_instance: Option<usize> = None;
    let mut cleanup: Option<usize> = None;
    // Ids beyond this are not a template's: they would overflow once the
    // document's are put after them.
    const MAX_ID: u32 = 1 << 30;
    loop {
        let before = usize::try_from(reader.buffer_position()).ok()?;
        let event = reader.read_event().ok()?;
        match &event {
            Event::Start(start) | Event::Empty(start) => {
                let empty = matches!(event, Event::Empty(_));
                if depth == 0 {
                    if local(start) != "numbering" || empty {
                        return None;
                    }
                    scan.prefixed = start
                        .attributes()
                        .flatten()
                        .any(|a| a.key.as_ref() == "xmlns:w" && a.value.as_ref() == ns::WORDML);
                } else if depth == 1 {
                    let number = |key| attr(start, key).and_then(|v| v.parse::<u32>().ok());
                    match local(start) {
                        "abstractNum" => {
                            if let Some(id) = number("abstractNumId") {
                                if id > MAX_ID {
                                    return None;
                                }
                                scan.max_list = Some(scan.max_list.map_or(id, |m| m.max(id)));
                            }
                        }
                        "num" => {
                            first_instance.get_or_insert(before);
                            if let Some(id) = number("numId") {
                                if id > MAX_ID {
                                    return None;
                                }
                                scan.max_instance =
                                    Some(scan.max_instance.map_or(id, |m| m.max(id)));
                            }
                        }
                        "numIdMacAtCleanup" => {
                            cleanup.get_or_insert(before);
                        }
                        _ => {}
                    }
                }
                if !empty {
                    depth += 1;
                }
            }
            Event::End(_) => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    scan.end = cleanup.unwrap_or(before);
                    scan.lists_end = first_instance.unwrap_or(scan.end);
                    return Some(scan);
                }
            }
            Event::Eof => return None,
            _ => {}
        }
    }
}

/// The template's numbering with the document's lists and instances put
/// in after its own.
fn splice_numbering(bytes: &[u8], scan: &NumberingScan, own: &Numbering) -> Vec<u8> {
    if own.is_empty() {
        return bytes.to_vec();
    }
    let write = |f: &dyn Fn(&mut XmlWriter)| {
        let mut w = XmlWriter::new();
        f(&mut w);
        let mut out = w.finish();
        // A fragment, without the declaration that starts a part.
        if let Some(end) = out.windows(3).position(|w| w == b"?>\n") {
            out.drain(..end + 3);
        }
        // Bind the prefix on each element where the root does not.
        if !scan.prefixed {
            let text = String::from_utf8(out).unwrap_or_default();
            let bound = format!("xmlns:w=\"{}\" ", ns::WORDML);
            out = text
                .replace("<w:abstractNum ", &format!("<w:abstractNum {bound}"))
                .replace("<w:num ", &format!("<w:num {bound}"))
                .into_bytes();
        }
        out
    };
    let lists = write(&|w| own.write_lists(w));
    let instances = write(&|w| own.write_instances(w));
    let mut out = Vec::with_capacity(bytes.len() + lists.len() + instances.len());
    out.extend_from_slice(&bytes[..scan.lists_end]);
    out.extend_from_slice(&lists);
    out.extend_from_slice(&bytes[scan.lists_end..scan.end]);
    out.extend_from_slice(&instances);
    out.extend_from_slice(&bytes[scan.end..]);
    out
}

/// Gives the document's lists and instances ids after the template's,
/// and moves the references its paragraphs and styles make with them.
fn shift_numbering(out: &mut Docx, placed: &mut Placed, template: &DocxTemplate) {
    let Some(scan) = template
        .dotx
        .numbering
        .as_ref()
        .and_then(|p| scan_numbering(&p.bytes))
    else {
        return;
    };
    let lists = scan.max_list.map_or(0, |m| m.saturating_add(1));
    let instances = scan.max_instance.unwrap_or(0);
    if lists == 0 && instances == 0 {
        return;
    }
    out.numbering.shift(lists, instances);
    let shift = |format: &mut ParagraphFormat| {
        if let Some(numbering) = &mut format.numbering {
            numbering.instance += instances;
        }
    };
    super::numbering::paragraphs_mut(&mut out.body, &mut |p, _| shift(&mut p.format));
    for style in out.styles.iter_mut().chain(placed.styles.iter_mut()) {
        shift(&mut style.paragraph);
    }
}

/// What a section takes of the template's headers and footers: the
/// references its `w:sectPr` gets in place of the document's own on each
/// side, and whether it gets a title page.
#[derive(Debug, Default, Clone)]
pub(crate) struct SectionFurniture {
    /// The header references, where the template's replace the
    /// document's: (`default`, `first` or `even`, the relationship).
    headers: Option<Vec<(&'static str, String)>>,
    /// The footer references, likewise.
    footers: Option<Vec<(&'static str, String)>>,
    /// Whether the section takes the template's title page.
    title_page: bool,
}

/// Adds the template's header and footer parts that the sections take,
/// with the media they name, related to the document, and says what each
/// section takes. A section takes the template's headers where it has none
/// of its own, and its footers likewise; a section with neither takes the
/// template's first-page ones too, where the template has a title page.
pub(crate) fn add_furniture(
    pkg: &mut Package,
    document: PartId,
    template: &DocxTemplate,
    sections: &[Section],
    even_and_odd: bool,
    copied: &mut Copied,
) -> Result<Vec<SectionFurniture>, Error> {
    let dotx = &template.dotx;
    if let Some(name) = dotx.unsupported.first() {
        return Err(Error::Template(name.clone()));
    }
    let mut out = vec![SectionFurniture::default(); sections.len()];
    if dotx.headers.is_empty() && dotx.footers.is_empty() {
        return Ok(out);
    }
    let mut related: BTreeMap<String, RelId> = BTreeMap::new();
    let mut add = |pkg: &mut Package, name: &str, header: bool| -> Result<String, Error> {
        let key = format!("{header}:{name}");
        if let Some(id) = related.get(&key) {
            return Ok(id.as_str().to_owned());
        }
        let id = add_part(pkg, dotx, name, Some(header), copied)?;
        let rel = pkg.relate(document, if header { HEADER_REL } else { FOOTER_REL }, id);
        related.insert(key, rel.clone());
        Ok(rel.as_str().to_owned())
    };
    for (section, taken) in sections.iter().zip(&mut out) {
        let mine = (!section.headers.is_empty(), !section.footers.is_empty());
        taken.title_page = !mine.0 && !mine.1 && dotx.title_page && !section.title_page;
        let title = section.title_page || taken.title_page;
        for (header, set, own) in [
            (true, &dotx.headers, mine.0),
            (false, &dotx.footers, mine.1),
        ] {
            if own || set.is_empty() {
                continue;
            }
            let mut refs = Vec::new();
            if let Some(name) = &set.default {
                refs.push(("default", add(pkg, name, header)?));
            }
            if title {
                let first = match dotx.title_page {
                    true => set.first.as_ref(),
                    false => set.default.as_ref(),
                };
                if let Some(name) = first {
                    refs.push(("first", add(pkg, name, header)?));
                }
            }
            if even_and_odd && let Some(name) = set.even.as_ref().or(set.default.as_ref()) {
                refs.push(("even", add(pkg, name, header)?));
            }
            match header {
                true => taken.headers = Some(refs),
                false => taken.footers = Some(refs),
            }
        }
    }
    Ok(out)
}

/// Adds a part of the template, and what it names, under a name of the
/// package's own; gives its id.
fn add_part(
    pkg: &mut Package,
    dotx: &Dotx,
    name: &str,
    furniture: Option<bool>,
    copied: &mut Copied,
) -> Result<PartId, Error> {
    // A part is added once for each way it is used: as a header, a footer
    // or media, each of its own content type.
    let key = format!("{furniture:?}:{name}");
    if let Some(id) = copied.added.get(&key) {
        return Ok(*id);
    }
    let part = dotx
        .parts
        .get(name)
        .ok_or_else(|| Error::Template(name.to_owned()))?;
    let (named, kind) = match furniture {
        Some(true) => {
            copied.counts[0] += 1;
            (
                format!("/word/templateHeader{}.xml", copied.counts[0]),
                HEADER,
            )
        }
        Some(false) => {
            copied.counts[1] += 1;
            (
                format!("/word/templateFooter{}.xml", copied.counts[1]),
                FOOTER,
            )
        }
        None => {
            copied.counts[2] += 1;
            let ext = media_ext(name, &part.bytes);
            let kind = media_type(&ext);
            (
                format!("/word/media/template{}.{ext}", copied.counts[2]),
                kind,
            )
        }
    };
    let bytes = match furniture {
        // The drawings of a header or footer get ids of their own, past
        // those the document's body numbers from 1, which Word wants
        // unique in the document.
        Some(_) => renumber_drawings(
            &part.bytes,
            FIRST_DRAWING + 1_000 * copied.added.len() as u64,
        ),
        None => part.bytes.clone(),
    };
    let id = pkg.add_part(&named, kind, bytes)?;
    copied.added.insert(key, id);
    relate_copied(pkg, dotx, id, part, copied)?;
    Ok(id)
}

/// Gives a copy of a template's part the relationships the part has, under
/// their ids, which its markup names, and adds the pictures they name.
fn relate_copied(
    pkg: &mut Package,
    dotx: &Dotx,
    id: PartId,
    part: &TemplatePart,
    copied: &mut Copied,
) -> Result<(), Error> {
    for rel in &part.rels {
        if rel.external {
            pkg.relate_external_with_id(id, &rel.kind, &rel.target, &rel.id);
        } else {
            let target = add_part(pkg, dotx, &rel.target, None, copied)?;
            pkg.relate_with_id(id, &rel.kind, target, &rel.id);
        }
    }
    Ok(())
}

/// The first id of a drawing in the template's headers and footers, each
/// of which has a thousand for its own.
const FIRST_DRAWING: u64 = 1_000_000;

/// A part with the ids of its drawings (`wp:docPr`) renumbered from `next`.
fn renumber_drawings(bytes: &[u8], mut next: u64) -> Vec<u8> {
    rewrite(bytes, |w, event, _| {
        let (Event::Start(start) | Event::Empty(start)) = event else {
            return false;
        };
        if local(start) != "docPr" {
            return false;
        }
        let mut renamed = BytesStart::new(start.name().as_ref().to_owned());
        for a in start.attributes().flatten() {
            if a.key.as_ref() != "id" {
                renamed.push_attribute(a);
            }
        }
        renamed.push_attribute(("id", next.to_string().as_str()));
        next += 1;
        let _ = w.write_event(match event {
            Event::Start(_) => Event::Start(renamed),
            _ => Event::Empty(renamed),
        });
        true
    })
}

/// The extension of a template's media part, from its file name, or for
/// an image stored without one, from its first bytes.
fn media_ext(name: &str, bytes: &[u8]) -> String {
    let file = name.rsplit('/').next().unwrap_or(name);
    if let Some((_, ext)) = file.rsplit_once('.')
        && !ext.is_empty()
        && ext.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return ext.to_ascii_lowercase();
    }
    let sniffed = if bytes.starts_with(b"\x89PNG") {
        "png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "jpeg"
    } else if bytes.starts_with(b"GIF8") {
        "gif"
    } else if bytes.starts_with(b"BM") {
        "bmp"
    } else {
        "bin"
    };
    sniffed.to_owned()
}

fn media_type(ext: &str) -> &'static str {
    match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "emf" => "image/x-emf",
        "wmf" => "image/x-wmf",
        "tif" | "tiff" => "image/tiff",
        "bmp" => "image/bmp",
        _ => "application/octet-stream",
    }
}

/// Writes a section's `w:sectPr` as [`super::sections::write_section`]
/// does, with the references to the template's headers and footers in
/// place of the document's own where the section takes them, and its
/// title page.
pub(crate) fn write_section(
    w: &mut XmlWriter,
    sections: &[Section],
    index: usize,
    refs: &super::sections::References,
    furniture: &[SectionFurniture],
) {
    let taken = furniture.get(index);
    let Some(taken) = taken.filter(|t| t.headers.is_some() || t.footers.is_some()) else {
        super::sections::write_section(w, sections, index, refs);
        return;
    };
    let mut own = XmlWriter::new();
    super::sections::write_section(&mut own, sections, index, refs);
    let own = fragment(own);
    w.raw(&patch_section(&own, taken));
}

/// A `w:sectPr` the document's writer wrote, with the template's
/// references in place of its own on the sides the section takes them.
fn patch_section(own: &str, taken: &SectionFurniture) -> String {
    let open = "<w:sectPr>";
    let Some(body) = own
        .strip_prefix(open)
        .and_then(|rest| rest.strip_suffix("</w:sectPr>"))
    else {
        return own.to_owned();
    };
    let mut kept = String::new();
    let mut rest = body;
    // The references come first, each an empty element.
    while rest.starts_with("<w:headerReference ") || rest.starts_with("<w:footerReference ") {
        let header = rest.starts_with("<w:headerReference ");
        let end = rest.find("/>").map_or(rest.len(), |i| i + 2);
        let replaced = match header {
            true => taken.headers.is_some(),
            false => taken.footers.is_some(),
        };
        if !replaced {
            kept.push_str(&rest[..end]);
        }
        rest = &rest[end..];
    }
    let mut out = String::from(open);
    for (element, refs) in [
        ("w:headerReference", &taken.headers),
        ("w:footerReference", &taken.footers),
    ] {
        for (kind, id) in refs.iter().flatten() {
            out.push_str(&format!("<{element} w:type=\"{kind}\" r:id=\"{id}\"/>"));
        }
    }
    out.push_str(&kept);
    // `w:titlePg` stands before the document grid, the last element.
    let (rest, grid) = rest.split_at(rest.find("<w:docGrid ").unwrap_or(rest.len()));
    out.push_str(rest);
    if taken.title_page && !rest.contains("<w:titlePg/>") {
        out.push_str("<w:titlePg/>");
    }
    out.push_str(grid);
    out.push_str("</w:sectPr>");
    out
}

/// Writes the `w:pPr` of a paragraph that ends section `index`, as
/// [`super::sections::write_ending_paragraph_props`] does, with the
/// section's properties on its template.
pub(crate) fn write_ending_paragraph_props(
    w: &mut XmlWriter,
    paragraph: &Paragraph,
    sections: &[Section],
    index: usize,
    refs: &super::sections::References,
    furniture: &[SectionFurniture],
) {
    if furniture
        .get(index)
        .is_none_or(|t| t.headers.is_none() && t.footers.is_none())
    {
        super::sections::write_ending_paragraph_props(w, paragraph, sections, index, refs);
        return;
    }
    w.start("w:pPr", &[]);
    if paragraph.style != "Normal" {
        w.empty("w:pStyle", &[("w:val", &paragraph.style)]);
    }
    paragraph.format.write_inner(w);
    write_section(w, sections, index, refs, furniture);
    w.end("w:pPr");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_section_takes_the_template_s_references() {
        let own = "<w:sectPr><w:headerReference w:type=\"default\" r:id=\"rId4\"/>\
                   <w:footerReference w:type=\"default\" r:id=\"rId5\"/>\
                   <w:pgSz w:w=\"11906\" w:h=\"16838\"/></w:sectPr>";
        let taken = SectionFurniture {
            headers: Some(vec![("default", "rId9".into())]),
            footers: None,
            title_page: true,
        };
        assert_eq!(
            patch_section(own, &taken),
            "<w:sectPr><w:headerReference w:type=\"default\" r:id=\"rId9\"/>\
             <w:footerReference w:type=\"default\" r:id=\"rId5\"/>\
             <w:pgSz w:w=\"11906\" w:h=\"16838\"/><w:titlePg/></w:sectPr>"
        );
        // The title page stands before a baseline grid's document grid.
        let gridded = own.replace("</w:sectPr>", "<w:docGrid w:linePitch=\"280\"/></w:sectPr>");
        assert!(
            patch_section(&gridded, &taken)
                .ends_with("<w:titlePg/><w:docGrid w:linePitch=\"280\"/></w:sectPr>")
        );
    }

    #[test]
    fn normal_is_based_on_no_style() {
        // #1011: the report gives the base the file writes.
        let normal = BuiltinStyle::Normal.style();
        assert_eq!(base_of(&normal), None);
        let heading = BuiltinStyle::Heading(1).style();
        assert_eq!(base_of(&heading).as_deref(), Some("Normal"));
        let mut own = BuiltinStyle::Heading(2).style();
        own.based_on = Some("Heading1".into());
        assert_eq!(base_of(&own).as_deref(), Some("Heading1"));
    }

    #[test]
    fn a_variant_of_a_template_s_heading_is_followed_by_body_text() {
        let heading = ParagraphFormat {
            outline_level: Some(0),
            ..ParagraphFormat::default()
        };
        let sheet = DotxStyles {
            bytes: Vec::new(),
            styles: vec![DotxStyle {
                id: "Kop1".into(),
                name: "heading 1".into(),
                kind: DotxStyleKind::Paragraph,
                default: false,
                based_on: None,
                link: None,
                run: RunFormat::default(),
                look: Vec::new(),
                paragraph: heading,
                tab_stops: Vec::new(),
            }],
            run: RunFormat::default(),
            paragraph: ParagraphFormat::default(),
        };
        let mut variant = ParagraphStyle::new("Heading12", "Heading 1 2");
        variant.based_on = Some("Kop1".into());
        let mut part = ParagraphStyle::new("Part", "Part");
        part.based_on = Some("Normal".into());
        let placed = Placed {
            styles: vec![variant.clone(), part.clone()],
            ..Placed::default()
        };
        assert!(on_heading(&sheet, &placed, &variant));
        assert!(!on_heading(&sheet, &placed, &part));
    }

    #[test]
    fn colours_read() {
        assert_eq!(rgb("1F5FA8"), Some(Rgb(0x1f, 0x5f, 0xa8)));
        assert_eq!(rgb("auto"), None);
    }

    #[test]
    fn folios_lists_follow_the_templates_under_fresh_ids() {
        use crate::docx::{AbstractList, Instance, Level, NumFormat, Suffix};
        let template = br#"<?xml version="1.0"?><w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:abstractNum w:abstractNumId="3"><w:lvl w:ilvl="0"/></w:abstractNum><w:num w:numId="7"><w:abstractNumId w:val="3"/></w:num></w:numbering>"#;
        let scan = scan_numbering(template).unwrap();
        assert_eq!((scan.max_list, scan.max_instance), (Some(3), Some(7)));
        let mut own = Numbering {
            lists: vec![AbstractList {
                id: 0,
                name: String::new(),
                levels: vec![Level {
                    format: NumFormat::Decimal,
                    text: "%1".into(),
                    start: 1,
                    style: None,
                    suffix: Suffix::Tab,
                    indent: None,
                    run: RunFormat::default(),
                }],
            }],
            instances: vec![Instance {
                id: 1,
                list: 0,
                starts: vec![],
            }],
        };
        own.shift(4, 7);
        let out = String::from_utf8(splice_numbering(template, &scan, &own)).unwrap();
        assert_eq!(out.matches("<?xml").count(), 1, "{out}");
        let lists = out.find(r#"w:abstractNumId="4""#).unwrap();
        let first_num = out.find("<w:num ").unwrap();
        let ours = out
            .find(r#"<w:num w:numId="8"><w:abstractNumId w:val="4"/>"#)
            .unwrap();
        assert!(lists < first_num && first_num < ours, "{out}");
        assert!(out.ends_with("</w:num></w:numbering>"), "{out}");
        // `w:numIdMacAtCleanup` stays last.
        let cleanup = br#"<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num><w:numIdMacAtCleanup w:val="1"/></w:numbering>"#;
        let scan = scan_numbering(cleanup).unwrap();
        let out = String::from_utf8(splice_numbering(cleanup, &scan, &own)).unwrap();
        assert!(
            out.ends_with(r#"<w:numIdMacAtCleanup w:val="1"/></w:numbering>"#),
            "{out}"
        );
        assert!(out.find(r#"w:numId="8""#).unwrap() < out.find("numIdMacAtCleanup").unwrap());
        // Ids no template has are refused.
        let huge = br#"<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:num w:numId="4294967295"/></w:numbering>"#;
        assert!(scan_numbering(huge).is_none());
    }
}
