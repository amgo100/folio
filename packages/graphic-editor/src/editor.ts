// The graphic editor's headless model (SPEC §9.6, §12.4, #156): a drawing
// read from the core, a part selected by a click with the rule that
// styles it, and drags written back to the source: a point or an arrow's
// end as new coordinates, a primitive dragged whole as all its points
// moved, a label dragged along its line as a `label-position` override
// (an id rule of the overrides sheet in strict mode), each drag one undo
// step, snapped to the drawing's grid. A tool other than `select` draws
// a new primitive: a rectangle, circle or arrow dragged from corner to
// corner, centre to edge or tail to head (a click makes one of a set
// size), a path clicked point by point and finished by `finish`, a label
// placed by a click; the selected part is taken away by `remove`. The
// drawing's own centre and baseline (SPEC §7.1) are dragged by their marks,
// or placed anywhere by the tools `center` and `baseline`. A
// front end draws the parts' outlines, points, the selection and the
// draft from `state` and feeds pointer events in page points.

import type { GraphicCore } from "./core.ts";
import { fromPage, holds, ownAt, partAt, pointAt, snap } from "./geometry.ts";
import type { EditEvent, Graphic, NewPrimitive, PagePoint, Replacement } from "./types.ts";

/** What a press does: select and drag, or draw a new primitive. */
export type Tool = "select" | "rect" | "circle" | "path" | "arrow" | "label" | "center" | "baseline";

/** A primitive being drawn, its points in the drawing's units: the last follows the pointer. */
export interface Draft {
  kind: Exclude<Tool, "select" | "center" | "baseline">;
  points: [number, number][];
}

/** What a drag holds. */
export type Drag =
  | { kind: "point"; part: number; point: number; at: [number, number] }
  | { kind: "move"; part: number; from: [number, number]; moved: [number, number] }
  | { kind: "label"; part: number; from: PagePoint; to: PagePoint }
  | { kind: "create" }
  /** The drawing's own centre or baseline, pressed at `from`; `at` null until one a tool places is written, `moved` once a drag wrote it. */
  | { kind: "own"; own: "center" | "baseline"; from: PagePoint; at: [number, number] | null; moved?: boolean };

/** What the editor shows. */
export interface GraphicEditorState {
  graphic: Graphic | null;
  selected: number | null;
  drag: Drag | null;
  /** What a press does. */
  tool: Tool;
  /** The primitive being drawn, or null. */
  draft: Draft | null;
  /** Whether a part drawn is still being written, while presses do nothing. */
  adding: boolean;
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
  #tool: Tool = "select";
  #draft: Draft | null = null;
  /** Primitives released but not yet written. */
  #adding = 0;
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
    return { graphic: this.#graphic, selected: this.#selected, drag: this.#drag, tool: this.#tool, draft: this.#draft, adding: this.#adding > 0 };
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
    this.#draft = null;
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
    // A press while a new part is still being written (the second click of
    // a double click) does nothing: the drawing is about to change.
    if (this.#adding > 0) return null;
    if (this.#tool !== "select") {
      // A drawing a function, loop or `#let` makes takes no new part.
      if (g.extendable === false) return null;
      if (this.#tool === "center" || this.#tool === "baseline") {
        const own = this.#tool;
        this.#tool = "select";
        return this.#start(null, { kind: "own", own, from: point, at: null });
      }
      const at = snap(g, fromPage(g, point));
      if (this.#tool === "path" && this.#draft) {
        // A path's next point, and a new one to follow the pointer.
        const points = this.#draft.points;
        const last = points[points.length - 2];
        if (!last || last[0] !== at[0] || last[1] !== at[1]) points.splice(points.length - 1, 1, at, at);
      } else {
        this.#draft = { kind: this.#tool, points: this.#tool === "label" ? [at] : [at, at] };
      }
      this.#frozen = g;
      this.#drag = { kind: "create" };
      this.#emit();
      return this.#drag;
    }
    // The marks that show go first: the selected part's points, then the
    // drawing's own centre and baseline.
    const chosen = this.#selected !== null ? g.parts[this.#selected] : undefined;
    if (!chosen || pointAt(chosen, point, this.#radius) === null) {
      const own = this.#ownAt(g, point);
      if (own) return this.#start(null, { kind: "own", own, from: point, at: g[own]!.at });
    }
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

  /**
   * The own point of the drawing a press takes. A centre its call does not
   * give leaves the press to a part under it: the tool `center` places it
   * anywhere.
   */
  #ownAt(g: Graphic, point: PagePoint): "center" | "baseline" | null {
    const part = () => partAt(g, point, this.#tolerance) !== null
      || g.parts.some((p) => pointAt(p, point, this.#radius) !== null || (p.labelBox !== null && holds(p.labelBox, point)));
    const own = ownAt(g, point, this.#radius);
    if (own !== "center" || g.center?.written || !part()) return own;
    const { center: _, ...rest } = g;
    return ownAt(rest, point, this.#radius);
  }

  #start(part: number | null, drag: Drag): Drag {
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
    if (drag.kind === "create") {
      this.#follow(at);
      return;
    }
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
    } else if (drag.kind === "own") {
      // A press that hardly moves writes nothing, on the grid or off it.
      // A baseline moves only up and down.
      const across = drag.own === "center" ? point.x - drag.from.x : 0;
      const still = Math.hypot(across, point.y - drag.from.y) < this.#tolerance;
      if (still && drag.at !== null && !drag.moved) return;
      const same = drag.own === "center" ? at[0] === drag.at?.[0] && at[1] === drag.at[1] : at[1] === drag.at?.[1];
      if (same) return;
      // Where the drawing is now, as for a new part.
      const draw = { start: this.#at, end: this.#at };
      await (drag.own === "center"
        ? this.#edit("Move centre", { op: "setCenter", draw, x: at[0], y: at[1] })
        : this.#edit("Move baseline", { op: "setBaseline", draw, y: at[1] }));
      next = { ...drag, at, moved: true };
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

  /**
   * The pointer moved with no button pressed: a path's last point follows
   * it, so that the segment it would add shows.
   */
  hover(point: PagePoint): void {
    const g = this.#graphic;
    if (!g || this.#draft?.kind !== "path" || this.#drag) return;
    this.#follow(snap(g, fromPage(g, point)));
  }

  #follow(at: [number, number]) {
    const draft = this.#draft;
    if (!draft || draft.kind === "label") return;
    const last = draft.points[draft.points.length - 1]!;
    if (last[0] === at[0] && last[1] === at[1]) return;
    draft.points[draft.points.length - 1] = at;
    this.#emit();
  }

  /** The pointer was released: a label drag writes its `label-position`; a rectangle, circle, arrow or label being drawn is added. Runs after the moves before it. */
  pointerUp(point?: PagePoint): Promise<void> {
    // A primitive drawn is written once: the tool goes back to `select` at
    // once, so a second press before the core answers (a double click)
    // draws nothing more.
    const places = this.#drag?.kind === "own" && this.#drag.at === null;
    const adds = places || (this.#drag?.kind === "create" && this.#draft !== null && this.#draft.kind !== "path");
    if (adds) {
      this.#tool = "select";
      this.#adding += 1;
    }
    return this.#run(async () => {
      // One a tool places stands where the button is released, moved or not.
      if (this.#drag?.kind === "own" && this.#drag.at === null && point) {
        try {
          await this.#move(point);
        } catch (e) {
          // Refused: the press ends all the same.
          this.#drag = null;
          this.#frozen = null;
          this.#emit();
          throw e;
        }
      }
      const drag = this.#drag;
      const g = this.#graphic;
      const frozen = this.#frozen ?? g;
      this.#drag = null;
      this.#frozen = null;
      if (drag?.kind === "create") {
        // The shape ends where the button is released, whatever moves
        // the pointer reported before.
        if (point && frozen && this.#draft && this.#draft.kind !== "path") this.#follow(snap(frozen, fromPage(frozen, point)));
        const draft = this.#draft;
        if (draft && draft.kind !== "path") {
          this.#draft = null;
          await this.#add(primitiveOf(draft));
        } else this.#emit();
        return;
      }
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
    }).finally(() => {
      if (adds) this.#adding -= 1;
    });
  }

  /** Chooses what a press does; a primitive being drawn is dropped. */
  setTool(tool: Tool) {
    // A drawing a function, loop or `#let` makes takes no new part.
    if (tool !== "select" && this.#graphic?.extendable === false) return;
    // Nor is a centre or baseline written as an expression placed.
    if ((tool === "center" || tool === "baseline") && !this.#graphic?.[tool]?.draggable) return;
    this.#tool = tool;
    this.#draft = null;
    // Delete takes the part selected, which drawing leaves none.
    if (tool !== "select") this.#selected = null;
    this.#emit();
  }

  /** Drops the primitive being drawn, as Escape does. Whether there was one. */
  cancel(): boolean {
    const had = this.#draft !== null;
    this.#draft = null;
    this.#drag = null;
    this.#frozen = null;
    if (had) this.#emit();
    return had;
  }

  /**
   * Adds the path being drawn, through the points clicked (the one that
   * follows the pointer left out), as a double click or Enter does.
   * Whether it was added: a path needs two points.
   */
  finish(): Promise<boolean> {
    let added = false;
    const adds = this.#draft?.kind === "path";
    if (adds) {
      this.#tool = "select";
      this.#adding += 1;
    }
    return this.#run(async () => {
      const draft = this.#draft;
      if (draft?.kind !== "path") return;
      const points = draft.points.slice(0, -1).filter((p, i, all) => i === 0 || p[0] !== all[i - 1]![0] || p[1] !== all[i - 1]![1]);
      this.#draft = null;
      if (points.length < 2) {
        // Nothing was drawn: the path tool stays.
        if (adds && this.#tool === "select") this.#tool = "path";
        this.#emit();
        return;
      }
      await this.#add({ kind: "path", points });
      added = true;
    }).finally(() => {
      if (adds) this.#adding -= 1;
    }).then(() => added);
  }

  /** Takes the selected part away, as Delete does. Whether it was. */
  remove(): Promise<boolean> {
    let removed = false;
    return this.#run(async () => {
      const g = this.#graphic;
      const part = this.#selected !== null ? g?.parts[this.#selected] : undefined;
      // Not while a part is being drawn.
      if (this.#draft || !part?.call || part.deletable === false) return;
      this.#group += 1;
      await this.#edit("Delete " + part.element, { op: "delete", call: part.call });
      this.#selected = null;
      await this.refresh();
      removed = true;
    }).then(() => removed);
  }

  /** Writes a new primitive and selects it; the tool goes back to `select`. */
  async #add(primitive: NewPrimitive) {
    const g = this.#graphic;
    if (!g) return;
    this.#group += 1;
    const event = await this.#core.edit(this.#path, "Add " + (primitive.kind === "rect" || primitive.kind === "circle" ? "shape" : primitive.kind),
      // Where the drawing is now: its place follows edits made elsewhere,
      // while its call's bytes are those of the last refresh.
      { op: "add", draw: { start: this.#at, end: this.#at }, primitive }, this.#group);
    this.#record(event);
    this.#tool = "select";
    await this.refresh();
    // The part whose call the edit wrote.
    const written = event.changes.flat()[0];
    if (written && this.#graphic) {
      const end = written.start + bytes(written.text);
      const index = this.#graphic.parts.findIndex((p) => p.call !== null && p.call.start >= written.start && p.call.end <= end);
      this.select(index >= 0 ? index : null);
    }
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

/** The primitive a draft makes: dragged from one point to another, or, where the two are the same, of a set size. */
export function primitiveOf(draft: Draft): NewPrimitive {
  const [a, b = a] = draft.points as [[number, number], [number, number]?];
  const same = a[0] === b[0] && a[1] === b[1];
  switch (draft.kind) {
    case "rect":
      return { kind: "rect", from: a, to: same ? [round(a[0] + 2), round(a[1] + 1)] : b };
    case "circle":
      return { kind: "circle", centre: a, radius: same ? 1 : round(Math.hypot(b[0] - a[0], b[1] - a[1])) || 1 };
    case "arrow":
      return { kind: "arrow", from: a, to: same ? [round(a[0] + 2), a[1]] : b };
    case "label":
      return { kind: "label", at: a, text: "Label" };
    case "path":
      return { kind: "path", points: draft.points };
  }
}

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
