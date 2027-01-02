// The messages between a host's core process and its windows (SPEC
// §12.4): what a window sends the session controller, and what the
// controller sends each kind of window.
//
// Every window that shows a step stays in step by the rule of `folio
// present` (#137): the core process holds the one session, each window
// reports its input, and every change goes to every window with a
// sequence number that only goes up, so a window draws the latest state
// and drops older ones.

import type { EmbedSpec, SlideEffects } from "@folio/viewer";

/**
 * A place in a deck: a page of a step of a slide, slides counted from 0,
 * steps from 1 and the pages of a step from 0. Only a slide longer than
 * its page has more than one (SPEC §11.4, D-2044-1): a window shows
 * `lists[part]` of the step's lists.
 */
export interface Place {
  slide: number;
  step: number;
  /** The page of the step; absent from a core before host API 0.2.58, which shows the first. */
  part?: number;
}

/** A page past any a step has: `goTo` with it goes to the step's last place. */
export const LAST_PART = 0xffffffff;

/** The box a window draws the slide in, in the window's own units. */
export interface Viewport {
  x: number;
  y: number;
  width: number;
  height: number;
}

/** A dynamic element as the audience sees it. */
export interface AudienceElement {
  id: string;
  /** Its reserved box on the slide in points: x, y, width, height. */
  rect: [number, number, number, number];
  hidden: boolean;
  focused: boolean;
  states: string[];
  values: Record<string, number | boolean | string>;
  /**
   * What the window shows in its box, such as a video's player, where it is
   * more than drawn and shown. Absent from a core before host API 0.2.73.
   */
  embed?: EmbedSpec;
}

/** What an audience window is sent: nothing the audience does not see. */
export interface AudienceState {
  place: Place;
  /**
   * Whether the step is black (`#blackout`), apart from `Screen.blank`.
   * Absent from a core before host API 0.2.75.
   */
  black?: boolean;
  /**
   * The session's time in microseconds when the state was sent: a tick that
   * changes nothing else sends none.
   */
  now: number;
  elements: AudienceElement[];
}

/** A dynamic element as the presenter sees it. */
export interface PresenterElement {
  id: string;
  label: string | null;
  rect: [number, number, number, number];
  hidden: boolean;
  focused: boolean;
  states: string[];
  values: Record<string, number | boolean | string>;
  /** Why its package could not answer the last event; absent when it did. */
  problem?: string;
}

/** What a presenter window is sent. */
export interface PresenterState {
  place: Place;
  /** What the next press shows: the next step, or the next page of a long slide. */
  next: Place | null;
  /** Whether the step shown is black (`#blackout`). Absent from a core before host API 0.2.75. */
  black?: boolean;
  now: number;
  elements: PresenterElement[];
  /** The elements and timelines waiting for the start key. */
  waiting: string[];
  /** Whether the slide is held. */
  held: boolean;
  /**
   * Whether the pause key does anything: not once everything on the slide
   * has ended, where a window offers no pause button. Absent from a core
   * before host API 0.2.68.
   */
  pausable?: boolean;
  missed_count: number;
  missed: { at: number; took: number | null }[];
  /**
   * How many times elements that bind each other's values set each other
   * off without an end and were stopped. Absent from a core before host
   * API 0.2.69.
   */
  cut_cascades?: number;
}

/**
 * What every window shows over the slide: whether the screen is blanked,
 * and where the presenter's pointer (a laser dot) is, in points from the
 * slide's top-left corner, or null where it is hidden.
 */
export interface Screen {
  blank: boolean;
  laser: [number, number] | null;
}

/**
 * The presentation's clock, which a presenter sees: the time it has taken
 * in microseconds of the host's clock, and whether it runs. It starts at
 * the first move through the deck, as `folio present`'s does.
 */
export interface Clock {
  /** While it runs, sent at least once a second. */
  elapsed: number;
  running: boolean;
}

/**
 * A step's display lists in `folio-render`'s wire format. They name their
 * pictures by content hash; `decode(list, window.pictures)` of
 * `@folio/viewer` finds the files.
 */
export interface StepLists {
  width: number;
  height: number;
  lists: Uint8Array[];
}

/**
 * What a window draws that comes with a state only where it is new to that
 * window (#2121).
 */
export interface Drawn {
  /**
   * The page shown painted for its elements' views, which stands for the
   * step's own list, or null where that list stands. Left out where it is
   * the one the window was last sent.
   */
  painted?: Uint8Array | null;
  /**
   * The files of the pictures that the lists sent name and the window has
   * not been sent, by picture id: a window is sent each once and keeps it
   * (`PresentWindow.pictures`).
   */
  pictures?: Record<string, Uint8Array>;
}

/** What comes with a state that changes the place shown. */
export interface Move {
  /** The lists of the step's pages; `state.place.part` is the one shown. */
  step?: StepLists;
  /**
   * The effects of the slide's step changes and its transition (SPEC
   * §10.2), sent once for each slide the window comes to; `null` from a
   * core before host API 0.2.66, whose moves play nothing.
   */
  effects?: SlideEffects | null;
  /**
   * Whether the place is the next after the one the window had, or a later
   * one that a `goTo` marked `forward` moved to: only such a move plays its
   * effects. A window that joins, a jump and a step back show the place at
   * once.
   */
  forward?: boolean;
}

/** What a window sends the controller. */
export type Command =
  /**
   * Moves to a page of a step: its first where `part` is left out, its last
   * with `LAST_PART`. `forward` says that this is how the host goes on in
   * the deck, though it may pass over places, as one that moves by the pages
   * of the deck's PDF does: the slide's transition, or what changes between
   * the two steps, plays. It is ignored where the place is not a later one.
   */
  | { type: "goTo"; slide: number; step: number; part?: number; forward?: boolean }
  /** Moves to the slide a label names: a `#slide`, an element on one, or a deck section's heading. */
  | { type: "goToLabel"; label: string }
  | { type: "next" }
  | { type: "previous" }
  | { type: "start" }
  | { type: "pause" }
  | {
      type: "pointer";
      kind: "down" | "move" | "up" | "click";
      x: number;
      y: number;
      viewport: Viewport;
    }
  | { type: "key"; key: string }
  | { type: "tab"; backwards?: boolean }
  | { type: "blur" }
  /** What became of what the window shows in an element's box, in a word of its kind (`ended`). */
  | { type: "embed"; id: string; event: string }
  /** Blanks the screen, or shows it again. */
  | { type: "blank"; on: boolean }
  /** Shows the pointer at a point of the slide in points, moves it, or hides it (`null`). */
  | { type: "laser"; at: [number, number] | null }
  /** Pauses the presentation's clock, runs it again, or sets it back to zero (presenters only). */
  | { type: "clock"; action: "pause" | "resume" | "reset" }
  /** How long the window took to paint state `seq`, in microseconds. */
  | { type: "frame"; seq: number; took: number; painted: boolean };

/** What the controller sends an audience window. */
export type AudienceMessage =
  | Move & Drawn & {
      type: "state";
      seq: number;
      state: AudienceState;
      screen: Screen;
    }
  | { type: "error"; message: string };

/** What the controller sends a presenter window. */
export type PresenterMessage =
  | Move & Drawn & {
      type: "state";
      seq: number;
      state: PresenterState;
      screen: Screen;
      clock: Clock;
      /** The lists of the next place's step, sent with the step shown's; `state.next.part` is the page. */
      nextStep?: StepLists | null;
    }
  | {
      type: "outline";
      /** Each slide's steps, title and speaker notes, and the sections. */
      outline: unknown;
    }
  | { type: "error"; message: string };
