// The session controller: runs in the host's core process beside the
// `folio-node` addon and keeps every window in step (SPEC §12.4).

import type { SlideEffects } from "@folio/viewer";

import type {
  AudienceMessage,
  AudienceState,
  Clock,
  Command,
  Move,
  Place,
  PresenterMessage,
  PresenterState,
  Screen,
  StepLists,
  Viewport,
} from "./protocol.ts";

/**
 * The part of `folio-node`'s `PresentSession` the controller drives. A
 * test may pass a stand-in.
 */
export interface PresentCore {
  readonly isStale: boolean;
  outline(): unknown;
  step(slide: number, step: number): StepLists;
  /** What a slide's step changes and its transition play; from host API 0.2.66. */
  effects?(slide: number): SlideEffects;
  painted(): Uint8Array | null;
  goTo(slide: number, step: number, part?: number): boolean;
  /** Moves to the slide a label names; throws for a label on no slide. */
  goToLabel(label: string): boolean;
  next(): boolean;
  previous(): boolean;
  start(): void;
  pause(): void;
  tick(microsSinceStart: number): void;
  pointer(kind: string, x: number, y: number, viewport: Viewport): void;
  key(name: string): void;
  tab(backwards?: boolean): void;
  blur(): void;
  frame(tookMicros: number, painted: boolean): boolean;
  audience(): AudienceState | null;
  presenter(): PresenterState | null;
  checkLeaks(): { hasErrors: boolean; diagnostics: string };
}

/** The end of a MessageChannel a window holds the other end of. */
export interface PortLike {
  postMessage(message: unknown): void;
  addEventListener(type: "message", listener: (event: { data: unknown }) => void): void;
  removeEventListener?(type: "message", listener: (event: { data: unknown }) => void): void;
  start?(): void;
  close?(): void;
}

/** What a window may do through its channel. */
export interface ChannelOptions {
  /**
   * Whether the window may move through the deck and press the start
   * and pause keys. Pointer and keyboard input for the slide's elements
   * is always taken, from any window.
   */
  navigate?: boolean;
}

type Role = "audience" | "presenter";

interface Channel {
  role: Role;
  port: PortLike;
  navigate: boolean;
  /** The place whose lists the window has, as `slide:step:part`. */
  has: string | null;
  /** The place after it, whose effects play if the window comes to it. */
  next: string | null;
  /** The slide whose effects the window has. */
  effectsOf: number | null;
  /**
   * The sequence number of the state that last changed what the window
   * draws: its lists, or the slide painted for its elements' views.
   */
  drawnSeq: number;
  /** The painted slide the window was last sent. */
  painted: Uint8Array | null;
  listener: (event: { data: unknown }) => void;
}

/** Raised where an audience window is refused because the live build leaks. */
export class LeakError extends Error {
  readonly diagnostics: string;
  constructor(diagnostics: string) {
    super("the live build shows the audience what its variant hides: no audience window opens");
    this.name = "LeakError";
    this.diagnostics = diagnostics;
  }
}

const key = (p: Place) => `${p.slide}:${p.step}:${p.part ?? 0}`;

/** The presentation's clock on the host's clock, in microseconds. */
class ElapsedClock {
  counted = 0;
  since: number | null = null;
  started = false;

  elapsed(now: number): number {
    return this.counted + (this.since === null ? 0 : Math.max(0, now - this.since));
  }

  /** Starts it unless it has run before; whether it started. */
  start(now: number): boolean {
    if (this.started) return false;
    this.run(true, now);
    return true;
  }

  run(on: boolean, now: number): void {
    if (on && this.since === null) {
      this.since = now;
      this.started = true;
    } else if (!on && this.since !== null) {
      this.counted = this.elapsed(now);
      this.since = null;
    }
  }

  reset(now: number): void {
    this.counted = 0;
    if (this.since !== null) this.since = now;
  }
}

/**
 * Keeps every window of a presentation in step: windows report their input
 * through their channel, the controller hands it to the one session, and
 * after each change sends every window its state, with a sequence number
 * that only goes up. Audience windows get only what the audience sees.
 */
export class SessionController {
  readonly #core: PresentCore;
  readonly #channels = new Set<Channel>();
  #seq = 0;
  #leaks: { hasErrors: boolean; diagnostics: string } | null = null;
  #blank = false;
  #laser: [number, number] | null = null;
  readonly #clock = new ElapsedClock();
  /** The host's clock at its last tick, in microseconds since the session started. */
  #now = 0;

  constructor(core: PresentCore) {
    this.#core = core;
  }

  /** The sequence number of the last state sent. */
  get seq(): number {
    return this.#seq;
  }

  /**
   * Opens an audience window's channel. Runs the live build's leak check
   * first, once, and refuses the window with a `LeakError` where it finds
   * an error.
   */
  attachAudience(port: PortLike, options: ChannelOptions = {}): () => void {
    this.#leaks ??= this.#core.checkLeaks();
    if (this.#leaks.hasErrors) {
      throw new LeakError(this.#leaks.diagnostics);
    }
    return this.#attach("audience", port, options.navigate ?? true);
  }

  /** Opens a presenter window's channel; it is sent the outline first. */
  attachPresenter(port: PortLike, options: ChannelOptions = {}): () => void {
    const detach = this.#attach("presenter", port, options.navigate ?? true, () => {
      const message: PresenterMessage = { type: "outline", outline: this.#core.outline() };
      port.postMessage(message);
    });
    return detach;
  }

  /** A tick of the host's clock, in microseconds since the session started. */
  tick(microsSinceStart: number): void {
    this.#core.tick(microsSinceStart);
    // The clock never runs back.
    this.#now = Math.max(this.#now, microsSinceStart);
    this.#broadcast();
  }

  /**
   * Tells every window that the host opened the core's deck again after
   * an edit (`PresentSession.reopen`): the step lists are sent again, the
   * presenters get the new outline, and the live build's leak check runs
   * again, so that an edit that leaks closes the audience windows with a
   * `LeakError`, which this throws after the presenters have the new state.
   */
  reopened(): void {
    this.#leaks = this.#core.checkLeaks();
    const leaks = this.#leaks;
    for (const channel of [...this.#channels]) {
      if (channel.role === "audience" && leaks.hasErrors) {
        channel.port.postMessage({ type: "error", message: new LeakError(leaks.diagnostics).message });
        this.#detach(channel);
        continue;
      }
      channel.has = channel.next = channel.effectsOf = null;
      if (channel.role === "presenter") {
        const message: PresenterMessage = { type: "outline", outline: this.#core.outline() };
        channel.port.postMessage(message);
      }
    }
    this.#broadcast();
    if (leaks.hasErrors) {
      throw new LeakError(leaks.diagnostics);
    }
  }

  /** Runs a command as if a navigating presenter window had sent it. */
  command(command: Command): void {
    this.#run(command, true, "presenter", null);
    this.#broadcast();
  }

  /** The screen every window shows over the slide. */
  get screen(): Screen {
    return { blank: this.#blank, laser: this.#laser };
  }

  /** The presentation's clock at the host's last tick. */
  get clock(): Clock {
    return { elapsed: this.#clock.elapsed(this.#now), running: this.#clock.since !== null };
  }

  /** Closes every channel. */
  close(): void {
    for (const channel of [...this.#channels]) {
      this.#detach(channel);
    }
  }

  #attach(role: Role, port: PortLike, navigate: boolean, first?: () => void): () => void {
    const channel: Channel = {
      role,
      port,
      navigate,
      has: null,
      next: null,
      effectsOf: null,
      drawnSeq: 0,
      painted: null,
      listener: (event) => this.#receive(channel, event.data),
    };
    this.#channels.add(channel);
    port.addEventListener("message", channel.listener);
    port.start?.();
    first?.();
    this.#send(channel, this.#seq);
    return () => this.#detach(channel);
  }

  #detach(channel: Channel): void {
    if (this.#channels.delete(channel)) {
      channel.port.removeEventListener?.("message", channel.listener);
      channel.port.close?.();
    }
  }

  #receive(channel: Channel, data: unknown): void {
    try {
      if (this.#run(data as Command, channel.navigate, channel.role, channel)) {
        this.#broadcast();
      }
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      channel.port.postMessage({ type: "error", message });
    }
  }

  /** Runs a command; whether it may have changed the state. */
  #run(command: Command, navigate: boolean, role: Role, channel: Channel | null): boolean {
    const core = this.#core;
    switch (command?.type) {
      case "goTo":
        return navigate && this.#move(() => core.goTo(command.slide, command.step, command.part));
      case "goToLabel":
        return navigate && this.#move(() => core.goToLabel(String(command.label)));
      case "next":
        return navigate && this.#move(() => core.next());
      case "previous":
        return navigate && this.#move(() => core.previous());
      case "blank":
        if (!navigate || this.#blank === Boolean(command.on)) return false;
        this.#blank = Boolean(command.on);
        return true;
      case "laser": {
        if (!navigate) return false;
        const at = command.at;
        const next = Array.isArray(at) && at.length === 2 && at.every((v) => Number.isFinite(v))
          ? [at[0], at[1]] as [number, number] : null;
        if (next === this.#laser || (next && this.#laser && next[0] === this.#laser[0] && next[1] === this.#laser[1])) {
          return false;
        }
        this.#laser = next;
        return true;
      }
      case "clock":
        if (!navigate || role !== "presenter") return false;
        if (command.action === "pause") this.#clock.run(false, this.#now);
        else if (command.action === "resume") this.#clock.run(true, this.#now);
        else if (command.action === "reset") this.#clock.reset(this.#now);
        else throw new Error(`not a clock action: ${String(command.action)}`);
        return true;
      case "start":
        if (navigate) core.start();
        return navigate;
      case "pause":
        if (navigate) core.pause();
        return navigate;
      case "pointer":
        core.pointer(command.kind, command.x, command.y, command.viewport);
        return true;
      case "key":
        core.key(command.key);
        return true;
      case "tab":
        core.tab(command.backwards ?? false);
        return true;
      case "blur":
        core.blur();
        return true;
      case "frame":
        // A paint counts against the budget when it draws the lists and
        // painted slide the window was last sent: states since then that
        // keep both (the clock, a tick that moves no view) do not make it
        // stale (#1467). Without a window, only the latest state's paint
        // counts.
        if (
          typeof command.seq === "number"
          && command.seq <= this.#seq
          && command.seq >= (channel ? channel.drawnSeq : this.#seq)
        ) {
          core.frame(command.took, command.painted);
        }
        return false;
      default:
        throw new Error(`not a command: ${JSON.stringify(command)}`);
    }
  }

  /**
   * Moves through the deck; whether it moved. The first move starts the
   * clock, and the pointer stays only on the same slide.
   */
  #move(go: () => boolean): boolean {
    const before = this.#place();
    if (!go()) return false;
    this.#clock.start(this.#now);
    if (before?.slide !== this.#place()?.slide) this.#laser = null;
    return true;
  }

  #place(): Place | null {
    return this.#core.presenter()?.place ?? null;
  }

  #broadcast(): void {
    this.#seq += 1;
    for (const channel of this.#channels) {
      this.#send(channel, this.#seq);
    }
  }

  /**
   * The painted slide to send a window, noting the state as the last to
   * change what the window times its paint by where it changes: its lists
   * or the painted slide, as `<folio-slide>` does (#1467).
   */
  #painted(channel: Channel, seq: number): Uint8Array | null {
    const painted = this.#core.painted();
    if (!sameBytes(painted, channel.painted)) {
      channel.painted = painted;
      channel.drawnSeq = seq;
    }
    return painted;
  }

  /**
   * What a window is sent where the place shown is not the one it has: the
   * step's lists, a presenter's next step's too, the slide's effects where
   * it has another's, and whether the place is the next after the one it
   * had. Nothing otherwise. The channel is changed once the core has given
   * all of it: a step that cannot be laid out now is asked for again with
   * the next state.
   */
  #moved(channel: Channel, seq: number, place: Place): Move & { nextStep?: StepLists | null } {
    const at = key(place);
    if (channel.has === at) return {};
    const core = this.#core;
    const move: Move & { nextStep?: StepLists | null } = {
      step: core.step(place.slide, place.step), forward: channel.next === at,
    };
    if (channel.effectsOf !== place.slide) move.effects = core.effects?.(place.slide) ?? null;
    const next = core.presenter()?.next ?? null;
    if (channel.role === "presenter") move.nextStep = next ? core.step(next.slide, next.step) : null;
    channel.has = at;
    channel.next = next && key(next);
    channel.effectsOf = place.slide;
    channel.drawnSeq = seq;
    return move;
  }

  #send(channel: Channel, seq: number): void {
    const core = this.#core;
    if (channel.role === "audience") {
      const state = core.audience();
      if (!state) return;
      const painted = this.#painted(channel, seq);
      const move = this.#moved(channel, seq, state.place);
      const message: AudienceMessage = { type: "state", seq, state, screen: this.screen, painted, ...move };
      channel.port.postMessage(message);
    } else {
      const state = core.presenter();
      if (!state) return;
      const painted = this.#painted(channel, seq);
      const move = this.#moved(channel, seq, state.place);
      const message: PresenterMessage = {
        type: "state", seq, state, screen: this.screen, clock: this.clock, painted, ...move,
      };
      channel.port.postMessage(message);
    }
  }
}

function sameBytes(a: Uint8Array | null, b: Uint8Array | null): boolean {
  if (a === b) return true;
  if (!a || !b || a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) {
    if (a[i] !== b[i]) return false;
  }
  return true;
}
