// `<folio-page>`: a framework-free web component that draws one page or
// step, sized by its host, from lists and glyphs a transport gives it. It
// handles no keys.

import { GlyphCache, type GlyphRequest } from "./glyphs.js";
import { type FigureLoader, ImageCache } from "./images.js";
import { PageView, type Painted } from "./page.js";
import { PortTransport } from "./port.js";
import { decode, type DisplayList } from "./wire.js";

/** The event a `<folio-page>` fires after each paint, its detail a `Painted`. */
export const PAINTED_EVENT = "folio-painted";

/** Draws a page or step at the width its host gives it. */
export class FolioPageElement extends HTMLElement {
  private readonly canvasEl: HTMLCanvasElement;
  private view: PageView | null = null;
  private transport: PortTransport | null = null;
  private resize: ResizeObserver | null = null;
  private frame = 0;
  private pending: DisplayList | null = null;

  constructor() {
    super();
    const root = this.attachShadow({ mode: "open" });
    const style = document.createElement("style");
    style.textContent = ":host{display:block}canvas{display:block;width:100%;height:auto}";
    this.canvasEl = document.createElement("canvas");
    this.canvasEl.setAttribute("part", "canvas");
    root.append(style, this.canvasEl);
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
    };
    this.useSource(transport.glyphs);
  }

  /** Shows a decoded list. */
  show(list: DisplayList): void {
    this.pending = list;
    if (!this.view) return;
    this.view.setList(list);
    this.schedule();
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
    const width = this.clientWidth || list.width;
    const scale = (width / list.width) * (window.devicePixelRatio || 1);
    const painted: Painted = view.draw(scale);
    this.dispatchEvent(new CustomEvent<Painted>(PAINTED_EVENT, { detail: painted }));
  }
}

/** Defines `<folio-page>` (or `name`) once. */
export function defineFolioPage(name = "folio-page"): void {
  if (!customElements.get(name)) customElements.define(name, FolioPageElement);
}
