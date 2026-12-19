// The stand-in core in a Web Worker, as a host runs a core off the page's
// thread: the page sends a port, the worker serves the toy core's
// `EditorCore` on it, and answers `{ type: "text" }` with the core's text.

import { serveEditorCore } from "/editor/core.ts";
import { toyCore } from "/test/toy.mjs";

const core = toyCore({ "main.fol": "Folio\n\nSecond line\n" });
self.addEventListener("message", (event) => {
  const message = event.data;
  if (message.type === "open") serveEditorCore(message.port, core);
  else if (message.type === "text") self.postMessage({ type: "text", text: core.files.get("main.fol") });
});
