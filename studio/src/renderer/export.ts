// The export dialog (SPEC §12.4, #1571, epic #1566): every build the
// project declares, but the live one, as a checklist of variants by
// targets and of versions, each with the state its last export left it in
// and the file it writes; then the chosen builds exported one at a time in
// the core, off the window's thread, with progress, and what each export's
// checks said: the leak check's answer (SPEC §6.4) and the export report of
// each Word and PowerPoint file (SPEC §2.5). The choice is kept per
// project, as the frame keeps its layout; the last states last while the
// window does. A status-bar item shows the last leak check and opens the
// dialog.

import { type Build, PressGate } from "@folio/panels";

import type { Exported, ExportedFile, ExportPlan, ExportReportItem } from "../core/studio-core.ts";
import type { Frame } from "./frame.ts";
import { officeField, type Settings, type SettingsChange } from "./settings.ts";

/** What the dialog calls in the core. */
export interface ExportCore {
  exportPlan(): Promise<ExportPlan>;
  exportBuilds(builds: Build[] | null): Promise<Exported>;
  settings(): Promise<Settings>;
  editSettings(change: SettingsChange): Promise<Settings>;
}

/** What the dialog needs of the window. */
export interface ExportHost {
  /** Resolves once what is typed has reached the core's buffers. */
  drained(): Promise<void>;
  /** The project's folder name, which keys the choice kept; null without a project. */
  project(): string | null;
  /** Shows a line in the status bar. */
  status(text: string): void;
  /** Where the choice is kept; none in tests. */
  storage?: Pick<Storage, "getItem" | "setItem"> | null;
}

/** Where one build stands in the dialog. */
export type BuildState =
  | { state: "idle" }
  | { state: "waiting" }
  | { state: "building" }
  | { state: "done"; file: ExportedFile; at: number };

/** A build's key: its variant, version and target. */
export function buildKey(b: Build): string {
  return JSON.stringify([b.variant, b.version, b.target]);
}

/** A target as people name it. */
export function targetName(target: string): string {
  return ({ pdf: "PDF", docx: "Word", pptx: "PowerPoint" } as Record<string, string>)[target] ?? target.toUpperCase();
}

/** A variant as people name it: its name with a capital, or "Document" for a project without variants. */
export function variantName(variant: string | null): string {
  return variant === null ? "Document" : variant[0]!.toUpperCase() + variant.slice(1);
}

/** A build as one line names it: "Markscheme · B · PowerPoint". */
export function buildName(b: Build): string {
  return [variantName(b.variant), b.version, targetName(b.target)].filter((p) => p !== null).join(" · ");
}

const times = (n: unknown) => (typeof n === "number" && n > 1 ? ` (${n}×)` : "");
const text = (v: unknown) => (typeof v === "string" ? v : "");

/**
 * The lines of an export report that say where the file differs from
 * Folio's own pages or needs something of its readers (SPEC §2.5): what
 * Office cannot say, drawings written as pictures, frames drawn from the
 * pages, fonts not embedded and what PowerPoint does not play. Styles and
 * direct formatting, which change nothing a reader sees, are not listed.
 */
export function reportLines(items: readonly ExportReportItem[]): string[] {
  const lines: string[] = [];
  for (const item of items) {
    switch (item.kind) {
      case "unsupported":
        lines.push(`${text(item.property)} on ${text(item.element)} is left out${times(item.count)}`);
        break;
      case "picture":
        lines.push(`${text(item.element)} is drawn as a picture: ${text(item.reason)}${times(item.count)}`);
        break;
      case "from-pages":
        lines.push(`${text(item.element)} is framed as Folio's pages break it, so it can drift after edits in Word${times(item.count)}`);
        break;
      case "fixed-lines":
        lines.push(`${text(item.element)} has a paragraph for each of its ruled lines, so its words do not wrap after edits in Word${times(item.count)}`);
        break;
      case "grid":
        lines.push(`A grid is written as shapes, not as a PowerPoint table${item.holds ? `, as a table cannot hold its ${text(item.holds)}` : ""}`);
        break;
      case "font":
        if (item.embedded === false) lines.push(`The font ${text(item.family)} is not embedded: readers need it installed`);
        break;
      case "animation": {
        const still = Array.isArray(item.still) ? item.still.length : 0;
        if (still > 0) {
          lines.push(`Slide ${String(item.slide)}${item.title ? ` (${text(item.title)})` : ""}: ${still} `
            + `${still === 1 ? "thing" : "things"} PowerPoint does not play`);
        }
        break;
      }
      default:
        break;
    }
  }
  return lines;
}

/** What the leak check said of the builds exported, for the banner and the status bar. */
export interface LeakSummary {
  state: "passed" | "leaked" | "incomplete" | "unchecked" | "none";
  /** The leaks found, or the files not searched whole, each with its build. */
  found: string[];
  /** How many files the check passed. */
  passed: number;
}

/** Sums the leak check's answers of `files`; `none` where no build was compiled. */
export function leakSummary(files: readonly ExportedFile[]): LeakSummary {
  const of = (state: string) => files.filter((f) => f.leaks === state)
    .flatMap((f) => f.leakMessages.map((m) => `${buildName(f.build)}: ${m}`));
  const passed = files.filter((f) => f.leaks === "passed").length;
  const leaked = of("leaked");
  if (leaked.length > 0) return { state: "leaked", found: leaked, passed };
  const incomplete = of("incomplete");
  if (incomplete.length > 0) return { state: "incomplete", found: incomplete, passed };
  if (files.some((f) => f.leaks === "unchecked")) return { state: "unchecked", found: [], passed };
  return { state: passed > 0 ? "passed" : "none", found: [], passed };
}

/** The checklist's rows: each variant with its targets, and the versions. */
export function checklist(builds: readonly Build[]): { variants: { variant: string | null; targets: string[] }[]; versions: string[] } {
  const variants: { variant: string | null; targets: string[] }[] = [];
  const versions: string[] = [];
  for (const b of builds) {
    let row = variants.find((v) => v.variant === b.variant);
    if (!row) variants.push(row = { variant: b.variant, targets: [] });
    if (!row.targets.includes(b.target)) row.targets.push(b.target);
    if (b.version !== null && !versions.includes(b.version)) versions.push(b.version);
  }
  return { variants, versions };
}

/** The ticked builds: each whose variant and target are ticked, in a ticked version where it has one. */
export function chosenBuilds(builds: readonly Build[], off: ReadonlySet<string>): Build[] {
  return builds.filter((b) => !off.has(cellKey(b.variant, b.target)) && (b.version === null || !off.has(versionKey(b.version))));
}

const cellKey = (variant: string | null, target: string) => JSON.stringify(["cell", variant, target]);
const versionKey = (version: string) => JSON.stringify(["version", version]);

/** The export dialog and its status-bar item. */
export class ExportDialog {
  readonly dialog: HTMLDialogElement;
  private readonly press: PressGate;
  private readonly core: ExportCore;
  private readonly host: ExportHost;
  private plan: ExportPlan | null = null;
  /** The project's settings, whose way of writing Word and PowerPoint files the dialog offers. */
  private settings: Settings | null = null;
  /** The ticks taken off, as cell and version keys: what is not listed is ticked. */
  private off = new Set<string>();
  private readonly states = new Map<string, BuildState>();
  /** The builds of the last export, in its order. */
  private last: ExportedFile[] = [];
  private running = false;
  private stopping = false;
  /** Goes up with each project reset, so that an export of the project before drops its results. */
  private generation = 0;
  /** The reports opened, by build key. */
  private readonly opened = new Set<string>();
  private readonly subtitle: HTMLElement;
  private readonly rows: HTMLElement;
  private readonly files: HTMLElement;
  private readonly notes: HTMLElement;
  private readonly count: HTMLElement;
  private readonly cancel: HTMLButtonElement;
  private readonly go: HTMLButtonElement;
  /** The status bar's leak check item. */
  readonly leakItem: HTMLButtonElement;

  constructor(core: ExportCore, host: ExportHost, frame: Pick<Frame, "addStatus"> | null) {
    this.core = core;
    this.host = host;
    const dialog = this.dialog = document.createElement("dialog");
    this.press = new PressGate(dialog);
    dialog.id = "export-dialog";
    dialog.className = "export-dialog";
    dialog.setAttribute("aria-labelledby", "export-title");
    dialog.setAttribute("aria-describedby", "export-subtitle");
    const head = el("header", "export-head");
    const titles = el("div");
    const title = el("h2");
    title.id = "export-title";
    title.textContent = "Export";
    this.subtitle = el("p", "export-subtitle");
    this.subtitle.id = "export-subtitle";
    titles.append(title, this.subtitle);
    const close = el("button", "export-close") as HTMLButtonElement;
    close.type = "button";
    close.setAttribute("aria-label", "Close");
    close.textContent = "✕";
    close.addEventListener("click", () => this.close());
    head.append(titles, close);
    this.rows = el("div", "export-rows");
    this.rows.setAttribute("role", "group");
    this.rows.setAttribute("aria-label", "Builds to export");
    this.files = el("ul", "export-files");
    this.files.setAttribute("aria-label", "Files");
    this.notes = el("div", "export-notes");
    const foot = el("footer", "export-foot");
    this.count = el("span", "export-count");
    this.count.setAttribute("role", "status");
    const buttons = el("div", "export-buttons");
    this.cancel = el("button") as HTMLButtonElement;
    this.cancel.type = "button";
    this.cancel.addEventListener("click", () => {
      // What the button says: an export may end while Stop is pressed.
      if (this.cancel.dataset.action === "stop") this.stop();
      else this.close();
    });
    this.go = el("button", "export-go") as HTMLButtonElement;
    this.go.type = "button";
    this.go.addEventListener("click", () => void this.run());
    buttons.append(this.cancel, this.go);
    foot.append(this.count, buttons);
    dialog.append(head, this.rows, this.files, this.notes, foot);
    // Escape closes the dialog; an export running goes on and the status
    // bar says when it is done.
    dialog.addEventListener("cancel", (e) => {
      e.preventDefault();
      this.close();
    });
    document.body.append(dialog);
    this.leakItem = el("button", "tb small export-leaks") as HTMLButtonElement;
    this.leakItem.type = "button";
    this.leakItem.hidden = true;
    this.leakItem.addEventListener("click", () => void this.open());
    frame?.addStatus({ element: this.leakItem, side: "end", order: -1 });
    this.draw();
  }

  /** Whether an export runs. */
  get busy(): boolean {
    return this.running;
  }

  /** Shows the dialog with the project's builds as they stand now. */
  async open(): Promise<void> {
    if (!this.dialog.open) this.dialog.showModal();
    await this.refresh();
    (this.rows.querySelector<HTMLElement>("button") ?? this.go).focus();
  }

  close(): void {
    if (this.dialog.open) this.dialog.close();
  }

  /** Reads the builds again, as after an edit of the manifest. */
  async refresh(): Promise<void> {
    try {
      [this.plan, this.settings] = await Promise.all([this.core.exportPlan(), this.core.settings()]);
    } catch (e) {
      this.plan = null;
      this.settings = null;
      this.host.status(e instanceof Error ? e.message : String(e));
    }
    this.off = this.readOff();
    this.draw();
  }

  /** Forgets the project's builds and states, as when another project opens. */
  reset(): void {
    // An export running belongs to the project before: it stops, and what
    // it still answers is dropped.
    this.press.cancel();
    this.generation += 1;
    this.running = false;
    this.stopping = false;
    this.plan = null;
    this.settings = null;
    this.states.clear();
    this.last = [];
    this.opened.clear();
    this.close();
    this.draw();
  }

  /** The builds ticked, in the plan's order. */
  chosen(): Build[] {
    return this.plan ? chosenBuilds(this.plan.builds.map((b) => b.build), this.off) : [];
  }

  /** A build's state, for tests. */
  stateOf(b: Build): BuildState {
    return this.states.get(buildKey(b)) ?? { state: "idle" };
  }

  /** What the dialog shows, for tests. */
  state(): { open: boolean; busy: boolean; chosen: Build[]; states: { build: Build; state: string; path: string | null }[];
    leaks: LeakSummary; notes: string[] } {
    return {
      open: this.dialog.open,
      busy: this.running,
      chosen: this.chosen(),
      states: (this.plan?.builds ?? []).map(({ build, path }) => {
        const s = this.stateOf(build);
        return { build, state: s.state === "done" ? (s.file.path ? "written" : "failed") : s.state,
          path: s.state === "done" ? s.file.path ?? path : path };
      }),
      leaks: leakSummary(this.last),
      notes: [...this.notes.querySelectorAll(".export-note > span:not(.export-mark)")].map((n) => n.textContent ?? ""),
    };
  }

  /** Takes an export made elsewhere (the palette's, a test's) as the builds' last states. */
  record(exported: Exported): void {
    const at = Date.now();
    for (const file of exported.files) this.states.set(buildKey(file.build), { state: "done", file, at });
    this.last = exported.files;
    this.draw();
  }

  /** Stops after the build being made. */
  stop(): void {
    if (this.running) this.stopping = true;
    this.draw();
  }

  /** Exports the builds ticked, one at a time, each written as it is made. */
  async run(): Promise<Exported | null> {
    if (this.running) return null;
    const builds = this.chosen();
    if (builds.length === 0) return null;
    const generation = this.generation;
    const current = () => this.generation === generation;
    this.running = true;
    this.stopping = false;
    for (const b of builds) this.states.set(buildKey(b), { state: "waiting" });
    this.last = [];
    this.draw();
    const files: ExportedFile[] = [];
    let pin: Exported["pin"] = this.plan?.pin ?? null;
    try {
      // What is typed is exported as the buffers hold it.
      await this.host.drained();
      for (const [i, b] of builds.entries()) {
        if (!current() || this.stopping) break;
        this.states.set(buildKey(b), { state: "building" });
        this.progress(`Building ${i + 1} of ${builds.length}: ${buildName(b)}…`);
        this.draw();
        let exported: Exported;
        try {
          exported = await this.core.exportBuilds([b]);
        } catch (e) {
          const problem = e instanceof Error ? e.message : String(e);
          exported = { pin, files: [{ build: b, path: null, errors: 0, warnings: 0, problem, leaks: null, leakMessages: [],
            diagnostics: [], report: null, ms: 0 }] };
        }
        if (!current()) break;
        pin = exported.pin;
        for (const file of exported.files) {
          this.states.set(buildKey(file.build), { state: "done", file, at: Date.now() });
          files.push(file);
        }
        this.last = files;
      }
    } finally {
      if (current()) {
        for (const b of builds) if (this.stateOf(b).state !== "done") this.states.set(buildKey(b), { state: "idle" });
        this.running = false;
        this.stopping = false;
      }
    }
    if (!current()) return null;
    const done: Exported = { pin, files };
    this.host.status(summary(done, builds.length));
    this.draw();
    return done;
  }

  private progress(text: string): void {
    this.count.textContent = text;
  }

  private draw(): void {
    // Once a button pressed in it has had its click (#1880): an export
    // running draws again as each file is done.
    this.press.run(() => this.redraw());
  }

  private redraw(): void {
    const plan = this.plan;
    const builds = plan?.builds.map((b) => b.build) ?? [];
    const chosen = this.chosen();
    // The subtitle: the project and the compiler that builds it.
    const project = this.host.project();
    const pin = plan?.pin ?? null;
    this.subtitle.textContent = [project, pin ? (pin.matches ? `built with Folio ${pin.compiler}, as the project pins`
      : `built with Folio ${pin.compiler}, not the pinned ${pin.pinned}: files may differ from those the pin promises`) : null]
      .filter(Boolean).join(" · ");
    this.subtitle.classList.toggle("warning", pin !== null && !pin.matches);
    this.drawRows(builds);
    this.drawFiles(chosen);
    this.drawNotes();
    // The footer: how many files, or the progress, and the buttons.
    if (!this.running) {
      this.count.textContent = plan === null ? "No project is open."
        : chosen.length === 0 ? "Tick the files to export." : `${chosen.length} file${chosen.length === 1 ? "" : "s"}`;
    }
    this.cancel.textContent = this.running ? (this.stopping ? "Stopping…" : "Stop") : "Close";
    this.cancel.dataset.action = this.running ? "stop" : "close";
    this.cancel.disabled = this.stopping;
    this.go.textContent = this.running ? "Exporting…"
      : `Export ${chosen.length === 0 ? "" : `${chosen.length} `}file${chosen.length === 1 ? "" : "s"}`;
    this.go.disabled = this.running || chosen.length === 0;
    for (const input of this.rows.querySelectorAll<HTMLButtonElement | HTMLSelectElement>("button, select")) input.disabled = this.running;
    this.drawLeakItem();
  }

  private drawRows(builds: Build[]): void {
    const { variants, versions } = checklist(builds);
    const rows: HTMLElement[] = variants.map(({ variant, targets }) => {
      const row = el("div", "export-row");
      const name = el("span", "export-name");
      name.textContent = variantName(variant);
      name.id = `export-variant-${variant ?? ""}`;
      const chips = el("div", "export-chips");
      chips.setAttribute("role", "group");
      chips.setAttribute("aria-labelledby", name.id);
      for (const target of targets) {
        const key = cellKey(variant, target);
        chips.append(this.chip(targetName(target), key, `${variantName(variant)} ${targetName(target)}`));
      }
      row.append(name, chips);
      return row;
    });
    if (versions.length > 0) {
      const row = el("div", "export-row");
      const name = el("span", "export-name");
      name.textContent = "Versions";
      name.id = "export-versions";
      const chips = el("div", "export-chips");
      chips.setAttribute("role", "group");
      chips.setAttribute("aria-labelledby", name.id);
      for (const version of versions) chips.append(this.chip(version, versionKey(version), `Version ${version}`));
      const note = el("span", "export-hint");
      note.textContent = "each version has its own numbering and mark scheme";
      chips.append(note);
      row.append(name, chips);
      rows.push(row);
    }
    if (this.settings && builds.some((b) => b.target === "docx" || b.target === "pptx")) {
      const row = el("div", "export-row export-office");
      row.append(officeField(this.settings, (mode) => void this.setOffice(mode)));
      rows.push(row);
    }
    this.rows.replaceChildren(...rows);
  }

  /** Writes how Word and PowerPoint files are made to the project's settings, for the next export. */
  private async setOffice(mode: Settings["office"]): Promise<void> {
    const generation = this.generation;
    let settings = this.settings;
    try {
      settings = await this.core.editSettings({ op: "setOffice", mode });
    } catch (e) {
      this.host.status(e instanceof Error ? e.message : String(e));
    }
    if (this.generation !== generation) return;
    this.settings = settings;
    this.draw();
    this.rows.querySelector<HTMLElement>("select")?.focus();
  }

  private chip(label: string, key: string, name: string): HTMLButtonElement {
    const chip = el("button", "export-chip") as HTMLButtonElement;
    chip.type = "button";
    const on = !this.off.has(key);
    chip.setAttribute("aria-pressed", String(on));
    chip.setAttribute("aria-label", name);
    chip.textContent = label;
    chip.addEventListener("click", () => {
      if (this.off.has(key)) this.off.delete(key);
      else this.off.add(key);
      this.keepOff();
      this.draw();
      this.rows.querySelector<HTMLElement>(`button[aria-label="${CSS.escape(name)}"]`)?.focus();
    });
    return chip;
  }

  private drawFiles(chosen: Build[]): void {
    const paths = new Map((this.plan?.builds ?? []).map((b) => [buildKey(b.build), b.path]));
    this.files.replaceChildren(...chosen.map((b) => {
      const key = buildKey(b);
      const s = this.stateOf(b);
      const item = el("li", "export-file");
      item.dataset.state = s.state === "done" ? (s.file.path ? "written" : "failed") : s.state;
      const name = el("span", "export-file-name");
      name.textContent = buildName(b);
      const path = el("span", "export-path");
      path.textContent = paths.get(key) ?? "writes no file";
      const state = el("span", "export-state");
      state.textContent = stateText(s);
      item.append(name, path, state);
      if (s.state === "done") {
        const lines = fileLines(s.file);
        if (lines.length > 0) {
          const toggle = el("button", "export-more") as HTMLButtonElement;
          toggle.type = "button";
          const open = this.opened.has(key);
          toggle.setAttribute("aria-expanded", String(open));
          toggle.textContent = open ? "Hide report" : "See report";
          toggle.setAttribute("aria-label", `${open ? "Hide" : "See"} the report of ${buildName(b)}`);
          toggle.addEventListener("click", () => {
            if (this.opened.has(key)) this.opened.delete(key);
            else this.opened.add(key);
            this.draw();
            this.files.querySelector<HTMLElement>(`[aria-label$="report of ${CSS.escape(buildName(b))}"]`)?.focus();
          });
          item.append(toggle);
          if (open) {
            const list = el("ul", "export-report");
            list.replaceChildren(...lines.map((line) => {
              const li = el("li");
              li.textContent = line;
              return li;
            }));
            item.append(list);
          }
        }
      }
      return item;
    }));
  }

  private drawNotes(): void {
    const notes: HTMLElement[] = [];
    const leaks = leakSummary(this.last);
    if (leaks.state === "leaked") {
      notes.push(note("error", `The leak check found what a variant hides in another's file, so it was not written: ${leaks.found.join("; ")}.`));
    } else if (leaks.state === "incomplete") {
      notes.push(note("warning", `The leak check could not search all of a file's text, so it cannot say that nothing leaked: `
        + `${leaks.found.join("; ")}.`));
    } else if (leaks.state === "passed") {
      notes.push(note("ok", `Leak check passed: nothing a variant hides reaches another's file, in ${leaks.passed} file${leaks.passed === 1 ? "" : "s"}.`));
    } else if (leaks.state === "unchecked" || (this.last.length === 0 && this.plan?.checksLeaks === false)) {
      notes.push(note("info", "This project does not run the leak check: it has no numbering group of two variants, or "
        + "its settings turn the check off."));
    } else if (this.last.length === 0 && this.plan?.checksLeaks) {
      notes.push(note("info", "Each file is checked for leaks as it is built: one that shows what its variant hides is not written."));
    }
    // The Word and PowerPoint files that differ from the pages, in one
    // line: each file's own list opens under its row.
    const differ = this.last.map((f) => ({ f, n: f.report ? reportLines(f.report).length : 0 })).filter((d) => d.n > 0);
    if (differ.length > 0) {
      notes.push(note("warning", `${differ.map(({ f, n }) => `${buildName(f.build)}: ${n} ${n === 1 ? "thing" : "things"}`)
        .join("; ")} look different from Folio's pages. See each file's report above.`));
    }
    const failed = this.last.filter((f) => f.path === null && f.leaks !== "leaked");
    if (failed.length > 0) {
      notes.push(note("error", `Not written: ${failed.map((f) => `${buildName(f.build)} (${f.problem ?? "failed"})`).join("; ")}.`));
    }
    this.notes.replaceChildren(...notes);
  }

  private drawLeakItem(): void {
    const leaks = leakSummary(this.last);
    const item = this.leakItem;
    item.hidden = leaks.state === "none";
    item.dataset.state = leaks.state;
    item.textContent = leaks.state === "passed" ? "Leak check passed" : leaks.state === "leaked" ? "Leak found"
      : leaks.state === "incomplete" ? "Leak check incomplete" : "Leak check off";
    item.title = leaks.found.length > 0 ? leaks.found.join("\n") : "The last export's leak check: open the export dialog";
  }

  private storageKey(): string | null {
    const project = this.host.project();
    return project === null ? null : `folio-studio:export:${project}`;
  }

  private readOff(): Set<string> {
    const key = this.storageKey();
    const kept = key === null ? null : this.host.storage?.getItem(key) ?? null;
    try {
      const parsed: unknown = kept === null ? [] : JSON.parse(kept);
      return new Set(Array.isArray(parsed) ? parsed.filter((k): k is string => typeof k === "string") : []);
    } catch {
      return new Set();
    }
  }

  private keepOff(): void {
    const key = this.storageKey();
    if (key !== null) this.host.storage?.setItem(key, JSON.stringify([...this.off]));
  }
}

/** A build's state in words. */
export function stateText(s: BuildState): string {
  switch (s.state) {
    case "idle": return "not exported yet";
    case "waiting": return "waiting";
    case "building": return "building…";
    case "done": {
      const when = new Date(s.at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
      const f = s.file;
      const warnings = f.warnings > 0 ? `, ${f.warnings} warning${f.warnings === 1 ? "" : "s"}` : "";
      return f.path ? `written at ${when}${warnings}` : `not written: ${f.problem ?? "failed"}`;
    }
  }
}

/** What a file's report lists: the export report's differences, then its warnings and errors. */
export function fileLines(f: ExportedFile): string[] {
  return [...(f.report ? reportLines(f.report) : []), ...f.diagnostics.map((d) =>
    `${d.severity === "error" ? "Error" : "Warning"}: ${d.message}${d.at ? ` (${d.at})` : ""}${d.hints.length > 0 ? `. ${d.hints.join(" ")}` : ""}`)];
}

/** The status bar's line after an export. */
export function summary(exported: Exported, asked: number): string {
  const written = exported.files.filter((f) => f.path !== null);
  const failed = exported.files.filter((f) => f.path === null);
  let line = written.length === 0 ? "Nothing exported." : `Exported ${written.map((f) => f.path).join(", ")}.`;
  if (failed.length > 0) line += ` Not exported: ${failed.map((f) => `${buildName(f.build)} (${f.problem ?? "failed"})`).join("; ")}.`;
  if (exported.files.length < asked) line += ` Stopped before ${asked - exported.files.length} more.`;
  const pin = exported.pin;
  if (pin && !pin.matches) line += ` Built with Folio ${pin.compiler}, not the pinned ${pin.pinned}: the output may differ.`;
  return line;
}

function note(kind: "ok" | "info" | "warning" | "error", words: string): HTMLElement {
  const box = el("div", "export-note");
  box.dataset.kind = kind;
  if (kind === "error") box.setAttribute("role", "alert");
  const mark = el("span", "export-mark");
  mark.setAttribute("aria-hidden", "true");
  mark.textContent = kind === "ok" ? "✓" : kind === "info" ? "i" : "!";
  const span = el("span");
  span.textContent = words;
  box.append(mark, span);
  return box;
}

function el(tag: string, className?: string): HTMLElement {
  const e = document.createElement(tag);
  if (className) e.className = className;
  return e;
}
