// A window's end of its channel: sends its input to the controller and
// hands on only the latest state it receives.

import type { Pictures, SlideEffects } from "@folio/viewer";

import type { PortLike } from "./controller.ts";
import type {
  AudienceMessage,
  Command,
  PresenterMessage,
  StepLists,
  Viewport,
} from "./protocol.ts";

type Message = AudienceMessage | PresenterMessage;
type State = Extract<Message, { type: "state" }>;

/**
 * A window of a presentation, audience or presenter: what it draws comes
 * from the controller alone, and what its user does goes back to it.
 */
export class PresentWindow<M extends Message = Message> {
  readonly #port: PortLike;
  #seq = -1;
  #state: Extract<M, { type: "state" }> | null = null;
  #step: StepLists | null = null;
  #nextStep: StepLists | null = null;
  #effects: SlideEffects | null = null;
  #painted: Uint8Array | null = null;
  readonly #pictures = new Map<string, Uint8Array>();
  readonly #listeners = new Set<(message: M) => void>();

  constructor(port: PortLike) {
    this.#port = port;
    port.addEventListener("message", (event) => this.#receive(event.data as M));
    port.start?.();
  }

  /** The latest state, or `null` before the first. */
  get state(): Extract<M, { type: "state" }> | null {
    return this.#state;
  }

  /** The lists of the step the latest state shows. */
  get step(): StepLists | null {
    return this.#step;
  }

  /** In a presenter window, the lists of the step after the latest state's, or null at the deck's end. */
  get nextStep(): StepLists | null {
    return this.#nextStep;
  }

  /** The effects of the slide the latest state shows, or null where the core gives none. */
  get effects(): SlideEffects | null {
    return this.#effects;
  }

  /** The page shown painted for its elements' views, or null where the step's own list stands. */
  get paintedList(): Uint8Array | null {
    return this.#painted;
  }

  /**
   * The files of the pictures the window was sent, by picture id, for
   * `decode` of `@folio/viewer`: its lists name them without their bytes.
   */
  get pictures(): Pictures {
    return this.#pictures;
  }

  /** Calls `listener` with each message it keeps: newer states, the outline, errors. */
  subscribe(listener: (message: M) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  /** Sends a command. */
  send(command: Command): void {
    this.#port.postMessage(command);
  }

  /** Pointer input at a point of this window, which draws the slide in `viewport`. */
  pointer(kind: "down" | "move" | "up" | "click", x: number, y: number, viewport: Viewport): void {
    this.send({ type: "pointer", kind, x, y, viewport });
  }

  /** Blanks every window's screen, or shows it again. */
  blank(on: boolean): void {
    this.send({ type: "blank", on });
  }

  /**
   * Shows the presenter's pointer at a point of this window, which draws
   * the slide in `viewport`, or hides it (no arguments). The point is sent
   * in points of the slide, so that every window shows it at the same
   * place of the slide whatever size it draws it at.
   */
  laser(x?: number, y?: number, viewport?: Viewport): void {
    const step = this.#step;
    if (x === undefined || y === undefined || !viewport || !step
      || !(viewport.width > 0 && viewport.height > 0)) {
      this.send({ type: "laser", at: null });
      return;
    }
    const at: [number, number] = [
      ((x - viewport.x) / viewport.width) * step.width,
      ((y - viewport.y) / viewport.height) * step.height,
    ];
    this.send({ type: "laser", at });
  }

  /** Pauses the presentation's clock, runs it again or sets it back to zero (from a presenter). */
  clock(action: "pause" | "resume" | "reset"): void {
    this.send({ type: "clock", action });
  }

  /**
   * Reports how long the window took to paint a state, in microseconds:
   * the latest, or the one numbered `seq`. The session counts only paints
   * of the latest state against its budget.
   */
  painted(took: number, painted = true, seq?: number): void {
    const at = seq ?? this.#state?.seq;
    if (at !== undefined) {
      this.send({ type: "frame", seq: at, took, painted });
    }
  }

  close(): void {
    this.#port.close?.();
  }

  #receive(message: M): void {
    if (message.type === "state") {
      const state = message as State;
      // Each comes once, so none is left out with a state that is.
      for (const [id, file] of Object.entries(state.pictures ?? {})) this.#pictures.set(id, file);
      if (state.seq < this.#seq) return;
      this.#seq = state.seq;
      this.#state = state as Extract<M, { type: "state" }>;
      if (state.step) this.#step = state.step;
      if (state.painted !== undefined) this.#painted = state.painted;
      if (state.effects !== undefined) this.#effects = state.effects;
      if ("nextStep" in state && state.nextStep !== undefined) this.#nextStep = state.nextStep;
    }
    for (const listener of this.#listeners) listener(message);
  }
}
