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
import { byteAt, byteLength, mapOffset, utf16At } from "@folio/editor";
import type {
  Build, ByteRange, DeckManifest, DeckPage, Diagnostic, Inspection, InspectedElement, Insertable,
  PanelsCore, StyleDeclaration, StyleProperty, Styles,
} from "./core.ts";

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
  if (type.startsWith("choice(")) return /^choice\(("(?:[^"\\]|\\.)*")/.exec(type)?.[1] ?? "none";
  if (type.startsWith("array")) return "()";
  if (type.startsWith("dictionary")) return "(:)";
  return "none";
}

/** The element inspector: the element at the caret, its fields, classes and the elements around it. */
export class Inspector extends Model {
  inspection: Inspection | null = null;
  /** The file it is in. */
  path: string | null = null;
  /** An element around the caret chosen in the breadcrumb, until the caret leaves it. */
  pinned: InspectedElement | null = null;
  private readonly latest = new Latest();
  private readonly panels: Panels;
  constructor(panels: Panels) {
    super();
    this.panels = panels;
  }
  /** Where it asks: the pinned element's range, which chooses it, or the caret. */
  place(): Place | null {
    const focus = this.panels.session.focus;
    if (!focus) return null;
    const pin = this.pinned;
    if (pin && this.path === focus.path) return { path: focus.path, offset: pin.range.start, end: pin.range.end };
    return { path: focus.path, offset: focus.offset };
  }
  /** Asks again for the element at its place. */
  async refresh(): Promise<void> {
    const answer = await this.latest.run(async () => {
      await this.panels.session.drained();
      const place = this.place();
      if (!place) return { place, found: null };
      return { place, found: await this.panels.core.inspect(this.panels.build, place.path, place.offset, place.end) };
    });
    if (answer === "stale") return;
    const { place, found } = answer.value;
    this.path = place?.path ?? null;
    this.inspection = found;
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
  /** Selects the element's source. */
  async select(): Promise<void> {
    const found = this.inspection;
    if (!found || !this.path) return;
    await this.panels.session.select(this.path, found.element.range.start, found.element.range.end);
  }
  /** Whether the call gives the field by position, which setting or removing it by name does not change. */
  byPosition(name: string): boolean {
    return this.inspection?.fields.find((f) => f.name === name)?.written?.positional ?? false;
  }
  private async transact(label: string, op: (node: number) => Op, field?: string): Promise<boolean> {
    const found = this.inspection;
    const node = found?.element.node;
    if (!found || !this.path || node === null || node === undefined) return false;
    if (field !== undefined && this.byPosition(field)) return false;
    const event = await this.panels.session.edit(this.path, label, [op(node)]);
    await this.panels.refreshAround();
    return event !== null && event.changes.length > 0;
  }
  /**
   * Writes a field's value as source text (`3`, `"top"`, `[A]`); whether
   * the core made the edit. A field the call gives by position is edited
   * in the text: false, nothing made.
   */
  setField(name: string, value: string): Promise<boolean> {
    return this.transact(`Set ${name}`, (node) => ({ op: "setField", node, field: name, value }), name);
  }
  /** Removes a field the call gives by name. */
  removeField(name: string): Promise<boolean> {
    return this.transact(`Remove ${name}`, (node) => ({ op: "removeField", node, field: name }), name);
  }
  /** Sets the element's classes. */
  setClasses(classes: string[]): Promise<boolean> {
    return this.transact("Set classes", (node) => ({ op: "setClass", node, classes }));
  }
  /** Sets a layout hint, or removes it with null. */
  setHint(hint: string, value: string | null): Promise<boolean> {
    return this.transact(`Set ${hint}`, (node) => ({ op: "setHint", node, hint, value }));
  }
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

/** An insert menu's section: the elements of one origin. */
export interface InsertGroup { detail: string; items: Insertable[] }

/** The insert menu: the elements a call can make, filtered, inserted at the caret. */
export class InsertMenu extends Model {
  items: Insertable[] = [];
  query = "";
  private readonly panels: Panels;
  constructor(panels: Panels) {
    super();
    this.panels = panels;
  }
  /** Reads the project's elements again. */
  async refresh(): Promise<void> {
    await this.panels.session.drained();
    this.items = await this.panels.core.insertable();
    this.changed();
  }
  /** Filters the menu. */
  setQuery(query: string): void {
    this.query = query;
    this.changed();
  }
  /** The elements shown: names starting with the query first, then those holding it. */
  filtered(): Insertable[] {
    const q = this.query.trim().toLowerCase();
    if (!q) return [...this.items];
    const short = (i: Insertable) => i.name.toLowerCase().split(".").pop() ?? "";
    const starts = this.items.filter((i) => i.name.toLowerCase().startsWith(q) || short(i).startsWith(q));
    const holds = this.items.filter((i) => !starts.includes(i) && i.name.toLowerCase().includes(q));
    return [...starts, ...holds];
  }
  /** The elements shown, by origin. */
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
   * Inserts a call of `item` and puts the caret in its body: an inline
   * element or a note at the caret, around the selection where it has a
   * body; a block, float or slide after the caret's block, a blank line
   * on each side. Its required fields are written with placeholders.
   * Whether the core made the edit.
   */
  async insert(item: Insertable): Promise<boolean> {
    const session = this.panels.session;
    await session.drained();
    const focus = session.focus;
    const text = focus ? session.text(focus.path) : null;
    if (!focus || text === null) return false;
    const path = focus.path;
    const label = `Insert ${item.name}`;
    const inline = item.kind === "inline" || item.kind === "note";
    const range = session.range();
    if (inline && item.body !== "none" && range && range.path === path) {
      // Around the selection; with required fields, written with their
      // placeholders as the call's head.
      const op: Op = item.required.length === 0
        ? { op: "wrapIn", range: { start: range.start, end: range.end }, callee: item.name }
        : {
          op: "editSource",
          range: { start: range.start, end: range.end },
          text: `${callText(item).text.slice(0, -2)}[${session.selectedText()}]`,
        };
      const event = await session.edit(path, label, [op]);
      await this.panels.refreshAround();
      return event !== null && event.changes.length > 0;
    }
    const call = callText(item);
    let at = range && range.path === path ? range.end : focus.offset;
    let before = "";
    let after = "";
    if (!inline) {
      // The end of the caret's block: the next blank line, or the end; with
      // the file's own line breaks.
      const nl = text.includes("\r\n") ? "\r\n" : "\n";
      const blank = /\r?\n[ \t]*\r?\n/g;
      blank.lastIndex = utf16At(text, at);
      const found = blank.exec(text);
      if (found) {
        at = byteAt(text, found.index);
        before = nl + nl;
      } else {
        at = byteLength(text);
        const ends = text.endsWith(nl + nl) || text === "" ? "" : text.endsWith(nl) ? nl : nl + nl;
        before = ends;
        after = nl;
      }
    }
    const inserted = before + call.text + after;
    const event = await session.edit(path, label, [{ op: "editSource", range: { start: at, end: at }, text: inserted }]);
    if (!event || event.changes.length === 0) return false;
    const caret = at + byteLength(before) + call.caret;
    await session.select(path, caret, caret);
    await this.panels.refreshAround();
    return true;
  }
}

/** The text of a call of `item` with placeholders, and where in it the caret goes, in bytes. */
export function callText(item: Insertable): { text: string; caret: number } {
  const fields = item.required.map((f) => `${f.name}: ${placeholder(f.type)}`).join(", ");
  const head = `#${item.name}` + (fields || item.body === "none" ? `(${fields})` : "");
  if (item.body === "none") return { text: head, caret: byteLength(head) };
  return { text: `${head}[]`, caret: byteLength(head) + 1 };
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
  /** The page the caret is on, or null. */
  get current(): number | null {
    return this.panels.session.view().caret?.page ?? null;
  }
  /** The page shown may have changed: tells the strip's view. */
  follow(): void {
    this.changed();
  }
  /** Tells the views to show a page. */
  choose(index: number): void {
    this.panels.emit({ kind: "page", index });
  }
}

/** What `Panels` is made with. */
export interface PanelsOptions {
  /** How long to wait after the text changes before checking again, in ms (default 300). */
  checkDelay?: number;
  /** How long to wait after the caret moves before asking again, in ms (default 60). */
  caretDelay?: number;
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
