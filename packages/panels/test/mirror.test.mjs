// The accessible mirror on a stand-in core: it reads the page the host
// sets, again as the pages are laid out again and as the build changes.

import { test } from "node:test";
import assert from "node:assert/strict";

import { EditorSession } from "@folio/editor";
import { announcement, nodeAt, PageMirror, Panels } from "../src/index.ts";
import { toyPanels } from "./toy.mjs";

const MAIN = "= Forces\n\nA body at rest.\n";

function mirrorCore(editing) {
  const asked = [];
  return {
    asked,
    pageMirror(build, page) {
      asked.push([build.target, build.variant, page]);
      if (page > 0) return null;
      const text = editing.files.get("main.fol");
      const [heading, , paragraph] = text.split("\n");
      const at = (start, length) => ({ path: "main.fol", start, end: start + length });
      return [{ role: "section", level: null, kind: null, text: "", place: at(0, text.length), children: [
        { role: "heading", level: 1, kind: null, text: heading.replace(/^= /u, ""), children: [], place: at(0, heading.length) },
        { role: "paragraph", level: null, kind: null, text: paragraph, children: [], place: at(heading.length + 2, paragraph.length) },
      ] }];
    },
  };
}

const tick = (ms = 20) => new Promise((r) => setTimeout(r, ms));

async function setup() {
  const { editing, panels: core } = toyPanels({ "main.fol": MAIN });
  const session = new EditorSession(editing);
  const panels = new Panels(session, core, { variant: "paper" }, { checkDelay: 0, caretDelay: 0 });
  await session.open("main.fol");
  await panels.refreshAll();
  const mirrors = mirrorCore(editing);
  const mirror = new PageMirror(panels, mirrors, { delay: 0 });
  await mirror.refresh();
  return { session, panels, mirrors, mirror };
}

test("the mirror of the page shown, in reading order", async () => {
  const { mirror, mirrors } = await setup();
  assert.deepEqual(mirrors.asked.at(-1), ["pdf", "paper", 0]);
  assert.equal(mirror.text(), "Forces\nA body at rest.");
  mirror.page = 1;
  await tick();
  assert.deepEqual(mirrors.asked.at(-1), ["pdf", "paper", 1]);
  assert.equal(mirror.nodes, null);
  mirror.dispose();
});

test("an edit laid out again, and another build, are read again", async () => {
  const { mirror, session, panels, mirrors } = await setup();
  await session.edit("main.fol", "Type", [{ op: "editSource", range: { start: 2, end: 8 }, text: "Waves" }]);
  await tick(60);
  assert.equal(mirror.text(), "Waves\nA body at rest.");
  await panels.builds.choose({ variant: "scheme" });
  await tick();
  assert.deepEqual(mirrors.asked.at(-1), ["pdf", "scheme", 0]);
  mirror.dispose();
});

test("the caret's node is said as the caret enters it, once", async () => {
  const { mirror, session } = await setup();
  const heard = [];
  const stop = mirror.announcements((text) => heard.push(text));
  // The caret starts in the heading, said as the mirror was read.
  await session.select("main.fol", 14, 14);
  await session.select("main.fol", 3, 3);
  await session.select("main.fol", 4, 4);
  assert.deepEqual(heard, ["A body at rest.", "Heading level 1: Forces"]);
  // After an edit the places wait for the mirror's next reading.
  await session.edit("main.fol", "Type", [{ op: "editSource", range: { start: 8, end: 8 }, text: " and motion" }]);
  await session.select("main.fol", 15, 15);
  assert.equal(heard.length, 2, "nothing said from places the edit moved");
  await mirror.refresh();
  await session.select("main.fol", 25, 25);
  assert.equal(heard.at(-1), "A body at rest.");
  stop();
  await session.select("main.fol", 3, 3);
  assert.equal(heard.length, 3);
  mirror.dispose();
});

test("the tightest node holds the caret, and a list item says its paragraph", () => {
  const at = (start, end) => ({ path: "main.fol", start, end });
  const item = { role: "item", level: null, kind: null, text: "1.", place: at(10, 40), children: [
    { role: "paragraph", level: null, kind: null, text: "Mass in kg.", place: at(13, 40), children: [] },
  ] };
  const nodes = [{ role: "list", level: null, kind: "numbered", text: "", place: at(10, 40), children: [item] }];
  assert.equal(nodeAt(nodes, "main.fol", 20).text, "Mass in kg.");
  assert.equal(nodeAt(nodes, "main.fol", 11), item);
  assert.equal(nodeAt(nodes, "other.fol", 20), null);
  assert.equal(announcement(item), "List item: Mass in kg.");
});
