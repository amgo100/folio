// Spell checking in the page view (SPEC §12.4, #148): after each full
// layout the window asks the core for the build's misspelled words and the
// squiggles over each page, and draws them over the pages they were made
// for (`<folio-editor>`'s `setOverlay`). When the caret stands in a
// misspelled word, the spelling panel offers the dictionary's suggestions,
// and choosing one makes the correction an undo step in the core.

import type { EditorSession, Op } from "@folio/editor";
import type { FolioEditorElement } from "@folio/editor/element";
import { PressGate } from "@folio/panels";
import { decode } from "@folio/viewer";

/** A word the dictionary of its language lacks, at bytes of a project file. */
export interface Misspelling { path: string; start: number; end: number; word: string; lang: string }

/** What the core answers for the pages it laid out last (`windowApi`'s `spelling`). */
export interface SpellingAnswer { token: number; misspellings: Misspelling[] }

/** The core's spelling calls. */
export interface SpellingCore {
  spelling(): Promise<SpellingAnswer | null>;
  /** The squiggles over a page of the layout `token` names, as an overlay message; null once it is not the last. */
  squiggles(token: number, page: number): Promise<Uint8Array | null>;
  suggest(lang: string, word: string): Promise<string[]>;
}

/** How many suggestions the panel offers. */
const SHOWN = 5;

/** The squiggles and suggestions of one session. */
export class Spelling {
  /** The misspelled words of the pages shown, until the text changes. */
  misspellings: Misspelling[] = [];
  // The squiggles set over each page, with the list they were set over.
  private readonly drawn = new Map<number, { list: unknown; marks: number }>();
  /** The word the panel offers suggestions for, with them (null while they are asked for). */
  offered: { misspelling: Misspelling; suggestions: string[] | null } | null = null;
  private readonly suggestions = new Map<string, Promise<string[]>>();
  private readonly stop: () => void;
  private readonly session: EditorSession;
  private readonly core: SpellingCore;
  private readonly editor: Pick<FolioEditorElement, "setOverlay">;
  private readonly panel: HTMLElement;
  private readonly press: PressGate;
  private readonly onError: (error: unknown) => void;
  private asked = 0;
  private closed = false;

  constructor(
    session: EditorSession, core: SpellingCore, editor: Pick<FolioEditorElement, "setOverlay">, panel: HTMLElement,
    onError: (error: unknown) => void,
  ) {
    this.session = session;
    this.core = core;
    this.editor = editor;
    this.panel = panel;
    this.press = new PressGate(panel);
    this.onError = onError;
    this.stop = session.subscribe((change) => {
      if (change.kind === "layout") void this.check();
      else if (change.kind === "text") {
        // Byte offsets after the edit are out of place: the next layout
        // checks again, and squiggles still to come are not drawn. The
        // editor takes away the squiggles of the pages the edit drew again.
        this.asked += 1;
        this.misspellings = [];
        this.follow();
      } else if (change.kind === "selection") this.follow();
    });
    this.show();
  }

  /** How many squiggles are drawn: over the pages that still show the lists they were set over. */
  get squiggles(): number {
    const lists = this.session.view().lists;
    let n = 0;
    for (const [page, { list, marks }] of this.drawn) if (lists[page] === list) n += marks;
    return n;
  }

  /** Stops following the session and clears the panel. */
  close(): void {
    this.closed = true;
    this.press.cancel();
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
    this.follow();
    // Page by page, so that the core answers a keystroke between them.
    const lists = this.session.view().lists;
    const pages = lists.length;
    for (const page of [...this.drawn.keys()]) if (page >= pages) this.drawn.delete(page);
    for (let page = 0; page < pages; page++) {
      let bytes: Uint8Array | null;
      try {
        bytes = await this.core.squiggles(token, page);
      } catch (e) {
        this.onError(e);
        return;
      }
      if (this.closed || asked !== this.asked || this.session.token !== token || !bytes) return;
      const message = decode(bytes);
      const marks = message.kind === "overlay" ? message.overlay.marks.filter((m) => m.kind === "misspelling") : [];
      this.editor.setOverlay(page, marks.length > 0 && message.kind === "overlay" ? message.overlay : null);
      this.drawn.set(page, { list: lists[page], marks: marks.length });
    }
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
    // Through the session's queue, after the calls before it; the core
    // checks the word where it stands then and makes the edit in the same
    // step (`correctSpelling` in `studio-core.ts`).
    const op = { op: "correctSpelling", misspelling, suggestion } as unknown as Op;
    await this.session.edit(misspelling.path, "Correct spelling", [op]);
  }

  private show(): void {
    // Once a suggestion pressed has had its click (#1880).
    this.press.run(() => this.draw());
  }

  private draw(): void {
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
      button.addEventListener("click", () => {
        // The word may have been checked again since, or be another by now.
        const now = this.offered?.misspelling;
        if (now?.word === offered.misspelling.word && now.lang === offered.misspelling.lang) void this.correct(suggestion);
      });
      list.append(button);
    }
    if (offered.suggestions === null) list.textContent = "Looking for suggestions…";
    else if (offered.suggestions.length === 0) list.textContent = "No suggestions.";
    this.panel.replaceChildren(heading, word, list);
  }
}
