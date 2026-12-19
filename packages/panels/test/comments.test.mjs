// The comments panel (SPEC §12.5) on a stand-in comments core: comments
// added, replied to, resolved and removed, and their anchors moved
// through the session's edits, as `folio-node`'s comment calls do.

import { test } from "node:test";
import assert from "node:assert/strict";

import { EditorSession } from "@folio/editor";
import { CommentsPanel } from "../src/index.ts";
import { toyCore } from "../../editor/test/toy.mjs";

const encoder = new TextEncoder();
const bytes = (s) => encoder.encode(s).length;

/** A comments core over the toy editing core's text: anchors moved by edits (`follow`) or found again by their quotes (`reanchor`). */
function toyComments(editing) {
  const store = new Map();
  const list = (path) => store.get(path) ?? store.set(path, []).get(path);
  const text = (path) => editing.files.get(path);
  const quote = (path, c) => new TextDecoder().decode(encoder.encode(text(path)).slice(c.start, c.end));
  return {
    store,
    comments: (path) => list(path).map((c) => ({ ...c, replies: [...c.replies], quote: c.quote, placement: "exact" })),
    add(path, range, note) {
      const c = { ...note, created: note.created ?? null, resolved: false, start: range.start, end: range.end, replies: [] };
      c.quote = quote(path, c);
      list(path).push(c);
      list(path).sort((a, b) => a.start - b.start);
      return { ...c, placement: "exact" };
    },
    reply(path, to, note) { list(path).find((c) => c.id === to).replies.push({ ...note, created: note.created ?? null }); },
    resolve(path, id, resolved) { list(path).find((c) => c.id === id).resolved = resolved; },
    edit(path, id, text) { list(path).find((c) => c.id === id).text = text; },
    remove(path, id) {
      const before = list(path).length;
      store.set(path, list(path).filter((c) => c.id !== id));
      return list(path).length !== before;
    },
    follow(path, changes) {
      for (const edits of changes) {
        for (const c of list(path)) {
          let shiftS = 0;
          let shiftE = 0;
          for (const r of edits) {
            const d = bytes(r.text) - (r.end - r.start);
            if (r.end <= c.start) shiftS += d;
            if (r.end <= c.end && r.start < c.end) shiftE += d;
          }
          c.start += shiftS;
          c.end += shiftE;
        }
      }
    },
    reanchor(path) {
      this.reanchors += 1;
      const now = encoder.encode(text(path));
      const find = (q) => {
        const quoteBytes = encoder.encode(q);
        for (let i = 0; i + quoteBytes.length <= now.length; i++) {
          if (quoteBytes.every((b, j) => now[i + j] === b)) return i;
        }
        return -1;
      };
      return list(path).map((c) => {
        const at = find(c.quote);
        if (at < 0) return { id: c.id, placement: "detached" };
        const moved = at !== c.start;
        c.end = at + (c.end - c.start);
        c.start = at;
        return { id: c.id, placement: moved ? "moved" : "exact" };
      });
    },
    reanchors: 0,
  };
}

const MAIN = "A ball is dropped from rest.\n";

async function setup() {
  const editing = toyCore({ "main.fol": MAIN });
  const session = new EditorSession(editing);
  const core = toyComments(editing);
  let n = 0;
  const panel = new CommentsPanel(session, core, {
    author: "Adam",
    newId: () => `c${++n}`,
    now: () => "2026-12-19T16:00:00Z",
  });
  const errors = [];
  panel.onError = (e) => errors.push(e);
  await panel.show("main.fol");
  return { session, panel, core, errors };
}

test("comments are added, replied to, resolved and removed", async () => {
  const { panel, errors } = await setup();
  const at = MAIN.indexOf("dropped");
  const added = await panel.add({ start: at, end: at + 7 }, "From what height?");
  assert.equal(added.quote, "dropped");
  assert.equal(panel.selected, "c1");
  await panel.reply("c1", "Twenty metres.");
  assert.equal(panel.comments[0].replies[0].text, "Twenty metres.");
  assert.equal(panel.comments[0].replies[0].author, "Adam");
  await panel.add({ start: 0, end: 1 }, "Article.");
  assert.deepEqual(panel.comments.map((c) => c.id), ["c3", "c1"]);
  await panel.resolve("c3");
  assert.deepEqual(panel.anchored.map((c) => c.id), ["c1", "c3"]);
  assert.deepEqual(panel.at(at + 2).map((c) => c.id), ["c1"]);
  await panel.edit("c1", "From what height, in metres?");
  await panel.remove("c3");
  assert.deepEqual(panel.comments.map((c) => c.id), ["c1"]);
  assert.equal(panel.comments[0].text, "From what height, in metres?");
  assert.deepEqual(errors, []);
});

test("anchors follow the session's edits", async () => {
  const { session, panel, core, errors } = await setup();
  const at = MAIN.indexOf("dropped");
  await panel.add({ start: at, end: at + 7 }, "From what height?");
  let changed = 0;
  panel.subscribe(() => changed++);
  const before = core.reanchors;
  await Promise.all([
    session.edit("main.fol", "Edit source", [{ op: "editSource", range: { start: 0, end: 0 }, text: "Now. " }]),
    session.edit("main.fol", "Edit source", [{ op: "editSource", range: { start: 0, end: 0 }, text: "So. " }]),
  ]);
  await panel.refresh();
  assert.equal(panel.comments[0].start, at + 9);
  // Found again once or twice for the two edits, never moved twice.
  assert.ok(core.reanchors - before >= 1 && core.reanchors - before <= 2);
  assert.ok(changed > 0);
  assert.deepEqual(errors, []);
  panel.dispose();
});
