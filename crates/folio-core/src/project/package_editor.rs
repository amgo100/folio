//! A package's editor affordances and insert-menu entries in its manifest
//! (SPEC §3.2, §3.4, #1562): what `[affordances.<element>]` and
//! `[insert.<entry>]` declare, read into the component types a native
//! component declares them with.
//!
//! ```toml
//! [affordances.callout]
//! grid = "5mm"                     # or ["5mm", "2mm"]: across, then down
//!
//! [affordances.callout.fields.level]
//! widget = "spinner"               # see `WIDGETS`
//! min = 1                          # spinners and sliders only
//! max = 6
//! step = 1                         # 1 when left out
//! label = "form-level"             # a key of `[words]`
//! help = "form-level-help"
//!
//! [[affordances.callout.handles]]
//! field = "lines"
//! edge = "bottom"                  # top, right, bottom or left
//! min = 1
//! step = 1
//! per = "12pt"                     # optional
//!
//! [insert.callout-with-note]
//! label = "insert-callout"         # a key of `[words]`
//! call = "#callout(level: 2)[Text. #note[]]"
//! ```
//!
//! The fields are shown in the order written. The registry checks what
//! these declare as it checks a native component's (the fields and their
//! types, the words, the calls' elements and fields); the core reads each
//! entry's `call` into an [`InsertCall`](folio_component::InsertCall) once
//! the package's elements are known (`crate::package`).

use ecow::{EcoString, eco_format};
use folio_component::{
    Abs, AffordanceDecl, Edge, FieldAffordance, HandleDecl, SnapGrid, Steps, Widget,
};

use super::de::{Cx, Invalid, Table, Value, list};
use super::values::parse_name;
use super::{Name, Spanned};

/// The widgets a field may name, as `widget` writes them.
const WIDGETS: &[&str] = &[
    "auto",
    "spinner",
    "slider",
    "toggle",
    "choice",
    "text",
    "multiline",
    "label",
    "hidden",
    "data-file",
];

/// An entry of a package's insert menu: `[insert.<name>]`.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct PackageInsert {
    /// Its name, unique among the package's entries.
    pub name: Spanned<Name>,
    /// `label`: the key of the word the menu shows it as.
    pub label: Spanned<Name>,
    /// `call`: the call it writes, as markup: one call of one of the
    /// package's elements, whose body may hold markup and calls of its
    /// other elements.
    pub call: Spanned<EcoString>,
}

/// Reads `[affordances]`: an element's affordances per table.
pub(super) fn read_affordances(cx: &mut Cx, table: &Table<'_>) -> Vec<Spanned<AffordanceDecl>> {
    let mut out = Vec::new();
    for (key, value) in table.entries() {
        let Some(element) = name_of(cx, key.name, key.span.clone()) else {
            continue;
        };
        let Some(entry) = value.table(cx, eco_format!("the affordances of `{element}`")) else {
            continue;
        };
        entry.check_keys(cx, &["fields", "handles", "grid"]);
        let mut decl = AffordanceDecl::new(element.clone());
        if let Some(fields) = entry
            .get("fields")
            .and_then(|v| v.table(cx, eco_format!("the fields of `{element}`")))
        {
            for (key, value) in fields.entries() {
                if let Some(field) = read_field(cx, key.name, key.span.clone(), value) {
                    decl = decl.with_field(field);
                }
            }
        }
        if let Some(handles) = entry.get("handles") {
            for handle in handles.tables(cx, &format!("affordances.{element}.handles")) {
                if let Some(handle) = read_handle(cx, &handle) {
                    decl = decl.with_handle(handle);
                }
            }
        }
        if let Some(grid) = entry.get("grid").and_then(|v| read_grid(cx, v)) {
            decl = decl.with_grid(grid);
        }
        out.push(cx.spanned(decl, key.span.clone()));
    }
    out
}

/// Reads `[insert]`: an insert-menu entry per table.
pub(super) fn read_insert(cx: &mut Cx, table: &Table<'_>) -> Vec<PackageInsert> {
    let mut out = Vec::new();
    for (key, value) in table.entries() {
        let Some(name) = name_of(cx, key.name, key.span.clone()) else {
            continue;
        };
        let Some(entry) = value.table(cx, eco_format!("insert entry `{name}`")) else {
            continue;
        };
        entry.check_keys(cx, &["label", "call"]);
        let label = entry
            .require(cx, "label")
            .and_then(|v| v.parse(cx, parse_name));
        let call = entry.require(cx, "call").and_then(|v| {
            v.parse(cx, |s| {
                if s.trim().is_empty() {
                    Err(Invalid::new("the call is empty")
                        .with_hint("write the call the entry inserts: `#callout(title: [Note])[]`"))
                } else {
                    Ok(EcoString::from(s))
                }
            })
        });
        let (Some(label), Some(call)) = (label, call) else {
            continue;
        };
        out.push(PackageInsert {
            name: cx.spanned(name, key.span.clone()),
            label,
            call,
        });
    }
    out
}

fn name_of(cx: &mut Cx, text: &str, span: std::ops::Range<usize>) -> Option<Name> {
    match parse_name(text) {
        Ok(name) => Some(name),
        Err(invalid) => {
            cx.invalid(span, invalid);
            None
        }
    }
}

/// `fields.<field>`: its widget, range, label and help.
fn read_field(
    cx: &mut Cx,
    key: &str,
    span: std::ops::Range<usize>,
    value: &Value<'_>,
) -> Option<FieldAffordance> {
    let field = name_of(cx, key, span)?;
    let entry = value.table(cx, eco_format!("the field `{field}`"))?;
    entry.check_keys(cx, &["widget", "min", "max", "step", "label", "help"]);
    let widget = match entry.get("widget") {
        Some(v) => {
            v.parse(cx, |s| {
                if WIDGETS.contains(&s) {
                    Ok(EcoString::from(s))
                } else {
                    Err(Invalid::new(eco_format!("unknown widget `{s}`"))
                        .with_hint(eco_format!("the widgets are {}", list(WIDGETS))))
                }
            })?
            .v
        }
        None => "auto".into(),
    };
    let ranged = matches!(widget.as_str(), "spinner" | "slider");
    if !ranged {
        for key in ["min", "max", "step"] {
            if let Some(v) = entry.get(key) {
                cx.error(
                    v.span.clone(),
                    eco_format!("`{key}` is for a spinner or a slider"),
                )
                .hint("a range is given to a number field's `spinner` or `slider`");
            }
        }
    }
    let widget = match widget.as_str() {
        "spinner" => Widget::Spinner(read_steps(cx, &entry)?),
        "slider" => Widget::Slider(read_steps(cx, &entry)?),
        "toggle" => Widget::Toggle,
        "choice" => Widget::Choice,
        "text" => Widget::Text,
        "multiline" => Widget::Multiline,
        "label" => Widget::Label,
        "hidden" => Widget::Hidden,
        "data-file" => Widget::DataFile,
        _ => Widget::Auto,
    };
    let mut out = FieldAffordance::new(field, widget);
    if let Some(label) = entry.get("label").and_then(|v| v.parse(cx, parse_name)) {
        out = out.labelled(label.v);
    }
    if let Some(help) = entry.get("help").and_then(|v| v.parse(cx, parse_name)) {
        out = out.helped(help.v);
    }
    Some(out)
}

/// `min`, `max` and `step` (1 when left out), checked in order.
fn read_steps(cx: &mut Cx, entry: &Table<'_>) -> Option<Steps> {
    let step = match entry.get("step") {
        Some(v) => v.number(cx)?,
        None => 1.0,
    };
    let mut steps = Steps::new(step);
    if let Some(min) = entry.get("min") {
        steps = steps.from(min.number(cx)?);
    }
    if let Some(max) = entry.get("max") {
        steps = steps.to(max.number(cx)?);
    }
    if !steps.is_valid() {
        cx.error(entry.span(), "the range is not valid")
            .hint("a step is greater than zero, and `min` is not greater than `max`");
        return None;
    }
    Some(steps)
}

/// `[[affordances.<element>.handles]]`.
fn read_handle(cx: &mut Cx, entry: &Table<'_>) -> Option<HandleDecl> {
    entry.check_keys(cx, &["field", "edge", "min", "max", "step", "per"]);
    let field = entry
        .require(cx, "field")
        .and_then(|v| v.parse(cx, parse_name));
    let edge = entry.require(cx, "edge").and_then(|v| {
        v.parse(cx, |s| match s {
            "top" => Ok(Edge::Top),
            "right" => Ok(Edge::Right),
            "bottom" => Ok(Edge::Bottom),
            "left" => Ok(Edge::Left),
            _ => Err(Invalid::new(eco_format!("unknown edge `{s}`"))
                .with_hint("the edges are `top`, `right`, `bottom` and `left`")),
        })
    });
    let steps = read_steps(cx, entry);
    let per = entry.get("per").map(|v| v.parse(cx, length));
    let mut handle = HandleDecl::new(field?.v, edge?.v, steps?);
    if let Some(per) = per {
        handle = handle.per(per?.v);
    }
    Some(handle)
}

/// `grid`: one distance, or two, across and down.
fn read_grid(cx: &mut Cx, value: &Value<'_>) -> Option<SnapGrid> {
    if let Some(items) = value.is_array().then(|| value.array(cx)).flatten() {
        if items.len() != 2 {
            cx.error(value.span.clone(), "a grid has one distance or two")
                .hint("write `\"5mm\"`, or `[\"5mm\", \"2mm\"]` across and down");
            return None;
        }
        let x = items[0].parse(cx, length);
        let y = items[1].parse(cx, length);
        return Some(SnapGrid::new(x?.v, y?.v));
    }
    Some(SnapGrid::square(value.parse(cx, length)?.v))
}

/// A positive length in `pt`, `mm`, `cm` or `in`.
fn length(text: &str) -> Result<Abs, Invalid> {
    let invalid = || {
        Invalid::new(eco_format!("`{text}` is not a length"))
            .with_hint("write a length greater than zero in `pt`, `mm`, `cm` or `in`: `5mm`")
    };
    let (number, unit) = ["pt", "mm", "cm", "in"]
        .iter()
        .find_map(|unit| Some((text.strip_suffix(unit)?, *unit)))
        .ok_or_else(invalid)?;
    let value: f64 = number.trim().parse().map_err(|_| invalid())?;
    if !value.is_finite() || value <= 0.0 || value > 1_000_000.0 {
        return Err(invalid());
    }
    Ok(match unit {
        "pt" => Abs::pt(value),
        "mm" => Abs::mm(value),
        "cm" => Abs::cm(value),
        _ => Abs::inches(value),
    })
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

    fn n(s: &str) -> Name {
        Name::new(s).unwrap()
    }

    #[test]
    fn affordances_and_entries_are_read() {
        let manifest = parse(
            "[affordances.callout]\ngrid = [\"5mm\", \"2pt\"]\n\n\
             [affordances.callout.fields.level]\nwidget = \"spinner\"\nmin = 1\nmax = 6\n\
             label = \"form-level\"\nhelp = \"form-level-help\"\n\n\
             [affordances.callout.fields.title]\nwidget = \"multiline\"\n\n\
             [[affordances.callout.handles]]\nfield = \"lines\"\nedge = \"bottom\"\n\
             min = 1\nstep = 0.5\nper = \"12pt\"\n\n\
             [affordances.note]\ngrid = \"1cm\"\n\n\
             [insert.callout]\nlabel = \"insert-callout\"\ncall = \"#callout(level: 1)[Text.]\"\n",
        )
        .unwrap();
        let [callout, note] = &manifest.affordances[..] else {
            panic!("two elements");
        };
        let callout = &callout.v;
        assert_eq!(callout.element, n("callout"));
        let fields: Vec<_> = callout.fields.iter().map(|f| f.field.as_str()).collect();
        assert_eq!(fields, ["level", "title"]);
        assert_eq!(
            callout.fields[0],
            FieldAffordance::new(
                n("level"),
                Widget::Spinner(Steps::new(1.0).from(1.0).to(6.0))
            )
            .labelled(n("form-level"))
            .helped(n("form-level-help"))
        );
        assert_eq!(callout.fields[1].widget, Widget::Multiline);
        assert_eq!(
            callout.handles[0],
            HandleDecl::new(n("lines"), Edge::Bottom, Steps::new(0.5).from(1.0)).per(Abs::pt(12.0))
        );
        assert_eq!(
            callout.grid,
            Some(SnapGrid::new(Abs::mm(5.0), Abs::pt(2.0)))
        );
        assert_eq!(note.v.grid, Some(SnapGrid::square(Abs::cm(1.0))));
        assert_eq!(manifest.insert[0].name.v, n("callout"));
        assert_eq!(manifest.insert[0].label.v, n("insert-callout"));
        assert_eq!(manifest.insert[0].call.v, "#callout(level: 1)[Text.]");
    }

    #[test]
    fn errors_point_at_keys_and_values() {
        assert_eq!(
            errors("[affordances.callout.fields.level]\nwidget = \"dial\"\n"),
            ["unknown widget `dial`"]
        );
        assert_eq!(
            errors("[affordances.callout.fields.level]\nwidget = \"toggle\"\nmin = 1\n"),
            ["`min` is for a spinner or a slider"]
        );
        assert_eq!(
            errors("[affordances.callout.fields.level]\nwidget = \"slider\"\nmin = 3\nmax = 1\n"),
            ["the range is not valid"]
        );
        assert_eq!(
            errors("[affordances.callout.fields.level]\nwidget = \"spinner\"\nstep = \"1\"\n"),
            ["`step` must be a number, not a string"]
        );
        assert_eq!(
            errors("[[affordances.callout.handles]]\nfield = \"lines\"\nedge = \"middle\"\n"),
            ["unknown edge `middle`"]
        );
        assert_eq!(
            errors("[affordances.callout]\ngrid = \"5\"\n"),
            ["`5` is not a length"]
        );
        assert_eq!(
            errors("[affordances.callout]\ngrid = \"-5mm\"\n"),
            ["`-5mm` is not a length"]
        );
        assert_eq!(
            errors("[affordances.callout]\ngrid = [\"5mm\"]\n"),
            ["a grid has one distance or two"]
        );
        assert_eq!(
            errors("[affordances.callout]\nhandle = []\n"),
            ["unknown key `handle` in the affordances of `callout`"]
        );
        assert_eq!(
            errors("[insert.callout]\nlabel = \"insert-callout\"\ncall = \" \"\n"),
            ["the call is empty"]
        );
        assert_eq!(
            errors("[insert.callout]\ncall = \"#callout[]\"\n"),
            ["missing key `label` in insert entry `callout`"]
        );
    }
}
