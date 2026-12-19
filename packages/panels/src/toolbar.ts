// The semantic toolbar (SPEC §12.4, "Semantic editing first"; #150): what
// the caret's text is (a paragraph, a heading, a list or enum item) and its
// emphasis, the elements the project and its components offer to insert
// (Question, Answer, Figure, Margin note), and the classes the project's
// stylesheets give the element at the caret, never fonts or colours. Each
// is one of the core's operations, one undo step, made through the session
// and the panels' insert menu and inspector.

import type { BlockKind, EmphasisStyle } from "@folio/editor";
import { Model, type Panels } from "./models.ts";
import type { InsertItem } from "./insert.ts";
import type { SheetRule, StyleCore } from "./style.ts";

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
  /** Why the last action did nothing, for a host to show. */
  error: string | null = null;
  private readonly panels: Panels;
  private readonly style: Pick<StyleCore, "stylesheets" | "styleRules"> | null;
  /** Each stylesheet's rules, read again once it changes. */
  private readonly rules = new Map<string, SheetRule[]>();
  private sheets: string[] | null = null;
  private readonly stops: (() => void)[] = [];

  /**
   * A toolbar over the panels' session. With a style core, the classes the
   * project's stylesheets define for the element at the caret are offered.
   */
  constructor(panels: Panels, style?: Pick<StyleCore, "stylesheets" | "styleRules">) {
    super();
    this.panels = panels;
    this.style = style ?? null;
    this.stops.push(
      panels.session.subscribe((change) => {
        const path = change.kind === "text" ? change.event?.path : undefined;
        if (path?.endsWith(".fsty") || path === "folio.toml") {
          // A sheet's rules, or the sheets themselves, read again.
          this.rules.delete(path);
          if (path === "folio.toml") this.sheets = null;
          void this.readClasses();
        }
        if (change.kind === "selection" || change.kind === "text") this.readBlock();
      }),
      panels.inspector.subscribe(() => void this.readClasses()),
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
    await this.readClasses();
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
  for (const selector of rule.selector.split(",")) {
    // The subject, without pseudo-classes, attribute tests and an id.
    const subject = (selector.trim().split(/[\s>+~]+/u).pop() ?? "")
      .replace(/::?[\w-]+(\([^)]*\))?/gu, "").replace(/\[[^\]]*\]/gu, "");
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
