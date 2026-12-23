// The local formatting panel as a web component (`formatting.ts`; SPEC
// §12.4, §5.5; #150):
//
//   <folio-local-formatting>   LocalFormatting: bold, italic, colour, size
//                              and alignment of the element at the caret as
//                              tracked overrides, its own overrides each
//                              removable, and promotion into an id rule
//
// The element hides itself (`hidden`) where the panel is not shown: in
// strict mode, and for an element written as markup. A button that is on
// is pressed. A value field makes its edit on Enter or when left with
// another value; an empty one takes the override away. Themed as the other
// panels are (`--folio-panel-*`); its parts are `controls` and `overrides`.

import { el, PanelElement } from "./element.ts";
import { ALIGNMENTS, type LocalFormatting } from "./formatting.ts";

const STYLE = `
:host([hidden]) { display: none !important; }
.controls { display: flex; flex-wrap: wrap; gap: 2px var(--folio-panel-gap, 6px); align-items: center; }
.controls input[type="text"] { width: 6em; font-family: ui-monospace, monospace; }
button[aria-pressed="true"] { color: var(--folio-panel-accent, #0969da); box-shadow: inset 0 -2px 0 currentColor; }
.bold { font-weight: 700; }
.italic { font-style: italic; }
.override { display: grid; grid-template-columns: minmax(8em, max-content) 1fr max-content; gap: 0 var(--folio-panel-gap, 6px); align-items: center; }
.override code { font-family: ui-monospace, monospace; }
.error { color: var(--folio-panel-error, #cf222e); padding: 2px 0; }
`;

/** A computed colour as a colour input takes it (`#rrggbb`), or black. */
function hexColour(colour: string | null): string {
  const m = /^#?([0-9a-f]{6})/iu.exec(colour ?? "");
  return m ? `#${m[1]!.toLowerCase()}` : "#000000";
}

/** `<folio-local-formatting>`: tracked overrides on the element at the caret, in local mode. */
export class FolioLocalFormattingElement extends PanelElement<LocalFormatting> {
  constructor() {
    super(STYLE);
  }

  protected render(model: LocalFormatting, body: HTMLElement): void {
    this.hidden = !model.shown;
    if (!model.shown) return;
    if (model.error) body.append(el("div", "error", model.error));
    body.append(el("div", "heading", `Local formatting: ${model.element}`),
      el("div", "muted", "Tracked overrides on this element only."));

    // A button pressed stays until its click though the panel moves on
    // (`PressGate`): it acts on the element it was drawn for.
    const forShown = model.forShown();
    const button = (key: string, label: string, title: string, run: () => Promise<boolean>, pressed: boolean, cls?: string) => {
      const b = el("button", cls, label);
      b.type = "button";
      b.title = title;
      b.setAttribute("aria-label", title);
      b.dataset.key = key;
      b.setAttribute("aria-pressed", String(pressed));
      b.addEventListener("click", () => void forShown(run));
      return b;
    };
    const field = (key: string, value: string, label: string, onSet: (value: string | null) => void) => {
      const input = el("input");
      input.type = "text";
      input.dataset.key = key;
      input.value = value;
      input.setAttribute("aria-label", label);
      let committed = value;
      const set = () => {
        const next = input.value.trim();
        if (next === committed) return;
        committed = next;
        onSet(next === "" ? null : next);
      };
      input.addEventListener("keydown", (e) => {
        if (e.key === "Enter") set();
        else if (e.key === "Escape") input.value = committed;
      });
      input.addEventListener("change", set);
      return input;
    };

    const controls = el("div", "controls");
    controls.setAttribute("part", "controls");
    controls.setAttribute("role", "group");
    controls.setAttribute("aria-label", "Formatting");
    controls.append(
      button("bold", "B", "Bold", () => model.toggleBold(), model.bold, "bold"),
      button("italic", "I", "Italic", () => model.toggleItalic(), model.italic, "italic"),
    );
    const own = (property: string) => model.overrides.some((o) => o.property === property);
    const colour = el("input");
    colour.type = "color";
    colour.dataset.key = `colour:${model.key}`;
    colour.value = hexColour(model.colour);
    colour.setAttribute("aria-label", "Text colour");
    colour.addEventListener("change", () => void model.setColour(colour.value));
    controls.append(colour,
      field(`size:${model.key}`, own("font-size") ? model.size ?? "" : "", "Font size", (v) => void model.setSize(v)));
    for (const align of ALIGNMENTS) {
      const label = align === "start" ? "Start" : align === "center" ? "Centre" : "End";
      controls.append(button(`align:${align}`, label, `Align: ${label.toLowerCase()}`,
        () => model.setAlign(own("align") && model.align === align ? null : align), model.align === align));
    }
    body.append(controls);

    const list = el("div", "overrides");
    list.setAttribute("part", "overrides");
    const overrides = model.overrides;
    if (overrides.length === 0) list.append(el("div", "empty", "No local overrides."));
    for (const o of overrides) {
      const row = el("div", "override");
      const remove = el("button", undefined, "Remove");
      remove.type = "button";
      remove.dataset.key = `remove:${o.property}`;
      remove.setAttribute("aria-label", `Remove ${o.property}`);
      remove.addEventListener("click", () => void forShown(() => model.remove(o.property)));
      row.append(el("span", undefined, o.property), el("code", undefined, o.text ?? o.value), remove);
      list.append(row);
    }
    if (overrides.length > 0) {
      const promote = el("button", undefined, "Move to an id rule");
      promote.type = "button";
      promote.dataset.key = "promote";
      promote.title = "Moves these overrides into the element's id rule in the overrides sheet";
      promote.addEventListener("click", () => void forShown(() => model.promote()));
      const clear = el("button", undefined, "Clear all");
      clear.type = "button";
      clear.dataset.key = "clear";
      clear.addEventListener("click", () => void forShown(() => model.clear()));
      list.append(promote, clear);
    }
    body.append(list);
  }
}

/** Defines `<folio-local-formatting>` once. */
export function defineLocalFormatting(): void {
  if (!customElements.get("folio-local-formatting")) customElements.define("folio-local-formatting", FolioLocalFormattingElement);
}
