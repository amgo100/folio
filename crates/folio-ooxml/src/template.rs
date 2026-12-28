//! Reading a PowerPoint template (`.potx`, or a `.pptx` used as one) for
//! `pptx-template` (SPEC §11.3).
//!
//! The file is untrusted. It is read within fixed limits: its size, the
//! number of its entries, what they unpack to and how far each is
//! compressed, and how deeply its XML nests. Only the parts a template
//! lends are read: the presentation's slide size, its first slide master,
//! that master's layouts, in the master's order, its theme, and the media
//! they name. Each part keeps its bytes and its relationships, so that a
//! writer can copy it. Links to web pages and email addresses are kept;
//! a part that reaches outside the document in any other way is refused
//! (SPEC §14.3, D-1825-1).

use std::collections::BTreeMap;
use std::fmt;
use std::io::{Cursor, Read};

use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};

use crate::deck::{Anchor, Frame};
use crate::outside::Check;

/// The limits a template is read within.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// The size of the file.
    pub file_bytes: u64,
    /// The number of zip entries.
    pub entries: usize,
    /// What all the parts read unpack to, together.
    pub unpacked_bytes: u64,
    /// How many times larger than its packed size an entry may unpack.
    pub ratio: u64,
    /// How deeply an XML part's elements may nest.
    pub depth: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            file_bytes: 64 << 20,
            entries: 2000,
            unpacked_bytes: 256 << 20,
            ratio: 100,
            depth: 256,
        }
    }
}

/// Why a template cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TemplateError {
    /// The file is not a zip file.
    NotZip,
    /// The file breaks a limit: which one.
    Limit(String),
    /// A part the template needs is missing: its name.
    Missing(String),
    /// A part could not be read or is not well-formed XML: its name.
    Malformed(String),
    /// The package holds no presentation, or one without a slide master.
    NotPresentation,
    /// A part that would be copied reaches outside the document, as a
    /// linked picture does, other than by a link to a web page or an email
    /// address (SPEC §14.3, D-1825-1).
    Outside {
        /// The part's name.
        part: String,
        /// What reaches outside it.
        what: String,
    },
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotZip => f.write_str("the template is not a PowerPoint file (no zip archive)"),
            Self::Limit(what) => write!(f, "the template is too large: {what}"),
            Self::Missing(name) => write!(f, "the template has no part `{name}`"),
            Self::Malformed(name) => write!(f, "the template's part `{name}` cannot be read"),
            Self::NotPresentation => {
                f.write_str("the template holds no presentation with a slide master")
            }
            Self::Outside { part, what } => write!(
                f,
                "the template's part `{part}` reaches outside the document: {what}"
            ),
        }
    }
}

impl std::error::Error for TemplateError {}

/// A relationship of a template's part to another part of it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TemplateRel {
    /// Its id, as the part's markup names it.
    pub id: String,
    /// Its type.
    pub kind: String,
    /// The part it points to, a path in the package without a leading `/`;
    /// for an external relationship, the address.
    pub target: String,
    /// Whether it points outside the package (a hyperlink), which a copy
    /// keeps as it is.
    pub external: bool,
}

/// A part of a template, as the file holds it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TemplatePart {
    /// Its path in the package, without a leading `/`.
    pub name: String,
    /// Its bytes.
    pub bytes: Vec<u8>,
    /// Its relationships to other parts of the package.
    pub rels: Vec<TemplateRel>,
}

/// A placeholder of a template's master or layout.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TemplatePlaceholder {
    /// Its type (`title`, `body`, `pic`, …), `obj` when it has none.
    pub kind: String,
    /// Its index, 0 when it has none.
    pub idx: u32,
    /// The name of its shape, as PowerPoint's selection pane shows it.
    pub name: String,
    /// Its frame, when the part gives one; otherwise it takes its master's.
    pub frame: Option<Frame>,
    /// Where its text stands in it, when the part says; otherwise as its
    /// master's.
    pub anchor: Option<Anchor>,
}

/// A layout of a template.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TemplateLayout {
    /// Its name (`p:cSld/@name`).
    pub name: String,
    /// Its placeholders, in the order the part has them.
    pub placeholders: Vec<TemplatePlaceholder>,
    /// The part.
    pub part: TemplatePart,
}

/// What a template lends a presentation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Template {
    /// The slide size in EMU, width and height.
    pub size: (i64, i64),
    /// The master's id in the presentation (`p:sldMasterId/@id`), which
    /// its layouts' ids are told apart from.
    pub master_id: u32,
    /// The slide master.
    pub master: TemplatePart,
    /// The master's placeholders.
    pub master_placeholders: Vec<TemplatePlaceholder>,
    /// The master's layouts, in the master's order.
    pub layouts: Vec<TemplateLayout>,
    /// The parts the master and layouts name other than one another:
    /// the theme and media, with their own relationships, by name.
    pub others: BTreeMap<String, TemplatePart>,
    /// The relationships that point outside the package, such as
    /// hyperlinks, which a copy keeps.
    pub external: usize,
    /// Whether the package holds macros (a `vbaProject` part), which are
    /// never copied.
    pub macros: bool,
    /// The parts the master, layouts or theme name that Folio does not
    /// copy, such as embedded objects and controls: their names. A writer
    /// cannot use a template with any, whose markup would name a part the
    /// copy lacks.
    pub unsupported: Vec<String>,
}

/// Whether a relationship's part is one a template lends: a theme or an
/// image (or the master and layouts themselves, read on their own).
fn lent(kind: &str) -> bool {
    let kind = kind.rsplit('/').next().unwrap_or(kind);
    matches!(kind, "theme" | "image" | "slideLayout" | "slideMaster")
}

impl Template {
    /// A layout's picture placeholders that slides fill, in order: those
    /// with a frame, by index.
    pub fn pictures<'a>(&self, layout: &'a TemplateLayout) -> Vec<&'a TemplatePlaceholder> {
        let mut out: Vec<_> = layout
            .placeholders
            .iter()
            .filter(|p| p.kind == "pic" && self.frame(p).is_some())
            .collect();
        out.sort_by_key(|p| p.idx);
        out
    }

    /// The placeholders of a layout that areas named `names` fill, each with
    /// its frame (SPEC §11.3, D-1640-3): its text placeholders, without the
    /// one a slide's body fills where `body` says the slide has one, by
    /// name, whatever the case and with or without the number PowerPoint
    /// ends a shape's name with; then, for the areas left, the text
    /// placeholders left, in the order of their indices.
    pub fn areas<'a>(
        &self,
        layout: &'a TemplateLayout,
        names: &[&str],
        body: bool,
    ) -> Vec<Option<(&'a TemplatePlaceholder, Frame)>> {
        let mut texts: Vec<(&TemplatePlaceholder, Frame)> = layout
            .placeholders
            .iter()
            .filter(|p| matches!(p.kind.as_str(), "body" | "obj" | "subTitle"))
            .filter_map(|p| Some((p, self.frame(p)?)))
            .collect();
        texts.sort_by_key(|(p, _)| p.idx);
        if body && let Some(body) = texts.iter().position(|(p, _)| p.kind != "subTitle") {
            texts.remove(body);
        }
        let plain = |name: &str| {
            let name = name.trim().to_lowercase();
            match name.rsplit_once(' ') {
                Some((name, n)) if n.bytes().all(|b| b.is_ascii_digit()) => name.to_owned(),
                _ => name,
            }
        };
        let mut found: Vec<Option<(&TemplatePlaceholder, Frame)>> = names
            .iter()
            .map(|name| {
                let at = texts
                    .iter()
                    .position(|(p, _)| p.name.trim().to_lowercase() == name.to_lowercase())
                    .or_else(|| {
                        texts
                            .iter()
                            .position(|(p, _)| plain(&p.name) == plain(name))
                    })?;
                Some(texts.remove(at))
            })
            .collect();
        for place in found.iter_mut().filter(|f| f.is_none()) {
            if texts.is_empty() {
                break;
            }
            *place = Some(texts.remove(0));
        }
        found
    }

    /// A layout placeholder's frame: its own, or that of the master's
    /// placeholder it inherits from.
    pub fn frame(&self, ph: &TemplatePlaceholder) -> Option<Frame> {
        ph.frame.or_else(|| self.inherited(ph)?.frame)
    }

    /// Where the text of a layout's placeholder stands in it: as the
    /// placeholder says, or the master's it inherits from. `idx` is its
    /// index, or `None` for the one a slide's body fills.
    pub fn anchor(&self, layout: &TemplateLayout, idx: Option<u32>) -> Option<Anchor> {
        let texts = layout.placeholders.iter().filter(|p| {
            matches!(p.kind.as_str(), "body" | "obj" | "subTitle") && self.frame(p).is_some()
        });
        let ph = match idx {
            Some(idx) => texts.into_iter().find(|p| p.idx == idx),
            None => texts.filter(|p| p.kind != "subTitle").min_by_key(|p| p.idx),
        }?;
        ph.anchor.or_else(|| self.inherited(ph)?.anchor)
    }

    /// The master's placeholder that a layout's inherits from.
    fn inherited(&self, ph: &TemplatePlaceholder) -> Option<&TemplatePlaceholder> {
        // As PowerPoint inherits: a centred title from the master's title,
        // a subtitle and an untyped placeholder from its body, others from
        // the master's placeholder of their type.
        let kind = match ph.kind.as_str() {
            "ctrTitle" => "title",
            "obj" | "subTitle" => "body",
            kind => kind,
        };
        self.master_placeholders.iter().find(|m| m.kind == kind)
    }
}

/// A size in bytes as a limit's message gives it: in MB where it is whole
/// MB.
pub(crate) fn size_text(n: u64) -> String {
    match n % (1 << 20) {
        0 => format!("{} MB", n >> 20),
        _ => format!("{n} bytes"),
    }
}

/// A zip archive being read within limits.
pub(crate) struct Archive {
    pub(crate) zip: zip::ZipArchive<Cursor<Vec<u8>>>,
    limits: Limits,
    pub(crate) unpacked: u64,
    /// The relationships left out because they point outside the package.
    pub(crate) external: usize,
}

impl Archive {
    /// The bytes of an entry, or `None` when there is none of that name.
    pub(crate) fn read(&mut self, name: &str) -> Result<Option<Vec<u8>>, TemplateError> {
        let limits = self.limits;
        let mut file = match self.zip.by_name(name) {
            Ok(file) => file,
            Err(zip::result::ZipError::FileNotFound) => return Ok(None),
            Err(_) => return Err(TemplateError::Malformed(name.to_owned())),
        };
        let packed = file.compressed_size().max(1);
        let ratio_cap = packed.saturating_mul(limits.ratio);
        let left = limits.unpacked_bytes - self.unpacked;
        // Read one byte past what is allowed, to tell a part that reaches
        // the limit from one that passes it.
        let cap = ratio_cap.min(left).saturating_add(1);
        let mut bytes = Vec::new();
        (&mut file)
            .take(cap)
            .read_to_end(&mut bytes)
            .map_err(|_| TemplateError::Malformed(name.to_owned()))?;
        let read = bytes.len() as u64;
        if read > left {
            return Err(TemplateError::Limit(format!(
                "its parts unpack to more than {}",
                size_text(self.limits.unpacked_bytes)
            )));
        }
        if read > ratio_cap {
            return Err(TemplateError::Limit(format!(
                "a part unpacks to more than {} times its packed size",
                self.limits.ratio
            )));
        }
        self.unpacked += read;
        Ok(Some(bytes))
    }

    /// A part with its relationships.
    pub(crate) fn part(&mut self, name: &str) -> Result<TemplatePart, TemplateError> {
        let bytes = self
            .read(name)?
            .ok_or_else(|| TemplateError::Missing(name.to_owned()))?;
        let (dir, file) = name.rsplit_once('/').unwrap_or(("", name));
        let rels_name = match dir {
            "" => format!("_rels/{file}.rels"),
            dir => format!("{dir}/_rels/{file}.rels"),
        };
        let rels = match self.read(&rels_name)? {
            Some(rels) => parse_rels(&rels, dir, &rels_name, self.limits, &mut self.external)?,
            None => Vec::new(),
        };
        Ok(TemplatePart {
            name: name.to_owned(),
            bytes,
            rels,
        })
    }
}

impl Archive {
    /// Opens a template's file within the limits on its size and its
    /// number of entries; the others hold as its parts are read.
    pub(crate) fn open(file: &[u8], limits: Limits) -> Result<Self, TemplateError> {
        if file.len() as u64 > limits.file_bytes {
            return Err(TemplateError::Limit(format!(
                "the file is larger than {}",
                size_text(limits.file_bytes)
            )));
        }
        let zip =
            zip::ZipArchive::new(Cursor::new(file.to_vec())).map_err(|_| TemplateError::NotZip)?;
        if zip.len() > limits.entries {
            return Err(TemplateError::Limit(format!(
                "it has more than {} entries",
                limits.entries
            )));
        }
        Ok(Self {
            zip,
            limits,
            unpacked: 0,
            external: 0,
        })
    }

    /// Whether the package holds macros (a `vbaProject` part).
    pub(crate) fn has_macros(&self) -> bool {
        (0..self.zip.len()).any(|i| {
            self.zip.name_for_index(i).is_some_and(|name| {
                name.is_ok_and(|n| n.to_ascii_lowercase().ends_with("vbaproject.bin"))
            })
        })
    }
}

/// Reads a template.
pub fn read_template(file: &[u8], limits: Limits) -> Result<Template, TemplateError> {
    let mut archive = Archive::open(file, limits)?;
    let root = archive.read("_rels/.rels")?;
    let root = match root {
        Some(root) => parse_rels(&root, "", "_rels/.rels", limits, &mut 0)?,
        None => return Err(TemplateError::NotPresentation),
    };
    let main = root
        .iter()
        .find(|r| r.kind.ends_with("/officeDocument"))
        .ok_or(TemplateError::NotPresentation)?
        .target
        .clone();
    let presentation = archive.part(&main)?;
    let (size, master_rid, master_id) = presentation_facts(&presentation, limits)?;
    let master_name = presentation
        .rels
        .iter()
        .find(|r| r.id == master_rid)
        .ok_or(TemplateError::NotPresentation)?
        .target
        .clone();
    let master = archive.part(&master_name)?;
    let (_, master_placeholders, layout_ids) = part_facts(&master, limits)?;
    let mut layouts = Vec::new();
    let mut others = BTreeMap::new();
    for rid in layout_ids {
        let Some(rel) = master.rels.iter().find(|r| r.id == rid) else {
            continue;
        };
        let part = archive.part(&rel.target)?;
        let (name, placeholders, _) = part_facts(&part, limits)?;
        layouts.push(TemplateLayout {
            name,
            placeholders,
            part,
        });
    }
    // A master with no layout gives slides nothing to be on.
    if layouts.is_empty() {
        return Err(TemplateError::NotPresentation);
    }
    // The theme and images of the master and layouts, and what they name;
    // any other part they name is not copied, and recorded.
    let mut unsupported = Vec::new();
    let mut queue: Vec<TemplateRel> = master
        .rels
        .iter()
        .chain(layouts.iter().flat_map(|l| &l.part.rels))
        .filter(|r| {
            !r.external && !r.kind.ends_with("/slideLayout") && !r.kind.ends_with("/slideMaster")
        })
        .cloned()
        .collect();
    let check = Check::new(limits);
    check.part(&master)?;
    for layout in &layouts {
        check.part(&layout.part)?;
    }
    let mut owned: Vec<TemplatePart> = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    while let Some(rel) = queue.pop() {
        if !seen.insert(rel.target.clone()) {
            continue;
        }
        if !lent(&rel.kind) {
            unsupported.push(rel.target);
            continue;
        }
        let part = archive.part(&rel.target)?;
        match rel.kind.ends_with("/theme") || part.name.to_ascii_lowercase().ends_with(".xml") {
            true => check.part(&part)?,
            false => check.image(&part)?,
        }
        queue.extend(part.rels.iter().filter(|r| !r.external).cloned());
        owned.push(part);
    }
    for part in owned {
        others.insert(part.name.clone(), part);
    }
    unsupported.sort();
    let macros = archive.has_macros();
    Ok(Template {
        size,
        master_id,
        master,
        master_placeholders,
        layouts,
        others,
        external: archive.external,
        macros,
        unsupported,
    })
}

/// Resolves a relationship's target against its source's folder.
pub(crate) fn resolve(dir: &str, target: &str) -> Option<String> {
    let mut segments: Vec<&str> = match target.strip_prefix('/') {
        Some(_) => Vec::new(),
        None => dir.split('/').filter(|s| !s.is_empty()).collect(),
    };
    for segment in target.trim_start_matches('/').split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop()?;
            }
            s => segments.push(s),
        }
    }
    (!segments.is_empty()).then(|| segments.join("/"))
}

/// Walks an XML part within the depth limit, calling `f` on each start
/// (or empty) element with the path of local names above it.
pub(crate) fn walk(
    bytes: &[u8],
    name: &str,
    limits: Limits,
    mut f: impl FnMut(&[String], &BytesStart<'_>, bool),
) -> Result<(), TemplateError> {
    let malformed = || TemplateError::Malformed(name.to_owned());
    let text = std::str::from_utf8(bytes).map_err(|_| malformed())?;
    let mut reader = quick_xml::Reader::from_str(text);
    reader.config_mut().check_end_names = true;
    let mut path: Vec<String> = Vec::new();
    loop {
        match reader.read_event().map_err(|_| malformed())? {
            Event::Start(start) => {
                f(&path, &start, false);
                path.push(local(&start).to_owned());
                if path.len() > limits.depth {
                    return Err(TemplateError::Limit(format!(
                        "its XML nests more than {} deep",
                        limits.depth
                    )));
                }
            }
            Event::Empty(start) => f(&path, &start, true),
            Event::End(_) => {
                path.pop().ok_or_else(malformed)?;
            }
            Event::Eof if path.is_empty() => return Ok(()),
            Event::Eof => return Err(malformed()),
            _ => {}
        }
    }
}

pub(crate) fn local<'a>(start: &'a BytesStart<'_>) -> &'a str {
    let name = start.name().0;
    name.rsplit(':').next().unwrap_or(name)
}

/// An attribute's value by its local name.
pub(crate) fn attr(start: &BytesStart<'_>, key: &str) -> Option<String> {
    start.attributes().flatten().find_map(|a| {
        let name = a.key.as_ref();
        (name.rsplit(':').next() == Some(key))
            .then(|| {
                a.normalized_value(XmlVersion::Implicit1_0)
                    .ok()
                    .map(|v| v.into_owned())
            })
            .flatten()
    })
}

/// The relationship an element names: its prefixed `id` (`r:id`), not
/// the plain numeric `id` beside it.
pub(crate) fn relationship_id(start: &BytesStart<'_>) -> Option<String> {
    start.attributes().flatten().find_map(|a| {
        let key = a.key.as_ref();
        (key.contains(':') && key.ends_with(":id"))
            .then(|| {
                a.normalized_value(XmlVersion::Implicit1_0)
                    .ok()
                    .map(|v| v.into_owned())
            })
            .flatten()
    })
}

pub(crate) fn parse_rels(
    bytes: &[u8],
    dir: &str,
    name: &str,
    limits: Limits,
    external: &mut usize,
) -> Result<Vec<TemplateRel>, TemplateError> {
    let mut rels = Vec::new();
    walk(bytes, name, limits, |_, start, _| {
        if local(start) != "Relationship" {
            return;
        }
        let (Some(id), Some(kind), Some(target)) = (
            attr(start, "Id"),
            attr(start, "Type"),
            attr(start, "Target"),
        ) else {
            return;
        };
        if attr(start, "TargetMode").as_deref() == Some("External") {
            *external += 1;
            rels.push(TemplateRel {
                id,
                kind,
                target,
                external: true,
            });
        } else if let Some(target) = resolve(dir, &target) {
            rels.push(TemplateRel {
                id,
                kind,
                target,
                external: false,
            });
        }
    })?;
    Ok(rels)
}

/// The slide size and the first master's relationship id.
fn presentation_facts(
    part: &TemplatePart,
    limits: Limits,
) -> Result<((i64, i64), String, u32), TemplateError> {
    let mut size = None;
    let mut rid = None;
    let mut id = None;
    walk(&part.bytes, &part.name, limits, |_, start, _| {
        match local(start) {
            "sldSz" => {
                let n = |k| attr(start, k).and_then(|v| v.parse::<i64>().ok());
                if let (Some(cx), Some(cy)) = (n("cx"), n("cy")) {
                    size = Some((cx, cy));
                }
            }
            "sldMasterId" if rid.is_none() => {
                rid = relationship_id(start);
                id = start.attributes().flatten().find_map(|a| {
                    (a.key.as_ref() == "id")
                        .then(|| {
                            a.normalized_value(XmlVersion::Implicit1_0)
                                .ok()?
                                .parse()
                                .ok()
                        })
                        .flatten()
                });
            }
            _ => {}
        }
    })?;
    // PowerPoint's slides are 1 to 56 inches a side, which an untrusted
    // file may not keep to.
    let side = |n: i64| n.clamp(914_400, 51_206_400);
    let size = size.map_or((12_192_000, 6_858_000), |(cx, cy)| (side(cx), side(cy)));
    // A master's id is 2^31 or more; the first, where it gives none.
    let id = id.filter(|id| *id >= 1 << 31).unwrap_or(1 << 31);
    Ok((size, rid.ok_or(TemplateError::NotPresentation)?, id))
}

/// A master's or layout's name, placeholders, and (for a master) the
/// relationship ids of its layouts in order.
fn part_facts(
    part: &TemplatePart,
    limits: Limits,
) -> Result<(String, Vec<TemplatePlaceholder>, Vec<String>), TemplateError> {
    let mut name = String::new();
    let mut placeholders = Vec::new();
    let mut layouts = Vec::new();
    // The placeholder of the shape being read, and its frame.
    let mut current: Option<TemplatePlaceholder> = None;
    let mut shape = String::new();
    let mut offset = None;
    walk(&part.bytes, &part.name, limits, |path, start, empty| {
        let in_shape = path.iter().any(|p| p == "sp");
        match local(start) {
            "cSld" => name = attr(start, "name").unwrap_or_default(),
            "sldLayoutId" => layouts.extend(relationship_id(start)),
            "sp" if !empty => {
                if let Some(done) = current.take() {
                    placeholders.push(done);
                }
                offset = None;
                shape.clear();
            }
            "cNvPr" if in_shape => shape = attr(start, "name").unwrap_or_default(),
            "ph" if in_shape => {
                current = Some(TemplatePlaceholder {
                    kind: attr(start, "type").unwrap_or_else(|| "obj".to_owned()),
                    idx: attr(start, "idx").and_then(|v| v.parse().ok()).unwrap_or(0),
                    name: shape.clone(),
                    frame: None,
                    anchor: None,
                });
            }
            "bodyPr" if in_shape => {
                if let Some(ph) = current.as_mut() {
                    ph.anchor = attr(start, "anchor").and_then(|v| Anchor::read(&v));
                }
            }
            "off" if in_shape && path.last().is_some_and(|p| p == "xfrm") => {
                let n = |k| attr(start, k).and_then(|v| v.parse::<i64>().ok());
                offset = n("x").zip(n("y"));
            }
            "ext" if in_shape && path.last().is_some_and(|p| p == "xfrm") => {
                let n = |k| attr(start, k).and_then(|v| v.parse::<i64>().ok());
                if let (Some(ph), Some((x, y)), Some((cx, cy))) =
                    (current.as_mut(), offset, n("cx").zip(n("cy")))
                {
                    ph.frame = Some(Frame {
                        x,
                        y,
                        width: cx,
                        height: cy,
                    });
                }
            }
            _ => {}
        }
    })?;
    placeholders.extend(current);
    Ok((name, placeholders, layouts))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_resolve_against_their_folder() {
        assert_eq!(
            resolve("ppt/slideMasters", "../theme/theme1.xml").as_deref(),
            Some("ppt/theme/theme1.xml")
        );
        assert_eq!(
            resolve("ppt", "/ppt/media/a.png").as_deref(),
            Some("ppt/media/a.png")
        );
        assert_eq!(resolve("", "../../x"), None);
    }

    fn deck() -> Vec<u8> {
        use crate::deck::{Deck, DeckSlide, Layout, LayoutPlaceholder, PlaceholderKind};
        let frame = |y| Frame {
            x: 457_200,
            y,
            width: 8_229_600,
            height: 1_000_000,
        };
        let deck = Deck {
            layouts: vec![
                Layout {
                    name: "Title and Content".into(),
                    placeholders: vec![
                        LayoutPlaceholder {
                            shape: None,
                            align: None,
                            anchor: None,
                            kind: PlaceholderKind::Title,
                            frame: frame(300_000),
                        },
                        LayoutPlaceholder {
                            shape: None,
                            align: None,
                            anchor: None,
                            kind: PlaceholderKind::Body,
                            frame: frame(1_500_000),
                        },
                    ],
                },
                Layout {
                    name: "Blank".into(),
                    placeholders: Vec::new(),
                },
            ],
            slides: vec![DeckSlide::new(0)],
            ..Deck::default()
        };
        deck.write(&crate::ZipOptions::default()).unwrap().bytes
    }

    #[test]
    fn a_written_deck_reads_as_a_template() {
        let template = read_template(&deck(), Limits::default()).unwrap();
        assert_eq!(template.size, (12_192_000, 6_858_000));
        let names: Vec<&str> = template.layouts.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["Title and Content", "Blank"]);
        let first = &template.layouts[0];
        let kinds: Vec<&str> = first.placeholders.iter().map(|p| p.kind.as_str()).collect();
        // The body is untyped (`obj`), as Folio writes it.
        assert_eq!(kinds, ["title", "obj"]);
        let body = &first.placeholders[1];
        assert_eq!(body.idx, 1);
        assert_eq!(template.frame(body).map(|f| f.y), Some(1_500_000));
        let title = first
            .placeholders
            .iter()
            .find(|p| p.kind == "title")
            .unwrap();
        assert_eq!(template.frame(title).map(|f| f.y), Some(300_000));
        assert!(
            template
                .master_placeholders
                .iter()
                .any(|p| p.kind == "title"),
            "{:?}",
            template.master_placeholders
        );
        assert!(
            template.others.keys().any(|k| k.starts_with("ppt/theme/")),
            "{:?}",
            template.others.keys()
        );
        assert_eq!(template.external, 0);
    }

    #[test]
    fn limits_hold() {
        let file = deck();
        let tight = |limits: Limits| read_template(&file, limits);
        assert!(matches!(
            tight(Limits {
                file_bytes: 10,
                ..Limits::default()
            }),
            Err(TemplateError::Limit(_))
        ));
        assert!(matches!(
            tight(Limits {
                entries: 3,
                ..Limits::default()
            }),
            Err(TemplateError::Limit(_))
        ));
        assert!(matches!(
            tight(Limits {
                unpacked_bytes: 1000,
                ..Limits::default()
            }),
            Err(TemplateError::Limit(_))
        ));
        assert!(matches!(
            tight(Limits {
                depth: 2,
                ..Limits::default()
            }),
            Err(TemplateError::Limit(_))
        ));
    }

    #[test]
    fn what_is_not_zip_is_refused() {
        assert_eq!(
            read_template(b"not a zip", Limits::default()),
            Err(TemplateError::NotZip)
        );
    }
}
