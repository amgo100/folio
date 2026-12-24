// Folio Studio's presentation mode (SPEC §11.4, §12.4, #154): the live
// target of the project open, run in the core process beside the editor's
// buffers. One `PresentSession` (folio-node) per presentation, driven by
// @folio/present's `SessionController`: an audience and a presenter
// window each hold a port to the controller and a port for their glyphs,
// the host's clock ticks the session 60 times a second, and an edit made
// while presenting opens the deck again (`PresentSession.reopen`), so the
// slides follow the source, the windows staying on their step.

import { SessionController, type PortLike, type PresentCore } from "@folio/present";

/** folio-node's `PresentSession` as Studio drives it (API 0.2.0, `reopen` from 0.2.6). */
export interface AddonPresentSession extends PresentCore {
  readonly slideCount: number;
  glyphs(font: number, size: number, glyphs: string[]): Uint8Array | null;
  reopen?(project: unknown): void;
}

/** A presentation's view of the core: the project open, and a count every edit raises. */
export interface PresentHost {
  readonly project: unknown;
  readonly sourcesRevision: number;
  readonly epoch: number;
}

/** A `MessagePortMain` of the utility process, as far as a presentation uses it. */
export interface MainPort {
  on(event: "message", listener: (event: { data: unknown }) => void): void;
  on(event: "close", listener: () => void): void;
  postMessage(message: unknown): void;
  start(): void;
  close(): void;
}

/** A `MessagePortMain` in the shape the controller drives. */
export function portLike(port: MainPort): PortLike {
  const listeners = new Set<(event: { data: unknown }) => void>();
  port.on("message", (event) => {
    for (const l of listeners) l({ data: event.data });
  });
  return {
    postMessage: (message) => port.postMessage(message),
    addEventListener: (_type, listener) => listeners.add(listener),
    removeEventListener: (_type, listener) => listeners.delete(listener),
    start: () => port.start(),
    close: () => port.close(),
  };
}

/** How long the sources stay unchanged before the deck is opened again, in ms. */
const REOPEN_QUIET = 400;

/** One presentation of a variant's live build. */
export class Presentation {
  readonly variant: string | null;
  readonly session: AddonPresentSession;
  readonly controller: SessionController;
  private readonly host: PresentHost;
  private readonly started = performance.now();
  private readonly timer: ReturnType<typeof setInterval>;
  private readonly detaches = new Set<() => void>();
  private readonly ports = new Set<MainPort>();
  private seen: number;
  private changedAt = 0;
  private readonly epoch: number;
  private closed = false;
  /** Called once the presentation ends: its last window closed, or the project changed. */
  onEnd: (() => void) | null = null;

  constructor(host: PresentHost, make: (project: unknown, variant: string | null) => AddonPresentSession,
    variant: string | null, start: { slide: number; step: number; part?: number } | null = null) {
    this.host = host;
    this.variant = variant;
    this.epoch = host.epoch;
    this.session = make(host.project, variant);
    // Where the window was when Present was chosen (#1571): its slide, at
    // the step and page it showed; a place the deck no longer has starts at the first.
    if (start) this.session.goTo(start.slide, start.step, start.part ?? 0);
    this.controller = new SessionController(this.session);
    this.seen = host.sourcesRevision;
    this.timer = setInterval(() => this.tick(), 1000 / 60);
  }

  /**
   * Opens a window's channels: `control` to the controller, `calls` for
   * its glyphs. An audience window is refused, with an `error` message on
   * its port, where the live build's leak check finds an error.
   */
  attach(role: "audience" | "presenter", control: MainPort, calls: MainPort): void {
    this.ports.add(control).add(calls);
    const port = portLike(control);
    let detach: (() => void) | null = null;
    try {
      detach = role === "audience" ? this.controller.attachAudience(port) : this.controller.attachPresenter(port);
    } catch (e) {
      control.postMessage({ type: "error", message: e instanceof Error ? e.message : String(e) });
    }
    if (detach) this.detaches.add(detach);
    control.start();
    // The window's glyphs, from the session's fonts.
    calls.on("message", (event) => {
      const call = event.data as { id: number; font: number; size: number; glyphs: string[] };
      let bytes: Uint8Array | null = null;
      try {
        bytes = this.session.glyphs(call.font, call.size, call.glyphs);
      } catch {
        bytes = null;
      }
      calls.postMessage({ id: call.id, bytes });
    });
    calls.start();
    // A window closed ends the presentation: the main process closes the
    // other with it.
    control.on("close", () => this.end());
  }

  /** Ends the presentation: its clock stops and its windows' ports close. */
  end(): void {
    if (this.closed) return;
    this.closed = true;
    clearInterval(this.timer);
    for (const detach of this.detaches) detach();
    this.detaches.clear();
    for (const port of this.ports) port.close();
    this.ports.clear();
    this.onEnd?.();
  }

  private tick(): void {
    if (this.closed) return;
    if (this.host.epoch !== this.epoch) {
      // Another project opened: this one's slides are gone.
      this.end();
      return;
    }
    const now = performance.now();
    const revision = this.host.sourcesRevision;
    if (revision !== this.seen) {
      this.seen = revision;
      this.changedAt = now;
    } else if (this.changedAt > 0 && now - this.changedAt >= REOPEN_QUIET) {
      this.changedAt = 0;
      this.reopen();
    }
    try {
      this.controller.tick(Math.round((now - this.started) * 1000));
    } catch {
      // A session that cannot lay out this frame keeps its last.
    }
  }

  /** Opens the deck again after edits, the windows on their step. */
  private reopen(): void {
    if (!this.session.reopen) return;
    try {
      this.session.reopen(this.host.project);
      this.controller.reopened();
    } catch {
      // A deck that does not build keeps showing its last slides; the
      // leak check's refusal has closed the audience windows.
    }
  }
}
