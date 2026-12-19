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

const listen = (channel: string) => (listener: Listener) => {
  ipcRenderer.on(channel, (_event, value: string) => listener(String(value)));
};

contextBridge.exposeInMainWorld("studio", Object.freeze({
  /** Asks the main process for a port to the core process, which arrives as a window message. */
  connect: () => ipcRenderer.send("studio:connect"),
  /** Asks for a project folder; resolves with an error message, or null once it opened. */
  openProject: (): Promise<string | null> => ipcRenderer.invoke("studio:open-project"),
  /** The project folder open, and what went wrong outside the window. */
  status: (): Promise<{ root: string | null; problem: string | null }> => ipcRenderer.invoke("studio:status"),
  /** Menu commands: zoom, save, undo and redo, and the Format menu's. */
  onCommand: listen("studio:command"),
  /** Problems outside the window: a file that could not be written, the core stopping. */
  onProblem: (listener: Listener) => {
    listen("studio:problem")(listener);
    listen("studio:core-exited")(listener);
  },
}));
