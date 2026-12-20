//! The unit registry of a project (SPEC §3.2, §8.1, D-1560-1): the core's
//! set of SI units and prefixes, and the units, prefixes and named
//! constants the components in use add, which evaluation reads quantities
//! in and speech says.

use ecow::{EcoString, eco_format};
use folio_component::{ConstantDecl, PhraseDecl, PrefixDecl, Registered, UnitDecl};
use folio_math::units::{ConstantDef, Phrase, PrefixDef, UnitDef, UnitWords};
use folio_math::{Number, Unit, UnitRegistry};

use crate::db::{Db, Project};
use folio_syntax::DiagSpan;

use crate::diag::{self, Diagnostic};

/// The code of the errors in what a component adds to the registry.
pub const CODE: &str = "unit-registry";

/// The project's unit registry: the core's set, then what each component
/// in use adds, in registration order. A declaration that clashes with one
/// before it, or whose value or unit cannot be read, is an error at the
/// component's declaration in the manifest and is left out.
#[salsa::tracked(returns(ref))]
pub fn registry(db: &dyn Db, project: Project) -> UnitRegistry {
    let mut registry = UnitRegistry::si().as_ref().clone();
    let Some(host) = crate::db::component_host(db, project).as_ref() else {
        return registry;
    };
    for component in host.components() {
        let decls = &component.declarations;
        if decls.units.is_empty() && decls.prefixes.is_empty() && decls.constants.is_empty() {
            continue;
        }
        let at = declared_at(db, project, component);
        let error = |message: EcoString| {
            diag::report(db, Diagnostic::error(at, message).with_code(CODE));
        };
        let name = component.name();
        for decl in &decls.prefixes {
            match add_prefix(&registry, decl) {
                Ok(prefix) => registry.prefixes.push(prefix),
                Err(why) => error(eco_format!("prefix `{}` of `{name}` {why}", decl.symbol)),
            }
        }
        for decl in &decls.units {
            match add_unit(&registry, decl) {
                Ok(unit) => registry.units.push(unit),
                Err(why) => error(eco_format!("unit `{}` of `{name}` {why}", decl.symbol)),
            }
        }
        for decl in &decls.constants {
            match add_constant(&registry, decl) {
                Ok(constant) => registry.constants.push(constant),
                Err(why) => error(eco_format!("constant `{}` of `{name}` {why}", decl.name)),
            }
        }
    }
    registry
}

/// Where a component is declared in the manifest, or nowhere for one the
/// host registers itself.
fn declared_at(db: &dyn Db, project: Project, component: &Registered) -> DiagSpan {
    project
        .manifest(db)
        .components
        .declared
        .iter()
        .find(|d| &d.name.v == component.name())
        .map_or_else(DiagSpan::detached, |d| d.name.span)
}

fn phrase(decl: &PhraseDecl) -> Phrase {
    Phrase {
        english: decl.english.clone(),
        polish: decl.polish.clone(),
    }
}

/// Whether a spelling is taken: a unit's symbol or name, or a prefix's.
fn taken(registry: &UnitRegistry, spelling: &str) -> bool {
    registry
        .units
        .iter()
        .any(|u| u.symbol == spelling || u.names.iter().any(|n| n == spelling))
        || registry
            .prefixes
            .iter()
            .any(|p| p.symbol == spelling || p.names.iter().any(|n| n == spelling))
}

/// Whether a spelling is a unit's or a prefix's name, which a source's
/// symbol is read as before anything else.
fn named(registry: &UnitRegistry, spelling: &str) -> bool {
    registry
        .units
        .iter()
        .any(|u| u.names.iter().any(|n| n == spelling))
        || registry
            .prefixes
            .iter()
            .any(|p| p.names.iter().any(|n| n == spelling))
}

/// The spellings of the registry's units: each symbol and name.
fn unit_spellings(registry: &UnitRegistry) -> impl Iterator<Item = &EcoString> {
    registry
        .units
        .iter()
        .flat_map(|u| std::iter::once(&u.symbol).chain(&u.names))
}

/// What the registry so far reads a symbol as, where that is not its own
/// letters: `micron` is `µ` before `n`. A unit of that symbol could never
/// be written.
fn parsed_otherwise(registry: &UnitRegistry, spelling: &str) -> Option<EcoString> {
    match Unit::parse_in(spelling, registry) {
        Ok(unit) => match unit.factors.as_slice() {
            [factor] if factor.symbol == spelling && factor.power == 1 => None,
            _ => Some(unit.to_string().into()),
        },
        Err(error) => Some(error.message),
    }
}

/// What the registry so far reads a name as, where that is not its own
/// letters: `km` is a kilometre, `kohm` a prefixed ohm. A name taking it
/// over would change what a quantity means.
fn read_otherwise(registry: &UnitRegistry, spelling: &str) -> Option<EcoString> {
    // A prefixed symbol is letters to the parser, but means its unit.
    for unit in &registry.units {
        if let Some(prefix) = spelling.strip_suffix(unit.symbol.as_str())
            && registry.prefixes.iter().any(|p| p.symbol == prefix)
        {
            return Some(eco_format!("{prefix}{}", unit.symbol));
        }
    }
    parsed_otherwise(registry, spelling)
}

fn add_prefix(registry: &UnitRegistry, decl: &PrefixDecl) -> Result<PrefixDef, EcoString> {
    if let Some(name) = decl.names.iter().find(|n| n.chars().count() < 2) {
        // A spelling of one letter would be read before any symbol it
        // starts: `b` would make `bar` a prefixed `ar`.
        return Err(eco_format!(
            "is left out: its name `{name}` is one letter, and a prefix's names have several"
        ));
    }
    for spelling in std::iter::once(&decl.symbol).chain(&decl.names) {
        if taken(registry, spelling) {
            return Err(eco_format!(
                "is left out: `{spelling}` is already a unit or a prefix"
            ));
        }
    }
    for name in &decl.names {
        // A prefix's name is read before the rest of a symbol it starts,
        // so one that starts a unit would change it: `mi` would make `min`
        // `Xn`. A symbol that ends in one after other letters is an error,
        // so one that ends a unit would break it: `ol` would break `mol`.
        if let Some(unit) = unit_spellings(registry)
            .find(|u| u.starts_with(name.as_str()) || u.ends_with(name.as_str()))
        {
            return Err(eco_format!(
                "is left out: its name `{name}` starts or ends the unit `{unit}`"
            ));
        }
        // A name spelt alone is read as its prefix: `kg` would stop being
        // a kilogram.
        if let Some(read) = read_otherwise(registry, name) {
            return Err(eco_format!(
                "is left out: `{name}` is already read otherwise ({read})"
            ));
        }
    }
    Ok(PrefixDef {
        symbol: decl.symbol.clone(),
        names: decl.names.clone(),
        words: decl.words.as_ref().map(phrase),
    })
}

fn add_unit(registry: &UnitRegistry, decl: &UnitDecl) -> Result<UnitDef, EcoString> {
    if registry.unit(&decl.symbol).is_some() {
        return Err("is left out: the registry already has that unit".into());
    }
    // A unit's name or a prefix's spelling is read before any symbol, so a
    // symbol spelt as one, or read as something else, could never be
    // written, and one that is a prefixed unit (`nm`) would change what
    // that means. A prefix's symbol alone is no such spelling: `d` stays
    // letters.
    if named(registry, &decl.symbol) {
        return Err(eco_format!(
            "is left out: `{}` is already a unit's name or a prefix",
            decl.symbol
        ));
    }
    if let Some(read) = read_otherwise(registry, &decl.symbol) {
        return Err(eco_format!(
            "is left out: `{}` is already read otherwise ({read})",
            decl.symbol
        ));
    }
    for name in &decl.names {
        if name.chars().count() < 2 {
            return Err(eco_format!(
                "is left out: its name `{name}` is one letter, and a unit's names have several"
            ));
        }
        if taken(registry, name) {
            return Err(eco_format!(
                "is left out: `{name}` is already a unit or a prefix"
            ));
        }
        if let Some(read) = read_otherwise(registry, name) {
            return Err(eco_format!(
                "is left out: `{name}` is already read otherwise ({read})"
            ));
        }
        // A symbol that ends in a name after other letters is an error, so
        // a name that ends a unit would break it: `in` would break `min`.
        if let Some(unit) = unit_spellings(registry).find(|u| u.ends_with(name.as_str())) {
            return Err(eco_format!(
                "is left out: its name `{name}` ends the unit `{unit}`"
            ));
        }
    }
    Ok(UnitDef {
        symbol: decl.symbol.clone(),
        names: decl.names.clone(),
        prefixed_names: decl.prefixed_names,
        words: decl.words.as_ref().map(|w| UnitWords {
            english: w.english.clone(),
            english_plural: w.english_plural.clone(),
            polish: w.polish.clone(),
        }),
    })
}

fn add_constant(registry: &UnitRegistry, decl: &ConstantDecl) -> Result<ConstantDef, EcoString> {
    if registry.constant(&decl.name).is_some() {
        return Err("is left out: the registry already has a constant of that name".into());
    }
    let value = Number::parse(&decl.value)
        .map_err(|message| eco_format!("is left out: its value cannot be read: {message}"))?;
    let unit = match &decl.unit {
        None => None,
        Some(text) => Some(Unit::parse_in(text, registry).map_err(|error| {
            eco_format!("is left out: its unit cannot be read: {}", error.message)
        })?),
    };
    Ok(ConstantDef {
        name: decl.name.clone(),
        symbol: decl.symbol.clone(),
        subscript: decl.subscript.clone(),
        value,
        unit,
        words: decl.words.as_ref().map(phrase),
    })
}
