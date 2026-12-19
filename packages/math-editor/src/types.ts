// The shapes `folio-node`'s `Editor.mathFormula` and `Editor.mathEdit`
// answer and take (API 0.2.12, SPEC §12.4, #155). Offsets are bytes of the
// source's UTF-8 text.

/** Bytes of a source. */
export interface ByteRange { start: number; end: number }

/**
 * Where the caret stands in a formula: an offset in a slot, which the
 * slot's content range names, since one offset may be in two slots
 * (before the `1` of `1/2` is both the numerator's start and the place
 * before the fraction).
 */
export interface MathCaret { slot: ByteRange; at: number }

/** What a slot is. */
export type SlotKind =
  | { type: "formula" }
  | { type: "numerator" }
  | { type: "denominator" }
  | { type: "superscript" }
  | { type: "subscript" }
  | { type: "radicand" }
  | { type: "group" }
  | { type: "argument"; index: number; row: number; column: number }
  | { type: "text"; index: number }
  | { type: "other" };

/** A place in a formula where a row of math is written. */
export interface MathSlot {
  kind: SlotKind;
  /** Its content: inside its parentheses where it has them, empty where it is empty. */
  range: ByteRange;
  /** Whether parentheses that the formula leaves out stand around it: `(2 L)` in `v/(2 L)`. */
  parenthesised: boolean;
  /** The slot it stands in, an index into `slots`; null for the formula itself. */
  parent: number | null;
  /** The structure it belongs to: the fraction, attachment, call or group. */
  structure: ByteRange;
  depth: number;
  /** For an argument, the function called: `qty`, `mat`. */
  function: string | null;
}

/** A line of a formula, with its label's bytes. */
export interface MathLine { range: ByteRange; label: ByteRange | null }

/** A formula read as slots and caret stops (`Editor.mathFormula`). */
export interface MathFormula {
  /** The equation's bytes, dollars included. */
  range: ByteRange;
  /** Written in LaTeX (`$:tex ..$`): no slots; edited as source. */
  tex: boolean;
  display: boolean;
  /** In the order their content starts, the formula's own first. */
  slots: MathSlot[];
  /** In the order the caret meets them going right. */
  stops: MathCaret[];
  lines: MathLine[];
}

/** A structure with empty slots. */
export type MathStructure =
  | { kind: "fraction" }
  | { kind: "root" }
  | { kind: "group" }
  | { kind: "quantity" }
  | { kind: "call"; name: string; args: number }
  | { kind: "matrix"; rows: number; columns: number };

/** One structural operation (`Editor.mathEdit`). */
export type MathOp =
  | { op: "insertFormula"; at: number; display?: boolean }
  | { op: "insertText"; caret: MathCaret; text: string }
  | { op: "insert"; caret: MathCaret; structure: MathStructure }
  | { op: "attach"; caret: MathCaret; script: "superscript" | "subscript" }
  | { op: "wrap"; caret: MathCaret; range: ByteRange; structure: MathStructure }
  | { op: "unwrap"; caret: MathCaret }
  | { op: "delete"; caret: MathCaret; range: ByteRange }
  | { op: "tidy"; caret: MathCaret }
  | { op: "lineBreak"; caret: MathCaret }
  | { op: "alignPoint"; caret: MathCaret }
  | { op: "setLabel"; at: number; line: number; label: string | null };

/** One replacement of an edit, in the text before it. */
export interface Replacement { start: number; end: number; text: string }

/** What a call that changed a buffer did (`folio-node`'s `EditEvent`). */
export interface EditEvent {
  path: string;
  /** The edits made, in order, each replacements on the text the one before left. */
  changes: Replacement[][];
  state: { revision: number; modified: boolean; undoLabel: string | null; redoLabel: string | null };
}

/** What a structural operation did: the editing event and the caret after it. */
export interface MathEdit { event: EditEvent; caret: MathCaret | null }
