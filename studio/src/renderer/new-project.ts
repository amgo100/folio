// New Project (#160): the templates `folio new` writes, offered in a
// dialog. The chosen template goes to the main process, which asks for a
// folder, writes the template there as `folio new` does and opens it.
// It works before the core answers, as opening does: without a core there
// are no templates, and the dialog says so.

/** What the dialog needs of the preload script's bridge. */
export interface NewProjectBridge {
  templates(): Promise<{ name: string; what: string }[]>;
  newProject(name: string): Promise<string | null>;
}

/** The New Project dialog: a radio button per template and Create…. */
export class NewProjectDialog {
  private readonly dialog: HTMLDialogElement;
  private readonly list: HTMLElement;
  private readonly create: HTMLButtonElement;
  private readonly bridge: NewProjectBridge;
  private readonly report: (problem: string) => void;

  constructor(dialog: HTMLDialogElement, bridge: NewProjectBridge, report: (problem: string) => void) {
    this.dialog = dialog;
    this.bridge = bridge;
    this.report = report;
    this.list = dialog.querySelector("[role=radiogroup]")!;
    this.create = dialog.querySelector<HTMLButtonElement>("button[value=create]")!;
    dialog.querySelector("form")!.addEventListener("submit", (event) => {
      event.preventDefault();
      const submitter = (event as SubmitEvent).submitter as HTMLButtonElement | null;
      if (submitter?.value !== "create") {
        dialog.close();
        return;
      }
      const chosen = this.list.querySelector<HTMLInputElement>("input:checked")?.value;
      dialog.close();
      if (chosen) void this.make(chosen);
    });
  }

  /** Shows the dialog, the first template chosen. */
  async open(): Promise<void> {
    const templates = await this.bridge.templates();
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
    if (!this.dialog.open) this.dialog.showModal();
    this.list.querySelector<HTMLInputElement>("input:checked")?.focus();
  }

  private async make(name: string): Promise<void> {
    const problem = await this.bridge.newProject(name);
    if (problem) this.report(problem);
  }
}
