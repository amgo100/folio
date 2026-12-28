// The entry of Folio Studio's core process (SPEC §12.4, #140): an Electron
// utility process that loads the native addon (folio-node), opens the
// project the main process sends it and serves each renderer over a
// MessagePort with @folio/client's `serve`. It owns the buffers, the
// compiler, layout and components; the main process owns the disk.

import { createRequire } from "node:module";
import { serve } from "@folio/client";

import type { CoreMessage, MainMessage, SlideStep } from "../shared/messages.ts";
import { type Addon, AUTOSAVE_IDLE, StudioCore } from "./studio-core.ts";
import { windowApi } from "./window-api.ts";
import { Presentation } from "./present.ts";
import { dictionaryFolder, loadDictionaries } from "./dictionaries.ts";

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
loadDictionaries(addon, dictionaryFolder(addonPath));
const core = new StudioCore(addon, send,
  // Off for tests of what is not saved yet.
  process.env.FOLIO_STUDIO_AUTOSAVE === "off" ? null : AUTOSAVE_IDLE);
let windows = 0;
let presentation: { id: number; running: Presentation } | null = null;

/** Presentation `id` of `variant`, started where it does not run; the one running before ends. */
function presenting(id: number, variant: string | null, start: SlideStep | null): Presentation {
  if (presentation?.id === id) return presentation.running;
  presentation?.running.end();
  presentation = null;
  const make = addon.PresentSession;
  if (!make) throw new Error("this addon cannot present: it has no PresentSession");
  const host = {
    get project() { return core.openProject; },
    get sourcesRevision() { return core.sourcesRevision; },
    get epoch() { return core.projectEpoch; },
  };
  const started = new Presentation(host, (project, v) => new make(project as never, v), variant, start);
  started.onEnd = () => {
    if (presentation?.running === started) presentation = null;
    // Its windows close, where the main process has not closed them.
    send({ type: "presentation-ended", id });
  };
  presentation = { id, running: started };
  return started;
}

parent.on("message", ({ data, ports }) => {
  switch (data.type) {
    case "open":
      send({ type: "opened", name: data.name, error: core.open(data.name, data.files, data.held ?? []) });
      break;
    case "changed":
      core.changed(data.files);
      break;
    case "done":
      core.done(data.id, data.error);
      break;
    case "wrote":
      core.wrote(data.path, data.id, data.error, data.changed);
      break;
    case "save-all": {
      const { id } = data;
      void core.saveAll(data.over).then((unsaved) => send({ type: "saved-all", id, unsaved }));
      break;
    }
    case "template-files": {
      const { id } = data;
      try {
        // Components are declared from API 0.2.48 (D-1602-1): an older
        // addon cannot, and a project without them would not build.
        if (!addon.templateFiles || (data.components.length > 0 && !addon.components)) {
          throw new Error("this Folio core cannot declare components in a new project");
        }
        const files = addon.templateFiles(data.name, data.project, null, data.components);
        send({ type: "template-files", id, files, error: null });
      } catch (e) {
        send({ type: "template-files", id, files: null, error: e instanceof Error ? e.message : String(e) });
      }
      break;
    }
    case "renderer": {
      const port = ports[0];
      if (!port) break;
      const window = ++windows;
      const stop = serve(asMessagePort(port), windowApi(core, window));
      port.on("close", () => {
        stop();
        core.left(window);
      });
      break;
    }
    case "present-end":
      if (presentation?.id === data.id) presentation.running.end();
      break;
    case "present": {
      const [control, calls] = ports;
      if (!control || !calls) break;
      try {
        presenting(data.id, data.variant, data.start ?? null).attach(data.role, control, calls);
      } catch (e) {
        // The window shows why nothing is presented; Escape closes it.
        control.postMessage({ type: "error", message: e instanceof Error ? e.message : String(e) });
        control.close();
        calls.close();
      }
      break;
    }
  }
});

const { api, compiler, commit = null } = addon.version();
// Templates from API 0.2.31 (#160); an older addon offers none. Components
// a new project can declare from API 0.2.48 (D-1602-1).
send({ type: "ready", api, compiler, commit, templates: addon.templates?.() ?? [], components: addon.components?.() ?? [] });
