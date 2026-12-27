// What Folio Studio's window shows, read for tests and the developer tools
// (`window.folioStudio.state()`).

import type { FolioEditorElement } from "@folio/editor/element";
import type { Contributions, SourceAt } from "@folio/panels";
import type { FolioPageElement } from "@folio/viewer/element";

import type { Exported } from "../core/studio-core.ts";
import { element } from "./dom.ts";
import type { ExportDialog } from "./export.ts";
import type { View } from "./view-modes.ts";
import type { Views } from "./views.ts";
import type { StudioWindow } from "./window.ts";

/** Counts the paints of each page of an editor, from its first. */
export class PaintLog {
  // The last paint of each page element, for `state`.
  private readonly painted = new WeakMap<Element, { exact: boolean; holes: boolean; paints: number }>();
  private readonly editor: FolioEditorElement;

  constructor(editor: FolioEditorElement) {
    this.editor = editor;
    // Each page's paints are counted from its first, for `state`.
    const watch = (node: Node) => {
      const pages = node instanceof Element
        ? [...(node.matches("folio-page") ? [node] : []), ...node.querySelectorAll("folio-page")] : [];
      for (const page of pages) {
        if (this.painted.has(page)) continue;
        this.painted.set(page, { exact: false, holes: true, paints: 0 });
        page.addEventListener("folio-painted", (e) => {
          const d = (e as CustomEvent<{ exact: boolean; holes: boolean }>).detail;
          const paints = this.painted.get(page)!.paints + 1;
          this.painted.set(page, { exact: d.exact, holes: d.holes, paints });
        });
      }
    };
    const root = this.editor.shadowRoot;
    if (root) {
      new MutationObserver((records) => {
        for (const record of records) record.addedNodes.forEach(watch);
      }).observe(root, { childList: true, subtree: true });
      root.childNodes.forEach(watch);
    }
  }

  /** Page 1 as drawn: whether its last paint was exact, and how many of its pixels are dark. */
  first(): { exact: boolean; dark: number; width: number; paints: number } | null {
    const page = this.editor.shadowRoot?.querySelector("folio-page");
    const canvas = page?.shadowRoot?.querySelector("canvas");
    if (!page || !canvas) return null;
    const context = canvas.getContext("2d");
    let dark = 0;
    if (context && canvas.width > 0 && canvas.height > 0) {
      const data = context.getImageData(0, 0, canvas.width, canvas.height).data;
      for (let i = 0; i < data.length; i += 4) if (data[i]! < 128 && data[i + 3]! > 128) dark++;
    }
    const painted = this.painted.get(page) ?? { exact: false, holes: true, paints: 0 };
    return { exact: painted.exact && !painted.holes, dark, width: canvas.width, paints: painted.paints };
  }
}

/** What the window shows. */
export interface WindowState {
  epoch: number; revision: number; laidOut: boolean; pages: number; modified: string[];
  text: string | null; source: string | null; diagnostics: number; status: string;
  pageOne: { exact: boolean; dark: number; width: number; paints: number } | null;
  inspector: string;
  styled: { name: string; formatting: string; rules: number } | null; masters: number;
  stepEditor: { slides: number; error: string | null } | null;
  squiggles: number; overlaid: number; misspellings: string[]; suggestions: string[] | null;
  comments: { text: string; resolved: boolean }[]; highlights: number;
  definitions: { name: string; params: string | null; expr: string; value: string | null }[];
  edited: SourceAt["jump"] | null;
  mirror: { page: number; text: string; html: string } | null;
  palette: string[] | null;
  settings: { lang: string; variants: string[]; groups: string[]; error: string } | null;
  touches: { kind: string; path: string | null; detail: string | null }[];
  exported: Exported | null;
  exportDialog: ReturnType<ExportDialog["state"]>;
  views: ReturnType<Views["state"]>;
  view: View; outline: { paragraphs: number; styles: string[] } | null;
  compare: { variant: string | null; laidOut: boolean; pages: number; text: string | null } | null;
  /** The caret's place in its source. */
  caret: { path: string; offset: number } | null;
  /** What the project's components add to the window (#1563). */
  contributions: Contributions | null;
}

/** Reads what the window shows. */
export function windowState(w: StudioWindow, paints: PaintLog): WindowState {
  const session = w.session;
  const entry = w.info?.entry ?? null;
  return {
    epoch: w.epoch,
    revision: w.revision,
    laidOut: session?.laidOut ?? false,
    pages: session?.view().lists.length ?? 0,
    modified: w.modified(),
    text: entry && session ? session.text(entry) : null,
    source: w.sourceView.pane.editor?.state.sliceDoc() ?? null,
    diagnostics: w.panels?.diagnostics.items.length ?? 0,
    status: element("status").textContent ?? "",
    pageOne: paints.first(),
    inspector: [...element("inspector").shadowRoot?.children ?? []]
      .filter((e) => e.localName !== "style").map((e) => e.textContent ?? "").join("").trim(),
    styled: w.styleEditor?.element ? { name: w.styleEditor.element.name,
      formatting: w.styleEditor.element.formatting.kind, rules: w.styleEditor.element.rules.length } : null,
    stepEditor: w.stepEditor ? { slides: w.stepEditor.slides.length, error: w.stepEditor.error } : null,
    masters: (w.masterEditor?.masters?.pages.length ?? 0) + (w.masterEditor?.masters?.slides.length ?? 0),
    edited: w.sourceView.edited,
    mirror: w.mirror?.nodes ? { page: w.mirror.page, text: w.mirror.text(),
      html: element("mirror").shadowRoot?.innerHTML ?? "" } : null,
    palette: w.palette.open ? w.palette.titles : null,
    settings: w.settings.state(),
    touches: w.touches.touches.map((t) => ({ ...t })),
    exported: w.exported,
    exportDialog: w.exporter.state(),
    views: w.views.state(),
    view: w.view,
    outline: w.outline?.outline ? { paragraphs: w.outline.outline.paragraphs.length,
      styles: w.outline.outline.styles.map((s) => s.name) } : null,
    compare: w.compare ? { variant: w.compare.variant, laidOut: w.compare.session.laidOut,
      pages: w.compare.session.view().lists.length, text: entry ? w.compare.session.text(entry) : null } : null,
    squiggles: w.spelling?.squiggles ?? 0,
    overlaid: [...w.editor.shadowRoot?.querySelectorAll("folio-page") ?? []]
      .filter((p) => (p as FolioPageElement).overlay !== null).length,
    misspellings: w.spelling?.misspellings.map((m) => m.word) ?? [],
    suggestions: w.spelling?.offered?.suggestions ?? null,
    comments: w.comments?.panel.comments.map((c) => ({ text: c.text, resolved: c.resolved })) ?? [],
    definitions: w.definitions?.definitions.map((d) => ({ name: d.name, params: d.params, expr: d.expr,
      value: d.value })) ?? [],
    highlights: w.comments?.highlights ?? 0,
    caret: session?.focus ? { path: session.focus.path, offset: session.focus.offset } : null,
    contributions: w.contributions?.model.current ?? null,
  };
}
