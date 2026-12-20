//! The editor-affordances extension point (SPEC §3.2, §12.4): what an
//! editor offers for a component's elements beyond what their schemas say.
//!
//! An editor builds an element's inspector form from its schema: a field
//! of type `int` gets a number box, a `bool` a toggle, a `choice(..)` a
//! menu. A component refines that declaratively, without code that runs
//! in the editor:
//!
//! - **Inspector forms** ([`FieldAffordance`]): the widget a field is
//!   edited with ([`Widget`]), such as a spinner with a range and a step
//!   for a question's marks, a label and help text from the component's
//!   locale strings, and the order of the fields.
//! - **Drag handles** ([`HandleDecl`]): an edge of the element's box that
//!   a pointer drags to change a number field, such as an answer space's
//!   lines dragged at its foot.
//! - **Snapping grids** ([`SnapGrid`]): the grid inside the element's box
//!   that dragged handles and points snap to.
//! - **Insert-menu entries** ([`InsertEntry`]): ready-made calls of the
//!   component's elements, with fields and a body that may hold calls of
//!   its other elements, such as a question with two parts and their
//!   answer spaces.
//!
//! Every type here is plain data, checked by the registry when the
//! component registers; the conformance suite also inserts each entry into
//! its samples and builds them (`Check::Affordances`).

use ecow::{EcoString, EcoVec, eco_format};

use crate::{Abs, Name, Scalar};

/// The editor affordances of one of a component's elements (SPEC §3.2):
/// how the inspector shows its fields, the handles that drag them and the
/// grid drags snap to.
///
/// It is `#[non_exhaustive]`: build one with [`AffordanceDecl::new`] and
/// its `with_` methods.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct AffordanceDecl {
    /// The element, one of the component's.
    pub element: Name,
    /// How the inspector shows its fields, in the order it shows them
    /// first; the fields not listed follow in the schema's order, each
    /// with the widget its type gets.
    pub fields: EcoVec<FieldAffordance>,
    /// The handles that drag its fields.
    pub handles: EcoVec<HandleDecl>,
    /// The grid that drags inside its box snap to.
    pub grid: Option<SnapGrid>,
}

impl AffordanceDecl {
    /// No affordances for an element: its form as its schema makes it.
    pub fn new(element: Name) -> Self {
        Self {
            element,
            fields: EcoVec::new(),
            handles: EcoVec::new(),
            grid: None,
        }
    }

    /// The affordances, with one more field shown as `field` says.
    pub fn with_field(mut self, field: FieldAffordance) -> Self {
        self.fields.push(field);
        self
    }

    /// The affordances, with one more drag handle.
    pub fn with_handle(mut self, handle: HandleDecl) -> Self {
        self.handles.push(handle);
        self
    }

    /// The affordances, with a snapping grid.
    pub fn with_grid(mut self, grid: SnapGrid) -> Self {
        self.grid = Some(grid);
        self
    }

    /// How the inspector shows a field, if the declaration says.
    pub fn field(&self, name: &str) -> Option<&FieldAffordance> {
        self.fields.iter().find(|f| f.field.as_str() == name)
    }
}

/// How the inspector shows one field of an element.
///
/// It is `#[non_exhaustive]`: build one with [`FieldAffordance::new`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct FieldAffordance {
    /// The field, one of the element's own.
    pub field: Name,
    /// The widget that edits it.
    pub widget: Widget,
    /// The key of the locale string the form labels it with; the field's
    /// name where none is given.
    pub label: Option<Name>,
    /// The key of the locale string that explains it, shown beside it.
    pub help: Option<Name>,
}

impl FieldAffordance {
    /// A field edited with a widget.
    pub fn new(field: Name, widget: Widget) -> Self {
        Self {
            field,
            widget,
            label: None,
            help: None,
        }
    }

    /// The field, labelled with a locale string.
    pub fn labelled(mut self, key: Name) -> Self {
        self.label = Some(key);
        self
    }

    /// The field, explained by a locale string.
    pub fn helped(mut self, key: Name) -> Self {
        self.help = Some(key);
        self
    }
}

/// The widget a field is edited with in the inspector.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum Widget {
    /// The widget the field's type gets: a number box for numbers, a
    /// toggle for a boolean, a menu for a choice, a label picker for a
    /// reference, a text box otherwise.
    Auto,
    /// A number box with buttons that step it, within a range: a
    /// question's marks. For an `int` or `number` field.
    Spinner(Steps),
    /// A slider over a range. For an `int` or `number` field.
    Slider(Steps),
    /// A switch. For a `bool` field.
    Toggle,
    /// A menu of the choices. For a `choice(..)` field.
    Choice,
    /// A one-line text box, for a `str` field or one of content.
    Text,
    /// A text box of several lines, for a `str` field or one of content.
    Multiline,
    /// A picker of the document's labels. For a `ref` field.
    Label,
    /// Not shown: the field is edited on the page or in source.
    Hidden,
    /// A picker of the project's data files, the field written as the
    /// call that reads the file chosen (`csv("assets/ranges.csv")`), the
    /// reader chosen from its extension. For a field that takes data:
    /// `any`, an array or a dictionary (#160).
    DataFile,
}

/// The range and step of a number a widget or a handle sets.
///
/// It is `#[non_exhaustive]`: build one with [`Steps::new`].
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct Steps {
    /// The least value, if any.
    pub min: Option<Scalar>,
    /// The greatest value, if any.
    pub max: Option<Scalar>,
    /// The step, greater than zero; values are multiples of it from `min`,
    /// or from zero where there is no `min`.
    pub step: Scalar,
}

impl Steps {
    /// Values a step apart, without bounds.
    pub fn new(step: f64) -> Self {
        Self {
            min: None,
            max: None,
            step: Scalar::new(step),
        }
    }

    /// The steps, from a least value.
    pub fn from(mut self, min: f64) -> Self {
        self.min = Some(Scalar::new(min));
        self
    }

    /// The steps, up to a greatest value.
    pub fn to(mut self, max: f64) -> Self {
        self.max = Some(Scalar::new(max));
        self
    }

    /// Whether the range is well formed: a finite step greater than zero,
    /// finite bounds, the least no greater than the greatest.
    pub fn is_valid(&self) -> bool {
        let step = self.step.get();
        let finite = |b: Option<Scalar>| b.is_none_or(|b| b.get().is_finite());
        step.is_finite()
            && step > 0.0
            && finite(self.min)
            && finite(self.max)
            && match (self.min, self.max) {
                (Some(min), Some(max)) => min <= max,
                _ => true,
            }
    }

    /// The value nearest `value` that the steps allow: rounded to a step
    /// from the least value, then kept within the range.
    pub fn snap(&self, value: f64) -> f64 {
        let step = self.step.get();
        let base = self.min.map_or(0.0, Scalar::get);
        let mut snapped = if value.is_finite() && step > 0.0 {
            base + ((value - base) / step).round() * step
        } else {
            base
        };
        if let Some(min) = self.min {
            snapped = snapped.max(min.get());
        }
        if let Some(max) = self.max {
            snapped = snapped.min(max.get());
        }
        snapped
    }
}

/// An edge of an element's box.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum Edge {
    /// The top edge, dragged up and down.
    Top,
    /// The right edge, dragged left and right.
    Right,
    /// The bottom edge, dragged up and down.
    Bottom,
    /// The left edge, dragged left and right.
    Left,
}

/// A drag handle on an edge of an element's box that sets a number field:
/// dragging the foot of an answer space sets its lines.
///
/// The field changes in proportion to the box's extent across the edge:
/// a box dragged to twice its height doubles the field, or, with
/// [`HandleDecl::per`], it changes by one for each such length dragged.
/// The value is then snapped to [`HandleDecl::steps`].
///
/// It is `#[non_exhaustive]`: build one with [`HandleDecl::new`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct HandleDecl {
    /// The field it sets, an `int` or `number` field of the element.
    pub field: Name,
    /// The edge it stands on.
    pub edge: Edge,
    /// The values it may set.
    pub steps: Steps,
    /// The length dragged that changes the field by one, where the field
    /// does not grow in proportion to the box.
    pub per: Option<Abs>,
}

impl HandleDecl {
    /// A handle on an edge that sets a field within steps.
    pub fn new(field: Name, edge: Edge, steps: Steps) -> Self {
        Self {
            field,
            edge,
            steps,
            per: None,
        }
    }

    /// The handle, changing the field by one per `length` dragged.
    pub fn per(mut self, length: Abs) -> Self {
        self.per = Some(length);
        self
    }

    /// The value the field takes when the box's extent across the edge
    /// goes from `old_extent` to `new_extent`, from `old_value`.
    pub fn dragged(&self, old_value: f64, old_extent: Abs, new_extent: Abs) -> f64 {
        let (old, new) = (old_extent.to_pt(), new_extent.to_pt());
        let value = match self.per {
            Some(per) if per.to_pt() > 0.0 => old_value + (new - old) / per.to_pt(),
            _ if old > 0.0 => old_value * new / old,
            _ => old_value,
        };
        self.steps.snap(value)
    }
}

/// A grid inside an element's box, from its top-left corner, that dragged
/// handles and points snap to.
///
/// It is `#[non_exhaustive]`: build one with [`SnapGrid::new`].
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct SnapGrid {
    /// The distance between the grid's columns.
    pub x: Abs,
    /// The distance between the grid's rows.
    pub y: Abs,
}

impl SnapGrid {
    /// A grid of columns `x` apart and rows `y` apart.
    pub fn new(x: Abs, y: Abs) -> Self {
        Self { x, y }
    }

    /// A grid of squares.
    pub fn square(size: Abs) -> Self {
        Self::new(size, size)
    }

    /// Whether both distances are finite and greater than zero.
    pub fn is_valid(&self) -> bool {
        [self.x, self.y]
            .iter()
            .all(|d| d.to_pt().is_finite() && d.to_pt() > 0.0)
    }

    /// The grid point nearest `(x, y)`, both from the box's top-left
    /// corner.
    pub fn snap(&self, x: Abs, y: Abs) -> (Abs, Abs) {
        let snap = |v: Abs, d: Abs| {
            if d.to_pt() > 0.0 && v.to_pt().is_finite() {
                Abs::pt((v.to_pt() / d.to_pt()).round() * d.to_pt())
            } else {
                v
            }
        };
        (snap(x, self.x), snap(y, self.y))
    }
}

/// An entry of the insert menu: a ready-made call of one of the
/// component's elements (SPEC §3.2, §12.4).
///
/// Every element a project can call is in the insert menu on its own,
/// with its required fields; an entry adds a call with chosen fields and
/// a body, which may hold calls of the component's other elements: a
/// question with two parts, each with its answer space.
///
/// It is `#[non_exhaustive]`: build one with [`InsertEntry::new`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct InsertEntry {
    /// The entry's name, unique among the component's entries.
    pub name: Name,
    /// The key of the locale string the menu shows it as.
    pub label: Name,
    /// The call it makes.
    pub call: InsertCall,
}

impl InsertEntry {
    /// An entry that makes a call, shown as a locale string.
    pub fn new(name: Name, label: Name, call: InsertCall) -> Self {
        Self { name, label, call }
    }
}

/// A call of one of a component's elements that an insert-menu entry
/// writes.
///
/// It is `#[non_exhaustive]`: build one with [`InsertCall::new`].
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub struct InsertCall {
    /// The element, one of the component's.
    pub element: Name,
    /// Its fields, each with its value as script source (`3`, `"top"`).
    pub fields: EcoVec<(Name, EcoString)>,
    /// What its body holds, for an element with a body: its pieces one
    /// after another, each on a line of its own where any is a call. An
    /// empty body is `[]`.
    pub body: Option<EcoVec<InsertPiece>>,
}

impl InsertCall {
    /// A call of an element, without fields or a body.
    pub fn new(element: Name) -> Self {
        Self {
            element,
            fields: EcoVec::new(),
            body: None,
        }
    }

    /// The call, giving one more field.
    pub fn field(mut self, field: Name, value: impl Into<EcoString>) -> Self {
        self.fields.push((field, value.into()));
        self
    }

    /// The call, with an empty body.
    pub fn empty_body(mut self) -> Self {
        self.body.get_or_insert_with(EcoVec::new);
        self
    }

    /// The call, with one more piece in its body.
    pub fn piece(mut self, piece: InsertPiece) -> Self {
        self.body.get_or_insert_with(EcoVec::new).push(piece);
        self
    }

    /// Every call it makes, itself first, then those in its body.
    pub fn calls(&self) -> Vec<&InsertCall> {
        let mut calls = vec![self];
        for piece in self.body.iter().flatten() {
            if let InsertPiece::Call(call) = piece {
                calls.extend(call.calls());
            }
        }
        calls
    }

    /// The markup of its body, without the brackets, with the elements
    /// named as `name` names them; lines after the first indented by
    /// `indent`. `None` for a call without a body.
    pub fn body_markup(
        &self,
        name: &dyn Fn(&Name) -> EcoString,
        indent: &str,
    ) -> Option<EcoString> {
        let pieces = self.body.as_ref()?;
        let lines = pieces.iter().any(|p| matches!(p, InsertPiece::Call(_)));
        if !lines {
            return Some(
                pieces
                    .iter()
                    .map(|p| match p {
                        InsertPiece::Markup(text) => text.clone(),
                        InsertPiece::Call(_) => EcoString::new(),
                    })
                    .collect(),
            );
        }
        let inner = eco_format!("{indent}  ");
        let mut out = EcoString::new();
        for piece in pieces {
            out.push('\n');
            out.push_str(&inner);
            match piece {
                InsertPiece::Markup(text) => out.push_str(text),
                InsertPiece::Call(call) => out.push_str(&call.markup(name, &inner)),
            }
        }
        out.push('\n');
        out.push_str(indent);
        Some(out)
    }

    /// The markup of the whole call, `#question(marks: 2)[..]`, with the
    /// elements named as `name` names them; lines after the first
    /// indented by `indent`.
    pub fn markup(&self, name: &dyn Fn(&Name) -> EcoString, indent: &str) -> EcoString {
        let mut out = eco_format!("#{}", name(&self.element));
        if !self.fields.is_empty() {
            out.push('(');
            for (i, (field, value)) in self.fields.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(&eco_format!("{field}: {value}"));
            }
            out.push(')');
        }
        match self.body_markup(name, indent) {
            Some(body) => out.push_str(&eco_format!("[{body}]")),
            None if self.fields.is_empty() => out.push_str("()"),
            None => {}
        }
        out
    }
}

/// A piece of the body an insert-menu entry writes.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum InsertPiece {
    /// Markup, written as it is: `Calculate the speed.`
    Markup(EcoString),
    /// A call of another of the component's elements.
    Call(InsertCall),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(s: &str) -> Name {
        Name::new(s).unwrap()
    }

    #[test]
    fn steps_snap_within_range() {
        let steps = Steps::new(1.0).from(0.0).to(10.0);
        assert!(steps.is_valid());
        assert_eq!(steps.snap(2.4), 2.0);
        assert_eq!(steps.snap(-3.0), 0.0);
        assert_eq!(steps.snap(12.0), 10.0);
        assert_eq!(Steps::new(0.5).from(1.0).snap(1.8), 2.0);
        assert!(!Steps::new(0.0).is_valid());
        assert!(!Steps::new(1.0).from(2.0).to(1.0).is_valid());
    }

    #[test]
    fn handles_drag_in_proportion() {
        let handle = HandleDecl::new(n("lines"), Edge::Bottom, Steps::new(1.0).from(1.0));
        assert_eq!(handle.dragged(3.0, Abs::pt(60.0), Abs::pt(120.0)), 6.0);
        assert_eq!(handle.dragged(3.0, Abs::pt(60.0), Abs::pt(1.0)), 1.0);
        let per = handle.clone().per(Abs::pt(20.0));
        assert_eq!(per.dragged(3.0, Abs::pt(60.0), Abs::pt(100.0)), 5.0);
    }

    #[test]
    fn grids_snap() {
        let grid = SnapGrid::square(Abs::pt(10.0));
        assert_eq!(
            grid.snap(Abs::pt(14.0), Abs::pt(26.0)),
            (Abs::pt(10.0), Abs::pt(30.0))
        );
        assert!(!SnapGrid::new(Abs::pt(0.0), Abs::pt(1.0)).is_valid());
    }

    #[test]
    fn calls_write_markup() {
        let name = |n: &Name| eco_format!("exam.{n}");
        let part = InsertCall::new(n("part"))
            .field(n("marks"), "1")
            .piece(InsertPiece::Markup("Calculate.".into()))
            .piece(InsertPiece::Call(InsertCall::new(n("answer")).empty_body()));
        let question = InsertCall::new(n("question"))
            .field(n("marks"), "1")
            .piece(InsertPiece::Markup("Stem.".into()))
            .piece(InsertPiece::Call(part));
        assert_eq!(
            question.markup(&name, ""),
            "#exam.question(marks: 1)[\n  Stem.\n  #exam.part(marks: 1)[\n    Calculate.\n    \
             #exam.answer[]\n  ]\n]"
        );
        assert_eq!(question.calls().len(), 3);
        assert_eq!(InsertCall::new(n("mark")).markup(&name, ""), "#exam.mark()");
        assert_eq!(
            InsertCall::new(n("mark"))
                .field(n("code"), "\"M1\"")
                .markup(&name, ""),
            "#exam.mark(code: \"M1\")"
        );
    }
}
