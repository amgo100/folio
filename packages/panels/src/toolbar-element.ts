// The semantic toolbar as a web component (`toolbar.ts`; SPEC §12.4,
// "Semantic editing first"; #150):
//
//   <folio-toolbar>   Toolbar: block kinds and emphasis, elements to insert,
//                     the classes of the element at the caret
//
// An ARIA toolbar: one tab stop, the arrow keys, Home and End moving among
// its buttons. A button that is on (the caret's block kind, a class the
// element has) is pressed. Themed as the other panels are
// (`--folio-panel-*`); its groups are the parts `text`, `elements` and
// `classes`.

import { el, PanelElement } from "./element.ts";
import type { Toolbar } from "./toolbar.ts";

const STYLE = `
.body { display: flex; flex-wrap: wrap; gap: var(--folio-panel-gap, 6px); align-items: center; }
.group { display: flex; flex-wrap: wrap; gap: 2px; align-items: center; }
button { white-space: nowrap; }
.group + .group { border-left: 1px solid var(--folio-panel-border, rgba(0,0,0,0.15)); padding-left: var(--folio-panel-gap, 6px); }
button[aria-pressed="true"] { color: var(--folio-panel-accent, #0969da); box-shadow: inset 0 -2px 0 currentColor; }
.strong { font-weight: 700; }
.emph { font-style: italic; }
.class::before { content: "."; color: var(--folio-panel-muted, #6a737d); }
`;

/** `<folio-toolbar>`: the semantic toolbar over a session's caret. */
export class FolioToolbarElement extends PanelElement<Toolbar> {
  /** The button that keeps the toolbar's one tab stop, by its key. */
  private tabStop: string | null = null;

  constructor() {
    super(STYLE);
    this.body.setAttribute("role", "toolbar");
    this.body.addEventListener("keydown", (e) => this.key(e));
  }

  connectedCallback(): void {
    super.connectedCallback();
    if (!this.body.hasAttribute("aria-label")) this.body.setAttribute("aria-label", this.getAttribute("aria-label") ?? "Semantic toolbar");
  }

  protected render(model: Toolbar, body: HTMLElement): void {
    const button = (key: string, label: string, title: string, run: () => unknown, pressed?: boolean, cls?: string) => {
      const b = el("button", cls, label);
      b.type = "button";
      b.title = title;
      b.dataset.key = key;
      if (pressed !== undefined) b.setAttribute("aria-pressed", String(pressed));
      b.addEventListener("click", () => {
        this.tabStop = key;
        void run();
      });
      return b;
    };
    const group = (part: string, label: string) => {
      const g = el("div", "group");
      g.setAttribute("role", "group");
      g.setAttribute("aria-label", label);
      g.setAttribute("part", part);
      body.append(g);
      return g;
    };
    const block = model.block;
    const text = group("text", "Text");
    text.append(
      button("paragraph", "¶", "Paragraph", () => model.setBlock("paragraph"), block?.kind === "paragraph"),
      ...[1, 2, 3].map((level) => button(`heading-${level}`, `H${level}`, `Heading ${level}`,
        () => model.setBlock("heading", level), block?.kind === "heading" && block.level === level)),
      button("list", "•", "Bulleted list", () => model.setBlock("list"), block?.kind === "list"),
      button("enum", "1.", "Numbered list", () => model.setBlock("enum"), block?.kind === "enum"),
      button("strong", "B", "Strong", () => model.toggle("strong"), undefined, "strong"),
      button("emph", "I", "Emphasis", () => model.toggle("emph"), undefined, "emph"),
    );
    if (model.elements.length > 0) {
      const elements = group("elements", "Insert");
      elements.append(...model.elements.map((item) =>
        button(`insert:${item.entry ?? ""}:${item.name}`, item.label, `Insert ${item.label} (${item.detail})`, () => model.insert(item))));
    }
    if (model.classes.length > 0) {
      const classes = group("classes", `Classes of ${model.element ?? "the element"}`);
      classes.append(...model.classes.map((c) =>
        button(`class:${c.name}`, c.name, `Class ${c.name}`, () => model.toggleClass(c.name), c.on, "class")));
    }
    // One tab stop: the button last used, else the first.
    const buttons = [...body.querySelectorAll<HTMLButtonElement>("button")];
    const kept = buttons.find((b) => b.dataset.key === this.tabStop) ?? buttons[0];
    for (const b of buttons) b.tabIndex = b === kept ? 0 : -1;
  }

  private key(e: KeyboardEvent): void {
    const buttons = [...this.body.querySelectorAll<HTMLButtonElement>("button")];
    const at = buttons.indexOf(this.root.activeElement as HTMLButtonElement);
    if (at < 0) return;
    const next = e.key === "ArrowRight" ? at + 1 : e.key === "ArrowLeft" ? at - 1
      : e.key === "Home" ? 0 : e.key === "End" ? buttons.length - 1 : null;
    if (next === null) return;
    e.preventDefault();
    const target = buttons[(next + buttons.length) % buttons.length]!;
    for (const b of buttons) b.tabIndex = b === target ? 0 : -1;
    this.tabStop = target.dataset.key ?? null;
    target.focus();
  }
}

/** Registers `<folio-toolbar>`, once. */
export function defineToolbar(): void {
  if (!customElements.get("folio-toolbar")) customElements.define("folio-toolbar", FolioToolbarElement);
}
