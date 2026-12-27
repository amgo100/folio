// How effects play over a page that changes, in Chromium: over dynamic
// elements and animations as they are shown, with `EffectPlayer` on lists
// of coloured rectangles, and when moves outrun the paints or draw nothing
// new, with `<folio-slide>` on a stand-in core. `effects.mjs` plays the
// acceptance lesson's. Skipped without Playwright and its Chromium.

import { test } from "node:test";
import assert from "node:assert/strict";
import { chromium, imports, serve } from "./browser.mjs";
import { slideList } from "./lists.mjs";

const page = `<!doctype html>
${imports}
<style>body { margin: 0 } folio-slide { width: 100px }</style>
<canvas id="player"></canvas>
<folio-slide id="slide"></folio-slide>
<script type="module">
  import * as viewer from "@folio/viewer";
  import { PresentWindow } from "/present/index.ts";
  import { defineFolioSlide, EFFECT_EVENT } from "/present/element.ts";
  defineFolioSlide();
  Object.assign(window, { viewer, PresentWindow, EFFECT_EVENT });

  // A 100 × 50 point page of rectangles 10 points wide from y 20 to 30.
  window.pageOf = (...rects) => ({
    width: 100, height: 50, span: null,
    items: rects.map(([x, r, g, b]) => ({
      kind: "path", evenOdd: false, stroke: null, fill: { r, g, b, a: 255 },
      segments: [["M", { x, y: 20 }], ["L", { x: x + 10, y: 20 }], ["L", { x: x + 10, y: 30 }], ["L", { x, y: 30 }], ["Z"]],
    })),
  });
  window.colours = (canvas, ...xs) => xs.map((x) => {
    const at = canvas.width / 100;
    const [r, g, b] = canvas.getContext("2d").getImageData(Math.floor(x * at), Math.floor(25 * at), 1, 1).data;
    return [r, g, b].map((v) => (v > 127 ? 1 : 0)).join("");
  });
  window.frames = (n) => new Promise((done) => {
    const next = () => (n-- > 0 ? requestAnimationFrame(next) : done());
    next();
  });
  // A player whose first control is what \`control\` says, holding a page's last item.
  window.player = (control, items) => {
    const reports = [];
    const none = { get: () => null };
    const player = new viewer.EffectPlayer(document.getElementById("player"), {
      resources: () => ({ glyphs: none, images: none }),
      scale: () => 2,
      report: (r) => reports.push({ ...r, seen: control.look?.(player.canvas) }),
    });
    const holders = [Array.from({ length: items }, (_, i) => (i === items - 1 ? 1 : 0))];
    const effects = {
      transition: null, chains: [[], [0]], layouts: [1, 1], holders: [[holders[0]], holders],
      controls: [{ steps: [[2, null]], entrance: null, exit: null, emphasis: null, ...control }],
    };
    return { player, effects, reports };
  };
  window.ready = true;
</script>`;

const opened = async (run) => {
  const server = await serve(page);
  const browser = await chromium.launch();
  try {
    const tab = await browser.newPage();
    const problems = [];
    tab.on("pageerror", (e) => problems.push(String(e)));
    await tab.goto(`http://127.0.0.1:${server.address().port}/`);
    await tab.waitForFunction(() => window.ready);
    await run(tab);
    assert.deepEqual(problems, []);
  } finally {
    await browser.close();
    server.close();
  }
};
const skip = !chromium && "Playwright's Chromium is not installed";

test("effects play over the page as it is shown", { skip }, () => opened(async (tab) => {
  // A dynamic element laid out red at 10 and shown blue at 30, while a
  // green rectangle at 80 fades in.
  const fade = await tab.evaluate(async () => {
    const { player, effects, reports } = window.player({
      kind: "uncover", entrance: { name: "fade", args: [], ms: 60 },
      look: (canvas) => window.colours(canvas, 15, 35, 85),
    }, 2);
    const [red, blue, green] = [[10, 255, 0, 0], [30, 0, 0, 255], [80, 0, 255, 0]];
    player.playStep(effects, 0,
      { step: 1, list: window.pageOf(red), shown: window.pageOf(blue) },
      { step: 2, list: window.pageOf(red, green), shown: window.pageOf(blue, green) });
    while (player.running) await window.frames(1);
    return { start: reports[0], phases: reports.map((r) => r.phase), hidden: player.canvas.hidden };
  });
  assert.equal(fade.start.phase, "start");
  assert.deepEqual(fade.start.seen, ["111", "001", "111"]);
  assert.equal(fade.phases.at(-1), "end");
  assert.equal(fade.hidden, true);

  // An animation that \`grow\` emphasises is shown once, grown (15 points
  // wide), and moves on: laid out at 10, shown at 40 and then at 70.
  const grow = await tab.evaluate(async () => {
    const { player, effects } = window.player({ kind: "alert", emphasis: { name: "grow", args: [], ms: 40 } }, 1);
    const list = window.pageOf([10, 255, 0, 0]);
    const seen = () => window.colours(player.canvas, 15, 39, 45, 69, 75);
    const shown = window.pageOf([40, 255, 0, 0]);
    player.playStep(effects, 0, { step: 1, list, shown }, { step: 2, list, shown });
    while (player.running) await window.frames(1);
    const first = seen();
    player.showing(window.pageOf([70, 255, 0, 0]));
    await window.frames(3);
    const covers = player.covers;
    const second = seen();
    player.stop();
    return { first, second, covers };
  });
  // What a dynamic element adds after a new slide's last item comes in with
  // the slide, not over the old one; a box, which draws nothing, stands for
  // no other, so that what enters after a live region that has one more is
  // still what enters.
  const added = await tab.evaluate(async () => {
    const { player, effects, reports } = window.player({
      kind: "uncover", entrance: { name: "fade", args: [], ms: 60 },
      look: (canvas) => window.colours(canvas, 15, 35, 85),
    }, 4);
    effects.transition = { name: "fade", args: [], ms: 60 };
    const [red, blue, green] = [[10, 255, 0, 0], [30, 0, 0, 255], [80, 0, 255, 0]];
    player.playTransition(effects, 0, window.pageOf(), { step: 1, list: window.pageOf(red, blue) });
    player.stop();
    const box = { kind: "box", rect: { x: 0, y: 0, width: 1, height: 1 } };
    const list = (...items) => ({ ...window.pageOf(), items });
    const [r, b, g] = window.pageOf(red, blue, green).items;
    player.playStep(effects, 0, { step: 1, list: list(box, r, box), shown: list(box, box, b, box) },
      { step: 2, list: list(box, r, box, g), shown: list(box, box, b, box, g) });
    player.stop();
    return reports.filter((report) => report.phase === "start").map((report) => report.seen);
  });
  assert.deepEqual(added, [["111", "111", "111"], ["111", "001", "111"]]);
  assert.equal(grow.covers, true);
  assert.deepEqual(grow.first, ["111", "100", "100", "111", "111"]);
  assert.deepEqual(grow.second, ["111", "111", "111", "100", "100"]);
}));

test("what `grow` enlarged stays so on every step its alert holds", { skip }, () => opened(async (tab) => {
  // A rectangle at 40 that an alert grows from step 2 on: 15 points wide,
  // from 37.5 to 52.5, about its own middle.
  const result = await tab.evaluate(async () => {
    const red = [40, 255, 0, 0];
    const at = (step) => ({ step, list: window.pageOf(red) });
    const run = async (control, act) => {
      const { player, effects, reports } = window.player(
        { kind: "alert", emphasis: { name: "grow", args: [], ms: 40 }, ...control }, 1);
      effects.transition = { name: "fade", args: [], ms: 40 };
      const covers = act(player, effects);
      while (player.running) await window.frames(1);
      const seen = covers && window.colours(player.canvas, 36, 39, 45, 51, 54);
      player.stop();
      return { covers, seen, told: reports.map((r) => r.phase) };
    };
    const later = { steps: [[2, null]] };
    return {
      played: await run(later, (p, e) => p.playStep(e, 0, at(1), at(2))),
      joined: await run(later, (p, e) => p.hold(e, 0, at(2))),
      after: await run(later, (p, e) => p.playStep(e, 0, at(2), at(3))),
      skipped: await run(later, (p, e) => p.playStep(e, 0, at(1), at(3))),
      entered: await run(later, (p, e) => p.playTransition(e, 0, window.pageOf(), at(3))),
      before: await run(later, (p, e) => p.hold(e, 0, at(1))),
      // One that holds from the first step never started.
      always: await run({ steps: [[1, null]] }, (p, e) => p.hold(e, 0, at(2))),
      over: await run({ steps: [[2, 2]] }, (p, e) => p.hold(e, 0, at(3))),
    };
  });
  const grown = ["111", "100", "100", "100", "111"];
  for (const how of ["played", "joined", "after", "skipped", "entered"]) {
    assert.deepEqual([how, result[how].covers, result[how].seen], [how, true, grown]);
  }
  for (const how of ["before", "always", "over"]) assert.equal(result[how].covers, false, how);
  // Only what plays is told of.
  for (const how of ["joined", "after"]) assert.deepEqual(result[how].told, [], how);
  for (const how of ["played", "skipped", "entered"]) assert.equal(result[how].told.at(-1), "end", how);
}));

test("an enlarged phrase stays one, whatever changes in it", { skip }, () => opened(async (tab) => {
  // Two rectangles, red at 30 and green at 40, that an alert grows from step
  // 2 on as one: from 25 to 55, the middle at 40. The green one is also held
  // by another control.
  const result = await tab.evaluate(async () => {
    const [red, green, blue] = [[30, 255, 0, 0], [40, 0, 255, 0], [40, 0, 0, 255]];
    const grow = { name: "grow", args: [], ms: 60 };
    const run = async (inner, outer, a, b, before, after) => {
      let first = null;
      const { player, effects, reports } = window.player({
        kind: "alert", steps: outer, emphasis: grow,
        look: (canvas) => { first ??= window.colours(canvas, 26, 38, 42, 54); },
      }, 2);
      effects.controls.push({ entrance: null, exit: null, emphasis: null, ...inner });
      effects.chains.push([1, 0]);
      effects.holders = [[[1, 2]], [[1, 2]]];
      const page = (step, rects) => ({ step, list: window.pageOf(...rects) });
      player.playStep(effects, 0, page(a, before), page(b, after));
      while (player.running) await window.frames(1);
      const seen = window.colours(player.canvas, 26, 38, 42, 54);
      player.hold(effects, 0, page(b, after));
      const joined = window.colours(player.canvas, 26, 38, 42, 54);
      player.stop();
      return { first, seen, joined, played: reports.filter((r) => r.phase === "start").map((r) => r.effects) };
    };
    const from2 = [[2, null]], from3 = [[3, null]];
    return {
      // A word in it turns blue: its old look leaves from where it stood.
      colour: await run({ kind: "alert", steps: from3, emphasis: { name: "color", args: [], ms: 60 } },
        from2, 2, 3, [red, green], [red, blue]),
      // A word in it is to grow too.
      nested: await run({ kind: "alert", steps: from3, emphasis: grow }, from2, 2, 3, [red, green], [red, green]),
      // It ends, and a word in it that began to grow before stays grown.
      ended: await run({ kind: "alert", steps: from3, emphasis: grow }, [[2, 3]], 3, 4, [red, green], [red, green]),
      // A word came into it on a step the move passes over.
      passed: await run({ kind: "uncover", steps: from2, entrance: { name: "fade", args: [], ms: 60 } },
        from3, 1, 3, [red], [red, green]),
    };
  });
  const whole = ["100", "100", "010", "010"];
  assert.deepEqual(result.colour, {
    first: whole, seen: ["100", "100", "001", "001"], joined: ["100", "100", "001", "001"],
    played: [["emphasis-from:color", "emphasis-to:color"]],
  });
  assert.deepEqual([result.nested.seen, result.nested.joined], [whole, whole]);
  assert.deepEqual(result.ended.played, []);
  assert.deepEqual([result.ended.seen, result.ended.joined], [["111", "010", "010", "111"], ["111", "010", "010", "111"]]);
  assert.deepEqual([result.passed.seen, result.passed.joined], [whole, whole]);
}));

test("a window that joins, or is mounted again, shows what is held", { skip }, () => opened(async (tab) => {
  const result = await tab.evaluate(async (red) => {
    const el = document.getElementById("slide");
    const overlay = () => {
      const canvas = el.shadowRoot.querySelector(".effects");
      return canvas.hidden ? null : window.colours(canvas, 25);
    };
    let listener;
    const present = new window.PresentWindow({
      postMessage: () => {}, addEventListener: (_type, l) => { listener = l; },
    });
    const effects = {
      transition: null, chains: [[], [0]], layouts: [1, 1], holders: [[[1]], [[1]]],
      controls: [{ kind: "alert", steps: [[2, null]], entrance: null, exit: null, emphasis: { name: "grow", args: [], ms: 60 } }],
    };
    let seq = 0;
    const state = (more) => listener({ data: {
      type: "state", seq: ++seq, screen: { blank: false, laser: null },
      state: { place: { slide: 0, step: 2, part: 0 }, now: 0, elements: [] }, ...more,
    } });
    el.source = { glyphs: async () => null };
    el.presentWindow = present;
    state({ step: { width: 100, height: 50, lists: [Uint8Array.from(red)] }, painted: null, effects, forward: false });
    await window.frames(3);
    const joined = overlay();
    // The window's last state now has no lists of its own.
    state({});
    el.presentWindow = null;
    await window.frames(2);
    const left = overlay();
    el.presentWindow = present;
    await window.frames(3);
    const again = overlay();
    // Taken out of the document and put back.
    el.remove();
    const out = overlay();
    document.body.append(el);
    await window.frames(3);
    return { joined, left, again, out, back: overlay() };
  }, slideList());
  assert.deepEqual(result, { joined: ["100"], left: null, again: ["100"], out: null, back: ["100"] });
}));

test("moves that outrun the paints, or draw nothing new, play", { skip }, () => opened(async (tab) => {
  const lists = { red: slideList(), blue: slideList(0, [0, 0, 255]), green: slideList(0, [0, 255, 0]) };
  const result = await tab.evaluate(async (lists) => {
    const el = document.getElementById("slide");
    const overlay = el.shadowRoot.querySelector(".effects");
    const reports = [];
    el.addEventListener(window.EFFECT_EVENT, (e) =>
      reports.push({ phase: e.detail.phase, effects: e.detail.effects, seen: window.colours(overlay, 25) }));
    // Long enough that a slow browser draws a frame in each half.
    const ms = 400;
    const ended = async () => {
      const deadline = performance.now() + 10_000;
      while (reports.at(-1)?.phase !== "end" && performance.now() < deadline) await window.frames(1);
    };
    let listener;
    let seq = 0;
    el.source = { glyphs: async () => null };
    el.presentWindow = new window.PresentWindow({
      postMessage: () => {}, addEventListener: (_type, l) => { listener = l; },
    });
    const bytes = (name) => Uint8Array.from(lists[name]);
    const state = (slide, step, name, more) => listener({ data: {
      type: "state", seq: ++seq, screen: { blank: false, laser: null }, painted: null,
      state: { place: { slide, step, part: 0 }, now: 0, elements: [] },
      step: { width: 100, height: 50, lists: [bytes(name)] }, ...more,
    } });
    const fade = { name: "fade", args: [], ms };
    const effects = {
      transition: fade, chains: [[], [0]], layouts: [1, 1], holders: [[[1]], [[1]]],
      controls: [{ kind: "alert", steps: [[2, null]], entrance: null, exit: null, emphasis: { name: "pulse", args: [], ms } }],
    };
    state(0, 1, "red", { effects, forward: false });
    await window.frames(3);
    const joined = reports.length;
    // Two slides on before the page is painted: the red one was on screen.
    state(1, 1, "blue", { effects, forward: true });
    state(2, 1, "green", { effects, forward: true, painted: bytes("green") });
    await ended();
    const transition = reports.splice(0);
    // A step whose painted page is the one on screen.
    state(2, 2, "green", { forward: true, painted: bytes("green") });
    await ended();
    const step = reports.splice(0);
    // The deck opened again after an edit, on the same place: `grow` holds.
    effects.controls[0].emphasis.name = "grow";
    state(2, 1, "green", { forward: false });
    state(2, 2, "green", { effects, forward: true });
    await ended();
    state(2, 2, "blue", { effects, forward: false });
    await window.frames(3);
    const held = [!overlay.hidden, ...window.colours(overlay, 25)];
    state(2, 1, "blue", { forward: false });
    return { joined, transition, step, held, back: overlay.hidden };
  }, lists);
  assert.equal(result.joined, 0);
  assert.deepEqual(result.transition.map((r) => r.phase), ["start", "middle", "end"]);
  assert.deepEqual(result.transition[0], { phase: "start", effects: ["transition:fade"], seen: ["100"] });
  assert.deepEqual(result.step.map((r) => r.phase), ["start", "middle", "end"]);
  assert.deepEqual(result.step[0].effects, ["emphasis:pulse"]);
  assert.deepEqual(result.held, [true, "001"]);
  assert.equal(result.back, true);
}));
