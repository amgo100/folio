// Folio Studio's window (SPEC §12.4, #145): the project edited in place.
// @folio/editor's `<folio-editor>` shows the pages of the build chosen and
// takes typing, clicks and selections into an `EditorSession`; the panels
// of @folio/panels (build switcher, inspector, style panel, diagnostics,
// step strip and the source pane) work on the same session. Both reach the
// core process through one MessagePort: the buffers, transactions, layout
// and language features are the core's. The style editor and the master
// editor (#152) change stylesheets through the same session, so their
// edits are undone, saved and shared with other windows as typing is. The
// view switcher (#153) shows the build's pages, a deck's slides or the
// variant's Word outline, and a second page editor shows another variant
// beside the first, both editing the same buffers.
//
// `StudioWindow` follows the project and puts the window's parts together,
// each in a module of its own, which sees of the window what its host
// interface lists (`host.ts`):
//
// - `saving.ts`: what is on disk, and what the window still holds.
// - `status.ts`: the status bar and the notices beside it.
// - `pages-view.ts`: the pages' zoom and the page in view.
// - `view-modes.ts`: pages, slides or outline, and the variant beside.
// - `source-view.ts`: the source pane, *Edit source* and the touch log.
// - `page-editors.ts`: spelling, drawings, formulas and comments on the pages.
// - `project-panels.ts`: the panels around them, the toolbar among them.
// - `project-files.ts`: the Files tab and the project's data files.
// - `inserting.ts`: the dialogs that write into the document.
// - `commands.ts`: the menus' commands and the palette.
// - `state.ts`: what the window shows, for tests.

import { type Chosen, EditorSession } from "@folio/editor";
import { CHOOSE_EVENT, type FolioEditorElement } from "@folio/editor/element";
import { type Build, Panels, type SummaryRow } from "@folio/panels";

import type { Exported } from "../core/studio-core.ts";
import type { BufferChange, ProjectInfo } from "../shared/messages.ts";
import { AskDialog } from "./ask.ts";
import type { StudioClient } from "./client.ts";
import { Commands } from "./commands.ts";
import { followComposition, receive } from "./compare.ts";
import { element } from "./dom.ts";
import { ExportDialog } from "./export.ts";
import { Frame } from "./frame.ts";
import { Inserting } from "./inserting.ts";
import { PageEditors, type PageEditorsHost } from "./page-editors.ts";
import { type PagesHost, PagesView } from "./pages-view.ts";
import { type FilesHost, ProjectFiles } from "./project-files.ts";
import { ProjectPanels, type ProjectPanelsHost } from "./project-panels.ts";
import { Saving, type SavingHost } from "./saving.ts";
import { SettingsDialog } from "./settings.ts";
import { type SourceHost, SourceView } from "./source-view.ts";
import { PaintLog, type WindowState, windowState } from "./state.ts";
import { showPin, showProblems, StatusBar, type StatusHost } from "./status.ts";
import { type ModesHost, type View, ViewModes } from "./view-modes.ts";
import { Views } from "./views.ts";

/** What the status bar says while a presentation runs. */
const PRESENTING = "Presenting: Escape in a presentation window ends it.";

/** What works without a project or a core, which the window's commands reach too. */
export interface Shell {
  /** Opens the New Project dialog. */
  newProject(): Promise<void>;
  /** Shows Studio's version, commit and system (#2029). */
  about(): Promise<void>;
}

/** The window: a project edited in place. */
export class StudioWindow
  implements FilesHost, ModesHost, PageEditorsHost, PagesHost, ProjectPanelsHost, SavingHost, SourceHost, StatusHost {
  readonly client: StudioClient;
  /** Gives another port to the core, for the side-by-side view. */
  readonly connect: () => Promise<MessagePort>;
  readonly shell: Shell;
  info: ProjectInfo | null = null;
  session: EditorSession | null = null;
  panels: Panels | null = null;
  /** The project's revision and epoch the window has come to. */
  revision = 0;
  epoch = 0;
  // The project whose buffers `saving` describes.
  private loaded = 0;
  private stops: (() => void)[] = [];
  /** What the last export wrote, for `state`. */
  exported: Exported | null = null;

  readonly editor = element<FolioEditorElement>("editor");
  readonly compareEditor = element<FolioEditorElement>("compare-editor");
  /** The window's frame: the navigator, the panels, the dock and the status bar (#1567). */
  readonly frame = new Frame();
  readonly askDialog = new AskDialog(element<HTMLDialogElement>("ask"));
  readonly statusBar = new StatusBar(this);
  readonly saving = new Saving(this);
  /** The compare chip, the panes' heads, the slide sorter and the outline in the centre (#1570). */
  readonly views: Views;
  readonly modes: ViewModes = new ViewModes(this);
  readonly pages = new PagesView(this);
  readonly sourceView = new SourceView(this);
  readonly pageEditors: PageEditors;
  readonly projectPanels: ProjectPanels = new ProjectPanels(this);
  readonly projectFiles: ProjectFiles;
  readonly inserting: Inserting;
  /** Project settings (#160). */
  readonly settings: SettingsDialog;
  /** The export dialog (#1571). */
  readonly exporter: ExportDialog;
  readonly commands: Commands;
  private readonly paints = new PaintLog(this.editor);

  constructor(client: StudioClient, connect: () => Promise<MessagePort>, shell: Shell) {
    this.client = client;
    this.connect = connect;
    this.shell = shell;
    this.frame.subscribe((change) => this.projectPanels.framed(change));
    this.exporter = new ExportDialog(client, {
      drained: async () => { await this.session?.drained(); },
      project: () => (this.info?.name || null),
      status: (text) => this.status(text),
      storage: window.localStorage,
    }, this.frame);
    // An input method composing in the source pane, as `followComposition`
    // tells of the pages. A field taken away while it composes may not say
    // that it ended: the next plain key does.
    document.addEventListener("compositionstart", () => client.composes(this, true), true);
    document.addEventListener("compositionend", () => client.composes(this, false), true);
    document.addEventListener("keydown", (e) => { if (!e.isComposing) client.composes(this, false); }, true);
    this.views = new Views({
      panels: () => this.panels,
      compared: () => (this.compare ? { variant: this.compare.variant, session: this.compare.session } : null),
      stopComparing: () => void this.compareWith(null),
      fit: () => this.fit(),
      role: (variant) => this.contributions?.model.role(variant) ?? null,
    });
    this.pageEditors = new PageEditors(this);
    this.inserting = new Inserting(this);
    this.projectFiles = new ProjectFiles(this);
    this.settings = new SettingsDialog(element<HTMLDialogElement>("settings"), client);
    this.commands = new Commands(this);
    // An input or a live region chosen on the page: the inspector, and so
    // the step editor, takes it.
    this.editor.addEventListener(CHOOSE_EVENT, (e) => {
      const chosen = (e as CustomEvent<Chosen>).detail;
      void this.panels?.inspector.inspectElement(chosen.path, chosen.range, chosen.name);
    });
  }

  // The window's parts by name, as its other parts, the tests and the
  // developer tools (`window.folioStudio`) reach them.
  get spelling() { return this.pageEditors.spelling; }
  get comments() { return this.pageEditors.comments; }
  get drawing() { return this.pageEditors.drawing; }
  get math() { return this.pageEditors.math; }
  get hidden() { return this.pageEditors.hidden; }
  get definitions() { return this.projectPanels.definitions; }
  get styleEditor() { return this.projectPanels.styleEditor; }
  get masterEditor() { return this.projectPanels.masterEditor; }
  get stepEditor() { return this.projectPanels.stepEditor; }
  get outline() { return this.projectPanels.outline; }
  get docOutline() { return this.projectPanels.docOutline; }
  get mirror() { return this.projectPanels.mirror; }
  get contributions() { return this.projectPanels.contributions; }
  get files() { return this.projectFiles.view; }
  get touches() { return this.sourceView.touches; }
  get palette() { return this.commands.palette; }
  get compare() { return this.modes.compare; }
  get view(): View { return this.modes.view; }
  get zoom(): number { return this.pages.zoom; }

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
    this.unload(info);
    const open = info.name !== "" && info.error === null && info.entry !== null;
    // The frame as it was last arranged for this project.
    this.frame.restore(open ? info.name : null);
    element("project-name").textContent = info.name || "Folio Studio";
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
    session.onError = this.failed;
    session.onRefused = (why) => this.refused(why);
    // Components' words (form labels, help, menu entries) in the window's language.
    const panels = new Panels(session, this.client, this.client.build, { lang: navigator.language || "en" });
    this.session = session;
    this.panels = panels;
    this.follow(session, panels);

    this.editor.session = session;
    this.pageEditors.open(session, this.stops);
    const comments = this.comments;
    await session.open(entry);
    this.opened(entry);
    void comments?.show(entry);
    this.projectPanels.open(panels, entry, this.stops);
    this.sourceView.pane.panels = panels;
    await this.openSource(entry);
    // Changes made before the entry's buffer was opened are in its text.
    this.revision = Math.max(this.revision, this.client.openedAt);
    await this.projectPanels.refresh(panels);
    this.modes.show();
    document.title = `${info.name} — Folio Studio`;
    this.showState();
  }

  /** Lets go of the project shown, before `info`'s. */
  private unload(info: ProjectInfo): void {
    for (const stop of this.stops.splice(0)) stop();
    this.views.dispose();
    this.info = info;
    this.epoch = info.epoch;
    this.revision = info.revision;
    if (info.epoch !== this.loaded) {
      // Another project: what this window edited was the last one's.
      this.saving.clear();
      this.touches.clear();
      this.exporter.reset();
      this.loaded = info.epoch;
    }
    this.pageEditors.close();
    this.projectPanels.close();
    this.palette.close();
    this.modes.reset();
    this.session = null;
    this.panels = null;
    showProblems(null, this.frame);
    this.files.show([], null);
    this.editor.session = null;
    this.sourceView.pane.panels = null;
    this.projectPanels.clear();
    showPin(info.pin);
  }

  /** Follows the project's session and its panels: the state shown, the pages' size and what is asked for. */
  private follow(session: EditorSession, panels: Panels): void {
    this.stops.push(followComposition(session, this.client));
    this.stops.push(session.subscribe((change) => {
      if (change.event) {
        this.opened(change.event.path);
        // The state an edit answers with says whether the text is on disk.
        if (change.kind === "text") {
          this.saving.edited(change.event.path);
          this.statusBar.edited();
        }
      }
      if (change.kind === "text" || change.kind === "layout") this.showState();
      if (change.kind === "layout") {
        this.fit();
        this.refreshFiles();
        requestAnimationFrame(() => this.views.showHeads());
      }
      // The slide sorter's thumbnails and the slide in view (#1570).
      if (change.kind === "selection") this.views.caretMoved(session);
      if (this.view === "slides" && (change.kind === "layout" || change.kind === "selection")) this.views.showSlides();
    }));
    this.refreshFiles();
    this.stops.push(panels.subscribe((event) => {
      if (event.kind === "page") this.editor.revealPage(event.index);
      else if (event.kind === "reveal" && event.path !== this.sourceView.pane.path) {
        void this.openSource(event.path).then(() => panels.emit(event));
      } else if (event.kind === "schema") this.sourceView.showSchema(event.name, event.text);
      else if (event.kind === "error") this.status(String(event.error));
    }));
  }

  /** A change another window, the disk or a reload made. */
  private async receive(change: BufferChange): Promise<void> {
    const session = this.session;
    if (!session) return;
    let news: string | null = null;
    this.saving.heard(change);
    if (change.kind === "saved" && change.event) {
      this.saving.written(change.path, change.event.state.revision);
    } else if (change.event && (change.kind === "edit" || change.kind === "reload")) {
      await receive(session, change);
      if (change.kind === "reload") {
        this.saving.written(change.path, change.event.state.revision);
        news = `${change.path} changed on disk and was reloaded.`;
      }
    } else if (change.kind === "settings") {
      await this.settingsChanged();
    } else if (change.kind === "files") {
      this.refreshFiles();
    } else if (change.kind === "conflict") {
      news = `${change.path} changed on disk; your unsaved edits are kept. Save to overwrite it.`;
    } else if (change.kind === "removed") {
      // A file this window renamed or deleted is not news.
      if (!this.projectFiles.movedHere(change.path)) news = `${change.path} was removed from disk.`;
    }
    // Said after the document's state, which takes the same place.
    // A save, which comes by itself too, leaves the last message to be read,
    // as one that failed leaves the main process's reason.
    this.showState(change.kind === "saved" || change.kind === "unsaved");
    if (news !== null) this.status(news);
    if (change.kind === "conflict") this.statusBar.conflicted(change.path, news ?? "");
  }

  /**
   * `folio.toml` changed (#160): builds may have come or gone, and every
   * build may lay out differently. The builds are read again, the pages
   * laid out again, and a build that is gone gives way to the first.
   */
  private async settingsChanged(): Promise<void> {
    const panels = this.panels;
    if (!panels) return;
    // A dialog open here shows the file as it is now, so that its next
    // change starts from it.
    await this.settings.reload().catch(() => {});
    showPin((await this.client.info()).pin);
    await panels.builds.refresh();
    const { target, variant } = panels.build;
    const builds = panels.builds.builds;
    if (builds.length > 0 && !builds.some((b) => b.target === target && b.variant === variant)) {
      const first = builds.find((b) => b.variant === variant) ?? builds[0]!;
      await panels.builds.choose({ target: first.target, variant: first.variant, version: null });
    } else {
      await panels.session.invalidate();
      await panels.refreshAll();
    }
  }

  // Saving (`saving.ts`).
  /** The paths whose buffers differ from what was saved. */
  modified(): string[] { return this.saving.modified(); }
  save(): Promise<void> { return this.saving.save(); }
  get holding(): boolean { return this.saving.holding; }
  flush(core = true): Promise<string[]> { return this.saving.flush(core); }
  opened(path: string): void { this.saving.opened(path); }
  gone(path: string): void { this.saving.gone(path); }

  // The status bar (`status.ts`).
  status(text: string): void { this.statusBar.say(text); }
  problem(text: string): void { this.statusBar.problem(text); }
  readonly failed = (e: unknown): void => { this.status(e instanceof Error ? e.message : String(e)); };
  refused(why: string): void { this.statusBar.refused(why); }
  statusLater(): (text: string) => void { return this.statusBar.later(); }
  showState(keep = false): void { this.statusBar.showDocument(keep); }

  // The views and the pages (`view-modes.ts`, `pages-view.ts`).
  setView(view: View): Promise<void> { return this.modes.setView(view); }
  compareWith(variant: string | null): Promise<void> { return this.modes.compareWith(variant); }
  setZoom(zoom: number): void { this.pages.setZoom(zoom); }
  fit(): void { this.pages.fit(); }
  goTo(page: number, x: number, y: number): Promise<void> { return this.pages.goTo(page, x, y); }
  goToRow(row: SummaryRow): Promise<void> { return this.pages.goToRow(row); }

  // The source pane and the files (`source-view.ts`, `project-files.ts`).
  openSource(path: string): Promise<void> { return this.sourceView.open(path); }
  editSourceAtCaret(): Promise<boolean> { return this.sourceView.editSourceAtCaret(); }
  refreshFiles(): void { this.projectFiles.refresh(); }

  // The dialogs and the commands (`inserting.ts`, `commands.ts`).
  insertImage(): Promise<void> { return this.inserting.insertImage(); }
  insertReference(): Promise<void> { return this.inserting.insertReference(); }
  importFile(kind: "image" | "data"): Promise<void> { return this.inserting.importFile(kind); }
  command(command: string): void { this.commands.run(command); }
  openPalette(query = ""): void { this.commands.openPalette(query); }

  /** Shows the project's settings (#160). */
  async openSettings(): Promise<void> {
    if (!this.session) return;
    await this.settings.open().catch(this.failed);
  }

  /** Pins Studio's compiler in `folio.toml`, in place of an older pre-release (D-2029-1). */
  async movePin(): Promise<void> {
    await this.client.editSettings({ op: "pinCompiler" });
  }

  /**
   * Presents the slides of the variant this window shows, in presentation
   * mode (#154), from the slide and step at the page caret (#1571).
   */
  present(): void {
    if (!this.session) return;
    window.studio.present(this.client.build.variant, this.presentFrom());
    this.status(PRESENTING);
  }

  /** The presentation has ended: the status bar no longer says that one runs, and keeps any newer message. */
  presentationEnded(): void {
    if (element("status").textContent === PRESENTING) this.status("");
  }

  /** The slide, step and page of the step in view (the caret's, where it is in view), in a deck build; null elsewhere, which starts at the first. */
  presentFrom(): { slide: number; step: number; part?: number } | null {
    // The slide in view, else the caret's (#1570).
    const steps = this.panels?.steps;
    const at = steps?.current ?? null;
    const page = this.views.placeInView() ?? (at === null ? null : steps?.manifest?.pages[at] ?? null);
    return page ? { slide: page.slide, step: Math.max(1, page.step), part: page.part ?? 0 } : null;
  }

  /**
   * Exports builds where the manifest puts them, built with Studio's
   * compiler: says what was written, and where the project pins another
   * compiler, that the output may differ from what it promises.
   */
  async exportBuilds(builds: Build[] | null): Promise<Exported> {
    // What is typed is exported as the buffers hold it.
    await this.session?.drained();
    this.status("Exporting…");
    const exported = await this.client.exportBuilds(builds);
    this.exported = exported;
    this.exporter.record(exported);
    const written = exported.files.filter((f) => f.path !== null);
    const failed = exported.files.filter((f) => f.path === null);
    const name = (b: Build) => [b.variant, b.version, b.target].filter(Boolean).join(" ");
    let text = written.length === 0 ? "Nothing exported." : `Exported ${written.map((f) => f.path).join(", ")}.`;
    if (failed.length > 0) text += ` Not exported: ${failed.map((f) => `${name(f.build)} (${f.problem ?? "failed"})`).join("; ")}.`;
    const pin = exported.pin;
    if (pin && !pin.matches) text += ` Built with Folio ${pin.compiler}, not the pinned ${pin.pinned}: the output may differ.`;
    this.status(text);
    showPin(pin);
    return exported;
  }

  /** What the window shows, for tests and the developer tools. */
  state(): WindowState { return windowState(this, this.paints); }
}
