// The side-by-side view of another variant (SPEC §12.4, "Variants and
// targets", #153): a second page editor beside the first, on its own port
// to the core and its own `EditorSession`, laid out for the variant chosen.
// Both edit the same buffers in the core: each hears of the other's edits
// as of another window's (`windowApi`'s `changes`), so the exam and its
// mark scheme are edited side by side and each follows the other.

import { EditorSession } from "@folio/editor";
import type { FolioEditorElement } from "@folio/editor/element";

import type { BufferChange } from "../shared/messages.ts";
import type { StudioClient } from "./app.ts";

/** A second page editor laid out for another variant of the project. */
export class ComparePane {
  readonly client: StudioClient;
  readonly session: EditorSession;
  readonly variant: string | null;
  private readonly editor: FolioEditorElement;
  private revision: number;
  private readonly epoch: number;
  private closed = false;
  private readonly onLost: () => void;

  /**
   * Opens the entry in the pane for `variant`, as of the project's
   * `revision` and `epoch`, which the window's changes are counted from.
   */
  constructor(client: StudioClient, editor: FolioEditorElement, variant: string | null, entry: string,
    revision: number, epoch: number, onError: (error: unknown) => void, onLost: () => void) {
    this.client = client;
    this.editor = editor;
    this.variant = variant;
    this.revision = revision;
    this.epoch = epoch;
    this.onLost = onLost;
    Object.assign(client.build, { target: "pdf", variant, version: null });
    this.session = new EditorSession(client);
    this.session.onError = onError;
    editor.session = this.session;
    followComposition(this.session, client);
    void this.session.open(entry).then(() => {
      // Changes made before the entry's buffer opened are in its text.
      this.revision = Math.max(this.revision, client.openedAt);
      return this.follow();
    }).catch(onError);
  }

  /**
   * Follows the project: other views' edits, reloads and saves come into
   * this pane. A failure is shown and the pane asks again a moment later;
   * where it missed changes, or the project is another, it hands itself
   * back to the window (`onLost`), which opens the variant again.
   */
  private async follow(): Promise<void> {
    while (!this.closed) {
      try {
        const changes = await this.client.changes(this.revision, this.epoch);
        if (this.closed) return;
        if (changes.epoch !== this.epoch || changes.lost) {
          this.onLost();
          return;
        }
        for (const change of changes.changes) {
          await receive(this.session, change);
          this.revision = change.revision;
        }
        this.revision = changes.revision;
      } catch (error) {
        // Closing the pane closes its port: its wait ends.
        if (this.closed) return;
        this.session.onError(error);
        await new Promise((r) => setTimeout(r, 1000));
      }
    }
  }

  /** Stops following and lets go of the editor. */
  close(): void {
    this.closed = true;
    if (this.editor.session === this.session) this.editor.session = null;
    this.client.close();
  }
}

/**
 * Tells the core when an input method's composition opens and ends in a
 * session, so that no autosave writes it half made (#2033). Answers what
 * stops it.
 */
export function followComposition(session: EditorSession, client: StudioClient): () => void {
  let open = false;
  const tell = () => {
    const now = session.composition !== null;
    if (now === open) return;
    open = now;
    void client.composing(now).catch(() => {});
  };
  const stop = session.subscribe(tell);
  return () => {
    stop();
    if (open) void client.composing(false).catch(() => {});
  };
}

/**
 * Takes a change another view made into a session: an edit or reload of
 * a buffer it has open; and, of a file it has not opened (a stylesheet
 * the style editor changed), its pages laid out again.
 */
export async function receive(session: EditorSession, change: BufferChange): Promise<void> {
  if (!change.event || (change.kind !== "edit" && change.kind !== "reload")) return;
  if (session.text(change.path) !== null) await session.receive(change.event);
  else if (change.event.changes.length > 0) await session.invalidate();
}
