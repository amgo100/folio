// What the graphic editor needs of a Folio core: the drawing around an
// offset as a build lays it out, drags as transactions, the change a label
// drag makes and source edits. `addonGraphicCore` makes one from
// `folio-node`'s `Project` and `Editor` (API 0.2.18); a host whose core is
// in another process forwards the same four calls.

import type { ByteRange, EditEvent, Graphic, GraphicOp, StyleChange } from "./types.ts";

/** The build a graphic is read in; a version of a shuffled paper from API 0.2.27. */
export interface GraphicBuild { target: string; variant: string | null; version?: string | null }

/** A Folio core as the graphic editor uses it. Calls may answer at once or as promises. */
export interface GraphicCore {
  /** The drawing written around byte `at` of `path`, or null. */
  graphic(path: string, at: number): Graphic | null | Promise<Graphic | null>;
  /** One drag as a transaction, merged into the last step of `group` if given. */
  edit(path: string, label: string, op: GraphicOp, group?: number): EditEvent | Promise<EditEvent>;
  /** The change that sets part `part`'s `label-position` to where its label was dragged. */
  label(path: string, at: number, part: number, x: number, y: number): StyleChange | Promise<StyleChange>;
  /** Replaces source bytes, as the source pane types: how a style change is made. */
  editSource(path: string, label: string, range: ByteRange, text: string, group?: number): EditEvent | Promise<EditEvent>;
  /**
   * Optional: makes a change of several files as one undo step, its files
   * in the order given, answering their editing events; nothing is made
   * where it fails. Without it, each file is an `editSource` of its own.
   */
  change?(label: string, change: StyleChange): EditEvent[] | Promise<EditEvent[]>;
}

/** The parts of `folio-node`'s `Project` the graphic editor calls. */
export interface AddonProject {
  graphic(target: string, variant: string | null, path: string, at: number, version?: string | null): unknown;
  graphicLabel(target: string, variant: string | null, path: string, at: number, part: number, x: number, y: number,
    version?: string | null): unknown;
}

/** The parts of `folio-node`'s `Editor` the graphic editor calls. */
export interface AddonEditor {
  graphicEdit(project: unknown, path: string, label: string, op: unknown, group?: number | null): unknown;
  transact(project: unknown, path: string, label: string, ops: unknown, group?: number | null): unknown;
}

/** A core on `folio-node`'s addon, reading drawings in `build`. */
export function addonGraphicCore(project: AddonProject, editor: AddonEditor, build: GraphicBuild): GraphicCore {
  return {
    graphic: (path, at) => project.graphic(build.target, build.variant, path, at, build.version ?? null) as Graphic | null,
    edit: (path, label, op, group) => editor.graphicEdit(project, path, label, op, group ?? null) as EditEvent,
    label: (path, at, part, x, y) =>
      project.graphicLabel(build.target, build.variant, path, at, part, x, y, build.version ?? null) as StyleChange,
    editSource: (path, label, range, text, group) =>
      editor.transact(project, path, label, [{ op: "editSource", range, text }], group ?? null) as EditEvent,
  };
}
