// The structural math editor's headless model (SPEC §12.4, "Editing
// objects": Math): a caret that moves through a formula's slots, keys made
// into structural operations on a core (`/` a fraction of the item before
// the caret, `^` and `_` scripts, `(` a group, Tab to the next slot), each
// slot tidied as the caret leaves it (`(2)` in `x^(2)` becomes `2`), and a
// toggle to inline source editing of the formula. A front end draws the
// caret (`mathCaretAt`) and feeds keys; this model keeps the buffer's text
// in step with the core's editing events.

import { exit, next, nextSlot, prev, prevSlot, slotOf, stopAt, up, down } from "./navigate.ts";
import type { MathCore } from "./core.ts";
import type { ByteRange, EditEvent, MathCaret, MathEdit, MathFormula, MathOp, MathStructure, Replacement } from "./types.ts";

/** Whether keys edit the formula's structure or its source. */
export type MathMode = "structure" | "source";

/** What the editor shows. */
export interface MathEditorState {
  mode: MathMode;
  formula: MathFormula | null;
  caret: MathCaret | null;
}

/** Modifier keys. */
export interface Modifiers { shift?: boolean; ctrl?: boolean; alt?: boolean; meta?: boolean }

const encoder = new TextEncoder();
const decoder = new TextDecoder();
const bytes = (text: string) => encoder.encode(text).length;

/** Applies one edit's replacements, made on the text before it, to a text. */
export function applyChanges(text: string, changes: Replacement[][]): string {
  let buffer = encoder.encode(text);
  for (const edit of changes) {
    let out = new Uint8Array(0);
    let last = 0;
    const parts: Uint8Array[] = [];
    for (const r of edit) {
      parts.push(buffer.subarray(last, r.start), encoder.encode(r.text));
      last = r.end;
    }
    parts.push(buffer.subarray(last));
    out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
    let at = 0;
    for (const p of parts) {
      out.set(p, at);
      at += p.length;
    }
    buffer = out;
  }
  return decoder.decode(buffer);
}

/** Where byte `at` goes through an editing event's changes: after text inserted at it. */
export function mapOffset(at: number, changes: Replacement[][]): number {
  for (const edit of changes) {
    let shift = 0;
    for (const r of edit) {
      if (at >= r.end) shift += bytes(r.text) - (r.end - r.start);
      else if (at > r.start) {
        at = r.start + shift + bytes(r.text);
        shift = 0;
        break;
      }
    }
    at += shift;
  }
  return at;
}

/** The structural math editor of one formula at a time in one buffer. */
export class MathEditor {
  #core: MathCore;
  #path: string;
  #text = "";
  #formula: MathFormula | null = null;
  #caret: MathCaret | null = null;
  #mode: MathMode = "structure";
  // Random, as undo groups are shared by every editor of a buffer.
  #group = Math.floor(Math.random() * 2 ** 40) * 1024;
  #typing = false;
  #listeners = new Set<(state: MathEditorState) => void>();

  constructor(core: MathCore, path: string) {
    this.#core = core;
    this.#path = path;
  }

  /** What the editor shows now. */
  get state(): MathEditorState {
    return { mode: this.#mode, formula: this.#formula, caret: this.#caret };
  }

  /** The buffer's text as the editor last saw it. */
  get text(): string {
    return this.#text;
  }

  /** The formula's source between its dollars, as inline source editing shows it. */
  get source(): string | null {
    const f = this.#formula;
    if (!f) return null;
    const all = encoder.encode(this.#text);
    return decoder.decode(all.subarray(f.range.start + 1, f.range.end - 1));
  }

  /** Calls `listener` with the state after each change; answers a function that stops it. */
  subscribe(listener: (state: MathEditorState) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  #emit() {
    const state = this.state;
    for (const l of this.#listeners) l(state);
  }

  /** Opens the formula around byte `at`, the caret at the stop there or at its start; a LaTeX formula opens in source mode. Whether there is one. */
  async open(at: number): Promise<boolean> {
    this.#text = await this.#core.text(this.#path);
    this.#formula = await this.#core.formula(this.#path, at);
    const f = this.#formula;
    this.#caret = f ? (stopAt(f, at) ?? f.stops[0] ?? null) : null;
    this.#mode = f?.tex ? "source" : "structure";
    this.#newGroup();
    this.#emit();
    return f !== null;
  }

  /** Puts a new formula into markup at byte `at` and opens it. */
  async insertFormula(at: number, display = false): Promise<void> {
    this.#text = await this.#core.text(this.#path);
    await this.#run({ op: "insertFormula", at, display }, "Insert formula");
  }

  /** Moves the caret to a place, tidying the slot it leaves. */
  async moveTo(target: MathCaret | null): Promise<boolean> {
    const f = this.#formula;
    const caret = this.#caret;
    if (!f || !caret || !target) return false;
    this.#newGroup();
    const from = f.slots[slotOf(f, caret)];
    const leaving =
      from &&
      from.parenthesised &&
      from.range.end > from.range.start &&
      !(from.range.start <= target.at && target.at <= from.range.end && target.slot.start >= from.range.start && target.slot.end <= from.range.end);
    if (leaving && ["numerator", "denominator", "superscript", "subscript"].includes(from.kind.type)) {
      const edit = await this.#core.edit(this.#path, "Tidy formula", { op: "tidy", caret }, this.#group);
      if (edit.event.changes.length > 0) {
        this.#text = applyChanges(this.#text, edit.event.changes);
        const at = mapOffset(target.at, edit.event.changes);
        const slot = { start: mapOffset(target.slot.start, edit.event.changes), end: mapOffset(target.slot.end, edit.event.changes) };
        await this.#reload({ slot, at });
        this.#newGroup();
        return true;
      }
    }
    this.#caret = target;
    this.#emit();
    return true;
  }

  /** Types names, numbers, symbols or spaces at the caret, in the typing group. */
  async type(text: string): Promise<boolean> {
    const caret = this.#caret;
    if (!caret || this.#mode !== "structure") return false;
    if (!this.#typing) this.#newGroup();
    const ok = await this.#run({ op: "insertText", caret, text }, "Typing");
    this.#typing = ok;
    return ok;
  }

  /** Inserts a structure with empty slots at the caret. */
  async insert(structure: MathStructure): Promise<boolean> {
    const caret = this.#caret;
    return caret ? this.#run({ op: "insert", caret, structure }, "Insert") : false;
  }

  /** Wraps whole items of the caret's slot in a structure. */
  async wrap(range: ByteRange, structure: MathStructure): Promise<boolean> {
    const caret = this.#caret;
    return caret ? this.#run({ op: "wrap", caret, range, structure }, "Wrap") : false;
  }

  /** Attaches a script to the item before the caret. */
  async attach(script: "superscript" | "subscript"): Promise<boolean> {
    const caret = this.#caret;
    return caret ? this.#run({ op: "attach", caret, script }, "Script") : false;
  }

  /** Takes away the structure of the caret's slot, keeping what it holds. */
  async unwrap(): Promise<boolean> {
    const caret = this.#caret;
    return caret ? this.#run({ op: "unwrap", caret }, "Remove structure") : false;
  }

  /** Starts a new line of the formula. */
  async lineBreak(): Promise<boolean> {
    const caret = this.#caret;
    return caret ? this.#run({ op: "lineBreak", caret }, "New line") : false;
  }

  /** Puts an alignment point at the caret. */
  async alignPoint(): Promise<boolean> {
    const caret = this.#caret;
    return caret ? this.#run({ op: "alignPoint", caret }, "Align") : false;
  }

  /** Sets the label of line `line` (from 0), or removes it with null. */
  async setLabel(line: number, label: string | null): Promise<boolean> {
    const f = this.#formula;
    const caret = this.#caret;
    if (!f || !caret) return false;
    return this.#run({ op: "setLabel", at: f.range.start + 1, line, label }, "Label", caret);
  }

  /** Switches between structural editing and inline source editing of the formula. */
  async toggleSource(): Promise<MathMode> {
    const f = this.#formula;
    if (!f) return this.#mode;
    if (this.#mode === "source" && f.tex) return this.#mode;
    this.#newGroup();
    if (this.#mode === "source") {
      // Back to structure only where the source reads as a formula again.
      const read = await this.#core.formula(this.#path, f.range.start + 1);
      if (!read || read.tex || read.range.start !== f.range.start) return this.#mode;
      this.#mode = "structure";
      await this.#reload(this.#caret ?? { slot: read.range, at: read.range.start + 1 });
    } else {
      this.#mode = "source";
      this.#emit();
    }
    return this.#mode;
  }

  /**
   * In source mode, replaces the formula's source between its dollars, as
   * its inline source editor types. A source with a `$` is refused, since
   * it would end the formula. While the source does not parse, the editor
   * keeps the formula's bytes, so later edits can mend it.
   */
  async editSource(source: string): Promise<boolean> {
    const f = this.#formula;
    if (!f || this.#mode !== "source" || /(^|[^\\])(\\\\)*\$/.test(source)) return false;
    const range = { start: f.range.start + 1, end: f.range.end - 1 };
    const event = await this.#core.editSource(this.#path, "Edit formula source", range, source, this.#group);
    this.#text = applyChanges(this.#text, event.changes);
    const read = await this.#core.formula(this.#path, range.start);
    const end = range.start + bytes(source) + 1;
    this.#formula =
      read && read.range.start === f.range.start && read.range.end === end
        ? read
        : { ...f, range: { start: f.range.start, end }, slots: [], stops: [], lines: [] };
    const last = this.#formula.stops[this.#formula.stops.length - 1];
    this.#caret = last ?? { slot: { start: range.start, end: end - 1 }, at: end - 1 };
    this.#emit();
    return true;
  }

  /**
   * Handles a key in structure mode: arrows, Home and End move through
   * the structure, Tab and Shift-Tab between slots; `/` makes the item
   * before the caret a numerator (or inserts a fraction), `^` and `_`
   * scripts, `(` a group, `&` an alignment point, Enter a new line of a
   * display; Space is typed only in a text slot such as a unit, since the
   * core spaces items; Backspace and Delete delete a character of the
   * slot, and Backspace in an empty slot takes its structure away; other
   * printable characters are typed. Whether the key was handled.
   */
  async key(key: string, mods: Modifiers = {}): Promise<boolean> {
    const f = this.#formula;
    const caret = this.#caret;
    if (!f || !caret || this.#mode !== "structure" || mods.ctrl || mods.meta || mods.alt) return false;
    switch (key) {
      case "ArrowRight":
        return this.moveTo(next(f, caret));
      case "ArrowLeft":
        return this.moveTo(prev(f, caret));
      case "ArrowUp":
        return this.moveTo(up(f, caret));
      case "ArrowDown":
        return this.moveTo(down(f, caret));
      case "Tab":
        return this.moveTo(mods.shift ? prevSlot(f, caret) : (nextSlot(f, caret) ?? exit(f, caret)));
      case "Home":
        return this.moveTo(f.stops[0] ?? null);
      case "End":
        return this.moveTo(f.stops[f.stops.length - 1] ?? null);
      case "/": {
        const item = this.#itemBefore(f, caret);
        if (item && (await this.wrap(item, { kind: "fraction" }))) return true;
        return this.insert({ kind: "fraction" });
      }
      case "^":
        return this.attach("superscript");
      case "_":
        return this.attach("subscript");
      case "(":
        return this.insert({ kind: "group" });
      case "&":
        return this.alignPoint();
      case "Enter":
        return f.display ? this.lineBreak() : false;
      case " ":
        // Items are spaced by the core; a space is typed only in a text slot (a unit).
        return f.slots[slotOf(f, caret)]?.kind.type === "text" ? this.type(" ") : true;
      case "Backspace":
        return this.#backspace(f, caret);
      case "Delete":
        return this.#delete(f, caret);
      default:
        // `<` and `>` too (`x < 3`, `<=`): the core refuses what would make a label.
        if ([...key].length === 1 && !"$\\\"#[]{})".includes(key)) return this.type(key);
        return false;
    }
  }

  /** The bytes of the item that ends at the caret in its slot, if one does. */
  #itemBefore(f: MathFormula, caret: MathCaret): ByteRange | null {
    const same = f.stops.filter(
      (s) => s.slot.start === caret.slot.start && s.slot.end === caret.slot.end && s.at < caret.at,
    );
    const start = same[same.length - 1];
    if (!start) return null;
    const between = decoder.decode(encoder.encode(this.#text).subarray(start.at, caret.at));
    return between.trim() === "" || /\s$/.test(between) ? null : { start: start.at, end: caret.at };
  }

  async #backspace(f: MathFormula, caret: MathCaret): Promise<boolean> {
    const slot = f.slots[slotOf(f, caret)];
    if (!slot) return false;
    if (caret.at === slot.range.start) {
      if (slot.range.start === slot.range.end && slot.parent !== null) return this.unwrap();
      return this.moveTo(prev(f, caret));
    }
    const before = decoder.decode(encoder.encode(this.#text).subarray(slot.range.start, caret.at));
    const last = [...before].pop() ?? "";
    const range = { start: caret.at - bytes(last), end: caret.at };
    if (!this.#typing) this.#newGroup();
    if (await this.#run({ op: "delete", caret, range }, "Delete")) return true;
    // A structure before the caret: step into it.
    return this.moveTo(prev(f, caret));
  }

  async #delete(f: MathFormula, caret: MathCaret): Promise<boolean> {
    const slot = f.slots[slotOf(f, caret)];
    if (!slot || caret.at === slot.range.end) return false;
    const after = decoder.decode(encoder.encode(this.#text).subarray(caret.at, slot.range.end));
    const first = [...after][0] ?? "";
    const range = { start: caret.at, end: caret.at + bytes(first) };
    if (await this.#run({ op: "delete", caret, range }, "Delete")) return true;
    return this.moveTo(next(f, caret));
  }

  #newGroup() {
    this.#group += 1;
    this.#typing = false;
  }

  /** Makes an operation; on success takes its text and caret. Whether the core made it. */
  async #run(op: MathOp, label: string, keep?: MathCaret): Promise<boolean> {
    let edit: MathEdit;
    try {
      edit = await this.#core.edit(this.#path, label, op, this.#group);
    } catch {
      return false;
    }
    if (op.op !== "insertText" && !(op.op === "delete" && this.#typing)) this.#newGroup();
    this.#text = applyChanges(this.#text, edit.event.changes);
    const before = keep ?? (op.op === "insertFormula" ? null : this.#caret);
    const caret = edit.caret ?? (before ? this.#mapCaret(before, edit.event) : null);
    await this.#reload(caret);
    return true;
  }

  #mapCaret(caret: MathCaret, event: EditEvent): MathCaret {
    const m = (at: number) => mapOffset(at, event.changes);
    return { slot: { start: m(caret.slot.start), end: m(caret.slot.end) }, at: m(caret.at) };
  }

  async #reload(caret: MathCaret | null) {
    const at = caret?.at ?? this.#formula?.range.start ?? 0;
    const f = await this.#core.formula(this.#path, Math.max(at, 1));
    this.#formula = f;
    if (f && caret && slotOf(f, caret) >= 0) this.#caret = caret;
    else this.#caret = f && caret ? (stopAt(f, caret.at) ?? f.stops[0] ?? null) : null;
    this.#emit();
  }
}
