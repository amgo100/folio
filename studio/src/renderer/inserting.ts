// The dialogs that write into the document (#160): an image, a table, a
// cross-reference, a label and the document's properties, and the files
// brought into the project.

import { importedSource } from "@folio/panels";

import { ImageDialog, markupText, stringLiteral } from "./assets.ts";
import { docCall, docCallsAt, docChanges, DocumentDialog, subjectText, titleText } from "./document.ts";
import { element } from "./dom.ts";
import type { WindowHost } from "./host.ts";
import { describe, LabelDialog, ReferenceDialog, referenceMarkup } from "./references.ts";
import { TableDialog, tableItem } from "./table.ts";

/** The data-file field an *Import…* reads the file into (#160). */
export interface ImportTarget { field: string; file: string; reader: string | null; rest: string; fixed: boolean }

/** What the dialogs see of the window. */
export interface InsertingHost extends WindowHost {
  /** Reads the project's list of files again. */
  refreshFiles(): void;
}

/** The dialogs that insert. */
export class Inserting {
  private readonly imageDialog = new ImageDialog(element<HTMLDialogElement>("insert-image"));
  private readonly referenceDialog = new ReferenceDialog(element<HTMLDialogElement>("insert-reference"));
  private readonly labelDialog = new LabelDialog(element<HTMLDialogElement>("set-label"));
  private readonly documentDialog = new DocumentDialog(element<HTMLDialogElement>("document-properties"));
  private readonly tableDialog = new TableDialog(element<HTMLDialogElement>("insert-table"));
  private readonly host: InsertingHost;

  constructor(host: InsertingHost) {
    this.host = host;
    // A data-file field's *Import…* (#160): the file brought in, then read there.
    element("inspector").addEventListener("folio-import-data", (e) => {
      const target = (e as CustomEvent<ImportTarget>).detail;
      void this.importData(target).catch(this.host.failed);
    });
  }

  /**
   * Inserts an image (#160): a file chosen, its description and caption
   * asked for, the file written under `assets/` and a figure of it
   * inserted after the caret's block.
   */
  async insertImage(): Promise<void> {
    const panels = this.host.panels;
    if (!panels) return;
    const chosen = await window.studio.chooseFile("image");
    if (!chosen) return;
    if ("error" in chosen) {
      this.host.status(chosen.error);
      return;
    }
    const answer = await this.imageDialog.ask(chosen.name);
    if (!answer) return;
    const path = await this.host.client.addFile(chosen.name, chosen.bytes, chosen.taken);
    // A path is read from the calling file's folder, or from the project's
    // with a leading `/`: a file in a folder names it so.
    const from = panels.session.focus?.path ?? "";
    const named = from.includes("/") ? `/${path}` : path;
    const fields: [string, string][] = answer.caption ? [["caption", `[${markupText(answer.caption)}]`]] : [];
    const made = await panels.insert.insert({
      name: "figure", label: "Image", detail: "built in", kind: "float", required: [], body: "blocks",
      entry: null, fields, text: `#image(${stringLiteral(named)}, alt: ${stringLiteral(answer.alt)})`,
    });
    this.host.status(made ? `Inserted ${path}.` : `${path} is in the project, but no figure could be inserted here.`);
  }

  /**
   * Inserts a table after the caret's block (#160): a grid of empty pipe
   * rows, the caret in its first cell, which the table operations then
   * grow and shrink.
   */
  async insertTable(): Promise<void> {
    const panels = this.host.panels;
    const session = this.host.session;
    if (!panels || !session) return;
    const shape = await this.tableDialog.ask();
    if (!shape) return;
    const { fields, text } = tableItem(shape);
    const made = await panels.insert.insert({
      name: "grid", label: "Table", detail: "built in", kind: "block", required: [], body: "blocks",
      entry: null, fields, text,
    });
    if (!made) {
      this.host.status("No table can be inserted here.");
      return;
    }
    // The caret in the first cell: `insert` selects the body's first line,
    // the first row, whose first pipe it starts at.
    await session.drained();
    const range = session.range();
    const focus = session.focus;
    const source = focus ? session.text(focus.path) : null;
    if (range && source !== null) {
      const row = new TextDecoder().decode(new TextEncoder().encode(source).subarray(range.start, range.end));
      if (/^\|/u.test(row)) await session.select(range.path, range.start + 2, range.start + 2);
    }
    this.host.status(`Inserted a table of ${shape.rows} × ${shape.columns}: Format > Table adds rows and columns.`);
  }

  /**
   * Inserts a cross-reference at the caret (#160): a label chosen from
   * those the build shows, written `@label` where markup reads it as one.
   */
  async insertReference(): Promise<void> {
    const panels = this.host.panels;
    const session = this.host.session;
    if (!panels || !session) return;
    const chosen = await this.referenceDialog.ask(await this.host.client.labels());
    if (!chosen) return;
    await session.drained();
    const focus = session.focus;
    const text = focus ? session.text(focus.path) : null;
    if (!focus || text === null) return;
    const range = session.range();
    const [start, end] = range && range.path === focus.path ? [range.start, range.end] : [focus.offset, focus.offset];
    const bytes = new TextEncoder().encode(text);
    const decode = (b: Uint8Array) => new TextDecoder().decode(b);
    // Enough before the place to count the backslashes that end it.
    const before = decode(bytes.subarray(Math.max(0, start - 16), start)).replace(/^\uFFFD+/u, "");
    const after = [...decode(bytes.subarray(end, end + 4))][0] ?? "";
    const markup = referenceMarkup(chosen.label, chosen.form, before, after);
    await session.edit(focus.path, "Insert Reference", [{ op: "editSource", range: { start, end }, text: markup }]);
    await session.select(focus.path, start + new TextEncoder().encode(markup).length,
      start + new TextEncoder().encode(markup).length);
  }

  /**
   * Names the label of the element at the caret, renames it or removes it
   * (#160): the innermost block, float or other element around the caret
   * that is not a plain paragraph. A label another element has is refused,
   * a rename changes every reference to it, and a label that references
   * name is not removed.
   */
  async setLabel(): Promise<void> {
    const panels = this.host.panels;
    const session = this.host.session;
    if (!panels || !session) return;
    await panels.settled();
    const inspection = panels.inspector.inspection;
    const path = panels.inspector.path;
    const build = this.host.client.build;
    const element = inspection
      && [inspection.element, ...[...inspection.ancestors].reverse()]
        .find((e) => e.kind !== "inline" && e.name !== "paragraph");
    if (!inspection || !path || !element) {
      this.host.status("Put the caret in a heading, figure, question or other element to label it.");
      return;
    }
    // The element's own label, as the inspector reads it at its bytes.
    const own = element === inspection.element ? inspection
      : await this.host.client.inspect(build, path, element.range.start, element.range.end);
    const current = own && own.element.name === element.name ? own.label : null;
    const labels = await this.host.client.labels();
    const label = await this.labelDialog.ask(element.name, current);
    if (label === null || label === (current ?? "")) return;
    const written = current ? labels.find((e) => e.label === current) : undefined;
    if (current && (!written?.path || written.byte === null)) {
      this.host.status(`<${current}> is written more than once or made by a script: change it in the source.`);
      return;
    }
    if (label) {
      const taken = labels.find((e) => e.label === label);
      if (taken) {
        const what = taken.shown ? describe(taken).split(" · ")[0] : "an element another build shows";
        this.host.status(`<${label}> already names ${what}: choose another label.`);
        return;
      }
    }
    if (current && label && written?.path && written.byte !== null) {
      // A rename, which changes the references to it too.
      const renamed = await panels.rename(written.path, written.byte, label);
      if ("error" in renamed) this.host.status(renamed.error);
      else this.host.status(`Renamed <${current}> to <${label}>.`);
      return;
    }
    if (current && !label && written && written.references > 0) {
      const n = written.references;
      this.host.status(`${n} reference${n === 1 ? "" : "s"} name <${current}>: remove ${n === 1 ? "it" : "them"} first.`);
      return;
    }
    // Made once the calls before are made, at the element's bytes then,
    // which must still be the element's.
    const event = await session.editFrom(label ? "Set Label" : "Remove Label", async () => {
      const now = await this.host.client.inspect(build, path, element.range.start, element.range.end);
      if (!now || now.element.name !== element.name || now.element.range.start !== element.range.start
        || now.element.range.end !== element.range.end) {
        this.host.status("The element changed while its label was chosen: try again.");
        return null;
      }
      return { path, ops: [{ op: "setLabel", range: element.range, label: label || undefined } as never] };
    });
    if (event && label) this.host.status(`Labelled the ${element.name} <${label}>.`);
    else if (event) this.host.status(`Removed the label <${current}>.`);
    await panels.refreshAround();
  }

  /**
   * Shows the document's title and subject (#160), the fields of the entry
   * file's `#doc(..)` call, and writes those changed: the call's fields,
   * or a call at the top of the file where there is none.
   */
  async documentProperties(): Promise<void> {
    const session = this.host.session;
    if (!session) return;
    const { entry } = await this.host.client.settings();
    await session.load(entry);
    const build = this.host.client.build;
    // The call written now, as the inspector reads it at its `#`: none,
    // found, or a `#doc(` that is no call the inspector reads.
    type Read = { kind: "none" } | { kind: "unread" } | { kind: "found"; node: number; fields: { title: string | null; subject: string | null } };
    const read = async (): Promise<Read> => {
      const starts = docCallsAt(session.text(entry) ?? "");
      for (const at of starts) {
        const inspection = await this.host.client.inspect(build, entry, at + 1);
        if (!inspection || inspection.element.name !== "doc" || !inspection.call || inspection.element.node === null) continue;
        const written = (name: string) => inspection.fields.find((f) => f.name === name)?.written?.text ?? null;
        return { kind: "found", node: inspection.element.node, fields: { title: written("title"), subject: written("subject") } };
      }
      return starts.length ? { kind: "unread" } : { kind: "none" };
    };
    const before = await read();
    if (before.kind === "unread") {
      this.host.status("The document's #doc call could not be read: change it in the source.");
      return;
    }
    const fields = before.kind === "found" ? before.fields : { title: null, subject: null };
    const answer = await this.documentDialog.ask({ title: titleText(fields.title), subject: subjectText(fields.subject) }, fields);
    if (!answer) return;
    const event = await session.editFrom("Document Properties", async () => {
      const now = await read();
      if (now.kind !== before.kind) {
        this.host.status("The document's #doc call changed while the dialog was open: try again.");
        return null;
      }
      if (now.kind === "none") {
        const call = docCall(answer);
        return call === null ? null : { path: entry, ops: [{ op: "editSource", range: { start: 0, end: 0 }, text: call }] };
      }
      const changes = docChanges(now.fields, answer);
      const ops = (["title", "subject"] as const).flatMap((field) => {
        const value = changes[field];
        if (value === undefined) return [];
        return [value === null
          ? { op: "removeField", node: now.node, field }
          : { op: "setField", node: now.node, field, value }];
      });
      return ops.length ? { path: entry, ops: ops as never[] } : null;
    });
    if (event) this.host.status("Saved the document's properties.");
  }

  /**
   * Brings a data file into the project (#160), for scripts and plots to
   * read; with `target`, a data-file field of the inspected element set to
   * read it, where its reader takes it.
   */
  async importData(target: ImportTarget | null = null): Promise<void> {
    if (!this.host.session) return;
    const inspector = this.host.panels?.inspector ?? null;
    // The element inspected when the import was asked for.
    const node = inspector?.inspection?.element.node ?? null;
    const chosen = await window.studio.chooseFile("data");
    if (!chosen) return;
    if ("error" in chosen) {
      this.host.status(chosen.error);
      return;
    }
    const path = await this.host.client.addFile(chosen.name, chosen.bytes, chosen.taken);
    this.host.refreshFiles();
    if (target === null || inspector === null || inspector.inspection?.element.node !== node) {
      this.host.status(`Imported ${path}: plots and scripts read it by that path.`);
      return;
    }
    const written = importedSource(path, target);
    if ("error" in written) {
      this.host.status(`Imported ${path}, but ${written.error}.`);
      return;
    }
    const made = await inspector.setField(target.field, written.source);
    this.host.status(made ? `Imported ${path} and read it in ${target.field}.` : `Imported ${path}.`);
  }

  /** Brings an image or a data file into the project, without inserting it (#1568). */
  async importFile(kind: "image" | "data"): Promise<void> {
    if (!this.host.session) return;
    const chosen = await window.studio.chooseFile(kind);
    if (!chosen) return;
    if ("error" in chosen) {
      this.host.status(chosen.error);
      return;
    }
    const path = await this.host.client.addFile(chosen.name, chosen.bytes, chosen.taken);
    this.host.refreshFiles();
    this.host.status(`Imported ${path}.`);
  }
}
