//! A package's page-backdrop functions in its manifest (SPEC §3.4, §7.1,
//! D-1637-3): `[backdrops.<name>]`, a function a stylesheet calls in a page
//! master's `backdrop`, computed by a function of the package's entry file
//! from the size of the page and its body.
//!
//! ```toml
//! [backdrops.margin-marks]
//! function = "margin-marks"
//! ```

use ecow::eco_format;

use super::de::{Cx, Table};
use super::values::parse_name;
use super::{Name, Spanned};

/// A page-backdrop function of a package: `[backdrops.<name>]`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PackageBackdrop {
    /// The name stylesheets call it by in `backdrop`: `house.margin-marks()`.
    pub name: Spanned<Name>,
    /// `function`: the function of the package's entry file that gives its
    /// primitives for a page master.
    pub function: Spanned<Name>,
}

/// Reads `[backdrops]`: a function per table.
pub(super) fn read_backdrops(cx: &mut Cx, table: &Table<'_>) -> Vec<PackageBackdrop> {
    let mut out = Vec::new();
    for (key, value) in table.entries() {
        let name = match parse_name(key.name) {
            Ok(name) => cx.spanned(name, key.span.clone()),
            Err(invalid) => {
                cx.invalid(key.span.clone(), invalid);
                continue;
            }
        };
        let Some(entry) = value.table(cx, eco_format!("page backdrop `{}`", name.v)) else {
            continue;
        };
        entry.check_keys(cx, &["function"]);
        let Some(function) = entry
            .require(cx, "function")
            .and_then(|v| v.parse(cx, parse_name))
        else {
            continue;
        };
        out.push(PackageBackdrop { name, function });
    }
    out
}

#[cfg(test)]
mod tests {
    use folio_syntax::FileId;

    use super::super::PackageManifest;

    #[test]
    fn backdrops_are_read_and_checked() {
        let parse = |extra: &str| {
            PackageManifest::parse(
                &format!(
                    "[package]\nname = \"@school/house\"\nversion = \"1.2.0\"\n\
                     folio-component = \"1\"\nedition = \"2027\"\n\n{extra}"
                ),
                FileId::DETACHED,
            )
        };
        let manifest = parse("[backdrops.margin]\nfunction = \"margin-marks\"\n").unwrap();
        assert_eq!(manifest.backdrops[0].name.v.as_str(), "margin");
        assert_eq!(manifest.backdrops[0].function.v.as_str(), "margin-marks");
        let errors: Vec<String> = parse("[backdrops.margin]\nfn = \"x\"\n")
            .unwrap_err()
            .into_iter()
            .map(|e| e.message.to_string())
            .collect();
        assert_eq!(
            errors,
            [
                "missing key `function` in page backdrop `margin`",
                "unknown key `fn` in page backdrop `margin`"
            ]
        );
    }
}
