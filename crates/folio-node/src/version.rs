//! The version of the host API (SPEC §2.2, §2.4, §12.4): the number a host
//! application pins, what it is compatible with, and the policy for a
//! project that pins another compiler version.
//!
//! The API version is `folio-node`'s own and the TypeScript modules share
//! it (D-1376-4). It is not the compiler version, which fixes output
//! (`folio::VERSION`): the API version fixes what a host can call. Until
//! 1.0 a minor version may break, with a note in `API.md` for each break;
//! from 1.0 only a major one may (D-1385-1).
//!
//! The addon builds with its own compiler whatever a project pins: a host
//! cannot hand a build to another version as `folio build` does. Where the
//! pin differs, every build carries a `compiler-pin` warning at the pin,
//! and [`pin`] answers the same, so that the host can show a notice. The
//! host keeps the outputs it built, with the compiler version that made
//! them, as the record of a build (D-1385-2).

use std::borrow::Cow;

use folio::{Diagnostic, World};
use serde::Serialize;

/// The version of the host API, as `major.minor.patch`.
pub const API_VERSION: &str = "0.2.42";

/// A version as `major.minor.patch`, without pre-release or build parts.
fn parse(text: &str) -> Option<(u64, u64, u64)> {
    let mut parts = text.trim().split('.');
    let mut next = || parts.next()?.parse::<u64>().ok();
    let version = (next()?, next()?, next()?);
    parts.next().is_none().then_some(version)
}

/// Whether this addon serves a host written against API version `wanted`:
/// before 1.0 the same minor version at this patch or later, from 1.0 the
/// same major version at this minor version or later. `None` when `wanted`
/// is not `major.minor.patch`.
pub fn compatible(wanted: &str) -> Option<bool> {
    compatible_with(API_VERSION, wanted)
}

fn compatible_with(have: &str, wanted: &str) -> Option<bool> {
    let have = parse(have).expect("the API version is major.minor.patch");
    let wanted = parse(wanted)?;
    Some(if have.0 == 0 {
        wanted.0 == 0 && wanted.1 == have.1 && wanted.2 <= have.2
    } else {
        wanted.0 == have.0 && (wanted.1, wanted.2) <= (have.1, have.2)
    })
}

/// The versions of the addon.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
pub struct Versions {
    /// The host API version ([`API_VERSION`]).
    pub api: &'static str,
    /// The compiler version, which fixes output (SPEC §2.4).
    pub compiler: &'static str,
    /// The commit the addon was built from, when its build named it in
    /// `FOLIO_COMMIT` ([`folio::portable::COMMIT`]): the commit an agent
    /// builds the command line from while no releases are published.
    pub commit: Option<&'static str>,
    /// The optional parts of the compiler this addon was built with
    /// ([`FEATURES`]).
    pub features: Vec<&'static str>,
}

/// The Cargo features an embedder may leave out (D-1565-1), each with
/// whether this build has it: `citations` (citations and bibliographies)
/// and `spell` (spell checking with the built-in dictionaries).
pub const FEATURES: [(&str, bool); 2] = [
    ("citations", cfg!(feature = "citations")),
    ("spell", cfg!(feature = "spell")),
];

/// The versions of the addon.
pub fn versions() -> Versions {
    Versions {
        api: API_VERSION,
        compiler: folio::VERSION,
        commit: folio::portable::COMMIT,
        features: FEATURES
            .iter()
            .filter(|(_, on)| *on)
            .map(|(name, _)| *name)
            .collect(),
    }
}

/// A project's compiler pin against the addon's compiler.
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
pub struct Pin {
    /// The compiler version the project's `folio.toml` pins.
    pub pinned: String,
    /// The compiler version that builds it: the addon's.
    pub compiler: &'static str,
    /// Whether the two are the same, so that the outputs are those the pin
    /// promises.
    pub matches: bool,
}

/// The compiler pin of a world's project.
pub fn pin(world: &World) -> Pin {
    let pinned = world.manifest().project.compiler.v.to_string();
    Pin {
        matches: pinned == folio::VERSION,
        pinned,
        compiler: folio::VERSION,
    }
}

/// The `compiler-pin` warning that every build of a project pinned to
/// another compiler version carries, or `None` where the pin matches.
pub fn pin_warning(world: &World) -> Option<Diagnostic> {
    let pinned = &world.manifest().project.compiler;
    (pinned.v.to_string() != folio::VERSION).then(|| {
        Diagnostic::warning(
            pinned.span,
            format!(
                "building with Folio {}, not the pinned {}: the output may differ",
                folio::VERSION,
                pinned.v
            ),
        )
        .with_code("compiler-pin")
        .with_hint("keep the outputs with the compiler version that built them")
    })
}

/// A build's diagnostics with the [`pin_warning`] first, where there is
/// one.
pub(crate) fn with_pin_warning<'a>(
    world: &World,
    diagnostics: &'a [Diagnostic],
) -> Cow<'a, [Diagnostic]> {
    match pin_warning(world) {
        None => Cow::Borrowed(diagnostics),
        Some(warning) => std::iter::once(warning)
            .chain(diagnostics.iter().cloned())
            .collect::<Vec<_>>()
            .into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn before_one_a_minor_version_breaks() {
        assert_eq!(compatible_with("0.3.2", "0.3.0"), Some(true));
        assert_eq!(compatible_with("0.3.2", "0.3.2"), Some(true));
        assert_eq!(compatible_with("0.3.2", "0.3.3"), Some(false));
        assert_eq!(compatible_with("0.3.2", "0.2.9"), Some(false));
        assert_eq!(compatible_with("0.3.2", "0.4.0"), Some(false));
        assert_eq!(compatible_with("0.3.2", "1.0.0"), Some(false));
    }

    #[test]
    fn from_one_a_major_version_breaks() {
        assert_eq!(compatible_with("2.4.1", "2.0.0"), Some(true));
        assert_eq!(compatible_with("2.4.1", "2.4.1"), Some(true));
        assert_eq!(compatible_with("2.4.1", "2.4.2"), Some(false));
        assert_eq!(compatible_with("2.4.1", "2.5.0"), Some(false));
        assert_eq!(compatible_with("2.4.1", "1.9.0"), Some(false));
        assert_eq!(compatible_with("2.4.1", "3.0.0"), Some(false));
    }

    #[test]
    fn only_full_versions_are_read() {
        assert_eq!(compatible_with("0.1.0", "0.1"), None);
        assert_eq!(compatible_with("0.1.0", "0.1.0.0"), None);
        assert_eq!(compatible_with("0.1.0", "0.1.0-beta"), None);
        assert!(parse(API_VERSION).is_some());
    }
}
