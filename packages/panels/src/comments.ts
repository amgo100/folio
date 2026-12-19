// The comments panel (SPEC §12.5, #173): the comments in the sources of a
// project, written there as remarks (`/*? … */`), as a headless model on
// an `EditorSession` of @folio/editor. It lists each source's comments
// with the text each is on, and adds, replies to, resolves, edits and
// removes them by editing the source through the session, so each change
// is an undo step like any other edit and a person editing the file by
// hand sees and keeps them.
//
// A view draws a comment over the pages where the pages show its bytes
// (`Pages.find(path, start, end)` in `folio-node`); the panel itself draws
// nothing.

import type { EditorSession } from "@folio/editor";
import type { ByteRange } from "./core.ts";
import { Model } from "./models.ts";

/** A reply to a comment. */
export interface CommentReply { id: string; author: string; created: string | null; text: string }

/** A comment, as the core lists it. */
export interface DocComment {
  /** Its id, valid until the next edit of the source. */
  id: string;
  author: string;
  created: string | null;
  text: string;
  resolved: boolean;
  /** The bytes of the source it is on. */
  start: number;
  end: number;
  /** The text it is on. */
  quote: string;
  replies: CommentReply[];
}

/** A change to a source's comments. */
export type CommentChange =
  | { kind: "add"; start: number; end: number; author: string; created?: string | null; text: string }
  | { kind: "reply"; to: string; author: string; created?: string | null; text: string }
  | { kind: "resolve"; id: string; resolved: boolean }
  | { kind: "edit"; id: string; text: string }
  | { kind: "remove"; id: string };

/** A text edit of a source, in bytes. */
export interface CommentEdit { start: number; end: number; text: string }

type Maybe<T> = T | Promise<T>;

/** What the comments panel needs of a core. */
export interface CommentsCore {
  /** The comments in a source as its text is in the core. */
  comments(path: string): Maybe<DocComment[]>;
  /** The edits, latest first, that make a change to them. */
  edits(path: string, change: CommentChange): Maybe<CommentEdit[]>;
}

/** The parts of `folio-node`'s `Project` (API 0.2.23) the comments panel uses. */
export interface AddonCommentsProject {
  comments(path: string): unknown;
  commentEdits(path: string, change: CommentChange): unknown;
}

/** The comments panel's core on a `folio-node` `Project`. */
export function addonCommentsCore(project: AddonCommentsProject): CommentsCore {
  return {
    comments: (path) => project.comments(path) as DocComment[],
    edits: (path, change) => project.commentEdits(path, change) as CommentEdit[],
  };
}

/** Who writes, and the time new comments get. */
export interface CommentsOptions {
  author: string;
  /** The time now, as an RFC 3339 string; the host's clock, to the second, by default. */
  now?: () => string;
}

/** The comments panel: the comments on one source at a time. */
export class CommentsPanel extends Model {
  /** The source shown. */
  path: string | null = null;
  /** Its comments, in the order of their remarks. */
  comments: DocComment[] = [];
  /** The comment chosen, by the bytes it is on (ids change with edits). */
  selected: ByteRange | null = null;
  private readonly session: EditorSession;
  private readonly core: CommentsCore;
  private readonly options: Required<CommentsOptions>;
  private readonly unsubscribe: () => void;
  private chain: Promise<unknown> = Promise.resolve();
  /** Whether a reading of the comments after an edit waits to run. */
  private stale = false;
  /** Called with each failure of a call to the core or the session. */
  onError: (error: unknown) => void = (error) => console.error(error);

  constructor(session: EditorSession, core: CommentsCore, options: CommentsOptions) {
    super();
    this.session = session;
    this.core = core;
    this.options = {
      author: options.author,
      now: options.now ?? (() => new Date().toISOString().replace(/\.\d+Z$/u, "Z")),
    };
    this.unsubscribe = session.subscribe((change) => {
      if (change.kind === "text" && change.event?.path === this.path) this.textChanged();
    });
  }

  /** Who writes the comments and replies added from now on. */
  get author(): string {
    return this.options.author;
  }

  set author(name: string) {
    this.options.author = name;
  }

  /** The open comments, then the resolved ones. */
  get ordered(): DocComment[] {
    return [...this.comments.filter((c) => !c.resolved), ...this.comments.filter((c) => c.resolved)];
  }

  /** The comment chosen, if it is still there. */
  get chosen(): DocComment | null {
    const s = this.selected;
    return s === null ? null : this.comments.find((c) => c.start === s.start && c.end === s.end) ?? null;
  }

  /** The comments on byte `at`, innermost first: what a click on the text chooses. */
  at(at: number): DocComment[] {
    return this.comments
      .filter((c) => c.start <= at && (at < c.end || (c.start === c.end && at === c.start)))
      .sort((a, b) => (a.end - a.start) - (b.end - b.start));
  }

  /** Shows the comments in a source. */
  show(path: string): Promise<void> {
    this.path = path;
    this.selected = null;
    return this.refresh();
  }

  /** Reads the shown source's comments again. */
  refresh(): Promise<void> {
    return this.queue(() => this.reload());
  }

  /** Comments on bytes `range` of the shown source. */
  add(range: ByteRange, text: string): Promise<void> {
    const created = this.options.now();
    // The range is of the text as it is now: moved through the edits made
    // before the comment is.
    const asked = this.path === null ? null : this.session.text(this.path);
    return this.change("Add comment", (_, now) => {
      const moved = asked === null || now === null ? range : moveRange(asked, now, range);
      if (moved === null) throw new Error("Add comment: the text it was on has changed");
      return { kind: "add", start: moved.start, end: moved.end, author: this.options.author, created, text };
    });
  }

  /** Replies to a comment. */
  reply(to: string, text: string): Promise<void> {
    const created = this.options.now();
    return this.change("Reply to comment", (id) => ({ kind: "reply", to: id(to), author: this.options.author, created, text }));
  }

  /** Marks a comment resolved, or open again. */
  resolve(id: string, resolved = true): Promise<void> {
    return this.change(resolved ? "Resolve comment" : "Reopen comment", (now) => ({ kind: "resolve", id: now(id), resolved }));
  }

  /** Replaces the text of a comment or reply. */
  edit(id: string, text: string): Promise<void> {
    return this.change("Edit comment", (now) => ({ kind: "edit", id: now(id), text }));
  }

  /** Removes a comment with its replies, or one reply. */
  remove(id: string): Promise<void> {
    return this.change("Remove comment", (now) => ({ kind: "remove", id: now(id) }));
  }

  /** Chooses a comment, or none. */
  select(id: string | null): void {
    const comment = id === null ? null : this.comments.find((c) => c.id === id);
    this.selected = comment ? { start: comment.start, end: comment.end } : null;
    this.changed();
  }

  /** Stops following the session. */
  dispose(): void {
    this.unsubscribe();
  }

  /** Reads the comments again after an edit of the shown source, once for edits that come together. */
  private textChanged(): void {
    if (this.stale) return;
    this.stale = true;
    void this.queue(async () => {
      this.stale = false;
      await this.reload();
    });
  }

  /**
   * Makes a change once the session's edits before it reach the core:
   * the core's edits, as an undo step of their own. Ids are bytes, which
   * edits move, so `make` is given a function that finds, in the
   * comments as they are now, the comment the panel listed under an id
   * when the change was asked for (by its author, time, text and quote,
   * the nearest such).
   */
  private change(label: string, make: (now: (id: string) => string, text: string | null) => CommentChange): Promise<void> {
    // The source and comments the change was asked on, though another be
    // shown by the time it is made.
    const listed = [...this.comments];
    const path = this.path;
    return this.queue(async () => {
      if (path === null) return;
      for (let tries = 0; tries < 8; tries++) {
        await this.session.drained();
        const current = await this.core.comments(path);
        const against = this.session.text(path);
        const change = make((id) => {
          const [comment, reply] = id.split(".");
          const was = listed.find((c) => c.id === comment);
          if (was === undefined) return id;
          const same = current
            .filter((c) => c.author === was.author && c.created === was.created && c.text === was.text && c.quote === was.quote)
            .sort((a, b) => Math.abs(a.start - was.start) - Math.abs(b.start - was.start))[0];
          if (same === undefined) throw new Error(`${label}: the comment is no longer in the source`);
          return reply === undefined ? same.id : `${same.id}.${reply}`;
        }, against);
        const edits = await this.core.edits(path, change);
        // Made against the text the session holds, with no edit of its
        // own waiting; else made again.
        if (this.session.busy || this.session.text(path) !== against) continue;
        if (edits.length === 0) return;
        const ops = edits.map((e) => ({ op: "editSource" as const, range: { start: e.start, end: e.end }, text: e.text }));
        const made = await this.session.edit(path, label, ops);
        if (made === null) throw new Error(`${label}: the editor refused the edit`);
        if (path === this.path) await this.reload();
        return;
      }
      throw new Error(`${label}: the source kept changing`);
    });
  }

  private async reload(): Promise<void> {
    const path = this.path;
    if (path === null) return;
    const comments = await this.core.comments(path);
    if (path !== this.path) return;
    this.comments = comments;
    this.changed();
  }

  /** Runs calls one after another, so each sees the one before. */
  private queue<T>(task: () => Promise<T>): Promise<T> {
    const run = this.chain.then(task, task);
    this.chain = run.catch((error) => this.onError(error));
    return run;
  }
}

const encoder = new TextEncoder();

/**
 * Moves bytes `range` of `before` to where they are in `after`, which
 * differs from it in one stretch; null where that stretch meets them.
 */
function moveRange(before: string, after: string, range: ByteRange): ByteRange | null {
  if (before === after) return range;
  const a = encoder.encode(before);
  const b = encoder.encode(after);
  let p = 0;
  const max = Math.min(a.length, b.length);
  while (p < max && a[p] === b[p]) p++;
  let q = 0;
  while (q < max - p && a[a.length - 1 - q] === b[b.length - 1 - q]) q++;
  const shift = b.length - a.length;
  const move = (at: number): number | null => (at <= p ? at : at >= a.length - q ? at + shift : null);
  const start = move(range.start);
  const end = move(range.end);
  return start === null || end === null ? null : { start, end };
}
