// What the preload script gives Folio Studio's window: the few calls that
// reach the main process (`window.studio`), and ports to the core process.

import type { DeclarableComponent } from "../shared/messages.ts";

/** What the preload script exposes (`preload.cts`). */
export interface Bridge {
  connect(): void;
  openProject(): Promise<string | null>;
  /** The project templates (#160), with the components each declares. */
  templates(): Promise<{ name: string; what: string; declares: string[] }[]>;
  /** The first-party components a new project can declare (D-1602-1). */
  components(): Promise<DeclarableComponent[]>;
  /** Studio's version, commit and system (#2029). */
  about(): Promise<string>;
  /** Starts a project from a template, declaring `components` too: resolves with an error message, or null. */
  newProject(name: string, components?: string[]): Promise<string | null>;
  status(): Promise<{ root: string | null; problem: string | null }>;
  onCommand(listener: (command: string) => void): void;
  onProblem(listener: (problem: string) => void): void;
  /** Asks the window for what it still holds before it closes or another project opens (#2033). */
  onFlush(listener: (core: boolean) => Promise<string[]>): void;
  /** Presents a variant's slides (#154), from a slide and step where given (#1571). */
  present(variant: string | null, start?: { slide: number; step: number; part?: number } | null): void;
  /** The presentation this window started has ended, however it was ended. */
  onPresentationEnded(listener: () => void): void;
  /** Asks for an image or a data file to bring into the project (#160). */
  chooseFile(kind: "image" | "data"): Promise<{ name: string; bytes: Uint8Array; taken: string[] } | { error: string } | null>;
}

declare global {
  interface Window {
    studio: Bridge;
  }
}

// Those waiting for a port to the core, served one port each, in the order
// they asked: the main process answers each `connect` with one port.
const waiting: ((port: MessagePort) => void)[] = [];
window.addEventListener("message", (event: MessageEvent) => {
  const data = event.data as { type?: string } | null;
  if (event.source !== window || event.origin !== window.location.origin) return;
  if (data?.type !== "studio:core-port" || !event.ports[0]) return;
  const next = waiting.shift();
  // A port nobody waits for is closed, so the core lets its window go.
  if (next) next(event.ports[0]);
  else event.ports[0].close();
});

/** A port to the core, which the preload script hands over as a window message. */
export function corePort(): Promise<MessagePort> {
  return new Promise((resolve) => {
    waiting.push(resolve);
    window.studio.connect();
  });
}
