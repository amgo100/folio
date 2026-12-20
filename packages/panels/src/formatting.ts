// The local formatting panel (SPEC §12.4, "Semantic editing first"; §5.5;
// #150): in local mode, the look of the element at the caret changed for
// that element alone, as tracked overrides on its call (§5.4): a few
// common controls (bold, italic, colour, size, alignment), the element's
// own overrides, each removable, and promotion of them into an id rule.
// It is hidden in strict mode, where formatting goes through stylesheets.
// Each edit is the style editor's (`StyleEditor.format`), one undo step.

import type { StyleDeclaration, StyleProperty } from "./core.ts";
import { Model, type Panels } from "./models.ts";
import type { StyleEditor } from "./style.ts";

/** A local override of the element's own: a property its call sets. */
export interface LocalOverride {
  property: string;
  /** The computed value it gives. */
  value: string;
  /** As its call writes it, where the core says. */
  text: string | null;
}

/** The text alignments the panel offers, as `align` writes them. */
export const ALIGNMENTS = ["start", "center", "end"] as const;

/** One of the panel's alignments. */
export type Alignment = (typeof ALIGNMENTS)[number];

/** Whether a computed `font-weight` is bold: 600 or more, or the keyword. */
export function isBold(weight: string | null | undefined): boolean {
  if (!weight) return false;
  if (weight === "bold") return true;
  const n = Number.parseInt(weight, 10);
  return Number.isFinite(n) && n >= 600;
}

/**
 * Whether a declaration is a local override written on the element itself
 * (`path`, bytes `start` to `end`): its call's `override` or a hint it
 * writes, not a `#styled` around it nor an id rule.
 */
export function ownOverride(d: StyleDeclaration | null, path: string | null, start: number, end: number): boolean {
  if (!d || !d.override || d.origin !== "local" || d.path !== path || !d.range) return false;
  return start <= d.range.start && d.range.end <= end;
}

/** The local formatting panel's state, over the style panel and the style editor. */
export class LocalFormatting extends Model {
  /** Why the last edit was refused, until the next one. */
  error: string | null = null;
  private readonly panels: Panels;
  private readonly editor: StyleEditor;
  private readonly stops: (() => void)[] = [];
  /**
   * The look (on or off) an element had before the panel wrote its own
   * override of a property, by element and property, with the override's
   * text, so that a second toggle takes that override away rather than
   * write its opposite, while the override there is still the one written.
   */
  private readonly before = new Map<string, { look: boolean; text: string | null }>();
  /** The last edit asked for, which the next waits for. */
  private queue: Promise<unknown> = Promise.resolve();

  /** A panel over the panels' computed styles and a style editor following the same inspector. */
  constructor(panels: Panels, editor: StyleEditor) {
    super();
    this.panels = panels;
    this.editor = editor;
    this.stops.push(
      panels.styles.subscribe(() => this.changed()),
      editor.subscribe(() => {
        this.error = editor.error;
        this.changed();
      }),
    );
  }

  /** Stops following the panels. */
  dispose(): void {
    for (const stop of this.stops.splice(0)) stop();
  }

  /**
   * Whether the panel is shown: in local mode, for an element written as a
   * call, which can carry overrides. Hidden in strict mode (SPEC §12.4).
   */
  get shown(): boolean {
    return this.editor.localFormatting && this.current() !== null;
  }

  /** The element's name, or null. */
  get element(): string | null {
    return this.editor.element?.name ?? null;
  }

  /**
   * The element's own local overrides, in the registry's order: those that
   * set their property, and those a stronger declaration beats or whose
   * value does not fit, which set nothing but are still in its call.
   */
  get overrides(): LocalOverride[] {
    const styles = this.current();
    if (!styles) return [];
    const { path, range } = styles.element;
    const own = (d: StyleDeclaration | null) => ownOverride(d, path, range.start, range.end);
    const found: LocalOverride[] = [];
    for (const p of styles.properties) {
      const d = own(p.declaration) ? p.declaration : p.overridden.find(own) ?? null;
      if (d) found.push({ property: p.name, value: p.value, text: d.text });
    }
    return found;
  }

  /** Whether the element's text is bold. */
  get bold(): boolean {
    return isBold(this.value("font-weight"));
  }

  /** Whether the element's text is italic. */
  get italic(): boolean {
    const style = this.value("font-style");
    return style === "italic" || style === "oblique";
  }

  /** Its text colour, as the core computes it, or null. */
  get colour(): string | null {
    return this.value("color");
  }

  /** Its font size, as the core computes it, or null. */
  get size(): string | null {
    return this.value("font-size");
  }

  /** Its alignment, or null. */
  get align(): string | null {
    return this.value("align");
  }

  /** Whether the element's own override sets a property. */
  hasOverride(property: string): boolean {
    return this.overrides.some((o) => o.property === property);
  }

  /**
   * Bold on or off: the element's own override of `font-weight` taken away
   * where that gives the other look, else one written that turns the
   * computed weight over. With no declaration under its override, the
   * element is taken to be plain without it (the initial look, or its
   * parent's), checked once the override is gone.
   */
  toggleBold(): Promise<boolean> {
    return this.toggle("font-weight", isBold, () => this.bold, "700", "400");
  }

  /** Italic on or off, as `toggleBold` turns bold. */
  toggleItalic(): Promise<boolean> {
    const italic = (v: string) => v === "italic" || v === "oblique";
    return this.toggle("font-style", italic, () => this.italic, "italic", "normal");
  }

  /** Sets its text colour (`#d62728`, `$accent`), or takes its override away with null. */
  setColour(colour: string | null): Promise<boolean> {
    return this.set("color", colour);
  }

  /** Sets its font size (`12pt`), or takes its override away with null. */
  setSize(size: string | null): Promise<boolean> {
    return this.set("font-size", size);
  }

  /** Sets its alignment, or takes its override away with null. */
  setAlign(align: Alignment | null): Promise<boolean> {
    return this.set("align", align);
  }

  /**
   * Sets any property as a local override, or takes it away with null.
   * Edits run one at a time, each asked of the core once the one before is
   * made, so that its ranges are read from the text that edit left.
   */
  set(property: string, value: string | null): Promise<boolean> {
    return this.enqueue(() => this.editor.format(property, value));
  }

  /**
   * Runs `job` once the edits before it are made, on the element shown when
   * it was asked for: refused where the panel is hidden then, or where the
   * caret has since moved to another element.
   */
  private enqueue(job: () => Promise<boolean>): Promise<boolean> {
    const asked = this.shown ? this.editor.element : null;
    const path = this.panels.inspector.place()?.path ?? null;
    const run = this.queue.then(async () => {
      await this.fresh();
      const now = this.editor.element;
      if (asked && (this.panels.inspector.place()?.path ?? null) !== path) {
        return this.refuse("The caret moved to another file before the edit was made.");
      }
      if (!asked || !this.shown) {
        return this.refuse("Local formatting is for an element written as a call, in local mode.");
      }
      // Edits inside a call move its end, not its start.
      if (!now || now.name !== asked.name || now.range.start !== asked.range.start) {
        return this.refuse("The caret moved to another element before the edit was made.");
      }
      return job();
    });
    this.queue = run.catch(() => false);
    return run;
  }

  /**
   * Waits until the style panel and the style editor answer about the same
   * element, as a caret moved during an edit can leave one a step behind:
   * each asked again, a few times at most.
   */
  private async fresh(): Promise<void> {
    for (let i = 0; i < 3 && this.editor.element && !this.current(); i++) {
      await Promise.all([this.panels.styles.refresh(), this.editor.refresh()]);
    }
  }

  private refuse(why: string): boolean {
    this.error = why;
    this.changed();
    return false;
  }

  /** Takes away one of its own overrides. */
  remove(property: string): Promise<boolean> {
    return this.enqueue(async () => {
      const made = await this.editor.format(property, null);
      if (made) this.forget(property);
      return made;
    });
  }

  /**
   * Takes away all its own overrides, one undo step each, as one queued
   * job: edits asked for meanwhile wait for it, and it stops where the
   * caret leaves the element or the core refuses.
   */
  clear(): Promise<boolean> {
    return this.enqueue(async () => {
      const start = this.editor.element?.range.start;
      let made = false;
      const tried = new Set<string>();
      for (;;) {
        await this.fresh();
        if (this.editor.element?.range.start !== start) return made;
        const next = this.overrides.find((o) => !tried.has(o.property));
        if (!next) return made;
        tried.add(next.property);
        if (!(await this.editor.format(next.property, null))) return made;
        this.forget(next.property);
        made = true;
      }
    });
  }

  /** Moves its overrides into an id rule of the overrides sheet, checked to change no output. */
  promote(): Promise<boolean> {
    return this.enqueue(() => this.editor.promote({ kind: "id" }));
  }

  /** The computed style of the style editor's element, where the style panel has it. */
  private current(): { element: { path: string | null; range: { start: number; end: number } }; properties: StyleProperty[] } | null {
    const styles = this.panels.styles.styles;
    const element = this.editor.element;
    if (!styles || !element) return null;
    // The two follow the same inspector; until both answer, they may
    // differ. One may count a call from its `#`, the other from its name.
    const a = styles.element.range;
    const b = element.range;
    if (styles.element.name !== element.name || a.end !== b.end || Math.abs(a.start - b.start) > 1) return null;
    return styles;
  }

  /**
   * Turns a look over, decided in the queue from the state the edits
   * before it left, so that a second click undoes the first.
   */
  private toggle(property: string, test: (value: string) => boolean, on: () => boolean,
    yes: string, no: string): Promise<boolean> {
    return this.enqueue(async () => {
      const want = !on();
      if (this.beaten(property)) {
        return this.refuse(`A stronger declaration sets ${property}; change it in the style rules.`);
      }
      // One edit, one undo step: the own override taken away where what is
      // under it gives the wanted look, or where the panel wrote it over
      // that look itself; else written with the wanted value.
      const key = this.writtenKey(property);
      const had = this.hasOverride(property);
      if (had) {
        const under = this.underneath(property, test);
        // What the panel wrote is still the override there.
        const own = this.overrides.find((o) => o.property === property);
        const kept = key ? this.before.get(key) : undefined;
        const before = kept && kept.text === own?.text ? kept.look : undefined;
        if (under === want || (under === null && before === want)) {
          const made = await this.editor.format(property, null);
          if (made && key) this.before.delete(key);
          if (made && on() !== want) {
            this.refuse(`Without its override the element still takes ${property} from elsewhere; undo it and change the style rules.`);
          }
          return made;
        }
      }
      const made = await this.editor.format(property, want ? yes : no);
      // The look without any override, known only where there was none.
      if (made && key && !had) {
        const text = this.overrides.find((o) => o.property === property)?.text ?? null;
        this.before.set(key, { look: !want, text });
      }
      if (made && on() !== want) {
        this.refuse(`A stronger declaration sets ${property}, so the override changes nothing; undo it and change the style rules.`);
      }
      return made;
    });
  }

  /** Forgets the look under an override that is gone. */
  private forget(property: string): void {
    const key = this.writtenKey(property);
    if (key) this.before.delete(key);
  }

  /** The key of what the panel wrote on the element for a property. */
  private writtenKey(property: string): string | null {
    const element = this.editor.element;
    return element ? `${this.panels.inspector.place()?.path ?? ""}:${element.range.start}:${property}` : null;
  }

  /** Whether the element's own override of a property is beaten by a stronger declaration. */
  private beaten(property: string): boolean {
    const styles = this.current();
    const p = styles?.properties.find((x) => x.name === property);
    if (!styles || !p || !p.declaration) return false;
    const { path, range } = styles.element;
    const own = (d: StyleDeclaration | null) => ownOverride(d, path, range.start, range.end);
    return !own(p.declaration) && p.overridden.some((d) => own(d) && d.fits);
  }

  /**
   * What `test` says of the value the next declaration under the element's
   * own override sets, read from its text; null where none does (the value
   * would be inherited or initial) or where its text is not a plain number
   * or keyword (a token, an expression), which the panel cannot tell.
   */
  private underneath(property: string, test: (value: string) => boolean): boolean | null {
    const styles = this.current();
    const p = styles?.properties.find((x) => x.name === property);
    if (!styles || !p) return null;
    const { path, range } = styles.element;
    const own = (d: StyleDeclaration | null) => ownOverride(d, path, range.start, range.end);
    // Only what ranks below the own override: all that the winning one
    // beats, or what follows it where it is beaten itself.
    const at = p.overridden.findIndex(own);
    const below = own(p.declaration) ? p.overridden : at >= 0 ? p.overridden.slice(at + 1) : [];
    const under = below.find((d) => d.fits && !own(d));
    const text = under?.text;
    if (!text) return null;
    // A keyword as a stylesheet or as content writes it (`italic`, `"italic"`).
    const value = text.slice(text.indexOf(":") + 1).replace(/[;!].*$/su, "").trim().replace(/^"(.*)"$/su, "$1");
    if (!/^(?:\d+|[a-z]+)$/u.test(value)) return null;
    return test(value);
  }

  private value(property: string): string | null {
    return this.current()?.properties.find((p) => p.name === property)?.value ?? null;
  }
}
