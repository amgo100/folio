// The log of touches of source (SPEC §15, #160): every place where writing
// a document in Studio still needed its source. S2's exit check is that the
// acceptance documents can be written with none. Three kinds are counted:
// an edit typed in the source pane, *Edit source* taken from the pages, and
// an inspector field written as source because no widget can show it.

/** One touch of source. */
export interface Touch {
  kind: "source-pane" | "edit-source" | "source-field";
  /** The file touched, where known. */
  path: string | null;
  /** What was being done: the field written, or where *Edit source* went. */
  detail: string | null;
}

/** The touches made since the window opened, or since the log was cleared. */
export class TouchLog {
  readonly touches: Touch[] = [];
  private readonly listeners = new Set<() => void>();
  /** A typing run in the source pane is one touch until something else is done. */
  private typing: string | null = null;

  /** Records a touch; runs of typing in one file of the source pane count once. */
  record(touch: Touch): void {
    if (touch.kind === "source-pane") {
      if (this.typing === touch.path) return;
      this.typing = touch.path;
    } else {
      this.typing = null;
    }
    this.touches.push(touch);
    for (const listener of this.listeners) listener();
  }

  /** Ends a run of typing in the source pane: the next edit there is another touch. */
  pause(): void {
    this.typing = null;
  }

  /** Empties the log. */
  clear(): void {
    this.touches.length = 0;
    this.typing = null;
    for (const listener of this.listeners) listener();
  }

  /** Calls `listener` after each change; returns a function that stops. */
  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  /** The log as text, a touch a line. */
  text(): string {
    return this.touches.map((t, i) => `${i + 1}. ${t.kind}${t.path ? ` ${t.path}` : ""}${t.detail ? `: ${t.detail}` : ""}`)
      .join("\n");
  }
}
