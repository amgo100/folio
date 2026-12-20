// The inspector's form (SPEC §3.2, §12.4, #151): what each widget shows
// for a field's written value, and the source text it writes back, which
// `setField` takes. Pure functions over `core.ts`'s types, which the
// `Inspector` model of `models.ts` and `<folio-inspector>` use.

import type { FormField, FormHandle, FormWidget, InspectedField, InspectorForm } from "./core.ts";

/** The widget a field's type gets, where the core gives no form (API before 0.2.12). */
export function widgetOfType(type: string): FormWidget {
  if (type === "int") return { kind: "number", spinner: false, min: null, max: null, step: 1 };
  if (type === "number") return { kind: "number", spinner: false, min: null, max: null, step: null };
  if (type === "bool") return { kind: "toggle" };
  if (type === "str") return { kind: "text", multiline: false };
  if (type === "content") return { kind: "content", multiline: false };
  if (type === "ref") return { kind: "label" };
  const choices = choicesOf(type);
  if (choices) return { kind: "choice", choices };
  return { kind: "source" };
}

/** The choices of a `choice("a", "b")` type. */
export function choicesOf(type: string): string[] | null {
  const m = /^choice\((.*)\)$/.exec(type);
  if (!m) return null;
  return [...(m[1] ?? "").matchAll(/"((?:[^"\\]|\\.)*)"/g)].map((c) => (c[1] ?? "").replace(/\\(.)/g, "$1"));
}

/**
 * A form from an inspection's fields alone: each field by its type, in the
 * schema's order, then the universal fields the call writes (`id`,
 * `steps`, …) as source, but `class`, which the inspector edits apart.
 */
export function formOfFields(fields: InspectedField[]): InspectorForm {
  return {
    fields: fields.filter((f) => f.type !== "universal" || (f.written && f.name !== "class")).map((f) => ({
      name: f.name,
      label: f.name,
      help: null,
      widget: widgetOfType(f.type),
      type: f.type,
      default: f.default,
      required: f.required,
      written: f.written,
    })),
    handles: [],
    grid: null,
  };
}

/** A string as a script's string literal. */
export function stringLiteral(text: string): string {
  return `"${text.replace(/\\/g, "\\\\").replace(/"/g, '\\"').replace(/\n/g, "\\n")}"`;
}

/** The text of a string literal, or null for source that is not one. */
export function stringOf(source: string): string | null {
  const m = /^"((?:[^"\\]|\\.)*)"$/.exec(source.trim());
  if (!m) return null;
  return (m[1] ?? "").replace(/\\(n|.)/g, (_, c: string) => (c === "n" ? "\n" : c));
}

/** The markup of a content block, or null for source that is not one. */
export function contentOf(source: string): string | null {
  const s = source.trim();
  return s.startsWith("[") && s.endsWith("]") ? s.slice(1, -1) : null;
}

/**
 * What a widget shows for a field: its written value, or nothing where
 * it is not written; the source itself where the widget cannot show it
 * (an expression, a variable).
 */
export function shownValue(field: FormField): string {
  const source = field.written?.text;
  if (source === undefined) return "";
  switch (field.widget.kind) {
    case "text": return stringOf(source) ?? source;
    case "content": return contentOf(source) ?? source;
    case "choice": return stringOf(source) ?? source;
    case "label": return /^<(.*)>$/.exec(source.trim())?.[1] ?? source;
    default: return source.trim();
  }
}

/** Whether the widget can show the field's written value; one it cannot is edited as source. */
export function showable(field: FormField): boolean {
  const source = field.written?.text;
  if (source === undefined) return true;
  switch (field.widget.kind) {
    case "number":
    case "slider": return Number.isFinite(Number(source.trim()));
    case "toggle": return source.trim() === "true" || source.trim() === "false";
    case "text":
    case "choice": return stringOf(source) !== null;
    case "content": return contentOf(source) !== null;
    case "label": return /^<.*>$/.test(source.trim());
    // A value that is no closure, such as a function's name, is source.
    case "function": return field.widget.params !== null;
    // A value that is no reader's call of a literal path is source.
    case "data-file": return !field.widget.other;
    default: return true;
  }
}

/**
 * The closure a function widget writes from its parameters and body: `x
 * => body` for one name, else `(a, b) => body`; null where the body is
 * empty.
 */
export function functionSource(params: string, body: string): string | null {
  const p = params.trim();
  let b = body.trim();
  if (b === "") return null;
  // A line comment would take what follows the field on its line: the
  // body then ends its own line.
  if (b.includes("//")) b = `${b}\n`;
  // A comma outside brackets would end the argument: such a body is kept
  // in parentheses, so that it stays the field's value alone.
  const kept = topLevelComma(b) ? `(${b})` : b;
  return /^[\p{L}_][\p{L}\p{N}_-]*$/u.test(p) ? `${p} => ${kept}` : `(${p}) => ${kept}`;
}

/**
 * Parameters typed with their parentheses, without them: `(x, k)` is
 * `x, k`. An inspection gives parameters without them, and leaves a
 * destructured parameter, `((a, b)) => ..`, to the source.
 */
export function typedParams(text: string): string {
  const params = text.trim();
  if (!params.startsWith("(") || !params.endsWith(")")) return params;
  let depth = 0;
  for (let i = 0; i < params.length; i++) {
    if (params[i] === "(") depth++;
    else if (params[i] === ")") depth--;
    // The first parenthesis closes before the end: `(a), (b)`.
    if (depth === 0 && i < params.length - 1) return params;
  }
  return params.slice(1, -1).trim();
}

/** Whether `text` holds a comma outside brackets, strings and comments. */
function topLevelComma(text: string): boolean {
  let depth = 0;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (c === "\"") {
      for (i++; i < text.length && text[i] !== "\""; i++) if (text[i] === "\\") i++;
    } else if (c === "/" && text[i + 1] === "/") {
      while (i < text.length && text[i] !== "\n") i++;
    } else if (c === "/" && text[i + 1] === "*") {
      const end = text.indexOf("*/", i + 2);
      i = end < 0 ? text.length : end + 1;
    } else if (c === "(" || c === "[" || c === "{") {
      depth++;
    } else if (c === ")" || c === "]" || c === "}") {
      depth--;
    } else if (c === "," && depth <= 0) {
      return true;
    }
  }
  return false;
}

/** The extensions of the data files a picker lists, and the reader each takes. */
const READERS: Record<string, string> = { csv: "csv", json: "json", toml: "toml", yaml: "yaml", yml: "yaml" };

/** Whether a project file is a data file a picker lists (#160). */
export function isDataFile(path: string): boolean {
  // Not the project's manifest and lockfile, which are no one's data.
  if (path === "folio.toml" || path === "folio.lock") return false;
  // Only files a reader gives rows or a dictionary from.
  return readerFor(path) !== "read";
}

/**
 * The reader a data file's extension takes, as `folio::affordance`
 * chooses it: `csv` for `.csv`, `yaml` for `.yaml` and `.yml`, and so on,
 * and `read`, which gives the text, for any other.
 */
export function readerFor(path: string): string {
  const dot = path.lastIndexOf(".");
  return READERS[dot < 0 ? "" : path.slice(dot + 1).toLowerCase()] ?? "read";
}

/**
 * The project path a call in `file` reads by the path `written`: from the
 * project's root where it starts with `/`, else from `file`'s folder.
 */
export function resolvedPath(file: string, written: string): string {
  const parts = written.startsWith("/") ? [] : file.split("/").slice(0, -1);
  for (const part of written.split("/")) {
    if (part === "" || part === ".") continue;
    if (part === "..") parts.pop();
    else parts.push(part);
  }
  return parts.join("/");
}

/**
 * The path a call in `file` reads the project file `project` by: as it is
 * in a file at the project's root, else from the root, `/assets/a.csv`.
 */
export function pathFrom(file: string, project: string): string {
  return file.includes("/") ? `/${project}` : project;
}

/**
 * The call that reads `path`, as a data-file field writes it: the reader
 * its extension takes, and what the call wrote after the path (`rest`)
 * where the reader stays the same.
 */
export function dataFileSource(path: string, was: { reader: string | null; rest: string } | null = null): string {
  const reader = readerFor(path);
  const literal = `"${path.replace(/\\/gu, "\\\\").replace(/"/gu, "\\\"")}"`;
  let rest = was !== null && was.reader === reader ? was.rest : "";
  // A line comment would take the call's closing parenthesis.
  if (rest.includes("//")) rest = `${rest}\n`;
  return `${reader}(${literal}${rest})`;
}

/**
 * What a data-file field is written as once `project` is imported into
 * it, or why it is not: a file no reader of rows or a dictionary takes,
 * or, on a field whose reader is fixed, one that reader does not take.
 */
export function importedSource(project: string,
  field: { file: string; reader: string | null; rest: string; fixed: boolean }): { source: string } | { error: string } {
  const reader = readerFor(project);
  if (reader === "read") return { error: `${project} is no file of rows or a dictionary (CSV, JSON, TOML or YAML)` };
  if (field.fixed && reader !== field.reader) return { error: `this field reads ${field.reader} files, and ${project} is not one` };
  return { source: dataFileSource(pathFrom(field.file, project), field) };
}

/**
 * A tuple or a dictionary written from its items' formulas: `(0, 16)`,
 * `(a,)` for one positional item, `(angle: 30)`; null where an item is
 * empty.
 */
/**
 * Whether a formula typed in a box stays one value where it is written:
 * one line, brackets balanced, strings, maths and raw text closed, no
 * comment, content or code block (which the form could show only as
 * source), no spread, and no comma or colon outside brackets, which would
 * add an item or an argument (#160). That it parses the core checks.
 */
export function oneFormula(text: string): boolean {
  const t = text.trim();
  if (t === "" || /[\r\n]/.test(t) || t.startsWith("..")) return false;
  const open: string[] = [];
  // The delimiter of the string, maths or raw text the scan is in.
  let quoted: string | null = null;
  for (let i = 0; i < t.length; i++) {
    const c = t[i];
    if (quoted !== null) {
      if (c === "\\" && quoted !== "`") i++;
      else if (c === quoted) quoted = null;
      continue;
    }
    // A label, `<sec:intro>`, is one value whatever it holds.
    const label = c === "<" ? /^<[\p{L}\p{N}_.:-]+>/u.exec(t.slice(i)) : null;
    if (label) i += label[0].length - 1;
    else if (c === '"' || c === "$" || c === "`") quoted = c;
    else if (c === "/" && (t[i + 1] === "/" || t[i + 1] === "*")) return false;
    else if (c === "[" || c === "{") return false;
    else if (c === "(") open.push(c);
    else if (c === ")" || c === "]" || c === "}") {
      if (open.pop() !== "(") return false;
    } else if ((c === "," || c === ":") && open.length === 0) return false;
  }
  return quoted === null && open.length === 0;
}

export function itemsSource(items: { name: string | null; text: string }[], dict: boolean): string | null {
  const parts: string[] = [];
  for (const item of items) {
    const text = item.text.trim();
    if (!oneFormula(text) || (dict && item.name === null)) return null;
    parts.push(dict ? `${item.name}: ${text}` : text);
  }
  if (parts.length === 0) return dict ? "(:)" : "()";
  return parts.length === 1 && !dict ? `(${parts[0]},)` : `(${parts.join(", ")})`;
}

/**
 * How a field is edited: its widget's kind where the widget shows what is
 * written; else `expression`, a formula box, where the value is one
 * expression on one line or none is written; else `source` (#160).
 */
export function controlKind(field: FormField): string {
  if (showable(field) && field.widget.kind !== "source") return field.widget.kind;
  return field.written === null || field.expression === true ? "expression" : "source";
}

/** A number kept within a widget's range and on its steps. */
export function snapNumber(value: number, range: { min: number | null; max: number | null; step: number | null }): number {
  let v = value;
  if (range.step !== null && range.step > 0) {
    const base = range.min ?? 0;
    v = base + Math.round((v - base) / range.step) * range.step;
    // Steps of a decimal fraction keep their digits.
    v = Number(v.toFixed(10));
  }
  if (range.min !== null) v = Math.max(v, range.min);
  if (range.max !== null) v = Math.min(v, range.max);
  return v;
}

/**
 * The source text a widget's input writes for a field, as `setField`
 * takes it; null where the input is empty (the field is removed) or does
 * not fit the widget.
 */
export function sourceOf(field: FormField, input: string | boolean): string | null {
  const w = field.widget;
  if (typeof input === "boolean") return w.kind === "toggle" ? String(input) : null;
  const text = w.kind === "content" || w.kind === "text" ? input : input.trim();
  if (text === "") return null;
  switch (w.kind) {
    case "number":
    case "slider": {
      const n = Number(text);
      if (!Number.isFinite(n)) return null;
      return String(snapNumber(n, w));
    }
    case "toggle": return text === "true" || text === "false" ? text : null;
    case "text": return stringLiteral(text);
    case "choice": return w.choices.includes(text) ? stringLiteral(text) : null;
    case "content": return `[${text}]`;
    case "label": return /^[\w:.-]+$/u.test(text) ? `<${text}>` : null;
    default: return text;
  }
}

/** The value a spinner's button makes: the written value moved by one step, within range. */
export function stepped(field: FormField, direction: 1 | -1): string | null {
  const w = field.widget;
  if (w.kind !== "number" && w.kind !== "slider") return null;
  const step = w.step ?? 1;
  const written = field.written ? Number(field.written.text.trim()) : NaN;
  const from = Number.isFinite(written) ? written : (field.default !== null && Number.isFinite(Number(field.default))
    ? Number(field.default) : (w.min ?? 0) - (direction > 0 ? step : -step));
  return String(snapNumber(from + direction * step, { ...w, step }));
}

/**
 * The value a drag handle sets when the box's extent across its edge goes
 * from `oldExtent` to `newExtent` points, from `oldValue`: in proportion,
 * or by one per `per` points; then on the handle's steps.
 */
export function dragged(handle: FormHandle, oldValue: number, oldExtent: number, newExtent: number): number {
  let value = oldValue;
  if (handle.per !== null && handle.per > 0) value = oldValue + (newExtent - oldExtent) / handle.per;
  else if (oldExtent > 0) value = oldValue * newExtent / oldExtent;
  return snapNumber(value, handle);
}

/** What a formula box says of a value {@link oneFormula} refuses. */
export const ONE_FORMULA_HINT =
  "One value on one line: no comma or colon outside brackets, no comment, block or spread";
