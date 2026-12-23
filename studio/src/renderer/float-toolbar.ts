// The floating semantic toolbar (#1569): the panels' `<folio-toolbar>`
// placed at the selection on the page, above the caret's line where there
// is room and below it otherwise, never over the line or the selection,
// and hidden when neither side has room or the caret is not in view.
// Alt+F10 moves the focus into it and Escape gives it back to the page.

import { PressGate } from "@folio/panels";

/** A box in viewport coordinates, as `DOMRect` gives one. */
export interface Box { left: number; top: number; right: number; bottom: number }

/** The gap between the toolbar and what it must not cover, in pixels. */
export const GAP = 8;
/** The margin it keeps inside the pages' area, in pixels. */
export const MARGIN = 4;

/**
 * Where a toolbar of `width` × `height` goes beside `avoid` (the caret's
 * line and the selection) within `area` (the pages in view): its top left
 * in viewport coordinates, or null where it cannot be shown without
 * covering `avoid`, or `avoid` is out of view.
 */
export function place(width: number, height: number, avoid: Box | null, area: Box): { left: number; top: number } | null {
  if (!avoid || avoid.bottom < area.top || avoid.top > area.bottom || avoid.right < area.left || avoid.left > area.right) return null;
  let top: number | null = null;
  const above = avoid.top - GAP - height;
  const below = avoid.bottom + GAP;
  if (above >= area.top + MARGIN) top = above;
  else if (below + height <= area.bottom - MARGIN) top = below;
  // Neither side has its gap: the edge of the area, where that is still clear.
  else if (area.top + MARGIN + height <= avoid.top) top = area.top + MARGIN;
  else if (area.bottom - MARGIN - height >= avoid.bottom) top = area.bottom - MARGIN - height;
  if (top === null) return null;
  const centre = (avoid.left + avoid.right) / 2;
  const max = area.right - MARGIN - width;
  const left = Math.max(area.left + MARGIN, Math.min(centre - width / 2, max));
  return { left, top };
}

/** What the toolbar is placed by: the editor's selection and the pages' area. */
export interface FloatSource {
  /** The caret's line and the selection, in viewport coordinates. */
  selectionRect(): DOMRect | null;
}

/** Keeps a toolbar's box at the selection of an editor, inside the pages' scroller. */
export class FloatingToolbar {
  private frame = 0;
  private readonly stops: (() => void)[] = [];
  private readonly box: HTMLElement;
  private readonly press: PressGate;
  private readonly source: FloatSource;
  private readonly area: HTMLElement;

  private readonly onHidden?: () => void;

  /**
   * `box` is positioned in its offset parent; `area` is the pages'
   * scroller; `onHidden` takes the keyboard where the box hides with it.
   */
  constructor(box: HTMLElement, source: FloatSource, area: HTMLElement, onHidden?: () => void) {
    this.onHidden = onHidden;
    this.box = box;
    this.press = new PressGate(box);
    this.source = source;
    this.area = area;
    const schedule = () => this.schedule();
    area.addEventListener("scroll", schedule, { passive: true });
    window.addEventListener("resize", schedule);
    const resized = new ResizeObserver(schedule);
    resized.observe(area);
    // Its own box at once, before the frame is painted: tools that wrap to
    // another row would cover the line until the next one.
    const grown = new ResizeObserver(() => this.update());
    grown.observe(box);
    // The pages zoomed, which moves the caret's line without a scroll.
    for (const page of area.children) resized.observe(page);
    // Tools added to it or taken away (a drawing's, which keep it shown).
    const added = new MutationObserver(schedule);
    added.observe(box, { childList: true });
    this.stops.push(() => added.disconnect(), () => area.removeEventListener("scroll", schedule), () => window.removeEventListener("resize", schedule),
      () => resized.disconnect(), () => grown.disconnect());
  }

  /** Places it again at the next frame. */
  schedule(): void {
    if (this.frame) return;
    this.frame = requestAnimationFrame(() => {
      this.frame = 0;
      this.update();
    });
  }

  /**
   * Places it now, or, while one of its tools is pressed, once the press
   * has ended: a tool that moved from under the pointer would miss its
   * click (#1880).
   */
  update(): void {
    this.press.run(() => this.place());
  }

  private place(): void {
    const rect = this.source.selectionRect();
    // Measured where it is: shown, so that it has a size and an offset
    // parent, which a hidden box has not.
    this.box.hidden = false;
    const parent = this.box.offsetParent ?? this.area.parentElement;
    const width = this.box.offsetWidth;
    const height = this.box.offsetHeight;
    // A drawing's tools stay at the top while the drawing is edited, off
    // the drawing, which the caret's line does not tell.
    const drawing = this.box.querySelector(".drawing-tools") !== null;
    const at = drawing ? null : place(width, height, rect, this.area.getBoundingClientRect());
    if (!at && !drawing) {
      // The keyboard, where it was in the toolbar, back to the page.
      if (this.box.contains(document.activeElement)) this.onHidden?.();
      this.box.hidden = true;
      return;
    }
    const origin = parent?.getBoundingClientRect() ?? new DOMRect();
    const left = at ? at.left : this.area.getBoundingClientRect().left + MARGIN;
    const top = at ? at.top : this.area.getBoundingClientRect().top + MARGIN;
    this.box.style.left = `${Math.round(left - origin.left)}px`;
    this.box.style.top = `${Math.round(top - origin.top)}px`;
  }

  dispose(): void {
    if (this.frame) cancelAnimationFrame(this.frame);
    this.press.cancel();
    for (const stop of this.stops.splice(0)) stop();
  }
}
