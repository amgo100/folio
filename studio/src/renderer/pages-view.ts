// The pages in the centre of the window: their zoom, the editors sized to
// it, the page in view, and going to a place on them.

import type { ContributionsModel, PageMirror, SummaryRow } from "@folio/panels";
import type { FolioEditorElement } from "@folio/editor/element";

import type { ComparePane } from "./compare.ts";
import { element } from "./dom.ts";
import type { WindowHost } from "./host.ts";
import { pageInView, type Views } from "./views.ts";

/** CSS pixels per point at 100%. */
const PX_PER_PT = 96 / 72;
const ZOOMS = [0.25, 0.33, 0.5, 0.67, 0.75, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2, 2.5, 3, 4];

/** What the pages' view sees of the window. */
export interface PagesHost extends WindowHost {
  readonly editor: FolioEditorElement;
  readonly compareEditor: FolioEditorElement;
  readonly compare: ComparePane | null;
  readonly views: Views;
  readonly mirror: PageMirror | null;
  readonly contributions: { readonly model: ContributionsModel } | null;
}

/** The pages' zoom and place. */
export class PagesView {
  zoom = 1;
  private readonly host: PagesHost;

  constructor(host: PagesHost) {
    this.host = host;
    // The mirror follows the page in view.
    element("pages").addEventListener("scroll", () => this.follow(), { passive: true });
    host.editor.addEventListener("scroll", () => this.follow(), { passive: true });
  }

  setZoom(zoom: number): void {
    this.zoom = Math.min(4, Math.max(0.25, zoom));
    element("zoom").textContent = `${Math.round(this.zoom * 100)}%`;
    this.fit();
  }

  stepZoom(direction: 1 | -1): void {
    const at = ZOOMS.findIndex((z) => z >= this.zoom - 1e-6);
    const next = direction > 0 ? ZOOMS.find((z) => z > this.zoom + 1e-6) : ZOOMS[Math.max(0, at - 1)];
    this.setZoom(next ?? this.zoom);
  }

  /** Sizes the editor to the widest page at the zoom. */
  fit(): void {
    const lists = this.host.session?.view().lists ?? [];
    // Panes that scroll apart are wider by their own scroll bar, so it hides no page.
    const gutter = (e: HTMLElement) => (this.host.views.together ? 0 : e.offsetWidth - e.clientWidth);
    const widest = Math.max(595, ...lists.map((l) => l.width));
    this.host.editor.style.width = `${Math.round(widest * PX_PER_PT * this.zoom) + gutter(this.host.editor)}px`;
    const other = this.host.compare?.session.view().lists ?? [];
    this.host.compareEditor.style.width =
      `${Math.round(Math.max(595, ...other.map((l) => l.width)) * PX_PER_PT * this.zoom) + gutter(this.host.compareEditor)}px`;
    this.follow();
  }

  /** Mirrors the page that takes most of the view, as the view scrolls or the pages change. */
  private follow(): void {
    const mirror = this.host.mirror;
    const pages = [...this.host.editor.shadowRoot?.querySelectorAll("folio-page") ?? []];
    // The pages' scroller, or the editor's own where the compared panes scroll apart.
    const best = Math.max(0, pageInView(this.host.editor, this.host.views.together ? element("pages") : this.host.editor));
    element("page-place").textContent = pages.length > 0 ? `Page ${best + 1} of ${pages.length}` : "";
    if (!mirror) return;
    mirror.page = best;
    element("mirror").setAttribute("aria-label", `Text of page ${best + 1} of ${Math.max(pages.length, 1)}`);
  }

  /**
   * Puts the caret at a point of a page (an outline entry's start, in
   * points) and brings it into view, the editor focused.
   */
  async goTo(page: number, x: number, y: number): Promise<void> {
    const session = this.host.session;
    if (!session) return;
    await session.click(page, x + 1, y + 1);
    this.host.editor.revealPage(page);
    const caret = this.host.editor.caretRect();
    const view = element("pages");
    if (caret) {
      const box = view.getBoundingClientRect();
      view.scrollTop += caret.top - box.top - box.height / 3;
    }
    this.host.editor.focus();
  }

  /**
   * Leads the pages to a component's summary row (#1563): the caret at
   * the start of its instance, and the page that shows it in view.
   */
  async goToRow(row: SummaryRow): Promise<void> {
    const session = this.host.session;
    // The row where its instance stands now, read again if an edit came after it.
    const now = (await this.host.contributions?.model.locate(row)) ?? null;
    if (!now?.location || !session) return;
    const { path, bytes } = now.location;
    await session.select(path, bytes.start, bytes.start);
    const page = await this.host.client.pageOf(path, bytes.start, bytes.end);
    if (page !== null) this.host.editor.revealPage(page);
  }
}
