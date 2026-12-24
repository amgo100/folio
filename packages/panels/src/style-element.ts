// The style editor and the master editor as web components, themed as the
// other panels are (`element.ts`):
//
//   <folio-style-editor>   StyleEditor: the element's rules, each declaration
//                          editable, new rules, and formatting it alone as the
//                          project's mode allows
//   <folio-master-editor>  MasterEditor: page masters with their headers and
//                          footers, slide masters, layouts, and new masters
//
// A value is written as a stylesheet writes it (`14pt`, `$accent`, `A4
// landscape`); Enter or leaving the field makes the edit, and an empty value
// takes the declaration away. Each editable row has the `part` name
// `declaration`, each rule `rule`.

import { el, PanelElement } from "./element.ts";
import type { MasterEditor, MasterEntry } from "./masters.ts";
import type { RuleRef, SheetRule, StyleEditor } from "./style.ts";

const STYLE = `
.rule { border-bottom: 1px solid var(--folio-panel-border, rgba(0,0,0,0.15)); padding: 2px 0 4px; }
.rule .head { display: flex; gap: var(--folio-panel-gap, 6px); align-items: baseline; }
.rule .head .where { margin-left: auto; }
.decl { display: grid; grid-template-columns: minmax(8em, max-content) 1fr; gap: 0 var(--folio-panel-gap, 6px); align-items: center; }
.decl input, .add input { font-family: ui-monospace, monospace; }
.add { display: grid; grid-template-columns: minmax(8em, max-content) 1fr max-content; gap: 0 var(--folio-panel-gap, 6px); margin-top: 2px; }
.mode { padding: 4px 0; }
.error { color: var(--folio-panel-error, #cf222e); padding: 2px 0; }
`;

/** A value field that makes its edit on Enter or when left with another value. */
function valueField(key: string, value: string, label: string, onSet: (value: string | null) => void): HTMLInputElement {
  const input = el("input");
  input.dataset.key = key;
  input.value = value;
  input.setAttribute("aria-label", label);
  // The value last committed: Enter commits and the change event that
  // follows when the field loses focus finds nothing new, so an edit is
  // made once, against the ranges it was read with.
  let committed = value;
  const set = () => {
    const next = input.value.trim();
    if (next === committed) return;
    committed = next;
    onSet(next === "" ? null : next);
  };
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter") set();
    else if (e.key === "Escape") input.value = committed;
  });
  input.addEventListener("change", set);
  return input;
}

/** A row that adds a property: its name (from `names` as offered) and value. */
function addRow(key: string, names: string[] | null, onAdd: (property: string, value: string) => void): HTMLElement {
  const row = el("div", "add");
  row.setAttribute("part", "add");
  const property = el("input");
  property.dataset.key = `${key}:property`;
  property.placeholder = "property";
  property.setAttribute("aria-label", "New property");
  if (names && names.length > 0) {
    const list = el("datalist");
    list.id = `${key}:names`.replace(/[^\w-]/gu, "_");
    for (const name of names) list.append(Object.assign(el("option"), { value: name }));
    property.setAttribute("list", list.id);
    row.append(list);
  }
  const value = el("input");
  value.dataset.key = `${key}:value`;
  value.placeholder = "value";
  value.setAttribute("aria-label", "New value");
  const add = el("button", undefined, "Add");
  const go = () => {
    const p = property.value.trim();
    const v = value.value.trim();
    if (p && v) onAdd(p, v);
  };
  add.addEventListener("click", go);
  value.addEventListener("keydown", (e) => {
    if (e.key === "Enter") go();
  });
  row.append(property, value, add);
  return row;
}

/**
 * What names a rule's fields across redraws: what it selects and which of
 * the rules like it in `among` it is, since an edit above it moves its bytes.
 */
function ruleKey(rule: SheetRule, among: readonly SheetRule[]): string {
  const name = (r: SheetRule) => [r.path, ...r.scopes, r.master ?? "", r.selector].join(":");
  return `${name(rule)}:${among.filter((r) => name(r) === name(rule)).indexOf(rule)}`;
}

/** A rule's declarations, each editable, and a row to add one; a package's are only shown. */
function ruleBlock(rule: SheetRule, among: readonly SheetRule[], title: string, onSet: (property: string, value: string | null) => void,
  onReveal: (() => void) | null, names: string[] | null,
  onAdd: (property: string, value: string) => void = (p, v) => onSet(p, v)): HTMLElement {
  const box = el("div", "rule");
  box.setAttribute("part", "rule");
  const head = el("div", "head");
  head.append(el("code", undefined, title));
  if (rule.scopes.length > 0) head.append(el("span", "muted", rule.scopes.map((s) => `@${s}`).join(" ")));
  const where = el("button", "where muted", rule.path);
  where.disabled = !onReveal;
  if (onReveal) where.addEventListener("click", onReveal);
  if (rule.package) head.append(el("span", "muted", `from ${rule.package}, read-only`));
  head.append(where);
  box.append(head);
  const key = `${title}:${ruleKey(rule, among)}`;
  rule.declarations.forEach((d, i) => {
    // A property declared again later in the rule: the later one wins and
    // is the one edited; this one is shown as overridden.
    const later = rule.declarations.slice(i + 1).some((x) => x.property === d.property);
    const row = el("label", "decl");
    if (later) {
      row.append(el("span", "muted", d.property), el("s", "muted", d.value));
    } else if (rule.package) {
      row.setAttribute("part", "declaration");
      row.append(el("span", undefined, d.property), el("span", undefined, d.value));
    } else {
      row.setAttribute("part", "declaration");
      row.append(el("span", undefined, d.property),
        valueField(`${key}:${d.property}`, d.value, `${d.property} in ${title}`, (v) => onSet(d.property, v)));
    }
    box.append(row);
  });
  if (!rule.package) box.append(addRow(key, names, onAdd));
  return box;
}

/** `<folio-style-editor>`: edits the rules of the inspector's element and formats it as the mode allows. */
export class FolioStyleEditorElement extends PanelElement<StyleEditor> {
  constructor() {
    super(STYLE);
  }
  protected render(model: StyleEditor, body: HTMLElement): void {
    if (model.error) body.append(el("div", "error", model.error));
    const element = model.element;
    if (!element) {
      body.append(el("div", "empty", "No element at the caret."));
      return;
    }
    const name = element.label ? `${element.name} <${element.label}>` : element.name;
    body.append(el("div", "heading", name));

    body.append(el("div", "heading", "Rules"));
    if (element.rules.length === 0) body.append(el("div", "empty", "No rule of the project's stylesheets styles it."));
    for (const rule of element.rules) {
      body.append(ruleBlock(rule, element.rules, rule.selector, (p, v) => void model.setProperty(rule, p, v), () => model.reveal(rule), null));
    }
    const fresh = element.suggestions.filter((s): s is Extract<RuleRef, { selector: string }> =>
      "selector" in s && !element.rules.some((r) => r.selector === s.selector && r.scopes.length === 0));
    for (const s of fresh) {
      const box = el("div", "rule");
      box.setAttribute("part", "rule");
      const head = el("div", "head");
      head.append(el("span", "muted", "New rule"), el("code", undefined, s.selector), el("span", "where muted", s.path));
      box.append(head, addRow(`new:${s.path}:${s.selector}`, null, (p, v) => void model.setProperty(s, p, v)));
      body.append(box);
    }

    const forShown = model.forShown();
    const mode = el("div", "mode");
    mode.setAttribute("part", "formatting");
    if (model.localFormatting) {
      mode.append(el("div", "heading", "Local formatting"),
        el("div", "muted", "Tracked overrides on this element only."));
      mode.append(addRow("local", null, (p, v) => void forShown(() => model.format(p, v))));
      const promote = el("button", undefined, "Move its overrides to an id rule");
      promote.addEventListener("click", () => void forShown(() => model.promote({ kind: "id" })));
      mode.append(promote);
    } else if (model.idRule) {
      mode.append(el("div", "heading", "This element only"),
        el("div", "muted", "Strict mode: writes its id rule in the overrides sheet."));
      mode.append(addRow("id", null, (p, v) => void forShown(() => model.format(p, v))));
    } else if (model.classesOnly) {
      mode.append(el("div", "heading", "New class"),
        el("div", "muted", "Strict mode: formatting is possible only by creating or editing classes."));
      const row = el("div", "add");
      const cls = el("input");
      cls.dataset.key = "class:name";
      cls.placeholder = "class";
      cls.setAttribute("aria-label", "Class name");
      row.append(cls);
      mode.append(row, addRow("class", null, (p, v) => void forShown(() => model.addClass(cls.value.trim(), p, v))));
    }
    body.append(mode);
  }
}

/** `<folio-master-editor>`: the project's page masters, slide masters and layouts. */
export class FolioMasterEditorElement extends PanelElement<MasterEditor> {
  constructor() {
    super(STYLE);
  }
  protected render(model: MasterEditor, body: HTMLElement): void {
    if (model.error) body.append(el("div", "error", model.error));
    const masters = model.masters;
    if (!masters) {
      body.append(el("div", "empty", "No masters read yet."));
      return;
    }
    let group = "";
    const entries = model.entries();
    const all = entries.flatMap((e) => e.rules);
    for (const entry of entries) {
      const kind = entry.target.kind === "page" ? "Page masters" : entry.target.kind === "slide" ? "Slide masters" : "Slide layouts";
      if (kind !== group) {
        body.append(el("div", "heading", kind));
        group = kind;
      }
      body.append(this.entry(model, entry, all, entry.target.kind === "page" ? masters.pageProperties : masters.slideProperties));
    }
    body.append(el("div", "heading", "New page master"));
    const row = el("div", "add");
    const name = el("input");
    name.dataset.key = "new-master";
    name.placeholder = "name (break-before: page(name))";
    name.setAttribute("aria-label", "New page master's name");
    const size = el("input");
    size.dataset.key = "new-master:size";
    size.value = "A4 landscape";
    size.setAttribute("aria-label", "New page master's page size");
    const add = el("button", undefined, "Add");
    add.addEventListener("click", () => void model.addPageMaster(name.value.trim(), "page-size", size.value.trim()));
    row.append(name, size, add);
    body.append(row);
  }
  private entry(model: MasterEditor, entry: MasterEntry, all: readonly SheetRule[], names: string[]): HTMLElement {
    const set = (p: string, v: string | null) => void model.setProperty(entry.target, p, v);
    const fresh = () => {
      const box = el("div", "rule");
      box.setAttribute("part", "rule");
      box.append(el("code", undefined, entry.title), addRow(`master:${entry.title}`, names, set));
      return box;
    };
    if (entry.rules.length === 0) return fresh();
    // A declaration is edited in its own rule; a new one goes where the
    // master's properties win, its last rule.
    const box = el("div");
    for (const rule of entry.rules) {
      box.append(ruleBlock(rule, all, entry.title, (p, v) => void model.setRuleProperty(rule, p, v), null, names,
        (p, v) => set(p, v)));
    }
    // A page master that only packages style takes the project's own rule.
    if (!entry.readOnly && entry.rules.every((r) => !!r.package)) box.append(fresh());
    return box;
  }
}

/** Registers `<folio-style-editor>` and `<folio-master-editor>`, once. */
export function defineStyleEditors(): void {
  const define = (name: string, ctor: CustomElementConstructor) => {
    if (!customElements.get(name)) customElements.define(name, ctor);
  };
  define("folio-style-editor", FolioStyleEditorElement);
  define("folio-master-editor", FolioMasterEditorElement);
}

