// A table inserted (#160): a grid of empty pipe rows, its columns sized
// to their content and its first row a header where asked, which the
// table operations (Format > Table) then grow and the caret fills cell by
// cell.

/** The table asked for. */
export interface TableShape { columns: number; rows: number; header: boolean }

/** The grid's fields, its body's markup, one pipe row a line, cells empty, and the caret's place in it, the first cell. */
export function tableItem(shape: TableShape): { fields: [string, string][]; text: string; caret: number } {
  const columns = Math.max(1, Math.min(20, Math.floor(shape.columns)));
  const rows = Math.max(1, Math.min(200, Math.floor(shape.rows)));
  const tracks = Array.from({ length: columns }, () => "auto").join(", ");
  const fields: [string, string][] = [["column-tracks", columns === 1 ? `(${tracks},)` : `(${tracks})`]];
  if (shape.header && rows > 1) fields.push(["header-rows", "1"]);
  const row = `|${"   |".repeat(columns)}`;
  return { fields, text: `\n${Array.from({ length: rows }, () => row).join("\n")}\n`, caret: "\n| ".length };
}

/** The dialog that asks for a table's size. */
export class TableDialog {
  private readonly dialog: HTMLDialogElement;
  private readonly columns: HTMLInputElement;
  private readonly rows: HTMLInputElement;
  private readonly header: HTMLInputElement;
  private answer: ((value: TableShape | null) => void) | null = null;
  // Closes `finish` made whose `close` events have not come yet.
  private closes = 0;

  constructor(dialog: HTMLDialogElement) {
    this.dialog = dialog;
    this.columns = dialog.querySelector<HTMLInputElement>("input[name=columns]")!;
    this.rows = dialog.querySelector<HTMLInputElement>("input[name=rows]")!;
    this.header = dialog.querySelector<HTMLInputElement>("input[name=header]")!;
    dialog.querySelector("form")!.addEventListener("submit", (event) => {
      event.preventDefault();
      const submitter = (event as SubmitEvent).submitter as HTMLButtonElement | null;
      // Enter in a field submits with the form's first button: Insert.
      if (submitter?.value !== "insert") {
        this.finish(null);
        return;
      }
      for (const field of [this.columns, this.rows]) {
        if (!field.reportValidity()) return;
      }
      this.finish({ columns: this.columns.valueAsNumber, rows: this.rows.valueAsNumber, header: this.header.checked });
    });
    dialog.addEventListener("close", () => {
      if (this.closes > 0) this.closes -= 1;
      else this.finish(null);
    });
  }

  /** Asks for a table's size; null where cancelled. */
  ask(): Promise<TableShape | null> {
    this.finish(null);
    if (!this.dialog.open) this.dialog.showModal();
    this.columns.select();
    return new Promise((resolve) => { this.answer = resolve; });
  }

  private finish(value: TableShape | null): void {
    const answer = this.answer;
    this.answer = null;
    if (this.dialog.open) {
      this.closes += 1;
      this.dialog.close();
    }
    answer?.(value);
  }
}
