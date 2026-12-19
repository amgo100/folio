// What the panels ask of a core (SPEC §12.3, §12.4): the language
// server's features through the library, as `folio-node`'s `Project`
// answers them from API 0.2.6 (`complete`, `hover`, `inspect`, `styles`,
// `insertable`, `check`, with `builds` and `deckManifest`). Offsets are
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
}

/** A slide of a deck, as the deck manifest lists it. */
export interface DeckSlide {
  index: number;
  label: string | null;
  steps: number;
  title: string | null;
  first_page: number | null;
}

/** A deck build's manifest: the parts the step strip reads. */
export interface DeckManifest { pages: DeckPage[]; slides: DeckSlide[] }

type Maybe<T> = T | Promise<T>;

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
}

/** The parts of `folio-node`'s `Project` (API 0.2.6) the panels use. */
export interface AddonPanelsProject {
  builds(): unknown;
  complete(path: string, byte: number): unknown;
  hover(path: string, byte: number): unknown;
  inspect(target: string, variant: string | null, path: string, byte: number, end?: number | null): unknown;
  styles(target: string, variant: string | null, path: string, byte: number, end?: number | null): unknown;
  insertable(): unknown;
  check(target: string, variant: string | null, version: string | null): { hasErrors: boolean; diagnostics: string };
  deckManifest(target: string, variant: string | null): unknown;
}

/** The panels' core on a `folio-node` `Project` (API 0.2.6 or later). */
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
  /** Stops listening; calls still waiting fail. */
  close(): void { this.connection.close(); }
}
