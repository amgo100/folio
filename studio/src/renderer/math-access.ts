// What the maths editor on the pages gives a keyboard and a screen reader
// besides its keys (SPEC §12.4, "Editing objects": Math and "Accessibility
// and platforms"; #155, #164):
//
// - `MathAnnouncer`: a polite live region that says the formula opened, in
//   words (`Project.formulaSpeech`, `folio_math::speech`), and where its
//   caret goes as it moves ("in the denominator, after 2"). The formula's
//   speech comes from the build, so it is said again only once the pages
//   are laid out after an edit, and only where it changed.
// - `MathSourceBar`: inline source editing of the formula open, a text
//   field docked under the pages. A formula written in LaTeX opens in it,
//   since the maths editor edits only native math by structure; F2
//   toggles it for any other. Each change of the field is written as the
//   formula's source; Enter goes back to structure where the source reads
//   as a formula again, and Escape closes the formula.

/** A visually hidden, polite live region of the window. */
export class MathAnnouncer {
  readonly element: HTMLElement;
  private said = "";

  constructor(parent: HTMLElement = document.body) {
    const region = document.createElement("div");
    region.id = "math-speech";
    region.setAttribute("role", "status");
    region.setAttribute("aria-live", "polite");
    region.setAttribute("aria-atomic", "true");
    Object.assign(region.style, {
      position: "absolute", width: "1px", height: "1px", overflow: "hidden",
      clip: "rect(0 0 0 0)", clipPath: "inset(50%)", whiteSpace: "nowrap",
    });
    parent.append(region);
    this.element = region;
  }

  /** Says `text`; the same text twice in a row is said again. */
  say(text: string): void {
    if (!text) return;
    // A live region speaks a change of its text: the same text again is
    // made different by a zero-width space.
    this.said = text === this.said.replace(/\u200b$/u, "") && !this.said.endsWith("\u200b") ? `${text}\u200b` : text;
    this.element.textContent = this.said;
  }

  /** Says nothing more. */
  clear(): void {
    this.said = "";
    this.element.textContent = "";
  }

  dispose(): void {
    this.element.remove();
  }
}

/** What the source bar calls of the formula it edits. */
export interface MathSourceTarget {
  /** Writes the formula's source between its dollars; whether it was taken. */
  edit(source: string): Promise<boolean>;
  /** Goes back to structure (Enter); whether it could. */
  structure(): Promise<boolean>;
  /** Closes the formula (Escape). */
  close(): void;
}

/** The text field of a formula's source, docked under the pages. */
export class MathSourceBar {
  readonly element: HTMLElement;
  readonly input: HTMLInputElement;
  private readonly note: HTMLElement;
  private target: MathSourceTarget | null = null;
  /** Changes are written one after another. */
  private queue: Promise<unknown> = Promise.resolve();
  private waiting = 0;
  private readonly onError: (e: unknown) => void;

  constructor(parent: HTMLElement = document.body, onError: (e: unknown) => void = () => {}) {
    this.onError = onError;
    const bar = document.createElement("div");
    bar.id = "math-source";
    bar.setAttribute("role", "group");
    bar.setAttribute("aria-label", "Formula source");
    bar.hidden = true;
    Object.assign(bar.style, {
      position: "fixed", left: "0", right: "0", bottom: "0", zIndex: "20", display: "flex", gap: "0.5em",
      alignItems: "center", padding: "0.4em 0.8em", background: "Canvas", color: "CanvasText",
      borderTop: "1px solid GrayText", font: "inherit",
    });
    const label = document.createElement("label");
    label.textContent = "Formula source";
    label.htmlFor = "math-source-input";
    const input = document.createElement("input");
    input.id = "math-source-input";
    input.type = "text";
    input.spellcheck = false;
    input.autocomplete = "off";
    Object.assign(input.style, { flex: "1", fontFamily: "monospace" });
    const note = document.createElement("span");
    note.id = "math-source-note";
    input.setAttribute("aria-describedby", note.id);
    bar.append(label, input, note);
    parent.append(bar);
    this.element = bar;
    this.input = input;
    this.note = note;
    input.addEventListener("input", () => {
      const target = this.target;
      const source = input.value;
      this.run(async () => {
        if (this.target !== target || !target) return;
        const taken = await target.edit(source);
        if (this.target === target) input.setAttribute("aria-invalid", taken ? "false" : "true");
      });
    });
    input.addEventListener("keydown", (e) => {
      const target = this.target;
      if (!target) return;
      if (e.key === "Escape") {
        e.preventDefault();
        target.close();
      } else if (e.key === "Enter") {
        e.preventDefault();
        this.run(() => target.structure());
      }
    });
  }

  private run(task: () => Promise<unknown>): void {
    this.waiting += 1;
    this.queue = this.queue.then(task).catch(this.onError).finally(() => { this.waiting -= 1; });
  }

  /** Whether changes typed in the field still wait to be written. */
  get busy(): boolean {
    return this.waiting > 0;
  }

  /** Resolves once every change typed so far is written. */
  async drained(): Promise<void> {
    while (this.waiting > 0) await this.queue;
  }

  /** Whether the bar is shown. */
  get shown(): boolean {
    return !this.element.hidden;
  }

  /**
   * Shows the source of a formula, giving it the keyboard unless `focus` is
   * false (the formula read again after an edit made elsewhere); `tex` says
   * Enter cannot go back to structure.
   */
  show(target: MathSourceTarget, source: string, tex: boolean, focus = true): void {
    this.target = target;
    this.input.value = source;
    this.input.removeAttribute("aria-invalid");
    this.note.textContent = tex
      ? "LaTeX: Escape closes."
      : "Enter edits by structure again; Escape closes.";
    this.element.hidden = false;
    if (focus) this.input.focus();
  }

  /** Hides the bar; the next changes of its field write nothing. */
  hide(): void {
    this.target = null;
    this.element.hidden = true;
  }

  dispose(): void {
    this.hide();
    this.element.remove();
  }
}
