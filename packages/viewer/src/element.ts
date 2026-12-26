// `<folio-page>`: a framework-free web component that draws one page or
// step, sized by its host, from lists and glyphs a transport gives it, with
// an editor's overlay on a canvas of its own above it. It handles no keys.

import type { Resources } from "./draw.js";
import { GlyphCache, type GlyphRequest } from "./glyphs.js";
import { type Hit, hitTest, type SourceHit, sourceAt } from "./hit.js";
import { type FigureLoader, ImageCache } from "./images.js";
import { OverlayView } from "./overlay.js";
import { PageView, type Painted } from "./page.js";
import { PortTransport } from "./port.js";
import { decode, DecodeError, type DisplayList, type Overlay, type Point, withSpans } from "./wire.js";

/** The event a `<folio-page>` fires after each paint, its detail a `PaintedDetail`. */
export const PAINTED_EVENT = "folio-painted";

/** What a paint drew (`Painted`), and when: `performance.now()` once the canvas was drawn. */
export interface PaintedDetail extends Painted {
  time: number;
}

/** Draws a page or step at the width its host gives it. */
export class FolioPageElement extends HTMLElement {
  private readonly canvasEl: HTMLCanvasElement;
  private readonly overlayView: OverlayView;
  private view: PageView | null = null;
  private transport: PortTransport | null = null;
  private resize: ResizeObserver | null = null;
  private frame = 0;
  private pending: DisplayList | null = null;

  constructor() {
    super();
    const root = this.attachShadow({ mode: "open" });
    const style = document.createElement("style");
    style.textContent = ":host{display:block;position:relative}canvas{display:block;width:100%;height:auto}"
      + ".overlay{position:absolute;left:0;top:0;height:100%;pointer-events:none}";
    this.canvasEl = document.createElement("canvas");
    this.canvasEl.setAttribute("part", "canvas");
    const overlay = document.createElement("canvas");
    overlay.className = "overlay";
    overlay.setAttribute("part", "overlay");
    this.overlayView = new OverlayView(overlay, { pixelRatio: window.devicePixelRatio || 1 });
    root.append(style, this.canvasEl, overlay);
  }

  connectedCallback(): void {
    this.resize = new ResizeObserver(() => this.schedule());
    this.resize.observe(this);
  }

  disconnectedCallback(): void {
    this.resize?.disconnect();
    this.resize = null;
  }

  /**
   * Draws with glyphs from `request` and figures from `figures`: for hosts
   * with a transport of their own.
   */
  useSource(request: GlyphRequest, figures?: FigureLoader): void {
    const redraw = () => this.schedule();
    const glyphs = new GlyphCache({ request, onChange: redraw });
    const images = new ImageCache(redraw, figures);
    this.view = new PageView(this.canvasEl, { glyphs, images }, redraw);
    if (this.pending) this.show(this.pending);
  }

  /** Draws what the core at the other end of `port` sends (`port.ts`). */
  set port(port: MessagePort | null) {
    this.transport?.close();
    this.transport = null;
    if (!port) return;
    const transport = new PortTransport(port);
    this.transport = transport;
    transport.onList = (bytes) => {
      const message = decode(bytes);
      if (message.kind === "list") this.show(message.list);
      else if (message.kind === "overlay") this.overlay = message.overlay;
      else if (message.kind === "spans" && this.pending) {
        // A port keeps its messages in order, so a span map is the list's
        // that came before it; one that does not fit it is dropped.
        try {
          withSpans(this.pending, message.spans);
        } catch (e) {
          if (!(e instanceof DecodeError)) throw e;
        }
      }
    };
    this.useSource(transport.glyphs);
  }

  /**
   * Paints now what waits for the next animation frame, as a host that
   * shows a list from its own frame callback does, so that the page is in
   * the frame the host draws and not the one after.
   */
  paintNow(): void {
    if (!this.frame) return;
    cancelAnimationFrame(this.frame);
    this.frame = 0;
    this.paint();
  }

  /** Shows a decoded list. */
  show(list: DisplayList): void {
    this.pending = list;
    if (!this.view) return;
    this.view.setList(list);
    this.schedule();
  }

  /** The list shown, or null before the first. */
  get list(): DisplayList | null {
    return this.pending;
  }

  /**
   * The editor's overlay drawn over the page: caret, selection, handles
   * and marks (`overlay.ts`). Setting it draws the overlay again, not the
   * page.
   */
  set overlay(overlay: Overlay | null) {
    this.overlayView.overlay = overlay;
    this.paintOverlay();
  }

  get overlay(): Overlay | null {
    return this.overlayView.overlay;
  }

  /** What it draws glyphs and images from, or null before it has a source. */
  get resources(): Resources | null {
    return this.view?.resources ?? null;
  }

  /** The scale it draws a list at, in canvas pixels per point. */
  scaleOf(list: DisplayList): number {
    return ((this.clientWidth || list.width) / list.width) * (window.devicePixelRatio || 1);
  }

  /** A point of the viewport (`clientX`, `clientY`) as a point of the page, in points. */
  pointAt(clientX: number, clientY: number): Point | null {
    const list = this.pending;
    if (!list) return null;
    const box = this.canvasEl.getBoundingClientRect();
    if (!(box.width > 0 && box.height > 0)) return null;
    return {
      x: ((clientX - box.left) / box.width) * list.width,
      y: ((clientY - box.top) / box.height) * list.height,
    };
  }

  /** The items and glyphs at a point of the viewport, topmost first (`hitTest`). */
  hitTest(clientX: number, clientY: number): Hit[] {
    const at = this.pointAt(clientX, clientY);
    return at && this.pending ? hitTest(this.pending, at.x, at.y) : [];
  }

  /** The source a point of the viewport shows (`sourceAt`), for a host to resolve. */
  sourceAt(clientX: number, clientY: number): SourceHit | null {
    const at = this.pointAt(clientX, clientY);
    return at && this.pending ? sourceAt(this.pending, at.x, at.y) : null;
  }

  private paintOverlay(): void {
    const list = this.pending;
    if (!list) return;
    this.overlayView.draw(list.width, list.height, this.scaleOf(list));
  }

  private schedule(): void {
    if (this.frame) return;
    this.frame = requestAnimationFrame(() => {
      this.frame = 0;
      this.paint();
    });
  }

  private paint(): void {
    const view = this.view;
    const list = view?.list;
    if (!view || !list) return;
    const painted: Painted = view.draw(this.scaleOf(list));
    this.paintOverlay();
    const detail: PaintedDetail = { ...painted, time: performance.now() };
    this.dispatchEvent(new CustomEvent<PaintedDetail>(PAINTED_EVENT, { detail }));
  }
}

/** Defines `<folio-page>` (or `name`) once. */
export function defineFolioPage(name = "folio-page"): void {
  if (!customElements.get(name)) customElements.define(name, FolioPageElement);
}
