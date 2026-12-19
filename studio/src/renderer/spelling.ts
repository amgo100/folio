// Spell checking in the page view (SPEC §12.4, #148): after each full
// layout the window asks the core for the build's misspelled words and the
// squiggles over each page, and draws them over the pages they were made
// for (`<folio-editor>`'s `setOverlay`). When the caret stands in a
// misspelled word, the spelling panel offers the dictionary's suggestions,
// and choosing one makes the correction an undo step of the session.

import type { EditorSession, Op } from "@folio/editor";
import type { FolioEditorElement } from "@folio/editor/element";
import { decode } from "@folio/viewer";

/** A word the dictionary of its language lacks, at bytes of a project file. */
export interface Misspelling { path: string; start: number; end: number; word: string; lang: string }

/** What the core answers for the pages it laid out last (`windowApi`'s `spelling`). */
export interface SpellingAnswer { token: number; misspellings: Misspelling[]; overlays: Uint8Array[] }

/** The core's spelling calls. */
export interface SpellingCore {
  spelling(): Promise<SpellingAnswer | null>;
  suggest(lang: string, word: string): Promise<string[]>;
  correction(misspelling: Misspelling, suggestion: string): Promise<Op[]>;
}

/** How many suggestions the panel offers. */
const SHOWN = 5;

/** The squiggles and suggestions of one session. */
export class Spelling {
  /** The misspelled words of the pages shown, until the text changes. */
  misspellings: Misspelling[] = [];
  /** How many squiggles are drawn, over every page. */
  squiggles = 0;
  /** The word the panel offers suggestions for, with them (null while they are asked for). */
  offered: { misspelling: Misspelling; suggestions: string[] | null } | null = null;
  private readonly suggestions = new Map<string, Promise<string[]>>();
  private readonly stop: () => void;
  private readonly session: EditorSession;
  private readonly core: SpellingCore;
  private readonly editor: FolioEditorElement;
  private readonly panel: HTMLElement;
  private readonly onError: (error: unknown) => void;
  private asked = 0;
  // How many changes of the text the session has made.
  private edits = 0;
  private closed = false;

  constructor(
    session: EditorSession, core: SpellingCore, editor: FolioEditorElement, panel: HTMLElement,
    onError: (error: unknown) => void,
  ) {
    this.session = session;
    this.core = core;
    this.editor = editor;
    this.panel = panel;
    this.onError = onError;
    this.stop = session.subscribe((change) => {
      if (change.kind === "layout") void this.check();
      else if (change.kind === "text") {
        // Byte offsets after the edit are out of place: the next layout
        // checks again. The editor takes away the squiggles of the pages
        // the edit drew again.
        this.edits += 1;
        this.misspellings = [];
        this.follow();
      } else if (change.kind === "selection") this.follow();
    });
    this.show();
  }

  /** Stops following the session and clears the panel. */
  close(): void {
    this.closed = true;
    this.stop();
    this.offered = null;
    this.panel.hidden = true;
    this.panel.replaceChildren();
  }

  /** Asks for the misspellings of the pages shown and draws their squiggles. */
  async check(): Promise<void> {
    const asked = ++this.asked;
    const token = this.session.token;
    let answer: SpellingAnswer | null;
    try {
      answer = await this.core.spelling();
    } catch (e) {
      this.onError(e);
      return;
    }
    // A later layout or edit asks again.
    if (this.closed || asked !== this.asked || !answer || !this.session.laidOut || this.session.token !== token
      || answer.token !== token) {
      return;
    }
    this.misspellings = answer.misspellings;
    let squiggles = 0;
    answer.overlays.forEach((bytes, page) => {
      const message = decode(bytes);
      const marks = message.kind === "overlay" ? message.overlay.marks.filter((m) => m.kind === "misspelling") : [];
      squiggles += marks.length;
      this.editor.setOverlay(page, marks.length > 0 && message.kind === "overlay" ? message.overlay : null);
    });
    this.squiggles = squiggles;
    this.follow();
  }

  /** Offers suggestions for the misspelled word the caret stands in, if any. */
  private follow(): void {
    const focus = this.session.focus;
    const found = focus
      ? this.misspellings.find((m) => m.path === focus.path && m.start <= focus.offset && focus.offset <= m.end) ?? null
      : null;
    if (found === this.offered?.misspelling) return;
    if (!found) {
      this.offered = null;
      this.show();
      return;
    }
    const key = `${found.lang}\u0000${found.word}`;
    let suggestions = this.suggestions.get(key);
    if (!suggestions) {
      suggestions = this.core.suggest(found.lang, found.word);
      this.suggestions.set(key, suggestions);
      // A failed request is asked again next time.
      suggestions.catch(() => this.suggestions.delete(key));
    }
    this.offered = { misspelling: found, suggestions: null };
    this.show();
    void suggestions.then((list) => {
      if (this.closed || this.offered?.misspelling !== found) return;
      this.offered = { misspelling: found, suggestions: list.slice(0, SHOWN) };
      this.show();
    }, (e: unknown) => this.onError(e));
  }

  /** Replaces the offered word with a suggestion, as one undo step. */
  async correct(suggestion: string): Promise<void> {
    const offered = this.offered;
    if (!offered) return;
    // Once only: a second click would correct bytes the first has moved.
    // The word is offered again after the next check if it still stands.
    const { misspelling } = offered;
    this.misspellings = this.misspellings.filter((m) => m !== misspelling);
    this.offered = null;
    this.show();
    const edits = this.edits;
    try {
      // The core refuses a word that is no longer at its bytes.
      const ops = await this.core.correction(misspelling, suggestion);
      // An edit since the answer moved the bytes: the next check offers
      // the word again where it is.
      await this.session.drained();
      if (this.closed || this.edits !== edits) return;
      await this.session.edit(misspelling.path, "Correct spelling", ops);
    } catch (e) {
      this.onError(e);
    }
  }

  private show(): void {
    const offered = this.offered;
    this.panel.hidden = offered === null;
    if (!offered) {
      this.panel.replaceChildren();
      return;
    }
    const heading = document.createElement("h2");
    heading.textContent = "Spelling";
    const word = document.createElement("p");
    word.className = "word";
    word.textContent = `“${offered.misspelling.word}” is not in the ${offered.misspelling.lang} dictionary.`;
    const list = document.createElement("div");
    list.className = "suggestions";
    for (const suggestion of offered.suggestions ?? []) {
      const button = document.createElement("button");
      button.type = "button";
      button.textContent = suggestion;
      button.addEventListener("click", () => void this.correct(suggestion));
      list.append(button);
    }
    if (offered.suggestions === null) list.textContent = "Looking for suggestions…";
    else if (offered.suggestions.length === 0) list.textContent = "No suggestions.";
    this.panel.replaceChildren(heading, word, list);
  }
}
