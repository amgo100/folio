// The semantic toolbar as a web component (`toolbar.ts`; SPEC §12.4,
// "Semantic editing first"; #150, #1569):
//
//   <folio-toolbar>   Toolbar: the actions that fit the selection (text,
//                     a block, an object), a component's spinner (marks),
//                     elements to insert, the classes of the element
//
// An ARIA toolbar: one tab stop, the arrow keys, Home and End moving among
// its buttons; Escape asks the host to give the focus back
// (`folio-toolbar-escape`). A button that is on (the caret's block kind, a
// class the element has) is pressed. Themed as the other panels are
// (`--folio-panel-*`); its groups are the parts `text`, `object`,
// `spinner`, `elements` and `classes`.

import { el, PanelElement } from "./element.ts";
import { EDITABLE, type Toolbar } from "./toolbar.ts";

const STYLE = `
.body { display: flex; flex-wrap: wrap; gap: var(--folio-panel-gap, 6px); align-items: center; }
.group { display: flex; flex-wrap: wrap; gap: 2px; align-items: center; }
button { white-space: nowrap; }
.group + .group { border-left: 1px solid var(--folio-panel-border, rgba(0,0,0,0.15)); padding-left: var(--folio-panel-gap, 6px); }
button[aria-pressed="true"] { color: var(--folio-panel-accent, #0969da); box-shadow: inset 0 -2px 0 currentColor; }
.strong { font-weight: 700; }
.emph { font-style: italic; }
.class::before { content: "."; color: var(--folio-panel-muted, #6a737d); }
.value { padding: 0 4px; font-variant-numeric: tabular-nums; white-space: nowrap; }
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
    // A button pressed stays until its click though the toolbar moves on
    // (`PressGate`): what acts on an element acts on the one it was drawn for.
    const forShown = model.forShown();
    const host = model.host;
    if (model.context === "text") {
      // Selected text: what it is, a link to it, a reference or a formula.
      const text = group("text", "Text");
      text.append(
        button("strong", "B", "Strong", () => model.toggle("strong"), undefined, "strong"),
        button("emph", "I", "Emphasis", () => model.toggle("emph"), undefined, "emph"),
      );
      if (host.ask) text.append(button("link", "Link", "Link to an address", () => model.link()));
    } else if (model.context === "object") {
      const name = model.object?.name.split(".").pop() ?? "object";
      const object = group("object", `The ${name}`);
      if (host.editObject && EDITABLE.includes(model.object?.name ?? "")) {
        object.append(button("edit", "Edit", `Edit the ${name}`, () => forShown(() => model.editObject())));
      }
      if (model.width && host.ask) {
        object.append(button("resize", model.width.written ? `Width ${model.width.written}` : "Width",
          `Set the ${name}'s width`, () => forShown(() => model.resize())));
      }
      if (model.alt && host.ask) {
        object.append(button("alt", model.alt.written ? "Alt text ✓" : "Alt text", model.alt.written
          ? `Alt text: ${model.alt.written}` : `Describe the ${name} for readers who cannot see it`, () => forShown(() => model.setAlt())));
      }
    } else if (model.context === "block") {
      const text = group("text", "Text");
      text.append(
        button("paragraph", "¶", "Paragraph", () => model.setBlock("paragraph"), block?.kind === "paragraph"),
        ...[1, 2, 3].map((level) => button(`heading-${level}`, `H${level}`, `Heading ${level}`,
          () => model.setBlock("heading", level), block?.kind === "heading" && block.level === level)),
        button("list", "•", "Bulleted list", () => model.setBlock("list"), block?.kind === "list"),
        button("enum", "1.", "Numbered list", () => model.setBlock("enum"), block?.kind === "enum"),
      );
      if (block?.kind === "list" || block?.kind === "enum") {
        text.append(
          button("outdent", "⇤", "Outdent item", () => model.indent(true)),
          button("indent", "⇥", "Indent item", () => model.indent(false)),
        );
      }
      text.append(
        button("strong", "B", "Strong", () => model.toggle("strong"), undefined, "strong"),
        button("emph", "I", "Emphasis", () => model.toggle("emph"), undefined, "emph"),
      );
      if (host.reference) text.append(button("reference", "Reference", "Insert a cross-reference", () => model.reference()));
      if (host.formula) text.append(button("formula", "Formula", "Insert a formula at the caret", () => model.formula()));
    }
    const spinner = model.spinner;
    if (spinner && model.context !== "text") {
      const owner = spinner.element.name.split(".").pop() ?? spinner.element.name;
      const label = spinner.field.label;
      const value = spinner.field.written?.text.trim() ?? spinner.field.default ?? "–";
      const marks = group("spinner", `${label} of the ${owner}`);
      // Whose they are, since they may be those of an element around the caret.
      const whose = owner.charAt(0).toUpperCase() + owner.slice(1);
      const shown = el("span", "value", `${whose} ${label}: ${value}`);
      shown.setAttribute("aria-live", "polite");
      marks.append(
        button("spin-down", "−", `Fewer ${label} for the ${owner}`, () => model.step(-1, spinner)),
        shown,
        button("spin-up", "+", `More ${label} for the ${owner}`, () => model.step(1, spinner)),
      );
    }
    if (model.context === "block") {
      if (host.insert) {
        group("elements", "Insert").append(button("insert", "Insert…", "Insert an element at the caret", () => model.insertMenu()));
      } else if (model.elements.length > 0) {
        const elements = group("elements", "Insert");
        elements.append(...model.elements.map((item) =>
          button(`insert:${item.entry ?? ""}:${item.name}`, item.label, `Insert ${item.label} (${item.detail})`, () => model.insert(item))));
      }
    }
    if (model.classes.length > 0 && model.context !== "text") {
      const classes = group("classes", `Classes of ${model.element ?? "the element"}`);
      classes.append(...model.classes.map((c) =>
        button(`class:${c.name}`, c.name, `Class ${c.name}`, () => forShown(() => model.toggleClass(c.name)), c.on, "class")));
    }
    // One tab stop: the button last used, else the first.
    const buttons = [...body.querySelectorAll<HTMLButtonElement>("button")];
    const kept = buttons.find((b) => b.dataset.key === this.tabStop) ?? buttons[0];
    for (const b of buttons) b.tabIndex = b === kept ? 0 : -1;
  }

  /** Its buttons changed under the keyboard, as the selection did: on to the tab stop, or back to the page (#2043). */
  protected override focusGone(): void {
    if (!this.focusToolbar()) this.dispatchEvent(new CustomEvent("folio-toolbar-escape", { bubbles: true, composed: true }));
  }

  /** Moves the focus into the toolbar, to its tab stop; whether it has a button. */
  focusToolbar(): boolean {
    const stop = this.body.querySelector<HTMLButtonElement>("button[tabindex='0']")
      ?? this.body.querySelector<HTMLButtonElement>("button");
    stop?.focus();
    return stop !== null;
  }

  private key(e: KeyboardEvent): void {
    const buttons = [...this.body.querySelectorAll<HTMLButtonElement>("button")];
    const at = buttons.indexOf(this.root.activeElement as HTMLButtonElement);
    if (at < 0) return;
    if (e.key === "Escape") {
      e.preventDefault();
      this.dispatchEvent(new CustomEvent("folio-toolbar-escape", { bubbles: true, composed: true }));
      return;
    }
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
