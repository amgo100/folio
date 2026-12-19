// @folio/math-editor: the structural math editor of Folio's editor (SPEC
// §12.4, "Editing objects": Math), headless. A formula is read as slots
// (numerators, scripts, a call's arguments) and caret stops by the core;
// keys become structural operations that write clean native math, with a
// toggle to inline source editing.

export type {
  ByteRange,
  EditEvent,
  MathCaret,
  MathEdit,
  MathFormula,
  MathLine,
  MathOp,
  MathSlot,
  MathStructure,
  Replacement,
  SlotKind,
} from "./types.ts";
export { addonMathCore } from "./core.ts";
export type { AddonEditor, MathCore } from "./core.ts";
export { down, exit, exitBefore, next, nextSlot, prev, prevSlot, sameCaret, slotOf, stopAt, up } from "./navigate.ts";
export { mathCaretAt, mathHit } from "./caret.ts";
export type { CaretMapData, DrawnCaret } from "./caret.ts";
export { applyChanges, mapOffset, MathEditor } from "./editor.ts";
export type { MathEditorState, MathMode, Modifiers } from "./editor.ts";
export { describeCaret, slotName } from "./speech.ts";
