//! Structural editing of formulas for hosts (SPEC §12.4, "Editing
//! objects", #155): the slots and caret stops of a formula in an open
//! buffer ([`Editing::math_formula`]), and the operations of
//! [`folio::edit::math`] as one transaction each ([`Editing::math_edit`]),
//! answering the editing event with where the caret goes next.
//!
//! Offsets are bytes of the buffer's UTF-8 text. A caret is `{"slot":
//! {"start": a, "end": b}, "at": n}`: an offset in the slot whose content
//! is the bytes `a..b`, since one offset may be in two slots.

use std::ops::Range;

use folio::edit::math::{Formula, MathCaret, Script, Slot, SlotKind, Structure};
use folio::edit::{Schemas, WorldSchemas};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::edit::{EditEvent, Editing, error};
use crate::host::{Host, HostResult};

/// A caret in a formula, as JSON gives it.
#[derive(Debug, Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct Caret {
    /// The bytes of the slot's content.
    pub slot: Range<usize>,
    /// The offset.
    pub at: usize,
}

impl From<&Caret> for MathCaret {
    fn from(caret: &Caret) -> Self {
        MathCaret::new(caret.slot.clone(), caret.at)
    }
}

impl From<MathCaret> for Caret {
    fn from(caret: MathCaret) -> Self {
        Self {
            slot: caret.slot,
            at: caret.at,
        }
    }
}

/// A structure with empty slots, as JSON gives it: `{"kind": "fraction"}`,
/// `{"kind": "call", "name": "vec", "args": 1}`, `{"kind": "matrix",
/// "rows": 2, "columns": 2}`.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Shape {
    /// `()/()`.
    Fraction,
    /// `sqrt()`.
    Root,
    /// `()`.
    Group,
    /// `name(, ..)`.
    Call {
        /// The function.
        name: String,
        /// How many arguments.
        args: usize,
    },
    /// `mat(, ; , )`.
    Matrix {
        /// Rows.
        rows: usize,
        /// Columns.
        columns: usize,
    },
    /// `qty(, "")`: the maths function `qty` of the component in use that
    /// declares it, refused where none does.
    Quantity,
}

impl From<&Shape> for Structure {
    fn from(shape: &Shape) -> Self {
        match shape {
            Shape::Fraction => Structure::Fraction,
            Shape::Root => Structure::Root,
            Shape::Group => Structure::Group,
            Shape::Call { name, args } => Structure::Call {
                name: name.as_str().into(),
                args: *args,
            },
            Shape::Matrix { rows, columns } => Structure::Matrix {
                rows: *rows,
                columns: *columns,
            },
            Shape::Quantity => Structure::Quantity,
        }
    }
}

/// A script, as JSON gives it: `"superscript"` or `"subscript"`.
#[derive(Debug, Copy, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScriptKind {
    /// `^`.
    Superscript,
    /// `_`.
    Subscript,
}

/// One structural operation on a formula, as JSON gives it: `{"op":
/// "insertText", "caret": .., "text": "x"}`.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum MathOp {
    /// Puts an empty formula into markup.
    InsertFormula {
        /// The offset in markup.
        at: usize,
        /// Whether it is a display, `$  $`.
        #[serde(default)]
        display: bool,
    },
    /// Types names, numbers, symbols and spaces into the caret's slot.
    InsertText {
        /// The caret.
        caret: Caret,
        /// The text.
        text: String,
    },
    /// Inserts a structure with empty slots.
    Insert {
        /// The caret.
        caret: Caret,
        /// The structure.
        structure: Shape,
    },
    /// Attaches a script to the item that ends at the caret.
    Attach {
        /// The caret.
        caret: Caret,
        /// The script.
        script: ScriptKind,
    },
    /// Wraps whole items of the caret's slot in a structure.
    Wrap {
        /// The caret.
        caret: Caret,
        /// The items' bytes.
        range: Range<usize>,
        /// The structure.
        structure: Shape,
    },
    /// Takes away the structure of the caret's slot, keeping its content.
    Unwrap {
        /// The caret.
        caret: Caret,
    },
    /// Deletes bytes of the caret's slot.
    Delete {
        /// The caret.
        caret: Caret,
        /// The bytes.
        range: Range<usize>,
    },
    /// Takes away a slot's parentheses where the formula reads the same.
    Tidy {
        /// The caret.
        caret: Caret,
    },
    /// Starts a new line of the formula.
    LineBreak {
        /// The caret.
        caret: Caret,
    },
    /// Puts an alignment point.
    AlignPoint {
        /// The caret.
        caret: Caret,
    },
    /// Sets or removes the label of a line.
    SetLabel {
        /// An offset in the formula.
        at: usize,
        /// The line, from 0.
        line: usize,
        /// The label's name, or none to remove it.
        #[serde(default)]
        label: Option<String>,
    },
}

/// What a structural operation did: the editing event, and where the
/// caret goes next (`null` after a label is set).
#[derive(Debug, Clone, Eq, PartialEq, Serialize)]
pub struct MathEdit {
    /// The editing event.
    pub event: EditEvent,
    /// The caret after the operation.
    pub caret: Option<Caret>,
}

impl Editing {
    /// Makes a structural operation on the formula of an open buffer as
    /// one transaction named `label` (merged into the last step of the
    /// same `group`, as typed letters are), on the host's world at once.
    /// A refused operation leaves the buffer and the project as they were.
    pub fn math_edit(
        &mut self,
        host: &mut Host,
        path: &str,
        label: &str,
        group: Option<u64>,
        op: &MathOp,
    ) -> HostResult<MathEdit> {
        let mut caret = None;
        let changes = self
            .editor
            .transact(host.world_mut(), path, label, group, |tx| {
                let c = |c: &Caret| MathCaret::from(c);
                caret = match op {
                    MathOp::InsertFormula { at, display } => {
                        Some(tx.math_insert_formula(*at, *display)?)
                    }
                    MathOp::InsertText { caret, text } => {
                        Some(tx.math_insert_text(&c(caret), text)?)
                    }
                    MathOp::Insert { caret, structure } => {
                        Some(tx.math_insert(&c(caret), &structure.into())?)
                    }
                    MathOp::Attach { caret, script } => {
                        let script = match script {
                            ScriptKind::Superscript => Script::Superscript,
                            ScriptKind::Subscript => Script::Subscript,
                        };
                        Some(tx.math_attach(&c(caret), script)?)
                    }
                    MathOp::Wrap {
                        caret,
                        range,
                        structure,
                    } => Some(tx.math_wrap(&c(caret), range.clone(), &structure.into())?),
                    MathOp::Unwrap { caret } => Some(tx.math_unwrap(&c(caret))?),
                    MathOp::Delete { caret, range } => {
                        Some(tx.math_delete(&c(caret), range.clone())?)
                    }
                    MathOp::Tidy { caret } => Some(tx.math_tidy(&c(caret))?),
                    MathOp::LineBreak { caret } => Some(tx.math_line_break(&c(caret))?),
                    MathOp::AlignPoint { caret } => Some(tx.math_align_point(&c(caret))?),
                    MathOp::SetLabel { at, line, label } => {
                        tx.math_set_label(*at, *line, label.as_deref())?;
                        None
                    }
                };
                Ok(())
            })
            .map_err(error)?;
        Ok(MathEdit {
            event: self.event(path, changes)?,
            caret: caret.map(Caret::from),
        })
    }

    /// The formula of an open buffer around byte `at`, as JSON
    /// ([`formula_json`]), or `null` where `at` is in none. With the host
    /// the buffer is open on, each argument of a component's maths
    /// function is named by its parameter (`param`): the unit of `qty`.
    pub fn math_formula(&self, host: Option<&Host>, path: &str, at: usize) -> HostResult<Value> {
        let buffer = self.buffer(path)?;
        let Some(formula) = Formula::find(buffer.source().root(), at) else {
            return Ok(Value::Null);
        };
        Ok(match host {
            Some(host) => formula_json_in(&formula, &WorldSchemas::new(host.world())),
            None => formula_json(&formula),
        })
    }
}

/// A formula as JSON: `{ range, tex, display, slots, stops, lines }`, each
/// slot `{ kind, range, parenthesised, parent, structure, depth, function,
/// param }`
/// with `kind` an object (`{"type": "numerator"}`, `{"type": "argument",
/// "index": 0, "row": 0, "column": 1}`), each stop a caret, in the order
/// the caret meets them going right, and each line `{ range, label }`.
pub fn formula_json(formula: &Formula) -> Value {
    formula_json_in(formula, &Vec::<folio_component::ElementSchema>::new())
}

/// A formula as JSON ([`formula_json`]), with each argument of a maths
/// function that `schemas` declares named by its parameter: `param` is
/// `"unit"` for the unit of `qty(9.81, "m s^-2")` where a component in use
/// declares `qty` (SPEC §8.4), and `null` otherwise.
pub fn formula_json_in(formula: &Formula, schemas: &dyn Schemas) -> Value {
    let range = |r: &Range<usize>| json!({ "start": r.start, "end": r.end });
    let slots: Vec<Value> = formula
        .slots
        .iter()
        .map(|s| slot_json(s, param(s, schemas), &range))
        .collect();
    let stops: Vec<Value> = formula
        .stops
        .iter()
        .map(|s| json!({ "slot": range(&s.slot), "at": s.at }))
        .collect();
    let lines: Vec<Value> = formula
        .lines
        .iter()
        .map(|l| json!({ "range": range(&l.range), "label": l.label.as_ref().map(range) }))
        .collect();
    json!({
        "range": range(&formula.range),
        "tex": formula.tex,
        "display": formula.display,
        "slots": slots,
        "stops": stops,
        "lines": lines,
    })
}

/// The name of the parameter an argument of a component's maths function
/// binds to, by its place among the positional ones.
fn param(slot: &Slot, schemas: &dyn Schemas) -> Option<String> {
    let index = match slot.kind {
        SlotKind::Argument { index, .. } | SlotKind::Text { index } => index,
        _ => return None,
    };
    let decl = schemas.math_function(slot.function.as_deref()?)?;
    let param = decl.positional().nth(index)?;
    Some(param.name.as_str().to_owned())
}

fn slot_json(slot: &Slot, param: Option<String>, range: &dyn Fn(&Range<usize>) -> Value) -> Value {
    let kind = match slot.kind {
        SlotKind::Formula => json!({ "type": "formula" }),
        SlotKind::Numerator => json!({ "type": "numerator" }),
        SlotKind::Denominator => json!({ "type": "denominator" }),
        SlotKind::Superscript => json!({ "type": "superscript" }),
        SlotKind::Subscript => json!({ "type": "subscript" }),
        SlotKind::Radicand => json!({ "type": "radicand" }),
        SlotKind::Group => json!({ "type": "group" }),
        SlotKind::Argument { index, row, column } => {
            json!({ "type": "argument", "index": index, "row": row, "column": column })
        }
        SlotKind::Text { index } => json!({ "type": "text", "index": index }),
        _ => json!({ "type": "other" }),
    };
    json!({
        "kind": kind,
        "range": range(&slot.range),
        "parenthesised": slot.parenthesised,
        "parent": slot.parent,
        "structure": range(&slot.structure),
        "depth": slot.depth,
        "function": slot.function.as_deref(),
        "param": param.as_deref(),
    })
}
