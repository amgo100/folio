// The headless cores of an editor's panels (SPEC §12.4): each holds what
// its panel shows and makes its panel's edits through an `EditorSession`
// of `@folio/editor`, and draws nothing. `Panels` makes them on one
// session and core and keeps them in step: the inspector and the style
// panel follow the caret, the diagnostics and the step strip follow the
// text, and every panel follows the build the switcher chooses.
//
// The panels ask the core about the text as the session's edits left it:
// each request waits until the edits before it are made (`drained`), and
// an answer that a later request has overtaken is dropped.

import type { EditorSession, Op } from "@folio/editor";
import type { EditEvent } from "@folio/editor";
import { byteAt, byteLength, mapOffset, utf16At, writtenAt } from "@folio/editor";
import type {
  Build, ByteRange, DeckManifest, DeckPage, Diagnostic, FormField, Inspection, InspectedElement, Insertable,
  InspectorForm, PanelsCore, SourceAt, StyleDeclaration, StyleProperty, Styles,
} from "./core.ts";
import { formOfFields, sourceOf, stepped } from "./inspector.ts";
import {
  blockEnd, callOf, caretIn, headOf, type InsertItem, indented, itemOfEntry, itemOfInsertable, sourceText,
  uniqueNames,
} from "./insert.ts";

/** Something a panel shows, with listeners. */
export class Model {
  private readonly listeners = new Set<() => void>();
  /** Listens to changes of what the panel shows; returns a function that stops. */
  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }
  protected changed(): void {
    for (const listener of this.listeners) {
      try {
        listener();
      } catch {
        // A listener that throws does not stop the others.
      }
    }
  }
}

/** A place in a source: a path and a byte offset, or bytes `offset` to `end`. */
export interface Place { path: string; offset: number; end?: number }

/** What the panels tell a host or another view to show. */
export type PanelsEvent =
  | { kind: "reveal"; path: string; range: ByteRange }
  | { kind: "page"; index: number }
  /** The schema page of an element no file declares, which go-to-definition reached: its Markdown. */
  | { kind: "schema"; name: string; text: string | null }
  | { kind: "error"; error: unknown };

/** Answers that later requests have overtaken are dropped. */
class Latest {
  private n = 0;
  /** Runs `task`; resolves to its answer, or `stale` when another started after it. */
  async run<T>(task: () => Promise<T>): Promise<{ value: T } | "stale"> {
    const mine = ++this.n;
    const value = await task();
    return mine === this.n ? { value } : "stale";
  }
}

/** The variant switcher: the builds a project declares and the one edited. */
export class BuildSwitcher extends Model {
  /** Every build the manifest declares, in its order. */
  builds: Build[] = [];
  private readonly panels: Panels;
  constructor(panels: Panels) {
    super();
    this.panels = panels;
  }
  /** The build edited. */
  get current(): Build {
    return { ...this.panels.build };
  }
  /** The variants the builds have, in order; null for a project without variants. */
  get variants(): (string | null)[] {
    return [...new Set(this.builds.map((b) => b.variant))];
  }
  /** The targets of a variant's builds, in order. */
  targets(variant: string | null): string[] {
    return [...new Set(this.builds.filter((b) => b.variant === variant).map((b) => b.target))];
  }
  /** Reads the builds again. */
  async refresh(): Promise<void> {
    this.builds = await this.panels.core.builds();
    this.changed();
  }
  /**
   * Edits another build: the pages are laid out again and every panel
   * asks again. Parts of `build` left out keep their values.
   */
  async choose(build: Partial<Build>): Promise<void> {
    Object.assign(this.panels.build, build);
    this.changed();
    await this.panels.session.invalidate();
    await this.panels.refreshAll();
  }
}

/** The diagnostics of the build edited. */
export class DiagnosticsPanel extends Model {
  items: Diagnostic[] = [];
  private readonly latest = new Latest();
  private readonly panels: Panels;
  constructor(panels: Panels) {
    super();
    this.panels = panels;
  }
  /** How many errors, warnings and others there are. */
  get counts(): { errors: number; warnings: number; others: number } {
    let errors = 0;
    let warnings = 0;
    for (const d of this.items) {
      if (d.severity === "error") errors++;
      else if (d.severity === "warning") warnings++;
    }
    return { errors, warnings, others: this.items.length - errors - warnings };
  }
  /** The diagnostics by file, files in order of their first; those of no file under "". */
  byFile(): Map<string, Diagnostic[]> {
    const files = new Map<string, Diagnostic[]>();
    for (const d of this.items) {
      const path = d.location?.path ?? "";
      const list = files.get(path) ?? [];
      list.push(d);
      files.set(path, list);
    }
    return files;
  }
  /** The diagnostics of one file. */
  of(path: string): Diagnostic[] {
    return this.items.filter((d) => d.location?.path === path);
  }
  /** Checks the build again. */
  async refresh(): Promise<void> {
    const answer = await this.latest.run(async () => {
      await this.panels.session.drained();
      return this.panels.core.check(this.panels.build);
    });
    if (answer === "stale") return;
    // `bytes` count from the file's first byte, a byte order mark the
    // text leaves out included: where the session holds the text, they
    // are taken from the line and column, which count in the text.
    this.items = answer.value.map((d) => {
      const at = d.location;
      const text = at ? this.panels.session.text(at.path) : null;
      if (!at || text === null) return d;
      const start = byteOfPlace(text, at.start);
      const end = Math.max(start, byteOfPlace(text, at.end));
      return { ...d, location: { ...at, bytes: { start, end } } };
    });
    this.changed();
  }
  /** Selects what a diagnostic points at, and tells the views to show it. */
  async reveal(diagnostic: Diagnostic): Promise<void> {
    const at = diagnostic.location;
    if (!at) return;
    this.panels.emit({ kind: "reveal", path: at.path, range: at.bytes });
    await this.panels.session.select(at.path, at.bytes.start, at.bytes.end);
  }
}

/**
 * The byte in `text` of a line and column as `docs/diagnostics-json.md`
 * gives them: both from 1, columns in Unicode scalar values, lines broken
 * where Folio breaks them (`\r\n` one break). Past a line's end, its end;
 * past the last line, the text's end.
 */
export function byteOfPlace(text: string, place: { line: number; column: number }): number {
  let i = 0;
  for (let line = 1; line < place.line; line++) {
    const next = text.slice(i).search(/\r\n|[\n\v\f\r\u0085\u2028\u2029]/u);
    if (next < 0) return byteLength(text);
    i += next + (text.startsWith("\r\n", i + next) ? 2 : 1);
  }
  for (let column = 1; column < place.column && i < text.length; column++) {
    const code = text.charCodeAt(i);
    if (code === 10 || code === 11 || code === 12 || code === 13 || code === 0x85 || code === 0x2028 || code === 0x2029) break;
    i += code >= 0xd800 && code < 0xdc00 ? 2 : 1;
  }
  return byteLength(text.slice(0, i));
}

/** The element an inspector edit was asked for: its file, its node, its first byte, and whether the inspector still shows it. */
interface Target { path: string; node: number; start: number; shown: () => boolean }

/** The element inspector: the element at the caret, its fields, classes and the elements around it. */
export class Inspector extends Model {
  inspection: Inspection | null = null;
  /**
   * The form that edits it: its fields' widgets, labels and help, its
   * drag handles and grid, from the core (API 0.2.12), or from its
   * fields' types alone.
   */
  form: InspectorForm | null = null;
  /** The file it is in. */
  path: string | null = null;
  /** An element around the caret chosen in the breadcrumb, until the caret leaves it. */
  pinned: InspectedElement | null = null;
  private files: string[] = [];
  /** The project's data files a data-file field picks from (#160), which the host keeps. */
  get dataFiles(): readonly string[] {
    return this.files;
  }
  set dataFiles(files: readonly string[]) {
    const sorted = [...files].sort();
    if (sorted.length === this.files.length && sorted.every((f, i) => f === this.files[i])) return;
    this.files = sorted;
    this.changed();
  }
  private readonly latest = new Latest();
  /** The last edit asked for, which the next waits for; it never fails. */
  private queue: Promise<unknown> = Promise.resolve();
  private readonly panels: Panels;
  constructor(panels: Panels) {
    super();
    this.panels = panels;
  }
  /** The place the inspection answers for. */
  private asked: Place | null = null;
  /** Whether the inspection answers for the caret as it is now, not for where it was. */
  current(): boolean {
    const now = this.place();
    const asked = this.asked;
    return now !== null && asked !== null && now.path === asked.path && now.offset === asked.offset && now.end === asked.end;
  }
  /** Where it asks: the pinned element's range, which chooses it, or the caret. */
  place(): Place | null {
    const focus = this.panels.session.focus;
    if (!focus) return null;
    const pin = this.pinned;
    if (pin && this.path === focus.path) return { path: focus.path, offset: pin.range.start, end: pin.range.end };
    return { path: focus.path, offset: focus.offset };
  }
  /** What names the element across redraws: its file and node, or its first byte where it has none. */
  get key(): string {
    const element = this.inspection?.element;
    return `${this.path}:${element?.node ?? `${element?.name}@${element?.range.start}`}`;
  }
  /** Asks again for the element at its place. */
  async refresh(): Promise<void> {
    const answer = await this.latest.run(async () => {
      await this.panels.session.drained();
      const place = this.place();
      if (!place) return { place, found: null, form: null };
      const { core, build, lang } = this.panels;
      const [found, form] = await Promise.all([
        core.inspect(build, place.path, place.offset, place.end),
        core.inspectorForm ? core.inspectorForm(build, place.path, place.offset, place.end, lang) : null,
      ]);
      return { place, found, form };
    });
    if (answer === "stale") return;
    const { place, found, form } = answer.value;
    this.asked = place;
    this.path = place?.path ?? null;
    this.inspection = found;
    this.form = found ? (form ?? formOfFields(found.fields)) : null;
    // The pin follows its element through edits as the core finds it again.
    if (this.pinned && found) this.pinned = found.element;
    this.changed();
  }
  /** The text changed: the pin moves with it. */
  textChanged(event: EditEvent): void {
    const pin = this.pinned;
    if (!pin || event.path !== this.path) return;
    let { start, end } = pin.range;
    for (const change of event.changes) {
      start = mapOffset(start, change, "after");
      end = Math.max(start, mapOffset(end, change, "before"));
    }
    this.pinned = { ...pin, range: { start, end } };
  }
  /** The caret moved: a pin it left is dropped. */
  caretMoved(): void {
    const focus = this.panels.session.focus;
    const pin = this.pinned;
    if (pin && (!focus || focus.path !== this.path || focus.offset < pin.range.start || focus.offset > pin.range.end)) {
      this.pinned = null;
    }
  }
  /** Inspects an element of the breadcrumb (one of `ancestors`), or, given null, the caret's own element again. */
  async choose(element: InspectedElement | null): Promise<void> {
    this.pinned = element;
    await this.panels.refreshAround();
  }
  /**
   * Inspects the element written at `range` of `path`, as a click on the
   * page chose it (`<folio-editor>`'s `folio-choose`: an input, another
   * dynamic element or a live region, which the step editor then edits):
   * the caret moves to where it is written and the inspector holds it
   * until the caret leaves it.
   */
  async inspectElement(path: string, range: { start: number; end: number }, name: string): Promise<void> {
    await this.panels.session.select(path, range.start, range.start);
    this.path = path;
    this.pinned = { name, node: null, range: { start: range.start, end: range.end }, kind: null };
    await this.panels.refreshAround();
  }
  /** Selects the element's source. */
  async select(): Promise<void> {
    const found = this.inspection;
    if (!found || !this.path) return;
    await this.panels.session.select(this.path, found.element.range.start, found.element.range.end);
  }
  /** Whether the call gives the field by position, which removing it by name does not change. */
  byPosition(name: string): boolean {
    return this.inspection?.fields.find((f) => f.name === name)?.written?.positional ?? false;
  }
  /** A field of the form. */
  field(name: string): FormField | null {
    return this.form?.fields.find((f) => f.name === name) ?? null;
  }
  /**
   * Runs an edit of the element shown now once those asked for before it
   * are made and read back, so that a step follows the number typed before
   * it. The edit stays that element's where the inspector has moved on by
   * then, as by a click elsewhere on the page.
   */
  private enqueue(edit: (target: Target) => Promise<boolean>): Promise<boolean> {
    const element = this.inspection?.element;
    const node = element?.node;
    const path = this.path;
    if (!element || !path || node === null || node === undefined) return Promise.resolve(false);
    const target = { path, node, start: element.range.start, shown: shownNow(this) };
    const made = this.queue.then(() => edit(target));
    this.queue = made.catch(() => false);
    return made;
  }
  /** A field of an edit's element as it is now, or null. */
  private async fieldOf(target: Target, name: string): Promise<FormField | null> {
    if (target.shown()) return this.field(name);
    const { core, build, lang, session } = this.panels;
    await session.drained();
    // Within its first name, which no element inside it holds.
    const at = target.start + 1;
    const [found, form] = await Promise.all([
      core.inspect(build, target.path, at),
      core.inspectorForm ? core.inspectorForm(build, target.path, at, undefined, lang) : null,
    ]);
    if (found?.element.node !== target.node) return null;
    return (form ?? formOfFields(found.fields)).fields.find((f) => f.name === name) ?? null;
  }
  private async transact(target: Target, label: string, op: Op): Promise<boolean> {
    const event = await this.panels.session.edit(target.path, label, [op]);
    await this.panels.refreshAround();
    return event !== null && event.changes.length > 0;
  }
  /**
   * Writes a field's value as source text (`3`, `"top"`, `[A]`), where
   * the call gives it, by name or by position, or by name after its
   * other arguments; whether the core made the edit.
   */
  setField(name: string, value: string): Promise<boolean> {
    return this.enqueue((target) => this.write(target, name, value));
  }
  private write(target: Target, name: string, value: string): Promise<boolean> {
    return this.transact(target, `Set ${name}`, { op: "setField", node: target.node, field: name, value });
  }
  /**
   * Writes what a field's widget holds: a number, a string, a choice,
   * markup or a switch's state, as its form's widget writes it; an empty
   * input removes the field. Whether the core made the edit; false, with
   * nothing made, for input that does not fit the widget.
   */
  setInput(name: string, input: string | boolean): Promise<boolean> {
    return this.enqueue(async (target) => {
      const field = await this.fieldOf(target, name);
      if (!field) return false;
      if (input === "") return field.written !== null && this.remove(target, field);
      const value = sourceOf(field, input);
      return value !== null && value !== field.written?.text && this.write(target, name, value);
    });
  }
  /** Steps a number field by one step of its spinner, up or down, within its range. */
  step(name: string, direction: 1 | -1): Promise<boolean> {
    return this.enqueue(async (target) => {
      const field = await this.fieldOf(target, name);
      const value = field && stepped(field, direction);
      return !!value && value !== field.written?.text && this.write(target, name, value);
    });
  }
  /** Removes a field the call gives by name; one given by position is edited, not removed. */
  removeField(name: string): Promise<boolean> {
    return this.enqueue(async (target) => this.remove(target, { name, written: null, ...await this.fieldOf(target, name) }));
  }
  private async remove(target: Target, field: Pick<FormField, "name" | "written">): Promise<boolean> {
    if (target.shown() ? this.byPosition(field.name) : field.written?.positional) return false;
    return this.transact(target, `Remove ${field.name}`, { op: "removeField", node: target.node, field: field.name });
  }
  /** Sets the element's classes. */
  setClasses(classes: string[]): Promise<boolean> {
    return this.enqueue((target) => this.transact(target, "Set classes", { op: "setClass", node: target.node, classes }));
  }
  /** Sets a layout hint, or removes it with null. */
  setHint(hint: string, value: string | null): Promise<boolean> {
    return this.enqueue((target) => this.transact(target, `Set ${hint}`, { op: "setHint", node: target.node, hint, value }));
  }
}

/**
 * Whether the inspector still shows the element it does now. A control
 * pressed while the inspector moves on stays until its click (`PressGate`),
 * and acts only on the element it was drawn for.
 */
export function shownNow(model: Inspector): () => boolean {
  const path = model.path;
  const { node, name, range } = model.inspection?.element ?? { node: null, name: "", range: { start: 0 } };
  return () => {
    const now = model.inspection?.element;
    return now !== undefined && model.path === path && now.node === node
      && (node !== null || (now.name === name && now.range.start === range.start));
  };
}

/** A group of computed properties, as the style panel shows them. */
export interface StyleGroup { group: string; properties: StyleProperty[] }

/** The style panel: the computed style of the inspector's element and where each value comes from. */
export class StylePanel extends Model {
  styles: Styles | null = null;
  /** Shows only properties whose names hold it. */
  query = "";
  /** Shows only properties a declaration sets. */
  declaredOnly = true;
  private readonly latest = new Latest();
  private readonly panels: Panels;
  constructor(panels: Panels) {
    super();
    this.panels = panels;
  }
  /** Asks again for the computed style at the inspector's place. */
  async refresh(): Promise<void> {
    const answer = await this.latest.run(async () => {
      await this.panels.session.drained();
      const place = this.panels.inspector.place();
      return place ? this.panels.core.styles(this.panels.build, place.path, place.offset, place.end) : null;
    });
    if (answer === "stale") return;
    this.styles = answer.value;
    this.changed();
  }
  /** Filters the properties shown. */
  setFilter(filter: { query?: string; declaredOnly?: boolean }): void {
    if (filter.query !== undefined) this.query = filter.query;
    if (filter.declaredOnly !== undefined) this.declaredOnly = filter.declaredOnly;
    this.changed();
  }
  /** The properties shown, by group in the registry's order. */
  groups(): StyleGroup[] {
    const groups: StyleGroup[] = [];
    const query = this.query.trim().toLowerCase();
    for (const p of this.styles?.properties ?? []) {
      if (this.declaredOnly && p.source !== "declared") continue;
      if (query && !p.name.toLowerCase().includes(query)) continue;
      let group = groups.find((g) => g.group === p.group);
      if (!group) groups.push(group = { group: p.group, properties: [] });
      group.properties.push(p);
    }
    return groups;
  }
  /** Tells the views to show a declaration in its file; whether it is in one. */
  reveal(declaration: StyleDeclaration): boolean {
    if (!declaration.path || !declaration.range) return false;
    this.panels.emit({ kind: "reveal", path: declaration.path, range: declaration.range });
    return true;
  }
}

/** An insert menu's section: the items of one origin. */
export interface InsertGroup { detail: string; items: InsertItem[] }

/**
 * The insert menu: the elements a call can make and the components'
 * ready-made entries (a question with two parts), filtered, inserted at
 * the caret by an `insertElement` operation.
 */
export class InsertMenu extends Model {
  items: InsertItem[] = [];
  query = "";
  private readonly panels: Panels;
  constructor(panels: Panels) {
    super();
    this.panels = panels;
  }
  /** Reads the project's elements and entries again. */
  async refresh(): Promise<void> {
    await this.panels.session.drained();
    const { core, lang } = this.panels;
    const menu = core.insertMenu ? await core.insertMenu(lang) : [];
    this.items = menu.length > 0
      ? menu.map(itemOfEntry)
      : (await core.insertable()).map(itemOfInsertable);
    this.changed();
  }
  /** Filters the menu. */
  setQuery(query: string): void {
    this.query = query;
    this.changed();
  }
  /** The items shown: names or labels starting with the query first, then those holding it. */
  filtered(): InsertItem[] {
    const q = this.query.trim().toLowerCase();
    if (!q) return [...this.items];
    const words = (i: InsertItem) => [i.name.toLowerCase(), i.name.toLowerCase().split(".").pop() ?? "", i.label.toLowerCase()];
    const starts = this.items.filter((i) => words(i).some((w) => w.startsWith(q)));
    const holds = this.items.filter((i) => !starts.includes(i) && words(i).some((w) => w.includes(q)));
    return [...starts, ...holds];
  }
  /** The items shown, by origin. */
  groups(): InsertGroup[] {
    const groups: InsertGroup[] = [];
    for (const item of this.filtered()) {
      let group = groups.find((g) => g.detail === item.detail);
      if (!group) groups.push(group = { detail: item.detail, items: [] });
      group.items.push(item);
    }
    return groups;
  }
  /**
   * Inserts the call of `item` and puts the caret in its body, selecting
   * the body's placeholder text where an entry writes some: an inline
   * element or a note at the caret, around the selection where it has an
   * empty body; a block or float after the caret's block, in the body that
   * holds it (`blockEnd`), and a slide after the top-level block, a blank
   * line on each side, its body's lines at the block's indentation. Its
   * required fields are written with placeholders. Whether the core made
   * the edit.
   */
  async insert(item: InsertItem | Insertable): Promise<boolean> {
    const given: InsertItem = "entry" in item ? item : itemOfInsertable(item);
    const session = this.panels.session;
    await session.drained();
    const focus = session.focus;
    const text = focus ? session.text(focus.path) : null;
    if (!focus || text === null) return false;
    // An input's name, which its scope gives once; checked in this file.
    const input = given.detail === "component `inputs`";
    const it: InsertItem = input ? { ...given, fields: uniqueNames(text, given.fields) } : given;
    const path = focus.path;
    const label = `Insert ${it.entry === null ? it.name : it.label}`;
    const inline = it.kind === "inline" || it.kind === "note";
    const range = session.range();
    if (inline && it.text === "" && it.wraps && range && range.path === path) {
      // Around the selection; with fields, the call written around it.
      const op: Op = it.fields.length === 0
        ? { op: "wrapIn", range: { start: range.start, end: range.end }, callee: it.name }
        : {
          op: "insertElement", at: range.start, callee: it.name, fields: it.fields, body: session.selectedText(),
        };
      const ops: Op[] = op.op === "wrapIn" ? [op] : [{ op: "editSource", range: { start: range.start, end: range.end }, text: "" }, op];
      const event = await session.edit(path, label, ops);
      await this.panels.refreshAround();
      return event !== null && event.changes.length > 0;
    }
    if (it.source) {
      // Source of its own at the caret: a selected number becomes its
      // value, other selected text stays, with the source after it.
      const mine = range && range.path === path ? range : null;
      const selected = mine ? session.selectedText() : "";
      const out = sourceText(it.source, selected);
      // A selected number's spaces stay where they are.
      const lead = out.replaces ? byteLength(selected.slice(0, selected.length - selected.trimStart().length)) : 0;
      const trail = out.replaces ? byteLength(selected.slice(selected.trimEnd().length)) : 0;
      const start = mine ? (out.replaces ? mine.start + lead : mine.end) : focus.offset;
      const end = mine && out.replaces ? mine.end - trail : start;
      const prev = text.slice(0, utf16At(text, start)).slice(-1);
      const before = !out.replaces && mine && mine.end > mine.start && /[\p{L}\p{N}]/u.test(prev) ? " " : "";
      // Checked by the core to read as one call in markup: never inside a
      // string, code or maths.
      const ops: Op[] = before ? [{ op: "insertText", at: start, text: before }] : [];
      const at = start + byteLength(before);
      ops.push({ op: "insertCall", range: before ? { start: at, end: at } : { start, end }, source: out.text });
      const event = await session.edit(path, label, ops, {
        caret: ({ changes }) => {
          const base = writtenAt(changes, out.text) ?? start + byteLength(before);
          const [anchor, focus] = out.caret.map((c) => base + byteLength(out.text.slice(0, c))) as [number, number];
          return { anchor, focus };
        },
      });
      if (!event || event.changes.length === 0) return false;
      await this.panels.refreshAround();
      return true;
    }
    const nl = text.includes("\r\n") ? "\r\n" : "\n";
    let at = range && range.path === path ? range.end : focus.offset;
    let before = "";
    let after = "";
    let indent = "";
    if (inline && range && range.path === path && range.end > range.start) {
      // Beside the selection it does not wrap, apart from the word before.
      const prev = text.slice(0, utf16At(text, at)).slice(-1);
      if (/[\p{L}\p{N}]/u.test(prev)) before = " ";
    }
    if (!inline) {
      // The end of the caret's block, in the body it is in (a slide after
      // the top-level block it is in): the next blank line, the line before
      // the body's `]`, or the end; with the file's own line breaks.
      const top = it.kind === "slide";
      // Never inside a call of the same element: a question after the
      // question the caret is in; a slide after the slide the caret is in,
      // in the body around it (`#in-variant(..)[..]`), else at the top level.
      const end = blockEnd(text, utf16At(text, at), top, top ? "slide" : it.name);
      // The indentation of the block's own line, or of the last body's `]`
      // it passed.
      const from = end.passed ?? utf16At(text, at);
      const lineStart = text.lastIndexOf("\n", from - 1) + 1;
      indent = top && end.passed === null ? "" : /^[ \t]*/.exec(text.slice(lineStart))?.[0] ?? "";
      if (end.at < text.length) {
        at = byteAt(text, end.at);
        before = nl + nl + indent;
        // Before a `]` on the body's last line: the `]` on a line of its own.
        if (end.own) after = nl;
      } else {
        at = byteLength(text);
        const ends = text.endsWith(nl + nl) || text === "" ? "" : text.endsWith(nl) ? nl : nl + nl;
        before = ends + indent;
        after = nl;
      }
    }
    const body = it.text === null ? null : it.text.split("\n").join(nl + indent);
    const ops: Op[] = [];
    if (before || after) ops.push({ op: "editSource", range: { start: at, end: at }, text: before + after });
    const callAt = at + byteLength(before);
    ops.push({ op: "insertElement", at: callAt, callee: it.name, fields: it.fields, body });
    const call = callOf(it, indent, nl);
    let caret = caretIn(call, headOf(it).length);
    if (it.text !== null && it.caret !== undefined) {
      // After the head and its `[`, the text up to there as it is written.
      const place = headOf(it).length + 1 + indented(it.text.slice(0, it.caret), indent, nl).length;
      caret = { start: place, end: place };
    }
    // Put there with the edit, so that what is typed meanwhile goes there.
    const event = await session.edit(path, label, ops, {
      caret: ({ changes }) => {
        const base = writtenAt(changes, call) ?? callAt;
        return { anchor: base + byteLength(call.slice(0, caret.start)), focus: base + byteLength(call.slice(0, caret.end)) };
      },
    });
    if (!event || event.changes.length === 0) return false;
    await this.panels.refreshAround();
    return true;
  }
}

/** The text of a call of `item` with placeholders, and where in it the caret goes, in bytes. */
export function callText(item: Pick<Insertable, "name" | "required" | "body">): { text: string; caret: number } {
  const it = itemOfInsertable({ ...item, detail: "", kind: "block" });
  const text = callOf(it);
  return { text, caret: byteLength(text.slice(0, caretIn(text, headOf(it).length).start)) };
}

/** A slide of the step strip with its pages. */
export interface StripSlide { index: number; title: string | null; label: string | null; pages: DeckPage[] }

/** The step strip: the slides and steps of a deck build, and the page shown. */
export class StepStrip extends Model {
  manifest: DeckManifest | null = null;
  private readonly latest = new Latest();
  private readonly panels: Panels;
  constructor(panels: Panels) {
    super();
    this.panels = panels;
  }
  /** Reads the deck's manifest again; none for a build without slides. */
  async refresh(): Promise<void> {
    const answer = await this.latest.run(async () => {
      await this.panels.session.drained();
      return this.panels.core.deckManifest(this.panels.build);
    });
    if (answer === "stale") return;
    this.manifest = answer.value;
    this.changed();
  }
  /** The slides with their pages, in order. */
  slides(): StripSlide[] {
    const m = this.manifest;
    if (!m) return [];
    return m.slides.map((s) => ({
      index: s.index,
      title: s.title,
      label: s.label,
      pages: m.pages.filter((p) => p.slide === s.index),
    }));
  }
  /**
   * The manifest's page each page of the session's layout shows, or null
   * where the two cannot be matched (as while one of them is being made
   * again). A live build lays out every page the manifest lists; an
   * editor may lay out only the step pages, without frames and samples;
   * a PDF build's editor lays out each slide once, at its last step, a page
   * a part.
   */
  private shown(): DeckManifest["pages"] | null {
    const m = this.manifest;
    if (!m) return null;
    const laid = this.panels.session.view().lists.length;
    if (laid === m.pages.length) return m.pages;
    const steps = m.pages.filter((p) => p.kind === "step");
    if (laid === steps.length) return steps;
    const lastStep = new Map<number, number>();
    for (const p of steps) lastStep.set(p.slide, Math.max(lastStep.get(p.slide) ?? 0, p.step));
    const last = steps.filter((p) => p.step === lastStep.get(p.slide));
    return last.length === laid ? last : null;
  }
  /** The manifest's page the caret is on, or null. */
  get current(): number | null {
    const page = this.panels.session.view().caret?.page ?? null;
    if (page === null) return null;
    return this.shown()?.[page]?.index ?? null;
  }
  /** The page shown may have changed: tells the strip's view. */
  follow(): void {
    this.changed();
  }
  /** Tells the views to show a page of the manifest: the session's page that shows it. */
  choose(index: number): void {
    const shown = this.shown();
    const chosen = this.manifest?.pages.find((p) => p.index === index);
    if (!shown || !chosen) return;
    // The page itself, else the page of its slide's part that the layout shows.
    let page = shown.findIndex((p) => p.index === index);
    if (page < 0) page = shown.findIndex((p) => p.slide === chosen.slide && (p.part ?? 0) === (chosen.part ?? 0));
    if (page < 0) page = shown.findIndex((p) => p.slide === chosen.slide);
    if (page >= 0) this.panels.emit({ kind: "page", index: page });
  }
}

/**
 * The page of `now` that shows what page `index` of `drawn` did: the same
 * step of the same slide, where slides or steps were added or taken away
 * since `drawn` was shown. Null where it is gone.
 */
export function pageNow(drawn: DeckManifest, index: number, now: DeckManifest | null): DeckPage | null {
  const page = drawn.pages.find((p) => p.index === index);
  const slide = page && now ? slideNow(drawn, page.slide, now) : null;
  if (!page || !now || slide === null) return null;
  const like = (m: DeckManifest, of: number) => m.pages.filter((p) => p.slide === of && p.kind === page.kind
    && p.step === page.step && (p.part ?? 0) === (page.part ?? 0));
  return like(now, slide)[like(drawn, page.slide).indexOf(page)] ?? null;
}

/** The index in `now` of slide `index` of `drawn`, by the element that makes it; null where it is gone. */
export function slideNow(drawn: DeckManifest, index: number, now: DeckManifest | null): number | null {
  const node = drawn.slides.find((s) => s.index === index)?.node;
  if (node === undefined || node === null) return now?.slides.some((s) => s.index === index) ? index : null;
  const by = (m: DeckManifest) => m.slides.filter((s) => s.node === node).map((s) => s.index);
  return now ? by(now)[by(drawn).indexOf(index)] ?? null : null;
}

/** What `Panels` is made with. */
export interface PanelsOptions {
  /** How long to wait after the text changes before checking again, in ms (default 300). */
  checkDelay?: number;
  /** How long to wait after the caret moves before asking again, in ms (default 60). */
  caretDelay?: number;
  /** The language of the panels' words that components give, as a BCP 47 tag (default `en`). */
  lang?: string;
}

/**
 * The panels of one editing session: the variant switcher, diagnostics,
 * inspector, style panel, insert menu and step strip, kept in step. `build`
 * is the build edited, the same object an `addonCore` of `@folio/editor`
 * lays out, which the switcher changes in place.
 */
export class Panels {
  readonly session: EditorSession;
  readonly core: PanelsCore;
  readonly build: Build;
  /** The language of the words components give: form labels, help and menu entries. */
  readonly lang: string;
  readonly builds: BuildSwitcher;
  readonly diagnostics: DiagnosticsPanel;
  readonly inspector: Inspector;
  readonly styles: StylePanel;
  readonly insert: InsertMenu;
  readonly steps: StepStrip;
  private readonly listeners = new Set<(event: PanelsEvent) => void>();
  private readonly timers = new Map<string, ReturnType<typeof setTimeout>>();
  private readonly pending = new Set<Promise<unknown>>();
  private readonly checkDelay: number;
  private readonly caretDelay: number;
  private readonly unsubscribe: () => void;

  constructor(session: EditorSession, core: PanelsCore, build: Partial<Build> = {}, options: PanelsOptions = {}) {
    this.session = session;
    this.core = core;
    this.build = build as Build;
    this.build.target ??= "pdf";
    this.build.variant ??= null;
    this.build.version ??= null;
    this.checkDelay = options.checkDelay ?? 300;
    this.caretDelay = options.caretDelay ?? 60;
    this.lang = options.lang ?? "en";
    this.builds = new BuildSwitcher(this);
    this.diagnostics = new DiagnosticsPanel(this);
    this.inspector = new Inspector(this);
    this.styles = new StylePanel(this);
    this.insert = new InsertMenu(this);
    this.steps = new StepStrip(this);
    this.unsubscribe = session.subscribe((change) => {
      if (change.kind === "text") {
        if (change.event) this.inspector.textChanged(change.event);
        this.later("text", this.checkDelay, () => [this.diagnostics.refresh(), this.steps.refresh()]);
        this.later("caret", this.caretDelay, () => this.around());
      } else if (change.kind === "selection") {
        this.inspector.caretMoved();
        this.steps.follow();
        this.later("caret", this.caretDelay, () => this.around());
      } else if (change.kind === "layout") {
        this.steps.follow();
      }
    });
  }

  /** Listens to what the panels tell views to show; returns a function that stops. */
  subscribe(listener: (event: PanelsEvent) => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  /** Tells the views something. */
  emit(event: PanelsEvent): void {
    for (const listener of this.listeners) {
      try {
        listener(event);
      } catch {
        // A view that throws does not stop the others.
      }
    }
  }

  /** Reads everything again: builds, elements, diagnostics, the deck and the caret's element. */
  refreshAll(): Promise<void> {
    return this.track([
      this.builds.refresh(), this.insert.refresh(), this.diagnostics.refresh(), this.steps.refresh(), this.around(),
    ]);
  }

  /** Asks again about the caret's element: the inspector, then its style. */
  refreshAround(): Promise<void> {
    return this.track([this.around()]);
  }

  /**
   * Shows where what is written at byte `byte` of `path` is defined: the
   * first place in a source as a `reveal`, else an element's schema page as
   * a `schema` event. Resolves with whether there was one; false also
   * where the core cannot tell (before API 0.2.14).
   */
  async goToDefinition(path: string, byte: number): Promise<boolean> {
    const core = this.core;
    if (!core.definition) return false;
    await this.session.drained();
    const found = await core.definition(path, byte);
    const source = found.find((d) => d.kind === "source");
    if (source && source.kind === "source") {
      this.emit({ kind: "reveal", path: source.path, range: source.range });
      return true;
    }
    const schema = found.find((d) => d.kind === "schema");
    if (schema && schema.kind === "schema") {
      this.emit({ kind: "schema", name: schema.name, text: schema.text });
      return true;
    }
    return false;
  }

  /**
   * Renames the label written at byte `byte` of `path` to `to`, in every
   * file that names it: each file's edits one transaction of the session,
   * an undo step of that file. Resolves with the files changed, or with
   * the reason it was refused (an `error` event too).
   */
  async rename(path: string, byte: number, to: string): Promise<{ files: string[] } | { error: string }> {
    const core = this.core;
    if (!core.rename) return { error: "this core cannot rename labels" };
    const session = this.session;
    await session.drained();
    // The text the core's answer is about: edits made while it is on its
    // way move its ranges (`editAgainst`).
    const asked = session.text(path);
    let renaming;
    try {
      renaming = await core.rename(path, byte, to);
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      this.emit({ kind: "error", error });
      return { error: message };
    }
    const label = `Rename ${renaming.from} to ${renaming.to}`;
    // Every file opened first, so that a file that cannot open stops the
    // rename before anything is changed. Each file's edits are made against
    // its text as it stood when the core answered (the asking file's, when
    // it was asked), so edits made meanwhile move them, or refuse them.
    const against = new Map<string, string>();
    for (const file of renaming.files) {
      const text = file.path === path && asked !== null ? asked
        : session.text(file.path) ?? await session.load(file.path);
      if (text === null) {
        const error = new Error(`the label could not be renamed: ${file.path} did not open`);
        this.emit({ kind: "error", error });
        return { error: error.message };
      }
      against.set(file.path, text);
    }
    const files: string[] = [];
    for (const file of renaming.files) {
      // Last first, so that each range is where the edits before left it.
      const ops = file.edits.slice().reverse()
        .map((edit) => ({ op: "editSource" as const, range: edit.range, text: edit.text }));
      if (ops.length === 0) continue;
      if (!await session.editAgainst(file.path, against.get(file.path)!, label, ops)) {
        // Edits made meanwhile overlap the label: what was renamed is
        // said, and each file's step can be undone.
        const done = files.length > 0 ? ` (renamed in ${files.join(", ")}; undo there to put it back)` : "";
        const error = new Error(`the label could not be renamed in ${file.path}: it changed meanwhile${done}`);
        this.emit({ kind: "error", error });
        return { error: error.message };
      }
      files.push(file.path);
    }
    return { files };
  }

  /**
   * *Edit source* from the pages (SPEC §12.4): shows, as a `reveal`, where
   * what page `page` of the build shows at `x`, `y` (points from its
   * top-left corner) is edited: the text itself, or the call, definition,
   * loop or data-file row that made it. Resolves with what the core
   * found, or null where nothing of a source is drawn there or the core
   * cannot tell (before API 0.2.14).
   */
  async editSource(page: number, x: number, y: number): Promise<SourceAt | null> {
    const core = this.core;
    if (!core.sourceAt) return null;
    await this.session.drained();
    const found = await core.sourceAt(this.build, page, x, y);
    if (found) this.emit({ kind: "reveal", path: found.jump.path, range: found.jump.range });
    return found;
  }

  /** Resolves once every request made so far has been answered. */
  async settled(): Promise<void> {
    while (this.timers.size > 0 || this.pending.size > 0) {
      for (const [key, timer] of this.timers) {
        // A request waiting for its delay is made now.
        clearTimeout(timer);
        this.timers.delete(key);
        this.fire(key);
      }
      await Promise.allSettled([...this.pending]);
    }
  }

  /** Stops following the session. */
  dispose(): void {
    this.unsubscribe();
    for (const timer of this.timers.values()) clearTimeout(timer);
    this.timers.clear();
    this.listeners.clear();
  }

  private async around(): Promise<void> {
    await this.inspector.refresh();
    await this.styles.refresh();
  }

  private readonly tasks = new Map<string, () => Promise<unknown> | Promise<unknown>[]>();

  private later(key: string, delay: number, task: () => Promise<unknown> | Promise<unknown>[]): void {
    const old = this.timers.get(key);
    if (old) clearTimeout(old);
    this.tasks.set(key, task);
    this.timers.set(key, setTimeout(() => {
      this.timers.delete(key);
      this.fire(key);
    }, delay));
  }

  private fire(key: string): void {
    const task = this.tasks.get(key);
    this.tasks.delete(key);
    if (!task) return;
    const made = task();
    void this.track(Array.isArray(made) ? made : [made]);
  }

  private track(tasks: Promise<unknown>[]): Promise<void> {
    const all = Promise.all(tasks).then(() => undefined, (error) => this.emit({ kind: "error", error }));
    this.pending.add(all);
    void all.finally(() => this.pending.delete(all));
    return all;
  }
}
