// Project settings (#160): `folio.toml` as a form, so that a project's
// language, stylesheets, switches, variants with their targets and switches,
// numbering groups and output are set without opening the file. Each change goes to the core,
// which writes the manifest with its comments and layout kept
// (`folio::manifest_edit`); a change the manifest's rules refuse is shown
// in the dialog and nothing is written.

import { PressGate, redrawFields, Refusals, restoreTyped } from "@folio/panels";

/** How Word and PowerPoint files are written (SPEC §11.5). */
export type OfficeMode = "editable" | "match-pdf";

/** What `Project.settings()` answers. */
export interface Settings {
  entry: string;
  lang: string;
  styles: string[];
  /** What differs between variants, each with its values, the default first. */
  switches: { name: string; values: string[] }[];
  /** `switches`: the value of each switch in the variant, by name. */
  variants: { name: string; targets: string[]; styles: string[]; switches: Record<string, string>; office: OfficeMode | null }[];
  groups: { name: string; variants: string[]; counters: string[] }[];
  output: string;
  embedFonts: boolean;
  /** How Word and PowerPoint files are written, where a variant does not say itself. */
  office: OfficeMode;
  targets: string[];
}

/** A change, as `Project.editSettings` takes it. */
export type SettingsChange =
  | { op: "setLang"; lang: string }
  | { op: "setStyles"; variant: string | null; styles: string[] }
  | { op: "setSwitch"; name: string; values: string[] }
  | { op: "removeSwitch"; name: string }
  | { op: "setSwitchValue"; variant: string; switch: string; value: string }
  | { op: "addVariant"; name: string; targets: string[] }
  | { op: "removeVariant"; name: string }
  | { op: "setTargets"; variant: string; targets: string[] }
  | { op: "setGroup"; name: string; variants: string[]; counters: string[] }
  | { op: "removeGroup"; name: string }
  | { op: "setOutput"; path: string }
  | { op: "setEmbedFonts"; on: boolean }
  | { op: "setOffice"; mode: OfficeMode }
  | { op: "pinCompiler" };

/** The core's calls the dialog makes. */
export interface SettingsCore {
  settings(): Promise<Settings>;
  editSettings(change: SettingsChange): Promise<Settings>;
}

/** A comma-separated list as items, without empty ones. */
const items = (text: string) => text.split(",").map((s) => s.trim()).filter((s) => s !== "");

/** The settings dialog. */
export class SettingsDialog {
  private readonly dialog: HTMLDialogElement;
  private readonly body: HTMLElement;
  private readonly press: PressGate;
  private readonly error: HTMLElement;
  private readonly core: SettingsCore;
  private shown: Settings | null = null;
  /** The last change asked for, which the next waits for; it never fails. */
  private queue: Promise<unknown> = Promise.resolve();
  private readonly refusals = new Refusals();
  /** How many changes have been made since the dialog opened. */
  changes = 0;

  constructor(dialog: HTMLDialogElement, core: SettingsCore) {
    this.dialog = dialog;
    this.core = core;
    this.body = dialog.querySelector(".settings-body")!;
    this.press = new PressGate(this.body);
    this.error = dialog.querySelector(".settings-error")!;
    dialog.querySelector(".settings-close")!.addEventListener("click", () => dialog.close());
  }

  /** Shows the dialog with the project's settings. */
  async open(): Promise<void> {
    this.error.textContent = "";
    this.changes = 0;
    this.draw(await this.core.settings());
    if (!this.dialog.open) this.dialog.showModal();
    this.body.querySelector<HTMLElement>("input")?.focus();
  }

  /** What the dialog shows, for tests; null while it is closed. */
  state(): { lang: string; switches: string[]; variants: string[]; values: string[]; groups: string[]; error: string } | null {
    const s = this.shown;
    if (!this.dialog.open || !s) return null;
    return {
      lang: s.lang,
      switches: s.switches.map((w) => `${w.name}: ${w.values.join(" ")}`),
      variants: s.variants.map((v) => `${v.name}: ${v.targets.join(" ")}`),
      values: s.variants.map((v) => `${v.name}: ${s.switches.map((w) => v.switches[w.name]).join(" ")}`),
      groups: s.groups.map((g) => `${g.name}: ${g.variants.join(" ")} / ${g.counters.join(" ")}`),
      error: this.error.textContent ?? "",
    };
  }

  /**
   * Makes a change; shows why where the core refuses it. Changes are made
   * one after another: one given as a function is read from the settings
   * the changes before it left, null where it has nothing left to change.
   */
  change(change: SettingsChange | ((now: Settings) => SettingsChange | null)): Promise<boolean> {
    const at = this.refusals.asked();
    const made = this.queue.then(() => this.make(change, at));
    this.queue = made;
    return made;
  }

  private async make(change: SettingsChange | ((now: Settings) => SettingsChange | null), at: number): Promise<boolean> {
    try {
      const asked = typeof change !== "function" ? change : this.shown && change(this.shown);
      if (!asked) return false;
      const settings = await this.core.editSettings(asked);
      // Why a change before it was refused, since it was asked for, stays.
      if (this.refusals.clears(at)) this.error.textContent = "";
      this.changes += 1;
      this.draw(settings);
      return true;
    } catch (e) {
      // The controls go back to what the manifest holds.
      this.refusals.refused();
      if (this.shown) this.draw(this.shown);
      this.error.textContent = e instanceof Error ? e.message.replace(/^Error: /u, "") : String(e);
      return false;
    }
  }

  /** Reads the settings again where the dialog is open: `folio.toml` changed elsewhere. */
  async reload(): Promise<void> {
    if (this.dialog.open) this.draw(await this.core.settings(), true);
  }

  /** Draws `settings`; with `keepTyped`, text typed in a field and not committed stays. */
  private draw(settings: Settings, keepTyped = false): void {
    this.shown = settings;
    // Leaving a field for a button makes the field's change while the
    // button is pressed: drawn once the button has had its click (#1880).
    this.press.run(() => this.redraw(settings, keepTyped));
  }

  private redraw(settings: Settings, keepTyped: boolean): void {
    const active = document.activeElement as HTMLElement | null;
    const focused = active?.dataset.key ?? null;
    const text = active instanceof HTMLInputElement && active.type === "text"
      ? { value: active.value, start: active.selectionStart, end: active.selectionEnd } : null;
    // Text typed and not yet committed stays: a reload while a new
    // variant's name is typed must not take it away, nor the answer to a
    // change what is typed in the next field by then.
    const typed = new Map<string, { value: string; drawn: string | undefined }>();
    for (const i of this.body.querySelectorAll<HTMLInputElement>("input[type=text][data-key]")) {
      if ((keepTyped || i === document.activeElement) && i.value !== i.dataset.drawn) typed.set(i.dataset.key!, { value: i.value, drawn: i.dataset.drawn });
    }
    const sections: HTMLElement[] = [
      this.general(settings), this.switches(settings), this.variants(settings), this.groups(settings), this.output(settings),
    ];
    redrawFields(this.body, () => this.body.replaceChildren(...sections));
    for (const [key, { value, drawn }] of typed) {
      const i = this.body.querySelector<HTMLInputElement>(`input[type=text][data-key="${CSS.escape(key)}"]`);
      // Not over a value the file has been given since.
      if (i && i.dataset.drawn === drawn) restoreTyped(i, value);
    }
    if (focused) this.body.querySelector<HTMLElement>(`[data-key="${CSS.escape(focused)}"]`)?.focus();
    const now = document.activeElement;
    // The caret or the selection stands where the text is as it was, typed
    // or not, so that what is typed next goes where it was going (#2028).
    if (text && now instanceof HTMLInputElement && now.dataset.key === focused && now.value === text.value) {
      now.setSelectionRange(text.start, text.end);
    }
  }

  private general(s: Settings): HTMLElement {
    const field = fieldset("Document");
    field.append(
      textField("Language", s.lang, "lang", "A language tag such as en-GB or pl",
        (v) => this.change({ op: "setLang", lang: v })),
      textField("Stylesheets", s.styles.join(", "), "styles", "Paths in the project, separated by commas",
        (v) => this.change({ op: "setStyles", variant: null, styles: items(v) })),
    );
    return field;
  }

  private switches(s: Settings): HTMLElement {
    const field = fieldset("Switches");
    const note = document.createElement("p");
    note.className = "settings-note";
    note.textContent = "What differs between variants, such as who a copy is for. Give each switch its values, the usual one first.";
    field.append(note);
    for (const w of s.switches) {
      const row = document.createElement("div");
      row.className = "settings-group";
      const name = document.createElement("strong");
      name.textContent = w.name;
      const values = input(w.values.join(", "), `switch:${w.name}`, `${w.name}: values`);
      onCommit(values, (value) => this.change({ op: "setSwitch", name: w.name, values: items(value) }));
      row.append(name, values, button("Remove", `Remove the switch ${w.name}`,
        () => this.change({ op: "removeSwitch", name: w.name })));
      field.append(row);
    }
    const add = document.createElement("div");
    add.className = "settings-add";
    const name = input("", "new-switch", "New switch's name");
    name.placeholder = "New switch";
    const values = input("", "new-switch-values", "New switch's values");
    values.placeholder = "student, teacher";
    add.append(name, values, button("Add Switch", "Add the switch with its values", () => {
      const n = name.value.trim();
      if (!n) return;
      if (s.switches.some((w) => w.name === n)) {
        this.error.textContent = `there is a switch \`${n}\` already`;
        return;
      }
      void this.change({ op: "setSwitch", name: n, values: items(values.value) });
    }));
    field.append(add);
    return field;
  }

  private variants(s: Settings): HTMLElement {
    const field = fieldset("Variants");
    const table = document.createElement("table");
    const head = table.createTHead().insertRow();
    for (const name of ["Variant", ...s.targets.map((t) => t.toUpperCase()), ...s.switches.map((w) => w.name), "Stylesheets", ""]) {
      const th = document.createElement("th");
      th.textContent = name;
      head.append(th);
    }
    const body = table.createTBody();
    for (const v of s.variants) {
      const row = body.insertRow();
      const name = document.createElement("th");
      name.scope = "row";
      name.textContent = v.name;
      row.append(name);
      for (const target of s.targets) {
        const box = document.createElement("input");
        box.type = "checkbox";
        box.checked = v.targets.includes(target);
        box.dataset.key = `target:${v.name}:${target}`;
        box.setAttribute("aria-label", `${v.name}: ${target}`);
        box.addEventListener("change", () => {
          const on = box.checked;
          void this.change((now) => {
            const had = now.variants.find((x) => x.name === v.name)?.targets;
            return had ? { op: "setTargets", variant: v.name,
              targets: now.targets.filter((t) => (t === target ? on : had.includes(t))) } : null;
          });
        });
        row.insertCell().append(box);
      }
      for (const w of s.switches) {
        const select = document.createElement("select");
        for (const value of w.values) select.add(new Option(value, value));
        select.value = v.switches[w.name] ?? "";
        select.dataset.key = `switch:${v.name}:${w.name}`;
        select.setAttribute("aria-label", `${v.name}: ${w.name}`);
        select.addEventListener("change", () =>
          void this.change({ op: "setSwitchValue", variant: v.name, switch: w.name, value: select.value }));
        row.insertCell().append(select);
      }
      const styles = input(v.styles.join(", "), `styles:${v.name}`, `${v.name}: stylesheets`);
      onCommit(styles, (value) => this.change({ op: "setStyles", variant: v.name, styles: items(value) }));
      row.insertCell().append(styles);
      row.insertCell().append(button(`Remove`, `Remove the variant ${v.name}`,
        () => this.change({ op: "removeVariant", name: v.name })));
    }
    const add = document.createElement("div");
    add.className = "settings-add";
    const name = input("", "new-variant", "New variant's name");
    name.placeholder = "New variant";
    add.append(name, button("Add Variant", "Add the variant, built as PDF", () => {
      const v = name.value.trim();
      if (v) void this.change({ op: "addVariant", name: v, targets: ["pdf"] });
    }));
    // Many switches make a wide table, which scrolls by itself.
    const scroll = document.createElement("div");
    scroll.className = "settings-table";
    scroll.append(table);
    field.append(scroll, add);
    return field;
  }

  private groups(s: Settings): HTMLElement {
    const field = fieldset("Numbering groups");
    const note = document.createElement("p");
    note.className = "settings-note";
    note.textContent = "Variants in a group number their shared counters alike, and the leak check keeps what one hides out of the others.";
    field.append(note);
    for (const g of s.groups) {
      const group = document.createElement("div");
      group.className = "settings-group";
      const title = document.createElement("strong");
      title.textContent = g.name;
      group.append(title);
      for (const v of s.variants) {
        const label = document.createElement("label");
        const box = document.createElement("input");
        box.type = "checkbox";
        box.checked = g.variants.includes(v.name);
        box.dataset.key = `group:${g.name}:${v.name}`;
        box.addEventListener("change", () => {
          const on = box.checked;
          void this.change((now) => {
            const had = now.groups.find((x) => x.name === g.name);
            return had ? { op: "setGroup", name: g.name, counters: had.counters,
              variants: now.variants.map((x) => x.name).filter((x) => (x === v.name ? on : had.variants.includes(x))) } : null;
          });
        });
        label.append(box, ` ${v.name}`);
        group.append(label);
      }
      const counters = input(g.counters.join(", "), `counters:${g.name}`, `${g.name}: shared counters`);
      onCommit(counters, (value) =>
        this.change((now) => {
          const had = now.groups.find((x) => x.name === g.name);
          return had ? { op: "setGroup", name: g.name, variants: had.variants, counters: items(value) } : null;
        }));
      const label = document.createElement("label");
      label.append("Shared counters ", counters);
      group.append(label, button("Remove", `Remove the numbering group ${g.name}`,
        () => this.change({ op: "removeGroup", name: g.name })));
      field.append(group);
    }
    if (s.variants.length >= 2) {
      const add = document.createElement("div");
      add.className = "settings-add";
      const name = input("", "new-group", "New numbering group's name");
      name.placeholder = "New group";
      add.append(name, button("Add Group", "Add a group of every variant, sharing no counters yet", () => {
        const n = name.value.trim();
        if (n) void this.change((now) => ({ op: "setGroup", name: n, variants: now.variants.map((v) => v.name), counters: [] }));
      }));
      field.append(add);
    }
    return field;
  }

  private output(s: Settings): HTMLElement {
    const field = fieldset("Output");
    const embed = document.createElement("label");
    const box = document.createElement("input");
    box.type = "checkbox";
    box.checked = s.embedFonts;
    box.dataset.key = "embed-fonts";
    box.addEventListener("change", () => void this.change({ op: "setEmbedFonts", on: box.checked }));
    embed.append(box, " Embed fonts in Word and PowerPoint files");
    field.append(
      textField("Output paths", s.output, "output", "{dir}, {stem}, {variant}, {version} and {ext} stand for each output's",
        (v) => this.change({ op: "setOutput", path: v })),
      officeField(s, (mode) => void this.change({ op: "setOffice", mode })),
      embed,
    );
    return field;
  }
}

/** The modes as people name them. */
const OFFICE_MODES: [OfficeMode, string][] = [
  ["editable", "Easy to edit"],
  ["match-pdf", "Look like the PDF"],
];

/**
 * The choice of how Word and PowerPoint files are written, here and in the
 * export dialog. A variant that says it itself in `folio.toml` is named, as
 * the choice does not reach it.
 */
export function officeField(s: Settings, set: (mode: OfficeMode) => void): HTMLElement {
  const field = document.createElement("label");
  field.className = "settings-office";
  const select = document.createElement("select");
  select.dataset.key = "office";
  for (const [mode, name] of OFFICE_MODES) select.append(new Option(name, mode, false, mode === s.office));
  select.addEventListener("change", () => set(select.value as OfficeMode));
  field.append("Word and PowerPoint files ", select);
  const own = s.variants.filter((v) => v.office !== null && v.office !== s.office);
  if (own.length > 0) {
    const note = document.createElement("span");
    note.className = "settings-note";
    note.textContent = own.map((v) => `${v.name}: ${OFFICE_MODES.find(([m]) => m === v.office)![1].toLowerCase()}`).join(", ");
    field.append(" ", note);
  }
  return field;
}

function fieldset(legend: string): HTMLFieldSetElement {
  const field = document.createElement("fieldset");
  const l = document.createElement("legend");
  l.textContent = legend;
  field.append(l);
  return field;
}

function input(value: string, key: string, label: string): HTMLInputElement {
  const i = document.createElement("input");
  i.type = "text";
  i.value = value;
  i.dataset.key = key;
  i.dataset.drawn = value;
  i.setAttribute("aria-label", label);
  i.spellcheck = false;
  return i;
}

/** Calls `commit` with a text field's value when it is changed and left, or on Enter. */
function onCommit(field: HTMLInputElement, commit: (value: string) => unknown): void {
  let last = field.value;
  const done = () => {
    if (field.value === last) return;
    last = field.value;
    // Written, so a redraw shows what the manifest has.
    field.dataset.drawn = last;
    void commit(field.value);
  };
  field.addEventListener("change", done);
  field.addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); done(); } });
}

function textField(label: string, value: string, key: string, hint: string,
  commit: (value: string) => unknown): HTMLElement {
  const wrap = document.createElement("label");
  wrap.className = "settings-field";
  const i = input(value, key, label);
  i.removeAttribute("aria-label");
  i.title = hint;
  onCommit(i, commit);
  wrap.append(`${label} `, i);
  return wrap;
}

function button(text: string, label: string, click: () => unknown): HTMLButtonElement {
  const b = document.createElement("button");
  b.type = "button";
  b.textContent = text;
  b.setAttribute("aria-label", label);
  b.addEventListener("click", () => void click());
  return b;
}
