//! The units component of Folio (SPEC §8.1, §13.7): quantities, units and
//! named constants as maths functions (§3.2, §8.4), which formulas and
//! text call:
//!
//! - `qty(9.81, "m s^-2", pm: 0.02, digits: 3)`, a value with its unit, an
//!   uncertainty after `±` and rounding to significant figures (D-349-2);
//! - `unit("kg m^2 s^-1")`, a unit alone;
//! - `constant("g", show: "both", digits: 3)`, a named constant of the unit
//!   registry (D-1560-2).
//!
//! Each answers the ordinary nodes of a formula (numbers as literals, which
//! the core writes in the number format of their text, `×`, `±`, upright
//! unit symbols after thin spaces), what speech says for them (the unit in
//! words, in the number and case its value asks for, in English and
//! Polish), and, where a formula of the call alone may be set as text, the
//! call as plain text (D-969-1).
//!
//! Units are read in the project's unit registry (`registry` module): the
//! SI units and prefixes and the units the brochure accepts beside them,
//! then the units, prefixes and constants every component in use declares
//! (D-1560-1), which the component reads through its context
//! ([`ComponentsCx`], D-1584-1) and checks for clashes on every build.
//!
//! The written form follows the SI brochure and ISO 80000-1: a power of
//! ten is written `× 10ⁿ`; an uncertainty follows the value after `±`, and
//! the two are put in parentheses when a unit or a shared power of ten
//! follows, `(2.31 ± 0.02) m`; units are upright symbols, not words, and
//! are separated from the number and from each other by a thin space
//! (U+2009) and nothing more, except that the degree, minute and second of
//! plane angle follow the number directly (`30°`). Negative powers are
//! powers (`m s⁻²`), or follow a solidus (`m/s²`, `J/(kg K)`) where the
//! component's property `unit-form` is `solidus` (D-1647-1).
//!
//! The component depends only on `folio-component` (SPEC §2.2), and is
//! versioned with the compiler.

#![forbid(unsafe_code)]

mod registry;
mod speech;
mod unit;

use std::sync::{Arc, Mutex};

use ecow::{EcoVec, eco_format};
use folio_component::{
    Component, ComponentIssue, ComponentManifest, ComponentName, ComponentsCx, Decimal,
    Declarations, MathArgs, MathError, MathFunctionDecl, MathNode, MathOutput, MathParamDecl,
    MathParamKind, MathSpace, Measured, Name, PropertyDecl, PropertyType, SpeechPiece, Target,
    TextPiece, Value,
};

pub use self::registry::{
    CODE as REGISTRY_CODE, ConstantDef, Phrase, PrefixDef, UnitDef, UnitRegistry, UnitWords,
};
pub use self::unit::{MAX_UNIT_POWER, Unit, UnitError, UnitFactor};

use self::speech::{Lang, count, unit_words};

/// The component's name, which is also its namespace.
pub const NAME: &str = "units";

/// The most significant figures `digits:` can ask for.
pub const MAX_FIGURES: i64 = 100;

/// How many projects' registries the component keeps, for worlds that
/// build several projects side by side.
const KEPT_REGISTRIES: usize = 8;

/// The units component.
#[derive(Debug, Default)]
pub struct Units {
    /// The registries of the contexts called with last, newest last, by
    /// their keys.
    registries: Mutex<Vec<(u64, Arc<UnitRegistry>)>>,
}

impl Units {
    /// The units component.
    pub fn new() -> Self {
        Self::default()
    }

    /// The registry of a context, built once for each.
    fn registry(&self, cx: &ComponentsCx) -> Arc<UnitRegistry> {
        let key = cx.key();
        let mut kept = self
            .registries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(i) = kept.iter().position(|(k, _)| *k == key) {
            let entry = kept.remove(i);
            let registry = entry.1.clone();
            kept.push(entry);
            return registry;
        }
        let registry = Arc::new(UnitRegistry::of(cx).0);
        if kept.len() == KEPT_REGISTRIES {
            kept.remove(0);
        }
        kept.push((key, registry.clone()));
        registry
    }
}

fn name(text: &str) -> Name {
    Name::new(text).expect("a parameter's name is an identifier")
}

impl Component for Units {
    fn manifest(&self) -> ComponentManifest {
        let version = semver::Version::parse(env!("CARGO_PKG_VERSION"))
            .expect("the crate's version is semver");
        ComponentManifest::new(
            ComponentName::new(NAME).expect("`units` is a component name"),
            version,
            // It has no elements: its quantities are formulas, which every
            // target writes.
            [Target::Pdf, Target::Pptx, Target::Docx, Target::Live],
        )
    }

    fn declarations(&self) -> Declarations {
        let mut declarations = Declarations::new();
        declarations.math_functions = math_functions().into_iter().collect();
        declarations.properties = EcoVec::from([unit_form()]);
        declarations
    }

    fn math_in(
        &self,
        function: &str,
        args: &MathArgs,
        cx: &ComponentsCx,
    ) -> Option<Result<MathOutput, MathError>> {
        let registry = || self.registry(cx);
        Some(match function {
            "qty" => qty(args, &registry()),
            "unit" => unit(args, &registry()),
            "constant" => constant(args, &registry()),
            _ => return None,
        })
    }

    fn math(&self, function: &str, args: &MathArgs) -> Option<Result<MathOutput, MathError>> {
        self.math_in(function, args, &ComponentsCx::default())
    }

    fn check_components(&self, cx: &ComponentsCx) -> EcoVec<ComponentIssue> {
        UnitRegistry::of(cx).1.into_iter().collect()
    }
}

/// `unit-form: power | solidus`, inherited: how quantities and units are
/// written in the formulas and text of an element (D-1647-1). One
/// document writes them one way, so it is set on `doc`, or per variant.
pub fn unit_form() -> PropertyDecl {
    PropertyDecl::new(
        name(UNIT_FORM),
        PropertyType::Keyword(EcoVec::from([name("power"), name(SOLIDUS)])),
        Value::Keyword(name("power")),
    )
    .with_inherited(true)
}

/// The maths functions: `qty`, `unit` and `constant`.
pub fn math_functions() -> Vec<MathFunctionDecl> {
    vec![
        MathFunctionDecl::new(name("qty"))
            .with_param(MathParamDecl::positional(
                name("value"),
                MathParamKind::Number,
            ))
            .with_param(MathParamDecl::positional(name("unit"), MathParamKind::Text))
            .with_param(MathParamDecl::named(name("pm"), MathParamKind::Number))
            .with_param(MathParamDecl::named(name("digits"), MathParamKind::Value))
            .with_description("a quantity with its unit"),
        MathFunctionDecl::new(name("unit"))
            .with_param(MathParamDecl::positional(name("unit"), MathParamKind::Text))
            .with_description("a unit alone"),
        MathFunctionDecl::new(name("constant"))
            .with_param(MathParamDecl::positional(name("name"), MathParamKind::Text))
            .with_param(MathParamDecl::named(name("show"), MathParamKind::Value))
            .with_param(MathParamDecl::named(name("digits"), MathParamKind::Value))
            .with_description("a named constant"),
    ]
}

/// A number argument, which the core gives as a literal.
fn number(args: &MathArgs, param: &str) -> Result<Option<Decimal>, MathError> {
    args.number(param)
        .map(|literal| {
            Decimal::parse(literal).map_err(|message| MathError::new(message).at(name(param)))
        })
        .transpose()
}

/// `digits:`, a number of significant figures from 1 to [`MAX_FIGURES`].
fn figures(args: &MathArgs) -> Result<Option<u32>, MathError> {
    match args.value("digits") {
        None | Some(Value::None) => Ok(None),
        Some(&Value::Int(n)) if (1..=MAX_FIGURES).contains(&n) => {
            Ok(Some(u32::try_from(n).expect("within the figures")))
        }
        Some(value) => Err(MathError::new(match value {
            Value::Int(n) => eco_format!("{n} is not a number of significant figures"),
            other => eco_format!("expected an integer, found {}", type_name(other)),
        })
        .at(name("digits"))
        .with_hint(eco_format!(
            "`digits` is the number of significant figures, from 1 to {MAX_FIGURES}"
        ))),
    }
}

/// What a value is, for an error: `a string`.
fn type_name(value: &Value) -> &'static str {
    match value {
        Value::None => "none",
        Value::Auto => "auto",
        Value::Bool(_) => "a boolean",
        Value::Int(_) => "an integer",
        Value::Number(_) => "a float",
        Value::Str(_) => "a string",
        _ => "another value",
    }
}

/// A unit argument read in the registry, its error pointing into its text.
fn read_unit(args: &MathArgs, registry: &UnitRegistry) -> Result<Unit, MathError> {
    let text = args.text("unit").unwrap_or_default();
    Unit::parse(text, registry).map_err(|error| {
        let mut e = MathError::new(error.message)
            .at(name("unit"))
            .in_range(error.range);
        if let Some(hint) = error.hint {
            e = e.with_hint(hint);
        }
        e
    })
}

/// A value, its uncertainty and a unit as an answer: the nodes, the plain
/// text and the speech, with the unit's solidus form where it has one,
/// shown where `unit-form` is `solidus` (D-1647-1). Speech says both forms
/// alike: `metres per second squared`.
fn answer(
    measured: Option<&Measured>,
    unit: Option<&Unit>,
    registry: &UnitRegistry,
    nodes: Vec<MathNode>,
    plain: Option<Vec<TextPiece>>,
    speech: Vec<SpeechPiece>,
) -> MathOutput {
    let power = written(
        measured,
        unit,
        registry,
        nodes.clone(),
        plain.clone(),
        speech.clone(),
        false,
    );
    match unit.and_then(Unit::solidus) {
        Some(_) => power.with_form(
            name(UNIT_FORM),
            name(SOLIDUS),
            written(measured, unit, registry, nodes, plain, speech, true),
        ),
        None => power,
    }
}

/// The property that chooses how a unit is written: `power`, `m s⁻²`, or
/// `solidus`, `m/s²` (D-1647-1).
pub const UNIT_FORM: &str = "unit-form";

/// The value of [`UNIT_FORM`] that writes units with a solidus.
pub const SOLIDUS: &str = "solidus";

/// The answer in one form of its unit: with powers, or with a solidus.
fn written(
    measured: Option<&Measured>,
    unit: Option<&Unit>,
    registry: &UnitRegistry,
    mut nodes: Vec<MathNode>,
    mut plain: Option<Vec<TextPiece>>,
    mut speech: Vec<SpeechPiece>,
    solidus: bool,
) -> MathOutput {
    if let Some(measured) = measured {
        measured.nodes(unit.is_some(), &mut nodes);
        if let Some(plain) = &mut plain {
            measured.plain(unit.is_some(), plain);
        }
        measured.speech(&mut speech);
    }
    if let Some(unit) = unit {
        if measured.is_some() && !unit.is_angle() {
            nodes.push(MathNode::Space(MathSpace::Thin));
            if let Some(plain) = &mut plain {
                plain.push(TextPiece::text('\u{202F}'));
            }
        }
        if !(solidus && unit.solidus_nodes(&mut nodes)) {
            unit.nodes(&mut nodes);
        }
        if let Some(plain) = &mut plain
            && !(solidus && unit.solidus_plain(plain))
        {
            unit.plain(plain);
        }
        let counted = measured.map(|m| count(&m.value));
        speech.push(SpeechPiece::words_in(
            unit_words(unit, counted, Lang::English, registry),
            unit_words(unit, counted, Lang::Polish, registry),
        ));
    }
    let mut output = MathOutput::new(nodes).with_speech(speech);
    if let Some(plain) = plain {
        output = output.with_plain(plain);
    }
    output
}

/// `qty(value, unit, pm:, digits:)`.
fn qty(args: &MathArgs, registry: &UnitRegistry) -> Result<MathOutput, MathError> {
    let value = number(args, "value")?.unwrap_or_else(|| Decimal::from_int(0));
    let pm = number(args, "pm")?;
    if pm.as_ref().is_some_and(|pm| pm.negative) {
        return Err(MathError::new("an uncertainty cannot be negative").at(name("pm")));
    }
    let unit = read_unit(args, registry)?;
    let figures = figures(args)?;
    let measured = Measured::new(value, pm, figures);
    Ok(answer(
        Some(&measured),
        Some(&unit),
        registry,
        Vec::new(),
        Some(Vec::new()),
        Vec::new(),
    ))
}

/// `unit(unit)`.
fn unit(args: &MathArgs, registry: &UnitRegistry) -> Result<MathOutput, MathError> {
    let unit = read_unit(args, registry)?;
    Ok(answer(
        None,
        Some(&unit),
        registry,
        Vec::new(),
        Some(Vec::new()),
        Vec::new(),
    ))
}

/// What `constant(..)` shows of a named constant.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
enum Show {
    /// Its value and unit: `9.81 m s⁻²`.
    Value,
    /// Its symbol: `g`.
    Symbol,
    /// Its symbol, then its value and unit: `g = 9.81 m s⁻²`.
    Both,
}

/// `constant(name, show:, digits:)`: a named constant of the registry
/// (D-1560-2), its value and unit, its symbol, or both, the value rounded
/// to `digits` significant figures.
fn constant(args: &MathArgs, registry: &UnitRegistry) -> Result<MathOutput, MathError> {
    let text = args.text("name").unwrap_or_default();
    let show = match args.value("show") {
        None => Show::Value,
        Some(Value::Str(s)) if s == "value" => Show::Value,
        Some(Value::Str(s)) if s == "symbol" => Show::Symbol,
        Some(Value::Str(s)) if s == "both" => Show::Both,
        Some(_) => {
            return Err(
                MathError::new("`show` is \"value\", \"symbol\" or \"both\"").at(name("show")),
            );
        }
    };
    let Some(def) = registry.constant(text) else {
        let names: Vec<&str> = registry.constants.iter().map(|c| c.name.as_str()).collect();
        let error = MathError::new(eco_format!("there is no constant `{text}`")).at(name("name"));
        return Err(match suggest(text, &names) {
            Some(close) => error.with_hint(eco_format!("did you mean `{close}`?")),
            None if names.is_empty() => error.with_hint(
                "constants come from components: add one that declares them, such as \
                 `physics`, to `[components]` in `folio.toml`",
            ),
            None => error.with_hint(eco_format!(
                "the constants of this project are {}",
                names
                    .iter()
                    .map(|n| eco_format!("`{n}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        });
    };
    let figures = figures(args)?;
    if show == Show::Symbol && figures.is_some() {
        return Err(MathError::new(
            "`digits` rounds a value, which `show: \"symbol\"` does not show",
        )
        .at(name("digits")));
    }
    let mut nodes = Vec::new();
    let mut speech = Vec::new();
    if show != Show::Value {
        // The symbol in italic, with its subscript upright.
        let symbol = MathNode::Ident(def.symbol.clone());
        nodes.push(match &def.subscript {
            None => symbol,
            Some(sub) => MathNode::Attach {
                base: EcoVec::from([symbol]),
                sub: Some(EcoVec::from([MathNode::Text(sub.clone())])),
                sup: None,
                pre_sub: None,
                pre_sup: None,
            },
        });
        // It is said as what it is called, or as its letters where it has
        // no words.
        match &def.words {
            Some(words) => speech.push(match &words.polish {
                Some(pl) => SpeechPiece::words_in(words.english.clone(), pl.clone()),
                None => SpeechPiece::words(words.english.clone()),
            }),
            None => {
                speech.push(SpeechPiece::words(def.symbol.clone()));
                if let Some(sub) = &def.subscript {
                    speech.push(SpeechPiece::words_in("sub", "indeks"));
                    speech.push(SpeechPiece::words(sub.clone()));
                }
            }
        }
        if show == Show::Symbol {
            return Ok(MathOutput::new(nodes).with_speech(speech));
        }
        nodes.push(MathNode::symbol('='));
        speech.push(SpeechPiece::words_in("equals", "równa się"));
    }
    let measured = Measured::new(def.value.clone(), None, figures);
    // A constant's symbol is set in italic with its subscript, which plain
    // text cannot: one that shows it stays a formula (D-1560-2).
    let plain = (show == Show::Value).then(Vec::new);
    Ok(answer(
        Some(&measured),
        def.unit.as_ref(),
        registry,
        nodes,
        plain,
        speech,
    ))
}

/// The name closest to `word`, if it is close enough to be a likely typo,
/// as the core suggests names.
fn suggest<'c>(word: &str, candidates: &[&'c str]) -> Option<&'c str> {
    let limit = word.chars().count().div_ceil(3).max(1);
    candidates
        .iter()
        .map(|c| (distance(word, c), *c))
        .filter(|(d, _)| *d <= limit)
        .min_by_key(|(d, _)| *d)
        .map(|(_, c)| c)
}

/// Levenshtein distance, case-insensitive, with `_` and `-` equal.
fn distance(a: &str, b: &str) -> usize {
    let norm = |c: char| {
        if c == '_' {
            '-'
        } else {
            c.to_ascii_lowercase()
        }
    };
    let a: Vec<char> = a.chars().map(norm).collect();
    let b: Vec<char> = b.chars().map(norm).collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut row = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            row.push((prev[j] + cost).min(prev[j + 1] + 1).min(row[j] + 1));
        }
        prev = row;
    }
    prev[b.len()]
}
