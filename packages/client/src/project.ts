// The typed API of a Folio core over a MessagePort: the same whether the
// core is the native addon (`folio-node`) or WebAssembly, since both serve
// objects of the shapes below with `serveProject`.

import { Connection, Remote, serve, type Handle } from "./rpc.js";

/** What one build gave. */
export interface Built {
  variant: string | null;
  version: string | null;
  target: string;
  /** The file the target writes, or null. */
  output: Uint8Array | null;
  hasErrors: boolean;
  /** The diagnostics as a JSON array (`docs/diagnostics-json.md`). */
  diagnostics: string;
  /**
   * Every file the build read, or tried to read, which no output may
   * replace: `kind` is `content`, `stylesheet`, `data`, `image` or
   * `template` (API 0.2.52).
   */
  files?: { path: string; kind: string }[];
}

/** A step's display lists in the wire format of SPEC §12.2, and its size in points. */
export interface StepLists { width: number; height: number; lists: Uint8Array[] }

/** A font file and the index of its face. */
export interface FontBytes { data: Uint8Array; index: number }

/** The compiler version a project pins and the one that builds it (SPEC §2.4). */
export interface Pin {
  pinned: string; compiler: string; matches: boolean;
  /** Whether the pin is an older pre-release, which can move to this compiler (API 0.2.55). */
  movable?: boolean;
}

/** A project font: its path in the project and its bytes. */
export interface FontInput { path: string; bytes: Uint8Array }

/** A deck as a core holds it (`folio-node`'s `Deck`). */
export interface DeckLike {
  readonly slideCount: number;
  readonly isStale: boolean;
  outline(): unknown;
  step(slide: number, step: number): StepLists;
  thumbnail(slide: number, step: number, width: number, part?: number): Uint8Array;
  font(id: number): FontBytes | null;
  goTo(slide: number, step: number, part?: number): boolean;
  /** Moves to the slide a label names (a `#slide`, an element on one, a deck section's heading); throws for a label on no slide. */
  goToLabel(label: string): boolean;
  forward(): boolean;
  back(): boolean;
}

/** A project as a core holds it (`folio-node`'s `Project`). */
export interface ProjectLike {
  readonly compilerVersion: string;
  pin(): Pin;
  setManifest(text: string): void;
  /** Builds another content file than `project.entry` names, or that one again with `null`. */
  setEntry(path: string | null): void;
  /** The content file the builds start from. */
  entry(): string;
  setLockfile(text: string | null): void;
  setSource(path: string, text: string): void;
  removeSource(path: string): boolean;
  setFile(path: string, bytes: Uint8Array): void;
  removeFile(path: string): boolean;
  setFonts(fonts: FontInput[]): void;
  sources(): string[];
  builds(): unknown;
  compile(target: string, variant?: string | null, version?: string | null): Built;
  compileAll(): Built[];
  deck(variant?: string | null): DeckLike | null;
  /** Opens a deck again at the project as it stands, keeping its session. */
  reopen(deck: DeckLike): void;
}

// What the core's end serves: methods only, getters as methods, decks as
// handles.
class ServedDeck {
  constructor(private readonly deck: DeckLike, private readonly project: ProjectLike) {}
  slideCount() { return this.deck.slideCount; }
  isStale() { return this.deck.isStale; }
  outline() { return this.deck.outline(); }
  step(slide: number, step: number) { return this.deck.step(slide, step); }
  thumbnail(slide: number, step: number, width: number, part?: number) {
    return this.deck.thumbnail(slide, step, width, part);
  }
  font(id: number) { return this.deck.font(id); }
  goTo(slide: number, step: number, part?: number) { return this.deck.goTo(slide, step, part); }
  goToLabel(label: string) { return this.deck.goToLabel(label); }
  forward() { return this.deck.forward(); }
  back() { return this.deck.back(); }
  reopen() { this.project.reopen(this.deck); }
}

class ServedProject {
  constructor(private readonly project: ProjectLike) {}
  compilerVersion() { return this.project.compilerVersion; }
  pin() { return this.project.pin(); }
  setManifest(text: string) { this.project.setManifest(text); }
  setEntry(path: string | null) { this.project.setEntry(path); }
  entry() { return this.project.entry(); }
  setLockfile(text: string | null) { this.project.setLockfile(text); }
  setSource(path: string, text: string) { this.project.setSource(path, text); }
  removeSource(path: string) { return this.project.removeSource(path); }
  setFile(path: string, bytes: Uint8Array) { this.project.setFile(path, bytes); }
  removeFile(path: string) { return this.project.removeFile(path); }
  setFonts(fonts: FontInput[]) { this.project.setFonts(fonts); }
  sources() { return this.project.sources(); }
  builds() { return this.project.builds(); }
  compile(target: string, variant: string | null, version: string | null) {
    return this.project.compile(target, variant, version);
  }
  compileAll() { return this.project.compileAll(); }
  deck(variant: string | null) {
    const deck = this.project.deck(variant);
    return deck ? new Remote(new ServedDeck(deck, this.project)) : null;
  }
}

/** Serves a project on the core's end of `port`; returns a function that stops serving. */
export function serveProject(port: MessagePort, project: ProjectLike): () => void {
  return serve(port, new ServedProject(project));
}

/** A deck on the core's end. */
export class DeckClient {
  constructor(private readonly connection: Connection, private readonly handle: number) {}
  private call<T>(method: string, ...args: unknown[]) { return this.connection.call<T>(this.handle, method, args); }
  slideCount(): Promise<number> { return this.call("slideCount"); }
  isStale(): Promise<boolean> { return this.call("isStale"); }
  outline(): Promise<unknown> { return this.call("outline"); }
  /** A step's display lists, which `@folio/viewer` decodes and draws. */
  step(slide: number, step: number): Promise<StepLists> { return this.call("step", slide, step); }
  /** A PNG of a step `width` pixels wide. */
  thumbnail(slide: number, step: number, width: number, part?: number): Promise<Uint8Array> {
    return this.call("thumbnail", slide, step, width, ...(part === undefined ? [] : [part]));
  }
  font(id: number): Promise<FontBytes | null> { return this.call("font", id); }
  goTo(slide: number, step: number, part?: number): Promise<boolean> {
    return this.call("goTo", slide, step, ...(part === undefined ? [] : [part]));
  }
  /** Moves to the first step of the slide a label names; rejects for a label on no slide. */
  goToLabel(label: string): Promise<boolean> { return this.call("goToLabel", label); }
  forward(): Promise<boolean> { return this.call("forward"); }
  back(): Promise<boolean> { return this.call("back"); }
  /**
   * Opens the deck again after the project changed, keeping its session:
   * the elements and timelines an edit keeps keep their state, and the
   * session stays on the slide it showed.
   */
  reopen(): Promise<void> { return this.call("reopen"); }
  /** Lets the core drop the deck. */
  release(): void { this.connection.release(this.handle); }
}

/** A project on the core's end of a port. */
export class ProjectClient {
  private readonly connection: Connection;
  constructor(port: MessagePort) { this.connection = new Connection(port); }
  private call<T>(method: string, ...args: unknown[]) { return this.connection.call<T>(0, method, args); }
  compilerVersion(): Promise<string> { return this.call("compilerVersion"); }
  /** The version the project pins and whether this core builds it. */
  pin(): Promise<Pin> { return this.call("pin"); }
  setManifest(text: string): Promise<void> { return this.call("setManifest", text); }
  /** Builds another document of the project than `folio.toml` names, or that one again with `null`. */
  setEntry(path: string | null): Promise<void> { return this.call("setEntry", path); }
  entry(): Promise<string> { return this.call("entry"); }
  setLockfile(text: string | null): Promise<void> { return this.call("setLockfile", text); }
  setSource(path: string, text: string): Promise<void> { return this.call("setSource", path, text); }
  removeSource(path: string): Promise<boolean> { return this.call("removeSource", path); }
  /** Sets a data file or image; its bytes are transferred, so `bytes` is unusable after. */
  setFile(path: string, bytes: Uint8Array): Promise<void> { return this.call("setFile", path, bytes); }
  removeFile(path: string): Promise<boolean> { return this.call("removeFile", path); }
  setFonts(fonts: FontInput[]): Promise<void> { return this.call("setFonts", fonts); }
  sources(): Promise<string[]> { return this.call("sources"); }
  builds(): Promise<unknown> { return this.call("builds"); }
  compile(target: string, variant: string | null = null, version: string | null = null): Promise<Built> {
    return this.call("compile", target, variant, version);
  }
  compileAll(): Promise<Built[]> { return this.call("compileAll"); }
  /** The deck of a variant's slides, or null when it has none. */
  async deck(variant: string | null = null): Promise<DeckClient | null> {
    const answer = await this.call<Handle | null>("deck", variant);
    return answer ? new DeckClient(this.connection, answer.handle) : null;
  }
  /** Stops listening; calls still waiting fail. */
  close(): void { this.connection.close(); }
}
