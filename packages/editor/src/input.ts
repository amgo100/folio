// Text input for the page view (SPEC §12.4): Chromium's EditContext gives
// the editor typed text, IME composition and the input method's selection
// without a hidden text field, and the keyboard's editing commands come
// from key events. Where EditContext is missing, typed characters come
// from key events alone, without composition.
//
// The EditContext holds the text of the caret's file, in UTF-16 offsets,
// with the selection in it. Typing changes it at once, and the session
// makes the edit on the core; once the session is idle, the context takes
// the text as the core holds it (where an insertion was escaped, say) and
// the session's selection. While a composition is under way, the context's
// text is the input method's, and the session shows it as provisional text.
//
// The calls made here are not waited for: a session tells `onError` of a
// call that failed and `onRefused` of an edit it did not make, so that a
// host can say what became of a key.

import type { BlockKind, CopiedMarkup } from "./core.ts";
import type { Copied, EditorSession } from "./session.ts";
import { utf16At } from "./text.ts";

/** The parts of EditContext the editor uses (Chromium 121+). */
interface EditContextLike extends EventTarget {
  readonly text: string;
  readonly selectionStart: number;
  readonly selectionEnd: number;
  updateText(start: number, end: number, text: string): void;
  updateSelection(start: number, end: number): void;
  updateControlBounds(bounds: DOMRect): void;
  updateSelectionBounds(bounds: DOMRect): void;
  updateCharacterBounds(start: number, bounds: DOMRect[]): void;
}

interface TextUpdate extends Event {
  readonly updateRangeStart: number;
  readonly updateRangeEnd: number;
  readonly text: string;
  readonly selectionStart: number;
  readonly selectionEnd: number;
}

interface CharacterBoundsUpdate extends Event {
  readonly rangeStart: number;
  readonly rangeEnd: number;
}

type EditContextConstructor = new (init?: { text?: string; selectionStart?: number; selectionEnd?: number }) => EditContextLike;

/** Whether the system is macOS or iOS, whose Option key types characters. */
function isMac(): boolean {
  const nav = globalThis.navigator as (Navigator & { userAgentData?: { platform?: string } }) | undefined;
  return /mac|iphone|ipad/iu.test(nav?.userAgentData?.platform ?? nav?.platform ?? "");
}

/** Whether this browser has EditContext. */
export function hasEditContext(): boolean {
  return typeof (globalThis as { EditContext?: unknown }).EditContext === "function";
}

/** Where the view draws the caret, for the input method's windows. */
export interface InputGeometry {
  /** The caret's rectangle in viewport coordinates, or null when it is not shown. */
  caretRect(): DOMRect | null;
}

/**
 * The block kinds of Ctrl+Shift with a digit, by the key's code so that
 * any layout's shifted digits work: 0 a paragraph, 1 to 6 a heading of
 * that level, 7 a numbered and 8 a bulleted list item.
 */
export const BLOCK_KEYS: Readonly<Record<string, readonly [BlockKind, number]>> = {
  Digit0: ["paragraph", 1],
  Digit1: ["heading", 1],
  Digit2: ["heading", 2],
  Digit3: ["heading", 3],
  Digit4: ["heading", 4],
  Digit5: ["heading", 5],
  Digit6: ["heading", 6],
  Digit7: ["enum", 1],
  Digit8: ["list", 1],
};

/** The type under which a copy carries its markup beside the plain text, as JSON (`CopiedMarkup`). */
export const MARKUP_TYPE = "application/x-folio-markup+json";

/**
 * The last copy made in this window. `written` is false where the browser did
 * not let the clipboard have its markup, which a paste of the same text in
 * this window then takes from here.
 */
let last: (Copied & { written: boolean }) | null = null;
/** How many copies are being made: a paste made meanwhile waits behind them, and takes their markup. */
let copying = 0;
/** How many of them are cuts, whose text reaches the clipboard only once the core has taken them. */
let cutting = 0;
/** How often the window lost the focus: the clipboard may then hold another program's text. */
let left = 0;

/** Copied markup as the clipboard gives it, or null where it is none. */
function markupOf(data: string): CopiedMarkup | null {
  try {
    const { lines, names } = JSON.parse(data) as Partial<CopiedMarkup>;
    const texts = (all: unknown): all is string[] => Array.isArray(all) && all.every((t) => typeof t === "string");
    return texts(lines) && texts(names) ? { lines, names } : null;
  } catch {
    return null;
  }
}

/** What a paste brings, as `EditorSession.paste` takes it. */
export function pasted(e: ClipboardEvent): {
  text: string | (() => string); markup: CopiedMarkup | null | (() => CopiedMarkup | null);
} {
  const text = e.clipboardData?.getData("text/plain") ?? "";
  const data = e.clipboardData?.getData(MARKUP_TYPE) ?? "";
  // Behind a cut still being made: what it cuts, or what the clipboard
  // holds where it was refused.
  const held = data === "" ? null : markupOf(data);
  if (cutting > 0) return { text: () => last?.text ?? text, markup: () => (last ? last.markup : held) };
  if (data !== "") return { text, markup: held };
  const waits = copying > 0;
  // Windows may end the clipboard's lines with a carriage return too.
  const plain = text.replace(/\r\n?/g, "\n");
  return { text, markup: () => (last?.text === plain && (waits || !last.written) ? last.markup : null) };
}

/** What a key does, for hosts that bind their own shortcuts first. */
export interface KeyCommand { key: string; extend: boolean; mod: boolean }

/** The connection between an element's input and a session. */
export class EditorInput {
  private context: EditContextLike | null = null;
  /** The file whose text the context holds. */
  private path: string | null = null;
  /** The composition's start in the context's text, and its length, in UTF-16. */
  private composing: { start: number; length: number } | null = null;
  /** The context's text as it stood after the last update, to read the next one against. */
  private shadow = "";
  /** The selection the context has from the session, which typing replaces, or null once it typed. */
  private selected: { start: number; end: number } | null = null;
  /** Escape was the last key: a Tab now leaves the editor. */
  private tabLeaves = false;
  /** The copy that `offer` has the browser ask for, and whether it did. */
  private offered: { copied: Copied; taken: boolean } | null = null;
  private readonly cleanup: (() => void)[] = [];

  readonly element: HTMLElement;
  readonly session: EditorSession;
  private readonly geometry: InputGeometry | null;

  constructor(element: HTMLElement, session: EditorSession, geometry: InputGeometry | null = null) {
    this.element = element;
    this.session = session;
    this.geometry = geometry;
    if (element.tabIndex < 0) element.tabIndex = 0;
    if (hasEditContext()) this.attachContext();
    this.on(element, "keydown", (e) => this.keydown(e as KeyboardEvent));
    const clipboard: Record<string, (e: Event) => void> = {
      copy: (e) => this.clipboard(e as ClipboardEvent, false),
      cut: (e) => this.clipboard(e as ClipboardEvent, true),
      paste: (e) => {
        const { text, markup } = pasted(e as ClipboardEvent);
        e.preventDefault();
        if (text !== "") void this.session.paste(text, markup);
      },
    };
    // A copy asked for by `offer` is made though the page selects nothing.
    clipboard.beforecopy = (e) => {
      if (this.offered) e.preventDefault();
    };
    const { ownerDocument: page } = element;
    // Once another program, or another field of this window, may have copied
    // something, a copy kept here is no longer what the clipboard holds.
    if (page) {
      for (const type of ["copy", "cut"]) this.on(page, type, () => { last = null; }, true);
      if (page.defaultView) {
        this.on(page.defaultView, "blur", () => {
          left++;
          last = null;
        });
      }
    }
    for (const [type, listener] of Object.entries(clipboard)) {
      this.on(element, type, listener);
      // Chromium sends these to the body while an element with an
      // EditContext has the focus, as the page itself selects nothing.
      if (page) {
        this.on(page, type, (e) => {
          const root = element.getRootNode() as Document | ShadowRoot;
          if (e.target === page.body && root.activeElement === element) listener(e);
        });
      }
    }
    const unsubscribe = session.subscribe((change) => {
      if (change.kind === "idle") this.sync();
      // The session committed the composition itself (a click, a move):
      // what the input method sends next is read as plain input, its
      // replacements made against the committed text.
      else if (change.kind === "composition") this.composing = null;
      else if (change.kind === "selection") this.syncSelection();
      else if (change.kind === "layout") this.bounds();
    });
    this.cleanup.push(unsubscribe);
    this.sync();
  }

  private on(target: EventTarget, type: string, listener: (e: Event) => void, capture = false): void {
    target.addEventListener(type, listener, capture);
    this.cleanup.push(() => target.removeEventListener(type, listener, capture));
  }

  /** Whether the element takes input through EditContext. */
  get usesEditContext(): boolean {
    return this.context !== null;
  }

  /** Stops taking input. */
  detach(): void {
    for (const f of this.cleanup.splice(0)) f();
    if (this.context) (this.element as unknown as { editContext: unknown }).editContext = null;
    this.context = null;
  }

  private attachContext(): void {
    const EditContext = (globalThis as unknown as { EditContext: EditContextConstructor }).EditContext;
    const context = new EditContext();
    this.context = context;
    (this.element as unknown as { editContext: EditContextLike }).editContext = context;
    this.on(context, "textupdate", (e) => this.textUpdate(e as TextUpdate));
    this.on(context, "compositionstart", () => {
      // The composition starts as the selection, which its first update replaces.
      const start = Math.min(context.selectionStart, context.selectionEnd);
      this.composing = { start, length: Math.abs(context.selectionEnd - context.selectionStart) };
      void this.session.compositionStart();
    });
    this.on(context, "compositionend", () => {
      const comp = this.composing;
      this.composing = null;
      if (!comp) return;
      const text = context.text.slice(comp.start, comp.start + comp.length);
      void (text === "" ? this.session.compositionCancel() : this.session.compositionCommit(text));
    });
    this.on(context, "characterboundsupdate", (e) => {
      const ev = e as CharacterBoundsUpdate;
      const caret = this.geometry?.caretRect();
      if (!caret) return;
      const n = Math.max(0, ev.rangeEnd - ev.rangeStart);
      context.updateCharacterBounds(ev.rangeStart, Array.from({ length: n }, () => caret));
    });
  }

  private textUpdate(e: TextUpdate): void {
    const comp = this.composing;
    if (comp) {
      // The input method's provisional text: the context's text between
      // the composition's start and its length after this update.
      const start = Math.min(comp.start, e.updateRangeStart);
      const end = Math.max(comp.start + comp.length, e.updateRangeEnd)
        - (e.updateRangeEnd - e.updateRangeStart) + e.text.length;
      comp.start = start;
      comp.length = Math.max(0, end - start);
      this.shadow = this.context!.text;
      const text = this.shadow.slice(comp.start, comp.start + comp.length);
      void this.session.compositionUpdate(text);
      return;
    }
    const path = this.path;
    const old = this.shadow;
    const selected = this.selected;
    this.shadow = this.context!.text;
    this.selected = null;
    if (path === null) {
      // Before the first sync, as the file opens: typed at the caret.
      if (e.text !== "") void this.session.insertText(e.text);
      return;
    }
    if (e.updateRangeStart !== e.updateRangeEnd && e.text !== ""
      && selected?.start === e.updateRangeStart && selected.end === e.updateRangeEnd) {
      // Typed over the selection: over the session's, once the calls before
      // are made, since they may have changed the text or the selection (a
      // toolbar's Strong, an arrow key) and the context not know yet.
      void this.session.typeOverSelection(e.text);
    } else if (e.updateRangeStart !== e.updateRangeEnd) {
      // The caret moved to another file since the context took this one's
      // text: the range names nothing there, and the next sync puts the
      // context right.
      if (this.session.focus?.path !== path) return;
      // A replacement of a range, in offsets of the context's text: made
      // only where that is still the session's text once the edits
      // waiting are made; else the next sync puts the context right.
      void this.session.replaceAgainst(path, old, e.updateRangeStart, e.updateRangeEnd, e.text);
    } else if (e.text !== "") {
      // Over a selection that was refused a letter ago, refused as well.
      void this.session.typeOverSelection(e.text);
    }
  }

  /** Puts the context in step with the session: its text and selection, when nothing waits. */
  sync(): void {
    const context = this.context;
    if (!context || this.composing || this.session.busy) return;
    const focus = this.session.focus;
    if (!focus) return;
    const text = this.session.text(focus.path);
    if (text === null) return;
    this.path = focus.path;
    const old = context.text;
    if (old !== text) {
      let a = 0;
      const max = Math.min(old.length, text.length);
      while (a < max && old.charCodeAt(a) === text.charCodeAt(a)) a++;
      let b = 0;
      while (b < max - a && old.charCodeAt(old.length - 1 - b) === text.charCodeAt(text.length - 1 - b)) b++;
      context.updateText(a, old.length - b, text.slice(a, text.length - b));
    }
    this.shadow = text;
    const anchor = this.session.anchor && this.session.anchor.path === focus.path ? this.session.anchor : focus;
    this.giveSelection(context, utf16At(text, anchor.offset), utf16At(text, focus.offset));
    this.bounds();
  }

  private giveSelection(context: EditContextLike, anchor: number, focus: number): void {
    context.updateSelection(anchor, focus);
    this.selected = { start: Math.min(anchor, focus), end: Math.max(anchor, focus) };
  }

  /**
   * Gives the context the session's selection as the caret moves, where
   * its text is the session's, so that an input method's next replacement
   * names the selection the user sees.
   */
  private syncSelection(): void {
    const context = this.context;
    const focus = this.session.focus;
    if (!context || this.composing || !focus || focus.path !== this.path) {
      this.bounds();
      return;
    }
    const text = this.session.text(focus.path);
    if (text !== null && text === context.text) {
      const anchor = this.session.anchor && this.session.anchor.path === focus.path ? this.session.anchor : focus;
      this.giveSelection(context, utf16At(text, anchor.offset), utf16At(text, focus.offset));
    }
    this.bounds();
  }

  /** Tells the input method where the editor and its caret are. */
  private bounds(): void {
    const context = this.context;
    if (!context) return;
    context.updateControlBounds(this.element.getBoundingClientRect());
    const caret = this.geometry?.caretRect();
    if (caret) context.updateSelectionBounds(caret);
  }

  private clipboard(e: ClipboardEvent, cut: boolean): void {
    if (this.offered) {
      const { text, markup } = this.offered.copied;
      e.clipboardData?.setData("text/plain", text);
      if (markup) e.clipboardData?.setData(MARKUP_TYPE, JSON.stringify(markup));
      e.preventDefault();
      this.offered.taken = e.clipboardData !== null;
      return;
    }
    // The plain text goes at once where the pages show the selection. While
    // moves wait, or the pages do not show the text yet, it is read once
    // they do. A cut's goes only once the core has said that it takes the
    // selection: one it keeps leaves the clipboard as it was.
    const now = !cut && !this.session.busy && this.session.laidOut;
    const shown = now ? this.session.shownText() : "";
    if (now && (shown === "" || !e.clipboardData)) return;
    e.preventDefault();
    if (now) e.clipboardData!.setData("text/plain", shown);
    // The core gives the markup a moment later, and the clipboard is written
    // again with it. A cut deletes the selection only once the clipboard has
    // it.
    copying++;
    if (cut) cutting++;
    const stayed = left;
    void this.session.take(cut, async (copied) => {
      const has = now && copied.text === shown && !copied.markup;
      // Since the window lost the focus, the clipboard may hold what another
      // program copied, which stays.
      const written = has || (left === stayed && this.offer(copied));
      last = written || (left === stayed && !copied.whole) ? { ...copied, written } : null;
      if (!written && !now && !copied.whole) {
        if (left !== stayed) throw new Error("the window lost the focus before the copy was made");
        const clipboard = globalThis.navigator?.clipboard;
        if (!clipboard) throw new Error("the browser gives no access to the clipboard");
        await clipboard.writeText(copied.text);
      }
      // A formula is cut only where every window can have it back.
      return written && copied.markup !== null;
    }).finally(() => {
      copying--;
      if (cut) cutting--;
    });
  }

  /**
   * Writes a copy to the clipboard outside an event of the browser's: it is
   * asked for a copy, whose event (`clipboard`) takes `copied`. Whether it
   * was written.
   */
  private offer(copied: Copied): boolean {
    const page = this.element.ownerDocument;
    const root = this.element.getRootNode() as Document | ShadowRoot;
    // Elsewhere the copy would be of what has the focus.
    if (typeof page?.execCommand !== "function" || root.activeElement !== this.element) return false;
    this.offered = { copied, taken: false };
    try {
      return page.execCommand("copy") && this.offered.taken;
    } finally {
      this.offered = null;
    }
  }

  private keydown(e: KeyboardEvent): void {
    if (e.isComposing || this.composing || e.defaultPrevented) return;
    // Escape lets the next Tab leave the editor, even from a list item
    // or a table cell, where Tab nests the item or goes to the next cell: no keyboard trap (WCAG 2.1.2).
    // A modifier pressed on its own, as Shift before Shift+Tab, keeps it.
    const leaving = this.tabLeaves;
    if (!["Shift", "Control", "Alt", "Meta", "AltGraph"].includes(e.key)) this.tabLeaves = e.key === "Escape";
    // AltGr arrives as Ctrl+Alt on Windows: it types, it is no shortcut.
    const altGraph = e.getModifierState?.("AltGraph") || (e.ctrlKey && e.altKey);
    const mod = !altGraph && (e.ctrlKey || e.metaKey);
    const extend = e.shiftKey;
    const s = this.session;
    let handled = true;
    switch (e.key) {
      case "ArrowLeft": void s.move(mod ? "lineStart" : "left", extend); break;
      case "ArrowRight": void s.move(mod ? "lineEnd" : "right", extend); break;
      case "ArrowUp": void s.move(mod ? "documentStart" : "up", extend); break;
      case "ArrowDown": void s.move(mod ? "documentEnd" : "down", extend); break;
      case "Home": void s.move(mod ? "documentStart" : "lineStart", extend); break;
      case "End": void s.move(mod ? "documentEnd" : "lineEnd", extend); break;
      case "Backspace": void s.deleteBackward(); break;
      case "Delete": void s.deleteForward(); break;
      case "Enter": void s.splitBlock(); break;
      case "Escape": handled = false; break;
      case "Tab":
        // In a list item Tab nests it and in a table cell it goes to the
        // next cell; elsewhere, and after Escape, it moves the focus on.
        if (leaving || mod || e.altKey) handled = false;
        else if (s.inListItem()) void s.indentItem(e.shiftKey);
        else if (s.inCell()) void s.moveCell(e.shiftKey);
        else handled = false;
        break;
      default: {
        const key = e.key.toLowerCase();
        if (mod && !e.altKey && key === "z") void (e.shiftKey ? s.redo() : s.undo());
        else if (mod && !e.altKey && key === "y") void s.redo();
        else if (mod && !e.altKey && key === "a") void s.selectAll();
        else if (mod && !e.altKey && !e.shiftKey && key === "b") void s.toggleEmphasis("strong");
        else if (mod && !e.altKey && !e.shiftKey && key === "i") void s.toggleEmphasis("emph");
        else if (mod && !e.altKey && e.shiftKey && BLOCK_KEYS[e.code] !== undefined) {
          const [kind, level] = BLOCK_KEYS[e.code]!;
          void s.setBlockKind(kind, level);
        }
        else if (!this.context && !mod && [...e.key].length === 1 && e.key >= " "
          && !(e.altKey && !altGraph && !isMac())) {
          // No EditContext: the key's character is the text typed, with
          // AltGr and macOS's Option, not Alt elsewhere (menus' keys).
          void s.typeOverSelection(e.key);
        } else handled = false;
      }
    }
    if (handled) e.preventDefault();
  }
}
