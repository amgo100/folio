//! The package manifest (`folio-package.toml`, SPEC §3.4, decision
//! D-1148-1): what a package component is, the properties it adds, the
//! words it generates, its lints and its aggregates, read into a typed model with errors on
//! keys and values, as [`super::Manifest`] reads `folio.toml`.
//!
//! ```toml
//! [package]
//! name = "@school/house"
//! version = "1.2.0"
//! folio-component = "1"
//! edition = "2027"
//! entry = "lib.fol"            # default
//! style = "house.fsty"         # optional
//! formatting = "local"         # default; or "strict"
//!
//! [properties.accent-bar]
//! type = "color"
//! initial = "#1f5fa8"
//! inherited = false            # default
//! affects = "paint"            # or "layout", the default
//!
//! [words.worked-example]
//! en = "Worked example"
//! pl = "Przykład"
//!
//! [lints.callout-title]
//! element = "callout"
//! reads = ["title"]            # optional; every field when left out
//! function = "check-callout"
//!
//! [aggregates.callout-count]
//! reads = ["tone"]             # optional; every field when left out
//! function = "count-callouts"
//! ```

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{Abs, Color, Effect, Em, PropertyType, Ratio, SUPPORTED_INTERFACES, Scalar};
use folio_syntax::FileId;

use super::de::{Cx, Invalid, Table, list};
use super::values::{Edition, Lang, parse_component_name, parse_name};
use super::{ComponentName, FormattingMode, Name, ProjectError, ProjectPath, Spanned};

/// The file name of a package's manifest, in the package's directory.
pub const PACKAGE_MANIFEST: &str = "folio-package.toml";

/// The content file a package's elements are declared in when its manifest
/// names none.
pub const DEFAULT_ENTRY: &str = "lib.fol";

/// A package's manifest (SPEC §3.4, D-1148-1).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PackageManifest {
    /// `package.name`: the name the project declares the package by, such
    /// as `@school/house`.
    pub name: Spanned<ComponentName>,
    /// `package.version`: the package's own version.
    pub version: Spanned<semver::Version>,
    /// `package.folio-component`: the interface version the package
    /// targets (SPEC §3.5).
    pub interface: Spanned<u32>,
    /// `package.edition`: the language edition of its sources.
    pub edition: Spanned<Edition>,
    /// `package.entry`: the content file whose element declarations, and
    /// those of the files it imports, the package declares; relative to the
    /// package's directory.
    pub entry: Spanned<ProjectPath>,
    /// `package.style`: the package's default stylesheet, with its render
    /// templates; relative to the package's directory.
    pub style: Option<Spanned<ProjectPath>>,
    /// `package.formatting`: whether the package relies on local overrides
    /// (SPEC §5.5).
    pub formatting: Spanned<FormattingMode>,
    /// `[properties.<name>]`, in the order written.
    pub properties: Vec<PackageProperty>,
    /// `[words.<key>]`, in the order written.
    pub words: Vec<PackageWords>,
    /// `[lints.<name>]`, in the order written.
    pub lints: Vec<PackageLint>,
    /// `[aggregates.<name>]`, in the order written.
    pub aggregates: Vec<PackageAggregate>,
}

/// A stylesheet property a package adds: `[properties.<name>]`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PackageProperty {
    /// Its name in the package's namespace.
    pub name: Spanned<Name>,
    /// `type`: the type of its values.
    pub ty: Spanned<PropertyType>,
    /// `initial`: its value where no rule sets it and it inherits none.
    pub initial: Spanned<folio_component::Value>,
    /// `inherited`.
    pub inherited: bool,
    /// `affects`: whether a change can move anything or only repaints.
    pub effect: Effect,
}

/// The words of one key a package generates: `[words.<key>]`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PackageWords {
    /// The key: a reference key of its elements, or another word.
    pub key: Spanned<Name>,
    /// The word in each language, by language tag.
    pub words: Vec<(Spanned<Lang>, EcoString)>,
}

/// A lint of a package: `[lints.<name>]`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PackageLint {
    /// Its name: the code is the package's namespace, a dot, and the name.
    pub name: Spanned<Name>,
    /// `element`: the package's element whose instances it checks.
    pub element: Spanned<Name>,
    /// `reads`: the fields it reads; every field when `None`.
    pub reads: Option<Vec<Spanned<Name>>>,
    /// `function`: the function of the package's entry file that it calls
    /// for each instance.
    pub function: Spanned<Name>,
}

/// An aggregate of a package: `[aggregates.<name>]` (SPEC §3.4, #1562).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PackageAggregate {
    /// Its name, which content calls in the package's namespace:
    /// `#house.callout-count()`.
    pub name: Spanned<Name>,
    /// `reads`: the fields of the package's elements it reads; every field
    /// when `None`.
    pub reads: Option<Vec<Spanned<Name>>>,
    /// `function`: the function of the package's entry file that it calls
    /// with the package's instances.
    pub function: Spanned<Name>,
}

impl PackageManifest {
    /// Parses a package manifest, whose spans point into the file `file`.
    /// Returns every error found.
    pub fn parse(text: &str, file: FileId) -> Result<Self, Vec<ProjectError>> {
        let mut cx = Cx::new(file);
        let doc = cx.parse(text);
        let root = Table::root(&doc);
        root.check_keys(
            &mut cx,
            &["package", "properties", "words", "lints", "aggregates"],
        );
        let package = match root.get("package") {
            Some(v) => v.table(&mut cx, "`[package]`".into()),
            None => {
                cx.error(0..0, "missing table `[package]`")
                    .hint("a package manifest starts with `[package]`, its name and its version");
                None
            }
        };
        let package = package.and_then(|table| read_package(&mut cx, &table));
        let properties = root
            .get("properties")
            .and_then(|v| v.table(&mut cx, "`[properties]`".into()))
            .map(|table| read_properties(&mut cx, &table))
            .unwrap_or_default();
        let words = root
            .get("words")
            .and_then(|v| v.table(&mut cx, "`[words]`".into()))
            .map(|table| read_words(&mut cx, &table))
            .unwrap_or_default();
        let lints = root
            .get("lints")
            .and_then(|v| v.table(&mut cx, "`[lints]`".into()))
            .map(|table| read_lints(&mut cx, &table))
            .unwrap_or_default();
        let aggregates = root
            .get("aggregates")
            .and_then(|v| v.table(&mut cx, "`[aggregates]`".into()))
            .map(|table| read_aggregates(&mut cx, &table))
            .unwrap_or_default();
        let manifest = package.map(|mut manifest| {
            manifest.properties = properties;
            manifest.words = words;
            manifest.lints = lints;
            manifest.aggregates = aggregates;
            manifest
        });
        cx.finish(manifest)
    }
}

fn read_package(cx: &mut Cx, table: &Table<'_>) -> Option<PackageManifest> {
    table.check_keys(
        cx,
        &[
            "name",
            "version",
            "folio-component",
            "edition",
            "entry",
            "style",
            "formatting",
        ],
    );
    let name = table
        .require(cx, "name")
        .and_then(|v| v.parse(cx, parse_component_name));
    let version = table.require(cx, "version").and_then(|v| {
        v.parse(cx, |s| {
            semver::Version::parse(s).map_err(|_| {
                Invalid::new(eco_format!("`{s}` is not a version"))
                    .with_hint("write an exact version, such as `1.2.0`")
            })
        })
    });
    let interface = table
        .require(cx, "folio-component")
        .and_then(|v| v.parse(cx, parse_interface));
    let edition = table
        .require(cx, "edition")
        .and_then(|v| v.parse(cx, Edition::parse));
    let entry = match table.get("entry") {
        Some(v) => v.parse(cx, |s| package_file(s, "fol", "a content file")),
        None => Some(Spanned::detached(
            ProjectPath::new(DEFAULT_ENTRY).expect("a valid path"),
        )),
    };
    let style = table
        .get("style")
        .map(|v| v.parse(cx, |s| package_file(s, "fsty", "a stylesheet")));
    let formatting = match table.get("formatting") {
        Some(v) => v.parse(cx, |s| match s {
            "local" => Ok(FormattingMode::Local),
            "strict" => Ok(FormattingMode::Strict),
            _ => Err(Invalid::new(eco_format!("unknown formatting mode `{s}`"))
                .with_hint("the modes are `local` and `strict`")),
        }),
        None => Some(Spanned::detached(FormattingMode::Local)),
    };
    Some(PackageManifest {
        name: name?,
        version: version?,
        interface: interface?,
        edition: edition?,
        entry: entry?,
        style: match style {
            Some(style) => Some(style?),
            None => None,
        },
        formatting: formatting?,
        properties: Vec::new(),
        words: Vec::new(),
        lints: Vec::new(),
        aggregates: Vec::new(),
    })
}

/// `folio-component`: an interface version this compiler can host, written
/// as a string (`"1"`), as `folio-component = "1"` reads in SPEC §3.5.
fn parse_interface(text: &str) -> Result<u32, Invalid> {
    let supported: Vec<String> = SUPPORTED_INTERFACES.iter().map(u32::to_string).collect();
    let names: Vec<&str> = supported.iter().map(String::as_str).collect();
    match text.parse::<u32>() {
        Ok(v) if SUPPORTED_INTERFACES.contains(&v) => Ok(v),
        Ok(_) => Err(Invalid::new(eco_format!(
            "this compiler cannot host interface version `{text}`"
        ))
        .with_hint(eco_format!(
            "this compiler hosts the interface versions {}",
            list(&names)
        ))),
        Err(_) => Err(
            Invalid::new(eco_format!("`{text}` is not an interface version"))
                .with_hint(eco_format!("write a version such as `\"{}\"`", names[0])),
        ),
    }
}

/// A path relative to the package's directory, to a file with the given
/// extension, that stays inside the package.
fn package_file(text: &str, ext: &str, what: &str) -> Result<ProjectPath, Invalid> {
    let path = ProjectPath::parse(text).map_err(|invalid| {
        if invalid.message.ends_with("leaves the project") {
            Invalid::new(eco_format!("`{text}` leaves the package"))
                .with_hint("a package reads files only inside its own directory")
        } else {
            invalid
        }
    })?;
    if path.extension() != Some(ext) {
        return Err(Invalid::new(eco_format!("`{text}` is not {what}"))
            .with_hint(eco_format!("{what} has the extension `.{ext}`")));
    }
    Ok(path)
}

/// The name of an entry of `[properties]`, `[words]`, `[lints]` or
/// `[aggregates]`.
fn entry_name(cx: &mut Cx, key: &super::de::Key<'_>) -> Option<Spanned<Name>> {
    match parse_name(key.name) {
        Ok(name) => Some(cx.spanned(name, key.span.clone())),
        Err(invalid) => {
            cx.invalid(key.span.clone(), invalid);
            None
        }
    }
}

fn read_properties(cx: &mut Cx, table: &Table<'_>) -> Vec<PackageProperty> {
    let mut out: Vec<PackageProperty> = Vec::new();
    for (key, value) in table.entries() {
        let Some(name) = entry_name(cx, key) else {
            continue;
        };
        let Some(entry) = value.table(cx, eco_format!("property `{}`", name.v)) else {
            continue;
        };
        entry.check_keys(cx, &["type", "initial", "inherited", "affects"]);
        let ty = entry
            .require(cx, "type")
            .and_then(|v| v.parse(cx, parse_property_type));
        let initial = match (&ty, entry.require(cx, "initial")) {
            (Some(ty), Some(v)) => v.parse(cx, |s| parse_initial(s, &ty.v)),
            _ => None,
        };
        let inherited = entry.get("inherited").map_or(Some(false), |v| v.bool(cx));
        let effect = match entry.get("affects") {
            Some(v) => v
                .parse(cx, |s| match s {
                    "layout" => Ok(Effect::Layout),
                    "paint" => Ok(Effect::Paint),
                    _ => Err(Invalid::new(eco_format!("unknown effect `{s}`")).with_hint(
                        "`affects` is `layout` (a change can move things) or `paint` (it only \
                         repaints)",
                    )),
                })
                .map(|s| s.v),
            None => Some(Effect::Layout),
        };
        let (Some(ty), Some(initial), Some(inherited), Some(effect)) =
            (ty, initial, inherited, effect)
        else {
            continue;
        };
        out.push(PackageProperty {
            name,
            ty,
            initial,
            inherited,
            effect,
        });
    }
    out
}

/// A property's type, as alternatives separated by `|`: the names of value
/// types (`bool`, `int`, `number`, `length`, `ratio`, `color`, `duration`,
/// `fraction`, `str`, `none`, `auto`) and keywords, every other name:
/// `"auto | length"`, `"left | right | centre"`.
fn parse_property_type(text: &str) -> Result<PropertyType, Invalid> {
    let mut types: Vec<PropertyType> = Vec::new();
    let mut keywords: EcoVec<Name> = EcoVec::new();
    for alternative in text.split('|').map(str::trim) {
        let ty = match alternative {
            "none" => PropertyType::None,
            "auto" => PropertyType::Auto,
            "bool" => PropertyType::Bool,
            "int" => PropertyType::Int,
            "number" => PropertyType::Number,
            "length" => PropertyType::Length,
            "ratio" => PropertyType::Ratio,
            "color" => PropertyType::Color,
            "duration" => PropertyType::Duration,
            "fraction" => PropertyType::Fraction,
            "str" => PropertyType::Str,
            word => {
                let Some(keyword) = Name::new(word) else {
                    return Err(Invalid::new(eco_format!(
                        "`{alternative}` is not a type or a keyword"
                    ))
                    .with_hint(
                        "write types and keywords separated by `|`, such as \
                                 `auto | length` or `left | right`",
                    ));
                };
                if keywords.contains(&keyword) {
                    return Err(Invalid::new(eco_format!(
                        "the keyword `{word}` is given twice"
                    )));
                }
                keywords.push(keyword);
                continue;
            }
        };
        if types.contains(&ty) {
            return Err(Invalid::new(eco_format!(
                "the type `{alternative}` is given twice"
            )));
        }
        types.push(ty);
    }
    if !keywords.is_empty() {
        types.push(PropertyType::Keyword(keywords));
    }
    Ok(match types.len() {
        1 => types.pop().expect("one type"),
        _ => PropertyType::AnyOf(types.into_iter().collect()),
    })
}

/// A property's initial value, as a stylesheet writes a value of its type:
/// `none`, `auto`, `true`, `3`, `1.5`, `2pt`, `50%`, `#1f5fa8`, `300ms`,
/// `1fr`, a keyword, or for a `str` property the text itself.
fn parse_initial(text: &str, ty: &PropertyType) -> Result<folio_component::Value, Invalid> {
    let types: &[PropertyType] = match ty {
        PropertyType::AnyOf(types) => types,
        other => std::slice::from_ref(other),
    };
    // A string property takes the text as it is; its other types first.
    let (strings, others): (Vec<&PropertyType>, Vec<&PropertyType>) =
        types.iter().partition(|t| **t == PropertyType::Str);
    for ty in others.into_iter().chain(strings) {
        if let Some(value) = initial_of(text.trim(), ty) {
            return Ok(value);
        }
    }
    Err(Invalid::new(eco_format!(
        "`{text}` is not a value of the property's type"
    ))
    .with_hint(
        "write the value as a stylesheet would, such as `2pt`, `#1f5fa8`, `50%` or a keyword \
             the type lists",
    ))
}

fn initial_of(text: &str, ty: &PropertyType) -> Option<folio_component::Value> {
    use folio_component::Value as V;
    let number = |s: &str| -> Option<f64> {
        let v: f64 = s.parse().ok()?;
        (v.is_finite() && v.abs() <= 1_000_000.0).then_some(v)
    };
    match ty {
        PropertyType::None => (text == "none").then_some(V::None),
        PropertyType::Auto => (text == "auto").then_some(V::Auto),
        PropertyType::Bool => match text {
            "true" => Some(V::Bool(true)),
            "false" => Some(V::Bool(false)),
            _ => None,
        },
        PropertyType::Int => text.parse().ok().map(V::Int),
        PropertyType::Number => match text.parse::<i64>() {
            Ok(i) => Some(V::Int(i)),
            Err(_) => number(text).map(|v| V::Number(Scalar::new(v))),
        },
        PropertyType::Length => {
            let (value, unit) = ["pt", "mm", "cm", "in", "em"]
                .iter()
                .find_map(|unit| Some((number(text.strip_suffix(unit)?)?, *unit)))?;
            Some(match unit {
                "pt" => V::Length(Abs::pt(value)),
                "mm" => V::Length(Abs::mm(value)),
                "cm" => V::Length(Abs::cm(value)),
                "in" => V::Length(Abs::inches(value)),
                _ => V::Em(Em::new(value)),
            })
        }
        PropertyType::Ratio => text
            .strip_suffix('%')
            .and_then(number)
            .map(|v| V::Ratio(Ratio::new(v / 100.0))),
        PropertyType::Color => hex_color(text).map(V::Color),
        PropertyType::Duration => match text.strip_suffix("ms") {
            Some(ms) => number(ms).map(|v| V::Duration(Scalar::new(v / 1000.0))),
            None => text
                .strip_suffix('s')
                .and_then(number)
                .map(|v| V::Duration(Scalar::new(v))),
        },
        PropertyType::Fraction => text
            .strip_suffix("fr")
            .and_then(number)
            .map(|v| V::Fraction(Scalar::new(v))),
        PropertyType::Str => Some(V::Str(text.into())),
        PropertyType::Keyword(words) => words
            .iter()
            .find(|w| w.as_str() == text)
            .map(|w| V::Keyword(w.clone())),
        _ => None,
    }
}

/// A colour written `#rgb`, `#rrggbb` or `#rrggbbaa`.
fn hex_color(text: &str) -> Option<Color> {
    let hex = text.strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    match hex.len() {
        3 => {
            let digit = |i: usize| u8::from_str_radix(&hex[i..=i], 16).ok().map(|d| d * 17);
            Some(Color::rgb(digit(0)?, digit(1)?, digit(2)?))
        }
        6 => Some(Color::rgb(byte(0)?, byte(2)?, byte(4)?)),
        8 => Some(Color::rgba(byte(0)?, byte(2)?, byte(4)?, byte(6)?)),
        _ => None,
    }
}

fn read_words(cx: &mut Cx, table: &Table<'_>) -> Vec<PackageWords> {
    let mut out = Vec::new();
    for (key, value) in table.entries() {
        let Some(name) = entry_name(cx, key) else {
            continue;
        };
        let Some(entry) = value.table(cx, eco_format!("words of `{}`", name.v)) else {
            continue;
        };
        let mut words: Vec<(Spanned<Lang>, EcoString)> = Vec::new();
        for (tag, text) in entry.entries() {
            let lang = match Lang::parse(tag.name) {
                Ok(lang) => cx.spanned(lang, tag.span.clone()),
                Err(invalid) => {
                    cx.invalid(tag.span.clone(), invalid);
                    continue;
                }
            };
            let Some(text) = text.str(cx) else {
                continue;
            };
            if words
                .iter()
                .any(|(l, _)| l.v.as_str().eq_ignore_ascii_case(lang.v.as_str()))
            {
                cx.error(
                    tag.span.clone(),
                    eco_format!(
                        "the word for `{}` in `{}` is given twice",
                        name.v,
                        lang.v.as_str()
                    ),
                );
                continue;
            }
            words.push((lang, text.into()));
        }
        if !words.iter().any(|(l, _)| l.v.language() == "en") {
            cx.error(
                key.span.clone(),
                eco_format!("the words of `{}` have no English word", name.v),
            )
            .hint("give the word in English at least: `en = \"…\"`");
            continue;
        }
        out.push(PackageWords { key: name, words });
    }
    out
}

fn read_lints(cx: &mut Cx, table: &Table<'_>) -> Vec<PackageLint> {
    let mut out = Vec::new();
    for (key, value) in table.entries() {
        let Some(name) = entry_name(cx, key) else {
            continue;
        };
        let Some(entry) = value.table(cx, eco_format!("lint `{}`", name.v)) else {
            continue;
        };
        entry.check_keys(cx, &["element", "reads", "function"]);
        let element = entry
            .require(cx, "element")
            .and_then(|v| v.parse(cx, parse_name));
        let reads = entry.get("reads").map(|v| v.parse_list(cx, parse_name));
        let function = entry
            .require(cx, "function")
            .and_then(|v| v.parse(cx, parse_name));
        let (Some(element), Some(function)) = (element, function) else {
            continue;
        };
        out.push(PackageLint {
            name,
            element,
            reads,
            function,
        });
    }
    out
}

fn read_aggregates(cx: &mut Cx, table: &Table<'_>) -> Vec<PackageAggregate> {
    let mut out = Vec::new();
    for (key, value) in table.entries() {
        let Some(name) = entry_name(cx, key) else {
            continue;
        };
        let Some(entry) = value.table(cx, eco_format!("aggregate `{}`", name.v)) else {
            continue;
        };
        entry.check_keys(cx, &["reads", "function"]);
        let reads = entry.get("reads").map(|v| v.parse_list(cx, parse_name));
        let function = entry
            .require(cx, "function")
            .and_then(|v| v.parse(cx, parse_name));
        let Some(function) = function else {
            continue;
        };
        out.push(PackageAggregate {
            name,
            reads,
            function,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<PackageManifest, Vec<ProjectError>> {
        PackageManifest::parse(text, FileId::DETACHED)
    }

    const MINIMAL: &str = r#"
[package]
name = "@school/house"
version = "1.2.0"
folio-component = "1"
edition = "2027"
"#;

    #[test]
    fn minimal() {
        let manifest = parse(MINIMAL).unwrap();
        assert_eq!(manifest.name.v.as_str(), "@school/house");
        assert_eq!(manifest.entry.v.as_str(), "lib.fol");
        assert_eq!(manifest.style, None);
        assert_eq!(manifest.formatting.v, FormattingMode::Local);
    }

    #[test]
    fn declarations() {
        let text = format!(
            "{MINIMAL}style = \"house.fsty\"\n\n\
             [properties.accent-bar]\ntype = \"color\"\ninitial = \"#1f5fa8\"\naffects = \"paint\"\n\n\
             [properties.bar-side]\ntype = \"left | right | none\"\ninitial = \"left\"\ninherited = true\n\n\
             [words.worked-example]\nen = \"Worked example\"\npl = \"Przykład\"\n\n\
             [lints.callout-title]\nelement = \"callout\"\nreads = [\"title\"]\nfunction = \"check-callout\"\n\n\
             [aggregates.callout-count]\nfunction = \"count\"\n"
        );
        let manifest = parse(&text).unwrap();
        assert_eq!(manifest.style.unwrap().v.as_str(), "house.fsty");
        let [accent, side] = &manifest.properties[..] else {
            panic!("two properties");
        };
        assert_eq!(accent.ty.v, PropertyType::Color);
        assert_eq!(
            accent.initial.v,
            folio_component::Value::Color(Color::rgb(0x1f, 0x5f, 0xa8))
        );
        assert_eq!(accent.effect, Effect::Paint);
        assert!(side.inherited);
        assert!(matches!(side.ty.v, PropertyType::AnyOf(_)));
        assert_eq!(manifest.words[0].words.len(), 2);
        assert_eq!(manifest.lints[0].function.v.as_str(), "check-callout");
        let [count] = &manifest.aggregates[..] else {
            panic!("one aggregate");
        };
        assert_eq!(count.name.v.as_str(), "callout-count");
        assert_eq!(count.reads, None);
        assert_eq!(count.function.v.as_str(), "count");
        // An aggregate names its function.
        let errors = parse(&format!("{MINIMAL}\n[aggregates.x]\nreads = []\n")).unwrap_err();
        assert!(
            errors.iter().any(|e| e.message.contains("function")),
            "{errors:?}"
        );
    }

    #[test]
    fn errors() {
        let messages = |text: &str| -> Vec<EcoString> {
            parse(text)
                .unwrap_err()
                .into_iter()
                .map(|e| e.message)
                .collect()
        };
        assert_eq!(messages("")[0], "missing table `[package]`");
        let text = format!("{MINIMAL}colour = 1\n");
        assert_eq!(messages(&text)[0], "unknown key `colour` in `[package]`");
        let text = MINIMAL.replace("\"1\"", "\"7\"");
        assert_eq!(
            messages(&text)[0],
            "this compiler cannot host interface version `7`"
        );
        let text = format!("{MINIMAL}entry = \"../main.fol\"\n");
        assert_eq!(messages(&text)[0], "`../main.fol` leaves the package");
        let text = format!("{MINIMAL}\n[properties.gap]\ntype = \"length\"\ninitial = \"wide\"\n");
        assert_eq!(
            messages(&text)[0],
            "`wide` is not a value of the property's type"
        );
        let text = format!("{MINIMAL}\n[words.note]\npl = \"Uwaga\"\n");
        assert_eq!(
            messages(&text)[0],
            "the words of `note` have no English word"
        );
    }

    #[test]
    fn initial_values() {
        use folio_component::Value as V;
        let initial = |ty: &str, text: &str| parse_initial(text, &parse_property_type(ty).unwrap());
        assert_eq!(initial("length", "2pt").unwrap(), V::Length(Abs::pt(2.0)));
        assert_eq!(initial("length", "1.5em").unwrap(), V::Em(Em::new(1.5)));
        assert_eq!(initial("auto | length", "auto").unwrap(), V::Auto);
        assert_eq!(initial("ratio", "50%").unwrap(), V::Ratio(Ratio::new(0.5)));
        assert_eq!(initial("str", "none").unwrap(), V::Str("none".into()));
        assert_eq!(initial("none | str", "none").unwrap(), V::None);
        assert_eq!(
            initial("color", "#fff").unwrap(),
            V::Color(Color::rgb(255, 255, 255))
        );
        assert!(initial("int", "1.5").is_err());
    }
}
