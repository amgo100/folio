// A dialog that asks for a line of text or to confirm a step (#1568), for
// the Files tab's new files, renames and deletions: Electron's renderer has
// no `prompt` and its `confirm` blocks the window.

export class AskDialog {
  private readonly form: HTMLFormElement;
  private readonly title: HTMLElement;
  private readonly input: HTMLInputElement;
  private readonly ok: HTMLButtonElement;
  private readonly dialog: HTMLDialogElement;

  constructor(dialog: HTMLDialogElement) {
    this.dialog = dialog;
    this.form = dialog.querySelector("form")!;
    this.title = dialog.querySelector("h2")!;
    this.input = dialog.querySelector("input")!;
    this.ok = dialog.querySelector("button[value=ok]")!;
  }

  /**
   * Asks for a line of text, `value` filled in: the text, or null where the
   * person cancels; an `optional` answer may be left empty, and is
   * chosen whole, ready to type over.
   */
  ask(question: string, value: string, optional = false): Promise<string | null> {
    return this.open(question, value, "OK", optional).then((ok) => (ok ? this.input.value : null));
  }

  /** Asks to confirm a step, named on its button. */
  confirm(question: string, action = "Delete"): Promise<boolean> {
    return this.open(question, null, action);
  }

  private open(question: string, value: string | null, action: string, optional = false): Promise<boolean> {
    this.title.textContent = question;
    this.input.hidden = value === null;
    this.input.required = value !== null && !optional;
    this.input.value = value ?? "";
    this.ok.textContent = action;
    this.ok.classList.toggle("danger", value === null);
    this.dialog.returnValue = "";
    this.dialog.showModal();
    // An optional answer (an object's alt text or width) chosen whole.
    if (value !== null && optional) this.input.select();
    else if (value !== null) {
      // The name before its extension chosen, ready to type over.
      const dot = value.lastIndexOf(".");
      const slash = value.lastIndexOf("/");
      this.input.setSelectionRange(slash + 1, dot > slash + 1 ? dot : value.length);
    } else this.ok.focus();
    return new Promise((resolve) => {
      this.dialog.addEventListener("close", () => resolve(this.dialog.returnValue === "ok"), { once: true });
    });
  }
}
