//! A package's output files in its manifest (SPEC §3.2, §3.4, D-1645-1):
//! `[outputs.<name>]`, a file written beside a build's PDF that a function
//! of the package's entry file computes from where the elements it names
//! stand on the build's pages, such as the marking file a scanning system
//! reads. A variant asks for it with `outputs = ["<namespace>.<name>"]`.
//!
//! ```toml
//! [outputs.marking]
//! function = "marking-file"
//! extension = "marking.json"
//! format = "json"                       # json (the default) or text
//! elements = ["exam.question", "exam.part"]
//! ```

use ecow::{EcoString, eco_format};

use super::de::{Cx, Invalid, Table};
use super::values::{parse_name, parse_qualified_name};
use super::{Name, QualifiedName, Spanned};

/// How an output's function gives its file.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Hash)]
pub enum OutputFormat {
    /// The value it returns, written as JSON.
    Json,
    /// The string it returns, written as it is.
    Text,
}

/// An output file of a package: `[outputs.<name>]`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PackageOutput {
    /// Its name, which a variant's `outputs` qualifies with the package's
    /// namespace: `scan.marking`.
    pub name: Spanned<Name>,
    /// `function`: the function of the package's entry file that computes
    /// the file for a build.
    pub function: Spanned<Name>,
    /// `extension`: what the file's name ends in after the stem of the
    /// build's PDF, without a leading dot: `marking.json`.
    pub extension: Spanned<EcoString>,
    /// `format`: how the function's value is written; JSON when not given.
    pub format: OutputFormat,
    /// `elements`: the elements whose instances the function is given,
    /// with where they stand on each page; an unqualified name is one of
    /// the package's own elements.
    pub elements: Vec<Spanned<QualifiedName>>,
}

/// Reads `[outputs]`: a table per output.
pub(super) fn read_outputs(cx: &mut Cx, table: &Table<'_>) -> Vec<PackageOutput> {
    let mut out = Vec::new();
    for (key, value) in table.entries() {
        let name = match parse_name(key.name) {
            Ok(name) => cx.spanned(name, key.span.clone()),
            Err(invalid) => {
                cx.invalid(key.span.clone(), invalid);
                continue;
            }
        };
        let Some(entry) = value.table(cx, eco_format!("output `{}`", name.v)) else {
            continue;
        };
        entry.check_keys(cx, &["function", "extension", "format", "elements"]);
        let function = entry
            .require(cx, "function")
            .and_then(|v| v.parse(cx, parse_name));
        let extension = entry
            .require(cx, "extension")
            .and_then(|v| v.parse(cx, parse_extension));
        let format = entry
            .get("format")
            .and_then(|v| v.parse(cx, parse_format))
            .map_or(OutputFormat::Json, |f| f.v);
        let elements = entry
            .get("elements")
            .map(|v| v.parse_list(cx, parse_qualified_name))
            .unwrap_or_default();
        let (Some(function), Some(extension)) = (function, extension) else {
            continue;
        };
        out.push(PackageOutput {
            name,
            function,
            extension,
            format,
            elements,
        });
    }
    out
}

/// An extension: words of letters, digits, `-` and `_` joined by dots,
/// such as `marking.json`.
fn parse_extension(text: &str) -> Result<EcoString, Invalid> {
    let valid = !text.is_empty()
        && text.split('.').all(|word| {
            !word.is_empty()
                && word
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        });
    if valid {
        Ok(text.into())
    } else {
        Err(
            Invalid::new(eco_format!("`{text}` is not a file extension")).with_hint(
                "write letters, digits, `-` and `_`, in words joined by dots and without a \
                 leading dot: `marking.json`",
            ),
        )
    }
}

fn parse_format(text: &str) -> Result<OutputFormat, Invalid> {
    match text {
        "json" => Ok(OutputFormat::Json),
        "text" => Ok(OutputFormat::Text),
        _ => Err(Invalid::new(eco_format!("unknown output format `{text}`"))
            .with_hint("the formats are `json` and `text`")),
    }
}

#[cfg(test)]
mod tests {
    use folio_syntax::FileId;

    use super::super::{PackageManifest, ProjectError};
    use super::*;

    const MINIMAL: &str = "[package]\nname = \"@school/house\"\nversion = \"1.2.0\"\n\
                           folio-component = \"1\"\nedition = \"2027\"\n\n";

    fn parse(extra: &str) -> Result<PackageManifest, Vec<ProjectError>> {
        PackageManifest::parse(&format!("{MINIMAL}{extra}"), FileId::DETACHED)
    }

    fn errors(extra: &str) -> Vec<String> {
        parse(extra)
            .unwrap_err()
            .into_iter()
            .map(|e| e.message.to_string())
            .collect()
    }

    #[test]
    fn outputs_are_read() {
        let manifest = parse(
            "[outputs.marking]\nfunction = \"marking-file\"\nextension = \"marking.json\"\n\
             elements = [\"exam.question\", \"box\"]\n\n\
             [outputs.list]\nfunction = \"list\"\nextension = \"txt\"\nformat = \"text\"\n",
        )
        .unwrap();
        let [marking, list] = &manifest.outputs[..] else {
            panic!("two outputs: {:?}", manifest.outputs);
        };
        assert_eq!(marking.name.v.as_str(), "marking");
        assert_eq!(marking.function.v.as_str(), "marking-file");
        assert_eq!(marking.extension.v, "marking.json");
        assert_eq!(marking.format, OutputFormat::Json);
        let elements: Vec<String> = marking.elements.iter().map(|e| e.v.to_string()).collect();
        assert_eq!(elements, ["exam.question", "box"]);
        assert_eq!(list.format, OutputFormat::Text);
        assert!(list.elements.is_empty());
    }

    #[test]
    fn outputs_are_checked() {
        assert_eq!(
            errors("[outputs.marking]\nfunction = \"f\"\nextension = \".json\"\n"),
            ["`.json` is not a file extension"]
        );
        assert_eq!(
            errors("[outputs.marking]\nfunction = \"f\"\nextension = \"json\"\nformat = \"xml\"\n"),
            ["unknown output format `xml`"]
        );
        assert_eq!(
            errors("[outputs.marking]\nextension = \"json\"\nfn = \"f\"\n"),
            [
                "missing key `function` in output `marking`",
                "unknown key `fn` in output `marking`"
            ]
        );
    }
}
