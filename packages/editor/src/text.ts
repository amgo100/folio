// Source text as the core counts it: byte offsets of UTF-8, which
// transactions, caret stops and span maps use, against the UTF-16 offsets
// of JavaScript strings and EditContext; and the editing event's
// replacements applied to a copy of a buffer's text and to positions in it.

/** One replacement of an edit, on the text before it: bytes `start` to `end` become `text`. */
export interface Replacement { start: number; end: number; text: string }

const encoder = new TextEncoder();

/** The length of a string in UTF-8 bytes. */
export function byteLength(text: string): number {
  let n = 0;
  for (let i = 0; i < text.length; i++) {
    const c = text.charCodeAt(i);
    if (c < 0x80) n += 1;
    else if (c < 0x800) n += 2;
    else if (c >= 0xd800 && c < 0xdc00 && i + 1 < text.length) {
      const d = text.charCodeAt(i + 1);
      if (d >= 0xdc00 && d < 0xe000) {
        n += 4;
        i++;
      } else n += 3;
    } else n += 3;
  }
  return n;
}

/**
 * The UTF-16 offset of byte `offset` of a string's UTF-8: the offset of
 * the character it falls in when it is inside one, and the string's
 * length past its end.
 */
export function utf16At(text: string, offset: number): number {
  let bytes = 0;
  for (let i = 0; i < text.length; i++) {
    if (bytes >= offset) return i;
    const c = text.charCodeAt(i);
    let n = c < 0x80 ? 1 : c < 0x800 ? 2 : 3;
    if (c >= 0xd800 && c < 0xdc00 && i + 1 < text.length) {
      const d = text.charCodeAt(i + 1);
      if (d >= 0xdc00 && d < 0xe000) {
        if (bytes + 4 > offset) return i;
        bytes += 4;
        i++;
        continue;
      }
    }
    if (bytes + n > offset) return i;
    bytes += n;
  }
  return text.length;
}

/** The UTF-8 byte offset of UTF-16 offset `index` of a string. */
export function byteAt(text: string, index: number): number {
  return byteLength(text.slice(0, Math.max(0, Math.min(index, text.length))));
}

/** The bytes `start` to `end` of a string's UTF-8, as a string. */
export function sliceBytes(text: string, start: number, end: number): string {
  return text.slice(utf16At(text, start), utf16At(text, end));
}

/**
 * The offset before an edit that `mapOffset` moves to `offset`; for a place
 * inside what a replacement wrote, the replacement's start.
 */
export function unmapOffset(offset: number, replacements: readonly Replacement[]): number {
  let delta = 0;
  for (const r of [...replacements].sort((a, b) => a.start - b.start || a.end - b.end)) {
    const start = r.start + delta;
    if (offset < start) break;
    const written = byteLength(r.text);
    if (offset <= start + written) return offset === start + written ? r.end : r.start;
    delta += written - (r.end - r.start);
  }
  return offset - delta;
}

/** Applies one edit, replacements on the text before it in increasing order, to `text`. */
export function applyReplacements(text: string, replacements: readonly Replacement[]): string {
  // From the last to the first: an insertion at the start of a
  // replacement goes before it, so it is made after it.
  const sorted = [...replacements].sort((a, b) => a.start - b.start || a.end - b.end).reverse();
  for (const r of sorted) {
    text = text.slice(0, utf16At(text, r.start)) + r.text + text.slice(utf16At(text, r.end));
  }
  return text;
}

/**
 * Which side of a replacement a position at its start goes to: "after" it,
 * as a caret does after typing; "before" it, as the start of a range does;
 * or, with "insertion", after text inserted there but before text replaced
 * there.
 */
export type Edge = "after" | "before" | "insertion";

/**
 * Where byte `offset` stands after an edit: before a replacement it stays,
 * after one it moves by the change in length, at the start of one it goes
 * to the side `edge` names, and inside one to the `inside` of the new text,
 * its end or its start.
 */
export function mapOffset(offset: number, replacements: readonly Replacement[],
  edge: Edge = "after", inside: "end" | "start" = "end"): number {
  let shift = 0;
  for (const r of [...replacements].sort((a, b) => a.start - b.start || a.end - b.end)) {
    if (offset < r.start) break;
    const added = byteLength(r.text);
    if (offset === r.start) {
      if (edge === "before" || (edge === "insertion" && r.end > r.start)) break;
      // Of several insertions at one place, a caret goes after the first,
      // the text typed: the others keep the markup beside it as it was.
      if (edge === "after") return r.start + shift + added;
    } else if (offset < r.end) return r.start + shift + (inside === "end" ? added : 0);
    shift += added - (r.end - r.start);
  }
  return offset + shift;
}

/** Where byte `offset` stands after `edits`, each on the text the one before it left, as `mapOffset` moves it. */
export function mapThrough(offset: number, edits: readonly (readonly Replacement[])[],
  edge: Edge = "after", inside: "end" | "start" = "end"): number {
  return edits.reduce((at, edit) => mapOffset(at, edit, edge, inside), offset);
}

/** The smallest replacement, in bytes, that turns `from` into `to`. */
export function difference(from: string, to: string): Replacement {
  const a = [...from];
  const b = [...to];
  const max = Math.min(a.length, b.length);
  let head = 0;
  while (head < max && a[head] === b[head]) head++;
  let tail = 0;
  while (tail < max - head && a[a.length - 1 - tail] === b[b.length - 1 - tail]) tail++;
  const start = byteLength(a.slice(0, head).join(""));
  const end = byteLength(a.slice(0, a.length - tail).join(""));
  return { start, end, text: b.slice(head, b.length - tail).join("") };
}

/**
 * Where the text an `insertText` at `at` typed stands after its edits: the
 * insertion at `at`, or the last one where the core put the text beside
 * it, inside bold or italic text. `aside` is how far from its start `at`
 * stood. What the core escapes beside the text is no part of it.
 */
export function insertedAt(edits: readonly (readonly Replacement[])[], at: number):
  { start: number; end: number; aside: number } | null {
  const last = edits.at(-1);
  if (!last || last.length === 0) return null;
  at = mapThrough(at, edits.slice(0, -1), "before");
  const sorted = [...last].sort((a, b) => a.start - b.start || a.end - b.end);
  const found = sorted.findIndex((r) => r.start === at && r.end === at);
  const index = found === -1 ? sorted.length - 1 : found;
  const typed = sorted[index]!;
  const start = sorted.slice(0, index).reduce((o, r) => o + byteLength(r.text) - (r.end - r.start), typed.start);
  return { start, end: start + byteLength(typed.text), aside: at - typed.start };
}

/**
 * Where the text typed over a selection that started at `start` ends after
 * its edits, or null where they wrote none: what the core writes besides
 * keeps the markup beside it as it was, `#strong[` for a `*` before the text.
 */
export function replacedEnd(edits: readonly (readonly Replacement[])[], start: number): number | null {
  const last = edits.at(-1);
  if (!last) return null;
  start = mapThrough(start, edits.slice(0, -1), "before");
  let shift = 0;
  let typed: number | null = null;
  for (const r of [...last].sort((a, b) => a.start - b.start || a.end - b.end)) {
    const written = byteLength(r.text);
    // A `]` ends such a call, or was typed where nothing else was.
    if (r.start >= start && written > 0 && !/^#(?:strong|emph)\[$/u.test(r.text)) {
      typed = r.start + shift + written;
      if (r.text !== "]") break;
    }
    shift += written - (r.end - r.start);
  }
  return typed;
}

/**
 * Where the text that starts with `head`, written by the last of `edits`
 * that wrote such text, stands after them all, or null where none did: the
 * core may write more before it, which keeps the markup beside it as it was.
 */
export function writtenAt(edits: readonly (readonly Replacement[])[], head: string): number | null {
  for (let i = edits.length - 1; i >= 0; i--) {
    let shift = 0;
    for (const r of [...edits[i]!].sort((a, b) => a.start - b.start || a.end - b.end)) {
      if (r.text.startsWith(head)) {
        return mapThrough(r.start + shift, edits.slice(i + 1), "before");
      }
      shift += byteLength(r.text) - (r.end - r.start);
    }
  }
  return null;
}

/**
 * Where markup that `insertMarkup` wrote into `text` ends after its edits, or
 * null where they wrote none: the last of them puts it in place of a
 * character for private use, which kept its place.
 */
export function markupEnd(text: string, edits: readonly (readonly Replacement[])[]): number | null {
  for (const edit of edits.slice(0, -1)) text = applyReplacements(text, edit);
  let shift = 0;
  for (const r of [...edits.at(-1) ?? []].sort((a, b) => a.start - b.start || a.end - b.end)) {
    const written = byteLength(r.text);
    if (/^[\u{e000}-\u{f8ff}]$/u.test(sliceBytes(text, r.start, r.end))) return r.start + shift + written;
    shift += written - (r.end - r.start);
  }
  return null;
}

/** The end of the last replacement of an edit, in the text after it: where a caret goes after undo or redo. */
export function endOfEdit(replacements: readonly Replacement[]): number | null {
  if (replacements.length === 0) return null;
  let shift = 0;
  let end = 0;
  for (const r of [...replacements].sort((a, b) => a.start - b.start || a.end - b.end)) {
    const added = byteLength(r.text);
    end = r.start + shift + added;
    shift += added - (r.end - r.start);
  }
  return end;
}

/** Grapheme clusters, for deleting and moving by what a reader sees as one character. */
const graphemes = new Intl.Segmenter(undefined, { granularity: "grapheme" });

/** The byte offset of the grapheme boundary before byte `offset`, or null at the start. */
export function graphemeBefore(text: string, offset: number): number | null {
  const at = utf16At(text, offset);
  if (at === 0) return null;
  let last = 0;
  for (const { index } of graphemes.segment(text.slice(0, at))) last = index;
  return byteAt(text, last);
}

/** The byte offset of the grapheme boundary after byte `offset`, or null at the end. */
export function graphemeAfter(text: string, offset: number): number | null {
  const at = utf16At(text, offset);
  if (at >= text.length) return null;
  const first = graphemes.segment(text.slice(at))[Symbol.iterator]().next();
  const segment = first.done ? "" : first.value.segment;
  return offset + byteLength(segment);
}

/** Encodes text as UTF-8, for a host that wants bytes. */
export function utf8(text: string): Uint8Array {
  return encoder.encode(text);
}

/**
 * The delimiters at `at` that close what the text of its block before them
 * opened: `*`, `_`, and the `]` of `#strong[..]` and its like. Formulas, raw
 * text and the arguments of such calls are passed over.
 */
export function closers(text: string, at: number): string {
  const open: string[] = [];
  const letter = (i: number) => /[\p{L}\p{N}]/u.test(text[i] ?? "");
  let i = 0;
  for (const m of text.slice(0, at).matchAll(/\n[ \t]*\n/gu)) i = m.index + m[0].length;
  for (; i < at; i++) {
    const c = text[i]!;
    if (c === "\\") i++;
    else if (c === "`") {
      const ticks = /^`+/u.exec(text.slice(i))![0];
      const end = ticks.length === 2 ? i : text.indexOf(ticks, i + ticks.length);
      if (end >= 0 && end < at) i = end + ticks.length - 1;
    } else if (c === "$") {
      const end = text.indexOf("$", i + 1);
      if (end >= 0 && end < at) i = end;
    } else if (c === "#") {
      const call = /^#(?:strong|emph|styled|link)(?=[[(])/u.exec(text.slice(i, i + 9));
      if (!call) continue;
      i = past(text, i + call[0].length);
      if (text[i] === "[") open.push("]");
      else i--;
    } else if (c === "[") open.push("");
    else if (c === "]") open.pop();
    else if ((c === "*" || c === "_") && !(letter(i - 1) && letter(i + 1))) {
      if (open.at(-1) === c) open.pop();
      else open.push(c);
    }
  }
  let end = at;
  while (open.length > 0 && open.at(-1) !== "" && text[end] === open.at(-1)) {
    open.pop();
    end++;
  }
  return text.slice(at, end);
}

/** Where the arguments in parentheses at `at` end, strings in them passed over; `at` where there are none. */
function past(text: string, at: number): number {
  let depth = 0;
  for (let i = at; i < text.length; i++) {
    const c = text[i]!;
    if (c === '"') {
      for (i++; i < text.length && text[i] !== '"'; i++) if (text[i] === "\\") i++;
    } else if (c === "(") depth++;
    else if (c === ")") depth--;
    if (depth === 0) return c === ")" ? i + 1 : at;
  }
  return at;
}
