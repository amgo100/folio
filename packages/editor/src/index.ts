// @folio/editor: editing on Folio's page view (SPEC §12.4). Three layers:
// the headless core (`EditorSession`, `CaretMap`, the `EditorCore` a host
// serves and `EditorInput`, which takes EditContext input), the
// framework-free web component `<folio-editor>` (`./element`), and a thin
// React wrapper (`./react`).

export * from "./text.ts";
export * from "./caret.ts";
export * from "./core.ts";
export * from "./session.ts";
export * from "./input.ts";
export * from "./handles.ts";
