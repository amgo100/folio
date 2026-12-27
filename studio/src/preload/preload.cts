// The preload script of Studio's windows: sandboxed, so CommonJS with only
// Electron's renderer modules. It hands the page its port to the core
// process and a few calls to the main process, and nothing of Node.

const { contextBridge, ipcRenderer } = require("electron") as typeof import("electron");

type Listener = (value: string) => void;

// The port arrives here, in the isolated world; it reaches the page's world
// by a message to the window, which may carry ports.
ipcRenderer.on("studio:core-port", (event) => {
  window.postMessage({ type: "studio:core-port" }, window.location.origin, event.ports);
});

// A presentation window's two ports (#154), to the session controller and
// for its glyphs.
ipcRenderer.on("studio:present-ports", (event, role: string) => {
  window.postMessage({ type: "studio:present-ports", role: String(role) }, window.location.origin, event.ports);
});

let flushed: ((core: boolean) => Promise<string[]>) | null = null;
ipcRenderer.on("studio:flush", (_event, id: number, core: boolean) => {
  // A page still starting holds nothing; one that fails to hand over what
  // it holds answers null, which Studio asks about.
  void Promise.resolve(flushed?.(core) ?? []).catch(() => null).then((unsaved) => ipcRenderer.send("studio:flushed", id, unsaved));
});

const listen = (channel: string) => (listener: Listener) => {
  ipcRenderer.on(channel, (_event, value: string) => listener(String(value)));
};

contextBridge.exposeInMainWorld("studio", Object.freeze({
  /** Asks the main process for a port to the core process, which arrives as a window message. */
  connect: () => ipcRenderer.send("studio:connect"),
  /** Asks for a project folder; resolves with an error message, or null once it opened. */
  openProject: (): Promise<string | null> => ipcRenderer.invoke("studio:open-project"),
  /** The project templates (#160), each its name, what it makes and the components it declares. */
  templates: (): Promise<{ name: string; what: string; declares: string[] }[]> => ipcRenderer.invoke("studio:templates"),
  /** Studio's version, commit and system, as a report of a problem names them (#2029). */
  about: (): Promise<string> => ipcRenderer.invoke("studio:about"),
  /** The first-party components a new project can declare (D-1602-1), with what each offers. */
  components: (): Promise<{ name: string; version: string; elements: string[]; properties: string[]; constants: number }[]> =>
    ipcRenderer.invoke("studio:components"),
  /**
   * Starts a project from a template: asks for a folder, writes the
   * template there, declaring the first-party `components` too, and opens
   * it; resolves with an error message, or null.
   */
  newProject: (name: string, components: string[] = []): Promise<string | null> =>
    ipcRenderer.invoke("studio:new-project", name, components),
  /** Asks for an image or a data file to bring into the project (#160): its name and bytes. */
  chooseFile: (kind: "image" | "data"): Promise<{ name: string; bytes: Uint8Array; taken: string[] } | { error: string } | null> =>
    ipcRenderer.invoke("studio:choose-file", kind),
  /** The project folder open, and what went wrong outside the window. */
  status: (): Promise<{ root: string | null; problem: string | null }> => ipcRenderer.invoke("studio:status"),
  /** Presents a variant's slides in presentation mode (#154). */
  present: (variant: string | null, start?: { slide: number; step: number } | null) =>
    ipcRenderer.send("studio:present", variant, start ?? null),
  /** The presentation ended: Escape, a window of it closed, or the core ended it. */
  onPresentationEnded: listen("studio:presentation-ended"),
  /** Ends the presentation, from one of its windows. */
  endPresentation: () => ipcRenderer.send("studio:present-end"),
  /**
   * The window is about to close or another project to open (#2033): the
   * listener hands the core what the window still holds and resolves with
   * the files it shows as unsaved. `core`: whether the core still runs.
   */
  onFlush: (listener: (core: boolean) => Promise<string[]>) => {
    flushed = listener;
  },
  /** Menu commands: zoom, save, undo and redo, and the Format menu's. */
  onCommand: listen("studio:command"),
  /** Problems outside the window: a file that could not be written, the core stopping. */
  onProblem: (listener: Listener) => {
    listen("studio:problem")(listener);
    listen("studio:core-exited")(listener);
  },
}));
