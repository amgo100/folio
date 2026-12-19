// Folio Studio's renderer (SPEC §12.4, #145): the project's pages drawn by
// @folio/viewer from display lists the core process sends over a
// MessagePort, with glyphs it rasterises, and the build's diagnostics. It
// runs sandboxed, without Node: the core is reached only through its port,
// and the main process through the few calls the preload script exposes.

import { Connection } from "@folio/client";
import { decode, type DisplayList, GlyphCache, ImageCache, type ImageSource, PageView, type Painted } from "@folio/viewer";

import type { DocumentInfo, EditEvent, PageList, ProjectInfo } from "../shared/messages.js";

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
    folioStudio?: Studio;
  }
}

/** CSS pixels per point at 100%. */
const PX_PER_PT = 96 / 72;
const ZOOMS = [0.25, 0.33, 0.5, 0.67, 0.75, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2, 2.5, 3, 4];

/** The core process, as a renderer calls it (`rendererApi` in `studio-core.ts`). */
export class CoreClient {
  private readonly connection: Connection;
  constructor(port: MessagePort) { this.connection = new Connection(port); }
  private call<T>(method: string, ...args: unknown[]): Promise<T> { return this.connection.call<T>(0, method, args); }
  info(): Promise<ProjectInfo> { return this.call("info"); }
  document(variant: string | null): Promise<DocumentInfo> { return this.call("document", variant); }
  page(revision: number, variant: string | null, index: number): Promise<PageList> {
    return this.call("page", revision, variant, index);
  }
  /** Glyph masks of a font the variant's lists name. */
  glyphs(doc: DocumentInfo, font: number, size: number, glyphs: string[]): Promise<Uint8Array | null> {
    return this.call("glyphs", doc.revision, doc.variant, font, size, glyphs);
  }
  /** A vector figure a document's pages show, as SVG. */
  figure(doc: DocumentInfo, hash: string): Promise<string | null> {
    return this.call("figure", doc.revision, doc.variant, hash);
  }
  /** Resolves with the project's revision once it is past `since`. */
  changes(since: number): Promise<number> { return this.call("changes", since); }
  text(path: string): Promise<string> { return this.call("text", path); }
  transact(path: string, label: string, ops: unknown[], group: number | null = null): Promise<EditEvent> {
    return this.call("transact", path, label, ops, group);
  }
  undo(path: string): Promise<EditEvent> { return this.call("undo", path); }
  redo(path: string): Promise<EditEvent> { return this.call("redo", path); }
  save(path: string): Promise<unknown> { return this.call("save", path); }
}

/** Waits for the port to the core process that the preload script passes on. */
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

/** One page of the document on the screen. */
class PageSlot {
  readonly element: HTMLDivElement;
  readonly view: PageView;
  hash = "";
  list: DisplayList | null = null;
  /** The hash of the list the view holds. */
  listHash = "";
  loading = false;
  /** The revision and hash whose list could not be had, not asked for again. */
  failed = "";
  visible = false;
  painted: Painted | null = null;
  /** The hash of the list the last paint showed. */
  paintedHash = "";

  constructor(readonly index: number, resources: { glyphs: GlyphCache; images: ImageCache }, redraw: () => void) {
    this.element = document.createElement("div");
    this.element.className = "page";
    this.element.dataset.page = String(index + 1);
    const canvas = document.createElement("canvas");
    const number = document.createElement("span");
    number.className = "number";
    number.textContent = String(index + 1);
    this.element.append(canvas, number);
    this.view = new PageView(canvas, resources, redraw);
  }
}

/** A diagnostic as `docs/diagnostics-json.md` writes it, as far as the panel reads it. */
interface Diagnostic {
  severity: string;
  message: string;
  location?: { path: string; start: { line: number; column: number } } | null;
}

/** The window's state and behaviour. */
export class Studio {
  info: ProjectInfo | null = null;
  variant: string | null = null;
  doc: DocumentInfo | null = null;
  zoom = 1;
  readonly slots: PageSlot[] = [];
  private readonly glyphs: GlyphCache;
  private readonly images: ImageCache;
  private frame = 0;
  private readonly observer: IntersectionObserver;
  private paintWaiters: (() => void)[] = [];
  private refreshing: Promise<void> | null = null;
  // The fonts of the last document shown, kept when the window is cleared,
  // so that the next document's glyphs are never drawn from other faces.
  private fonts: string | null = null;

  constructor(readonly core: CoreClient) {
    const redraw = () => this.schedule();
    this.glyphs = new GlyphCache({
      request: (font, size, glyphs) => this.doc
        ? core.glyphs(this.doc, font, size, glyphs)
        : Promise.reject(new Error("no document is shown")),
      onChange: redraw,
    });
    this.images = new ImageCache(redraw, (key) => this.figure(key));
    this.observer = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        const slot = this.slots[Number((entry.target as HTMLElement).dataset.page) - 1];
        if (slot) slot.visible = entry.isIntersecting;
      }
      this.schedule();
    }, { root: element("pages"), rootMargin: "50% 0px" });
  }

  /** Follows the project from now on: each change refreshes the pages. */
  async run(): Promise<void> {
    await this.refresh();
    for (;;) {
      await this.core.changes(this.info?.revision ?? 0);
      await this.refresh();
    }
  }

  /** Shows a variant's pages. */
  async showVariant(variant: string | null): Promise<void> {
    this.variant = variant;
    await this.refresh();
  }

  setZoom(zoom: number): void {
    this.zoom = Math.min(4, Math.max(0.25, zoom));
    element("zoom").textContent = `${Math.round(this.zoom * 100)}%`;
    this.layout();
  }

  stepZoom(direction: 1 | -1): void {
    const at = ZOOMS.findIndex((z) => z >= this.zoom - 1e-6);
    const next = direction > 0 ? ZOOMS.find((z) => z > this.zoom + 1e-6) : ZOOMS[Math.max(0, at - 1)];
    this.setZoom(next ?? this.zoom);
  }

  /** Resolves once a frame has been drawn after now. */
  painted(): Promise<void> {
    return new Promise((resolve) => {
      this.paintWaiters.push(resolve);
      this.schedule();
    });
  }

  /** What the window shows, for tests and the developer tools. */
  state(): {
    revision: number; variant: string | null; hasErrors: boolean; diagnostics: number;
    pages: { hash: string; shown: string; exact: boolean; holes: boolean }[];
  } {
    return {
      revision: this.doc?.revision ?? 0,
      variant: this.variant,
      hasErrors: this.doc?.hasErrors ?? false,
      diagnostics: this.diagnostics().length,
      pages: this.slots.map((s) => ({
        hash: s.hash, shown: s.paintedHash, exact: s.painted?.exact ?? false, holes: s.painted?.holes ?? true,
      })),
    };
  }

  private refresh(): Promise<void> {
    // One refresh at a time; a change during one is seen by the next.
    const run = async () => {
      if (this.refreshing) await this.refreshing.catch(() => {});
      this.refreshing = this.refreshNow();
      try { await this.refreshing; } finally { this.refreshing = null; }
    };
    return run();
  }

  private async refreshNow(): Promise<void> {
    const info = await this.core.info();
    this.info = info;
    document.body.classList.toggle("no-project", info.name === "");
    const select = element("variant") as HTMLSelectElement;
    if (!info.variants.includes(this.variant)) this.variant = info.variants[0] ?? null;
    select.replaceChildren(...info.variants.map((v) => new Option(v ?? "(none)", v ?? "", false, v === this.variant)));
    select.disabled = info.variants.length < 2;
    if (info.name === "" || info.error !== null) {
      this.clear();
      this.status(info.error === null ? "No project is open." : `${info.name} did not open: ${info.error}`);
      return;
    }
    let doc: DocumentInfo;
    try {
      doc = await this.core.document(this.variant);
    } catch (e) {
      this.clear();
      this.status(e instanceof Error ? e.message : String(e));
      return;
    }
    if (this.fonts !== null && this.fonts !== doc.fonts) {
      // Font ids may name other faces now, and figures' text other fonts.
      this.glyphs.drop();
      this.images.dropFigures();
    }
    this.doc = doc;
    this.fonts = doc.fonts;
    this.status(`${info.name}: ${doc.pages.length} pages · laid out in ${Math.round(doc.elapsed)} ms`);
    const pages = element("pages");
    while (this.slots.length > doc.pages.length) {
      const slot = this.slots.pop()!;
      this.observer.unobserve(slot.element);
      slot.element.remove();
    }
    for (let i = 0; i < doc.pages.length; i++) {
      let slot = this.slots[i];
      if (!slot) {
        slot = new PageSlot(i, { glyphs: this.glyphs, images: this.images }, () => this.schedule());
        this.slots.push(slot);
        pages.append(slot.element);
        this.observer.observe(slot.element);
      }
      slot.hash = doc.pages[i]!.hash;
    }
    this.images.retryFailed();
    this.showDiagnostics();
    this.layout();
  }

  /** Shows no pages and no diagnostics. */
  private clear(): void {
    this.doc = null;
    for (const slot of this.slots.splice(0)) {
      this.observer.unobserve(slot.element);
      slot.element.remove();
    }
    element("diagnostic-list").replaceChildren();
  }

  private layout(): void {
    const pages = this.doc?.pages ?? [];
    for (const slot of this.slots) {
      const page = pages[slot.index];
      if (!page) continue;
      slot.element.style.width = `${page.width * PX_PER_PT * this.zoom}px`;
      slot.element.style.height = `${page.height * PX_PER_PT * this.zoom}px`;
    }
    this.schedule();
  }

  private schedule(): void {
    if (this.frame) return;
    this.frame = requestAnimationFrame(() => {
      this.frame = 0;
      this.paint();
    });
  }

  private paint(): void {
    const scale = PX_PER_PT * this.zoom * (window.devicePixelRatio || 1);
    for (const slot of this.slots) {
      if (!slot.visible) continue;
      if (slot.listHash !== slot.hash) {
        void this.load(slot);
        // The frame shown stays until the new list is here.
        if (!slot.list) continue;
      }
      if (!slot.view.list) continue;
      slot.painted = slot.view.draw(scale);
      if (slot.painted.current) slot.paintedHash = slot.listHash;
    }
    const waiters = this.paintWaiters;
    this.paintWaiters = [];
    for (const resolve of waiters) resolve();
  }

  private async load(slot: PageSlot): Promise<void> {
    const doc = this.doc;
    if (slot.loading || !doc) return;
    const hash = slot.hash;
    const attempt = `${doc.revision}:${hash}`;
    if (slot.failed === attempt) return;
    slot.loading = true;
    try {
      const page = await this.core.page(doc.revision, doc.variant, slot.index);
      const message = decode(page.list);
      if (message.kind !== "list") throw new Error("not a display list");
      slot.list = message.list;
      slot.listHash = hash;
      slot.view.setList(message.list);
    } catch {
      // Not asked for again until the page or the revision changes: a
      // revision that went by meanwhile is followed by a refresh.
      slot.failed = attempt;
    } finally {
      slot.loading = false;
      this.schedule();
    }
  }

  private async figure(key: string): Promise<ImageSource | null> {
    if (!this.doc) throw new Error("no document is shown");
    const svg = await this.core.figure(this.doc, key);
    if (svg === null) return null;
    const url = URL.createObjectURL(new Blob([svg], { type: "image/svg+xml" }));
    try {
      const image = new Image();
      image.src = url;
      await image.decode();
      return image;
    } finally {
      URL.revokeObjectURL(url);
    }
  }

  private diagnostics(): Diagnostic[] {
    try {
      const parsed: unknown = JSON.parse(this.doc?.diagnostics ?? "[]");
      return Array.isArray(parsed) ? (parsed as Diagnostic[]) : [];
    } catch {
      return [];
    }
  }

  private showDiagnostics(): void {
    const list = element("diagnostic-list");
    list.replaceChildren(...this.diagnostics().map((d) => {
      const item = document.createElement("li");
      item.className = d.severity;
      item.textContent = `${d.severity}: ${d.message}`;
      if (d.location) {
        const where = document.createElement("span");
        where.className = "where";
        where.textContent = `${d.location.path}:${d.location.start.line}:${d.location.start.column}`;
        item.append(where);
      }
      return item;
    }));
  }

  status(text: string): void {
    element("status").textContent = text;
  }
}

function element(id: string): HTMLElement {
  const found = document.getElementById(id);
  if (!found) throw new Error(`the page has no #${id}`);
  return found;
}

async function main(): Promise<void> {
  document.body.classList.add("no-project");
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
  const studio = new Studio(new CoreClient(await corePort()));
  window.folioStudio = studio;
  element("variant").addEventListener("change", (event) => {
    const value = (event.target as HTMLSelectElement).value;
    void studio.showVariant(value === "" ? null : value);
  });
  element("zoom-in").addEventListener("click", () => studio.stepZoom(1));
  element("zoom-out").addEventListener("click", () => studio.stepZoom(-1));
  window.studio.onCommand((command) => {
    if (command === "zoom-in") studio.stepZoom(1);
    else if (command === "zoom-out") studio.stepZoom(-1);
    else if (command === "zoom-reset") studio.setZoom(1);
  });
  await studio.run();
}

void main();
