// What a screen reader says of the maths editor's caret (SPEC §12.4,
// "Accessibility and platforms"; #155, #164): the slot the caret stands in,
// by what it is in the formula's structure, and where in it, so that a
// teacher who cannot see the pages hears "in the denominator, after 2" as
// the caret moves. The formula itself is spoken by the core
// (`Project.formulaSpeech`, `folio_math::speech`), from the build, which
// a front end asks after the pages are laid out again.

import { slotOf } from "./navigate.ts";
import type { MathCaret, MathFormula, MathSlot } from "./types.ts";

const encoder = new TextEncoder();
const decoder = new TextDecoder();

/**
 * What a slot is, in words: "the numerator", "the unit of the quantity",
 * "argument 2 of vec", "row 1, column 2 of the matrix". An argument of a
 * component's maths function is named by its parameter where the core
 * gives it (`param`).
 */
export function slotName(slot: MathSlot): string {
  const kind = slot.kind;
  if ((kind.type === "argument" || kind.type === "text") && slot.param && slot.function) {
    return `the ${words(slot.param)} of ${functionName(slot.function)}`;
  }
  switch (kind.type) {
    case "formula":
      return "the formula";
    case "numerator":
      return "the numerator";
    case "denominator":
      return "the denominator";
    case "superscript":
      return "the superscript";
    case "subscript":
      return "the subscript";
    case "radicand":
      return "the square root";
    case "group":
      return "the brackets";
    case "argument":
      if (slot.function === "mat") return `row ${kind.row + 1}, column ${kind.column + 1} of the matrix`;
      return slot.function ? `argument ${kind.index + 1} of ${slot.function}` : `argument ${kind.index + 1}`;
    case "text":
      return "the text";
    default:
      return "part of the formula";
  }
}

/**
 * The caret in words, from the formula as the core reads it and the
 * buffer's text: the slot it is in, with the slot around it where there is
 * one ("in the superscript of the numerator"), and where in the slot it
 * stands: "empty", "at the start", "at the end" or "after" what comes
 * before it there. An empty string for a caret the formula does not hold.
 */
export function describeCaret(formula: MathFormula, caret: MathCaret, text: string): string {
  const index = slotOf(formula, caret);
  const slot = formula.slots[index];
  if (!slot) return "";
  let where = `in ${slotName(slot)}`;
  const parent = slot.parent === null ? undefined : formula.slots[slot.parent];
  if (parent && parent.kind.type !== "formula") where += ` of ${slotName(parent)}`;
  const all = encoder.encode(text);
  const { start, end } = slot.range;
  if (start === end) return `${capital(where)}, empty`;
  if (caret.at <= start) return `${capital(where)}, at the start`;
  const before = decoder.decode(all.subarray(start, Math.min(caret.at, all.length))).trim();
  const last = before.split(/\s+/u).pop() ?? "";
  if (caret.at >= end) return `${capital(where)}, at the end, after ${spoken(last)}`;
  return `${capital(where)}, after ${spoken(last)}`;
}

/** A parameter's name in words: `sig-figs` as "sig figs". */
function words(name: string): string {
  return name.replace(/[-_]+/gu, " ");
}

/**
 * A maths function as it is spoken: a quantity by what it is, whichever
 * component declares `qty`; another by its name, without the namespace a
 * call may qualify it with.
 */
function functionName(name: string): string {
  const last = name.split(".").pop() ?? name;
  return last === "qty" ? "the quantity" : last;
}

/** A piece of source as it is spoken: the last 24 characters of it, signs by name. */
function spoken(source: string): string {
  const names: Record<string, string> = {
    "+": "plus", "-": "minus", "−": "minus", "=": "equals", "*": "times", "/": "over",
    "<": "less than", ">": "greater than", "(": "open bracket", ")": "close bracket",
    "^": "to the power", "_": "sub", ",": "comma",
  };
  if (names[source]) return names[source]!;
  const chars = [...source];
  return chars.length > 24 ? chars.slice(-24).join("") : source;
}

function capital(text: string): string {
  return text.charAt(0).toUpperCase() + text.slice(1);
}
