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
    let what = |name: &Name| eco_format!("page backdrop `{name}`");
    table.named(cx, what, |cx, name, entry| {
        entry.check_keys(cx, &["function"]);
        let function = entry.parse(cx, "function", parse_name)?;
        Some(PackageBackdrop { name, function })
    })
}

#[cfg(test)]
mod tests {
    use super::super::package::testing::{errors, parse};

    #[test]
    fn backdrops_are_read_and_checked() {
        let manifest = parse("[backdrops.margin]\nfunction = \"margin-marks\"\n").unwrap();
        assert_eq!(manifest.backdrops[0].name.v.as_str(), "margin");
        assert_eq!(manifest.backdrops[0].function.v.as_str(), "margin-marks");
        assert_eq!(
            errors("[backdrops.margin]\nfn = \"x\"\n"),
            [
                "missing key `function` in page backdrop `margin`",
                "unknown key `fn` in page backdrop `margin`"
            ]
        );
    }
}
