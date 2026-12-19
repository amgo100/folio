// The insert menu's entries (SPEC §3.2, §12.4, #151): the elements a call
// can make and the components' ready-made calls, as one kind of item, and
// the text an insertion writes. Pure functions over `core.ts`'s types,
// which the `InsertMenu` model of `models.ts` uses.

import type { Insertable, MenuEntry } from "./core.ts";
import { choicesOf } from "./inspector.ts";

/** An item of the insert menu: an element (`name`, as a call writes it) with the call an insertion makes. */
export interface InsertItem extends Insertable {
  /** What the menu shows: the element's name, or a component entry's word. */
  label: string;
  /** The component's name for one of its entries; null for an element on its own. */
  entry: string | null;
  /** The fields the call gives, with values as source text. */
  fields: [string, string][];
  /** The markup of its body, without brackets; null for an element without a body. */
  text: string | null;
}

/** A value a field may be written with, as source text, for a type as the inspector names it. */
export function placeholder(type: string): string {
  if (type === "int" || type === "number") return "0";
  if (type === "str") return '""';
  if (type === "bool") return "false";
  if (type === "content") return "[]";
  if (type === "length") return "1em";
  if (type === "duration") return "1s";
  if (type === "color") return 'rgb("000000")';
  if (type === "function") return "x => x";
  const choices = choicesOf(type);
  if (choices) return choices.length ? `"${choices[0]}"` : "none";
  if (type.startsWith("array")) return "()";
  if (type.startsWith("dictionary")) return "(:)";
  return "none";
}

/** An element on its own as an item: its required fields with placeholders, an empty body where it has one. */
export function itemOfInsertable(i: Insertable): InsertItem {
  return {
    ...i,
    label: i.name,
    entry: null,
    fields: i.required.map((f) => [f.name, placeholder(f.type)]),
    text: i.body === "none" ? null : "",
  };
}

/** A menu entry of the core's as an item. */
export function itemOfEntry(e: MenuEntry): InsertItem {
  return {
    name: e.element,
    detail: e.detail,
    kind: e.kind,
    required: e.required,
    body: e.shape,
    label: e.label,
    entry: e.entry,
    fields: e.fields,
    text: e.body,
  };
}

/** The body markup with each line after the first indented by `indent`. */
export function indented(text: string, indent: string, nl = "\n"): string {
  return text.split("\n").join(nl + indent);
}

/** The head of an item's call: `#name` and its fields, as `insertElement` writes them. */
export function headOf(item: Pick<InsertItem, "name" | "fields">): string {
  const fields = item.fields.map(([n, v]) => `${n}: ${v}`).join(", ");
  return item.fields.length ? `#${item.name}(${fields})` : `#${item.name}`;
}

/** The text of an item's call, as `insertElement` writes it. */
export function callOf(item: Pick<InsertItem, "name" | "fields" | "text">, indent = "", nl = "\n"): string {
  const head = headOf(item);
  if (item.text === null) return item.fields.length ? head : `${head}()`;
  return `${head}[${indented(item.text, indent, nl)}]`;
}

/**
 * Where the caret goes in an item's call, in UTF-16 units of the call's
 * text, whose head (`headOf`) is `head` units long: the first line of its
 * body's text, selected where it is placeholder text, or inside an empty
 * body, or after a call without a body. A field's value, a content block
 * included, is never where it goes.
 */
export function caretIn(call: string, head: number): { start: number; end: number } {
  const open = call[head] === "[" ? head : -1;
  if (open < 0) return { start: call.length, end: call.length };
  const after = call.slice(open + 1);
  const m = /^(\r?\n[ \t]*)?([^\r\n#\]][^\r\n]*)?/.exec(after);
  const lead = m?.[1]?.length ?? 0;
  const text = m?.[2] ?? "";
  const start = open + 1 + lead;
  return { start, end: start + text.length };
}
