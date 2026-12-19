// The entry of Folio Studio's core process (SPEC §12.4, #140): an Electron
// utility process that loads the native addon (folio-node), opens the
// project the main process sends it and serves each renderer over a
// MessagePort with @folio/client's `serve`. It owns the buffers, the
// compiler, layout and components; the main process owns the disk.

import { createRequire } from "node:module";
import { serve } from "@folio/client";

import type { CoreMessage, MainMessage } from "../shared/messages.ts";
import { type Addon, StudioCore, windowApi } from "./studio-core.ts";

/** A port of Electron's main side (`MessagePortMain`), as far as this file uses it. */
interface MainPort {
  on(event: "message", listener: (event: { data: unknown }) => void): void;
  on(event: "close", listener: () => void): void;
  postMessage(message: unknown): void;
  start(): void;
  close(): void;
}

/** The utility process's link to the main process. */
interface ParentPort {
  on(event: "message", listener: (event: { data: MainMessage; ports: MainPort[] }) => void): void;
  postMessage(message: CoreMessage): void;
}

const parent = (process as unknown as { parentPort: ParentPort }).parentPort;
const send = (message: CoreMessage) => parent.postMessage(message);

/**
 * A `MessagePortMain` in the shape @folio/client's `serve` drives: its
 * messages are structured clones, so the byte arrays `serve` would
 * transfer are copied.
 */
function asMessagePort(port: MainPort): MessagePort {
  let handler: ((event: { data: unknown }) => void) | null = null;
  port.on("message", (event) => handler?.(event));
  port.start();
  const adapted = {
    get onmessage() { return handler; },
    set onmessage(h: ((event: { data: unknown }) => void) | null) { handler = h; },
    postMessage(message: unknown) { port.postMessage(message); },
    close() { port.close(); },
  };
  return adapted as unknown as MessagePort;
}

const addonPath = process.env.FOLIO_NODE_ADDON;
if (!addonPath) throw new Error("the main process names the addon in FOLIO_NODE_ADDON");
const addon = createRequire(import.meta.url)(addonPath) as Addon;
const core = new StudioCore(addon, send);
let windows = 0;

parent.on("message", ({ data, ports }) => {
  switch (data.type) {
    case "open":
      send({ type: "opened", name: data.name, error: core.open(data.name, data.files) });
      break;
    case "changed":
      core.changed(data.files);
      break;
    case "renderer": {
      const port = ports[0];
      if (!port) break;
      const stop = serve(asMessagePort(port), windowApi(core, ++windows));
      port.on("close", stop);
      break;
    }
  }
});

const { api, compiler } = addon.version();
send({ type: "ready", api, compiler });
