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
//! uses = ["exam"]              # optional; components it builds on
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
//!
//! [affordances.callout.fields.level]   # see `package_editor`
//! widget = "spinner"
//!
//! [insert.callout]
//! label = "insert-callout"
//! call = "#callout(level: 1)[Text.]"
//!
//! [computed.callout.words]    # see `package_computed`
//! type = "int"
//! function = "count-words"
//!
//! [dynamic.score]              # see `package_dynamic`
//! states = ["counting"]
//! init = "init"
//! on = "on"
//! draw = "draw"
//!
//! [backdrops.margin-marks]          # see `package_backdrops`
//! function = "margin-marks"
//!
//! [furniture.turn-over]        # see `package_furniture`
//! function = "turn-over"
//!
//! [outputs.marking]            # see `package_outputs`
//! function = "marking-file"
//! extension = "marking.json"
//!
//! [mappings.callout]           # see `package_mappings`
//! targets = ["pptx"]
//! function = "callout-slide"
//!
//! [templates.house-notes]      # see `package_templates`
//! what = "notes in the school's style"
//! dir = "templates/house-notes"
//! ```

use ecow::{EcoString, EcoVec, eco_format};
use folio_component::{
    Abs, Color, Effect, Em, PropertyType, QualifiedName, Ratio, SUPPORTED_INTERFACES, Scalar,
};
use folio_syntax::FileId;

use super::de::{Cx, Invalid, Table, list};
use super::values::{Edition, Lang, parse_component_name, parse_name, parse_qualified_name};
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
    /// `package.style`: the files of the package's default stylesheet, with
    /// its render templates, one name or a list in source order; relative
    /// to the package's directory.
    pub style: Vec<Spanned<ProjectPath>>,
    /// `package.optional-styles`: the stylesheets a project or a variant
    /// may list in `styles`, by the package's name and the file
    /// (`@school/theme/access.fsty`; D-2046-1); relative to the package's
    /// directory.
    pub optional_styles: Vec<Spanned<ProjectPath>>,
    /// `package.formatting`: whether the package relies on local overrides
    /// (SPEC §5.5).
    pub formatting: Spanned<FormattingMode>,
    /// `package.uses`: the components it builds on, whose elements its
    /// lints and counters may name, qualified (`exam.part`; D-1338-1). The
    /// project declares them too.
    pub uses: Vec<Spanned<ComponentName>>,
    /// `[properties.<name>]`, in the order written.
    pub properties: Vec<PackageProperty>,
    /// `[words.<key>]`, in the order written.
    pub words: Vec<PackageWords>,
    /// `[lints.<name>]`, in the order written.
    pub lints: Vec<PackageLint>,
    /// `[aggregates.<name>]`, in the order written.
    pub aggregates: Vec<PackageAggregate>,
    /// `[units.<symbol>]`: the units it adds to the unit registry (SPEC
    /// §8.1, D-1560-1).
    pub units: Vec<folio_component::UnitDecl>,
    /// `[prefixes.<symbol>]`: the prefixes it adds.
    pub prefixes: Vec<folio_component::PrefixDecl>,
    /// `[constants.<name>]`: the named constants it adds, their values and
    /// units checked as they are read.
    pub constants: Vec<folio_component::ConstantDecl>,
    /// `[affordances.<element>]`: how an editor shows and edits its
    /// elements (SPEC §3.2, #1562).
    pub affordances: Vec<Spanned<folio_component::AffordanceDecl>>,
    /// `[insert.<name>]`: its entries in an editor's insert menu.
    pub insert: Vec<super::PackageInsert>,
    /// `[templates.<name>]`: the projects it offers to start from (SPEC
    /// §12.1, #1562).
    pub templates: Vec<super::PackageTemplate>,
    /// `[computed.<element>.<field>]`: the fields it computes for its
    /// elements' instances (SPEC §3.2, #1562).
    pub computed: Vec<super::PackageComputed>,
    /// `[dynamic.<element>]`: its elements that change in a live
    /// presentation (SPEC §10.5, D-1641-1).
    pub dynamic: Vec<super::PackageDynamic>,
    /// `[backdrops.<name>]`: the functions page masters call in `backdrop`
    /// (D-1637-3).
    pub backdrops: Vec<super::PackageBackdrop>,
    /// `[furniture.<name>]`: the functions headers and footers call in
    /// `content` (SPEC §3.2, §7.8, #1562).
    pub furniture: Vec<super::PackageFurniture>,
    /// `[outputs.<name>]`: the files it writes beside a build's PDF where
    /// a variant asks for them (D-1645-1).
    pub outputs: Vec<super::PackageOutput>,
    /// `[mappings.<element>]`: the Office targets it maps its elements to
    /// itself and what they fall back to elsewhere.
    pub mappings: Vec<super::PackageMapping>,
    /// `[studio]`: what it adds to an editor's window (SPEC §3.2, §12.4,
    /// D-1563-1), each word a key of `[words]`, checked as a native
    /// component's are when the package is registered.
    pub studio: folio_component::StudioContributions,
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
    /// `element`: the elements whose instances it checks, one name or a
    /// list of them (D-1588-2): the package's own, unqualified, or those of
    /// a component it uses, qualified (`exam.part`; D-1338-1).
    pub elements: Vec<Spanned<QualifiedName>>,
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
            &[
                "package",
                "properties",
                "words",
                "lints",
                "units",
                "prefixes",
                "constants",
                "aggregates",
                "affordances",
                "insert",
                "templates",
                "computed",
                "dynamic",
                "backdrops",
                "furniture",
                "mappings",
                "outputs",
                "studio",
            ],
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
        let units = root
            .get("units")
            .and_then(|v| v.table(&mut cx, "`[units]`".into()))
            .map(|table| read_units(&mut cx, &table))
            .unwrap_or_default();
        let prefixes = root
            .get("prefixes")
            .and_then(|v| v.table(&mut cx, "`[prefixes]`".into()))
            .map(|table| read_prefixes(&mut cx, &table))
            .unwrap_or_default();
        let constants = root
            .get("constants")
            .and_then(|v| v.table(&mut cx, "`[constants]`".into()))
            .map(|table| read_constants(&mut cx, &table))
            .unwrap_or_default();
        let affordances = root
            .get("affordances")
            .and_then(|v| v.table(&mut cx, "`[affordances]`".into()))
            .map(|table| super::package_editor::read_affordances(&mut cx, &table))
            .unwrap_or_default();
        let insert = root
            .get("insert")
            .and_then(|v| v.table(&mut cx, "`[insert]`".into()))
            .map(|table| super::package_editor::read_insert(&mut cx, &table))
            .unwrap_or_default();
        let templates = root
            .get("templates")
            .and_then(|v| v.table(&mut cx, "`[templates]`".into()))
            .map(|table| super::package_templates::read_templates(&mut cx, &table))
            .unwrap_or_default();
        let computed = root
            .get("computed")
            .and_then(|v| v.table(&mut cx, "`[computed]`".into()))
            .map(|table| super::package_computed::read_computed(&mut cx, &table))
            .unwrap_or_default();
        let dynamic = root
            .get("dynamic")
            .and_then(|v| v.table(&mut cx, "`[dynamic]`".into()))
            .map(|table| super::package_dynamic::read_dynamic(&mut cx, &table))
            .unwrap_or_default();
        let backdrops = root
            .get("backdrops")
            .and_then(|v| v.table(&mut cx, "`[backdrops]`".into()))
            .map(|table| super::package_backdrops::read_backdrops(&mut cx, &table))
            .unwrap_or_default();
        let furniture = root
            .get("furniture")
            .and_then(|v| v.table(&mut cx, "`[furniture]`".into()))
            .map(|table| super::package_furniture::read_furniture(&mut cx, &table))
            .unwrap_or_default();
        let mappings = root
            .get("mappings")
            .and_then(|v| v.table(&mut cx, "`[mappings]`".into()))
            .map(|table| super::package_mappings::read_mappings(&mut cx, &table))
            .unwrap_or_default();
        let outputs = root
            .get("outputs")
            .and_then(|v| v.table(&mut cx, "`[outputs]`".into()))
            .map(|table| super::package_outputs::read_outputs(&mut cx, &table))
            .unwrap_or_default();
        let studio = root
            .get("studio")
            .and_then(|v| v.table(&mut cx, "`[studio]`".into()))
            .map(|table| read_studio(&mut cx, &table))
            .unwrap_or_default();
        let manifest = package.map(|mut manifest| {
            manifest.properties = properties;
            manifest.words = words;
            manifest.lints = lints;
            manifest.aggregates = aggregates;
            manifest.units = units;
            manifest.prefixes = prefixes;
            manifest.constants = constants;
            manifest.affordances = affordances;
            manifest.insert = insert;
            manifest.templates = templates;
            manifest.computed = computed;
            manifest.dynamic = dynamic;
            manifest.backdrops = backdrops;
            manifest.furniture = furniture;
            manifest.mappings = mappings;
            manifest.outputs = outputs;
            manifest.studio = studio;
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
            "optional-styles",
            "formatting",
            "uses",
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
    let sheet = |s: &str| package_file(s, "fsty", "a stylesheet");
    let style = match table.get("style") {
        Some(v) if v.is_array() => v.parse_list(cx, sheet),
        Some(v) => v.parse(cx, sheet).into_iter().collect(),
        None => Vec::new(),
    };
    let optional_styles = table
        .get("optional-styles")
        .map(|v| {
            v.parse_list(cx, |s| {
                let path = sheet(s)?;
                match style.iter().any(|d| d.v == path) {
                    true => Err(
                        Invalid::new(eco_format!("`{s}` is in `style` too")).with_hint(
                            "every project that declares the package reads the stylesheets of \
                         `style`; a project lists the optional ones",
                        ),
                    ),
                    false => Ok(path),
                }
            })
        })
        .unwrap_or_default();
    let formatting = match table.get("formatting") {
        Some(v) => v.parse(cx, |s| match s {
            "local" => Ok(FormattingMode::Local),
            "strict" => Ok(FormattingMode::Strict),
            _ => Err(Invalid::new(eco_format!("unknown formatting mode `{s}`"))
                .with_hint("the modes are `local` and `strict`")),
        }),
        None => Some(Spanned::detached(FormattingMode::Local)),
    };
    let uses = table
        .get("uses")
        .map(|v| v.parse_list(cx, parse_component_name))
        .unwrap_or_default();
    Some(PackageManifest {
        name: name?,
        version: version?,
        interface: interface?,
        edition: edition?,
        entry: entry?,
        style,
        optional_styles,
        formatting: formatting?,
        uses,
        properties: Vec::new(),
        words: Vec::new(),
        lints: Vec::new(),
        aggregates: Vec::new(),
        units: Vec::new(),
        prefixes: Vec::new(),
        constants: Vec::new(),
        affordances: Vec::new(),
        insert: Vec::new(),
        templates: Vec::new(),
        computed: Vec::new(),
        dynamic: Vec::new(),
        backdrops: Vec::new(),
        furniture: Vec::new(),
        mappings: Vec::new(),
        outputs: Vec::new(),
        studio: folio_component::StudioContributions::new(),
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
        // One element, or several that the same check applies to
        // (D-1588-2).
        let elements = entry.require(cx, "element").map(|v| match v.is_array() {
            true => v.parse_list(cx, parse_qualified_name),
            false => v.parse(cx, parse_qualified_name).into_iter().collect(),
        });
        let reads = entry.get("reads").map(|v| v.parse_list(cx, parse_name));
        let function = entry
            .require(cx, "function")
            .and_then(|v| v.parse(cx, parse_name));
        let (Some(elements), Some(function)) = (elements, function) else {
            continue;
        };
        if elements.is_empty() {
            cx.error(
                key.span.clone(),
                eco_format!("lint `{}` checks no element", name.v),
            )
            .hint("name the element it checks, or a list of them, in `element`");
            continue;
        }
        out.push(PackageLint {
            name,
            elements,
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

/// Letters, as a unit's or a prefix's names are.
fn letters(text: &str) -> Result<EcoString, Invalid> {
    if !text.is_empty() && text.chars().all(char::is_alphabetic) {
        Ok(text.into())
    } else {
        Err(Invalid::new(eco_format!("`{text}` is not letters"))
            .with_hint("a name a source writes for a unit or a prefix is letters, such as `ohm`"))
    }
}

/// `en` and `pl` of a prefix or a constant.
/// Reports words in another language, or a plural, given without `en`,
/// which they are read with.
fn words_need_english(cx: &mut Cx, entry: &Table<'_>) {
    if entry.get("en").is_some() {
        return;
    }
    for key in ["en-plural", "pl"] {
        if let Some(value) = entry.get(key) {
            cx.error(value.span.clone(), eco_format!("`{key}` needs `en`"))
                .hint("give the English words too: `en = \"parsec\"`");
        }
    }
}

fn read_phrase(cx: &mut Cx, entry: &Table<'_>) -> Option<folio_component::PhraseDecl> {
    words_need_english(cx, entry);
    let english = entry.get("en").and_then(|v| v.str(cx))?;
    let mut phrase = folio_component::PhraseDecl::new(english);
    if let Some(polish) = entry.get("pl").and_then(|v| v.str(cx)) {
        phrase = phrase.with_polish(polish);
    }
    Some(phrase)
}

fn read_units(cx: &mut Cx, table: &Table<'_>) -> Vec<folio_component::UnitDecl> {
    let mut out: Vec<folio_component::UnitDecl> = Vec::new();
    for (key, value) in table.entries() {
        let symbol = key.name;
        let Some(entry) = value.table(cx, eco_format!("unit `{symbol}`")) else {
            continue;
        };
        entry.check_keys(cx, &["names", "prefixed-names", "en", "en-plural", "pl"]);
        if symbol.chars().any(char::is_whitespace) {
            cx.error(
                key.span.clone(),
                eco_format!("the unit `{symbol}` has a space"),
            )
            .hint("a unit's symbol has no spaces: `ly`, `eV`");
            continue;
        }
        let mut unit = folio_component::UnitDecl::new(symbol);
        for name in entry
            .get("names")
            .map(|v| v.parse_list(cx, letters))
            .unwrap_or_default()
        {
            unit = unit.with_name(name.v);
        }
        if entry
            .get("prefixed-names")
            .and_then(|v| v.bool(cx))
            .unwrap_or(false)
        {
            unit = unit.with_prefixed_names();
        }
        words_need_english(cx, &entry);
        if let Some(english) = entry.get("en").and_then(|v| v.str(cx)) {
            let mut words = folio_component::UnitWordsDecl::new(english);
            if let Some(plural) = entry.get("en-plural").and_then(|v| v.str(cx)) {
                words = words.with_plural(plural);
            }
            if let Some(pl) = entry.get("pl") {
                let forms: Vec<&str> = pl
                    .array(cx)
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|v| v.str(cx))
                    .collect();
                match <[&str; 5]>::try_from(forms) {
                    Ok(forms) => words = words.with_polish(forms),
                    Err(_) => {
                        cx.error(
                            pl.span.clone(),
                            eco_format!("`pl` of unit `{symbol}` must hold five forms"),
                        )
                        .hint(
                            "write the nominative and genitive singular, the nominative and \
                             genitive plural and the accusative singular: \
                             `[\"metr\", \"metra\", \"metry\", \"metrów\", \"metr\"]`",
                        );
                    }
                }
            }
            unit = unit.with_words(words);
        }
        if out.iter().any(|u| u.symbol == symbol) {
            cx.error(
                key.span.clone(),
                eco_format!("unit `{symbol}` is declared twice"),
            );
            continue;
        }
        out.push(unit);
    }
    out
}

fn read_prefixes(cx: &mut Cx, table: &Table<'_>) -> Vec<folio_component::PrefixDecl> {
    let mut out = Vec::new();
    for (key, value) in table.entries() {
        let symbol = key.name;
        let Some(entry) = value.table(cx, eco_format!("prefix `{symbol}`")) else {
            continue;
        };
        entry.check_keys(cx, &["names", "en", "pl"]);
        if letters(symbol).is_err() {
            cx.error(
                key.span.clone(),
                eco_format!("the prefix `{symbol}` is not letters"),
            )
            .hint("a prefix's symbol is letters: `Ki`");
            continue;
        }
        let mut prefix = folio_component::PrefixDecl::new(symbol);
        for name in entry
            .get("names")
            .map(|v| v.parse_list(cx, letters))
            .unwrap_or_default()
        {
            prefix = prefix.with_name(name.v);
        }
        if let Some(words) = read_phrase(cx, &entry) {
            prefix = prefix.with_words(words);
        }
        out.push(prefix);
    }
    out
}

fn read_constants(cx: &mut Cx, table: &Table<'_>) -> Vec<folio_component::ConstantDecl> {
    let mut out = Vec::new();
    for (key, value) in table.entries() {
        let name = key.name;
        let Some(entry) = value.table(cx, eco_format!("constant `{name}`")) else {
            continue;
        };
        entry.check_keys(cx, &["symbol", "subscript", "value", "unit", "en", "pl"]);
        let named = name.starts_with(char::is_alphabetic)
            && name.chars().all(|c| c.is_alphanumeric() || c == '_');
        if !named {
            cx.error(
                key.span.clone(),
                eco_format!("`{name}` is not a constant's name"),
            )
            .hint("a constant's name is letters, digits and `_`, starting with a letter: `N_A`");
            continue;
        }
        let value = entry.require(cx, "value").and_then(|v| {
            v.parse(cx, |s| {
                folio_math::Number::parse(s)
                    .map(|_| EcoString::from(s))
                    .map_err(|message| {
                        Invalid::new(message).with_hint(
                            "write the value as a decimal literal: `\"9.81\"`, `\"6.022e23\"`",
                        )
                    })
            })
        });
        let unit = entry.get("unit").map(|v| {
            // Read in the project's unit registry, which may hold the
            // package's own units (`folio_core::units`).
            v.parse(cx, |s| {
                if s.trim().is_empty() {
                    Err(Invalid::new("a constant's unit is not empty")
                        .with_hint("leave `unit` out for a constant without one"))
                } else {
                    Ok(EcoString::from(s))
                }
            })
        });
        let Some(value) = value else {
            continue;
        };
        let mut constant = folio_component::ConstantDecl::new(name, value.v);
        let symbol = entry.get("symbol").and_then(|v| v.str(cx));
        let subscript = entry.get("subscript").and_then(|v| v.str(cx));
        if symbol.is_some() || subscript.is_some() {
            // Without a symbol, the name's part before its subscript:
            // `N` of `N_A`.
            let symbol = symbol.unwrap_or_else(|| match subscript {
                Some(_) => name.split_once('_').map_or(name, |(base, _)| base),
                None => name,
            });
            constant = constant.with_symbol(symbol, subscript);
        }
        match unit {
            Some(Some(unit)) => constant = constant.with_unit(unit.v),
            Some(None) => continue,
            None => {}
        }
        if let Some(words) = read_phrase(cx, &entry) {
            constant = constant.with_words(words);
        }
        out.push(constant);
    }
    out
}

/// `[studio]`: a package's Studio contributions (SPEC §3.2, D-1563-1).
///
/// ```toml
/// [studio.status.marks]
/// label = "marks"            # a key of `[words]`
/// aggregate = "total-marks"
///
/// [studio.panels.outline]
/// title = "outline"
/// elements = ["task", "step"]
/// columns = [
///     { label = "number", show = "number" },
///     { label = "text", show = "text" },
///     { label = "time", fields = ["minutes"] },
/// ]
///
/// [studio.commands.quick]
/// label = "quick"
/// set-field = { element = "task", field = "minutes", value = "5" }
///
/// [studio.commands.add-task]
/// label = "add-task"
/// insert = "task"            # one of its `[insert.<name>]` entries
///
/// [studio.roles.teacher]
/// label = "teacher"
/// colour = "#b4540a"
/// ```
fn read_studio(cx: &mut Cx, table: &Table<'_>) -> folio_component::StudioContributions {
    use folio_component::{
        ColumnValue, CommandAction, CommandDecl, StatusItemDecl, SummaryColumn, SummaryPanelDecl,
        VariantRoleDecl,
    };
    table.check_keys(cx, &["status", "panels", "commands", "roles"]);
    let mut out = folio_component::StudioContributions::new();
    let word = |cx: &mut Cx, entry: &Table<'_>, key: &str| {
        entry
            .require(cx, key)
            .and_then(|v| v.parse(cx, parse_name))
            .map(|n| n.v)
    };
    let section = |cx: &mut Cx, key: &str| {
        table
            .get(key)
            .and_then(|v| v.table(cx, eco_format!("`[studio.{key}]`")))
    };
    if let Some(status) = section(cx, "status") {
        for (key, value) in status.entries() {
            let Some(name) = entry_name(cx, key) else {
                continue;
            };
            let Some(entry) = value.table(cx, eco_format!("status item `{}`", name.v)) else {
                continue;
            };
            entry.check_keys(cx, &["label", "aggregate"]);
            let label = word(cx, &entry, "label");
            let aggregate = word(cx, &entry, "aggregate");
            if let (Some(label), Some(aggregate)) = (label, aggregate) {
                out.status_items
                    .push(StatusItemDecl::new(name.v, label, aggregate));
            }
        }
    }
    if let Some(panels) = section(cx, "panels") {
        for (key, value) in panels.entries() {
            let Some(name) = entry_name(cx, key) else {
                continue;
            };
            let Some(entry) = value.table(cx, eco_format!("summary panel `{}`", name.v)) else {
                continue;
            };
            entry.check_keys(cx, &["title", "elements", "columns"]);
            let title = word(cx, &entry, "title");
            let elements: Vec<Name> = entry
                .require(cx, "elements")
                .map(|v| v.parse_list(cx, parse_name))
                .unwrap_or_default()
                .into_iter()
                .map(|n| n.v)
                .collect();
            let mut columns = Vec::new();
            let mut whole = true;
            if let Some(list) = entry.get("columns") {
                for column in list.tables(cx, "columns") {
                    column.check_keys(cx, &["label", "show", "fields"]);
                    let label = word(cx, &column, "label");
                    let show = column.get("show");
                    let fields = column.get("fields");
                    let value = match (show, fields) {
                        (Some(show), None) => show
                            .parse(cx, |s| {
                                match s {
                            "number" => Ok(ColumnValue::Number),
                            "text" => Ok(ColumnValue::Text),
                            _ => Err(Invalid::new(eco_format!(
                                "`{s}` is not what a column shows"
                            ))
                            .with_hint(
                                "write `\"number\"` or `\"text\"`, or name fields with `fields`",
                            )),
                        }
                            })
                            .map(|v| v.v),
                        (None, Some(fields)) => Some(ColumnValue::Field(
                            fields
                                .parse_list(cx, parse_name)
                                .into_iter()
                                .map(|n| n.v)
                                .collect(),
                        )),
                        _ => {
                            cx.error(
                                column.span(),
                                "a column gives either `show` or `fields`",
                            )
                            .hint("`show = \"number\"`, `show = \"text\"` or `fields = [\"marks\"]`");
                            None
                        }
                    };
                    match (label, value) {
                        (Some(label), Some(value)) => {
                            columns.push(SummaryColumn::new(label, value));
                        }
                        _ => whole = false,
                    }
                }
            }
            let Some(title) = title else {
                continue;
            };
            if !whole {
                continue;
            }
            let mut panel = SummaryPanelDecl::new(name.v, title, elements);
            for column in columns {
                panel = panel.column(column);
            }
            out.summary_panels.push(panel);
        }
    }
    if let Some(commands) = section(cx, "commands") {
        for (key, value) in commands.entries() {
            let Some(name) = entry_name(cx, key) else {
                continue;
            };
            let Some(entry) = value.table(cx, eco_format!("command `{}`", name.v)) else {
                continue;
            };
            entry.check_keys(cx, &["label", "insert", "set-field"]);
            let label = word(cx, &entry, "label");
            let action = match (entry.get("insert"), entry.get("set-field")) {
                (Some(insert), None) => insert
                    .parse(cx, parse_name)
                    .map(|n| CommandAction::Insert(n.v)),
                (None, Some(set)) => set
                    .table(cx, eco_format!("`set-field` of the command `{}`", name.v))
                    .and_then(|set| {
                        set.check_keys(cx, &["element", "field", "value"]);
                        let element = word(cx, &set, "element");
                        let field = word(cx, &set, "field");
                        let value = set.require(cx, "value").and_then(|v| v.str(cx));
                        Some(CommandAction::SetField {
                            element: element?,
                            field: field?,
                            value: value?.into(),
                        })
                    }),
                _ => {
                    cx.error(
                        entry.span(),
                        eco_format!(
                            "the command `{}` gives either `insert` or `set-field`",
                            name.v
                        ),
                    )
                    .hint(
                        "`insert = \"entry\"` inserts an insert-menu entry; \
                         `set-field = { element = \"…\", field = \"…\", value = \"…\" }` sets a field",
                    );
                    None
                }
            };
            if let (Some(label), Some(action)) = (label, action) {
                out.commands.push(CommandDecl::new(name.v, label, action));
            }
        }
    }
    if let Some(roles) = section(cx, "roles") {
        for (key, value) in roles.entries() {
            let Some(name) = entry_name(cx, key) else {
                continue;
            };
            let Some(entry) = value.table(cx, eco_format!("variant role `{}`", name.v)) else {
                continue;
            };
            entry.check_keys(cx, &["label", "colour"]);
            let label = word(cx, &entry, "label");
            let colour = entry.require(cx, "colour").and_then(|v| {
                v.parse(cx, |s| {
                    let hex = s
                        .strip_prefix('#')
                        .filter(|h| h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit()));
                    let byte = |h: &str, i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
                    hex.and_then(|h| Some([byte(h, 0)?, byte(h, 2)?, byte(h, 4)?]))
                        .ok_or_else(|| {
                            Invalid::new(eco_format!("`{s}` is not a colour"))
                                .with_hint("write it as `#rrggbb`: `\"#b4540a\"`")
                        })
                })
            });
            if let (Some(label), Some(colour)) = (label, colour) {
                out.variant_roles
                    .push(VariantRoleDecl::new(name.v, label, colour.v));
            }
        }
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
        assert!(manifest.style.is_empty());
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
        assert_eq!(manifest.style[0].v.as_str(), "house.fsty");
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
