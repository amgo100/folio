// Drawings edited on the pages (SPEC §9.6, #156): a double click on a
// drawing opens it in @folio/graphic-editor; while it is open, a press
// inside its frame selects a part (the status line names the rule that
// styles it) and drags a point, the part or its label, arrow keys nudge the
// selected part and Escape or a press outside closes it. Its marks are
// drawn over the page as an overlay layer beside the spelling squiggles.
// Every edit is made by the core as a transaction of this window and taken
// into the session as an edit made elsewhere, so its text, pages, undo and
// saving follow it.

import type { EditorSession } from "@folio/editor";
import type { FolioEditorElement } from "@folio/editor/element";
import {
  describePart, type EditEvent as GraphicEvent, type Graphic, GraphicEditor, type GraphicCore, type GraphicOp,
  graphicOverlay, type StyleChange as GraphicChange,
} from "@folio/graphic-editor";
import type { Build, SourceAt } from "@folio/panels";
import type { Overlay } from "@folio/viewer";
import type { FolioPageElement } from "@folio/viewer/element";

import type { EditEvent } from "../shared/messages.ts";

/** What the drawing editor calls of the core process (`windowApi` in `studio-core.ts`). */
export interface DrawingCore {
  readonly build: Build;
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
  private readonly layers = new Map<string, Map<number, Overlay>>();
  private readonly editor: Pick<FolioEditorElement, "setOverlay">;
  constructor(editor: Pick<FolioEditorElement, "setOverlay">) {
    this.editor = editor;
  }

  /** A layer `name` of `editor`, which it takes as its overlays. */
  layer(name: string): Pick<FolioEditorElement, "setOverlay"> {
    return { setOverlay: (page, overlay) => this.set(name, page, overlay) };
  }

  /** Sets layer `name`'s marks over page `page`, or takes them away. */
  set(name: string, page: number, overlay: Overlay | null): void {
    let layer = this.layers.get(name);
    if (!layer) this.layers.set(name, (layer = new Map()));
    if (overlay) layer.set(page, overlay);
    else layer.delete(page);
    const marks = [...this.layers.values()].flatMap((l) => l.get(page)?.marks ?? []);
    this.editor.setOverlay(page, marks.length > 0 ? { marks } : null);
  }
}

/** The drawing editor of a window's pages. */
export class DrawingEditing {
  private graphic: GraphicEditor | null = null;
  private shown: number | null = null;
  private dragging = false;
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
    this.onError = onError;
    const on = <K extends keyof HTMLElementEventMap>(type: K, f: (e: HTMLElementEventMap[K]) => void) => {
      editor.addEventListener(type, f, { capture: true });
      this.stops.push(() => editor.removeEventListener(type, f, { capture: true }));
    };
    on("dblclick", (e) => void this.openAt(e).catch(onError));
    on("pointerdown", (e) => this.down(e));
    on("pointermove", (e) => this.move(e));
    on("pointerup", (e) => this.up(e));
    on("keydown", (e) => this.key(e));
    // The page shows another list after each edit, without its overlay.
    this.stops.push(session.subscribe((change) => {
      if (change.kind === "layout") this.draw();
    }));
  }

  /** Whether a drawing is open. */
  get open(): boolean {
    return this.graphic?.state.graphic != null;
  }

  /** Stops following the pages. */
  dispose(): void {
    for (const stop of this.stops.splice(0)) stop();
    this.close();
  }

  /** An edit of a buffer made elsewhere: the open drawing's place follows it. */
  received(event: EditEvent): void {
    this.graphic?.sourceChanged(event);
  }

  /** Closes the drawing open, if any. */
  close(): void {
    this.graphic = null;
    this.dragging = false;
    this.described = undefined;
    if (this.shown !== null) this.overlays.set("drawing", this.shown, null);
    this.shown = null;
  }

  /** The page and point of the pages under a pointer event, or null. */
  private at(e: MouseEvent): { page: number; x: number; y: number } | null {
    const pages = [...this.editor.shadowRoot?.querySelectorAll("folio-page") ?? []] as FolioPageElement[];
    const path = e.composedPath();
    const page = pages.findIndex((p) => path.includes(p));
    const at = page < 0 ? null : pages[page]!.pointAt(e.clientX, e.clientY);
    return at ? { page, x: at.x, y: at.y } : null;
  }

  /** Opens the drawing double-clicked, where there is one. */
  private async openAt(e: MouseEvent): Promise<void> {
    const at = this.at(e);
    if (!at) return;
    const found = await this.core.sourceAt(this.core.build, at.page, at.x, at.y);
    if (!found) return;
    const { path, range } = found.node;
    const graphic = new GraphicEditor(this.graphicCore(), path);
    if (!(await graphic.open(range.start)) || graphic.state.graphic!.page !== at.page) return;
    this.close();
    this.graphic = graphic;
    graphic.subscribe(() => this.draw());
    this.draw();
    this.status("Drawing: drag a point, a part or a label; arrow keys nudge; Escape closes.");
  }

  /** The graphic editor's core: this window's calls, each edit taken into the session. */
  private graphicCore(): GraphicCore {
    const core = this.core;
    const session = this.session;
    const take = async (event: EditEvent): Promise<GraphicEvent> => {
      await session.receive(event);
      return event as GraphicEvent;
    };
    return {
      graphic: (path, at) => core.graphic(core.build, path, at),
      label: (path, at, part, x, y) => core.graphicLabel(core.build, path, at, part, x, y),
      edit: async (path, label, op, group) => take(await core.graphicEdit(path, label, op, group ?? null)),
      editSource: async (path, label, range, text, group) =>
        take(await core.transact(path, label, [{ op: "editSource", range, text }], group ?? null)),
    };
  }

  /** Draws the open drawing's marks, and names the selected part's rule. */
  private draw(): void {
    const state = this.graphic?.state;
    const overlay = state ? graphicOverlay(state) : null;
    if (this.shown !== null && this.shown !== overlay?.page) this.overlays.set("drawing", this.shown, null);
    this.shown = overlay?.page ?? null;
    if (overlay) this.overlays.set("drawing", overlay.page, overlay.overlay as unknown as Overlay);
    const part = state && state.selected !== null ? state.graphic?.parts[state.selected] : undefined;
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
    const m = 6;
    const f = g.frame;
    return at.x >= f.x - m && at.x <= f.x + f.width + m && at.y >= f.y - m && at.y <= f.y + f.height + m;
  }

  private down(e: PointerEvent): void {
    const graphic = this.graphic;
    if (!graphic || e.button > 0) return;
    const at = this.at(e);
    if (!at || !this.inside(at)) {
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
    void graphic.pointerUp(at ? { x: at.x, y: at.y } : undefined).catch(this.onError);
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
      this.close();
      this.status("");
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
    void graphic.nudge(step[0] * n, step[1] * n).catch(this.onError);
  }
}
