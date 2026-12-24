// `<folio-slide>`: a framework-free web component that shows a window's
// step of a presentation, drawn by @folio/viewer's `<folio-page>`, with the
// blank screen and the presenter's pointer over it, and hands the pointer
// input it takes to the session through its `PresentWindow`. It handles no
// keys: the host owns the keyboard (SPEC §12.4). For browsers and bundlers;
// the rest of the package (`index.ts`) runs in Node too.

import { contentHash, decode, type DisplayList, type FigureLoader, type GlyphRequest, type Painted } from "@folio/viewer";
import { defineFolioPage, type FolioPageElement, PAINTED_EVENT } from "@folio/viewer/element";

import type { AudienceMessage, PresenterMessage, Screen, StepLists } from "./protocol.ts";
import type { PresentWindow } from "./window.ts";

type Message = AudienceMessage | PresenterMessage;

/** Where a slide's glyphs and figures come from: the host's transport to its core. */
export interface SlideSource {
  glyphs: GlyphRequest;
  figures?: FigureLoader;
}

const STYLE = `
:host { display: block; position: relative; }
folio-page { display: block; width: 100%; }
folio-page.empty { visibility: hidden; }
.blank { position: absolute; inset: 0; background: #000; display: none; }
.blank.on { display: block; }
.laser { position: absolute; width: 12px; height: 12px; margin: -6px 0 0 -6px; border-radius: 50%;
  background: rgba(230, 20, 20, 0.85); box-shadow: 0 0 6px 2px rgba(230, 20, 20, 0.5);
  pointer-events: none; display: none; }
.laser.on { display: block; }
`;

/**
 * Shows the page of the step a `PresentWindow` is at (`show="current"`, the
 * default) or, in a presenter window, what the next press shows
 * (`show="next"`), sized by its host.
 * With `interactive`, pointer input on it goes to the slide's elements;
 * with `laser`, it moves the presenter's pointer instead. A current view
 * reports its paint times to the session's frame budget unless
 * `no-frames` is set.
 */
export class FolioSlideElement extends HTMLElement {
  static readonly observedAttributes = ["show"];

  readonly #page: FolioPageElement;
  readonly #blank: HTMLDivElement;
  readonly #laser: HTMLDivElement;
  #window: PresentWindow | null = null;
  #unsubscribe: (() => void) | null = null;
  #step: StepLists | null = null;
  #nextStep: StepLists | null = null;
  // The page of each that is on screen, or is next (`Place.part`).
  #part = 0;
  #nextPart = 0;
  #painted: Uint8Array | null = null;
  #paintedKey: string | null = null;
  #shown: { from: object; part: number; list: DisplayList } | null = null;
  #screen: Screen = { blank: false, laser: null };
  #seq = -1;
  #receivedAt = 0;
  #shownSeq = -1;
  #reported = -1;
  #pressed = false;

  constructor() {
    super();
    defineFolioPage();
    const root = this.attachShadow({ mode: "open" });
    const style = document.createElement("style");
    style.textContent = STYLE;
    this.#page = document.createElement("folio-page") as FolioPageElement;
    this.#page.setAttribute("part", "page");
    this.#blank = document.createElement("div");
    this.#blank.className = "blank";
    this.#blank.setAttribute("part", "blank");
    this.#laser = document.createElement("div");
    this.#laser.className = "laser";
    this.#laser.setAttribute("part", "laser");
    root.append(style, this.#page, this.#blank, this.#laser);
    this.#page.addEventListener(PAINTED_EVENT, (event) => this.#onPainted((event as CustomEvent<Painted>).detail));
    for (const kind of ["down", "move", "up", "click"] as const) {
      this.#page.addEventListener(kind === "click" ? "click" : `pointer${kind}`, (event) =>
        this.#onPointer(kind, event as PointerEvent));
    }
    this.#page.addEventListener("pointerleave", () => {
      if (this.hasAttribute("laser")) this.#window?.laser();
    });
  }

  /** Which step it shows: the window's (`current`) or the next (`next`, presenters only). */
  get show(): "current" | "next" {
    return this.getAttribute("show") === "next" ? "next" : "current";
  }

  /** The window whose step it shows and whose input it sends. */
  get presentWindow(): PresentWindow | null {
    return this.#window;
  }

  set presentWindow(window: PresentWindow | null) {
    this.#unsubscribe?.();
    this.#unsubscribe = null;
    this.#window = window;
    this.#seq = -1;
    this.#step = window?.step ?? null;
    this.#nextStep = window?.nextStep ?? null;
    this.#painted = null;
    this.#paintedKey = null;
    if (!window) return;
    this.#unsubscribe = window.subscribe((message) => this.#receive(message as Message));
    const state = window.state;
    if (state) this.#receive(state as Message);
  }

  /** Where the glyphs and figures of the slide come from. */
  set source(source: SlideSource | null) {
    if (source) this.#page.useSource(source.glyphs, source.figures);
  }

  /** The list shown, or null before the first. */
  get list(): DisplayList | null {
    return this.#shown?.list ?? null;
  }

  /** The screen it shows over the slide. */
  get screen(): Screen {
    return this.#screen;
  }

  attributeChangedCallback(): void {
    this.#update();
  }

  disconnectedCallback(): void {
    this.#pressed = false;
  }

  #receive(message: Message): void {
    if (message.type !== "state" || message.seq < this.#seq) return;
    this.#seq = message.seq;
    if (message.step) this.#step = message.step;
    if ("nextStep" in message && message.nextStep !== undefined) this.#nextStep = message.nextStep;
    this.#part = message.state.place.part ?? 0;
    this.#nextPart = "next" in message.state ? message.state.next?.part ?? 0 : 0;
    // A painted slide comes with every state, copied: it is the one shown
    // while its bytes are the same.
    const painted = message.painted ?? null;
    const key = painted ? `${painted.length}/${contentHash(painted)}` : null;
    if (key !== this.#paintedKey) {
      this.#painted = painted;
      this.#paintedKey = key;
    }
    this.#screen = message.screen ?? { blank: false, laser: null };
    this.#update();
  }

  #update(): void {
    const next = this.show === "next";
    const step = next ? this.#nextStep : this.#step;
    // The slide painted for its elements' views stands for the step's own
    // list; neither is decoded again while it is the same.
    const from: Uint8Array | StepLists | null = !next && this.#painted ? this.#painted : step;
    const part = next ? this.#nextPart : this.#part;
    if (this.#shown?.from !== from || this.#shown?.part !== part) {
      const bytes = !from ? null : from instanceof Uint8Array ? from : from.lists[part] ?? null;
      const message = bytes ? decode(bytes) : null;
      if (message?.kind === "list" && from) {
        this.#shown = { from, part, list: message.list };
        // Its paint is timed from the state that brought it.
        this.#shownSeq = this.#seq;
        this.#receivedAt = performance.now();
        this.#page.show(message.list);
      } else {
        // Nothing to show: the next step at the deck's end.
        this.#shown = null;
      }
    }
    this.#page.classList.toggle("empty", !this.#shown);
    if (!this.#shown) {
      this.#blank.classList.remove("on");
      this.#laser.classList.remove("on");
      return;
    }
    const screen = next ? { blank: false, laser: null } : this.#screen;
    this.#blank.classList.toggle("on", screen.blank);
    const list = this.#shown.list;
    this.#laser.classList.toggle("on", screen.laser !== null);
    if (screen.laser && list.width > 0 && list.height > 0) {
      this.#laser.style.left = `${(screen.laser[0] / list.width) * 100}%`;
      this.#laser.style.top = `${(screen.laser[1] / list.height) * 100}%`;
    }
  }

  #onPainted(painted: Painted): void {
    const window = this.#window;
    if (!window || this.show === "next" || this.hasAttribute("no-frames")) return;
    // Each list shown is reported once, against the state that brought it.
    if (!painted.current || !this.#shown || this.#reported === this.#shownSeq) return;
    this.#reported = this.#shownSeq;
    window.painted(Math.round((performance.now() - this.#receivedAt) * 1000), !painted.holes, this.#shownSeq);
  }

  #onPointer(kind: "down" | "move" | "up" | "click", event: PointerEvent): void {
    const window = this.#window;
    if (!window || this.show === "next") return;
    const box = this.#page.getBoundingClientRect();
    const viewport = { x: box.left, y: box.top, width: box.width, height: box.height };
    if (this.hasAttribute("laser")) {
      if (kind === "move" || kind === "down") window.laser(event.clientX, event.clientY, viewport);
      return;
    }
    if (!this.hasAttribute("interactive")) return;
    if (kind === "down") {
      this.#pressed = true;
      this.#page.setPointerCapture?.(event.pointerId);
    } else if (kind === "up") {
      this.#pressed = false;
    } else if (kind === "move" && !this.#pressed) {
      return; // Moves count while a button is down: a drag.
    }
    window.pointer(kind, event.clientX, event.clientY, viewport);
  }
}

/** Defines `<folio-slide>` (or `name`) once. */
export function defineFolioSlide(name = "folio-slide"): void {
  if (!customElements.get(name)) customElements.define(name, FolioSlideElement);
}
