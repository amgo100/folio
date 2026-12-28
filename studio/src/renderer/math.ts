// Formulas edited on the pages (SPEC §12.4, "Editing objects": Math; #155):
// a double click on a formula opens it in @folio/math-editor. While it is
// open, keys go to the maths editor (arrows and Tab move through its slots,
// `/`, `^`, `_` and `(` make structures, letters and digits are typed), a
// click inside the formula places its caret, and Escape or a click outside
// closes it. Ctrl+S goes on to the window; undo and redo are made in turn
// with the keys. Closed by Escape, the page's caret stands after the
// formula, and what is typed goes on there: keys pressed while edits of the
// formula are still being written wait for them (#2042). Its caret is an
// overlay layer beside the drawing editor's and spelling's
// marks. Every edit is made by the core as a transaction of this window and
// taken into the session as an edit made elsewhere, so its text, pages,
// undo and saving follow it. Format > Formula (Alt+=) puts a new formula at
// the page's caret and opens it; F2 edits the formula open as source, as a
// LaTeX formula always is, and a screen reader hears the formula and its
// caret (`math-access.ts`).

import { type EditorSession, byteLength, difference, mapThrough, pasted, sliceBytes } from "@folio/editor";
import type { FolioEditorElement } from "@folio/editor/element";
import {
  type CaretMapData, type EditEvent as MathEvent, type MathCaret, type MathCore, type MathEdit, MathEditor,
  type MathFormula, type MathOp, describeCaret, mathCaretAt, mathHit, stopAt,
} from "@folio/math-editor";
import type { Build, SourceAt } from "@folio/panels";
import type { DisplayList, Overlay } from "@folio/viewer";

import type { EditEvent } from "../shared/messages.ts";
import { keepClipboard, type OverlayLayers } from "./drawing.ts";
import { MathAnnouncer, MathSourceBar } from "./math-access.ts";
import { capture, type PagePlace, pagesOf, placeAt } from "./on-pages.ts";

/** What the maths editor calls of the core process (`windowApi` in `window-api.ts`). */
export interface MathsCore {
  readonly build: Build;
  sourceAt(build: Build, page: number, x: number, y: number): Promise<SourceAt | null>;
  mathFormula(path: string, at: number): Promise<MathFormula | null>;
  /** The text of the core's buffer, which the formula's offsets are bytes of. */
  mathText(path: string): Promise<string>;
  mathEdit(path: string, label: string, op: MathOp, group: number | null): Promise<{ event: EditEvent; caret: MathCaret | null }>;
  transact(path: string, label: string, ops: unknown[], group: number | null): Promise<EditEvent>;
  /** What a screen reader says of the formula around byte `at`, as a build shows it (API 0.2.26); null where none. */
  formulaSpeech(build: Build, path: string, at: number): Promise<string | null>;
}

/** A press on a page. */
interface Press {
  at: PagePlace;
  /** The pointer's place in the window. */
  x: number;
  y: number;
  /** Finds the glyph under it where it stands when asked for. */
  glyph: ReturnType<EditorSession["glyphAt"]>;
  /** The page as it was drawn. */
  list: DisplayList | null;
}

/** What a closed formula's editor meets when it would write. */
class Closed extends Error {}

/** The undo step of a formula put on the page (`MathEditor.insertFormula`). */
const INSERTED = "Insert formula";

/** The maths editor of a window's pages. */
export class MathEditing {
  private math: MathEditor | null = null;
  private path: string | null = null;
  private unsubscribe: (() => void) | null = null;
  private shown: number | null = null;
  /** Keys are given to the editor one after another. */
  private queue: Promise<unknown> = Promise.resolve();
  private waiting = 0;
  /** How many of the tasks waiting write or read the formula: closing it waits for them, not for its speech. */
  private writing = 0;
  /** The formula is being closed: keys wait in the queue and go to the page after it. */
  private leaving = false;
  /** The page's caret has a place of its own since the formula began to close: an input method wrote there, or a press put it there. */
  private placed = false;
  /** How many keys, pasted texts and presses wait to go to the page. */
  private held = 0;
  /** The formula a press outside closed: keys pressed since, waiting for it, are the page's. */
  private left: MathEditor | null = null;
  /** The formula that Format > Formula put on the page, as long as it is open. */
  private inserted: MathEditor | null = null;
  /** The last two presses, of which a double click's first is what was aimed at: the page may be laid out anew between them. */
  private presses: Press[] = [];
  /** Keys given back to the page, which this editor lets through. */
  private readonly passed = new WeakSet<KeyboardEvent>();
  /** The changes an undo or redo in the formula makes, while it is made. */
  private stepping: EditEvent["changes"] | null = null;
  /** Counts edits made elsewhere: a key that waited across one is dropped, its offsets out of date. */
  private foreign = 0;
  /** The events of the maths editor's own edits, which it follows itself. */
  private readonly made = new WeakSet<object>();
  private readonly stops: (() => void)[] = [];
  private readonly session: EditorSession;
  private readonly core: MathsCore;
  private readonly editor: FolioEditorElement;
  private readonly overlays: OverlayLayers;
  private readonly status: (text: string) => void;
  private readonly onError: (e: unknown) => void;
  private readonly announcer = new MathAnnouncer();
  private readonly sourceBar: MathSourceBar;
  /** The caret last said, as `slot:at`, and the formula's speech last said. */
  private saidCaret = "";
  private saidFormula: string | null = null;

  constructor(
    session: EditorSession, core: MathsCore, editor: FolioEditorElement, overlays: OverlayLayers,
    status: (text: string) => void, onError: (e: unknown) => void,
  ) {
    this.session = session;
    this.core = core;
    this.editor = editor;
    this.overlays = overlays;
    this.status = status;
    this.onError = (e) => {
      if (!(e instanceof Closed)) onError(e);
    };
    this.sourceBar = new MathSourceBar(document.body, this.onError);
    capture(editor, this.stops, "dblclick", (e) => void this.openAt(e).catch(this.onError));
    capture(editor, this.stops, "pointerdown", (e) => this.down(e));
    capture(editor, this.stops, "keydown", (e) => this.key(e));
    this.stops.push(keepClipboard(editor, (e) => {
      if (!this.leaving) return this.open;
      // What is pasted waits as keys do, and then goes to the page.
      if (e.type !== "paste") return false;
      const { text, markup } = pasted(e);
      if (text !== "") this.hold(async () => { void this.session.paste(text, markup); });
      return true;
    }));
    this.stops.push(session.subscribe((change) => {
      const math = this.math;
      if (!math) return;
      if (change.kind === "text" && change.event && change.event.path === this.path && !this.made.has(change.event)) {
        // An edit made elsewhere (the source pane, typing in another
        // window, undo): the formula is read again where it now stands.
        const event = change.event;
        if (this.stepping) {
          this.stepping.push(...event.changes);
          return;
        }
        if (this.leaving && this.session.focus?.path === event.path) this.placed = true;
        // What the page writes after the formula being closed moves none of
        // the offsets of the keys still waiting.
        const end = math.state.formula?.range.end;
        const after = this.leaving && end !== undefined
          && event.changes.every((edit) => edit.every((r) => r.start >= end));
        if (!after) this.foreign += 1;
        void this.run(() => this.follow(math, event.changes));
      } else if (change.kind === "layout") {
        this.draw();
        // The formula's speech, from the pages laid out after an edit.
        void this.run(() => this.speak(math, false), false);
      } else if (change.kind === "carets") {
        // The formula's page came into view: its caret has a place now.
        this.draw();
      }
    }));
  }

  /** Whether a formula is open. */
  get open(): boolean {
    return this.math?.state.formula != null;
  }

  /** The open formula's text, for tests: its bytes in the buffer. */
  get formulaText(): string | null {
    const f = this.math?.state.formula;
    return f && this.math ? new TextDecoder().decode(new TextEncoder().encode(this.math.text).subarray(f.range.start, f.range.end)) : null;
  }

  /** Stops following the pages. */
  dispose(): void {
    for (const stop of this.stops.splice(0)) stop();
    this.close();
    this.announcer.dispose();
    this.sourceBar.dispose();
  }

  /** Closes the formula open, if any, at once: keys still waiting write nothing. */
  close(): void {
    this.unsubscribe?.();
    this.unsubscribe = null;
    this.math = null;
    this.path = null;
    this.inserted = null;
    if (this.shown !== null) this.overlays.set("math", this.shown, null);
    this.shown = null;
    this.saidCaret = "";
    this.saidFormula = null;
    if (this.sourceBar.shown) {
      this.sourceBar.hide();
      this.editor.focus();
    }
  }

  /**
   * What takes the formula off the page once it is closed, where nothing
   * stands in it: an empty `$$` would stay in the source unseen. Null where
   * something does, or a label follows, which would go to what stands
   * before it. Its calls go to the session at once, before a key or a press
   * that follows; with `placed` the page's caret keeps its place, else it
   * goes where the formula was.
   */
  private emptied(math: MathEditor): ((placed: boolean) => Promise<unknown>) | null {
    const { path } = this;
    const formula = math.state.formula;
    const fresh = this.inserted === math;
    if (!path || !formula || formula.tex || math.source?.trim() !== "") return null;
    const seen = math.text;
    const { start, end } = formula.range;
    if (/^\s*<[\p{L}_]/u.test(sliceBytes(seen, end, end + 80))) return null;
    // The page may have been written to since the formula was read.
    const place = () => {
      const text = this.session.text(path);
      if (text === null) return null;
      if (text === seen) return { start, end };
      const change = difference(seen, text);
      const by = byteLength(change.text) - (change.end - change.start);
      if (change.start >= end) return { start, end };
      return change.end <= start ? { start: start + by, end: end + by } : null;
    };
    return async (placed) => {
      const calls: Promise<unknown>[] = [];
      const now = place();
      if (!placed && now) calls.push(this.session.select(path, now.end, now.end));
      if (!placed && fresh && this.session.text(path) === seen && this.session.state(path)?.undoLabel === INSERTED) {
        // Nothing was written in it, or all of that undone: it goes as if it
        // had never been put there.
        calls.push(this.session.undo());
      } else {
        calls.push(this.session.editFrom("Delete", async () => {
          const range = place();
          return range && { path, ops: [{ op: "replaceText", range, text: "" }] };
        }));
      }
      await Promise.all(calls);
    };
  }

  /** Closes the formula open for another one, and takes it off the page where it is empty: how `offset` of `path` moves with that. */
  private async giveWay(path: string, offset: number): Promise<number> {
    const math = this.math;
    const clear = math && this.emptied(math);
    if (!clear) return offset;
    const before = this.path === path ? this.session.text(path) : null;
    this.close();
    await clear(false);
    const after = before === null ? null : this.session.text(path);
    if (before === null || after === null) return offset;
    return mapThrough(offset, [[difference(before, after)]], "before");
  }

  /**
   * Closes the formula from a task of the queue, as a press outside it or
   * an edit elsewhere took it away: the keys waiting, and those pressed
   * until they are through, are the page's, in order.
   */
  private leftNow(math: MathEditor): void {
    this.close();
    this.left = math;
    this.leaving = true;
    this.status("");
  }

  /** Waits for a formula being closed or written, and for the page's text typed after it: whether there was one. */
  private async through(): Promise<boolean> {
    if (!this.leaving && this.writing === 0 && !this.sourceBar.busy) return false;
    await this.drained();
    await this.session.drained();
    return true;
  }

  /**
   * Puts a new inline formula at the page's caret and opens it (Format >
   * Formula). Whether there was a caret to put it at.
   */
  async insertAtCaret(): Promise<boolean> {
    // After what is typed in the formula being closed, and after it.
    await this.through();
    if (this.path) await this.giveWay(this.path, 0);
    await this.session.drained();
    const focus = this.session.focus;
    if (!focus) return false;
    const anchor = this.session.anchor;
    if (anchor && (anchor.path !== focus.path || anchor.offset !== focus.offset)) {
      this.status("Formula: put the caret where the formula goes, without a selection.");
      return false;
    }
    this.close();
    // The insert writes before the formula is open.
    let inserting = true;
    let math: MathEditor | null = null;
    math = new MathEditor(this.mathCore((): boolean => inserting || this.math === math), focus.path);
    try {
      await math.insertFormula(focus.offset, false);
    } finally {
      inserting = false;
    }
    if (!math.state.formula) return false;
    this.adopt(math, focus.path);
    this.inserted = math;
    this.editor.focus();
    this.opened(math);
    return true;
  }

  /** Makes `math` the formula open, drawing its caret and saying it as it moves. */
  private adopt(math: MathEditor, path: string): void {
    this.close();
    this.math = math;
    this.path = path;
    this.unsubscribe = math.subscribe((state) => {
      if (this.math !== math) return;
      this.draw();
      const caret = state.caret;
      const key = caret ? `${caret.slot.start}-${caret.slot.end}:${caret.at}` : "";
      if (state.mode === "structure" && state.formula && caret && key !== this.saidCaret) {
        this.saidCaret = key;
        this.announcer.say(describeCaret(state.formula, caret, math.text));
      }
    });
  }

  /** Says what was opened, and opens a LaTeX formula's source. */
  private opened(math: MathEditor): void {
    const f = math.state.formula!;
    this.status(f.tex
      ? "Formula (LaTeX): edit its source below; Escape closes."
      : "Formula: type to edit; arrows and Tab move; / ^ _ ( make structures; F2 edits source; Escape closes.");
    if (f.tex) this.showSource(math);
    void this.run(() => this.speak(math, true), false);
  }

  /** Says the formula open in words, where the build shows it: always on opening, else where it changed. */
  private async speak(math: MathEditor, opening: boolean): Promise<void> {
    const f = math.state.formula;
    const path = this.path;
    if (this.math !== math || !f || !path) return;
    const speech = await this.core.formulaSpeech(this.core.build, path, f.range.start + 1).catch(() => null);
    if (this.math !== math || speech === null || (!opening && speech === this.saidFormula)) return;
    this.saidFormula = speech;
    const caret = math.state.caret;
    const where = opening && caret && math.state.mode === "structure" ? `. ${describeCaret(f, caret, math.text)}` : "";
    this.announcer.say(`Formula: ${speech}${where}`);
  }

  /** Shows the formula's source in the source bar, which takes the keyboard unless `focus` is false. */
  private showSource(math: MathEditor, focus = true): void {
    const tex = math.state.formula?.tex ?? false;
    this.sourceBar.show({
      edit: async (source) => this.math === math && (await math.editSource(source)),
      structure: async () => {
        if (this.math !== math || tex) return false;
        if ((await math.toggleSource()) !== "structure") {
          this.status("Formula: the source does not read as a formula yet.");
          return false;
        }
        this.sourceBar.hide();
        this.editor.focus();
        this.status("Formula: type to edit; arrows and Tab move; F2 edits source; Escape closes.");
        return true;
      },
      close: () => this.leave(math),
    }, math.source ?? "", tex, focus);
  }

  /** Switches the formula open to its source (F2). */
  private async editAsSource(math: MathEditor): Promise<void> {
    if (this.math !== math) return;
    if (math.state.mode !== "source" && (await math.toggleSource()) !== "source") return;
    if (this.math === math) this.showSource(math);
  }

  private run(task: () => Promise<unknown>, writes = true): Promise<unknown> {
    this.waiting += 1;
    if (writes) this.writing += 1;
    this.queue = this.queue.then(task).catch(this.onError).finally(() => {
      this.waiting -= 1;
      if (writes) this.writing -= 1;
      if (this.writing === 0) this.leaving = false;
    });
    return this.queue;
  }

  /**
   * Closes the formula as the person leaves it, once what was typed in it
   * is written, the page's caret after the formula, or left where it is
   * (`after` false). Keys pressed meanwhile wait, and go to the page after it.
   */
  private leave(math: MathEditor, after = true): void {
    if (this.leaving) return;
    const select = async () => {
      const path = this.path;
      const end = math.state.formula?.range.end;
      if (after && path && end !== undefined) await this.session.select(path, end, end);
    };
    const done = async (early: boolean) => {
      if (this.math !== math) return;
      // The caret put there early stays after what an input method wrote.
      const composing = this.session.composition !== null;
      const stays = early && (composing || this.placed);
      const clear = composing ? null : this.emptied(math);
      const selected = stays || clear ? null : select();
      this.close();
      this.status("");
      await (clear ? clear(stays || !after) : selected);
    };
    if (this.writing === 0 && !this.sourceBar.busy) {
      void done(false).catch(this.onError);
      return;
    }
    this.leaving = true;
    this.placed = false;
    // At once too, for an input method, whose text waits for nothing.
    const early = select().catch(this.onError);
    // From the source field, the keyboard is the page's from here on.
    if (this.sourceBar.shown) this.editor.focus();
    void this.run(async () => {
      await this.sourceBar.drained();
      await early;
      await done(true);
    });
  }

  /** Does `task`, which is the page's, once the formula is closed. */
  private hold(task: () => Promise<unknown>): void {
    this.held += 1;
    void this.run(async () => {
      this.held -= 1;
      await task();
    });
  }

  /** Gives the page a key pressed while the formula was being closed: text typed, or the key's command. */
  private pass(e: KeyboardEvent, altGraph: boolean): void {
    if (types(e, altGraph)) {
      void this.session.typeOverSelection(e.key);
      return;
    }
    const again = new KeyboardEvent("keydown", {
      key: e.key, code: e.code, ctrlKey: e.ctrlKey, shiftKey: e.shiftKey, altKey: e.altKey, metaKey: e.metaKey,
      bubbles: true, composed: true, cancelable: true,
    });
    this.passed.add(again);
    this.editor.dispatchEvent(again);
  }

  /**
   * Undoes or redoes the last step of the formula's file, in turn with the
   * keys typed in the formula, which is read again where it now stands; it
   * closes where the step takes it away, the page's caret where it was.
   */
  history(which: "undo" | "redo"): Promise<unknown> {
    return this.run(async () => {
      const math = this.math;
      const path = this.path;
      const formula = math?.state.formula;
      if (!math || !path || !formula) {
        await this.session[which]();
        return;
      }
      if (this.session.focus?.path !== path) await this.session.select(path, formula.range.end, formula.range.end);
      const changes: EditEvent["changes"] = [];
      this.stepping = changes;
      try {
        await this.session[which]();
      } finally {
        this.stepping = null;
      }
      if (changes.length > 0) await this.follow(math, changes);
    });
  }

  /** Whether edits of the open formula still wait to be written. */
  get busy(): boolean {
    return this.waiting > 0 || this.sourceBar.busy;
  }

  /** Resolves once every edit made so far is written. */
  async drained(): Promise<void> {
    while (this.busy) {
      await this.sourceBar.drained();
      await this.queue;
    }
  }

  /** Reads the formula again after an edit made elsewhere, from where its caret stood. */
  private async follow(math: MathEditor, changes: EditEvent["changes"]): Promise<void> {
    if (this.math !== math) return;
    // A LaTeX formula has no caret of its own: it is found by its start.
    const formula = math.state.formula;
    const from = math.state.caret?.at ?? (formula ? formula.range.start + 1 : null);
    const at = from === null ? null : mapThrough(from, changes, "insertion", "start");
    // A formula open as source stays so, its field showing the new source.
    const source = this.sourceBar.shown;
    if (at === null || !(await math.open(at)) || this.math !== math) {
      if (this.math !== math) return;
      this.leftNow(math);
      return;
    }
    // What is being typed in the field is still to be written: it stays.
    if (!source || this.sourceBar.busy) return;
    if (math.state.mode !== "source" && (await math.toggleSource()) !== "source") return;
    if (this.math === math) this.showSource(math, false);
  }

  /**
   * Opens the formula that starts at `offset` of `path` (the floating
   * toolbar's Edit, #1569); whether there was one.
   */
  async openElement(path: string, offset: number): Promise<boolean> {
    await this.through();
    offset = await this.giveWay(path, offset);
    let math: MathEditor | null = null;
    math = new MathEditor(this.mathCore((): boolean => this.math === math), path);
    // Between its dollars, where the core finds it, not before the first.
    if (!(await math.open(offset + 1))) return false;
    this.adopt(math, path);
    this.draw();
    this.opened(math);
    return true;
  }

  /** The press of a pointer event, or null beside the pages. */
  private press(e: MouseEvent): Press | null {
    const at = placeAt(this.editor, e);
    return at && {
      at, x: e.clientX, y: e.clientY, glyph: this.session.glyphAt(at.page, at.x, at.y), list: pagesOf(this.editor)[at.page]!.list,
    };
  }

  /** Opens the formula double-clicked, where there is one, its caret at the click. */
  private async openAt(e: MouseEvent): Promise<void> {
    const first = this.presses.length === 2 ? this.presses[0]! : null;
    const press = first && Math.hypot(e.clientX - first.x, e.clientY - first.y) < 8 ? first : this.press(e);
    this.presses = [];
    if (!press) return;
    const { at } = press;
    // What was typed in the formula open before is written first. The lines
    // may have moved since: what was pressed is found where it stands then.
    const waited = await this.through();
    const place = await press.glyph();
    let path = place?.path ?? "";
    let math = place && await this.reading(path, place.offset);
    // Whether the page is still as it was pressed: its points are only then
    // on what they were.
    const still = () => this.session.laidOut && this.session.view().lists[at.page] === press.list;
    const focus = !math && (waited || (!place && !still())) ? this.session.focus : null;
    if (focus) {
      // In a gap of the formula: the click's caret has moved with the text.
      path = focus.path;
      for (const offset of [focus.offset, focus.offset + 1, focus.offset - 1]) {
        if (offset >= 0) math ??= await this.reading(path, offset);
      }
    }
    if (!math || (focus && !this.inside(math.state.formula!, path, at))) {
      // A display formula has no caret beside it, and goes before an inline
      // one the caret only happens to stand beside. On a page laid out anew
      // an inline formula at the point may be the pressed one's neighbour.
      const found = await this.core.sourceAt(this.core.build, at.page, at.x, at.y);
      const there = found && await this.reading(found.node.path, found.node.range.start);
      if (found && there && (there.state.formula!.display || (!math && still()))) {
        path = found.node.path;
        math = there;
      }
    }
    if (!math) return;
    // Its page may just have come into view, its caret map on its way.
    const { start, end } = math.state.formula!.range;
    await this.session.showRange(path, start, end);
    this.adopt(math, path);
    const f = math.state.formula!;
    const offset = still() ? mathHit(this.map(), path, f.range, at.page, at.x, at.y) : null;
    const caret = offset !== null ? stopAt(f, offset) : null;
    if (caret) await math.moveTo(caret);
    this.draw();
    this.opened(math);
  }

  /** A maths editor on the formula at an offset, or null where there is none. */
  private async reading(path: string, offset: number): Promise<MathEditor | null> {
    let math: MathEditor | null = null;
    math = new MathEditor(this.mathCore((): boolean => this.math === math), path);
    return await math.open(offset) ? math : null;
  }

  /** The caret map of the pages shown. */
  private map(): CaretMapData {
    return this.session.caretMap as unknown as CaretMapData;
  }

  /** The maths editor's core: this window's calls, each edit taken into the session. */
  private mathCore(open: () => boolean): MathCore {
    const core = this.core;
    const session = this.session;
    const check = () => {
      if (!open()) throw new Closed();
    };
    const take = async (event: EditEvent) => {
      this.made.add(event);
      await session.receive(event);
    };
    return {
      // The core's text, of which the formula's offsets are bytes, which
      // may be ahead of the session's until it hears of other windows' edits.
      text: (path) => core.mathText(path),
      formula: (path, at) => core.mathFormula(path, at),
      edit: async (path, label, op, group): Promise<MathEdit> => {
        check();
        const made = await core.mathEdit(path, label, op, group ?? null);
        await take(made.event);
        return { event: made.event as MathEvent, caret: made.caret };
      },
      editSource: async (path, label, range, text, group) => {
        check();
        const event = await core.transact(path, label, [{ op: "editSource", range, text }], group ?? null);
        await take(event);
        return event as MathEvent;
      },
    };
  }

  /** Draws the caret of the formula open. */
  private draw(): void {
    const state = this.math?.state;
    const path = this.path;
    const drawn = state?.formula && state.caret && path
      ? mathCaretAt(this.map(), path, state.formula.range, state.caret.at)
      : null;
    if (this.shown !== null && this.shown !== drawn?.page) this.overlays.set("math", this.shown, null);
    this.shown = drawn?.page ?? null;
    if (drawn) {
      const overlay = { marks: [{ kind: "caret", x: drawn.x, y: drawn.y, height: drawn.height }] } as unknown as Overlay;
      this.overlays.set("math", drawn.page, overlay);
    }
  }

  /** A press inside the formula places its caret; one outside closes it. */
  private down(e: PointerEvent): void {
    if (e.button > 0) return;
    const press = this.press(e);
    this.presses = press ? [...this.presses, press].slice(-2) : [];
    const at = press?.at ?? null;
    const take = () => {
      e.stopImmediatePropagation();
      e.preventDefault();
    };
    if (this.leaving) {
      if (!at) return;
      if (this.held === 0) {
        // Nothing waits for the caret where it was: the press is the page's
        // at once, with a drag that selects from it.
        this.placed = true;
        return;
      }
      // After the keys pressed before it, which wait for the formula to close.
      take();
      this.hold(this.session.pressed(at.page, at.x, at.y, e.shiftKey));
      return;
    }
    const math = this.math;
    const path = this.path;
    const f = math?.state.formula;
    if (!math || !f || !path) return;
    if (!at) {
      // Beside the pages: closed, what was typed in it written first.
      this.leave(math);
      return;
    }
    const known = this.session.caretMap.has(at.page);
    const writing = this.writing > 0 || this.sourceBar.busy;
    if (writing || !known) {
      if (known && !this.inside(f, path, at)) {
        // The page takes the press now, and a drag from it; the caret moves
        // with the edits still coming.
        this.leave(math, false);
        return;
      }
      take();
      const click = this.session.pressed(at.page, at.x, at.y, e.shiftKey);
      // What the press is on is known once the formula's edits are written
      // and its page's caret map is here, as the page may just have come
      // into view. A key pressed after a press outside is the page's.
      void this.run(async () => {
        await this.sourceBar.drained();
        const before = this.math === math ? math.state.formula : null;
        if (before) await this.session.showRange(path, before.range.start, before.range.end);
        const now = this.math === math ? math.state.formula : null;
        if (!now) {
          // Closed before the press had its turn: the press is the page's.
          if (!this.math) await click();
          return;
        }
        const offset = this.inside(now, path, at) ? mathHit(this.map(), path, now.range, at.page, at.x, at.y) : null;
        if (offset !== null) {
          const caret = stopAt(now, offset);
          if (caret) await math.moveTo(caret);
          return;
        }
        const clear = this.emptied(math);
        this.leftNow(math);
        void clear?.(false).catch(this.onError);
        await click();
      });
      return;
    }
    const offset = this.inside(f, path, at) ? mathHit(this.map(), path, f.range, at.page, at.x, at.y) : null;
    if (offset === null) {
      const clear = this.emptied(math);
      this.close();
      this.status("");
      void clear?.(false).catch(this.onError);
      return;
    }
    take();
    const caret = stopAt(f, offset);
    if (caret) void this.run(() => math.moveTo(caret));
  }

  /** Whether a point stands on a line of the formula, within its glyphs' extent. */
  private inside(f: MathFormula, path: string, at: PagePlace): boolean {
    const map = this.map();
    const file = map.paths.indexOf(path);
    return map.segments.some((s) => {
      if (s.file !== file || s.start < f.range.start || s.end > f.range.end) return false;
      const line = map.lines[s.line]!;
      return line.page === at.page && at.y >= line.top - 2 && at.y <= line.bottom + 2
        && at.x >= s.left - 4 && at.x <= s.right + 4;
    });
  }

  private key(e: KeyboardEvent): void {
    if (this.passed.has(e)) return;
    // AltGr (Ctrl and Alt on Windows) types a character, as for ł.
    const altGraph = Boolean(e.getModifierState?.("AltGraph")) || (e.ctrlKey && e.altKey);
    if (this.leaving) {
      // An input method's keys and the window's shortcuts wait for nothing;
      // what they paste waits (`paste`).
      if (e.isComposing || e.key === "Process" || e.key === "Dead") return;
      // Tab is the page's in a list item or a table cell; else it leaves it.
      const tab = e.key === "Tab" && !e.ctrlKey && !e.metaKey && !e.altKey
        && (this.session.inListItem() || this.session.inCell());
      if (!tab && !waits(e, altGraph)) return;
      e.stopImmediatePropagation();
      e.preventDefault();
      this.hold(async () => this.pass(e, altGraph));
      return;
    }
    const math = this.math;
    if (!math?.state.formula) return;
    if (e.key === "Escape") {
      e.stopImmediatePropagation();
      e.preventDefault();
      this.leave(math);
      return;
    }
    if (e.isComposing) return;
    // Saving goes on to the window, and undo and redo take their turn with
    // the keys; no other key reaches the page editor, which would write at
    // its own caret.
    if ((e.ctrlKey || e.metaKey) && !altGraph) {
      const key = e.altKey ? "" : e.key.toLowerCase();
      if (key === "s") return;
      e.stopImmediatePropagation();
      e.preventDefault();
      if (key === "z" || key === "y") void this.history(key === "y" || e.shiftKey ? "redo" : "undo");
      return;
    }
    e.stopImmediatePropagation();
    e.preventDefault();
    if (e.key === "F2") {
      void this.run(() => this.editAsSource(math));
      return;
    }
    const structure = math.state.mode === "structure";
    const key = e.key;
    const mods = { shift: e.shiftKey, alt: e.altKey && !altGraph };
    const foreign = this.foreign;
    void this.run(async () => {
      if (this.left === math) this.pass(e, altGraph);
      else if (structure && foreign === this.foreign) await math.key(key, mods);
    });
  }
}

/** Whether a key types its character: with AltGr too, and with macOS's Option. */
function types(e: KeyboardEvent, altGraph: boolean): boolean {
  if ([...e.key].length !== 1) return false;
  return altGraph || !(e.ctrlKey || e.metaKey || (e.altKey && !navigator.platform.startsWith("Mac")));
}

/**
 * Whether a key pressed while a formula is closing is the page's, given to
 * it afterwards: text, moves, deletions and the page's own shortcuts. The
 * window's (saving, the clipboard, the menus') are the browser's to act on.
 */
function waits(e: KeyboardEvent, altGraph: boolean): boolean {
  if (types(e, altGraph)) return true;
  if ([...e.key].length > 1) return !e.altKey && /^(?:Arrow|Home$|End$|Backspace$|Delete$|Enter$|Escape$)/u.test(e.key);
  return !e.altKey && (["z", "y", "a", "b", "i"].includes(e.key.toLowerCase()) || (e.shiftKey && /^Digit[0-8]$/u.test(e.code)));
}
