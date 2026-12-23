// The semantic toolbar (SPEC §12.4, "Semantic editing first"; #150, #1569):
// the actions that fit what is selected, never fonts or colours. Selected
// text takes emphasis, strong, a link, a reference and a formula; the
// caret's block its kind (a paragraph, a heading, a list or enum item), its
// indent and the classes the project's stylesheets give the element at the
// caret; a figure, image, drawing or formula is edited, resized and given
// alt text; a component's element with a number spinner (a question's or a
// part's marks) is stepped. The elements the project and its components
// offer to insert (Question, Answer, Figure, Margin note) stay listed for a
// host that shows them. Each action is one of the core's operations, one
// undo step, made through the session and the panels' insert menu and
// inspector, or a host's own dialog.

import type { BlockKind, EmphasisStyle } from "@folio/editor";
import type { FormField, InspectedElement } from "./core.ts";
import { stepped } from "./inspector.ts";
import { Model, type Panels } from "./models.ts";
import type { InsertItem } from "./insert.ts";
import type { SheetRule, StyleCore } from "./style.ts";

/**
 * What a selection is, which chooses the toolbar's actions: selected
 * text; the caret in a block; or an object (a figure, an image, a drawing
 * or a formula) at the caret.
 */
export type ToolbarContext = "text" | "block" | "object";

/** Why an action waits: the toolbar shows what was at the caret before it moved. */
const MOVED = "The caret has moved: try again once the toolbar shows what is at the caret.";

/** The elements that are objects: edited, resized and described rather than typed in. */
export const OBJECTS = ["figure", "image", "draw", "math", "marginfigure", "plot.plot"];
/** The objects a host can open in an editor on the page: formulas and drawings. */
export const EDITABLE = ["math", "draw"];

/**
 * A component's element around the caret with a number spinner, such as a
 * question's or a part's marks: the toolbar steps it.
 */
export interface ToolbarSpinner {
  element: InspectedElement;
  /** Its file. */
  path: string;
  field: FormField;
}

/**
 * What a host does for the toolbar where an action needs a dialog or a
 * view of its own. An action the host leaves out is not offered.
 */
export interface ToolbarHost {
  /** Asks for a line of text: a link's address, an object's alt text. Null where the person cancels. */
  ask?(question: string, value: string, optional?: boolean): Promise<string | null>;
  /** Inserts a cross-reference at the caret, as the host's dialog does. */
  reference?(): Promise<unknown>;
  /** Makes a formula at the caret, or of the selected text. */
  formula?(): Promise<unknown>;
  /** Opens the object at the caret in its editor (a formula's, a drawing's). */
  editObject?(element: InspectedElement): Promise<unknown>;
  /** Shows the elements to insert at the caret. */
  insert?(): Promise<unknown>;
}

/** What the caret's line is, as `setBlockKind` writes it. */
export interface BlockAtCaret { kind: BlockKind; level: number }

/** A class the stylesheets give the element at the caret, and whether it has it. */
export interface ToolbarClass { name: string; on: boolean }

/** The elements of the core's own that the toolbar offers beside the project's and its components'. */
export const BUILT_IN_OFFERED = ["figure", "sidenote", "marginfigure", "footnote"];

/** The most elements the toolbar shows; the insert menu has the rest. */
export const MAX_ELEMENTS = 8;

/** The semantic toolbar's state over a session's caret. */
export class Toolbar extends Model {
  /** What the caret's line is, or null without a caret. */
  block: BlockAtCaret | null = null;
  /** The elements offered: the project's and its components' blocks, floats and notes first, then the core's notes and figures. */
  elements: InsertItem[] = [];
  /** The element at the caret (the inspector's), whose classes are shown. */
  element: string | null = null;
  /** The classes its stylesheets give it, and whether it has each; none where it is not written as a call. */
  classes: ToolbarClass[] = [];
  /** What the selection is, which chooses the actions; null without a caret. */
  context: ToolbarContext | null = null;
  /** The object at the caret, in the object context. */
  object: InspectedElement | null = null;
  /** Whether the object takes alt text, and what it has. */
  alt: { written: string | null } | null = null;
  /** Whether the object takes a width, and what it has. */
  width: { written: string | null } | null = null;
  /** The number spinner of a component's element around the caret (marks), or null. */
  spinner: ToolbarSpinner | null = null;
  /** Why the last action did nothing, for a host to show. */
  error: string | null = null;
  /** What the host does for dialogs and views; its actions are offered. */
  readonly host: ToolbarHost;
  private readonly panels: Panels;
  private reading = 0;
  /** The spinner field of each element around the caret read since the text last changed, by build, file, node and range. */
  private readonly forms = new Map<string, FormField | null>();
  /** The steps of the spinner asked for, made one after another. */
  private stepping: Promise<unknown> = Promise.resolve();
  private readonly style: Pick<StyleCore, "stylesheets" | "styleRules"> | null;
  /** Each stylesheet's rules, read again once it changes. */
  private readonly rules = new Map<string, SheetRule[]>();
  private sheets: string[] | null = null;
  private readonly stops: (() => void)[] = [];

  /**
   * A toolbar over the panels' session. With a style core, the classes the
   * project's stylesheets define for the element at the caret are offered.
   */
  constructor(panels: Panels, style?: Pick<StyleCore, "stylesheets" | "styleRules">, host: ToolbarHost = {}) {
    super();
    this.panels = panels;
    this.style = style ?? null;
    this.host = host;
    this.stops.push(
      panels.session.subscribe((change) => {
        const path = change.kind === "text" ? change.event?.path : undefined;
        if (path?.endsWith(".fsty") || path === "folio.toml") {
          // A sheet's rules, or the sheets themselves, read again.
          this.rules.delete(path);
          if (path === "folio.toml") this.sheets = null;
          void this.readClasses();
        }
        // The forms read for spinners describe the text as it was.
        if (change.kind === "text") this.forms.clear();
        if (change.kind === "selection" || change.kind === "text") {
          this.readBlock();
          this.readContext();
        }
      }),
      panels.inspector.subscribe(() => {
        void this.readClasses();
        this.readContext();
        void this.readSpinner();
      }),
      panels.insert.subscribe(() => this.readElements()),
    );
  }

  /** Stops following the session. */
  dispose(): void {
    for (const stop of this.stops.splice(0)) stop();
  }

  /** Reads the elements offered, the caret's line and the classes again. */
  async refresh(): Promise<void> {
    if (this.panels.insert.items.length === 0) await this.panels.insert.refresh();
    this.readElements();
    this.readBlock();
    this.readContext();
    await Promise.all([this.readClasses(), this.readSpinner()]);
  }

  /** Indents the caret's list item, or outdents it. */
  async indent(outdent = false): Promise<boolean> {
    return this.done(await this.panels.session.indentItem(outdent), outdent
      ? "Only a list item that is indented can be outdented."
      : "Only a list item after another can be indented.");
  }

  /**
   * Makes the selected text a link to an address the host asks for:
   * `#link("…")[text]`, one undo step.
   */
  async link(): Promise<boolean> {
    const session = this.panels.session;
    if (!this.host.ask) return false;
    // What is selected once the edits typed before have landed, and again
    // after the dialog: an edit while it is open leaves the link unmade.
    await session.drained();
    const before = this.selected();
    if (typeof before === "string") return this.done(false, before);
    const address = (await this.host.ask("Link to (an address)", "https://"))?.trim();
    if (!address || address === "https://") return false;
    await session.drained();
    const after = this.selected();
    if (typeof after === "string" || after.path !== before.path || after.start !== before.start || after.end !== before.end
      || after.text !== before.text) {
      return this.done(false, "The selection changed while the address was asked for: select the text again.");
    }
    const source = `#link(${JSON.stringify(address)})[${after.text}]`;
    const event = await session.edit(after.path, "Link", [{ op: "insertCall", range: { start: after.start, end: after.end }, source }]);
    return this.done(event !== null && event.changes.length > 0, "That text cannot become a link here.");
  }

  /** The selection within one line of one file and its text, or why there is none. */
  private selected(): { path: string; start: number; end: number; text: string } | string {
    const session = this.panels.session;
    const focus = session.focus;
    const anchor = session.anchor;
    if (!focus || !anchor || focus.path !== anchor.path || focus.offset === anchor.offset) return "Select the text to link first.";
    const start = Math.min(focus.offset, anchor.offset);
    const end = Math.max(focus.offset, anchor.offset);
    const text = new TextDecoder().decode(new TextEncoder().encode(session.text(focus.path) ?? "").subarray(start, end));
    if (text.includes("\n")) return "A link is text within one line.";
    return { path: focus.path, start, end, text };
  }

  /** Inserts a cross-reference, through the host's dialog. */
  async reference(): Promise<boolean> {
    if (!this.host.reference) return false;
    await this.host.reference();
    return true;
  }

  /** Makes a formula, through the host's formula editor. */
  async formula(): Promise<boolean> {
    if (!this.host.formula) return false;
    await this.host.formula();
    return true;
  }

  /** Opens the object at the caret in its editor. */
  async editObject(): Promise<boolean> {
    if (!this.object || !this.host.editObject) return false;
    if (!this.panels.inspector.current()) return this.done(false, MOVED);
    await this.host.editObject(this.object);
    return true;
  }

  /**
   * Asks for the object's width, a share of its line (`60%`) or a length
   * (`8cm`), and writes it; left empty, the width is removed.
   */
  async resize(): Promise<boolean> {
    const width = this.width;
    if (!width || !this.host.ask) return false;
    if (!this.panels.inspector.current()) return this.done(false, MOVED);
    const asked = this.objectNow();
    const answer = await this.host.ask("Width: a share of the line (60%) or a length (8cm)", width.written ?? "", true);
    if (answer === null) return false;
    const value = answer.trim().replace(/\s+/gu, "");
    // Nothing to change: the width as written, or none left none.
    if (value === (width.written ?? "").replace(/\s+/gu, "")) return false;
    if (!this.sameObject(asked)) return this.done(false, "The caret left the object while its width was asked for.");
    if (value === "") return this.done(await this.panels.inspector.removeField("width"), "The width cannot be removed here.");
    if (!/^\d+(\.\d+)?(%|pt|mm|cm|in|em)$/u.test(value)) {
      return this.done(false, `"${answer.trim()}" is not a width: write a share of the line (60%) or a length (8cm).`);
    }
    return this.done(await this.panels.inspector.setField("width", value), "The width cannot be written here.");
  }

  /** The object the inspector shows, by its file and node. */
  private objectNow(): { path: string | null; node: number | null } | null {
    const element = this.panels.inspector.inspection?.element;
    return element ? { path: this.panels.inspector.path, node: element.node } : null;
  }

  /** Whether the inspector still shows the object `asked` was. */
  private sameObject(asked: { path: string | null; node: number | null } | null): boolean {
    const now = this.objectNow();
    return asked !== null && now !== null && asked.path === now.path && asked.node === now.node && asked.node !== null;
  }

  /**
   * What keeps an action to the element the toolbar shows now: run once it
   * shows another, the action is refused.
   */
  forShown(): (run: () => Promise<boolean>) => Promise<boolean> {
    const shown = this.objectNow();
    return async (run) => {
      const now = this.objectNow();
      return shown?.path === now?.path && shown?.node === now?.node ? run() : this.done(false, MOVED);
    };
  }

  /** Shows the elements to insert, through the host. */
  async insertMenu(): Promise<boolean> {
    if (!this.host.insert) return false;
    await this.host.insert();
    return true;
  }

  /** Asks for the object's alt text and writes it, or removes it where it is left empty. */
  async setAlt(): Promise<boolean> {
    const alt = this.alt;
    if (!alt || !this.host.ask) return false;
    if (!this.panels.inspector.current()) return this.done(false, MOVED);
    const asked = this.objectNow();
    const text = await this.host.ask("Alt text: what the object shows, for readers who cannot see it", alt.written ?? "", true);
    if (text === null || text.trim() === (alt.written ?? "").trim()) return false;
    if (!this.sameObject(asked)) return this.done(false, "The caret left the object while its alt text was asked for.");
    return this.done(await this.panels.inspector.setInput("alt", text.trim()), "The alt text cannot be written here.");
  }

  /**
   * Steps the spinner (a question's marks) up or down by one step, after
   * the steps asked for before it, each from the value the last wrote.
   * `drawn` is the spinner its button was drawn for: a step is refused once
   * the toolbar shows another's.
   */
  step(direction: 1 | -1, drawn: ToolbarSpinner | null = this.spinner): Promise<boolean> {
    const next = this.stepping.then(() => this.stepOnce(direction, drawn));
    this.stepping = next.catch(() => false);
    return next;
  }

  private async stepOnce(direction: 1 | -1, shown: ToolbarSpinner | null): Promise<boolean> {
    if (!this.panels.inspector.current()) return this.done(false, MOVED);
    // Read again, so that a step after another starts from what it wrote.
    const spinner = shown && await this.findSpinner();
    if (shown && (spinner?.path !== shown.path || spinner.element.node !== shown.element.node)) {
      return this.done(false, `The ${shown.field.label} shown is not the caret's any more.`);
    }
    const node = spinner?.element.node;
    const value = spinner && stepped(spinner.field, direction);
    if (!spinner || node === null || node === undefined || !value || value === spinner.field.written?.text) {
      return this.done(false, `The ${spinner?.field.label ?? "value"} cannot go further.`);
    }
    const event = await this.panels.session.edit(spinner.path, `Set ${spinner.field.name}`,
      [{ op: "setField", node, field: spinner.field.name, value }]);
    await this.panels.refreshAround();
    await this.readSpinner();
    return this.done(event !== null && event.changes.length > 0, `The ${spinner.field.label} cannot be set here.`);
  }

  /** Makes the caret's block a paragraph, a heading of `level`, or a list or enum item. */
  async setBlock(kind: BlockKind, level = 1): Promise<boolean> {
    return this.done(await this.panels.session.setBlockKind(kind, level), "The caret's block cannot become that here.");
  }

  /** Toggles strong or emphasised text over the selection, or the word at the caret. */
  async toggle(style: EmphasisStyle): Promise<boolean> {
    return this.done(await this.panels.session.toggleEmphasis(style), "That text cannot be emphasised here.");
  }

  /** Inserts an element at the caret, as the insert menu does. */
  async insert(item: InsertItem): Promise<boolean> {
    return this.done(await this.panels.insert.insert(item), `${item.label} cannot be inserted here.`);
  }

  /** Gives the element at the caret a class, or takes it away. */
  async toggleClass(name: string): Promise<boolean> {
    const inspection = this.panels.inspector.inspection;
    if (!inspection?.call) return this.done(false, "Only an element written as a call takes a class.");
    const next = inspection.classes.includes(name)
      ? inspection.classes.filter((c) => c !== name)
      : [...inspection.classes, name];
    return this.done(await this.panels.inspector.setClasses(next), `The class ${name} cannot be set here.`);
  }

  private done(made: boolean, why: string): boolean {
    this.error = made ? null : why;
    this.changed();
    return made;
  }

  private readElements(): void {
    const items = this.panels.insert.items;
    const own = items.filter((i) => i.detail !== "built in" && i.kind !== "slide" && i.kind !== "inline");
    const core = BUILT_IN_OFFERED.flatMap((name) => items.filter((i) => i.detail === "built in" && i.name === name && i.entry === null));
    const elements = [...own, ...core].slice(0, MAX_ELEMENTS);
    if (elements.length === this.elements.length && elements.every((e, i) => e === this.elements[i])) return;
    this.elements = elements;
    this.changed();
  }

  /** What the selection is: text, an object, or the caret in a block. */
  private readContext(): void {
    const session = this.panels.session;
    const focus = session.focus;
    const anchor = session.anchor;
    const inspection = this.panels.inspector.inspection;
    let context: ToolbarContext | null = null;
    let object: InspectedElement | null = null;
    let alt: { written: string | null } | null = null;
    let width: { written: string | null } | null = null;
    if (focus && anchor && (anchor.path !== focus.path || anchor.offset !== focus.offset)) {
      context = "text";
    } else if (focus && !this.panels.inspector.current()) {
      // The inspector answers for where the caret was: what it was stays
      // until the inspector catches up, a selection's actions giving way
      // to the block's.
      if (this.context !== "text") return;
      context = "block";
    } else if (focus) {
      context = "block";
      const element = inspection?.element;
      const text = session.text(focus.path);
      // A caret in the object's content (a figure's caption) is in a block.
      if (element && OBJECTS.includes(element.name) && text !== null && this.panels.inspector.path === focus.path
        && (element.range.start < focus.offset || (element.range.start === focus.offset && callAt(text, element.range.start)))
        && focus.offset < element.range.end
        && !(callAt(text, element.range.start) && inContent(text, element.range.start, focus.offset))) {
        context = "object";
        object = element;
        const field = this.panels.inspector.field("alt");
        if (field && inspection.call) alt = { written: field.written ? unquoted(field.written.text) : null };
        const sized = this.panels.inspector.field("width");
        if (sized && inspection.call) width = { written: sized.written?.text.trim() ?? null };
      }
    }
    if (context === this.context && object?.range.start === this.object?.range.start
      && object?.range.end === this.object?.range.end && object?.node === this.object?.node
      && object?.name === this.object?.name && alt?.written === this.alt?.written && (alt === null) === (this.alt === null)
      && width?.written === this.width?.written && (width === null) === (this.width === null)) return;
    this.context = context;
    this.object = object;
    this.alt = alt;
    this.width = width;
    this.changed();
  }

  /**
   * The number spinner of the element at the caret, or of the nearest
   * component's element around it with one: a question's marks, a part's.
   */
  private async readSpinner(): Promise<void> {
    const reading = ++this.reading;
    const found = await this.findSpinner();
    if (reading !== this.reading) return;
    const same = found?.path === this.spinner?.path && found?.element.node === this.spinner?.element.node
      && found?.element.range.start === this.spinner?.element.range.start
      && found?.field.name === this.spinner?.field.name && found?.field.written?.text === this.spinner?.field.written?.text;
    if (same && (found === null) === (this.spinner === null)) return;
    this.spinner = found;
    this.changed();
  }

  /** The spinner of the element at the caret or around it, read now. */
  private async findSpinner(): Promise<ToolbarSpinner | null> {
    const inspector = this.panels.inspector;
    const inspection = inspector.inspection;
    const path = inspector.path;
    let found: ToolbarSpinner | null = null;
    const spun = (fields: readonly FormField[] | undefined) =>
      fields?.find((f) => f.widget.kind === "number" && f.widget.spinner) ?? null;
    if (inspection && path) {
      const own = inspection.call ? spun(inspector.form?.fields) : null;
      if (own) found = { element: inspection.element, path, field: own };
      const { core, build, lang } = this.panels;
      // The calls around it, nearest first, a few at most.
      const around = inspection.ancestors.filter((a) => a.node !== null).reverse().slice(0, 3);
      for (const element of found ? [] : around) {
        if (!core.inspectorForm) break;
        const key = `${JSON.stringify(build)}:${path}:${element.node}:${element.range.start}:${element.range.end}`;
        let field = this.forms.get(key);
        if (field === undefined) {
          try {
            field = spun((await core.inspectorForm(build, path, element.range.start, element.range.end, lang))?.fields);
          } catch (error) {
            this.panels.emit({ kind: "error", error });
            break;
          }
          this.forms.set(key, field);
        }
        if (field) {
          found = { element, path, field };
          break;
        }
      }
    }
    return found;
  }

  private readBlock(): void {
    const session = this.panels.session;
    const focus = session.focus;
    const text = focus ? session.text(focus.path) : null;
    const block = focus && text !== null ? blockOfLine(lineAt(text, focus.offset)) : null;
    if (block?.kind === this.block?.kind && block?.level === this.block?.level) return;
    this.block = block;
    this.changed();
  }

  private async readClasses(): Promise<void> {
    const inspection = this.panels.inspector.inspection;
    const name = inspection?.element.name ?? null;
    let classes: ToolbarClass[] = [];
    if (inspection?.call && name && this.style) {
      const offered = new Set<string>();
      for (const rule of await this.allRules()) {
        for (const c of classesOf(rule, name)) offered.add(c);
      }
      for (const c of inspection.classes) offered.add(c);
      classes = [...offered].sort().map((c) => ({ name: c, on: inspection.classes.includes(c) }));
    }
    if (this.panels.inspector.inspection !== inspection) return;
    this.element = name;
    this.classes = classes;
    this.changed();
  }

  private async allRules(): Promise<SheetRule[]> {
    const style = this.style!;
    try {
      this.sheets ??= await style.stylesheets();
      const out: SheetRule[] = [];
      for (const path of this.sheets) {
        let rules = this.rules.get(path);
        if (!rules) {
          rules = await style.styleRules(path);
          this.rules.set(path, rules);
        }
        out.push(...rules);
      }
      return out;
    } catch {
      return [];
    }
  }
}

/** A string literal's text, or the source as it is. */
/**
 * Whether a call (`#name(..)`) starts at byte `start` of `text`, its `#`
 * there or just before it, not a formula or markup.
 */
function callAt(text: string, start: number): boolean {
  const bytes = new TextEncoder().encode(text);
  return bytes[start] === 0x23 || (start > 0 && bytes[start - 1] === 0x23);
}

/**
 * Whether byte `at` of `text` stands past the start of a content block
 * (`[..]`) of the call that starts at byte `start`: the call's code read
 * from its start, outside strings, reaches a `[` before `at`. A caret in
 * a later argument after a content block counts as in it.
 */
export function inContent(text: string, start: number, at: number): boolean {
  const bytes = new TextEncoder().encode(text);
  let quoted = false;
  for (let i = start; i < at && i < bytes.length; i++) {
    const b = bytes[i];
    if (quoted) {
      if (b === 0x5c) i++;
      else if (b === 0x22) quoted = false;
    } else if (b === 0x22) quoted = true;
    else if (b === 0x5b) return true;
  }
  return false;
}

function unquoted(source: string): string {
  const t = source.trim();
  if (t.startsWith("\"") && t.endsWith("\"") && t.length >= 2) {
    try {
      return JSON.parse(t) as string;
    } catch {
      return t.slice(1, -1);
    }
  }
  return t;
}

/** The line of `text` that holds byte `offset`. */
export function lineAt(text: string, offset: number): string {
  const bytes = new TextEncoder().encode(text);
  const at = Math.min(Math.max(0, offset), bytes.length);
  // `lastIndexOf` counts a negative start from the end.
  const start = at === 0 ? 0 : bytes.lastIndexOf(10, at - 1) + 1;
  const end = bytes.indexOf(10, at);
  return new TextDecoder().decode(bytes.subarray(start, end < 0 ? bytes.length : end));
}

/** What a line of markup starts: a heading, a list or enum item, or a paragraph. */
export function blockOfLine(line: string): BlockAtCaret {
  const heading = /^[ \t]*(=+)[ \t]/u.exec(line);
  if (heading) return { kind: "heading", level: heading[1]!.length };
  if (/^[ \t]*[-+](?:[ \t]|$)/u.test(line)) return { kind: "list", level: 1 };
  if (/^[ \t]*\d+\.(?:[ \t]|$)/u.test(line)) return { kind: "enum", level: 1 };
  return { kind: "paragraph", level: 1 };
}

/**
 * The classes a style rule's selectors give an element named `name`: each
 * selector's subject (its last compound), `name.class` or `.class` alone,
 * pseudo-classes left out. A component's element matches by its plain name
 * too (`question` for `exam.question`).
 */
export function classesOf(rule: Pick<SheetRule, "kind" | "selector">, name: string): string[] {
  if (rule.kind !== "style") return [];
  const plain = name.split(".").pop() ?? name;
  const out: string[] = [];
  // Attribute tests and what pseudo-classes take go first, from the inside
  // out: `:not(:has(part, [marks > 2]))` holds spaces, `>` and brackets.
  let bare = rule.selector.replace(/\[[^\]]*\]/gu, "");
  for (let held = ""; held !== bare;) {
    held = bare;
    bare = bare.replace(/\([^()]*\)/gu, "");
  }
  for (const selector of bare.split(",")) {
    // The subject, without pseudo-classes and an id.
    const subject = (selector.trim().split(/[\s>+~]+/u).pop() ?? "").replace(/::?[\w-]+/gu, "");
    if (subject.includes("#")) continue;
    const parts = subject.split(".");
    let element = parts.shift() ?? "";
    // A component's element written qualified: `exam.question.long`.
    if (element && `${element}.${parts[0] ?? ""}` === name) element = `${element}.${parts.shift()}`;
    if (element && element !== "*" && element !== name && element !== plain) continue;
    for (const c of parts) if (/^[\w-]+$/u.test(c)) out.push(c);
  }
  return out;
}
