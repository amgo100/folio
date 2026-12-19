// The command palette (SPEC §12.4, "Accessibility and platforms", #158):
// every action of the window by name, with its shortcut where it has one,
// found by typing part of its name and run with Enter. The window gives
// the commands as they stand when the palette opens (a variant to compare
// with, a build to export), so the list follows the project. It is a
// dialog: the keyboard stays in it until a command runs or Escape closes
// it, and the focus goes back to where it was.

/** A command of the window. */
export interface Command {
  /** Stable, for tests and the menu: `save`, `view-outline`, `export-all`. */
  id: string;
  /** What the palette lists, as a menu would name it. */
  title: string;
  /** The shortcut that runs it too, as the menu shows it, if any. */
  shortcut?: string;
  /** Why it cannot run now, where it cannot. */
  disabled?: string;
  run(): unknown;
}

/** The commands whose titles hold every word typed, in their order, best first. */
export function matching(commands: Command[], query: string): Command[] {
  const words = query.toLowerCase().split(/\s+/u).filter(Boolean);
  if (words.length === 0) return commands;
  const scored: { command: Command; score: number }[] = [];
  for (const command of commands) {
    const title = command.title.toLowerCase();
    let at = 0;
    let score = 0;
    let found = true;
    for (const word of words) {
      const index = title.indexOf(word, at);
      if (index < 0) {
        found = false;
        break;
      }
      // Words that start a word of the title, and come early, rank first.
      score += (index === 0 || title[index - 1] === " " ? 0 : 10) + index;
      at = index + word.length;
    }
    if (found) scored.push({ command, score });
  }
  return scored.sort((a, b) => a.score - b.score).map((s) => s.command);
}

/** The palette, drawn in a `<dialog>` with a search field and a list of commands. */
export class Palette {
  private readonly dialog: HTMLDialogElement;
  private readonly input: HTMLInputElement;
  private readonly list: HTMLElement;
  private commands: Command[] = [];
  private shown: Command[] = [];
  private active = 0;
  private returnTo: HTMLElement | null = null;
  private readonly onError: (error: unknown) => void;

  constructor(dialog: HTMLDialogElement, onError: (error: unknown) => void) {
    this.dialog = dialog;
    this.onError = onError;
    this.input = dialog.querySelector("input")!;
    this.list = dialog.querySelector("[role=listbox]")!;
    this.input.addEventListener("input", () => {
      this.active = 0;
      this.draw();
    });
    this.input.addEventListener("keydown", (e) => this.key(e));
    // Escape closes the dialog itself: the focus goes back.
    dialog.addEventListener("close", () => this.restore());
  }

  /** Whether it is open. */
  get open(): boolean {
    return this.dialog.open;
  }

  /** The titles listed now, in order: for tests. */
  get titles(): string[] {
    return this.shown.map((c) => c.title);
  }

  /** Opens it on `commands`, with `query` typed. */
  show(commands: Command[], query = ""): void {
    this.commands = commands;
    // Opened again while open (its keys and the menu's both), it keeps
    // where the focus was before.
    if (!this.dialog.open) this.returnTo = deepActive();
    this.input.value = query;
    this.active = 0;
    this.draw();
    if (!this.dialog.open) this.dialog.showModal();
    this.input.focus();
  }

  /** Closes it, running nothing, and gives the focus back. */
  close(): void {
    if (this.dialog.open) this.dialog.close();
    this.restore();
  }

  private restore(): void {
    const to = this.returnTo;
    this.returnTo = null;
    to?.focus({ preventScroll: true });
  }

  /** Runs the command listed at `index`, as Enter or a click does. */
  run(index = this.active): void {
    const command = this.shown[index];
    if (!command || command.disabled) return;
    // The focus goes back first, so that a command that moves it keeps it.
    this.close();
    try {
      void Promise.resolve(command.run()).catch(this.onError);
    } catch (error) {
      this.onError(error);
    }
  }

  private key(e: KeyboardEvent): void {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const n = this.shown.length;
      if (n === 0) return;
      this.active = (this.active + (e.key === "ArrowDown" ? 1 : n - 1)) % n;
      this.draw();
    } else if (e.key === "Enter") {
      e.preventDefault();
      this.run();
    }
  }

  private draw(): void {
    this.shown = matching(this.commands, this.input.value);
    this.list.replaceChildren(...this.shown.map((command, index) => {
      const item = document.createElement("div");
      item.id = `palette-${index}`;
      item.className = "command";
      item.setAttribute("role", "option");
      item.setAttribute("aria-selected", String(index === this.active));
      if (command.disabled) item.setAttribute("aria-disabled", "true");
      const title = document.createElement("span");
      title.textContent = command.title;
      item.append(title);
      const note = command.disabled ?? command.shortcut;
      if (note) {
        const kbd = document.createElement(command.disabled ? "span" : "kbd");
        kbd.textContent = note;
        item.append(kbd);
      }
      item.addEventListener("pointerdown", (e) => e.preventDefault());
      item.addEventListener("click", () => this.run(index));
      return item;
    }));
    if (this.shown.length === 0) {
      const none = document.createElement("div");
      none.className = "none";
      none.textContent = "No command matches.";
      this.list.append(none);
    }
    this.input.setAttribute("aria-activedescendant", this.shown.length > 0 ? `palette-${this.active}` : "");
    this.list.querySelector("[aria-selected=true]")?.scrollIntoView({ block: "nearest" });
  }
}

/** The element with the focus, inside shadow roots. */
function deepActive(): HTMLElement | null {
  let active: Element | null = document.activeElement;
  while (active?.shadowRoot?.activeElement) active = active.shadowRoot.activeElement;
  return active instanceof HTMLElement ? active : null;
}
