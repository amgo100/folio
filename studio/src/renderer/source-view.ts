// The source pane and the ways into it (SPEC §12.4, #157): *Edit source*
// from the caret or from the pages' menu, and the log of every touch of
// source (#160).

import type { FolioEditorElement } from "@folio/editor/element";
import type { SourceAt } from "@folio/panels";
import type { FolioSourcePaneElement } from "@folio/panels/element";
import { onUserEdit } from "@folio/panels/source";

import { element } from "./dom.ts";
import type { Frame } from "./frame.ts";
import type { WindowHost } from "./host.ts";
import { type PagePlace, placeAt } from "./on-pages.ts";
import { showTouches } from "./status.ts";
import { TouchLog } from "./touches.ts";

/** What the source pane sees of the window. */
export interface SourceHost extends WindowHost {
  readonly editor: FolioEditorElement;
  readonly frame: Frame;
  /** A file's buffer was opened. */
  opened(path: string): void;
}

/** The source pane, the pages' menu and the touch log. */
export class SourceView {
  readonly pane = element<FolioSourcePaneElement>("source");
  /** Every touch of source (#160): the source pane, *Edit source* and fields written as source. */
  readonly touches = new TouchLog();
  /** Where the last *Edit source* went. */
  edited: SourceAt["jump"] | null = null;
  // The point of a page the page menu was opened at.
  private menuAt: PagePlace | null = null;
  private readonly host: SourceHost;

  constructor(host: SourceHost) {
    this.host = host;
    // What a person types in the source pane is a touch of source.
    this.pane.extensions = onUserEdit(() => this.touches.record({ kind: "source-pane", path: this.pane.path,
      detail: null }));
    element("inspector").addEventListener("folio-source-field", (e) => {
      const detail = (e as CustomEvent<{ field: string; value: string }>).detail;
      this.touches.pause();
      this.touches.record({ kind: "source-field", path: this.host.panels?.inspector.path ?? null,
        detail: `${detail.field}: ${detail.value}` });
    });
    // Leaving the pane ends a run of typing there.
    this.pane.addEventListener("focusout", () => this.touches.pause());
    this.touches.subscribe(() => showTouches(this.touches));
    // The pages' own menu: *Edit source* at the point right-clicked.
    host.editor.addEventListener("contextmenu", (e) => this.pageMenu(e));
    element("edit-source").addEventListener("click", () => {
      const at = this.menuAt;
      this.closeMenu();
      if (at) void this.editSource(at.page, at.x, at.y);
    });
    document.addEventListener("pointerdown", (e) => {
      if (!element("page-menu").contains(e.target as Node)) this.closeMenu();
    });
    document.addEventListener("keydown", (e) => { if (e.key === "Escape") this.closeMenu(); });
    element("schema-close").addEventListener("click", () => element<HTMLDialogElement>("schema").close());
  }

  /** Shows a file in the source pane. */
  async open(path: string): Promise<void> {
    element("source-path").textContent = path;
    element("source-path").title = path;
    this.host.opened(path);
    await this.pane.open(path);
  }

  /**
   * *Edit source* (SPEC §12.4): opens the source pane where what page
   * `page` shows at `x`, `y` (points) is written, or the call, loop or
   * definition that made it. Resolves with whether there was a source.
   */
  async editSource(page: number, x: number, y: number): Promise<boolean> {
    const panels = this.host.panels;
    if (!panels) return false;
    const found = await panels.editSource(page, x, y);
    this.edited = found?.jump ?? null;
    if (found) {
      this.host.frame.select("dock", "source");
      this.touches.record({ kind: "edit-source", path: found.jump.path,
        detail: `${found.class} content, byte ${found.jump.range.start}` });
    }
    if (!found) this.host.status("Nothing written in a source is drawn there.");
    return found !== null;
  }

  async editSourceAtCaret(): Promise<boolean> {
    const caret = this.host.session?.view().caret;
    if (!caret) {
      this.host.status("Put the caret in the pages first.");
      return false;
    }
    return this.editSource(caret.page, caret.x + 0.5, caret.y + caret.height / 2);
  }

  /** Offers *Edit source* for the point of a page that was right-clicked. */
  private pageMenu(e: MouseEvent): void {
    const at = placeAt(this.host.editor, e);
    if (!at || !this.host.panels) return;
    e.preventDefault();
    const menu = element("page-menu");
    menu.style.left = `${e.clientX}px`;
    menu.style.top = `${e.clientY}px`;
    menu.hidden = false;
    this.menuAt = at;
    element<HTMLButtonElement>("edit-source").focus();
  }

  private closeMenu(): void {
    element("page-menu").hidden = true;
    this.menuAt = null;
  }

  /** Shows an element's schema page, where go-to-definition found no file that declares it. */
  showSchema(name: string, text: string | null): void {
    element("schema-name").textContent = name;
    element("schema-text").textContent = text ?? "No schema page is written for this element.";
    const dialog = element<HTMLDialogElement>("schema");
    if (!dialog.open) dialog.showModal();
  }
}
