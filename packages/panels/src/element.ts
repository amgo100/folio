// The panels as framework-free web components, each drawing a model of
// `models.ts` (set as its `model` property) in its shadow root:
//
//   <folio-build-switcher>  BuildSwitcher: the variant, target and version edited
//   <folio-diagnostics>     DiagnosticsPanel: by file; a click selects what one points at
//   <folio-inspector>       Inspector: breadcrumb, the form of fields, classes
//   <folio-style-panel>     StylePanel: computed properties and the declarations behind them
//   <folio-insert-menu>     InsertMenu: elements and entries to insert, filtered as typed
//   <folio-step-strip>      StepStrip: a deck's slides and steps
//   <folio-source-pane>     CodeMirror on a file of the session (`panels` and `path`)
//
// The host themes them by CSS custom properties, inherited through the
// shadow roots:
//
//   --folio-panel-font        the panels' font (default: inherit)
//   --folio-panel-color       text (default: inherit)
//   --folio-panel-muted       secondary text (default: #6a737d)
//   --folio-panel-background  behind a panel (default: transparent)
//   --folio-panel-border      rules and outlines (default: rgba(0,0,0,0.15))
//   --folio-panel-field-border  the edges of fields, 3:1 against white as
//                             WCAG asks of a control's boundary (default:
//                             rgba(0,0,0,0.45))
//   --folio-panel-accent      what is chosen or current (default: #0969da)
//   --folio-panel-hover       a row under the pointer (default: rgba(0,0,0,0.05))
//   --folio-panel-error       errors (default: #cf222e)
//   --folio-panel-warning     warnings (default: #9a6700)
//   --folio-panel-gap         spacing (default: 6px)
//
// and the source pane by `--folio-source-*` (`source.ts`). Each part a
// host may restyle has a `part` name.

import { EditorView } from "@codemirror/view";
import type { Extension } from "@codemirror/state";
import type { Diagnostic, StyleDeclaration } from "./core.ts";
import type { FormField } from "./core.ts";
import { controlKind, dataFileSource, ONE_FORMULA_HINT, oneFormula, functionSource, itemsSource, pathFrom, readerFor, resolvedPath, shownValue, sourceOf, typedParams } from "./inspector.ts";
import type {
  BuildSwitcher, DiagnosticsPanel, InsertMenu, Inspector, Model, Panels, StepStrip, StylePanel,
} from "./models.ts";
import { pageNow, shownNow } from "./models.ts";
import { redrawFields, restoreTyped } from "./typed.ts";
import { PressGate } from "./press.ts";
import { openSource, revealBytes } from "./source.ts";

/** The style every panel starts with. */
export const BASE = `
:host { display: block; font: var(--folio-panel-font, inherit); color: var(--folio-panel-color, inherit);
  background: var(--folio-panel-background, transparent); }
[hidden] { display: none !important; }
button { font: inherit; color: inherit; background: none; border: 0; padding: var(--folio-panel-button-padding, 2px 4px); cursor: pointer;
  text-align: left; border-radius: var(--folio-panel-radius, 3px); }
button:hover { background: var(--folio-panel-hover, rgba(0,0,0,0.05)); }
button:focus-visible, input:focus-visible, select:focus-visible { outline: 2px solid var(--folio-panel-accent, #0969da); outline-offset: -1px; }
input, select { font: inherit; color: inherit; background: transparent; border: 1px solid var(--folio-panel-field-border, rgba(0,0,0,0.45));
  border-radius: var(--folio-panel-radius, 3px); padding: var(--folio-panel-field-padding, 2px 4px); min-width: 0; }
.muted { color: var(--folio-panel-muted, #6a737d); }
/* A field's hint, legible as secondary text is (4.5:1 against white). */
input::placeholder { color: var(--folio-panel-muted, #6a737d); opacity: 1; }
.row { display: flex; gap: var(--folio-panel-gap, 6px); align-items: baseline; }
.heading { font-weight: 600; margin: var(--folio-panel-gap, 6px) 0 2px; }
.empty { color: var(--folio-panel-muted, #6a737d); font-style: italic; padding: 2px 0; }
code { font-family: ui-monospace, monospace; font-size: 90%; }
`;

/** Makes an element with a class and text. */
export function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls?: string, text?: string): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined) e.textContent = text;
  return e;
}

/** How many panels are drawing now: their inputs' focusout is no leaving. */
let redrawing = 0;

/** A panel drawing a model in its shadow root. */
export abstract class PanelElement<M extends Model> extends HTMLElement {
  protected readonly root: ShadowRoot;
  protected readonly body: HTMLDivElement;
  private current: M | null = null;
  private stop: (() => void) | null = null;
  private frame = 0;
  /** Puts a redraw off while one of the panel's controls is pressed (#1880). */
  private readonly press = new PressGate(this);
  /** What each field was drawn with, to tell whether it has been typed in. */
  private readonly drawn = new WeakMap<Element, string>();
  /** What each field last asked to be written, by Enter or by being left, so that a field made again does not ask twice. */
  private readonly written = new WeakMap<Element, string>();

  constructor(style: string) {
    super();
    this.root = this.attachShadow({ mode: "open" });
    const css = el("style");
    css.textContent = BASE + style;
    this.body = el("div", "body");
    this.body.setAttribute("part", "body");
    this.root.append(css, this.body);
    const asked = (e: Event) => {
      const field = e.target;
      if (field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement) this.written.set(field, field.value);
    };
    this.body.addEventListener("change", asked);
    this.body.addEventListener("keydown", (e) => {
      if (e.key === "Enter" && !(e.shiftKey && e.target instanceof HTMLTextAreaElement)) asked(e);
    });
  }

  /** The model the panel draws. */
  get model(): M | null {
    return this.current;
  }

  set model(model: M | null) {
    this.stop?.();
    this.stop = null;
    this.current = model;
    if (this.isConnected) this.listen();
  }

  connectedCallback(): void {
    if (!this.stop) this.listen();
  }

  disconnectedCallback(): void {
    this.stop?.();
    this.stop = null;
    if (this.frame) cancelAnimationFrame(this.frame);
    this.frame = 0;
    this.press.cancel();
  }

  private listen(): void {
    const model = this.current;
    // Another model's controls are not the ones pressed.
    this.press.cancel();
    if (model) this.stop = model.subscribe(() => this.schedule());
    this.draw();
  }

  /** Draws on the next frame. */
  protected schedule(): void {
    if (this.frame) return;
    this.frame = requestAnimationFrame(() => {
      this.frame = 0;
      this.draw();
    });
  }

  /**
   * Draws now; the tests and hosts that need it drawn call it. While one
   * of the panel's controls is pressed it draws once the press has ended,
   * so that the click still finds the control.
   */
  draw(): void {
    this.press.run(() => this.redraw());
  }

  private redraw(): void {
    // An input or text area being typed in keeps its text, caret and focus.
    const active = this.root.activeElement;
    const typed = active instanceof HTMLInputElement || active instanceof HTMLTextAreaElement ? active : null;
    const key = typed?.dataset.key;
    const kept = key !== undefined && typed !== null
      ? { value: typed.value, edited: typed.value !== this.drawn.get(typed), start: typed.selectionStart, end: typed.selectionEnd }
      : null;
    // Any other control with a key, such as a button, keeps focus, so
    // that keyboard use goes on where it was.
    const focusKey = active instanceof HTMLElement && typed === null ? active.dataset.key : undefined;
    // An input typed in but not yet written (`data-pending`, one of a
    // control's several, as a function's parameters are) keeps its text.
    const pending = new Map<string, { value: string; written: string | undefined }>();
    for (const input of this.body.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>(
      "input[data-pending][data-key], textarea[data-pending][data-key]")) {
      if (input !== typed) pending.set(input.dataset.key ?? "", { value: input.value, written: input.dataset.written });
    }
    // Removing a focused input fires its focusout, which is no leaving.
    redrawing++;
    try {
      redrawFields(this.body, () => this.body.replaceChildren());
      if (this.current) this.render(this.current, this.body);
    } finally {
      redrawing--;
    }
    for (const field of this.body.querySelectorAll<HTMLInputElement | HTMLTextAreaElement>("input, textarea")) {
      this.drawn.set(field, field.value);
    }
    for (const [pendingKey, { value, written }] of pending) {
      const again = this.body.querySelector<HTMLInputElement | HTMLTextAreaElement>(
        `input[data-key="${CSS.escape(pendingKey)}"], textarea[data-key="${CSS.escape(pendingKey)}"]`);
      // Not over a value written since (another view's edit, a reload).
      if (again === null || again.dataset.written !== written) continue;
      again.value = value;
      again.dataset.pending = "";
    }
    if (focusKey !== undefined) {
      const again = this.body.querySelector<HTMLElement>(`[data-key="${CSS.escape(focusKey)}"]`);
      if (again) again.focus();
      else this.focusGone();
      return;
    }
    if (!kept || key === undefined) return;
    const next = this.body.querySelector<HTMLInputElement | HTMLTextAreaElement>(
      `input[data-key="${CSS.escape(key)}"], textarea[data-key="${CSS.escape(key)}"]`);
    if (!next) return;
    // One not typed in shows what its element has now, and so does one whose
    // value has been written since, by the field itself or elsewhere: the
    // text was typed over another, or in another's field that had this key.
    const written = this.written.get(typed!);
    const now = this.drawn.get(next);
    const stepped = typed!.dataset.stepped !== undefined;
    if (stepped) next.dataset.stepped = "";
    const carried = kept.edited
      && (now === this.drawn.get(typed!) || now === written || now === kept.value || stepped);
    if (carried) {
      if (written !== undefined) this.written.set(next, written);
      restoreTyped(next, kept.value, () => this.written.get(next));
      if (typed?.dataset.pending !== undefined) next.dataset.pending = "";
    }
    next.focus();
    if (!carried && kept.edited) return;
    try {
      next.setSelectionRange(kept.start, kept.end);
    } catch {
      // Not every kind of input has a selection.
    }
  }

  /** The control that had the focus is not drawn any more: the panel may give the focus on. */
  protected focusGone(): void {}

  protected abstract render(model: M, body: HTMLElement): void;
}

/** `<folio-build-switcher>`: the variant, target and version edited. */
export class FolioBuildSwitcherElement extends PanelElement<BuildSwitcher> {
  constructor() {
    super(".body { display: flex; gap: var(--folio-panel-gap, 6px); align-items: center; }");
  }
  protected render(model: BuildSwitcher, body: HTMLElement): void {
    const current = model.current;
    const select = (name: string, options: (string | null)[], value: string | null, choose: (v: string | null) => void) => {
      const s = el("select");
      s.setAttribute("part", name);
      s.setAttribute("aria-label", name);
      for (const o of options) {
        const opt = el("option", undefined, o ?? "(none)");
        opt.value = o ?? "";
        opt.selected = o === value;
        s.append(opt);
      }
      s.disabled = options.length <= 1;
      s.addEventListener("change", () => choose(s.value === "" ? null : s.value));
      body.append(s);
    };
    select("variant", model.variants.length ? model.variants : [current.variant], current.variant, (variant) => {
      const targets = model.targets(variant);
      const target = targets.includes(current.target) ? current.target : targets[0] ?? current.target;
      void model.choose({ variant, target });
    });
    const targets = model.targets(current.variant);
    select("target", targets.length ? targets : [current.target], current.target, (target) => {
      void model.choose({ target: target ?? "pdf" });
    });
    const versions = [...new Set(model.builds.filter((b) => b.variant === current.variant).map((b) => b.version))];
    if (versions.some((v) => v !== null)) {
      select("version", versions, current.version, (version) => void model.choose({ version }));
    }
  }
}

const SEVERITY = `
.d { display: grid; grid-template-columns: auto 1fr; gap: 0 var(--folio-panel-gap, 6px); width: 100%; }
.sev { font-weight: 600; }
.error .sev { color: var(--folio-panel-error, #cf222e); }
.warning .sev { color: var(--folio-panel-warning, #9a6700); }
.where { grid-column: 2; }
`;

/** `<folio-diagnostics>`: the build's diagnostics by file. */
export class FolioDiagnosticsElement extends PanelElement<DiagnosticsPanel> {
  constructor() {
    super(SEVERITY);
  }
  protected render(model: DiagnosticsPanel, body: HTMLElement): void {
    const counts = model.counts;
    const summary = el("div", "row muted");
    summary.setAttribute("part", "summary");
    summary.textContent = `${counts.errors} errors, ${counts.warnings} warnings` + (counts.others ? `, ${counts.others} notes` : "");
    body.append(summary);
    if (model.items.length === 0) {
      body.append(el("div", "empty", "No problems."));
      return;
    }
    for (const [path, list] of model.byFile()) {
      body.append(el("div", "heading", path || "Project"));
      for (const d of list) body.append(this.item(model, d));
    }
  }
  private item(model: DiagnosticsPanel, d: Diagnostic): HTMLElement {
    const b = el("button", `d ${d.severity}`);
    b.setAttribute("part", "diagnostic");
    b.append(el("span", "sev", d.severity), el("span", "msg", d.message));
    if (d.location) {
      b.append(el("span", "where muted", `${d.location.path}:${d.location.start.line}:${d.location.start.column}` + (d.code ? ` · ${d.code}` : "")));
    }
    b.disabled = !d.location;
    b.addEventListener("click", () => void model.reveal(d));
    return b;
  }
}

/**
 * The control that edits one field of the inspector's form, by its
 * widget: a number box (with step buttons for a spinner), a slider, a
 * switch, a menu of choices, a text box for a string or markup, a label
 * box, or the value's source. A value the widget cannot show (an
 * expression, a variable) is edited as source. Enter, or leaving a box
 * changed, makes one edit; Escape takes the typing back.
 */
function fieldControl(model: Inspector, f: FormField, id: string, key: string): HTMLElement {
  const wrap = el("div", "control");
  const still = shownNow(model);
  wrap.setAttribute("part", `field field-${f.widget.kind}`);
  const kind = controlKind(f);
  const asWritten = kind === "source" || kind === "expression";
  const shown = asWritten ? (f.written?.text ?? "") : shownValue(f);
  if (kind === "toggle") {
    const box = el("input");
    box.type = "checkbox";
    box.id = id;
    box.dataset.key = key;
    box.checked = (f.written?.text ?? f.default ?? "false").trim() === "true";
    box.addEventListener("change", () => { if (still()) void model.setInput(f.name, box.checked); });
    wrap.append(box);
    return wrap;
  }
  if (kind === "choice" && f.widget.kind === "choice") {
    const select = el("select");
    select.id = id;
    select.dataset.key = key;
    const none = el("option", undefined, f.default ? `(default ${f.default})` : "");
    none.value = "";
    select.append(none);
    for (const choice of f.widget.choices) {
      const option = el("option", undefined, choice);
      option.value = choice;
      select.append(option);
    }
    select.value = shown;
    select.addEventListener("change", () => { if (still()) void model.setInput(f.name, select.value); });
    wrap.append(select);
    return wrap;
  }
  if (kind === "function" && f.widget.kind === "function") return functionControl(model, f, f.widget, wrap, id, key);
  if (kind === "data-file" && f.widget.kind === "data-file") return dataFileControl(model, f, f.widget, wrap, id, key);
  if (kind === "items" && f.widget.kind === "items") return itemsControl(model, f, f.widget, wrap, id, key);
  const multiline = (kind === "text" || kind === "content") && "multiline" in f.widget && f.widget.multiline;
  const input = multiline ? el("textarea") : el("input");
  input.id = id;
  input.dataset.key = key;
  input.value = shown;
  if (input instanceof HTMLInputElement) {
    if (kind === "number" || kind === "slider") {
      const w = f.widget as { min: number | null; max: number | null; step: number | null };
      input.type = kind === "slider" ? "range" : "text";
      input.inputMode = "decimal";
      if (kind === "slider") {
        if (w.min !== null) input.min = String(w.min);
        if (w.max !== null) input.max = String(w.max);
        if (w.step !== null) input.step = String(w.step);
      }
    }
  }
  input.placeholder = f.default ?? f.type;
  let made: string | null = null;
  const commit = () => {
    if (!input.isConnected || !still()) return;
    const value = input.value;
    if (value === shown || value === made) return;
    made = value;
    // A value written as source, or more than one formula in a formula
    // box: hosts count it as a touch of source (#160).
    if (kind === "source" || (kind === "expression" && value.trim() !== "" && !oneFormula(value))) {
      wrap.dispatchEvent(new CustomEvent("folio-source-field", { bubbles: true, composed: true,
        detail: { field: f.name, value: value.trim() } }));
    }
    void (asWritten
      ? (value.trim() === "" ? model.removeField(f.name) : model.setField(f.name, value.trim()))
      : model.setInput(f.name, value)).then((done) => {
      // Refused (the model keeps why): the text stays, to be fixed and
      // written again.
      if (!done) made = null;
    });
  };
  input.addEventListener("keydown", (e) => {
    const key = (e as KeyboardEvent).key;
    if (key === "Enter" && !(multiline && (e as KeyboardEvent).shiftKey)) {
      e.preventDefault();
      commit();
    } else if (key === "Escape") {
      input.value = shown;
    } else if (kind === "number" && (key === "ArrowUp" || key === "ArrowDown")) {
      e.preventDefault();
      // From the number typed, which is written first; from the one shown
      // where the box is empty. A number refused stays, to be fixed.
      const typed = input.value;
      const direction = key === "ArrowUp" ? 1 : -1;
      input.value = shown;
      if (!still()) return;
      if (typed !== "" && typed !== shown) {
        if (sourceOf(f, typed) === null) {
          input.value = typed;
          return;
        }
        void model.setInput(f.name, typed);
      }
      // What the step writes is the field's own: text typed since stays.
      input.dataset.stepped = "";
      void model.step(f.name, direction);
    }
  });
  input.addEventListener("change", commit);
  wrap.append(input);
  if (kind === "number" && f.widget.kind === "number" && f.widget.spinner) {
    for (const [text, direction, name] of [["−", -1, "Decrease"], ["+", 1, "Increase"]] as const) {
      const b = el("button", "step", text);
      b.setAttribute("part", "step");
      b.setAttribute("aria-label", `${name} ${f.label}`);
      b.addEventListener("click", () => { if (still()) void model.step(f.name, direction); });
      wrap.append(b);
    }
  }
  return wrap;
}

/**
 * A tuple or a dictionary (#160): a formula box for each item, a
 * dictionary's labelled by its name, written together once focus leaves
 * them all, or on Enter; Escape takes the typing back. An item left empty
 * shows the field again.
 */
function itemsControl(model: Inspector, f: FormField,
  w: { dict: boolean; items: { name: string | null; text: string }[] }, wrap: HTMLElement, id: string,
  key: string): HTMLElement {
  wrap.classList.add("items");
  const inputs = w.items.map((item, i) => {
    const input = el("input", "item");
    if (i === 0) input.id = id;
    input.dataset.key = `${key}:item:${i}`;
    input.dataset.written = f.written?.text ?? "";
    input.value = item.text;
    input.spellcheck = false;
    input.setAttribute("aria-label", item.name === null ? `${f.label} ${i + 1}` : `${f.label}: ${item.name}`);
    input.addEventListener("input", () => { input.dataset.pending = ""; });
    if (item.name !== null) {
      const name = el("span", "muted", `${item.name}:`);
      name.setAttribute("aria-hidden", "true");
      wrap.append(name);
    }
    wrap.append(input);
    return input;
  });
  const restore = () => {
    inputs.forEach((input, i) => {
      input.value = w.items[i]?.text ?? "";
      delete input.dataset.pending;
      flagFormula(input, true);
    });
  };
  const was = itemsSource(w.items, w.dict);
  const still = shownNow(model);
  let made: string | null = null;
  const commit = () => {
    if (!inputs[0]?.isConnected || !still()) return;
    // An emptied item gives the items back; one that is not one value
    // stays, flagged, to be fixed (#160).
    if (inputs.some((input) => input.value.trim() === "")) {
      restore();
      return;
    }
    let ok = true;
    for (const input of inputs) {
      const one = oneFormula(input.value);
      flagFormula(input, one);
      ok &&= one;
    }
    if (!ok) return;
    const value = itemsSource(w.items.map((item, i) => ({ name: item.name, text: inputs[i]?.value ?? "" })), w.dict);
    if (value === null) {
      restore();
      return;
    }
    const settled = () => { for (const input of inputs) delete input.dataset.pending; };
    if (value === was) {
      settled();
      return;
    }
    if (value === made) return;
    made = value;
    void model.setField(f.name, value).then((done) => {
      if (done) settled();
      else made = null;
    });
  };
  for (const input of inputs) {
    input.addEventListener("keydown", (event) => {
      const e = event as KeyboardEvent;
      if (e.key === "Enter") {
        e.preventDefault();
        commit();
      } else if (e.key === "Escape") {
        restore();
      }
    });
  }
  wrap.addEventListener("focusout", (event) => {
    const next = (event as FocusEvent).relatedTarget;
    if (redrawing === 0 && !(next instanceof Node && wrap.contains(next))) commit();
  });
  return wrap;
}

/**
 * A data-file field (#160): a menu of the project's data files, which the
 * host keeps in `dataFiles`, the field written as the call that reads the
 * file chosen, by the reader its extension takes; and *Import…*, which asks
 * the host (`folio-import-data`, `detail` the field's name, the inspected
 * file and the call's reader, rest and whether the reader is fixed) to
 * bring a file into the project and set the field to it
 * (`importedSource`, `Inspector.setField`).
 */
function dataFileControl(model: Inspector, f: FormField,
  w: { path: string | null; reader: string | null; rest: string; fixed: boolean }, wrap: HTMLElement, id: string,
  key: string): HTMLElement {
  wrap.classList.add("data-file");
  // Paths as the project holds them; the call's own read from its file.
  const file = model.path ?? "";
  const still = shownNow(model);
  const current = w.path === null ? null : resolvedPath(file, w.path);
  const select = el("select");
  select.id = id;
  select.dataset.key = key;
  const none = el("option", undefined, current === null ? "(none)" : "");
  none.value = "";
  select.append(none);
  // A reader that is the call's own lists only the files it takes.
  const files = new Set(model.dataFiles.filter((path) => !w.fixed || readerFor(path) === w.reader));
  // The file read, though the project does not hold it, stays listed.
  if (current !== null) files.add(current);
  for (const path of [...files].sort()) {
    const option = el("option", undefined, path);
    option.value = path;
    select.append(option);
  }
  select.value = current ?? "";
  select.addEventListener("change", () => {
    if (select.value === (current ?? "") || !still()) return;
    if (select.value === "") {
      if (f.written !== null && !f.written.positional && !f.required) void model.removeField(f.name);
      else select.value = current ?? "";
      return;
    }
    void model.setField(f.name, dataFileSource(pathFrom(file, select.value), w));
  });
  const choose = el("button", undefined, "Import…");
  choose.type = "button";
  choose.dataset.key = `${key}:import`;
  choose.title = "Bring a data file into the project and read it here";
  choose.addEventListener("click", () => {
    if (!still()) return;
    wrap.dispatchEvent(new CustomEvent("folio-import-data", { bubbles: true, composed: true,
      detail: { field: f.name, file, reader: w.reader, rest: w.rest, fixed: w.fixed } }));
  });
  wrap.append(select, choose);
  return wrap;
}

/**
 * A function field (#160): its parameters, and its body as an expression,
 * so that a plot's `fn: x => …` is a formula typed in the form. A body
 * that is a content block (`#animate`'s `t => [..]`, `#live`'s) is
 * edited on the page, and its parameters are shown read-only: the form
 * cannot see the body that reads them, nor the page's edits to it since
 * the form was drawn. Emptying the parameters and the body removes the
 * field, as an empty input does.
 */
function functionControl(model: Inspector, f: FormField, w: { params: string | null; body: string | null; content: boolean },
  wrap: HTMLElement, id: string, key: string): HTMLElement {
  wrap.classList.add("function");
  const params = el("input", "params");
  params.id = id;
  params.dataset.key = `${key}:params`;
  params.value = w.params ?? "";
  params.placeholder = "x";
  params.spellcheck = false;
  params.setAttribute("aria-label", `${f.label}: parameters`);
  const arrow = el("span", "muted", "↦");
  arrow.setAttribute("aria-hidden", "true");
  wrap.append(params, arrow);
  let body: HTMLInputElement | HTMLTextAreaElement | null = null;
  if (w.content) {
    params.readOnly = true;
    wrap.append(el("span", "muted", "its content is edited on the page"));
  } else {
    // A body of several lines keeps its line breaks.
    const lines = (w.body ?? "").split("\n").length;
    body = lines > 1 ? el("textarea", "body") : el("input", "body");
    if (body instanceof HTMLTextAreaElement) body.rows = Math.min(6, lines);
    body.dataset.key = `${key}:body`;
    body.value = w.body ?? "";
    body.placeholder = "x * x";
    body.spellcheck = false;
    body.setAttribute("aria-label", `${f.label}: result`);
    wrap.append(body);
  }
  let made: string | null = null;
  const still = shownNow(model);
  const inputs = body ? [params, body] : [params];
  for (const input of inputs) {
    input.dataset.written = f.written?.text ?? "";
    input.addEventListener("input", () => { input.dataset.pending = ""; });
  }
  const restore = () => {
    params.value = w.params ?? "";
    if (body) body.value = w.body ?? "";
    for (const each of inputs) delete each.dataset.pending;
  };
  const commit = () => {
    if (!params.isConnected || w.content || !still()) return;
    // What was typed stays pending until the core takes it.
    const settled = () => { for (const input of inputs) delete input.dataset.pending; };
    if (f.written !== null && params.value.trim() === "" && body !== null && body.value.trim() === "") {
      // A value given by position, or one the call needs, is edited, not
      // removed: the inputs show it again.
      if (f.written.positional || f.required) {
        restore();
        return;
      }
      if (made === "") return;
      made = "";
      settled();
      void model.removeField(f.name);
      return;
    }
    // An unwritten field's parameters default to the `x` the box shows.
    const given = params.value.trim() === "" && f.written === null ? "x"
      : params.value === (w.params ?? "") ? params.value : typedParams(params.value);
    const value = functionSource(given, body ? body.value : (w.body ?? ""));
    // A body emptied alone is no value: the inputs show the field again.
    if (value === null) {
      if (f.written !== null) restore();
      return;
    }
    const was = w.params !== null && w.body !== null ? functionSource(w.params, w.body) : null;
    if (value === was) {
      settled();
      return;
    }
    if (value === made) return;
    made = value;
    void model.setField(f.name, value).then((done) => {
      // Refused (the model keeps why): the typed text stays pending, to
      // be fixed, and may be written again.
      if (done) settled();
      else made = null;
    });
  };
  for (const input of inputs) {
    input.addEventListener("keydown", (event) => {
      const e = event as KeyboardEvent;
      if (e.key === "Enter" && !(input instanceof HTMLTextAreaElement && e.shiftKey)) {
        e.preventDefault();
        commit();
      } else if (e.key === "Escape") {
        restore();
      }
    });
  }
  // The parameters and the body are one value: written once focus leaves
  // them both, not as each input changes.
  wrap.addEventListener("focusout", (event) => {
    const next = (event as FocusEvent).relatedTarget;
    if (redrawing === 0 && !(next instanceof Node && wrap.contains(next))) commit();
  });
  return wrap;
}

/** `<folio-inspector>`: the element at the caret, its fields and classes. */
export class FolioInspectorElement extends PanelElement<Inspector> {
  constructor() {
    super(`
.crumbs { display: flex; flex-wrap: wrap; align-items: center; }
.crumbs .sep { color: var(--folio-panel-muted, #6a737d); padding: 0 2px; }
.crumbs .current { color: var(--folio-panel-accent, #0969da); font-weight: 600; }
.fields { display: grid; grid-template-columns: max-content 1fr auto; gap: 2px var(--folio-panel-gap, 6px); align-items: center; }
.fields label { white-space: nowrap; }
.fields .help { grid-column: 2 / 4; font-size: 90%; }
.control.function { display: flex; gap: 4px; align-items: center; }
.control.function .params { width: 6em; flex: none; font-family: ui-monospace, monospace; }
.control.function .body { flex: 1; font-family: ui-monospace, monospace; }
.control { display: flex; gap: 2px; align-items: center; min-width: 0; }
.control input:not([type=checkbox]), .control select, .control textarea { flex: 1; min-width: 0; }
.control textarea { font: inherit; resize: vertical; }
.required::after { content: " *"; color: var(--folio-panel-error, #cf222e); }
`);
  }
  protected render(model: Inspector, body: HTMLElement): void {
    const found = model.inspection;
    if (!found) {
      body.append(el("div", "empty", "No element at the caret."));
      return;
    }
    const crumbs = el("nav", "crumbs");
    crumbs.setAttribute("part", "breadcrumb");
    crumbs.setAttribute("aria-label", "Elements around the caret");
    const chain = [...found.ancestors, found.element];
    chain.forEach((e, i) => {
      if (i > 0) crumbs.append(el("span", "sep", "›"));
      const b = el("button", e === found.element ? "current" : undefined, e.name);
      if (e === found.element) b.setAttribute("aria-current", "true");
      // The element shown unpins: the caret's own element is shown again.
      b.addEventListener("click", () => {
        if (e === found.element) return void model.choose(null);
        // As it is written now: an edit may have moved it since.
        const chain = model.inspection ? [...model.inspection.ancestors, model.inspection.element] : [];
        const now = chain.find((x) => (e.node !== null ? x.node === e.node : x.name === e.name && x.range.start === e.range.start));
        if (now) void model.choose(now);
      });
      crumbs.append(b);
    });
    body.append(crumbs);
    const title = el("div", "heading row");
    title.append(el("span", undefined, found.element.name));
    if (found.label) title.append(el("code", "muted", `<${found.label}>`));
    if (found.element.kind) title.append(el("span", "muted", found.element.kind));
    body.append(title);
    if (!found.call) {
      body.append(el("div", "empty", "Written as markup: edit it in the text."));
      return;
    }
    // Text being typed is kept across a redraw only for the same element:
    // a field of another element of the same name starts from its own value.
    const whose = model.key;
    const still = shownNow(model);
    const fields = el("div", "fields");
    fields.setAttribute("part", "fields");
    for (const f of model.form?.fields ?? []) {
      if (f.widget.kind === "hidden") continue;
      const id = `field-${f.name}`;
      const label = el("label", f.required ? "required" : undefined, f.label);
      label.htmlFor = id;
      label.title = f.label === f.name ? f.type : `${f.name}: ${f.type}`;
      const control = fieldControl(model, f, id, `${whose}:${id}`);
      const remove = el("button", "muted", "×");
      remove.title = `Remove ${f.label}`;
      remove.setAttribute("aria-label", `Remove ${f.label}`);
      // A value given by position is edited, not removed.
      remove.hidden = !f.written || f.written.positional;
      remove.addEventListener("click", () => { if (still()) void model.removeField(f.name); });
      fields.append(label, control, remove);
      if (f.help) {
        const help = el("div", "help muted", f.help);
        help.id = `${id}-help`;
        control.querySelector("input, select, textarea")?.setAttribute("aria-describedby", help.id);
        fields.append(help);
      }
    }
    body.append(fields);
    const classes = el("div", "row");
    const label = el("label", undefined, "classes");
    label.htmlFor = "classes";
    const input = el("input");
    input.id = "classes";
    input.dataset.key = `${whose}:classes`;
    input.setAttribute("part", "classes");
    input.value = found.classes.join(" ");
    input.placeholder = "none";
    let made: string | null = null;
    const commit = () => {
      if (!input.isConnected || !still()) return;
      const next = input.value.split(/\s+/).filter(Boolean);
      const text = next.join(" ");
      if (text === found.classes.join(" ") || text === made) return;
      made = text;
      void model.setClasses(next);
    };
    input.addEventListener("keydown", (e) => {
      if (e.key === "Enter") {
        e.preventDefault();
        commit();
      }
    });
    input.addEventListener("change", commit);
    classes.append(label, input);
    body.append(classes);
  }
}

/** `<folio-style-panel>`: the computed style of the inspector's element. */
export class FolioStylePanelElement extends PanelElement<StylePanel> {
  constructor() {
    super(`
.filter { display: flex; gap: var(--folio-panel-gap, 6px); align-items: center; margin-bottom: 4px; }
.filter input[type=search] { flex: 1; }
.prop { display: grid; grid-template-columns: max-content 1fr; gap: 0 var(--folio-panel-gap, 6px); padding: 2px 0;
  border-bottom: 1px solid var(--folio-panel-border, rgba(0,0,0,0.15)); }
.value { font-family: ui-monospace, monospace; }
.decl { grid-column: 1 / -1; font-size: 90%; }
.decl.overridden { text-decoration: line-through; color: var(--folio-panel-muted, #6a737d); }
.decl .override { color: var(--folio-panel-warning, #9a6700); }
`);
  }
  protected render(model: StylePanel, body: HTMLElement): void {
    const filter = el("div", "filter");
    const search = el("input");
    search.type = "search";
    search.dataset.key = "filter";
    search.placeholder = "Filter properties";
    search.setAttribute("aria-label", "Filter properties");
    search.value = model.query;
    search.addEventListener("input", () => model.setFilter({ query: search.value }));
    const declared = el("input");
    declared.type = "checkbox";
    declared.id = "declared";
    declared.checked = model.declaredOnly;
    declared.addEventListener("change", () => model.setFilter({ declaredOnly: declared.checked }));
    const label = el("label", undefined, "set only");
    label.htmlFor = "declared";
    filter.append(search, declared, label);
    body.append(filter);
    const styles = model.styles;
    if (!styles) {
      body.append(el("div", "empty", "No element at the caret."));
      return;
    }
    const groups = model.groups();
    if (groups.length === 0) body.append(el("div", "empty", "No property shown."));
    for (const g of groups) {
      body.append(el("div", "heading", g.group));
      for (const p of g.properties) {
        const row = el("div", "prop");
        row.setAttribute("part", "property");
        row.append(el("span", "name", p.name), el("span", "value", p.value));
        if (p.declaration) row.append(this.decl(model, p.declaration, false));
        else row.append(el("span", "decl muted", p.source));
        for (const d of p.overridden) row.append(this.decl(model, d, true));
        body.append(row);
      }
    }
  }
  private decl(model: StylePanel, d: StyleDeclaration, overridden: boolean): HTMLElement {
    const b = el("button", `decl${overridden ? " overridden" : ""}`);
    b.append(el("span", undefined, d.selector ?? "(the element's own)"), el("span", "muted", ` · ${d.origin}`));
    if (d.override) b.append(el("span", "override", " · local override"));
    if (d.path) b.append(el("span", "muted", ` · ${d.path}`));
    b.disabled = !d.path;
    b.addEventListener("click", () => model.reveal(d));
    return b;
  }
}

/** `<folio-insert-menu>`: elements to insert at the caret. */
export class FolioInsertMenuElement extends PanelElement<InsertMenu> {
  constructor() {
    super(`
input[type=search] { width: 100%; box-sizing: border-box; margin-bottom: 4px; }
.item { display: flex; gap: var(--folio-panel-gap, 6px); width: 100%; }
.item .kind { margin-left: auto; }
`);
  }
  protected render(model: InsertMenu, body: HTMLElement): void {
    const search = el("input");
    search.type = "search";
    search.dataset.key = "search";
    search.placeholder = "Insert an element";
    search.setAttribute("aria-label", "Insert an element");
    search.value = model.query;
    search.addEventListener("input", () => {
      model.setQuery(search.value);
    });
    search.addEventListener("keydown", (e) => {
      const first = model.filtered()[0];
      if (e.key === "Enter" && first) {
        e.preventDefault();
        void model.insert(first);
      }
    });
    body.append(search);
    const list = el("div", "list");
    list.setAttribute("role", "list");
    const groups = model.groups();
    if (groups.length === 0) list.append(el("div", "empty", "No element matches."));
    for (const g of groups) {
      list.append(el("div", "heading muted", g.detail));
      for (const item of g.items) {
        const b = el("button", "item");
        b.setAttribute("part", "item");
        b.setAttribute("role", "listitem");
        b.dataset.name = item.name;
        if (item.entry !== null) {
          b.dataset.entry = item.entry;
          b.append(el("span", undefined, item.label), el("code", "muted", item.name));
        } else {
          b.append(el("code", undefined, item.name));
        }
        b.append(el("span", "kind muted", item.kind));
        b.addEventListener("click", () => void model.insert(item));
        list.append(b);
      }
    }
    body.append(list);
  }
}

/**
 * `<folio-step-strip>`: a deck's slides with a button per step, in a row,
 * or in a column where `--folio-step-strip-direction` is `column`.
 */
export class FolioStepStripElement extends PanelElement<StepStrip> {
  constructor() {
    super(`
.body { display: flex; flex-direction: var(--folio-step-strip-direction, row); gap: var(--folio-panel-gap, 6px); overflow-x: auto; }
.slide { display: flex; flex-direction: column; border: 1px solid var(--folio-panel-border, rgba(0,0,0,0.15)); border-radius: 4px; padding: 2px; min-width: 4em; }
.slide .title { font-size: 85%; max-width: 12em; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.steps { display: flex; gap: 2px; }
.steps button[aria-current] { background: var(--folio-panel-accent, #0969da); color: white; }
`);
  }
  protected render(model: StepStrip, body: HTMLElement): void {
    const slides = model.slides();
    if (slides.length === 0) {
      body.append(el("div", "empty", "No slides in this build."));
      return;
    }
    const current = model.current;
    const drawn = model.manifest;
    for (const s of slides) {
      const box = el("div", "slide");
      box.setAttribute("part", "slide");
      box.append(el("span", "title muted", s.title ?? `Slide ${s.index + 1}`));
      const steps = el("div", "steps");
      for (const p of s.pages) {
        const b = el("button", undefined, p.label);
        b.title = p.kind === "step" ? `Step ${p.step}` : `${p.kind} ${p.label}`;
        if (p.index === current) b.setAttribute("aria-current", "true");
        b.addEventListener("click", () => {
          const now = drawn && pageNow(drawn, p.index, model.manifest);
          if (now) model.choose(now.index);
        });
        steps.append(b);
      }
      box.append(steps);
      body.append(box);
    }
  }
}

/** `<folio-source-pane>`: a file of the session as source, in CodeMirror. */
export class FolioSourcePaneElement extends HTMLElement {
  private view: EditorView | null = null;
  private panelsValue: Panels | null = null;
  private pathValue: string | null = null;
  private stop: (() => void) | null = null;
  private opening = 0;
  /** Extensions a host adds to the pane's own: keymaps, a theme, line numbers. */
  extensions: Extension = [];
  private readonly holder: HTMLDivElement;

  constructor() {
    super();
    const root = this.attachShadow({ mode: "open" });
    const css = el("style");
    css.textContent = ":host { display: block; } .cm-editor { height: 100%; } .holder { height: 100%; }";
    this.holder = el("div", "holder");
    this.holder.setAttribute("part", "editor");
    root.append(css, this.holder);
  }

  /** The panels whose session it edits. */
  get panels(): Panels | null {
    return this.panelsValue;
  }
  set panels(panels: Panels | null) {
    this.panelsValue = panels;
    void this.reopen();
  }

  /** The file it shows. */
  get path(): string | null {
    return this.pathValue;
  }
  set path(path: string | null) {
    this.pathValue = path;
    void this.reopen();
  }

  /** The CodeMirror view, once the file is open. */
  get editor(): EditorView | null {
    return this.view;
  }

  /** Opens another file, or the same again; resolves once it shows. */
  async open(path: string): Promise<void> {
    this.pathValue = path;
    await this.reopen();
  }

  connectedCallback(): void {
    // Moved in the document: open again what it showed.
    if (!this.view) void this.reopen();
  }

  disconnectedCallback(): void {
    // Any open still under way is dropped.
    this.opening++;
    this.close();
  }

  private close(): void {
    this.stop?.();
    this.stop = null;
    this.view?.destroy();
    this.view = null;
  }

  private async reopen(): Promise<void> {
    const n = ++this.opening;
    this.close();
    const panels = this.panelsValue;
    const path = this.pathValue;
    if (!panels || !path) return;
    const state = await openSource(panels, path, this.extensions);
    if (n !== this.opening || !state || !this.isConnected) return;
    this.view = new EditorView({ state, parent: this.holder, root: this.shadowRoot! });
    this.stop = panels.subscribe((event) => {
      if (event.kind === "reveal" && event.path === this.pathValue && this.view) revealBytes(this.view, event.range);
    });
  }
}

/** Defines every panel's element, under its default name, once. */
export function definePanels(): void {
  const define = (name: string, ctor: CustomElementConstructor) => {
    if (!customElements.get(name)) customElements.define(name, ctor);
  };
  define("folio-build-switcher", FolioBuildSwitcherElement);
  define("folio-diagnostics", FolioDiagnosticsElement);
  define("folio-inspector", FolioInspectorElement);
  define("folio-style-panel", FolioStylePanelElement);
  define("folio-insert-menu", FolioInsertMenuElement);
  define("folio-step-strip", FolioStepStripElement);
  define("folio-source-pane", FolioSourcePaneElement);
}

/** Marks a formula box as holding one value or not, with why (#160). */
function flagFormula(input: HTMLInputElement | HTMLTextAreaElement, ok: boolean): void {
  if (ok) {
    input.removeAttribute("aria-invalid");
    if (input.title === ONE_FORMULA_HINT) input.title = "";
  } else {
    input.setAttribute("aria-invalid", "true");
    input.title = ONE_FORMULA_HINT;
  }
}
