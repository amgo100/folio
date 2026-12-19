// The step editor on a stand-in core (`step-toy.mjs`): the slide's steps
// and controls are read, a badge moved to another step and a control's
// steps and effect written through the session as one undo step each,
// a refusal kept as the editor's error, the step previewed through the
// step strip, and a live region's samples followed from the inspector,
// written and taken back.

import { afterEach, test } from "node:test";
import assert from "node:assert/strict";

import { EditorSession } from "@folio/editor";
import { Panels, StepEditor } from "../src/index.ts";
import { toyPanels } from "./toy.mjs";
import { stepCore } from "./step-toy.mjs";

const MAIN = '#slide[\n= Motion\n#uncover(on: "2-")[Later.]\n#live[angle]\n]\n';

const errors = [];
afterEach(() => {
  const failures = errors.splice(0);
  assert.deepEqual(failures, [], "no call failed");
});

async function setup(text = MAIN) {
  const { editing, panels: core } = toyPanels({ "main.fol": text });
  const session = new EditorSession(editing);
  session.onError = (e) => errors.push(e);
  const panels = new Panels(session, core, { variant: null, target: "pdf" }, { checkDelay: 0, caretDelay: 0 });
  panels.subscribe((e) => { if (e.kind === "error") errors.push(e.error); });
  await session.open("main.fol");
  await session.select("main.fol", 3, 3);
  await panels.refreshAll();
  await panels.settled();
  const steps = stepCore(editing);
  const editor = new StepEditor(panels, steps);
  await editor.refresh();
  return { session, panels, editing, steps, editor };
}

test("the slide's steps and controls are read, a badge on the step it starts at", async () => {
  const { editor } = await setup();
  assert.equal(editor.slides.length, 1);
  assert.equal(editor.slides[0].steps, 2);
  assert.deepEqual(editor.badges(0, 1), []);
  const [badge] = editor.badges(0, 2);
  assert.equal(badge.kind, "uncover");
  assert.equal(badge.steps, "2-");
  assert.ok(editor.movable(badge));
});

test("a badge moved to another step rewrites its steps, one undo step", async () => {
  const { session, editing, editor } = await setup();
  const [badge] = editor.badges(0, 2);
  editor.select(badge);
  assert.equal(await editor.moveTo(badge, 1), true);
  assert.match(editing.files.get("main.fol"), /#uncover\(on: "1-"\)/u);
  assert.equal(editor.badges(0, 1).length, 1);
  assert.equal(editor.selected?.steps, "1-", "the chosen control is found again after the edit");
  assert.equal(await editor.moveTo(editor.badges(0, 1)[0], 1), false, "moving to its own step makes nothing");
  await session.undo();
  assert.equal(editing.files.get("main.fol"), MAIN);
});

test("steps and an effect are written; a refusal is kept as the error", async () => {
  const { editing, editor } = await setup();
  const [badge] = editor.badges(0, 2);
  assert.equal(await editor.setSteps(badge, "2"), true);
  assert.match(editing.files.get("main.fol"), /on: "2"/u);
  assert.equal(await editor.setSteps(editor.badges(0, 2)[0], "two"), false);
  assert.match(editor.error, /not a step specification/u);
  assert.equal(await editor.setEffect(editor.badges(0, 2)[0], "entrance", "fade"), true);
  assert.equal(editor.error, null);
  assert.equal(editor.badges(0, 2)[0].entrance, "fade");
});

test("choosing a step previews its page through the step strip", async () => {
  const { panels, editor } = await setup();
  const shown = [];
  panels.subscribe((e) => { if (e.kind === "page") shown.push(e.index); });
  await panels.steps.refresh();
  assert.equal(editor.preview(0, 2), true);
  assert.equal(editor.preview(0, 3), false);
  // The toy lays each slide out once, as a PDF build's editor does: step 2 is on its page.
  assert.deepEqual(shown, [0]);
});

test("the strip matches a PDF editor's pages, a slide each, to the manifest's steps", async () => {
  const { session, panels } = await setup();
  await panels.steps.refresh();
  const laid = session.view().lists.length;
  const manifest = panels.steps.manifest;
  assert.equal(laid, manifest.slides.length, "the toy lays out a page a slide");
  assert.ok(manifest.pages.length > laid);
  // The caret's page is the slide's last step in the manifest.
  assert.equal(panels.steps.current, manifest.pages.filter((p) => p.slide === 0).at(-1).index);
});

test("a live region's samples follow the inspector and are written", async () => {
  const { session, panels, editing, editor } = await setup();
  assert.equal(editor.live, null);
  const at = new TextEncoder().encode(MAIN.slice(0, MAIN.indexOf("#live") + 2)).length;
  await session.select("main.fol", at, at);
  await panels.settled();
  await new Promise((r) => setTimeout(r, 0));
  await panels.settled();
  assert.equal(panels.inspector.inspection?.element.name, "live");
  assert.deepEqual(editor.live?.samples, []);
  assert.deepEqual(editor.live?.params, ["angle", "speed"]);
  const place = editor.livePlace();
  assert.equal(await editor.setSamples(place, [[["angle", "30"]], [["angle", "60"], ["speed", "12"]]]), true);
  assert.match(editing.files.get("main.fol"), /#live\(samples: "angle=30; angle=60 speed=12"\)/u);
  assert.deepEqual(editor.live?.samples, [[["angle", "30"]], [["angle", "60"], ["speed", "12"]]]);
  assert.equal(await editor.setSamples(place, [[["height", "3"]]]), false);
  assert.match(editor.error, /no input `height`/u);
});

test("a live region chosen on the page is inspected, and its samples follow", async () => {
  const { panels, editor } = await setup();
  const bytes = (s) => new TextEncoder().encode(s).length;
  const start = bytes(MAIN.slice(0, MAIN.indexOf("#live") + 1));
  const end = bytes(MAIN.slice(0, MAIN.indexOf("#live[angle]") + "#live[angle]".length));
  await panels.inspector.inspectElement("main.fol", { start, end }, "live");
  await panels.settled();
  await new Promise((r) => setTimeout(r, 0));
  await panels.settled();
  assert.equal(panels.inspector.inspection?.element.name, "live");
  assert.deepEqual(editor.live?.params, ["angle", "speed"]);
});
