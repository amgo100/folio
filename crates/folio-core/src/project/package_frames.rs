//! A package's page-frame functions in its manifest (SPEC §3.4, §7.1,
//! D-1637-3): `[frames.<name>]`, a function a stylesheet calls in a page
//! master's `frame`, computed by a function of the package's entry file
//! from the size of the page and its body.
//!
//! ```toml
//! [frames.scan-frame]
//! function = "scan-frame"
//! ```

use ecow::eco_format;

use super::de::{Cx, Table};
use super::values::parse_name;
use super::{Name, Spanned};

/// A page-frame function of a package: `[frames.<name>]`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PackageFrame {
    /// The name stylesheets call it by in `frame`: `exam.scan-frame()`.
    pub name: Spanned<Name>,
    /// `function`: the function of the package's entry file that gives its
    /// primitives for a page master.
    pub function: Spanned<Name>,
}

/// Reads `[frames]`: a function per table.
pub(super) fn read_frames(cx: &mut Cx, table: &Table<'_>) -> Vec<PackageFrame> {
    let mut out = Vec::new();
    for (key, value) in table.entries() {
        let name = match parse_name(key.name) {
            Ok(name) => cx.spanned(name, key.span.clone()),
            Err(invalid) => {
                cx.invalid(key.span.clone(), invalid);
                continue;
            }
        };
        let Some(entry) = value.table(cx, eco_format!("page frame `{}`", name.v)) else {
            continue;
        };
        entry.check_keys(cx, &["function"]);
        let Some(function) = entry
            .require(cx, "function")
            .and_then(|v| v.parse(cx, parse_name))
        else {
            continue;
        };
        out.push(PackageFrame { name, function });
    }
    out
}

#[cfg(test)]
mod tests {
    use folio_syntax::FileId;

    use super::super::PackageManifest;

    #[test]
    fn frames_are_read_and_checked() {
        let parse = |extra: &str| {
            PackageManifest::parse(
                &format!(
                    "[package]\nname = \"@school/house\"\nversion = \"1.2.0\"\n\
                     folio-component = \"1\"\nedition = \"2027\"\n\n{extra}"
                ),
                FileId::DETACHED,
            )
        };
        let manifest = parse("[frames.scan]\nfunction = \"scan-frame\"\n").unwrap();
        assert_eq!(manifest.frames[0].name.v.as_str(), "scan");
        assert_eq!(manifest.frames[0].function.v.as_str(), "scan-frame");
        let errors: Vec<String> = parse("[frames.scan]\nfn = \"x\"\n")
            .unwrap_err()
            .into_iter()
            .map(|e| e.message.to_string())
            .collect();
        assert_eq!(
            errors,
            [
                "missing key `function` in page frame `scan`",
                "unknown key `fn` in page frame `scan`"
            ]
        );
    }
}
