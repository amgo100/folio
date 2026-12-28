// The navigator's Files tab (#1568): the project's files by kind (its
// sources, stylesheets, data files, assets and its own manifest and
// lockfile), each opened by a click or Enter (a source or stylesheet in the
// source pane), renamed by F2 and deleted by Delete, through the core's
// store; new sources and stylesheets made, and images and data files
// imported as Studio already brings them in.

import { PressGate } from "@folio/panels";

/** What the Files tab calls of the window's core. */
export interface FilesCalls {
  filePaths(): Promise<string[]>;
  newFile(path: string, text: string): Promise<string>;
  renameFile(from: string, to: string): Promise<string>;
  deleteFile(path: string): Promise<void>;
}

/** What the window does for the Files tab. */
export interface FilesHost {
  /** Opens a source or stylesheet in the source pane. */
  open(path: string): Promise<void>;
  /** Brings an image or a data file in, as *Insert* does. */
  importFile(kind: "image" | "data"): Promise<void>;
  /** Asks for a line of text, or null where the person cancels. */
  ask(question: string, value: string): Promise<string | null>;
  /** Asks to confirm a step. */
  confirm(question: string): Promise<boolean>;
  status(text: string): void;
  /**
   * Called once a step is done: gives how to say so later, when the window
   * has followed it. Then nothing is said if a newer message came first.
   */
  statusLater(): (text: string) => void;
  onError(error: unknown): void;
  /**
   * A file is about to be renamed or deleted here (`on`), so that the
   * window does not report it as removed on disk; `off` once that is done or refused.
   */
  moving(path: string, on: boolean): void;
  /** A file was renamed (`to`) or deleted (null): the source pane follows it. */
  moved(from: string, to: string | null): Promise<void>;
}

/** The groups of the tab, in order. */
export const GROUPS = ["Sources", "Stylesheets", "Data", "Assets", "Project"] as const;
export type Group = (typeof GROUPS)[number];

/** The group a project file is listed in. */
export function groupOf(path: string): Group {
  const lower = path.toLowerCase();
  if (lower === "folio.toml" || lower === "folio.lock") return "Project";
  if (lower.endsWith(".fol")) return "Sources";
  if (lower.endsWith(".fsty")) return "Stylesheets";
  if (/\.(csv|json|toml|ya?ml|bib|txt)$/u.test(lower)) return "Data";
  return "Assets";
}

/** Whether a file opens in the source pane. */
export function opensAsSource(path: string): boolean {
  return /\.(fol|fsty)$/iu.test(path);
}

export class FilesView {
  private readonly list: HTMLElement;
  private paths: string[] = [];
  private focused = 0;
  private entry: string | null = null;
  private asking: Promise<void> | null = null;
  private again = false;
  private readonly press: PressGate;
  private readonly calls: FilesCalls;
  private readonly host: FilesHost;

  constructor(container: HTMLElement, calls: FilesCalls, host: FilesHost) {
    this.calls = calls;
    this.host = host;
    const actions = document.createElement("div");
    actions.className = "files-actions";
    actions.setAttribute("role", "toolbar");
    actions.setAttribute("aria-label", "Files");
    const button = (label: string, title: string, run: () => Promise<void>) => {
      const b = document.createElement("button");
      b.type = "button";
      b.className = "tb small";
      b.textContent = label;
      b.title = title;
      b.addEventListener("click", () => void run().catch((e) => this.host.onError(e)));
      return b;
    };
    actions.append(
      button("+ Source", "New content file", () => this.create("fol")),
      button("+ Stylesheet", "New stylesheet", () => this.create("fsty")),
      button("Image…", "Import an image", () => this.importFile("image")),
      button("Data…", "Import a data file", () => this.importFile("data")),
    );
    this.list = document.createElement("div");
    this.list.className = "files-tree";
    this.list.setAttribute("role", "tree");
    this.list.setAttribute("aria-label", "Project files");
    container.replaceChildren(actions, this.list);
    this.press = new PressGate(this.list);
    this.list.addEventListener("click", (e) => {
      const path = this.pathOf(e.target);
      if (path !== null) void this.open(path);
    });
    this.list.addEventListener("keydown", (e) => this.key(e));
  }

  /** The files listed, for tests. */
  get files(): readonly string[] {
    return this.paths;
  }

  /** Lists the project's files again, once for calls that come together. */
  refresh(entry: string | null = this.entry): Promise<void> {
    this.entry = entry;
    if (this.asking) {
      this.again = true;
      return this.asking;
    }
    this.asking = (async () => {
      do {
        this.again = false;
        try {
          this.paths = (await this.calls.filePaths()).slice().sort();
        } catch (e) {
          this.host.onError(e);
        }
      } while (this.again);
      this.render();
    })().finally(() => { this.asking = null; });
    return this.asking;
  }

  /** Shows the project's files as the window last read them. */
  show(paths: readonly string[], entry: string | null = this.entry): void {
    this.entry = entry;
    const sorted = paths.slice().sort();
    if (sorted.join("\n") === this.paths.join("\n") && this.list.childElementCount > 0) return;
    this.paths = sorted;
    this.render();
  }

  /** Makes the list again, once a file pressed in it has had its click (#1880). */
  private render(): void {
    this.press.run(() => this.draw());
  }

  private draw(): void {
    const groups = GROUPS.map((group) => [group, this.paths.filter((p) => groupOf(p) === group)] as const)
      .filter(([, paths]) => paths.length > 0);
    // The focus stays on its file when the items are made again, wherever a
    // key, a click or something else put it.
    const active = this.pathOf(document.activeElement);
    const hadFocus = active !== null && this.list.contains(document.activeElement);
    if (hadFocus) this.focused = this.items().findIndex((i) => i.dataset.path === active);
    const focusedPath = this.items()[this.focused]?.dataset.path;
    const nodes: HTMLElement[] = [];
    for (const [group, paths] of groups) {
      const head = document.createElement("div");
      head.className = "files-group";
      head.setAttribute("role", "treeitem");
      head.setAttribute("aria-level", "1");
      head.setAttribute("aria-expanded", "true");
      head.textContent = group;
      const children = document.createElement("div");
      children.setAttribute("role", "group");
      for (const path of paths) {
        const item = document.createElement("div");
        item.className = "files-item";
        item.setAttribute("role", "treeitem");
        item.setAttribute("aria-level", "2");
        item.dataset.path = path;
        item.title = path;
        const name = document.createElement("span");
        name.className = "name";
        name.textContent = path;
        item.append(name);
        if (path === this.entry) {
          const tag = document.createElement("span");
          tag.className = "tag";
          tag.textContent = "entry";
          item.append(tag);
        }
        children.append(item);
      }
      nodes.push(head, children);
    }
    this.list.replaceChildren(...nodes);
    const items = this.items();
    const kept = focusedPath ? items.findIndex((i) => i.dataset.path === focusedPath) : -1;
    this.focused = kept >= 0 ? kept : Math.min(this.focused, Math.max(0, items.length - 1));
    items.forEach((item, i) => { item.tabIndex = i === this.focused ? 0 : -1; });
    if (hadFocus) items[this.focused]?.focus();
  }

  /** The files' items, in order; the group heads are not focusable. */
  private items(): HTMLElement[] {
    return [...this.list.querySelectorAll<HTMLElement>(".files-item")];
  }

  private pathOf(target: EventTarget | null): string | null {
    const item = (target as Element | null)?.closest?.(".files-item") as HTMLElement | null;
    return item?.dataset.path ?? null;
  }

  private setFocus(index: number): void {
    const items = this.items();
    if (items.length === 0) return;
    this.focused = Math.max(0, Math.min(index, items.length - 1));
    items.forEach((item, i) => { item.tabIndex = i === this.focused ? 0 : -1; });
    items[this.focused]!.focus();
  }

  private key(e: KeyboardEvent): void {
    const path = this.pathOf(e.target);
    if (path === null) return;
    const index = this.items().findIndex((i) => i.dataset.path === path);
    const to = e.key === "ArrowDown" ? index + 1 : e.key === "ArrowUp" ? index - 1
      : e.key === "Home" ? 0 : e.key === "End" ? this.items().length - 1 : null;
    if (to !== null) {
      e.preventDefault();
      this.setFocus(to);
    } else if (e.key === "Enter") {
      e.preventDefault();
      void this.open(path);
    } else if (e.key === "F2") {
      e.preventDefault();
      void this.rename(path).catch((err) => this.host.onError(err));
    } else if (e.key === "Delete") {
      e.preventDefault();
      void this.remove(path).catch((err) => this.host.onError(err));
    }
  }

  private async open(path: string): Promise<void> {
    const index = this.items().findIndex((i) => i.dataset.path === path);
    if (index >= 0) this.focused = index;
    if (opensAsSource(path)) await this.host.open(path).catch((e) => this.host.onError(e));
    else this.host.status(`${path} is read by the project; it does not open as text here.`);
  }

  /** Makes a new source or stylesheet, named by the person. */
  private async create(ext: "fol" | "fsty"): Promise<void> {
    const kind = ext === "fol" ? "content file" : "stylesheet";
    const name = await this.host.ask(`Name of the new ${kind}`, ext === "fol" ? "chapter.fol" : "styles/extra.fsty");
    if (name === null) return;
    const path = name.endsWith(`.${ext}`) ? name : `${name}.${ext}`;
    const made = await this.calls.newFile(path, "");
    const done = this.host.statusLater();
    await this.refresh();
    done(ext === "fol"
      ? `Made ${made}: include it from another file to build it.`
      : `Made ${made}: list it under styles in Project Settings to use it.`);
    await this.host.open(made);
  }

  private async importFile(kind: "image" | "data"): Promise<void> {
    await this.host.importFile(kind);
    await this.refresh();
  }

  private async rename(path: string): Promise<void> {
    const to = await this.host.ask(`Rename ${path} to`, path);
    if (to === null || to.trim() === path) return;
    this.host.moving(path, true);
    let made: string;
    let done: (text: string) => void;
    try {
      made = await this.calls.renameFile(path, to);
      done = this.host.statusLater();
      await this.host.moved(path, made);
      await this.refresh();
    } finally {
      this.host.moving(path, false);
    }
    done(`Renamed ${path} to ${made}. What names it by its old path is not changed.`);
  }

  private async remove(path: string): Promise<void> {
    if (!await this.host.confirm(`Delete ${path}? What names it will no longer find it.`)) return;
    this.host.moving(path, true);
    let done: (text: string) => void;
    try {
      await this.calls.deleteFile(path);
      done = this.host.statusLater();
      await this.host.moved(path, null);
      await this.refresh();
    } finally {
      this.host.moving(path, false);
    }
    done(`Deleted ${path}.`);
  }
}
