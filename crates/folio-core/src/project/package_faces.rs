//! A package's faces in its manifest (SPEC §3.2, §3.4, §10.5, D-1641-1):
//! `[faces.<name>]`, a drawing of a dynamic element that a stylesheet's
//! `face` chooses, made by a function of the package's entry file for each
//! state and time.
//!
//! ```toml
//! [faces.ring]
//! function = "ring"
//! ```

use ecow::eco_format;

use super::de::{Cx, Table};
use super::values::parse_name;
use super::{Name, Spanned};

/// A face of a package: `[faces.<name>]`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PackageFace {
    /// The name a stylesheet's `face` calls it by: `ring()`.
    pub name: Spanned<Name>,
    /// `function`: the function of the package's entry file that draws it.
    pub function: Spanned<Name>,
}

/// Reads `[faces]`: a function per table.
pub(super) fn read_faces(cx: &mut Cx, table: &Table<'_>) -> Vec<PackageFace> {
    let mut out = Vec::new();
    for (key, value) in table.entries() {
        let name = match parse_name(key.name) {
            Ok(name) => cx.spanned(name, key.span.clone()),
            Err(invalid) => {
                cx.invalid(key.span.clone(), invalid);
                continue;
            }
        };
        let Some(entry) = value.table(cx, eco_format!("face `{}`", name.v)) else {
            continue;
        };
        entry.check_keys(cx, &["function"]);
        let Some(function) = entry
            .require(cx, "function")
            .and_then(|v| v.parse(cx, parse_name))
        else {
            continue;
        };
        out.push(PackageFace { name, function });
    }
    out
}

#[cfg(test)]
mod tests {
    use folio_syntax::FileId;

    use super::super::{PackageManifest, ProjectError};

    const MINIMAL: &str = "[package]\nname = \"@school/house\"\nversion = \"1.2.0\"\n\
                           folio-component = \"1\"\nedition = \"2027\"\n\n";

    fn parse(extra: &str) -> Result<PackageManifest, Vec<ProjectError>> {
        PackageManifest::parse(&format!("{MINIMAL}{extra}"), FileId::DETACHED)
    }

    #[test]
    fn faces_are_read_and_checked() {
        let manifest = parse("[faces.ring]\nfunction = \"ring\"\n").unwrap();
        assert_eq!(manifest.faces[0].name.v.as_str(), "ring");
        assert_eq!(manifest.faces[0].function.v.as_str(), "ring");
        let errors: Vec<String> = parse("[faces.ring]\nfn = \"x\"\n")
            .unwrap_err()
            .into_iter()
            .map(|e| e.message.to_string())
            .collect();
        assert_eq!(
            errors,
            [
                "missing key `function` in face `ring`",
                "unknown key `fn` in face `ring`"
            ]
        );
    }
}
