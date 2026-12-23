// @folio/graphic-editor: the graphic editor of Folio's editor (SPEC §9.6,
// §12.4), headless. A drawing is read by the core as parts with their
// outlines, points and the rule that styles each; a pointer selects a
// part and drags its points, the whole part or its label, written back to
// the source as clean coordinates or a `label-position` override.

export type {
  ByteRange,
  EditEvent,
  Graphic,
  GraphicOp,
  GraphicPart,
  GraphicPoint,
  NewPrimitive,
  OwnPoint,
  PagePoint,
  PageRect,
  PartRule,
  Replacement,
  StyleChange,
} from "./types.ts";
export { addonGraphicCore } from "./core.ts";
export type { AddonEditor, AddonProject, GraphicBuild, GraphicCore } from "./core.ts";
export { BASELINE_REACH, distance, fromPage, hitsPart, holds, ownAt, partAt, pointAt, snap, toPage } from "./geometry.ts";
export { GraphicEditor, mapOffset, primitiveOf } from "./editor.ts";
export { describePart, graphicOverlay } from "./overlay.ts";
export type { GraphicMark, GraphicOverlay, GraphicOverlayOptions } from "./overlay.ts";
export type { Draft, Drag, GraphicEditorOptions, GraphicEditorState, Tool } from "./editor.ts";
