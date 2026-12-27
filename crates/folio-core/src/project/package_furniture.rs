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
    let what = |name: &Name| eco_format!("furniture function `{name}`");
    table.named(cx, what, |cx, name, entry| {
        entry.check_keys(cx, &["function"]);
        let function = entry.parse(cx, "function", parse_name)?;
        Some(PackageFurniture { name, function })
    })
}

#[cfg(test)]
mod tests {
    use super::super::package::testing::{errors, parse};

    #[test]
    fn furniture_is_read_and_checked() {
        let manifest = parse("[furniture.turn-over]\nfunction = \"turn-over\"\n").unwrap();
        assert_eq!(manifest.furniture[0].name.v.as_str(), "turn-over");
        assert_eq!(manifest.furniture[0].function.v.as_str(), "turn-over");
        assert_eq!(
            errors("[furniture.turn-over]\nfn = \"x\"\n"),
            [
                "missing key `function` in furniture function `turn-over`",
                "unknown key `fn` in furniture function `turn-over`"
            ]
        );
    }
}
