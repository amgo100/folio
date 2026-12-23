// Comments in the page view (SPEC §12.5, #173): the comments panel of
// @folio/panels on the window's session, shown beside the other panels,
// and each comment drawn over the pages where they show the text it is on
// (`Pages.find` in the core). The panel lists the comments of the source
// the caret is in; a comment chosen in the list, or by the caret standing
// in its text, is drawn stronger and its page revealed. Adding, replying,
// resolving and removing edit the source through the session, so each is
// an undo step like any other edit.

import type { EditorSession } from "@folio/editor";
import type { FolioEditorElement } from "@folio/editor/element";
import { type CommentChange, type CommentEdit, type DocComment, CommentsPanel, PressGate } from "@folio/panels";
import type { Mark } from "@folio/viewer";

/** A part of a page that shows a comment's text, in points (`Pages.find`). */
export interface CommentArea { page: number; x: number; y: number; width: number; height: number; glyphs: boolean }

/** A comment of a source as the pages laid out last show it (`windowApi`'s `commentAreas`). */
export interface ShownComment { start: number; end: number; resolved: boolean; areas: CommentArea[] }

/** The core's comment calls. */
export interface CommentsCalls {
  comments(path: string): Promise<DocComment[]>;
  commentEdits(path: string, change: CommentChange): Promise<CommentEdit[]>;
  /** Where the pages of the layout `token` names show a source's comments; null once it is not the last. */
  commentAreas(token: number, path: string): Promise<ShownComment[] | null>;
}

/** Where the name comments are written under is kept between sessions. */
const AUTHOR_KEY = "folio-studio:author";

/** The comments of one session: the panel and the highlights over the pages. */
export class Comments {
  readonly panel: CommentsPanel;
  /** Where the pages laid out last show the comments of the source shown. */
  private shown: { path: string; token: number; comments: ShownComment[] } | null = null;
  /** The pages that have highlights set over them. */
  private readonly drawn = new Set<number>();
  /**
   * The comment whose reply is being written, by what it says (its bytes
   * move with every edit before it), with the draft.
   */
  private replying: { who: string; text: string } | null = null;
  private draft = "";
  private asked = 0;
  private closed = false;
  /** Why comments cannot be read, once the first reading failed (an addon before API 0.2.23). */
  private off: string | null = null;
  /** Whether the last reading of the source shown failed, so that the caret's next move reads it again. */
  private unread = false;
  private readonly stops: (() => void)[] = [];
  private readonly session: EditorSession;
  private readonly calls: CommentsCalls;
  private readonly layer: Pick<FolioEditorElement, "setOverlay">;
  private readonly root: HTMLElement;
  private readonly press: PressGate;
  private readonly reveal: (page: number) => void;
  private readonly onError: (error: unknown) => void;

  constructor(
    session: EditorSession, calls: CommentsCalls, layer: Pick<FolioEditorElement, "setOverlay">, root: HTMLElement,
    reveal: (page: number) => void, onError: (error: unknown) => void,
  ) {
    this.session = session;
    this.calls = calls;
    this.layer = layer;
    this.root = root;
    this.press = new PressGate(root);
    this.reveal = reveal;
    this.onError = onError;
    let author = "";
    try {
      author = localStorage.getItem(AUTHOR_KEY) ?? "";
    } catch {
      // Storage refused: the name lasts for this session.
    }
    this.panel = new CommentsPanel(session, { comments: (p) => calls.comments(p), edits: (p, c) => calls.commentEdits(p, c) },
      { author });
    this.panel.onError = onError;
    this.stops.push(this.panel.subscribe(() => {
      this.render();
      this.highlight();
    }));
    this.stops.push(session.subscribe((change) => {
      if (change.kind === "layout") void this.find();
      else if (change.kind === "text") {
        // The areas are of text that has changed: taken away, and those
        // still to come dropped, until the next layout asks again.
        this.asked += 1;
        this.shown = null;
        this.highlight();
      } else if (change.kind === "selection") this.follow();
    }));
    this.render();
  }

  /** How many highlights are drawn over the pages. */
  get highlights(): number {
    const shown = this.current();
    if (!shown) return 0;
    return shown.comments.filter((c) => !c.resolved || this.isChosen(c)).reduce((n, c) => n + c.areas.length, 0);
  }

  /**
   * Shows the comments of a source. With an addon that reads no comments
   * the panel says so and follows nothing more; another failure is
   * reported (`onError`) and the next move of the caret tries again.
   */
  async show(path: string): Promise<void> {
    if (this.off !== null || this.closed) return;
    try {
      await this.panel.show(path);
      this.unread = false;
    } catch (e) {
      // The panel reported it. The comments listed were another source's.
      const message = e instanceof Error ? e.message : String(e);
      this.panel.comments = [];
      this.unread = true;
      this.shown = null;
      this.highlight();
      this.render();
      if (/reads no comments/u.test(message)) {
        this.off = message;
        for (const stop of this.stops.splice(0)) stop();
        this.panel.dispose();
        this.render();
      }
      return;
    }
    await this.find();
  }

  /** Stops following the session and takes the panel and the highlights away. */
  close(): void {
    this.closed = true;
    this.press.cancel();
    for (const stop of this.stops.splice(0)) stop();
    this.panel.dispose();
    for (const page of this.drawn) this.layer.setOverlay(page, null);
    this.drawn.clear();
    this.root.replaceChildren();
  }

  /** Comments on the text selected. */
  async add(text: string): Promise<void> {
    const range = this.commentable();
    if (text.trim() === "") return;
    await this.panel.add({ start: range.start, end: range.end }, text);
  }

  /** The text selected in the source shown, which a new comment goes on; refused otherwise. */
  private commentable(): { start: number; end: number } {
    const range = this.session.range();
    if (!range) throw new Error("Select the text to comment on first");
    if (range.path !== this.panel.path) throw new Error(`The comments shown are of ${this.panel.path ?? "no source"}: select text there`);
    return range;
  }

  /** Asks where the pages laid out last show the comments, and draws them there. */
  private async find(): Promise<void> {
    const path = this.panel.path;
    const token = this.session.token;
    const asked = ++this.asked;
    if (path === null || token === undefined || !this.session.laidOut) return;
    let comments: ShownComment[] | null;
    try {
      comments = await this.calls.commentAreas(token, path);
    } catch (e) {
      this.onError(e);
      return;
    }
    // A later layout or edit asks again.
    if (this.closed || asked !== this.asked || this.session.token !== token || path !== this.panel.path) return;
    // Null: the sources have moved on from these pages, so the areas would
    // stand out of place; the next layout asks again.
    this.shown = comments === null ? null : { path, token, comments };
    this.highlight();
  }

  /** The areas of the comments shown, while they are of the pages the session shows. */
  private current(): { comments: ShownComment[] } | null {
    const shown = this.shown;
    return shown && shown.path === this.panel.path && shown.token === this.session.token ? shown : null;
  }

  private isChosen(c: { start: number; end: number }): boolean {
    const s = this.panel.selected;
    return s !== null && s.start === c.start && s.end === c.end;
  }

  /** Draws each open comment, and the one chosen, over the pages that show it. */
  private highlight(): void {
    if (this.closed) return;
    const marks = new Map<number, Mark[]>();
    const shown = this.current();
    if (shown) {
      for (const c of shown.comments) {
        const chosen = this.isChosen(c);
        if (c.resolved && !chosen) continue;
        for (const a of c.areas) {
          const rect = { x: a.x, y: a.y, width: a.width, height: a.height };
          const list = marks.get(a.page) ?? [];
          list.push({ kind: "comment", rect, chosen, glyphs: a.glyphs });
          marks.set(a.page, list);
        }
      }
    }
    for (const page of this.drawn) if (!marks.has(page)) this.layer.setOverlay(page, null);
    this.drawn.clear();
    for (const [page, list] of marks) {
      // The chosen comment's marks last, so that they are drawn on top.
      list.sort((a, b) => Number(a.kind === "comment" && a.chosen) - Number(b.kind === "comment" && b.chosen));
      this.layer.setOverlay(page, { marks: list });
      this.drawn.add(page);
    }
  }

  /** The caret in a comment's text chooses it; the caret in another source shows that source's comments. */
  private follow(): void {
    const focus = this.session.focus;
    if (!focus) return;
    const range = this.session.range();
    const path = range?.path ?? focus.path;
    // Remarks are written in content files and stylesheets only.
    if (!/\.(fol|fsty)$/u.test(path)) return;
    if (path !== this.panel.path || this.unread) {
      void this.show(path);
      return;
    }
    const at = this.panel.at(range?.start ?? focus.offset)[0];
    if (at && !this.isChosen(at)) this.panel.select(at.id);
  }

  /** Chooses a comment from the list and reveals the page that shows it. */
  private choose(c: DocComment): void {
    this.panel.select(c.id);
    const shown = this.current()?.comments.find((s) => s.start === c.start && s.end === c.end);
    const page = shown?.areas[0]?.page;
    if (page !== undefined) this.reveal(page);
  }

  /** Draws the panel: who writes, a new comment on the selection, and the comments. */
  private render(): void {
    // Once a control pressed in it has had its click (#1880).
    this.press.run(() => this.draw());
  }

  private draw(): void {
    if (this.closed) return;
    if (this.off !== null) {
      this.root.replaceChildren(this.make("p", "none", `Comments are not available: ${this.off}`));
      return;
    }
    // The control with the focus, found again once drawn anew.
    const active = this.root.ownerDocument.activeElement;
    const focused = active instanceof HTMLElement && this.root.contains(active) ? active.dataset["key"] ?? null : null;
    const caret = active instanceof HTMLInputElement || active instanceof HTMLTextAreaElement
      ? [active.selectionStart, active.selectionEnd] as const : null;
    // Who writes.
    const author = this.make("input", "", "") as HTMLInputElement;
    author.dataset["key"] = "author";
    author.type = "text";
    author.value = this.panel.author;
    author.placeholder = "Your name";
    author.addEventListener("input", () => {
      this.panel.author = author.value.trim();
      try {
        localStorage.setItem(AUTHOR_KEY, this.panel.author);
      } catch {
        // Kept for this session only.
      }
    });
    const name = this.make("label", "author", "Name ");
    name.append(author);

    // A new comment on the text selected.
    const note = this.textarea("New comment", this.draft, (text) => { this.draft = text; });
    note.placeholder = "Comment on the selected text";
    note.dataset["key"] = "new";
    const form = this.make("div", "new", "");
    form.append(note, this.button("Comment", "new", async () => {
      const text = this.draft;
      if (text.trim() === "") return;
      // Refused before the draft is cleared, so that nothing written is lost.
      this.commentable();
      this.draft = "";
      try {
        await this.add(text);
      } catch (e) {
        this.draft ||= text;
        this.render();
        throw e;
      }
    }));

    // The comments, open first.
    const list = this.make("ol", "list", "");
    for (const { comment, who } of this.named()) list.append(this.item(comment, who));
    const empty = this.panel.ordered.length === 0
      ? [this.make("p", "none", this.panel.path === null ? "No source is open." : "No comments.")] : [];
    this.root.replaceChildren(name, form, ...(empty.length > 0 ? empty : [list]));
    if (focused !== null) {
      const again = this.root.querySelector<HTMLElement>(`[data-key="${CSS.escape(focused)}"]`);
      again?.focus();
      if (caret && (again instanceof HTMLInputElement || again instanceof HTMLTextAreaElement)) {
        again.setSelectionRange(caret[0], caret[1]);
      }
    }
  }

  /**
   * The comments, open first, each known by its author, time, text and
   * quote, which edits elsewhere leave alone, and by how many such come
   * before it.
   */
  private named(): { comment: DocComment; who: string }[] {
    const seen = new Map<string, number>();
    return this.panel.ordered.map((comment) => {
      const said = JSON.stringify([comment.author, comment.created, comment.text, comment.quote]);
      const n = seen.get(said) ?? 0;
      seen.set(said, n + 1);
      return { comment, who: `${said}#${n}` };
    });
  }

  /** A comment in the list, with its replies and what can be done with it. */
  private item(c: DocComment, who: string): HTMLElement {
    const chosen = this.isChosen(c);
    const li = this.make("li", `comment${c.resolved ? " resolved" : ""}${chosen ? " chosen" : ""}`, "");
    const key = `comment:${who}`;
    li.dataset["key"] = key;
    li.tabIndex = 0;
    li.setAttribute("aria-current", String(chosen));
    // Its ids are bytes, which edits move: the comment as it is listed when
    // the control is clicked, which may have been drawn before one (#1880).
    const now = () => {
      const found = this.named().find((n) => n.who === who);
      if (!found) throw new Error("The comment is no longer in the source");
      return found.comment;
    };
    li.addEventListener("click", () => this.choose(this.named().find((n) => n.who === who)?.comment ?? c));
    li.addEventListener("keydown", (e) => {
      if (e.target === li && (e.key === "Enter" || e.key === " ")) {
        e.preventDefault();
        this.choose(c);
      }
    });
    li.append(this.header(c.author, c.created));
    if (c.quote) li.append(this.make("blockquote", "", c.quote.length > 80 ? `${c.quote.slice(0, 79)}…` : c.quote));
    li.append(this.make("p", "text", c.text));
    for (const r of c.replies) {
      const reply = this.make("div", "reply", "");
      reply.append(this.header(r.author, r.created), this.make("p", "", r.text));
      li.append(reply);
    }
    const replying = this.replying?.who === who ? this.replying : null;
    const actions = this.make("div", "actions", "");
    if (replying) {
      const text = this.textarea("Reply", replying.text, (t) => { replying.text = t; });
      text.dataset["key"] = `${key}:reply`;
      text.addEventListener("click", (e) => e.stopPropagation());
      li.append(text);
      actions.append(this.button("Send", `${key}:send`, async () => {
        // Found before the reply is cleared, so that nothing written is lost.
        const to = now().id;
        this.replying = null;
        if (replying.text.trim() !== "") await this.panel.reply(to, replying.text);
        else this.render();
      }), this.button("Cancel", `${key}:cancel`, () => {
        this.replying = null;
        this.render();
      }));
    } else {
      actions.append(this.button("Reply", `${key}:reply-button`, () => {
        this.replying = { who, text: "" };
        this.render();
      }));
    }
    actions.append(
      this.button(c.resolved ? "Reopen" : "Resolve", `${key}:resolve`, () => this.panel.resolve(now().id, !c.resolved)),
      this.button("Remove", `${key}:remove`, () => this.panel.remove(now().id)),
    );
    li.append(actions);
    return li;
  }

  /** Who wrote a comment or reply, and on what day. */
  private header(author: string, created: string | null): HTMLElement {
    return this.make("p", "who", created ? `${author || "Anonymous"} · ${created.slice(0, 10)}` : author || "Anonymous");
  }

  private make(tag: string, className: string, text: string): HTMLElement {
    const el = this.root.ownerDocument.createElement(tag);
    if (className) el.className = className;
    if (text) el.textContent = text;
    return el;
  }

  private textarea(label: string, value: string, input: (text: string) => void): HTMLTextAreaElement {
    const text = this.make("textarea", "", "") as HTMLTextAreaElement;
    text.rows = 2;
    text.value = value;
    text.setAttribute("aria-label", label);
    text.addEventListener("input", () => input(text.value));
    return text;
  }

  private button(text: string, key: string, act: () => Promise<void> | void): HTMLButtonElement {
    const b = this.make("button", "", text) as HTMLButtonElement;
    b.type = "button";
    b.dataset["key"] = key;
    b.addEventListener("click", (e) => {
      e.stopPropagation();
      void Promise.resolve().then(act).catch(this.onError);
    });
    return b;
  }
}
