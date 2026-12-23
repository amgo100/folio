// The navigator's Outline tab (#1568): the document's sections, slides,
// questions and parts as a tree, read from the core's outline of the pages
// laid out last (`Project.outline`). The entry the caret is in is marked
// as the caret moves; a click or Enter goes to an entry, putting the caret
// at its start; an entry dragged onto another, or moved by Alt+Up and
// Alt+Down, moves its block in source as a drag on the page does
// (`Project.dropBlock`), one undo step.

import type { EditorSession } from "@folio/editor";
import { PressGate } from "@folio/panels";

/** An entry of the outline, as the core answers it. */
export interface OutlineEntry {
  kind: "section" | "slide" | "item";
  /** The element among the pages' elements, as `dropBlock` takes it. */
  element: number;
  name: string;
  depth: number;
  number: string | null;
  title: string;
  /** The element that holds it among the pages' elements. */
  parent: number | null;
  /** The element after it among its parent's children, which a drop after it names. */
  next: number | null;
  /** Its first box's top left, in points. */
  at: { page: number; x: number; y: number } | null;
}

/** The outline of the pages a layout made, named by that layout's token. */
export interface Outline { token: number; entries: OutlineEntry[] }

/** What the outline calls of the window's core. */
export interface OutlineCalls {
  outline(): Promise<Outline | null>;
  outlineDrop(token: number, dragged: number, target: number): Promise<{ path: string; ops: unknown[] } | null>;
}

/** Where a dragged entry goes: before an entry, or after it. */
interface DropAt { index: number; after: boolean }

/** How long after a layout the outline is read again, in milliseconds. */
const SETTLE = 250;

/** The index of the entry that holds the point, the last that starts at or before it. */
export function entryAt(entries: readonly OutlineEntry[], page: number, y: number): number | null {
  let found: number | null = null;
  entries.forEach((entry, index) => {
    const at = entry.at;
    if (at && (at.page < page || at.page === page && at.y <= y + 1)) found = index;
  });
  return found;
}

/**
 * The element a drop of `dragged` names, as `dropBlock` takes it: the entry
 * it goes before, or, after an entry, the element that follows that one on
 * the pages (which need not be an entry), else their parent. `null` where
 * the two are not siblings, or the drop leaves it where it is.
 */
export function dropTarget(entries: readonly OutlineEntry[], dragged: number, at: DropAt): number | null {
  const moved = entries[dragged];
  const onto = entries[at.index];
  if (!moved || !onto || moved.parent !== onto.parent || dragged === at.index) return null;
  if (!at.after) {
    return moved.next === onto.element ? null : onto.element;
  }
  if (onto.next === moved.element) return null;
  return onto.next ?? moved.parent;
}

export class OutlineView {
  private readonly list: HTMLElement;
  private readonly empty: HTMLElement;
  private readonly press: PressGate;
  private outline: Outline | null = null;
  private current: number | null = null;
  private focused = 0;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private dragged: number | null = null;
  /** The entries rendered last, and the entry a move moved, which the focus follows. */
  private shown: readonly OutlineEntry[] = [];
  private moved: OutlineEntry | null = null;
  private disposed = false;
  private readonly stops: (() => void)[] = [];
  private readonly container: HTMLElement;
  private readonly session: EditorSession;
  private readonly calls: OutlineCalls;
  private readonly go: (page: number, x: number, y: number) => Promise<void>;
  private readonly onError: (error: unknown) => void;

  constructor(
    container: HTMLElement,
    session: EditorSession,
    calls: OutlineCalls,
    go: (page: number, x: number, y: number) => Promise<void>,
    onError: (error: unknown) => void,
  ) {
    this.container = container;
    this.session = session;
    this.calls = calls;
    this.go = go;
    this.onError = onError;
    this.list = document.createElement("ul");
    this.list.className = "outline-tree";
    this.list.setAttribute("role", "tree");
    this.list.setAttribute("aria-label", "Outline");
    this.empty = document.createElement("p");
    this.empty.className = "outline-empty";
    this.empty.textContent = "No sections, slides or questions yet.";
    this.empty.hidden = true;
    container.replaceChildren(this.list, this.empty);
    this.press = new PressGate(this.list);
    this.list.addEventListener("keydown", (e) => this.key(e));
    this.list.addEventListener("click", (e) => {
      const index = this.indexOf(e.target);
      if (index !== null) void this.choose(index);
    });
    this.list.addEventListener("dragstart", (e) => {
      const index = this.indexOf(e.target);
      if (index === null || !e.dataTransfer) return;
      this.dragged = index;
      e.dataTransfer.effectAllowed = "move";
      e.dataTransfer.setData("text/plain", this.outline?.entries[index]?.title ?? "");
    });
    this.list.addEventListener("dragover", (e) => {
      const at = this.dropAt(e);
      this.mark(at);
      if (at !== null && this.dragged !== null && this.outline
        && dropTarget(this.outline.entries, this.dragged, at) !== null) {
        e.preventDefault();
        if (e.dataTransfer) e.dataTransfer.dropEffect = "move";
      }
    });
    this.list.addEventListener("dragleave", (e) => {
      if (!this.list.contains(e.relatedTarget as Node | null)) this.mark(null);
    });
    this.list.addEventListener("drop", (e) => {
      e.preventDefault();
      const at = this.dropAt(e);
      const dragged = this.dragged;
      this.mark(null);
      if (at !== null && dragged !== null) void this.move(dragged, at);
    });
    this.list.addEventListener("dragend", () => {
      this.dragged = null;
      this.mark(null);
    });
    this.stops.push(session.subscribe((change) => {
      if (change.kind === "layout") this.schedule();
      if (change.kind === "selection" || change.kind === "layout") this.follow();
    }));
    this.schedule();
  }

  /** The entries shown, for tests and the window. */
  get entries(): readonly OutlineEntry[] {
    return this.outline?.entries ?? [];
  }

  dispose(): void {
    this.disposed = true;
    if (this.timer !== null) clearTimeout(this.timer);
    this.press.cancel();
    for (const stop of this.stops.splice(0)) stop();
  }

  /** Reads the outline again once layouts pause. */
  private schedule(): void {
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = setTimeout(() => {
      this.timer = null;
      void this.refresh();
    }, SETTLE);
  }

  /** Reads the outline of the pages laid out last. */
  async refresh(): Promise<void> {
    let outline: Outline | null;
    try {
      outline = await this.calls.outline();
    } catch (e) {
      // Pages of an earlier revision: the next layout reads it again.
      void e;
      return;
    }
    if (this.disposed) return;
    this.stale(outline);
  }

  /**
   * The list is not of the pages shown (being laid out again, or with
   * hidden content shown): dimmed until an outline of them comes, or
   * shown at once where one has. An entry pressed is chosen from the list
   * it was pressed in, so both wait for its click (#1880).
   */
  private stale(fresh: Outline | null): void {
    this.press.run(() => {
      this.list.classList.toggle("stale", fresh === null);
      if (!fresh) return;
      this.outline = fresh;
      this.render();
      this.follow();
    });
  }

  private render(): void {
    const entries = this.entries;
    this.empty.hidden = entries.length > 0;
    // The focus stays on its entry, wherever a move or an edit put it: the
    // entry moved last, else the one focused, found by what it is.
    const hadFocus = this.list.contains(document.activeElement);
    const was = this.moved ?? this.shown[this.focused];
    this.moved = null;
    const same = was ? entries.findIndex((e) => e.name === was.name && e.depth === was.depth && e.title === was.title) : -1;
    if (same >= 0) this.focused = same;
    this.focused = Math.min(this.focused, Math.max(0, entries.length - 1));
    this.shown = entries;
    this.list.replaceChildren(...entries.map((entry, index) => {
      const item = document.createElement("li");
      item.setAttribute("role", "treeitem");
      item.setAttribute("aria-level", String(entry.depth + 1));
      item.dataset.index = String(index);
      item.dataset.kind = entry.kind;
      item.className = `outline-entry ${entry.kind}`;
      item.style.setProperty("--depth", String(entry.depth));
      item.tabIndex = index === this.focused ? 0 : -1;
      item.draggable = true;
      if (entry.number) {
        const number = document.createElement("span");
        number.className = "number";
        number.textContent = entry.number;
        item.append(number);
      }
      const title = document.createElement("span");
      title.className = "title";
      title.textContent = entry.title || kindName(entry);
      item.append(title);
      item.title = [entry.number, entry.title || kindName(entry)].filter(Boolean).join(" ");
      return item;
    }));
    if (hadFocus) this.items()[this.focused]?.focus();
    this.showCurrent();
  }

  /** Marks the entry the caret is in. */
  private follow(): void {
    const caret = this.session.view().caret;
    const found = caret ? entryAt(this.entries, caret.page, caret.y) : null;
    if (found === this.current) return;
    this.current = found;
    this.showCurrent();
  }

  private showCurrent(): void {
    for (const item of this.items()) {
      const on = Number(item.dataset.index) === this.current;
      item.classList.toggle("current", on);
      if (on) {
        item.setAttribute("aria-current", "location");
        // Kept in view, without moving the focus or the window.
        const box = item.getBoundingClientRect();
        const view = this.container.getBoundingClientRect();
        if (box.top < view.top || box.bottom > view.bottom) item.scrollIntoView({ block: "nearest" });
      } else item.removeAttribute("aria-current");
    }
  }

  private items(): HTMLElement[] {
    return [...this.list.querySelectorAll<HTMLElement>("[role=treeitem]")];
  }

  private indexOf(target: EventTarget | null): number | null {
    const item = (target as Element | null)?.closest?.("[role=treeitem]") as HTMLElement | null;
    return item ? Number(item.dataset.index) : null;
  }

  /** Goes to an entry: the caret at its start, its page in view. */
  private async choose(index: number): Promise<void> {
    this.setFocus(index, false);
    const shown = this.outline;
    if (!shown) return;
    try {
      // Where the pages laid out now draw it: the entries the list shows
      // may be of pages laid out before an edit, or without what Show
      // hidden adds.
      const fresh = await this.calls.outline();
      if (!fresh || !sameEntries(fresh.entries, shown.entries)) {
        this.stale(fresh);
        throw new Error(fresh
          ? "The outline changed: choose the entry again."
          : "The outline is of other pages: it follows once they are laid out again, and not while Show hidden is on.");
      }
      const at = fresh.entries[index]?.at;
      if (!at) return;
      await this.go(at.page, at.x, at.y);
    } catch (e) {
      this.onError(e);
    }
  }

  private setFocus(index: number, focus = true): void {
    const items = this.items();
    if (items.length === 0) return;
    this.focused = Math.max(0, Math.min(index, items.length - 1));
    items.forEach((item, i) => { item.tabIndex = i === this.focused ? 0 : -1; });
    if (focus) items[this.focused]!.focus();
  }

  private key(e: KeyboardEvent): void {
    const index = this.indexOf(e.target);
    if (index === null) return;
    const last = this.entries.length - 1;
    if (e.altKey && (e.key === "ArrowUp" || e.key === "ArrowDown")) {
      e.preventDefault();
      void this.step(index, e.key === "ArrowUp" ? -1 : 1);
      return;
    }
    if (e.altKey || e.ctrlKey || e.metaKey) return;
    const to = e.key === "ArrowDown" ? index + 1 : e.key === "ArrowUp" ? index - 1
      : e.key === "Home" ? 0 : e.key === "End" ? last : null;
    if (to !== null) {
      e.preventDefault();
      this.setFocus(to);
    } else if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      void this.choose(index);
    }
  }

  /** Moves an entry past the sibling before or after it (Alt+Up, Alt+Down). */
  private async step(index: number, by: -1 | 1): Promise<void> {
    const entries = this.entries;
    const moved = entries[index];
    if (!moved) return;
    const siblings = entries.map((e, i) => [e, i] as const).filter(([e]) => e.parent === moved.parent).map(([, i]) => i);
    const other = siblings[siblings.indexOf(index) + by];
    if (other === undefined) return;
    await this.move(index, { index: other, after: by > 0 });
  }

  /** Moves an entry's block where a drop puts it, as one undo step. */
  private async move(dragged: number, at: DropAt): Promise<void> {
    const outline = this.outline;
    if (!outline) return;
    const target = dropTarget(outline.entries, dragged, at);
    const title = outline.entries[dragged]?.title ?? "";
    if (target === null) return;
    let changed = false;
    const event = await this.session.editFrom("Move block", async () => {
      // The outline of the pages laid out now, whose elements the drop
      // names: the same entries where the sources have not changed.
      const fresh = await this.calls.outline();
      const now = fresh && sameEntries(fresh.entries, outline.entries) ? dropTarget(fresh.entries, dragged, at) : null;
      if (!fresh || now === null) {
        changed = true;
        return null;
      }
      const made = await this.calls.outlineDrop(fresh.token, fresh.entries[dragged]!.element, now);
      return made as { path: string; ops: never[] } | null;
    });
    if (event) {
      this.moved = outline.entries[dragged] ?? null;
      return;
    }
    this.onError(new Error(changed
      ? `"${title}" was not moved: the document changed. Try again.`
      : `"${title}" cannot move there: it is not written next to it in source.`));
  }

  /** Where a pointer over the list would drop: before or after the entry under it. */
  private dropAt(e: DragEvent): DropAt | null {
    const index = this.indexOf(e.target);
    if (index === null) return null;
    const item = this.items()[index];
    if (!item) return null;
    const box = item.getBoundingClientRect();
    return { index, after: e.clientY > box.top + box.height / 2 };
  }

  private mark(at: DropAt | null): void {
    for (const item of this.items()) {
      const on = at !== null && Number(item.dataset.index) === at.index;
      item.classList.toggle("drop-before", on && !at.after);
      item.classList.toggle("drop-after", on && at.after);
    }
  }
}

/** Whether two outlines list the same entries, as a drop reads them. */
function sameEntries(a: readonly OutlineEntry[], b: readonly OutlineEntry[]): boolean {
  return a.length === b.length && a.every((e, i) => {
    const o = b[i]!;
    return e.element === o.element && e.parent === o.parent && e.next === o.next
      && e.name === o.name && e.depth === o.depth && e.title === o.title && e.number === o.number;
  });
}

function kindName(entry: OutlineEntry): string {
  return entry.kind === "slide" ? "Slide" : entry.kind === "section" ? "Section" : entry.name.split(".").pop() ?? entry.name;
}
