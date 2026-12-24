// The style panel's editing (SPEC §5.4, §5.5, §12.4, #152): the core's
// end of style edits (`StyleCore`, as `folio-node`'s `Project` answers
// them from API 0.2.11), and `StyleEditor`, the headless model of a style
// panel that edits rules and formats one element as the project's mode
// allows. The master editor is `masters.ts`.
//
// The core never edits: it answers with a change, one replacement per
// file of the text it holds, and the model makes each as an `editSource`
// operation through the `EditorSession`, so the page view, the source pane
// and undo see it like any other edit (one undo step per file).

import { Connection, serve } from "@folio/client";
import type { EditorSession } from "@folio/editor";
import { byteLength, utf16At } from "@folio/editor";
import type { Build, ByteRange } from "./core.ts";
import { Model } from "./models.ts";
import { Refusals } from "./press.ts";
import type { Panels } from "./models.ts";

/** A replacement of a byte range of a file's text. */
export interface FileChange { path: string; range: ByteRange; text: string }

/** What a style edit changes: at most one replacement per file. */
export interface StyleChange {
  files: FileChange[];
  /** The label generated for an element that had none. */
  label: string | null;
}

/** A declaration of a rule. */
export interface SheetDeclaration {
  /** `space-before`, `multicol.columns`. */
  property: string;
  /** As written. */
  value: string;
  range: ByteRange;
  valueRange: ByteRange;
}

/** A rule of a stylesheet. */
export interface SheetRule {
  path: string;
  /** The package whose stylesheet it is, which the project cannot change: only among the masters. */
  package?: string | null;
  /** Its start names it. */
  range: ByteRange;
  kind: "style" | "slide-master" | "placeholder" | "slide-layout";
  /** Its selectors as written; a slide master's, layout's or placeholder's name. */
  selector: string;
  /** The slide master of a placeholder rule. */
  master: string | null;
  /** The overlays around it, outermost first: `variant markscheme`. */
  scopes: string[];
  declarations: SheetDeclaration[];
}

/** A rule to edit: one that starts at a byte of a sheet, or the last rule for a selector, made where there is none. */
export type RuleRef =
  | { path: string; start: number }
  | { path: string; selector: string; scopes?: string[] };

/** How the project lets an editor format one element alone (the table of SPEC §5.5). */
export type ElementFormatting =
  | { kind: "overrides" }
  | { kind: "id-rule"; sheet: string }
  | { kind: "classes-only" };

/** The styles an editor can change of an element. */
export interface ElementStyle {
  name: string;
  label: string | null;
  classes: string[];
  range: ByteRange;
  /** Whether it is written as a call, which can carry overrides and classes. */
  call: boolean;
  formatting: ElementFormatting;
  /** The project's rules that apply to it, weakest first. */
  rules: SheetRule[];
  /** New rules a panel can offer: for its element, its classes, its label. */
  suggestions: RuleRef[];
}

/** Where a promoted override goes. */
export type PromoteTo = { kind: "id" } | { kind: "class"; name: string; sheet?: string };

/** A page master, as its selector names it. */
export interface PageMasterName { kind: "default" | "pseudo" | "named"; name?: string; selector: string }

/** What the master editor sets a property of. */
export type MasterTarget =
  | { kind: "page"; master: string; part?: "header" | "footer" }
  | { kind: "slide"; name: string; placeholder?: string }
  | { kind: "layout"; name: string };

/** The masters of a project's stylesheets. */
export interface Masters {
  pages: { master: PageMasterName; rules: SheetRule[]; header: SheetRule[]; footer: SheetRule[] }[];
  slides: { name: string; rules: SheetRule[]; placeholders: SheetRule[] }[];
  layouts: SheetRule[];
  /** The properties of the `page` group. */
  pageProperties: string[];
  /** The properties of the `slides` group. */
  slideProperties: string[];
}

type Maybe<T> = T | Promise<T>;

/** What the style editor and the master editor ask of a core. Edits answer with changes and change nothing. */
export interface StyleCore {
  stylesheets(): Maybe<string[]>;
  styleRules(path: string): Maybe<SheetRule[]>;
  setDeclaration(rule: RuleRef, property: string, value: string | null): Maybe<StyleChange>;
  elementStyle(build: Build, path: string, byte: number, end?: number): Maybe<ElementStyle | null>;
  formatElement(build: Build, path: string, byte: number, end: number | undefined, property: string,
    value: string | null): Maybe<StyleChange>;
  promote(path: string, byte: number, to: PromoteTo): Maybe<StyleChange>;
  masters(): Maybe<Masters>;
  setMasterProperty(sheet: string | null, target: MasterTarget, property: string, value: string | null): Maybe<StyleChange>;
}

/** The parts of `folio-node`'s `Project` (API 0.2.11) the style editors use. */
export interface AddonStyleProject {
  stylesheets(): string[];
  styleRules(path: string): unknown;
  setDeclaration(rule: unknown, property: string, value: string | null): unknown;
  elementStyle(target: string, variant: string | null, path: string, byte: number, end?: number | null): unknown;
  formatElement(target: string, variant: string | null, path: string, byte: number, end: number | null,
    property: string, value: string | null): unknown;
  promote(path: string, byte: number, to: unknown): unknown;
  masters(): unknown;
  setMasterProperty(sheet: string | null, target: unknown, property: string, value: string | null): unknown;
}

/** The style editors' core on a `folio-node` `Project` (API 0.2.11 or later). */
export function addonStyleCore(project: AddonStyleProject): StyleCore {
  return {
    stylesheets: () => project.stylesheets(),
    styleRules: (path) => project.styleRules(path) as SheetRule[],
    setDeclaration: (rule, property, value) => project.setDeclaration(rule, property, value) as StyleChange,
    elementStyle: (b, path, byte, end) =>
      project.elementStyle(b.target, b.variant, path, byte, end ?? null) as ElementStyle | null,
    formatElement: (b, path, byte, end, property, value) =>
      project.formatElement(b.target, b.variant, path, byte, end ?? null, property, value) as StyleChange,
    promote: (path, byte, to) => project.promote(path, byte, to) as StyleChange,
    masters: () => project.masters() as Masters,
    setMasterProperty: (sheet, target, property, value) =>
      project.setMasterProperty(sheet, target, property, value) as StyleChange,
  };
}

/** Serves `core` on the core's end of `port`; returns a function that stops serving. */
export function serveStyleCore(port: MessagePort, core: StyleCore): () => void {
  return serve(port, {
    stylesheets: () => core.stylesheets(),
    styleRules: (path: string) => core.styleRules(path),
    setDeclaration: (rule: RuleRef, property: string, value: string | null) => core.setDeclaration(rule, property, value),
    elementStyle: (build: Build, path: string, byte: number, end?: number) => core.elementStyle(build, path, byte, end),
    formatElement: (build: Build, path: string, byte: number, end: number | undefined, property: string, value: string | null) =>
      core.formatElement(build, path, byte, end, property, value),
    promote: (path: string, byte: number, to: PromoteTo) => core.promote(path, byte, to),
    masters: () => core.masters(),
    setMasterProperty: (sheet: string | null, target: MasterTarget, property: string, value: string | null) =>
      core.setMasterProperty(sheet, target, property, value),
  });
}

/** A style core on the far end of a port. */
export class StyleCoreClient implements StyleCore {
  private readonly connection: Connection;
  constructor(port: MessagePort) { this.connection = new Connection(port); }
  private call<T>(method: string, ...args: unknown[]): Promise<T> { return this.connection.call<T>(0, method, args); }
  stylesheets() { return this.call<string[]>("stylesheets"); }
  styleRules(path: string) { return this.call<SheetRule[]>("styleRules", path); }
  setDeclaration(rule: RuleRef, property: string, value: string | null) {
    return this.call<StyleChange>("setDeclaration", rule, property, value);
  }
  elementStyle(build: Build, path: string, byte: number, end?: number) {
    return this.call<ElementStyle | null>("elementStyle", build, path, byte, end);
  }
  formatElement(build: Build, path: string, byte: number, end: number | undefined, property: string, value: string | null) {
    return this.call<StyleChange>("formatElement", build, path, byte, end, property, value);
  }
  promote(path: string, byte: number, to: PromoteTo) { return this.call<StyleChange>("promote", path, byte, to); }
  masters() { return this.call<Masters>("masters"); }
  setMasterProperty(sheet: string | null, target: MasterTarget, property: string, value: string | null) {
    return this.call<StyleChange>("setMasterProperty", sheet, target, property, value);
  }
  /** Stops listening; calls still waiting fail. */
  close(): void { this.connection.close(); }
}

/**
 * Makes a change through the session: each file's replacement as an
 * `editSource` operation, an undo step of that file. Resolves with whether
 * every file took its edit; where one refuses, the files edited before it
 * are put back as they were, so a change is made whole or not at all.
 */
export async function makeChange(session: EditorSession, change: StyleChange, label: string): Promise<boolean> {
  const made: { path: string; start: number; end: number; old: string }[] = [];
  for (const file of change.files) {
    await session.drained();
    const before = session.text(file.path) ?? (await session.load(file.path)) ?? "";
    const old = before.slice(utf16At(before, file.range.start), utf16At(before, file.range.end));
    const event = await session.edit(file.path, label, [{ op: "editSource", range: file.range, text: file.text }]);
    if (event === null) {
      for (const m of made.reverse()) {
        await session.edit(m.path, `Undo ${label}`, [{ op: "editSource", range: { start: m.start, end: m.end }, text: m.old }]);
      }
      return false;
    }
    made.push({ path: file.path, start: file.range.start, end: file.range.start + byteLength(file.text), old });
  }
  return true;
}

/** A message for an error a core threw. */
export function message(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** Why an edit asked for one element is not made on another. */
const MOVED = "The caret moved to another element before the edit was made.";

/**
 * A rule as its sheet has it now, for an edit made after others: an edit
 * above it moves its first byte, which names it. Found again by what it
 * selects; as it was drawn where its sheet has no such rule, or several.
 */
export async function ruleNow(core: Pick<StyleCore, "styleRules">, rule: SheetRule): Promise<RuleRef> {
  const same = (await core.styleRules(rule.path)).filter((r) => r.kind === rule.kind && r.selector === rule.selector
    && r.master === rule.master && r.scopes.join("\n") === rule.scopes.join("\n"));
  return ruleRef(same.length === 1 ? same[0]! : rule);
}

/** The key of a rule: its sheet and first byte. */
export function ruleRef(rule: SheetRule): RuleRef {
  return { path: rule.path, start: rule.range.start };
}

/** Answers that later requests have overtaken are dropped. */
export class Latest {
  private n = 0;
  /** Runs `task`; resolves to its answer, or `stale` when another started after it. */
  async run<T>(task: () => Promise<T>): Promise<{ value: T } | "stale"> {
    const mine = ++this.n;
    const value = await task();
    return mine === this.n ? { value } : "stale";
  }
}

/**
 * The style panel's editing: for the inspector's element, the project's
 * rules that style it, editable declaration by declaration, the new rules
 * it can have, and formatting it alone as the mode allows (SPEC §5.5):
 * a local formatting panel of tracked overrides in local mode
 * (`localFormatting`), an id rule in the overrides sheet in strict mode,
 * and in strict mode without one only classes (`addClass`). Every edit is
 * made through the session; `error` holds the last refusal.
 */
export class StyleEditor extends Model {
  element: ElementStyle | null = null;
  /** The project's stylesheets, for a new rule's sheet. */
  sheets: string[] = [];
  /** Why the last edit was refused, until the next one. */
  error: string | null = null;
  private readonly refusals = new Refusals();
  private readonly latest = new Latest();
  /** The last edit asked for, which the next waits for; it never fails. */
  private queue: Promise<unknown> = Promise.resolve();
  readonly panels: Panels;
  readonly core: StyleCore;
  private readonly stop: () => void;

  constructor(panels: Panels, core: StyleCore) {
    super();
    this.panels = panels;
    this.core = core;
    // Follows the inspector: its element is the one edited.
    this.stop = panels.inspector.subscribe(() => void this.refresh().catch((e) => this.fail(e)));
  }

  /** Stops following the inspector. */
  dispose(): void {
    this.stop();
  }

  /** Whether a local formatting panel applies tracked overrides; hidden in strict mode (SPEC §12.4). */
  get localFormatting(): boolean {
    return this.element?.formatting.kind === "overrides" && this.element.call;
  }

  /** Whether formatting the element alone writes its id rule in the overrides sheet. */
  get idRule(): boolean {
    return this.element?.formatting.kind === "id-rule";
  }

  /** Whether the project allows only class and element rules to change a look. */
  get classesOnly(): boolean {
    return this.element?.formatting.kind === "classes-only";
  }

  /** Asks again about the inspector's element. */
  async refresh(): Promise<void> {
    const answer = await this.latest.run(async () => {
      await this.panels.session.drained();
      const place = this.panels.inspector.place();
      const [sheets, element] = await Promise.all([
        this.core.stylesheets(),
        place ? this.core.elementStyle(this.panels.build, place.path, place.offset, place.end) : null,
      ]);
      return { sheets, element };
    });
    if (answer === "stale") return;
    this.sheets = answer.value.sheets;
    this.element = answer.value.element;
    this.changed();
  }

  /**
   * What keeps an action to the element shown now: run once another is
   * shown, as by a button pressed while the caret moved, it is refused.
   */
  forShown(): (run: () => Promise<boolean>) => Promise<boolean> {
    const at = () => this.element && `${this.panels.inspector.path}:${this.element.name}@${this.element.range.start}`;
    const shown = at();
    return async (run) => {
      if (at() === shown) return run();
      this.refusals.refused();
      this.error = MOVED;
      this.changed();
      return false;
    };
  }

  /** Sets a property in a rule (or takes it away with null); whether it was made. */
  setProperty(rule: SheetRule | RuleRef, property: string, value: string | null): Promise<boolean> {
    const label = value === null ? `Remove ${property}` : `Set ${property}`;
    return this.make(label, async () =>
      this.core.setDeclaration("range" in rule ? await ruleNow(this.core, rule) : rule, property, value));
  }

  /**
   * Formats the element alone: a tracked override on its call in local
   * mode, its id rule in strict mode. Refused in strict mode without an
   * overrides sheet: use `addClass` or a rule. `asked` is `askedNow` when
   * it was asked for, where it waited in a queue of its own.
   */
  format(property: string, value: string | null, asked = this.askedNow()): Promise<boolean> {
    const place = this.place();
    if (!place) return Promise.resolve(false);
    return this.make(value === null ? `Remove ${property}` : `Format ${property}`,
      () => {
        const { path, offset, end } = this.placeNow(place);
        return this.core.formatElement(this.panels.build, path, offset, end, property, value);
      }, { asked });
  }

  /**
   * Gives the element a class and its rule a property, in a sheet (the
   * project's first by default): how strict mode without an overrides
   * sheet formats one element (SPEC §5.5).
   */
  async addClass(name: string, property: string, value: string, sheet?: string): Promise<boolean> {
    const element = this.element;
    const path = sheet ?? this.sheets[0];
    if (!element || !path) return false;
    if (!/^[A-Za-z][\w-]*$/u.test(name)) {
      this.error = `\`${name}\` is not a class name`;
      this.changed();
      return false;
    }
    const file = this.panels.inspector.path;
    return this.make(`Style .${name}`,
      () => this.core.setDeclaration({ path, selector: `${element.name}.${name}` }, property, value),
      { then: () => this.giveClass(name, element, file) });
  }

  /** Gives `element` of `file` a class, the second half of `addClass`. */
  private async giveClass(name: string, element: ElementStyle, file: string | null): Promise<boolean> {
    // The rule made, the class goes on the element it was asked for, beside
    // those it has by now.
    const now = this.element;
    if (!now || this.panels.inspector.path !== file || now.name !== element.name || now.range.start !== element.range.start) {
      this.fail(new Error(MOVED));
      return false;
    }
    if (now.classes.includes(name)) return true;
    return this.panels.inspector.setClasses([...now.classes, name]);
  }

  /** Moves the element's local override into an id rule or a class rule, checked to change no output. */
  promote(to: PromoteTo, asked = this.askedNow()): Promise<boolean> {
    const place = this.place();
    if (!place) return Promise.resolve(false);
    return this.make(to.kind === "id" ? "Promote to id rule" : `Promote to .${to.name}`,
      () => {
        const { path, offset } = this.placeNow(place);
        return this.core.promote(path, offset, to);
      }, { asked });
  }

  /** Tells the views to show a rule in its sheet. */
  reveal(rule: SheetRule): void {
    this.panels.emit({ kind: "reveal", path: rule.path, range: rule.range });
  }

  /** The element's own place: its file and bytes. */
  private place(): { path: string; offset: number; end: number } | null {
    const element = this.element;
    const path = this.panels.inspector.place()?.path;
    if (!element || !path) return null;
    return { path, offset: element.range.start, end: element.range.end };
  }

  /** The element's place once the edits before have moved its end; refused where the caret has left it. */
  private placeNow(asked: { path: string; offset: number; end: number }): { path: string; offset: number; end: number } {
    const now = this.place();
    if (now?.path !== asked.path || now.offset !== asked.offset) throw new Error(MOVED);
    return now;
  }

  private fail(error: unknown): void {
    this.refusals.refused();
    this.error = message(error);
    this.changed();
  }

  /** Which refusals an edit asked for now may clear, for `format`. */
  askedNow(): number {
    return this.refusals.asked();
  }

  /** Asks the core for a change and makes it, and then what goes with it; refusals go to `error`. */
  private make(label: string, ask: () => Maybe<StyleChange>,
    { asked = this.askedNow(), then }: { asked?: number; then?: () => Promise<boolean> } = {}): Promise<boolean> {
    // One at a time, each asked for on the text the one before left.
    const made = this.queue.then(async () => await this.edit(label, ask, asked) && (then ? then() : true));
    this.queue = made.catch(() => false);
    return made;
  }

  private async edit(label: string, ask: () => Maybe<StyleChange>, asked: number): Promise<boolean> {
    // Why an edit was refused since this one was asked for stays.
    if (this.refusals.clears(asked)) this.error = null;
    try {
      await this.panels.session.drained();
      const change = await ask();
      const made = await makeChange(this.panels.session, change, label);
      await this.panels.refreshAround();
      await this.refresh();
      return made && change.files.length > 0;
    } catch (error) {
      this.fail(error);
      return false;
    }
  }
}
