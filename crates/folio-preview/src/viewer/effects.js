// The effects of step changes and slide transitions in both views of
// `folio present` (SPEC §10.2, §11.4, #1302). It is loaded after the
// view's own script and wraps its `show()` and `onPainted()`: when the
// view moves forward one step on a slide, the elements that come into view
// play their control's `entrance`, those that leave it its `exit`, and an
// `#alert` that starts its `emphasis-effect`; when it moves forward from a
// slide's last step to the next slide, that slide's `transition` plays.
// Going back, and any other move, shows the place at once, as a
// presentation program does. So does the next page of a slide longer than
// its page (SPEC §11.4, D-2044-1); a step that shows another page than the
// one before it plays what changes on the page it shows.
//
// The view draws the new place as it always does (`render.js`); this
// script then draws over the slide's canvas, frame by frame, from the
// list of the place before and the list of the new one: what is the same
// in both, and what changes without an effect, as one picture drawn once,
// and what each effect moves as a picture of its own, drawn with its
// opacity, clip, offset or scale at each frame. The server says which
// controls hold what each item of a list draws (`effects.holders` of the
// slide message); an item plays the effect of the nearest of them whose
// state the step changes. Text after a `#pause` in a paragraph is held by
// no control: what a run of glyphs gains after the glyphs it had plays the
// entrance of the pause that the step reaches.
//
// Under `prefers-reduced-motion: reduce`, an effect that moves (wipe,
// fly-in, zoom) fades instead, and growing and pulsing are left out.
//
// It reads what the view declares: `shownPage`, `at`, `slides`,
// `forward`, `samePlace`, `layoutAt`, `show` and `onPainted`; and what `render.js`
// declares: `zoom`, `draw`, `drawGlyphs`, `drawPath`, `imageOf`,
// `clipRounded`, `drawOriented`, `css`, `FRAME_THICKNESS` and
// `MAX_CANVAS_PIXELS`.
"use strict";

// How long an effect without a duration takes: PowerPoint's default.
const EFFECT_MS = 500;
// How large `grow` makes what it emphasises, as PowerPoint's Grow/Shrink
// does, and how large `pulse` makes it at its height.
const GROW = 1.5;
const PULSE = 1.1;
// The kinds of control that show what they hold on some steps only.
const SHOWING = new Set(["pause", "paused", "only", "uncover", "steps", "reveal"]);

const reducedMotion = window.matchMedia
  ? window.matchMedia("(prefers-reduced-motion: reduce)")
  : { matches: false };

// The place last shown, and the effects playing on it, or holding their
// end (a `grow`): `{ kind, build, made, start, frames, worst, setup }`,
// where `made` is what `build` makes: `{ width, height, base, groups,
// end, held }`.
let lastShown = null;
let playing = null;

const plainShow = show;
const plainPainted = onPainted;

// eslint-disable-next-line no-global-assign
show = function showWithEffects() {
  const before = lastShown;
  const place = { ...at };
  let fromPicture = null;
  try {
    fromPicture = transitionFrom(before, place);
  } catch (e) {
    // An effect never stops the view from moving.
    effectFailed(e, null);
  }
  plainShow();
  try {
    play(before, place, fromPicture);
  } catch (e) {
    effectFailed(e, fromPicture);
  }
};

// The picture the view shows before it moves to `place`, where the move
// enters a slide with a transition: the canvas itself, which a fresh one
// replaces, so that no pixel is copied before the view draws the slide.
function transitionFrom(before, place) {
  if (!before || before.slide === place.slide) return null;
  if (!samePlace(forward(before), place) || !layoutAt(before) || !layoutAt(place)) return null;
  const effects = (slides.get(place.slide) || {}).effects;
  return effects && effects.transition ? swapCanvas() : null;
}

// Plays the effects of the move from `before` to `place`, which the view
// has just drawn.
function play(before, place, fromPicture) {
  // What a step changes is told by the same page on the step before.
  const fromList = !before ? null
    : before.slide === place.slide ? pageBefore(before.step, place) : layoutAt(before);
  const toList = layoutAt(place);
  lastShown = toList ? place : null;
  if (before && samePlace(before, place)) {
    // The same place drawn again (a resize, a status): the effects go on
    // from where they are, at the new size.
    if (playing) rebuild();
    return;
  }
  // The view has drawn the new place: what played before stops.
  if (playing) end("stopped");
  const onward = !!before && samePlace(forward(before), place);
  if (!onward || !fromList || !toList) {
    if (fromPicture) spareCanvas = fromPicture;
    return;
  }
  const effects = (slides.get(place.slide) || {}).effects;
  if (place.slide === before.slide) {
    if (!effects || before.step === place.step) return;
    begin({
      kind: "step",
      build: () => stepChange(effects, before.step, place, fromList, toList),
    });
  } else if (fromPicture) {
    begin({ kind: "transition", build: () => slideTransition(effects.transition, fromPicture) });
    if (!playing) spareCanvas = fromPicture;
  }
}

// An effect that failed: what played stops, and the view shows its place
// as it draws it.
function effectFailed(error, fromPicture) {
  // The canvas a transition took from the view is the next to be swapped
  // in.
  if (playing && playing.kind === "transition" && playing.made) spareCanvas = playing.made.base;
  else if (fromPicture && fromPicture !== shownPage.canvas) spareCanvas = fromPicture;
  playing = null;
  shownPage.forgotten = true;
  shownPage.drawn = 0;
  if (shownPage.list) draw(shownPage);
  if (typeof window.folioEffects === "function") {
    window.folioEffects({ phase: "error", error: String(error && error.stack || error) });
  }
}

// eslint-disable-next-line no-global-assign
onPainted = function onPaintedWithEffects() {
  // Glyphs or images arrived, and the view may have drawn its place again
  // over the effects' frame: the frame is drawn again at once, and the
  // effects' pictures, with what arrived, once in the next frame however
  // much arrives before it.
  if (playing) {
    try {
      compose(Math.min(performance.now() - playing.start, playing.made.end));
      if (!playing.rebuildWanted) {
        const effect = playing;
        effect.rebuildWanted = true;
        requestAnimationFrame(() => {
          effect.rebuildWanted = false;
          if (playing === effect) rebuild();
        });
      }
    } catch (e) {
      effectFailed(e, null);
    }
  }
  plainPainted();
};

// The page of a place on another step of its slide, as the server laid it
// out (`layoutAt`), whose items the slide's holders name, and not as
// painted for its dynamic elements (`runtime.js`), which the view shows once
// the effects end; an empty one where that step does not have the page.
function pageBefore(step, place) {
  const pages = pagesAt({ ...place, step });
  const now = layoutAt(place);
  if (!pages || !now) return null;
  return pages.length > place.part ? pages[place.part] : { width: now.width, height: now.height, items: [] };
}

// ---------------------------------------------------------------------
// Playing.

// Starts the effects of a move: builds their pictures and draws their
// first frame at once, in the move's own task, then the rest frame by
// frame.
function begin(effect) {
  const t0 = performance.now();
  pooledNext = 0;
  effect.made = effect.build();
  if (!effect.made || !effect.made.groups.length) return;
  playing = effect;
  effect.start = performance.now();
  effect.frames = 0;
  effect.worst = 0;
  effect.half = false;
  compose(0);
  effect.setup = performance.now() - t0;
  tell("start", effect);
  requestAnimationFrame((now) => tick(effect, now));
}

function tick(effect, now) {
  if (playing !== effect) return;
  const t = Math.max(0, now - effect.start);
  const t0 = performance.now();
  compose(Math.min(t, effect.made.end));
  effect.worst = Math.max(effect.worst, performance.now() - t0);
  effect.frames++;
  if (!effect.half && t >= effect.made.end / 2 && t < effect.made.end) {
    effect.half = true;
    tell("middle", effect);
  }
  if (t >= effect.made.end) {
    // What `grow` emphasises stays grown while the step is shown.
    if (effect.made.held) tell("end", effect);
    else end("end");
    return;
  }
  requestAnimationFrame((later) => tick(effect, later));
}

// Ends the effects playing: the place is drawn as the view draws it,
// unless the view has just drawn it.
function end(phase) {
  const effect = playing;
  playing = null;
  // The canvas a transition started from is the next to be swapped in.
  if (effect.kind === "transition") spareCanvas = effect.made.base;
  if (phase === "end") {
    // The canvas holds the effects' last frame, not the view's: it is
    // drawn again, not kept.
    shownPage.forgotten = true;
    shownPage.drawn = 0;
    if (shownPage.list) draw(shownPage);
  }
  tell(phase, effect);
}

// Builds the pictures of the effects playing again, at the current size
// and with what has arrived, and draws the frame they are at.
function rebuild() {
  const effect = playing;
  if (effect.kind === "transition") {
    // A transition's pictures are those of the slides when it started:
    // the canvas now holds one of its frames. At another size it ends.
    const size = sizeOf(layoutAt(at) || { width: 1, height: 1 });
    if (size.width !== effect.made.width || size.height !== effect.made.height) {
      end("end");
      return;
    }
    compose(Math.min(performance.now() - effect.start, effect.made.end));
    return;
  }
  pooledNext = 0;
  const made = effect.build();
  if (!made || !made.groups.length) {
    end("end");
    return;
  }
  effect.made = made;
  compose(Math.min(performance.now() - effect.start, made.end));
}

// Tells a test that drives the view (`folioEffects`) what plays: when
// effects start, are half way, end or are stopped by the next move.
function tell(phase, effect) {
  if (typeof window.folioEffects !== "function") return;
  const made = effect.made;
  window.folioEffects({
    phase,
    slide: at.slide,
    step: at.step,
    part: at.part,
    kind: effect.kind,
    effects: made.groups.map((g) => `${g.role}:${g.name}`),
    setup: effect.setup,
    frames: effect.frames,
    worst: effect.worst,
    // A digest of the canvas, for a test to see that frames differ.
    probe: probe(),
  });
}

function probe() {
  const canvas = shownPage.canvas;
  let sum = 0;
  try {
    const data = canvas.getContext("2d").getImageData(0, 0, canvas.width, canvas.height).data;
    for (let i = 0; i < data.length; i += 7) sum = (sum * 31 + data[i]) % 1000000007;
  } catch (e) {
    return null;
  }
  return sum;
}

// Draws the frame of the effects playing at `t` milliseconds.
function compose(t) {
  const made = playing.made;
  const canvas = shownPage.canvas;
  if (canvas.width !== made.width) canvas.width = made.width;
  if (canvas.height !== made.height) canvas.height = made.height;
  const ctx = canvas.getContext("2d");
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.globalAlpha = 1;
  ctx.globalCompositeOperation = "source-over";
  ctx.drawImage(made.base, 0, 0);
  for (const group of made.groups) {
    const p = Math.max(0, Math.min(1, group.ms > 0 ? t / group.ms : 1));
    ctx.save();
    paint(ctx, group, p, made);
    ctx.restore();
  }
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.globalAlpha = 1;
}

const easeOut = (p) => 1 - (1 - p) * (1 - p) * (1 - p);
const easeIn = (p) => p * p * p;
const easeInOut = (p) => (p < 0.5 ? 4 * p * p * p : 1 - Math.pow(-2 * p + 2, 3) / 2);

// Draws one effect's picture at `p`, from 0 to 1.
function paint(ctx, group, p, made) {
  const { x, y, w, h } = group.box;
  const W = made.width;
  const H = made.height;
  const side = group.side;
  const entering = group.role === "entrance" || group.role === "transition";
  switch (group.name) {
    case "fade":
      ctx.globalAlpha = entering ? p : 1 - p;
      break;
    case "wipe": {
      // From the side named, the edge between shown and not moving
      // across the box.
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
      let dx = 0;
      let dy = 0;
      if (side === "from-right") dx = (W - x) * e;
      else if (side === "from-top") dy = -(y + h) * e;
      else if (side === "from-bottom") dy = (H - y) * e;
      else dx = -(x + w) * e;
      ctx.translate(dx, dy);
      break;
    }
    case "zoom": {
      const s = entering ? easeOut(p) : 1 - easeIn(p);
      ctx.globalAlpha = entering ? p : 1 - p;
      scaleAbout(ctx, group.box, Math.max(0.001, s));
      break;
    }
    case "grow":
      // Grown, it is drawn again at its size, not stretched.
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
    default:
      break;
  }
  ctx.drawImage(group.picture, 0, 0);
}

function scaleAbout(ctx, box, s) {
  const cx = box.x + box.w / 2;
  const cy = box.y + box.h / 2;
  ctx.translate(cx, cy);
  ctx.scale(s, s);
  ctx.translate(-cx, -cy);
}

// ---------------------------------------------------------------------
// Planning a step change.

// Whether a control's steps hold `step`.
function holds(control, step) {
  return control.steps.some(([from, to]) => step >= from && (to === null || step <= to));
}

// What a step change does to a control: "in", "out", "emph" or null.
function changeOf(control, a, b) {
  const was = holds(control, a);
  const is = holds(control, b);
  if (was === is) return null;
  if (SHOWING.has(control.kind)) return is ? "in" : "out";
  if (control.kind === "alert" && is) return "emph";
  return null;
}

// The change an item plays, if any: that of the nearest control holding
// it that shows or hides it on the step change, else that of the nearest
// alert that starts.
function changeOfChain(effects, chain, a, b) {
  // What brings it into view or takes it out comes first, as in the
  // PowerPoint writer: an alert that starts as it comes into view does not
  // keep it from playing its entrance.
  let emphasis = null;
  for (const c of effects.chains[chain] || []) {
    const control = effects.controls[c];
    if (!control) continue;
    const change = changeOf(control, a, b);
    if (change === "emph") emphasis = emphasis || { control, change };
    else if (change) return { control, change };
  }
  return emphasis;
}

// An item's signature: equal for items that draw the same.
function signature(item) {
  switch (item.kind) {
    case "glyphs":
      return `g${item.font}|${item.size}|${css(item.fill)}|${item.origin.x}|${item.origin.y}|${
        item.glyphs.map((g) => `${g.id},${g.advance},${g.dx},${g.dy}`).join(";")}`;
    case "path":
      return `p${JSON.stringify([item.segments, item.fill, item.evenOdd, item.stroke])}`;
    case "frame":
      return `f${JSON.stringify(item.rect)}`;
    case "image":
      return `i${item.key}|${item.orientation}|${JSON.stringify([item.rect, item.clip])}`;
    default:
      return item.kind;
  }
}

// The holders of a page of a step's layout, item by item.
function holdersOf(effects, slide, step, part) {
  const layout = slide.steps[Math.min(step, slide.steps.length) - 1];
  const pages = effects.holders[layout] || [];
  return pages[part] || [];
}

// A run of glyphs from its `from`th glyph to its `to`th, where they stand
// in the run.
function partOf(run, from, to) {
  let x = run.origin.x;
  for (let i = 0; i < from; i++) x += run.glyphs[i].advance;
  return { ...run, origin: { x, y: run.origin.y }, glyphs: run.glyphs.slice(from, to) };
}

// The parts of an item, each with the change it plays: a run of glyphs
// held differently glyph by glyph is cut where that changes.
function partsOf(effects, item, held, a, b) {
  if (Array.isArray(held) && item.kind === "glyphs") {
    const parts = [];
    let from = 0;
    let last;
    for (let i = 0; i <= item.glyphs.length; i++) {
      const change = i < item.glyphs.length ? changeOfChain(effects, held[i] || 0, a, b) : undefined;
      if (i > 0 && (i === item.glyphs.length || !sameChange(change, last))) {
        parts.push({ item: partOf(item, from, i), change: last });
        from = i;
      }
      last = change;
    }
    return parts;
  }
  const chain = typeof held === "number" ? held : 0;
  return [{ item, change: changeOfChain(effects, chain, a, b) }];
}

function sameChange(x, y) {
  if (!x || !y) return !x && !y;
  return x.control === y.control && x.change === y.change;
}

// The effect a control plays for a change: `{ name, side, ms }`, or null
// for one that shows at once.
function effectOf(control, role) {
  const named = role === "entrance" ? control.entrance
    : role === "exit" ? control.exit
      : control.emphasis;
  return effectFrom(named);
}

function effectFrom(named) {
  if (!named || named.name === "appear") return null;
  let name = named.name;
  if (reducedMotion.matches) {
    if (name === "grow" || name === "pulse") return null;
    if (name === "wipe" || name === "fly-in" || name === "zoom") name = "fade";
  }
  const ms = named.ms === null || named.ms === undefined ? EFFECT_MS : named.ms;
  return { name, side: (named.args && named.args[0]) || "from-left", ms };
}

// Plans the change from step `a` to a place of the current slide, whose
// page is `fromList` on the one and `toList` on the other, and draws its
// pictures.
function stepChange(effects, a, place, fromList, toList) {
  const b = place.step;
  const slide = slides.get(at.slide);
  if (!slide) return null;
  const fromHeld = holdersOf(effects, slide, a, place.part);
  const toHeld = holdersOf(effects, slide, b, place.part);
  // Whether the step moves what it keeps: an `#only` that comes or goes
  // changes the layout, and moved text is not text that comes into view.
  const sameLayout = !effects.controls.some((c) => c.kind === "only" && changeOf(c, a, b));
  // The items of the step before, by signature, not yet matched.
  const unmatched = new Map();
  fromList.items.forEach((item, i) => {
    const key = signature(item);
    if (!unmatched.has(key)) unmatched.set(key, []);
    unmatched.get(key).push(i);
  });
  const toMatched = toList.items.map((item) => {
    const list = unmatched.get(signature(item));
    return !!(list && list.length && list.shift() !== undefined);
  });
  const fromLeft = new Set();
  for (const list of unmatched.values()) for (const i of list) fromLeft.add(i);

  const base = [];
  // Groups by control and role.
  const groups = new Map();
  const add = (control, role, effect, item) => {
    const key = `${effects.controls.indexOf(control)}|${role}`;
    if (!groups.has(key)) groups.set(key, { role, ...effect, items: [] });
    groups.get(key).items.push(item);
  };
  // The pause the step reaches, whose entrance text after it plays.
  const pause = effects.controls.find((c) => c.kind === "pause" && changeOf(c, a, b) === "in");

  toList.items.forEach((item, i) => {
    for (const part of partsOf(effects, item, toHeld[i], a, b)) {
      const { change } = part;
      if (change && change.change === "emph") {
        const effect = effectOf(change.control, "emphasis");
        const scales = effect && (effect.name === "grow" || effect.name === "pulse");
        if (effect && (scales || !toMatched[i])) {
          add(change.control, scales ? "emphasis" : "emphasis-to", effect, part.item);
          continue;
        }
      } else if (change && change.change === "in" && !toMatched[i]) {
        const effect = effectOf(change.control, "entrance");
        if (effect) {
          add(change.control, "entrance", effect, part.item);
          continue;
        }
      } else if (!change && !toMatched[i] && pause && part.item.kind === "glyphs") {
        // Text after a pause: what a run gains after the glyphs it had,
        // or a run new on a layout that is otherwise the same.
        const effect = effectOf(pause, "entrance");
        const gained = effect && gainedAfter(fromList, fromLeft, part.item);
        if (gained) {
          if (gained.kept) base.push(gained.kept);
          add(pause, "entrance", effect, gained.added);
          continue;
        }
        if (effect && sameLayout && !overlapsLeft(fromList, fromLeft, part.item)) {
          add(pause, "entrance", effect, part.item);
          continue;
        }
      }
      base.push(part.item);
    }
  });
  for (const i of fromLeft) {
    const item = fromList.items[i];
    for (const part of partsOf(effects, item, fromHeld[i], a, b)) {
      const { change } = part;
      if (!change) continue;
      if (change.change === "out") {
        const effect = effectOf(change.control, "exit");
        if (effect) add(change.control, "exit", effect, part.item);
      } else if (change.change === "emph") {
        const effect = effectOf(change.control, "emphasis");
        if (effect && effect.name !== "grow" && effect.name !== "pulse") {
          add(change.control, "emphasis-from", effect, part.item);
        }
      }
    }
  }
  const list = { width: toList.width, height: toList.height, items: base };
  const ordered = [...groups.values()].sort((x, y) => order(x.role) - order(y.role));
  return pictures(list, ordered);
}

// The emphasised look is drawn over the look it leaves.
function order(role) {
  return role === "emphasis-from" ? 0 : 1;
}

// Where an unmatched run of the step before, at the same place and in the
// same font, size and colour, has the first glyphs of `run`: the part
// kept and the part gained.
function gainedAfter(fromList, fromLeft, run) {
  for (const i of fromLeft) {
    const old = fromList.items[i];
    if (old.kind !== "glyphs" || old.font !== run.font || old.size !== run.size) continue;
    if (old.origin.x !== run.origin.x || old.origin.y !== run.origin.y) continue;
    if (css(old.fill) !== css(run.fill) || old.glyphs.length >= run.glyphs.length) continue;
    const prefix = old.glyphs.every((g, k) => {
      const n = run.glyphs[k];
      return g.id === n.id && g.advance === n.advance && g.dx === n.dx && g.dy === n.dy;
    });
    if (!prefix) continue;
    fromLeft.delete(i);
    const n = old.glyphs.length;
    return { kept: partOf(run, 0, n), added: partOf(run, n, run.glyphs.length) };
  }
  return null;
}

// Whether an unmatched item of the step before stands where `item` does:
// a restyle, not text that comes into view.
function overlapsLeft(fromList, fromLeft, item) {
  const box = boxOf(item);
  if (!box) return false;
  for (const i of fromLeft) {
    const other = boxOf(fromList.items[i]);
    if (other && other.x < box.x + box.w && box.x < other.x + other.w
      && other.y < box.y + box.h && box.y < other.y + other.h) return true;
  }
  return false;
}

// ---------------------------------------------------------------------
// A slide transition.

function slideTransition(transition, fromPicture) {
  const effect = effectFrom(transition);
  const canvas = shownPage.canvas;
  if (!effect || !canvas.width || !canvas.height) return null;
  // The canvas holds the new slide as the view drew it.
  const to = snapshot(canvas);
  return {
    width: canvas.width,
    height: canvas.height,
    base: fromPicture,
    held: false,
    end: effect.ms,
    groups: [{
      role: "transition", ...effect, picture: to,
      box: { x: 0, y: 0, w: canvas.width, h: canvas.height },
    }],
  };
}

// Puts a canvas in place of the view's, and returns the view's, with the
// picture it shows.
let spareCanvas = null;
function swapCanvas() {
  const old = shownPage.canvas;
  const fresh = spareCanvas || document.createElement("canvas");
  spareCanvas = null;
  fresh.className = old.className;
  fresh.setAttribute("aria-hidden", "true");
  fresh.width = old.width;
  fresh.height = old.height;
  old.replaceWith(fresh);
  shownPage.canvas = fresh;
  shownPage.forgotten = true;
  shownPage.drawn = 0;
  return old;
}

function snapshot(canvas) {
  const copy = pooled(canvas.width, canvas.height);
  const ctx = copy.getContext("2d");
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.globalAlpha = 1;
  ctx.clearRect(0, 0, copy.width, copy.height);
  ctx.drawImage(canvas, 0, 0);
  return copy;
}

// ---------------------------------------------------------------------
// Pictures.

// The canvases the pictures of the effects are drawn on, reused from one
// move to the next, so that a move allocates none: `pooled` hands out the
// next, and each build starts handing them out again from the first.
const pool = [];
let pooledNext = 0;
function pooled(width, height) {
  if (pooledNext === pool.length) pool.push(document.createElement("canvas"));
  const canvas = pool[pooledNext++];
  if (canvas.width !== width) canvas.width = width;
  if (canvas.height !== height) canvas.height = height;
  return canvas;
}

// The scale at which `draw` draws a list now, in pixels per point.
function scaleOf(list) {
  const dpr = window.devicePixelRatio || 1;
  const area = list.width * list.height;
  return Math.min(zoom * dpr, Math.sqrt(MAX_CANVAS_PIXELS / Math.max(1, area)));
}

// The size in pixels at which `draw` draws a list now.
function sizeOf(list) {
  const scale = scaleOf(list);
  return {
    width: Math.max(1, Math.round(list.width * scale)),
    height: Math.max(1, Math.round(list.height * scale)),
  };
}

// Draws the base and the picture of each group of a step change.
function pictures(list, groups) {
  if (!groups.length) return null;
  const scale = scaleOf(list);
  const { width, height } = sizeOf(list);
  const base = layer(list.items, width, height, scale, "#fff");
  let end = 0;
  let held = false;
  for (const group of groups) {
    group.picture = layer(group.items, width, height, scale);
    group.box = scaled(unionBox(group.items), scale);
    end = Math.max(end, group.ms);
    if (group.name === "grow") {
      held = true;
      group.grown = grownLayer(group, width, height, scale);
    }
  }
  return { width, height, base, groups, end, held };
}

// Draws items as `draw` draws them, on a canvas filled with `background`,
// or transparent without one.
function layer(items, width, height, scale, background) {
  const canvas = pooled(width, height);
  const ctx = canvas.getContext("2d");
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.globalAlpha = 1;
  ctx.clearRect(0, 0, width, height);
  if (background) {
    ctx.fillStyle = background;
    ctx.fillRect(0, 0, width, height);
  }
  const state = { missing: 0, approximate: 0 };
  for (const item of items) {
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    if (item.kind === "image") {
      const source = imageOf(item);
      if (source && item.rect.width > 0 && item.rect.height > 0) {
        const { x, y, width: w, height: h } = item.clip ? item.clip.view : item.rect;
        ctx.imageSmoothingEnabled = true;
        ctx.imageSmoothingQuality = "high";
        if (item.clip) {
          ctx.save();
          clipRounded(ctx, item.rect, item.clip.radii, scale);
        }
        try {
          drawOriented(ctx, source, item.orientation, x * scale, y * scale, w * scale, h * scale);
        } catch (e) {
          // Left out, as `draw` leaves it out.
        }
        if (item.clip) ctx.restore();
      }
    } else if (item.kind === "glyphs") {
      drawGlyphs(ctx, item, scale, state);
    } else if (item.kind === "path") {
      drawPath(ctx, item, scale);
    } else if (item.kind === "frame") {
      const t = FRAME_THICKNESS;
      const { x, y, width: w, height: h } = item.rect;
      ctx.setTransform(scale, 0, 0, scale, 0, 0);
      ctx.strokeStyle = "#000";
      ctx.lineWidth = t;
      ctx.setLineDash([]);
      ctx.strokeRect(x + t / 2, y + t / 2, Math.max(0, w - t), Math.max(0, h - t));
    }
  }
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  return canvas;
}

// The picture of a group that `grow` emphasises, grown about the centre
// of its box: its items drawn at the grown scale, moved so that the
// centre stays where it is.
function grownLayer(group, width, height, scale) {
  const big = scale * GROW;
  const cx = (group.box.x + group.box.w / 2) / scale;
  const cy = (group.box.y + group.box.h / 2) / scale;
  // A point p drawn at `big` lands at c + GROW (p - c) at `scale`.
  const dx = (cx * (1 - GROW)) / GROW;
  const dy = (cy * (1 - GROW)) / GROW;
  return layer(group.items.map((item) => moved(item, dx, dy)), width, height, big);
}

// An item moved by (dx, dy) points.
function moved(item, dx, dy) {
  const at = (p) => ({ x: p.x + dx, y: p.y + dy });
  switch (item.kind) {
    case "glyphs":
      return { ...item, origin: at(item.origin) };
    case "path":
      return { ...item, segments: item.segments.map(([op, ...points]) => [op, ...points.map(at)]) };
    case "frame":
    case "image":
      return { ...item, rect: { ...item.rect, x: item.rect.x + dx, y: item.rect.y + dy } };
    default:
      return item;
  }
}

// The box an item draws in, in points, roughly for glyphs: from a line
// above the baseline to a third of one below.
function boxOf(item) {
  switch (item.kind) {
    case "glyphs": {
      let w = 0;
      for (const g of item.glyphs) w += g.advance;
      return { x: item.origin.x, y: item.origin.y - item.size, w, h: item.size * 1.3 };
    }
    case "path": {
      let [x0, y0, x1, y1] = [Infinity, Infinity, -Infinity, -Infinity];
      for (const [, ...points] of item.segments) {
        for (const p of points) {
          if (!p) continue;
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

function unionBox(items) {
  let [x0, y0, x1, y1] = [Infinity, Infinity, -Infinity, -Infinity];
  for (const item of items) {
    const b = boxOf(item);
    if (!b) continue;
    x0 = Math.min(x0, b.x); y0 = Math.min(y0, b.y);
    x1 = Math.max(x1, b.x + b.w); y1 = Math.max(y1, b.y + b.h);
  }
  if (!(x1 >= x0)) return { x: 0, y: 0, w: 0, h: 0 };
  return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}

function scaled(box, scale) {
  return { x: box.x * scale, y: box.y * scale, w: box.w * scale, h: box.h * scale };
}
