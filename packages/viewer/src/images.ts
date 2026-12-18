// Images: raster images decoded from the bytes in a list, figures (SVG and
// PDF) from wherever the host gets the SVG the core makes of them.

import { RETRY_AFTER } from "./glyphs.js";
import { contentHash, type ImageItem } from "./wire.js";

/** What an image is drawn from. */
export type ImageSource = ImageBitmap | HTMLImageElement | HTMLCanvasElement | OffscreenCanvas;

/**
 * Where `draw` finds images: the source to draw, undefined while it is not
 * ready (the page is drawn again when it is), null when it cannot be shown.
 */
export interface Images {
  get(item: ImageItem): ImageSource | null | undefined;
}

/** The media types of the raster formats of the format byte; 4 (SVG) and 5 (PDF) are figures. */
export const RASTER_TYPES = ["image/jpeg", "image/png", "image/webp", "image/gif"];

/**
 * A JPEG without its Exif segments (APP1 that starts with "Exif\0"), so that
 * the browser decodes its pixels as stored: the viewer turns them as the
 * item's orientation says (`drawOriented`), as the PDF writer and
 * `folio-render` do, rather than as the browser reads Exif data.
 */
export function withoutExif(bytes: Uint8Array): Uint8Array | Blob {
  if (bytes.length < 4 || bytes[0] !== 0xff || bytes[1] !== 0xd8) return bytes;
  const keep: Uint8Array[] = [bytes.subarray(0, 2)];
  let at = 2;
  let dropped = false;
  // Segments up to the start of the scan, each a marker and a length,
  // read as `folio-component` reads them for the orientation: fill bytes
  // before a marker and markers without a length are kept as they are.
  while (at + 2 <= bytes.length && bytes[at] === 0xff) {
    const marker = bytes[at + 1];
    if (marker === 0xff) {
      keep.push(bytes.subarray(at, at + 1));
      at += 1;
      continue;
    }
    if (marker === 0x01 || (marker >= 0xd0 && marker <= 0xd7)) {
      keep.push(bytes.subarray(at, at + 2));
      at += 2;
      continue;
    }
    if (marker === 0xda || marker === 0xd9 || at + 4 > bytes.length) break;
    const end = at + 2 + Math.max(2, (bytes[at + 2] << 8) | bytes[at + 3]);
    if (end > bytes.length) break;
    const exif = marker === 0xe1 && end - at >= 10 && bytes[at + 4] === 0x45
      && bytes[at + 5] === 0x78 && bytes[at + 6] === 0x69 && bytes[at + 7] === 0x66
      && bytes[at + 8] === 0;
    if (exif) dropped = true;
    else keep.push(bytes.subarray(at, end));
    at = end;
  }
  if (!dropped) return bytes;
  keep.push(bytes.subarray(at));
  return new Blob(keep as BlobPart[]);
}

/** Decodes a raster item's bytes (format 0–3) into a bitmap. */
export function decodeRaster(item: ImageItem): Promise<ImageBitmap> {
  const type = RASTER_TYPES[item.format];
  const bytes = item.format === 0 ? withoutExif(item.bytes) : item.bytes;
  return createImageBitmap(new Blob([bytes as BlobPart], { type }));
}

/**
 * Loads a figure (format 4, SVG, or 5, PDF) by its content hash: resolves to
 * what to draw, or null when it cannot be shown; rejects on a failure that
 * may pass (the network, the core), after which the cache asks again.
 */
export type FigureLoader = (key: string, format: number) => Promise<ImageSource | null>;

/** How many times a figure is asked for again after a failure that may pass. */
export const IMAGE_RETRIES = 3;

type Entry = { source: ImageSource | null } | { pending: object };

/**
 * A cache of a viewer's images by content hash: rasters decoded from their
 * bytes, figures through a loader, or left out where there is none. Bytes a
 * list left out as known are found by their key among those seen before. A
 * figure that fails to load is asked for again after `RETRY_AFTER`, waiting
 * twice as long each time, `IMAGE_RETRIES` times; after that, when the host
 * calls `retryFailed`, as a viewer does with each revision.
 */
export class ImageCache implements Images {
  private entries = new Map<string, Entry>();
  private bytes = new Map<string, Uint8Array>();
  private failures = new Map<string, number>();
  // The keys of the SVG figures, whose text the core sets in the fonts of SVG text.
  private svg = new Set<string>();

  constructor(private readonly onChange: () => void, private readonly figures?: FigureLoader) {}

  get(item: ImageItem): ImageSource | null | undefined {
    if (item.key === null) item.key = contentHash(item.bytes);
    const key = item.key;
    const entry = this.entries.get(key);
    if (entry) return "pending" in entry ? undefined : entry.source;
    let bytes = item.bytes;
    if (item.known) bytes = this.bytes.get(`${key}/${item.format}`) || bytes;
    else if (bytes.length > 0) this.bytes.set(`${key}/${item.format}`, bytes);
    const request = {};
    this.entries.set(key, { pending: request });
    // Whether this request is still the one the cache waits for.
    const current = () => {
      const now = this.entries.get(key);
      return now !== undefined && "pending" in now && now.pending === request;
    };
    const settle = (source: ImageSource | null) => {
      if (!current()) {
        if (source && "close" in source) source.close();
        return;
      }
      this.entries.set(key, { source });
      this.onChange();
    };
    if (item.format < RASTER_TYPES.length) {
      // Bytes that do not decode never will.
      const decoding = bytes.length === 0 ? Promise.resolve(null) : decodeRaster({ ...item, bytes });
      decoding.then(settle, () => settle(null));
    } else if ((item.format === 4 || item.format === 5) && this.figures) {
      if (item.format === 4) this.svg.add(key);
      this.figures(key, item.format).then((source) => {
        if (current()) this.failures.delete(key);
        settle(source);
      }, () => {
        if (!current()) return;
        const failures = (this.failures.get(key) || 0) + 1;
        this.failures.set(key, failures);
        if (failures > IMAGE_RETRIES) return settle(null);
        setTimeout(() => {
          if (!current()) return;
          this.entries.delete(key);
          this.onChange();
        }, RETRY_AFTER * 2 ** (failures - 1));
      });
    } else {
      settle(null); // A format of a later version.
    }
    return undefined;
  }

  /** Forgets the figures that failed to load, so that they are asked for again when next drawn. */
  retryFailed(): void {
    for (const key of this.failures.keys()) {
      const entry = this.entries.get(key);
      if (entry && "source" in entry && entry.source === null) this.entries.delete(key);
    }
    this.failures.clear();
  }

  /**
   * Drops the SVG figures, whose text is set in the fonts of SVG text, so
   * that they are loaded again when next drawn: for when those fonts
   * change. Returns whether there were any.
   */
  dropFigures(): boolean {
    const had = this.svg.size > 0;
    for (const key of this.svg) this.drop(key);
    this.svg.clear();
    return had;
  }

  /** Drops the images whose keys `keep` does not hold. */
  prune(keep: Set<string>): void {
    for (const key of [...this.entries.keys()]) if (!keep.has(key)) this.drop(key);
    for (const key of this.bytes.keys()) if (!keep.has(key.split("/")[0])) this.bytes.delete(key);
  }

  private drop(key: string): void {
    const entry = this.entries.get(key);
    if (entry && "source" in entry && entry.source && "close" in entry.source) entry.source.close();
    this.entries.delete(key);
    this.failures.delete(key);
    this.svg.delete(key);
  }
}
