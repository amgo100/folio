// Formulas edited on the pages (SPEC §12.4, "Editing objects": Math; #155):
// a double click on a formula opens it in @folio/math-editor. While it is
// open, keys go to the maths editor (arrows and Tab move through its slots,
// `/`, `^`, `_` and `(` make structures, letters and digits are typed), a
// click inside the formula places its caret, and Escape or a click outside
// closes it. Keys with Ctrl or Cmd (save, undo) go on to the window. Its
// caret is an overlay layer beside the drawing editor's and spelling's
// marks. Every edit is made by the core as a transaction of this window and
// taken into the session as an edit made elsewhere, so its text, pages,
// undo and saving follow it. Format > Formula (Alt+=) puts a new formula at
// the page's caret and opens it; F2 edits the formula open as source, as a
// LaTeX formula always is, and a screen reader hears the formula and its
// caret (`math-access.ts`).

import type { EditorSession } from "@folio/editor";
import type { FolioEditorElement } from "@folio/editor/element";
import {
  type CaretMapData, type EditEvent as MathEvent, type MathCaret, type MathCore, type MathEdit, MathEditor,
  type MathFormula, type MathOp, describeCaret, mathCaretAt, mathHit, stopAt,
} from "@folio/math-editor";
import type { Build, SourceAt } from "@folio/panels";
import type { Overlay } from "@folio/viewer";
import type { FolioPageElement } from "@folio/viewer/element";

import type { EditEvent } from "../shared/messages.ts";
import type { OverlayLayers } from "./drawing.ts";
import { MathAnnouncer, MathSourceBar } from "./math-access.ts";

/** What the maths editor calls of the core process (`windowApi` in `studio-core.ts`). */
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

/** What a closed formula's editor meets when it would write. */
class Closed extends Error {}

/** The maths editor of a window's pages. */
export class MathEditing {
  private math: MathEditor | null = null;
  private path: string | null = null;
  private unsubscribe: (() => void) | null = null;
  private shown: number | null = null;
  /** Keys are given to the editor one after another. */
  private queue: Promise<unknown> = Promise.resolve();
  private waiting = 0;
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
    const on = <K extends keyof HTMLElementEventMap>(type: K, f: (e: HTMLElementEventMap[K]) => void) => {
      editor.addEventListener(type, f, { capture: true });
      this.stops.push(() => editor.removeEventListener(type, f, { capture: true }));
    };
    on("dblclick", (e) => void this.openAt(e).catch(this.onError));
    on("pointerdown", (e) => this.down(e));
    on("keydown", (e) => this.key(e));
    // The page's caret is not the formula's: with one open, the clipboard
    // does nothing to the page (`EditorInput` takes the body's events).
    const clipboard = (e: Event) => {
      if (this.open && e.target === document.body && document.activeElement === editor) {
        e.preventDefault();
        e.stopImmediatePropagation();
      }
    };
    for (const type of ["copy", "cut", "paste"]) {
      document.addEventListener(type, clipboard, { capture: true });
      this.stops.push(() => document.removeEventListener(type, clipboard, { capture: true }));
    }
    this.stops.push(session.subscribe((change) => {
      const math = this.math;
      if (!math) return;
      if (change.kind === "text" && change.event && change.event.path === this.path && !this.made.has(change.event)) {
        // An edit made elsewhere (the source pane, typing in another
        // window, undo): the formula is read again where it now stands.
        const event = change.event;
        this.foreign += 1;
        this.run(() => this.follow(math, event));
      } else if (change.kind === "layout") {
        this.draw();
        // The formula's speech, from the pages laid out after an edit.
        this.run(() => this.speak(math, false));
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

  /** Closes the formula open, if any. */
  close(): void {
    this.unsubscribe?.();
    this.unsubscribe = null;
    this.math = null;
    this.path = null;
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
   * Puts a new inline formula at the page's caret and opens it (Format >
   * Formula). Whether there was a caret to put it at.
   */
  async insertAtCaret(): Promise<boolean> {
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
    this.run(() => this.speak(math, true));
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
      close: () => {
        this.close();
        this.status("");
      },
    }, math.source ?? "", tex, focus);
  }

  /** Switches the formula open to its source (F2). */
  private async editAsSource(math: MathEditor): Promise<void> {
    if (this.math !== math) return;
    if (math.state.mode !== "source" && (await math.toggleSource()) !== "source") return;
    if (this.math === math) this.showSource(math);
  }

  private run(task: () => Promise<unknown>): void {
    this.waiting += 1;
    this.queue = this.queue.then(task).catch(this.onError).finally(() => { this.waiting -= 1; });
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
  private async follow(math: MathEditor, event: EditEvent): Promise<void> {
    if (this.math !== math) return;
    const caret = math.state.caret;
    const at = caret ? mapThrough(caret.at, event.changes) : null;
    // A formula open as source stays so, its field showing the new source.
    const source = this.sourceBar.shown;
    if (at === null || !(await math.open(at)) || this.math !== math) {
      this.close();
      return;
    }
    if (!source) return;
    if (math.state.mode !== "source" && (await math.toggleSource()) !== "source") return;
    if (this.math === math) this.showSource(math, false);
  }

  /** The page and point of the pages under a pointer event, or null. */
  private at(e: MouseEvent): { page: number; x: number; y: number } | null {
    const pages = [...this.editor.shadowRoot?.querySelectorAll("folio-page") ?? []] as FolioPageElement[];
    const path = e.composedPath();
    const page = pages.findIndex((p) => path.includes(p));
    const at = page < 0 ? null : pages[page]!.pointAt(e.clientX, e.clientY);
    return at ? { page, x: at.x, y: at.y } : null;
  }

  /**
   * Opens the formula that starts at `offset` of `path` (the floating
   * toolbar's Edit, #1569); whether there was one.
   */
  async openElement(path: string, offset: number): Promise<boolean> {
    let math: MathEditor | null = null;
    math = new MathEditor(this.mathCore((): boolean => this.math === math), path);
    if (!(await math.open(offset))) return false;
    this.adopt(math, path);
    this.draw();
    this.opened(math);
    return true;
  }

  /** Opens the formula double-clicked, where there is one, its caret at the click. */
  private async openAt(e: MouseEvent): Promise<void> {
    const at = this.at(e);
    if (!at) return;
    const found = await this.core.sourceAt(this.core.build, at.page, at.x, at.y);
    if (!found) return;
    const { path, range } = found.node;
    let math: MathEditor | null = null;
    math = new MathEditor(this.mathCore((): boolean => this.math === math), path);
    if (!(await math.open(range.start))) return;
    // Its page may just have come into view, its caret map on its way.
    const { start, end } = math.state.formula!.range;
    await this.session.showRange(path, start, end);
    this.adopt(math, path);
    const f = math.state.formula!;
    const offset = mathHit(this.map(), path, f.range, at.page, at.x, at.y);
    const caret = offset !== null ? stopAt(f, offset) : null;
    if (caret) await math.moveTo(caret);
    this.draw();
    this.opened(math);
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
    const math = this.math;
    const path = this.path;
    const f = math?.state.formula;
    if (!math || !f || !path || e.button > 0) return;
    const at = this.at(e);
    if (at && !this.session.caretMap.has(at.page)) {
      // The page came into view and its caret map is on its way: where the
      // press is, is known once it is here.
      e.stopImmediatePropagation();
      e.preventDefault();
      this.run(async () => {
        await this.session.showRange(path, f.range.start, f.range.end);
        const now = this.math === math ? math.state.formula : null;
        if (!now) return;
        const offset = mathHit(this.map(), path, now.range, at.page, at.x, at.y);
        if (offset !== null && this.inside(now, path, at)) {
          const caret = stopAt(now, offset);
          if (caret) await math.moveTo(caret);
          return;
        }
        this.close();
        await this.session.click(at.page, at.x, at.y, e.shiftKey);
      });
      return;
    }
    const offset = at ? mathHit(this.map(), path, f.range, at.page, at.x, at.y) : null;
    if (!at || offset === null || !this.inside(f, path, at)) {
      this.close();
      return;
    }
    e.stopImmediatePropagation();
    e.preventDefault();
    const caret = stopAt(f, offset);
    if (caret) this.run(() => math.moveTo(caret));
  }

  /** Whether a point stands on a line of the formula, within its glyphs' extent. */
  private inside(f: MathFormula, path: string, at: { page: number; x: number; y: number }): boolean {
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
    const math = this.math;
    if (!math?.state.formula) return;
    if (e.key === "Escape") {
      e.stopImmediatePropagation();
      e.preventDefault();
      this.close();
      this.status("");
      return;
    }
    if (e.isComposing) return;
    // AltGr (Ctrl and Alt on Windows) types a character, as for ł.
    const altGraph = e.getModifierState?.("AltGraph") || (e.ctrlKey && e.altKey);
    // The window's shortcuts (save, undo, redo) go on; no other key reaches
    // the page editor, which would write at its own caret.
    if ((e.ctrlKey || e.metaKey) && !altGraph) {
      if (!e.altKey && ["s", "z", "y"].includes(e.key.toLowerCase())) return;
      e.stopImmediatePropagation();
      e.preventDefault();
      return;
    }
    e.stopImmediatePropagation();
    e.preventDefault();
    if (e.key === "F2") {
      this.run(() => this.editAsSource(math));
      return;
    }
    if (math.state.mode !== "structure") return;
    const key = e.key;
    const mods = { shift: e.shiftKey, alt: e.altKey && !altGraph };
    const foreign = this.foreign;
    this.run(async () => {
      if (foreign === this.foreign) await math.key(key, mods);
    });
  }
}

const encoder = new TextEncoder();

/** Where byte `at` goes through an editing event's changes: a byte inside a replaced range goes to its start. */
function mapThrough(at: number, changes: { start: number; end: number; text: string }[][]): number {
  for (const edit of changes) {
    let shift = 0;
    let to = -1;
    for (const r of edit) {
      if (at >= r.end) shift += encoder.encode(r.text).length - (r.end - r.start);
      else {
        if (at > r.start) to = r.start + shift;
        break;
      }
    }
    at = to >= 0 ? to : at + shift;
  }
  return at;
}
