// The graphic editor's headless model (SPEC §9.6, §12.4, #156): a drawing
// read from the core, a part selected by a click with the rule that
// styles it, and drags written back to the source: a point or an arrow's
// end as new coordinates, a primitive dragged whole as all its points
// moved, a label dragged along its line as a `label-position` override
// (an id rule of the overrides sheet in strict mode), each drag one undo
// step, snapped to the drawing's grid. A front end draws the parts'
// outlines, points and the selection from `state` and feeds pointer
// events in page points.

import type { GraphicCore } from "./core.ts";
import { fromPage, holds, partAt, pointAt, snap } from "./geometry.ts";
import type { EditEvent, Graphic, PagePoint, Replacement } from "./types.ts";

/** What a drag holds. */
export type Drag =
  | { kind: "point"; part: number; point: number; at: [number, number] }
  | { kind: "move"; part: number; from: [number, number]; moved: [number, number] }
  | { kind: "label"; part: number; from: PagePoint; to: PagePoint };

/** What the editor shows. */
export interface GraphicEditorState {
  graphic: Graphic | null;
  selected: number | null;
  drag: Drag | null;
}

/** Options of the editor. */
export interface GraphicEditorOptions {
  /** How near a part's line a click selects it, in points. */
  tolerance?: number;
  /** How near a point a press drags it, in points. */
  handleRadius?: number;
}

/** The graphic editor of one drawing at a time in one buffer. */
export class GraphicEditor {
  #core: GraphicCore;
  #path: string;
  #at = 0;
  #graphic: Graphic | null = null;
  #selected: number | null = null;
  #drag: Drag | null = null;
  /** The drawing as the drag found it: its mapping to the page holds while the drag lasts, as layout may move the drawing on the page as it grows. */
  #frozen: Graphic | null = null;
  /** The undo group of the drag going on; the base is random, as the core's undo groups are shared by every editor of a buffer. */
  #group = Math.floor(Math.random() * 2 ** 40) * 1024;
  /** Edits run one after another, each reading the drawing the one before left. */
  #queue: Promise<void> = Promise.resolve();
  /** Counts pointer moves: a move waiting behind a later one is left to it. */
  #moves = 0;
  #tolerance: number;
  #radius: number;
  #listeners = new Set<(state: GraphicEditorState) => void>();
  /** Every editing event the editor's edits made, in order, for views that follow the text. */
  readonly events: EditEvent[] = [];
  /** The events of `events`, which `sourceChanged` has already followed. */
  #own = new WeakSet<EditEvent>();

  constructor(core: GraphicCore, path: string, options: GraphicEditorOptions = {}) {
    this.#core = core;
    this.#path = path;
    this.#tolerance = options.tolerance ?? 3;
    this.#radius = options.handleRadius ?? 5;
  }

  get state(): GraphicEditorState {
    return { graphic: this.#graphic, selected: this.#selected, drag: this.#drag };
  }

  /** Calls `listener` with the state after each change; answers a function that stops it. */
  subscribe(listener: (state: GraphicEditorState) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  #emit() {
    const state = this.state;
    for (const l of this.#listeners) l(state);
  }

  /** Opens the drawing written around byte `at`. Whether there is one. */
  async open(at: number): Promise<boolean> {
    this.#at = at;
    this.#graphic = await this.#core.graphic(this.#path, at);
    if (this.#graphic) this.#at = this.#graphic.call.start + 1;
    this.#selected = null;
    this.#drag = null;
    this.#emit();
    return this.#graphic !== null;
  }

  /**
   * Follows an edit of the buffer made elsewhere (the source pane, another
   * editor): the drawing's place moves with the text before it. A host
   * passes every editing event of the buffer; the editor's own, which it
   * has followed already, are left alone.
   */
  sourceChanged(event: EditEvent) {
    if (event.path !== this.#path || this.#own.has(event)) return;
    this.#at = mapOffset(this.#at, event.changes);
  }

  /** Reads the drawing again after the source changed, where `sourceChanged` has followed it. */
  async refresh(): Promise<void> {
    this.#graphic = await this.#core.graphic(this.#path, this.#at);
    if (this.#graphic) this.#at = this.#graphic.call.start + 1;
    if (this.#selected !== null && !this.#graphic?.parts[this.#selected]) this.#selected = null;
    this.#emit();
  }

  /** Selects a part, or none. */
  select(part: number | null) {
    this.#selected = part !== null && this.#graphic?.parts[part] ? part : null;
    this.#emit();
  }

  /**
   * A press at `point` on page `page`: on a draggable point of the
   * selected part (else of any part), a point drag; in a part's label
   * box, a label drag (a free label's point is dragged instead); on a
   * part, it is selected, and a part that moves whole starts a move.
   * Answers what the press holds, or null where it hit no part, which
   * clears the selection.
   */
  pointerDown(page: number, point: PagePoint): Drag | null {
    const g = this.#graphic;
    if (!g || page !== g.page) return null;
    const order = [...(this.#selected !== null ? [this.#selected] : []), ...g.parts.keys()];
    for (const index of order) {
      const p = pointAt(g.parts[index]!, point, this.#radius);
      if (p !== null) return this.#start(index, { kind: "point", part: index, point: p, at: g.parts[index]!.points[p]!.at });
    }
    let labelled = -1;
    g.parts.forEach((part, i) => {
      if (part.labelBox !== null && holds(part.labelBox, point)) labelled = i;
    });
    if (labelled >= 0) {
      const part = g.parts[labelled]!;
      if (part.element === "label" && part.points[0]?.draggable) {
        return this.#start(labelled, { kind: "point", part: labelled, point: 0, at: part.points[0].at });
      }
      if (["arrow", "path", "axis"].includes(part.element) && part.call) {
        return this.#start(labelled, { kind: "label", part: labelled, from: point, to: point });
      }
    }
    const hit = partAt(g, point, this.#tolerance);
    this.select(hit);
    if (hit === null || !g.parts[hit]!.movable) return null;
    const from = snap(g, fromPage(g, point));
    return this.#start(hit, { kind: "move", part: hit, from, moved: [0, 0] });
  }

  #start(part: number, drag: Drag): Drag {
    this.#group += 1;
    this.#frozen = this.#graphic;
    this.#selected = part;
    this.#drag = drag;
    this.#emit();
    return drag;
  }

  /** The pointer moved while pressed: points and moves are written as it goes, snapped; a label waits for release. Moves are written in order, a move overtaken by a later one before its turn left out. */
  pointerMove(point: PagePoint): Promise<void> {
    const move = ++this.#moves;
    return this.#run(() => (move === this.#moves ? this.#move(point) : Promise.resolve()));
  }

  async #move(point: PagePoint): Promise<void> {
    const g = this.#graphic;
    const frozen = this.#frozen ?? g;
    const drag = this.#drag;
    if (!g || !frozen || !drag) return;
    const at = snap(frozen, fromPage(frozen, point));
    if (drag.kind === "label") {
      this.#drag = { ...drag, to: point };
      this.#emit();
      return;
    }
    let next: Drag;
    if (drag.kind === "point") {
      if (at[0] === drag.at[0] && at[1] === drag.at[1]) return;
      const target = g.parts[drag.part]?.points[drag.point];
      if (!target) return;
      await this.#edit("Drag point", { op: "setPoint", point: target.range, x: at[0], y: at[1] });
      next = { ...drag, at };
    } else {
      const dx = round(at[0] - drag.from[0] - drag.moved[0]);
      const dy = round(at[1] - drag.from[1] - drag.moved[1]);
      const call = g.parts[drag.part]?.call;
      if ((dx === 0 && dy === 0) || !call) return;
      await this.#edit("Move", { op: "move", call, dx, dy });
      next = { ...drag, moved: [round(drag.moved[0] + dx), round(drag.moved[1] + dy)] };
    }
    // Moves and releases run in turn, so the drag is still this one.
    if (this.#drag === drag) this.#drag = next;
    await this.refresh();
  }

  /** The pointer was released: a label drag writes its `label-position`. Runs after the moves before it. */
  pointerUp(point?: PagePoint): Promise<void> {
    return this.#run(async () => {
      const drag = this.#drag;
      const g = this.#graphic;
      this.#drag = null;
      this.#frozen = null;
      if (drag?.kind === "label" && g) {
        const to = point ?? drag.to;
        // A press on a label that did not move it only selects its part.
        if (Math.hypot(to.x - drag.from.x, to.y - drag.from.y) >= this.#tolerance) {
          const change = await this.#core.label(this.#path, this.#at, drag.part, to.x, to.y);
          // Another file first (the overrides sheet in strict mode): if the
          // host cannot edit it, the drawing's file is left as it was.
          const files = [...change.files].sort((a, b) => Number(a.path === this.#path) - Number(b.path === this.#path));
          if (files.length > 1 && this.#core.change) {
            // One undo step across the files, where the host can make one.
            for (const event of await this.#core.change("Move label", { ...change, files })) this.#record(event);
          } else {
            for (const file of files) {
              this.#record(await this.#core.editSource(file.path, "Move label", file.range, file.text, this.#group));
            }
          }
          await this.refresh();
          return;
        }
      }
      this.#emit();
    });
  }

  /** Moves the selected part one grid step per unit of `dx` and `dy`, as arrow keys do. Whether it moved. */
  nudge(dx: number, dy: number): Promise<boolean> {
    let moved = false;
    return this.#run(async () => {
      const g = this.#graphic;
      const part = this.#selected !== null ? g?.parts[this.#selected] : undefined;
      if (!g || !part?.movable || !part.call) return;
      this.#group += 1;
      await this.#edit("Move", { op: "move", call: part.call, dx: round(dx * g.grid[0]), dy: round(dy * g.grid[1]) });
      await this.refresh();
      moved = true;
    }).then(() => moved);
  }

  #run(task: () => Promise<void>): Promise<void> {
    const run = this.#queue.then(task);
    this.#queue = run.catch(() => {});
    return run;
  }

  async #edit(label: string, op: Parameters<GraphicCore["edit"]>[2]) {
    this.#record(await this.#core.edit(this.#path, label, op, this.#group));
  }

  #record(event: EditEvent) {
    if (event.path === this.#path) this.#at = mapOffset(this.#at, event.changes);
    this.#own.add(event);
    this.events.push(event);
  }
}

const round = (v: number) => Math.round(v * 10_000) / 10_000 + 0;

const encoder = new TextEncoder();
const bytes = (text: string) => encoder.encode(text).length;

/** Where byte `at` goes through an editing event's changes, each a list of replacements in the text before it, in order: a byte inside a replaced range goes to its start. */
export function mapOffset(at: number, changes: Replacement[][]): number {
  for (const edit of changes) {
    let shift = 0;
    let to = -1;
    for (const r of edit) {
      if (at >= r.end) shift += bytes(r.text) - (r.end - r.start);
      else {
        if (at > r.start) to = r.start + shift;
        break;
      }
    }
    at = to >= 0 ? to : at + shift;
  }
  return at;
}
