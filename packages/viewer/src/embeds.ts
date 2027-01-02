// What a live presentation's audience window shows in an element's box in
// place of its drawing (SPEC §10.5, "Embeds"): an online video's player, or
// a camera's picture.
// The element, its states and its still picture are the core's; the window
// shows the embed over the picture, brings it to the element's states, and
// reports what becomes of it.

import { cameraEmbed } from "./camera.js";
import { videoEmbed } from "./video.js";

/** An embed's fields, by name. */
export type EmbedFields = Readonly<Record<string, number | boolean | string>>;

/** What a window shows in an element's box, as the core says it. */
export interface EmbedSpec {
  /** Which kind of embed (`EMBEDS`). */
  kind: string;
  /** The radii of the box's corners in points, clockwise from the top left. */
  radii: [number, number, number, number];
  fields: EmbedFields;
}

/** An element of the slide shown, as far as its embed goes. */
export interface EmbedElement {
  id: string;
  /** Its box on the slide in points: x, y, width, height. */
  rect: [number, number, number, number];
  hidden: boolean;
  states: readonly string[];
  embed?: EmbedSpec | null;
}

/** An embed in a window. */
export interface EmbedView {
  readonly element: HTMLElement;
  /** Brings it to its element's states. */
  update(states: readonly string[]): void;
  /** Holds it while the screen is blank, and lets it go on. */
  pause(on: boolean): void;
  /** Takes it away, and gives back what it holds. */
  dispose(): void;
}

/** Makes an embed, which tells its element what became of it in a word of its kind; null if it cannot. */
export type EmbedFactory = (fields: EmbedFields, report: (word: string) => void) => EmbedView | null;

/** The kinds of embeds a window can show. It shows the still picture of any other. */
export const EMBEDS: Readonly<Record<string, EmbedFactory>> = { video: videoEmbed, camera: cameraEmbed };

/** The place a window shows: the slide's size in points and its elements. */
export interface EmbedPlace {
  /** The slide: an embed is made again when its slide is come back to. */
  slide: number;
  width: number;
  height: number;
  elements: readonly EmbedElement[];
  /** Whether the step is black (`#blackout`): the slide's embeds wait, unseen, and go on after it. */
  black?: boolean;
}

/**
 * The embeds of the slide shown, in a layer over its page. It is as wide as
 * the element it is put in, which holds the page at its top left. Presses
 * on an embed are the embed's own; the keys stay with the presentation.
 */
export class EmbedLayer {
  readonly element: HTMLElement;
  readonly #report: (id: string, word: string) => void;
  readonly #shown = new Map<string, { view: EmbedView; box: HTMLElement; key: string }>();
  #blank = false;
  #black = false;

  constructor(report: (id: string, word: string) => void) {
    this.#report = report;
    const layer = this.element = document.createElement("div");
    layer.className = "embeds";
    Object.assign(layer.style, {
      position: "absolute", left: "0", top: "0", width: "100%", overflow: "hidden",
      pointerEvents: "none", containerType: "inline-size",
    });
  }

  /** Shows a place's embeds, or none. */
  show(place: EmbedPlace | null): void {
    const { width = 0, height = 0 } = place ?? {};
    this.#hold(this.#blank, place?.black ?? false);
    if (place?.black) {
      for (const [id, { view, box, key }] of this.#shown) {
        if (key.startsWith(`${place.slide} `)) continue;
        this.#shown.delete(id);
        view.dispose();
        box.remove();
      }
      return;
    }
    const elements = width > 0 && height > 0 ? place!.elements.filter((e) => e.embed && !e.hidden) : [];
    const keyed = new Map(elements.map((e) => [e.id, `${place!.slide} ${JSON.stringify(e.embed)}`]));
    for (const [id, { view, box, key }] of this.#shown) {
      if (keyed.get(id) === key) continue;
      this.#shown.delete(id);
      view.dispose();
      box.remove();
    }
    if (elements.length) {
      this.element.style.aspectRatio = `${width} / ${height}`;
      window.addEventListener("blur", this.#keepKeys);
    } else {
      window.removeEventListener("blur", this.#keepKeys);
    }
    for (const { id, rect: [x, y, w, h], states, embed } of elements) {
      let shown = this.#shown.get(id);
      if (!shown) {
        const { kind, fields } = embed!;
        const make = Object.hasOwn(EMBEDS, kind) ? EMBEDS[kind] : null;
        const view = make?.(fields, (word) => this.#report(id, word));
        if (!view) continue;
        const box = document.createElement("div");
        Object.assign(box.style, { position: "absolute", overflow: "hidden" });
        Object.assign(view.element.style, { display: "block", width: "100%", height: "100%", border: "0", pointerEvents: "auto" });
        box.dataset.id = id;
        box.append(view.element);
        this.element.append(box);
        shown = { view, box, key: keyed.get(id)! };
        this.#shown.set(id, shown);
        view.pause(this.#blank || this.#black);
      }
      Object.assign(shown.box.style, {
        left: `${(x / width) * 100}%`,
        top: `${(y / height) * 100}%`,
        width: `${(w / width) * 100}%`,
        height: `${(h / height) * 100}%`,
        // In the layer's own widths, as the page scales.
        borderRadius: embed!.radii.map((r) => `${(r / width) * 100}cqw`).join(" "),
      });
      shown.view.update(states);
    }
  }

  /** Holds the embeds while the screen is blank. */
  blank(on: boolean): void {
    this.#hold(on, this.#black);
  }

  #hold(blank: boolean, black: boolean): void {
    const was = this.#blank || this.#black;
    this.#blank = blank;
    this.#black = black;
    this.element.style.display = black ? "none" : "";
    if (was === (blank || black)) return;
    for (const { view } of this.#shown.values()) view.pause(!was);
  }

  /** Hides them, as while a slide's transition plays; they stay as they are. */
  hide(on: boolean): void {
    this.element.style.opacity = on ? "0" : "";
  }

  /** Whether presses reach the embeds, or go to the slide under them. */
  interactive(on: boolean): void {
    this.element.inert = !on;
  }

  /**
   * A press in a frame gives it the keyboard, and with it the keys that
   * move the deck: they are taken back at once.
   */
  readonly #keepKeys = (): void => {
    // The frame has the focus only after the event.
    setTimeout(() => {
      const root = this.element.getRootNode() as Document | ShadowRoot;
      const focused = root.activeElement;
      if (!(focused instanceof HTMLIFrameElement) || !this.element.contains(focused)) return;
      focused.blur();
      window.focus();
    });
  };
}
