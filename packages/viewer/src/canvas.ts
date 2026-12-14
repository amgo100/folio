// Canvases the viewer draws on and keeps masks in: a DOM canvas where
// there is a document, else an OffscreenCanvas (a worker).

/** A canvas a viewer draws on: a DOM canvas or an OffscreenCanvas. */
export type AnyCanvas = HTMLCanvasElement | OffscreenCanvas;
/** A 2D context of either kind of canvas. */
export type Context2D = CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D;

/** A new canvas of the given size in pixels. */
export function createCanvas(width: number, height: number): AnyCanvas {
  if (typeof document !== "undefined") {
    const canvas = document.createElement("canvas");
    canvas.width = width;
    canvas.height = height;
    return canvas;
  }
  return new OffscreenCanvas(width, height);
}

/** The 2D context of a canvas. */
export function context(canvas: AnyCanvas): Context2D {
  const ctx = canvas.getContext("2d") as Context2D | null;
  if (!ctx) throw new Error("the canvas has no 2D context");
  return ctx;
}

/** A colour as CSS. */
export const css = (c: { r: number; g: number; b: number; a: number }): string =>
  `rgba(${c.r},${c.g},${c.b},${c.a / 255})`;
