// The comments panel (SPEC §12.5, #173): the comments on the sources of a
// project, kept beside them in the project's store (never in the sources),
// as a headless model on an `EditorSession` of @folio/editor. It lists
// each source's comments with where each is found now, adds, replies to,
// resolves, edits and removes them, and moves their anchors through the
// session's edits (found again in the edited text), so a comment stays on the words it was written on. A
// comment found nowhere after an outside change is `detached`: the panel
// shows it apart until it is removed.
//
// A view draws a comment over the pages where the pages show its bytes
// (`Pages.find(path, start, end)` in `folio-node`); the panel itself draws
// nothing.

import type { EditorSession, EditEvent } from "@folio/editor";
import type { ByteRange } from "./core.ts";
import { Model } from "./models.ts";

/** A reply to a comment. */
export interface CommentReply { id: string; author: string; created: string | null; text: string }

/** A comment, as the core lists it. */
export interface DocComment {
  id: string;
  author: string;
  created: string | null;
  text: string;
  resolved: boolean;
  /** The bytes of the source it is on now. */
  start: number;
  end: number;
  /** The text it was written on. */
  quote: string;
  /** `moved`: found elsewhere, or its text changed in place; `detached`: found nowhere. */
  placement: "exact" | "moved" | "detached";
  replies: CommentReply[];
}

/** A new comment or reply. */
export interface NewNote { id: string; author: string; created?: string | null; text: string }

type Maybe<T> = T | Promise<T>;

/** What the comments panel needs of a core. */
export interface CommentsCore {
  comments(path: string): Maybe<DocComment[]>;
  add(path: string, range: ByteRange, note: NewNote): Maybe<DocComment>;
  reply(path: string, to: string, note: NewNote): Maybe<void>;
  resolve(path: string, id: string, resolved: boolean): Maybe<void>;
  edit(path: string, id: string, text: string): Maybe<void>;
  remove(path: string, id: string): Maybe<boolean>;
  /**
   * Moves the anchors through an editing event's changes, for a host that
   * applies them as they happen; the panel itself finds anchors again
   * (`reanchor`) after edits.
   */
  follow(path: string, changes: EditEvent["changes"]): Maybe<void>;
  /** Finds the anchors again after an outside change. */
  reanchor(path: string): Maybe<{ id: string; placement: DocComment["placement"] }[]>;
}

/** The parts of `folio-node`'s `Project` (API 0.2.11) the comments panel uses. */
export interface AddonCommentsProject {
  comments(store: object, path: string): unknown;
  addComment(store: object, path: string, start: number, end: number, comment: NewNote): unknown;
  replyComment(store: object, path: string, to: string, reply: NewNote): void;
  resolveComment(store: object, path: string, id: string, resolved: boolean): void;
  editComment(store: object, path: string, id: string, text: string): void;
  removeComment(store: object, path: string, id: string): boolean;
  followComments(store: object, path: string, changes: unknown): void;
  reanchorComments(store: object, path: string): unknown;
}

/** The comments panel's core on a `folio-node` `Project` and the store it was opened from. */
export function addonCommentsCore(project: AddonCommentsProject, store: object): CommentsCore {
  return {
    comments: (path) => project.comments(store, path) as DocComment[],
    add: (path, range, note) => project.addComment(store, path, range.start, range.end, note) as DocComment,
    reply: (path, to, note) => project.replyComment(store, path, to, note),
    resolve: (path, id, resolved) => project.resolveComment(store, path, id, resolved),
    edit: (path, id, text) => project.editComment(store, path, id, text),
    remove: (path, id) => project.removeComment(store, path, id),
    follow: (path, changes) => project.followComments(store, path, changes),
    reanchor: (path) => project.reanchorComments(store, path) as { id: string; placement: DocComment["placement"] }[],
  };
}

/** Who writes, and how new comments get their ids and times. */
export interface CommentsOptions {
  author: string;
  /** A new id, unique in the project; random by default. */
  newId?: () => string;
  /** The time now, as an RFC 3339 string; the host's clock by default. */
  now?: () => string;
}

/** The comments panel: the comments on one source at a time. */
export class CommentsPanel extends Model {
  /** The source shown. */
  path: string | null = null;
  /** Its comments, in the order of their anchors. */
  comments: DocComment[] = [];
  /** The comment chosen, by id. */
  selected: string | null = null;
  private readonly core: CommentsCore;
  private readonly options: Required<CommentsOptions>;
  private readonly unsubscribe: () => void;
  private chain: Promise<unknown> = Promise.resolve();
  /** Sources edited whose anchors wait to be found again. */
  private readonly edited = new Set<string>();
  /** Called with each failure of a call to the core. */
  onError: (error: unknown) => void = (error) => console.error(error);

  constructor(session: EditorSession, core: CommentsCore, options: CommentsOptions) {
    super();
    this.core = core;
    this.options = {
      author: options.author,
      newId: options.newId ?? (() => `c-${crypto.randomUUID()}`),
      now: options.now ?? (() => new Date().toISOString()),
    };
    this.unsubscribe = session.subscribe((change) => {
      if (change.kind === "text" && change.event) this.textChanged(change.event);
    });
  }

  /** The comments that are found in the source, open first, then resolved. */
  get anchored(): DocComment[] {
    const found = this.comments.filter((c) => c.placement !== "detached");
    return [...found.filter((c) => !c.resolved), ...found.filter((c) => c.resolved)];
  }

  /** The comments found nowhere, shown apart. */
  get detached(): DocComment[] {
    return this.comments.filter((c) => c.placement === "detached");
  }

  /** The comments whose anchors hold byte `at`, innermost first: what a click on the text chooses. */
  at(at: number): DocComment[] {
    return this.anchored
      .filter((c) => c.start <= at && (at < c.end || (c.start === c.end && at === c.start)))
      .sort((a, b) => (a.end - a.start) - (b.end - b.start));
  }

  /**
   * Shows the comments on a source, found again in its text first, so that
   * the anchors hold their quotes before the session's edits move them.
   */
  show(path: string): Promise<void> {
    this.path = path;
    this.selected = null;
    return this.queue(async () => {
      await this.core.reanchor(path);
      if (path !== this.path) return;
      await this.reload();
    });
  }

  /** Reads the source's comments again. */
  refresh(): Promise<void> {
    return this.queue(async () => {
      const path = this.path;
      if (path === null) return;
      const comments = await this.core.comments(path);
      if (path !== this.path) return;
      this.comments = comments;
      this.changed();
    });
  }

  /** Comments on bytes `range` of the shown source; resolves to the new comment. */
  add(range: ByteRange, text: string): Promise<DocComment | null> {
    return this.queue(async () => {
      if (this.path === null) return null;
      const added = await this.core.add(this.path, range, this.note(text));
      this.selected = added.id;
      await this.reload();
      return added;
    });
  }

  /** Replies to a comment. */
  reply(to: string, text: string): Promise<void> {
    return this.change((path) => this.core.reply(path, to, this.note(text)));
  }

  /** Marks a comment resolved, or open again. */
  resolve(id: string, resolved = true): Promise<void> {
    return this.change((path) => this.core.resolve(path, id, resolved));
  }

  /** Replaces the text of a comment or reply. */
  edit(id: string, text: string): Promise<void> {
    return this.change((path) => this.core.edit(path, id, text));
  }

  /** Removes a comment with its replies, or one reply. */
  remove(id: string): Promise<void> {
    if (this.selected === id) this.selected = null;
    return this.change(async (path) => { await this.core.remove(path, id); });
  }

  /** Finds the comments again after the source changed outside the editor, as after a reload. */
  reanchor(): Promise<void> {
    return this.change(async (path) => { await this.core.reanchor(path); });
  }

  /** Chooses a comment, or none. */
  select(id: string | null): void {
    this.selected = id;
    this.changed();
  }

  /** Stops following the session. */
  dispose(): void {
    this.unsubscribe();
  }

  /**
   * Finds the anchors of an edited source again in its text, and reads the
   * shown source's comments again. Finding again is idempotent, so a host
   * that also moves the anchors through the edit's changes (`follow`) does
   * not move them twice; edits that come while a call runs are found in
   * one call after it.
   */
  private textChanged(event: EditEvent): void {
    if (event.changes.length === 0 || this.edited.has(event.path)) return;
    this.edited.add(event.path);
    void this.queue(async () => {
      this.edited.delete(event.path);
      await this.core.reanchor(event.path);
      if (event.path === this.path) await this.reload();
    });
  }

  private note(text: string): NewNote {
    return { id: this.options.newId(), author: this.options.author, created: this.options.now(), text };
  }

  private change(f: (path: string) => Maybe<void>): Promise<void> {
    return this.queue(async () => {
      if (this.path === null) return;
      await f(this.path);
      await this.reload();
    });
  }

  private async reload(): Promise<void> {
    if (this.path === null) return;
    this.comments = await this.core.comments(this.path);
    this.changed();
  }

  /** Runs calls to the core one after another, so each sees the one before. */
  private queue<T>(task: () => Promise<T>): Promise<T> {
    const run = this.chain.then(task, task);
    this.chain = run.catch((error) => this.onError(error));
    return run;
  }
}
