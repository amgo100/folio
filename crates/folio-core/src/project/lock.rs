//! The lockfile, `folio.lock` (SPEC §2.4, §3.6).

use ecow::{EcoString, eco_format};
use folio_component::suggest;
use folio_syntax::FileId;

use super::de::{Cx, Invalid, Table};
use super::values::{ComponentName, Name, Sha256, parse_component_name, parse_name};
use super::{ProjectError, Spanned};

/// A parsed `folio.lock`: fonts locked by hash, third-party components and
/// packages with their versions and hashes, and the components that
/// unqualified names were bound to (SPEC §2.4, §3.6).
///
/// Folio writes the lockfile; a build fails when a locked font, component or
/// package is not available.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Lockfile {
    /// `[[font]]`: fonts locked by hash.
    pub fonts: Vec<LockedFont>,
    /// `[[component]]`: the components declared in the manifest.
    pub components: Vec<LockedPackage>,
    /// `[[package]]`: packages imported by content and stylesheets.
    pub packages: Vec<LockedPackage>,
    /// `[bindings]`: the component each unqualified name resolves to.
    pub bindings: Bindings,
}

/// A font face locked by the hash of its file.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct LockedFont {
    /// The family name, as stylesheets write it.
    pub family: Spanned<EcoString>,
    /// The PostScript name, which identifies the face within its family.
    pub postscript_name: Spanned<EcoString>,
    /// The hash of the font file.
    pub hash: Spanned<Sha256>,
}

/// A component or package locked at an exact version.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct LockedPackage {
    /// The name, as the manifest or an import writes it.
    pub name: Spanned<ComponentName>,
    /// The exact version that was resolved.
    pub version: Spanned<semver::Version>,
    /// The hash of its contents.
    pub hash: Spanned<Sha256>,
}

/// The recorded bindings of unqualified names to component namespaces
/// (SPEC §3.6): `question` written without a namespace means the element
/// `question` of the component recorded here, even if a later version of
/// another component adds an element of that name.
#[derive(Debug, Clone, Default, Eq, PartialEq, Hash)]
pub struct Bindings {
    /// `[bindings.elements]`: element names.
    pub elements: Vec<Binding>,
    /// `[bindings.properties]`: stylesheet property names.
    pub properties: Vec<Binding>,
}

/// One recorded binding of an unqualified name.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Binding {
    /// The unqualified name.
    pub name: Spanned<Name>,
    /// The component whose namespace it resolves in.
    pub component: Spanned<ComponentName>,
}

impl Bindings {
    /// The component an unqualified element name is bound to.
    pub fn element(&self, name: &str) -> Option<&ComponentName> {
        find(&self.elements, name)
    }

    /// The component an unqualified property name is bound to.
    pub fn property(&self, name: &str) -> Option<&ComponentName> {
        find(&self.properties, name)
    }
}

fn find<'a>(bindings: &'a [Binding], name: &str) -> Option<&'a ComponentName> {
    bindings
        .iter()
        .find(|b| b.name.v.as_str() == name)
        .map(|b| &b.component.v)
}

impl Lockfile {
    /// The lockfile format this compiler reads and writes.
    pub const FORMAT: i64 = 1;

    /// Parse the text of a `folio.lock`. `file` is the id that the spans of
    /// the model and of errors point into.
    ///
    /// Returns every error found, in source order.
    pub fn parse(text: &str, file: FileId) -> Result<Self, Vec<ProjectError>> {
        let mut cx = Cx::new(file);
        let doc = cx.parse(text);
        let root = Table::root(&doc);
        root.check_keys(
            &mut cx,
            &["version", "font", "component", "package", "bindings"],
        );

        let format = match root.get("version") {
            Some(v) => v.integer(&mut cx).map(|n| (n, v.span.clone())),
            None => {
                cx.error(0..0, "missing key `version` in the lockfile")
                    .hint(eco_format!(
                        "this compiler writes `version = {}`",
                        Self::FORMAT
                    ));
                None
            }
        };
        if let Some((n, range)) = &format
            && *n != Self::FORMAT
        {
            let error = cx.error(range.clone(), eco_format!("unknown lockfile format {n}"));
            if *n > Self::FORMAT {
                error.hint("the lockfile was written by a newer Folio compiler");
            }
            error.hint(eco_format!("this compiler reads format {}", Self::FORMAT));
        }

        let fonts = root
            .get("font")
            .map(|v| {
                let tables = v.tables(&mut cx, "font");
                read_fonts(&mut cx, &tables)
            })
            .unwrap_or_default();
        let components = root
            .get("component")
            .map(|v| {
                let tables = v.tables(&mut cx, "component");
                read_packages(&mut cx, &tables, "component")
            })
            .unwrap_or_default();
        let packages = root
            .get("package")
            .map(|v| {
                let tables = v.tables(&mut cx, "package");
                read_packages(&mut cx, &tables, "package")
            })
            .unwrap_or_default();
        let bindings = root
            .get("bindings")
            .and_then(|v| v.table(&mut cx, "`[bindings]`".into()))
            .map(|table| read_bindings(&mut cx, &table, &components))
            .unwrap_or_default();

        let lockfile = format.map(|_| Self {
            fonts,
            components,
            packages,
            bindings,
        });
        cx.finish(lockfile)
    }

    /// The locked version of a component.
    pub fn component(&self, name: &str) -> Option<&LockedPackage> {
        self.components.iter().find(|c| c.name.v.as_str() == name)
    }

    /// The locked version of a package.
    pub fn package(&self, name: &str) -> Option<&LockedPackage> {
        self.packages.iter().find(|p| p.name.v.as_str() == name)
    }

    /// The lock of a font face, by its PostScript name.
    pub fn font(&self, postscript_name: &str) -> Option<&LockedFont> {
        self.fonts
            .iter()
            .find(|f| f.postscript_name.v.as_str() == postscript_name)
    }

    /// Locks a font face by the SHA-256 hash of its file: replaces the lock
    /// of a face of that PostScript name, or adds one.
    pub fn set_font(&mut self, family: &str, postscript_name: &str, hash: [u8; 32]) {
        let font = LockedFont::new(family.into(), postscript_name.into(), Sha256(hash));
        match self
            .fonts
            .iter_mut()
            .find(|f| f.postscript_name.v.as_str() == postscript_name)
        {
            Some(old) => *old = font,
            None => self.fonts.push(font),
        }
    }

    /// Locks a declared component, such as a package declared by path
    /// (SPEC §3.6, §4.1), at its version and the SHA-256 hash of its
    /// contents: replaces the lock of a component of that name, or adds
    /// one.
    pub fn set_component(&mut self, name: ComponentName, version: semver::Version, hash: [u8; 32]) {
        let locked = LockedPackage::new(name, version, Sha256(hash));
        match self
            .components
            .iter_mut()
            .find(|c| c.name.v == locked.name.v)
        {
            Some(old) => *old = locked,
            None => self.components.push(locked),
        }
    }

    /// Removes the lock of a component, and the bindings that name it,
    /// which a lockfile may not keep without the lock. Returns whether
    /// there was a lock.
    pub fn remove_component(&mut self, name: &str) -> bool {
        let before = self.components.len();
        self.components.retain(|c| c.name.v.as_str() != name);
        self.bindings
            .elements
            .retain(|b| b.component.v.as_str() != name);
        self.bindings
            .properties
            .retain(|b| b.component.v.as_str() != name);
        self.components.len() != before
    }

    /// Binds an unqualified element name (`property` false) or property
    /// name (`property` true) to a component (SPEC §3.6): replaces its
    /// binding, or adds one.
    pub fn set_binding(&mut self, property: bool, name: Name, component: ComponentName) {
        let detached = folio_syntax::DiagSpan::detached();
        let list = match property {
            false => &mut self.bindings.elements,
            true => &mut self.bindings.properties,
        };
        let binding = Binding {
            name: Spanned::new(name, detached),
            component: Spanned::new(component, detached),
        };
        match list.iter_mut().find(|b| b.name.v == binding.name.v) {
            Some(old) => *old = binding,
            None => list.push(binding),
        }
    }

    /// Removes the binding of an unqualified element or property name.
    /// Returns whether there was one.
    pub fn remove_binding(&mut self, property: bool, name: &str) -> bool {
        let list = match property {
            false => &mut self.bindings.elements,
            true => &mut self.bindings.properties,
        };
        let before = list.len();
        list.retain(|b| b.name.v.as_str() != name);
        list.len() != before
    }

    /// The text of the lockfile, as Folio writes it (SPEC §4.1): the format,
    /// then the fonts sorted by family and PostScript name, the components
    /// and the packages sorted by name, and the bindings sorted by name.
    /// Writing it from the model keeps every entry and its values, but not
    /// comments or the order a file was written in; [`Lockfile::parse`]
    /// reads it back to an equal model, spans apart.
    pub fn to_text(&self) -> String {
        use std::fmt::Write;

        let mut out = format!("version = {}\n", Self::FORMAT);
        let mut fonts: Vec<&LockedFont> = self.fonts.iter().collect();
        fonts.sort_by(|a, b| {
            (a.family.v.as_str(), a.postscript_name.v.as_str())
                .cmp(&(b.family.v.as_str(), b.postscript_name.v.as_str()))
        });
        for font in fonts {
            let _ = write!(
                out,
                "\n[[font]]\nfamily = {}\npostscript-name = {}\nhash = \"{}\"\n",
                quote(&font.family.v),
                quote(&font.postscript_name.v),
                font.hash.v
            );
        }
        for (key, list) in [("component", &self.components), ("package", &self.packages)] {
            let mut list: Vec<&LockedPackage> = list.iter().collect();
            list.sort_by(|a, b| a.name.v.as_str().cmp(b.name.v.as_str()));
            for item in list {
                let _ = write!(
                    out,
                    "\n[[{key}]]\nname = {}\nversion = \"{}\"\nhash = \"{}\"\n",
                    quote(item.name.v.as_str()),
                    item.version.v,
                    item.hash.v
                );
            }
        }
        for (key, list) in [
            ("elements", &self.bindings.elements),
            ("properties", &self.bindings.properties),
        ] {
            if list.is_empty() {
                continue;
            }
            let mut list: Vec<&Binding> = list.iter().collect();
            list.sort_by(|a, b| a.name.v.as_str().cmp(b.name.v.as_str()));
            let _ = write!(out, "\n[bindings.{key}]\n");
            for binding in list {
                let _ = writeln!(
                    out,
                    "{} = {}",
                    quote(binding.name.v.as_str()),
                    quote(binding.component.v.as_str())
                );
            }
        }
        out
    }
}

impl LockedFont {
    /// The lock of a font face that no file says where it is written:
    /// one about to be written.
    pub fn new(family: EcoString, postscript_name: EcoString, hash: Sha256) -> Self {
        let detached = folio_syntax::DiagSpan::detached();
        Self {
            family: Spanned::new(family, detached),
            postscript_name: Spanned::new(postscript_name, detached),
            hash: Spanned::new(hash, detached),
        }
    }
}

impl LockedPackage {
    /// The lock of a component or package that no file says where it is
    /// written: one about to be written.
    pub fn new(name: ComponentName, version: semver::Version, hash: Sha256) -> Self {
        let detached = folio_syntax::DiagSpan::detached();
        Self {
            name: Spanned::new(name, detached),
            version: Spanned::new(version, detached),
            hash: Spanned::new(hash, detached),
        }
    }
}

/// A TOML basic string of a text: in quotes, with quotes, backslashes and
/// control characters escaped.
fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => {
                let _ =
                    std::fmt::Write::write_fmt(&mut out, format_args!("\\u{:04X}", u32::from(c)));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn read_fonts(cx: &mut Cx, tables: &[Table<'_>]) -> Vec<LockedFont> {
    let mut fonts: Vec<LockedFont> = Vec::new();
    for table in tables {
        table.check_keys(cx, &["family", "postscript-name", "hash"]);
        let family = table
            .require(cx, "family")
            .and_then(|v| v.parse(cx, non_empty));
        let postscript_name = table
            .require(cx, "postscript-name")
            .and_then(|v| v.parse(cx, non_empty));
        let hash = table
            .require(cx, "hash")
            .and_then(|v| v.parse(cx, Sha256::parse));
        let (Some(family), Some(postscript_name), Some(hash)) = (family, postscript_name, hash)
        else {
            continue;
        };
        if fonts
            .iter()
            .any(|f| f.postscript_name.v == postscript_name.v)
        {
            let range = table
                .get("postscript-name")
                .map(|v| v.span.clone())
                .unwrap_or_default();
            cx.error(
                range,
                eco_format!("the font `{}` is locked twice", postscript_name.v),
            );
            continue;
        }
        fonts.push(LockedFont {
            family,
            postscript_name,
            hash,
        });
    }
    fonts
}

fn read_packages(cx: &mut Cx, tables: &[Table<'_>], kind: &str) -> Vec<LockedPackage> {
    let mut out: Vec<LockedPackage> = Vec::new();
    for table in tables {
        table.check_keys(cx, &["name", "version", "hash"]);
        let name = table
            .require(cx, "name")
            .and_then(|v| v.parse(cx, parse_component_name));
        let version = table.require(cx, "version").and_then(|v| {
            v.parse(cx, |s| {
                semver::Version::parse(s).map_err(|_| {
                    Invalid::new(eco_format!("`{s}` is not an exact version")).with_hint(
                        "the lockfile records the version that was resolved, such as `0.3.2`",
                    )
                })
            })
        });
        let hash = table
            .require(cx, "hash")
            .and_then(|v| v.parse(cx, Sha256::parse));
        let (Some(name), Some(version), Some(hash)) = (name, version, hash) else {
            continue;
        };
        if out.iter().any(|p| p.name.v == name.v) {
            let range = table
                .get("name")
                .map(|v| v.span.clone())
                .unwrap_or_default();
            cx.error(
                range,
                eco_format!("the {kind} `{}` is locked twice", name.v),
            );
            continue;
        }
        out.push(LockedPackage {
            name,
            version,
            hash,
        });
    }
    out
}

fn read_bindings(cx: &mut Cx, table: &Table<'_>, components: &[LockedPackage]) -> Bindings {
    table.check_keys(cx, &["elements", "properties"]);
    let mut known: Vec<&str> = super::FIRST_PARTY_COMPONENTS.to_vec();
    known.extend(components.iter().map(|c| c.name.v.as_str()));
    let mut read = |key: &str| {
        let Some(table) = table
            .get(key)
            .and_then(|v| v.table(cx, eco_format!("`[bindings.{key}]`")))
        else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (key, value) in table.entries() {
            let name = match parse_name(key.name) {
                Ok(name) => cx.spanned(name, key.span.clone()),
                Err(invalid) => {
                    cx.invalid(key.span.clone(), invalid);
                    continue;
                }
            };
            let Some(component) = value.parse(cx, parse_component_name) else {
                continue;
            };
            let text = component.v.as_str();
            if !known.contains(&text) && super::values::REMOVED_COMPONENTS.contains(&text) {
                continue;
            }
            if !known.contains(&text) {
                let error = cx.error(
                    value.span.clone(),
                    eco_format!(
                        "`{name}` is bound to `{text}`, which is not locked",
                        name = name.v
                    ),
                );
                match suggest(text, &known) {
                    Some(close) => error.hint(eco_format!("did you mean `{close}`?")),
                    None => {
                        error.hint("bind names to first-party components or to a `[[component]]`")
                    }
                };
                continue;
            }
            out.push(Binding { name, component });
        }
        out
    };
    let elements = read("elements");
    let properties = read("properties");
    Bindings {
        elements,
        properties,
    }
}

fn non_empty(text: &str) -> Result<EcoString, Invalid> {
    if text.trim().is_empty() {
        Err(Invalid::new("the name is empty"))
    } else {
        Ok(text.into())
    }
}
