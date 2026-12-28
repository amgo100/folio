// The messages between Folio Studio's three processes (SPEC §12.4):
//
//   main → core   over the utility process's parent port: a project's files
//                 to open, the files that changed on disk, and a port to a
//                 window's renderer;
//   core → main   files to write (the main process holds the disk), and
//                 what happened to the project;
//   renderer ↔ core   calls of `StudioCore` over the port, through
//                 @folio/client's `serve` and `Connection` (`rpc.ts`).
//
// Types only: every process compiles them in.

/** A file of the project by its path in the project, `/` between parts. */
export interface ProjectFile {
  path: string;
  bytes: Uint8Array;
}

/**
 * A project template (`folio new`'s, #160): its name, what it makes and its
 * files, the manifest pinned to the addon's compiler.
 */
export interface Template {
  name: string;
  what: string;
  files: { path: string; text: string }[];
  /** The components its manifest declares (API 0.2.48, D-1602-1); none from an older addon. */
  declares?: string[];
}

/**
 * A first-party component a new project can declare beside its template's
 * (API 0.2.48, D-1602-1), with what it offers, by which the New Project
 * dialog describes it.
 */
export interface DeclarableComponent {
  name: string;
  version: string;
  elements: string[];
  properties: string[];
  constants: number;
}

/** What the main process tells the core process. */
export type MainMessage =
  /** Opens the project of a folder, from all of its files. */
  /** `held`: files on disk the read left out (too large, links out), which a new or renamed file must not replace. */
  | { type: "open"; name: string; files: ProjectFile[]; held?: string[] }
  /** Files that changed on disk: `bytes` null for a file that is gone. */
  | { type: "changed"; files: { path: string; bytes: Uint8Array | null }[] }
  /** A window's renderer: the message carries its port. */
  | { type: "renderer" }
  /**
   * A presentation window's channels (#154): the message carries its port
   * to the session controller and its port for glyphs. Each presentation
   * the main process starts has an id of its own; a new id ends the
   * presentation running.
   */
  | { type: "present"; id: number; role: "audience" | "presenter"; variant: string | null; start?: SlideStep | null }
  /** Presentation `id` ended: its windows closed. */
  | { type: "present-end"; id: number }
  /** A step on disk the core asked for (`create`, `rename`) is done: its error, or null. */
  | { type: "done"; id: number; error: string | null }
  /**
   * Write `id` of a file is on disk, or failed with `error`: what `changed`
   * says of the file from now on is no older. `changed`: it was not written
   * because the file no longer held what the write was to replace (`over`).
   */
  | { type: "wrote"; path: string; id: number; error: string | null; changed: boolean }
  /**
   * The session is about to end (#2033): saves every buffer with unsaved
   * changes, those named in `over` even where their file changed on disk, and
   * answers with `saved-all` once each is on disk or could not be saved.
   */
  | { type: "save-all"; id: number; over: string[] }
  /**
   * The files of template `name` for a new project in the folder
   * `project`, declaring the first-party `components` too (D-1602-1):
   * answered by `template-files` with the same id.
   */
  | { type: "template-files"; id: number; name: string; project: string; components: string[] };

/** Whether a file written reached the disk: why not, or null. */
export interface Saved { path: string; why: string | null }

/** A file whose unsaved changes a save left unsaved: it changed on disk under them, or could not be written. */
export interface Unsaved { path: string; reason: "changed" | "failed"; message: string }

/** What the core process tells the main process. */
export type CoreMessage =
  /** The core loaded the addon and waits for a project. */
  | { type: "ready"; api: string; compiler: string; commit: string | null; templates: Template[]; components?: DeclarableComponent[] }
  /** The files `template-files` asked for, or why there are none. */
  | { type: "template-files"; id: number; files: { path: string; text: string }[] | null; error: string | null }
  /** A project opened, or failed to. */
  | { type: "opened"; name: string; error: string | null }
  /**
   * A file to write to the project's folder, which a save made: answered by
   * `wrote` with the same id. With `over`, what an autosave last knew the
   * file to hold (null for no file), written only where it still does.
   */
  | { type: "write"; path: string; bytes: Uint8Array; id: number; over?: Uint8Array | null }
  /** The answer to `save-all`: what is still not saved. */
  | { type: "saved-all"; id: number; unsaved: Unsaved[] }
  /** A file to remove from the project's folder. */
  | { type: "remove"; path: string }
  /**
   * Steps on disk the core waits for (#1568), answered by `done` with the
   * same id: a new file, which must not replace one, a file moved to
   * another path in one step, and a build's output, written as a save is.
   */
  | { type: "create"; id: number; path: string; bytes: Uint8Array }
  | { type: "rename"; id: number; from: string; to: string }
  | { type: "export"; id: number; path: string; bytes: Uint8Array;
    /** The files builds of the project read, none of which an output replaces (#1826). */
    read: { path: string; kind: string }[] }
  /** A presentation ended in the core (another project opened, or its session failed): its windows close. */
  | { type: "presentation-ended"; id: number };

/** A project as the core describes it to a renderer. */
export interface ProjectInfo {
  /** The folder's name; empty before a project is opened. */
  name: string;
  /** Why the project did not open, or null. */
  error: string | null;
  /** The source the manifest names as its entry, which a window edits first. */
  entry: string | null;
  /** The compiler inside the addon. */
  compiler: string;
  /** The host API version of the addon. */
  api: string;
  /** The revision of the project: it goes up with every change. */
  revision: number;
  /** Which project this is: it goes up each time one is opened. */
  epoch: number;
  /**
   * The compiler version the project pins and the addon's, which builds
   * it; null before a project is open. `movable` where the pin is an
   * older pre-release, which can move to the addon's (D-2029-1).
   */
  pin: { pinned: string; compiler: string; matches: boolean; movable?: boolean } | null;
}

/** The editing event of a transaction, undo, redo or reload (`folio-node`'s `Editor`). */
export interface EditEvent {
  path: string;
  changes: { start: number; end: number; text: string }[][];
  state: { revision: number; modified: boolean; undoLabel: string | null; redoLabel: string | null };
  /**
   * The page the typing fast path set again for the edit (#147), for the
   * window that made it only: its index and display list.
   */
  page?: { index: number; list: Uint8Array };
}

/**
 * What happened to a buffer that a window did not do itself: another
 * window's edit, a reload of a file changed on disk, a conflict (the file
 * changed on disk under unsaved edits, which the buffer keeps), a file
 * removed from disk under its buffer, a save (any window's or an
 * autosave), or a save that did not reach the disk (`unsaved`). Besides
 * buffers, a change of the manifest or of which files the project has.
 */
export interface BufferChange {
  revision: number;
  /**
   * `settings`: `folio.toml` changed (#160), so builds may have come or
   * gone. `files`: files came or went (#1859), open in a buffer or not; its
   * path is empty, and the window that did it hears of it too.
   */
  kind: "edit" | "reload" | "conflict" | "removed" | "saved" | "unsaved" | "settings" | "files";
  path: string;
  event: EditEvent | null;
}

/** What changed since a revision, for one window. */
export interface Changes {
  revision: number;
  epoch: number;
  changes: BufferChange[];
  /** Whether changes were dropped before the window asked: it opens its buffers again. */
  lost: boolean;
}

/**
 * Where a presentation starts (#1571): a slide counted from 0, its step
 * counted from 1 and, on a slide longer than its page, the page of the step
 * counted from 0.
 */
export interface SlideStep { slide: number; step: number; part?: number }

/**
 * Where a window asks a presentation to start, as the main process takes
 * it from the window: a slide counted from 0, its step from 1 and the page
 * of the step from 0, or null for the first slide (#1571).
 */
export function slideStep(start: unknown): SlideStep | null {
  if (typeof start !== "object" || start === null) return null;
  const { slide, step, part = 0 } = start as { slide?: unknown; step?: unknown; part?: unknown };
  const whole = (n: unknown): n is number => typeof n === "number" && Number.isSafeInteger(n) && n >= 0;
  return whole(slide) && whole(step) && step >= 1 && whole(part)
    ? { slide, step, part } : null;
}
