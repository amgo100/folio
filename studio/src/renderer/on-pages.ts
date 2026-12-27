// What the formulas and drawings edited on the pages share: listeners that
// see the editor's events before it does, and the place on the pages under
// the pointer.

import type { FolioEditorElement } from "@folio/editor/element";
import type { FolioPageElement } from "@folio/viewer/element";

/** A point of a page, in points from its top left corner. */
export interface PagePlace { page: number; x: number; y: number }

/** Listens to events of `editor` before it takes them; `stops` gets the call that ends it. */
export function capture<K extends keyof HTMLElementEventMap>(
  editor: HTMLElement, stops: (() => void)[], type: K, listener: (e: HTMLElementEventMap[K]) => void,
): void {
  editor.addEventListener(type, listener, { capture: true });
  stops.push(() => editor.removeEventListener(type, listener, { capture: true }));
}

/** The pages `editor` shows, in order. */
export function pagesOf(editor: FolioEditorElement): FolioPageElement[] {
  return [...editor.shadowRoot?.querySelectorAll("folio-page") ?? []] as FolioPageElement[];
}

/** The page and point of `editor`'s pages under a pointer event, or null. */
export function placeAt(editor: FolioEditorElement, e: MouseEvent): PagePlace | null {
  const pages = pagesOf(editor);
  const path = e.composedPath();
  const page = pages.findIndex((p) => path.includes(p));
  const at = page < 0 ? null : pages[page]!.pointAt(e.clientX, e.clientY);
  return at ? { page, x: at.x, y: at.y } : null;
}
