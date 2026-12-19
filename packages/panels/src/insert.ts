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
  /** Whether an insertion may wrap the selection in its body. */
  wraps: boolean;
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
    wraps: i.body !== "none",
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
    wraps: e.wraps ?? true,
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

/**
 * Where a block inserted after the block at `at` goes, in UTF-16 units of
 * `text`: the blank line that ends that block, or, where the block is the
 * last in a body (`#slide[..]`), the line break before the `]` that closes
 * the body, so that the new block stays in it. With `top`, after the
 * top-level block holding `at` instead (a slide after the slide the caret
 * is in). `closes` says whether it stops before a closing bracket; `at` is
 * `text.length` where nothing follows.
 */
export function blockEnd(text: string, at: number, top = false): { at: number; closes: boolean } {
  // Brackets of markup and code, past escapes, strings, raw text and
  // comments that start a line, which hold brackets that close nothing.
  const scan = (from: number, to: number, depth: number, visit: (i: number, depth: number) => boolean): number => {
    let parens = 0;
    for (let i = from; i < to; i++) {
      const c = text[i];
      if (c === "\\") {
        i++;
      } else if (c === "`") {
        const close = text.indexOf("`", i + 1);
        i = close < 0 ? to : close;
      } else if (c === '"' && parens > 0) {
        const close = /(?<!\\)"/g;
        close.lastIndex = i + 1;
        i = close.exec(text)?.index ?? to;
      } else if (c === "/" && text[i + 1] === "/" && /^[ \t]*$/.test(text.slice(text.lastIndexOf("\n", i - 1) + 1, i))) {
        const end = text.indexOf("\n", i);
        i = (end < 0 ? to : end) - 1;
      } else if (c === "(") {
        parens++;
      } else if (c === ")") {
        parens = Math.max(0, parens - 1);
      } else if (c === "[") {
        depth++;
      } else if (c === "]") {
        depth--;
      }
      if (visit(i, depth)) return i;
    }
    return -1;
  };
  let depth = 0;
  scan(0, at, 0, (_, d) => ((depth = d), false));
  const target = top ? 0 : depth;
  let level = depth;
  let closes = false;
  const found = scan(at, text.length, depth, (i, d) => {
    if (text[i] === "]" && d < level) {
      const lineStart = text.lastIndexOf("\n", i - 1) + 1;
      if (!top && /^[ \t]*$/.test(text.slice(lineStart, i))) {
        closes = true;
        return true;
      }
      // An inline body closes, or a body the block is in: its end is the block's.
      level = d;
      return false;
    }
    return text[i] === "\n" && d <= (top ? target : level) && /^\n[ \t]*\r?\n/.test(text.slice(i));
  });
  if (found < 0) return { at: text.length, closes: false };
  if (closes) {
    const lineStart = text.lastIndexOf("\n", found - 1);
    return { at: text[lineStart - 1] === "\r" ? lineStart - 1 : lineStart, closes: true };
  }
  return { at: text[found - 1] === "\r" ? found - 1 : found, closes: false };
}
