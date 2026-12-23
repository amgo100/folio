// The Definitions panel as a web component, themed as the other panels
// are (`element.ts`):
//
//   <folio-definitions>   DefinitionsPanel: each content file's top-level
//                         `#let` definitions, edited in place; a value's
//                         evaluation beside it, and how often each is used
//
// Each definition's row has the `part` name `definition`, its editor the
// part `editor` and the error line the part `error`.

import { el, PanelElement } from "./element.ts";
import {
  definitionText, showsValue, type LetDefinition, type DefinitionDraft, type DefinitionsPanel,
} from "./definitions.ts";

const STYLE = `
.file { font-weight: 600; margin: var(--folio-panel-gap, 6px) 0 2px; display: flex; align-items: baseline;
  gap: var(--folio-panel-gap, 6px); }
.file .path { flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.file button { font-weight: normal; }
.def { display: grid; grid-template-columns: 1fr auto; gap: 0 var(--folio-panel-gap, 6px); width: 100%; padding: 2px 4px; }
.def .text { font-family: ui-monospace, monospace; font-size: 90%; white-space: pre-wrap; overflow-wrap: anywhere; }
.def .value, .def .uses { color: var(--folio-panel-muted, #6a737d); font-size: 90%; }
.def .value { grid-column: 1; font-family: ui-monospace, monospace; }
.def .uses { grid-row: 1; grid-column: 2; white-space: nowrap; }
.editor { display: grid; gap: 4px; padding: 4px; margin: 2px 0;
  border: 1px solid var(--folio-panel-border, rgba(0,0,0,0.15)); border-radius: 3px; }
.editor label { display: grid; gap: 2px; }
.editor textarea, .editor input { font-family: ui-monospace, monospace; font-size: 90%; }
textarea { font: inherit; color: inherit; background: transparent; resize: vertical;
  border: 1px solid var(--folio-panel-field-border, rgba(0,0,0,0.45)); border-radius: 3px; padding: 2px 4px; }
textarea:focus-visible { outline: 2px solid var(--folio-panel-accent, #0969da); outline-offset: -1px; }
.actions { display: flex; gap: var(--folio-panel-gap, 6px); flex-wrap: wrap; }
.actions .remove { margin-inline-start: auto; color: var(--folio-panel-error, #cf222e); }
.error { color: var(--folio-panel-error, #cf222e); padding: 2px 0; }
`;

/** `<folio-definitions>`: a project's definitions, edited without its source. */
export class FolioDefinitionsElement extends PanelElement<DefinitionsPanel> {
  /** The definition a first click on Remove asked about, by its key's text, until a second confirms. */
  private confirming: string | null = null;
  /** The new definition whose Name field was focused when it opened; a redraw leaves focus where it is. */
  private focusedAdding: object | null = null;

  constructor() {
    super(STYLE);
  }

  protected render(model: DefinitionsPanel, body: HTMLElement): void {
    if (model.error) {
      const error = el("div", "error", model.error);
      error.setAttribute("part", "error");
      error.setAttribute("role", "alert");
      body.append(error);
    }
    const files = model.files;
    if (files.length === 0 && model.adding === null) {
      if (model.entry !== null) body.append(this.fileHeading(model, model.entry));
      body.append(el("div", "empty", "No definitions yet."));
    }
    for (const { path, definitions } of files) {
      body.append(this.fileHeading(model, path));
      const list = el("div", "list");
      list.setAttribute("role", "list");
      list.setAttribute("aria-label", `Definitions in ${path}`);
      for (const definition of definitions) list.append(this.row(model, definition));
      if (model.adding?.path === path) list.append(this.adder(model));
      body.append(list);
    }
    // A project without definitions takes its first in the file being
    // added to (the host starts it with `startAdd`).
    if (model.adding !== null && !files.some((f) => f.path === model.adding?.path)) {
      body.append(this.fileHeading(model, model.adding.path), this.adder(model));
    }
  }

  private fileHeading(model: DefinitionsPanel, path: string): HTMLElement {
    const heading = el("div", "file");
    heading.append(el("span", "path", path));
    const value = el("button", "", "+ Value");
    value.type = "button";
    value.dataset.key = `add-value:${path}`;
    value.setAttribute("aria-label", `Define a value in ${path}`);
    value.addEventListener("click", () => model.startAdd(path, false));
    const func = el("button", "", "+ Function");
    func.type = "button";
    func.dataset.key = `add-function:${path}`;
    func.setAttribute("aria-label", `Define a function in ${path}`);
    func.addEventListener("click", () => model.startAdd(path, true));
    heading.append(value, func);
    return heading;
  }

  private row(model: DefinitionsPanel, definition: LetDefinition): HTMLElement {
    const key = model.keyOf(definition);
    const editing = model.editing;
    const id = `${key.path}:${key.name}:${key.nth}`;
    if (editing !== null && editing.key.path === key.path && editing.key.name === key.name
      && editing.key.nth === key.nth) {
      return this.editor(model, definition.name, editing.draft, id, {
        save: () => void model.commitEdit(),
        remove: () => {
          if (definition.uses > 0 && this.confirming !== id) {
            this.confirming = id;
            this.draw();
            return;
          }
          this.confirming = null;
          void model.remove(key).then((made) => { if (made) model.cancel(); });
        },
        removeLabel: this.confirming === id
          ? `Remove, though used ${times(definition.uses)}`
          : "Remove",
      });
    }
    const row = el("button", "def");
    row.type = "button";
    row.dataset.key = `def:${id}`;
    row.setAttribute("part", "definition");
    row.setAttribute("role", "listitem");
    row.append(el("span", "text", definitionText(definition)));
    row.append(el("span", "uses", definition.uses === 0 ? "unused" : `used ${times(definition.uses)}`));
    if (showsValue(definition)) row.append(el("span", "value", `= ${definition.value}`));
    const said = showsValue(definition) ? `, which is ${definition.value}` : "";
    row.setAttribute("aria-label",
      `${definitionText(definition)}${said}; used ${times(definition.uses)}. Edit`);
    row.addEventListener("click", () => {
      this.confirming = null;
      // As it is by now: an edit elsewhere may have changed it while the row was pressed.
      const now = model.definitions.filter((d) => d.path === key.path && d.name === key.name)[key.nth];
      if (now) model.startEdit(now);
    });
    return row;
  }

  private adder(model: DefinitionsPanel): HTMLElement {
    const adding = model.adding!;
    const editor = this.editor(model, null, adding.draft, `new:${adding.path}`, {
      save: () => void model.commitAdd(),
    });
    const name = el("input");
    name.dataset.key = `new-name:${adding.path}`;
    name.value = adding.name;
    name.placeholder = adding.draft.params === null ? "speed" : "height";
    name.spellcheck = false;
    name.addEventListener("input", () => { adding.name = name.value; });
    const label = el("label");
    label.append(el("span", "", "Name"), name);
    editor.prepend(label);
    if (this.focusedAdding !== adding) {
      this.focusedAdding = adding;
      queueMicrotask(() => name.focus());
    }
    return editor;
  }

  /** The fields that edit a definition's parameters and expression. */
  private editor(model: DefinitionsPanel, name: string | null, draft: DefinitionDraft, id: string,
    actions: { save: () => void; remove?: () => void; removeLabel?: string }): HTMLElement {
    const editor = el("div", "editor");
    editor.setAttribute("part", "editor");
    editor.setAttribute("role", "group");
    editor.setAttribute("aria-label", name === null ? "New definition" : `Edit ${name}`);
    if (name !== null) editor.append(el("code", "", name));
    if (draft.params !== null) {
      const params = el("input");
      params.dataset.key = `params:${id}`;
      params.value = draft.params;
      params.placeholder = "x, u: 1";
      params.spellcheck = false;
      params.addEventListener("input", () => { draft.params = params.value; });
      const label = el("label");
      label.append(el("span", "", "Parameters"), params);
      editor.append(label);
    }
    const expr = el("textarea");
    expr.dataset.key = `expr:${id}`;
    expr.value = draft.expr;
    expr.rows = Math.min(6, Math.max(1, draft.expr.split("\n").length));
    expr.spellcheck = false;
    expr.placeholder = draft.params === null ? "9.81" : "x * x / 2";
    expr.addEventListener("input", () => { draft.expr = expr.value; });
    // Enter sets it; Shift+Enter writes a line; Escape leaves it as it was.
    const keys = (event: KeyboardEvent): void => {
      if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
        event.preventDefault();
        actions.save();
      } else if (event.key === "Escape") {
        event.preventDefault();
        this.confirming = null;
        model.cancel();
      }
    };
    expr.addEventListener("keydown", keys);
    editor.addEventListener("keydown", (event) => {
      if (event.target instanceof HTMLInputElement) keys(event);
    });
    const label = el("label");
    label.append(el("span", "", draft.params === null ? "Value" : "Result"), expr);
    editor.append(label);
    const buttons = el("div", "actions");
    const save = el("button", "", "Set");
    save.type = "button";
    save.dataset.key = `save:${id}`;
    save.addEventListener("click", actions.save);
    const cancel = el("button", "", "Cancel");
    cancel.type = "button";
    cancel.dataset.key = `cancel:${id}`;
    cancel.addEventListener("click", () => {
      this.confirming = null;
      model.cancel();
    });
    // A value becomes a function with parameters, and a function a value
    // without them.
    const kind = el("button", "", draft.params === null ? "Make it a function" : "Make it a value");
    kind.type = "button";
    kind.dataset.key = `kind:${id}`;
    kind.addEventListener("click", () => {
      draft.params = draft.params === null ? "x" : null;
      this.draw();
    });
    buttons.append(save, cancel, kind);
    if (actions.remove) {
      const remove = el("button", "remove", actions.removeLabel ?? "Remove");
      remove.type = "button";
      remove.dataset.key = `remove:${id}`;
      remove.addEventListener("click", actions.remove);
      buttons.append(remove);
    }
    editor.append(buttons);
    return editor;
  }
}

function times(n: number): string {
  return n === 1 ? "once" : `${n} times`;
}

/** Registers `<folio-definitions>`, once. */
export function defineDefinitionsPanel(): void {
  if (!customElements.get("folio-definitions")) customElements.define("folio-definitions", FolioDefinitionsElement);
}
