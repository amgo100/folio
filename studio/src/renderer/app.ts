// Folio Studio's window (SPEC §12.4, #145): the project edited in place.
// @folio/editor's `<folio-editor>` shows the pages of the build chosen and
// takes typing, clicks and selections into an `EditorSession`; the panels
// of @folio/panels (build switcher, inspector, style panel, diagnostics,
// step strip and the source pane) work on the same session. Both reach the
// core process through one MessagePort: the buffers, transactions, layout
// and language features are the core's. The window runs sandboxed, without
// Node; the main process is reached only through the few calls the preload
// script exposes (open, save's menu, problems). The style editor and the
// master editor (#152) change stylesheets through the same session, so
// their edits are undone, saved and shared with other windows as typing is.

import { Connection } from "@folio/client";
import { byteLength, type CaretData, type EditorCore, EditorSession, type Layout, type Op } from "@folio/editor";
import { defineFolioEditor, type FolioEditorElement } from "@folio/editor/element";
import {
  type Build, type Completion, type DeckManifest, type Diagnostic, type ElementStyle, type Hover, type Insertable,
  type Inspection, MasterEditor, type Masters, type MasterTarget, Panels, type PanelsCore, type PromoteTo,
  type RuleRef, type SheetRule, type StyleChange, type StyleCore, StyleEditor, type Styles,
} from "@folio/panels";
import { definePanels, type FolioSourcePaneElement } from "@folio/panels/element";
import { defineStyleEditors } from "@folio/panels/style-element";
import type { FolioPageElement } from "@folio/viewer/element";

import type { BufferChange, Changes, EditEvent, ProjectInfo } from "../shared/messages.ts";
import { Spelling, type SpellingAnswer, type SpellingCore } from "./spelling.ts";

/** What the preload script exposes (`preload.cts`). */
interface Bridge {
  connect(): void;
  openProject(): Promise<string | null>;
  status(): Promise<{ root: string | null; problem: string | null }>;
  onCommand(listener: (command: string) => void): void;
  onProblem(listener: (problem: string) => void): void;
}

declare global {
  interface Window {
    studio: Bridge;
    folioStudio?: StudioWindow;
  }
}

/** CSS pixels per point at 100%. */
const PX_PER_PT = 96 / 72;
const ZOOMS = [0.25, 0.33, 0.5, 0.67, 0.75, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2, 2.5, 3, 4];

/**
 * The core process as this window calls it (`windowApi` in
 * `studio-core.ts`): @folio/editor's core and @folio/panels' core on one
 * port, and the window's own calls. `build` is the build the pages are
 * laid out for, the same object the panels' build switcher changes.
 */
export class StudioClient implements EditorCore, PanelsCore, SpellingCore, StyleCore {
  readonly build: Build = { target: "pdf", variant: null, version: null };
  private readonly connection: Connection;
  constructor(port: MessagePort) { this.connection = new Connection(port); }
  private call<T>(method: string, ...args: unknown[]): Promise<T> { return this.connection.call<T>(0, method, args); }

  info(): Promise<ProjectInfo> { return this.call("info"); }
  /** The changes this window did not make, once the project is past `since`. */
  changes(since: number, epoch: number): Promise<Changes> { return this.call("changes", since, epoch); }
  save(path: string): Promise<EditEvent["state"]> { return this.call("save", path); }

  // @folio/editor's core.
  /** The project's revision when a buffer was last opened: its text holds every change before. */
  openedAt = 0;
  async open(path: string) {
    const opened = await this.call<{ text: string; state: EditEvent["state"]; revision: number }>("open", path);
    this.openedAt = opened.revision;
    return opened;
  }
  transact(path: string, label: string, ops: Op[], group: number | null) {
    return this.call<EditEvent>("transact", path, label, ops, group);
  }
  undo(path: string) { return this.call<EditEvent>("undo", path); }
  redo(path: string) { return this.call<EditEvent>("redo", path); }
  layout() { return this.call<Layout>("layout", { ...this.build }); }
  glyphs(font: number, size: number, glyphs: string[], token?: number) {
    return this.call<Uint8Array | null>("glyphs", font, size, glyphs, token);
  }
  /** The caret stops of the page the typing fast path set for the last edit. */
  typedCaret() { return this.call<CaretData | null>("typedCaret"); }

  // Spell checking of the pages laid out last.
  spelling() { return this.call<SpellingAnswer | null>("spelling"); }
  suggest(lang: string, word: string) { return this.call<string[]>("suggest", lang, word); }
  squiggles(token: number, page: number) { return this.call<Uint8Array | null>("squiggles", token, page); }

  // @folio/panels' core.
  builds() { return this.call<Build[]>("builds"); }
  complete(path: string, byte: number) { return this.call<Completion | null>("complete", path, byte); }
  hover(path: string, byte: number) { return this.call<Hover | null>("hover", path, byte); }
  inspect(build: Build, path: string, byte: number, end?: number) {
    return this.call<Inspection | null>("inspect", build, path, byte, end);
  }
  styles(build: Build, path: string, byte: number, end?: number) {
    return this.call<Styles | null>("styles", build, path, byte, end);
  }
  insertable() { return this.call<Insertable[]>("insertable"); }
  check(build: Build) { return this.call<Diagnostic[]>("check", build); }
  deckManifest(build: Build) { return this.call<DeckManifest | null>("deckManifest", build); }

  // The style editors' core: the changes the window makes through its session.
  stylesheets() { return this.call<string[]>("stylesheets"); }
  styleRules(path: string) { return this.call<SheetRule[]>("styleRules", path); }
  setDeclaration(rule: RuleRef, property: string, value: string | null) {
    return this.call<StyleChange>("setDeclaration", rule, property, value);
  }
  elementStyle(build: Build, path: string, byte: number, end?: number) {
    return this.call<ElementStyle | null>("elementStyle", build, path, byte, end);
  }
  formatElement(build: Build, path: string, byte: number, end: number | undefined, property: string,
    value: string | null) {
    return this.call<StyleChange>("formatElement", build, path, byte, end, property, value);
  }
  promote(path: string, byte: number, to: PromoteTo) { return this.call<StyleChange>("promote", path, byte, to); }
  masters() { return this.call<Masters>("masters"); }
  setMasterProperty(sheet: string | null, target: MasterTarget, property: string, value: string | null) {
    return this.call<StyleChange>("setMasterProperty", sheet, target, property, value);
  }
}

/** Waits for the port to the core, which the preload script hands over as a window message. */
function corePort(): Promise<MessagePort> {
  return new Promise((resolve) => {
    const listen = (event: MessageEvent) => {
      const data = event.data as { type?: string } | null;
      if (event.source !== window || event.origin !== window.location.origin) return;
      if (data?.type !== "studio:core-port" || !event.ports[0]) return;
      window.removeEventListener("message", listen);
      resolve(event.ports[0]);
    };
    window.addEventListener("message", listen);
    window.studio.connect();
  });
}

function element<T extends HTMLElement = HTMLElement>(id: string): T {
  const found = document.getElementById(id);
  if (!found) throw new Error(`the page has no #${id}`);
  return found as T;
}

/** The window: a project edited in place. */
export class StudioWindow {
  readonly client: StudioClient;
  info: ProjectInfo | null = null;
  session: EditorSession | null = null;
  panels: Panels | null = null;
  spelling: Spelling | null = null;
  styleEditor: StyleEditor | null = null;
  masterEditor: MasterEditor | null = null;
  zoom = 1;
  /** The paths with buffers open in the session. */
  private readonly paths = new Set<string>();
  /** Each path's buffer revision when it was last saved. */
  private readonly saved = new Map<string, number>();
  private revision = 0;
  private epoch = 0;
  // The project whose buffers `paths` and `saved` describe.
  private loaded = 0;
  private stops: (() => void)[] = [];
  private readonly editor: FolioEditorElement;
  private readonly source: FolioSourcePaneElement;
  // The last paint of each page element, for `state`.
  private readonly painted = new WeakMap<Element, { exact: boolean; holes: boolean; paints: number }>();

  constructor(client: StudioClient) {
    this.client = client;
    this.editor = element<FolioEditorElement>("editor");
    this.source = element<FolioSourcePaneElement>("source");
    // Each page's paints are counted from its first, for `state`.
    const watch = (node: Node) => {
      const pages = node instanceof Element
        ? [...(node.matches("folio-page") ? [node] : []), ...node.querySelectorAll("folio-page")] : [];
      for (const page of pages) {
        if (this.painted.has(page)) continue;
        this.painted.set(page, { exact: false, holes: true, paints: 0 });
        page.addEventListener("folio-painted", (e) => {
          const d = (e as CustomEvent<{ exact: boolean; holes: boolean }>).detail;
          const paints = this.painted.get(page)!.paints + 1;
          this.painted.set(page, { exact: d.exact, holes: d.holes, paints });
        });
      }
    };
    const root = this.editor.shadowRoot;
    if (root) {
      new MutationObserver((records) => {
        for (const record of records) record.addedNodes.forEach(watch);
      }).observe(root, { childList: true, subtree: true });
      root.childNodes.forEach(watch);
    }
  }

  /** Follows the project: each change elsewhere comes into the session. */
  async run(): Promise<void> {
    for (;;) {
      // Whether a failure may have left what the window shows half made.
      let unsure = false;
      try {
        const info = await this.client.info();
        if (info.epoch !== this.epoch) {
          unsure = true;
          await this.load(info);
          continue;
        }
        const changes = await this.client.changes(this.revision, this.epoch);
        if (changes.epoch !== this.epoch || changes.lost) {
          // Another project, or changes this window missed: start again.
          this.epoch = -1;
          continue;
        }
        unsure = true;
        for (const change of changes.changes) {
          await this.receive(change);
          this.revision = change.revision;
        }
        this.revision = changes.revision;
      } catch (e) {
        // What went wrong is shown, and the window asks again a moment
        // later; where what it shows may be half made, it loads the project
        // again, keeping which buffers it edited.
        this.status(e instanceof Error ? e.message : String(e));
        if (unsure) this.epoch = -1;
        await new Promise((r) => setTimeout(r, 1000));
      }
    }
  }

  /** Shows a project: the entry file in the page editor and the source pane. */
  private async load(info: ProjectInfo): Promise<void> {
    for (const stop of this.stops.splice(0)) stop();
    this.info = info;
    this.epoch = info.epoch;
    this.revision = info.revision;
    if (info.epoch !== this.loaded) {
      // Another project: what this window edited was the last one's.
      this.paths.clear();
      this.saved.clear();
      this.loaded = info.epoch;
    }
    this.spelling?.close();
    this.spelling = null;
    this.styleEditor?.dispose();
    this.masterEditor?.dispose();
    this.styleEditor = null;
    this.masterEditor = null;
    this.session = null;
    this.panels = null;
    this.editor.session = null;
    this.source.panels = null;
    for (const id of ["builds", "inspector", "styles", "style-editor", "masters", "diagnostics", "steps"]) {
      (element(id) as HTMLElement & { model: unknown }).model = null;
    }
    const open = info.name !== "" && info.error === null && info.entry !== null;
    document.body.classList.toggle("no-project", !open);
    (element("save") as HTMLButtonElement).disabled = !open;
    if (!open) {
      this.status(info.name === "" ? "No project is open." : `${info.name} did not open: ${info.error ?? "it has no source"}`);
      return;
    }
    const entry = info.entry!;

    // The build edited: the first PDF build, as the switcher lists them.
    const builds = await this.client.builds();
    const first = builds.find((b) => b.target === "pdf") ?? builds[0];
    Object.assign(this.client.build, { target: first?.target ?? "pdf", variant: first?.variant ?? null,
      version: first?.version ?? null });

    const session = new EditorSession(this.client);
    session.onError = (e) => this.status(e instanceof Error ? e.message : String(e));
    const panels = new Panels(session, this.client, this.client.build);
    this.session = session;
    this.panels = panels;
    this.stops.push(session.subscribe((change) => {
      if (change.event) this.paths.add(change.event.path);
      if (change.kind === "text" || change.kind === "layout") this.showState();
      if (change.kind === "layout") this.fit();
    }));
    this.stops.push(panels.subscribe((event) => {
      if (event.kind === "page") this.editor.revealPage(event.index);
      else if (event.kind === "reveal" && event.path !== this.source.path) {
        void this.openSource(event.path).then(() => panels.emit(event));
      } else if (event.kind === "error") this.status(String(event.error));
    }));

    this.editor.session = session;
    this.spelling = new Spelling(session, this.client, this.editor, element("spelling"),
      (e) => this.status(e instanceof Error ? e.message : String(e)));
    await session.open(entry);
    this.paths.add(entry);
    const model = (id: string, value: unknown) => { (element(id) as HTMLElement & { model: unknown }).model = value; };
    model("builds", panels.builds);
    model("inspector", panels.inspector);
    model("styles", panels.styles);
    // The style editor follows the inspector's element; the master editor
    // reads the masters again as the stylesheets change.
    const styleEditor = new StyleEditor(panels, this.client);
    const masterEditor = new MasterEditor(panels, this.client);
    this.styleEditor = styleEditor;
    this.masterEditor = masterEditor;
    // A refused edit's reason, once in the status line.
    const failed = (model: { error: string | null }) => {
      let shown: string | null = null;
      return () => {
        if (model.error && model.error !== shown) this.status(model.error);
        shown = model.error;
      };
    };
    this.stops.push(styleEditor.subscribe(failed(styleEditor)), masterEditor.subscribe(failed(masterEditor)));
    model("style-editor", styleEditor);
    model("masters", masterEditor);
    model("diagnostics", panels.diagnostics);
    model("steps", panels.steps);
    const deck = () => document.body.classList.toggle("no-deck", panels.steps.slides().length === 0);
    this.stops.push(panels.steps.subscribe(deck));
    deck();
    this.source.panels = panels;
    await this.openSource(entry);
    // Changes made before the entry's buffer was opened are in its text.
    this.revision = Math.max(this.revision, this.client.openedAt);
    // An addon without style editing (before API 0.2.11) leaves the two editors empty.
    const unstyled = (e: unknown) => this.status(e instanceof Error ? e.message : String(e));
    await Promise.all([panels.refreshAll(), styleEditor.refresh().catch(unstyled), masterEditor.refresh().catch(unstyled)]);
    document.title = `${info.name} — Folio Studio`;
    this.showState();
  }

  /** Shows a file in the source pane. */
  private async openSource(path: string): Promise<void> {
    element("source-path").textContent = path;
    this.paths.add(path);
    await this.source.open(path);
  }

  /** A change another window, the disk or a reload made. */
  private async receive(change: BufferChange): Promise<void> {
    const session = this.session;
    if (!session) return;
    if (change.kind === "saved" && change.event) {
      this.saved.set(change.path, change.event.state.revision);
    } else if (change.event && (change.kind === "edit" || change.kind === "reload")) {
      await session.receive(change.event);
      if (change.kind === "reload") {
        this.saved.set(change.path, change.event.state.revision);
        this.status(`${change.path} changed on disk and was reloaded.`);
      }
    } else if (change.kind === "conflict") {
      this.status(`${change.path} changed on disk; your unsaved edits are kept. Save to overwrite it.`);
    } else if (change.kind === "removed") {
      this.status(`${change.path} was removed from disk.`);
    }
    this.showState();
  }

  /** The paths whose buffers differ from what was saved. */
  modified(): string[] {
    const session = this.session;
    if (!session) return [];
    return [...this.paths].filter((path) => {
      const state = session.state(path);
      return state !== null && state.modified && this.saved.get(path) !== state.revision;
    });
  }

  /** Saves every modified buffer: the main process writes the files. */
  async save(): Promise<void> {
    const session = this.session;
    if (!session) return;
    await session.drained();
    const paths = this.modified();
    const failed: string[] = [];
    for (const path of paths) {
      try {
        const state = await this.client.save(path);
        this.saved.set(path, state.revision);
      } catch (e) {
        failed.push(`${path} (${e instanceof Error ? e.message : String(e)})`);
      }
    }
    this.showState();
    if (failed.length > 0) this.status(`Not saved: ${failed.join("; ")}`);
    else this.status(paths.length === 0 ? "Nothing to save." : `Saved ${paths.join(", ")}.`);
  }

  /** Runs a menu command. */
  command(command: string): void {
    const session = this.session;
    const inEditor = document.activeElement === this.editor;
    if (command === "zoom-in") this.stepZoom(1);
    else if (command === "zoom-out") this.stepZoom(-1);
    else if (command === "zoom-reset") this.setZoom(1);
    else if (command === "save") void this.save();
    else if (command === "undo" || command === "redo") void this.history(command);
    else if (command === "select-all" && inEditor) void session?.selectAll();
    else if (session) void this.format(session, command);
  }

  /** Runs a Format menu command on the page's caret, then gives the page the keyboard. */
  private async format(session: EditorSession, command: string): Promise<void> {
    const heading = /^heading-([1-6])$/u.exec(command);
    if (command === "strong" || command === "emph") await session.toggleEmphasis(command);
    else if (heading) await session.setBlockKind("heading", Number(heading[1]));
    else if (command === "paragraph" || command === "list" || command === "enum") await session.setBlockKind(command);
    else if (command === "indent" || command === "outdent") await session.indentItem(command === "outdent");
    else return;
    this.editor.focus();
  }

  /**
   * Undo or redo where the keyboard is: a panel's text field natively, and
   * everything else through the session, on the source pane's file when
   * the pane has the focus (the caret moved there first, so that the
   * session's own history takes the step).
   */
  private async history(which: "undo" | "redo"): Promise<void> {
    const session = this.session;
    let active: Element | null = document.activeElement;
    while (active?.shadowRoot?.activeElement) active = active.shadowRoot.activeElement;
    const field = active instanceof HTMLInputElement || active instanceof HTMLTextAreaElement
      || (active instanceof HTMLElement && active.isContentEditable && !this.source.contains(active)
        && !this.source.shadowRoot?.contains(active));
    if (field) {
      document.execCommand(which);
      return;
    }
    if (!session) return;
    const pane = this.source.editor;
    const path = this.source.path;
    if (pane?.hasFocus && path && session.focus?.path !== path) {
      // The pane's own text up to its caret, line breaks as the file has them.
      const at = byteLength(pane.state.sliceDoc(0, pane.state.selection.main.head));
      await session.select(path, at, at);
    }
    await (which === "undo" ? session.undo() : session.redo());
  }

  setZoom(zoom: number): void {
    this.zoom = Math.min(4, Math.max(0.25, zoom));
    element("zoom").textContent = `${Math.round(this.zoom * 100)}%`;
    this.fit();
  }

  stepZoom(direction: 1 | -1): void {
    const at = ZOOMS.findIndex((z) => z >= this.zoom - 1e-6);
    const next = direction > 0 ? ZOOMS.find((z) => z > this.zoom + 1e-6) : ZOOMS[Math.max(0, at - 1)];
    this.setZoom(next ?? this.zoom);
  }

  /** Sizes the editor to the widest page at the zoom. */
  private fit(): void {
    const lists = this.session?.view().lists ?? [];
    const widest = Math.max(595, ...lists.map((l) => l.width));
    this.editor.style.width = `${Math.round(widest * PX_PER_PT * this.zoom)}px`;
  }

  private showState(): void {
    const modified = this.modified();
    (element("save") as HTMLButtonElement).disabled = this.session === null;
    const name = this.info?.name ?? "";
    document.title = `${modified.length > 0 ? "• " : ""}${name} — Folio Studio`;
    const pages = this.session?.view().lists.length ?? 0;
    if (!this.session?.laidOut) return;
    this.status(`${name}: ${pages} page${pages === 1 ? "" : "s"}${modified.length > 0 ? " · unsaved changes" : ""}`);
  }

  status(text: string): void {
    element("status").textContent = text;
  }

  /** What the window shows, for tests and the developer tools. */
  state(): {
    epoch: number; revision: number; laidOut: boolean; pages: number; modified: string[];
    text: string | null; source: string | null; diagnostics: number; status: string;
    pageOne: { exact: boolean; dark: number; width: number; paints: number } | null;
    inspector: string;
    styled: { name: string; formatting: string; rules: number } | null; masters: number;
    squiggles: number; overlaid: number; misspellings: string[]; suggestions: string[] | null;
  } {
    const session = this.session;
    const entry = this.info?.entry ?? null;
    return {
      epoch: this.epoch,
      revision: this.revision,
      laidOut: session?.laidOut ?? false,
      pages: session?.view().lists.length ?? 0,
      modified: this.modified(),
      text: entry && session ? session.text(entry) : null,
      source: this.source.editor?.state.sliceDoc() ?? null,
      diagnostics: this.panels?.diagnostics.items.length ?? 0,
      status: element("status").textContent ?? "",
      pageOne: this.pageOne(),
      inspector: [...element("inspector").shadowRoot?.children ?? []]
        .filter((e) => e.localName !== "style").map((e) => e.textContent ?? "").join("").trim(),
      styled: this.styleEditor?.element ? { name: this.styleEditor.element.name,
        formatting: this.styleEditor.element.formatting.kind, rules: this.styleEditor.element.rules.length } : null,
      masters: (this.masterEditor?.masters?.pages.length ?? 0) + (this.masterEditor?.masters?.slides.length ?? 0),
      squiggles: this.spelling?.squiggles ?? 0,
      overlaid: [...this.editor.shadowRoot?.querySelectorAll("folio-page") ?? []]
        .filter((p) => (p as FolioPageElement).overlay !== null).length,
      misspellings: this.spelling?.misspellings.map((m) => m.word) ?? [],
      suggestions: this.spelling?.offered?.suggestions ?? null,
    };
  }

  /** Page 1 as drawn: whether its last paint was exact, and how many of its pixels are dark. */
  private pageOne(): { exact: boolean; dark: number; width: number; paints: number } | null {
    const page = this.editor.shadowRoot?.querySelector("folio-page");
    const canvas = page?.shadowRoot?.querySelector("canvas");
    if (!page || !canvas) return null;
    const context = canvas.getContext("2d");
    let dark = 0;
    if (context && canvas.width > 0 && canvas.height > 0) {
      const data = context.getImageData(0, 0, canvas.width, canvas.height).data;
      for (let i = 0; i < data.length; i += 4) if (data[i]! < 128 && data[i + 3]! > 128) dark++;
    }
    const painted = this.painted.get(page) ?? { exact: false, holes: true, paints: 0 };
    return { exact: painted.exact && !painted.holes, dark, width: canvas.width, paints: painted.paints };
  }
}

async function main(): Promise<void> {
  defineFolioEditor();
  definePanels();
  defineStyleEditors();
  const show = (text: string) => { element("status").textContent = text; };
  // Opening and problems work before the core answers, and without one:
  // a missing core is a problem the main process reports.
  element("open").addEventListener("click", async () => {
    const problem = await window.studio.openProject();
    if (problem) show(problem);
  });
  window.studio.onProblem(show);
  const { problem } = await window.studio.status();
  if (problem) show(problem);
  const studio = new StudioWindow(new StudioClient(await corePort()));
  window.folioStudio = studio;
  element("save").addEventListener("click", () => void studio.save());
  element("zoom-in").addEventListener("click", () => studio.stepZoom(1));
  element("zoom-out").addEventListener("click", () => studio.stepZoom(-1));
  window.studio.onCommand((command) => studio.command(command));
  await studio.run();
}

void main();
