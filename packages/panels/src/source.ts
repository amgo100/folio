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
//
// Edits typed in the pane are transactions of the session (`editSource`
// operations), so undo, the page view and the other panels see them; edits
// made elsewhere come back into the pane. While an edit typed in the pane
// is on its way, the pane does not take the session's text; once the calls
// are made, it takes whatever differs. The document must be the buffer's
// text when the pane is made (`openSource` loads it).

import { autocompletion, type CompletionContext, type CompletionResult } from "@codemirror/autocomplete";
import { HighlightStyle, StreamLanguage, syntaxHighlighting, type StringStream } from "@codemirror/language";
import { type Diagnostic as LintDiagnostic, linter } from "@codemirror/lint";
import { Annotation, EditorState, type Extension } from "@codemirror/state";
import { EditorView, hoverTooltip, ViewPlugin, type ViewUpdate } from "@codemirror/view";
import { tags } from "@lezer/highlight";
import { byteAt, utf16At } from "@folio/editor";
import type { Panels } from "./models.ts";

/** Marks a change the pane takes from the session, which it does not send back. */
const fromSession = Annotation.define<boolean>();

/** The label of the transactions the pane makes, which undo shows. */
export const SOURCE_LABEL = "Edit source";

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

/** Every extension of the source pane for the file at `path`, beside `lineSeparator` of its text. */
export function folioSource(panels: Panels, path: string): Extension {
  return [
    folioHighlight(path),
    folioSync(panels, path),
    folioCompletion(panels, path),
    folioHover(panels, path),
    folioLint(panels, path),
    EditorView.theme({
      "&": { color: "var(--folio-source-color, inherit)", backgroundColor: "var(--folio-source-background, transparent)" },
      ".cm-content": { fontFamily: "var(--folio-source-font, ui-monospace, monospace)" },
      ".cm-cursor": { borderLeftColor: "var(--folio-source-caret, currentColor)" },
      ".folio-hover": { padding: "4px 8px", maxWidth: "40em", fontSize: "90%" },
      ".folio-hover .item": { paddingLeft: "0.5em" },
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
