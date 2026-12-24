// Drawings edited on the pages (SPEC §9.6, #156): a double click on a
// drawing opens it in @folio/graphic-editor; while it is open, a press
// inside its frame selects a part (the status line names the rule that
// styles it) and drags a point, the part or its label, arrow keys nudge the
// selected part and Escape or a press outside closes it. The drawing tools
// (a toolbar above the pages while a drawing is open, or the keys R, C, P,
// A and L) draw a new rectangle, circle, path, arrow or label (#160), a
// path finished by a double click or Enter; Delete takes the selected part
// away, and Escape drops a primitive being drawn first. Its marks are
// drawn over the page as an overlay layer beside the spelling squiggles.
// Every edit is made by the core as a transaction of this window and taken
// into the session as an edit made elsewhere, so its text, pages, undo and
// saving follow it.

import type { EditorSession } from "@folio/editor";
import type { FolioEditorElement } from "@folio/editor/element";
import {
  describePart, type EditEvent as GraphicEvent, type Graphic, GraphicEditor, type GraphicCore, type GraphicOp,
  graphicOverlay, ownAt, type StyleChange as GraphicChange, type Tool,
} from "@folio/graphic-editor";
import type { Build, SourceAt } from "@folio/panels";
import type { Overlay } from "@folio/viewer";
import type { FolioPageElement } from "@folio/viewer/element";

import type { EditEvent } from "../shared/messages.ts";

/** What the drawing editor calls of the core process (`windowApi` in `studio-core.ts`). */
export interface DrawingCore {
  readonly build: Build;
  /** Whether the pages show what the variant hides (#153): drawings are then not opened. */
  readonly ghosts?: boolean;
  sourceAt(build: Build, page: number, x: number, y: number): Promise<SourceAt | null>;
  graphic(build: Build, path: string, at: number): Promise<Graphic | null>;
  graphicLabel(build: Build, path: string, at: number, part: number, x: number, y: number): Promise<GraphicChange>;
  graphicEdit(path: string, label: string, op: GraphicOp, group: number | null): Promise<EditEvent>;
  transact(path: string, label: string, ops: unknown[], group: number | null): Promise<EditEvent>;
}

/**
 * The overlays of the pages as layers: each layer's marks over a page,
 * drawn together through `<folio-editor>`'s one overlay a page.
 */
export class OverlayLayers {
  /** Each layer's marks over each page, with the list they were set over. */
  private readonly layers = new Map<string, Map<number, { overlay: Overlay; list: unknown }>>();
  private readonly editor: Pick<FolioEditorElement, "setOverlay">;
  private readonly lists: () => readonly unknown[];
  /** `lists` answers the lists the pages show now. */
  constructor(editor: Pick<FolioEditorElement, "setOverlay">, lists: () => readonly unknown[]) {
    this.editor = editor;
    this.lists = lists;
  }

  /** Takes every layer away, as when another project opens. */
  clear(): void {
    const pages = new Set([...this.layers.values()].flatMap((l) => [...l.keys()]));
    this.layers.clear();
    for (const page of pages) this.editor.setOverlay(page, null);
  }

  /** A layer `name` of `editor`, which it takes as its overlays. */
  layer(name: string): Pick<FolioEditorElement, "setOverlay"> {
    return { setOverlay: (page, overlay) => this.set(name, page, overlay) };
  }

  /** Sets layer `name`'s marks over page `page`, or takes them away. */
  set(name: string, page: number, overlay: Overlay | null): void {
    let layer = this.layers.get(name);
    if (!layer) this.layers.set(name, (layer = new Map()));
    const list = this.lists()[page];
    if (overlay) layer.set(page, { overlay, list });
    else layer.delete(page);
    // Only marks set over the list the page shows: another layer's, set
    // over an earlier list, would stand out of place.
    const marks = [...this.layers.values()].flatMap((l) => {
      const kept = l.get(page);
      return kept && kept.list === list ? kept.overlay.marks : [];
    });
    this.editor.setOverlay(page, marks.length > 0 ? { marks } : null);
  }
}

/**
 * Keeps from the page the copies, cuts and pastes that `take` answers true
 * to, as while a formula or a drawing is edited on it: the page's caret and
 * selection, which they would act on (`EditorInput`), are not what is
 * edited. Answers a call that stops.
 */
export function keepClipboard(editor: HTMLElement, take: (e: ClipboardEvent) => boolean): () => void {
  const keep = (e: ClipboardEvent) => {
    // Chromium sends them to the body while the pages have the focus.
    const pages = e.target === document.body ? document.activeElement === editor : e.composedPath().includes(editor);
    if (!pages || !take(e)) return;
    e.preventDefault();
    e.stopImmediatePropagation();
  };
  const types = ["copy", "cut", "paste"] as const;
  for (const type of types) document.addEventListener(type, keep, { capture: true });
  return () => {
    for (const type of types) document.removeEventListener(type, keep, { capture: true });
  };
}

/** The drawing tools, with their keys and names. */
export const TOOLS: { tool: Tool; key: string; name: string }[] = [
  { tool: "select", key: "v", name: "Select" },
  { tool: "rect", key: "r", name: "Rectangle" },
  { tool: "circle", key: "c", name: "Circle" },
  { tool: "path", key: "p", name: "Path" },
  { tool: "arrow", key: "a", name: "Arrow" },
  { tool: "label", key: "l", name: "Label" },
  { tool: "center", key: "m", name: "Centre" },
  { tool: "baseline", key: "b", name: "Baseline" },
];

/** What a tool does, where its name does not say (SPEC §7.1). */
const TITLES: Partial<Record<Tool, string>> = {
  center: "Click the point the drawing is centred by",
  baseline: "Click the height that stands on the line of text",
};

/** The drawing editor of a window's pages. */
export class DrawingEditing {
  /** The toolbar shown above the pages while a drawing is open. */
  private toolbar: HTMLElement | null = null;
  private graphic: GraphicEditor | null = null;
  /** Stops following the open drawing's editor. */
  private unsubscribe: (() => void) | null = null;
  /** The build the open drawing was read in. */
  private openedIn: string | null = null;
  private shown: number | null = null;
  private dragging = false;
  /** Drags and nudges not yet written: the drawing is read again only by them meanwhile. */
  private busy = 0;
  /** The edits counted in `busy` that are being written. */
  private readonly works = new Set<Promise<unknown>>();
  /** The events of the graphic editor's edits, which it follows itself. */
  private readonly made = new WeakSet<object>();
  /** How many of the next text events are a linked change of the graphic editor's own, which it follows itself. */
  private taking = 0;
  /** The part whose rule the status line names. */
  private described: unknown = undefined;
  private readonly stops: (() => void)[] = [];
  private readonly session: EditorSession;
  private readonly core: DrawingCore;
  private readonly editor: FolioEditorElement;
  private readonly overlays: OverlayLayers;
  private readonly status: (text: string) => void;
  private readonly onError: (e: unknown) => void;

  constructor(
    session: EditorSession, core: DrawingCore, editor: FolioEditorElement, overlays: OverlayLayers,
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
    const on = <K extends keyof HTMLElementEventMap>(type: K, f: (e: HTMLElementEventMap[K]) => void) => {
      editor.addEventListener(type, f, { capture: true });
      this.stops.push(() => editor.removeEventListener(type, f, { capture: true }));
    };
    on("dblclick", (e) => {
      // A double click ends a path being drawn rather than opening a drawing.
      if (this.graphic?.state.draft?.kind === "path") {
        e.stopImmediatePropagation();
        this.track(this.graphic.finish());
        return;
      }
      void this.openAt(e).catch(this.onError);
    });
    on("pointerdown", (e) => this.down(e));
    on("pointermove", (e) => this.move(e));
    on("pointerup", (e) => this.up(e));
    on("keydown", (e) => this.key(e));
    this.stops.push(keepClipboard(editor, () => this.open));
    this.stops.push(session.subscribe((change) => {
      const graphic = this.graphic;
      if (!graphic) return;
      if (change.kind === "text" && change.event) {
        // Any edit of the buffer, this window's own included (typing, the
        // source pane, undo): the drawing's place follows it and its parts
        // are read again. The graphic editor's own edits it has followed.
        if (this.made.has(change.event)) return;
        if (this.taking > 0) {
          // The next of a linked change's own events, which the session
          // applies one per file, in order, in the task that makes them.
          this.taking -= 1;
          return;
        }
        const before = graphic.state.graphic;
        graphic.sourceChanged(change.event as GraphicEvent);
        if (change.event.path === before?.path && this.busy === 0) void graphic.refresh().catch(this.onError);
      } else if (change.kind === "layout") {
        // Another build closes it; the page shows another list, without
        // its overlay, and the drawing may have moved on it.
        if (this.openedIn !== key(core.build)) this.close();
        else if (this.busy === 0) void graphic.refresh().catch(this.onError);
        else this.draw();
      }
    }));
  }

  /** Whether a drawing is open. */
  get open(): boolean {
    return this.graphic?.state.graphic != null;
  }

  /** Counts an edit of the graphic editor's as waiting, so that the drawing is read again only by it. */
  private track(work: Promise<unknown>): void {
    const graphic = this.graphic;
    this.busy += 1;
    const done = work.catch(this.onError).finally(() => {
      if (this.graphic === graphic) this.busy -= 1;
      this.works.delete(done);
    });
    this.works.add(done);
  }

  /** Whether edits of the open drawing still wait to be written; a drag under way writes nothing before it ends. */
  get writing(): boolean {
    return this.works.size > 0;
  }

  /** Resolves once every edit made so far is written. */
  async drained(): Promise<void> {
    while (this.works.size > 0) await Promise.all(this.works);
  }

  /** Shows the drawing tools above the pages, the open drawing's tool pressed; takes them away where none is open. */
  private tools(): void {
    const tool = this.graphic?.state.tool;
    if (tool === undefined) {
      this.toolbar?.remove();
      this.toolbar = null;
      return;
    }
    if (!this.toolbar) {
      const bar = document.createElement("div");
      bar.className = "drawing-tools";
      bar.setAttribute("role", "toolbar");
      bar.setAttribute("aria-label", "Drawing tools");
      for (const t of TOOLS) {
        const button = document.createElement("button");
        button.type = "button";
        button.dataset.tool = t.tool;
        button.textContent = t.name;
        button.title = `${TITLES[t.tool] ?? t.name} (${t.key.toUpperCase()})`;
        button.addEventListener("click", () => this.graphic?.setTool(t.tool));
        bar.append(button);
      }
      const remove = document.createElement("button");
      remove.type = "button";
      remove.dataset.tool = "delete";
      remove.textContent = "Delete";
      remove.title = "Delete the selected part (Delete)";
      remove.addEventListener("click", () => {
        if (this.graphic) this.track(this.graphic.remove());
      });
      bar.append(remove);
      // Pressing a tool keeps the drawing open, and the keys with the
      // editor: a button that took the focus would take Enter and Delete.
      bar.addEventListener("pointerdown", (e) => e.stopPropagation());
      bar.addEventListener("mousedown", (e) => e.preventDefault());
      // In the bar above the pages, beside the semantic toolbar.
      (document.querySelector(".semantic") ?? this.editor.parentElement ?? document.body).append(bar);
      this.toolbar = bar;
    }
    for (const button of this.toolbar.querySelectorAll<HTMLButtonElement>("button[data-tool]")) {
      const state = this.graphic?.state;
      if (button.dataset.tool === "delete") {
        const part = state?.selected != null ? state.graphic?.parts[state.selected] : undefined;
        // A part a function, loop or `#let` makes is not deleted here.
        button.disabled = !part || part.deletable === false;
      } else {
        button.setAttribute("aria-pressed", String(button.dataset.tool === tool));
        // A drawing a function, loop or `#let` makes takes no new part.
        const own = button.dataset.tool === "center" || button.dataset.tool === "baseline" ? button.dataset.tool : null;
        button.disabled = own ? !state?.graphic?.[own]?.draggable
          : button.dataset.tool !== "select" && state?.graphic?.extendable === false;
      }
    }
  }

  /** Stops following the pages. */
  dispose(): void {
    for (const stop of this.stops.splice(0)) stop();
    this.close();
  }

  /** Closes the drawing open, if any. */
  close(): void {
    // Drags and nudges left waiting end with the drawing; they write nothing.
    this.busy = 0;
    this.unsubscribe?.();
    this.unsubscribe = null;
    this.openedIn = null;
    this.graphic = null;
    this.dragging = false;
    this.described = undefined;
    if (this.shown !== null) this.overlays.set("drawing", this.shown, null);
    this.shown = null;
    this.tools();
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
   * Opens the drawing that starts at `offset` of `path` (the floating
   * toolbar's Edit, #1569); whether it opened.
   */
  async openElement(path: string, offset: number): Promise<boolean> {
    if (this.core.ghosts) {
      this.status("Untick Show hidden to edit a drawing.");
      return false;
    }
    const build = key(this.core.build);
    let graphic: GraphicEditor | null = null;
    graphic = new GraphicEditor(this.graphicCore(() => this.graphic === graphic), path);
    if (!(await graphic.open(offset)) || key(this.core.build) !== build) return false;
    this.close();
    this.graphic = graphic;
    this.openedIn = build;
    this.unsubscribe = graphic.subscribe(() => {
      if (this.graphic === graphic) this.draw();
    });
    this.draw();
    this.status("Drawing: drag a point, a part or a label; arrow keys nudge; R, C, P, A, L draw; M and B place its centre and baseline; Delete removes; Escape closes.");
    return true;
  }

  /** Opens the drawing double-clicked, where there is one. */
  private async openAt(e: MouseEvent): Promise<void> {
    const at = this.at(e);
    if (!at) return;
    // A drawing's parts are placed on the variant's own pages, which
    // hidden content kept on these moves.
    if (this.core.ghosts) {
      this.status("Untick Show hidden to edit a drawing.");
      return;
    }
    const found = await this.core.sourceAt(this.core.build, at.page, at.x, at.y);
    if (!found) return;
    const { path, range } = found.node;
    const build = key(this.core.build);
    let graphic: GraphicEditor | null = null;
    graphic = new GraphicEditor(this.graphicCore(() => this.graphic === graphic), path);
    if (!(await graphic.open(range.start)) || graphic.state.graphic!.page !== at.page
      || key(this.core.build) !== build) return;
    this.close();
    this.graphic = graphic;
    this.openedIn = build;
    this.unsubscribe = graphic.subscribe(() => {
      if (this.graphic === graphic) this.draw();
    });
    this.draw();
    this.status("Drawing: drag a point, a part or a label; arrow keys nudge; R, C, P, A, L draw; M and B place its centre and baseline; Delete removes; Escape closes.");
  }

  /** The graphic editor's core: this window's calls, each edit taken into the session. */
  private graphicCore(open: () => boolean): GraphicCore {
    const core = this.core;
    const session = this.session;
    // A closed drawing's editor writes nothing more: its waiting drags end.
    const check = () => {
      if (!open()) throw new Closed();
    };
    const take = async (event: EditEvent): Promise<GraphicEvent> => {
      this.made.add(event);
      await session.receive(event);
      return event as GraphicEvent;
    };
    return {
      graphic: (path, at) => core.graphic(core.build, path, at),
      label: (path, at, part, x, y) => core.graphicLabel(core.build, path, at, part, x, y),
      edit: async (path, label, op, group) => {
        check();
        return take(await core.graphicEdit(path, label, op, group ?? null));
      },
      editSource: async (path, label, range, text, group) => {
        check();
        // A file the session has not opened (the overrides sheet) is opened
        // first, so that the edit is shown as unsaved and saved with the rest.
        if (session.state(path) === null) await session.load(path);
        return take(await core.transact(path, label, [{ op: "editSource", range, text }], group ?? null));
      },
      // A change of two files (a label drag in strict mode writes the
      // overrides sheet and the drawing's file) as one step of the
      // session's history: undo takes back both (#156).
      change: async (label, change) => {
        check();
        let mine = false;
        try {
          return await session.changeFrom(label, async () => {
            // The session applies the change's events, one per file, before
            // it answers: the graphic editor follows them itself.
            if (!open()) return null;
            this.taking = change.files.length;
            mine = true;
            return change;
          }) as GraphicEvent[];
        } finally {
          // A change the core refused part of leaves none to skip.
          if (mine) this.taking = 0;
        }
      },
    };
  }

  /** Draws the open drawing's marks, and names the selected part's rule. */
  private draw(): void {
    const state = this.graphic?.state;
    const overlay = state ? graphicOverlay(state) : null;
    if (this.shown !== null && this.shown !== overlay?.page) this.overlays.set("drawing", this.shown, null);
    this.shown = overlay?.page ?? null;
    if (overlay) this.overlays.set("drawing", overlay.page, overlay.overlay as unknown as Overlay);
    this.tools();
    // Named again when another part is selected, not when the same is read again.
    const part = state?.selected ?? null;
    if (part !== this.described) {
      this.described = part;
      const said = state ? describePart(state) : null;
      if (said) this.status(said);
    }
  }

  /** Whether a press at `at` is inside the open drawing's frame, a little around it included. */
  private inside(at: { page: number; x: number; y: number }): boolean {
    const g = this.graphic?.state.graphic;
    if (!g || g.page !== at.page) return false;
    // Its own centre and baseline may stand outside its box.
    if (ownAt(g, at)) return true;
    const m = 6;
    const f = g.frame;
    return at.x >= f.x - m && at.x <= f.x + f.width + m && at.y >= f.y - m && at.y <= f.y + f.height + m;
  }

  private down(e: PointerEvent): void {
    const graphic = this.graphic;
    if (!graphic || e.button > 0) return;
    const at = this.at(e);
    const state = graphic.state;
    // With a tool chosen, a press anywhere on the drawing's page draws (a
    // drawing grows to hold its parts); a path being drawn keeps its points.
    // So does a press while a part drawn is still being written, which may
    // stand past the frame until the drawing is read again.
    const drawing = (state.adding || ((state.tool !== "select" || state.draft !== null)
      && state.graphic?.extendable !== false)) && at?.page === state.graphic?.page;
    if (!at || (!drawing && !this.inside(at))) {
      // A press elsewhere goes back to the text.
      this.close();
      return;
    }
    // Inside the drawing the text does not take the press.
    e.stopImmediatePropagation();
    e.preventDefault();
    const drag = graphic.pointerDown(at.page, { x: at.x, y: at.y });
    if (drag) {
      this.dragging = true;
      this.busy += 1;
      // A pointer the window does not know (a synthetic event) cannot be captured.
      try {
        this.editor.setPointerCapture(e.pointerId);
      } catch {
        // The drag still follows the pointer over the pages.
      }
    }
  }

  private move(e: PointerEvent): void {
    const graphic = this.graphic;
    if (graphic && !this.dragging && graphic.state.draft) {
      // A path's next segment follows the pointer.
      const at = this.at(e);
      if (at && at.page === graphic.state.graphic?.page) graphic.hover({ x: at.x, y: at.y });
      return;
    }
    if (!graphic || !this.dragging) return;
    e.stopImmediatePropagation();
    const at = this.at(e) ?? this.beside(e);
    if (at) void graphic.pointerMove({ x: at.x, y: at.y }).catch(this.onError);
  }

  private up(e: PointerEvent): void {
    const graphic = this.graphic;
    if (!graphic || !this.dragging) return;
    e.stopImmediatePropagation();
    this.dragging = false;
    const at = this.at(e) ?? this.beside(e);
    this.busy -= 1;
    this.track(graphic.pointerUp(at ? { x: at.x, y: at.y } : undefined));
  }

  /** The point of the drawing's page under a pointer that left it while dragging. */
  private beside(e: MouseEvent): { page: number; x: number; y: number } | null {
    const page = this.graphic?.state.graphic?.page;
    if (page === undefined) return null;
    const pages = [...this.editor.shadowRoot?.querySelectorAll("folio-page") ?? []] as FolioPageElement[];
    const el = pages[page];
    const box = el?.getBoundingClientRect();
    const list = this.session.view().lists[page];
    if (!box || !list || !(box.width > 0)) return null;
    return { page, x: ((e.clientX - box.left) / box.width) * list.width, y: ((e.clientY - box.top) / box.height) * list.height };
  }

  private key(e: KeyboardEvent): void {
    const graphic = this.graphic;
    if (!graphic) return;
    if (e.key === "Escape") {
      e.stopImmediatePropagation();
      // A primitive being drawn first, then the drawing.
      if (graphic.cancel()) return;
      this.close();
      this.status("");
      return;
    }
    if (e.key === "Enter" && graphic.state.draft?.kind === "path") {
      e.stopImmediatePropagation();
      e.preventDefault();
      this.track(graphic.finish());
      return;
    }
    if ((e.key === "Delete" || e.key === "Backspace") && graphic.state.selected !== null && graphic.state.draft === null) {
      e.stopImmediatePropagation();
      e.preventDefault();
      this.track(graphic.remove());
      return;
    }
    const tool = !e.ctrlKey && !e.metaKey && !e.altKey ? TOOLS.find((t) => t.key === e.key.toLowerCase()) : undefined;
    if (tool) {
      e.stopImmediatePropagation();
      e.preventDefault();
      graphic.setTool(tool.tool);
      return;
    }
    const steps: Record<string, [number, number]> = {
      ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, 1], ArrowDown: [0, -1],
    };
    const step = steps[e.key];
    if (!step || graphic.state.selected === null) return;
    e.stopImmediatePropagation();
    e.preventDefault();
    const n = e.shiftKey ? 10 : 1;
    this.track(graphic.nudge(step[0] * n, step[1] * n));
  }
}

/** What a closed drawing's editor meets when it would write. */
class Closed extends Error {}

/** A build as a key. */
const key = (b: Build) => `${b.target}\u0000${b.variant ?? ""}\u0000${b.version ?? ""}`;
