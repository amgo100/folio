// The comments panel (SPEC §12.5) on a stand-in comments core over the
// toy editing core: comments written in the source as remarks, added,
// replied to, resolved and removed through the session's edits, and read
// again when the source changes.

import { test } from "node:test";
import assert from "node:assert/strict";

import { EditorSession } from "@folio/editor";
import { CommentsPanel } from "../src/index.ts";
import { toyCore } from "../../editor/test/toy.mjs";

const encoder = new TextEncoder();
const bytes = (s) => encoder.encode(s).length;
const decode = (b) => new TextDecoder().decode(b);

/**
 * A comments core over the toy core's text, with point remarks only:
 * `word/*? author: text\n> author: reply *\/` on the word before.
 */
function toyComments(editing) {
  const text = (path) => editing.files.get(path);
  const parse = (path) => {
    const all = text(path);
    const out = [];
    const re = /\/\*([?!]) ([^*]*?) \*\//gu;
    for (let m; (m = re.exec(all)); ) {
      const at = bytes(all.slice(0, m.index));
      const word = /\S*$/u.exec(all.slice(0, m.index))[0];
      const [first, ...rest] = m[2].split("\n> ");
      const note = (s) => {
        const [author, ...t] = s.split(": ");
        return { author, created: null, text: t.join(": ") };
      };
      const id = `c${at}`;
      out.push({
        id, ...note(first), resolved: m[1] === "!", start: at - bytes(word), end: at, quote: word,
        replies: rest.map((r, i) => ({ id: `${id}.${i + 1}`, ...note(r) })),
        comment: { start: at, end: at + bytes(m[0]) },
      });
    }
    return out;
  };
  const write = (c, resolved, replies) =>
    `/*${resolved ? "!" : "?"} ${c.author}: ${c.text}${replies.map((r) => `\n> ${r.author}: ${r.text}`).join("")} */`;
  return {
    calls: 0,
    comments(path) {
      this.calls += 1;
      return parse(path).map(({ comment, ...c }) => c);
    },
    edits(path, change) {
      const all = parse(path);
      const find = (id) => all.find((c) => c.id === id);
      switch (change.kind) {
        case "add":
          return [{ start: change.end, end: change.end, text: write(change, false, []) }];
        case "reply": {
          const c = find(change.to);
          return [{ ...c.comment, text: write(c, c.resolved, [...c.replies, change]) }];
        }
        case "resolve": {
          const c = find(change.id);
          return [{ ...c.comment, text: write(c, change.resolved, c.replies) }];
        }
        case "edit": {
          const [id, n] = change.id.split(".");
          const c = find(id);
          if (n === undefined) return [{ ...c.comment, text: write({ ...c, text: change.text }, c.resolved, c.replies) }];
          const replies = c.replies.map((r, i) => (i === Number(n) - 1 ? { ...r, text: change.text } : r));
          return [{ ...c.comment, text: write(c, c.resolved, replies) }];
        }
        case "remove":
          return [{ ...find(change.id).comment, text: "" }];
      }
    },
  };
}

const MAIN = "A ball is dropped from rest.\n";

async function setup() {
  const editing = toyCore({ "main.fol": MAIN });
  const session = new EditorSession(editing);
  await session.open("main.fol");
  const core = toyComments(editing);
  const panel = new CommentsPanel(session, core, { author: "Adam", now: () => "2026-12-19T16:00:00Z" });
  const errors = [];
  panel.onError = (e) => errors.push(e);
  await panel.show("main.fol");
  return { session, panel, core, editing, errors };
}

test("comments are written in the source, answered, resolved and removed", async () => {
  const { panel, editing, session, errors } = await setup();
  const at = bytes("A ball is ");
  await panel.add({ start: at, end: at + 7 }, "From what height?");
  assert.equal(editing.files.get("main.fol"), "A ball is dropped/*? Adam: From what height? */ from rest.\n");
  assert.equal(panel.comments[0].quote, "dropped");
  const id = panel.comments[0].id;
  await panel.reply(id, "Twenty metres.");
  assert.equal(panel.comments[0].replies[0].text, "Twenty metres.");
  await panel.resolve(id);
  assert.equal(panel.ordered[0].resolved, true);
  assert.deepEqual(panel.at(at + 2).map((c) => c.id), [id]);
  panel.select(id);
  assert.equal(panel.chosen?.id, id);
  await panel.edit(`${id}.1`, "Twenty.");
  assert.equal(panel.comments[0].replies[0].text, "Twenty.");
  await panel.remove(id);
  assert.equal(editing.files.get("main.fol"), MAIN);
  assert.deepEqual(panel.comments, []);
  // Each change is an undo step of the session.
  await session.undo();
  await panel.refresh();
  assert.equal(panel.comments.length, 1);
  assert.deepEqual(errors, []);
  panel.dispose();
});

test("a change of author goes on the comments added after it", async () => {
  const { panel, editing, errors } = await setup();
  assert.equal(panel.author, "Adam");
  panel.author = "Kim";
  const at = bytes("A ball is ");
  await panel.add({ start: at, end: at + 7 }, "From where?");
  assert.equal(editing.files.get("main.fol"), "A ball is dropped/*? Kim: From where? */ from rest.\n");
  assert.deepEqual(errors, []);
  panel.dispose();
});

test("edits of the source are read once they come together", async () => {
  const { session, panel, core, errors } = await setup();
  const at = bytes("A ball is ");
  await panel.add({ start: at, end: at + 7 }, "From what height?");
  await panel.refresh();
  let changed = 0;
  panel.subscribe(() => changed++);
  const before = core.calls;
  await Promise.all([
    session.edit("main.fol", "Edit source", [{ op: "editSource", range: { start: 0, end: 0 }, text: "Now. " }]),
    session.edit("main.fol", "Edit source", [{ op: "editSource", range: { start: 0, end: 0 }, text: "So. " }]),
  ]);
  await panel.refresh();
  assert.equal(panel.comments[0].start, at + 9);
  assert.equal(decode(encoder.encode(session.text("main.fol")).slice(panel.comments[0].start, panel.comments[0].end)), "dropped");
  assert.ok(core.calls - before <= 3, `${core.calls - before} readings`);
  assert.ok(changed > 0);
  assert.deepEqual(errors, []);
  panel.dispose();
});

test("a change acts on the comment it was asked for after edits move ids", async () => {
  const { session, panel, editing, errors } = await setup();
  await panel.add({ start: bytes("A ball is "), end: bytes("A ball is dropped") }, "From where?");
  await panel.add({ start: bytes("A "), end: bytes("A ball") }, "Which?");
  const [first, second] = panel.comments;
  // The edit and the removal are asked for together: the removal names
  // the id the panel listed before the edit moved it.
  const edited = session.edit("main.fol", "Edit source", [{ op: "editSource", range: { start: 0, end: 0 }, text: "Now. " }]);
  const removed = panel.remove(second.id);
  await Promise.all([edited, removed]);
  assert.match(editing.files.get("main.fol"), /Which\?/u);
  assert.doesNotMatch(editing.files.get("main.fol"), /From where\?/u);
  assert.deepEqual(panel.comments.map((c) => c.text), [first.text]);
  assert.deepEqual(errors, []);
  panel.dispose();
});

test("a comment asked for before an edit goes on the text it was asked for", async () => {
  const { session, panel, editing, errors } = await setup();
  const edited = session.edit("main.fol", "Edit source", [{ op: "editSource", range: { start: 0, end: 0 }, text: "Now. " }]);
  const added = panel.add({ start: bytes("A ball is "), end: bytes("A ball is dropped") }, "From where?");
  await Promise.all([edited, added]);
  assert.equal(panel.comments[0].quote, "dropped");
  assert.match(editing.files.get("main.fol"), /^Now\. A ball is dropped\/\*\?/u);
  assert.deepEqual(errors, []);
  panel.dispose();
});

test("a change goes to the source it was asked on though another is shown", async () => {
  const editing = toyCore({ "main.fol": MAIN, "other.fol": "Something else entirely.\n" });
  const session = new EditorSession(editing);
  await session.open("main.fol");
  await session.open("other.fol");
  const panel = new CommentsPanel(session, toyComments(editing), { author: "Adam", now: () => "2026-12-19T16:00:00Z" });
  const errors = [];
  panel.onError = (e) => errors.push(e);
  await panel.show("main.fol");
  const added = panel.add({ start: bytes("A ball is "), end: bytes("A ball is dropped") }, "From where?");
  const shown = panel.show("other.fol");
  await Promise.all([added, shown]);
  assert.match(editing.files.get("main.fol"), /dropped\/\*\? Adam: From where\? \*\//u);
  assert.equal(editing.files.get("other.fol"), "Something else entirely.\n");
  assert.deepEqual(panel.comments, []);
  assert.deepEqual(errors, []);
  panel.dispose();
});
