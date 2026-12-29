// The session controller: runs in the host's core process beside the
// `folio-node` addon and keeps every window in step (SPEC §12.4).

import { picturesNamed, type SlideEffects } from "@folio/viewer";

import type {
  AudienceMessage,
  AudienceState,
  Clock,
  Command,
  Drawn,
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
  /** With `named`, the lists may leave out their pictures' files, which `picture` then gives. */
  step(slide: number, step: number, named?: boolean): StepLists;
  /** What a slide's step changes and its transition play; from host API 0.2.66. */
  effects?(slide: number): SlideEffects | null;
  /** With `named`, as for `step`. */
  painted(named?: boolean): Uint8Array | null;
  /**
   * The file of a picture that a list given with `named` names, by picture
   * id; from host API 0.2.67. Without it lists are asked for whole, and
   * those of a host's own wrapper that takes no `named` are whole too.
   */
  picture?(id: string): Uint8Array | null;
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
  /** What became of an element's embed; from host API 0.2.73. */
  embedEvent?(id: string, word: string): void;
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
  /** The painted slide the window was last sent, undefined before its first state. */
  painted: Uint8Array | null | undefined;
  /** The ids of the pictures it has been sent. */
  readonly pictures: Set<string>;
  /** Its last state without the time, by which a tick tells whether anything changed. */
  kept: string;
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

/** Whether a place comes after another in the deck. */
const isAfter = (a: Place, b: Place): boolean =>
  (a.slide - b.slide || a.step - b.step || (a.part ?? 0) - (b.part ?? 0)) > 0;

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
 * that only goes up. A window is sent each picture's file once. Audience
 * windows get only what the audience sees.
 */
export class SessionController {
  readonly #core: PresentCore;
  /** Whether the core's lists may name their pictures: it must give their files. */
  readonly #named: boolean;
  readonly #channels = new Set<Channel>();
  #seq = 0;
  #leaks: { hasErrors: boolean; diagnostics: string } | null = null;
  #blank = false;
  #laser: [number, number] | null = null;
  readonly #clock = new ElapsedClock();
  /** The place left by a `goTo` marked as a move forward, until the windows are told. */
  #left: string | null = null;
  /** The host's clock at its last tick, in microseconds since the session started. */
  #now = 0;

  constructor(core: PresentCore) {
    this.#core = core;
    this.#named = typeof core.picture === "function";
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

  /**
   * A tick of the host's clock, in microseconds since the session started.
   * Windows are sent a state only where it changes more than the time.
   */
  tick(microsSinceStart: number): void {
    this.#core.tick(microsSinceStart);
    // The clock never runs back.
    this.#now = Math.max(this.#now, microsSinceStart);
    this.#broadcast(false);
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
      painted: undefined,
      pictures: new Set(),
      kept: "",
      listener: (event) => this.#receive(channel, event.data),
    };
    this.#channels.add(channel);
    port.addEventListener("message", channel.listener);
    port.start?.();
    first?.();
    this.#send(channel, this.#seq, this.#core.painted(this.#named), true);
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
        return navigate && this.#move(() => core.goTo(command.slide, command.step, command.part), command.forward);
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
      case "embed":
        core.embedEvent?.(String(command.id), String(command.event));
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
   * clock, and the pointer stays only on the same slide. With `forward`, a
   * move to a later place plays its effects as one to the next place does.
   */
  #move(go: () => boolean, forward = false): boolean {
    const before = this.#place();
    if (!go()) return false;
    const after = this.#place();
    this.#left = forward && before && after && isAfter(after, before) ? key(before) : null;
    this.#clock.start(this.#now);
    if (before?.slide !== after?.slide) this.#laser = null;
    return true;
  }

  #place(): Place | null {
    return this.#core.presenter()?.place ?? null;
  }

  /**
   * Sends every window the state it is in, or with `force` false only the
   * windows for which more than the clock changed.
   */
  #broadcast(force = true): void {
    if (this.#channels.size === 0) {
      this.#left = null;
      if (force) this.#seq += 1;
      return;
    }
    const seq = this.#seq + 1;
    try {
      // Painted once for all windows.
      const painted = this.#core.painted(this.#named);
      for (const channel of this.#channels) {
        this.#send(channel, seq, painted, force);
      }
    } finally {
      this.#left = null;
    }
    if (force) this.#seq = seq;
  }

  /**
   * What a window is sent where the place shown is not the one it has: the
   * step's lists, a presenter's next step's too, the slide's effects where
   * it has another's, and whether it moves forward from the one it had, to
   * the next place or as the host says; with the place after, which the
   * channel keeps.
   */
  #moved(channel: Channel, place: Place): { move: Move & { nextStep?: StepLists | null }; next: string | null } {
    const core = this.#core;
    const move: Move & { nextStep?: StepLists | null } = {
      step: core.step(place.slide, place.step, this.#named),
      forward: channel.next === key(place) || (this.#left !== null && channel.has === this.#left),
    };
    if (channel.effectsOf !== place.slide) move.effects = core.effects?.(place.slide) ?? null;
    const next = core.presenter()?.next ?? null;
    if (channel.role === "presenter") move.nextStep = next ? core.step(next.slide, next.step, this.#named) : null;
    return { move, next: next && key(next) };
  }

  /** The files of the pictures `lists` name that a window has not been sent. */
  #pictures(channel: Channel, lists: Uint8Array[]): Record<string, Uint8Array> | null {
    const files: Record<string, Uint8Array> = {};
    for (const id of new Set(lists.flatMap(picturesNamed))) {
      if (channel.pictures.has(id)) continue;
      const file = this.#core.picture?.(id);
      if (file) files[id] = file;
    }
    return Object.keys(files).length > 0 ? files : null;
  }

  /**
   * Sends a window its state, with what it draws where that is new to it:
   * the lists of a place it has not got, a painted page other than its
   * last, and the pictures these name that it was never sent. Without
   * `force`, nothing where only the clock changed since its last state; a
   * presenter's clock that runs is sent once a second. The channel is
   * changed once the core has given all of it: a step that cannot be laid
   * out now is asked for again with the next state.
   */
  #send(channel: Channel, seq: number, painted: Uint8Array | null, force: boolean): void {
    const core = this.#core;
    const presenter = channel.role === "presenter";
    const state = presenter ? core.presenter() : core.audience();
    if (!state) return;
    const clock = this.clock;
    const kept = JSON.stringify([
      { ...state, now: 0 }, this.screen, presenter && [clock.running, Math.floor(clock.elapsed / 1_000_000)],
    ]);
    const at = key(state.place);
    const moves = channel.has !== at;
    const repainted = channel.painted === undefined || !sameBytes(painted, channel.painted);
    if (!force && !moves && !repainted && kept === channel.kept) return;

    const moved = moves ? this.#moved(channel, state.place) : null;
    const lists = [moved?.move.step, moved?.move.nextStep].flatMap((step) => step?.lists ?? []);
    if (repainted && painted) lists.push(painted);
    const pictures = this.#pictures(channel, lists);

    if (moved) {
      channel.has = at;
      channel.next = moved.next;
      channel.effectsOf = state.place.slide;
    }
    if (repainted) channel.painted = painted;
    // A window times its paint from the state that last changed what it
    // draws, as `<folio-slide>` does (#1467).
    if (moved || repainted) channel.drawnSeq = seq;
    channel.kept = kept;
    for (const id of Object.keys(pictures ?? {})) channel.pictures.add(id);
    this.#seq = seq;
    const drawn: Drawn = { ...(repainted && { painted }), ...(pictures && { pictures }) };
    const message = {
      type: "state", seq, state, screen: this.screen, ...(presenter && { clock }), ...drawn, ...moved?.move,
    } as AudienceMessage | PresenterMessage;
    channel.port.postMessage(message);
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
