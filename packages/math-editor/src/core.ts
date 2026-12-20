// What the structural math editor needs of a Folio core: the text of the
// buffer it edits, the formula around an offset, structural operations and
// source edits as transactions. `addonMathCore` makes one from
// `folio-node`'s `Project` and `Editor` (API 0.2.13); a host whose core is
// in another process forwards the same four calls.

import type { ByteRange, EditEvent, MathEdit, MathFormula, MathOp } from "./types.ts";

/** A Folio core as the math editor uses it. Calls may answer at once or as promises. */
export interface MathCore {
  /** The text of an open buffer. */
  text(path: string): string | Promise<string>;
  /** The formula around byte `at`, or null. */
  formula(path: string, at: number): MathFormula | null | Promise<MathFormula | null>;
  /** One structural operation as a transaction, merged into the last step of `group` if given. */
  edit(path: string, label: string, op: MathOp, group?: number): MathEdit | Promise<MathEdit>;
  /** Replaces source bytes as the source pane types: inline source editing of a formula. */
  editSource(path: string, label: string, range: ByteRange, text: string, group?: number): EditEvent | Promise<EditEvent>;
}

/** The parts of `folio-node`'s `Editor` the math editor calls. */
export interface AddonEditor {
  text(path: string): string;
  /** `project` names each argument of a component's maths function by its parameter (API 0.2.49). */
  mathFormula(path: string, at: number, project?: unknown): unknown;
  mathEdit(project: unknown, path: string, label: string, op: unknown, group?: number | null): unknown;
  transact(project: unknown, path: string, label: string, ops: unknown, group?: number | null): unknown;
}

/** A core on `folio-node`'s addon: `project` is the `Project` the editor's buffers are open on. */
export function addonMathCore(project: unknown, editor: AddonEditor): MathCore {
  return {
    text: (path) => editor.text(path),
    formula: (path, at) => editor.mathFormula(path, at, project) as MathFormula | null,
    edit: (path, label, op, group) => editor.mathEdit(project, path, label, op, group ?? null) as MathEdit,
    editSource: (path, label, range, text, group) =>
      editor.transact(project, path, label, [{ op: "editSource", range, text }], group ?? null) as EditEvent,
  };
}
