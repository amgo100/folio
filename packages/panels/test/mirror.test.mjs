// The accessible mirror on a stand-in core: it reads the page the host
// sets, again as the pages are laid out again and as the build changes.

import { test } from "node:test";
import assert from "node:assert/strict";

import { EditorSession } from "@folio/editor";
import { PageMirror, Panels } from "../src/index.ts";
import { toyPanels } from "./toy.mjs";

const MAIN = "= Forces\n\nA body at rest.\n";

function mirrorCore(editing) {
  const asked = [];
  return {
    asked,
    pageMirror(build, page) {
      asked.push([build.target, build.variant, page]);
      if (page > 0) return null;
      const [heading, , paragraph] = editing.files.get("main.fol").split("\n");
      return [{ role: "section", level: null, kind: null, text: "", children: [
        { role: "heading", level: 1, kind: null, text: heading.replace(/^= /u, ""), children: [] },
        { role: "paragraph", level: null, kind: null, text: paragraph, children: [] },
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
