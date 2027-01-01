// The continuous animations of `folio present`'s audience view (SPEC
// §10.3, #1306), loaded after `present.js`, `effects.js` and `runtime.js`.
// The server sends each slide's animations once, as a table: an
// `animation` message with each animation's times, start and where its
// drawings stand in each step's layout, and a binary message for each
// sampled frame of each drawing, its display list in the drawing's own
// box. The `views` message says where each timeline stands, only when that
// changes (a trigger, the pause key): waiting, running for how long, or
// held. The view runs the clock itself and, on every display frame while
// a timeline of the place shown runs, draws the place with each drawing's
// items replaced by those of the frame its time has reached, moved to the
// drawing's box. The protocol is documented in `folio-preview`'s
// `present` module.
//
// It reads what `present.js` declares (`shownPage`, `at`), `nav.js`
// (`socket`) and `render.js` (`decode`, `draw`), and, where they are loaded,
// `runtimeListAt` (`runtime.js`), and `effectPlayer` and `followPage`
// (`effects.js`).
"use strict";

// The tables, by slide: { animations: [{ id, from, to, duration, start,
// frames, steps, lists }] }, times in milliseconds; `steps` gives, for
// each step from the first and each of its pages, where each drawing stands
// in the page as [index of its box, items after it, x, y] or null, and `lists` each
// drawing's frames' items, null until they arrive or where a frame is the
// final state, which the layout draws.
const animationTables = new Map();

// Where each timeline stands, by its number: { run, elapsed, at }, where
// `elapsed` (in milliseconds) is how long it had run at `at`
// (`performance.now()`).
const timelineRuns = new Map();

// Where the drawings stand in the page the views' place shows, by
// animation: { slide, step, part, places: Map } or null.
let viewPlaces = null;

// What the view drew last for its animations: the list it composed, the
// list it was composed from and the frames it shows.
let composed = null;

// Whether a display frame is asked for.
let animationFrameAsked = false;

// A new connection asks for the tables, which only a view that draws
// animations is sent.
function animationConnected() {
  if (socket && socket.readyState === WebSocket.OPEN) socket.send(JSON.stringify({ type: "animations" }));
}

// A slide's table.
function animationTable(message) {
  const animations = (message.animations || []).map((a) => {
    const draws = Math.max(0, ...a.steps.flat().map((page) => page.length));
    return {
      id: a.id,
      from: a.from / 1000,
      to: a.to / 1000,
      duration: a.duration / 1000,
      start: a.start,
      frames: a.frames,
      steps: a.steps,
      lists: Array.from({ length: draws }, () => new Array(a.frames + 1).fill(null)),
    };
  });
  animationTables.set(message.slide, { animations });
  composed = null;
  animationKick();
}

// A frame: the slide, `FRAME`, the animation's index in its slide's
// table, the drawing's and the frame's, each four bytes, then the list.
function animationFrame(data) {
  if (data.byteLength < 20) return;
  const view = new DataView(data);
  const [s, , a, d, k] = [0, 4, 8, 12, 16].map((o) => view.getUint32(o, true));
  const table = animationTables.get(s);
  const animation = table && table.animations[a];
  if (!animation || !animation.lists[d] || k >= animation.lists[d].length) return;
  let decoded;
  try {
    decoded = decode(new Uint8Array(data, 20));
  } catch (e) {
    return;
  }
  if (decoded.kind !== "list") return;
  animation.lists[d][k] = decoded.list.items;
  if (s === at.slide) animationKick();
}

// The views' word on the timelines of their slide.
function animationViews(message) {
  const now = performance.now();
  // How long the message waited between being made and being sent.
  const late = Math.max(0, ((message.now || 0) - (message.clock || 0)) / 1000);
  const places = new Map();
  for (const entry of message.animations || []) {
    const elapsed = entry.elapsed / 1000 + (entry.run === "running" ? late : 0);
    timelineRuns.set(entry.id, { run: entry.run, elapsed, at: now });
    places.set(entry.id, entry.places);
  }
  viewPlaces = { slide: message.slide, step: message.step, part: message.part, places };
  animationKick();
}

// How long a timeline has run now, in milliseconds: 0 while it waits.
function elapsedOf(animation) {
  const run = timelineRuns.get(animation.id);
  if (!run || run.run === "waiting") return 0;
  if (run.run === "running") return run.elapsed + (performance.now() - run.at);
  return run.elapsed;
}

// Whether a timeline runs and has not reached its end.
function moving(animation) {
  const run = timelineRuns.get(animation.id);
  return !!run && run.run === "running" && elapsedOf(animation) < animation.duration;
}

// The frame a timeline shows now, from 0 to its table's last.
function frameOf(animation) {
  if (!(animation.duration > 0) || animation.frames < 1) return animation.frames;
  const p = Math.max(0, Math.min(1, elapsedOf(animation) / animation.duration));
  return Math.round(p * animation.frames);
}

// Where an animation's drawings stand in `list`, the list a place shows:
// its step's layout, or the page painted for its dynamic elements, whose
// places the views give.
function placesIn(animation, list, place) {
  const painted = typeof runtimeListAt === "function" ? runtimeListAt(place) : null;
  if (painted && painted === list) {
    if (!viewPlaces || !samePlace(viewPlaces, place)) return null;
    return viewPlaces.places.get(animation.id) || null;
  }
  const pages = animation.steps[Math.min(place.step, animation.steps.length) - 1];
  return (pages && pages[place.part]) || null;
}

// The list a place shows with its animations at the frames their
// timelines have reached; `list` itself where none of them changes it.
function animatedList(list, place) {
  const table = animationTables.get(place.slide);
  if (!list || !table) return list;
  const swaps = [];
  let key = "";
  let running = false;
  for (const animation of table.animations) {
    const places = placesIn(animation, list, place);
    if (!places) continue;
    if (moving(animation)) running = true;
    const k = frameOf(animation);
    places.forEach((spot, d) => {
      const items = spot && animation.lists[d] ? animation.lists[d][k] : null;
      if (!items) return;
      const [index, count, x, y] = spot;
      if (index + count >= list.items.length) return;
      swaps.push({ index, count, x, y, items });
      key += `${animation.id}:${d}:${k};`;
    });
  }
  if (running) animationKick();
  if (!swaps.length) return list;
  if (composed && composed.from === list && composed.key === key) return composed.list;
  const items = list.items.slice();
  // From the last, so that the indices of those before hold.
  swaps.sort((a, b) => b.index - a.index);
  for (const swap of swaps) {
    const moved = swap.items.map((item) => shifted(item, swap.x, swap.y));
    items.splice(swap.index + 1, swap.count, ...moved);
  }
  composed = { from: list, key, list: { ...list, items } };
  return composed.list;
}

// An item moved by (dx, dy) points.
function shifted(item, dx, dy) {
  const by = (p) => ({ x: p.x + dx, y: p.y + dy });
  switch (item.kind) {
    case "glyphs":
      return { ...item, origin: by(item.origin) };
    case "path":
      return { ...item, segments: item.segments.map(([op, ...points]) => [op, ...points.map(by)]) };
    case "frame":
    case "image":
      return { ...item, rect: { ...item.rect, x: item.rect.x + dx, y: item.rect.y + dy } };
    default:
      return item;
  }
}

// Asks for a display frame, on which the place is drawn again where its
// animations have moved on.
function animationKick() {
  if (animationFrameAsked) return;
  animationFrameAsked = true;
  requestAnimationFrame(animationTick);
}

function animationTick(now) {
  animationFrameAsked = false;
  // The effects of a step change cover the page while they play: the
  // animation is drawn again once they end.
  if (typeof effectPlayer !== "undefined" && effectPlayer.running) {
    animationKick();
    return;
  }
  // A painted page is on its way, which draws what stands until then.
  const awaited = typeof runtime !== "undefined" && runtime && runtime.page && !runtime.list;
  if (awaited && samePlace(runtime, at) && shownPage.list) return;
  const base = listAt(at);
  if (!base) return;
  const list = animatedList(base, at);
  if (list === shownPage.list) return;
  const t0 = performance.now();
  shownPage.list = list;
  shownPage.drawn = 0;
  const exact = draw(shownPage);
  // What an effect holds at its end is drawn over the animation, and the
  // next slide's transition starts from this frame.
  if (typeof followPage === "function") followPage();
  reportAnimated(now, performance.now() - t0, exact);
}

// The frame last told to a test (`reportAnimated`).
let lastAnimated = null;

// Tells a test that drives the view (`folioAnimated`) of an animation's
// frame that a display frame drew.
function reportAnimated(now, ms, exact) {
  if (typeof window.folioAnimated !== "function") return;
  const { slide, step, part } = at;
  const frames = (animationTables.get(slide) || { animations: [] }).animations.map(frameOf);
  lastAnimated = { slide, step, part, frames };
  window.folioAnimated({ slide, step, part, at: now, ms, exact, frames });
}

// Tells the test too where `show()` (`present.js`), which a message of the
// server calls, drew a later frame than the display frames before it: it may
// be the last one, which no display frame then draws.
function animationShown(now, ms, exact) {
  if (!lastAnimated || !samePlace(lastAnimated, at)) return;
  const table = animationTables.get(at.slide);
  const before = lastAnimated.frames;
  if (table && table.animations.some((a, i) => frameOf(a) > before[i])) reportAnimated(now, ms, exact);
}
