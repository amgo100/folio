// `<folio-editor>`: a framework-free web component that shows the pages of
// a build with @folio/viewer's `<folio-page>` and edits them: a click places
// the caret, a drag selects, and the keyboard and input methods type
// through EditContext (`input.ts`) into an `EditorSession`. The host gives
// it a session, or a core and the path of the file to edit, and themes it
// by CSS custom properties:
//
//   --folio-editor-background       behind the pages (default: transparent)
//   --folio-editor-page-gap         between pages (default: 16px)
//   --folio-editor-page-shadow      around each page (default: a soft shadow)
//   --folio-editor-caret-color      the caret (default: currentColor)
//   --folio-editor-caret-width      the caret (default: 2px)
//   --folio-editor-selection        the selection (default: translucent blue)
//   --folio-editor-composition      the underline of provisional IME text (default: currentColor)
//   --folio-editor-focus-ring       the outline when focused (default: none)
//
// It fires `folio-edit` (detail: the editing event) after each change of
// the text and `folio-selection` after each move of the caret. The host
// owns windows, menus, storage and shortcuts it binds before the editor's.
// A host draws marks of its own over a page, such as misspelled words'
// squiggles, with `setOverlay`.
//
// For screen readers it is a text field of many lines (`role="textbox"`,
// unless the host sets a role) whose pages, canvases, are hidden from them:
// they read the pages' mirror instead, which the core gives with each
// layout (`Layout.mirror`, `mirror.ts`), and hear the node the caret
// enters through a live region.

import type { DisplayList, Overlay } from "@folio/viewer";
import { defineFolioPage, type FolioPageElement } from "@folio/viewer/element";
import type { EditEvent, EditorCore } from "./core.ts";
import { EditorInput } from "./input.ts";
import { PageMirror } from "./mirror.ts";
import { EditorSession, type View } from "./session.ts";

/** The event fired after each change of the text; its detail is the editing event. */
export const EDIT_EVENT = "folio-edit";
/** The event fired after each move of the caret or the selection. */
export const SELECTION_EVENT = "folio-selection";

const STYLE = `
:host { display: block; position: relative; outline: none; background: var(--folio-editor-background, transparent);
  color: inherit; cursor: text; }
:host(:focus-visible) { outline: var(--folio-editor-focus-ring, none); }
.pages { display: flex; flex-direction: column; gap: var(--folio-editor-page-gap, 16px); }
.page { position: relative; box-shadow: var(--folio-editor-page-shadow, 0 1px 4px rgba(0, 0, 0, 0.2)); background: white; }
.overlay { position: absolute; inset: 0; pointer-events: none; }
.selection { position: absolute; background: var(--folio-editor-selection, rgba(56, 132, 255, 0.3)); }
.composition { position: absolute; border-bottom: 2px solid var(--folio-editor-composition, currentColor); }
.caret { position: absolute; width: var(--folio-editor-caret-width, 2px); margin-left: calc(var(--folio-editor-caret-width, 2px) / -2);
  background: var(--folio-editor-caret-color, currentColor); animation: blink 1s step-end infinite; }
:host(:not(:focus)) .caret { display: none; }
@keyframes blink { 50% { opacity: 0; } }
@media (prefers-reduced-motion: reduce) { .caret { animation: none; } }
`;

/** Edits the pages of a build. */
export class FolioEditorElement extends HTMLElement {
  private readonly pagesEl: HTMLDivElement;
  private readonly mirror = new PageMirror();
  private pages: { page: FolioPageElement; overlay: HTMLDivElement; wrap: HTMLDivElement }[] = [];
  private current: EditorSession | null = null;
  private input: EditorInput | null = null;
  private unsubscribe: (() => void) | null = null;
  private frame = 0;
  private dragging = false;
  // The host's overlays by page, each with the list it was set over.
  private readonly overlays = new Map<number, { overlay: Overlay; list: DisplayList }>();

  constructor() {
    super();
    const root = this.attachShadow({ mode: "open" });
    const style = document.createElement("style");
    style.textContent = STYLE;
    this.pagesEl = document.createElement("div");
    this.pagesEl.className = "pages";
    this.pagesEl.setAttribute("part", "pages");
    // The pages are canvases: a screen reader reads their mirror instead.
    this.pagesEl.setAttribute("aria-hidden", "true");
    root.append(style, this.pagesEl, this.mirror.document, this.mirror.live);
    this.addEventListener("pointerdown", (e) => this.pointer(e, false));
    this.addEventListener("pointermove", (e) => {
      if (this.dragging && e.buttons & 1) this.pointer(e, true);
    });
    this.addEventListener("pointerup", () => { this.dragging = false; });
  }

  /** The session the editor shows and drives. */
  get session(): EditorSession | null {
    return this.current;
  }

  set session(session: EditorSession | null) {
    this.detach();
    this.current = session;
    // Pages draw with their session's glyphs: a new session makes new ones.
    for (const p of this.pages.splice(0)) p.wrap.remove();
    this.overlays.clear();
    if (this.isConnected) this.attach();
  }

  connectedCallback(): void {
    // A text field of many lines, unless the host says otherwise.
    if (!this.hasAttribute("role")) this.setAttribute("role", "textbox");
    if (!this.hasAttribute("aria-multiline")) this.setAttribute("aria-multiline", "true");
    if (!this.hasAttribute("aria-label") && !this.hasAttribute("aria-labelledby")) {
      this.setAttribute("aria-label", "Pages");
    }
    if (!this.input) this.attach();
  }

  disconnectedCallback(): void {
    this.detach();
  }

  /** Stops taking input and listening to the session. */
  private detach(): void {
    this.unsubscribe?.();
    this.input?.detach();
    this.unsubscribe = null;
    this.input = null;
    if (this.frame) cancelAnimationFrame(this.frame);
    this.frame = 0;
    // No pages to read until a session draws them again.
    this.mirror.clear();
  }

  /** Takes input for the session and listens to it. */
  private attach(): void {
    const session = this.current;
    if (!session) return;
    this.input = new EditorInput(this, session, { caretRect: () => this.caretRect() });
    this.unsubscribe = session.subscribe((change) => {
      if (change.kind === "text") {
        this.dispatchEvent(new CustomEvent<EditEvent>(EDIT_EVENT, { detail: change.event! }));
      } else if (change.kind === "selection") {
        this.dispatchEvent(new CustomEvent(SELECTION_EVENT));
      }
      this.schedule();
    });
    this.schedule();
  }

  /** Makes a session on `core` and opens the file at `path` in it. */
  async edit(core: EditorCore, path: string): Promise<EditorSession> {
    const session = new EditorSession(core);
    this.session = session;
    await session.open(path);
    return session;
  }

  /** Scrolls page `index` (from 0) into view, once the pages are drawn. */
  revealPage(index: number, options: ScrollIntoViewOptions = { block: "start" }): void {
    const session = this.current;
    if (!session) return;
    this.ensurePages(session.view().lists.length, session);
    this.pages[index]?.wrap.scrollIntoView(options);
  }

  /** Whether typing goes through EditContext. */
  get usesEditContext(): boolean {
    return this.input?.usesEditContext ?? false;
  }

  /**
   * The caret's rectangle in viewport coordinates, or null: from the
   * session's caret as it stands, not the one last drawn, so that an
   * input method's window opens beside the caret it is about.
   */
  caretRect(): DOMRect | null {
    const view = this.current?.view();
    const caret = view?.caret;
    const list = caret ? view.lists[caret.page] : undefined;
    const page = caret ? this.pages[caret.page] : undefined;
    if (!caret || !list || !page) return null;
    const box = page.wrap.getBoundingClientRect();
    if (!(box.width > 0 && box.height > 0)) return null;
    const sx = box.width / list.width;
    const sy = box.height / list.height;
    return new DOMRect(box.left + caret.x * sx, box.top + caret.y * sy, 1, caret.height * sy);
  }

  private pointer(e: PointerEvent, extend: boolean): void {
    const session = this.current;
    if (!session || e.button > 0) return;
    const path = e.composedPath();
    const index = this.pages.findIndex((p) => path.includes(p.wrap));
    if (index < 0) return;
    const at = this.pages[index]!.page.pointAt(e.clientX, e.clientY);
    if (!at) return;
    if (!extend) {
      this.dragging = true;
      this.focus({ preventScroll: true });
      e.preventDefault();
    }
    void session.click(index, at.x, at.y, extend || e.shiftKey);
  }

  private schedule(): void {
    if (this.frame) return;
    this.frame = requestAnimationFrame(() => {
      this.frame = 0;
      this.render();
    });
  }

  /**
   * Draws a host's overlay over a page (`@folio/viewer`'s `Overlay`, as
   * `folio-node`'s `Pages.overlay` answers one: squiggles, diagnostics,
   * handles), or takes it away with null. The overlay belongs to the page
   * as the session shows it now: once the page shows another list (an
   * edit's page, a new layout), it is taken away, as its marks would be
   * out of place. A host that asked for it at a layout's `token` sets it
   * only while the session still shows that layout.
   */
  setOverlay(page: number, overlay: Overlay | null): void {
    const list = this.current?.view().lists[page];
    if (!overlay || !list) this.overlays.delete(page);
    else this.overlays.set(page, { overlay, list });
    this.schedule();
  }

  /** Shows the session's pages, caret and selection. */
  private render(): void {
    const session = this.current;
    if (!session) return;
    const view: View = session.view();
    this.ensurePages(view.lists.length, session);
    view.lists.forEach((list, i) => {
      const p = this.pages[i]!;
      p.wrap.style.aspectRatio = `${list.width} / ${list.height}`;
      // A host's overlay over the list it was set for, and none over another.
      const kept = this.overlays.get(i);
      if (kept && kept.list !== list) this.overlays.delete(i);
      const overlay = kept && kept.list === list ? kept.overlay : null;
      if (p.page.list !== list) {
        p.page.show(list);
        p.page.overlay = overlay;
        // In this frame, not the next: the page would otherwise wait a
        // frame behind the caret drawn here.
        p.page.paintNow();
      } else if (p.page.overlay !== overlay) {
        p.page.overlay = overlay;
      }
      p.overlay.replaceChildren();
    });
    const pct = (v: number, of: number) => `${(v / of) * 100}%`;
    const box = (page: number, cls: string, x: number, y: number, w: number, h: number) => {
      const p = this.pages[page];
      const list = view.lists[page];
      if (!p || !list) return;
      const el = document.createElement("div");
      el.className = cls;
      el.style.left = pct(x, list.width);
      el.style.top = pct(y, list.height);
      if (w > 0) el.style.width = pct(w, list.width);
      el.style.height = pct(h, list.height);
      p.overlay.append(el);
    };
    const focus = session.focus;
    this.mirror.update(view.mirror, focus && { page: view.caret?.page ?? null, path: focus.path, offset: focus.offset });
    for (const a of view.selection) box(a.page, "selection", a.x, a.y, a.width, a.height);
    for (const a of view.composition) box(a.page, "composition", a.x, a.y, a.width, a.height);
    if (view.caret) box(view.caret.page, "caret", view.caret.x, view.caret.y, 0, view.caret.height);
  }

  private ensurePages(n: number, session: EditorSession): void {
    while (this.pages.length > n) this.pages.pop()!.wrap.remove();
    for (const page of this.overlays.keys()) if (page >= n) this.overlays.delete(page);
    while (this.pages.length < n) {
      const wrap = document.createElement("div");
      wrap.className = "page";
      wrap.setAttribute("part", "page");
      const page = document.createElement("folio-page") as FolioPageElement;
      // The glyphs of the fonts of the pages shown, which a layout made
      // while they are fetched does not change.
      page.useSource(async (font, size, glyphs) => (await session.core.glyphs(font, size, glyphs, session.token)) ?? null);
      const overlay = document.createElement("div");
      overlay.className = "overlay";
      wrap.append(page, overlay);
      this.pagesEl.append(wrap);
      this.pages.push({ page, overlay, wrap });
    }
  }
}

/** Defines `<folio-editor>` (or `name`) once, and `<folio-page>` with it. */
export function defineFolioEditor(name = "folio-editor"): void {
  defineFolioPage();
  if (!customElements.get(name)) customElements.define(name, FolioEditorElement);
}
