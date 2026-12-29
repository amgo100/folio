// The controller with a stand-in core: windows stay in step, audience
// windows get only audience states, non-navigating windows cannot move the
// deck, and a leaking build opens no audience window.

import { test } from "node:test";
import assert from "node:assert/strict";
import { MessageChannel, settle } from "./channel.mjs";
import { slideList } from "./lists.mjs";

import { LeakError, PresentWindow, SessionController } from "../src/index.ts";

function fakeCore({ leaks = false } = {}) {
  const state = { leaks };
  const place = { slide: 0, step: 1 };
  const log = [];
  let value = 0;
  const steps = [2, 1];
  return {
    log,
    isStale: false,
    outline: () => ({ slides: steps.map((s) => ({ steps: s, title: "T", notes: ["secret note"] })) }),
    step: (slide, step) => ({ width: 100, height: 50, lists: [new Uint8Array([slide, step])] }),
    painted: () => state.painted ?? null,
    goTo: (slide, step) => ((place.slide = slide), (place.step = step), true),
    goToLabel: (label) => {
      if (label !== "second") throw new Error(`no slide or deck section of the deck has the label <${label}>`);
      if (place.slide === 1 && place.step === 1) return false;
      place.slide = 1;
      place.step = 1;
      return true;
    },
    next: () => {
      if (place.step < steps[place.slide]) place.step++;
      else if (place.slide + 1 < steps.length) (place.slide++, (place.step = 1));
      else return false;
      return true;
    },
    previous: () => false,
    start: () => log.push("start"),
    pause: () => log.push("pause"),
    tick: (t) => log.push(`tick ${t}`),
    pointer: (kind, x, y, vp) => {
      // The slide is 100 points wide: map as the addon does.
      value = ((x - vp.x) / vp.width) * 100;
      log.push(`pointer ${kind}`);
    },
    key: () => {},
    tab: () => {},
    blur: () => {},
    frame: (took, painted) => (log.push(`frame ${took}`), painted && took < 16667),
    audience: () => ({
      place: { ...place },
      now: 0,
      elements: [{ id: "1", rect: [0, 0, 100, 10], hidden: false, focused: false, states: [], values: { value } }],
    }),
    presenter: () => ({
      place: { ...place },
      next: null,
      now: 0,
      elements: [{ id: "1", label: "angle", rect: [0, 0, 100, 10], hidden: false, focused: false, states: [], values: { value } }],
      waiting: [],
      held: false,
      missed_count: 0,
      missed: [],
    }),
    checkLeaks: () => ({ hasErrors: state.leaks, diagnostics: "[]" }),
    state,
  };
}


test("windows stay in step while either drags", async () => {
  const core = fakeCore();
  const controller = new SessionController(core);
  const a = new MessageChannel();
  const p = new MessageChannel();
  controller.attachAudience(a.port1);
  controller.attachPresenter(p.port1);
  const audience = new PresentWindow(a.port2);
  const presenter = new PresentWindow(p.port2);
  const seen = [];
  presenter.subscribe((m) => seen.push(m.type));
  await settle();
  assert.equal(seen[0], "outline");

  // The audience screen is 1000 wide, the presenter's thumbnail 200.
  audience.pointer("down", 500, 5, { x: 0, y: 0, width: 1000, height: 500 });
  await settle();
  assert.equal(presenter.state.state.elements[0].values.value, 50);
  presenter.pointer("move", 10 + 150, 5, { x: 10, y: 0, width: 200, height: 100 });
  await settle();
  assert.equal(audience.state.state.elements[0].values.value, 75);
  assert.equal(audience.state.seq, presenter.state.seq);

  presenter.send({ type: "next" });
  await settle();
  assert.deepEqual(audience.state.state.place, { slide: 0, step: 2 });
  assert.deepEqual([...audience.step.lists[0]], [0, 2]);
  controller.close();
});

test("a window's report of an embed reaches the core and every window", async () => {
  const core = fakeCore();
  let states = ["playing"];
  core.embedEvent = (id, word) => (states = word === "ended" ? [] : [word], core.state.reported = id);
  const audienceState = core.audience;
  const embed = { kind: "video", radii: [0, 0, 0, 0], fields: { site: "youtube", id: "aqz-KE-bpKQ" } };
  core.audience = () => {
    const state = audienceState();
    return { ...state, elements: [{ ...state.elements[0], states, embed }] };
  };
  const controller = new SessionController(core);
  const [a, b] = [new MessageChannel(), new MessageChannel()];
  controller.attachAudience(a.port1);
  controller.attachAudience(b.port1);
  const [one, other] = [new PresentWindow(a.port2), new PresentWindow(b.port2)];
  await settle();
  assert.deepEqual(other.state.state.elements[0].embed, embed);
  one.send({ type: "embed", id: "1", event: "paused" });
  await settle();
  assert.equal(core.state.reported, "1");
  assert.deepEqual(other.state.state.elements[0].states, ["paused"]);
  controller.close();
});

test("an audience window gets no presenter data", async () => {
  const controller = new SessionController(fakeCore());
  const a = new MessageChannel();
  controller.attachAudience(a.port1);
  const messages = [];
  a.port2.on("message", (m) => messages.push(m));
  await settle();
  const text = JSON.stringify(messages);
  assert.ok(!text.includes("secret note"));
  assert.ok(!text.includes("angle"));
  assert.ok(!text.includes("waiting"));
  controller.close();
});

test("a window without navigation moves nothing but its elements", async () => {
  const core = fakeCore();
  const controller = new SessionController(core);
  const a = new MessageChannel();
  controller.attachAudience(a.port1, { navigate: false });
  const w = new PresentWindow(a.port2);
  w.send({ type: "next" });
  w.send({ type: "start" });
  w.pointer("click", 1, 1, { x: 0, y: 0, width: 100, height: 50 });
  await settle();
  assert.deepEqual(w.state.state.place, { slide: 0, step: 1 });
  assert.ok(!core.log.includes("start"));
  assert.ok(core.log.includes("pointer click"));
  controller.close();
});

test("the host's clock and paint times reach the core", async () => {
  const core = fakeCore();
  const controller = new SessionController(core);
  const a = new MessageChannel();
  controller.attachAudience(a.port1);
  const w = new PresentWindow(a.port2);
  controller.tick(1000);
  await settle();
  w.painted(20000);
  await settle();
  assert.ok(core.log.includes("tick 1000"));
  assert.ok(core.log.includes("frame 20000"));
  controller.close();
});

test("a leaking build opens no audience window", () => {
  const controller = new SessionController(fakeCore({ leaks: true }));
  assert.throws(() => controller.attachAudience(new MessageChannel().port1), LeakError);
});

test("the blank screen, the pointer and the clock reach every window", async () => {
  const core = fakeCore();
  const controller = new SessionController(core);
  const a = new MessageChannel();
  const p = new MessageChannel();
  const v = new MessageChannel();
  controller.attachAudience(a.port1);
  controller.attachPresenter(p.port1);
  // A window that may not navigate: it may not blank or point either.
  controller.attachAudience(v.port1, { navigate: false });
  const audience = new PresentWindow(a.port2);
  const presenter = new PresentWindow(p.port2);
  const viewer = new PresentWindow(v.port2);
  await settle();
  assert.deepEqual(audience.state.screen, { blank: false, laser: null });
  assert.equal("clock" in audience.state, false, "the audience is not sent the clock");
  assert.deepEqual(presenter.state.clock, { elapsed: 0, running: false });

  // The clock waits for the first move.
  controller.tick(1_000_000);
  await settle();
  assert.deepEqual(presenter.state.clock, { elapsed: 0, running: false });
  presenter.send({ type: "next" });
  await settle();
  controller.tick(3_500_000);
  await settle();
  assert.deepEqual(presenter.state.clock, { elapsed: 2_500_000, running: true });

  viewer.blank(true);
  await settle();
  assert.equal(audience.state.screen.blank, false);
  presenter.blank(true);
  await settle();
  assert.equal(audience.state.screen.blank, true);
  assert.equal(viewer.state.screen.blank, true);

  // The pointer from a 200-wide thumbnail of a 100-point slide, at the
  // same place of the slide on every window.
  presenter.laser(150, 25, { x: 100, y: 0, width: 200, height: 100 });
  await settle();
  assert.deepEqual(audience.state.screen.laser, [25, 12.5]);
  // Moving to another slide hides it.
  presenter.send({ type: "goTo", slide: 1, step: 1 });
  await settle();
  assert.equal(audience.state.screen.laser, null);
  presenter.laser(150, 25, { x: 100, y: 0, width: 200, height: 100 });
  await settle();
  presenter.laser();
  await settle();
  assert.equal(audience.state.screen.laser, null);

  // Paused, reset, run again; only a presenter changes it.
  presenter.clock("pause");
  await settle();
  controller.tick(5_000_000);
  await settle();
  assert.deepEqual(presenter.state.clock, { elapsed: 2_500_000, running: false });
  audience.clock("reset");
  await settle();
  assert.equal(presenter.state.clock.elapsed, 2_500_000);
  presenter.clock("reset");
  presenter.clock("resume");
  await settle();
  controller.tick(6_000_000);
  await settle();
  assert.deepEqual(presenter.state.clock, { elapsed: 1_000_000, running: true });
  controller.close();
  for (const w of [audience, presenter, viewer]) w.close();
});

test("a label moves every window, and a deck opened again is sent again", async () => {
  const core = fakeCore();
  const controller = new SessionController(core);
  const a = new MessageChannel();
  const p = new MessageChannel();
  controller.attachAudience(a.port1);
  controller.attachPresenter(p.port1);
  const audience = new PresentWindow(a.port2);
  const presenter = new PresentWindow(p.port2);
  const errors = [];
  presenter.subscribe((m) => m.type === "error" && errors.push(m.message));
  await settle();
  presenter.send({ type: "goToLabel", label: "second" });
  await settle();
  assert.deepEqual(audience.state.state.place, { slide: 1, step: 1 });
  assert.deepEqual([...audience.step.lists[0]], [1, 1]);
  presenter.send({ type: "goToLabel", label: "missing" });
  await settle();
  assert.match(errors[0], /<missing>/);

  // Opened again after an edit: the same step is sent again, with the
  // outline to presenters.
  const outlines = [];
  presenter.subscribe((m) => m.type === "outline" && outlines.push(m));
  const seq = controller.seq;
  controller.reopened();
  await settle();
  assert.equal(outlines.length, 1);
  assert.ok(presenter.state.seq > seq);
  assert.ok(presenter.step);

  // An edit that leaks closes the audience windows.
  core.state.leaks = true;
  assert.throws(() => controller.reopened(), LeakError);
  await settle();
  assert.ok(presenter.state.seq > seq + 1);
  controller.close();
  audience.close();
  presenter.close();
});

test("a paint counts while later states keep the window's lists", async () => {
  const core = fakeCore();
  const controller = new SessionController(core);
  const a = new MessageChannel();
  controller.attachAudience(a.port1);
  const port = a.port2;
  const states = [];
  port.on("message", (m) => states.push(m));
  await settle();
  const listed = states.find((m) => m.step).seq;

  // A tick keeps the lists: a paint of the state that sent them counts.
  controller.tick(1000);
  await settle();
  port.postMessage({ type: "frame", seq: listed, took: 1000, painted: true });
  await settle();
  assert.ok(core.log.includes("frame 1000"));

  // A move sends new lists: a paint of the old ones no longer counts.
  controller.command({ type: "next" });
  await settle();
  port.postMessage({ type: "frame", seq: listed, took: 2000, painted: true });
  // Nor a paint of a state not yet sent.
  port.postMessage({ type: "frame", seq: controller.seq + 1, took: 3000, painted: true });
  await settle();
  assert.ok(!core.log.includes("frame 2000"));
  assert.ok(!core.log.includes("frame 3000"));
  controller.close();
});

test("a paint no longer counts once a view it draws changes", async () => {
  const core = fakeCore();
  const controller = new SessionController(core);
  const a = new MessageChannel();
  controller.attachAudience(a.port1);
  const port = a.port2;
  await settle();
  const listed = controller.seq;

  // A tick repaints a countdown: a paint of the state before it is stale.
  core.state.painted = new Uint8Array([1, 2, 3]);
  controller.tick(1000);
  await settle();
  port.postMessage({ type: "frame", seq: listed, took: 4000, painted: true });
  await settle();
  assert.ok(!core.log.includes("frame 4000"));

  // The same view again keeps it: a paint of the repainted state counts.
  const repainted = controller.seq;
  core.state.painted = new Uint8Array([1, 2, 3]);
  controller.tick(2000);
  await settle();
  port.postMessage({ type: "frame", seq: repainted, took: 5000, painted: true });
  await settle();
  assert.ok(core.log.includes("frame 5000"));
  controller.close();
});

test("a slide's effects come once, and only a move to the next place plays them", async () => {
  const core = fakeCore();
  const { presenter } = core;
  const places = [{ slide: 0, step: 1 }, { slide: 0, step: 2 }, { slide: 1, step: 1 }];
  core.effects = (slide) => ({ slide });
  core.presenter = () => {
    const state = presenter();
    const at = places.findIndex((p) => p.slide === state.place.slide && p.step === state.place.step);
    return { ...state, next: places[at + 1] ?? null };
  };
  const controller = new SessionController(core);
  const got = [];
  const open = (attach, id) => {
    const channel = new MessageChannel();
    attach.call(controller, channel.port1);
    const w = new PresentWindow(channel.port2);
    w.subscribe((m) => m.type === "state" && got.push([id, m.forward, m.effects]));
    return w;
  };
  const audience = open(controller.attachAudience, "a");
  const moved = async (command) => {
    got.length = 0;
    if (command) controller.command(command);
    await settle();
    return got.splice(0);
  };
  assert.deepEqual(await moved(), [["a", false, { slide: 0 }]]);
  const next = { type: "next" };
  assert.deepEqual(await moved(next), [["a", true, undefined]]);
  assert.deepEqual(audience.effects, { slide: 0 });
  // One that joins has the slide's effects for the moves after.
  open(controller.attachPresenter, "p");
  assert.deepEqual((await moved()).filter(([id]) => id === "p"), [["p", false, { slide: 0 }]]);
  assert.deepEqual(await moved(next), [["a", true, { slide: 1 }], ["p", true, { slide: 1 }]]);
  // Back, and a jump past the next place.
  assert.deepEqual(await moved({ type: "goTo", slide: 0, step: 1 }),
    [["a", false, { slide: 0 }], ["p", false, { slide: 0 }]]);
  assert.deepEqual(await moved({ type: "goTo", slide: 1, step: 1 }),
    [["a", false, { slide: 1 }], ["p", false, { slide: 1 }]]);
  // A jump the host marks as a move forward plays, also past the next
  // place; one back, or to the place shown, does not.
  const goTo = (slide, step) => ({ type: "goTo", slide, step, forward: true });
  const forward = async (command) => (await moved(command)).map(([, on]) => on);
  assert.deepEqual(await forward(goTo(0, 1)), [false, false]);
  assert.deepEqual(await forward(goTo(1, 1)), [true, true]);
  assert.deepEqual(await forward(goTo(1, 1)), [undefined, undefined]);
  assert.deepEqual(await forward({ type: "goTo", slide: 0, step: 1 }), [false, false]);
  assert.deepEqual(await forward({ type: "goTo", slide: 1, step: 1 }), [false, false]);
  // A state that keeps the place says nothing of a move.
  assert.deepEqual(await moved({ type: "blank", on: true }), [["a", undefined, undefined], ["p", undefined, undefined]]);
  // A core from before host API 0.2.66 has none.
  delete core.effects;
  controller.command({ type: "goTo", slide: 0, step: 1 });
  await settle();
  assert.equal(audience.effects, null);
  controller.close();
});

test("a step that cannot be laid out once is sent with the next state", async () => {
  const core = fakeCore();
  const { presenter, step } = core;
  core.presenter = () => {
    const state = presenter();
    return { ...state, next: state.place.slide === 0 ? { slide: 1, step: 1 } : null };
  };
  const controller = new SessionController(core);
  const channel = new MessageChannel();
  controller.attachPresenter(channel.port1);
  const w = new PresentWindow(channel.port2);
  await settle();
  let failing = true;
  core.step = (slide, at) => {
    if (slide === 1 && failing) throw new Error("not now");
    return step(slide, at);
  };
  try {
    controller.command({ type: "next" });
  } catch {
    // The host hears of it.
  }
  await settle();
  failing = false;
  controller.tick(1);
  await settle();
  assert.deepEqual(w.state.state.place, { slide: 0, step: 2 });
  assert.deepEqual([...w.step.lists[0]], [0, 2]);
  assert.deepEqual([...w.nextStep.lists[0]], [1, 1]);
  controller.close();
});

test("a page of a step is a place of its own", async () => {
  // A slide longer than its page (#2044): the lists of its step come with
  // each of its places, and `goTo` names the page.
  const core = fakeCore();
  let part = 0;
  const { audience, step } = core;
  core.step = (slide, at) => ({ ...step(slide, at), lists: [new Uint8Array([0]), new Uint8Array([1])] });
  core.goTo = (_slide, _step, to = 0) => (part === to ? false : ((part = to), true));
  core.audience = () => ({ ...audience(), place: { slide: 0, step: 1, part } });
  const controller = new SessionController(core);
  const a = new MessageChannel();
  controller.attachAudience(a.port1);
  const w = new PresentWindow(a.port2);
  await settle();
  w.send({ type: "goTo", slide: 0, step: 1, part: 1 });
  await settle();
  assert.deepEqual(w.state.state.place, { slide: 0, step: 1, part: 1 });
  assert.deepEqual([...w.step.lists[w.state.state.place.part]], [1]);
  w.send({ type: "goTo", slide: 0, step: 1 });
  await settle();
  assert.equal(w.state.state.place.part, 0);
  controller.close();
});

test("a window is sent each picture once, and what is painted only when it changes", async () => {
  const core = fakeCore();
  const [a, b] = ["00000000000000aa", "00000000000000bb"];
  const list = (picture, x = 0) => Uint8Array.from(slideList(x, undefined, picture));
  const asked = [];
  core.picture = (id) => (asked.push(id), new Uint8Array([parseInt(id.slice(14, 16), 16)]));
  core.step = (slide) => ({ width: 100, height: 50, lists: [list(slide === 0 ? a : b)] });
  const controller = new SessionController(core);
  const open = (attach) => {
    const channel = new MessageChannel();
    attach.call(controller, channel.port1);
    const w = new PresentWindow(channel.port2);
    const got = [];
    w.subscribe((m) => got.push(m));
    return { w, take: async () => (await settle(), got.splice(0)) };
  };
  const audience = open(controller.attachAudience);
  const [first] = await audience.take();
  assert.deepEqual(Object.keys(first.pictures), [`${a}/1`]);
  assert.equal(first.painted, null);

  // Painted over the same picture: the list alone, and once.
  core.state.painted = list(a, 50);
  controller.tick(1000);
  const [painted] = await audience.take();
  assert.equal(painted.pictures, undefined);
  assert.deepEqual([...audience.w.paintedList], [...core.state.painted]);
  core.state.painted = list(a, 50);
  controller.tick(2000);
  assert.deepEqual(await audience.take(), [], "a tick that changes only the time sends nothing");
  controller.command({ type: "blank", on: true });
  const [blanked] = await audience.take();
  assert.equal("painted" in blanked, false);

  // No longer painted: the window is told.
  core.state.painted = null;
  controller.tick(3000);
  assert.equal((await audience.take())[0].painted, null);
  assert.equal(audience.w.paintedList, null);

  // Another slide's picture, and back to one the window has.
  controller.command({ type: "goTo", slide: 1, step: 1 });
  assert.deepEqual(Object.keys((await audience.take())[0].pictures), [`${b}/1`]);
  controller.command({ type: "goTo", slide: 0, step: 1 });
  assert.equal((await audience.take())[0].pictures, undefined);
  assert.deepEqual([...audience.w.pictures.keys()], [`${a}/1`, `${b}/1`]);
  assert.equal(asked.length, 2);

  // One that joins later gets what it needs and no more.
  const late = open(controller.attachPresenter);
  const state = (await late.take()).find((m) => m.type === "state");
  assert.deepEqual(Object.keys(state.pictures), [`${a}/1`]);
  controller.close();
});

test("a presenter's running clock comes once a second", async () => {
  const controller = new SessionController(fakeCore());
  const channel = new MessageChannel();
  controller.attachPresenter(channel.port1);
  const w = new PresentWindow(channel.port2);
  controller.command({ type: "next" });
  await settle();
  const seen = [];
  w.subscribe((m) => seen.push(m.clock.elapsed));
  for (let t = 1; t <= 25; t++) controller.tick(t * 100_000);
  await settle();
  assert.deepEqual(seen, [1_000_000, 2_000_000]);
  controller.close();
});

test("what a window missed while a step failed is sent with a later tick", async () => {
  // The slide painted for a place whose lists could not be laid out.
  const core = fakeCore();
  const { step } = core;
  const controller = new SessionController(core);
  const channel = new MessageChannel();
  controller.attachAudience(channel.port1);
  const w = new PresentWindow(channel.port2);
  await settle();
  core.step = () => { throw new Error("not now"); };
  core.state.painted = new Uint8Array([7]);
  assert.throws(() => controller.command({ type: "next" }), /not now/);
  core.step = step;
  controller.tick(1);
  await settle();
  assert.deepEqual([...w.paintedList], [7]);
  assert.deepEqual([...w.step.lists[0]], [0, 2]);
  controller.close();
});

test("a core that gives no pictures is asked for whole lists", () => {
  const core = fakeCore();
  const { painted, step } = core;
  const asked = [];
  core.step = (slide, at, named) => (asked.push(named), step(slide, at));
  core.painted = (named) => (asked.push(named), painted());
  const controller = new SessionController(core);
  controller.attachPresenter(new MessageChannel().port1);
  controller.command({ type: "next" });
  assert.ok(asked.length >= 4 && asked.every((named) => named === false));
  controller.close();
});
