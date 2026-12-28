// What of the project's text is on disk (SPEC §12.4, #2033): which buffers
// this window edited, which of them a save wrote, and handing the core every
// edit still held before the window goes.

import { sliceBytes } from "@folio/editor";

import type { BufferChange } from "../shared/messages.ts";
import type { ComparePane } from "./compare.ts";
import { element, typedField } from "./dom.ts";
import type { DrawingEditing } from "./drawing.ts";
import type { WindowHost } from "./host.ts";
import type { MathEditing } from "./math.ts";

/** What saving sees of the window: everything that may hold an edit. */
export interface SavingHost extends WindowHost {
  readonly compare: ComparePane | null;
  readonly math: MathEditing | null;
  readonly drawing: DrawingEditing | null;
  /** Shows the document's state; with `keep`, a message in the status bar stays. */
  showState(keep?: boolean): void;
  /** Says a problem, which ends no conflict with the disk. */
  problem(text: string): void;
  /** Says a finished step's status later, unless a newer message came. */
  statusLater(): (text: string) => void;
}

/** The buffers' state against the disk. */
export class Saving {
  private readonly host: SavingHost;
  /** The paths with buffers open in the session. */
  private readonly paths = new Set<string>();
  /** The paths the core said are not on disk after a save, or in conflict: a session may take them for saved, or not have them open. */
  private readonly unwritten = new Set<string>();
  /** How often each file's save did not reach the disk. */
  private readonly unwrittenTimes = new Map<string, number>();
  /** Each path's buffer revision when it was last saved. */
  private readonly saved = new Map<string, number>();

  constructor(host: SavingHost) { this.host = host; }

  /** A buffer was opened, or edited, in the session. */
  opened(path: string): void { this.paths.add(path); }

  /** A file was renamed or deleted. */
  gone(path: string): void { this.paths.delete(path); }

  /** An edit made here answered: the core says itself where its text is not on disk. */
  edited(path: string): void { this.unwritten.delete(path); }

  /** A buffer is on disk as of this revision. */
  written(path: string, revision: number): void { this.saved.set(path, revision); }

  /** Another project: what this window edited was the last one's. */
  clear(): void {
    this.paths.clear();
    this.unwritten.clear();
    this.saved.clear();
  }

  /** What a change made elsewhere says of its file on disk. */
  heard(change: BufferChange): void {
    // A save that did not reach the disk, or a file changed there meanwhile.
    if (change.kind === "unsaved" || change.kind === "conflict") {
      this.saved.delete(change.path);
      this.unwritten.add(change.path);
      this.unwrittenTimes.set(change.path, (this.unwrittenTimes.get(change.path) ?? 0) + 1);
    } else if (change.kind === "saved" || change.kind === "reload" || change.kind === "removed"
      || (change.kind === "edit" && change.event?.state.modified === false)) {
      // An edit undone in another window too, of a file not open here.
      this.unwritten.delete(change.path);
    }
  }

  /** The paths whose buffers differ from what was saved. */
  modified(): string[] {
    const session = this.host.session;
    if (!session) return [];
    return [...new Set([...this.paths, ...this.unwritten])].filter((path) => {
      if (this.unwritten.has(path)) return true;
      const state = session.state(path);
      return state !== null && state.modified && this.saved.get(path) !== state.revision;
    });
  }

  /**
   * Saves every modified buffer: the main process writes the files, and
   * they are said to be saved once it has.
   */
  async save(): Promise<void> {
    const session = this.host.session;
    if (!session) return;
    await session.drained();
    const paths = this.modified();
    const say = this.host.statusLater();
    const sent: string[] = [];
    const saved: string[] = [];
    const failed: string[] = [];
    for (const path of paths) {
      try {
        const times = this.unwrittenTimes.get(path);
        const state = await this.host.client.save(path);
        sent.push(path);
        // The news that the disk refused it can come before this answer:
        // the file stays unsaved.
        if (this.unwrittenTimes.get(path) !== times) continue;
        this.saved.set(path, state.revision);
        this.unwritten.delete(path);
      } catch (e) {
        failed.push(`${path} (${e instanceof Error ? e.message : String(e)})`);
      }
    }
    this.host.showState();
    try {
      // Those an autosave or an earlier save has on their way too.
      for (const { path, why } of await this.host.client.saved(sent)) {
        if (why === null) saved.push(path);
        else failed.push(`${path} (${why})`);
      }
    } catch (e) {
      failed.push(`${sent.join(", ") || "what is on its way to the disk"} (${e instanceof Error ? e.message : String(e)})`);
    }
    // Another project opened meanwhile.
    if (this.host.session !== session) return;
    if (failed.length > 0) this.host.problem(`Not saved: ${failed.join("; ")}`);
    else say(saved.length === 0 ? "Nothing to save." : `Saved ${saved.join(", ")}.`);
  }

  /** Whether the window holds edits the core has not taken: calls waiting, a composition, a field being typed in. */
  get holding(): boolean {
    const sessions = [this.host.session, this.host.compare?.session];
    return sessions.some((s) => s && (s.busy || s.composition !== null)) || typedField() !== null
      || (this.host.math?.busy ?? false) || (this.host.drawing?.writing ?? false);
  }

  /**
   * Hands the core every edit the window still holds (#2033): the field
   * being typed in is left, which writes it, a composition is committed as
   * it stands, and the calls waiting are made. The files the window shows
   * as unsaved then; at once where the core has stopped.
   */
  async flush(core = true): Promise<string[]> {
    if (!core) {
      // An edit made since it stopped waits for an answer that never comes.
      const waiting = [this.host.session, this.host.compare?.session].some((s) => s?.busy)
        ? [element("source-path").textContent || this.host.info?.entry, this.host.session?.focus?.path].filter((p) => !!p) as string[] : [];
      return [...new Set([...this.modified(), ...waiting])];
    }
    typedField()?.blur();
    const sessions = [this.host.session, this.host.compare?.session].filter((s) => !!s);
    for (const session of sessions) {
      // Its keys that still wait may open it, change it or end it.
      await session.drained();
      const comp = session.composition;
      if (comp) await session.compositionCommit(sliceBytes(session.text(comp.path) ?? "", comp.start, comp.end));
    }
    // A field's change may ask the core for its edit before it makes it:
    // what the core was asked before is answered before `info`.
    for (let turn = 0; turn < 3; turn++) {
      // A formula's and a drawing's edits wait in queues of their own.
      await this.host.math?.drained();
      await this.host.drawing?.drained();
      await this.host.client.info();
      for (const session of sessions) await session.drained();
    }
    return this.modified();
  }
}
