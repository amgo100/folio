// Everything Folio Studio's window can be told to do (SPEC §12.4, #158): the
// menus' commands, the command palette's list, and the shortcuts and buttons
// that run the same.

import { byteLength, type EditorSession } from "@folio/editor";

import { element } from "./dom.ts";
import { type Command, Palette } from "./palette.ts";
import type { StudioWindow } from "./window.ts";

/** The window's commands and its palette. */
export class Commands {
  readonly palette: Palette;
  private readonly window: StudioWindow;

  constructor(window: StudioWindow) {
    this.window = window;
    this.palette = new Palette(element<HTMLDialogElement>("palette"), window.failed);
    // The palette's own keys, where the menu does not have them first.
    document.addEventListener("keydown", (e) => {
      if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.code === "KeyP") {
        e.preventDefault();
        this.openPalette();
      }
    });
  }

  /** Runs a menu command. */
  run(command: string): void {
    const w = this.window;
    const session = w.session;
    const inEditor = document.activeElement === w.editor;
    if (command === "new-project") void w.shell.newProject();
    else if (command === "about") void w.shell.about();
    else if (command === "settings") void w.openSettings();
    else if (command === "insert-image") void w.inserting.insertImage().catch(w.failed);
    else if (command === "insert-reference") void w.inserting.insertReference().catch(w.failed);
    else if (command === "set-label") void w.inserting.setLabel().catch(w.failed);
    else if (command === "insert-table") void w.inserting.insertTable().catch(w.failed);
    else if (command === "document-properties") void w.inserting.documentProperties().catch(w.failed);
    else if (command === "import-data") void w.inserting.importData().catch(w.failed);
    else if (command === "zoom-in") w.pages.stepZoom(1);
    else if (command === "zoom-out") w.pages.stepZoom(-1);
    else if (command === "zoom-reset") w.pages.setZoom(1);
    else if (command === "save") void w.save();
    else if (command === "palette") this.openPalette();
    else if (command === "toggle-dock") this.toggleDock();
    else if (command === "toggle-navigator") w.frame.setCollapsed("navigator", !w.frame.collapsed("navigator"));
    else if (command === "toggle-panels") w.frame.setCollapsed("context", !w.frame.collapsed("context"));
    else if (command === "export") void w.exporter.open();
    else if (command === "export-all") void w.exportBuilds(null).catch(w.failed);
    else if (command === "undo" || command === "redo") void this.history(command);
    else if (command === "select-all" && inEditor) void session?.selectAll();
    else if (command === "select-all" && document.activeElement === w.compareEditor) void w.compare?.session.selectAll();
    else if (command === "present") w.present();
    else if (command === "define-value" || command === "define-function") this.define(command === "define-function");
    else if (command === "formula") void w.math?.insertAtCaret().catch(w.failed);
    else if (session) void this.format(session, command);
  }

  /** Runs a Format menu command on the page's caret, then gives the page the keyboard. */
  private async format(session: EditorSession, command: string): Promise<void> {
    const w = this.window;
    const heading = /^heading-([1-6])$/u.exec(command);
    if (command === "strong" || command === "emph") await session.toggleEmphasis(command);
    else if (heading) await session.setBlockKind("heading", Number(heading[1]));
    else if (command === "paragraph" || command === "list" || command === "enum") await session.setBlockKind(command);
    else if (command === "indent" || command === "outdent") await session.indentItem(command === "outdent");
    else if (command.startsWith("row-") || command.startsWith("column-") || command.startsWith("cell")) {
      const made = command === "row-above" || command === "row-below" ? await session.insertRow(command === "row-below")
        : command === "row-delete" ? await session.deleteRow()
        : command === "column-left" || command === "column-right" ? await session.insertColumn(command === "column-right")
        : command === "column-delete" ? await session.deleteColumn()
        : command === "cells-merge" ? await session.mergeCells()
        : await session.splitCell();
      // The menu says nothing by itself where the caret is in no table, or in one whose source the change cannot be made in.
      if (!made) w.status("This table cannot be changed here: put the caret in one of its rows, or select from one cell to another to merge them, or use Edit Source.");
    } else return;
    w.editor.focus();
  }

  /**
   * Undo or redo where the keyboard is: a panel's text field natively, and
   * everything else through the session, on the source pane's file when
   * the pane has the focus (the caret moved there first, so that the
   * session's own history takes the step).
   */
  private async history(which: "undo" | "redo"): Promise<void> {
    const w = this.window;
    // The side-by-side view's own history where it has the keyboard.
    const session = document.activeElement === w.compareEditor && w.compare ? w.compare.session : w.session;
    let active: Element | null = document.activeElement;
    while (active?.shadowRoot?.activeElement) active = active.shadowRoot.activeElement;
    const field = active instanceof HTMLInputElement || active instanceof HTMLTextAreaElement
      || (active instanceof HTMLElement && active.isContentEditable && !w.sourceView.pane.contains(active)
        && !w.sourceView.pane.shadowRoot?.contains(active));
    if (field) {
      document.execCommand(which);
      return;
    }
    if (!session) return;
    // In a formula open on the pages, in turn with the keys typed in it.
    if (session === w.session && w.math?.open && document.activeElement === w.editor) {
      await w.math.history(which);
      return;
    }
    const pane = w.sourceView.pane.editor;
    const path = w.sourceView.pane.path;
    if (pane?.hasFocus && path && session.focus?.path !== path) {
      // The pane's own text up to its caret, line breaks as the file has them.
      const at = byteLength(pane.state.sliceDoc(0, pane.state.selection.main.head));
      await session.select(path, at, at);
    }
    await (which === "undo" ? session.undo() : session.redo());
  }

  /** Moves the keyboard into the floating toolbar, where it is shown (#1569). */
  focusToolbar(): void {
    const w = this.window;
    const box = element("semantic").parentElement;
    if (!w.session || !box || box.hidden) {
      w.status("The toolbar shows beside the caret on the page.");
      return;
    }
    (element("semantic") as HTMLElement & { focusToolbar(): void }).focusToolbar();
  }

  /** Opens the command palette on the window's commands as they stand. */
  openPalette(query = ""): void {
    this.palette.show(this.commands(), query);
  }

  /**
   * Every action of the window (SPEC §12.4): the menu's, the views', the
   * builds', the variants beside and the exports, as they stand now.
   */
  commands(): Command[] {
    const w = this.window;
    const panels = w.panels;
    const session = w.session;
    const mac = navigator.platform.startsWith("Mac");
    const key = (k: string) => (mac ? k.replace("Ctrl+", "⌘") : k);
    const closed = session === null ? "no project is open" : undefined;
    const out: Command[] = [
      { id: "new-project", title: "File: New Project…", shortcut: key("Ctrl+N"),
        run: () => w.shell.newProject() },
      { id: "open", title: "File: Open Project…", shortcut: key("Ctrl+O"),
        run: async () => { const problem = await window.studio.openProject(); if (problem) w.status(problem); } },
      { id: "settings", title: "File: Project Settings…", disabled: closed, run: () => w.openSettings() },
      { id: "document-properties", title: "File: Document Properties…", disabled: closed, run: () => w.inserting.documentProperties() },
      { id: "insert-image", title: "Insert: Image…", disabled: closed, run: () => w.inserting.insertImage() },
      { id: "import-data", title: "Insert: Data File…", disabled: closed, run: () => w.inserting.importData() },
      { id: "insert-table", title: "Insert: Table…", disabled: closed, run: () => w.inserting.insertTable() },
      { id: "insert-reference", title: "Insert: Cross-Reference…", disabled: closed, run: () => w.inserting.insertReference() },
      { id: "set-label", title: "Insert: Label for This Element…", disabled: closed, run: () => w.inserting.setLabel() },
      // The elements the insert menu offers at the caret, which the floating toolbar's Insert… lists (#1569).
      ...(panels?.insert.items ?? []).filter((item) => item.kind !== "inline" && item.name !== "grid" && item.name !== "figure")
        .map((item, i): Command => ({ id: `insert-element-${i}`, title: `Insert: ${item.label}`,
          run: async () => {
            if (panels && !(await panels.insert.insert(item))) w.status(`${item.label} cannot be inserted here.`);
          } })),
      { id: "focus-toolbar", title: "View: Focus the Toolbar", shortcut: "Alt+F10", disabled: closed,
        run: () => this.focusToolbar() },
      { id: "save", title: "File: Save", shortcut: key("Ctrl+S"), disabled: closed, run: () => w.save() },
      { id: "export", title: "File: Export…", shortcut: key("Ctrl+E"), disabled: closed, run: () => w.exporter.open() },
      { id: "export-all", title: "File: Export All Builds", disabled: closed, run: () => w.exportBuilds(null) },
      { id: "undo", title: "Edit: Undo", shortcut: key("Ctrl+Z"), disabled: closed, run: () => this.history("undo") },
      { id: "redo", title: "Edit: Redo", shortcut: mac ? "⇧⌘Z" : "Ctrl+Y", disabled: closed, run: () => this.history("redo") },
      { id: "select-all", title: "Edit: Select All on the Page", shortcut: key("Ctrl+A"), disabled: closed,
        run: () => session?.selectAll() },
      { id: "strong", title: "Format: Strong", shortcut: key("Ctrl+B"), disabled: closed,
        run: () => session && this.format(session, "strong") },
      { id: "emph", title: "Format: Emphasis", shortcut: key("Ctrl+I"), disabled: closed,
        run: () => session && this.format(session, "emph") },
      { id: "paragraph", title: "Format: Paragraph", shortcut: key("Ctrl+Shift+0"), disabled: closed,
        run: () => session && this.format(session, "paragraph") },
      ...[1, 2, 3, 4, 5, 6].map((level): Command => ({ id: `heading-${level}`, title: `Format: Heading ${level}`,
        shortcut: level <= 3 ? key(`Ctrl+Shift+${level}`) : undefined, disabled: closed,
        run: () => session && this.format(session, `heading-${level}`) })),
      { id: "formula", title: "Format: Formula", shortcut: "Alt+=", disabled: closed,
        run: () => w.math?.insertAtCaret() },
      { id: "list", title: "Format: Bulleted List", shortcut: key("Ctrl+Shift+8"), disabled: closed,
        run: () => session && this.format(session, "list") },
      { id: "enum", title: "Format: Numbered List", shortcut: key("Ctrl+Shift+7"), disabled: closed,
        run: () => session && this.format(session, "enum") },
      { id: "indent", title: "Format: Indent Item", shortcut: "Tab", disabled: closed,
        run: () => session && this.format(session, "indent") },
      { id: "outdent", title: "Format: Outdent Item", shortcut: "Shift+Tab", disabled: closed,
        run: () => session && this.format(session, "outdent") },
      ...([["row-above", "Insert Row Above"], ["row-below", "Insert Row Below"], ["row-delete", "Delete Row"],
        ["column-left", "Insert Column Left"], ["column-right", "Insert Column Right"], ["column-delete", "Delete Column"],
        ["cells-merge", "Merge Cells"], ["cell-split", "Split Cell"]] as const)
        .map(([id, title]): Command => ({ id, title: `Table: ${title}`, disabled: closed, run: () => session && this.format(session, id) })),
      { id: "define-value", title: "Format: New Definition", disabled: closed, run: () => this.define(false) },
      { id: "define-function", title: "Format: New Function", disabled: closed, run: () => this.define(true) },
      { id: "edit-source", title: "Go: Edit Source at the Caret", disabled: closed, run: () => w.sourceView.editSourceAtCaret() },
      ...(w.contributions?.commands(closed) ?? []),
      { id: "toggle-dock", title: w.frame.collapsed("dock") ? "View: Show the Dock" : "View: Hide the Dock",
        shortcut: key("Ctrl+`"), run: () => this.toggleDock() },
      { id: "toggle-navigator", title: w.frame.collapsed("navigator") ? "View: Show the Navigator" : "View: Hide the Navigator",
        run: () => w.frame.setCollapsed("navigator", !w.frame.collapsed("navigator")) },
      { id: "toggle-panels", title: w.frame.collapsed("context") ? "View: Show the Panels" : "View: Hide the Panels",
        run: () => w.frame.setCollapsed("context", !w.frame.collapsed("context")) },
      { id: "problems", title: "View: Problems", run: () => w.frame.select("dock", "problems", true) },
      { id: "touches-clear", title: "View: Clear the Source-Touch Log", disabled: w.touches.touches.length === 0 ? "No source was touched." : undefined,
        run: () => w.touches.clear() },
      { id: "present", title: "View: Present", shortcut: "F5", disabled: closed, run: () => w.present() },
      { id: "zoom-in", title: "View: Zoom In", shortcut: key("Ctrl+="), run: () => w.pages.stepZoom(1) },
      { id: "zoom-out", title: "View: Zoom Out", shortcut: key("Ctrl+-"), run: () => w.pages.stepZoom(-1) },
      { id: "zoom-reset", title: "View: Actual Size", shortcut: key("Ctrl+0"), run: () => w.pages.setZoom(1) },
      { id: "about", title: "Help: About Folio Studio…", run: () => w.shell.about() },
      { id: "focus-pages", title: "Go: Pages", run: () => w.editor.focus() },
      { id: "focus-source", title: "Go: Source Pane", run: () => w.sourceView.pane.editor?.focus() },
    ];
    if (!panels) return out;
    const { variant } = panels.build;
    const targets = panels.builds.targets(variant);
    out.push({ id: "view-pages", title: "View: Pages", run: () => w.modes.setView("pages") });
    if (targets.includes("pptx") || targets.includes("live")) {
      out.push({ id: "view-slides", title: "View: Slides", run: () => w.modes.setView("slides") });
    }
    if (targets.includes("docx")) {
      out.push({ id: "view-outline", title: "View: Word Outline", run: () => w.modes.setView("outline") });
    }
    for (const other of panels.builds.variants) {
      if (other === null || other === variant || !panels.builds.targets(other).includes("pdf")) continue;
      out.push({ id: `compare-${other}`, title: `View: Show ${other} Beside`, run: () => w.modes.compareWith(other) });
    }
    if (w.compare) out.push({ id: "compare-none", title: "View: Close the Variant Beside", run: () => w.modes.compareWith(null) });
    for (const b of panels.builds.builds) {
      const name = [b.variant, b.version, b.target].filter(Boolean).join(" · ");
      out.push({ id: `build-${name}`, title: `Build: Edit ${name}`, run: () => panels.builds.choose(b) });
      if (b.target !== "live") {
        out.push({ id: `export-${name}`, title: `File: Export ${name}`, run: () => w.exportBuilds([b]) });
      }
    }
    return out;
  }

  /** Opens the dock on its source, the keyboard in it, or closes it (Ctrl+`). */
  toggleDock(): void {
    const w = this.window;
    if (w.frame.collapsed("dock")) {
      w.frame.setCollapsed("dock", false);
      if (w.frame.selected("dock") === "source") w.sourceView.pane.editor?.focus();
      else element("dock").querySelector<HTMLElement>("[role=tab][aria-selected=true]")?.focus();
    } else {
      w.frame.setCollapsed("dock", true);
      if (element("dock").contains(document.activeElement)) w.editor.focus();
    }
  }

  /** Starts a new definition, a value or a function, in the entry file's Definitions (#160). */
  define(func: boolean): void {
    const w = this.window;
    const entry = w.info?.entry;
    if (!w.definitions || !entry) return;
    w.definitions.startAdd(entry, func);
    w.frame.select("navigator", "definitions");
    const panel = element("definitions") as HTMLElement & { draw(): void };
    panel.draw();
    panel.scrollIntoView({ block: "nearest" });
    panel.shadowRoot?.querySelector<HTMLInputElement>("input[data-key^='new-name:']")?.focus();
  }
}
