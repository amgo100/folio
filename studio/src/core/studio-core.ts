// The core process's state (SPEC §12.4, #140): one project opened through
// folio-node from the files the main process read, an editor of its
// buffers, and what each window asks of them: @folio/editor's core (the
// buffers' transactions and a build's pages with their caret map) and
// @folio/panels' (the language features, inspection, styles, diagnostics
// and a deck's manifest). Nothing here touches the disk or Electron, so the
// tests drive it with a stand-in addon.

import type { Build } from "@folio/panels";

import type {
  BufferChange, Changes, CoreMessage, EditEvent, ProjectFile, ProjectInfo, Unsaved,
} from "../shared/messages.ts";

/** A store of the project's files, as folio-node's `Project.open` reads one. */
export interface Store {
  paths(): string[];
  read(path: string): Uint8Array | null;
  write(path: string, bytes: Uint8Array): void;
  remove(path: string): boolean;
}

/** What Studio calls of folio-node's `Pages`: a build's pages laid out for editing. */
export interface AddonPages {
  /** Each page's display list with its span map, in the wire format. */
  readonly lists: Uint8Array[];
  /** The caret map of the pages, as JSON or as its object. */
  readonly caret: unknown;
  /** The caret maps of some pages, as JSON text (API 0.2.53, #1906). */
  caretPages?(request: object): string;
  /** A key of the faces the lists' font ids name. */
  readonly fonts?: string;
  glyphs(font: number, size: number, glyphs: string[]): Uint8Array | null;
  /** The marks over a page, as an overlay message of the wire format (API 0.2.3). */
  overlay?(page: number, request: { misspellings?: Place[]; block?: number | undefined; dragged?: number | undefined }): Uint8Array;
  /** The block at a point, by element index (API 0.2.3). */
  blockAt?(page: number, x: number, y: number): number | null;
  /** The element of an overlay mark's instance (API 0.2.19). */
  elementOf?(span: string): number | null;
  /** A float's targets on a page (API 0.2.21, #150). */
  floatTargets?(page: number, element: number): unknown[];
  /** The margin column of a page (API 0.2.29, #150). */
  marginColumn?(page: number): unknown;
  /** The instances of the margin notes on the pages (API 0.2.50, #1614). */
  marginNotes?(): string[];
  /** The parts of the pages that show bytes of a source, where a comment is drawn (API 0.2.23, #173). */
  find?(path: string, start: number, end: number): CommentArea[];
}

/** A part of a page that shows bytes of a source (`Pages.find`), in points from the page's top-left corner. */
export interface CommentArea { page: number; x: number; y: number; width: number; height: number; glyphs: boolean }

/** A comment of a source as the pages laid out last show it, for the overlay of comments. */
export interface ShownComment { start: number; end: number; resolved: boolean; areas: CommentArea[] }

/** The compiler a project pins and the one that builds it. */
export interface Pin { pinned: string; compiler: string; matches: boolean; movable?: boolean }

/** A file of the project a build read, as folio-node answers it (API 0.2.52). */
export interface ReadFile { path: string; kind: string }

/** A build compiled in memory, as folio-node's `Built` answers it. */
export interface AddonBuilt {
  variant: string | null;
  version: string | null;
  target: string;
  output: Uint8Array | null;
  hasErrors: boolean;
  diagnostics: string;
  /** The export report of a DOCX or PPTX build that wrote its file, as JSON (API 0.2.0). */
  report?: string | null;
  /** The files the build read or tried to read (API 0.2.52, #1826). */
  files?: ReadFile[];
}

/**
 * A diagnostic of an exported build, as far as the export dialog shows it:
 * where it is as "path, line N", and its hints.
 */
export interface ExportDiagnostic { severity: string; code: string | null; message: string; at: string | null; hints: string[] }

/** A diagnostic as folio-node's JSON writes it (`docs/diagnostics-json.md`), the fields the dialog reads. */
interface DiagnosticJson {
  severity: string;
  code?: string | null;
  message: string;
  location?: { path: string; start?: { line: number } } | null;
  hints?: string[];
}

/** A diagnostic's message with where it is, as a line of the dialog. */
export function placed(d: ExportDiagnostic): string {
  return d.at ? `${d.message} (${d.at})` : d.message;
}

/** One item of a DOCX or PPTX build's export report (`docs/diagnostics-json.md`). */
export type ExportReportItem = { kind: string } & Record<string, unknown>;

/**
 * What the leak check said of a build (SPEC §6.4): `passed` where the
 * project checks every build and this one wrote its file and leaked
 * nothing, `leaked` where it found something, `incomplete` where it could
 * not search all of the file's text, `unchecked` where the project does
 * not check builds.
 */
export type LeakState = "passed" | "leaked" | "incomplete" | "unchecked";

/** One build of an export: what it wrote and what its checks said. */
export interface ExportedFile {
  build: Build;
  /** The file written, relative to the project; null where none was. */
  path: string | null;
  errors: number;
  warnings: number;
  /** Why nothing was written, where nothing was. */
  problem: string | null;
  /** The leak check's answer; null where the build was not compiled. */
  leaks: LeakState | null;
  /** The leak check's findings, where it found any, or what it could not search. */
  leakMessages: string[];
  /** The warnings and errors, in the order the build reports them. */
  diagnostics: ExportDiagnostic[];
  /** The export report of a DOCX or PPTX build that wrote its file. */
  report: ExportReportItem[] | null;
  /** How long the build took, in ms. */
  ms: number;
}

/** What an export wrote, build by build, and the compiler that built it. */
export interface Exported {
  pin: Pin | null;
  files: ExportedFile[];
}

/** The builds an export can write, with where each writes, before any is built (#1571). */
export interface ExportPlan {
  pin: Pin | null;
  /** Whether every build runs the leak check (API 0.2.41); null where the addon cannot say. */
  checksLeaks: boolean | null;
  builds: { build: Build; path: string | null }[];
}

/** The leak check's codes of a leak found (`folio::leaks`). */
const LEAK_CODES = new Set(["leak", "leak-text"]);
/** Its code of a file whose text it could not search, all or part. */
const UNSEARCHED = "leak-unsearched";

/** Bytes of a project file. */
export interface Place { path: string; start: number; end: number }

/** A word the dictionary of its language lacks, as folio-node's `Project.spelling` answers it. */
export interface Misspelling extends Place { word: string; lang: string }

/** What Studio calls of folio-node's `Project` (API 0.2.7). */
export interface AddonProject {
  readonly compilerVersion: string;
  builds(): Build[];
  sources(): string[];
  pages(target: string, variant: string | null, version: string | null): AddonPages;
  /** The pages with what the variant hides faded in (#153), from API 0.2.25. */
  ghostPages?(target: string, variant: string | null, version: string | null): AddonPages;
  /** What a point of `ghostPages` shows, as `sourceAt` answers, from API 0.2.25. */
  ghostSourceAt?(target: string, variant: string | null, version: string | null, page: number, x: number,
    y: number): unknown;
  check(target: string, variant: string | null, version: string | null): { hasErrors: boolean; diagnostics: string };
  complete(path: string, byte: number): unknown;
  hover(path: string, byte: number): unknown;
  inspect(target: string, variant: string | null, path: string, byte: number, end?: number | null): unknown;
  styles(target: string, variant: string | null, path: string, byte: number, end?: number | null): unknown;
  insertable(): unknown;
  deckManifest(target: string, variant: string | null): unknown;
  /** Spell checking, from API 0.2.9. */
  spelling?(target: string, variant: string | null, version: string | null): Misspelling[];
  /** The same, checked off the core's thread; an edit cancels it. */
  spellingAsync?(target: string, variant: string | null, version: string | null): Promise<Misspelling[]>;
  suggest?(lang: string, word: string): string[];
  correction?(misspelling: Misspelling, suggestion: string): unknown[];
  /** A dragged block's drop on a snap target, from API 0.2.19 (#150). */
  dropBlock?(pages: AddonPages, dragged: number, target: number): { path: string; ops: unknown[] } | null;
  /** The navigator's outline of the pages, from API 0.2.43 (#1568). */
  outline?(pages: AddonPages): unknown[];
  /** A float's style change and resize (API 0.2.21, #150). */
  formatFloat?(pages: AddonPages, element: number, set: [string, string | null][]): unknown;
  resizeObject?(pages: AddonPages, element: number, page: number, width: number): unknown;
  /** What a click on the page chooses for the step editor, from API 0.2.24 (#150, #154). */
  selectableAt?(pages: AddonPages, page: number, x: number, y: number, anywhere: boolean): unknown;
  /** Margin notes added by a click in the margin and moved by a drag, from API 0.2.29 (#150). */
  noteAnchor?(pages: AddonPages, page: number, x: number, y: number, element?: number): unknown;
  addNote?(pages: AddonPages, page: number, x: number, y: number, kind: string): { path: string; ops: unknown[] } | null;
  moveNote?(pages: AddonPages, element: number, page: number, x: number, y: number): { path: string; ops: unknown[] } | null;
  /** A grid's columns on a page and the change a drag of an edge makes, from API 0.2.30 (#150). */
  tableColumns?(pages: AddonPages, page: number, x: number, y: number): { span: string } & Record<string, unknown> | null;
  resizeColumn?(pages: AddonPages, element: number, page: number, edge: number, x: number): unknown;
  /** Style editing (`folio::style_edit`), from API 0.2.11. */
  stylesheets?(): string[];
  styleRules?(path: string): unknown;
  setDeclaration?(rule: unknown, property: string, value: string | null): unknown;
  elementStyle?(target: string, variant: string | null, path: string, byte: number, end?: number | null): unknown;
  formatElement?(target: string, variant: string | null, path: string, byte: number, end: number | null,
    property: string, value: string | null): unknown;
  promote?(path: string, byte: number, to: unknown): unknown;
  masters?(): unknown;
  /** The step editor's reads and changes (SPEC §10.7, #154), from API 0.2.17. */
  deckSteps?(target: string, variant: string | null): unknown;
  moveStep?(target: string, variant: string | null, path: string, byte: number, end: number | null, to: number): unknown;
  setSteps?(target: string, variant: string | null, path: string, byte: number, end: number | null, steps: string): unknown;
  liveSamples?(target: string, variant: string | null, path: string, byte: number, end: number | null): unknown;
  setSamples?(target: string, variant: string | null, path: string, byte: number, end: number | null,
    samples: unknown): unknown;
  setMasterProperty?(sheet: string | null, target: unknown, property: string, value: string | null): unknown;
  /** Inspector forms and the insert menu in a language, from API 0.2.12. */
  inspectorForm?(target: string, variant: string | null, path: string, byte: number, end: number | null,
    lang: string | null): unknown;
  insertMenu?(lang: string | null): unknown;
  /** What the project's components add to the window for a build (#1563), from API 0.2.47. */
  contributions?(target: string, variant: string | null, version: string | null, lang: string | null): unknown;
  /** What the source pane asks (definitions, renames) and *Edit source*, from API 0.2.14. */
  definition?(path: string, byte: number): unknown;
  rename?(path: string, byte: number, to: string): unknown;
  sourceAt?(target: string, variant: string | null, version: string | null, page: number, x: number,
    y: number): unknown;
  /** Comments in the sources (SPEC §12.5, #173), from API 0.2.23. */
  comments?(path: string): unknown;
  commentEdits?(path: string, change: unknown): unknown;
  /** The top-level `#let` definitions and the changes that edit them (#160), from API 0.2.34. */
  definitions?(variant: string | null, version: string | null): unknown;
  definitionEdit?(change: unknown): unknown;
  /** The DOCX outline of a variant, from API 0.2.15. */
  docxOutline?(variant: string | null, version: string | null): unknown;
  /** The accessible mirror of a page and the file a build writes, from API 0.2.20. */
  /** The labels a build can refer to (#160), from API 0.2.33. */
  labels?(target: string, variant: string | null): unknown;
  /** Project settings (#160), from API 0.2.32. */
  settings?(): unknown;
  editSettings?(change: unknown, text?: string): { text: string; label: string };
  pageMirror?(target: string, variant: string | null, version: string | null, page: number): unknown;
  outputPath?(target: string, variant: string | null, version: string | null): string | null;
  /** Whether every build runs the leak check, from API 0.2.41 (#1571). */
  checksLeaks?(): boolean;
  /** The files evaluating any build reads, from API 0.2.52 (#1826). */
  filesRead?(): ReadFile[];
  /** What a screen reader says of a formula a maths editor has open, from API 0.2.26 (#155). */
  formulaSpeech?(target: string, variant: string | null, version: string | null, path: string, at: number): string | null;
  /** The compiler version the project pins and the addon's (API 0.1.0). */
  pin?(): Pin;
  /** A build compiled off the core's thread (API 0.1.4). */
  compileAsync?(target: string, variant: string | null, version: string | null): Promise<AddonBuilt>;
  compile?(target: string, variant: string | null, version: string | null): AddonBuilt;
  /** Graphic editing (SPEC §9.6, #156), from API 0.2.16. */
  graphic?(target: string, variant: string | null, path: string, at: number, version?: string | null): unknown;
  graphicLabel?(target: string, variant: string | null, path: string, at: number, part: number, x: number,
    y: number, version?: string | null): unknown;
}

/** Whether an API version (`0.2.29`) is `wanted` or later. */
export function apiAtLeast(api: string, wanted: string): boolean {
  const parts = (v: string) => v.split(".").map((n) => Number.parseInt(n, 10) || 0);
  const [a, b] = [parts(api), parts(wanted)];
  for (let i = 0; i < 3; i++) {
    if ((a[i] ?? 0) !== (b[i] ?? 0)) return (a[i] ?? 0) > (b[i] ?? 0);
  }
  return true;
}

/** A buffer's state, as folio-node's `Editor` answers it. */
export type BufferState = EditEvent["state"];

/** What folio-node's `Editor.storeChanged` answers. */
interface StoreEvent {
  buffers?: { path: string; change: "unchanged" | "reloaded" | "conflict" | "removed"; event: EditEvent | null }[];
}

/** What Studio calls of folio-node's `Editor`. */
export interface AddonEditor {
  open(project: AddonProject, path: string): BufferState;
  text(path: string): string;
  transact(project: AddonProject, path: string, label: string, ops: unknown[], group?: number | null): EditEvent;
  undo(project: AddonProject, path: string): EditEvent;
  redo(project: AddonProject, path: string): EditEvent;
  /** Structural maths editing (SPEC §12.4), from API 0.2.13. */
  mathFormula?(path: string, at: number, project?: AddonProject): unknown;
  mathEdit?(project: AddonProject, path: string, label: string, op: unknown, group: number | null): unknown;
  /** A drag of a drawing's part as one transaction (SPEC §9.6), from API 0.2.16. */
  graphicEdit?(project: AddonProject, path: string, label: string, op: unknown, group: number | null): EditEvent;
  save(project: AddonProject, store: Store, path: string): unknown;
  storeChanged(project: AddonProject, store: Store, changed: string[]): unknown;
}

/** What folio-node's `Typing.typeText` answers. */
export interface AddonKeystroke {
  page: number | null;
  list: Uint8Array | null;
  optimal: boolean;
  slow: string | null;
}

/** What Studio calls of folio-node's `Typing` (API 0.2.8): the typing fast path of one build. */
export interface AddonTyping {
  settle(project: AddonProject): boolean;
  typeText(project: AddonProject, path: string, start: number, end: number, text: string): AddonKeystroke;
  discard(): void;
  caret(project: AddonProject): unknown;
}

/** What Studio needs of folio-node. */
export interface Addon {
  version(): { api: string; compiler: string; commit?: string | null };
  /** Loads a language's spelling dictionary, from API 0.2.47 (D-1587-1; `dictionaries.ts`). */
  loadDictionary?(name: string, aff: Uint8Array, dic: Uint8Array): void;
  /** The project templates `folio new` writes, from API 0.2.31 (#160). */
  templates?(): import("../shared/messages.ts").Template[];
  /** The first-party components a new project can declare, from API 0.2.48 (D-1602-1). */
  components?(): import("../shared/messages.ts").DeclarableComponent[];
  /**
   * A template's files for a project in `project`, from API 0.2.44 (#1562);
   * `components` declared too from API 0.2.48 (D-1602-1). Throws why not.
   */
  templateFiles?(name: string, project: string, packageDir?: string | null, components?: string[]): { path: string; text: string }[];
  Project: { open(store: Store): AddonProject };
  Editor: new () => AddonEditor;
  /** The typing fast path, from API 0.2.8; without it every keystroke takes the full path. */
  Typing?: new (target: string, variant?: string | null) => AddonTyping;
  /** A presentation of a variant's live build (presentation mode, #154). */
  PresentSession?: new (project: AddonProject, variant?: string | null) => import("./present.ts").AddonPresentSession;
}

/**
 * A window's typing fast path: folio-node's `Typing` for the build it lays
 * out, and the project it was made for, which a project opened again
 * replaces.
 */
export interface WindowTyping {
  readonly typing: AddonTyping;
  readonly build: string;
  readonly epoch: number;
}

/** How many changes the core keeps for windows that have not asked yet. */
const KEPT = 512;

/**
 * The project's files in memory, as the main process read them. A write
 * (a save) is kept here and sent to the main process, which writes it to
 * the folder; when the watcher reports it back, the editor finds the same
 * bytes and knows it for its own write (SPEC §12.4). Until the main process
 * says that it is written, the watcher may still report what stood there
 * before (#1968).
 */
export class FileStore implements Store {
  readonly files = new Map<string, Uint8Array>();
  /** What each file holds on disk, as last read there or written. */
  readonly disk = new Map<string, Uint8Array>();
  /** Whether writes replace only what `disk` says, as an autosave's do. */
  guarded = false;
  /** The last write of each file that is not on disk yet, by its id. */
  private readonly writing = new Map<string, number>();
  /** What each write not answered yet writes. */
  private readonly sent = new Map<number, Uint8Array>();
  private idlers: (() => void)[] = [];
  private lastWrite = 0;
  private readonly send: (message: CoreMessage) => void;

  constructor(send: (message: CoreMessage) => void) {
    this.send = send;
  }

  paths(): string[] { return [...this.files.keys()]; }
  read(path: string): Uint8Array | null { return this.files.get(path) ?? null; }
  write(path: string, bytes: Uint8Array): void {
    const copy = new Uint8Array(bytes);
    this.files.set(path, copy);
    const id = ++this.lastWrite;
    this.writing.set(path, id);
    this.sent.set(id, copy);
    this.send({ type: "write", path, bytes: new Uint8Array(copy), id,
      ...(this.guarded ? { over: this.disk.get(path) ?? null } : {}) });
  }
  remove(path: string): boolean {
    const had = this.files.delete(path);
    this.disk.delete(path);
    this.writing.delete(path);
    this.settle();
    if (had) this.send({ type: "remove", path });
    return had;
  }

  /** Write `id` of a file is on disk, or failed. Whether it was the file's last write. */
  wrote(path: string, id: number, written = true): boolean {
    const bytes = this.sent.get(id);
    this.sent.delete(id);
    // One forgotten: another project's, or of a file removed since.
    if (!this.writing.has(path) || !bytes) return false;
    if (written) this.disk.set(path, bytes);
    if (this.writing.get(path) !== id) return false;
    this.writing.delete(path);
    this.settle();
    return true;
  }

  /** Settles once every write so far is on disk, or failed. */
  idle(): Promise<void> {
    if (this.writing.size === 0) return Promise.resolve();
    return new Promise((resolve) => this.idlers.push(resolve));
  }

  private settle(): void {
    if (this.writing.size > 0) return;
    for (const resolve of this.idlers.splice(0)) resolve();
  }

  /** The write of a file that is not on disk yet, by its id. */
  writeOf(path: string): number | null { return this.writing.get(path) ?? null; }

  /** Whether a write of a file is not on disk yet. */
  isWriting(path: string): boolean { return this.writing.has(path); }

  /** Forgets every file, as when another project opens. */
  clear(): void {
    this.files.clear();
    this.disk.clear();
    this.writing.clear();
    this.sent.clear();
    this.settle();
  }
}

/** How long after the last edit an autosave writes the files (SPEC §12.4), in ms. */
export const AUTOSAVE_IDLE = 1000;
/** How long after a save that failed the next autosave tries again, in ms. */
const AUTOSAVE_RETRY = 5000;

/** A change kept for windows, with the window that made it (0 for none). */
interface Logged { origin: number; change: BufferChange }

/** The core process's project and editor. */
export class StudioCore {
  private project: AddonProject | null = null;
  /** Whether each buffer edited has changes not saved, as its last event said. */
  private readonly modified = new Map<string, boolean>();
  /**
   * The buffers whose last save did not reach the disk, with why (#2033):
   * the editor takes them for saved, and they are not.
   */
  private readonly unwritten = new Map<string, string>();
  /** The buffers whose file changed on disk under unsaved edits: only a save asked for writes over it. */
  private readonly conflicts = new Set<string>();
  /** The windows with an input method's composition open, which an autosave would write half made. */
  private readonly composing = new Set<number>();
  private timer: ReturnType<typeof setTimeout> | null = null;
  private readonly autosaves: number | null;
  /**
   * The files on disk the project's read left out (too large, links out of
   * the folder), case-folded: a new or renamed file must not replace one.
   */
  private held = new Set<string>();
  private heldPaths: string[] = [];
  /** The paths of a rename on disk not yet done: not saved, and not read from the watcher. */
  private readonly renaming = new Set<string>();
  private editor: AddonEditor | null = null;
  private name = "";
  private openError: string | null = null;
  private revision = 0;
  // Raised by every change of the sources (edits, reloads, a project
  // opened), not by saves.
  private sources = 0;
  private epoch = 0;
  private readonly store: FileStore;
  private readonly addon: Addon;
  private log: Logged[] = [];
  // The revision before which changes are no longer in the log.
  private floor = 0;
  private waiters: { since: number; resolve: () => void }[] = [];

  /** The project's paths as the windows last heard of them, sorted. */
  private listed: string[] = [];

  /** Steps on disk sent to the main process, by id, waiting for its answer. */
  private readonly asked = new Map<number, (error: string | null) => void>();
  private asks = 0;
  private readonly send: (message: CoreMessage) => void;

  /** `autosaves`: how long after the last edit files are saved, in ms, or null for never. */
  constructor(addon: Addon, send: (message: CoreMessage) => void, autosaves: number | null = null) {
    this.addon = addon;
    this.autosaves = autosaves;
    this.send = send;
    this.store = new FileStore(send);
  }

  /** The main process's answer to a step on disk: its error, or null. */
  done(id: number, error: string | null): void {
    const answer = this.asked.get(id);
    this.asked.delete(id);
    answer?.(error);
  }

  /** Sends a step on disk to the main process, settled when it is done there. */
  private onDisk(step: { type: "create"; path: string; bytes: Uint8Array }
    | { type: "export"; path: string; bytes: Uint8Array; read: ReadFile[] } | { type: "rename"; from: string; to: string }): Promise<void> {
    const id = ++this.asks;
    return new Promise((resolve, reject) => {
      this.asked.set(id, (error) => (error === null ? resolve() : reject(new Error(error))));
      this.send({ ...step, id });
    });
  }

  /** Opens a project from its files; the error, or null. */
  open(name: string, files: ProjectFile[], held: string[] = []): string | null {
    this.held = new Set(held.map((p) => p.normalize("NFC").toLowerCase()));
    this.heldPaths = held;
    this.modified.clear();
    this.unwritten.clear();
    this.conflicts.clear();
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
    // Steps on disk still waiting were the other project's.
    for (const answer of this.asked.values()) answer("another project opened");
    this.asked.clear();
    this.store.clear();
    for (const file of files) {
      this.store.files.set(file.path, file.bytes);
      this.store.disk.set(file.path, file.bytes);
    }
    this.listed = this.store.paths().sort();
    this.name = name;
    this.epoch += 1;
    this.sources += 1;
    this.log = [];
    this.floor = this.revision + 1;
    try {
      this.project = this.addon.Project.open(this.store);
      this.editor = new this.addon.Editor();
      this.openError = null;
    } catch (e) {
      this.project = null;
      this.editor = null;
      this.openError = e instanceof Error ? e.message : String(e);
    }
    this.bump();
    return this.openError;
  }

  /** Takes in files that changed on disk (SPEC §12.4's saving rules). */
  changed(files: { path: string; bytes: Uint8Array | null }[]): void {
    const changed: string[] = [];
    for (const { path, bytes } of files) {
      // Read before a write that is on its way: the watcher reads the file
      // again once that is on disk.
      if (this.renaming.has(path) || this.store.isWriting(path)) continue;
      const before = this.store.files.get(path);
      if (bytes === null) {
        // A path that is gone may have been a directory: its files go too.
        const gone = [...this.store.files.keys()].filter((p) => p === path || (p.startsWith(`${path}/`) && !this.store.isWriting(p)));
        for (const p of gone) {
          this.store.disk.delete(p);
          if (!this.unwritten.has(p)) this.store.files.delete(p);
          else if (!this.conflicts.has(p)) this.conflict(p);
        }
        changed.push(...gone.filter((p) => !this.unwritten.has(p)));
        continue;
      }
      const held = this.store.disk.get(path);
      this.store.disk.set(path, bytes);
      if (this.unwritten.has(path)) {
        // The editor takes this buffer for saved, and would give its text
        // up for the disk's.
        if (!(held && equal(held, bytes)) && !this.conflicts.has(path)) this.conflict(path);
        continue;
      }
      if (before && equal(before, bytes)) continue;
      this.store.files.set(path, bytes);
      changed.push(path);
    }
    if (changed.length === 0 || !this.project || !this.editor) return;
    this.took(changed);
  }

  /**
   * The main process has written a file (`write`), or could not: a buffer
   * whose save failed has unsaved changes again, and every window hears of
   * it. `changed`: the file on disk was not the one an autosave was to
   * replace, a conflict.
   */
  wrote(path: string, id: number, error: string | null = null, changed = false): void {
    const last = this.store.wrote(path, id, error === null);
    const saved = this.saves.delete(id);
    if (error === null || !last || !saved || !this.project) return;
    this.modified.set(path, true);
    this.unwritten.set(path, error);
    if (changed) this.conflict(path);
    else this.unsaved("unsaved", path);
    // A conflict waits for its user; the rest is tried again.
    if (!changed && !this.timer) this.saveLater(AUTOSAVE_RETRY);
  }

  /** A file changed on disk under unsaved edits, which its buffer keeps. */
  private conflict(path: string): void {
    this.conflicts.add(path);
    this.unsaved("conflict", path);
  }

  /** Tells every window that a buffer has unsaved changes, though it was saved. */
  private unsaved(kind: "unsaved" | "conflict", path: string): void {
    const state = { ...this.editor!.open(this.need(), path), modified: true };
    this.bump();
    this.record(0, { revision: this.revision, kind, path, event: { path, changes: [], state } });
  }

  // ---- Autosave, and saving before the session ends (SPEC §12.4, #2033) ----

  /** The writes that saved buffers, by id. */
  private readonly saves = new Set<number>();

  /** The buffers with changes that are not on disk, or not on their way there. */
  private dirty(): string[] {
    return [...this.modified].filter(([, modified]) => modified).map(([path]) => path).sort();
  }

  /** Saves the buffers `ms` from now, unless an edit puts it off. */
  private saveLater(ms = this.autosaves): void {
    if (this.autosaves === null || ms === null) return;
    if (this.timer) clearTimeout(this.timer);
    const timer = setTimeout(() => {
      // Keystrokes that came while the core was busy are taken first, and
      // put the save off.
      setTimeout(() => {
        if (this.timer !== timer) return;
        this.timer = null;
        this.autosave();
      });
    }, ms);
    this.timer = timer;
  }

  /**
   * Saves every buffer with unsaved changes, but one whose file changed on
   * disk: that one waits for a save asked for. Not while an input method
   * composes: what stands in the text then is not yet the writer's.
   */
  private autosave(): void {
    if (!this.project || this.composing.size > 0) return;
    let again: number | null = null;
    for (const path of this.dirty()) {
      if (this.conflicts.has(path)) continue;
      if (this.store.isWriting(path) || this.renaming.has(path)) {
        again ??= this.autosaves;
        continue;
      }
      try {
        this.save(path, false);
      } catch {
        // Still modified, and shown so.
        again = AUTOSAVE_RETRY;
      }
    }
    if (again !== null) this.saveLater(again);
  }

  /** Whether a window has an input method's composition open. */
  setComposing(window: number, open: boolean): void {
    if (open) {
      this.composing.add(window);
    } else if (this.composing.delete(window) && this.dirty().length > 0) {
      this.saveLater();
    }
  }

  /** A window is gone, its composition with it. */
  left(window: number): void { this.setComposing(window, false); }

  /**
   * Saves every buffer with unsaved changes before the session ends, those
   * named in `over` even where their file changed on disk: what is still
   * not saved, once every write is on disk or failed.
   */
  async saveAll(over: string[]): Promise<Unsaved[]> {
    // An autosave on its way first, so that this one knows what is on disk.
    await this.store.idle();
    const refused = new Map<string, Unsaved>();
    // Again for a buffer edited while it was saved.
    for (let tries = 0; tries < 3; tries++) {
      const paths = this.dirty().filter((path) => !refused.has(path) && (tries === 0 || !this.unwritten.has(path))
        && (over.includes(path) || !this.conflicts.has(path)));
      if (paths.length === 0) break;
      for (const path of paths) {
        try {
          this.save(path, over.includes(path));
        } catch (e) {
          refused.set(path, { path, reason: "failed", message: e instanceof Error ? e.message : String(e) });
        }
      }
      await this.store.idle();
    }
    return this.dirty().map((path) => refused.get(path) ?? (this.conflicts.has(path)
      ? { path, reason: "changed", message: "it changed on disk after these edits began" }
      : { path, reason: "failed", message: this.unwritten.get(path) ?? "it was edited while it was saved" }));
  }

  /** Tells the project of files changed in the store, and every window of it. */
  private took(changed: string[]): void {
    const answer = this.editor!.storeChanged(this.project!, this.store, changed) as StoreEvent | null;
    this.sources += 1;
    this.bump();
    if (changed.includes("folio.toml")) {
      this.record(0, { revision: this.revision, kind: "settings", path: "folio.toml", event: null });
    }
    this.list();
    // Open buffers that took the disk's text, kept theirs or closed: every
    // window hears of it.
    for (const buffer of answer?.buffers ?? []) {
      const kind = ({ reloaded: "reload", conflict: "conflict", removed: "removed" } as const)[
        buffer.change as "reloaded" | "conflict" | "removed"];
      if (kind) this.record(0, { revision: this.revision, kind, path: buffer.path, event: buffer.event });
      // A buffer that took the disk's text, or closed, has nothing unsaved.
      if (buffer.change === "reloaded" || buffer.change === "removed") this.modified.delete(buffer.path);
      if (buffer.change === "conflict") this.conflicts.add(buffer.path);
      else if (this.conflicts.delete(buffer.path) && this.modified.get(buffer.path)) {
        // The disk holds what it held before the edits again.
        this.saveLater();
      }
    }
  }

  /**
   * Tells every window when files came or went since they last heard. The
   * watcher may report a file it read just before it was deleted here, and
   * that it is gone only after a window listed it again, so each change of
   * the list is told (#1859).
   */
  private list(): void {
    const paths = this.store.paths().sort();
    if (paths.length === this.listed.length && paths.every((p, i) => p === this.listed[i])) return;
    this.listed = paths;
    this.record(0, { revision: this.revision, kind: "files", path: "", event: null });
  }

  // ---- What a window calls, through `windowApi` ----

  /**
   * Brings a file into the project (#160): written under `assets/` by its
   * name, made safe for a path and numbered where the name is taken in the
   * store or in `taken`, and
   * given to the project at once, so that a call naming it builds. Answers
   * its path in the project.
   */
  addFile(name: string, bytes: Uint8Array, taken: string[] = []): string {
    this.need();
    // `taken`: what the folder holds under `assets/`, files the project
    // does not read (too large, or links out of it) among them.
    const path = assetPath(name, new Set([...this.store.files.keys(), ...taken]));
    this.store.write(path, bytes);
    this.took([path]);
    return path;
  }

  /**
   * Makes a new source or stylesheet (#1568): `path` checked as a project
   * path ([`projectFilePath`]) and not taken, its text written and given to
   * the project at once. Answers its path.
   */
  async newFile(path: string, text: string): Promise<string> {
    this.need();
    const checked = this.folderCase(projectFilePath(path, this.takenPaths()));
    if (!/\.(fol|fsty)$/u.test(checked)) throw new Error("a new file is a source (.fol) or a stylesheet (.fsty)");
    const bytes = new TextEncoder().encode(text);
    // Made on disk first, where no file of that name may be, read or not.
    const epoch = this.epoch;
    await this.onDisk({ type: "create", path: checked, bytes });
    if (this.epoch !== epoch) throw new Error("another project opened");
    this.store.files.set(checked, bytes);
    this.store.disk.set(checked, bytes);
    this.took([checked]);
    return checked;
  }

  /**
   * Renames a file of the project (#1568), refusing the manifest, the
   * lockfile, the entry file and a source with changes not saved. What
   * names the file (an import, `styles`, an image's path) is not changed.
   * Moved on disk first, in one step that never replaces another file;
   * the project takes the new name once that is done. Answers the new
   * path.
   */
  async renameFile(from: string, to: string): Promise<string> {
    this.need();
    const bytes = this.movable(from);
    const folded = (p: string) => p.normalize("NFC").toLowerCase();
    // Every other file is taken, by its folded name: on a file system that
    // folds case, `a.fol` beside `A.fol` is the same file.
    const checked = this.folderCase(projectFilePath(to, this.takenPaths(from)));
    if (this.renaming.has(checked)) throw new Error(`${checked} is taken`);
    if (checked === from) return from;
    if (folded(checked) === "folio.toml" || folded(checked) === "folio.lock") {
      throw new Error(`${checked} is the project's own: a file is not renamed to it`);
    }
    const extension = (p: string) => /\.[^./]*$/u.exec(p)?.[0].toLowerCase() ?? "";
    if (extension(checked) !== extension(from)) {
      throw new Error(`${from} keeps its extension (${extension(from) || "none"}): a rename does not change what a file is`);
    }
    // Until it settles, saves of either name wait and the watcher's word
    // on them is not taken: the move is this core's own.
    const epoch = this.epoch;
    this.renaming.add(from).add(checked);
    try {
      await this.onDisk({ type: "rename", from, to: checked });
      if (this.epoch !== epoch) throw new Error("another project opened");
      if (this.modified.get(from)) {
        // Edited while the disk moved it: moved back, so the edit stays
        // with its file, and kept in its buffer where that fails.
        const back = await this.onDisk({ type: "rename", from: checked, to: from }).then(() => true, () => false);
        throw new Error(back
          ? `${from} changed while it was renamed: it keeps its name`
          : `${from} changed while it was renamed and could not be moved back: on disk it is ${checked} now; save ${from} to keep your edits`);
      }
    } finally {
      this.renaming.delete(from);
      this.renaming.delete(checked);
    }
    for (const kept of [this.store.files, this.store.disk]) {
      kept.delete(from);
      kept.set(checked, bytes);
    }
    this.modified.delete(from);
    this.took([from, checked]);
    return checked;
  }

  /** Deletes a file of the project (#1568), refusing what `renameFile` refuses. */
  deleteFile(path: string): void {
    this.need();
    this.movable(path);
    this.store.remove(path);
    this.modified.delete(path);
    this.took([path]);
  }

  /** A file's bytes, where it may be renamed or deleted. */
  private movable(path: string): Uint8Array {
    const bytes = this.store.files.get(path);
    if (!bytes) throw new Error(`${path} is not a file of the project`);
    if (this.renaming.has(path)) throw new Error(`${path} is being renamed`);
    if (path === "folio.toml" || path === "folio.lock") throw new Error(`${path} is the project's own: it is not renamed or deleted here`);
    if (path === this.entryFile()) throw new Error(`${path} is the entry file: change the entry in Project Settings first`);
    if (this.modified.get(path)) throw new Error(`${path} has changes not saved: save it first`);
    return bytes;
  }

  /**
   * A path with its folders in the case of the project's folders of that
   * name, as a file system that folds case puts it: `Chapters/one.fol`
   * goes into `chapters/` where that is there.
   */
  private folderCase(path: string): string {
    const parts = path.split("/");
    const known = [...this.store.files.keys(), ...this.heldPaths];
    for (let i = 0; i < parts.length - 1; i++) {
      const prefix = parts.slice(0, i + 1).join("/").toLowerCase();
      const match = known.find((p) => p.split("/").length > i + 1 && p.split("/").slice(0, i + 1).join("/").normalize("NFC").toLowerCase() === prefix);
      if (match) parts[i] = match.split("/")[i]!.normalize("NFC");
    }
    return parts.join("/");
  }

  /** The project's paths and their folders, case-folded, but `except`. */
  private takenPaths(except?: string): Set<string> {
    const taken = new Set<string>();
    for (const path of [...this.store.files.keys(), ...this.held]) {
      if (path === except) continue;
      const folded = path.normalize("NFC").toLowerCase();
      taken.add(folded);
      // Its folders too, ending in `/`: a file cannot take a folder's name.
      for (let at = folded.indexOf("/"); at > 0; at = folded.indexOf("/", at + 1)) taken.add(folded.slice(0, at + 1));
    }
    return taken;
  }

  /** The paths of the project's files (#160), for pickers of its data files. */
  filePaths(): string[] {
    this.need();
    return [...this.store.files.keys()].sort();
  }

  /** What a window shows of `folio.toml` (#160), from API 0.2.32. */
  settings(): unknown {
    const project = this.need();
    if (!project.settings) throw new Error("this addon reads no settings: it needs folio-node 0.2.32 or later");
    return project.settings();
  }

  /**
   * Makes a change to `folio.toml` (#160): written to the folder at once,
   * as a settings dialog applies its changes, not kept as an undo step.
   * Every window hears of it. Answers the settings after it.
   */
  editSettings(change: unknown): unknown {
    const project = this.need();
    if (!project.editSettings) throw new Error("this addon edits no settings: it needs folio-node 0.2.32 or later");
    // The file as the folder holds it: one saved with an error was not read.
    const now = this.store.files.get("folio.toml");
    const { text } = project.editSettings(change, now ? new TextDecoder().decode(now) : undefined);
    this.store.write("folio.toml", new TextEncoder().encode(text));
    this.took(["folio.toml"]);
    return project.settings!();
  }

  info(): ProjectInfo {
    const { api, compiler } = this.addon.version();
    return {
      name: this.name, error: this.openError, entry: this.entry(), compiler, api,
      revision: this.revision, epoch: this.epoch, pin: this.project?.pin?.() ?? null,
    };
  }

  /**
   * Opens a buffer on a source, or finds it open: its text and state, and
   * the project's revision, whose changes the text holds.
   */
  openBuffer(path: string): { text: string; state: BufferState; revision: number } {
    const project = this.need();
    const state = this.marked(path, this.editor!.open(project, path));
    return { text: this.editor!.text(path), state, revision: this.revision };
  }

  /**
   * Runs editing operations as one transaction on a source's buffer. With
   * a window's typing fast path, a transaction that replaces text is read
   * by it first, and the answer carries the page it set again
   * (`EditEvent.page`) where the edit takes it, as @folio/editor's
   * `addonCore` does.
   */
  transact(
    origin: number, path: string, label: string, ops: unknown[], group: number | null,
    fast: WindowTyping | null = null,
  ): EditEvent {
    this.openIfClosed(path);
    const project = this.need();
    const typing = fast && fast.epoch === this.epoch ? fast.typing : null;
    const edit = typing && ops.length === 1 ? typedEdit(ops[0]) : null;
    if (!typing || !edit) return this.edited(origin, this.editor!.transact(project, path, label, ops, group));
    // The fast path reads the edit before the project takes it, so that
    // its page is set from the last layout.
    let keystroke: AddonKeystroke | null = null;
    try {
      keystroke = typing.typeText(project, path, edit.start, edit.end, edit.text);
    } catch {
      // A keystroke the project did not take as read: it starts again.
      typing.discard();
    }
    let event: EditEvent;
    try {
      event = this.editor!.transact(project, path, label, ops, group);
    } catch (error) {
      typing.discard();
      throw error;
    }
    const [change] = event.changes;
    const made = event.changes.length === 1 && change!.length === 1
      && change![0]!.start === edit.start && change![0]!.end === edit.end && change![0]!.text === edit.text;
    // The editor wrote another edit (an escape): the page is not of it.
    if (!made) typing.discard();
    // Other windows hear of the edit without the page, which is of this
    // window's build.
    this.edited(origin, event);
    if (!made || !keystroke || keystroke.page === null || !keystroke.list) return event;
    return { ...event, page: { index: keystroke.page, list: new Uint8Array(keystroke.list) } };
  }

  /**
   * A typing fast path for a window's build, settled on its pages just
   * laid out: the one it had where it is of the same build and project,
   * else a new one; null where the addon has none or the build is not laid
   * out page by page (a target other than PDF or live, or a version).
   */
  settleTyping(build: Build, had: WindowTyping | null): WindowTyping | null {
    const Typing = this.addon.Typing;
    if (!Typing || !this.project || build.version !== null || (build.target !== "pdf" && build.target !== "live")) {
      return null;
    }
    const key = JSON.stringify([build.target, build.variant]);
    let fast = had && had.build === key && had.epoch === this.epoch ? had : null;
    if (!fast) {
      try {
        fast = { typing: new Typing(build.target, build.variant ?? undefined), build: key, epoch: this.epoch };
      } catch {
        return null;
      }
    }
    // A keystroke read and not made is dropped; a typist that cannot
    // settle still leaves the pages laid out, its keystrokes taking the
    // full path.
    try {
      fast.typing.settle(this.project);
    } catch {
      fast.typing.discard();
      try {
        fast.typing.settle(this.project);
      } catch {
        // Unsettled: every keystroke takes the full path.
      }
    }
    return fast;
  }

  /** The caret stops of the page a window's fast path set for its last keystroke, or null. */
  typedCaret(fast: WindowTyping | null): unknown {
    if (!fast || fast.epoch !== this.epoch || !this.project) return null;
    const caret = fast.typing.caret(this.project);
    return typeof caret === "string" ? JSON.parse(caret) as unknown : caret ?? null;
  }

  undo(origin: number, path: string): EditEvent {
    this.openIfClosed(path);
    return this.edited(origin, this.editor!.undo(this.need(), path));
  }

  redo(origin: number, path: string): EditEvent {
    this.openIfClosed(path);
    return this.edited(origin, this.editor!.redo(this.need(), path));
  }

  /** The text of a buffer as the core holds it now. */
  bufferText(path: string): string {
    this.openIfClosed(path);
    return this.editor!.text(path);
  }

  /**
   * The formula around byte `at` of a buffer, as `Editor.mathFormula` reads it, or null where the addon reads none;
   * a component's maths functions with their arguments named by parameter (`param`, API 0.2.49).
   */
  mathFormula(path: string, at: number): unknown {
    this.openIfClosed(path);
    return this.editor!.mathFormula?.(path, at, this.need()) ?? null;
  }

  /** Makes a structural maths operation (`Editor.mathEdit`) as a transaction of window `origin`: its event and the caret after it. */
  mathEdit(origin: number, path: string, label: string, op: unknown, group: number | null): { event: EditEvent; caret: unknown } {
    this.openIfClosed(path);
    const editor = this.editor!;
    if (!editor.mathEdit) throw new Error("this addon cannot edit formulas: it needs folio-node 0.2.13 or later");
    const made = editor.mathEdit(this.need(), path, label, op, group) as { event: EditEvent; caret: unknown };
    return { event: this.edited(origin, made.event), caret: made.caret };
  }

  /** Makes a drag of a drawing's part (`Editor.graphicEdit`) on a source's buffer, as a transaction of window `origin`. */
  graphicEdit(origin: number, path: string, label: string, op: unknown, group: number | null): EditEvent {
    this.openIfClosed(path);
    const editor = this.editor!;
    if (!editor.graphicEdit) throw new Error("this addon cannot edit drawings: it needs folio-node 0.2.16 or later");
    return this.edited(origin, editor.graphicEdit(this.need(), path, label, op, group));
  }

  /**
   * Saves a buffer through the store: the main process writes the file. Its
   * state. An autosave is not `over` what changed on disk meanwhile.
   */
  save(path: string, over = true): BufferState {
    if (this.renaming.has(path)) throw new Error(`${path} is being renamed: save it again in a moment`);
    this.openIfClosed(path);
    let state: BufferState;
    this.store.guarded = !over;
    try {
      state = this.editor!.save(this.need(), this.store, path) as BufferState;
    } finally {
      this.store.guarded = false;
    }
    const write = this.store.writeOf(path);
    if (write !== null) this.saves.add(write);
    this.modified.set(path, state.modified);
    this.unwritten.delete(path);
    this.conflicts.delete(path);
    this.bump();
    // Every window hears that it was saved, the one that saved it too.
    this.record(-1, { revision: this.revision, kind: "saved", path, event: { path, changes: [], state } });
    // A file deleted on disk under its unsaved edits is there again.
    this.list();
    return state;
  }

  /** The pages of a build, laid out for editing; with `ghosts`, with what its variant hides faded in. */
  pages(build: Build, ghosts = false): AddonPages {
    const project = this.need();
    if (!ghosts) return project.pages(build.target, build.variant, build.version);
    if (!project.ghostPages) throw new Error("this addon cannot show hidden content: it needs folio-node 0.2.25 or later");
    return project.ghostPages(build.target, build.variant, build.version);
  }

  /** Whether the addon lays out pages with what a variant hides (API 0.2.25). */
  get canShowHidden(): boolean {
    return typeof this.project?.ghostPages === "function";
  }

  /** A count that every change of the sources raises, and a save does not. */
  get sourcesRevision(): number {
    return this.sources;
  }

  /**
   * Exports builds (SPEC §12.4, #158): each compiled with the addon's
   * compiler and written where `[output] path` puts it, as `folio build`
   * writes it; every declared build but the live one where `builds` is
   * null. A build with errors writes nothing, and none is written over a
   * file that it, or the evaluation of any build, reads (#1826). The answer says which
   * compiler built them and the one the project pins, which the window
   * shows where they differ (SPEC §2.4, D-1385-2).
   */
  async exportBuilds(builds: Build[] | null): Promise<Exported> {
    const project = this.need();
    if (!project.outputPath || !(project.compileAsync || project.compile)) {
      throw new Error("this addon cannot export: it needs folio-node 0.2.20 or later");
    }
    const outputPath = project.outputPath.bind(project);
    const checks = project.checksLeaks?.() ?? null;
    const chosen = builds ?? project.builds().filter((b) => b.target !== "live");
    const files: ExportedFile[] = [];
    const problem = (e: unknown) => (e instanceof Error ? e.message : String(e));
    const nothing = { leaks: null, leakMessages: [], diagnostics: [], report: null, ms: 0 };
    for (const build of chosen) {
      const { target, variant, version } = build;
      // Each build on its own: one that fails, or that an edit cancels,
      // is reported, and the others are still exported.
      const started = performance.now();
      try {
        const path = outputPath(target, variant, version);
        if (path === null) {
          files.push({ build, path: null, errors: 0, warnings: 0, problem: "this build writes no file", ...nothing });
          continue;
        }
        const built = project.compileAsync
          ? await project.compileAsync(target, variant, version)
          : project.compile!(target, variant, version);
        const diagnostics: ExportDiagnostic[] = (JSON.parse(built.diagnostics) as DiagnosticJson[])
          .map(({ severity, code, message, location, hints }) => ({ severity, code: code ?? null, message,
            at: location ? `${location.path}${location.start ? `, line ${location.start.line}` : ""}` : null,
            hints: hints ?? [] }));
        const errors = diagnostics.filter((d) => d.severity === "error").length;
        const warnings = diagnostics.filter((d) => d.severity === "warning").length;
        const found = diagnostics.filter((d) => d.code !== null && LEAK_CODES.has(d.code)).map(placed);
        const unsearched = diagnostics.filter((d) => d.code === UNSEARCHED).map(placed);
        // A leak found is a leak whether or not every build is checked.
        // None found is a pass only where the check ran over a file that
        // was written and searched whole; a build that failed for another
        // reason was not checked.
        const wrote = !built.hasErrors && built.output !== null;
        // A PDF the check could not read back whole is an error (#1841).
        const unread = diagnostics.some((d) => d.code === UNSEARCHED && d.severity === "error");
        const leaks: LeakState | null = found.length > 0 ? "leaked"
          : unread ? "incomplete"
          : !wrote ? null
          : checks !== true ? "unchecked"
          : unsearched.length > 0 ? "incomplete"
          : "passed";
        const leakMessages = found.length > 0 ? found : leaks === "incomplete" ? unsearched : [];
        const report = built.report ? (JSON.parse(built.report) as { items?: ExportReportItem[] }).items ?? [] : null;
        const ms = Math.round(performance.now() - started);
        if (built.hasErrors || !built.output) {
          files.push({ build, path: null, errors, warnings,
            problem: built.hasErrors ? `${errors} error${errors === 1 ? "" : "s"}` : "nothing was made",
            leaks, leakMessages, diagnostics, report, ms });
          continue;
        }
        // An output is no source, so the store does not keep it: the
        // project leaves outputs out (SPEC §6.4).
        // Refused by the main process where a build reads the file: this
        // one or any other, as each is exported by itself (#1826).
        const read = [...built.files ?? [], ...project.filesRead?.() ?? []];
        const refused = await this.onDisk({ type: "export", path, bytes: new Uint8Array(built.output), read })
          .then(() => null, problem);
        files.push({ build, path: refused === null ? path : null, errors, warnings, problem: refused, leaks, leakMessages,
          diagnostics, report, ms });
      } catch (e) {
        files.push({ build, path: null, errors: 0, warnings: 0, problem: problem(e), ...nothing,
          ms: Math.round(performance.now() - started) });
      }
    }
    return { pin: project.pin?.() ?? null, files };
  }

  /**
   * The builds an export can write and where each writes (#1571): every
   * declared build, in every version, but the live one, with the path
   * `[output] path` gives it, and whether every build runs the leak check.
   */
  exportPlan(): ExportPlan {
    const project = this.need();
    const builds = project.builds().filter((b) => b.target !== "live").map((build) => {
      let path: string | null = null;
      try {
        path = project.outputPath?.(build.target, build.variant, build.version) ?? null;
      } catch {
        path = null;
      }
      return { build, path };
    });
    return { pin: project.pin?.() ?? null, checksLeaks: project.checksLeaks?.() ?? null, builds };
  }

  /** The panels' calls on the project (@folio/panels' `PanelsCore`). */
  get panels(): AddonProject {
    return this.need();
  }

  /** The project open, for a presentation (`present.ts`). */
  get openProject(): AddonProject {
    return this.need();
  }

  /** Which project is open: it goes up each time one is opened. */
  get projectEpoch(): number {
    return this.epoch;
  }

  /** The addon, for a presentation's session. */
  get addonModule(): Addon {
    return this.addon;
  }

  /**
   * The changes a window did not make itself since `since`, once there
   * are any: at once when there are, else when the next comes.
   */
  async changes(window: number, since: number, epoch: number): Promise<Changes> {
    for (;;) {
      const answer = this.changesNow(window, since, epoch);
      if (answer.revision > since || answer.epoch !== epoch) return answer;
      await new Promise<void>((resolve) => this.waiters.push({ since, resolve }));
    }
  }

  private changesNow(window: number, since: number, epoch: number): Changes {
    const lost = epoch === this.epoch && since < this.floor;
    return {
      revision: this.revision,
      epoch: this.epoch,
      changes: this.log.filter((l) => l.change.revision > since && l.origin !== window).map((l) => l.change),
      lost,
    };
  }

  /** A buffer's state as it is on disk: modified too where its last save did not get there. */
  private marked(path: string, state: BufferState): BufferState {
    return this.unwritten.has(path) ? { ...state, modified: true } : state;
  }

  private edited(origin: number, event: EditEvent): EditEvent {
    event = { ...event, state: this.marked(event.path, event.state) };
    this.modified.set(event.path, event.state.modified);
    this.saveLater();
    this.sources += 1;
    this.bump();
    this.record(origin, { revision: this.revision, kind: "edit", path: event.path, event });
    return event;
  }

  private record(origin: number, change: BufferChange): void {
    this.log.push({ origin, change });
    if (this.log.length > KEPT) {
      const dropped = this.log.splice(0, this.log.length - KEPT);
      this.floor = dropped.at(-1)!.change.revision;
    }
  }

  private need(): AddonProject {
    if (!this.project) throw new Error("no project is open");
    return this.project;
  }

  private openIfClosed(path: string): void {
    this.editor!.open(this.need(), path);
  }

  /** The manifest's `entry`, else the first source. */
  /**
   * The entry file as the compiler reads the manifest (#1568), where the
   * addon reads settings; else as `entry` reads it.
   */
  private entryFile(): string | null {
    try {
      const read = this.project?.settings?.() as { entry?: unknown } | undefined;
      if (typeof read?.entry === "string") return read.entry;
    } catch {
      // A manifest the compiler does not read: as `entry` reads it.
    }
    return this.entry();
  }

  private entry(): string | null {
    if (!this.project) return null;
    const manifest = this.store.files.get("folio.toml");
    if (manifest) {
      let section = "";
      for (const line of new TextDecoder().decode(manifest).split(/\r?\n/)) {
        const header = /^\s*\[([^\]]+)\]/.exec(line);
        if (header) section = header[1]!.trim();
        const entry = /^\s*entry\s*=\s*"([^"]+)"/.exec(line);
        if (section === "project" && entry) return entry[1]!;
      }
    }
    return this.project.sources()[0] ?? null;
  }

  private bump(): void {
    this.revision += 1;
    // Wakes every window waiting; each answers with what it did not make.
    const waiters = this.waiters;
    this.waiters = [];
    for (const waiter of waiters) waiter.resolve();
  }
}

/**
 * The calls a window may make over its port, as an object for
 * @folio/client's `serve`: methods only, so that nothing else of the core
 * is reachable. Each window is numbered, so that it is not told of its own
 * edits; glyphs come from the pages a layout's token names, as
 * @folio/editor's `KeptPages` keeps them: the latest pages of each font key.
 */
export function windowApi(core: StudioCore, window: number): object {
  const fonts = new Map<number, string>();
  const byFonts = new Map<string, AddonPages>();
  let pages: AddonPages | null = null;
  let token = 0;
  // The typing fast path of the build this window laid out last.
  let typing: WindowTyping | null = null;
  // The sources' revision when the window's last pages were laid out.
  let laidAt = -1;
  let laidOut: { target: string; variant: string | null; version: string | null } | null = null;
  // Whether those pages hold what the variant hides, faded (#153).
  let ghosted = false;
  // The words the last spelling check found, and the layout it was of.
  let spelled: { token: number; places: Place[] } | null = null;
  // A build as a panel or the editor names it, its parts left out filled in.
  const build = (b: Partial<Build>) => ({ target: b.target ?? "pdf", variant: b.variant ?? null, version: b.version ?? null });
  return Object.assign(Object.create(null) as object, {
    info: () => core.info(),
    addFile: (name: string, bytes: Uint8Array, taken: string[]) => core.addFile(name, bytes, taken),
    filePaths: () => core.filePaths(),
    // The navigator's Files tab (#1568).
    newFile: (path: string, text: string) => core.newFile(path, text),
    renameFile: (from: string, to: string) => core.renameFile(from, to),
    deleteFile: (path: string) => core.deleteFile(path),
    // Project settings (#160).
    settings: () => core.settings(),
    editSettings: (change: unknown) => core.editSettings(change),
    changes: (since: number, epoch: number) => core.changes(window, since, epoch),
    save: (path: string) => core.save(path),
    composing: (open: boolean) => core.setComposing(window, open === true),
    // @folio/editor's core.
    open: (path: string) => core.openBuffer(path),
    transact: (path: string, label: string, ops: unknown[], group: number | null) =>
      core.transact(window, path, label, correction(core, path, ops), group, typing),
    undo: (path: string) => core.undo(window, path),
    redo: (path: string) => core.redo(window, path),
    // The graphic editor (#156): a drawing read as parts, and its drags.
    graphic: (b: Build, path: string, at: number) => {
      // An addon before 0.2.16 reads no drawing: a double click on the pages
      // finds none; one before 0.2.29 none on a version's pages, which it
      // would read on the variant's.
      const project = core.panels;
      const { target, variant, version } = build(b);
      if (version !== null && !apiAtLeast(core.info().api, "0.2.29")) return null;
      return project.graphic ? project.graphic(target, variant, path, at, version) : null;
    },
    graphicLabel: (b: Build, path: string, at: number, part: number, x: number, y: number) => {
      const project = core.panels;
      if (!project.graphicLabel) throw new Error("this addon cannot edit drawings: it needs folio-node 0.2.16 or later");
      const { target, variant, version } = build(b);
      return project.graphicLabel(target, variant, path, at, part, x, y, version);
    },
    graphicEdit: (path: string, label: string, op: unknown, group: number | null) =>
      core.graphicEdit(window, path, label, op, group),
    // The maths editor (#155).
    mathFormula: (path: string, at: number) => core.mathFormula(path, at),
    mathText: (path: string) => core.bufferText(path),
    mathEdit: (path: string, label: string, op: unknown, group: number | null) =>
      core.mathEdit(window, path, label, op, group),
    // An addon before 0.2.26 says nothing of a formula: its caret is still said.
    formulaSpeech: (b: Build, path: string, at: number) => {
      const { target, variant, version } = build(b);
      return core.panels.formulaSpeech?.(target, variant, version, path, at) ?? null;
    },
    layout: (b: Build & { ghosts?: boolean }) => {
      const built = build(b);
      // Pages with what the variant hides faded in (#153) type through
      // the full path: the fast path lays out the variant's own pages.
      const ghosts = b.ghosts === true;
      pages = core.pages(built, ghosts);
      ghosted = ghosts;
      laidAt = core.sourcesRevision;
      laidOut = built;
      // The fast path goes on from these pages.
      typing = ghosts ? null : core.settleTyping(built, typing);
      // Without a font key, pages answer only for themselves.
      const key = pages.fonts ?? `#${token + 1}`;
      fonts.set(++token, key);
      if (fonts.size > 1024) fonts.delete(fonts.keys().next().value!);
      byFonts.delete(key);
      byFonts.set(key, pages);
      if (byFonts.size > 4) byFonts.delete(byFonts.keys().next().value!);
      const lists = pages.lists.map((l) => new Uint8Array(l));
      // The window asks for the caret maps of the pages it shows (`carets`).
      if (pages.caretPages) return { lists, token };
      const caret = typeof pages.caret === "string" ? JSON.parse(pages.caret) as unknown : pages.caret;
      return { lists, caret, token };
    },
    carets: (request: object, of?: number) => {
      if (!pages?.caretPages || (of !== undefined && of !== token)) return null;
      return JSON.parse(pages.caretPages(request)) as unknown;
    },
    glyphs: (font: number, size: number, glyphs: string[], of?: number) => {
      if (of === undefined) return pages?.glyphs(font, size, glyphs) ?? null;
      // Fonts no longer kept: the viewer asks again later.
      const kept = byFonts.get(fonts.get(of) ?? "\0");
      if (!kept) throw new Error("the pages of that layout are no longer kept: ask again");
      return kept.glyphs(font, size, glyphs);
    },
    typedCaret: () => core.typedCaret(typing),
    canShowHidden: () => core.canShowHidden,
    // Block handles (#150) over the pages the window laid out last; a drop
    // on pages of an older revision of the sources is refused by the addon.
    blockAt: (page: number, x: number, y: number) => pages?.blockAt?.(page, x, y) ?? null,
    handles: (page: number, request: { block: number | null; dragged: number | null }) => {
      if (!pages?.overlay) throw new Error("the addon draws no handles");
      // The addon takes a field left out, not null, for none.
      return new Uint8Array(pages.overlay(page, { block: request.block ?? undefined, dragged: request.dragged ?? undefined }));
    },
    dropBlock: (dragged: { source: bigint; instance: bigint }, target: { source: bigint; instance: bigint }) => {
      const shown = pages;
      const project = core.panels;
      if (!shown?.elementOf || !project.dropBlock) return null;
      const block = shown.elementOf(`${dragged.source}:${dragged.instance}`);
      const index = shown.elementOf(`${target.source}:${target.instance}`);
      return block === null || index === null ? null : project.dropBlock(shown, block, index);
    },
    // The navigator's outline (#1568) of the pages the window laid out
    // last, named by their layout's token; null where the addon has none,
    // the pages show what the variant hides, or the sources have changed
    // since (the next layout reads it again).
    outline: () => {
      const shown = pages;
      const project = core.panels;
      if (!shown || ghosted || !project.outline || laidAt !== core.sourcesRevision) return null;
      return { token, entries: project.outline(shown) };
    },
    // An outline entry dragged onto another: a drop as the page's handles make it.
    outlineDrop: (of: number, dragged: number, target: number) => {
      const shown = pages;
      const project = core.panels;
      if (of !== token || !shown || !project.dropBlock) return null;
      return project.dropBlock(shown, dragged, target);
    },
    // Floats (#150): their placements and widths, as style changes.
    floatTargets: (page: number, ref: { source: bigint; instance: bigint }) => {
      const shown = pages;
      if (!shown?.floatTargets || !shown.elementOf) return [];
      const index = shown.elementOf(`${ref.source}:${ref.instance}`);
      return index === null ? [] : shown.floatTargets(page, index);
    },
    formatFloat: (ref: { source: bigint; instance: bigint }, set: [string, string | null][]) => {
      const shown = pages;
      const index = shown?.elementOf?.(`${ref.source}:${ref.instance}`) ?? null;
      if (!shown || index === null || !core.panels.formatFloat) throw new Error("the float is not on the pages laid out last");
      return core.panels.formatFloat(shown, index, set);
    },
    resizeObject: (ref: { source: bigint; instance: bigint }, page: number, width: number) => {
      const shown = pages;
      const index = shown?.elementOf?.(`${ref.source}:${ref.instance}`) ?? null;
      if (!shown || index === null || !core.panels.resizeObject) throw new Error("the float is not on the pages laid out last");
      return core.panels.resizeObject(shown, index, page, width);
    },
    // Inputs and live regions chosen on the page for the step editor.
    selectableAt: (page: number, x: number, y: number, anywhere: boolean) => {
      const shown = pages;
      if (!shown || !core.panels.selectableAt) return null;
      return core.panels.selectableAt(shown, page, x, y, anywhere);
    },
    // Margin notes (#150): added by a click in the margin column, moved by
    // a drag to the body line they are anchored after.
    marginColumn: (page: number) => pages?.marginColumn?.(page) ?? null,
    marginNotes: () => pages?.marginNotes?.() ?? [],
    noteAnchor: (page: number, x: number, y: number, ref?: { source: bigint; instance: bigint }) => {
      const shown = pages;
      if (!shown || !core.panels.noteAnchor) return null;
      const index = ref ? shown.elementOf?.(`${ref.source}:${ref.instance}`) ?? null : undefined;
      if (index === null) return null;
      return core.panels.noteAnchor(shown, page, x, y, index);
    },
    addNote: (page: number, x: number, y: number, kind: string) => {
      const shown = pages;
      if (!shown || !core.panels.addNote) return null;
      return core.panels.addNote(shown, page, x, y, kind);
    },
    moveNote: (ref: { source: bigint; instance: bigint }, page: number, x: number, y: number) => {
      const shown = pages;
      const index = shown?.elementOf?.(`${ref.source}:${ref.instance}`) ?? null;
      if (!shown || index === null || !core.panels.moveNote) return null;
      return core.panels.moveNote(shown, index, page, x, y);
    },
    // Table columns (#150): a grid's column edges on the page, and the
    // `column-tracks` a drag of one writes, as a style change.
    tableColumns: (page: number, x: number, y: number) => {
      const shown = pages;
      const found = shown && core.panels.tableColumns ? core.panels.tableColumns(shown, page, x, y) : null;
      if (!found) return null;
      const [source, instance] = found.span.split(":");
      return { grid: { source: BigInt(source!), instance: BigInt(instance!) }, x: found.x, y: found.y,
        width: found.width, height: found.height, edges: found.edges };
    },
    resizeColumn: (ref: { source: bigint; instance: bigint }, page: number, edge: number, x: number) => {
      const shown = pages;
      const index = shown?.elementOf?.(`${ref.source}:${ref.instance}`) ?? null;
      if (!shown || index === null || !core.panels.resizeColumn) throw new Error("the table is not on the pages laid out last");
      return core.panels.resizeColumn(shown, index, page, edge, x);
    },
    // Spell checking (#148): the misspelled words of the build the window
    // laid out last, with each page's squiggles over those pages, while
    // the sources are as they were laid out (a save changes none); null
    // otherwise, or with an addon before API 0.2.9.
    spelling: async () => {
      const project = core.panels;
      const fresh = () => pages !== null && laidOut !== null && laidAt === core.sourcesRevision;
      if (!fresh() || !pages!.overlay || !project.spelling) return null;
      const asked = token;
      const { target, variant, version } = laidOut!;
      // Off the core's thread where the addon can, so that a keystroke
      // meanwhile is answered at once; an edit cancels it.
      // Any change of the project cancels the job, a save or a buffer
      // opened too: while the pages are still the sources', it is asked
      // again, and at last checked here.
      let misspellings: Misspelling[] | null = null;
      for (let attempt = 0; misspellings === null; attempt++) {
        try {
          misspellings = project.spellingAsync && attempt < 3
            ? await project.spellingAsync(target, variant, version)
            : project.spelling(target, variant, version);
        } catch (e) {
          if (!fresh() || token !== asked) return null;
          if (!project.spellingAsync || attempt >= 3) throw e;
        }
      }
      if (!fresh() || token !== asked) return null;
      spelled = { token: asked, places: misspellings.map(({ path, start, end }) => ({ path, start, end })) };
      return { token: asked, misspellings };
    },
    // The squiggles over one page of the layout `of` names, for the words
    // `spelling` found in it: a page a call, so that a keystroke waits for
    // one page's at most. Null once that layout is no longer the last.
    squiggles: (of: number, page: number) => {
      if (!pages?.overlay || !spelled || spelled.token !== of || token !== of || laidAt !== core.sourcesRevision
        || page < 0 || page >= pages.lists.length) {
        return null;
      }
      return new Uint8Array(pages.overlay(page, { misspellings: spelled.places }));
    },
    suggest: (lang: string, word: string) => core.panels.suggest?.(lang, word) ?? [],
    // @folio/panels' core.
    builds: () => core.panels.builds(),
    complete: (path: string, byte: number) => core.panels.complete(path, byte),
    hover: (path: string, byte: number) => core.panels.hover(path, byte),
    inspect: (b: Build, path: string, byte: number, end?: number) =>
      core.panels.inspect(build(b).target, build(b).variant, path, byte, end ?? null),
    styles: (b: Build, path: string, byte: number, end?: number) =>
      core.panels.styles(build(b).target, build(b).variant, path, byte, end ?? null),
    insertable: () => core.panels.insertable(),
    // An addon before API 0.2.12 has no forms or menu: the panels fall
    // back to a form of the fields' types and to `insertable`.
    inspectorForm: (b: Build, path: string, byte: number, end?: number, lang?: string) => {
      const project = core.panels;
      if (!project.inspectorForm) return null;
      return project.inspectorForm(build(b).target, build(b).variant, path, byte, end ?? null, lang ?? null);
    },
    insertMenu: (lang?: string) => core.panels.insertMenu?.(lang ?? null) ?? [],
    // What the project's components add to the window (#1563): none from
    // an addon before API 0.2.47.
    contributions: (b: Build, lang?: string) =>
      core.panels.contributions?.(build(b).target, build(b).variant, build(b).version, lang ?? null) ?? null,
    // The source pane (#157): an addon before API 0.2.14 finds no
    // definitions, renames nothing and finds no source on the pages.
    definition: (path: string, byte: number) => core.panels.definition?.(path, byte) ?? [],
    // The labels a reference can name (#160).
    labels: (b: Build) => {
      const project = core.panels;
      if (!project.labels) throw new Error("this addon lists no labels: it needs folio-node 0.2.33 or later");
      const { target, variant } = build(b);
      return project.labels(target, variant);
    },
    rename: (path: string, byte: number, to: string) => {
      const project = core.panels;
      if (!project.rename) throw new Error("this addon cannot rename labels: it needs folio-node 0.2.14 or later");
      return project.rename(path, byte, to);
    },
    // A point of the pages the window laid out last, with what the variant
    // hides where they hold it (#153).
    sourceAt: (b: Build, page: number, x: number, y: number) => {
      const { target, variant, version } = build(b);
      const project = core.panels;
      if (ghosted) return project.ghostSourceAt?.(target, variant, version, page, x, y) ?? null;
      return project.sourceAt?.(target, variant, version, page, x, y) ?? null;
    },
    // The accessible mirror of the page a window shows (#158).
    pageMirror: (b: Build, page: number) => {
      const { target, variant, version } = build(b);
      return core.panels.pageMirror?.(target, variant, version, page) ?? null;
    },
    // Comments (#173): the comments in a source and the edits that change
    // them, which the window applies through its session.
    comments: (path: string) => {
      const project = core.panels;
      if (!project.comments) throw new Error("this addon reads no comments: it needs folio-node 0.2.23 or later");
      return project.comments(path);
    },
    commentEdits: (path: string, change: unknown) => {
      const project = core.panels;
      if (!project.commentEdits) throw new Error("this addon reads no comments: it needs folio-node 0.2.23 or later");
      return project.commentEdits(path, change);
    },
    // Definitions (#160): the project's top-level `#let` constants and
    // functions, and the changes that edit them, which the window makes
    // through its session.
    definitions: (variant: string | null, version: string | null) => {
      const project = core.panels;
      if (!project.definitions) throw new Error("this addon lists no definitions: it needs folio-node 0.2.34 or later");
      return project.definitions(variant, version);
    },
    definitionEdit: (change: unknown) => {
      const project = core.panels;
      if (!project.definitionEdit) throw new Error("this addon lists no definitions: it needs folio-node 0.2.34 or later");
      return project.definitionEdit(change);
    },
    // Where the pages of the layout `of` names show each comment of a
    // source, read while the sources are as they were laid out, so that
    // the comments' bytes are the pages'; null once that layout is not the
    // last, or with an addon before API 0.2.23.
    commentAreas: (of: number, path: string): ShownComment[] | null => {
      const shown = pages;
      const project = core.panels;
      if (!shown?.find || !project.comments || token !== of || laidAt !== core.sourcesRevision) return null;
      const comments = project.comments(path) as { start: number; end: number; resolved: boolean }[];
      return comments.map(({ start, end, resolved }) => ({ start, end, resolved, areas: shown.find!(path, start, end) }));
    },
    // Where the pages of the layout `of` names show bytes `start`..`end` of
    // a source: the object the floating toolbar stands beside (#1569); null
    // once that layout is not the last.
    sourceAreas: (of: number, path: string, start: number, end: number): CommentArea[] | null => {
      const shown = pages;
      if (!shown?.find || token !== of || laidAt !== core.sourcesRevision) return null;
      return shown.find(path, start, end);
    },
    // The first page of the pages laid out last that shows bytes of a
    // source, where a summary row of a component leads (#1563); null where
    // none does, or with an addon before API 0.2.23.
    pageOf: (path: string, start: number, end: number): number | null => {
      // Only pages laid out from the sources as they are: bytes of an
      // earlier revision would name other places.
      if (laidAt !== core.sourcesRevision) return null;
      const areas = pages?.find?.(path, start, end) ?? [];
      return areas.length === 0 ? null : Math.min(...areas.map((a) => a.page));
    },
    // Export (#158): the builds written where the manifest puts them.
    exportBuilds: (builds: Build[] | null) => core.exportBuilds(builds),
    // The export dialog's list (#1571).
    exportPlan: () => core.exportPlan(),
    // The target views (#153): what a variant's Word document holds.
    docxOutline: (variant: string | null, version: string | null) => {
      const project = core.panels;
      if (!project.docxOutline) throw new Error("this addon has no DOCX outline: it needs folio-node 0.2.15 or later");
      return project.docxOutline(variant, version);
    },
    check: (b: Build) => {
      const { target, variant, version } = build(b);
      return JSON.parse(core.panels.check(target, variant, version).diagnostics) as unknown;
    },
    deckManifest: (b: Build) => core.panels.deckManifest(build(b).target, build(b).variant),
    // @folio/panels' style and master editors (#152): the changes they
    // answer, which the window makes through its session.
    stylesheets: () => styling(core).stylesheets!(),
    styleRules: (path: string) => styling(core).styleRules!(path),
    setDeclaration: (rule: unknown, property: string, value: string | null) =>
      styling(core).setDeclaration!(rule, property, value),
    elementStyle: (b: Build, path: string, byte: number, end?: number) =>
      styling(core).elementStyle!(build(b).target, build(b).variant, path, byte, end ?? null),
    formatElement: (b: Build, path: string, byte: number, end: number | undefined, property: string,
      value: string | null) =>
      styling(core).formatElement!(build(b).target, build(b).variant, path, byte, end ?? null, property, value),
    promote: (path: string, byte: number, to: unknown) => styling(core).promote!(path, byte, to),
    masters: () => styling(core).masters!(),
    setMasterProperty: (sheet: string | null, target: unknown, property: string, value: string | null) =>
      styling(core).setMasterProperty!(sheet, target, property, value),
    // @folio/panels' step editor (#154): the changes it answers, which the
    // window makes through its session, as the style editor's.
    deckSteps: (b: Build) => stepping(core).deckSteps!(build(b).target, build(b).variant),
    moveStep: (b: Build, path: string, byte: number, end: number | undefined, to: number) =>
      stepping(core).moveStep!(build(b).target, build(b).variant, path, byte, end ?? null, to),
    setSteps: (b: Build, path: string, byte: number, end: number | undefined, steps: string) =>
      stepping(core).setSteps!(build(b).target, build(b).variant, path, byte, end ?? null, steps),
    liveSamples: (b: Build, path: string, byte: number, end?: number) =>
      stepping(core).liveSamples!(build(b).target, build(b).variant, path, byte, end ?? null),
    setSamples: (b: Build, path: string, byte: number, end: number | undefined, samples: unknown) =>
      stepping(core).setSamples!(build(b).target, build(b).variant, path, byte, end ?? null, samples),
  });
}

/** The project, where its addon edits steps (API 0.2.17); else why not. */
function stepping(core: StudioCore): AddonProject {
  const project = core.panels;
  const calls = ["deckSteps", "moveStep", "setSteps", "liveSamples", "setSamples"] as const;
  if (calls.some((call) => typeof project[call] !== "function")) {
    throw new Error("this addon does not edit steps: it needs folio-node 0.2.17 or later");
  }
  return project;
}

/** The project, where its addon edits styles (API 0.2.11); else why not. */
function styling(core: StudioCore): AddonProject {
  const project = core.panels;
  const calls = ["stylesheets", "styleRules", "setDeclaration", "elementStyle", "formatElement", "promote",
    "masters", "setMasterProperty"] as const;
  if (calls.some((call) => typeof project[call] !== "function")) {
    throw new Error("this addon does not edit styles: it needs folio-node 0.2.11 or later");
  }
  return project;
}

/**
 * A spelling correction, as a window's session sends it through its queue
 * of calls: one operation `{ op: "correctSpelling", misspelling,
 * suggestion }`, expanded here into the operations that make it
 * (`Project.correction`), checked against the source as it stands, whatever
 * other windows did since, and made in the same step. Other operations as
 * they are.
 */
function correction(core: StudioCore, path: string, ops: unknown[]): unknown[] {
  const [op] = ops;
  const asked = op as { op?: string; misspelling?: Misspelling; suggestion?: unknown } | undefined;
  if (ops.length !== 1 || asked?.op !== "correctSpelling") return ops;
  const { misspelling, suggestion } = asked;
  if (!misspelling || typeof suggestion !== "string" || misspelling.path !== path) {
    throw new Error("a spelling correction names a misspelling of the file it edits and a suggestion");
  }
  const project = core.panels;
  if (!project.correction) throw new Error("this addon does not correct spelling");
  return project.correction(misspelling, suggestion);
}

/** The text edit an operation makes, where the typing fast path may read it. */
function typedEdit(op: unknown): { start: number; end: number; text: string } | null {
  const o = op as { op?: string; at?: number; range?: { start: number; end: number }; text?: string };
  if (typeof o.text !== "string") return null;
  if (o.op === "insertText" && typeof o.at === "number") return { start: o.at, end: o.at, text: o.text };
  if ((o.op === "editSource" || o.op === "replaceText" || o.op === "replaceSelection") && o.range) return { start: o.range.start, end: o.range.end, text: o.text };
  return null;
}

function equal(a: Uint8Array, b: Uint8Array): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
  return true;
}

/**
 * A path in the project as a person typed it (#1568), checked: relative,
 * with `/` between folders, no empty or hidden part (`.`, `..`, `.git`:
 * the project leaves hidden files out), no characters a
 * file system refuses, and not one of `taken` (case-folded, since macOS
 * and Windows fold case; a folder ends in `/`), nor in a folder that is
 * one of its files.
 */
export function projectFilePath(path: string, taken: Set<string>): string {
  const trimmed = path.trim().normalize("NFC");
  const parts = trimmed.split("/");
  if (trimmed === "" || trimmed.startsWith("/") || /[\\:*?"<>|\u0000-\u001f]/u.test(trimmed)
    || parts.some((p) => p === "" || p.startsWith(".") || p !== p.trim() || p.endsWith("."))) {
    throw new Error(`"${path}" is not a path in the project: folders and a name, separated by /`);
  }
  const folded = trimmed.toLowerCase();
  if (taken.has(folded) || taken.has(`${folded}/`)) throw new Error(`${trimmed} is taken`);
  for (let at = folded.indexOf("/"); at > 0; at = folded.indexOf("/", at + 1)) {
    if (taken.has(folded.slice(0, at))) throw new Error(`${trimmed.slice(0, at)} is a file, not a folder`);
  }
  return trimmed;
}

/**
 * Where a file brought into a project goes (#160): `assets/` and its name,
 * letters, digits, `.`, `_` and `-` kept and the rest `-`, its extension
 * in lower case, numbered (`photo-2.png`) where `taken` has the path.
 */
export function assetPath(name: string, taken: Set<string>): string {
  const base = name.split(/[\\/]/u).pop() ?? "";
  const dot = base.lastIndexOf(".");
  const ext = dot > 0 ? base.slice(dot + 1).toLowerCase().replace(/[^a-z0-9]/gu, "") : "";
  let stem = (dot > 0 ? base.slice(0, dot) : base).normalize("NFC")
    .replace(/[^\p{L}\p{N}._-]+/gu, "-").replace(/^[-.]+|-+$/gu, "");
  if (stem === "") stem = "file";
  const named = (n: number) => `assets/${stem}${n > 1 ? `-${n}` : ""}${ext ? `.${ext}` : ""}`;
  // Case-folded, since macOS and Windows file systems fold case.
  const folded = new Set([...taken].map((t) => t.toLowerCase()));
  let n = 1;
  while (folded.has(named(n).toLowerCase())) n += 1;
  return named(n);
}
