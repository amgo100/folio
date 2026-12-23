// What the panels ask of a core (SPEC §12.3, §12.4): the language
// server's features through the library, as `folio-node`'s `Project`
// answers them from API 0.2.7 (`complete`, `hover`, `inspect`, `styles`,
// `insertable`, `check`, with `builds` and `deckManifest`), and from 0.2.12
// `inspectorForm` and `insertMenu`, and from 0.2.14 `definition`, `rename`
// and `sourceAt`. Offsets are
// bytes of the sources' UTF-8 text (`check`'s in the file, as
// `docs/diagnostics-json.md` gives them). A core is the addon in the host's
// process (`addonPanelsCore`), or one on the far end of a `MessagePort`
// (`servePanelsCore` there, `PanelsCoreClient` here), as `@folio/editor`'s
// core is.

import { Connection, serve } from "@folio/client";

/** A build: its target, variant and version. */
export interface Build { target: string; variant: string | null; version: string | null }

/** Bytes of a source. */
export interface ByteRange { start: number; end: number }

/** What may be written at a place. */
export interface Completion {
  range: ByteRange;
  items: CompletionItem[];
}

/** One thing that may be written: an element, a field, a label, a part, a property, a keyword or a token. */
export interface CompletionItem {
  label: string;
  kind: "element" | "field" | "label" | "part" | "property" | "keyword" | "token" | "other";
  detail: string;
  /** What replaces the completion's range. */
  insert: string;
}

/** What hovering a place shows, in Markdown. */
export interface Hover { range: ByteRange; text: string }

/** An element written in a source. */
export interface InspectedElement {
  /** Qualified for a component's: `exam.question`. */
  name: string;
  /** The node id that edit operations name, or null for an element written as markup. */
  node: number | null;
  range: ByteRange;
  kind: "block" | "inline" | "float" | "note" | "slide" | null;
}

/** A field of an element, as its schema declares it and its call writes it. */
export interface InspectedField {
  name: string;
  /** As a declaration writes it (`int`, `choice("a", "b")`), or `universal` for `class`, `id` and the rest. */
  type: string;
  /** The default as source text, or null for a required field. */
  default: string | null;
  required: boolean;
  positional: boolean;
  /** What the call writes, and whether it gives it by position rather than by name. */
  written: { text: string; range: ByteRange; positional: boolean } | null;
}

/** What an element's body holds. */
export type BodyShape = "none" | "inline" | "blocks" | { slots: string[] };

/** The element at a place in a build, for the inspector. */
export interface Inspection {
  element: InspectedElement;
  label: string | null;
  /** Whether it is written as a call, whose fields and classes operations can set. */
  call: boolean;
  fields: InspectedField[];
  classes: string[];
  body: BodyShape;
  /** From the outermost in. */
  ancestors: InspectedElement[];
}

/** A declaration that applies to an element. */
export interface StyleDeclaration {
  /** Its file, or null for the base or a component's sheet. */
  path: string | null;
  range: ByteRange | null;
  text: string | null;
  selector: string | null;
  origin: "default" | "base" | "component" | "theme" | "project" | "variant" | "target" | "overrides" | "local";
  specificity: [number, number, number] | null;
  /** Whether it is a local override (SPEC §5.4). */
  override: boolean;
  /** Whether its value fits the property; one that does not sets nothing. */
  fits: boolean;
}

/** One computed property of an element. */
export interface StyleProperty {
  name: string;
  group: string;
  value: string;
  source: "declared" | "inherited" | "initial" | "manifest";
  declaration: StyleDeclaration | null;
  /** The other declarations that apply, highest priority first. */
  overridden: StyleDeclaration[];
}

/** An element's computed style. */
export interface Styles {
  element: { name: string; label: string | null; path: string | null; range: ByteRange };
  properties: StyleProperty[];
}

/** An element the insert menu offers. */
export interface Insertable {
  /** As a call writes it. */
  name: string;
  /** `built in`, `this project` or ``component `exam` ``. */
  detail: string;
  kind: "block" | "inline" | "float" | "note" | "slide";
  required: { name: string; type: string }[];
  body: BodyShape;
}

/** The widget a field of an inspector's form is edited with (API 0.2.12). */
export type FormWidget =
  | { kind: "number"; spinner: boolean; min: number | null; max: number | null; step: number | null }
  | { kind: "slider"; min: number | null; max: number | null; step: number }
  | { kind: "choice"; choices: string[] }
  | { kind: "text" | "content"; multiline: boolean }
  /**
   * A function (API 0.2.36): its parameters and body as written, where the
   * call writes a closure (null otherwise), and whether the body is a
   * content block, which the page edits.
   */
  | { kind: "function"; params: string | null; body: string | null; content: boolean }
  /**
   * A data file (API 0.2.38): the file and reader of the call that reads
   * it, `csv("assets/ranges.csv")`, what the call writes after the path,
   * whether the field is written otherwise (edited as source), and
   * whether the reader is the call's own (`fixed`), on a field no component
   * declared a picker for: only files that reader takes are listed.
   */
  | { kind: "data-file"; path: string | null; reader: string | null; rest: string; other: boolean; fixed: boolean }
  /** A tuple's or a dictionary's items, each a formula (API 0.2.39). */
  | { kind: "items"; dict: boolean; items: { name: string | null; text: string }[] }
  | { kind: "toggle" | "label" | "source" | "hidden" };

/** A field of an inspector's form. */
export interface FormField {
  name: string;
  /** The component's word for it in the editor's language, or its name. */
  label: string;
  help: string | null;
  widget: FormWidget;
  type: string;
  default: string | null;
  required: boolean;
  written: { text: string; range: ByteRange; positional: boolean } | null;
  /**
   * Whether the value written is one expression on one line, which a
   * formula box holds where the widget cannot show it (API 0.2.39).
   */
  expression?: boolean;
}

/** A drag handle on an edge of an element's box that sets a number field. */
export interface FormHandle {
  field: string;
  edge: "top" | "right" | "bottom" | "left";
  min: number | null;
  max: number | null;
  step: number;
  /** Points dragged per unit of the field, or null where it grows in proportion to the box. */
  per: number | null;
}

/** The form an inspector shows for an element: from its schema and its component's editor affordances. */
export interface InspectorForm {
  /** In the order shown. */
  fields: FormField[];
  handles: FormHandle[];
  /** The grid drags inside its box snap to, in points. */
  grid: { x: number; y: number } | null;
}

/** An entry of the insert menu (API 0.2.12): an element on its own, or a component's ready-made call. */
export interface MenuEntry {
  /** The element's name, or the entry's word in the editor's language. */
  label: string;
  detail: string;
  /** The component's name for one of its entries; null for an element on its own. */
  entry: string | null;
  /** As a call names it. */
  element: string;
  kind: Insertable["kind"];
  /** Each field's name and value as source text. */
  fields: [string, string][];
  /** The body's markup, without brackets; null for an element without a body. */
  body: string | null;
  required: { name: string; type: string }[];
  shape: BodyShape;
  /**
   * Whether an insertion may wrap the selection in the body (API 0.2.35):
   * false where its component or function makes the body, as for a
   * package's element or an input. Taken as true where a core does not say.
   */
  wraps?: boolean;
  /**
   * For an entry that writes no element (a quantity), the source it
   * writes at the caret, `{value}` standing for the number selected, or
   * `1` (API 0.2.37).
   */
  source?: string | null;
}

/**
 * A diagnostic, as `docs/diagnostics-json.md` writes one. The core gives
 * `bytes` in the file; the diagnostics panel gives them in the text the
 * session holds (a byte order mark not counted).
 */
export interface Diagnostic {
  severity: "error" | "warning" | "info" | "hint" | string;
  code: string | null;
  message: string;
  location: {
    path: string;
    bytes: ByteRange;
    start: { line: number; column: number };
    end: { line: number; column: number };
  } | null;
  hints: string[];
}

/** A page of a deck build, as the deck manifest lists it. */
export interface DeckPage {
  index: number;
  label: string;
  slide: number;
  step: number;
  kind: "step" | "frame" | "sample";
  /** Which page of its step it is, from 0: a slide taller than its body takes more than one. */
  part?: number;
}

/** A slide of a deck, as the deck manifest lists it. */
export interface DeckSlide {
  index: number;
  /** The identity of the element that makes it, which lasts across edits; slides made by a loop share one. */
  node?: string | number | null;
  label: string | null;
  steps: number;
  title: string | null;
  first_page: number | null;
}

/** A deck build's manifest: the parts the step strip reads. */
export interface DeckManifest { pages: DeckPage[]; slides: DeckSlide[] }

/** A place in a source: its project path and bytes. */
export interface SourcePlace { path: string; range: ByteRange }

/** Where something is defined (API 0.2.14): a place in a source, or the schema page of an element no file declares. */
export type Definition =
  | { kind: "source"; path: string; range: ByteRange }
  | { kind: "schema"; name: string; text: string | null };

/** The edits of each file that rename a label (API 0.2.14), each file's in the order of their ranges. */
export interface Renaming {
  from: string;
  to: string;
  files: { path: string; edits: { range: ByteRange; text: string }[] }[];
}

/**
 * What a page shows at a point (API 0.2.14): its editability class (SPEC
 * §12.4) and where *Edit source* jumps to edit it.
 */
export interface SourceAt {
  class: "literal" | "instance" | "generated";
  node: SourcePlace;
  call: SourcePlace | null;
  definition: SourcePlace | null;
  jump: SourcePlace;
}

type Maybe<T> = T | Promise<T>;

/** An item of the status bar a component contributes: an aggregate's value after a word. */
export interface ContributedStatus {
  component: string;
  name: string;
  label: string;
  /** The value in the build, or null where there is none. */
  value: string | null;
}

/** A row of a summary panel: an instance the build shows. */
export interface SummaryRow {
  /** Qualified: `exam.part`. */
  element: string;
  /** How many rows above it hold it. */
  depth: number;
  cells: string[];
  /** Where it is written, or null. */
  location: { path: string; bytes: ByteRange } | null;
}

/** A summary panel a component contributes. */
export interface SummaryPanel {
  component: string;
  name: string;
  title: string;
  columns: string[];
  /** Null where the document could not be styled. */
  rows: SummaryRow[] | null;
}

/** What a contributed command does. */
export type CommandAction =
  | { kind: "insert"; entry: string }
  | { kind: "setField"; element: string; field: string; value: string };

/** An entry of the command palette a component contributes. */
export interface ContributedCommand {
  component: string;
  name: string;
  label: string;
  action: CommandAction;
}

/** The word and colour of a variant name. */
export interface VariantRole {
  component: string;
  variant: string;
  label: string;
  /** As CSS writes it: `#b4540a`. */
  colour: string;
}

/** What a project's components add to an editor's window for a build (SPEC §3.2, §12.4). */
export interface Contributions {
  status: ContributedStatus[];
  panels: SummaryPanel[];
  commands: ContributedCommand[];
  roles: VariantRole[];
}

/** What the panels need of a core. */
export interface PanelsCore {
  builds(): Maybe<Build[]>;
  complete(path: string, byte: number): Maybe<Completion | null>;
  hover(path: string, byte: number): Maybe<Hover | null>;
  /** The element at `byte`, or innermost around bytes `byte` to `end`: an element's own range chooses it. */
  inspect(build: Build, path: string, byte: number, end?: number): Maybe<Inspection | null>;
  /** The computed style of the element `inspect` answers for. */
  styles(build: Build, path: string, byte: number, end?: number): Maybe<Styles | null>;
  insertable(): Maybe<Insertable[]>;
  check(build: Build): Maybe<Diagnostic[]>;
  deckManifest(build: Build): Maybe<DeckManifest | null>;
  /**
   * The form that edits the element `inspect` answers for, its words in
   * `lang` (API 0.2.12). A core without it gives the inspector a form from
   * the element's field types alone.
   */
  inspectorForm?(build: Build, path: string, byte: number, end?: number, lang?: string): Maybe<InspectorForm | null>;
  /** The insert menu in `lang` (API 0.2.12). A core without it offers `insertable`'s elements alone. */
  insertMenu?(lang?: string): Maybe<MenuEntry[]>;
  /** Where what is written at `byte` of `path` is defined (API 0.2.14). */
  definition?(path: string, byte: number): Maybe<Definition[]>;
  /** The edits that rename the label written at `byte` of `path` to `to`; rejects with why it cannot (API 0.2.14). */
  rename?(path: string, byte: number, to: string): Maybe<Renaming>;
  /** What page `page` of a build shows at `x`, `y` (points), with where *Edit source* jumps (API 0.2.14). */
  sourceAt?(build: Build, page: number, x: number, y: number): Maybe<SourceAt | null>;
  /** What the project's components add to an editor's window for a build, in `lang` (API 0.2.46). */
  contributions?(build: Build, lang?: string): Maybe<Contributions | null>;
}

/** The parts of `folio-node`'s `Project` (API 0.2.7) the panels use. */
export interface AddonPanelsProject {
  builds(): unknown;
  complete(path: string, byte: number): unknown;
  hover(path: string, byte: number): unknown;
  inspect(target: string, variant: string | null, path: string, byte: number, end?: number | null): unknown;
  styles(target: string, variant: string | null, path: string, byte: number, end?: number | null): unknown;
  insertable(): unknown;
  check(target: string, variant: string | null, version: string | null): { hasErrors: boolean; diagnostics: string };
  deckManifest(target: string, variant: string | null): unknown;
  /** API 0.2.12. */
  inspectorForm?(target: string, variant: string | null, path: string, byte: number, end: number | null, lang: string | null): unknown;
  /** API 0.2.12. */
  insertMenu?(lang: string | null): unknown;
  /** API 0.2.14. */
  definition?(path: string, byte: number): unknown;
  /** API 0.2.14. */
  rename?(path: string, byte: number, to: string): unknown;
  /** API 0.2.14. */
  sourceAt?(target: string, variant: string | null, version: string | null, page: number, x: number, y: number): unknown;
  /** API 0.2.46. */
  contributions?(target: string, variant: string | null, version: string | null, lang: string | null): unknown;
}

/**
 * The panels' core on a `folio-node` `Project` (API 0.2.7 or later; forms
 * and entries from 0.2.12; definitions, renames and *Edit source* from
 * 0.2.14).
 */
export function addonPanelsCore(project: AddonPanelsProject): PanelsCore {
  return {
    builds: () => project.builds() as Build[],
    complete: (path, byte) => project.complete(path, byte) as Completion | null,
    hover: (path, byte) => project.hover(path, byte) as Hover | null,
    inspect: (b, path, byte, end) => project.inspect(b.target, b.variant, path, byte, end ?? null) as Inspection | null,
    styles: (b, path, byte, end) => project.styles(b.target, b.variant, path, byte, end ?? null) as Styles | null,
    insertable: () => project.insertable() as Insertable[],
    check: (b) => JSON.parse(project.check(b.target, b.variant, b.version).diagnostics) as Diagnostic[],
    deckManifest: (b) => project.deckManifest(b.target, b.variant) as DeckManifest | null,
    ...(project.inspectorForm && project.insertMenu ? {
      inspectorForm: (b: Build, path: string, byte: number, end?: number, lang?: string) =>
        project.inspectorForm!(b.target, b.variant, path, byte, end ?? null, lang ?? null) as InspectorForm | null,
      insertMenu: (lang?: string) => project.insertMenu!(lang ?? null) as MenuEntry[],
    } : {}),
    ...(project.definition && project.rename && project.sourceAt ? {
      definition: (path: string, byte: number) => project.definition!(path, byte) as Definition[],
      rename: (path: string, byte: number, to: string) => project.rename!(path, byte, to) as Renaming,
      sourceAt: (b: Build, page: number, x: number, y: number) =>
        project.sourceAt!(b.target, b.variant, b.version, page, x, y) as SourceAt | null,
    } : {}),
    ...(project.contributions ? {
      contributions: (b: Build, lang?: string) =>
        project.contributions!(b.target, b.variant, b.version, lang ?? null) as Contributions,
    } : {}),
  };
}

/** Serves `core` on the core's end of `port`; returns a function that stops serving. */
export function servePanelsCore(port: MessagePort, core: PanelsCore): () => void {
  return serve(port, {
    builds: () => core.builds(),
    complete: (path: string, byte: number) => core.complete(path, byte),
    hover: (path: string, byte: number) => core.hover(path, byte),
    inspect: (build: Build, path: string, byte: number, end?: number) => core.inspect(build, path, byte, end),
    styles: (build: Build, path: string, byte: number, end?: number) => core.styles(build, path, byte, end),
    insertable: () => core.insertable(),
    check: (build: Build) => core.check(build),
    deckManifest: (build: Build) => core.deckManifest(build),
    inspectorForm: (build: Build, path: string, byte: number, end?: number, lang?: string) =>
      core.inspectorForm ? core.inspectorForm(build, path, byte, end, lang) : null,
    insertMenu: (lang?: string) => (core.insertMenu ? core.insertMenu(lang) : null),
    definition: (path: string, byte: number) => (core.definition ? core.definition(path, byte) : null),
    rename: (path: string, byte: number, to: string) => {
      if (!core.rename) throw new Error("this core cannot rename labels");
      return core.rename(path, byte, to);
    },
    sourceAt: (build: Build, page: number, x: number, y: number) =>
      core.sourceAt ? core.sourceAt(build, page, x, y) : null,
    contributions: (build: Build, lang?: string) => (core.contributions ? core.contributions(build, lang) : null),
  });
}

/** A panels' core on the far end of a port. */
export class PanelsCoreClient implements PanelsCore {
  private readonly connection: Connection;
  constructor(port: MessagePort) { this.connection = new Connection(port); }
  private call<T>(method: string, ...args: unknown[]): Promise<T> { return this.connection.call<T>(0, method, args); }
  builds() { return this.call<Build[]>("builds"); }
  complete(path: string, byte: number) { return this.call<Completion | null>("complete", path, byte); }
  hover(path: string, byte: number) { return this.call<Hover | null>("hover", path, byte); }
  inspect(build: Build, path: string, byte: number, end?: number) {
    return this.call<Inspection | null>("inspect", build, path, byte, end);
  }
  styles(build: Build, path: string, byte: number, end?: number) {
    return this.call<Styles | null>("styles", build, path, byte, end);
  }
  insertable() { return this.call<Insertable[]>("insertable"); }
  check(build: Build) { return this.call<Diagnostic[]>("check", build); }
  deckManifest(build: Build) { return this.call<DeckManifest | null>("deckManifest", build); }
  /** Null where the far core has no forms. */
  inspectorForm(build: Build, path: string, byte: number, end?: number, lang?: string) {
    return this.call<InspectorForm | null>("inspectorForm", build, path, byte, end, lang);
  }
  /** An empty menu where the far core has no entries: the panels then use `insertable`. */
  async insertMenu(lang?: string) { return (await this.call<MenuEntry[] | null>("insertMenu", lang)) ?? []; }
  /** Nothing where the far core has no definitions. */
  async definition(path: string, byte: number) { return (await this.call<Definition[] | null>("definition", path, byte)) ?? []; }
  /** Rejects with why the label cannot be renamed, or where the far core cannot rename. */
  rename(path: string, byte: number, to: string) { return this.call<Renaming>("rename", path, byte, to); }
  /** Null where the far core cannot tell. */
  sourceAt(build: Build, page: number, x: number, y: number) {
    return this.call<SourceAt | null>("sourceAt", build, page, x, y);
  }
  /** Null where the far core has no contributions. */
  contributions(build: Build, lang?: string) {
    return this.call<Contributions | null>("contributions", build, lang);
  }
  /** Stops listening; calls still waiting fail. */
  close(): void { this.connection.close(); }
}
