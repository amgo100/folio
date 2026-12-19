// The core process's state (SPEC §12.4, #140): one project opened through
// folio-node from the files the main process read, an editor of its
// buffers, and the pages of each variant a renderer shows. Nothing here
// touches the disk or Electron, so the tests drive it with a stand-in
// addon.

import { createHash } from "node:crypto";

import type {
  CoreMessage, DocumentInfo, EditEvent, PageInfo, PageList, ProjectFile, ProjectInfo,
} from "../shared/messages.js";

/** A store of the project's files, as folio-node's `Project.open` reads one. */
export interface Store {
  paths(): string[];
  read(path: string): Uint8Array | null;
  write(path: string, bytes: Uint8Array): void;
  remove(path: string): boolean;
}

/** What Studio calls of folio-node's `Pages`: a build's pages laid out for editing. */
export interface AddonPages {
  readonly revision: number;
  /** Each page's display list with its span map, in the wire format. */
  readonly lists: Uint8Array[];
  /** Each page's `[width, height]` in points. */
  readonly sizes: number[][];
  glyphs(font: number, size: number, glyphs: string[]): Uint8Array | null;
  font(id: number): { data: Uint8Array; index: number } | null;
  figure(hash: string): string | null;
}

/** What Studio calls of folio-node's `Project`. */
export interface AddonProject {
  readonly compilerVersion: string;
  builds(): { variant: string | null; version: string | null; target: string }[];
  pages(target: string, variant: string | null, version: string | null): AddonPages;
  check(target: string, variant: string | null, version: string | null): { hasErrors: boolean; diagnostics: string };
}

/** A variant's pages at a revision of the project, as the core keeps them. */
interface Kept {
  revision: number;
  /** The pages, or null where the build fails before layout. */
  pages: AddonPages | null;
  info: PageInfo[];
  hasErrors: boolean;
  diagnostics: string;
  elapsed: number;
  /** A fingerprint of the fonts its glyphs' font ids name. */
  fonts: string;
}

/** How many revisions of a variant's pages are kept for windows still drawing them. */
const KEPT = 4;

/** What Studio calls of folio-node's `Editor`. */
export interface AddonEditor {
  open(project: AddonProject, path: string): unknown;
  text(path: string): string;
  transact(project: AddonProject, path: string, label: string, ops: unknown[], group?: number | null): EditEvent;
  undo(project: AddonProject, path: string): EditEvent;
  redo(project: AddonProject, path: string): EditEvent;
  save(project: AddonProject, store: Store, path: string): unknown;
  storeChanged(project: AddonProject, store: Store, changed: string[]): unknown;
}

/** What Studio needs of folio-node. */
export interface Addon {
  version(): { api: string; compiler: string };
  Project: { open(store: Store): AddonProject };
  Editor: new () => AddonEditor;
}

/**
 * The project's files in memory, as the main process read them. A write
 * (a save) is kept here and sent to the main process, which writes it to
 * the folder; when the watcher reports it back, the editor finds the same
 * bytes and knows it for its own write (SPEC §12.4).
 */
export class FileStore implements Store {
  readonly files = new Map<string, Uint8Array>();

  constructor(private readonly send: (message: CoreMessage) => void) {}

  paths(): string[] { return [...this.files.keys()]; }
  read(path: string): Uint8Array | null { return this.files.get(path) ?? null; }
  write(path: string, bytes: Uint8Array): void {
    const copy = new Uint8Array(bytes);
    this.files.set(path, copy);
    this.send({ type: "write", path, bytes: new Uint8Array(copy) });
  }
  remove(path: string): boolean {
    const had = this.files.delete(path);
    if (had) this.send({ type: "remove", path });
    return had;
  }
}

/** The core process's project, editor and documents. */
export class StudioCore {
  private project: AddonProject | null = null;
  private editor: AddonEditor | null = null;
  private name = "";
  private openError: string | null = null;
  private revision = 0;
  private readonly store: FileStore;
  // The last document of each variant, at the revision it was made.
  private documents = new Map<string, Kept[]>();
  private waiters: { since: number; resolve: (revision: number) => void }[] = [];

  constructor(private readonly addon: Addon, send: (message: CoreMessage) => void,
    private readonly now: () => number = () => performance.now()) {
    this.store = new FileStore(send);
  }

  /** Opens a project from its files; the error, or null. */
  open(name: string, files: ProjectFile[]): string | null {
    this.store.files.clear();
    for (const file of files) this.store.files.set(file.path, file.bytes);
    this.name = name;
    this.documents.clear();
    try {
      this.project = this.addon.Project.open(this.store);
      this.editor = new this.addon.Editor();
      this.openError = null;
    } catch (e) {
      this.project = null;
      this.editor = null;
      this.openError = e instanceof Error ? e.message : String(e);
    }
    this.changedNow();
    return this.openError;
  }

  /** Takes in files that changed on disk (SPEC §12.4's saving rules). */
  changed(files: { path: string; bytes: Uint8Array | null }[]): void {
    const changed: string[] = [];
    for (const { path, bytes } of files) {
      const before = this.store.files.get(path);
      if (bytes === null) {
        // A path that is gone may have been a directory: its files go too.
        const gone = [...this.store.files.keys()].filter((p) => p === path || p.startsWith(`${path}/`));
        for (const p of gone) this.store.files.delete(p);
        changed.push(...gone);
        continue;
      }
      if (before && equal(before, bytes)) continue;
      this.store.files.set(path, bytes);
      changed.push(path);
    }
    if (changed.length === 0 || !this.project || !this.editor) return;
    this.editor.storeChanged(this.project, this.store, changed);
    this.changedNow();
  }

  // ---- What a renderer calls (`rendererApi`) ----

  info(): ProjectInfo {
    const { api, compiler } = this.addon.version();
    return {
      name: this.name, error: this.openError, variants: this.variants(), compiler, api, revision: this.revision,
    };
  }

  /** A variant's pages at the project as it stands, with its diagnostics. */
  document(variant: string | null): DocumentInfo {
    const kept = this.documentOf(variant, this.need());
    return {
      revision: this.revision,
      variant,
      pages: kept.info,
      hasErrors: kept.hasErrors,
      diagnostics: kept.diagnostics,
      elapsed: kept.elapsed,
      fonts: kept.fonts,
    };
  }

  /** A page's display list, of the document `document` gave at `revision`. */
  page(revision: number, variant: string | null, index: number): PageList {
    const kept = this.kept(revision, variant);
    const list = kept.pages?.lists[index];
    const size = kept.info[index];
    if (!list || !size) throw new Error(`the document has ${kept.info.length} pages, not a page ${index}`);
    return { width: size.width, height: size.height, list };
  }

  // Glyphs, fonts and figures come from the document a window draws, at
  // its revision: its font ids name its fonts, and its pages hold its
  // figures. Where that document is gone, the call fails, and the window's
  // caches ask again with the document it draws next.

  glyphs(revision: number, variant: string | null, font: number, size: number, glyphs: string[]): Uint8Array | null {
    return this.kept(revision, variant).pages?.glyphs(font, size, glyphs) ?? null;
  }

  font(revision: number, variant: string | null, id: number): { data: Uint8Array; index: number } | null {
    return this.kept(revision, variant).pages?.font(id) ?? null;
  }

  figure(revision: number, variant: string | null, hash: string): string | null {
    return this.kept(revision, variant).pages?.figure(hash) ?? null;
  }

  private kept(revision: number, variant: string | null): Kept {
    const kept = this.documents.get(variant ?? "")?.find((k) => k.revision === revision);
    if (!kept) throw new Error(`the pages of revision ${revision} are gone: ask for the document again`);
    return kept;
  }

  /** Resolves with the project's revision once it is past `since`. */
  changes(since: number): Promise<number> {
    if (this.revision > since) return Promise.resolve(this.revision);
    return new Promise((resolve) => this.waiters.push({ since, resolve }));
  }

  /** The text of a source's buffer, opening it. */
  text(path: string): string {
    return this.buffer(path).text(path);
  }

  /** Runs editing operations as one transaction on a source's buffer. */
  transact(path: string, label: string, ops: unknown[], group: number | null = null): EditEvent {
    const editor = this.buffer(path);
    const event = editor.transact(this.need(), path, label, ops, group);
    this.changedNow();
    return event;
  }

  undo(path: string): EditEvent {
    const event = this.buffer(path).undo(this.need(), path);
    this.changedNow();
    return event;
  }

  redo(path: string): EditEvent {
    const event = this.buffer(path).redo(this.need(), path);
    this.changedNow();
    return event;
  }

  /** Saves a buffer: the main process writes the file. */
  save(path: string): unknown {
    const state = this.buffer(path).save(this.need(), this.store, path);
    this.changedNow();
    return state;
  }

  private need(): AddonProject {
    if (!this.project) throw new Error("no project is open");
    return this.project;
  }

  private buffer(path: string): AddonEditor {
    const project = this.need();
    const editor = this.editor!;
    try {
      editor.text(path);
    } catch {
      editor.open(project, path);
    }
    return editor;
  }

  /**
   * A variant's PDF pages and diagnostics at this revision, made once, with
   * how long they took in ms. A build that fails before layout has no
   * pages, and keeps its diagnostics.
   */
  private documentOf(variant: string | null, project: AddonProject): Kept {
    const key = variant ?? "";
    const list = this.documents.get(key) ?? [];
    const kept = list.find((k) => k.revision === this.revision);
    if (kept) return kept;
    const started = this.now();
    let pages: AddonPages | null = null;
    try {
      pages = project.pages("pdf", variant, null);
    } catch {
      // Its diagnostics say why.
    }
    const { hasErrors, diagnostics } = project.check("pdf", variant, null);
    const info = (pages?.lists ?? []).map((list, i) => ({
      width: pages!.sizes[i]?.[0] ?? 0,
      height: pages!.sizes[i]?.[1] ?? 0,
      hash: createHash("sha256").update(list).digest("hex").slice(0, 16),
    }));
    const made: Kept = {
      revision: this.revision, pages, info, hasErrors, diagnostics, elapsed: this.now() - started, fonts: fonts(pages),
    };
    this.documents.set(key, [made, ...list].slice(0, KEPT));
    return made;
  }

  private variants(): (string | null)[] {
    if (!this.project) return [];
    const builds = this.project.builds();
    const of = (target?: string) => [...new Set(builds
      .filter((b) => target === undefined || b.target === target)
      .map((b) => b.variant))];
    const pdf = of("pdf");
    return pdf.length > 0 ? pdf : of();
  }

  private changedNow(): void {
    this.revision += 1;
    // Documents of earlier revisions are kept until a renderer asks again,
    // so that pages it asks for meanwhile fail plainly.
    const waiters = this.waiters;
    this.waiters = [];
    for (const waiter of waiters) waiter.resolve(this.revision);
  }
}

/**
 * A fingerprint of the fonts pages name by id: each face's index, length
 * and the hash of its first 64 KB, where its tables' directory and names
 * are. A window drops its glyphs and figures when it changes.
 */
function fonts(pages: AddonPages | null): string {
  const hash = createHash("sha256");
  for (let id = 0; pages; id++) {
    const font = pages.font(id);
    if (!font) break;
    hash.update(`${id}:${font.index}:${font.data.length}:`).update(font.data.subarray(0, 65536));
  }
  return hash.digest("hex").slice(0, 16);
}

/**
 * The calls a renderer may make, as an object for @folio/client's `serve`:
 * methods only, so that nothing else of the core is reachable over the port.
 */
export function rendererApi(core: StudioCore): object {
  // Without a prototype, so that only these names are methods.
  return Object.assign(Object.create(null) as object, {
    info: () => core.info(),
    document: (variant: string | null) => core.document(variant),
    page: (revision: number, variant: string | null, index: number) => core.page(revision, variant, index),
    glyphs: (revision: number, variant: string | null, font: number, size: number, glyphs: string[]) =>
      core.glyphs(revision, variant, font, size, glyphs),
    font: (revision: number, variant: string | null, id: number) => core.font(revision, variant, id),
    figure: (revision: number, variant: string | null, hash: string) => core.figure(revision, variant, hash),
    changes: (since: number) => core.changes(since),
    text: (path: string) => core.text(path),
    transact: (path: string, label: string, ops: unknown[], group: number | null) =>
      core.transact(path, label, ops, group),
    undo: (path: string) => core.undo(path),
    redo: (path: string) => core.redo(path),
    save: (path: string) => core.save(path),
  });
}

function equal(a: Uint8Array, b: Uint8Array): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
  return true;
}
