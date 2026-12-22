//! A package's dynamic elements in its manifest (SPEC §3.2, §3.4, §10.5,
//! D-1641-1): `[dynamic.<element>]`, an element that changes in a live
//! presentation, whose state, answers to events and drawing are functions
//! of the package's entry file.
//!
//! ```toml
//! [dynamic.score]
//! states = ["counting"]
//! init = "init"      # the state at the start
//! on = "on"          # an event and the state give the next state
//! draw = "draw"      # the state gives a drawing
//! alt = "describe"   # the drawing in words
//! ```
//!
//! An inline element has `text = "show"` in place of `draw` and `alt`: the
//! state gives the words it shows in its line (#1713).

use ecow::eco_format;

use super::de::{Cx, Table};
use super::values::parse_name;
use super::{Name, Spanned};

/// A dynamic element of a package: `[dynamic.<element>]`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PackageDynamic {
    /// The element, one the package declares.
    pub element: Spanned<Name>,
    /// `states`: the names its state can have, which stylesheets address as
    /// pseudo-classes.
    pub states: Vec<Spanned<Name>>,
    /// `init`: the function that gives its state at the start.
    pub init: Spanned<Name>,
    /// `on`: the function that gives its next state for an event.
    pub on: Spanned<Name>,
    /// `draw`: the function that draws it in a state; `None` for an element
    /// that shows only its content fields.
    pub draw: Option<Spanned<Name>>,
    /// `alt`: the function that describes the drawing in words.
    pub alt: Option<Spanned<Name>>,
    /// `text`: the function that gives the text an inline element shows in
    /// a state, in place of a drawing.
    pub text: Option<Spanned<Name>>,
}

/// Reads `[dynamic]`: a table per element.
pub(super) fn read_dynamic(cx: &mut Cx, table: &Table<'_>) -> Vec<PackageDynamic> {
    let mut out = Vec::new();
    for (key, value) in table.entries() {
        let element = match parse_name(key.name) {
            Ok(name) => cx.spanned(name, key.span.clone()),
            Err(invalid) => {
                cx.invalid(key.span.clone(), invalid);
                continue;
            }
        };
        let Some(entry) = value.table(cx, eco_format!("dynamic element `{}`", element.v)) else {
            continue;
        };
        entry.check_keys(cx, &["states", "init", "on", "draw", "alt", "text"]);
        let states = entry
            .require(cx, "states")
            .map(|v| v.parse_list(cx, parse_name));
        let init = entry
            .require(cx, "init")
            .and_then(|v| v.parse(cx, parse_name));
        let on = entry
            .require(cx, "on")
            .and_then(|v| v.parse(cx, parse_name));
        let draw = entry.get("draw").map(|v| v.parse(cx, parse_name));
        let alt = entry.get("alt").map(|v| v.parse(cx, parse_name));
        // One that is not a name is reported where it is read.
        let text = entry.get("text").map(|v| v.parse(cx, parse_name));
        if draw == Some(None) || alt == Some(None) || text == Some(None) {
            continue;
        }
        let (Some(states), Some(init), Some(on)) = (states, init, on) else {
            continue;
        };
        out.push(PackageDynamic {
            element,
            states,
            init,
            on,
            draw: draw.flatten(),
            alt: alt.flatten(),
            text: text.flatten(),
        });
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
    fn dynamic_elements_are_read_and_checked() {
        let manifest = parse(
            "[dynamic.score]\nstates = [\"counting\", \"won\"]\ninit = \"init\"\non = \"on\"\n\
             draw = \"draw\"\n",
        )
        .unwrap();
        let score = &manifest.dynamic[0];
        assert_eq!(score.element.v.as_str(), "score");
        let states: Vec<&str> = score.states.iter().map(|s| s.v.as_str()).collect();
        assert_eq!(states, ["counting", "won"]);
        assert_eq!(score.on.v.as_str(), "on");
        assert_eq!(score.draw.as_ref().unwrap().v.as_str(), "draw");
        assert_eq!(score.alt, None);
        let errors: Vec<String> = parse("[dynamic.score]\nstates = [\"counting\"]\ntick = \"x\"\n")
            .unwrap_err()
            .into_iter()
            .map(|e| e.message.to_string())
            .collect();
        assert_eq!(
            errors,
            [
                "missing key `init` in dynamic element `score`",
                "missing key `on` in dynamic element `score`",
                "unknown key `tick` in dynamic element `score`",
            ]
        );
    }
}
