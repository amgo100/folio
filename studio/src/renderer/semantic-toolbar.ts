// The semantic toolbar (#150), floating at the selection (#1569): the
// actions that fit what is selected; editing, references, formulas and the
// insert menu are the window's own.

import type { EditorSession } from "@folio/editor";
import type { FolioEditorElement } from "@folio/editor/element";
import { type Panels, Toolbar } from "@folio/panels";

import type { AskDialog } from "./ask.ts";
import type { CommentArea } from "./comments.ts";
import { element, setModel } from "./dom.ts";
import type { DrawingEditing } from "./drawing.ts";
import { FloatingToolbar } from "./float-toolbar.ts";
import type { WindowHost } from "./host.ts";
import type { MathEditing } from "./math.ts";

/** What the toolbar sees of the window. */
export interface ToolbarHost extends WindowHost {
  readonly editor: FolioEditorElement;
  readonly askDialog: AskDialog;
  readonly drawing: DrawingEditing | null;
  readonly math: MathEditing | null;
  /** Inserts a cross-reference at the caret. */
  insertReference(): Promise<void>;
  /** Opens the command palette on a query. */
  openPalette(query: string): void;
}

/**
 * Makes the toolbar for a project's session and panels; `refusal` says a
 * model's refused edits, and `stops` gets the calls that end it.
 */
export function openToolbar(host: ToolbarHost, session: EditorSession, panels: Panels,
  refusal: (model: { error: string | null }) => () => void, stops: (() => void)[]): void {
  const { failed } = host;
  const toolbar = new Toolbar(panels, host.client, {
    ask: (question, value, optional) => host.askDialog.ask(question, value, optional),
    reference: () => host.insertReference().catch(failed),
    formula: async () => host.math?.insertAtCaret().catch(failed),
    editObject: async (object) => {
      const path = panels.inspector.path;
      if (!path) return;
      const opened = object.name === "math"
        ? host.math?.openElement(path, object.range.start)
        : host.drawing?.openElement(path, object.range.start);
      await opened?.then((made) => { if (!made) host.status(`This ${object.name} cannot be edited on the page.`); }, failed);
    },
    insert: async () => host.openPalette("Insert: "),
  });
  // Beside the caret's line and, for an object selected, beside where the
  // last layout shows its source (its glyphs, or its box where it has none).
  const editor = host.editor;
  let object: { key: string; areas: CommentArea[] } | null = null;
  const objectKey = () => {
    const o = toolbar.context === "object" ? toolbar.object : null;
    const path = panels.inspector.path;
    const token = session.token;
    return o && path !== null && token !== undefined
      ? { key: `${token}:${path}:${o.range.start}:${o.range.end}`, token, path, range: o.range } : null;
  };
  const objectRect = (): DOMRect | null => {
    const at = objectKey();
    const areas = at && object?.key === at.key ? object.areas : [];
    const page = areas[0]?.page;
    const rects = areas.filter((a) => a.page === page).map((a) => editor.pageRect(a.page, a)).filter((r) => r !== null);
    if (rects.length === 0) return null;
    const left = Math.min(...rects.map((r) => r.left));
    const top = Math.min(...rects.map((r) => r.top));
    return new DOMRect(left, top, Math.max(...rects.map((r) => r.right)) - left, Math.max(...rects.map((r) => r.bottom)) - top);
  };
  const union = (a: DOMRect | null, b: DOMRect | null): DOMRect | null => {
    if (!a || !b) return a ?? b;
    const left = Math.min(a.left, b.left);
    const top = Math.min(a.top, b.top);
    return new DOMRect(left, top, Math.max(a.right, b.right) - left, Math.max(a.bottom, b.bottom) - top);
  };
  const floating = new FloatingToolbar(element("semantic").parentElement as HTMLElement,
    { selectionRect: () => union(editor.selectionRect(), objectRect()) }, element("pages"), () => editor.focus());
  const readObject = async () => {
    const at = objectKey();
    if (!at || object?.key === at.key) return;
    const areas = await host.client.sourceAreas(at.token, at.path, at.range.start, at.range.end).catch(() => null);
    if (objectKey()?.key !== at.key || areas === null) return;
    object = { key: at.key, areas };
    floating.schedule();
  };
  const placed = () => {
    floating.schedule();
    void readObject();
  };
  stops.push(toolbar.subscribe(refusal(toolbar)), toolbar.subscribe(placed), session.subscribe(placed),
    () => toolbar.dispose(), () => floating.dispose());
  setModel("semantic", toolbar);
  void toolbar.refresh();
}
