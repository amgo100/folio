// A transport over a MessagePort, so that a viewer draws what a core in a
// worker, a utility process or another window sends, without a server.
//
// The core posts:
//   { type: "list", bytes }            a display list (wire format) to show,
//                                      or a span map alone for the list
//                                      sent before it
//   { type: "glyphs", id, bytes }      an answer: a glyph message, or null
//                                      when the core has no such font
// The viewer posts:
//   { type: "glyphs", id, font, size, glyphs }   a request, `glyphs` as
//                                                 `id.sub` strings

import type { GlyphRequest } from "./glyphs.js";

/** A message from the core to a viewer. */
export type CoreMessage =
  | { type: "list"; bytes: Uint8Array }
  | { type: "glyphs"; id: number; bytes: Uint8Array | null };

/** A message from a viewer to the core. */
export type ViewerMessage = { type: "glyphs"; id: number; font: number; size: number; glyphs: string[] };

/** The viewer's end of a port: glyph requests out, lists and answers in. */
export class PortTransport {
  private next = 1;
  private waiting = new Map<number, (bytes: Uint8Array | null) => void>();
  /** Called with each display list the core sends. */
  onList: (bytes: Uint8Array) => void = () => {};

  constructor(private readonly port: MessagePort) {
    port.onmessage = (event: MessageEvent<CoreMessage>) => {
      const message = event.data;
      if (message.type === "list") this.onList(message.bytes);
      else if (message.type === "glyphs") {
        const resolve = this.waiting.get(message.id);
        this.waiting.delete(message.id);
        resolve?.(message.bytes);
      }
    };
  }

  /** Glyph requests over the port, for a `GlyphCache`. */
  readonly glyphs: GlyphRequest = (font, size, glyphs) => new Promise((resolve) => {
    const id = this.next++;
    this.waiting.set(id, resolve);
    const message: ViewerMessage = { type: "glyphs", id, font, size, glyphs };
    this.port.postMessage(message);
  });

  /** Stops listening. */
  close(): void {
    this.port.onmessage = null;
    this.port.close();
  }
}
