//! What a template's parts may name outside the document (SPEC §14.3,
//! D-1825-1).
//!
//! A part of a template is copied into every document written on it, so a
//! linked picture or a field that reads an address would have Office
//! contact whatever the template's maker chose when the document is
//! opened. A part that Folio copies may therefore name only links that a
//! reader follows, to `http`, `https` and `mailto` addresses (the rule of
//! `#link`, D-604-1). Anything else is refused: a part that lost its
//! relationship would show a broken picture.
//!
//! Markup is read as Word reads it where that decides what a field is: a
//! field's code may be split over runs and paragraphs, hold other fields,
//! and stand partly in tracked changes. Where the code's name cannot be
//! told, since another field or content of another namespace stands in it,
//! the part is refused.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;

use quick_xml::XmlVersion;
use quick_xml::events::{BytesDecl, BytesRef, BytesStart, Event};
use quick_xml::name::ResolveResult;
use quick_xml::reader::NsReader;

use crate::ns;
use crate::template::{
    Archive, Limits, TemplateError, TemplatePart, TemplateRel, attr, parse_rels, walk,
};

/// The fields that read a file, an address or another program.
const READING: [&str; 10] = [
    "INCLUDEPICTURE",
    "INCLUDETEXT",
    "INCLUDE",
    "IMPORT",
    "LINK",
    "DDE",
    "DDEAUTO",
    "RD",
    "DATABASE",
    "DATA",
];

/// Stands in a field's code for what is not text: a field in it, or an
/// element of another namespace.
const OBJECT: char = '\u{FFFC}';

/// Stands in a field's code for white space at the ends of an element
/// without `xml:space="preserve"`, which a reader may leave out.
const LOOSE_SPACE: char = '\u{FFFD}';

/// Whether a link may open an address: `http` and `https` with a host, and
/// `mailto` (D-604-1).
fn web_address(address: &str) -> bool {
    let Some((scheme, rest)) = address.split_once(':') else {
        return false;
    };
    match scheme.to_ascii_lowercase().as_str() {
        "http" | "https" => rest
            .strip_prefix("//")
            .is_some_and(|r| !r.starts_with(['/', '\\', '?', '#']) && !r.is_empty()),
        "mailto" => !rest.is_empty(),
        _ => false,
    }
}

/// Whether a link may stand in a template: to a web page or an email
/// address, or to a place in the document (`#name`).
fn link_allowed(address: &str) -> bool {
    address.starts_with('#') || web_address(address)
}

/// An address of the template's as a message shows it: short, and without
/// control characters.
fn shown(address: &str) -> String {
    let mut out: String = address
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect();
    if address.chars().count() > 80 {
        out.push('…');
    }
    out
}

fn link_to(address: &str) -> String {
    format!(
        "a link to `{}`, where only `http`, `https` and `mailto` addresses may stand",
        shown(address)
    )
}

fn refused(part: &TemplatePart, what: String) -> TemplateError {
    TemplateError::Outside {
        part: part.name.clone(),
        what,
    }
}

/// The last segment of a relationship's type.
fn kind(rel: &TemplateRel) -> &str {
    rel.kind.rsplit('/').next().unwrap_or(&rel.kind)
}

/// The check of a template's parts.
pub(crate) struct Check {
    limits: Limits,
    /// What the drawing data of all its shapes may still unpack to.
    left: Cell<u64>,
}

impl Check {
    pub(crate) fn new(limits: Limits) -> Self {
        Self {
            limits,
            left: Cell::new(limits.unpacked_bytes),
        }
    }

    /// Checks an XML part that is copied: its relationships and its markup.
    pub(crate) fn part(&self, part: &TemplatePart) -> Result<(), TemplateError> {
        check_rels(part)?;
        self.xml(part, false)
    }

    /// Checks a part's markup, and what it names if it is an SVG drawing
    /// under another name.
    fn xml(&self, part: &TemplatePart, inner: bool) -> Result<(), TemplateError> {
        self.markup(part, inner)?;
        match self.is_svg(part)? {
            true => self.svg(part),
            false => Ok(()),
        }
    }

    /// Checks an image that is copied: its relationships, and what it names
    /// where it is an SVG drawing, whatever its file's name.
    pub(crate) fn image(&self, part: &TemplatePart) -> Result<(), TemplateError> {
        check_rels(part)?;
        let start = part.bytes.trim_ascii_start();
        // Markup, or text that starts with a mark of its encoding, which no
        // picture of pixels does.
        let marks: [&[u8]; 5] = [b"<", b"\xEF\xBB\xBF", b"\xFF\xFE", b"\xFE\xFF", b"\x00<"];
        // A compressed drawing is not read; compressed metafiles hold no
        // address.
        if start.starts_with(b"\x1F\x8B") && !packs_metafile(start) {
            return Err(TemplateError::Malformed(part.name.clone()));
        }
        if !marks.iter().any(|mark| start.starts_with(mark)) {
            return Ok(());
        }
        // Other markup is no picture, whatever its name says.
        match self.is_svg(part)? {
            true => self.svg(part),
            false => Err(TemplateError::Malformed(part.name.clone())),
        }
    }

    /// Whether a part's root is an SVG drawing's.
    fn is_svg(&self, part: &TemplatePart) -> Result<bool, TemplateError> {
        let mut svg = false;
        walk(&part.bytes, &part.name, self.limits, |path, start, _| {
            svg |= path.is_empty() && start.local_name().as_ref() == "svg";
        })?;
        Ok(svg)
    }

    /// Checks that an SVG drawing holds all it shows, as Folio's own do.
    fn svg(&self, part: &TemplatePart) -> Result<(), TemplateError> {
        // Within the limit on nesting.
        walk(&part.bytes, &part.name, self.limits, |_, _, _| {})?;
        let malformed = || TemplateError::Malformed(part.name.clone());
        let linked = |at: &str| refused(part, format!("linked content at `{}`", shown(at)));
        let text = std::str::from_utf8(&part.bytes).map_err(|_| malformed())?;
        let mut reader = quick_xml::Reader::from_str(text);
        // A style sheet's text.
        let mut style = String::new();
        let mut in_style = false;
        loop {
            let event = reader.read_event().map_err(|_| malformed())?;
            match event {
                // A style sheet holds text alone, which is read whole.
                Event::Start(_) | Event::Empty(_) if in_style => return Err(malformed()),
                Event::Start(ref start) | Event::Empty(ref start) => {
                    let element = start.local_name();
                    let element: &str = element.as_ref();
                    if element == "script" {
                        return Err(refused(part, "a script in an image".to_owned()));
                    }
                    if element == "style" && matches!(event, Event::Start(_)) {
                        in_style = true;
                        style.clear();
                    }
                    let animates = element == "set" || element.starts_with("animate");
                    for attribute in start.attributes().with_checks(false) {
                        let attribute = attribute.map_err(|_| malformed())?;
                        let name = attribute.key.local_name();
                        let name: &str = name.as_ref();
                        // A drawing program writes namespaces, and the
                        // extensions a part of the drawing needs, as
                        // entities of the drawing's own. They are names and
                        // not addresses.
                        if attribute.key.as_namespace_binding().is_some()
                            || name == "requiredExtensions"
                        {
                            continue;
                        }
                        let value = attribute
                            .normalized_value(XmlVersion::Implicit1_0)
                            .map_err(|_| malformed())?;
                        let leads = match name {
                            "href" if element == "a" => {
                                let address = value.trim();
                                !address.is_empty() && !link_allowed(address)
                            }
                            // A list of addresses, and a page.
                            "srcset" | "srcdoc" => !value.trim().is_empty(),
                            "href" | "src" | "base" | "data" | "poster" | "background" => {
                                leads_out(&value) || holds_drawing(&value)
                            }
                            // What an animation sets an address to.
                            "to" | "from" | "by" | "values" if animates => value
                                .split(';')
                                .any(|value| leads_out(value) || holds_drawing(value)),
                            // What a script does on an event.
                            _ => {
                                attribute.key.prefix().is_none()
                                    && name.starts_with("on")
                                    && name.chars().all(|c| c.is_ascii_alphabetic())
                            }
                        };
                        if leads {
                            return Err(linked(&value));
                        }
                        if let Some(at) = css_address(&value) {
                            return Err(linked(&at));
                        }
                    }
                }
                Event::Text(text) if in_style => style.push_str(&text.xml10_content()),
                Event::CData(text) if in_style => style.push_str(&text.xml10_content()),
                Event::GeneralRef(name) if in_style => {
                    push_reference(&mut style, &name, malformed)?
                }
                Event::End(_) if in_style => {
                    if let Some(at) = css_address(&style) {
                        return Err(linked(&at));
                    }
                    style.clear();
                    in_style = false;
                }
                Event::PI(instruction) if instruction.target() == "xml-stylesheet" => {
                    return Err(linked(instruction.content().trim()));
                }
                Event::DocType(kind) if !plain_doctype(&kind.xml10_content()) => {
                    return Err(malformed());
                }
                Event::Decl(decl) => check_encoding(&decl, text, malformed)?,
                Event::Eof => return Ok(()),
                _ => {}
            }
        }
    }

    /// Checks the drawing that a VML shape carries beside its own
    /// (`o:gfxdata`): a package in base 64, which Word reads the shape
    /// from. It is copied as it is, so nothing in it goes unread.
    fn drawing_data(&self, part: &TemplatePart, data: &str) -> Result<(), TemplateError> {
        let limits = Limits {
            unpacked_bytes: self.left.get(),
            ..self.limits
        };
        let check = || -> Result<(), TemplateError> {
            let bytes = base64(data).ok_or(TemplateError::NotZip)?;
            let mut archive = Archive::open(&bytes, limits)?;
            let mut names = BTreeSet::new();
            for i in 0..archive.zip.len() {
                let name = archive.zip.name_for_index(i).and_then(Result::ok);
                names.insert(name.ok_or(TemplateError::NotZip)?.into_owned());
            }
            // Each entry once, whatever the case of its name: the archive
            // gives only the last of a name, and another reader may take
            // the first.
            let listed = bytes.windows(4).filter(|w| w == b"PK\x01\x02").count();
            let folded: BTreeSet<String> = names.iter().map(|n| n.to_ascii_lowercase()).collect();
            if listed != folded.len() {
                return Err(TemplateError::NotZip);
            }
            for name in &names {
                let name = name.clone();
                let inner = archive.part(&name)?;
                self.left.set(limits.unpacked_bytes - archive.unpacked);
                let lower = name.to_ascii_lowercase();
                match lower.rsplit('.').next() {
                    Some("rels") => {
                        // Of a part under that very name, which is checked
                        // with them, or of the package.
                        let source = name.replacen("_rels/", "", 1);
                        let source = source.strip_suffix(".rels").unwrap_or_default();
                        if !names.contains(source) && name != "_rels/.rels" {
                            return Err(TemplateError::Malformed(name));
                        }
                        self.markup(&inner, true)?;
                        let dir = source.rsplit_once('/').map_or("", |(dir, _)| dir);
                        let rels = parse_rels(&inner.bytes, dir, &name, limits, &mut 0)?;
                        if relationships(&inner, limits)? != rels.len() {
                            return Err(TemplateError::Malformed(name));
                        }
                        check_rels(&TemplatePart { rels, ..inner })?;
                    }
                    Some("xml") => self.xml(&inner, true)?,
                    Some("png" | "jpg" | "jpeg" | "jpe" | "jfif" | "gif" | "bmp" | "dib")
                    | Some("tif" | "tiff" | "webp" | "ico" | "wdp" | "jxr" | "hdp")
                    | Some("emf" | "wmf" | "emz" | "wmz" | "svg") => self.image(&inner)?,
                    _ if name.ends_with('/') => {}
                    _ => return Err(TemplateError::Malformed(name)),
                }
            }
            Ok(())
        };
        check().map_err(|error| match error {
            TemplateError::Outside { what, .. } => refused(part, what),
            TemplateError::Limit(what) => TemplateError::Limit(what),
            TemplateError::Malformed(name) => refused(
                part,
                format!(
                    "a shape whose drawing data cannot be read, at `{}`",
                    shown(&name)
                ),
            ),
            _ => refused(part, "a shape whose drawing data cannot be read".to_owned()),
        })
    }
}

/// Whether compressed bytes hold a Windows metafile, by how its header
/// starts: an enhanced one, a placeable one or a plain one, of type 1 or 2.
fn packs_metafile(bytes: &[u8]) -> bool {
    let mut start = [0; 4];
    let read = flate2::read::GzDecoder::new(bytes).read_exact(&mut start);
    let headers = [
        *b"\x01\0\0\0",
        *b"\xD7\xCD\xC6\x9A",
        *b"\x01\0\x09\0",
        *b"\x02\0\x09\0",
    ];
    read.is_ok() && headers.contains(&start)
}

/// How many relationships a part holds that is copied as it is. They must
/// read the same to every reader: with no attribute of another namespace,
/// and no address given as the name of a part.
fn relationships(part: &TemplatePart, limits: Limits) -> Result<usize, TemplateError> {
    let mut plain = true;
    let mut count = 0;
    walk(&part.bytes, &part.name, limits, |_, start, _| {
        count += usize::from(start.local_name().as_ref() == "Relationship");
        plain &= start
            .attributes()
            .with_checks(false)
            .flatten()
            .all(|a| a.key.prefix().is_none() || a.key.as_namespace_binding().is_some());
        if attr(start, "TargetMode").as_deref() != Some("External") {
            let target = attr(start, "Target").unwrap_or_default();
            plain &= !target.contains([':', '\\']) && !target.trim_start().starts_with("//");
        }
    })?;
    match plain {
        true => Ok(count),
        false => Err(TemplateError::Malformed(part.name.clone())),
    }
}

/// Checks that a part is declared to be in the encoding it is read in: in
/// another, a reader that follows the declaration would read other markup.
fn check_encoding(
    decl: &BytesDecl<'_>,
    text: &str,
    malformed: impl Fn() -> TemplateError,
) -> Result<(), TemplateError> {
    match decl.encoding() {
        Some(Ok(encoding)) => {
            let encoding = encoding.to_ascii_lowercase();
            // Encodings in which ASCII text reads the same.
            let ascii = encoding == "us-ascii"
                || encoding.starts_with("iso-8859-")
                || encoding.starts_with("windows-125");
            match encoding == "utf-8" || ascii && text.is_ascii() {
                true => Ok(()),
                false => Err(malformed()),
            }
        }
        Some(Err(_)) => Err(malformed()),
        _ => Ok(()),
    }
}

/// Whether a drawing's document type names nothing outside it: SVG's own,
/// with no more in it than entities of plain text, which drawing programs
/// write. Where the drawing uses one is checked there.
fn plain_doctype(kind: &str) -> bool {
    // The last text in quotation marks before the entities is the file's
    // address.
    let mut address = None;
    let mut rest = kind;
    let inner = loop {
        let Some(at) = rest.find(['"', '\'', '[']) else {
            break "";
        };
        let (mark, after) = rest[at..].split_at(1);
        if mark == "[" {
            break after;
        }
        let Some((literal, after)) = after.split_once(mark) else {
            return false;
        };
        address = Some(literal);
        rest = after;
    };
    address.is_none_or(|address| address.starts_with("http://www.w3.org/"))
        && !["SYSTEM", "PUBLIC"].iter().any(|word| inner.contains(word))
        // An entity with markup in it, written out or as references, would
        // put unread elements into the drawing.
        && !inner.replace("<!ENTITY", "").contains(['<', '&', '%'])
}

/// Whether an address is data that holds another drawing or a page, which
/// could name addresses in turn.
fn holds_drawing(address: &str) -> bool {
    let kind: String = address
        .trim_start_matches(|c: char| c <= ' ')
        .chars()
        .take(40)
        .collect::<String>()
        .to_ascii_lowercase();
    // Pictures of pixels, and the fonts of the drawing's own text.
    let plain = [
        "image/png",
        "image/jpeg",
        "image/jpg",
        "image/gif",
        "image/webp",
        "image/bmp",
        "font/",
        "application/font",
        "application/x-font",
        "application/vnd.ms-fontobject",
    ];
    kind.strip_prefix("data:")
        .is_some_and(|kind| !plain.iter().any(|plain| kind.starts_with(plain)))
}

/// Puts the text of a character or entity reference after `text`. One of a
/// document's own entities cannot be read.
fn push_reference(
    text: &mut String,
    name: &BytesRef<'_>,
    malformed: impl Fn() -> TemplateError,
) -> Result<(), TemplateError> {
    match name.resolve_char_ref().map_err(|_| malformed())? {
        Some(c) => text.push(c),
        None => {
            text.push_str(quick_xml::escape::resolve_predefined_entity(name).ok_or_else(malformed)?)
        }
    }
    Ok(())
}

/// The longest address read in a style.
const ADDRESS: usize = 2_048;

/// The address a style names that leads out of the drawing, in `url(..)`,
/// or what of it may name one in another way.
fn css_address(style: &str) -> Option<String> {
    let raw = without_comments(style);
    let style = css_text(&raw);
    let lower = style.to_ascii_lowercase();
    let names = ["@import", "image-set(", "src("];
    if let Some(at) = names.iter().find_map(|name| lower.find(name)) {
        return Some(style[at..].chars().take(ADDRESS).collect());
    }
    // The address of a namespace, with its prefix or without, is a name.
    let ident = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    // Where reading the escapes made such a rule, it is a word of another.
    let raw = raw.to_ascii_lowercase();
    let written = raw.matches("@namespace").count() - raw.matches("\\@namespace").count();
    let escaped = lower.matches("@namespace").count() != written;
    let named: BTreeSet<usize> = lower
        .match_indices("@namespace")
        .filter(|_| !escaped)
        .map(|(at, rule)| {
            let rest = lower[at + rule.len()..].trim_start();
            let after = match rest.starts_with("url(") {
                true => rest,
                false => rest.trim_start_matches(ident).trim_start(),
            };
            lower.len() - after.len()
        })
        .collect();
    lower.match_indices("url(").find_map(|(at, url)| {
        if named.contains(&at) {
            return None;
        }
        let address: String = style[at + url.len()..]
            .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '"' | '\''))
            .chars()
            .take(ADDRESS)
            .take_while(|c| !matches!(c, '(' | ')' | '"' | '\''))
            .collect();
        // One cut short is not read to its end, but that of data is told by
        // its start.
        let data = address.trim_start().get(..5);
        let cut = address.chars().count() == ADDRESS
            && !data.is_some_and(|start| start.eq_ignore_ascii_case("data:"));
        (cut || leads_out(&address) || holds_drawing(&address)).then_some(address)
    })
}

/// A style's text without its comments, where it is plain what is one: with
/// no quotation marks or escapes, and outside parentheses, in which `/*` may
/// be part of an address.
fn without_comments(style: &str) -> Cow<'_, str> {
    if !style.contains("/*") || style.contains(['"', '\'', '\\']) {
        return Cow::Borrowed(style);
    }
    let mut out = String::with_capacity(style.len());
    let mut rest = style;
    let mut open = false;
    while let Some(at) = rest.find(['(', ')', '/']) {
        if !open && rest[at..].starts_with("/*") {
            out.push_str(&rest[..at]);
            out.push(' ');
            rest = rest[at + 2..]
                .split_once("*/")
                .map_or("", |(_, after)| after);
            continue;
        }
        match rest.as_bytes()[at] {
            b'(' => open = true,
            b')' => open = false,
            _ => {}
        }
        out.push_str(&rest[..=at]);
        rest = &rest[at + 1..];
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// A style's text with its escapes (`\75` for `u`) read.
fn css_text(style: &str) -> Cow<'_, str> {
    if !style.contains('\\') {
        return Cow::Borrowed(style);
    }
    let mut out = String::with_capacity(style.len());
    let mut chars = style.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let mut code = 0;
        let mut digits = 0;
        while digits < 6
            && let Some(digit) = chars.peek().and_then(|c| c.to_digit(16))
        {
            code = code * 16 + digit;
            digits += 1;
            chars.next();
        }
        if digits > 0 {
            chars.next_if(|c| c.is_whitespace());
            out.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
        } else {
            // Any other character stands for itself, a backslash too, and a
            // line's end for nothing.
            out.extend(chars.next().filter(|c| !matches!(c, '\n' | '\r' | '\u{c}')));
        }
    }
    Cow::Owned(out)
}

/// Reads base 64, with the white space Word breaks its lines with.
fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut held) = (0u32, 0);
    let mut padded = false;
    for b in text.bytes().filter(|b| !b.is_ascii_whitespace()) {
        let digit = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            // Padding, after which nothing stands.
            b'=' => {
                padded = true;
                continue;
            }
            _ => return None,
        };
        if padded {
            return None;
        }
        bits = bits << 6 | u32::from(digit);
        held += 6;
        if held >= 8 {
            held -= 8;
            out.push((bits >> held) as u8);
            bits &= (1 << held) - 1;
        }
    }
    Some(out)
}

/// Checks the relationships of a part that is copied with them.
fn check_rels(part: &TemplatePart) -> Result<(), TemplateError> {
    for rel in part.rels.iter().filter(|r| r.external) {
        if kind(rel) != "hyperlink" {
            return Err(refused(
                part,
                format!(
                    "linked content (`{}`) at `{}`",
                    kind(rel),
                    shown(&rel.target)
                ),
            ));
        }
        if !link_allowed(&rel.target) {
            return Err(refused(part, link_to(&rel.target)));
        }
    }
    Ok(())
}

impl Check {
    /// Checks a part's markup. `inner` says that the part is in the drawing
    /// data of another's shape, where Word writes no such data again.
    fn markup(&self, part: &TemplatePart, inner: bool) -> Result<(), TemplateError> {
        // Within the limit on nesting, which the rest relies on.
        walk(&part.bytes, &part.name, self.limits, |_, _, _| {})?;
        let malformed = || TemplateError::Malformed(part.name.clone());
        let text = std::str::from_utf8(&part.bytes).map_err(|_| malformed())?;
        let mut reader = NsReader::from_str(text);
        let mut open = Open::default();
        let mut fields = Fields::default();
        let external = part.rels.iter().filter(|r| r.external);
        let cx = Cx {
            check: self,
            part,
            inner,
            external: external
                .map(|r| (r.id.as_str(), r.target.as_str()))
                .collect(),
        };
        loop {
            let event = reader.read_event().map_err(|_| malformed())?;
            match event {
                Event::Start(ref start) | Event::Empty(ref start) => {
                    let element = cx.element(&reader, start, &open, &mut fields)?;
                    if matches!(event, Event::Start(_)) {
                        open.push(element);
                    } else if element.is(TEXT_BOX) {
                        fields.leave_story().map_err(|what| refused(part, what))?;
                    }
                }
                Event::End(_) => {
                    let ended = open.pop().ok_or_else(malformed)?;
                    fields.end_text(&open, &ended);
                    if ended.is(TEXT_BOX) {
                        fields.leave_story().map_err(|what| refused(part, what))?;
                    }
                }
                Event::Text(text) => fields.text(&open, &text.xml10_content()),
                Event::CData(text) => fields.text(&open, &text.xml10_content()),
                Event::GeneralRef(name) => {
                    let mut text = String::new();
                    push_reference(&mut text, &name, malformed)?;
                    fields.text(&open, &text);
                }
                // Office refuses a part with a document type, whose entities
                // could spell anything.
                Event::DocType(_) => return Err(malformed()),
                Event::Decl(decl) => check_encoding(&decl, text, malformed)?,
                Event::Eof => break,
                _ => {}
            }
        }
        fields.finish().map_err(|what| refused(part, what))
    }
}

/// The namespaces the check tells apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Space {
    /// WordprocessingML, transitional or strict.
    Word,
    /// VML and its Office additions.
    Vml,
    /// The attributes that name relationships.
    Rels,
    /// Any other.
    Other,
}

fn space_of(resolved: ResolveResult<'_>) -> Space {
    let ResolveResult::Bound(namespace) = resolved else {
        return Space::Other;
    };
    match namespace.as_ref() {
        ns::WORDML | "http://purl.oclc.org/ooxml/wordprocessingml/main" => Space::Word,
        "urn:schemas-microsoft-com:vml" | "urn:schemas-microsoft-com:office:office" => Space::Vml,
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
        | "http://purl.oclc.org/ooxml/officeDocument/relationships" => Space::Rels,
        _ => Space::Other,
    }
}

/// The element of a text box's own text, whose fields are its own.
const TEXT_BOX: &str = "txbxContent";

/// An open element.
struct Element {
    space: Space,
    name: String,
    /// Whether it keeps its white space.
    preserve: bool,
}

impl Element {
    /// Whether it is WordprocessingML's element of this name.
    fn is(&self, name: &str) -> bool {
        self.space == Space::Word && self.name == name
    }

    /// Whether the text it holds is a field's code, or plain text; `None`
    /// for an element that holds no text.
    fn code(&self) -> Option<bool> {
        match self.name.as_str() {
            "instrText" | "delInstrText" if self.space == Space::Word => Some(true),
            "t" | "delText" if self.space == Space::Word => Some(false),
            _ => None,
        }
    }
}

/// The elements open around a place, outermost first.
#[derive(Default)]
struct Open {
    elements: Vec<Element>,
    /// How many of them are the properties of a run, hold what a tracked
    /// change deletes, and hold what one inserts.
    within: [usize; 3],
}

impl Open {
    fn kinds(element: &Element) -> [bool; 3] {
        [
            element.is("rPr"),
            element.is("del") || element.is("moveFrom"),
            element.is("ins") || element.is("moveTo"),
        ]
    }

    fn push(&mut self, element: Element) {
        for (count, is) in self.within.iter_mut().zip(Self::kinds(&element)) {
            *count += usize::from(is);
        }
        self.elements.push(element);
    }

    fn pop(&mut self) -> Option<Element> {
        let element = self.elements.pop()?;
        for (count, is) in self.within.iter_mut().zip(Self::kinds(&element)) {
            *count -= usize::from(is);
        }
        Some(element)
    }

    /// Whether the place is in the properties of a run.
    fn in_properties(&self) -> bool {
        self.within[0] > 0
    }

    /// The readings of the text that hold the place ([`READINGS`]).
    fn readings(&self) -> [bool; READINGS] {
        [true, self.within[1] == 0, self.within[2] == 0]
    }
}

/// What the check of a part's elements reads.
struct Cx<'a> {
    check: &'a Check,
    part: &'a TemplatePart,
    inner: bool,
    /// The addresses of the part's external relationships, by their ids.
    external: BTreeMap<&'a str, &'a str>,
}

impl Cx<'_> {
    /// Checks an element's attributes, and tells `fields` of it.
    fn element(
        &self,
        reader: &NsReader<&[u8]>,
        start: &BytesStart<'_>,
        open: &Open,
        fields: &mut Fields,
    ) -> Result<Element, TemplateError> {
        let malformed = || TemplateError::Malformed(self.part.name.clone());
        let refuse = |what: String| refused(self.part, what);
        let mut element = Element {
            space: space_of(reader.resolver().resolve_element(start.name()).0),
            name: start.local_name().as_ref().to_owned(),
            preserve: false,
        };
        let linked = |address: &str| {
            refuse(format!(
                "linked content (`{}`) at `{}`",
                shown(start.local_name().as_ref()),
                shown(address)
            ))
        };
        let mut codes = Vec::new();
        let mut mark = None;
        for attribute in start.attributes().with_checks(false) {
            let attribute = attribute.map_err(|_| malformed())?;
            // A namespace is compared as it is written, so one written with
            // references would not be known.
            if attribute.key.as_namespace_binding().is_some() && attribute.value.contains('&') {
                return Err(malformed());
            }
            let value = attribute
                .normalized_value(XmlVersion::Implicit1_0)
                .map_err(|_| malformed())?;
            let (resolved, name) = reader.resolver().resolve_attribute(attribute.key);
            let space = space_of(resolved);
            let name: &str = name.as_ref();
            match (element.space, name) {
                // An address allowed as a link is allowed as nothing else.
                _ if space == Space::Rels || name == "relid" => {
                    let link = matches!(
                        element.name.as_str(),
                        "hyperlink"
                            | "hlinkClick"
                            | "hlinkHover"
                            | "hlinkMouseOver"
                            // The page an online picture came from.
                            | "picAttrSrcUrl"
                    );
                    if !link && let Some(target) = self.external.get(&*value) {
                        return Err(linked(target));
                    }
                }
                (Space::Vml, "src" | "althref") if names_file(&value) => {
                    return Err(linked(&value));
                }
                (Space::Vml, "href") => {
                    // A shape's is a link; any other element's is
                    // where a picture came from.
                    let picture = !matches!(
                        element.name.as_str(),
                        "shape"
                            | "shapetype"
                            | "group"
                            | "rect"
                            | "roundrect"
                            | "oval"
                            | "line"
                            | "polyline"
                            | "arc"
                            | "curve"
                            | "image"
                    );
                    let address = value.trim();
                    if picture && names_file(address) {
                        return Err(linked(address));
                    }
                    if !picture && !address.is_empty() && !link_allowed(address) {
                        return Err(refuse(link_to(address)));
                    }
                }
                // A video's page, which plays in the document.
                (_, "embeddedHtml") => return Err(linked(&value)),
                (Space::Vml, "gfxdata") if !value.is_empty() => {
                    if self.inner {
                        return Err(refuse("a shape within a shape's drawing data".to_owned()));
                    }
                    self.check.drawing_data(self.part, &value)?;
                }
                (Space::Word, "instr") if element.name == "fldSimple" => {
                    codes.push(value.into_owned());
                }
                (Space::Word, "fldCharType") if space == Space::Word => {
                    mark = Some(value.into_owned());
                }
                (_, "space") if attribute.key.as_ref() == "xml:space" => {
                    element.preserve = value == "preserve";
                }
                _ => {}
            }
        }
        let readings = open.readings();
        if element.is("fldSimple") {
            fields.add(OBJECT, readings);
            for code in codes {
                check_code(&code).map_err(refuse)?;
            }
        } else if element.is("fldChar") {
            fields
                .mark(mark.as_deref().unwrap_or_default(), readings)
                .map_err(refuse)?;
        } else if element.is(TEXT_BOX) {
            fields.enter_story();
        } else if element.space == Space::Word {
            match element.name.as_str() {
                "p" | "tab" | "ptab" | "br" | "cr" => fields.add(' ', readings),
                "sym" => fields.add(OBJECT, readings),
                _ => {}
            }
        } else if !open.in_properties() {
            fields.add(OBJECT, readings);
        }
        Ok(element)
    }
}

/// Whether the address of a picture in VML names a file elsewhere: not a
/// bare file name, which old files keep of a picture they hold.
fn names_file(address: &str) -> bool {
    leads_out(address)
        || holds_drawing(address)
        || !own_data(address) && address.contains(['/', '\\'])
}

/// Whether an address is data, a place in the document, or a part of a
/// message (`cid:`).
fn own_data(address: &str) -> bool {
    let scheme = |s: &str| {
        address
            .get(..s.len())
            .is_some_and(|a| a.eq_ignore_ascii_case(s))
    };
    address.starts_with('#') || scheme("cid:") || scheme("data:")
}

/// Whether an address leads out of the file that names it.
fn leads_out(address: &str) -> bool {
    let address = address.trim_start_matches(|c: char| c <= ' ');
    !own_data(address) && (address.starts_with(['/', '\\']) || address.contains(':'))
}

/// How many ways text with tracked changes is read: as it stands, without
/// what they delete, and without what they insert.
const READINGS: usize = 3;

/// A field whose end has not been read.
#[derive(Default)]
struct Field {
    code: String,
    /// Whether its result has started, whose plain text and objects are not
    /// its code.
    result: bool,
}

/// The fields of one reading of a part.
#[derive(Default)]
struct Reading {
    /// The fields being read, outermost first.
    open: Vec<Field>,
    /// For each text box being read, how many fields stand open around it,
    /// which its own do not touch.
    stories: Vec<usize>,
}

impl Reading {
    /// The innermost field open in the text being read.
    fn innermost(&mut self) -> Option<&mut Field> {
        let base = self.stories.last().copied().unwrap_or(0);
        self.open[base..].last_mut()
    }

    /// Puts a character in the innermost field's code.
    fn add(&mut self, c: char) {
        if let Some(field) = self.innermost()
            && !field.result
            && !field.code.ends_with(c)
        {
            field.code.push(c);
        }
    }

    /// Reads a `w:fldChar`.
    fn mark(&mut self, mark: &str) -> Result<(), String> {
        match mark {
            "begin" => {
                self.add(OBJECT);
                self.open.push(Field::default());
            }
            "separate" => {
                if let Some(field) = self.innermost()
                    && !std::mem::replace(&mut field.result, true)
                {
                    check_code(&field.code)?;
                }
            }
            "end" => {
                if self.innermost().is_some()
                    && let Some(field) = self.open.pop()
                {
                    check_code(&field.code)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Reads an element's text: `code` where it is one of a field's code,
    /// else plain text, which is code before a field's result.
    fn text(&mut self, text: &str, code: bool) {
        if self.innermost().is_none() && code {
            // Code whose field's start is missing.
            self.open.push(Field {
                result: true,
                ..Field::default()
            });
        }
        if let Some(field) = self.innermost()
            && (code || !field.result)
        {
            field.code.push_str(text);
        }
    }

    /// Ends the text box being read, and the fields left open in it.
    fn leave_story(&mut self) -> Result<(), String> {
        let base = self.stories.pop().unwrap_or(0).min(self.open.len());
        self.open
            .drain(base..)
            .try_for_each(|field| check_code(&field.code))
    }
}

/// The fields of a part, in each reading of it.
#[derive(Default)]
struct Fields {
    readings: [Reading; READINGS],
    /// The text of the element being read.
    pending: String,
}

impl Fields {
    /// The readings that `held` says hold a place.
    fn held(&mut self, held: [bool; READINGS]) -> impl Iterator<Item = &mut Reading> {
        let readings = self.readings.iter_mut().zip(held);
        readings.filter_map(|(reading, held)| held.then_some(reading))
    }

    fn add(&mut self, c: char, held: [bool; READINGS]) {
        self.held(held).for_each(|reading| reading.add(c));
    }

    fn mark(&mut self, mark: &str, held: [bool; READINGS]) -> Result<(), String> {
        self.held(held).try_for_each(|reading| reading.mark(mark))
    }

    /// Reads a piece of an element's text.
    fn text(&mut self, open: &Open, text: &str) {
        if open.elements.last().is_some_and(|e| e.code().is_some()) {
            self.pending.push_str(text);
        }
    }

    /// Ends an element of text.
    fn end_text(&mut self, open: &Open, element: &Element) {
        let Some(code) = element.code() else {
            return;
        };
        let text = std::mem::take(&mut self.pending);
        let mut held = open.readings();
        held[1] &= !element.name.starts_with("del");
        let kept = text.trim();
        let text = match element.preserve || kept.len() == text.len() {
            true => text,
            false => format!("{LOOSE_SPACE}{kept}{LOOSE_SPACE}"),
        };
        self.held(held)
            .for_each(|reading| reading.text(&text, code));
    }

    fn enter_story(&mut self) {
        for reading in &mut self.readings {
            reading.stories.push(reading.open.len());
        }
    }

    fn leave_story(&mut self) -> Result<(), String> {
        self.readings.iter_mut().try_for_each(Reading::leave_story)
    }

    /// Checks the fields left open at the part's end.
    fn finish(&self) -> Result<(), String> {
        let mut open = self.readings.iter().flat_map(|reading| &reading.open);
        open.try_for_each(|field| check_code(&field.code))
    }
}

/// Checks a field's code: that it reads nothing outside the document, and
/// that a link it makes opens a web page or an email address.
fn check_code(code: &str) -> Result<(), String> {
    // White space a reader may leave out, there and left out.
    let spaced = code.replace(LOOSE_SPACE, " ");
    let glued: String = code.chars().filter(|&c| c != LOOSE_SPACE).collect();
    let (glued_name, glued_rest) = field_name(&glued)?;
    refuse_reading(&glued_name)?;
    let (name, rest) = field_name(&spaced)?;
    refuse_reading(&name)?;
    for (name, rest) in [(name, rest), (glued_name, glued_rest)] {
        if name != "HYPERLINK" {
            continue;
        }
        for address in link_addresses(rest) {
            if !link_allowed(&address) {
                return Err(link_to(&address.replace(OBJECT, "…")));
            }
        }
    }
    Ok(())
}

fn refuse_reading(name: &str) -> Result<(), String> {
    match READING.contains(&name) {
        true => Err(format!(
            "a field that reads another file or address (`{name}`)"
        )),
        false => Ok(()),
    }
}

/// A field's name in capitals, and the rest of its code. An error where
/// something other than text stands in a name that could then be one Folio
/// refuses.
fn field_name(code: &str) -> Result<(String, &str), String> {
    // A calculation (`=`) has no name.
    let code = code.trim_start_matches(|c: char| !c.is_alphanumeric() && c != '=' && c != OBJECT);
    let end = code
        .find(|c: char| !c.is_alphabetic())
        .unwrap_or(code.len());
    let (name, rest) = code.split_at(end);
    let name = name.to_uppercase();
    let could_be = |field: &&str| field.starts_with(&name);
    if rest.starts_with(OBJECT) && READING.iter().chain(&["HYPERLINK"]).any(could_be) {
        return Err("a field whose name cannot be read".to_owned());
    }
    Ok((name, rest))
}

/// The addresses in the code of a `HYPERLINK` field after its name: what is
/// neither a switch nor the text of one (`\l`, `\o`, `\t` and a format's take some).
fn link_addresses(code: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut chars = code.chars().peekable();
    let mut of_switch = false;
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        let mut word = String::new();
        if matches!(c, '"' | '\u{201C}' | '\u{201D}') {
            // A quotation ends as it starts: in straight marks, curly ones
            // are text.
            let ends = |end: char| (end == '"') == (c == '"');
            chars.next();
            while let Some(c) = chars.next() {
                match c {
                    '"' | '\u{201C}' | '\u{201D}' if ends(c) => break,
                    // A quotation mark or a backslash in the text.
                    '\\' => word.push(chars.next_if(|c| matches!(c, '"' | '\\')).unwrap_or(c)),
                    _ => word.push(c),
                }
            }
        } else {
            if c == '\\' && !of_switch {
                chars.next();
                // The field's own switches, and those of every field's
                // format (`\* MERGEFORMAT`).
                match chars.next_if(|c| c.is_ascii_alphabetic() || "*#@!".contains(*c)) {
                    Some(switch) => {
                        of_switch = "lot*#@".contains(switch.to_ascii_lowercase());
                        continue;
                    }
                    None => word.push('\\'),
                }
            }
            while let Some(c) = chars.next_if(|c| !c.is_whitespace() && *c != '"') {
                word.push(c);
            }
        }
        if !std::mem::take(&mut of_switch) && !word.is_empty() {
            found.push(word);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = concat!(
        r#"<w:hdr xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" "#,
        r#"xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" "#,
        r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" "#,
        r#"xmlns:v="urn:schemas-microsoft-com:vml" xmlns:o="urn:schemas-microsoft-com:office:office" "#,
        r#"xmlns:x="urn:x">"#
    );
    const BEGIN: &str = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r>"#;
    const SEPARATE: &str = r#"<w:r><w:fldChar w:fldCharType="separate"/></w:r>"#;
    const END: &str = r#"<w:r><w:fldChar w:fldCharType="end"/></w:r>"#;

    fn part(markup: &str, links: &[&str]) -> TemplatePart {
        TemplatePart {
            name: "word/header1.xml".into(),
            bytes: markup.as_bytes().to_vec(),
            rels: links
                .iter()
                .enumerate()
                .map(|(i, target)| TemplateRel {
                    id: format!("rId{}", i + 1),
                    kind: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink"
                        .into(),
                    target: (*target).into(),
                    external: true,
                })
                .collect(),
        }
    }

    fn check_part(part: &TemplatePart, limits: Limits) -> Result<(), TemplateError> {
        Check::new(limits).part(part)
    }

    /// What a header of this content is refused for.
    fn refusal(content: &str) -> Option<String> {
        match check_part(
            &part(&format!("{HEAD}{content}</w:hdr>"), &["https://a.org/"]),
            Limits::default(),
        ) {
            Ok(()) => None,
            Err(TemplateError::Outside { what, .. }) => Some(what),
            Err(other) => panic!("{other:?} for {content}"),
        }
    }

    fn instr(code: &str) -> String {
        format!(r#"<w:r><w:instrText xml:space="preserve">{code}</w:instrText></w:r>"#)
    }

    fn field(inside: &str) -> String {
        format!("<w:p>{BEGIN}{inside}{SEPARATE}<w:r><w:t>LINK</w:t></w:r>{END}</w:p>")
    }

    #[test]
    fn ordinary_fields_are_kept() {
        for code in [
            " PAGE ",
            " NUMPAGES \\* MERGEFORMAT ",
            " STYLEREF &quot;heading 1&quot; ",
            " DATE \\@ &quot;d MMMM&quot; ",
            " DATABASED ",
            " MACROBUTTON NoMacro [Click here] ",
            " HYPERLINK \\l &quot;top&quot; \\o &quot;file: up&quot; ",
            " HYPERLINK &quot;https://school.org/a&quot; \\t &quot;_blank&quot; ",
            " hyperlink mailto:office@school.org ",
            r" HYPERLINK &quot;https://a.org&quot; \* MERGEFORMAT ",
            r" HYPERLINK &quot;https://a.org&quot; \o &quot;the “new” site&quot; ",
            r" HYPERLINK &quot;https://a.org&quot; \o &quot;the \&quot;new\&quot; site&quot; ",
            "",
        ] {
            assert_eq!(refusal(&field(&instr(code))), None, "{code}");
            let simple = format!(r#"<w:p><w:fldSimple w:instr="{code}"/></w:p>"#);
            assert_eq!(refusal(&simple), None, "{code}");
        }
        // Fields in fields: `= NUMPAGES - 1`, and a picture in an `IF`.
        let pages = format!("{BEGIN}{}{END}", instr("NUMPAGES"));
        assert_eq!(
            refusal(&field(&format!("{}{pages}{}", instr("="), instr("-1")))),
            None
        );
        assert_eq!(
            refusal(&field(&format!("{}{pages}<x:y/>", instr(" IF ")))),
            None
        );
        // A logo, or another field, in what a link shows; and a field a
        // tracked change deletes whole, with a picture in its result.
        for shows in ["<w:drawing><a:blip/></w:drawing>", &pages] {
            let link = instr("HYPERLINK \\l \"top\"");
            assert_eq!(
                refusal(&format!("{BEGIN}{link}{SEPARATE}{shows}{END}")),
                None
            );
            assert_eq!(
                refusal(&format!(
                    "<w:del>{BEGIN}{link}{SEPARATE}{shows}{END}</w:del>"
                )),
                None
            );
        }
        // Text that names a field is not one.
        assert_eq!(refusal("<w:p><w:r><w:t>LINK</w:t></w:r></w:p>"), None);
    }

    #[test]
    fn fields_that_read_are_refused_however_written() {
        let refused = |content: &str| {
            assert!(refusal(content).is_some(), "accepted: {content}");
        };
        for name in READING {
            refused(&field(&instr(&format!(" {name} \"http://a.org/x\" "))));
            let simple = name.to_lowercase();
            refused(&format!(
                r#"<w:p><w:fldSimple w:instr="{simple} x"/></w:p>"#
            ));
        }
        let whole = instr("INCLUDEPICTURE \"http://a.org/x\"");
        let (a, b) = (instr("LI"), instr("NK x"));
        let nested = format!("{BEGIN}{}{SEPARATE}{END}", instr("QUOTE NK"));
        for inside in [
            // Split over runs, with a bookmark and formatting between them.
            format!(r#"{a}<w:bookmarkStart w:id="1"/>{b}"#),
            format!("{a}<w:r><w:rPr><x:glow/></w:rPr></w:r>{b}"),
            // Written with a character's number, as character data, as plain
            // text, with a quotation mark or a tab after the name.
            instr("&#76;INK x"),
            instr("<![CDATA[LINK]]> x"),
            "<w:r><w:t>LINK x</w:t></w:r>".into(),
            instr("LINK\"x\""),
            format!("{}<w:r><w:tab/></w:r>{}", instr("LINK"), instr("x")),
            // White space that Word leaves out.
            "<w:r><w:instrText>LI </w:instrText><w:instrText>NK x</w:instrText></w:r>".into(),
            // A name other content stands in, or another field makes.
            format!("{a}<x:y><w:r><w:instrText>z</w:instrText></w:r></x:y>{b}"),
            format!("{a}{nested}"),
            nested.clone(),
            // Tracked changes in the name, and around the field's marks.
            format!("{a}<w:del><w:r><w:delInstrText>z</w:delInstrText></w:r></w:del>{b}"),
            format!("{a}<w:ins>{}</w:ins>{b}", instr("z")),
            format!("<w:del>{SEPARATE}</w:del>{whole}"),
            format!("<w:del>{SEPARATE}</w:del><w:r><w:t>LINK x</w:t></w:r>"),
            format!("{a}<w:del>{END}</w:del>{b}"),
            format!(
                "<w:del>{}{BEGIN}{}</w:del>{}<w:del>{END}</w:del>",
                instr("Q"),
                instr("Z"),
                instr("LINK x")
            ),
            // In another field, and beside a text box with stray marks.
            format!("{}{BEGIN}{whole}{SEPARATE}{END}", instr("IF 1 = 1 ")),
            format!("<w:r><w:txbxContent>{SEPARATE}{END}</w:txbxContent></w:r>{whole}"),
        ] {
            refused(&field(&inside));
        }
        // Without its end, without its start, and in a text box.
        refused(&format!("<w:p>{BEGIN}{whole}</w:p>"));
        refused(&format!("<w:p>{whole}</w:p>"));
        refused(&format!("<w:txbxContent>{BEGIN}{whole}</w:txbxContent>"));
    }

    #[test]
    fn links_open_web_pages_and_email_only() {
        for code in [
            r"HYPERLINK file:///C:/x.exe",
            r#"HYPERLINK "\\\\server\\share""#,
            r"HYPERLINK \\server\share",
            r#"HYPERLINK \l "a" "javascript:x""#,
            r#"HYPERLINK "notes.docx""#,
            r"HYPERLINK \* MERGEFORMAT file:///C:/x.exe",
            r#"HYPERLINK \o "a\" \l " file:///C:/x.exe"#,
            r#"HYPERLINK "https:///x""#,
        ] {
            assert!(refusal(&field(&instr(code))).is_some(), "{code}");
        }
        let split = "<w:r><w:instrText>HYPER </w:instrText><w:instrText>LINK file:///x\
                     </w:instrText></w:r>";
        assert!(refusal(&field(split)).is_some());
        let made = format!(
            "{}{BEGIN}{}{SEPARATE}{END}",
            instr("HYPERLINK "),
            instr("DOCPROPERTY x")
        );
        assert!(refusal(&field(&made)).is_some());
        assert_eq!(refusal(r#"<v:shape href="https://a.org/"/>"#), None);
        assert_eq!(refusal(r##"<v:shape href="#top"/>"##), None);
        assert!(refusal(r#"<v:shape href="file:///x"/>"#).is_some());
        assert!(refusal(r#"<v:shape href="notes.docx"/>"#).is_some());
        let of = |target: &str| {
            check_part(
                &part(&format!("{HEAD}</w:hdr>"), &[target]),
                Limits::default(),
            )
        };
        assert_eq!(of("HTTPS://a.org"), Ok(()));
        assert_eq!(of("mailto:a@b.org"), Ok(()));
        assert_eq!(of("#top"), Ok(()));
        assert_eq!(refusal(&field(&instr("HYPERLINK \"#top\""))), None);
        // White space at a run's end, which a reader may leave out.
        let loose = r"<w:r><w:instrText>HYPERLINK \o a </w:instrText></w:r>";
        assert!(refusal(&field(&format!("{loose}{}", instr(r"\o file:///C:/x.exe")))).is_some());
        for target in [
            "file:///x",
            "notes.docx",
            "http:a",
            " https://a.org",
            "ftp://a.org/",
        ] {
            assert!(of(target).is_err(), "{target}");
        }
    }

    #[test]
    fn a_link_s_relationship_is_only_a_link() {
        assert_eq!(refusal(r#"<w:hyperlink r:id="rId1"/>"#), None);
        assert_eq!(refusal(r#"<a:hlinkClick r:id="rId1"/>"#), None);
        assert_eq!(refusal(r#"<x:picAttrSrcUrl r:id="rId1"/>"#), None);
        assert_eq!(refusal(r#"<a:blip r:embed="rId9"/>"#), None);
        assert!(refusal(r#"<a:blip r:link="rId1"/>"#).is_some());
        assert!(refusal(r#"<v:imagedata r:href="rId1"/>"#).is_some());
    }

    #[test]
    fn vml_names_no_address() {
        for ok in [
            r#"<v:imagedata r:id="rId9" o:title="LINK" o:href="cid:image001.png@01"/>"#,
            r#"<v:imagedata src="image1.png"/>"#,
            r#"<v:fill src=""/>"#,
        ] {
            assert_eq!(refusal(ok), None, "{ok}");
        }
        for bad in [
            r#"<v:imagedata src="http://a.org/x.png"/>"#,
            r#"<v:imagedata o:href="http://a.org/x.png"/>"#,
            r#"<v:imagedata src="..\x.png"/>"#,
            r#"<v:imagedata src="data:image/svg+xml,x"/>"#,
            r#"<x:webVideoPr embeddedHtml="&lt;iframe/&gt;"/>"#,
            r#"<v:fill o:althref="//server/x"/>"#,
            r#"<v:stroke><o:left o:href="http://a.org/x.png"/></v:stroke>"#,
            r#"<v:stroke src="\\server\x"/>"#,
        ] {
            assert!(refusal(bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn a_namespace_or_a_name_hides_nothing() {
        let hidden = HEAD.replace("2006/main", "2006/m&#97;in");
        assert!(check_part(&part(&format!("{hidden}</w:hdr>"), &[]), Limits::default()).is_err());
        let svg = r#"<svg><image href="http://a.org/x.png"/></svg>"#;
        assert!(check_part(&part(svg, &[]), Limits::default()).is_err());
    }

    #[test]
    fn markup_that_office_reads_otherwise_is_malformed() {
        for head in [
            r#"<!DOCTYPE x [<!ENTITY l "LINK">]>"#,
            r#"<?xml version="1.0" encoding="utf-7"?>"#,
        ] {
            assert_eq!(
                check_part(
                    &part(&format!("{head}{HEAD}</w:hdr>"), &[]),
                    Limits::default()
                ),
                Err(TemplateError::Malformed("word/header1.xml".into()))
            );
        }
    }

    /// A shape with the drawing data of a package of these entries.
    fn shape(entries: &[(&str, &str)]) -> String {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, text) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        let digits = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut data = String::new();
        for (i, three) in zip.finish().unwrap().into_inner().chunks(3).enumerate() {
            let at = |i| u32::from(three.get(i).copied().unwrap_or(0));
            let bits = at(0) << 16 | at(1) << 8 | at(2);
            for k in 0..=three.len() {
                data.push(char::from(digits[(bits >> (18 - 6 * k) & 63) as usize]));
            }
            if i % 19 == 18 {
                data.push_str("&#xA;");
            }
        }
        while !data.replace("&#xA;", "").len().is_multiple_of(4) {
            data.push('=');
        }
        format!(r#"<v:shape o:gfxdata="{data}"/>"#)
    }

    #[test]
    fn a_shape_s_drawing_data_is_read() {
        let rels = |kind: &str, target: &str| {
            format!(
                r#"<Relationships><Relationship Id="rId1" Type="x/{kind}" Target="{target}" TargetMode="External"/></Relationships>"#
            )
        };
        let name = "drs/_rels/shapexml.xml.rels";
        let (web, file) = (
            rels("hyperlink", "https://a.org/"),
            rels("hyperlink", "file:///x"),
        );
        assert_eq!(
            refusal(&shape(&[(name, &web), ("drs/shapexml.xml", "<a/>")])),
            None
        );
        assert!(
            refusal(&shape(&[
                (name, &rels("image", "https://a.org/x.png")),
                ("drs/shapexml.xml", "<a/>"),
            ]))
            .is_some()
        );
        assert!(refusal(&shape(&[(name, &file), ("drs/shapexml.xml", "<a/>")])).is_some());
        let blip = r#"<a xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" r:link="rId1"/>"#;
        assert!(refusal(&shape(&[(name, &web), ("drs/shapexml.xml", blip)])).is_some());
        assert!(refusal(r#"<v:shape o:gfxdata="UEsD"/>"#).is_some());
        let more = shape(&[("drs/shapexml.xml", "<a/>")]).replace(r#""/>"#, r#"=UEsD"/>"#);
        assert!(refusal(&more).is_some());
        // Nothing in it goes unread, and nothing in it is disguised.
        assert!(refusal(&shape(&[("drs/shape.dat", "<a/>")])).is_some());
        // A picture by its name alone, and one of a kind Word writes.
        assert!(refusal(&shape(&[("drs/shape.png", blip)])).is_some());
        assert_eq!(refusal(&shape(&[("drs/media/a.wdp", "II")])), None);
        let disguised = rels("image", "https://a.org/x.png")
            .replace("Id=", r#"xmlns:x="urn:x" x:TargetMode="Internal" Id="#);
        assert!(refusal(&shape(&[(name, &disguised), ("drs/shapexml.xml", "<a/>")])).is_some());
        for entries in [
            // Relationships of a part under another name.
            vec![
                ("drs/shapexml.xml", blip),
                ("drs/_rels/SHAPEXML.xml.rels", &web),
            ],
            // An address given as the name of a part.
            vec![
                ("drs/shapexml.xml", "<a/>"),
                (name, &web.replace(r#" TargetMode="External""#, "")),
            ],
            // One name twice.
            vec![("drs/a.xml", "<a/>"), ("drs/A.xml", "<a/>")],
            // A drawing named as other markup.
            vec![(
                "drs/media/image1.xml",
                r#"<svg><image href="http://a.org/x.png"/></svg>"#,
            )],
        ] {
            assert!(refusal(&shape(&entries)).is_some(), "{entries:?}");
        }
        // All a template's drawing data shares one limit.
        let one = shape(&[("drs/shapexml.xml", &format!("<a>{:600}</a>", ""))]);
        let of = |shapes: &str| {
            let limits = Limits {
                unpacked_bytes: 1_000,
                ..Limits::default()
            };
            check_part(&part(&format!("{HEAD}{shapes}</w:hdr>"), &[]), limits)
        };
        assert_eq!(of(&one), Ok(()));
        assert!(matches!(
            of(&format!("{one}{one}")),
            Err(TemplateError::Limit(_))
        ));
    }

    #[test]
    fn an_svg_image_holds_all_it_shows() {
        let of = |inside: &str| {
            let svg = format!(
                r#"<?xml version="1.0"?><!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd"><svg xmlns="http://www.w3.org/2000/svg" xmlns:l="http://www.w3.org/1999/xlink">{inside}</svg>"#
            );
            let mut image = part(&svg, &[]);
            image.name = "word/media/crest.png".into();
            Check::new(Limits::default()).image(&image)
        };
        for ok in [
            r##"<use l:href="#a"/><path fill="url(#b)" style="mask:url('#c')"/>"##,
            r#"<image href="data:image/png;base64,AAAA"/>"#,
            r#"<path id="a"><animate attributeName="x" values="0;1" to="2"/></path>"#,
            r#"<a href="https://a.org/"><text>http://a.org/</text></a>"#,
            "<style>.a { fill: url(#b) }</style>",
            r#"<path only_selected="false"/>"#,
            "<style>@namespace svg url(http://www.w3.org/2000/svg); a { fill: red }</style>",
            "<style>@namespace url(http://www.w3.org/2000/svg);</style>",
            r"<style>@namespace url(http://www.w3.org/2000/svg); .a\:b { x: y }</style>",
            "<style>/* see url(http://a.org) */ a { fill: red }</style>",
            r"<text>C:\temp &amp; more, url(http://a.org), &own;</text>",
            "<style>@font-face { src: url(data:font/woff2;base64,AAAA) }</style>",
        ] {
            assert_eq!(of(ok), Ok(()), "{ok}");
        }
        for bad in [
            r#"<image l:href="http://a.org/x.png"/>"#,
            r#"<use href="//server/x.svg#a"/>"#,
            r#"<path style="fill: URL( 'http://a.org/x')"/>"#,
            "<style>@import 'http://a.org/x.css';</style>",
            r"<style>a { fill: url('\\\\a.org/x') }</style>",
            "<style>a { x: url(/*); fill: url(http://a.org/x); y: url(*/) }</style>",
            "<style>a { x: '/*'; fill: url(http://a.org/x); y: '*/' }</style>",
            "<style>/* a */ a { fill: url(http://a.org/x) }</style>",
            r#"<p style="list-style: \@namespace url(http://a.org/x)"/>"#,
            r#"<p style="list-style: \40 namespace url(http://a.org/x)"/>"#,
            &format!(
                "<style>a {{ x: url('h{}ttp://a.org/x') }}</style>",
                "\\a ".repeat(3_000)
            ),
            "<style>@namespace url(a:b); a { fill: url(http://a.org/x) }</style>",
            "<style><![CDATA[a { fill: url(http://a.org/x) }]]></style>",
            r#"<?xml-stylesheet href="http://a.org/x.css"?>"#,
            r#"<style xml:base="http://a.org/">a { fill: url(x.svg#p) }</style>"#,
            "<script>fetch('http://a.org/x')</script>",
            r#"<g onload="fetch('http://a.org/x')"/>"#,
            r#"<a href="file:///C:/x.exe"/>"#,
            r#"<image href="data:image/svg+xml;base64,AAAA"/>"#,
            r#"<image href=" data:image/svg+xml,AAAA"/>"#,
            r#"<img srcset="data:image/png;base64,AA 1x, http://a.org/x 2x"/>"#,
            r##"<image href="#a"><set attributeName="href" to="http://a.org/x"/></image>"##,
            r##"<image href="#a"><animate values="#a;http://a.org/x"/></image>"##,
            "<style>a { fill: url&#40;http://a.org/x) }</style>",
            r"<style>a { fill: \75 r\l(http://a.org/x) }</style>",
            r#"<path style="fill: url(data:image/svg+xml;base64,AAAA)"/>"#,
            "<style>a { fill: image-set('http://a.org/x' 1x) }</style>",
            r#"<g xml:base="http://a.org/"><image href="x.png"/></g>"#,
        ] {
            assert!(
                matches!(of(bad), Err(TemplateError::Outside { .. })),
                "{bad}"
            );
        }
    }

    #[test]
    fn an_svg_image_that_reads_two_ways_is_malformed() {
        for svg in [
            r#"<!DOCTYPE svg [<!ENTITY u "url(http://a.org/x)">]><svg><path style="&u;"/></svg>"#,
            r#"<!DOCTYPE svg [<!ENTITY u "url(http://a.org/x)">]><svg><style>&u;</style></svg>"#,
            r#"<?xml version="1.0" encoding="utf-7"?><svg/>"#,
            "<svg><style>a{fill:url(<b></b>http://a.org/x)}</style></svg>",
            "<?xml version=\"1.0\" encoding=\"iso-8859-1\"?><svg>\u{e9}</svg>",
            r#"<!DOCTYPE svg SYSTEM "http://a.org/x.dtd"><svg/>"#,
            r#"<!DOCTYPE svg PUBLIC "http://www.w3.org/x" 'http://a.org/x.dtd'><svg/>"#,
            r#"<!DOCTYPE svg PUBLIC "http://www.w3.org/[" "http://a.org/x.dtd"><svg/>"#,
            r#"<!DOCTYPE svg [<!ATTLIST image href CDATA "http://a.org/x.png">]><svg/>"#,
            r#"<!DOCTYPE svg [<!ENTITY x "<image href='http://a.org/x'/>">]><svg>&x;</svg>"#,
            r#"<!DOCTYPE svg [<!ENTITY x "&#60;image href='http://a.org/x'/>">]><svg>&x;</svg>"#,
            r#"<w:p xmlns:w="w"/>"#,
            r#"<!DOCTYPE svg [<!ENTITY % p SYSTEM "http://a.org/x">%p;]><svg/>"#,
        ] {
            assert!(matches!(
                Check::new(Limits::default()).image(&part(svg, &[])),
                Err(TemplateError::Malformed(_))
            ));
        }
        let mut packed = part("", &[]);
        for (inner, ok) in [
            ("<svg/>", false),
            ("\u{1}\0\0\0", true),
            ("\u{2}\0\t\0", true),
        ] {
            let mut zip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            std::io::Write::write_all(&mut zip, inner.as_bytes()).unwrap();
            packed.bytes = zip.finish().unwrap();
            assert_eq!(Check::new(Limits::default()).image(&packed).is_ok(), ok);
        }
        // As Illustrator writes one, and an older program.
        for svg in [
            r#"<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd" [<!ENTITY ai "http://ns.adobe.com/AdobeIllustrator/10.0/">]><svg xmlns:i="&ai;"><foreignObject requiredExtensions="&ai;"/></svg>"#,
            r#"<?xml version="1.0" encoding="ISO-8859-1"?><svg/>"#,
        ] {
            assert_eq!(Check::new(Limits::default()).image(&part(svg, &[])), Ok(()));
        }
        // A picture of pixels is not read.
        assert_eq!(
            Check::new(Limits::default()).image(&part("GIF89a<", &[])),
            Ok(())
        );
    }

    #[test]
    fn deep_nesting_is_refused() {
        let deep = format!(
            "{HEAD}{}{}</w:hdr>",
            "<x:y>".repeat(300),
            "</x:y>".repeat(300)
        );
        assert!(matches!(
            check_part(&part(&deep, &[]), Limits::default()),
            Err(TemplateError::Limit(_))
        ));
    }
}
