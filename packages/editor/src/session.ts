// The headless core of the page-view editor (SPEC §12.4): the caret and
// the selection as places in source files, the keyboard's commands, and
// edits as transactions on a core, with undo and redo through its buffers.
// It draws nothing and reads no events: the input layer (`input.ts`) and a
// view (`element.ts`, or a host's own) drive it and draw its state.
//
// The caret is a byte offset of a file, so it survives edits and layouts:
// after each edit it moves through the edit's replacements, and after each
// layout it finds its stop again in the new caret map. Calls to the core
// run one after another; a command that moves by the pages (arrows, clicks,
// Backspace) waits for the layout of the text as it stands, and typing
// does not, so that keystrokes are never dropped or reordered.

import { decode, type DisplayList } from "@folio/viewer";
import { type Area, type CaretBox, type CaretData, CaretMap, type CaretRequest, type CellPlace, moveCaret } from "./caret.ts";
import type { BlockKind, BufferState, CopiedMarkup, EditEvent, EditorCore, EmphasisStyle, Op, StyleChange } from "./core.ts";
import type { Replacement } from "./text.ts";
import {
  applyReplacements, byteAt, byteLength, closers, difference, endOfEdit, graphemeAfter, graphemeBefore, insertedAt, mapOffset, markupEnd, replacedEnd, sliceBytes,
  unmapOffset, utf16At,
} from "./text.ts";

/**
 * How many bytes of the blank before byte `offset` of `text` one Backspace takes
 * where nothing but blanks stand in the brackets around it (an element's
 * empty body): the space or the break last typed. Null anywhere else.
 */
function blankBefore(text: string, offset: number): number | null {
  const at = utf16At(text, offset);
  const blanks = /\[(\s+)$/u.exec(text.slice(0, at))?.[1];
  if (blanks === undefined || text[at] !== "]") return null;
  return byteLength(/(?:(?:\n[ \t]*){1,2}|\s)$/u.exec(blanks)![0]);
}

/** A place in a source: a file's project path and a byte offset in its text. */
export interface Position { path: string; offset: number }

/**
 * A copied selection: as plain text, and as markup where it holds more than
 * text. With `whole`, one being cut that holds a formula, a reference or a
 * call: it is cut only where the clipboard keeps the markup, and is not to
 * be written there as text alone.
 */
export interface Copied { text: string; markup: CopiedMarkup | null; whole?: boolean }

/** Where the caret moves to. */
export type Motion =
  | "left" | "right" | "up" | "down"
  | "lineStart" | "lineEnd" | "documentStart" | "documentEnd";

/** An IME composition under way: the bytes of its provisional text, and the undo group that holds it. */
export interface Composition {
  path: string;
  start: number;
  end: number;
  group: number;
  /** Whether an update wrote provisional text. */
  made: boolean;
  /** The buffer's revision after the last update, while its step is the buffer's last. */
  revision: number | null;
  /** Whether it is in a table's pipe row, which holds text of one line. */
  row: boolean;
  /**
   * How far from `start` the caret stood: the core puts a letter composed
   * right beside bold or italic text inside it, past its delimiter, and
   * the text committed is typed where the caret stood.
   */
  aside: number;
  /** The provisional text, and the source it was written as, where the core escaped it. */
  shown: { text: string; source: string };
}

/**
 * How long typing pauses, in milliseconds, before the pages the typing
 * fast path set are laid out again in full (SPEC §12.4,
 * `folio::typing::REFLOW_PAUSE`).
 */
export const REFLOW_PAUSE = 300;

/** What changed, for listeners. */
export type ChangeKind = "layout" | "selection" | "text" | "idle" | "composition" | "carets";

/** A place in the text of a file as it was after `seq` edits (`EditorSession.mark`). */
export interface CaretPlace extends Position { seq: number }

/**
 * A change of the session: its kind, and the editing event for `text`.
 * `idle` comes when the last call to the core waiting has finished, and
 * `composition` when the session ended a composition by itself, committing
 * its provisional text before another edit or a move of the caret.
 * `carets` comes when `caretMap` took in more pages that a view shows
 * (`showPages`): neither the pages nor the selection changed.
 */
export interface Change { kind: ChangeKind; event?: EditEvent }

/** What a view draws: the pages, the caret, the selection and the composition. */
export interface View {
  lists: DisplayList[];
  caret: CaretBox | null;
  selection: Area[];
  composition: Area[];
}

/** The labels of the transactions the editor makes, which undo and redo show. */
export const LABELS = {
  type: "Type",
  delete: "Delete",
  split: "New paragraph",
  paste: "Paste",
  cut: "Cut",
  strong: "Strong",
  emph: "Emphasis",
  block: "Block kind",
  indent: "Indent",
  outdent: "Outdent",
  insertRow: "Insert row",
  deleteRow: "Delete row",
  insertColumn: "Insert column",
  deleteColumn: "Delete column",
  mergeCells: "Merge cells",
  splitCell: "Split cell",
} as const;

/** The core's refusals of text or a new block at a place that holds no text (`folio_edit`'s `EditError`). */
const NOT_TEXT = /not in (?:the text of )?markup|would break the file's syntax|in a pipe row of a table/u;

/** Whether the core failed with a refusal of text at a place (`NOT_TEXT`), not of itself. */
function refusesText(error: unknown): boolean {
  return NOT_TEXT.test(error instanceof Error ? error.message : String(error));
}

/** The core's refusals of a selection: it reaches into another block, or holds something that is no text the pages show. */
const BLOCKS = /reaches across blocks/u;
const HELD = /holds more than text the pages show/u;

/** A selection that was not deleted or typed over, and why (`REFUSALS`). */
class Refused extends Error {
  readonly why: keyof typeof REFUSALS;

  constructor(why: keyof typeof REFUSALS) {
    super(REFUSALS[why]);
    this.why = why;
  }
}

/** Text of several lines of which the core took the first and refused the rest. */
class Partly extends Error {}

/** What a session says of an edit it was asked for and did not make (`EditorSession.onRefused`). */
export const REFUSALS = {
  type: "Nothing was typed: text cannot go there.",
  replace: "Nothing was typed: that text cannot be replaced here.",
  paste: "Nothing was pasted: text cannot go there.",
  split: "No new paragraph can start here.",
  part: "Only the first lines went in: no new paragraph can start there.",
  delete: "Nothing was deleted: only text within one block is deleted on the page. Use Edit Source for the rest.",
  deleteBlocks: "Nothing was deleted: the selection reaches into another block. Select within one, or use Edit Source.",
  deleteHeld: "Nothing was deleted: the selection holds more than text, or part of a formula or reference. Use Edit Source.",
  cut: "Nothing was cut: the selection is no longer what was copied.",
  cutBlocks: "Nothing was cut: the selection reaches into another block. Select within one, or use Edit Source.",
  cutHeld: "Nothing was cut: the selection holds more than text, which the clipboard would not keep.",
  replaceBlocks: "Nothing was typed: the selection reaches into another block.",
  replaceHeld: "Nothing was typed: the selection holds more than text, or part of a formula or reference.",
  pasteBlocks: "Nothing was pasted: the selection reaches into another block.",
  pasteHeld: "Nothing was pasted: the selection holds more than text, or part of a formula or reference.",
  emphasis: "That text cannot be emphasised here.",
  block: "The caret's block cannot become that here.",
  indent: "Only a list item after another can be indented.",
  outdent: "Only a list item that is indented can be outdented.",
  table: "This table cannot be changed here.",
  undo: "There is nothing to undo.",
  redo: "There is nothing to redo.",
} as const;

/** Whether a line of markup is a list or enum item's first line: its marker, then a space. */
export function itemLine(line: string): boolean {
  return /^[ \t]*(?:[-+]|\d+\.)(?:[ \t]|$)/u.test(line);
}

/** Text of several lines on one: its line breaks and the blanks around them as spaces, those at its ends left out. */
function oneLine(text: string): string {
  const lines = text.split(/[\r\n]+/u);
  return lines.map((l, i) => (i > 0 ? l.trimStart() : l)).map((l, i) => (i + 1 < lines.length ? l.trimEnd() : l))
    .filter((l) => l !== "").join(" ");
}

/** A page-view editing session on one core. */
export class EditorSession {
  /** The texts of the open buffers, as the core holds them. */
  private readonly texts = new Map<string, string>();
  private readonly states = new Map<string, BufferState>();
  private map = CaretMap.empty();
  /** How many edits had been made when the pages shown were laid out (`edits` counted with those dropped). */
  private mapSeq = 0;
  /** How many edits had been made when the core last laid the pages out: `mapSeq`, until the fast path sets a page. */
  private layoutSeq = 0;
  /** The pages a view shows, whose caret maps the session keeps. */
  private inView: readonly number[] = [];
  /** The pages whose neighbours' caret maps are on hand (`neighbours`). */
  private readonly bounded = new Set<number>();
  /** The pages in view whose caret maps the core did not give: not asked for again until the next layout. */
  private readonly missed = new Set<number>();
  /** Whether an edit put the caret at the end of what it changed, wherever that is. */
  private jumped = false;
  private lists: DisplayList[] = [];
  /** The pages a view said it drew last (`drew`): those of `lists`, or older ones until its next frame. */
  private drawnLists: readonly DisplayList[] | null = null;
  /** The caret map of `drawnLists`, and its `mapSeq`, while newer pages wait to be drawn. */
  private undrawn: { map: CaretMap; seq: number } | null = null;
  /** The page the fast path set last, until the next layout, and the caret map with its stops once they are here. */
  private typed: { index: number; seq: number; map: CaretMap | null } | null = null;
  /** Whether the text changed since the last layout. */
  private stale = true;
  /** Whether the last layout of the text as it stands failed: it is not tried again by itself. */
  private failed = false;
  /** Whether the session lays out again by itself once edits are made and nothing waits. */
  private readonly autoLayout: boolean;
  /**
   * How long typing pauses, in milliseconds, before the session lays out
   * again by itself after the core's typing fast path set a page (SPEC
   * §12.4): while typing goes on, the fast path's pages are shown.
   */
  private readonly reflowPause: number;
  /** Until when, by `performance.now()`, the session waits to lay out again. */
  private quietUntil = 0;
  /** The timer that lays out again once typing pauses. */
  private reflowTimer: ReturnType<typeof setTimeout> | null = null;
  /** The page the fast path set for the last edit, whose caret stops the core is to be asked for. */
  private caretWanted: { index: number; seq: number } | null = null;
  private layoutToken: number | undefined = undefined;
  /** The caret: where the selection ends and the caret stands. */
  focus: Position | null = null;
  /** The file the caret was in when a click took it away: undo and redo go on in it. */
  private left: string | null = null;
  /**
   * The stop the caret was placed at, while its offset is the caret's:
   * which of the stops at one offset it is (the end of a line or the start
   * of the next, after a hyphen), until an edit or a layout.
   */
  private hint: number | null = null;
  /** How often a host put the caret somewhere else ({@link select}). */
  selects = 0;
  /** Where the selection starts; the caret alone when equal to `focus`. */
  anchor: Position | null = null;
  /** The word a double click selected, as of edit `seq`: a drag on from it keeps it and selects by words. */
  private wordFrom: { path: string; start: number; end: number; seq: number } | null = null;
  /** Counts the calls that select words, so that a drag's move waiting behind a later one is dropped. */
  private wordCalls = 0;
  /** The place across the page that vertical moves keep, in points. */
  private goalX: number | null = null;
  composition: Composition | null = null;
  /**
   * A cancelled composition's step on the redo stack of a buffer, and how
   * many redos it lies under: a redo that would reach it does nothing, and
   * any other edit of the buffer drops it.
   */
  private cancelled: { path: string; depth: number } | null = null;
  /**
   * Changes made in several files at once (`changeFrom`): each file's
   * revision after the step, so that undo or redo in one file takes the
   * others' steps with it while they are still those files' last.
   */
  private linked: { revisions: Map<string, number>; undone: boolean }[] = [];
  /**
   * The last undo group used. Groups live in the core's buffers, which
   * outlast a session, so each session starts at a random base, and
   * sessions on one core never merge each other's steps.
   */
  private group = Math.floor(Math.random() * 2 ** 40) * 1024;
  /** The edits made since the session began, latest last, for clicks on pages laid out before them. */
  private readonly edits: { path: string; change: Replacement[] }[] = [];
  /** How many edits were dropped from the front of `edits`. */
  private editsDropped = 0;
  /** The group typing merges into, while typing goes on. */
  private typing: { group: number; lastSpace: boolean } | null = null;
  /**
   * The group a source view's typing merges into: insertions one after
   * another at the end of the last, in one file, grouped by word as
   * typing on the pages is.
   */
  private sourceTyping: { path: string; group: number; end: number; lastSpace: boolean } | null = null;
  private chain: Promise<unknown> = Promise.resolve();
  private queued = 0;
  private readonly listeners = new Set<(change: Change) => void>();
  /** Called with each failure of a call to the core; the session goes on. */
  onError: (error: unknown) => void = (error) => console.error(error);
  /**
   * Called with why an edit asked for was not made (`REFUSALS`), typed
   * text among them, for a host to show: no edit is dropped without it.
   */
  onRefused: (why: string) => void = (why) => console.warn(why);

  readonly core: EditorCore;

  /**
   * A session on `core`. With `autoLayout` (the default), it lays the pages
   * out again whenever edits were made and no call waits, so that a view
   * shows what was typed; without, the host calls `refresh`.
   */
  constructor(core: EditorCore, options: { autoLayout?: boolean; reflowPause?: number } = {}) {
    this.core = core;
    this.autoLayout = options.autoLayout ?? true;
    this.reflowPause = options.reflowPause ?? REFLOW_PAUSE;
  }

  /** Listens to changes; returns a function that stops. */
  subscribe(listener: (change: Change) => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  private emit(change: Change): void {
    for (const listener of this.listeners) {
      try {
        listener(change);
      } catch (error) {
        // A listener that throws reaches `onError`, not the queue.
        this.report(error);
      }
    }
  }

  private report(error: unknown): void {
    try {
      this.onError(error);
    } catch {
      // A host's handler that throws does not stop the session.
    }
  }

  /** Tells the host that an edit was not made. */
  private refuse(why: keyof typeof REFUSALS): void {
    try {
      this.onRefused(REFUSALS[why]);
    } catch (error) {
      this.report(error);
    }
  }

  /** Runs an edit (`run`), a refusal told to the host where it answers false; a failure goes to `onError` alone. */
  private async told(why: keyof typeof REFUSALS, edit: () => Promise<boolean | keyof typeof REFUSALS>): Promise<boolean> {
    const made = await this.run(edit);
    if (made === false) this.refuse(why);
    else if (typeof made === "string") this.refuse(made);
    return made === true;
  }

  /**
   * Whether `edit` wrote its text: false where the core takes none at that
   * place, "part" where it took the first lines, why where it kept the
   * selection, any other failure thrown.
   */
  private async taken(edit: () => Promise<unknown>): Promise<boolean | keyof typeof REFUSALS> {
    try {
      return await edit() !== false;
    } catch (error) {
      if (error instanceof Refused) return error.why;
      if (error instanceof Partly) return "part";
      if (refusesText(error)) return false;
      throw error;
    }
  }

  /** Runs `task` after every call before it; a failure goes to `onError`. */
  private run<T>(task: () => Promise<T>): Promise<T | undefined> {
    this.queued++;
    const result = this.chain.then(async () => {
      const answer = await task();
      // The task is done whether the caret's page can be had or not.
      await this.follow().catch((error) => this.report(error));
      return answer;
    }).catch((error) => {
      this.report(error);
      return undefined;
    }).finally(() => {
      this.queued--;
      if (this.queued > 0) return;
      if (this.caretWanted !== null) {
        void this.run(() => this.typedCaret());
        return;
      }
      if (this.autoLayout && this.stale && !this.failed) this.layOutSoon();
      else this.emit({ kind: "idle" });
    });
    // The queue goes on whatever a call or a listener did.
    this.chain = result.catch(() => undefined);
    return result;
  }

  /**
   * Lays out again by itself: at once, or once typing has paused where
   * the fast path set the pages shown.
   */
  private layOutSoon(): void {
    const wait = this.quietUntil - performance.now();
    if (wait <= 0) {
      void this.run(() => this.relayout());
      return;
    }
    if (this.reflowTimer !== null) clearTimeout(this.reflowTimer);
    this.reflowTimer = setTimeout(() => {
      this.reflowTimer = null;
      if (this.queued === 0 && this.autoLayout && this.stale && !this.failed) this.layOutSoon();
    }, wait);
  }

  /**
   * The token of the layout whose pages are shown (`Layout.token`), which
   * a view passes with its glyph requests; a page the fast path set uses
   * that layout's fonts.
   */
  get token(): number | undefined {
    return this.layoutToken;
  }

  /** Whether calls to the core are waiting or running. */
  get busy(): boolean {
    return this.queued > 0;
  }

  /**
   * Resolves once every call made so far has finished and the pages show
   * the text, or their layout failed (reported to `onError`).
   */
  async settled(): Promise<void> {
    for (;;) {
      await this.chain;
      if (this.queued > 0) continue;
      if (!this.stale || this.failed) return;
      await this.run(() => this.relayout());
    }
  }

  /**
   * Resolves once every call made so far has finished (and any layout
   * the session started by itself after them), without asking for one.
   */
  async drained(): Promise<void> {
    do await this.chain; while (this.queued > 0);
  }

  /** The text of an open buffer. */
  text(path: string): string | null {
    return this.texts.get(path) ?? null;
  }

  /** The state of an open buffer. */
  state(path: string): BufferState | null {
    return this.states.get(path) ?? null;
  }

  /** The caret map of the pages shown. */
  get caretMap(): CaretMap {
    return this.map;
  }

  /**
   * Opens a buffer on `path` unless one is open, leaving the caret where
   * it is: for a view of the file's source. Resolves with its text, or
   * null where the core could not open it (reported to `onError`).
   */
  load(path: string): Promise<string | null> {
    return this.run(async () => {
      await this.ensureOpen(path);
      return this.texts.get(path) ?? null;
    }).then((text) => text ?? null);
  }

  /** Opens a buffer on `path` and puts the caret on its first stop. */
  open(path: string): Promise<void> {
    return this.run(async () => {
      await this.ensureOpen(path);
      this.stale = true;
      // The caret goes to the file's start, and to its first stop once
      // the pages are laid out; a layout that fails leaves it there.
      await this.endComposition();
      this.focus = { path, offset: 0 };
      this.anchor = { ...this.focus };
      this.typing = null;
      try {
        await this.relayout();
      } finally {
        await this.fetch({ file: path });
        const first = this.map.stops.findIndex((s) => this.map.paths[s.file] === path);
        if (first >= 0) {
          this.focus = { path, offset: this.map.stops[first]!.offset };
          this.anchor = { ...this.focus };
        }
        this.emit({ kind: "selection" });
      }
    }).then(() => undefined);
  }

  /** Opens a buffer on `path` unless one is open: the pages may show text of files the host did not open. */
  private async ensureOpen(path: string): Promise<void> {
    if (this.texts.has(path)) return;
    const { text, state } = await this.core.open(path);
    this.texts.set(path, text);
    this.states.set(path, state);
  }

  /** Lays out the pages again and finds the caret's stop in them. */
  private async relayout(): Promise<void> {
    let lists: DisplayList[] = [];
    let map: CaretMap;
    let token: number | undefined;
    // The layout is of the text as the edits made so far left it.
    const seq = this.edits.length + this.editsDropped;
    try {
      let carets: CaretData | null | undefined;
      // Other sessions on the core may have laid out so often in between
      // that it no longer has these pages: then once more.
      for (let tries = 0; !carets && tries < 2; tries++) {
        const layout = await this.core.layout({ byPage: this.core.carets !== undefined });
        lists = [];
        for (const bytes of layout.lists) {
          const message = decode(bytes);
          if (message.kind === "list") lists.push(message.list);
        }
        token = layout.token;
        // Only what the view, the caret and the selection need of the
        // pages' caret maps is asked for.
        const count = lists.length;
        carets = layout.caret ?? await this.core.carets?.({
          pages: this.inView.filter((page) => page < count),
          ...this.needed(),
        }, token);
      }
      if (!carets) throw new Error("the core answered no caret map of its pages");
      map = new CaretMap(carets);
    } catch (error) {
      // Not tried again by itself until the text changes: a core whose
      // pages cannot be had or read would be asked forever.
      this.failed = true;
      // The last pages stay, and an undo may have moved the caret to one
      // whose caret map is not on hand.
      await this.reach().catch(() => undefined);
      throw error;
    }
    this.setLists(lists);
    this.typed = null;
    this.map = map;
    this.mapSeq = seq;
    this.layoutSeq = seq;
    this.layoutToken = token;
    this.bounded.clear();
    this.missed.clear();
    this.quietUntil = 0;
    if (this.reflowTimer !== null) clearTimeout(this.reflowTimer);
    this.reflowTimer = null;
    this.hint = null;
    this.stale = false;
    this.emit({ kind: "layout" });
  }

  /** Lays out first if the text changed since. */
  private async fresh(): Promise<void> {
    // While the text cannot be laid out, commands go on with the pages last
    // laid out, their offsets moved through the edits since (`current`).
    if (this.stale && !this.failed) await this.relayout();
    await this.reach();
  }

  /**
   * Takes the caret maps of the pages `request` asks for from the core,
   * where the session has only some pages' and lacks these. The core
   * answers for the last layout, so the offsets it answers are moved
   * through the edits the map shown has besides. Where the core no longer
   * has that layout, as other sessions on it laid out since, the pages are
   * laid out again. Whether the core answered.
   */
  private async fetch(request: CaretRequest): Promise<boolean> {
    const have = this.map.pages;
    if (have === null || !this.core.carets || this.lists.length === 0) return true;
    let fresh = await this.core.carets({ ...request, have: have.slice() }, this.layoutToken);
    if (!fresh && !this.failed) {
      await this.relayout();
      fresh = await this.core.carets({ ...request, have: this.map.pages?.slice() ?? [] }, this.layoutToken);
    }
    if (!fresh) return false;
    if (fresh.pages.length === 0) return true;
    const moved = this.layoutSeq === this.mapSeq
      ? fresh
      : moveCaret(fresh, (path, at, bias) => this.through(path, at, this.layoutSeq, this.mapSeq, bias));
    // The new pages' stops before the caret's number it anew.
    const page = this.hint === null ? undefined : this.map.stops[this.hint]?.page;
    if (page !== undefined) this.hint! += fresh.stops.filter((stop) => stop.page < page).length;
    this.map = this.map.with(moved);
    return true;
  }

  /** Has the nearest page with text on each side of `page` on hand, for a move or a deletion that leaves it. */
  private async neighbours(page: number | undefined): Promise<void> {
    if (page === undefined || this.map.pages === null || this.bounded.has(page)) return;
    if (await this.fetch({ around: page })) this.bounded.add(page);
  }

  /**
   * Takes the caret maps of the pages the caret and the selection are on.
   */
  private async reach(): Promise<void> {
    if (!this.focus || this.map.pages === null) return;
    const range = this.range();
    if (this.stale) {
      // The pages are of an older text: the selection's ends are found in
      // it, and the pages between them.
      const ends: number[] = [];
      for (const { path, offset } of [this.focus, ...(range && this.anchor ? [this.anchor] : [])]) {
        await this.fetch({ at: { path, offset: this.back(path, offset, this.layoutSeq) } });
        // Its own stop may be the last before it, on the page before.
        const near = this.map.near(path, this.back(path, offset, this.mapSeq));
        if (near !== null) await this.neighbours(this.map.stops[near]!.page);
        const stop = this.stopBefore(path, offset);
        if (stop !== null) ends.push(this.map.stops[stop]!.page);
      }
      if (ends.length < 2) return;
      const [low, high] = [Math.min(...ends), Math.max(...ends)];
      const between = Array.from({ length: high - low + 1 }, (_, i) => low + i);
      if (between.some((page) => !this.map.has(page))) await this.fetch({ pages: between });
      return;
    }
    await this.fetch(this.needed());
  }

  /** What a caret map must hold for the caret and the selection. */
  private needed(): CaretRequest {
    const { focus } = this;
    if (!focus) return {};
    const range = this.range();
    // After spaces that end a line, the caret is drawn by the letter before them.
    if (this.blanksBefore(focus) === 0) return { at: focus, ...(range ? { range } : {}) };
    return {
      at: focus,
      range: {
        path: focus.path,
        start: Math.min(range?.start ?? Infinity, this.lineStart(focus)),
        end: Math.max(range?.end ?? 0, focus.offset),
      },
    };
  }

  /** How many spaces and tabs stand before a place in its text. */
  private blanksBefore({ path, offset }: Position): number {
    const text = this.texts.get(path) ?? "";
    const end = utf16At(text, offset);
    let start = end;
    while (start > 0 && (text[start - 1] === " " || text[start - 1] === "\t")) start--;
    return end - start;
  }

  /** Where a place's line of source starts. */
  private lineStart({ path, offset }: Position): number {
    const text = this.texts.get(path) ?? "";
    return byteLength(text.slice(0, text.lastIndexOf("\n", utf16At(text, offset) - 1) + 1));
  }

  /**
   * How many spaces stand between the stop the caret is shown at and the
   * caret: those typed after the last word or formula of a cell, an item or
   * a paragraph, or after the bold text or the call that ends it, which
   * the pages do not show and give no stops.
   */
  private trailing(stop: number): number {
    const { focus } = this;
    if (!focus || this.map.path(stop) !== focus.path) return 0;
    const at = this.current(this.map, this.mapSeq, stop);
    const blanks = this.blanksBefore(focus);
    if (blanks === 0 || at >= focus.offset || at < this.lineStart(focus)) return 0;
    if (focus.offset - at <= blanks) return focus.offset - at;
    // Past markup, but not into another cell.
    const cell = (offset: number) => this.map.cellAt(focus.path, this.back(focus.path, offset, this.mapSeq))?.start;
    return cell(at) === cell(focus.offset) ? blanks : 0;
  }

  /**
   * Where typing goes on at the end of a line or a cell that ends at
   * `stop`: after the spaces typed there, which the pages do not show. A
   * pipe row's spaces stay, since they set its pipes apart.
   */
  private lineEnd(stop: number): number | null {
    const path = this.map.path(stop);
    if (path === null || this.stale) return null;
    const { offset } = this.map.stops[stop]!;
    const text = this.texts.get(path) ?? "";
    const blanks = /^[*_]*[ \t]+(?=(\r?\n|\]|$)?)/u.exec(text.slice(utf16At(text, offset)));
    if (!blanks) return null;
    const end = offset + blanks[0].length;
    const closed = blanks[1] !== undefined && (blanks[1] !== "]" || this.map.cellAt(path, offset)?.end === end);
    return closed && this.map.at(path, end) === null ? end : null;
  }

  /** Moves the caret to a stop that ends a line or a cell, after the spaces typed there. */
  private async placeEnd(stop: number, extend: boolean): Promise<void> {
    const end = this.lineEnd(stop);
    await this.place(stop, extend);
    if (end === null || this.focus?.offset !== this.map.stops[stop]?.offset) return;
    this.focus = { path: this.focus!.path, offset: end };
    // The hint stays: it tells which copy of repeated text the caret is in.
    if (!extend) this.anchor = { ...this.focus };
    this.emit({ kind: "selection" });
  }

  /** Where the caret is drawn: after spaces the pages do not show, as far on as they would take it. */
  private caretBox(stop: number): CaretBox | null {
    const box = this.map.caret(stop);
    const spaces = this.trailing(stop);
    if (!box || spaces === 0) return box;
    const { line, rtl } = this.map.stops[stop]!;
    // About a space's width in most faces.
    const { size, left, right } = this.map.lines[line]!;
    const on = spaces * size / 4;
    // What ends the line may have no stop after it, as a call has none.
    const { path, offset } = this.focus!;
    const text = this.texts.get(path) ?? "";
    const past = sliceBytes(text, this.current(this.map, this.mapSeq, stop), offset);
    const x = !/[^*_\] \t]/u.test(past) ? box.x : rtl ? Math.min(left, box.x) : Math.max(right, box.x);
    return { ...box, x: x + (rtl ? -on : on) };
  }

  /**
   * Tells the session which pages a view shows, by index, so that it has
   * their caret maps for clicks and selections: for a core that answers
   * for some pages at a time (`EditorCore.carets`).
   */
  showPages(pages: readonly number[]): Promise<void> {
    this.inView = pages.slice();
    const wanted = () => this.inView.filter((page) =>
      page < this.lists.length && !this.map.has(page) && !this.missed.has(page));
    if (wanted().length === 0) return Promise.resolve();
    return this.run(async () => {
      const asked = wanted();
      if (asked.length === 0) return;
      try {
        await this.fetch({ pages: asked });
      } finally {
        for (const page of asked) if (!this.map.has(page)) this.missed.add(page);
      }
      if (asked.some((page) => this.map.has(page))) this.emit({ kind: "carets" });
    }).then(() => undefined);
  }

  /**
   * Resolves once `caretMap` holds every page that shows text between
   * bytes `start` and `end` of `path`, all the pages of a long document
   * being on hand only where they are needed.
   */
  showRange(path: string, start: number, end: number): Promise<void> {
    return this.run(async () => {
      await this.fresh();
      await this.fetch({ range: { path, start, end } });
    }).then(() => undefined);
  }

  /**
   * After an edit that took the caret elsewhere (`jumped`), as undo does,
   * takes the caret map of its page, which the pages laid out before may
   * show it on until the next layout.
   */
  private async follow(): Promise<void> {
    if (!this.jumped) return;
    this.jumped = false;
    if (this.map.pages === null) return;
    await this.reach();
    this.emit({ kind: "carets" });
  }

  /** The offset of stop `stop` of the pages shown, in the text as it stands. */
  private current(map: CaretMap, seq: number, stop: number): number {
    return this.through(map.path(stop), map.stops[stop]!.offset, seq);
  }

  /** An offset in a file as of edit `seq`, through the edits since, or those before edit `to`. */
  private through(path: string | null | undefined, offset: number, seq: number, to = Infinity,
    bias: "after" | "before" = "after"): number {
    for (const e of this.edits.slice(Math.max(0, seq - this.editsDropped), Math.max(0, to - this.editsDropped))) {
      if (e.path === path) offset = mapOffset(offset, e.change, bias);
    }
    return offset;
  }

  /** An offset in a file as it stands, back through the edits since edit `seq`. */
  private back(path: string, offset: number, seq: number): number {
    for (const e of this.edits.slice(Math.max(0, seq - this.editsDropped)).reverse()) {
      if (e.path === path) offset = unmapOffset(offset, e.change);
    }
    return offset;
  }

  /**
   * Takes the caret stops of the page the fast path set for the last edit
   * from the core, unless the text or the pages changed since.
   */
  private async typedCaret(): Promise<void> {
    const wanted = this.caretWanted;
    this.caretWanted = null;
    const now = () => this.edits.length + this.editsDropped;
    if (!wanted || !this.core.typedCaret || wanted.seq !== now() || this.mapSeq >= wanted.seq) return;
    const data = await this.core.typedCaret();
    if (!data || wanted.seq !== now() || this.mapSeq >= wanted.seq) return;
    this.spliceCaret(wanted.index, data);
    this.emit({ kind: "selection" });
  }

  /**
   * Puts the caret stops of a page the fast path set in place of the
   * map's stops on that page, the other pages' stops moved through the
   * edits since the map, so that the caret, clicks and selections follow
   * the new text until the full layout.
   */
  private spliceCaret(index: number, data: CaretData): void {
    const seq = this.mapSeq;
    const page = {
      ...data,
      pages: [index],
      lines: data.lines.map((l) => ({ ...l, page: index })),
      stops: data.stops.map((s) => ({ ...s, page: index })),
      cells: (data.cells ?? []).map((c) => ({ ...c, page: index })),
      tables: (data.tables ?? []).map((t) => ({ ...t, page: index })),
      spaces: (data.spaces ?? []).map((c) => ({ ...c, page: index })),
      places: (data.places ?? []).map((c) => ({ ...c, page: index })),
    };
    this.map = new CaretMap(moveCaret(this.map, (path, at, bias) => this.through(path, at, seq, Infinity, bias))).with(page);
    this.mapSeq = this.edits.length + this.editsDropped;
    if (this.typed) this.typed.map = this.map;
    this.hint = null;
  }

  /** Shows `lists` from the view's next frame on: until then, a point is on the pages it drew. */
  private setLists(lists: DisplayList[]): void {
    if (this.drawnLists === this.lists) this.undrawn = { map: this.map, seq: this.mapSeq };
    this.lists = lists;
  }

  /**
   * Told by a view that it drew the pages of `view()`, or with `false`
   * that it draws none from now on. What a pointer is over is what was
   * drawn last, which new pages come a frame after.
   */
  drew(drawn = true): void {
    this.drawnLists = drawn ? this.lists : null;
    this.undrawn = null;
  }

  /**
   * The caret map to hit a point of page `page` in, as drawn now, with its
   * `mapSeq`; called when the point's turn comes.
   */
  private drawnMap(page: number): () => Promise<{ map: CaretMap; seq: number }> {
    const { map, seq } = this.undrawn ?? { map: this.map, seq: this.mapSeq };
    const drawn = this.undrawn === null;
    const lists = this.lists;
    // The fast path's page is drawn before its caret stops are here.
    const typed = drawn && this.typed?.index === page && !this.typed.map ? this.typed : null;
    return async () => {
      if (typed) {
        if (!typed.map) await this.typedCaret();
        if (typed.map) return { map: typed.map, seq: typed.seq };
      }
      if (!map.has(page)) {
        // The page was just laid out, its caret map on its way, or laid out
        // again before the point's turn: it is hit on the page as it is now.
        if (!this.map.has(page)) await this.fetch({ pages: [page] });
        return { map: this.map, seq: this.mapSeq };
      }
      // Of the same pages, more caret maps may have come since.
      return drawn && seq === this.mapSeq && lists === this.lists ? { map: this.map, seq } : { map, seq };
    };
  }

  /** What a view draws now. */
  view(): View {
    const map = this.map;
    const caretAt = this.stop();
    const range = this.range();
    const comp = this.composition;
    return {
      lists: this.lists,
      caret: caretAt === null ? null : this.caretBox(caretAt),
      selection: range ? map.selection(range.path, range.start, range.end) : [],
      composition: comp && comp.end > comp.start ? map.selection(comp.path, comp.start, comp.end) : [],
    };
  }

  /** The selected bytes, or null for a caret alone or a selection across files. */
  range(): { path: string; start: number; end: number } | null {
    const { focus, anchor } = this;
    if (!focus || !anchor || focus.path !== anchor.path || focus.offset === anchor.offset) return null;
    return { path: focus.path, start: Math.min(focus.offset, anchor.offset), end: Math.max(focus.offset, anchor.offset) };
  }

  /** The selected source text, or "". */
  selectedText(): string {
    const range = this.range();
    const text = range && this.texts.get(range.path);
    return range && text !== undefined && text !== null ? sliceBytes(text, range.start, range.end) : "";
  }

  /**
   * The selection as the pages show it: its text written as it is, without
   * the markup between, the breaks between lines as spaces and between
   * blocks as line breaks. What copying puts on the clipboard, and what
   * pasting types back.
   */
  shownText(): string {
    const range = this.range();
    const text = range && this.texts.get(range.path);
    if (!range || text === undefined || text === null) return "";
    return this.map.shown(range.path, text, range.start, range.end);
  }

  /** Places the caret at a stop, keeping the anchor when extending. */
  private async place(stop: number | null, extend: boolean, keepGoal = false): Promise<void> {
    if (stop === null) return;
    const s = this.map.stops[stop];
    const path = this.map.path(stop);
    if (!s || path === null) return;
    // A composition left open is committed first, and the stop's offset
    // moved through what that wrote, and through edits the pages shown do
    // not show yet.
    const map = this.map;
    const seq = this.mapSeq;
    await this.endComposition();
    const offset = this.current(map, seq, stop);
    await this.ensureOpen(path);
    this.focus = { path, offset };
    this.hint = offset === s.offset && map === this.map ? stop : null;
    if (!extend || !this.anchor) this.anchor = { ...this.focus };
    if (!keepGoal) this.goalX = null;
    this.typing = null;
    if (extend) await this.reach();
    this.emit({ kind: "selection" });
  }

  /**
   * The caret's place in the text now, to find where the pages show it after edits and layouts (`markBox`):
   * where they do not show it and the caret stands at a stop after it, as in an answer the variant hides,
   * that stop's.
   */
  mark(): CaretPlace | null {
    const stop = this.stop();
    if (!this.focus || stop === null) return null;
    const { path, offset } = this.focus;
    const shown = Math.max(offset, this.current(this.map, this.mapSeq, stop));
    return { path, offset: shown, seq: this.edits.length + this.editsDropped };
  }

  /** Where the pages shown have a place kept earlier: text typed at it since comes after it. */
  markBox({ path, offset, seq }: CaretPlace): CaretBox | null {
    const at = this.through(path, offset, seq, Infinity, "before");
    // The caret's own stop may be the second at its offset, a line's start.
    if (path === this.focus?.path && at === this.focus.offset && this.mark()?.offset === at) return this.view().caret;
    const stop = this.stopBefore(path, at);
    return stop === null ? null : this.map.caret(stop);
  }

  /** The stop whose offset the edits since the pages shown moved to `offset` of `path`, or else the nearest before it. */
  private stopBefore(path: string, offset: number): number | null {
    let best: number | null = null;
    let bestOffset = -1;
    this.map.stops.forEach((st, i) => {
      if (this.map.path(i) !== path) return;
      const o = this.current(this.map, this.mapSeq, i);
      if (o <= offset && o > bestOffset) {
        best = i;
        bestOffset = o;
      }
    });
    return best;
  }

  /** The caret's stop in the pages shown. */
  private stop(): number | null {
    const focus = this.focus;
    if (!focus) return null;
    if (this.stale && this.mapSeq < this.edits.length + this.editsDropped) {
      // The pages are of an older text (their layout failed since): the
      // stop whose offset the edits since moved to the caret's, or else
      // the nearest before it.
      return this.stopBefore(focus.path, focus.offset);
    }
    const hint = this.hint === null ? undefined : this.map.stops[this.hint];
    if (hint && hint.offset === focus.offset && this.map.path(this.hint!) === focus.path) return this.hint;
    const exact = this.map.at(focus.path, focus.offset);
    if (exact !== null) return exact;
    const before = this.stopBefore(focus.path, focus.offset);
    if (hint && before !== null && hint.offset === this.map.stops[before]!.offset && this.trailing(this.hint!) > 0) {
      return this.hint;
    }
    // After spaces the pages do not show, at the end of a line or a cell,
    // the end of the word before them.
    const { map } = this;
    const near = map.near(focus.path, focus.offset);
    if (near === null || before === null || this.trailing(before) === 0) return near;
    const cell = (stop: number) => map.cellAt(focus.path, map.stops[stop]!.offset);
    return map.stops[near]!.line === map.stops[before]!.line && cell(near) === cell(before) ? near : before;
  }

  /** Moves the caret, extending the selection with `extend`. */
  move(motion: Motion, extend = false): Promise<void> {
    return this.run(async () => {
      await this.endComposition();
      await this.fresh();
      if (this.stop() === null) return;
      const range = this.range();
      // Left and right without extending collapse a selection to its side.
      if (!extend && range && (motion === "left" || motion === "right")) {
        const offset = motion === "left" ? range.start : range.end;
        this.focus = { path: range.path, offset };
        this.anchor = { ...this.focus };
        this.goalX = null;
        this.emit({ kind: "selection" });
        return;
      }
      if (motion === "documentStart") await this.fetch({ first: true });
      else if (motion === "documentEnd") await this.fetch({ last: true });
      else await this.neighbours(this.map.stops[this.stop()!]?.page);
      const map = this.map;
      const here = this.stop()!;
      let to: number | null = null;
      switch (motion) {
        // From after spaces the pages do not show, back to the word before them.
        case "left": case "right": {
          const back = (motion === "left") !== map.stops[here]!.rtl;
          to = back && this.trailing(here) > 0 ? here : motion === "left" ? map.left(here) : map.right(here);
          break;
        }
        case "up": case "down": {
          const x = this.goalX ?? map.stops[here]!.x;
          const next = map.vertical(here, x, motion === "down");
          await this.place(next?.stop ?? null, extend, true);
          if (next) this.goalX = next.x;
          return;
        }
        case "lineStart": to = map.lineStart(here); break;
        case "lineEnd":
          to = map.lineEnd(here);
          // After spaces the pages do not show, the caret is at the end.
          if (to === here && this.trailing(here) > 0) {
            if (!extend) this.anchor = { ...this.focus! };
            this.goalX = null;
            this.emit({ kind: "selection" });
            return;
          }
          if (to !== null) await this.placeEnd(to, extend);
          return;
        case "documentStart": to = map.length > 0 ? 0 : null; break;
        case "documentEnd": to = map.length > 0 ? map.length - 1 : null; break;
      }
      await this.place(to, extend);
    }).then(() => undefined);
  }

  /**
   * Places the caret at the stop nearest a point of a page, in points;
   * extends with `extend`. In the space of content the variant leaves out
   * (a paper's answer space) there is no text to stand in: the caret goes,
   * so that what is typed next is not written into the text beside it.
   */
  click(page: number, x: number, y: number, extend = false): Promise<void> {
    return this.pressed(page, x, y, extend)();
  }

  /**
   * The source of the glyph at a point of the pages drawn now, or beside
   * it by at most 4pt, a formula's among them: where it stands when the
   * answer is called, through the edits made since. Null where none is.
   */
  glyphAt(page: number, x: number, y: number): () => Promise<Position | null> {
    const drawn = this.drawnMap(page);
    return async () => await this.run(async () => {
      const { map, seq } = await drawn();
      const best = map.glyphAt(page, x, y);
      const path = best && map.paths[best.file]!;
      return best && path !== null ? { path, offset: this.through(path, best.start, seq) } : null;
    }) ?? null;
  }

  /** A click made now, on the pages shown now, whose caret is placed when the answer is called. */
  pressed(page: number, x: number, y: number, extend = false): () => Promise<void> {
    // The point is on the pages drawn now: it is hit there, and the stop's
    // offset moved through the edits made after, not hit on pages laid out
    // since, where the lines may have moved.
    const drawn = this.drawnMap(page);
    return () => this.run(async () => {
      const { map, seq: since } = await drawn();
      await this.endComposition();
      const stop = map.hit(page, x, y);
      const path = stop === null ? null : map.path(stop);
      if (stop === null && !extend && map.inSpace(page, x, y)) {
        this.left = this.focus?.path ?? this.left;
        this.focus = null;
        this.anchor = null;
        this.hint = null;
        this.goalX = null;
        this.typing = null;
        this.emit({ kind: "selection" });
        return;
      }
      if (stop === null || path === null) return;
      const offset = this.current(map, since, stop);
      await this.ensureOpen(path);
      if (map === this.map && offset === map.stops[stop]!.offset) {
        await this.place(stop, extend);
        return;
      }
      await this.fresh();
      // Of text the pages show twice, as a table's header, the copy clicked.
      const now = this.stale ? null : this.map.copyAt(path, offset, page, y);
      if (now !== null) await this.place(now, extend);
      else {
        this.focus = { path, offset };
        if (!extend || !this.anchor) this.anchor = { ...this.focus };
        this.goalX = null;
        this.typing = null;
        await this.reach();
        this.emit({ kind: "selection" });
      }
    }).then(() => undefined);
  }

  /**
   * Selects the word at a point of a page, in points, as a double click
   * does, the caret at its end (`CaretMap.word`); where there is none, the
   * caret stays where the click put it. With `extend`, as a drag on from a
   * double click does, selects from the word it selected to the one at the
   * point, both whole.
   */
  clickWord(page: number, x: number, y: number, extend = false): Promise<void> {
    // As a click's, the point is on the pages drawn now.
    const drawn = this.drawnMap(page);
    const call = ++this.wordCalls;
    return this.run(async () => {
      if (!extend) this.wordFrom = null;
      else if (call !== this.wordCalls) return;
      const { map, seq } = await drawn();
      await this.endComposition();
      const hit = map.hit(page, x, y);
      const path = hit === null ? null : map.path(hit);
      if (hit === null || path === null) return;
      // On a word, or just above or below it; a drag goes by the nearest.
      let glyph = map.glyphAt(page, x, y, (line) => (line.bottom - line.top) / 4);
      if (extend) glyph ??= map.glyphNear(hit, x);
      if (glyph && map.paths[glyph.file] !== path) glyph = null;
      await this.ensureOpen(path);
      const beside = this.current(map, seq, hit);
      const at = glyph && { start: this.through(path, glyph.start, seq), end: this.through(path, glyph.end, seq, Infinity, "before") };
      await this.fresh();
      let word: { start: number; end: number } | null = null;
      if (at && at.end > at.start && !this.stale) {
        // A word may go on over the end of its page.
        await this.fetch({ at: { path, offset: at.start } });
        const near = this.map.near(path, at.start);
        if (near !== null) await this.neighbours(this.map.stops[near]!.page);
        word = this.map.word(path, this.texts.get(path) ?? "", at, beside);
      }
      const from = this.wordFrom;
      let anchor: number;
      let focus: number;
      if (from) {
        if (from.path !== path) return;
        const [start, end] = [this.through(path, from.start, from.seq), this.through(path, from.end, from.seq)];
        const to = word ?? { start: beside, end: beside };
        [anchor, focus] = to.start < start ? [end, to.start] : [start, Math.max(end, to.end)];
      } else if (extend) {
        // The double click was on no word: the drag selects as any does.
        if (!this.anchor) return;
        [anchor, focus] = [this.anchor.offset, beside];
        if (this.anchor.path !== path) return;
      } else {
        if (!word) return;
        this.wordFrom = { path, ...word, seq: this.edits.length + this.editsDropped };
        [anchor, focus] = [word.start, word.end];
      }
      this.anchor = { path, offset: anchor };
      this.focus = { path, offset: focus };
      // Of text the pages show twice, as a table's header, the copy clicked.
      this.hint = this.stale ? null : this.map.copyAt(path, focus, page, y);
      this.goalX = null;
      this.typing = null;
      await this.reach();
      this.emit({ kind: "selection" });
    }).then(() => undefined);
  }

  /** Selects bytes `anchor` to `focus` of `path`, as an input method asks. */
  select(path: string, anchor: number, focus: number): Promise<void> {
    return this.run(async () => {
      await this.endComposition();
      await this.ensureOpen(path);
      await this.choose(path, anchor, focus);
    }).then(() => undefined);
  }

  /** `select`, run in the queue. */
  private async choose(path: string, anchor: number, focus: number): Promise<void> {
    if (this.focus?.path !== path || this.focus.offset !== focus) this.selects += 1;
    this.anchor = { path, offset: anchor };
    this.focus = { path, offset: focus };
    this.goalX = null;
    this.typing = null;
    await this.reach();
    this.emit({ kind: "selection" });
  }

  /**
   * Makes a transaction of `ops` on the buffer at `path` once the calls
   * before are made, as an undo step of its own: what a host's panels do
   * (set a field or the classes of an element, insert one). The caret
   * moves through it, or with `caret: "end"` to the end of its last
   * change, or where a function of the edit made says, as `select` would
   * put it, before anything typed since the call. Resolves with the
   * editing event, or null where the core refused it (reported to
   * `onError`).
   */
  edit(path: string, label: string, ops: Op[], options: {
    caret?: "map" | "end" | ((event: EditEvent) => { anchor: number; focus: number } | null);
  } = {}): Promise<EditEvent | null> {
    return this.run(async () => {
      await this.endComposition();
      await this.ensureOpen(path);
      this.typing = null;
      const event = await this.core.transact(path, label, ops, this.nextGroup());
      const caret = options.caret ?? "map";
      this.apply(event, typeof caret === "string" ? caret : "map");
      const at = typeof caret === "string" || event.changes.length === 0 ? null : caret(event);
      // The edit is made whether the caret's page can be had or not.
      if (at) await this.choose(path, at.anchor, at.focus).catch((error) => this.report(error));
      return event;
    }).then((event) => event ?? null);
  }

  /**
   * Makes the transaction `make` answers, asked for once the calls before
   * are made, so that offsets it reads from the pages shown are the
   * buffer's own: a drop of a block's handle. Resolves with the editing
   * event, or null where `make` answers null and nothing is made, or the
   * core refused it (reported to `onError`).
   */
  editFrom(label: string, make: () => Promise<{ path: string; ops: Op[] } | null>): Promise<EditEvent | null> {
    return this.run(async () => {
      await this.endComposition();
      const made = await make();
      if (!made) return null;
      await this.ensureOpen(made.path);
      this.typing = null;
      const event = await this.core.transact(made.path, label, made.ops, this.nextGroup());
      this.apply(event, "map");
      return event;
    }).then((event) => event ?? null);
  }

  /**
   * Makes the style change `make` answers, asked for once the calls before
   * are made: an `editSource` transaction per file, each an undo step of
   * its own (a float's drop writes its content file, or the overrides
   * sheet in strict mode). Resolves with the editing events made, none
   * where `make` answers null or the core refused the first (reported to
   * `onError`); a refusal after the first undoes those before it.
   */
  changeFrom(label: string, make: () => Promise<StyleChange | null>): Promise<EditEvent[]> {
    return this.run(async () => {
      await this.endComposition();
      const change = await make();
      if (!change) return [];
      const events: { path: string; event: EditEvent }[] = [];
      try {
        for (const file of change.files) {
          await this.ensureOpen(file.path);
          this.typing = null;
          const ops: Op[] = [{ op: "editSource", range: file.range, text: file.text }];
          const event = await this.core.transact(file.path, label, ops, this.nextGroup());
          this.apply(event, "map");
          events.push({ path: file.path, event });
        }
      } catch (error) {
        for (const made of events.reverse()) this.apply(await this.core.undo(made.path), "map", false, true);
        throw error;
      }
      if (events.length > 1) {
        this.linked.push({ revisions: new Map(events.map((e) => [e.path, e.event.state.revision])), undone: false });
        if (this.linked.length > 64) this.linked.shift();
      }
      return events.map((e) => e.event);
    }).then((events) => events ?? []);
  }

  /**
   * Makes `editSource` operations whose ranges are bytes of `against`, an
   * older text of the buffer at `path` (a source view's copy), once the
   * calls before are made: where the buffer has changed since, by edits
   * made elsewhere, the ranges move through the change. Resolves with the
   * editing event, or null where a range overlaps the change, and nothing
   * is made, or the core refused it (reported to `onError`).
   */
  editAgainst(path: string, against: string, label: string,
    ops: { op: "editSource"; range: { start: number; end: number }; text: string }[]): Promise<EditEvent | null> {
    return this.run(async () => {
      await this.endComposition();
      await this.ensureOpen(path);
      const now = this.texts.get(path) ?? "";
      let made: Op[] = ops;
      if (now !== against) {
        let p = 0;
        const max = Math.min(now.length, against.length);
        while (p < max && now.charCodeAt(p) === against.charCodeAt(p)) p++;
        let q = 0;
        while (q < max - p && now.charCodeAt(now.length - 1 - q) === against.charCodeAt(against.length - 1 - q)) q++;
        const shift = now.length - against.length;
        const moved: Op[] = [];
        for (const op of ops) {
          let start = utf16At(against, op.range.start);
          let end = utf16At(against, op.range.end);
          if (end <= p) {
            // Before the change: the same offsets.
          } else if (start >= against.length - q) {
            start += shift;
            end += shift;
          } else {
            return null;
          }
          moved.push({ op: "editSource", range: { start: byteAt(now, start), end: byteAt(now, end) }, text: op.text });
        }
        made = moved;
      }
      this.typing = null;
      const only = made.length === 1 ? made[0] as { range: { start: number; end: number }; text: string } : null;
      const typed = only !== null && only.range.start === only.range.end && only.text !== ""
        && !/[\r\n]/u.test(only.text);
      const was = this.sourceTyping;
      const space = typed && /^\s/u.test(only!.text);
      const group = typed && was && was.path === path && was.end === only!.range.start && !(space && !was.lastSpace)
        ? was.group
        : this.nextGroup();
      const event = await this.core.transact(path, label, made, group);
      this.apply(event);
      this.sourceTyping = typed
        ? { path, group, end: only!.range.start + byteLength(only!.text), lastSpace: /\s$/u.test(only!.text) }
        : null;
      return event;
    }).then((event) => event ?? null);
  }

  /** Selects the text of the caret's file that the pages show. */
  selectAll(): Promise<void> {
    return this.run(async () => {
      await this.endComposition();
      await this.fresh();
      const path = this.focus?.path ?? this.left;
      if (!path) return;
      await this.fetch({ range: { path, start: 0, end: 0xffff_ffff } });
      const map = this.map;
      let low = Infinity;
      let high = -Infinity;
      map.stops.forEach((s, i) => {
        if (map.paths[s.file] !== path) return;
        // Through the edits the pages do not show yet, while their layout fails.
        const o = this.stale ? this.current(map, this.mapSeq, i) : s.offset;
        low = Math.min(low, o);
        high = Math.max(high, o);
      });
      if (low > high) return;
      this.anchor = { path, offset: low };
      this.focus = { path, offset: high };
      this.typing = null;
      this.emit({ kind: "selection" });
    }).then(() => undefined);
  }

  /** Applies an editing event to the texts, the caret and the composition. */
  private apply(event: EditEvent, caret: "map" | "end" = "map", foreign = false, history = false): void {
    const path = event.path;
    if (event.changes.length > 0) {
      this.hint = null;
      // A new edit of a file ends the links of its earlier changes: its
      // history no longer holds their steps on top.
      if (!history) this.linked = this.linked.filter((l) => !l.revisions.has(path));
      // An edit (not an undo or redo) clears the buffer's redo stack; one
      // from elsewhere may be an undo or redo, which the state tells.
      if (!history && this.cancelled?.path === path && (!foreign || event.state.redoLabel === null)) {
        this.cancelled = null;
      }
    }
    let text = this.texts.get(path) ?? "";
    for (const change of event.changes) {
      text = applyReplacements(text, change);
      this.edits.push({ path, change });
      // Edits the pages shown already show are dropped, a batch at a time.
      if (this.edits.length > 4096 && this.layoutSeq - this.editsDropped >= 1024) {
        this.edits.splice(0, 1024);
        this.editsDropped += 1024;
      }
      const through = (p: Position | null) => (p && p.path === path ? { path, offset: mapOffset(p.offset, change) } : p);
      this.focus = through(this.focus);
      this.anchor = through(this.anchor);
      const comp = this.composition;
      if (comp && comp.path === path) {
        // The session's own edits of the composition widen it; another
        // view's text written at its edges stays outside it.
        comp.start = mapOffset(comp.start, change, foreign ? "after" : "before");
        comp.end = Math.max(comp.start, mapOffset(comp.end, change, foreign ? "before" : "after"));
      }
    }
    if (caret === "end") {
      const last = event.changes[event.changes.length - 1];
      const end = last ? endOfEdit(last) : null;
      if (end !== null) {
        this.focus = { path, offset: end };
        this.anchor = { ...this.focus };
        this.jumped = true;
      }
    }
    this.texts.set(path, text);
    this.states.set(path, event.state);
    if (event.changes.length > 0) {
      this.stale = true;
      this.failed = false;
    }
    // The page the core's fast path set for the edit, shown with its caret
    // stops until the full layout, which waits for a pause in typing. An
    // edit without one is laid out at once.
    let fast = false;
    if (event.page && event.page.index < this.lists.length) {
      const message = decode(event.page.list);
      if (message.kind === "list") {
        const lists = this.lists.slice();
        lists[event.page.index] = message.list;
        this.setLists(lists);
        this.quietUntil = performance.now() + this.reflowPause;
        // Its caret stops are asked for once the page is drawn.
        this.caretWanted = { index: event.page.index, seq: this.edits.length + this.editsDropped };
        this.typed = { ...this.caretWanted, map: null };
        fast = true;
      }
    }
    if (!fast && event.changes.length > 0) {
      this.caretWanted = null;
      this.quietUntil = 0;
      if (this.reflowTimer !== null) clearTimeout(this.reflowTimer);
      this.reflowTimer = null;
    }
    this.emit({ kind: "text", event });
    this.emit({ kind: "selection" });
  }

  private nextGroup(): number {
    // Any other step ends a source view's run of typing.
    this.sourceTyping = null;
    return ++this.group;
  }

  /** Makes a transaction on the caret's file. */
  private async transact(label: string, ops: Op[], group: number | null): Promise<EditEvent> {
    const path = this.focus!.path;
    const event = await this.core.transact(path, label, ops, group);
    this.apply(event);
    return event;
  }

  /** Types text at the caret, which ends after it. */
  private async write(label: string, text: string, group: number | null): Promise<EditEvent> {
    const at = this.focus!.offset;
    const event = await this.transact(label, [{ op: "insertText", at, text }], group);
    this.afterTyped(event, at);
    return event;
  }

  /** Whether the caret stands on a blank line that an empty line comes before, as Enter at a paragraph's end leaves it. */
  private onEmptyLine(): boolean {
    const { path, offset } = this.focus!;
    const text = this.texts.get(path) ?? "";
    const at = utf16At(text, offset);
    return /\n[ \t]*\r?\n[ \t]*$/u.test(text.slice(0, at)) && /^[ \t]*(\r?\n|$)/u.test(text.slice(at));
  }

  /**
   * Splits the block at the caret, which goes to the new one: also from the
   * end of inline raw text, where the core splits behind the closing mark.
   */
  private async split(group: number | null): Promise<EditEvent> {
    const at = this.focus!.offset;
    const event = await this.transact(LABELS.split, [{ op: "splitBlock", at }], group);
    const end = endOfEdit(event.changes.at(-1) ?? []);
    if (this.focus!.offset === at && end !== null && end > at) {
      this.focus = { path: this.focus!.path, offset: end };
      this.anchor = { ...this.focus };
      this.emit({ kind: "selection" });
    }
    return event;
  }

  /**
   * Writes the lines after the first of text of several, each in a block of
   * its own. Blank lines between two others make one break, as they do in the
   * source, where a split for each would leave empty items in a list; only a
   * block of raw text, in which a split is a line break alone, keeps them.
   * `made` is told after each edit; the last is answered.
   */
  private async furtherLines(lines: readonly string[], label: string, group: number, made: () => void): Promise<EditEvent | null> {
    let event: EditEvent | null = null;
    // Whether the block just begun is still to take its line.
    let begun = false;
    let raw = false;
    for (const [i, line] of lines.entries()) {
      if (!begun || raw) {
        event = await this.split(group);
        made();
        raw = /^\n[ \t]*$/u.test((event.changes.at(-1) ?? []).map((e) => e.text).join(""));
      }
      begun = i + 1 < lines.length && line.trim() === "";
      if (begun && !raw) continue;
      const { path, offset } = this.focus!;
      const part = i + 1 < lines.length ? this.lineBefore(line, path, offset) : line;
      if (part !== "") {
        event = await this.write(label, part, group);
        made();
      }
    }
    return event;
  }

  /**
   * Puts the caret after the text an edit typed, where it is not there yet:
   * the core puts a letter typed right before bold or italic text inside it
   * (`*strong*`). After a letter typed right behind such text the caret
   * stays outside, so that the next word is as the text around. `at` is
   * where the text was asked for, before the edit.
   */
  private afterTyped(event: EditEvent, at: number): void {
    const end = insertedAt(event.changes, at)?.end ?? null;
    if (end === null || end <= this.focus!.offset) return;
    this.focus = { path: this.focus!.path, offset: end };
    this.anchor = { ...this.focus };
    this.emit({ kind: "selection" });
  }

  /**
   * A line of text that a new block follows, typed before `at`: right
   * before bold or italic text with a space, which the split takes away,
   * so that it stays outside that text, which the split would cut.
   */
  private lineBefore(line: string, path: string, at: number): string {
    const text = this.texts.get(path) ?? "";
    return line !== "" && /[*_]/u.test(text.charAt(utf16At(text, at))) ? `${line} ` : line;
  }

  /**
   * Moves the caret behind the delimiters that close bold, italic or linked
   * text right after it, where a new block can start.
   */
  private pastDelimiters(): void {
    const { path, offset } = this.focus!;
    const text = this.texts.get(path) ?? "";
    const at = utf16At(text, offset);
    this.focus = { path, offset: offset + byteLength(closers(text, at)) };
    this.anchor = { ...this.focus };
  }

  /** Deletes text in the caret's file, the caret going where it started; both ends stay where the core refuses it. */
  private async remove(path: string, start: number, end: number, group: number, label: string = LABELS.delete): Promise<void> {
    const { focus, anchor } = this;
    this.focus = { path, offset: start };
    this.anchor = { ...this.focus };
    try {
      await this.transact(label, [{ op: "replaceText", range: { start, end }, text: "" }], group);
    } catch (error) {
      this.focus = focus;
      this.anchor = anchor;
      throw error;
    }
  }

  /**
   * Puts `text` in place of the selection, or deletes it with none, in
   * `group`; whether there was one. The core takes a selection within one
   * block, across the edges of bold, italic and linked text, and of what is
   * no text only what the pages show whole, `objects` saying whether it may
   * go. Where it keeps the selection, both its ends stay, and `Refused` is
   * thrown, or the core's refusal of the text.
   */
  private async replaceSelection(text: string, group: number, label: string, verb: "delete" | "cut" | "replace" | "paste",
    objects = verb !== "cut"): Promise<boolean> {
    if (!this.range()) return false;
    await this.fresh();
    const range = this.range();
    if (!range) return false;
    const { path, start, end } = range;
    const { focus, anchor } = this;
    const bytes = { start, end };
    // While the pages cannot be laid out, they do not tell what they show.
    const shown = this.stale ? {} : { shown: this.map.shownIn(path, start, end) };
    const ops: Op[] = [{ op: "replaceSelection", range: bytes, text, objects, ...shown }];
    // Then whatever lies on one line of source may go, so that the text
    // that broke the build can be taken out.
    if (this.stale && this.deletable(path, start, end)) ops.push({ op: "replaceText", range: bytes, text });
    for (const [i, op] of ops.entries()) {
      this.focus = { path, offset: start };
      this.anchor = { ...this.focus };
      let event: EditEvent;
      try {
        event = await this.transact(label, [op], group);
      } catch (error) {
        this.focus = focus;
        this.anchor = anchor;
        const message = error instanceof Error ? error.message : String(error);
        const why = BLOCKS.test(message) ? "Blocks" as const : HELD.test(message) ? "Held" as const : null;
        if (i + 1 < ops.length && (why || refusesText(error))) continue;
        if (why) throw new Refused(`${verb}${why}`);
        // Of text that goes nowhere, only the selection can be at fault.
        if (text === "" && refusesText(error)) throw new Refused(`${verb}Held`);
        throw error;
      }
      const typed = text === "" ? null : replacedEnd(event.changes, start);
      if (typed !== null) {
        this.focus = { path, offset: typed };
        this.anchor = { ...this.focus };
        this.emit({ kind: "selection" });
      }
      break;
    }
    return true;
  }

  /**
   * Types text at the caret, in place of the selection: plain text,
   * escaped where markup would read it, a line break splitting the block.
   * Letters typed one after another make one undo step per word. Resolves
   * with whether it was made.
   */
  insertText(text: string, label: string = LABELS.type): Promise<boolean> {
    const why = label === LABELS.paste ? "paste" : label === LABELS.split ? "split" : "type";
    return this.told(why, () => this.taken(() => this.typeText(text, label)));
  }

  /**
   * Moves a caret that stands where the pages show no text to the stop it
   * is drawn at: undo and redo leave it where they changed the source, in
   * a formula or a call's fields, where no text can be typed. Whether it
   * moved.
   */
  private async toDrawn(): Promise<boolean> {
    await this.fresh();
    const focus = this.focus;
    const on = this.stale || this.range() ? null : this.stop();
    const path = on === null ? null : this.map.path(on);
    if (!focus || on === null || path === null) return false;
    const offset = this.map.stops[on]!.offset;
    if (path === focus.path && offset === focus.offset) return false;
    this.focus = { path, offset };
    this.anchor = { ...this.focus };
    return true;
  }

  /** `insertText`, run in the queue. */
  private async typeText(text: string, label: string): Promise<boolean> {
    if (text === "") return true;
    if (!this.focus) return false;
    await this.endComposition();
    if (/[\r\n]/u.test(text) && await this.inPipeRow()) {
      // A pipe row is one line of the source: Enter goes to the cell
      // below, and text of several lines comes in on one.
      if (label === LABELS.split) {
        await this.cellBelow();
        return true;
      }
      text = oneLine(text);
      if (text === "") return true;
    }
    const space = /^\s/u.test(text);
    let group: number;
    if (label === LABELS.type && this.typing && !(space && !this.typing.lastSpace) && !this.range()) {
      group = this.typing.group;
    } else {
      group = this.nextGroup();
    }
    const parts = text.split(/\r\n|\r|\n/u);
    const range = this.range();
    const whole = range ? this.texts.get(range.path) ?? "" : "";
    // The first line takes the selection's place, in one edit of the core's.
    let written = false;
    const deleted = await this.replaceSelection(parts[0]!, group, label, label === LABELS.paste ? "paste" : "replace");
    if (deleted) {
      written = parts[0] !== "";
      parts[0] = "";
      if (parts.length === 1) {
        this.typing = label === LABELS.type ? { group, lastSpace: /\s$/u.test(text) } : null;
        return true;
      }
      this.pastDelimiters();
    }
    let at = this.focus.offset;
    const write = async () => {
      const { path, offset } = this.focus!;
      const first = parts.length > 1 ? this.lineBefore(parts[0]!, path, offset) : parts[0]!;
      if (first !== "") {
        await this.write(label, first, group);
        written = true;
      }
      await this.furtherLines(parts.slice(1), label, group, () => { written = true; });
    };
    try {
      const { path } = this.focus;
      try {
        await write();
      } catch (error) {
        // Refused where the caret is, though it is drawn elsewhere: the
        // text goes in where the caret is seen.
        const first = !written && this.focus.path === path && this.focus.offset === at;
        // Spaces on the empty line of a paragraph just begun are none yet: the
        // caret stays there for its first word.
        if (refusesText(error) && first && !deleted && text.trim() === "" && this.onEmptyLine()) return true;
        if (!refusesText(error) || deleted || !first || !(await this.toDrawn())) throw error;
        at = this.focus.offset;
        await write();
      }
    } catch (error) {
      // The core refused the text where the caret is (not in markup): a
      // selection deleted for it is written back where it was, if nothing
      // typed went in before the refusal.
      if (deleted && !written && this.focus.offset === at) {
        // The markup beside it may have been written otherwise, so all that
        // changed goes back.
        const { path } = this.focus;
        const back = difference(this.texts.get(path) ?? "", whole);
        this.apply(await this.core.transact(path, label,
          [{ op: "editSource", range: { start: back.start, end: back.end }, text: back.text }], group));
        this.focus = { path, offset: range!.start };
        this.anchor = { path, offset: range!.end };
      }
      this.typing = null;
      throw written && refusesText(error) ? new Partly(REFUSALS.part) : error;
    }
    this.typing = label === LABELS.type && parts.length === 1 ? { group, lastSpace: /\s$/u.test(text) } : null;
    return true;
  }

  /**
   * Types `text` over the selection as it stands once the calls before are
   * made, or at the caret where there is none. A selection the core keeps
   * is not typed beside: it stays, so that the rest of a word typed over it
   * is refused too.
   */
  typeOverSelection(text: string): Promise<boolean> {
    return this.told("type", async () => {
      await this.endComposition();
      return await this.taken(() => this.typeText(text, LABELS.type));
    });
  }

  /**
   * Replaces UTF-16 offsets `start` to `end` of `against`, the text of
   * `path` as an input method saw it, with `text`, once the calls before
   * it are made. Where those calls left another text (the core wrote an
   * edit otherwise than typed, as an escape), the range is moved through
   * the difference when it lies wholly before or after it; a range that
   * the difference touches is not replaced. Answers whether it was made.
   */
  replaceAgainst(path: string, against: string, start: number, end: number, text: string): Promise<boolean> {
    return this.told("replace", () => this.taken(async () => {
      await this.endComposition();
      const now = this.texts.get(path);
      if (now === undefined) return false;
      // A click made before took the caret away: the range is of a selection
      // that is no more.
      if (this.focus === null && this.left !== null) return false;
      if (now !== against) {
        let p = 0;
        const max = Math.min(now.length, against.length);
        while (p < max && now.charCodeAt(p) === against.charCodeAt(p)) p++;
        let q = 0;
        while (q < max - p && now.charCodeAt(now.length - 1 - q) === against.charCodeAt(against.length - 1 - q)) q++;
        if (end <= p) {
          // Before the difference: the same offsets.
        } else if (start >= against.length - q) {
          start += now.length - against.length;
          end += now.length - against.length;
        } else return false;
      }
      this.focus = { path, offset: byteAt(now, start) };
      this.anchor = { path, offset: byteAt(now, end) };
      this.typing = null;
      try {
        if (text === "") return await this.replaceSelection("", this.nextGroup(), LABELS.delete, "delete");
        return await this.typeText(text, LABELS.type);
      } catch (error) {
        // The range was the input method's, not a selection to keep.
        if (error instanceof Refused) this.anchor = { ...this.focus };
        throw error;
      }
    }));
  }

  /**
   * Splits the block at the caret, as Enter does. In a cell of a table's
   * pipe row the caret goes to the end of the cell below instead, and in
   * the last row it stays.
   */
  splitBlock(): Promise<boolean> {
    return this.insertText("\n", LABELS.split);
  }

  /**
   * Toggles strong (Ctrl+B) or emphasised (Ctrl+I) text over the
   * selection, or the word at the caret (SPEC §12.4, "Editing objects"):
   * the core writes `*..*` or `_.._`, takes them off, or splits them
   * around the selection. The selection stays on the same text. Resolves
   * with whether the core made it; where it refused (a selection across
   * blocks, nothing to style), nothing changes and `onRefused` is told.
   */
  toggleEmphasis(style: EmphasisStyle): Promise<boolean> {
    return this.structural(LABELS[style], (start, end) => [{ op: "toggleEmphasis", range: { start, end }, style }]);
  }

  /**
   * Makes the block at the caret a paragraph, a heading of `level` (from 1)
   * or a list or enum item, as a toolbar's block menu or Ctrl+Shift+digit
   * does. Resolves with whether the core made it.
   */
  setBlockKind(kind: BlockKind, level = 1): Promise<boolean> {
    return this.structural(LABELS.block, (start) => [
      kind === "heading" ? { op: "setBlockKind", at: start, kind, level } : { op: "setBlockKind", at: start, kind },
    ]);
  }

  /**
   * Nests the list item at the caret under the item before it (Tab), or
   * lifts it out of the item around it (Shift+Tab). Resolves with whether
   * the core made it.
   */
  indentItem(outdent = false): Promise<boolean> {
    return this.structural(outdent ? LABELS.outdent : LABELS.indent, (start) => [{ op: "indentItem", at: start, outdent }]);
  }

  /**
   * Inserts an empty row in the table whose row holds the caret, above it
   * or below it, written in the table's columns. Resolves with whether the
   * core made it: a row a loop writes, or the header's rule, is refused.
   */
  insertRow(below = true): Promise<boolean> {
    return this.structural(LABELS.insertRow, (start) => [{ op: "insertRow", at: start, below }]);
  }

  /** Deletes the table row that holds the caret. Resolves with whether the core made it. */
  deleteRow(): Promise<boolean> {
    return this.structural(LABELS.deleteRow, (start) => [{ op: "deleteRow", at: start }]);
  }

  /**
   * Inserts an empty column beside the cell that holds the caret, on its
   * right or its left, in every row of the table and in its
   * `column-tracks`. Resolves with whether the core made it: a table with
   * merged cells or rows that differ in length is refused.
   */
  insertColumn(right = true): Promise<boolean> {
    return this.structural(LABELS.insertColumn, (start) => [{ op: "insertColumn", at: start, right }]);
  }

  /** Deletes the table column of the cell that holds the caret. Resolves with whether the core made it. */
  deleteColumn(): Promise<boolean> {
    return this.structural(LABELS.deleteColumn, (start) => [{ op: "deleteColumn", at: start }]);
  }

  /**
   * Merges the table cells from the one at the selection's start to the
   * one at its end, and the cells between them, into one that spans them,
   * holding their text. Resolves with whether the core made it.
   */
  mergeCells(): Promise<boolean> {
    return this.structural(LABELS.mergeCells, (start, end) => [{ op: "mergeCells", range: { start, end } }]);
  }

  /** Splits the merged table cell at the caret into a cell for each place it spans. Resolves with whether the core made it. */
  splitCell(): Promise<boolean> {
    return this.structural(LABELS.splitCell, (start) => [{ op: "splitCell", at: start }]);
  }

  /**
   * Whether the caret stands on a list or enum item's first line of
   * source, where Tab nests the item rather than moving the focus on: not
   * in a cell of a table that the item's line holds.
   */
  inListItem(): boolean {
    const focus = this.focus;
    const text = focus && this.texts.get(focus.path);
    if (!focus || text === undefined || text === null) return false;
    const before = sliceBytes(text, 0, focus.offset);
    const start = before.lastIndexOf("\n") + 1;
    const rest = text.slice(start);
    const end = rest.indexOf("\n");
    if (!itemLine(end < 0 ? rest : rest.slice(0, end))) return false;
    const { path } = focus;
    const cell = this.map.cellAt(path, this.back(path, focus.offset, this.mapSeq));
    return cell === null || cell.start <= this.back(path, byteLength(before.slice(0, start)), this.mapSeq);
  }

  /**
   * Whether the caret stands in a table cell, where Tab goes to the next
   * cell rather than moving the focus on.
   */
  inCell(): boolean {
    const { focus } = this;
    if (!focus) return false;
    if (this.map.cellAt(focus.path, this.back(focus.path, focus.offset, this.mapSeq))) return true;
    // In a table's row that the pages do not show yet.
    if (this.mapSeq === this.edits.length + this.editsDropped) return false;
    const text = this.texts.get(focus.path) ?? "";
    return /^[ \t]*\|/u.test(text.slice(utf16At(text, this.lineStart(focus))));
  }

  /**
   * The cells of `from`'s table after it, or with `back` before it, with the
   * caret maps of the pages that the nearest of them may stand on.
   */
  private async cellsBeside(path: string, from: CellPlace, back: boolean): Promise<CellPlace[]> {
    // The cell itself may run over pages that are not on hand.
    if (!this.stale) await this.fetch({ range: { path, start: from.start, end: from.end } });
    const edge = (cells: CellPlace[]) => (back
      ? Math.min(...cells.map((c) => c.page)) : Math.max(...cells.map((c) => c.page)));
    let page = edge([from, ...this.map.table(from).filter((c) => c.start === from.start)]);
    for (;;) {
      // The next page the table is on, past one that a long cell fills.
      await this.neighbours(page);
      const cells = this.map.cellsBeside(from, back);
      const beside = this.map.table(from).filter((c) => (back ? c.page < page : c.page > page));
      if (beside.length === 0 || cells.some((c) => c.page === page)) return cells;
      page = back ? Math.max(...beside.map((c) => c.page)) : Math.min(...beside.map((c) => c.page));
    }
  }

  /**
   * Moves the caret to the end of the next table cell in the order the
   * table is written (Tab), or with `back` of the one before (Shift+Tab).
   * In the last cell, or the first, the caret stays.
   */
  moveCell(back = false): Promise<void> {
    return this.run(async () => {
      await this.endComposition();
      await this.fresh();
      const focus = this.focus;
      if (!focus) return;
      const { path } = focus;
      const at = this.back(path, focus.offset, this.mapSeq);
      for (let from = this.map.cellAt(path, at); from; from = this.map.cellAround(from)) {
        for (const cell of await this.cellsBeside(path, from, back)) {
          // A cell may go on over pages that are not on hand.
          if (!this.stale) await this.fetch({ range: { path, start: cell.start, end: cell.end } });
          const here = this.stop();
          const stop = here === null ? null : this.map.lastIn(cell, here);
          // Past a cell that takes no caret.
          if (stop === null) continue;
          await this.placeEnd(stop, false);
          return;
        }
      }
    }).then(() => undefined);
  }

  /**
   * Whether the caret stands in a cell of a table's pipe row, which is one
   * line of the source: not in a `#cell[..]`, nor in brackets in the cell,
   * where a paragraph can start.
   */
  private async inPipeRow(): Promise<boolean> {
    return this.focus !== null && this.inCell() && this.pipeRowAt(this.focus.path, this.focus.offset);
  }

  /** Whether byte `at` of a file stands in a cell of a pipe row, as `inPipeRow` says of the caret. */
  private async pipeRowAt(path: string, at: number): Promise<boolean> {
    // The core is asked for a split in a step whose last operation it always
    // refuses, so that nothing is changed: it says why it refused the first.
    const ops: Op[] = [{ op: "splitBlock", at }, { op: "insertText", at: 0, text: "\n" }];
    try {
      await this.core.transact(path, LABELS.split, ops, null);
      return false;
    } catch (error) {
      return /in a pipe row of a table/u.test(error instanceof Error ? error.message : String(error));
    }
  }

  /**
   * Moves the caret to the end of the cell below its own in the table, the
   * nearest under its left edge that takes a caret (Enter in a pipe row),
   * on its page or a later one. In the last row it stays.
   */
  private async cellBelow(): Promise<void> {
    await this.fresh();
    this.typing = null;
    const { path, offset } = this.focus!;
    const from = this.map.cellAt(path, this.back(path, offset, this.mapSeq));
    if (!from) return;
    if (!this.map.takesCaret(from)) {
      const stop = await this.rowBelow(path, from);
      if (stop !== null) await this.placeEnd(stop, false);
      return;
    }
    let page: number | null = null;
    for (;;) {
      const here = this.stop();
      if (here === null) return;
      page ??= this.map.stops[here]!.page;
      const stop = this.map.under(here, from, page);
      if (stop !== null) {
        await this.placeEnd(stop, false);
        return;
      }
      // The next page the table is on.
      await this.neighbours(page);
      const on = page;
      const after = this.map.table(from).filter((c) => c.page > on).map((c) => c.page);
      if (after.length === 0) return;
      page = Math.min(...after);
    }
  }

  /**
   * The last stop of the cell as far along the next row written below
   * `cell`'s as `cell` is along its own, which holds no stop to be placed on
   * the page by (one of only a drawing), or null. The rows a loop makes are written
   * once, and count as one.
   */
  private async rowBelow(path: string, cell: CellPlace): Promise<number | null> {
    const later = await this.cellsBeside(path, cell, false);
    const here = this.stop();
    if (here === null) return null;
    const text = this.texts.get(path) ?? "";
    const line = (c: CellPlace) => text.lastIndexOf("\n", utf16At(text, c.start) - 1);
    const own = line(cell);
    const before = new Set(this.map.cellsBeside(cell, true).filter((c) => line(c) === own).map((c) => c.start)).size;
    const rows = new Map<number, Map<number, CellPlace>>();
    for (const c of later) {
      const at = line(c);
      if (at === own) continue;
      const row = rows.get(at) ?? new Map<number, CellPlace>();
      rows.set(at, row.set(c.start, c));
    }
    for (const row of rows.values()) {
      const cells = [...row.values()];
      const stop = this.map.lastIn(cells[Math.min(before, cells.length - 1)]!, here);
      if (stop !== null) return stop;
    }
    return null;
  }

  /**
   * A transaction of the core's operations on text structure, made on the
   * selection (`start` to `end`, or the caret at both) as an undo step of
   * its own. The selection keeps its text: its start moves past what is
   * written there, its end stays before it. A refusal is no error;
   * `onRefused` is told.
   */
  private structural(label: string, ops: (start: number, end: number) => Op[]): Promise<boolean> {
    const why = label === LABELS.strong || label === LABELS.emph ? "emphasis" : label === LABELS.block ? "block"
      : label === LABELS.indent ? "indent" : label === LABELS.outdent ? "outdent" : "table";
    return this.told(why, async () => {
      if (!this.focus) return false;
      await this.endComposition();
      this.typing = null;
      const path = this.focus.path;
      const anchor = this.anchor && this.anchor.path === path ? this.anchor : this.focus;
      const start = Math.min(anchor.offset, this.focus.offset);
      const end = Math.max(anchor.offset, this.focus.offset);
      const forward = this.focus.offset >= anchor.offset;
      let event: EditEvent;
      try {
        event = await this.core.transact(path, label, ops(start, end), this.nextGroup());
      } catch {
        return false;
      }
      let from = start;
      let to = end;
      for (const change of event.changes) {
        from = mapOffset(from, change, "after");
        to = Math.max(from, mapOffset(to, change, start === end ? "after" : "before"));
      }
      this.apply(event);
      if (start === end) {
        this.focus = { path, offset: from };
        this.anchor = { ...this.focus };
      } else {
        this.focus = { path, offset: forward ? to : from };
        this.anchor = { path, offset: forward ? from : to };
      }
      this.emit({ kind: "selection" });
      return true;
    });
  }

  /** Deletes the selection, or the character before the caret (Backspace). */
  deleteBackward(): Promise<boolean> {
    return this.deleteBy(false);
  }

  /** Deletes the selection, or the character after the caret (Delete). */
  deleteForward(): Promise<boolean> {
    return this.deleteBy(true);
  }

  /**
   * Deletes from the caret to the neighbouring stop: only text the pages
   * show as written and the spaces between lines, never markup, and not
   * across blocks, which joining blocks (a later operation) will do.
   * Resolves with false where it was refused, not at the file's ends,
   * where there is nothing to delete.
   */
  private deleteBy(forward: boolean): Promise<boolean> {
    return this.told("delete", () => this.taken(async () => {
      if (!this.focus) return true;
      await this.endComposition();
      this.typing = null;
      if (await this.replaceSelection("", this.nextGroup(), LABELS.delete, "delete")) return true;
      await this.fresh();
      const on = this.stop();
      if (on !== null) await this.neighbours(this.map.stops[on]!.page);
      const map = this.map;
      const path = this.focus.path;
      const text = this.texts.get(path) ?? "";
      const offset = this.focus.offset;
      if (this.stale) {
        // The pages are not of this text (its layout failed): the grapheme
        // beside the caret, on its line of source.
        const other = forward ? graphemeAfter(text, offset) : graphemeBefore(text, offset);
        if (other === null) return true;
        const start = Math.min(offset, other);
        const end = Math.max(offset, other);
        if (!this.deletable(path, start, end)) return false;
        // A row's pipes stay, the outer ones too: one of its sides is in a
        // cell. A pipe of a cell's text is escaped.
        if (/(?:^|[^\\])(?:\\\\)*\|$/u.test(sliceBytes(text, 0, end))
          && (await this.pipeRowAt(path, start) || await this.pipeRowAt(path, end))) return false;
        await this.remove(path, start, end, this.nextGroup());
        return true;
      }
      // From the caret's own stop to the neighbouring stop at another
      // offset; from a caret at no stop (in markup), the grapheme beside it.
      let other: number | null = null;
      let at = map.at(path, offset);
      // After spaces that end a line, Delete takes what stands before the
      // next stop, not one of the line breaks between two blocks.
      const here = this.stop();
      if (at === null && forward && here !== null && this.trailing(here) > 0) at = here;
      const from = at === null ? offset : map.stops[at]!.offset;
      while (at !== null) {
        at = forward ? map.next(at) : map.prev(at);
        if (at === null || map.path(at) !== path) {
          at = null;
          break;
        }
        if (map.stops[at]!.offset !== from) break;
      }
      if (at !== null) other = map.stops[at]!.offset;
      if (other === null || (forward ? other <= offset : other >= offset)) {
        other = forward ? graphemeAfter(text, offset) : graphemeBefore(text, offset);
      }
      if (other === null) return true;
      let start = Math.min(offset, other);
      let end = Math.max(offset, other);
      const blank = forward ? null : blankBefore(text, offset);
      if (blank !== null && !map.shows(path, text, start, end)) {
        // Nothing on the page stands for the space or the break typed first
        // in an empty body.
        start = offset - blank;
        end = offset;
      } else if (!map.shows(path, text, start, end)) {
        // Markup stands between the caret and the character beside it on
        // its line (the `*` of `*bold*`, the backtick of code): that
        // character goes, the markup stays.
        const here = this.stop();
        const line = here === null ? null : map.stops[here]!.line;
        const beside = map.beside(path, offset, line, forward);
        if (!beside) return false;
        // Only past delimiters of inline markup, not a formula, a call
        // or an image, whose far side the user does not mean.
        const between = forward ? sliceBytes(text, offset, beside.start) : sliceBytes(text, beside.end, offset);
        if (!/^[*_` \t]*$/u.test(between)) return false;
        ({ start, end } = beside);
      }
      await this.remove(path, start, end, this.nextGroup());
      return true;
    }));
  }

  /** Undoes the last step of the caret's file. */
  undo(): Promise<boolean> {
    return this.history("undo");
  }

  /** Redoes the last undone step of the caret's file. */
  redo(): Promise<boolean> {
    return this.history("redo");
  }

  private history(which: "undo" | "redo"): Promise<boolean> {
    return this.told(which, async () => {
      this.sourceTyping = null;
      const path = this.focus?.path ?? this.left;
      if (!path || this.composition) return true;
      this.typing = null;
      const c = this.cancelled?.path === path ? this.cancelled : null;
      if (which === "redo" && c && c.depth <= 1) return false;
      const link = this.linked.find((l) => l.undone === (which === "redo")
        && l.revisions.get(path) === this.states.get(path)?.revision);
      const event = await (which === "undo" ? this.core.undo(path) : this.core.redo(path));
      if (c && event.changes.length > 0) c.depth += which === "undo" ? 1 : -1;
      this.apply(event, "end", false, true);
      if (link && event.changes.length > 0) {
        // The other files' steps of the same change, where still their last.
        link.revisions.set(path, event.state.revision);
        for (const [other, revision] of link.revisions) {
          if (other === path || this.states.get(other)?.revision !== revision) continue;
          const made = await (which === "undo" ? this.core.undo(other) : this.core.redo(other));
          this.apply(made, "map", false, true);
          link.revisions.set(other, made.state.revision);
        }
        link.undone = which === "undo";
      }
      return event.changes.length > 0;
    });
  }

  /**
   * The selection as the pages show it once the calls before are made; with
   * `cut`, deleted too, as one undo step, unless it holds more than text:
   * then the answer is empty.
   */
  async copy(cut = false): Promise<string> {
    let text = "";
    await this.take(cut, (copied) => {
      if (!copied.whole) ({ text } = copied);
      return false;
    });
    return text;
  }

  /**
   * Gives `write` the selection once the calls before are made, to put it on
   * the clipboard, and with `cut` deletes it then, as one undo step.
   * Formulas, references and calls it holds are cut only where `write`
   * answers that it kept its markup too; where it fails, nothing is cut. A
   * selection that the core would keep is not given to a cut's `write`, so
   * that what the clipboard holds stays.
   */
  take(cut: boolean, write: (copied: Copied) => boolean | Promise<boolean>): Promise<void> {
    return this.run(async () => {
      if (cut) {
        await this.endComposition();
        this.typing = null;
      }
      await this.fresh();
      const text = this.shownText();
      if (text === "") return;
      const markup = await this.selectedMarkup();
      const why = cut ? await this.keptFromCut(markup !== null) : null;
      if (why) {
        this.refuse(why);
        return;
      }
      const whole = cut && markup !== null && await this.keptFromCut(false) !== null;
      const kept = await write({ text, markup, ...whole && { whole } });
      if (!cut) return;
      const gone = await this.taken(() => this.replaceSelection("", this.nextGroup(), LABELS.cut, "cut", kept));
      if (gone !== true) this.refuse(gone || "cut");
    }).then(() => undefined);
  }

  /**
   * Why the core would not cut the selection, `objects` saying whether
   * formulas, references and calls may go, or null where it would.
   */
  private async keptFromCut(objects: boolean): Promise<keyof typeof REFUSALS | null> {
    const range = this.range();
    if (!range) return null;
    const { path, start, end } = range;
    // While the pages cannot be laid out, they do not tell what they show,
    // and more may go (`replaceSelection`).
    if (this.stale && this.deletable(path, start, end)) return null;
    const shown = this.stale ? {} : { shown: this.map.shownIn(path, start, end) };
    // Asked by a step whose last operation it always refuses, as in `pipeRowAt`.
    const ops: Op[] = [
      { op: "replaceSelection", range: { start, end }, text: "", objects, ...shown },
      { op: "insertText", at: 0, text: "\n" },
    ];
    try {
      await this.core.transact(path, LABELS.cut, ops, null);
      return null;
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      if (BLOCKS.test(message)) return "cutBlocks";
      return HELD.test(message) || refusesText(error) ? "cutHeld" : null;
    }
  }

  /** The selection's markup, or null for plain text, and where the pages do not tell what they show. */
  private async selectedMarkup(): Promise<CopiedMarkup | null> {
    const range = this.range();
    if (!range || this.stale || !this.core.copyMarkup) return null;
    const { path, start, end } = range;
    try {
      return await this.core.copyMarkup(path, { start, end }, this.map.shownIn(path, start, end));
    } catch (error) {
      // The plain text is copied all the same.
      this.report(error);
      return null;
    }
  }

  /**
   * Pastes at the caret, or over the selection, as one undo step: `markup`,
   * a selection copied on the pages, or the function that answers it once
   * the calls before are made, so that its formatting is kept; the plain
   * `text` without it, and where the core cannot put it there, which may be
   * such a function too.
   */
  paste(text: string | (() => string), markup: CopiedMarkup | null | (() => CopiedMarkup | null) = null): Promise<boolean> {
    this.typing = null;
    return this.told("paste", () => this.taken(async () => {
      const copied = typeof markup === "function" ? markup() : markup;
      if (copied) {
        if (await this.putMarkup(copied)) return true;
        const { focus, anchor } = this;
        if (await this.toDrawn() && await this.putMarkup(copied)) return true;
        // The text goes where the caret was.
        this.focus = focus;
        this.anchor = anchor;
      }
      return await this.typeText(typeof text === "function" ? text() : text, LABELS.paste);
    }));
  }

  /** Puts copied markup in place of the selection or at the caret, which ends after it; whether the core took it. */
  private async putMarkup({ lines, names }: CopiedMarkup): Promise<boolean> {
    if (!this.focus) return false;
    await this.endComposition();
    await this.fresh();
    const { path, offset } = this.focus;
    const { start, end } = this.range() ?? { start: offset, end: offset };
    const shown = this.stale || start === end ? {} : { shown: this.map.shownIn(path, start, end) };
    const before = this.texts.get(path) ?? "";
    let event: EditEvent;
    try {
      event = await this.core.transact(path, LABELS.paste,
        [{ op: "insertMarkup", range: { start, end }, lines, names, ...shown }], this.nextGroup());
    } catch {
      // Pasted as plain text, which says why where that cannot go either.
      return false;
    }
    this.apply(event);
    const at = markupEnd(before, event.changes);
    if (at !== null) {
      this.focus = { path, offset: at };
      this.anchor = { ...this.focus };
      this.emit({ kind: "selection" });
    }
    return true;
  }

  // IME composition (SPEC §12.4): the provisional text is a transaction
  // of its own undo group, replaced as the composition changes, written
  // through `insertText` when it is committed, and undone when cancelled.

  /** Starts a composition at the caret, in place of the selection. */
  compositionStart(): Promise<void> {
    return this.run(async () => {
      if (!this.focus) return;
      // A composition left open (an input method that starts another
      // without ending the first) is committed as it stands.
      await this.endComposition();
      this.typing = null;
      // One the core keeps stays selected, and nothing is composed beside it.
      const taken = await this.taken(async () => {
        await this.replaceSelection("", this.nextGroup(), LABELS.delete, "replace");
      });
      if (taken !== true) {
        this.refuse(taken || "type");
        return;
      }
      const row = await this.inPipeRow();
      const { path, offset } = this.focus;
      this.composition = { path, start: offset, end: offset, group: this.nextGroup(), made: false, revision: null, row, aside: 0,
        shown: { text: "", source: "" } };
      this.emit({ kind: "selection" });
    }).then(() => undefined);
  }

  /** Shows `text` as the composition's provisional text. */
  compositionUpdate(text: string): Promise<void> {
    return this.run(async () => {
      const comp = this.composition;
      if (!comp) return;
      if (comp.row) text = oneLine(text);
      if (this.composed(comp) === text) return;
      const { start, end } = comp;
      this.focus = { path: comp.path, offset: end };
      this.anchor = { ...this.focus };
      const write = async (op: Op) => this.core.transact(comp.path, LABELS.type, [op], comp.group);
      // The first text goes in as typed text does, so that a letter beside
      // bold text does not undo it; where the core takes none, as it is.
      let typed: EditEvent | null = null;
      const at = start + comp.aside;
      if (start === end && text !== "") {
        typed = await write({ op: "insertText", at, text }).catch((error) => {
          if (refusesText(error)) return null;
          throw error;
        });
      }
      const event = typed ?? await write({ op: "editSource", range: { start, end }, text });
      comp.made = true;
      this.apply(event);
      comp.revision = event.state.revision;
      if (typed) {
        const put = insertedAt(typed.changes, at)!;
        comp.aside = put.aside;
        comp.start = put.start;
        comp.end = put.end;
      } else comp.end = start + byteLength(text);
      comp.shown = { text, source: sliceBytes(this.texts.get(comp.path) ?? "", comp.start, comp.end) };
      this.focus = { path: comp.path, offset: comp.end };
      this.anchor = { ...this.focus };
      this.emit({ kind: "selection" });
    }).then(() => undefined);
  }

  /** Ends the composition with `text`: written as typed text, one undo step with the composition. */
  compositionCommit(text: string): Promise<boolean> {
    return this.told("type", async () => {
      // With no caret, as after a click in a paper's answer space, no
      // composition was begun.
      if (!this.composition && !this.focus && text !== "") return false;
      return await this.taken(() => this.commit(text));
    });
  }

  /** A composition's provisional text as it was composed, or as the source has it where another edit changed it. */
  private composed(comp: Composition): string {
    const source = sliceBytes(this.texts.get(comp.path) ?? "", comp.start, comp.end);
    return source === comp.shown.source ? comp.shown.text : source;
  }

  /** Commits a composition left open with its provisional text, before another edit. */
  private async endComposition(): Promise<EditEvent | null> {
    const comp = this.composition;
    if (!comp) return null;
    try {
      return await this.commit(this.composed(comp));
    } finally {
      // Ended whether or not the core took its text.
      this.emit({ kind: "composition" });
    }
  }

  /** `compositionCommit`, run in the queue. */
  private async commit(text: string): Promise<EditEvent | null> {
    const comp = this.composition;
    if (!comp) return null;
    this.composition = null;
    if (comp.row) text = oneLine(text);
    // The provisional text goes, and the committed text is typed in its
    // place, a line break splitting the block, in the composition's group.
    const [head = "", ...rest] = text.split(/\r\n|\r|\n/u);
    // Where the caret stood: `at` without the provisional text, `caret` with it.
    const at = comp.start + comp.aside;
    const caret = comp.aside < 0 ? at : comp.end + comp.aside;
    const first = rest.length > 0 ? this.lineBefore(head, comp.path, caret) : head;
    const ops: Op[] = [];
    if (comp.end > comp.start) ops.push({ op: "editSource", range: { start: comp.start, end: comp.end }, text: "" });
    if (first !== "") ops.push({ op: "insertText", at, text: first });
    this.focus = { path: comp.path, offset: caret };
    this.anchor = { ...this.focus };
    let event: EditEvent | null = null;
    if (ops.length > 0) {
      try {
        event = await this.core.transact(comp.path, LABELS.type, ops, comp.group);
      } catch (error) {
        // The core refused the text there (not in markup): the provisional
        // text goes, so that nothing the input method had not committed stays.
        if (comp.end > comp.start) {
          this.apply(await this.core.transact(comp.path, LABELS.type,
            [{ op: "editSource", range: { start: comp.start, end: comp.end }, text: "" }], comp.group));
        }
        // The caret is drawn elsewhere, where text can go: typed there.
        this.focus = { path: comp.path, offset: at };
        this.anchor = { ...this.focus };
        if (text === "" || !refusesText(error) || !(await this.toDrawn())) throw error;
        await this.typeText(text, LABELS.type);
        return null;
      }
      this.apply(event);
      this.anchor = { ...this.focus };
      if (first !== "") this.afterTyped(event, at);
    }
    let written = first !== "";
    try {
      event = await this.furtherLines(rest, LABELS.type, comp.group, () => { written = true; }) ?? event;
    } catch (error) {
      throw written && refusesText(error) ? new Partly(REFUSALS.part) : error;
    }
    this.emit({ kind: "selection" });
    return event;
  }

  /**
   * Ends the composition without text: its provisional text is undone, and
   * whatever undo did not take back (the buffer was saved during it, so
   * its updates are more than one step) is deleted.
   */
  compositionCancel(): Promise<void> {
    return this.run(async () => {
      const comp = this.composition;
      if (!comp) return;
      try {
        await this.dropComposition(comp);
      } finally {
        // Closed whether or not the core took it back.
        this.composition = null;
      }
      this.focus = { path: comp.path, offset: comp.start + comp.aside };
      this.anchor = { ...this.focus };
      this.emit({ kind: "selection" });
    }).then(() => undefined);
  }

  /** Takes a composition's provisional text out of its buffer. */
  private async dropComposition(comp: Composition): Promise<void> {
    // Undone only while its step is the buffer's last; else (another
    // view edited since) its text is deleted instead.
    if (comp.made && comp.revision !== null && this.states.get(comp.path)?.revision === comp.revision) {
      const event = await this.core.undo(comp.path);
      this.apply(event, "map", false, true);
      this.cancelled = { path: comp.path, depth: 1 };
    }
    // What undo did not take back (`apply` moved the range through it).
    if (comp.made && comp.end > comp.start) {
      const left = await this.core.transact(comp.path, LABELS.type,
        [{ op: "editSource", range: { start: comp.start, end: comp.end }, text: "" }], comp.group);
      this.apply(left);
    }
  }

  /**
   * Takes an editing event of a buffer this session has open that came by
   * another route (another view's session on the same core, the source
   * pane, a reload from the host's store): its text, caret and pages
   * follow it. Events of the session's own calls must not be passed.
   */
  receive(event: EditEvent): Promise<void> {
    return this.run(async () => {
      if (!this.texts.has(event.path)) return;
      this.apply(event, "map", true);
    }).then(() => undefined);
  }

  /** Whether the pages shown are of the text as it stands. */
  get laidOut(): boolean {
    return !this.stale;
  }

  /**
   * Whether bytes `start` to `end` of `path` may be deleted: text the
   * pages show as written and the breaks inside a block; while the pages
   * cannot be laid out (`failed`), whatever lies on one line of source, so
   * that the text that broke the build can be taken out.
   */
  private deletable(path: string, start: number, end: number): boolean {
    const text = this.texts.get(path) ?? "";
    if (this.stale) return !sliceBytes(text, start, end).includes("\n");
    return this.map.shows(path, text, start, end);
  }

  /**
   * Lays the pages out again although no edit was made here: after the
   * host chose another build of an `addonCore` (its `Build` changed), or
   * changed what the core lays out by other means.
   */
  invalidate(): Promise<void> {
    return this.run(async () => {
      this.stale = true;
      this.failed = false;
      await this.relayout();
    }).then(() => undefined);
  }

  /** Relays out after edits once nothing else waits: for views that show the pages. */
  refresh(): Promise<void> {
    return this.run(async () => {
      if (this.queued <= 1) await this.fresh();
    }).then(() => undefined);
  }
}
