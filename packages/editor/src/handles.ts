// Block handles on the page view (SPEC §12.4, "Page view"; #150): hovering
// a block shows its outline with its element's name and a grip, and
// dragging the grip shows the nearest place among the blocks around it
// where the block would be dropped; a drop moves the block's lines in
// source, as one undo step. The core finds the block, draws the marks (`Pages.overlay`) and
// turns a drop into a transaction (`Project.dropBlock`); this is the
// headless state between them, which `<folio-editor>` drives from pointer
// events and draws with the host's own marks.

import { decode, type Mark, type Overlay, type Rect } from "@folio/viewer";
import type { CaretMap } from "./caret.ts";
import type { EditorCore, FloatTarget, InstanceRef, NoteCaret, NoteRect, StyleChange, TableColumns } from "./core.ts";
import type { EditorSession } from "./session.ts";
import { writtenAt } from "./text.ts";

/** The label of the transaction a drop makes, which undo and redo show. */
export const MOVE_LABEL = "Move block";
/** The labels of a float's drop on a placement and of an object's resize. */
export const PLACE_LABEL = "Place float";
export const RESIZE_LABEL = "Resize";
/** The labels of a margin note added by a click in the margin and of one anchored again. */
export const ADD_NOTE_LABEL = "Add note";
export const MOVE_NOTE_LABEL = "Move note";
/** The label of a table column's edge dragged to another place. */
export const RESIZE_COLUMN_LABEL = "Resize column";
/** The narrowest a dragged column becomes, in points, as `folio::table_columns` keeps it. */
const MIN_COLUMN = 6;

/**
 * The built-in elements whose handle anchors them again: margin notes
 * (SPEC §7.6). A core with `marginNotes` lists the notes a component or
 * the project declares too (#1614).
 */
const NOTES: ReadonlySet<string> = new Set(["sidenote", "marginfigure"]);

/** A handle's mark: a snap target's, or a block's grip. */
export type SnapMark = Extract<Mark, { kind: "handle" }>;

/** The handles' state over the pages. */
export class BlockHandles {
  /** The block the pointer is over: its page and element index. */
  hovered: { page: number; element: number } | null = null;
  /** The block being dragged, by element index. */
  dragged: number | null = null;
  /**
   * The dragged block's instance, which the drop names: an element index
   * would point elsewhere on pages laid out again before the drop is made.
   */
  draggedRef: InstanceRef | null = null;
  /** Where a drop would put it: the nearest snap target to the pointer. */
  snap: { page: number; mark: SnapMark } | null = null;
  /**
   * The hovered block's float targets where it, or an element around it,
   * is a float (SPEC §12.4, "Editing objects"): the places its placement
   * may change to.
   */
  float: { page: number; ref: InstanceRef; targets: FloatTarget[]; box: Rect; own: boolean } | null = null;
  /** The float placement a drop would set, chosen over a block snap where nearer. */
  placement: { page: number; target: FloatTarget } | null = null;
  /**
   * The hovered block where it reads `width` (an image or a drawing): its
   * box, which a resize grip at its right edge widens.
   */
  resizable: { page: number; ref: InstanceRef; box: Rect } | null = null;
  /** The width a resize would give it, while its grip is dragged. */
  resizing: { page: number; ref: InstanceRef; box: Rect; width: number } | null = null;
  /** The margin note the hovered block is, or is inside (`own` where it is the note), whose drag onto the body anchors it again. */
  note: { page: number; ref: InstanceRef; own: boolean } | null = null;
  /** The columns of the grid the hovered block is in, whose edges between columns are dragged. */
  columns: { page: number; table: TableColumns } | null = null;
  /** The edge of a grid's columns being dragged, and where it would go. */
  columnDrag: { page: number; table: TableColumns; edge: number; x: number } | null = null;
  /** Where a dragged note would be anchored: the point and the caret there. */
  noteTarget: { page: number; x: number; y: number; caret: NoteCaret } | null = null;
  /** The handles' marks over each page that shows some. */
  readonly overlays = new Map<number, Overlay>();
  /** Called after each change of the marks to draw. */
  onChange: () => void = () => {};

  private readonly session: EditorSession;
  private readonly core: EditorCore;
  // Counts hovers, so that an answer to an older one is dropped.
  private seq = 0;
  // Whether the drag offers the block's snap targets, beside a float's placements.
  private blockSnaps = true;
  // Whether the drag anchors a margin note again.
  private noting = false;
  // The note a dragged block is in, or is: what a drop on the body moves.
  private noteRef: InstanceRef | null = null;
  // Counts the anchors asked for while a note is dragged.
  private noteSeq = 0;
  // Whether a note being added is still being made.
  private adding = false;
  // Each page's margin column, with the list it was asked for.
  private readonly margins = new Map<number, { list: unknown; rect: NoteRect | null }>();
  /** The margin notes on the pages laid out last, by their lists. */
  private noted: { lists: unknown; notes: ReadonlySet<string> } | null = null;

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
    // The grip stands beside the block, outside its box: keep the block.
    if (this.onGrip(page, x, y)) return;
    void this.marginOf(page);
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
    this.float = null;
    this.resizable = null;
    this.note = null;
    this.columns = null;
    const [overlay, notes] = await Promise.all([
      this.overlay(page, { block: element, dragged: null }),
      this.notesShown(),
    ]);
    if (seq !== this.seq || this.dragged !== null) return;
    this.overlays.clear();
    if (overlay) this.overlays.set(page, overlay);
    const handles = (overlay?.marks ?? []).filter((m): m is SnapMark => m.kind === "handle");
    const own = handles.find((m) => m.handle === "block");
    this.resizable = own && RESIZABLE.has(own.element) && this.core.resizeObject
      ? { page, ref: own.span, box: own.rect }
      : null;
    const around = handles.filter((m) => m.handle === "breadcrumb").reverse();
    // The block, or the nearest element around it, that is a margin note:
    // a paragraph inside a note drags the note onto the body, and among
    // the note's blocks while in the margin.
    const noted = own ? [own, ...around].find((m) => NOTES.has(m.element) || notes.has(`${m.span.source}:${m.span.instance}`)) : undefined;
    this.note = noted && this.core.moveNote ? { page, ref: noted.span, own: noted === own } : null;
    if (this.core.tableColumns && this.core.resizeColumn) {
      let table: TableColumns | null = null;
      try {
        table = (await this.core.tableColumns(page, x, y)) ?? null;
      } catch {
        table = null;
      }
      if (seq !== this.seq || this.dragged !== null) return;
      this.columns = table && table.edges.length > 2 ? { page, table } : null;
    }
    // The block, or the nearest element around it, that is a float: an
    // image or a caption inside a figure drags the figure's placement.
    if (own && this.core.floatTargets) {
      for (const [i, m] of [own, ...around].entries()) {
        let targets: FloatTarget[] = [];
        try {
          targets = await this.core.floatTargets(page, m.span);
        } catch {
          targets = [];
        }
        if (seq !== this.seq || this.dragged !== null) return;
        if (targets.length > 0) {
          // Its box: all its marks' boxes on the page, together.
          const same = handles.filter((h) => h.span.source === m.span.source && h.span.instance === m.span.instance
            && (h.handle === "block" || h.handle === "breadcrumb"));
          this.float = { page, ref: m.span, targets, box: union(same.map((h) => h.rect)), own: i === 0 };
          break;
        }
      }
    }
    this.onChange();
  }

  /** Whether a point of page `page` is on the hovered image's or drawing's resize grip, at its right edge. */
  onResizeGrip(page: number, x: number, y: number, slop = 3): boolean {
    const r = this.resizable;
    if (!r || r.page !== page) return false;
    return inside(resizeRect(r.box), x, y, slop);
  }

  /**
   * The edge between two columns of the hovered block's grid that a point
   * of page `page` is on, counted from the grid's left side, or null.
   */
  onColumnEdge(page: number, x: number, y: number, slop = 3): number | null {
    const c = this.columns;
    if (!c || c.page !== page) return null;
    const t = c.table;
    if (y < t.y - slop || y > t.y + t.height + slop) return null;
    let best: number | null = null;
    for (let i = 1; i + 1 < t.edges.length; i++) {
      if (Math.abs(x - t.edges[i]!) <= slop && (best === null || Math.abs(x - t.edges[i]!) < Math.abs(x - t.edges[best]!))) best = i;
    }
    return best;
  }

  /** Whether a point of page `page` is on the hovered block's drag grip, its float's resize grip or an edge of its grid's columns. */
  onGrip(page: number, x: number, y: number, slop = 3): boolean {
    if (this.hovered?.page !== page) return false;
    if (this.onResizeGrip(page, x, y, slop)) return true;
    if (this.onColumnEdge(page, x, y, slop) !== null) return true;
    return (this.overlays.get(page)?.marks ?? []).some((m) =>
      m.kind === "handle" && m.handle === "drag" && inside(gripRect(m.rect), x, y, slop));
  }

  private grip(page: number): SnapMark | null {
    return (this.overlays.get(page)?.marks ?? []).find(
      (m): m is SnapMark => m.kind === "handle" && m.handle === "drag") ?? null;
  }

  /**
   * Starts dragging the hovered block: its snap targets are shown on its
   * page, and a float's placements where it, or an element around it, is
   * one. Where the point given is on an image's or a drawing's resize
   * grip, that is resized instead.
   */
  async startDrag(at?: { page: number; x: number; y: number }): Promise<boolean> {
    const hovered = this.hovered;
    if (!hovered) return false;
    this.snap = null;
    this.placement = null;
    const resizable = this.resizable;
    if (at && resizable && this.onResizeGrip(at.page, at.x, at.y)) {
      // The resize grip needs no drag grip of the block's.
      this.dragged = hovered.element;
      this.draggedRef = resizable.ref;
      this.resizing = { ...resizable, width: resizable.box.width };
      this.onChange();
      return true;
    }
    const edge = at ? this.onColumnEdge(at.page, at.x, at.y) : null;
    if (at && edge !== null && this.columns) {
      // An edge between two columns: dragged sideways, the block stays.
      const table = this.columns.table;
      this.dragged = hovered.element;
      this.draggedRef = table.grid;
      this.columnDrag = { page: at.page, table, edge, x: table.edges[edge]! };
      this.onChange();
      return true;
    }
    const grip = this.grip(hovered.page);
    if (!grip) return false;
    this.draggedRef = grip.span;
    this.dragged = hovered.element;
    // Only where the core answered the page's margin column: a core
    // without margin notes drags the note as any block or float.
    const note = this.note;
    if (note && note.page === hovered.page && this.margins.get(note.page)?.rect) {
      // A margin note: dragged onto the body, anchored where it lands; a
      // block inside it also moves among its blocks while in the margin.
      this.noteRef = note.ref;
      this.noting = true;
      // No float placements: a float around the block is the note itself
      // or inside it, and the note's own move is its anchoring.
      this.float = null;
      this.placement = null;
      this.blockSnaps = !note.own;
      this.overlays.clear();
      if (this.blockSnaps) await this.showTargets(hovered.page);
      else this.onChange();
      return true;
    }
    const float = this.float;
    if (float) this.draggedRef = float.ref;
    if (float && !float.own) {
      // A float around the block: only its placements, no block's snaps.
      this.blockSnaps = false;
      this.overlays.clear();
      this.onChange();
      return true;
    }
    this.blockSnaps = true;
    await this.showTargets(hovered.page);
    return true;
  }

  /** The pointer moved to a point of page `page` while dragging: the nearest snap target there is chosen. */
  async drag(page: number, x: number, y: number): Promise<void> {
    if (this.dragged === null) return;
    if (this.noting) {
      const seq = ++this.noteSeq;
      if (this.inMargin(page, x, y)) {
        // In the margin: no anchor; a block inside the note snaps among
        // its blocks.
        const had = this.noteTarget !== null;
        this.noteTarget = null;
        if (!this.blockSnaps) {
          if (had) this.onChange();
          return;
        }
      } else {
        let caret: NoteCaret | null = null;
        try {
          caret = (await this.core.noteAnchor?.(page, x, y, this.noteRef ?? undefined)) ?? null;
        } catch {
          caret = null;
        }
        if (seq !== this.noteSeq || !this.noting) return;
        this.noteTarget = caret ? { page, x, y, caret } : null;
        this.snap = null;
        this.placement = null;
        this.onChange();
        return;
      }
    }
    const column = this.columnDrag;
    if (column) {
      if (page !== column.page) return;
      const edges = column.table.edges;
      column.x = Math.min(Math.max(x, edges[column.edge - 1]! + MIN_COLUMN), edges[column.edge + 1]! - MIN_COLUMN);
      this.onChange();
      return;
    }
    const resizing = this.resizing;
    if (resizing) {
      if (page !== resizing.page) return;
      resizing.width = Math.max(12, x - resizing.box.x);
      this.onChange();
      return;
    }
    if (this.blockSnaps && !this.overlays.has(page)) await this.showTargets(page);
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
    // A float's placements: the nearest, where it is nearer than the
    // nearest block snap (an area holding the pointer is 4 points away,
    // so that a line on its edge is chosen there).
    let placement: FloatTarget | null = null;
    const float = this.float;
    if (float && float.page === page) {
      for (const t of float.targets) {
        // An area yields to a line within a few points of the pointer.
        const d = distanceTo(t, x, y) + (t.height > 0 ? 4 : 0);
        if (d < distance) {
          distance = d;
          placement = t;
        }
      }
    }
    const was = this.snap?.mark;
    const wasPlacement = this.placement?.target;
    this.snap = best && !placement ? { page, mark: best } : null;
    this.placement = placement ? { page, target: placement } : null;
    if (was !== this.snap?.mark || wasPlacement !== placement) this.onChange();
  }

  /**
   * Drops the dragged block on the chosen snap target: the core's move, as
   * one undo step. Resolves with whether the source changed.
   */
  async drop(): Promise<boolean> {
    const dragged = this.draggedRef;
    const snap = this.snap;
    const placement = this.placement;
    const resizing = this.resizing;
    const noteRef = this.noteRef;
    const noteTarget = this.noteTarget;
    const column = this.columnDrag;
    this.cancel();
    if (dragged === null) return false;
    if (column) {
      if (Math.abs(column.x - column.table.edges[column.edge]!) < 1 || !this.core.resizeColumn) return false;
      const core = this.core;
      return this.change(RESIZE_COLUMN_LABEL, () => core.resizeColumn!(column.table.grid, column.page, column.edge, column.x));
    }
    if (noteTarget && noteRef) {
      if (!this.core.moveNote) return false;
      const core = this.core;
      const event = await this.session.editFrom(MOVE_NOTE_LABEL, async () => {
        try {
          return (await core.moveNote!(noteRef, noteTarget.page, noteTarget.x, noteTarget.y)) ?? null;
        } catch {
          return null;
        }
      });
      return event !== null && event.changes.length > 0;
    }
    if (resizing) {
      if (Math.abs(resizing.width - resizing.box.width) < 1 || !this.core.resizeObject) return false;
      const core = this.core;
      return this.change(RESIZE_LABEL, () => core.resizeObject!(resizing.ref, resizing.page, resizing.width));
    }
    if (placement) {
      if (!this.core.formatFloat) return false;
      const core = this.core;
      return this.change(PLACE_LABEL, () => core.formatFloat!(dragged, placement.target.set));
    }
    if (!snap || !this.core.dropBlock) return false;
    const core = this.core;
    // Asked for in the session's queue, after any typing still waiting, so
    // that its offsets are of the text the move is made on; pages laid out
    // before such typing are refused, and the drop does nothing.
    const event = await this.session.editFrom(MOVE_LABEL, async () => {
      try {
        return (await core.dropBlock!(dragged, snap.mark.span)) ?? null;
      } catch {
        return null;
      }
    });
    return event !== null && event.changes.length > 0;
  }

  /** Makes a float's style change in the session's queue; whether the source changed. */
  private async change(label: string, ask: () => StyleChange | Promise<StyleChange>): Promise<boolean> {
    const events = await this.session.changeFrom(label, async () => {
      try {
        return await ask();
      } catch {
        return null;
      }
    });
    return events.some((e) => e.changes.length > 0);
  }

  /** Stops dragging without a drop. */
  cancel(): void {
    this.dragged = null;
    this.draggedRef = null;
    this.placement = null;
    this.resizing = null;
    this.columnDrag = null;
    this.snap = null;
    this.noting = false;
    this.noteRef = null;
    this.noteTarget = null;
    this.noteSeq++;
    this.clear();
  }

  /**
   * Whether a point of page `page` is in its margin column, as far as the
   * column is known (it is asked for as the pointer first moves over the
   * page): where `<folio-editor>` makes a click there add a note.
   */
  inMargin(page: number, x: number, y: number): boolean {
    const known = this.margins.get(page);
    const rect = known && known.list === this.session.view().lists[page] ? known.rect : null;
    return rect !== null && inside(rect, x, y, 0);
  }

  /**
   * Adds an empty sidenote anchored at the end of the body line beside a
   * click at a point of page `page`'s margin column, as one undo step, and
   * puts the caret in it. Resolves with whether the source changed.
   */
  async addNote(page: number, x: number, y: number): Promise<boolean> {
    const core = this.core;
    // One note at a time: a second click before the first is made adds none.
    if (!core.addNote || this.adding) return false;
    this.adding = true;
    try {
      return await this.addNoteAt(core, page, x, y);
    } finally {
      this.adding = false;
    }
  }

  private async addNoteAt(core: EditorCore, page: number, x: number, y: number): Promise<boolean> {
    let at: { path: string; offset: number } | null = null;
    const event = await this.session.editFrom(ADD_NOTE_LABEL, async () => {
      try {
        const made = (await core.addNote!(page, x, y, "sidenote")) ?? null;
        const op = made?.ops[0];
        if (made && op?.op === "insertElement") at = { path: made.path, offset: op.at };
        return made;
      } catch {
        return null;
      }
    });
    if (event === null || event.changes.length === 0) return false;
    const placed = at as { path: string; offset: number } | null;
    if (placed) {
      // Inside its brackets: `#sidenote[` is ASCII, a byte a character.
      const head = "#sidenote[";
      const inside = (writtenAt(event.changes, head) ?? placed.offset) + head.length;
      await this.session.select(placed.path, inside, inside);
    }
    return true;
  }

  /**
   * The margin notes on the pages shown, by their instances (#1614), asked
   * for once per layout: an answer that lists none, as before the core has
   * pages, is asked for again.
   */
  private async notesShown(): Promise<ReadonlySet<string>> {
    const lists = this.session.view().lists;
    if (this.noted?.lists === lists) return this.noted.notes;
    let listed: string[];
    try {
      listed = (await this.core.marginNotes?.()) ?? [];
    } catch {
      listed = [];
    }
    const notes = new Set(listed);
    if (notes.size > 0) this.noted = { lists, notes };
    return notes;
  }

  /** Asks for page `page`'s margin column where it is not known for the list shown. */
  private async marginOf(page: number): Promise<void> {
    const list = this.session.view().lists[page];
    const known = this.margins.get(page);
    if (!this.core.marginColumn || !list || known?.list === list) return;
    this.margins.set(page, { list, rect: null });
    let rect: NoteRect | null = null;
    try {
      rect = (await this.core.marginColumn(page)) ?? null;
    } catch {
      rect = null;
    }
    if (this.margins.get(page)?.list === list) this.margins.set(page, { list, rect });
  }

  /** Takes every handle away, as when the pointer leaves the pages or they change. */
  clear(): void {
    this.seq++;
    const had = this.hovered !== null || this.overlays.size > 0;
    this.hovered = null;
    this.float = null;
    this.resizable = null;
    this.note = null;
    this.columns = null;
    this.overlays.clear();
    if (had) this.onChange();
  }

  /** The marks to draw over page `page`: the handles', with the chosen snap target last. */
  marks(page: number): Mark[] {
    const marks = (this.overlays.get(page)?.marks ?? []).filter((m) =>
      this.dragged === null || m.kind !== "handle" || m.handle !== "snap" || m === this.snap?.mark);
    const mark = (kind: SnapMark["handle"], rect: Rect, span: InstanceRef, element: string): Mark =>
      ({ kind: "handle", handle: kind, rect, span, element });
    const column = this.columnDrag;
    if (column && column.page === page) {
      // The edge where a drop would put it, as tall as the grid on the page.
      const t = column.table;
      marks.push(mark("snap", { x: column.x, y: t.y, width: 0, height: t.height }, t.grid, "column"));
      return marks;
    }
    const resizing = this.resizing;
    if (resizing && resizing.page === page) {
      marks.push(mark("block", { ...resizing.box, width: resizing.width }, resizing.ref, "width"));
      return marks;
    }
    const target = this.noteTarget;
    if (this.noting && target && target.page === page && this.draggedRef) {
      // The anchor a drop would take, a line as tall as its caret.
      const c = target.caret;
      marks.push(mark("snap", { x: c.x, y: c.y, width: 0, height: c.height }, this.draggedRef, "anchor"));
      return marks;
    }
    const float = this.float;
    if (float && float.page === page && this.dragged !== null) {
      // The float's placements, dashed; the chosen one outlined and named.
      for (const t of float.targets) {
        const rect = { x: t.x, y: t.y, width: t.width, height: t.height };
        const chosen = this.placement?.target === t;
        if (t.height === 0) {
          if (chosen) marks.push(mark("snap", rect, float.ref, describe(t)));
        } else {
          marks.push(mark(chosen ? "block" : "breadcrumb", rect, float.ref, describe(t)));
        }
      }
    }
    const r = this.resizable;
    if (r && r.page === page && this.dragged === null) marks.push(mark("snap", resizeRect(r.box), r.ref, "width"));
    const columns = this.columns;
    if (columns && columns.page === page && this.dragged === null) {
      // A grip on each edge between two columns, at the grid's top.
      const t = columns.table;
      for (const e of t.edges.slice(1, -1)) marks.push(mark("snap", { x: e - 3, y: t.y - 3, width: 6, height: 6 }, t.grid, "column"));
    }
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
      return message.kind === "overlay" ? gripsBeside(message.overlay, page, this.session.caretMap) : null;
    } catch {
      return null;
    }
  }
}

/** The grip @folio/viewer draws for a drag handle's box: a bar left of its middle. */
export function gripRect(r: Rect): Rect {
  const GRIP = 6; // As `drawOverlay` and `folio_render::overlay` draw it.
  const height = Math.min(r.height, 2 * GRIP);
  return { x: r.x - GRIP - 2, y: r.y + Math.max(0, r.height - 2 * GRIP) / 2, width: GRIP, height };
}

/**
 * The overlay without the grips of formulas that would stand on text or on
 * their own element: that of an inline one stands on the word before it, and as it
 * has a box for each piece a line may break at, the grip of `b` in
 * `a + b` stands on its plus. Each would take the presses made there.
 */
function gripsBeside(overlay: Overlay, page: number, map: CaretMap): Overlay {
  const own = overlay.marks.filter((m): m is SnapMark => m.kind === "handle" && m.handle === "block");
  const overlap = (a: Rect, b: Rect) => a.x < b.x + b.width && a.x + a.width > b.x && a.y < b.y + b.height && a.y + a.height > b.y;
  const covers = (g: Rect, m: SnapMark, r: SnapMark) => m.span.source === r.span.source && m.span.instance === r.span.instance
    && overlap(g, r.rect);
  const lines = map.linesOn(page);
  return { marks: overlay.marks.filter((m) => {
    if (m.kind !== "handle" || m.handle !== "drag") return true;
    const grip = gripRect(m.rect);
    return !own.some((r) => covers(grip, m, r)) && !(m.element === "math" && lines.some((l) => overlap(grip, l)));
  }) };
}

/** The elements that read `width`, which a resize grip widens. */
const RESIZABLE = new Set(["image", "draw"]);

/** The resize grip of a box: a square at the middle of its right edge. */
export function resizeRect(box: Rect): Rect {
  const SIZE = 6;
  return { x: box.x + box.width - SIZE / 2, y: box.y + box.height / 2 - SIZE / 2, width: SIZE, height: SIZE };
}

/** How a float target reads beside its mark: the declarations it sets. */
export function describe(target: FloatTarget): string {
  return target.set.map(([p, v]) => `${p}: ${v ?? "auto"}`).join("; ");
}

function union(rects: Rect[]): Rect {
  const x = Math.min(...rects.map((r) => r.x));
  const y = Math.min(...rects.map((r) => r.y));
  const right = Math.max(...rects.map((r) => r.x + r.width));
  const bottom = Math.max(...rects.map((r) => r.y + r.height));
  return { x, y, width: right - x, height: bottom - y };
}

function distanceTo(t: FloatTarget, x: number, y: number): number {
  const dx = x < t.x ? t.x - x : x > t.x + t.width ? x - t.x - t.width : 0;
  const dy = y < t.y ? t.y - y : y > t.y + t.height ? y - t.y - t.height : 0;
  return Math.hypot(dx, dy);
}

function inside(rect: Rect, x: number, y: number, slop: number): boolean {
  return x >= rect.x - slop && x <= rect.x + rect.width + slop && y >= rect.y - slop && y <= rect.y + rect.height + slop;
}
