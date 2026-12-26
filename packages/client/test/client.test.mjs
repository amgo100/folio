// @folio/client over a MessageChannel against a stand-in core with the
// shapes of folio-node's Project and Deck. Run with `npm test`, or by
// `the_client_calls_a_core_through_a_message_port` in folio-preview's tests
// with FOLIO_CLIENT_DIST naming the compiled modules.
import { test } from "node:test";
import assert from "node:assert/strict";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const dist = process.env.FOLIO_CLIENT_DIST ?? join(import.meta.dirname, "../dist");
const { ProjectClient, serveProject, CoreError } = await import(pathToFileURL(join(dist, "index.js")).href);

class Deck {
  at = [0, 0];
  get slideCount() { return 2; }
  get isStale() { return false; }
  outline() { return { slides: [{ title: "One" }, { title: "Two" }] }; }
  step(slide, step) { return { width: 720, height: 405, lists: [Uint8Array.of(0x46, 0x44, 0x4c, slide, step)] }; }
  thumbnail(_s, _t, width) { return new Uint8Array(width); }
  font(id) { return id === 0 ? { data: Uint8Array.of(1, 2, 3), index: 0 } : null; }
  goTo(slide, step) { this.at = [slide, step]; return true; }
  goToLabel(label) {
    if (label !== "act2") throw new Error(`no slide or deck section of the deck has the label <${label}>`);
    this.at = [1, 1];
    return true;
  }
  reopened = 0;
  forward() { this.at[1]++; return true; }
  back() { return false; }
}

class Project {
  files = new Map();
  sourcesSet = new Map();
  get compilerVersion() { return "0.0.0-test"; }
  pin() { return { pinned: "0.0.0-test", compiler: "0.0.0-test", matches: true }; }
  setManifest() {}
  setLockfile() {}
  chosen = "main.fol";
  setEntry(path) { this.chosen = path ?? "main.fol"; }
  entry() { return this.chosen; }
  setSource(path, text) { this.sourcesSet.set(path, text); }
  removeSource(path) { return this.sourcesSet.delete(path); }
  setFile(path, bytes) { this.files.set(path, bytes); }
  removeFile(path) { return this.files.delete(path); }
  setFonts() {}
  sources() { return [...this.sourcesSet.keys()]; }
  builds() { return [{ target: "pdf" }]; }
  compile(target, variant) {
    if (target === "nope") throw new Error("unknown target nope");
    return { variant, version: null, target, output: Uint8Array.of(0x25, 0x50), hasErrors: false, diagnostics: "[]" };
  }
  compileAll() { return [this.compile("pdf", null)]; }
  deck(variant) { return variant === "none" ? null : new Deck(); }
  reopen(deck) { deck.reopened++; }
}

test("a client calls a project and its deck through a port", async () => {
  const { port1, port2 } = new MessageChannel();
  const project = new Project();
  const stop = serveProject(port2, project);
  const client = new ProjectClient(port1);
  try {
    assert.equal(await client.compilerVersion(), "0.0.0-test");
    assert.equal((await client.pin()).matches, true);
    await client.setSource("main.fol", "= Hello");
    assert.deepEqual(await client.sources(), ["main.fol"]);
    await client.setEntry("lessons/forces/slides.fol");
    assert.equal(await client.entry(), "lessons/forces/slides.fol");
    await client.setEntry(null);
    assert.equal(await client.entry(), "main.fol");
    const bytes = Uint8Array.of(9, 8, 7);
    await client.setFile("data.csv", bytes);
    assert.deepEqual([...project.files.get("data.csv")], [9, 8, 7]);
    assert.equal(bytes.byteLength, 0, "the bytes were transferred");
    const built = await client.compile("pdf", "exam");
    assert.equal(built.variant, "exam");
    assert.deepEqual([...built.output], [0x25, 0x50]);
    await assert.rejects(client.compile("nope"), (e) => e instanceof CoreError && /unknown target/.test(e.message));
    assert.equal(await client.deck("none"), null);
    const deck = await client.deck();
    assert.equal(await deck.slideCount(), 2);
    const step = await deck.step(1, 2);
    assert.equal(step.width, 720);
    assert.deepEqual([...step.lists[0]], [0x46, 0x44, 0x4c, 1, 2]);
    assert.equal(await deck.goTo(1, 0), true);
    assert.equal(await deck.forward(), true);
    assert.equal(await deck.goToLabel("act2"), true);
    await assert.rejects(deck.goToLabel("missing"), (e) => e instanceof CoreError && /<missing>/.test(e.message));
    await deck.reopen();
    assert.deepEqual((await deck.font(0)).index, 0);
    deck.release();
    await assert.rejects(deck.slideCount(), /no object/);
  } finally {
    client.close();
    stop();
    port2.close();
  }
});
