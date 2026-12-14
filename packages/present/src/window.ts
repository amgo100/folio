// A window's end of its channel: sends its input to the controller and
// hands on only the latest state it receives.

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

  /** Reports how long the window took to paint the latest state, in microseconds. */
  painted(took: number, painted = true): void {
    if (this.#state) {
      this.send({ type: "frame", seq: this.#state.seq, took, painted });
    }
  }

  close(): void {
    this.#port.close?.();
  }

  #receive(message: M): void {
    if (message.type === "state") {
      const state = message as State;
      if (state.seq < this.#seq) return;
      this.#seq = state.seq;
      this.#state = state as Extract<M, { type: "state" }>;
      if (state.step) this.#step = state.step;
    }
    for (const listener of this.#listeners) listener(message);
  }
}
