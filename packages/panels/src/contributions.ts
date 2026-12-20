// Studio contributions (SPEC §3.2, §12.4, #1563): what the components a
// project uses add to an editor's window, as a headless model on the
// panels of an `EditorSession`. A component declares them as plain data
// (status items, summary panels, commands and variant roles); the core
// computes them for the build edited (`Project.contributions` in
// `folio-node`), and this model keeps them in step with edits and the
// build, runs the commands through the session and leads a summary row to
// where its instance is written. Every kind is drawn the same way for
// every component (`contributions-element.ts`), so a host knows no
// component.

import type { Contributions, ContributedCommand, SummaryRow, VariantRole } from "./core.ts";
import { mapOffset, type EditEvent, type Replacement } from "@folio/editor";
import { Model, type Panels } from "./models.ts";

/** The most edits a row is followed through before its panel is read again. */
const LOG_LIMIT = 10_000;

const NONE: Contributions = { status: [], panels: [], commands: [], roles: [] };

/** The contributions of a project's components for the build its panels edit. */
export class ContributionsModel extends Model {
  /** As the core last gave them; empty before the first reading or with a core that gives none. */
  current: Contributions = NONE;
  /** Why the last reading failed, until the next succeeds. */
  error: string | null = null;
  private readonly panels: Panels;
  private readonly delay: number;
  private pending: ReturnType<typeof setTimeout> | null = null;
  private chain: Promise<unknown> = Promise.resolve();
  /** Which reading is the last asked for: an older answer is dropped. */
  private asked = 0;
  private readonly stops: (() => void)[] = [];
  /**
   * The session's text edits so far, each a file's replacements, or `null`
   * for a change of text that names none, from edit `logStart` on: those
   * since the reading before the current one, at most `LOG_LIMIT`.
   */
  private edits = 0;
  private logStart = 0;
  private log: ({ path: string; changes: Replacement[][] } | null)[] = [];
  /** How many edits the current reading saw. */
  private readEdits = 0;
  /** Each row read, with how many edits its reading saw. */
  private readonly rows = new WeakMap<SummaryRow, number>();
  /** Called with each failure of a command. */
  onError: (error: unknown) => void = (error) => console.error(error);

  /**
   * `delay`: how long edits pause before the contributions are read again
   * (300 ms by default, as the editor lays pages out after typing).
   */
  constructor(panels: Panels, options: { delay?: number } = {}) {
    super();
    this.panels = panels;
    this.delay = options.delay ?? 300;
    this.stops.push(
      panels.session.subscribe((change) => {
        if (change.kind === "text") this.logged(change.event);
        if (change.kind === "text" || change.kind === "layout") this.later();
      }),
      // Another build edited: its values and rows.
      panels.builds.subscribe(() => this.later(0)),
    );
  }

  /** Whether the core gives contributions at all. */
  get supported(): boolean {
    return typeof this.panels.core.contributions === "function";
  }

  /** The role of a variant name, if a component gives it one. */
  role(variant: string | null): VariantRole | null {
    if (variant === null) return null;
    return this.current.roles.find((r) => r.variant === variant) ?? null;
  }

  /** Reads the contributions again. */
  refresh(): Promise<void> {
    const ask = ++this.asked;
    const run = this.chain.then(() => this.reload(ask));
    this.chain = run.catch(() => undefined);
    return run;
  }

  /**
   * The row as it stands in the text now: its place moved through the
   * edits made since the reading that gave it, which the core has not read
   * yet. `null` for a row of a reading older than the one before the
   * current, or where an edit since named no replacements.
   */
  async locate(row: SummaryRow): Promise<SummaryRow | null> {
    await this.panels.session.drained();
    const read = this.rows.get(row);
    if (read === undefined || read < this.logStart) return null;
    const location = row.location;
    if (!location || read === this.edits) return row;
    let { start, end } = location.bytes;
    for (const entry of this.log.slice(read - this.logStart)) {
      if (entry === null) return null;
      if (entry.path !== location.path) continue;
      for (const change of entry.changes) {
        // Text typed at the instance's start goes before it; a replacement
        // from its start keeps the start where it is.
        const typed = change.some((r) => r.start === start && r.end === start);
        start = mapOffset(start, change, typed ? "after" : "before");
        end = Math.max(start, mapOffset(end, change, "before"));
      }
    }
    return { ...row, location: { path: location.path, bytes: { start, end } } };
  }

  /** Leads the views to where a summary row's instance is written now; whether it is written anywhere. */
  async reveal(row: SummaryRow): Promise<boolean> {
    const now = await this.locate(row);
    if (!now?.location) return false;
    this.panels.emit({ kind: "reveal", path: now.location.path, range: now.location.bytes });
    return true;
  }

  /**
   * Runs a command: inserts its insert-menu entry at the caret as the
   * insert menu does, or sets a field of the innermost instance of its
   * element around the caret. Whether the core made the edit.
   */
  async run(command: ContributedCommand): Promise<boolean> {
    try {
      const { action } = command;
      if (action.kind === "insert") {
        if (this.panels.insert.items.length === 0) await this.panels.insert.refresh();
        const detail = `component \`${command.component}\``;
        const item = this.panels.insert.items.find((i) => i.entry === action.entry && i.detail === detail);
        return item ? await this.panels.insert.insert(item) : false;
      }
      if (action.kind === "setField") {
        const session = this.panels.session;
        await session.drained();
        const focus = session.focus;
        if (!focus) return false;
        const found = await this.panels.core.inspect(this.panels.build, focus.path, focus.offset);
        if (!found) return false;
        const around = [...found.ancestors, found.element].reverse();
        const element = around.find((e) => e.name === action.element && e.node !== null);
        if (!element || element.node === null) return false;
        const event = await session.edit(focus.path, `${command.label}`, [
          { op: "setField", node: element.node, field: action.field, value: action.value },
        ]);
        await this.panels.refreshAround();
        return event !== null && event.changes.length > 0;
      }
      return false;
    } catch (error) {
      this.onError(error);
      return false;
    }
  }

  /** Stops following the session and the build. */
  dispose(): void {
    for (const stop of this.stops.splice(0)) stop();
    if (this.pending !== null) clearTimeout(this.pending);
    this.pending = null;
  }

  /** Logs a text edit, for rows read before it. */
  private logged(event: EditEvent | undefined): void {
    this.edits++;
    if (!this.supported) {
      this.trim(this.edits);
      return;
    }
    this.log.push(event ? { path: event.path, changes: event.changes } : null);
    if (this.log.length > LOG_LIMIT) this.trim(this.edits - LOG_LIMIT);
  }

  /** Forgets the edits before edit `from`. */
  private trim(from: number): void {
    if (from <= this.logStart) return;
    this.log.splice(0, from - this.logStart);
    this.logStart = from;
  }

  /** Reads them again once edits pause, once for edits that come together. */
  private later(delay = this.delay): void {
    if (this.pending !== null) clearTimeout(this.pending);
    this.pending = setTimeout(() => {
      this.pending = null;
      void this.refresh();
    }, delay);
  }

  private async reload(ask: number): Promise<void> {
    const { core, build, lang } = this.panels;
    if (!core.contributions) return;
    let found: Contributions | null;
    let edits = this.edits;
    try {
      await this.panels.session.drained();
      edits = this.edits;
      found = await core.contributions({ ...build }, lang);
    } catch (error) {
      if (ask !== this.asked) return;
      this.error = error instanceof Error ? error.message : String(error);
      this.changed();
      return;
    }
    if (ask !== this.asked) return;
    this.current = found ?? NONE;
    // Keep the edits since the reading before this one, whose rows a view
    // may still show.
    const before = this.readEdits;
    this.readEdits = edits;
    this.trim(before);
    for (const panel of this.current.panels) for (const row of panel.rows ?? []) this.rows.set(row, edits);
    this.error = null;
    this.changed();
  }
}
