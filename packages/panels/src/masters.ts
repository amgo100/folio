// The master editor (SPEC §7.1, §11.3, §12.4, #152): the page masters of
// a project's stylesheets (`page`, `page:first`, `page.landscape`, with
// their headers and footers), its slide masters with their placeholders
// and its slide layouts, each property written to the stylesheet as a
// declaration of the master's rule. A headless model, as the panels of
// `models.ts` are; `<folio-master-editor>` draws it.

import type { Panels } from "./models.ts";
import { Model } from "./models.ts";
import { Refusals } from "./press.ts";
import type { Masters, MasterTarget, SheetRule, StyleChange, StyleCore } from "./style.ts";
import { Latest, makeChange, message, ruleNow } from "./style.ts";

/** A master the editor shows, with the rules that style it. */
export interface MasterEntry {
  /** What a property edit names. */
  target: MasterTarget;
  /** `page`, `page.landscape footer`, `slide-master "Lesson" title`. */
  title: string;
  /** Its rules, those of packages first ({@link SheetRule.package}). */
  rules: SheetRule[];
  /**
   * Whether it cannot be changed: a slide master or layout that a package
   * defines and the project's own sheets do not. A page master is not, as the project's rules for it
   * come after a package's.
   */
  readOnly: boolean;
}

/** The master editor: the project's masters and their properties. */
export class MasterEditor extends Model {
  masters: Masters | null = null;
  /** Why the last edit was refused, until the next one. */
  error: string | null = null;
  private readonly refusals = new Refusals();
  private readonly latest = new Latest();
  /** The last edit asked for, which the next waits for; it never fails. */
  private queue: Promise<unknown> = Promise.resolve();
  readonly panels: Panels;
  readonly core: StyleCore;
  private readonly stop: () => void;
  private timer: ReturnType<typeof setTimeout> | null = null;

  constructor(panels: Panels, core: StyleCore, options: { delay?: number } = {}) {
    super();
    this.panels = panels;
    this.core = core;
    const delay = options.delay ?? 300;
    // Text changes may change the masters: read them again once typing pauses.
    this.stop = panels.session.subscribe((change) => {
      if (change.kind !== "text") return;
      if (this.timer) clearTimeout(this.timer);
      this.timer = setTimeout(() => {
        this.timer = null;
        void this.refresh().catch((e) => this.fail(e));
      }, delay);
    });
  }

  /** Stops following the text. */
  dispose(): void {
    this.stop();
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
  }

  /** Reads the masters again. */
  async refresh(): Promise<void> {
    const answer = await this.latest.run(async () => {
      await this.panels.session.drained();
      return this.core.masters();
    });
    if (answer === "stale") return;
    this.masters = answer.value;
    this.changed();
  }

  /** Every master and part, in the order an editor lists them: pages, then slide masters, then layouts. */
  entries(): MasterEntry[] {
    const found: Omit<MasterEntry, "readOnly">[] = [];
    this.collect(found);
    return found.map((e) => ({ ...e, readOnly: e.target.kind !== "page" && e.rules.some((r) => !!r.package) }));
  }

  private collect(out: Omit<MasterEntry, "readOnly">[]): void {
    const masters = this.masters;
    if (!masters) return;
    for (const page of masters.pages) {
      const master = page.master.selector;
      out.push({ target: { kind: "page", master }, title: master, rules: page.rules });
      out.push({ target: { kind: "page", master, part: "header" }, title: `${master} header`, rules: page.header });
      out.push({ target: { kind: "page", master, part: "footer" }, title: `${master} footer`, rules: page.footer });
    }
    for (const slide of masters.slides) {
      out.push({ target: { kind: "slide", name: slide.name }, title: `slide-master "${slide.name}"`, rules: slide.rules });
      const names = [...new Set(slide.placeholders.map((p) => p.selector))];
      for (const name of names) {
        out.push({
          target: { kind: "slide", name: slide.name, placeholder: name },
          title: `slide-master "${slide.name}" ${name}`,
          rules: slide.placeholders.filter((p) => p.selector === name),
        });
      }
    }
    for (const layout of masters.layouts) {
      out.push({ target: { kind: "layout", name: layout.selector }, title: `slide-layout "${layout.selector}"`, rules: [layout] });
    }
  }

  /** The value a master's rules give a property: the last declaration of the last rule. */
  value(entry: MasterEntry, property: string): string | null {
    let value: string | null = null;
    for (const rule of entry.rules) {
      for (const d of rule.declarations) if (d.property === property) value = d.value;
    }
    return value;
  }

  /**
   * Sets a property of a master or part, or takes it away with null: in
   * the last rule that styles it, or a new rule in `sheet` (the project's
   * first stylesheet by default).
   */
  setProperty(target: MasterTarget, property: string, value: string | null, sheet?: string): Promise<boolean> {
    const label = value === null ? `Remove ${property}` : `Set ${property}`;
    return this.make(label, () => this.core.setMasterProperty(sheet ?? null, target, property, value));
  }

  /** Sets a property in one of a master's rules, or takes it away with null; refused for a package's rule. */
  setRuleProperty(rule: SheetRule, property: string, value: string | null): Promise<boolean> {
    if (rule.package) return this.refuse(`\`${rule.selector}\` is a rule of the package \`${rule.package}\``);
    const label = value === null ? `Remove ${property}` : `Set ${property}`;
    return this.make(label, async () => this.core.setDeclaration(await ruleNow(this.core, rule), property, value));
  }

  /** Makes a named page master (`page.landscape`) with its first property; `break-before: page(name)` starts it. */
  addPageMaster(name: string, property = "page-size", value = "A4 landscape", sheet?: string): Promise<boolean> {
    if (!/^[A-Za-z][\w-]*$/u.test(name)) return this.refuse(`\`${name}\` is not a master name`);
    return this.setProperty({ kind: "page", master: `page.${name}` }, property, value, sheet);
  }

  /** Makes a slide master with a first property of a placeholder (`title`, `body`) or of the master itself. */
  addSlideMaster(name: string, property: string, value: string, placeholder?: string, sheet?: string): Promise<boolean> {
    if (name.trim() === "") return this.refuse("a slide master has a name");
    return this.setProperty(placeholder === undefined ? { kind: "slide", name } : { kind: "slide", name, placeholder }, property, value, sheet);
  }

  private refuse(error: string): Promise<boolean> {
    this.error = error;
    this.changed();
    return Promise.resolve(false);
  }

  private fail(error: unknown): void {
    this.refusals.refused();
    this.error = message(error);
    this.changed();
  }

  private make(label: string, ask: () => StyleChange | Promise<StyleChange>): Promise<boolean> {
    const asked = this.refusals.asked();
    // One at a time, each asked for on the text the one before left.
    const made = this.queue.then(() => this.edit(label, ask, asked));
    this.queue = made;
    return made;
  }

  private async edit(label: string, ask: () => StyleChange | Promise<StyleChange>, asked: number): Promise<boolean> {
    // Why an edit was refused since this one was asked for stays.
    if (this.refusals.clears(asked)) this.error = null;
    try {
      await this.panels.session.drained();
      const change = await ask();
      const made = await makeChange(this.panels.session, change, label);
      await this.refresh();
      return made && change.files.length > 0;
    } catch (error) {
      this.fail(error);
      return false;
    }
  }
}
