// The project's files as the window shows them: the navigator's Files tab
// (#1568) and the data files the inspector offers (#160), read again as
// files come and go.

import { isDataFile } from "@folio/panels";

import type { AskDialog } from "./ask.ts";
import { element } from "./dom.ts";
import { FilesView } from "./files.ts";
import type { Frame } from "./frame.ts";
import type { WindowHost } from "./host.ts";

/** What the files see of the window. */
export interface FilesHost extends WindowHost {
  readonly frame: Frame;
  readonly askDialog: AskDialog;
  /** Says a finished step's status later, unless a newer message came since this call (#1930). */
  statusLater(): (text: string) => void;
  /** Shows a file in the source pane. */
  openSource(path: string): Promise<void>;
  /** Brings an image or a data file into the project. */
  importFile(kind: "image" | "data"): Promise<void>;
  /** A file was renamed or deleted. */
  gone(path: string): void;
}

/** The project's list of files. */
export class ProjectFiles {
  /** The navigator's Files tab. */
  readonly view: FilesView;
  /** Files this window is renaming or deleting, whose removal it reports itself. */
  private readonly moving = new Set<string>();
  /** Whether the list is being asked for, and whether to ask again then. */
  private reading: "idle" | "asking" | "again" = "idle";
  private readonly host: FilesHost;

  constructor(host: FilesHost) {
    this.host = host;
    this.view = new FilesView(element("files"), host.client, {
      open: async (path) => {
        host.frame.select("dock", "source");
        await host.openSource(path);
      },
      importFile: (kind) => host.importFile(kind),
      ask: (question, value) => host.askDialog.ask(question, value),
      confirm: (question) => host.askDialog.confirm(question),
      status: (text) => host.status(text),
      statusLater: () => host.statusLater(),
      onError: host.failed,
      moving: (path, on) => {
        if (on) this.moving.add(path);
        else this.moving.delete(path);
      },
      moved: async (from, to) => {
        host.gone(from);
        // The source pane follows a file it shows: to its new name, or to
        // the entry file once it is deleted.
        if (element("source-path").textContent !== from) return;
        const next = to ?? host.info?.entry ?? null;
        if (next) await host.openSource(next);
      },
    });
  }

  /** Whether a file removed from disk went by this window's own rename or deletion, which is then over. */
  movedHere(path: string): boolean { return this.moving.delete(path); }

  /**
   * Gives the inspector the project's data files to pick from and the Files
   * tab its files, once for changes that come together.
   */
  refresh(): void {
    if (this.reading !== "idle") {
      this.reading = "again";
      return;
    }
    this.reading = "asking";
    const done = () => {
      const again = this.reading === "again";
      this.reading = "idle";
      if (again) this.refresh();
    };
    void this.host.client.filePaths().then((paths) => {
      if (this.host.panels) this.host.panels.inspector.dataFiles = paths.filter(isDataFile);
      this.view.show(paths, this.host.info?.entry ?? null);
      done();
    }, done);
  }
}
