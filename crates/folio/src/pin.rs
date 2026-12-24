//! Pins of pre-releases (SPEC §2.4, D-2029-1).
//!
//! A project pins the compiler version that fixes its output. A pinned
//! release is installed from the release channel, but a pre-release never
//! is there, so a project made with one could not be built again after an
//! update. Any other compiler therefore builds a project that pins a
//! pre-release, with a warning, and offers to move the pin when it is the
//! newer of the two.

use folio_core::diag::Fix;
use folio_syntax::{DiagSpan, Spanned};
use semver::Version;

use crate::{Diagnostic, VERSION};

/// Whether a version is a pre-release: `0.1.0-alpha.1`, or `0.0.0`, which
/// the compiler was before it had versions.
pub fn is_prerelease(version: &Version) -> bool {
    !version.pre.is_empty() || *version == Version::new(0, 0, 0)
}

/// Whether a project's pin can be moved to this compiler, losing nothing
/// the pin still gives: it is an older pre-release.
pub fn can_move(pinned: &Version) -> bool {
    can_move_to(&running(), pinned)
}

fn can_move_to(running: &Version, pinned: &Version) -> bool {
    is_prerelease(pinned) && pinned < running
}

fn running() -> Version {
    Version::parse(VERSION).expect("Cargo checks the version")
}

/// The `compiler-pin` warning for a project that pins a pre-release other
/// than this compiler, with a fix that moves an older pin, or `None` for
/// any other pin.
pub fn prerelease_warning(pinned: &Spanned<Version, DiagSpan>) -> Option<Diagnostic> {
    warning(&running(), pinned)
}

fn warning(running: &Version, pinned: &Spanned<Version, DiagSpan>) -> Option<Diagnostic> {
    if !is_prerelease(&pinned.v) || pinned.v == *running {
        return None;
    }
    let warning = Diagnostic::warning(
        pinned.span,
        format!(
            "the project pins the pre-release {}, and this is Folio {running}: the output may \
             differ",
            pinned.v
        ),
    )
    .with_code("compiler-pin");
    Some(if can_move_to(running, &pinned.v) {
        warning.with_fix(Fix::replace(
            format!("Set `compiler = \"{running}\"` in folio.toml"),
            pinned.span,
            format!("\"{running}\""),
        ))
    } else {
        warning.with_hint(format!(
            "the project was last used with a newer Folio: install {} or later",
            pinned.v
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn warn(running: &str, pinned: &str) -> Option<Diagnostic> {
        warning(
            &version(running),
            &Spanned::new(version(pinned), DiagSpan::detached()),
        )
    }

    #[test]
    fn another_pre_release_is_a_warning() {
        for (running, pinned) in [
            ("0.1.0-alpha.2", "0.1.0-alpha.1"),
            ("0.1.0-alpha.10", "0.1.0-alpha.9"),
            ("0.1.0-alpha.1", "0.0.0"),
            ("0.1.0", "0.1.0-beta.1"),
        ] {
            let warning = warn(running, pinned).unwrap();
            assert!(!warning.is_error());
            assert_eq!(warning.fixes.len(), 1, "{running} {pinned}");
            assert_eq!(
                warning.fixes[0].edits[0].replacement,
                format!("\"{running}\"")
            );
        }
        // An older compiler builds the project too, but leaves the pin.
        let newer = warn("0.1.0-alpha.1", "0.1.0-alpha.2").unwrap();
        assert!(!newer.is_error() && newer.fixes.is_empty());
        assert!(newer.hints[0].contains("0.1.0-alpha.2 or later"));
    }

    #[test]
    fn a_release_or_the_same_version_is_left_to_the_pin() {
        assert_eq!(warn("0.1.0-alpha.1", "0.1.0-alpha.1"), None);
        assert_eq!(warn("0.2.0-alpha.1", "0.1.0"), None);
        assert_eq!(warn("0.2.0", "0.1.0"), None);
    }
}
