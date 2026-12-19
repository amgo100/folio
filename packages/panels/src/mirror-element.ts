// `<folio-page-mirror>`: the accessible mirror of the page view (`PageMirror`,
// SPEC §12.4, #158) as a document that screen readers read: headings at
// their levels, paragraphs, lists, tables with header cells, figures and
// formulas by their descriptions, in reading order. It shows the mirror;
// a host that draws the page itself hides it from sight and keeps it for
// assistive technology (the `visually-hidden` attribute does both), and
// names the page it mirrors through `aria-label`.

import { el, PanelElement } from "./element.ts";
import type { MirrorNode, PageMirror } from "./mirror.ts";

const STYLE = `
:host([visually-hidden]) { position: absolute !important; width: 1px; height: 1px; overflow: hidden;
  clip-path: inset(50%); white-space: nowrap; }
.error { color: var(--folio-panel-error, #cf222e); }
.formula { font-style: italic; }
`;

/** The element a node of the mirror is drawn as. */
function draw(node: MirrorNode): HTMLElement {
  const children = () => node.children.map(draw);
  switch (node.role) {
    case "heading": {
      const level = Math.min(Math.max(node.level ?? 1, 1), 6);
      return el(`h${level}` as "h1", undefined, node.text);
    }
    case "title": {
      const title = el("p", "title", node.text);
      title.setAttribute("role", "heading");
      title.setAttribute("aria-level", "1");
      return title;
    }
    case "section": {
      const section = el("section");
      if (node.text) section.append(el("p", undefined, node.text));
      section.append(...children());
      return section;
    }
    case "list": {
      const list = el(node.kind === "numbered" ? "ol" : "ul");
      if (node.kind === "numbered") list.style.listStyle = "none";
      list.append(...children());
      return list;
    }
    case "item": {
      const item = el("li");
      // The marker as the page shows it, where it is a number or a term.
      if (node.text && !/^[•◦▪‣–-]$/u.test(node.text)) item.append(`${node.text} `);
      item.append(...children());
      return item;
    }
    case "table": {
      const table = el("table");
      table.append(...children());
      return table;
    }
    case "row": {
      const row = el("tr");
      row.append(...children());
      return row;
    }
    case "header-cell":
    case "cell": {
      const cell = el(node.role === "cell" ? "td" : "th");
      if (node.text) cell.append(node.text);
      cell.append(...children());
      return cell;
    }
    case "figure": {
      const figure = el("figure");
      const image = el("span", undefined);
      image.setAttribute("role", "img");
      image.setAttribute("aria-label", node.text || "figure without a description");
      figure.append(image, ...children());
      return figure;
    }
    case "formula": {
      const formula = el("p", "formula", node.text);
      formula.setAttribute("role", "math");
      formula.setAttribute("aria-label", node.text);
      return formula;
    }
    case "code": {
      const code = el("pre", undefined, node.text);
      return code;
    }
    case "note": {
      // A note, not a landmark: a page's footnotes are no region of the window.
      const note = el("div");
      note.setAttribute("role", "note");
      if (node.text) note.append(el("p", undefined, node.text));
      note.append(...children());
      return note;
    }
    case "caption":
    case "label":
    case "paragraph": {
      const paragraph = el("p", undefined, node.text);
      paragraph.append(...children());
      return paragraph;
    }
    default: {
      const group = el("div");
      if (node.text) group.append(el("p", undefined, node.text));
      group.append(...children());
      return group;
    }
  }
}

/** `<folio-page-mirror>`: what the page shows, as a document. */
export class FolioPageMirrorElement extends PanelElement<PageMirror> {
  /** Says politely what the caret moves into (#164), apart from the document, so it is not drawn again. */
  private readonly live = el("div", "live");
  private hearing: { model: PageMirror; stop: () => void } | null = null;

  constructor() {
    super(STYLE);
    this.live.setAttribute("role", "status");
    this.live.setAttribute("aria-live", "polite");
    this.live.setAttribute("aria-atomic", "true");
    this.live.setAttribute("part", "live");
    this.root.append(this.live);
  }

  override disconnectedCallback(): void {
    super.disconnectedCallback();
    this.hearing?.stop();
    this.hearing = null;
  }

  protected render(model: PageMirror, body: HTMLElement): void {
    if (this.hearing?.model !== model) {
      this.hearing?.stop();
      this.hearing = { model, stop: model.announcements((text) => { this.live.textContent = text; }) };
    }
    if (model.error) body.append(el("p", "error", model.error));
    body.append(...(model.nodes ?? []).map(draw));
  }
}

/** Registers `<folio-page-mirror>`, once. */
export function definePageMirror(): void {
  if (!customElements.get("folio-page-mirror")) customElements.define("folio-page-mirror", FolioPageMirrorElement);
}
