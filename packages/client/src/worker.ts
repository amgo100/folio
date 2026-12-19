// A core in a worker: the worker's entry serves a project on each port a
// host sends it, and the host's end opens one and gets a `ProjectClient`.
// The worker is a Web Worker running the compiler as WebAssembly, or any
// other context with `postMessage` and message events, such as a Node
// worker thread or an Electron utility process running the native addon
// (SPEC §12.4). What a project is made from is the worker's own: `open`
// instantiates the core (a wasm module's glue, `folio-node`'s `Project`)
// and returns an object of the `Project` shape. `crates/folio-wasm` is
// that module: its `Project` is of the shape as it stands, and
// `tests/wasm/worker.mjs` is a worker that serves it (#1390).
//
// The host posts `{ type: "folio-open", id, port, init }` with `port`
// transferred; the worker answers `{ type: "folio-opened", id }` once it
// serves the project on `port`, or `{ type: "folio-opened", id, error }`.

import { CoreError } from "./rpc.js";
import { type ProjectLike, ProjectClient, serveProject } from "./project.js";

/** The message a host posts to open a project in a worker. */
export interface OpenMessage { type: "folio-open"; id: number; port: MessagePort; init: unknown }
/** The worker's answer. */
export type OpenedMessage =
  | { type: "folio-opened"; id: number }
  | { type: "folio-opened"; id: number; error: { name: string; message: string } };

/** Where a worker's messages come from and go: a worker's global scope, or a Node `parentPort`. */
export interface WorkerScope {
  addEventListener(type: "message", listener: (event: MessageEvent) => void): void;
  postMessage(message: unknown): void;
}

/** A worker as its host holds it: a Web Worker, or a wrapper of another kind. */
export interface WorkerLike {
  addEventListener(type: "message", listener: (event: MessageEvent) => void): void;
  removeEventListener(type: "message", listener: (event: MessageEvent) => void): void;
  postMessage(message: unknown, transfer: Transferable[]): void;
}

/**
 * The entry of a core's worker: serves the project `open(init)` makes on
 * each port a host opens, until the port is closed. Projects are opened
 * one after another, so that a core that is not reentrant (WebAssembly on
 * one thread) never makes two at once.
 */
export function serveWorker(scope: WorkerScope,
  open: (init: unknown) => ProjectLike | Promise<ProjectLike>): void {
  let queue: Promise<void> = Promise.resolve();
  scope.addEventListener("message", (event: MessageEvent) => {
    const message = event.data as Partial<OpenMessage> | null;
    if (!message || message.type !== "folio-open" || typeof message.id !== "number" || !message.port) return;
    const { id, port, init } = message as OpenMessage;
    queue = queue.then(async () => {
      let answer: OpenedMessage;
      try {
        serveProject(port, await open(init));
        answer = { type: "folio-opened", id };
      } catch (e) {
        const error = e instanceof Error ? e : new Error(String(e));
        answer = { type: "folio-opened", id, error: { name: error.name, message: error.message } };
        port.close();
      }
      scope.postMessage(answer);
    });
  });
}

let nextOpen = 1;

/**
 * Opens a project in a core's worker whose entry calls `serveWorker`:
 * resolves to its client once the worker serves it, or rejects with the
 * `CoreError` its `open` failed with. `init` is what the worker's `open`
 * takes (structured-cloned; byte arrays in it are copied).
 */
export function openWorker(worker: WorkerLike, init: unknown = null): Promise<ProjectClient> {
  const id = nextOpen++;
  const channel = new MessageChannel();
  return new Promise<ProjectClient>((resolve, reject) => {
    const listener = (event: MessageEvent) => {
      const answer = event.data as OpenedMessage | null;
      if (!answer || answer.type !== "folio-opened" || answer.id !== id) return;
      worker.removeEventListener("message", listener);
      if ("error" in answer) {
        channel.port1.close();
        reject(new CoreError(answer.error.message, answer.error.name));
      } else {
        resolve(new ProjectClient(channel.port1));
      }
    };
    worker.addEventListener("message", listener);
    const message: OpenMessage = { type: "folio-open", id, port: channel.port2, init };
    worker.postMessage(message, [channel.port2]);
  });
}
