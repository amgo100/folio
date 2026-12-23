// Editing a deck's steps, effects and live regions' samples (SPEC §10.7,
// §12.4; #154): `StepEditor`, the headless model under the step strip. It
// lists each slide's steps and its step controls (what `#only`, `#uncover`,
// `#alert`, `steps:`, pauses and revealed items show on which steps), with
// a badge for each control on the step it starts at; a badge dragged to
// another step rewrites the control's steps (`moveTo`), and its steps can
// be written (`setSteps`). Effects are styling: `setEffect` formats the
// control's element (`entrance`, `exit`, `emphasis-effect`) as the
// project's mode says, a tracked override or an id rule (SPEC §5.4, §5.5).
// A live region's samples are read and written as lists of input values
// (`samples`, `setSamples`). Choosing a step shows its page
// (`preview`), through the step strip.
//
// The core answers each edit with a change (API 0.2.17) and makes nothing;
// the model makes it as `editSource` operations of the session, so undo,
// the pages and the source pane follow it.

import { Connection, serve } from "@folio/client";
import type { Build, ByteRange, SourcePlace } from "./core.ts";
import { Latest, makeChange, message, type StyleChange } from "./style.ts";
import { Model, type Panels } from "./models.ts";
import { Refusals } from "./press.ts";

/** A step control of a slide (SPEC §10.1). */
export interface StepControl {
  kind: "pause" | "paused" | "only" | "uncover" | "steps" | "alert" | "reveal" | string;
  /** Where its element is written. */
  place: SourcePlace | null;
  /** Its steps in the step grammar: `2-`, `1,3-4`. */
  steps: string;
  /** The first step it holds: where its badge stands. */
  first: number;
  /** Where its steps are written as a string, which `moveTo` and `setSteps` rewrite; null for a pause, what follows one and a revealed item. */
  spec: { field: "on" | "steps"; range: ByteRange; text: string } | null;
  entrance: string | null;
  exit: string | null;
  emphasis: string | null;
}

/** A slide with its steps and controls. */
export interface SlideSteps {
  index: number;
  place: SourcePlace | null;
  steps: number;
  transition: string | null;
  controls: StepControl[];
}

/** A sample of a live region: each input it names with its value as written. */
export type Sample = [string, string][];

/** A live region's samples. */
export interface LiveSamples {
  region: SourcePlace;
  /** The bytes of its `samples:` value, where one is written. */
  written: ByteRange | null;
  /** The samples, or null where they are not written as literals (a variable). */
  samples: Sample[] | null;
  /** The inputs its function takes, which a sample may name. */
  params: string[];
}

/** A step edit's change: a style change's shape, with the label undo shows. */
export type StepChange = StyleChange & { undo?: string };

type Maybe<T> = T | Promise<T>;

/** What the step editor asks of a core (API 0.2.17). Edits answer with changes and change nothing. */
export interface StepCore {
  deckSteps(build: Build): Maybe<SlideSteps[] | null>;
  moveStep(build: Build, path: string, byte: number, end: number | undefined, to: number): Maybe<StepChange>;
  setSteps(build: Build, path: string, byte: number, end: number | undefined, steps: string): Maybe<StepChange>;
  liveSamples(build: Build, path: string, byte: number, end?: number): Maybe<LiveSamples>;
  setSamples(build: Build, path: string, byte: number, end: number | undefined, samples: Sample[]): Maybe<StepChange>;
  /** A style edit of the element (API 0.2.12): how effects are set. */
  formatElement(build: Build, path: string, byte: number, end: number | undefined, property: string,
    value: string | null): Maybe<StyleChange>;
}

/** The parts of `folio-node`'s `Project` (API 0.2.17) the step editor uses. */
export interface AddonStepProject {
  deckSteps(target: string, variant: string | null): unknown;
  moveStep(target: string, variant: string | null, path: string, byte: number, end: number | null, to: number): unknown;
  setSteps(target: string, variant: string | null, path: string, byte: number, end: number | null, steps: string): unknown;
  liveSamples(target: string, variant: string | null, path: string, byte: number, end: number | null): unknown;
  setSamples(target: string, variant: string | null, path: string, byte: number, end: number | null, samples: unknown): unknown;
  formatElement(target: string, variant: string | null, path: string, byte: number, end: number | null,
    property: string, value: string | null): unknown;
}

/** The step editor's core on a `folio-node` `Project` (API 0.2.17 or later). */
export function addonStepCore(project: AddonStepProject): StepCore {
  return {
    deckSteps: (b) => project.deckSteps(b.target, b.variant) as SlideSteps[] | null,
    moveStep: (b, path, byte, end, to) => project.moveStep(b.target, b.variant, path, byte, end ?? null, to) as StepChange,
    setSteps: (b, path, byte, end, steps) =>
      project.setSteps(b.target, b.variant, path, byte, end ?? null, steps) as StepChange,
    liveSamples: (b, path, byte, end) => project.liveSamples(b.target, b.variant, path, byte, end ?? null) as LiveSamples,
    setSamples: (b, path, byte, end, samples) =>
      project.setSamples(b.target, b.variant, path, byte, end ?? null, samples) as StepChange,
    formatElement: (b, path, byte, end, property, value) =>
      project.formatElement(b.target, b.variant, path, byte, end ?? null, property, value) as StyleChange,
  };
}

/** Serves `core` on the core's end of `port`; returns a function that stops serving. */
export function serveStepCore(port: MessagePort, core: StepCore): () => void {
  return serve(port, {
    deckSteps: (build: Build) => core.deckSteps(build),
    moveStep: (build: Build, path: string, byte: number, end: number | undefined, to: number) =>
      core.moveStep(build, path, byte, end, to),
    setSteps: (build: Build, path: string, byte: number, end: number | undefined, steps: string) =>
      core.setSteps(build, path, byte, end, steps),
    liveSamples: (build: Build, path: string, byte: number, end?: number) => core.liveSamples(build, path, byte, end),
    setSamples: (build: Build, path: string, byte: number, end: number | undefined, samples: Sample[]) =>
      core.setSamples(build, path, byte, end, samples),
    formatElement: (build: Build, path: string, byte: number, end: number | undefined, property: string, value: string | null) =>
      core.formatElement(build, path, byte, end, property, value),
  });
}

/** A step core on the far end of a port. */
export class StepCoreClient implements StepCore {
  private readonly connection: Connection;
  constructor(port: MessagePort) { this.connection = new Connection(port); }
  private call<T>(method: string, ...args: unknown[]): Promise<T> { return this.connection.call<T>(0, method, args); }
  deckSteps(build: Build) { return this.call<SlideSteps[] | null>("deckSteps", build); }
  moveStep(build: Build, path: string, byte: number, end: number | undefined, to: number) {
    return this.call<StepChange>("moveStep", build, path, byte, end, to);
  }
  setSteps(build: Build, path: string, byte: number, end: number | undefined, steps: string) {
    return this.call<StepChange>("setSteps", build, path, byte, end, steps);
  }
  liveSamples(build: Build, path: string, byte: number, end?: number) {
    return this.call<LiveSamples>("liveSamples", build, path, byte, end);
  }
  setSamples(build: Build, path: string, byte: number, end: number | undefined, samples: Sample[]) {
    return this.call<StepChange>("setSamples", build, path, byte, end, samples);
  }
  formatElement(build: Build, path: string, byte: number, end: number | undefined, property: string, value: string | null) {
    return this.call<StyleChange>("formatElement", build, path, byte, end, property, value);
  }
  /** Stops listening; calls still waiting fail. */
  close(): void { this.connection.close(); }
}

/** The effect properties a control's element has (SPEC §10.2). */
export const EFFECTS = ["entrance", "exit", "emphasis-effect"] as const;
export type EffectProperty = (typeof EFFECTS)[number];

/** The headless model of the step strip's editing: steps, effects and samples. */
export class StepEditor extends Model {
  /** Each slide with its steps, or empty for a build without slides. */
  slides: SlideSteps[] = [];
  /** Why the last edit was refused, until the next one. */
  error: string | null = null;
  private readonly refusals = new Refusals();
  /** The control chosen for editing, found again by where its element starts after each edit. */
  selected: StepControl | null = null;
  /** The samples of the live region the inspector shows, if it shows one. */
  live: LiveSamples | null = null;
  readonly panels: Panels;
  readonly core: StepCore;
  private readonly latest = new Latest();
  private readonly stops: (() => void)[] = [];
  private readonly pending = new Set<Promise<boolean>>();

  constructor(panels: Panels, core: StepCore) {
    super();
    this.panels = panels;
    this.core = core;
    // The steps follow the text and the build, as the step strip's
    // manifest does (not the caret, which only moves the strip).
    let seen = panels.steps.manifest;
    let shown = panels.steps.current;
    this.stops.push(panels.steps.subscribe(() => {
      if (panels.steps.manifest !== seen) {
        seen = panels.steps.manifest;
        shown = panels.steps.current;
        void this.refresh().catch((e) => this.fail(e));
      } else if (panels.steps.current !== shown) {
        // Another page shown: its slide's steps are drawn.
        shown = panels.steps.current;
        this.changed();
      }
    }));
    // A live region chosen in the inspector (or in the page view, which
    // moves the caret there) shows its samples.
    let region: string | null = null;
    this.stops.push(panels.inspector.subscribe(() => {
      const found = panels.inspector.inspection;
      const path = panels.inspector.path;
      const next = found && path && found.element.name === "live"
        ? `${path}:${found.element.range.start}:${found.element.range.end}` : null;
      if (next === region) return;
      region = next;
      void this.readLive().catch((e) => this.fail(e));
    }));
  }

  /** The place of the live region the inspector shows, if it shows one. */
  livePlace(): { path: string; offset: number; end?: number } | null {
    const found = this.panels.inspector.inspection;
    const path = this.panels.inspector.path;
    if (!found || !path || found.element.name !== "live") return null;
    return { path, offset: found.element.range.start, end: found.element.range.end };
  }

  private async readLive(): Promise<void> {
    const place = this.livePlace();
    const live = place ? await this.samples(place) : null;
    // The inspector may have moved on while the core answered.
    const now = this.livePlace();
    if (now?.path !== place?.path || now?.offset !== place?.offset) return;
    this.live = live;
    this.changed();
  }

  /** The slide of the page shown, if it is a slide's. */
  currentSlide(): number | null {
    const page = this.panels.steps.current;
    if (page === null) return null;
    return this.panels.steps.manifest?.pages.find((p) => p.index === page)?.slide ?? null;
  }

  /** Chooses a control for editing, or none. */
  select(control: StepControl | null): void {
    this.selected = control;
    this.changed();
  }

  /** Stops following the step strip. */
  dispose(): void {
    for (const stop of this.stops) stop();
  }

  /** Reads the deck's steps again. */
  async refresh(): Promise<void> {
    const answer = await this.latest.run(async () => {
      await this.panels.session.drained();
      return this.core.deckSteps(this.panels.build);
    });
    if (answer === "stale") return;
    this.slides = answer.value ?? [];
    const was = this.selected?.place;
    this.selected = was
      ? this.slides.flatMap((s) => s.controls).find((c) => c.place?.path === was.path
        && c.place.range.start === was.range.start && c.kind === this.selected?.kind) ?? null
      : null;
    this.changed();
  }

  /** The slide at `index`, if the deck has it. */
  slide(index: number): SlideSteps | null {
    return this.slides.find((s) => s.index === index) ?? null;
  }

  /** The badges standing on step `step` of slide `slide`: the controls that start there. */
  badges(slide: number, step: number): StepControl[] {
    return this.slide(slide)?.controls.filter((c) => c.first === step) ?? [];
  }

  /** Whether a control's badge can be dragged: its steps are written as a string. */
  movable(control: StepControl): boolean {
    return control.spec !== null && control.place !== null;
  }

  /** Shows step `step` of slide `slide`: its page, through the step strip. Whether it has one. */
  preview(slide: number, step: number): boolean {
    const page = this.panels.steps.slides().find((s) => s.index === slide)?.pages
      .find((p) => p.step === step && p.kind === "step");
    if (!page) return false;
    this.panels.steps.choose(page.index);
    return true;
  }

  /** Moves a control's badge to step `to`, keeping the shape of its steps; whether it was made. */
  moveTo(control: StepControl, to: number): Promise<boolean> {
    const place = control.place;
    if (!place || control.first === to) return Promise.resolve(false);
    return this.make(`Move to step ${to}`,
      async () => {
        const { path, range } = await this.placeNow(control);
        return this.core.moveStep(this.panels.build, path, range.start, range.end, to);
      });
  }

  /** Writes a control's steps (`2-`, `1,3-4`); whether it was made. */
  setSteps(control: StepControl, steps: string): Promise<boolean> {
    const place = control.place;
    if (!place) return Promise.resolve(false);
    return this.make(`Steps ${steps}`,
      async () => {
        const { path, range } = await this.placeNow(control);
        return this.core.setSteps(this.panels.build, path, range.start, range.end, steps);
      });
  }

  /** Sets an effect of a control's element (or takes it away with null); whether it was made. */
  setEffect(control: StepControl, property: EffectProperty, value: string | null): Promise<boolean> {
    const place = control.place;
    if (!place) return Promise.resolve(false);
    return this.make(value === null ? `Remove ${property}` : `Set ${property}`,
      async () => {
        const { path, range } = await this.placeNow(control);
        return this.core.formatElement(this.panels.build, path, range.start, range.end, property, value);
      });
  }

  /**
   * Where a control is written once the edits before are made: its end may
   * have moved. Refused where an edit before it moved its
   * start, by which it is known.
   */
  private async placeNow(control: StepControl): Promise<SourcePlace> {
    const place = control.place!;
    const slides = await this.core.deckSteps(this.panels.build) ?? [];
    const now = slides.flatMap((s) => s.controls).find((c) => c.kind === control.kind && c.place?.path === place.path
      && c.place.range.start === place.range.start)?.place;
    if (!now) throw new Error("An edit moved the step control: try again.");
    return now;
  }

  /** The samples of the live region written at `place` (bytes of its file). */
  async samples(place: { path: string; offset: number; end?: number }): Promise<LiveSamples | null> {
    try {
      await this.panels.session.drained();
      return await this.core.liveSamples(this.panels.build, place.path, place.offset, place.end);
    } catch (error) {
      this.fail(error);
      return null;
    }
  }

  /** Writes a live region's samples, or takes them away with `[]`; whether it was made. */
  async setSamples(place: { path: string; offset: number; end?: number }, samples: Sample[]): Promise<boolean> {
    const made = await this.make(samples.length === 0 ? "Remove samples" : "Set samples",
      async () => {
        // The region the edit was asked for, as it stands once the edits
        // before have been made; the inspector may show another by now, and
        // counts an element from its `#`, the core a region after it.
        const build = this.panels.build;
        const { region } = await this.core.liveSamples(build, place.path, place.offset);
        const from = region.range.start - place.offset;
        if (region.path !== place.path || (from !== 0 && from !== 1)) {
          throw new Error("The live region moved before the edit was made: choose it again.");
        }
        return this.core.setSamples(build, place.path, place.offset, region.range.end, samples);
      });
    if (made) await this.readLive();
    return made;
  }

  private fail(error: unknown): void {
    this.refusals.refused();
    this.error = message(error);
    this.changed();
  }

  /** Waits for the edits asked for so far, such as a badge's drop, to be made and read back. */
  async settled(): Promise<void> {
    while (this.pending.size > 0) await Promise.allSettled([...this.pending]);
  }

  private make(label: string, ask: () => Maybe<StyleChange>): Promise<boolean> {
    const asked = this.refusals.asked();
    // One at a time, each asked once the one before is read back.
    const made = Promise.allSettled([...this.pending]).then(() => this.edit(label, ask, asked));
    this.pending.add(made);
    void made.finally(() => this.pending.delete(made));
    return made;
  }

  private async edit(label: string, ask: () => Maybe<StyleChange>, asked: number): Promise<boolean> {
    // Why an edit was refused since this one was asked for stays.
    if (this.refusals.clears(asked)) this.error = null;
    try {
      await this.panels.session.drained();
      const change = await ask();
      const made = await makeChange(this.panels.session, change, label);
      // The inspector finds its element again, so a live region's place
      // is its edited one.
      await this.panels.refreshAround();
      await this.refresh();
      return made && change.files.length > 0;
    } catch (error) {
      this.fail(error);
      return false;
    }
  }
}
