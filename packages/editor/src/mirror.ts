// The accessible mirror of the page view (SPEC §12.4, #164): the pages
// are canvases, so a screen reader reads them from a copy of their text
// in the DOM, made from the semantic structure the core reads of each
// page (`Layout.mirror`): headings with their level, paragraphs, list
// items, captions, notes, code, table cells, figures by their alt text
// and formulas by their reading, page by page. It is drawn out of sight,
// as screen readers read clipped text, and a live region says what the
// caret has moved into: the node it is in, by its role and text, each
// time it enters another one.

import type { MirrorNode } from "./core.ts";

/** Out of sight, still read. */
export const VISUALLY_HIDDEN = "position: absolute; width: 1px; height: 1px; margin: -1px; padding: 0; "
  + "overflow: hidden; clip: rect(0 0 0 0); clip-path: inset(50%); white-space: nowrap; border: 0;";

/** What a screen reader hears of a node when the caret enters it. */
export function announcement(node: MirrorNode): string {
  const what = {
    title: "Title",
    heading: `Heading level ${node.level ?? 1}`,
    paragraph: "",
    listitem: "List item",
    caption: "Caption",
    note: "Note",
    code: "Code",
    columnheader: "Column header",
    cell: "Cell",
    figure: "Figure",
    formula: "Formula",
    text: "",
  }[node.role];
  return what ? `${what}: ${node.text}` : node.text;
}

/**
 * The node the caret at `offset` of `path` is in: the one whose element's
 * bytes hold it most tightly, on the caret's page where it has one.
 */
export function nodeAt(pages: (MirrorNode[] | null)[], page: number | null, path: string, offset: number):
  { page: number; index: number; node: MirrorNode } | null {
  let best: { page: number; index: number; node: MirrorNode } | null = null;
  const size = (n: MirrorNode) => n.place!.end - n.place!.start;
  pages.forEach((nodes, p) => {
    nodes?.forEach((node, index) => {
      const at = node.place;
      if (!at || at.path !== path || offset < at.start || offset > at.end) return;
      const better = !best
        || (best.page !== page && p === page)
        || ((best.page === page) === (p === page) && size(node) < size(best.node));
      if (better) best = { page: p, index, node };
    });
  });
  return best;
}

function element(node: MirrorNode, id: string): HTMLElement {
  let el: HTMLElement;
  switch (node.role) {
    case "title":
      el = document.createElement("h1");
      break;
    case "heading": {
      const level = Math.min(6, Math.max(1, node.level ?? 1));
      el = document.createElement(`h${level}`);
      break;
    }
    case "listitem":
      el = document.createElement("div");
      el.setAttribute("role", "listitem");
      el.setAttribute("aria-level", String(node.level ?? 1));
      break;
    case "figure":
      el = document.createElement("div");
      el.setAttribute("role", "img");
      el.setAttribute("aria-label", node.text || "Figure without a description");
      break;
    case "formula":
      el = document.createElement("div");
      el.setAttribute("role", "math");
      el.setAttribute("aria-label", node.text);
      break;
    case "code":
      el = document.createElement("pre");
      break;
    case "columnheader":
    case "cell":
      // A cell read in reading order, as its role says; the table's grid
      // is the page's, not the mirror's.
      el = document.createElement("div");
      el.setAttribute("aria-roledescription", node.role === "cell" ? "cell" : "column header");
      break;
    case "caption":
    case "note":
    case "paragraph":
    case "text":
    default:
      el = document.createElement("p");
  }
  if (node.role !== "figure" && node.role !== "formula") el.textContent = node.text;
  el.id = id;
  if (node.place) {
    el.dataset.path = node.place.path;
    el.dataset.start = String(node.place.start);
    el.dataset.end = String(node.place.end);
  }
  return el;
}

/** The mirror's DOM in an editor's shadow root: the pages' text and the caret's live region. */
export class PageMirror {
  /** The pages' text, page by page. */
  readonly document: HTMLDivElement;
  /** Says what the caret moved into. */
  readonly live: HTMLDivElement;
  private shown: (MirrorNode[] | null)[] | null = null;
  private said: { page: number; index: number } | null = null;

  constructor() {
    this.document = document.createElement("div");
    this.document.setAttribute("role", "document");
    this.document.setAttribute("aria-label", "Pages as text");
    this.document.setAttribute("part", "mirror");
    this.document.setAttribute("style", VISUALLY_HIDDEN);
    this.live = document.createElement("div");
    this.live.setAttribute("role", "status");
    this.live.setAttribute("aria-live", "polite");
    this.live.setAttribute("aria-atomic", "true");
    this.live.setAttribute("style", VISUALLY_HIDDEN);
  }

  /** Reads nothing: the editor shows no pages. */
  clear(): void {
    this.shown = null;
    this.said = null;
    this.document.replaceChildren();
    this.live.textContent = "";
  }

  /** Shows the pages' mirror, if it changed, and says the node the caret entered. */
  update(pages: (MirrorNode[] | null)[], caret: { page: number | null; path: string; offset: number } | null): void {
    if (pages !== this.shown) {
      this.shown = pages;
      this.document.replaceChildren(...pages.map((nodes, p) => {
        const section = document.createElement("section");
        section.setAttribute("aria-label", `Page ${p + 1}`);
        let list: HTMLElement | null = null;
        (nodes ?? []).forEach((node, i) => {
          const el = element(node, `folio-mirror-${p}-${i}`);
          if (node.role === "listitem") {
            if (!list) {
              list = document.createElement("div");
              list.setAttribute("role", "list");
              section.append(list);
            }
            list.append(el);
          } else {
            list = null;
            section.append(el);
          }
        });
        return section;
      }));
      // A new layout: the caret's node is said again only when it moves.
    }
    const found = caret ? nodeAt(pages, caret.page, caret.path, caret.offset) : null;
    const key = found && { page: found.page, index: found.index };
    const same = key && this.said && key.page === this.said.page && key.index === this.said.index;
    // A caret in no node, as past the end of text typed since the last
    // layout, keeps the node said, so it is not said again on the next.
    if (!found || same) return;
    const sameText = this.said && pages[this.said.page]?.[this.said.index]?.text === found.node.text;
    this.said = key;
    if (!sameText) this.live.textContent = announcement(found.node);
  }
}
