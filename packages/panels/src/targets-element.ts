// The target views as web components, themed as the other panels are
// (`element.ts`):
//
//   <folio-docx-outline>   DocxOutlineView: each paragraph of the Word
//                          document with the Word style it receives; a
//                          click reveals where the paragraph is written
//
// Each paragraph row has the `part` name `paragraph` and its style's name
// the part `style`; the summary of styles has the part `styles`.

import { el, PanelElement } from "./element.ts";
import type { DocxOutlineView } from "./targets.ts";

const STYLE = `
.styles { display: flex; flex-wrap: wrap; gap: 2px var(--folio-panel-gap, 6px); padding: 2px 0 6px; }
.chip { border: 1px solid var(--folio-panel-border, rgba(0,0,0,0.15)); border-radius: 3px; padding: 0 4px; }
.chip.reused { border-style: dashed; }
.para { display: grid; grid-template-columns: minmax(7em, max-content) 1fr; gap: var(--folio-panel-gap, 6px);
  padding: 1px 0; cursor: pointer; border: none; background: none; font: inherit; color: inherit; text-align: start;
  width: 100%; }
.para:hover, .para:focus-visible { background: var(--folio-panel-hover, rgba(0,0,0,0.05)); }
.para .style { color: var(--folio-panel-muted, #57606a); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.para .text { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.para.empty .text { color: var(--folio-panel-muted, #57606a); font-style: italic; }
.error { color: var(--folio-panel-error, #cf222e); padding: 2px 0; }
`;

/** `<folio-docx-outline>`: the Word document's paragraphs with their styles. */
export class FolioDocxOutlineElement extends PanelElement<DocxOutlineView> {
  constructor() {
    super(STYLE);
  }

  protected render(model: DocxOutlineView, body: HTMLElement): void {
    if (model.error) body.append(el("div", "error", model.error));
    const outline = model.outline;
    if (!outline) return;
    const styles = el("div", "styles");
    styles.setAttribute("part", "styles");
    for (const { style, paragraphs } of model.counts()) {
      const chip = el("span", style.reused ? "chip reused" : "chip", `${style.name} ×${paragraphs}`);
      chip.title = style.reused ? `${style.name}: the Word template's style` : style.name;
      styles.append(chip);
    }
    body.append(styles);
    const list = el("div", "list");
    list.setAttribute("role", "list");
    for (const paragraph of outline.paragraphs) {
      const empty = paragraph.text.trim() === "";
      const row = el("button", empty ? "para empty" : "para");
      row.type = "button";
      row.setAttribute("part", "paragraph");
      row.setAttribute("role", "listitem");
      row.disabled = paragraph.source === null;
      const name = model.styleName(paragraph.style);
      const style = el("span", "style", name);
      style.setAttribute("part", "style");
      const text = el("span", "text", empty ? "(empty)" : paragraph.text);
      text.style.paddingInlineStart = `${paragraph.depth * 1.2}em`;
      row.append(style, text);
      row.setAttribute("aria-label", `${name}: ${empty ? "empty paragraph" : paragraph.text}`);
      row.addEventListener("click", () => model.reveal(paragraph));
      list.append(row);
    }
    body.append(list);
  }
}

/** Registers `<folio-docx-outline>`, once. */
export function defineTargetViews(): void {
  if (!customElements.get("folio-docx-outline")) customElements.define("folio-docx-outline", FolioDocxOutlineElement);
}
