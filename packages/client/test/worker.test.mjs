// @folio/client's worker entry: a Node worker thread serves a stand-in
// core through `serveWorker`, as a Web Worker serves the compiler built
// for WebAssembly, and the host opens projects in it with `openWorker`.
import { test } from "node:test";
import assert from "node:assert/strict";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { Worker } from "node:worker_threads";

const dist = process.env.FOLIO_CLIENT_DIST ?? join(import.meta.dirname, "../dist");
const { openWorker, CoreError } = await import(pathToFileURL(join(dist, "index.js")).href);

// The worker: `open` makes a project named by `init`, or fails.
const entry = `
  import { parentPort, workerData } from "node:worker_threads";
  const { serveWorker } = await import(workerData);
  let opened = 0;
  serveWorker(parentPort, async (init) => {
    if (init?.fail) throw new Error("no such project");
    const n = ++opened;
    return {
      compilerVersion: "0.0.0-worker",
      sources: () => [init.name, String(n)],
      compile: (target) => ({ target, output: Uint8Array.of(1, 2, 3), diagnostics: "[]" }),
      deck: () => null,
    };
  });
`;

// A Node worker as a Web Worker's host sees one.
function asWorkerLike(worker) {
  const listeners = new Map();
  return {
    addEventListener(_type, listener) {
      const wrapped = (data) => listener({ data });
      listeners.set(listener, wrapped);
      worker.on("message", wrapped);
    },
    removeEventListener(_type, listener) {
      worker.off("message", listeners.get(listener));
      listeners.delete(listener);
    },
    postMessage: (message, transfer) => worker.postMessage(message, transfer),
  };
}

test("a host opens projects in a core's worker", async () => {
  const worker = new Worker(new URL(`data:text/javascript,${encodeURIComponent(entry)}`), {
    workerData: pathToFileURL(join(dist, "index.js")).href,
  });
  try {
    const host = asWorkerLike(worker);
    const [a, b] = await Promise.all([openWorker(host, { name: "a" }), openWorker(host, { name: "b" })]);
    assert.equal(await a.compilerVersion(), "0.0.0-worker");
    assert.deepEqual(await a.sources(), ["a", "1"]);
    assert.deepEqual(await b.sources(), ["b", "2"], "projects are opened one after another");
    const built = await b.compile("pdf");
    assert.deepEqual([...built.output], [1, 2, 3]);
    await assert.rejects(openWorker(host, { fail: true }), (e) => e instanceof CoreError && e.message === "no such project");
    // The others still answer.
    assert.deepEqual(await a.sources(), ["a", "1"]);
    a.close();
    b.close();
  } finally {
    await worker.terminate();
  }
});
