// What works on the pages beside the page editor itself, made anew for each
// project opened: spelling (#148), drawings (#156), formulas (#155),
// comments (#173) and what the variant hides (#153).

import type { EditorSession } from "@folio/editor";
import type { FolioEditorElement } from "@folio/editor/element";

import { Comments } from "./comments.ts";
import { element } from "./dom.ts";
import { DrawingEditing, OverlayLayers } from "./drawing.ts";
import { ShowHidden } from "./hidden.ts";
import type { WindowHost } from "./host.ts";
import { MathEditing } from "./math.ts";
import { Spelling } from "./spelling.ts";

/** What the editors on the pages see of the window. */
export interface PageEditorsHost extends WindowHost {
  readonly editor: FolioEditorElement;
}

/** The editors on the pages, null while no project is open. */
export class PageEditors {
  spelling: Spelling | null = null;
  /** The comments panel and the comments drawn over the pages. */
  comments: Comments | null = null;
  drawing: DrawingEditing | null = null;
  math: MathEditing | null = null;
  /** The "Show hidden" box's controller. */
  hidden: ShowHidden | null = null;
  /** The overlays of the pages, by layer: spelling's squiggles and the drawing editor's marks. */
  private readonly overlays: OverlayLayers;
  private readonly host: PageEditorsHost;

  constructor(host: PageEditorsHost) {
    this.host = host;
    this.overlays = new OverlayLayers(host.editor, () => host.session?.view().lists ?? []);
  }

  /** Makes them for the project's session; `stops` gets the calls that end some of them. */
  open(session: EditorSession, stops: (() => void)[]): void {
    const { client, editor, failed } = this.host;
    const status = (text: string) => this.host.status(text);
    this.spelling = new Spelling(session, client, this.overlays.layer("spelling"), element("spelling"), failed);
    // Drawings edited on the pages (#156).
    const drawing = new DrawingEditing(session, client, editor, this.overlays, status, failed);
    this.drawing = drawing;
    stops.push(() => {
      drawing.dispose();
      if (this.drawing === drawing) this.drawing = null;
    });
    // Formulas edited on the pages (#155).
    const math = new MathEditing(session, client, editor, this.overlays, status, failed);
    this.math = math;
    stops.push(() => {
      math.dispose();
      if (this.math === math) this.math = null;
    });
    // Comments on the text, drawn over the pages (#173).
    this.comments = new Comments(session, client, this.overlays.layer("comments"), element("comments"),
      (page) => editor.revealPage(page), failed);
    // What the variant hides, faded in on request (#153).
    const hidden = new ShowHidden(element("ghosts"), client, session, status, () => {
      this.drawing?.close();
      this.math?.close();
    });
    this.hidden = hidden;
    stops.push(() => {
      hidden.dispose();
      if (this.hidden === hidden) this.hidden = null;
    });
  }

  /** Lets go of those `stops` does not end. */
  close(): void {
    this.spelling?.close();
    this.spelling = null;
    this.comments?.close();
    this.comments = null;
    this.overlays.clear();
  }
}
