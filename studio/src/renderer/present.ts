// A window of presentation mode (SPEC §12.4, #154): the audience's slide,
// or the presenter's view with the current and next step, the speaker
// notes, the clock and the screen's controls. What it shows comes from the
// session controller in the core process; its keys move through the deck,
// and Escape ends the presentation. The window owns the keyboard, as a
// host does (`<folio-slide>` handles none).

import { LAST_PART, PresentWindow, type PresenterMessage } from "@folio/present";
import { defineFolioSlide, type FolioSlideElement } from "@folio/present/element";
import { drawNotes, type NoteBlock } from "@folio/viewer";

/** What the preload script exposes to a presentation window (`preload.cts`). */
interface PresentBridge {
  endPresentation(): void;
}

declare global {
  interface Window {
    folioPresent?: PresentView;
  }
}

const bridge = () => (window as unknown as { studio: PresentBridge }).studio;

/** A slide of the presenter's outline. */
interface OutlineSlide { title?: string | null; staged_notes?: StagedNote[]; steps?: number }

/** A speaker note: the steps it holds on, as ranges, or `null` for the whole slide. */
interface StagedNote { steps: [number, number | null][] | null; blocks: NoteBlock[] }

/** The blocks of a slide's speaker notes that hold on a step. */
function notesAt(slide: OutlineSlide | undefined, step: number): NoteBlock[] {
  return (slide?.staged_notes ?? [])
    .filter(({ steps }) => !steps || steps.some(([from, to]) => step >= from && (to === null || step <= to)))
    .flatMap((note) => note.blocks);
}

const element = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;

/** A port's glyph calls: each answered by its id. */
function glyphSource(port: MessagePort) {
  let next = 0;
  const waiting = new Map<number, (bytes: Uint8Array | null) => void>();
  port.onmessage = (event: MessageEvent<{ id: number; bytes: Uint8Array | null }>) => {
    waiting.get(event.data.id)?.(event.data.bytes ?? null);
    waiting.delete(event.data.id);
  };
  return (font: number, size: number, glyphs: string[]) => new Promise<Uint8Array | null>((done) => {
    const id = ++next;
    waiting.set(id, done);
    port.postMessage({ id, font, size, glyphs });
  });
}

/** The time on the clock, as minutes and seconds (hours past an hour). */
export function clockText(micros: number): string {
  const seconds = Math.max(0, Math.floor(micros / 1_000_000));
  const h = Math.floor(seconds / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  const s = String(seconds % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${m}:${s}`;
}

/** A presentation window's view. */
export class PresentView {
  readonly role: "audience" | "presenter";
  readonly window: PresentWindow;
  private outline: OutlineSlide[] = [];
  private blank = false;
  private laser = false;
  private running = true;
  /** The notes shown, as JSON. */
  private notes = "";

  constructor(role: "audience" | "presenter", control: MessagePort, calls: MessagePort) {
    this.role = role;
    this.window = new PresentWindow(control);
    const glyphs = glyphSource(calls);
    const slides = role === "audience" ? [element<FolioSlideElement>("slide")]
      : [element<FolioSlideElement>("current"), element<FolioSlideElement>("next")];
    for (const slide of slides) {
      slide.source = { glyphs };
      slide.presentWindow = this.window;
    }
    element(role).hidden = false;
    this.window.subscribe((message) => this.receive(message as PresenterMessage));
    addEventListener("keydown", (e) => this.key(e));
    addEventListener("resize", () => this.fit());
    if (role === "presenter") this.controls();
  }

  /** The place shown, as the presenter's bar says it. */
  get placeText(): string {
    return element("place").textContent ?? "";
  }

  private receive(message: PresenterMessage): void {
    if (message.type === "error") {
      const error = element("error");
      error.textContent = message.message;
      error.hidden = false;
      return;
    }
    if (message.type === "outline") {
      const outline = message.outline as { slides?: OutlineSlide[] } | null;
      this.outline = outline?.slides ?? [];
      return;
    }
    element("error").hidden = true;
    this.blank = message.screen.blank;
    this.fit();
    if (this.role !== "presenter") return;
    const { place, next } = message.state;
    const slide = this.outline[place.slide];
    const steps = slide?.steps ?? 1;
    const pages = this.window.step?.lists.length ?? 1;
    const title = slide?.title ? ` — ${slide.title}` : "";
    element("place").textContent = `Slide ${place.slide + 1} of ${Math.max(this.outline.length, place.slide + 1)}`
      + (steps > 1 ? `, step ${place.step} of ${steps}` : "")
      // A slide longer than its page: which page of it is on screen.
      + (pages > 1 ? `, page ${(place.part ?? 0) + 1} of ${pages}` : "") + title;
    this.showNotes(notesAt(slide, place.step));
    element("black").hidden = !message.state.black;
    element("last").hidden = next !== null;
    element("clock").textContent = clockText(message.clock.elapsed);
    this.running = message.clock.running;
    element("clock-run").textContent = this.running ? "Pause clock" : "Run clock";
    element("blank").setAttribute("aria-pressed", String(this.blank));
    // Why an element of a package did not answer: it stays as it was, and
    // only the presenter is told.
    const stuck = message.state.elements.find((e) => e.problem);
    if (stuck?.problem) {
      element("error").textContent = stuck.problem;
      element("error").hidden = false;
    }
  }

  /** Shows notes; those that stay the same keep their scroll position. */
  private showNotes(blocks: NoteBlock[]): void {
    const key = JSON.stringify(blocks);
    if (key === this.notes) return;
    this.notes = key;
    element("notes").replaceChildren(...drawNotes(blocks));
  }

  /** Sizes the slides to their room, keeping the slide's shape. */
  private fit(): void {
    const step = this.window.step;
    if (!step || !(step.width > 0 && step.height > 0)) return;
    const ratio = step.height / step.width;
    const size = (slide: HTMLElement, width: number, height: number) => {
      const w = Math.max(1, Math.min(width, height / ratio));
      slide.style.width = `${Math.floor(w)}px`;
    };
    if (this.role === "audience") {
      size(element("slide"), innerWidth, innerHeight);
    } else {
      const now = element("current").parentElement!.getBoundingClientRect();
      size(element("current"), now.width, now.height);
      const side = element("next").parentElement!.getBoundingClientRect();
      size(element("next"), side.width, innerHeight * 0.35);
    }
  }

  private controls(): void {
    element("clock-run").addEventListener("click", () => this.window.clock(this.running ? "pause" : "resume"));
    element("clock-reset").addEventListener("click", () => this.window.clock("reset"));
    element("blank").addEventListener("click", () => this.window.blank(!this.blank));
    element("end").addEventListener("click", () => bridge().endPresentation());
    element("laser").addEventListener("click", () => {
      this.laser = !this.laser;
      element("laser").setAttribute("aria-pressed", String(this.laser));
      const current = element("current");
      current.toggleAttribute("laser", this.laser);
      current.toggleAttribute("interactive", !this.laser);
      if (!this.laser) this.window.laser();
    });
  }

  /** The keys of a presentation, as `folio present` takes them. */
  private key(e: KeyboardEvent): void {
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    // A button of the presenter's bar takes Enter and Space itself.
    if (e.target instanceof HTMLButtonElement && (e.key === "Enter" || e.key === " ")) return;
    const state = this.window.state?.state;
    const focused = state?.elements.some((el) => el.focused) ?? false;
    const send = (command: Parameters<PresentWindow["send"]>[0]) => {
      e.preventDefault();
      this.window.send(command);
    };
    switch (e.key) {
      case "Escape":
        e.preventDefault();
        if (focused) this.window.send({ type: "blur" });
        else bridge().endPresentation();
        return;
      case "Tab":
        return send({ type: "tab", backwards: e.shiftKey });
      case "b": case "B": case ".":
        e.preventDefault();
        this.window.blank(!this.blank);
        return;
      case "s": case "S":
        return send({ type: "start" });
      case "k": case "K":
        return send({ type: "pause" });
      case "Home":
        return send({ type: "goTo", slide: 0, step: 1 });
      case "End": {
        const last = this.outline.length - 1;
        if (last >= 0) send({ type: "goTo", slide: last, step: this.outline[last]?.steps ?? 1, part: LAST_PART });
        return;
      }
    }
    // An element with the keyboard (a slider, a choice) takes its keys.
    if (focused && ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Enter", " ", "PageUp", "PageDown"].includes(e.key)) {
      return send({ type: "key", key: e.key });
    }
    if (["ArrowRight", "ArrowDown", "PageDown", " ", "Enter", "n", "N"].includes(e.key)) return send({ type: "next" });
    if (["ArrowLeft", "ArrowUp", "PageUp", "Backspace", "p", "P"].includes(e.key)) return send({ type: "previous" });
  }
}

defineFolioSlide();
const role = new URLSearchParams(location.search).get("role") === "audience" ? "audience" : "presenter";
addEventListener("message", (event: MessageEvent<{ type?: string; role?: string }>) => {
  if (event.origin !== location.origin || event.data?.type !== "studio:present-ports" || window.folioPresent) return;
  const [control, calls] = event.ports;
  if (!control || !calls) return;
  window.folioPresent = new PresentView(role, control, calls);
});
