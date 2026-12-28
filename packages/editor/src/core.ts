// What the editor needs of a Folio core (SPEC §12.4): buffers and
// transactions (`folio-node`'s `Editor`), the pages of the build being
// edited with their span maps and caret map, and glyphs to draw them. A
// host makes an `EditorCore` on its core's end, from the addon in a
// utility process or from WebAssembly in a worker, and serves it over a
// MessagePort (`serveEditorCore`); the page's end is `EditorCoreClient`.

import { Connection, serve } from "@folio/client";
import type { CaretData, CaretPages, CaretRequest } from "./caret.ts";
import type { Replacement } from "./text.ts";

/** The state of a buffer that a host's interface shows (`folio-node`'s `BufferState`). */
export interface BufferState {
  /** The revision; equal revisions have equal text. */
  revision: number;
  /** Whether the text differs from the saved text. */
  modified: boolean;
  /** The label of the step undo would take back. */
  undoLabel: string | null;
  /** The label of the step redo would make again. */
  redoLabel: string | null;
}

/** What a call that changed a buffer did (`folio-node`'s `EditEvent`). */
export interface EditEvent {
  path: string;
  /** The edits made, in order, each replacements on the text the one before left. */
  changes: Replacement[][];
  state: BufferState;
  /**
   * The page the core's typing fast path set again for this edit (SPEC
   * §12.4, #147): its index and its display list in the wire format, the
   * last layout's page with the edited paragraph's new lines. A view shows
   * it at once, and then asks for its caret stops (`typedCaret`); the full
   * layout follows. Absent where the edit took the full path.
   */
  page?: { index: number; list: Uint8Array };
}

/** A byte range of a source. */
export interface ByteRange { start: number; end: number }

/** An operation of a transaction, as `folio-node`'s `Editor.transact` takes it; offsets in bytes. */
export type Op =
  | { op: "editSource"; range: ByteRange; text: string }
  | { op: "insertText"; at: number; text: string }
  // Text typed over or deleted, the markup beside it kept, API 0.2.61 or later.
  | { op: "replaceText"; range: ByteRange; text: string }
  // A selection within one block typed over or deleted, across the edges of
  // bold, italic and linked text; `shown`, what of it the pages show, and
  // `objects`, whether formulas, references and calls it holds whole may go.
  // API 0.2.62 or later.
  | { op: "replaceSelection"; range: ByteRange; text: string; shown?: ByteRange[]; objects?: boolean }
  // Copied markup (`EditorCore.copyMarkup`) in place of a selection or at a
  // caret, API 0.2.70 or later.
  | { op: "insertMarkup"; range: ByteRange; lines: string[]; names?: string[]; shown?: ByteRange[] }
  | { op: "splitBlock"; at: number }
  | { op: "insertElement"; at: number; callee: string; fields?: [string, string][]; body?: string | null }
  // A call written as source in markup, API 0.2.37 or later.
  | { op: "insertCall"; range: ByteRange; source: string }
  | { op: "setField"; node: number; field: string; value: string }
  | { op: "removeField"; node: number; field: string }
  | { op: "setClass"; node: number; classes: string[] }
  | { op: "setHint"; node: number; hint: string; value?: string | null }
  | { op: "wrapIn"; range: ByteRange; callee: string }
  | { op: "deleteNode"; node: number }
  | { op: "moveNode"; node: number; to: number }
  | { op: "toggleEmphasis"; range: ByteRange; style: EmphasisStyle }
  | { op: "setBlockKind"; at: number; kind: BlockKind; level?: number }
  | { op: "indentItem"; at: number; outdent?: boolean }
  // Table rows and columns, API 0.2.28 or later.
  | { op: "insertRow"; at: number; below?: boolean }
  | { op: "deleteRow"; at: number }
  | { op: "insertColumn"; at: number; right?: boolean }
  | { op: "deleteColumn"; at: number }
  // Merged cells, API 0.2.30 or later.
  | { op: "mergeCells"; range: ByteRange }
  | { op: "splitCell"; at: number }
  | { op: "moveBlocks"; first: number; last: number; to: number; after?: boolean };

/**
 * A copied selection as markup (`folio-node`'s `Editor.copyMarkup`): that of
 * each block it reaches into, and the names it uses that its file defines.
 */
export interface CopiedMarkup { lines: string[]; names: string[] }

/**
 * What the handles over a page show: the active block (its outline,
 * name, breadcrumb anchors and drag grip) and the block being dragged
 * (the places it may be dropped), each by its index among the pages'
 * elements.
 */
export interface HandleRequest { block: number | null; dragged: number | null }

/**
 * A place a dragged float may be dropped (`Pages.floatTargets`): the
 * properties a drop there sets, in order, and its area on the page in
 * points (a line where `height` is 0).
 */
export interface FloatTarget { set: [string, string | null][]; x: number; y: number; width: number; height: number }

/** A style change: one replacement per file, as `Project.formatElement` answers. */
export interface StyleChange {
  files: { path: string; range: { start: number; end: number }; text: string }[];
  label?: string | null;
}

/** A drop of a dragged block: a transaction's operations on one file. */
export interface BlockDrop { path: string; ops: Op[] }

/** An element instance, as a handle's or a snap target's mark names it. */
export interface InstanceRef { source: bigint; instance: bigint }

/**
 * A grid's columns where a page shows it: the grid, its box and the edges
 * of its columns from the page's left, one more than its columns.
 */
export interface TableColumns { grid: InstanceRef; x: number; y: number; width: number; height: number; edges: number[] }

/** Inline emphasis that `toggleEmphasis` toggles: `*strong*` or `_emph_`. */
export type EmphasisStyle = "strong" | "emph";

/** The kinds of block that `setBlockKind` makes. */
export type BlockKind = "paragraph" | "heading" | "list" | "enum";

/** How a session asks for a layout. */
export interface LayoutOptions {
  /** That it asks for the caret maps of the pages it needs (`EditorCore.carets`), so the layout may leave the whole map out. */
  byPage?: boolean;
}

/**
 * The pages of the build being edited: display lists in the wire format
 * of SPEC §12.2 with their span maps, and the caret map of the same pages.
 */
export interface Layout {
  lists: Uint8Array[];
  /**
   * The caret map of all the pages. A core that has `EditorCore.carets`
   * leaves it out where it was asked to (`LayoutOptions.byPage`): the map of
   * a long document takes long to make and to send.
   */
  caret?: CaretData;
  /**
   * Names these pages for `glyphs`, so that a glyph asked for while a newer
   * layout is made comes from the fonts of the pages that show it.
   * Optional: without it, glyphs come from the pages laid out last.
   */
  token?: number;
}

/**
 * A core as the editor uses it. Every call may be a promise. A core edits
 * one build's sources; which build (target, variant, version) is the
 * host's choice when it makes the core.
 */
export interface EditorCore {
  /** Opens a buffer on a source; answers its text and state. */
  open(path: string): { text: string; state: BufferState } | Promise<{ text: string; state: BufferState }>;
  /** Runs operations as one transaction, merged into the last step of `group` if given. */
  transact(path: string, label: string, ops: Op[], group: number | null): EditEvent | Promise<EditEvent>;
  /**
   * The markup of a selection, of which the pages show the ranges `shown`,
   * or null where it is plain text alone. Optional: without it copies carry
   * plain text only.
   */
  copyMarkup?(path: string, range: ByteRange, shown: ByteRange[]): CopiedMarkup | null | Promise<CopiedMarkup | null>;
  undo(path: string): EditEvent | Promise<EditEvent>;
  redo(path: string): EditEvent | Promise<EditEvent>;
  /** The pages and caret map of the build as the sources stand. */
  layout(options?: LayoutOptions): Layout | Promise<Layout>;
  /**
   * Glyph masks, as `@folio/viewer`'s `GlyphRequest` fetches them, of the
   * fonts of the pages a layout's `token` names, or of the pages laid out
   * last without one (`KeptPages`).
   */
  glyphs(font: number, size: number, glyphs: string[], token?: number): Uint8Array | null | Promise<Uint8Array | null>;
  /**
   * The caret maps of the pages `request` asks for, of the layout `token`
   * names (the last without one); null where it is no longer kept. A
   * session whose core has it asks for layouts without `caret`.
   */
  carets?(request: CaretRequest, token?: number): CaretPages | null | Promise<CaretPages | null>;
  /**
   * The caret map of the page the typing fast path set for the last edit
   * (`EditEvent.page`), its stops at page 0 and at offsets of the text
   * after the edit, or null where there is none. Optional: without it the
   * caret keeps to the stops of the pages last laid out until the next
   * layout.
   */
  typedCaret?(): CaretData | null | Promise<CaretData | null>;
  /**
   * The innermost block whose box on page `page` of the pages laid out
   * last holds the point (in points from the page's top left), by its
   * index among their elements, or null. Optional, with `handles` and
   * `dropBlock`: without them the editor shows no block handles.
   */
  blockAt?(page: number, x: number, y: number): number | null | Promise<number | null>;
  /** The handles' marks over page `page`, as an overlay in the wire format (`Pages.overlay`). */
  handles?(page: number, request: HandleRequest): Uint8Array | Promise<Uint8Array>;
  /**
   * The drop of the block `dragged` (its drag grip's instance) on the
   * snap target that names `target` (`Project.dropBlock`), both found on
   * the pages laid out last, or null where the move is not written in
   * source or those pages are not of the text as it stands.
   */
  dropBlock?(dragged: InstanceRef, target: InstanceRef): BlockDrop | null | Promise<BlockDrop | null>;
  /**
   * The places on page `page` of the pages laid out last where the float
   * `element` may be dropped (`Pages.floatTargets`); none for a block that
   * is not a float. Optional, with `formatFloat` and `resizeObject`.
   */
  floatTargets?(page: number, element: InstanceRef): FloatTarget[] | Promise<FloatTarget[]>;
  /** The change that sets a float's properties as a target's `set` gives them (`Project.formatFloat`). */
  formatFloat?(element: InstanceRef, set: [string, string | null][]): StyleChange | Promise<StyleChange>;
  /** The change that makes a float `width` points wide on page `page` (`Project.resizeObject`). */
  resizeObject?(element: InstanceRef, page: number, width: number): StyleChange | Promise<StyleChange>;
  /**
   * The columns of the innermost grid around a point of page `page` of
   * the pages laid out last (`Project.tableColumns`, API 0.2.30): its box
   * and its columns' edges, or null where no grid is there. Optional, with
   * `resizeColumn`.
   */
  tableColumns?(page: number, x: number, y: number): TableColumns | null | Promise<TableColumns | null>;
  /** The change that drags edge `edge` of a grid's columns on page `page` to `x` (`Project.resizeColumn`). */
  resizeColumn?(grid: InstanceRef, page: number, edge: number, x: number): StyleChange | Promise<StyleChange>;
  /**
   * What a click at a point of page `page` of the pages laid out last
   * chooses for the step editor (`Project.selectableAt`, API 0.2.24): an
   * input or other dynamic element whose box holds the point, or with
   * `anywhere` (an Alt-click) also the live region around it; null where
   * it chooses nothing. Optional.
   */
  selectableAt?(page: number, x: number, y: number, anywhere: boolean): Chosen | null | Promise<Chosen | null>;
  /**
   * The margin column of page `page` of the pages laid out last
   * (`Pages.marginColumn`, API 0.2.27), or null where its master has
   * none. Optional, with `noteAnchor`, `addNote` and `moveNote`: without
   * them the editor adds and moves no margin notes on the page.
   */
  marginColumn?(page: number): NoteRect | null | Promise<NoteRect | null>;
  /**
   * The margin notes on the pages laid out last, each by its instance as a
   * mark's `span` names it, `"source:instance"` in decimal
   * (`Pages.marginNotes`, API 0.2.50, #1614), without the declared notes a
   * stylesheet sets in the text. Optional: without it only sidenotes and
   * margin figures are dragged as notes.
   */
  marginNotes?(): string[] | Promise<string[]>;
  /** Where a margin note dropped at a point would be anchored, drawn as a caret at the end of the body line it would follow (`Project.noteAnchor`); with the note dragged, only where its drop would move it. */
  noteAnchor?(page: number, x: number, y: number, note?: InstanceRef): NoteCaret | null | Promise<NoteCaret | null>;
  /**
   * The note a click at a point of a page's margin column adds
   * (`Project.addNote`): an `insertElement`. `kind` is `sidenote`,
   * `marginfigure` or, from API 0.2.50, a note a component or the project
   * declares, by the name a call writes (`hint`).
   */
  addNote?(page: number, x: number, y: number, kind: string): BlockDrop | null | Promise<BlockDrop | null>;
  /** The move of the margin note `note` dropped at a point (`Project.moveNote`): its call taken out and written there. */
  moveNote?(note: InstanceRef, page: number, x: number, y: number): BlockDrop | null | Promise<BlockDrop | null>;
}

/** A rectangle of a page, in points from its top left. */
export interface NoteRect { x: number; y: number; width: number; height: number }

/** Where a caret is drawn: its top and height. */
export interface NoteCaret { x: number; y: number; height: number }

/** An element a click on the page chose for the step editor: the bytes of the file its call is written at. */
export interface Chosen {
  /** Its index among the elements of the pages it was chosen on. */
  element: number;
  /** Qualified for a component's: `inputs.slider`. */
  name: string;
  path: string;
  range: ByteRange;
}

/** Serves an editor core on the core's end of `port`; returns a function that stops serving. */
export function serveEditorCore(port: MessagePort, core: EditorCore): () => void {
  return serve(port, {
    open: (path: string) => core.open(path),
    transact: (path: string, label: string, ops: Op[], group: number | null) => core.transact(path, label, ops, group),
    copyMarkup: (path: string, range: ByteRange, shown: ByteRange[]) => core.copyMarkup?.(path, range, shown) ?? null,
    undo: (path: string) => core.undo(path),
    redo: (path: string) => core.redo(path),
    layout: (options?: LayoutOptions) => core.layout(options),
    glyphs: (font: number, size: number, glyphs: string[], token?: number) => core.glyphs(font, size, glyphs, token),
    carets: (request: CaretRequest, token?: number) => core.carets?.(request, token) ?? null,
    typedCaret: () => core.typedCaret?.() ?? null,
    blockAt: (page: number, x: number, y: number) => core.blockAt?.(page, x, y) ?? null,
    handles: (page: number, request: HandleRequest) => {
      if (!core.handles) throw new Error("the core draws no handles");
      return core.handles(page, request);
    },
    dropBlock: (dragged: InstanceRef, target: InstanceRef) => core.dropBlock?.(dragged, target) ?? null,
    floatTargets: (page: number, element: InstanceRef) => core.floatTargets?.(page, element) ?? [],
    formatFloat: (element: InstanceRef, set: [string, string | null][]) => {
      if (!core.formatFloat) throw new Error("the core places no floats");
      return core.formatFloat(element, set);
    },
    resizeObject: (element: InstanceRef, page: number, width: number) => {
      if (!core.resizeObject) throw new Error("the core resizes no floats");
      return core.resizeObject(element, page, width);
    },
    tableColumns: (page: number, x: number, y: number) => core.tableColumns?.(page, x, y) ?? null,
    resizeColumn: (grid: InstanceRef, page: number, edge: number, x: number) => {
      if (!core.resizeColumn) throw new Error("the core resizes no columns");
      return core.resizeColumn(grid, page, edge, x);
    },
    selectableAt: (page: number, x: number, y: number, anywhere: boolean) => core.selectableAt?.(page, x, y, anywhere) ?? null,
    marginColumn: (page: number) => core.marginColumn?.(page) ?? null,
    marginNotes: () => core.marginNotes?.() ?? [],
    noteAnchor: (page: number, x: number, y: number, note?: InstanceRef) => core.noteAnchor?.(page, x, y, note) ?? null,
    addNote: (page: number, x: number, y: number, kind: string) => core.addNote?.(page, x, y, kind) ?? null,
    moveNote: (note: InstanceRef, page: number, x: number, y: number) => core.moveNote?.(note, page, x, y) ?? null,
  });
}

/** An editor core at the other end of a port. */
export class EditorCoreClient implements EditorCore {
  private readonly connection: Connection;
  constructor(port: MessagePort) {
    this.connection = new Connection(port);
  }
  private call<T>(method: string, ...args: unknown[]): Promise<T> {
    return this.connection.call<T>(0, method, args);
  }
  open(path: string) { return this.call<{ text: string; state: BufferState }>("open", path); }
  transact(path: string, label: string, ops: Op[], group: number | null) {
    return this.call<EditEvent>("transact", path, label, ops, group);
  }
  copyMarkup(path: string, range: ByteRange, shown: ByteRange[]) {
    return this.call<CopiedMarkup | null>("copyMarkup", path, range, shown);
  }
  undo(path: string) { return this.call<EditEvent>("undo", path); }
  redo(path: string) { return this.call<EditEvent>("redo", path); }
  layout(options?: LayoutOptions) { return this.call<Layout>("layout", options); }
  glyphs(font: number, size: number, glyphs: string[], token?: number) {
    return this.call<Uint8Array | null>("glyphs", font, size, glyphs, token);
  }
  carets(request: CaretRequest, token?: number) { return this.call<CaretPages | null>("carets", request, token); }
  typedCaret() { return this.call<CaretData | null>("typedCaret"); }
  blockAt(page: number, x: number, y: number) { return this.call<number | null>("blockAt", page, x, y); }
  handles(page: number, request: HandleRequest) { return this.call<Uint8Array>("handles", page, request); }
  dropBlock(dragged: InstanceRef, target: InstanceRef) { return this.call<BlockDrop | null>("dropBlock", dragged, target); }
  floatTargets(page: number, element: InstanceRef) { return this.call<FloatTarget[]>("floatTargets", page, element); }
  formatFloat(element: InstanceRef, set: [string, string | null][]) { return this.call<StyleChange>("formatFloat", element, set); }
  resizeObject(element: InstanceRef, page: number, width: number) { return this.call<StyleChange>("resizeObject", element, page, width); }
  tableColumns(page: number, x: number, y: number) { return this.call<TableColumns | null>("tableColumns", page, x, y); }
  resizeColumn(grid: InstanceRef, page: number, edge: number, x: number) { return this.call<StyleChange>("resizeColumn", grid, page, edge, x); }
  selectableAt(page: number, x: number, y: number, anywhere: boolean) { return this.call<Chosen | null>("selectableAt", page, x, y, anywhere); }
  marginColumn(page: number) { return this.call<NoteRect | null>("marginColumn", page); }
  marginNotes() { return this.call<string[]>("marginNotes"); }
  noteAnchor(page: number, x: number, y: number, note?: InstanceRef) { return this.call<NoteCaret | null>("noteAnchor", page, x, y, note); }
  addNote(page: number, x: number, y: number, kind: string) { return this.call<BlockDrop | null>("addNote", page, x, y, kind); }
  moveNote(note: InstanceRef, page: number, x: number, y: number) { return this.call<BlockDrop | null>("moveNote", note, page, x, y); }
  /** Stops listening; calls still waiting fail. */
  close(): void { this.connection.close(); }
}

/** The parts of `folio-node`'s `Pages` (API 0.2.2) the addon's core uses. */
export interface AddonPages {
  lists: Uint8Array[];
  /** The caret map of all the pages, made when it is read. */
  readonly caret: unknown;
  /** The caret maps of some pages, as JSON text (API 0.2.53 or later, #1906). */
  caretPages?(request: CaretRequest): string;
  /** A key of the faces the lists' font ids name (API 0.2.5 or later). */
  fonts?: string;
  glyphs(font: number, size: number, glyphs: string[]): Uint8Array | null;
  /** The block at a point, by element index (API 0.2.3 or later). */
  blockAt?(page: number, x: number, y: number): number | null;
  /** An overlay of handles and snap targets (API 0.2.3 or later). */
  overlay?(page: number, request: { block?: number | undefined; dragged?: number | undefined }): Uint8Array;
  /** The element of an instance, `"node:instance"` in decimal (API 0.2.19 or later). */
  elementOf?(span: string): number | null;
  /** A float's targets on a page (API 0.2.21 or later). */
  floatTargets?(page: number, element: number): FloatTarget[];
  /** A page's margin column (API 0.2.27 or later). */
  marginColumn?(page: number): NoteRect | null;
  /** The margin notes on the pages, each `"node:instance"` in decimal (API 0.2.50 or later, #1614). */
  marginNotes?(): string[];
}

/**
 * The pages of a core's layouts, by token, for their glyphs and caret
 * maps: pages whose font ids name the same faces (`AddonPages.fonts`)
 * answer for each other's glyphs, so only the latest of each font key is
 * kept, and the last two layouts.
 */
export class KeptPages {
  private readonly fonts = new Map<number, string>();
  private readonly byFonts = new Map<string, AddonPages>();
  private last: AddonPages | null = null;
  private before: AddonPages | null = null;
  private token = 0;

  /** Keeps a layout's pages; answers their token. */
  keep(pages: AddonPages): number {
    // Without a font key (an addon before API 0.2.5), pages answer only
    // for themselves.
    const key = pages.fonts ?? `#${this.token + 1}`;
    this.fonts.set(++this.token, key);
    if (this.fonts.size > 1024) this.fonts.delete(this.fonts.keys().next().value!);
    this.byFonts.delete(key);
    this.byFonts.set(key, pages);
    if (this.byFonts.size > 4) this.byFonts.delete(this.byFonts.keys().next().value!);
    this.before = this.last;
    this.last = pages;
    return this.token;
  }

  /**
   * The pages of the layout a token names, or of the last without one: of
   * the last two layouts, so that two sessions on one core each have
   * theirs; null for an older one.
   */
  pages(token: number = this.token): AddonPages | null {
    return token === this.token ? this.last : token === this.token - 1 ? this.before : null;
  }

  /**
   * The glyphs of the pages a token names, or of the last pages without
   * one. A token whose fonts are no longer kept (after four changes of
   * the font set) fails, as another face would draw them wrong: the
   * viewer asks again later, with the token of the pages it shows then.
   */
  glyphs(font: number, size: number, glyphs: string[], token?: number): Uint8Array | null {
    if (token === undefined) return this.last?.glyphs(font, size, glyphs) ?? null;
    const pages = this.byFonts.get(this.fonts.get(token) ?? "\0");
    if (!pages) throw new Error("the pages of that layout are no longer kept: ask again");
    return pages.glyphs(font, size, glyphs);
  }
}

/** The parts of `folio-node`'s `Project` the addon's core uses. */
export interface AddonProject {
  pages(target: string, variant?: string | null, version?: string | null): AddonPages;
  /** A dragged block's drop (API 0.2.19 or later). */
  dropBlock?(pages: AddonPages, dragged: number, target: number): BlockDrop | null;
  /** A float's style change (API 0.2.21 or later). */
  formatFloat?(pages: AddonPages, element: number, set: [string, string | null][]): StyleChange;
  /** A float's resize (API 0.2.21 or later). */
  resizeObject?(pages: AddonPages, element: number, page: number, width: number): StyleChange;
  /** What a click chooses for the step editor (API 0.2.24 or later). */
  selectableAt?(pages: AddonPages, page: number, x: number, y: number, anywhere: boolean): Chosen | null;
  /** A dropped margin note's anchor, and a note added and moved (API 0.2.27 or later). */
  noteAnchor?(pages: AddonPages, page: number, x: number, y: number, element?: number): NoteCaret | null;
  addNote?(pages: AddonPages, page: number, x: number, y: number, kind: string): BlockDrop | null;
  moveNote?(pages: AddonPages, element: number, page: number, x: number, y: number): BlockDrop | null;
  /** A grid's columns on a page, and the change a drag of one of their edges makes (API 0.2.30 or later). */
  tableColumns?(pages: AddonPages, page: number, x: number, y: number): AddonColumns | null;
  resizeColumn?(pages: AddonPages, element: number, page: number, edge: number, x: number): StyleChange;
}

/** A grid's columns as the addon answers them: its element, and its instance as `"node:instance"`. */
export interface AddonColumns { element: number; span: string; x: number; y: number; width: number; height: number; edges: number[] }

/**
 * The handle calls of an editor core on `folio-node`'s pages laid out
 * last (`blockAt`, `handles`, `dropBlock`), for `addonCore` and hosts
 * that serve a core of their own; `pages` answers those pages, or null
 * before the first layout. A host whose addon lacks them gets none.
 */
export function addonHandles(project: AddonProject, pages: () => AddonPages | null):
  Pick<EditorCore, "blockAt" | "handles" | "dropBlock" | "floatTargets" | "formatFloat" | "resizeObject" | "selectableAt"
    | "marginColumn" | "marginNotes" | "noteAnchor" | "addNote" | "moveNote" | "tableColumns" | "resizeColumn"> {
  // An instance's element on the pages laid out last.
  const element = (shown: AddonPages, ref: InstanceRef): number => {
    const index = shown.elementOf?.(`${ref.source}:${ref.instance}`) ?? null;
    if (index === null) throw new Error("the element is not on the pages laid out last");
    return index;
  };
  return {
    blockAt(page, x, y) {
      return pages()?.blockAt?.(page, x, y) ?? null;
    },
    handles(page, request) {
      const shown = pages();
      if (!shown?.overlay) throw new Error("the addon draws no handles");
      // The addon takes a field left out, not null, for none.
      return new Uint8Array(shown.overlay(page, { block: request.block ?? undefined, dragged: request.dragged ?? undefined }));
    },
    dropBlock(dragged, target) {
      const shown = pages();
      if (!shown?.elementOf || !project.dropBlock) return null;
      const block = shown.elementOf(`${dragged.source}:${dragged.instance}`);
      const index = shown.elementOf(`${target.source}:${target.instance}`);
      return block === null || index === null ? null : project.dropBlock(shown, block, index);
    },
    floatTargets(page, ref) {
      const shown = pages();
      if (!shown?.floatTargets || !shown.elementOf) return [];
      const index = shown.elementOf(`${ref.source}:${ref.instance}`);
      return index === null ? [] : shown.floatTargets(page, index);
    },
    formatFloat(ref, set) {
      const shown = pages();
      if (!shown || !project.formatFloat) throw new Error("the addon places no floats");
      return project.formatFloat(shown, element(shown, ref), set);
    },
    resizeObject(ref, page, width) {
      const shown = pages();
      if (!shown || !project.resizeObject) throw new Error("the addon resizes no floats");
      return project.resizeObject(shown, element(shown, ref), page, width);
    },
    tableColumns(page, x, y) {
      const shown = pages();
      const found = shown && project.tableColumns ? project.tableColumns(shown, page, x, y) : null;
      if (!found) return null;
      const [source, instance] = found.span.split(":");
      return { grid: { source: BigInt(source!), instance: BigInt(instance!) }, x: found.x, y: found.y,
        width: found.width, height: found.height, edges: found.edges };
    },
    resizeColumn(grid, page, edge, x) {
      const shown = pages();
      if (!shown || !project.resizeColumn) throw new Error("the addon resizes no columns");
      return project.resizeColumn(shown, element(shown, grid), page, edge, x);
    },
    selectableAt(page, x, y, anywhere) {
      const shown = pages();
      if (!shown || !project.selectableAt) return null;
      return project.selectableAt(shown, page, x, y, anywhere);
    },
    marginColumn(page) {
      return pages()?.marginColumn?.(page) ?? null;
    },
    marginNotes() {
      return pages()?.marginNotes?.() ?? [];
    },
    noteAnchor(page, x, y, note) {
      const shown = pages();
      if (!shown || !project.noteAnchor) return null;
      // The addon takes a field left out, not null, for none.
      return project.noteAnchor(shown, page, x, y, note ? element(shown, note) : undefined);
    },
    addNote(page, x, y, kind) {
      const shown = pages();
      if (!shown || !project.addNote) return null;
      return project.addNote(shown, page, x, y, kind);
    },
    moveNote(note, page, x, y) {
      const shown = pages();
      if (!shown || !project.moveNote) return null;
      return project.moveNote(shown, element(shown, note), page, x, y);
    },
  };
}

/** The parts of `folio-node`'s `Editor` the addon's core uses. */
export interface AddonEditor {
  open(project: AddonProject, path: string): BufferState;
  text(path: string): string;
  transact(project: AddonProject, path: string, label: string, ops: Op[], group?: number | null): EditEvent;
  /** From API 0.2.70. */
  copyMarkup?(project: AddonProject, path: string, start: number, end: number, shown: ByteRange[]): CopiedMarkup | null;
  undo(project: AddonProject, path: string): EditEvent;
  redo(project: AddonProject, path: string): EditEvent;
}

/** What `folio-node`'s `Typing.typeText` answers (API 0.2.6 or later). */
export interface AddonKeystroke {
  page: number | null;
  list: Uint8Array | null;
  optimal: boolean;
  slow: string | null;
}

/** The parts of `folio-node`'s `Typing` (API 0.2.8 or later) the addon's core uses. */
export interface AddonTyping {
  settle(project: AddonProject): boolean;
  typeText(project: AddonProject, path: string, start: number, end: number, text: string): AddonKeystroke;
  discard(): void;
  caret(project: AddonProject): unknown;
}

/** The build an addon's core edits. */
export interface Build { target?: string; variant?: string | null; version?: string | null }

/**
 * An editor core on `folio-node` (API 0.2.2 or later): a `Project`, an
 * `Editor` on it and the build whose pages are edited (PDF of the default
 * variant unless given). Glyphs come from the pages last laid out. With a
 * `Typing` of the same build (API 0.2.8 or later), a transaction that
 * replaces text answers the page the typing fast path set again
 * (`EditEvent.page`) where the edit takes it, and `typedCaret` that page's
 * caret stops.
 */
export function addonCore(
  project: AddonProject,
  editor: AddonEditor,
  build: Build = {},
  typing: AddonTyping | null = null,
): EditorCore {
  // The pages of the layouts, by token, for their glyphs.
  const kept = new KeptPages();
  let last: AddonPages | null = null;
  return {
    ...addonHandles(project, () => last),
    open(path) {
      const state = editor.open(project, path);
      return { text: editor.text(path), state };
    },
    transact(path, label, ops, group) {
      const edit = typing && ops.length === 1 ? typedEdit(ops[0]!) : null;
      if (!typing || !edit) return editor.transact(project, path, label, ops, group ?? undefined);
      // The fast path reads the edit before the project takes it, so that
      // its page is set from the last layout.
      let keystroke: AddonKeystroke | null = null;
      try {
        keystroke = typing.typeText(project, path, edit.start, edit.end, edit.text);
      } catch {
        // A keystroke the project did not take as read: start again.
        typing.discard();
      }
      let event: EditEvent;
      try {
        event = editor.transact(project, path, label, ops, group ?? undefined);
      } catch (error) {
        typing.discard();
        throw error;
      }
      const [change] = event.changes;
      const made = event.changes.length === 1 && change!.length === 1
        && change![0]!.start === edit.start && change![0]!.end === edit.end && change![0]!.text === edit.text;
      if (!made) {
        // The editor wrote another edit (an escape): the page is not of it.
        typing.discard();
      } else if (keystroke && keystroke.page !== null && keystroke.list) {
        event.page = { index: keystroke.page, list: new Uint8Array(keystroke.list) };
      }
      return event;
    },
    copyMarkup: (path, { start, end }, shown) => editor.copyMarkup?.(project, path, start, end, shown) ?? null,
    undo: (path) => editor.undo(project, path),
    redo: (path) => editor.redo(project, path),
    layout(options) {
      const pages = project.pages(build.target ?? "pdf", build.variant ?? null, build.version ?? null);
      const token = kept.keep(pages);
      last = pages;
      if (typing) {
        // The fast path goes on from these pages. A keystroke read and not
        // made is dropped; a typist that cannot settle still leaves the
        // pages laid out, its keystrokes taking the full path.
        try {
          typing.settle(project);
        } catch {
          typing.discard();
          try {
            typing.settle(project);
          } catch {
            // Unsettled: every keystroke takes the full path.
          }
        }
      }
      const lists = pages.lists.map((l) => new Uint8Array(l));
      if (options?.byPage && pages.caretPages) return { lists, token };
      const caret = typeof pages.caret === "string" ? JSON.parse(pages.caret) : pages.caret;
      return { lists, caret: caret as CaretData, token };
    },
    carets(request, token) {
      const answer = kept.pages(token)?.caretPages?.(request);
      return answer === undefined ? null : JSON.parse(answer) as CaretPages;
    },
    glyphs: (font, size, glyphs, token) => kept.glyphs(font, size, glyphs, token),
    typedCaret() {
      const caret = typing?.caret(project) ?? null;
      return (typeof caret === "string" ? JSON.parse(caret) : caret) as CaretData | null;
    },
  };
}

/** The text edit an operation makes, where the typing fast path may read it. */
function typedEdit(op: Op): { start: number; end: number; text: string } | null {
  if (op.op === "insertText") return { start: op.at, end: op.at, text: op.text };
  if (op.op === "editSource" || op.op === "replaceText" || op.op === "replaceSelection") return { start: op.range.start, end: op.range.end, text: op.text };
  return null;
}
