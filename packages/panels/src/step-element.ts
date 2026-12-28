// The step editor as a web component, themed as the other panels are
// (`element.ts`; SPEC §10.7, §12.4):
//
//   <folio-step-editor>   StepEditor: the steps of the slide shown, each a
//                         column with the badges of the controls that start
//                         there; a badge dragged to another column moves the
//                         control to that step, and a chosen badge shows its
//                         steps and effects for editing. Below them, the
//                         samples of the live region the inspector shows.
//
// A column's heading previews its step. Badges are buttons: a click
// chooses one, and with a badge chosen, Alt+Left and Alt+Right move it a
// step (dragging without a pointer). Steps and effects are written as the
// source writes them (`2-`, `1,3-4`; `fade`, `wipe(from: left)`); Enter or
// leaving a field makes the edit, and an empty effect takes it away.
// Parts: `step` (a column), `badge`, `control` (the chosen control's
// fields), `samples`.

import { el, PanelElement } from "./element.ts";
import { slideNow } from "./models.ts";
import { EFFECTS, type EffectProperty, type Sample, type StepControl, type StepEditor } from "./step-edit.ts";

const STYLE = `
.steps { display: flex; gap: var(--folio-panel-gap, 6px); overflow-x: auto; padding-bottom: 2px; }
.step { display: flex; flex-direction: column; gap: 2px; min-width: 5em; border: 1px solid var(--folio-panel-border, rgba(0,0,0,0.15)); border-radius: 4px; padding: 2px; }
.step.over { outline: 2px dashed var(--folio-panel-accent, #0969da); }
.step > .head { font-size: 85%; }
.badge { font-size: 85%; text-align: start; cursor: grab; }
.badge[disabled] { cursor: default; }
.badge[aria-pressed=true] { background: var(--folio-panel-accent, #0969da); color: white; }
.field { display: grid; grid-template-columns: minmax(8em, max-content) 1fr; gap: 0 var(--folio-panel-gap, 6px); align-items: center; }
.field input, table input { font-family: ui-monospace, monospace; }
table { border-collapse: collapse; width: 100%; }
td, th { padding: 1px 2px; text-align: start; font-weight: normal; }
td input { width: 100%; box-sizing: border-box; }
.error { color: var(--folio-panel-error, #cf222e); padding: 2px 0; }
`;

/** A text field that makes its edit on Enter or when left with another value. */
function field(key: string, value: string, label: string, onSet: (value: string) => void): HTMLInputElement {
  const input = el("input");
  input.dataset.key = key;
  input.value = value;
  input.setAttribute("aria-label", label);
  let committed = value;
  const set = () => {
    const next = input.value.trim();
    if (next === committed) return;
    committed = next;
    onSet(next);
  };
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter") set();
    else if (e.key === "Escape") input.value = committed;
  });
  input.addEventListener("change", set);
  return input;
}

/** What a badge says: the control's kind and its steps. */
function badgeText(control: StepControl): string {
  const kind = control.kind === "steps" ? "steps:" : control.kind === "paused" ? "after pause" : `#${control.kind}`;
  return `${kind} ${control.steps}`;
}

function sameControl(a: StepControl | null, b: StepControl): boolean {
  return a !== null && a.kind === b.kind && a.place?.path === b.place?.path
    && a.place?.range.start === b.place?.range.start;
}

/** `<folio-step-editor>`: the steps of the slide shown, their controls, effects and a live region's samples. */
export class FolioStepEditorElement extends PanelElement<StepEditor> {
  constructor() {
    super(STYLE);
  }
  protected render(model: StepEditor, body: HTMLElement): void {
    if (model.error) body.append(el("div", "error", model.error));
    const index = model.currentSlide();
    const slide = index === null ? null : model.slide(index);
    if (!slide) {
      body.append(el("div", "empty", model.slides.length === 0 ? "No slides in this build." : "No slide shown."));
    } else {
      body.append(this.columns(model, slide.index, slide.steps));
      const chosen = model.selected;
      // Named by its place among the slide's controls, which edits elsewhere do not move.
      const at = chosen ? slide.controls.findIndex((c) => sameControl(chosen, c)) : -1;
      if (chosen && at >= 0) body.append(this.control(model, chosen, `${slide.index}:${at}`, slide.steps));
    }
    if (model.live) body.append(this.samples(model));
  }

  private columns(model: StepEditor, slide: number, steps: number): HTMLElement {
    const row = el("div", "steps");
    const drawn = model.panels.steps.manifest;
    for (let step = 1; step <= Math.max(steps, 1); step++) {
      const column = el("div", "step");
      column.setAttribute("part", "step");
      column.dataset.step = String(step);
      const head = el("button", "head", `Step ${step}`);
      head.title = `Show step ${step}`;
      head.addEventListener("click", () => {
        // The slide it was drawn for, wherever it stands by now.
        const now = drawn && slideNow(drawn, slide, model.panels.steps.manifest);
        if (now !== null) model.preview(now, step);
      });
      column.append(head);
      for (const control of model.badges(slide, step)) column.append(this.badge(model, control, steps));
      column.addEventListener("dragover", (e) => {
        if (!e.dataTransfer?.types.includes("application/x-folio-step")) return;
        e.preventDefault();
        column.classList.add("over");
      });
      column.addEventListener("dragleave", () => column.classList.remove("over"));
      column.addEventListener("drop", (e) => {
        column.classList.remove("over");
        const control = this.dragged;
        this.dragged = null;
        if (!control) return;
        e.preventDefault();
        void model.moveTo(control, step);
      });
      row.append(column);
    }
    return row;
  }

  /** The control a badge drag carries; the data transfer only names it. */
  private dragged: StepControl | null = null;

  private badge(model: StepEditor, control: StepControl, steps: number): HTMLElement {
    const badge = el("button", "badge", badgeText(control));
    badge.setAttribute("part", "badge");
    // Kept focused as the editor draws again, so keys go on moving it.
    badge.dataset.key = `badge:${control.kind}:${control.place?.path}:${control.place?.range.start}`;
    badge.setAttribute("aria-pressed", String(sameControl(model.selected, control)));
    const movable = model.movable(control);
    badge.title = movable ? "Drag to another step, or choose to edit" : "Its steps follow from where it is written";
    badge.draggable = movable;
    badge.addEventListener("click", () => model.select(sameControl(model.selected, control) ? null : control));
    badge.addEventListener("dragstart", (e) => {
      this.dragged = control;
      e.dataTransfer?.setData("application/x-folio-step", `${control.place?.path}:${control.place?.range.start}`);
      if (e.dataTransfer) e.dataTransfer.effectAllowed = "move";
    });
    badge.addEventListener("keydown", (e) => {
      if (!movable || !e.altKey || (e.key !== "ArrowLeft" && e.key !== "ArrowRight")) return;
      e.preventDefault();
      const to = control.first + (e.key === "ArrowLeft" ? -1 : 1);
      if (to >= 1 && to <= Math.max(steps, control.first) + 1) void model.moveTo(control, to);
    });
    return badge;
  }

  private control(model: StepEditor, control: StepControl, name: string, steps: number): HTMLElement {
    const box = el("div", "control");
    box.setAttribute("part", "control");
    box.append(el("div", "heading", badgeText(control)));
    const key = `control:${name}`;
    const stepsRow = el("label", "field");
    const stepsInput = field(`${key}:steps`, control.steps, "Steps", (v) => void model.setSteps(control, v));
    stepsInput.disabled = !model.movable(control);
    stepsInput.title = `Steps of this slide: 1–${steps}`;
    stepsRow.append(el("span", undefined, "Steps"), stepsInput);
    box.append(stepsRow);
    const values: Record<EffectProperty, string | null> = {
      entrance: control.entrance, exit: control.exit, "emphasis-effect": control.emphasis,
    };
    for (const property of EFFECTS) {
      const row = el("label", "field");
      const input = field(`${key}:${property}`, values[property] ?? "", property,
        (v) => void model.setEffect(control, property, v === "" ? null : v));
      input.placeholder = "none";
      input.disabled = control.place === null;
      row.append(el("span", undefined, property), input);
      box.append(row);
    }
    return box;
  }

  private samples(model: StepEditor): HTMLElement {
    const live = model.live!;
    const box = el("div", "samples");
    box.setAttribute("part", "samples");
    box.append(el("div", "heading", "Samples"));
    const place = { path: live.region.path, offset: live.region.range.start, end: live.region.range.end };
    if (live.samples === null) {
      box.append(el("div", "muted", "Its samples are not written as values; edit them in the source."));
      return box;
    }
    const params = live.params;
    const rows = live.samples.map((s) => new Map(s));
    const write = () => {
      const samples: Sample[] = rows.map((row) => params.flatMap((p): [string, string][] => {
        const v = row.get(p);
        return v === undefined || v === "" ? [] : [[p, v]];
      })).filter((s) => s.length > 0);
      void model.setSamples(place, samples);
    };
    const table = el("table");
    const head = el("tr");
    for (const p of params) head.append(el("th", undefined, p));
    head.append(el("th"));
    table.append(head);
    // The samples, then a blank row: a value written there adds a sample.
    [...rows, new Map<string, string>()].forEach((row, i) => {
      const fresh = i === rows.length;
      const tr = el("tr");
      for (const p of params) {
        const td = el("td");
        const input = field(`sample:${model.panels.inspector.key}:${i}:${p}`, row.get(p) ?? "", fresh ? `${p} in a new sample` : `${p} in sample ${i + 1}`, (v) => {
          if (v === "") row.delete(p);
          else row.set(p, v);
          if (fresh && !rows.includes(row)) {
            if (row.size === 0) return;
            rows.push(row);
          }
          write();
        });
        if (fresh) input.placeholder = "new";
        td.append(input);
        tr.append(td);
      }
      const td = el("td");
      if (!fresh) {
        const remove = el("button", undefined, "Remove");
        remove.setAttribute("aria-label", `Remove sample ${i + 1}`);
        remove.addEventListener("click", () => {
          rows.splice(i, 1);
          write();
        });
        td.append(remove);
      }
      tr.append(td);
      table.append(tr);
    });
    box.append(table);
    return box;
  }
}

/** Registers `<folio-step-editor>`, once. */
export function defineStepEditor(): void {
  if (!customElements.get("folio-step-editor")) customElements.define("folio-step-editor", FolioStepEditorElement);
}
