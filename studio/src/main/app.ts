// Folio Studio's main process (SPEC §12.4, #145): windows and menus, the
// project folder (read, watched, written), the core process and the
// MessagePort between each window's renderer and it.

import { existsSync } from "node:fs";
import { readdir, readFile, stat } from "node:fs/promises";
import { createRequire } from "node:module";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  app, BrowserWindow, dialog, ipcMain, Menu, MessageChannelMain, session, shell, systemPreferences, utilityProcess,
  type MenuItemConstructorOptions, type UtilityProcess,
} from "electron";

import { type CoreMessage, type DeclarableComponent, type MainMessage, slideStep, type Template, type Unsaved } from "../shared/messages.js";
import {
  autosaveProjectFile, ChangedOnDisk, MAX_FILE, ProjectWatcher, readProject, createProjectFile, removeProjectFile, renameProjectFile, writeOutput, writeProjectFile, writeTemplate,
} from "./project.js";
import { registerScheme, serveApp } from "./protocol.js";
import { guardContents, hardenSession, ORIGIN, webPreferences } from "./security.js";
import { PresentWindows } from "./present.js";

const here = dirname(fileURLToPath(import.meta.url));
const dist = join(here, "..");

/** How Studio starts. */
export interface StudioOptions {
  /** A project folder to open at start. */
  project?: string;
  /** Whether to show the first window. */
  show?: boolean;
  /** Opens a link in the system browser: `shell.openExternal` unless a test gives its own. */
  openExternal?: (url: string) => void;
}

/** Commands the menus send to a renderer. */
export type Command = "new-project" | "settings" | "insert-image" | "import-data" | "insert-reference" | "insert-table" | "set-label" | "document-properties" | "zoom-in" | "formula" | "present" | "zoom-out" | "zoom-reset" | "save" | "export" | "export-all" | "palette" | "toggle-navigator" | "toggle-panels" | "toggle-dock" | "undo" | "redo"
  | "strong" | "emph" | "paragraph" | "heading-1" | "heading-2" | "heading-3" | "list" | "enum" | "indent" | "outdent"
  | "row-above" | "row-below" | "row-delete" | "column-left" | "column-right" | "column-delete"
  | "cells-merge" | "cell-split" | "define-value" | "define-function" | "about";

/**
 * Finds the addon: `FOLIO_NODE_ADDON`, else the prebuilt `@folio/node`
 * package (`scripts/addon/`, `docs/addon.md`) where it is installed.
 */
export function findAddon(): string | null {
  const named = process.env.FOLIO_NODE_ADDON;
  if (named) return resolve(named);
  try {
    return createRequire(import.meta.url).resolve("@folio/node");
  } catch {
    return null;
  }
}

/** How long the windows, the core and the disk have to save what is unsaved before Studio asks, in ms. */
const ANSWER_LIMIT = 10_000;
/** How long a window has of that to hand over what it holds, in ms: the core saves what it has all the same. */
const WINDOW_LIMIT = 5_000;

/** What saving everything left: the files not saved, and whether a window did not answer, or could not hand over what it holds. */
interface Left { unsaved: Unsaved[]; silent: boolean }

/** `promise`, or null once `ms` have passed. */
async function within<T>(promise: Promise<T>, ms: number): Promise<T | null> {
  let timer: NodeJS.Timeout | undefined;
  try {
    return await Promise.race([promise, new Promise<null>((done) => { timer = setTimeout(() => done(null), ms); })]);
  } finally {
    clearTimeout(timer);
  }
}

/**
 * What a report of a problem names (#2029): Folio's version and the commit
 * it was built from, the system and Electron. The compiler's version is
 * Studio's own, as both are built from one commit.
 */
export function aboutText(built: { compiler: string; commit: string | null } | null, system: string, electron: string | undefined): string {
  const folio = built ? `Folio ${built.compiler}${built.commit ? ` (${built.commit.slice(0, 12)})` : " (built without its commit)"}`
    : "Folio's compiler did not start";
  return `${folio}\nSystem: ${system}\nElectron: ${electron ?? "unknown"}`;
}

/** The running app: one core process, one project, its windows. */
export class Studio {
  core: UtilityProcess | null = null;
  root: string | null = null;
  readonly windows = new Set<BrowserWindow>();
  /** The web preferences each window was made with, which the smoke test checks. */
  readonly preferences = new WeakMap<BrowserWindow, Electron.WebPreferences>();
  private watcher: ProjectWatcher | null = null;
  /** Settles when the core has loaded the addon, or failed to. */
  private ready: Promise<void> = Promise.reject(new Error("the core process has not started"));
  // The writes of each file, one after another.
  private writes = new Map<string, Promise<void>>();
  private opening: Promise<void> = Promise.resolve();
  private opened: ((message: Extract<CoreMessage, { type: "opened" }>) => void) | null = null;
  /** The last thing that went wrong outside a window, for the windows to show. */
  problem: string | null = null;
  /** The project templates, as the core gave them when it was ready (#160). */
  templates: Template[] = [];
  /** The compiler in the addon and the commit it was built from, as the core gave them. */
  private built: { compiler: string; commit: string | null } | null = null;
  /** The first-party components a new project can declare, as the core gave them (D-1602-1). */
  components: DeclarableComponent[] = [];
  /** The template files asked of the core, by id, each waiting for its answer. */
  private templateFiles = new Map<number, (answer: { files: { path: string; text: string }[] | null; error: string | null }) => void>();
  private templateFilesId = 0;

  // ---- What ends a session: a window closing, quitting, another project (#2033) ----

  /** Whether everything is saved, or given up, and Studio may close. */
  private ended = false;
  private quitting = false;
  /** The windows on their way to close, and those whose page is up. */
  private readonly closing = new WeakSet<BrowserWindow>();
  private readonly up = new WeakSet<Electron.WebContents>();
  /** One end at a time: each may ask. */
  private leaving: Promise<unknown> = Promise.resolve();
  /** What was asked of the windows (`flush`) and the core (`save-all`), by id. */
  private readonly flushes = new Map<number, (unsaved: string[] | null) => void>();
  private readonly saves = new Map<number, (unsaved: Unsaved[] | null) => void>();
  private asked = 0;
  /** How many buffers' saves the core sent to be written. */
  private saved = 0;

  private readonly options: StudioOptions;

  constructor(options: StudioOptions) {
    this.options = options;
    this.presenting = new PresentWindows(join(dist, "preload", "preload.cjs"),
      (message, ports) => this.core?.postMessage(message, ports), options.show ?? true);
    this.ready.catch(() => {});
  }

  /** Starts the app: call once, before `app` is ready. */
  start(): void {
    // Every renderer sandboxed, unless the operating system's sandbox is
    // switched off (`--no-sandbox`, as for a test run as root), where
    // Chromium cannot start sandboxed processes at all. Each window's own
    // `sandbox` preference stands either way.
    if (!app.commandLine.hasSwitch("no-sandbox")) app.enableSandbox();
    // Chromium holds a renderer's other tasks back after an input event
    // until it has drawn a frame, so the core's answer to a keystroke waited
    // for the next vsync before the page could take it: about a frame more
    // between key and pixels (#147). Studio's windows draw what the core
    // answers, so its answers are let through.
    const disabled = app.commandLine.getSwitchValue("disable-features");
    app.commandLine.appendSwitch("disable-features",
      [disabled, "DeferRendererTasksAfterInput"].filter(Boolean).join(","));
    registerScheme();
    app.on("web-contents-created", (_event, contents) => {
      const open = this.options.openExternal ?? ((url: string) => void shell.openExternal(url));
      guardContents(contents, open);
    });
    app.on("window-all-closed", () => app.quit());
    let written: "no" | "waiting" | "yes" = "no";
    app.on("before-quit", (event) => {
      // What is unsaved is saved first, or Studio asks (#2033). An update
      // is installed on `quit` (`update.ts`), so after this too.
      if (!this.ended) {
        event.preventDefault();
        if (this.quitting) return;
        this.quitting = true;
        void this.leave([...this.windows], "Quit").finally(() => { this.quitting = false; }).then((left) => {
          if (left === null) return;
          this.ended = true;
          // Not closed by `quit`, which a page may hold up (`beforeunload`).
          for (const window of [...this.windows]) window.destroy();
          app.quit();
        });
        return;
      }
      this.watcher?.close();
      // Writes still on their way finish first, but a disk that does not
      // answer does not keep Studio open.
      // Asked to quit again meanwhile (the last window closed), it still waits.
      if (written === "waiting" || (written === "no" && this.writes.size > 0)) {
        event.preventDefault();
        if (written === "waiting") return;
        written = "waiting";
        void within((async () => {
          while (this.writes.size > 0) await Promise.allSettled([...this.writes.values()]);
        })(), ANSWER_LIMIT).then(() => {
          written = "yes";
          app.quit();
        });
        return;
      }
      this.core?.kill();
    });
    ipcMain.on("studio:flushed", (_event, id: unknown, unsaved: unknown) => {
      this.flushes.get(Number(id))?.(Array.isArray(unsaved) ? unsaved.map(String) : null);
    });
    ipcMain.handle("studio:open-project", async (event) => {
      const owner = BrowserWindow.fromWebContents(event.sender) ?? undefined;
      return this.chooseProject(owner);
    });
    ipcMain.handle("studio:templates", async () => {
      await this.ready.catch(() => {});
      return this.templates.map(({ name, what, declares }) => ({ name, what, declares: declares ?? [] }));
    });
    ipcMain.handle("studio:about", async () => {
      await this.ready.catch(() => {});
      return aboutText(this.built, `${process.platform} ${process.getSystemVersion()} ${process.arch}`, process.versions.electron);
    });
    ipcMain.handle("studio:components", async () => {
      await this.ready.catch(() => {});
      return this.components;
    });
    ipcMain.handle("studio:new-project", async (event, name: unknown, components: unknown) => {
      const owner = BrowserWindow.fromWebContents(event.sender) ?? undefined;
      const chosen = Array.isArray(components) ? components.filter((c): c is string => typeof c === "string") : [];
      return this.newProject(String(name), owner, chosen);
    });
    ipcMain.handle("studio:choose-file", async (event, kind: unknown) => {
      const owner = BrowserWindow.fromWebContents(event.sender) ?? undefined;
      return this.chooseFile(kind === "image" ? "image" : "data", owner);
    });
    ipcMain.on("studio:connect", (event) => {
      this.up.add(event.sender);
      this.connect(event.sender);
    });
    ipcMain.handle("studio:status", () => ({ root: this.root, problem: this.problem }));
    // Presentation mode (#154): a window asks to present its variant, and
    // a presentation window to end it.
    ipcMain.on("studio:present", (event, variant: unknown, start: unknown) => {
      if (this.presenting.owns(event.sender)) return;
      if (!this.root) return;
      if (!this.core) {
        this.report(this.problem ?? "The Folio core is not running: nothing can be presented.");
        return;
      }
      const window = event.sender;
      this.presenting.start(typeof variant === "string" ? variant : null, slideStep(start), () => {
        if (!window.isDestroyed()) window.send("studio:presentation-ended");
      });
    });
    ipcMain.on("studio:present-end", (event) => {
      if (this.presenting.owns(event.sender)) this.presenting.end();
    });
  }

  /** Presentation mode's windows. */
  readonly presenting: PresentWindows;

  /** Once the app is ready: the session, the core and the first window. */
  async whenReady(): Promise<BrowserWindow> {
    await app.whenReady();
    hardenSession(session.defaultSession, async () =>
      // macOS asks the user itself, once, before an app may use the camera.
      process.platform !== "darwin" || systemPreferences.askForMediaAccess("camera"));
    // The renderer's modules are built into its directory (`scripts/build.mjs`).
    serveApp(session.defaultSession, { renderer: join(dist, "renderer"), modules: {} });
    Menu.setApplicationMenu(this.menu());
    this.startCore();
    const window = this.openWindow();
    if (this.options.project) await this.open(this.options.project);
    return window;
  }

  /** Opens a window on the app's page. */
  openWindow(): BrowserWindow {
    const preferences = webPreferences(join(dist, "preload", "preload.cjs"));
    const window = new BrowserWindow({
      width: 1100,
      height: 900,
      show: this.options.show ?? true,
      title: "Folio Studio",
      backgroundColor: "#e8e8e8",
      webPreferences: preferences,
    });
    this.windows.add(window);
    this.ended = false;
    window.on("close", (event) => {
      // Closed by the system or the user: `closeWindow` closes it once
      // nothing is lost by it.
      if (this.ended) return;
      event.preventDefault();
      if (this.closing.has(window)) return;
      this.closing.add(window);
      void this.closeWindow(window).finally(() => this.closing.delete(window));
    });
    this.preferences.set(window, preferences);
    window.on("closed", () => this.windows.delete(window));
    void window.loadURL(`${ORIGIN}/index.html`);
    return window;
  }

  /** Closes a window once what it holds unsaved is saved, or given up. */
  private async closeWindow(window: BrowserWindow): Promise<void> {
    if (await this.leave([window], "Close") === null || window.isDestroyed()) return;
    if (this.windows.size === 1) this.ended = true;
    // Not `close`, which a page that does not answer could hold up.
    window.destroy();
  }

  /**
   * Before `windows` close or another project opens: saves what is unsaved
   * (#2033), and asks only where that would lose something, a file that
   * could not be written, one that changed on disk under unsaved edits, or
   * a core that does not answer. Null where the session goes on.
   */
  private leave(windows: BrowserWindow[], how: "Close" | "Quit" | "Open"): Promise<"saved" | "lost" | null> {
    const left = this.leaving.then(() => this.leaveNow(windows, how));
    this.leaving = left.catch(() => {});
    return left;
  }

  private async leaveNow(windows: BrowserWindow[], how: "Close" | "Quit" | "Open"): Promise<"saved" | "lost" | null> {
    if (!this.root) return "saved";
    // The files the user said to save over what is on disk now.
    let over: string[] = [];
    for (;;) {
      const open = windows.filter((w) => !w.isDestroyed());
      const left: Left | null = await within(this.saveAll(open, over), ANSWER_LIMIT);
      const unsaved = left?.unsaved ?? [];
      if (left && unsaved.length === 0 && !left.silent) return "saved";
      const late = !left || left.silent;
      const changed = unsaved.filter((u) => u.reason === "changed").map((u) => u.path);
      const go = `${how} Without Saving`;
      const again = changed.length > 0 ? "Save Anyway" : "Try Again";
      const question = {
        type: "warning" as const,
        title: "Folio Studio",
        message: unsaved.length > 0 ? "Some changes are not saved." : "Folio Studio could not save your changes in time.",
        detail: [
          ...unsaved.map((u) => (u.reason === "changed"
            ? `${u.path} changed on disk while it had unsaved changes here. Saving replaces what is on disk.`
            : `${u.path} was not saved: ${u.message}.`)),
          ...(late ? ["What you typed last may be lost."] : []),
        ].join("\n"),
        buttons: [again, go, "Cancel"],
        defaultId: 0,
        cancelId: 2,
        noLink: true,
      };
      const owner = open[0];
      const { response } = await (owner && !owner.isDestroyed()
        ? dialog.showMessageBox(owner, question) : dialog.showMessageBox(question));
      if (response === 1) return "lost";
      if (response !== 0) return null;
      over = changed;
    }
  }

  /**
   * What is not saved after the windows hand the core what they hold and
   * the core saves its buffers. While another window stays open, the core
   * keeps the buffers and saves them as before.
   */
  private async saveAll(windows: BrowserWindow[], over: string[]): Promise<Left> {
    // A window that hangs keeps no other window's text, nor the core's, from being saved.
    const typed = await Promise.all(windows.map((w) => within(this.flush(w), WINDOW_LIMIT)));
    const silent = typed.includes(null);
    if (this.core) {
      if (windows.length > 0 && !this.quitting && [...this.windows].some((w) => !windows.includes(w))) return { unsaved: [], silent };
      const id = ++this.asked;
      const unsaved = await new Promise<Unsaved[] | null>((done) => {
        this.saves.set(id, done);
        this.send({ type: "save-all", id, over });
      });
      this.saves.delete(id);
      if (unsaved) return { unsaved, silent };
    }
    // Without the core, its buffers are gone: only the windows know what they showed.
    const paths = new Set(typed.flatMap((t) => t ?? []));
    return { silent, unsaved: [...paths].map((path) => ({ path, reason: "failed",
      message: "the Folio core stopped, so Studio cannot save it. Cancel to copy your text from the window" })) };
  }

  /** Has a window hand the core every edit it still holds; answers the files it shows as unsaved, or null where it could not hand them over. */
  private async flush(window: BrowserWindow): Promise<string[] | null> {
    const contents = window.webContents;
    if (!this.up.has(contents) || contents.isCrashed()) return [];
    const id = ++this.asked;
    let gone = () => {};
    try {
      return await new Promise<string[] | null>((done) => {
        gone = () => done([]);
        this.flushes.set(id, done);
        contents.once("render-process-gone", gone);
        contents.once("destroyed", gone);
        contents.send("studio:flush", id, this.core !== null);
      });
    } finally {
      this.flushes.delete(id);
      if (!contents.isDestroyed()) {
        contents.off("render-process-gone", gone);
        contents.off("destroyed", gone);
      }
    }
  }

  /**
   * Opens a project folder: its files go to the core, and once it opens it
   * is watched. The project open before is saved first (`leave`), and stays
   * open where its user cancels or the folder cannot be read. Answers why
   * it did not open, or null. `given`: the user gave up what is unsaved.
   */
  async open(root: string, given = false): Promise<string | null> {
    // One open at a time: the core answers each in turn.
    const opening = this.opening.then(() => this.openNow(root, given));
    this.opening = opening.then(() => {}, () => {});
    return opening;
  }

  private async openNow(root: string, given: boolean): Promise<string | null> {
    root = resolve(root);
    const name = basename(root);
    let error: string | null;
    try {
      await this.ready;
      if (!this.core) return this.problem;
      let held: string[] = [];
      let files: Awaited<ReturnType<typeof readProject>> = [];
      for (;;) {
        const left = given ? "lost" : await this.leave([...this.windows], "Open");
        if (left === null) return null;
        const saved = this.saved;
        held = [];
        try {
          files = await readProject(root, held);
        } catch (e) {
          if (!this.root) throw e;
          return e instanceof Error ? e.message : String(e);
        }
        // What was typed while the folder was read is saved too, and the
        // folder, which may be the same one, read again.
        // `leave` asks about what that could not save.
        if (left === "lost" || !this.root) break;
        const again = await within(this.saveAll([...this.windows], []), ANSWER_LIMIT);
        if (again?.unsaved.length === 0 && !again.silent && this.saved === saved) break;
      }
      // The old project's changes stop before the new one goes to the core.
      this.watcher?.close();
      this.watcher = null;
      const opened = new Promise<Extract<CoreMessage, { type: "opened" }>>((done) => { this.opened = done; });
      this.send({ type: "open", name, files, held });
      error = (await opened).error;
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    }
    this.root = error === null ? root : null;
    this.problem = error;
    if (error === null) {
      this.watcher = new ProjectWatcher(root, (changed) => this.send({ type: "changed", files: changed }),
        (problem) => this.report(problem));
      app.addRecentDocument(root);
    }
    for (const window of this.windows) window.setTitle(error === null ? `${name} — Folio Studio` : "Folio Studio");
    return error;
  }

  /** Sends a command to the focused window's renderer. */
  command(command: Command): void {
    BrowserWindow.getFocusedWindow()?.webContents.send("studio:command", command);
  }

  private async chooseProject(owner?: BrowserWindow): Promise<string | null> {
    const options = { title: "Open a Folio project", properties: ["openDirectory" as const] };
    const chosen = owner ? await dialog.showOpenDialog(owner, options) : await dialog.showOpenDialog(options);
    const folder = chosen.filePaths[0];
    if (chosen.canceled || !folder) return null;
    if (!existsSync(join(folder, "folio.toml"))) {
      return `${folder} has no folio.toml: open a project's folder`;
    }
    return this.open(folder);
  }

  /**
   * Starts a project from a template (#160): asks for a folder, writes the
   * template's files there as `folio new` does, its manifest declaring the
   * first-party `components` too (D-1602-1), and opens it. Answers why it
   * did not, or null; a cancelled choice answers null and opens nothing.
   */
  async newProject(name: string, owner?: BrowserWindow, components: string[] = []): Promise<string | null> {
    await this.ready.catch(() => {});
    const template = this.templates.find((t) => t.name === name);
    if (!template) return this.problem ?? `There is no template ${name}.`;
    const options = {
      title: `Choose a folder for the new project (${template.what})`,
      buttonLabel: "Create Project Here",
      properties: ["openDirectory" as const, "createDirectory" as const, "promptToCreate" as const],
    };
    const chosen = owner ? await dialog.showOpenDialog(owner, options) : await dialog.showOpenDialog(options);
    const folder = chosen.filePaths[0];
    if (chosen.canceled || !folder) return null;
    const unknown = components.filter((c) => !this.components.some((d) => d.name === c));
    if (unknown.length > 0) return `There is no component ${unknown.join(", ")} to declare.`;
    let files = template.files;
    if (components.length > 0) {
      // The core writes them into the manifest, which it reads as `folio` does.
      const made = await this.askTemplateFiles(name, resolve(folder), components);
      if (!made.files) return `The project was not created: ${made.error ?? "the Folio core stopped"}.`;
      files = made.files;
    }
    // Asked before the folder is written, so that a cancel leaves it as it is.
    const left = await this.leave([...this.windows], "Open");
    if (left === null) return null;
    const problem = await writeTemplate(resolve(folder), files);
    return problem ?? this.open(folder, left === "lost");
  }

  /** Asks the core for a template's files declaring `components` (D-1602-1). */
  private askTemplateFiles(name: string, project: string, components: string[]):
    Promise<{ files: { path: string; text: string }[] | null; error: string | null }> {
    if (!this.core) return Promise.resolve({ files: null, error: this.problem ?? "the Folio core is not running" });
    const id = ++this.templateFilesId;
    return new Promise((done) => {
      this.templateFiles.set(id, done);
      this.send({ type: "template-files", id, name, project, components });
    });
  }

  /**
   * Asks for a file to bring into the project (#160): an image, or a data
   * file a script reads. Answers its name and bytes, which the window hands
   * the core to write into the project; null where none was chosen.
   */
  async chooseFile(kind: "image" | "data", owner?: BrowserWindow):
    Promise<{ name: string; bytes: Uint8Array; taken: string[] } | { error: string } | null> {
    const root = this.root;
    if (!root) return { error: "No project is open." };
    // What `assets/` holds on disk, so that no file there is replaced.
    let taken: string[] = [];
    try {
      const info = await stat(join(root, "assets"));
      if (!info.isDirectory()) return { error: `${join(root, "assets")} is not a folder: files are brought into assets/.` };
      taken = (await readdir(join(root, "assets"))).map((n) => `assets/${n}`);
    } catch {
      // No `assets/` yet.
    }
    const filters = kind === "image"
      ? [{ name: "Images", extensions: ["png", "jpg", "jpeg", "webp", "gif", "svg", "pdf"] }]
      : [{ name: "Data files", extensions: ["csv", "json", "yaml", "yml", "toml", "bib", "txt"] }];
    const options = {
      title: kind === "image" ? "Insert an image" : "Import a data file",
      properties: ["openFile" as const],
      filters: [...filters, { name: "All files", extensions: ["*"] }],
    };
    const chosen = owner ? await dialog.showOpenDialog(owner, options) : await dialog.showOpenDialog(options);
    const file = chosen.filePaths[0];
    if (chosen.canceled || !file) return null;
    const size = (await stat(file)).size;
    if (size > MAX_FILE) return { error: `${basename(file)} is larger than ${MAX_FILE / 1024 / 1024} MB` };
    return { name: basename(file), bytes: new Uint8Array(await readFile(file)), taken };
  }

  private startCore(): void {
    const addon = findAddon();
    if (!addon) {
      this.problem = "The Folio core (folio-node) was not found: set FOLIO_NODE_ADDON to the path of "
        + "folio.node, or install the @folio/node package (docs/addon.md).";
      this.ready = Promise.reject(new Error(this.problem));
      this.ready.catch(() => {});
      return;
    }
    const core = utilityProcess.fork(join(dist, "core", "core.js"), [], {
      serviceName: "Folio core",
      env: { ...process.env, FOLIO_NODE_ADDON: addon },
      stdio: "inherit",
    });
    this.core = core;
    this.ready = new Promise((done, fail) => {
      core.on("message", (message: CoreMessage) => {
        if (message.type === "ready") {
          this.built = { compiler: message.compiler, commit: message.commit };
          this.templates = message.templates;
          this.components = message.components ?? [];
          done();
        }
        else this.fromCore(message);
      });
      // A core that stops before it is ready, as when the addon does not load.
      core.on("exit", (code) => fail(new Error(`The Folio core stopped (exit code ${code}).`)));
    });
    this.ready.catch(() => {});
    core.on("exit", (code) => {
      if (this.core !== core) return;
      this.core = null;
      this.problem = `The Folio core stopped (exit code ${code}).`;
      // Its presentation's windows have nothing more to show.
      this.presenting.end();
      // An open the core will not answer now.
      this.opened?.({ type: "opened", name: "", error: this.problem });
      this.opened = null;
      // Nor template files.
      for (const done of this.templateFiles.values()) done({ files: null, error: this.problem });
      this.templateFiles.clear();
      // Nor saves.
      for (const done of this.saves.values()) done(null);
      for (const window of this.windows) window.webContents.send("studio:core-exited", this.problem);
    });
  }

  private fromCore(message: CoreMessage): void {
    const root = this.root;
    switch (message.type) {
      case "opened":
        this.opened?.(message);
        this.opened = null;
        break;
      case "write":
        if (root) {
          const { path, bytes, id, over } = message;
          const watcher = this.watcher;
          this.saved += 1;
          this.queue(path, async () => {
            let error: string | null = null;
            let changed = false;
            try {
              if (over === undefined) await writeProjectFile(root, path, bytes);
              else await autosaveProjectFile(root, path, bytes, over);
              // Before the core hears of it, so that nothing read earlier follows.
              // Not where the write failed: the file's older text would take
              // the place of what was saved.
              watcher?.touch(path);
            } catch (e) {
              error = e instanceof Error ? e.message : String(e);
              changed = e instanceof ChangedOnDisk;
              // The windows say of a change on disk themselves.
              if (!changed) throw e;
            } finally {
              this.send({ type: "wrote", path, id, error, changed });
            }
          });
        }
        break;
      case "remove":
        if (root) this.queue(message.path, () => removeProjectFile(root, message.path));
        break;
      case "create":
      case "export":
      case "rename": {
        // Answered either way, so that the core knows whether to take it.
        const { id } = message;
        const answer = (error: string | null) => this.send({ type: "done", id, error });
        if (!root) {
          answer("no project is open");
        } else if (message.type === "create" || message.type === "export") {
          const { path, bytes } = message;
          const write = message.type === "create"
            ? () => createProjectFile(root, path, bytes)
            : () => writeOutput(root, path, bytes, message.read);
          this.queue(path, () => write().then(() => answer(null), (e: unknown) => answer(String(e instanceof Error ? e.message : e))));
        } else {
          const { from, to } = message;
          this.queueBoth(from, to, () => renameProjectFile(root, from, to).then(() => answer(null), (e: unknown) => answer(String(e instanceof Error ? e.message : e))));
        }
        break;
      }
      case "saved-all":
        this.saves.get(message.id)?.(message.unsaved);
        break;
      case "presentation-ended":
        this.presenting.ended(message.id);
        break;
      case "template-files": {
        const done = this.templateFiles.get(message.id);
        this.templateFiles.delete(message.id);
        done?.({ files: message.files, error: message.error });
        break;
      }
    }
  }

  /** Runs a write of a file after the writes of it before, in order. */
  private queue(path: string, write: () => Promise<void>): void {
    const before = this.writes.get(path) ?? Promise.resolve();
    const next = before.then(write).catch((e: unknown) => this.report(e));
    this.writes.set(path, next);
    void next.then(() => {
      if (this.writes.get(path) === next) this.writes.delete(path);
    });
  }

  /** Runs a step on two files after the writes of both before, and before what follows on either. */
  private queueBoth(a: string, b: string, step: () => Promise<void>): void {
    const before = Promise.all([this.writes.get(a), this.writes.get(b)]);
    const next = before.then(step).catch((e: unknown) => this.report(e));
    for (const path of [a, b]) {
      this.writes.set(path, next);
      void next.then(() => {
        if (this.writes.get(path) === next) this.writes.delete(path);
      });
    }
  }

  private report(e: unknown): void {
    this.problem = e instanceof Error ? e.message : String(e);
    for (const window of this.windows) window.webContents.send("studio:problem", this.problem);
  }

  private send(message: MainMessage): void {
    this.core?.postMessage(message);
  }

  /** Gives a renderer a port to the core process. */
  private connect(contents: Electron.WebContents): void {
    if (!this.core) return;
    const { port1, port2 } = new MessageChannelMain();
    this.core.postMessage({ type: "renderer" } satisfies MainMessage, [port1]);
    contents.postMessage("studio:core-port", null, [port2]);
  }

  private menu(): Menu {
    const mac = process.platform === "darwin";
    const template: MenuItemConstructorOptions[] = [
      ...(mac ? [{ role: "appMenu" as const }] : []),
      {
        label: "&File",
        submenu: [
          { label: "&New Project…", accelerator: "CmdOrCtrl+N", click: () => this.command("new-project") },
          {
            label: "&Open Project…",
            accelerator: "CmdOrCtrl+O",
            click: () => void this.chooseProject(BrowserWindow.getFocusedWindow() ?? undefined),
          },
          { label: "New &Window", accelerator: "CmdOrCtrl+Shift+N", click: () => this.openWindow() },
          { label: "Project Se&ttings…", click: () => this.command("settings") },
          { label: "&Document Properties…", click: () => this.command("document-properties") },
          { label: "&Save", accelerator: "CmdOrCtrl+S", click: () => this.command("save") },
          { label: "&Export…", accelerator: "CmdOrCtrl+E", click: () => this.command("export") },
          { label: "Export &All Builds", click: () => this.command("export-all") },
          { type: "separator" },
          mac ? { role: "close" } : { role: "quit" },
        ],
      },
      {
        // Undo and redo are the editor's, through the core's buffers; the
        // clipboard's go to the focused element as native events.
        label: "&Edit",
        submenu: [
          { label: "&Undo", accelerator: "CmdOrCtrl+Z", click: () => this.command("undo") },
          { label: "&Redo", accelerator: mac ? "Shift+Cmd+Z" : "Ctrl+Y", click: () => this.command("redo") },
          { type: "separator" },
          { role: "cut" },
          { role: "copy" },
          { role: "paste" },
          { role: "selectAll" },
        ],
      },
      {
        // Semantic formatting on the page (SPEC §12.4): the editor binds
        // the keys itself, so they stay the source pane's there; the menu
        // shows them and acts on the page's caret.
        label: "&Insert",
        submenu: [
          { label: "&Image…", click: () => this.command("insert-image") },
          { label: "&Data File…", click: () => this.command("import-data") },
          { type: "separator" },
          { label: "&Table…", click: () => this.command("insert-table") },
          { label: "Cross-&Reference…", click: () => this.command("insert-reference") },
          { label: "&Label for This Element…", click: () => this.command("set-label") },
        ],
      },
      {
        label: "F&ormat",
        submenu: [
          { label: "&Strong", accelerator: "CmdOrCtrl+B", registerAccelerator: false, click: () => this.command("strong") },
          { label: "&Emphasis", accelerator: "CmdOrCtrl+I", registerAccelerator: false, click: () => this.command("emph") },
          { type: "separator" },
          { label: "&Paragraph", accelerator: "CmdOrCtrl+Shift+0", registerAccelerator: false, click: () => this.command("paragraph") },
          { label: "Heading &1", accelerator: "CmdOrCtrl+Shift+1", registerAccelerator: false, click: () => this.command("heading-1") },
          { label: "Heading &2", accelerator: "CmdOrCtrl+Shift+2", registerAccelerator: false, click: () => this.command("heading-2") },
          { label: "Heading &3", accelerator: "CmdOrCtrl+Shift+3", registerAccelerator: false, click: () => this.command("heading-3") },
          { label: "&Bulleted List", accelerator: "CmdOrCtrl+Shift+8", registerAccelerator: false, click: () => this.command("list") },
          { label: "&Numbered List", accelerator: "CmdOrCtrl+Shift+7", registerAccelerator: false, click: () => this.command("enum") },
          { type: "separator" },
          { label: "&Formula", accelerator: "Alt+=", click: () => this.command("formula") },
          { label: "New &Definition", click: () => this.command("define-value") },
          { label: "New F&unction", click: () => this.command("define-function") },
          { type: "separator" },
          { label: "&Indent Item", accelerator: "Tab", registerAccelerator: false, click: () => this.command("indent") },
          { label: "&Outdent Item", accelerator: "Shift+Tab", registerAccelerator: false, click: () => this.command("outdent") },
          { type: "separator" },
          { label: "&Table", submenu: [
            { label: "Insert Row &Above", click: () => this.command("row-above") },
            { label: "Insert Row &Below", click: () => this.command("row-below") },
            { label: "&Delete Row", click: () => this.command("row-delete") },
            { type: "separator" },
            { label: "Insert Column &Left", click: () => this.command("column-left") },
            { label: "Insert Column &Right", click: () => this.command("column-right") },
            { label: "Delete &Column", click: () => this.command("column-delete") },
            { type: "separator" },
            { label: "&Merge Cells", click: () => this.command("cells-merge") },
            { label: "&Split Cell", click: () => this.command("cell-split") },
          ] },
        ],
      },
      {
        label: "&View",
        submenu: [
          { label: "&Command Palette…", accelerator: "CmdOrCtrl+Shift+P", click: () => this.command("palette") },
          { type: "separator" },
          { label: "&Present", accelerator: "F5", click: () => this.command("present") },
          { type: "separator" },
          { label: "&Navigator", click: () => this.command("toggle-navigator") },
          { label: "P&anels", click: () => this.command("toggle-panels") },
          { label: "&Dock", accelerator: "CmdOrCtrl+`", click: () => this.command("toggle-dock") },
          { type: "separator" },
          { label: "Zoom &In", accelerator: "CmdOrCtrl+=", click: () => this.command("zoom-in") },
          { label: "Zoom &Out", accelerator: "CmdOrCtrl+-", click: () => this.command("zoom-out") },
          { label: "&Actual Size", accelerator: "CmdOrCtrl+0", click: () => this.command("zoom-reset") },
          ...(app.isPackaged ? [] : [{ type: "separator" as const }, { role: "toggleDevTools" as const }]),
          { type: "separator" },
          { role: "togglefullscreen" },
        ],
      },
      { role: "windowMenu" },
      { label: "&Help", submenu: [{ label: "&About Folio Studio…", click: () => this.command("about") }] },
    ];
    return Menu.buildFromTemplate(template);
  }
}
