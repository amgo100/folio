// Block handles on the page view (SPEC §12.4, "Page view"; #150): hovering
// a block shows its outline with its element's name and a grip, and
// dragging the grip shows the nearest place among the blocks around it
// where the block would be dropped; a drop moves the block's lines in
// source, as one undo step. The core finds the block, draws the marks (`Pages.overlay`) and
// turns a drop into a transaction (`Project.dropBlock`); this is the
// headless state between them, which `<folio-editor>` drives from pointer
// events and draws with the host's own marks.

import { decode, type Mark, type Overlay, type Rect } from "@folio/viewer";
import type { EditorCore } from "./core.ts";
import type { EditorSession } from "./session.ts";

/** The label of the transaction a drop makes, which undo and redo show. */
export const MOVE_LABEL = "Move block";

/** A snap target's mark. */
export type SnapMark = Extract<Mark, { kind: "handle" }>;

/** The handles' state over the pages. */
export class BlockHandles {
  /** The block the pointer is over: its page and element index. */
  hovered: { page: number; element: number } | null = null;
  /** The block being dragged, by element index. */
  dragged: number | null = null;
  /** Where a drop would put it: the nearest snap target to the pointer. */
  snap: { page: number; mark: SnapMark } | null = null;
  /** The handles' marks over each page that shows some. */
  readonly overlays = new Map<number, Overlay>();
  /** Called after each change of the marks to draw. */
  onChange: () => void = () => {};

  private readonly session: EditorSession;
  private readonly core: EditorCore;
  // Counts hovers, so that an answer to an older one is dropped.
  private seq = 0;

  constructor(session: EditorSession) {
    this.session = session;
    this.core = session.core;
  }

  /** Whether the core draws handles. */
  get available(): boolean {
    return typeof this.core.blockAt === "function" && typeof this.core.handles === "function";
  }

  /** The pointer is over a point of page `page` (in points): shows the handle of the block there. */
  async hover(page: number, x: number, y: number): Promise<void> {
    if (!this.available || this.dragged !== null) return;
    const seq = ++this.seq;
    let element: number | null = null;
    try {
      element = (await this.core.blockAt!(page, x, y)) ?? null;
    } catch {
      element = null;
    }
    if (seq !== this.seq || this.dragged !== null) return;
    if (element === null) {
      this.clear();
      return;
    }
    if (this.hovered?.page === page && this.hovered.element === element) return;
    this.hovered = { page, element };
    const overlay = await this.overlay(page, { block: element, dragged: null });
    if (seq !== this.seq || this.dragged !== null) return;
    this.overlays.clear();
    if (overlay) this.overlays.set(page, overlay);
    this.onChange();
  }

  /** Whether a point of page `page` is on the hovered block's drag grip. */
  onGrip(page: number, x: number, y: number, slop = 3): boolean {
    if (this.hovered?.page !== page) return false;
    return (this.overlays.get(page)?.marks ?? []).some((m) =>
      m.kind === "handle" && m.handle === "drag" && inside(m.rect, x, y, slop));
  }

  /** Starts dragging the hovered block: its snap targets are shown on its page. */
  async startDrag(): Promise<boolean> {
    const hovered = this.hovered;
    if (!hovered) return false;
    this.dragged = hovered.element;
    this.snap = null;
    await this.showTargets(hovered.page);
    return true;
  }

  /** The pointer moved to a point of page `page` while dragging: the nearest snap target there is chosen. */
  async drag(page: number, x: number, y: number): Promise<void> {
    if (this.dragged === null) return;
    if (!this.overlays.has(page)) await this.showTargets(page);
    if (this.dragged === null) return;
    const snaps = (this.overlays.get(page)?.marks ?? []).filter(
      (m): m is SnapMark => m.kind === "handle" && m.handle === "snap");
    let best: SnapMark | null = null;
    let distance = Infinity;
    for (const m of snaps) {
      const dx = x < m.rect.x ? m.rect.x - x : x > m.rect.x + m.rect.width ? x - m.rect.x - m.rect.width : 0;
      const dy = Math.abs(y - m.rect.y);
      const d = Math.hypot(dx, dy);
      if (d < distance) {
        distance = d;
        best = m;
      }
    }
    const was = this.snap?.mark;
    this.snap = best ? { page, mark: best } : null;
    if (was !== best) this.onChange();
  }

  /**
   * Drops the dragged block on the chosen snap target: the core's move, as
   * one undo step. Resolves with whether the source changed.
   */
  async drop(): Promise<boolean> {
    const dragged = this.dragged;
    const snap = this.snap;
    this.cancel();
    if (dragged === null || !snap || !this.core.dropBlock) return false;
    let drop = null;
    try {
      drop = await this.core.dropBlock(dragged, snap.mark.span);
    } catch {
      // Pages of an older revision: nothing to drop on.
      return false;
    }
    if (!drop) return false;
    const event = await this.session.edit(drop.path, MOVE_LABEL, drop.ops);
    return event !== null && event.changes.length > 0;
  }

  /** Stops dragging without a drop. */
  cancel(): void {
    this.dragged = null;
    this.snap = null;
    this.clear();
  }

  /** Takes every handle away, as when the pointer leaves the pages or they change. */
  clear(): void {
    this.seq++;
    const had = this.hovered !== null || this.overlays.size > 0;
    this.hovered = null;
    this.overlays.clear();
    if (had) this.onChange();
  }

  /** The marks to draw over page `page`: the handles', with the chosen snap target last. */
  marks(page: number): Mark[] {
    const marks = (this.overlays.get(page)?.marks ?? []).filter((m) =>
      this.dragged === null || m.kind !== "handle" || m.handle !== "snap" || m === this.snap?.mark);
    return marks;
  }

  private async showTargets(page: number): Promise<void> {
    const overlay = await this.overlay(page, { block: null, dragged: this.dragged });
    if (this.dragged === null) return;
    this.overlays.clear();
    if (overlay) this.overlays.set(page, overlay);
    this.onChange();
  }

  private async overlay(page: number, request: { block: number | null; dragged: number | null }): Promise<Overlay | null> {
    try {
      const message = decode(await this.core.handles!(page, request));
      return message.kind === "overlay" ? message.overlay : null;
    } catch {
      return null;
    }
  }
}

function inside(rect: Rect, x: number, y: number, slop: number): boolean {
  return x >= rect.x - slop && x <= rect.x + rect.width + slop && y >= rect.y - slop && y <= rect.y + rect.height + slop;
}
