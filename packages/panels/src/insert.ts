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
  /** Where in `text` the caret goes, in UTF-16 units; without it, where `caretIn` says. */
  caret?: number;
  /** Whether an insertion may wrap the selection in its body. */
  wraps: boolean;
  /** For an entry that writes no element (a quantity), the source written at the caret; see `sourceText`. */
  source: string | null;
}

/**
 * The text an entry's `source` writes with `selected` the selected text,
 * and the range the caret selects in it, in UTF-16 units: a selected
 * number becomes `{value}` (a decimal comma written as a point; `1,000`,
 * which may group thousands, stays text), and the
 * caret selects the text in the quotes after it (the unit); else `{value}`
 * is `1`, which the caret selects. `replaces` says whether the selection
 * goes.
 */
export function sourceText(source: string, selected: string): { text: string; caret: [number, number]; replaces: boolean } {
  // A comma before three digits may group thousands (`1,000`): such a
  // number is left as text, not read as a decimal comma.
  const number = /^\s*[+-]?(\d+([.,]\d*)?|[.,]\d+)([eE][+-]?\d+)?\s*$/.test(selected)
    && !/\d,\d{3}(?!\d)/.test(selected);
  const value = number ? selected.trim().replace(",", ".") : "1";
  const at = source.indexOf("{value}");
  const text = source.replace("{value}", value);
  if (at < 0) return { text, caret: [text.length, text.length], replaces: false };
  if (!number) return { text, caret: [at, at + value.length], replaces: false };
  const open = text.indexOf('"', at + value.length);
  const close = open < 0 ? -1 : text.indexOf('"', open + 1);
  return { text, caret: close < 0 ? [text.length, text.length] : [open + 1, close], replaces: true };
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
    source: null,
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
    source: e.source ?? null,
  };
}

/**
 * The fields with a `name` given as a string that the file already
 * writes (an input's, which its scope may give once) numbered until it
 * does not: `"value"`, then `"value-2"`, `"value-3"`.
 */
export function uniqueNames(text: string, fields: [string, string][]): [string, string][] {
  return fields.map(([field, value]) => {
    const m = /^"([^"\\]*)"$/.exec(value);
    if (field !== "name" || !m?.[1]) return [field, value];
    let name = m[1]!;
    for (let n = 2; text.includes(`"${name}"`); n++) name = `${m[1]}-${n}`;
    return [field, `"${name}"`];
  });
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

/** Where `blockEnd` puts a block. */
export interface BlockEnd {
  /** The place, in UTF-16 units of the text; its length where nothing follows. */
  at: number;
  /** Whether it is before the `]` that closes a body. */
  closes: boolean;
  /** Whether that `]` shares its line with the body's last text, so that the block needs a line break after it. */
  own: boolean;
  /** The last `]` passed on the way, whose line's indentation the block takes, or null. */
  passed: number | null;
}

/**
 * Where a block inserted after the block at `at` goes, in UTF-16 units of
 * `text`: the blank line that ends that block, or, where the block is the
 * last in a body of blocks (`#slide[..]`, its `[` ending its line), before
 * the `]` that closes the body, so that the new block stays in it. A
 * block never goes inside a call of `outside` (a question after the
 * question the caret is in, not in it): it goes after the innermost such
 * call around `at`. With `top`, after the top-level block holding `at`
 * instead (a slide after the slide the caret is in), unless a call of
 * `outside` is around `at`, after which it goes, in the body that holds
 * that call (a slide in `#in-variant("slides")[..]` stays in it).
 * Brackets in escapes, raw text, maths, comments and strings of code close
 * nothing; parentheses count only in code, and a blank line in code (a
 * call's arguments) ends no block.
 */
export function blockEnd(
  text: string,
  at: number,
  top = false,
  outside: string | null = null,
): BlockEnd {
  // The bodies open at each point: whether each holds blocks (its `[`
  // ends its line), its callee, and the parentheses open around it.
  const open: {
    blocks: boolean; callee: string | null; parens: number; braces: number; line: boolean; outer: string | null;
  }[] = [];
  // Code around each point: a call's parentheses, `#{ .. }` blocks, and a
  // `#let`, `#set`, `#show`, `#import` or `#include` to the end of its line.
  let parens = 0;
  let braces = 0;
  let line = false;
  const code = () => parens > 0 || braces > 0 || line;
  let level = -1;
  let passed: number | null = null;
  // The element the last `#name` called, while its arguments are written.
  let call: string | null = null;
  const lineStart = (i: number) => text.lastIndexOf("\n", i - 1) + 1;
  const skipTo = (from: number, close: RegExp): number => {
    close.lastIndex = from;
    const found = close.exec(text);
    return found ? found.index + found[0].length - 1 : text.length;
  };
  for (let i = 0; i < text.length; i++) {
    if (i >= at && level < 0) {
      const base = (name: string | null) => name?.split(".").pop() ?? null;
      let around = -1;
      open.forEach((b, k) => {
        if (outside !== null && base(b.callee) === base(outside)) around = k;
      });
      if (around >= 0) top = false;
      level = top ? 0 : around >= 0 ? around : open.length;
    }
    const c = text[i]!;
    if (c === "\n" && line && parens === 0 && braces === 0) line = false;
    if (i >= at) {
      if (c === "\n" && !code() && open.length <= level && /^\n[ \t]*\r?\n/.test(text.slice(i))) {
        return { at: text[i - 1] === "\r" ? i - 1 : i, closes: false, own: false, passed };
      }
    }
    if (c === "\\") {
      // An escape, but not a line break's: the line still ends.
      if (text[i + 1] !== "\n" && text[i + 1] !== "\r") i++;
    } else if (c === "`") {
      i = skipTo(i + 1, /`/g);
    } else if (c === "$") {
      i = skipTo(i + 1, /(?<!\\)\$/g);
    } else if (c === '"' && code()) {
      i = skipTo(i + 1, /(?<!\\)(?:\\\\)*"/g);
    } else if (c === "/" && text[i + 1] === "/" && text[i - 1] !== ":") {
      i = skipTo(i, /\n/g) - 1;
    } else if (c === "/" && text[i + 1] === "*") {
      i = skipTo(i + 2, /\*\//g);
    } else if (c === "#" && !code()) {
      const name = /^#([A-Za-z_][\w.-]*)/.exec(text.slice(i, i + 80));
      call = name ? name[1]!.replace(/[.-]+$/, "") : null;
      if (name && /^(let|set|show|import|include)$/.test(call!)) {
        line = true;
        call = null;
      }
      if (text[i + 1] === "{") {
        braces++;
        i++;
      } else if (name) i += name[0].length - 1;
    } else if (c === "{" && code()) {
      braces++;
    } else if (c === "}" && braces > 0) {
      braces--;
    } else if (c === "(" && (code() || (call !== null && /[\w)\]]$/.test(text.slice(Math.max(0, i - 1), i))))) {
      parens++;
    } else if (c === ")" && parens > 0) {
      parens--;
    } else if (c === "[") {
      // A body after a call's name, arguments or other body is the call's.
      const callee = call !== null && /[\w)\]]$/.test(text.slice(Math.max(0, i - 1), i)) ? call : null;
      open.push({ blocks: /^[ \t]*\r?\n/.test(text.slice(i + 1)), callee, parens, braces, line, outer: call });
      parens = 0;
      braces = 0;
      line = false;
      call = null;
    } else if (c === "]") {
      const body = open.pop();
      parens = body?.parens ?? 0;
      braces = body?.braces ?? 0;
      line = body?.line ?? false;
      // A body after this one is the same call's; after a body in a
      // call's arguments, the call goes on.
      call = body ? (body.callee ?? body.outer) : null;
      if (i >= at && open.length < level) {
        // A slide's body holds blocks however it is written.
        if ((body?.blocks || body?.callee?.split(".").pop() === "slide") && !top) {
          const own = !/^[ \t]*$/.test(text.slice(lineStart(i), i));
          if (own) return { at: i, closes: true, own: true, passed };
          const start = lineStart(i) - 1;
          return { at: text[start - 1] === "\r" ? start - 1 : start, closes: true, own: false, passed };
        }
        // An inline body ends.
        if (!top) level = open.length;
      }
      if (i >= at && body?.blocks && !top) passed = i;
    } else if (parens === 0 && !/[\w.-]/.test(c)) {
      call = null;
    }
  }
  return { at: text.length, closes: false, own: false, passed };
}
