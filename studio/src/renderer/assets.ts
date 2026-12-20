// Images and data files brought into a project (#160): the file chosen
// in the main process, written under `assets/` by the core, and for an
// image a figure inserted after the caret's block, its description (alt
// text) and caption asked for first, so that it is accessible from the
// start and no source is written by hand.

/** A string as a Folio string literal writes it. */
export function stringLiteral(text: string): string {
  return `"${text.replace(/\\/gu, "\\\\").replace(/"/gu, "\\\"").replace(/\n/gu, "\\n")}"`;
}

/**
 * Text as markup that shows it as it is, on one line: the characters that
 * start markup escaped, and a list or heading marker at its start.
 */
export function markupText(text: string): string {
  return text.replace(/\s+/gu, " ").trim()
    .replace(/[\\*_#[\]$@<>`~/]/gu, (c) => `\\${c}`)
    .replace(/^[-+=]/u, (c) => `\\${c}`)
    .replace(/^(\d+)([.)])/u, (_, n: string, c: string) => `${n}\\${c}`);
}

/** What the image dialog answers: the description and the caption, which may be empty. */
export interface ImageAnswer { alt: string; caption: string }

/** The dialog that asks for an image's description and caption. */
export class ImageDialog {
  private readonly dialog: HTMLDialogElement;
  private readonly alt: HTMLTextAreaElement;
  private readonly caption: HTMLInputElement;
  private readonly name: HTMLElement;
  private answer: ((value: ImageAnswer | null) => void) | null = null;
  // The closes `finish` made whose `close` events have not come yet: the
  // event comes in a later task, after another request may have opened the
  // dialog again, and must not end that one. Escape's close ends a request.
  private closes = 0;

  constructor(dialog: HTMLDialogElement) {
    this.dialog = dialog;
    this.alt = dialog.querySelector("textarea")!;
    this.caption = dialog.querySelector<HTMLInputElement>("input[name=caption]")!;
    this.name = dialog.querySelector(".image-name")!;
    dialog.querySelector("form")!.addEventListener("submit", (event) => {
      event.preventDefault();
      const submitter = (event as SubmitEvent).submitter as HTMLButtonElement | null;
      const ok = submitter?.value === "insert";
      if (ok && this.alt.value.trim() === "") {
        this.alt.setCustomValidity("Describe the image for readers who cannot see it.");
        this.alt.reportValidity();
        return;
      }
      this.finish(ok ? { alt: this.alt.value.trim(), caption: this.caption.value.trim() } : null);
    });
    this.alt.addEventListener("input", () => this.alt.setCustomValidity(""));
    dialog.addEventListener("close", () => {
      if (this.closes > 0) this.closes -= 1;
      else this.finish(null);
    });
  }

  /** Asks about the image `name`; null where the dialog is cancelled. */
  ask(name: string): Promise<ImageAnswer | null> {
    this.finish(null);
    this.name.textContent = name;
    this.alt.value = "";
    this.caption.value = "";
    if (!this.dialog.open) this.dialog.showModal();
    this.alt.focus();
    return new Promise((resolve) => { this.answer = resolve; });
  }

  private finish(value: ImageAnswer | null): void {
    const answer = this.answer;
    this.answer = null;
    if (this.dialog.open) {
      this.closes += 1;
      this.dialog.close();
    }
    answer?.(value);
  }
}
