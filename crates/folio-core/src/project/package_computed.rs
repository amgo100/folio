//! A package's computed fields in its manifest (SPEC §3.2, §3.4, #1562):
//! `[computed.<element>.<field>]`, a field of one of its elements that a
//! function of its entry file computes for each instance, which templates
//! read with `field(..)` beside the fields the element was written with.
//!
//! ```toml
//! [computed.question.total]
//! type = "number"              # int, number, str or bool
//! reads = ["marks"]            # optional; every field when left out
//! function = "question-total"
//! ```

use ecow::eco_format;
use folio_component::FieldType;

use super::de::{Cx, Invalid, Table};
use super::values::parse_name;
use super::{Name, Spanned};

/// The types a computed field may have, as `type` writes them.
const TYPES: &[&str] = &["int", "number", "str", "bool"];

/// A computed field of a package: `[computed.<element>.<field>]`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PackageComputed {
    /// The element it is a field of, one of the package's.
    pub element: Spanned<Name>,
    /// The field's name, which the element must not declare.
    pub name: Spanned<Name>,
    /// `type`: the type of its values; a value of another type leaves the
    /// field unset.
    pub ty: Spanned<FieldType>,
    /// `reads`: the fields of the package's elements it reads; every field
    /// when `None`.
    pub reads: Option<Vec<Spanned<Name>>>,
    /// `function`: the function of the package's entry file that computes
    /// it for one instance.
    pub function: Spanned<Name>,
}

/// Reads `[computed]`: a table per element, with a table per field.
pub(super) fn read_computed(cx: &mut Cx, table: &Table<'_>) -> Vec<PackageComputed> {
    let what = |name: &Name| eco_format!("the computed fields of `{name}`");
    let elements = table.named(cx, what, |cx, element, fields| {
        let what = |name: &Name| eco_format!("computed field `{name}` of `{}`", element.v);
        Some(fields.named(cx, what, |cx, name, entry| {
            entry.check_keys(cx, &["type", "reads", "function"]);
            let ty = entry.parse(cx, "type", field_type);
            let reads = entry.get("reads").map(|v| v.parse_list(cx, parse_name));
            let function = entry.parse(cx, "function", parse_name);
            Some(PackageComputed {
                element: element.clone(),
                name,
                ty: ty?,
                reads,
                function: function?,
            })
        }))
    });
    elements.into_iter().flatten().collect()
}

/// A computed field's type: one a template can show as text.
fn field_type(text: &str) -> Result<FieldType, Invalid> {
    Ok(match text {
        "int" => FieldType::Int,
        "number" => FieldType::Number,
        "str" => FieldType::Str,
        "bool" => FieldType::Bool,
        "content" => {
            return Err(Invalid::new("a computed field cannot be content")
                .with_hint("compute plain data, which a template shows: a number or a string"));
        }
        _ => {
            return Err(Invalid::new(eco_format!("unknown type `{text}`"))
                .with_hint(eco_format!("the types are {}", super::de::list(TYPES))));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::super::package::testing::{errors, parse};
    use super::*;

    #[test]
    fn computed_fields_are_read() {
        let manifest = parse(
            "[computed.callout.words]\ntype = \"int\"\nreads = [\"title\"]\n\
             function = \"count-words\"\n\n\
             [computed.callout.tag]\ntype = \"str\"\nfunction = \"tag\"\n",
        )
        .unwrap();
        let [words, tag] = &manifest.computed[..] else {
            panic!("two computed fields");
        };
        assert_eq!(words.element.v.as_str(), "callout");
        assert_eq!(words.name.v.as_str(), "words");
        assert_eq!(words.ty.v, FieldType::Int);
        assert_eq!(words.reads.as_ref().unwrap()[0].v.as_str(), "title");
        assert_eq!(words.function.v.as_str(), "count-words");
        assert_eq!(tag.ty.v, FieldType::Str);
        assert!(tag.reads.is_none());
    }

    #[test]
    fn computed_fields_are_checked() {
        assert_eq!(
            errors("[computed.callout.x]\ntype = \"content\"\nfunction = \"f\"\n"),
            ["a computed field cannot be content"]
        );
        assert_eq!(
            errors("[computed.callout.x]\ntype = \"color\"\nfunction = \"f\"\n"),
            ["unknown type `color`"]
        );
        assert_eq!(
            errors("[computed.callout.x]\ntype = \"int\"\n"),
            ["missing key `function` in computed field `x` of `callout`"]
        );
    }
}
