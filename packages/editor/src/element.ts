// `<folio-editor>`: a framework-free web component that shows the pages of
// a build with @folio/viewer's `<folio-page>` and edits them: a click places
// the caret, a double click selects the word (and a drag on from it by
// words), a drag selects, and the keyboard and input methods type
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
// squiggles, with `setOverlay`. Where the core draws block handles
// (`EditorCore.blockAt`, `handles`, `dropBlock`), hovering a block shows
// its outline, name and grip; dragging the grip shows where it may go, and
// a drop moves it in source as one undo step (Escape lets go of it).

import type { DisplayList, Overlay } from "@folio/viewer";
import { defineFolioPage, type FolioPageElement } from "@folio/viewer/element";
import type { CaretBox } from "./caret.ts";
import type { Chosen, EditEvent, EditorCore } from "./core.ts";
import { BlockHandles } from "./handles.ts";
import { EditorInput } from "./input.ts";
import { EditorSession, type CaretPlace, type View } from "./session.ts";

/** The event fired after each change of the text; its detail is the editing event. */
export const EDIT_EVENT = "folio-edit";
/** The event fired after each move of the caret or the selection. */
export const SELECTION_EVENT = "folio-selection";
/**
 * Fired with the element (`Chosen`) a click on an input's or another
 * dynamic element's box, or an Alt-click inside a live region, chose for
 * the step editor (where the core has `selectableAt`): a host inspects
 * it, as `@folio/panels`' `Inspector.inspectElement` does.
 */
export const CHOOSE_EVENT = "folio-choose";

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
  private pages: { page: FolioPageElement; overlay: HTMLDivElement; wrap: HTMLDivElement }[] = [];
  private current: EditorSession | null = null;
  private input: EditorInput | null = null;
  private unsubscribe: (() => void) | null = null;
  private frame = 0;
  private dragging = false;
  // The press the caret was just placed for, until its `mousedown` tells whether it is a double click's.
  private placedAt: { page: number; x: number; y: number } | null = null;
  // A double click's button is held: a drag selects by words.
  private byWords = false;
  /** Counts pointer actions, so that an element chosen by an earlier one is dropped. */
  private pointerSeq = 0;
  private pressedAt: { x: number; y: number } | null = null;
  // A press in the margin column that adds a note once let go unmoved.
  private pendingNote: { page: number; x: number; y: number; seq: number } | null = null;
  // The host's overlays by page, each with the list it was set over.
  private readonly overlays = new Map<number, { overlay: Overlay; list: DisplayList }>();
  // Block handles (#150), where the core draws them, and the overlay each
  // page shows: the host's marks with the handles' over them.
  private handles: BlockHandles | null = null;
  private handlesVersion = 0;
  private readonly shown = new Map<number, { host: Overlay | null; version: number; overlay: Overlay | null }>();
  // The caret as last drawn: its place in the text and on its page.
  private drawn: { place: CaretPlace; selects: number; page: number; top: number; height: number } | null = null;
  // Whether a full layout came in since the pages were last drawn.
  private laidOut = false;
  // A block's grip is held: the pointer drags the block, not a selection.
  private movingBlock = false;
  // The point the pointer hovers, asked about once a frame.
  private hoverAt: { page: number; x: number; y: number } | null = null;
  private hoverFrame = 0;
  // Which pages the window shows, whose caret maps the session keeps.
  private readonly visible = new Set<Element>();
  private readonly watcher = typeof IntersectionObserver === "undefined" ? null : new IntersectionObserver((entries) => {
    for (const entry of entries) {
      if (entry.isIntersecting) this.visible.add(entry.target);
      else this.visible.delete(entry.target);
    }
    this.showVisible();
  });

  constructor() {
    super();
    const root = this.attachShadow({ mode: "open" });
    const style = document.createElement("style");
    style.textContent = STYLE;
    this.pagesEl = document.createElement("div");
    this.pagesEl.className = "pages";
    this.pagesEl.setAttribute("part", "pages");
    root.append(style, this.pagesEl);
    this.addEventListener("pointerdown", (e) => this.pointer(e, false));
    this.addEventListener("mousedown", (e) => this.pressed(e));
    this.addEventListener("pointermove", (e) => {
      // A press in the margin that moves is no click: it adds no note.
      const from = this.pressedAt;
      if (this.pendingNote && from && Math.hypot(e.clientX - from.x, e.clientY - from.y) > 4) this.pendingNote = null;
      if (this.movingBlock) this.moveBlock(e);
      else if (this.dragging && e.buttons & 1) this.pointer(e, true);
      else if (!e.buttons) this.hover(e);
    });
    this.addEventListener("pointerup", () => {
      this.dragging = false;
      const note = this.pendingNote;
      this.pendingNote = null;
      if (note && note.seq === this.pointerSeq) this.addNote(note);
      if (this.movingBlock) {
        this.movingBlock = false;
        void this.handles?.drop();
      }
    });
    this.addEventListener("pointerleave", () => {
      if (!this.movingBlock) this.handles?.clear();
    });
    // Escape lets go of a dragged block, before the editor's keys see it.
    this.addEventListener("keydown", (e) => {
      if (this.movingBlock && e.key === "Escape") {
        this.movingBlock = false;
        this.handles?.cancel();
        e.preventDefault();
        e.stopImmediatePropagation();
      }
    });
  }

  /**
   * Adds a note for a click in the margin column. The hover may not have
   * caught up with the pointer: where a block (a note) is under it after
   * all, the click places the caret there instead.
   */
  private addNote(note: { page: number; x: number; y: number; seq: number }): void {
    const session = this.current;
    const handles = this.handles;
    if (!session || !handles) return;
    void (async () => {
      let block: number | null = null;
      try {
        block = (await session.core.blockAt?.(note.page, note.x, note.y)) ?? null;
      } catch {
        block = null;
      }
      if (note.seq !== this.pointerSeq) return;
      if (block !== null) await session.click(note.page, note.x, note.y);
      else await handles.addNote(note.page, note.x, note.y);
    })();
  }

  /** The session the editor shows and drives. */
  get session(): EditorSession | null {
    return this.current;
  }

  set session(session: EditorSession | null) {
    this.detach();
    this.current = session;
    // Pages draw with their session's glyphs: a new session makes new ones.
    for (const p of this.pages.splice(0)) this.removePage(p.wrap);
    this.drawn = null;
    this.overlays.clear();
    this.shown.clear();
    if (this.isConnected) this.attach();
  }

  connectedCallback(): void {
    if (!this.input) this.attach();
  }

  disconnectedCallback(): void {
    this.detach();
  }

  /** Stops taking input and listening to the session. */
  private detach(): void {
    // A choice still pending is of the pages taken away.
    this.pointerSeq++;
    this.unsubscribe?.();
    if (this.unsubscribe) this.current?.drew(false);
    this.input?.detach();
    this.unsubscribe = null;
    this.input = null;
    this.handles = null;
    this.movingBlock = false;
    if (this.frame) cancelAnimationFrame(this.frame);
    this.frame = 0;
    if (this.hoverFrame) cancelAnimationFrame(this.hoverFrame);
    this.hoverFrame = 0;
  }

  /** Takes input for the session and listens to it. */
  private attach(): void {
    const session = this.current;
    if (!session) return;
    this.input = new EditorInput(this, session, { caretRect: () => this.caretRect() });
    const handles = new BlockHandles(session);
    this.handles = handles.available ? handles : null;
    handles.onChange = () => {
      this.handlesVersion++;
      this.schedule();
    };
    this.unsubscribe = session.subscribe((change) => {
      if (change.kind === "layout") this.laidOut = true;
      // New pages put the handles out of place.
      if (change.kind === "layout" || change.kind === "text") {
        if (this.movingBlock) this.movingBlock = false;
        this.handles?.cancel();
      }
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

  /**
   * What a toolbar over the selection must not cover (#1569), in viewport
   * coordinates: the caret's line and the selection's areas on the caret's
   * page, or null without a caret on a page shown.
   */
  selectionRect(): DOMRect | null {
    const view = this.current?.view();
    const caret = view?.caret;
    if (!caret) return null;
    let left = caret.x;
    let right = caret.x;
    let top = caret.y;
    let bottom = caret.y + caret.height;
    for (const area of view.selection) {
      if (area.page !== caret.page) continue;
      left = Math.min(left, area.x);
      right = Math.max(right, area.x + area.width);
      top = Math.min(top, area.y);
      bottom = Math.max(bottom, area.y + area.height);
    }
    return this.pageRect(caret.page, { x: left, y: top, width: Math.max(0, right - left), height: bottom - top });
  }

  /**
   * A box on page `page`, in points from its top-left corner, in viewport
   * coordinates as the page is shown now; null where the page is not laid
   * out or not shown.
   */
  pageRect(page: number, rect: { x: number; y: number; width: number; height: number }): DOMRect | null {
    const list = this.current?.view().lists[page];
    const shown = this.pages[page];
    if (!list || !shown) return null;
    const box = shown.wrap.getBoundingClientRect();
    if (!(box.width > 0 && box.height > 0)) return null;
    const sx = box.width / list.width;
    const sy = box.height / list.height;
    return new DOMRect(box.left + rect.x * sx, box.top + rect.y * sy, Math.max(1, rect.width * sx), rect.height * sy);
  }

  /** The page and point (in points) under a pointer event, or null. */
  private pointOf(e: PointerEvent): { page: number; x: number; y: number } | null {
    const path = e.composedPath();
    const index = this.pages.findIndex((p) => path.includes(p.wrap));
    if (index < 0) return null;
    const at = this.pages[index]!.page.pointAt(e.clientX, e.clientY);
    return at ? { page: index, x: at.x, y: at.y } : null;
  }

  /** The pointer hovers: the block under it shows its handle, asked once a frame. */
  private hover(e: PointerEvent): void {
    if (!this.handles) return;
    this.hoverAt = this.pointOf(e);
    if (this.hoverFrame) return;
    this.hoverFrame = requestAnimationFrame(() => {
      this.hoverFrame = 0;
      const at = this.hoverAt;
      if (!at) this.handles?.clear();
      else void this.handles?.hover(at.page, at.x, at.y);
    });
  }

  /** The pointer drags a block's grip: the nearest place to drop it is chosen. */
  private moveBlock(e: PointerEvent): void {
    const at = this.pointOf(e);
    if (at) void this.handles?.drag(at.page, at.x, at.y);
  }

  /**
   * The `mousedown` that follows a press the caret was placed for, which
   * counts the presses as the system's double-click time and distance have
   * them (`pointerdown` does not): the second selects the word, and the
   * browser selects nothing of its own and leaves the focus where it is.
   */
  private pressed(e: MouseEvent): void {
    const at = this.placedAt;
    this.placedAt = null;
    if (e.button > 0 || !this.current || !at) return;
    e.preventDefault();
    if (e.detail < 2 || e.shiftKey) return;
    this.byWords = true;
    void this.current.clickWord(at.page, at.x, at.y);
  }

  private pointer(e: PointerEvent, extend: boolean): void {
    const session = this.current;
    if (!session || e.button > 0) return;
    if (!extend) {
      this.byWords = false;
      this.placedAt = null;
    }
    const point = this.pointOf(e);
    if (!point) return;
    const index = point.page;
    const at = { x: point.x, y: point.y };
    // Each press, and a drag away from it, makes a choice of an earlier
    // press stale; a jitter of a few pixels does not.
    if (!extend) this.pressedAt = { x: e.clientX, y: e.clientY };
    const from = this.pressedAt;
    if (!extend || !from || Math.hypot(e.clientX - from.x, e.clientY - from.y) > 4) this.pointerSeq++;
    const seq = this.pointerSeq;
    if (!extend && this.handles?.onGrip(index, at.x, at.y)) {
      // The grip of the hovered block: it is dragged, the caret stays.
      this.movingBlock = true;
      this.setPointerCapture?.(e.pointerId);
      e.preventDefault();
      void this.handles.startDrag({ page: index, x: at.x, y: at.y });
      return;
    }
    const handles = this.handles;
    if (!extend && !e.shiftKey && !e.altKey && handles && handles.hovered === null
      && handles.inMargin(index, at.x, at.y)) {
      // A click in the margin column, beside no note: a sidenote is added
      // at the end of the body line beside it, with the caret in it, once
      // the button is let go where it was pressed.
      this.focus({ preventScroll: true });
      e.preventDefault();
      this.pendingNote = { page: index, x: at.x, y: at.y, seq };
      return;
    }
    const core = session.core;
    const choosing = !extend && !e.shiftKey && core.selectableAt;
    // An input's box, or with Alt anything in a live region, chooses the
    // element for the step editor, which a host inspects (moving the caret
    // to where it is written) once the click's own caret is placed; an
    // Alt-click that chooses nothing places the caret as any click does.
    const asked: Promise<Chosen | null> = choosing
      ? new Promise<Chosen | null>((resolve) => resolve(core.selectableAt!(index, at.x, at.y, e.altKey))).catch(() => null)
      : Promise.resolve(null);
    // Whether the press is still the last, so that its answer may act.
    const current = () => seq === this.pointerSeq;
    const chosen = (found: Chosen | null) => {
      if (found && current()) this.dispatchEvent(new CustomEvent<Chosen>(CHOOSE_EVENT, { detail: found }));
    };
    if (choosing && e.altKey) {
      this.focus({ preventScroll: true });
      e.preventDefault();
      void asked.then((found) => {
        if (!current()) return;
        if (found) chosen(found);
        else void session.click(index, at.x, at.y, false);
      });
      return;
    }
    if (!extend) {
      this.dragging = true;
      this.focus({ preventScroll: true });
      this.placedAt = point;
    }
    if (extend && this.byWords) {
      void session.clickWord(index, at.x, at.y, true);
      return;
    }
    const clicked = session.click(index, at.x, at.y, extend || e.shiftKey);
    if (choosing) void Promise.all([asked, clicked]).then(([found]) => chosen(found));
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

  /** Tells the session which pages are in view. */
  private showVisible(): void {
    const pages = this.pages.flatMap((p, i) => (this.visible.has(p.wrap) ? [i] : []));
    void this.current?.showPages(pages);
  }

  /** Takes a page away. */
  private removePage(wrap: HTMLElement): void {
    this.watcher?.unobserve(wrap);
    this.visible.delete(wrap);
    wrap.remove();
  }

  /** Shows the session's pages, caret and selection. */
  private render(): void {
    const session = this.current;
    if (!session) return;
    const view: View = session.view();
    const moved = view.lists.some((list, i) => this.pages[i]?.page.list !== list);
    const before = moved ? this.drawnLine() : null;
    this.ensurePages(view.lists.length, session);
    view.lists.forEach((list, i) => {
      const p = this.pages[i]!;
      p.wrap.style.aspectRatio = `${list.width} / ${list.height}`;
      // A host's overlay over the list it was set for, and none over another,
      // with the handles' marks over it.
      const kept = this.overlays.get(i);
      if (kept && kept.list !== list) this.overlays.delete(i);
      const host = kept && kept.list === list ? kept.overlay : null;
      const overlay = this.combined(i, host);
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
    session.drew();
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
    for (const a of view.selection) box(a.page, "selection", a.x, a.y, a.width, a.height);
    for (const a of view.composition) box(a.page, "composition", a.x, a.y, a.width, a.height);
    if (view.caret) box(view.caret.page, "caret", view.caret.x, view.caret.y, 0, view.caret.height);
    if (before) this.holdLine(before, session, view);
    this.laidOut = false;
    const [caret, place] = [view.caret, session.mark()];
    const height = caret ? view.lists[caret.page]!.height : 0;
    this.drawn = caret && place
      ? { place, selects: session.selects, page: caret.page, top: caret.y / height, height: caret.height / height }
      : null;
    this.showVisible();
  }

  /** Where the caret's line last drawn stands in the window, while the editor has the keyboard. */
  private drawnLine(): Line | null {
    const drawn = this.drawn;
    if (!drawn || (this.getRootNode() as Document | ShadowRoot).activeElement !== this) return null;
    return this.lineOf(drawn.page, drawn.top, drawn.height);
  }

  /** Where a line stands in the window, by its top and height as shares of its page's height. */
  private lineOf(page: number, top: number, height: number): Line | null {
    const box = this.pages[page]?.wrap.getBoundingClientRect();
    if (!box || !(box.height > 0)) return null;
    return { top: box.top + top * box.height, bottom: box.top + (top + height) * box.height };
  }

  /**
   * Scrolls so that new pages leave the line the caret was on where it stood
   * in the window (SPEC §12.4, D-2103-1): the full layout after a pause in
   * typing may end the pages before the caret elsewhere, and move its line
   * to another page. Between layouts a line moves only by what is typed, as
   * Enter does, and the pages scroll only where the caret would go out of
   * view.
   */
  private holdLine(before: Line, session: EditorSession, view: View): void {
    const scroller = scrollerOf(this);
    if (!scroller || !this.drawn) return;
    const box = scroller === document.scrollingElement
      ? { top: 0, bottom: window.innerHeight }
      : scroller.getBoundingClientRect();
    const seen = (line: Line) => line.bottom > box.top && line.top < box.bottom;
    const line = (caret: CaretBox | null) => {
      const height = caret ? view.lists[caret.page]?.height : undefined;
      return caret && height ? this.lineOf(caret.page, caret.y / height, caret.height / height) : null;
    };
    if (!seen(before)) return;
    // A host that put the caret elsewhere since scrolls by the new pages: the
    // line it left is not held against that.
    const left = this.drawn.selects !== session.selects;
    const held = this.laidOut && !left ? line(session.markBox(this.drawn.place)) : null;
    // Where the pages do not show the caret's place, its stop is no place to
    // go to.
    const caret = session.mark()?.offset === session.focus?.offset ? line(view.caret) : null;
    let by = held ? held.top - before.top : 0;
    if (caret && !seen({ top: caret.top - by, bottom: caret.bottom - by })) by = caret.top - before.top;
    // Less than a pixel is how the layouts round, no move.
    if (Math.abs(by) >= 1) scroller.scrollTop += by;
  }

  /** Page `page`'s overlay: the host's, with the handles' marks over it; the same object while neither changes. */
  private combined(page: number, host: Overlay | null): Overlay | null {
    const was = this.shown.get(page);
    if (was && was.host === host && was.version === this.handlesVersion) return was.overlay;
    const marks = this.handles?.marks(page) ?? [];
    const overlay = marks.length === 0 ? host : { marks: [...(host?.marks ?? []), ...marks] };
    this.shown.set(page, { host, version: this.handlesVersion, overlay });
    return overlay;
  }

  private ensurePages(n: number, session: EditorSession): void {
    while (this.pages.length > n) this.removePage(this.pages.pop()!.wrap);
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
      this.watcher?.observe(wrap);
      this.pages.push({ page, overlay, wrap });
    }
  }
}

/** A line's top and bottom edge in the window. */
interface Line { top: number; bottom: number }

/** The element whose scrolling moves `element` in the window: itself, or the nearest around it that scrolls. */
function scrollerOf(element: Element): Element | null {
  for (let at: Element | null = element; at; at = at.parentElement ?? ((at.getRootNode() as ShadowRoot).host ?? null)) {
    // The scrolling of `body` and of the document's element is the window's.
    if (at === document.body || at === document.documentElement) break;
    if (at.scrollHeight > at.clientHeight && /auto|scroll/u.test(getComputedStyle(at).overflowY)) return at;
  }
  return document.scrollingElement;
}

/** Defines `<folio-editor>` (or `name`) once, and `<folio-page>` with it. */
export function defineFolioEditor(name = "folio-editor"): void {
  defineFolioPage();
  if (!customElements.get(name)) customElements.define(name, FolioEditorElement);
}
