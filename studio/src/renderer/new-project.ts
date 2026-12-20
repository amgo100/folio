// New Project (#160): the templates `folio new` writes, offered in a
// dialog, with the first-party components a project can declare beside
// those its template declares (D-1562-6). The chosen template and
// components go to the main process, which asks for a folder, writes the
// template there as `folio new` does, the components declared in its
// manifest, and opens it. It works before the core answers, as opening
// does: without a core there are no templates, and the dialog says so.

import type { DeclarableComponent } from "../shared/messages.ts";

/** What the dialog needs of the preload script's bridge. */
export interface NewProjectBridge {
  templates(): Promise<{ name: string; what: string; declares?: string[] }[]>;
  components?(): Promise<DeclarableComponent[]>;
  newProject(name: string, components?: string[]): Promise<string | null>;
}

/** A few names of a list, the rest counted: "question, part, answer and 2 more". */
function some(names: string[]): string {
  const shown = names.slice(0, 3).join(", ");
  return names.length > 3 ? `${shown} and ${names.length - 3} more` : shown;
}

/** What a component offers, in a few words, as its line in the list says it. */
export function describe(component: DeclarableComponent): string {
  const parts: string[] = [];
  if (component.elements.length > 0) parts.push(`${component.elements.length === 1 ? "element" : "elements"} ${some(component.elements)}`);
  else if (component.properties.length > 0) parts.push(`${component.properties.length === 1 ? "property" : "properties"} ${some(component.properties)}`);
  if (component.constants > 0) parts.push(`${component.constants} named ${component.constants === 1 ? "constant" : "constants"}`);
  return parts.join("; ");
}

/**
 * The New Project dialog: a radio button per template, a checkbox per
 * component, and Create…. A component the chosen template declares is
 * ticked and cannot be unticked; the others keep what the person ticked
 * when another template is chosen.
 */
export class NewProjectDialog {
  private readonly dialog: HTMLDialogElement;
  private readonly list: HTMLElement;
  private readonly componentList: HTMLElement | null;
  private templates: { name: string; declares: string[] }[] = [];
  /** The components the person ticked. */
  private readonly ticked = new Set<string>();
  private readonly create: HTMLButtonElement;
  private readonly bridge: NewProjectBridge;
  private readonly report: (problem: string) => void;

  constructor(dialog: HTMLDialogElement, bridge: NewProjectBridge, report: (problem: string) => void) {
    this.dialog = dialog;
    this.bridge = bridge;
    this.report = report;
    this.list = dialog.querySelector("[role=radiogroup]")!;
    this.componentList = dialog.querySelector(".component-list");
    this.list.addEventListener("change", () => this.markDeclared());
    this.componentList?.addEventListener("change", (event) => {
      const box = event.target as HTMLInputElement;
      if (box.disabled) return;
      if (box.checked) this.ticked.add(box.value);
      else this.ticked.delete(box.value);
    });
    this.create = dialog.querySelector<HTMLButtonElement>("button[value=create]")!;
    dialog.querySelector("form")!.addEventListener("submit", (event) => {
      event.preventDefault();
      const submitter = (event as SubmitEvent).submitter as HTMLButtonElement | null;
      if (submitter?.value !== "create") {
        dialog.close();
        return;
      }
      const chosen = this.list.querySelector<HTMLInputElement>("input:checked")?.value;
      // Those the template declares itself are its manifest's already.
      const declares = this.templates.find((t) => t.name === chosen)?.declares ?? [];
      const components = [...(this.componentList?.querySelectorAll<HTMLInputElement>("input:checked") ?? [])]
        .map((box) => box.value).filter((name) => !declares.includes(name));
      dialog.close();
      if (chosen) void this.make(chosen, components);
    });
  }

  /** Shows the dialog, the first template chosen and no component ticked. */
  async open(): Promise<void> {
    const [templates, components] = await Promise.all([
      this.bridge.templates(),
      this.bridge.components?.() ?? Promise.resolve([]),
    ]);
    this.templates = templates.map((t) => ({ name: t.name, declares: t.declares ?? [] }));
    this.ticked.clear();
    this.showComponents(components);
    this.list.replaceChildren(...templates.map((t, i) => {
      const label = document.createElement("label");
      const input = document.createElement("input");
      input.type = "radio";
      input.name = "template";
      input.value = t.name;
      input.checked = i === 0;
      const name = document.createElement("strong");
      name.textContent = t.name[0]!.toUpperCase() + t.name.slice(1);
      label.append(input, name, ` — ${t.what}`);
      return label;
    }));
    if (templates.length === 0) {
      const none = document.createElement("p");
      none.textContent = "The Folio core offers no templates.";
      this.list.append(none);
    }
    this.create.disabled = templates.length === 0;
    this.markDeclared();
    if (!this.dialog.open) this.dialog.showModal();
    this.list.querySelector<HTMLInputElement>("input:checked")?.focus();
  }

  /** A checkbox per component, with what it offers; the list hidden when there are none. */
  private showComponents(components: DeclarableComponent[]): void {
    const list = this.componentList;
    if (!list) return;
    list.replaceChildren(...components.map((c) => {
      const label = document.createElement("label");
      const box = document.createElement("input");
      box.type = "checkbox";
      box.value = c.name;
      const name = document.createElement("strong");
      name.textContent = c.name;
      const what = document.createElement("span");
      what.className = "what";
      what.textContent = describe(c);
      const declared = document.createElement("span");
      declared.className = "declared";
      label.append(box, name, " ", what, declared);
      return label;
    }));
    const set = list.closest("fieldset");
    if (set) set.hidden = components.length === 0;
  }

  /** Ticks and locks the components the chosen template declares; the rest as the person ticked them. */
  private markDeclared(): void {
    const chosen = this.list.querySelector<HTMLInputElement>("input:checked")?.value;
    const declares = this.templates.find((t) => t.name === chosen)?.declares ?? [];
    for (const box of this.componentList?.querySelectorAll<HTMLInputElement>("input[type=checkbox]") ?? []) {
      const declared = declares.includes(box.value);
      box.disabled = declared;
      box.checked = declared || this.ticked.has(box.value);
      const note = box.parentElement?.querySelector(".declared");
      if (note) note.textContent = declared ? " (declared by the template)" : "";
    }
  }

  private async make(name: string, components: string[]): Promise<void> {
    const problem = await this.bridge.newProject(name, components);
    if (problem) this.report(problem);
  }
}
