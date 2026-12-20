//! A package's page-furniture functions in its manifest (SPEC §3.2, §3.4,
//! §7.8, #1562): `[furniture.<name>]`, a function a stylesheet calls in a
//! header's or footer's `content`, computed by a function of the package's
//! entry file for each page.
//!
//! ```toml
//! [furniture.turn-over]
//! function = "turn-over"
//! ```

use ecow::eco_format;

use super::de::{Cx, Table};
use super::values::parse_name;
use super::{Name, Spanned};

/// A page-furniture function of a package: `[furniture.<name>]`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PackageFurniture {
    /// The name stylesheets call it by in `content`: `turn-over()`.
    pub name: Spanned<Name>,
    /// `function`: the function of the package's entry file that gives its
    /// text for a page.
    pub function: Spanned<Name>,
}

/// Reads `[furniture]`: a function per table.
pub(super) fn read_furniture(cx: &mut Cx, table: &Table<'_>) -> Vec<PackageFurniture> {
    let mut out = Vec::new();
    for (key, value) in table.entries() {
        let name = match parse_name(key.name) {
            Ok(name) => cx.spanned(name, key.span.clone()),
            Err(invalid) => {
                cx.invalid(key.span.clone(), invalid);
                continue;
            }
        };
        let Some(entry) = value.table(cx, eco_format!("furniture function `{}`", name.v)) else {
            continue;
        };
        entry.check_keys(cx, &["function"]);
        let Some(function) = entry
            .require(cx, "function")
            .and_then(|v| v.parse(cx, parse_name))
        else {
            continue;
        };
        out.push(PackageFurniture { name, function });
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
    fn furniture_is_read_and_checked() {
        let manifest = parse("[furniture.turn-over]\nfunction = \"turn-over\"\n").unwrap();
        assert_eq!(manifest.furniture[0].name.v.as_str(), "turn-over");
        assert_eq!(manifest.furniture[0].function.v.as_str(), "turn-over");
        let errors: Vec<String> = parse("[furniture.turn-over]\nfn = \"x\"\n")
            .unwrap_err()
            .into_iter()
            .map(|e| e.message.to_string())
            .collect();
        assert_eq!(
            errors,
            [
                "missing key `function` in furniture function `turn-over`",
                "unknown key `fn` in furniture function `turn-over`"
            ]
        );
    }
}
