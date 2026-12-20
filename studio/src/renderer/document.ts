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

/** Whitespace as markup and the dialog's one-line fields read it: runs of it one space. */
const oneLine = (text: string) => text.replace(/\s+/gu, " ").trim();

/**
 * The text a title's source shows in the dialog: a content block of plain
 * text, its escapes read, on one line; null where it is formatted or an
 * expression, which the dialog shows but does not change.
 */
export function titleText(source: string | null): string | null {
  if (source === null) return "";
  const m = /^\[([\s\S]*)\]$/u.exec(source.trim());
  if (!m) return null;
  let out = "";
  const inner = m[1]!;
  for (let i = 0; i < inner.length; i += 1) {
    const c = inner[i]!;
    if (c === "\\") {
      const next = inner[i + 1];
      if (next === undefined || !/[\\*_#[\]$@<>`~/\-+=.)]/u.test(next)) return null;
      out += next;
      i += 1;
    } else if (/[*_#[\]$@<>`~\\]/u.test(c) || (c === "/" && /[/*]/u.test(inner[i + 1] ?? ""))) {
      return null;
    } else {
      out += c;
    }
  }
  // A marker at its start would make it a list item or a heading.
  if (/^\s*([-+=]|\d+[.)])/u.test(inner)) return null;
  return oneLine(out);
}

/**
 * The text a subject's source shows: a string literal's value on one
 * line; null where it is an expression, which the dialog does not change.
 */
export function subjectText(source: string | null): string | null {
  if (source === null) return "";
  const s = source.trim();
  if (!/^"(?:[^"\\]|\\.)*"$/u.test(s)) return null;
  let out = "";
  const inner = s.slice(1, -1);
  for (let i = 0; i < inner.length; i += 1) {
    const c = inner[i]!;
    if (c !== "\\") {
      out += c;
      continue;
    }
    const next = inner[i + 1];
    i += 1;
    if (next === "n" || next === "t" || next === "r") out += " ";
    else if (next === "\\" || next === '"') out += next;
    else if (next === "u") {
      const u = /^\{([0-9a-fA-F]{1,6})\}/u.exec(inner.slice(i + 1));
      if (!u) return null;
      out += String.fromCodePoint(parseInt(u[1]!, 16));
      i += u[0].length;
    } else return null;
  }
  return oneLine(out);
}

/** A field's change: its new source text, null to remove it, or undefined to leave it. */
export type FieldChange = string | null | undefined;

/** What the answer changes of the fields written now: each as `FieldChange`; a field the dialog cannot show is left. */
export function docChanges(now: DocFields, answer: DocProperties): { title: FieldChange; subject: FieldChange } {
  const title = oneLine(answer.title);
  const subject = oneLine(answer.subject);
  const shownTitle = titleText(now.title);
  const shownSubject = subjectText(now.subject);
  return {
    title: shownTitle === null || title === shownTitle ? undefined : title === "" ? null : `[${markupText(title)}]`,
    subject: shownSubject === null || subject === shownSubject ? undefined : subject === "" ? null : stringLiteral(subject),
  };
}

/** The `#doc(..)` call that a file without one starts with, or null where nothing is given. */
export function docCall(answer: DocProperties): string | null {
  const fields: string[] = [];
  if (answer.title.trim()) fields.push(`title: [${markupText(answer.title)}]`);
  if (answer.subject.trim()) fields.push(`subject: ${stringLiteral(answer.subject.trim())}`);
  return fields.length ? `#doc(${fields.join(", ")})\n\n` : null;
}

/** The bytes where a `#doc(` starts a line of the entry file (at its `#`), first to last; a comment's or raw text's among them. */
export function docCallsAt(text: string): number[] {
  const out: number[] = [];
  for (const m of text.matchAll(/(^|\n)[ \t]*#doc\(/gu)) {
    const at = m.index + m[0].length - "#doc(".length;
    out.push(new TextEncoder().encode(text.slice(0, at)).length);
  }
  return out;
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

  /**
   * Shows the properties written now, a field null where the dialog cannot
   * change it (shown as its source, read-only); answers those to write, or
   * null where cancelled.
   */
  ask(now: { title: string | null; subject: string | null }, source: DocFields): Promise<DocProperties | null> {
    this.finish(null);
    for (const [field, shown, written] of [[this.title, now.title, source.title], [this.subject, now.subject, source.subject]] as const) {
      field.value = shown ?? written ?? "";
      field.readOnly = shown === null;
      field.title = shown === null ? "Written as formatted text or an expression: change it in the source." : "";
    }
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
