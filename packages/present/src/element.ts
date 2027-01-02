// `<folio-slide>`: a framework-free web component that shows a window's
// step of a presentation, drawn by @folio/viewer's `<folio-page>`, with the
// blank screen and the presenter's pointer over it, and hands the pointer
// input it takes to the session through its `PresentWindow`. It handles no
// keys: the host owns the keyboard (SPEC §12.4). For browsers and bundlers;
// the rest of the package (`index.ts`) runs in Node too.

import {
  decode, type DisplayList, EffectPlayer, type EmbedElement, EmbedLayer, type EffectReport, type FigureLoader, type GlyphRequest, type Painted, type Pictures,
} from "@folio/viewer";
import { defineFolioPage, type FolioPageElement, PAINTED_EVENT } from "@folio/viewer/element";

import type { AudienceMessage, Place, PresenterMessage, Screen, StepLists } from "./protocol.ts";
import type { PresentWindow } from "./window.ts";

type Message = AudienceMessage | PresenterMessage;

/** Where a slide's glyphs and figures come from: the host's transport to its core. */
export interface SlideSource {
  glyphs: GlyphRequest;
  figures?: FigureLoader;
}

/** The event a `<folio-slide>` fires as the effects of a move play, its detail an `EffectReport`. */
export const EFFECT_EVENT = "folio-effect";

const STYLE = `
:host { display: block; position: relative; }
folio-page { display: block; width: 100%; }
folio-page.empty { visibility: hidden; }
.effects { position: absolute; left: 0; top: 0; width: 100%; height: auto; pointer-events: none; }
.effects[hidden] { display: none; }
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
 *
 * It plays the effects of a move forward, a step's or a slide's transition,
 * as `folio present` does (SPEC §11.4, #2119), once the page has what the
 * new place shows; every other move, and the place a window joins at, it
 * shows at once, with what `grow` holds enlarged there.
 *
 * In an audience window, a current view shows what is more than drawn, such
 * as a video's player, over the slide (SPEC §10.5, "Embeds"); a presenter's
 * shows its still picture.
 */
export class FolioSlideElement extends HTMLElement {
  static readonly observedAttributes = ["show", "interactive", "laser"];

  readonly #page: FolioPageElement;
  readonly #effects: EffectPlayer;
  readonly #embeds: EmbedLayer;
  readonly #blank: HTMLDivElement;
  readonly #laser: HTMLDivElement;
  #window: PresentWindow | null = null;
  #unsubscribe: (() => void) | null = null;
  #step: StepLists | null = null;
  #nextStep: StepLists | null = null;
  // The page of each that is on screen, or is next (`Place.part`).
  #part = 0;
  #nextPart = 0;
  // The place the window last showed, null until its first state.
  #place: Place | null = null;
  // The list last on screen, which the page keeps while a new one waits
  // for its glyphs.
  #visible: DisplayList | null = null;
  // What the effects do when the page shows the last place: play the move
  // to it, or hold what is grown there.
  #move: (() => boolean) | null = null;
  #painted: Uint8Array | null = null;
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
    const effects = document.createElement("canvas");
    effects.className = "effects";
    effects.setAttribute("part", "effects");
    effects.setAttribute("aria-hidden", "true");
    this.#effects = new EffectPlayer(effects, {
      resources: () => this.#page.resources,
      scale: (list) => this.#page.scaleOf(list),
      report: (detail) => {
        if (detail.kind === "transition" && detail.phase !== "middle") this.#embeds.hide(detail.phase === "start");
        this.dispatchEvent(new CustomEvent<EffectReport>(EFFECT_EVENT, { detail }));
      },
    });
    this.#embeds = new EmbedLayer((id, event) => this.#window?.send({ type: "embed", id, event }));
    this.#embeds.interactive(false);
    this.#blank = document.createElement("div");
    this.#blank.className = "blank";
    this.#blank.setAttribute("part", "blank");
    this.#laser = document.createElement("div");
    this.#laser.className = "laser";
    this.#laser.setAttribute("part", "laser");
    root.append(style, this.#page, effects, this.#embeds.element, this.#blank, this.#laser);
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
    this.#painted = window?.paintedList ?? null;
    this.#place = null;
    this.#stopEffects();
    this.#embeds.show(null);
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

  attributeChangedCallback(name: string): void {
    this.#embeds.interactive(this.hasAttribute("interactive") && !this.hasAttribute("laser"));
    if (name !== "show") return;
    this.#update();
    this.#showAtOnce();
  }

  connectedCallback(): void {
    this.#showEmbeds();
    this.#showAtOnce();
  }

  disconnectedCallback(): void {
    this.#pressed = false;
    this.#stopEffects();
    this.#embeds.show(null);
  }

  #receive(message: Message): void {
    if (message.type !== "state" || message.seq < this.#seq) return;
    this.#seq = message.seq;
    const before = { place: this.#place, step: this.#step, shown: this.#shown?.list ?? null };
    if (message.step) this.#step = message.step;
    if ("nextStep" in message && message.nextStep !== undefined) this.#nextStep = message.nextStep;
    this.#place = message.state.place;
    this.#part = message.state.place.part ?? 0;
    this.#nextPart = "next" in message.state ? message.state.next?.part ?? 0 : 0;
    // Only a painted page other than the last comes with a state.
    if (message.painted !== undefined) this.#painted = message.painted;
    this.#screen = message.screen ?? { blank: false, laser: null };
    this.#update();
    const [from, to] = [before.place, message.state.place];
    // The state a view joins its window with may bring no lists: the window
    // has them.
    if (!message.step && from) return;
    if (from && from.slide === to.slide && from.step === to.step && (from.part ?? 0) === (to.part ?? 0)) {
      // The same place of a deck opened again after an edit: what plays goes
      // on over the page as it is now, and what `grow` holds is as it says.
      if (this.#move || this.#effects.running) return;
      this.#move = this.#holdPlace;
    } else {
      // What played before goes on until the page shows the new place, which
      // may wait for its glyphs.
      this.#move = message.forward ? this.#playOf(before.place, before.step, before.shown) : null;
      if (!this.#move) {
        this.#showAtOnce();
        return;
      }
    }
    this.#playShown();
  }

  /** Runs `#move` where the page shows its place already, and is not painted again. */
  #playShown(): void {
    if (this.#shown && this.#shown.list === this.#visible) this.#playMove();
  }

  /** Starts the effects of the last move, which the page now shows, if it has any. */
  #playMove(): void {
    const play = this.#move;
    this.#move = null;
    if (play && !play()) this.#effects.stop();
  }

  /** Ends the effects, and leaves out those of the last move. */
  #stopEffects(): void {
    this.#move = null;
    this.#effects.stop();
  }

  /** Shows the place without effects: what `grow` holds there is grown once the page shows it. */
  #showAtOnce(): void {
    this.#stopEffects();
    this.#move = this.#holdPlace;
    this.#playShown();
  }

  readonly #holdPlace = (): boolean => {
    const effects = this.#window?.effects;
    const [place, step] = [this.#place, this.#step];
    if (this.show === "next" || !effects || !place || !step) return false;
    const part = place.part ?? 0;
    const list = pageOf(step, part, this.#window?.pictures);
    return !!list && this.#effects.hold(effects, part, { step: place.step, list, shown: this.#shown?.list });
  };

  /**
   * How to play the move to the place shown from the one before it, given
   * its step and the list it showed; null where it has no effects.
   */
  #playOf(from: Place | null, fromStep: StepLists | null, fromShown: DisplayList | null): (() => boolean) | null {
    const effects = this.#window?.effects;
    const to = this.#place;
    const toStep = this.#step;
    const pictures = this.#window?.pictures;
    if (this.show === "next" || !effects || !from || !to || !fromStep || !toStep) return null;
    const part = to.part ?? 0;
    if (from.slide !== to.slide) {
      // From what is on screen, which is a slide before that one's where
      // the moves outran the paints.
      const visible = this.#visible;
      if (!visible) return null;
      return () => {
        const list = pageOf(toStep, part, pictures);
        return !!list && this.#effects.playTransition(effects, part, visible,
          { step: to.step, list, shown: this.#shown?.list });
      };
    }
    if (from.step === to.step) return null;
    // What a step changes is told by the same page on the step before, both
    // as the core laid them out, whose items the effects name; it is drawn
    // as painted for their dynamic elements.
    const shown = (from.part ?? 0) === part ? fromShown : null;
    return () => {
      const list = pageOf(toStep, part, pictures);
      if (!list) return false;
      const old = pageOf(fromStep, part, pictures) ?? { ...list, items: [] };
      return this.#effects.playStep(effects, part,
        { step: from.step, list: old, shown }, { step: to.step, list, shown: this.#shown?.list });
    };
  }

  /** Shows the embeds of the audience's slide, while it is in a document. */
  #showEmbeds(): void {
    const state = this.#window?.state?.state;
    const step = this.#step;
    // A presenter's state says what comes next.
    const audience = state && !("next" in state) && this.show === "current" && this.isConnected;
    this.#embeds.show(audience && step
      ? { slide: state.place.slide, width: step.width, height: step.height, elements: state.elements as EmbedElement[],
        black: state.black ?? false }
      : null);
    this.#embeds.blank(this.#screen.blank);
  }

  #update(): void {
    this.#showEmbeds();
    const next = this.show === "next";
    const step = next ? this.#nextStep : this.#step;
    // The slide painted for its elements' views stands for the step's own
    // list; neither is decoded again while it is the same.
    const from: Uint8Array | StepLists | null = !next && this.#painted ? this.#painted : step;
    const part = next ? this.#nextPart : this.#part;
    if (this.#shown?.from !== from || this.#shown?.part !== part) {
      const pictures = this.#window?.pictures;
      const list = !from ? null
        : from instanceof Uint8Array ? listOf(from, pictures) : pageOf(from, part, pictures);
      if (list && from) {
        this.#shown = { from, part, list };
        // Its paint is timed from the state that brought it.
        this.#shownSeq = this.#seq;
        this.#receivedAt = performance.now();
        this.#page.show(list);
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
    if (painted.current && this.#shown) {
      this.#visible = this.#shown.list;
      this.#effects.showing(this.#shown.list);
      this.#playMove();
    }
    this.#effects.refresh();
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
      // Only the main button presses a control; another gives it no focus.
      if (event.button !== 0) return;
      this.#pressed = true;
      this.#page.setPointerCapture?.(event.pointerId);
    } else if (kind === "up") {
      if (!this.#pressed) return;
      this.#pressed = false;
    } else if (kind === "move" && !this.#pressed) {
      return; // Moves count while a button is down: a drag.
    }
    window.pointer(kind, event.clientX, event.clientY, viewport);
  }
}

function listOf(bytes: Uint8Array, pictures?: Pictures): DisplayList | null {
  const message = decode(bytes, pictures);
  return message.kind === "list" ? message.list : null;
}

// The pages decoded of each step a window still has.
const decoded = new WeakMap<StepLists, (DisplayList | null)[]>();

/** A page of a step as the core laid it out, decoded once. */
function pageOf(step: StepLists, part: number, pictures?: Pictures): DisplayList | null {
  let pages = decoded.get(step);
  if (!pages) decoded.set(step, pages = []);
  if (pages[part] === undefined) pages[part] = step.lists[part] ? listOf(step.lists[part], pictures) : null;
  return pages[part];
}

/** Defines `<folio-slide>` (or `name`) once. */
export function defineFolioSlide(name = "folio-slide"): void {
  if (!customElements.get(name)) customElements.define(name, FolioSlideElement);
}
