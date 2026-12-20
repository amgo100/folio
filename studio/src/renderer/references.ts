// Cross-references (#160): a label chosen from those the build shows, not
// typed. The dialog lists them in document order with their element and
// number; the reference is written `@label` where markup reads it as one,
// else `#ref(<label>)`, and `#ref(<label>, form: "page")` for the page.

/** A label as `Project.labels` answers it. */
export interface LabelEntry {
  label: string;
  /** Whether the build shows what it labels; the rest are listed so that no label takes their names. */
  shown: boolean;
  element: string | null;
  number: string | null;
  path: string | null;
  line: number | null;
  /** The byte of that file it is written at, which a rename names. */
  byte: number | null;
  /** How many references, `ref` fields, triggers and id selectors name it. */
  references: number;
}

/** What a reference shows: its target's number, or the page it is on. */
export type ReferenceForm = "number" | "page";

/** A label as a list shows it: `Figure 2 · fig:wave`. */
export function describe(entry: LabelEntry): string {
  const element = entry.element ?? "label";
  const name = element.split(".").pop() ?? element;
  const word = name.charAt(0).toUpperCase() + name.slice(1).replace(/-/gu, " ");
  return `${word}${entry.number ? ` ${entry.number}` : ""} · ${entry.label}`;
}

/** Whether a character continues a label, so that `@label` would run into it. */
const LABEL_CHAR = /[\p{L}\p{N}_:-]/u;

/**
 * The markup of a reference to `label` written between `before` and
 * `after`, the text before the place and after it: `@label`
 * where it reads as one, else the call, ended by `;` where a bracket or a
 * parenthesis after it would read as its argument. Throws after an
 * escaping backslash, which would make the reference text.
 */
export function referenceMarkup(label: string, form: ReferenceForm, before: string, after: string): string {
  if (/(^|[^\\])(\\\\)*\\$/u.test(before)) throw new Error("A reference cannot follow a backslash, which would escape it.");
  const last = [...before].pop() ?? "";
  const next = [...after][0] ?? "";
  const plain = /^[\p{L}\p{N}_][\p{L}\p{N}_:-]*$/u.test(label) && !/[:-]$/u.test(label);
  const runs = (next !== "" && LABEL_CHAR.test(next)) || (last !== "" && /[\p{L}\p{N}_]/u.test(last));
  // `@label[..]` takes a supplement, and a call its arguments.
  const end = /^[[(;]/u.test(after) ? ";" : "";
  if (plain && !runs && !end && form === "number") return `@${label}`;
  // And `#ref(..).name` a field of it.
  const call = form === "page" ? `#ref(<${label}>, form: "page")` : `#ref(<${label}>)`;
  return `${call}${end || (next === "." ? ";" : "")}`;
}

/** The dialog that lists the labels. */
export class ReferenceDialog {
  private readonly dialog: HTMLDialogElement;
  private readonly filter: HTMLInputElement;
  private readonly list: HTMLSelectElement;
  private entries: LabelEntry[] = [];
  private answer: ((value: { label: string; form: ReferenceForm } | null) => void) | null = null;
  private closes = 0;

  constructor(dialog: HTMLDialogElement) {
    this.dialog = dialog;
    this.filter = dialog.querySelector<HTMLInputElement>("input[type=search]")!;
    this.list = dialog.querySelector("select")!;
    this.filter.addEventListener("input", () => this.draw());
    this.filter.addEventListener("keydown", (e) => {
      if (e.key === "ArrowDown") {
        e.preventDefault();
        this.list.focus();
      }
    });
    // Enter inserts the label chosen, from the filter as from the list.
    for (const field of [this.filter, this.list] as HTMLElement[]) {
      field.addEventListener("keydown", (event) => {
        if (event.key !== "Enter" || event.isComposing) return;
        event.preventDefault();
        dialog.querySelector<HTMLButtonElement>("button[value=insert]")!.click();
      });
    }
    this.list.addEventListener("dblclick", () => dialog.querySelector<HTMLButtonElement>("button[value=insert]")!.click());
    dialog.querySelector("form")!.addEventListener("submit", (event) => {
      event.preventDefault();
      const submitter = (event as SubmitEvent).submitter as HTMLButtonElement | null;
      const label = this.list.value;
      const form = (dialog.querySelector<HTMLInputElement>("input[name=form]:checked")?.value ?? "number") as ReferenceForm;
      this.finish(submitter?.value === "insert" && label ? { label, form } : null);
    });
    dialog.addEventListener("close", () => {
      if (this.closes > 0) this.closes -= 1;
      else this.finish(null);
    });
  }

  /** Lists `entries`; answers the label chosen and the form, or null. */
  ask(entries: LabelEntry[]): Promise<{ label: string; form: ReferenceForm } | null> {
    this.finish(null);
    this.entries = entries.filter((e) => e.shown);
    this.filter.value = "";
    const number = this.dialog.querySelector<HTMLInputElement>("input[name=form][value=number]");
    if (number) number.checked = true;
    this.draw();
    if (!this.dialog.open) this.dialog.showModal();
    this.filter.focus();
    return new Promise((resolve) => { this.answer = resolve; });
  }

  private draw(): void {
    const q = this.filter.value.trim().toLowerCase();
    const shown = this.entries.filter((e) => !q || describe(e).toLowerCase().includes(q));
    this.list.replaceChildren(...shown.map((e) => {
      const option = document.createElement("option");
      option.value = e.label;
      option.textContent = describe(e);
      if (e.path) option.title = `${e.path}${e.line ? `:${e.line}` : ""}`;
      return option;
    }));
    if (shown.length > 0) this.list.selectedIndex = 0;
    else {
      const none = document.createElement("option");
      none.disabled = true;
      none.textContent = this.entries.length === 0 ? "Nothing in the document has a label yet." : "No label matches.";
      this.list.append(none);
    }
  }

  private finish(value: { label: string; form: ReferenceForm } | null): void {
    const answer = this.answer;
    this.answer = null;
    if (this.dialog.open) {
      this.closes += 1;
      this.dialog.close();
    }
    answer?.(value);
  }
}

/** A label for an element, as a person might type it: `fig wave 2` becomes `fig-wave-2`. */
export function labelFrom(text: string): string {
  return text.trim().normalize("NFC").replace(/\s+/gu, "-").replace(/[^\p{L}\p{N}_:-]/gu, "")
    .replace(/^[^\p{L}\p{N}_]+/u, "").replace(/[:-]+$/u, "");
}

/** The dialog that names an element's label: answers the label, `""` to remove it, or null. */
export class LabelDialog {
  private readonly dialog: HTMLDialogElement;
  private readonly input: HTMLInputElement;
  private readonly what: HTMLElement;
  private answer: ((value: string | null) => void) | null = null;
  private closes = 0;

  constructor(dialog: HTMLDialogElement) {
    this.dialog = dialog;
    this.input = dialog.querySelector("input")!;
    this.what = dialog.querySelector(".label-element")!;
    dialog.querySelector("form")!.addEventListener("submit", (event) => {
      event.preventDefault();
      const submitter = (event as SubmitEvent).submitter as HTMLButtonElement | null;
      const value = submitter?.value;
      if (value === "set") {
        const label = labelFrom(this.input.value);
        if (!label) {
          this.input.setCustomValidity("A label needs a letter or a digit.");
          this.input.reportValidity();
          return;
        }
        this.finish(label);
      } else {
        this.finish(value === "remove" ? "" : null);
      }
    });
    this.input.addEventListener("input", () => this.input.setCustomValidity(""));
    // Enter sets the label typed (the form's first button removes it).
    this.input.addEventListener("keydown", (event) => {
      if (event.key !== "Enter" || event.isComposing) return;
      event.preventDefault();
      dialog.querySelector<HTMLButtonElement>("button[value=set]")!.click();
    });
    dialog.addEventListener("close", () => {
      if (this.closes > 0) this.closes -= 1;
      else this.finish(null);
    });
  }

  /** Asks for the label of `element`, which has `label` now. */
  ask(element: string, label: string | null): Promise<string | null> {
    this.finish(null);
    this.what.textContent = element;
    this.input.value = label ?? "";
    this.dialog.querySelector<HTMLButtonElement>("button[value=remove]")!.hidden = label === null;
    if (!this.dialog.open) this.dialog.showModal();
    this.input.select();
    return new Promise((resolve) => { this.answer = resolve; });
  }

  private finish(value: string | null): void {
    const answer = this.answer;
    this.answer = null;
    if (this.dialog.open) {
      this.closes += 1;
      this.dialog.close();
    }
    answer?.(value);
  }
}
