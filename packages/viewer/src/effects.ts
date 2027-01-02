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
// What an alert's `grow` enlarged stays so on every later step the alert
// holds (D-2142-1): the new place is drawn with it grown, whether effects
// lead to it or a view shows it at once (`EffectPlayer.hold`).
//
// Under `prefers-reduced-motion: reduce`, an effect that moves (wipe,
// fly-in, zoom) fades instead, and growing and pulsing are left out.

import { type AnyCanvas, context, type Context2D, createCanvas, css } from "./canvas.js";
import { drawItems, drawState, type Resources } from "./draw.js";
import { MAX_CANVAS_PIXELS } from "./page.js";
import { contentHash, type DisplayList, type GlyphsItem, type Item, type Point, type Rect } from "./wire.js";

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
  /** Its black steps (`#blackout`), as ranges; absent where it has none. */
  black?: [number, number | null][];
}

/** Whether a step of a slide is black (`#blackout`): nothing of the slide shows, and its embeds wait. */
export const isBlack = (effects: SlideEffects | null | undefined, step: number): boolean =>
  (effects?.black ?? []).some(([from, to]) => step >= from && (to === null || step <= to));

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
/**
 * An item, or a part of a run, the effect that moves it, null for what
 * stands still, and the alert that holds it grown, null for what is as laid
 * out.
 */
interface Piece { item: Item; group: Group | null; grown: StepControl | null }
/** What a move shows. */
interface Plan {
  size: DisplayList;
  /** The effects, in the order they are drawn. */
  groups: Group[];
  /** What the place before leaves on the page, as it stood there. */
  before: Piece[];
  /** The new place: the list the core laid out, and the pieces of each of its items. */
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
  /** Whether the effects have ended, or there were none, and what `grow` emphasised stays grown. */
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
   * page `part`; whether the player covers the page. What played before stops.
   */
  playStep(effects: SlideEffects, part: number, from: StepPage, to: StepPage): boolean {
    this.live = to.shown ?? to.list;
    return this.begin("step", () => stepPlan(effects, part, from, to));
  }

  /**
   * Plays the transition of a slide entered on page `part` of a step, from
   * the page `from` shows or from what the player shows over it; whether
   * the player covers the page.
   */
  playTransition(effects: SlideEffects, part: number, from: DisplayList, to: StepPage): boolean {
    this.live = to.shown ?? to.list;
    return this.begin("transition", () => {
      const plan = placePlan(effects, part, to);
      const effect = effectFrom(effects.transition);
      if (effect) {
        plan.groups.push({ ...effect, role: "transition" });
        plan.before = from.items.map((item) => ({ item, group: null, grown: null }));
      }
      return plan;
    });
  }

  /**
   * Shows page `part` of a step at once, as a view that joins there, jumps
   * or goes back does: covers it with what `grow` holds enlarged on the
   * step, if anything; whether it does. What played before stops.
   */
  hold(effects: SlideEffects, part: number, at: StepPage): boolean {
    this.live = at.shown ?? at.list;
    return this.begin("step", () => placePlan(effects, part, at));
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

  private begin(kind: Playing["kind"], plan: () => Plan): boolean {
    const t0 = performance.now();
    let from: AnyCanvas | null = null;
    this.pooledNext = 0;
    if (this.playing && kind === "transition") from = this.snapshot();
    this.finish("stopped");
    try {
      const planned = plan();
      const held = planned.groups.length === 0;
      if ((held && !growsIn(planned)) || !this.options.resources()) return false;
      if (held) from = null;
      const made = this.build(planned, held, from);
      const playing: Playing = {
        kind, plan: planned, made, from, start: performance.now(),
        end: Math.max(0, ...planned.groups.map((g) => g.ms)),
        held, half: false, frames: 0, worst: 0, setup: 0,
      };
      this.playing = playing;
      this.compose(0);
      this.canvas.hidden = false;
      // Nothing plays, so there is nothing to tell of.
      if (held) return true;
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
      if (!growsIn(playing.plan)) {
        this.finish("end");
        return;
      }
      // What `grow` emphasises stays grown while the step is shown, and
      // the page around it goes on.
      playing.held = true;
      playing.from = null;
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
    const { base: still, moved, boxes } = itemsOf(plan, this.live, held);
    const { width, height, scale } = this.sizeOf(plan.size);
    const state = drawState();
    const layer = (items: readonly Item[], background: boolean) => {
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
      if (resources) drawItems(ctx, items, scale, resources, state);
      return canvas;
    };
    const base = from ?? layer(still, true);
    const pictures = [...moved].map(([group, items]): Picture => {
      const whole = group.role === "transition";
      const { x, y, w, h } = boxes.get(group) ?? unionBox(items);
      return {
        ...group,
        box: whole ? { x: 0, y: 0, w: width, h: height } : { x: x * scale, y: y * scale, w: w * scale, h: h * scale },
        picture: layer(items, whole),
        // Grown, it is drawn again at its size, not stretched.
        grown: group.name === "grow" ? layer(items.map((item) => grownItem(item, { x, y, w, h })), false) : null,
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

/** Whether a control is an alert that grows what it holds, as effects play here. */
const growsBy = (control: StepControl): boolean =>
  control.kind === "alert" && control.emphasis?.name === "grow" && effectFrom(control.emphasis) !== null;

/** The controls of a chain, nearest first. */
const controlsOf = (effects: SlideEffects, chain: number): StepControl[] =>
  (effects.chains[chain] ?? []).flatMap((c) => effects.controls[c] ?? []);

/**
 * The alert that holds an item grown on `step`: one that started on this
 * step or before, itself in view then and since. All it holds is grown as
 * one, what comes into view in it later and alerts in it too, so the
 * outermost counts. It depends on the step alone, so that every view of a
 * step shows the same.
 */
function grownBy(effects: SlideEffects, chain: number, step: number): StepControl | null {
  const outwards = controlsOf(effects, chain);
  for (let i = outwards.length - 1; i >= 0; i--) {
    const control = outwards[i];
    if (!growsBy(control) || !holdsStep(control, step)) continue;
    const around = outwards.slice(i + 1).filter((c) => SHOWING.has(c.kind));
    const seen = (s: number) => around.every((c) => holdsStep(c, s));
    let s = step;
    while (s > 0 && holdsStep(control, s) && seen(s)) s--;
    if (s > 0 && s < step && seen(s)) return control;
  }
  return null;
}

/**
 * The change an item plays, if any: that of the nearest control holding it
 * that shows or hides it on the step change, else that of the alert that
 * grows it, else that of the nearest other alert that starts. What brings it
 * into view or takes it out comes first, as in the PowerPoint writer: an
 * alert that starts as it comes into view does not keep it from playing its
 * entrance.
 */
function changeOfChain(effects: SlideEffects, chain: number, a: number, b: number): Planned | null {
  let emphasis: Planned | null = null;
  for (const control of controlsOf(effects, chain)) {
    const change = changeOf(control, a, b);
    if (change === "emph") {
      if (!growsBy(control)) emphasis ??= { control, change };
    } else if (change) return { control, change };
  }
  const grown = a === b ? null : grownBy(effects, chain, b);
  const was = grownBy(effects, chain, a);
  // What another alert held grown goes on grown where this one has started
  // before, as an alert in one that ends does.
  const starts = !was || (was !== grown && changeOf(grown ?? was, a, b) === "emph");
  return grown && starts ? { control: grown, change: "emph" } : emphasis;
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

/** A part of an item, the change it plays, and what holds it grown on the step it is shown on. */
interface Part { item: Item; change: Planned | null; grown: StepControl | null }

/**
 * The parts of an item of the page on step `at`, `a` or `b`, on the change
 * from `a` to `b`: a run of glyphs held differently glyph by glyph is cut
 * where that changes.
 */
function partsOf(effects: SlideEffects, item: Item, held: Held | undefined, a: number, b: number, at: number): Part[] {
  const of = (chain: number) =>
    ({ change: changeOfChain(effects, chain, a, b), grown: grownBy(effects, chain, at) });
  if (!Array.isArray(held) || item.kind !== "glyphs" || item.glyphs.length === 0) {
    return [{ item, ...of(typeof held === "number" ? held : 0) }];
  }
  const parts: Part[] = [];
  let from = 0;
  let last = of(held[0] ?? 0);
  for (let i = 1; i < item.glyphs.length; i++) {
    // Glyphs after one another mostly have the same chain.
    if (held[i] === held[i - 1]) continue;
    const next = of(held[i] ?? 0);
    if (next.change?.control !== last.change?.control || next.change?.change !== last.change?.change
      || next.grown !== last.grown) {
      parts.push({ item: partOfRun(item, from, i), ...last });
      from = i;
    }
    last = next;
  }
  parts.push({ item: partOfRun(item, from, item.glyphs.length), ...last });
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

/** The plan of page `part` of a step as it stands, with no effects. */
function placePlan(effects: SlideEffects, part: number, at: StepPage): Plan {
  const held = effects.controls.some(growsBy) ? holdersOf(effects, at.step, part) : [];
  const pieces = at.list.items.map((item, i) =>
    partsOf(effects, item, held[i], at.step, at.step, at.step)
      .map(({ item: piece, grown }): Piece => ({ item: piece, group: null, grown })));
  return { size: at.list, groups: [], before: [], layout: at.list, pieces };
}

/** Whether a plan's place holds anything grown. */
const growsIn = (plan: Plan): boolean => plan.pieces.some((pieces) => pieces.some((piece) => piece.grown));

/** Plans the change from one step of a slide to another. */
function stepPlan(effects: SlideEffects, part: number, from: StepPage, to: StepPage): Plan {
  const a = from.step;
  const b = to.step;
  // The screen goes dark and comes back at once.
  if (isBlack(effects, a) || isBlack(effects, b)) return placePlan(effects, part, to);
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
    partsOf(effects, item, toHeld[i], a, b, b).flatMap(({ item: piece, change, grown }): Piece[] => {
      if (change?.change === "emph") {
        const effect = effectFrom(change.control.emphasis);
        const scales = effect?.name === "grow" || effect?.name === "pulse";
        if (effect && (scales || !matched[i])) {
          return [{ item: piece, group: groupOf(change.control, scales ? "emphasis" : "emphasis-to", effect), grown }];
        }
      } else if (change?.change === "in" && !matched[i]) {
        const effect = effectFrom(change.control.entrance);
        if (effect) return [{ item: piece, group: groupOf(change.control, "entrance", effect), grown }];
      } else if (!change && !matched[i] && pause && pauseEffect && piece.kind === "glyphs") {
        // Text after a pause: what a run gains after the glyphs it had, or
        // a run new on a layout that is otherwise the same.
        const gained = gainedAfter(from.list, left, piece);
        if (gained) {
          return [
            { item: gained.kept, group: null, grown },
            { item: gained.added, group: groupOf(pause, "entrance", pauseEffect), grown },
          ];
        }
        if (sameLayout && !overlapsLeft(from.list, left, piece)) {
          return [{ item: piece, group: groupOf(pause, "entrance", pauseEffect), grown }];
        }
      }
      return [{ item: piece, group: null, grown }];
    }));
  const leaving = from.list.items.map((old, i): Piece[] => !left.has(i) ? []
    : partsOf(effects, old, fromHeld[i], a, b, a).flatMap(({ item, change, grown }): Piece[] => {
      if (change?.change === "out") {
        const effect = effectFrom(change.control.exit);
        if (effect) return [{ item, group: groupOf(change.control, "exit", effect), grown }];
      } else if (change?.change === "emph") {
        const effect = effectFrom(change.control.emphasis);
        if (effect && effect.name !== "grow" && effect.name !== "pulse") {
          return [{ item, group: groupOf(change.control, "emphasis-from", effect), grown }];
        }
      }
      return [];
    }));
  // What was grown leaves from where it stood.
  const shownBefore = (pieces: Piece[][]) => onLive(pieces, from.list, from.shown ?? null);
  const boxes = grownBoxes(shownBefore(placePlan(effects, part, from).pieces));
  const before = shownBefore(leaving).filter((piece) => piece.group).map((piece) => {
    const box = piece.grown && boxes.get(piece.grown);
    return box ? { ...piece, item: grownItem(piece.item, box) } : piece;
  });
  // The emphasised look is drawn over the look it leaves.
  const order = (g: Group) => (g.role === "emphasis-from" ? 0 : 1);
  return {
    size: to.list, groups: [...groups.values()].sort((x, y) => order(x) - order(y)),
    before,
    layout: to.list, pieces,
  };
}

/** The box of all that each alert holds grown, in points: it is grown about its middle. */
function grownBoxes(pieces: Piece[]): Map<StepControl, Box> {
  const held = new Map<StepControl, Item[]>();
  for (const { item, grown } of pieces) {
    if (!grown) continue;
    const items = held.get(grown);
    if (items) items.push(item);
    else held.set(grown, [item]);
  }
  return new Map([...held].map(([alert, items]) => [alert, unionBox(items)]));
}

/**
 * The items of a plan's pictures, the new place as it is `live`: what
 * stands still, and what each effect moves. Once the effects are `held`,
 * all of the new place stands. What is grown lies over the rest of its
 * picture, and `boxes` are what each `grow` grows its items about.
 */
function itemsOf(plan: Plan, live: DisplayList | null, held: boolean):
{ base: Item[]; moved: Map<Group, Item[]>; boxes: Map<Group, Box> } {
  const base: Item[] = [];
  const moved = new Map<Group, Item[]>();
  if (!held) for (const group of plan.groups) moved.set(group, []);
  const [first] = plan.groups;
  // A transition moves the whole new slide, whatever its elements add to it.
  const whole = !held && first?.role === "transition" ? first : null;
  const pictureOf = (group: Group | null) => (group && moved.get(group)) ?? base;
  if (!held) for (const { item, group } of plan.before) pictureOf(group).push(item);
  const pieces = onLive(plan.pieces, plan.layout, live);
  const grownAbout = grownBoxes(pieces);
  const boxes = new Map<Group, Box>();
  const over: [Item[], Item][] = [];
  for (const { item, group, grown } of pieces) {
    const items = pictureOf(whole ?? group);
    const box = grown && grownAbout.get(grown);
    if (!box) items.push(item);
    else if (group?.name === "grow" && moved.has(group)) {
      // The effect itself grows what it moves.
      items.push(item);
      boxes.set(group, box);
    } else over.push([items, grownItem(item, box)]);
  }
  for (const [items, item] of over) items.push(item);
  return { base, moved, boxes };
}

/**
 * The pieces of a page as it is shown `live`, given those of each item of
 * its `layout`. Dynamic elements and animations replace items of the layout
 * by others: these move with the effect that moves all they stand for, and
 * stand still where there is no such one, and are grown where all of it is.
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
      const { group, grown } = stoodFor[0] ?? { group: null, grown: null };
      const moves = stoodFor.every((piece) => piece.group === group);
      const grows = stoodFor.every((piece) => piece.grown === grown);
      for (const item of fresh) out.push({ item, group: moves ? group : null, grown: grows ? grown : null });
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

/** An item drawn `GROW` times as large about the centre of `box`, in points. */
function grownItem(item: Item, box: Box): Item {
  const cx = box.x + box.w / 2;
  const cy = box.y + box.h / 2;
  const at = (p: Point): Point => ({ x: cx + (p.x - cx) * GROW, y: cy + (p.y - cy) * GROW });
  const rect = (r: Rect): Rect => ({ ...at(r), width: r.width * GROW, height: r.height * GROW });
  switch (item.kind) {
    case "glyphs":
      return {
        ...item, origin: at(item.origin), size: item.size * GROW,
        glyphs: item.glyphs.map((g) => ({ ...g, advance: g.advance * GROW, dx: g.dx * GROW, dy: g.dy * GROW })),
      };
    case "path":
      return {
        ...item,
        segments: item.segments.map((s) => {
          if (s[0] === "C") return ["C", at(s[1]), at(s[2]), at(s[3])];
          return s[0] === "Z" ? s : [s[0], at(s[1])];
        }),
        stroke: item.stroke && {
          ...item.stroke, thickness: item.stroke.thickness * GROW,
          dash: item.stroke.dash && {
            array: item.stroke.dash.array.map((d) => d * GROW), phase: item.stroke.dash.phase * GROW,
          },
        },
      };
    case "frame":
      return { ...item, rect: rect(item.rect) };
    case "image": {
      const [tl, tr, br, bl] = item.clip?.radii ?? [0, 0, 0, 0];
      return {
        ...item, rect: rect(item.rect),
        clip: item.clip && { view: rect(item.clip.view), radii: [tl * GROW, tr * GROW, br * GROW, bl * GROW] },
      };
    }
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

/** The box items draw in together, in points. */
function unionBox(items: Item[]): Box {
  let [x0, y0, x1, y1] = [Infinity, Infinity, -Infinity, -Infinity];
  for (const item of items) {
    const b = itemBox(item);
    if (!b) continue;
    x0 = Math.min(x0, b.x); y0 = Math.min(y0, b.y);
    x1 = Math.max(x1, b.x + b.w); y1 = Math.max(y1, b.y + b.h);
  }
  if (!(x1 >= x0)) return { x: 0, y: 0, w: 0, h: 0 };
  return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}
