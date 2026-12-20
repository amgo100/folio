// The document's properties (#160): the fields of the entry file's
// `#doc(..)` call, its title and subject, which the PDF's metadata, the
// Office files' properties and page furniture read. The dialog shows them
// as text and writes them back as the call's fields, or writes the call
// at the top of the entry file where there is none.

import { markupText, stringLiteral } from "./assets.ts";

/** A field of `#doc` as the inspector reads it: its written source text, or null. */
export interface DocFields { title: string | null; subject: string | null }

/** The properties as the dialog shows and answers them. */
export interface DocProperties { title: string; subject: string }

/** The text a title's source shows in the dialog: a content block's markup, else the source. */
export function titleText(source: string | null): string {
  if (source === null) return "";
  const m = /^\[([\s\S]*)\]$/u.exec(source.trim());
  return m ? m[1]! : source;
}

/** The text a subject's source shows: a plain string literal's value, else the source. */
export function subjectText(source: string | null): string {
  if (source === null) return "";
  const s = source.trim();
  if (/^"(?:[^"\\]|\\["\\n])*"$/u.test(s)) {
    return s.slice(1, -1).replace(/\\(["\\n])/gu, (_, c: string) => (c === "n" ? "\n" : c));
  }
  return source;
}

/** A field's change: its new source text, null to remove it, or undefined to leave it. */
export type FieldChange = string | null | undefined;

/** What the answer changes of the fields written now: each as `FieldChange`. */
export function docChanges(now: DocFields, answer: DocProperties): { title: FieldChange; subject: FieldChange } {
  const title = answer.title.trim();
  const subject = answer.subject.trim();
  return {
    title: title === titleText(now.title).trim() ? undefined : title === "" ? null : `[${markupText(title)}]`,
    subject: subject === subjectText(now.subject).trim() ? undefined : subject === "" ? null : stringLiteral(subject),
  };
}

/** The `#doc(..)` call that a file without one starts with, or null where nothing is given. */
export function docCall(answer: DocProperties): string | null {
  const fields: string[] = [];
  if (answer.title.trim()) fields.push(`title: [${markupText(answer.title)}]`);
  if (answer.subject.trim()) fields.push(`subject: ${stringLiteral(answer.subject.trim())}`);
  return fields.length ? `#doc(${fields.join(", ")})\n\n` : null;
}

/** The byte where the entry file's `#doc` call starts (at its `#`), or null. */
export function docCallAt(text: string): number | null {
  const m = /(^|\n)[ \t]*#doc\(/u.exec(text);
  if (!m) return null;
  const at = m.index + m[0].length - "#doc(".length;
  return new TextEncoder().encode(text.slice(0, at)).length;
}

/** The dialog of the document's properties. */
export class DocumentDialog {
  private readonly dialog: HTMLDialogElement;
  private readonly title: HTMLInputElement;
  private readonly subject: HTMLInputElement;
  private answer: ((value: DocProperties | null) => void) | null = null;
  // Closes `finish` made whose `close` events have not come yet.
  private closes = 0;

  constructor(dialog: HTMLDialogElement) {
    this.dialog = dialog;
    this.title = dialog.querySelector<HTMLInputElement>("input[name=title]")!;
    this.subject = dialog.querySelector<HTMLInputElement>("input[name=subject]")!;
    dialog.querySelector("form")!.addEventListener("submit", (event) => {
      event.preventDefault();
      const submitter = (event as SubmitEvent).submitter as HTMLButtonElement | null;
      // Enter in a field submits with the form's first button: Save.
      this.finish(submitter?.value === "save" ? { title: this.title.value, subject: this.subject.value } : null);
    });
    dialog.addEventListener("close", () => {
      if (this.closes > 0) this.closes -= 1;
      else this.finish(null);
    });
  }

  /** Shows the properties written now; answers those to write, or null where cancelled. */
  ask(now: DocProperties): Promise<DocProperties | null> {
    this.finish(null);
    this.title.value = now.title;
    this.subject.value = now.subject;
    if (!this.dialog.open) this.dialog.showModal();
    this.title.select();
    return new Promise((resolve) => { this.answer = resolve; });
  }

  private finish(value: DocProperties | null): void {
    const answer = this.answer;
    this.answer = null;
    if (this.dialog.open) {
      this.closes += 1;
      this.dialog.close();
    }
    answer?.(value);
  }
}
