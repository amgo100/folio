// Components' Studio contributions (#1563) as web components, themed as
// the other panels are (`element.ts`), drawn the same way for every
// component:
//
//   <folio-status-item>    one status item: its word and its value in the
//                          build edited (`item="exam/total-marks"`)
//   <folio-summary-panel>  one summary panel: a table of the instances the
//                          build shows, a row a level deeper for each
//                          instance inside another, each row leading to
//                          where it is written (`panel="exam/questions"`)
//
// Both take a `ContributionsModel` as `model`. A summary row has the
// `part` name `row`, the status item's value the part `value`. Choosing a
// row dispatches `folio-summary-row` (bubbling, composed, cancelable) with
// the row as its detail; unless a host cancels it to lead there itself (to
// the pages), the model tells the views to reveal the row's source.

/** The event a summary row dispatches when chosen. */
export const SUMMARY_ROW_EVENT = "folio-summary-row";

import { el, PanelElement } from "./element.ts";
import type { ContributionsModel } from "./contributions.ts";
import type { ContributedStatus, SummaryPanel, SummaryRow } from "./core.ts";

/** A contribution's key: its component and name, `exam/questions`. */
export function contributionKey(item: { component: string; name: string }): string {
  return `${item.component}/${item.name}`;
}

const STATUS_STYLE = `
:host { display: inline-flex; }
.body { display: inline-flex; gap: 4px; align-items: baseline; padding: 0; white-space: nowrap; }
.value { font-variant-numeric: tabular-nums; font-weight: 600; }
`;

/** `<folio-status-item>`: a component's status item. */
export class FolioStatusItemElement extends PanelElement<ContributionsModel> {
  static get observedAttributes(): string[] { return ["item"]; }

  constructor() {
    super(STATUS_STYLE);
  }

  attributeChangedCallback(): void {
    this.draw();
  }

  /** The item it shows, as the model has it now. */
  get item(): ContributedStatus | null {
    const key = this.getAttribute("item");
    return this.model?.current.status.find((s) => contributionKey(s) === key) ?? null;
  }

  protected render(_model: ContributionsModel, body: HTMLElement): void {
    const item = this.item;
    this.hidden = item === null;
    if (!item) return;
    const value = el("span", "value", item.value ?? "–");
    value.setAttribute("part", "value");
    body.append(el("span", "label", `${item.label}:`), value);
    body.title = `${item.label}: ${item.value ?? "not known"} (component ${item.component})`;
  }
}

const PANEL_STYLE = `
table { width: 100%; border-collapse: collapse; }
th { text-align: start; font-weight: 600; color: var(--folio-panel-muted, #6a737d); font-size: 90%;
  padding: 2px 4px; border-bottom: 1px solid var(--folio-panel-border, rgba(0,0,0,0.15)); }
td { padding: 2px 4px; vertical-align: baseline; }
tr.row { cursor: pointer; }
tr.row:hover { background: var(--folio-panel-hover, rgba(0,0,0,0.05)); }
tr.row:focus-visible { outline: 2px solid var(--folio-panel-accent, #0969da); outline-offset: -2px; }
td.number { white-space: nowrap; font-variant-numeric: tabular-nums; }
td.text { overflow-wrap: anywhere; }
td.last { text-align: end; white-space: nowrap; font-variant-numeric: tabular-nums; }
.error { color: var(--folio-panel-error, #cf222e); padding: 2px 0; }
`;

/** `<folio-summary-panel>`: a component's summary panel. */
export class FolioSummaryPanelElement extends PanelElement<ContributionsModel> {
  static get observedAttributes(): string[] { return ["panel"]; }

  constructor() {
    super(PANEL_STYLE);
  }

  attributeChangedCallback(): void {
    this.draw();
  }

  /** The panel it shows, as the model has it now. */
  get panel(): SummaryPanel | null {
    const key = this.getAttribute("panel");
    return this.model?.current.panels.find((p) => contributionKey(p) === key) ?? null;
  }

  protected render(model: ContributionsModel, body: HTMLElement): void {
    const panel = this.panel;
    if (model.error) {
      const error = el("div", "error", model.error);
      error.setAttribute("role", "alert");
      body.append(error);
    }
    if (!panel) return;
    if (panel.rows === null) {
      body.append(el("div", "empty", "The document cannot be read until its errors are fixed."));
      return;
    }
    if (panel.rows.length === 0) {
      body.append(el("div", "empty", "Nothing to list yet."));
      return;
    }
    const table = el("table");
    table.setAttribute("aria-label", panel.title);
    const head = el("tr");
    panel.columns.forEach((c, i) => {
      const th = el("th", i === panel.columns.length - 1 && panel.columns.length > 1 ? "last" : "", c);
      th.scope = "col";
      head.append(th);
    });
    const thead = el("thead");
    thead.append(head);
    const tbody = el("tbody");
    panel.rows.forEach((row, index) => tbody.append(this.row(model, panel, row, index)));
    table.append(thead, tbody);
    body.append(table);
  }

  private row(model: ContributionsModel, panel: SummaryPanel, row: SummaryRow, index: number): HTMLElement {
    const tr = el("tr", "row");
    tr.setAttribute("part", "row");
    tr.dataset.key = `row:${index}`;
    tr.dataset.element = row.element;
    tr.dataset.depth = String(row.depth);
    tr.setAttribute("aria-level", String(row.depth + 1));
    row.cells.forEach((cell, i) => {
      const last = i === panel.columns.length - 1 && panel.columns.length > 1;
      const td = el("td", i === 0 ? "number" : last ? "last" : "text", cell);
      // Deeper rows stand further in, in their first column.
      if (i === 0) td.style.paddingInlineStart = `${4 + row.depth * 14}px`;
      tr.append(td);
    });
    if (row.location) {
      tr.tabIndex = 0;
      tr.title = `${row.location.path}: go to it`;
      const go = () => {
        const event = new CustomEvent<SummaryRow>(SUMMARY_ROW_EVENT, {
          detail: row, bubbles: true, composed: true, cancelable: true,
        });
        if (this.dispatchEvent(event)) void model.reveal(row);
      };
      tr.addEventListener("click", go);
      tr.addEventListener("keydown", (event) => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          go();
        }
      });
    }
    return tr;
  }
}

/** Registers `<folio-status-item>` and `<folio-summary-panel>`, once. */
export function defineContributions(): void {
  if (!customElements.get("folio-status-item")) customElements.define("folio-status-item", FolioStatusItemElement);
  if (!customElements.get("folio-summary-panel")) customElements.define("folio-summary-panel", FolioSummaryPanelElement);
}
