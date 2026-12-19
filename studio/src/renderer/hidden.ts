// What the variant hides, shown faded on its pages (SPEC §12.4, #153,
// D-153-1): with "Show hidden" ticked, the window's pages are laid out by
// the core's `ghostPages`, which keeps what `display: none`, `display:
// hidden`, `display: answer-space` and variant conditions leave out where
// it stands (an answer in place of its answer space), painted faded and
// counted nowhere. The pages edit as any others do, so hidden content
// can be changed where it stands; no output is made from them.

import type { EditorSession } from "@folio/editor";

/** The window's calls this needs. */
export interface HiddenCore {
  /** Whether the window's layouts show what the variant hides. */
  ghosts: boolean;
  /** Whether the addon lays such pages out (API 0.2.23). */
  canShowHidden(): Promise<boolean>;
}

/** The "Show hidden" box of one session: ticking it lays the pages out again. */
export class ShowHidden {
  readonly #box: HTMLInputElement;
  readonly #core: HiddenCore;
  readonly #session: EditorSession;
  readonly #status: (text: string) => void;
  readonly #closeEditors: () => void;
  readonly #change = () => void this.set(this.#box.checked);
  #disposed = false;

  /**
   * `closeEditors` closes a drawing or formula open on the pages, which
   * the next layout moves.
   */
  constructor(box: HTMLInputElement, core: HiddenCore, session: EditorSession, status: (text: string) => void,
    closeEditors: () => void) {
    this.#box = box;
    this.#closeEditors = closeEditors;
    this.#core = core;
    this.#session = session;
    this.#status = status;
    // Each project opens showing what its variant shows.
    core.ghosts = false;
    box.checked = false;
    box.disabled = true;
    box.addEventListener("change", this.#change);
    void core.canShowHidden().then((can) => {
      if (this.#disposed) return;
      box.disabled = !can;
      box.title = can ? "Show what this variant hides, faded, where it stands"
        : "This addon cannot show hidden content: it needs folio-node 0.2.23 or later";
    }, () => undefined);
  }

  /** Shows what the variant hides, or stops, and lays the pages out again. */
  async set(shown: boolean): Promise<void> {
    if (this.#disposed || this.#core.ghosts === shown) return;
    this.#closeEditors();
    this.#core.ghosts = shown;
    this.#box.checked = shown;
    await this.#session.invalidate();
    if (!this.#disposed && this.#core.ghosts === shown) {
      this.#status(shown ? "Showing what this variant hides, faded." : "");
    }
  }

  dispose(): void {
    this.#disposed = true;
    this.#box.removeEventListener("change", this.#change);
    this.#core.ghosts = false;
    this.#box.checked = false;
  }
}
