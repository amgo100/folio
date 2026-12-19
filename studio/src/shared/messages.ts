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

/** What the main process tells the core process. */
export type MainMessage =
  /** Opens the project of a folder, from all of its files. */
  | { type: "open"; name: string; files: ProjectFile[] }
  /** Files that changed on disk: `bytes` null for a file that is gone. */
  | { type: "changed"; files: { path: string; bytes: Uint8Array | null }[] }
  /** A window's renderer: the message carries its port. */
  | { type: "renderer" };

/** What the core process tells the main process. */
export type CoreMessage =
  /** The core loaded the addon and waits for a project. */
  | { type: "ready"; api: string; compiler: string }
  /** A project opened, or failed to. */
  | { type: "opened"; name: string; error: string | null }
  /** A file to write to the project's folder, which a save made. */
  | { type: "write"; path: string; bytes: Uint8Array }
  /** A file to remove from the project's folder. */
  | { type: "remove"; path: string };

/** A project as the core describes it to a renderer. */
export interface ProjectInfo {
  /** The folder's name; empty before a project is opened. */
  name: string;
  /** Why the project did not open, or null. */
  error: string | null;
  /** The variants whose pages a renderer can show: those built for PDF, else all; `[null]` without variants. */
  variants: (string | null)[];
  /** The compiler inside the addon. */
  compiler: string;
  /** The host API version of the addon. */
  api: string;
  /** The revision of the project: it goes up with every change. */
  revision: number;
}

/** A page of a document. */
export interface PageInfo {
  /** Its size in points. */
  width: number;
  height: number;
  /** A hash of its display list, 16 hexadecimal digits: a page whose hash changed is drawn again. */
  hash: string;
}

/** A variant's pages at a revision of the project. */
export interface DocumentInfo {
  revision: number;
  variant: string | null;
  pages: PageInfo[];
  hasErrors: boolean;
  /** The diagnostics as a JSON array (`docs/diagnostics-json.md`). */
  diagnostics: string;
  /** How long the core took to lay the pages out, in ms. */
  elapsed: number;
  /** A fingerprint of the fonts the pages' font ids name. */
  fonts: string;
}

/** A page's display list in the wire format of SPEC §12.2. */
export interface PageList {
  width: number;
  height: number;
  list: Uint8Array;
}

/** The editing event of a transaction, undo or redo (`folio-node`'s `Editor`). */
export interface EditEvent {
  path: string;
  changes: { start: number; end: number; text: string }[][];
  state: { revision: number; modified: boolean; undoLabel: string | null; redoLabel: string | null };
}
