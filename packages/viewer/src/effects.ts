// The effects of step changes and slide transitions (SPEC §10.2, §11.4,
// #1302), played alike by `folio present`'s views and @folio/present's
// `<folio-slide>` (#2119): when a view moves forward one step on a slide,
// the elements that come into view play their control's `entrance`, those
// that leave it its `exit`, and an `#alert` that starts its
// `emphasis-effect`; when it moves forward to the next slide, that slide's
// `transition` plays. The view decides which moves play and draws the new
// place on its page as it always does; an `EffectPlayer` draws over it, on
// a canvas of its own, and uncovers it when the effects end.
//
// The frames are made from the list of the place before and the list of
// the new one: what is the same in both, and what changes without an
// effect, as one picture drawn once, and what each effect moves as a
// picture of its own, drawn with its opacity, clip, offset or scale at each
// frame. Both follow the page as it is shown, whose dynamic elements and
// animations go on. The core says which controls hold what each item of a list draws
// (`SlideEffects.holders`); an item plays the effect of the nearest of them
// whose state the step changes. Text after a `#pause` in a paragraph is
// held by no control: what a run of glyphs gains after the glyphs it had
// plays the entrance of the pause that the step reaches.
//
// Under `prefers-reduced-motion: reduce`, an effect that moves (wipe,
// fly-in, zoom) fades instead, and growing and pulsing are left out.

import { type AnyCanvas, context, type Context2D, createCanvas, css } from "./canvas.js";
import { drawItems, drawState, type Resources } from "./draw.js";
import { MAX_CANVAS_PIXELS } from "./page.js";
import { contentHash, type DisplayList, type GlyphsItem, type Item, type Point } from "./wire.js";

/**
 * An effect: its name, its arguments (keywords and strings as text, others
 * `null`), and how long it takes in milliseconds, where given.
 */
export interface NamedEffect { name: string; args: (string | null)[]; ms: number | null }

/** A step control of a slide. */
export interface StepControl {
  /** `pause`, `paused`, `only`, `uncover`, `steps`, `alert` or `reveal`. */
  kind: string;
  /** Its steps: ranges from a first step to a last, `null` for an open range. */
  steps: [number, number | null][];
  /** How its element appears, leaves and is emphasised. */
  entrance: NamedEffect | null;
  exit: NamedEffect | null;
  emphasis: NamedEffect | null;
}

/** What holds an item: the index of its chain, or that of each glyph's of a run held differently. */
export type Held = number | number[];

/** A slide's effects, as the core gives them (`folio::live::SlideEffects`). */
export interface SlideEffects {
  /** How the slide is entered. */
  transition: NamedEffect | null;
  /** Its controls, in document order. */
  controls: StepControl[];
  /** The chains of controls `holders` names: indices in `controls`, nearest first. */
  chains: number[][];
  /** For each step, from the first, the index of its layout in `holders`. */
  layouts: number[];
  /** For each layout, each page and each item of its display list, what holds it. */
  holders: Held[][][];
}

/** A page of a step. */
export interface StepPage {
  step: number;
  /** As the core laid it out: what `holders` name the items of. */
  list: DisplayList;
  /** As the view shows it, its dynamic elements and animations where they stand, where that differs. */
  shown?: DisplayList | null | undefined;
}

/** What a player reports of the effects it plays, for tests and measurements. */
export interface EffectReport {
  /** They start, are half way, end, are stopped by the next move, or fail. */
  phase: "start" | "middle" | "end" | "stopped" | "error";
  kind: "step" | "transition";
  /** The effects, each as `role:name`. */
  effects: string[];
  /** How long their pictures took to draw, and the slowest frame, in ms. */
  setup: number;
  worst: number;
  /** How many frames were drawn after the first. */
  frames: number;
  /** Why they failed. */
  error?: string;
}

/** What a player draws with and tells. */
export interface EffectOptions {
  /** The glyphs and images of the page below; null before there are any. */
  resources: () => Resources | null;
  /** The scale the page below is drawn at, in canvas pixels per point. */
  scale: (list: DisplayList) => number;
  report?: (report: EffectReport) => void;
}

/** How long an effect without a duration takes, in ms: PowerPoint's default. */
const EFFECT_MS = 500;
// How large `grow` makes what it emphasises, as PowerPoint's Grow/Shrink
// does, and how large `pulse` makes it at its height.
const GROW = 1.5;
const PULSE = 1.1;
// The kinds of control that show what they hold on some steps only.
const SHOWING = new Set(["pause", "paused", "only", "uncover", "steps", "reveal"]);

type Role = "entrance" | "exit" | "emphasis" | "emphasis-from" | "emphasis-to" | "transition";
interface Box { x: number; y: number; w: number; h: number }
interface Effect { name: string; side: string; ms: number }
/** What one effect moves. */
interface Group extends Effect { role: Role }
/** A group's picture, its box in pixels, and for `grow` the picture grown. */
interface Picture extends Group { box: Box; picture: AnyCanvas; grown: AnyCanvas | null }
/** An item, or a part of a run, and the effect that moves it; null for what stands still. */
interface Piece { item: Item; group: Group | null }
/** What a move shows. */
interface Plan {
  size: DisplayList;
  /** The effects, in the order they are drawn. */
  groups: Group[];
  /** What the place before leaves on the page. */
  before: Piece[];
  /** The new place: the list the core laid out, and on a step the pieces of each of its items. */
  layout: DisplayList;
  pieces: Piece[][];
}
/** The pictures of a plan at one scale. */
interface Made {
  width: number; height: number; scale: number;
  base: AnyCanvas; pictures: Picture[];
  /** Whether glyphs or images were not here yet. */
  incomplete: boolean;
}
interface Playing {
  kind: "step" | "transition";
  plan: Plan;
  made: Made;
  /** What a transition that stopped other effects starts from: their last frame. */
  from: AnyCanvas | null;
  start: number; end: number;
  /** Whether the effects have ended, and what `grow` emphasised stays grown. */
  held: boolean;
  half: boolean;
  frames: number; worst: number; setup: number;
}

/** Plays the effects of a view's moves on a canvas that lies over its page. */
export class EffectPlayer {
  private playing: Playing | null = null;
  private frame = 0;
  private rebuildFrame = 0;
  private live: DisplayList | null = null;
  // The canvases the pictures are drawn on, reused from one move to the
  // next: each build hands them out again from the first.
  private readonly pool: AnyCanvas[] = [];
  private pooledNext = 0;

  /**
   * A player drawing on `canvas`, which lies exactly over the page's canvas
   * and is hidden while nothing plays.
   */
  constructor(readonly canvas: HTMLCanvasElement, private readonly options: EffectOptions) {
    canvas.hidden = true;
  }

  /** Whether effects are playing: false once they have ended, also where `grow` holds its end. */
  get running(): boolean {
    return !!this.playing && !this.playing.held;
  }

  /** Whether the player covers the page: effects play, or hold their end. */
  get covers(): boolean {
    return !!this.playing;
  }

  /**
   * Plays the change from a step of a slide to a later one, both seen on
   * page `part`; whether anything plays. What played before stops.
   */
  playStep(effects: SlideEffects, part: number, from: StepPage, to: StepPage): boolean {
    this.live = to.shown ?? to.list;
    return this.begin("step", () => stepPlan(effects, part, from, to));
  }

  /**
   * Plays the transition of a slide entered from the page `from` shows, or
   * from what the player shows over it; whether it plays.
   */
  playTransition(effects: SlideEffects, from: DisplayList, to: DisplayList): boolean {
    this.live = to;
    return this.begin("transition", () => {
      const effect = effectFrom(effects.transition);
      if (!effect) return null;
      const group: Group = { ...effect, role: "transition" };
      return {
        size: to, groups: [group], before: from.items.map((item) => ({ item, group: null })),
        layout: to, pieces: [],
      };
    });
  }

  /** Stops what plays and uncovers the page. */
  stop(): void {
    this.finish("stopped");
  }

  /**
   * The page below was drawn again, at another size or with glyphs or
   * images that arrived: the pictures are drawn again where they need it.
   */
  refresh(): void {
    const playing = this.playing;
    if (!playing) return;
    const { made } = playing;
    const size = this.sizeOf(playing.plan.size);
    if (made.incomplete || size.width !== made.width || size.height !== made.height) this.rebuildSoon();
  }

  /**
   * The list the page below shows now, which dynamic elements and
   * animations change while a step is shown: the effects play over it. A
   * view tells of each list it shows.
   */
  showing(list: DisplayList): void {
    if (this.live === list) return;
    this.live = list;
    const size = this.playing?.plan.size;
    if (!size) return;
    // A deck laid out anew on slides of another size.
    if (size.width !== list.width || size.height !== list.height) this.stop();
    else this.rebuildSoon();
  }

  private begin(kind: Playing["kind"], plan: () => Plan | null): boolean {
    const t0 = performance.now();
    let from: AnyCanvas | null = null;
    this.pooledNext = 0;
    if (this.playing && kind === "transition") from = this.snapshot();
    this.finish("stopped");
    try {
      const planned = plan();
      if (!planned?.groups.length || !this.options.resources()) return false;
      const made = this.build(planned, false, from);
      const playing: Playing = {
        kind, plan: planned, made, from, start: performance.now(),
        end: Math.max(...planned.groups.map((g) => g.ms)),
        held: false, half: false, frames: 0, worst: 0, setup: 0,
      };
      this.playing = playing;
      this.compose(0);
      this.canvas.hidden = false;
      playing.setup = performance.now() - t0;
      this.tell("start", playing);
      this.next();
      return true;
    } catch (error) {
      // An effect never stops the view from moving.
      this.fail(kind, error);
      return false;
    }
  }

  private next(): void {
    this.frame = requestAnimationFrame((now) => {
      this.frame = 0;
      this.guarded(() => this.tick(now));
    });
  }

  private tick(now: number): void {
    const playing = this.playing;
    if (!playing) return;
    const t = Math.max(0, now - playing.start);
    const t0 = performance.now();
    this.compose(Math.min(t, playing.end));
    playing.worst = Math.max(playing.worst, performance.now() - t0);
    playing.frames++;
    if (t >= playing.end) {
      if (!playing.plan.groups.some((g) => g.name === "grow")) {
        this.finish("end");
        return;
      }
      // What `grow` emphasises stays grown while the step is shown, and
      // the page around it goes on.
      playing.held = true;
      this.tell("end", playing);
      return;
    }
    if (!playing.half && t >= playing.end / 2) {
      playing.half = true;
      this.tell("middle", playing);
    }
    this.next();
  }

  private finish(phase: "end" | "stopped"): void {
    const playing = this.playing;
    if (!playing) return;
    this.clear();
    // Effects that hold their end have told of it.
    if (!playing.held) this.tell(phase, playing);
  }

  private clear(): void {
    this.playing = null;
    this.canvas.hidden = true;
    if (this.frame) cancelAnimationFrame(this.frame);
    if (this.rebuildFrame) cancelAnimationFrame(this.rebuildFrame);
    this.frame = this.rebuildFrame = 0;
  }

  private fail(kind: Playing["kind"], error: unknown): void {
    this.clear();
    const text = error instanceof Error ? error.stack ?? error.message : String(error);
    this.options.report?.({ phase: "error", kind, effects: [], setup: 0, worst: 0, frames: 0, error: text });
  }

  private guarded(run: () => void): void {
    const kind = this.playing?.kind ?? "step";
    try {
      run();
    } catch (error) {
      this.fail(kind, error);
    }
  }

  private tell(phase: EffectReport["phase"], playing: Playing): void {
    this.options.report?.({
      phase, kind: playing.kind, effects: playing.plan.groups.map((g) => `${g.role}:${g.name}`),
      setup: playing.setup, worst: playing.worst, frames: playing.frames,
    });
  }

  // ---- Pictures.

  /** Draws the pictures again in the next frame, however much arrives before it. */
  private rebuildSoon(): void {
    if (this.rebuildFrame) return;
    this.rebuildFrame = requestAnimationFrame(() => {
      this.rebuildFrame = 0;
      this.guarded(() => this.rebuild());
    });
  }

  private rebuild(): void {
    const playing = this.playing;
    if (!playing) return;
    this.pooledNext = playing.from ? 1 : 0;
    playing.made = this.build(playing.plan, playing.held, playing.from);
    this.compose(Math.min(performance.now() - playing.start, playing.end));
  }

  private sizeOf(list: DisplayList): { width: number; height: number; scale: number } {
    const area = list.width * list.height;
    const scale = Math.min(this.options.scale(list), Math.sqrt(MAX_CANVAS_PIXELS / Math.max(1, area)));
    return {
      width: Math.max(1, Math.round(list.width * scale)),
      height: Math.max(1, Math.round(list.height * scale)),
      scale,
    };
  }

  private build(plan: Plan, held: boolean, from: AnyCanvas | null): Made {
    const { base: still, moved } = itemsOf(plan, this.live, held);
    const { width, height, scale } = this.sizeOf(plan.size);
    const state = drawState();
    const layer = (items: readonly Item[], at: number, background: boolean) => {
      const canvas = this.pooled(width, height);
      const ctx = context(canvas);
      ctx.setTransform(1, 0, 0, 1, 0, 0);
      ctx.globalAlpha = 1;
      ctx.clearRect(0, 0, width, height);
      if (background) {
        ctx.fillStyle = "#fff";
        ctx.fillRect(0, 0, width, height);
      }
      const resources = this.options.resources();
      if (resources) drawItems(ctx, items, at, resources, state);
      return canvas;
    };
    const base = from ?? layer(still, scale, true);
    const pictures = [...moved].map(([group, items]): Picture => {
      const whole = group.role === "transition";
      const box = whole ? { x: 0, y: 0, w: width, h: height } : unionBox(items, scale);
      return {
        ...group, box, picture: layer(items, scale, whole),
        // Grown, it is drawn again at its size, not stretched.
        grown: group.name === "grow" ? layer(grownItems(items, box, scale), scale * GROW, false) : null,
      };
    });
    const incomplete = state.missing > 0 || state.approximate > 0 || state.waiting;
    return { width, height, scale, base, pictures, incomplete };
  }

  private pooled(width: number, height: number): AnyCanvas {
    const canvas = this.pool[this.pooledNext] ??= createCanvas(width, height);
    this.pooledNext++;
    if (canvas.width !== width) canvas.width = width;
    if (canvas.height !== height) canvas.height = height;
    return canvas;
  }

  private snapshot(): AnyCanvas {
    const copy = this.pooled(this.canvas.width, this.canvas.height);
    const ctx = context(copy);
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.globalAlpha = 1;
    ctx.drawImage(this.canvas, 0, 0);
    return copy;
  }

  /** Draws the frame at `t` milliseconds. */
  private compose(t: number): void {
    const made = this.playing?.made;
    if (!made) return;
    const { canvas } = this;
    if (canvas.width !== made.width) canvas.width = made.width;
    if (canvas.height !== made.height) canvas.height = made.height;
    const ctx = context(canvas);
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.globalAlpha = 1;
    // The frame effects before left may be of another size.
    ctx.drawImage(made.base, 0, 0, made.width, made.height);
    for (const picture of made.pictures) {
      const p = Math.max(0, Math.min(1, picture.ms > 0 ? t / picture.ms : 1));
      ctx.save();
      paintPicture(ctx, picture, p, made.width, made.height);
      ctx.restore();
    }
  }
}

// ---------------------------------------------------------------------
// Drawing a frame.

const easeOut = (p: number) => 1 - (1 - p) * (1 - p) * (1 - p);
const easeIn = (p: number) => p * p * p;
const easeInOut = (p: number) => (p < 0.5 ? 4 * p * p * p : 1 - Math.pow(-2 * p + 2, 3) / 2);

/** Draws one effect's picture at `p`, from 0 to 1, on a slide of `W` × `H` pixels. */
function paintPicture(ctx: Context2D, group: Picture, p: number, W: number, H: number): void {
  const { x, y, w, h } = group.box;
  const side = group.side;
  const entering = group.role === "entrance" || group.role === "transition";
  switch (group.name) {
    case "fade":
      ctx.globalAlpha = entering ? p : 1 - p;
      break;
    case "wipe": {
      // From the side named, the edge between shown and not moving across
      // the box.
      const q = entering ? p : 1 - p;
      ctx.beginPath();
      if (side === "from-right") {
        if (entering) ctx.rect(x + w * (1 - q), y, w * q, h);
        else ctx.rect(x, y, w * q, h);
      } else if (side === "from-top") {
        if (entering) ctx.rect(x, y, w, h * q);
        else ctx.rect(x, y + h * (1 - q), w, h * q);
      } else if (side === "from-bottom") {
        if (entering) ctx.rect(x, y + h * (1 - q), w, h * q);
        else ctx.rect(x, y, w, h * q);
      } else if (entering) ctx.rect(x, y, w * q, h);
      else ctx.rect(x + w * (1 - q), y, w * q, h);
      ctx.clip();
      break;
    }
    case "fly-in": {
      // In from beyond the slide's edge on the side named, or out to it.
      const e = entering ? 1 - easeOut(p) : easeIn(p);
      if (side === "from-right") ctx.translate((W - x) * e, 0);
      else if (side === "from-top") ctx.translate(0, -(y + h) * e);
      else if (side === "from-bottom") ctx.translate(0, (H - y) * e);
      else ctx.translate(-(x + w) * e, 0);
      break;
    }
    case "zoom":
      ctx.globalAlpha = entering ? p : 1 - p;
      scaleAbout(ctx, group.box, Math.max(0.001, entering ? easeOut(p) : 1 - easeIn(p)));
      break;
    case "grow":
      if (p >= 1 && group.grown) {
        ctx.drawImage(group.grown, 0, 0);
        return;
      }
      scaleAbout(ctx, group.box, 1 + (GROW - 1) * easeInOut(p));
      break;
    case "pulse":
      scaleAbout(ctx, group.box, 1 + (PULSE - 1) * Math.sin(Math.PI * p));
      break;
    case "color":
    case "bold":
      // The emphasised look fades in over the look before it, which stays
      // until it is wholly covered.
      if (group.role === "emphasis-from") {
        if (p >= 1) return;
      } else ctx.globalAlpha = p;
      break;
  }
  ctx.drawImage(group.picture, 0, 0);
}

function scaleAbout(ctx: Context2D, box: Box, s: number): void {
  const cx = box.x + box.w / 2;
  const cy = box.y + box.h / 2;
  ctx.translate(cx, cy);
  ctx.scale(s, s);
  ctx.translate(-cx, -cy);
}

// ---------------------------------------------------------------------
// Planning a step change.

type Change = "in" | "out" | "emph";
interface Planned { control: StepControl; change: Change }

/** Whether a control's steps hold `step`. */
const holdsStep = (control: StepControl, step: number): boolean =>
  control.steps.some(([from, to]) => step >= from && (to === null || step <= to));

/** What a step change does to a control. */
function changeOf(control: StepControl, a: number, b: number): Change | null {
  const is = holdsStep(control, b);
  if (holdsStep(control, a) === is) return null;
  if (SHOWING.has(control.kind)) return is ? "in" : "out";
  return control.kind === "alert" && is ? "emph" : null;
}

/**
 * The change an item plays, if any: that of the nearest control holding it
 * that shows or hides it on the step change, else that of the nearest alert
 * that starts. What brings it into view or takes it out comes first, as in
 * the PowerPoint writer: an alert that starts as it comes into view does
 * not keep it from playing its entrance.
 */
function changeOfChain(effects: SlideEffects, chain: number, a: number, b: number): Planned | null {
  let emphasis: Planned | null = null;
  for (const c of effects.chains[chain] ?? []) {
    const control = effects.controls[c];
    const change = control && changeOf(control, a, b);
    if (change === "emph") emphasis ??= { control, change };
    else if (change) return { control, change };
  }
  return emphasis;
}

const signatures = new WeakMap<Item, string>();

/** An item's signature: equal for items that draw the same. */
function signature(item: Item): string {
  let known = signatures.get(item);
  if (known === undefined) signatures.set(item, known = describe(item));
  return known;
}

function describe(item: Item): string {
  switch (item.kind) {
    case "glyphs":
      return `g${item.font}|${item.size}|${css(item.fill)}|${item.origin.x}|${item.origin.y}|${
        item.glyphs.map((g) => `${g.id},${g.advance},${g.dx},${g.dy}`).join(";")}`;
    case "path":
      return `p${JSON.stringify([item.segments, item.fill, item.evenOdd, item.stroke])}`;
    case "frame":
      return `f${JSON.stringify(item.rect)}`;
    case "image":
      // A list not drawn yet has not hashed its images.
      item.key ??= contentHash(item.bytes);
      return `i${item.key}|${item.orientation}|${JSON.stringify([item.rect, item.clip])}`;
    default:
      return item.kind;
  }
}

/** The holders of a page of a step's layout, item by item. */
function holdersOf(effects: SlideEffects, step: number, part: number): Held[] {
  const layout = effects.layouts[Math.min(step, effects.layouts.length) - 1] ?? 0;
  return effects.holders[layout]?.[part] ?? [];
}

/** A run of glyphs from its `from`th glyph to its `to`th, where they stand in the run. */
function partOfRun(run: GlyphsItem, from: number, to: number): GlyphsItem {
  let x = run.origin.x;
  for (let i = 0; i < from; i++) x += run.glyphs[i].advance;
  return { ...run, origin: { x, y: run.origin.y }, glyphs: run.glyphs.slice(from, to) };
}

/**
 * The parts of an item, each with the change it plays: a run of glyphs held
 * differently glyph by glyph is cut where that changes.
 */
function partsOf(effects: SlideEffects, item: Item, held: Held | undefined, a: number, b: number):
{ item: Item; change: Planned | null }[] {
  if (!Array.isArray(held) || item.kind !== "glyphs") {
    return [{ item, change: changeOfChain(effects, typeof held === "number" ? held : 0, a, b) }];
  }
  const parts: { item: Item; change: Planned | null }[] = [];
  let from = 0;
  let last: Planned | null = null;
  item.glyphs.forEach((_, i) => {
    const change = changeOfChain(effects, held[i] ?? 0, a, b);
    if (i > 0 && (change?.control !== last?.control || change?.change !== last?.change)) {
      parts.push({ item: partOfRun(item, from, i), change: last });
      from = i;
    }
    last = change;
  });
  parts.push({ item: partOfRun(item, from, item.glyphs.length), change: last });
  return parts;
}

/** How an effect plays, or null for one that shows at once. */
function effectFrom(named: NamedEffect | null): Effect | null {
  if (!named || named.name === "appear") return null;
  let name = named.name;
  if (typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches) {
    if (name === "grow" || name === "pulse") return null;
    if (name === "wipe" || name === "fly-in" || name === "zoom") name = "fade";
  }
  return { name, side: named.args[0] ?? "from-left", ms: named.ms ?? EFFECT_MS };
}

/** Plans the change from one step of a slide to another. */
function stepPlan(effects: SlideEffects, part: number, from: StepPage, to: StepPage): Plan {
  const a = from.step;
  const b = to.step;
  const fromHeld = holdersOf(effects, a, part);
  const toHeld = holdersOf(effects, b, part);
  // Whether the step moves what it keeps: an `#only` that comes or goes
  // changes the layout, and moved text is not text that comes into view.
  const sameLayout = !effects.controls.some((c) => c.kind === "only" && changeOf(c, a, b));
  // The items of the step before, by signature, not yet matched.
  const unmatched = new Map<string, number[]>();
  from.list.items.forEach((item, i) => {
    const key = signature(item);
    const list = unmatched.get(key);
    if (list) list.push(i);
    else unmatched.set(key, [i]);
  });
  const keys = to.list.items.map(signature);
  const matched = keys.map((key) => unmatched.get(key)?.shift() !== undefined);
  const left = new Set([...unmatched.values()].flat());

  const groups = new Map<string, Group>();
  const groupOf = (control: StepControl, role: Role, effect: Effect): Group => {
    const key = `${effects.controls.indexOf(control)}|${role}`;
    let group = groups.get(key);
    if (!group) groups.set(key, group = { ...effect, role });
    return group;
  };
  // The pause the step reaches, whose entrance text after it plays.
  const pause = effects.controls.find((c) => c.kind === "pause" && changeOf(c, a, b) === "in");
  const pauseEffect = effectFrom(pause?.entrance ?? null);

  const pieces = to.list.items.map((item, i) =>
    partsOf(effects, item, toHeld[i], a, b).flatMap(({ item: piece, change }): Piece[] => {
      if (change?.change === "emph") {
        const effect = effectFrom(change.control.emphasis);
        const scales = effect?.name === "grow" || effect?.name === "pulse";
        if (effect && (scales || !matched[i])) {
          return [{ item: piece, group: groupOf(change.control, scales ? "emphasis" : "emphasis-to", effect) }];
        }
      } else if (change?.change === "in" && !matched[i]) {
        const effect = effectFrom(change.control.entrance);
        if (effect) return [{ item: piece, group: groupOf(change.control, "entrance", effect) }];
      } else if (!change && !matched[i] && pause && pauseEffect && piece.kind === "glyphs") {
        // Text after a pause: what a run gains after the glyphs it had, or
        // a run new on a layout that is otherwise the same.
        const gained = gainedAfter(from.list, left, piece);
        if (gained) {
          return [
            { item: gained.kept, group: null },
            { item: gained.added, group: groupOf(pause, "entrance", pauseEffect) },
          ];
        }
        if (sameLayout && !overlapsLeft(from.list, left, piece)) {
          return [{ item: piece, group: groupOf(pause, "entrance", pauseEffect) }];
        }
      }
      return [{ item: piece, group: null }];
    }));
  const leaving = from.list.items.map((old, i): Piece[] => !left.has(i) ? []
    : partsOf(effects, old, fromHeld[i], a, b).flatMap(({ item, change }): Piece[] => {
      if (change?.change === "out") {
        const effect = effectFrom(change.control.exit);
        if (effect) return [{ item, group: groupOf(change.control, "exit", effect) }];
      } else if (change?.change === "emph") {
        const effect = effectFrom(change.control.emphasis);
        if (effect && effect.name !== "grow" && effect.name !== "pulse") {
          return [{ item, group: groupOf(change.control, "emphasis-from", effect) }];
        }
      }
      return [];
    }));
  // The emphasised look is drawn over the look it leaves.
  const order = (g: Group) => (g.role === "emphasis-from" ? 0 : 1);
  return {
    size: to.list, groups: [...groups.values()].sort((x, y) => order(x) - order(y)),
    before: onLive(leaving, from.list, from.shown ?? null).filter((piece) => piece.group),
    layout: to.list, pieces,
  };
}

/**
 * The items of a plan's pictures, the new place as it is `live`: what
 * stands still, and what each effect moves. Once the effects are `held`,
 * only what `grow` emphasises is moved, and what they brought in stands.
 */
function itemsOf(plan: Plan, live: DisplayList | null, held: boolean): { base: Item[]; moved: Map<Group, Item[]> } {
  const base: Item[] = [];
  const moved = new Map<Group, Item[]>();
  for (const group of plan.groups) if (!held || group.name === "grow") moved.set(group, []);
  const add = ({ item, group }: Piece) => ((group && moved.get(group)) ?? base).push(item);
  if (!held) plan.before.forEach(add);
  const [first] = plan.groups;
  // A transition moves the whole new slide, whatever its elements add to it.
  if (first?.role === "transition") moved.set(first, [...(live ?? plan.layout).items]);
  else onLive(plan.pieces, plan.layout, live).forEach(add);
  return { base, moved };
}

/**
 * The pieces of a page as it is shown `live`, given those of each item of
 * its `layout`. Dynamic elements and animations replace items of the layout
 * by others: these move with the effect that moves all they stand for, and
 * stand still where there is no such one.
 */
function onLive(pieces: Piece[][], layout: DisplayList, live: DisplayList | null): Piece[] {
  if (!live || live === layout) return pieces.flat();
  // Boxes draw nothing, and are alike: they place no item.
  const drawn = layout.items.flatMap((item, i) => (item.kind === "box" ? [] : [i]));
  pieces = drawn.map((i) => pieces[i]);
  const places = new Map<string, number[]>();
  drawn.map((i) => layout.items[i]).forEach((item, i) => {
    const key = signature(item);
    const list = places.get(key);
    if (list) list.push(i);
    else places.set(key, [i]);
  });
  const out: Piece[] = [];
  // The first item of the layout not passed yet, and the live items since
  // that are none of the layout's.
  let next = 0;
  let fresh: Item[] = [];
  const pass = (end: number) => {
    if (fresh.length) {
      const stoodFor = next < end ? pieces.slice(next, end).flat()
        : next > 0 && end < pieces.length ? [...pieces[next - 1].slice(-1), ...pieces[end].slice(0, 1)] : [];
      const group = stoodFor[0]?.group ?? null;
      const moves = stoodFor.every((piece) => piece.group === group);
      for (const item of fresh) out.push({ item, group: moves ? group : null });
    }
    fresh = [];
    next = end;
  };
  for (const item of live.items) {
    if (item.kind === "box") continue;
    const at = places.get(signature(item))?.find((i) => i >= next);
    if (at === undefined) {
      fresh.push(item);
      continue;
    }
    pass(at);
    out.push(...pieces[at]);
    next = at + 1;
  }
  pass(pieces.length);
  return out;
}

/**
 * Where an unmatched run of the step before, at the same place and in the
 * same font, size and colour, has the first glyphs of `run`: the part kept
 * and the part gained.
 */
function gainedAfter(list: DisplayList, left: Set<number>, run: GlyphsItem):
{ kept: Item; added: Item } | null {
  for (const i of left) {
    const old = list.items[i];
    if (old.kind !== "glyphs" || old.font !== run.font || old.size !== run.size) continue;
    if (old.origin.x !== run.origin.x || old.origin.y !== run.origin.y) continue;
    if (css(old.fill) !== css(run.fill) || old.glyphs.length >= run.glyphs.length) continue;
    const prefix = old.glyphs.every((g, k) => {
      const n = run.glyphs[k];
      return g.id === n.id && g.advance === n.advance && g.dx === n.dx && g.dy === n.dy;
    });
    if (!prefix) continue;
    left.delete(i);
    const n = old.glyphs.length;
    return { kept: partOfRun(run, 0, n), added: partOfRun(run, n, run.glyphs.length) };
  }
  return null;
}

/**
 * Whether an unmatched item of the step before stands where `item` does: a
 * restyle, not text that comes into view.
 */
function overlapsLeft(list: DisplayList, left: Set<number>, item: Item): boolean {
  const box = itemBox(item);
  if (!box) return false;
  for (const i of left) {
    const other = itemBox(list.items[i]);
    if (other && other.x < box.x + box.w && box.x < other.x + other.w
      && other.y < box.y + box.h && box.y < other.y + other.h) return true;
  }
  return false;
}

// ---------------------------------------------------------------------
// Items.

/**
 * Items moved so that, drawn `GROW` times as large as at `scale`, the centre
 * of `box` (in pixels) stays where it is: a point p lands at c + GROW (p − c).
 */
function grownItems(items: Item[], box: Box, scale: number): Item[] {
  const dx = (((box.x + box.w / 2) / scale) * (1 - GROW)) / GROW;
  const dy = (((box.y + box.h / 2) / scale) * (1 - GROW)) / GROW;
  return items.map((item) => shiftedItem(item, dx, dy));
}

/** An item moved by (dx, dy) points. */
function shiftedItem(item: Item, dx: number, dy: number): Item {
  const at = (p: Point): Point => ({ x: p.x + dx, y: p.y + dy });
  switch (item.kind) {
    case "glyphs":
      return { ...item, origin: at(item.origin) };
    case "path":
      return {
        ...item,
        segments: item.segments.map((s) => {
          if (s[0] === "C") return ["C", at(s[1]), at(s[2]), at(s[3])];
          return s[0] === "Z" ? s : [s[0], at(s[1])];
        }),
      };
    case "frame":
      return { ...item, rect: { ...item.rect, ...at(item.rect) } };
    case "image":
      return {
        ...item,
        rect: { ...item.rect, ...at(item.rect) },
        clip: item.clip && { ...item.clip, view: { ...item.clip.view, ...at(item.clip.view) } },
      };
    default:
      return item;
  }
}

/**
 * The box an item draws in, in points, roughly for glyphs: from a line above
 * the baseline to a third of one below.
 */
function itemBox(item: Item): Box | null {
  switch (item.kind) {
    case "glyphs": {
      const w = item.glyphs.reduce((sum, g) => sum + g.advance, 0);
      return { x: item.origin.x, y: item.origin.y - item.size, w, h: item.size * 1.3 };
    }
    case "path": {
      let [x0, y0, x1, y1] = [Infinity, Infinity, -Infinity, -Infinity];
      for (const [, ...points] of item.segments) {
        for (const p of points) {
          x0 = Math.min(x0, p.x); y0 = Math.min(y0, p.y);
          x1 = Math.max(x1, p.x); y1 = Math.max(y1, p.y);
        }
      }
      if (!(x1 >= x0)) return null;
      const t = item.stroke ? item.stroke.thickness / 2 : 0;
      return { x: x0 - t, y: y0 - t, w: x1 - x0 + 2 * t, h: y1 - y0 + 2 * t };
    }
    case "frame":
    case "image":
      return { x: item.rect.x, y: item.rect.y, w: item.rect.width, h: item.rect.height };
    default:
      return null;
  }
}

/** The box items draw in together, in pixels at `scale`. */
function unionBox(items: Item[], scale: number): Box {
  let [x0, y0, x1, y1] = [Infinity, Infinity, -Infinity, -Infinity];
  for (const item of items) {
    const b = itemBox(item);
    if (!b) continue;
    x0 = Math.min(x0, b.x); y0 = Math.min(y0, b.y);
    x1 = Math.max(x1, b.x + b.w); y1 = Math.max(y1, b.y + b.h);
  }
  if (!(x1 >= x0)) return { x: 0, y: 0, w: 0, h: 0 };
  return { x: x0 * scale, y: y0 * scale, w: (x1 - x0) * scale, h: (y1 - y0) * scale };
}
