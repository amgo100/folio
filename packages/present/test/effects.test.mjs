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
    player.playTransition(effects, window.pageOf(), window.pageOf(red, blue));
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

test("moves that outrun the paints, or draw nothing new, play", { skip }, () => opened(async (tab) => {
  const lists = { red: slideList(), blue: slideList(0, [0, 0, 255]), green: slideList(0, [0, 255, 0]) };
  const result = await tab.evaluate(async (lists) => {
    const el = document.getElementById("slide");
    const overlay = el.shadowRoot.querySelector(".effects");
    const reports = [];
    el.addEventListener(window.EFFECT_EVENT, (e) =>
      reports.push({ phase: e.detail.phase, effects: e.detail.effects, seen: window.colours(overlay, 25) }));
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
    // Long enough that a slow machine still draws a frame in the second half.
    const fade = { name: "fade", args: [], ms: 300 };
    const effects = {
      transition: fade, chains: [[], [0]], layouts: [1, 1], holders: [[[1]], [[1]]],
      controls: [{ kind: "alert", steps: [[2, null]], entrance: null, exit: null, emphasis: { name: "pulse", args: [], ms: 300 } }],
    };
    state(0, 1, "red", { effects, forward: false });
    await window.frames(3);
    const joined = reports.length;
    // Two slides on before the page is painted: the red one was on screen.
    state(1, 1, "blue", { effects, forward: true });
    state(2, 1, "green", { effects, forward: true, painted: bytes("green") });
    await new Promise((done) => setTimeout(done, 700));
    const transition = reports.splice(0);
    // A step whose painted page is the one on screen.
    state(2, 2, "green", { forward: true, painted: bytes("green") });
    await new Promise((done) => setTimeout(done, 700));
    const step = reports.splice(0);
    // The deck opened again after an edit, on the same place: `grow` holds.
    effects.controls[0].emphasis.name = "grow";
    state(2, 1, "green", { forward: false });
    state(2, 2, "green", { effects, forward: true });
    await new Promise((done) => setTimeout(done, 700));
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
