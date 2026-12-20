//! Structural editing of formulas (SPEC §12.4, "Editing objects": Math).
//!
//! A formula written in native math is read as a tree of *slots*: the
//! places where a row of math is written. The formula itself is one, and
//! so are a fraction's numerator and denominator, a script, a root's
//! radicand, the inside of a bracketed group and each argument of a call
//! (`sqrt(x)`, `vec(F)`, the cells of `mat(a, b; c, d)`, the value of
//! `qty(9.81, "m s^-2")`, whose unit is a slot of text). [`Formula::find`]
//! reads them from a file's syntax tree, with the *caret stops* of the
//! formula: in each slot, its start, its end and the edges of each item
//! written in it, in the order the caret meets them going right
//! ([`MathCaret`]). A stop names its slot as well as its offset, since one
//! offset may be in two slots: before the `1` of `1/2` is both the start
//! of the numerator and the place before the fraction.
//!
//! The transactions of this module ([`Transaction::math_insert_text`],
//! [`math_insert`](Transaction::math_insert),
//! [`math_attach`](Transaction::math_attach),
//! [`math_wrap`](Transaction::math_wrap),
//! [`math_unwrap`](Transaction::math_unwrap),
//! [`math_delete`](Transaction::math_delete),
//! [`math_tidy`](Transaction::math_tidy) and the line and label operations)
//! write native math as a person writes it: a new structure with empty
//! slots in parentheses (`()/()`, `x^()`), a space only where two items
//! would otherwise run together (`t 2`, not `t2`, which is one name), and
//! parentheses dropped once a slot is filled where the formula reads the
//! same without them, so that filling `()/()` with `1` and `2` gives
//! `1/2`. Each checks that the formula outside the place it writes keeps
//! its structure, and that what it writes lands in the slot the caret
//! names: where it would leave the slot, as text typed before the `1` of
//! `1/2` would, the slot gets parentheses first (`(x 1)/2`). Each answers
//! where the caret goes next.
//!
//! LaTeX input (`$:tex ..$`) has no slots: an editor edits it as source.

use std::ops::Range;

use ecow::{EcoString, eco_format};
use folio_syntax::fmt::Edits;
use folio_syntax::{
    LinkedNode, Side, SyntaxKind, SyntaxNode, ast, is_ident, is_valid_label_literal_id,
};

use folio_component::MathParamKind;

use crate::EditError;
use crate::patch::check_range;
use crate::transaction::{Transaction, errors};

/// What a slot of a formula is.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum SlotKind {
    /// The formula itself, between its dollars.
    Formula,
    /// A fraction's numerator: `a` in `a/b`.
    Numerator,
    /// A fraction's denominator.
    Denominator,
    /// A superscript: `2` in `x^2`.
    Superscript,
    /// A subscript.
    Subscript,
    /// The radicand of `√x`.
    Radicand,
    /// The inside of a bracketed group: `u + v` in `(u + v)`.
    Group,
    /// An argument of a call, counted from 0, with its row and column,
    /// which `;` and `,` separate: the cells of `mat(a, b; c, d)`.
    Argument {
        /// Its place among the call's positional arguments.
        index: usize,
        /// Its row: how many `;` stand before it.
        row: usize,
        /// Its column: how many `,` stand before it in its row.
        column: usize,
    },
    /// A string's text between its quotes, as a quantity's unit:
    /// `m s^-1` in `qty(8.8, "m s^-1")`. It holds text, not math.
    Text {
        /// Its place among the call's positional arguments.
        index: usize,
    },
}

impl SlotKind {
    /// Whether the slot is an operand whose parentheses the formula
    /// leaves out (`(a)/b` reads as `a/b`), so that a transaction may add
    /// or remove them.
    pub fn is_operand(self) -> bool {
        matches!(
            self,
            Self::Numerator | Self::Denominator | Self::Superscript | Self::Subscript
        )
    }
}

/// A place in a formula where a row of math is written.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Slot {
    /// What it is.
    pub kind: SlotKind,
    /// The bytes of its content: inside its parentheses where it has
    /// them, empty where it is empty.
    pub range: Range<usize>,
    /// Whether parentheses that the formula leaves out stand around it.
    pub parenthesised: bool,
    /// The slot it stands in, an index into [`Formula::slots`]; `None`
    /// for the formula itself.
    pub parent: Option<usize>,
    /// The bytes of the structure it belongs to: the fraction, the
    /// attachment, the call or the group. The formula's own is its body.
    pub structure: Range<usize>,
    /// How many slots stand around it.
    pub depth: usize,
    /// For an argument, the name of the function called: `qty`, `mat`.
    pub function: Option<EcoString>,
}

/// A place where the caret stands in a formula: an offset in a slot,
/// which the slot's range names, since one offset may be in two slots.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct MathCaret {
    /// The range of the slot's content.
    pub slot: Range<usize>,
    /// The byte offset.
    pub at: usize,
}

impl MathCaret {
    /// A caret at `at` in the slot with content `slot`.
    pub fn new(slot: Range<usize>, at: usize) -> Self {
        Self { slot, at }
    }
}

/// A line of a formula: lines are separated by `\` at the top level.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct MathLine {
    /// The bytes of its items, from its first to its last, labels left
    /// out; empty at its start where it has none.
    pub range: Range<usize>,
    /// The bytes of its label, `<eq:v>`, if it has one.
    pub label: Option<Range<usize>>,
}

/// A formula of a file, read as slots and caret stops (the
/// [module](self) describes them).
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct Formula {
    /// The bytes of the equation, dollars included.
    pub range: Range<usize>,
    /// Whether it is written in LaTeX (`$:tex ..$`): it then has no slots,
    /// and is edited as source.
    pub tex: bool,
    /// Whether it is a display: a space after its opening dollar and
    /// before its closing one.
    pub display: bool,
    /// Its slots in the order their content starts, the formula's first.
    pub slots: Vec<Slot>,
    /// Its caret stops, in the order the caret meets them going right.
    pub stops: Vec<MathCaret>,
    /// Its lines.
    pub lines: Vec<MathLine>,
    /// The ranges of the items written in each slot, by slot.
    items: Vec<Vec<Range<usize>>>,
}

impl Formula {
    /// The formula of a file's syntax tree that holds byte `at` between its
    /// dollars, if one does.
    pub fn find(root: &SyntaxNode, at: usize) -> Option<Self> {
        let root = LinkedNode::new(root);
        for side in [Side::Before, Side::After] {
            let Some(leaf) = root.leaf_at(at, side) else {
                continue;
            };
            let found = std::iter::successors(Some(leaf), |n| n.parent().cloned()).find(|n| {
                matches!(n.kind(), SyntaxKind::Equation | SyntaxKind::TexEquation)
                    && n.range().start < at
                    && at < n.range().end
            });
            if let Some(equation) = found {
                return Some(Self::of(&equation));
            }
        }
        None
    }

    /// Reads an equation node.
    fn of(equation: &LinkedNode<'_>) -> Self {
        let range = equation.range();
        let children: Vec<_> = equation.children().collect();
        let display = if let Some(tex) = equation.cast::<ast::TexEquation<'_>>() {
            tex.block()
        } else {
            equation
                .cast::<ast::Equation<'_>>()
                .is_some_and(|e| e.block())
        };
        let mut formula = Self {
            range: range.clone(),
            tex: equation.kind() == SyntaxKind::TexEquation,
            display,
            slots: Vec::new(),
            stops: Vec::new(),
            lines: Vec::new(),
            items: Vec::new(),
        };
        if formula.tex {
            return formula;
        }
        let Some(pos) = children.iter().position(|c| c.kind() == SyntaxKind::Math) else {
            return formula;
        };
        let body = &children[pos];
        let mut content = body.range();
        // An empty display, `$  $`, is filled between its spaces.
        if content.is_empty()
            && let Some(space) = children.get(pos + 1).filter(|c| is_space(c))
            && space.range().len() >= 2
        {
            content = space.range().start + 1..space.range().start + 1;
        }
        // The formula's content reaches over the spaces after its last
        // item, but one before a display's closing dollar, so that a new
        // line's start, after a line break, is in it.
        if !content.is_empty()
            && let Some(close) = children.last().filter(|c| c.kind() == SyntaxKind::Dollar)
        {
            let end = close.range().start - usize::from(display);
            content.end = content.end.max(end);
        }
        let top = formula.slot(SlotKind::Formula, content, false, None, body.range());
        formula.row(body, top);
        formula.read_lines(body);
        formula.stops();
        formula
    }

    /// Adds a slot; answers its index.
    fn slot(
        &mut self,
        kind: SlotKind,
        range: Range<usize>,
        parenthesised: bool,
        parent: Option<usize>,
        structure: Range<usize>,
    ) -> usize {
        let depth = parent.map_or(0, |p| self.slots[p].depth + 1);
        self.slots.push(Slot {
            kind,
            range,
            parenthesised,
            parent,
            structure,
            depth,
            function: None,
        });
        self.items.push(Vec::new());
        self.slots.len() - 1
    }

    /// The items of a row, written in `slot`.
    fn row(&mut self, node: &LinkedNode<'_>, slot: usize) {
        let children: Vec<_> = node.children().collect();
        let mut i = 0;
        while i < children.len() {
            let child = &children[i];
            // Embedded code is one item with its `#`.
            if child.kind() == SyntaxKind::Hash
                && let Some(code) = children.get(i + 1)
            {
                self.items[slot].push(child.range().start..code.range().end);
                i += 2;
                continue;
            }
            self.item(child, slot, true);
            i += 1;
        }
    }

    /// One item written in `slot`, and the slots of its structure; with
    /// `record`, its range is an item of the slot.
    fn item(&mut self, node: &LinkedNode<'_>, slot: usize, record: bool) {
        use SyntaxKind as K;
        let kind = node.kind();
        if kind.is_trivia() || kind == K::Label {
            return;
        }
        if kind == K::Math {
            // A sequence inside a row, as `f(x)` or `n!`: its items are
            // the row's.
            self.row(node, slot);
            return;
        }
        if record {
            self.items[slot].push(node.range());
        }
        let parts: Vec<_> = node.children().filter(|c| !c.kind().is_trivia()).collect();
        match kind {
            K::MathFrac => {
                if let (Some(num), Some(den)) = (parts.first(), parts.last()) {
                    self.operand(num, SlotKind::Numerator, slot, node.range());
                    self.operand(den, SlotKind::Denominator, slot, node.range());
                }
            }
            K::MathAttach => {
                if let Some(base) = parts.first() {
                    self.item(base, slot, false);
                }
                let mut parts = parts.iter().skip(1);
                while let Some(part) = parts.next() {
                    let script = match part.kind() {
                        K::Hat => SlotKind::Superscript,
                        K::Underscore => SlotKind::Subscript,
                        _ => continue,
                    };
                    if let Some(operand) = parts.next() {
                        self.operand(operand, script, slot, node.range());
                    }
                }
            }
            K::MathRoot => {
                if let Some(radicand) = parts.last().filter(|_| parts.len() > 1) {
                    self.operand(radicand, SlotKind::Radicand, slot, node.range());
                }
            }
            K::MathDelimited => {
                if let Some(body) = parts.iter().find(|p| p.kind() == K::Math) {
                    let group = self.slot(
                        SlotKind::Group,
                        body.range(),
                        false,
                        Some(slot),
                        node.range(),
                    );
                    self.row(body, group);
                }
            }
            K::MathCall => {
                if let Some(args) = parts.iter().find(|p| p.kind() == K::MathArgs) {
                    let first = self.slots.len();
                    self.args(args, slot, node.range());
                    let name = parts.first().map(|c| c.get().full_text());
                    for added in &mut self.slots[first..] {
                        if added.parent == Some(slot) {
                            added.function.clone_from(&name);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    /// An operand of a fraction, a script or a root as a slot.
    fn operand(
        &mut self,
        node: &LinkedNode<'_>,
        kind: SlotKind,
        parent: usize,
        structure: Range<usize>,
    ) {
        let children: Vec<_> = node.children().collect();
        let parenthesised = node.kind() == SyntaxKind::Math
            && children.len() >= 2
            && children[0].kind() == SyntaxKind::LeftParen
            && children[children.len() - 1].kind() == SyntaxKind::RightParen;
        if parenthesised {
            let inner = children[0].range().end..children[children.len() - 1].range().start;
            let slot = self.slot(kind, inner, true, Some(parent), structure);
            for child in &children[1..children.len() - 1] {
                self.item(child, slot, true);
            }
        } else {
            let slot = self.slot(kind, node.range(), false, Some(parent), structure);
            self.item(node, slot, true);
        }
    }

    /// The arguments of a call as slots.
    fn args(&mut self, args: &LinkedNode<'_>, parent: usize, structure: Range<usize>) {
        use SyntaxKind as K;
        let (mut index, mut row, mut column) = (0, 0, 0);
        let mut after = args.range().start;
        let mut parts: Vec<LinkedNode<'_>> = Vec::new();
        for child in args.children() {
            match child.kind() {
                K::LeftParen => after = child.range().end,
                K::Comma | K::Semicolon | K::RightParen => {
                    let named = parts.iter().any(|p| p.kind() == K::Named);
                    if !named {
                        self.arg(
                            &parts,
                            after..child.range().start,
                            (index, row, column),
                            parent,
                            &structure,
                        );
                        index += 1;
                    }
                    if child.kind() == K::Semicolon {
                        row += 1;
                        column = 0;
                    } else if !named {
                        column += 1;
                    }
                    after = child.range().end;
                    parts.clear();
                }
                kind if kind.is_trivia() => {}
                _ => parts.push(child),
            }
        }
    }

    /// One argument of a call, written in `between`.
    fn arg(
        &mut self,
        parts: &[LinkedNode<'_>],
        between: Range<usize>,
        (index, row, column): (usize, usize, usize),
        parent: usize,
        structure: &Range<usize>,
    ) {
        let parts: Vec<&LinkedNode<'_>> = parts.iter().filter(|p| !p.range().is_empty()).collect();
        let (Some(first), Some(last)) = (parts.first(), parts.last()) else {
            // An empty argument is filled where its delimiter after it is.
            let at = between.end;
            self.slot(
                SlotKind::Argument { index, row, column },
                at..at,
                false,
                Some(parent),
                structure.clone(),
            );
            return;
        };
        if parts.len() == 1 && first.kind() == SyntaxKind::Str {
            let r = first.range();
            let inner = (r.start + 1).min(r.end)..r.end.saturating_sub(1).max(r.start + 1);
            self.slot(
                SlotKind::Text { index },
                inner,
                false,
                Some(parent),
                structure.clone(),
            );
            return;
        }
        let range = first.range().start..last.range().end;
        let slot = self.slot(
            SlotKind::Argument { index, row, column },
            range,
            false,
            Some(parent),
            structure.clone(),
        );
        for part in parts {
            self.item(part, slot, true);
        }
    }

    /// The lines of the formula's body.
    fn read_lines(&mut self, body: &LinkedNode<'_>) {
        let mut line = MathLine {
            range: body.range().start..body.range().start,
            label: None,
        };
        let mut started = false;
        for child in body.children() {
            match child.kind() {
                SyntaxKind::Linebreak => {
                    let next = child.range().end;
                    self.lines.push(std::mem::replace(
                        &mut line,
                        MathLine {
                            range: next..next,
                            label: None,
                        },
                    ));
                    started = false;
                }
                SyntaxKind::Label => line.label = Some(child.range()),
                kind if kind.is_trivia() => {}
                _ => {
                    if !started {
                        line.range = child.range();
                        started = true;
                    }
                    line.range.end = child.range().end;
                }
            }
        }
        self.lines.push(line);
    }

    /// Fills the caret stops from the slots and their items.
    fn stops(&mut self) {
        let mut stops = Vec::new();
        for (i, slot) in self.slots.iter().enumerate() {
            let mut offsets = vec![slot.range.start, slot.range.end];
            for item in &self.items[i] {
                offsets.push(item.start);
                offsets.push(item.end);
            }
            offsets.sort_unstable();
            offsets.dedup();
            for at in offsets {
                // At the same offset, the caret enters a slot at its start
                // after the place before it, and leaves one at its end
                // before the place after it.
                let entering = at == slot.range.start && !slot.range.is_empty();
                let key = if entering {
                    (at, 1, slot.depth as isize)
                } else {
                    (at, 0, -(slot.depth as isize))
                };
                stops.push((key, MathCaret::new(slot.range.clone(), at)));
            }
        }
        stops.sort_by_key(|(key, _)| *key);
        self.stops = stops.into_iter().map(|(_, s)| s).collect();
    }

    /// The index of the slot a caret names.
    pub fn slot_of(&self, caret: &MathCaret) -> Option<usize> {
        self.slots
            .iter()
            .position(|s| s.range == caret.slot)
            .filter(|&i| {
                let r = &self.slots[i].range;
                r.start <= caret.at && caret.at <= r.end
            })
    }

    /// The deepest slot whose content holds `at`.
    pub fn slot_at(&self, at: usize) -> Option<usize> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.range.start <= at && at <= s.range.end)
            .max_by_key(|(_, s)| s.depth)
            .map(|(i, _)| i)
    }

    /// The caret at the start of the formula's content.
    pub fn start(&self) -> Option<MathCaret> {
        self.stops.first().cloned()
    }

    /// The caret at the end of the formula's content.
    pub fn end(&self) -> Option<MathCaret> {
        self.stops.last().cloned()
    }

    /// The index of a caret among the stops, or of the stop it would stand
    /// beside where it is not one.
    fn index(&self, caret: &MathCaret) -> Option<usize> {
        self.stops.iter().position(|s| s == caret).or_else(|| {
            let slot = self.slot_of(caret)?;
            let range = &self.slots[slot].range;
            self.stops
                .iter()
                .position(|s| s.slot == *range && s.at >= caret.at)
        })
    }

    /// The stop after a caret, going right: through each slot's items,
    /// into a structure's slots in the order they are written and out of
    /// its last.
    pub fn next(&self, caret: &MathCaret) -> Option<MathCaret> {
        let i = self.index(caret)?;
        let i = if self.stops[i] == *caret { i + 1 } else { i };
        self.stops.get(i).cloned()
    }

    /// The stop before a caret, going left.
    pub fn prev(&self, caret: &MathCaret) -> Option<MathCaret> {
        let i = self.index(caret)?;
        self.stops.get(i.checked_sub(1)?).cloned()
    }

    /// The start of the next slot after a caret, as Tab goes.
    pub fn next_slot(&self, caret: &MathCaret) -> Option<MathCaret> {
        let i = self.index(caret)?;
        self.stops[i + 1..]
            .iter()
            .find(|s| s.at == s.slot.start && s.slot != caret.slot)
            .cloned()
    }

    /// The start of the slot before a caret's, as Shift-Tab goes.
    pub fn prev_slot(&self, caret: &MathCaret) -> Option<MathCaret> {
        let i = self.index(caret)?;
        self.stops[..i]
            .iter()
            .rev()
            .find(|s| s.at == s.slot.start && s.slot != caret.slot)
            .cloned()
    }

    /// The caret just after the structure a caret's slot belongs to, in
    /// the slot around it, as the caret leaves a fraction or a script.
    pub fn exit(&self, caret: &MathCaret) -> Option<MathCaret> {
        let slot = &self.slots[self.slot_of(caret)?];
        let parent = &self.slots[slot.parent?];
        Some(MathCaret::new(parent.range.clone(), slot.structure.end))
    }

    /// The caret just before the structure a caret's slot belongs to.
    pub fn exit_before(&self, caret: &MathCaret) -> Option<MathCaret> {
        let slot = &self.slots[self.slot_of(caret)?];
        let parent = &self.slots[slot.parent?];
        Some(MathCaret::new(parent.range.clone(), slot.structure.start))
    }

    /// Where the caret goes up from a caret: from a denominator to the end
    /// of its numerator, from a subscript to its superscript, from a cell
    /// to the one above; else as its slot's structure goes up.
    pub fn up(&self, caret: &MathCaret) -> Option<MathCaret> {
        self.vertical(caret, true)
    }

    /// Where the caret goes down: from a numerator to the start of its
    /// denominator, from a superscript to its subscript, from a cell to the
    /// one below; else as its slot's structure goes down.
    pub fn down(&self, caret: &MathCaret) -> Option<MathCaret> {
        self.vertical(caret, false)
    }

    fn vertical(&self, caret: &MathCaret, up: bool) -> Option<MathCaret> {
        let mut index = self.slot_of(caret)?;
        loop {
            let slot = &self.slots[index];
            let sibling = |kind: SlotKind| {
                self.slots.iter().find(|s| {
                    s.parent == slot.parent && s.structure == slot.structure && s.kind == kind
                })
            };
            let target = match (slot.kind, up) {
                (SlotKind::Denominator, true) => sibling(SlotKind::Numerator),
                (SlotKind::Numerator, false) => sibling(SlotKind::Denominator),
                (SlotKind::Subscript, true) => sibling(SlotKind::Superscript),
                (SlotKind::Superscript, false) => sibling(SlotKind::Subscript),
                (SlotKind::Argument { row, column, .. }, _) => self.slots.iter().find(|s| {
                    s.parent == slot.parent
                        && s.structure == slot.structure
                        && matches!(s.kind, SlotKind::Argument { row: r, column: c, .. }
                            if c == column && Some(r) == if up { row.checked_sub(1) } else { Some(row + 1) })
                }),
                _ => None,
            };
            if let Some(target) = target {
                let at = if up {
                    target.range.end
                } else {
                    target.range.start
                };
                return Some(MathCaret::new(target.range.clone(), at));
            }
            index = slot.parent?;
        }
    }
}

/// A structure that [`Transaction::math_insert`] writes with empty slots,
/// or [`Transaction::math_wrap`] around a selection.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum Structure {
    /// A fraction, `()/()`.
    Fraction,
    /// A square root, `sqrt()`.
    Root,
    /// A bracketed group, `()`.
    Group,
    /// A call of a function of math with empty arguments: `vec()`,
    /// `abs()`, `root(, )`.
    Call {
        /// The function's name, as math writes it.
        name: EcoString,
        /// How many arguments, at least one.
        args: usize,
    },
    /// A matrix, `mat(, ; , )`.
    Matrix {
        /// Its rows, at least one.
        rows: usize,
        /// Its columns, at least one.
        columns: usize,
    },
    /// A quantity, `qty(, "")`: a call of the maths function `qty`, which
    /// a component in use declares (SPEC §8.4), with its positional
    /// parameters as its declaration gives them, the first in its first
    /// slot and each of text between quotes. Refused with
    /// [`EditError::UnknownElement`] where no component declares `qty`.
    Quantity,
}

/// The maths function a quantity calls, by its name alone: the core
/// names no component (D-1558-1), so whichever component in use declares
/// it answers.
const QUANTITY: &str = "qty";

/// The most arguments of a call, and rows or columns of a matrix, that an
/// insertion writes, so that a host cannot ask for a structure too large to
/// hold.
pub const MAX_CELLS: usize = 64;

impl Structure {
    /// The structure's source with `fill` in its first slot.
    fn source(&self, fill: &str) -> Result<EcoString, EditError> {
        let call = |name: &str, cells: Vec<Vec<&str>>| {
            let rows: Vec<String> = cells.iter().map(|r| r.join(", ")).collect();
            eco_format!("{name}({})", rows.join("; "))
        };
        let cells = |rows: usize, columns: usize| {
            let mut cells = vec![vec![""; columns]; rows];
            cells[0][0] = fill;
            cells
        };
        Ok(match self {
            Self::Fraction => eco_format!("({fill})/()"),
            Self::Root => eco_format!("sqrt({fill})"),
            Self::Group => eco_format!("({fill})"),
            Self::Call { name, args } => {
                if *args == 0 || !name.split('.').all(is_ident) {
                    return Err(EditError::UnknownElement(name.clone()));
                }
                if *args > MAX_CELLS {
                    return Err(EditError::InvalidValue {
                        field: name.clone(),
                        message: eco_format!("a call has {MAX_CELLS} arguments at most"),
                    });
                }
                call(name, cells(1, *args))
            }
            Self::Matrix { rows, columns } => {
                if *rows == 0 || *columns == 0 {
                    return Err(EditError::InvalidValue {
                        field: "mat".into(),
                        message: "a matrix has a row and a column at least".into(),
                    });
                }
                if *rows > MAX_CELLS || *columns > MAX_CELLS {
                    return Err(EditError::InvalidValue {
                        field: "mat".into(),
                        message: eco_format!("a matrix has {MAX_CELLS} rows and columns at most"),
                    });
                }
                call("mat", cells(*rows, *columns))
            }
            // Written from its declaration by `Transaction::source_of`.
            Self::Quantity => return Err(EditError::UnknownElement(QUANTITY.into())),
        })
    }

    /// The kind of node the structure is.
    fn kind(&self) -> SyntaxKind {
        match self {
            Self::Fraction => SyntaxKind::MathFrac,
            Self::Group => SyntaxKind::MathDelimited,
            _ => SyntaxKind::MathCall,
        }
    }
}

/// A script, for [`Transaction::math_attach`].
#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub enum Script {
    /// A superscript, `^`.
    Superscript,
    /// A subscript, `_`.
    Subscript,
}

/// What a placement may write in the bytes it adds.
#[derive(Copy, Clone)]
enum Expect {
    /// Text of math: names, numbers, symbols and spaces.
    Atoms,
    /// Only spaces.
    Spaces,
    /// One node of this kind, with spaces around it.
    Node(SyntaxKind),
    /// Anything that keeps the formula's structure outside it.
    Any,
}

/// The nodes of a formula's structure in order, each with its depth among
/// them and its range mapped past the cuts of an edit; a sequence's range,
/// which spaces at its edges move, is left out.
type Sig = Vec<(SyntaxKind, usize, usize, usize)>;

impl Transaction<'_> {
    /// The formula around byte `at`.
    fn formula(&self, at: usize) -> Result<Formula, EditError> {
        Formula::find(self.source().root(), at)
            .filter(|f| !f.tex)
            .ok_or(EditError::NotInMath(at))
    }

    /// A structure's source with `fill` in its first slot. A quantity is
    /// written from the declaration of `qty` that the schemas answer: its
    /// positional parameters in order, `fill` in the first, a parameter of
    /// text as `""` and any other empty.
    fn source_of(&self, structure: &Structure, fill: &str) -> Result<EcoString, EditError> {
        if !matches!(structure, Structure::Quantity) {
            return structure.source(fill);
        }
        let decl = self
            .schemas()
            .math_function(QUANTITY)
            .ok_or_else(|| EditError::UnknownElement(QUANTITY.into()))?;
        let mut args = Vec::new();
        for (i, param) in decl.positional().enumerate() {
            args.push(match (i, param.kind) {
                (0, _) => fill,
                (_, MathParamKind::Text) => "\"\"",
                _ => "",
            });
        }
        if args.is_empty() {
            args.push(fill);
        }
        Ok(eco_format!("{QUANTITY}({})", args.join(", ")))
    }

    /// The formula and slot a caret names.
    fn caret_slot(&self, caret: &MathCaret) -> Result<(Formula, Slot), EditError> {
        check_range(self.text(), &(caret.at..caret.at))?;
        let formula = self.formula(caret.at)?;
        let slot = formula
            .slot_of(caret)
            .ok_or(EditError::NotInMath(caret.at))?;
        let slot = formula.slots[slot].clone();
        Ok((formula, slot))
    }

    /// Puts a formula into markup at `at`: `$$`, or for a display `$  $`.
    /// Answers the caret in it.
    pub fn math_insert_formula(
        &mut self,
        at: usize,
        display: bool,
    ) -> Result<MathCaret, EditError> {
        check_range(self.text(), &(at..at))?;
        let text = if display { "$  $" } else { "$$" };
        let mut edits = Edits::new();
        edits.insert(at, text);
        self.edit_checked(edits)?;
        let placed = Formula::find(self.source().root(), at + 1)
            .filter(|f| f.range == (at..at + text.len()))
            .and_then(|f| f.start());
        match placed {
            Some(caret) => Ok(caret),
            None => {
                self.revert();
                Err(EditError::NotInMarkup(at))
            }
        }
    }

    /// Types text into a formula at a caret: names, numbers, symbols and
    /// spaces, which stay in the caret's slot. A space is added where the
    /// text would run into an item beside it (`t 2`, not the name `t2`),
    /// except between digits, which make one number (`1` then `0` is
    /// `10`). Text that would make structure (`/`, `^`, brackets) is
    /// refused with [`EditError::Unbalanced`]: the editor makes those with
    /// [`math_insert`](Self::math_insert) and its kin. In a slot of text,
    /// such as a quantity's unit, the text goes between the quotes,
    /// escaped where a string needs it. Answers the caret after the text.
    pub fn math_insert_text(
        &mut self,
        caret: &MathCaret,
        text: &str,
    ) -> Result<MathCaret, EditError> {
        if text.contains(['\n', '\r']) {
            return Err(EditError::LineBreakInText);
        }
        let (_, slot) = self.caret_slot(caret)?;
        if text.is_empty() {
            return Ok(caret.clone());
        }
        if let SlotKind::Text { .. } = slot.kind {
            let mut escaped = EcoString::new();
            for c in text.chars() {
                if c == '"' || c == '\\' {
                    escaped.push('\\');
                }
                escaped.push(c);
            }
            let mut edits = Edits::new();
            edits.insert(caret.at, escaped.as_str());
            self.edit_checked(edits)?;
            let n = escaped.len();
            return Ok(MathCaret::new(
                slot.range.start..slot.range.end + n,
                caret.at + n,
            ));
        }
        // A number is written as one word: `0.20e-6` in `qty(0.20e-6, "m")`,
        // and in a component's maths function where its parameter takes a
        // number.
        let number = match (slot.kind, slot.function.as_deref()) {
            // `num` is the core's own.
            (SlotKind::Argument { index: 0, .. }, Some("num")) => true,
            (SlotKind::Argument { index, .. }, Some(function)) => self
                .schemas()
                .math_function(function)
                .and_then(|decl| decl.positional().nth(index).map(|p| p.kind))
                .is_some_and(|kind| kind == MathParamKind::Number),
            _ => false,
        };
        let (gap, slot) = self.place(
            caret,
            caret.at..caret.at,
            text,
            Expect::Atoms,
            None,
            (!number, !number),
        )?;
        Ok(MathCaret::new(slot, gap.end))
    }

    /// Inserts a structure with empty slots at a caret: `()/()`,
    /// `sqrt()`, `mat(, ; , )`. Answers the caret in its first slot.
    pub fn math_insert(
        &mut self,
        caret: &MathCaret,
        structure: &Structure,
    ) -> Result<MathCaret, EditError> {
        self.caret_slot(caret)?;
        let source = self.source_of(structure, "")?;
        let (gap, _) = self.place(
            caret,
            caret.at..caret.at,
            &source,
            Expect::Node(structure.kind()),
            None,
            (true, true),
        )?;
        self.first_slot_in(gap)
    }

    /// Wraps the items of a caret's slot in `range` in a structure: the
    /// selection becomes a fraction's numerator (`(a b)/()`, without the
    /// parentheses for one item), a root's radicand, a group's inside or
    /// the first argument of a call. Answers the caret in the next empty
    /// slot, or after the selection where there is none.
    pub fn math_wrap(
        &mut self,
        caret: &MathCaret,
        range: Range<usize>,
        structure: &Structure,
    ) -> Result<MathCaret, EditError> {
        let (formula, slot) = self.caret_slot(caret)?;
        let (selection, count) = self.whole_items(&formula, &slot, &range)?;
        // One item needs no parentheses in a numerator.
        let source = if matches!(structure, Structure::Fraction) && count == 1 {
            eco_format!("{selection}/()")
        } else {
            self.source_of(structure, &selection)?
        };
        let (gap, _) = self.place(
            caret,
            range,
            &source,
            Expect::Node(structure.kind()),
            None,
            (true, true),
        )?;
        // The selection's own slot is the first; the caret goes to the
        // next empty one, else after the selection.
        let formula = self.formula(gap.start)?;
        let within = |s: &&Slot| gap.start <= s.structure.start && s.structure.end <= gap.end;
        // Only the new structure's own slots: an empty slot nested in the
        // selection (`x^()` wrapped as `x^()/()`) is not where the caret goes.
        let outer = formula
            .slots
            .iter()
            .filter(within)
            .map(|s| s.structure.clone())
            .max_by_key(|r| (r.len(), usize::MAX - r.start));
        let inside: Vec<&Slot> = formula
            .slots
            .iter()
            .filter(|s| Some(&s.structure) == outer.as_ref())
            .collect();
        if let Some(empty) = inside.iter().find(|s| s.range.is_empty()) {
            return Ok(MathCaret::new(empty.range.clone(), empty.range.start));
        }
        match inside.first() {
            Some(first) => Ok(MathCaret::new(first.range.clone(), first.range.end)),
            None => Err(EditError::Unbalanced),
        }
    }

    /// Attaches a script to the item that ends at a caret: `x` becomes
    /// `x^()`, and `x_1` becomes `x_1^()`. Where the item has that script
    /// already, the caret goes to its end. Answers the caret in the
    /// script. Fails with [`EditError::NoBase`] where no item ends at the
    /// caret.
    pub fn math_attach(
        &mut self,
        caret: &MathCaret,
        script: Script,
    ) -> Result<MathCaret, EditError> {
        let (formula, _) = self.caret_slot(caret)?;
        let index = formula.slot_of(caret).expect("the caret's slot");
        let base = formula.items[index]
            .iter()
            .find(|item| item.end == caret.at)
            .cloned()
            .ok_or(EditError::NoBase(caret.at))?;
        let kind = match script {
            Script::Superscript => SlotKind::Superscript,
            Script::Subscript => SlotKind::Subscript,
        };
        // A script the base has already.
        if let Some(existing) = formula
            .slots
            .iter()
            .find(|s| s.parent == Some(index) && s.structure == base && s.kind == kind)
        {
            return Ok(MathCaret::new(existing.range.clone(), existing.range.end));
        }
        let mark = match script {
            Script::Superscript => "^()",
            Script::Subscript => "_()",
        };
        // A base that is an attachment already grows; any other is
        // wrapped in a new one.
        let root = LinkedNode::new(self.source().root());
        let wrapped = (!has_node(&root, &base, SyntaxKind::MathAttach)).then(|| base.clone());
        let (gap, _) = self.place(
            caret,
            caret.at..caret.at,
            mark,
            Expect::Any,
            wrapped,
            (false, false),
        )?;
        let formula = self.formula(gap.start)?;
        let added = formula
            .slots
            .iter()
            .find(|s| s.kind == kind && s.range == (gap.end - 1..gap.end - 1))
            .ok_or(EditError::Unbalanced)?;
        Ok(MathCaret::new(added.range.clone(), added.range.start))
    }

    /// Takes away the structure a caret's slot belongs to, keeping what its
    /// slots hold (and an attachment's base) side by side in the slot
    /// around it: `(a)/(b)` becomes `a b`, `x^2` becomes `x 2`, an empty
    /// structure goes. Answers the caret where the structure started.
    pub fn math_unwrap(&mut self, caret: &MathCaret) -> Result<MathCaret, EditError> {
        let (formula, slot) = self.caret_slot(caret)?;
        let parent = slot.parent.ok_or(EditError::NotInMath(caret.at))?;
        let structure = slot.structure.clone();
        let text = self.text();
        let mut parts: Vec<&str> = Vec::new();
        // An attachment's base is kept first.
        let root = LinkedNode::new(self.source().root());
        if let Some(node) = node_at(&root, &structure)
            && node.kind() == SyntaxKind::MathAttach
            && let Some(base) = node.children().find(|c| !c.kind().is_trivia())
        {
            parts.push(&text[base.range()]);
        }
        for s in formula
            .slots
            .iter()
            .filter(|s| s.parent == Some(parent) && s.structure == structure)
        {
            let content = text[s.range.clone()].trim();
            if !content.is_empty() {
                parts.push(content);
            }
        }
        let replacement = parts.join(" ");
        let outer = MathCaret::new(formula.slots[parent].range.clone(), structure.start);
        let (gap, slot) = self.place(
            &outer,
            structure,
            &replacement,
            Expect::Any,
            None,
            (true, true),
        )?;
        Ok(MathCaret::new(slot, gap.start))
    }

    /// Deletes bytes of a caret's slot: whole items, or part of a name's
    /// or a number's text. A space stays where the items around the range
    /// would run together. Answers the caret where the range was.
    pub fn math_delete(
        &mut self,
        caret: &MathCaret,
        range: Range<usize>,
    ) -> Result<MathCaret, EditError> {
        let (formula, slot) = self.caret_slot(caret)?;
        check_range(self.text(), &range)?;
        if range.start < slot.range.start || range.end > slot.range.end {
            return Err(EditError::NotInMath(range.start));
        }
        if range.is_empty() {
            return Ok(MathCaret::new(slot.range, range.start));
        }
        if let SlotKind::Text { .. } = slot.kind {
            let mut edits = Edits::new();
            edits.delete(range.clone());
            self.edit_checked(edits)?;
            let n = range.len();
            return Ok(MathCaret::new(
                slot.range.start..slot.range.end - n,
                range.start,
            ));
        }
        // An item the range cuts into must be text, which may lose part of
        // itself; a structure goes whole or not at all.
        let index = formula.slot_of(caret).expect("the caret's slot");
        let root = LinkedNode::new(self.source().root());
        for item in &formula.items[index] {
            let cut = item.start < range.end && range.start < item.end;
            let whole = range.start <= item.start && item.end <= range.end;
            if cut && !whole {
                let leaf = node_at(&root, item);
                if !leaf.is_some_and(|l| l.children().len() == 0) {
                    return Err(EditError::Unbalanced);
                }
            }
        }
        let start = MathCaret::new(slot.range.clone(), range.start);
        let (gap, slot) = self.place(&start, range, "", Expect::Spaces, None, (false, false))?;
        Ok(MathCaret::new(slot, gap.start))
    }

    /// Takes away the parentheses around a caret's slot where the formula
    /// reads the same without them: `(2)` in `1/(2)` or `x^(2)`, but not
    /// `(2 L)` in `v/(2 L)` nor an empty slot's. An editor calls it as the
    /// caret leaves a slot it filled. Answers the caret in the slot as it
    /// is after; a slot that keeps its parentheses is left as it was.
    pub fn math_tidy(&mut self, caret: &MathCaret) -> Result<MathCaret, EditError> {
        let (formula, slot) = self.caret_slot(caret)?;
        if !slot.parenthesised || !slot.kind.is_operand() || slot.range.is_empty() {
            return Ok(caret.clone());
        }
        let open = slot.range.start - 1..slot.range.start;
        let close = slot.range.end..slot.range.end + 1;
        let root = LinkedNode::new(self.source().root());
        let equation = node_at(&root, &formula.range).ok_or(EditError::NotInMath(caret.at))?;
        // Before, without the parentheses and the sequence around them,
        // and without the content's own sequence where it is one item.
        let wrapper = open.start..close.end;
        let inner = formula
            .slot_of(caret)
            .map(|i| formula.items[i].len())
            .unwrap_or(0);
        let before = signature(&equation, &[open.clone(), close.clone()], &mut |n| {
            let r = n.range();
            (n.kind() == SyntaxKind::Math && r == wrapper && inner == 1)
                || (n.kind() == SyntaxKind::LeftParen && r == open)
                || (n.kind() == SyntaxKind::RightParen && r == close)
        });
        let errors_before = errors(equation.get());
        let mut edits = Edits::new();
        edits.delete(open.clone());
        edits.delete(close.clone());
        self.edit(edits)?;
        let range = formula.range.start..formula.range.end - 2;
        let root = LinkedNode::new(self.source().root());
        let same = node_at(&root, &range).is_some_and(|equation| {
            errors(equation.get()) <= errors_before
                && signature(&equation, &[], &mut |_| false) == before
        });
        let tidied = MathCaret::new(slot.range.start - 1..slot.range.end - 1, caret.at - 1);
        if same
            && self
                .formula(tidied.at)
                .is_ok_and(|f| f.slot_of(&tidied).is_some())
        {
            Ok(tidied)
        } else {
            self.revert();
            Ok(caret.clone())
        }
    }

    /// Starts a new line of the formula at a caret in its top level: ` \ `.
    /// Answers the caret at the start of the new line.
    pub fn math_line_break(&mut self, caret: &MathCaret) -> Result<MathCaret, EditError> {
        let (_, slot) = self.caret_slot(caret)?;
        if slot.kind != SlotKind::Formula {
            return Err(EditError::NotInMath(caret.at));
        }
        // ` \ `, with the spaces the text around it lacks; in a display,
        // the next line starts on a line of its own, its items under the
        // first line's.
        let (formula, _) = self.caret_slot(caret)?;
        let text = self.text();
        let pre = if text[..caret.at].ends_with([' ', '\n']) {
            ""
        } else {
            " "
        };
        let line_start = text[..formula.range.start].rfind('\n').map_or(0, |i| i + 1);
        let indent: String = text[line_start..formula.range.start]
            .chars()
            .map(|c| if c == '\t' { '\t' } else { ' ' })
            .collect();
        let rest = text[caret.at..].trim_start_matches([' ', '\t']);
        let (post, cut_end) = if formula.display {
            // The spaces after the caret give way to the new line's, but
            // the one before the closing dollar stays.
            let cut_end = if rest.starts_with('$') {
                caret.at
            } else {
                caret.at + (text[caret.at..].len() - rest.len())
            };
            (eco_format!("\n{indent}  "), cut_end)
        } else if text[caret.at..].starts_with([' ', '\n']) {
            (EcoString::new(), caret.at)
        } else {
            (" ".into(), caret.at)
        };
        let mark = eco_format!("{pre}\\{post}");
        let (gap, slot) = self.place(
            caret,
            caret.at..cut_end,
            &mark,
            Expect::Node(SyntaxKind::Linebreak),
            None,
            (false, false),
        )?;
        Ok(MathCaret::new(slot, gap.end))
    }

    /// Puts an alignment point, `&`, at a caret in the formula's top
    /// level. Answers the caret after it.
    pub fn math_align_point(&mut self, caret: &MathCaret) -> Result<MathCaret, EditError> {
        let (_, slot) = self.caret_slot(caret)?;
        if slot.kind != SlotKind::Formula {
            return Err(EditError::NotInMath(caret.at));
        }
        let (gap, slot) = self.place(
            caret,
            caret.at..caret.at,
            "&",
            Expect::Node(SyntaxKind::MathAlignPoint),
            None,
            (true, false),
        )?;
        Ok(MathCaret::new(slot, gap.end))
    }

    /// Sets the label of a line of the formula at byte `at`, `<eq:v>`
    /// after the line's items, replacing the label it has; `None` removes
    /// it with the space before it. Lines count from 0.
    pub fn math_set_label(
        &mut self,
        at: usize,
        line: usize,
        label: Option<&str>,
    ) -> Result<(), EditError> {
        let formula = self.formula(at)?;
        let Some(math_line) = formula.lines.get(line) else {
            return Err(EditError::InvalidValue {
                field: "label".into(),
                message: eco_format!("the formula has no line {line}"),
            });
        };
        if let Some(name) = label
            && !is_valid_label_literal_id(name)
        {
            return Err(EditError::InvalidValue {
                field: "label".into(),
                message: eco_format!("`{name}` is not a label"),
            });
        }
        let mut edits = Edits::new();
        match (&math_line.label, label) {
            (Some(old), Some(name)) => edits.replace(old.clone(), eco_format!("<{name}>")),
            (Some(old), None) => {
                let text = self.text();
                let start = text[..old.start].trim_end_matches([' ', '\t']).len();
                let start = if start < math_line.range.end {
                    old.start
                } else {
                    start
                };
                edits.delete(start..old.end);
            }
            (None, Some(name)) => {
                edits.insert(math_line.range.end, eco_format!(" <{name}>"));
            }
            (None, None) => return Ok(()),
        }
        self.edit_checked(edits)?;
        let labelled = self.formula(at).is_ok_and(|f| {
            f.lines.get(line).is_some_and(|l| {
                l.label
                    .as_ref()
                    .map(|r| &self.text()[r.start + 1..r.end - 1])
                    == label
            })
        });
        if !labelled {
            self.revert();
            return Err(EditError::Unbalanced);
        }
        Ok(())
    }

    /// The text of the items of a slot in `range`, which must start and
    /// end at the edges of items, with how many items it holds.
    fn whole_items(
        &self,
        formula: &Formula,
        slot: &Slot,
        range: &Range<usize>,
    ) -> Result<(EcoString, usize), EditError> {
        let index = formula
            .slots
            .iter()
            .position(|s| s == slot)
            .expect("a slot of the formula");
        let items = &formula.items[index];
        let starts = items.iter().any(|i| i.start == range.start);
        let ends = items.iter().any(|i| i.end == range.end);
        if range.is_empty() || !starts || !ends {
            return Err(EditError::Unbalanced);
        }
        let count = items
            .iter()
            .filter(|i| range.start <= i.start && i.end <= range.end)
            .count();
        Ok((self.text()[range.clone()].into(), count))
    }

    /// The caret in the first slot inside `gap`, at its start.
    fn first_slot_in(&self, gap: Range<usize>) -> Result<MathCaret, EditError> {
        let formula = self.formula(gap.start.max(1))?;
        formula
            .slots
            .iter()
            .find(|s| {
                gap.start <= s.structure.start
                    && s.structure.end <= gap.end
                    && s.kind != SlotKind::Formula
            })
            .map(|s| MathCaret::new(s.range.clone(), s.range.start))
            .ok_or(EditError::Unbalanced)
    }

    /// Replaces `cut`, in the slot a caret names, with `text`, with a space
    /// before or after it where the items beside would otherwise run into
    /// it, and checks that the formula outside keeps its structure, that
    /// what was written is what `expect` allows, and that it lands in the
    /// caret's slot. Where it would not, an operand slot gets parentheses
    /// first and it is tried again. `base` is an item that a script
    /// written right after it takes as its base.
    ///
    /// Answers the bytes written, spaces left out, and the slot's range.
    fn place(
        &mut self,
        caret: &MathCaret,
        cut: Range<usize>,
        text: &str,
        expect: Expect,
        base: Option<Range<usize>>,
        spacing: (bool, bool),
    ) -> Result<(Range<usize>, Range<usize>), EditError> {
        let (_, slot) = self.caret_slot(caret)?;
        for parenthesise in [false, true] {
            let mut slot = slot.clone();
            let mut cut = cut.clone();
            let mut base = base.clone();
            if parenthesise {
                if !slot.kind.is_operand() || slot.parenthesised || base.is_some() {
                    break;
                }
                let mut edits = Edits::new();
                edits.insert(slot.range.start, "(");
                edits.insert(slot.range.end, ")");
                self.edit(edits)?;
                slot.range = slot.range.start + 1..slot.range.end + 1;
                cut = cut.start + 1..cut.end + 1;
                base = base.map(|b| b.start + 1..b.end + 1);
            }
            let text_before = self.text();
            let glued_before = cut.start > slot.range.start
                && !text_before[..cut.start].ends_with([' ', '\t', '\n']);
            let glued_after =
                cut.end < slot.range.end && !text_before[cut.end..].starts_with([' ', '\t', '\n']);
            // A space is preferred between items, as people write math,
            // but not inside a number, inside brackets at their edges, or
            // after a sign that starts its slot (`-7`).
            let prev = text_before[..cut.start].chars().next_back();
            let next = text_before[cut.end..].chars().next();
            let (first, last) = (text.chars().next(), text.chars().next_back());
            let sign_first = prev.is_some_and(|c| "-+−±∓".contains(c))
                && text_before[slot.range.start..cut.start]
                    .trim()
                    .chars()
                    .count()
                    == 1;
            let prefer_pre = spacing.0
                && glued_before
                && !text.is_empty()
                && !joins(prev, first)
                && !prev.is_some_and(|c| "([{&".contains(c))
                && !sign_first;
            let prefer_post = spacing.1
                && glued_after
                && !text.is_empty()
                && !joins(last, next)
                && !next.is_some_and(|c| ")]}".contains(c));
            let mut candidates: Vec<(bool, bool)> = vec![(prefer_pre, prefer_post)];
            let options: &[(bool, bool)] = if text.is_empty() {
                &[(false, false), (true, false)]
            } else {
                &[(false, false), (true, false), (false, true), (true, true)]
            };
            for &(pre, post) in options {
                if (pre && !glued_before)
                    || (post && !glued_after)
                    || candidates.contains(&(pre, post))
                {
                    continue;
                }
                if text.is_empty() && pre && !glued_after {
                    continue;
                }
                candidates.push((pre, post));
            }
            for (pre, post) in candidates {
                let written = eco_format!(
                    "{}{text}{}",
                    if pre { " " } else { "" },
                    if post { " " } else { "" }
                );
                if let Some(found) = self.try_place(&slot, &cut, &written, expect, base.clone()) {
                    let start = cut.start + usize::from(pre);
                    let gap = start..start + text.len();
                    return Ok((gap, found));
                }
            }
            if parenthesise {
                self.revert();
            }
        }
        Err(EditError::Unbalanced)
    }

    /// One try of [`place`](Self::place): makes the edit, keeps it and
    /// answers the slot's new range where it holds, else takes it back.
    fn try_place(
        &mut self,
        slot: &Slot,
        cut: &Range<usize>,
        written: &str,
        expect: Expect,
        base: Option<Range<usize>>,
    ) -> Option<Range<usize>> {
        let formula = self.formula(cut.start.max(slot.range.start)).ok()?;
        let root = LinkedNode::new(self.source().root());
        let equation = node_at(&root, &formula.range)?;
        let before = signature(&equation, std::slice::from_ref(cut), &mut |_| false);
        let errors_before = errors(equation.get());
        // Leaves the cut goes into in part, which may lose part of their
        // text.
        let partial: Vec<Range<usize>> = leaves(&equation)
            .into_iter()
            .filter(|r| {
                (r.start < cut.start && cut.start < r.end) || (r.start < cut.end && cut.end < r.end)
            })
            .collect();
        let mut edits = Edits::new();
        edits.replace(cut.clone(), written);
        self.edit(edits).ok()?;
        let gap = cut.start..cut.start + written.len();
        let grown = formula.range.start..formula.range.end + written.len() - cut.len();
        let ok = (|| {
            let root = LinkedNode::new(self.source().root());
            let equation = node_at(&root, &grown)?;
            if errors(equation.get()) > errors_before {
                return None;
            }
            // What was written, and the structure outside it.
            let mut inside = Vec::new();
            // The base of a new script is wrapped in an attachment that
            // starts before what was written.
            let wrapper = base.as_ref().map(|b| b.start..gap.end);
            let after = signature_with(
                &equation,
                std::slice::from_ref(&gap),
                &mut |n| n.kind() == SyntaxKind::MathAttach && Some(n.range()) == wrapper,
                &mut inside,
            );
            if after != before {
                return None;
            }
            let written_ok = match expect {
                Expect::Atoms => inside.iter().all(|(kind, leaf)| {
                    *leaf
                        && matches!(
                            kind,
                            SyntaxKind::MathText
                                | SyntaxKind::MathIdent
                                | SyntaxKind::MathShorthand
                                | SyntaxKind::Escape
                                | SyntaxKind::Space
                        )
                }),
                Expect::Spaces => inside.iter().all(|(kind, _)| *kind == SyntaxKind::Space),
                Expect::Node(kind) => {
                    let tops: Vec<_> = top_nodes(&equation, &gap)
                        .into_iter()
                        .filter(|k| *k != SyntaxKind::Space)
                        .collect();
                    tops == [kind]
                }
                Expect::Any => true,
            };
            if !written_ok {
                return None;
            }
            // A leaf that runs over an edge of what was written: only
            // digits run together, and a leaf the cut went into may lose
            // part of its text.
            for (range, text, kind) in leaf_texts(&equation) {
                let over = (range.start < gap.start && gap.start < range.end)
                    || (range.start < gap.end && gap.end < range.end);
                if over && kind != SyntaxKind::Space {
                    let numeric = kind == SyntaxKind::MathText && is_number(&text);
                    let partly_cut = partial.len() == 1 && written.trim().is_empty();
                    if !numeric && !partly_cut {
                        return None;
                    }
                }
            }
            // It lands in the caret's slot, grown by what was written.
            let found = self.formula(gap.start.max(grown.start + 1)).ok()?;
            // Spaces at its end may fall out of it.
            let end = slot.range.end + written.len() - cut.len();
            let text = self.text();
            found
                .slots
                .iter()
                .find(|s| {
                    s.kind == slot.kind
                        && s.range.start == slot.range.start
                        && s.range.end <= end
                        && text[s.range.end..end].trim().is_empty()
                        && s.range.end
                            >= text[..cut.start + written.trim_end().len()]
                                .trim_end()
                                .len()
                })
                .map(|s| s.range.clone())
        })();
        if ok.is_none() {
            self.revert();
        }
        ok
    }
}

/// Whether a node is whitespace.
fn is_space(node: &LinkedNode<'_>) -> bool {
    node.kind() == SyntaxKind::Space
}

/// The node of exactly a range, the outermost where several have it.
fn node_at<'a>(root: &LinkedNode<'a>, range: &Range<usize>) -> Option<LinkedNode<'a>> {
    let mut node = root.clone();
    'down: loop {
        if node.range() == *range {
            return Some(node);
        }
        for child in node.children() {
            let r = child.range();
            if r.start <= range.start && range.end <= r.end && !(r.is_empty() && !range.is_empty())
            {
                node = child;
                continue 'down;
            }
        }
        return None;
    }
}

/// Whether a node of a kind has exactly a range.
fn has_node(node: &LinkedNode<'_>, range: &Range<usize>, kind: SyntaxKind) -> bool {
    let r = node.range();
    (r == *range && node.kind() == kind)
        || (r.start <= range.start
            && range.end <= r.end
            && node.children().any(|c| has_node(&c, range, kind)))
}

/// Maps an offset of a text past cuts of it: the bytes of each cut
/// before it go, and an offset inside a cut goes to its start.
fn map(at: usize, cuts: &[Range<usize>]) -> usize {
    let mut shift = 0;
    for cut in cuts {
        if at >= cut.end {
            shift += cut.len();
        } else if at > cut.start {
            return cut.start - shift;
        }
    }
    at - shift
}

/// The structure of an equation: every node but spaces, the rows of slots
/// and those `skip` leaves out, with its range mapped past `cuts`, in
/// order, those wholly inside a cut left out. Numbers are left out too,
/// since digits typed beside a number join it (`1` and `0` make one `10`).
fn signature(
    node: &LinkedNode<'_>,
    cuts: &[Range<usize>],
    skip: &mut dyn FnMut(&LinkedNode<'_>) -> bool,
) -> Sig {
    signature_with(node, cuts, skip, &mut Vec::new())
}

/// [`signature`], with the kinds of the nodes inside a cut, and whether
/// each is a leaf, in `inside`.
fn signature_with(
    node: &LinkedNode<'_>,
    cuts: &[Range<usize>],
    skip: &mut dyn FnMut(&LinkedNode<'_>) -> bool,
    inside: &mut Vec<(SyntaxKind, bool)>,
) -> Sig {
    let mut out = Vec::new();
    walk(node, cuts, skip, inside, 0, &mut out);
    out
}

fn walk(
    node: &LinkedNode<'_>,
    cuts: &[Range<usize>],
    skip: &mut dyn FnMut(&LinkedNode<'_>) -> bool,
    inside: &mut Vec<(SyntaxKind, bool)>,
    depth: usize,
    out: &mut Sig,
) {
    let r = node.range();
    let kind = node.kind();
    let within = cuts.iter().any(|c| {
        !c.is_empty()
            && c.start <= r.start
            && r.end <= c.end
            && !(r.is_empty() && (r.start == c.start || r.start == c.end))
    });
    let leaf = node.get().children().len() == 0;
    let number = kind == SyntaxKind::MathText && is_number(node.get().leaf_text());
    let mut below = depth;
    if is_row(node) {
        // A slot's row: its extent moves with the spaces at its edges, and
        // it comes and goes as a slot holds one item or several.
    } else if within {
        inside.push((kind, leaf));
    } else if kind != SyntaxKind::Space && !number && !skip(node) {
        let (start, end) = if kind == SyntaxKind::Math {
            (0, 0)
        } else {
            (map(r.start, cuts), map(r.end, cuts))
        };
        out.push((kind, depth, start, end));
        below += 1;
    }
    for child in node.children() {
        walk(&child, cuts, skip, inside, below, out);
    }
}

/// Whether math text is a number, or part of one: digits and points.
fn is_number(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_digit() || c == '.')
}

/// Whether two characters written side by side make one number.
fn joins(a: Option<char>, b: Option<char>) -> bool {
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit() || c == '.');
    digit(a) && digit(b)
}

/// Whether a node is the row of a slot: the sequence of a formula, of a
/// call's argument, of a bracketed group, or inside an operand's
/// parentheses.
fn is_row(node: &LinkedNode<'_>) -> bool {
    if node.kind() != SyntaxKind::Math {
        return false;
    }
    let Some(parent) = node.parent() else {
        return false;
    };
    match parent.kind() {
        SyntaxKind::Equation | SyntaxKind::MathArgs | SyntaxKind::MathDelimited => true,
        SyntaxKind::Math => parent
            .children()
            .next()
            .is_some_and(|c| c.kind() == SyntaxKind::LeftParen),
        _ => false,
    }
}

/// The kinds of the outermost nodes wholly inside `gap`.
fn top_nodes(node: &LinkedNode<'_>, gap: &Range<usize>) -> Vec<SyntaxKind> {
    let r = node.range();
    if !r.is_empty() && gap.start <= r.start && r.end <= gap.end && node.kind() != SyntaxKind::Math
    {
        return vec![node.kind()];
    }
    if r.end <= gap.start || r.start >= gap.end {
        return Vec::new();
    }
    node.children().flat_map(|c| top_nodes(&c, gap)).collect()
}

/// The ranges of the leaves of a node.
fn leaves(node: &LinkedNode<'_>) -> Vec<Range<usize>> {
    leaf_texts(node).into_iter().map(|(r, _, _)| r).collect()
}

/// The leaves of a node with their text and kind.
fn leaf_texts(node: &LinkedNode<'_>) -> Vec<(Range<usize>, EcoString, SyntaxKind)> {
    let mut out = Vec::new();
    fn go(node: &LinkedNode<'_>, out: &mut Vec<(Range<usize>, EcoString, SyntaxKind)>) {
        if node.get().children().len() == 0 {
            out.push((node.range(), node.get().leaf_text().clone(), node.kind()));
        }
        for child in node.children() {
            go(&child, out);
        }
    }
    go(node, &mut out);
    out
}
