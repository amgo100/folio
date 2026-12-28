// A press on a control outlives a redraw (#1880): a browser sends `click`
// only where the pointer goes down and comes up on the same element, so a
// panel that makes its controls again in between loses the click, and a
// button pressed by Space loses it the same way. `PressGate` puts a redraw
// off while a control of its hosts is pressed, and makes it once the press
// has ended, after its click.

/** The controls that Space presses and its release clicks. */
const KEYED = "button, summary, input[type=checkbox], input[type=radio]";

/** How long a tap's click may follow the finger leaving the screen, in milliseconds. */
const TAP = 500;

/** The press under way, until what waits for it has been drawn; the last one where hosts overlap. */
let current: AbortController | null = null;

/**
 * What an edit asked for may clear: the reason an edit was refused stays
 * until one asked for after it was seen. Leaving a field for a button makes
 * the field's edit while the button is pressed, and the button's own edit
 * then follows a refusal that nothing has shown yet.
 */
export class Refusals {
  private count = 0;
  /** The press the last refusal came in. */
  private during: AbortController | null = null;

  /** An edit was refused. */
  refused(): void {
    this.count++;
    this.during = current;
  }

  /** An edit is asked for: what `clears` takes when it is made. */
  asked(): number {
    return this.during !== null && this.during === current ? this.count - 1 : this.count;
  }

  /** Whether an edit asked for at `asked` may clear the reason shown. */
  clears(asked: number): boolean {
    return asked === this.count;
  }
}

/** Holds the redraws of some elements while one of their controls is pressed. */
export class PressGate {
  /** What ends the press: the window's listeners; null while nothing is pressed. */
  private press: AbortController | null = null;
  /** The press as `Refusals` knows it, until the redraw put off is made. */
  private held: AbortController | null = null;
  /** The redraw put off, the last asked for. */
  private waiting: (() => void) | null = null;
  private timer: ReturnType<typeof setTimeout> | null = null;

  /** Watches `hosts` and what they hold, open shadow roots included. */
  constructor(...hosts: HTMLElement[]) {
    for (const host of hosts) {
      host.addEventListener("pointerdown", (e) => {
        // Only the main button clicks. A menu's own list takes the release,
        // so a press on one would not be seen to end.
        if (e.button === 0 && !matches(e, "select, option")) this.start("pointer", e.pointerType === "mouse" ? 0 : TAP);
      }, { capture: true });
      host.addEventListener("keydown", (e) => {
        if (e.key === " " && !e.repeat && matches(e, KEYED)) this.start("key");
      }, { capture: true });
    }
  }

  /** Whether a control is pressed. */
  get pressed(): boolean {
    return this.press !== null;
  }

  /** Runs `redraw` now, or, during a press, once it has ended: the last one asked for alone. */
  run(redraw: () => void): void {
    if (this.press) {
      this.waiting = redraw;
      return;
    }
    this.cancel();
    redraw();
  }

  /** Forgets the press and the redraw put off, as when the hosts go away. */
  cancel(): void {
    this.press?.abort();
    this.press = null;
    if (this.held !== null && this.held === current) current = null;
    this.held = null;
    this.waiting = null;
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = null;
  }

  /** A press by `by`, whose click comes at most `wait` ms after the task of its release. */
  private start(by: "pointer" | "key", wait = 0): void {
    this.press?.abort();
    this.press = new AbortController();
    this.held = this.press;
    current = this.press;
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = null;
    const options = { capture: true, signal: this.press.signal };
    // A mouse's or a key's click follows the release in the same task, so
    // the press ends in the next one; a tap's comes later.
    const released = () => { this.timer ??= setTimeout(() => this.end(), wait); };
    // A drag takes the pointer over, and lasts until it is dropped.
    let dragging = false;
    const ended = () => this.end();
    if (by === "key") {
      window.addEventListener("keyup", (e) => { if (e.key === " ") released(); }, options);
    } else {
      // Released anywhere, out of the window too while the button is held.
      window.addEventListener("pointerup", released, options);
      // A release that was never seen, as one that a system menu took.
      window.addEventListener("pointermove", (e) => { if (e.buttons === 0) released(); }, options);
      // Taken over by a scroll, a drag or a menu.
      window.addEventListener("dragstart", () => { dragging = true; }, options);
      window.addEventListener("dragend", ended, options);
      window.addEventListener("pointercancel", () => { if (!dragging) ended(); }, options);
      window.addEventListener("contextmenu", ended, options);
    }
    // The click itself ends it, so that what its handler draws is drawn at once.
    window.addEventListener("click", () => {
      if (this.timer === null) return;
      this.press?.abort();
      this.press = null;
      clearTimeout(this.timer);
      this.timer = setTimeout(() => this.end());
    }, options);
    // Another window took the pointer and the keys.
    window.addEventListener("blur", (e) => { if (e.target === window) ended(); }, options);
  }

  private end(): void {
    const redraw = this.waiting;
    this.cancel();
    redraw?.();
  }
}

/** Whether an event starts at or in an element that `selector` matches, inside open shadow roots too. */
function matches(e: Event, selector: string): boolean {
  const target = e.composedPath()[0];
  return target instanceof Element && target.closest(selector) !== null;
}
