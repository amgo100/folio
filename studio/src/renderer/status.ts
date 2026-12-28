// The status bar and the notices beside it: messages, the document's state,
// a conflict with the disk and a refused edit, which stay until something
// answers them, the problems' count, the pinned compiler and the touches of
// source.

import type { EditorSession } from "@folio/editor";
import type { Panels } from "@folio/panels";

import type { ProjectInfo } from "../shared/messages.ts";
import { element } from "./dom.ts";
import type { Frame } from "./frame.ts";
import type { TouchLog } from "./touches.ts";

/** What the status bar shows the state of. */
export interface StatusHost {
  readonly info: ProjectInfo | null;
  readonly session: EditorSession | null;
  /** The paths whose buffers differ from what was saved. */
  modified(): string[];
}

/** The status bar's messages and the document's state. */
export class StatusBar {
  private readonly host: StatusHost;
  /** The document's state as the status bar showed it last. */
  private shownState = "";

  /** Counts messages, each finished step's from when it finished. */
  private messages = 0;

  /** The file whose conflict with the disk the status bar shows, until another message. */
  private conflict: string | null = null;
  private conflictNews = "";

  /** Why the last edit asked for was refused, until one is made. */
  private refusal: string | null = null;

  constructor(host: StatusHost) { this.host = host; }

  /**
   * Says why an edit asked for on the pages was not made: the pages being
   * laid out again, as after an undo, do not write over it (#2042). A
   * conflict with the disk is said again after it.
   */
  refused(why: string): void {
    const conflict = this.conflict;
    this.say(why);
    this.conflict = conflict;
    this.refusal = why;
  }

  /** Says a message, in place of any before. */
  say(text: string): void {
    this.messages += 1;
    this.conflict = null;
    element("status").textContent = text;
  }

  /** Says a problem, with the disk or in the main process: a message, which ends no conflict with the disk. */
  problem(text: string): void {
    this.messages += 1;
    element("status").textContent = text;
  }

  /** Says a finished step's status later, unless a newer message or finished step came since this call (#1930). */
  later(): (text: string) => void {
    const at = ++this.messages;
    return (text) => {
      if (this.messages === at) this.say(text);
    };
  }

  /** Remembers the conflict that `news` just told of: it stays in view until it ends. */
  conflicted(path: string, news: string): void {
    this.conflict = path;
    this.conflictNews = news;
  }

  /** An edit was made: a refusal before it is over, and a conflict it covered is said again. */
  edited(): void {
    if (this.refusal !== null && this.conflict !== null) element("status").textContent = this.conflictNews;
    this.refusal = null;
  }

  /** Shows the document's state; with `keep`, a message in the status bar stays. */
  showDocument(keep = false): void {
    const modified = this.host.modified();
    (element("save") as HTMLButtonElement).disabled = this.host.session === null;
    const name = this.host.info?.name ?? "";
    document.title = `${modified.length > 0 ? "• " : ""}${name} — Folio Studio`;
    const entry = this.host.info?.entry;
    const state = this.host.session === null ? "" : modified.length > 0 ? "Unsaved changes" : "Saved";
    element("doc-state").textContent = entry && this.host.session ? `${entry} · ${state.toLowerCase()}` : "";
    element("save-state").textContent = state;
    element("build-state").dataset.state = this.host.session === null ? "none" : this.host.session.laidOut ? "built" : "building";
    const pages = this.host.session?.view().lists.length ?? 0;
    // A conflict stays in view until its edits are saved or undone, here or
    // in another window.
    const ended = this.conflict !== null && !modified.includes(this.conflict);
    if (ended) this.conflict = null;
    if (!this.host.session?.laidOut || this.conflict !== null) return;
    // So does why an edit was not made, until the next edit or message.
    if (this.refusal !== null && element("status").textContent === this.refusal) return;
    if (keep && !ended && element("status").textContent !== this.shownState) return;
    // The document's state, not a message: `later` does not count it.
    element("status").textContent = this.shownState = `${name}: ${pages} page${pages === 1 ? "" : "s"}${modified.length > 0 ? " · unsaved changes" : ""}`;
  }
}

/** The problems' count, in the status bar and on the dock's tab. */
export function showProblems(panels: Panels | null, frame: Frame): void {
  const { errors, warnings, others } = panels?.diagnostics.counts ?? { errors: 0, warnings: 0, others: 0 };
  const total = errors + warnings + others;
  const parts = [errors > 0 ? `${errors} error${errors === 1 ? "" : "s"}` : "",
    warnings > 0 ? `${warnings} warning${warnings === 1 ? "" : "s"}` : "",
    others > 0 ? `${others} other${others === 1 ? "" : "s"}` : ""].filter(Boolean);
  const button = element("problems");
  button.textContent = total === 0 ? "No problems" : parts.join(" · ");
  button.dataset.severity = errors > 0 ? "error" : warnings > 0 ? "warning" : "none";
  frame.setBadge("dock", "problems", total === 0 ? null : String(total));
}

/** The toolbar's count of touches of source, shown once there is one. */
export function showTouches(touches: TouchLog): void {
  const count = element("touches");
  const n = touches.touches.length;
  count.hidden = n === 0;
  count.textContent = `Source touched ${n}×`;
  count.title = `Where source was needed (#160):\n${touches.text()}`;
}

/** The notice that the project pins another compiler than Studio's. */
export function showPin(pin: ProjectInfo["pin"]): void {
  const notice = element("pin");
  notice.hidden = !pin || pin.matches;
  if (pin && !pin.matches) {
    notice.textContent = `Folio ${pin.compiler} · pinned ${pin.pinned}`;
    notice.title = `This project pins Folio ${pin.pinned}. Studio builds and exports it with Folio ${pin.compiler}, `
      + "so its outputs may differ from those the pin promises; keep them with the version that built them.";
  }
  // Between pre-releases the project moves on by one press (D-2029-1).
  const move = element("pin-move");
  move.hidden = !pin?.movable;
  if (pin) move.textContent = `Pin Folio ${pin.compiler}`;
}
