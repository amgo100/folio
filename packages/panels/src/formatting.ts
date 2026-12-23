// The local formatting panel (SPEC §12.4, "Semantic editing first"; §5.5;
// #150): in local mode, the look of the element at the caret changed for
// that element alone, as tracked overrides on its call (§5.4): a few
// common controls (bold, italic, colour, size, alignment), the element's
// own overrides, each removable, and promotion of them into an id rule.
// It is hidden in strict mode, where formatting goes through stylesheets.
// Each edit is the style editor's (`StyleEditor.format`), one undo step.

import type { StyleDeclaration, StyleProperty, Styles } from "./core.ts";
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

/**
 * The layout hints a call writes as fields (SPEC §5.4), tracked overrides
 * that drags and the inspector edit, not formatting: the panel neither
 * lists nor clears them. As `folio_component::LAYOUT_HINTS`.
 */
export const LAYOUT_HINTS = ["placement", "side", "width", "wrap-shape", "column-tracks", "break-before", "keep-with-next", "reserve"];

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
  /** The last computed style both answers agreed on. */
  private agreed: Styles | null = null;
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
    return this.editor.localFormatting;
  }

  /** The element's name, or null. */
  get element(): string | null {
    return this.editor.element?.name ?? null;
  }

  /** What names the element across redraws: its file and first byte. */
  get key(): string {
    return `${this.panels.inspector.path}:${this.editor.element?.range.start}`;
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
      if (LAYOUT_HINTS.includes(p.name)) continue;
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

  /**
   * What keeps an action to the element the panel shows now: run once it
   * shows another, the action is refused.
   */
  forShown(): (run: () => Promise<boolean>) => Promise<boolean> {
    return this.editor.forShown();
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
    return this.enqueue((at) => this.editor.format(property, value, at));
  }

  /**
   * Runs `job` once the edits before it are made, on the element shown when
   * it was asked for: refused where the panel is hidden then, or where the
   * caret has since moved to another element. `job` is given which
   * refusals its edits may clear.
   */
  private enqueue(job: (at: number) => Promise<boolean>): Promise<boolean> {
    const asked = this.shown ? this.editor.element : null;
    const path = this.panels.inspector.place()?.path ?? null;
    const at = this.editor.askedNow();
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
      return job(at);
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
    for (let i = 0; i < 3 && this.editor.element && !this.agree(); i++) {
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
    return this.enqueue((at) => this.editor.format(property, null, at));
  }

  /**
   * Takes away all its own overrides, one undo step each, as one queued
   * job: edits asked for meanwhile wait for it, and it stops where the
   * caret leaves the element or the core refuses.
   */
  clear(): Promise<boolean> {
    return this.enqueue(async (at) => {
      const start = this.editor.element?.range.start;
      let made = false;
      const tried = new Set<string>();
      for (;;) {
        await this.fresh();
        if (this.editor.element?.range.start !== start) return made;
        const next = this.overrides.find((o) => !tried.has(o.property));
        if (!next) return made;
        tried.add(next.property);
        if (!(await this.editor.format(next.property, null, at))) return made;
        made = true;
      }
    });
  }

  /** Moves its overrides into an id rule of the overrides sheet, checked to change no output. */
  promote(): Promise<boolean> {
    return this.enqueue((at) => this.editor.promote({ kind: "id" }, at));
  }

  /** Whether the style panel and the style editor answer about the same element, as it is now. */
  private agree(): boolean {
    const styles = this.panels.styles.styles;
    const element = this.editor.element;
    if (!styles || !element) return false;
    const a = styles.element.range;
    const b = element.range;
    return styles.element.name === element.name && Math.abs(a.start - b.start) <= 1 && a.end === b.end;
  }

  /** The computed style of the style editor's element, where the style panel has it. */
  private current(): { element: { path: string | null; range: { start: number; end: number } }; properties: StyleProperty[] } | null {
    const styles = this.panels.styles.styles;
    const element = this.editor.element;
    if (!styles || !element) return null;
    // The two follow the same inspector; until both answer, they may
    // differ. One may count a call from its `#`, the other from its name.
    if (this.agree()) {
      this.agreed = styles;
      return styles;
    }
    const b = element.range;
    // Between an edit and the second answer, the last agreed style of the
    // same element, so that the panel does not blink.
    const kept = this.agreed;
    if (kept && kept.element.name === element.name && Math.abs(kept.element.range.start - b.start) <= 1) return kept;
    return null;
  }

  /**
   * Turns a look over, decided in the queue from the state the edits
   * before it left, so that a second click undoes the first.
   */
  private toggle(property: string, test: (value: string) => boolean, on: () => boolean,
    yes: string, no: string): Promise<boolean> {
    return this.enqueue(async (at) => {
      const want = !on();
      if (this.beaten(property)) {
        return this.refuse(`A stronger declaration sets ${property}; change it in the style rules.`);
      }
      // One edit, one undo step: the own override taken away where what is
      // under it gives the wanted look, or where nothing declared is under
      // it and the wanted look is the plain one; else written with the
      // wanted value. Either way, a look that does not change is reported.
      if (this.hasOverride(property)) {
        const under = this.underneath(property, test);
        if (under === want || (under === null && !want)) {
          const made = await this.editor.format(property, null, at);
          if (made && on() !== want) {
            this.refuse(`Without its override the element still takes ${property} from elsewhere; undo it and change the style rules.`);
          }
          return made;
        }
      }
      const made = await this.editor.format(property, want ? yes : no, at);
      if (made && on() !== want) {
        this.refuse(`A stronger declaration sets ${property}, so the override changes nothing; undo it and change the style rules.`);
      }
      return made;
    });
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
