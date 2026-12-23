// The shapes `folio-node`'s `Project.graphic`, `Project.graphicLabel` and
// `Editor.graphicEdit` answer and take (API 0.2.18, SPEC §9.6, #156).
// Offsets are bytes of the source's UTF-8 text; places on a page are in
// points from its top-left corner; a drawing's coordinates are in its
// units, `y` growing upwards.

/** Bytes of a source. */
export interface ByteRange { start: number; end: number }

/** A place on a page, in points. */
export interface PagePoint { x: number; y: number }

/** A box on a page, in points. */
export interface PageRect { x: number; y: number; width: number; height: number }

/** A point a primitive's call writes. */
export interface GraphicPoint {
  /** Its coordinates in the drawing's units. */
  at: [number, number];
  /** Where it stands on the page. */
  page: PagePoint;
  /** Its bytes in the source. */
  range: ByteRange;
  /** Whether a drag can write it: two numbers, in a call that makes this primitive alone. */
  draggable: boolean;
}

/** The rule of the project's stylesheets that styles a part. */
export interface PartRule {
  selector: string;
  path: string | null;
  range: ByteRange | null;
  properties: string[];
}

/** A primitive of a drawing. */
export interface GraphicPart {
  element: string;
  classes: string[];
  label: string | null;
  /** The bytes of its call, where it is written in the drawing's file. */
  call: ByteRange | null;
  /** For a shape, `rect`, `circle`, `ellipse`, `polygon` or `polyline`. */
  geometry: string | null;
  /** Its line, or its shape's boundary, on the page. */
  outline: PagePoint[];
  closed: boolean;
  labelBox: PageRect | null;
  points: GraphicPoint[];
  /** Whether it can be dragged whole. */
  movable: boolean;
  /**
   * Whether it can be deleted: written once in the drawing's own body, not
   * by a function, loop or `#let` (API 0.2.37; taken as true where a core
   * does not say, which then refuses the edit itself).
   */
  deletable?: boolean;
  /** The rules of the project's stylesheets that style it, highest priority first. */
  rules: PartRule[];
}

/** A point of a drawing's own (SPEC §7.1): its centre, or where its baseline starts. */
export interface OwnPoint {
  /** Its coordinates in the drawing's units. */
  at: [number, number];
  /** Where it stands on the page. */
  page: PagePoint;
  /** Whether the drawing's call gives it; else it is the middle or the foot of its box. */
  written: boolean;
  /** Whether a drag can write it. */
  draggable: boolean;
}

/** A drawing as an editor edits it (`Project.graphic`). */
export interface Graphic {
  path: string;
  /** The bytes of its `#draw` call. */
  call: ByteRange;
  page: number;
  frame: PageRect;
  /** Where its point `(0, 0)` stands on the page. */
  origin: PagePoint;
  /** The length of its units in points, along `x` and `y`. */
  unit: [number, number];
  /** The grid drags snap to, in its units. */
  grid: [number, number];
  parts: GraphicPart[];
  /**
   * Whether it takes new parts: its call is written once, not in a
   * function, loop or `#let` that may make it more than once (API 0.2.37;
   * taken as true where a core does not say).
   */
  extendable?: boolean;
  /** Its own centre (API 0.2.53). */
  center?: OwnPoint;
  /** Its own baseline, at the left of its box (API 0.2.53). */
  baseline?: OwnPoint;
}

/** A primitive a drawing gains, in its units (API 0.2.37). */
export type NewPrimitive =
  | { kind: "rect"; from: [number, number]; to: [number, number] }
  | { kind: "circle"; centre: [number, number]; radius: number }
  | { kind: "path"; points: [number, number][] }
  | { kind: "arrow"; from: [number, number]; to: [number, number] }
  | { kind: "label"; at: [number, number]; text: string };

/** One drag, or a primitive added or taken away (`Editor.graphicEdit`; `add` and `delete` from API 0.2.37), or the drawing's own centre or baseline set (API 0.2.53). */
export type GraphicOp =
  | { op: "setPoint"; point: ByteRange; x: number; y: number }
  | { op: "move"; call: ByteRange; dx: number; dy: number }
  | { op: "add"; draw: ByteRange; primitive: NewPrimitive }
  | { op: "delete"; call: ByteRange }
  | { op: "setCenter"; draw: ByteRange; x: number; y: number }
  | { op: "setBaseline"; draw: ByteRange; y: number };

/** One replacement of an edit, in the text before it. */
export interface Replacement { start: number; end: number; text: string }

/** What a call that changed a buffer did (`folio-node`'s `EditEvent`). */
export interface EditEvent {
  path: string;
  changes: Replacement[][];
  state: { revision: number; modified: boolean; undoLabel: string | null; redoLabel: string | null };
}

/** A style change: a replacement per file, to make as source edits (`Project.graphicLabel`). */
export interface StyleChange {
  files: { path: string; range: ByteRange; text: string }[];
  label: string | null;
}
