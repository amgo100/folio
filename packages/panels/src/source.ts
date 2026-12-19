// The source pane (SPEC §12.4): CodeMirror 6 extensions that edit a file
// of an `EditorSession` as source text beside the page view, with the
// language server's features through the panels' core.
//
//   folioSource(panels, path)   all of the below, for one file
//   folioSync(panels, path)     the document kept in step with the session's buffer
//   folioCompletion(panels, path)  completion from `Project.complete`
//   folioHover(panels, path)    hover documentation from `Project.hover`
//   folioLint(panels, path)     the diagnostics panel's diagnostics of the file
//   folioHighlight(path)        highlighting of content (`.fol`) or stylesheets (`.fsty`)
//   folioHistory(panels, path)  undo and redo through the session, one history with the pages
//   folioCaret(panels, path)    the caret kept in step with the page view's
//   folioDefinition(panels, path)  go-to-definition (F12, or a click with Ctrl or Cmd)
//   folioRename(panels, path)   rename the label at the caret (F2), in every file
//
// Edits typed in the pane are transactions of the session (`editSource`
// operations), so undo, the page view and the other panels see them; edits
// made elsewhere come back into the pane. While an edit typed in the pane
// is on its way, the pane does not take the session's text; once the calls
// are made, it takes whatever differs. The document must be the buffer's
// text when the pane is made (`openSource` loads it).
//
// The pane keeps no history of its own: undo and redo are the session's,
// on the pane's file, so a step typed in the pane and one made on the pages
// or by a panel are undone in the order they were made. A host that adds
// CodeMirror's `history()` (as `basicSetup` does) gives the pane a second
// history; `folioHistory`'s keys take precedence over its keymap.

import { autocompletion, type CompletionContext, type CompletionResult } from "@codemirror/autocomplete";
import { HighlightStyle, StreamLanguage, syntaxHighlighting, type StringStream } from "@codemirror/language";
import { type Diagnostic as LintDiagnostic, linter } from "@codemirror/lint";
import { Annotation, EditorState, type Extension, Prec, StateEffect, StateField } from "@codemirror/state";
import {
  EditorView, hoverTooltip, keymap, type Panel, showPanel, ViewPlugin, type ViewUpdate,
} from "@codemirror/view";
import { tags } from "@lezer/highlight";
import { byteAt, utf16At } from "@folio/editor";
import type { Panels } from "./models.ts";

/** Marks a change the pane takes from the session, which it does not send back. */
const fromSession = Annotation.define<boolean>();

/** The label of the transactions the pane makes, which undo shows. */
export const SOURCE_LABEL = "Edit source";

/**
 * Calls `listener` for each edit a person makes in the pane, each change
 * `folioSync` sends to the session: not the changes the pane takes from
 * the session, nor undo and redo. Hosts count these to see where source still
 * has to be touched (SPEC §15, #160).
 */
export function onUserEdit(listener: () => void): Extension {
  return EditorView.updateListener.of((update: ViewUpdate) => {
    if (!update.docChanged) return;
    // As `folioSync` sends edits to the session: any change not taken from it.
    if (update.transactions.some((tr) => tr.annotation(fromSession))) return;
    if (update.transactions.some((tr) => tr.isUserEvent("undo") || tr.isUserEvent("redo"))) return;
    listener();
  });
}

/** Keeps the document in step with the session's buffer at `path`. */
export function folioSync(panels: Panels, path: string): Extension {
  return ViewPlugin.define((view) => {
    const session = panels.session;
    let inflight = 0;
    let disposed = false;
    // Takes the session's text where it differs, as one change.
    const take = () => {
      if (disposed || inflight > 0) return;
      const text = session.text(path);
      const state = view.state;
      const doc = state.sliceDoc();
      if (text === null || text === doc) return;
      let start = 0;
      while (start < doc.length && start < text.length && doc.charCodeAt(start) === text.charCodeAt(start)) start++;
      let end = 0;
      while (end < doc.length - start && end < text.length - start
        && doc.charCodeAt(doc.length - 1 - end) === text.charCodeAt(text.length - 1 - end)) end++;
      // Never between the two characters of a line break.
      const sep = state.lineBreak;
      while (start > 0 && sep.length > 1 && doc.startsWith(sep, start - 1)) start--;
      while (end > 0 && sep.length > 1 && doc.startsWith(sep, doc.length - end - 1)) end--;
      view.dispatch({
        changes: {
          from: posAtIndex(state, start),
          to: posAtIndex(state, doc.length - end),
          insert: text.slice(start, text.length - end),
        },
        annotations: [fromSession.of(true)],
      });
    };
    const unsubscribe = session.subscribe((change) => {
      if ((change.kind === "text" && change.event?.path === path) || change.kind === "idle") take();
    });
    return {
      update(update: ViewUpdate) {
        if (!update.docChanged || update.transactions.some((t) => t.annotation(fromSession))) return;
        const start = update.startState;
        const before = start.sliceDoc();
        const sep = update.state.lineBreak;
        const ops: { op: "editSource"; range: { start: number; end: number }; text: string }[] = [];
        update.changes.iterChanges((fromA, toA, _fromB, _toB, inserted) => {
          ops.push({
            op: "editSource",
            range: { start: byteAt(before, indexAt(start, fromA)), end: byteAt(before, indexAt(start, toA)) },
            text: inserted.sliceString(0, inserted.length, sep),
          });
        });
        // Last first, so that each range is where the text before it left it.
        ops.reverse();
        inflight++;
        // Against the pane's text before the change: edits made elsewhere
        // in the meantime move the ranges.
        void session.editAgainst(path, before, SOURCE_LABEL, ops).finally(() => {
          inflight--;
          // The session's text, once no edit of the pane is on its way.
          if (inflight === 0) void session.drained().then(take);
        });
      },
      destroy() {
        disposed = true;
        unsubscribe();
      },
    };
  });
}

/**
 * The index in the document's text (`sliceDoc()`, its line breaks as the
 * file writes them) of a document position, which counts a line break as
 * one character.
 */
function indexAt(state: EditorState, pos: number): number {
  const extra = state.lineBreak.length - 1;
  return extra > 0 ? pos + (state.doc.lineAt(pos).number - 1) * extra : pos;
}

/** The document position of an index in the document's text. */
function posAtIndex(state: EditorState, index: number): number {
  const sep = state.lineBreak;
  if (sep.length === 1) return index;
  const text = state.sliceDoc();
  let breaks = 0;
  for (let i = text.indexOf(sep); i !== -1 && i < index; i = text.indexOf(sep, i + sep.length)) breaks++;
  return index - breaks * (sep.length - 1);
}

/** The byte offset of a document position, in the session's text as the pane has it. */
function byteOf(state: EditorState, pos: number): number {
  return byteAt(state.sliceDoc(), indexAt(state, pos));
}

/** The document position of a byte offset of the pane's text. */
function posOf(state: EditorState, byte: number): number {
  return posAtIndex(state, utf16At(state.sliceDoc(), byte));
}

/** Completion from the core: element names, fields, labels, properties, keywords and tokens. */
export function folioCompletion(panels: Panels, path: string): Extension {
  return autocompletion({
    override: [async (context: CompletionContext): Promise<CompletionResult | null> => {
      // The core answers about the text once the pane's edits are made.
      await panels.session.drained();
      if (context.aborted) return null;
      const state = context.state;
      if (state.sliceDoc() !== panels.session.text(path)) return null;
      const answer = await panels.core.complete(path, byteOf(state, context.pos));
      if (!answer || context.aborted || answer.items.length === 0) return null;
      return {
        from: posOf(state, answer.range.start),
        to: posOf(state, answer.range.end),
        options: answer.items.map((item) => ({
          label: item.label,
          apply: item.insert,
          detail: item.detail,
          type: item.kind === "element" ? "class" : item.kind === "field" || item.kind === "property" ? "property"
            : item.kind === "keyword" ? "keyword" : item.kind === "token" ? "variable" : "text",
        })),
        // The core filters by what is typed: ask again as it changes.
        filter: false,
      };
    }],
  });
}

/** Hover documentation from the core, its Markdown shown as text with code in monospace. */
export function folioHover(panels: Panels, path: string): Extension {
  return hoverTooltip(async (view, pos) => {
    const state = view.state;
    if (state.sliceDoc() !== panels.session.text(path)) return null;
    const answer = await panels.core.hover(path, byteOf(state, pos));
    if (!answer) return null;
    return {
      pos: posOf(state, answer.range.start),
      end: posOf(state, answer.range.end),
      above: true,
      create: () => ({ dom: markdown(answer.text) }),
    };
  });
}

/** A small rendering of Markdown: headings, list items and paragraphs, with `code` in monospace. */
export function markdown(text: string): HTMLElement {
  const dom = document.createElement("div");
  dom.className = "folio-hover";
  for (const block of text.split(/\n{2,}/)) {
    for (const line of block.split("\n")) {
      if (line.trim() === "") continue;
      const heading = /^(#+)\s+(.*)$/.exec(line);
      const el = document.createElement(heading ? "strong" : "div");
      if (!heading && /^\s*[-*]\s+/.test(line)) el.className = "item";
      const body = heading ? heading[2]! : line.replace(/^\s*[-*]\s+/, "• ");
      body.split(/(`[^`]*`)/).forEach((part) => {
        if (part.startsWith("`") && part.endsWith("`") && part.length >= 2) {
          const code = document.createElement("code");
          code.textContent = part.slice(1, -1);
          el.append(code);
        } else if (part) {
          el.append(part);
        }
      });
      dom.append(el);
      if (heading) dom.append(document.createElement("br"));
    }
  }
  return dom;
}

/** The diagnostics panel's diagnostics of the file, drawn in the pane. */
export function folioLint(panels: Panels, path: string): Extension {
  return [
    linter((view) => {
      const state = view.state;
      if (state.sliceDoc() !== panels.session.text(path)) return [];
      const out: LintDiagnostic[] = [];
      for (const d of panels.diagnostics.of(path)) {
        const at = d.location!;
        const from = posOf(state, at.bytes.start);
        const to = Math.max(from, posOf(state, at.bytes.end));
        out.push({
          from,
          to,
          severity: d.severity === "error" ? "error" : d.severity === "warning" ? "warning" : "info",
          message: d.message,
          ...(d.code ? { source: d.code } : {}),
        });
      }
      return out;
    }, { delay: 0, needsRefresh: (update) => update.transactions.some((t) => t.annotation(fromSession)) }),
    ViewPlugin.define((view) => {
      // Lint again when the panel's diagnostics change.
      const stop = panels.diagnostics.subscribe(() => {
        view.dispatch({ annotations: [fromSession.of(true)] });
      });
      return { destroy: stop };
    }),
  ];
}

interface ScanState { math: boolean; comment: boolean }

/** Tokens of content markup, for highlighting. */
const content = StreamLanguage.define<ScanState>({
  name: "folio",
  startState: () => ({ math: false, comment: false }),
  token(stream: StringStream, state: ScanState): string | null {
    if (state.comment) {
      if (stream.skipTo("*/")) {
        stream.match("*/");
        state.comment = false;
      } else {
        stream.skipToEnd();
      }
      return "comment";
    }
    if (stream.match("/*")) {
      state.comment = true;
      return "comment";
    }
    if (stream.match("//")) {
      stream.skipToEnd();
      return "comment";
    }
    if (state.math) {
      if (stream.eat("$")) {
        state.math = false;
        return "atom";
      }
      stream.next();
      return "atom";
    }
    if (stream.eat("$")) {
      state.math = true;
      return "atom";
    }
    if (stream.sol() && stream.match(/^=+\s.*/)) return "heading";
    if (stream.match(/^#[A-Za-z_][\w.-]*/)) return "keyword";
    if (stream.match(/^"(?:[^"\\]|\\.)*"?/)) return "string";
    if (stream.match(/^<[\w:.-]+>/)) return "labelName";
    if (stream.match(/^@[\w:.-]+/)) return "link";
    if (stream.match(/^\\./)) return "escape";
    if (stream.match(/^\*[^*\n]+\*/)) return "strong";
    if (stream.match(/^_[^_\n]+_/)) return "emphasis";
    if (stream.match(/^[A-Za-z_][\w-]*(?=\s*:)/)) return "propertyName";
    stream.next();
    return null;
  },
  tokenTable: {
    heading: tags.heading,
    labelName: tags.labelName,
    escape: tags.escape,
    strong: tags.strong,
    emphasis: tags.emphasis,
    propertyName: tags.propertyName,
  },
});

/** Tokens of a stylesheet, for highlighting. */
const stylesheet = StreamLanguage.define<ScanState>({
  name: "folio-style",
  startState: () => ({ math: false, comment: false }),
  token(stream: StringStream, state: ScanState): string | null {
    if (state.comment) {
      if (stream.skipTo("*/")) {
        stream.match("*/");
        state.comment = false;
      } else {
        stream.skipToEnd();
      }
      return "comment";
    }
    if (stream.match("/*")) {
      state.comment = true;
      return "comment";
    }
    if (stream.match("//")) {
      stream.skipToEnd();
      return "comment";
    }
    if (stream.match(/^@[\w-]+/)) return "keyword";
    if (stream.match(/^\$[\w-]+/)) return "variableName";
    if (stream.match(/^"(?:[^"\\]|\\.)*"?/)) return "string";
    if (stream.match(/^#[0-9a-fA-F]{3,8}\b/)) return "number";
    if (stream.match(/^-?\d+(\.\d+)?[a-z%]*/)) return "number";
    if (stream.match(/^[A-Za-z_][\w.-]*(?=\s*:(?!:))/)) return "propertyName";
    if (stream.match(/^[.#][\w{}:-]+/)) return "className";
    stream.next();
    return null;
  },
  tokenTable: { propertyName: tags.propertyName, className: tags.className, variableName: tags.variableName },
});

/** The highlighting of the panels' source pane, themed by CSS custom properties. */
const style = HighlightStyle.define([
  { tag: tags.comment, color: "var(--folio-source-comment, #6a737d)", fontStyle: "italic" },
  { tag: tags.keyword, color: "var(--folio-source-keyword, #8250df)" },
  { tag: tags.string, color: "var(--folio-source-string, #0a7d32)" },
  { tag: tags.number, color: "var(--folio-source-number, #0550ae)" },
  { tag: tags.atom, color: "var(--folio-source-math, #953800)" },
  { tag: tags.heading, fontWeight: "bold", color: "var(--folio-source-heading, inherit)" },
  { tag: [tags.labelName, tags.link], color: "var(--folio-source-label, #0969da)" },
  { tag: tags.strong, fontWeight: "bold" },
  { tag: tags.emphasis, fontStyle: "italic" },
  { tag: [tags.propertyName, tags.className], color: "var(--folio-source-property, #116329)" },
  { tag: tags.variableName, color: "var(--folio-source-token, #cf222e)" },
  { tag: tags.escape, color: "var(--folio-source-escape, #6a737d)" },
]);

/** Highlighting of a content file, or of a stylesheet (`.fsty`). */
export function folioHighlight(path: string): Extension {
  return [path.endsWith(".fsty") ? stylesheet : content, syntaxHighlighting(style)];
}

/**
 * The file's own line breaks, so that the document's text is the file's
 * byte for byte: CRLF where the file has one, else LF alone, a lone CR
 * kept as a character. A pane's state must have it for its offsets to be
 * the session's.
 */
export function lineSeparator(text: string): Extension {
  return EditorState.lineSeparator.of(text.includes("\r\n") ? "\r\n" : "\n");
}

/** The bytes of the pane's selection, anchor and head, in the session's text. */
function selectionBytes(state: EditorState): { anchor: number; head: number } {
  const { anchor, head } = state.selection.main;
  return { anchor: byteOf(state, anchor), head: byteOf(state, head) };
}

/**
 * Puts the session's caret where the pane's is, when it is in another file
 * or elsewhere, so that what the session does at its caret (undo, redo)
 * is done in the pane's file.
 */
async function caretToSession(panels: Panels, path: string, view: EditorView): Promise<void> {
  const session = panels.session;
  await session.drained();
  if (view.state.sliceDoc() !== session.text(path)) return;
  const { anchor, head } = selectionBytes(view.state);
  if (session.focus?.path === path && session.focus.offset === head && session.anchor?.path === path
    && session.anchor.offset === anchor) return;
  await session.select(path, anchor, head);
}

/**
 * Undo and redo with the session's history of the pane's file: Mod-z,
 * Mod-Shift-z and Mod-y, ahead of any other keymap of the pane.
 */
export function folioHistory(panels: Panels, path: string): Extension {
  const run = (which: "undo" | "redo") => (view: EditorView) => {
    void (async () => {
      await caretToSession(panels, path, view);
      await (which === "undo" ? panels.session.undo() : panels.session.redo());
    })().catch((error) => panels.emit({ kind: "error", error }));
    return true;
  };
  return Prec.highest(keymap.of([
    { key: "Mod-z", run: run("undo"), preventDefault: true },
    { key: "Mod-Shift-z", run: run("redo"), preventDefault: true },
    { key: "Mod-y", run: run("redo"), preventDefault: true },
  ]));
}

/**
 * The caret kept in step with the page view's: a caret or selection made in
 * the pane is the session's (so the inspector and the pages follow it), and
 * one made on the pages, while the pane does not have the focus, is shown
 * in the pane and scrolled into view.
 */
export function folioCaret(panels: Panels, path: string): Extension {
  return ViewPlugin.define((view) => {
    const session = panels.session;
    let sending = 0;
    const show = () => {
      if (view.hasFocus || sending > 0) return;
      const focus = session.focus;
      const anchor = session.anchor;
      if (!focus || focus.path !== path) return;
      const state = view.state;
      if (state.sliceDoc() !== session.text(path)) return;
      const head = posOf(state, focus.offset);
      const from = anchor && anchor.path === path ? posOf(state, anchor.offset) : head;
      const main = state.selection.main;
      if (main.anchor === from && main.head === head) return;
      view.dispatch({
        selection: { anchor: from, head },
        effects: EditorView.scrollIntoView(head, { y: "nearest" }),
        annotations: [fromSession.of(true)],
      });
    };
    const unsubscribe = session.subscribe((change) => {
      if (change.kind === "selection" || change.kind === "idle") show();
    });
    return {
      update(update: ViewUpdate) {
        // Typing moves the caret too: the session's follows at the next
        // move of the caret alone, or before an undo (`folioHistory`).
        if (!update.selectionSet || update.docChanged || !view.hasFocus) return;
        if (update.transactions.some((t) => t.annotation(fromSession))) return;
        sending++;
        void caretToSession(panels, path, view)
          .catch((error) => panels.emit({ kind: "error", error }))
          .finally(() => { sending--; });
      },
      destroy: unsubscribe,
    };
  });
}

/**
 * Go-to-definition: F12, or a click with Ctrl (Cmd on a Mac), shows where
 * what is written at the caret or the click is defined (`Panels.goToDefinition`):
 * in this pane, or in another file the host opens on the `reveal` event.
 */
export function folioDefinition(panels: Panels, path: string): Extension {
  const go = (view: EditorView, pos: number) => {
    const state = view.state;
    if (state.sliceDoc() !== panels.session.text(path)) return;
    void panels.goToDefinition(path, byteOf(state, pos)).catch((error) => panels.emit({ kind: "error", error }));
  };
  return [
    keymap.of([{ key: "F12", run: (view) => { go(view, view.state.selection.main.head); return true; } }]),
    EditorView.domEventHandlers({
      mousedown: (event, view) => {
        const mac = typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);
        if (event.button !== 0 || !(mac ? event.metaKey : event.ctrlKey)) return false;
        const pos = view.posAtCoords({ x: event.clientX, y: event.clientY });
        if (pos === null) return false;
        event.preventDefault();
        go(view, pos);
        return true;
      },
    }),
  ];
}

/** The characters of a label, for the name a rename box starts with. */
const LABEL_CHAR = /[\p{L}\p{N}_:.-]/u;

/** The label written around `pos` (without `<`, `>`, `@` or `#{`), or "". */
export function labelAround(state: EditorState, pos: number): string {
  const line = state.doc.lineAt(pos);
  const text = line.text;
  let start = pos - line.from;
  let end = start;
  while (start > 0 && LABEL_CHAR.test(text[start - 1]!)) start--;
  while (end < text.length && LABEL_CHAR.test(text[end]!)) end++;
  return text.slice(start, end).replace(/[:.-]+$/u, "");
}

/** Opens or closes the rename box: the byte it renames at, or null. */
const renameBox = StateEffect.define<{ byte: number; name: string } | null>();

/**
 * Rename: F2 opens a box under the pane with the label at the caret; Enter
 * renames it in every file that names it (`Panels.rename`, an undo step per
 * file), Escape closes it. Where the core refuses, the box says why.
 */
export function folioRename(panels: Panels, path: string): Extension {
  const field = StateField.define<{ byte: number; name: string } | null>({
    create: () => null,
    update(value, tr) {
      for (const effect of tr.effects) if (effect.is(renameBox)) value = effect.value;
      return value;
    },
    provide: (f) => showPanel.from(f, (open) => (open ? (view) => box(view, open) : null)),
  });
  const box = (view: EditorView, open: { byte: number; name: string }): Panel => {
    const dom = document.createElement("form");
    dom.className = "folio-rename";
    const label = document.createElement("label");
    label.textContent = "Rename label to ";
    const input = document.createElement("input");
    input.value = open.name;
    input.setAttribute("aria-label", "New label");
    const message = document.createElement("span");
    message.className = "folio-rename-error";
    message.setAttribute("role", "status");
    label.append(input);
    dom.append(label, message);
    const close = () => {
      view.dispatch({ effects: renameBox.of(null) });
      view.focus();
    };
    dom.addEventListener("submit", (event) => {
      event.preventDefault();
      const to = input.value.trim();
      if (!to || to === open.name) {
        close();
        return;
      }
      void panels.rename(path, open.byte, to).then((done) => {
        if ("error" in done) message.textContent = done.error;
        else close();
      });
    });
    input.addEventListener("keydown", (event) => {
      if (event.key === "Escape") {
        event.preventDefault();
        close();
      }
    });
    return {
      dom,
      mount: () => {
        input.focus();
        input.select();
      },
    };
  };
  return [
    field,
    keymap.of([{
      key: "F2",
      run: (view) => {
        const state = view.state;
        if (state.sliceDoc() !== panels.session.text(path)) return false;
        const pos = state.selection.main.head;
        view.dispatch({ effects: renameBox.of({ byte: byteOf(state, pos), name: labelAround(state, pos) }) });
        return true;
      },
    }]),
  ];
}

/** Every extension of the source pane for the file at `path`, beside `lineSeparator` of its text. */
export function folioSource(panels: Panels, path: string): Extension {
  return [
    folioHighlight(path),
    folioSync(panels, path),
    folioHistory(panels, path),
    folioCaret(panels, path),
    folioCompletion(panels, path),
    folioHover(panels, path),
    folioLint(panels, path),
    folioDefinition(panels, path),
    folioRename(panels, path),
    EditorView.theme({
      "&": { color: "var(--folio-source-color, inherit)", backgroundColor: "var(--folio-source-background, transparent)" },
      ".cm-content": { fontFamily: "var(--folio-source-font, ui-monospace, monospace)" },
      ".cm-cursor": { borderLeftColor: "var(--folio-source-caret, currentColor)" },
      ".folio-hover": { padding: "4px 8px", maxWidth: "40em", fontSize: "90%" },
      ".folio-hover .item": { paddingLeft: "0.5em" },
      ".folio-rename": { padding: "2px 6px", display: "flex", gap: "1em", alignItems: "center" },
      ".folio-rename-error": { color: "var(--folio-source-error, #cf222e)" },
    }),
  ];
}

/**
 * Opens the file at `path` in the session without moving its caret, and
 * makes the state of a source pane on it with `extensions` beside the
 * pane's own; null where the core could not open it.
 */
export async function openSource(panels: Panels, path: string, extensions: Extension = []): Promise<EditorState | null> {
  const text = await panels.session.load(path);
  if (text === null) return null;
  return EditorState.create({ doc: text, extensions: [lineSeparator(text), folioSource(panels, path), extensions] });
}

/** Shows `range` (bytes) of the pane's file: selects it and scrolls it into view. */
export function revealBytes(view: EditorView, range: { start: number; end: number }): void {
  const from = posOf(view.state, range.start);
  const to = posOf(view.state, range.end);
  view.dispatch({ selection: { anchor: from, head: to }, effects: EditorView.scrollIntoView(from, { y: "center" }) });
}
