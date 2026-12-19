// Moving the caret through a formula's structure, from the slots and stops
// the core reads (`folio_edit::math::Formula`, which these functions follow
// move for move, so an editor moves the caret at each key without asking
// the core).

import type { MathCaret, MathFormula, MathSlot } from "./types.ts";

/** Whether two carets are the same place. */
export function sameCaret(a: MathCaret, b: MathCaret): boolean {
  return a.at === b.at && a.slot.start === b.slot.start && a.slot.end === b.slot.end;
}

/** The index of the slot a caret names, or -1. */
export function slotOf(formula: MathFormula, caret: MathCaret): number {
  return formula.slots.findIndex(
    (s) =>
      s.range.start === caret.slot.start &&
      s.range.end === caret.slot.end &&
      s.range.start <= caret.at &&
      caret.at <= s.range.end,
  );
}

/** The index of a caret among the stops, or of the stop it would stand beside; -1 where its slot is not the formula's. */
function index(formula: MathFormula, caret: MathCaret): number {
  const exact = formula.stops.findIndex((s) => sameCaret(s, caret));
  if (exact >= 0) return exact;
  const slot = slotOf(formula, caret);
  if (slot < 0) return -1;
  const range = formula.slots[slot]!.range;
  return formula.stops.findIndex(
    (s) => s.slot.start === range.start && s.slot.end === range.end && s.at >= caret.at,
  );
}

/** The stop after a caret, going right: into a structure's slots in the order they are written and out of its last. */
export function next(formula: MathFormula, caret: MathCaret): MathCaret | null {
  const i = index(formula, caret);
  if (i < 0) return null;
  const j = sameCaret(formula.stops[i]!, caret) ? i + 1 : i;
  return formula.stops[j] ?? null;
}

/** The stop before a caret, going left. */
export function prev(formula: MathFormula, caret: MathCaret): MathCaret | null {
  const i = index(formula, caret);
  return i > 0 ? formula.stops[i - 1]! : null;
}

const isSlotStart = (s: MathCaret, caret: MathCaret) =>
  s.at === s.slot.start && (s.slot.start !== caret.slot.start || s.slot.end !== caret.slot.end);

/** The start of the next slot after a caret, as Tab goes. */
export function nextSlot(formula: MathFormula, caret: MathCaret): MathCaret | null {
  const i = index(formula, caret);
  if (i < 0) return null;
  return formula.stops.slice(i + 1).find((s) => isSlotStart(s, caret)) ?? null;
}

/** The start of the slot before a caret's, as Shift-Tab goes. */
export function prevSlot(formula: MathFormula, caret: MathCaret): MathCaret | null {
  const i = index(formula, caret);
  if (i < 0) return null;
  return formula.stops.slice(0, i).reverse().find((s) => isSlotStart(s, caret)) ?? null;
}

/** The caret just after the structure of a caret's slot, in the slot around it. */
export function exit(formula: MathFormula, caret: MathCaret): MathCaret | null {
  const slot = formula.slots[slotOf(formula, caret)];
  if (!slot || slot.parent === null) return null;
  const parent = formula.slots[slot.parent]!;
  return { slot: parent.range, at: slot.structure.end };
}

/** The caret just before the structure of a caret's slot. */
export function exitBefore(formula: MathFormula, caret: MathCaret): MathCaret | null {
  const slot = formula.slots[slotOf(formula, caret)];
  if (!slot || slot.parent === null) return null;
  const parent = formula.slots[slot.parent]!;
  return { slot: parent.range, at: slot.structure.start };
}

/** Up from a denominator to the end of its numerator, from a subscript to its superscript, from a cell to the one above; else as the structure around goes. */
export function up(formula: MathFormula, caret: MathCaret): MathCaret | null {
  return vertical(formula, caret, true);
}

/** Down from a numerator to the start of its denominator, from a superscript to its subscript, from a cell to the one below. */
export function down(formula: MathFormula, caret: MathCaret): MathCaret | null {
  return vertical(formula, caret, false);
}

function vertical(formula: MathFormula, caret: MathCaret, upward: boolean): MathCaret | null {
  let i = slotOf(formula, caret);
  while (i >= 0) {
    const slot = formula.slots[i]!;
    const sibling = (type: string, test: (s: MathSlot) => boolean = () => true) =>
      formula.slots.find(
        (s) =>
          s.parent === slot.parent &&
          s.structure.start === slot.structure.start &&
          s.structure.end === slot.structure.end &&
          s.kind.type === type &&
          test(s),
      );
    let target: MathSlot | undefined;
    const kind = slot.kind;
    if (kind.type === "denominator" && upward) target = sibling("numerator");
    else if (kind.type === "numerator" && !upward) target = sibling("denominator");
    else if (kind.type === "subscript" && upward) target = sibling("superscript");
    else if (kind.type === "superscript" && !upward) target = sibling("subscript");
    else if (kind.type === "argument") {
      const row = upward ? kind.row - 1 : kind.row + 1;
      target = sibling("argument", (s) => s.kind.type === "argument" && s.kind.row === row && s.kind.column === kind.column);
    }
    if (target) return { slot: target.range, at: upward ? target.range.end : target.range.start };
    if (slot.parent === null) return null;
    i = slot.parent;
  }
  return null;
}

/** The stop at an offset, the deepest where several stand there: a click's place. */
export function stopAt(formula: MathFormula, at: number): MathCaret | null {
  let best: MathCaret | null = null;
  let depth = -1;
  for (const s of formula.stops) {
    if (s.at !== at) continue;
    const d = formula.slots[slotOf(formula, s)]?.depth ?? 0;
    if (d > depth) {
      best = s;
      depth = d;
    }
  }
  return best;
}
